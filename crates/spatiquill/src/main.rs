//! SpatiQuill: Spatiand's terminal.
//!
//! A full terminal (docs/spatiand-apps.md), drawn straight into the room, running the
//! platform's own shell. **Every tab is a process of its own** (`spatiquill --tab`, see
//! `tab.rs`): it holds the shell's pseudo-terminal and the emulator, and tells the window what
//! its screen shows. One process holds all of SpatiQuill's windows, so a tab can be dragged
//! along the bar to reorder it, off the window into a window of its own, or onto another
//! SpatiQuill window -- and starting SpatiQuill again opens a window in the process already
//! running.
//!
//! ```text
//! spatiquill           a window, with a tab
//! spatiquill --tab     a tab, spoken to over its standard input and output
//! ```

mod grid;
mod keys;
mod proc;
mod sieve;
mod tab;
mod wire;

use std::collections::HashMap;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use spatiand_app::ui::{self, look, theme, Confirm, Input, MenuSaid, Painter, Rect, Row, TabBar, TabFlight, TabHit, TabLook};
use spatiand_app::{instance, App, Button as PointerButton, Event, Key, Modifiers, WindowId};

use grid::Grid;
use wire::{FromTab, Gather, Screen, ToTab};

const WINDOW: (u32, u32) = (1280, 820);
const BAR: f32 = TabBar::HEIGHT;
const MARGIN: f32 = 18.0;
/// How long a press held still on the text opens the menu (as `spatishelf`'s does).
const HOLD_FOR_MENU: Duration = Duration::from_millis(800);
const TEXT_PX: f32 = 24.0;
/// How long a tab's mark on the bar is lit after its bell rang, and how long the note of a tab
/// or a window that would not start stays.
const BELL_SHOWN: Duration = Duration::from_secs(3);
const FAILED_SHOWN: Duration = Duration::from_secs(8);
/// The cursor's blink: lit for this long after a key, then dark and lit by turns of the half.
const BLINK_AFTER_KEY: Duration = Duration::from_millis(900);
const BLINK_HALF: Duration = Duration::from_millis(530);

/// Whether the cursor is in the lit half of its blink, this long after the last key.
fn blink_lit(since_key: Duration) -> bool {
    since_key < BLINK_AFTER_KEY || (since_key.as_millis() / BLINK_HALF.as_millis()) % 2 == 0
}

/// How long after the last key the blink next turns, this long after it: what the window's
/// loop waits for, rather than looking four times a second whether it has. (The time after a
/// key ends in a dark half, so the first turn is to dark.)
fn blink_turns(since_key: Duration) -> Duration {
    if since_key < BLINK_AFTER_KEY {
        return BLINK_AFTER_KEY;
    }
    BLINK_HALF * ((since_key.as_millis() / BLINK_HALF.as_millis()) as u32 + 1)
}

#[cfg(test)]
mod blink_tests {
    use super::*;

    #[test]
    fn the_blink_turns_when_it_is_said_to() {
        // From any moment, the cursor is as it is until the turn, and the other way from it.
        let ms = Duration::from_millis;
        for at in (0..5000).step_by(37).map(ms) {
            let turn = blink_turns(at);
            assert!(turn > at, "{at:?}");
            assert_eq!(blink_lit(turn - ms(1)), blink_lit(at), "{at:?}");
            assert_ne!(blink_lit(turn), blink_lit(at), "{at:?}");
        }
        assert!(blink_lit(ms(0)) && blink_lit(ms(899)) && !blink_lit(ms(900)));
    }
}

enum TabState {
    Running,
    /// The tab's process went without saying its shell had: it crashed.
    Crashed(String),
}

struct Tab {
    child: Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
    gather: Gather,
    screen: Screen,
    title: String,
    /// The folder its shell is in, and the names in it, as the tab last said.
    folder: String,
    names: Vec<String>,
    state: TabState,
    /// The size it was last told, so that it is told only when that changes.
    told: (u16, u16, u16, u16),
    rang: Option<Instant>,
    /// Told that it is the one in use (`ToTab::Focus`), so that it is told when it is not.
    in_use: bool,
}

impl Tab {
    fn spawn(folder: Option<&Path>) -> Result<Tab, String> {
        // The program running now, by the kernel's own link to it: when it has been replaced
        // while running (an update), current_exe() is "... (deleted)" and nothing starts.
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let exe = PathBuf::from("/proc/self/exe");
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let exe = std::env::current_exe().map_err(|e| format!("A tab would not start: {e}."))?;
        let mut command = Command::new(exe);
        // Where its shell starts: a folder SpatiShelf opened it in, or home.
        match folder.filter(|f| f.is_dir()) {
            Some(folder) => command.env("SPATIQUILL_FOLDER", folder),
            None => command.env_remove("SPATIQUILL_FOLDER"),
        };
        let mut child = command.arg("--tab").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().map_err(|e| format!("A tab would not start: {e}."))?;
        let stdin = child.stdin.take().ok_or("No way to talk to the tab.")?;
        let stdout = child.stdout.take().ok_or("No way to hear the tab.")?;
        unsafe {
            let fd = stdout.as_raw_fd();
            libc::fcntl(fd, libc::F_SETFL, libc::fcntl(fd, libc::F_GETFL) | libc::O_NONBLOCK);
        }
        Ok(Tab { child, stdin, stdout, gather: Gather::default(), screen: Screen::default(), title: String::new(), folder: String::new(), names: Vec::new(), state: TabState::Running, told: (0, 0, 0, 0), rang: None, in_use: false })
    }

    fn tell(&mut self, message: &ToTab) {
        if matches!(self.state, TabState::Running) {
            let _ = wire::send(&mut self.stdin, &message.encode());
        }
    }

    fn label(&self) -> String {
        match &self.state {
            TabState::Crashed(_) => "Stopped".to_string(),
            TabState::Running if self.title.trim().is_empty() => "Shell".to_string(),
            TabState::Running => self.title.trim().to_string(),
        }
    }
}

struct Win {
    id: WindowId,
    /// Something dragged over the window from elsewhere, and the form it would be taken in.
    dropping: Option<&'static str>,
    tabs: Vec<u64>,
    active: usize,
    size: (u32, u32),
    ready: bool,
    /// Something in it has changed since it was drawn: only such a window is drawn again (and
    /// one whose cursor blinks).
    dirty: bool,
    /// The cursor's blink as last drawn.
    blink_drawn: bool,
    focused: bool,
    pointer: (f32, f32),
    /// Scrolling not yet a whole line.
    wheel: f32,
    hover: Hover,
    /// Selecting text with the pointer: where it started and where it is, in cells.
    selecting: Option<((u16, u16), (u16, u16))>,
    pressed_in_text: bool,
    /// The cell of the last mouse report to a program that asked for the mouse: a drag is
    /// reported only when it reaches another cell, and a button let go of off the terminal is
    /// let go of there.
    mouse_cell: Option<(u16, u16)>,
    /// The tabs along the top, more than fit scrolled along it, the active one always on show;
    /// a tab held on it is dragged along it or torn off it (the SDK's).
    bar: TabBar,
    last_click: Option<(Instant, (u16, u16))>,
    /// A press on the text that has not moved: when and where. Held for `HOLD_FOR_MENU`, it
    /// opens the menu there, as the right button does (a head pointer has no right button).
    held: Option<(Instant, (f32, f32))>,
    menu: Option<Menu>,
    /// A question over the window, and what a yes to it does.
    asking: Option<(Confirm, Asked)>,
}

/// What a question is about, which a yes to it does.
enum Asked {
    /// Closing what has programs running in it, as Terminal on a Mac asks. With the programs it
    /// named, which a yes closes and no others.
    Close(Closing, Vec<String>),
    /// Pasting what would run as it arrives (`keys::paste_question`) into this tab: the text that
    /// was asked about, whatever the clipboard holds by the time of the yes.
    Paste(u64, Vec<u8>),
}

impl Asked {
    /// Whether it is about this tab alone, and goes when the tab does.
    fn of_tab(&self, tab: u64) -> bool {
        matches!(self, Asked::Close(Closing::Tab(t), _) | Asked::Paste(t, _) if *t == tab)
    }
}

/// What is closed once a question is answered yes.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Closing {
    Tab(u64),
    Window,
    Quit,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Hover {
    Nothing,
    Tab(u64),
    Close(u64),
    Plus,
    Text,
}

struct Quill {
    app: App,
    painter: Option<Painter>,
    grid: Option<Grid>,
    text_px: f32,
    tabs: HashMap<u64, Tab>,
    wins: Vec<Win>,
    next_tab: u64,
    /// Where later starts of SpatiQuill in this room ask for a window here.
    listener: Option<instance::Listener>,
    /// A tab let go of off its window: where it came from and when. If the pointer arrives
    /// on another SpatiQuill window straight after, it was dropped there; if not, it becomes
    /// a window of its own.
    in_flight: Option<TabFlight>,
    typed_at: Instant,
    /// The tab the key pressed last was typed into; `None` for one that was not typed into a
    /// tab. A key still held goes on there and nowhere else (`goes_on`).
    typed_into: Option<u64>,
    /// A tab or a window that would not start, and when: said in every window for a while,
    /// not only in the log.
    failed: Option<(String, Instant)>,
    /// The text's size has changed: the cells are measured again before the next drawing.
    resize_text: bool,
}

/// What the terminal's menu (the right button, where the program has not asked for the mouse)
/// offers.
#[derive(Clone, Copy, PartialEq, Debug)]
enum MenuItem {
    Copy,
    Paste,
    SelectAll,
}

/// The terminal's menu, open at a point of its window.
struct Menu {
    menu: ui::Menu,
    items: Vec<(Row, MenuItem)>,
}

impl Quill {
    fn win(&mut self, id: WindowId) -> Option<&mut Win> {
        self.wins.iter_mut().find(|w| w.id == id)
    }

    fn win_index(&self, id: WindowId) -> Option<usize> {
        self.wins.iter().position(|w| w.id == id)
    }

    fn new_tab(&mut self) -> Option<u64> {
        self.new_tab_in(None)
    }

