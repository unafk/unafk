//! Turns viewers' pointer and key messages into Windows input. The pointer is
//! placed with SetCursorPos (physical pixels, since the process is per-monitor
//! DPI aware); buttons, wheel and keys go through SendInput. Keys are sent as
//! scan codes, so Windows' own keyboard layout decides the character.
//!
//! Each viewer window shows one display, but there is one pointer, so the
//! button and key state is shared by all of them. That is what lets a drag
//! cross from one window to another: the press arrives from the window where
//! it started, and the movement may then come from that window (positions
//! beyond its edge) or from the window the pointer is now over.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, KEYEVENTF_UNICODE, MOUSE_EVENT_FLAGS, MOUSEEVENTF_HWHEEL,
    MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE,
    MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL, MOUSEINPUT, SendInput, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::SetCursorPos;

use super::displays::displays;
use super::keymap::{is_modifier, scan_code};

// Android meta state bits.
const META_SHIFT: i32 = 0x1;
const META_ALT: i32 = 0x2;
const META_CTRL: i32 = 0x1000;
const META_META: i32 = 0x10000;

/// The modifiers a key event's meta state names, with the scan code of the
/// left key that stands for each.
const MOD_KEYS: [(i32, u16); 4] = [(META_SHIFT, 0x2A), (META_ALT, 0x38), (META_CTRL, 0x1D), (META_META, 0xE05B)];

const BUTTON_DOWN: [MOUSE_EVENT_FLAGS; 3] = [MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_MIDDLEDOWN];
const BUTTON_UP: [MOUSE_EVENT_FLAGS; 3] = [MOUSEEVENTF_LEFTUP, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_MIDDLEUP];

/// Wheel units per pixel of the viewer's scroll: 120 is one notch, so about
/// 40 pixels to a notch, like the Linux host.
const WHEEL_PER_PIXEL: f64 = 3.0;

struct Pointer {
    held: [bool; 3],
    held_by: u32, // display whose window pressed the button
    inside: u32,  // display whose window last reported a position within itself
    inside_at: Option<Instant>,
    x: f64,
    y: f64,
    wheel: [f64; 2],         // remainders: vertical, horizontal
    keys: BTreeMap<u16, u32>, // scan codes held down, and the window that pressed each
    synth: [bool; 4],        // modifiers pressed only because of a meta state
}

static POINTER: Mutex<Pointer> = Mutex::new(Pointer {
    held: [false; 3],
    held_by: 0,
    inside: 0,
    inside_at: None,
    x: 0.0,
    y: 0.0,
    wheel: [0.0; 2],
    keys: BTreeMap::new(),
    synth: [false; 4],
});

fn mouse(flags: MOUSE_EVENT_FLAGS, data: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: 0 },
        },
    }
}

fn key_input(scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0), wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 },
        },
    }
}

