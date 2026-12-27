//! The user's computers, from Tailscale on this computer.
//!
//! On Linux tailscaled is asked directly over its socket, and its command
//! line tool only when that fails. On Windows the tool is asked.

use std::io::Read;
use std::net::{TcpStream, ToSocketAddrs};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::Value;

use crate::wire;

/// One of the user's computers on the tailnet.
#[derive(Clone, Debug, Default)]
pub struct Computer {
    pub name: String,
    /// Its Tailscale address.
    pub address: String,
    /// "macOS", "linux", "windows", … as Tailscale says it.
    pub os: String,
    pub online: bool,
    /// Whether the unafk host answers there; none until asked.
    pub host: Option<bool>,
    /// Whether SSH answers there; none until asked.
    pub ssh: Option<bool>,
}

impl Computer {
    /// A Mac, Linux or Windows computer: something that can run the host.
    /// Phones and headsets are on the tailnet too.
    pub fn is_computer(&self) -> bool {
        matches!(self.os.to_lowercase().as_str(), "macos" | "linux" | "windows")
    }
}

/// This computer, whose own host answers on the loopback address. Not part
/// of `computers()`.
pub fn this_computer() -> Computer {
    Computer {
        name: "This computer".into(),
        address: "127.0.0.1".into(),
        os: std::env::consts::OS.into(),
        online: true,
        host: None,
        ssh: Some(false),
    }
}

/// This user's other computers and devices: the ones signed in to Tailscale
/// as the same user as this computer. Online ones first, then by name.
///
/// Does not contact them. `host` and `ssh` are none where `probe` has
/// something to find out, and already false for a device that is offline or
/// cannot run the host. `ssh` is already true where Tailscale SSH is on.
pub fn computers() -> Result<Vec<Computer>, String> {
    let status = match local_status() {
        Some(s) => s,
        None => cli_status()?,
    };
    from_status(&status)
}

/// Asks one computer whether the host answers there (its `displays`
/// command) and whether SSH does (port 22 takes a connection), and fills in
/// what is still none. Takes up to a few seconds.
pub fn probe(c: &mut Computer) {
    const WAIT: Duration = Duration::from_secs(3);
    let address = c.address.clone();
    let (ask_host, ask_ssh) = (c.host.is_none(), c.ssh.is_none());
    // Both at once, so a computer that answers neither costs one wait.
    let (host, ssh) = std::thread::scope(|s| {
        let ssh = ask_ssh.then(|| s.spawn(|| answers(&address, 22, WAIT)));
        let host = ask_host.then(|| wire::displays(&address, wire::DISPLAYS, WAIT).is_ok());
        (host, ssh.map(|h| h.join().unwrap_or(false)))
    });
    if host.is_some() {
        c.host = host;
    }
    if ssh.is_some() {
        c.ssh = ssh;
    }
}

/// Whether something accepts a connection there in time.
pub fn answers(host: &str, port: u16, timeout: Duration) -> bool {
    let Ok(addrs) = (host, port).to_socket_addrs() else { return false };
    addrs.take(2).any(|a| TcpStream::connect_timeout(&a, timeout).is_ok())
}

/// Reads the list out of Tailscale's status (`tailscale status --json`).
fn from_status(st: &Value) -> Result<Vec<Computer>, String> {
    if let Some(state) = st["BackendState"].as_str().filter(|s| *s != "Running") {
        return Err(format!("Tailscale is not connected ({state}). Open Tailscale and sign in."));
    }
    // A host only serves its own user, so other people's devices, and
    // tagged ones, have no place in the list.
    let me = &st["Self"]["UserID"];
    let mut list = Vec::new();
    for peer in st["Peer"].as_object().into_iter().flat_map(|m| m.values()) {
        if !me.is_null() && peer["UserID"] != *me {
            continue;
        }
        let Some(address) = peer["TailscaleIPs"][0].as_str() else { continue };
        let mut c = Computer {
            name: peer["HostName"].as_str().filter(|n| !n.is_empty()).unwrap_or(address).to_string(),
            address: address.to_string(),
            os: peer["OS"].as_str().unwrap_or("").to_string(),
            online: peer["Online"].as_bool().unwrap_or(false),
            host: None,
            ssh: None,
        };
        if !c.online || !c.is_computer() {
            c.host = Some(false);
            c.ssh = Some(false);
        } else if peer["sshHostKeys"].as_array().is_some_and(|k| !k.is_empty()) {
            c.ssh = Some(true); // Tailscale SSH is on there
        }
        list.push(c);
    }
    list.sort_by_key(|c| (!c.online, c.name.to_lowercase()));
    Ok(list)
}