    fn new_tab_in(&mut self, folder: Option<&Path>) -> Option<u64> {
        match Tab::spawn(folder) {
            Ok(tab) => {
                self.app.watch(tab.stdout.as_raw_fd());
                let id = self.next_tab;
                self.next_tab += 1;
                self.tabs.insert(id, tab);
                Some(id)
            }
            Err(e) => {
                log::error!("{e}");
                self.failed = Some((e, Instant::now()));
                self.wins.iter_mut().for_each(|w| w.dirty = true);
                None
            }
        }
    }

    fn open_window(&mut self, tabs: Vec<u64>) -> WindowId {
        let id = self.app.open("SpatiQuill", WINDOW);
        self.wins.push(Win {
            id,
            tabs,
            active: 0,
            size: WINDOW,
            ready: false,
            dirty: true,
            blink_drawn: true,
            focused: false,
            pointer: (0.0, 0.0),
            wheel: 0.0,
            hover: Hover::Nothing,
            dropping: None,
            selecting: None,
            pressed_in_text: false,
            mouse_cell: None,
            bar: TabBar::default(),
            last_click: None,
            held: None,
            menu: None,
            asking: None,
        });
        id
    }

    fn new_window(&mut self) {
        self.new_window_in(None);
    }

    fn new_window_in(&mut self, folder: Option<&Path>) {
        if let Some(tab) = self.new_tab_in(folder) {
            self.open_window(vec![tab]);
        }
    }

    /// The terminal's place in a window, and how many cells fit in it.
    fn text_area(&self, size: (u32, u32)) -> (Rect, u16, u16) {
        let area = Rect::new(MARGIN, BAR + 10.0, size.0 as f32 - MARGIN * 2.0, size.1 as f32 - BAR - 10.0 - MARGIN);
        let (cw, ch) = self.grid.as_ref().map_or((TEXT_PX * 0.6, TEXT_PX * 1.28), |g| g.cell);
        let cols = ((area.w / cw).floor() as u16).max(2);
        let rows = ((area.h / ch).floor() as u16).max(1);
        (area, cols, rows)
    }

    /// Tell every tab of every window how big it is, where that has changed.
    fn size_tabs(&mut self) {
        let cell = self.grid.as_ref().map(|g| (g.cell.0 as u16, g.cell.1 as u16));
        let Some((cw, ch)) = cell else { return };
        let sizes: Vec<(Vec<u64>, u16, u16)> = self.wins.iter().map(|w| {
            let (_, cols, rows) = self.text_area(w.size);
            (w.tabs.clone(), cols, rows)
        }).collect();
        for (tabs, cols, rows) in sizes {
            for id in tabs {
                if let Some(tab) = self.tabs.get_mut(&id) {
                    let size = (cols, rows, cw, ch);
                    if tab.told != size {
                        tab.told = size;
                        tab.tell(&ToTab::Resize { cols, rows, cell_w: cw, cell_h: ch });
                    }
                }
            }
        }
    }

    fn close_tab(&mut self, id: u64) {
        if let Some(mut tab) = self.tabs.remove(&id) {
            self.app.unwatch(tab.stdout.as_raw_fd());
            // Ended at once. Its shell is told by its terminal closing (SIGHUP), the same as when
            // the tab goes on its own; waiting for it to go was up to 300 ms a tab, for a tab
            // stuck writing to an output no one read any more longer still.
            drop(tab.stdout);
            let _ = tab.child.kill();
            let _ = tab.child.wait();
        }
        // On its way to another window, or held by the pointer: it is going nowhere now.
        if self.in_flight.is_some_and(|f| f.tab == id) {
            self.in_flight = None;
        }
        for win in &mut self.wins {
            win.bar.forget(id);
            if let Some(at) = win.tabs.iter().position(|&t| t == id) {
                win.tabs.remove(at);
                if win.active > at || win.active >= win.tabs.len() {
                    win.active = win.active.saturating_sub(1);
                }
                win.dirty = true;
            }
        }
        self.close_empty_windows();
    }

    /// The programs running in these tabs beyond their shells (`proc::running`).
    fn running_in(&self, tabs: &[u64]) -> Vec<String> {
        tabs.iter().filter_map(|t| self.tabs.get(t)).filter(|t| matches!(t.state, TabState::Running)).flat_map(|t| proc::running(t.child.id() as i32)).collect()
    }

    /// Close a tab, a window or everything -- asking first, in `window`, when a program is
    /// running in what would close, as Terminal on a Mac does. `false` when SpatiQuill is to end.
    fn ask_close(&mut self, window: WindowId, closing: Closing) -> bool {
        self.ask_close_after(window, closing, &[])
    }

    /// The same, once a question named the programs `asked`: closed now if nothing runs in
    /// what would close that it did not name -- what is there is worked out again, since a
    /// program can have started, or a tab come into the window, while it was asked -- and
    /// asked again if something does.
    fn ask_close_after(&mut self, window: WindowId, closing: Closing, asked: &[String]) -> bool {
        let Some(w) = self.win_index(window) else { return true };
        let tabs: Vec<u64> = match closing {
            Closing::Tab(tab) => vec![tab],
            Closing::Window => self.wins[w].tabs.clone(),
            Closing::Quit => self.wins.iter().flat_map(|w| w.tabs.clone()).collect(),
        };
        let running = self.running_in(&tabs);
        if !more_than_asked(&running, asked) {
            return self.close(window, closing);
        }
        let names = proc::listed(&running);
        let (text, yes) = match closing {
            Closing::Tab(_) => (format!("Close this tab? {names} is still running in it, and closing the tab ends it."), "Close"),
            Closing::Window => (format!("Close this window? {names} is still running in its tabs, and closing the window ends it."), "Close"),
            Closing::Quit => (format!("Quit SpatiQuill? {names} is still running, and quitting ends it."), "Quit"),
        };
        // (How many and not which: what a person runs is theirs, and not the log's.)
        log::info!("asking before {closing:?}: {} running", running.len());
        self.wins[w].menu = None;
        self.wins[w].asking = Some((Confirm::careful(text, yes, "Cancel"), Asked::Close(closing, running)));
        true
    }

    /// Close without asking. `false` when nothing is left and SpatiQuill is to end.
    fn close(&mut self, window: WindowId, closing: Closing) -> bool {
        match closing {
            Closing::Tab(tab) => self.close_tab(tab),
            Closing::Window => self.close_window(window),
            Closing::Quit => {
                log::info!("quit");
                let all: Vec<WindowId> = self.wins.iter().map(|w| w.id).collect();
                for id in all {
                    self.close_window(id);
                }
            }
        }
        !self.wins.is_empty()
    }

    fn close_empty_windows(&mut self) {
        let empty: Vec<WindowId> = self.wins.iter().filter(|w| w.tabs.is_empty()).map(|w| w.id).collect();
        for id in empty {
            self.app.close(id);
            self.wins.retain(|w| w.id != id);
        }
    }

    fn close_window(&mut self, id: WindowId) {
        let tabs = self.win(id).map(|w| w.tabs.clone()).unwrap_or_default();
        for tab in tabs {
            self.close_tab(tab);
        }
        if self.win_index(id).is_some() {
            self.app.close(id);
            self.wins.retain(|w| w.id != id);
        }
    }

    /// Move a tab from wherever it is to `to`, at `place` on its bar.
    /// A tab that has gone meanwhile (its shell ended while it was on its way) is not moved:
    /// a window holding a tab that is no more had nothing to show and fell over when clicked.
    fn move_tab(&mut self, tab: u64, to: WindowId, place: Option<usize>) {
        if !self.tabs.contains_key(&tab) {
            self.close_empty_windows();
            return;
        }
        // Not into a window asking whether to close: a yes would end what runs in a tab it
        // never named. The tab stays where it is.
        if self.win(to).is_some_and(|w| w.asking.is_some()) {
            return;
        }
        for win in &mut self.wins {
            if let Some(at) = win.tabs.iter().position(|&t| t == tab) {
                win.tabs.remove(at);
                win.active = win.active.min(win.tabs.len().saturating_sub(1));
                win.dirty = true;
                if win.asking.as_ref().is_some_and(|(_, about)| about.of_tab(tab)) {
                    win.asking = None;
                }
            }
        }
        if let Some(win) = self.win(to) {
            let at = place.unwrap_or(win.tabs.len()).min(win.tabs.len());
            win.tabs.insert(at, tab);
            win.active = at;
            win.dirty = true;
        }
        self.close_empty_windows();
        self.size_tabs();
    }

    /// What the tabs have said.
    fn hear(&mut self) {
        let mut ended = Vec::new();
        let mut copied = None;
        // The tabs with something new to show: only their windows are drawn again.
        let mut changed = Vec::new();
        for (&id, tab) in self.tabs.iter_mut() {
            if !matches!(tab.state, TabState::Running) {
                continue;
            }
            let mut buffer = [0u8; 65536];
            let mut gone = false;
            loop {
                match tab.stdout.read(&mut buffer) {
                    Ok(0) => {
                        gone = true;
                        break;
                    }
                    Ok(n) => tab.gather.push(&buffer[..n]),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => {
                        gone = true;
                        break;
                    }
                }
            }
            let mut exited = false;
            if gone {
                changed.push(id);
            }
            while let Some(message) = tab.gather.next() {
                changed.push(id);
                match message {
                    FromTab::Screen(screen) => tab.screen = screen,
                    FromTab::Title(title) => tab.title = title,
                    FromTab::Folder { folder, names } => (tab.folder, tab.names) = (folder, names),
                    FromTab::Copied(text) => copied = Some(text),
                    FromTab::Bell => tab.rang = Some(Instant::now()),
                    FromTab::Exited(_) => exited = true,
                }
            }
            if exited {
                ended.push(id);
            } else if gone {
                let why = match tab.child.wait() {
                    Ok(status) => {
                        use std::os::unix::process::ExitStatusExt;
                        match status.signal() {
                            Some(signal) => format!("The tab's process was stopped by signal {signal}."),
                            None => format!("The tab's process ended unexpectedly (status {}).", status.code().unwrap_or(-1)),
                        }
                    }
                    Err(e) => format!("The tab's process is gone: {e}"),
                };
                log::warn!("tab {id}: {why}");
                // Its output is at its end, which polls as ready for ever: watched still, the
                // wait would return at once and the loop spin a core until the tab is closed.
                self.app.unwatch(tab.stdout.as_raw_fd());
                tab.state = TabState::Crashed(why);
            }
        }
        for win in &mut self.wins {
            if win.tabs.iter().any(|t| changed.contains(t)) {
                win.dirty = true;
            }
        }
        // Onto the room's clipboard, which is every machine's it can see (the Mac's pasteboard,
        // a host's), as every Spatiand application copies.
        if let Some(text) = copied {
            if !text.is_empty() {
                self.app.copy_text(text);
            }
        }
        // A shell that has finished takes its tab with it, as in every terminal, and a question
        // about that tab with it.
        for id in ended {
            self.close_tab(id);
            for win in &mut self.wins {
                if win.asking.as_ref().is_some_and(|(_, about)| about.of_tab(id)) {
                    win.asking = None;
                }
            }
        }
    }

