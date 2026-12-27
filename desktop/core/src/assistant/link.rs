//! The loopback server in the app that `unafk mcp` hands calls to. One line
//! in, one line out, with a secret from the link file:
//!
//! ```text
//! → {"token":"…","tool":"click","args":{"x":640,"y":400,"goal":"…"},"client":"claude-code"}
//! ← {"ok":true,"text":"Clicked. Take a screenshot to see the result."}
//! ```
//!
//! It listens only while access is on. Turning access off closes the port and
//! removes the file.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::tools::{self, Reply};
use super::{Access, App, link_file};

/// The longest request line read.
const LINE_MAX: usize = 1 << 20;
/// How long a connection has to send its line.
const LINE_TIME: Duration = Duration::from_secs(10);
/// Connections open at once. A call waits its turn on its connection, so
/// this is also how many calls can wait.
const OPEN_MAX: usize = 16;

pub struct Link {
    app: Arc<dyn App>,
    file: PathBuf,
    /// One call at a time, so two assistants cannot interleave clicks. It
    /// outlives a listener: a call let in before access changed still
    /// holds it.
    work: Arc<Mutex<()>>,
    running: Mutex<Option<Running>>,
    problem: Mutex<Option<String>>,
}

struct Running {
    port: u16,
    stopped: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

impl Link {
    /// Does nothing until `apply`.
    pub fn new(app: Arc<dyn App>) -> Link {
        Link::at(app, link_file())
    }

    /// With the link file somewhere else, for tests.
    pub fn at(app: Arc<dyn App>, file: PathBuf) -> Link {
        Link { app, file, work: Arc::new(Mutex::new(())), running: Mutex::new(None), problem: Mutex::new(None) }
    }

    /// Call when the user changes access, after the app's own `access()`
    /// says the new value. Always starts over with a new port and secret,
    /// so what was handed out before stops working.
    pub fn apply(&self, access: Access) {
        self.stop();
        if access == Access::Off {
            return;
        }
        let started = self.start();
        match started {
            Ok(r) => *self.running.lock().unwrap() = Some(r),
            Err(why) => {
                let _ = std::fs::remove_file(&self.file);
                *self.problem.lock().unwrap() = Some(why);
            }
        }
    }

    /// Closes the port and removes the file. A call that is running finishes;
    /// calls that were waiting are dropped.
    pub fn stop(&self) {
        *self.problem.lock().unwrap() = None;
        let running = self.running.lock().unwrap().take();
        if let Some(r) = running {
            r.stopped.store(true, Ordering::SeqCst);
            // The thread sits in accept: a connection wakes it, and it then
            // sees the flag and closes the port.
            let woke = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, r.port)), Duration::from_secs(1)).is_ok();
            if woke {
                let _ = r.thread.join();
            }
        }
        let _ = std::fs::remove_file(&self.file);
    }

    /// Whether assistants can reach the app now.
    pub fn listening(&self) -> bool {
        self.running.lock().unwrap().is_some()
    }

    /// Why the last `apply` could not listen, in words for the user.
    pub fn problem(&self) -> Option<String> {
        self.problem.lock().unwrap().clone()
    }

    fn start(&self) -> Result<Running, String> {
        let token = hex(&random_bytes()?);
        // Loopback only: nothing off this computer can reach it, even with
        // the secret.
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|e| format!("Could not listen for assistants: {e}"))?;
        let port = listener.local_addr().map_err(|e| format!("Could not listen for assistants: {e}"))?.port();
        write_file(&self.file, port, &token).map_err(|e| format!("Could not write {}: {e}", self.file.display()))?;
        let stopped = Arc::new(AtomicBool::new(false));
        let server = Server { app: self.app.clone(), token, work: self.work.clone(), stopped: stopped.clone(), open: Arc::new(AtomicUsize::new(0)) };
        let thread = std::thread::Builder::new()
            .name("unafk-assistant".into())
            .spawn(move || server.accept(listener))
            .map_err(|e| format!("Could not listen for assistants: {e}"))?;
        Ok(Running { port, stopped, thread })
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Clone)]
struct Server {
    app: Arc<dyn App>,
    token: String,
    work: Arc<Mutex<()>>,
    stopped: Arc<AtomicBool>,
    open: Arc<AtomicUsize>,
}

