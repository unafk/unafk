//! `unafk do` and `unafk drive`: control a computer from the command line.
//! Made for scripts and coding assistants; each step prints one JSON line
//! saying what happened. The steps themselves are in `unafk_core::drive`.

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use unafk_core::drive::{Latest, Runner, skip};
use unafk_core::metrics::Metrics;
use unafk_core::sessionlog::{Echo, SessionLog, json_line};
use unafk_core::{Event, Session, StreamRequest};

use super::{client, misuse, number};

pub const USAGE: &str = "unafk do <host> [options] STEP...    run the steps, then disconnect
unafk drive <host> [options]         read steps from standard input, one per line

steps:
  shot PATH                  save the screen as a PNG
  move X Y                   move the pointer
  click X Y [right|middle] [double]
  drag X1 Y1 X2 Y2
  scroll DX DY               at the pointer; positive DY scrolls up
  type TEXT                  type text as it is
  key COMBO                  a key or shortcut: enter, esc, cmd+space, ctrl+alt+t
  wait MS

X and Y are pixels in the picture (as in a shot), or 0–1 with a decimal
point for a fraction of the screen. With `do`, quote each step:
  unafk do <host> 'click 640 400' 'type hello' 'key enter' 'wait 500' 'shot /tmp/a.png'

options:
  --height N    picture height (default 1080)
  --display N   screen id, 0 for the main one
  --log PATH    write the session log here";

#[derive(Debug, PartialEq)]
pub struct Options {
    pub request: StreamRequest,
    pub log: Option<PathBuf>,
    pub steps: Vec<String>,
}

pub fn options(args: &[String]) -> Result<Options, String> {
    let mut o = Options { request: StreamRequest { height: 1080, fps: 30, kbps: 12000, ..Default::default() }, log: None, steps: Vec::new() };
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let value = args.get(i + 1);
        i += 1;
        match a {
            "--height" | "--display" | "--log" => {
                i += 1;
                match a {
                    "--height" => o.request.height = number(a, value)?,
                    "--display" => o.request.display = number(a, value)?,
                    _ => o.log = Some(PathBuf::from(value.ok_or("--log needs a value")?)),
                }
            }
            _ if a.starts_with("--") => return Err(format!("unknown option {a}\n\n{USAGE}")),
            _ => o.steps.push(a.to_string()),
        }
    }
    Ok(o)
}

fn say(v: &Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{}", json_line(v));
    let _ = out.flush();
}

pub fn run(host: &str, args: &[String], stdin: bool) -> i32 {
    let o = match options(args) {
        Ok(o) => o,
        Err(e) => return misuse(&e),
    };
    if !stdin && o.steps.is_empty() {
        return misuse(USAGE);
    }
    let log = Arc::new(SessionLog::new(host, o.log.as_deref(), Echo::None));
    let code = steps(host, &o, stdin, &log);
    log.close();
    code
}

fn steps(host: &str, o: &Options, stdin: bool, log: &Arc<SessionLog>) -> i32 {
    let failed = |why: &str| {
        log.event("error", json!({"message": why}));
        log.event("end", json!({"reason": why}));
        say(&json!({"ok": false, "error": why}));
        1
    };
    log.start(&client("drive"), host, &o.request);
    let latest = Latest::new();
    // Made before the session: its thread hands over pictures from the
    // moment it exists.
    let metrics = Arc::new(Metrics::new(Some(log.clone()), Instant::now()));
    let (seen, counted) = (latest.clone(), metrics.clone());
    let session = match Session::connect(host, &o.request, move |e| match e {
        Event::Frame(frame, t) => {
            counted.frame(&t);
            seen.put(frame, t);
        }
        Event::DecodeError(_) => counted.decode_error(),
        Event::End(why) => seen.end(why),
    }) {
        Ok(s) => s,
        Err(why) => return failed(&why),
    };
    log.opened(&session);
    let finish = |code: i32, why: Option<String>| {
        if let Some(why) = &why {
            log.event("error", json!({"message": why}));
            say(&json!({"ok": false, "error": why}));
        }
        session.stop();
        metrics.finish();
        log.event("end", json!({"reason": why.as_deref().unwrap_or("stopped")}));
        code
    };

    if !latest.wait_first(Duration::from_secs(20)) {
        return finish(1, Some(latest.ended().unwrap_or_else(|| format!("no picture from {host} in 20 s"))));
    }
    let h = session.header();
    let mut hello = json!({
        "ok": true, "step": "connect", "w": h.w.unwrap_or(0), "h": h.h.unwrap_or(0), "display": h.display.unwrap_or(0),
        "control": h.control.unwrap_or(false), "screen": h.screen.unwrap_or(false),
    });
    if let Some(why) = h.why.as_deref().filter(|w| !w.is_empty()) {
        hello["why"] = json!(why);
    }
    say(&hello);

    let mut runner = Runner::new(&session, h, latest.clone());
    let mut ok = true;
    let mut one = |line: &str| -> Result<bool, String> {
        if skip(line) {
            return Ok(true);
        }
        if let Some(why) = latest.ended() {
            return Err(why);
        }
        let (worked, said) = runner.run(line);
        say(&said);
        Ok(worked)
    };
    if stdin {
        // Every line is tried: whoever writes them can see each answer.
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            match one(&line) {
                Ok(worked) => ok &= worked,
                Err(why) => return finish(1, Some(why)),
            }
        }
    } else {
        for line in &o.steps {
            match one(line) {
                Ok(true) => {}
                // Later steps assume the earlier ones worked.
                Ok(false) => {
                    ok = false;
                    break;
                }
                Err(why) => return finish(1, Some(why)),
            }
        }
    }
    std::thread::sleep(Duration::from_millis(150)); // let the last input leave before closing
    finish(if ok { 0 } else { 1 }, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_options() {
        let args: Vec<String> = ["--height", "720", "click 1 2", "--display", "3", "shot a.png"].iter().map(|s| s.to_string()).collect();
        let o = options(&args).unwrap();
        assert_eq!(o.request, StreamRequest { height: 720, fps: 30, kbps: 12000, display: 3, cursor: true });
        assert_eq!(o.steps, ["click 1 2", "shot a.png"]);
        assert_eq!(options(&["--height".to_string()]), Err("--height needs a value".into()));
        assert!(options(&["--fast".to_string()]).unwrap_err().starts_with("unknown option --fast"));
    }
}
