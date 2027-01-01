//! The first widgets: a list, a grid of posters, tabs, a text field and a button.
//!
//! Each is a little state and two calls. `draw` is given a rectangle every frame and
//! remembers where it put things; `input` is given what the buddy did and answers with what
//! came of it -- a row chosen, a tab changed -- using those remembered places for the pointer.
//! All of them work from the keys alone, because a controller's pad arrives as arrow keys and
//! a Beam Pro has no pointer that hovers.
//!
//! Which widget the keys are going to is the application's to decide: it sets `focused` on
//! the one, and gives key input to that one only.

use spatiand_render::panel::keep_in_view;

use super::{theme, Input, Painter, Rect, Texture};
use crate::{Gl, Key};

/// The pointer over a list's rows, a grid's or a shelf's tiles: what it is on is found again every
/// time they are drawn, for they move under a pointer that rests -- the wheel turns them, others
/// come in above them -- and a press is on what is under it now.
#[derive(Debug, Default)]
struct Under {
    /// Where the pointer is, as last told.
    at: Option<(f32, f32)>,
    hover: Option<usize>,
    /// What the button went down on: its index, and its name ([`name_mark`]).
    pressed: Option<(usize, u64)>,
    /// The name of each of those drawn, by its index.
    names: Vec<(usize, u64)>,
}

/// A row's or a tile's name, as a number to know it by.
fn name_mark(name: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    name.hash(&mut hasher);
    hasher.finish()
}

impl Under {
    /// `placed` drawn, each called what `name` says: what is under the pointer now, and whether
    /// what is pressed is still the one of its index. If it is not it is not pressed any more: let
    /// go of, the press would choose what has come in its place.
    fn drawn<'a>(&mut self, placed: &[(usize, Rect)], hover: impl Fn(f32, f32) -> Option<usize>, name: impl Fn(usize) -> Option<&'a str>) {
        self.names = placed.iter().filter_map(|&(index, _)| Some((index, name_mark(name(index)?)))).collect();
        self.hover = self.at.and_then(|(x, y)| hover(x, y));
        self.pressed = self.pressed.filter(|&(index, mark)| name(index).is_some_and(|n| name_mark(n) == mark));
    }

    fn moved(&mut self, at: (f32, f32), hover: Option<usize>) {
        self.at = Some(at);
        self.hover = hover;
    }

    fn left(&mut self) {
        self.at = None;
        self.hover = None;
        self.pressed = None;
    }

    /// The button gone down: on this one, if it is on one.
    fn press(&mut self) -> Option<usize> {
        self.pressed = self.names.iter().find(|(index, _)| Some(*index) == self.hover).copied();
        self.hover
    }

    /// The button let go of: what was pressed, if it is on it still.
    fn released(&mut self) -> Option<usize> {
        let (index, _) = self.pressed.take()?;
        (self.hover == Some(index)).then_some(index)
    }
}

// --- list ---

/// One line of a list: the room's own row (`crates/spatiand/src/menu.rs`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Row {
    pub label: String,
    /// Set to the right, in blue: a status rather than a name.
    pub trailing: Option<String>,
    /// The name of the group the rows under it belong to: small, dim, never chosen.
    pub heading: bool,
    /// Drawn before the label: what kind of place, or thing, the row is.
    pub icon: Option<super::Icon>,
    /// Drawn before the label in place of an icon: a picture of its own (an application's).
    pub picture: Option<super::Texture>,
}

impl Row {
    /// The same row with a picture before its label, where an icon would be.
    pub fn picture(mut self, picture: super::Texture) -> Row {
        self.picture = Some(picture);
        self
    }

    pub fn new(label: impl Into<String>) -> Row {
        Row { label: label.into(), ..Row::default() }
    }

    pub fn with(label: impl Into<String>, trailing: impl Into<String>) -> Row {
        Row { label: label.into(), trailing: Some(trailing.into()), ..Row::default() }
    }

    pub fn heading(label: impl Into<String>) -> Row {
        Row { label: label.into(), heading: true, ..Row::default() }
    }

    /// The same row with an icon before its label.
    pub fn icon(mut self, icon: super::Icon) -> Row {
        self.icon = Some(icon);
        self
    }
}

/// A column of rows, one of them selected, scrolling when there are more than fit.
#[derive(Debug, Default)]
pub struct List {
    pub cursor: usize,
    pub focused: bool,
    first: usize,
    area: Rect,
    /// Where each row drawn last frame is, by its index.
    placed: Vec<(usize, Rect)>,
    headings: Vec<bool>,
    under: Under,
    /// Wheel movement not yet enough to move a row.
    wheel: f32,
    /// The pointer is somewhere in the list, on a row or not (a heading, the gap between two).
    over: bool,
    /// The cursor is a mark -- where one is, as in a side list of places -- and not what the
    /// wheel moves: the wheel turns the list alone, and the list is brought back to the cursor
    /// only when the cursor is put somewhere else. Without this the cursor comes with the list
    /// as it turns, which is what a list chosen from by keys or a pad wants.
    pub roams: bool,
    /// With `roams`: the wheel has turned the list away from the cursor, which was this.
    roamed: Option<usize>,
}

impl List {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        self.area.contains(x, y)
    }

    /// The row under the pointer, as last told.
    pub fn hovered(&self) -> Option<usize> {
        self.under.hover
    }

    /// Where a row was drawn last, if it was on show: for what is drawn beside it (a menu's
    /// submenu) or over its end (a button of its own).
    pub fn row_rect(&self, index: usize) -> Option<Rect> {
        self.placed.iter().find(|(i, _)| *i == index).map(|(_, r)| *r)
    }

    pub fn draw(&mut self, p: &mut Painter, gl: &Gl, rect: Rect, rows: &[Row]) {
        self.area = rect;
        self.headings = rows.iter().map(|r| r.heading).collect();
        self.cursor = self.cursor.min(rows.len().saturating_sub(1));
        self.settle(1);
        let per_row = theme::ROW_HEIGHT + theme::ROW_GAP;
        let visible = (((rect.h + theme::ROW_GAP) / per_row).floor() as usize).min(rows.len());
        // Turned away from the cursor by the wheel, the list stays where it was turned to
        // until the cursor is moved.
        if self.roamed.is_some_and(|was| was != self.cursor) {
            self.roamed = None;
        }
        if self.roamed.is_some() {
            self.first = self.first.min(rows.len().saturating_sub(visible));
        } else {
            self.first = keep_in_view(self.first, self.cursor, visible, rows.len());
        }
        let scrolls = rows.len() > visible;
        let width = rect.w - if scrolls { theme::SCROLL_WIDTH + 12.0 } else { 0.0 };
        self.placed = (self.first..self.first + visible).enumerate().map(|(slot, index)| (index, Rect::new(rect.x, rect.y + slot as f32 * per_row, width, theme::ROW_HEIGHT))).collect();
        let mut under = std::mem::take(&mut self.under);
        under.drawn(&self.placed, |x, y| self.row_at(x, y), |index| rows.get(index).map(|row| row.label.as_str()));
        self.under = under;
        self.over = self.under.at.map_or(self.over, |(x, y)| rect.contains(x, y));
        for &(index, at) in &self.placed {
            let row = &rows[index];
            let text = Rect { x: at.x + theme::ROW_INSET, w: at.w - theme::ROW_INSET * 2.0, ..at };
            if row.heading {
                // Sitting low in its row, so it reads as belonging to what is under it.
                let low = Rect { y: at.y + at.h * 0.3, h: at.h * 0.7, ..text };
                p.label(gl, &row.label, low, theme::FOOTER_EM, theme::ink_hint(), 0.0);
                continue;
            }
            let selected = index == self.cursor;
            if selected {
                let wash = if self.focused { theme::selected() } else { theme::selected_away() };
                p.fill(gl, at, theme::ROW_RADIUS, wash);
            } else if self.under.hover == Some(index) {
                p.fill(gl, at, theme::ROW_RADIUS, theme::hover());
            }
            let mut label = text;
            if let Some(trailing) = row.trailing.as_deref() {
                let taken = p.label(gl, trailing, text, theme::ROW_EM * 0.8, theme::ink_trailing(), 1.0);
                label.w = (label.w - taken - 24.0).max(0.0);
            }
            let ink = if selected { theme::ink() } else { theme::ink_row() };
            if let Some(picture) = row.picture {
                // A picture is its own colours, a little larger than an icon's mark.
                let side = (theme::ROW_EM * 1.15).min(at.h - 6.0);
                let mark = Rect::new(label.x - 2.0, at.y + (at.h - side) * 0.5, side, side);
                p.image(gl, picture, mark, [0.0, 0.0, 1.0, 1.0], 0.0, [1.0, 1.0, 1.0, 1.0], false);
                label.x += side + 14.0;
                label.w = (label.w - side - 14.0).max(0.0);
            } else if let Some(icon) = row.icon {
                let side = theme::ROW_EM * 0.95;
                let mark = Rect::new(label.x, at.y + (at.h - side) * 0.5, side, side);
                super::icons::draw(p, gl, icon, mark, if selected { theme::mark() } else { theme::ink_detail() });
                label.x += side + 18.0;
                label.w = (label.w - side - 18.0).max(0.0);
            }
            p.label(gl, &row.label, label, theme::ROW_EM, ink, 0.0);
        }
        if scrolls && visible > 0 {
            let track = Rect::new(rect.right() - theme::SCROLL_WIDTH, rect.y, theme::SCROLL_WIDTH, visible as f32 * per_row - theme::ROW_GAP);
            super::look::scrollbar(p, gl, track, visible as f32, rows.len() as f32, self.first as f32);
        }
    }

    /// Move the cursor off a heading, onwards in `direction` and back if there is nothing there.
    fn settle(&mut self, direction: isize) {
        let total = self.headings.len();
        let heading = |i: usize| self.headings.get(i).copied().unwrap_or(false);
        let mut at = self.cursor as isize;
        while at >= 0 && (at as usize) < total && heading(at as usize) {
            at += direction;
        }
        if at < 0 || at as usize >= total {
            at = self.cursor as isize;
            while at >= 0 && (at as usize) < total && heading(at as usize) {
                at -= direction;
            }
        }
        if at >= 0 && (at as usize) < total {
            self.cursor = at as usize;
        }
    }

    fn step(&mut self, by: isize) {
        let total = self.headings.len() as isize;
        if total == 0 {
            return;
        }
        self.cursor = (self.cursor as isize + by).clamp(0, total - 1) as usize;
        self.settle(by.signum());
    }

    /// The row drawn at a point, if one that can be chosen is: for what the list does not
    /// itself act on (a secondary click's menu). By where the rows were last drawn, so it holds
    /// however far the list is scrolled.
    pub fn row_under(&self, x: f32, y: f32) -> Option<usize> {
        self.row_at(x, y)
    }

    fn row_at(&self, x: f32, y: f32) -> Option<usize> {
        let (index, _) = self.placed.iter().find(|(_, rect)| rect.contains(x, y))?;
        (!self.headings.get(*index).copied().unwrap_or(false)).then_some(*index)
    }

    /// Returns the row chosen, if this chose one.
    pub fn input(&mut self, input: &Input) -> Option<usize> {
        match input {
            Input::Pointer { x, y } => {
                self.under.moved((*x, *y), self.row_at(*x, *y));
                self.over = self.area.contains(*x, *y);
            }
            Input::PointerLeft => {
                self.under.left();
                self.over = false;
            }
            Input::Press { pressed: true, .. } => {
                if let Some(row) = self.under.press() {
                    self.cursor = row;
                }
            }
            // Chosen on letting go over the row that was pressed, like a button anywhere.
            Input::Press { pressed: false, .. } => return self.under.released(),
            // Anywhere in the list: over a heading or between two rows it turns as well (it
            // did not, which in a side list with headings was every few tries).
            Input::Scroll { dy, .. } if self.over || self.under.hover.is_some() || self.focused => {
                self.wheel += dy;
                let per_row = theme::ROW_HEIGHT + theme::ROW_GAP;
                let rows = (self.wheel / per_row).trunc();
                if rows != 0.0 {
                    self.wheel -= rows * per_row;
                    let last = self.headings.len().saturating_sub(self.placed.len().max(1));
                    self.first = (self.first as isize + rows as isize).clamp(0, last as isize) as usize;
                    if self.roams {
                        self.roamed = Some(self.cursor);
                    } else {
                        // The cursor comes with the list rather than dragging it back.
                        self.cursor = self.cursor.clamp(self.first, self.first + self.placed.len().saturating_sub(1));
                        self.settle(rows.signum() as isize);
                    }
                }
            }
            Input::Key { key, .. } if self.focused => match key {
                Key::Up => self.step(-1),
                Key::Down => self.step(1),
                Key::PageUp => self.step(-(self.placed.len().max(1) as isize)),
                Key::PageDown => self.step(self.placed.len().max(1) as isize),
                Key::Home => {
                    self.cursor = 0;
                    self.settle(1);
                }
                Key::End => {
                    self.cursor = self.headings.len().saturating_sub(1);
                    self.settle(-1);
                }
                Key::Enter if !self.headings.is_empty() => return Some(self.cursor),
                _ => {}
            },
            _ => {}
        }
        None
    }
}

#[cfg(test)]
mod list_tests {
    use super::*;
    use crate::Modifiers;

    pub(super) fn painter() -> Option<(Gl, Painter)> {
        let made = Gl::new().ok().and_then(|gl| Painter::new(&gl).ok().map(|p| (gl, p)));
        if made.is_none() {
            eprintln!("no GL on this machine: not tried");
        }
        made
    }

    fn press(pressed: bool) -> Input {
        Input::Press { pressed, modifiers: Modifiers::default() }
    }

    fn rows(from: usize, to: usize) -> Vec<Row> {
        (from..to).map(|n| Row::new(format!("file {n}"))).collect()
    }

    const ALL: Rect = Rect::new(0.0, 0.0, 600.0, 400.0);

    /// The wheel turned under a pointer that rests: the row pressed is the one there now. It was
    /// the row that had been there, by now out of sight.
    #[test]
    fn a_press_after_the_wheel_is_on_the_row_there_now() {
        let Some((gl, mut p)) = painter() else { return };
        p.begin(&gl, (600, 400), 1.0, theme::ground());
        let rows = rows(0, 100);
        let mut list = List { roams: true, ..List::default() };
        list.draw(&mut p, &gl, ALL, &rows);
        list.input(&Input::Pointer { x: 100.0, y: 80.0 });
        let at = list.hovered().unwrap();
        list.input(&Input::Scroll { dx: 0.0, dy: (theme::ROW_HEIGHT + theme::ROW_GAP) * 20.0 });
        list.draw(&mut p, &gl, ALL, &rows);
        assert_eq!(list.row_under(100.0, 80.0), Some(at + 20));
        list.input(&press(true));
        assert_eq!(list.cursor, at + 20);
        assert_eq!(list.input(&press(false)), Some(at + 20));

        // A grid's tiles and a shelf's, the same.
        let tiles: Vec<Tile> = (0..200).map(|n| Tile { title: format!("film {n}"), ..Tile::default() }).collect();
        let mut grid = Grid::default();
        grid.draw(&mut p, &gl, ALL, &tiles);
        grid.input(&Input::Pointer { x: 100.0, y: 80.0 });
        grid.input(&Input::Scroll { dx: 0.0, dy: 4000.0 });
        grid.draw(&mut p, &gl, ALL, &tiles);
        grid.input(&press(true));
        let chosen = grid.input(&press(false)).unwrap();
        assert!(grid.in_view().contains(&chosen), "{chosen} of {:?}", grid.in_view());
        let mut strip = Strip::default();
        strip.draw(&mut p, &gl, ALL, &tiles, 200.0);
        strip.input(&Input::Pointer { x: 100.0, y: 80.0 });
        strip.input(&Input::Scroll { dx: 0.0, dy: 2000.0 });
        strip.draw(&mut p, &gl, ALL, &tiles, 200.0);
        strip.input(&press(true));
        let chosen = strip.input(&press(false)).unwrap();
        assert!(strip.in_view().contains(&chosen), "{chosen} of {:?}", strip.in_view());
    }

    /// A window too low for a single row: the wheel and Enter choose one there is all the same. The
    /// cursor went past the last, and a program that looked up what was chosen ended.
    #[test]
    fn the_wheel_in_a_list_with_no_row_on_show_keeps_the_cursor_on_one() {
        let mut list = List { focused: true, headings: vec![false; 5], ..List::default() };
        list.input(&Input::Scroll { dx: 0.0, dy: 100_000.0 });
        assert_eq!(list.input(&Input::Key { key: Key::Enter, text: None, modifiers: Modifiers::default(), letter: None }), Some(4));
    }

