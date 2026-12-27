//! What assistants ran through the app. In memory only: `args` holds what
//! `type` was given, so a record is never written to a file or a log.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;
use serde_json::Value;

/// The newest records kept.
pub const KEEP: usize = 500;
/// The most of a goal that is kept, in characters.
pub const GOAL_MAX: usize = 300;
/// Whether the pane shows the text `type` was given, or only its length.
pub const SHOW_TYPED_TEXT: bool = true;
/// The most of a typed text a row shows, in characters.
pub const TYPED_ROW_MAX: usize = 60;

/// The most of a typed text a record keeps, in characters. A call can carry
/// a megabyte, and 500 records are kept.
pub const TYPED_KEEP_MAX: usize = 2000;

/// One call that reached the app. The fields are the contract in AGENTS.md.
#[derive(Clone, Debug, Serialize)]
pub struct Record {
    /// Counts from 1 since the app started.
    pub n: u64,
    /// UTC with milliseconds: 2026-12-27T13:07:05.123Z.
    pub t: String,
    pub tool: String,
    /// The arguments as given, without `goal`.
    pub args: Value,
    pub goal: String,
    pub ok: bool,
    /// The line the assistant got back. For a screenshot, its size.
    pub text: String,
    /// How long the call took.
    pub ms: u64,
    /// The computer on screen when the call ended; empty with none.
    pub computer: String,
    /// The assistant's name from MCP `initialize`; empty when not given.
    pub client: String,
}

impl Record {
    /// The tool with its arguments in short: `click 640,400`, `key ctrl+c`.
    pub fn short(&self) -> String {
        let a = &self.args;
        let num = |k: &str| a.get(k).and_then(Value::as_f64).map(|v| format!("{}", v.round() as i64));
        let text = |k: &str| a.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let at = |x: &str, y: &str| match (num(x), num(y)) {
            (Some(x), Some(y)) => format!(" {x},{y}"),
            _ => String::new(),
        };
        match self.tool.as_str() {
            "click" => {
                let mut s = format!("click{}", at("x", "y"));
                let b = text("button");
                if !b.is_empty() && b != "left" {
                    s += &format!(" {b}");
                }
                if a.get("double").and_then(Value::as_bool) == Some(true) {
                    s += " double";
                }
                s
            }
            "move" => format!("move{}", at("x", "y")),
            "drag" => format!("drag{} to{}", at("x1", "y1"), at("x2", "y2")),
            "scroll" => {
                let by = format!("scroll {},{}", num("dx").unwrap_or("0".into()), num("dy").unwrap_or("0".into()));
                match at("x", "y") {
                    p if p.is_empty() => by,
                    p => format!("{by} at{p}"),
                }
            }
            "type" => {
                let t = text("text");
                if !SHOW_TYPED_TEXT {
                    format!("type {} characters", t.chars().count())
                } else if t.chars().count() > TYPED_ROW_MAX {
                    format!("type \"{}…\"", t.chars().take(TYPED_ROW_MAX).collect::<String>())
                } else {
                    format!("type \"{t}\"")
                }
            }
            "key" => format!("key {}", text("keys")),
            "connect" => format!("connect {}", text("computer")),
            other => other.to_string(),
        }
    }
}

