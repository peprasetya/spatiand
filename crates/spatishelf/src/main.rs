//! SpatiShelf: Spatiand's file manager.
//!
//! Like Finder or Explorer (docs/spatiand-apps.md), with tabs, **each tab a process of its
//! own** (`spatishelf --tab`, see `tab.rs`): listing, pictures and copying happen there, so a
//! folder that hangs or a file that crashes a decoder takes one tab and no more. Files open in
//! a Spatiand application or in the platform's own. Remotes -- rclone's, held by the storage
//! service -- are places like any folder, with nothing mounted; native applications reach
//! them through the service's WebDAV.
//!
//! ```text
//! spatishelf               the home folder
//! spatishelf <place>       that folder, or a remote's (`remote:folder`)
//! spatishelf --tab         a tab, spoken to over its standard input and output
//! ```

mod hand;
mod look;
mod opening;
mod openwith;
mod proto;
mod setup;
mod tab;
mod trash;
mod tree;
mod watch;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use serde_json::json;
use spatiand_app::ui::{draw_icon, look as room, theme, Button, Confirm, Field, Icon, Input, List, Menu, MenuSaid, Painter, Rect, Row, TabBar, TabFlight, TabLook, TabSaid, Texture, Typed};
use spatiand_app::{instance, App, Button as PointerButton, Event, Key, Modifiers, WindowId};
use spatiand_storage::{Remote, Storage};

use proto::{FromTab, Item, Kind, Op, Place, ToTab};
use setup::Setup;

const WINDOW: (u32, u32) = (1440, 900);
const BAR: f32 = 66.0;
const SIDE: f32 = 350.0;
const TILE: f32 = 176.0;
const ROW: f32 = 54.0;
/// How long a trouble and a note are said at the foot of the window.
const TROUBLE_SHOWN: Duration = Duration::from_secs(8);
const NOTE_SHOWN: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, PartialEq, Debug)]
enum View {
    Grid,
    List,
}

/// What a folder's things are put in order by; folders first, whatever it is.
#[derive(Clone, Copy, PartialEq, Debug)]
enum SortBy {
    Name,
    Kind,
    Size,
    Modified,
}

impl SortBy {
    fn word(self) -> &'static str {
        match self {
            SortBy::Name => "Name",
            SortBy::Kind => "Kind",
            SortBy::Size => "Size",
            SortBy::Modified => "Modified",
        }
    }

    fn icon(self) -> Icon {
        match self {
            SortBy::Name => Icon::SortName,
            SortBy::Kind => Icon::Grid,
            SortBy::Size => Icon::Drive,
            SortBy::Modified => Icon::SortRecent,
        }
    }

    /// `a` against `b`, the first of a kind (the default direction: names A to Z, the biggest
    /// and the newest first).
    fn order(self, a: &Item, b: &Item) -> std::cmp::Ordering {
        let folders = (b.kind == Kind::Folder).cmp(&(a.kind == Kind::Folder));
        let by = match self {
            SortBy::Name => std::cmp::Ordering::Equal,
            SortBy::Kind => a.kind.word().cmp(b.kind.word()),
            SortBy::Size => b.size.cmp(&a.size),
            SortBy::Modified => b.modified.cmp(&a.modified),
        };
        folders.then(by).then_with(|| natural(&a.name, &b.name))
    }
}

/// Names as a person orders them: case aside, and numbers by their value ("2" before "10").
fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let number = |c: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut digits = String::new();
                    while let Some(d) = c.peek().copied().filter(char::is_ascii_digit) {
                        digits.push(d);
                        c.next();
                    }
                    digits
                };
                let (n, m) = (number(&mut a), number(&mut b));
                let (n, m) = (n.trim_start_matches('0'), m.trim_start_matches('0'));
                let order = n.len().cmp(&m.len()).then_with(|| n.cmp(m));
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

enum State {
    Loading(Instant),
    Failed(String),
    Ready,
}

/// A tab: its process, and what the window knows of what it showed. All of it goes with the
/// tab when it is dragged to another window.
struct ShelfTab {
    /// Its number, which it keeps in whichever window it is (`TabLook::id`).
    id: u64,
    child: Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
    gather: proto::Gather,
    crashed: Option<String>,
    place: Place,
    back: Vec<Place>,
    forward: Vec<Place>,
    state: State,
    /// The folder's own listing, as it came.
    top: Vec<Item>,
    /// Every thing the lines are made of: `top` first (numbered as the tab numbers them), then
    /// what folders opened in the list hold, and their notes (see `tree::flatten`).
    items: Vec<Item>,
    /// Where each of `items` is.
    entries: Vec<tree::Entry>,
    /// The folders opened in the list, and their listings.
    tree: tree::Tree,
    free: Option<u64>,
    /// The lines on show, after hiding and filtering, opened folders' things under them:
    /// indices into `items`.
    shown: Vec<usize>,
    pictures: HashMap<usize, Texture>,
    arrived: Vec<(usize, u32, u32, Vec<u8>)>,
    asked: HashSet<usize>,
    selected: BTreeSet<usize>,
    /// The cursor, as a place in `shown`.
    cursor: usize,
    anchor: usize,
    scroll: f32,
    /// The cursor last brought on show: it is again only once it has moved.
    revealed: Option<usize>,
    filter: String,
    /// What the cursor goes to once the listing comes: a folder come out of, a file made.
    land_on: Option<String>,
    /// Things being done, by their number: what, how far.
    doing: HashMap<u64, (String, u64, u64)>,
    /// What was asked of the tab that takes time (a copy, a move, a deletion), by its number,
    /// until it is done -- from when it was asked, before the first word of how far it is:
    /// closing the tab, or quitting, stops it part way, so asks first.
    unfinished: HashMap<u64, &'static str>,
    stale: Vec<Texture>,
    /// The folders the tab was last told to watch: the one on show and those opened in it.
    watching: Vec<Place>,
    /// When a remote folder on show, which cannot be watched, was last listed again.
    polled: Instant,
}

impl ShelfTab {
    /// A tab numbered `id`, showing `place`: `spatishelf --tab`.
    fn spawn(id: u64, place: Place) -> Result<ShelfTab, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let child = Command::new(exe).arg("--tab").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().map_err(|e| format!("a tab would not start: {e}"))?;
        ShelfTab::of(id, child, place)
    }

    /// A tab of a process started with its standard input and output piped, told to go to
    /// `place`.
    fn of(id: u64, mut child: Child, place: Place) -> Result<ShelfTab, String> {
        let stdin = child.stdin.take().ok_or("no way to talk to the tab")?;
        let stdout = child.stdout.take().ok_or("no way to hear the tab")?;
        unsafe {
            let fd = stdout.as_raw_fd();
            libc::fcntl(fd, libc::F_SETFL, libc::fcntl(fd, libc::F_GETFL) | libc::O_NONBLOCK);
        }
        let mut tab = ShelfTab {
            id,
            child,
            stdin,
            stdout,
            gather: proto::Gather::default(),
            crashed: None,
            place: place.clone(),
            back: Vec::new(),
            forward: Vec::new(),
            state: State::Loading(Instant::now()),
            top: Vec::new(),
            items: Vec::new(),
            entries: Vec::new(),
            tree: tree::Tree::default(),
            free: None,
            shown: Vec::new(),
            pictures: HashMap::new(),
            arrived: Vec::new(),
            asked: HashSet::new(),
            selected: BTreeSet::new(),
            cursor: 0,
            anchor: 0,
            scroll: 0.0,
            revealed: None,
            filter: String::new(),
            land_on: None,
            doing: HashMap::new(),
            unfinished: HashMap::new(),
            stale: Vec::new(),
            watching: Vec::new(),
            polled: Instant::now(),
        };
        tab.tell(&ToTab::Go(place));
        Ok(tab)
    }

    fn tell(&mut self, m: &ToTab) {
        if self.crashed.is_none() {
            let _ = proto::send(&mut self.stdin, &proto::encode_to_tab(m));
            if let ToTab::Do { id, op } = m {
                let what = match op {
                    Op::Copy { .. } => Some("a copy"),
                    Op::Move { .. } => Some("a move"),
                    Op::Trash(_) => Some("a move to the Trash"),
                    Op::Delete(_) => Some("a deletion"),
                    Op::Restore(_) => Some("a putting back from the Trash"),
                    Op::EmptyTrash => Some("emptying the Trash"),
                    Op::Fetch { .. } => Some("a download"),
                    Op::Rename { .. } | Op::Mkdir { .. } => None,
                };
                if let Some(what) = what {
                    self.unfinished.insert(*id, what);
                }
            }
        }
    }

    /// Its process ended. One in the middle of something is given a moment to take away what it
    /// had copied only in part (`trash::stop`).
    fn end(&mut self) {
        self.tell(&ToTab::Quit);
        let until = Instant::now() + Duration::from_secs(if self.unfinished.is_empty() { 0 } else { 2 });
        while Instant::now() < until && matches!(self.child.try_wait(), Ok(None)) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    fn go(&mut self, place: Place, remember: bool) {
        if remember && place != self.place {
            self.back.push(self.place.clone());
            self.forward.clear();
        }
        // Going up: the cursor lands on the folder come out of.
        if self.place.parent().as_ref() == Some(&place) {
            self.land_on = Some(self.place.name());
        }
        self.place = place.clone();
        self.state = State::Loading(Instant::now());
        self.filter.clear();
        // What the place left held is not on show any more, nor chosen: keys and menus while
        // the new one loads act on nothing, and a refilter does not put its names under the new
        // place.
        self.top.clear();
        self.items.clear();
        self.entries.clear();
        self.shown.clear();
        self.selected.clear();
        self.cursor = 0;
        self.anchor = 0;
        self.revealed = None;
        self.tell(&ToTab::Go(place));
    }

    /// The lines made again: after a listing, a folder opened or closed, the filter, the sort
    /// or the view changed. `nested`: the list, where opened folders show what they hold. What
    /// is chosen and the cursor stay on the things they were on, wherever those now are; opened
    /// folders on show of which nothing is known are asked for.
    fn refilter(&mut self, hidden: bool, sort: (SortBy, bool), nested: bool) {
        let words = self.filter.to_lowercase();
        let place = |tab: &ShelfTab, i: usize| tree::place_of(&tab.entries, &tab.items, i);
        let chosen: HashSet<Place> = self.selected.iter().filter_map(|&i| place(self, i)).collect();
        let at_cursor = self.shown.get(self.cursor).and_then(|&i| place(self, i));
        let at_anchor = self.shown.get(self.anchor).and_then(|&i| place(self, i));
        let order = |a: &Item, b: &Item| {
            let order = sort.0.order(a, b);
            if sort.1 { order.reverse() } else { order }
        };
        // The filter typed is for the folder's own things; hidden files are hidden all the way down.
        let keep_top = |i: &Item| (hidden || !i.hidden) && (words.is_empty() || i.name.to_lowercase().contains(&words));
        let keep = |i: &Item| hidden || !i.hidden;
        let flat = tree::flatten(&self.place, &self.top, &self.tree, nested, &keep_top, &keep, &order);
        self.items = flat.items;
        self.entries = flat.entries;
        self.shown = flat.lines;
        self.tree.prune(&flat.on_show);
        for wanted in flat.wanted {
            self.tree.asked(wanted.clone());
            self.tell(&ToTab::List(wanted));
        }
        // What is on show is watched, and nothing else: the folder, and what is opened in it.
        let mut watch: Vec<Place> = std::iter::once(self.place.clone()).chain(flat.on_show.iter().cloned()).collect();
        watch.sort_by_key(|p| p.text());
        if watch != self.watching {
            self.tell(&ToTab::Watch(watch.clone()));
            self.watching = watch;
        }
        let lines: HashMap<Place, usize> = self.shown.iter().enumerate().filter_map(|(at, &i)| place(self, i).map(|p| (p, at))).collect();
        self.selected = chosen.iter().filter_map(|p| lines.get(p)).map(|&at| self.shown[at]).collect();
        // The cursor stays on what it was on -- and, if it was on show, is not brought on show
        // again because lines above it came or went: the scroll stays where it was.
        let was = self.cursor;
        let same = at_cursor.and_then(|p| lines.get(&p).copied());
        self.cursor = same.unwrap_or(self.cursor);
        if let Some(now) = same.filter(|_| self.revealed == Some(was)) {
            self.revealed = Some(now);
        }
        self.cursor = self.cursor.min(self.shown.len().saturating_sub(1));
        self.anchor = at_anchor.and_then(|p| lines.get(&p).copied()).unwrap_or(self.cursor);
    }

    /// Where a thing is (none for a note).
    fn place_of(&self, index: usize) -> Option<Place> {
        tree::place_of(&self.entries, &self.items, index)
    }

    fn is_note(&self, index: usize) -> bool {
        self.entries.get(index).is_some_and(|e| e.note.is_some())
    }

    fn depth(&self, index: usize) -> usize {
        self.entries.get(index).map_or(0, |e| e.depth)
    }

    /// The line at the cursor, if it is a thing.
    fn item_at_cursor(&self) -> Option<(usize, &Item)> {
        let index = *self.shown.get(self.cursor)?;
        (!self.is_note(index)).then(|| (index, &self.items[index]))
    }

    /// What the selection is, as places; the cursor's item if nothing is selected.
    fn chosen(&self) -> Vec<Place> {
        // In the order shown, as a person reads them.
        let mut out: Vec<Place> = self.shown.iter().filter(|i| self.selected.contains(i)).filter_map(|&i| self.place_of(i)).collect();
        if out.is_empty() {
            if let Some((index, _)) = self.item_at_cursor() {
                out.extend(self.place_of(index));
            }
        }
        out
    }

    fn label(&self) -> String {
        if self.crashed.is_some() {
            return "Stopped".into();
        }
        match &self.place {
            Place::Local(p) if Some(proto::path_of(p)) == home() => "Home".into(),
            place => place.shown_name(),
        }
    }

    /// Whether what is on show is in the trash: the trash itself, or a folder inside it.
    fn in_trash(&self) -> bool {
        match &self.place {
            Place::Trash => true,
            Place::Local(p) => trash::is_within(&proto::path_of(p)),
            Place::Remote(..) => false,
        }
    }
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// The home folder: where a window opens when it is given no place.
fn home_place() -> Place {
    Place::Local(home().map(|h| proto::text_of(h.as_os_str())).unwrap_or_else(|| "/".into()))
}

/// The place a start of SpatiShelf was given: a remote's folder (`remote:folder`), or a folder
/// of this machine, made whole against the folder that start was made in -- not the one the
/// SpatiShelf already running was started in, which opens the window. Its bytes as they are:
/// a name need not be UTF-8.
fn asked_place(given: &std::ffi::OsStr) -> Place {
    if let Some((remote, path)) = given.to_str().and_then(spatiand_storage::virtual_place) {
        return Place::Remote(remote, path);
    }
    let path = std::fs::canonicalize(given).or_else(|_| std::path::absolute(given)).unwrap_or_else(|_| PathBuf::from(given));
    Place::Local(proto::text_of(path.as_os_str()))
}

/// A place as a start hands it to the SpatiShelf already running, which reads it back with
/// [`asked_place`].
fn place_given(place: &Place) -> Option<std::ffi::OsString> {
    match place {
        Place::Local(path) => Some(proto::os_of(path)),
        Place::Remote(remote, path) => Some(format!("{remote}:{path}").into()),
        Place::Trash => None,
    }
}

/// The places along the side, for this kind of machine.
fn places() -> Vec<(String, Place)> {
    let mut out = Vec::new();
    if cfg!(target_os = "android") {
        for (name, path) in [("Phone", "/sdcard"), ("Camera", "/sdcard/DCIM"), ("Downloads", "/sdcard/Download"), ("Pictures", "/sdcard/Pictures"), ("Films", "/sdcard/Movies"), ("Music", "/sdcard/Music"), ("Documents", "/sdcard/Documents")] {
            if std::path::Path::new(path).is_dir() {
                out.push((name.to_string(), Place::Local(path.to_string())));
            }
        }
        out.push(("Trash".to_string(), Place::Trash));
        return out;
    }
    let Some(home) = home() else { return vec![("Computer".into(), Place::Local("/".into()))] };
    out.push(("Home".to_string(), Place::Local(proto::text_of(home.as_os_str()))));
    let films = if cfg!(target_os = "macos") { "Movies" } else { "Videos" };
    for (name, folder) in [("Desktop", "Desktop"), ("Documents", "Documents"), ("Downloads", "Downloads"), ("Pictures", "Pictures"), ("Films", films), ("Music", "Music")] {
        let path = home.join(folder);
        if path.is_dir() {
            out.push((name.to_string(), Place::Local(proto::text_of(path.as_os_str()))));
        }
    }
    out.push(("Computer".to_string(), Place::Local("/".into())));
    // Last, as Finder and Dolphin have it.
    out.push(("Trash".to_string(), Place::Trash));
    out
}

/// Something wanted of the storage service, done on a thread. What was asked in one window --
/// the add-remote screen's, an import, the Trash counted for a question -- is answered in that
/// window, whichever is in hand when the answer comes; the add-remote screen's, in the screen that
/// asked, by its number (`Setup::serial`), and in no other opened since.
enum Done {
    Connected(Result<Storage, String>),
    Remotes(Result<Vec<Remote>, String>),
    /// The kinds of remote, for the add-remote screen numbered so.
    Providers(WindowId, u64, Result<Vec<setup::Provider>, String>),
    /// What rclone said to a creation or an answer for the add-remote screen `screen`, of the
    /// remote called `name`: done, a question, or a refusal.
    /// What came of an attempt (`call`) of the add-remote screen numbered `screen`.
    Configured { window: WindowId, screen: u64, call: spatiand_storage::Call, name: String, result: Result<Option<(String, setup::Question)>, String> },
    Imported(WindowId, Result<Vec<String>, String>),
    /// An application's picture, for "Open with", by its id.
    AppPicture(String, Option<(u32, u32, Vec<u8>)>),
    /// How many things are in every trash, and their size: for "Empty the Trash?".
    TrashCounted(WindowId, usize, u64),
}

enum Overlay {
    None,
    /// `chosen`: what was chosen when it opened, which its entries act on -- not what is chosen
    /// when one is picked, after a listing that came meanwhile may have moved the cursor.
    Menu { menu: Menu, entries: Vec<(Row, Action)>, chosen: Vec<Place> },
    Ask { what: Asking, field: Field, ok: Button, cancel: Button },
    /// A question (the SDK's, as every Spatiand application asks), and what a yes does.
    Confirm { confirm: Confirm, action: Action },
    Network { connect: Button, close: Button },
    About { close: Button },
    Setup(Box<Setup>),
}

#[derive(Clone, PartialEq)]
enum Asking {
    NewFolder,
}

/// What a menu or a key does.
#[derive(Clone, PartialEq, Debug)]
enum Action {
    Open,
    /// What is chosen opened with this application.
    OpenWith(openwith::Choice),
    /// Many things opened with this application, as asked (see `open_with`).
    OpenMany(openwith::Choice, Vec<Place>),
    /// The applications that open the thing at the cursor, as a menu ("Open with").
    OpenWithMenu,
    /// Every application, for a choice of any ("Other...").
    OtherAppsMenu,
    /// Whether the application chosen next is to open this kind of file always.
    ToggleAlways,
    /// This kind of file opened as before it was chosen to be opened always with one.
    ForgetAlways,
    Copy,
    Cut,
    Paste,
    Rename,
    NewFolder,
    /// To the trash; where there is none (a remote), or in the trash already, gone for good
    /// after asking.
    Trash,
    /// Gone for good, after asking: Shift-Delete, or from the trash.
    Delete,
    /// These gone for good: what the question asked about, on a yes.
    DeleteThese(Vec<Place>),
    /// What is chosen in the trash put back where it came from.
    Restore,
    /// Everything in the trash gone for good, after asking.
    EmptyTrash,
    CopyPath,
    Refresh,
    ToggleHidden,
    Forget(String),
    About,
    OpenInTab(Place),
    PasteInto(Place),
    Duplicate,
    /// Where the chosen things can be moved (or copied) to, as a menu.
    MoveToMenu,
    CopyToMenu,
    Send { to: Place, copy: bool },
    SortMenu,
    Sort(SortBy),
    SetView(View),
    TerminalHere,
    /// The tab with this number closed (after asking, if something is being done in it): by its
    /// number, as the question is answered, not its place, which a tab moving changes.
    CloseTab(u64),
    /// The window closed with its tabs (after asking, if something is being done in one).
    CloseWindow,
    /// SpatiShelf quits (after asking, if something is being done).
    Quit,
}

/// One of SpatiShelf's windows: its tabs, and everything drawn in it or open over it -- the
/// side list as far as it is turned, the buttons, a menu, a question, a pane or the add-remote
/// screen, the pointer's press, drag of files or band, a name being typed over, "Open with"'s
/// menu. What is the application's is [`Shelf`]'s, held once for every window: the storage
/// service, the remotes, what was cut or copied, what "Open with" knows and remembers, how
/// things are shown and in what order.
struct Win {
    window: WindowId,
    /// Its place among SpatiShelf's windows in the order they were opened: which is the next
    /// one, for Command-M.
    opened: u64,
    /// Never empty: a window whose last tab goes is closed.
    tabs: Vec<ShelfTab>,
    active: usize,
    ready: bool,
    dirty: bool,
    size: (u32, u32),
    pointer: (f32, f32),
    modifiers: Modifiers,
    /// The key being handled is a held key's repeat: what opens or closes a tab or a window
    /// happens once for each press, as SpatiQuill's does.
    repeat: bool,
    side: List,
    overlay: Overlay,
    trouble: Option<(String, Instant)>,
    note: Option<(String, Instant)>,
    last_click: Option<(Instant, usize)>,
    /// What the tab in front is filtered by, shown and typed into: the tab's own words
    /// (`ShelfTab::filter`), each tab keeping its own (`filter_follows`).
    filter_field: Field,
    filtering: bool,
    /// The tab whose words the filter field shows.
    filter_of: Option<u64>,
    up: Button,
    backward: Button,
    forward: Button,
    view_button: Button,
    /// "Empty", over the trash.
    empty_button: Button,
    /// The tabs along the top; one pressed on is held by it, to be dragged along it or off it
    /// (the SDK's, as SpatiQuill's).
    bar: TabBar,
    trail: Vec<(Rect, Place)>,
    content: Rect,
    typed: (String, Instant),
    press: Option<hand::Press>,
    drag: Option<hand::Drag>,
    band: Option<hand::Band>,
    renaming: Option<hand::Renaming>,
    /// A rename to start, of this thing (in `items`), at this time: after a click on its name.
    rename_due: Option<(Instant, usize)>,
    /// Where the last menu opened: where the one it leads to opens.
    menu_at: (f32, f32),
    /// Something dragged here from elsewhere in the room -- another application, or another
    /// of SpatiShelf's windows.
    incoming: Option<hand::Incoming>,
    /// While a menu's entry is acted on: what the menu was opened for (see `chosen`).
    pinned: Option<Vec<Place>>,
    /// "Open with"'s menu: the kind of thing it is for, and how that is said; and whether the
    /// application chosen next is to open that kind always.
    open_kind: Option<(String, String)>,
    always_next: bool,
}

impl Win {
    fn new(window: WindowId, opened: u64, tabs: Vec<ShelfTab>) -> Win {
        let mut side = List::default();
        side.focused = false;
        // Its cursor marks the place being looked at: the wheel turns the list, not the mark.
        side.roams = true;
        let mut bar = TabBar::default();
        bar.keep_last = true;
        Win {
            window,
            opened,
            tabs,
            active: 0,
            ready: false,
            dirty: true,
            size: WINDOW,
            pointer: (0.0, 0.0),
            modifiers: Modifiers::default(),
            repeat: false,
            side,
            overlay: Overlay::None,
            trouble: None,
            note: None,
            last_click: None,
            filter_field: Field::default(),
            filtering: false,
            filter_of: None,
            up: Button::default(),
            backward: Button::default(),
            forward: Button::default(),
            view_button: Button::default(),
            empty_button: Button::default(),
            bar,
            trail: Vec::new(),
            content: Rect::default(),
            typed: (String::new(), Instant::now()),
            press: None,
            drag: None,
            band: None,
            renaming: None,
            rename_due: None,
            menu_at: (0.0, 0.0),
            incoming: None,
            pinned: None,
            open_kind: None,
            always_next: false,
        }
    }

    /// Whether a tab may not come into it or leave it now: something is open over it that
    /// acts on the tab in front or waits for an answer -- a question, a name being asked for,
    /// a pane, the add-remote screen -- or files are being dragged from it, whose targets are
    /// its tabs by their places. What is open is seen to first; then the tab can go. A menu is
    /// no reason: it is closed, as a click anywhere else closes it (`take_tab`, `put_tab`).
    fn busy(&self) -> bool {
        !matches!(self.overlay, Overlay::None | Overlay::Menu { .. }) || self.drag.is_some()
    }

    /// Where the tab numbered `tab` is on its bar, if it is in this window.
    fn place_of_tab(&self, tab: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == tab)
    }

    /// The tab numbered `tab` taken out of this window, to go to another. The tab in front
    /// stays in front, or, if it is the one going, the one after it comes (the one before, if
    /// it was the last); what was being done in the window with the tab in front -- a press, a
    /// band, a rename about to start, a name being found by typing -- is let go of. A name
    /// being typed over in the tab going goes too: the field is this window's.
    fn take_tab(&mut self, tab: u64) -> Option<ShelfTab> {
        let at = self.place_of_tab(tab)?;
        let taken = self.tabs.remove(at);
        if at < self.active {
            self.active -= 1;
        } else if at == self.active {
            self.press = None;
            self.band = None;
            self.rename_due = None;
            self.typed.0.clear();
        }
        self.active = self.active.min(self.tabs.len().saturating_sub(1));
        if self.renaming.as_ref().is_some_and(|r| r.tab == tab) {
            self.renaming = None;
        }
        if matches!(self.overlay, Overlay::Menu { .. }) {
            self.overlay = Overlay::None;
        }
        self.bar.forget(tab);
        self.dirty = true;
        Some(taken)
    }

    /// The filter field shows what the tab in front is filtered by; only while it is typed into
    /// does the tab take its words from it. A tab come in front -- arrived from another window,
    /// chosen on the bar or with Control-Tab, the one after a tab that went -- brings its own
    /// words, the field not typed into: it kept those typed for the tab before, and the keys, and
    /// what was typed next filtered the tab come in front by them. A folder gone to has none
    /// (`ShelfTab::go`), and the field, not typed into, shows none. Called before what the field
    /// shows is used: for each event of the window, and before its picture.
    fn filter_follows(&mut self) {
        let Some(front) = self.tabs.get(self.active) else { return };
        let (id, words) = (front.id, &front.filter);
        if self.filter_of != Some(id) {
            self.filter_of = Some(id);
            self.filtering = false;
            self.filter_field.focused = false;
        } else if self.filtering || self.filter_field.text == *words {
            return;
        }
        let words = words.clone();
        self.filter_field.set(words);
        self.dirty = true;
    }

    /// A tab from another window put on this one's bar at `place` (the end if none), in front.
    fn put_tab(&mut self, tab: ShelfTab, place: Option<usize>) {
        let at = place.unwrap_or(self.tabs.len()).min(self.tabs.len());
        self.tabs.insert(at, tab);
        self.active = at;
        // The tab in front has changed under what was going on with the one before.
        self.press = None;
        self.band = None;
        self.rename_due = None;
        self.typed.0.clear();
        if matches!(self.overlay, Overlay::Menu { .. }) {
            self.overlay = Overlay::None;
        }
        self.dirty = true;
    }
}

