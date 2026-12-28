//! The STEAM-button HUD — spatial settings and the things you need mid-session.
//!
//! A short list, and under some of its rows one card of their own, never deeper. You are reading
//! it through optics with about 640 usable pixels across a panel, wearing something on your face,
//! probably standing up; nested menus are how you lose your place under those conditions. It was
//! one flat list, and grew until it was a long one: the owner had what belongs together grouped
//! (2026-11-19), so the look, steadiness, the environment and pinned windows are the *Look and
//! feel* card's ([`Hud::look_and_feel`]) and what more than one app uses of hemera's is the *AI*
//! card's (`crate::ai`). Each card is one level down and comes back with B, as the pinned
//! windows' and the sound devices' lists always did.
//!
//! Recentre and calibrate live here because they are the two things that fix a session gone
//! wrong, and both had to be reachable without a terminal — that was the requirement that
//! shaped the whole in-world calibration flow.
//!
//! Anything genuinely deep (a wifi password, Bluetooth pairing) is not reimplemented; the
//! entry marked [`HudAction::OpenSystemSettings`] floats KDE's own dialog as an ordinary
//! window in the 3D space. That costs nothing where Plasma is present and is simply hidden
//! where it is not, which is what keeps the shell portable.

use crate::grid::Direction;

// There is deliberately no "display and sound" row either.
//
// It opened KDE's screen KCM, which on a headset is a panel for rearranging monitors that are
// not there — and it was the one entry that could take the session down with it, since the
// module reconfigures the very outputs Spatiand is driving. But the reason it is gone is not
// that it crashed. Apparent size here is controlled by moving a window in the world, not by a
// resolution; the glasses have one native mode. A spatial desktop has no display settings in
// the sense a monitor does, the same way an iPad or a Vision Pro does not. Sound has a
// picker of its own in the sidecar, which is where the output actually gets chosen.
//
// Screen blanking and lock are the one part of that panel that would still mean something,
// and they are unresolved rather than dismissed: SteamOS's own idle handling and this
// session have not been tested against each other. When that is settled it belongs as its
// own row, phrased as what it does, not as a KCM.

// There is deliberately no "stereo on/off" row.
//
// Spatiand is a stereo desktop; a mono mode is not a feature of it, it is a broken version of
// it. The row existed because the display negotiation *could* be toggled, which is not the
// same as it being worth offering — and in use it did nothing legible except make the glasses
// flicker while they renegotiated. Resolution is never a user setting either, for the same
// reason: the glasses have one native mode and apparent size is controlled by moving things
// in the world.

/// What activating a HUD row asks the compositor to do.
///
/// The shell never performs these itself. It has no headset handle, no tracker and no process
/// table, and giving it any of them would make it untestable — the reason it is a separate
/// crate at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HudAction {
    /// Make the direction you are facing the new forward. The single most-used control in any
    /// 3DoF headset, because yaw drift is bounded but never zero.
    Recentre,
    /// Re-run the in-world axis calibration.
    ///
    /// There is deliberately no companion control for stepping through pitch/roll
    /// interpretations. One existed, and it was a symptom: the sensor convention was being
    /// treated as something to be guessed at per buddy when it is a fact about where the IMU
    /// is soldered. It now comes from the device table, so there is nothing to step through —
    /// see `AxisMap::from_mounting`. This entry is for hardware whose mounting nobody has
    /// measured yet, which is the only case left that needs it.
    Calibrate,
    /// Measure the glasses' magnetometer, in the world: six slow head movements, after which the
    /// room can hold its heading by it. See [`Hud::offer_compass`].
    MeasureCompass,
    /// Save what the buddy is looking at, so a problem can be shown rather than described.
    Screenshot,
    /// Show the window in front of the buddy on the device's own screen, or stop showing it:
    /// see [`Hud::offer_screen`].
    ShowOnScreen,
    /// Start recording a video of the session, or stop the one going. The row says which.
    Record,
    /// Open the list of open windows.
    ///
    /// The only way in, on purpose. It had a button for an afternoon -- a back paddle -- and
    /// the argument that took it away is the one that freed the shoulders: a control this
    /// session claims is a control a game cannot have, and there are only so many on a Deck.
    OpenSwitcher,
    /// Show or hide the on-screen keyboard.
    ToggleKeyboard,
    /// Open the pinned windows' own list: where they sit and how big. The list stays open while
    /// either is changed, so a corner can be tried and tried again.
    OpenPinned,
    /// Open the look and feel card: the look, steadiness, the environment and pinned windows,
    /// grouped there out of the main list (the owner, 2026-11-19: "so the main menu of setting is
    /// simplified"). See [`Hud::look_and_feel`].
    OpenLookAndFeel,
    /// Open the AI card: hemera, the models every app uses, dictation, text in pictures. The
    /// compositor answers by handing the card the settings and asking hemera what it offers.
    OpenAi,
    /// Open the sound devices' list: where sound comes out and which microphone listens.
    OpenAudio,
    /// Use the device on this row of that list.
    ChooseAudio(usize),
    /// Choose this row of an application's own menu, shown as a list.
    ChooseAppMenu(usize),
    /// Go up a level in an application's own menu, or out of it from the top.
    AppMenuBack,
    /// Move pinned windows to the next corner of the view.
    PipCorner,
    /// Switch pinned windows between their two sizes.
    PipSize,
    /// Go to the next look for Spatiand's own windows and pages: following the system, light,
    /// dark. See [`Hud::set_look`].
    Look,
    /// Go to the next steadiness: how still the room and the pointer are held while the head
    /// moves a little -- off, light, medium, strong. See [`Hud::set_steadiness`].
    Steadiness,
    /// Open the controller layout of whatever is in front of the buddy.
    ControllerLayout,
    /// Open the environment picker.
    ///
    /// This was once "cycle to the next one", which is a control that gets worse with every
    /// image you add: reaching the fourth means loading and looking at the second and third,
    /// and there is no way back other than all the way round. The compositor should answer
    /// this by re-reading the environments folder and calling `Shell::set_environments`, which
    /// is what lets an image dropped in mid-session appear without a restart.
    OpenEnvironments,
    /// Open the remote computers page: which are paired, which are online, add another.
    OpenHosts,
    /// Open the Bluetooth page: the paired devices, whether each is connected, add another.
    OpenBluetooth,
    /// Hand the display back and return to the desktop session.
    ReturnToDesktop,
    /// Float one of the desktop's own settings panels as a 2D window.
    ///
    /// Carries what the panel *is* -- "wifi", "bluetooth" -- and not how to open it. It used
    /// to carry a KDE settings-module name, which put one desktop's vocabulary in the crate
    /// that is meant not to have any. The compositor asks
    /// `spatiand_platform::settings_command` what that means on this machine.
    OpenSystemSettings(&'static str),
    /// Close the HUD.
    Dismiss,
}

