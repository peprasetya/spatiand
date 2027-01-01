//! What the buddy's hand does in the window beyond a click: pressing and dragging things onto
//! a folder, a place along the side, a tab or a step of the path (moved, or copied where they
//! go to another disk or remote, or with Alt or Control held); in the list, onto a folder's
//! line or into what an opened folder holds, a closed folder springing open under a drag held
//! over it (see `tree.rs`); a band drawn round several; a name renamed
//! where it is, as Finder does (a click on the name of the one thing chosen, F2, or the menu);
//! and the menus of the right button -- for the things under it, or for the folder itself.

use std::time::{Duration, Instant};

use spatiand_app::ui::{look as room, theme, Field, Icon, Menu, Painter, Rect, Row, Texture};
use spatiand_app::Modifiers;

use crate::proto::{Item, Kind, Op, Place, ToTab};
use crate::openwith::Choice;
use crate::{list_columns, list_layout, look, own_program, places, tree, Action, Overlay, Shelf, SideRow, SortBy, View, Win, ROW, TILE};

/// How far a press moves before it is a drag (or a band), in the window's pixels.
use spatiand_app::ui::DRAG_AFTER;
/// How long a press held still opens the menu: the right button for a pad or a hand.
const HOLD_FOR_MENU: Duration = Duration::from_millis(800);
/// How long after the click on a chosen name its renaming starts: a second click before then
/// is a double click, which opens it instead.
const RENAME_AFTER: Duration = Duration::from_millis(550);
/// How long something dragged over a tab waits before that tab comes to the front.
const SPRING_AFTER: Duration = Duration::from_millis(700);

/// A press of the button in the folder's pane, not yet let go of.
pub struct Press {
    pub at: (f32, f32),
    /// What it was on, by its place among those shown; none for the folder itself.
    pub on: Option<usize>,
    pub when: Instant,
    /// What was chosen stays so while it may be dragged: the press is on one of several. Let
    /// go of without a drag, only that one is chosen.
    pub choose_on_release: bool,
    /// The press was on the name of the one thing chosen: let go of, it is renamed.
    pub rename_on_release: bool,
    pub moved: bool,
}

/// Things being dragged.
pub struct Drag {
    pub items: Vec<Place>,
    /// The folder the first of them is in (in the list they may be in several): whether they
    /// go to another disk, and so are copied, is said from it.
    pub from: Place,
    /// A closed folder of the list held over, opening after a while.
    pub spring: tree::Spring,
    /// The first of them, to draw under the pointer.
    pub kind: Kind,
    pub picture: Option<Texture>,
    pub target: Option<Target>,
    /// Since when the pointer has been over the tab it is over, for bringing that tab forward.
    pub over_tab: Option<(usize, Instant)>,
    /// The keys held, as of the pointer's last move: Alt copies, Shift moves.
    pub held: Modifiers,
    /// Handed to the room, which from then on says where it is (over this window or any
    /// other) instead of the pointer's own events.
    pub in_room: bool,
}

/// Something dragged from elsewhere -- another SpatiShelf, another application -- over this
/// window.
pub struct Incoming {
    /// What it is, as places, once read.
    pub items: Vec<Place>,
    pub target: Option<Target>,
    /// The form it was read in, which is the one taken.
    pub form: String,
    /// A file that is nowhere yet -- a picture dragged out of a page -- by the name it comes
    /// with: its bytes are read in `form` when it is let go of.
    pub named: Option<String>,
}

/// How places are handed between SpatiShelfs, remotes and all: as themselves.
pub const PLACES_FORM: &str = "application/x-spatiand-places";
const URI_FORM: &str = "text/uri-list";
const TEXT_FORM: &str = "text/plain;charset=utf-8";
/// A file's own bytes, with its name: how a page's picture is dragged out of SpatiMesh
/// (`application/octet-stream;name="a.jpg"`, Chromium's on Wayland).
const CONTENTS_FORM: &str = "application/octet-stream";

/// The name a form of a file's own bytes gives it, as a name in a folder: no path, and not
/// hidden. `None` if the form is not such a one.
fn contents_name(form: &str) -> Option<String> {
    let (kind, rest) = form.split_once(';')?;
    if !kind.trim().eq_ignore_ascii_case(CONTENTS_FORM) {
        return None;
    }
    let value = rest.split(';').find_map(|p| p.trim().strip_prefix("name="))?.trim();
    let name = match value.strip_prefix('"') {
        // In quotes, a backslash before a quote or a backslash.
        Some(quoted) => {
            let mut name = String::new();
            let mut chars = quoted.chars();
            while let Some(c) = chars.next() {
                match c {
                    '"' => break,
                    '\\' => name.extend(chars.next()),
                    c => name.push(c),
                }
            }
            name
        }
        None => value.to_string(),
    };
    let name = name.rsplit(['/', '\\']).next().unwrap_or("").trim().trim_start_matches('.').to_string();
    (!name.is_empty()).then_some(name)
}

/// A path as a `file:` address, every byte but the plain ones written as `%XX` -- the path's
/// own bytes, a name's that are not UTF-8 too.
pub(crate) fn file_uri(path: &str) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::from("file://");
    for &b in crate::proto::os_of(path).as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The paths of a `text/uri-list`'s `file:` addresses.
fn uri_paths(list: &str) -> Vec<String> {
    list.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.strip_prefix("file://"))
        // A host before the path (file://host/path) is this machine's, or no use here.
        .map(|rest| if rest.starts_with('/') { rest } else { rest.find('/').map_or("", |i| &rest[i..]) })
        .filter(|p| !p.is_empty())
        // Unescaped from the bytes (a `%` before a letter of two bytes, "50%é", is not cut
        // through), and held as `proto::text_of` holds them, bytes not UTF-8 and all.
        .map(|p| crate::proto::text_of(std::os::unix::ffi::OsStrExt::from_bytes(&crate::trash::unescape(p))))
        .collect()
}

/// The forms dragged places can be had in: as places, for another SpatiShelf; as `file:`
/// addresses, for any application (a remote's by its WebDAV address); as text.
fn drag_forms(items: &[Place], dav: impl Fn(&str, &str) -> Option<String>) -> Vec<(String, Vec<u8>)> {
    let places = serde_json::to_vec(items).unwrap_or_default();
    let uris: Vec<String> = items
        .iter()
        .filter_map(|p| match p {
            Place::Local(path) => Some(file_uri(path)),
            Place::Remote(r, path) => dav(r, path),
            Place::Trash => None,
        })
        .collect();
    let text = items.iter().map(|p| p.text()).collect::<Vec<_>>().join("\n");
    vec![(PLACES_FORM.into(), places), (URI_FORM.into(), (uris.join("\r\n") + "\r\n").into_bytes()), (TEXT_FORM.into(), text.into_bytes())]
}

