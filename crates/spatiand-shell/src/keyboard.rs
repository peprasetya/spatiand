//! An on-screen keyboard: the layout, the latching modifiers, and the hit-testing.
//!
//! Opening an application you cannot type into is most of the way to useless, and there is no
//! physical keyboard in a spatial session. This module owns the shape of the thing and what a
//! point on it means; drawing it and delivering the keystrokes belong to the compositor.
//!
//! ## Why a uniform grid and not a staggered one
//!
//! A staggered QWERTY has keys at fractional offsets, which means hit-testing has to know each
//! row's indent. Pointing at it with a head-anchored ray at two metres, where a key is about a
//! degree across, that precision buys nothing — what matters is that every key is the same
//! height and that the columns are predictable. So the rows are aligned and widths are whole
//! numbers of a small unit.
//!
//! Widths are in **quarter-keys**: an ordinary letter is [`UNIT`] = 4, so a 1.5-wide tab is 6
//! and a 2.25-wide enter is 9. Integers rather than floats because every row has to add up to
//! exactly [`ROW_UNITS`], and that is an equality worth being able to assert.
//!
//! ## The strip above the keys
//!
//! The face is not only rows of keys: a strip along the top carries the sound toggle at its
//! left end and the dictation key at its right ([`MIC_KEY`]). It is part of the face rather
//! than of the resize border because it has to be *hittable* — see [`CHROME_UNITS`] — and
//! part of the face rather than a thing beside it because the face is rasterised as one image
//! and hit-tested in one coordinate system, and splitting either of those is how a control
//! comes to be drawn in one place and pressed in another.
//!
//! Codes are **evdev** keycodes, the same numbers `/usr/include/linux/input-event-codes.h`
//! uses. Wayland wants them offset by 8; that offset is applied where the event is sent rather
//! than baked in here, so this table can be read against the header directly.

/// What pressing a key does besides typing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Sends its code.
    Normal,
    /// Latches a modifier instead of sending anything.
    Modifier(Modifier),
    /// Starts and stops dictation: what is said is typed (`docs/ai-integrations.md`). Sends
    /// nothing itself.
    Dictate,
    /// Turns the keys into the emoji and back ([`EMOJI_KEY`] in the strip, `abc` among the emoji).
    EmojiToggle,
    /// An emoji: typed as the text it is ([`Keyboard::text_of`]), since no key code stands for one.
    Emoji,
    /// A tab above the emoji: 0 the ones used most, then Unicode's groups in its order.
    EmojiGroup(u8),
    /// The emoji before these (false) or after them (true).
    EmojiTurn(bool),
}

/// Where dictation is, for the mic key to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Dictating {
    #[default]
    Off,
    /// The microphone is open.
    Listening,
    /// Stopped, and what was said last is still being written.
    Finishing,
}

/// The modifiers this keyboard can hold.
///
/// Ctrl and Alt earn their place: `Ctrl+L` is how you reach a browser's address bar, and
/// without them the keyboard can type into a page but cannot drive the application around it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modifier {
    Shift,
    Ctrl,
    Alt,
}

/// One key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    /// What to draw when shift is not latched.
    pub label: &'static str,
    /// What to draw when it is.
    pub shifted: &'static str,
    /// evdev keycode.
    pub code: u32,
    /// Width in quarter-keys. An ordinary key is [`UNIT`].
    pub width: u8,
    pub role: Role,
}

impl Key {
    /// What this key shows, given whether shift is latched.
    ///
    /// One definition, because two places need it: the keyboard itself, for the baked face, and
    /// the renderer, for redrawing a raised key's legend on top of it. A second copy of this
    /// would drift, and the symptom would be a key that changes what it says when you point at
    /// it — which reads as the wrong key being under the pointer.
    pub fn face(&self, shift: bool) -> &'static str {
        if shift {
            self.shifted
        } else {
            self.label
        }
    }
}

/// Width of an ordinary key, in the units [`Key::width`] is expressed in.
pub const UNIT: u8 = 4;

/// Every row is exactly this many units wide, so the columns line up and the face is a
/// rectangle rather than a ragged stack.
pub const ROW_UNITS: u16 = 60;

const fn key(label: &'static str, shifted: &'static str, code: u32) -> Key {
    Key {
        label,
        shifted,
        code,
        width: UNIT,
        role: Role::Normal,
    }
}

const fn wide(label: &'static str, code: u32, width: u8) -> Key {
    Key {
        label,
        shifted: label,
        code,
        width,
        role: Role::Normal,
    }
}

const fn modifier(label: &'static str, code: u32, width: u8, which: Modifier) -> Key {
    Key {
        label,
        shifted: label,
        code,
        width,
        role: Role::Modifier(which),
    }
}

/// evdev codes used below, named so the table can be checked against the kernel header.
pub const KEY_ESC: u32 = 1;
pub const KEY_BACKSPACE: u32 = 14;
pub const KEY_TAB: u32 = 15;
pub const KEY_ENTER: u32 = 28;
pub const KEY_LEFTCTRL: u32 = 29;
pub const KEY_LEFTSHIFT: u32 = 42;
pub const KEY_RIGHTSHIFT: u32 = 54;
pub const KEY_LEFTALT: u32 = 56;
pub const KEY_RIGHTALT: u32 = 100;
pub const KEY_SPACE: u32 = 57;
/// The mic key's code: evdev's own "voice command" key. It is never sent -- the key is
/// dictation's -- but it is what keys are told apart by, here and in the caps' cache.
pub const KEY_VOICECOMMAND: u32 = 0x246;

/// The microphone on the mic key: U+1F3A4. Not taken from a font: the room's text renderer
/// draws it, because the Beam Pro's fonts have it only as an emoji it cannot paint and a
/// Mac's as a coloured picture (`spatiand_render::symbols`).
pub const MIC: &str = "\u{1F3A4}";

/// The dictation key. In the strip above the rows, at its right end ([`mic_rect`]), rather
/// than in a row: the owner asked for it at the top right, where it is quicker to reach
/// (2026-11-09). It is a key like any other to everything that presses, lights and raises
/// keys -- [`layout`] and [`Keyboard::key_at`] both have it -- so nothing that handles a
/// [`Role::Dictate`] key had to learn where it went.
pub const MIC_KEY: Key = Key {
    label: MIC,
    shifted: MIC,
    code: KEY_VOICECOMMAND,
    width: TOGGLE_UNITS as u8,
    role: Role::Dictate,
};

/// The emoji key: in the strip beside the mic key, to its left (the owner, 2026-12-08: "the
/// area use the keyboard, so may be add button at the side of dictation button"). Its face is an
/// emoji of the machine's own, as every emoji on the keyboard is.
pub const EMOJI_KEY: Key = Key {
    label: "\u{1F600}",
    shifted: "\u{1F600}",
    code: EMOJI_CODES - 1,
    width: TOGGLE_UNITS as u8,
    role: Role::EmojiToggle,
};

/// The codes the emoji's own keys are told apart by, none of them a key code that is ever sent:
/// each emoji's is this plus its place in [`EMOJI`](crate::emoji_table::EMOJI), and the tabs and
/// the bottom row's keys are below it.
pub const EMOJI_CODES: u32 = 0x1_0000;