fn scan_key(sc: u16, down: bool) -> INPUT {
    let mut flags = KEYEVENTF_SCANCODE;
    if sc > 0xFF {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if !down {
        flags |= KEYEVENTF_KEYUP;
    }
    key_input(sc & 0xFF, flags)
}

fn send(inputs: &[INPUT]) {
    if !inputs.is_empty() {
        unsafe { SendInput(inputs, size_of::<INPUT>() as i32) };
    }
}

/// A mouse move of zero, which wakes a display that was switched off.
pub fn nudge() {
    send(&[mouse(MOUSEEVENTF_MOVE, 0)]);
}

/// One viewer window's input: its positions refer to `display`.
pub struct Injector {
    display: u32,
}

impl Injector {
    pub fn new(display: u32) -> Injector {
        Injector { display }
    }

    /// Turns a window's position into a point on the desktop and reports
    /// whether to use it.
    fn place(&self, p: &mut Pointer, nx: f64, ny: f64) -> bool {
        // Looked up every time: the arrangement changes when the main display
        // is switched.
        let all = displays();
        let Some(d) = all.iter().find(|d| d.id == self.display) else { return false };
        let within = (0.0..=1.0).contains(&nx) && (0.0..=1.0).contains(&ny);
        let any_held = p.held.iter().any(|&h| h);
        let (mut nx, mut ny) = (nx, ny);
        if within {
            p.inside = self.display;
            p.inside_at = Some(Instant::now());
        } else if !any_held {
            nx = nx.clamp(0.0, 1.0);
            ny = ny.clamp(0.0, 1.0);
        } else if p.inside != self.display && p.inside_at.is_some_and(|t| t.elapsed() < Duration::from_millis(300)) {
            // Mid-drag, and another window is reporting the pointer inside
            // itself: that one knows better where it is.
            return false;
        }
        // Stay just inside the far edges so the pointer cannot land on a neighbour.
        let (mut x, mut y) = (d.x + nx * (d.pw - 1.0), d.y + ny * (d.ph - 1.0));
        if !within {
            // Dragging past this window's edge continues onto whatever is
            // there, but not off the desktop.
            let (mut min_x, mut min_y, mut max_x, mut max_y) = (d.x, d.y, d.x + d.pw - 1.0, d.y + d.ph - 1.0);
            for c in &all {
                min_x = min_x.min(c.x);
                min_y = min_y.min(c.y);
                max_x = max_x.max(c.x + c.pw - 1.0);
                max_y = max_y.max(c.y + c.ph - 1.0);
            }
            x = x.clamp(min_x, max_x);
            y = y.clamp(min_y, max_y);
        }
        p.x = x;
        p.y = y;
        true
    }

    fn warp(p: &Pointer) {
        unsafe {
            let _ = SetCursorPos(p.x.round() as i32, p.y.round() as i32);
        }
    }

    pub fn move_to(&mut self, nx: f64, ny: f64) {
        let mut p = POINTER.lock().unwrap();
        if self.place(&mut p, nx, ny) {
            Self::warp(&p);
        }
    }

    /// b: 0 left, 1 right, 2 middle. Windows works out double clicks itself.
    pub fn button(&mut self, b: i32, down: bool, nx: f64, ny: f64) {
        let Ok(b) = usize::try_from(b) else { return };
        if b > 2 {
            return;
        }
        let mut p = POINTER.lock().unwrap();
        // A release keeps the pointer where the drag left it if this window's
        // position is not to be trusted (see place).
        if self.place(&mut p, nx, ny) {
            Self::warp(&p);
        }
        if down {
            p.held_by = self.display;
        }
        p.held[b] = down;
        send(&[mouse(if down { BUTTON_DOWN[b] } else { BUTTON_UP[b] }, 0)]);
    }

    /// Takes the same pixel deltas the other hosts do: positive dy scrolls up,
    /// positive dx scrolls left.
    pub fn scroll(&mut self, dx: f64, dy: f64) {
        let mut p = POINTER.lock().unwrap();
        let mut out = Vec::new();
        for (i, v) in [dy, -dx].into_iter().enumerate() {
            p.wheel[i] += v * WHEEL_PER_PIXEL;
            let whole = p.wheel[i].trunc();
            if whole == 0.0 {
                continue;
            }
            p.wheel[i] -= whole;
            out.push(mouse(if i == 0 { MOUSEEVENTF_WHEEL } else { MOUSEEVENTF_HWHEEL }, whole as i32));
        }
        send(&out);
    }

    pub fn key(&mut self, android: i32, down: bool, meta: i32) {
        let Some(sc) = scan_code(android) else { return };
        let mut p = POINTER.lock().unwrap();
        let mut out = Vec::new();
        // Bring the modifiers in line with the meta state first, unless this
        // key is itself a modifier (then its own down and up say it all).
        if !is_modifier(sc) {
            for (i, &(bit, msc)) in MOD_KEYS.iter().enumerate() {
                let want = meta & bit != 0;
                if want && !p.synth[i] && !p.keys.contains_key(&msc) {
                    out.push(scan_key(msc, true));
                    p.synth[i] = true;
                } else if !want && p.synth[i] {
                    out.push(scan_key(msc, false));
                    p.synth[i] = false;
                }
            }
        }
        if down {
            p.keys.insert(sc, self.display);
        } else {
            p.keys.remove(&sc);
        }
        out.push(scan_key(sc, down));
        send(&out);
    }

    /// Types characters that have no key of their own, such as those from an
    /// on-screen keyboard.
    pub fn text(&mut self, s: &str) {
        let _p = POINTER.lock().unwrap();
        for ch in s.chars() {
            if ch == '\n' {
                send(&[scan_key(0x1C, true), scan_key(0x1C, false)]);
                continue;
            }
            let mut buf = [0u16; 2];
            let units = ch.encode_utf16(&mut buf);
            let mut out: Vec<INPUT> = units.iter().map(|&u| key_input(u, KEYEVENTF_UNICODE)).collect();
            out.extend(units.iter().map(|&u| key_input(u, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP)));
            send(&out);
        }
    }

    /// Lifts anything this window still holds when it disconnects, so the
    /// computer is not left with a stuck button or key.
    pub fn release_all(&mut self) {
        let mut p = POINTER.lock().unwrap();
        let mut out = Vec::new();
        if p.held_by == self.display {
            for b in 0..3 {
                if p.held[b] {
                    out.push(mouse(BUTTON_UP[b], 0));
                    p.held[b] = false;
                }
            }
        }
        let mine: Vec<u16> = p.keys.iter().filter(|(_, d)| **d == self.display).map(|(k, _)| *k).collect();
        for k in mine {
            out.push(scan_key(k, false));
            p.keys.remove(&k);
        }
        for i in 0..4 {
            if p.synth[i] {
                out.push(scan_key(MOD_KEYS[i].1, false));
                p.synth[i] = false;
            }
        }
        send(&out);
    }
}
