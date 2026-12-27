//! Runs one assistant call against the app: checks what assistants may do,
//! checks that the call says what it is for, does it on the session the user
//! has on screen, and writes it in the history. The contract is in AGENTS.md
//! under "Assistants in the app (MCP)".

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::history::now_utc;
use super::{Access, App, CONTROL_TOOLS, MAX_WIDTH, Record};
use crate::decode::Frame;
use crate::session::Session;
use crate::{keys, snapshot};

pub const ACCESS_OFF: &str = "Assistant access is off in unafk.";
pub const SEE_ONLY: &str = "unafk lets assistants see the screen only. The user can change that under Assistants in unafk.";
pub const NO_GOAL: &str = "Say what this call is for in goal.";
pub const NO_SCREEN: &str = "No computer is on screen in unafk. Use status to see the computers, then connect.";
pub const UNKNOWN_TOOL: &str = "Unknown tool.";

/// What a call gives back. As JSON it is the reply line of the link.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Reply {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub text: String,
    /// A screenshot, as base64.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
}

impl Reply {
    pub fn ok(text: impl Into<String>) -> Reply {
        Reply { ok: true, text: text.into(), image: None, mime: None }
    }

    pub fn fail(text: impl Into<String>) -> Reply {
        Reply { ok: false, text: text.into(), image: None, mime: None }
    }

    /// The reply as one line of JSON, without the newline.
    pub fn line(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{\"ok\":false}".into())
    }
}

/// The part of a session the tools use. It is a trait so the tests can stand
/// in for a host.
trait Screen {
    fn latest(&self) -> Option<Arc<Frame>>;
    fn move_to(&self, x: f64, y: f64);
    fn button(&self, b: u8, down: bool, x: f64, y: f64);
    fn scroll(&self, dx: f64, dy: f64);
    fn key(&self, code: u32, down: bool, meta: u32);
    fn text(&self, s: &str);
}

impl Screen for Session {
    fn latest(&self) -> Option<Arc<Frame>> {
        Session::latest(self)
    }
    fn move_to(&self, x: f64, y: f64) {
        Session::move_to(self, x, y)
    }
    fn button(&self, b: u8, down: bool, x: f64, y: f64) {
        Session::button(self, b, down, x, y)
    }
    fn scroll(&self, dx: f64, dy: f64) {
        Session::scroll(self, dx, dy)
    }
    fn key(&self, code: u32, down: bool, meta: u32) {
        Session::key(self, code, down, meta)
    }
    fn text(&self, s: &str) {
        Session::text(self, s)
    }
}

/// Asked again whenever a tool needs the screen: `connect` changes it.
type Screens<'a> = &'a dyn Fn() -> Option<Box<dyn Screen>>;

/// Runs one tool for an assistant and adds it to the history, refused or
/// not. `client` is the assistant's name, empty when not known. Takes as long
/// as the tool does: call it off the thread that draws.
pub fn call(app: &dyn App, tool: &str, args: &Value, client: &str) -> Reply {
    recorded(app, &|| app.session().map(|s| Box::new(s) as Box<dyn Screen>), tool, args, client)
}

fn recorded(app: &dyn App, screens: Screens, tool: &str, args: &Value, client: &str) -> Reply {
    let started = Instant::now();
    let t = now_utc();
    let none = Map::new();
    let given = args.as_object().unwrap_or(&none);
    let goal = given.get("goal").and_then(Value::as_str).unwrap_or("").trim();
    let reply = answer(app, screens, tool, given, goal);
    let mut kept = given.clone();
    kept.remove("goal");
    // The record gets the line the assistant got, never the picture.
    app.history().add(Record {
        n: 0,
        t,
        tool: tool.to_string(),
        args: Value::Object(kept),
        goal: goal.to_string(),
        ok: reply.ok,
        text: reply.text.clone(),
        ms: started.elapsed().as_millis() as u64,
        computer: app.on_screen().map(|o| o.computer).unwrap_or_default(),
        client: client.to_string(),
    });
    reply
}

