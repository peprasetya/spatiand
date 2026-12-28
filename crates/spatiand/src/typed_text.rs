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
//! **A spare key that is on the real keyboard** -- an Apple keyboard's F13 to F19, a Japanese
//! keyboard's Yen and Ro -- is given its own meaning back the moment it is pressed
//! ([`real_key`]): the keymap is sent again with that key as it was, and the press then means
//! what it says on the key. Not on a clock: the owner, 2026-12-08, nothing done in the
//! background on a timer.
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
/// How many key events back [`character`] can be asked about: twice the presses and releases of
/// the longest text the room is given to type at once. That is the assistant's, a Wayland
/// message of at most 4096 bytes (`wayland-backend`'s `MAX_BYTES_OUT`), so at most 2048
/// characters with no key -- each at least two bytes -- and 4096 events. The room's own client
/// asks from another thread and may ask only once all of them are sent; with room for no more
/// than 128 characters it found the first ones forgotten and passed their spare keys on as F13
/// and the like (2026-12-09).
const REMEMBERED: usize = 2 * 2 * 2048;

#[derive(Default)]
struct Typing {
    /// The room's keymap as it was before anything was added, and where the added lines go.
    base: Option<Base>,
    /// What each spare key means now, and when it was last pressed: by the key's place in
    /// `Base::keys`, `None` for one that means what it always did.
    meaning: Vec<Option<(char, u64)>>,
    presses: u64,
    /// The serials of the last presses and releases of spare keys: the character, and whether
    /// it was the press.
    sent: std::collections::VecDeque<(u32, char, bool)>,
}

struct Base {
    text: String,
    /// The spare keys: their names in the keymap and their evdev codes.
    keys: Vec<(String, u32)>,
    /// What the keymap said of each spare key (its `key <FK13> { ... };`, or nothing), written
    /// back while the key means no character.
    own: Vec<String>,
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
    let mut own = Vec::new();
    for (name, _) in &keys {
        // `key <FK13> { [ XF86Tools ] };`, over however many lines.
        let Some(at) = text[symbols..].find(&format!("key {name}")).map(|at| symbols + at) else {
            own.push(String::new());
            continue;
        };
        let end = at + text[at..].find("};")? + 2;
        let line = text[..at].rfind('\n').map_or(at, |n| n + 1);
        let end = (end + 1).min(text.len());
        own.push(text[line..end].to_string());
        text.replace_range(line..end, "");
    }
    let end = text.rfind("};")?;
    let symbols_end = text[..end].rfind("};")?;
    (keys.len() >= 4 && symbols_end > symbols).then_some(Base { text, keys, own, symbols_end })
}

/// The keymap with each spare key meaning what `meaning` says, and those it says nothing of
/// what they always did.
fn keymap_with(base: &Base, meaning: &[Option<(char, u64)>]) -> String {
    let mut added = String::new();
    for (at, (name, _)) in base.keys.iter().enumerate() {
        match meaning.get(at).copied().flatten() {
            Some((c, _)) => added += &format!("    key {name} {{ [ U{:04X} ] }};\n", c as u32),
            None => {
                added += &base.own[at];
                if !base.own[at].is_empty() && !base.own[at].ends_with('\n') {
                    added.push('\n');
                }
            }
        }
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

/// Whether the program that has the keyboard has a text field in use that takes text
/// ([`commit`]).
pub fn takes_text<D: SeatHandler + 'static>(seat: &Seat<D>) -> bool {
    use smithay::wayland::text_input::TextInputSeat;
    let mut active = false;
    seat.text_input().with_active_text_input(|_, _| active = true);
    active
}

/// Whether the program that has the keyboard speaks `zwp_text_input_v3` at all.
fn speaks_text_input<D: SeatHandler + 'static>(seat: &Seat<D>) -> bool {
    use smithay::wayland::text_input::TextInputSeat;
    let mut speaks = false;
    seat.text_input().with_focused_text_input(|_, _| speaks = true);
    speaks
}

/// Type `text` into whatever has the keyboard: as text where the program takes text
/// ([`commit`]), else on spare keys, a character at a time. Whether it could be.
pub fn type_text<D: SeatHandler + 'static>(seat: &Seat<D>, data: &mut D, text: &str, time_ms: u32) -> bool {
    type_text_counted(seat, data, text, time_ms) == 0
}

