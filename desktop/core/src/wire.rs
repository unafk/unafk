//! The lines a client and a host exchange. See "Host protocol" in AGENTS.md.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use serde::Deserialize;

pub const PORT: u16 = 47800;

/// The first line of a video connection.
#[derive(Clone, Debug)]
pub struct StreamRequest {
    pub height: u32,
    pub fps: u32,
    pub kbps: u32,
    pub display: u32,
    pub cursor: bool,
}

impl Default for StreamRequest {
    fn default() -> Self {
        StreamRequest { height: 1440, fps: 60, kbps: 20000, display: 0, cursor: true }
    }
}

impl StreamRequest {
    pub fn line(&self) -> String {
        format!(
            "{{\"h\":{},\"fps\":{},\"kbps\":{},\"display\":{},\"cursor\":{}}}",
            self.height, self.fps, self.kbps, self.display, self.cursor
        )
    }
}

/// The host's answer to a video connection, or its refusal.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct StreamHeader {
    pub w: Option<u32>,
    pub h: Option<u32>,
    pub fps: Option<u32>,
    pub display: Option<u32>,
    pub screen: Option<bool>,
    pub control: Option<bool>,
    pub nopointer: Option<bool>,
    /// With `screen:false`: why the host shows a test pattern, in words for
    /// the user. Newer hosts only.
    pub why: Option<String>,
    pub error: Option<String>,
    pub ended: Option<bool>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct HostDisplay {
    pub id: u32,
    pub name: Option<String>,
    pub w: u32,
    pub h: u32,
    pub main: Option<bool>,
    #[serde(rename = "virtual")]
    pub is_virtual: Option<bool>,
    pub seen: Option<bool>,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub pw: Option<f64>,
    pub ph: Option<f64>,
}

impl HostDisplay {
    pub fn label(&self) -> String {
        let name = match &self.name {
            Some(n) if !n.is_empty() => n.clone(),
            _ => format!("Screen {}", self.id),
        };
        let mut s = format!("{name} · {}×{}", self.w, self.h);
        if self.main == Some(true) {
            s += " · main";
        }
        if self.is_virtual == Some(true) {
            s += " · virtual";
        }
        s
    }
}

/// Opens a connection to a host, with Nagle off.
pub fn dial(host: &str, timeout: Duration) -> Result<TcpStream, String> {
    let addrs = (host, PORT).to_socket_addrs().map_err(|e| format!("Could not reach {host}: {e}"))?;
    let mut last = format!("Could not reach {host}.");
    for a in addrs {
        match TcpStream::connect_timeout(&a, timeout) {
            Ok(s) => {
                let _ = s.set_nodelay(true);
                return Ok(s);
            }
            Err(e) => last = format!("Could not reach {host}: {e}"),
        }
    }
    Err(last)
}

/// Sends one of the short requests a host answers with one JSON line.
pub fn command(host: &str, line: &str, timeout: Duration) -> Result<String, String> {
    let mut s = dial(host, timeout)?;
    let _ = s.set_read_timeout(Some(timeout));
    s.write_all(format!("{line}\n").as_bytes()).map_err(|e| format!("Could not reach {host}: {e}"))?;
    let mut out = String::new();
    BufReader::new(s).read_line(&mut out).map_err(|_| format!("{host} did not answer in time."))?;
    if out.trim().is_empty() {
        return Err(format!("No answer from {host}."));
    }
    Ok(out.trim_end().to_string())
}

/// Sends a display request ("displays", "add", "remove", "main") and returns
/// the display list that comes back.
pub fn displays(host: &str, line: &str, timeout: Duration) -> Result<Vec<HostDisplay>, String> {
    #[derive(Deserialize)]
    struct List {
        displays: Vec<HostDisplay>,
    }
    let reply = command(host, line, timeout)?;
    if let Ok(l) = serde_json::from_str::<List>(&reply) {
        return Ok(l.displays);
    }
    match serde_json::from_str::<StreamHeader>(&reply).ok().and_then(|h| h.error) {
        Some(e) if e == "paused" => Err("The host is paused on that computer.".into()),
        Some(e) => Err(e),
        None => Err(format!("{host} sent something that is not an unafk answer.")),
    }
}

pub const DISPLAYS: &str = "{\"cmd\":\"displays\"}";
