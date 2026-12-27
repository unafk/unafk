//! The commands: `hosts`, `displays`, `bench`, `do`, `drive`, `selftest`.
//! They print one JSON line per event, like `unafk-mac` (see "Testbench" in
//! AGENTS.md). For now only a first `bench`.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use unafk_core::{Event, Session, StreamRequest};

/// Runs a command and returns the exit code. None if `args` is no command.
pub fn run(args: &[String]) -> Option<i32> {
    match args.first().map(String::as_str) {
        Some("bench") if args.len() >= 2 => {
            bench(&args[1], 5);
            Some(0)
        }
        _ => None,
    }
}

fn bench(host: &str, seconds: u64) {
    let (tx, rx) = mpsc::channel();
    let request = StreamRequest { height: 1080, ..Default::default() };
    let session = match Session::connect(host, &request, move |e| {
        let _ = tx.send(e);
    }) {
        Ok(s) => s,
        Err(e) => {
            println!("{}", serde_json::json!({"ev": "error", "message": e}));
            std::process::exit(1);
        }
    };
    let h = session.header();
    println!("{}", serde_json::json!({"ev": "header", "connected_ms": session.connect_ms(), "ms": session.header_ms(), "w": h.w, "h": h.h, "screen": h.screen}));
    let until = Instant::now() + Duration::from_secs(seconds);
    let (mut frames, mut wait, mut decode, mut how) = (0u32, 0.0, 0.0, "");
    while let Ok(e) = rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
        match e {
            Event::Frame(f, t) => {
                if frames == 0 {
                    println!("{}", serde_json::json!({"ev": "first_frame", "ms": unafk_core::session::ms(session.started(), t.decoded), "w": f.w, "h": f.h, "decoder": t.decoder}));
                }
                frames += 1;
                wait += unafk_core::session::ms(t.arrived, t.submitted);
                decode += unafk_core::session::ms(t.submitted, t.decoded);
                how = t.decoder;
            }
            Event::DecodeError(m) => println!("{}", serde_json::json!({"ev": "decode_error", "message": m})),
            Event::End(why) => {
                println!("{}", serde_json::json!({"ev": "end", "reason": why}));
                break;
            }
        }
    }
    session.stop();
    let n = frames.max(1) as f64;
    println!("{}", serde_json::json!({"ev": "summary", "frames": frames, "fps": frames as f64 / seconds as f64, "wait_ms": wait / n, "decode_ms": decode / n, "decoder": how}));
}
