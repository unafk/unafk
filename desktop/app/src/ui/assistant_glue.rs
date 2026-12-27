//! Everything the window calls in the assistant link and the MCP setup, in
//! one place. Those parts are written by someone else and were not in this
//! tree yet, so they have stand-ins here.
//!
//! LEAD: at the merge, replace the three stand-ins below with the real ones;
//! nothing else in `ui/` names them.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

use unafk_core::assistant::{Access, App};

use super::model::Model;

// LEAD: delete this struct and write
// `pub use unafk_core::assistant::link::Link;`
// The window calls `Link::new(app)`, `apply(access)` whenever the access
// changes (also back to Off), and `stop()` when it closes.
pub struct Link;

impl Link {
    pub fn new(_app: Arc<dyn App>) -> Link {
        Link
    }

    pub fn apply(&self, _access: Access) {}

    pub fn stop(&self) {}
}

// LEAD: replace the body with `unafk_core::mcp::setup_json(exe)`.
fn setup_json(exe: &Path) -> String {
    let setup = serde_json::json!({"mcpServers": {"unafk": {"command": exe.to_string_lossy(), "args": ["mcp"]}}});
    serde_json::to_string_pretty(&setup).unwrap_or_default()
}

// LEAD: replace the body with `unafk_core::mcp::add_command(cli, exe)`. This
// file takes the result to be the arguments for `cli`, without `cli` itself.
// If the real one starts with the program, drop the first one in `add`.
fn add_command(cli: &str, exe: &Path) -> Vec<String> {
    let mut args: Vec<String> = match cli {
        "claude" => vec!["mcp", "add", "--scope", "user", "unafk", "--"],
        _ => vec!["mcp", "add", "unafk", "--"],
    }
    .into_iter()
    .map(String::from)
    .collect();
    args.push(exe.to_string_lossy().into_owned());
    args.push("mcp".into());
    args
}

/// This program, which is also the MCP server.
fn exe() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("unafk"))
}

/// The setup for an assistant that is neither Claude Code nor Codex, as JSON.
pub fn setup() -> String {
    setup_json(&exe())
}

fn home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).filter(|h| !h.is_empty()).map(PathBuf::from)
}

/// Where an assistant's command line tool is, if it is installed: the usual
/// places under the home folder first, then the search path.
fn find(cli: &str, home: Option<&Path>, path: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let names: Vec<String> = if cfg!(windows) { vec![format!("{cli}.exe"), format!("{cli}.cmd")] } else { vec![cli.to_string()] };
    let mut folders: Vec<PathBuf> = Vec::new();
    if let Some(home) = home {
        folders.extend([home.join(".claude").join("local"), home.join(".local").join("bin"), home.join(".npm-global").join("bin")]);
    }
    if let Some(path) = path {
        folders.extend(std::env::split_paths(path));
    }
    folders.iter().flat_map(|f| names.iter().map(move |n| f.join(n))).find(|p| p.is_file())
}

fn name_of(cli: &str) -> &'static str {
    if cli == "claude" { "Claude Code" } else { "Codex" }
}

/// What to tell the user after the tool ran.
fn verdict(cli: &str, success: bool, said: &str) -> String {
    let name = name_of(cli);
    if success {
        format!("Added to {name}. Start a new session there to use it.")
    } else if said.contains("already exists") {
        format!("{name} already has unafk.")
    } else {
        format!("{name} said no: {}", said.lines().find(|l| !l.trim().is_empty()).unwrap_or("no reason given"))
    }
}

/// Adds unafk to Claude Code (`claude`) or Codex (`codex`) with that tool's
/// own command, so its settings are never read or written here. The result
/// shows up as the model's note.
pub fn add(model: Arc<Model>, cli: &'static str) {
    let home = home();
    let Some(program) = find(cli, home.as_deref(), std::env::var_os("PATH").as_deref()) else {
        model.set_note(&format!("Could not find {cli} on this computer. Copy the setup instead."));
        return;
    };
    let args = add_command(cli, &exe());
    let run = move || {
        let mut command = Command::new(program);
        command.args(args).stdin(Stdio::null());
        if let Some(home) = home {
            command.current_dir(home);
        }
        let text = match command.output() {
            Ok(out) => {
                let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
                verdict(cli, out.status.success(), &said)
            }
            Err(_) => format!("Could not run {cli}."),
        };
        model.set_note(&text);
    };
    let _ = std::thread::Builder::new().name("unafk-add".into()).spawn(run);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_setup_names_this_program() {
        let v: serde_json::Value = serde_json::from_str(&setup_json(Path::new("/opt/unafk/unafk"))).unwrap();
        assert_eq!(v["mcpServers"]["unafk"]["command"], "/opt/unafk/unafk");
        assert_eq!(v["mcpServers"]["unafk"]["args"][0], "mcp");
    }

    #[test]
    fn the_commands_that_add_it() {
        let exe = Path::new("/opt/unafk/unafk");
        assert_eq!(add_command("claude", exe), ["mcp", "add", "--scope", "user", "unafk", "--", "/opt/unafk/unafk", "mcp"]);
        assert_eq!(add_command("codex", exe), ["mcp", "add", "unafk", "--", "/opt/unafk/unafk", "mcp"]);
    }

    #[test]
    fn what_the_user_is_told() {
        assert_eq!(verdict("claude", true, ""), "Added to Claude Code. Start a new session there to use it.");
        assert_eq!(verdict("codex", false, "MCP server unafk already exists"), "Codex already has unafk.");
        assert_eq!(verdict("codex", false, "\nerror: no\nmore"), "Codex said no: error: no");
        assert_eq!(verdict("claude", false, ""), "Claude Code said no: no reason given");
    }

    #[test]
    fn a_tool_that_is_not_installed() {
        let nowhere = std::env::temp_dir().join("unafk-no-such-folder");
        assert_eq!(find("claude", Some(&nowhere), None), None);
        assert_eq!(find("claude", None, None), None);
    }
}
