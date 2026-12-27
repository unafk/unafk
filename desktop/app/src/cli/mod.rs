//! The commands: `hosts`, `displays`, `bench`, `do`, `drive`, `selftest`.
//! They print one JSON line per event, like `unafk-mac` (see "Testbench" and
//! "Controlling a computer from the command line" in AGENTS.md).

mod bench;
mod drive;
mod selftest;

use std::sync::mpsc;
use std::time::Duration;

use serde_json::json;
use unafk_core::sessionlog::json_line;
use unafk_core::tailnet::{self, Computer};
use unafk_core::wire;

const USAGE: &str = "unafk                          open the app
unafk hosts                    list this user's computers and which run the host
unafk displays <host>          list a host's screens
unafk bench <host> [options]   stream without a window and print measurements

bench options:
  --seconds N     how long to stream (default 10)
  --height N      picture height to ask for (default 1440)
  --fps N         frames per second (default 60)
  --kbps N        bitrate (default 20000)
  --display N     screen id, 0 for the main one (default 0)
  --no-cursor     ask the host to leave the pointer out
  --probe N       measure input to picture N times; this moves the host's pointer
  --log PATH      write the log here instead of the log folder
  --quiet         print only the summary lines

unafk do <host> STEP...        control a computer: screenshot, mouse, keyboard
unafk drive <host>             the same, with steps read from standard input
unafk selftest                 check this build's own parsing
unafk mcp                      MCP server for a coding assistant

<host> is a Tailscale address or name; 127.0.0.1 is the host on this computer.";

/// What this build calls itself in a log.
fn client(command: &str) -> String {
    format!("unafk {} {command}", env!("CARGO_PKG_VERSION"))
}

/// A wrong command line: says how it should be, on standard error.
fn misuse(text: &str) -> i32 {
    eprintln!("{text}");
    2
}

/// Runs a command and returns the exit code. None if `args` is no command.
pub fn run(args: &[String]) -> Option<i32> {
    let host = args.get(1);
    let rest = args.get(2..).unwrap_or(&[]);
    Some(match (args.first()?.as_str(), host) {
        ("-h" | "--help" | "help", _) => {
            println!("{USAGE}\n\n{}", drive::USAGE);
            0
        }
        ("hosts", _) => hosts(),
        ("selftest", _) => selftest::run(),
        ("displays", Some(host)) => displays(host),
        ("bench", Some(host)) => bench::run(host, rest),
        ("do", Some(host)) => drive::run(host, rest, false),
        ("drive", Some(host)) => drive::run(host, rest, true),
        ("do" | "drive", None) => misuse(drive::USAGE),
        ("displays" | "bench", None) => misuse(USAGE),
        _ => misuse(&format!("{USAGE}\n\n{}", drive::USAGE)),
    })
}

fn computer_line(c: &Computer) -> String {
    json_line(&json!({
        "name": c.name, "address": c.address, "os": c.os, "online": c.online,
        "host": c.host.unwrap_or(false), "ssh": c.ssh.unwrap_or(false),
    }))
}

/// This computer first, then the user's others, each asked at the same time
/// whether the host and SSH answer; a line is printed as each is known.
fn hosts() -> i32 {
    let mut list = vec![tailnet::this_computer()];
    match tailnet::computers() {
        Ok(more) => list.extend(more),
        Err(problem) => eprintln!("{problem}"),
    }
    let (tx, rx) = mpsc::channel();
    for mut c in list {
        if c.host.is_some() && c.ssh.is_some() {
            println!("{}", computer_line(&c));
            continue;
        }
        let tx = tx.clone();
        std::thread::spawn(move || {
            tailnet::probe(&mut c);
            let _ = tx.send(c);
        });
    }
    drop(tx);
    for c in rx {
        println!("{}", computer_line(&c));
    }
    0
}

fn displays(host: &str) -> i32 {
    match wire::displays_timed(host, wire::DISPLAYS, Duration::from_secs(8)) {
        Err(e) => misuse(&e),
        Ok((list, reply)) => {
            for d in list {
                let line = json!({
                    "id": d.id, "name": d.name.unwrap_or_default(), "w": d.w, "h": d.h,
                    "main": d.main.unwrap_or(false), "virtual": d.is_virtual.unwrap_or(false),
                });
                println!("{}", json_line(&line));
            }
            println!("{}", json_line(&json!({"connect_ms": reply.connect_ms, "answer_ms": reply.total_ms})));
            0
        }
    }
}

/// Reads the value of an option that takes a number.
fn number<T: std::str::FromStr>(name: &str, value: Option<&String>) -> Result<T, String> {
    let v = value.ok_or_else(|| format!("{name} needs a value"))?;
    v.parse().map_err(|_| format!("{name} needs a number, not {v}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_computer_line() {
        let c = Computer { name: "studio".into(), address: "192.0.2.1".into(), os: "macOS".into(), online: true, host: Some(true), ssh: None };
        assert_eq!(computer_line(&c), r#"{"address":"192.0.2.1","host":true,"name":"studio","online":true,"os":"macOS","ssh":false}"#);
    }

    #[test]
    fn options() {
        assert_eq!(number::<u32>("--fps", Some(&"30".to_string())), Ok(30));
        assert_eq!(number::<u32>("--fps", None), Err("--fps needs a value".into()));
        assert_eq!(number::<f64>("--seconds", Some(&"x".to_string())), Err("--seconds needs a number, not x".into()));
    }

    #[test]
    fn what_is_no_command() {
        assert_eq!(run(&[]), None);
        assert_eq!(run(&["bench".to_string()]), Some(2));
        assert_eq!(run(&["nonsense".to_string()]), Some(2));
    }
}
