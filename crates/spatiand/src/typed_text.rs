//! Text typed that no key of the keyboard stands for: an emoji from the on-screen keyboard.
//!
//! A Wayland keyboard sends keys, not characters; what a key types is the keymap's to say. So a
//! character with no key is given one: the room's keymap has a few keys no keyboard used here
//! has ([`KEYS`]), and one of them is made to mean the character -- the keymap
//! sent again with that one line changed -- and then pressed. Every client reads the keymap with
//! libxkbcommon and types what it says, so this reaches all of them with nothing asked of any:
//! SpatiMesh, the room's own applications, an X11 program through XWayland. (`wtype` types so,
//! with a keymap of nothing else; here the keymap stays the room's own with all its keys, since
//! a real keyboard may be typing on it too.) A character keeps its spare key while there is one
//! to spare, so an emoji typed again costs no new keymap.
//!
//! **A window that is not a Wayland program's** -- one of a Mac's own, an Android app's, one
//! streamed from a host -- is shown by the room's own client ([`crate::remote`]), which passes
//! keys on as key codes and has no use for a keymap. It asks [`character`] what a key press
//! stood for, by the press's serial number, and passes the character itself on.
//!
//! Generic over the compositor it types in: a host types what a session sends it the same way.

use std::sync::Mutex;

use smithay::backend::input::KeyState;
use smithay::input::keyboard::{xkb, FilterResult, Keycode};
use smithay::input::{Seat, SeatHandler};
use smithay::utils::SERIAL_COUNTER;

/// How many spare keys there are. More than any one emoji has characters.
const SPARE: usize = 22;
/// How many presses back [`character`] can be asked about.
const REMEMBERED: usize = 256;

#[derive(Default)]
struct Typing {
    /// The room's keymap as it was before anything was added, and where the added lines go.
    base: Option<Base>,
    /// What each spare key means now, and when it was last pressed.
    meaning: Vec<(char, u64)>,
    presses: u64,
    /// The serials of the last presses and releases of spare keys: the character, and whether
    /// it was the press.
    sent: std::collections::VecDeque<(u32, char, bool)>,
}

struct Base {
    text: String,
    /// The spare keys: their names in the keymap and their evdev codes.
    keys: Vec<(String, u32)>,
    /// Where in `text` the keys' meanings are written: before the end of `xkb_symbols`.
    symbols_end: usize,
}

static TYPING: Mutex<Typing> = Mutex::new(Typing { base: None, meaning: Vec::new(), presses: 0, sent: std::collections::VecDeque::new() });

/// The keys given over to typed text, by evdev code: F13 to F24, and the keys only a Japanese or
/// Korean keyboard has (Henkan, Muhenkan, Katakana/Hiragana, Katakana, Hiragana, Ro, Yen,
/// Hangul, Hanja, the keypad's Japanese comma). Keys no keyboard used here has -- and keys a
/// program knows the place of all the same, which is why not ones the keymap leaves unnamed:
/// Chromium asks where on a keyboard a key is before it asks what it types, and a key it has no
/// place for it drops unread (`WaylandKeyboard`, `DomCode::NONE`: SpatiMesh typed none of the
/// first emoji, 2026-12-08). All below 248, so X11 programs have them too.
const KEYS: [u32; SPARE] = [183, 184, 185, 186, 187, 188, 189, 190, 191, 192, 193, 194, 92, 94, 93, 90, 91, 89, 124, 122, 123, 95];