/// SpatiShelf: every window of it in this room, and what they share.
///
/// **The window in hand.** Its methods act on one window, `win`: the window an event is for,
/// a tab is heard in, a picture is drawn of, an answer is for, is brought in hand first
/// ([`Shelf::bring`]), and the others wait in `others`. So the code of a window reads as it did
/// when SpatiShelf had only one, and what goes between windows -- a tab moved, a window
/// closed -- says which it acts on.
struct Shelf {
    /// Taken out while a picture is drawn, which borrows everything else.
    app: Option<App>,
    painter: Option<Painter>,
    win: Win,
    others: Vec<Win>,
    /// The next window's place in the order they are opened.
    next_window: u64,
    /// The next tab's number: tabs are numbered once, and keep their numbers wherever they go.
    next_tab: u64,
    /// A tab let go of off its window, while it is seen whether the pointer comes into
    /// another of SpatiShelf's windows, which takes it; if none does, it is a window of its own.
    in_flight: Option<TabFlight>,
    /// Where later starts of SpatiShelf in this room ask for a window here.
    listener: Option<instance::Listener>,
    view: View,
    hidden: bool,
    storage: Option<Storage>,
    remotes: Vec<Remote>,
    jobs: Sender<Job>,
    /// Where a job on a thread of its own answers (`long_job`): to `done`, as the worker's do.
    answer: Sender<Done>,
    done: Receiver<Done>,
    /// Wakes the loop when an answer is sent to `done` from a thread of its own (`long_job`); the
    /// worker's own answers wake it likewise. None in tests, which have no room.
    waker: Option<spatiand_app::Waker>,
    side_rows: Vec<SideRow>,
    /// Files copied or cut, for pasting in another folder, tab or window.
    clipboard: Option<(Vec<Place>, bool)>,
    next_op: u64,
    /// What the folders' things are in order by, and whether the other way round.
    sort: (SortBy, bool),
    /// Folders of this program's own that files let go of here were written to on their way
    /// (`save_dropped`): removed once empty.
    dropped: Vec<std::path::PathBuf>,
    /// What "Open with" knows and remembers (`opening.rs`), and what it is to open once it has
    /// been fetched: by the fetch's number, whichever window its tab is in by then.
    opening: opening::Opening,
    /// Quitting was asked for and agreed to, or the last window closed: the loop ends.
    quitting: bool,
    /// The pictures of tabs that have been closed, let go of on the GPU when a window is next
    /// drawn: every window's are in one GL context, and a texture is only a number, which
    /// going with its tab did not give back.
    forgotten: Vec<Texture>,
}

/// "a copy" as a sentence begins it.
fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|c| c.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
}

#[derive(Clone)]
enum SideRow {
    Heading,
    Go(Place),
    AddRemote,
    Import,
    Network,
}

/// Something wanted done off the windows' thread -- of the storage service, mostly -- and its
/// answer.
type Job = Box<dyn FnOnce() -> Done + Send>;

/// The worker every window's quick jobs are done on, one after another: the kinds of remote,
/// the remotes listed, an import, one forgotten, the Trash counted, applications' pictures for
/// "Open with". Where it sends its answers, for a job on a thread of its own to send its answer
/// too (`Shelf::long_job`); and where they come. Each answer sent wakes the loop (`wake`), which
/// sleeps until something happens rather than looking at `done` four times a second.
fn worker(wake: impl Fn() + Send + 'static) -> (Sender<Job>, Sender<Done>, Receiver<Done>) {
    let (jobs, queue) = channel::<Job>();
    let (done, answers) = channel();
    let answer = done.clone();
    std::thread::spawn(move || {
        for job in queue {
            let sent = done.send(job());
            wake();
            if sent.is_err() {
                return;
            }
        }
    });
    (jobs, answer, answers)
}

/// A program of Spatiand's own, beside this one.
fn own_program(name: &str) -> Option<PathBuf> {
    let file = if cfg!(target_os = "android") { format!("lib{name}.so") } else { name.to_string() };
    let mut dirs = Vec::new();
    if let Some(d) = std::env::var_os("SPATIAND_APPS_DIR") {
        dirs.push(PathBuf::from(d));
    }
    if let Some(d) = std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from)) {
        dirs.push(d);
    }
    dirs.into_iter().map(|d| d.join(&file)).find(|p| p.is_file())
}

/// Start one of Spatiand's own applications -- `command`, its program and what it is to open --
/// through the room (`App::open_own`), as the launcher starts it: the room's own, not SpatiShelf's
/// child. Started here, it had SpatiShelf's environment, and on the Deck that names the sink
/// SpatiShelf's sound goes to (`PIPEWIRE_PROPS`, `PULSE_SINK`): a film opened from SpatiShelf
/// played into SpatiShelf's sink, its window found that sink by it, and it ended when SpatiShelf
/// did. Only a room too old to be asked, or a name that is not text, has it started here, and
/// then without SpatiShelf's sink named.
fn start_own(room: &mut spatiand_app::App, program: &str, mut command: Command) -> Result<(), String> {
    let args: Option<Vec<String>> = command.get_args().map(|a| a.to_str().map(str::to_string)).collect();
    if let Some(args) = args {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        match room.open_own(program, &args) {
            Ok(()) => return Ok(()),
            Err(why) => log::info!("the room did not start {program} ({why}); it is started here"),
        }
    }
    for routing in ROUTING {
        command.env_remove(routing);
    }
    detached(command)
}

/// What says which of the room's sinks a program's sound goes to, on the Deck: the room puts it in
/// the environment of what it starts (`spatiand_audio::server::ROUTING_ENV`, `PULSE_ROUTING_ENV`).
const ROUTING: [&str; 2] = ["PIPEWIRE_PROPS", "PULSE_SINK"];

/// Start `command` on its own, its output into the apps' log as the room's launcher sends what
/// it starts (`spatiand_platform::launch::open_app_log`): sent to /dev/null, an application
/// started from SpatiShelf that crashed left no trace anywhere.
fn detached(mut command: Command) -> Result<(), String> {
    let program = std::path::Path::new(command.get_program()).file_name().map_or_else(|| "a program".to_string(), |n| n.to_string_lossy().into_owned());
    let log = spatiand_platform::launch::open_app_log(&program).and_then(|out| out.try_clone().ok().map(|err| (out, err)));
    match log {
        Some((out, err)) => command.stdout(out).stderr(err),
        None => command.stdout(Stdio::null()).stderr(Stdio::null()),
    };
    spawn_detached(command)
}

/// Start `command` on its own with its output thrown away: for a command that carries a
/// password in what it is given (the storage service's token, mounting the remotes' network
/// folder), whose complaints may repeat it, and which is not to be written to a log.
fn detached_unlogged(mut command: Command) -> Result<(), String> {
    command.stdout(Stdio::null()).stderr(Stdio::null());
    spawn_detached(command)
}

/// [`detached_unlogged`], with `words` said on its standard input.
fn told_unlogged(mut command: Command, words: String) -> Result<(), String> {
    command.stdout(Stdio::null()).stderr(Stdio::null());
    spawn_told(command, Some(words))
}

fn spawn_detached(command: Command) -> Result<(), String> {
    spawn_told(command, None)
}

fn spawn_told(mut command: Command, words: Option<String>) -> Result<(), String> {
    command.stdin(if words.is_some() { Stdio::piped() } else { Stdio::null() });
    use std::os::unix::process::CommandExt;
    command.process_group(0);
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    // Waited for when it ends, so that it is not left a zombie for as long as SpatiShelf runs.
    std::thread::spawn(move || {
        if let (Some(words), Some(mut to)) = (words, child.stdin.take()) {
            let _ = std::io::Write::write_all(&mut to, words.as_bytes());
        }
        let _ = child.wait();
    });
    Ok(())
}

impl Shelf {
    fn app(&mut self) -> &mut App {
        self.app.as_mut().expect("the app")
    }

    fn tab(&mut self) -> &mut ShelfTab {
        &mut self.win.tabs[self.win.active]
    }

    // --- windows ------------------------------------------------------------------------

    /// Bring window `id` in hand (`win`), the one in hand going among the others. Whether it
    /// is one of SpatiShelf's.
    fn bring(&mut self, id: WindowId) -> bool {
        if self.win.window == id {
            return true;
        }
        let Some(at) = self.others.iter().position(|w| w.window == id) else { return false };
        std::mem::swap(&mut self.win, &mut self.others[at]);
        true
    }

    /// Every window, the one in hand first.
    fn wins(&self) -> impl Iterator<Item = &Win> {
        std::iter::once(&self.win).chain(self.others.iter())
    }

    fn wins_mut(&mut self) -> impl Iterator<Item = &mut Win> {
        std::iter::once(&mut self.win).chain(self.others.iter_mut())
    }

    /// Every window, in the order they were opened.
    fn window_ids(&self) -> Vec<WindowId> {
        let mut all: Vec<(u64, WindowId)> = self.wins().map(|w| (w.opened, w.window)).collect();
        all.sort_by_key(|&(opened, _)| opened);
        all.into_iter().map(|(_, id)| id).collect()
    }

    /// Every tab of every window.
    fn every_tab(&mut self) -> impl Iterator<Item = &mut ShelfTab> {
        self.wins_mut().flat_map(|w| w.tabs.iter_mut())
    }

    /// The window the tab numbered `tab` is in, if it is anywhere.
    fn window_of(&self, tab: u64) -> Option<WindowId> {
        self.wins().find(|w| w.place_of_tab(tab).is_some()).map(|w| w.window)
    }

    fn win_ref(&self, id: WindowId) -> Option<&Win> {
        self.wins().find(|w| w.window == id)
    }

    /// The next tab's number.
    fn number_tab(&mut self) -> u64 {
        self.next_tab += 1;
        self.next_tab
    }

    /// A window opened in the room with these tabs, the first in front.
    fn open_window(&mut self, tabs: Vec<ShelfTab>) -> WindowId {
        let window = self.app().open("SpatiShelf", WINDOW);
        self.adopt_window(window, tabs);
        window
    }

    /// A window the room has opened, with these tabs, kept among the others.
    fn adopt_window(&mut self, window: WindowId, tabs: Vec<ShelfTab>) {
        let opened = self.next_window;
        self.next_window += 1;
        self.others.push(Win::new(window, opened, tabs));
    }

    /// A new window showing `place` in a tab of its own: Command-N, or a later start of
    /// SpatiShelf. Said in the window in hand if its tab would not start.
    fn new_window(&mut self, place: Place) {
        let id = self.number_tab();
        match ShelfTab::spawn(id, place) {
            Ok(tab) => {
                self.app().watch(tab.stdout.as_raw_fd());
                self.open_window(vec![tab]);
            }
            Err(e) => self.fail(e),
        }
    }

    /// Move the tab numbered `tab` from the window it is in to the window `to`, at `place` on
    /// its bar (the end if none), in front there. Its process goes with it untouched: what it
    /// lists, what is chosen in it, how far it is scrolled, a copy or a fetch it is doing. Not
    /// into the window it is in (it would be there twice), not out of or into a window that is
    /// busy (`Win::busy`), not a tab that is no more. A window left with no tab is closed.
    /// Whether it moved. The window in hand is `to` afterwards.
    fn move_tab(&mut self, tab: u64, to: WindowId, place: Option<usize>) -> bool {
        let Some(from) = self.window_of(tab) else { return false };
        if from == to || self.win_ref(to).is_none_or(Win::busy) || self.win_ref(from).is_some_and(Win::busy) {
            return false;
        }
        self.bring(from);
        let Some(moving) = self.win.take_tab(tab) else { return false };
        let emptied = self.win.tabs.is_empty();
        self.bring(to);
        // A name being typed over here is ended as a click elsewhere ends it, the name typed
        // taken: its tab is in front no longer, and the keys went on into a field no longer drawn
        // -- the next Enter renamed a file in a tab not on show.
        self.finish_rename();
        self.win.put_tab(moving, place);
        if emptied {
            self.close_window(from);
        }
        log::info!("tab {tab} moved to another window");
        true
    }

    /// The tab numbered `tab` out of its window into a window of its own -- not the only tab
    /// of its window, which is a window of its own already, nor out of a busy one. Whether it
    /// went.
    fn tab_to_new_window(&mut self, tab: u64) -> bool {
        let Some(from) = self.window_of(tab) else { return false };
        if self.win_ref(from).is_none_or(|w| w.busy() || w.tabs.len() <= 1) {
            return false;
        }
        self.bring(from);
        let Some(moving) = self.win.take_tab(tab) else { return false };
        self.open_window(vec![moving]);
        log::info!("tab {tab} is a window of its own");
        true
    }

    /// Command-M, as SpatiQuill's: the tab in front to the next of SpatiShelf's windows, or,
    /// with no other, into a window of its own.
    fn tab_away(&mut self) {
        let tab = self.tab().id;
        let here = self.win.window;
        let all = self.window_ids();
        let next = all.iter().position(|&w| w == here).map(|at| all[(at + 1) % all.len()]).filter(|&w| w != here);
        let moved = match next {
            Some(next) => self.move_tab(tab, next, None),
            None => self.tab_to_new_window(tab),
        };
        if !moved && self.win.window == here && self.win.drag.is_some() {
            self.say("Files are being dragged here: the tab stays until they are let go of.");
        }
    }

    /// The pointer moved while a tab is held on the bar: along it, the tab goes where the
    /// pointer is.
    fn tab_dragged(&mut self, x: f32, y: f32) {
        if let Some((tab, to)) = self.win.bar.drag(x, y) {
            if let Some(at) = TabBar::reorder(&mut self.win.tabs, |t| t.id, tab, to) {
                self.win.active = at;
            }
        }
    }

    /// The tab held on the bar let go of: torn off, it leaves the window -- onto another window
    /// if the pointer comes into one straight after, else into one of its own (`flight`). The
    /// only tab of the only window has nowhere to go.
    fn tab_let_go(&mut self) {
        let Some(tab) = self.win.bar.let_go() else { return };
        if self.win.tabs.len() == 1 && self.others.is_empty() {
            return;
        }
        self.in_flight = Some(TabFlight::new(tab, self.win.window));
    }

    /// A tab let go of off its window that no window took in time: a window of its own --
    /// unless it was the only tab of its window, which stays as it is.
    fn flight(&mut self) {
        let Some(flight) = self.in_flight.filter(TabFlight::unclaimed) else { return };
        self.in_flight = None;
        self.tab_to_new_window(flight.tab);
    }

    /// Windows asked for by later starts of SpatiShelf in this room, each at its place.
    fn later_starts(&mut self) {
        let asked = self.listener.as_ref().map(instance::Listener::asked).unwrap_or_default();
        for place in asked {
            let place = place.map(|p| asked_place(&p)).unwrap_or_else(home_place);
            log::info!("another start of SpatiShelf: a window at {}", place.text());
            self.new_window(place);
        }
    }

    /// Close window `id` and every tab in it, without asking. The last window closed,
    /// SpatiShelf ends (its tabs are ended as it does).
    fn close_window(&mut self, id: WindowId) {
        let closed = if self.win.window == id {
            if self.others.is_empty() {
                self.quitting = true;
                return;
            }
            let next = self.others.remove(0);
            std::mem::replace(&mut self.win, next)
        } else {
            let Some(at) = self.others.iter().position(|w| w.window == id) else { return };
            self.others.remove(at)
        };
        for mut tab in closed.tabs {
            if self.in_flight.is_some_and(|f| f.tab == tab.id) {
                self.in_flight = None;
            }
            if let Some(app) = self.app.as_mut() {
                app.unwatch(tab.stdout.as_raw_fd());
            }
            tab.end();
            self.forgotten.extend(tab.pictures.drain().map(|(_, t)| t).chain(tab.stale.drain(..)));
        }
        if let Some(app) = self.app.as_mut() {
            app.close(id);
        }
    }

    /// The window in hand closed -- the room's close, or Command-W on its last tab -- with its
    /// tabs, after asking when something is being done in one. The last window is SpatiShelf:
    /// it quits as it always has, asking likewise. `false` when SpatiShelf is to end.
    fn ask_close_window(&mut self) -> bool {
        if self.others.is_empty() {
            return self.ask_quit();
        }
        let tabs: Vec<&ShelfTab> = self.win.tabs.iter().collect();
        match Self::unfinished_in(&tabs) {
            Some(what) => {
                let text = format!("Close this window? {what} still going in it, and closing the window stops it part way.");
                self.win.overlay = Overlay::Confirm { confirm: Confirm::careful(text, "Close", "Cancel"), action: Action::CloseWindow };
            }
            None => {
                let id = self.win.window;
                self.close_window(id);
            }
        }
        true
    }