/// Which of the desktop's own settings panels exist on this machine.
///
/// Two flags rather than one, because they are separately installable: Plasma ships the runner
/// and the network module, while the Bluetooth module comes from bluedevil. Treating them as a
/// single "has KDE" answer is what produced a row labelled Bluetooth that only ever opened
/// Wi-Fi.
///
/// The shell does not work this out for itself. It has no filesystem to look at and no
/// business having one — the compositor asks `spatiand_platform::panel_available` and passes
/// the answers in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DesktopPanels {
    pub network: bool,
    pub bluetooth: bool,
}

impl DesktopPanels {
    /// Nothing to shell out to. What a machine without a desktop session gets.
    pub const NONE: Self = Self {
        network: false,
        bluetooth: false,
    };
    /// Everything present. The Deck, and what the tests assume unless they say otherwise.
    pub const ALL: Self = Self {
        network: true,
        bluetooth: true,
    };
}

/// One row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HudItem {
    pub label: &'static str,
    /// One line of explanation. Worth the space: these are actions people reach for rarely and
    /// under mild stress, and a bare verb is not enough to commit to pressing A.
    pub detail: &'static str,
    pub action: HudAction,
}

const NO_APP_MENU: HudItem = HudItem {
    label: "Nothing in this menu",
    detail: "",
    action: HudAction::AppMenuBack,
};

const NO_AUDIO: HudItem = HudItem {
    label: "Looking for sound devices\u{2026}",
    detail: "None found yet",
    action: HudAction::Dismiss,
};

/// A row's words kept for good, since a row holds borrowed ones: each different text once.
fn keep(text: String) -> &'static str {
    use std::sync::{Mutex, OnceLock};
    static KEPT: OnceLock<Mutex<std::collections::HashSet<&'static str>>> = OnceLock::new();
    let mut kept = KEPT.get_or_init(Default::default).lock().unwrap();
    if let Some(found) = kept.get(text.as_str()) {
        return found;
    }
    let leaked: &'static str = Box::leak(text.into_boxed_str());
    kept.insert(leaked);
    leaked
}

/// The recording row while nothing is being recorded.
const RECORD: HudItem = HudItem {
    label: "Record a video",
    detail: "Both eyes, every sound and your microphone, to your Videos folder. Choose again to stop",
    action: HudAction::Record,
};

/// The same row while a recording is going.
const STOP_RECORDING: HudItem = HudItem {
    label: "Stop recording",
    detail: "Finishes the video and saves it to your Videos folder",
    action: HudAction::Record,
};

/// The corner row while pinned windows are in each of the four corners, in the order the
/// compositor numbers them: bottom right, bottom left, top left, top right.
///
/// Whole sentences rather than a label with a name spliced in, because a row's text is a
/// `&'static str` and the corner is a setting.
const PIP_CORNER_ROWS: [&str; 4] = [
    "Pinned windows: bottom right",
    "Pinned windows: bottom left",
    "Pinned windows: top left",
    "Pinned windows: top right",
];

