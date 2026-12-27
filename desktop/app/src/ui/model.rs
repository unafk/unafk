//! What the window knows: the computers, the session, the assistant access
//! and the history. Everything here may be used from any thread; the window
//! reads a copy of the state every time it draws.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use eframe::egui;
use unafk_core::assistant::{self, Access, History, OnScreen};
use unafk_core::tailnet::{self, Computer};
use unafk_core::{Event, Frame, HostDisplay, Session, StreamRequest, keys, wire};

/// A picture quality the user can pick by name.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Preset {
    pub name: &'static str,
    pub height: u32,
    pub fps: u32,
    pub kbps: u32,
}

pub const PRESETS: [Preset; 4] = [
    Preset { name: "Full · 2160p 60", height: 2160, fps: 60, kbps: 40000 },
    Preset { name: "Sharp · 1440p 60", height: 1440, fps: 60, kbps: 20000 },
    Preset { name: "Balanced · 1080p 60", height: 1080, fps: 60, kbps: 12000 },
    Preset { name: "Light · 720p 30", height: 720, fps: 30, kbps: 4000 },
];

/// The preset a first start uses.
pub const DEFAULT_PRESET: usize = 1;

/// How often a lost session is tried again.
const RETRIES: u32 = 5;

/// What the window shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The list of computers.
    List,
    /// Waiting for a computer to answer.
    Connecting,
    /// A picture, or one on its way.
    Live,
    /// The session was lost and is being tried again.
    Retrying,
    /// The session ended and will not be tried again; `status` says why.
    Failed,
}

#[derive(Clone)]
pub struct State {
    pub computers: Vec<Computer>,
    /// What went wrong when Tailscale was asked for the computers.
    pub tailscale_problem: Option<String>,
    /// True once the list has been asked for at least once.
    pub listed: bool,
    /// The computer chosen in the list, by address, and the screens it offers.
    pub selected: Option<String>,
    pub option_displays: Vec<HostDisplay>,
    pub option_display: u32,
    pub preset: usize,

    pub phase: Phase,
    pub status: String,
    /// Which try this is after a lost session; 0 when it is the first.
    pub attempt: u32,
    pub session_host: String,
    pub display: u32,
    /// The screens of the computer in the session.
    pub displays: Vec<HostDisplay>,
    /// The picture's size and rate, as the host said.
    pub facts: String,
    /// Something the user should know about the picture: a test pattern and
    /// why, or that the host takes no input.
    pub warning: String,

    pub access: Access,
    /// The last thing an assistant did, or what setting one up said.
    pub note: String,

    session: Option<Session>,
    retries: u32,
    began: Instant,
    refresh_turn: u64,
}

impl State {
    /// The name of the computer in the session.
    pub fn session_name(&self) -> String {
        match self.computers.iter().find(|c| c.address == self.session_host) {
            Some(c) => c.name.clone(),
            None => self.session_host.clone(),
        }
    }

    /// The name of the screen in the session; empty when the host gave none.
    pub fn display_name(&self) -> String {
        self.displays.iter().find(|d| d.id == self.display).and_then(|d| d.name.clone()).unwrap_or_default()
    }

    pub fn option_display_name(&self) -> String {
        match self.option_displays.iter().find(|d| d.id == self.option_display) {
            Some(d) => d.label(),
            None => "Main screen".into(),
        }
    }
}

/// The newest decoded picture. `serial` goes up with every one, so the
/// renderer knows when to upload again.
#[derive(Default)]
struct Picture {
    frame: Option<Arc<Frame>>,
    serial: u64,
}

pub struct Model {
    me: Weak<Model>,
    state: Mutex<State>,
    picture: Mutex<Picture>,
    /// Goes up whenever the session on screen is replaced or dropped, so
    /// that what an older session still says is ignored.
    turn: AtomicU64,
    history: History,
    pub history_open: AtomicBool,
    history_opened_once: AtomicBool,
    /// Set by `UNAFK_VIEW_ONLY`: no input line is ever sent.
    pub view_only: bool,
    /// Computers named in `UNAFK_HOSTS`, as (name, address).
    extras: Vec<(String, String)>,
    ctx: OnceLock<egui::Context>,
    /// Whether typing belongs to the other computer right now.
    takes_keys: AtomicBool,
    /// The Android codes of the keys held down there.
    held: Mutex<HashSet<u32>>,
}