    /// Rows that come in above a row being pressed: what is let go of is another row, and neither
    /// is chosen.
    #[test]
    fn a_row_that_moved_from_under_a_press_is_not_the_one_that_came_there() {
        let Some((gl, mut p)) = painter() else { return };
        p.begin(&gl, (600, 400), 1.0, theme::ground());
        let mut list = List::default();
        list.draw(&mut p, &gl, ALL, &rows(3, 20));
        list.input(&Input::Pointer { x: 100.0, y: 80.0 });
        list.input(&press(true));
        list.draw(&mut p, &gl, ALL, &rows(0, 20));
        assert_eq!(list.input(&press(false)), None);
        // What changes beside its name -- how far a copy has come -- lets it be.
        list.input(&press(true));
        let changed: Vec<Row> = rows(0, 20).into_iter().map(|row| Row { trailing: Some("40 %".into()), ..row }).collect();
        list.draw(&mut p, &gl, ALL, &changed);
        assert_eq!(list.input(&press(false)), list.row_under(100.0, 80.0));
        let tiles = |from: usize| -> Vec<Tile> { (from..60).map(|n| Tile { title: format!("film {n}"), ..Tile::default() }).collect() };
        let mut grid = Grid::default();
        grid.draw(&mut p, &gl, ALL, &tiles(3));
        grid.input(&Input::Pointer { x: 100.0, y: 80.0 });
        grid.input(&press(true));
        grid.draw(&mut p, &gl, ALL, &tiles(0));
        assert_eq!(grid.input(&press(false)), None);
    }
}

// --- grid ---

/// The shape of a grid's pictures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Shape {
    /// A film's poster, two wide to three tall.
    #[default]
    Tall,
    /// A frame of the thing itself, sixteen to nine.
    Wide,
    Square,
}

impl Shape {
    /// Width over height.
    pub fn aspect(self) -> f32 {
        match self {
            Shape::Tall => 2.0 / 3.0,
            Shape::Wide => 16.0 / 9.0,
            Shape::Square => 1.0,
        }
    }

    /// The shape most of these pictures are, by their own width over height: a library of
    /// posters is shown as posters and a folder of episodes' frames as frames, whichever
    /// server either came from. With nothing to go on, `fallback`.
    pub fn of(aspects: impl IntoIterator<Item = f32>, fallback: Shape) -> Shape {
        let (mut tall, mut wide, mut square) = (0usize, 0usize, 0usize);
        for aspect in aspects {
            if aspect < 0.85 {
                tall += 1;
            } else if aspect > 1.2 {
                wide += 1;
            } else {
                square += 1;
            }
        }
        if tall + wide + square == 0 {
            fallback
        } else if tall >= wide && tall >= square {
            Shape::Tall
        } else if wide >= square {
            Shape::Wide
        } else {
            Shape::Square
        }
    }

    /// How wide a tile of this shape would like to be.
    fn width(self) -> f32 {
        match self {
            Shape::Tall => 200.0,
            Shape::Wide => 330.0,
            Shape::Square => 220.0,
        }
    }
}

/// One thing in a grid.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Tile {
    pub title: String,
    /// A second, dimmer line: a year, a count, how long.
    pub detail: Option<String>,
    /// Its picture, once there is one.
    pub picture: Option<Texture>,
    /// How far through it the buddy is, 0 to 1, drawn as a bar along the picture's foot.
    pub progress: Option<f32>,
    /// What stands where its picture would be, for a tile that will never have one: a
    /// mark, in place of the first letter of its name.
    pub glyph: Option<String>,
    /// The colours of that place, top and foot, for a tile that is a kind of thing rather
    /// than a thing: the room's dim blue otherwise.
    pub tint: Option<([f32; 4], [f32; 4])>,
    /// An icon in place of the picture, for a tile that is a kind of thing -- a folder.
    pub icon: Option<super::Icon>,
}

/// A grid of pictures with their names under them, scrolling by the row.
#[derive(Debug, Default)]
pub struct Grid {
    pub cursor: usize,
    pub focused: bool,
    pub shape: Shape,
    /// How far down the content the top of the view is, in logical pixels.
    scroll: f32,
    area: Rect,
    columns: usize,
    row_height: f32,
    total: usize,
    placed: Vec<(usize, Rect)>,
    under: Under,
}

const CAPTION: f32 = theme::ROW_EM * 0.72;
const CAPTION_DETAIL: f32 = theme::FOOTER_EM * 0.92;
/// The room a tile's two lines of words take under its picture.
const CAPTION_ROOM: f32 = CAPTION * 1.4 + CAPTION_DETAIL * 1.4 + 10.0;

/// One tile: its picture, `picture` tall, and its words under it. The one the cursor is on
/// stands in a ring of the room's blue with light spilling from it -- found at a glance from
/// across a room, which a faint wash is not.
#[allow(clippy::too_many_arguments)]
fn draw_tile(p: &mut Painter, gl: &Gl, cell: Rect, picture: f32, tile: &Tile, selected: bool, focused: bool, hover: bool) {
    let frame = Rect { h: picture, ..cell };
    if selected && focused {
        p.glow(gl, frame, theme::ROW_RADIUS, theme::glow(0.42), 22.0);
        p.fill(gl, frame.inset(-3.0), theme::ROW_RADIUS + 3.0, theme::mark());
    } else if selected {
        p.fill(gl, frame.inset(-2.0), theme::ROW_RADIUS + 2.0, theme::wash(0.28));
    } else if hover {
        p.fill(gl, frame.inset(-2.0), theme::ROW_RADIUS + 2.0, theme::wash(0.16));
    }
    match tile.picture {
        // In its own colours: a picture is not ink, and multiplied by `theme::ink()` it was
        // drawn nearly black in the light look.
        Some(texture) => p.cover(gl, texture, frame, theme::ROW_RADIUS, [1.0, 1.0, 1.0, 1.0]),
        None => {
            // Its name, large, where its picture will be: a tile that is still loading, or
            // has no picture, says what it is rather than being a grey box among grey boxes.
            p.fill(gl, frame, theme::ROW_RADIUS, theme::ground());
            let (top, foot) = tile.tint.unwrap_or(TILE_TINT);
            p.gradient(gl, frame, theme::ROW_RADIUS, top, foot);
            let initial: String = match tile.glyph.as_deref() {
                Some(glyph) => glyph.to_string(),
                None => tile.title.chars().find(|c| c.is_alphanumeric()).into_iter().collect::<String>().to_uppercase(),
            };
            // White on a tile's own tint; on the SDK's faint stand-in, a wash of the ground's
            // opposite, which white is not on the light ground.
            let ink = if tile.tint.is_some() { [1.0, 1.0, 1.0, 0.82] } else { theme::wash(0.16) };
            match tile.icon {
                Some(icon) => {
                    let side = picture.min(cell.w) * 0.34;
                    super::icons::draw(p, gl, icon, Rect::new(frame.x + (frame.w - side) * 0.5, frame.y + (frame.h - side) * 0.5, side, side), ink);
                }
                None => {
                    p.label(gl, &initial, frame, picture.min(cell.w) * 0.36, ink, 0.5);
                }
            }
        }
    }
    if let Some(progress) = tile.progress.filter(|p| *p > 0.0) {
        // A shade for the bar to be read against, whatever the picture is.
        p.gradient(gl, Rect { y: frame.bottom() - 46.0, h: 46.0, ..frame }, theme::ROW_RADIUS, [0.0, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 0.6]);
        let bar = Rect::new(frame.x + 12.0, frame.bottom() - 15.0, frame.w - 24.0, 5.0);
        p.fill(gl, bar, 2.5, [1.0, 1.0, 1.0, 0.25]);
        p.fill(gl, Rect { w: bar.w * progress.min(1.0), ..bar }, 2.5, theme::mark());
    }
    let name = Rect::new(cell.x + 4.0, frame.bottom() + 10.0, cell.w - 8.0, CAPTION * 1.4);
    p.label(gl, &tile.title, name, CAPTION, if selected { theme::ink() } else { theme::ink_row() }, 0.0);
    if let Some(detail) = tile.detail.as_deref() {
        let under = Rect { y: name.bottom(), h: CAPTION_DETAIL * 1.4, ..name };
        p.label(gl, detail, under, CAPTION_DETAIL, theme::ink_hint(), 0.0);
    }
}

impl Grid {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        self.area.contains(x, y)
    }

    /// Which tiles are on show, as last drawn and no more: the only ones whose pictures are
    /// worth fetching. Nothing before the first drawing.
    pub fn in_view(&self) -> std::ops::Range<usize> {
        let (first, last) = self.placed.iter().fold((usize::MAX, 0), |(a, b), (i, _)| (a.min(*i), b.max(*i + 1)));
        if first == usize::MAX {
            0..0
        } else {
            first..last
        }
    }

    pub fn draw(&mut self, p: &mut Painter, gl: &Gl, rect: Rect, tiles: &[Tile]) {
        self.area = rect;
        self.total = tiles.len();
        self.cursor = self.cursor.min(tiles.len().saturating_sub(1));
        let gap = theme::TILE_GAP;
        // The selection's wash stands a little proud of the tile, so the tiles stand in from
        // the edge by as much.
        let edge = 12.0;
        let inner = rect.w - edge * 2.0;
        self.columns = (((inner + gap) / (self.shape.width() + gap)).floor() as usize).max(1);
        let width = (inner - gap * (self.columns - 1) as f32) / self.columns as f32;
        let picture = width / self.shape.aspect();
        let caption = CAPTION_ROOM;
        self.row_height = picture + caption + gap;
        let rows = tiles.len().div_ceil(self.columns);
        let content = rows as f32 * self.row_height - gap + edge * 2.0;
        // Only as far as it takes to bring the cursor's row wholly into view.
        let top = (self.cursor / self.columns) as f32 * self.row_height;
        let bottom = top + self.row_height - gap + edge * 2.0;
        if top < self.scroll {
            self.scroll = top;
        } else if bottom > self.scroll + rect.h {
            self.scroll = bottom - rect.h;
        }
        self.scroll = self.scroll.clamp(0.0, (content - rect.h).max(0.0));

        self.placed.clear();
        for index in 0..tiles.len() {
            let (column, row) = (index % self.columns, index / self.columns);
            let cell = Rect::new(
                rect.x + edge + column as f32 * (width + gap),
                rect.y + edge + row as f32 * self.row_height - self.scroll,
                width,
                picture + caption,
            );
            if cell.bottom() < rect.y || cell.y > rect.bottom() {
                continue;
            }
            self.placed.push((index, cell));
        }
        let mut under = std::mem::take(&mut self.under);
        under.drawn(&self.placed, |x, y| self.tile_at(x, y), |index| tiles.get(index).map(|tile| tile.title.as_str()));
        self.under = under;
        p.clip(gl, rect);
        for &(index, cell) in &self.placed {
            draw_tile(p, gl, cell, picture, &tiles[index], index == self.cursor, self.focused, self.under.hover == Some(index));
        }
        p.unclip(gl);
        if content > rect.h {
            let track = Rect::new(rect.right() - theme::SCROLL_WIDTH, rect.y, theme::SCROLL_WIDTH, rect.h);
            super::look::scrollbar(p, gl, track, rect.h, content, self.scroll);
        }
    }

    fn tile_at(&self, x: f32, y: f32) -> Option<usize> {
        if !self.area.contains(x, y) {
            return None;
        }
        self.placed.iter().find(|(_, rect)| rect.contains(x, y)).map(|(index, _)| *index)
    }

    fn step(&mut self, by: isize) {
        if self.total == 0 {
            return;
        }
        self.cursor = (self.cursor as isize + by).clamp(0, self.total as isize - 1) as usize;
    }

    /// Whether a key would take the cursor off the top of the grid, for an application with
    /// something above it to give the keys to.
    /// Back to the first row.
    pub fn top(&mut self) {
        self.scroll = 0.0;
    }

    pub fn at_top(&self) -> bool {
        self.cursor < self.columns.max(1)
    }

    /// Returns the tile chosen, if this chose one.
    pub fn input(&mut self, input: &Input) -> Option<usize> {
        let columns = self.columns.max(1) as isize;
        match input {
            Input::Pointer { x, y } => self.under.moved((*x, *y), self.tile_at(*x, *y)),
            Input::PointerLeft => self.under.left(),
            Input::Press { pressed: true, .. } => {
                if let Some(tile) = self.under.press() {
                    self.cursor = tile;
                }
            }
            Input::Press { pressed: false, .. } => return self.under.released(),
            Input::Scroll { dy, .. } if self.under.hover.is_some() || self.focused => {
                let rows = self.total.div_ceil(self.columns.max(1)) as f32;
                let most = (rows * self.row_height - theme::TILE_GAP + 20.0 - self.area.h).max(0.0);
                self.scroll = (self.scroll + dy).clamp(0.0, most);
                // The cursor comes with the view, or the next frame would drag the view back.
                if self.row_height > 0.0 {
                    let first = (self.scroll / self.row_height).ceil() as usize;
                    let last = (((self.scroll + self.area.h) / self.row_height).floor() as usize).max(first + 1) - 1;
                    let row = (self.cursor / self.columns.max(1)).clamp(first, last);
                    self.cursor = (row * self.columns.max(1) + self.cursor % self.columns.max(1)).min(self.total.saturating_sub(1));
                }
            }
            Input::Key { key, .. } if self.focused => match key {
                Key::Left => self.step(-1),
                Key::Right => self.step(1),
                Key::Up => {
                    if self.cursor as isize >= columns {
                        self.step(-columns)
                    }
                }
                Key::Down => {
                    // Onto a short last row from a column it has not got, too.
                    let last_row = (self.total.saturating_sub(1)) as isize / columns;
                    if (self.cursor as isize) / columns < last_row {
                        self.step(columns)
                    }
                }
                Key::PageUp => self.step(-columns * 3),
                Key::PageDown => self.step(columns * 3),
                Key::Home => self.cursor = 0,
                Key::End => self.cursor = self.total.saturating_sub(1),
                Key::Enter if self.total > 0 => return Some(self.cursor),
                _ => {}
            },
            _ => {}
        }
        None
    }
}

// --- strip ---

/// One row of tiles, going off to the right: a shelf.
#[derive(Debug, Default)]
pub struct Strip {
    pub cursor: usize,
    pub focused: bool,
    pub shape: Shape,
    /// How far along the content the left of the view is.
    scroll: f32,
    area: Rect,
    total: usize,
    placed: Vec<(usize, Rect)>,
    under: Under,
}

impl Strip {
    /// How tall a strip of tiles `width` wide is.
    pub fn height(shape: Shape, width: f32) -> f32 {
        width / shape.aspect() + CAPTION_ROOM + 28.0
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        self.area.contains(x, y)
    }

    /// Which tiles are on show, as last drawn and no more. Nothing before the first drawing.
    pub fn in_view(&self) -> std::ops::Range<usize> {
        let (first, last) = self.placed.iter().fold((usize::MAX, 0), |(a, b), (i, _)| (a.min(*i), b.max(*i + 1)));
        if first == usize::MAX {
            0..0
        } else {
            first..last
        }
    }

    /// Draw `tiles`, each `width` wide, in a row across `rect`.
    pub fn draw(&mut self, p: &mut Painter, gl: &Gl, rect: Rect, tiles: &[Tile], width: f32) {
        self.area = rect;
        self.total = tiles.len();
        self.cursor = self.cursor.min(tiles.len().saturating_sub(1));
        let (gap, edge) = (theme::TILE_GAP, 14.0);
        let picture = width / self.shape.aspect();
        let step = width + gap;
        let content = tiles.len() as f32 * step - gap + edge * 2.0;
        let left = self.cursor as f32 * step;
        if left < self.scroll {
            self.scroll = left;
        } else if left + width + edge * 2.0 > self.scroll + rect.w {
            self.scroll = left + width + edge * 2.0 - rect.w;
        }
        self.scroll = self.scroll.clamp(0.0, (content - rect.w).max(0.0));
        self.placed.clear();
        for index in 0..tiles.len() {
            let cell = Rect::new(rect.x + edge + index as f32 * step - self.scroll, rect.y + edge, width, picture + CAPTION_ROOM);
            if cell.right() < rect.x || cell.x > rect.right() {
                continue;
            }
            self.placed.push((index, cell));
        }
        let mut under = std::mem::take(&mut self.under);
        under.drawn(&self.placed, |x, y| self.tile_at(x, y), |index| tiles.get(index).map(|tile| tile.title.as_str()));
        self.under = under;
        p.clip(gl, rect);
        for &(index, cell) in &self.placed {
            draw_tile(p, gl, cell, picture, &tiles[index], index == self.cursor, self.focused, self.under.hover == Some(index));
        }
        p.unclip(gl);
    }