/// [`type_text`], saying how many of the characters were not typed.
///
/// A program that speaks text input but has no field of it in use -- SpatiMesh with no field
/// focused, or one just given the keyboard that has not yet said which field it is in -- may be
/// one that carries what a key types in sixteen bits (Chromium), so a character above U+FFFF is
/// not typed to it on a key, where it would arrive as another character (U+1F602 as U+F602), and
/// is counted instead.
pub fn type_text_counted<D: SeatHandler + 'static>(seat: &Seat<D>, data: &mut D, text: &str, time_ms: u32) -> usize {
    if commit(seat, text) {
        return 0;
    }
    let mut skipped = 0;
    let wide_lost = speaks_text_input(seat);
    let text: String = text
        .chars()
        .filter(|&c| {
            let lost = wide_lost && u32::from(c) > 0xFFFF;
            skipped += usize::from(lost);
            !lost
        })
        .collect();
    let text = text.as_str();
    if text.is_empty() {
        return skipped;
    }
    let all = skipped + text.chars().filter(|c| !c.is_control()).count();
    let Some(keyboard) = seat.get_keyboard() else { return all };
    let keyboard = &keyboard;
    let mut typing = TYPING.lock().unwrap();
    if typing.base.is_none() {
        let keymap = keyboard.with_xkb_state(data, |context| {
            // SAFETY: the keymap is read into a string here and not kept.
            unsafe { context.xkb().lock().unwrap().keymap().get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1) }
        });
        typing.base = spare_keys(&keymap);
        if typing.base.is_none() {
            log::warn!("typed text: the room's keymap has no keys to spare; {} characters are not typed", text.chars().count());
        }
    }
    let Some(spare) = typing.base.as_ref().map(|base| base.keys.len()) else { return all };
    typing.meaning.resize(spare, None);
    let characters: Vec<char> = text.chars().filter(|c| !c.is_control()).collect();
    // As many at a time as there are spare keys for, should there ever be more different ones.
    for piece in characters.chunks(spare) {
        let mut changed = false;
        for &c in piece {
            typing.presses += 1;
            let now = typing.presses;
            if let Some(held) = typing.meaning.iter_mut().flatten().find(|(held, _)| *held == c) {
                held.1 = now;
            } else if let Some(free) = typing.meaning.iter().position(Option::is_none) {
                typing.meaning[free] = Some((c, now));
                changed = true;
            } else {
                // The key longest unpressed that this piece does not need.
                let oldest = (0..spare)
                    .filter_map(|at| typing.meaning[at].map(|(held, when)| (at, held, when)))
                    .filter(|(_, held, _)| !piece.contains(held))
                    .min_by_key(|(_, _, when)| *when);
                let Some((oldest, _, _)) = oldest else { continue };
                typing.meaning[oldest] = Some((c, now));
                changed = true;
            }
        }
        if changed {
            let keymap = keymap_with(typing.base.as_ref().unwrap(), &typing.meaning);
            if let Err(e) = keyboard.set_keymap_from_string(data, keymap) {
                log::warn!("typed text: the keymap with {} characters more in it was refused: {e}", piece.len());
                typing.meaning.clear();
                return all;
            }
        }
        for &c in piece {
            let Some(at) = typing.meaning.iter().position(|m| m.is_some_and(|(held, _)| held == c)) else {
                skipped += 1;
                continue;
            };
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
    skipped
}

/// A key pressed on a real keyboard, about to be passed on: if it is one of the spare keys and
/// stands for a typed character now, it is given its own meaning back first, so that F13 on an
/// Apple keyboard or Yen on a Japanese one types what it says and not the last emoji given it.
/// Called before the press is handed to the keyboard, by every path a real key takes.
pub fn real_key<D: SeatHandler + 'static>(seat: &Seat<D>, data: &mut D, evdev_code: u32, pressed: bool) {
    if !pressed || !KEYS.contains(&evdev_code) {
        return;
    }
    let Some(keyboard) = seat.get_keyboard() else { return };
    let mut typing = TYPING.lock().unwrap();
    let Some(at) = typing.base.as_ref().and_then(|base| base.keys.iter().position(|(_, code)| *code == evdev_code)) else { return };
    if typing.meaning.get(at).copied().flatten().is_none() {
        return;
    }
    typing.meaning[at] = None;
    let keymap = keymap_with(typing.base.as_ref().unwrap(), &typing.meaning);
    if let Err(e) = keyboard.set_keymap_from_string(data, keymap) {
        log::warn!("typed text: the keymap with key {evdev_code} as it was was refused: {e}");
    }
}

