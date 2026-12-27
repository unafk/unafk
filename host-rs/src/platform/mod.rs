//! What differs per system. Each system's module offers the same functions:
//! paths, displays, video and sound capture, input, keeping the screen awake.
//! Only Windows exists so far; macOS and Linux still use the Go host in
//! `host/`.

#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::*;

#[cfg(not(windows))]
compile_error!("the Rust host runs on Windows only so far; use the Go host in host/ on macOS and Linux");
