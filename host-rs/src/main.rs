//! unafk-host shares this computer's displays with the unafk apps. This is
//! the Rust host; for now it runs on Windows, and the parts that differ per
//! system live in `platform`.
//!
//! It listens only on this machine's Tailscale address (and loopback, for
//! local testing) and accepts a connection only from a device owned by the
//! same Tailscale user, so "signed in to my tailnet" is the whole access model.
//! The protocol is the one in the repository's CLAUDE.md, the same as the Go
//! host's.

// A release build is a GUI program, so starting it opens no console window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod display;
mod log;
mod platform;
mod state;
mod tailscale;

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use display::{Display, find_display};
use state::Cancel;

const PORT: u16 = 47800;

/// The first line of every connection.
#[derive(Deserialize)]
#[serde(default)]
struct Hello {
    /// A second connection that carries sound instead of video.
    audio: bool,
    /// A short request: "displays", "add", "remove", "main" (answered with the
    /// display list), "app" or "apk" (the apps updating themselves).
    cmd: String,
    /// Which app "app"/"apk" is about: "" the headset app, "android" the phone app.
    app: String,
    /// false leaves the pointer out of the picture, for a viewer that draws its own.
    cursor: Option<bool>,
    id: u32,
    w: i32,
    /// With "add", move the desktop onto the new screen.
    take: bool,
    /// The screen to stream; 0 means the main one.
    display: u32,
    h: i32,
    fps: i32,
    kbps: i32,
}

impl Default for Hello {
    fn default() -> Self {
        Hello {
            audio: false,
            cmd: String::new(),
            app: String::new(),
            cursor: None,
            id: 0,
            w: 0,
            take: false,
            display: 0,
            h: 1080,
            fps: 60,
            kbps: 15000,
        }
    }
}

#[derive(Serialize)]
struct Header {
    w: i32,
    h: i32,
    fps: i32,
    display: u32,
    /// false: the screen cannot be captured, a test pattern follows.
    screen: bool,
    /// false: input cannot be sent.
    control: bool,
    /// The pointer was left out of the picture, as the viewer asked.
    nopointer: bool,
}

/// One pointer or key message from a viewer.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Event {
    t: String, // m move, b button, s scroll, k key, u text
    s: String,
    x: f64,
    y: f64,
    b: i32,
    d: bool,
    dx: f64,
    dy: f64,
    c: i32,
    m: i32,
}

/// One viewer per display: a new session for a display ends its previous one.
static SESSIONS: Mutex<Option<HashMap<u32, (u64, Cancel)>>> = Mutex::new(None);
static SESSION_SERIAL: AtomicU64 = AtomicU64::new(0);

/// Extra screens made for viewers only make sense while someone is looking
/// through them, so they go away a little after the last viewer has left.
static VIEWERS: Mutex<(i32, u64)> = Mutex::new((0, 0)); // count, generation
const VIRTUAL_SCREEN_GRACE: Duration = Duration::from_secs(45);

struct Viewer;

impl Viewer {
    fn arrive() -> Viewer {
        let mut v = VIEWERS.lock().unwrap();
        v.0 += 1;
        v.1 += 1;
        Viewer
    }
}

impl Drop for Viewer {
    fn drop(&mut self) {
        let (generation, none) = {
            let mut v = VIEWERS.lock().unwrap();
            v.0 -= 1;
            v.1 += 1;
            (v.1, v.0 == 0)
        };
        if !none {
            return;
        }
        std::thread::spawn(move || {
            std::thread::sleep(VIRTUAL_SCREEN_GRACE);
            let still = {
                let v = VIEWERS.lock().unwrap();
                v.0 == 0 && v.1 == generation
            };
            if still {
                for d in platform::displays().into_iter().filter(|d| d.is_virtual) {
                    logf!("no viewer left: removed virtual display {}: {}", d.id, platform::remove_virtual_display(d.id));
                }
            }
        });
    }
}

fn write_line(conn: &mut TcpStream, v: &impl Serialize) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(v).unwrap();
    line.push(b'\n');
    conn.write_all(&line)
}

fn closer(conn: &TcpStream) -> Cancel {
    let c = conn.try_clone().ok();
    Arc::new(move || {
        if let Some(c) = &c {
            let _ = c.shutdown(Shutdown::Both);
        }
    })
}

