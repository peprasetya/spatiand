//! A window's own menu: what is done to one window, opened from the `⋯` on its bar.
//!
//! The owner, 2026-12-11: a window's bar has its sound, one menu button and close, and no more.
//! What used to be buttons there -- pin, hide -- and what is new -- a picture of the window, a
//! recording of it, the window shown on the device's own screen -- are rows of this menu, each
//! an icon and a word. "New window actions get a menu row, never a header button."
//!
//! The shell keeps which window, the rows and the cursor, as it does for every menu, so that the
//! D-pad, A and B, the pointer and the wheel work on it as on the others; the compositor draws
//! it under the button it came from and does what a row says.

use crate::grid::Direction;

/// What a row does, to the window the menu was opened for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WindowAction {
    /// Pin it to the glass, or let a pinned one go back to its place in the room.
    Pin,
    /// Put it away. The window list brings it back.
    Hide,
    /// A picture of this window alone.
    Screenshot,
    /// Record this window alone, or stop recording it.
    Record,
    /// Show it on the device's own screen, or take it off.
    OnScreen,
    /// **Open the link its application last sent here on its computer instead**: in that
    /// computer's own browser, as before links came to the device. For a sign-in that cannot end
    /// here -- one whose page goes on to an address of the application's own (`claude://...`).
    /// The owner, 2026-12-22, of the options for a host's sign-ins: "okay opt 2 and 4".
    LinkOnHost,
}

/// What the window is in, as far as its menu's words and its bar's mark go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WindowState {
    pub pinned: bool,
    /// This window is being recorded.
    pub recording: bool,
    /// Whether it is the window on the device's own screen; `None` where there is no such
    /// screen to show one on, and then there is no row for it.
    pub on_screen: Option<bool>,
    /// Its application is on another computer and sent a link here a little while ago (fifteen
    /// minutes, and until the row is used): then there is a row to open that link there instead.
    pub link_on_host: bool,
}

impl WindowState {
    /// **The mark beside `⋯`**: lit while the window is in a state it was put in from the menu,
    /// and pressed, it ends that state. One mark, so with more than one state it shows -- and
    /// ends -- one at a time: the recording first (the one that is using something up), then
    /// the screen, then the pin.
    pub fn mark(&self) -> Option<WindowAction> {
        if self.recording {
            Some(WindowAction::Record)
        } else if self.on_screen == Some(true) {
            Some(WindowAction::OnScreen)
        } else if self.pinned {
            Some(WindowAction::Pin)
        } else {
            None
        }
    }
}

/// One row: what it does, what it says, and whether the state it names is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowRow {
    pub action: WindowAction,
    pub label: &'static str,
    /// The row ends a state that is on (Unpin, Stop recording, Take off the screen).
    pub on: bool,
}

/// The rows for a window in `state`, in the order they are shown.
pub fn rows(state: WindowState) -> Vec<WindowRow> {
    let mut rows = vec![
        WindowRow { action: WindowAction::Pin, label: if state.pinned { "Unpin" } else { "Pin to the glass" }, on: state.pinned },
        WindowRow { action: WindowAction::Hide, label: "Hide", on: false },
        WindowRow { action: WindowAction::Screenshot, label: "Screenshot", on: false },
        WindowRow { action: WindowAction::Record, label: if state.recording { "Stop recording" } else { "Record" }, on: state.recording },
    ];
    if let Some(showing) = state.on_screen {
        rows.push(WindowRow { action: WindowAction::OnScreen, label: if showing { "Take off the screen" } else { "Show on screen" }, on: showing });
    }
    if state.link_on_host {
        rows.push(WindowRow { action: WindowAction::LinkOnHost, label: LINK_ON_HOST, on: false });
    }
    rows
}

/// What the row for [`WindowAction::LinkOnHost`] says: as short as the others ("Show on screen"),
/// in the room's own word for a host.
pub const LINK_ON_HOST: &str = "Open link on computer";

/// The menu's state.
#[derive(Debug, Clone, Default)]
pub struct WindowMenu {
    /// The compositor's id for the window, which the shell only passes back.
    window: usize,
    rows: Vec<WindowRow>,
    cursor: usize,
}