/// `name=address,name2=address2` → pairs. A part without `=` is both.
pub fn parse_hosts(s: &str) -> Vec<(String, String)> {
    s.split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .filter_map(|p| {
            let (name, address) = p.split_once('=').unwrap_or((p, p));
            let (name, address) = (name.trim(), address.trim());
            (!name.is_empty() && !address.is_empty()).then(|| (name.to_string(), address.to_string()))
        })
        .collect()
}

/// Whether a device is a computer that could run the host.
pub fn is_computer(c: &Computer) -> bool {
    matches!(c.os.to_lowercase().as_str(), "macos" | "linux" | "windows")
}

/// Worth offering to open: an online computer that runs the host or answers
/// SSH, or may.
pub fn openable(c: &Computer) -> bool {
    c.online && is_computer(c) && !(c.host == Some(false) && c.ssh == Some(false))
}

/// No host there, but SSH answers.
pub fn terminal_only(c: &Computer) -> bool {
    c.host == Some(false) && c.ssh == Some(true)
}

/// The line under a computer's name.
pub fn detail(c: &Computer) -> String {
    let mut parts = vec![if c.os.is_empty() { "DEVICE".to_string() } else { c.os.to_uppercase() }];
    if !c.online {
        parts.push("OFFLINE".into());
    } else if is_computer(c) {
        parts.push(
            match (c.host, c.ssh) {
                (Some(true), _) => "HOST INSTALLED",
                (Some(false), Some(true)) => "TERMINAL ONLY",
                (Some(false), Some(false)) => "NO HOST",
                _ => "CHECKING…",
            }
            .into(),
        );
    }
    parts.join(" · ")
}

/// Android meta state for the keys held.
fn meta_of(held: &HashSet<u32>) -> u32 {
    let has = |a: u32, b: u32| held.contains(&a) || held.contains(&b);
    (if has(59, 60) { keys::SHIFT } else { 0 })
        | (if has(57, 58) { keys::ALT } else { 0 })
        | (if has(113, 114) { keys::CTRL } else { 0 })
        | (if has(117, 118) { keys::META } else { 0 })
}

impl Model {
    pub fn new(view_only: bool, extras: Vec<(String, String)>, preset: usize) -> Arc<Model> {
        let model = Arc::new_cyclic(|me| Model {
            me: me.clone(),
            state: Mutex::new(State {
                computers: Vec::new(),
                tailscale_problem: None,
                listed: false,
                selected: None,
                option_displays: Vec::new(),
                option_display: 0,
                preset: preset.min(PRESETS.len() - 1),
                phase: Phase::List,
                status: String::new(),
                attempt: 0,
                session_host: String::new(),
                display: 0,
                displays: Vec::new(),
                facts: String::new(),
                warning: String::new(),
                access: Access::Off,
                note: String::new(),
                session: None,
                retries: 0,
                began: Instant::now(),
                refresh_turn: 0,
            }),
            picture: Mutex::default(),
            turn: AtomicU64::new(0),
            history: History::new(),
            history_open: AtomicBool::new(false),
            history_opened_once: AtomicBool::new(false),
            view_only,
            extras,
            ctx: OnceLock::new(),
            takes_keys: AtomicBool::new(false),
            held: Mutex::default(),
        });
        let weak = model.me.clone();
        model.history.on_change(move || {
            let Some(m) = weak.upgrade() else { return };
            // The pane opens by itself at the first call after the app
            // starts, and never again: not after Clear, not after closing it.
            if m.history.total() > 0 && !m.history_opened_once.swap(true, Ordering::Relaxed) {
                m.history_open.store(true, Ordering::Relaxed);
            }
            m.repaint();
        });
        model
    }