/// The picture the room shows at the pointer while things are dragged: their kind's mark on
/// its colour, in memory (blue, green, red, alpha, alpha multiplied in).
fn drag_picture(kind: Kind) -> (u32, u32, Vec<u8>) {
    const SIDE: u32 = 112;
    const GLYPH: u32 = 56;
    let (top, foot) = look::tint(kind);
    let glyph = spatiand_app::ui::icon_coverage(look::icon(kind), GLYPH).unwrap_or_default();
    let mut out = vec![0u8; (SIDE * SIDE * 4) as usize];
    let radius = 20.0f32;
    let start = (SIDE - GLYPH) / 2;
    for y in 0..SIDE {
        for x in 0..SIDE {
            // A rounded square: covered inside its corners' arcs, softened at their edge.
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let cx = fx.clamp(radius, SIDE as f32 - radius);
            let cy = fy.clamp(radius, SIDE as f32 - radius);
            let d = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
            let inside = (radius + 0.5 - d).clamp(0.0, 1.0);
            if inside <= 0.0 {
                continue;
            }
            // Its colour from top to foot as a tile's is, over the window's dark ground.
            let t = y as f32 / SIDE as f32;
            let ground = [0.05f32, 0.06, 0.09];
            let over = |c: [f32; 4], i: usize| ground[i] * (1.0 - c[3]) + c[i] * c[3];
            let mut rgb = [0, 1, 2].map(|i| (over(top, i) * (1.0 - t) + over(foot, i) * t) * 1.6);
            if (start..start + GLYPH).contains(&x) && (start..start + GLYPH).contains(&y) {
                let g = glyph.get(((y - start) * GLYPH + (x - start)) as usize).copied().unwrap_or(0) as f32 / 255.0;
                for c in &mut rgb {
                    *c = *c * (1.0 - g) + g;
                }
            }
            let a = 0.94 * inside;
            let at = ((y * SIDE + x) * 4) as usize;
            out[at] = (rgb[2] * a * 255.0) as u8;
            out[at + 1] = (rgb[1] * a * 255.0) as u8;
            out[at + 2] = (rgb[0] * a * 255.0) as u8;
            out[at + 3] = (a * 255.0) as u8;
        }
    }
    (SIDE, SIDE, out)
}

/// Where dragged things would go if let go of here.
#[derive(Clone, PartialEq)]
pub struct Target {
    pub place: Place,
    pub rect: Rect,
    pub tab: Option<usize>,
    /// A closed folder's line of the list: it would spring open, held over.
    pub closed: bool,
}

/// A band being drawn round things to choose them.
pub struct Band {
    /// Where it started, in the folder's own coordinates (scrolled with it).
    pub from: (f32, f32),
    /// What was chosen before it, kept when Control or Shift was held.
    pub before: std::collections::BTreeSet<usize>,
}

/// A name being typed over, in the folder's pane.
pub struct Renaming {
    /// The tab it is in, by its number.
    pub tab: u64,
    pub name: String,
    /// What it is the name of: in the list, it may be in an opened folder.
    pub place: Place,
    pub field: Field,
}

/// The part of a name before its ending: what is chosen to be typed over.
fn stem_chars(name: &str, folder: bool) -> usize {
    if folder {
        return name.chars().count();
    }
    match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem.chars().count(),
        _ => name.chars().count(),
    }
}

impl Shelf {
    /// Where the thing at `at` (among those shown) is drawn: its whole cell, its face, its name.
    pub(crate) fn cell(&self, at: usize) -> (Rect, Rect, Rect) {
        let tab = &self.win.tabs[self.win.active];
        let c = self.win.content;
        match self.view {
            View::Grid => {
                let columns = self.columns();
                let cell_h = TILE + 64.0;
                let (row, col) = (at / columns, at % columns);
                let cell = Rect::new(c.x + 4.0 + col as f32 * (TILE + theme::TILE_GAP), c.y + row as f32 * cell_h - tab.scroll + 8.0, TILE, cell_h - 8.0);
                let face = Rect { h: TILE, ..cell };
                let name = Rect::new(cell.x + 2.0, face.bottom() + 8.0, cell.w - 4.0, 28.0);
                (cell, face, name)
            }
            View::List => {
                let rect = Rect::new(c.x, c.y + 44.0 + at as f32 * ROW - tab.scroll, c.w, ROW - 4.0);
                let depth = tab.shown.get(at).map_or(0, |&i| tab.depth(i));
                let (_, face, name) = list_layout(rect, depth, tab.place == Place::Trash);
                (rect, face, name)
            }
        }
    }

    /// The triangle of a folder's line of the list, which opens and closes it.
    fn disclosure(&self, at: usize) -> Option<Rect> {
        let tab = &self.win.tabs[self.win.active];
        let index = *tab.shown.get(at)?;
        if self.view != View::List || tab.is_note(index) || tab.items[index].kind != Kind::Folder {
            return None;
        }
        let (cell, _, _) = self.cell(at);
        Some(list_layout(cell, tab.depth(index), tab.place == Place::Trash).0)
    }

    /// Where a name being renamed is typed: over the name, a little wider.
    pub(crate) fn rename_rect(&self, at: usize) -> Rect {
        let (cell, _, name) = self.cell(at);
        match self.view {
            View::Grid => Rect::new(cell.x - 16.0, name.y - 4.0, cell.w + 32.0, 38.0),
            View::List => Rect { y: cell.y + 6.0, h: cell.h - 12.0, x: name.x - 8.0, w: name.w + 8.0 },
        }
    }

    // --- pressing, dragging, letting go -------------------------------------------------

    pub(crate) fn content_press(&mut self, x: f32, y: f32) {
        let m = self.win.modifiers;
        // Control-click on a Mac is the right button, as everywhere on a Mac. Command is not
        // Control, though the Mac's room hands it over as the right Control: Command-click
        // chooses one more, or one fewer.
        if cfg!(target_os = "macos") && menu_click(m) {
            self.context_menu(x, y);
            return;
        }
        // The list's heads sort it.
        if self.view == View::List && y < self.win.content.y + 44.0 {
            let cols = list_columns(Rect::new(self.win.content.x, self.win.content.y, self.win.content.w, 44.0), self.win.tabs[self.win.active].place == Place::Trash);
            let by = [SortBy::Name, SortBy::Kind, SortBy::Size, SortBy::Modified];
            if let Some(i) = cols.iter().position(|c| c.contains(x, y)) {
                self.act(Action::Sort(by[i]));
            }
            return;
        }
        let hit = self.hit(x, y);
        // A folder's triangle opens or closes it, and chooses nothing.
        if let Some(at) = hit.filter(|&at| self.disclosure(at).is_some_and(|r| r.contains(x, y))) {
            let tab = &self.win.tabs[self.win.active];
            let index = tab.shown[at];
            let open = tab.place_of(index).is_some_and(|p| tab.tree.is_open(&p));
            self.disclose(index, !open);
            self.win.last_click = None;
            return;
        }
        let on_name = hit.is_some_and(|at| self.cell(at).2.inset(-4.0).contains(x, y));
        let double = hit.is_some() && self.win.last_click.is_some_and(|(t, i)| t.elapsed() < spatiand_app::ui::DOUBLE_CLICK && Some(i) == hit);
        let tab = &mut self.win.tabs[self.win.active];
        let mut press = Press { at: (x, y), on: hit, when: Instant::now(), choose_on_release: false, rename_on_release: false, moved: false };
        match hit {
            Some(at) => {
                let index = tab.shown[at];
                if m.control || m.logo {
                    if !tab.selected.remove(&index) {
                        tab.selected.insert(index);
                    }
                } else if m.shift {
                    let (a, b) = (tab.anchor.min(at), tab.anchor.max(at));
                    tab.selected = tab.shown[a..=b].iter().copied().collect();
                } else if tab.selected.contains(&index) {
                    press.choose_on_release = tab.selected.len() > 1;
                    press.rename_on_release = tab.selected.len() == 1 && on_name && !double;
                    tab.anchor = at;
                } else {
                    tab.selected.clear();
                    tab.selected.insert(index);
                    tab.anchor = at;
                }
                tab.cursor = at;
                self.win.last_click = Some((Instant::now(), at));
                if double {
                    self.win.last_click = None;
                    self.win.rename_due = None;
                    self.open(None);
                    return;
                }
            }
            None => {
                if !(m.control || m.logo || m.shift) {
                    tab.selected.clear();
                }
            }
        }
        self.win.press = Some(press);
    }