impl WindowMenu {
    /// The menu for `window`, as it is now, the cursor on the first row.
    pub fn open(&mut self, window: usize, state: WindowState) {
        self.window = window;
        self.rows = rows(state);
        self.cursor = 0;
    }

    pub fn window(&self) -> usize {
        self.window
    }

    pub fn rows(&self) -> &[WindowRow] {
        &self.rows
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Put the cursor on a row the pointer is over. `false` if it was there or there is none.
    pub fn select(&mut self, index: usize) -> bool {
        if index >= self.rows.len() || index == self.cursor {
            return false;
        }
        self.cursor = index;
        true
    }

    /// Up and down, stopping at the ends; a single column, so left and right do nothing.
    pub fn step(&mut self, direction: Direction) -> bool {
        let before = self.cursor;
        match direction {
            Direction::Up => self.cursor = self.cursor.saturating_sub(1),
            Direction::Down => {
                if self.cursor + 1 < self.rows.len() {
                    self.cursor += 1;
                }
            }
            Direction::Left | Direction::Right => {}
        }
        self.cursor != before
    }

    /// What A does: the row under the cursor, for the window the menu is for.
    pub fn activate(&self) -> Option<(usize, WindowAction)> {
        self.rows.get(self.cursor).map(|row| (self.window, row.action))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rows_say_what_they_will_do_to_the_window_as_it_is() {
        let labels = |state| rows(state).iter().map(|r| r.label).collect::<Vec<_>>();
        assert_eq!(labels(WindowState::default()), ["Pin to the glass", "Hide", "Screenshot", "Record"]);
        assert_eq!(
            labels(WindowState { pinned: true, recording: true, on_screen: Some(false), link_on_host: false }),
            ["Unpin", "Hide", "Screenshot", "Stop recording", "Show on screen"]
        );
        assert_eq!(labels(WindowState { on_screen: Some(true), ..Default::default() })[4], "Take off the screen");
    }

    #[test]
    fn a_window_whose_application_sent_a_link_has_a_row_to_open_it_on_its_computer() {
        assert!(rows(WindowState::default()).iter().all(|r| r.action != WindowAction::LinkOnHost));
        let state = WindowState { link_on_host: true, on_screen: Some(false), ..Default::default() };
        let all = rows(state);
        assert_eq!(all.last().map(|r| (r.action, r.label, r.on)), Some((WindowAction::LinkOnHost, LINK_ON_HOST, false)));
        // It names no state of the window's: the mark is not lit for it.
        assert_eq!(state.mark(), None);
        let mut menu = WindowMenu::default();
        menu.open(3, state);
        for _ in 0..9 {
            menu.step(Direction::Down);
        }
        assert_eq!(menu.activate(), Some((3, WindowAction::LinkOnHost)));
    }

    #[test]
    fn there_is_no_row_for_a_screen_the_device_has_not_got() {
        assert!(rows(WindowState::default()).iter().all(|r| r.action != WindowAction::OnScreen));
    }

    #[test]
    fn the_mark_is_lit_for_a_state_that_is_on_and_ends_one_at_a_time() {
        assert_eq!(WindowState::default().mark(), None);
        assert_eq!(WindowState { on_screen: Some(false), ..Default::default() }.mark(), None);
        let mut state = WindowState { pinned: true, recording: true, on_screen: Some(true), link_on_host: true };
        assert_eq!(state.mark(), Some(WindowAction::Record));
        state.recording = false;
        assert_eq!(state.mark(), Some(WindowAction::OnScreen));
        state.on_screen = Some(false);
        assert_eq!(state.mark(), Some(WindowAction::Pin));
    }

    #[test]
    fn the_cursor_walks_the_rows_and_stops_at_the_ends() {
        let mut menu = WindowMenu::default();
        menu.open(7, WindowState::default());
        assert!(!menu.step(Direction::Up));
        assert!(menu.step(Direction::Down));
        assert!(!menu.step(Direction::Left));
        assert_eq!(menu.activate(), Some((7, WindowAction::Hide)));
        for _ in 0..9 {
            menu.step(Direction::Down);
        }
        assert_eq!(menu.activate(), Some((7, WindowAction::Record)));
        assert!(menu.select(2));
        assert!(!menu.select(2));
        assert!(!menu.select(9));
        assert_eq!(menu.activate(), Some((7, WindowAction::Screenshot)));
    }
}