/// Whether a spare key stands for a typed character now. Such a key's code is never passed on
/// as a key (the room's own client, `crate::remote`): it means nothing there, or F13.
pub fn spare_in_use(evdev_code: u32) -> bool {
    let typing = TYPING.lock().unwrap();
    let Some(at) = typing.base.as_ref().and_then(|base| base.keys.iter().position(|(_, code)| *code == evdev_code)) else { return false };
    typing.meaning.get(at).copied().flatten().is_some()
}

/// What a key event of this serial stood for, if it was one of [`type_text`]'s: the character,
/// and whether this was its press (its release is to be passed on as nothing at all).
pub fn character(serial: u32) -> Option<(char, bool)> {
    TYPING.lock().unwrap().sent.iter().rev().find(|(s, _, _)| *s == serial).map(|&(_, c, pressed)| (c, pressed))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **On a Mac the keyboard layouts are the app's own** (mac/xkbcommon/out/xkb), which the app
    /// names at its start (`spatiand-mac`'s `mac::mod`) and a test does not: without this, both
    /// tests that need the default keymap failed there with no layout to read.
    fn layouts_here() {
        #[cfg(target_os = "macos")]
        {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| {
                if std::env::var_os("XKB_CONFIG_ROOT").is_none() {
                    std::env::set_var("XKB_CONFIG_ROOT", concat!(env!("CARGO_MANIFEST_DIR"), "/../../mac/xkbcommon/out/xkb"));
                }
            });
        }
    }

    fn default_keymap() -> String {
        layouts_here();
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
        // F13 is left as it was.
        let mut meaning: Vec<Option<(char, u64)>> = "\u{1F600}\u{1F1EE}\u{1F1E9}\u{200D}\u{FE0F}\u{E9}".chars().map(|c| Some((c, 0))).collect();
        meaning.insert(0, None);
        let text = keymap_with(&base, &meaning);
        // Read as a client reads it: with no folders of layouts to look anything up in.
        let context = xkb::Context::new(xkb::CONTEXT_NO_DEFAULT_INCLUDES);
        let keymap = xkb::Keymap::new_from_string(&context, text, xkb::KEYMAP_FORMAT_TEXT_V1, xkb::KEYMAP_COMPILE_NO_FLAGS).expect("the keymap still reads");
        let state = xkb::State::new(&keymap);
        let own = xkb::State::new(&xkb::Keymap::new_from_string(&context, default_keymap(), xkb::KEYMAP_FORMAT_TEXT_V1, xkb::KEYMAP_COMPILE_NO_FLAGS).unwrap());
        for (at, (_, code)) in base.keys.iter().enumerate() {
            let key = Keycode::new(code + 8);
            match meaning.get(at).copied().flatten() {
                Some((c, _)) => assert_eq!(state.key_get_utf8(key), c.to_string(), "key {code}"),
                // A spare key given no character means what it always did.
                None => assert_eq!(state.key_get_one_sym(key), own.key_get_one_sym(key), "key {code}"),
            }
        }
        // The keys are the ones chosen, with places a program knows: F13 first.
        assert_eq!((base.keys[0].1, base.keys.len()), (183, SPARE));
        // `a` is still `a`; and F13, given no character, is F13's own (XF86Tools), not nothing.
        assert_eq!(state.key_get_utf8(Keycode::new(30 + 8)), "a");
        assert_ne!(state.key_get_one_sym(Keycode::new(183 + 8)), xkb::Keysym::NoSymbol);
    }

    /// A seat of a room with nothing connected: enough for the keyboard and the text input.
    struct Room {
        seats: smithay::input::SeatState<Room>,
    }

    impl SeatHandler for Room {
        type KeyboardFocus = smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
        type PointerFocus = smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
        type TouchFocus = smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
        fn seat_state(&mut self) -> &mut smithay::input::SeatState<Room> {
            &mut self.seats
        }
    }

    fn room() -> (Room, Seat<Room>) {
        layouts_here();
        let mut seats = smithay::input::SeatState::new();
        let mut seat = seats.new_seat("test");
        seat.add_keyboard(Default::default(), 200, 25).expect("a keyboard on the default keymap");
        (Room { seats }, seat)
    }

    fn sym_of(seat: &Seat<Room>, room: &mut Room, evdev: u32) -> xkb::Keysym {
        seat.get_keyboard().unwrap().with_xkb_state(room, |context| {
            // SAFETY: the state is only read, here, and not kept.
            unsafe { context.xkb().lock().unwrap().state().key_get_one_sym(Keycode::new(evdev + 8)) }
        })
    }

    // The typing's state is the process's, as it is the room's: the tests that type are one test,
    // so that no other changes it between their steps.
    #[test]
    fn typing_keeps_the_locks_remembers_every_key_and_gives_a_real_key_back() {
        let (mut room, seat) = room();
        let keyboard = seat.get_keyboard().unwrap();
        let press = |room: &mut Room, evdev: u32| {
            for state in [KeyState::Pressed, KeyState::Released] {
                real_key(&seat, room, evdev, state == KeyState::Pressed);
                keyboard.input::<(), _>(room, Keycode::new(evdev + 8), state, SERIAL_COUNTER.next_serial(), 0, |_, _, _| FilterResult::Forward);
            }
        };

        // Caps Lock on, then an emoji typed, which sends a new keymap: Caps Lock stays on
        // (third_party/smithay's patch 0005).
        press(&mut room, 58);
        assert!(keyboard.modifier_state().caps_lock);
        assert!(type_text(&seat, &mut room, "\u{1F602}", 0));
        assert!(keyboard.modifier_state().caps_lock, "Caps Lock stayed on across the keymap change");
        press(&mut room, 58);
        assert!(!keyboard.modifier_state().caps_lock);

        // Every key event of the longest text the room is given is still known by its serial
        // once all of it is typed: here 2048 characters with no key, of more than 22 kinds. (The
        // serials are the process's: a room of another test's takes some in between, so that
        // these events are told by being remembered, not by coming one after the other.)
        let first = u32::from(SERIAL_COUNTER.next_serial());
        let text: String = (0..2048u32).map(|i| char::from_u32(0x4E00 + i % 40).unwrap()).collect();
        assert_eq!(type_text_counted(&seat, &mut room, &text, 0), 0);
        let sent: Vec<(u32, char, bool)> = TYPING.lock().unwrap().sent.iter().copied().filter(|(serial, ..)| *serial > first).collect();
        let typed: Vec<(char, bool)> = text.chars().flat_map(|c| [(c, true), (c, false)]).collect();
        assert_eq!(sent.iter().map(|&(_, c, pressed)| (c, pressed)).collect::<Vec<_>>(), typed, "every press and release is remembered");
        for &(serial, c, pressed) in [&sent[0], &sent[1], &sent[sent.len() - 1]] {
            assert_eq!(character(serial), Some((c, pressed)));
        }

        // F13, a spare key, now types one of those characters; pressed on a real keyboard it is
        // given back its own meaning first, and is no longer one not to pass on.
        assert!(spare_in_use(183));
        let own = {
            let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
            let keymap = xkb::Keymap::new_from_names(&context, "", "", "", "", None, xkb::KEYMAP_COMPILE_NO_FLAGS).unwrap();
            xkb::State::new(&keymap).key_get_one_sym(Keycode::new(183 + 8))
        };
        assert_ne!(sym_of(&seat, &mut room, 183), own);
        press(&mut room, 183);
        assert_eq!(sym_of(&seat, &mut room, 183), own, "F13 means F13's own again");
        assert!(!spare_in_use(183));
        // A key that is not spare, and a release, change nothing.
        assert!(!spare_in_use(30));

        // With no program that speaks text input in front, an emoji is typed on a key.
        assert_eq!(type_text_counted(&seat, &mut room, "\u{1F600}\u{4E00}", 0), 0);
    }
}
