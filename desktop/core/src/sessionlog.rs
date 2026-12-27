//! One session's log: a file of JSON lines, one event per line. Each line has
//! "ev" (what happened) and "t" (seconds since the session began). The lines
//! are written the way `unafk-mac` writes them, so the two can be compared.
//!
//! Events: start, connected, header, first_frame, stats (every second),
//! stall, probe, probe_summary, summary, end, error.

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::session::{Session, ms};
use crate::wire::StreamRequest;

/// Writes a value as compact JSON: "ev" and "t" first, then the keys in
/// order, whole numbers without a decimal point and the others with two
/// decimals. The same form as the Mac client's lines.
pub fn json_line(v: &Value) -> String {
    let mut out = String::new();
    write_value(&mut out, v);
    out
}

fn write_value(out: &mut String, v: &Value) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => {
            if n.is_i64() || n.is_u64() {
                out.push_str(&n.to_string());
            } else {
                match n.as_f64() {
                    Some(d) if !d.is_finite() => out.push_str("null"),
                    Some(d) if d == d.round() && d.abs() < 1e15 => out.push_str(&(d as i64).to_string()),
                    Some(d) => out.push_str(&format!("{d:.2}")),
                    None => out.push_str("null"),
                }
            }
        }
        Value::String(s) => write_string(out, s),
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_value(out, x);
            }
            out.push(']');
        }
        Value::Object(o) => {
            const FIRST: [&str; 2] = ["ev", "t"];
            let mut keys: Vec<&String> = o.keys().filter(|k| !FIRST.contains(&k.as_str())).collect();
            keys.sort();
            out.push('{');
            let mut any = false;
            let first = FIRST.iter().filter_map(|k| o.get_key_value(*k));
            for (k, x) in first.chain(keys.into_iter().map(|k| (k, &o[k]))) {
                if any {
                    out.push(',');
                }
                any = true;
                write_string(out, k);
                out.push(':');
                write_value(out, x);
            }
            out.push('}');
        }
    }
}

fn write_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Which lines also go to standard output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Echo {
    None,
    /// Only the lines that sum a run up: summary, probe_summary, error.
    Summaries,
    All,
}

pub struct SessionLog {
    path: Option<PathBuf>,
    file: Mutex<Option<File>>,
    echo: Echo,
    t0: Instant,
}

/// The folder session logs go to when no path is given.
pub fn directory() -> PathBuf {
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    if cfg!(windows) {
        let base = var("LOCALAPPDATA").or_else(|| var("USERPROFILE").map(|p| p.join("AppData").join("Local")));
        return base.unwrap_or_else(std::env::temp_dir).join("unafk-client").join("logs");
    }
    let state = var("XDG_STATE_HOME").or_else(|| var("HOME").map(|h| h.join(".local").join("state")));
    state.unwrap_or_else(std::env::temp_dir).join("unafk").join("client-logs")
}

/// Seconds since 1970 as "yyyyMMdd-HHmmss", in UTC: the standard library
/// does not know the computer's time zone.
fn stamp(secs: u64) -> String {
    let (days, rest) = (secs / 86400, secs % 86400);
    // Days to a date, after Howard Hinnant's civil_from_days.
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + if month <= 2 { 1 } else { 0 };
    format!("{year:04}{month:02}{day:02}-{:02}{:02}{:02}", rest / 3600, rest % 3600 / 60, rest % 60)
}

