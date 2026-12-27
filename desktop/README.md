# unafk for Linux and Windows

The client for Linux and Windows, in Rust. It looks and behaves like the Mac
client in `apple/`: a list of your computers, a window with the picture, and
**Assistants**, which lets a coding assistant on this computer see and use
the computer you have on screen. The same binary is the bench and the script
runner. Being built: see the top of each file for what is there.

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