/// The body of an HTTP answer with status 200, whole or sent in chunks.
#[cfg(any(unix, test))]
fn http_body(raw: &[u8]) -> Option<Vec<u8>> {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = String::from_utf8_lossy(&raw[..split]).to_lowercase();
    let body = &raw[split + 4..];
    let mut lines = head.split("\r\n");
    if lines.next()?.split(' ').nth(1)? != "200" {
        return None;
    }
    if !lines.any(|l| l.starts_with("transfer-encoding:") && l.contains("chunked")) {
        return Some(body.to_vec());
    }
    let mut out = Vec::new();
    let mut rest = body;
    loop {
        let end = rest.windows(2).position(|w| w == b"\r\n")?;
        let size = std::str::from_utf8(&rest[..end]).ok()?.split(';').next()?.trim();
        let n = usize::from_str_radix(size, 16).ok()?;
        rest = &rest[end + 2..];
        if n == 0 {
            return Some(out);
        }
        out.extend_from_slice(rest.get(..n)?);
        rest = rest.get(n + 2..)?;
    }
}

/// tailscaled's own local API, which its command line tool uses too. Asked
/// first: it needs no other program and cannot hang on one.
#[cfg(unix)]
fn local_status() -> Option<Value> {
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    for path in ["/run/tailscale/tailscaled.sock", "/var/run/tailscale/tailscaled.sock"] {
        let Ok(mut s) = UnixStream::connect(path) else { continue };
        let _ = s.set_read_timeout(Some(Duration::from_secs(4)));
        let _ = s.set_write_timeout(Some(Duration::from_secs(4)));
        // HTTP/1.0, so the answer ends where the connection does.
        if s.write_all(b"GET /localapi/v0/status HTTP/1.0\r\nHost: local-tailscaled.sock\r\n\r\n").is_err() {
            continue;
        }
        let mut raw = Vec::new();
        if s.read_to_end(&mut raw).is_err() {
            continue;
        }
        let status = http_body(&raw).and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        if let Some(st) = status.filter(|st| !st["BackendState"].is_null()) {
            return Some(st);
        }
    }
    None
}

#[cfg(not(unix))]
fn local_status() -> Option<Value> {
    None
}

/// Where Tailscale's command line tool may be.
fn tools() -> Vec<std::path::PathBuf> {
    let mut list = vec![std::path::PathBuf::from("tailscale")];
    if cfg!(windows) {
        let programs = std::env::var_os("ProgramFiles").unwrap_or_else(|| r"C:\Program Files".into());
        list.push(std::path::Path::new(&programs).join("Tailscale").join("tailscale.exe"));
    }
    list
}

