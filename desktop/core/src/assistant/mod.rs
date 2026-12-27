//! Assistants in the app: a coding assistant on this computer works on the
//! computer the user has on screen, through the running app. The contract is
//! in AGENTS.md under "Assistants in the app (MCP)"; the Mac client follows
//! the same one.
//!
//! `link` is the loopback server in the app, `tools` runs a call against the
//! app, `history` keeps what was run, and `crate::mcp` is the MCP server that
//! hands calls to the app.

pub mod history;
pub mod link;
pub mod tools;

use std::path::PathBuf;

use crate::session::Session;
use crate::tailnet::Computer;
pub use history::{History, Record};

/// What an assistant may do through the app. Off every time the app starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Off,
    See,
    Control,
}

impl Access {
    pub const ALL: [Access; 3] = [Access::Off, Access::See, Access::Control];

    pub fn label(self) -> &'static str {
        match self {
            Access::Off => "Off",
            Access::See => "See the screen",
            Access::Control => "See and control",
        }
    }
}

/// The widest picture an assistant is given. Positions it sends back are
/// pixels in that picture.
pub const MAX_WIDTH: u32 = 1280;

/// The tools that need See and control.
pub const CONTROL_TOOLS: [&str; 8] = ["connect", "disconnect", "click", "move", "drag", "scroll", "type", "key"];

/// What is on screen in the app.
#[derive(Clone, Debug, Default)]
pub struct OnScreen {
    pub computer: String,
    pub os: String,
    /// The screen's name; empty for the main one.
    pub screen: String,
}

/// What the assistant side needs from the app. The window implements it;
/// every method may be called from any thread.
pub trait App: Send + Sync {
    fn access(&self) -> Access;
    /// The user's computers, as the list shows them.
    fn computers(&self) -> Vec<Computer>;
    /// The session on screen, once it has a picture.
    fn session(&self) -> Option<Session>;
    fn on_screen(&self) -> Option<OnScreen>;
    /// Opens a computer in the window, as if the user had clicked it, and
    /// waits until it shows a picture. The error is in words for the assistant.
    fn connect(&self, address: &str, display: u32) -> Result<(), String>;
    fn disconnect(&self);
    /// A short line the window shows the user: "Assistant clicked".
    fn note(&self, text: &str);
    fn history(&self) -> &History;
}

/// Where the running app says how to reach it: `{"port":…,"token":"…"}`. The
/// file exists only while access is on, and only this user can read it.
pub fn link_file() -> PathBuf {
    #[cfg(windows)]
    {
        let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        base.join("unafk-client").join("assistant.json")
    }
    #[cfg(not(windows))]
    {
        let base = match std::env::var_os("XDG_RUNTIME_DIR") {
            Some(d) if !d.is_empty() => PathBuf::from(d).join("unafk"),
            _ => PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/state/unafk"),
        };
        base.join("assistant.json")
    }
}
