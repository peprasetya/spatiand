//! A folder's pictures, documents and objects, as tiles to choose from.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use spatiand_app::ui::{look, theme, Button, Icon, Grid, Input, Painter, Shape, Texture, Tile};
use spatiand_app::{Gl, Key};

use crate::view::Seen;

/// What a file is, to SpatiLoupe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Folder,
    Picture,
    Pdf,
    Model,
    /// A body's motion, shown played on a figure (`model::moving`).
    Motion,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub kind: Kind,
    /// Bytes, for a file.
    pub size: u64,
    /// When it was last changed, as its listing gives it: only compared, so that a file written
    /// again at the same size is not taken for the one already seen.
    pub modified: String,
}

pub fn kind_of(path: &Path) -> Option<Kind> {
    let ending = path.extension()?.to_str()?.to_ascii_lowercase();
    if crate::picture::PICTURES.contains(&ending.as_str()) {
        Some(Kind::Picture)
    } else if ending == "pdf" {
        Some(Kind::Pdf)
    } else if ["glb", "gltf", "vrm", "stl", "3mf", "obj"].contains(&ending.as_str()) {
        Some(Kind::Model)
    } else if ["bvh", "vrma"].contains(&ending.as_str()) {
        Some(Kind::Motion)
    } else if ["json", "anim", "npy", "npz", "pkl", "pickle", "fbx"].contains(&ending.as_str()) {
        // Told by what it holds: a body's motion, or not SpatiLoupe's (JSON, NumPy's arrays and
        // Python's pickles are anything; an `.anim` Second Life's or Unity's, of a body or not; an
        // FBX with no animation is a model, which SpatiLoupe does not show). Only a file of this
        // machine's is looked into.
        let name = path.file_name()?.to_str()?;
        let (head, tail) = ends_of(path)?;
        matches!(spatiand_voice::motions::sniff(name, &head, &tail), spatiand_voice::motions::Sniffed::Motion(_)).then_some(Kind::Motion)
    } else {
        None
    }
}

/// A file's first and last few kilobytes (`spatiand_voice::motions::HEAD`), the last empty when
/// the first are all of it.
pub fn ends_of(path: &Path) -> Option<(Vec<u8>, Vec<u8>)> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    let most = spatiand_voice::motions::HEAD as u64;
    let mut head = Vec::new();
    (&mut file).take(most).read_to_end(&mut head).ok()?;
    let mut tail = Vec::new();
    if size > most {
        file.seek(SeekFrom::Start(size.saturating_sub(most).max(most))).ok()?;
        file.take(most).read_to_end(&mut tail).ok()?;
    }
    Some((head, tail))
}

/// A Mac's package -- an application, a Photos library -- which Finder shows as one thing and
/// SpatiLoupe does not go into. Only on a Mac, and only by these endings: elsewhere a folder
/// called "v1.app" or "St. Louis Library" is a folder.
fn is_package(name: &str) -> bool {
    const PACKAGES: &[&str] = &["app", "bundle", "framework", "plugin", "kext", "photoslibrary", "photolibrary", "migratedphotolibrary", "aplibrary", "musiclibrary", "tvlibrary", "imovielibrary", "fcpbundle"];
    let Some((_, ending)) = name.rsplit_once('.') else { return false };
    cfg!(target_os = "macos") && PACKAGES.contains(&ending.to_lowercase().as_str())
}

/// Where pictures are kept on this kind of machine.
pub fn home() -> PathBuf {
    if let Some(named) = std::env::var_os("SPATILOUPE_FOLDER") {
        return named.into();
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/".into());
    let usual: &[&str] = if cfg!(target_os = "android") { &["/sdcard/DCIM", "/sdcard/Pictures", "/sdcard"] } else { &["Pictures"] };
    usual.iter().map(|f| home.join(f)).find(|p| p.is_dir()).unwrap_or(home)
}

/// A folder's folders, then the files SpatiLoupe shows, each by name.
pub fn list(folder: &Path) -> Result<Vec<Entry>, String> {
    let mut entries: Vec<Entry> = crate::place::list(folder)?
        .into_iter()
        .filter_map(|(name, path, is_dir, size, modified)| {
            if name.starts_with('.') {
                return None;
            }
            let kind = if is_dir {
                if is_package(&name) {
                    return None;
                }
                Kind::Folder
            } else {
                kind_of(&path)?
            };
            Some(Entry { name, path, kind, size, modified })
        })
        .collect();
    entries.sort_by(|a, b| (a.kind != Kind::Folder).cmp(&(b.kind != Kind::Folder)).then_with(|| natural(&a.name, &b.name)));
    Ok(entries)
}

/// Names in the order a person would put them: "IMG_9" before "IMG_10".
pub fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut n = String::new();
                    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
                        n.push(c);
                        it.next();
                    }
                    n
                };
                let (m, n) = (take(&mut a), take(&mut b));
                let (m, n) = (m.trim_start_matches('0'), n.trim_start_matches('0'));
                let order = m.len().cmp(&n.len()).then_with(|| m.cmp(n));
                if order != std::cmp::Ordering::Equal {
                    return order;
                }
            }
            (Some(x), Some(y)) => {
                let order = x.to_lowercase().cmp(y.to_lowercase());
                if order != std::cmp::Ordering::Equal {
                    return order;
                }
                a.next();
                b.next();
            }
        }
    }
}