/// How many emoji a row holds, and how many rows of them: each the size of a letter's key.
pub const EMOJI_ACROSS: usize = (ROW_UNITS / UNIT as u16) as usize;
pub const EMOJI_ROWS: usize = 3;
const EMOJI_SHOWN: usize = EMOJI_ACROSS * EMOJI_ROWS;
/// How many emoji the "used most" tab keeps: what it shows at once.
const FREQUENT: usize = EMOJI_SHOWN;
/// What every other emoji's count is worth after one more is typed: one used daily a month ago
/// gives way to what is used now.
const FADE: f32 = 0.97;

/// Every emoji as a key.
pub static EMOJI_KEYS: [Key; crate::emoji_table::EMOJI.len()] = {
    let mut keys = [key("", "", 0); crate::emoji_table::EMOJI.len()];
    let mut at = 0;
    while at < keys.len() {
        keys[at] = Key {
            label: crate::emoji_table::EMOJI[at],
            shifted: crate::emoji_table::EMOJI[at],
            code: EMOJI_CODES + at as u32,
            width: UNIT,
            role: Role::Emoji,
        };
        at += 1;
    }
    keys
};

const fn tab(label: &'static str, group: u8) -> Key {
    Key { label, shifted: label, code: EMOJI_CODES - 0x100 + group as u32, width: 6, role: Role::EmojiGroup(group) }
}

/// The tabs above the emoji: a clock for the ones used most, then one emoji of each of
/// Unicode's groups. Each a single character every emoji font has had from the first.
pub static EMOJI_TABS: [Key; 10] = [
    tab("\u{1F552}", 0),
    tab("\u{1F600}", 1),
    tab("\u{1F44B}", 2),
    tab("\u{1F43B}", 3),
    tab("\u{1F354}", 4),
    tab("\u{1F697}", 5),
    tab("\u{26BD}", 6),
    tab("\u{1F4A1}", 7),
    tab("\u{1F523}", 8),
    tab("\u{1F3C1}", 9),
];

/// The row under the emoji: back to the letters, the emoji before and after, and the keys that
/// are wanted between emoji without going back for them.
pub static EMOJI_BOTTOM: [Key; 6] = [
    Key { label: "abc", shifted: "abc", code: EMOJI_CODES - 2, width: 8, role: Role::EmojiToggle },
    Key { label: "←", shifted: "←", code: EMOJI_CODES - 4, width: 6, role: Role::EmojiTurn(false) },
    wide("space", KEY_SPACE, 24),
    Key { label: "→", shifted: "→", code: EMOJI_CODES - 3, width: 6, role: Role::EmojiTurn(true) },
    wide("back", KEY_BACKSPACE, 8),
    wide("enter", KEY_ENTER, 8),
];

/// Which emoji are on show: a tab ([`Role::EmojiGroup`]) and how many screens into it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmojiPage {
    pub group: usize,
    pub page: usize,
}

/// The rows, top to bottom.
pub const ROWS: &[&[Key]] = &[
    &[
        key("`", "~", 41),
        key("1", "!", 2),
        key("2", "@", 3),
        key("3", "#", 4),
        key("4", "$", 5),
        key("5", "%", 6),
        key("6", "^", 7),
        key("7", "&", 8),
        key("8", "*", 9),
        key("9", "(", 10),
        key("0", ")", 11),
        key("-", "_", 12),
        key("=", "+", 13),
        wide("back", KEY_BACKSPACE, 8),
    ],
    &[
        wide("tab", KEY_TAB, 6),
        key("q", "Q", 16),
        key("w", "W", 17),
        key("e", "E", 18),
        key("r", "R", 19),
        key("t", "T", 20),
        key("y", "Y", 21),
        key("u", "U", 22),
        key("i", "I", 23),
        key("o", "O", 24),
        key("p", "P", 25),
        key("[", "{", 26),
        key("]", "}", 27),
        Key { label: "\\", shifted: "|", code: 43, width: 6, role: Role::Normal },
    ],
    &[
        wide("esc", KEY_ESC, 7),
        key("a", "A", 30),
        key("s", "S", 31),
        key("d", "D", 32),
        key("f", "F", 33),
        key("g", "G", 34),
        key("h", "H", 35),
        key("j", "J", 36),
        key("k", "K", 37),
        key("l", "L", 38),
        key(";", ":", 39),
        key("'", "\"", 40),
        wide("enter", KEY_ENTER, 9),
    ],
    &[
        modifier("shift", KEY_LEFTSHIFT, 11, Modifier::Shift),
        key("z", "Z", 44),
        key("x", "X", 45),
        key("c", "C", 46),
        key("v", "V", 47),
        key("b", "B", 48),
        key("n", "N", 49),
        key("m", "M", 50),
        key(",", "<", 51),
        key(".", ">", 52),
        key("/", "?", 53),
        modifier("shift", KEY_RIGHTSHIFT, 9, Modifier::Shift),
    ],
    &[
        modifier("ctrl", KEY_LEFTCTRL, 6, Modifier::Ctrl),
        modifier("alt", KEY_LEFTALT, 6, Modifier::Alt),
        // With the room the mic key had beside it, which moved up into the strip.
        wide("space", KEY_SPACE, 32),
        wide("←", 105, 4),
        wide("↑", 103, 4),
        wide("↓", 108, 4),
        wide("→", 106, 4),
    ],
];

/// How thick the resize border is, as a fraction of the **face's** height.
///
/// Deliberately thinner than a window's frame, which is 10% of its content. A window is
/// furniture you arrange; the keyboard is a tool you point at, and a border heavy enough to
/// look like a window's would compete with the keys for both attention and aim. At roughly 5%
/// of a face about 9° tall this still lands near half a degree, which is grabbable because the
/// border runs the whole way round rather than being a small target.
pub const BORDER_FRACTION: f64 = 0.055;

/// The smallest and largest the buddy may drag the keyboard, as a multiple of its natural
/// size. Not unbounded: dragged to nothing it takes its own resize border with it, and there
/// is then no way to get it back.
pub const MIN_SCALE: f32 = 0.6;
pub const MAX_SCALE: f32 = 1.9;

/// A key's cell on the face, in the face's own 0..1 coordinates.
///
/// The cell, not the drawn keycap: the keycap is inset inside it so the keys have gaps between
/// them, while the cells tile the face exactly. Hit-testing against the cells rather than the
/// caps is what stops there being dead strips between keys that read as a missed click.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KeyRect {
    pub u: f64,
    pub v: f64,
    pub half_u: f64,
    pub half_v: f64,
}

impl KeyRect {
    /// Whether a point in the same coordinates falls inside the cell.
    pub fn contains(&self, u: f64, v: f64) -> bool {
        (u - self.u).abs() <= self.half_u && (v - self.v).abs() <= self.half_v
    }
}

/// Height of the strip above the keys, in the quarter-keys [`Key::width`] uses.
///
/// The strip carries the sound toggle, and its height is the whole reason that toggle is
/// hittable. Putting the control in the resize border would have cost no room at all, but the
/// border is about half a degree tall at the size the keyboard is really drawn — it works as a
/// grab handle only because it runs the whole way round, and a small button inside it would be
/// a target nobody could hit with a head-anchored ray. Three quarters of a key row is a little
/// over a degree, the same order as a key, and costs the keyboard 15% of its height rather
/// than the 20% a full row would.
pub const CHROME_UNITS: u16 = 3;