/// A keymap with the spare keys' own meanings (F13's "Tools" and the rest) taken out, the keys'
/// names in it, and where its symbols end.
fn spare_keys(keymap: &str) -> Option<Base> {
    let types = keymap.find("xkb_types")?;
    let mut keys = Vec::new();
    for line in keymap[..types].lines() {
        // `<FK13> = 191;` -- and not an `alias`, which is a second name for a key that has one.
        let line = line.trim();
        let Some((name, code)) = line.strip_suffix(';').and_then(|l| l.split_once('=')) else { continue };
        let (name, Ok(code)) = (name.trim(), code.trim().parse::<u32>()) else { continue };
        if name.starts_with('<') && name.ends_with('>') && code >= 8 && KEYS.contains(&(code - 8)) {
            keys.push((name.to_string(), code - 8));
        }
    }
    // In the order above: the function keys first.
    keys.sort_by_key(|(_, code)| KEYS.iter().position(|k| k == code));
    let mut text = keymap.to_string();
    let symbols = text.find("xkb_symbols")?;
    for (name, _) in &keys {
        // `key <FK13> { [ XF86Tools ] };`, over however many lines.
        let Some(at) = text[symbols..].find(&format!("key {name}")).map(|at| symbols + at) else { continue };
        let end = at + text[at..].find("};")? + 2;
        let line = text[..at].rfind('\n').map_or(at, |n| n + 1);
        text.replace_range(line..(end + 1).min(text.len()), "");
    }
    let end = text.rfind("};")?;
    let symbols_end = text[..end].rfind("};")?;
    (keys.len() >= 4 && symbols_end > symbols).then_some(Base { text, keys, symbols_end })
}

/// The keymap with each spare key meaning what `meaning` says.
fn keymap_with(base: &Base, meaning: &[(char, u64)]) -> String {
    let mut added = String::new();
    for ((name, _), (c, _)) in base.keys.iter().zip(meaning) {
        added += &format!("    key {name} {{ [ U{:04X} ] }};\n", *c as u32);
    }
    format!("{}{}{}", &base.text[..base.symbols_end], added, &base.text[base.symbols_end..])
}

/// Hand `text` to the program that has the keyboard as text, if it has asked for text so: it
/// speaks `zwp_text_input_v3` and has a field of its own in use. Whether it was handed over.
///
/// The way for a program that cannot be typed an emoji on a key: Chromium carries what a key
/// types in sixteen bits, and an emoji is more (SpatiMesh, typed U+1F602 on a spare key, wrote
/// U+F602: 2026-12-08). It asks for text this way when started with `--enable-wayland-ime
/// --wayland-text-input-version=3`, as SpatiMesh is.
fn commit<D: SeatHandler + 'static>(seat: &Seat<D>, text: &str) -> bool {
    use smithay::wayland::text_input::TextInputSeat;
    let input = seat.text_input();
    let mut handed = false;
    input.with_active_text_input(|field, _| {
        field.commit_string(Some(text.to_string()));
        handed = true;
    });
    if handed {
        input.done(false);
    }
    handed
}