/// An entry's tile before its picture has come: its name, what it is, and how big.
fn tile_of(e: &Entry) -> Tile {
    let (icon, tint, detail) = match e.kind {
        Kind::Folder => (Some(Icon::Folder), Some(([0.20, 0.55, 0.62, 0.40], [0.10, 0.22, 0.32, 0.25])), None),
        Kind::Motion => (Some(Icon::Figure), Some(([0.30, 0.62, 0.55, 0.45], [0.10, 0.28, 0.24, 0.25])), Some(format!("Motion  \u{b7}  {}", look::size(e.size)))),
        Kind::Model => (Some(Icon::Cube), Some(([0.45, 0.36, 0.85, 0.45], [0.18, 0.14, 0.40, 0.25])), Some(format!("3D object  \u{b7}  {}", look::size(e.size)))),
        Kind::Pdf => (Some(Icon::Document), None, Some(format!("PDF  \u{b7}  {}", look::size(e.size)))),
        Kind::Picture => (Some(Icon::Picture), None, Some(look::size(e.size))),
    };
    Tile { title: e.name.clone(), detail, icon, tint, ..Tile::default() }
}

pub enum State {
    Loading(Instant),
    Failed(String),
    Ready,
}

/// What choosing in a folder comes to.
pub enum Chose {
    Nothing,
    /// Go into this folder, or up to it.
    Folder(PathBuf),
    /// Look at the file at this place in the list.
    Open(usize),
}

/// The folder screen.
pub struct Folder {
    pub path: PathBuf,
    pub entries: Vec<Entry>,
    tiles: Vec<Tile>,
    /// What each tile's picture said of the one it was made from, once it has come: what a tile
    /// standing in for its picture is drawn as.
    seen: Vec<Option<Seen>>,
    asked: Vec<bool>,
    /// The tiles' pictures asked for and not yet come, by their files: whether each is still
    /// wanted, for the thread that makes them to pass over one that is not.
    making: HashMap<PathBuf, Arc<AtomicBool>>,
    grid: Grid,
    pub state: State,
    pub ticket: u64,
    /// The name to put the cursor on when the list comes: the folder come up out of, or the
    /// file just looked at.
    pub cursor_on: Option<PathBuf>,
    arrived: Vec<Arrived>,
    left: Vec<Texture>,
    up: Button,
    /// Moved on whenever a tile changes -- the listing, a picture come or let go of -- so that
    /// the viewer's strip is made again from them then, and only then.
    pub generation: u64,
    /// What became of the file looked at, said at the foot in place of the folder's path for a
    /// while: SpatiMesh showing a PDF in a window of its own.
    said: Option<(String, Instant)>,
}

/// How long what is said at a folder's foot stays.
const SAID_FOR: std::time::Duration = std::time::Duration::from_secs(15);

/// How many entries beyond those in view keep their tiles' pictures on the GPU: further off, they
/// are let go of, and made again if they are scrolled back to.
const TILES_KEPT: usize = 120;

/// How many entries beyond those in view a picture asked for and not yet made is still made for:
/// they are made one after another, and those scrolled past are not to be waited for.
const TILES_MADE: usize = 24;

/// A tile's picture asked for: of which entry, and whether it is still wanted.
pub struct Ask {
    pub entry: Entry,
    pub still: Arc<AtomicBool>,
}