    fn restart(&mut self, id: u64) {
        let Some(new) = self.new_tab() else { return };
        for win in &mut self.wins {
            for t in win.tabs.iter_mut() {
                if *t == id {
                    *t = new;
                }
            }
        }
        if let Some(tab) = self.tabs.remove(&id) {
            self.app.unwatch(tab.stdout.as_raw_fd());
        }
        self.size_tabs();
    }

    /// Tell the tabs which has the keys: the active tab of a focused window. However that
    /// changed -- the window's focus, another tab chosen by the pointer or a key, a tab opened,
    /// closed, or moved between windows -- the tab that had them hears it has not (a program
    /// that asked for focus reports, vim's autoread, tmux's focus-events; and what a program
    /// writes to the clipboard, which is taken from the tab in use only), and the one that has
    /// them hears it has. It is the keys that say: not a menu or a question over the terminal, nor
    /// a tab being dragged (it is on show in its window until it is in another), nor the pointer.
    fn tell_focus(&mut self) {
        let in_use: Vec<u64> = (0..self.wins.len()).filter(|&w| self.wins[w].focused).filter_map(|w| self.active_tab(w)).collect();
        for (id, now) in focus_news(self.tabs.iter().map(|(&id, tab)| (id, tab.in_use)), &in_use) {
            if let Some(tab) = self.tabs.get_mut(&id) {
                tab.in_use = now;
                tab.tell(&ToTab::Focus(now));
            }
        }
    }

    fn active_tab(&self, win: usize) -> Option<u64> {
        let w = &self.wins[win];
        w.tabs.get(w.active).copied()
    }

    /// The cell at a point of a window, if the point is on the terminal.
    fn cell_at(&self, win: usize, x: f32, y: f32) -> Option<(u16, u16)> {
        let (area, cols, rows) = self.text_area(self.wins[win].size);
        let (cw, ch) = self.grid.as_ref()?.cell;
        if !area.inset(-6.0).contains(x, y) {
            return None;
        }
        let col = (((x - area.x) / cw).floor().max(0.0) as u16).min(cols - 1);
        let row = (((y - area.y) / ch).floor().max(0.0) as u16).min(rows - 1);
        Some((col, row))
    }

    /// Whether a point is in the right half of its cell: a selection begun or ended there
    /// leaves that cell out on its side, as every terminal has it.
    fn right_half(&self, win: usize, x: f32) -> bool {
        let (area, cols, _) = self.text_area(self.wins[win].size);
        let Some((cw, _)) = self.grid.as_ref().map(|g| g.cell) else { return false };
        let at = ((x - area.x) / cw).max(0.0);
        at >= cols as f32 || at.fract() >= 0.5
    }

    fn handle(&mut self, event: Event) -> bool {
        // Dark or light: every window drawn again in the theme's new colours. One picture or
        // two, or another size of eye: drawn again for it.
        if let Event::Look { .. } | Event::Mode(_) | Event::EyeSize { .. } = event {
            self.wins.iter_mut().for_each(|w| w.dirty = true);
            return true;
        }
        let Some(id) = event.window() else { return true };
        let Some(w) = self.win_index(id) else { return true };
        // Drawn again for whatever happened in it -- but not for a pointer that only moved,
        // which in the room it does all the while (it is the head's): that draws again when
        // what it is over changes (`pointer`), or under a menu or a question, which light up
        // what it is on.
        if !matches!(event, Event::PointerMoved { .. }) || self.wins[w].asking.is_some() || self.wins[w].menu.is_some() {
            self.wins[w].dirty = true;
        }
        // Until it is typed into a tab (`key`) a key pressed is typed into none: it may answer a
        // question, or be the menu's.
        if matches!(event, Event::Key { pressed: true, repeat: false, .. }) {
            self.typed_into = None;
        }
        // A question over the window has its input until it is answered; it stays through
        // another Quit, or another close.
        if self.wins[w].asking.is_some() {
            if matches!(event, Event::Quit { .. } | Event::CloseRequested { .. }) {
                if matches!(self.wins[w].asking, Some((_, Asked::Close(..)))) {
                    return true;
                }
                // Closing what a paste was asked about: that is not pasted, and the closing asks
                // what it has to.
                self.wins[w].asking = None;
            }
        }
        if self.wins[w].asking.is_some() {
            if matches!(event, Event::Key { .. } | Event::Button { .. } | Event::Scroll { .. } | Event::PointerMoved { .. } | Event::PointerLeft { .. } | Event::Pinch { .. }) {
                if let Event::PointerMoved { x, y, .. } = event {
                    self.wins[w].pointer = (x, y);
                }
                let answer = Input::of(&event, 1.0).and_then(|input| self.wins[w].asking.as_mut().and_then(|(c, _)| c.input(&input)));
                if let Some(yes) = answer {
                    match self.wins[w].asking.take().map(|(_, about)| about) {
                        Some(Asked::Close(closing, asked)) if yes => return self.ask_close_after(id, closing, &asked),
                        Some(Asked::Paste(tab, text)) if yes => {
                            if let Some(t) = self.tabs.get_mut(&tab) {
                                t.tell(&ToTab::Paste(text));
                            }
                        }
                        _ => {}
                    }
                }
                return true;
            }
        }
        if self.wins[w].menu.is_some() && self.menu_input(w, &event) {
            return true;
        }
        match event {
            Event::Ready { .. } => {
                self.wins[w].ready = true;
                self.size_tabs();
            }
            Event::Resized { width, height, .. } => {
                let size = (width.max(400), height.max(240));
                self.wins[w].size = size;
                self.app.resize(id, size);
                self.size_tabs();
            }
            Event::CloseRequested { .. } => return self.ask_close(id, Closing::Window),
            // Command-Q, or Control-Shift-Q: the left Control-Q is the program's (`main`).
            Event::Quit { .. } => return self.ask_close(id, Closing::Quit),
            Event::Focus { focused, .. } => {
                self.wins[w].focused = focused;
                if !focused {
                    self.wins[w].menu = None;
                }
            }
            Event::PointerMoved { x, y, .. } => self.pointer(w, x, y),
            Event::PointerLeft { .. } => {
                self.wins[w].hover = Hover::Nothing;
                self.wins[w].bar.input(&Input::PointerLeft);
            }
            Event::Button { button, pressed, .. } => self.button(w, button, pressed),
            Event::Scroll { dy, .. } => self.scroll(w, dy),
            Event::Describe { .. } => {
                let description = self.description(w);
                self.app.describe(id, &description);
                // Answered at once, from what the tab last said of its folder; and the tab
                // looks again now, for a folder that has changed without a word on the screen.
                if let Some(t) = self.active_tab(w).and_then(|t| self.tabs.get_mut(&t)) {
                    t.tell(&ToTab::Look);
                }
            }
            Event::Key { key, code, pressed: true, repeat, text, modifiers, .. } => {
                self.typed_at = Instant::now();
                self.key(w, key, code, text.unwrap_or_default(), modifiers, repeat);
            }
            // Files dragged here from anywhere in the room: their paths typed at the prompt, as
            // a terminal does (a folder's too); text, as it is.
            Event::DragEntered { forms, .. } => {
                let form = DROP_FORMS.iter().copied().find(|f| forms.iter().any(|o| o.eq_ignore_ascii_case(f)));
                self.wins[w].dropping = form;
                self.app.accept_drag(form, false);
            }
            Event::DragLeft { .. } => self.wins[w].dropping = None,
            Event::Dropped { .. } => {
                if let Some(form) = self.wins[w].dropping.take() {
                    // Bytes as they come: a file's name need not be UTF-8, and is typed as its own.
                    let bytes = self.app.drop_data(form).unwrap_or_default();
                    let typed = if form == "text/uri-list" { paths_typed(&bytes) } else { bytes };
                    self.paste(w, typed);
                }
                self.app.finish_drop();
            }
            _ => {}
        }
        true
    }

    fn pointer(&mut self, w: usize, x: f32, y: f32) {
        let win = &mut self.wins[w];
        win.pointer = (x, y);
        win.bar.input(&Input::Pointer { x, y });
        // A tab let go of over nothing, now over this window: it was dropped here -- the pointer
        // where it came in, first, so that a click before it moves again is there, not where it
        // was last in this window (in the terminal, where it began a selection).
        if let Some(flight) = self.in_flight.filter(|f| f.lands(self.wins[w].id)) {
            self.in_flight = None;
            let place = self.wins[w].bar.drop_place(x);
            let to = self.wins[w].id;
            self.move_tab(flight.tab, to, place);
            self.wins[w].dirty = true;
            return;
        }
        let win = &mut self.wins[w];
        // A tab dragged, or a press on the text taken across it: drawn as it goes.
        if win.bar.held().is_some() || win.pressed_in_text {
            win.dirty = true;
        }
        if let Some((_, from)) = win.held {
            if (x - from.0).powi(2) + (y - from.1).powi(2) > ui::DRAG_AFTER * ui::DRAG_AFTER {
                win.held = None;
            }
        }
        if win.bar.held().is_some() {
            // Along the bar: the tab goes where the pointer is.
            if let Some((tab, to)) = win.bar.drag(x, y) {
                if let Some(at) = TabBar::reorder(&mut win.tabs, |&t| t, tab, to) {
                    win.active = at;
                }
            }
            return;
        }
        let hover = hover_at(win, x, y);
        if hover != win.hover {
            win.hover = hover;
            win.dirty = true;
        }
        // Dragging across the terminal: a selection, or the program's own mouse.
        if win.pressed_in_text {
            let tab = self.active_tab(w);
            let cell = self.cell_at(w, x, y);
            let mouse = tab.and_then(|t| self.tabs.get(&t)).is_some_and(|t| t.screen.mouse);
            if let (Some(tab), Some(cell)) = (tab, cell) {
                if mouse {
                    if self.wins[w].mouse_cell != Some(cell) {
                        self.wins[w].mouse_cell = Some(cell);
                        if let Some(t) = self.tabs.get_mut(&tab) {
                            t.tell(&ToTab::Mouse { button: 0, pressed: true, motion: true, col: cell.0, row: cell.1 });
                        }
                    }
                } else if let Some((start, _)) = self.wins[w].selecting {
                    self.wins[w].selecting = Some((start, cell));
                    let right = self.right_half(w, x);
                    if let Some(t) = self.tabs.get_mut(&tab) {
                        t.tell(&ToTab::SelectTo { col: cell.0, row: cell.1, right });
                    }
                }
            }
        }
    }