    /// The window gives its context once it exists; until then nothing draws.
    pub fn attach(&self, ctx: egui::Context) {
        let _ = self.ctx.set(ctx);
    }

    pub fn repaint(&self) {
        if let Some(ctx) = self.ctx.get() {
            ctx.request_repaint();
        }
    }

    /// A copy of the state, to draw from.
    pub fn state(&self) -> State {
        self.state.lock().unwrap().clone()
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    /// The newest picture and its serial number.
    pub fn picture(&self) -> Option<(Arc<Frame>, u64)> {
        let p = self.picture.lock().unwrap();
        p.frame.clone().map(|f| (f, p.serial))
    }

    fn clear_picture(&self) {
        self.picture.lock().unwrap().frame = None;
    }

    /// For tests of the drawing code: changes the state by hand.
    #[cfg(test)]
    pub fn change(&self, f: impl FnOnce(&mut State)) {
        f(&mut self.state.lock().unwrap());
    }

    /// For tests of the drawing code: a picture, as if a session had sent it.
    #[cfg(test)]
    pub fn show(&self, frame: Frame) {
        let mut p = self.picture.lock().unwrap();
        p.frame = Some(Arc::new(frame));
        p.serial += 1;
    }

    // The list

    /// Asks Tailscale for the computers again, then each of them for the host.
    pub fn refresh(&self) {
        let Some(me) = self.me.upgrade() else { return };
        let turn = {
            let mut st = self.state.lock().unwrap();
            st.refresh_turn += 1;
            st.refresh_turn
        };
        spawn("unafk-list", move || {
            let (mut list, problem) = match tailnet::computers() {
                Ok(list) => (list, None),
                Err(e) => (Vec::new(), Some(e)),
            };
            for (name, address) in &me.extras {
                if !list.iter().any(|c| c.address == *address) {
                    // What it runs is not known; "linux" makes it a computer.
                    list.push(Computer { name: name.clone(), address: address.clone(), os: "linux".into(), online: true, host: None, ssh: Some(false) });
                }
            }
            for c in &mut list {
                if !c.online || !is_computer(c) {
                    c.host = Some(false);
                    c.ssh = Some(false);
                }
            }
            {
                let mut st = me.state.lock().unwrap();
                if st.refresh_turn != turn {
                    return;
                }
                st.tailscale_problem = problem;
                st.listed = true;
                // Keep what earlier checks found until the new answers come in.
                for c in &mut list {
                    if let Some(old) = st.computers.iter().find(|o| o.address == c.address) {
                        if c.host.is_none() {
                            c.host = old.host;
                        }
                        if c.ssh.is_none() {
                            c.ssh = old.ssh;
                        }
                    }
                }
                st.computers = list.clone();
            }
            me.repaint();
            for c in list.into_iter().filter(|c| c.online && is_computer(c)) {
                let me = me.clone();
                spawn("unafk-probe", move || me.probe(c, turn));
            }
        });
    }

    fn probe(&self, mut c: Computer, turn: u64) {
        if self.extras.iter().any(|(_, a)| *a == c.address) {
            // Tailscale did not list this one, so it is asked here.
            c.host = Some(wire::displays(&c.address, wire::DISPLAYS, Duration::from_secs(3)).is_ok());
        } else {
            c.host = None;
            tailnet::probe(&mut c);
        }
        let pick = {
            let mut st = self.state.lock().unwrap();
            if st.refresh_turn != turn {
                return;
            }
            if let Some(old) = st.computers.iter_mut().find(|o| o.address == c.address) {
                *old = c.clone();
            }
            // Start on the first computer that answers, so Connect is one key away.
            st.selected.is_none() && c.host == Some(true) && c.address != "127.0.0.1"
        };
        if pick {
            self.select(&c.address);
        }
        self.repaint();
    }

    /// Chooses a computer in the list and asks it for its screens.
    pub fn select(&self, address: &str) {
        let Some(me) = self.me.upgrade() else { return };
        {
            let mut st = self.state.lock().unwrap();
            if st.selected.as_deref() == Some(address) {
                return;
            }
            st.selected = Some(address.to_string());
            st.option_displays.clear();
            st.option_display = 0;
        }
        self.repaint();
        let address = address.to_string();
        spawn("unafk-screens", move || {
            let Ok(list) = wire::displays(&address, wire::DISPLAYS, Duration::from_secs(3)) else { return };
            let mut st = me.state.lock().unwrap();
            if st.selected.as_deref() == Some(address.as_str()) {
                st.option_displays = list;
                drop(st);
                me.repaint();
            }
        });
    }

    pub fn set_option_display(&self, id: u32) {
        self.state.lock().unwrap().option_display = id;
    }

    pub fn set_preset(&self, i: usize) {
        self.state.lock().unwrap().preset = i.min(PRESETS.len() - 1);
    }

    // The session

    /// Opens a computer's screen in the window. Returns at once; the state
    /// says how it goes.
    pub fn connect(&self, host: &str, display: u32) {
        self.start(host.trim(), display, false);
    }

    fn start(&self, host: &str, display: u32, again: bool) {
        let Some(me) = self.me.upgrade() else { return };
        if host.is_empty() {
            return;
        }
        self.release_keys();
        let (turn, request, old) = {
            let mut st = self.state.lock().unwrap();
            let old = st.session.take();
            let turn = self.turn.fetch_add(1, Ordering::SeqCst) + 1;
            if !again {
                st.retries = 0;
            }
            st.session_host = host.to_string();
            st.display = display;
            st.displays.clear();
            st.facts.clear();
            st.warning.clear();
            st.attempt = if again { st.retries } else { 0 };
            st.phase = if again { Phase::Retrying } else { Phase::Connecting };
            st.status = if again { "Connection lost. Trying again…".into() } else { format!("Connecting to {}…", st.session_name()) };
            let p = PRESETS[st.preset];
            (turn, StreamRequest { height: p.height, fps: p.fps, kbps: p.kbps, display, cursor: true }, old)
        };
        if let Some(s) = old {
            s.stop();
        }
        self.clear_picture();
        self.repaint();
        let host = host.to_string();
        spawn("unafk-connect", move || {
            let events = me.clone();
            let result = Session::connect(&host, &request, move |e| events.on_event(turn, e));
            let mut st = me.state.lock().unwrap();
            if me.turn.load(Ordering::SeqCst) != turn {
                drop(st);
                if let Ok(s) = result {
                    s.stop();
                }
                return;
            }
            match result {
                // A session that ended before it got here has said so through
                // `on_event`, which has dealt with it.
                Ok(s) if s.ended() => {}
                Ok(s) => {
                    let h = s.header().clone();
                    st.display = h.display.unwrap_or(display);
                    st.facts = format!("{}×{} · {}", h.w.unwrap_or(0), h.h.unwrap_or(0), h.fps.unwrap_or(0));
                    let mut warn = Vec::new();
                    if h.screen == Some(false) {
                        warn.push(h.why.filter(|w| !w.is_empty()).unwrap_or_else(|| "no screen access on the computer".into()));
                    }
                    if h.control == Some(false) {
                        warn.push("no control".into());
                    }
                    st.warning = warn.join(" · ");
                    st.session = Some(s);
                    st.phase = Phase::Live;
                    st.status.clear();
                    st.attempt = 0;
                    st.began = Instant::now();
                    drop(st);
                    me.load_displays(&host, turn);
                }
                // A refusal or a wrong address will not get better by trying again.
                Err(e) => {
                    st.phase = Phase::Failed;
                    st.status = e;
                    st.attempt = 0;
                }
            }
            me.repaint();
        });
    }

    fn load_displays(&self, host: &str, turn: u64) {
        let Some(me) = self.me.upgrade() else { return };
        let host = host.to_string();
        spawn("unafk-screens", move || {
            let Ok(list) = wire::displays(&host, wire::DISPLAYS, Duration::from_secs(5)) else { return };
            let mut st = me.state.lock().unwrap();
            if me.turn.load(Ordering::SeqCst) == turn {
                st.displays = list;
                drop(st);
                me.repaint();
            }
        });
    }

    /// Called on the session's thread.
    fn on_event(&self, turn: u64, event: Event) {
        match event {
            Event::Frame(frame, _) => {
                let mut p = self.picture.lock().unwrap();
                // A frame decoded just before disconnecting must not come
                // back after the picture was cleared.
                if self.turn.load(Ordering::SeqCst) != turn {
                    return;
                }
                p.frame = Some(frame);
                p.serial += 1;
                drop(p);
                self.repaint();
            }
            Event::DecodeError(_) => {}
            Event::End(why) => self.ended(turn, why),
        }
    }

    fn ended(&self, turn: u64, why: String) {
        let Some(me) = self.me.upgrade() else { return };
        let mut st = self.state.lock().unwrap();
        if self.turn.load(Ordering::SeqCst) != turn {
            return;
        }
        // Another viewer opening the same screen ends this session. If both
        // kept coming back they would take it from each other for ever, so
        // only a session that lasted counts as a fresh start.
        if st.session.take().is_some() && st.began.elapsed() > Duration::from_secs(15) {
            st.retries = 0;
        }
        st.displays.clear();
        st.attempt = 0;
        // From here on this session is over, also for whoever would still
        // store it as the one on screen.
        let token = self.turn.fetch_add(1, Ordering::SeqCst) + 1;
        st.phase = Phase::Failed;
        st.status = if why == "stopped" { "Disconnected.".into() } else { why.clone() };
        if why != "stopped" && st.retries < RETRIES {
            st.retries += 1;
            st.attempt = st.retries;
            st.phase = Phase::Retrying;
            st.status = format!("{why}\nTrying again…");
            let (host, display, wait) = (st.session_host.clone(), st.display, st.retries);
            spawn("unafk-retry", move || {
                std::thread::sleep(Duration::from_secs(wait as u64));
                if me.turn.load(Ordering::SeqCst) == token {
                    me.start(&host, display, true);
                }
            });
        }
        drop(st);
        self.held.lock().unwrap().clear();
        self.clear_picture();
        self.repaint();
    }

    /// Ends the session and goes back to the list.
    pub fn disconnect(&self) {
        self.release_keys();
        let old = {
            let mut st = self.state.lock().unwrap();
            self.turn.fetch_add(1, Ordering::SeqCst);
            st.phase = Phase::List;
            st.attempt = 0;
            st.status.clear();
            st.displays.clear();
            st.session.take()
        };
        self.clear_picture();
        if let Some(s) = old {
            s.stop();
            self.refresh();
        }
        self.repaint();
    }

    // Input

    /// Runs `f` with the session, unless input is switched off or there is
    /// no picture. Every input line the window sends goes through here.
    fn input(&self, f: impl FnOnce(&Session)) {
        if self.view_only {
            return;
        }
        let session = {
            let st = self.state.lock().unwrap();
            if st.phase != Phase::Live {
                return;
            }
            st.session.clone()
        };
        if let Some(s) = session {
            f(&s);
        }
    }

    /// Positions are 0–1 across the picture; beyond that during a drag.
    pub fn pointer_move(&self, x: f64, y: f64) {
        self.input(|s| s.move_to(x, y));
    }

    /// Button 0 is left, 1 right, 2 middle.
    pub fn pointer_button(&self, button: u8, down: bool, x: f64, y: f64) {
        self.input(|s| s.button(button, down, x, y));
    }

    pub fn scroll(&self, dx: f64, dy: f64) {
        self.input(|s| s.scroll(dx, dy));
    }

    /// The window says whether typing belongs to the other computer.
    pub fn set_takes_keys(&self, takes: bool) {
        if self.takes_keys.swap(takes, Ordering::SeqCst) && !takes {
            self.release_keys();
        }
    }

    /// A key went down or up; `code` is its Android code, none for a key the
    /// hosts have no code for. Returns true when the key belongs to the other
    /// computer and the window should not act on it.
    pub fn key(&self, code: Option<u32>, down: bool) -> bool {
        let takes = self.takes_keys.load(Ordering::SeqCst);
        let mut held = self.held.lock().unwrap();
        let Some(code) = code else { return takes && down };
        if down {
            if !takes {
                return false;
            }
            held.insert(code);
        } else if !held.remove(&code) {
            // Pressed while typing belonged to this window, so the window
            // gets to see it lifted too.
            return false;
        }
        let meta = meta_of(&held);
        self.input(|s| s.key(code, down, meta));
        true
    }

    /// Lifts every key still held, so the computer is not left with a stuck
    /// modifier when this window loses the keyboard.
    pub fn release_keys(&self) {
        let mut held = self.held.lock().unwrap();
        let codes: Vec<u32> = held.drain().collect();
        self.input(|s| {
            for code in codes {
                s.key(code, false, 0);
            }
        });
    }

    // Assistants

    pub fn access(&self) -> Access {
        self.state.lock().unwrap().access
    }

    pub fn set_access(&self, access: Access) {
        let mut st = self.state.lock().unwrap();
        st.note.clear();
        // Viewing only means nobody sends input, an assistant included.
        if self.view_only && access == Access::Control {
            st.access = Access::See;
            st.note = "View only: assistants can see, not control.".into();
        } else {
            st.access = access;
        }
    }

    pub fn set_note(&self, text: &str) {
        self.state.lock().unwrap().note = text.to_string();
        self.repaint();
    }
}

impl assistant::App for Model {
    fn access(&self) -> Access {
        Model::access(self)
    }