    fn tile_at(&self, x: f32, y: f32) -> Option<usize> {
        if !self.area.contains(x, y) {
            return None;
        }
        self.placed.iter().find(|(_, rect)| rect.contains(x, y)).map(|(index, _)| *index)
    }

    /// Returns the tile chosen, if this chose one.
    pub fn input(&mut self, input: &Input) -> Option<usize> {
        match input {
            Input::Pointer { x, y } => self.under.moved((*x, *y), self.tile_at(*x, *y)),
            Input::PointerLeft => self.under.left(),
            Input::Press { pressed: true, .. } => {
                if let Some(tile) = self.under.press() {
                    self.cursor = tile;
                }
            }
            Input::Press { pressed: false, .. } => return self.under.released(),
            Input::Scroll { dx, dy } if self.under.hover.is_some() => {
                // A wheel has one direction and a shelf has one too.
                self.scroll = (self.scroll + dx + dy).max(0.0);
                self.cursor = self.placed.iter().map(|(i, _)| *i).min().unwrap_or(self.cursor).max(self.cursor.min(self.placed.iter().map(|(i, _)| *i).max().unwrap_or(0)));
            }
            Input::Key { key, .. } if self.focused => match key {
                Key::Left => self.cursor = self.cursor.saturating_sub(1),
                Key::Right => self.cursor = (self.cursor + 1).min(self.total.saturating_sub(1)),
                Key::Home => self.cursor = 0,
                Key::End => self.cursor = self.total.saturating_sub(1),
                Key::Enter if self.total > 0 => return Some(self.cursor),
                _ => {}
            },
            _ => {}
        }
        None
    }
}

// --- tabs ---

/// A line of names, one of them the one being shown.
#[derive(Debug, Default)]
pub struct Tabs {
    pub active: usize,
    pub focused: bool,
    count: usize,
    placed: Vec<Rect>,
    hover: Option<usize>,
}

impl Tabs {
    /// The height a line of tabs is drawn at.
    pub const HEIGHT: f32 = theme::ROW_HEIGHT;

    pub fn contains(&self, x: f32, y: f32) -> bool {
        self.placed.iter().any(|rect| rect.contains(x, y))
    }

    pub fn draw(&mut self, p: &mut Painter, gl: &Gl, rect: Rect, labels: &[&str]) {
        self.count = labels.len();
        self.active = self.active.min(labels.len().saturating_sub(1));
        self.placed.clear();
        let em = theme::ROW_EM * 0.86;
        let wide = 8192.0 / p.scale();
        let mut x = rect.x;
        for (index, label) in labels.iter().enumerate() {
            let width = p.measure(gl, label, em, wide).0 + theme::ROW_INSET * 2.0;
            let at = Rect::new(x, rect.y, width.min(rect.right() - x), rect.h.min(Self::HEIGHT));
            if at.w <= theme::ROW_INSET {
                break;
            }
            self.placed.push(at);
            let active = index == self.active;
            if active {
                let wash = if self.focused { theme::selected() } else { theme::selected_away() };
                p.fill(gl, at, at.h * 0.5, wash);
            } else if self.hover == Some(index) {
                p.fill(gl, at, at.h * 0.5, theme::hover());
            }
            let ink = if active { theme::ink() } else { theme::ink_row() };
            p.label(gl, label, at, em, ink, 0.5);
            x += width + 8.0;
        }
    }

    /// Returns the tab changed to, if this changed it.
    pub fn input(&mut self, input: &Input) -> Option<usize> {
        let before = self.active;
        match input {
            Input::Pointer { x, y } => self.hover = self.placed.iter().position(|rect| rect.contains(*x, *y)),
            Input::PointerLeft => self.hover = None,
            Input::Press { pressed: true, .. } => {
                if let Some(tab) = self.hover {
                    self.active = tab;
                }
            }
            Input::Key { key: Key::Left, .. } if self.focused => self.active = self.active.saturating_sub(1),
            Input::Key { key: Key::Right, .. } if self.focused => {
                self.active = (self.active + 1).min(self.count.saturating_sub(1))
            }
            _ => {}
        }
        (self.active != before).then_some(self.active)
    }
}

// --- a bar of closable tabs ---

/// One tab on a [`TabBar`]: the application's own number for it, which stays with it wherever
/// it is dragged -- along the bar, or off it into another of the application's windows -- its
/// name, and the colour of the dot before it: `look::TEAL` the active one, `theme::ink_hint()`
/// an idle one, `look::AMBER` busy or rung, `look::trouble()` stopped, `look::VIOLET` somewhere
/// remote.
#[derive(Debug, Clone, PartialEq)]
pub struct TabLook {
    pub id: u64,
    pub label: String,
    pub dot: super::Color,
}

/// What is under a point of a [`TabBar`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabHit {
    Tab(usize),
    Close(usize),
    New,
}

/// What a press on a [`TabBar`] asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabSaid {
    Chose(usize),
    Close(usize),
    New,
}

/// A tab held by the pointer: pressed on, and maybe dragged along the bar or torn off it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Held {
    tab: u64,
    /// Where the press went down, and where the pointer is now.
    from: (f32, f32),
    at: (f32, f32),
    /// Gone further than a press goes: dragged, not only chosen.
    moved: bool,
    /// Off the bar far enough that letting go takes it out of the window.
    torn: bool,
}

/// A window's tabs along its top, as SpatiShelf's and SpatiQuill's: each tab 110 to 330 wide
/// as they fit, more than fit scrolled along so that the active one is on show; the active
/// one lit with a glow and the mark's rule along its foot, a dot before each name, a close
/// cross on the active and the hovered tab, a "+" after the last. The close cross and the "+"
/// take presses 44 across. A press acts as it goes down.
///
/// **A tab is dragged by it too**, as in a browser. Pressed on, it is held ([`TabBar::hold`]).
/// Dragged along the bar ([`TabBar::drag`]) it is drawn under the pointer and the others make
/// way for it -- the application moving it in its own list of tabs ([`TabBar::reorder`]).
/// Dragged off the bar, 90 below it or 40 above it or past its ends, it is torn off: drawn
/// under the pointer on its own ([`TabBar::draw_torn`]), and let go of ([`TabBar::let_go`]) it
/// leaves the window -- onto another of the application's windows if the pointer comes into
/// one straight after, where it came in ([`TabBar::drop_place`]), or into a window of its own
/// ([`TabFlight`]). Tabs are known by their numbers ([`TabLook::id`]), not by their places,
/// which change under a drag.
#[derive(Debug, Default)]
pub struct TabBar {
    /// The first tab on show, when more than fit.
    pub first: usize,
    /// The last tab left is not to be closed: no cross is drawn while only one is open.
    pub keep_last: bool,
    /// Each tab drawn last: its index, its face, its close cross (as drawn, 26 across).
    placed: Vec<(usize, Rect, Rect)>,
    /// Every tab's number as last drawn, by its index.
    ids: Vec<u64>,
    plus: Rect,
    pointer: Option<(f32, f32)>,
    /// How many tabs there were, as last drawn.
    count: usize,
    /// The bar as last drawn: what a tab held is torn off.
    rect: Rect,
    held: Option<Held>,
}

impl TabBar {
    /// The height of the bar, its tabs' faces 50 high inside it.
    pub const HEIGHT: f32 = 66.0;
    /// The narrowest and widest a tab is.
    pub const TAB_WIDTH: (f32, f32) = (110.0, 330.0);
    /// How far a press counts round a close cross or the "+": 44 across.
    const HIT: f32 = 44.0;
    /// How far a tab held goes from where it was pressed, across or down, before it is dragged
    /// rather than only chosen.
    const DRAGGED: f32 = 10.0;
    /// How far below the bar a tab held is torn off it; and above it, or past either end.
    const TORN_BELOW: f32 = 90.0;
    const TORN_PAST: f32 = 40.0;

    /// How `n` tabs share a bar `room` wide: each tab's width, the first shown and how many are.
    /// As wide as they fit, between [`Self::TAB_WIDTH`]'s; more than fit at the narrowest are
    /// scrolled along the bar from `first` (as it was), as little as keeps `active` on show.
    pub fn share(n: usize, active: usize, first: usize, room: f32) -> (f32, usize, usize) {
        if n == 0 {
            return (Self::TAB_WIDTH.1, 0, 0);
        }
        let width = (room / n as f32).clamp(Self::TAB_WIDTH.0, Self::TAB_WIDTH.1);
        let shown = (((room + 0.5) / width).floor() as usize).clamp(1, n);
        let first = first.min(n - shown).min(active).max((active + 1).saturating_sub(shown));
        (width, first, shown)
    }

    fn hit_round(mark: Rect) -> Rect {
        Rect::new(mark.x + mark.w * 0.5 - Self::HIT * 0.5, mark.y + mark.h * 0.5 - Self::HIT * 0.5, Self::HIT, Self::HIT)
    }

    /// Each tab as last drawn: its index, its face and its close cross.
    pub fn placed(&self) -> &[(usize, Rect, Rect)] {
        &self.placed
    }

    /// The number ([`TabLook::id`]) of the tab drawn at `index` -- the index a [`TabHit`] or a
    /// [`TabSaid`] gives, which is the tab's place as last drawn.
    pub fn tab_id(&self, index: usize) -> Option<u64> {
        self.ids.get(index).copied()
    }

    /// What is at `(x, y)`, as last drawn.
    pub fn hit(&self, x: f32, y: f32) -> Option<TabHit> {
        let closable = !self.keep_last || self.count > 1;
        // The crosses first: one reaches a little over its tab's edge.
        for &(index, face, close) in &self.placed {
            if closable && Self::hit_round(close).contains(x, y) && face.inset(-8.0).contains(x, y) {
                return Some(TabHit::Close(index));
            }
        }
        if let Some(&(index, ..)) = self.placed.iter().find(|(_, face, _)| face.contains(x, y)) {
            return Some(TabHit::Tab(index));
        }
        self.plus.contains(x, y).then_some(TabHit::New)
    }

    /// Drawn along the top of `bar` (`HEIGHT` high), `active` lit -- with a stronger glow while
    /// the window has the keys (`focused`). A tab held and dragged along the bar is drawn where
    /// the pointer is.
    pub fn draw(&mut self, p: &mut Painter, gl: &Gl, bar: Rect, tabs: &[TabLook], active: usize, focused: bool) {
        let inner = Rect::new(bar.x + 12.0, bar.y + 10.0, bar.w - 24.0, Self::HEIGHT - 16.0);
        let plus_w = 50.0;
        let (width, first, shown) = Self::share(tabs.len(), active, self.first, inner.w - plus_w - 16.0);
        self.first = first;
        self.count = tabs.len();
        self.ids = tabs.iter().map(|t| t.id).collect();
        self.rect = bar;
        let dragged = self.held.filter(|h| h.moved && !h.torn).and_then(|h| tabs.iter().position(|t| t.id == h.tab).map(|at| (at, h.at.0)));
        let closable = !self.keep_last || tabs.len() > 1;
        let hovered = self.pointer.and_then(|(x, y)| self.hit(x, y));
        self.placed.clear();
        let mut x = inner.x;
        for (index, tab) in tabs.iter().enumerate().skip(first).take(shown) {
            let mut rect = Rect::new(x, inner.y, width - 8.0, inner.h);
            x += width;
            if let Some((_, at)) = dragged.filter(|(d, _)| *d == index) {
                rect.x = (at - rect.w * 0.5).clamp(inner.x, (inner.right() - plus_w - rect.w).max(inner.x));
            }
            let lit = index == active;
            let hover = matches!(hovered, Some(TabHit::Tab(i) | TabHit::Close(i)) if i == index);
            if lit {
                p.glow(gl, rect, 14.0, theme::glow(if focused { 0.18 } else { 0.06 }), 16.0);
                p.gradient(gl, rect, 14.0, theme::wash(0.11), theme::wash(0.05));
                super::look::rule(p, gl, Rect::new(rect.x + 16.0, rect.bottom() - 3.0, rect.w - 32.0, 2.5));
            } else if hover {
                p.fill(gl, rect, 14.0, theme::hover());
            }
            p.fill(gl, Rect::new(rect.x + 16.0, rect.y + rect.h * 0.5 - 4.0, 8.0, 8.0), 4.0, tab.dot);
            let close = Rect::new(rect.right() - 38.0, rect.y + rect.h * 0.5 - 13.0, 26.0, 26.0);
            let crossed = (lit || hover) && closable;
            let label = Rect { x: rect.x + 34.0, w: rect.w - 34.0 - if crossed { 44.0 } else { 14.0 }, ..rect };
            p.label(gl, &tab.label, label, theme::ROW_EM * 0.72, if lit { theme::ink() } else { theme::ink_row() }, 0.0);
            if crossed {
                if hovered == Some(TabHit::Close(index)) {
                    p.fill(gl, close, 13.0, theme::wash(0.14));
                }
                super::icons::draw(p, gl, super::Icon::Close, close.inset(4.0), theme::ink_detail());
            }
            self.placed.push((index, rect, close));
        }
        self.plus = Rect::new(x.min(inner.right() - plus_w), inner.y + (inner.h - Self::HIT) * 0.5, Self::HIT, Self::HIT);
        if self.pointer.is_some_and(|(x, y)| self.plus.contains(x, y)) {
            p.fill(gl, self.plus, 22.0, theme::hover());
        }
        super::icons::draw(p, gl, super::Icon::Plus, self.plus.inset(10.0), theme::ink_detail());
    }

    /// The pointer's moves (for what is lit under it), and a press: on a tab, its cross or the
    /// "+", as it goes down.
    pub fn input(&mut self, input: &Input) -> Option<TabSaid> {
        match input {
            Input::Pointer { x, y } => self.pointer = Some((*x, *y)),
            Input::PointerLeft => self.pointer = None,
            Input::Press { pressed: true, .. } => {
                let (x, y) = self.pointer?;
                return self.hit(x, y).map(|hit| match hit {
                    TabHit::Tab(i) => TabSaid::Chose(i),
                    TabHit::Close(i) => TabSaid::Close(i),
                    TabHit::New => TabSaid::New,
                });
            }
            _ => {}
        }
        None
    }

    /// A press went down on the tab numbered `tab`, at `at`: it is held, to be dragged along
    /// the bar or off it until it is let go of.
    pub fn hold(&mut self, tab: u64, at: (f32, f32)) {
        self.held = Some(Held { tab, from: at, at, moved: false, torn: false });
    }

    /// The tab held, if one is.
    pub fn held(&self) -> Option<u64> {
        self.held.map(|h| h.tab)
    }

    /// The tab held, if it is torn off the bar: let go of now, it leaves the window.
    pub fn torn(&self) -> Option<u64> {
        self.held.filter(|h| h.torn).map(|h| h.tab)
    }

    /// The pointer moved to `(x, y)` while a tab is held. Dragged along the bar, the tab held
    /// and the place it is to go to now, counted from the first tab (kept within them by
    /// [`TabBar::reorder`]); none while it is still only a press, while it is torn off, and
    /// when no tab is held.
    pub fn drag(&mut self, x: f32, y: f32) -> Option<(u64, usize)> {
        let bar = self.rect;
        let held = self.held.as_mut()?;
        held.at = (x, y);
        if (x - held.from.0).abs() > Self::DRAGGED || (y - held.from.1).abs() > Self::DRAGGED {
            held.moved = true;
        }
        held.torn = y > bar.bottom() + Self::TORN_BELOW || y < bar.y - Self::TORN_PAST || x < bar.x - Self::TORN_PAST || x > bar.right() + Self::TORN_PAST;
        if !held.moved || held.torn {
            return None;
        }
        let tab = held.tab;
        let placed: Vec<(u64, Rect, Rect)> = self.placed.iter().filter_map(|&(index, face, close)| Some((*self.ids.get(index)?, face, close))).collect();
        Some((tab, self.first + drag_target(&placed, tab, x)))
    }

