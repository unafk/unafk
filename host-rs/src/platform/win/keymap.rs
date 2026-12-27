//! Android KeyEvent key codes to PC (set 1) scan codes. Both describe
//! physical key positions, so the computer's own keyboard layout decides which
//! character a key produces. Codes above 0xFF are extended keys (the E0
//! prefix).

pub fn scan_code(android: i32) -> Option<u16> {
    Some(match android {
        // letters: Android A=29 … Z=54
        29 => 0x1E, 30 => 0x30, 31 => 0x2E, 32 => 0x20, 33 => 0x12, 34 => 0x21, 35 => 0x22,
        36 => 0x23, 37 => 0x17, 38 => 0x24, 39 => 0x25, 40 => 0x26, 41 => 0x32, 42 => 0x31,
        43 => 0x18, 44 => 0x19, 45 => 0x10, 46 => 0x13, 47 => 0x1F, 48 => 0x14, 49 => 0x16,
        50 => 0x2F, 51 => 0x11, 52 => 0x2D, 53 => 0x15, 54 => 0x2C,
        // digits: Android 0=7 … 9=16
        7 => 0x0B, 8 => 0x02, 9 => 0x03, 10 => 0x04, 11 => 0x05, 12 => 0x06, 13 => 0x07,
        14 => 0x08, 15 => 0x09, 16 => 0x0A,
        // punctuation: , . ` - = [ ] \ ; ' /
        55 => 0x33, 56 => 0x34, 68 => 0x29, 69 => 0x0C, 70 => 0x0D, 71 => 0x1A, 72 => 0x1B,
        73 => 0x2B, 74 => 0x27, 75 => 0x28, 76 => 0x35,
        // enter, backspace, delete, tab, space, escape, insert
        66 => 0x1C, 67 => 0x0E, 112 => 0xE053, 61 => 0x0F, 62 => 0x39, 111 => 0x01, 124 => 0xE052,
        // arrows: up, down, left, right
        19 => 0xE048, 20 => 0xE050, 21 => 0xE04B, 22 => 0xE04D,
        // home, end, page up, page down
        122 => 0xE047, 123 => 0xE04F, 92 => 0xE049, 93 => 0xE051,
        // shift, alt, ctrl, meta (Windows key), each left and right; caps lock, menu
        59 => 0x2A, 60 => 0x36, 57 => 0x38, 58 => 0xE038, 113 => 0x1D, 114 => 0xE01D,
        117 => 0xE05B, 118 => 0xE05C, 115 => 0x3A, 82 => 0xE05D,
        // print screen, scroll lock, num lock
        120 => 0xE037, 116 => 0x46, 143 => 0x45,
        // F1–F12
        131 => 0x3B, 132 => 0x3C, 133 => 0x3D, 134 => 0x3E, 135 => 0x3F, 136 => 0x40,
        137 => 0x41, 138 => 0x42, 139 => 0x43, 140 => 0x44, 141 => 0x57, 142 => 0x58,
        // numeric keypad 0–9, / * - + . enter
        144 => 0x52, 145 => 0x4F, 146 => 0x50, 147 => 0x51, 148 => 0x4B, 149 => 0x4C,
        150 => 0x4D, 151 => 0x47, 152 => 0x48, 153 => 0x49,
        154 => 0xE035, 155 => 0x37, 156 => 0x4A, 157 => 0x4E, 158 => 0x53, 160 => 0xE01C,
        // volume up, volume down, mute, play/pause
        24 => 0xE030, 25 => 0xE02E, 164 => 0xE020, 85 => 0xE022,
        _ => return None,
    })
}

/// shift, alt, ctrl and the Windows key, each left and right.
pub fn is_modifier(sc: u16) -> bool {
    matches!(sc, 0x2A | 0x36 | 0x38 | 0xE038 | 0x1D | 0xE01D | 0xE05B | 0xE05C)
}