    fn button(&mut self, w: usize, button: PointerButton, pressed: bool) {
        let (x, y) = self.wins[w].pointer;
        // What is under the pointer now, by the bar as last drawn: the bar can have changed
        // under a pointer that has not moved (a tab closed by its mark, the next one in its
        // place), and the hover of the last move would close a tab that is gone.
        let hover = hover_at(&self.wins[w], x, y);
        if let PointerButton::Other(_) = button {
            // A pointer's side buttons: no terminal has a report for them (they were sent as
            // the right button).
            return;
        }
        if button != PointerButton::Left {
            // The other buttons, to a program that asked for the mouse; the right opens the
            // terminal's menu over one that did not (it no longer pastes: Control-V does).
            let Some(tab) = self.active_tab(w) else { return };
            let mut cell = self.cell_at(w, x, y);
            if !pressed {
                cell = cell.or(self.wins[w].mouse_cell);
            }
            let mouse = self.tabs.get(&tab).is_some_and(|t| t.screen.mouse);
            if let (true, Some(cell)) = (mouse, cell) {
                let b = if button == PointerButton::Middle { 1 } else { 2 };
                self.wins[w].mouse_cell = Some(cell);
                if let Some(t) = self.tabs.get_mut(&tab) {
                    t.tell(&ToTab::Mouse { button: b, pressed, motion: false, col: cell.0, row: cell.1 });
                }
            } else if pressed && button == PointerButton::Right && cell.is_some() {
                self.open_menu(w, (x, y));
            }
            return;
        }
        if pressed {
            match hover {
                Hover::Tab(tab) => {
                    if let Some(at) = self.wins[w].tabs.iter().position(|&t| t == tab) {
                        self.wins[w].active = at;
                    }
                    self.wins[w].bar.hold(tab, (x, y));
                }
                Hover::Close(tab) => {
                    let id = self.wins[w].id;
                    self.ask_close(id, Closing::Tab(tab));
                }
                Hover::Plus => {
                    if let Some(tab) = self.new_tab() {
                        let win = &mut self.wins[w];
                        win.tabs.push(tab);
                        win.active = win.tabs.len() - 1;
                        self.size_tabs();
                    }
                }
                Hover::Text => {
                    let Some(tab) = self.active_tab(w) else { return };
                    if let Some(TabState::Crashed(_)) = self.tabs.get(&tab).map(|t| &t.state) {
                        return;
                    }
                    let Some(cell) = self.cell_at(w, x, y) else { return };
                    self.wins[w].pressed_in_text = true;
                    let mouse = self.tabs.get(&tab).is_some_and(|t| t.screen.mouse);
                    // Not where the program has the mouse: the press is its own there.
                    self.wins[w].held = (!mouse).then(|| (Instant::now(), (x, y)));
                    let right = self.right_half(w, x);
                    let Some(t) = self.tabs.get_mut(&tab) else { return };
                    if mouse {
                        t.tell(&ToTab::Mouse { button: 0, pressed: true, motion: false, col: cell.0, row: cell.1 });
                        self.wins[w].mouse_cell = Some(cell);
                    } else {
                        // Begun in the tab, which holds where it began as a place in its text:
                        // output scrolling the screen meanwhile takes it along.
                        self.wins[w].selecting = Some((cell, cell));
                        t.tell(&ToTab::SelectFrom { col: cell.0, row: cell.1, right });
                    }
                }
                Hover::Nothing => {}
            }
            return;
        }
        // Let go.
        self.wins[w].held = None;
        if self.wins[w].bar.held().is_some() {
            if let Some(tab) = self.wins[w].bar.let_go() {
                let alone = self.wins[w].tabs.len() == 1;
                if alone && self.wins.len() == 1 {
                    // The only tab of the only window: there is nowhere for it to go.
                    return;
                }
                // Dropped on another window if the pointer arrives on one straight away;
                // its own window otherwise. See `in_flight`.
                self.in_flight = Some(TabFlight::new(tab, self.wins[w].id));
            }
            return;
        }
        if std::mem::take(&mut self.wins[w].pressed_in_text) {
            let Some(tab) = self.active_tab(w) else { return };
            // Let go of off the terminal: where the drag last was, not its top left corner.
            let cell = self.cell_at(w, x, y).or(self.wins[w].mouse_cell).unwrap_or((0, 0));
            let Some(t) = self.tabs.get_mut(&tab) else { return };
            let mouse = t.screen.mouse;
            if mouse {
                t.tell(&ToTab::Mouse { button: 0, pressed: false, motion: false, col: cell.0, row: cell.1 });
            } else if let Some((start, end)) = self.wins[w].selecting.take() {
                if start == end {
                    // A click, not a drag: twice on one place selects the line's word there.
                    let double = self.wins[w].last_click.is_some_and(|(at, c)| at.elapsed() < ui::DOUBLE_CLICK && c == start);
                    self.wins[w].last_click = Some((Instant::now(), start));
                    if double {
                        let (from, to) = word_at(&t.screen, start);
                        t.tell(&ToTab::Select(Some((from, to))));
                    } else {
                        t.tell(&ToTab::Select(None));
                    }
                }
                // What is selected stays selected, and is not copied until Control-C (the
                // owner, 2026-11-14: no copying on selecting).
            }
        }
    }

    /// What the window shows, for the room's dictation and assistant: the active tab's screen as
    /// text, the commands typed at its prompts, its folder and the names in it.
    fn description(&self, w: usize) -> spatiand_app::Description {
        let Some(tab) = self.active_tab(w).and_then(|t| self.tabs.get(&t)) else {
            return spatiand_app::Description { kind: "terminal".into(), app: "SpatiQuill".into(), ..Default::default() };
        };
        let lines = screen_lines(&tab.screen);
        let commands: Vec<String> = lines.iter().filter_map(|l| command_on(l)).collect();
        let directory = home_as_tilde(&tab.folder, std::env::var_os("HOME").as_deref().map(Path::new));
        // The names in the folder as the tab last read them (`proc::names_in`, at each look of
        // its own): read here, a folder on a mount that had stopped answering held every
        // window of SpatiQuill until it did.
        spatiand_app::Description {
            kind: "terminal".into(),
            app: "SpatiQuill".into(),
            title: tab.label(),
            text: lines.join("\n"),
            vocabulary: tab.names.clone(),
            directory,
            commands,
        }
    }

    fn scroll(&mut self, w: usize, dy: f32) {
        let Some(tab) = self.active_tab(w) else { return };
        let (x, y) = self.wins[w].pointer;
        let cell = self.cell_at(w, x, y).unwrap_or((0, 0));
        let ch = self.grid.as_ref().map_or(30.0, |g| g.cell.1);
        let Some(t) = self.tabs.get_mut(&tab) else { return };
        // **A line for each line's height scrolled**, what is short of one kept for the next.
        // Each event was a line at least: a slow swipe, in many small steps, went much further
        // than a quick one in a few big ones.
        let win = &mut self.wins[w];
        if win.wheel * dy < 0.0 {
            win.wheel = 0.0;
        }
        win.wheel += dy;
        let lines = (win.wheel / ch).trunc() as i32;
        if lines == 0 {
            return;
        }
        win.wheel -= lines as f32 * ch;
        if t.screen.mouse || t.screen.alternate {
            let button = if dy < 0.0 { 64 } else { 65 };
            for _ in 0..lines.unsigned_abs().min(10) {
                t.tell(&ToTab::Mouse { button, pressed: true, motion: false, col: cell.0, row: cell.1 });
            }
        } else {
            t.tell(&ToTab::Scroll(-lines));
        }
    }

    fn paste_clipboard(&mut self, w: usize) {
        if let Some(text) = self.app.clipboard_text() {
            self.paste(w, text.into_bytes());
        }
    }

    /// Paste into the tab on show in a window; asked about first where the program there takes a
    /// paste as typing and a line of it would run as it arrived (`keys::paste_question`). What is
    /// dropped on the window goes the same way: a file's name has no line end, and never asks.
    fn paste(&mut self, w: usize, text: Vec<u8>) {
        let Some(tab) = self.active_tab(w) else { return };
        let Some(t) = self.tabs.get_mut(&tab).filter(|t| matches!(t.state, TabState::Running) && !text.is_empty()) else { return };
        let Some(question) = Some(&text).filter(|_| !t.screen.bracketed).and_then(|text| keys::paste_question(text)) else {
            t.tell(&ToTab::Paste(text));
            return;
        };
        // (Dropped under a question: that one has the window until it is answered.)
        if self.wins[w].asking.is_some() {
            return;
        }
        log::info!("asking before a paste of {} bytes", text.len());
        self.wins[w].menu = None;
        // Cancel lit: a Return typed on from what came before would run it all.
        self.wins[w].asking = Some((Confirm::careful(question, "Paste", "Cancel"), Asked::Paste(tab, text)));
        // The key that pasted, still held, does not ask again once this is answered.
        self.typed_into = None;
    }

