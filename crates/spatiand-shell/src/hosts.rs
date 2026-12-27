//! Remote computers: which ones this headset knows, whether they are there, and adding one.
//!
//! Three pages in one place, because they are one errand:
//!
//! * **The list.** Every paired computer, with whether it can be reached *now*, and a last
//!   row for adding another. A computer that is off says so rather than vanishing: the
//!   question "why is it not in the launcher?" deserves an answer, and it is usually "it is
//!   asleep".
//! * **The address.** Typed on the on-screen keyboard: the computer's name, the only thing this
//!   headset cannot find out for itself.
//! * **The code.** Six digits the computer shows when it is asked to pair (`spatiand-host
//!   --pair`), typed here. It is never sent: the two ends prove to each other that they know it
//!   (`spatiand_stream::pairing`), so connecting while the computer is waiting is not enough to
//!   be trusted by it, and something in between cannot pass for either. The headset never shows
//!   a code of its own.
//!
//! Like everything in the shell, this decides what should happen and never does it. Whether a
//! computer is online and whether the code was right arrive from the compositor, which is the
//! part with a network.

use crate::grid::Direction;

/// One paired computer, as the list shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostRow {
    /// What it calls itself, or the address until it has said.
    pub label: String,
    /// What it was added as. The key everything else uses.
    pub address: String,
    pub status: HostStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostStatus {
    Online,
    Connecting,
    Offline,
    /// One of the owner's devices that is not a computer to use: here to be forgotten.
    Device,
    /// It answered and would not have this headset — forgotten on its side, usually.
    Refused,
}

impl HostStatus {
    pub fn label(self) -> &'static str {
        match self {
            HostStatus::Online => "online",
            HostStatus::Connecting => "connecting",
            HostStatus::Offline => "offline",
            HostStatus::Device => "your device",
            HostStatus::Refused => "not paired",
        }
    }
}

/// How a pairing is going, as the compositor last said.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PairingView {
    pub address: String,
    /// One line about where things are.
    pub status: String,
    /// It is over, one way or the other. A goes back to the list, or, when it failed, to the
    /// code to try again; B goes back to the list.
    pub finished: bool,
    /// Over, and it worked.
    pub succeeded: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    List,
    Address,
    /// The code the computer shows, being typed.
    Code,
    Pairing,
}

/// What pressing A asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostsAction {
    /// Nothing for the compositor; the page changed.
    None,
    /// Pair with the computer at this address, proving this code.
    Pair { address: String, code: String },
    /// Stop pairing.
    Cancel,
    /// Stop knowing this computer.
    Forget(String),
}

/// The remote computers page.
#[derive(Debug, Clone)]
pub struct Hosts {
    rows: Vec<HostRow>,
    cursor: usize,
    page: Page,
    typed: String,
    /// The code being typed: digits only.
    code: String,
    pairing: PairingView,
    /// The row pressed once for forgetting. Forgetting is the one destructive thing here, and
    /// it asks twice: the second press on the same row does it, and moving away cancels.
    armed: Option<usize>,
}

impl Default for Hosts {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            cursor: 0,
            page: Page::List,
            typed: String::new(),
            code: String::new(),
            pairing: PairingView::default(),
            armed: None,
        }
    }
}

/// The label of the last row of the list.
pub const ADD_LABEL: &str = "Add a computer";

impl Hosts {
    pub fn page(&self) -> Page {
        self.page
    }

    pub fn rows(&self) -> &[HostRow] {
        &self.rows
    }

