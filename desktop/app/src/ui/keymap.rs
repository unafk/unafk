//! Hosts expect Android key codes (see host/keymap_darwin.go). This is the
//! Mac client's table (apple/Sources/unafk-mac/Keymap.swift) for winit's
//! codes. Both describe key positions, so the computer's own layout decides
//! which character a key produces.

use winit::keyboard::KeyCode;

/// The Android key code for a key position. None for a key the Mac client's
/// table has no entry for (Insert, Print Screen, the number pad, the extra
/// key beside left Shift on ISO keyboards, media keys): those are not sent.
pub fn android(key: KeyCode) -> Option<u32> {
    use KeyCode::*;
    Some(match key {
        KeyA => 29,
        KeyB => 30,
        KeyC => 31,
        KeyD => 32,
        KeyE => 33,
        KeyF => 34,
        KeyG => 35,
        KeyH => 36,
        KeyI => 37,
        KeyJ => 38,
        KeyK => 39,
        KeyL => 40,
        KeyM => 41,
        KeyN => 42,
        KeyO => 43,
        KeyP => 44,
        KeyQ => 45,
        KeyR => 46,
        KeyS => 47,
        KeyT => 48,
        KeyU => 49,
        KeyV => 50,
        KeyW => 51,
        KeyX => 52,
        KeyY => 53,
        KeyZ => 54,
        Digit0 => 7,
        Digit1 => 8,
        Digit2 => 9,
        Digit3 => 10,
        Digit4 => 11,
        Digit5 => 12,
        Digit6 => 13,
        Digit7 => 14,
        Digit8 => 15,
        Digit9 => 16,
        Comma => 55,
        Period => 56,
        Backquote => 68,
        Minus => 69,
        Equal => 70,
        BracketLeft => 71,
        BracketRight => 72,
        Backslash => 73,
        Semicolon => 74,
        Quote => 75,
        Slash => 76,
        Enter => 66,
        Backspace => 67,
        Delete => 112,
        Tab => 61,
        Space => 62,
        Escape => 111,
        ArrowUp => 19,
        ArrowDown => 20,
        ArrowLeft => 21,
        ArrowRight => 22,
        Home => 122,
        End => 123,
        PageUp => 92,
        PageDown => 93,
        ShiftLeft => 59,
        ShiftRight => 60,
        AltLeft => 57,
        AltRight => 58,
        ControlLeft => 113,
        ControlRight => 114,
        SuperLeft => 117,
        SuperRight => 118,
        CapsLock => 115,
        F1 => 131,
        F2 => 132,
        F3 => 133,
        F4 => 134,
        F5 => 135,
        F6 => 136,
        F7 => 137,
        F8 => 138,
        F9 => 139,
        F10 => 140,
        F11 => 141,
        F12 => 142,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use unafk_core::keys;

    #[test]
    fn agrees_with_the_key_names() {
        // The names scripts and assistants use must mean the same keys.
        for (key, name) in [
            (KeyCode::KeyA, "a"),
            (KeyCode::KeyZ, "z"),
            (KeyCode::Digit0, "0"),
            (KeyCode::Digit9, "9"),
            (KeyCode::Enter, "enter"),
            (KeyCode::Escape, "esc"),
            (KeyCode::Tab, "tab"),
            (KeyCode::Space, "space"),
            (KeyCode::Backspace, "backspace"),
            (KeyCode::Delete, "delete"),
            (KeyCode::ArrowUp, "up"),
            (KeyCode::ArrowDown, "down"),
            (KeyCode::ArrowLeft, "left"),
            (KeyCode::ArrowRight, "right"),
            (KeyCode::Home, "home"),
            (KeyCode::End, "end"),
            (KeyCode::PageUp, "pageup"),
            (KeyCode::PageDown, "pagedown"),
            (KeyCode::Minus, "minus"),
            (KeyCode::Equal, "equals"),
            (KeyCode::Comma, "comma"),
            (KeyCode::Period, "period"),
            (KeyCode::Slash, "slash"),
            (KeyCode::Backslash, "backslash"),
            (KeyCode::Semicolon, "semicolon"),
            (KeyCode::Quote, "quote"),
            (KeyCode::Backquote, "grave"),
            (KeyCode::BracketLeft, "["),
            (KeyCode::BracketRight, "]"),
            (KeyCode::F1, "f1"),
            (KeyCode::F12, "f12"),
        ] {
            assert_eq!(android(key), keys::code(name), "{name}");
        }
    }

    #[test]
    fn modifiers_and_unknown_keys() {
        assert_eq!(android(KeyCode::ShiftLeft), Some(59));
        assert_eq!(android(KeyCode::ControlRight), Some(114));
        assert_eq!(android(KeyCode::SuperLeft), Some(117));
        assert_eq!(android(KeyCode::AltRight), Some(58));
        assert_eq!(android(KeyCode::Insert), None);
        assert_eq!(android(KeyCode::Numpad5), None);
    }

    #[test]
    fn no_code_twice() {
        let all = [
            KeyCode::KeyA, KeyCode::KeyB, KeyCode::KeyC, KeyCode::KeyD, KeyCode::KeyE, KeyCode::KeyF, KeyCode::KeyG,
            KeyCode::KeyH, KeyCode::KeyI, KeyCode::KeyJ, KeyCode::KeyK, KeyCode::KeyL, KeyCode::KeyM, KeyCode::KeyN,
            KeyCode::KeyO, KeyCode::KeyP, KeyCode::KeyQ, KeyCode::KeyR, KeyCode::KeyS, KeyCode::KeyT, KeyCode::KeyU,
            KeyCode::KeyV, KeyCode::KeyW, KeyCode::KeyX, KeyCode::KeyY, KeyCode::KeyZ, KeyCode::Digit0, KeyCode::Digit1,
            KeyCode::Digit2, KeyCode::Digit3, KeyCode::Digit4, KeyCode::Digit5, KeyCode::Digit6, KeyCode::Digit7,
            KeyCode::Digit8, KeyCode::Digit9, KeyCode::Comma, KeyCode::Period, KeyCode::Backquote, KeyCode::Minus,
            KeyCode::Equal, KeyCode::BracketLeft, KeyCode::BracketRight, KeyCode::Backslash, KeyCode::Semicolon,
            KeyCode::Quote, KeyCode::Slash, KeyCode::Enter, KeyCode::Backspace, KeyCode::Delete, KeyCode::Tab,
            KeyCode::Space, KeyCode::Escape, KeyCode::ArrowUp, KeyCode::ArrowDown, KeyCode::ArrowLeft,
            KeyCode::ArrowRight, KeyCode::Home, KeyCode::End, KeyCode::PageUp, KeyCode::PageDown, KeyCode::ShiftLeft,
            KeyCode::ShiftRight, KeyCode::AltLeft, KeyCode::AltRight, KeyCode::ControlLeft, KeyCode::ControlRight,
            KeyCode::SuperLeft, KeyCode::SuperRight, KeyCode::CapsLock, KeyCode::F1, KeyCode::F2, KeyCode::F3,
            KeyCode::F4, KeyCode::F5, KeyCode::F6, KeyCode::F7, KeyCode::F8, KeyCode::F9, KeyCode::F10, KeyCode::F11,
            KeyCode::F12,
        ];
        let codes: std::collections::HashSet<u32> = all.iter().filter_map(|&k| android(k)).collect();
        // The Mac client's table has this many entries.
        assert_eq!(codes.len(), all.len());
        assert_eq!(all.len(), 82);
    }
}