    /// A key pressed, or (`repeat`) still held and repeating.
    fn key(&mut self, w: usize, key: Key, code: u32, text: String, m: Modifiers, repeat: bool) {
        // On a layout that is not Latin, the Latin letter in the key's place: Control-C, -V,
        // Command-T and the rest work there too.
        let letter = match key {
            Key::Char(c) => Some(keys::chord_char(c, code)),
            _ => None,
        };
        let id = self.wins[w].id;
        // The tab on show can be another than the key was pressed in: Control-D held a moment
        // ended a shell, its tab went, and the repeats ended the next one, and so on to the last.
        let showing = self.active_tab(w);
        let goes_on = goes_on(repeat, &mut self.typed_into, showing);
        // Copy and paste: Control-C and -V, Control-Shift-C and -V, and Command-C and -V on a
        // Mac (its Command comes as the right Control). See `keys::clip` for which is which.
        let alternate = self.active_tab(w).and_then(|t| self.tabs.get(&t)).is_some_and(|t| t.screen.alternate);
        let mut copy_first = false;
        match keys::clip(letter, m, m.command, alternate) {
            keys::Clip::Copy => {
                if let Some(t) = self.active_tab(w).and_then(|t| self.tabs.get_mut(&t)) {
                    t.tell(&ToTab::Copy);
                }
                return;
            }
            keys::Clip::Paste if !goes_on => return,
            keys::Clip::Paste => {
                self.wins[w].selecting = None;
                self.paste_clipboard(w);
                return;
            }
            // The tab knows whether something is selected: it copies, or sends the key on.
            keys::Clip::CopyElseKey => copy_first = true,
            keys::Clip::Key => {}
        }
        // New tab and close tab: Command-T and -W, Control-Shift-T and -W, and the left
        // Control-T where no full-screen program has it. See `keys::tab_chord`.
        // Once for each press: a chord held down opened a tab, or closed one, for every repeat
        // of the key -- some twenty-five shells a second, or every idle tab and then SpatiQuill.
        match keys::tab_chord(letter, m, alternate) {
            Some(_) if repeat => return,
            Some(keys::TabChord::New) => {
                if let Some(tab) = self.new_tab() {
                    let win = &mut self.wins[w];
                    let at = (win.active + 1).min(win.tabs.len());
                    win.tabs.insert(at, tab);
                    win.active = at;
                    self.size_tabs();
                }
                return;
            }
            Some(keys::TabChord::Close) => {
                if let Some(tab) = self.active_tab(w) {
                    self.ask_close(id, Closing::Tab(tab));
                }
                return;
            }
            None => {}
        }
        // SpatiQuill's own chords, on a Mac's Command, Control and Shift together, or the logo
        // key. See `keys::own`.
        match keys::own(key, code, m) {
            // A window, and a tab's move to another, once for each press, as the tabs' chords.
            Some(keys::Own::Window | keys::Own::Away) if repeat => return,
            Some(keys::Own::Window) => {
                self.new_window();
                return;
            }
            Some(keys::Own::Bigger) => return self.zoom(1.1),
            Some(keys::Own::Smaller) => return self.zoom(1.0 / 1.1),
            Some(keys::Own::Size) => return self.zoom(0.0),
            Some(keys::Own::Show(at)) => {
                let win = &mut self.wins[w];
                win.active = at.min(win.tabs.len().saturating_sub(1));
                return;
            }
            // Moved along the bar.
            Some(along @ (keys::Own::Left | keys::Own::Right)) => {
                let win = &mut self.wins[w];
                let to = if along == keys::Own::Left { win.active.saturating_sub(1) } else { (win.active + 1).min(win.tabs.len().saturating_sub(1)) };
                if win.active < win.tabs.len() && to < win.tabs.len() {
                    win.tabs.swap(win.active, to);
                    win.active = to;
                }
                return;
            }
            // To the next SpatiQuill window, or a new one.
            Some(keys::Own::Away) => {
                let Some(tab) = self.active_tab(w) else { return };
                let next = self.wins.get((w + 1) % self.wins.len()).map(|w| w.id).filter(|&n| n != id);
                match next {
                    Some(next) => self.move_tab(tab, next, None),
                    None if self.wins[w].tabs.len() > 1 => {
                        let new = self.open_window(Vec::new());
                        self.move_tab(tab, new, None);
                    }
                    None => {}
                }
                return;
            }
            None => {}
        }
        if m.control && !m.shift && matches!(key, Key::PageUp | Key::PageDown) || m.control && key == Key::Tab {
            let win = &mut self.wins[w];
            let n = win.tabs.len().max(1);
            let back = key == Key::PageUp || (key == Key::Tab && m.shift);
            win.active = if back { (win.active + n - 1) % n } else { (win.active + 1) % n };
            return;
        }
        if !goes_on {
            return;
        }
        let Some(tab) = self.active_tab(w) else { return };
        let Some(t) = self.tabs.get_mut(&tab) else { return };
        if let TabState::Crashed(_) = t.state {
            if key == Key::Enter {
                self.restart(tab);
            }
            return;
        }
        if m.shift && matches!(key, Key::PageUp | Key::PageDown) && !t.screen.alternate {
            let page = t.screen.rows as i32 - 1;
            t.tell(&ToTab::Scroll(if key == Key::PageUp { page } else { -page }));
            return;
        }
        if m.shift && key == Key::Home && !t.screen.alternate {
            t.tell(&ToTab::Scroll(i32::MAX / 2));
            return;
        }
        if m.shift && key == Key::End && !t.screen.alternate {
            t.tell(&ToTab::Scroll(i32::MIN));
            return;
        }
        if m.logo {
            return;
        }
        self.wins[w].selecting = None;
        // With Control held the room says nothing was typed (Control-B types no letter), so
        // the letter is the key's own: tmux's Control-B, Control-C, every terminal chord.
        let text = match key {
            Key::Char(c) if text.is_empty() && (m.control || m.alt) => c.to_string(),
            _ => text,
        };
        t.tell(&ToTab::Key { key: keys::number(key), code, text, shift: m.shift, control: m.control, alt: m.alt, command: m.command, copy_first, repeat });
    }

    /// A press held still on the text opens the menu where it is; letting go then chooses
    /// nothing (the press is no longer a selection's start).
    fn open_held_menus(&mut self) {
        for w in 0..self.wins.len() {
            let Some((since, at)) = self.wins[w].held else { continue };
            if since.elapsed() < HOLD_FOR_MENU {
                continue;
            }
            self.wins[w].held = None;
            self.wins[w].pressed_in_text = false;
            self.open_menu(w, at);
            self.wins[w].dirty = true;
        }
    }

    fn open_menu(&mut self, w: usize, at: (f32, f32)) {
        let selected = self.active_tab(w).and_then(|t| self.tabs.get(&t)).is_some_and(|t| t.screen.cells.iter().any(|c| c.flags & wire::flags::SELECTED != 0));
        let mut items = Vec::new();
        if selected {
            items.push((Row::with("Copy", look::chord("C")), MenuItem::Copy));
        }
        items.push((Row::with("Paste", look::chord("V")), MenuItem::Paste));
        items.push((Row::new("Select all"), MenuItem::SelectAll));
        self.wins[w].selecting = None;
        self.wins[w].menu = Some(Menu { menu: ui::Menu::new(at), items });
    }

    /// The menu has the input first while it is open. Whether it took this event.
    fn menu_input(&mut self, w: usize, event: &Event) -> bool {
        let pointer = self.wins[w].pointer;
        let Some(menu) = self.wins[w].menu.as_mut() else { return false };
        match event {
            // Another right press: the menu opens again where it is now.
            Event::Button { button: PointerButton::Right, pressed: true, .. } => {
                self.wins[w].menu = None;
                return false;
            }
            Event::Button { button: PointerButton::Left, pressed: true, .. } if !menu.menu.contains(pointer.0, pointer.1) => {
                self.wins[w].menu = None;
                return true;
            }
            Event::Key { key: Key::Escape, pressed: true, .. } => {
                self.wins[w].menu = None;
                return true;
            }
            // Any other key: the menu goes, and the key is the terminal's.
            Event::Key { key, pressed: true, .. } if !matches!(key, Key::Up | Key::Down | Key::Enter | Key::Home | Key::End) => {
                self.wins[w].menu = None;
                return false;
            }
            Event::Key { pressed: false, .. } => return false,
            _ => {}
        }
        let said = Input::of(event, 1.0).and_then(|input| menu.menu.input(&input, pointer));
        if said == Some(MenuSaid::Closed) {
            self.wins[w].menu = None;
            return true;
        }
        if let Some(MenuSaid::Chose(row)) = said {
            let item = menu.items[row].1;
            self.wins[w].menu = None;
            let tab = self.active_tab(w);
            match item {
                MenuItem::Copy => {
                    if let Some(t) = tab.and_then(|t| self.tabs.get_mut(&t)) {
                        t.tell(&ToTab::Copy);
                    }
                }
                MenuItem::Paste => self.paste_clipboard(w),
                MenuItem::SelectAll => {
                    if let Some(t) = tab.and_then(|t| self.tabs.get_mut(&t)) {
                        t.tell(&ToTab::SelectAll);
                    }
                }
            }
            return true;
        }
        // The buttons, the wheel and the keys are the menu's while it is open; the pointer
        // still moves, and the window still changes, under it.
        matches!(event, Event::Button { .. } | Event::Scroll { .. } | Event::Key { .. })
    }

    fn zoom(&mut self, by: f32) {
        self.text_px = if by == 0.0 { TEXT_PX } else { (self.text_px * by).clamp(12.0, 64.0) };
        self.resize_text = true;
    }