    /// Rows the list shows: the computers and then the adding row.
    pub fn len(&self) -> usize {
        self.rows.len() + 1
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    pub fn cursor(&self) -> usize {
        self.cursor.min(self.len() - 1)
    }

    pub fn typed(&self) -> &str {
        &self.typed
    }

    pub fn pairing(&self) -> &PairingView {
        &self.pairing
    }

    /// The code typed so far.
    pub fn code(&self) -> &str {
        &self.code
    }

    /// Whether the row at `index` has been pressed once, for forgetting.
    pub fn is_armed(&self, index: usize) -> bool {
        self.armed == Some(index)
    }

    /// Replace the list. Keeps the cursor on the same computer where it can, or on the adding
    /// row; and "press again to forget" with the computer it was asked of, or with none -- by its
    /// place it went to the next computer when that one had gone, and one press forgot it.
    pub fn set_rows(&mut self, rows: Vec<HostRow>) {
        let address = |rows: &[HostRow], i: usize| rows.get(i).map(|r| r.address.clone());
        let focused = address(&self.rows, self.cursor());
        let armed = self.armed.and_then(|i| address(&self.rows, i));
        let first = self.rows.is_empty();
        self.rows = rows;
        let now = |address: String| self.rows.iter().position(|r| r.address == address);
        self.armed = armed.and_then(now);
        self.cursor = match focused {
            Some(address) => now(address).unwrap_or(self.cursor).min(self.len() - 1),
            None if first => 0,
            None => self.len() - 1,
        };
    }

    pub fn set_pairing(&mut self, view: PairingView) {
        self.pairing = view;
    }

    /// Start at the list, as the HUD row opens it.
    pub fn open(&mut self) {
        self.page = Page::List;
        self.armed = None;
    }

    /// Put the cursor on a row the pointer is over. Only the list has rows to choose; the
    /// typing and pairing pages are one row each. Moving off a computer disarms a pending
    /// "forget", exactly as the D-pad does.
    pub fn select(&mut self, index: usize) -> bool {
        if self.page != Page::List || index >= self.len() || index == self.cursor() {
            return false;
        }
        self.cursor = index;
        self.armed = None;
        true
    }

    pub fn step(&mut self, direction: Direction) -> bool {
        if self.page != Page::List {
            return false;
        }
        let before = self.cursor();
        match direction {
            Direction::Up => self.cursor = before.saturating_sub(1),
            Direction::Down => self.cursor = (before + 1).min(self.len() - 1),
            Direction::Left | Direction::Right => {}
        }
        if self.cursor != before {
            self.armed = None;
            true
        } else {
            false
        }
    }

    /// A.
    pub fn activate(&mut self) -> HostsAction {
        match self.page {
            Page::List => {
                let cursor = self.cursor();
                if cursor == self.rows.len() {
                    self.page = Page::Address;
                    self.typed.clear();
                    return HostsAction::None;
                }
                if self.armed == Some(cursor) {
                    self.armed = None;
                    return HostsAction::Forget(self.rows[cursor].address.clone());
                }
                self.armed = Some(cursor);
                HostsAction::None
            }
            Page::Address | Page::Code => self.submit(),
            Page::Pairing => {
                if self.pairing.finished {
                    if self.pairing.succeeded {
                        self.page = Page::List;
                    } else {
                        // A wrong code, usually: the address stays, the code is typed again.
                        self.page = Page::Code;
                        self.code.clear();
                    }
                }
                HostsAction::None
            }
        }
    }

    /// B. `false` means there is nowhere further back inside this page: close it.
    pub fn back(&mut self) -> (bool, HostsAction) {
        match self.page {
            Page::List => (false, HostsAction::None),
            Page::Address => {
                self.page = Page::List;
                (true, HostsAction::None)
            }
            Page::Code => {
                self.page = Page::Address;
                (true, HostsAction::None)
            }
            Page::Pairing => {
                self.page = Page::List;
                let action = if self.pairing.finished {
                    HostsAction::None
                } else {
                    HostsAction::Cancel
                };
                (true, action)
            }
        }
    }

    /// Whether typing should come here rather than go to a window.
    pub fn wants_text(&self) -> bool {
        matches!(self.page, Page::Address | Page::Code)
    }

    /// Some text from the keyboard.
    ///
    /// For an address, only what can be in one: a name, an IPv4 or IPv6 address, a port.
    /// Anything else is dropped here rather than failing later with a message about DNS. For
    /// the code, only digits, and no more than it has.
    pub fn type_text(&mut self, text: &str) {
        if self.page == Page::Code {
            for c in text.chars().filter(char::is_ascii_digit) {
                if self.code.len() < CODE_DIGITS {
                    self.code.push(c);
                }
            }
            return;
        }
        if self.page != Page::Address {
            return;
        }
        for c in text.chars() {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']' | '_') {
                if self.typed.len() < 253 {
                    self.typed.push(c.to_ascii_lowercase());
                }
            }
        }
    }

