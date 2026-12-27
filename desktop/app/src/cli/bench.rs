//! `unafk bench`: the same session and measurements as the window, with no
//! window. Every line it prints is one JSON object.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde_json::json;
use unafk_core::metrics::Metrics;
use unafk_core::probe::Probe;
use unafk_core::sessionlog::{Echo, SessionLog};
use unafk_core::{Event, Session, StreamRequest};

use super::{USAGE, client, misuse, number};

#[derive(Debug, PartialEq)]
pub struct Options {
    pub request: StreamRequest,
    pub seconds: f64,
    pub probes: u32,
    pub quiet: bool,
    pub log: Option<PathBuf>,
}

pub fn options(opts: &[String]) -> Result<Options, String> {
    let mut o = Options { request: StreamRequest::default(), seconds: 10.0, probes: 0, quiet: false, log: None };
    let mut i = 0;
    while i < opts.len() {
        let name = opts[i].as_str();
        let value = opts.get(i + 1);
        i += 1;
        match name {
            "--no-cursor" => o.request.cursor = false,
            "--quiet" => o.quiet = true,
            "--seconds" | "--height" | "--fps" | "--kbps" | "--display" | "--probe" | "--log" => {
                i += 1;
                match name {
                    "--seconds" => o.seconds = number::<f64>(name, value).ok().filter(|s| *s >= 0.0 && s.is_finite()).ok_or("--seconds needs a number")?,
                    "--height" => o.request.height = number(name, value)?,
                    "--fps" => o.request.fps = number(name, value)?,
                    "--kbps" => o.request.kbps = number(name, value)?,
                    "--display" => o.request.display = number(name, value)?,
                    "--probe" => o.probes = number(name, value)?,
                    _ => o.log = Some(PathBuf::from(value.ok_or("--log needs a value")?)),
                }
            }
            _ => return Err(format!("unknown option {name}\n\n{USAGE}")),
        }
    }
    Ok(o)
}

pub fn run(host: &str, opts: &[String]) -> i32 {
    let o = match options(opts) {
        Ok(o) => o,
        Err(e) => return misuse(&e),
    };
    let log = Arc::new(SessionLog::new(host, o.log.as_deref(), if o.quiet { Echo::Summaries } else { Echo::All }));
    let code = stream(host, &o, &log);
    log.close();
    if let Some(p) = log.path() {
        eprintln!("log: {}", p.display());
    }
    code
}

fn stream(host: &str, o: &Options, log: &Arc<SessionLog>) -> i32 {
    log.start(&client("bench"), host, &o.request);
    let (tx, rx) = mpsc::channel();
    let session = match Session::connect(host, &o.request, move |e| {
        let _ = tx.send(e);
    }) {
        Ok(s) => s,
        Err(why) => {
            log.event("error", json!({"message": why}));
            log.event("end", json!({"reason": why}));
            return 1;
        }
    };
    log.opened(&session);
    let metrics = Metrics::new(Some(log.clone()), session.started());

    let second = Duration::from_secs(1);
    let begun = Instant::now();
    let end_at = begun + Duration::from_secs_f64(o.seconds);
    // The stream is left to settle before anything is timed.
    let mut probe = (o.probes > 0).then(|| Probe::new(o.probes, begun + Duration::from_secs(2)));
    let mut next_tick = begun + second;
    let mut stopping = false;
    let why = loop {
        let now = Instant::now();
        if now >= next_tick {
            metrics.tick();
            next_tick += second;
        }
        if let Some(p) = &mut probe {
            for (ev, fields) in p.step(Instant::now(), &session) {
                log.event(ev, fields);
            }
        }
        let probing = probe.as_ref().is_some_and(|p| !p.done());
        if !stopping && now >= end_at && !probing {
            session.stop();
            stopping = true;
        }
        let mut wake = next_tick;
        if !stopping && !probing {
            wake = wake.min(end_at);
        }
        if let Some(at) = probe.as_ref().and_then(|p| p.deadline()) {
            wake = wake.min(at);
        }
        match rx.recv_timeout(wake.saturating_duration_since(Instant::now())) {
            Ok(Event::Frame(frame, t)) => {
                metrics.frame(&t);
                if let Some(p) = &mut probe {
                    for (ev, fields) in p.frame(&frame, &t) {
                        log.event(ev, fields);
                    }
                }
            }
            Ok(Event::DecodeError(_)) => metrics.decode_error(),
            Ok(Event::End(why)) => break why,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break "stopped".to_string(),
        }
    };
    let stopped = why == "stopped";
    if !stopped {
        log.event("error", json!({"message": why}));
    }
    metrics.finish();
    log.event("end", json!({"reason": why}));
    if stopped { 0 } else { 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn reads_options() {
        let o = options(&args("--seconds 2.5 --height 1080 --fps 30 --kbps 8000 --display 2 --no-cursor --probe 20 --quiet --log x.jsonl")).unwrap();
        assert_eq!(o.seconds, 2.5);
        assert_eq!(o.request, StreamRequest { height: 1080, fps: 30, kbps: 8000, display: 2, cursor: false });
        assert_eq!((o.probes, o.quiet, o.log), (20, true, Some(PathBuf::from("x.jsonl"))));
        let d = options(&[]).unwrap();
        assert_eq!((d.seconds, d.probes, d.quiet, d.request), (10.0, 0, false, StreamRequest::default()));
    }

    #[test]
    fn refuses_bad_options() {
        assert_eq!(options(&args("--fps")), Err("--fps needs a value".into()));
        assert_eq!(options(&args("--fps many")), Err("--fps needs a number, not many".into()));
        assert_eq!(options(&args("--seconds -1")), Err("--seconds needs a number".into()));
        assert!(options(&args("--loud")).unwrap_err().starts_with("unknown option --loud"));
    }
}
