//! Linux evdev key codes, and what a US keyboard types with them.

pub const ESC: u32 = 1;
pub const MINUS: u32 = 12;
pub const EQUAL: u32 = 13;
pub const BACKSPACE: u32 = 14;
pub const TAB: u32 = 15;
pub const Q: u32 = 16;
pub const W: u32 = 17;
pub const E: u32 = 18;
pub const R: u32 = 19;
pub const ENTER: u32 = 28;
pub const A: u32 = 30;
pub const S: u32 = 31;
pub const D: u32 = 32;
pub const F: u32 = 33;
pub const G: u32 = 34;
pub const K: u32 = 37;
pub const V: u32 = 47;
pub const N: u32 = 49;
pub const M: u32 = 50;
pub const SLASH: u32 = 53;
pub const SPACE: u32 = 57;
pub const HOME: u32 = 102;
pub const UP: u32 = 103;
pub const LEFT: u32 = 105;
pub const RIGHT: u32 = 106;
pub const END: u32 = 107;
pub const DOWN: u32 = 108;
pub const DELETE: u32 = 111;
/// A steering wheel's voice key (KEY_VOICECOMMAND).
pub const VOICE: u32 = 582;
pub const BTN_LEFT: u32 = 0x110;
pub const BTN_RIGHT: u32 = 0x111;

/// The key that types `c` on a US layout, and whether it takes shift.
pub fn key_for(c: char) -> Option<(u32, bool)> {
    const ROWS: [(&str, u32); 4] = [("1234567890", 2), ("qwertyuiop", 16), ("asdfghjkl", 30), ("zxcvbnm", 44)];
    let lower = c.to_ascii_lowercase();
    for (row, first) in ROWS {
        if let Some(i) = row.find(lower) {
            return Some((first + i as u32, c.is_ascii_uppercase()));
        }
    }
    Some(match c {
        ' ' => (SPACE, false),
        '/' => (SLASH, false),
        '-' => (MINUS, false),
        '=' => (EQUAL, false),
        ',' => (51, false),
        '.' => (52, false),
        '\'' => (40, false),
        '&' => (8, true),
        '#' => (4, true),
        _ => return None,
    })
}
