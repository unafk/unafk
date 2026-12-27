# unafk

Remote desktop for your own computers over Tailscale: a headset app, a phone
app, and the host program they connect to. Working proof of concept.

## Layout

| Path | What it is |
| --- | --- |
| `host/` | The program on the computer being controlled. Go. On macOS with Objective-C for displays, input and the interface (`ui_darwin.m`: menu bar icon and panel, setup window, session frame). On Linux with Hyprland: `*_linux.go`, no interface. `platform_*.go` hold the paths, capture commands and keep-awake that differ. `state.go` holds who is connected and the settings. |
| `host-rs/` | The host in Rust, replacing `host/` one system at a time. Windows only so far: `src/platform/win/` holds displays, input (SendInput), sound (WASAPI loopback) and video (ffmpeg). The protocol code in `src/main.rs` and `src/state.rs` is shared. `src/sender.rs` keeps video live (drops late frames, restarts ffmpeg at another bitrate), as `host/sender.go` does; ffmpeg writes FLV, which `src/flv.rs` turns back into Annex B, because raw H.264 does not show where a frame ends. |
| `host/capture/` | `unafk-capture`, the helper the host starts per session: ScreenCaptureKit capture, VideoToolbox H.264, system audio. |
| `app/` | The headset app (Meta Quest). Kotlin. 2D windows (`StreamActivity`) and an immersive workspace on Meta Spatial SDK (`WorkspaceActivity`). |
| `android/` | The phone app. Kotlin, plain Android views. For a phone with a monitor, keyboard and mouse attached. |
| `shared/` | Android library both apps use: Tailscale sign-in and device list (`DevicesActivity`), the stream (`ScreenStream`), sound (`HostAudio`), self-update (`Updater`). |
| `tsbridge/` | Go library that runs a Tailscale node inside the apps (`tsnet`), built with gomobile into `app/libs/tsbridge.aar`. |
| `scripts/` | `build-host.sh`, `build-bridge.sh`, `publish-app.sh`, `make-signing-identity.sh`, `release.sh` (everything a release offers, into `build/release/`). |

## Building

```
. ./env.sh                                   # JDK, Android SDK, PATH (adb, javap)
./gradlew :app:assembleDebug :android:assembleDebug
scripts/build-host.sh                        # → build/unafk-host.app
scripts/publish-app.sh                       # offers both APKs through the host on this Mac
```

- APKs: `app/build/outputs/apk/debug/app-debug.apk`, `android/build/outputs/apk/debug/android-debug.apk`.
- The host is installed by replacing `/Applications/unafk-host.app` and reopening it. Its log is `~/Library/Logs/unafk-host.log`.
- Published APKs live in `~/Library/Application Support/unafk/` (`unafk-quest.apk`, `unafk-android.apk`). Each app's **Update app** button fetches from any reachable host.
- A library module cannot embed a local AAR: `:shared` uses `compileOnly` for `tsbridge.aar`, each app uses `implementation`.
- Bump `versionCode`/`versionName` in the app's `build.gradle.kts` with each build that goes to a device; the version is shown on the device list.
- Linux host: `scripts/install-host-linux.sh` builds `~/.local/bin/unafk-host` and runs it as the systemd user service `unafk-host` (logs: `journalctl --user -u unafk-host`). It needs `gpu-screen-recorder` (video; KMS, so physical monitors only), `wf-recorder` (virtual screens, optional), `parec` (sound), `wtype` (text) and write access to `/dev/uinput`. Published APKs go in `~/.local/share/unafk/`, settings in `~/.config/unafk/host.json`.
- Windows host: `scripts/install-host-windows.ps1` (run from the user's own desktop) builds `host-rs/` with cargo, installs `%LOCALAPPDATA%\unafk\unafk-host.exe`, and starts it at sign-in and now through the scheduled task `unafk host`, which always runs on the user's desktop even when the script runs from SSH. Video needs `ffmpeg` (`winget install Gyan.FFmpeg`). Log, settings and published APKs are in `%LOCALAPPDATA%\unafk\`. `UNAFK_PORT` runs a second host beside an installed one for testing.
- There are no automated tests. App logs: `adb logcat -s unafk`.

## Host protocol (TCP 47800, tailnet only)

The first JSON line of a connection decides what it is.

- **Video:** `{"h","fps","kbps","display","cursor"}` → one header line `{"w","h","fps","display","screen","control","nopointer"}`, then H.264 Annex B. `cursor:false` leaves the pointer out of the picture; the header says `nopointer:true` when it did.
- **Input**, as lines on the same connection: `{"t":"m","x","y"}` move, `b` button, `s` scroll, `k` key, `u` text. `x`,`y` are 0–1 across the streamed display; outside that range is allowed during a drag.
- **Sound:** `{"audio":true}` → 48 kHz stereo 16-bit PCM.
- **Screens:** `{"cmd":"displays"|"add"|"remove"|"main", ...}` → `{"displays":[{id,name,w,h,main,virtual,x,y,pw,ph}]}`. `add` creates a virtual screen of `w`×`h`. With `"take":true` the Mac's own screens are set to show it, which moves the desktop and every window onto it; the new screen then has `seen:true` and the real screens leave the list until it is removed. `x,y,pw,ph` are the arrangement in points.
- **Updates:** `{"cmd":"app"|"apk","app":""|"android"}` → `{size,sha256,app}` and, for `apk`, the file. The echoed `app` tells a new host from an old one that only knows the headset app.

- **Refusals:** a paused host answers any first line except an update with `{"error":"paused"}` and closes. A device whose session was ended at the Mac gets `{"ended":true,"error":"ended"}` on its next video connection for a few seconds, and must not reconnect by itself.

Older hosts ignore fields they do not know. Clients must check what came back (`nopointer`, the echoed `app`, whether `add` produced a new screen) and fall back.

## Things that are easy to get wrong

- Linux display ids are Hyprland monitor ids plus one, since 0 means the main display. Hyprland has no primary display: "main" is the output at 0,0 unless a viewer picked another. Hyprland 0.55+ is configured in Lua and only takes `hl.dsp.…` dispatchers; `dispatch()` in `displays_linux.go` detects which form works. `hl.dsp.dpms({})` toggles (turns screens off): always pass `action = "on"`.

- Windows display ids are the number in the device name (`\\.\DISPLAY2` is 2), as in Settings > Display > Identify. Positions are physical pixels: the host is per-monitor DPI aware so that monitor rectangles, `SetCursorPos` and Desktop Duplication agree.
- A Windows host started from a service or a remote shell runs in session 0, which has no desktop: it reports `screen:false`, `control:false` and sends the test pattern. It must run in the signed-in user's session.
- The host's bundle id (`dev.questremote.host`) and signing identity keep their old names: the Mac's Screen Recording and Accessibility approvals are tied to them.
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

- Commit and push only when asked. The repository is public: keep keys, addresses and device serials out of it.
- Ask before installing on, or driving, a device or another computer. Never drive the headset's interface while it may be worn.
- Report what was actually tested and on which device. Much of this code has only ever been compiled.
- User-facing text is plain and short: say what a thing does, in the user's words.