    /// The tab held let go of: its number if it was torn off the bar, and so is to leave the
    /// window. Let go of anywhere else it stays where it was dragged to.
    pub fn let_go(&mut self) -> Option<u64> {
        self.held.take().filter(|h| h.torn).map(|h| h.tab)
    }

    /// The tab numbered `tab` is no more (closed, its process gone), or has gone elsewhere:
    /// it is not held any more.
    pub fn forget(&mut self, tab: u64) {
        if self.held.is_some_and(|h| h.tab == tab) {
            self.held = None;
        }
    }

    /// A tab dragged along the bar, moved in the application's own list of `tabs` (each
    /// known by its number, `id`) to the place [`TabBar::drag`] said, kept within the list:
    /// its place now, if it moved.
    pub fn reorder<T>(tabs: &mut Vec<T>, id: impl Fn(&T) -> u64, tab: u64, to: usize) -> Option<usize> {
        let to = to.min(tabs.len().saturating_sub(1));
        let from = tabs.iter().position(|t| id(t) == tab)?;
        if from == to {
            return None;
        }
        let moving = tabs.remove(from);
        tabs.insert(to, moving);
        Some(to)
    }

    /// Where a tab from another window, let go of with the pointer at `x` over this one, goes
    /// on its bar: before the first tab on show whose middle is right of `x`, counted from the
    /// first tab; none (the end) right of them all.
    pub fn drop_place(&self, x: f32) -> Option<usize> {
        self.placed.iter().position(|(_, r, _)| x < r.x + r.w * 0.5).map(|at| at + self.first)
    }

    /// A tab torn off and held, `label` on glass under the pointer; and at the foot of `all`,
    /// the window, what letting go of it does, in `app`'s name ("SpatiQuill"). Over whatever
    /// else is drawn; nothing while no tab is torn off.
    pub fn draw_torn(&self, p: &mut Painter, gl: &Gl, all: Rect, label: &str, app: &str) {
        let Some(held) = self.held.filter(|h| h.torn) else { return };
        let ghost = Rect::new(held.at.0 - 140.0, held.at.1 - 26.0, 280.0, 52.0);
        p.glow(gl, ghost, 26.0, theme::glow(0.45), 26.0);
        super::look::glass(p, gl, ghost, 26.0, 1.0);
        p.label(gl, label, ghost.inset(16.0), theme::ROW_EM * 0.8, theme::ink(), 0.5);
        // The only tab of its window can only go to another window: on its own it is that
        // window already.
        let hint = if self.count <= 1 {
            format!("Let go over another {app} window to move it there")
        } else {
            format!("Let go to open it in a window of its own, or over another {app} window")
        };
        let width = p.measure(gl, &hint, theme::FOOTER_EM * 0.85, 8192.0).0 + 36.0;
        let pill = Rect::new((all.w - width) * 0.5, all.h - 64.0, width, 40.0);
        super::look::glass(p, gl, pill, 20.0, 1.0);
        p.label(gl, &hint, pill, theme::FOOTER_EM * 0.85, theme::ink_detail(), 0.5);
    }
}

/// Where a tab dragged along the bar goes: after every other tab whose middle the pointer is
/// past. The dragged tab's own place, drawn under the pointer, is not counted: it was, and
/// going right the tab swapped back and forth with its neighbour at every move.
fn drag_target(placed: &[(u64, Rect, Rect)], dragged: u64, x: f32) -> usize {
    placed.iter().filter(|(id, r, _)| *id != dragged && r.x + r.w * 0.5 < x).count()
}

/// A tab let go of off its window ([`TabBar::let_go`]), while the application waits to see
/// whether the pointer comes into another of its windows -- which the room says only as the
/// pointer moves there. One that it comes into straight after takes the tab, where the pointer
/// came in ([`TabBar::drop_place`]); if none does in time, the tab becomes a window of its own
/// -- unless it was the only tab of its window, which is a window of its own already.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TabFlight {
    /// The tab's number ([`TabLook::id`]).
    pub tab: u64,
    /// The window it was torn off.
    pub from: crate::WindowId,
    /// When it was let go of.
    pub at: std::time::Instant,
}

impl TabFlight {
    /// How long after it was let go of the pointer coming into another window drops it there.
    pub const LANDS: std::time::Duration = std::time::Duration::from_millis(900);
    /// How long the application waits for that before the tab is a window of its own.
    pub const WAITS: std::time::Duration = std::time::Duration::from_millis(600);
    /// How often the application's loop wakes while a tab is on its way.
    pub const WAKE: std::time::Duration = std::time::Duration::from_millis(30);

    /// The tab numbered `tab`, let go of off `from` now.
    pub fn new(tab: u64, from: crate::WindowId) -> TabFlight {
        TabFlight { tab, from, at: std::time::Instant::now() }
    }

    /// Whether the pointer coming into `window` now drops the tab there: another window than
    /// the one it was torn off, in time.
    pub fn lands(&self, window: crate::WindowId) -> bool {
        self.from != window && self.at.elapsed() < Self::LANDS
    }

    /// Whether no window has taken it in time: it is to be a window of its own.
    pub fn unclaimed(&self) -> bool {
        self.at.elapsed() >= Self::WAITS
    }
}

#[cfg(test)]
mod tab_bar_tests {
    use super::*;
    use crate::Modifiers;

    #[test]
    fn every_tab_fits_or_the_active_one_is_on_show() {
        // Three on a wide bar: as wide as they may be.
        assert_eq!(TabBar::share(3, 0, 0, 1174.0), (330.0, 0, 3));
        // Nine: narrower, all shown (they were cut off from the eighth at 150).
        let (w, first, shown) = TabBar::share(9, 8, 0, 1174.0);
        assert!(w >= TabBar::TAB_WIDTH.0 && w * 9.0 <= 1174.0);
        assert_eq!((first, shown), (0, 9));
        // Twenty: as many as fit at the narrowest, scrolled to the active one.
        let (w, first, shown) = TabBar::share(20, 15, 0, 1174.0);
        assert_eq!((w, shown), (TabBar::TAB_WIDTH.0, 10));
        assert_eq!(first, 6);
        // It stays put while the active one is on show, and follows it back.
        assert_eq!(TabBar::share(20, 10, 6, 1174.0).1, 6);
        assert_eq!(TabBar::share(20, 2, 6, 1174.0).1, 2);
        // Tabs closed: no scrolling past the end.
        assert_eq!(TabBar::share(11, 10, 6, 1174.0).1, 1);
        assert_eq!(TabBar::share(0, 0, 3, 1174.0), (330.0, 0, 0));
    }

    #[test]
    fn a_press_chooses_closes_or_adds_and_the_cross_is_44_across() {
        let mut bar = TabBar::default();
        let face = Rect::new(12.0, 10.0, 322.0, 50.0);
        let close = Rect::new(face.right() - 38.0, face.y + 12.0, 26.0, 26.0);
        bar.placed = vec![(0, face, close), (1, Rect { x: 342.0, ..face }, Rect { x: close.x + 330.0, ..close })];
        bar.plus = Rect::new(672.0, 13.0, 44.0, 44.0);
        bar.count = 2;
        let press = Input::Press { pressed: true, modifiers: Modifiers::default() };
        let at = |bar: &mut TabBar, x: f32, y: f32| {
            bar.input(&Input::Pointer { x, y });
            bar.input(&press)
        };
        assert_eq!(at(&mut bar, 100.0, 30.0), Some(TabSaid::Chose(0)));
        // 9 beyond the drawn cross, still the cross.
        assert_eq!(at(&mut bar, close.x - 8.0, close.y - 8.0), Some(TabSaid::Close(0)));
        assert_eq!(at(&mut bar, 690.0, 30.0), Some(TabSaid::New));
        assert_eq!(at(&mut bar, 900.0, 30.0), None);
        // The last tab kept: no cross to press.
        bar.keep_last = true;
        bar.placed.truncate(1);
        bar.count = 1;
        assert_eq!(at(&mut bar, close.x + 13.0, close.y + 13.0), Some(TabSaid::Chose(0)));
        bar.input(&Input::PointerLeft);
        assert_eq!(bar.input(&press), None);
    }

    /// From SpatiQuill, where dragging tabs began (its `drag_tests`).
    #[test]
    fn a_dragged_tab_goes_past_the_middles_it_is_past() {
        let at = |id: u64, x: f32| (id, Rect::new(x, 0.0, 100.0, 40.0), Rect::default());
        // Tabs 1, 2, 3 at 0, 110, 220; tab 1 dragged right, drawn under the pointer.
        for x in [60.0, 100.0, 150.0] {
            let placed = [at(1, x - 50.0), at(2, 110.0), at(3, 220.0)];
            assert_eq!(drag_target(&placed, 1, x), 0);
        }
        for x in [170.0, 200.0, 260.0] {
            let placed = [at(2, 110.0), at(1, x - 50.0), at(3, 220.0)];
            assert_eq!(drag_target(&placed, 1, x), 1, "at {x}");
        }
        let placed = [at(2, 110.0), at(3, 220.0), at(1, 250.0)];
        assert_eq!(drag_target(&placed, 1, 300.0), 2);
        // And back left.
        let placed = [at(2, 0.0), at(1, 10.0), at(3, 220.0)];
        assert_eq!(drag_target(&placed, 1, 40.0), 0);
    }

    /// A bar 1280 wide with the tabs numbered 7, 8 and 9 on it, as drawn.
    fn three_tabs() -> TabBar {
        let mut bar = TabBar::default();
        let face = |x: f32| Rect::new(x, 10.0, 322.0, 50.0);
        bar.placed = vec![(0, face(12.0), Rect::default()), (1, face(342.0), Rect::default()), (2, face(672.0), Rect::default())];
        bar.ids = vec![7, 8, 9];
        bar.count = 3;
        bar.rect = Rect::new(0.0, 0.0, 1280.0, TabBar::HEIGHT);
        bar
    }

    #[test]
    fn a_tab_held_is_chosen_then_dragged_along_then_torn_off() {
        let mut bar = three_tabs();
        assert_eq!(bar.held(), None);
        assert_eq!(bar.drag(500.0, 30.0), None, "nothing held, nothing dragged");
        bar.hold(8, (500.0, 30.0));
        assert_eq!(bar.held(), Some(8));
        // Ten across or down is still a press.
        assert_eq!(bar.drag(509.0, 39.0), None);
        // Past it: along the bar, after the tabs whose middles it is past (7's at 173).
        assert_eq!(bar.drag(560.0, 30.0), Some((8, 1)));
        assert_eq!(bar.drag(900.0, 30.0), Some((8, 2)));
        assert_eq!(bar.drag(100.0, 30.0), Some((8, 0)));
        assert_eq!(bar.torn(), None);
        // 90 below the bar is still along it; further is torn off.
        assert_eq!(bar.drag(900.0, 156.0), Some((8, 2)));
        assert_eq!(bar.drag(900.0, 157.0), None);
        assert_eq!(bar.torn(), Some(8));
        // Back onto the bar, it is along it again.
        assert_eq!(bar.drag(900.0, 40.0), Some((8, 2)));
        // Above the bar and past its ends, 40.
        for (x, y, torn) in [(500.0, -40.0, false), (500.0, -41.0, true), (-40.0, 30.0, false), (-41.0, 30.0, true), (1320.0, 30.0, false), (1321.0, 30.0, true)] {
            bar.drag(x, y);
            assert_eq!(bar.torn().is_some(), torn, "at {x}, {y}");
        }
        // Let go of torn off: it leaves the window, and nothing is held.
        assert_eq!(bar.let_go(), Some(8));
        assert_eq!(bar.held(), None);
        // Let go of on the bar: it stays where it was dragged to.
        bar.hold(7, (100.0, 30.0));
        bar.drag(700.0, 30.0);
        assert_eq!(bar.let_go(), None);
        // A press let go of without a move: a choice, no more.
        bar.hold(9, (800.0, 30.0));
        assert_eq!(bar.let_go(), None);
    }

    #[test]
    fn a_tab_that_goes_is_not_held_any_more() {
        let mut bar = three_tabs();
        bar.hold(9, (800.0, 30.0));
        bar.forget(8);
        assert_eq!(bar.held(), Some(9));
        bar.forget(9);
        assert_eq!(bar.held(), None);
        assert_eq!(bar.let_go(), None);
    }

    #[test]
    fn a_dragged_tab_moves_in_the_applications_list_kept_within_it() {
        let mut tabs: Vec<u64> = vec![1, 2, 3];
        assert_eq!(TabBar::reorder(&mut tabs, |&t| t, 1, 2), Some(2));
        assert_eq!(tabs, [2, 3, 1]);
        // Past the end: the end.
        assert_eq!(TabBar::reorder(&mut tabs, |&t| t, 2, 99), Some(2));
        assert_eq!(tabs, [3, 1, 2]);
        // Where it is already, or a tab that is not there: nothing moves.
        assert_eq!(TabBar::reorder(&mut tabs, |&t| t, 1, 1), None);
        assert_eq!(TabBar::reorder(&mut tabs, |&t| t, 5, 0), None);
        assert_eq!(tabs, [3, 1, 2]);
        // Any list, each tab known by its number.
        let mut named = vec![(10u64, "a"), (11, "b")];
        assert_eq!(TabBar::reorder(&mut named, |t| t.0, 11, 0), Some(0));
        assert_eq!(named, [(11, "b"), (10, "a")]);
    }

    #[test]
    fn the_numbers_are_the_tabs_as_drawn_and_one_from_elsewhere_lands_between_middles() {
        let mut bar = three_tabs();
        assert_eq!((bar.tab_id(0), bar.tab_id(2), bar.tab_id(3)), (Some(7), Some(9), None));
        // The middles are at 173, 503 and 833.
        assert_eq!(bar.drop_place(20.0), Some(0));
        assert_eq!(bar.drop_place(400.0), Some(1));
        assert_eq!(bar.drop_place(832.0), Some(2));
        assert_eq!(bar.drop_place(900.0), None);
        // Scrolled along: counted from the first tab, not the first on show.
        bar.first = 4;
        assert_eq!(bar.drop_place(400.0), Some(5));
    }

    #[test]
    fn a_tab_in_flight_lands_on_another_window_in_time_or_is_a_window_of_its_own() {
        let (here, there) = (crate::WindowId(1), crate::WindowId(2));
        let now = TabFlight::new(5, here);
        assert!(now.lands(there));
        assert!(!now.lands(here), "not back into the window it was torn off");
        assert!(!now.unclaimed());
        let ago = |ms: u64| TabFlight { at: std::time::Instant::now() - std::time::Duration::from_millis(ms), ..now };
        assert!(ago(700).lands(there) && ago(700).unclaimed());
        assert!(!ago(950).lands(there));
        assert!(ago(500).lands(there) && !ago(500).unclaimed());
    }
}

// --- text field ---

/// One line of text to type into.
#[derive(Debug, Default)]
pub struct Field {
    pub text: String,
    pub focused: bool,
    /// Shown, dim, while there is no text: what the field is for.
    pub hint: String,
    /// What is typed is not to be read over a shoulder: drawn as dots.
    pub secret: bool,
    /// The text's size, when not the rows' own ([`theme::ROW_EM`]): a browser's address
    /// is long and wants more of it in view.
    pub em: Option<f32>,
    /// Where the text lies in the field while it is shorter than it: 0 from the left (as a
    /// field's does, unless told otherwise), a half about the middle, 1 against the right --
    /// words being typed onto a picture set as they will be.
    pub align: f32,
    /// What the text is set in: the room's own sans serif, unless it is words being typed in a
    /// face of their own.
    pub face: spatiand_render::TextFace,
    /// Where the caret is, in characters from the start.
    caret: usize,
    /// The other end of the selection, when there is one: what is between it and the caret.
    anchor: Option<usize>,
    area: Rect,
    /// The pointer, as last told.
    pointer: (f32, f32),
    /// The pointer's doing, waiting for the next draw to be told which character it is at:
    /// only the painter can measure the text.
    aim: Option<Aim>,
    /// A press in the field not yet let go of: a move drags out a selection from it.
    dragging: Option<Grab>,
    /// The last press, for a double (a word) or a triple (everything) click.
    last_press: Option<(std::time::Instant, (f32, f32), u8)>,
    /// The pointer's button, pressed in the field, is held: a press and its letting go can both
    /// come before the press is drawn, and then there is nothing to drag.
    held: bool,
    /// Where the pointer went with the button held before the press itself was drawn: the
    /// drag's end so far, put after the press at the same draw.
    after: Option<f32>,
    /// How far a text too long for the field is slid to the left, in logical pixels: kept from
    /// draw to draw, and changed only to keep the caret in sight.
    slide: f32,
    /// The caret as last drawn: one that has moved since is brought into sight with room about it.
    seen: Option<usize>,
}