    pub fn backspace(&mut self) {
        match self.page {
            Page::Address => {
                self.typed.pop();
            }
            Page::Code => {
                self.code.pop();
            }
            _ => {}
        }
    }

    /// Enter, or A on the address or code page.
    pub fn submit(&mut self) -> HostsAction {
        match self.page {
            Page::Address => {
                if !self.typed.trim().is_empty() {
                    self.page = Page::Code;
                    self.code.clear();
                }
                HostsAction::None
            }
            Page::Code => {
                if self.code.len() != CODE_DIGITS {
                    return HostsAction::None;
                }
                let address = self.typed.trim().to_string();
                self.page = Page::Pairing;
                self.pairing = PairingView {
                    address: address.clone(),
                    status: format!("Proving the code with {address}…"),
                    ..PairingView::default()
                };
                HostsAction::Pair { address, code: std::mem::take(&mut self.code) }
            }
            _ => HostsAction::None,
        }
    }
}

/// How many digits a computer's pairing code has (`spatiand_stream::pairing::DIGITS`; the
/// shell has no network and does not link it).
pub const CODE_DIGITS: usize = 6;

#[cfg(test)]
mod tests {
    use super::*;

    fn row(address: &str, status: HostStatus) -> HostRow {
        HostRow {
            label: address.to_string(),
            address: address.to_string(),
            status,
        }
    }

    #[test]
    fn the_list_always_ends_with_a_way_to_add_one() {
        let mut hosts = Hosts::default();
        assert_eq!(hosts.len(), 1, "even with nothing paired there is the adding row");
        hosts.set_rows(vec![row("workshop", HostStatus::Online)]);
        assert_eq!(hosts.len(), 2);
        hosts.step(Direction::Down);
        assert_eq!(hosts.activate(), HostsAction::None);
        assert_eq!(hosts.page(), Page::Address);
    }

    #[test]
    fn an_address_is_typed_cleaned_and_submitted() {
        let mut hosts = Hosts::default();
        hosts.activate();
        assert!(hosts.wants_text());
        hosts.type_text("WorkShop ");
        hosts.type_text("/;");
        assert_eq!(hosts.typed(), "workshop", "lower-cased, spaces and junk dropped");
        hosts.backspace();
        hosts.type_text("p:47600");
        assert_eq!(hosts.activate(), HostsAction::None, "the address leads to the code");
        assert_eq!(hosts.page(), Page::Code);
        assert!(hosts.wants_text());
        hosts.type_text("482 91");
        assert_eq!(hosts.code(), "48291", "digits only");
        assert_eq!(hosts.activate(), HostsAction::None, "five digits are not a code");
        hosts.type_text("34");
        assert_eq!(hosts.code(), "482913", "and no more than six");
        assert_eq!(
            hosts.activate(),
            HostsAction::Pair { address: "workshop:47600".into(), code: "482913".into() }
        );
        assert_eq!(hosts.page(), Page::Pairing);
        assert!(!hosts.wants_text(), "typing goes back to windows once it is sent");
    }

    #[test]
    fn nothing_typed_is_not_submitted() {
        let mut hosts = Hosts::default();
        hosts.activate();
        assert_eq!(hosts.activate(), HostsAction::None);
        assert_eq!(hosts.page(), Page::Address);
    }