/// A tile's picture, come from the thread that makes them, to go on the GPU.
pub struct Arrived {
    /// The entry it was made of: where that is now is the listing's to say, which may be another
    /// than the one it was asked under.
    pub entry: Entry,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// A word to put under it ("3D").
    pub word: Option<String>,
    pub seen: Option<Seen>,
}

impl Folder {
    pub fn new(path: PathBuf, ticket: u64) -> Folder {
        let mut grid = Grid::default();
        grid.focused = true;
        grid.shape = Shape::Square;
        Folder {
            path,
            entries: Vec::new(),
            tiles: Vec::new(),
            seen: Vec::new(),
            asked: Vec::new(),
            making: HashMap::new(),
            grid,
            state: State::Loading(Instant::now()),
            ticket,
            cursor_on: None,
            arrived: Vec::new(),
            left: Vec::new(),
            up: Button::default(),
            generation: 0,
            said: None,
        }
    }

    /// Something to say at the foot, where the folder's path is, for a while.
    pub fn say(&mut self, words: String) {
        self.said = Some((words, Instant::now()));
    }

    /// What is said at the foot, while it is.
    pub fn saying(&self) -> Option<&str> {
        self.said.as_ref().filter(|(_, at)| at.elapsed() < SAID_FOR).map(|(words, _)| words.as_str())
    }

    /// What was said let go of once its while is over: whether it was, and the folder is to be
    /// drawn again.
    pub fn tick(&mut self) -> bool {
        let over = self.said.as_ref().is_some_and(|(_, at)| at.elapsed() >= SAID_FOR);
        if over {
            self.said = None;
        }
        over
    }

    /// When what is said is over, for the program to wake then.
    pub fn next_wake(&self) -> Option<std::time::Duration> {
        self.said.as_ref().map(|(_, at)| SAID_FOR.saturating_sub(at.elapsed()))
    }

    /// This folder is giving way to `next`: its tiles' pictures go with it, for `next` to let go
    /// of on the GPU when it is next drawn, rather than being left there for ever.
    pub fn give_way(&mut self, next: &mut Folder) {
        for (_, still) in self.making.drain() {
            still.store(false, Ordering::Relaxed);
        }
        next.left.extend(self.left.drain(..).chain(self.tiles.drain(..).filter_map(|t| t.picture)));
    }

    /// Let go of the tiles' pictures far from `near`, the entries on show, and of the asking for
    /// those not made yet: they are asked for again if they come back into view.
    pub fn let_go_far(&mut self, near: std::ops::Range<usize>) {
        if near.is_empty() {
            return;
        }
        let keep = near.start.saturating_sub(TILES_KEPT)..near.end.saturating_add(TILES_KEPT);
        for (index, tile) in self.tiles.iter_mut().enumerate() {
            if !keep.contains(&index) {
                if let Some(texture) = tile.picture.take() {
                    self.left.push(texture);
                    self.asked[index] = false;
                    self.generation += 1;
                }
            }
        }
        if self.making.is_empty() {
            return;
        }
        let wanted = near.start.saturating_sub(TILES_MADE)..near.end.saturating_add(TILES_MADE);
        for (index, entry) in self.entries.iter().enumerate().filter(|(index, _)| !wanted.contains(index)) {
            if self.asked[index] {
                if let Some(still) = self.making.remove(&entry.path) {
                    still.store(false, Ordering::Relaxed);
                    self.asked[index] = false;
                }
            }
        }
    }

