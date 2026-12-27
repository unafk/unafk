//! Measures the whole loop from input to picture without help from the host:
//! it moves the computer's pointer to a spot and times how long it takes for
//! the picture at that spot to change.
//!
//! The result covers the network both ways, the host injecting the event, the
//! screen being captured and encoded, and (for `decoded_ms`) this client's
//! framing and decoding. It needs the pointer to be in the picture, and it
//! really moves the pointer on the computer.
//!
//! The probe has no thread and no clock of its own. Whoever runs the session
//! hands it every decoded picture (`frame`) and calls `step` with the time,
//! at the latest when `deadline` says.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::decode::Frame;
use crate::metrics::Series;
use crate::session::{Input, Timing, ms};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    /// Input sent → the changed picture's last byte arrived.
    pub arrived_ms: f64,
    /// Input sent → that picture was decoded and could be shown.
    pub decoded_ms: f64,
}

/// A line for the session log: the event and its fields.
pub type Line = (&'static str, Value);

/// The pointer goes back and forth between these, as fractions of the screen.
const SPOTS: [(f64, f64); 2] = [(0.35, 0.5), (0.65, 0.5)];
/// Between samples, for the picture to come to rest.
const SETTLE: Duration = Duration::from_millis(400);
/// A try that saw no change in this time is a miss.
const TIMEOUT: Duration = Duration::from_millis(1500);

enum State {
    /// Not begun: the stream is left to settle until then.
    Waiting(Instant),
    /// The next try starts then.
    Resting(Instant),
    /// The pointer was sent to `spot`; waiting for the picture there to
    /// stop looking like `baseline`.
    Armed { sent: Instant, spot: (f64, f64), baseline: Vec<u8>, deadline: Instant },
    Done,
}

pub struct Probe {
    state: State,
    remaining: u32,
    round: usize,
    latest: Option<Arc<Frame>>,
    samples: Vec<Sample>,
    misses: u32,
}

impl Probe {
    /// Takes `count` samples, beginning at `begin`.
    pub fn new(count: u32, begin: Instant) -> Probe {
        Probe { state: State::Waiting(begin), remaining: count, round: 0, latest: None, samples: Vec::new(), misses: 0 }
    }

    pub fn done(&self) -> bool {
        matches!(self.state, State::Done)
    }

    /// When `step` has something to do next.
    pub fn deadline(&self) -> Option<Instant> {
        match self.state {
            State::Waiting(at) | State::Resting(at) => Some(at),
            State::Armed { deadline, .. } => Some(deadline),
            State::Done => None,
        }
    }

    pub fn samples(&self) -> &[Sample] {
        &self.samples
    }

    /// Tries that saw no change in time.
    pub fn misses(&self) -> u32 {
        self.misses
    }

    /// Does what is due at `now`: moves the pointer for the next try, or
    /// gives one up. Returns the lines to log; the last is "probe_summary".
    pub fn step(&mut self, now: Instant, input: &dyn Input) -> Vec<Line> {
        let mut lines = Vec::new();
        loop {
            match self.state {
                State::Waiting(at) if now >= at => {
                    input.move_to(SPOTS[0].0, SPOTS[0].1);
                    self.state = State::Resting(now + SETTLE + Duration::from_millis(300));
                }
                State::Resting(at) if now >= at => self.next(now, input, &mut lines),
                State::Armed { deadline, .. } if now >= deadline => {
                    self.misses += 1;
                    self.remaining -= 1;
                    lines.push(("probe", json!({"miss": true})));
                    self.next(now, input, &mut lines);
                }
                _ => return lines,
            }
        }
    }

    fn next(&mut self, now: Instant, input: &dyn Input, lines: &mut Vec<Line>) {
        if self.remaining == 0 {
            self.state = State::Done;
            lines.push(("probe_summary", self.summary()));
            return;
        }
        self.round += 1;
        let spot = SPOTS[self.round % 2];
        let Some(baseline) = self.latest.as_deref().map(|f| patch(f, spot)).filter(|p| !p.is_empty()) else {
            // No picture to compare with yet.
            self.misses += 1;
            self.remaining -= 1;
            self.state = State::Resting(now + SETTLE);
            return;
        };
        input.move_to(spot.0, spot.1);
        self.state = State::Armed { sent: now, spot, baseline, deadline: now + TIMEOUT };
    }

    /// Every decoded picture goes through here. Returns the line to log when
    /// this picture is the one that shows the pointer.
    pub fn frame(&mut self, frame: &Arc<Frame>, t: &Timing) -> Vec<Line> {
        self.latest = Some(frame.clone());
        let State::Armed { sent, spot, ref baseline, .. } = self.state else { return Vec::new() };
        if t.arrived <= sent || !changed(baseline, &patch(frame, spot)) {
            return Vec::new();
        }
        let s = Sample { arrived_ms: ms(sent, t.arrived), decoded_ms: ms(sent, t.decoded) };
        self.samples.push(s);
        self.remaining -= 1;
        self.state = State::Resting(t.decoded + SETTLE);
        vec![("probe", json!({"arrived_ms": s.arrived_ms, "decoded_ms": s.decoded_ms}))]
    }

    fn summary(&self) -> Value {
        let (mut a, mut d) = (Series::default(), Series::default());
        for s in &self.samples {
            a.add(s.arrived_ms);
            d.add(s.decoded_ms);
        }
        let mut v = json!({"samples": self.samples.len(), "misses": self.misses, "arrived_ms": a.full(), "decoded_ms": d.full()});
        if !self.samples.is_empty() {
            v["arrived_min"] = json!(a.min());
            v["decoded_min"] = json!(d.min());
        }
        v
    }
}

/// The brightness of a square of pixels where the pointer will be drawn. The
/// pointer's tip is its top left corner, so the square reaches mostly right
/// and down.
fn patch(f: &Frame, at: (f64, f64)) -> Vec<u8> {
    let (w, h) = (f.w as usize, f.h as usize);
    let size = (h / 30).max(24).min(w).min(h);
    if size == 0 {
        return Vec::new();
    }
    let x0 = ((at.0 * w as f64) as usize).saturating_sub(size / 4).min(w - size);
    let y0 = ((at.1 * h as f64) as usize).saturating_sub(size / 4).min(h - size);
    let y = f.y();
    let mut out = Vec::with_capacity(size * size);
    for row in y0..y0 + size {
        out.extend_from_slice(&y[row * w + x0..row * w + x0 + size]);
    }
    out
}

/// True when enough pixels differ clearly: a pointer arriving, not the
/// encoder refining a still picture.
fn changed(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() || a.is_empty() {
        return false;
    }
    let n = a.iter().zip(b).filter(|(x, y)| x.abs_diff(**y) > 40).count();
    n >= (a.len() / 100).max(8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// Stands in for a host: remembers where the pointer was sent.
    #[derive(Default)]
    struct Pointer(RefCell<Vec<(f64, f64)>>);

    impl Input for Pointer {
        fn move_to(&self, x: f64, y: f64) {
            self.0.borrow_mut().push((x, y));
        }
        fn button(&self, _: u8, _: bool, _: f64, _: f64) {}
        fn scroll(&self, _: f64, _: f64) {}
        fn key(&self, _: u32, _: bool, _: u32) {}
        fn text(&self, _: &str) {}
    }

    const W: usize = 640;
    const H: usize = 360;

    /// A grey screen with a white pointer, 12 pixels square, at `at`.
    fn screen(at: Option<(f64, f64)>) -> Arc<Frame> {
        let mut nv12 = vec![90u8; W * H];
        if let Some((x, y)) = at {
            let (px, py) = ((x * W as f64) as usize, (y * H as f64) as usize);
            for row in py..py + 12 {
                nv12[row * W + px..row * W + px + 12].fill(235);
            }
        }
        nv12.extend(vec![128u8; W * H / 2]);
        Arc::new(Frame { w: W as u32, h: H as u32, nv12 })
    }

    fn timing(arrived: Instant) -> Timing {
        Timing { index: 1, bytes: 100, key: false, arrived, submitted: arrived, decoded: arrived + Duration::from_millis(5), gap_ms: 16.0, decoder: "software" }
    }

    /// Runs a probe against a made-up host that shows the pointer `delay`
    /// after it was moved, or never.
    fn run(count: u32, delay: Option<Duration>) -> (Probe, Vec<Line>, usize) {
        let pointer = Pointer::default();
        let t0 = Instant::now();
        let mut probe = Probe::new(count, t0 + Duration::from_secs(2));
        let mut lines = Vec::new();
        let mut now = t0;
        let mut shown: Option<(f64, f64)> = None;
        // When the host's next picture shows the pointer's new place.
        let mut due: Option<(Instant, (f64, f64))> = None;
        let mut seen = 0;
        while !probe.done() {
            assert!(now < t0 + Duration::from_secs(120), "the probe never finished");
            lines.extend(probe.step(now, &pointer));
            let moves = pointer.0.borrow().len();
            if moves > seen {
                seen = moves;
                due = delay.map(|d| (now + d, pointer.0.borrow()[moves - 1]));
            }
            if let Some((at, place)) = due.filter(|(at, _)| *at <= now) {
                shown = Some(place);
                due = None;
                lines.extend(probe.frame(&screen(shown), &timing(at)));
            } else {
                // A still screen in between: must not count as a change.
                lines.extend(probe.frame(&screen(shown), &timing(now)));
            }
            now += Duration::from_millis(10);
        }
        (probe, lines, seen)
    }

    #[test]
    fn times_the_pointer() {
        let (probe, lines, moves) = run(4, Some(Duration::from_millis(30)));
        assert_eq!(probe.samples().len(), 4);
        assert_eq!(probe.misses(), 0);
        assert_eq!(moves, 5); // once to begin with, then once per sample
        for s in probe.samples() {
            assert!((s.arrived_ms - 30.0).abs() < 0.001 && (s.decoded_ms - 35.0).abs() < 0.001, "{s:?}");
        }
        let (ev, sum) = lines.last().unwrap();
        assert_eq!(*ev, "probe_summary");
        assert_eq!(sum["samples"], 4);
        assert_eq!(sum["arrived_ms"]["n"], 4);
        assert!((sum["decoded_min"].as_f64().unwrap() - 35.0).abs() < 0.001);
        assert_eq!(lines.iter().filter(|(ev, _)| *ev == "probe").count(), 4);
    }

    #[test]
    fn a_picture_that_never_changes_is_a_miss() {
        let (probe, lines, _) = run(2, None);
        assert_eq!((probe.samples().len(), probe.misses()), (0, 2));
        let (_, sum) = lines.last().unwrap();
        assert_eq!(sum["misses"], 2);
        assert!(sum.get("arrived_min").is_none());
        assert_eq!(lines[0], ("probe", json!({"miss": true})));
    }

    #[test]
    fn nothing_to_do() {
        let pointer = Pointer::default();
        let t0 = Instant::now();
        let mut probe = Probe::new(0, t0);
        assert_eq!(probe.deadline(), Some(t0));
        probe.step(t0, &pointer);
        let lines = probe.step(t0 + Duration::from_secs(1), &pointer);
        assert!(probe.done() && probe.deadline().is_none());
        assert_eq!(lines.last().unwrap().0, "probe_summary");
    }

    #[test]
    fn noise_is_no_change() {
        let a = vec![100u8; 24 * 24];
        let mut b = a.clone();
        b.iter_mut().for_each(|p| *p += 20); // the encoder refining
        assert!(!changed(&a, &b));
        b[..7].fill(255); // a few pixels are not a pointer
        assert!(!changed(&a, &b));
        b[..8].fill(255);
        assert!(changed(&a, &b));
        assert!(!changed(&a, &a[1..]));
    }
}
