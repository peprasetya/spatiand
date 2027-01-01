//! A box of text of several lines to type into: a prompt, a note.
//!
//! One slim line while it is empty, as a [`Field`](super::Field) is; it grows a line at a time
//! with what is typed, up to [`Area::most_lines`], and past that turns inside itself, keeping the
//! caret in sight. Its paragraphs are kept: Enter is the application's (it says
//! [`Typed::Entered`]), Shift-Enter a new line, and what is pasted keeps its line breaks.
//!
//! Lines are wrapped at words, by the widths the painter measures, so only [`Area::draw`] can
//! know where a line ends: the pointer's doing and the keys that go by lines (Up, Down, Page Up,
//! Page Down) wait for the next draw, as a field's pointer does. Where the lines are cut is
//! worked out again only when the text or the width changed, and each word is measured once, so
//! a text of many pages costs a draw what its few lines in sight cost.

use std::collections::HashMap;

use super::widgets::{backspaced, boundary_at, by_words, caret_bar, settled, step_after, step_before, word_after, word_at, word_before, Typed, DOUBLE_CLICK, DOUBLE_CLICK_SLOP};
use super::{theme, Input, Painter, Rect};
use crate::{Gl, Key};

/// A line as drawn: characters `from` to `to` of the text. `hard` when a line break ends it (which
/// is not among its characters); otherwise it was wrapped, and the next line begins at `to`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line {
    pub from: usize,
    pub to: usize,
    pub hard: bool,
}

/// Where `text` is cut into lines no wider than `room`: at its line breaks, and within a
/// paragraph after the last space that fits -- the spaces a line ends with hang past its edge,
/// as they do in any editor -- or, for a word wider than a line (an address), wherever it has to
/// be. `width` is how far a run of characters goes; it is asked for whole words and single
/// spaces, and for the pieces of a word too long -- of such a word, and of a script written
/// without spaces, for no more at a time than about two lines' worth: asked for all of what was
/// left at every line, a pasted key of 5000 letters stopped SpatiPal for ten seconds.
pub fn wrap(text: &[char], room: f32, mut width: impl FnMut(&[char]) -> f32) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut from = 0;
    loop {
        let end = text[from..].iter().position(|c| *c == '\n').map_or(text.len(), |n| from + n);
        // One paragraph, from..end.
        let mut start = from;
        let mut used = 0.0f32;
        let mut at = from;
        while at < end {
            // A word, and the spaces after it.
            let word_end = (at..end).find(|&i| text[i].is_whitespace()).unwrap_or(end);
            let after = (word_end..end).find(|&i| !text[i].is_whitespace()).unwrap_or(end);
            // None: wider than a line by itself.
            let word = &text[at..word_end];
            let w = (word.len() <= STEP || fitting(word, room, &mut width) == word.len()).then(|| width(word)).filter(|w| *w <= room);
            if used > 0.0 && w.is_none_or(|w| used + w > room) {
                lines.push(Line { from: start, to: at, hard: false });
                start = at;
                used = 0.0;
            }
            if let Some(w) = w {
                used += w;
            } else {
                // As much of it as fits, a line at a time.
                let mut piece = at;
                while piece < word_end {
                    let left = &text[piece..word_end];
                    let fits = fitting(left, room - used, &mut width).max(1);
                    if piece + fits >= word_end {
                        used += width(&left[..fits]);
                        piece = word_end;
                    } else {
                        piece += fits;
                        lines.push(Line { from: start, to: piece, hard: false });
                        start = piece;
                        used = 0.0;
                    }
                }
            }
            // Its spaces: they hang, but count towards where the next word starts.
            used += width(&text[word_end..after]);
            at = after;
        }
        lines.push(Line { from: start, to: end, hard: end < text.len() });
        if end >= text.len() {
            return lines;
        }
        from = end + 1;
    }
}

/// How many characters of a run are measured first, to find how many of it fit ([`fitting`]): most
/// words whole.
const STEP: usize = 32;

/// How many of `run`'s characters fit in `room`: looked for from its beginning, twice as far each
/// time, so that no more of a long one is measured than about twice what fits.
fn fitting(run: &[char], room: f32, mut width: impl FnMut(&[char]) -> f32) -> usize {
    let mut most = STEP.min(run.len());
    while most < run.len() && width(&run[..most]) <= room {
        most = (most * 2).min(run.len());
    }
    boundary_before(room, most, |n| width(&run[..n]))
}

