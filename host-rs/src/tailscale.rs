//! What the host needs from Tailscale: this machine's tailnet address, who
//! owns it, and who owns the device on the other end of a connection. All of
//! it comes from the tailscale command line tool.

use std::io::Read;
use std::net::SocketAddr;
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde::Deserialize;

fn tailscale(args: &[&str]) -> Result<Vec<u8>, String> {
    let cli = crate::platform::tailscale_cli().ok_or("tailscale is not installed")?;
    let mut child = crate::platform::command(&cli)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("tailscale: {e}"))?;
    let mut out = child.stdout.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = out.read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let buf = reader.join().unwrap_or_default();
                return if status.success() { Ok(buf) } else { Err(format!("tailscale {}: {status}", args[0])) };
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("tailscale {}: timed out", args[0]));
            }
        }
    }
}

/// This machine's tailnet address and the id of the user it belongs to.
pub fn this_node() -> Result<(String, i64), String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Status {
        #[serde(rename = "Self")]
        me: Option<Node>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Node {
        #[serde(rename = "UserID", default)]
        user_id: i64,
        #[serde(rename = "TailscaleIPs", default)]
        ips: Option<Vec<String>>,
    }
    let out = tailscale(&["status", "--json"])?;
    let st: Status = serde_json::from_slice(&out).map_err(|e| e.to_string())?;
    let me = st.me.ok_or("tailscale is not signed in")?;
    let ip = me.ips.unwrap_or_default().into_iter().next().ok_or("tailscale has no address yet")?;
    Ok((ip, me.user_id))
}

/// Whether the peer may control this machine: loopback, or a tailnet device
/// owned by the same user as this one. Also returns the device's name.
pub fn allowed(remote: SocketAddr, owner: i64) -> (String, bool) {
    if remote.ip().is_loopback() {
        return ("loopback".into(), true);
    }
    #[derive(Deserialize, Default)]
    #[serde(rename_all = "PascalCase", default)]
    struct Whois {
        node: WNode,
        user_profile: WUser,
    }
    #[derive(Deserialize, Default)]
    #[serde(rename_all = "PascalCase", default)]
    struct WNode {
        computed_name: String,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct WUser {
        #[serde(rename = "ID")]
        id: i64,
    }
    let Ok(out) = tailscale(&["whois", "--json", &remote.to_string()]) else {
        return (String::new(), false);
    };
    let w: Whois = serde_json::from_slice(&out).unwrap_or_default();
    let ok = w.user_profile.id != 0 && w.user_profile.id == owner;
    (w.node.computed_name, ok)
}
