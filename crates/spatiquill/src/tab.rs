//! A tab: a process of its own holding a shell in a pseudo-terminal, read by alacritty's
//! emulator, and telling its window what the screen shows.
//!
//! Run as `spatiquill --tab`, with the window on the other end of its standard input and
//! output. Whatever happens in here -- a program that floods the terminal, a crash in the
//! emulator -- ends this process and no other.

use std::collections::HashMap;
use std::io;
use std::os::fd::{FromRawFd, OwnedFd};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, EventListener, Notify, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, Msg, Notifier};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::{Cell as TermCell, Flags};
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Rgb};

use crate::sieve::Terminal;
use crate::wire::{self, flags, Cell, Cursor, FromTab, Screen, ToTab};

/// The sixteen colours, and the terminal's own, in the room's palette: the ground of its
/// cards, its ink, and the Spatiand mark's teal, blue and violet among the usual eight.
pub const PALETTE: [[u8; 3]; 16] = [
    [0x1a, 0x1e, 0x2a], // black
    [0xff, 0x6b, 0x7a], // red
    [0x4c, 0xe0, 0x9a], // green
    [0xf2, 0xc9, 0x5c], // yellow
    [0x37, 0xa6, 0xf7], // blue: the mark's
    [0x8f, 0x6b, 0xf2], // magenta: the mark's violet
    [0x16, 0xe6, 0xc0], // cyan: the mark's teal
    [0xc8, 0xd0, 0xe0], // white
    [0x4a, 0x52, 0x66], // bright black
    [0xff, 0x8f, 0x9b],
    [0x7d, 0xf0, 0xb6],
    [0xff, 0xdc, 0x85],
    [0x6f, 0xc0, 0xff],
    [0xb0, 0x96, 0xff],
    [0x5f, 0xf5, 0xd8],
    [0xf4, 0xf6, 0xfb],
];
pub const FOREGROUND: [u8; 3] = [0xd6, 0xdc, 0xe8];
pub const BACKGROUND: [u8; 3] = [0x0b, 0x0d, 0x13];

/// What the tab's loop waits for. The window's asking and the terminal's saying come on one
/// channel, so that the loop sleeps until either has something and wakes at once for it: waiting
/// on the terminal alone and looking at the window's side every 50 ms made a key typed wait up
/// to that long, and an idle tab wake twenty times a second.
enum Heard {
    /// The window asked something.
    Asked(ToTab),
    /// The terminal said something: what, is in [`Said`].
    Said,
    /// The shell has ended, or what was read of it has: the last the terminal says.
    Gone(Event),
    /// The thread reading the terminal has ended -- by a panic, if so.
    Ended { panicked: bool },
}

/// What the terminal has said and the tab's loop not yet taken. **One of each**, however often a
/// program says it: the loop hands a bell and a title to the window one at a time, and a program
/// that wrote bells without end (`tr '\0' '\a' </dev/zero`, or a file of anything shown with
/// `cat`) had them read far faster than that, each kept waiting on the channel -- a gigabyte and a
/// half of them a second.
#[derive(Default)]
struct Said {
    /// The loop has been told there is something here, and has not been for it yet.
    told: bool,
    /// The screen is another, by something the program wrote.
    wrote: bool,
    /// The screen is another, by something else (the view moved, the cursor's blink changed).
    changed: bool,
    bell: bool,
    /// The last title set, or `None` for its taking back.
    title: Option<Option<String>>,
    /// The last text put on the clipboard.
    copied: Option<String>,
    /// What is to be answered, in the order it was asked.
    answers: Vec<Event>,
}

/// The most questions of a program's that wait for their answer: far more than any asks at once.
const ANSWERS_MOST: usize = 4096;

/// The bytes of answers given while the program was not reading its input: a program that asks and
/// does not read would have them kept for it without end.
#[derive(Default)]
struct Unread(usize);

/// The most of them, which is as much again as the terminal's driver holds.
const UNREAD_MOST: usize = 64 * 1024;

impl Unread {
    /// Whether an answer this long goes to the program on the terminal `master`. All do while
    /// what is written there is taken.
    fn goes(&mut self, master: i32, long: usize) -> bool {
        let mut room = libc::pollfd { fd: master, events: libc::POLLOUT, revents: 0 };
        // SAFETY: one descriptor, as it says, and no wait. (Nothing is held back for any answer but
        // "not now": a system whose `poll` knows no terminals, as a Mac's once did not, says so.)
        if unsafe { libc::poll(&mut room, 1, 0) } != 0 {
            self.0 = 0;
        }
        let goes = self.0 + long <= UNREAD_MOST;
        if goes {
            self.0 += long;
        }
        goes
    }
}

/// Whether this tab is the one in use -- on show, in the window that has the keys -- as the window
/// last told it (`ToTab::Focus`), and so whether what a program writes to the clipboard is taken.
/// Any program may write there (OSC 52: tmux and vim copy so, over ssh as well), and one in a tab
/// nobody is looking at would put its own text under the next paste (the owner, 2026-12-29: only
/// from the tab in use). A copy a person makes does not come this way.
#[derive(Default)]
struct InUse {
    now: bool,
    /// The log has said that a write was dropped since the tab was last in use.
    said: bool,
}

impl InUse {
    fn told(&mut self, now: bool) {
        *self = InUse { now, said: false };
    }

    /// The text a program has written to the clipboard, if it is taken; dropped if not, and not
    /// kept for when the tab is in use again. Said in the log, how long and never what: the first,
    /// and no other until then, or a program that wrote without end would fill the disk with it.
    fn takes(&mut self, copied: Option<String>) -> Option<String> {
        if self.now {
            return copied;
        }
        if let Some(text) = copied.filter(|_| !std::mem::replace(&mut self.said, true)) {
            log::warn!("a program's copy of {} bytes was dropped, and so is any other until its tab is the one in use", text.len());
        }
        None
    }
}

impl Said {
    /// Whether there is something in it for the window, besides the screen.
    fn any(&self) -> bool {
        self.bell || self.title.is_some() || self.copied.is_some()
    }

    fn take_in(&mut self, event: Event) {
        match event {
            Event::Wakeup => self.wrote = true,
            Event::Bell => self.bell = true,
            Event::Title(title) => self.title = Some(Some(title)),
            Event::ResetTitle => self.title = Some(None),
            Event::ClipboardStore(_, text) => self.copied = Some(text),
            Event::PtyWrite(_) | Event::TextAreaSizeRequest(_) | Event::ColorRequest(..) => {
                if self.answers.len() < ANSWERS_MOST {
                    self.answers.push(event);
                }
            }
            // What is on the clipboard is told to no program.
            Event::ClipboardLoad(..) => {}
            Event::MouseCursorDirty | Event::CursorBlinkingChange => self.changed = true,
            // (Sent on by themselves, see `Listener`.)
            Event::ChildExit(_) | Event::Exit => {}
        }
    }
}

#[derive(Clone)]
struct Listener {
    heard: Sender<Heard>,
    said: Arc<Mutex<Said>>,
}

impl Listener {
    fn new(heard: Sender<Heard>) -> Listener {
        Listener { heard, said: Arc::default() }
    }
}

/// What has been said since it was last taken.
fn taken(said: &Mutex<Said>) -> Said {
    std::mem::take(&mut said.lock().unwrap())
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        // For the tests: a panic in the thread that reads the terminal, where this is called
        // from, when a program rings the bell.
        #[cfg(debug_assertions)]
        if matches!(event, Event::Bell) && std::env::var_os("SPATIQUILL_TEST_PANIC").is_some() {
            panic!("a panic asked for by SPATIQUILL_TEST_PANIC");
        }
        if matches!(event, Event::ChildExit(_) | Event::Exit) {
            let _ = self.heard.send(Heard::Gone(event));
            return;
        }
        let mut said = self.said.lock().unwrap();
        said.take_in(event);
        if !std::mem::replace(&mut said.told, true) {
            let _ = self.heard.send(Heard::Said);
        }
    }
}