/// The most characters of a field's line set as one picture: at any size a field's text is, far
/// narrower than a texture may be.
const PIECE: usize = 48;

/// Where a line is cut into pieces to be set, each of at most [`PIECE`] characters: the
/// characters each piece starts at, and the line's length last. Cut after a space where there
/// is one in a piece's second half, so that a word is set whole (its letters shaped and kerned
/// together), and never before a mark that joins what is before it.
pub fn pieces(line: &[char]) -> Vec<usize> {
    let joins = |c: char| matches!(c, '\u{200d}' | '\u{fe00}'..='\u{fe0f}' | '\u{300}'..='\u{36f}' | '\u{1f3fb}'..='\u{1f3ff}' | '\u{e0020}'..='\u{e007f}');
    let mut starts = vec![0];
    let mut from = 0;
    while line.len() - from > PIECE {
        let most = from + PIECE;
        let mut cut = (from + PIECE / 2..most).rev().find(|&i| line[i].is_whitespace()).map_or(most, |i| i + 1);
        while cut > from + 1 && (joins(line[cut]) || line[cut - 1] == '\u{200d}') {
            cut -= 1;
        }
        starts.push(cut);
        from = cut;
    }
    starts.push(line.len());
    starts
}

/// How far a field's text is slid left: `slide` as it was, changed as little as shows the caret
/// (`caret` along a text `full` long) in a field with `room` for text, with `around` of the text
/// in sight on either side of it where there is that much, and never past either end.
pub fn slid(slide: f32, caret: f32, full: f32, room: f32, around: f32) -> f32 {
    // The caret after the last letter stands in the field's margin: 6 for it.
    let most = (full - room + 6.0).max(0.0);
    let around = around.min((room - 6.0) * 0.5).max(0.0);
    let slide = slide.min(caret - around).max(caret - room + 6.0 + around);
    slide.clamp(0.0, most)
}

/// Where a caret's bar `wide` across starts, for a caret `at` between two characters whose ink
/// leaves `gap` free (from and to, either endless): its middle at `at`, moved as little as keeps it
/// off both letters, a pixel from each where there is that much, and in the middle of less. On whole
/// device pixels (`scale` to a logical one), or it goes soft and reaches into both.
pub fn caret_bar(at: f32, gap: Option<(f32, f32)>, wide: f32, scale: f32) -> f32 {
    let (from, to) = gap.unwrap_or((f32::NEG_INFINITY, f32::INFINITY));
    let spare = to - from - wide;
    let start = if spare <= 0.0 {
        from + spare * 0.5
    } else {
        let off = (spare * 0.5).min(1.0);
        (at - wide * 0.5).max(from + off).min(to - wide - off)
    };
    (start * scale).round() / scale
}

/// What a press or a drag in a field was, to be put at a character when the field is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Aim {
    /// A press at `x`: `clicks` in a row (1, 2 a word, 3 everything), `extend` with Shift held.
    Press { x: f32, clicks: u8, extend: bool },
    /// The pointer moved to `x` with the button held.
    Drag { x: f32 },
}

/// What a drag from a press holds on to: the character pressed at, or the word (or all) a
/// double (triple) click chose, which a drag then grows from.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Grab {
    from: usize,
    to: usize,
    clicks: u8,
}

/// How near in time and place two presses are to be one double click: in every app, a list's,
/// a field's, a file's or a picture's.
pub const DOUBLE_CLICK: std::time::Duration = std::time::Duration::from_millis(450);
pub const DOUBLE_CLICK_SLOP: f32 = 6.0;
/// How far, in logical pixels, a press goes before it is a drag rather than a press: a band,
/// a file carried, a picture swiped.
pub const DRAG_AFTER: f32 = 8.0;
/// The colours of a tile's stand-in, top and foot, when it has no tint of its own: the room's dim blue.
pub const TILE_TINT: ([f32; 4], [f32; 4]) = ([0.36, 0.48, 0.78, 0.26], [0.16, 0.20, 0.36, 0.14]);

/// Which kind of character a word is made of: a double click chooses a run of one kind.
fn word_class(c: char) -> u8 {
    if c.is_alphanumeric() || c == '_' {
        0
    } else if c.is_whitespace() {
        1
    } else {
        2
    }
}

/// The word around the character boundary `at` of `text`: (from, to), in characters. The
/// character after the boundary is the one pressed on (the last, at the end).
pub fn word_at(text: &str, at: usize) -> (usize, usize) {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return (0, 0);
    }
    let at = at.min(chars.len());
    let on = if at == chars.len() { at - 1 } else { at };
    let class = word_class(chars[on]);
    let mut from = on;
    while from > 0 && word_class(chars[from - 1]) == class {
        from -= 1;
    }
    let mut to = on + 1;
    while to < chars.len() && word_class(chars[to]) == class {
        to += 1;
    }
    (from, to)
}

/// Whether Left and Right go by words with these held: Control or Alt, and not a Mac's Command (the
/// right Control), which goes to the line's ends -- as SpatiQuill's prompt has them.
pub(crate) fn by_words(modifiers: &crate::Modifiers) -> bool {
    (modifiers.control || modifiers.alt) && !modifiers.command
}

/// Where the caret goes from `at` to be a word back, in characters: to the start of the word it is
/// in or after, over whatever is between words; the text's start with none before.
pub fn word_before(text: &str, at: usize) -> usize {
    use unicode_segmentation::UnicodeSegmentation;
    let byte = byte_of(text, at);
    let to = text.unicode_word_indices().map(|(start, _)| start).take_while(|&start| start < byte).last().unwrap_or(0);
    text[..to].chars().count()
}

/// A word on from `at`: to the end of the word it is in or before; the text's end with none after.
pub fn word_after(text: &str, at: usize) -> usize {
    use unicode_segmentation::UnicodeSegmentation;
    let byte = byte_of(text, at);
    let to = text.unicode_word_indices().map(|(start, word)| start + word.len()).find(|&end| end > byte).unwrap_or(text.len());
    text[..to].chars().count()
}

/// The byte the character boundary `at` of `text` is at.
fn byte_of(text: &str, at: usize) -> usize {
    text.char_indices().nth(at).map_or(text.len(), |(byte, _)| byte)
}

/// Where the caret goes from `at` to be one step before it, in characters: over the whole of what
/// a reader takes for one -- a letter with its accents, a flag, a family joined of three emoji.
pub fn step_before(text: &str, at: usize) -> usize {
    let byte = byte_of(text, at);
    match unicode_segmentation::GraphemeCursor::new(byte, text.len(), true).prev_boundary(text, 0) {
        Ok(Some(to)) => at.min(text.chars().count()) - text[to..byte].chars().count(),
        _ => 0,
    }
}

/// One step after `at`: see [`step_before`].
pub fn step_after(text: &str, at: usize) -> usize {
    let byte = byte_of(text, at);
    match unicode_segmentation::GraphemeCursor::new(byte, text.len(), true).next_boundary(text, 0) {
        Ok(Some(to)) => at + text[byte..to].chars().count(),
        _ => at.min(text.chars().count()),
    }
}

/// `at`, or, inside what is one to a reader, the nearer end of it: where a press puts the caret.
pub fn settled(text: &str, at: usize) -> usize {
    let byte = byte_of(text, at);
    if unicode_segmentation::GraphemeCursor::new(byte, text.len(), true).is_boundary(text, 0).unwrap_or(true) {
        return at;
    }
    let (before, after) = (step_before(text, at), step_after(text, at));
    if at - before <= after - at { before } else { after }
}

/// What Backspace takes out before `at`, in characters: an emoji whole, as it was typed; else the
/// last character, so that an accent, or a vowel's mark, typed wrong is typed again without its
/// letter.
pub fn backspaced(text: &str, at: usize) -> usize {
    let from = step_before(text, at);
    let one = &text[byte_of(text, from)..byte_of(text, at)];
    let joined = one.chars().any(|c| matches!(c, '\u{200d}' | '\u{20e3}' | '\u{fe0f}' | '\u{1f1e6}'..='\u{1f1ff}' | '\u{1f3fb}'..='\u{1f3ff}' | '\u{e0020}'..='\u{e007f}'));
    let emoji = joined && !one.starts_with(char::is_alphabetic);
    if emoji { from } else { at.saturating_sub(1) }
}

/// The character boundary nearest `x` along a line of `count` characters whose boundaries are
/// at `width(i)` (the width of the first `i` characters, which grows with `i`): found by
/// halving, so a long line costs a few measurements, not one a character.
pub fn boundary_at(x: f32, count: usize, mut width: impl FnMut(usize) -> f32) -> usize {
    if x <= 0.0 || count == 0 {
        return 0;
    }
    if width(count) <= x {
        return count;
    }
    // The first boundary at or past x...
    let (mut low, mut high) = (0usize, count);
    while low < high {
        let mid = (low + high) / 2;
        if width(mid) < x {
            low = mid + 1;
        } else {
            high = mid;
        }
    }
    // ...or the one before it, whichever is nearer.
    if low > 0 && x - width(low - 1) < width(low) - x {
        low - 1
    } else {
        low
    }
}

/// What typing into a field came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Typed {
    Changed,
    /// Enter: the buddy has finished.
    Entered,
}

impl Field {
    /// An empty field whose text is `em` high rather than a row's.
    pub fn sized(em: f32) -> Self {
        Field { em: Some(em), ..Field::default() }
    }

    pub const HEIGHT: f32 = theme::ROW_HEIGHT;

    pub fn contains(&self, x: f32, y: f32) -> bool {
        self.area.contains(x, y)
    }

    pub fn set(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.caret = self.text.chars().count();
        self.anchor = None;
    }

    /// The text from character `from` to the end chosen, the caret at the end: what a browser's
    /// address bar does with the rest of an address it finished for the buddy, so that what
    /// they type next replaces it.
    pub fn select_from(&mut self, from: usize) {
        self.caret = self.text.chars().count();
        self.anchor = Some(from.min(self.caret));
    }

    /// Characters `from` to `to` chosen, the caret at `to`: a file's name but its ending, as
    /// a file manager chooses it to be renamed.
    pub fn select(&mut self, from: usize, to: usize) {
        let length = self.text.chars().count();
        self.caret = to.min(length);
        self.anchor = Some(from.min(self.caret));
    }

    /// Whether the caret is at the end with nothing chosen: where typing adds to the text.
    pub fn caret_at_end(&self) -> bool {
        self.selection().is_none() && self.caret >= self.text.chars().count()
    }

    /// Everything chosen, as Control-A (Command-A) does: what is typed next replaces it.
    pub fn select_all(&mut self) {
        self.caret = self.text.chars().count();
        self.anchor = Some(0);
    }

    /// The chosen part, from and to, in characters; none when nothing is.
    fn selection(&self) -> Option<(usize, usize)> {
        let anchor = self.anchor?.min(self.text.chars().count());
        let caret = self.caret.min(self.text.chars().count());
        (anchor != caret).then(|| (anchor.min(caret), anchor.max(caret)))
    }

    /// What is chosen, if anything is.
    pub fn selected_text(&self) -> Option<String> {
        let (from, to) = self.selection()?;
        Some(self.text.chars().skip(from).take(to - from).collect())
    }

    /// Take out what is chosen. Whether there was anything.
    fn delete_selection(&mut self) -> bool {
        let Some((from, to)) = self.selection() else {
            self.anchor = None;
            return false;
        };
        let (a, b) = (self.byte_at(from), self.byte_at(to));
        self.text.replace_range(a..b, "");
        self.caret = from;
        self.anchor = None;
        true
    }

    /// Put text in at the caret, in place of what is chosen: a paste. One line: what would
    /// have broken it is a space.
    pub fn insert(&mut self, text: &str) {
        self.delete_selection();
        let text: String = text.chars().map(|c| if c == '\n' || c == '\r' || c == '\t' { ' ' } else { c }).collect();
        let at = self.byte_at(self.caret);
        self.text.insert_str(at, &text);
        self.caret += text.chars().count();
    }

    pub fn draw(&mut self, p: &mut Painter, gl: &Gl, rect: Rect) {
        let before = p.set_face(self.face);
        self.draw_in_face(p, gl, rect);
        p.set_face(before);
    }

    fn draw_in_face(&mut self, p: &mut Painter, gl: &Gl, rect: Rect) {
        self.area = rect;
        let em = self.em.unwrap_or(theme::ROW_EM);
        self.caret = self.caret.min(self.text.chars().count());
        p.fill(gl, rect, theme::ROW_RADIUS, theme::raised());
        if self.focused {
            p.fill(gl, Rect { y: rect.bottom() - 3.0, h: 3.0, ..rect.inset(theme::ROW_RADIUS * 0.5) }, 1.5, theme::mark());
        }
        let text = Rect { x: rect.x + theme::ROW_INSET, w: rect.w - theme::ROW_INSET * 2.0, ..rect };
        let wide = 8192.0 / p.scale();
        let align = self.align.clamp(0.0, 1.0);
        if self.text.is_empty() {
            p.label(gl, &self.hint, text, em, theme::ink_hint(), align);
        }
        // A long line is set in pieces (see [`pieces`]): one picture of it all can be no wider
        // than a texture, and past that neither it nor the caret went any further.
        let shown: Vec<char> = if self.secret { vec!['\u{2022}'; self.text.chars().count()] } else { self.text.chars().collect() };
        let count = shown.len();
        // How far a run of it goes, the spaces at its ends counted (they have no ink).
        let run = |p: &mut Painter, part: &[char]| -> f32 { p.run(&part.iter().collect::<String>(), em) };
        // Where each piece starts, in characters and along the line; the last entry is the end.
        let starts = pieces(&shown);
        let mut at = Vec::with_capacity(starts.len());
        let mut edges = Vec::with_capacity(starts.len());
        let mut along = 0.0;
        for pair in starts.windows(2) {
            at.push(along);
            let piece = &shown[pair[0]..pair[1]];
            let set = p.edges(&piece.iter().collect::<String>(), em);
            along += match &set {
                Some(set) => set[piece.len()],
                None => run(p, piece),
            };
            edges.push(set);
        }
        at.push(along);
        let full = along;
        // How far the first `chars` characters run.
        let width = |p: &mut Painter, chars: usize| -> f32 {
            let chars = chars.min(count);
            let piece = starts.partition_point(|&s| s <= chars).saturating_sub(1);
            at[piece] + match edges.get(piece) {
                Some(Some(set)) => set[chars - starts[piece]],
                _ => run(p, &shown[starts[piece]..chars]),
            }
        };
        // A picture of text starts at its ink, a little after the first letter's own start: what is
        // drawn of a piece, the spaces it begins with stepped over, and how far in its ink is.
        let inked = |p: &mut Painter, i: usize| -> Option<(String, usize, f32)> {
            let piece = &shown[starts[i]..starts[i + 1]];
            let blank = piece.iter().take_while(|c| c.is_whitespace()).count();
            let inked: String = piece[blank..].iter().collect();
            (!inked.is_empty()).then(|| {
                let ink = p.ink(gl, &inked, em, wide);
                (inked, blank, ink)
            })
        };
        // Text shorter than the field, set in it as `align` says: how far in it starts. (A field
        // too full slides instead, and starts at its left.) The caret after the last letter is
        // in the field's margin.
        let lead = if align > 0.0 && count > 0 && full + 6.0 < text.w { (text.w - full) * align } else { 0.0 };
        let text = Rect { x: text.x + lead, w: text.w - lead, ..text };
        // The text's ink begins at the field's margin, as the hint's and a label's do, so the line
        // itself starts that much before it: everything along the line is counted from there, on
        // whole device pixels as the pictures are.
        let ink = inked(p, 0).map_or(0.0, |(_, _, ink)| ink);
        let scale = p.scale();
        let line = |slide: f32| ((text.x - slide) * scale).round() / scale - ink;
        // The pointer's doing, put at the character it was at, as the text lay when it was
        // pressed: the field stays slid as it was until the caret would leave it.
        let pointed = self.aim.is_some();
        if let Some(aim) = self.aim.take() {
            let mut measured = |chars: usize| width(p, chars);
            self.put(aim, line(self.slide), count, &mut measured);
        }
        let caret = width(p, self.caret);
        // A field too full to show it all slides, and only as far as keeps the caret in sight:
        // moved by the keys, with some of the text on either side of it to read (a caret
        // always at the right edge showed nothing of what came after it); put by the pointer,
        // or not moved at all, the text stays where it is under the pointer.
        let moved = self.seen != Some(self.caret);
        self.seen = Some(self.caret);
        let around = if moved && !pointed { (text.w * 0.3).min(em * 6.0) } else { 0.0 };
        self.slide = slid(self.slide, caret, full, text.w, around);
        let slide = self.slide;
        let left = line(slide);
        p.clip(gl, text);
        if let Some((from, to)) = self.selection() {
            let (a, b) = (width(p, from), width(p, to));
            let wash = Rect::new(left + a, rect.y + rect.h * 0.18, (b - a).max(2.0), rect.h * 0.64);
            p.fill(gl, wash, 2.0, if self.focused { let mut c = theme::selected(); c[3] = 0.42; c } else { theme::selected_away() });
        }
        // Only the pieces in sight are set at all.
        for (i, pair) in starts.windows(2).enumerate() {
            if at[i + 1] < slide || at[i] > slide + text.w {
                continue;
            }
            let Some((inked, blank, ink)) = inked(p, i) else { continue };
            let (_, h) = p.measure(gl, &inked, em, wide);
            let x = left + width(p, pair[0] + blank) + ink;
            p.text(gl, &inked, x, text.y + (text.h - h) * 0.5, em, wide, theme::ink());
        }
        p.unclip(gl);
        if self.focused {
            // The ink about the caret, where the picture of its piece was drawn.
            let i = starts.partition_point(|&s| s <= self.caret).saturating_sub(1).min(edges.len().saturating_sub(1));
            let gap = inked(p, i).and_then(|(inked, blank, ink)| {
                let x = ((left + width(p, starts[i] + blank) + ink) * scale).round() / scale;
                p.gap(gl, &inked, em, wide, left + caret - x).map(|(a, b)| (x + a, x + b))
            });
            // In a field with nothing in it, where it will be before the first letter typed: off the hint's
            // first letter, as a text box's is on an empty line.
            let gap = if count == 0 { Some((f32::NEG_INFINITY, left)) } else { gap };
            let bar = Rect::new(caret_bar(left + caret, gap, 2.0, scale), rect.y + rect.h * 0.22, 2.0, rect.h * 0.56);
            p.fill(gl, bar, 1.0, theme::mark());
        }
    }