    fn computers(&self) -> Vec<Computer> {
        self.state.lock().unwrap().computers.clone()
    }

    fn session(&self) -> Option<Session> {
        let session = {
            let st = self.state.lock().unwrap();
            if st.phase != Phase::Live {
                return None;
            }
            st.session.clone()
        };
        session.filter(|_| self.picture().is_some())
    }

    fn on_screen(&self) -> Option<OnScreen> {
        let st = self.state.lock().unwrap();
        if st.phase != Phase::Live {
            return None;
        }
        let os = st.computers.iter().find(|c| c.address == st.session_host).map(|c| c.os.clone()).unwrap_or_default();
        Some(OnScreen { computer: st.session_name(), os, screen: st.display_name() })
    }

    fn connect(&self, address: &str, display: u32) -> Result<(), String> {
        Model::connect(self, address, display);
        let name = self.state.lock().unwrap().session_name();
        // Up to 15 seconds: the host has to start its capture first.
        for _ in 0..60 {
            std::thread::sleep(Duration::from_millis(250));
            let (phase, status) = {
                let st = self.state.lock().unwrap();
                (st.phase, st.status.clone())
            };
            match phase {
                Phase::Live if self.picture().is_some() => return Ok(()),
                Phase::List => break,
                Phase::Failed => return Err(format!("Could not connect: {status}")),
                _ => {}
            }
        }
        Err(format!("No picture from {name} yet."))
    }