/// How long after the terminal's last output the tab looks at what runs in it and where: a
/// prompt follows every `cd` and every program's end, so one look once the output has stopped
/// sees them all -- where there was a look every second for as long as the tab lived.
const QUIET: Duration = Duration::from_millis(200);
/// How long after Return is sent the tab looks: a program that goes on writing (a build, `top`)
/// is never quiet, and is named by this look.
const AFTER_RETURN: Duration = Duration::from_millis(250);
/// The most characters of a title a program set that are passed on: more than a bar shows, and
/// a title of thousands (a program can set one of any length) is nobody's name for a tab.
const TITLE_MOST: usize = 256;

/// A program's title for the tab, no longer than [`TITLE_MOST`] characters.
fn title_kept(title: &str) -> String {
    title.chars().take(TITLE_MOST).collect()
}

/// The earlier of two times that may not be set.
fn sooner(a: Option<Instant>, b: Option<Instant>) -> Option<Instant> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

struct Size {
    cols: usize,
    rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

/// The 256 colours xterm has: the sixteen, a cube of 216, and 24 greys.
fn indexed(i: u8, term: &alacritty_terminal::term::color::Colors) -> [u8; 3] {
    if let Some(rgb) = term[i as usize] {
        return [rgb.r, rgb.g, rgb.b];
    }
    match i {
        0..=15 => PALETTE[i as usize],
        16..=231 => {
            let i = i - 16;
            let step = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            [step(i / 36), step((i / 6) % 6), step(i % 6)]
        }
        _ => {
            let v = 8 + (i - 232) * 10;
            [v, v, v]
        }
    }
}

fn resolve(color: Color, term: &alacritty_terminal::term::color::Colors, bold: bool) -> [u8; 3] {
    match color {
        Color::Spec(Rgb { r, g, b }) => [r, g, b],
        Color::Indexed(i) => indexed(if bold && i < 8 { i + 8 } else { i }, term),
        Color::Named(named) => {
            let index = named as usize;
            if let Some(rgb) = term[index] {
                return [rgb.r, rgb.g, rgb.b];
            }
            match named {
                NamedColor::Foreground | NamedColor::BrightForeground => FOREGROUND,
                NamedColor::DimForeground => [0x9a, 0xa2, 0xb4],
                NamedColor::Background => BACKGROUND,
                NamedColor::Cursor => [0x73, 0xb8, 0xff],
                _ if index < 16 => PALETTE[if bold && index < 8 { index + 8 } else { index }],
                _ if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize).contains(&index) => {
                    let c = PALETTE[index - NamedColor::DimBlack as usize];
                    [(c[0] as u16 * 2 / 3) as u8, (c[1] as u16 * 2 / 3) as u8, (c[2] as u16 * 2 / 3) as u8]
                }
                _ => FOREGROUND,
            }
        }
    }
}

fn snapshot(term: &Term<Listener>) -> Screen {
    let content = term.renderable_content();
    let (cols, rows) = (term.columns(), term.screen_lines());
    let mut cells = vec![Cell { c: ' ', fg: FOREGROUND, bg: BACKGROUND, flags: flags::PLAIN_BG }; cols * rows];
    let offset = content.display_offset as i32;
    let selection = content.selection;
    let mut marks: Vec<(u32, String)> = Vec::new();
    for indexed in content.display_iter {
        let point = indexed.point;
        let row = point.line.0 + offset;
        if row < 0 || row as usize >= rows || point.column.0 >= cols {
            continue;
        }
        let cell = indexed.cell;
        let f = cell.flags;
        let bold = f.contains(Flags::BOLD);
        let mut fg = resolve(cell.fg, content.colors, bold);
        let mut bg = resolve(cell.bg, content.colors, false);
        let mut out = 0u16;
        let plain_bg = cell.bg == Color::Named(NamedColor::Background);
        if f.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
        } else if plain_bg {
            out |= flags::PLAIN_BG;
        }
        for (from, to) in [
            (Flags::BOLD, flags::BOLD),
            (Flags::ITALIC, flags::ITALIC),
            (Flags::ALL_UNDERLINES, flags::UNDERLINE),
            (Flags::STRIKEOUT, flags::STRIKE),
            (Flags::WIDE_CHAR, flags::WIDE),
            (Flags::WIDE_CHAR_SPACER, flags::SPACER),
            (Flags::DIM, flags::DIM),
            (Flags::HIDDEN, flags::HIDDEN),
        ] {
            if f.intersects(from) {
                out |= to;
            }
        }
        if selection.is_some_and(|s| s.contains(point)) {
            out |= flags::SELECTED;
        }
        let index = row as usize * cols + point.column.0;
        // What a program hides (SGR 8, the way some ask for a password) stays in this process: the
        // window draws nothing there, and what it is asked for by the assistant or dictation is
        // read off the screen it was sent.
        if f.contains(Flags::HIDDEN) {
            cells[index] = Cell { c: ' ', fg, bg, flags: out };
            continue;
        }
        cells[index] = Cell { c: cell.c, fg, bg, flags: out };
        // Combining accents, a variation selector, a joiner: drawn with the cell's character.
        // At most sixteen, which is more than any writing needs (a program piling on more
        // cannot swell every screen sent).
        if let Some(zerowidth) = cell.zerowidth().filter(|z| !z.is_empty()) {
            marks.push((index as u32, zerowidth.iter().take(16).collect()));
        }
    }
    marks.sort_by_key(|(index, _)| *index);
    let cursor_row = content.cursor.point.line.0 + offset;
    let shape = if !content.mode.contains(TermMode::SHOW_CURSOR) || cursor_row < 0 || cursor_row as usize >= rows {
        Cursor::Hidden
    } else {
        match content.cursor.shape {
            CursorShape::Hidden => Cursor::Hidden,
            CursorShape::Underline => Cursor::Underline,
            CursorShape::Beam => Cursor::Beam,
            _ => Cursor::Block,
        }
    };
    Screen {
        cols: cols as u16,
        rows: rows as u16,
        cursor: (content.cursor.point.column.0 as u16, cursor_row.max(0) as u16),
        cursor_shape: shape,
        scrolled: content.display_offset as u32,
        history: term.grid().history_size() as u32,
        mouse: content.mode.intersects(TermMode::MOUSE_MODE),
        alternate: content.mode.contains(TermMode::ALT_SCREEN),
        bracketed: content.mode.contains(TermMode::BRACKETED_PASTE),
        cells,
        marks,
    }
}

/// The shell this platform's people use: theirs, by `$SHELL`, or the system's. Where theirs is
/// not there to be started, the system's plain one, which says so first: every tab ended as it
/// began, and there was no terminal to put it right in.
fn shell() -> Option<tty::Shell> {
    if cfg!(target_os = "android") {
        return Some(tty::Shell::new("/system/bin/sh".into(), vec!["-l".into()]));
    }
    if let Some(missing) = crate::proc::missing_shell() {
        let says = "echo \"$1 is not there to be started. This is /bin/sh.\"; SHELL=/bin/sh; export SHELL; exec /bin/sh";
        return Some(tty::Shell::new("/bin/sh".into(), vec!["-c".into(), says.into(), "sh".into(), missing.to_string_lossy().into_owned()]));
    }
    // On a Mac alacritty logs the shell in through `login`, which is what Terminal does.
    None
}

/// The locale's variable for what characters are, and its value, where nothing says: this
/// terminal's text is UTF-8, and a shell not told so takes each letter with an accent, as typed
/// here, for two of another. An application a Mac starts is told nothing (its Terminal says so
/// to its shells itself). `said` is what the environment has by a name.
fn characters(said: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<(String, String)> {
    let told = ["LC_ALL", "LC_CTYPE", "LANG"].iter().any(|name| said(name).is_some_and(|value| !value.is_empty()));
    // (By the names every Mac, and every Linux and Android, has it by.)
    let utf8 = if cfg!(target_os = "macos") { "en_US.UTF-8" } else { "C.UTF-8" };
    (!told).then(|| ("LC_CTYPE".to_string(), utf8.to_string()))
}

/// A mouse report, as a program that asked for the mouse wants it: SGR's if it asked for
/// that, the old six-byte form if not.
fn mouse_report(mode: TermMode, button: u8, pressed: bool, motion: bool, col: u16, row: u16) -> Option<Vec<u8>> {
    if !mode.intersects(TermMode::MOUSE_MODE) {
        return None;
    }
    if motion && !mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) {
        return None;
    }
    let code = button + if motion { 32 } else { 0 };
    if mode.contains(TermMode::SGR_MOUSE) {
        let end = if pressed || button >= 64 { 'M' } else { 'm' };
        return Some(format!("\x1b[<{code};{};{}{end}", col + 1, row + 1).into_bytes());
    }
    let code = if pressed || button >= 64 { code } else { 3 };
    let (x, y) = ((col as u32 + 33).min(255) as u8, (row as u32 + 33).min(255) as u8);
    Some(vec![0x1b, b'[', b'M', 32 + code, x, y])
}