    pub(crate) fn pointer_moved(&mut self, x: f32, y: f32) {
        if let Some(press) = &mut self.win.press {
            let (dx, dy) = (x - press.at.0, y - press.at.1);
            if !press.moved && dx * dx + dy * dy > DRAG_AFTER * DRAG_AFTER {
                press.moved = true;
                match press.on {
                    Some(_) => self.start_drag(),
                    None => {
                        let scroll = self.win.tabs[self.win.active].scroll;
                        let before = if self.win.modifiers.control || self.win.modifiers.logo || self.win.modifiers.shift { self.win.tabs[self.win.active].selected.clone() } else { Default::default() };
                        self.win.band = Some(Band { from: (press.at.0, press.at.1 + scroll), before });
                    }
                }
            }
        }
        if self.win.drag.is_some() {
            let items = self.win.drag.as_ref().map(|d| d.items.clone()).unwrap_or_default();
            let target = self.drop_target(x, y, &items);
            let now = Instant::now();
            let held = self.app().modifiers();
            let drag = self.win.drag.as_mut().unwrap();
            drag.held = held;
            match target.as_ref().and_then(|t| t.tab) {
                Some(t) if drag.over_tab.is_none_or(|(o, _)| o != t) => drag.over_tab = Some((t, now)),
                Some(_) => {}
                None => drag.over_tab = None,
            }
            drag.spring.over(target.as_ref().filter(|t| t.closed && tree::allowed(&drag.items, &t.place)).map(|t| &t.place), now);
            drag.target = target;
        }
        if self.win.band.is_some() {
            self.band_choose(x, y);
        }
    }

    fn start_drag(&mut self) {
        let tab = &self.win.tabs[self.win.active];
        let items = tab.chosen();
        // The first of them as shown: what the picture under the pointer is of.
        let Some(first) = tab.shown.iter().copied().find(|i| tab.selected.contains(i)).or_else(|| tab.item_at_cursor().map(|(i, _)| i)) else { return };
        let Some(item) = tab.items.get(first) else { return };
        let kind = item.kind;
        let from = items.first().and_then(|i| i.parent()).unwrap_or_else(|| tab.place.clone());
        let storage = self.storage.clone();
        let forms = drag_forms(&items, |r, p| storage.as_ref().map(|s| s.url(r, p)));
        self.win.drag = Some(Drag { items, from, spring: tree::Spring::default(), kind, picture: tab.pictures.get(&first).copied(), target: None, over_tab: None, held: self.win.modifiers, in_room: false });
        self.win.rename_due = None;
        // Handed to the room, so that it can go to another window -- or to anything that takes
        // files -- as well as within this one.
        let window = self.win.window;
        let picture = drag_picture(kind);
        let in_room = self.app().start_drag(window, forms, Some(picture), true);
        if let Some(drag) = self.win.drag.as_mut() {
            drag.in_room = in_room;
        }
    }

    /// The room says where something dragged is, over this window: this window's own drag,
    /// or something from elsewhere.
    pub(crate) fn room_drag(&mut self, event: spatiand_app::Event) {
        use spatiand_app::Event;
        self.win.dirty = true;
        match event {
            Event::DragEntered { x, y, own: true, .. } | Event::DragMoved { x, y, .. } if self.win.drag.is_some() => {
                self.win.pointer = (x, y);
                self.pointer_moved(x, y);
                let answer = self.win.drag.as_ref().map(|d| (d.from.clone(), d.target.clone(), d.held, d.items.clone()));
                if let Some((from, target, held, items)) = answer {
                    match target.filter(|t| tree::allowed(&items, &t.place)) {
                        Some(t) => {
                            let copy = Self::copying(held, &from, &t.place);
                            self.app().accept_drag(Some(PLACES_FORM), !copy);
                        }
                        None => self.app().accept_drag(None, false),
                    }
                }
            }
            Event::DragEntered { x, y, forms, .. } => {
                let mut incoming = Incoming { items: Vec::new(), target: None, form: URI_FORM.to_string(), named: None };
                if forms.iter().any(|f| f == PLACES_FORM) {
                    incoming.items = self.app().drop_data(PLACES_FORM).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
                    incoming.form = PLACES_FORM.to_string();
                } else if forms.iter().any(|f| f == URI_FORM) {
                    incoming.items = self.app().drop_data(URI_FORM).map(|b| uri_paths(&String::from_utf8_lossy(&b)).into_iter().map(Place::Local).collect()).unwrap_or_default();
                }
                // Nothing that is a file somewhere (a page's picture has its address on the
                // web in the list): the file itself, if it comes along.
                if incoming.items.is_empty() {
                    if let Some((form, name)) = forms.iter().find_map(|f| contents_name(f).map(|n| (f.clone(), n))) {
                        incoming.form = form;
                        incoming.named = Some(name);
                    }
                }
                self.win.incoming = Some(incoming);
                self.incoming_moved(x, y);
            }
            Event::DragMoved { x, y, .. } => self.incoming_moved(x, y),
            Event::DragLeft { .. } => {
                if let Some(drag) = self.win.drag.as_mut() {
                    drag.target = None;
                }
                self.win.incoming = None;
            }
            Event::Dropped { x, y, own: true, .. } if self.win.drag.is_some() => {
                self.win.pointer = (x, y);
                self.pointer_moved(x, y);
                self.release();
                self.app().finish_drop();
            }
            Event::Dropped { x, y, .. } => {
                self.incoming_moved(x, y);
                match self.win.incoming.take() {
                    Some(Incoming { named: Some(name), target: Some(target), form, .. }) => self.save_dropped(&form, &name, target.place),
                    Some(Incoming { items, target: Some(target), .. }) => {
                        let from = items.first().and_then(|i| i.parent());
                        let copy = from.as_ref().is_none_or(|f| Self::copying(self.app().modifiers(), f, &target.place));
                        self.send(items, target.place, copy);
                    }
                    _ => {}
                }
                self.app().finish_drop();
            }
            // Its end, in whichever window: `Shelf::drag_ended`.
            _ => {}
        }
    }

    /// Something from elsewhere moved over this window: what it would go into, said to the room.
    fn incoming_moved(&mut self, x: f32, y: f32) {
        self.win.pointer = (x, y);
        let Some((items, form, named)) = self.win.incoming.as_ref().map(|i| (i.items.clone(), i.form.clone(), i.named.is_some())) else { return };
        // A file that is nowhere yet goes into any folder but the trash, and is a copy.
        let target = self.drop_target(x, y, &items).filter(|t| if named { t.place != Place::Trash } else { tree::allowed(&items, &t.place) });
        let answer = target.as_ref().map(|t| {
            let from = items.first().and_then(|i| i.parent());
            from.as_ref().is_none_or(|f| Self::copying(self.app_modifiers(), f, &t.place))
        });
        if let Some(incoming) = self.win.incoming.as_mut() {
            incoming.target = target;
        }
        match answer {
            Some(copy) => self.app().accept_drag(Some(&form), !copy),
            None => self.app().accept_drag(None, false),
        }
    }