    fn draw(&mut self) -> Result<(), String> {
        let blink_on = blink_lit(self.typed_at.elapsed());
        let failed = self.failed.clone();
        for w in 0..self.wins.len() {
            if !self.wins[w].ready {
                continue;
            }
            // Nothing new in it, and its cursor where its blink had it: drawn as it was. Every
            // window was drawn whenever any tab of any window showed something.
            let blinks = self.cursor_blinks(w) && blink_on != self.wins[w].blink_drawn;
            if !self.wins[w].dirty && !blinks && self.grid.is_some() && !self.resize_text {
                continue;
            }
            self.wins[w].blink_drawn = blink_on;
            let id = self.wins[w].id;
            // Text first: the cells it makes decide how many fit.
            if self.grid.is_none() || self.resize_text {
                let px = self.text_px;
                let gl = self.app.gl()?;
                match self.grid.as_mut() {
                    Some(grid) => grid.set_size(gl, px),
                    None => self.grid = Some(Grid::new(gl, px)?),
                }
                self.resize_text = false;
                for win in &mut self.wins {
                    win.dirty = true;
                }
                self.size_tabs();
            }
            let size = self.wins[w].size;
            let (area, _, _) = self.text_area(size);
            let title = self.active_tab(w).and_then(|t| self.tabs.get(&t)).map(|t| t.label()).unwrap_or_default();
            self.app.set_title(id, &format!("{title} \u{2014} SpatiQuill"));
            let (painter, grid, wins, tabs) = (&mut self.painter, &mut self.grid, &mut self.wins, &self.tabs);
            let win = &mut wins[w];
            win.dirty = false;
            // The terminal's colours are made for a dark ground, so the whole window stays in the
            // dark look, bar and margins too, in the light look as well.
            self.app.draw(id, |gl, picture| theme::always_dark(|| {
                let p = painter.get_or_insert_with(|| Painter::new(gl).expect("the painter"));
                p.begin(gl, picture, picture.1 as f32 / size.1 as f32, theme::ground());
                look::backdrop(p, gl);
                let all = p.bounds();
                // The terminal's own ground, exactly the colour a cell with no colour of its
                // own is, so that what is printed and what is not cannot be told apart by it.
                let bg = tab::BACKGROUND;
                let ground = Rect::new(area.x - 10.0, area.y - 6.0, all.w - (area.x - 10.0) * 2.0, all.h - area.y + 6.0 - 8.0);
                p.fill(gl, ground, 16.0, [bg[0] as f32 / 255.0, bg[1] as f32 / 255.0, bg[2] as f32 / 255.0, 1.0]);
                draw_tabs(p, gl, win, tabs, all);
                p.end(gl);
                let active = win.tabs.get(win.active).and_then(|t| tabs.get(t));
                if let (Some(grid), Some(tab)) = (grid.as_mut(), active) {
                    if !tab.screen.cells.is_empty() {
                        let scale = picture.1 as f32 / size.1 as f32;
                        let _ = scale;
                        grid.draw(gl, picture, area.x.round(), area.y.round(), &tab.screen, win.focused, blink_on, theme::always_dark(theme::mark), [look::BLUE[0], look::BLUE[1], look::BLUE[2], 0.40]);
                    }
                }
                // Over the text: a tab that stopped, how far up the history the view is, and
                // a tab on its way somewhere.
                p.begin_over(gl, picture, Rect::new(0.0, 0.0, picture.0 as f32, picture.1 as f32), (size.0 as f32, size.1 as f32));
                if let Some(tab) = active {
                    if let TabState::Crashed(why) = &tab.state {
                        look::stopped(p, gl, all, why, "Enter starts a new shell here.    The other tabs are as they were.");
                    }
                    if tab.screen.scrolled > 0 && tab.screen.history > 0 {
                        let track = Rect::new(all.w - 12.0, area.y, theme::SCROLL_WIDTH, area.h);
                        let (rows, history) = (tab.screen.rows as f32, tab.screen.history as f32);
                        // Scrolled back is from the foot: the offset from the top is what is not.
                        look::scrollbar(p, gl, track, rows, history + rows, history - tab.screen.scrolled as f32);
                        let note = format!("{} lines up", tab.screen.scrolled);
                        let foot = "[Shift+End] Foot";
                        // The keycap and its word, measured as `look::keys` sets them.
                        let (em, gap) = (theme::FOOTER_EM * 0.92, 24.0);
                        let keys_w = p.measure(gl, "Shift+End", em * 0.86, 8192.0).0 + 16.0 + 9.0 + p.measure(gl, "Foot", em, 8192.0).0;
                        let said_w = p.measure(gl, &note, theme::FOOTER_EM * 0.85, 8192.0).0;
                        let width = said_w + gap + keys_w + 36.0;
                        let pill = Rect::new(all.w - width - 30.0, all.h - 64.0, width, 40.0);
                        look::glass(p, gl, pill, 20.0, 1.0);
                        p.label(gl, &note, Rect { x: pill.x + 18.0, w: said_w, ..pill }, theme::FOOTER_EM * 0.85, theme::ink_detail(), 0.0);
                        look::keys(p, gl, Rect { x: pill.x + 18.0 + said_w + gap, w: keys_w, ..pill }, foot, 0.0, 1.0);
                    }
                }
                if let Some(torn) = win.bar.torn() {
                    let label = tabs.get(&torn).map(|t| t.label()).unwrap_or_default();
                    win.bar.draw_torn(p, gl, all, &label, "SpatiQuill");
                }
                if let Some(menu) = win.menu.as_mut() {
                    let rows: Vec<Row> = menu.items.iter().map(|(r, _)| r.clone()).collect();
                    menu.menu.draw(p, gl, &rows, Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32));
                }
                if let Some((why, _)) = failed.as_ref() {
                    let note: &str = why;
                    let width = (p.measure(gl, note, theme::FOOTER_EM * 0.85, 8192.0).0 + 36.0).min(all.w - 24.0);
                    let pill = Rect::new((all.w - width) * 0.5, all.h - 120.0, width, 40.0);
                    look::glass(p, gl, pill, 20.0, 1.0);
                    p.label(gl, note, pill.inset(12.0), theme::FOOTER_EM * 0.85, look::trouble(), 0.5);
                }
                if let Some((confirm, _)) = win.asking.as_mut() {
                    confirm.draw(p, gl, all);
                }
                p.end(gl);
            }))?;
        }
        Ok(())
    }

    /// Whether a window's cursor is blinking: it has the keys, and its tab runs and shows a
    /// cursor (not one a program has hidden, nor one scrolled out of view).
    fn cursor_blinks(&self, w: usize) -> bool {
        let win = &self.wins[w];
        win.ready && win.focused && self.active_tab(w).and_then(|t| self.tabs.get(&t)).is_some_and(|t| matches!(t.state, TabState::Running) && t.screen.cursor_shape != wire::Cursor::Hidden)
    }

    /// When something is next due with nothing having happened: a blink of a cursor on show, a
    /// press held long enough for the menu, a bell's mark or a note going out, a tab let go of
    /// waiting to land. None of them, and the loop waits for as long as nothing happens --
    /// where it woke four times a second with a window focused and every second without.
    fn next_due(&self) -> Option<Instant> {
        let mut due: Option<Instant> = None;
        let mut at = |when: Instant| due = Some(due.map_or(when, |d| d.min(when)));
        if (0..self.wins.len()).any(|w| self.cursor_blinks(w)) {
            at(self.typed_at + blink_turns(self.typed_at.elapsed()));
        }
        for win in &self.wins {
            if let Some((since, _)) = win.held {
                at(since + HOLD_FOR_MENU);
            }
        }
        for tab in self.tabs.values() {
            if let Some(rang) = tab.rang {
                at(rang + BELL_SHOWN);
            }
        }
        if let Some((_, since)) = &self.failed {
            at(*since + FAILED_SHOWN);
        }
        if self.in_flight.is_some() {
            at(Instant::now() + TabFlight::WAKE);
        }
        due
    }

    /// What has run its time: a bell's mark and the note of something that would not start go
    /// out, and their windows are drawn again without them.
    fn run_out(&mut self) {
        for (id, tab) in self.tabs.iter_mut() {
            if tab.rang.is_some_and(|at| at.elapsed() >= BELL_SHOWN) {
                tab.rang = None;
                self.wins.iter_mut().filter(|w| w.tabs.contains(id)).for_each(|w| w.dirty = true);
            }
        }
        if self.failed.as_ref().is_some_and(|(_, at)| at.elapsed() >= FAILED_SHOWN) {
            self.failed = None;
            self.wins.iter_mut().for_each(|w| w.dirty = true);
        }
    }

    fn run(&mut self) -> Result<(), String> {
        loop {
            // A millisecond over, so that what is due is due when the wait ends.
            let wait = self.next_due().map(|at| at.saturating_duration_since(Instant::now()) + Duration::from_millis(1));
            for event in self.app.wait(wait)? {
                if !self.handle(event) {
                    return Ok(());
                }
            }
            self.hear();
            self.run_out();
            self.open_held_menus();
            self.tell_focus();
            // A tab let go of that no window claimed becomes a window of its own.
            if let Some(flight) = self.in_flight.filter(TabFlight::unclaimed) {
                self.in_flight = None;
                let alone = self.win(flight.from).is_some_and(|w| w.tabs.len() <= 1);
                if !alone && self.tabs.contains_key(&flight.tab) {
                    let new = self.open_window(Vec::new());
                    self.move_tab(flight.tab, new, None);
                }
            }
            // Another start of SpatiQuill, asking for a window.
            let asked_windows = self.listener.as_ref().map(instance::Listener::asked).unwrap_or_default();
            for folder in asked_windows {
                self.new_window_in(folder.map(PathBuf::from).as_deref());
            }
            if self.wins.is_empty() {
                return Ok(());
            }
            self.draw()?;
        }
    }
}

/// The word around a cell: the run of characters that are not spaces or brackets. The second
/// cell of a character two cells wide (CJK, an emoji) holds a space of its own: it goes with
/// the character before it, and does not end the word.
fn word_at(screen: &Screen, at: (u16, u16)) -> ((u16, u16), (u16, u16)) {
    let cols = screen.cols as usize;
    let row = at.1 as usize;
    // A cell the screen does not have (none come yet, or a screen smaller than the window's
    // cells, not yet resized): no word.
    let Some(line) = screen.cells.get(row * cols..(row + 1) * cols).filter(|_| (at.0 as usize) < cols) else { return (at, at) };
    let is_word = |i: usize| {
        let spacer = line[i].flags & wire::flags::SPACER != 0 && i > 0;
        let c = line[if spacer { i - 1 } else { i }].c;
        !c.is_whitespace() && !"()[]{}<>'\"`|;,".contains(c)
    };
    let (mut a, mut b) = (at.0 as usize, at.0 as usize);
    if !is_word(a) {
        return (at, at);
    }
    while a > 0 && is_word(a - 1) {
        a -= 1;
    }
    while b + 1 < cols && is_word(b + 1) {
        b += 1;
    }
    ((a as u16, at.1), (b as u16, at.1))
}

/// What is at a point of a window: a tab, its close mark, the "+", the terminal.
fn hover_at(win: &Win, x: f32, y: f32) -> Hover {
    // The bar says which tab by its place as drawn, and knows their numbers as drawn.
    let id = |index: usize| win.bar.tab_id(index);
    match win.bar.hit(x, y) {
        Some(TabHit::Tab(index)) => id(index).map_or(Hover::Nothing, Hover::Tab),
        Some(TabHit::Close(index)) => id(index).map_or(Hover::Nothing, Hover::Close),
        Some(TabHit::New) => Hover::Plus,
        None if y > BAR => Hover::Text,
        None => Hover::Nothing,
    }
}

