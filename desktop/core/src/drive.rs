//! Steps for controlling a computer from a script: look at its screen, move
//! and click, type. `parse` reads a step, a `Runner` carries it out against a
//! session and says what happened as one JSON object.
//!
//! Steps: `shot PATH`, `move X Y`, `click X Y [right|middle] [double]`,
//! `drag X1 Y1 X2 Y2`, `scroll DX DY`, `type TEXT`, `key COMBO`, `wait MS`.

use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::decode::Frame;
use crate::keys::{self, Press};
use crate::session::{Input, Timing, ms};
use crate::snapshot;
use crate::wire::StreamHeader;

/// A position along one side of the picture, as it was written.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Coord {
    pub value: f64,
    /// Written with a decimal point and at most 1: a fraction of the side.
    /// Otherwise pixels.
    pub fraction: bool,
}

impl Coord {
    fn parse(s: &str) -> Option<Coord> {
        let value: f64 = s.parse().ok().filter(|v: &f64| v.is_finite())?;
        Some(Coord { value, fraction: s.contains('.') && value <= 1.0 })
    }

    /// The position as the host wants it, 0–1, for a side of `extent`
    /// pixels. None when it is outside the picture.
    pub fn along(self, extent: u32) -> Option<f64> {
        let f = if self.fraction { self.value } else { self.value / extent.max(1) as f64 };
        (0.0..=1.0).contains(&f).then_some(f)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Shot(String),
    Move(Coord, Coord),
    /// Button 0 is left, 1 right, 2 middle.
    Click { x: Coord, y: Coord, button: u8, double: bool },
    Drag(Coord, Coord, Coord, Coord),
    Scroll(f64, f64),
    Type(String),
    Key(Vec<Press>),
    Wait(u64),
}

/// A step that could not be read or carried out.
#[derive(Clone, Debug, PartialEq)]
pub struct Bad {
    pub verb: String,
    pub why: String,
}

const MOVE: &str = "move X Y, inside the picture";
const CLICK: &str = "click X Y [right|middle] [double], inside the picture";
const DRAG: &str = "drag X1 Y1 X2 Y2, inside the picture";
const NO_CONTROL: &str = "that computer does not allow control";

/// True for a line that is no step: empty, or a comment.
pub fn skip(line: &str) -> bool {
    let line = line.trim();
    line.is_empty() || line.starts_with('#')
}

/// Reads one step. Positions are checked against the picture later, when
/// its size is known.
pub fn parse(line: &str) -> Result<Step, Bad> {
    let line = line.trim();
    let (verb, rest) = line.split_once(' ').unwrap_or((line, ""));
    let verb = verb.to_lowercase();
    let a: Vec<&str> = rest.split(' ').filter(|p| !p.is_empty()).collect();
    let bad = |why: &str| Bad { verb: verb.clone(), why: why.to_string() };
    let pos = |i: usize| a.get(i).and_then(|s| Coord::parse(s));
    Ok(match verb.as_str() {
        "shot" => {
            if rest.trim().is_empty() {
                return Err(bad("shot needs a file path"));
            }
            Step::Shot(rest.trim().to_string())
        }
        "move" => match (a.len(), pos(0), pos(1)) {
            (2, Some(x), Some(y)) => Step::Move(x, y),
            _ => return Err(bad(MOVE)),
        },
        "click" => {
            let (Some(x), Some(y)) = (pos(0), pos(1)) else {
                return Err(bad(CLICK));
            };
            let extra: Vec<String> = a[2..].iter().map(|w| w.to_lowercase()).collect();
            if !extra.iter().all(|w| matches!(w.as_str(), "left" | "right" | "middle" | "double")) {
                return Err(bad("unknown word after the position"));
            }
            let has = |w: &str| extra.iter().any(|e| e == w);
            Step::Click { x, y, button: if has("right") { 1 } else if has("middle") { 2 } else { 0 }, double: has("double") }
        }
        "drag" => {
            let p: Vec<Coord> = a.iter().filter_map(|s| Coord::parse(s)).collect();
            if a.len() != 4 || p.len() != 4 {
                return Err(bad(DRAG));
            }
            Step::Drag(p[0], p[1], p[2], p[3])
        }
        "scroll" => {
            let d: Vec<f64> = a.iter().filter_map(|s| s.parse().ok().filter(|v: &f64| v.is_finite())).collect();
            if a.len() != 2 || d.len() != 2 {
                return Err(bad("scroll DX DY"));
            }
            Step::Scroll(d[0], d[1])
        }
        "type" => {
            if rest.is_empty() {
                return Err(bad("type needs text"));
            }
            Step::Type(rest.to_string())
        }
        "key" => match (a.len(), a.first().and_then(|k| keys::combo(k))) {
            (1, Some(presses)) => Step::Key(presses),
            _ => return Err(bad(&format!("unknown key or shortcut: {rest}"))),
        },
        "wait" => match (a.len(), a.first().and_then(|n| n.parse::<u64>().ok())) {
            (1, Some(n)) if n <= 600_000 => Step::Wait(n),
            _ => return Err(bad("wait MS")),
        },
        _ => return Err(bad("unknown step; see unafk --help")),
    })
}

#[derive(Default)]
struct Seen {
    frame: Option<(Arc<Frame>, Timing)>,
    ended: Option<String>,
}

/// The newest picture of a session and whether the session is over, shared
/// between the session's thread and the one running steps.
#[derive(Clone, Default)]
pub struct Latest(Arc<(Mutex<Seen>, Condvar)>);

impl Latest {
    pub fn new() -> Latest {
        Latest::default()
    }