    /// A file let go of over `to` that is nowhere yet -- a picture out of a page: its bytes
    /// read from where it comes from, and put there by its name (numbered beside one of that
    /// name). It is written first to a folder of this program's own and moved from there, so
    /// that it goes as everything else does, to a remote as to a disk.
    fn save_dropped(&mut self, form: &str, name: &str, to: Place) {
        let Some(bytes) = self.app().drop_data(form).filter(|b| !b.is_empty()) else {
            self.say(format!("{name} did not come: nothing was saved."));
            return;
        };
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let folder = std::env::temp_dir().join(format!("spatishelf-dropped-{}-{n}", std::process::id()));
        let file = folder.join(name);
        if let Err(e) = std::fs::create_dir_all(&folder).and_then(|_| std::fs::write(&file, &bytes)) {
            self.say(format!("{name} could not be saved: {e}"));
            let _ = std::fs::remove_dir_all(&folder);
            return;
        }
        self.dropped.push(folder);
        let into = to.name();
        self.send(vec![Place::Local(file.to_string_lossy().into_owned())], to, false);
        self.say(format!("Saving {name} to {into}\u{2026}"));
    }

    fn app_modifiers(&mut self) -> Modifiers {
        self.app().modifiers()
    }

    pub(crate) fn release(&mut self) {
        let press = self.win.press.take();
        if let Some(drag) = self.win.drag.take() {
            self.drop(drag);
            return;
        }
        if self.win.band.take().is_some() {
            return;
        }
        let Some(press) = press.filter(|p| !p.moved) else { return };
        let Some(at) = press.on else { return };
        let tab = &mut self.win.tabs[self.win.active];
        if press.choose_on_release {
            if let Some(&index) = tab.shown.get(at) {
                tab.selected.clear();
                tab.selected.insert(index);
            }
        }
        if press.rename_on_release {
            if let Some(&index) = tab.shown.get(at) {
                self.win.rename_due = Some((Instant::now() + RENAME_AFTER, index));
            }
        }
    }

    /// What is under the pointer that dragged things could go into.
    fn drop_target(&self, x: f32, y: f32, items: &[Place]) -> Option<Target> {
        let tab = &self.win.tabs[self.win.active];
        if self.win.content.contains(x, y) {
            if self.view == View::List {
                // Onto a folder's line, into it; onto what an opened folder holds, into that
                // folder; anywhere else, into the folder on show (see `tree::aim`).
                let row = if y < self.win.content.y + 44.0 { None } else { self.line_at(y) };
                let aim = tree::aim(&tab.entries, &tab.items, &tab.shown, row, &tab.place);
                let (rect, closed) = match aim.line {
                    Some(line) if aim.within => {
                        let end = tree::block_end(&tab.entries, &tab.shown, line);
                        let (top, foot) = (self.cell(line).0, self.cell(end).0);
                        (Rect { h: foot.bottom() - top.y, ..top }, false)
                    }
                    Some(line) => (self.cell(line).0, !tab.tree.is_open(&aim.place)),
                    None => (self.win.content, false),
                };
                return Some(Target { place: aim.place, rect, tab: None, closed });
            }
            if let Some(at) = self.hit(x, y) {
                let index = tab.shown[at];
                let item = &tab.items[index];
                if let Some(place) = tab.place_of(index).filter(|p| item.kind == Kind::Folder && !items.contains(p)) {
                    return Some(Target { place, rect: self.cell(at).1, tab: None, closed: false });
                }
            }
            return Some(Target { place: tab.place.clone(), rect: self.win.content, tab: None, closed: false });
        }
        if let Some(&(i, face, _)) = self.win.bar.placed().iter().find(|(i, face, _)| face.contains(x, y) && *i < self.win.tabs.len()) {
            return Some(Target { place: self.win.tabs[i].place.clone(), rect: face, tab: Some(i), closed: false });
        }
        if let Some((rect, place)) = self.win.trail.iter().find(|(r, _)| r.contains(x, y)) {
            return Some(Target { place: place.clone(), rect: *rect, tab: None, closed: false });
        }
        let row = crate::side_row_at(&self.win.side, x, y)?;
        match self.side_rows.get(row) {
            Some(SideRow::Go(place)) => Some(Target { place: place.clone(), rect: self.win.side.row_rect(row).unwrap_or_default(), tab: None, closed: false }),
            _ => None,
        }
    }

    /// A drag called off (Escape, the other button): let go of, nothing happens.
    pub(crate) fn cancel_drag(&mut self) {
        self.win.press = None;
        if let Some(drag) = self.win.drag.take() {
            // The room's drag goes on to its end; this window takes nothing from it.
            if drag.in_room {
                self.app().accept_drag(None, false);
            }
        }
        self.win.dirty = true;
    }

    /// Whether things going from `from` to `to` are copied rather than moved: when they go to
    /// another disk or remote, as Finder has it, or with Alt (Option) held -- or Control, as
    /// the file managers of Linux have it; Shift (Command on a Mac) moves them whatever. Either
    /// way it is then the same job as the menu's Copy to or Move to, between any two places.
    pub(crate) fn copying(m: Modifiers, from: &Place, to: &Place) -> bool {
        // Onto the trash is into the trash, whatever is held.
        if *to == Place::Trash {
            return false;
        }
        // A Mac's Command moves; it reaches here as the right Control, which is not a copy.
        let mac_command = cfg!(target_os = "macos") && (m.logo || m.command);
        if m.alt || (m.control && !mac_command) {
            return true;
        }
        if m.shift || mac_command {
            return false;
        }
        match (from, to) {
            (Place::Local(a), Place::Local(b)) => {
                use std::os::unix::fs::MetadataExt;
                let device = |p: &str| std::fs::metadata(crate::proto::path_of(p)).map(|m| m.dev()).ok();
                device(a).is_none() || device(a) != device(b)
            }
            (Place::Remote(a, _), Place::Remote(b, _)) => a != b,
            _ => true,
        }
    }

    fn drop(&mut self, drag: Drag) {
        let Some(target) = drag.target else { return };
        if !tree::allowed(&drag.items, &target.place) {
            return;
        }
        let copy = Self::copying(self.app().modifiers(), &drag.from, &target.place);
        // Of several from different folders, those already where they are let go of stay.
        let items: Vec<Place> = drag.items.into_iter().filter(|i| i.parent().as_ref() != Some(&target.place)).collect();
        self.send(items, target.place, copy);
    }

