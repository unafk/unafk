# unafk

Instructions for coding agents (and people) working in this repository.
`CLAUDE.md` imports this file; keep the shared instructions here.

Remote desktop for your own computers over Tailscale: a Meta Quest headset
app, an Android phone app, and the host program they connect to, on macOS or
on Linux with Hyprland. Working proof of concept. For contributors, see
`CONTRIBUTING.md`.

## Layout

| Path | What it is |
| --- | --- |
| `host/` | The program on the computer being controlled. Go. On macOS with Objective-C for displays, input and the interface (`ui_darwin.m`: menu bar icon and panel, setup window, session frame). On Linux with Hyprland: `*_linux.go`, no interface. `platform_*.go` hold the paths, capture commands and keep-awake that differ. `state.go` holds who is connected and the settings. |
| `host/capture/` | `unafk-capture`, the helper the host starts per session: ScreenCaptureKit capture, VideoToolbox H.264, system audio. |
| `app/` | The headset app (Meta Quest). Kotlin. 2D windows (`StreamActivity`) and an immersive workspace on Meta Spatial SDK (`WorkspaceActivity`). |
| `android/` | The phone app. Kotlin, plain Android views. For a phone with a monitor, keyboard and mouse attached. |
| `shared/` | Android library both apps use: Tailscale sign-in and device list (`DevicesActivity`), the stream (`ScreenStream`), sound (`HostAudio`), self-update (`Updater`), the SSH terminal (`TerminalActivity`, `SshTerminalView`, `SshSession`, `SshKeys`). |
| `terminal/` | Android library: Termux's `terminal-emulator` and `terminal-view` (Apache-2.0, vendored; see `terminal/UPSTREAM.md`) without the local process, and `TerminalPane`, fed from a remote connection. `:shared` depends on it. |
| `apple/` | Swift package. `UnafkKit`: connection, H.264 decoding, sound and measurements, with no AppKit in it so an iPhone app can use it. `unafk-mac`: the Mac client, which is also the testbench for the hosts (see below). Needs the Tailscale app on the Mac; it does not embed Tailscale. Its terminal windows (`Terminal.swift`) run the Mac's own `/usr/bin/ssh` in a SwiftTerm view, the package's one dependency. |
| `desktop/` | The Linux and Windows client. Rust workspace: `core/` (`unafk-core`: connection, decoding, input, the assistant link, history and the MCP server, no window code) and `app/` (the `unafk` binary: the window, built with egui, and the commands `hosts`, `displays`, `bench`, `do`, `drive`, `mcp`, `selftest`). First cut: no sound, terminals, or virtual and fitted screens yet. See `desktop/README.md`. |
| `tsbridge/` | Go library that runs a Tailscale node inside the apps (`tsnet`), built with gomobile into `app/libs/tsbridge.aar`. |
| `scripts/` | `build-host.sh` (Mac host, universal), `build-mac-client.sh`, `sign-mac-client.sh` (Developer ID and notarisation, for handing the client to another Mac), `package-host-mac.sh` (installer .dmg and update .zip, notarised when a Developer ID and notary login are there), `build-host-linux.sh` (release tarballs, cross-built), `install-linux.sh` (what `unafk.app/install` serves), `install-host-linux.sh` (build and run from source), `build-bridge.sh`, `publish-app.sh`, `make-signing-identity.sh`, `release.sh` (everything a release offers, into `build/release/`). |
| `host/installer/` | The Mac app icon and the installer window: `render.py` draws them, the results are committed. |
| `host/updatelist/` | Writes and signs `host-update.json`, the list running hosts update from. |

## Building

```
. ./env.sh                                   # JDK, Android SDK, PATH (adb, javap); defaults suit Homebrew on Apple silicon
scripts/build-bridge.sh                      # once, and after changing tsbridge/
./gradlew :app:assembleDebug :android:assembleDebug
scripts/build-host.sh                        # macOS only → build/unafk-host.app
scripts/build-mac-client.sh                  # macOS only → build/unafk.app (Swift command line tools are enough)
scripts/install-host-linux.sh                # Linux only → ~/.local/bin/unafk-host + user service
(cd desktop && cargo build --release)        # Linux and Windows → desktop/target/release/unafk (see desktop/README.md)
scripts/publish-app.sh                       # offers both APKs through the host on this computer
```

