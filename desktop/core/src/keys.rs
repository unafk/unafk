//! Key names for scripts and assistants, as the Android key codes hosts expect.

pub const SHIFT: u32 = 0x1;
pub const ALT: u32 = 0x2;
pub const CTRL: u32 = 0x1000;
pub const META: u32 = 0x10000;

/// A modifier name → (Android key code, Android meta bit).
fn modifier(name: &str) -> Option<(u32, u32)> {
    Some(match name {
        "shift" => (59, SHIFT),
        "alt" | "option" | "opt" => (57, ALT),
        "ctrl" | "control" => (113, CTRL),
        "cmd" | "command" | "meta" | "super" | "win" => (117, META),
        _ => return None,
    })
}

/// The Android key code for a key name: a letter, a digit, f1–f12, or a name
/// such as "enter".
pub fn code(name: &str) -> Option<u32> {
    let n = name.to_lowercase();
    let named = match n.as_str() {
        "enter" | "return" => 66,
        "esc" | "escape" => 111,
        "tab" => 61,
        "space" => 62,
        "backspace" => 67,
        "delete" | "del" => 112,
        "up" => 19,
        "down" => 20,
        "left" => 21,
        "right" => 22,
        "home" => 122,
        "end" => 123,
        "pageup" => 92,
        "pagedown" => 93,
        "minus" | "-" => 69,
        "equals" | "=" => 70,
        "comma" | "," => 55,
        "period" | "." => 56,
        "slash" | "/" => 76,
        "backslash" | "\\" => 73,
        "semicolon" | ";" => 74,
        "quote" | "'" => 75,
        "grave" | "`" => 68,
        "[" => 71,
        "]" => 72,
        _ => 0,
    };
    if named != 0 {
        return Some(named);
    }
    let mut chars = n.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        if c.is_ascii_lowercase() {
            return Some(29 + (c as u32 - 'a' as u32));
        }
        if c.is_ascii_digit() {
            return Some(7 + (c as u32 - '0' as u32));
        }
    }
    match n.strip_prefix('f').and_then(|k| k.parse::<u32>().ok()) {
        Some(k) if (1..=12).contains(&k) => Some(130 + k),
        _ => None,
    }
}

/// One step of pressing a key combination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Press {
    pub code: u32,
    pub down: bool,
    pub meta: u32,
}

/// Turns "cmd+shift+p" into the presses and releases that make it, in order.
/// None if a name is not known. A lone modifier ("cmd") is a tap of that key.
pub fn combo(s: &str) -> Option<Vec<Press>> {
    let parts: Vec<String> = s.split('+').map(|p| p.trim().to_lowercase()).collect();
    if parts.iter().any(String::is_empty) && s != "+" {
        return None;
    }
    let mut mods = Vec::new();
    let mut key = None;
    for (i, p) in parts.iter().enumerate() {
        if let Some(m) = modifier(p) {
            mods.push(m);
        } else if i == parts.len() - 1 {
            key = Some(code(p)?);
        } else {
            return None;
        }
    }
    let mut out = Vec::new();
    let mut state = 0;
    for &(c, bit) in &mods {
        state |= bit;
        out.push(Press { code: c, down: true, meta: state });
    }
    if let Some(k) = key {
        out.push(Press { code: k, down: true, meta: state });
        out.push(Press { code: k, down: false, meta: state });
    }
    for &(c, bit) in mods.iter().rev() {
        state &= !bit;
        out.push(Press { code: c, down: false, meta: state });
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combos() {
        assert_eq!(combo("enter"), Some(vec![Press { code: 66, down: true, meta: 0 }, Press { code: 66, down: false, meta: 0 }]));
        let c = combo("ctrl+alt+t").unwrap();
        assert_eq!(c.len(), 6);
        assert_eq!(c[2], Press { code: 48, down: true, meta: CTRL | ALT });
        assert_eq!(c[5], Press { code: 113, down: false, meta: 0 });
        assert_eq!(combo("cmd").unwrap().len(), 2);
        assert_eq!(combo("f5").unwrap()[0].code, 135);
        assert!(combo("ctrl+nothing").is_none());
        assert!(combo("a+ctrl+b").is_none());
        assert!(combo("ctrl++").is_none());
    }
}