/// A pseudo-terminal of this size: its master, and the shell's end. Its driver is told that what
/// is typed is UTF-8 (`IUTF8`), so that a program that leaves its line to the driver (`cat`, a plain
/// shell's `read`) has a letter with an accent taken away whole. The emulator's own (`tty::new`)
/// tells it on Linux and the Mac alone: on Android it was taken away in halves. Told before the
/// shell is started, which keeps how it found its terminal and puts that back.
fn terminal(size: WindowSize) -> io::Result<(OwnedFd, OwnedFd)> {
    let mut window = libc::winsize {
        ws_row: size.num_lines,
        ws_col: size.num_cols,
        ws_xpixel: size.num_cols.saturating_mul(size.cell_width),
        ws_ypixel: size.num_lines.saturating_mul(size.cell_height),
    };
    let (mut master, mut slave) = (-1, -1);
    // SAFETY: openpty fills both descriptors, which are then nobody's but ours, or says it did not;
    // tcgetattr fills the whole of what it is given, or says it did not.
    unsafe {
        if libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null_mut(), &mut window) != 0 {
            return Err(io::Error::last_os_error());
        }
        let ends = (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave));
        for end in [master, slave] {
            libc::fcntl(end, libc::F_SETFD, libc::FD_CLOEXEC);
        }
        let mut set: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(master, &mut set) == 0 {
            set.c_iflag |= libc::IUTF8;
            libc::tcsetattr(master, libc::TCSANOW, &set);
        }
        Ok(ends)
    }
}

/// A cell of the screen as shown, as a place in the terminal's text, and the side of it. A cell the
/// screen does not have (the window's word may be of a screen that has just become smaller) is the
/// nearest it has: the emulator panics at a place outside its text.
fn shown_point<T>(term: &Term<T>, col: u16, row: u16, right: bool) -> (Point, Side) {
    let offset = term.grid().display_offset() as i32;
    let (last, lowest) = (term.columns().saturating_sub(1), term.screen_lines().saturating_sub(1));
    (Point::new(Line((row as usize).min(lowest) as i32 - offset), Column((col as usize).min(last))), if right { Side::Right } else { Side::Left })
}

/// Begin a selection at a cell of the screen as shown. The terminal holds where it began as a
/// place in its text and moves it as output scrolls (`Selection::rotate`), so a drag that goes
/// on while a program writes keeps its start on the text it began on.
fn select_from<T>(term: &mut Term<T>, col: u16, row: u16, right: bool) {
    let (point, side) = shown_point(term, col, row, right);
    term.selection = Some(Selection::new(SelectionType::Simple, point, side));
}

/// Take the selection begun by `select_from` to a cell of the screen as shown.
fn select_to<T>(term: &mut Term<T>, col: u16, row: u16, right: bool) {
    let (point, side) = shown_point(term, col, row, right);
    if let Some(selection) = term.selection.as_mut() {
        selection.update(point, side);
    }
}

/// Select from one cell of the screen as shown to another, both with it, whichever is first.
fn select_between<T>(term: &mut Term<T>, one: (u16, u16), other: (u16, u16)) {
    let (first, last) = if (one.1, one.0) <= (other.1, other.0) { (one, other) } else { (other, one) };
    select_from(term, first.0, first.1, false);
    select_to(term, last.0, last.1, true);
}

/// What is selected, as text; `None` for nothing. The emulator's own (`selection_to_string` of
/// alacritty_terminal 0.26) is wrong where the selection ends at the end of a row that a wide
/// character did not fit in and went on to the next: it adds the first character of the row
/// **above**. So the cell left empty there is left out of what it is asked for.
///
/// What a program hides (SGR 8) is not in it: blank, as it is on the screen, and nothing at the end
/// of a line. The emulator does not leave it out, so those cells are emptied while it is asked.
fn selected<T: EventListener>(term: &mut Term<T>) -> Option<String> {
    let range = term.selection.as_ref()?.to_range(term)?;
    let mut end = range.end;
    if end.column.0 > 0 && term.grid()[end].flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) {
        end.column -= 1;
    }
    let last = term.columns();
    let mut hidden: Vec<(Point, TermCell)> = Vec::new();
    for line in range.start.line.0..=end.line.0 {
        for column in 0..last {
            let point = Point::new(Line(line), Column(column));
            if term.grid()[point].flags.contains(Flags::HIDDEN) {
                // (That the line goes on in the next is the row's, kept by its last cell.)
                let blank = TermCell { flags: term.grid()[point].flags & Flags::WRAPLINE, ..TermCell::default() };
                hidden.push((point, std::mem::replace(&mut term.grid_mut()[point], blank)));
            }
        }
    }
    let text = term.bounds_to_string(range.start, end);
    for (point, cell) in hidden {
        term.grid_mut()[point] = cell;
    }
    Some(text)
}

/// The most marks of no width (accents, joiners, selectors) a letter keeps, and is copied with:
/// more than any writing has, of which the screen shows sixteen (`snapshot`).
const MARKS_MOST: usize = 64;

/// Take off the screen's letters the marks past [`MARKS_MOST`]: the emulator puts each mark a
/// program writes on the letter before it, without end. Looked for at each screen sent, which is
/// often enough that a letter is gone up the lines kept with no more than what was written since.
fn thin_marks<T>(term: &mut Term<T>) {
    let (rows, cols) = (term.screen_lines(), term.columns());
    for row in 0..rows {
        for col in 0..cols {
            let cell = &mut term.grid_mut()[Line(row as i32)][Column(col)];
            let Some(marks) = cell.zerowidth().filter(|marks| marks.len() > MARKS_MOST) else { continue };
            let kept = marks[..MARKS_MOST].to_vec();
            let (c, flags) = (cell.c, cell.flags);
            cell.clear_wide();
            (cell.c, cell.flags) = (c, flags);
            kept.into_iter().for_each(|mark| cell.push_zerowidth(mark));
        }
    }
}

/// How many lines are kept above the screen: the emulator's own number.
const KEPT: usize = 10_000;

/// How far up the lines kept the view is, as last left: the emulator, with the view scrolled up,
/// moves it up by every line scrolled in **any part** of the screen (`Grid::scroll_up` of
/// alacritty_terminal 0.26), and only a line that leaves the screen at its top is kept. A
/// program scrolling under a line it holds at the top, or deleting lines, took the view off the
/// text being read, and past the top of what is kept: there the next look at the screen ended the
/// tab. **A workaround**: the proper cure is `region.start == 0` asked in that function, in a
/// copy of the crate of our own or in a release of it.
#[derive(Default)]
struct View {
    offset: usize,
    kept: usize,
}

impl View {
    /// The terminal as just locked, with the view put back where the lines kept since it was last
    /// seen have it: before anything is done by where the view is. With as many lines kept as are
    /// ([`KEPT`]) what was kept since cannot be counted, and the view is only held to be on them.
    fn settle<T: EventListener>(&mut self, term: &mut Term<T>) {
        let (offset, kept) = (term.grid().display_offset(), term.grid().history_size());
        let most = if self.offset > 0 && kept < KEPT { self.offset + kept.saturating_sub(self.kept) } else { kept };
        if offset > most.min(kept) {
            term.scroll_display(Scroll::Delta(most.min(kept) as i32 - offset as i32));
        }
        self.seen(term);
    }

    /// The view as it is now: after it was moved, or the terminal's size changed.
    fn seen<T>(&mut self, term: &Term<T>) {
        (self.offset, self.kept) = (term.grid().display_offset(), term.grid().history_size());
    }
}