fn serve(mut conn: TcpStream, who: String) {
    let _ = conn.set_nodelay(true);
    let Ok(rd) = conn.try_clone() else { return };
    let mut rd = BufReader::new(rd);
    let _ = conn.set_read_timeout(Some(Duration::from_secs(10)));
    let mut line = String::new();
    if rd.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let _ = conn.set_read_timeout(None);
    let mut h: Hello = serde_json::from_str(&line).unwrap_or_default();

    // A paused host, or one where this device's session was just ended, says
    // so in one line. Older apps do not know the words and simply try again.
    let why = state::refusal(&who);
    if !why.is_empty() && h.cmd != "app" && h.cmd != "apk" {
        if why == "ended" && h.cmd.is_empty() && !h.audio {
            let _ = conn.write_all(b"{\"ended\":true,\"error\":\"ended\"}\n");
        } else if why == "paused" {
            let _ = conn.write_all(b"{\"error\":\"paused\"}\n");
        }
        return;
    }
    if h.audio {
        return serve_audio(conn, &who);
    }
    if h.cmd == "app" || h.cmd == "apk" {
        return serve_app(conn, &who, h.cmd == "apk", &h.app);
    }
    if !h.cmd.is_empty() {
        return serve_command(conn, &who, &h);
    }
    h.h = h.h.clamp(480, 2160);
    h.fps = h.fps.clamp(15, 60);
    h.kbps = h.kbps.clamp(1000, 80000);

    let Some(disp) = find_display(h.display) else {
        logf!("{who} asked for display {}, which does not exist", h.display);
        let _ = conn.write_all(b"{\"error\":\"This screen no longer exists on the computer.\"}\n");
        return;
    };
    let _viewer = Viewer::arrive();
    let out_h = h.h.min(disp.h) & !1;
    let out_w = (disp.w * out_h / disp.h.max(1)) & !1;

    let cancel = closer(&conn);
    let peer = state::join(&who, false, cancel.clone());
    let serial = SESSION_SERIAL.fetch_add(1, Ordering::Relaxed);
    {
        let mut s = SESSIONS.lock().unwrap();
        let s = s.get_or_insert_with(HashMap::new);
        if let Some((_, old)) = s.insert(disp.id, (serial, cancel.clone())) {
            old();
        }
    }
    struct Unregister(u32, u64);
    impl Drop for Unregister {
        fn drop(&mut self) {
            if let Some(s) = SESSIONS.lock().unwrap().as_mut()
                && s.get(&self.0).is_some_and(|(serial, _)| *serial == self.1) {
                    s.remove(&self.0);
                }
        }
    }
    let _unregister = Unregister(disp.id, serial);

    // The display is kept awake while someone watches; this wakes it if the
    // user put it to sleep by hand.
    platform::wake_display();
    let _awake = platform::hold_awake();

    let with_cursor = h.cursor.unwrap_or(true);
    let mut video = match platform::start_video(&disp, out_w, out_h, h.fps, h.kbps, with_cursor) {
        Ok(v) => v,
        Err(e) => {
            logf!("video: {e}");
            return;
        }
    };
    let control = platform::can_control();
    let hdr = Header {
        w: out_w,
        h: out_h,
        fps: h.fps,
        display: disp.id,
        screen: video.screen,
        control,
        nopointer: video.screen && !with_cursor,
    };
    if write_line(&mut conn, &hdr).is_err() {
        return;
    }
    logf!(
        "session start: {who}, display {}, {out_w}x{out_h}@{} {}kbps (screen={} control={control})",
        disp.id,
        h.fps,
        h.kbps,
        video.screen
    );
    if conn.write_all(&video.first).is_err() {
        return;
    }

    let events = Arc::new(AtomicU64::new(0));
    let input = {
        let events = events.clone();
        let cancel = cancel.clone();
        let display = disp.id;
        std::thread::spawn(move || {
            let mut inj = platform::Injector::new(display);
            let mut line = String::new();
            loop {
                line.clear();
                if rd.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                let Ok(e) = serde_json::from_str::<Event>(&line) else { continue };
                events.fetch_add(1, Ordering::Relaxed);
                peer.touched();
                match e.t.as_str() {
                    "m" => inj.move_to(e.x, e.y),
                    "b" => inj.button(e.b, e.d, e.x, e.y),
                    "s" => inj.scroll(e.dx, e.dy),
                    "k" => inj.key(e.c, e.d, e.m),
                    "u" => inj.text(&e.s),
                    _ => {}
                }
            }
            // Lift anything this window still holds, so the computer is not
            // left with a stuck button or key.
            inj.release_all();
            cancel();
            drop(peer);
        })
    };

    let mut sent = video.first.len() as u64;
    let mut buf = vec![0u8; 64 << 10];
    loop {
        let n = match video.out.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        if conn.write_all(&buf[..n]).is_err() {
            break;
        }
        sent += n as u64;
    }
    cancel();
    video.stop();
    let _ = input.join();
    logf!(
        "session end: {who}, {:.1} MB sent, {} input events received",
        sent as f64 / 1e6,
        events.load(Ordering::Relaxed)
    );
}