    fn disconnect(&self) {
        Model::disconnect(self);
    }

    fn note(&self, text: &str) {
        self.set_note(text);
    }

    fn history(&self) -> &History {
        &self.history
    }
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) {
    // A thread that cannot start leaves the state as it was; nothing else
    // can be done about it here.
    let _ = std::thread::Builder::new().name(name.into()).spawn(f);
}

#[cfg(test)]
mod tests {
    use super::*;
    use unafk_core::assistant::App;

    fn computer(os: &str, online: bool, host: Option<bool>, ssh: Option<bool>) -> Computer {
        Computer { name: "studio".into(), address: "192.0.2.1".into(), os: os.into(), online, host, ssh }
    }

    #[test]
    fn hosts_from_the_environment() {
        assert_eq!(parse_hosts("this=127.0.0.1"), vec![("this".to_string(), "127.0.0.1".to_string())]);
        assert_eq!(parse_hosts(" studio = 192.0.2.1 , attic"), vec![("studio".into(), "192.0.2.1".into()), ("attic".into(), "attic".into())]);
        assert!(parse_hosts("").is_empty());
        assert!(parse_hosts(",=x,y=").is_empty());
    }

    #[test]
    fn what_a_row_says() {
        assert_eq!(detail(&computer("macOS", true, Some(true), None)), "MACOS · HOST INSTALLED");
        assert_eq!(detail(&computer("linux", true, Some(false), Some(true))), "LINUX · TERMINAL ONLY");
        assert_eq!(detail(&computer("linux", true, Some(false), Some(false))), "LINUX · NO HOST");
        assert_eq!(detail(&computer("windows", true, None, None)), "WINDOWS · CHECKING…");
        assert_eq!(detail(&computer("linux", false, None, None)), "LINUX · OFFLINE");
        assert_eq!(detail(&computer("iOS", true, None, None)), "IOS");
        assert_eq!(detail(&computer("", true, None, None)), "DEVICE");
    }