fn draw_tabs(p: &mut Painter, gl: &spatiand_app::Gl, win: &mut Win, tabs: &HashMap<u64, Tab>, all: Rect) {
    // A mark for how each tab is: running, rung, stopped.
    let looks: Vec<TabLook> = win
        .tabs
        .iter()
        .enumerate()
        .map(|(index, id)| {
            let Some(tab) = tabs.get(id) else { return TabLook { id: *id, label: String::new(), dot: theme::ink_hint() } };
            let dot = match tab.state {
                TabState::Crashed(_) => look::trouble(),
                TabState::Running if tab.rang.is_some_and(|t| t.elapsed() < BELL_SHOWN) => look::AMBER,
                TabState::Running => if index == win.active { look::TEAL } else { theme::ink_hint() },
            };
            TabLook { id: *id, label: tab.label(), dot }
        })
        .collect();
    // A tab held and dragged along the bar is drawn where the pointer is (the bar's own).
    win.bar.draw(p, gl, Rect { h: TabBar::HEIGHT, ..all }, &looks, win.active, win.focused);
    // The bar as now placed decides what the pointer is over, until it moves.
    if win.hover != Hover::Nothing && win.bar.held().is_none() {
        let now = hover_at(win, win.pointer.0, win.pointer.1);
        if now != win.hover {
            // Drawn again with it.
            win.hover = now;
            win.dirty = true;
        }
    }
}

fn main() {
    // In OS strings: a folder's name need not be UTF-8, and `args` panics on one that is not.
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--tab")) {
        // A tab's log is its window's, which is the program that started it.
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
        if let Err(e) = tab::run() {
            eprintln!("spatiquill tab: {e}");
            std::process::exit(1);
        }
        return;
    }
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let folder = std::env::args_os().nth(1).or_else(|| std::env::var_os("SPATIQUILL_FOLDER")).filter(|f| !f.is_empty()).map(PathBuf::from);
    // `spatiquill .`: here, not wherever the SpatiQuill already running was started.
    let folder = folder.map(|f| std::path::absolute(&f).unwrap_or(f));
    // Already running in this room: that SpatiQuill opens the window (the SDK's `instance`).
    let listener = match instance::start("spatiquill", folder.as_deref().map(Path::as_os_str)) {
        instance::Start::HandedOver => {
            log::info!("SpatiQuill is already running; it opens the window");
            return;
        }
        instance::Start::Runs(listener) => listener,
    };
    let run = || -> Result<(), String> {
        let mut app = App::connect("id.prasetya.spatiand.spatiquill")?;
        // The left Control-Q is the program's (XON, readline's quoted-insert): SpatiQuill
        // quits on Command-Q and Control-Shift-Q.
        app.keep_control_q(true);
        let mut quill = Quill {
            app,
            painter: None,
            grid: None,
            text_px: TEXT_PX,
            tabs: HashMap::new(),
            wins: Vec::new(),
            next_tab: 1,
            listener,
            in_flight: None,
            typed_at: Instant::now(),
            typed_into: None,
            failed: None,
            resize_text: false,
        };
        if let Some(fd) = quill.listener.as_ref().map(instance::Listener::fd) {
            quill.app.watch(fd);
        }
        quill.new_window_in(folder.as_deref());
        if quill.wins.is_empty() {
            return Err("no tab would start".into());
        }
        let ended = quill.run();
        // Its socket goes first: a start from now on runs itself, rather than hand its window to
        // this one, which is going and would never open it, while the tabs are closed.
        quill.listener = None;
        let all: Vec<u64> = quill.tabs.keys().copied().collect();
        for tab in all {
            quill.close_tab(tab);
        }
        ended
    };
    let ended = run();
    if let Err(e) = ended {
        log::error!("{e}");
        std::process::exit(1);
    }
}

/// Whether a key is typed into the tab `showing`: pressed there, or held since it was. `into` is
/// the tab the key held was pressed in.
fn goes_on(repeat: bool, into: &mut Option<u64>, showing: Option<u64>) -> bool {
    if !repeat {
        *into = showing;
    }
    *into == showing
}

#[cfg(test)]
mod held_tests {
    use super::goes_on;

    #[test]
    fn a_key_held_goes_on_in_its_own_tab_and_in_no_other() {
        let mut into = None;
        assert!(goes_on(false, &mut into, Some(3)));
        assert!(goes_on(true, &mut into, Some(3)));
        // That tab's shell has ended, and the next tab is on show.
        assert!(!goes_on(true, &mut into, Some(2)));
        assert!(!goes_on(true, &mut into, Some(2)));
        // Pressed anew it is typed there.
        assert!(goes_on(false, &mut into, Some(2)));
        assert!(goes_on(true, &mut into, Some(2)));
        // Pressed for a question over the window, and held as the tab under it closed.
        into = None;
        assert!(!goes_on(true, &mut into, Some(1)));
    }
}

/// What the tabs are to be told of having the keys: of `tabs`, each with what it was last told,
/// those that have lost them and then those that have them now (`in_use`). By the tab and not by
/// its window: a window's last tab moved to another took the window with it, and was never told
/// that it had not the keys any more.
fn focus_news(tabs: impl Iterator<Item = (u64, bool)>, in_use: &[u64]) -> Vec<(u64, bool)> {
    let mut news: Vec<(u64, bool)> = tabs.map(|(id, told)| (id, told, in_use.contains(&id))).filter(|(_, told, now)| told != now).map(|(id, _, now)| (id, now)).collect();
    news.sort_by_key(|(_, now)| *now);
    news
}

#[cfg(test)]
mod in_use_tests {
    use super::{focus_news, Asked, Closing};

    #[test]
    fn the_tab_in_use_is_told_and_the_one_that_was_first() {
        let news = |told: &[(u64, bool)], in_use: &[u64]| focus_news(told.iter().copied(), in_use);
        assert_eq!(news(&[(1, false), (2, false)], &[2]), [(2, true)]);
        assert_eq!(news(&[(1, false), (2, true)], &[2]), []);
        // Another tab of the window, or of another window: the loss first.
        assert_eq!(news(&[(1, false), (2, true)], &[1]), [(2, false), (1, true)]);
        // The keys gone elsewhere -- and the tab moved into a window that has them not, its own
        // window gone with it.
        assert_eq!(news(&[(1, false), (2, true)], &[]), [(2, false)]);
        // Moved into one that has them it is still the one in use.
        assert_eq!(news(&[(2, true)], &[2]), []);
    }

    #[test]
    fn a_question_about_a_tab_goes_with_it_and_no_other_does() {
        assert!(Asked::Paste(3, b"ls\n".to_vec()).of_tab(3));
        assert!(!Asked::Paste(3, b"ls\n".to_vec()).of_tab(4));
        assert!(Asked::Close(Closing::Tab(3), Vec::new()).of_tab(3));
        assert!(!Asked::Close(Closing::Window, Vec::new()).of_tab(3));
    }
}

/// Whether `running` has a program that `asked` (what a question named) did not: one by
/// another name, or more of one than it named.
fn more_than_asked(running: &[String], asked: &[String]) -> bool {
    running.iter().any(|n| running.iter().filter(|r| *r == n).count() > asked.iter().filter(|a| *a == n).count())
}

#[cfg(test)]
mod closing_tests {
    use super::more_than_asked;

    #[test]
    fn a_yes_closes_only_what_it_named() {
        let v = |names: &[&str]| names.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(!more_than_asked(&v(&[]), &v(&[])));
        assert!(more_than_asked(&v(&["sleep"]), &v(&[])));
        assert!(!more_than_asked(&v(&["vim", "sleep"]), &v(&["sleep", "vim"])));
        // Something ended meanwhile: still nothing new.
        assert!(!more_than_asked(&v(&["vim"]), &v(&["sleep", "vim"])));
        // Another program, or another of the same, started meanwhile.
        assert!(more_than_asked(&v(&["vim", "top"]), &v(&["vim"])));
        assert!(more_than_asked(&v(&["vim", "vim"]), &v(&["vim"])));
    }
}

/// What SpatiQuill takes when something is dropped on it, the best first.
const DROP_FORMS: &[&str] = &["text/uri-list", "text/plain;charset=utf-8", "text/plain"];

/// A `text/uri-list` as a shell is to be given it: each `file:` address's path, quoted where it
/// needs to be, a space between and after. In bytes: a path is its bytes, UTF-8 or not.
fn paths_typed(list: &[u8]) -> Vec<u8> {
    let paths: Vec<Vec<u8>> = list
        .split(|&b| b == b'\n')
        .map(|l| l.trim_ascii())
        .filter(|l| !l.is_empty() && !l.starts_with(b"#"))
        .map(|l| match l.strip_prefix(b"file://") {
            Some(rest) => {
                let path = if rest.starts_with(b"/") { rest } else { rest.iter().position(|&b| b == b'/').map_or(&[][..], |i| &rest[i..]) };
                decode(path)
            }
            None => l.to_vec(),
        })
        .filter(|p| !p.is_empty())
        .map(|p| quoted(&p))
        .collect();
    if paths.is_empty() { Vec::new() } else { [paths.join(&b' '), vec![b' ']].concat() }
}