/// Answers a display request and closes. Every answer is the current display
/// list, so the viewer always redraws from the real state.
fn serve_command(mut conn: TcpStream, who: &str, h: &Hello) {
    let pause = || std::thread::sleep(Duration::from_secs(1));
    match h.cmd.as_str() {
        "add" => {
            let (w, ht) = (h.w.clamp(640, 3840), h.h.clamp(480, 2160));
            let id = platform::add_virtual_display(w, ht);
            logf!("{who} asked for a {w}x{ht} virtual screen: display {id}");
            if id != 0 {
                pause(); // the system takes a moment to bring a new display up
                if h.take {
                    logf!("moved the desktop onto display {id}: {}", platform::gather_on(id));
                    pause();
                }
            }
        }
        "remove" => {
            logf!("{who} removed virtual display {}: {}", h.id, platform::remove_virtual_display(h.id));
            pause();
        }
        "main" => {
            logf!("{who} made display {} the main one: {}", h.id, platform::set_main_display(h.id));
            pause();
        }
        _ => {}
    }
    #[derive(Serialize)]
    struct List {
        displays: Vec<Display>,
    }
    let _ = write_line(&mut conn, &List { displays: platform::displays() });
}

/// Answers {"cmd":"app"} with the published app's size and SHA-256 (zero size
/// if none is published), and {"cmd":"apk"} with the same line followed by the
/// file. Android only installs it over the running app if it is signed with
/// the same key, so this cannot be used to swap in something else.
fn serve_app(mut conn: TcpStream, who: &str, with_file: bool, app: &str) {
    #[derive(Serialize)]
    struct Info<'a> {
        size: u64,
        sha256: String,
        /// Repeats which app this is, so a viewer can tell this host from an
        /// older one that only has the headset app.
        app: &'a str,
    }
    let mut path = platform::app_path();
    if app == "android" {
        path.set_file_name("unafk-android.apk");
    }
    let data = std::fs::read(&path).unwrap_or_default();
    let info = Info {
        size: data.len() as u64,
        sha256: if data.is_empty() { String::new() } else { hex(&Sha256::digest(&data)) },
        app,
    };
    if write_line(&mut conn, &info).is_err() || !with_file || data.is_empty() {
        return;
    }
    match conn.write_all(&data) {
        Ok(()) => logf!("{who} downloaded the app update: {} bytes", data.len()),
        Err(e) => logf!("{who} app update stopped: {e}"),
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Streams what this computer is playing: 48 kHz stereo 16-bit PCM, no
/// framing. It runs beside the video session and ends when the viewer closes
/// the connection.
fn serve_audio(mut conn: TcpStream, who: &str) {
    if !state::sound_on() {
        return;
    }
    let mut audio = match platform::start_audio() {
        Ok(a) => a,
        Err(e) => {
            logf!("audio: {e}");
            return;
        }
    };
    let cancel = closer(&conn);
    let _peer = state::join(who, true, cancel.clone());
    // The viewer sends nothing; a read error or end means it left.
    if let Ok(mut rd) = conn.try_clone() {
        let cancel = cancel.clone();
        std::thread::spawn(move || {
            let mut sink = [0u8; 256];
            while matches!(rd.read(&mut sink), Ok(n) if n > 0) {}
            cancel();
        });
    }
    let mut sent = 0u64;
    let mut buf = vec![0u8; 16 << 10];
    loop {
        let n = match audio.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        if conn.write_all(&buf[..n]).is_err() {
            break;
        }
        sent += n as u64;
    }
    cancel();
    logf!("audio end: {who}, {:.1} MB sent", sent as f64 / 1e6);
}

fn listen(addr: SocketAddr, owner: i64) {
    loop {
        let ln = match TcpListener::bind(addr) {
            Ok(l) => l,
            Err(e) => {
                logf!("listen {addr}: {e} (retrying)");
                std::thread::sleep(Duration::from_secs(10));
                continue;
            }
        };
        logf!("listening on {addr}");
        for conn in ln.incoming() {
            let conn = match conn {
                Ok(c) => c,
                Err(e) => {
                    logf!("accept {addr}: {e}");
                    continue;
                }
            };
            std::thread::spawn(move || {
                let Ok(remote) = conn.peer_addr() else { return };
                let (who, ok) = tailscale::allowed(remote, owner);
                if !ok {
                    logf!("refused {remote} ({who}): not one of this user's tailnet devices");
                    return;
                }
                serve(conn, who);
            });
        }
    }
}

fn main() {
    log::init(&platform::log_path());
    platform::init();
    state::load_settings();
    logf!(
        "unafk-host {} starting (screen={} control={})",
        state::VERSION,
        platform::can_see_screen(),
        platform::can_control()
    );
    platform::keep_awake(state::settings().awake);

    // UNAFK_PORT runs a second host beside an installed one, for testing.
    let port = std::env::var("UNAFK_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(PORT);
    std::thread::spawn(move || {
        let (ip, owner) = loop {
            match tailscale::this_node() {
                Ok(v) => break v,
                Err(e) => {
                    logf!("waiting for tailscale: {e}");
                    std::thread::sleep(Duration::from_secs(10));
                }
            }
        };
        std::thread::spawn(move || listen(SocketAddr::from(([127, 0, 0, 1], port)), owner));
        match ip.parse() {
            Ok(ip) => listen(SocketAddr::new(ip, port), owner),
            Err(e) => logf!("tailscale address {ip}: {e}"),
        }
    });

    platform::run_ui();
}
