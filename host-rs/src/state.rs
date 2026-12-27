//! Who is connected, the settings, pause and "ended" state. The same rules as
//! the Go host's state.go.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::logf;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Closes one connection.
pub type Cancel = Arc<dyn Fn() + Send + Sync>;

/// What the person at this computer has chosen, kept across restarts.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub sound: bool,
    pub awake: bool,
    #[serde(rename = "setupDone")]
    pub setup_done: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { sound: true, awake: true, setup_done: false }
    }
}

/// How long a peer without a picture still counts as connected: a device
/// opens a new connection for every screen it looks at, so switching screens
/// must not look like leaving and coming back.
const PEER_GRACE: Duration = Duration::from_secs(5);
/// How long a peer whose session was ended here is told so instead of let in.
const ENDED_WINDOW: Duration = Duration::from_secs(6);
#[allow(dead_code)] // for the tray menu
const PAUSE_LENGTH: Duration = Duration::from_secs(3600);

struct Peer {
    serial: u64,
    since: Instant,
    video: HashMap<u64, Cancel>,
    audio: HashMap<u64, Cancel>,
    /// Bumped by every join; a pending leave only happens if it is unchanged.
    generation: u64,
    leave_pending: bool,
    #[allow(dead_code)]
    last_input: Arc<AtomicI64>,
}

struct State {
    cfg: Settings,
    peers: HashMap<String, Peer>,
    ended: HashMap<String, Instant>,
    next: u64,
    paused_until: Option<Instant>,
}

static ST: Mutex<Option<State>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut g = ST.lock().unwrap();
    let st = g.get_or_insert_with(|| State {
        cfg: Settings::default(),
        peers: HashMap::new(),
        ended: HashMap::new(),
        next: 0,
        paused_until: None,
    });
    f(st)
}

pub fn load_settings() {
    if let Ok(data) = std::fs::read(crate::platform::settings_path())
        && let Ok(cfg) = serde_json::from_slice::<Settings>(&data) {
            with(|st| st.cfg = cfg);
        }
}

#[allow(dead_code)] // for the tray menu
fn save_settings(cfg: &Settings) {
    let path = crate::platform::settings_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(&path, serde_json::to_vec(cfg).unwrap()) {
        logf!("settings: {e}");
    }
}

pub fn settings() -> Settings {
    with(|st| st.cfg.clone())
}

pub fn sound_on() -> bool {
    with(|st| st.cfg.sound)
}

/// Why `who` may not connect right now: "paused", "ended", or "" if it may. A
/// device that is already connected is not shut out by a pause, since it opens
/// new connections just to change screen.
pub fn refusal(who: &str) -> &'static str {
    with(|st| {
        if let Some(t) = st.ended.get(who) {
            if t.elapsed() < ENDED_WINDOW {
                return "ended";
            }
            st.ended.remove(who);
        }
        if st.paused_until.is_some_and(|t| Instant::now() < t) && !st.peers.contains_key(who) {
            return "paused";
        }
        ""
    })
}

/// One connection of a peer, recorded by `join` and removed when dropped.
pub struct Conn {
    name: String,
    serial: u64,
    id: u64,
    pub last_input: Arc<AtomicI64>,
}

impl Conn {
    pub fn touched(&self) {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as i64).unwrap_or(0);
        self.last_input.store(now, Ordering::Relaxed);
    }
}

/// Records a connection from `who`; `cancel` closes it.
pub fn join(who: &str, audio: bool, cancel: Cancel) -> Conn {
    with(|st| {
        st.next += 1;
        let id = st.next;
        let serial = id;
        let p = st.peers.entry(who.to_string()).or_insert_with(|| Peer {
            serial,
            since: Instant::now(),
            video: HashMap::new(),
            audio: HashMap::new(),
            generation: 0,
            leave_pending: false,
            last_input: Arc::new(AtomicI64::new(0)),
        });
        p.generation += 1;
        p.leave_pending = false;
        if audio {
            p.audio.insert(id, cancel);
        } else {
            p.video.insert(id, cancel);
        }
        Conn { name: who.to_string(), serial: p.serial, id, last_input: p.last_input.clone() }
    })
}

impl Drop for Conn {
    fn drop(&mut self) {
        let (name, serial) = (self.name.clone(), self.serial);
        let generation = with(|st| {
            let p = st.peers.get_mut(&name).filter(|p| p.serial == serial)?;
            p.video.remove(&self.id);
            p.audio.remove(&self.id);
            if !p.video.is_empty() || p.leave_pending {
                return None;
            }
            p.leave_pending = true;
            Some(p.generation)
        });
        let Some(generation) = generation else { return };
        std::thread::spawn(move || {
            std::thread::sleep(PEER_GRACE);
            let gone = with(|st| {
                let p = st.peers.get(&name)?;
                if p.serial != serial || p.generation != generation || !p.video.is_empty() {
                    return None;
                }
                let p = st.peers.remove(&name)?;
                Some((p.since, p.audio.into_values().collect::<Vec<_>>()))
            });
            if let Some((since, audio)) = gone {
                for c in audio {
                    c();
                }
                crate::platform::notify("unafk host", &format!("{name} disconnected after {}.", span(since.elapsed())));
            }
        });
    }
}

fn span(d: Duration) -> String {
    let s = d.as_secs();
    if s < 60 {
        "less than a minute".into()
    } else if s < 3600 {
        format!("{} min", s / 60)
    } else {
        format!("{} h {} min", s / 3600, s / 60 % 60)
    }
}

/// Closes every connection of the named device, or of all devices if name is
/// empty, and has the device told that the session was ended here.
#[allow(dead_code)] // for the tray menu
pub fn end_peer(name: &str) {
    let cancels: Vec<Cancel> = with(|st| {
        let mut out = Vec::new();
        let now = Instant::now();
        for (n, p) in &st.peers {
            if !name.is_empty() && n != name {
                continue;
            }
            out.extend(p.video.values().cloned());
            out.extend(p.audio.values().cloned());
            logf!("session with {n} ended at this computer");
        }
        let names: Vec<String> = st.peers.keys().filter(|n| name.is_empty() || *n == name).cloned().collect();
        for n in names {
            st.ended.insert(n, now);
        }
        out
    });
    for c in cancels {
        c();
    }
}

#[allow(dead_code)] // for the tray menu
pub fn set_sound(on: bool) {
    let cancels: Vec<Cancel> = with(|st| {
        st.cfg.sound = on;
        save_settings(&st.cfg);
        if on { Vec::new() } else { st.peers.values().flat_map(|p| p.audio.values().cloned()).collect() }
    });
    for c in cancels {
        c();
    }
}

#[allow(dead_code)] // for the tray menu
pub fn set_awake(on: bool) {
    with(|st| {
        st.cfg.awake = on;
        save_settings(&st.cfg);
    });
    crate::platform::keep_awake(on);
}

#[allow(dead_code)] // for the tray menu
pub fn set_paused(on: bool) {
    with(|st| st.paused_until = if on { Some(Instant::now() + PAUSE_LENGTH) } else { None });
    logf!("pause: {on}");
}
