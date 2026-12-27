//! `unafk mcp`: an MCP server on standard input and output. It holds no
//! session of its own; every tool call is handed to the running unafk app,
//! which acts on the computer the user has on screen. That way the user sees
//! what an assistant does, and can stop it by turning access off.
//!
//! The tools and the link to the app are the contract in AGENTS.md under
//! "Assistants in the app (MCP)"; the Mac client's `unafk-mac mcp` is the
//! same server.

use std::io::{BufRead, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::assistant::link_file;
use crate::assistant::tools::Reply;

pub const OFF: &str = "unafk's assistant access is off, or unafk isn't open. Ask the user to open unafk on this computer and choose See the screen or See and control under Assistants, then try again.";

pub const INSTRUCTIONS: &str = "unafk shows the screen of another computer the user owns, in the unafk app on this computer. These tools act through that app, on the computer the user has on screen, and the user watches what happens. Every call needs goal: a short sentence on what the call is for, which the user sees. Start with status. Take a screenshot before you click, and again after, since windows move. Positions are pixels in the last screenshot. Use type for text and key for shortcuts; on a Mac the main modifier is cmd, on Linux and Windows it is ctrl or super. A screenshot can show private things: do not copy passwords or keys out of it.";

const GOAL: &str = "What you are trying to do with this call, in a short sentence. The user sees it.";

/// How long the app gets to answer one call. Opening a computer is the slow one.
const ANSWER_TIME: Duration = Duration::from_secs(40);
/// The longest answer read: a screenshot is well under a megabyte.
const ANSWER_MAX: usize = 16 << 20;

fn tool(name: &str, about: &str, props: Value, required: &[&str], reads: bool) -> Value {
    let mut properties = serde_json::Map::new();
    properties.insert("goal".into(), json!({"type": "string", "description": GOAL}));
    if let Value::Object(more) = props {
        properties.extend(more);
    }
    let mut needs = vec!["goal"];
    needs.extend(required);
    json!({
        "name": name,
        "description": about,
        "inputSchema": {"type": "object", "properties": properties, "required": needs},
        "annotations": {"readOnlyHint": reads, "destructiveHint": !reads, "openWorldHint": true},
    })
}

/// The ten tools, as `tools/list` gives them. Every one requires `goal`.
pub fn tools() -> Value {
    let x = json!({"type": "number", "description": "Pixels from the left of the last screenshot."});
    let y = json!({"type": "number", "description": "Pixels from the top of the last screenshot."});
    json!([
        tool("status", "What unafk has on screen, what assistants may do, and the user's computers that can be opened.", json!({}), &[], true),
        tool("screenshot", "The screen of the computer the user has open in unafk, as a picture.", json!({}), &[], true),
        tool(
            "connect",
            "Open one of the user's computers in unafk. Needs See and control.",
            json!({
                "computer": {"type": "string", "description": "The computer's name, as status lists it."},
                "screen": {"type": "number", "description": "Screen id; leave out for the main screen."},
            }),
            &["computer"],
            false,
        ),
        tool("disconnect", "Close the computer that is on screen in unafk.", json!({}), &[], false),
        tool(
            "click",
            "Click at a position.",
            json!({
                "x": x, "y": y,
                "button": {"type": "string", "enum": ["left", "right", "middle"]},
                "double": {"type": "boolean", "description": "Double-click."},
            }),
            &["x", "y"],
            false,
        ),
        tool("move", "Move the pointer without clicking, for hover menus and tooltips.", json!({"x": x, "y": y}), &["x", "y"], false),
        tool(
            "drag",
            "Press at one position, move to another and release.",
            json!({"x1": x, "y1": y, "x2": x, "y2": y}),
            &["x1", "y1", "x2", "y2"],
            false,
        ),
        tool(
            "scroll",
            "Scroll at a position, or where the pointer is.",
            json!({
                "x": x, "y": y,
                "dx": {"type": "number", "description": "Sideways."},
                "dy": {"type": "number", "description": "Positive scrolls up, negative down. About 100 is a few lines."},
            }),
            &[],
            false,
        ),
        tool("type", "Type text as it is, where the keyboard focus is.", json!({"text": {"type": "string"}}), &["text"], false),
        tool(
            "key",
            "Press a key or a shortcut: enter, esc, tab, backspace, up, f5, cmd+space, ctrl+c, ctrl+alt+t.",
            json!({"keys": {"type": "string"}}),
            &["keys"],
            false,
        ),
    ])
}

/// One assistant's conversation with the server.
pub struct Server {
    /// Where the app says how to reach it.
    file: PathBuf,
    /// The assistant's name, from `initialize`. The app writes it in its history.
    client: String,
}

impl Server {
    pub fn new(link_file: PathBuf) -> Server {
        Server { file: link_file, client: String::new() }
    }

    /// Takes one line from the assistant and gives the line to answer with,
    /// or none when there is nothing to answer.
    pub fn handle(&mut self, line: &str) -> Option<String> {
        let d: Value = serde_json::from_str(line).ok()?;
        let method = d.get("method")?.as_str()?;
        let id = d.get("id")?; // without one it is a notification: nothing to answer
        let none = json!({});
        let p = d.get("params").unwrap_or(&none);
        let result = match method {
            "initialize" => {
                self.client = p.pointer("/clientInfo/name").and_then(Value::as_str).unwrap_or("").to_string();
                json!({
                    "protocolVersion": p.get("protocolVersion").and_then(Value::as_str).unwrap_or("2025-06-18"),
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "unafk", "version": env!("CARGO_PKG_VERSION")},
                    "instructions": INSTRUCTIONS,
                })
            }
            "ping" => json!({}),
            "tools/list" => json!({"tools": tools()}),
            "tools/call" => self.call(p.get("name").and_then(Value::as_str).unwrap_or(""), p.get("arguments").unwrap_or(&none)),
            _ => return Some(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "Method not found"}}).to_string()),
        };
        Some(json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string())
    }

    fn call(&self, name: &str, args: &Value) -> Value {
        let says = |text: &str| json!({"content": [{"type": "text", "text": text}], "isError": true});
        if !tools().as_array().is_some_and(|all| all.iter().any(|t| t["name"] == name)) {
            return says("Unknown tool.");
        }
        let Some(r) = ask(&self.file, name, args, &self.client, ANSWER_TIME) else { return says(OFF) };
        let mut content = Vec::new();
        if let Some(image) = &r.image {
            content.push(json!({"type": "image", "data": image, "mimeType": r.mime.as_deref().unwrap_or("image/jpeg")}));
        }
        content.push(json!({"type": "text", "text": r.text}));
        json!({"content": content, "isError": !r.ok})
    }
}