- APKs: `app/build/outputs/apk/debug/app-debug.apk`, `android/build/outputs/apk/debug/android-debug.apk`.
- The macOS host builds only on a Mac: it needs cgo, so `GOOS=darwin` cannot be cross-built. It is installed by replacing `/Applications/unafk-host.app` and reopening it. Its log is `~/Library/Logs/unafk-host.log`.
- The host's version is `const version` in `host/state.go`; the build scripts read it from there. A release is one version for the host, the Mac client and both apps. The Mac client is released as `unafk-mac-<version>.zip`, built universal and signed and notarised by the same workflow as the host.
- A release is built by `.github/workflows/release.yml`, which runs `scripts/release.sh` with the signing keys from the repository's secrets: `gh workflow run release.yml -f tag=v<version>` builds and keeps the files as the run's artifact, and `-f mode=publish` also uploads them to a draft release. Publishing the draft is done by hand, and is what hosts and apps see.
- Host self-update is `host/update.go` (shared: signed list, download, checks) with `update_darwin.go` (swap the app bundle, only for a build that satisfies the running copy's designated requirement) and `update_linux.go` (replace the binary and exec it). `UNAFK_UPDATE_URL` points a host at another feed for testing; the list must still be signed by the release key. Never change `updateKey` or the Mac signing identity casually: hosts in the field stop updating themselves.
- Published APKs live in `~/Library/Application Support/unafk/` on a Mac and `~/.local/share/unafk/` on Linux (`unafk-quest.apk`, `unafk-android.apk`). Each app's **Update app** button fetches from any reachable host.
- A library module cannot embed a local AAR: `:shared` uses `compileOnly` for `tsbridge.aar`, each app uses `implementation`.
- Bump `versionCode`/`versionName` in the app's `build.gradle.kts` with each build that goes to a device; the version is shown on the device list.
- Linux host: `scripts/install-host-linux.sh` builds `~/.local/bin/unafk-host` and runs it as the systemd user service `unafk-host` (logs: `journalctl --user -u unafk-host`). It needs `gpu-screen-recorder` (video; KMS, so physical monitors only: it has no screencopy capture, so it cannot record headless outputs), `wf-recorder` (virtual screens, optional; without it they show a test pattern), `parec` (sound), `wtype` (text) and write access to `/dev/uinput`. Settings are in `~/.config/unafk/host.json`.
- App logs: `adb logcat -s GoLog unafk`.

## Checking a change

There are no automated tests. Before calling a change done:

- Host: `go vet ./...` and `go build` in `host/` on the platform you changed.
- Apps: `./gradlew :app:assembleDebug :android:assembleDebug`.
- Linux and Windows client: `cargo build`, `cargo clippy --all-targets -- -D warnings` and `cargo test` in `desktop/`. Windows-only code can only be checked on Windows.
- Anything that changes behaviour: try it by hand, and say what you tried and on which device and host. If it was only compiled, say so.

## Testbench

`build/unafk.app` is a client with a window, and its binary is a bench with
none. Use it to check a host change without a headset or a phone.

```
B=build/unafk.app/Contents/MacOS/unafk-mac
$B hosts                                  # this user's computers, and which run the host
$B displays <host>
$B bench <host> --seconds 10              # stream, print one JSON line per event
$B bench <host> --probe 20 --quiet        # also time input to picture; prints only the summaries
```

`<host>` is a Tailscale address or name; `127.0.0.1` is the host on the same
Mac. Every session, from the app or the bench, also writes its lines to
`~/Library/Logs/unafk-client/`. Times are milliseconds on the client's clock.

- `connected.ms`: opening the connection, about one network round trip.
- `header.ms`: until the host answered, which includes starting its capture.
- `first_frame.ms`: until the first picture was decoded.
- `stats` (every second) and `summary`: `fps`, `kbps`, and per frame
  `gap_ms` (time between frames arriving; its spread is the jitter),
  `wait_ms` (how long a complete frame waited before it could be decoded),
  `decode_ms`, and in the app `show_ms` (decoded to on screen) and `skipped`.
- `probe`: the bench moves the host's pointer and times until the picture
  changes there. `arrived_ms` is input sent to that frame's last byte
  arriving; `decoded_ms` adds the client's framing wait and decoding. It needs
  the pointer in the picture and really moves the pointer on the host.

`wait_ms` exists because the stream is Annex B: a frame is only known to be
complete when the next start code arrives. A host should therefore end every
frame with an access unit delimiter (`00 00 00 01 09 F0`), as `unafk-capture`
does; without it each frame is shown one frame late, and on a still screen
much later. A `wait_ms` near zero means the host does this.

The Linux and Windows client, `desktop/target/release/unafk`, has the same
commands with the same arguments and prints the same lines, plus `"decoder"`
(`vaapi`, `d3d11va` or `software`) in `first_frame` and `summary`, so the
benches can be read side by side. Its `decode_ms` includes copying the
picture from the GPU to memory. Its logs go to `~/.local/state/unafk/client-logs/`
on Linux and `%LOCALAPPDATA%\unafk-client\logs\` on Windows.

`$B selftest` checks the client's own parsing without a host. There is no
XCTest in the command line tools, so that is where such checks go.

### Controlling a computer from the command line

The same binary can look at a screen and use its mouse and keyboard, for
scripts and for coding agents. It needs the host on that computer and the
same Tailscale user, like any viewer, and the host shows its session frame
while it runs.

```
$B do <host> 'shot /tmp/a.png'                       # look first
$B do <host> 'click 640 400' 'type hello' 'key enter' 'wait 500' 'shot /tmp/b.png'
$B drive <host> < steps.txt                          # one step per line, # for comments
```

Steps: `shot PATH`, `move X Y`, `click X Y [right|middle] [double]`,
`drag X1 Y1 X2 Y2`, `scroll DX DY`, `type TEXT`, `key COMBO` (`enter`,
`cmd+space`, `ctrl+alt+t`), `wait MS`. Positions are pixels in the picture a
`shot` gives (1080 high unless `--height` says otherwise), or 0–1 with a
decimal point. Each step prints one JSON line with `"ok"`; `do` stops at the
first step that fails and exits 1.

- A host serves one viewer per screen. A second `do`, the app, or a phone
  opening the same screen ends the first one's session.
- Every `do` is a new session, which takes a second or so to start. Put the
  steps that belong together in one call, and end with a `shot` to see the
  result.
- `key` uses key positions, so the computer's keyboard layout decides the
  character; `type` sends the text itself.
- `shot` shows what the screen looked like a moment after the step before
  it. After something slow, add a `wait`.
- A `shot` holds whatever is on that screen, which can be a password or a
  key in an open window. Keep shots out of the repository and out of
  messages, and delete them when done.
- Opening or closing a window can bring another one to the front. Look
  again before the next click instead of reusing old positions.

### Assistants in the app (MCP)

A coding assistant on the same computer can work on the computer the user has
on screen in the app. `unafk-mac mcp` (Mac) and `unafk mcp` (Linux and
Windows, `desktop/`) are MCP servers on standard input and output with the
tools `status`, `screenshot`, `connect`, `disconnect`, `click`, `move`,
`drag`, `scroll`, `type` and `key`. The server holds no session: each call
goes to the running app, which acts on its own session, so the user sees what
happens and there is still one viewer. The Swift and the Rust client follow
the same contract, below; change it in both or in neither.

- Access is the user's choice in the app, under **Assistants**: Off, See the
  screen, or See and control. It is off every time the app starts.
- While access is on, the app listens on loopback and writes the port and a
  secret to a file only that user can read. The MCP server reads it on every
  call. Turning access off closes the port and removes the file. The file is
  `~/Library/Application Support/unafk-client/assistant.json` on a Mac,
  `$XDG_RUNTIME_DIR/unafk/assistant.json` on Linux (`~/.local/state/unafk/`
  without a runtime folder) and `%LOCALAPPDATA%\unafk-client\assistant.json`
  on Windows.
- Screenshots are JPEGs at most 1280 wide; positions in the other tools are
  pixels in that picture.
- The same menu adds the server to Claude Code or Codex with that tool's own
  `mcp add` command, or copies the setup as JSON.

#### Tools

Every tool takes `goal`, and it is in every schema's `required` list:

```
"goal": {"type": "string", "description": "What you are trying to do with this call, in a short sentence. The user sees it."}
```

| Tool | Other arguments (required in bold) | Needs |
| --- | --- | --- |
| `status` | | see |
| `screenshot` | | see |
| `connect` | **`computer`** (name, as `status` lists it), `screen` (id; main when left out) | control |
| `disconnect` | | control |
| `click` | **`x`**, **`y`**, `button` (`left`, `right`, `middle`), `double` (boolean) | control |
| `move` | **`x`**, **`y`** | control |
| `drag` | **`x1`**, **`y1`**, **`x2`**, **`y2`** | control |
| `scroll` | `x`, `y`, `dx`, `dy` (positive `dy` scrolls up; about 100 is a few lines) | control |
| `type` | **`text`** | control |
| `key` | **`keys`** (`enter`, `ctrl+c`, `cmd+space`, `ctrl+alt+t`) | control |

The app checks `goal`, not the MCP server: a call whose goal is missing or
blank fails with `Say what this call is for in goal.` and does nothing. The
app keeps the first 300 characters.

#### Between the MCP server and the app

One connection per call, one JSON line each way:

```
→ {"token":"…","tool":"click","args":{"x":640,"y":400,"goal":"…"},"client":"claude-code"}
← {"ok":true,"text":"Clicked. Take a screenshot to see the result.","image":"<base64>","mime":"image/jpeg"}
```

`client` is `clientInfo.name` from the assistant's MCP `initialize`; it may be
missing and then counts as empty. `image` and `mime` come with a screenshot
only. The app answers one call at a time.

#### History

The app keeps a record of every call that reaches it, also one it refuses
(no goal, or a control tool while access is See the screen). Calls that never
reach the app, because access is off or the app is not open, leave nothing.

```
{"n":12,"t":"2026-12-27T13:07:05.123Z","tool":"click","args":{"x":640,"y":400},
 "goal":"Open the File menu","ok":true,"text":"Clicked. Take a screenshot to see the result.",
 "ms":184,"computer":"studio","client":"claude-code"}
```

- `n` counts from 1 since the app started. `t` is UTC with milliseconds.
- `args` are the arguments as given, without `goal`; a `type` text is kept
  to its first 2000 characters. `text` is the line the
  assistant got back; for a screenshot that is its size, never the picture.
- `ms` is how long the call took. `computer` is the name on screen when the
  call ended, empty with none. `client` is empty when not given.
- The records live in memory only: the newest 500, until the app quits or the
  user clears them. Switching access off and on keeps them. They are never
  written to a file or a log, because `args` holds what `type` was given.
  Whether the pane shows typed text or only its length is one constant in
  each client (`showTypedText`); it shows the text.

#### The history pane

**Assistant history**, opened from the Assistants menu, and by itself at the
first call after the app starts (not again after Clear). It is there with no
computer open. Newest at the bottom; it follows new rows unless the user has
scrolled up. A row is the time, the tool with its arguments in short
(`click 640,400 right double`, `move 640,400`, `drag 1,2 to 3,4`,
`scroll 0,-100 at 640,400`, `type "hello"` with the text cut at 60 characters,
`key ctrl+c`, `connect studio`; the others are just the tool's name), and the
goal; a failed row is marked and shows `text`. **Clear** empties it. On the
Mac it is a window of its own; in the Linux and Windows client it is a pane
beside the picture or the list.

## SSH terminal (apps)

- The device list probes port 22 (`Tsbridge.probe`) next to the host's 47800, and reads `ssh` (Tailscale SSH on) from the status. Rows say `host installed` or `terminal only`; host rows that answer SSH get a **Terminal** button. `DevicesActivity.openTerminal` opens `TerminalActivity`; the headset workspace opens terminal panels (`SshTerminalView` on a `ViewPanelRegistration`) from its Computers panel.
- SSH runs in Go in `tsbridge/ssh.go` over the embedded node: `sshConnect` returns an id at once, then `sshState`, a blocking `sshRead`, `sshWrite`, `sshResize`, `sshClose`. `needs-password` and `host-key-changed` end the session; the app asks and connects again. Known hosts for non-Tailscale-SSH machines are in the bridge's data folder.
- The device key (`SshKeys`): ed25519 made by `Tsbridge.newSSHKey`, stored in `files/ssh/` sealed with AES-GCM under the Keystore alias `unafk-ssh-wrap`. Kotlin decrypts it per connection; Go copies and wipes it and never writes it.
- `SshSession` is the shared connection logic (reader thread, single writer thread); `SshTerminalView` is the title bar, prompts and `TerminalPane` used by both the window and the workspace panel. In the terminal Ctrl is Ctrl: the phone's Ctrl/⌘ swap is only in its `StreamActivity`.

## SSH terminal (Mac client)

The list marks each computer **host installed** (it answers the host's
`displays` command) or **terminal only** (no host, but SSH answers: Tailscale
lists SSH host keys for it, or port 22 accepts a connection within three
seconds). A host row whose computer also answers SSH gets a terminal button.
`unafk-mac hosts` prints the same as `"host"` and `"ssh"`.

A terminal is `/usr/bin/ssh -t user@name` with `TERM=xterm-256color` and the
app's own environment, so the user's keys, agent, `~/.ssh/config` and
Tailscale SSH behave as in any terminal, and questions from `ssh` (a new host
key, a password) are asked in the window. The app holds no key and stores no
password. The user name is asked the first time and kept per computer in the
app's defaults, keyed by Tailscale address; it is checked before use so it
cannot be read as an option.

## Host protocol (TCP 47800, tailnet only)

The first JSON line of a connection decides what it is.

- **Video:** `{"h","fps","kbps","display","cursor"}` → one header line `{"w","h","fps","display","screen","why","control","nopointer"}`, then H.264 Annex B. The host sends whole frames, each ended by an access unit delimiter, without the encoder's filler. It drops frames that would arrive late and goes on from a keyframe, and on Linux changes the bitrate during the session (see "Sending video"); `kbps` is the most it uses. A viewer sees a picture that sometimes stands still and jumps forward, with new SPS/PPS at the same size. `cursor:false` leaves the pointer out of the picture; the header says `nopointer:true` when it did. `screen:false` means the picture is a test pattern because the screen could not be captured; `why` then says why in words the app shows as is (a missing program, no Screen Recording permission, a capture program that sent nothing). Older hosts send no `why`, and may be a Mac or Linux.
- **Input**, as lines on the same connection: `{"t":"m","x","y"}` move, `b` button, `s` scroll, `k` key, `u` text. `x`,`y` are 0–1 across the streamed display; outside that range is allowed during a drag.
- **Sound:** `{"audio":true}` → 48 kHz stereo 16-bit PCM.
- **Screens:** `{"cmd":"displays"|"add"|"remove"|"main", ...}` → `{"displays":[{id,name,w,h,main,virtual,x,y,pw,ph}]}`. `add` creates a virtual screen of `w`×`h`. With `"take":true` the Mac's own screens are set to show it, which moves the desktop and every window onto it; the new screen then has `seen:true` and the real screens leave the list until it is removed. `x,y,pw,ph` are the arrangement in points.
- **Updates:** `{"cmd":"app"|"apk","app":""|"android"}` → `{size,sha256,app}` and, for `apk`, the file. The echoed `app` tells a new host from an old one that only knows the headset app.

- **Refusals:** a paused host answers any first line except an update with `{"error":"paused"}` and closes. A device whose session was ended at the Mac gets `{"ended":true,"error":"ended"}` on its next video connection for a few seconds, and must not reconnect by itself.

Older hosts ignore fields they do not know. Clients must check what came back (`nopointer`, the echoed `app`, whether `add` produced a new screen) and fall back.

## Sending video (`host/sender.go`, `host/annexb.go`)

- A goroutine per capture program reads its output all the time and cuts it into frames (`auSplitter`), so the network never holds the encoder up. Filler (NAL type 12) and the encoder's own delimiters are left out; every frame gets one delimiter at its end.
- A frame is complete when the next one starts, when the encoder sends a delimiter (`unafk-capture` does), or, on Linux, when the pipe from the encoder is empty after a read. The pipe is made 1 MB for that, so a frame fits in it; a frame taken for complete too early is counted as `torn` in the log and followed by a keyframe.
- The socket has `TCP_NOTSENT_LOWAT` set (16 KB), so the kernel holds almost nothing unsent and a slow connection shows up at once as a write that waits. Frames wait in `frameQueue` meanwhile.
- When a frame has waited more than `lateLimit` (100 ms; the frames behind a keyframe get the time the keyframe took on top), everything waiting is dropped, and every frame after it until a keyframe that is not late itself.
- Linux (`captureRestarts`): gpu-screen-recorder and wf-recorder cannot be asked for a keyframe or another bitrate, so the host starts a second capture program at a lower bitrate and switches to it at its first frame, a keyframe (about 140 ms with gpu-screen-recorder). After a while without late frames it does the same at a higher bitrate, up to what the viewer asked for; the old program runs until the new one has sent a frame, so that switch shows nothing. The numbers are the constants at the top of `sender.go`.
- macOS: `unafk-capture` is not restarted. Frames are dropped later (500 ms) and the picture stands still until the helper's next keyframe, up to 10 s. The helper needs a way to be asked for a keyframe and a bitrate.
- The test pattern is never dropped.
- Every 5 s a session logs what it sent: Mbit/s, frames sent and dropped, the most the kernel had unsent, how late the latest frame left, and the bitrate. `UNAFK_FRAMELOG=<file>` makes the host write a line per frame sent (where it ends in the stream, when it came from the encoder), for a measuring viewer on the same computer.

## Things that are easy to get wrong

- Linux display ids are Hyprland monitor ids plus one, since 0 means the main display. Hyprland has no primary display: "main" is the output at 0,0 unless a viewer picked another. Hyprland 0.55+ is configured in Lua and only takes `hl.dsp.…` dispatchers; `dispatch()` in `displays_linux.go` detects which form works. `hl.dsp.dpms({})` toggles (turns screens off): always pass `action = "on"`.

- On Linux the viewer's `kbps` is a ceiling. `videoCommand` runs both recorders with `rc_mode=VBR` and a `qmin`: with plain CBR the VA-API encoder pads every frame with filler up to the rate, so a still desktop costs all of it. gpu-screen-recorder only takes a bitrate with `-bm cbr`, so that stays and the mode is overridden through `-ffmpeg-video-opts`. Neither recorder skips frames on a still screen, and a keyframe comes every 10 s.
- The released Mac host is `dev.unafk.host`, signed with the project's Developer ID (`.github/workflows/release.yml`). A host built locally with the identity from `make-signing-identity.sh` is `dev.questremote.host`. Keep both as they are: the Mac's Screen Recording and Accessibility approvals, and whether a host will update itself, are tied to the id and the signer.
- On a Mac, the host and the client ask the Tailscale app directly over its local API (`host/tailscale_darwin.go`, `Tailnet.swift`) and only fall back to its command line tool. The tool is the app's own binary: it can start as a second copy of the app when run from Finder, or hang, and the host does not listen until Tailscale has answered.
- The host runs AppKit on the main thread (`runUI`); the server runs in goroutines. The interface polls `goState` once a second and never holds Go state.
- The session frame and tag are windows titled `unafk session sign`; `unafk-capture` leaves windows with that title out of the picture. Rename one and the other must follow.
- Moving the desktop onto a fitted screen is done by mirroring the real screens onto the virtual one (`qrGather`), not by moving windows. Removing the virtual screen ends the mirroring first.
- Virtual screens are removed 45 s after the last viewer leaves (`viewerLeft` in `host/main.go`). Clients that want one ask again on connect. Leaving them behind strands the Mac's menu bar and windows on a screen nobody can see.
- A virtual screen's identity includes its size, because macOS remembers settings per monitor identity.
- Android reserves ⌘ shortcuts, so the phone app swaps Ctrl and ⌘ by default. Keyboards disagree about which key is Alt, so app shortcuts accept Ctrl with Alt or with Meta. A shortcut that is not recognised goes through to the computer, where Ctrl+⌘+Q locks a Mac.
- An attached monitor has its own sleep timer: the Presentation window needs `FLAG_KEEP_SCREEN_ON` too.
- In the Spatial SDK, `PixelDisplayOptions` is for media panels only; UI panels use `DpPerMeterDisplayOptions`. `PanelLayerAlpha` and `PanelQuadCylinderAnimation` are not in our dependencies.
- The phone's locale may format decimals with a comma. Build JSON with `toString`, never `String.format`.

## Working here

- Commit messages are conventional, scoped by part: `feat(host): …`, `fix(app): …`, `fix(android): …`, `docs: …`.
- Commit and push only when asked.
- The repository is public: keep keys, certificates, Tailscale addresses, machine names, device serials and paths under a home folder out of it. Read the diff for them before committing.
- Ask before installing on, or driving, a device or another computer. Never drive the headset's interface while it may be worn.
- When the host protocol, layout or behaviour changes, update this file and the README in the same change.
- User-facing text is plain and short: say what a thing does, in the user's words.