    pub fn listed(&mut self, result: Result<Vec<Entry>, String>) {
        match result {
            Err(e) => self.state = State::Failed(e),
            Ok(entries) => {
                // Listed again: what was there and is the same -- its kind, its size and when it
                // was last changed -- keeps its tile, picture and all, and the cursor stays on what
                // it was on.
                let on = self.cursor_on.take().or_else(|| self.entries.get(self.grid.cursor).map(|e| e.path.clone()));
                let mut had: HashMap<PathBuf, (Entry, Tile, Option<Seen>, bool)> = HashMap::new();
                for (((entry, tile), seen), asked) in self.entries.drain(..).zip(self.tiles.drain(..)).zip(self.seen.drain(..)).zip(self.asked.drain(..)) {
                    had.insert(entry.path.clone(), (entry, tile, seen, asked));
                }
                for entry in &entries {
                    let was = had.remove(&entry.path);
                    if was.as_ref().is_some_and(|(was, ..)| was != entry) {
                        // Another file by the name now: what was asked for is not its picture.
                        if let Some(still) = self.making.remove(&entry.path) {
                            still.store(false, Ordering::Relaxed);
                        }
                    }
                    match was {
                        // (Asked for and not come yet, it is not asked for again: a folder being
                        // copied into is listed each second, and each time every tile on show was
                        // asked for anew, behind all those asked for before.)
                        // One that would not be read is tried again: its remote may be back.
                        Some((was, tile, seen, asked)) if was == *entry => {
                            let coming = tile.picture.is_some() || self.making.contains_key(&entry.path) || self.arrived.iter().any(|a| a.entry == *entry);
                            self.asked.push(asked && coming);
                            self.tiles.push(tile);
                            self.seen.push(seen);
                        }
                        was => {
                            self.left.extend(was.and_then(|(_, tile, ..)| tile.picture));
                            self.tiles.push(tile_of(entry));
                            self.seen.push(None);
                            self.asked.push(false);
                        }
                    }
                }
                for path in had.keys() {
                    if let Some(still) = self.making.remove(path) {
                        still.store(false, Ordering::Relaxed);
                    }
                }
                self.left.extend(had.into_values().filter_map(|(_, tile, ..)| tile.picture));
                let at = on.and_then(|p| entries.iter().position(|e| e.path == p));
                self.grid.cursor = at.unwrap_or(0).min(entries.len().saturating_sub(1));
                self.entries = entries;
                self.state = State::Ready;
                self.generation += 1;
            }
        }
    }

    /// One more entry, not in the listing -- a file asked for by name -- with its tile; returns
    /// where it is. Its tile and its having been asked for are kept beside it, as the listing's
    /// are, or every list indexed by entry runs one short.
    pub fn add(&mut self, entry: Entry) -> usize {
        self.tiles.push(tile_of(&entry));
        self.generation += 1;
        self.seen.push(None);
        self.asked.push(false);
        self.entries.push(entry);
        self.entries.len() - 1
    }

    /// A tile's picture has come, of a file of this folder's or of one looked at before; or it
    /// would not be read, and its tile is left without.
    pub fn pictured(&mut self, path: &Path, arrived: Option<Arrived>) {
        self.making.remove(path);
        self.arrived.extend(arrived);
    }

    /// The pictures wanted for what is on show, each asked for once. Only a picture's tile has a
    /// picture of it; a PDF's is a document, an object's a cube.
    pub fn wanted(&mut self) -> Vec<Ask> {
        self.ask(self.grid.in_view())
    }

    fn ask(&mut self, range: std::ops::Range<usize>) -> Vec<Ask> {
        let mut wanted = Vec::new();
        if !matches!(self.state, State::Ready) {
            return wanted;
        }
        for index in range.start..range.end.min(self.entries.len()) {
            let entry = &self.entries[index];
            if entry.kind == Kind::Picture && !std::mem::replace(&mut self.asked[index], true) {
                let still = Arc::new(AtomicBool::new(true));
                self.making.insert(entry.path.clone(), still.clone());
                wanted.push(Ask { entry: entry.clone(), still });
            }
        }
        wanted
    }

    /// The entries on show, as last drawn.
    pub fn in_view(&self) -> std::ops::Range<usize> {
        self.grid.in_view()
    }

    pub fn tiles(&self) -> &[Tile] {
        &self.tiles
    }

    /// Put the cursor on the entry at `path`: the file just looked at, coming back.
    pub fn point_at(&mut self, path: &Path) {
        if let Some(at) = self.entries.iter().position(|e| e.path == path) {
            self.grid.cursor = at;
        }
    }

    /// The pictures wanted for the files near `index`, for the viewer's strip.
    pub fn wanted_near(&mut self, index: usize, reach: usize) -> Vec<Ask> {
        self.ask(index.saturating_sub(reach)..index + reach + 1)
    }

    pub fn animating(&self) -> bool {
        matches!(self.state, State::Loading(_))
    }