    /// A tab dropped on the window in hand that could not come into it: why, in its foot.
    fn stays(&mut self, tab: u64) {
        let from = self.window_of(tab);
        if self.win.busy() {
            self.say("The tab stays in its window until what is open here is closed.");
        } else if from.and_then(|w| self.win_ref(w)).is_some_and(Win::busy) {
            self.say("The tab stays in its window until what is open there is closed.");
        }
    }

    /// A drag of files one of the windows started is over: taken where it went, and moved there
    /// rather than copied, or not taken at all.
    fn drag_ended(&mut self, taken: bool, moved: bool) {
        for win in self.wins_mut() {
            if win.drag.take().is_some() {
                win.press = None;
            }
            win.dirty = true;
        }
        // Moved by whichever window took it: what was here is listed again.
        if taken && moved {
            for tab in self.every_tab() {
                tab.tell(&ToTab::Refresh);
            }
        }
    }

    /// What an action acts on: what a menu was opened for while one of its entries is acted
    /// on, else what is chosen in the tab in front now.
    fn chosen(&mut self) -> Vec<Place> {
        match &self.win.pinned {
            Some(places) => places.clone(),
            None => self.tab().chosen(),
        }
    }

    fn connect(&mut self) {
        self.jobs.send(Box::new(|| Done::Connected(Storage::connect()))).ok();
    }

    fn refresh_remotes(&mut self) {
        if let Some(storage) = self.storage.clone() {
            self.jobs.send(Box::new(move || Done::Remotes(storage.remotes()))).ok();
        }
    }

    fn rebuild_side(&mut self) {
        let mut rows = vec![(Row::heading("PLACES"), SideRow::Heading)];
        for (name, place) in places() {
            let icon = match name.as_str() {
                "Home" | "Phone" => Icon::Home,
                "Desktop" => Icon::Desktop,
                "Documents" => Icon::Document,
                "Downloads" => Icon::Download,
                "Pictures" | "Camera" => Icon::Picture,
                "Films" => Icon::Film,
                "Music" => Icon::Music,
                "Trash" => Icon::Trash,
                _ => Icon::Drive,
            };
            rows.push((Row::new(name).icon(icon), SideRow::Go(place)));
        }
        rows.push((Row::heading("REMOTES"), SideRow::Heading));
        for remote in &self.remotes {
            // The kind is said in the foot when it is open; here there is room for the name.
            let icon = match remote.kind.as_str() {
                "sftp" | "smb" | "ftp" | "webdav" | "http" => Icon::Server,
                "alias" | "local" => Icon::Folder,
                _ => Icon::Cloud,
            };
            rows.push((Row::new(remote.name.clone()).icon(icon), SideRow::Go(Place::Remote(remote.name.clone(), String::new()))));
        }
        rows.push((Row::new("Add remote").icon(Icon::Plus), SideRow::AddRemote));
        if spatiand_storage::own_rclone_config().is_some() {
            rows.push((Row::new("Import remotes").icon(Icon::Import), SideRow::Import));
        }
        rows.push((Row::new("Other apps").icon(Icon::Link), SideRow::Network));
        self.side_rows = rows.iter().map(|(_, r)| r.clone()).collect();
        SIDE_LABELS.with(|l| *l.borrow_mut() = rows.into_iter().map(|(r, _)| r).collect());
    }

    fn new_tab(&mut self, place: Place) {
        let id = self.number_tab();
        match ShelfTab::spawn(id, place) {
            Ok(tab) => {
                self.app().watch(tab.stdout.as_raw_fd());
                self.win.tabs.insert((self.win.active + 1).min(self.win.tabs.len()), tab);
                self.win.active = (self.win.active + 1).min(self.win.tabs.len() - 1);
            }
            Err(e) => self.fail(e),
        }
    }

    /// What is being done in these tabs that closing them would stop part way, as a sentence
    /// begins: "A copy is", "A copy and a move are", "3 things are".
    fn unfinished_in(tabs: &[&ShelfTab]) -> Option<String> {
        let mut words: Vec<&str> = tabs.iter().flat_map(|t| t.unfinished.values().copied()).collect();
        let count = words.len();
        words.sort();
        words.dedup();
        let said = match (count, words.as_slice()) {
            (0, _) => return None,
            (1, [one]) => format!("{one} is"),
            (2, [a, b]) => format!("{a} and {b} are"),
            (n, _) => format!("{n} things are"),
        };
        Some(capital(&said))
    }

    /// Close the tab at `at` -- the last one closes the window, and the last window is
    /// SpatiShelf -- asking first when something is being done in it.
    fn ask_close_tab(&mut self, at: usize) {
        if at >= self.win.tabs.len() {
            return;
        }
        if self.win.tabs.len() <= 1 {
            if !self.ask_close_window() {
                self.quitting = true;
            }
            return;
        }
        match Self::unfinished_in(&[&self.win.tabs[at]]) {
            Some(what) => {
                let text = format!("Close this tab? {what} still going in it, and closing the tab stops it part way.");
                let id = self.win.tabs[at].id;
                self.win.overlay = Overlay::Confirm { confirm: Confirm::careful(text, "Close", "Cancel"), action: Action::CloseTab(id) };
            }
            None => self.close_tab(at),
        }
    }

    /// Command-Q, Control-Q, the last window closed: SpatiShelf ends with all its windows and
    /// tabs -- after asking, when a copy or a move is still going in any. `true` while it asks.
    fn ask_quit(&mut self) -> bool {
        if matches!(self.win.overlay, Overlay::Confirm { action: Action::Quit, .. }) {
            return true;
        }
        let tabs: Vec<&ShelfTab> = self.wins().flat_map(|w| w.tabs.iter()).collect();
        let Some(what) = Self::unfinished_in(&tabs) else { return false };
        let text = format!("Quit SpatiShelf? {what} still going, and quitting stops it part way.");
        log::info!("asking before quitting: {what} still going");
        self.win.overlay = Overlay::Confirm { confirm: Confirm::careful(text, "Quit", "Cancel"), action: Action::Quit };
        true
    }

    fn close_tab(&mut self, at: usize) {
        if self.win.tabs.len() <= 1 || at >= self.win.tabs.len() {
            return;
        }
        let mut tab = self.win.tabs.remove(at);
        self.app().unwatch(tab.stdout.as_raw_fd());
        tab.end();
        self.forgotten.extend(tab.pictures.drain().map(|(_, t)| t).chain(tab.stale.drain(..)));
        // The tab in front stays in front: one closed before it moves it one along. A name
        // being typed over in the tab closed goes; in another, it stays with its tab.
        if at < self.win.active {
            self.win.active -= 1;
        } else if at == self.win.active {
            // A rename due in it is of a thing in it.
            self.win.rename_due = None;
        }
        self.win.active = self.win.active.min(self.win.tabs.len() - 1);
        if self.win.renaming.as_ref().is_some_and(|r| r.tab == tab.id) {
            self.win.renaming = None;
        }
        // Held by the pointer, or on its way to another window: it is going nowhere now.
        self.win.bar.forget(tab.id);
        if self.in_flight.is_some_and(|f| f.tab == tab.id) {
            self.in_flight = None;
        }
    }

    fn fail(&mut self, what: impl Into<String>) {
        let what = what.into();
        log::warn!("{what}");
        self.win.trouble = Some((what, Instant::now()));
    }

    fn say(&mut self, what: impl Into<String>) {
        self.win.note = Some((what.into(), Instant::now()));
    }