    /// Things copied or moved into a folder, as a job of the tab's.
    pub(crate) fn send(&mut self, items: Vec<Place>, to: Place, copy: bool) {
        if items.is_empty() {
            return;
        }
        let what = if items.len() == 1 { items[0].name() } else { format!("{} items", items.len()) };
        // Sent to the trash: put in it. A remote has no trash here, and its things are deleted
        // from their menu, after asking -- never by a drop.
        if to == Place::Trash {
            let trashes = crate::trash::trashes();
            let local: Vec<Place> = items.into_iter().filter(|p| matches!(p, Place::Local(path) if !trashes.hold(&crate::proto::path_of(path)))).collect();
            if local.is_empty() {
                self.say("Only this machine's things go into its Trash: delete a remote's from its menu.");
                return;
            }
            let what = if local.len() == 1 { local[0].name() } else { format!("{} items", local.len()) };
            self.say(format!("{what} to the Trash"));
            let id = self.next_op;
            self.next_op += 1;
            self.tab().tell(&ToTab::Do { id, op: Op::Trash(local) });
            return;
        }
        self.say(format!("{} {what} to {}\u{2026}", if copy { "Copying" } else { "Moving" }, to.name()));
        let id = self.next_op;
        self.next_op += 1;
        let op = if copy { Op::Copy { from: items, to } } else { Op::Move { from: items, to } };
        self.tab().tell(&ToTab::Do { id, op });
    }

    fn band_choose(&mut self, x: f32, y: f32) {
        let Some(band) = &self.win.band else { return };
        let scroll = self.win.tabs[self.win.active].scroll;
        let (x0, y0) = (band.from.0, band.from.1 - scroll);
        let rect = Rect::new(x0.min(x), y0.min(y), (x - x0).abs(), (y - y0).abs());
        let before = band.before.clone();
        let count = self.win.tabs[self.win.active].shown.len();
        let tab = &self.win.tabs[self.win.active];
        let inside: Vec<usize> = (0..count).filter(|&at| !tab.is_note(tab.shown[at]) && (overlaps(self.cell(at).1, rect) || overlaps(self.cell(at).2, rect))).collect();
        let tab = &mut self.win.tabs[self.win.active];
        tab.selected = before;
        for at in inside {
            tab.selected.insert(tab.shown[at]);
        }
        if let Some(&last) = tab.selected.iter().next_back() {
            if let Some(at) = tab.shown.iter().position(|&i| i == last) {
                tab.cursor = at;
            }
        }
    }

    /// What waits on time: a press held for the menu, a rename after a click, a tab coming
    /// forward under a drag, and the pane scrolling under a drag at its edge.
    pub(crate) fn tick(&mut self) {
        if let Some(press) = &self.win.press {
            if !press.moved && press.on.is_some() && press.when.elapsed() >= HOLD_FOR_MENU {
                let at = press.at;
                self.win.press = None;
                self.context_menu(at.0, at.1);
                self.win.dirty = true;
            }
        }
        if let Some((due, index)) = self.win.rename_due {
            if Instant::now() >= due {
                self.win.rename_due = None;
                let tab = &self.win.tabs[self.win.active];
                if tab.selected.len() == 1 && tab.selected.contains(&index) {
                    self.start_rename(index);
                }
            }
        }
        if let Some(drag) = &self.win.drag {
            if let Some((t, since)) = drag.over_tab {
                if t != self.win.active && since.elapsed() >= SPRING_AFTER && t < self.win.tabs.len() {
                    self.win.active = t;
                    self.win.dirty = true;
                }
            }
        }
        // A closed folder of the list held over springs open where it is.
        if let Some(place) = self.win.drag.as_mut().and_then(|d| d.spring.due(Instant::now())) {
            let tab = &self.win.tabs[self.win.active];
            if let Some(index) = tab.shown.iter().copied().find(|&i| tab.place_of(i).as_ref() == Some(&place)) {
                self.disclose(index, true);
                let (x, y) = self.win.pointer;
                self.pointer_moved(x, y);
                self.win.dirty = true;
            }
        }
        // A remote folder on show cannot be watched: it is listed again every little while
        // (and at once after anything SpatiShelf itself does to it), but not under a drag or a
        // name being typed.
        let busy = self.win.drag.is_some() || self.win.renaming.is_some() || self.win.band.is_some();
        let tab = &mut self.win.tabs[self.win.active];
        if matches!(tab.place, Place::Remote(..)) && matches!(tab.state, crate::State::Ready) && tab.doing.is_empty() && !busy && tab.polled.elapsed() >= crate::watch::REMOTE_EVERY {
            tab.polled = Instant::now();
            tab.tell(&ToTab::Refresh);
        }
        if self.win.drag.is_some() || self.win.band.is_some() {
            let (x, y) = self.win.pointer;
            let c = self.win.content;
            let by = tree::edge_scroll(y, c.y, c.bottom());
            if by != 0.0 && x > c.x && x < c.right() {
                let tab = self.tab();
                tab.scroll = (tab.scroll + by).max(0.0);
                self.pointer_moved(x, y);
                self.win.dirty = true;
            }
        }
    }

}

impl Win {
    /// Whether anything in the window waits on time, for SpatiShelf to wake for it.
    pub(crate) fn waiting(&self) -> bool {
        self.press.is_some() || self.rename_due.is_some() || self.drag.is_some() || self.band.is_some()
    }
}

impl Shelf {

    // --- renaming where the name is -----------------------------------------------------

    pub(crate) fn start_rename(&mut self, index: usize) {
        let tab = &self.win.tabs[self.win.active];
        // What is in the trash keeps the name the trash knows it by.
        if tab.in_trash() {
            return;
        }
        let Some(item) = tab.items.get(index) else { return };
        let Some(place) = tab.place_of(index) else { return };
        let (name, folder) = (item.name.clone(), item.kind == Kind::Folder);
        let at = tab.shown.iter().position(|&i| i == index);
        let em = if self.view == View::Grid { theme::ROW_EM * 0.62 } else { theme::ROW_EM * 0.7 };
        let mut field = Field::sized(em);
        field.focused = true;
        // As it is shown: a name that is not UTF-8 is typed over as its lossy form, and a name
        // kept as it was is not renamed at all (`finish_rename`).
        let written = crate::proto::shown(&name).into_owned();
        field.set(written.clone());
        field.select(0, stem_chars(&written, folder));
        if let Some(at) = at {
            self.win.tabs[self.win.active].cursor = at;
        }
        let tab = self.win.tabs[self.win.active].id;
        self.win.renaming = Some(Renaming { tab, name, place, field });
        self.win.dirty = true;
    }

    /// The name typed is the thing's new name.
    pub(crate) fn finish_rename(&mut self) {
        let Some(r) = self.win.renaming.take() else { return };
        let name = crate::proto::typed_name(&r.field.text).to_string();
        if name.is_empty() || name == crate::proto::shown(&r.name) {
            return;
        }
        if name.contains('/') {
            self.fail("A name may not have a / in it.");
            return;
        }
        let Some(tab) = self.win.tabs.iter_mut().find(|t| t.id == r.tab) else { return };
        let item = r.place;
        if item.parent().as_ref() == Some(&tab.place) {
            tab.land_on = Some(name.clone());
        }
        let id = self.next_op;
        self.next_op += 1;
        tab.tell(&ToTab::Do { id, op: Op::Rename { item, name } });
    }

    /// The folder of the tab numbered `tab` was listed again: a name being renamed that is not
    /// in it any more is not.
    pub(crate) fn relisted(&mut self, tab: u64) {
        if let Some(r) = self.win.renaming.as_ref().filter(|r| r.tab == tab) {
            let Some(t) = self.win.tabs.iter().find(|t| t.id == tab) else { return };
            if !t.shown.iter().any(|&i| t.place_of(i).as_ref() == Some(&r.place)) {
                self.win.renaming = None;
            }
        }
    }