/// Type `text` into whatever has the keyboard: as text where the program takes text
/// ([`commit`]), else on spare keys, a character at a time. Whether it could be.
pub fn type_text<D: SeatHandler + 'static>(seat: &Seat<D>, data: &mut D, text: &str, time_ms: u32) -> bool {
    if commit(seat, text) {
        return true;
    }
    let Some(keyboard) = seat.get_keyboard() else { return false };
    let keyboard = &keyboard;
    let mut typing = TYPING.lock().unwrap();
    if typing.base.is_none() {
        let keymap = keyboard.with_xkb_state(data, |context| {
            // SAFETY: the keymap is read into a string here and not kept.
            unsafe { context.xkb().lock().unwrap().keymap().get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1) }
        });
        typing.base = spare_keys(&keymap);
        if typing.base.is_none() {
            log::warn!("typed text: the room's keymap has no keys to spare; {text:?} is not typed");
        }
    }
    let Some(spare) = typing.base.as_ref().map(|base| base.keys.len()) else { return false };
    let characters: Vec<char> = text.chars().filter(|c| !c.is_control()).collect();
    // As many at a time as there are spare keys for, should there ever be more different ones.
    for piece in characters.chunks(spare) {
        let mut changed = false;
        for &c in piece {
            typing.presses += 1;
            let now = typing.presses;
            if let Some(held) = typing.meaning.iter_mut().find(|(held, _)| *held == c) {
                held.1 = now;
            } else if typing.meaning.len() < spare {
                typing.meaning.push((c, now));
                changed = true;
            } else {
                // The key longest unpressed that this piece does not need.
                let oldest = (0..spare).filter(|&at| !piece.contains(&typing.meaning[at].0)).min_by_key(|&at| typing.meaning[at].1);
                let Some(oldest) = oldest else { continue };
                typing.meaning[oldest] = (c, now);
                changed = true;
            }
        }
        if changed {
            let keymap = keymap_with(typing.base.as_ref().unwrap(), &typing.meaning);
            if let Err(e) = keyboard.set_keymap_from_string(data, keymap) {
                log::warn!("typed text: the keymap with {piece:?} in it was refused: {e}");
                typing.meaning.clear();
                return false;
            }
        }
        for &c in piece {
            let Some(at) = typing.meaning.iter().position(|(held, _)| *held == c) else { continue };
            let code = typing.base.as_ref().unwrap().keys[at].1;
            for pressed in [true, false] {
                let serial = SERIAL_COUNTER.next_serial();
                typing.sent.push_back((u32::from(serial), c, pressed));
                while typing.sent.len() > REMEMBERED {
                    typing.sent.pop_front();
                }
                let state = if pressed { KeyState::Pressed } else { KeyState::Released };
                // (Not held while the keyboard is used: a target may ask what a key stood for.)
                drop(typing);
                keyboard.input::<(), _>(data, Keycode::new(code + 8), state, serial, time_ms, |_, _, _| FilterResult::Forward);
                typing = TYPING.lock().unwrap();
            }
        }
    }
    true
}

/// What a key event of this serial stood for, if it was one of [`type_text`]'s: the character,
/// and whether this was its press (its release is to be passed on as nothing at all).
pub fn character(serial: u32) -> Option<(char, bool)> {
    TYPING.lock().unwrap().sent.iter().rev().find(|(s, _, _)| *s == serial).map(|&(_, c, pressed)| (c, pressed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_keymap() -> String {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        xkb::Keymap::new_from_names(&context, "", "", "", "", None, xkb::KEYMAP_COMPILE_NO_FLAGS)
            .expect("this machine's default keymap")
            .get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1)
    }

    #[test]
    fn spare_keys_type_what_they_are_made_to_mean_and_the_letters_stay() {
        let base = spare_keys(&default_keymap()).expect("keys to spare");
        assert!(base.keys.len() >= 8, "{} spare keys", base.keys.len());
        // A face, a flag's two letters, and what joins a family: each on a key of its own.
        let meaning: Vec<(char, u64)> = "\u{1F600}\u{1F1EE}\u{1F1E9}\u{200D}\u{FE0F}\u{E9}".chars().map(|c| (c, 0)).collect();
        let text = keymap_with(&base, &meaning);
        // Read as a client reads it: with no folders of layouts to look anything up in.
        let context = xkb::Context::new(xkb::CONTEXT_NO_DEFAULT_INCLUDES);
        let keymap = xkb::Keymap::new_from_string(&context, text, xkb::KEYMAP_FORMAT_TEXT_V1, xkb::KEYMAP_COMPILE_NO_FLAGS).expect("the keymap still reads");
        let state = xkb::State::new(&keymap);
        for ((_, code), (c, _)) in base.keys.iter().zip(&meaning) {
            assert_eq!(state.key_get_utf8(Keycode::new(code + 8)), c.to_string(), "key {code}");
        }
        // The keys are the ones chosen, with places a program knows: F13 first.
        assert_eq!((base.keys[0].1, base.keys.len()), (183, SPARE));
        // `a` is still `a`, and a spare key given no meaning types nothing.
        assert_eq!(state.key_get_utf8(Keycode::new(30 + 8)), "a");
        assert_eq!(state.key_get_utf8(Keycode::new(base.keys[meaning.len()].1 + 8)), "");
    }
}