impl Server {
    fn accept(self, listener: TcpListener) {
        for conn in listener.incoming() {
            if self.stopped.load(Ordering::SeqCst) {
                break;
            }
            let Ok(stream) = conn else {
                // Out of file handles, say. Not in a tight loop.
                std::thread::sleep(Duration::from_millis(50));
                continue;
            };
            if !stream.peer_addr().is_ok_and(|a| a.ip().is_loopback()) {
                continue;
            }
            if self.open.fetch_add(1, Ordering::SeqCst) >= OPEN_MAX {
                self.open.fetch_sub(1, Ordering::SeqCst);
                continue;
            }
            let me = self.clone();
            let spawned = std::thread::Builder::new().name("unafk-assistant-call".into()).spawn(move || {
                me.serve(stream);
                me.open.fetch_sub(1, Ordering::SeqCst);
            });
            if spawned.is_err() {
                self.open.fetch_sub(1, Ordering::SeqCst);
            }
        }
    }

    fn serve(&self, mut stream: TcpStream) {
        let Some(line) = read_line(&mut stream) else { return };
        let Some(reply) = self.answer(&line) else { return };
        let _ = stream.set_write_timeout(Some(LINE_TIME));
        let _ = stream.write_all(format!("{}\n", reply.line()).as_bytes());
    }

    /// None when access was turned off while the call waited: the connection
    /// is closed without an answer, as if the app was not there.
    fn answer(&self, line: &[u8]) -> Option<Reply> {
        let bad = || Some(Reply::fail("Bad request."));
        let Ok(d) = serde_json::from_slice::<Value>(line) else { return bad() };
        let (Some(token), Some(tool)) = (d.get("token").and_then(Value::as_str), d.get("tool").and_then(Value::as_str)) else {
            return bad();
        };
        if !same(token.as_bytes(), self.token.as_bytes()) {
            return bad();
        }
        let args = d.get("args").cloned().unwrap_or(Value::Null);
        let client = d.get("client").and_then(Value::as_str).unwrap_or("");
        // A call that panicked must not shut every later one out.
        let _one_at_a_time = self.work.lock().unwrap_or_else(|e| e.into_inner());
        if self.stopped.load(Ordering::SeqCst) {
            return None;
        }
        Some(tools::call(self.app.as_ref(), tool, &args, client))
    }
}

/// The bytes before the first newline. None when the line is too long, too
/// slow or never ends.
fn read_line(stream: &mut TcpStream) -> Option<Vec<u8>> {
    let until = Instant::now() + LINE_TIME;
    let mut line = Vec::new();
    let mut buf = [0u8; 65536];
    loop {
        let left = until.checked_duration_since(Instant::now()).filter(|d| !d.is_zero())?;
        stream.set_read_timeout(Some(left)).ok()?;
        let n = stream.read(&mut buf).ok()?;
        if n == 0 {
            return None;
        }
        line.extend_from_slice(&buf[..n]);
        if let Some(nl) = line.iter().position(|&b| b == b'\n') {
            line.truncate(nl);
            return Some(line);
        }
        if line.len() > LINE_MAX {
            return None;
        }
    }
}

/// Compares in the same time wherever the first difference is, so a wrong
/// secret tells nothing about the right one.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && !a.is_empty() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The secret comes from the system's generator, never from one seeded with
/// the time.
#[cfg(unix)]
fn random_bytes() -> Result<[u8; 32], String> {
    let mut b = [0u8; 32];
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).map_err(|e| format!("Could not make a secret: {e}"))?;
    Ok(b)
}

#[cfg(windows)]
fn random_bytes() -> Result<[u8; 32], String> {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).map_err(|e| format!("Could not make a secret: {e}"))?;
    Ok(b)
}