/// Width of the sound toggle, in quarter-keys: one and a half ordinary keys. The mic key at
/// the strip's other end is the same size, so the two read as a pair.
pub const TOGGLE_UNITS: u16 = 6;

fn face_units() -> f64 {
    // Rows are as tall as an ordinary key is wide, so the key cells are square.
    ROWS.len() as f64 * UNIT as f64 + CHROME_UNITS as f64
}

/// How much of the face's height the chrome strip takes.
pub fn chrome_fraction() -> f64 {
    CHROME_UNITS as f64 / face_units()
}

/// Aspect ratio of the face — width over height.
///
/// The face is the strip *and* the keys: they are rasterised as one image and hit-tested in
/// one set of coordinates, so that a toggle drawn in one place and pressed in another is not a
/// thing that can happen.
pub fn face_aspect() -> f64 {
    ROW_UNITS as f64 / face_units()
}

/// Where the sound toggle sits, in the face's own 0..1 coordinates.
///
/// Flush with the face's **left** edge, which is a choice about what a near miss costs rather
/// than about symmetry. The right end sits directly above `back`, and backspace is the key a
/// keyboard you have to aim at gets pressed over and over — overshooting it by a third of a
/// row would mute the session. Above the left end is the backtick, which is the least-pressed
/// key on the board.
pub fn toggle_rect() -> KeyRect {
    let w = TOGGLE_UNITS as f64 / ROW_UNITS as f64;
    let h = chrome_fraction();
    KeyRect {
        u: w * 0.5,
        v: h * 0.5,
        half_u: w * 0.5,
        half_v: h * 0.5,
    }
}

/// Where the mic key sits, in the face's own 0..1 coordinates: the strip's right end, the
/// toggle's mirror image.
///
/// That puts it over `back`, the end [`toggle_rect`] stayed away from because overshooting
/// backspace there would silence the session without a word. Overshooting it here opens the
/// microphone, which says so -- the key lights, and the room listens out loud -- and the same
/// press closes it again.
pub fn mic_rect() -> KeyRect {
    let w = MIC_KEY.width as f64 / ROW_UNITS as f64;
    let h = chrome_fraction();
    KeyRect {
        u: 1.0 - w * 0.5,
        v: h * 0.5,
        half_u: w * 0.5,
        half_v: h * 0.5,
    }
}

/// Aspect ratio of the whole plate, border included.
pub fn outer_aspect() -> f64 {
    let face_h = 1.0;
    let face_w = face_aspect();
    let border = face_h * BORDER_FRACTION;
    (face_w + border * 2.0) / (face_h + border * 2.0)
}

/// The face's size as a fraction of the plate's, as `(width, height)`.
///
/// The one place the border's thickness turns into a coordinate change. Both the hit test and
/// the drawing go through this, so a border drawn at one thickness and aimed at another is not
/// a thing that can happen.
pub fn face_fraction() -> (f64, f64) {
    let face_w = face_aspect();
    let border = BORDER_FRACTION;
    (face_w / (face_w + border * 2.0), 1.0 / (1.0 + border * 2.0))
}

/// Where the emoji key sits: beside the mic key, to its left.
pub fn emoji_rect() -> KeyRect {
    let mic = mic_rect();
    let w = EMOJI_KEY.width as f64 / ROW_UNITS as f64;
    KeyRect { u: mic.u - mic.half_u - w * 0.5, v: mic.v, half_u: w * 0.5, half_v: mic.half_v }
}

/// One row's keys with their cells: `row` of `rows`, under the strip.
fn row_cells(keys: impl Iterator<Item = &'static Key>, row: usize, out: &mut Vec<(&'static Key, KeyRect)>) {
    let top = chrome_fraction();
    let row_h = (1.0 - top) / ROWS.len() as f64;
    let mut x = 0.0f64;
    for k in keys {
        let w = k.width as f64 / ROW_UNITS as f64;
        out.push((k, KeyRect { u: x + w * 0.5, v: top + (row as f64 + 0.5) * row_h, half_u: w * 0.5, half_v: row_h * 0.5 }));
        x += w;
    }
}

/// Every key of the letters with the cell it occupies: the rows', then the strip's mic. What the
/// Deck's own panel shows, which has no emoji; the room's keyboard is [`Keyboard::layout`].
pub fn layout() -> Vec<(&'static Key, KeyRect)> {
    let rows = ROWS.len() as f64;
    let total = ROW_UNITS as f64;
    let top = chrome_fraction();
    let row_h = (1.0 - top) / rows;
    let mut out = Vec::new();
    for (row_index, row) in ROWS.iter().enumerate() {
        let mut x = 0.0f64;
        for k in row.iter() {
            let w = k.width as f64 / total;
            out.push((
                k,
                KeyRect {
                    u: x + w * 0.5,
                    v: top + (row_index as f64 + 0.5) * row_h,
                    half_u: w * 0.5,
                    half_v: row_h * 0.5,
                },
            ));
            x += w;
        }
    }
    out.push((&MIC_KEY, mic_rect()));
    out
}

/// What a point on the plate is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Key(&'static Key),
    /// The speaker in the strip above the keys. Turns the click on and off.
    SoundToggle,
    /// The frame. Grab to resize.
    Border,
}

/// One keystroke to deliver, with whatever modifiers were latched when it was pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stroke {
    pub code: u32,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

/// The keyboard's state.
#[derive(Debug, Clone)]
pub struct Keyboard {
    pub open: bool,
    /// Modifiers **latch** rather than being held: there is one pointer and it cannot press two
    /// keys at once, so a shift you have to hold would make a capital letter impossible.
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    /// How much the buddy has grown or shrunk it, as a multiple of its natural size.
    pub scale: f32,
    /// Whether pressing a key should make a sound.
    ///
    /// The shell has no idea how to make one — it only carries the choice, because both
    /// keyboards share this one state. Two copies would let the click be on in the world and
    /// off on the panel, which is the same class of bug as a shift that latches in one place
    /// and not the other.
    ///
    /// On by default. Neither keyboard has any travel, so without a sound the only thing
    /// confirming a press is the cap coming up under the pointer — which the panel does not
    /// even draw, and which you are not looking at while typing anyway.
    pub click: bool,
    /// Dictation, as the mic key shows it. The compositor's to set: the keyboard only draws it.
    pub dictating: Dictating,
    /// Whether there is an emoji key. Not on the Deck's own panel, which draws the letters alone.
    pub emoji_key: bool,
    /// The emoji on show in place of the letters, if they are.
    pub emoji: Option<EmojiPage>,
    /// Which emoji this machine's own font draws, by group, as places in
    /// [`EMOJI`](crate::emoji_table::EMOJI): asked once, by whoever draws the keyboard, the first
    /// time the emoji are shown ([`Keyboard::emoji_drawn`]). Until then, all of them.
    pub drawable: std::sync::OnceLock<Vec<Vec<u16>>>,
    /// The emoji typed most, with how much each counts, the most first. Kept between sessions
    /// by the compositor ([`Keyboard::frequent`], [`Keyboard::set_frequent`]).
    pub frequent_counts: Vec<(u16, f32)>,
    /// What the "used most" tab shows: as it was when the tab was last come to, so that the
    /// emoji do not change places under the pointer as they are typed.
    pub frequent_shown: Vec<u16>,
    /// Counts every change to what the emoji keys show, for whoever keeps a picture of the face.
    pub emoji_stamp: u32,
}