/// The look row: following the system, light, dark -- in the order the compositor numbers them.
pub const LOOK_ROWS: [&str; 3] = ["Look: as the system", "Look: light", "Look: dark"];

fn look_row(look: usize) -> HudItem {
    HudItem {
        label: LOOK_ROWS[look.min(LOOK_ROWS.len() - 1)],
        detail: "Light or dark, for Spatiand's own apps and the pages in SpatiMesh. Choose to change",
        action: HudAction::Look,
    }
}

/// The steadiness row: off, light, medium, strong -- in the order the compositor numbers them
/// (`spatiand_track::Steadiness::ALL`).
pub const STEADINESS_ROWS: [&str; 4] =
    ["Steadiness: off", "Steadiness: light", "Steadiness: medium", "Steadiness: strong"];

/// Which the room starts at with nothing chosen: medium.
const DEFAULT_STEADINESS: usize = 2;

fn steadiness_row(level: usize) -> HudItem {
    HudItem {
        label: STEADINESS_ROWS[level.min(STEADINESS_ROWS.len() - 1)],
        detail: "How still the room and the pointer stay while your head moves a little. Choose to change",
        action: HudAction::Steadiness,
    }
}

/// The size row, small then large.
const PIP_SIZE_ROWS: [&str; 2] = ["Pinned size: small", "Pinned size: large"];

fn pip_corner_row(corner: usize) -> HudItem {
    HudItem {
        label: PIP_CORNER_ROWS[corner.min(PIP_CORNER_ROWS.len() - 1)],
        detail: "Where a window pinned to your view sits. Choose to move it to the next corner",
        action: HudAction::PipCorner,
    }
}

fn pip_size_row(large: bool) -> HudItem {
    HudItem {
        label: PIP_SIZE_ROWS[large as usize],
        detail: "How big a pinned window is. Choose to switch between small and large",
        action: HudAction::PipSize,
    }
}

/// The HUD's state.
#[derive(Debug, Clone)]
pub struct Hud {
    items: Vec<HudItem>,
    cursor: usize,
    /// The device has a screen the buddy is not looking through, so a window's own menu
    /// offers to show the window there. Not a row of these settings since the window menu took
    /// it (2026-12-11); the owner, 2026-12-17: "the menu showing this window in screen should be
    /// not in the setting menu anymore".
    screen: bool,
}

impl Default for Hud {
    fn default() -> Self {
        Self::new(DesktopPanels::ALL)
    }
}

impl Hud {
    /// Build the HUD. `panels` hides the entries that shell out to the desktop's own settings
    /// on a system that does not have them, rather than offering a row that does nothing.
    pub fn new(panels: DesktopPanels) -> Self {
        Self::with_calibration(panels, true)
    }

    /// Build the HUD. `panels` hides the entries that shell out to the desktop's own settings
    /// on a system that does not have them, rather than offering a row that does nothing.
    ///
    /// `calibrated` moves one row. Calibration is the second thing in the list on a session
    /// that has never been calibrated, because until it has been the world tilts when you look
    /// down and nothing else in here will fix that. Once it is done it is something you might
    /// need once a year, so it drops to the bottom where it cannot be chosen by accident —
    /// choosing it by accident costs half a minute of head movements and the calibration you
    /// already had.
    pub fn with_calibration(panels: DesktopPanels, calibrated: bool) -> Self {
        let calibrate = HudItem {
            label: "Calibrate head tracking",
            detail: "Three short movements, about half a minute",
            action: HudAction::Calibrate,
        };
        let mut items = vec![HudItem {
            label: "Recentre",
            detail: "Make where you are looking the new forward",
            action: HudAction::Recentre,
        }];
        if !calibrated {
            // Cloned rather than moved because the compiler cannot see that the two branches
            // are exclusive; only one of them ever runs.
            items.push(calibrate.clone());
        }
        items.extend([
            HudItem {
                label: "Keyboard",
                detail: "Show a keyboard you can point at and click",
                action: HudAction::ToggleKeyboard,
            },
            HudItem {
                label: "Controller layout",
                detail: "Change what every button, stick, trackpad and gyro does in the app in \
                         front of you",
                action: HudAction::ControllerLayout,
            },
            HudItem {
                label: "Take a screenshot",
                detail: "Saves what you are looking at to your Pictures folder",
                action: HudAction::Screenshot,
            },
            RECORD,
            HudItem {
                label: "Windows",
                detail: "Switch to another window and bring it in front of you",
                action: HudAction::OpenSwitcher,
            },
            HudItem {
                label: "Look and feel",
                detail: "Light or dark, how still the room stays, what surrounds you, and where \
                         pinned windows sit",
                action: HudAction::OpenLookAndFeel,
            },
            HudItem {
                label: "AI",
                detail: "hemera, the models every app uses, dictation, and reading text in \
                         pictures",
                action: HudAction::OpenAi,
            },
            HudItem {
                label: "Remote computers",
                detail: "Apps running on your other computers: see which are online, or pair \
                         a new one",
                action: HudAction::OpenHosts,
            },
        ]);
        if panels.bluetooth {
            items.push(HudItem {
                label: "Bluetooth",
                detail: "See which devices are connected, connect one, or pair a new one",
                action: HudAction::OpenBluetooth,
            });
        }
        if panels.network {
            items.push(HudItem {
                label: "Wi-Fi",
                detail: "Join a network, in the system panel as a window in front of you",
                action: HudAction::OpenSystemSettings("wifi"),
            });
        }
        if calibrated {
            items.push(calibrate);
        }
        items.push(HudItem {
            label: "Leave Spatiand",
            detail: "Close every window and return to the desktop",
            action: HudAction::ReturnToDesktop,
        });
        Self { items, cursor: 0, screen: false }
    }