    #[test]
    fn which_rows_can_be_opened() {
        assert!(openable(&computer("linux", true, None, None)));
        assert!(openable(&computer("linux", true, Some(false), Some(true))));
        assert!(!openable(&computer("linux", true, Some(false), Some(false))));
        assert!(!openable(&computer("linux", false, Some(true), None)));
        assert!(!openable(&computer("android", true, None, None)));
        assert!(terminal_only(&computer("linux", true, Some(false), Some(true))));
    }

    #[test]
    fn keys_go_only_while_typing_belongs_there() {
        let m = Model::new(true, Vec::new(), DEFAULT_PRESET);
        assert!(!m.key(Some(29), true), "a key is the window's own until the picture takes typing");
        m.set_takes_keys(true);
        assert!(m.key(Some(113), true));
        assert!(m.key(Some(29), true));
        assert_eq!(meta_of(&m.held.lock().unwrap()), keys::CTRL);
        assert!(m.key(None, true), "a key without a code is still not the window's");
        m.set_takes_keys(false);
        assert!(m.held.lock().unwrap().is_empty(), "held keys are lifted when typing goes elsewhere");
        assert!(!m.key(Some(29), false));
        m.set_takes_keys(true);
        assert!(!m.key(Some(66), false), "a key pressed in the window is lifted in the window");
        assert!(m.key(Some(66), true) && m.key(Some(66), false));
    }