impl Default for Keyboard {
    fn default() -> Self {
        Self {
            open: false,
            shift: false,
            ctrl: false,
            alt: false,
            scale: 1.0,
            click: true,
            dictating: Dictating::Off,
            emoji_key: true,
            emoji: None,
            drawable: std::sync::OnceLock::new(),
            frequent_counts: Vec::new(),
            frequent_shown: Vec::new(),
            emoji_stamp: 0,
        }
    }
}

impl Keyboard {
    /// Every key now on the face with the cell it occupies: the letters or the emoji, then the
    /// strip's keys.
    pub fn layout(&self) -> Vec<(&'static Key, KeyRect)> {
        let mut out = match self.emoji {
            None => {
                let mut out = layout();
                out.pop();
                out
            }
            Some(at) => {
                let mut out = Vec::new();
                row_cells(EMOJI_TABS.iter(), 0, &mut out);
                let shown = self.emoji_in(at.group);
                for row in 0..EMOJI_ROWS {
                    let from = at.page * EMOJI_SHOWN + row * EMOJI_ACROSS;
                    row_cells(shown.iter().skip(from).take(EMOJI_ACROSS).map(|&e| &EMOJI_KEYS[e as usize]), 1 + row, &mut out);
                }
                row_cells(EMOJI_BOTTOM.iter(), 1 + EMOJI_ROWS, &mut out);
                out
            }
        };
        if self.emoji_key {
            out.push((&EMOJI_KEY, emoji_rect()));
        }
        out.push((&MIC_KEY, mic_rect()));
        out
    }

    /// The emoji a tab holds, as places in [`EMOJI`](crate::emoji_table::EMOJI): the ones used
    /// most, or one of Unicode's groups -- those of them this machine draws.
    pub fn emoji_in(&self, group: usize) -> Vec<u16> {
        if group == 0 {
            return self.frequent_shown.clone();
        }
        match self.drawable.get() {
            Some(drawable) => drawable.get(group - 1).cloned().unwrap_or_default(),
            None => crate::emoji_table::GROUPS.get(group - 1).map(|&(_, from, to)| (from as u16..to as u16).collect()).unwrap_or_default(),
        }
    }

    /// Say which emoji this machine draws, once: `draws` is asked of each. Whoever draws the
    /// keyboard calls this before the emoji are first drawn; the shell has no fonts of its own.
    pub fn emoji_drawn(&self, mut draws: impl FnMut(&str) -> bool) {
        self.drawable.get_or_init(|| {
            crate::emoji_table::GROUPS
                .iter()
                .map(|&(_, from, to)| (from..to).filter(|&at| draws(crate::emoji_table::EMOJI[at])).map(|at| at as u16).collect())
                .collect()
        });
    }

    fn draws(&self, emoji: u16) -> bool {
        self.drawable.get().is_none_or(|groups| groups.iter().any(|g| g.binary_search(&emoji).is_ok()))
    }

    fn show_frequent(&mut self) {
        let shown: Vec<u16> = self.frequent_counts.iter().map(|&(e, _)| e).filter(|&e| self.draws(e)).take(FREQUENT).collect();
        self.frequent_shown = shown;
    }

    /// The emoji typed most, the most first, each with how much it counts: for keeping.
    pub fn frequent(&self) -> Vec<(String, f32)> {
        self.frequent_counts.iter().map(|&(e, count)| (crate::emoji_table::EMOJI[e as usize].to_string(), count)).collect()
    }

    /// The emoji typed most, as kept from a session before. What is no longer an emoji offered
    /// is let go of.
    pub fn set_frequent(&mut self, kept: &[(String, f32)]) {
        self.frequent_counts = kept
            .iter()
            .filter_map(|(emoji, count)| Some((crate::emoji_table::EMOJI.iter().position(|e| e == emoji)? as u16, *count)))
            .filter(|(_, count)| count.is_finite() && *count > 0.0)
            .collect();
        self.frequent_counts.sort_by(|a, b| b.1.total_cmp(&a.1));
        // One kept twice over is that emoji once, as often as it was used most.
        let mut seen = std::collections::HashSet::new();
        self.frequent_counts.retain(|(emoji, _)| seen.insert(*emoji));
        self.show_frequent();
        self.emoji_stamp = self.emoji_stamp.wrapping_add(1);
    }

    fn used(&mut self, emoji: u16) {
        for (_, count) in &mut self.frequent_counts {
            *count *= FADE;
        }
        match self.frequent_counts.iter_mut().find(|(e, _)| *e == emoji) {
            Some((_, count)) => *count += 1.0,
            None => self.frequent_counts.push((emoji, 1.0)),
        }
        self.frequent_counts.sort_by(|a, b| b.1.total_cmp(&a.1));
        // Twice what is shown is kept, so that one just out of sight can come back.
        self.frequent_counts.truncate(FREQUENT * 2);
    }

    /// How many screens of emoji a tab has; one at least, though it be empty.
    fn emoji_pages(&self, group: usize) -> usize {
        self.emoji_in(group).len().div_ceil(EMOJI_SHOWN).max(1)
    }

