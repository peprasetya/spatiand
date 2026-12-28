//! Android's keys as the Linux key codes the compositor's keyboard takes.
//!
//! Two ways in: a key a hardware keyboard sent, by Android's `KeyEvent` code, and text Android's
//! own on-screen keyboard committed, character by character. Both come out as evdev codes -- the
//! numbers `spatiand_shell::keyboard` and `send_key_state` use -- with shift where the character
//! needs it on a US layout, which is the layout the compositor's keymap is.

/// An evdev code, from Android's `KeyEvent.KEYCODE_*`.
pub fn from_android(code: i32) -> Option<u32> {
    Some(match code {
        // Letters: KEYCODE_A is 29 ... KEYCODE_Z is 54, in the alphabet's order, while evdev
        // numbers them by where they sit on the keyboard.
        29..=54 => LETTERS[(code - 29) as usize],
        // Digits: KEYCODE_0 is 7 ... KEYCODE_9 is 16.
        7 => 11,
        8..=16 => (code - 8 + 2) as u32,
        62 => 57,  // SPACE
        66 => 28,  // ENTER
        67 => 14,  // DEL, which is backspace
        112 => 111, // FORWARD_DEL
        61 => 15,  // TAB
        111 => 1,  // ESCAPE
        19 => 103, // DPAD_UP
        20 => 108, // DPAD_DOWN
        21 => 105, // DPAD_LEFT
        22 => 106, // DPAD_RIGHT
        122 => 102, // MOVE_HOME
        123 => 107, // MOVE_END
        92 => 104, // PAGE_UP
        93 => 109, // PAGE_DOWN
        124 => 110, // INSERT
        59 => 42,  // SHIFT_LEFT
        60 => 54,  // SHIFT_RIGHT
        113 => 29, // CTRL_LEFT
        114 => 97, // CTRL_RIGHT
        57 => 56,  // ALT_LEFT
        58 => 100, // ALT_RIGHT
        117 => 125, // META_LEFT
        118 => 126, // META_RIGHT
        115 => 58, // CAPS_LOCK
        68 => 41,  // GRAVE
        69 => 12,  // MINUS
        70 => 13,  // EQUALS
        71 => 26,  // LEFT_BRACKET
        72 => 27,  // RIGHT_BRACKET
        73 => 43,  // BACKSLASH
        74 => 39,  // SEMICOLON
        75 => 40,  // APOSTROPHE
        55 => 51,  // COMMA
        56 => 52,  // PERIOD
        76 => 53,  // SLASH
        // The number pad. Its digits and its point as the row's: Android says whether Num Lock is on
        // and the app hands them over only then (MainActivity), where the room's own Num Lock, off
        // until its key is pressed, would make arrows of them.
        144 => 11, // NUMPAD_0
        145..=153 => (code - 145 + 2) as u32,
        154 => 98,  // NUMPAD_DIVIDE
        155 => 55,  // NUMPAD_MULTIPLY
        156 => 74,  // NUMPAD_SUBTRACT
        157 => 78,  // NUMPAD_ADD
        158 => 52,  // NUMPAD_DOT
        159 => 51,  // NUMPAD_COMMA
        160 => 96,  // NUMPAD_ENTER
        161 => 117, // NUMPAD_EQUALS
        131..=140 => (code - 131 + 59) as u32, // F1..F10 are 59..68
        141 => 87, // F11
        142 => 88, // F12
        // A keyboard's keys for what is playing (`crate::media_keys` takes them from there).
        85 => 164,  // MEDIA_PLAY_PAUSE
        126 => 207, // MEDIA_PLAY
        127 => 201, // MEDIA_PAUSE
        86 => 166,  // MEDIA_STOP
        87 => 163,  // MEDIA_NEXT
        88 => 165,  // MEDIA_PREVIOUS
        90 => 208,  // MEDIA_FAST_FORWARD
        89 => 168,  // MEDIA_REWIND
        _ => return None,
    })
}

/// Android's `KeyEvent` code for an evdev code: [`from_android`] read the other way, for keys
/// the room sends an Android app's window (`apps`).
#[cfg(any(target_os = "android", test))]
pub fn to_android(code: u32) -> Option<i32> {
    static TABLE: std::sync::OnceLock<std::collections::HashMap<u32, i32>> = std::sync::OnceLock::new();
    TABLE
        .get_or_init(|| {
            let mut table = std::collections::HashMap::new();
            for android in 0..=300 {
                if let Some(evdev) = from_android(android) {
                    table.entry(evdev).or_insert(android);
                }
            }
            table
        })
        .get(&code)
        .copied()
}

/// evdev codes of A to Z.
const LETTERS: [u32; 26] = [
    30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20, 22, 47, 17, 45,
    21, 44,
];

/// The key and whether shift is held for it, for one character of committed text on a US layout.
pub fn from_char(c: char) -> Option<(u32, bool)> {
    Some(match c {
        'a'..='z' => (LETTERS[(c as u8 - b'a') as usize], false),
        'A'..='Z' => (LETTERS[(c as u8 - b'A') as usize], true),
        '1'..='9' => ((c as u8 - b'1') as u32 + 2, false),
        '0' => (11, false),
        ' ' => (57, false),
        '\n' => (28, false),
        '\t' => (15, false),
        '-' => (12, false),
        '_' => (12, true),
        '=' => (13, false),
        '+' => (13, true),
        '[' => (26, false),
        '{' => (26, true),
        ']' => (27, false),
        '}' => (27, true),
        '\\' => (43, false),
        '|' => (43, true),
        ';' => (39, false),
        ':' => (39, true),
        '\'' => (40, false),
        '"' => (40, true),
        '`' => (41, false),
        '~' => (41, true),
        ',' => (51, false),
        '<' => (51, true),
        '.' => (52, false),
        '>' => (52, true),
        '/' => (53, false),
        '?' => (53, true),
        '!' => (2, true),
        '@' => (3, true),
        '#' => (4, true),
        '$' => (5, true),
        '%' => (6, true),
        '^' => (7, true),
        '&' => (8, true),
        '*' => (9, true),
        '(' => (10, true),
        ')' => (11, true),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_pad_types_what_is_on_it() {
        // KeyEvent.KEYCODE_NUMPAD_0 is 144 ... KEYCODE_NUMPAD_9 is 153.
        for (digit, code) in ('0'..='9').zip(144..) {
            assert_eq!(from_android(code), from_char(digit).map(|(key, _)| key), "NUMPAD_{digit}");
        }
        assert_eq!(from_android(158), from_char('.').map(|(key, _)| key));
        // Its other keys are its own, both ways; its digits come back as the row's.
        for (android, evdev) in [(154, 98), (155, 55), (156, 74), (157, 78), (160, 96), (161, 117)] {
            assert_eq!((from_android(android), to_android(evdev)), (Some(evdev), Some(android)));
        }
        assert_eq!((to_android(2), to_android(11), to_android(52)), (Some(8), Some(7), Some(56)));
    }
}