    /// Put the tiles' pictures that have come on the GPU: when the folder is drawn, and when
    /// the viewer's strip is.
    pub fn take_arrived(&mut self, p: &mut Painter, gl: &Gl) {
        for old in self.left.drain(..) {
            p.forget(gl, old);
        }
        for Arrived { entry, width, height, rgba, word, seen } in self.arrived.drain(..) {
            // Where its file is now; not one gone, or changed, or another folder's.
            let Some(index) = self.entries.iter().position(|e| *e == entry) else { continue };
            self.generation += 1;
            if let Some(tile) = self.tiles.get_mut(index) {
                if let Some(old) = tile.picture.take() {
                    p.forget(gl, old);
                }
                tile.picture = p.texture(gl, &rgba, width, height).ok();
                if let Some(word) = word {
                    tile.detail = Some(match tile.detail.take() {
                        Some(d) => format!("{word}  \u{b7}  {d}"),
                        None => word,
                    });
                }
            }
            if let Some(kept) = self.seen.get_mut(index) {
                *kept = seen;
            }
        }
    }

    /// What the files' tiles have said of their pictures, in the order of
    /// [`Folder::file_tiles`]: the files only.
    pub fn file_seen(&self) -> Vec<Option<Seen>> {
        self.entries.iter().zip(&self.seen).filter(|(e, _)| e.kind != Kind::Folder).map(|(_, s)| *s).collect()
    }

    pub fn draw(&mut self, p: &mut Painter, gl: &Gl) {
        self.take_arrived(p, gl);
        let mut all = p.bounds().inset(theme::PAD);
        let name = crate::place::name(&self.path);
        let count = match self.state {
            State::Ready => {
                let files = self.entries.iter().filter(|e| e.kind != Kind::Folder).count();
                if files == 1 { "1 item".to_string() } else { format!("{files} items") }
            }
            _ => String::new(),
        };
        let beside = format!("SpatiLoupe   {count}");
        if crate::place::parent(&self.path).is_some() {
            look::top(p, gl, &mut all, &mut self.up, "", Icon::Up, &name, &beside);
        } else {
            look::top_with(p, gl, &mut all, &name, &beside, |_, _| {});
        }
        match self.saying() {
            // What became of the file looked at, wrapped, in the ink of what is read, where the
            // path is.
            Some(words) => {
                let wrapped = p.measure(gl, words, theme::FOOTER_EM, all.w).1;
                let line = all.take_bottom((theme::FOOTER_EM * 1.9).max(wrapped + theme::FOOTER_EM * 0.5));
                p.text(gl, words, line.x, line.y + (line.h - wrapped) * 0.5, theme::FOOTER_EM, line.w, theme::ink());
            }
            None => look::foot(p, gl, &mut all, &self.path.display().to_string(), None),
        }
        match &self.state {
            State::Loading(since) => look::waiting(p, gl, all, *since),
            State::Failed(why) => look::message(p, gl, all, why, look::trouble()),
            State::Ready if self.tiles.is_empty() => look::message(p, gl, all, "No pictures, documents or objects here.", theme::ink_detail()),
            State::Ready => self.grid.draw(p, gl, all, &self.tiles),
        }
    }