    /// The text a key types that no key code stands for: an emoji's own. `None` for every other key.
    pub fn text_of(&self, k: &Key) -> Option<&'static str> {
        (k.role == Role::Emoji).then_some(k.label)
    }

    /// Which key is at a point on the **face**, in 0..1 face coordinates.
    pub fn key_at(&self, u: f64, v: f64) -> Option<&'static Key> {
        if !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) {
            return None;
        }
        // The strip above the keys has two keys, the emoji key and the mic at its right end.
        // The rest of it is not a key, which is why `target_at` asks about the toggle before
        // it asks about this.
        let top = chrome_fraction();
        if v < top {
            if self.emoji_key && emoji_rect().contains(u, v) {
                return Some(&EMOJI_KEY);
            }
            return mic_rect().contains(u, v).then_some(&MIC_KEY);
        }
        if self.emoji.is_some() {
            // Where a screen of emoji ends short of its rows there is no key.
            return self.layout().into_iter().find(|(_, cell)| cell.contains(u, v)).map(|(k, _)| k);
        }
        let v = (v - top) / (1.0 - top);
        let rows = ROWS.len();
        let row_index = ((v * rows as f64) as usize).min(rows - 1);
        let row = ROWS.get(row_index)?;
        let total = ROW_UNITS as f64;
        let mut x = 0.0;
        for k in row.iter() {
            x += k.width as f64 / total;
            if u < x {
                return Some(k);
            }
        }
        row.last()
    }

    /// What is at a point on the **plate**, border included, in 0..1 plate coordinates.
    pub fn target_at(&self, u: f64, v: f64) -> Option<Target> {
        if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
            return None;
        }
        let (fw, fh) = face_fraction();
        let fu = (u - (1.0 - fw) * 0.5) / fw;
        let fv = (v - (1.0 - fh) * 0.5) / fh;
        if toggle_rect().contains(fu, fv) {
            return Some(Target::SoundToggle);
        }
        match self.key_at(fu, fv) {
            Some(k) => Some(Target::Key(k)),
            None => Some(Target::Border),
        }
    }

    /// Press a key. Returns the keystroke to send, or `None` if it only latched a modifier.
    pub fn press(&mut self, k: &Key) -> Option<Stroke> {
        match k.role {
            Role::Modifier(m) => {
                let flag = match m {
                    Modifier::Shift => &mut self.shift,
                    Modifier::Ctrl => &mut self.ctrl,
                    Modifier::Alt => &mut self.alt,
                };
                *flag = !*flag;
                None
            }
            Role::Normal => Some(Stroke {
                code: k.code,
                shift: self.shift,
                ctrl: self.ctrl,
                alt: self.alt,
            }),
            Role::Dictate => None,
            Role::EmojiToggle => {
                self.emoji = match self.emoji {
                    Some(_) => None,
                    None => {
                        // A latch is the letters': not carried into the emoji and back out.
                        (self.shift, self.ctrl, self.alt) = (false, false, false);
                        self.show_frequent();
                        // The ones used most first, once there are any.
                        Some(EmojiPage { group: if self.frequent_shown.is_empty() { 1 } else { 0 }, page: 0 })
                    }
                };
                self.emoji_stamp = self.emoji_stamp.wrapping_add(1);
                None
            }
            Role::EmojiGroup(group) => {
                if group == 0 {
                    self.show_frequent();
                }
                self.emoji = Some(EmojiPage { group: group as usize, page: 0 });
                self.emoji_stamp = self.emoji_stamp.wrapping_add(1);
                None
            }
            Role::EmojiTurn(on) => {
                if let Some(at) = self.emoji {
                    let groups = EMOJI_TABS.len();
                    // Past a tab's last screen is the next tab's first, and back likewise.
                    let next = if on && at.page + 1 < self.emoji_pages(at.group) {
                        EmojiPage { group: at.group, page: at.page + 1 }
                    } else if on {
                        EmojiPage { group: (at.group + 1) % groups, page: 0 }
                    } else if at.page > 0 {
                        EmojiPage { group: at.group, page: at.page - 1 }
                    } else {
                        let group = (at.group + groups - 1) % groups;
                        if group == 0 {
                            self.show_frequent();
                        }
                        EmojiPage { group, page: self.emoji_pages(group) - 1 }
                    };
                    if next.group == 0 && at.group != 0 {
                        self.show_frequent();
                    }
                    self.emoji = Some(next);
                    self.emoji_stamp = self.emoji_stamp.wrapping_add(1);
                }
                None
            }
            Role::Emoji => {
                self.used((k.code - EMOJI_CODES) as u16);
                None
            }
        }
    }

    /// Called after a key has been sent, to drop the one-shot latches.
    pub fn after_press(&mut self, k: &Key) {
        if k.role == Role::Normal {
            self.shift = false;
            self.ctrl = false;
            self.alt = false;
        }
    }

    /// Whether a modifier key is currently lit.
    pub fn is_latched(&self, k: &Key) -> bool {
        match k.role {
            Role::Modifier(Modifier::Shift) => self.shift,
            Role::Modifier(Modifier::Ctrl) => self.ctrl,
            Role::Modifier(Modifier::Alt) => self.alt,
            Role::Dictate => self.dictating != Dictating::Off,
            Role::EmojiToggle => self.emoji.is_some() && k.code == EMOJI_KEY.code,
            Role::EmojiGroup(group) => self.emoji.is_some_and(|at| at.group == group as usize),
            Role::Normal | Role::Emoji | Role::EmojiTurn(_) => false,
        }
    }

    /// The label a key should currently show.
    pub fn label(&self, k: &Key) -> &'static str {
        k.face(self.shift)
    }

    /// Turn the click on or off. Returns what it now is, which is what has to be stored.
    pub fn toggle_click(&mut self) -> bool {
        self.click = !self.click;
        self.click
    }

    /// Grow or shrink, clamped. Returns the scale actually adopted.
    pub fn rescale(&mut self, factor: f32) -> f32 {
        self.scale = (self.scale * factor).clamp(MIN_SCALE, MAX_SCALE);
        self.scale
    }
}

