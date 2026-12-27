//! Measurements of a session: per-picture timings collected into a "stats"
//! line every second and a "summary" at the end, with the same fields as the
//! Mac client writes.
//!
//! All in milliseconds unless named otherwise:
//! - `gap_ms`: time between pictures arriving. Its spread is the jitter.
//! - `wait_ms`: how long a complete picture waited for the next one to start
//!   before it could be decoded (the cost of Annex B framing).
//! - `decode_ms`: time in the decoder, with the copy out of the GPU.
//! - `show_ms`: from decoded to handed to the screen (the window only).

use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::{Value, json};

use crate::session::{Timing, ms};
use crate::sessionlog::SessionLog;

/// A list of measurements and what can be said about them.
#[derive(Clone, Debug, Default)]
pub struct Series {
    pub v: Vec<f64>,
}

impl Series {
    pub fn add(&mut self, x: f64) {
        self.v.push(x);
    }

    pub fn avg(&self) -> f64 {
        if self.v.is_empty() { 0.0 } else { self.v.iter().sum::<f64>() / self.v.len() as f64 }
    }

    pub fn max(&self) -> f64 {
        self.v.iter().copied().fold(0.0, f64::max)
    }

    pub fn min(&self) -> f64 {
        self.v.iter().copied().fold(f64::INFINITY, f64::min)
    }

    /// The value that the share `p` (0–1) of the measurements stay under.
    pub fn pct(&self, p: f64) -> f64 {
        if self.v.is_empty() {
            return 0.0;
        }
        let mut s = self.v.clone();
        s.sort_by(f64::total_cmp);
        s[(s.len() - 1).min((s.len() as f64 * p).floor() as usize)]
    }

    /// For a line every second.
    pub fn short(&self) -> Value {
        json!({"avg": self.avg(), "p95": self.pct(0.95), "max": self.max()})
    }

    /// For a summary.
    pub fn full(&self) -> Value {
        json!({"avg": self.avg(), "p50": self.pct(0.5), "p95": self.pct(0.95), "p99": self.pct(0.99), "max": self.max(), "n": self.v.len()})
    }
}

#[derive(Default)]
struct Bucket {
    frames: u64,
    keys: u64,
    bytes: usize,
    max_bytes: usize,
    errors: u64,
    shown: u64,
    skipped: u64,
    gap: Series,
    wait: Series,
    decode: Series,
    show: Series,
}

impl Bucket {
    fn fields(&self, secs: f64, full: bool) -> Value {
        let series = |s: &Series| if full { s.full() } else { s.short() };
        let mut d = json!({
            "frames": self.frames, "fps": self.frames as f64 / secs, "kbps": self.bytes as f64 * 8.0 / 1000.0 / secs,
            "keys": self.keys, "bytes_max": self.max_bytes, "errors": self.errors,
            "gap_ms": series(&self.gap), "wait_ms": series(&self.wait), "decode_ms": series(&self.decode),
        });
        if self.shown + self.skipped > 0 {
            d["shown"] = json!(self.shown);
            d["skipped"] = json!(self.skipped);
            d["show_ms"] = series(&self.show);
        }
        d
    }
}

struct State {
    cur: Bucket,
    all: Bucket,
    last_tick: Instant,
    decoder: &'static str,
}

/// Collects the timings of one session. Every method may be called from any
/// thread. There is no timer inside: whoever owns it calls `tick` once a
/// second.
pub struct Metrics {
    log: Option<Arc<SessionLog>>,
    start: Instant,
    state: Mutex<State>,
}

impl Metrics {
    /// `started` is when the session began (`Session::started`); the summary
    /// counts from there, as the Mac client's does. Lines go to `log` when
    /// there is one.
    pub fn new(log: Option<Arc<SessionLog>>, started: Instant) -> Metrics {
        let state = State { cur: Bucket::default(), all: Bucket::default(), last_tick: Instant::now(), decoder: "" };
        Metrics { log, start: started, state: Mutex::new(state) }
    }

    fn write(&self, ev: &str, fields: &Value) {
        if let Some(log) = &self.log {
            log.event(ev, fields.clone());
        }
    }

    /// One decoded picture. The first one writes "first_frame"; a picture
    /// that came more than a second after the one before writes "stall".
    pub fn frame(&self, t: &Timing) {
        let first = {
            let mut s = self.state.lock().unwrap();
            let first = s.all.frames == 0;
            s.decoder = t.decoder;
            let s = &mut *s;
            for b in [&mut s.cur, &mut s.all] {
                b.frames += 1;
                b.keys += t.key as u64;
                b.bytes += t.bytes;
                b.max_bytes = b.max_bytes.max(t.bytes);
                if t.index > 0 {
                    b.gap.add(t.gap_ms);
                }
                b.wait.add(ms(t.arrived, t.submitted));
                b.decode.add(ms(t.submitted, t.decoded));
            }
            first
        };
        if first {
            self.write("first_frame", &json!({"ms": ms(self.start, t.decoded), "bytes": t.bytes, "key": t.key, "decoder": t.decoder}));
        }
        if t.gap_ms > 1000.0 {
            self.write("stall", &json!({"ms": t.gap_ms}));
        }
    }