/// `tailscale status --json`.
fn cli_status() -> Result<Value, String> {
    let mut child = None;
    for tool in tools() {
        let mut cmd = Command::new(tool);
        cmd.args(["status", "--json"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(windows)]
        {
            // CREATE_NO_WINDOW: without it a console window flashes up when
            // the app, which has none, starts a console program.
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        match cmd.spawn() {
            Ok(c) => {
                child = Some(c);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err("Could not run Tailscale's command line tool.".into()),
        }
    }
    let Some(mut child) = child else {
        return Err("Tailscale is not installed on this computer. Install it and sign in to see your devices.".into());
    };
    // Read both pipes on threads of their own: the tool can hang, and the
    // wait for it must end anyway.
    let (tx, rx) = mpsc::channel();
    let mut pipes = (child.stdout.take(), child.stderr.take());
    std::thread::spawn(move || {
        let read = |p: &mut dyn Read| {
            let mut b = Vec::new();
            let _ = p.read_to_end(&mut b);
            b
        };
        let err = pipes.1.take().map(|mut p| std::thread::spawn(move || read(&mut p)));
        let out = pipes.0.as_mut().map(|p| read(p)).unwrap_or_default();
        let err = err.and_then(|h| h.join().ok()).unwrap_or_default();
        let _ = tx.send((out, err));
    });
    let answer = rx.recv_timeout(Duration::from_secs(6));
    let _ = child.kill();
    let _ = child.wait();
    let Ok((out, err)) = answer else {
        return Err("Tailscale did not answer. Restart Tailscale, then try again.".into());
    };
    serde_json::from_slice::<Value>(&out).map_err(|_| {
        let err = String::from_utf8_lossy(&err);
        let why = err.lines().next().filter(|l| !l.trim().is_empty()).unwrap_or("it gave no answer");
        format!("Tailscale did not list your devices: {why}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn status() -> Value {
        json!({
            "BackendState": "Running",
            "Self": {"UserID": 7, "HostName": "desk", "TailscaleIPs": ["192.0.2.1"]},
            "Peer": {
                "k1": {"HostName": "studio", "OS": "macOS", "UserID": 7, "Online": true, "TailscaleIPs": ["192.0.2.2", "2001:db8::2"]},
                "k2": {"HostName": "Attic", "OS": "linux", "UserID": 7, "Online": true, "TailscaleIPs": ["192.0.2.3"], "sshHostKeys": ["ssh-ed25519 AAAA"]},
                "k3": {"HostName": "phone", "OS": "android", "UserID": 7, "Online": true, "TailscaleIPs": ["192.0.2.4"]},
                "k4": {"HostName": "old", "OS": "windows", "UserID": 7, "Online": false, "TailscaleIPs": ["192.0.2.5"]},
                "k5": {"HostName": "theirs", "OS": "linux", "UserID": 8, "Online": true, "TailscaleIPs": ["192.0.2.6"]},
                "k6": {"HostName": "noaddress", "OS": "linux", "UserID": 7, "Online": true},
            },
        })
    }

    #[test]
    fn list() {
        let l = from_status(&status()).unwrap();
        let names: Vec<&str> = l.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Attic", "phone", "studio", "old"]);
        // Tailscale SSH is known without asking; the host is not.
        assert_eq!((l[0].host, l[0].ssh), (None, Some(true)));
        assert_eq!((l[2].host, l[2].ssh, l[2].address.as_str()), (None, None, "192.0.2.2"));
        // A phone and an offline computer are not asked at all.
        assert_eq!((l[1].host, l[1].ssh), (Some(false), Some(false)));
        assert_eq!((l[3].host, l[3].ssh, l[3].online), (Some(false), Some(false), false));
        assert!(l[2].is_computer() && !l[1].is_computer());
    }

    #[test]
    fn not_connected() {
        let e = from_status(&json!({"BackendState": "NeedsLogin"})).unwrap_err();
        assert_eq!(e, "Tailscale is not connected (NeedsLogin). Open Tailscale and sign in.");
    }

    #[test]
    fn http() {
        assert_eq!(http_body(b"HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{\"a\":1}").unwrap(), b"{\"a\":1}");
        assert!(http_body(b"HTTP/1.0 403 Forbidden\r\n\r\nno").is_none());
        assert!(http_body(b"HTTP/1.0 200 OK\r\n").is_none());
        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\n{\"a\"\r\n3;x=y\r\n:1}\r\n0\r\n\r\n";
        assert_eq!(http_body(chunked).unwrap(), b"{\"a\":1}");
        assert!(http_body(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n9\r\n{\"a\"").is_none());
    }

    #[test]
    fn nothing_listens() {
        // Port 1 on this computer: refused at once.
        assert!(!answers("127.0.0.1", 1, Duration::from_millis(500)));
        let mut c = Computer { address: "127.0.0.1".into(), host: Some(false), ssh: Some(true), ..Default::default() };
        probe(&mut c); // nothing left to ask
        assert_eq!((c.host, c.ssh), (Some(false), Some(true)));
    }
}
