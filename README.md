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
</p>

<p align="center">
  <a href="https://contrib.run/drive/karvidsson/unafk"><img src="https://contrib.run/shield/karvidsson/unafk/race.svg" alt="contrib.run: race this repo"></a>
  <a href="https://unafk.app"><img src="https://img.shields.io/badge/site-unafk.app-FF5C1A" alt="Site: unafk.app"></a>
  <img src="https://img.shields.io/badge/host-macOS%2013%2B-2F2F2F?logo=apple&logoColor=white" alt="Host: macOS 13 or later">
  <img src="https://img.shields.io/badge/apps-Android%20%C2%B7%20Meta%20Quest-2F2F2F?logo=android&logoColor=white" alt="Apps: Android and Meta Quest">
  <a href="https://tailscale.com"><img src="https://img.shields.io/badge/network-Tailscale-2F2F2F?logo=tailscale&logoColor=white" alt="Network: Tailscale"></a>
  <a href="https://github.com/karvidsson/unafk/commits/main"><img src="https://img.shields.io/github/last-commit/karvidsson/unafk?color=2F2F2F" alt="Last commit"></a>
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

- **The host** runs on the computer you want to reach. It lives in the Mac's
  menu bar, shows who is connected, and lets you end a session from the Mac.
- **The phone app** turns an Android phone with a monitor, keyboard and mouse
  attached into a desk for your other computers. It also works on the phone's
  own screen.
- **The Meta Quest headset app** puts the computer's screens in front of you,
  as windows or in an immersive workspace.

Tailscale is built into both apps. Signing in to your tailnet is the only
setup, and it is also the whole access model: the host answers only devices
that belong to the same Tailscale user.

Download the host at **[unafk.app](https://unafk.app)**, or build everything
from this repository.

> **Status: working proof of concept.** The host runs on macOS only. Much of
> the code has been used by one person on a handful of devices. See
> [Known gaps](#known-gaps).

Not affiliated with Meta or Tailscale.

## What it does

- Lists the computers on your tailnet that run the host; pick one to open it.
- Streams the screen as hardware-encoded H.264, up to 1440p at 60 frames per
  second on a direct connection.
- Sends mouse, scroll and keyboard. On the phone: an attached keyboard and
  mouse, or fingers. In the Meta Quest headset: controllers, hands, the on-screen
  keyboard, or a Bluetooth keyboard and mouse.
- Plays the computer's sound.
- Adds screens to the Mac that exist only for the viewer, sized to fit the
  monitor in front of you, and removes them when you leave.
- Switches between computers and screens from the keyboard.
- Shows at the Mac that someone is connected: an orange frame around the
  screen, the device's name, and an **End** button. Ctrl+Option+Esc ends every
  session.

## Layout

| Path | What it is |
| --- | --- |
| `host/` | The program on the computer being controlled (macOS). Go, with Objective-C for displays, input and the menu bar interface. |
| `host-rs/` | The host in Rust, for Windows so far. |
| `host/capture/` | `unafk-capture`, the helper the host starts per session: ScreenCaptureKit capture, VideoToolbox encoding, system audio. |
| `android/` | The phone app. Kotlin, plain Android views. |
| `app/` | The Meta Quest headset app. Kotlin: 2D windows that Horizon OS places, and an immersive workspace built on Meta Spatial SDK. |
| `shared/` | Code both apps use: Tailscale sign-in, the device list, the stream, sound and self-update. |
| `tsbridge/` | Go library that runs a Tailscale node inside the apps (`tsnet`). Built into `app/libs/tsbridge.aar` with gomobile. |
| `scripts/` | Build scripts. |

## Requirements

- A Mac on macOS 13 or later to be controlled, with the Tailscale app signed
  in. `ffmpeg` from Homebrew is used only for the test pattern shown when
  Screen Recording is not allowed.
- An Android phone, or a Meta Quest headset in developer mode.
- To build: Go, `gomobile` and `gobind`, JDK 21, the Android SDK with an NDK,
  and the Xcode command line tools.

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
```

The first time it opens, the host walks you through the two things macOS has
to allow, **Screen Recording** and **Accessibility**, and offers to start at
login. After that it stays in the menu bar. It logs to
`~/Library/Logs/unafk-host.log`.

`./scripts/publish-app.sh` offers the built apps through the host on the same
Mac; each app's **Update app** button then installs them without a cable.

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

While the host runs it keeps the Mac's display awake, because a sleeping
display captures as black and then locks. **Keep awake** in the host's menu
turns that off.

## Protocol

Everything goes over TCP port 47800 on the host's Tailscale address. The first
line a client sends says what the connection is for.

**Video and input** — `{"h":1440,"fps":60,"kbps":20000,"display":0,"cursor":true}`

1. host → client: one JSON line,
   `{"display":3,"w":2560,"h":1440,"fps":60,"screen":true,"control":true}`
2. host → client: raw H.264 (Annex B) until the connection closes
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
- Anyone who can use one of your signed-in devices can control the Mac,
  including while it is unlocked and unattended. The frame on the Mac's screen
  shows that it is happening; it does not prevent it.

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

- The download is the macOS host, for Apple silicon. The Linux host is for
  Hyprland only and is built from source (`scripts/install-host-linux.sh`).
  The Windows host is new and built from source
  (`scripts/install-host-windows.ps1`); it has no virtual screens yet.
- The macOS download is not signed with an Apple Developer ID, so macOS asks
  you to allow it by hand the first time.
- There are no automated tests.
- Virtual screens use `CGVirtualDisplay`, a macOS class Apple does not
  document. It may stop working in a future macOS release. Virtual screens
  disappear when the host quits.
- Video travels over TCP at a fixed bitrate. On a relayed Tailscale connection
  the app asks for 720p at 3 Mbit/s and plays no sound, but nothing adapts
  during a session.
- Sound is uncompressed and keeps playing on the Mac's own speakers too.
- If the headset sleeps during the Tailscale sign-in, the app stays on the QR
  code; restart the app after approving.
- On Pixel phones running Android 15 or later, a debug build shows a "not
  16 KB compatible" dialog at launch. It does not apply to Quest.

## Licence

MIT, see [LICENSE](LICENSE). The apps embed [Tailscale](https://github.com/tailscale/tailscale)
(BSD 3-Clause) and use [ZXing](https://github.com/zxing/zxing) (Apache 2.0).
The interface is set in Inter Tight and IBM Plex Mono, both under the SIL
Open Font License. Icons are from [Lucide](https://lucide.dev) (ISC).