    /// Where on show the name being renamed is, if it is on show in the tab in front.
    pub(crate) fn renaming_at(&self) -> Option<usize> {
        let r = self.win.renaming.as_ref().filter(|r| r.tab == self.win.tabs[self.win.active].id)?;
        let tab = &self.win.tabs[self.win.active];
        tab.shown.iter().position(|&i| tab.place_of(i).as_ref() == Some(&r.place))
    }

    // --- menus --------------------------------------------------------------------------

    /// The right button at a point of the window: the menu for what is there.
    pub(crate) fn context_menu(&mut self, x: f32, y: f32) {
        self.finish_rename();
        self.win.press = None;
        if self.win.content.contains(x, y) {
            match self.hit(x, y) {
                Some(at) => {
                    let tab = self.tab();
                    tab.cursor = at;
                    if !tab.selected.contains(&tab.shown[at]) {
                        tab.selected.clear();
                        tab.selected.insert(tab.shown[at]);
                        tab.anchor = at;
                    }
                    self.item_menu((x, y));
                }
                None => {
                    self.tab().selected.clear();
                    self.folder_menu((x, y));
                }
            }
        } else if self.win.side.contains(x, y) {
            if let Some(row) = crate::side_row_at(&self.win.side, x, y) {
                self.side_menu(row, (x, y));
            }
        }
    }

    /// The menu key, or Shift-F10: the menu for the thing at the cursor, beside it.
    pub(crate) fn menu_at_cursor(&mut self) {
        let tab = &self.win.tabs[self.win.active];
        if tab.shown.is_empty() {
            let c = self.win.content;
            self.folder_menu((c.x + 40.0, c.y + 40.0));
            return;
        }
        let (_, face, _) = self.cell(tab.cursor);
        let tab = self.tab();
        let index = tab.shown[tab.cursor];
        if tab.is_note(index) {
            return;
        }
        if !tab.selected.contains(&index) {
            tab.selected.clear();
            tab.selected.insert(index);
        }
        self.item_menu((face.right() - 10.0, face.y + 20.0));
    }

    pub(crate) fn open_menu(&mut self, at: (f32, f32), entries: Vec<(Row, Action)>) {
        self.win.menu_at = at;
        // A menu opened from another's entry acts on what that one was opened for.
        let chosen = self.chosen();
        self.win.overlay = Overlay::Menu { menu: Menu::new(at), entries, chosen };
    }

    fn item_menu(&mut self, at: (f32, f32)) {
        let tab = &self.win.tabs[self.win.active];
        let Some((index, item)) = tab.item_at_cursor() else { return };
        let item: Item = item.clone();
        let Some(place) = tab.place_of(index) else { return };
        let local = matches!(tab.place, Place::Local(_) | Place::Trash);
        let in_trash = tab.in_trash();
        let several = tab.selected.len() > 1;
        let mut entries: Vec<(Row, Action)> = vec![(Row::with("Open", "Enter").icon(look::icon(item.kind)), Action::Open)];
        // In the trash: back where it came from, or gone for good.
        if in_trash {
            if item.trashed.is_some() {
                entries.push((Row::new(if several { format!("Put back {} items", tab.selected.len()) } else { "Put back".into() }).icon(Icon::Back), Action::Restore));
            }
            entries.push((Row::new("Open with\u{2026}").icon(Icon::Forward), Action::OpenWithMenu));
            entries.push((Row::with("Copy", room::chord("C")).icon(Icon::Copy), Action::Copy));
            entries.push((Row::new("Move to\u{2026}").icon(Icon::Forward), Action::MoveToMenu));
            entries.push((Row::new("Copy to\u{2026}").icon(Icon::Copy), Action::CopyToMenu));
            entries.push((Row::with("Delete for good\u{2026}", "Delete").icon(Icon::Trash), Action::Delete));
            entries.push((Row::new("Copy the path").icon(Icon::Link), Action::CopyPath));
            self.open_menu(at, entries);
            return;
        }
        if item.kind == Kind::Folder {
            entries.push((Row::new("Open in a new tab").icon(Icon::Plus), Action::OpenInTab(place.clone())));
            if local && own_program("spatiquill").is_some() {
                entries.push((Row::new("Open in SpatiQuill").icon(Icon::Terminal), Action::OpenWith(Choice::Own("spatiquill".into()))));
            }
        }
        // Finder's Open With: this machine's applications for it, Spatiand's own among them.
        entries.push((Row::new("Open with\u{2026}").icon(Icon::Forward), Action::OpenWithMenu));
        let count = if several { format!(" {} items", tab.selected.len()) } else { String::new() };
        entries.push((Row::with(format!("Copy{count}"), room::chord("C")).icon(Icon::Copy), Action::Copy));
        entries.push((Row::with(format!("Cut{count}"), room::chord("X")).icon(Icon::Cut), Action::Cut));
        if item.kind == Kind::Folder && self.clipboard.is_some() {
            entries.push((Row::new("Paste into this folder").icon(Icon::Paste), Action::PasteInto(place.clone())));
        }
        entries.push((Row::new("Move to\u{2026}").icon(Icon::Forward), Action::MoveToMenu));
        entries.push((Row::new("Copy to\u{2026}").icon(Icon::Copy), Action::CopyToMenu));
        if local {
            entries.push((Row::with("Duplicate", room::chord("D")).icon(Icon::Copy), Action::Duplicate));
        }
        if !several {
            entries.push((Row::with("Rename", "F2").icon(Icon::Pencil), Action::Rename));
        }
        let remote = !local;
        let away = if remote { "Delete\u{2026}" } else { "Move to the Trash" };
        entries.push((Row::with(away, if cfg!(target_os = "macos") { "\u{2318}\u{232b}" } else { "Delete" }).icon(Icon::Trash), Action::Trash));
        if !remote {
            entries.push((Row::with("Delete for good\u{2026}", if cfg!(target_os = "macos") { "\u{21e7}\u{2318}\u{232b}" } else { "Shift+Delete" }).icon(Icon::Close), Action::Delete));
        }
        entries.push((Row::new("Copy the path").icon(Icon::Link), Action::CopyPath));
        self.open_menu(at, entries);
    }

    fn folder_menu(&mut self, at: (f32, f32)) {
        let local = matches!(self.win.tabs[self.win.active].place, Place::Local(_));
        let in_trash = self.win.tabs[self.win.active].in_trash();
        let mut entries: Vec<(Row, Action)> = if in_trash {
            vec![(Row::new("Empty the Trash\u{2026}").icon(Icon::Trash), Action::EmptyTrash)]
        } else {
            vec![(Row::with("New folder", if cfg!(target_os = "macos") { "\u{21e7}\u{2318}N" } else { "Ctrl+Shift+N" }).icon(Icon::Folder), Action::NewFolder)]
        };
        if self.clipboard.is_some() && !in_trash {
            entries.push((Row::with("Paste here", room::chord("V")).icon(Icon::Paste), Action::Paste));
        }
        let (view, icon) = if self.view == View::Grid { ("Show as a list", Icon::List) } else { ("Show as tiles", Icon::Grid) };
        entries.push((Row::new(view).icon(icon), Action::SetView(if self.view == View::Grid { View::List } else { View::Grid })));
        entries.push((Row::with("Sort by\u{2026}", self.sort.0.word()).icon(Icon::SortName), Action::SortMenu));
        entries.push((Row::with(if self.hidden { "Hide hidden files" } else { "Show hidden files" }, if cfg!(target_os = "macos") { "\u{21e7}\u{2318}." } else { "Ctrl+H" }).icon(Icon::Eye), Action::ToggleHidden));
        if local && own_program("spatiquill").is_some() {
            entries.push((Row::new("Open SpatiQuill here").icon(Icon::Terminal), Action::TerminalHere));
        }
        entries.push((Row::new("Open in a new tab").icon(Icon::Plus), Action::OpenInTab(self.win.tabs[self.win.active].place.clone())));
        entries.push((Row::with("Refresh", room::chord("R")).icon(Icon::Refresh), Action::Refresh));
        entries.push((Row::new("Copy the path").icon(Icon::Link), Action::CopyPath));
        entries.push((Row::new("About SpatiShelf").icon(Icon::Info), Action::About));
        self.open_menu(at, entries);
    }