    fn byte_at(&self, chars: usize) -> usize {
        byte_of(&self.text, chars)
    }

    /// The pointer's doing put at its character: the text starts at `left` and its first `i`
    /// of `count` characters are `width(i)` wide.
    fn put(&mut self, aim: Aim, left: f32, count: usize, mut width: impl FnMut(usize) -> f32) {
        let x = match aim {
            Aim::Press { x, .. } | Aim::Drag { x } => x - left,
        };
        let at = boundary_at(x, count, &mut width);
        // A press dragged from before it was drawn (and maybe let go of by now) is still a
        // drag: the press is put as one held, and the drag's end after it.
        let after = if matches!(aim, Aim::Press { .. }) { self.after.take() } else { None };
        let held = self.held;
        self.held = held || after.is_some();
        self.point(aim, at);
        if let Some(to) = after {
            let at = boundary_at(to - left, count, &mut width);
            self.point(Aim::Drag { x: to }, at);
        }
        self.held = held;
        if !self.held {
            self.dragging = None;
        }
    }

    /// A press or a drag put at the character boundary `at`.
    fn point(&mut self, aim: Aim, at: usize) {
        let length = self.text.chars().count();
        let at = settled(&self.text, at.min(length));
        match aim {
            Aim::Press { extend: true, .. } => {
                // Shift: from the far end of what was chosen (or from the caret) to here.
                let anchor = match self.selection() {
                    Some((from, to)) if at <= from => to,
                    Some((from, to)) if at >= to => from,
                    Some((from, _)) => self.anchor.unwrap_or(from),
                    None => self.caret,
                };
                self.anchor = (anchor != at).then_some(anchor);
                self.caret = at;
                self.dragging = self.held.then_some(Grab { from: anchor, to: anchor, clicks: 1 });
            }
            Aim::Press { clicks, .. } => {
                let (from, to) = match clicks {
                    1 => (at, at),
                    2 => word_at(&self.text, at),
                    _ => (0, length),
                };
                self.anchor = (from != to).then_some(from);
                self.caret = to;
                self.dragging = self.held.then_some(Grab { from, to, clicks });
            }
            Aim::Drag { .. } => {
                let Some(grab) = self.dragging else { return };
                // Grown from what the press chose -- by characters, or by words after a double
                // click -- to wherever the pointer is.
                let (from, to) = match grab.clicks {
                    1 => (grab.from, at),
                    2 => {
                        let (a, b) = word_at(&self.text, at);
                        if a < grab.from { (grab.to, a) } else { (grab.from, b.max(grab.to)) }
                    }
                    _ => (0, length),
                };
                self.anchor = (from != to).then_some(from);
                self.caret = to;
            }
        }
    }