/// Hands one call to the running app. None when the app is not there or
/// access is off. The link file is read every time: it changes whenever
/// access is turned on again.
fn ask(file: &Path, tool: &str, args: &Value, client: &str, time: Duration) -> Option<Reply> {
    let link: Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    let port = u16::try_from(link.get("port")?.as_u64()?).ok()?;
    let token = link.get("token")?.as_str()?;
    let until = Instant::now() + time;
    let mut stream = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)), Duration::from_secs(5)).ok()?;
    let body = json!({"token": token, "tool": tool, "args": args, "client": client});
    stream.write_all(format!("{body}\n").as_bytes()).ok()?;
    let mut got = Vec::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let left = until.checked_duration_since(Instant::now()).filter(|d| !d.is_zero())?;
        stream.set_read_timeout(Some(left)).ok()?;
        let n = stream.read(&mut buf).ok()?;
        if n == 0 {
            return None;
        }
        let from = got.len();
        got.extend_from_slice(&buf[..n]);
        if let Some(nl) = got[from..].iter().position(|&b| b == b'\n') {
            return serde_json::from_slice(&got[..from + nl]).ok();
        }
        if got.len() > ANSWER_MAX {
            return None;
        }
    }
}

/// The server, until standard input ends.
pub fn run() -> ! {
    let mut server = Server::new(link_file());
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if let Some(answer) = server.handle(&line) {
            // The assistant hung up: nothing left to do.
            if writeln!(out, "{answer}").and_then(|_| out.flush()).is_err() {
                break;
            }
        }
    }
    std::process::exit(0)
}

// Setting up an assistant. The window adds unafk to Claude Code or Codex with
// that tool's own command, so their settings are never read or written here.

/// The setup as JSON, for the user to paste into an assistant's settings.
/// `exe` is this program.
pub fn setup_json(exe: &Path) -> String {
    let d = json!({"mcpServers": {"unafk": {"command": exe.to_string_lossy(), "args": ["mcp"]}}});
    serde_json::to_string_pretty(&d).unwrap_or_default()
}

