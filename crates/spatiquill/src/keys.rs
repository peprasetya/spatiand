//! What a key sends to the program in the terminal: the bytes an xterm sends, which is what
//! every program in a terminal expects.

use spatiand_app::{Key, Modifiers};

/// The character a chord is read by, on any layout: the SDK's (it was this file's).
pub use spatiand_app::chord_char;

/// The right Control key's evdev code. On a Mac the room tells either Command key to its
/// clients as this key (`crates/spatiand-mac/src/mac/ffi.rs`, `Command`), so a chord made with
/// it is a Mac's Command chord; elsewhere it is simply the right Control. The SDK says it is
/// held as `Modifiers::command`, which is what the chords here are read with.
#[cfg(test)]
pub const RIGHT_CONTROL: u32 = 97;

/// What a key chord does with the clipboard (the owner, 2026-11-14: "use the cmd/ctrl c / v
/// for copy paste, instead of select for auto copy or right click for paste").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clip {
    /// Copy what is selected, and leave it selected.
    Copy,
    /// Copy what is selected and clear it; with nothing selected, the key goes to the program
    /// (Control-C, the interrupt it has always been).
    CopyElseKey,
    /// Paste the clipboard.
    Paste,
    /// Not a clipboard chord: the key goes on as it would.
    Key,
}

/// The clipboard rule for a key. `right_control` is the right Control key held (Command on a
/// Mac); `alternate` is a full-screen program on the terminal's other screen.
///
/// * Control-Shift-C and -V, the logo key's C and V, and the right Control's (a Mac's
///   Command): always copy and paste -- never an interrupt, never a literal Control-V.
/// * The left Control's C: copies when something is selected (decided in the tab, which holds
///   the selection), the interrupt otherwise.
/// * The left Control's V: pastes at a shell's prompt and in whatever runs on the main screen;
///   a full-screen program (vim's block selection, nano's next page) gets the Control-V it asked
///   for, and is pasted into by Control-Shift-V.
/// * Alt held with any of them: the program's chord, as before.
pub fn clip(letter: Option<char>, m: Modifiers, right_control: bool, alternate: bool) -> Clip {
    let Some(letter @ ('c' | 'v')) = letter.map(|c| c.to_ascii_lowercase()) else { return Clip::Key };
    if m.alt {
        return Clip::Key;
    }
    let command = m.logo || (m.control && (m.shift || right_control));
    match (letter, command, m.control) {
        ('c', true, _) => Clip::Copy,
        ('v', true, _) => Clip::Paste,
        ('c', false, true) => Clip::CopyElseKey,
        ('v', false, true) if !alternate => Clip::Paste,
        _ => Clip::Key,
    }
}

/// A chord for SpatiQuill's tabs (the owner, 2026-11-16: "add cmd/ctrl T and W for new tab
/// and close tab").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabChord {
    New,
    Close,
}

/// Which tab chord a key is, if any. `alternate` is a full-screen program on the terminal's
/// other screen. Quitting is the SDK's (`Event::Quit`; SpatiQuill keeps the left Control-Q).
///
/// * Command-T and -W (the right Control's, as a Mac's Command reaches the terminal),
///   Control-Shift-T and -W, and the logo key's: always the tab's -- never the program's.
/// * The left Control's T: a new tab at a shell's prompt and whatever runs on the main screen;
///   a full-screen program (nano's ^T, vim's tag stack) gets its Control-T, as it gets its
///   Control-V. Readline's transpose (and fzf's file finder) on Control-T are given up for it.
/// * The left Control's W is the program's: readline's and every shell's word rubout, vim's
///   window chord. A tab is closed with Command-W or Control-Shift-W.
/// * Alt held with any of them: the program's chord.
pub fn tab_chord(letter: Option<char>, m: Modifiers, alternate: bool) -> Option<TabChord> {
    let letter @ ('t' | 'w') = letter?.to_ascii_lowercase() else { return None };
    if m.alt {
        return None;
    }
    let command = m.logo || m.command || (m.control && m.shift);
    match (letter, command, m.control) {
        ('t', true, _) => Some(TabChord::New),
        ('w', true, _) => Some(TabChord::Close),
        ('t', false, true) if !alternate => Some(TabChord::New),
        _ => None,
    }
}