/// The most of `count` characters that fit in `room`, `width(n)` being how far the first `n` go.
fn boundary_before(room: f32, count: usize, mut width: impl FnMut(usize) -> f32) -> usize {
    let (mut low, mut high) = (0usize, count);
    while low < high {
        let mid = (low + high).div_ceil(2);
        if width(mid) <= room {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    low
}

/// The line the caret at `caret` stands on: the last that begins at or before it. At the place
/// where a line was wrapped that is the next line's start, where what is typed goes.
pub fn line_of(lines: &[Line], caret: usize) -> usize {
    lines.partition_point(|l| l.from <= caret).saturating_sub(1)
}

/// How far a box of `lines` lines, showing `shown` of them, is turned (in lines' heights, as
/// pixels): `scroll` as it was, changed as little as keeps line `line` whole in sight, and
/// never past either end.
pub fn turned(scroll: f32, line: usize, lines: usize, shown: usize, line_height: f32) -> f32 {
    let most = (lines.saturating_sub(shown)) as f32 * line_height;
    let top = line as f32 * line_height;
    scroll.min(top).max(top + line_height - shown as f32 * line_height).clamp(0.0, most)
}

/// What the pointer or a key that goes by lines did, to be put at a character when drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Aim {
    Press { x: f32, y: f32, clicks: u8, extend: bool },
    Drag { x: f32, y: f32 },
    /// Up or down by this many lines (a page is as many as are shown), choosing with Shift.
    Lines { by: isize, page: bool, extend: bool },
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Grab {
    from: usize,
    to: usize,
    clicks: u8,
}

/// Several lines of text to type into.
#[derive(Debug)]
pub struct Area {
    pub text: String,
    pub focused: bool,
    /// Shown, dim, while there is no text.
    pub hint: String,
    /// The text's size, when not the rows' own.
    pub em: Option<f32>,
    /// How many lines it grows to before it turns inside itself.
    pub most_lines: usize,
    caret: usize,
    anchor: Option<usize>,
    area: Rect,
    pointer: (f32, f32),
    /// What waits for the next draw, in the order done.
    aims: Vec<Aim>,
    dragging: Option<Grab>,
    last_press: Option<(std::time::Instant, (f32, f32), u8)>,
    held: bool,
    /// How far it is turned, in logical pixels.
    scroll: f32,
    /// The wheel turned since the last draw.
    wheel: f32,
    /// The caret as last drawn: one that has moved is brought into sight.
    seen: Option<usize>,
    /// How far across the box the caret is to stay while it goes up and down.
    goal: Option<f32>,
    /// Counted up at every change of the text: what the lines were cut for.
    version: u64,
    /// The lines, and what they were cut for: the text's version, the width, the size.
    cut: Option<(u64, f32, f32, Vec<Line>)>,
    /// Each word's width as measured, at `widths_em`.
    widths: HashMap<String, f32>,
    widths_em: f32,
}

impl Default for Area {
    fn default() -> Self {
        Area {
            text: String::new(),
            focused: false,
            hint: String::new(),
            em: None,
            most_lines: 8,
            caret: 0,
            anchor: None,
            area: Rect::default(),
            pointer: (0.0, 0.0),
            aims: Vec::new(),
            dragging: None,
            last_press: None,
            held: false,
            scroll: 0.0,
            wheel: 0.0,
            seen: None,
            goal: None,
            version: 0,
            cut: None,
            widths: HashMap::new(),
            widths_em: 0.0,
        }
    }
}

impl Area {
    /// The height of one line of it, and of the box while it is empty: a field's.
    pub const HEIGHT: f32 = theme::ROW_HEIGHT;

    pub fn contains(&self, x: f32, y: f32) -> bool {
        self.area.contains(x, y)
    }

    pub fn set(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.caret = self.text.chars().count();
        self.anchor = None;
        self.changed();
        self.scroll = 0.0;
        self.seen = None;
    }

    fn changed(&mut self) {
        self.version += 1;
        self.goal = None;
    }

    pub fn select_all(&mut self) {
        self.caret = self.text.chars().count();
        self.anchor = Some(0);
    }

    fn selection(&self) -> Option<(usize, usize)> {
        let length = self.text.chars().count();
        let anchor = self.anchor?.min(length);
        let caret = self.caret.min(length);
        (anchor != caret).then(|| (anchor.min(caret), anchor.max(caret)))
    }

    pub fn selected_text(&self) -> Option<String> {
        let (from, to) = self.selection()?;
        Some(self.text.chars().skip(from).take(to - from).collect())
    }

    fn byte_at(&self, chars: usize) -> usize {
        self.text.char_indices().nth(chars).map_or(self.text.len(), |(at, _)| at)
    }

    fn delete_selection(&mut self) -> bool {
        let Some((from, to)) = self.selection() else {
            self.anchor = None;
            return false;
        };
        let (a, b) = (self.byte_at(from), self.byte_at(to));
        self.text.replace_range(a..b, "");
        self.caret = from;
        self.anchor = None;
        self.changed();
        true
    }

    /// Put text in at the caret, in place of what is chosen: typing, or a paste, whose line
    /// breaks are kept (each kind of them one line break; a tab is a space).
    pub fn insert(&mut self, text: &str) {
        self.delete_selection();
        let text: String = text.replace("\r\n", "\n").chars().map(|c| match c {
            '\r' | '\u{2028}' | '\u{2029}' | '\u{b}' | '\u{c}' => '\n',
            '\t' => ' ',
            c => c,
        }).collect();
        let at = self.byte_at(self.caret);
        self.text.insert_str(at, &text);
        self.caret += text.chars().count();
        self.changed();
    }

    /// The height the box wants, `width` wide: one line when empty, a line more for each line of
    /// its text up to [`Area::most_lines`]. For the application to lay out by, before it draws.
    pub fn height(&mut self, p: &mut Painter, _: &Gl, width: f32) -> f32 {
        let em = self.em.unwrap_or(theme::ROW_EM);
        let lines = self.lines(p, width - theme::ROW_INSET * 2.0, em).len();
        let line_height = Self::line_height(em);
        Self::HEIGHT + (lines.clamp(1, self.most_lines.max(1)) - 1) as f32 * line_height
    }

    /// A line's height: the same whatever is on it, so that lines can be counted.
    fn line_height(em: f32) -> f32 {
        (em * 1.38).round()
    }

    /// The lines, cut for `room` at `em`: as they were, when neither they nor the text changed.
    fn lines(&mut self, p: &mut Painter, room: f32, em: f32) -> Vec<Line> {
        if let Some((version, r, e, lines)) = &self.cut {
            if *version == self.version && *r == room && *e == em {
                return lines.clone();
            }
        }
        if self.widths_em != em || self.widths.len() > 20_000 {
            self.widths.clear();
            self.widths_em = em;
        }
        let chars: Vec<char> = self.text.chars().collect();
        let widths = &mut self.widths;
        let lines = wrap(&chars, room.max(em), |run| {
            if run.is_empty() {
                return 0.0;
            }
            let word: String = run.iter().collect();
            if let Some(w) = widths.get(&word) {
                return *w;
            }
            let w = p.run(&word, em);
            widths.insert(word, w);
            w
        });
        self.cut = Some((self.version, room, em, lines.clone()));
        lines
    }

    pub fn draw(&mut self, p: &mut Painter, gl: &Gl, rect: Rect) {
        self.area = rect;
        let em = self.em.unwrap_or(theme::ROW_EM);
        let chars: Vec<char> = self.text.chars().collect();
        let count = chars.len();
        self.caret = self.caret.min(count);
        p.fill(gl, rect, theme::ROW_RADIUS, theme::raised());
        if self.focused {
            p.fill(gl, Rect { y: rect.bottom() - 3.0, h: 3.0, ..rect.inset(theme::ROW_RADIUS * 0.5) }, 1.5, theme::mark());
        }
        let line_height = Self::line_height(em);
        // The text's room: a field's margins at the sides, and above and below what centres one
        // line in a box one line high.
        let pad = ((Self::HEIGHT - line_height) * 0.5).max(0.0);
        let text = Rect { x: rect.x + theme::ROW_INSET, w: rect.w - theme::ROW_INSET * 2.0, y: rect.y + pad, h: (rect.h - pad * 2.0).max(line_height) };
        let wide = 8192.0 / p.scale();
        if count == 0 {
            p.label(gl, &self.hint, Rect { h: line_height, ..text }, em, theme::ink_hint(), 0.0);
        }
        let lines = self.lines(p, text.w, em);
        let shown = ((text.h / line_height + 0.01).floor() as usize).max(1);
        let run = |p: &mut Painter, part: &[char]| -> f32 { p.run(&part.iter().collect::<String>(), em) };
        // How far along its line the character boundary `at` is, as the line is set.
        let along = |p: &mut Painter, line: Line, at: usize| -> f32 {
            let at = at.clamp(line.from, line.to);
            match p.edges(&chars[line.from..line.to].iter().collect::<String>(), em) {
                Some(edges) => edges[at - line.from],
                None => run(p, &chars[line.from..at]),
            }
        };
        // A picture of text starts at its ink, a little after the first letter's own start: what is
        // drawn of a line, the spaces it begins with stepped over, and how far in its ink is.
        let inked = |p: &mut Painter, line: Line| -> Option<(String, usize, f32)> {
            let part = &chars[line.from..line.to];
            let blank = part.iter().take_while(|c| c.is_whitespace()).count();
            (blank < part.len()).then(|| {
                let inked = part[blank..].iter().collect::<String>().trim_end().to_string();
                let ink = p.ink(gl, &inked, em, wide);
                (inked, blank, ink)
            })
        };
        // The ink of every line begins at the box's margin, as a field's does, so the line itself
        // starts that much before it: everything along a line is counted from there.
        let scale = p.scale();
        let start = |p: &mut Painter, line: Line| -> f32 { (text.x * scale).round() / scale - inked(p, line).map_or(0.0, |(_, _, ink)| ink) };
        // The wheel, before the caret is looked for: turned by hand, it stays turned.
        let most = lines.len().saturating_sub(shown) as f32 * line_height;
        let wheel = std::mem::take(&mut self.wheel);
        self.scroll = (self.scroll + wheel).clamp(0.0, most);
        // What the pointer and the keys did since the last draw, each put at its character as the
        // lines lay then.
        for aim in std::mem::take(&mut self.aims) {
            match aim {
                Aim::Press { x, y, .. } | Aim::Drag { x, y } => {
                    let row = (((y - text.y + self.scroll) / line_height).floor().max(0.0) as usize).min(lines.len() - 1);
                    let line = lines[row];
                    let left = start(p, line);
                    let at = line.from + boundary_at(x - left, line.to - line.from, |n| along(p, line, line.from + n));
                    // At the end of a wrapped line the boundary is the next line's start, where
                    // the caret would be drawn: one character back keeps it on the line pressed.
                    let at = if !line.hard && at == line.to && at > line.from && row + 1 < lines.len() { step_before(&self.text, at).max(line.from) } else { at };
                    self.point(aim, at);
                    self.goal = None;
                }
                Aim::Lines { by, page, extend } => {
                    let row = line_of(&lines, self.caret);
                    let x = match self.goal {
                        Some(x) => x,
                        None => start(p, lines[row]) - text.x + along(p, lines[row], self.caret),
                    };
                    let by = if page { by * shown.max(2) as isize - by.signum() } else { by };
                    let to = row as isize + by;
                    let at = if to < 0 {
                        0
                    } else if to >= lines.len() as isize {
                        count
                    } else {
                        let line = lines[to as usize];
                        let left = start(p, line);
                        let at = line.from + boundary_at(text.x + x - left, line.to - line.from, |n| along(p, line, line.from + n));
                        if !line.hard && at == line.to && at > line.from && (to as usize) + 1 < lines.len() { step_before(&self.text, at).max(line.from) } else { at }
                    };
                    if extend {
                        self.anchor.get_or_insert(self.caret);
                    } else {
                        self.anchor = None;
                    }
                    let at = settled(&self.text, at);
                    self.caret = at;
                    if self.anchor == Some(at) {
                        self.anchor = None;
                    }
                    self.goal = Some(x);
                }
            }
        }
        if !self.held {
            self.dragging = None;
        }
        let row = line_of(&lines, self.caret);
        // Turned only to keep a caret that moved in sight: one left where it was stays wherever
        // the wheel has taken the text.
        if self.seen != Some(self.caret) {
            self.scroll = turned(self.scroll, row, lines.len(), shown, line_height);
        }
        self.seen = Some(self.caret);
        self.scroll = self.scroll.clamp(0.0, most);
        let scroll = self.scroll;
        let clip = Rect { y: text.y, h: shown as f32 * line_height, ..text };
        p.clip(gl, Rect { x: rect.x, w: rect.w, ..clip });
        let first = (scroll / line_height).floor() as usize;
        let selection = self.selection();
        for (i, line) in lines.iter().enumerate().skip(first).take(shown + 1) {
            let y = text.y + i as f32 * line_height - scroll;
            let left = start(p, *line);
            if let Some((from, to)) = selection {
                // What is chosen of this line; a line break chosen shows as a little more.
                let (a, b) = (from.max(line.from), to.min(line.to));
                let breaks = line.hard && from <= line.to && to > line.to;
                if a < b || breaks || (from <= line.from && to >= line.to && to > line.from && line.from == line.to) {
                    let (xa, xb) = (along(p, *line, a.min(line.to)), along(p, *line, b.max(a.min(line.to))));
                    let extra = if breaks { em * 0.4 } else { 0.0 };
                    let wash = Rect::new(left + xa, y + line_height * 0.08, (xb - xa + extra).max(2.0), line_height * 0.84);
                    p.fill(gl, wash, 2.0, if self.focused { let mut c = theme::selected(); c[3] = 0.42; c } else { theme::selected_away() });
                }
            }
            if let Some((inked, blank, ink)) = inked(p, *line) {
                let (_, h) = p.measure(gl, &inked, em, wide);
                let x = left + along(p, *line, line.from + blank) + ink;
                p.text(gl, &inked, x, y + (line_height - h) * 0.5, em, wide, theme::ink());
            }
        }
        if self.focused {
            let line = lines[row];
            let left = start(p, line);
            let at = left + along(p, line, self.caret);
            // The ink about the caret, where the picture of its line was drawn. On a line with
            // nothing on it, where it will be before the first letter typed (or is before the hint's).
            let gap = match inked(p, line) {
                Some((inked, blank, ink)) => {
                    let x = ((left + along(p, line, line.from + blank) + ink) * scale).round() / scale;
                    p.gap(gl, &inked, em, wide, at - x).map(|(a, b)| (x + a, x + b))
                }
                None if line.from == line.to => Some((f32::NEG_INFINITY, left)),
                None => None,
            };
            let y = text.y + row as f32 * line_height - scroll;
            p.fill(gl, Rect::new(caret_bar(at, gap, 2.0, scale), y + line_height * 0.1, 2.0, line_height * 0.8), 1.0, theme::mark());
        }
        p.unclip(gl);
        // More than is in sight: a slim mark of where in it this is, at the right.
        if lines.len() > shown {
            let track = clip.h;
            let h = (track * shown as f32 / lines.len() as f32).max(14.0);
            let y = clip.y + (track - h) * if most > 0.0 { scroll / most } else { 0.0 };
            p.fill(gl, Rect::new(rect.right() - 6.0, y, 3.0, h), 1.5, theme::ink_hint());
        }
    }

    /// A press or a drag put at the character boundary `at`.
    fn point(&mut self, aim: Aim, at: usize) {
        let length = self.text.chars().count();
        let at = settled(&self.text, at.min(length));
        match aim {
            Aim::Press { extend: true, .. } => {
                let anchor = match self.selection() {
                    Some((from, to)) if at <= from => to,
                    Some((from, to)) if at >= to => from,
                    Some((from, _)) => self.anchor.unwrap_or(from),
                    None => self.caret,
                };
                self.anchor = (anchor != at).then_some(anchor);
                self.caret = at;
                self.dragging = Some(Grab { from: anchor, to: anchor, clicks: 1 });
            }
            Aim::Press { clicks, .. } => {
                let (from, to) = match clicks {
                    1 => (at, at),
                    2 => word_at(&self.text, at),
                    _ => self.paragraph_at(at),
                };
                self.anchor = (from != to).then_some(from);
                self.caret = to;
                self.dragging = Some(Grab { from, to, clicks });
            }
            Aim::Drag { .. } => {
                let Some(grab) = self.dragging else { return };
                let (from, to) = match grab.clicks {
                    1 => (grab.from, at),
                    2 => {
                        let (a, b) = word_at(&self.text, at);
                        if a < grab.from { (grab.to, a) } else { (grab.from, b.max(grab.to)) }
                    }
                    _ => {
                        let (a, b) = self.paragraph_at(at);
                        if a < grab.from { (grab.to, a) } else { (grab.from, b.max(grab.to)) }
                    }
                };
                self.anchor = (from != to).then_some(from);
                self.caret = to;
            }
            Aim::Lines { .. } => {}
        }
    }

    /// The paragraph the character boundary `at` is in: from after the line break before it to
    /// the one after it.
    fn paragraph_at(&self, at: usize) -> (usize, usize) {
        let chars: Vec<char> = self.text.chars().collect();
        let at = at.min(chars.len());
        let from = chars[..at].iter().rposition(|c| *c == '\n').map_or(0, |i| i + 1);
        let to = chars[at..].iter().position(|c| *c == '\n').map_or(chars.len(), |i| at + i);
        (from, to)
    }

    fn pointer_input(&mut self, input: &Input) {
        match input {
            Input::Pointer { x, y } => {
                self.pointer = (*x, *y);
                if self.held && self.focused {
                    // One drag waiting is enough: the latest is where the pointer is.
                    if matches!(self.aims.last(), Some(Aim::Drag { .. })) {
                        self.aims.pop();
                    }
                    self.aims.push(Aim::Drag { x: *x, y: *y });
                }
            }
            Input::Press { pressed: true, modifiers } if self.focused && self.area.contains(self.pointer.0, self.pointer.1) => {
                let now = std::time::Instant::now();
                let (x, y) = self.pointer;
                let clicks = match self.last_press {
                    Some((when, at, n)) if !modifiers.shift && now.duration_since(when) < DOUBLE_CLICK && (at.0 - x).abs() <= DOUBLE_CLICK_SLOP && (at.1 - y).abs() <= DOUBLE_CLICK_SLOP => n % 3 + 1,
                    _ => 1,
                };
                self.last_press = Some((now, (x, y), clicks));
                self.aims.push(Aim::Press { x, y, clicks, extend: modifiers.shift });
                self.dragging = Some(Grab { from: self.caret, to: self.caret, clicks });
                self.held = true;
            }
            Input::Press { pressed: false, .. } | Input::PointerLeft => self.held = false,
            Input::Scroll { dy, .. } if self.area.contains(self.pointer.0, self.pointer.1) => self.wheel += dy,
            _ => {}
        }
    }

    /// Whether the pointer's button, pressed in the box, is still held: a drag choosing.
    pub fn is_dragging(&self) -> bool {
        self.held
    }

    /// The start and the end of the line the caret is on, as the lines were last cut -- or, when
    /// the text has changed since, of its paragraph.
    fn line_ends(&self) -> (usize, usize) {
        match &self.cut {
            Some((version, _, _, lines)) if *version == self.version && !lines.is_empty() => {
                let row = line_of(lines, self.caret);
                let line = lines[row];
                // A wrapped line's end is the next one's start: the last place still on it.
                let end = if !line.hard && row + 1 < lines.len() && line.to > line.from { step_before(&self.text, line.to).max(line.from) } else { line.to };
                (line.from, end)
            }
            _ => self.paragraph_at(self.caret),
        }
    }

    /// Hand the box input: keys type and move, the pointer puts the caret and chooses, the wheel
    /// turns it. Enter is [`Typed::Entered`], for the application; with Shift it is a new line.
    pub fn input(&mut self, input: &Input) -> Option<Typed> {
        let Input::Key { key, text, modifiers, .. } = input else {
            self.pointer_input(input);
            return None;
        };
        if !self.focused {
            return None;
        }
        let length = self.text.chars().count();
        let command = modifiers.control || modifiers.logo;
        if command {
            match key {
                Key::Char('a') => {
                    self.select_all();
                    return None;
                }
                Key::Char('c') => {
                    if let Some(chosen) = self.selected_text() {
                        crate::clipboard::copy(chosen);
                    }
                    return None;
                }
                Key::Char('x') => {
                    if let Some(chosen) = self.selected_text() {
                        crate::clipboard::copy(chosen);
                        self.delete_selection();
                        return Some(Typed::Changed);
                    }
                    return None;
                }
                Key::Char('v') => {
                    if let Some(pasted) = crate::clipboard::text() {
                        self.insert(&pasted);
                        return Some(Typed::Changed);
                    }
                    return None;
                }
                _ => {}
            }
        }
        // By lines: only a draw knows where they are.
        if let Some((by, page)) = match key {
            Key::Up => Some((-1, false)),
            Key::Down => Some((1, false)),
            Key::PageUp => Some((-1, true)),
            Key::PageDown => Some((1, true)),
            _ => None,
        } {
            self.aims.push(Aim::Lines { by, page, extend: modifiers.shift });
            return None;
        }
        // By words with Control or Alt held; to the line's ends with a Mac's Command.
        let by_word = by_words(modifiers);
        let moving = matches!(key, Key::Left | Key::Right | Key::Home | Key::End);
        if moving {
            self.goal = None;
            if modifiers.shift {
                self.anchor.get_or_insert(self.caret);
            } else if let Some((from, to)) = self.selection() {
                self.anchor = None;
                match key {
                    Key::Left => {
                        self.caret = from;
                        if !(by_word || modifiers.command) {
                            return None;
                        }
                    }
                    Key::Right => {
                        self.caret = to;
                        if !(by_word || modifiers.command) {
                            return None;
                        }
                    }
                    _ => {}
                }
            } else {
                self.anchor = None;
            }
        } else if matches!(key, Key::Backspace | Key::Delete) && self.delete_selection() {
            return Some(Typed::Changed);
        }
        match key {
            Key::Enter if modifiers.shift => {
                self.insert("\n");
                return Some(Typed::Changed);
            }
            Key::Enter => return Some(Typed::Entered),
            Key::Left if modifiers.command => self.caret = self.line_ends().0,
            Key::Right if modifiers.command => self.caret = self.line_ends().1,
            Key::Left if by_word => self.caret = word_before(&self.text, self.caret),
            Key::Right if by_word => self.caret = word_after(&self.text, self.caret),
            Key::Left => self.caret = step_before(&self.text, self.caret),
            Key::Right => self.caret = step_after(&self.text, self.caret),
            // The line's ends; with Control (Command), the text's.
            Key::Home => self.caret = if command { 0 } else { self.line_ends().0 },
            Key::End => self.caret = if command { length } else { self.line_ends().1 },
            Key::Backspace if self.caret > 0 => {
                let from = backspaced(&self.text, self.caret);
                self.text.replace_range(self.byte_at(from)..self.byte_at(self.caret), "");
                self.caret = from;
                self.changed();
                return Some(Typed::Changed);
            }
            Key::Delete if self.caret < length => {
                let (from, to) = (self.byte_at(self.caret), self.byte_at(step_after(&self.text, self.caret)));
                self.text.replace_range(from..to, "");
                self.changed();
                return Some(Typed::Changed);
            }
            Key::Char('u') if modifiers.control && !modifiers.command => {
                self.set("");
                return Some(Typed::Changed);
            }
            _ => {
                if let Some(typed) = text.as_deref().filter(|_| !command) {
                    self.insert(typed);
                    return Some(Typed::Changed);
                }
            }
        }
        if self.anchor == Some(self.caret) {
            self.anchor = None;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Modifiers;

    /// Every character ten wide.
    fn tens(run: &[char]) -> f32 {
        run.len() as f32 * 10.0
    }

    fn cut(text: &str, room: f32) -> Vec<String> {
        let chars: Vec<char> = text.chars().collect();
        wrap(&chars, room, tens).iter().map(|l| chars[l.from..l.to].iter().collect()).collect()
    }

    fn key(key: Key, text: Option<&str>, shift: bool) -> Input {
        Input::Key { key, text: text.map(str::to_string), modifiers: Modifiers { shift, ..Default::default() }, letter: None }
    }

    #[test]
    fn lines_are_cut_at_words_at_line_breaks_and_inside_a_word_too_long() {
        assert_eq!(cut("", 100.0), [""]);
        assert_eq!(cut("one two", 100.0), ["one two"]);
        // The space a line ends with hangs past its edge; the next word starts the next line.
        assert_eq!(cut("one two three four", 100.0), ["one two ", "three four"]);
        assert_eq!(cut("one two   three", 70.0), ["one two   ", "three"]);
        // Paragraphs are kept, empty ones too, and a break at the very end is a line to type on.
        assert_eq!(cut("a\n\nb\n", 100.0), ["a", "", "b", ""]);
        // A word wider than a line goes on as far as it has to, and what follows shares its last line.
        assert_eq!(cut("abcdefghijklmnopqrstuvwxy z", 100.0), ["abcdefghij", "klmnopqrst", "uvwxy z"]);
        assert_eq!(cut("hi abcdefghijklmno", 100.0), ["hi ", "abcdefghij", "klmno"]);
        // Every character is on exactly one line, the breaks between them.
        let text: Vec<char> = "The quick brown fox\njumps over the lazy dog, again and again and again.\n\nEnd".chars().collect();
        let lines = wrap(&text, 130.0, tens);
        assert_eq!(lines[0].from, 0);
        for pair in lines.windows(2) {
            assert_eq!(pair[1].from, pair[0].to + pair[0].hard as usize, "{pair:?}");
        }
        assert_eq!(lines.last().unwrap().to, text.len());
        assert!(lines.iter().all(|l| text[l.from..l.to].iter().collect::<String>().trim_end().len() <= 13));
    }

    /// A key, a picture as text, a page of Japanese: no space in it. Cutting it into lines
    /// measured all that was left of it at every line.
    #[test]
    fn a_long_text_without_a_space_is_measured_a_line_at_a_time() {
        let text: Vec<char> = (0..20_000u32).map(|i| char::from(b'a' + (i % 26) as u8)).collect();
        let (mut measured, mut longest) = (0usize, 0usize);
        let lines = wrap(&text, 500.0, |run| {
            measured += run.len();
            longest = longest.max(run.len());
            tens(run)
        });
        assert_eq!(lines.len(), 400);
        assert!(lines.iter().all(|l| l.to - l.from == 50));
        assert!(longest <= 128, "{longest} characters measured at once");
        assert!(measured <= text.len() * 20, "{measured} characters measured for {}", text.len());
        // After a word, and before one.
        let lines = wrap(&"see ".chars().chain(text[..120].iter().copied()).chain(" it".chars()).collect::<Vec<_>>(), 500.0, tens);
        assert_eq!(lines.iter().map(|l| l.to - l.from).collect::<Vec<_>>(), [4, 50, 50, 23]);
    }

    /// Drawn: no picture is kept of what is only measured (18 GB of them for 20000 letters).
    #[test]
    fn a_long_text_pasted_makes_pictures_of_what_is_in_sight() {
        let Some((gl, mut p)) = Gl::new().ok().and_then(|gl| Painter::new(&gl).ok().map(|p| (gl, p))) else {
            eprintln!("no GL on this machine: not tried");
            return;
        };
        let mut area = Area { focused: true, ..Area::default() };
        area.insert(&"\u{65e5}\u{672c}\u{8a9e}abc".repeat(500));
        let mut field = super::super::Field::default();
        field.set(area.text.clone());
        p.begin(&gl, (1100, 760), 1.0, theme::ground());
        area.draw(&mut p, &gl, Rect::new(20.0, 20.0, 1000.0, 400.0));
        field.draw(&mut p, &gl, Rect::new(20.0, 500.0, 1000.0, 62.0));
        assert!(p.pictures() <= 16, "{} pictures", p.pictures());
    }

    /// The caret as it is drawn: on neither of the letters it stands between, on every line --
    /// the first, a wrapped one, an empty one, the last -- and a press there puts it there.
    #[test]
    fn a_box_s_caret_is_drawn_between_two_letters_and_on_neither() {
        let Some((gl, mut p)) = Gl::new().ok().and_then(|gl| Painter::new(&gl).ok().map(|p| (gl, p))) else {
            eprintln!("no GL on this machine: not tried");
            return;
        };
        use glow::HasContext;
        let g = gl.api();
        let (w, h) = (400usize, 400usize);
        unsafe {
            let picture = g.create_texture().unwrap();
            g.bind_texture(glow::TEXTURE_2D, Some(picture));
            g.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, w as i32, h as i32, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
            let framebuffer = g.create_framebuffer().unwrap();
            g.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
            g.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(picture), 0);
            g.viewport(0, 0, w as i32, h as i32);
        }
        let mut drawn = |area: &mut Area| {
            p.begin(&gl, (w as u32, h as u32), 1.0, [0.0, 0.0, 0.0, 1.0]);
            area.draw(&mut p, &gl, Rect::new(0.0, 0.0, w as f32, h as f32));
            let mut pixels = vec![0u8; w * h * 4];
            unsafe { g.read_pixels(0, 0, w as i32, h as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut pixels))) };
            pixels
        };
        let line_height = Area::line_height(theme::ROW_EM);
        let pad = (Area::HEIGHT - line_height) * 0.5;
        // The columns in which two pictures differ, over the middle of a line.
        let columns = |a: &[u8], b: &[u8], row: usize| -> Vec<usize> {
            let top = pad + row as f32 * line_height;
            let rows = (top + line_height * 0.25) as usize..(top + line_height * 0.75) as usize;
            (0..w).filter(|x| rows.clone().any(|y| (0..3).any(|c| a[(y * w + x) * 4 + c].abs_diff(b[(y * w + x) * 4 + c]) > 40))).collect()
        };
        // Letters with straight sides, which a font gives room on both.
        let text = "HIN IH  NIH HIHI NIHIN HINI IHN\n\n  IHI NH\nHINIH";
        let mut area = Area::default();
        area.set(text);
        let blank = drawn(&mut Area::default());
        let mut rows = Vec::new();
        for caret in 0..=text.chars().count() {
            area.caret = caret;
            area.anchor = None;
            area.focused = false;
            drawn(&mut area);
            let plain = drawn(&mut area);
            area.focused = true;
            let with = drawn(&mut area);
            let lines = area.cut.as_ref().unwrap().3.clone();
            let row = line_of(&lines, caret);
            rows.push(row);
            let (ink, bar) = (columns(&plain, &blank, row), columns(&plain, &with, row));
            assert!(bar.len() == 2 && bar[1] == bar[0] + 1, "at {caret}, line {row}: {bar:?}");
            assert!(!ink.iter().any(|x| (bar[0] - 1..=bar[1] + 1).contains(x)), "at {caret}, line {row}: the bar at {bar:?} is on a letter: {:?}", ink.iter().filter(|x| x.abs_diff(bar[0]) < 14).collect::<Vec<_>>());
            // Right after a letter: tight to it, a space or the end following.
            if caret > lines[row].from && !text[..caret].ends_with(' ') {
                let end = ink.iter().rev().find(|&&x| x < bar[0]).unwrap();
                assert!(bar[0] - end <= 5, "at {caret}, line {row}: the bar at {bar:?}, the letter's end at {end}");
            }
            // Pressed where the bar is, it stays.
            area.caret = 0;
            area.aims.push(Aim::Press { x: bar[1] as f32, y: pad + (row as f32 + 0.5) * line_height, clicks: 1, extend: false });
            drawn(&mut area);
            assert_eq!(area.caret, caret, "pressed at {bar:?} on line {row}");
            area.last_press = None;
            // Chosen from there to the line's end, the wash begins at the bar.
            let end = lines[row].to;
            if caret < end {
                area.focused = false;
                (area.anchor, area.caret) = (Some(caret), end);
                let wash = drawn(&mut area);
                let from = (0..w).find(|x| {
                    let y = (pad + row as f32 * line_height + line_height * 0.12) as usize;
                    (0..3).any(|c| wash[(y * w + x) * 4 + c].abs_diff(plain[(y * w + x) * 4 + c]) > 8)
                });
                assert!(from.is_some_and(|from| from.abs_diff(bar[1]) <= 3), "chosen from {caret}: the wash from {from:?}, the bar at {bar:?}");
            }
        }
        rows.dedup();
        assert!(rows.len() >= 5 && rows.windows(2).all(|r| r[1] == r[0] + 1), "a wrapped line, an empty one and more: {rows:?}");
    }

    #[test]
    fn the_caret_is_on_the_line_it_types_into() {
        let text: Vec<char> = "one two three four\nfive".chars().collect();
        let lines = wrap(&text, 100.0, tens);
        assert_eq!(lines.len(), 3);
        assert_eq!(line_of(&lines, 0), 0);
        assert_eq!(line_of(&lines, 7), 0);
        // Where the first line was wrapped: the start of the second.
        assert_eq!(line_of(&lines, 8), 1);
        // Before the line break: still the second; after it, the third.
        assert_eq!(line_of(&lines, 18), 1);
        assert_eq!(line_of(&lines, 19), 2);
        assert_eq!(line_of(&lines, 23), 2);
    }

    #[test]
    fn a_box_too_full_turns_only_to_keep_the_caret_in_sight() {
        // Twenty lines, eight shown, each 20 high.
        assert_eq!(turned(0.0, 3, 20, 8, 20.0), 0.0);
        assert_eq!(turned(0.0, 8, 20, 8, 20.0), 20.0);
        assert_eq!(turned(0.0, 19, 20, 8, 20.0), 240.0);
        // In sight already: left as the wheel put it.
        assert_eq!(turned(100.0, 9, 20, 8, 20.0), 100.0);
        assert_eq!(turned(100.0, 2, 20, 8, 20.0), 40.0);
        // Fewer lines than are shown: never turned.
        assert_eq!(turned(60.0, 2, 3, 8, 20.0), 0.0);
    }

    #[test]
    fn enter_is_the_applications_and_shift_enter_a_new_line() {
        let mut area = Area { focused: true, ..Area::default() };
        assert_eq!(area.input(&key(Key::Char('h'), Some("hi"), false)), Some(Typed::Changed));
        assert_eq!(area.input(&key(Key::Enter, Some("\r"), true)), Some(Typed::Changed));
        assert_eq!(area.input(&key(Key::Char('y'), Some("you"), false)), Some(Typed::Changed));
        assert_eq!(area.text, "hi\nyou");
        assert_eq!(area.input(&key(Key::Enter, Some("\r"), false)), Some(Typed::Entered));
        assert_eq!(area.text, "hi\nyou", "Enter itself types nothing");
        // Not focused, nothing is typed.
        area.focused = false;
        assert_eq!(area.input(&key(Key::Char('x'), Some("x"), false)), None);
        assert_eq!(area.text, "hi\nyou");
    }

    #[test]
    fn what_is_pasted_keeps_its_paragraphs() {
        let mut area = Area { focused: true, ..Area::default() };
        area.insert("First.\r\n\r\nSecond,\rthird\u{2029}fourth\tend");
        assert_eq!(area.text, "First.\n\nSecond,\nthird\nfourth end");
        // In place of what is chosen, the caret after it.
        area.select_all();
        area.insert("a\nb");
        assert_eq!(area.text, "a\nb");
        area.insert("!");
        assert_eq!(area.text, "a\nb!");
    }

    #[test]
    fn an_emoji_of_several_characters_is_one() {
        let flag = "\u{1F1EE}\u{1F1E9}";
        let mut area = Area { focused: true, ..Area::default() };
        area.set(format!("a{flag}{flag}"));
        area.input(&key(Key::Left, None, false));
        assert_eq!(area.caret, 3);
        assert_eq!(area.input(&key(Key::Backspace, None, false)), Some(Typed::Changed));
        assert_eq!(area.input(&key(Key::Delete, None, false)), Some(Typed::Changed));
        assert_eq!(area.text, "a");
    }

    #[test]
    fn control_moves_by_words_across_lines_and_command_to_the_line_s_ends() {
        let mut area = Area { focused: true, ..Area::default() };
        area.set("one two\nthree");
        let held = |key: Key, modifiers: Modifiers| Input::Key { key, text: None, modifiers, letter: None };
        let control = Modifiers { control: true, ..Default::default() };
        let mut at = |key: Key, modifiers: Modifiers| {
            area.input(&held(key, modifiers));
            (area.caret, area.selected_text())
        };
        assert_eq!(at(Key::Left, control), (8, None));
        assert_eq!(at(Key::Left, control), (4, None), "over the line break");
        assert_eq!(at(Key::Right, Modifiers { shift: true, ..control }), (7, Some("two".into())));
        // From what is chosen, on from its near end, and nothing chosen any more.
        assert_eq!(at(Key::Left, control), (0, None));
        let command = Modifiers { command: true, ..control };
        assert_eq!(at(Key::Right, command), (7, None));
        assert_eq!(at(Key::Left, command), (0, None));
        assert_eq!(at(Key::Right, Modifiers { shift: true, ..control }), (3, Some("one".into())));
        assert_eq!(at(Key::Right, command), (7, None), "the line's end, not that of what was chosen");
    }

    #[test]
    fn the_keys_move_choose_and_take_out_across_lines() {
        let mut area = Area { focused: true, ..Area::default() };
        area.set("ab\ncd");
        // No lines cut yet (nothing drawn): Home and End go by the paragraph.
        assert_eq!(area.input(&key(Key::Home, None, false)), None);
        assert_eq!(area.caret, 3);
        area.input(&key(Key::Left, None, false));
        assert_eq!(area.caret, 2, "over the line break");
        area.input(&key(Key::Home, None, true));
        assert_eq!(area.selected_text().as_deref(), Some("ab"));
        assert_eq!(area.input(&key(Key::Backspace, None, false)), Some(Typed::Changed));
        assert_eq!(area.text, "\ncd");
        assert_eq!(area.input(&key(Key::Delete, None, false)), Some(Typed::Changed));
        assert_eq!(area.text, "cd", "the line break is a character to take out");
        area.input(&key(Key::End, None, false));
        assert_eq!(area.caret, 2);
        // A very long text is taken whole.
        let long = "word ".repeat(20_000);
        area.set(long.clone());
        area.input(&key(Key::Char('!'), Some("!"), false));
        assert_eq!(area.text.len(), long.len() + 1);
    }
}