/// Writes `{"port":…,"token":"…"}` where only this user can read it.
fn write_file(file: &Path, port: u16, token: &str) -> std::io::Result<()> {
    let body = serde_json::json!({"port": port, "token": token}).to_string();
    // A file left by an app that crashed may have any mode, or be a link to
    // somewhere else: start from nothing.
    let _ = std::fs::remove_file(file);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        if let Some(dir) = file.parent() {
            std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        }
        std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(file)?.write_all(body.as_bytes())
    }
    #[cfg(not(unix))]
    {
        // The folder is under the user's own profile, which other users
        // cannot read.
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::OpenOptions::new().write(true).create_new(true).open(file)?.write_all(body.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::assistant::tools::testing::{FakeApp, scratch};

    fn read_link(file: &Path) -> (u16, String) {
        let d: Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
        (d["port"].as_u64().unwrap() as u16, d["token"].as_str().unwrap().to_string())
    }

    /// Sends one line; the answer, or none when the connection just closed.
    fn ask(port: u16, line: &str) -> Option<Value> {
        let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).ok()?;
        s.write_all(line.as_bytes()).ok()?;
        s.write_all(b"\n").ok()?;
        let mut got = String::new();
        s.read_to_string(&mut got).ok()?;
        serde_json::from_str(got.strip_suffix('\n')?).ok()
    }

    #[test]
    fn round_trip_with_a_good_and_a_bad_token() {
        let dir = scratch("round-trip");
        let file = dir.join("deeper").join("assistant.json");
        let app = Arc::new(FakeApp::new(Access::See));
        let link = Link::at(app.clone(), file.clone());
        assert!(!link.listening() && !file.exists());

        link.apply(Access::See);
        assert!(link.listening(), "{:?}", link.problem());
        let (port, token) = read_link(&file);
        assert_eq!(token.len(), 64);
        assert!(token.bytes().all(|b| b.is_ascii_hexdigit()));

        let r = ask(port, &json!({"token": token, "tool": "status", "args": {"goal": "See what is open"}, "client": "claude-code"}).to_string()).unwrap();
        assert_eq!(r["ok"], true);
        assert!(r["text"].as_str().unwrap().starts_with("Assistant access: see only."));
        assert!(r.get("image").is_none());

        // No client is fine, and a control tool is refused by the app.
        let r = ask(port, &json!({"token": token, "tool": "click", "args": {"goal": "Click", "x": 1, "y": 1}}).to_string()).unwrap();
        assert_eq!(r, json!({"ok": false, "text": tools::SEE_ONLY}));

        for bad in [
            json!({"token": "0".repeat(64), "tool": "status", "args": {"goal": "g"}}).to_string(),
            json!({"token": "", "tool": "status", "args": {"goal": "g"}}).to_string(),
            json!({"token": &token[..63], "tool": "status", "args": {"goal": "g"}}).to_string(),
            json!({"tool": "status", "args": {"goal": "g"}}).to_string(),
            json!({"token": token}).to_string(),
            "not json".to_string(),
        ] {
            assert_eq!(ask(port, &bad).unwrap(), json!({"ok": false, "text": "Bad request."}), "{bad}");
        }

        // Only what had the secret reached the app.
        let all = app.history.all();
        assert_eq!(all.len(), 2);
        assert_eq!((all[0].tool.as_str(), all[0].client.as_str(), all[0].goal.as_str()), ("status", "claude-code", "See what is open"));
        assert_eq!((all[1].tool.as_str(), all[1].client.as_str(), all[1].ok), ("click", "", false));

        // Changing access starts over: the old secret and port are gone.
        link.apply(Access::Control);
        let (port2, token2) = read_link(&file);
        assert_ne!(token, token2);
        assert!(ask(port, "{}").is_none() || port == port2);
        let stale = ask(port2, &json!({"token": token, "tool": "status", "args": {"goal": "g"}}).to_string()).unwrap();
        assert_eq!(stale["text"], "Bad request.");

        link.apply(Access::Off);
        assert!(!link.listening() && !file.exists());
        assert!(ask(port2, "{}").is_none(), "the port is closed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn only_this_user_can_read_the_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("mode");
        let file = dir.join("assistant.json");
        // A file left behind, open to all: it is replaced, not reused.
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&file, "old").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();

        let link = Link::at(Arc::new(FakeApp::new(Access::See)), file.clone());
        link.apply(Access::See);
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        read_link(&file);
        drop(link);
        assert!(!file.exists(), "dropping the link removes the file");

        // A folder the link makes is this user's only.
        let file = dir.join("made").join("assistant.json");
        let link = Link::at(Arc::new(FakeApp::new(Access::See)), file.clone());
        link.apply(Access::Control);
        assert_eq!(std::fs::metadata(file.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
        link.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_line_that_is_too_long_or_never_ends_gets_no_answer() {
        let dir = scratch("long");
        let file = dir.join("assistant.json");
        let app = Arc::new(FakeApp::new(Access::See));
        let link = Link::at(app.clone(), file.clone());
        link.apply(Access::See);
        let (port, _) = read_link(&file);

        let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        let chunk = vec![b'a'; 1 << 16];
        let mut wrote = 0;
        // The app hangs up part way; writing then fails, which is fine.
        while wrote < LINE_MAX + (1 << 18) && s.write_all(&chunk).is_ok() {
            wrote += chunk.len();
        }
        let mut got = Vec::new();
        let _ = s.read_to_end(&mut got);
        assert!(got.is_empty());

        // Hanging up without a newline.
        let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        s.write_all(b"{\"token\"").unwrap();
        s.shutdown(std::net::Shutdown::Write).unwrap();
        let _ = s.read_to_end(&mut got);
        assert!(got.is_empty());
        assert!(app.history.all().is_empty());
        drop(link);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn calls_run_one_at_a_time() {
        let dir = scratch("one");
        let file = dir.join("assistant.json");
        let app = Arc::new(FakeApp::new(Access::See));
        let link = Link::at(app.clone(), file.clone());
        link.apply(Access::See);
        let (port, token) = read_link(&file);

        // Hold the turn, as a running call would, and send three calls.
        let turn = link.work.clone();
        let held = turn.lock().unwrap();
        let line = json!({"token": token, "tool": "status", "args": {"goal": "g"}}).to_string();
        let asking: Vec<_> = (0..3)
            .map(|_| {
                let line = line.clone();
                std::thread::spawn(move || ask(port, &line))
            })
            .collect();
        std::thread::sleep(Duration::from_millis(300));
        assert!(app.history.all().is_empty(), "nothing runs while another call has the turn");
        drop(held);
        for a in asking {
            assert_eq!(a.join().unwrap().unwrap()["ok"], true);
        }
        assert_eq!(app.history.all().len(), 3);
        drop(link);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_call_waiting_when_access_goes_off_is_dropped() {
        let dir = scratch("off");
        let file = dir.join("assistant.json");
        let app = Arc::new(FakeApp::new(Access::Control));
        let link = Link::at(app.clone(), file.clone());
        link.apply(Access::Control);
        let (port, token) = read_link(&file);

        let turn = link.work.clone();
        let held = turn.lock().unwrap();
        let line = json!({"token": token, "tool": "disconnect", "args": {"goal": "g"}}).to_string();
        let waiting = std::thread::spawn(move || ask(port, &line));
        std::thread::sleep(Duration::from_millis(300));
        link.apply(Access::Off);
        drop(held);
        assert!(waiting.join().unwrap().is_none());
        assert!(app.history.all().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn secrets() {
        assert!(same(b"abc", b"abc"));
        assert!(!same(b"abc", b"abd") && !same(b"abc", b"ab") && !same(b"", b""));
        let (a, b) = (random_bytes().unwrap(), random_bytes().unwrap());
        assert_ne!(a, b);
        assert_eq!(hex(&[0, 255, 16]), "00ff10");
    }
}