    /// The pinned windows' list: the corner, then the size. A list of its own that the shell shows
    /// in place of the settings and leaves open as either changes.
    pub fn pinned() -> Self {
        Self { items: vec![pip_corner_row(0), pip_size_row(false)], cursor: 0, screen: false }
    }

    /// The look and feel card: the look and steadiness, which step where they are, as the pinned
    /// windows' rows do; the environment and pinned windows, which open the lists they always
    /// opened. The rows are the ones the main list had, with the same words and the same prefs.
    pub fn look_and_feel() -> Self {
        Self {
            items: vec![
                look_row(0),
                steadiness_row(DEFAULT_STEADINESS),
                HudItem {
                    label: "Environment",
                    detail: "Choose what surrounds you, or add an image",
                    action: HudAction::OpenEnvironments,
                },
                HudItem {
                    label: "Pinned windows",
                    detail: "Where windows pinned to your view sit, and how big. Opens a list that \
                             stays open while you try each",
                    action: HudAction::OpenPinned,
                },
            ],
            cursor: 0,
            screen: false,
        }
    }

    /// Show whether a recording is going, on the recording row.
    pub fn set_recording(&mut self, recording: bool) {
        for item in &mut self.items {
            if item.action == HudAction::Record {
                *item = if recording { STOP_RECORDING } else { RECORD };
            }
        }
    }

    /// The device has a screen the buddy is not looking through -- the Deck's panel, the Beam
    /// Pro's, a monitor on a Mac beside the glasses -- so a window's own menu offers to show the
    /// window there. No row here: that is the window menu's ("Show on screen").
    pub fn offer_screen(&mut self) {
        self.screen = true;
    }

    /// Take the offer back: the screen has gone (a monitor unplugged).
    pub fn withdraw_screen(&mut self) {
        self.screen = false;
    }

    /// Whether a window's menu offers the device's own screen.
    pub fn screen_offered(&self) -> bool {
        self.screen
    }

    /// Show the look chosen, 0 to 2 in the order of [`LOOK_ROWS`], on its row.
    pub fn set_look(&mut self, look: usize) {
        for item in &mut self.items {
            if item.action == HudAction::Look {
                *item = look_row(look);
            }
        }
    }

    /// Show the steadiness chosen, 0 to 3 in the order of [`STEADINESS_ROWS`], on its row.
    pub fn set_steadiness(&mut self, level: usize) {
        for item in &mut self.items {
            if item.action == HudAction::Steadiness {
                *item = steadiness_row(level);
            }
        }
    }

    /// Show where pinned windows are and how big, on their two rows. `corner` is 0 to 3 in the
    /// order of [`PIP_CORNER_ROWS`].
    pub fn set_pip(&mut self, corner: usize, large: bool) {
        for item in &mut self.items {
            match item.action {
                HudAction::PipCorner => *item = pip_corner_row(corner),
                HudAction::PipSize => *item = pip_size_row(large),
                _ => {}
            }
        }
    }

