<h1 align="center">unafk</h1>

<p align="center">
  <b>Your own computers, from your phone or Meta Quest headset.</b><br>
  Remote desktop over your own Tailscale network. No accounts, no relay service, no open ports.
</p>

<p align="center">
  <a href="https://unafk.app"><b>unafk.app</b></a>
  &nbsp;·&nbsp;
  <a href="#build-and-install">Build it</a>
  &nbsp;·&nbsp;
  <a href="#protocol">Protocol</a>
  &nbsp;·&nbsp;
  <a href="#security">Security</a>
  &nbsp;·&nbsp;
  <a href="CONTRIBUTING.md">Contribute</a>
</p>

<p align="center">
  <a href="https://contrib.run/drive/unafk/unafk"><img src="https://contrib.run/shield/unafk/unafk/race.svg" alt="contrib.run: race this repo"></a>
  <a href="https://unafk.app"><img src="https://img.shields.io/badge/site-unafk.app-FF5C1A" alt="Site: unafk.app"></a>
  <img src="https://img.shields.io/badge/host-macOS%2013%2B-2F2F2F?logo=apple&logoColor=white" alt="Host: macOS 13 or later">
  <img src="https://img.shields.io/badge/host-Linux%20%C2%B7%20Hyprland-2F2F2F?logo=linux&logoColor=white" alt="Host: Linux with Hyprland">
  <img src="https://img.shields.io/badge/apps-Android%20%C2%B7%20Meta%20Quest-2F2F2F?logo=android&logoColor=white" alt="Apps: Android and Meta Quest">
  <a href="https://tailscale.com"><img src="https://img.shields.io/badge/network-Tailscale-2F2F2F?logo=tailscale&logoColor=white" alt="Network: Tailscale"></a>
  <a href="https://github.com/unafk/unafk/commits/main"><img src="https://img.shields.io/github/last-commit/unafk/unafk?color=2F2F2F" alt="Last commit"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/licence-MIT-2F2F2F" alt="Licence: MIT"></a>
</p>

<p align="center">
  <img src="docs/phone.png" alt="The phone app connected to a computer: its screens, the other computers, and sound, shortcuts and disconnect" height="520">
  &nbsp;&nbsp;
  <img src="docs/host-menu.png" alt="The host's menu on the Mac: who is connected, the displays, and what needs attention" height="520">
</p>

<p align="center"><sub>Design sketches. The apps are built to match them.</sub></p>

## What it is

Three programs that find each other on your tailnet:

- **The host** runs on the computer you want to reach: a Mac, or a Linux
  computer running Hyprland. On the Mac it lives in the menu bar, shows who is
  connected, and lets you end a session from the Mac. On Linux it runs in the
  background as a user service.
- **The phone app** turns an Android phone with a monitor, keyboard and mouse
  attached into a desk for your other computers. It also works on the phone's
  own screen.
- **The Meta Quest headset app** puts the computer's screens in front of you,
  as windows or in an immersive workspace.

Tailscale is built into both apps. Signing in to your tailnet is the only
setup, and it is also the whole access model: the host answers only devices
that belong to the same Tailscale user.