    /// The pointer in the field. A press puts the caret where it is (two in a row choose a
    /// word, three everything; with Shift, from what was chosen to there); a drag chooses.
    /// Only a focused field heeds it: whether a press elsewhere ends the typing is for the
    /// application to say.
    fn pointer_input(&mut self, input: &Input) {
        match input {
            Input::Pointer { x, y } => {
                self.pointer = (*x, *y);
                if self.dragging.is_some() && self.focused {
                    // The press itself, waiting to be drawn, stays: the drag goes on from it.
                    if matches!(self.aim, Some(Aim::Press { .. })) {
                        if self.held {
                            self.after = Some(*x);
                        }
                    } else {
                        self.aim = Some(Aim::Drag { x: *x });
                    }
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
                self.aim = Some(Aim::Press { x, clicks, extend: modifiers.shift });
                // Held from now on: a move before the next draw is a drag from it.
                self.dragging = Some(Grab { from: self.caret, to: self.caret, clicks });
                self.held = true;
                self.after = None;
            }
            Input::Press { pressed: false, .. } | Input::PointerLeft => {
                // A drag's last move not yet drawn is drawn first, and that is its end.
                if !matches!(self.aim, Some(Aim::Drag { .. })) {
                    self.dragging = None;
                }
                self.held = false;
            }
            _ => {}
        }
    }

    /// Whether the pointer's button, pressed in this field, is still held: a drag choosing.
    pub fn is_dragging(&self) -> bool {
        self.dragging.is_some()
    }

    /// Hand the field input: keys type, and the pointer puts the caret and chooses (see
    /// [`Field::pointer_input`]). What typing came to, if it came to anything.
    pub fn input(&mut self, input: &Input) -> Option<Typed> {
        let Input::Key { key, text, modifiers, .. } = input else {
            self.pointer_input(input);
            return None;
        };
        if !self.focused {
            return None;
        }
        let length = self.text.chars().count();
        // Control, or Command on a Mac: the clipboard's keys, and choosing everything.
        let command = modifiers.control || modifiers.logo;
        if command {
            match key {
                Key::Char('a') => {
                    self.select_all();
                    return None;
                }
                Key::Char('c') => {
                    if let Some(chosen) = self.selected_text().filter(|_| !self.secret) {
                        crate::clipboard::copy(chosen);
                    }
                    return None;
                }
                Key::Char('x') => {
                    if let Some(chosen) = self.selected_text().filter(|_| !self.secret) {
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
        // Moving the caret with Shift held chooses; without, lets go of what was chosen (to
        // its near end, for Left and Right).
        // By words with Control or Alt held -- in a password to its ends, as its dots say nothing
        // of where its words are -- and to the ends with a Mac's Command.
        let by_word = by_words(modifiers);
        let to_ends = modifiers.command || (by_word && self.secret);
        let moving = matches!(key, Key::Left | Key::Right | Key::Home | Key::End);
        if moving {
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
            Key::Enter => return Some(Typed::Entered),
            Key::Left if to_ends => self.caret = 0,
            Key::Right if to_ends => self.caret = length,
            Key::Left if by_word => self.caret = word_before(&self.text, self.caret),
            Key::Right if by_word => self.caret = word_after(&self.text, self.caret),
            Key::Left => self.caret = step_before(&self.text, self.caret),
            Key::Right => self.caret = step_after(&self.text, self.caret),
            Key::Home => self.caret = 0,
            Key::End => self.caret = length,
            Key::Backspace if self.caret > 0 => {
                let from = backspaced(&self.text, self.caret);
                self.text.replace_range(self.byte_at(from)..self.byte_at(self.caret), "");
                self.caret = from;
                return Some(Typed::Changed);
            }
            Key::Delete if self.caret < length => {
                let (from, to) = (self.byte_at(self.caret), self.byte_at(step_after(&self.text, self.caret)));
                self.text.replace_range(from..to, "");
                return Some(Typed::Changed);
            }
            // Control-U, as in a terminal: start again. Not Command-U on a Mac (Command comes
            // as Control with `command`), which is not "clear" there.
            Key::Char('u') if modifiers.control && !modifiers.command => {
                self.text.clear();
                self.caret = 0;
                return Some(Typed::Changed);
            }
            _ => {
                // What a key with Control or Command types is a command, not text.
                if let Some(typed) = text.as_deref().filter(|_| !command) {
                    self.insert(typed);
                    return Some(Typed::Changed);
                }
            }
        }
        None
    }
}

// --- button ---

/// Something to press.
#[derive(Debug, Default)]
pub struct Button {
    pub focused: bool,
    area: Rect,
    hover: bool,
    pressed: bool,
}

impl Button {
    pub const HEIGHT: f32 = theme::ROW_HEIGHT;

    pub fn contains(&self, x: f32, y: f32) -> bool {
        self.area.contains(x, y)
    }

    /// The width a button with this label would like.
    pub fn width(p: &mut Painter, gl: &Gl, label: &str) -> f32 {
        p.measure(gl, label, theme::ROW_EM * 0.86, 8192.0 / p.scale()).0 + theme::ROW_INSET * 2.0
    }

    pub fn draw(&mut self, p: &mut Painter, gl: &Gl, rect: Rect, label: &str) {
        self.area = rect;
        let ground = if self.pressed && self.hover {
            theme::selected()
        } else if self.focused {
            theme::selected()
        } else if self.hover {
            theme::wash(0.11)
        } else {
            theme::raised()
        };
        p.fill(gl, rect, theme::ROW_RADIUS, ground);
        let ink = if self.focused || self.hover { theme::ink() } else { theme::ink_row() };
        p.label(gl, label, rect, theme::ROW_EM * 0.86, ink, 0.5);
    }

    /// The width a button with this icon and label would like; an icon alone is a square.
    pub fn icon_width(p: &mut Painter, gl: &Gl, label: &str) -> f32 {
        if label.is_empty() {
            Self::HEIGHT
        } else {
            Self::width(p, gl, label) + theme::ROW_EM * 0.9 + 12.0
        }
    }

    /// An icon button's ground in `rect`, lit for its state, its corners `radius` round: the
    /// colour what is drawn on it is to be in.
    fn icon_ground(&mut self, p: &mut Painter, gl: &Gl, rect: Rect, radius: f32) -> super::Color {
        self.area = rect;
        let lit = self.focused || (self.pressed && self.hover);
        let ground = if lit {
            theme::selected()
        } else if self.hover {
            theme::wash(0.11)
        } else {
            theme::raised()
        };
        if self.hover || lit {
            p.glow(gl, rect, radius, theme::glow(0.18), 12.0);
        }
        p.fill(gl, rect, radius, ground);
        if self.focused || self.hover { theme::ink() } else { theme::ink_row() }
    }

    /// A round button with nothing drawn on it, for its caller to draw in its middle what it
    /// stands for -- a colour, a line's weight, a number -- as an icon button looks: its ground,
    /// lit as [`Button::draw_icon`]'s is. The colour what is drawn on it is to be in.
    pub fn draw_bare(&mut self, p: &mut Painter, gl: &Gl, rect: Rect) -> super::Color {
        self.icon_ground(p, gl, rect, rect.h.min(rect.w) * 0.5)
    }

    /// A button with an icon, and a label after it unless `label` is empty -- then it is round.
    pub fn draw_icon(&mut self, p: &mut Painter, gl: &Gl, rect: Rect, icon: super::Icon, label: &str) {
        let radius = if label.is_empty() { rect.h.min(rect.w) * 0.5 } else { theme::ROW_RADIUS };
        let ink = self.icon_ground(p, gl, rect, radius);
        let side = (theme::ROW_EM * 0.9).min(rect.h * 0.6);
        if label.is_empty() {
            super::icons::draw(p, gl, icon, Rect::new(rect.x + (rect.w - side) * 0.5, rect.y + (rect.h - side) * 0.5, side, side), ink);
        } else {
            let mark = Rect::new(rect.x + theme::ROW_INSET * 0.8, rect.y + (rect.h - side) * 0.5, side, side);
            super::icons::draw(p, gl, icon, mark, ink);
            let text = Rect { x: mark.right() + 12.0, w: rect.right() - mark.right() - 12.0 - theme::ROW_INSET * 0.8, ..rect };
            p.label(gl, label, text, theme::ROW_EM * 0.86, ink, 0.0);
        }
    }

    /// Returns whether it was pressed.
    pub fn input(&mut self, input: &Input) -> bool {
        match input {
            Input::Pointer { x, y } => self.hover = self.area.contains(*x, *y),
            Input::PointerLeft => {
                self.hover = false;
                self.pressed = false;
            }
            Input::Press { pressed: true, .. } => self.pressed = self.hover,
            Input::Press { pressed: false, .. } => return std::mem::take(&mut self.pressed) && self.hover,
            Input::Key { key: Key::Enter | Key::Space, .. } if self.focused => return true,
            _ => {}
        }
        false
    }
}

// --- a question ---

/// What a [`Confirm`] said of an input ([`Confirm::said`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmSaid {
    /// The yes, at the right: "Delete", "Save" -- or a notice's one button.
    Yes,
    /// The no, left of it: "Cancel"; and Escape.
    No,
    /// The third answer of a question that has one ([`Confirm::three`]), apart at the left: "Don't
    /// save".
    Other,
}

/// A question over a window, answered yes or no: "Close this tab? sleep is still running in
/// it." The pane floats over everything, the window dimmed behind it; while it is up the
/// application gives it all of the input. Return answers with the button lit (the yes, to
/// begin with, or the no for [`Confirm::careful`]), Escape is no, the arrows and Tab go between
/// the buttons, the pointer presses any. A question may have a third answer ([`Confirm::three`]),
/// and a pane that only says something has one button ([`Confirm::notice`]).
#[derive(Debug)]
pub struct Confirm {
    pub text: String,
    yes_label: String,
    /// Empty for a notice, which has no no.
    no_label: String,
    yes: Button,
    no: Button,
    /// The third answer and its button ([`Confirm::three`]).
    other: Option<(String, Button)>,
    /// The button lit, which Return answers with.
    lit: ConfirmSaid,
}

impl Confirm {
    pub fn new(text: impl Into<String>, yes: impl Into<String>, no: impl Into<String>) -> Confirm {
        Confirm { text: text.into(), yes_label: yes.into(), no_label: no.into(), yes: Button::default(), no: Button::default(), other: None, lit: ConfirmSaid::Yes }
    }

    /// A question whose yes destroys or ends something -- delete, empty, forget, remove, quit or
    /// close with work going -- which starts on the no: a Return typed on from what came before
    /// it loses nothing.
    pub fn careful(text: impl Into<String>, yes: impl Into<String>, no: impl Into<String>) -> Confirm {
        Confirm { lit: ConfirmSaid::No, ..Confirm::new(text, yes, no) }
    }

    /// A question with a third answer, as a Mac asks before a document with changes is closed:
    /// "Save" (the yes, lit: it loses nothing), "Cancel" (the no) beside it, and "Don't save"
    /// (`other`) apart at the left. Read with [`Confirm::said`].
    pub fn three(text: impl Into<String>, yes: impl Into<String>, other: impl Into<String>, no: impl Into<String>) -> Confirm {
        Confirm { other: Some((other.into(), Button::default())), ..Confirm::new(text, yes, no) }
    }

    /// A pane that only says something -- what went wrong, say -- closed by its one button
    /// ("Done"), by Return or by Escape: [`ConfirmSaid::Yes`] whichever.
    pub fn notice(text: impl Into<String>, done: impl Into<String>) -> Confirm {
        Confirm::new(text, done, "")
    }

    /// The answers, left to right.
    fn order(&self) -> Vec<ConfirmSaid> {
        let mut order = Vec::with_capacity(3);
        if self.other.is_some() {
            order.push(ConfirmSaid::Other);
        }
        if !self.no_label.is_empty() {
            order.push(ConfirmSaid::No);
        }
        order.push(ConfirmSaid::Yes);
        order
    }

    /// Drawn over `all`, the whole window.
    pub fn draw(&mut self, p: &mut Painter, gl: &Gl, all: Rect) {
        let em = theme::ROW_EM * 0.8;
        let w = (all.w - 48.0).min(820.0);
        let (_, text_h) = p.measure_left(gl, &self.text, em, w - 56.0);
        let h = 28.0 + text_h + 28.0 + Button::HEIGHT + 28.0;
        let pane = Rect::new(all.x + (all.w - w) * 0.5, all.y + (all.h * 0.36 - h * 0.5).max(24.0), w, h);
        super::look::scrim(p, gl, all);
        p.fill(gl, pane, 24.0, theme::ground());
        super::look::glass(p, gl, pane, 24.0, 1.0);
        let mut inner = pane.inset(28.0);
        p.text_left(gl, &self.text, inner.x, inner.y, em, inner.w, theme::ink());
        let mut buttons = inner.take_bottom(Button::HEIGHT);
        let bw = |p: &mut Painter, label: &str| Button::width(p, gl, label).max(180.0);
        let lit = self.lit;
        let yes_w = bw(p, &self.yes_label);
        self.yes.focused = lit == ConfirmSaid::Yes;
        self.yes.draw(p, gl, Rect { x: buttons.right() - yes_w, w: yes_w, ..buttons }, &self.yes_label);
        buttons.w -= yes_w + 12.0;
        if !self.no_label.is_empty() {
            let no_w = bw(p, &self.no_label);
            self.no.focused = lit == ConfirmSaid::No;
            self.no.draw(p, gl, Rect { x: buttons.right() - no_w, w: no_w, ..buttons }, &self.no_label);
            buttons.w -= no_w + 12.0;
        }
        if let Some((label, other)) = self.other.as_mut() {
            let other_w = bw(p, label).min(buttons.w.max(0.0));
            other.focused = lit == ConfirmSaid::Other;
            other.draw(p, gl, Rect { w: other_w, ..buttons }, label);
        }
    }

    /// What the input answered, `None` while it is still being asked.
    pub fn said(&mut self, input: &Input) -> Option<ConfirmSaid> {
        if let Input::Key { key, modifiers, .. } = input {
            let order = self.order();
            let at = order.iter().position(|a| *a == self.lit).unwrap_or(order.len() - 1);
            let (before, after) = (order[(at + order.len() - 1) % order.len()], order[(at + 1) % order.len()]);
            match key {
                // A notice's one button is its only answer.
                Key::Escape => return Some(if self.no_label.is_empty() { ConfirmSaid::Yes } else { ConfirmSaid::No }),
                // Return only: a space typed on into a terminal as the question came up is no answer.
                Key::Enter => return Some(self.lit),
                // To the button beside: with two, either way is the other one.
                Key::Left | Key::Up => self.lit = before,
                Key::Tab if modifiers.shift => self.lit = before,
                Key::Right | Key::Down | Key::Tab => self.lit = after,
                _ => {}
            }
            return None;
        }
        if self.yes.input(input) {
            return Some(ConfirmSaid::Yes);
        }
        if !self.no_label.is_empty() && self.no.input(input) {
            return Some(ConfirmSaid::No);
        }
        if let Some((_, other)) = self.other.as_mut() {
            if other.input(input) {
                return Some(ConfirmSaid::Other);
            }
        }
        None
    }

    /// `Some(true)` for yes, `Some(false)` for no, `None` while it is still being asked. (A third
    /// answer is `Some(false)` here: a question with one is read with [`Confirm::said`].)
    pub fn input(&mut self, input: &Input) -> Option<bool> {
        self.said(input).map(|said| said == ConfirmSaid::Yes)
    }
}

// --- a menu ---

/// What a [`Menu`] said of an input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuSaid {
    /// This row was chosen: the menu has done its work.
    Chose(usize),
    /// Escape, or a press outside it: closed, and nothing else is to be done.
    Closed,
}

/// A menu at a point of the window: a [`List`] on a pane of glass, as wide as its widest row
/// (320 to 620), kept 12 inside the window and no taller than it (a long one scrolls). While it
/// is open the application gives it the input first; arrows and Enter work it, Escape or a
/// press outside close it.
#[derive(Debug, Default)]
pub struct Menu {
    /// Where it opens: its top left, moved in to stay in the window.
    pub at: (f32, f32),
    pub list: List,
    /// Where it was last drawn, for a press to be inside or out.
    area: Rect,
}

impl Menu {
    pub const NARROWEST: f32 = 320.0;
    pub const WIDEST: f32 = 620.0;

    pub fn new(at: (f32, f32)) -> Menu {
        let mut list = List::default();
        list.focused = true;
        Menu { at, list, area: Rect::default() }
    }

    /// Where it is drawn with `rows`, in `within` (the window).
    pub fn rect(&self, p: &mut Painter, gl: &Gl, rows: &[Row], within: Rect) -> Rect {
        let max = 8192.0 / p.scale();
        let per_row = theme::ROW_HEIGHT + theme::ROW_GAP;
        let h = (rows.len() as f32 * per_row + 16.0).min(within.h - 24.0).max(0.0);
        let scrolls = rows.len() as f32 * per_row - theme::ROW_GAP > h - 20.0;
        let mut widest: f32 = 0.0;
        for row in rows {
            let mut w = if row.heading { p.measure(gl, &row.label, theme::FOOTER_EM, max).0 } else { p.measure(gl, &row.label, theme::ROW_EM, max).0 };
            if !row.heading {
                if let Some(trailing) = row.trailing.as_deref().filter(|t| !t.is_empty()) {
                    w += p.measure(gl, trailing, theme::ROW_EM * 0.8, max).0 + 24.0;
                }
                if row.picture.is_some() {
                    w += theme::ROW_EM * 1.15 + 12.0;
                } else if row.icon.is_some() {
                    w += theme::ROW_EM * 0.95 + 18.0;
                }
            }
            widest = widest.max(w);
        }
        // The row's insets, the list's inset in the pane, and the scrollbar's room.
        let w = (widest + theme::ROW_INSET * 2.0 + 20.0 + if scrolls { theme::SCROLL_WIDTH + 12.0 } else { 0.0 }).ceil().clamp(Self::NARROWEST, Self::WIDEST).min(within.w - 24.0);
        let x = self.at.0.min(within.right() - w - 12.0).max(within.x + 12.0);
        let y = self.at.1.min(within.bottom() - h - 12.0).max(within.y + 12.0);
        Rect::new(x, y, w, h)
    }

    /// Drawn over everything, in `within` (the window).
    pub fn draw(&mut self, p: &mut Painter, gl: &Gl, rows: &[Row], within: Rect) {
        let rect = self.rect(p, gl, rows, within);
        self.area = rect;
        // On the ground's own colour under the glass: a menu over pictures is read, not seen
        // through.
        p.glow(gl, rect, 20.0, [0.0, 0.0, 0.0, 0.45], 24.0);
        p.fill(gl, rect, 20.0, theme::ground());
        super::look::glass(p, gl, rect, 20.0, 1.0);
        self.list.draw(p, gl, rect.inset(10.0), rows);
    }

    /// Whether `(x, y)` is on it, as last drawn.
    pub fn contains(&self, x: f32, y: f32) -> bool {
        self.area.contains(x, y)
    }

    /// The pointer is at `pointer` (the application's own idea of it, as presses carry none).
    pub fn input(&mut self, input: &Input, pointer: (f32, f32)) -> Option<MenuSaid> {
        match input {
            Input::Key { key: Key::Escape, .. } => return Some(MenuSaid::Closed),
            Input::Press { pressed: true, .. } if !self.area.contains(pointer.0, pointer.1) => return Some(MenuSaid::Closed),
            _ => {}
        }
        self.list.input(input).map(MenuSaid::Chose)
    }
}

#[cfg(test)]
mod menu_tests {
    use super::*;
    use crate::Modifiers;

    #[test]
    fn escape_or_a_press_outside_closes_and_enter_chooses() {
        let key = |key: Key| Input::Key { key, text: None, modifiers: Modifiers::default(), letter: None };
        let press = Input::Press { pressed: true, modifiers: Modifiers::default() };
        let mut menu = Menu::new((100.0, 100.0));
        menu.area = Rect::new(100.0, 100.0, 400.0, 200.0);
        assert_eq!(menu.input(&key(Key::Escape), (0.0, 0.0)), Some(MenuSaid::Closed));
        assert_eq!(menu.input(&press, (50.0, 50.0)), Some(MenuSaid::Closed));
        assert_eq!(menu.input(&press, (150.0, 150.0)), None);
        assert!(menu.list.focused);
    }
}

#[cfg(test)]
mod confirm_tests {
    use super::*;
    use crate::Modifiers;

    fn key(key: Key) -> Input {
        Input::Key { key, text: None, modifiers: Modifiers::default(), letter: None }
    }

    #[test]
    fn control_left_and_right_move_by_words() {
        let text = "one, two_b caf\u{e9} -- can't ";
        let stops = |step: fn(&str, usize) -> usize, mut at: usize| {
            let mut all = Vec::new();
            while all.last() != Some(&at) {
                all.push(at);
                at = step(text, at);
            }
            all
        };
        assert_eq!(stops(word_after, 0), [0, 3, 10, 15, 24, 25]);
        assert_eq!(stops(word_before, 25), [25, 19, 11, 5, 0]);
        assert_eq!((word_before("", 0), word_after("", 0)), (0, 0));

        let held = |key: Key, modifiers: Modifiers| Input::Key { key, text: None, modifiers, letter: None };
        let control = Modifiers { control: true, ..Default::default() };
        let mut f = Field { focused: true, ..Field::default() };
        f.insert("one two three");
        f.input(&held(Key::Left, control));
        assert_eq!(f.caret, 8);
        f.input(&held(Key::Left, Modifiers { shift: true, ..control }));
        assert_eq!(f.selected_text().as_deref(), Some("two "));
        f.input(&held(Key::Right, Modifiers { alt: true, ..Default::default() }));
        assert_eq!((f.caret, f.selected_text()), (13, None), "on from the near end of what was chosen");
        // A Mac's Command: the line's ends. And a password shows nothing of its words.
        f.input(&held(Key::Left, Modifiers { command: true, ..control }));
        assert_eq!(f.caret, 0);
        f.secret = true;
        f.input(&held(Key::Right, control));
        assert_eq!(f.caret, 13);
    }

    #[test]
    fn a_careful_question_starts_on_the_no() {
        let mut c = Confirm::careful("Delete it? It cannot be had back.", "Delete", "Cancel");
        assert_eq!(c.input(&key(Key::Enter)), Some(false));
        let mut c = Confirm::careful("Delete it?", "Delete", "Cancel");
        assert_eq!(c.input(&key(Key::Left)), None);
        assert_eq!(c.input(&key(Key::Enter)), Some(true));
        assert_eq!(Confirm::careful("Delete it?", "Delete", "Cancel").input(&key(Key::Escape)), Some(false));
    }

    #[test]
    fn a_question_with_a_third_answer_has_it_apart_at_the_left() {
        let mut c = Confirm::three("Save the changes to plan.pdf?", "Save", "Don't save", "Cancel");
        assert_eq!(c.said(&key(Key::Enter)), Some(ConfirmSaid::Yes), "Save lit: it loses nothing");
        assert_eq!(c.said(&key(Key::Escape)), Some(ConfirmSaid::No));
        // Left to right: Don't save, Cancel, Save -- the arrows and Tab go round them.
        assert_eq!(c.said(&key(Key::Left)), None);
        assert_eq!(c.said(&key(Key::Enter)), Some(ConfirmSaid::No));
        assert_eq!(c.said(&key(Key::Left)), None);
        assert_eq!(c.said(&key(Key::Enter)), Some(ConfirmSaid::Other));
        assert_eq!(c.said(&key(Key::Tab)), None);
        assert_eq!(c.said(&key(Key::Enter)), Some(ConfirmSaid::No));
        let shift_tab = Input::Key { key: Key::Tab, text: None, modifiers: Modifiers { shift: true, ..Default::default() }, letter: None };
        assert_eq!(c.said(&shift_tab), None);
        assert_eq!(c.said(&key(Key::Enter)), Some(ConfirmSaid::Other));
        assert_eq!(c.said(&key(Key::Right)), None);
        assert_eq!(c.said(&key(Key::Right)), None);
        assert_eq!(c.input(&key(Key::Enter)), Some(true), "round to Save");
        // Its third answer is no yes to `input`.
        assert_eq!(c.said(&key(Key::Right)), None);
        assert_eq!(c.input(&key(Key::Enter)), Some(false));
    }

    #[test]
    fn a_notice_is_closed_by_its_one_button_return_or_escape() {
        let mut c = Confirm::notice("plan.pdf could not be saved.", "Done");
        assert_eq!(c.said(&key(Key::Left)), None);
        assert_eq!(c.said(&key(Key::Enter)), Some(ConfirmSaid::Yes), "nowhere else to go");
        assert_eq!(c.said(&key(Key::Escape)), Some(ConfirmSaid::Yes));
        assert_eq!(c.said(&key(Key::Space)), None);
    }

    #[test]
    fn return_is_yes_escape_is_no() {
        let mut c = Confirm::new("Close this tab?", "Close", "Cancel");
        assert_eq!(c.input(&key(Key::Char('x'))), None);
        assert_eq!(c.input(&key(Key::Space)), None);
        assert_eq!(c.input(&key(Key::Enter)), Some(true));
        assert_eq!(c.input(&key(Key::Escape)), Some(false));
        // Over to the no: Return is no.
        assert_eq!(c.input(&key(Key::Left)), None);
        assert_eq!(c.input(&key(Key::Enter)), Some(false));
        assert_eq!(c.input(&key(Key::Tab)), None);
        assert_eq!(c.input(&key(Key::Enter)), Some(true));
    }
}

#[cfg(test)]
mod field_tests {
    use super::*;
    use crate::Modifiers;

    /// A field of `text` at the left of the window, each character 10 wide.
    fn field(text: &str) -> Field {
        let mut f = Field::default();
        f.set(text);
        f.focused = true;
        f.area = Rect::new(0.0, 0.0, 600.0, 40.0);
        f
    }

    #[test]
    fn a_long_line_is_cut_into_pieces_at_spaces_and_never_before_a_joining_mark() {
        let line: Vec<char> = "word ".repeat(40).chars().collect();
        let starts = pieces(&line);
        assert_eq!((starts[0], *starts.last().unwrap()), (0, line.len()));
        for pair in starts.windows(2) {
            assert!(pair[1] > pair[0] && pair[1] - pair[0] <= PIECE);
            // Each but the last ends after a space.
            assert!(pair[1] == line.len() || line[pair[1] - 1] == ' ');
        }
        // No space to cut at: cut at the most a piece holds.
        assert_eq!(pieces(&vec!['a'; 100]), vec![0, 48, 96, 100]);
        // A short line is one piece, and an empty one none wide.
        assert_eq!(pieces(&['a', 'b']), vec![0, 2]);
        assert_eq!(pieces(&[]), vec![0, 0]);
        // An accent that would begin a piece stays with its letter.
        let mut marked = vec!['a'; 100];
        marked[48] = '\u{301}';
        assert_eq!(pieces(&marked)[1], 47);
    }

    #[test]
    fn a_full_field_slides_only_to_keep_the_caret_in_sight() {
        // A text 1000 long in a field with room for 206: 800 is the furthest it slides.
        // Typed at the end: the caret at the right edge.
        assert_eq!(slid(0.0, 1000.0, 1000.0, 206.0, 60.0), 800.0);
        // A step left from there moves nothing: the caret walks into the text...
        assert_eq!(slid(800.0, 990.0, 1000.0, 206.0, 60.0), 800.0);
        // ...until it is near the left edge, and then the text comes with it, 60 of it before.
        assert_eq!(slid(800.0, 850.0, 1000.0, 206.0, 60.0), 790.0);
        // Home: the start. And back right: 60 of the text after the caret.
        assert_eq!(slid(790.0, 0.0, 1000.0, 206.0, 60.0), 0.0);
        assert_eq!(slid(0.0, 150.0, 1000.0, 206.0, 60.0), 10.0);
        // Put by the pointer: wherever in sight, nothing moves.
        assert_eq!(slid(400.0, 405.0, 1000.0, 206.0, 0.0), 400.0);
        assert_eq!(slid(400.0, 595.0, 1000.0, 206.0, 0.0), 400.0);
        // Text deleted: no empty room left at the right.
        assert_eq!(slid(800.0, 500.0, 500.0, 206.0, 0.0), 300.0);
        // A text that fits is not slid.
        assert_eq!(slid(50.0, 100.0, 100.0, 206.0, 60.0), 0.0);
        // A field too narrow for the room about the caret still shows the caret.
        let narrow = slid(0.0, 500.0, 1000.0, 40.0, 60.0);
        assert!(narrow <= 500.0 && narrow >= 500.0 - 40.0, "{narrow}");
    }

    /// The pointer's doing put at its character, as a draw does.
    fn drawn(f: &mut Field) {
        if let Some(aim) = f.aim.take() {
            let count = f.text.chars().count();
            f.put(aim, 0.0, count, |i| i as f32 * 10.0);
        }
    }

    #[test]
    fn a_click_or_a_drag_that_comes_whole_before_a_draw() {
        // Pressed and let go of before the field was drawn: a click, and a move after it is
        // no drag.
        let mut f = field("holiday.jpeg");
        f.input(&Input::Pointer { x: 31.0, y: 20.0 });
        f.input(&Input::Press { pressed: true, modifiers: Modifiers::default() });
        release(&mut f);
        drawn(&mut f);
        assert_eq!((f.caret, f.selection()), (3, None));
        moved(&mut f, 90.0);
        assert_eq!(f.selection(), None, "nothing held, nothing chosen");
        // Pressed, moved and let go of, all before a draw after the press's: the drag's end
        // is drawn.
        press(&mut f, 0.0, false);
        f.input(&Input::Pointer { x: 70.0, y: 20.0 });
        release(&mut f);
        drawn(&mut f);
        assert_eq!(f.selected_text().as_deref(), Some("holiday"));
        assert!(!f.is_dragging());
        // Pressed, moved and let go of before even the press was drawn (a quick drag, or one
        // done while the window was busy): still what was dragged over.
        let mut f = field("holiday.jpeg");
        f.input(&Input::Pointer { x: 0.0, y: 20.0 });
        f.input(&Input::Press { pressed: true, modifiers: Modifiers::default() });
        f.input(&Input::Pointer { x: 40.0, y: 20.0 });
        f.input(&Input::Pointer { x: 70.0, y: 20.0 });
        release(&mut f);
        drawn(&mut f);
        assert_eq!(f.selected_text().as_deref(), Some("holiday"));
        assert!(!f.is_dragging());
        // And still held at the draw: the drag goes on from there.
        let mut f = field("holiday.jpeg");
        f.input(&Input::Pointer { x: 0.0, y: 20.0 });
        f.input(&Input::Press { pressed: true, modifiers: Modifiers::default() });
        f.input(&Input::Pointer { x: 30.0, y: 20.0 });
        drawn(&mut f);
        assert_eq!(f.selected_text().as_deref(), Some("hol"));
        moved(&mut f, 70.0);
        assert_eq!(f.selected_text().as_deref(), Some("holiday"));
    }

    fn press(f: &mut Field, x: f32, shift: bool) {
        f.input(&Input::Pointer { x, y: 20.0 });
        f.input(&Input::Press { pressed: true, modifiers: Modifiers { shift, ..Modifiers::default() } });
        drawn(f);
    }

    fn release(f: &mut Field) {
        f.input(&Input::Press { pressed: false, modifiers: Modifiers::default() });
    }

    fn moved(f: &mut Field, x: f32) {
        f.input(&Input::Pointer { x, y: 20.0 });
        drawn(f);
    }

    #[test]
    fn the_nearest_boundary_is_found_by_halving() {
        let mono = |i: usize| i as f32 * 10.0;
        assert_eq!(boundary_at(-5.0, 12, mono), 0);
        assert_eq!(boundary_at(14.0, 12, mono), 1);
        assert_eq!(boundary_at(16.0, 12, mono), 2);
        assert_eq!(boundary_at(119.0, 12, mono), 12);
        assert_eq!(boundary_at(500.0, 12, mono), 12);
        assert_eq!(boundary_at(5.0, 0, mono), 0);
        let mut asked = 0;
        boundary_at(333.0, 1000, |i| {
            asked += 1;
            i as f32 * 10.0
        });
        assert!(asked < 16, "a long line is measured a few times, not a thousand ({asked})");
    }

    #[test]
    fn words_are_runs_of_one_kind() {
        assert_eq!(word_at("holiday.jpeg", 3), (0, 7));
        assert_eq!(word_at("holiday.jpeg", 7), (7, 8), "the dot alone");
        assert_eq!(word_at("holiday.jpeg", 9), (8, 12));
        assert_eq!(word_at("holiday.jpeg", 12), (8, 12), "at the end, the last word");
        assert_eq!(word_at("my  film_2.mkv", 3), (2, 4), "the spaces between");
        assert_eq!(word_at("my  film_2.mkv", 6), (4, 10), "an underscore is part of a word");
        assert_eq!(word_at("", 0), (0, 0));
        assert_eq!(word_at("café crème", 2), (0, 4), "in characters");
    }

    /// The room's keyboard types emoji: one of several characters -- a flag, a family, a thumb with
    /// its skin tone -- is one to the caret and to Backspace. A flag lost its second half, and
    /// was a letter in a box.
    #[test]
    fn an_emoji_of_several_characters_is_one() {
        let key = |key: Key| Input::Key { key, text: None, modifiers: Modifiers::default(), letter: None };
        let flag = "\u{1F1EE}\u{1F1E9}";
        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
        for one in [flag, family, "\u{1F44D}\u{1F3FD}", "\u{2764}\u{FE0F}", "1\u{FE0F}\u{20E3}"] {
            let count = one.chars().count();
            let mut f = field(&format!("a{one}{one}b"));
            f.input(&key(Key::Left));
            f.input(&key(Key::Left));
            assert_eq!(f.caret, 1 + count, "over all of {one}");
            f.input(&key(Key::Right));
            assert_eq!(f.caret, 1 + count * 2);
            assert_eq!(f.input(&key(Key::Backspace)), Some(Typed::Changed));
            assert_eq!(f.text, format!("a{one}b"));
            f.input(&key(Key::Home));
            f.input(&key(Key::Right));
            assert_eq!(f.input(&key(Key::Delete)), Some(Typed::Changed));
            assert_eq!(f.text, "ab");
            // Pressed in the middle of it: beside it.
            let mut f = field(&format!("a{one}b"));
            for x in 0..count {
                press(&mut f, 14.0 + 10.0 * x as f32, false);
                release(&mut f);
                assert!(f.caret <= 1 || f.caret == 1 + count, "at {} in {one}", f.caret);
            }
        }
        // A letter with its accent apart (a Mac's file names): one to go over, and Delete takes
        // the letter with it; Backspace takes the accent off, as everywhere.
        let mut f = field("cafe\u{301}s");
        f.input(&key(Key::Left));
        f.input(&key(Key::Left));
        assert_eq!(f.caret, 3);
        f.input(&key(Key::Right));
        assert_eq!(f.input(&key(Key::Backspace)), Some(Typed::Changed));
        assert_eq!(f.text, "cafes");
        let mut f = field("cafe\u{301}s");
        f.caret = 3;
        f.input(&key(Key::Delete));
        assert_eq!(f.text, "cafs");
    }

    #[test]
    fn a_click_puts_the_caret_and_clears_the_choice() {
        let mut f = field("holiday.jpeg");
        f.select(0, 7);
        press(&mut f, 31.0, false);
        release(&mut f);
        assert_eq!((f.caret, f.selection()), (3, None));
        f.input(&Input::Key { key: Key::Char('x'), text: Some("X".into()), modifiers: Modifiers::default(), letter: Some('x') });
        assert_eq!(f.text, "holXiday.jpeg", "typed where it was put");
    }

    #[test]
    fn a_field_s_chords_on_any_layout_and_command_u_is_not_clear() {
        let chord = |c: char, code: u32, modifiers: Modifiers| {
            let event = crate::Event::Key { window: crate::WindowId(1), key: Key::Char(c), code, pressed: true, repeat: false, text: Some(c.to_string()), modifiers };
            Input::of(&event, 1.0).unwrap()
        };
        let control = Modifiers { control: true, ..Default::default() };
        let command = Modifiers { control: true, command: true, ..Default::default() };
        // Russian: Control-Ф (on A's key, 30) chooses everything, as Control-A does.
        let mut f = field("holiday.jpeg");
        f.input(&chord('\u{444}', 30, control));
        assert_eq!(f.selection(), Some((0, 12)));
        // Command-U on a Mac leaves the text; Control-U clears it.
        let mut f = field("holiday.jpeg");
        f.input(&chord('u', 22, command));
        assert_eq!(f.text, "holiday.jpeg");
        f.input(&chord('u', 22, control));
        assert_eq!(f.text, "");
        // Typed without a chord, the layout's letter goes as it is.
        let mut f = field("");
        f.input(&chord('\u{444}', 30, Modifiers::default()));
        assert_eq!(f.text, "\u{444}");
    }

    #[test]
    fn a_drag_chooses_either_way() {
        let mut f = field("holiday.jpeg");
        press(&mut f, 20.0, false);
        moved(&mut f, 70.0);
        assert_eq!(f.selected_text().as_deref(), Some("liday"));
        moved(&mut f, 0.0);
        assert_eq!(f.selected_text().as_deref(), Some("ho"), "back past where it began");
        release(&mut f);
        moved(&mut f, 110.0);
        assert_eq!(f.selected_text().as_deref(), Some("ho"), "let go of, a move chooses nothing more");
        assert!(!f.is_dragging());
    }

    #[test]
    fn two_clicks_a_word_three_everything() {
        let mut f = field("holiday.jpeg");
        press(&mut f, 92.0, false);
        release(&mut f);
        press(&mut f, 92.0, false);
        assert_eq!(f.selected_text().as_deref(), Some("jpeg"));
        // Dragged on from a double click: word by word.
        moved(&mut f, 22.0);
        assert_eq!(f.selected_text().as_deref(), Some("holiday.jpeg"));
        release(&mut f);
        press(&mut f, 92.0, false);
        assert_eq!(f.selected_text().as_deref(), Some("holiday.jpeg"), "the third: all of it");
        release(&mut f);
        // Far from the last: a first click again.
        press(&mut f, 30.0, false);
        assert_eq!((f.caret, f.selection()), (3, None));
    }

    #[test]
    fn shift_click_extends_from_the_caret_or_the_choice() {
        let mut f = field("holiday.jpeg");
        press(&mut f, 20.0, false);
        release(&mut f);
        press(&mut f, 70.0, true);
        assert_eq!(f.selected_text().as_deref(), Some("liday"));
        release(&mut f);
        press(&mut f, 100.0, true);
        assert_eq!(f.selected_text().as_deref(), Some("liday.jp"), "further, from the same end");
        release(&mut f);
        press(&mut f, 0.0, true);
        assert_eq!(f.selected_text().as_deref(), Some("holiday.jp"), "before it: from its other end");
    }

    #[test]
    fn an_unfocused_field_or_a_press_outside_does_nothing() {
        let mut f = field("holiday.jpeg");
        f.select(0, 7);
        f.focused = false;
        press(&mut f, 31.0, false);
        assert_eq!(f.selected_text().as_deref(), Some("holiday"));
        f.focused = true;
        f.input(&Input::Pointer { x: 800.0, y: 20.0 });
        f.input(&Input::Press { pressed: true, modifiers: Modifiers::default() });
        drawn(&mut f);
        assert_eq!(f.selected_text().as_deref(), Some("holiday"), "outside it: the application's to say");
    }

    #[test]
    fn a_caret_s_bar_is_on_the_edge_between_two_letters_and_off_both() {
        assert_eq!(caret_bar(100.0, None, 2.0, 1.0), 99.0);
        // Room on both sides: on the edge. Near one letter: a pixel from it.
        assert_eq!(caret_bar(100.0, Some((95.0, 105.0)), 2.0, 1.0), 99.0);
        assert_eq!(caret_bar(100.0, Some((99.0, 103.0)), 2.0, 1.0), 100.0);
        assert_eq!(caret_bar(100.0, Some((97.0, 101.0)), 2.0, 1.0), 98.0);
        // After a letter and before a space; before the first letter.
        assert_eq!(caret_bar(100.0, Some((99.0, 120.0)), 2.0, 1.0), 100.0);
        assert_eq!(caret_bar(100.0, Some((f32::NEG_INFINITY, 100.0)), 2.0, 1.0), 97.0);
        // No more room than the bar takes: in the middle of it.
        assert_eq!(caret_bar(100.0, Some((99.0, 101.0)), 2.0, 1.0), 99.0);
        // At two and a half device pixels to one, still on a whole one.
        let bar = caret_bar(100.3, None, 2.0, 2.5);
        assert!(((bar * 2.5).round() - bar * 2.5).abs() < 1e-3 && (bar + 1.0 - 100.3).abs() <= 0.2 + 1e-3, "{bar}");
    }

    /// The caret as it is drawn: on neither of the letters it stands between, wherever in the text,
    /// in every sort of field.
    #[test]
    fn a_field_s_caret_is_drawn_between_two_letters_and_on_neither() {
        let Some((gl, mut p)) = Gl::new().ok().and_then(|gl| Painter::new(&gl).ok().map(|p| (gl, p))) else {
            eprintln!("no GL on this machine: not tried");
            return;
        };
        use glow::HasContext;
        let g = gl.api();
        let (w, h) = (700usize, 60usize);
        unsafe {
            let picture = g.create_texture().unwrap();
            g.bind_texture(glow::TEXTURE_2D, Some(picture));
            g.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, w as i32, h as i32, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
            let framebuffer = g.create_framebuffer().unwrap();
            g.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
            g.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(picture), 0);
            g.viewport(0, 0, w as i32, h as i32);
        }
        let mut drawn = |f: &mut Field| {
            p.begin(&gl, (w as u32, h as u32), 1.0, [0.0, 0.0, 0.0, 1.0]);
            f.draw(&mut p, &gl, Rect::new(0.0, 0.0, w as f32, h as f32));
            let mut pixels = vec![0u8; w * h * 4];
            unsafe { g.read_pixels(0, 0, w as i32, h as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut pixels))) };
            pixels
        };
        // The columns in which two pictures differ, over the caret's middle rows.
        let columns = |a: &[u8], b: &[u8]| -> Vec<usize> {
            (0..w).filter(|x| (h * 3 / 10..h * 7 / 10).any(|y| (0..3).any(|c| a[(y * w + x) * 4 + c].abs_diff(b[(y * w + x) * 4 + c]) > 40))).collect()
        };
        // Letters with straight sides, which a font gives room on both; long enough in one case to
        // be set in pieces and to slide.
        for (text, align, secret) in [("HIN IH  NIH", 0.0, false), ("HIN IH  NIH", 0.5, false), ("HIN IH  NIH", 1.0, false), ("HIHIH", 0.0, true), (&*"HIN IHI ".repeat(14), 0.0, false)] {
            let mut f = Field { text: text.into(), align, secret, ..Field::default() };
            for caret in 0..=text.chars().count() {
                f.caret = caret;
                f.focused = false;
                drawn(&mut f);
                let plain = drawn(&mut f);
                let blank = drawn(&mut Field::default());
                f.focused = true;
                let with = drawn(&mut f);
                let (ink, bar) = (columns(&plain, &blank), columns(&plain, &with));
                assert!(bar.len() == 2 && bar[1] == bar[0] + 1, "{text:?} at {caret}: {bar:?}");
                assert!(!ink.iter().any(|x| (bar[0] - 1..=bar[1] + 1).contains(x)), "{text:?} at {caret}, {align}: the bar at {bar:?} is on a letter: {:?}", ink.iter().filter(|x| x.abs_diff(bar[0]) < 14).collect::<Vec<_>>());
                // Right after a letter, before a space or at the end: tight to the letter.
                let letter = caret > 0 && !text[..caret].ends_with(' ');
                if letter && !secret {
                    let end = ink.iter().rev().find(|&&x| x < bar[0]).unwrap();
                    assert!(bar[0] - end <= 5, "{text:?} at {caret}, {align}: the bar at {bar:?}, the letter's end at {end}");
                }
            }
        }
    }
}