/// Whether a chord with these held is SpatiQuill's own (new window, zoom, a tab by number,
/// moving a tab): the logo key, Control and Shift together, and a Mac's Command -- which reaches
/// the terminal as the right Control (`Modifiers::command`), as `clip` and `tab_chord` read it.
pub fn own_chord(m: Modifiers) -> bool {
    m.logo || m.command || (m.control && m.shift)
}

/// One of SpatiQuill's own chords besides the clipboard's and new tab and close tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Own {
    /// A new window.
    Window,
    /// The text bigger, smaller, and the size it started at.
    Bigger,
    Smaller,
    Size,
    /// The tab at this place on the bar, counted from none; `usize::MAX` is the last.
    Show(usize),
    /// The tab moved one place along the bar.
    Left,
    Right,
    /// The tab moved to the next SpatiQuill window, or to one of its own.
    Away,
}

/// Which of SpatiQuill's own chords a key is, if any, with what [`own_chord`] says is held: N,
/// + and - and 0, 1 to 9, M, and with Control and Shift Page Up and Page Down. The left
/// Control's alone are the program's: Control-M is Return, Control-N readline's next line.
///
/// With Shift held a keyboard makes other characters of the digits and of - and = (`!`, `_`,
/// `)`), and Control and Shift together are the only way to these chords off a Mac without the
/// logo key: those keys are known by where they are (`code`, evdev) as well as by what they
/// type. By place only where the key typed no letter of a chord's (a to z, read as every chord
/// is by [`chord_char`]): a letter is a chord of its own wherever a layout has put it.
pub fn own(key: Key, code: u32, m: Modifiers) -> Option<Own> {
    if !own_chord(m) {
        return None;
    }
    let typed = match key {
        Key::PageUp if m.control && m.shift => return Some(Own::Left),
        Key::PageDown if m.control && m.shift => return Some(Own::Right),
        Key::Char(c) => Some(chord_char(c, code)),
        _ => None,
    };
    match typed {
        Some('n') => return Some(Own::Window),
        Some('m') => return Some(Own::Away),
        Some('=' | '+') => return Some(Own::Bigger),
        Some('-' | '_') => return Some(Own::Smaller),
        Some('0') => return Some(Own::Size),
        Some('9') => return Some(Own::Show(usize::MAX)),
        Some(d @ '1'..='8') => return Some(Own::Show(d as usize - '1' as usize)),
        Some(c) if c.is_ascii_alphabetic() => return None,
        _ => {}
    }
    match code {
        2..=9 => Some(Own::Show(code as usize - 2)),
        10 => Some(Own::Show(usize::MAX)),
        11 => Some(Own::Size),
        12 => Some(Own::Smaller),
        13 => Some(Own::Bigger),
        _ => None,
    }
}

/// What a paste sends the program: lines ended as Return ends them, and, for a program that
/// asked for bracketed paste (`TermMode::BRACKETED_PASTE`), between its brackets -- with
/// whatever would end the bracket early taken out, so that pasted text cannot be run as typed:
///
/// * any Escape, which is how the bracket's own end begins;
/// * any Control-C: the terminal's driver makes an interrupt of it before the program reads it,
///   a shell's line editor drops the paste it was in, and the lines after it in the paste are
///   then typed lines, and run. Always, whatever the driver's settings are now: an editor that
///   reads its keys raw takes a pasted Control-C for its own;
/// * `acted_on`: the other bytes the driver acts on itself rather than hands the program, as it
///   is set at this moment (`proc::acted_on`: quit, suspend, stop and start -- or whatever
///   `stty` has made them).
///
/// A paste that is not bracketed is typing, as it has always been, and goes as it is: the
/// program asked for no more.
/// Bytes, not text: what is pasted need not be UTF-8 (a dropped file's name).
pub fn paste_bytes(text: &[u8], bracketed: bool, acted_on: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + 12);
    if bracketed {
        out.extend_from_slice(b"\x1b[200~");
    }
    let mut bytes = text.iter().copied().peekable();
    while let Some(b) = bytes.next() {
        match b {
            b'\r' if bytes.peek() == Some(&b'\n') => {}
            b'\n' => out.push(b'\r'),
            0x1b | 0x03 if bracketed => {}
            b if bracketed && acted_on.contains(&b) => {}
            b => out.push(b),
        }
    }
    if bracketed {
        out.extend_from_slice(b"\x1b[201~");
    }
    out
}

