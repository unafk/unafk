//! What the Linux and Windows client is made of, without a window: the
//! connection to a host, decoding, input, and the assistant side. The
//! protocol is described in AGENTS.md at the top of the repository.

pub mod annexb;
pub mod assistant;
pub mod decode;
pub mod drive;
pub mod keys;
pub mod mcp;
pub mod metrics;
pub mod probe;
pub mod session;
pub mod sessionlog;
pub mod snapshot;
pub mod tailnet;
pub mod wire;

pub use decode::Frame;
pub use session::{Event, Session, Timing};
pub use wire::{HostDisplay, StreamHeader, StreamRequest, PORT};