impl SessionLog {
    /// `path` is where to write; none picks a new file in `directory()`,
    /// named after the time (UTC) and the host. A log that cannot be written
    /// is not an error: the session goes on without one.
    pub fn new(host: &str, path: Option<&Path>, echo: Echo) -> SessionLog {
        let path = match path {
            Some(p) => p.to_path_buf(),
            None => {
                let safe: String = host.chars().map(|c| if c.is_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).collect();
                let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                directory().join(format!("{}-{safe}.jsonl", stamp(now)))
            }
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let file = File::create(&path).ok();
        SessionLog { path: file.as_ref().map(|_| path), file: Mutex::new(file), echo, t0: Instant::now() }
    }

    /// A log that writes no file, for tests and for callers that only want
    /// the lines on standard output.
    pub fn without_file(echo: Echo) -> SessionLog {
        SessionLog { path: None, file: Mutex::new(None), echo, t0: Instant::now() }
    }

    /// The file, if one could be made.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Writes one line. `fields` is an object, or null for none.
    pub fn event(&self, ev: &str, fields: Value) {
        self.event_at(ev, Instant::now(), fields)
    }

    /// The same for something that happened at `at`.
    pub fn event_at(&self, ev: &str, at: Instant, fields: Value) {
        let line = self.line(ev, at, &fields);
        let mut file = self.file.lock().unwrap();
        if let Some(f) = file.as_mut() {
            let _ = f.write_all(line.as_bytes());
        }
        let show = match self.echo {
            Echo::All => true,
            Echo::Summaries => matches!(ev, "summary" | "probe_summary" | "error"),
            Echo::None => false,
        };
        if show {
            let mut out = std::io::stdout().lock();
            let _ = out.write_all(line.as_bytes());
            let _ = out.flush();
        }
    }

    fn line(&self, ev: &str, at: Instant, fields: &Value) -> String {
        let mut line = String::from("{\"ev\":");
        write_string(&mut line, ev);
        line.push_str(&format!(",\"t\":{:.3}", ms(self.t0, at) / 1000.0));
        let rest = json_line(fields);
        if rest.len() > 2 && rest.starts_with('{') {
            line.push(',');
            line.push_str(&rest[1..]);
        } else {
            line.push('}');
        }
        line.push('\n');
        line
    }

    /// The "start" line: who is asking and for what.
    pub fn start(&self, client: &str, host: &str, r: &StreamRequest) {
        self.event(
            "start",
            json!({"client": client, "host": host,
                   "request": {"h": r.height, "fps": r.fps, "kbps": r.kbps, "display": r.display, "cursor": r.cursor}}),
        );
    }

    /// The "connected" and "header" lines of a session that opened, at the
    /// times those happened.
    pub fn opened(&self, s: &Session) {
        let ms_after = |m: f64| s.started() + std::time::Duration::from_secs_f64(m.max(0.0) / 1000.0);
        self.event_at("connected", ms_after(s.connect_ms()), json!({"ms": s.connect_ms()}));
        let h = s.header();
        let mut fields = json!({
            "ms": s.header_ms(), "w": h.w.unwrap_or(0), "h": h.h.unwrap_or(0), "fps": h.fps.unwrap_or(0),
            "display": h.display.unwrap_or(0), "screen": h.screen.unwrap_or(false),
            "control": h.control.unwrap_or(false), "nopointer": h.nopointer.unwrap_or(false),
        });
        if let Some(why) = h.why.as_deref().filter(|w| !w.is_empty()) {
            fields["why"] = json!(why);
        }
        self.event_at("header", ms_after(s.header_ms()), fields);
    }

    /// Closes the file. Lines written after this are only echoed.
    pub fn close(&self) {
        if let Some(mut f) = self.file.lock().unwrap().take() {
            let _ = f.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order_and_escapes() {
        let v = json!({"t": 1.5, "ev": "x", "b": "a\"b\n", "a": [1, true, 2.25]});
        assert_eq!(json_line(&v), "{\"ev\":\"x\",\"t\":1.50,\"a\":[1,true,2.25],\"b\":\"a\\\"b\\n\"}");
    }

    #[test]
    fn numbers() {
        assert_eq!(json_line(&json!(60.0)), "60");
        assert_eq!(json_line(&json!(16.6666)), "16.67");
        assert_eq!(json_line(&json!(f64::NAN)), "null");
        assert_eq!(json_line(&json!("\u{1}")), "\"\\u0001\"");
        assert_eq!(json_line(&json!({})), "{}");
    }

    #[test]
    fn lines() {
        let log = SessionLog::without_file(Echo::None);
        assert_eq!(log.line("end", log.t0, &json!({"reason": "stopped"})), "{\"ev\":\"end\",\"t\":0.000,\"reason\":\"stopped\"}\n");
        assert_eq!(log.line("x", log.t0 + std::time::Duration::from_millis(1500), &Value::Null), "{\"ev\":\"x\",\"t\":1.500}\n");
        assert_eq!(log.line("x", log.t0, &json!({})), "{\"ev\":\"x\",\"t\":0.000}\n");
    }

    #[test]
    fn file_names() {
        assert_eq!(stamp(0), "19700101-000000");
        assert_eq!(stamp(1_798_376_825), "20261227-130705");
        assert_eq!(stamp(951_782_400), "20000229-000000");
    }
}