/// How many lines a text has that end, as [`paste_bytes`] ends them, and whether there is more
/// after the last of them: pasted where a paste is typing, each that ends is run.
pub fn lines(text: &[u8]) -> (usize, bool) {
    let ends = (0..text.len()).filter(|&i| text[i] == b'\n' || text[i] == b'\r' && text.get(i + 1) != Some(&b'\n')).count();
    (ends, text.last().is_some_and(|b| !b"\r\n".contains(b)))
}

/// What is asked before `text` is pasted where a paste is typing (the program has not asked for
/// bracketed paste: sh, Android's shell), or `None` where nothing of it would run: no line of it
/// ends. One line that ends is asked about as well: it runs as it arrives, like any other.
pub fn paste_question(text: &[u8]) -> Option<String> {
    match lines(text) {
        (0, _) => None,
        (1, false) => Some("Paste this line with its line end? The program here takes it as typed, and a shell runs it as it arrives.".into()),
        (n, open) => Some(format!(
            "Paste {} lines? The program here takes them as typed, and a shell runs each as it arrives{}.",
            n + open as usize,
            if open { ", but for the last, which has no line end" } else { "" }
        )),
    }
}

/// A key as a number, to cross from the window to the tab.
pub fn number(key: Key) -> u8 {
    match key {
        Key::Enter => 1,
        Key::Escape => 2,
        Key::Backspace => 3,
        Key::Delete => 4,
        Key::Tab => 5,
        Key::Space => 6,
        Key::Left => 7,
        Key::Right => 8,
        Key::Up => 9,
        Key::Down => 10,
        Key::Home => 11,
        Key::End => 12,
        Key::PageUp => 13,
        Key::PageDown => 14,
        Key::Char(_) => 15,
        Key::Other => 0,
    }
}

/// The modifier number xterm puts in a key's sequence: 1, plus 1 for Shift, 2 for Alt, 4
/// for Control.
fn modifier(shift: bool, alt: bool, control: bool) -> u8 {
    1 + shift as u8 + (alt as u8) * 2 + (control as u8) * 4
}

/// What a key does to the line being typed at a prompt, where it is one of the keys every
/// text field knows (the owner, 2026-12-09: "on modifier shift or ctrl or alt... with arrow keys
/// give different act like move cursor between words, go to home or end... use common hotkeys
/// for terminal"). `key` is [`number`]'s; `command` is the right Control, a Mac's Command.
///
/// An xterm sends these keys as sequences (Control-Right is `ESC [ 1 ; 5 C`) that bash knows
/// and zsh, Android's sh and most other line readers do not: there they typed `;5C`. So what
/// goes out is what every line reader has understood since Emacs, as a Mac's terminals send:
///
/// * Control or Alt with Left and Right: a word back and on (`ESC b`, `ESC f`).
/// * Home and End, and Command with Left and Right: the line's start and end (Control-A, -E).
/// * Control or Alt with Backspace and Delete: the word before and after rubbed out
///   (`ESC DEL`, `ESC d`); Command with Backspace: Control-U, which is the line up to the cursor
///   in bash but the whole line in zsh (`kill-whole-line`, seen on the Mac's zsh 5.9 with `zsh -f`,
///   2026-12-09), as with a Mac's own terminals: zsh binds nothing to `backward-kill-line` by
///   default, so no key sequence does only that in both.
///
/// `None` for every other key, and with Shift held (Shift with Home, End and the page keys is
/// the window's own, for what has scrolled away). Only asked at a prompt: a full-screen program
/// (the other screen, or the cursor keys' other form) gets the xterm's sequences, which it reads.
pub fn line(key: u8, shift: bool, control: bool, alt: bool, command: bool) -> Option<Vec<u8>> {
    if shift {
        return None;
    }
    // (A Mac's Command is told as the right Control, so Control is held with it.)
    let word = (control || alt) && !command;
    let bytes: &[u8] = match key {
        7 if command => b"\x01",
        8 if command => b"\x05",
        3 if command => b"\x15",
        7 if word => b"\x1bb",
        8 if word => b"\x1bf",
        3 if word => b"\x1b\x7f",
        4 if word => b"\x1bd",
        11 if !control && !alt => b"\x01",
        12 if !control && !alt => b"\x05",
        _ => return None,
    };
    Some(bytes.to_vec())
}