    pub(crate) fn side_menu(&mut self, row: usize, at: (f32, f32)) {
        let Some(SideRow::Go(place)) = self.side_rows.get(row).cloned() else { return };
        let mut entries = vec![(Row::new("Open in a new tab").icon(Icon::Plus), Action::OpenInTab(place.clone()))];
        // Copied things are not pasted into the Trash: that would put the originals there.
        if self.clipboard.as_ref().is_some_and(|(_, moving)| *moving || place != Place::Trash) {
            entries.push((Row::new("Paste here").icon(Icon::Paste), Action::PasteInto(place.clone())));
        }
        if let Place::Remote(name, _) = &place {
            entries.push((Row::new(format!("Forget {name}\u{2026}")).icon(Icon::Close), Action::Forget(name.clone())));
        }
        if place == Place::Trash {
            entries.push((Row::new("Empty the Trash\u{2026}").icon(Icon::Trash), Action::EmptyTrash));
        }
        self.open_menu(at, entries);
    }

    /// Where chosen things can be sent: the places along the side, the folders open in other
    /// tabs -- of this window first, then of SpatiShelf's other windows -- and the folder above,
    /// but not where they are.
    pub(crate) fn destinations_menu(&mut self, at: (f32, f32), copy: bool) {
        let here = self.win.tabs[self.win.active].place.clone();
        let mut seen = vec![here.clone()];
        let mut entries = Vec::new();
        let mut add = |name: String, place: Place, icon: Icon, entries: &mut Vec<(Row, Action)>| {
            // A copy in the Trash is no copy: the originals would go there.
            if seen.contains(&place) || copy && place == Place::Trash {
                return;
            }
            seen.push(place.clone());
            let within = place.parent().map(|p| short(&p)).unwrap_or_default();
            entries.push((Row::with(name, within).icon(icon), Action::Send { to: place, copy }));
        };
        if let Some(up) = here.parent() {
            add(up.name(), up, Icon::Up, &mut entries);
        }
        for tab in self.wins().flat_map(|w| w.tabs.iter()) {
            add(tab.place.name(), tab.place.clone(), Icon::Grid, &mut entries);
        }
        for (name, place) in places() {
            add(name, place, Icon::Folder, &mut entries);
        }
        for remote in &self.remotes {
            add(remote.name.clone(), Place::Remote(remote.name.clone(), String::new()), Icon::Cloud, &mut entries);
        }
        self.open_menu(at, entries);
    }

    pub(crate) fn sort_menu(&mut self, at: (f32, f32)) {
        let entries = [SortBy::Name, SortBy::Kind, SortBy::Size, SortBy::Modified]
            .into_iter()
            .map(|by| {
                let mark = if self.sort.0 == by { if self.sort.1 { "\u{25bc}" } else { "\u{25b2}" } } else { "" };
                (Row::with(by.word(), mark).icon(by.icon()), Action::Sort(by))
            })
            .collect();
        self.open_menu(at, entries);
    }

    // --- drawing ------------------------------------------------------------------------

    /// The band, what a drag would go into, and what is dragged, under the pointer.
    pub(crate) fn paint_hand(&mut self, p: &mut Painter, gl: &spatiand_app::Gl) {
        if let Some(band) = &self.win.band {
            let scroll = self.win.tabs[self.win.active].scroll;
            let (x0, y0) = (band.from.0, band.from.1 - scroll);
            let (x, y) = self.win.pointer;
            let rect = Rect::new(x0.min(x), y0.min(y), (x - x0).abs(), (y - y0).abs());
            p.clip(gl, self.win.content);
            p.fill(gl, rect, 4.0, theme::selected());
            for edge in [Rect { h: 1.5, ..rect }, Rect { y: rect.bottom() - 1.5, h: 1.5, ..rect }, Rect { w: 1.5, ..rect }, Rect { x: rect.right() - 1.5, w: 1.5, ..rect }] {
                p.fill(gl, edge, 0.0, theme::mark());
            }
            p.unclip(gl);
        }
        if let Some(target) = self.win.incoming.as_ref().and_then(|i| i.target.as_ref()) {
            if target.rect != self.win.content {
                p.glow(gl, target.rect, 16.0, theme::glow(0.45), 18.0);
                p.fill(gl, target.rect.inset(-3.0), 16.0, theme::selected());
            } else {
                p.glow(gl, self.win.content.inset(4.0), 18.0, theme::glow(0.25), 18.0);
            }
        }
        let Some(drag) = self.win.drag.as_ref() else { return };
        let useful = drag.target.as_ref().filter(|t| tree::allowed(&drag.items, &t.place));
        let copy = useful.is_some_and(|t| Self::copying(drag.held, &drag.from, &t.place));
        if let Some(target) = useful {
            if target.rect != self.win.content {
                // Within the pane: a folder's line, or it and what it holds.
                let inside = target.tab.is_none() && overlaps(target.rect, self.win.content);
                p.clip(gl, if inside { self.win.content } else { p.bounds() });
                p.glow(gl, target.rect, 16.0, theme::glow(0.45), 18.0);
                p.fill(gl, target.rect.inset(-3.0), 16.0, theme::selected());
                p.unclip(gl);
            } else {
                // The folder on show, from inside an opened one: the pane is lit.
                p.glow(gl, self.win.content.inset(4.0), 18.0, theme::glow(0.25), 18.0);
            }
        }
        // Where it would do nothing (onto itself, into its own folder or into itself), said so
        // under the pointer, in the list where such a place is under it.
        let refused = drag.target.as_ref().filter(|t| !tree::allowed(&drag.items, &t.place) && t.rect != self.win.content);
        let (x, y) = self.win.pointer;
        let ghost = Rect::new(x + 16.0, y + 12.0, 96.0, 96.0);
        // Handed to the room, the room shows it, over this window as over any.
        if !drag.in_room {
            p.glow(gl, ghost, 18.0, [0.0, 0.0, 0.0, 0.5], 18.0);
            look::face(p, gl, ghost, drag.kind, drag.picture, 16.0);
        }
        let n = drag.items.len();
        if n > 1 || copy {
            let badge = Rect::new(ghost.right() - 26.0, ghost.y - 12.0, 40.0, 40.0);
            p.fill(gl, badge, 20.0, if copy { room::TEAL } else { theme::mark() });
            let words = if copy && n > 1 { format!("+{n}") } else if copy { "+".into() } else { n.to_string() };
            p.label(gl, &words, badge, theme::FOOTER_EM * 0.9, [1.0, 1.0, 1.0, 1.0], 0.5);
        }
        if let Some(target) = useful {
            let words = format!("{} to {}", if copy { "Copy" } else { "Move" }, target.place.name());
            let w = p.measure(gl, &words, theme::FOOTER_EM, 4096.0).0 + 32.0;
            let pill = Rect::new(ghost.x, ghost.bottom() + 10.0, w, 40.0);
            p.fill(gl, pill, 20.0, theme::ground());
            room::glass(p, gl, pill, 20.0, 1.0);
            p.label(gl, &words, pill.inset(16.0), theme::FOOTER_EM, theme::ink(), 0.0);
        } else if let Some(target) = refused {
            let words = if drag.items.contains(&target.place) {
                "Not onto itself".to_string()
            } else if drag.items.iter().any(|i| i.holds(&target.place)) {
                "Not into itself".to_string()
            } else {
                format!("Already in {}", target.place.name())
            };
            let w = p.measure(gl, &words, theme::FOOTER_EM, 4096.0).0 + 32.0;
            let pill = Rect::new(ghost.x, ghost.bottom() + 10.0, w, 40.0);
            p.fill(gl, pill, 20.0, theme::ground());
            room::glass(p, gl, pill, 20.0, 1.0);
            p.label(gl, &words, pill.inset(16.0), theme::FOOTER_EM, theme::ink_hint(), 0.0);
        }
    }
}