    fn hear(&mut self) {
        let (hidden, sort, nested) = (self.hidden, self.sort, self.view == View::List);
        let mut finished = Vec::new();
        let mut listed = Vec::new();
        // Whether any tab said anything: only then is the window drawn again. It was drawn again
        // at every round of the loop, which woke four times a second for nothing.
        let mut heard = false;
        for tab in self.win.tabs.iter_mut() {
            if tab.crashed.is_some() {
                continue;
            }
            let mut buffer = [0u8; 65536];
            let mut gone = false;
            loop {
                match tab.stdout.read(&mut buffer) {
                    Ok(0) => {
                        gone = true;
                        heard = true;
                        break;
                    }
                    Ok(n) => {
                        heard = true;
                        tab.gather.push(&buffer[..n]);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => {
                        gone = true;
                        heard = true;
                        break;
                    }
                }
            }
            while let Some(m) = tab.gather.next() {
                match m {
                    FromTab::Listed { place, items, free } if place == tab.place => {
                        // Listed again where it was (after something was done, asked, or a
                        // change seen): what is chosen, the cursor and the scroll stay, and so
                        // does what is open. Come to: from the top, or the folder come out of.
                        let again = matches!(tab.state, State::Ready);
                        // Pictures of what has not changed stay with it, wherever it now is in
                        // the listing: a folder that changes while on show does not flicker.
                        let kept = if again { keep_pictures(&tab.top, &items, &mut tab.pictures, &mut tab.asked) } else { Default::default() };
                        for (_, t) in tab.pictures.drain() {
                            tab.stale.push(t);
                        }
                        tab.pictures = kept.0;
                        tab.asked = kept.1;
                        tab.arrived.clear();
                        if !again {
                            tab.selected.clear();
                            tab.shown.clear();
                        }
                        tab.top = items;
                        tab.free = free;
                        tab.polled = Instant::now();
                        tab.refilter(hidden, sort, nested);
                        // What is open is listed again too: a move shows at both ends.
                        for open in tab.tree.known() {
                            tab.tree.asked(open.clone());
                            tab.tell(&ToTab::List(open));
                        }
                        listed.push(tab.id);
                        let land = tab.land_on.take();
                        if !again || land.is_some() {
                            tab.cursor = land.and_then(|name| tab.shown.iter().position(|&i| tab.entries[i].depth == 0 && tab.entries[i].note.is_none() && tab.items[i].name == name)).unwrap_or(if again { tab.cursor } else { 0 });
                            tab.anchor = tab.cursor;
                        }
                        if !again {
                            tab.scroll = f32::NAN;
                        }
                        tab.state = State::Ready;
                    }
                    FromTab::Contents { place, items } => {
                        if tab.tree.arrived(&place, items) {
                            tab.refilter(hidden, sort, nested);
                            // A name being typed over in an opened folder may have gone with it.
                            listed.push(tab.id);
                        }
                    }
                    // Changed from anywhere: listed again, the folder on show or one opened in it.
                    FromTab::Changed(place) => {
                        if place == tab.place {
                            tab.tell(&ToTab::Refresh);
                        } else if tab.tree.listings.contains_key(&place) {
                            tab.tree.asked(place.clone());
                            tab.tell(&ToTab::List(place));
                        }
                    }
                    FromTab::Failed { place, error } if place == tab.place => tab.state = State::Failed(error),
                    FromTab::Picture { place, index, width, height, rgba } if tab.place_of(index).as_ref() == Some(&place) => tab.arrived.push((index, width, height, rgba)),
                    FromTab::Progress { id, done, total, what } => {
                        tab.doing.insert(id, (what, done, total));
                    }
                    FromTab::Done { id, error } => {
                        // Only one that is empty goes: what was in it has been moved.
                        self.dropped.retain(|folder| std::fs::remove_dir(folder).is_err() && folder.exists());
                        tab.doing.remove(&id);
                        tab.unfinished.remove(&id);
                        finished.push((id, error));
                    }
                    _ => {}
                }
            }
            if gone {
                use std::os::unix::process::ExitStatusExt;
                let why = match tab.child.wait() {
                    Ok(s) => match s.signal() {
                        Some(sig) => format!("The tab's process was stopped by signal {sig}."),
                        None => format!("The tab's process ended unexpectedly (status {}).", s.code().unwrap_or(-1)),
                    },
                    Err(e) => e.to_string(),
                };
                tab.crashed = Some(why);
                // Whatever it was doing went with it.
                tab.unfinished.clear();
                // Nothing more comes from it: its end of the pipe, watched, woke SpatiShelf at once
                // for ever after, and the loop spun a core for as long as the tab was there.
                if let Some(app) = self.app.as_mut() {
                    app.unwatch(tab.stdout.as_raw_fd());
                }
            }
        }
        for t in listed {
            self.relisted(t);
        }
        for (id, error) in finished {
            if let Some(e) = &error {
                self.fail(e.clone());
            }
            // A file fetched for an application: opened with it, and nothing else changed.
            if self.fetched(id, error.as_deref()) {
                continue;
            }
            // Whatever was done, every tab showing the places it touched is listed again, in
            // every window: the simplest true thing, and listing is cheap next to copying. (A
            // change made here is seen by the watching too; this is the remote's only way, and
            // the quickest.)
            for tab in self.every_tab() {
                tab.tell(&ToTab::Refresh);
            }
        }
        if heard {
            self.win.dirty = true;
        }
    }

    fn answers(&mut self) {
        while let Ok(done) = self.done.try_recv() {
            // A remote made or brought in is listed in every window's side, whether or not the
            // window that asked is still there to hear the rest.
            if matches!(done, Done::Configured { .. } | Done::Imported(..)) {
                self.refresh_remotes();
            }
            // An answer to one window, in that window; one closed meanwhile has no one to hear it.
            let window = match &done {
                Done::Providers(w, ..) | Done::Configured { window: w, .. } | Done::Imported(w, _) | Done::TrashCounted(w, ..) => Some(*w),
                Done::Connected(_) | Done::Remotes(_) | Done::AppPicture(..) => None,
            };
            if window.is_some_and(|w| !self.bring(w)) {
                continue;
            }
            self.wins_mut().for_each(|w| w.dirty = true);
            match done {
                Done::Connected(Ok(storage)) => {
                    self.storage = Some(storage);
                    self.refresh_remotes();
                }
                Done::Connected(Err(e)) => log::warn!("no storage service: {e}"),
                Done::Remotes(Ok(remotes)) => {
                    self.remotes = remotes;
                    self.rebuild_side();
                }
                // Every window's side list is wanting it.
                Done::Remotes(Err(e)) => {
                    log::warn!("{e}");
                    let now = Instant::now();
                    self.wins_mut().for_each(|w| w.trouble = Some((e.clone(), now)));
                }
                Done::Providers(_, screen, result) => {
                    if let Some(s) = self.setup_screen(screen) {
                        match result {
                            Ok(p) => s.loaded(p),
                            Err(e) => {
                                s.trouble = Some(e);
                            }
                        }
                    }
                }
                Done::Configured { screen, call, name, result, .. } => self.configured(screen, call, name, result),
                Done::Imported(_, Ok(names)) => {
                    if names.is_empty() {
                        self.say("Those remotes are here already.");
                    } else {
                        self.say(format!("Brought in {}.", names.join(", ")));
                    }
                }
                Done::Imported(_, Err(e)) => self.fail(e),
                Done::AppPicture(id, pixels) => self.opening.arrived.push((id, pixels)),
                // Only if nothing else has come up meanwhile.
                Done::TrashCounted(_, count, size) if matches!(self.win.overlay, Overlay::None) => self.ask_empty(count, size),
                Done::TrashCounted(..) => {}
            }
        }
    }

    /// The add-remote screen numbered `screen`, if it is the one open over the window in hand.
    fn setup_screen(&mut self, screen: u64) -> Option<&mut Setup> {
        match &mut self.win.overlay {
            Overlay::Setup(s) if s.serial == screen => Some(s),
            _ => None,
        }
    }

    /// What rclone said of the remote `name`, set up from the add-remote screen numbered `screen`
    /// in the window in hand. Told to that screen if it is still open -- its question asked
    /// there, its refusal said there; made, the screen closes and the tab goes to the remote. A
    /// screen closed meanwhile (Escape while it connects), or another opened since, is not
    /// touched, nor is whatever else is open, nor the tab: the remote made is said to be ready,
    /// by its own name. (The screen open was closed, and its name or none said: "<the other
    /// remote typed> is ready.", " is ready.")
    ///
    /// An attempt called off (Cancel while it waited) is no one's: its screen is at its form,
    /// or at another attempt since, and is not touched.
    fn configured(&mut self, screen: u64, call: spatiand_storage::Call, name: String, result: Result<Option<(String, setup::Question)>, String>) {
        if call.is_off() {
            log::info!("{name}: an attempt called off has ended ({})", if result.is_ok() { "done before it was" } else { "ended" });
            return;
        }
        if let Some(s) = self.setup_screen(screen) {
            if s.call.as_ref().is_some_and(|c| c.is(&call)) {
                s.call = None;
            }
        }
        let open = self.setup_screen(screen).is_some();
        match result {
            Ok(None) => {
                self.say(format!("{name} is ready."));
                if open {
                    self.win.overlay = Overlay::None;
                    self.tab().go(Place::Remote(name, String::new()), true);
                }
            }
            Ok(Some((state, question))) => {
                if let Some(s) = self.setup_screen(screen) {
                    s.asked(state, question);
                }
            }
            Err(e) => match self.setup_screen(screen) {
                Some(s) => {
                    s.trouble = Some(e);
                    s.step = setup::Step::Form;
                }
                None => log::info!("{name} was not set up, and its add-remote screen is closed"),
            },
        }
    }

    fn act(&mut self, action: Action) {
        let (hidden, sort) = (self.hidden, self.sort);
        match action {
            Action::Open => self.open(None),
            Action::OpenWith(choice) => self.chose_app(choice),
            Action::OpenMany(..) => {}
            Action::OpenWithMenu => {
                let at = self.win.menu_at;
                self.open_with_menu(at);
            }
            Action::OtherAppsMenu => {
                let at = self.win.menu_at;
                self.other_apps_menu(at);
            }
            Action::ToggleAlways => {
                self.win.always_next = !self.win.always_next;
                let at = self.win.menu_at;
                self.open_with_menu(at);
            }
            Action::ForgetAlways => self.forget_always(),
            Action::Copy | Action::Cut => {
                let chosen = self.chosen();
                if !chosen.is_empty() {
                    let n = chosen.len();
                    self.clipboard = Some((chosen, action == Action::Cut));
                    self.say(format!("{} {} \u{2014} paste where it is to go.", if action == Action::Cut { "Cut" } else { "Copied" }, if n == 1 { "1 item".to_string() } else { format!("{n} items") }));
                }
            }
            Action::Paste => {
                let Some((from, moving)) = self.clipboard.clone() else { return };
                let to = self.tab().place.clone();
                if self.tab().in_trash() {
                    self.say("Nothing is pasted into the Trash: things go there with Delete.");
                    return;
                }
                let id = self.next_op;
                self.next_op += 1;
                let op = if moving { Op::Move { from, to } } else { Op::Copy { from, to } };
                self.tab().tell(&ToTab::Do { id, op });
                if moving {
                    self.clipboard = None;
                }
            }
            Action::Rename => {
                let Some((index, _)) = self.tab().item_at_cursor() else { return };
                self.start_rename(index);
            }
            Action::NewFolder => {
                let mut field = Field::default();
                field.focused = true;
                field.set("New folder");
                self.win.overlay = Overlay::Ask { what: Asking::NewFolder, field, ok: Button::default(), cancel: Button::default() };
            }
            Action::Trash => {
                let chosen = self.chosen();
                if chosen.is_empty() {
                    return;
                }
                // A remote has no trash here, and what is in the trash already can only go for
                // good: those are asked about.
                let trashes = trash::trashes();
                let local = chosen.iter().all(|p| matches!(p, Place::Local(path) if !trashes.hold(&proto::path_of(path))));
                if local && !self.tab().in_trash() {
                    let id = self.next_op;
                    self.next_op += 1;
                    let n = chosen.len();
                    self.say(format!("{} to the Trash", if n == 1 { chosen[0].name() } else { format!("{n} items") }));
                    self.tab().tell(&ToTab::Do { id, op: Op::Trash(chosen) });
                } else {
                    self.act(Action::Delete);
                }
            }
            Action::Delete => {
                let chosen = self.chosen();
                if chosen.is_empty() {
                    return;
                }
                let names = self.names_of(&chosen);
                let what = if chosen.len() == 1 { names[0].clone() } else { format!("these {} items", chosen.len()) };
                // A remote's own trash, where it has one: said so; anything else is gone.
                let remote_kind = match &chosen[0] {
                    Place::Remote(r, _) => self.remotes.iter().find(|x| x.name == *r).map(|x| x.kind.clone()),
                    _ => None,
                };
                let text = match remote_kind.as_deref().and_then(remote_trash) {
                    Some(bin) => format!("Delete {what}? It goes to {bin}, not to this machine's Trash."),
                    None => format!("Delete {what} for good? This cannot be undone."),
                };
                // What the question names is what a yes deletes, whatever is chosen by then.
                self.win.overlay = Overlay::Confirm { confirm: Confirm::careful(text, "Delete", "Cancel"), action: Action::DeleteThese(chosen) };
            }
            Action::DeleteThese(_) => {}
            Action::Restore => {
                let chosen: Vec<Place> = self.chosen().into_iter().filter(|p| matches!(p, Place::Local(_))).collect();
                if chosen.is_empty() {
                    return;
                }
                let id = self.next_op;
                self.next_op += 1;
                let n = chosen.len();
                let names = self.names_of(&chosen);
                self.say(format!("{} put back", if n == 1 { names[0].clone() } else { format!("{n} items") }));
                self.tab().tell(&ToTab::Do { id, op: Op::Restore(chosen) });
            }
            Action::EmptyTrash => {
                // Counted from the trash as listed when it is on show, else asked of the disk --
                // off this thread: every trash's folders are read, sizes and all.
                match &self.win.tabs[self.win.active].place {
                    Place::Trash => {
                        let tab = &self.win.tabs[self.win.active];
                        let (count, size) = (tab.top.len(), tab.top.iter().map(|i| i.size).sum::<u64>());
                        self.ask_empty(count, size);
                    }
                    _ => {
                        let window = self.win.window;
                        self.jobs
                            .send(Box::new(move || {
                                let all = trash::list().unwrap_or_default();
                                Done::TrashCounted(window, all.len(), all.iter().map(|e| e.size).sum())
                            }))
                            .ok();
                    }
                }
            }
            Action::CopyPath => {
                let text = self.chosen().iter().map(|p| p.text()).collect::<Vec<_>>().join("\n");
                // The room's clipboard, through the SDK, as every Spatiand application's copies go
                // (wl-copy/pbcopy are not on the Beam Pro, where the path silently stayed behind).
                spatiand_app::clipboard::copy(text);
                self.say("The path is copied.");
            }
            Action::Refresh => self.tab().tell(&ToTab::Refresh),
            Action::ToggleHidden => {
                self.hidden = !self.hidden;
                let nested = self.view == View::List;
                for tab in self.every_tab() {
                    tab.refilter(!hidden, sort, nested);
                }
            }
            Action::OpenInTab(place) => self.new_tab(place),
            Action::PasteInto(place) => {
                let Some((from, moving)) = self.clipboard.clone() else { return };
                if !moving && place == Place::Trash {
                    self.say("Nothing is copied into the Trash: things go there with Delete.");
                    return;
                }
                self.send(from, place, !moving);
                if moving {
                    self.clipboard = None;
                }
            }
            Action::Duplicate => {
                // Each beside itself: things chosen in opened folders are copied in their own.
                let chosen = self.chosen();
                if matches!(self.tab().place, Place::Local(_)) {
                    let mut by_folder: Vec<(Place, Vec<Place>)> = Vec::new();
                    for item in chosen {
                        let Some(folder) = item.parent() else { continue };
                        match by_folder.iter_mut().find(|(f, _)| *f == folder) {
                            Some((_, items)) => items.push(item),
                            None => by_folder.push((folder, vec![item])),
                        }
                    }
                    for (folder, items) in by_folder {
                        self.send(items, folder, true);
                    }
                }
            }
            Action::MoveToMenu | Action::CopyToMenu => {
                let at = self.win.menu_at;
                self.destinations_menu(at, action == Action::CopyToMenu);
            }
            Action::Send { to, copy } => {
                // (A drop on the Trash, whatever is held, puts in it: that is what a drop there
                // is for. A copy asked for by name is not made there.)
                if copy && to == Place::Trash {
                    self.say("Nothing is copied into the Trash: things go there with Delete.");
                    return;
                }
                let chosen = self.chosen();
                self.send(chosen, to, copy);
            }
            Action::SortMenu => {
                let at = self.win.menu_at;
                self.sort_menu(at);
            }
            Action::Sort(by) => {
                // The same again turns it round.
                self.sort = if self.sort.0 == by { (by, !self.sort.1) } else { (by, false) };
                let (sort, nested) = (self.sort, self.view == View::List);
                for tab in self.every_tab() {
                    tab.refilter(hidden, sort, nested);
                }
            }
            Action::SetView(view) => self.set_view(view),
            Action::TerminalHere => {
                if let (Place::Local(folder), Some(program)) = (self.tab().place.clone(), own_program("spatiquill")) {
                    let mut command = Command::new(program);
                    command.env("SPATIQUILL_FOLDER", proto::os_of(&folder)).arg(proto::os_of(&folder));
                    if let Err(e) = start_own(self.app(), "spatiquill", command) {
                        self.fail(format!("SpatiQuill would not start: {e}"));
                    }
                }
            }
            Action::About => self.win.overlay = Overlay::About { close: Button::default() },
            Action::CloseTab(tab) => {
                if let Some(at) = self.win.place_of_tab(tab) {
                    self.ask_close_tab(at);
                }
            }
            Action::CloseWindow => {
                if !self.ask_close_window() {
                    self.quitting = true;
                }
            }
            Action::Quit => {
                if !self.ask_quit() {
                    self.quitting = true;
                }
            }
            Action::Forget(name) => {
                self.win.overlay = Overlay::Confirm { confirm: Confirm::careful(format!("Forget the remote {name}? Its files are not touched; only SpatiShelf's way to them goes."), "Forget", "Cancel"), action: Action::Forget(name) };
            }
        }
    }

    /// "Empty the Trash?", with how much is in it.
    fn ask_empty(&mut self, count: usize, size: u64) {
        if count == 0 {
            self.say("The Trash is empty.");
            return;
        }
        let items = if count == 1 { "the 1 item".to_string() } else { format!("all {count} items") };
        let text = format!("Empty the Trash? {} in it ({}) will be deleted for good. This cannot be undone.", capitalised(&items), room::size(size));
        self.win.overlay = Overlay::Confirm { confirm: Confirm::careful(text, "Empty", "Cancel"), action: Action::EmptyTrash };
    }

    /// Something confirmed.
    fn confirmed(&mut self, action: Action) {
        match action {
            Action::DeleteThese(chosen) => {
                let id = self.next_op;
                self.next_op += 1;
                self.tab().tell(&ToTab::Do { id, op: Op::Delete(chosen) });
            }
            Action::EmptyTrash => {
                let id = self.next_op;
                self.next_op += 1;
                self.say("Emptying the Trash\u{2026}");
                self.tab().tell(&ToTab::Do { id, op: Op::EmptyTrash });
            }
            Action::CloseTab(tab) => {
                if let Some(at) = self.win.place_of_tab(tab) {
                    self.close_tab(at);
                }
            }
            Action::CloseWindow => {
                let window = self.win.window;
                self.close_window(window);
            }
            Action::OpenMany(choice, places) => self.open_now(choice, places),
            Action::Quit => self.quitting = true,
            Action::Forget(name) => {
                if let Some(storage) = self.storage.clone() {
                    self.jobs.send(Box::new(move || {
                        let _ = storage.rc("config/delete", json!({"name": name}));
                        Done::Remotes(storage.remotes())
                    })).ok();
                }
            }
            _ => {}
        }
    }

    /// The names things are shown by: in the trash their own, not the trash's numbered ones.
    fn names_of(&self, places: &[Place]) -> Vec<String> {
        let tab = &self.win.tabs[self.win.active];
        places
            .iter()
            .map(|p| tab.shown.iter().find(|&&i| tab.place_of(i).as_ref() == Some(p)).map(|&i| tab.items[i].name.clone()).unwrap_or_else(|| p.name()))
            .collect()
    }

    fn side_chosen(&mut self, row: usize) {
        match self.side_rows.get(row).cloned() {
            Some(SideRow::Go(place)) => {
                if matches!(place, Place::Remote(..)) && self.storage.is_none() {
                    self.fail("The storage service is not running.");
                    return;
                }
                self.tab().go(place, true);
            }
            Some(SideRow::AddRemote) => {
                let Some(storage) = self.storage.clone() else {
                    self.fail("The storage service is not running.");
                    return;
                };
                let mut setup = Setup::new();
                setup.taken = self.remotes.iter().map(|r| r.name.clone()).collect();
                let screen = setup.serial;
                self.win.overlay = Overlay::Setup(Box::new(setup));
                let window = self.win.window;
                self.jobs.send(Box::new(move || Done::Providers(window, screen, storage.rc("config/providers", json!({})).map(|v| setup::providers(&v))))).ok();
            }
            Some(SideRow::Import) => {
                if let Some(storage) = self.storage.clone() {
                    let window = self.win.window;
                    self.jobs.send(Box::new(move || Done::Imported(window, storage.import()))).ok();
                }
            }
            Some(SideRow::Network) => self.win.overlay = Overlay::Network { connect: Button::default(), close: Button::default() },
            _ => {}
        }
    }

    /// A job that can take minutes -- a remote set up, a browser's sign-in waited for (ten
    /// minutes at most), an address connected to (45 s) -- on a thread of its own: on the worker,
    /// every window's jobs waited behind it, and a window's add-remote screen stayed loading, its
    /// "Empty the Trash?" never came and "Open with" had no pictures until it was done.
    fn long_job(&self, job: Job) {
        let (answer, waker) = (self.answer.clone(), self.waker.clone());
        std::thread::spawn(move || {
            let _ = answer.send(job());
            if let Some(waker) = waker {
                waker.wake();
            }
        });
    }

    fn configure(&mut self, want: setup::Want) {
        let Some(storage) = self.storage.clone() else { return };
        // The add-remote screen is this window's: its answer comes back to it, by its number.
        let window = self.win.window;
        let Overlay::Setup(open) = &mut self.win.overlay else { return };
        let screen = open.serial;
        // Called off: the service told on a thread of its own, the screen already at its form.
        if let setup::Want::CallOff(call) = &want {
            let call = call.clone();
            log::info!("an attempt to add a remote is called off");
            std::thread::spawn(move || storage.call_off(&call));
            return;
        }
        // Each attempt its own, which Cancel calls off: what it made (a remote of a name that
        // was not taken, made or begun before the word reached it) is taken away again.
        let call = spatiand_storage::Call::new();
        open.call = Some(call.clone());
        let fresh = |name: &str| !open.taken.iter().any(|t| t.eq_ignore_ascii_case(name));
        let undo = |storage: &Storage, call: &spatiand_storage::Call, name: &str, fresh: bool| {
            if call.is_off() && fresh {
                let _ = storage.rc("config/delete", json!({"name": name}));
            }
        };
        let result = |answer: Result<serde_json::Value, String>| -> Result<Option<(String, setup::Question)>, String> {
            let answer = answer?;
            let error = answer.get("Error").and_then(|e| e.as_str()).unwrap_or("");
            if !error.is_empty() {
                return Err(error.to_string());
            }
            let state = answer.get("State").and_then(|s| s.as_str()).unwrap_or("").to_string();
            if state.is_empty() {
                return Ok(None);
            }
            let question = answer.get("Option").map(setup::Question::from_json).unwrap_or_default();
            Ok(Some((state, question)))
        };
        match want {
            setup::Want::Nothing | setup::Want::CallOff(_) => {}
            setup::Want::Cancel => self.win.overlay = Overlay::None,
            setup::Want::Create { name, kind, answers } => {
                let parameters: serde_json::Map<String, serde_json::Value> = answers.into_iter().map(|(k, v)| (k, json!(v))).collect();
                let fresh = fresh(&name);
                self.long_job(Box::new(move || {
                    let result = result(storage.rc_in(&call, "config/create", json!({"name": name, "type": kind, "parameters": parameters, "opt": {"nonInteractive": true, "obscure": true}}), Duration::from_secs(600)));
                    undo(&storage, &call, &name, fresh);
                    Done::Configured { window, screen, call, name, result }
                }));
            }
            // By its address: tried and then kept, as one entry (`spatiand_storage::address`).
            setup::Want::Connect { name, address } => {
                self.long_job(Box::new(move || {
                    let result = storage.add_address_in(&call, &name, &address).map(|()| None);
                    Done::Configured { window, screen, call, name, result }
                }));
            }
            setup::Want::Answer { name, kind, state, answer } => {
                let fresh = fresh(&name);
                self.long_job(Box::new(move || {
                    let result = result(storage.rc_in(&call, "config/create", json!({"name": name, "type": kind, "parameters": {}, "opt": {"nonInteractive": true, "obscure": true, "continue": true, "state": state, "result": answer}}), Duration::from_secs(600)));
                    undo(&storage, &call, &name, fresh);
                    Done::Configured { window, screen, call, name, result }
                }));
            }
        }
    }

    fn handle(&mut self, event: Event) -> bool {
        // Every window: dark or light, one picture or two, another size of eye.
        if let Event::Look { .. } | Event::Mode(_) | Event::EyeSize { .. } = event {
            self.wins_mut().for_each(|w| w.dirty = true);
            return true;
        }
        // A drag of files one of the windows started is over, wherever it went.
        if let Event::DragEnded { taken, moved } = event {
            self.drag_ended(taken, moved);
            return true;
        }
        // Everything else is a window's: that window in hand.
        let Some(window) = event.window() else { return true };
        if !self.bring(window) {
            return true;
        }
        self.win.dirty = true;
        self.win.filter_follows();
        // A tab let go of off another window, the pointer straight after come into this one: it
        // was dropped here, where the pointer came in.
        if let Event::PointerMoved { x, y, .. } = event {
            if let Some(flight) = self.in_flight.filter(|f| f.lands(window)) {
                self.in_flight = None;
                // The pointer is where it came in, first: a click before it moves again is there,
                // not where it was last in this window -- over its files, which it chose.
                self.win.pointer = (x, y);
                setup::POINTER.with(|p| p.set((x, y)));
                let place = self.win.bar.drop_place(x);
                if !self.move_tab(flight.tab, window, place) {
                    self.stays(flight.tab);
                }
                return true;
            }
        }
        // A tab held on the bar has the pointer until it is let go of, whatever opens meanwhile:
        // dragged along the bar, or off it. A drag of a tab is the bar's, never a drag of files.
        if self.win.bar.held().is_some() {
            match event {
                Event::PointerMoved { x, y, .. } => {
                    self.win.pointer = (x, y);
                    self.tab_dragged(x, y);
                    return true;
                }
                Event::Button { button: PointerButton::Left, pressed: false, .. } => {
                    self.tab_let_go();
                    return true;
                }
                _ => {}
            }
        }
        match &event {
            // The window closed: it goes with its tabs. The last window is SpatiShelf, which
            // quits.
            Event::CloseRequested { .. } => {
                self.win.drag = None;
                self.win.press = None;
                return self.ask_close_window();
            }
            // Command-Q or Control-Q (`Event::Quit`, the SDK's): all of SpatiShelf goes, every
            // window and tab of it.
            Event::Quit { .. } => {
                self.win.drag = None;
                self.win.press = None;
                return self.ask_quit();
            }
            Event::Describe { window } => {
                let description = self.description();
                self.app().describe(*window, &description);
                return true;
            }
            Event::Ready { .. } => self.win.ready = true,
            Event::Resized { width, height, .. } => {
                self.win.size = ((*width).max(800), (*height).max(500));
                let (window, size) = (self.win.window, self.win.size);
                self.app().resize(window, size);
            }
            Event::Key { modifiers, repeat, .. } => {
                self.win.modifiers = *modifiers;
                self.win.repeat = *repeat;
            }
            // What is held at the moment of a click, from the keyboard's own state: a key event
            // is not sent for Shift or Control pressed on their own, so the last one seen
            // could say Control long after it was let go.
            Event::Button { .. } => self.win.modifiers = self.app().modifiers(),
            Event::PointerMoved { x, y, .. } => {
                self.win.pointer = (*x, *y);
                setup::POINTER.with(|p| p.set((*x, *y)));
                if matches!(self.win.overlay, Overlay::None) {
                    self.pointer_moved(*x, *y);
                }
            }
            _ => {}
        }
        // Something dragged, as the room says: this window's own, or from elsewhere -- another
        // application, or another of SpatiShelf's windows.
        if matches!(event, Event::DragEntered { .. } | Event::DragMoved { .. } | Event::DragLeft { .. } | Event::Dropped { .. }) {
            self.room_drag(event);
            return true;
        }
        // The right button opens a menu for what it is over.
        if let Event::Button { button: PointerButton::Right, pressed: true, .. } = event {
            let (x, y) = self.win.pointer;
            if self.win.drag.is_some() {
                // The other button while dragging lets go of nothing: the drag is called off.
                self.cancel_drag();
            } else if matches!(self.win.overlay, Overlay::None) {
                self.context_menu(x, y);
            }
            return true;
        }
        // Keys the toolkit has no name for, by their number: F2 renames, the menu key (and
        // Shift-F10) opens the menu.
        if let Event::Key { code, pressed: true, modifiers, .. } = &event {
            if matches!(self.win.overlay, Overlay::None) && self.win.renaming.is_none() && !self.win.filtering {
                match (*code, modifiers.shift) {
                    (60, _) => {
                        self.act(Action::Rename);
                        return true;
                    }
                    (127, _) | (68, true) => {
                        self.menu_at_cursor();
                        return true;
                    }
                    _ => {}
                }
            }
        }
        let Some(input) = Input::of(&event, 1.0) else { return true };
        self.input(input);
        true
    }

    fn input(&mut self, input: Input) {
        // What floats over everything has the input first.
        match &mut self.win.overlay {
            Overlay::None => {}
            Overlay::Menu { menu, entries, chosen } => {
                match menu.input(&input, self.win.pointer) {
                    Some(MenuSaid::Closed) => self.win.overlay = Overlay::None,
                    Some(MenuSaid::Chose(row)) => {
                        let action = entries[row].1.clone();
                        let chosen = std::mem::take(chosen);
                        self.win.overlay = Overlay::None;
                        self.win.pinned = Some(chosen);
                        self.act(action);
                        self.win.pinned = None;
                    }
                    None => {}
                }
                return;
            }
            Overlay::Ask { what, field, ok, cancel } => {
                if cancel.input(&input) || matches!(input, Input::Key { key: Key::Escape, .. }) {
                    self.win.overlay = Overlay::None;
                    return;
                }
                let entered = ok.input(&input) || matches!(field.input(&input), Some(Typed::Entered));
                if entered {
                    let name = crate::proto::typed_name(&field.text).to_string();
                    let what = what.clone();
                    self.win.overlay = Overlay::None;
                    if name.is_empty() {
                        return;
                    }
                    if name.contains('/') {
                        self.fail("A name may not have a / in it.");
                        return;
                    }
                    let id = self.next_op;
                    self.next_op += 1;
                    let op = match what {
                        Asking::NewFolder => Op::Mkdir { inside: self.tab().place.clone(), name: name.clone() },
                    };
                    self.tab().land_on = Some(name);
                    self.tab().tell(&ToTab::Do { id, op });
                }
                return;
            }
            Overlay::Confirm { confirm, action } => {
                match confirm.input(&input) {
                    Some(true) => {
                        let action = action.clone();
                        self.win.overlay = Overlay::None;
                        self.confirmed(action);
                    }
                    Some(false) => self.win.overlay = Overlay::None,
                    None => {}
                }
                return;
            }
            Overlay::Network { connect, close } => {
                if close.input(&input) || matches!(input, Input::Key { key: Key::Escape, .. }) {
                    self.win.overlay = Overlay::None;
                    return;
                }
                if connect.input(&input) {
                    if let Some(storage) = &self.storage {
                        let (url, user, token) = storage.dav_root();
                        match connect_network_folder(&url, &user, &token) {
                            Ok(said) => self.say(said),
                            Err(e) => self.fail(e),
                        }
                    }
                }
                return;
            }
            Overlay::About { close } => {
                if close.input(&input) || matches!(input, Input::Key { key: Key::Escape | Key::Enter, .. }) {
                    self.win.overlay = Overlay::None;
                }
                return;
            }
            Overlay::Setup(setup) => {
                let want = setup.input(&input);
                self.configure(want);
                return;
            }
        }
        // A name being typed over has the keys; a press anywhere else is the end of it.
        if let Some(r) = &mut self.win.renaming {
            match &input {
                Input::Key { key: Key::Escape, .. } => {
                    self.win.renaming = None;
                    return;
                }
                Input::Key { key: Key::Tab, .. } => {
                    self.finish_rename();
                    return;
                }
                Input::Key { .. } => {
                    if r.field.input(&input) == Some(Typed::Entered) {
                        self.finish_rename();
                    }
                    return;
                }
                // In the field, the pointer is the field's: a click puts the caret, a drag
                // chooses, two clicks a word, Shift-click extends (the SDK's `Field`).
                Input::Press { pressed: true, .. } if r.field.contains(self.win.pointer.0, self.win.pointer.1) => {
                    r.field.input(&input);
                    return;
                }
                // Anywhere else, as Finder has it: the name typed is taken, and the click does
                // what it does.
                Input::Press { pressed: true, .. } => self.finish_rename(),
                Input::Pointer { .. } | Input::Press { pressed: false, .. } | Input::PointerLeft => {
                    let dragging = r.field.is_dragging();
                    r.field.input(&input);
                    // A drag choosing letters is not a drag of the pane's.
                    if dragging {
                        self.win.dirty = true;
                        return;
                    }
                }
                _ => {}
            }
        }
        // Letting go: the end of a press, a drag or a band, wherever the pointer is.
        if let Input::Press { pressed: false, .. } = input {
            if self.win.press.is_some() || self.win.drag.is_some() || self.win.band.is_some() {
                self.release();
                return;
            }
        }
        if let Input::Key { key: Key::Escape, .. } = input {
            if self.win.drag.is_some() {
                self.cancel_drag();
                return;
            }
            if self.win.band.take().is_some() {
                self.win.press = None;
                return;
            }
        }
        // The filter field, while it is open.
        if self.win.filtering {
            if let Input::Key { key: Key::Escape, .. } = input {
                self.win.filtering = false;
                self.win.filter_field.set("");
                self.tab().filter.clear();
                let (h, sort, nested) = (self.hidden, self.sort, self.view == View::List);
                self.tab().refilter(h, sort, nested);
                return;
            }
            if let Some(typed) = self.win.filter_field.input(&input) {
                let text = self.win.filter_field.text.clone();
                let (h, sort, nested) = (self.hidden, self.sort, self.view == View::List);
                let tab = self.tab();
                tab.filter = text;
                tab.refilter(h, sort, nested);
                if typed == Typed::Entered {
                    self.win.filtering = false;
                    self.win.filter_field.focused = false;
                }
                return;
            }
            // A key the field took without changing its words (Backspace at its start, Delete
            // at its end, Control-A, -C, Left) is the field's still, not the folder's: it would
            // go up, trash, or choose and copy files. Up, Down and the page keys move in what is
            // found.
            if self.win.filter_field.focused && matches!(input, Input::Key { key, .. } if !matches!(key, Key::Up | Key::Down | Key::PageUp | Key::PageDown)) {
                return;
            }
        }
        if let Input::Key { key, text, modifiers, .. } = &input {
            self.key(*key, text.as_deref().unwrap_or(""), *modifiers);
            return;
        }
        let (x, y) = self.win.pointer;
        // The bar of tabs, by its tabs as drawn, each known by its number: a tab pressed on is
        // in front, and held to be dragged along the bar or off it (`handle`).
        if let Input::Press { pressed: true, .. } = input {
            self.win.bar.input(&Input::Pointer { x, y });
            let now = |shelf: &Shelf, drawn: usize| shelf.win.bar.tab_id(drawn).and_then(|id| shelf.win.place_of_tab(id).map(|at| (id, at)));
            match self.win.bar.input(&input) {
                Some(TabSaid::Close(drawn)) => {
                    if let Some((_, at)) = now(self, drawn) {
                        self.ask_close_tab(at);
                    }
                    return;
                }
                Some(TabSaid::Chose(drawn)) => {
                    if let Some((id, at)) = now(self, drawn) {
                        self.win.active = at;
                        self.win.bar.hold(id, (x, y));
                    }
                    return;
                }
                Some(TabSaid::New) => {
                    let place = self.tab().place.clone();
                    self.new_tab(place);
                    return;
                }
                None => {}
            }
            if let Some((_, place)) = self.win.trail.iter().find(|(r, _)| r.contains(x, y)).cloned() {
                self.tab().go(place, true);
                return;
            }
        }
        if self.win.up.input(&input) {
            self.go_up();
            return;
        }
        if self.win.backward.input(&input) {
            self.history(true);
            return;
        }
        if self.win.forward.input(&input) {
            self.history(false);
            return;
        }
        if self.win.view_button.input(&input) {
            self.set_view(if self.view == View::Grid { View::List } else { View::Grid });
            return;
        }
        if self.win.tabs[self.win.active].place == Place::Trash && self.win.empty_button.input(&input) {
            self.act(Action::EmptyTrash);
            return;
        }
        if let Some(row) = self.win.side.input(&input) {
            self.side_chosen(row);
            return;
        }
        match input {
            Input::Press { pressed: true, .. } if self.win.content.contains(x, y) => self.content_press(x, y),
            Input::Scroll { dy, .. } if self.win.content.contains(x, y) => {
                let tab = self.tab();
                tab.scroll = (tab.scroll + dy).max(0.0);
            }
            _ => {}
        }
    }

    /// What the window shows, for the room's dictation and assistant: the folder and the names
    /// in it, as listed.
    fn description(&mut self) -> spatiand_app::Description {
        let tab = self.tab();
        let names: Vec<String> = tab.shown.iter().filter(|&&i| !tab.is_note(i)).filter_map(|&i| tab.items.get(i)).map(|item| proto::shown(&item.name).into_owned()).collect();
        spatiand_app::Description {
            kind: "files".into(),
            app: "SpatiShelf".into(),
            title: tab.place.name(),
            text: names.iter().take(200).cloned().collect::<Vec<_>>().join("\n"),
            vocabulary: names.into_iter().take(150).collect(),
            directory: tab.place.text(),
            commands: Vec::new(),
        }
    }

    /// Tiles or the list, for every tab of every window: the list shows its opened folders
    /// open, the tiles the folder alone.
    fn set_view(&mut self, view: View) {
        self.view = view;
        let (hidden, sort, nested) = (self.hidden, self.sort, view == View::List);
        for tab in self.every_tab() {
            tab.refilter(hidden, sort, nested);
        }
    }

    /// Open a folder of the list where it is, or close it (`open`: which).
    pub(crate) fn disclose(&mut self, index: usize, open: bool) {
        let (hidden, sort, nested) = (self.hidden, self.sort, self.view == View::List);
        let tab = self.tab();
        let Some(place) = tab.place_of(index).filter(|_| tab.items[index].kind == Kind::Folder) else { return };
        // Closed with the cursor inside it: the cursor comes to the folder, as Finder's does.
        if !open && tab.shown.get(tab.cursor).and_then(|&i| tab.place_of(i)).is_some_and(|c| place.holds(&c)) {
            if let Some(at) = tab.shown.iter().position(|&i| i == index) {
                tab.cursor = at;
            }
        }
        let changed = if open { tab.tree.expand(place) } else { tab.tree.collapse(&place) };
        if changed {
            tab.refilter(hidden, sort, nested);
        }
    }

    fn go_up(&mut self) {
        if let Some(parent) = self.tab().place.parent() {
            self.tab().go(parent, true);
        }
    }

    fn history(&mut self, back: bool) {
        let tab = self.tab();
        let next = if back { tab.back.pop() } else { tab.forward.pop() };
        if let Some(place) = next {
            let here = tab.place.clone();
            if back { tab.forward.push(here) } else { tab.back.push(here) }
            tab.go(place, false);
        }
    }

    fn columns(&self) -> usize {
        match self.view {
            View::Grid => ((self.win.content.w - 8.0) / (TILE + theme::TILE_GAP)).floor().max(1.0) as usize,
            View::List => 1,
        }
    }

    fn key(&mut self, key: Key, text: &str, m: Modifiers) {
        // A held key repeats only what moves (`repeats`); anything else it does is done once for
        // each press.
        if self.win.repeat && !repeats(key, m) {
            return;
        }
        let command = m.logo || m.control;
        let letter = match key {
            Key::Char(c) => Some(c.to_ascii_lowercase()),
            _ => None,
        };
        if command {
            match letter {
                Some('t') => {
                    let place = self.tab().place.clone();
                    self.new_tab(place);
                }
                Some('w') => {
                    let at = self.win.active;
                    self.ask_close_tab(at);
                }
                // A new window, here, as Finder's: Command-N. (Shift with it: a new folder.)
                Some('n') if !m.shift => {
                    let place = self.tab().place.clone();
                    self.new_window(place);
                }
                // The tab in front to the next window, or one of its own: SpatiQuill's Command-M.
                Some('m') => self.tab_away(),
                Some('c') => self.act(Action::Copy),
                Some('x') => self.act(Action::Cut),
                Some('v') => self.act(Action::Paste),
                Some('a') => {
                    let tab = self.tab();
                    tab.selected = tab.shown.iter().copied().filter(|&i| !tab.is_note(i)).collect();
                }
                Some('f') => {
                    self.win.filtering = true;
                    self.win.filter_field.focused = true;
                }
                Some('n') if m.shift => self.act(Action::NewFolder),
                Some('d') => self.act(Action::Duplicate),
                Some('r') => self.act(Action::Refresh),
                // Control-H on Linux, as its file managers have it; Shift-Command-. on a Mac.
                Some('h') if m.shift || m.logo || !cfg!(target_os = "macos") => self.act(Action::ToggleHidden),
                Some('.') if m.shift && (m.logo || m.command) => self.act(Action::ToggleHidden),
                Some('1') => self.set_view(View::Grid),
                Some('2') => self.set_view(View::List),
                Some('l') => {
                    let text = self.tab().place.text();
                    self.say(text);
                }
                _ => {}
            }
            match key {
                Key::Up => self.go_up(),
                Key::Down => self.act(Action::Open),
                // With Shift (or Alt, as Finder's Option-Command-Delete), gone for good after asking.
                Key::Backspace => self.act(if m.shift || m.alt { Action::Delete } else { Action::Trash }),
                Key::Left | Key::Char('[') => self.history(true),
                Key::Right | Key::Char(']') => self.history(false),
                Key::Tab => self.win.active = (self.win.active + if m.shift { self.win.tabs.len() - 1 } else { 1 }) % self.win.tabs.len(),
                _ => {}
            }
            return;
        }
        if m.alt {
            match key {
                Key::Up => self.go_up(),
                Key::Left => self.history(true),
                Key::Right => self.history(false),
                _ => {}
            }
            return;
        }
        let columns = self.columns() as isize;
        let step = |shelf: &mut Shelf, by: isize| {
            let tab = shelf.tab();
            if tab.shown.is_empty() {
                return;
            }
            let last = tab.shown.len() as isize - 1;
            let mut to = (tab.cursor as isize + by).clamp(0, last) as usize;
            // A note (an opened folder's "loading", "empty") is stepped over, onwards.
            let on = if by < 0 { -1 } else { 1 };
            while tab.is_note(tab.shown[to]) {
                let next = to as isize + on;
                if next < 0 || next > last {
                    break;
                }
                to = next as usize;
            }
            if tab.is_note(tab.shown[to]) {
                return;
            }
            tab.cursor = to;
            // An arrow brings the cursor back on show even where it cannot go further.
            tab.revealed = None;
            if m.shift {
                let (a, b) = (tab.anchor.min(to), tab.anchor.max(to));
                tab.selected = tab.shown[a..=b].iter().copied().filter(|&i| !tab.entries.get(i).is_some_and(|e| e.note.is_some())).collect();
            } else {
                tab.selected.clear();
                tab.anchor = to;
            }
        };
        match key {
            Key::Left if self.view == View::Grid => step(self, -1),
            Key::Right if self.view == View::Grid => step(self, 1),
            // In the list, as Finder's: Right opens the folder at the cursor where it is; Left
            // closes it, or from inside an opened folder goes to that folder.
            Key::Right => {
                if let Some((index, item)) = self.tab().item_at_cursor() {
                    if item.kind == Kind::Folder {
                        self.disclose(index, true);
                    }
                }
            }
            Key::Left => {
                let tab = self.tab();
                let Some((index, item)) = tab.item_at_cursor() else { return };
                let open = item.kind == Kind::Folder && tab.place_of(index).is_some_and(|p| tab.tree.is_open(&p));
                if open {
                    self.disclose(index, false);
                } else if let Some(line) = tree::parent_line(&tab.entries, &tab.shown, tab.cursor) {
                    tab.cursor = line;
                    tab.anchor = line;
                    tab.revealed = None;
                    tab.selected.clear();
                    tab.selected.insert(tab.shown[line]);
                }
            }
            Key::Up => step(self, -columns),
            Key::Down => step(self, columns),
            Key::PageUp => step(self, -columns * 4),
            Key::PageDown => step(self, columns * 4),
            Key::Home => step(self, -100000),
            Key::End => step(self, 100000),
            Key::Enter => self.act(Action::Open),
            Key::Backspace => self.go_up(),
            // Shift-Delete: gone for good, after asking, as on every desktop.
            Key::Delete => self.act(if m.shift { Action::Delete } else { Action::Trash }),
            Key::Escape => {
                self.tab().selected.clear();
            }
            Key::Space => {
                // Space marks the thing at the cursor: choosing several without a modifier,
                // which a glasses buddy with a pad has not always got.
                let tab = self.tab();
                if let Some(&index) = tab.shown.get(tab.cursor).filter(|&&i| !tab.is_note(i)) {
                    if !tab.selected.remove(&index) {
                        tab.selected.insert(index);
                    }
                }
            }
            Key::Char(_) if !text.is_empty() && !text.chars().any(char::is_control) => {
                // Typing a name goes to it.
                let (typed, at) = &mut self.win.typed;
                if at.elapsed() > Duration::from_millis(900) {
                    typed.clear();
                }
                typed.push_str(text);
                *at = Instant::now();
                let words = typed.to_lowercase();
                let tab = &mut self.win.tabs[self.win.active];
                if let Some(found) = tab.shown.iter().position(|&i| tab.items[i].name.to_lowercase().starts_with(&words)) {
                    tab.cursor = found;
                    tab.selected.clear();
                    tab.anchor = found;
                }
            }
            _ => {}
        }
    }

    /// Which item, by its place in `shown`, is at a point of the content.
    fn hit(&self, x: f32, y: f32) -> Option<usize> {
        let tab = &self.win.tabs[self.win.active];
        let c = self.win.content;
        let at = match self.view {
            View::Grid => {
                let columns = self.columns();
                let cell_h = TILE + 64.0;
                let col = ((x - c.x - 4.0) / (TILE + theme::TILE_GAP)).floor();
                let row = ((y - c.y + tab.scroll) / cell_h).floor();
                if col < 0.0 || row < 0.0 || col as usize >= columns {
                    return None;
                }
                // Between tiles is not a tile.
                if (x - c.x - 4.0) - col * (TILE + theme::TILE_GAP) > TILE {
                    return None;
                }
                row as usize * columns + col as usize
            }
            // A note is not a thing: pressed, it is the empty part of the folder.
            View::List => return self.line_at(y).filter(|&at| !tab.is_note(tab.shown[at])),
        };
        (at < tab.shown.len()).then_some(at)
    }

    /// Which line of the list, a thing or a note, is at a height of the content.
    fn line_at(&self, y: f32) -> Option<usize> {
        let tab = &self.win.tabs[self.win.active];
        let row = ((y - self.win.content.y - 44.0 + tab.scroll) / ROW).floor();
        (row >= 0.0 && (row as usize) < tab.shown.len()).then_some(row as usize)
    }

    fn draw(&mut self) -> Result<(), String> {
        if !self.win.ready {
            return Ok(());
        }
        self.win.filter_follows();
        let animating = self.win.tabs.iter().any(|t| matches!(t.state, State::Loading(_)) || !t.doing.is_empty()) || matches!(self.win.overlay, Overlay::Setup(_));
        if !std::mem::take(&mut self.win.dirty) && !animating {
            return Ok(());
        }
        let size = self.win.size;
        let title = format!("{} \u{2014} SpatiShelf", self.win.tabs[self.win.active].label());
        let window = self.win.window;
        self.app().set_title(window, &title);
        // Pictures for what is on show, asked for once each.
        let (first, last) = self.visible_range();
        let tab = &mut self.win.tabs[self.win.active];
        let wanted: Vec<usize> = tab.shown.get(first..last.min(tab.shown.len())).unwrap_or(&[]).iter().copied().filter(|i| *i < tab.top.len() && tab.items[*i].kind.pictured() && !tab.asked.contains(i)).collect();
        if !wanted.is_empty() {
            tab.asked.extend(wanted.iter().copied());
            tab.tell(&ToTab::Pictures { indices: wanted, size: 320 });
        }
        let mut app = self.app.take().expect("the app");
        let mut painter = self.painter.take();
        let window = self.win.window;
        let result = app.draw(window, |gl, picture| {
            let p = painter.get_or_insert_with(|| Painter::new(gl).expect("the painter"));
            p.begin(gl, picture, picture.1 as f32 / size.1 as f32, theme::ground());
            room::backdrop(p, gl);
            self.paint(p, gl);
            p.end(gl);
        });
        self.app = Some(app);
        self.painter = painter;
        result.map(|_| ())
    }

    fn visible_range(&self) -> (usize, usize) {
        let tab = &self.win.tabs[self.win.active];
        let c = self.win.content;
        match self.view {
            View::Grid => {
                let cols = self.columns();
                let cell_h = TILE + 64.0;
                let first_row = (tab.scroll.max(0.0) / cell_h).floor() as usize;
                let rows = (c.h / cell_h).ceil() as usize + 1;
                (first_row * cols, (first_row + rows) * cols)
            }
            View::List => {
                let first = (tab.scroll.max(0.0) / ROW).floor() as usize;
                (first, first + (c.h / ROW).ceil() as usize + 1)
            }
        }
    }

    fn paint(&mut self, p: &mut Painter, gl: &spatiand_app::Gl) {
        for texture in self.forgotten.drain(..) {
            p.forget(gl, texture);
        }
        let all = p.bounds();
        self.paint_tabs(p, gl, all);
        // The side.
        let side = Rect::new(all.x + 14.0, BAR + 6.0, SIDE - 20.0, all.h - BAR - 20.0);
        room::glass(p, gl, side, 22.0, 0.75);
        let rows = SIDE_LABELS.with(|l| l.borrow().clone());
        // The place being looked at is the one marked, when it is one of these.
        let here = self.win.tabs[self.win.active].place.clone();
        if let Some(at) = self.side_rows.iter().position(|r| matches!(r, SideRow::Go(p) if *p == here)) {
            if !self.win.side.focused {
                self.win.side.cursor = at;
            }
        }
        self.win.side.draw(p, gl, side.inset(14.0), &rows);
        // The main pane.
        let mut main = Rect::new(SIDE + 8.0, BAR + 6.0, all.w - SIDE - 22.0, all.h - BAR - 20.0);
        let mut head = main.take_top(Button::HEIGHT);
        for (button, icon) in [(&mut self.win.backward, Icon::Back), (&mut self.win.forward, Icon::Forward), (&mut self.win.up, Icon::Up)] {
            button.draw_icon(p, gl, head.take_left(Button::HEIGHT), icon, "");
            head.take_left(8.0);
        }
        head.take_left(10.0);
        let (view_icon, view_label) = if self.view == View::Grid { (Icon::List, "List") } else { (Icon::Grid, "Tiles") };
        let vw = Button::icon_width(p, gl, view_label);
        let view_rect = Rect { x: head.right() - vw, w: vw, ..head };
        head.w -= vw + 12.0;
        self.win.view_button.draw_icon(p, gl, view_rect, view_icon, view_label);
        // The trash's own button, as Finder's Empty.
        if self.win.tabs[self.win.active].place == Place::Trash {
            let ew = Button::icon_width(p, gl, "Empty");
            let rect = Rect { x: head.right() - ew, w: ew, ..head };
            head.w -= ew + 12.0;
            self.win.empty_button.draw_icon(p, gl, rect, Icon::Trash, "Empty");
        }
        if self.win.filtering || !self.win.filter_field.text.is_empty() {
            let fw = 340.0f32.min(head.w * 0.4);
            self.win.filter_field.hint = "Find in this folder".into();
            self.win.filter_field.draw(p, gl, Rect { x: head.right() - fw, w: fw, ..head });
            head.w -= fw + 12.0;
        }
        // Where this is: each step a place to go back to.
        self.win.trail.clear();
        let trail = self.win.tabs[self.win.active].place.trail();
        let mut x = head.x;
        let em = theme::ROW_EM * 0.8;
        let shown_from = trail.len().saturating_sub(5);
        for (i, (name, place)) in trail.iter().enumerate().skip(shown_from) {
            let last = i + 1 == trail.len();
            let label = if i == shown_from && shown_from > 0 { format!("\u{2026}  {name}") } else { name.clone() };
            let w = p.measure(gl, &label, em, 8192.0).0.min(head.right() - x - 10.0).max(0.0);
            if w <= 0.0 {
                break;
            }
            let rect = Rect::new(x, head.y, w + 16.0, head.h);
            if !last && rect.contains(self.win.pointer.0, self.win.pointer.1) {
                p.fill(gl, rect, theme::ROW_RADIUS, theme::hover());
            }
            p.label(gl, &label, rect.inset(8.0), em, if last { theme::ink() } else { theme::ink_row() }, 0.0);
            self.win.trail.push((rect, place.clone()));
            x += rect.w;
            if !last {
                p.label(gl, "\u{203a}", Rect::new(x, head.y, 20.0, head.h), em, theme::ink_hint(), 0.5);
                x += 20.0;
            }
        }
        main.take_top(10.0);
        room::rule(p, gl, main.take_top(2.0));
        main.take_top(12.0);
        let foot = main.take_bottom(theme::FOOTER_EM * 1.9);
        self.win.content = main;
        self.paint_content(p, gl, main);
        self.paint_foot(p, gl, foot);
        self.paint_hand(p, gl);
        // A tab torn off the bar and held, under the pointer.
        if let Some(tab) = self.win.bar.torn().and_then(|id| self.win.tabs.iter().find(|t| t.id == id)) {
            let label = tab.label();
            self.win.bar.draw_torn(p, gl, all, &label, "SpatiShelf");
        }
        self.paint_overlay(p, gl, all);
    }

    fn paint_tabs(&mut self, p: &mut Painter, gl: &spatiand_app::Gl, all: Rect) {
        let tabs: Vec<TabLook> = self
            .win
            .tabs
            .iter()
            .enumerate()
            .map(|(i, tab)| {
                let dot = if tab.crashed.is_some() {
                    room::trouble()
                } else if !tab.doing.is_empty() {
                    room::AMBER
                } else if matches!(tab.place, Place::Remote(..)) {
                    room::VIOLET
                } else if i == self.win.active {
                    room::TEAL
                } else {
                    theme::ink_hint()
                };
                TabLook { id: tab.id, label: tab.label(), dot }
            })
            .collect();
        self.win.bar.input(&Input::Pointer { x: self.win.pointer.0, y: self.win.pointer.1 });
        self.win.bar.draw(p, gl, Rect { h: TabBar::HEIGHT, ..all }, &tabs, self.win.active, true);
    }

    fn paint_content(&mut self, p: &mut Painter, gl: &spatiand_app::Gl, area: Rect) {
        let view = self.view;
        let columns = self.columns();
        let pointer = self.win.pointer;
        let sort = self.sort;
        // The name being renamed is typed over where it is, not written.
        let renaming = self.renaming_at().map(|at| self.win.tabs[self.win.active].shown[at]);
        let tab = &mut self.win.tabs[self.win.active];
        let in_trash = tab.place == Place::Trash;
        for t in tab.stale.drain(..) {
            p.forget(gl, t);
        }
        for (index, w, h, rgba) in tab.arrived.drain(..) {
            if let Ok(texture) = p.texture(gl, &rgba, w, h) {
                if let Some(old) = tab.pictures.insert(index, texture) {
                    p.forget(gl, old);
                }
            }
        }
        if let Some(why) = &tab.crashed {
            room::stopped(p, gl, area, why, "Close it and open another: the other tabs are as they were.");
            return;
        }
        match &tab.state {
            State::Loading(since) => {
                room::waiting(p, gl, area, *since);
                return;
            }
            State::Failed(why) => {
                room::message(p, gl, area, why, room::trouble());
                return;
            }
            State::Ready if tab.shown.is_empty() => {
                let text = if !tab.filter.is_empty() {
                    "Nothing here by that name."
                } else if in_trash {
                    "The Trash is empty."
                } else if tab.items.is_empty() {
                    "This folder is empty."
                } else {
                    "Only hidden files here."
                };
                room::message(p, gl, area, text, theme::ink_detail());
                return;
            }
            State::Ready => {}
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        let (cell_h, header) = match view {
            View::Grid => (TILE + 64.0, 0.0),
            View::List => (ROW, 44.0),
        };
        let rows_total = tab.shown.len().div_ceil(columns);
        let content_h = rows_total as f32 * cell_h + header;
        // Bring the cursor on show when it has moved; on first showing, start at the top.
        // **Only when it has moved**: kept on show every frame, a scroll could not take it off
        // the edge, and two fingers on a trackpad hardly moved the folder.
        let cursor_row = (tab.cursor / columns) as f32;
        if tab.scroll.is_nan() {
            tab.scroll = (cursor_row * cell_h - area.h * 0.4).max(0.0);
            tab.revealed = Some(tab.cursor);
        }
        if tab.revealed != Some(tab.cursor) {
            tab.revealed = Some(tab.cursor);
            let top = cursor_row * cell_h;
            if top < tab.scroll {
                tab.scroll = top;
            }
            if top + cell_h + header > tab.scroll + area.h {
                tab.scroll = top + cell_h + header - area.h;
            }
        }
        tab.scroll = tab.scroll.clamp(0.0, (content_h - area.h).max(0.0));
        p.clip(gl, area);
        if view == View::List {
            let h = Rect::new(area.x, area.y, area.w, header);
            let cols = list_columns(h, in_trash);
            // Each head sorts by itself, the one sorted by marked with which way.
            // In the trash: where each came from, and when it was put there.
            let (second, fourth) = if in_trash { ("FROM", "DELETED") } else { ("KIND", "MODIFIED") };
            for (i, (word, by, align)) in [("NAME", SortBy::Name, 0.0), (second, SortBy::Kind, 0.0), ("SIZE", SortBy::Size, 1.0), (fourth, SortBy::Modified, 1.0)].into_iter().enumerate() {
                let on = sort.0 == by;
                let word = if on { format!("{word} {}", if sort.1 { "\u{25bc}" } else { "\u{25b2}" }) } else { word.to_string() };
                if cols[i].contains(pointer.0, pointer.1) {
                    p.fill(gl, cols[i].inset(-4.0), theme::ROW_RADIUS, theme::hover());
                }
                p.label(gl, &word, cols[i], theme::FOOTER_EM * 0.82, if on { theme::ink_detail() } else { theme::ink_hint() }, align);
            }
        }
        for (at, &index) in tab.shown.iter().enumerate() {
            let (row, col) = (at / columns, at % columns);
            let y = area.y + header + row as f32 * cell_h - tab.scroll;
            if y + cell_h < area.y || y > area.bottom() {
                continue;
            }
            let item = &tab.items[index];
            let selected = tab.selected.contains(&index);
            let is_cursor = at == tab.cursor;
            let picture = tab.pictures.get(&index).copied();
            match view {
                View::Grid => {
                    let cell = Rect::new(area.x + 4.0 + col as f32 * (TILE + theme::TILE_GAP), y + 8.0, TILE, cell_h - 8.0);
                    let face = Rect { h: TILE, ..cell };
                    let hover = cell.contains(pointer.0, pointer.1);
                    if selected {
                        p.glow(gl, face, 16.0, theme::glow(0.40), 18.0);
                        p.fill(gl, face.inset(-4.0), 18.0, theme::mark());
                    } else if is_cursor {
                        p.fill(gl, face.inset(-3.0), 17.0, theme::wash(0.30));
                    } else if hover {
                        p.fill(gl, face.inset(-3.0), 17.0, theme::wash(0.14));
                    }
                    look::face(p, gl, face, item.kind, picture, 14.0);
                    let name = Rect::new(cell.x + 2.0, face.bottom() + 8.0, cell.w - 4.0, 28.0);
                    if renaming != Some(index) {
                        p.label(gl, &proto::shown(&item.name), name, theme::ROW_EM * 0.62, if selected || is_cursor { theme::ink() } else { theme::ink_row() }, 0.5);
                    }
                    let detail = match &item.trashed {
                        Some(t) => format!("from {}", origin_folder(t)),
                        None if item.kind == Kind::Folder => String::new(),
                        None => room::size(item.size),
                    };
                    p.label(gl, &detail, Rect { y: name.bottom(), h: 24.0, ..name }, theme::FOOTER_EM * 0.82, theme::ink_hint(), 0.5);
                }
                View::List => {
                    let rect = Rect::new(area.x, y, area.w, ROW - 4.0);
                    let entry = &tab.entries[index];
                    let (triangle, icon, name) = list_layout(rect, entry.depth, in_trash);
                    if let Some(note) = &entry.note {
                        // An opened folder's word for itself, where its things would be.
                        let (words, ink) = match note {
                            tree::Note::Loading => ("Loading\u{2026}".to_string(), theme::ink_hint()),
                            tree::Note::Empty => ("Empty".to_string(), theme::ink_hint()),
                            tree::Note::Failed(why) => (format!("Could not be listed: {why}"), room::trouble()),
                        };
                        let at = Rect { x: icon.x, w: rect.right() - icon.x - 20.0, ..rect };
                        p.label(gl, &words, at, theme::DETAIL_EM * 0.9, ink, 0.0);
                        continue;
                    }
                    let hover = rect.contains(pointer.0, pointer.1);
                    if selected {
                        p.fill(gl, rect, theme::ROW_RADIUS, theme::selected());
                    } else if is_cursor {
                        p.fill(gl, rect, theme::ROW_RADIUS, theme::selected_away());
                    } else if hover {
                        p.fill(gl, rect, theme::ROW_RADIUS, theme::hover());
                    }
                    let cols = list_columns(rect, in_trash);
                    if item.kind == Kind::Folder {
                        let open = tree::place_of(&tab.entries, &tab.items, index).is_some_and(|p| tab.tree.is_open(&p));
                        let lit = triangle.contains(pointer.0, pointer.1);
                        let mark = Rect::new(triangle.x + (triangle.w - 22.0) * 0.5, triangle.y + (triangle.h - 22.0) * 0.5, 22.0, 22.0);
                        draw_icon(p, gl, if open { Icon::Disclosed } else { Icon::Disclose }, mark, if lit { theme::ink() } else { theme::ink_detail() });
                    }
                    look::face(p, gl, icon, item.kind, picture, 8.0);
                    if renaming != Some(index) {
                        p.label(gl, &proto::shown(&item.name), name, theme::ROW_EM * 0.7, if selected || is_cursor { theme::ink() } else { theme::ink_row() }, 0.0);
                    }
                    match &item.trashed {
                        Some(t) => {
                            p.label(gl, &origin_folder(t), cols[1], theme::DETAIL_EM * 0.9, theme::ink_detail(), 0.0);
                        }
                        None => {
                            p.label(gl, item.kind.word(), cols[1], theme::DETAIL_EM * 0.9, theme::ink_hint(), 0.0);
                        }
                    }
                    // A folder in the trash is counted whole, as what emptying it frees.
                    if item.kind != Kind::Folder || item.trashed.is_some() {
                        p.label(gl, &room::size(item.size), cols[2], theme::DETAIL_EM * 0.9, theme::ink_detail(), 1.0);
                    }
                    p.label(gl, &room::when(item.modified.map(room::local), room::local(now)), cols[3], theme::DETAIL_EM * 0.9, theme::ink_detail(), 1.0);
                }
            }
        }
        p.unclip(gl);
        if content_h > area.h {
            let track = Rect::new(area.right() - theme::SCROLL_WIDTH, area.y + header, theme::SCROLL_WIDTH, area.h - header);
            room::scrollbar(p, gl, track, area.h, content_h, tab.scroll);
        }
        if let Some(at) = self.renaming_at() {
            let rect = self.rename_rect(at);
            if let Some(r) = self.win.renaming.as_mut() {
                p.fill(gl, rect.inset(-2.0), theme::ROW_RADIUS, theme::ground());
                r.field.draw(p, gl, rect);
            }
        }
    }

    fn paint_foot(&mut self, p: &mut Painter, gl: &spatiand_app::Gl, foot: Rect) {
        let tab = &self.win.tabs[self.win.active];
        // Something being done, as a bar.
        if let Some((what, done, total)) = tab.doing.values().next() {
            let bar = Rect::new(foot.right() - 360.0, foot.y + foot.h * 0.5 - 4.0, 360.0, 8.0);
            p.fill(gl, bar, 4.0, theme::scroll_track());
            if *total > 0 {
                p.fill(gl, Rect { w: bar.w * (*done as f32 / *total as f32).min(1.0), ..bar }, 4.0, room::TEAL);
            }
            let words = if *total > 0 { format!("{what}  {} of {}", room::size(*done), room::size(*total)) } else { what.clone() };
            look::status(p, gl, Rect { w: foot.w - 380.0, ..foot }, &words, false);
            return;
        }
        if let Some((what, at)) = &self.win.trouble {
            if at.elapsed() < TROUBLE_SHOWN {
                look::status(p, gl, foot, what, true);
                return;
            }
        }
        if let Some((what, at)) = &self.win.note {
            if at.elapsed() < NOTE_SHOWN {
                look::status(p, gl, foot, what, false);
                return;
            }
        }
        // The folder's own things, as Finder counts them: not what opened folders hold.
        let count = tab.shown.iter().filter(|&&i| tab.depth(i) == 0).count();
        let mut words = if count == 1 { "1 item".to_string() } else { format!("{count} items") };
        if !tab.selected.is_empty() {
            let size: u64 = tab.selected.iter().filter_map(|&i| tab.items.get(i)).filter(|i| i.kind != Kind::Folder).map(|i| i.size).sum();
            words += &format!(", {} chosen ({})", tab.selected.len(), room::size(size));
        }
        if let Some(free) = tab.free {
            words += &format!("    {} free", room::size(free));
        }
        if let Place::Remote(r, _) = &tab.place {
            let kind = self.remotes.iter().find(|x| x.name == *r).map(|x| kind_word(&x.kind)).unwrap_or_default();
            words += &format!("    {r}{}", if kind.is_empty() { String::new() } else { format!("  \u{b7}  {kind}") });
        }
        look::status(p, gl, foot, &words, false);
    }

    fn paint_overlay(&mut self, p: &mut Painter, gl: &spatiand_app::Gl, all: Rect) {
        let size = self.win.size;
        let storage = self.storage.clone();
        // Applications' pictures come from the worker: put on the GPU here, where it is.
        for (id, pixels) in self.opening.arrived.drain(..) {
            let texture = pixels.and_then(|(w, h, rgba)| p.texture(gl, &rgba, w, h).ok());
            self.opening.pictures.insert(id, texture);
        }
        match &mut self.win.overlay {
            Overlay::None => {}
            Overlay::Menu { menu, entries, .. } => {
                let mut rows: Vec<Row> = entries.iter().map(|(r, _)| r.clone()).collect();
                // "Open with": each application with its own picture, once it has come.
                for (row, (_, action)) in rows.iter_mut().zip(entries.iter()) {
                    if let Action::OpenWith(openwith::Choice::System(id)) = action {
                        if let Some(Some(picture)) = self.opening.pictures.get(id) {
                            row.picture = Some(*picture);
                        }
                    }
                }
                menu.draw(p, gl, &rows, Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32));
            }
            Overlay::Ask { what, field, ok, cancel } => {
                let pane = Rect::new(all.w * 0.5 - 380.0, all.h * 0.32, 760.0, 250.0);
                room::scrim(p, gl, all);
                room::glass(p, gl, pane, 24.0, 1.0);
                let mut inner = pane.inset(28.0);
                let title = match what {
                    Asking::NewFolder => "A new folder".to_string(),
                };
                p.label(gl, &title, inner.take_top(48.0), theme::TITLE_EM * 0.8, theme::ink(), 0.0);
                inner.take_top(10.0);
                field.draw(p, gl, inner.take_top(Field::HEIGHT));
                let mut buttons = inner.take_bottom(Button::HEIGHT);
                let w = 200.0;
                ok.draw(p, gl, Rect { x: buttons.right() - w, w, ..buttons }, if matches!(what, Asking::NewFolder) { "Make it" } else { "Rename" });
                buttons.w -= w + 12.0;
                cancel.draw(p, gl, Rect { x: buttons.right() - w, w, ..buttons }, "Cancel");
            }
            Overlay::Confirm { confirm, .. } => confirm.draw(p, gl, all),
            Overlay::Network { connect, close } => {
                let pane = Rect::new(all.w * 0.5 - 460.0, all.h * 0.22, 920.0, 440.0);
                room::scrim(p, gl, all);
                room::glass(p, gl, pane, 24.0, 1.0);
                let mut inner = pane.inset(30.0);
                p.label(gl, "Your remotes, for other apps", inner.take_top(50.0), theme::TITLE_EM * 0.8, theme::ink(), 0.0);
                let (_, h) = p.text(gl, "Spatiand's apps reach your remotes by themselves. Other apps reach them as a network folder (WebDAV) on this machine, which only this machine can open:", inner.x, inner.y, theme::DETAIL_EM, inner.w, theme::ink_detail());
                inner.take_top(h + 18.0);
                match &storage {
                    Some(storage) => {
                        let (url, user, token) = storage.dav_root();
                        for (what, value) in [("Address", url), ("Name", user), ("Password", token)] {
                            let line = inner.take_top(40.0);
                            p.label(gl, &what.to_uppercase(), Rect { w: 180.0, ..line }, theme::FOOTER_EM * 0.82, theme::ink_hint(), 0.0);
                            p.label(gl, &value, Rect { x: line.x + 180.0, w: line.w - 180.0, ..line }, theme::ROW_EM * 0.72, theme::ink(), 0.0);
                        }
                    }
                    None => {
                        p.label(gl, "The storage service is not running.", inner.take_top(40.0), theme::DETAIL_EM, room::trouble(), 0.0);
                    }
                }
                let mut buttons = inner.take_bottom(Button::HEIGHT);
                let w = 300.0;
                if cfg!(target_os = "macos") || cfg!(target_os = "linux") {
                    connect.draw(p, gl, Rect { x: buttons.right() - w, w, ..buttons }, if cfg!(target_os = "macos") { "Connect in Finder" } else { "Open in the file manager" });
                    buttons.w -= w + 12.0;
                }
                close.draw(p, gl, Rect { x: buttons.right() - 180.0, w: 180.0, ..buttons }, "Done");
            }
            Overlay::About { close } => {
                let pane = Rect::new(all.w * 0.5 - 460.0, all.h * 0.2, 920.0, 480.0);
                room::scrim(p, gl, all);
                room::glass(p, gl, pane, 24.0, 1.0);
                let mut inner = pane.inset(30.0);
                p.label(gl, "SpatiShelf", inner.take_top(50.0), theme::TITLE_EM * 0.8, theme::ink(), 0.0);
                let text = "Spatiand's file manager. Remotes are reached through Spatiand's storage service, which is built on rclone (MIT License, copyright Nick Craig-Wood and the rclone contributors). Films and pictures are read by FFmpeg (LGPL version 3), its https by BoringSSL (Apache 2.0, from SpatiMesh's Chromium).";
                let (_, h) = p.text(gl, text, inner.x, inner.y, theme::DETAIL_EM, inner.w, theme::ink_detail());
                inner.take_top(h);
                let buttons = inner.take_bottom(Button::HEIGHT);
                close.draw(p, gl, Rect { x: buttons.right() - 180.0, w: 180.0, ..buttons }, "Done");
            }
            Overlay::Setup(setup) => {
                let pane = Rect::new(SIDE + 8.0, BAR + 6.0, all.w - SIDE - 22.0, all.h - BAR - 20.0);
                p.fill(gl, pane.inset(-6.0), 22.0, { let mut g = theme::ground(); g[3] = 0.96; g });
                room::glass(p, gl, pane, 22.0, 0.6);
                setup.draw(p, gl, pane.inset(24.0));
            }
        }
    }

    /// How long the loop may sleep: a tab in flight is looked at often, a folder loading or
    /// something being done is drawn as it goes, a press, a drag or a rename waits on time; else
    /// until a trouble or a note goes from the foot, or a remote folder on show is listed again
    /// (no remote tells of its changes); else until something happens. What happens wakes it: the
    /// room, a tab's process (its output, watched), a later start (its socket, watched), and every
    /// answer of the worker's or of a long job's (the SDK's waker). It woke four times a second for
    /// nothing, and drew the window again each time (the owner saw it on 2026-12-04).
    fn next_wait(&self) -> Option<Duration> {
        if self.in_flight.is_some() {
            return Some(TabFlight::WAKE);
        }
        // A folder loading and something being done are drawn as they go, but for nobody in a
        // window put away (`Event::Away`): the work is the tabs' and the long jobs', whose word
        // wakes the loop itself, and it goes on.
        let away = |w: &Win| self.app.as_ref().is_some_and(|app| app.away(w.window));
        let animating = self.wins().any(|w| (!away(w) && w.tabs.iter().any(|t| matches!(t.state, State::Loading(_)) || !t.doing.is_empty())) || w.waiting());
        if animating {
            return Some(Duration::from_millis(33));
        }
        let now = Instant::now();
        let mut due: Option<Instant> = None;
        let mut at = |when: Instant| due = Some(due.map_or(when, |d| d.min(when)));
        for w in self.wins() {
            for (shown, (_, since)) in [(TROUBLE_SHOWN, &w.trouble), (NOTE_SHOWN, &w.note)].into_iter().filter_map(|(f, s)| s.as_ref().map(|s| (f, s))) {
                if *since + shown > now {
                    at(*since + shown);
                }
            }
            let tab = &w.tabs[w.active];
            if matches!(tab.place, Place::Remote(..)) && matches!(tab.state, State::Ready) {
                at(tab.polled + watch::REMOTE_EVERY);
            }
        }
        // A millisecond over, so that what is due is due when the wait ends.
        due.map(|at| at.saturating_duration_since(now) + Duration::from_millis(1))
    }

    /// A trouble or a note whose time at the foot is over goes, and the window is drawn again
    /// without it: the loop woke for that moment (`next_wait`).
    fn run_out(&mut self) {
        let now = Instant::now();
        if self.win.trouble.as_ref().is_some_and(|(_, at)| now >= *at + TROUBLE_SHOWN) {
            self.win.trouble = None;
            self.win.dirty = true;
        }
        if self.win.note.as_ref().is_some_and(|(_, at)| now >= *at + NOTE_SHOWN) {
            self.win.note = None;
            self.win.dirty = true;
        }
    }

    fn run(&mut self) -> Result<(), String> {
        loop {
            let wait = self.next_wait();
            for event in self.app().wait(wait)? {
                if !self.handle(event) || self.quitting {
                    log::info!("quit");
                    return Ok(());
                }
            }
            // Each window in hand in turn: what its tabs said, and what waits on time in it.
            for window in self.window_ids() {
                if self.bring(window) {
                    self.hear();
                }
            }
            self.answers();
            for window in self.window_ids() {
                if self.bring(window) {
                    self.tick();
                    self.run_out();
                }
            }
            self.flight();
            self.later_starts();
            if self.quitting {
                log::info!("quit");
                return Ok(());
            }
            for window in self.window_ids() {
                if self.bring(window) {
                    self.draw()?;
                }
            }
        }
    }
}

/// Whether a key held down does again what it did, for each repeat: what moves -- the cursor
/// (with Shift, what is chosen), the folder (up, back, forward), the tab in front -- and typing a
/// name to go to it. Nothing else is: what opens or closes a tab or a window (held, Command-T
/// opened a tab, a process, for every repeat, as SpatiQuill's did), what changes files (Delete
/// held sent file after file to the Trash, as each went and the cursor came to the next;
/// Command-D and -V made copy after copy), what opens them (an application started for every
/// repeat of Enter), and what is switched (hidden files shown and hidden again).
fn repeats(key: Key, m: Modifiers) -> bool {
    let command = m.logo || m.control;
    match key {
        Key::Up | Key::Left | Key::Right | Key::PageUp | Key::PageDown | Key::Home | Key::End => true,
        // With Command, Down opens and Backspace is to the Trash; alone, the cursor and up.
        Key::Down | Key::Backspace => !command,
        // The next tab, and back and forward.
        Key::Tab | Key::Char('[' | ']') if command => true,
        Key::Char(_) => !command && !m.alt,
        _ => false,
    }
}

fn side_row_at(list: &List, x: f32, y: f32) -> Option<usize> {
    // The list says which row it chose only on a click: for a right-click it is asked which
    // row it drew there. (This once worked the row out again from the list's top and a count
    // of rows scrolled past that nothing ever set: with the side list scrolled -- more places
    // and remotes than fit -- a right-click on a remote was taken for a row further up, a
    // place, whose menu has no "Forget". The owner, 2026-12-03: "Right click only give me
    // 'Open in new tab' not give forget".)
    list.row_under(x, y)
}

/// The list's columns: name, kind, size, date. In the trash (`wide`) the second is where each
/// thing came from, and wider.
fn list_columns(rect: Rect, wide: bool) -> [Rect; 4] {
    let (kind_w, size_w, date_w) = (if wide { 400.0 } else { 170.0 }, 140.0, 200.0);
    // The last column ends short of the edge, clear of the scroll bar.
    let name_w = rect.w - kind_w - size_w - date_w - 56.0;
    let mut x = rect.x + 10.0;
    let mut out = [Rect::default(); 4];
    for (i, w) in [name_w, kind_w, size_w, date_w].into_iter().enumerate() {
        out[i] = Rect::new(x, rect.y, w, rect.h);
        x += w + 10.0;
    }
    out
}

/// How far in each step into an opened folder is, and the width the triangle takes.
const INDENT: f32 = 30.0;
const DISCLOSURE: f32 = 44.0;

/// A line of the list at `depth`: its triangle (a folder's), its picture and its name, within
/// the name's column; the other columns are where they are on every line.
fn list_layout(rect: Rect, depth: usize, wide: bool) -> (Rect, Rect, Rect) {
    let cols = list_columns(rect, wide);
    let x = cols[0].x + depth as f32 * INDENT;
    let triangle = Rect::new(x - 6.0, rect.y, DISCLOSURE, rect.h);
    let face = Rect::new(x + DISCLOSURE - 4.0, rect.y + 7.0, rect.h - 14.0, rect.h - 14.0);
    let name = Rect { x: face.right() + 14.0, w: (cols[0].right() - face.right() - 14.0).max(0.0), ..cols[0] };
    (triangle, face, name)
}

/// Where a thing in the trash came from, as its folder, the home folder written `~`.
fn origin_folder(trashed: &proto::Trashed) -> String {
    let Some(origin) = trashed.origin.as_deref() else { return "not known".into() };
    let folder = std::path::Path::new(origin).parent().map(|p| proto::shown(&p.to_string_lossy()).into_owned()).unwrap_or_default();
    match home().map(|h| h.to_string_lossy().into_owned()) {
        Some(h) if folder == h => "~".into(),
        Some(h) if folder.starts_with(&format!("{h}/")) => format!("~{}", &folder[h.len()..]),
        _ => folder,
    }
}

fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// The pictures of things listed again unchanged (the same name, size and date), at their
/// numbers in the new listing; and which of those were asked for.
fn keep_pictures(old: &[Item], new: &[Item], pictures: &mut HashMap<usize, Texture>, asked: &mut HashSet<usize>) -> (HashMap<usize, Texture>, HashSet<usize>) {
    let key = |i: &Item| (i.name.clone(), i.size, i.modified);
    let at: HashMap<_, usize> = new.iter().enumerate().map(|(n, i)| (key(i), n)).collect();
    let (mut kept, mut kept_asked) = (HashMap::new(), HashSet::new());
    for (old_index, item) in old.iter().enumerate() {
        if let Some(&n) = at.get(&key(item)) {
            if let Some(t) = pictures.remove(&old_index) {
                kept.insert(n, t);
                if asked.remove(&old_index) {
                    kept_asked.insert(n);
                }
            }
        }
    }
    (kept, kept_asked)
}

/// Remotes whose deletions go to their own trash, as rclone has them by default: what a
/// deletion there says.
fn remote_trash(kind: &str) -> Option<&'static str> {
    match kind {
        "drive" => Some("Google Drive's own trash"),
        "onedrive" => Some("OneDrive's recycle bin"),
        "box" => Some("Box's trash"),
        "pcloud" => Some("pCloud's trash"),
        "mega" => Some("MEGA's rubbish bin"),
        "dropbox" => Some("Dropbox's deleted files"),
        _ => None,
    }
}