/// The bytes for a key. `app_cursor` is the program's asking for the cursor keys' other form
/// (`TermMode::APP_CURSOR`), which full-screen programs do.
pub fn bytes(key: u8, code: u32, text: &str, shift: bool, control: bool, alt: bool, app_cursor: bool) -> Vec<u8> {
    let m = modifier(shift, alt, control);
    let plain = m == 1;
    let csi = |end: char| -> Vec<u8> {
        if plain {
            if app_cursor { format!("\x1bO{end}") } else { format!("\x1b[{end}") }.into_bytes()
        } else {
            format!("\x1b[1;{m}{end}").into_bytes()
        }
    };
    let tilde = |n: u8| -> Vec<u8> {
        if plain { format!("\x1b[{n}~") } else { format!("\x1b[{n};{m}~") }.into_bytes()
    };
    let with_alt = |mut b: Vec<u8>| -> Vec<u8> {
        if alt {
            b.insert(0, 0x1b);
        }
        b
    };
    match key {
        1 => with_alt(b"\r".to_vec()),
        2 => b"\x1b".to_vec(),
        3 => with_alt(if control { b"\x08".to_vec() } else { b"\x7f".to_vec() }),
        4 => tilde(3),
        5 => {
            if shift {
                b"\x1b[Z".to_vec()
            } else {
                with_alt(b"\t".to_vec())
            }
        }
        6 => with_alt(if control { vec![0] } else { b" ".to_vec() }),
        7 => csi('D'),
        8 => csi('C'),
        9 => csi('A'),
        10 => csi('B'),
        11 => csi('H'),
        12 => csi('F'),
        13 => tilde(5),
        14 => tilde(6),
        _ => {
            // Keys the room's keys do not name, by where they are.
            match code {
                110 => return tilde(2),
                59..=62 => {
                    let end = (b'P' + (code - 59) as u8) as char;
                    return if plain { format!("\x1bO{end}").into_bytes() } else { format!("\x1b[1;{m}{end}").into_bytes() };
                }
                63..=68 => return tilde([15, 17, 18, 19, 20, 21][(code - 63) as usize]),
                87 => return tilde(23),
                88 => return tilde(24),
                _ => {}
            }
            if control {
                // Control and a letter is that letter's control character, whatever the
                // keyboard's own layout made of it.
                let c = text.chars().next().map(|c| chord_char(c, code));
                let control_char = match c {
                    Some(c @ 'a'..='z') => Some(c as u8 - b'a' + 1),
                    Some('@') | Some('2') | Some(' ') => Some(0),
                    Some('[') | Some('3') => Some(27),
                    Some('\\') | Some('4') => Some(28),
                    Some(']') | Some('5') => Some(29),
                    Some('^') | Some('6') => Some(30),
                    Some('_') | Some('-') | Some('/') | Some('7') => Some(31),
                    Some('8') | Some('?') => Some(127),
                    // The keyboard already made it one.
                    Some(c) if (c as u32) < 32 => Some(c as u8),
                    _ => None,
                };
                if let Some(b) = control_char {
                    return with_alt(vec![b]);
                }
            }
            // A key that types nothing (a modifier on its own) sends nothing, Alt or not.
            if text.is_empty() {
                return Vec::new();
            }
            with_alt(text.as_bytes().to_vec())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_send_what_an_xterm_sends() {
        assert_eq!(bytes(1, 28, "\r", false, false, false, false), b"\r");
        assert_eq!(bytes(9, 103, "", false, false, false, false), b"\x1b[A");
        assert_eq!(bytes(9, 103, "", false, false, false, true), b"\x1bOA");
        assert_eq!(bytes(8, 106, "", false, true, false, false), b"\x1b[1;5C");
        assert_eq!(bytes(15, 46, "c", false, true, false, false), [3]);
        assert_eq!(bytes(15, 46, "\x03", false, true, false, false), [3]);
        assert_eq!(bytes(15, 30, "a", false, false, true, false), b"\x1ba");
        assert_eq!(bytes(5, 15, "\t", true, false, false, false), b"\x1b[Z");
        assert_eq!(bytes(0, 60, "", false, false, false, false), b"\x1bOQ");
        assert_eq!(bytes(0, 88, "", false, false, false, false), b"\x1b[24~");
        assert_eq!(bytes(3, 14, "", false, false, false, false), [0x7f]);
        assert_eq!(bytes(15, 18, "é", false, false, false, false), "é".as_bytes());
        // Control, the right Control (a Mac's Command) and Alt pressed on their own send
        // nothing, so the tab leaves its selection be for the chord to come.
        assert!(bytes(0, 29, "", false, true, false, false).is_empty());
        assert!(bytes(0, RIGHT_CONTROL, "", false, true, false, false).is_empty());
        assert!(bytes(0, 56, "", false, false, true, false).is_empty());
    }

    #[test]
    fn at_a_prompt_the_arrows_with_a_modifier_edit_the_line() {
        // Control and Alt: by words.
        assert_eq!(line(7, false, true, false, false).unwrap(), b"\x1bb");
        assert_eq!(line(8, false, false, true, false).unwrap(), b"\x1bf");
        assert_eq!(line(3, false, true, false, false).unwrap(), b"\x1b\x7f");
        assert_eq!(line(4, false, false, true, false).unwrap(), b"\x1bd");
        // Home, End and a Mac's Command (the right Control, so Control with it): the whole line.
        assert_eq!(line(11, false, false, false, false).unwrap(), [1]);
        assert_eq!(line(12, false, false, false, false).unwrap(), [5]);
        assert_eq!(line(7, false, true, false, true).unwrap(), [1]);
        assert_eq!(line(8, false, true, false, true).unwrap(), [5]);
        assert_eq!(line(3, false, true, false, true).unwrap(), [0x15]);
        // The rest are the xterm's: plain arrows, Up and Down, anything with Shift, a letter.
        for (key, shift, control) in [(7, false, false), (9, false, true), (10, false, true), (7, true, true), (11, true, false), (15, false, true), (3, false, false)] {
            assert_eq!(line(key, shift, control, false, false), None, "{key} {shift} {control}");
        }
    }

    fn held(shift: bool, control: bool, alt: bool, logo: bool) -> Modifiers {
        Modifiers { shift, control, alt, logo, command: false }
    }

    /// Control held by the right Control key: a Mac's Command.
    fn command() -> Modifiers {
        Modifiers { control: true, command: true, ..Modifiers::default() }
    }

    #[test]
    fn command_t_and_w_are_always_the_tabs() {
        for alternate in [false, true] {
            assert_eq!(tab_chord(Some('t'), command(), alternate), Some(TabChord::New));
            assert_eq!(tab_chord(Some('w'), command(), alternate), Some(TabChord::Close));
            assert_eq!(tab_chord(Some('T'), held(true, true, false, false), alternate), Some(TabChord::New));
            assert_eq!(tab_chord(Some('w'), held(true, true, false, false), alternate), Some(TabChord::Close));
            assert_eq!(tab_chord(Some('w'), held(false, false, false, true), alternate), Some(TabChord::Close));
        }
    }

    #[test]
    fn the_left_control_w_rubs_out_a_word() {
        let ctrl = held(false, true, false, false);
        for alternate in [false, true] {
            assert_eq!(tab_chord(Some('w'), ctrl, alternate), None);
        }
        // What the program is sent for it: 0x17, readline's unix-word-rubout.
        assert_eq!(bytes(15, 17, "w", false, true, false, false), [0x17]);
    }

    #[test]
    fn the_left_control_t_opens_a_tab_but_not_over_a_full_screen_program() {
        let ctrl = held(false, true, false, false);
        assert_eq!(tab_chord(Some('t'), ctrl, false), Some(TabChord::New));
        assert_eq!(tab_chord(Some('t'), ctrl, true), None);
        assert_eq!(bytes(15, 20, "t", false, true, false, false), [0x14]);
    }

    #[test]
    fn what_is_no_tab_chord_goes_on() {
        assert_eq!(tab_chord(Some('t'), Modifiers::default(), false), None);
        assert_eq!(tab_chord(Some('w'), held(true, false, false, false), false), None);
        assert_eq!(tab_chord(Some('t'), held(false, true, true, false), false), None);
        assert_eq!(tab_chord(Some('w'), Modifiers { alt: true, ..command() }, false), None);
        assert_eq!(tab_chord(Some('q'), command(), false), None);
        assert_eq!(tab_chord(None, command(), false), None);
    }

    #[test]
    fn chords_on_a_layout_that_is_not_latin_go_by_the_keys_place() {
        // Russian: С is on C's key (46), В on V's (47), Т on T's (20).
        assert_eq!(chord_char('\u{441}', 46), 'c');
        assert_eq!(chord_char('\u{421}', 46), 'c');
        assert_eq!(chord_char('\u{432}', 47), 'v');
        assert_eq!(chord_char('\u{3c4}', 20), 't');
        // Control-С is the interrupt; Control-Ш (on I's key) is a Tab, as Control-I is.
        assert_eq!(bytes(15, 46, "\u{441}", false, true, false, false), [3]);
        assert_eq!(bytes(15, 23, "\u{448}", false, true, false, false), [9]);
        let ctrl = held(false, true, false, false);
        assert_eq!(clip(Some(chord_char('\u{441}', 46)), ctrl, false, false), Clip::CopyElseKey);
        assert_eq!(tab_chord(Some(chord_char('\u{435}', 20)), held(true, true, false, false), false), Some(TabChord::New));
        // A layout's own Latin letters are theirs: AZERTY's A on Q's key, a German ü.
        assert_eq!(chord_char('a', 16), 'a');
        assert_eq!(chord_char('\u{fc}', 26), '\u{fc}');
        assert_eq!(chord_char('\u{e9}', 18), '\u{e9}');
        // Typed without Control, the layout's letter goes as it is.
        assert_eq!(bytes(15, 46, "\u{441}", false, false, false, false), "\u{441}".as_bytes());
    }

    #[test]
    fn a_macs_command_makes_spatiquills_own_chords() {
        assert!(own_chord(command()));
        assert!(own_chord(held(true, true, false, false)));
        assert!(own_chord(held(false, false, false, true)));
        // The left Control alone is the program's: Control-N, Control-- go to it.
        assert!(!own_chord(held(false, true, false, false)));
        assert!(!own_chord(Modifiers::default()));
    }

    #[test]
    fn spatiquills_own_chords_by_what_is_typed_and_by_the_keys_place() {
        // Command-M ran the line typed at the prompt: it came as Control-M, which is Return.
        let both = held(true, true, false, false);
        let logo = held(false, false, false, true);
        for m in [command(), both, logo] {
            assert_eq!(own(Key::Char('m'), 50, m), Some(Own::Away));
            assert_eq!(own(Key::Char('n'), 49, m), Some(Own::Window));
            assert_eq!(own(Key::Char('N'), 49, m), Some(Own::Window));
            assert_eq!(own(Key::Char('='), 13, m), Some(Own::Bigger));
            assert_eq!(own(Key::Char('+'), 13, m), Some(Own::Bigger));
            assert_eq!(own(Key::Char('-'), 12, m), Some(Own::Smaller));
            assert_eq!(own(Key::Char('0'), 11, m), Some(Own::Size));
            assert_eq!(own(Key::Char('1'), 2, m), Some(Own::Show(0)));
            assert_eq!(own(Key::Char('8'), 9, m), Some(Own::Show(7)));
            assert_eq!(own(Key::Char('9'), 10, m), Some(Own::Show(usize::MAX)));
            assert_eq!(own(Key::Char('k'), 37, m), None);
            assert_eq!(own(Key::Enter, 28, m), None);
        }
        // Shift makes other characters of the digit keys: they are known by their place
        // (Control-Shift-1 typed '!' and did nothing).
        assert_eq!(own(Key::Char('!'), 2, both), Some(Own::Show(0)));
        assert_eq!(own(Key::Char('('), 10, both), Some(Own::Show(usize::MAX)));
        assert_eq!(own(Key::Char(')'), 11, both), Some(Own::Size));
        assert_eq!(own(Key::Char('_'), 12, both), Some(Own::Smaller));
        assert_eq!(own(Key::Other, 3, both), Some(Own::Show(1)));
        // A layout with letters of its own on the digits' keys (Czech's e with a caron on 2).
        assert_eq!(own(Key::Char('\u{11b}'), 3, command()), Some(Own::Show(1)));
        // A chord's letter on a digit's key (another layout's) is that letter's chord, not the
        // digit's; and a layout that is not Latin has N where it always is.
        assert_eq!(own(Key::Char('q'), 2, both), None);
        assert_eq!(own(Key::Char('\u{442}'), 49, command()), Some(Own::Window));
        // Along the bar: Control and Shift with Page Up and Page Down.
        assert_eq!(own(Key::PageUp, 104, both), Some(Own::Left));
        assert_eq!(own(Key::PageDown, 109, Modifiers { shift: true, ..command() }), Some(Own::Right));
        assert_eq!(own(Key::PageUp, 104, command()), None);
        assert_eq!(own(Key::PageUp, 104, Modifiers { shift: true, ..logo }), None);
    }

    #[test]
    fn the_left_controls_own_are_the_programs() {
        let ctrl = held(false, true, false, false);
        for (c, code) in [('m', 50), ('n', 49), ('1', 2), ('-', 12), ('=', 13), ('0', 11)] {
            assert_eq!(own(Key::Char(c), code, ctrl), None);
            assert_eq!(own(Key::Char(c), code, Modifiers::default()), None);
            assert_eq!(own(Key::Char(c), code, held(true, false, false, false)), None);
        }
        assert_eq!(own(Key::PageUp, 104, held(true, false, false, false)), None);
        // Control-M is Return, as it has always been.
        assert_eq!(bytes(15, 50, "m", false, true, false, false), [13]);
    }

    #[test]
    fn left_control_copies_a_selection_and_interrupts_without_one() {
        let ctrl = held(false, true, false, false);
        // Whether something is selected is the tab's to say: the chord is copy-or-interrupt.
        assert_eq!(clip(Some('c'), ctrl, false, false), Clip::CopyElseKey);
        assert_eq!(clip(Some('c'), ctrl, false, true), Clip::CopyElseKey);
        assert_eq!(clip(Some('C'), ctrl, false, false), Clip::CopyElseKey);
        // And when the tab has nothing selected, Control-C is the interrupt byte.
        assert_eq!(bytes(15, 46, "c", false, true, false, false), [3]);
    }

    #[test]
    fn left_control_v_pastes_except_in_a_full_screen_program() {
        let ctrl = held(false, true, false, false);
        assert_eq!(clip(Some('v'), ctrl, false, false), Clip::Paste);
        assert_eq!(clip(Some('v'), ctrl, false, true), Clip::Key);
        assert_eq!(bytes(15, 47, "v", false, true, false, false), [22]);
    }

    #[test]
    fn control_shift_always_copies_and_pastes() {
        let cs = held(true, true, false, false);
        for alternate in [false, true] {
            assert_eq!(clip(Some('c'), cs, false, alternate), Clip::Copy);
            assert_eq!(clip(Some('v'), cs, false, alternate), Clip::Paste);
            assert_eq!(clip(Some('c'), cs, true, alternate), Clip::Copy);
        }
    }

    #[test]
    fn the_right_control_is_a_macs_command_never_an_interrupt() {
        let ctrl = held(false, true, false, false);
        for alternate in [false, true] {
            assert_eq!(clip(Some('c'), ctrl, true, alternate), Clip::Copy);
            assert_eq!(clip(Some('v'), ctrl, true, alternate), Clip::Paste);
        }
        // Its other chords are the program's, as the left Control's are.
        assert_eq!(clip(Some('d'), ctrl, true, false), Clip::Key);
        assert_eq!(clip(Some('r'), ctrl, true, false), Clip::Key);
        // The logo key, where a keyboard's Super reaches the terminal, is the same.
        assert_eq!(clip(Some('c'), held(false, false, false, true), false, false), Clip::Copy);
    }

    #[test]
    fn what_is_no_clipboard_chord_goes_on() {
        assert_eq!(clip(Some('c'), Modifiers::default(), false, false), Clip::Key);
        assert_eq!(clip(Some('v'), held(true, false, false, false), false, false), Clip::Key);
        assert_eq!(clip(Some('c'), held(false, true, true, false), false, false), Clip::Key);
        assert_eq!(clip(Some('c'), held(false, true, true, false), true, false), Clip::Key);
        assert_eq!(clip(Some('x'), held(false, true, false, false), true, false), Clip::Key);
        assert_eq!(clip(None, held(false, true, false, false), true, false), Clip::Key);
        // The right Control let go of a moment ago is not held: a plain C is a C.
        assert_eq!(clip(Some('c'), Modifiers::default(), true, false), Clip::Key);
    }

    #[test]
    fn a_paste_is_bracketed_when_the_program_asked() {
        assert_eq!(paste_bytes(b"ls\npwd\r\n", false, &[]), b"ls\rpwd\r");
        assert_eq!(paste_bytes(b"ls\n", true, &[]), b"\x1b[200~ls\r\x1b[201~");
        // An Escape in the text cannot close the bracket early.
        assert_eq!(paste_bytes(b"a\x1b[201~rm", true, &[]), b"\x1b[200~a[201~rm\x1b[201~");
        // Nor a Control-C, which the terminal's driver makes an interrupt of: the line after it
        // stays inside the brackets, text and not a command.
        assert_eq!(paste_bytes(b"echo safe\x03\ntouch pwned\n", true, &[]), b"\x1b[200~echo safe\rtouch pwned\r\x1b[201~");
        // Nor what else the driver would act on as it is set now: quit, suspend, stop.
        assert_eq!(paste_bytes(b"a\x1cb\x1ac\x13d\x0ce", true, &[0x1c, 0x1a, 0x13, 0x11]), b"\x1b[200~abcd\x0ce\x1b[201~");
        // A paste the program did not ask to have bracketed is typing, as it is.
        assert_eq!(paste_bytes(b"a\x03b\x1b", false, &[0x1c]), b"a\x03b\x1b");
        // A lone Return stays one; bytes that are not UTF-8 go as they are.
        assert_eq!(paste_bytes(b"a\rb\r\n", false, &[]), b"a\rb\r");
        assert_eq!(paste_bytes(b"caf\xe9", true, &[]), b"\x1b[200~caf\xe9\x1b[201~");
    }

    #[test]
    fn a_paste_is_asked_about_by_the_lines_that_would_run() {
        assert_eq!(lines(b""), (0, false));
        assert_eq!(lines(b"ls"), (0, true));
        assert_eq!(lines(b"ls\n"), (1, false));
        assert_eq!(lines(b"ls\r\npwd\rcd\n\nw"), (4, true));
        // As many as Returns go to the program.
        for text in [&b"a\n\r\r\n\n"[..], b"\r", b"\n\n", b"a\r\nb", b"\r\n\r\n", b"caf\xe9\n"] {
            assert_eq!(lines(text).0, paste_bytes(text, false, &[]).iter().filter(|&&b| b == b'\r').count(), "{text:?}");
        }
        assert_eq!(paste_question(b""), None);
        assert_eq!(paste_question(b"echo one; echo two"), None);
        assert!(paste_question(b"ls\r\n").unwrap().starts_with("Paste this line with its line end? "));
        let three = paste_question(b"echo one\necho two\r\necho three\n").unwrap();
        assert!(three.starts_with("Paste 3 lines? ") && three.ends_with("runs each as it arrives."), "{three}");
        let open = paste_question(b"echo one\necho two\necho three").unwrap();
        assert!(open.starts_with("Paste 3 lines? ") && open.ends_with("but for the last, which has no line end."), "{open}");
    }
}