    #[test]
    fn meta_state() {
        let held: HashSet<u32> = [60, 58, 114, 118].into();
        assert_eq!(meta_of(&held), keys::SHIFT | keys::ALT | keys::CTRL | keys::META);
        assert_eq!(meta_of(&HashSet::new()), 0);
    }

    #[test]
    fn viewing_only_caps_assistants_at_seeing() {
        let m = Model::new(true, Vec::new(), DEFAULT_PRESET);
        assert_eq!(m.access(), Access::Off);
        m.set_access(Access::Control);
        assert_eq!(m.access(), Access::See);
        let m = Model::new(false, Vec::new(), 99);
        m.set_access(Access::Control);
        assert_eq!(m.access(), Access::Control);
        assert_eq!(m.state().preset, PRESETS.len() - 1);
    }

    #[test]
    fn the_history_pane_opens_once() {
        let m = Model::new(true, Vec::new(), DEFAULT_PRESET);
        let record = || assistant::Record {
            n: 0,
            t: assistant::history::now_utc(),
            tool: "status".into(),
            args: serde_json::json!({}),
            goal: "See what is open".into(),
            ok: true,
            text: String::new(),
            ms: 1,
            computer: String::new(),
            client: String::new(),
        };
        assert!(!m.history_open.load(Ordering::Relaxed));
        m.history().add(record());
        assert!(m.history_open.load(Ordering::Relaxed));
        m.history_open.store(false, Ordering::Relaxed);
        m.history().clear();
        m.history().add(record());
        assert!(!m.history_open.load(Ordering::Relaxed), "not again after Clear");
    }

    #[test]
    fn nothing_on_screen_at_start() {
        let m = Model::new(true, Vec::new(), DEFAULT_PRESET);
        assert!(m.session().is_none());
        assert!(m.on_screen().is_none());
        assert!(App::computers(&*m).is_empty());
    }
}