    /// A picture the decoder could not read.
    pub fn decode_error(&self) {
        let mut s = self.state.lock().unwrap();
        s.cur.errors += 1;
        s.all.errors += 1;
    }

    /// The window reports each picture it put on screen…
    pub fn shown(&self, decoded: Instant, at: Instant) {
        let mut s = self.state.lock().unwrap();
        let s = &mut *s;
        for b in [&mut s.cur, &mut s.all] {
            b.shown += 1;
            b.show.add(ms(decoded, at));
        }
    }

    /// …and each it dropped because a newer one was already waiting.
    pub fn skipped(&self) {
        let mut s = self.state.lock().unwrap();
        s.cur.skipped += 1;
        s.all.skipped += 1;
    }

    /// Writes the "stats" line for the time since the last call and returns
    /// its fields. Call it once a second.
    pub fn tick(&self) -> Value {
        let now = Instant::now();
        let (bucket, secs) = {
            let mut s = self.state.lock().unwrap();
            let secs = (ms(s.last_tick, now) / 1000.0).max(0.001);
            s.last_tick = now;
            (std::mem::take(&mut s.cur), secs)
        };
        let d = bucket.fields(secs, false);
        self.write("stats", &d);
        d
    }

    /// Writes the "summary" line and returns its fields.
    pub fn finish(&self) -> Value {
        let secs = (ms(self.start, Instant::now()) / 1000.0).max(0.001);
        let d = {
            let s = self.state.lock().unwrap();
            let mut d = s.all.fields(secs, true);
            d["seconds"] = json!(secs);
            d["decoder"] = json!(s.decoder);
            d
        };
        self.write("summary", &d);
        d
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn series() {
        let mut s = Series::default();
        assert_eq!((s.avg(), s.max(), s.pct(0.95)), (0.0, 0.0, 0.0));
        for x in 1..=100 {
            s.add(x as f64);
        }
        assert_eq!(s.avg(), 50.5);
        assert_eq!((s.pct(0.5), s.pct(0.95), s.pct(0.99), s.pct(1.0)), (51.0, 96.0, 100.0, 100.0));
        assert_eq!((s.min(), s.max()), (1.0, 100.0));
        assert_eq!(s.full()["n"], 100);
    }

    fn timing(t0: Instant, index: u64) -> Timing {
        // A picture every 10 ms, 2 ms waiting and 3 ms in the decoder.
        let arrived = t0 + Duration::from_millis(index * 10);
        Timing {
            index,
            bytes: 1000,
            key: index == 0,
            arrived,
            submitted: arrived + Duration::from_millis(2),
            decoded: arrived + Duration::from_millis(5),
            gap_ms: if index == 0 { 0.0 } else { 10.0 },
            decoder: "software",
        }
    }

    #[test]
    fn stats_and_summary() {
        let t0 = Instant::now();
        let m = Metrics::new(None, t0);
        for i in 0..10 {
            m.frame(&timing(t0, i));
        }
        m.decode_error();
        let stats = m.tick();
        assert_eq!(stats["frames"], 10);
        assert_eq!(stats["keys"], 1);
        assert_eq!(stats["errors"], 1);
        assert_eq!(stats["bytes_max"], 1000);
        assert_eq!(stats["gap_ms"]["avg"], 10.0);
        assert_eq!(stats["wait_ms"]["max"], 2.0);
        assert_eq!(stats["decode_ms"]["p95"], 3.0);
        assert!(stats.get("show_ms").is_none());
        // The next second starts empty; the summary still has everything.
        assert_eq!(m.tick()["frames"], 0);
        m.shown(t0, t0 + Duration::from_millis(4));
        m.skipped();
        let sum = m.finish();
        assert_eq!(sum["frames"], 10);
        assert_eq!(sum["gap_ms"]["n"], 9);
        assert_eq!(sum["decode_ms"]["n"], 10);
        assert_eq!(sum["decoder"], "software");
        assert_eq!((&sum["shown"], &sum["skipped"]), (&json!(1), &json!(1)));
        assert_eq!(sum["show_ms"]["avg"], 4.0);
        assert!(sum["seconds"].as_f64().unwrap() > 0.0);
    }
}