fn kind_word(kind: &str) -> String {
    match kind {
        "drive" => "Google Drive",
        "dropbox" => "Dropbox",
        "onedrive" => "OneDrive",
        "webdav" => "WebDAV",
        "sftp" => "SFTP",
        "smb" => "SMB",
        "s3" => "S3",
        "ftp" => "FTP",
        "alias" => "Folder",
        "local" => "Disk",
        "iclouddrive" => "iCloud",
        "protondrive" => "Proton",
        "box" => "Box",
        "pcloud" => "pCloud",
        "mega" => "MEGA",
        "b2" => "B2",
        other => other,
    }
    .to_string()
}

/// Open with whatever this machine opens it with, its output logged or not (see
/// [`detached_unlogged`]).
fn native_open(what: &str, logged: bool) -> Result<(), String> {
    let mut command = if cfg!(target_os = "macos") {
        Command::new("open")
    } else if cfg!(target_os = "android") {
        return Err("opening in Android's own apps is not possible from here yet".into());
    } else {
        Command::new("xdg-open")
    };
    command.arg(what);
    if logged {
        detached(command)
    } else {
        detached_unlogged(command)
    }
}

/// Put the remotes' network folder in the native file manager. What is then said to the buddy.
fn connect_network_folder(url: &str, user: &str, token: &str) -> Result<&'static str, String> {
    let (words, script) = network_folder(cfg!(target_os = "macos"), url, user, token);
    match script {
        Some(script) => {
            let mut command = Command::new(&words[0]);
            command.args(&words[1..]);
            told_unlogged(command, script)?;
            Ok("Connecting the network folder\u{2026}")
        }
        None => {
            native_open(&words[0], false)?;
            Ok("When the file manager asks for the password, it is the one shown here.")
        }
    }
}