    #[test]
    fn a_failed_pairing_goes_back_to_the_code_and_a_good_one_to_the_list() {
        let mut hosts = Hosts::default();
        hosts.activate();
        hosts.type_text("workshop");
        hosts.activate();
        hosts.type_text("111111");
        hosts.activate();
        assert_eq!(hosts.activate(), HostsAction::None, "nothing to press while it is proving");
        assert_eq!(hosts.page(), Page::Pairing);
        hosts.set_pairing(PairingView {
            address: "workshop".into(),
            status: "the code was not right".into(),
            finished: true,
            succeeded: false,
        });
        hosts.activate();
        assert_eq!(hosts.page(), Page::Code, "try the code again");
        assert_eq!(hosts.code(), "", "typed afresh");
        hosts.type_text("482913");
        assert_eq!(
            hosts.activate(),
            HostsAction::Pair { address: "workshop".into(), code: "482913".into() }
        );
        hosts.set_pairing(PairingView { finished: true, succeeded: true, ..PairingView::default() });
        hosts.activate();
        assert_eq!(hosts.page(), Page::List);
    }

    #[test]
    fn b_from_the_code_goes_back_to_the_address() {
        let mut hosts = Hosts::default();
        hosts.activate();
        hosts.type_text("workshop");
        hosts.activate();
        assert_eq!(hosts.back(), (true, HostsAction::None));
        assert_eq!(hosts.page(), Page::Address);
        assert_eq!(hosts.typed(), "workshop", "kept, to correct");
    }

    #[test]
    fn backing_out_of_a_pairing_cancels_it_but_not_one_that_is_over() {
        let mut hosts = Hosts::default();
        hosts.activate();
        hosts.type_text("x");
        hosts.activate();
        hosts.type_text("123456");
        hosts.activate();
        assert_eq!(hosts.back(), (true, HostsAction::Cancel));
        assert_eq!(hosts.page(), Page::List);

        hosts.step(Direction::Down);
        hosts.activate();
        hosts.type_text("x");
        hosts.activate();
        hosts.type_text("123456");
        hosts.activate();
        hosts.set_pairing(PairingView {
            finished: true,
            succeeded: true,
            ..PairingView::default()
        });
        assert_eq!(hosts.back(), (true, HostsAction::None));
    }

    #[test]
    fn forgetting_takes_two_presses_on_the_same_row() {
        let mut hosts = Hosts::default();
        hosts.set_rows(vec![
            row("a", HostStatus::Online),
            row("b", HostStatus::Offline),
        ]);
        assert_eq!(hosts.activate(), HostsAction::None);
        assert!(hosts.is_armed(0));
        // Moving away disarms: a second press somewhere else is not a confirmation.
        hosts.step(Direction::Down);
        assert!(!hosts.is_armed(0));
        assert_eq!(hosts.activate(), HostsAction::None);
        assert_eq!(hosts.activate(), HostsAction::Forget("b".into()));
    }

    #[test]
    fn a_refreshed_list_keeps_the_cursor_on_the_same_computer() {
        let mut hosts = Hosts::default();
        hosts.set_rows(vec![row("a", HostStatus::Online), row("b", HostStatus::Online)]);
        hosts.step(Direction::Down);
        hosts.set_rows(vec![
            row("new", HostStatus::Online),
            row("a", HostStatus::Online),
            row("b", HostStatus::Offline),
        ]);
        assert_eq!(hosts.rows()[hosts.cursor()].address, "b");
    }

    #[test]
    fn a_computer_pressed_once_that_goes_does_not_have_the_next_one_forgotten() {
        let mut hosts = Hosts::default();
        hosts.set_rows(vec![row("study", HostStatus::Offline), row("workshop", HostStatus::Online)]);
        assert_eq!(hosts.activate(), HostsAction::None, "pressed once, and asked about");
        // Forgotten meanwhile on another of the owner's devices.
        hosts.set_rows(vec![row("workshop", HostStatus::Online)]);
        assert!(!hosts.is_armed(0));
        assert_eq!(hosts.activate(), HostsAction::None, "one press forgot a computer nobody was asked about");
        // One that comes in above leaves the question with the computer it was asked of.
        hosts.set_rows(vec![row("attic", HostStatus::Online), row("workshop", HostStatus::Online)]);
        assert!(hosts.is_armed(1) && hosts.cursor() == 1);
        assert_eq!(hosts.activate(), HostsAction::Forget("workshop".into()));
    }
}