    pub fn input(&mut self, input: &Input) -> Chose {
        if self.up.input(input) || matches!(input, Input::Key { key: Key::Backspace, .. }) {
            if let Some(parent) = crate::place::parent(&self.path) {
                return Chose::Folder(parent);
            }
            return Chose::Nothing;
        }
        if !matches!(self.state, State::Ready) {
            return Chose::Nothing;
        }
        let Some(chosen) = self.grid.input(input) else { return Chose::Nothing };
        match self.entries.get(chosen) {
            Some(entry) if entry.kind == Kind::Folder => Chose::Folder(entry.path.clone()),
            Some(_) => Chose::Open(chosen),
            None => Chose::Nothing,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_in_names_are_in_number_order() {
        let mut names = vec!["IMG_10.jpg", "img_9.jpg", "IMG_1.jpg", "b.png", "A.png"];
        names.sort_by(|a, b| natural(a, b));
        assert_eq!(names, ["A.png", "b.png", "IMG_1.jpg", "img_9.jpg", "IMG_10.jpg"]);
    }

    #[test]
    fn only_what_can_be_shown_is_listed_and_folders_first() {
        let dir = std::env::temp_dir().join(format!("spatiloupe-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("trip")).unwrap();
        for name in ["b.HEIC", "a.jpg", "notes.txt", "helmet.glb", "paper.pdf", ".hidden.png"] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        let names: Vec<String> = list(&dir).unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["trip", "a.jpg", "b.HEIC", "helmet.glb", "paper.pdf"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn entry(name: &str, size: u64) -> Entry {
        Entry { name: name.into(), path: PathBuf::from("/f").join(name), kind: kind_of(Path::new(name)).unwrap_or(Kind::Folder), size, modified: "1".into() }
    }

    #[test]
    fn listed_again_the_same_entries_keep_their_tiles_and_the_cursor_its_entry() {
        let mut folder = Folder::new(PathBuf::from("/f"), 1);
        folder.listed(Ok(vec![entry("a.jpg", 1), entry("b.jpg", 1), entry("c.jpg", 1)]));
        folder.grid.cursor = 1;
        // As if b's and c's pictures had come.
        folder.tiles[1].detail = Some("b's".into());
        folder.seen[1] = Some(Seen { aspect: 2.0, height: 10.0, stereo: false });
        assert_eq!(folder.wanted_near(1, 1).len(), 3);
        folder.pictured(Path::new("/f/a.jpg"), None);
        let generation = folder.generation;
        // A new file before them, and c changed.
        folder.listed(Ok(vec![entry("0.jpg", 1), entry("a.jpg", 1), entry("b.jpg", 1), entry("c.jpg", 2)]));
        assert!(folder.generation > generation);
        assert_eq!(folder.grid.cursor, 2, "still on b");
        assert_eq!(folder.tiles[2].detail.as_deref(), Some("b's"));
        assert_eq!(folder.seen[2].map(|s| s.aspect), Some(2.0));
        // c is new as it is now, and a would not be read: asked for again. b's is on its way.
        assert_eq!(folder.asked, [false, false, true, false]);
        assert_eq!(folder.tiles.len(), 4);
    }

    #[test]
    fn a_pdf_s_tile_is_a_document_and_no_picture_of_it_is_asked_for() {
        let mut folder = Folder::new(PathBuf::from("/f"), 1);
        folder.listed(Ok(vec![entry("a.jpg", 1), entry("b.pdf", 2_000_000), entry("c.glb", 1)]));
        let wanted: Vec<String> = folder.wanted_near(1, 5).into_iter().map(|ask| ask.entry.name).collect();
        assert_eq!(wanted, ["a.jpg"], "the picture's only");
        assert_eq!(folder.tiles[1].icon, Some(Icon::Document));
        assert!(folder.tiles[1].detail.as_deref().is_some_and(|d| d.starts_with("PDF")), "{:?}", folder.tiles[1].detail);
    }

    /// A tile's picture takes a while to make, and they are made one after another: each is asked
    /// for once, and only for as long as it may be seen.
    #[test]
    fn a_tile_s_picture_is_asked_for_once_and_not_made_once_it_is_not_wanted() {
        let list = |from: usize, to: usize| (from..to).map(|n| entry(&format!("IMG_{n}.jpg"), 1)).collect::<Vec<_>>();
        let mut folder = Folder::new(PathBuf::from("/f"), 1);
        folder.listed(Ok(list(100, 300)));
        let asked = folder.wanted_near(7, 14);
        assert_eq!(asked.len(), 22);
        // Files being copied in before them, a listing a second, no picture made yet: the same are
        // not asked for again (they were, 679 times in half a minute), only what came into view.
        let mut again = Vec::new();
        for k in 1..=30 {
            folder.listed(Ok(list(100 - k, 300)));
            again.extend(folder.wanted_near(7 + k, 14));
        }
        assert!(again.iter().all(|a| !asked.iter().any(|b| a.entry == b.entry)), "none a second time");
        // One that comes now, asked for thirty listings ago, is its file's all the same.
        assert!(asked.iter().all(|a| a.still.load(Ordering::Relaxed)));
        let made = Arrived { entry: asked[3].entry.clone(), width: 1, height: 1, rgba: vec![0; 4], word: None, seen: None };
        folder.pictured(&asked[3].entry.path, Some(made));
        assert_eq!(folder.arrived.len(), 1);
        assert_eq!(folder.entries.iter().position(|e| *e == folder.arrived[0].entry), Some(33));
        // One that would not be read is asked for once more at the next listing, not before.
        folder.pictured(&asked[5].entry.path, None);
        assert!(folder.wanted_near(37, 14).is_empty());
        folder.listed(Ok(list(70, 300)));
        assert_eq!(folder.wanted_near(37, 14).iter().map(|a| &a.entry).collect::<Vec<_>>(), [&asked[5].entry]);
        // Scrolled on past them: not made any more, and asked for again coming back.
        folder.let_go_far(120..150);
        assert!(asked.iter().enumerate().all(|(i, a)| i == 3 || i == 5 || !a.still.load(Ordering::Relaxed)));
        let back: Vec<Ask> = folder.wanted_near(37, 3);
        assert_eq!(back.len(), 7);
        // One written again meanwhile, one gone: what was asked for is not theirs.
        let mut changed = list(70, 300);
        changed[36].size = 2;
        changed.remove(37);
        folder.listed(Ok(changed));
        let still = |name: &str| back.iter().find(|a| a.entry.name == name).unwrap().still.load(Ordering::Relaxed);
        assert!(!still("IMG_106.jpg") && !still("IMG_107.jpg") && still("IMG_108.jpg"));
        assert!(!folder.asked[36], "asked for as it is now");
        // Another folder gone into: none of this one's.
        folder.give_way(&mut Folder::new(PathBuf::from("/g"), 2));
        assert!(back.iter().all(|a| !a.still.load(Ordering::Relaxed)));
    }

    #[test]
    fn what_became_of_a_file_is_said_at_the_foot_for_a_while() {
        let mut folder = Folder::new(PathBuf::from("/f"), 1);
        assert_eq!((folder.saying(), folder.next_wake()), (None, None));
        folder.say("SpatiMesh opened a.pdf in a window of its own.".into());
        assert_eq!(folder.saying(), Some("SpatiMesh opened a.pdf in a window of its own."));
        assert!(!folder.tick(), "not over yet");
        assert!(folder.next_wake().is_some_and(|d| d > SAID_FOR - std::time::Duration::from_secs(1)));
        // Its while over: no longer said, and the folder drawn again without it.
        if let Some((_, at)) = folder.said.as_mut() {
            *at = Instant::now() - SAID_FOR;
        }
        assert_eq!(folder.saying(), None);
        assert!(folder.tick() && folder.said.is_none() && folder.next_wake().is_none());
    }

    #[test]
    fn a_file_written_again_at_the_same_size_gets_a_new_tile() {
        let mut folder = Folder::new(PathBuf::from("/f"), 1);
        folder.listed(Ok(vec![entry("a.jpg", 5), entry("b.jpg", 5)]));
        for tile in &mut folder.tiles {
            tile.detail = Some("seen".into());
        }
        // b written again, the same number of bytes, a second later.
        let mut b = entry("b.jpg", 5);
        b.modified = "2".into();
        folder.listed(Ok(vec![entry("a.jpg", 5), b]));
        assert_eq!(folder.tiles[0].detail.as_deref(), Some("seen"));
        assert_ne!(folder.tiles[1].detail.as_deref(), Some("seen"));
    }

    #[test]
    fn a_file_s_change_is_in_its_listing() {
        let dir = std::env::temp_dir().join(format!("spatiloupe-changed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.jpg");
        std::fs::write(&file, b"one").unwrap();
        let before = list(&dir).unwrap().remove(0);
        assert!(!before.modified.is_empty());
        // Written again, as long, with a later time.
        std::fs::write(&file, b"two").unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::File::options().write(true).open(&file).unwrap().set_modified(later).unwrap();
        let after = list(&dir).unwrap().remove(0);
        assert_eq!(before.size, after.size);
        assert_ne!(before, after);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_a_mac_s_packages_are_passed_over() {
        assert!(!is_package("St. Louis Library"));
        assert!(!is_package("Lib.Library"));
        assert!(!is_package("trip"));
        assert_eq!(is_package("Photos Library.photoslibrary"), cfg!(target_os = "macos"));
        assert_eq!(is_package("v1.app"), cfg!(target_os = "macos"));
    }

    // Not on a Mac: APFS refuses a name that is not UTF-8 (EILSEQ, "Illegal byte sequence"), so
    // there is no such file to list in its temporary folder.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn a_name_that_is_not_utf8_is_listed_where_it_is() {
        use std::os::unix::ffi::OsStrExt;
        let dir = std::env::temp_dir().join(format!("spatiloupe-bytes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // "café.png" in Latin-1, as an old camera card or a zip may name it.
        let name = std::ffi::OsStr::from_bytes(b"caf\xe9.png");
        std::fs::write(dir.join(name), b"x").unwrap();
        let entries = list(&dir).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, dir.join(name));
        assert!(entries[0].path.is_file());
        assert_eq!(entries[0].name, "caf\u{FFFD}.png");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sizes_read_as_a_person_says_them() {
    }
}
