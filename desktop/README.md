# unafk for Linux and Windows

The client for Linux and Windows, in Rust. It looks and behaves like the Mac
client in `apple/`: a list of your computers, a window with the picture, and
**Assistants**, which lets a coding assistant on this computer see and use
the computer you have on screen. The same binary is the bench and the script
runner.

First cut. Not there yet: sound, SSH terminals, virtual and fitted screens,
the measurements panel, self-update, an installer.

```
cargo build --release          # → target/release/unafk
target/release/unafk           # the window
target/release/unafk bench <host>
target/release/unafk mcp       # MCP server for a coding assistant
```

- `core/` (`unafk-core`): no window code. Connection and protocol
  (`wire`, `session`, `annexb`), decoding (`decode`), key names (`keys`),
  still pictures (`snapshot`), the device list (`tailnet`), measurements
  (`metrics`, `probe`, `sessionlog`), script steps (`drive`), and the
  assistant side (`assistant`, `mcp`).
- `app/` (`unafk`): the window (`ui`, egui on wgpu) and the commands (`cli`).

## Commands

The same commands, steps and JSON lines as `unafk-mac`; see "Testbench" and
"Controlling a computer from the command line" in `AGENTS.md`.

```
unafk hosts                               # this user's computers, and which run the host
unafk displays <host>
unafk bench <host> --seconds 10           # stream, print one JSON line per event
unafk bench <host> --probe 20 --quiet     # also time input to picture; moves the host's pointer
unafk do <host> 'shot /tmp/a.png'         # look, click, type; one JSON line per step
unafk drive <host> < steps.txt
unafk selftest                            # this build's own parsing, without a host
```

Besides the Mac's fields, `first_frame` and `summary` say which `decoder`
was used. Every session also writes its lines to
`~/.local/state/unafk/client-logs/` on Linux and
`%LOCALAPPDATA%\unafk-client\logs\` on Windows; the file is named after the
time in UTC and the host.

## Needs

- Rust (stable) and a C compiler with libclang, for the ffmpeg bindings.
- ffmpeg's libraries, version 8 or newer (`libavcodec`, `libavutil`), with
  their headers. Pictures are decoded on the GPU through VAAPI on Linux and
  D3D11VA on Windows, and in software when that fails.
  `UNAFK_DECODER=software` skips the GPU.
- Tailscale on the computer, signed in as the user who owns the hosts.

## Checking a change

`cargo build`, `cargo clippy --all-targets -- -D warnings` and `cargo test`
in this folder. Then try it against a host and say which.

## Building on Windows

Tried on Windows 11 with the MSVC toolchain:

- LLVM (`winget install LLVM.LLVM`), and `LIBCLANG_PATH` set to its `bin`
  folder, for the ffmpeg bindings.
- A *shared* ffmpeg build, 8 or newer, with headers and import libraries
  (`winget install Gyan.FFmpeg.Shared`). Set `FFMPEG_DIR` to its folder and
  put its `bin` on `PATH`: the program needs the DLLs there when it runs.

Decoding with D3D11VA costs about 10 ms a picture at 1440p, nearly all of it
the copy from the GPU to memory. Showing the GPU's texture without that copy
is the fix, and is not done.

## The window

- Size and picture preset are kept in `~/.config/unafk/client.json`
  (`%APPDATA%\unafk-client\client.json` on Windows).
- Keys go to the computer on screen by position while the picture has the
  keyboard. Shortcuts the desktop itself takes (on Hyprland, its own Super
  bindings) never reach the window.
- For trying things:
  - `UNAFK_HOSTS=name=address,…` adds computers to the list.
  - `UNAFK_OPEN=address` or `address/3` opens a computer, or its screen 3, at start.
  - `UNAFK_VIEW_ONLY=1` sends no input at all, and caps assistants at See the screen.
  - `UNAFK_FAKE_HISTORY=1` puts a few made-up rows in Assistant history.