/// UTC now, as the records write it.
pub fn now_utc() -> String {
    let d = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let (secs, ms) = (d.as_secs() as i64, d.subsec_millis());
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    // Days since 1970 to a date (Howard Hinnant's civil_from_days).
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + if month <= 2 { 1 } else { 0 };
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{ms:03}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

type Listener = Box<dyn Fn() + Send + Sync>;

#[derive(Default)]
pub struct History {
    records: Mutex<VecDeque<Record>>,
    count: AtomicU64,
    listener: Mutex<Option<Listener>>,
}

impl History {
    pub fn new() -> Self {
        Self::default()
    }

    /// Called after every change, on the thread that made it. The window
    /// uses it to draw again.
    pub fn on_change(&self, f: impl Fn() + Send + Sync + 'static) {
        *self.listener.lock().unwrap() = Some(Box::new(f));
    }

    /// Adds a record, giving it its number and cutting the goal to length.
    pub fn add(&self, mut r: Record) {
        r.n = self.count.fetch_add(1, Ordering::Relaxed) + 1;
        if r.goal.chars().count() > GOAL_MAX {
            r.goal = r.goal.chars().take(GOAL_MAX).collect();
        }
        if let Some(Value::String(t)) = r.args.get_mut("text")
            && t.chars().count() > TYPED_KEEP_MAX
        {
            *t = t.chars().take(TYPED_KEEP_MAX).chain(['…']).collect();
        }
        {
            let mut all = self.records.lock().unwrap();
            all.push_back(r);
            while all.len() > KEEP {
                all.pop_front();
            }
        }
        self.changed();
    }

    /// Empties the list. The numbering goes on.
    pub fn clear(&self) {
        self.records.lock().unwrap().clear();
        self.changed();
    }

    /// The records, oldest first.
    pub fn all(&self) -> Vec<Record> {
        self.records.lock().unwrap().iter().cloned().collect()
    }

    /// How many calls there have been since the app started, cleared or not.
    pub fn total(&self) -> u64 {
        self.count.load(Ordering::Relaxed)
    }

    fn changed(&self) {
        if let Some(f) = self.listener.lock().unwrap().as_ref() {
            f();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn record(tool: &str, args: Value) -> Record {
        Record { n: 0, t: now_utc(), tool: tool.into(), args, goal: "g".into(), ok: true, text: String::new(), ms: 1, computer: String::new(), client: String::new() }
    }

    #[test]
    fn keeps_the_newest_and_numbers_them() {
        let h = History::new();
        for _ in 0..KEEP + 3 {
            h.add(record("status", json!({})));
        }
        let all = h.all();
        assert_eq!(all.len(), KEEP);
        assert_eq!(all[0].n, 4);
        assert_eq!(all.last().unwrap().n, (KEEP + 3) as u64);
        h.clear();
        h.add(record("status", json!({})));
        assert_eq!(h.all()[0].n, (KEEP + 4) as u64);
    }

    #[test]
    fn cuts_the_goal() {
        let h = History::new();
        let mut r = record("status", json!({}));
        r.goal = "å".repeat(GOAL_MAX + 50);
        h.add(r);
        assert_eq!(h.all()[0].goal.chars().count(), GOAL_MAX);
    }

    #[test]
    fn cuts_a_long_typed_text() {
        let h = History::new();
        h.add(record("type", json!({"text": "x".repeat(TYPED_KEEP_MAX + 10)})));
        assert_eq!(h.all()[0].args["text"].as_str().unwrap().chars().count(), TYPED_KEEP_MAX + 1);
    }

    #[test]
    fn short_forms() {
        assert_eq!(record("click", json!({"x": 640, "y": 400.4})).short(), "click 640,400");
        assert_eq!(record("click", json!({"x": 1, "y": 2, "button": "right", "double": true})).short(), "click 1,2 right double");
        assert_eq!(record("type", json!({"text": "hello"})).short(), "type \"hello\"");
        assert_eq!(record("type", json!({"text": "x".repeat(61)})).short(), format!("type \"{}…\"", "x".repeat(60)));
        assert_eq!(record("drag", json!({"x1": 1, "y1": 2, "x2": 3, "y2": 4})).short(), "drag 1,2 to 3,4");
        assert_eq!(record("scroll", json!({"dy": -100})).short(), "scroll 0,-100");
        assert_eq!(record("scroll", json!({"x": 5, "y": 6, "dx": 0, "dy": 100})).short(), "scroll 0,100 at 5,6");
        assert_eq!(record("key", json!({"keys": "ctrl+c"})).short(), "key ctrl+c");
        assert_eq!(record("connect", json!({"computer": "studio"})).short(), "connect studio");
        assert_eq!(record("screenshot", json!({})).short(), "screenshot");
    }

    #[test]
    fn time_format() {
        let t = now_utc();
        assert_eq!(t.len(), 24);
        assert!(t.ends_with('Z') && t.as_bytes()[10] == b'T');
    }
}