/// How the native file manager is given the network folder: a command line, which never has the
/// password in it (any user of the machine can read one), and what is said to it on its standard
/// input. Finder is told by a script, read from there. A Linux file manager takes an address and
/// nothing beside it, so it is given the address without the password, and asks for it.
fn network_folder(mac: bool, url: &str, user: &str, token: &str) -> (Vec<String>, Option<String>) {
    if mac {
        let script = format!("tell application \"Finder\" to mount volume \"{url}\" as user name \"{user}\" with password \"{token}\"\n");
        return (vec!["osascript".into(), "-".into()], Some(script));
    }
    (vec![url.replacen("http://", &format!("webdav://{user}@"), 1)], None)
}

thread_local! {
    static SIDE_LABELS: std::cell::RefCell<Vec<Row>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn main() {
    // In OS strings: a folder's name need not be UTF-8, and `args` panics on one that is not.
    let first = std::env::args_os().nth(1);
    if first.as_deref() == Some(std::ffi::OsStr::new("--tab")) {
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
        if let Err(e) = tab::run() {
            eprintln!("spatishelf tab: {e}");
            std::process::exit(1);
        }
        return;
    }
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let start = first.as_deref().map(asked_place).unwrap_or_else(home_place);
    // Already running in this room: that SpatiShelf opens the window -- every window of
    // SpatiShelf's is one process's, so that a tab can be dragged from one to another, as
    // SpatiQuill's are (the SDK's `instance`).
    let listener = match instance::start("spatishelf", place_given(&start).as_deref()) {
        instance::Start::HandedOver => {
            log::info!("SpatiShelf is already running; it opens the window");
            return;
        }
        instance::Start::Runs(listener) => listener,
    };
    let run = || -> Result<(), String> {
        let mut app = App::connect("id.prasetya.spatiand.spatishelf")?;
        let waker = app.waker();
        let (jobs, answer, done) = {
            let waker = waker.clone();
            worker(move || waker.wake())
        };
        let tab = ShelfTab::spawn(1, start)?;
        app.watch(tab.stdout.as_raw_fd());
        if let Some(fd) = listener.as_ref().map(instance::Listener::fd) {
            app.watch(fd);
        }
        let window = app.open("SpatiShelf", WINDOW);
        let mut shelf = Shelf {
            app: Some(app),
            painter: None,
            win: Win::new(window, 0, vec![tab]),
            others: Vec::new(),
            next_window: 1,
            next_tab: 1,
            in_flight: None,
            listener,
            view: View::Grid,
            hidden: false,
            storage: None,
            remotes: Vec::new(),
            jobs,
            answer,
            done,
            waker: Some(waker),
            side_rows: Vec::new(),
            clipboard: None,
            next_op: 1,
            sort: (SortBy::Name, false),
            dropped: Vec::new(),
            opening: opening::Opening::new(openwith::Always::load()),
            quitting: false,
            forgotten: Vec::new(),
        };
        shelf.rebuild_side();
        shelf.connect();
        let ended = shelf.run();
        // Its socket goes first: a start from now on runs itself, rather than hand its window to
        // this one, which is going and would never open it, while the tabs are ended.
        shelf.listener = None;
        for tab in shelf.every_tab() {
            tab.end();
        }
        ended
    };
    if let Err(e) = run() {
        log::error!("{e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The service's password is on no command line: Finder's script is read from standard input,
    /// and a Linux file manager is given the address without it. What is said on it arrives.
    #[test]
    fn the_network_folders_password_is_on_no_command_line() {
        let (url, token) = ("http://127.0.0.1:47731/dav/", "made-up-t0k");
        let (words, script) = network_folder(true, url, "spatiand", token);
        assert_eq!(words, ["osascript", "-"]);
        assert!(script.unwrap().contains("with password \"made-up-t0k\""));
        let (words, script) = network_folder(false, url, "spatiand", token);
        assert_eq!((words, script), (vec!["webdav://spatiand@127.0.0.1:47731/dav/".to_string()], None));

        let told = std::env::temp_dir().join(format!("spatishelf-told-{}", std::process::id()));
        let mut command = Command::new("sh");
        command.args(["-c", "cat > \"$1.part\" && mv \"$1.part\" \"$1\"", "sh"]).arg(&told);
        told_unlogged(command, "said on its input".into()).unwrap();
        let until = Instant::now() + Duration::from_secs(20);
        while !told.exists() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(std::fs::read_to_string(&told).unwrap(), "said on its input");
        let _ = std::fs::remove_file(&told);
    }

    fn item(name: &str, kind: Kind, size: u64, modified: i64) -> Item {
        Item { name: name.into(), kind, size, modified: Some(modified), hidden: false, trashed: None }
    }

    #[test]
    fn names_in_a_persons_order() {
        let mut names = vec!["chapter 10", "Chapter 2", "chapter 1", "b", "A", "x09", "x9", "x10"];
        names.sort_by(|a, b| natural(a, b));
        assert_eq!(names, ["A", "b", "chapter 1", "Chapter 2", "chapter 10", "x09", "x9", "x10"]);
    }

    #[test]
    fn folders_first_however_sorted() {
        let items = [item("z", Kind::Folder, 0, 1), item("big", Kind::Film, 900, 5), item("a", Kind::Document, 10, 9)];
        let order = |by: SortBy| {
            let mut shown: Vec<usize> = (0..items.len()).collect();
            shown.sort_by(|&a, &b| by.order(&items[a], &items[b]));
            shown.into_iter().map(|i| items[i].name.as_str()).collect::<Vec<_>>()
        };
        assert_eq!(order(SortBy::Name), ["z", "a", "big"]);
        assert_eq!(order(SortBy::Size), ["z", "big", "a"]);
        assert_eq!(order(SortBy::Modified), ["z", "a", "big"]);
    }

    /// What SpatiShelf starts on its own says what it says into the apps' log, under its name:
    /// a crash of it leaves a trace. One with a password in what it is given says nothing there.
    /// Run in a process of its own, with a home of its own (the log is found by `HOME`).
    #[test]
    fn a_started_programs_output_goes_to_the_apps_log() {
        const ALONE: &str = "SPATISHELF_TEST_DETACHED_HOME";
        let Some(home) = std::env::var_os(ALONE).map(PathBuf::from) else {
            let home = std::env::temp_dir().join(format!("spatishelf-detached-{}", std::process::id()));
            std::fs::create_dir_all(&home).unwrap();
            let out = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "tests::a_started_programs_output_goes_to_the_apps_log", "--test-threads=1"])
                .env(ALONE, &home)
                .env("HOME", &home)
                .output()
                .unwrap();
            let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            let _ = std::fs::remove_dir_all(&home);
            assert!(out.status.success() && said.contains("1 passed"), "{said}");
            return;
        };
        let mut command = Command::new("sh");
        command.args(["-c", "echo out-of-the-child; echo complaint-of-the-child >&2"]);
        detached(command).unwrap();
        let mut quiet = Command::new("sh");
        quiet.args(["-c", "echo secret-of-the-child >&2"]);
        detached_unlogged(quiet).unwrap();
        let log = home.join(".local/share/spatiand-apps.log");
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut text = String::new();
        while std::time::Instant::now() < until && !text.contains("complaint-of-the-child") {
            std::thread::sleep(std::time::Duration::from_millis(50));
            text = std::fs::read_to_string(&log).unwrap_or_default();
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
        let text = std::fs::read_to_string(&log).unwrap_or_default();
        assert!(text.contains("=== sh ===") && text.contains("out-of-the-child") && text.contains("complaint-of-the-child"), "{text}");
        assert!(!text.contains("secret-of-the-child"), "{text}");
    }
}

/// How SpatiShelf keeps its windows and their tabs: a tab moved from one window to another, a
/// window its last tab leaves, the tab in front, what may not move, and answers that belong to
/// one window. With no room: windows by made-up numbers, nothing asked of the room, and each
/// tab's process a `cat` of its own, so that what is moved is a real process.
#[cfg(test)]
mod window_tests {
    use super::*;

    fn tab(id: u64, folder: &str) -> ShelfTab {
        let child = Command::new("cat").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().expect("cat, as a tab's process");
        ShelfTab::of(id, child, Place::Local(folder.into())).expect("a tab")
    }

    fn window(n: u32) -> WindowId {
        WindowId::numbered(n)
    }

    /// Windows 1, 2, ... opened in that order, each with its tabs, the first in hand.
    fn shelf(windows: Vec<Vec<ShelfTab>>) -> Shelf {
        let count = windows.len() as u64;
        let mut wins = windows.into_iter().enumerate().map(|(n, tabs)| Win::new(window(n as u32 + 1), n as u64, tabs));
        let win = wins.next().expect("a window");
        let (jobs, _) = channel();
        let (answer, done) = channel();
        Shelf {
            app: None,
            painter: None,
            win,
            others: wins.collect(),
            next_window: count,
            next_tab: 100,
            in_flight: None,
            listener: None,
            view: View::Grid,
            hidden: false,
            storage: None,
            remotes: Vec::new(),
            jobs,
            answer,
            done,
            waker: None,
            side_rows: Vec::new(),
            clipboard: None,
            next_op: 1,
            sort: (SortBy::Name, false),
            dropped: Vec::new(),
            opening: opening::Opening::new(openwith::Always::default()),
            quitting: false,
            forgotten: Vec::new(),
        }
    }

    fn win(shelf: &Shelf, n: u32) -> &Win {
        shelf.win_ref(window(n)).expect("that window")
    }

    fn win_mut(shelf: &mut Shelf, n: u32) -> &mut Win {
        shelf.wins_mut().find(|w| w.window == window(n)).expect("that window")
    }

    /// A window's tabs by their numbers, and the one in front.
    fn tabs(shelf: &Shelf, n: u32) -> (Vec<u64>, u64) {
        let w = win(shelf, n);
        (w.tabs.iter().map(|t| t.id).collect(), w.tabs[w.active].id)
    }

    fn the_tab(shelf: &Shelf, id: u64) -> &ShelfTab {
        shelf.wins().flat_map(|w| w.tabs.iter()).find(|t| t.id == id).expect("that tab")
    }

    /// Every tab's process ended, as SpatiShelf ends them.
    fn end(mut shelf: Shelf) {
        for tab in shelf.every_tab() {
            let _ = tab.child.kill();
            let _ = tab.child.wait();
        }
    }

    #[test]
    fn a_tab_moved_to_another_window_keeps_its_process_and_all_it_holds() {
        let mut shelf = shelf(vec![vec![tab(1, "/a"), tab(2, "/b"), tab(3, "/c")], vec![tab(4, "/d")]]);
        shelf.win.active = 1;
        {
            let t = &mut shelf.win.tabs[1];
            t.selected = [3, 5].into_iter().collect();
            t.cursor = 4;
            t.scroll = 120.0;
            t.filter = "jpg".into();
            t.back.push(Place::Local("/".into()));
            t.unfinished.insert(9, "a copy");
            t.doing.insert(9, ("Copying".into(), 10, 100));
        }
        let pid = the_tab(&shelf, 2).child.id();
        assert!(shelf.move_tab(2, window(2), Some(0)));
        // Out of the first window, the one after it in front there; first on the second's bar,
        // in front, and that window in hand.
        assert_eq!(tabs(&shelf, 1), (vec![1, 3], 3));
        assert_eq!(tabs(&shelf, 2), (vec![2, 4], 2));
        assert_eq!(shelf.win.window, window(2));
        let moved = the_tab(&shelf, 2);
        assert_eq!(moved.child.id(), pid, "the same process");
        assert_eq!(moved.place, Place::Local("/b".into()));
        assert_eq!(moved.selected, [3, 5].into_iter().collect());
        assert_eq!((moved.cursor, moved.scroll, moved.filter.as_str()), (4, 120.0, "jpg"));
        assert_eq!(moved.back, [Place::Local("/".into())]);
        assert_eq!(moved.unfinished.get(&9), Some(&"a copy"), "a copy going on goes with it");
        assert!(moved.doing.contains_key(&9));
        // Where it is dropped along the bar, and the end when that is past it.
        assert!(shelf.move_tab(3, window(2), Some(1)));
        assert_eq!(tabs(&shelf, 2), (vec![2, 3, 4], 3));
        assert!(shelf.move_tab(2, window(1), Some(99)));
        assert_eq!(tabs(&shelf, 1), (vec![1, 2], 2));
        end(shelf);
    }

    #[test]
    fn the_window_its_last_tab_leaves_is_closed_and_its_tabs_go_on() {
        let mut shelf = shelf(vec![vec![tab(1, "/a")], vec![tab(2, "/b")], vec![tab(3, "/c")]]);
        assert!(shelf.move_tab(1, window(2), None));
        assert_eq!(shelf.window_ids(), [window(2), window(3)], "the first window is gone");
        assert_eq!(tabs(&shelf, 2), (vec![2, 1], 1));
        assert!(!shelf.quitting);
        // From a window not in hand, into one not in hand.
        shelf.bring(window(2));
        assert!(shelf.move_tab(3, window(2), Some(0)));
        assert_eq!(shelf.window_ids(), [window(2)]);
        assert_eq!(tabs(&shelf, 2), (vec![3, 2, 1], 3));
        for id in [1, 2, 3] {
            assert!(the_tab(&shelf, id).child.id() > 0);
        }
        end(shelf);
    }

    #[test]
    fn a_tab_is_not_dropped_into_the_window_it_is_in_nor_moved_when_it_is_gone() {
        let mut shelf = shelf(vec![vec![tab(1, "/a"), tab(2, "/b")], vec![tab(3, "/c")]]);
        assert!(!shelf.move_tab(1, window(1), Some(1)));
        assert_eq!(tabs(&shelf, 1), (vec![1, 2], 1), "once, where it was");
        assert!(!shelf.move_tab(99, window(2), None));
        assert!(!shelf.move_tab(1, window(7), None), "no such window");
        assert_eq!(tabs(&shelf, 2), (vec![3], 3));
        assert_eq!(shelf.window_ids().len(), 2);
        end(shelf);
    }

    #[test]
    fn the_tab_in_front_stays_in_front_when_another_leaves() {
        let mut shelf = shelf(vec![vec![tab(1, "/a"), tab(2, "/b"), tab(3, "/c")], vec![tab(4, "/d")]]);
        shelf.win.active = 2;
        assert!(shelf.move_tab(1, window(2), None));
        assert_eq!(tabs(&shelf, 1), (vec![2, 3], 3));
        // The last one, in front, going: the one before it comes.
        assert!(shelf.move_tab(3, window(2), None));
        assert_eq!(tabs(&shelf, 1), (vec![2], 2));
        let w = win(&shelf, 1);
        assert_eq!(w.active, 0);
        end(shelf);
    }

    #[test]
    fn what_is_open_over_a_window_keeps_tabs_out_of_it_and_in_it_but_a_menu_closes() {
        let mut shelf = shelf(vec![vec![tab(1, "/a"), tab(2, "/b")], vec![tab(3, "/c")]]);
        let question = || Overlay::Confirm { confirm: Confirm::careful("Close this tab?", "Close", "Cancel"), action: Action::CloseTab(3) };
        win_mut(&mut shelf, 2).overlay = question();
        assert!(!shelf.move_tab(1, window(2), None), "not into a window asking");
        win_mut(&mut shelf, 2).overlay = Overlay::None;
        win_mut(&mut shelf, 1).overlay = question();
        assert!(!shelf.move_tab(1, window(2), None), "not out of one");
        win_mut(&mut shelf, 1).overlay = Overlay::Setup(Box::new(Setup::new()));
        assert!(!shelf.move_tab(1, window(2), None), "not out of the add-remote screen's");
        win_mut(&mut shelf, 1).overlay = Overlay::None;
        // Files being dragged from it: their targets are its tabs by their places.
        let drag = hand::Drag { items: vec![Place::Local("/a/x".into())], from: Place::Local("/a".into()), spring: tree::Spring::default(), kind: Kind::Document, picture: None, target: None, over_tab: None, held: Modifiers::default(), in_room: true };
        win_mut(&mut shelf, 1).drag = Some(drag);
        assert!(!shelf.move_tab(1, window(2), None), "not while files are dragged from it");
        win_mut(&mut shelf, 1).drag = None;
        assert_eq!((tabs(&shelf, 1).0, tabs(&shelf, 2).0), (vec![1, 2], vec![3]));
        // A menu is closed, and the tab comes.
        win_mut(&mut shelf, 2).overlay = Overlay::Menu { menu: Menu::new((10.0, 10.0)), entries: Vec::new(), chosen: Vec::new() };
        assert!(shelf.move_tab(1, window(2), None));
        assert!(matches!(win(&shelf, 2).overlay, Overlay::None));
        assert_eq!(tabs(&shelf, 2), (vec![3, 1], 1));
        end(shelf);
    }

    #[test]
    fn a_name_being_typed_over_goes_with_its_tab_s_window_and_stays_in_another() {
        let mut shelf = shelf(vec![vec![tab(1, "/a"), tab(2, "/b")], vec![tab(3, "/c")]]);
        let renaming = |tab: u64| hand::Renaming { tab, name: "x".into(), place: Place::Local("/a/x".into()), field: Field::default() };
        shelf.win.renaming = Some(renaming(1));
        assert!(shelf.move_tab(2, window(2), None));
        assert!(win(&shelf, 1).renaming.as_ref().is_some_and(|r| r.tab == 1), "another tab's rename stays");
        win_mut(&mut shelf, 1).renaming = Some(renaming(1));
        assert!(shelf.move_tab(1, window(2), None));
        assert!(win(&shelf, 2).renaming.is_none());
        end(shelf);
    }

    #[test]
    fn command_m_takes_the_tab_in_front_to_the_next_window_in_the_order_they_were_opened() {
        let mut shelf = shelf(vec![vec![tab(1, "/a"), tab(2, "/b")], vec![tab(3, "/c")], vec![tab(4, "/d")]]);
        shelf.tab_away();
        assert_eq!(tabs(&shelf, 2), (vec![3, 1], 1));
        // From the last window opened, round to the first; from the first, on to the second.
        shelf.bring(window(3));
        shelf.tab_away();
        assert!(shelf.win_ref(window(3)).is_none(), "its only tab gone, the window is");
        assert_eq!(tabs(&shelf, 1), (vec![2, 4], 4));
        end(shelf);
        // The only tab of the only window: it is a window of its own already.
        let mut alone = self::shelf(vec![vec![tab(5, "/e")]]);
        alone.tab_away();
        assert_eq!(alone.window_ids(), [window(1)]);
        assert_eq!(tabs(&alone, 1), (vec![5], 5));
        end(alone);
    }

    #[test]
    fn a_tab_torn_off_lands_on_the_window_the_pointer_comes_into_and_its_only_tab_stays_home() {
        let mut shelf = shelf(vec![vec![tab(1, "/a"), tab(2, "/b")], vec![tab(3, "/c")]]);
        // Held, dragged far off its bar (never drawn: from nothing) and let go of.
        shelf.win.bar.hold(2, (10.0, 10.0));
        assert_eq!(shelf.win.bar.drag(500.0, 500.0), None);
        shelf.tab_let_go();
        assert_eq!(shelf.in_flight.map(|f| (f.tab, f.from)), Some((2, window(1))));
        // The pointer moving on in its own window takes it nowhere.
        assert!(shelf.handle(Event::PointerMoved { window: window(1), x: 400.0, y: 400.0 }));
        assert!(shelf.in_flight.is_some());
        // Into the other window: dropped there.
        assert!(shelf.handle(Event::PointerMoved { window: window(2), x: 400.0, y: 30.0 }));
        assert!(shelf.in_flight.is_none());
        assert_eq!(tabs(&shelf, 2), (vec![3, 2], 2));
        assert_eq!(tabs(&shelf, 1), (vec![1], 1));
        // A window's only tab let go of and taken by no window stays the window it is.
        shelf.bring(window(1));
        shelf.win.bar.hold(1, (10.0, 10.0));
        shelf.win.bar.drag(500.0, 500.0);
        shelf.tab_let_go();
        shelf.in_flight = shelf.in_flight.map(|f| TabFlight { at: Instant::now() - Duration::from_millis(700), ..f });
        shelf.flight();
        assert!(shelf.in_flight.is_none());
        assert_eq!(tabs(&shelf, 1), (vec![1], 1));
        end(shelf);
        // The only tab of the only window has nowhere to go.
        let mut alone = self::shelf(vec![vec![tab(5, "/e")]]);
        alone.win.bar.hold(5, (10.0, 10.0));
        alone.win.bar.drag(500.0, 500.0);
        alone.tab_let_go();
        assert!(alone.in_flight.is_none());
        end(alone);
    }

    /// A tab dropped on a window is dropped by the pointer coming into it; a click there at once,
    /// before the pointer moved again, was taken where the pointer was last in that window.
    #[test]
    fn the_pointer_is_where_a_tab_landed_for_a_click_straight_after() {
        let mut shelf = shelf(vec![vec![tab(1, "/a"), tab(2, "/b")], vec![tab(3, "/c")]]);
        // Last in the second window over its files.
        assert!(shelf.handle(Event::PointerMoved { window: window(2), x: 700.0, y: 500.0 }));
        shelf.bring(window(1));
        shelf.win.bar.hold(2, (10.0, 10.0));
        shelf.win.bar.drag(500.0, 500.0);
        shelf.tab_let_go();
        assert!(shelf.handle(Event::PointerMoved { window: window(2), x: 250.0, y: 30.0 }));
        assert_eq!(tabs(&shelf, 2), (vec![3, 2], 2), "landed");
        assert_eq!(win(&shelf, 2).pointer, (250.0, 30.0));
        end(shelf);
    }

    #[test]
    fn a_closed_window_ends_its_tabs_and_the_last_one_closed_is_the_end() {
        let mut shelf = shelf(vec![vec![tab(1, "/a"), tab(2, "/b")], vec![tab(3, "/c")]]);
        shelf.in_flight = Some(TabFlight::new(2, window(1)));
        shelf.close_window(window(1));
        assert_eq!(shelf.window_ids(), [window(2)]);
        assert_eq!(shelf.win.window, window(2), "another window in hand");
        assert!(shelf.in_flight.is_none(), "its tab on its way is no more");
        assert!(!shelf.quitting);
        shelf.close_window(window(2));
        assert!(shelf.quitting, "the last window is SpatiShelf");
        end(shelf);
    }

    #[test]
    fn an_answer_for_one_window_is_heard_in_it_and_one_for_a_window_gone_by_none() {
        let mut shelf = shelf(vec![vec![tab(1, "/a")], vec![tab(2, "/b")]]);
        let (tell, done) = channel();
        shelf.done = done;
        tell.send(Done::TrashCounted(window(2), 0, 0)).unwrap();
        tell.send(Done::TrashCounted(window(9), 0, 0)).unwrap();
        shelf.answers();
        assert!(win(&shelf, 2).note.as_ref().is_some_and(|(said, _)| said == "The Trash is empty."));
        assert!(win(&shelf, 1).note.is_none());
        end(shelf);
    }

    /// A name being typed over in a window a tab is dropped on was left running unseen: the keys
    /// went into a field no longer drawn, and the next Enter renamed a file in a tab not on show.
    /// It is ended as a click elsewhere ends it, the name typed taken.
    #[test]
    fn a_tab_dropped_on_a_window_ends_the_name_being_typed_there() {
        let mut shelf = shelf(vec![vec![tab(1, "/a"), tab(2, "/b")], vec![tab(3, "/c")]]);
        let mut field = Field::default();
        field.set("y.txt");
        win_mut(&mut shelf, 2).renaming = Some(hand::Renaming { tab: 3, name: "x.txt".into(), place: Place::Local("/c/x.txt".into()), field });
        let op = shelf.next_op;
        assert!(shelf.move_tab(1, window(2), None));
        assert!(win(&shelf, 2).renaming.is_none(), "no name typed over in a tab not on show");
        assert_eq!(shelf.next_op, op + 1, "the name typed is taken, once");
        assert_eq!(the_tab(&shelf, 3).land_on.as_deref(), Some("y.txt"));
        // A key now is the folder's, and renames nothing.
        assert!(shelf.handle(key_in(2, Key::Escape, 1, false, Modifiers::default())));
        assert_eq!(shelf.next_op, op + 1);
        end(shelf);
    }

    /// The filter field is the window's, the words each tab's own: a tab come in front -- from
    /// another window, or chosen on the bar -- was shown the words typed for the tab before, the
    /// field still being typed into, and what was typed next filtered it by them.
    #[test]
    fn the_filter_field_shows_the_words_of_the_tab_in_front() {
        let mut shelf = shelf(vec![vec![tab(1, "/a"), tab(2, "/b")], vec![tab(3, "/c")]]);
        {
            // "jpg" being typed in the second window, for its tab.
            let w = win_mut(&mut shelf, 2);
            w.filtering = true;
            w.filter_field.focused = true;
            w.filter_field.set("jpg");
            w.tabs[0].filter = "jpg".into();
            w.filter_of = Some(3);
        }
        win_mut(&mut shelf, 1).tabs[0].filter = "png".into();
        let shown = |shelf: &Shelf| {
            let w = win(shelf, 2);
            (w.filtering, w.filter_field.focused, w.filter_field.text.clone())
        };
        let moved = |shelf: &mut Shelf| assert!(shelf.handle(Event::PointerMoved { window: window(2), x: 600.0, y: 600.0 }));
        assert!(shelf.move_tab(1, window(2), None));
        moved(&mut shelf);
        assert_eq!(shown(&shelf), (false, false, "png".to_string()), "the tab come in front brings its own words");
        assert_eq!(the_tab(&shelf, 3).filter, "jpg", "the one behind keeps its own");
        // Typed now, a letter goes to a name, not to the filter.
        assert!(shelf.handle(key_in(2, Key::Char('x'), 45, false, Modifiers::default())));
        assert_eq!((the_tab(&shelf, 1).filter.as_str(), the_tab(&shelf, 3).filter.as_str()), ("png", "jpg"));
        // The first tab chosen again: its words again.
        win_mut(&mut shelf, 2).active = 0;
        moved(&mut shelf);
        assert_eq!(shown(&shelf), (false, false, "jpg".to_string()));
        // Gone to another folder, which has none: the field shows none.
        win_mut(&mut shelf, 2).tabs[0].go(Place::Local("/c/d".into()), true);
        moved(&mut shelf);
        assert_eq!(shown(&shelf), (false, false, String::new()));
        end(shelf);
    }

    /// The loop sleeps until something happens: a job's answer wakes it, as it is sent; with
    /// nothing to show changing, it sleeps for ever (it woke four times a second and drew the
    /// window each time); a trouble at the foot is a moment to wake for, and goes then.
    #[test]
    fn an_answer_wakes_the_loop_and_an_idle_shelf_sleeps() {
        let (woke, woken) = channel();
        let (jobs, _, done) = worker(move || {
            let _ = woke.send(());
        });
        jobs.send(Box::new(|| Done::Remotes(Ok(Vec::new())))).unwrap();
        woken.recv_timeout(Duration::from_secs(5)).expect("the answer woke the loop");
        assert!(matches!(done.try_recv(), Ok(Done::Remotes(Ok(_)))), "and was there to be had when it did");
        let mut shelf = shelf(vec![vec![tab(1, "/a")]]);
        shelf.win.tabs[0].state = State::Ready;
        assert_eq!(shelf.next_wait(), None, "nothing due: no timeout at all");
        // The tab's stand-in process (`cat`) says back what the tab asked of it at its start, a
        // moment later: all of that is taken first. Where it came just before `hear` below, that
        // was "something heard" -- one run of some dozens, and more of them on a busy machine.
        let asked = proto::encode_to_tab(&ToTab::Go(Place::Local("/a".into()))).len();
        let (mut said, began) = (0, Instant::now());
        while said < asked {
            assert!(began.elapsed() < Duration::from_secs(10), "the stand-in said {said} of {asked} bytes back");
            match shelf.win.tabs[0].stdout.read(&mut [0u8; 4096]) {
                Ok(n) => said += n,
                Err(_) => std::thread::sleep(Duration::from_millis(1)),
            }
        }
        // Nothing heard from the tab: the window is not drawn again for it.
        shelf.win.dirty = false;
        shelf.hear();
        assert!(!shelf.win.dirty, "drawn again with nothing heard");
        shelf.fail("The folder could not be read.");
        let wait = shelf.next_wait().expect("the trouble's end is due");
        assert!(wait > TROUBLE_SHOWN - Duration::from_secs(1) && wait <= TROUBLE_SHOWN + Duration::from_millis(1), "{wait:?}");
        shelf.win.trouble.as_mut().unwrap().1 -= TROUBLE_SHOWN;
        shelf.win.dirty = false;
        shelf.run_out();
        assert!(shelf.win.trouble.is_none() && shelf.win.dirty, "the trouble went, and the foot is drawn without it");
        assert_eq!(shelf.next_wait(), None);
        end(shelf);
    }

    /// Adding a remote waits as long as its server takes -- a browser's sign-in ten minutes, an
    /// address 45 s -- and every window's other jobs waited behind it on the one worker: another
    /// window's add-remote screen stayed loading, its "Empty the Trash?" never came. Here the
    /// service takes the question and never answers, and another window's job is done all the
    /// same.
    #[test]
    fn a_remote_being_added_keeps_no_other_job_waiting() {
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut shelf = shelf(vec![vec![tab(1, "/a")], vec![tab(2, "/b")]]);
        (shelf.jobs, shelf.answer, shelf.done) = worker(|| {});
        shelf.storage = Some(Storage::at(silent.local_addr().unwrap().port(), "token"));
        shelf.win.overlay = Overlay::Setup(Box::new(Setup::new()));
        let address = spatiand_storage::address::Address::parse("smb://nas/share").unwrap();
        shelf.configure(setup::Want::Connect { name: "share".into(), address });
        let other = window(2);
        shelf.jobs.send(Box::new(move || Done::TrashCounted(other, 0, 0))).unwrap();
        let heard = shelf.done.recv_timeout(Duration::from_secs(5));
        assert!(matches!(heard, Ok(Done::TrashCounted(w, ..)) if w == other), "the other window's job is done meanwhile");
        drop(silent);
        end(shelf);
    }

    /// The add-remote screen's answers. One for a window closed meanwhile was dropped whole, and
    /// the other windows never listed the remote made; one for a screen closed meanwhile (Escape
    /// while it connects) closed whatever was open instead -- another add-remote screen, a
    /// question -- and was said by the name in the screen open then, or none.
    #[test]
    fn the_add_remote_screen_s_answers_go_to_that_screen_and_the_remotes_are_listed_again() {
        let mut shelf = shelf(vec![vec![tab(1, "/a")], vec![tab(2, "/b")]]);
        let (jobs, queue) = channel::<Job>();
        shelf.jobs = jobs;
        let (tell, done) = channel();
        shelf.done = done;
        shelf.storage = Some(Storage::at(1, "token"));
        let listed_again = |queue: &Receiver<Job>| queue.try_iter().count();
        let configured = |window: WindowId, screen: u64, name: &str, result: Result<Option<(String, setup::Question)>, String>| Done::Configured { window, screen, call: spatiand_storage::Call::new(), name: name.into(), result };
        let said = |shelf: &Shelf| win(shelf, 2).note.as_ref().map(|(said, _)| said.clone());
        // For a window gone: the remotes listed again all the same.
        tell.send(configured(window(9), 1, "nas", Ok(None))).unwrap();
        tell.send(Done::Imported(window(9), Ok(vec!["drive".into()]))).unwrap();
        shelf.answers();
        assert_eq!(listed_again(&queue), 2);
        // Its screen closed, a question open: the question and the tab stay as they are, and the
        // remote is ready by its own name.
        let closed = Setup::new().serial;
        win_mut(&mut shelf, 2).overlay = Overlay::Confirm { confirm: Confirm::careful("Forget x?", "Forget", "Cancel"), action: Action::Forget("x".into()) };
        tell.send(configured(window(2), closed, "nas", Ok(None))).unwrap();
        shelf.answers();
        assert!(matches!(win(&shelf, 2).overlay, Overlay::Confirm { .. }), "what is open stays");
        assert_eq!(said(&shelf).as_deref(), Some("nas is ready."));
        assert_eq!(the_tab(&shelf, 2).place, Place::Local("/b".into()));
        assert_eq!(listed_again(&queue), 1);
        // Another screen opened since: nothing of the closed one's is said in it, nor closes it.
        let other = Setup::new();
        let open = other.serial;
        assert_ne!(open, closed);
        win_mut(&mut shelf, 2).overlay = Overlay::Setup(Box::new(other));
        tell.send(Done::Providers(window(2), closed, Ok(Vec::new()))).unwrap();
        tell.send(configured(window(2), closed, "nas", Err("refused".into()))).unwrap();
        tell.send(configured(window(2), closed, "nas", Ok(None))).unwrap();
        shelf.answers();
        let Overlay::Setup(s) = &win(&shelf, 2).overlay else { panic!("the screen open was closed") };
        assert_eq!(s.serial, open);
        assert!(s.trouble.is_none() && matches!(s.step, setup::Step::Loading));
        assert_eq!(the_tab(&shelf, 2).place, Place::Local("/b".into()));
        assert_eq!(listed_again(&queue), 2);
        // Its own: loaded, and the remote made, the screen closes and the tab goes to it.
        tell.send(Done::Providers(window(2), open, Ok(Vec::new()))).unwrap();
        shelf.answers();
        assert!(matches!(&win(&shelf, 2).overlay, Overlay::Setup(s) if matches!(s.step, setup::Step::Choose)));
        // An attempt of its called off (Cancel while it waited): what comes of it, even made,
        // is no one's -- the screen stays at what it is at, and nothing is said.
        let off = spatiand_storage::Call::new();
        shelf.storage.as_ref().unwrap().call_off(&off);
        tell.send(Done::Configured { window: window(2), screen: open, call: off, name: "films".into(), result: Ok(None) }).unwrap();
        shelf.answers();
        assert!(matches!(&win(&shelf, 2).overlay, Overlay::Setup(s) if matches!(s.step, setup::Step::Choose)));
        assert_eq!(said(&shelf).as_deref(), Some("nas is ready."));
        tell.send(configured(window(2), open, "films", Ok(None))).unwrap();
        shelf.answers();
        assert!(matches!(win(&shelf, 2).overlay, Overlay::None));
        assert_eq!(said(&shelf).as_deref(), Some("films is ready."));
        assert_eq!(the_tab(&shelf, 2).place, Place::Remote("films".into(), String::new()));
        end(shelf);
    }

    /// A key pressed in window `n`, or a repeat of it held down.
    fn key_in(n: u32, key: Key, code: u32, repeat: bool, modifiers: Modifiers) -> Event {
        Event::Key { window: window(n), key, code, pressed: true, repeat, text: None, modifiers }
    }

    /// The tab's folder listed with these files in it, the cursor on the first.
    fn listed(tab: &mut ShelfTab, names: &[&str]) {
        tab.top = names.iter().map(|n| Item { name: n.to_string(), kind: Kind::Document, size: 1, modified: Some(0), hidden: false, trashed: None }).collect();
        tab.state = State::Ready;
        tab.refilter(false, (SortBy::Name, false), false);
    }

    /// Delete held sent file after file to the Trash -- each went, the folder was listed again
    /// and the cursor came to the next -- and Control-D, -V and -Backspace did theirs again for
    /// every repeat. What moves still repeats.
    #[test]
    fn a_held_key_changes_files_once_for_each_press_and_moves_for_every_repeat() {
        let mut shelf = shelf(vec![vec![tab(1, "/nowhere/spatishelf-test")]]);
        listed(&mut shelf.win.tabs[0], &["a.txt", "b.txt", "c.txt", "d.txt"]);
        shelf.clipboard = Some((vec![Place::Local("/nowhere/other/e.txt".into())], false));
        let (none, control) = (Modifiers::default(), Modifiers { control: true, ..Modifiers::default() });
        let asked = |shelf: &Shelf| shelf.win.tabs[0].unfinished.len();
        for (key, code, held, what) in [(Key::Delete, 111, none, "Delete"), (Key::Backspace, 14, control, "Control-Backspace"), (Key::Char('d'), 32, control, "Control-D"), (Key::Char('v'), 47, control, "Control-V")] {
            let before = asked(&shelf);
            assert!(shelf.handle(key_in(1, key, code, false, held)));
            for _ in 0..6 {
                assert!(shelf.handle(key_in(1, key, code, true, held)));
            }
            assert_eq!(asked(&shelf), before + 1, "{what} held: done once");
        }
        // The cursor goes down for every repeat, and back up.
        assert_eq!(shelf.win.tabs[0].cursor, 0);
        assert!(shelf.handle(key_in(1, Key::Down, 108, false, none)));
        assert!(shelf.handle(key_in(1, Key::Down, 108, true, none)));
        assert!(shelf.handle(key_in(1, Key::Down, 108, true, none)));
        assert_eq!(shelf.win.tabs[0].cursor, 3);
        assert!(shelf.handle(key_in(1, Key::Up, 103, true, none)));
        assert_eq!(shelf.win.tabs[0].cursor, 2);
        end(shelf);
    }

    #[test]
    fn what_a_held_key_does_again() {
        let (none, control, shift, alt) = (Modifiers::default(), Modifiers { control: true, ..Modifiers::default() }, Modifiers { shift: true, ..Modifiers::default() }, Modifiers { alt: true, ..Modifiers::default() });
        let logo = Modifiers { logo: true, ..Modifiers::default() };
        for (key, m) in [(Key::Down, none), (Key::Up, shift), (Key::PageDown, none), (Key::End, shift), (Key::Left, alt), (Key::Up, logo), (Key::Backspace, none), (Key::Tab, control), (Key::Char('['), logo), (Key::Char('a'), none), (Key::Char('A'), shift)] {
            assert!(repeats(key, m), "{key:?} {m:?} repeats");
        }
        for (key, m) in [(Key::Delete, none), (Key::Delete, shift), (Key::Backspace, control), (Key::Backspace, logo), (Key::Enter, none), (Key::Down, logo), (Key::Space, none), (Key::Tab, none), (Key::Escape, none)] {
            assert!(!repeats(key, m), "{key:?} {m:?} once");
        }
        for letter in ['t', 'w', 'm', 'n', 'N', 'd', 'v', 'c', 'x', 'h', 'r', '1'] {
            assert!(!repeats(Key::Char(letter), control), "Control-{letter} once");
        }
    }

    #[test]
    fn a_place_given_to_a_later_start_comes_to_the_one_running_as_itself() {
        use std::os::unix::ffi::OsStrExt;
        let remote = asked_place(std::ffi::OsStr::new("drive:Photos/2024"));
        assert_eq!(remote, Place::Remote("drive".into(), "Photos/2024".into()));
        let folder = std::env::temp_dir();
        let local = asked_place(folder.as_os_str());
        assert_eq!(local, Place::Local(proto::text_of(std::fs::canonicalize(&folder).unwrap().as_os_str())));
        // A name not UTF-8, of a folder that is not there: as its own bytes, made whole.
        let odd = std::ffi::OsStr::from_bytes(b"/nowhere/caf\xe9");
        assert_eq!(asked_place(odd), Place::Local(proto::text_of(odd)));
        // A folder named from where the start was made, not where the one running was.
        assert_eq!(asked_place(std::ffi::OsStr::new("not-here-at-all")), Place::Local(proto::text_of(std::env::current_dir().unwrap().join("not-here-at-all").as_os_str())));
        for place in [remote, local, asked_place(odd)] {
            assert_eq!(asked_place(&place_given(&place).unwrap()), place);
        }
    }
}