fn overlaps(a: Rect, b: Rect) -> bool {
    a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
}

/// Where a place is, in a few words, for a menu's second column.
fn short(place: &Place) -> String {
    let text = place.text();
    let home = std::env::var("HOME").unwrap_or_default();
    let text = if !home.is_empty() && text.starts_with(&home) { format!("~{}", &text[home.len()..]) } else { text };
    if text.chars().count() > 18 {
        let tail: String = text.chars().rev().take(16).collect::<Vec<_>>().into_iter().rev().collect();
        format!("\u{2026}{tail}")
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dragged_files_name_is_a_name_in_a_folder() {
        assert_eq!(contents_name("application/octet-stream;name=\"a b.jpg\"").as_deref(), Some("a b.jpg"));
        assert_eq!(contents_name("application/octet-stream; name=plain.png").as_deref(), Some("plain.png"));
        assert_eq!(contents_name("application/octet-stream;name=\"say \\\"hi\\\".png\"").as_deref(), Some("say \"hi\".png"));
        assert_eq!(contents_name("application/octet-stream;name=\"../../.ssh/keys\"").as_deref(), Some("keys"));
        assert_eq!(contents_name("application/octet-stream;name=\"..\""), None);
        assert_eq!(contents_name("application/octet-stream"), None);
        assert_eq!(contents_name("text/uri-list"), None);
    }

    #[test]
    fn the_name_is_chosen_but_its_ending() {
        assert_eq!(stem_chars("holiday.jpeg", false), 7);
        assert_eq!(stem_chars("archive.tar.gz", false), 11);
        assert_eq!(stem_chars(".bashrc", false), 7, "a hidden file is all name");
        assert_eq!(stem_chars("no ending", false), 9);
        assert_eq!(stem_chars("photos.2024", true), 11, "a folder's dot is part of its name");
        assert_eq!(stem_chars("café.txt", false), 4, "counted in characters");
    }

    #[test]
    fn overlapping() {
        let a = Rect::new(0.0, 0.0, 10.0, 10.0);
        assert!(overlaps(a, Rect::new(5.0, 5.0, 10.0, 10.0)));
        assert!(!overlaps(a, Rect::new(10.0, 0.0, 5.0, 5.0)));
    }
}

#[cfg(test)]
mod uri_tests {
    use super::*;

    #[test]
    fn paths_go_out_as_file_addresses_and_come_back() {
        let path = "/home/a b/café #1.txt";
        let uri = file_uri(path);
        assert_eq!(uri, "file:///home/a%20b/caf%C3%A9%20%231.txt");
        assert_eq!(uri_paths(&format!("# a comment\r\n{uri}\r\nfile://localhost/etc/hosts\r\nhttps://example.org/\r\n")), vec![path.to_string(), "/etc/hosts".into()]);
        // A % not escaping anything, its two after it cutting a letter of two bytes: kept, not a
        // panic.
        assert_eq!(uri_paths("file:///tmp/50%1é.txt\nfile:///tmp/%é\nfile:///tmp/a%"), vec!["/tmp/50%1é.txt".to_string(), "/tmp/%é".into(), "/tmp/a%".into()]);
    }

    #[test]
    fn a_name_not_utf8_goes_out_as_its_bytes_and_comes_back() {
        let held = crate::proto::text_of(std::os::unix::ffi::OsStrExt::from_bytes(b"/tmp/caf\xe9.txt"));
        let forms = drag_forms(&[Place::Local(held.clone())], |_, _| None);
        let uris = String::from_utf8_lossy(&forms[1].1).into_owned();
        assert_eq!(uris, "file:///tmp/caf%E9.txt\r\n");
        assert_eq!(String::from_utf8_lossy(&forms[2].1), "/tmp/caf\u{FFFD}.txt", "the text, lossily");
        assert_eq!(uri_paths(&uris), vec![held], "dropped back, the same file");
    }

    #[test]
    fn a_drag_offers_places_addresses_and_text() {
        let items = vec![Place::Local("/x/y.png".into()), Place::Remote("drive".into(), "a/b".into())];
        let forms = drag_forms(&items, |r, p| Some(format!("http://127.0.0.1:1/{r}/{p}")));
        let names: Vec<&str> = forms.iter().map(|(f, _)| f.as_str()).collect();
        assert_eq!(names, [PLACES_FORM, URI_FORM, TEXT_FORM]);
        let back: Vec<Place> = serde_json::from_slice(&forms[0].1).unwrap();
        assert_eq!(back, items);
        assert_eq!(String::from_utf8_lossy(&forms[1].1), "file:///x/y.png\r\nhttp://127.0.0.1:1/drive/a/b\r\n");
    }

    #[test]
    fn the_picture_is_its_size_and_not_empty() {
        let (w, h, pixels) = drag_picture(Kind::Folder);
        assert_eq!(pixels.len(), (w * h * 4) as usize);
        assert!(pixels.chunks_exact(4).filter(|p| p[3] > 200).count() > (w * h / 2) as usize);
        assert_eq!(pixels[3], 0, "the corner is outside the rounding");
    }
}

/// Whether a click with these keys held is a Mac's Control-click (its right button): the left
/// Control alone. Command comes from the Mac's room as the right Control (`command`), and is
/// for choosing.
pub(crate) fn menu_click(m: Modifiers) -> bool {
    m.control && !m.command && !m.logo
}

#[cfg(test)]
mod menu_click_tests {
    use super::*;

    #[test]
    fn a_macs_command_click_chooses_and_only_its_control_click_is_the_right_button() {
        let held = |control, command, logo| Modifiers { control, command, logo, ..Default::default() };
        assert!(menu_click(held(true, false, false)));
        // Command, as the Mac's room gives it: the right Control.
        assert!(!menu_click(held(true, true, false)));
        assert!(!menu_click(held(false, false, true)));
        assert!(!menu_click(held(false, false, false)));
    }
}