/// The keystroke that types `c` on this keyboard's US layout: dictation's text is typed as
/// keys, because every window -- a Mac's and a host's included -- is a surface with the
/// compositor's keyboard. `None` for what the keyboard cannot type.
pub fn stroke_for(c: char) -> Option<Stroke> {
    let plain = |code| Some(Stroke { code, shift: false, ctrl: false, alt: false });
    match c {
        ' ' => return plain(KEY_SPACE),
        '\n' => return plain(KEY_ENTER),
        '\t' => return plain(KEY_TAB),
        // The backslash key is drawn wide with one legend, but shifted it is a pipe, as on any
        // US keyboard.
        '|' => return Some(Stroke { code: 43, shift: true, ctrl: false, alt: false }),
        _ => {}
    }
    let s = c.to_string();
    for row in ROWS {
        for k in row.iter().filter(|k| k.role == Role::Normal) {
            if k.label == s {
                return plain(k.code);
            }
            if k.shifted == s {
                return Some(Stroke { code: k.code, shift: true, ctrl: false, alt: false });
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_printable_ascii_character_can_be_typed() {
        for c in (0x20u8..0x7f).map(char::from) {
            assert!(stroke_for(c).is_some(), "{c:?}");
        }
        assert_eq!(stroke_for('A'), Some(Stroke { code: 30, shift: true, ctrl: false, alt: false }));
        assert_eq!(stroke_for('/'), Some(Stroke { code: 53, shift: false, ctrl: false, alt: false }));
        assert_eq!(stroke_for('é'), None);
    }

    #[test]
    fn the_mic_key_sends_nothing_and_lights_while_dictating() {
        let mut kb = Keyboard::default();
        let (mic, _) = layout().into_iter().find(|(k, _)| k.role == Role::Dictate).expect("a mic key");
        assert_eq!(kb.press(mic), None);
        assert!(!kb.is_latched(mic));
        kb.dictating = Dictating::Listening;
        assert!(kb.is_latched(mic));
    }

    fn press_named(kb: &mut Keyboard, label: &str) -> &'static Key {
        let (key, _) = kb.layout().into_iter().find(|(k, _)| k.label == label).unwrap_or_else(|| panic!("no key {label}"));
        assert_eq!(kb.press(key), None);
        kb.after_press(key);
        key
    }

    #[test]
    fn the_emoji_key_turns_the_keys_into_emoji_and_back() {
        let mut kb = Keyboard::default();
        let emoji = emoji_rect();
        // Beside the mic, to its left, in the strip; and not on a keyboard that has none.
        assert_eq!(kb.key_at(emoji.u, emoji.v).unwrap().role, Role::EmojiToggle);
        assert!(emoji.u + emoji.half_u <= mic_rect().u - mic_rect().half_u + 1e-9);
        assert_eq!(Keyboard { emoji_key: false, ..Default::default() }.key_at(emoji.u, emoji.v), None);
        assert!(layout().iter().all(|(k, _)| k.role != Role::EmojiToggle), "the panel's letters have no emoji key");

        kb.shift = true;
        let stamp = kb.emoji_stamp;
        press_named(&mut kb, EMOJI_KEY.label);
        // Nothing used yet: the first of Unicode's groups, and no latch carried in.
        assert_eq!(kb.emoji, Some(EmojiPage { group: 1, page: 0 }));
        assert!(!kb.shift && kb.emoji_stamp != stamp);
        assert!(kb.is_latched(&EMOJI_KEY) && kb.is_latched(&EMOJI_TABS[1]) && !kb.is_latched(&EMOJI_TABS[0]));
        // Every row of the emoji is as wide as the face, as the letters' rows are.
        assert_eq!(EMOJI_TABS.iter().map(|k| k.width as u16).sum::<u16>(), ROW_UNITS);
        assert_eq!(EMOJI_BOTTOM.iter().map(|k| k.width as u16).sum::<u16>(), ROW_UNITS);
        assert_eq!(EMOJI_ACROSS as u16 * UNIT as u16, ROW_UNITS);
        // The first emoji is under the tabs at the left; the mic is still where it was.
        let first_row = chrome_fraction() + (1.0 - chrome_fraction()) * 0.3;
        let grinning = kb.key_at(0.01, first_row).unwrap();
        assert_eq!((grinning.label, kb.text_of(grinning)), ("\u{1F600}", Some("\u{1F600}")));
        assert_eq!(kb.key_at(0.99, 0.01).unwrap().role, Role::Dictate);
        assert_eq!(kb.key_at(0.01, 0.99).unwrap().label, "abc");
        // No two keys on show share a code, which is what a raised cap is told apart by.
        let mut codes: Vec<u32> = kb.layout().iter().map(|(k, _)| k.code).collect();
        codes.sort_unstable();
        assert!(codes.windows(2).all(|w| w[0] != w[1]));
        // `abc` is the way back, and the letters are the letters again.
        press_named(&mut kb, "abc");
        assert_eq!(kb.emoji, None);
        assert_eq!(kb.key_at(0.01, 0.99).unwrap().label, "ctrl");
        assert_eq!(kb.text_of(kb.key_at(0.01, 0.52).unwrap()), None);
    }

    #[test]
    fn the_emoji_turn_through_every_group_and_round_again() {
        let mut kb = Keyboard::default();
        press_named(&mut kb, EMOJI_KEY.label);
        // Forward through every screen of every tab, back to where it began: every emoji seen once.
        let mut seen = std::collections::HashSet::new();
        let mut turns = 0;
        loop {
            for (key, _) in kb.layout() {
                if key.role == Role::Emoji {
                    assert!(seen.insert(key.code), "{} shown twice", key.label);
                }
            }
            press_named(&mut kb, "→");
            turns += 1;
            assert!(turns < 200);
            if kb.emoji == Some(EmojiPage { group: 1, page: 0 }) {
                break;
            }
        }
        assert_eq!(seen.len(), crate::emoji_table::EMOJI.len());
        // And one back from the first is the last tab's last screen; with nothing used yet the
        // tab before the first group is empty, and has its one screen all the same.
        press_named(&mut kb, "←");
        assert_eq!(kb.emoji, Some(EmojiPage { group: 0, page: 0 }));
        press_named(&mut kb, "←");
        assert_eq!(kb.emoji.unwrap().group, EMOJI_TABS.len() - 1);
        assert!(kb.emoji.unwrap().page > 0);
    }

    #[test]
    fn only_the_emoji_this_machine_draws_are_shown() {
        let mut kb = Keyboard::default();
        // A machine whose font has no flags and nothing joined from several.
        kb.emoji_drawn(|emoji| emoji.chars().count() == 1);
        press_named(&mut kb, EMOJI_KEY.label);
        press_named(&mut kb, EMOJI_TABS[9].label);
        assert!(kb.layout().iter().filter(|(k, _)| k.role == Role::Emoji).all(|(k, _)| k.label.chars().count() == 1));
        // Asked once: a second answer changes nothing.
        kb.emoji_drawn(|_| true);
        assert!(kb.emoji_in(9).len() < 20, "{}", kb.emoji_in(9).len());
    }

    #[test]
    fn the_emoji_used_most_come_first_and_are_kept() {
        let mut kb = Keyboard::default();
        press_named(&mut kb, EMOJI_KEY.label);
        let (joy, heart) = ("\u{1F602}", "\u{1F970}");
        press_named(&mut kb, heart);
        press_named(&mut kb, joy);
        press_named(&mut kb, joy);
        // On its own tab, the most used first -- and they stay put while more are typed there.
        press_named(&mut kb, EMOJI_TABS[0].label);
        let shown = |kb: &Keyboard| kb.layout().into_iter().filter(|(k, _)| k.role == Role::Emoji).map(|(k, _)| k.label).collect::<Vec<_>>();
        assert_eq!(shown(&kb), [joy, heart]);
        for _ in 0..3 {
            press_named(&mut kb, heart);
        }
        assert_eq!(shown(&kb), [joy, heart]);
        press_named(&mut kb, EMOJI_TABS[0].label);
        assert_eq!(shown(&kb), [heart, joy]);
        // Kept, and given to the next session's keyboard, which opens on them.
        let kept = kb.frequent();
        assert_eq!(kept.iter().map(|(e, _)| e.as_str()).collect::<Vec<_>>(), [heart, joy]);
        let mut next = Keyboard::default();
        next.set_frequent(&kept);
        next.set_frequent(&[kept[0].clone(), kept[1].clone(), ("not an emoji".into(), 9.0), (joy.into(), f32::NAN)]);
        press_named(&mut next, EMOJI_KEY.label);
        assert_eq!(next.emoji, Some(EmojiPage { group: 0, page: 0 }));
        assert_eq!(shown(&next), [heart, joy]);
    }

    #[test]
    fn every_row_is_exactly_the_same_width() {
        // Rows that do not add up leave keys hanging past the edge of the face, and the
        // hit-test and the drawing then disagree about where they are.
        for (i, row) in ROWS.iter().enumerate() {
            let sum: u16 = row.iter().map(|k| k.width as u16).sum();
            assert_eq!(sum, ROW_UNITS, "row {i} is {sum} units, not {ROW_UNITS}");
        }
    }

    #[test]
    fn the_corners_land_on_the_expected_keys() {
        let kb = Keyboard::default();
        // The top row starts below the strip, not at the top of the face.
        let first_row = chrome_fraction() + 0.01;
        assert_eq!(kb.key_at(0.01, first_row).unwrap().label, "`");
        assert_eq!(kb.key_at(0.99, first_row).unwrap().label, "back");
        assert_eq!(kb.key_at(0.01, 0.52).unwrap().label, "esc");
        assert_eq!(kb.key_at(0.01, 0.99).unwrap().label, "ctrl");
        assert_eq!(kb.key_at(0.99, 0.99).unwrap().label, "→");
        // And the top right corner of the face, above the rows, is the mic.
        assert_eq!(kb.key_at(0.99, 0.01).unwrap().role, Role::Dictate);
    }

    #[test]
    fn a_point_outside_the_face_is_not_a_key() {
        let kb = Keyboard::default();
        assert!(kb.key_at(-0.1, 0.5).is_none());
        assert!(kb.key_at(0.5, 1.5).is_none());
    }

    #[test]
    fn every_position_on_the_face_hits_something() {
        // A dead spot is indistinguishable from a missed click, and with a head-anchored ray
        // people will blame their aim.
        let kb = Keyboard::default();
        let top = chrome_fraction();
        for i in 0..120 {
            for j in 0..40 {
                let u = (i as f64 + 0.5) / 120.0;
                let v = top + (1.0 - top) * (j as f64 + 0.5) / 40.0;
                assert!(kb.key_at(u, v).is_some(), "nothing at ({u}, {v})");
            }
        }
    }

    #[test]
    fn the_cells_agree_with_the_hit_test() {
        // The layout draws the keys and `key_at` decides what was pressed. If they disagree,
        // every key is subtly the wrong one and it looks like a broken keymap.
        let kb = Keyboard::default();
        for (k, rect) in layout() {
            let hit = kb.key_at(rect.u, rect.v).expect("a cell centre must hit");
            assert_eq!(
                hit.code, k.code,
                "cell for {:?} hits {:?}",
                k.label, hit.label
            );
        }
    }

    #[test]
    fn the_cells_tile_the_face_without_gaps_or_overlap() {
        // The rows' cells are everything below the strip; the strip holds the mic key alone.
        let top = chrome_fraction();
        let (strip, rows): (Vec<_>, Vec<_>) = layout().into_iter().partition(|(_, r)| r.v < top);
        let want = 1.0 - top;
        let total: f64 = rows.iter().map(|(_, r)| r.half_u * 2.0 * r.half_v * 2.0).sum();
        assert!(
            (total - want).abs() < 1e-9,
            "cells cover {total} of the face, wanted {want}"
        );
        assert_eq!(strip.len(), 1);
        assert_eq!(strip[0].0.role, Role::Dictate);
    }

    #[test]
    fn the_border_is_outside_the_keys_and_the_keys_fill_the_rest() {
        let kb = Keyboard::default();
        // Dead centre is a key; the very edge of the plate is border.
        assert!(matches!(kb.target_at(0.5, 0.5), Some(Target::Key(_))));
        assert_eq!(kb.target_at(0.001, 0.5), Some(Target::Border));
        assert_eq!(kb.target_at(0.5, 0.999), Some(Target::Border));
        assert_eq!(kb.target_at(0.999, 0.001), Some(Target::Border));
        // And off the plate entirely is neither.
        assert!(kb.target_at(1.2, 0.5).is_none());
    }

    #[test]
    fn the_border_is_thinner_than_a_window_frame() {
        // The whole point of the keyboard's frame: grabbable, but not competing with the keys.
        // A window's frame is 10% of its content height; this must stay visibly under that.
        assert!(BORDER_FRACTION < 0.08, "border is {BORDER_FRACTION}");
        // And not so thin it stops being a target at all.
        assert!(BORDER_FRACTION > 0.02);
    }

    #[test]
    fn the_face_is_about_as_wide_as_a_real_keyboard_is() {
        // A real keyboard's proportions. Far from this and it stops reading as a keyboard.
        // The keys alone are 3:1; the strip above them makes the whole face a little squarer,
        // and this band is what says how much of that is affordable.
        let a = face_aspect();
        assert!((2.5..3.5).contains(&a), "aspect {a}");
        // The plate is a little squarer than the face, because the border is a bigger share of
        // the short side.
        assert!(outer_aspect() < a);
    }

    #[test]
    fn modifiers_latch_rather_than_needing_to_be_held() {
        // There is one pointer. A shift you have to hold makes a capital letter impossible.
        let mut kb = Keyboard::default();
        let shift = ROWS[3][0];
        assert!(matches!(shift.role, Role::Modifier(Modifier::Shift)));
        assert_eq!(kb.press(&shift), None, "shift types nothing on its own");
        assert!(kb.shift);
        assert!(kb.is_latched(&shift));

        let a = ROWS[2][1];
        assert_eq!(kb.label(&a), "A");
        let stroke = kb.press(&a).expect("a letter types");
        assert_eq!(stroke.code, 30);
        assert!(
            stroke.shift,
            "the latch must reach the keystroke, not just the label"
        );
        kb.after_press(&a);
        assert!(!kb.shift, "a latch releases after one key");
        assert_eq!(kb.label(&a), "a");
    }

    #[test]
    fn ctrl_and_alt_latch_together_so_combinations_are_possible() {
        // Ctrl+L is how you reach a browser's address bar. Without carrying the latch into the
        // stroke the keyboard can fill in a page but cannot drive the application.
        let mut kb = Keyboard::default();
        let ctrl = ROWS[4][0];
        let alt = ROWS[4][1];
        kb.press(&ctrl);
        kb.press(&alt);
        assert!(kb.ctrl && kb.alt);
        let l = ROWS[2][10];
        let stroke = kb.press(&l).unwrap();
        assert!(stroke.ctrl && stroke.alt);
        kb.after_press(&l);
        assert!(!kb.ctrl && !kb.alt, "both latches release together");
    }

    #[test]
    fn pressing_a_latched_modifier_again_releases_it() {
        let mut kb = Keyboard::default();
        let shift = ROWS[3][0];
        kb.press(&shift);
        kb.press(&shift);
        assert!(
            !kb.shift,
            "a modifier must be escapable without typing something"
        );
    }

    #[test]
    fn the_letter_codes_match_the_kernel_header() {
        // Spot-checked against input-event-codes.h. A wrong code types the wrong character,
        // which looks like a broken keymap rather than a wrong table.
        let find = |label: &str| {
            ROWS.iter()
                .flat_map(|r| r.iter())
                .find(|k| k.label == label)
                .map(|k| k.code)
        };
        assert_eq!(find("q"), Some(16));
        assert_eq!(find("a"), Some(30));
        assert_eq!(find("z"), Some(44));
        assert_eq!(find("space"), Some(57));
        assert_eq!(find("enter"), Some(28));
        assert_eq!(find("`"), Some(41));
        assert_eq!(find("←"), Some(105));
        assert_eq!(find("→"), Some(106));
        assert_eq!(find("↑"), Some(103));
        assert_eq!(find("↓"), Some(108));
    }

    /// **Every key that types another character with shift shows it then**: the backslash's went on
    /// saying `\` where it types `|`.
    #[test]
    fn a_key_shows_what_it_types_with_shift() {
        for k in ROWS.iter().flat_map(|r| r.iter()).filter(|k| k.role == Role::Normal && k.label.chars().count() == 1 && k.label.is_ascii()) {
            assert_ne!(k.face(true), k.face(false), "{}", k.label);
        }
        let bar = stroke_for('|');
        assert!(bar.is_some_and(|s| s.code == 43 && s.shift), "{bar:?}");
    }

    /// **An emoji kept twice is offered once**: both stood among the ones used most, and only the first
    /// was counted on.
    #[test]
    fn an_emoji_kept_twice_is_one() {
        let mut kb = Keyboard::default();
        let kept = [("\u{1F600}", 1.0), ("\u{1F44B}", 2.0), ("\u{1F600}", 3.0)].map(|(e, c)| (e.to_string(), c));
        kb.set_frequent(&kept);
        assert_eq!(kb.frequent(), [("\u{1F600}".to_string(), 3.0), ("\u{1F44B}".to_string(), 2.0)]);
        assert_eq!(kb.emoji_in(0).len(), 2);
    }

    #[test]
    fn no_two_keys_share_a_code() {
        let mut codes: Vec<u32> = layout().iter().map(|(k, _)| k.code).collect();
        codes.sort_unstable();
        let before = codes.len();
        codes.dedup();
        assert_eq!(before, codes.len(), "two keys share an evdev code");
    }

    #[test]
    fn there_is_a_full_number_row() {
        // Typing a password or a URL without digits is not typing.
        let kb = Keyboard::default();
        for (i, d) in "1234567890".chars().enumerate() {
            let found = ROWS[0]
                .iter()
                .find(|k| k.label == d.to_string())
                .unwrap_or_else(|| panic!("no {d} key"));
            assert_eq!(found.code, 2 + i as u32);
        }
        // And the shifted symbols above them. The "1" is the second cell, so it starts one
        // key-width in — aiming at 0.03 lands on the backtick.
        let one = kb
            .key_at(
                UNIT as f64 * 1.5 / ROW_UNITS as f64,
                chrome_fraction() + 0.05,
            )
            .unwrap();
        assert_eq!(one.label, "1");
        assert_eq!(one.shifted, "!");
    }

    #[test]
    fn resizing_is_bounded_at_both_ends() {
        // Dragged to nothing the keyboard takes its own resize border with it, and there is
        // then no way to get hold of it again.
        let mut kb = Keyboard::default();
        for _ in 0..40 {
            kb.rescale(0.5);
        }
        assert_eq!(kb.scale, MIN_SCALE);
        for _ in 0..40 {
            kb.rescale(2.0);
        }
        assert_eq!(kb.scale, MAX_SCALE);
    }

    #[test]
    fn two_thumbs_typing_at_the_same_key_do_not_confuse_the_latches() {
        // Both pads can press keys, so two presses can arrive in one frame. A latch set by one
        // thumb has to survive being read by the other, and clear exactly once.
        let mut kb = Keyboard::default();
        let shift = ROWS[3][0];
        let a = ROWS[2][1];
        let b = ROWS[3][5];

        kb.press(&shift);
        // Left thumb types A, which consumes the latch...
        let first = kb.press(&a).unwrap();
        kb.after_press(&a);
        assert!(first.shift);
        // ...so the right thumb, arriving in the same frame, gets a lower-case one.
        let second = kb.press(&b).unwrap();
        kb.after_press(&b);
        assert!(!second.shift, "the latch must not apply twice");
    }

    #[test]
    fn a_new_keyboard_is_its_natural_size_and_shut() {
        let kb = Keyboard::default();
        assert!(!kb.open);
        assert_eq!(kb.scale, 1.0);
        assert!(
            kb.click,
            "a keyboard with no travel should confirm a press somehow"
        );
    }

    #[test]
    fn the_strip_sits_above_every_key_and_takes_none_of_their_room() {
        let top = chrome_fraction();
        assert!(top > 0.0, "there is no strip to put the toggle in");
        for (k, rect) in layout().into_iter().filter(|(k, _)| k.role != Role::Dictate) {
            assert!(
                rect.v - rect.half_v >= top - 1e-9,
                "{:?} reaches up into the strip",
                k.label
            );
        }
        // The mic key is in it, all of it.
        let m = mic_rect();
        assert!(m.v + m.half_v <= top + 1e-9, "the mic key overlaps the keys");
        // And the toggle is inside it, not hanging down into the top row of keys.
        let t = toggle_rect();
        assert!(t.v + t.half_v <= top + 1e-9, "the toggle overlaps the keys");
    }

    #[test]
    fn the_toggle_is_a_target_worth_aiming_at() {
        // The reason it is not in the resize border. The border is BORDER_FRACTION of the face
        // height; a control has to beat that by enough to be a different kind of thing.
        let t = toggle_rect();
        assert!(
            t.half_v * 2.0 > BORDER_FRACTION * 2.0,
            "the toggle is no easier to hit than the frame it was moved out of"
        );
        // Wider than an ordinary key, so it reads as a button rather than as a stray keycap.
        let key_w = UNIT as f64 / ROW_UNITS as f64;
        assert!(t.half_u * 2.0 > key_w, "the toggle is narrower than a key");
    }

    #[test]
    fn the_toggle_is_pressable_and_is_not_a_key() {
        let kb = Keyboard::default();
        let t = toggle_rect();
        // On the face it is not a key...
        assert!(
            kb.key_at(t.u, t.v).is_none(),
            "the toggle is being read as a key"
        );
        // ...and on the plate it is the toggle rather than the frame.
        let (fw, fh) = face_fraction();
        let plate = |u: f64, v: f64| (u * fw + (1.0 - fw) * 0.5, v * fh + (1.0 - fh) * 0.5);
        let (pu, pv) = plate(t.u, t.v);
        assert_eq!(kb.target_at(pu, pv), Some(Target::SoundToggle));
        // Just below it is the top row of keys, not the toggle again.
        let (ku, kv) = plate(t.u, chrome_fraction() + 0.02);
        assert!(matches!(kb.target_at(ku, kv), Some(Target::Key(_))));
    }

    #[test]
    fn the_mic_key_is_at_the_strips_right_end_and_pressable() {
        // Where the owner asked for it: the top right of the keyboard.
        let kb = Keyboard::default();
        let (m, t) = (mic_rect(), toggle_rect());
        assert!((m.u + m.half_u - 1.0).abs() < 1e-9, "not flush with the right edge");
        assert!(m.half_v * 2.0 >= t.half_v * 2.0 - 1e-9 && m.half_u * 2.0 >= t.half_u * 2.0 - 1e-9, "smaller than the toggle it mirrors");
        assert!(m.u - m.half_u > t.u + t.half_u, "it overlaps the toggle");
        // On the plate it is the mic key, not the frame and not the toggle...
        let (fw, fh) = face_fraction();
        let plate = |u: f64, v: f64| (u * fw + (1.0 - fw) * 0.5, v * fh + (1.0 - fh) * 0.5);
        let (pu, pv) = plate(m.u, m.v);
        match kb.target_at(pu, pv) {
            Some(Target::Key(k)) => assert_eq!(k.role, Role::Dictate),
            other => panic!("the mic key's centre is {other:?}"),
        }
        // ...just below it is backspace...
        let (ku, kv) = plate(m.u, chrome_fraction() + 0.02);
        assert!(matches!(kb.target_at(ku, kv), Some(Target::Key(k)) if k.code == KEY_BACKSPACE));
        // ...and the strip between the two controls is nothing anyone pressed.
        assert!(kb.key_at(0.5, chrome_fraction() * 0.5).is_none());
        // It is gone from the rows, and the space bar has its room.
        assert!(ROWS.iter().flat_map(|r| r.iter()).all(|k| k.role != Role::Dictate));
        let space = ROWS[4].iter().find(|k| k.code == KEY_SPACE).unwrap();
        assert_eq!(space.width, 32);
    }

    #[test]
    fn the_click_can_be_turned_off_and_back_on() {
        // The point of the control: it has to be escapable, or it is a one-way door to silence.
        let mut kb = Keyboard::default();
        assert!(kb.click);
        assert!(!kb.toggle_click());
        assert!(!kb.click);
        assert!(kb.toggle_click());
        assert!(kb.click);
    }

    #[test]
    fn turning_the_sound_off_does_not_disturb_the_typing() {
        // The toggle sits on the keyboard so it can be reached mid-sentence. Reaching it must
        // not cost a latched shift or a resize.
        let mut kb = Keyboard::default();
        kb.press(&ROWS[3][0]);
        kb.rescale(1.3);
        let scale = kb.scale;
        kb.toggle_click();
        assert!(kb.shift, "the toggle dropped a latched modifier");
        assert_eq!(kb.scale, scale);
    }
}