    /// Call for every decoded picture.
    pub fn put(&self, frame: Arc<Frame>, t: Timing) {
        self.0.0.lock().unwrap().frame = Some((frame, t));
        self.0.1.notify_all();
    }

    /// Call when the session ends, with why.
    pub fn end(&self, why: String) {
        self.0.0.lock().unwrap().ended = Some(why);
        self.0.1.notify_all();
    }

    pub fn get(&self) -> Option<(Arc<Frame>, Timing)> {
        self.0.0.lock().unwrap().frame.clone()
    }

    /// Why the session ended, once it has.
    pub fn ended(&self) -> Option<String> {
        self.0.0.lock().unwrap().ended.clone()
    }

    /// Waits for the first picture. False when none came in time; if the
    /// session ended instead, `ended` says why.
    pub fn wait_first(&self, timeout: Duration) -> bool {
        let seen = self.0.0.lock().unwrap();
        let (seen, _) = self.0.1.wait_timeout_while(seen, timeout, |s| s.frame.is_none() && s.ended.is_none()).unwrap();
        seen.frame.is_some() && seen.ended.is_none()
    }
}

fn pause(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

/// `~/x` is in the user's home folder: a quoted step never went through a
/// shell that would have said so.
fn expand(path: &str) -> PathBuf {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    match (path.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(path),
    }
}

/// Carries steps out, one at a time.
pub struct Runner<'a> {
    input: &'a dyn Input,
    w: u32,
    h: u32,
    control: bool,
    latest: Latest,
}

impl<'a> Runner<'a> {
    /// `header` is the session's: positions in pixels are pixels of the
    /// picture it announced.
    pub fn new(input: &'a dyn Input, header: &StreamHeader, latest: Latest) -> Runner<'a> {
        Runner { input, w: header.w.unwrap_or(0), h: header.h.unwrap_or(0), control: header.control != Some(false), latest }
    }

    /// Runs one step. Returns whether it worked and the line to print.
    pub fn run(&mut self, line: &str) -> (bool, Value) {
        let done = parse(line).and_then(|step| {
            let verb = line.trim().split(' ').next().unwrap_or("").to_lowercase();
            self.step(&step).map(|v| (verb.clone(), v)).map_err(|why| Bad { verb, why })
        });
        match done {
            Ok((verb, mut v)) => {
                v["ok"] = json!(true);
                v["step"] = json!(verb);
                (true, v)
            }
            Err(b) => (false, json!({"ok": false, "step": b.verb, "error": b.why})),
        }
    }

    fn at(&self, x: Coord, y: Coord, usage: &str) -> Result<(f64, f64), String> {
        x.along(self.w).zip(y.along(self.h)).ok_or_else(|| usage.to_string())
    }

    fn allowed(&self) -> Result<(), String> {
        if self.control { Ok(()) } else { Err(NO_CONTROL.into()) }
    }

    /// Does the step and returns the fields to report besides "ok" and
    /// "step", or why it could not be done.
    fn step(&mut self, step: &Step) -> Result<Value, String> {
        let s = self.input;
        match step {
            Step::Shot(path) => {
                // Take a picture that arrived after this step began, so it
                // shows what the earlier steps did. A still screen may send
                // none; then the newest one is what the screen looks like.
                let began = Instant::now();
                let mut pick = self.latest.get();
                for _ in 0..40 {
                    if pick.as_ref().is_some_and(|(_, t)| t.arrived > began + Duration::from_millis(250)) {
                        break;
                    }
                    pause(25);
                    pick = self.latest.get();
                }
                let Some((frame, t)) = pick else { return Err("no picture yet".into()) };
                let path = expand(path);
                let shown = path.display().to_string();
                let png = snapshot::png(&frame).map_err(|_| format!("could not write {shown}"))?;
                std::fs::write(&path, png).map_err(|_| format!("could not write {shown}"))?;
                Ok(json!({"path": shown, "w": frame.w, "h": frame.h, "age_ms": ms(t.arrived, Instant::now())}))
            }
            Step::Move(x, y) => {
                let (x, y) = self.at(*x, *y, MOVE)?;
                self.allowed()?;
                s.move_to(x, y);
                Ok(json!({}))
            }
            Step::Click { x, y, button, double } => {
                let (x, y) = self.at(*x, *y, CLICK)?;
                self.allowed()?;
                s.move_to(x, y);
                pause(40);
                for _ in 0..if *double { 2 } else { 1 } {
                    s.button(*button, true, x, y);
                    pause(40);
                    s.button(*button, false, x, y);
                    pause(60);
                }
                Ok(json!({}))
            }
            Step::Drag(x1, y1, x2, y2) => {
                let (x1, y1) = self.at(*x1, *y1, DRAG)?;
                let (x2, y2) = self.at(*x2, *y2, DRAG)?;
                self.allowed()?;
                s.move_to(x1, y1);
                pause(40);
                s.button(0, true, x1, y1);
                for i in 1..=12 {
                    pause(20);
                    let f = i as f64 / 12.0;
                    s.move_to(x1 + (x2 - x1) * f, y1 + (y2 - y1) * f);
                }
                pause(40);
                s.button(0, false, x2, y2);
                Ok(json!({}))
            }
            Step::Scroll(dx, dy) => {
                self.allowed()?;
                s.scroll(*dx, *dy);
                Ok(json!({}))
            }
            Step::Type(text) => {
                self.allowed()?;
                // In pieces, so a long text does not arrive faster than the
                // computer takes it.
                let chars: Vec<char> = text.chars().collect();
                for (i, piece) in chars.chunks(20).enumerate() {
                    if i > 0 {
                        pause(30);
                    }
                    s.text(&piece.iter().collect::<String>());
                }
                pause(30);
                Ok(json!({"chars": chars.len()}))
            }
            Step::Key(presses) => {
                self.allowed()?;
                for p in presses {
                    s.key(p.code, p.down, p.meta);
                    pause(25);
                }
                Ok(json!({}))
            }
            Step::Wait(n) => {
                pause(*n);
                Ok(json!({}))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn positions() {
        let px = Coord::parse("640").unwrap();
        assert_eq!(px, Coord { value: 640.0, fraction: false });
        assert_eq!(px.along(1280), Some(0.5));
        assert_eq!(px.along(320), None);
        assert_eq!(Coord::parse("0.25").unwrap().along(1280), Some(0.25));
        // A decimal point alone does not make a fraction: 640.0 is pixels.
        assert_eq!(Coord::parse("640.0").unwrap().along(1280), Some(0.5));
        assert_eq!(Coord::parse("1.0").unwrap().along(1280), Some(1.0));
        assert_eq!(Coord::parse("1").unwrap().along(1000), Some(0.001));
        assert_eq!(Coord::parse("-1").unwrap().along(1000), None);
        assert!(Coord::parse("x").is_none() && Coord::parse("nan").is_none() && Coord::parse("inf").is_none());
    }

    #[test]
    fn reads_steps() {
        let c = |v: f64| Coord { value: v, fraction: false };
        assert_eq!(parse("shot /tmp/a b.png"), Ok(Step::Shot("/tmp/a b.png".into())));
        assert_eq!(parse("  MOVE 10 20 "), Ok(Step::Move(c(10.0), c(20.0))));
        assert_eq!(parse("click 640 400"), Ok(Step::Click { x: c(640.0), y: c(400.0), button: 0, double: false }));
        assert_eq!(parse("click 1 2 Right double"), Ok(Step::Click { x: c(1.0), y: c(2.0), button: 1, double: true }));
        assert_eq!(parse("click 1 2 middle"), Ok(Step::Click { x: c(1.0), y: c(2.0), button: 2, double: false }));
        assert_eq!(parse("drag 1 2 3 4"), Ok(Step::Drag(c(1.0), c(2.0), c(3.0), c(4.0))));
        assert_eq!(parse("scroll 0 -120"), Ok(Step::Scroll(0.0, -120.0)));
        assert_eq!(parse("type hello  world"), Ok(Step::Type("hello  world".into())));
        assert_eq!(parse("key enter"), Ok(Step::Key(keys::combo("enter").unwrap())));
        assert_eq!(parse("wait 500"), Ok(Step::Wait(500)));
    }

    #[test]
    fn refuses_what_it_cannot_read() {
        let why = |line: &str| parse(line).unwrap_err().why;
        assert_eq!(why("shot"), "shot needs a file path");
        assert_eq!(why("move 1"), MOVE);
        assert_eq!(why("move 1 2 3"), MOVE);
        assert_eq!(why("click a b"), CLICK);
        assert_eq!(why("click 1 2 twice"), "unknown word after the position");
        assert_eq!(why("drag 1 2 3"), DRAG);
        assert_eq!(why("scroll 1"), "scroll DX DY");
        assert_eq!(why("type"), "type needs text");
        assert_eq!(why("key ctrl+nope"), "unknown key or shortcut: ctrl+nope");
        assert_eq!(why("key a b"), "unknown key or shortcut: a b");
        assert_eq!(why("wait -1"), "wait MS");
        assert_eq!(why("wait 600001"), "wait MS");
        assert_eq!(parse("Jump 1"), Err(Bad { verb: "jump".into(), why: "unknown step; see unafk --help".into() }));
        assert!(skip("") && skip("  # a comment") && !skip("wait 1"));
    }

    /// Stands in for a session: writes down what it was sent.
    #[derive(Default)]
    struct Sent(RefCell<Vec<String>>);

    impl Input for Sent {
        fn move_to(&self, x: f64, y: f64) {
            self.0.borrow_mut().push(format!("m {x:.3} {y:.3}"));
        }
        fn button(&self, b: u8, down: bool, x: f64, y: f64) {
            self.0.borrow_mut().push(format!("b {b} {down} {x:.3} {y:.3}"));
        }
        fn scroll(&self, dx: f64, dy: f64) {
            self.0.borrow_mut().push(format!("s {dx} {dy}"));
        }
        fn key(&self, code: u32, down: bool, meta: u32) {
            self.0.borrow_mut().push(format!("k {code} {down} {meta}"));
        }
        fn text(&self, s: &str) {
            self.0.borrow_mut().push(format!("u {s}"));
        }
    }

    fn header(control: bool) -> StreamHeader {
        StreamHeader { w: Some(1000), h: Some(500), control: Some(control), ..Default::default() }
    }

    #[test]
    fn sends_input() {
        let sent = Sent::default();
        let mut r = Runner::new(&sent, &header(true), Latest::new());
        assert_eq!(r.run("click 500 250 right"), (true, json!({"ok": true, "step": "click"})));
        assert_eq!(r.run("move 0.1 0.9"), (true, json!({"ok": true, "step": "move"})));
        assert!(r.run("scroll 0 100").0);
        assert!(r.run("key ctrl+c").0);
        assert_eq!(r.run(&format!("type {}", "é".repeat(25))), (true, json!({"ok": true, "step": "type", "chars": 25})));
        assert_eq!(r.run("wait 1"), (true, json!({"ok": true, "step": "wait"})));
        let want = [
            "m 0.500 0.500", "b 1 true 0.500 0.500", "b 1 false 0.500 0.500", "m 0.100 0.900", "s 0 100",
            "k 113 true 4096", "k 31 true 4096", "k 31 false 4096", "k 113 false 0",
            &format!("u {}", "é".repeat(20)), "u ééééé",
        ];
        assert_eq!(*sent.0.borrow(), want);
    }

    #[test]
    fn drags_in_small_moves() {
        let sent = Sent::default();
        let mut r = Runner::new(&sent, &header(true), Latest::new());
        assert!(r.run("drag 0 0 120 0.5").0);
        let s = sent.0.borrow();
        assert_eq!(s.len(), 15);
        assert_eq!((s[0].as_str(), s[1].as_str()), ("m 0.000 0.000", "b 0 true 0.000 0.000"));
        assert_eq!((s[13].as_str(), s[14].as_str()), ("m 0.120 0.500", "b 0 false 0.120 0.500"));
    }

    #[test]
    fn refuses_what_it_may_not_do() {
        let sent = Sent::default();
        let mut r = Runner::new(&sent, &header(false), Latest::new());
        for line in ["move 1 1", "click 1 1", "drag 1 1 2 2", "scroll 0 1", "type x", "key enter"] {
            assert_eq!(r.run(line).1["error"], NO_CONTROL, "{line}");
        }
        // Outside the picture is said before anything else.
        assert_eq!(r.run("click 1001 10"), (false, json!({"ok": false, "step": "click", "error": CLICK})));
        assert_eq!(r.run("nonsense").1, json!({"ok": false, "step": "nonsense", "error": "unknown step; see unafk --help"}));
        assert_eq!(r.run("shot x.png").1["error"], "no picture yet");
        assert!(sent.0.borrow().is_empty());
    }

    #[test]
    fn saves_the_screen() {
        let (w, h) = (64u32, 36u32);
        let mut nv12 = vec![126u8; (w * h) as usize];
        nv12.extend(vec![128u8; (w * h / 2) as usize]);
        let latest = Latest::new();
        assert!(!latest.wait_first(Duration::from_millis(1)));
        let now = Instant::now();
        let t = Timing { index: 0, bytes: 1, key: true, arrived: now, submitted: now, decoded: now, gap_ms: 0.0, decoder: "software" };
        latest.put(Arc::new(Frame { w, h, nv12 }), t);
        assert!(latest.wait_first(Duration::from_millis(1)));
        let path = std::env::temp_dir().join(format!("unafk-drive-test-{}.png", std::process::id()));
        let sent = Sent::default();
        // Looking needs no control.
        let mut r = Runner::new(&sent, &header(false), latest.clone());
        let (ok, v) = r.run(&format!("shot {}", path.display()));
        assert!(ok, "{v}");
        assert_eq!((&v["w"], &v["h"], &v["step"]), (&json!(64), &json!(36), &json!("shot")));
        assert!(v["age_ms"].as_f64().unwrap() >= 0.0);
        let file = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(&file[..4], b"\x89PNG");
        latest.end("stopped".into());
        assert_eq!(latest.ended().as_deref(), Some("stopped"));
    }
}