/// `%XX` back to its byte.
fn decode(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        // Two hex digits, read as bytes: slicing the text there could cut a character in two,
        // and from_str_radix would take a sign ("%+5").
        let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push(hi << 4 | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

/// A path as a shell reads it back as the same path: in single quotes unless it has nothing a
/// shell would take for something else.
///
/// A control character in a name (any byte but `/` and none can be in one) is written out, in the
/// form bash, zsh and Android's sh read back (`$'\003'`), and never typed: a shell that brackets
/// no paste -- sh, Android's -- took the Control-C in a name for the interrupt, quotes and all,
/// and what the name had after its next line's end was then a command, and ran. (A shell that
/// does not know the form finds no such file.)
fn quoted(path: &[u8]) -> Vec<u8> {
    if !path.is_empty() && path.iter().all(|&b| b.is_ascii_alphanumeric() || b"/._-+,:@%".contains(&b)) {
        return path.to_vec();
    }
    if path.iter().any(u8::is_ascii_control) {
        let mut out = b"$'".to_vec();
        for &b in path {
            match b {
                b'\'' | b'\\' => out.extend([b'\\', b]),
                b if b.is_ascii_control() => out.extend(format!("\\{b:03o}").bytes()),
                b => out.push(b),
            }
        }
        out.push(b'\'');
        return out;
    }
    let mut out = vec![b'\''];
    for &b in path {
        if b == b'\'' {
            out.extend_from_slice(b"'\\''");
        } else {
            out.push(b);
        }
    }
    out.push(b'\'');
    out
}

#[cfg(test)]
mod word_tests {
    use super::*;

    fn screen(text: &str, cols: u16) -> Screen {
        let cells = text.chars().map(|c| wire::Cell { c, fg: [0; 3], bg: [0; 3], flags: 0 }).collect();
        Screen { cols, rows: (text.chars().count() / cols as usize) as u16, cells, ..Screen::default() }
    }

    /// One row as a terminal holds it: a character two cells wide has a second cell after it,
    /// a space marked as that character's.
    fn wide_row(text: &str) -> Screen {
        let mut cells = Vec::new();
        for c in text.chars() {
            let wide = matches!(c as u32, 0x1100..=0x115f | 0x2e80..=0xa4cf | 0xac00..=0xd7a3 | 0xf900..=0xfaff | 0xff00..=0xff60 | 0x1f300..=0x1faff);
            cells.push(wire::Cell { c, fg: [0; 3], bg: [0; 3], flags: if wide { wire::flags::WIDE } else { 0 } });
            if wide {
                cells.push(wire::Cell { c: ' ', fg: [0; 3], bg: [0; 3], flags: wire::flags::SPACER });
            }
        }
        Screen { cols: cells.len() as u16, rows: 1, cells, ..Screen::default() }
    }

    #[test]
    fn a_word_of_wide_characters_is_one_word() {
        // Cells: 0-1 the first character, 2-3 the second, 4-5 the third, 6 a space, 7.. "ok".
        let s = wide_row("\u{65e5}\u{672c}\u{8a9e} ok");
        for col in 0..6 {
            assert_eq!(word_at(&s, (col, 0)), ((0, 0), (5, 0)), "at column {col}");
        }
        assert_eq!(word_at(&s, (6, 0)), ((6, 0), (6, 0)));
        assert_eq!(word_at(&s, (7, 0)), ((7, 0), (8, 0)));
        // An emoji in a name: the name whole, from either of its cells and from the letters.
        let s = wide_row("ls \u{1f600}x.txt a");
        for col in 3..10 {
            assert_eq!(word_at(&s, (col, 0)), ((3, 0), (9, 0)), "at column {col}");
        }
        // A word that ends in a wide character ends on its second cell.
        let s = wide_row("a\u{65e5} b");
        assert_eq!(word_at(&s, (0, 0)), ((0, 0), (2, 0)));
        // A spacer after a wide space is no word, and the wide space still parts words.
        let s = wide_row("a\u{3000}b");
        assert_eq!(word_at(&s, (2, 0)), ((2, 0), (2, 0)));
        assert_eq!(word_at(&s, (0, 0)), ((0, 0), (0, 0)));
    }

    #[test]
    fn a_double_click_selects_the_word_there() {
        let s = screen("ls  foo.txt ", 12);
        assert_eq!(word_at(&s, (5, 0)), ((4, 0), (10, 0)));
        assert_eq!(word_at(&s, (2, 0)), ((2, 0), (2, 0)));
    }

    #[test]
    fn a_cell_off_the_screen_is_no_word() {
        assert_eq!(word_at(&Screen::default(), (3, 2)), ((3, 2), (3, 2)));
        let s = screen("abcd", 4);
        assert_eq!(word_at(&s, (6, 0)), ((6, 0), (6, 0)));
        assert_eq!(word_at(&s, (1, 3)), ((1, 3), (1, 3)));
    }
}

#[cfg(test)]
mod drop_tests {
    use super::*;

    #[test]
    fn dropped_files_are_typed_as_paths() {
        let list = b"file:///home/me/notes.txt\r\nfile:///home/me/My%20Files/it's.png\r\n";
        assert_eq!(paths_typed(list), b"/home/me/notes.txt '/home/me/My Files/it'\\''s.png' ");
        assert_eq!(paths_typed(b"# nothing\r\n"), b"");
        // Typed and never asked about: no name has a line end in it as it is typed.
        for list in [&list[..], b"file:///tmp/a%0Ab%0D\r\n", b"/tmp/a\rb\n"] {
            assert_eq!(keys::paste_question(&paths_typed(list)), None);
        }
    }

    #[test]
    fn a_name_that_is_not_utf8_is_typed_as_its_bytes() {
        assert_eq!(paths_typed(b"file:///tmp/caf%E9.txt\r\n"), b"'/tmp/caf\xe9.txt' ");
        assert_eq!(paths_typed(b"file:///tmp/caf\xe9.txt\r\n"), b"'/tmp/caf\xe9.txt' ");
    }

    #[test]
    fn a_names_control_characters_are_written_out_and_never_typed() {
        let typed = paths_typed(b"file:///tmp/it's%03%0Atouch%20pwned%0A%5C%7F.txt\r\nfile:///tmp/b\r\n");
        assert_eq!(typed, b"$'/tmp/it\\'s\\003\\012touch pwned\\012\\\\\\177.txt' /tmp/b ");
        // Read back by a shell that knows the form it is the name again.
        if Path::new("/bin/bash").exists() {
            let said = Command::new("/bin/bash").arg("-c").arg(String::from_utf8([&b"printf %s "[..], &typed[..typed.len() - 8]].concat()).unwrap()).output().unwrap();
            assert_eq!(said.stdout, b"/tmp/it's\x03\ntouch pwned\n\\\x7f.txt");
        }
    }

    #[test]
    fn an_escape_is_two_hex_digits_and_nothing_else() {
        let d = |s: &str| String::from_utf8(decode(s.as_bytes())).unwrap();
        assert_eq!(d("/a%20b"), "/a b");
        // A character of two bytes straight after the %: not cut in two.
        assert_eq!(d("/%a\u{e9}"), "/%a\u{e9}");
        assert_eq!(d("/%\u{e9}9"), "/%\u{e9}9");
        // A sign is not a digit.
        assert_eq!(d("/%+5"), "/%+5");
        assert_eq!(d("/%4"), "/%4");
    }
}

/// A folder as it is said: the home folder as `~`, and what is in it from there. By whole
/// names: `/home/deck2/x` is not in `/home/deck` (it was said as `~2/x`).
fn home_as_tilde(folder: &str, home: Option<&Path>) -> String {
    match home.filter(|h| !h.as_os_str().is_empty()).and_then(|h| Path::new(folder).strip_prefix(h).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Some(rest) => format!("~/{}", rest.display()),
        None => folder.to_string(),
    }
}

/// A screen's rows as text, the empty ones at the end left off.
fn screen_lines(screen: &Screen) -> Vec<String> {
    let cols = screen.cols.max(1) as usize;
    let mut lines: Vec<String> = screen
        .cells
        .chunks(cols)
        .enumerate()
        .map(|(row, cells)| {
            let mut line = String::new();
            for (col, c) in cells.iter().enumerate() {
                if c.flags & wire::flags::SPACER != 0 {
                    continue;
                }
                line.push(if c.c == '\0' { ' ' } else { c.c });
                // Its accents and selectors with it: "é" as written, not "e".
                line.extend(screen.marks_at(row * cols + col).into_iter().flat_map(str::chars));
            }
            line.trim_end().to_string()
        })
        .collect();
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines
}

/// The command typed at a prompt on this line, if the line is one: what follows the prompt's
/// mark (`%` for zsh, `$` for bash, `#` for root, `❯` and `>` for the fancier ones) when what
/// comes before it is short enough to be a prompt.
fn command_on(line: &str) -> Option<String> {
    for mark in [" % ", "$ ", "# ", "\u{276F} ", "> "] {
        if let Some(at) = line.find(mark) {
            let before = &line[..at];
            // A prompt says something before its mark: a line that starts with `> ` is a quote
            // or a diff, not a prompt.
            if before.trim().is_empty() || before.chars().count() > 80 || before.split_whitespace().count() > 6 {
                continue;
            }
            let command = line[at + mark.len()..].trim();
            return (!command.is_empty()).then(|| command.to_string());
        }
    }
    None
}

#[cfg(test)]
mod describe_tests {
    use super::*;

    #[test]
    fn a_screens_text_keeps_its_accents() {
        let cell = |c: char| wire::Cell { c, fg: [0; 3], bg: [0; 3], flags: 0 };
        let screen = Screen { cols: 4, rows: 1, cells: "cafe".chars().map(cell).collect(), marks: vec![(3, "\u{301}".into())], ..Screen::default() };
        assert_eq!(screen_lines(&screen), vec!["cafe\u{301}".to_string()]);
    }

    #[test]
    fn the_home_folder_is_a_tilde_by_whole_names() {
        let home = Some(Path::new("/home/deck"));
        assert_eq!(home_as_tilde("/home/deck", home), "~");
        assert_eq!(home_as_tilde("/home/deck/", home), "~");
        assert_eq!(home_as_tilde("/home/deck/spatiand/crates", home), "~/spatiand/crates");
        // Another home that begins the same is not in this one.
        assert_eq!(home_as_tilde("/home/deck2/x", home), "/home/deck2/x");
        assert_eq!(home_as_tilde("/tmp", home), "/tmp");
        assert_eq!(home_as_tilde("/tmp", None), "/tmp");
        assert_eq!(home_as_tilde("/tmp", Some(Path::new(""))), "/tmp");
        assert_eq!(home_as_tilde("", home), "");
    }

    #[test]
    fn commands_are_read_off_prompts() {
        assert_eq!(command_on("paulus@darkPhoenix ~ % ls /etc/httpd").as_deref(), Some("ls /etc/httpd"));
        assert_eq!(command_on("deck@steamdeck:~/spatiand$ cargo build --release").as_deref(), Some("cargo build --release"));
        assert_eq!(command_on("root@gaharu:/var/www# systemctl status httpd").as_deref(), Some("systemctl status httpd"));
        assert_eq!(command_on("paulus@darkPhoenix ~ % ").as_deref(), None);
        assert_eq!(command_on("drwxr-xr-x  5 paulus staff 160 Oct 28 docs"), None);
        assert_eq!(command_on("> a quoted line"), None);
    }
}