Get the host and the apps at **[unafk.app](https://unafk.app)**, or build
everything from this repository. See [Install](#install).

> **Status: working proof of concept.** The host runs on macOS and on Linux
> with Hyprland; the Linux host is newer and has no interface of its own. Much
> of the code has been used by one person on a handful of devices. See
> [Known gaps](#known-gaps).

Not affiliated with Meta or Tailscale.

## What it does

- Lists the computers on your tailnet that run the host; pick one to open it.
- Opens a terminal on any computer of your tailnet that takes SSH, with or
  without the host: in a window on the phone or the headset, or as a panel in
  the headset's workspace. See [Terminal](#terminal).
- Streams the screen as hardware-encoded H.264, up to 1440p at 60 frames per
  second on a direct connection.
- Sends mouse, scroll and keyboard. On the phone: an attached keyboard and
  mouse, or fingers. In the Meta Quest headset: controllers, hands, the on-screen
  keyboard, or a Bluetooth keyboard and mouse.
- Plays the computer's sound.
- Adds screens to the computer that exist only for the viewer, sized to fit
  the monitor in front of you, and removes them when you leave.
- Switches between computers and screens from the keyboard.
- On the Mac, shows that someone is connected: an orange frame around the
  screen, the device's name, and an **End** button. Ctrl+Option+Esc ends every
  session.

## Install

**Mac host.** Download the installer from [unafk.app](https://unafk.app) or the
[latest release](https://github.com/unafk/unafk/releases/latest), open
it, and drag **unafk host** to Applications. It runs on Apple silicon and
Intel Macs with macOS 13 or later.

**Linux host (Hyprland).**

```bash
curl -fsSL https://unafk.app/install | sh
```

This puts the latest release in `~/.local/bin/unafk-host` and starts it as a
systemd user service. It needs no root. The script is
[`scripts/install-linux.sh`](scripts/install-linux.sh).

**Mac client.** To reach your computers from a Mac, download `unafk-mac` from
the same release page, unzip it and open it. It needs the Tailscale app on that
Mac, signed in to the same account.

The Mac client can also let a coding assistant on that Mac, such as Claude
Code or Codex, see and use the computer you have on screen, to help you with
it. It is off until you turn it on under **Assistants** in the app, and you
choose whether an assistant may only look or also use the mouse and keyboard.

The list also shows computers that have no host but answer SSH, marked
"terminal only". For those, and for any computer with a host that answers SSH,
the Mac client opens a terminal. It runs the Mac's own `ssh`, so your keys and
Tailscale SSH work as usual.

**Linux and Windows client.** A client for Linux and Windows is being built
in [`desktop/`](desktop/README.md). It has the list of your computers, the
picture with mouse and keyboard, and **Assistants** like the Mac client, and
no sound or terminals yet. There is no download for it: build it from source.

With assistant access on, every call an assistant makes says what it is for,
and the app lists the calls under **Assistant history**: when, what, why, and
whether it worked. The list is kept in memory only and is gone when the app
closes.

**Apps.** The phone and Meta Quest headset APKs are on the same release page.

### Updates

The host looks for a new release every few hours and installs it when nobody
is connected, then starts again by itself. On the Mac, **Update by itself** in
the menu turns that off, and the menu then only says that a new version is
out. On Linux, set `"updates": false` in `~/.config/unafk/host.json`.

A host installs only what the project's release key has signed: each release
carries a signed list of its host builds with their SHA-256, and the key's
public half is built into the host (`host/update.go`). A Mac host also
refuses a build that is signed by a different identity than the copy that is
running, because macOS would withdraw Screen Recording and Accessibility and
leave you with a host you cannot reach; it then asks you to install the new
version yourself. A host you built yourself with an ad hoc signature never
updates itself.

## Layout

| Path | What it is |
| --- | --- |
| `host/` | The program on the computer being controlled. Go. On macOS with Objective-C for displays, input and the menu bar interface; on Linux with Hyprland in the `*_linux.go` files. |
| `host/capture/` | `unafk-capture`, the macOS helper the host starts per session: ScreenCaptureKit capture, VideoToolbox encoding, system audio. |
| `android/` | The phone app. Kotlin, plain Android views. |
| `app/` | The Meta Quest headset app. Kotlin: 2D windows that Horizon OS places, and an immersive workspace built on Meta Spatial SDK. |
| `shared/` | Code both apps use: Tailscale sign-in, the device list, the stream, sound, self-update and the SSH terminal window. |
| `terminal/` | The terminal view: Termux's terminal emulator and view (Apache-2.0, vendored), fed from an SSH connection. |
| `desktop/` | The Linux and Windows client, in Rust. The same commands as the Mac client's bench. |
| `apple/` | The Mac client, in Swift. Also the testbench for the hosts: its binary streams without a window and logs timings. |
| `tsbridge/` | Go library that runs a Tailscale node inside the apps (`tsnet`). Built into `app/libs/tsbridge.aar` with gomobile. |
| `scripts/` | Build scripts. |

## Requirements

- A computer to be controlled, signed in to Tailscale:
  - a Mac on macOS 13 or later. `ffmpeg` from Homebrew is used only for the
    test pattern shown when Screen Recording is not allowed; or
  - a Linux computer running Hyprland, with `gpu-screen-recorder` (video),
    `parec` (sound), `wtype` (text), optionally `wf-recorder` (virtual
    screens), and write access to `/dev/uinput` (pointer and keys).
- An Android phone, or a Meta Quest headset in developer mode.
- To build: Go, `gomobile` and `gobind`, JDK 21, the Android SDK with an NDK,
  and, for the Mac host, the Xcode command line tools.

## Build and install

```bash
. ./env.sh                          # tool locations; edit or override as needed

# Apps
./scripts/build-bridge.sh           # needed once, and after changing tsbridge/
./gradlew :android:assembleDebug :app:assembleDebug
adb install -r android/build/outputs/apk/debug/android-debug.apk   # phone
adb install -r app/build/outputs/apk/debug/app-debug.apk           # Meta Quest headset

# Mac host
./scripts/make-signing-identity.sh  # once per machine, see below
./scripts/build-host.sh             # builds build/unafk-host.app
cp -R build/unafk-host.app /Applications/
open /Applications/unafk-host.app

# Linux host (Hyprland)
./scripts/install-host-linux.sh     # builds ~/.local/bin/unafk-host, starts the user service
```

The first time it opens, the host walks you through the two things macOS has
to allow, **Screen Recording** and **Accessibility**, and offers to start at
login. After that it stays in the menu bar. It logs to
`~/Library/Logs/unafk-host.log`.

The Linux host runs as the systemd user service `unafk-host` whenever you are
logged in to Hyprland. Its logs: `journalctl --user -u unafk-host`. The
macOS host cannot be cross-built from Linux. The Linux host has no C in it and
builds from either (`scripts/build-host-linux.sh`).

`./scripts/publish-app.sh` offers the built apps through the host on the same
computer; each app's **Update app** button then installs them without a cable.

### Why the signing identity

macOS remembers the two approvals per code signature. Without a fixed
signature every rebuild has to be approved again. `make-signing-identity.sh`
creates a self-signed certificate in its own keychain file under `signing/`
(git-ignored) and adds that keychain to your search list. Skip it and the host
is ad-hoc signed instead.

## Using it

1. Open **unafk** on the phone or in the Meta Quest headset (under Unknown Sources).
2. The first time, sign in to Tailscale: scan the QR code or open the link in
   a browser, and approve the device.
3. Pick a computer from the list.

While the host runs on a Mac it keeps the display awake, because a sleeping
display captures as black and then locks. **Keep awake** in the host's menu
turns that off. The Linux host keeps the screen from blanking and locking only
while someone is connected.

### Terminal

Computers that answer SSH show up in the list too: **host installed** opens
the screen and, when SSH answers as well, has a **Terminal** button; **terminal
only** opens a terminal. The SSH connection runs inside the app over its own
Tailscale node. Signing in is tried in this order:

1. Tailscale SSH, when the tailnet's SSH rules allow it. If the rule asks you
   to confirm, the terminal shows Tailscale's sign-in link.
2. A key the app makes on the device (ed25519). **Public key** in the terminal
   shows it; add that line to `~/.ssh/authorized_keys` on the computer.
3. A password, asked each time and never stored.

The user name is asked the first time for each computer and remembered.
Computers without Tailscale SSH are trusted the first time they are seen; if
one answers with a different key later, the app says so and asks first.

## Protocol

Everything goes over TCP port 47800 on the host's Tailscale address. The first
line a client sends says what the connection is for.

**Video and input** — `{"h":1440,"fps":60,"kbps":20000,"display":0,"cursor":true}`

1. host → client: one JSON line,
   `{"display":3,"w":2560,"h":1440,"fps":60,"screen":true,"control":true}`
2. host → client: raw H.264 (Annex B) until the connection closes. Every
   frame ends with an access unit delimiter. When the connection is slower
   than the video, the host leaves frames out and goes on from a keyframe,
   and a Linux host lowers the bitrate.
3. client → host, throughout: JSON lines — `m` move, `b` button, `s` scroll,
   `k` key (Android key code), `u` text. Positions are 0–1 within the display.

**Audio** — `{"audio":true}`: the host answers with 48 kHz stereo signed
16-bit PCM, no framing.

**Displays** — `{"cmd":"displays"}`, `{"cmd":"add","w":2560,"h":1440}`,
`{"cmd":"remove","id":11}`, `{"cmd":"main","id":11}`: the host answers with
one JSON line listing the displays, with their arrangement, and closes.

**Refusals** — a paused host answers `{"error":"paused"}`. A device whose
session was ended at the Mac gets `{"ended":true,"error":"ended"}` and does
not reconnect by itself.

Older hosts ignore fields they do not know, and clients check what came back.

## Security

- The host listens only on the machine's Tailscale address and on loopback.
- It serves a connection only if `tailscale whois` says the peer belongs to
  the same Tailscale user as the host. Shared-in devices and other users on
  the tailnet are refused.
- Traffic is encrypted by Tailscale (WireGuard). The protocol itself adds no
  encryption or authentication of its own.
- The terminal's SSH key is kept in the app's private storage, encrypted with
  a key in the Android Keystore that cannot be copied off the device.
- Anyone who can use one of your signed-in devices can control the computer,
  including while it is unlocked and unattended. The frame on the Mac's screen
  shows that it is happening; it does not prevent it. The Linux host shows no
  sign while a session runs.

## Debugging

- App logs: `adb logcat -s GoLog unafk` (a stats line every 5 s while
  streaming).
- Start a stream without wearing the headset:
  `adb shell am start -n dev.unafk.quest/dev.unafk.MainActivity --es stream <tailscale-ip>`
  Optional: `--ei height 1080`, `--ei kbps 8000`, `--ez snapshot true` (saves a
  decoded frame to the app's `files/snapshot.png`).
- Keep an unworn headset awake:
  `adb shell am broadcast -a com.oculus.vrpowermanager.prox_close`
  (undo with `…automation_disable`).

## Known gaps

- There is no Windows host.
- From 0.2.1 the macOS download is signed with an Apple Developer ID and
  notarised. Hosts from 0.2.0 or earlier, and hosts you built yourself, do not
  update to it by themselves: install it by hand once, and give it Screen
  Recording and Accessibility again (see [Updates](#updates)).
  The old host's entries in those two lists do nothing for the new one and
  have to go first: `tccutil reset ScreenCapture dev.questremote.host` and
  `tccutil reset Accessibility dev.questremote.host`, or the minus button.
- The Intel build of the Mac host has been run only under Rosetta, and the
  Linux host's self-update has been run only in a container.
- The Linux host works only under Hyprland and has no interface: no menu, no
  frame around the screen and no way to end a session from the computer
  except stopping the service. It captures physical monitors through KMS;
  virtual screens need `wf-recorder` and are streamed without the pointer.
  Without it, an added screen shows a test pattern and the app says why.
- The only automated tests are the host updater's (`cd host && go test .`).
- On the Mac, virtual screens use `CGVirtualDisplay`, a macOS class Apple does not
  document. It may stop working in a future macOS release. Virtual screens
  disappear when the host quits.
- Video travels over TCP. On a relayed Tailscale connection the app asks for
  720p at 3 Mbit/s and plays no sound. When the connection cannot keep up, the
  host drops frames instead of showing them late: the picture stands still for
  a moment and then jumps forward. A Linux host also lowers the bitrate, and
  raises it again slowly; a Mac host keeps its bitrate, and its picture can
  stand still for up to ten seconds.
- Sound is uncompressed and keeps playing on the Mac's own speakers too.
- If the headset sleeps during the Tailscale sign-in, the app stays on the QR
  code; restart the app after approving.
- On Pixel phones running Android 15 or later, a debug build shows a "not
  16 KB compatible" dialog at launch. It does not apply to Quest.

## Contributing

Bug reports and pull requests are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md)
for how to build each part, what to say about testing, and how to report bugs.

## Licence

MIT, see [LICENSE](LICENSE). The apps embed [Tailscale](https://github.com/tailscale/tailscale)
(BSD 3-Clause) and use [ZXing](https://github.com/zxing/zxing) (Apache 2.0).
The interface is set in Inter Tight and IBM Plex Mono, both under the SIL
Open Font License. Icons are from [Lucide](https://lucide.dev) (ISC).