/// The arguments that make `cli` ("claude" or "codex") add unafk as an MCP
/// server: run `cli` with these.
pub fn add_command(cli: &str, exe: &Path) -> Vec<String> {
    let head: &[&str] = if cli == "claude" { &["mcp", "add", "--scope", "user", "unafk", "--"] } else { &["mcp", "add", "unafk", "--"] };
    let mut args: Vec<String> = head.iter().map(|s| s.to_string()).collect();
    args.push(exe.to_string_lossy().into_owned());
    args.push("mcp".into());
    args
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::assistant::link::Link;
    use crate::assistant::tools::testing::{FakeApp, scratch};
    use crate::assistant::{Access, App};

    fn say(server: &mut Server, line: Value) -> Value {
        serde_json::from_str(&server.handle(&line.to_string()).expect("an answer")).unwrap()
    }

    #[test]
    fn every_tool_requires_goal() {
        let all = tools();
        let all = all.as_array().unwrap();
        let names: Vec<&str> = all.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["status", "screenshot", "connect", "disconnect", "click", "move", "drag", "scroll", "type", "key"]);
        for t in all {
            let schema = &t["inputSchema"];
            assert_eq!(schema["required"][0], "goal", "{}", t["name"]);
            assert_eq!(schema["properties"]["goal"], json!({"type": "string", "description": GOAL}));
            // Everything required is described.
            for r in schema["required"].as_array().unwrap() {
                assert!(schema["properties"].get(r.as_str().unwrap()).is_some(), "{} {r}", t["name"]);
            }
            assert!(!t["description"].as_str().unwrap().is_empty());
        }
        let click = all.iter().find(|t| t["name"] == "click").unwrap();
        assert_eq!(click["inputSchema"]["required"], json!(["goal", "x", "y"]));
        let reads: Vec<&str> = all.iter().filter(|t| t["annotations"]["readOnlyHint"] == true).map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(reads, ["status", "screenshot"]);
        // The tools that need See and control are the ones the app treats so.
        for t in all {
            let name = t["name"].as_str().unwrap();
            assert_eq!(crate::assistant::CONTROL_TOOLS.contains(&name), t["annotations"]["readOnlyHint"] == false, "{name}");
        }
    }

    #[test]
    fn the_conversation() {
        let mut s = Server::new(scratch("mcp-none").join("assistant.json"));
        let r = say(&mut s, json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2024-11-05", "clientInfo": {"name": "claude-code", "version": "1"}}}));
        assert_eq!(r["id"], 1);
        assert_eq!(r["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(r["result"]["serverInfo"], json!({"name": "unafk", "version": env!("CARGO_PKG_VERSION")}));
        assert_eq!(r["result"]["capabilities"], json!({"tools": {}}));
        assert_eq!(r["result"]["instructions"], INSTRUCTIONS);
        assert_eq!(s.client, "claude-code");

        assert!(s.handle(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string()).is_none());
        assert!(s.handle("not json").is_none());
        assert!(s.handle("").is_none());

        assert_eq!(say(&mut s, json!({"jsonrpc": "2.0", "id": "a", "method": "ping"})), json!({"jsonrpc": "2.0", "id": "a", "result": {}}));
        let r = say(&mut s, json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}));
        assert_eq!(r["result"]["tools"], tools());
        let r = say(&mut s, json!({"jsonrpc": "2.0", "id": 3, "method": "resources/list"}));
        assert_eq!(r, json!({"jsonrpc": "2.0", "id": 3, "error": {"code": -32601, "message": "Method not found"}}));

        // No app: the assistant is told what to ask the user for.
        let r = say(&mut s, json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "status", "arguments": {"goal": "g"}}}));
        assert_eq!(r["result"], json!({"content": [{"type": "text", "text": OFF}], "isError": true}));
        let r = say(&mut s, json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "reboot", "arguments": {"goal": "g"}}}));
        assert_eq!(r["result"], json!({"content": [{"type": "text", "text": "Unknown tool."}], "isError": true}));
    }

    #[test]
    fn a_call_reaches_the_app() {
        let dir = scratch("mcp-call");
        let file = dir.join("assistant.json");
        let app = Arc::new(FakeApp::new(Access::See));
        let link = Link::at(app.clone(), file.clone());
        link.apply(Access::See);

        let mut s = Server::new(file.clone());
        say(&mut s, json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"clientInfo": {"name": "codex"}}}));
        let call = |s: &mut Server, name: &str, args: Value| {
            say(s, json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": {"name": name, "arguments": args}}))["result"].clone()
        };

        let r = call(&mut s, "status", json!({"goal": "See what is open"}));
        assert_eq!(r["isError"], false);
        assert_eq!(r["content"][0]["type"], "text");
        assert!(r["content"][0]["text"].as_str().unwrap().starts_with("Assistant access: see only."));

        // What the app refuses comes back as an error with the app's words.
        let r = call(&mut s, "status", json!({}));
        assert_eq!(r, json!({"content": [{"type": "text", "text": "Say what this call is for in goal."}], "isError": true}));
        let r = call(&mut s, "key", json!({"goal": "Copy", "keys": "ctrl+c"}));
        assert_eq!(r["isError"], true);
        assert!(r["content"][0]["text"].as_str().unwrap().contains("see the screen only"));

        let all = app.history().all();
        assert_eq!(all.len(), 3);
        assert!(all.iter().all(|r| r.client == "codex"));
        assert_eq!((all[0].goal.as_str(), all[0].ok), ("See what is open", true));
        assert_eq!((all[2].tool.as_str(), &all[2].args), ("key", &json!({"keys": "ctrl+c"})));

        // Access off: the file is gone, and so is the way in.
        link.apply(Access::Off);
        let r = call(&mut s, "status", json!({"goal": "g"}));
        assert_eq!(r["content"][0]["text"], OFF);
        assert_eq!(app.history().all().len(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_picture_comes_first_in_the_result() {
        // An app that answers with a picture, without the app.
        let dir = scratch("mcp-picture");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("assistant.json");
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        std::fs::write(&file, json!({"port": listener.local_addr().unwrap().port(), "token": "secret"}).to_string()).unwrap();
        let app = std::thread::spawn(move || {
            let (mut c, _) = listener.accept().unwrap();
            let mut line = String::new();
            std::io::BufReader::new(c.try_clone().unwrap()).read_line(&mut line).unwrap();
            let reply = Reply { ok: true, text: "1280×720.".into(), image: Some("/9j/AAAA".into()), mime: Some("image/jpeg".into()) };
            c.write_all(format!("{}\n", reply.line()).as_bytes()).unwrap();
            serde_json::from_str::<Value>(&line).unwrap()
        });
        let mut s = Server::new(file);
        let r = say(&mut s, json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "screenshot", "arguments": {"goal": "Look"}}}));
        assert_eq!(
            r["result"],
            json!({"content": [{"type": "image", "data": "/9j/AAAA", "mimeType": "image/jpeg"}, {"type": "text", "text": "1280×720."}], "isError": false})
        );
        // What went over the link is the contract's request line.
        assert_eq!(app.join().unwrap(), json!({"token": "secret", "tool": "screenshot", "args": {"goal": "Look"}, "client": ""}));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_app_that_does_not_answer_in_time() {
        let dir = scratch("mcp-slow");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("assistant.json");
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        std::fs::write(&file, json!({"port": listener.local_addr().unwrap().port(), "token": "secret"}).to_string()).unwrap();
        let started = Instant::now();
        assert!(ask(&file, "status", &json!({"goal": "g"}), "", Duration::from_millis(200)).is_none());
        assert!(started.elapsed() < Duration::from_secs(3));
        // A file that is not a link file.
        std::fs::write(&file, "{}").unwrap();
        assert!(ask(&file, "status", &json!({}), "", Duration::from_millis(200)).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn setting_up() {
        let exe = Path::new("/opt/unafk/unafk");
        let d: Value = serde_json::from_str(&setup_json(exe)).unwrap();
        assert_eq!(d, json!({"mcpServers": {"unafk": {"command": "/opt/unafk/unafk", "args": ["mcp"]}}}));
        assert!(setup_json(exe).contains('\n'));
        assert_eq!(add_command("claude", exe), ["mcp", "add", "--scope", "user", "unafk", "--", "/opt/unafk/unafk", "mcp"]);
        assert_eq!(add_command("codex", exe), ["mcp", "add", "unafk", "--", "/opt/unafk/unafk", "mcp"]);
    }
}