    pub fn items(&self) -> &[HudItem] {
        &self.items
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// An application's own menu, as a list: empty until the compositor says what is in it.
    pub fn app_menu() -> Self {
        Self { items: vec![NO_APP_MENU], cursor: 0, screen: false }
    }

    /// What an application's menu shows at the level it is open at: each row's words, and
    /// what is said under the list while it is the one pointed at. From the top each time.
    pub fn set_app_menu(&mut self, rows: &[(String, String)]) {
        let items: Vec<HudItem> = rows
            .iter()
            .enumerate()
            .map(|(index, (label, detail))| HudItem {
                label: keep(label.clone()),
                detail: keep(detail.clone()),
                action: HudAction::ChooseAppMenu(index),
            })
            .collect();
        self.items = if items.is_empty() { vec![NO_APP_MENU] } else { items };
        self.cursor = 0;
    }

    /// The sound devices' list, empty until the compositor says what there is.
    pub fn audio() -> Self {
        Self { items: vec![NO_AUDIO], cursor: 0, screen: false }
    }

    /// Offer the sound devices' list in the settings, after the window list's row, where it was
    /// when the pinned windows' row came between them. For a platform that can say what devices
    /// there are and switch between them.
    pub fn offer_audio(&mut self) {
        if self.items.iter().any(|i| i.action == HudAction::OpenAudio) {
            return;
        }
        let at = self.items.iter().position(|i| i.action == HudAction::OpenSwitcher).map_or(self.items.len(), |i| i + 1);
        self.items.insert(
            at,
            HudItem {
                label: "Sound devices",
                detail: "Where sound comes out, and which microphone listens",
                action: HudAction::OpenAudio,
            },
        );
    }

    /// Offer the measurement that stops the room turning by itself, after the calibration's row:
    /// the other half minute of head movements, and as seldom. For glasses with a magnetometer,
    /// which show it only once their first samples are in, so the settings may be open by then --
    /// the cursor stays on the row it was on.
    ///
    /// The label is what it is for, not what it does: nobody whose room turns is looking for a
    /// magnetometer.
    pub fn offer_compass(&mut self) {
        if self.items.iter().any(|i| i.action == HudAction::MeasureCompass) {
            return;
        }
        let at = self.items.iter().position(|i| i.action == HudAction::Calibrate).map_or(self.items.len(), |i| i + 1);
        self.items.insert(
            at,
            HudItem {
                label: "Stop the room turning",
                detail: "If it drifts round by itself: six slow head movements, about half a minute",
                action: HudAction::MeasureCompass,
            },
        );
        if at <= self.cursor {
            self.cursor += 1;
        }
    }

    /// What the sound devices' list shows: each device's name, whether it is a microphone, and
    /// whether it is the one in use. Outputs first, as given. The cursor stays on the device it
    /// is on, whatever is plugged in or out above it.
    pub fn set_audio(&mut self, devices: &[(String, bool, bool)]) {
        const IN_USE: &str = "  \u{2713}";
        let was = self.focused().label.trim_end_matches(IN_USE);
        let items: Vec<HudItem> = devices
            .iter()
            .enumerate()
            .map(|(index, (name, input, current))| HudItem {
                label: keep(format!("{}: {name}{}", if *input { "Microphone" } else { "Output" }, if *current { IN_USE } else { "" })),
                detail: if *current { "In use now" } else { "Choose to use this one" },
                action: HudAction::ChooseAudio(index),
            })
            .collect();
        self.items = if items.is_empty() { vec![NO_AUDIO] } else { items };
        // Of two with one name, the one nearest to where it was.
        let same = (0..self.items.len()).filter(|i| self.items[*i].label.trim_end_matches(IN_USE) == was);
        self.cursor = same.min_by_key(|i| i.abs_diff(self.cursor)).unwrap_or(self.cursor.min(self.items.len() - 1));
    }

    pub fn focused(&self) -> &HudItem {
        // `new` always pushes at least one item, so this cannot be empty.
        &self.items[self.cursor.min(self.items.len() - 1)]
    }

    /// Move the highlight. Left and right are ignored: it is a single column, and having them
    /// wrap onto another row would be a surprise.
    /// Put the cursor on a row the pointer is over. `false` if it was already there or there
    /// is no such row.
    pub fn select(&mut self, index: usize) -> bool {
        if index >= self.items.len() || index == self.cursor {
            return false;
        }
        self.cursor = index;
        true
    }

    pub fn step(&mut self, direction: Direction) -> bool {
        let before = self.cursor;
        match direction {
            Direction::Up => self.cursor = self.cursor.saturating_sub(1),
            Direction::Down => {
                if self.cursor + 1 < self.items.len() {
                    self.cursor += 1;
                }
            }
            Direction::Left | Direction::Right => {}
        }
        self.cursor != before
    }

    /// What pressing A does.
    pub fn activate(&self) -> HudAction {
        self.focused().action.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recentre_and_calibrate_are_both_present_and_reachable() {
        // These are the two controls that rescue a session, and the requirement was explicit
        // that neither should need a terminal. Removing either defeats that.
        //
        // Only recentre is pinned to the top now. Calibration used to be, and moved: a session
        // that has already been calibrated needs it about once a year, and a row that ends
        // half a minute of head movements is not one to leave under a thumb. On a session that
        // has *never* been calibrated it is still second — see the test below.
        for calibrated in [false, true] {
            let hud = Hud::with_calibration(DesktopPanels::ALL, calibrated);
            let actions: Vec<_> = hud.items().iter().map(|i| i.action.clone()).collect();
            assert_eq!(
                actions.iter().position(|a| *a == HudAction::Recentre),
                Some(0)
            );
            assert!(
                actions.iter().any(|a| *a == HudAction::Calibrate),
                "calibration must always be reachable without a terminal"
            );
        }
    }

    #[test]
    fn the_hud_is_never_empty_so_focused_cannot_panic() {
        assert!(!Hud::new(DesktopPanels::NONE).items().is_empty());
        assert!(!Hud::new(DesktopPanels::ALL).items().is_empty());
    }

    #[test]
    fn a_system_without_kde_is_not_offered_kde_panels() {
        // Offering a row that silently does nothing is worse than not offering it: the buddy
        // concludes the whole HUD is broken.
        let bare = Hud::new(DesktopPanels::NONE);
        assert!(!bare
            .items()
            .iter()
            .any(|i| matches!(i.action, HudAction::OpenSystemSettings(_))));
        let full = Hud::new(DesktopPanels::ALL);
        assert!(full
            .items()
            .iter()
            .any(|i| matches!(i.action, HudAction::OpenSystemSettings(_))));
    }

    #[test]
    fn wifi_and_bluetooth_are_separate_rows_that_open_separate_things() {
        // They were one row labelled "Wi-Fi and Bluetooth" that opened the network module and
        // nothing else, so half the label was a lie. Two rows: Wi-Fi opens the system panel,
        // Bluetooth opens the device list, which opens the wizard only for adding a device.
        let hud = Hud::new(DesktopPanels::ALL);
        let modules: Vec<_> = hud
            .items()
            .iter()
            .filter_map(|i| match i.action {
                HudAction::OpenSystemSettings(m) => Some((i.label, m)),
                _ => None,
            })
            .collect();
        assert_eq!(modules, vec![("Wi-Fi", "wifi")]);
        assert!(hud
            .items()
            .iter()
            .any(|i| i.label == "Bluetooth" && i.action == HudAction::OpenBluetooth));
    }

    #[test]
    fn bluetooth_can_be_absent_while_wifi_is_present() {
        // The reason this is two flags: the runner and the network module ship with Plasma,
        // the Bluetooth one ships with bluedevil. One installed without the other is ordinary.
        let hud = Hud::new(DesktopPanels {
            network: true,
            bluetooth: false,
        });
        let modules: Vec<_> = hud
            .items()
            .iter()
            .filter_map(|i| match i.action {
                HudAction::OpenSystemSettings(m) => Some(m),
                _ => None,
            })
            .collect();
        assert_eq!(modules, vec!["wifi"]);
    }

    #[test]
    fn there_is_no_display_settings_row() {
        // Removed on purpose, and worth a test rather than only a comment: the pull to add
        // "just a resolution setting" back is constant, and on a headset it means nothing.
        // Apparent size comes from where a window sits in the world.
        for panels in [DesktopPanels::ALL, DesktopPanels::NONE] {
            assert!(!Hud::new(panels)
                .items()
                .iter()
                .any(|i| matches!(i.action, HudAction::OpenSystemSettings("display"))));
        }
    }

    #[test]
    fn leaving_is_always_the_last_entry() {
        // Muscle memory: "down until it stops, then A" should always be the way out, whether
        // or not the optional rows are present.
        for panels in [DesktopPanels::ALL, DesktopPanels::NONE] {
            let hud = Hud::new(panels);
            assert_eq!(
                hud.items().last().map(|i| i.action.clone()),
                Some(HudAction::ReturnToDesktop)
            );
        }
    }

    #[test]
    fn the_cursor_stops_at_both_ends() {
        let mut hud = Hud::default();
        assert!(!hud.step(Direction::Up), "already at the top");
        for _ in 0..hud.items().len() * 2 {
            hud.step(Direction::Down);
        }
        assert_eq!(hud.cursor(), hud.items().len() - 1);
        assert!(!hud.step(Direction::Down), "already at the bottom");
    }

    #[test]
    fn sideways_input_does_nothing_in_a_single_column() {
        let mut hud = Hud::default();
        hud.step(Direction::Down);
        let before = hud.cursor();
        assert!(!hud.step(Direction::Left));
        assert!(!hud.step(Direction::Right));
        assert_eq!(hud.cursor(), before);
    }

    #[test]
    fn activating_returns_the_focused_action() {
        let mut hud = Hud::default();
        assert_eq!(hud.activate(), HudAction::Recentre);
        hud.step(Direction::Down);
        assert_eq!(hud.activate(), HudAction::ToggleKeyboard);
    }

    #[test]
    fn every_row_explains_itself() {
        // A bare verb is not enough for something you reach for once a month, in a headset.
        for item in Hud::default().items() {
            assert!(!item.label.is_empty());
            assert!(
                item.detail.len() > 10,
                "{} has no useful detail",
                item.label
            );
        }
    }

    #[test]
    fn the_screen_is_the_window_menus_and_no_row_of_the_settings() {
        let mut hud = Hud::default();
        assert!(!hud.screen_offered());
        let rows = hud.items().len();
        hud.offer_screen();
        assert!(hud.screen_offered());
        assert_eq!(hud.items().len(), rows, "no row for it here");
        assert!(hud.items().iter().all(|i| i.action != HudAction::ShowOnScreen));
        hud.withdraw_screen();
        assert!(!hud.screen_offered());
    }

    #[test]
    fn the_recording_row_says_what_choosing_it_will_do() {
        let mut hud = Hud::new(DesktopPanels::ALL);
        let row = |hud: &Hud| hud.items().iter().find(|i| i.action == HudAction::Record).unwrap().label;
        assert_eq!(row(&hud), "Record a video");
        // What is said in the room is in the film, which may be given to others.
        assert!(hud.items().iter().find(|i| i.action == HudAction::Record).unwrap().detail.contains("your microphone"));
        hud.set_recording(true);
        assert_eq!(row(&hud), "Stop recording");
        hud.set_recording(false);
        assert_eq!(row(&hud), "Record a video");
    }

    #[test]
    fn the_pinned_window_rows_say_where_and_how_big() {
        let mut hud = Hud::pinned();
        let rows = |hud: &Hud| -> Vec<&'static str> {
            hud.items()
                .iter()
                .filter(|i| matches!(i.action, HudAction::PipCorner | HudAction::PipSize))
                .map(|i| i.label)
                .collect()
        };
        assert_eq!(rows(&hud), ["Pinned windows: bottom right", "Pinned size: small"]);
        hud.set_pip(2, true);
        assert_eq!(rows(&hud), ["Pinned windows: top left", "Pinned size: large"]);
        // Out of range is the last corner rather than a panic: it is a setting from a file.
        hud.set_pip(9, false);
        assert_eq!(rows(&hud)[0], "Pinned windows: top right");
    }

    #[test]
    fn the_steadiness_row_says_which_is_chosen() {
        let mut hud = Hud::look_and_feel();
        let row = |hud: &Hud| hud.items().iter().find(|i| i.action == HudAction::Steadiness).unwrap().label;
        assert_eq!(row(&hud), "Steadiness: medium");
        for (level, label) in STEADINESS_ROWS.iter().enumerate() {
            hud.set_steadiness(level);
            assert_eq!(row(&hud), *label);
        }
        // Out of range is the strongest rather than a panic: it is a setting from a file.
        hud.set_steadiness(9);
        assert_eq!(row(&hud), "Steadiness: strong");
    }

    #[test]
    fn the_rows_are_in_the_order_they_are_reached_for() {
        // Written down because the order is a decision, not an accident: the things done often
        // and the things done in a hurry are at the top, and the two that end something -- a
        // recalibration, leaving -- are at the bottom where a thumb does not land by mistake.
        let labels: Vec<&str> = Hud::with_calibration(DesktopPanels::ALL, true)
            .items()
            .iter()
            .map(|i| i.label)
            .collect();
        assert_eq!(
            labels,
            vec![
                "Recentre",
                "Keyboard",
                "Controller layout",
                "Take a screenshot",
                "Record a video",
                "Windows",
                // How the room looks and feels, in one card of its own: the look, steadiness,
                // what surrounds you and where pinned windows sit (the owner, 2026-11-19).
                "Look and feel",
                // What more than one app uses of hemera's, beside it.
                "AI",
                // Spatiand's own pages before the desktop's panels: this one is where the
                // launcher's remote tabs come from, and it is reached for more than Bluetooth.
                "Remote computers",
                "Bluetooth",
                "Wi-Fi",
                "Calibrate head tracking",
                "Leave Spatiand",
            ]
        );
    }

    #[test]
    fn the_look_and_feel_card_holds_what_the_main_list_had_as_it_was() {
        // Moved out of the main list in one piece: the same rows, words and actions, so the
        // pages they open and the prefs they change are the ones they always were.
        let mut card = Hud::look_and_feel();
        let rows: Vec<(&str, HudAction)> = card.items().iter().map(|i| (i.label, i.action.clone())).collect();
        assert_eq!(
            rows,
            vec![
                ("Look: as the system", HudAction::Look),
                ("Steadiness: medium", HudAction::Steadiness),
                ("Environment", HudAction::OpenEnvironments),
                ("Pinned windows", HudAction::OpenPinned),
            ]
        );
        card.set_look(2);
        assert_eq!(card.items()[0].label, "Look: dark");
        let main: Vec<HudAction> = Hud::new(DesktopPanels::ALL).items().iter().map(|i| i.action.clone()).collect();
        for gone in [HudAction::Look, HudAction::Steadiness, HudAction::OpenEnvironments, HudAction::OpenPinned] {
            assert!(!main.contains(&gone), "{gone:?} is the card's now");
        }
        for card in [HudAction::OpenLookAndFeel, HudAction::OpenAi] {
            assert_eq!(main.iter().filter(|a| **a == card).count(), 1);
        }
    }

    #[test]
    fn sound_devices_sit_after_the_window_list() {
        let mut hud = Hud::with_calibration(DesktopPanels::ALL, true);
        hud.offer_audio();
        hud.offer_audio();
        let labels: Vec<&str> = hud.items().iter().map(|i| i.label).collect();
        let at = labels.iter().position(|l| *l == "Sound devices").unwrap();
        assert_eq!(labels[at - 1], "Windows");
        assert_eq!(labels[at + 1], "Look and feel");
        assert_eq!(labels.iter().filter(|l| **l == "Sound devices").count(), 1);
    }

    #[test]
    fn stopping_the_room_turning_sits_under_the_calibration_once_offered() {
        // Not there until the glasses have a magnetometer: a row that can only refuse is worse
        // than none.
        assert!(Hud::default().items().iter().all(|i| i.action != HudAction::MeasureCompass));
        for calibrated in [false, true] {
            let mut hud = Hud::with_calibration(DesktopPanels::ALL, calibrated);
            let rows = hud.items().len();
            hud.offer_compass();
            hud.offer_compass();
            assert_eq!(hud.items().len(), rows + 1, "once, however often it is offered");
            let at = hud.items().iter().position(|i| i.action == HudAction::MeasureCompass).unwrap();
            assert_eq!(hud.items()[at].label, "Stop the room turning");
            assert_eq!(hud.items()[at - 1].action, HudAction::Calibrate);
            // Leaving stays where muscle memory has it, and the first two rows as they were.
            assert_eq!(hud.items().last().unwrap().action, HudAction::ReturnToDesktop);
            assert_eq!(hud.items()[0].action, HudAction::Recentre);
        }
    }

    #[test]
    fn a_row_offered_while_the_settings_are_open_leaves_the_cursor_on_its_own() {
        for calibrated in [false, true] {
            for down in 0..Hud::with_calibration(DesktopPanels::ALL, calibrated).items().len() {
                let mut hud = Hud::with_calibration(DesktopPanels::ALL, calibrated);
                hud.select(down);
                let before = hud.activate();
                hud.offer_compass();
                assert_eq!(hud.activate(), before);
            }
        }
    }

    #[test]
    fn calibration_comes_second_until_it_has_been_done() {
        // Until the head is calibrated the world tilts when you look down, and nothing else in
        // this list will fix that -- so it sits where it will be found. Afterwards it is a
        // thing you might need once a year, and choosing it by accident costs the calibration
        // you already had.
        let fresh = Hud::with_calibration(DesktopPanels::ALL, false);
        assert_eq!(fresh.items()[1].label, "Calibrate head tracking");
        assert_eq!(fresh.items().last().unwrap().label, "Leave Spatiand");

        let settled = Hud::with_calibration(DesktopPanels::ALL, true);
        assert_eq!(settled.items()[1].label, "Keyboard");
        // Once, either way -- not moved by being listed twice.
        for hud in [&fresh, &settled] {
            let calibrations = hud
                .items()
                .iter()
                .filter(|i| i.action == HudAction::Calibrate)
                .count();
            assert_eq!(calibrations, 1);
        }
    }

    #[test]
    fn bluetooth_sits_above_wifi() {
        // Both are shelled out to the desktop, and either can be absent. Whichever are present
        // keep their order relative to each other.
        let only_bluetooth = Hud::with_calibration(
            DesktopPanels {
                network: false,
                bluetooth: true,
            },
            true,
        );
        assert!(only_bluetooth
            .items()
            .iter()
            .any(|i| i.label == "Bluetooth"));
        assert!(!only_bluetooth.items().iter().any(|i| i.label == "Wi-Fi"));

        let both = Hud::with_calibration(DesktopPanels::ALL, true);
        let at = |label| both.items().iter().position(|i| i.label == label).unwrap();
        assert!(at("Bluetooth") < at("Wi-Fi"));
    }

    #[test]
    fn a_sound_device_that_goes_leaves_the_highlight_where_it_was() {
        let device = |name: &str, input, current| (name.to_string(), input, current);
        let mut list = Hud::audio();
        list.set_audio(&[device("Deck Speaker", false, true), device("Headphones", false, false), device("Glasses", false, false), device("Glasses", true, false)]);
        list.select(2);
        // The headphones unplugged, and the glasses in use: it is still the glasses' output.
        list.set_audio(&[device("Deck Speaker", false, false), device("Glasses", false, true), device("Glasses", true, false)]);
        assert_eq!(list.activate(), HudAction::ChooseAudio(1));
        // Plugged in again, above it.
        list.set_audio(&[device("Deck Speaker", false, false), device("Headphones", false, false), device("Glasses", false, true), device("Glasses", true, false)]);
        assert_eq!(list.activate(), HudAction::ChooseAudio(2));
        // The one it was on gone: the row that is there now, or the last.
        list.select(3);
        list.set_audio(&[device("Deck Speaker", false, true)]);
        assert_eq!(list.activate(), HudAction::ChooseAudio(0));
    }
}