pub fn run() -> io::Result<()> {
    let mut input = io::stdin();
    let output = Arc::new(Mutex::new(io::stdout()));
    // The first thing a window says is how big the tab is.
    let mut in_use = InUse::default();
    let (cols, rows, mut cell_w, mut cell_h) = loop {
        match wire::read_to_tab(&mut input)? {
            // (Or that it has the keys, which a window can have before it knows how big its text is.)
            Some(ToTab::Focus(on)) => in_use.told(on),
            Some(ToTab::Resize { cols, rows, cell_w, cell_h }) => break (cols.max(2), rows.max(1), cell_w, cell_h),
            Some(_) => continue,
            None => return Ok(()),
        }
    };
    let (events, heard) = channel();
    let listener = Listener::new(events.clone());
    let said = listener.said.clone();
    let size = Size { cols: cols as usize, rows: rows as usize };
    let term = Arc::new(FairMutex::new(Term::new(Config { scrolling_history: KEPT, ..Config::default() }, &size, listener.clone())));
    let home = std::env::var_os("SPATIQUILL_FOLDER").or_else(|| std::env::var_os("HOME")).map(std::path::PathBuf::from);
    // Where this tab starts is not the shell's to pass on: a `spatiquill` started from it would
    // open in this folder rather than its own. Taken out before the terminal (and any thread
    // of this process) is made.
    std::env::remove_var("SPATIQUILL_FOLDER");
    let mut env = HashMap::new();
    env.insert("TERM".to_string(), "xterm-256color".to_string());
    env.insert("COLORTERM".to_string(), "truecolor".to_string());
    env.insert("TERM_PROGRAM".to_string(), "SpatiQuill".to_string());
    env.extend(characters(|name| std::env::var_os(name)));
    let options = tty::Options { shell: shell(), working_directory: home, drain_on_exit: true, env };
    let window_size = WindowSize { num_lines: rows, num_cols: cols, cell_width: cell_w, cell_height: cell_h };
    let (master, slave) = terminal(window_size)?;
    let pty = tty::from_fd(&options, 0, master, slave)?;
    let (master, shell_pid) = (std::os::fd::AsRawFd::as_raw_fd(pty.file()), pty.child().id() as i32);
    let event_loop = EventLoop::new(term.clone(), listener, Terminal::new(pty)?, true, false)?;
    let loop_tx = event_loop.channel();
    let notifier = Notifier(loop_tx.clone());
    let reading = event_loop.spawn();
    // The thread that reads the terminal, waited for: when it ends the loop below is told. A
    // panic in it (the emulator's, on something a program wrote) ended that thread alone, and
    // left the tab on show as if it ran, deaf to every key.
    let ended = events.clone();
    std::thread::spawn(move || {
        let panicked = reading.join().is_err();
        let _ = ended.send(Heard::Ended { panicked });
    });

    // What the window says, on a thread of its own: typing, resizing, the mouse.
    let reading_term = term.clone();
    let reading_output = output.clone();
    std::thread::spawn(move || {
        while let Ok(Some(message)) = wire::read_to_tab(&mut input) {
            if events.send(Heard::Asked(message)).is_err() {
                return;
            }
        }
        let _ = events.send(Heard::Asked(ToTab::Quit));
    });

    let mut dirty = true;
    // What the window is to hear of besides the screen.
    let mut news = Said::default();
    let mut unread = Unread::default();
    // The Control-C held now has copied what was selected.
    let mut copied_by_held = false;
    // The title the program set, if it set one; the tab is named by what is running otherwise.
    let mut set_title = false;
    let mut named = String::new();
    // The folder and the names in it as the window was last told, and whether they are being
    // read now: on a thread of their own, since a folder on a mount that has stopped answering
    // would hold this loop -- the tab's screen and its keys -- for as long.
    let told: Arc<Mutex<Option<(String, Vec<String>)>>> = Arc::new(Mutex::new(None));
    let listing = Arc::new(Mutex::new(Reading::default()));
    // When to look at what runs here and where: once the output has been quiet, and a moment
    // after Return. Neither set, and no screen owed, the loop waits for as long as nothing
    // happens.
    let (mut look_quiet, mut look_return): (Option<Instant>, Option<Instant>) = (None, None);
    let mut last_sent = Instant::now() - Duration::from_secs(1);
    let mut last_screen: Option<Screen> = None;
    let send = |message: FromTab| -> bool {
        let mut out = reading_output.lock().unwrap();
        wire::send(&mut *out, &message.encode()).is_ok()
    };
    let mut view = View::default();
    let shown = |view: &mut View| {
        let mut term = reading_term.lock();
        view.settle(&mut term);
        thin_marks(&mut term);
        snapshot(&term)
    };
    loop {
        // A screen at most every eight milliseconds, however fast the program writes; a bell, a
        // title and a copy with it.
        let owed = (dirty || news.any()).then(|| last_sent + Duration::from_millis(8));
        let next = match sooner(owed, sooner(look_quiet, look_return)) {
            Some(at) => heard.recv_timeout(at.saturating_duration_since(Instant::now())),
            None => heard.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match next {
            Ok(Heard::Asked(message)) => {
                dirty = true;
                match message {
                    ToTab::Key { key, code, text, shift, control, alt, command, copy_first, repeat } => {
                        copied_by_held &= repeat;
                        let mut term = reading_term.lock();
                        view.settle(&mut term);
                        // Control-C with something selected: a copy, and the program hears nothing.
                        // The selection goes, so a second Control-C is the interrupt -- pressed again:
                        // the same one still held copied, and interrupted the program after it.
                        if copy_first {
                            if copied_by_held {
                                continue;
                            }
                            if let Some(selected) = selected(&mut term).filter(|s| !s.is_empty()) {
                                term.selection = None;
                                copied_by_held = true;
                                drop(term);
                                if !send(FromTab::Copied(selected)) {
                                    return Ok(());
                                }
                                continue;
                            }
                        }
                        let app_cursor = term.mode().contains(TermMode::APP_CURSOR);
                        // At a prompt the arrows with a modifier edit the line (`keys::line`); a
                        // full-screen program gets the keys as an xterm sends them.
                        let at_a_line = !app_cursor && !term.mode().contains(TermMode::ALT_SCREEN);
                        let bytes = Some(at_a_line)
                            .filter(|at| *at)
                            .and_then(|_| crate::keys::line(key, shift, control, alt, command))
                            .unwrap_or_else(|| crate::keys::bytes(key, code, &text, shift, control, alt, app_cursor));
                        // A key that sends nothing -- Control, Shift, Command on their own, on the
                        // way to a chord -- leaves the selection and the view as they are: pressing
                        // Control for Control-C cleared what it was to copy.
                        if bytes.is_empty() {
                            continue;
                        }
                        // Typing brings the view back down to where the typing is.
                        if term.grid().display_offset() != 0 {
                            term.scroll_display(Scroll::Bottom);
                            view.seen(&term);
                        }
                        term.selection = None;
                        drop(term);
                        if bytes.contains(&b'\r') {
                            look_return = Some(Instant::now() + AFTER_RETURN);
                        }
                        notifier.notify(bytes);
                    }
                    ToTab::Paste(text) => {
                        let mut term = reading_term.lock();
                        let bracketed = term.mode().contains(TermMode::BRACKETED_PASTE);
                        // A paste is typing: the view comes down to the prompt it goes into.
                        if term.grid().display_offset() != 0 {
                            term.scroll_display(Scroll::Bottom);
                            view.seen(&term);
                        }
                        drop(term);
                        let bytes = crate::keys::paste_bytes(&text, bracketed, &crate::proc::acted_on(master));
                        if bytes.contains(&b'\r') {
                            look_return = Some(Instant::now() + AFTER_RETURN);
                        }
                        notifier.notify(bytes);
                    }
                    ToTab::Resize { cols, rows, cell_w: w, cell_h: h } => {
                        // The cell's size kept for a program asking the text area's size in pixels.
                        (cell_w, cell_h) = (w, h);
                        let size = WindowSize { num_lines: rows.max(1), num_cols: cols.max(2), cell_width: w, cell_height: h };
                        let mut term = reading_term.lock();
                        view.settle(&mut term);
                        term.resize(Size { cols: size.num_cols as usize, rows: size.num_lines as usize });
                        view.seen(&term);
                        drop(term);
                        let _ = loop_tx.send(Msg::Resize(size));
                    }
                    ToTab::Scroll(lines) => {
                        let mut term = reading_term.lock();
                        view.settle(&mut term);
                        if lines == i32::MIN {
                            term.scroll_display(Scroll::Bottom);
                        } else {
                            term.scroll_display(Scroll::Delta(lines));
                        }
                        view.seen(&term);
                    }
                    ToTab::Mouse { button, pressed, motion, col, row } => {
                        let mode = *reading_term.lock().mode();
                        if let Some(bytes) = mouse_report(mode, button, pressed, motion, col, row) {
                            notifier.notify(bytes);
                        } else if button >= 64 && mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
                            // A full-screen program that did not ask for the mouse is given the
                            // wheel as the arrow keys, which is what less and man want.
                            let arrow = if button == 64 { "A" } else { "B" };
                            let app = mode.contains(TermMode::APP_CURSOR);
                            let seq = if app { format!("\x1bO{arrow}") } else { format!("\x1b[{arrow}") };
                            notifier.notify(seq.repeat(3).into_bytes());
                        }
                    }
                    ToTab::Select(range) => {
                        let mut term = reading_term.lock();
                        view.settle(&mut term);
                        match range {
                            Some((one, other)) => select_between(&mut term, one, other),
                            None => term.selection = None,
                        }
                    }
                    ToTab::SelectFrom { col, row, right } => {
                        let mut term = reading_term.lock();
                        view.settle(&mut term);
                        select_from(&mut term, col, row, right);
                    }
                    ToTab::SelectTo { col, row, right } => {
                        let mut term = reading_term.lock();
                        view.settle(&mut term);
                        select_to(&mut term, col, row, right);
                    }
                    ToTab::Copy => {
                        let text = selected(&mut reading_term.lock()).unwrap_or_default();
                        if !send(FromTab::Copied(text)) {
                            return Ok(());
                        }
                    }
                    ToTab::SelectAll => {
                        let mut term = reading_term.lock();
                        let (top, mut bottom, last) = (term.topmost_line(), term.bottommost_line(), term.last_column());
                        // To the last line with something on it, not the empty screen under it.
                        let blank = |term: &Term<Listener>, line: Line| (0..=last.0).all(|c| term.grid()[line][Column(c)].c == ' ');
                        while bottom > top && blank(&term, bottom) {
                            bottom = Line(bottom.0 - 1);
                        }
                        let mut selection = Selection::new(SelectionType::Simple, Point::new(top, Column(0)), Side::Left);
                        selection.update(Point::new(bottom, last), Side::Right);
                        term.selection = Some(selection);
                    }
                    ToTab::Focus(on) => {
                        in_use.told(on);
                        let mode = *reading_term.lock().mode();
                        if mode.contains(TermMode::FOCUS_IN_OUT) {
                            notifier.notify(if on { b"\x1b[I".to_vec() } else { b"\x1b[O".to_vec() });
                        }
                    }
                    // The window is being asked what it shows: a look now, for what it says next.
                    ToTab::Look => look_quiet = Some(Instant::now()),
                    ToTab::Quit => {
                        let _ = loop_tx.send(Msg::Shutdown);
                        return Ok(());
                    }
                }
            }
            Ok(Heard::Said) => {
                let now = taken(&said);
                if now.wrote {
                    look_quiet = Some(Instant::now() + QUIET);
                }
                dirty |= now.wrote || now.changed;
                for asked in now.answers {
                    let answer = match asked {
                        Event::PtyWrite(text) => text,
                        Event::TextAreaSizeRequest(answer) => {
                            let term = reading_term.lock();
                            let size = WindowSize { num_lines: term.screen_lines() as u16, num_cols: term.columns() as u16, cell_width: cell_w, cell_height: cell_h };
                            drop(term);
                            answer(size)
                        }
                        Event::ColorRequest(index, answer) => {
                            let term = reading_term.lock();
                            let c = match index {
                                256 => FOREGROUND,
                                257 => BACKGROUND,
                                i if i < 256 => indexed(i as u8, term.colors()),
                                _ => FOREGROUND,
                            };
                            drop(term);
                            answer(Rgb { r: c[0], g: c[1], b: c[2] })
                        }
                        _ => continue,
                    };
                    if unread.goes(master, answer.len()) {
                        notifier.notify(answer.into_bytes());
                    }
                }
                // The rest goes to the window with the next screen.
                news.bell |= now.bell;
                news.title = now.title.or(news.title.take());
                news.copied = in_use.takes(now.copied).or(news.copied.take());
            }
            Ok(Heard::Gone(event)) => {
                // What was last on the screen is sent first, so that a shell's last words are
                // seen even though the tab is going; and what was copied last, which is not the
                // tab's to take with it.
                if let Some(text) = in_use.takes(taken(&said).copied).or(news.copied.take()) {
                    let _ = send(FromTab::Copied(text));
                }
                if let Event::ChildExit(status) = event {
                    let screen = shown(&mut view);
                    let _ = send(FromTab::Screen(screen));
                    let _ = send(FromTab::Exited(status.code().unwrap_or(-1)));
                } else {
                    let _ = send(FromTab::Exited(0));
                }
                return Ok(());
            }
            // The terminal is no longer read, and the shell's end was not what ended it (that
            // is `ChildExit`, heard before this): the tab ends as one that crashed, which is
            // how its window then shows it, with what was last on its screen.
            Ok(Heard::Ended { panicked }) => {
                let screen = shown(&mut view);
                let _ = send(FromTab::Screen(screen));
                let why = if panicked { "the emulator panicked" } else { "the terminal could no longer be read" };
                return Err(io::Error::other(why));
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
        // What is running in front and where, for a tab no program has named, once the output
        // has stopped or Return has had its moment.
        let now = Instant::now();
        if look_quiet.is_some_and(|at| at <= now) || look_return.is_some_and(|at| at <= now) {
            // Both: the look is the same one. Output still coming sets the quiet one again.
            (look_quiet, look_return) = (None, None);
            if !set_title {
                let name = crate::proc::describe(master, shell_pid);
                if !name.is_empty() && name != named {
                    named = name.clone();
                    if !send(FromTab::Title(name)) {
                        return Ok(());
                    }
                }
            }
            // Where it is and what is there, for the room's dictation to lean towards the
            // names: told when either has changed.
            let here = crate::proc::folder(master, shell_pid).map(|f| f.display().to_string()).unwrap_or_default();
            if listing.lock().unwrap().wanted(&here) {
                let (told, listing, output) = (told.clone(), listing.clone(), output.clone());
                std::thread::spawn(move || {
                    let mut here = here;
                    loop {
                        let names = if here.is_empty() { Vec::new() } else { crate::proc::names_in(std::path::Path::new(&here)) };
                        // **A look asked for while these were read is not lost**: it is taken here,
                        // and this thread reads again for it -- the same folder, which may have
                        // another file by now, or the one the shell has gone to. It was dropped:
                        // a file made just then was not among the names until something else
                        // was written. (Held until this one's news is told, so that a look that
                        // comes now either waits its turn here or finds nobody reading.)
                        let mut reading = listing.lock().unwrap();
                        let next = reading.over();
                        // (Another folder's names are no news once the shell has left it.)
                        if next.as_ref().is_none_or(|next| *next == here) {
                            let now = Some((here, names));
                            let mut told = told.lock().unwrap();
                            if *told != now {
                                *told = now;
                                if let Some((folder, names)) = told.clone() {
                                    let _ = wire::send(&mut *output.lock().unwrap(), &FromTab::Folder { folder, names }.encode());
                                }
                            }
                        }
                        match next {
                            Some(next) => here = next,
                            None => break,
                        }
                    }
                });
            } else {
                // The last folder's names are still being read (a mount that does not answer):
                // the folder alone, if it is another. The look itself is owed (`Reading`).
                let mut told = told.lock().unwrap();
                if told.as_ref().map(|(folder, _)| folder.as_str()) != Some(here.as_str()) {
                    *told = Some((here.clone(), Vec::new()));
                    if !send(FromTab::Folder { folder: here, names: Vec::new() }) {
                        return Ok(());
                    }
                }
            }
        }
        let due = last_sent.elapsed() >= Duration::from_millis(8);
        if due && news.any() {
            last_sent = Instant::now();
            let news = std::mem::take(&mut news);
            if let Some(title) = news.title {
                // An empty title hands the name back to what is running, and so does one taken
                // back: sent again at the next look, even if it is what was sent before the
                // program named the tab.
                set_title = title.as_ref().is_some_and(|t| !t.trim().is_empty());
                if !set_title {
                    named.clear();
                }
                if title.is_some_and(|title| !send(FromTab::Title(title_kept(&title)))) {
                    return Ok(());
                }
            }
            if news.copied.is_some_and(|text| !send(FromTab::Copied(text))) || (news.bell && !send(FromTab::Bell)) {
                return Ok(());
            }
        }
        if due && dirty {
            let screen = shown(&mut view);
            dirty = false;
            if last_screen.as_ref() != Some(&screen) {
                last_sent = Instant::now();
                if !send(FromTab::Screen(screen.clone())) {
                    return Ok(());
                }
                last_screen = Some(screen);
            }
        }
    }
}

/// **Who reads a folder's names**, which is done on a thread of its own: one at a time, and a look
/// asked for meanwhile is owed to that one, the last such look alone.
#[derive(Default)]
struct Reading {
    busy: bool,
    owed: Option<String>,
}

impl Reading {
    /// A look at this folder is wanted: whether to begin reading it. Where somebody is reading,
    /// it is theirs to do next.
    fn wanted(&mut self, here: &str) -> bool {
        if self.busy {
            self.owed = Some(here.to_string());
        }
        !std::mem::replace(&mut self.busy, true)
    }

    /// One reading is over: the folder to read next, where a look was asked for meanwhile. With
    /// none, nobody is reading.
    fn over(&mut self) -> Option<String> {
        let next = self.owed.take();
        self.busy = next.is_some();
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_look_asked_for_while_a_folder_is_read_is_done_after_it() {
        let mut reading = Reading::default();
        assert!(reading.wanted("/a"), "nobody is reading: it begins");
        // Asked again meanwhile, in the same folder (a file made there since): owed, not begun twice.
        assert!(!reading.wanted("/a"));
        assert_eq!(reading.over().as_deref(), Some("/a"), "read again by the one who was reading");
        // The last look counts, wherever the shell has gone since.
        assert!(!reading.wanted("/b"));
        assert!(!reading.wanted("/c"));
        assert_eq!(reading.over().as_deref(), Some("/c"));
        // Nothing asked for meanwhile: nobody reads, and the next look begins.
        assert_eq!(reading.over(), None);
        assert!(reading.wanted("/a"));
    }

    #[test]
    fn the_cube_and_the_greys_are_xterms() {
        let colours = alacritty_terminal::term::color::Colors::default();
        assert_eq!(indexed(16, &colours), [0, 0, 0]);
        assert_eq!(indexed(231, &colours), [255, 255, 255]);
        assert_eq!(indexed(196, &colours), [255, 0, 0]);
        assert_eq!(indexed(232, &colours), [8, 8, 8]);
    }

    #[test]
    fn the_shell_is_told_its_text_is_utf8_where_nothing_says_what_it_is() {
        let with = |set: &[(&str, &str)]| characters(|name| set.iter().find(|(n, _)| *n == name).map(|(_, v)| v.into())).map(|(name, _)| name);
        assert_eq!(with(&[]).as_deref(), Some("LC_CTYPE"));
        assert_eq!(with(&[("LANG", ""), ("LC_ALL", "")]).as_deref(), Some("LC_CTYPE"));
        // Whatever a person has it as is theirs.
        for name in ["LANG", "LC_CTYPE", "LC_ALL"] {
            assert_eq!(with(&[(name, "C")]), None, "{name}");
        }
    }

    #[test]
    fn a_title_of_thousands_is_kept_to_what_a_bar_could_show() {
        // What a program's title of 5000 bytes comes to in the terminal, and what is passed on.
        let (events, _heard) = channel();
        let listener = Listener::new(events);
        let mut term = Term::new(Config::default(), &Size { cols: 6, rows: 2 }, listener.clone());
        let mut parser = alacritty_terminal::vte::ansi::Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new();
        parser.advance(&mut term, format!("\x1b]0;{}\x07", "a".repeat(5000)).as_bytes());
        let title = taken(&listener.said).title.unwrap().unwrap();
        assert!(title.len() > 4096);
        assert_eq!(title_kept(&title), "a".repeat(TITLE_MOST));
        // By characters, whole ones; a short title as it is.
        assert_eq!(title_kept(&"\u{65e5}".repeat(300)).chars().count(), TITLE_MOST);
        assert_eq!(title_kept("vim notes.txt"), "vim notes.txt");
    }

    #[test]
    fn the_loop_waits_for_the_sooner_of_what_is_due_or_for_nothing() {
        let now = Instant::now();
        let later = now + Duration::from_secs(1);
        assert_eq!(sooner(None, None), None);
        assert_eq!(sooner(Some(later), None), Some(later));
        assert_eq!(sooner(None, Some(now)), Some(now));
        assert_eq!(sooner(Some(later), Some(now)), Some(now));
    }

    #[test]
    fn marks_of_no_width_go_with_their_cells_character() {
        let (events, _heard) = channel();
        let mut term = Term::new(Config::default(), &Size { cols: 6, rows: 2 }, Listener::new(events));
        let mut parser = alacritty_terminal::vte::ansi::Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new();
        // e and a combining acute; a heart and the selector that makes it an emoji.
        parser.advance(&mut term, "e\u{301}x\u{2764}\u{fe0f}".as_bytes());
        let screen = snapshot(&term);
        assert_eq!(screen.cells[0].c, 'e');
        assert_eq!(screen.marks_at(0), Some("\u{301}"));
        assert_eq!(screen.marks_at(1), None);
        assert_eq!(screen.marks_at(2), Some("\u{fe0f}"));
        assert_eq!(screen.marks.len(), 2);
    }

    #[test]
    fn marks_without_end_are_not_all_kept() {
        let (events, _heard) = channel();
        let mut term = Term::new(Config::default(), &Size { cols: 6, rows: 2 }, Listener::new(events));
        let mut parser = alacritty_terminal::vte::ansi::Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new();
        parser.advance(&mut term, format!("e\u{301}\u{65e5}{}x", "\u{302}".repeat(5000)).as_bytes());
        let before = snapshot(&term);
        thin_marks(&mut term);
        // Shown as it was, wide as it was, and kept with as many as are kept.
        assert_eq!(snapshot(&term), before);
        assert_eq!(term.grid()[Line(0)][Column(1)].zerowidth().map(<[char]>::len), Some(MARKS_MOST));
        assert_eq!(term.grid()[Line(0)][Column(0)].zerowidth(), Some(&['\u{301}'][..]));
        select_from(&mut term, 0, 0, false);
        select_to(&mut term, 3, 0, true);
        assert_eq!(selected(&mut term).unwrap(), format!("e\u{301}\u{65e5}{}x", "\u{302}".repeat(MARKS_MOST)));
    }

    #[test]
    fn a_selection_keeps_its_start_while_output_scrolls() {
        let (events, _heard) = channel();
        let mut term = Term::new(Config::default(), &Size { cols: 10, rows: 3 }, Listener::new(events));
        let mut parser = alacritty_terminal::vte::ansi::Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new();
        parser.advance(&mut term, b"one\r\ntwo\r\nthree");
        // Pressed on "two", the screen's second row.
        select_from(&mut term, 0, 1, false);
        // A line written meanwhile: "two" is now the first row, "three" the second.
        parser.advance(&mut term, b"\r\nfour");
        select_to(&mut term, 4, 1, true);
        assert_eq!(term.selection_to_string().as_deref(), Some("two\nthree"));
        // Back to where it began, and on along its own line.
        select_to(&mut term, 0, 0, false);
        assert_eq!(term.selection_to_string(), None);
        select_to(&mut term, 2, 0, true);
        assert_eq!(term.selection_to_string().as_deref(), Some("two"));
    }

    #[test]
    fn a_selection_to_a_row_the_screen_does_not_have_ends_at_its_last() {
        let (events, _heard) = channel();
        let mut term = Term::new(Config::default(), &Size { cols: 10, rows: 3 }, Listener::new(events));
        let mut parser = alacritty_terminal::vte::ansi::Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new();
        parser.advance(&mut term, b"zero\r\none\r\ntwo\r\nthree");
        select_from(&mut term, 0, 1, false);
        select_to(&mut term, 400, 9, true);
        assert_eq!(selected(&mut term).as_deref(), Some("two\nthree"));
        // Looking back at what has gone up, too.
        term.scroll_display(Scroll::Top);
        select_from(&mut term, 0, u16::MAX, false);
        select_to(&mut term, 9, u16::MAX, true);
        assert_eq!(selected(&mut term).as_deref(), Some("two"));
        // And from one cell to another, said the wrong way round.
        select_between(&mut term, (u16::MAX, u16::MAX), (0, 1));
        assert_eq!(selected(&mut term).as_deref(), Some("one\ntwo"));
        select_between(&mut term, (2, 0), (1, 0));
        assert_eq!(selected(&mut term).as_deref(), Some("er"));
    }

    #[test]
    fn a_letter_with_an_accent_is_taken_away_whole() {
        use std::io::{Read, Write};
        let (master, slave) = terminal(WindowSize { num_lines: 7, num_cols: 30, cell_width: 9, cell_height: 18 }).unwrap();
        let mut size: libc::winsize = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { libc::ioctl(std::os::fd::AsRawFd::as_raw_fd(&slave), libc::TIOCGWINSZ as _, &mut size) }, 0);
        assert_eq!((size.ws_row, size.ws_col, size.ws_xpixel, size.ws_ypixel), (7, 30, 270, 126));
        // A program reading a line the driver keeps, as `cat` does: typed, one Backspace, Return.
        std::fs::File::from(master.try_clone().unwrap()).write_all("caf\u{e9}\x7fe\n".as_bytes()).unwrap();
        let mut line = [0u8; 64];
        let read = std::fs::File::from(slave).read(&mut line).unwrap();
        assert_eq!(std::str::from_utf8(&line[..read]), Ok("cafe\n"));
    }

    #[test]
    fn what_a_program_says_over_and_over_waits_once() {
        let (events, heard) = channel();
        let listener = Listener::new(events);
        let mut term = Term::new(Config::default(), &Size { cols: 6, rows: 2 }, listener.clone());
        let mut parser = alacritty_terminal::vte::ansi::Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new();
        parser.advance(&mut term, &b"\x07\x1b]0;one\x07\x1b[c\x1b]10;?\x07\x1b[6n\x1b]2;two\x07\x1b]52;c;?\x07".repeat(3000));
        // The loop is told once for all of it, and finds one of each; the questions in their
        // order, since a program takes the answer to the last for the end of the answers.
        assert_eq!(heard.try_iter().count(), 1);
        let said = taken(&listener.said);
        assert!(said.bell && said.told);
        assert_eq!(said.title, Some(Some("two".into())));
        assert_eq!(said.answers.len(), ANSWERS_MOST);
        assert!(matches!(&said.answers[..3], [Event::PtyWrite(who), Event::ColorRequest(256, _), Event::PtyWrite(at)] if who == "\x1b[?6c" && at == "\x1b[1;1R"));
        // Nothing of the clipboard was asked for or given.
        assert_eq!(said.copied, None);
        // And once more for what comes after it was taken.
        parser.advance(&mut term, b"\x07");
        assert_eq!(heard.try_iter().count(), 1);
    }

    #[test]
    fn a_program_that_does_not_read_its_answers_is_given_no_more_than_so_many() {
        use std::io::{Read, Write};
        let (mut master, mut slave) = (0, 0);
        assert_eq!(unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) }, 0);
        // As a full-screen program sets it: nothing echoed, nothing waited for.
        let mut set: libc::termios = unsafe { std::mem::zeroed() };
        unsafe {
            libc::tcgetattr(slave, &mut set);
            libc::cfmakeraw(&mut set);
            libc::tcsetattr(slave, libc::TCSANOW, &set);
            libc::fcntl(master, libc::F_SETFL, libc::O_NONBLOCK);
            libc::fcntl(slave, libc::F_SETFL, libc::O_NONBLOCK);
        }
        let (mut to, mut program) = unsafe { (std::fs::File::from_raw_fd(master), std::fs::File::from_raw_fd(slave)) };
        let mut unread = Unread::default();
        // While it is read, any number.
        assert!((0..20_000).all(|_| unread.goes(master, 10)));
        // Its input full: as much again, and no more. Full is when the driver has refused three
        // times, a moment apart: it moves on what it holds a moment after its first refusal, and
        // has room again (here in one of ten runs within these askings; on GitHub's machines in
        // the one that counted, 2026-12-29).
        let mut refused = 0;
        while refused < 3 {
            if to.write(&[b'x'; 1000]).is_ok() {
                refused = 0;
            } else {
                refused += 1;
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        let gone = (0..20_000).filter(|_| unread.goes(master, 10)).count();
        assert!((UNREAD_MOST / 10 - 1..=UNREAD_MOST / 10).contains(&gone), "{gone}");
        // Read once more, it is answered once more.
        let mut bytes = [0u8; 65536];
        let until = Instant::now() + Duration::from_secs(10);
        while !unread.goes(master, 10) {
            assert!(Instant::now() < until);
            let _ = program.read(&mut bytes);
        }
    }

    #[test]
    fn a_copy_that_ends_where_a_wide_character_did_not_fit_is_what_is_selected() {
        let (events, _heard) = channel();
        let mut term = Term::new(Config::default(), &Size { cols: 5, rows: 4 }, Listener::new(events));
        let mut parser = alacritty_terminal::vte::ansi::Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new();
        // Two characters two cells wide fit in five cells, and the third goes on the next row.
        parser.advance(&mut term, "$ ls\r\n\u{65e5}\u{672c}\u{8a9e}.".as_bytes());
        select_from(&mut term, 0, 1, false);
        select_to(&mut term, 4, 1, true);
        // (It was those two and the "$" of the row above.)
        assert_eq!(selected(&mut term).as_deref(), Some("\u{65e5}\u{672c}"));
        // On over the next row it is one line, whole.
        select_to(&mut term, 2, 2, true);
        assert_eq!(selected(&mut term).as_deref(), Some("\u{65e5}\u{672c}\u{8a9e}."));
        select_to(&mut term, 0, 1, false);
        assert_eq!(selected(&mut term), None);
    }

    #[test]
    fn what_a_program_hides_is_neither_copied_nor_told_of() {
        let (events, _heard) = channel();
        let mut term = Term::new(Config::default(), &Size { cols: 20, rows: 5 }, Listener::new(events));
        let mut parser = alacritty_terminal::vte::ansi::Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new();
        // A password at the end of its line, one with more after it, and one of wide letters with a
        // mark on one, that goes on over the end of the row.
        let hidden = "\u{65e5}e\u{301}\u{672c}";
        parser.advance(&mut term, format!("Password: \x1b[8mhunter2\x1b[m\r\nkey=\x1b[8mabc\x1b[28m; ok\r\nlonger than a row: \x1b[8m{hidden}\x1b[m\r\nend").as_bytes());
        let before = snapshot(&term);
        let told = crate::screen_lines(&before);
        assert_eq!(told, ["Password:", "key=   ; ok", "longer than a row:", "", "end"]);
        // Nor is it in what the window is sent at all.
        let sent: String = before.cells.iter().map(|c| c.c).chain(before.marks.iter().flat_map(|(_, m)| m.chars())).collect();
        assert!(!sent.contains("hunter2") && !sent.contains("abc") && !hidden.chars().any(|c| sent.contains(c) && c != 'e'), "{sent:?}");

        select_from(&mut term, 0, 0, false);
        select_to(&mut term, 19, 4, true);
        let copied = selected(&mut term).unwrap();
        assert!(!["hunter2", "abc", "\u{65e5}", "\u{301}", "\u{672c}"].iter().any(|secret| copied.contains(secret)), "{copied:?}");
        assert!(copied.starts_with("Password:\nkey=   ; ok\nlonger than a row:"), "{copied:?}");
        assert!(copied.ends_with("\nend"), "{copied:?}");
        // It is still there for the program, which may show it again; and a selection of it alone
        // is nothing.
        assert_eq!(term.grid()[Line(0)][Column(10)].c, 'h');
        select_from(&mut term, 10, 0, false);
        select_to(&mut term, 16, 0, true);
        assert_eq!(selected(&mut term).as_deref(), Some(""));
        term.selection = None;
        let screen = snapshot(&term);
        assert_eq!(screen, before);
    }

    #[test]
    fn a_program_that_asked_for_the_mouse_hears_it_in_its_own_form() {
        let sgr = TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE;
        assert_eq!(mouse_report(sgr, 0, true, false, 4, 2).unwrap(), b"\x1b[<0;5;3M");
        assert_eq!(mouse_report(sgr, 0, false, false, 4, 2).unwrap(), b"\x1b[<0;5;3m");
        assert_eq!(mouse_report(TermMode::MOUSE_REPORT_CLICK, 0, true, false, 0, 0).unwrap(), vec![0x1b, b'[', b'M', 32, 33, 33]);
        assert!(mouse_report(TermMode::empty(), 0, true, false, 0, 0).is_none());
    }

    /// Numbers that look random and are the same for the same seed (SplitMix64).
    struct Dice(u64);

    impl Dice {
        fn roll(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        }
        fn below(&mut self, n: usize) -> usize {
            (self.roll() % n as u64) as usize
        }
        fn one<'a, T: ?Sized>(&mut self, of: &[&'a T]) -> &'a T {
            of[self.below(of.len())]
        }
    }

    /// Something a program could write: bytes of no meaning, or a sequence that is well formed
    /// and as far out as it can be asked for.
    fn written(dice: &mut Dice, out: &mut Vec<u8>) {
        const NUMBERS: &[&str] = &["", "0", "1", "2", "3", "7", "8", "23", "24", "25", "79", "80", "81", "255", "9999", "32767", "32768", "65535", "65536", "2147483647", "2147483648", "4294967296", "99999999999999999999", "38;5;300", "38:2::1:2:3", "48;2;999;0;1", "?25", "?6"];
        const MODES: &[&str] = &["1", "3", "4", "5", "6", "7", "9", "12", "20", "25", "47", "1000", "1002", "1003", "1004", "1005", "1006", "1007", "1042", "1047", "1048", "1049", "2004", "2026", "65535"];
        const TEXT: &[&str] = &["a", "Z", " ", "\t", "\t\t", "\r\n", "\n", "\r", "\x08", "\x07", "\x0b", "\x0c", "\x0e", "\x0f", "\u{65e5}", "\u{1f600}", "\u{1f468}\u{200d}\u{1f469}", "e\u{301}", "\u{301}", "\u{fe0f}", "\u{200b}", "\u{202e}", "\u{ad}", "\u{3000}", "\u{10ffff}", "word word word word"];
        const STRINGS: &[&str] = &["0;title", "2;", "4;1;?", "4;256;?;300;red", "4;1;rgb:ff/00/00", "8;;http://a.b/c", "8;id=x;file:///etc/passwd", "8;;", "10;?", "11;?;?;?", "12;?", "50;CursorShape=1", "52;c;aGVsbG8=", "52;c;?", "52;;!!", "104", "104;1;999", "110", "112", "1337;File=:AAAA", ""];
        match dice.below(16) {
            0 | 1 => (0..dice.below(24)).for_each(|_| out.push(dice.roll() as u8)),
            2..=5 => (0..1 + dice.below(6)).for_each(|_| out.extend_from_slice(dice.one(TEXT).as_bytes())),
            6 => out.extend(dice.one(TEXT).repeat(1 + dice.below(300)).bytes()),
            7..=10 => {
                // Every final byte there is, with none to twenty numbers and the marks between.
                out.extend_from_slice(b"\x1b[");
                out.extend_from_slice(dice.one(&["", "", "", "?", ">", "=", "<"]).as_bytes());
                let numbers: Vec<&str> = (0..if dice.below(8) == 0 { 20 } else { dice.below(4) }).map(|_| dice.one(NUMBERS)).collect();
                out.extend_from_slice(numbers.join(dice.one(&[";", ":"])).as_bytes());
                out.extend_from_slice(dice.one(&["", "", "", "", " ", "!", "$", "'", "\"", "\x18", "\x1b"]).as_bytes());
                out.push(b'@' + dice.below(63) as u8);
            }
            11 | 12 => out.extend_from_slice(format!("\x1b[{}{}{}", dice.one(&["?", "?", ""]), dice.one(MODES), dice.one(&["h", "l", "$p"])).as_bytes()),
            13 => out.extend_from_slice(format!("\x1b{}", dice.one(&["7", "8", "D", "E", "H", "M", "Z", "c", "=", ">", "#8", "(0", "(B", ")0", "*B", "n", "o", "\\", "P1$r", "_x", "^x", "X"])).as_bytes()),
            14 => out.extend_from_slice(format!("\x1b]{}{}", dice.one(STRINGS), dice.one(&["\x07", "\x1b\\", "\x18", ""])).as_bytes()),
            _ => out.extend_from_slice(format!("\x1b[{};{}r\x1b[{};{}H", dice.one(NUMBERS), dice.one(NUMBERS), dice.one(NUMBERS), dice.one(NUMBERS)).as_bytes()),
        }
    }

    /// **Nothing a program writes ends the tab.** Four hundred things a program could write to each
    /// of forty screens, of every size, with the window resized, the view scrolled and text
    /// selected and copied meanwhile, as the tab's loop does each. `SPATIQUILL_FUZZ` is how many
    /// screens are gone through, for a longer run (6000 were, 2026-12-29).
    #[test]
    fn nothing_a_program_writes_ends_the_tab() {
        let screens: u64 = std::env::var("SPATIQUILL_FUZZ").ok().and_then(|n| n.parse().ok()).unwrap_or(40);
        for seed in 0..screens {
            let mut dice = Dice(seed);
            let size = |dice: &mut Dice| Size { cols: dice.one(&[&2usize, &3, &9, &80, &81, &300]).to_owned(), rows: dice.one(&[&1usize, &2, &3, &24, &60]).to_owned() };
            let (events, heard) = channel();
            let listener = Listener::new(events);
            let mut term = Term::new(Config { scrolling_history: *dice.one(&[&0, &5, &200]), ..Config::default() }, &size(&mut dice), listener.clone());
            let mut parser = alacritty_terminal::vte::ansi::Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new();
            let mut view = View::default();
            for step in 0..400 {
                let mut bytes = Vec::new();
                written(&mut dice, &mut bytes);
                let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    parser.advance(&mut term, &bytes);
                    view.settle(&mut term);
                    // (A row may be one the screen no longer has.)
                    let row = dice.below(term.screen_lines() + 3) as u16;
                    match dice.below(24) {
                        0 => term.resize(size(&mut dice)),
                        1 => term.scroll_display(Scroll::Delta(dice.below(400) as i32 - 200)),
                        2 => select_from(&mut term, dice.below(400) as u16, row, dice.below(2) == 0),
                        3 | 4 => select_to(&mut term, dice.below(400) as u16, row, dice.below(2) == 0),
                        5 => parser.stop_sync(&mut term),
                        6 => drop(selected(&mut term)),
                        _ => {}
                    }
                    view.seen(&term);
                    // The second half of a wide character left alone in the first column, and the
                    // cursor on it: the emulator counts one column before it, which a build with
                    // overflow checks panics at (as released, the cursor is not drawn).
                    let at = term.grid().cursor.point;
                    if at.column.0 == 0 && term.grid()[at].flags.contains(Flags::WIDE_CHAR_SPACER) {
                        return;
                    }
                    let screen = snapshot(&term);
                    assert_eq!(screen.cells.len(), screen.cols as usize * screen.rows as usize);
                }));
                assert!(done.is_ok(), "seed {seed}, step {step}: {:?}", String::from_utf8_lossy(&bytes));
                heard.try_iter().for_each(drop);
                drop(taken(&listener.said));
            }
        }
    }
}