fn pause(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

fn answer(app: &dyn App, screens: Screens, tool: &str, a: &Map<String, Value>, goal: &str) -> Reply {
    let access = app.access();
    if access == Access::Off {
        return Reply::fail(ACCESS_OFF);
    }
    if CONTROL_TOOLS.contains(&tool) && access != Access::Control {
        return Reply::fail(SEE_ONLY);
    }
    if goal.is_empty() {
        return Reply::fail(NO_GOAL);
    }
    let num = |k: &str| a.get(k).and_then(Value::as_f64);
    let text = |k: &str| a.get(k).and_then(Value::as_str);

    // The session and the picture size, for the tools that need a screen.
    let s = screens();
    let frame = s.as_ref().and_then(|s| s.latest());
    // A position in the last screenshot → 0–1 across the screen.
    let spot = |kx: &str, ky: &str| -> Option<(f64, f64)> {
        let (x, y, f) = (num(kx)?, num(ky)?, frame.as_ref()?);
        let (w, h) = snapshot::fitted(f.w, f.h, MAX_WIDTH);
        let (fx, fy) = (x / w as f64, y / h as f64);
        ((0.0..=1.0).contains(&fx) && (0.0..=1.0).contains(&fy)).then_some((fx, fy))
    };

    match tool {
        "status" => Reply::ok(status(app, frame.as_deref())),

        "connect" => {
            let want = text("computer").unwrap_or("").to_lowercase();
            if want.is_empty() {
                return Reply::fail("connect needs a computer name.");
            }
            let found = app.computers().into_iter().find(|c| c.name.to_lowercase() == want && c.host == Some(true));
            let Some(c) = found else {
                return Reply::fail(format!("No computer called {want} runs the host. Use status to see the names."));
            };
            let display = num("screen").unwrap_or(0.0).max(0.0) as u32;
            if let Err(why) = app.connect(&c.address, display) {
                return Reply::fail(why);
            }
            app.note(&format!("Assistant connected to {}", c.name));
            let now = screens().and_then(|s| s.latest());
            Reply::ok(format!("Connected to {}. {}", c.name, status(app, now.as_deref())))
        }

        "disconnect" => {
            app.disconnect();
            Reply::ok("Disconnected.")
        }

        "screenshot" => {
            let Some(s) = s else { return Reply::fail(NO_SCREEN) };
            // A frame from after the last action, if one comes; a still
            // screen sends none, and then the newest is what it looks like.
            pause(250);
            let Some(shot) = s.latest().and_then(|f| snapshot::jpeg(&f, MAX_WIDTH).ok()) else {
                return Reply::fail("No picture yet.");
            };
            Reply {
                ok: true,
                text: format!("{}×{}. Positions for click, move, drag and scroll are pixels in this picture.", shot.w, shot.h),
                image: Some(base64(&shot.data)),
                mime: Some("image/jpeg".into()),
            }
        }

        "move" | "click" => {
            let Some(s) = s else { return Reply::fail(NO_SCREEN) };
            let Some((x, y)) = spot("x", "y") else {
                return Reply::fail(format!("{tool} needs x and y inside the last screenshot."));
            };
            s.move_to(x, y);
            if tool == "move" {
                app.note("Assistant moved the pointer");
                return Reply::ok("Moved.");
            }
            let b = match text("button").unwrap_or("left").to_lowercase().as_str() {
                "left" => 0,
                "right" => 1,
                "middle" => 2,
                _ => return Reply::fail("button is left, right or middle."),
            };
            pause(40);
            let times = if a.get("double").and_then(Value::as_bool) == Some(true) { 2 } else { 1 };
            for _ in 0..times {
                s.button(b, true, x, y);
                pause(40);
                s.button(b, false, x, y);
                pause(60);
            }
            app.note("Assistant clicked");
            Reply::ok("Clicked. Take a screenshot to see the result.")
        }

        "drag" => {
            let Some(s) = s else { return Reply::fail(NO_SCREEN) };
            let (Some((x1, y1)), Some((x2, y2))) = (spot("x1", "y1"), spot("x2", "y2")) else {
                return Reply::fail("drag needs x1, y1, x2, y2 inside the last screenshot.");
            };
            s.move_to(x1, y1);
            pause(40);
            s.button(0, true, x1, y1);
            // In steps: a program that follows a drag wants to see it move.
            for i in 1..=12 {
                pause(20);
                let f = i as f64 / 12.0;
                s.move_to(x1 + (x2 - x1) * f, y1 + (y2 - y1) * f);
            }
            pause(40);
            s.button(0, false, x2, y2);
            app.note("Assistant dragged");
            Reply::ok("Dragged.")
        }

        "scroll" => {
            let Some(s) = s else { return Reply::fail(NO_SCREEN) };
            if let Some((x, y)) = spot("x", "y") {
                s.move_to(x, y);
                pause(40);
            }
            s.scroll(num("dx").unwrap_or(0.0), num("dy").unwrap_or(0.0));
            app.note("Assistant scrolled");
            Reply::ok("Scrolled.")
        }

        "type" => {
            let Some(s) = s else { return Reply::fail(NO_SCREEN) };
            let Some(given) = text("text").filter(|t| !t.is_empty()) else {
                return Reply::fail("type needs text.");
            };
            // A little at a time, so a slow program does not lose any.
            let chars: Vec<char> = given.chars().collect();
            for chunk in chars.chunks(20) {
                s.text(&chunk.iter().collect::<String>());
                pause(30);
            }
            app.note("Assistant typed");
            Reply::ok(format!("Typed {} characters.", chars.len()))
        }

        "key" => {
            let Some(s) = s else { return Reply::fail(NO_SCREEN) };
            let Some((keys, presses)) = text("keys").and_then(|k| Some((k, keys::combo(k)?))) else {
                return Reply::fail("Unknown key or shortcut. Examples: enter, esc, tab, cmd+space, ctrl+alt+t, f5.");
            };
            for p in presses {
                s.key(p.code, p.down, p.meta);
                pause(25);
            }
            app.note(&format!("Assistant pressed {keys}"));
            Reply::ok(format!("Pressed {keys}."))
        }

        _ => Reply::fail(UNKNOWN_TOOL),
    }
}

/// What an assistant is told about the app.
fn status(app: &dyn App, frame: Option<&Frame>) -> String {
    let mut lines = vec![format!(
        "Assistant access: {}.",
        if app.access() == Access::Control { "see and control" } else { "see only" }
    )];
    match (app.on_screen(), frame) {
        (Some(on), Some(f)) => {
            let (w, h) = snapshot::fitted(f.w, f.h, MAX_WIDTH);
            let os = if on.os.is_empty() { String::new() } else { format!(" ({})", on.os) };
            let screen = if on.screen.is_empty() { String::new() } else { format!(", screen {}", on.screen) };
            lines.push(format!("On screen: {}{os}{screen}. Screenshots are {w}×{h}.", on.computer));
        }
        _ => lines.push("No computer is on screen.".into()),
    }
    let ready: Vec<String> =
        app.computers().iter().filter(|c| c.host == Some(true)).map(|c| format!("{} ({})", c.name, c.os)).collect();
    lines.push(format!(
        "Computers that can be opened: {}.",
        if ready.is_empty() { "none".to_string() } else { ready.join(", ") }
    ));
    lines.join("\n")
}

/// Standard base64 with padding. Small enough not to be worth a crate.
fn base64(data: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(ABC[(n >> 18) as usize & 63] as char);
        out.push(ABC[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { ABC[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { ABC[n as usize & 63] as char } else { '=' });
    }
    out
}

/// An app that is not there, for the tests here and in `link` and `mcp`.
#[cfg(test)]
pub(crate) mod testing {
    use std::sync::Mutex;

    use super::*;
    use crate::assistant::{History, OnScreen};
    use crate::tailnet::Computer;

    pub struct FakeApp {
        pub access: Mutex<Access>,
        pub computers: Vec<Computer>,
        pub on: Mutex<Option<OnScreen>>,
        pub history: History,
        pub notes: Mutex<Vec<String>>,
        /// What `connect` was asked for.
        pub connects: Mutex<Vec<(String, u32)>>,
        pub connect_fails: Option<String>,
    }

    /// A folder of its own for a test's link file. The test removes it.
    pub fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("unafk-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    impl FakeApp {
        pub fn new(access: Access) -> FakeApp {
            let computer = |name: &str, n: u8, host: bool| Computer {
                name: name.into(),
                address: format!("192.0.2.{n}"),
                os: "linux".into(),
                online: true,
                host: Some(host),
                ssh: None,
            };
            FakeApp {
                access: Mutex::new(access),
                computers: vec![computer("studio", 1, true), computer("attic", 2, false)],
                on: Mutex::new(None),
                history: History::new(),
                notes: Mutex::new(Vec::new()),
                connects: Mutex::new(Vec::new()),
                connect_fails: None,
            }
        }
    }

    impl App for FakeApp {
        fn access(&self) -> Access {
            *self.access.lock().unwrap()
        }
        fn computers(&self) -> Vec<Computer> {
            self.computers.clone()
        }
        fn session(&self) -> Option<Session> {
            None
        }
        fn on_screen(&self) -> Option<OnScreen> {
            self.on.lock().unwrap().clone()
        }
        fn connect(&self, address: &str, display: u32) -> Result<(), String> {
            self.connects.lock().unwrap().push((address.to_string(), display));
            match &self.connect_fails {
                Some(why) => Err(why.clone()),
                None => Ok(()),
            }
        }
        fn disconnect(&self) {
            *self.on.lock().unwrap() = None;
        }
        fn note(&self, text: &str) {
            self.notes.lock().unwrap().push(text.to_string());
        }
        fn history(&self) -> &History {
            &self.history
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use serde_json::json;

    use super::testing::FakeApp;
    use super::*;
    use crate::assistant::OnScreen;

    /// A screen with one grey picture that writes down what it is sent.
    struct FakeScreen {
        frame: Arc<Frame>,
        sent: Mutex<Vec<String>>,
    }

    impl Screen for Arc<FakeScreen> {
        fn latest(&self) -> Option<Arc<Frame>> {
            Some(self.frame.clone())
        }
        fn move_to(&self, x: f64, y: f64) {
            self.sent.lock().unwrap().push(format!("m {x:.3} {y:.3}"));
        }
        fn button(&self, b: u8, down: bool, x: f64, y: f64) {
            self.sent.lock().unwrap().push(format!("b {b} {down} {x:.3} {y:.3}"));
        }
        fn scroll(&self, dx: f64, dy: f64) {
            self.sent.lock().unwrap().push(format!("s {dx} {dy}"));
        }
        fn key(&self, code: u32, down: bool, meta: u32) {
            self.sent.lock().unwrap().push(format!("k {code} {down} {meta}"));
        }
        fn text(&self, s: &str) {
            self.sent.lock().unwrap().push(format!("u {s}"));
        }
    }

    /// 2560×1440, so a screenshot is 1280×720 and positions are halved.
    fn screen() -> Arc<FakeScreen> {
        let (w, h) = (2560u32, 1440u32);
        let mut nv12 = vec![126u8; (w * h) as usize];
        nv12.extend(vec![128u8; (w * h / 2) as usize]);
        Arc::new(FakeScreen { frame: Arc::new(Frame { w, h, nv12 }), sent: Mutex::new(Vec::new()) })
    }

    fn app_with_screen(access: Access) -> (FakeApp, Arc<FakeScreen>) {
        let app = FakeApp::new(access);
        *app.on.lock().unwrap() = Some(OnScreen { computer: "studio".into(), os: "linux".into(), screen: String::new() });
        (app, screen())
    }

    fn run(app: &FakeApp, s: &Arc<FakeScreen>, tool: &str, args: Value) -> Reply {
        let s = s.clone();
        recorded(app, &move || Some(Box::new(s.clone()) as Box<dyn Screen>), tool, &args, "claude-code")
    }

    fn sent(s: &Arc<FakeScreen>) -> Vec<String> {
        s.sent.lock().unwrap().clone()
    }

    #[test]
    fn a_call_needs_a_goal() {
        let (app, s) = app_with_screen(Access::Control);
        for args in [json!({"x": 10, "y": 10}), json!({"x": 10, "y": 10, "goal": "  "}), json!({"x": 10, "y": 10, "goal": 7}), json!(null)] {
            let r = run(&app, &s, "click", args);
            assert_eq!((r.ok, r.text.as_str()), (false, NO_GOAL));
        }
        let r = run(&app, &s, "status", json!({}));
        assert_eq!((r.ok, r.text.as_str()), (false, NO_GOAL));
        // Nothing was done, and every refusal is in the history.
        assert!(sent(&s).is_empty());
        assert!(app.notes.lock().unwrap().is_empty());
        let all = app.history.all();
        assert_eq!(all.len(), 5);
        assert!(all.iter().all(|r| !r.ok && r.goal.is_empty() && r.text == NO_GOAL));
        assert_eq!(all[0].args, json!({"x": 10, "y": 10}));
    }

    #[test]
    fn access_decides_what_runs() {
        let (app, s) = app_with_screen(Access::Off);
        let r = run(&app, &s, "status", json!({"goal": "look"}));
        assert_eq!((r.ok, r.text.as_str()), (false, ACCESS_OFF));

        *app.access.lock().unwrap() = Access::See;
        for tool in CONTROL_TOOLS {
            let r = run(&app, &s, tool, json!({"goal": "try", "x": 1, "y": 1, "text": "a", "keys": "enter", "computer": "studio"}));
            assert_eq!((r.ok, r.text.as_str()), (false, SEE_ONLY), "{tool}");
        }
        assert!(sent(&s).is_empty());
        assert!(app.connects.lock().unwrap().is_empty());
        assert!(app.on_screen().is_some(), "disconnect was refused");

        let r = run(&app, &s, "status", json!({"goal": "look"}));
        assert!(r.ok);
        assert_eq!(
            r.text,
            "Assistant access: see only.\nOn screen: studio (linux). Screenshots are 1280×720.\nComputers that can be opened: studio (linux)."
        );
        assert!(run(&app, &s, "screenshot", json!({"goal": "look"})).ok);
        assert_eq!(app.history.all().len(), 1 + CONTROL_TOOLS.len() + 2);
    }

    #[test]
    fn the_history_gets_the_call_and_never_the_picture() {
        let (app, s) = app_with_screen(Access::Control);
        let shot = run(&app, &s, "screenshot", json!({"goal": "See what is open"}));
        assert!(shot.ok);
        assert_eq!(shot.mime.as_deref(), Some("image/jpeg"));
        let image = shot.image.clone().unwrap();
        assert!(image.starts_with("/9j/"), "a JPEG in base64");
        assert_eq!(shot.text, "1280×720. Positions for click, move, drag and scroll are pixels in this picture.");

        let click = run(&app, &s, "click", json!({"goal": "Open the File menu", "x": 640, "y": 360}));
        assert_eq!(click.text, "Clicked. Take a screenshot to see the result.");
        run(&app, &s, "nonsense", json!({"goal": "Try a tool that is not there", "a": 1}));

        let all = app.history.all();
        assert_eq!(all.len(), 3);
        let r = &all[0];
        assert_eq!((r.n, r.tool.as_str(), r.goal.as_str(), r.ok), (1, "screenshot", "See what is open", true));
        assert_eq!(r.args, json!({}));
        assert_eq!(r.text, shot.text);
        assert_eq!((r.computer.as_str(), r.client.as_str()), ("studio", "claude-code"));
        assert!(r.ms >= 250, "the wait for a fresh picture counts");
        assert_eq!(r.t.len(), 24);

        let r = &all[1];
        assert_eq!((r.n, r.tool.as_str(), r.goal.as_str(), r.ok), (2, "click", "Open the File menu", true));
        assert_eq!(r.args, json!({"x": 640, "y": 360}));
        assert_eq!(r.text, click.text);

        let r = &all[2];
        assert_eq!((r.tool.as_str(), r.ok, r.text.as_str()), ("nonsense", false, UNKNOWN_TOOL));
        assert_eq!(r.args, json!({"a": 1}));

        // No record holds the picture, in any field.
        for r in &all {
            let line = serde_json::to_string(r).unwrap();
            assert!(!line.contains(&image[..64]) && !line.contains("/9j/") && line.len() < 1000, "{line}");
            assert!(r.args.get("goal").is_none());
        }
    }

    #[test]
    fn a_long_goal_is_cut_in_the_history() {
        let (app, s) = app_with_screen(Access::See);
        assert!(run(&app, &s, "status", json!({"goal": "g".repeat(400)})).ok);
        assert_eq!(app.history.all()[0].goal.len(), 300);
    }

    #[test]
    fn input_goes_out_as_the_mac_client_sends_it() {
        let (app, s) = app_with_screen(Access::Control);
        let go = |tool: &str, mut args: Value| {
            args["goal"] = json!("test");
            run(&app, &s, tool, args)
        };

        assert_eq!(go("click", json!({"x": 640, "y": 360, "button": "right", "double": true})).text, "Clicked. Take a screenshot to see the result.");
        assert_eq!(
            sent(&s),
            ["m 0.500 0.500", "b 1 true 0.500 0.500", "b 1 false 0.500 0.500", "b 1 true 0.500 0.500", "b 1 false 0.500 0.500"]
        );
        s.sent.lock().unwrap().clear();

        assert_eq!(go("move", json!({"x": 1280, "y": 0})).text, "Moved.");
        assert_eq!(go("move", json!({"x": 1281, "y": 0})).text, "move needs x and y inside the last screenshot.");
        assert_eq!(go("click", json!({"x": 1, "y": 1, "button": "side"})).text, "button is left, right or middle.");
        assert_eq!(go("click", json!({"x": 1})).text, "click needs x and y inside the last screenshot.");
        s.sent.lock().unwrap().clear();

        assert_eq!(go("drag", json!({"x1": 0, "y1": 0, "x2": 1280, "y2": 720})).text, "Dragged.");
        let d = sent(&s);
        assert_eq!(d.len(), 15);
        assert_eq!((d[0].as_str(), d[1].as_str()), ("m 0.000 0.000", "b 0 true 0.000 0.000"));
        assert_eq!((d[13].as_str(), d[14].as_str()), ("m 1.000 1.000", "b 0 false 1.000 1.000"));
        assert_eq!(go("drag", json!({"x1": 0, "y1": 0, "x2": 1280})).text, "drag needs x1, y1, x2, y2 inside the last screenshot.");
        s.sent.lock().unwrap().clear();

        assert_eq!(go("scroll", json!({"dy": -100})).text, "Scrolled.");
        assert_eq!(go("scroll", json!({"x": 640, "y": 360, "dx": 5})).text, "Scrolled.");
        assert_eq!(sent(&s), ["s 0 -100", "m 0.500 0.500", "s 5 0"]);
        s.sent.lock().unwrap().clear();

        assert_eq!(go("type", json!({"text": "å".repeat(45)})).text, "Typed 45 characters.");
        assert_eq!(sent(&s), [format!("u {}", "å".repeat(20)), format!("u {}", "å".repeat(20)), format!("u {}", "å".repeat(5))]);
        assert_eq!(go("type", json!({"text": ""})).text, "type needs text.");
        s.sent.lock().unwrap().clear();

        assert_eq!(go("key", json!({"keys": "ctrl+c"})).text, "Pressed ctrl+c.");
        assert_eq!(sent(&s), ["k 113 true 4096", "k 31 true 4096", "k 31 false 4096", "k 113 false 0"]);
        assert!(go("key", json!({"keys": "ctrl+nothing"})).text.starts_with("Unknown key or shortcut."));
        assert!(go("key", json!({})).text.starts_with("Unknown key or shortcut."));

        let notes = app.notes.lock().unwrap().clone();
        assert_eq!(
            notes,
            ["Assistant clicked", "Assistant moved the pointer", "Assistant dragged", "Assistant scrolled", "Assistant scrolled", "Assistant typed", "Assistant pressed ctrl+c"]
        );
    }

    #[test]
    fn with_no_computer_on_screen() {
        // Through the public door, where the fake app has no session.
        let app = FakeApp::new(Access::Control);
        let call = |tool: &str, mut args: Value| {
            args["goal"] = json!("test");
            super::call(&app, tool, &args, "")
        };
        for tool in ["screenshot", "click", "move", "drag", "scroll", "type", "key"] {
            let r = call(tool, json!({"x": 1, "y": 1}));
            assert_eq!((r.ok, r.text.as_str()), (false, NO_SCREEN), "{tool}");
        }
        assert_eq!(
            call("status", json!({})).text,
            "Assistant access: see and control.\nNo computer is on screen.\nComputers that can be opened: studio (linux)."
        );
        let r = app.history.all().pop().unwrap();
        assert_eq!((r.computer.as_str(), r.client.as_str()), ("", ""));
    }

    #[test]
    fn connect_and_disconnect() {
        let (mut app, s) = app_with_screen(Access::Control);
        let go = |app: &FakeApp, tool: &str, mut args: Value| {
            args["goal"] = json!("test");
            run(app, &s, tool, args)
        };
        assert_eq!(go(&app, "connect", json!({})).text, "connect needs a computer name.");
        assert_eq!(go(&app, "connect", json!({"computer": "Attic"})).text, "No computer called attic runs the host. Use status to see the names.");
        assert!(app.connects.lock().unwrap().is_empty());

        let r = go(&app, "connect", json!({"computer": "STUDIO", "screen": 2}));
        assert!(r.ok);
        assert!(r.text.starts_with("Connected to studio. Assistant access: see and control.\nOn screen: studio (linux)."), "{}", r.text);
        assert_eq!(app.connects.lock().unwrap().clone(), [("192.0.2.1".to_string(), 2)]);
        assert_eq!(app.notes.lock().unwrap().clone(), ["Assistant connected to studio"]);

        assert_eq!(go(&app, "disconnect", json!({})).text, "Disconnected.");
        assert!(app.on_screen().is_none());

        app.connect_fails = Some("The host is paused on that computer.".into());
        let r = go(&app, "connect", json!({"computer": "studio"}));
        assert_eq!((r.ok, r.text.as_str()), (false, "The host is paused on that computer."));
    }

    #[test]
    fn the_reply_line() {
        assert_eq!(Reply::ok("Moved.").line(), r#"{"ok":true,"text":"Moved."}"#);
        let r = Reply { ok: true, text: "t".into(), image: Some("AAAA".into()), mime: Some("image/jpeg".into()) };
        assert_eq!(r.line(), r#"{"ok":true,"text":"t","image":"AAAA","mime":"image/jpeg"}"#);
        assert_eq!(serde_json::from_str::<Reply>(&r.line()).unwrap(), r);
    }

    #[test]
    fn base64_pads() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(&[0xFF, 0xD8, 0xFF]), "/9j/");
    }
}
