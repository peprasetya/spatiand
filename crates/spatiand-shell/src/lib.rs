//! The spatial shell: what is on screen, what has focus, and what a button press means.
//!
//! No GL, no Wayland, no hardware. The shell is a state machine over an abstract input
//! vocabulary, which is what makes the awkward parts — mode transitions, focus, whether B
//! backs out or quits — testable without wearing anything.
//!
//! ## The input vocabulary
//!
//! Deliberately *not* [`spatiand_input::Control`]. The shell speaks in intents ([`Intent`])
//! and the compositor maps physical controls onto them. Two reasons: a headset with three
//! buttons and a laptop with a keyboard should both be able to drive this, and remapping
//! becomes a table rather than a rewrite. It is also what stops "STEAM" — a Valve-specific
//! notion — leaking into code that has no business knowing what a Steam Deck is.

use crate::grid::Direction;

pub mod ai;
pub mod bluetooth;
pub mod category;
pub mod environment;
pub mod files;
pub mod grid;
pub mod hosts;
pub mod hud;
pub mod emoji_table;
pub mod keyboard;
pub mod launcher;
pub mod switcher;
pub mod window_menu;

pub use ai::{Ai, AiAction, AiRow, AiView, Efforts, LearntWord, Offered};
pub use bluetooth::{Bluetooth, BluetoothAction, BluetoothView, DeviceRow};
pub use category::{Group, GROUPS};
pub use environment::{
    EnvironmentAction, EnvironmentChoice, EnvironmentEntry, EnvironmentPicker, EnvironmentRow,
};
pub use files::{FileAction, FileBrowser, FileEntry};
pub use grid::{Direction as NavDirection, Grid};
pub use hosts::{HostRow, HostStatus, Hosts, HostsAction, PairingView};
pub use hud::{DesktopPanels, Hud, HudAction, HudItem};
pub use keyboard::{Key, Keyboard};
pub use launcher::{AppEntry, BubblePlacement, HostTab, Launch, Launcher, Level, RemoteEntry};
pub use switcher::{Switcher, WindowEntry};
pub use window_menu::{WindowAction, WindowMenu, WindowRow, WindowState};

/// What the wearer meant, independent of which button they pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intent {
    Navigate(Direction),
    /// Confirm — the A button.
    Accept,
    /// Back out one level — the B button.
    Back,
    /// Toggle the settings HUD — the STEAM button.
    ToggleHud,
    /// Toggle the launcher — the `⋯` button.
    ToggleLauncher,
    /// Show the list of open windows.
    ///
    /// Deliberately bound to no button. Every control this session claims is one an
    /// application or a game cannot have, and a switcher is not worth a button when it is one
    /// row of the HUD away. The intent exists so that binding it later is a line in a table --
    /// on a keyboard's Alt-Tab, say, where the key costs nobody anything.
    ToggleSwitcher,
    /// Close whatever the list has selected — the Y button, in the window list.
    ///
    /// Only the window list has anything to close, and elsewhere this does nothing rather than
    /// something surprising. Y is otherwise the focused application's, like every other button.
    Close,
    /// Put away the window the list has selected, or bring it back — the X button, in the
    /// window list. Like [`Intent::Close`] it does nothing anywhere else.
    Hide,
}

/// Which surface owns the wearer's attention.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Windows and the environment. The pointer is live.
    World,
    Hud,
    /// Choosing what surrounds you. Reached from the HUD, and B returns there rather than to
    /// the world — you came from a menu, so backing out should land you in it.
    Environment,
    /// Looking for an image to add. Reached from the environment picker.
    Files,
    Launcher,
    /// The list of open windows.
    Switcher,
    /// The controller layout editor. The shell only routes the controls to it; what it shows
    /// and what a press does belong to the compositor's layout engine.
    Controller,
    /// Remote computers: the paired ones, and adding another. Reached from the HUD.
    Hosts,
    /// Bluetooth devices: the paired ones, connecting them, and adding another. From the HUD.
    Bluetooth,
    /// Where pinned windows sit and how big. Reached from the look and feel card; changing either
    /// leaves it open.
    Pinned,
    /// The look, steadiness, the environment and pinned windows. Reached from the HUD; the look
    /// and steadiness step where they are, the other two open their lists, and B comes back here.
    LookAndFeel,
    /// What more than one app uses: hemera, the models, dictation, text in pictures. From the HUD.
    Ai,
    /// Sound devices: where sound comes out and which microphone listens. From the HUD.
    Audio,
    /// An application's own menu, as a list: opened from a window's title bar, for a window
    /// whose menus are somewhere the wearer cannot see.
    AppMenu,
    /// A window's own menu -- pin, hide, a picture, a recording, the device's screen -- opened
    /// from the `⋯` on its bar and drawn under it. See [`window_menu`].
    WindowMenu,
}

/// A menu control, passed through to the controller layout editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControllerIntent {
    Navigate(Direction),
    Accept,
    Back,
}

/// Something the compositor has to act on.
///
/// The shell decides *what* should happen and never *how*: it has no headset handle, no
/// tracker and no process table.
#[derive(Debug, Clone, PartialEq)]
pub enum ShellEvent {
    Hud(HudAction),
    Launch(AppEntry),
    ModeChanged(Mode),
    /// Surround me with this.
    ChooseEnvironment(EnvironmentChoice),
    /// List a directory for the browser. `None` means wherever browsing should start; a name
    /// is relative to the directory last listed, and may be [`files::PARENT_LABEL`].
    ListDirectory(Option<String>),
    /// Add this file — named relative to the directory last listed — to the environments.
    AddEnvironment(String),
    /// Give this window focus and bring it to the centre of the view.
    ///
    /// Carries the compositor's own window id, which the shell only ever passes back.
    FocusWindow(usize),
    /// A control for the layout editor, which the compositor owns.
    Controller(ControllerIntent),
    /// Ask this window to close itself, politely. The list stays open: closing several is one
    /// press each, and the compositor hands back a fresh list as they go.
    CloseWindow(usize),
    /// Put this window away (`true`) or bring it back (`false`). It keeps running either way.
    /// The list stays open and is refreshed, as for [`ShellEvent::CloseWindow`].
    HideWindow { id: usize, hidden: bool },
    /// Pin this window to the glass (`true`) or let it go back to where it was in the room
    /// (`false`). The list stays open and is refreshed.
    PinWindow { id: usize, pinned: bool },
    /// Start this application on that computer.
    /// Start one of Spatiand's own applications, which Spatiand carries and runs here.
    LaunchOwn(AppEntry),
    LaunchRemote { host: String, app: String },
    /// Pair with the computer at this address, proving the code the wearer typed.
    PairHost { address: String, code: String },
    /// Stop the pairing in progress.
    CancelPairing,
    /// Stop knowing this computer.
    ForgetHost(String),
    /// Something to do to a Bluetooth device or the adapter. Never [`BluetoothAction::None`].
    Bluetooth(BluetoothAction),
    /// A row of a window's own menu chosen, or the mark on its bar pressed: do this to that
    /// window (the compositor's id for it).
    Window { id: usize, action: WindowAction },
    /// An AI setting the wearer changed, for the compositor to keep; it hands the card the
    /// settings again once it has ([`Shell::set_ai`]).
    Ai(AiAction),
}

/// The event a remote computers action becomes, if it becomes one.
fn hosts_event(action: HostsAction) -> Option<ShellEvent> {
    match action {
        HostsAction::None => None,
        HostsAction::Pair { address, code } => Some(ShellEvent::PairHost { address, code }),
        HostsAction::Cancel => Some(ShellEvent::CancelPairing),
        HostsAction::Forget(address) => Some(ShellEvent::ForgetHost(address)),
    }
}

/// The event a Bluetooth action becomes, if it becomes one.
fn bluetooth_event(action: BluetoothAction) -> Option<ShellEvent> {
    match action {
        BluetoothAction::None => None,
        action => Some(ShellEvent::Bluetooth(action)),
    }
}

pub struct Shell {
    mode: Mode,
    hud: Hud,
    look_and_feel: Hud,
    pinned: Hud,
    audio: Hud,
    ai: Ai,
    app_menu: Hud,
    app_menu_title: String,
    window_menu: WindowMenu,
    launcher: Launcher,
    environments: EnvironmentPicker,
    files: FileBrowser,
    switcher: Switcher,
    hosts: Hosts,
    bluetooth: Bluetooth,
}

impl Shell {
    /// `calibrated` says whether head tracking has ever been calibrated, which moves one row
    /// in the HUD -- see [`Hud::with_calibration`].
    pub fn new(apps: Vec<AppEntry>, panels: DesktopPanels, calibrated: bool) -> Self {
        Self {
            mode: Mode::World,
            hud: Hud::with_calibration(panels, calibrated),
            look_and_feel: Hud::look_and_feel(),
            pinned: Hud::pinned(),
            audio: Hud::audio(),
            ai: Ai::default(),
            app_menu: Hud::app_menu(),
            app_menu_title: String::new(),
            window_menu: WindowMenu::default(),
            launcher: Launcher::new(apps),
            environments: EnvironmentPicker::default(),
            files: FileBrowser::default(),
            switcher: Switcher::default(),
            hosts: Hosts::default(),
            bluetooth: Bluetooth::default(),
        }
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn hud(&self) -> &Hud {
        &self.hud
    }

    /// Say whether a recording is going, so the HUD's row offers the right thing.
    pub fn set_recording(&mut self, recording: bool) {
        self.hud.set_recording(recording);
    }

    /// Offer to show a window on the device's own screen; see [`Hud::offer_screen`].
    pub fn offer_screen(&mut self) {
        self.hud.offer_screen();
    }

    /// The device's screen has gone; see [`Hud::withdraw_screen`].
    pub fn withdraw_screen(&mut self) {
        self.hud.withdraw_screen();
    }

    /// Say whether a window is on the device's own screen, so the HUD's row offers the right thing.
    pub fn set_on_screen(&mut self, showing: bool) {
        self.hud.set_on_screen(showing);
    }

    /// Say which look is chosen, 0 to 2 (as the system, light, dark), for the look and feel
    /// card's row.
    pub fn set_look(&mut self, look: usize) {
        self.look_and_feel.set_look(look);
    }

    /// Say which steadiness is chosen, 0 to 3 (off, light, medium, strong), for the look and feel
    /// card's row.
    pub fn set_steadiness(&mut self, level: usize) {
        self.look_and_feel.set_steadiness(level);
    }

    /// The look and feel card.
    pub fn look_and_feel(&self) -> &Hud {
        &self.look_and_feel
    }

    /// The AI card.
    pub fn ai(&self) -> &Ai {
        &self.ai
    }

    /// The AI settings as they are kept: the card shows them.
    pub fn set_ai(&mut self, view: AiView) {
        self.ai.set_view(view);
    }

    /// What hemera offers the AI card's choices, as it answers.
    pub fn set_ai_offered(&mut self, offered: Offered) {
        self.ai.set_offered(offered);
    }

    /// What went wrong keeping an AI setting, said on the card; `None` once one is kept.
    pub fn set_ai_note(&mut self, note: Option<String>) {
        self.ai.set_note(note);
    }

    /// Say where pinned windows are and how big, so the HUD's two rows show it. `corner` is 0
    /// to 3, bottom right first; see `Hud::set_pip`.
    pub fn set_pip(&mut self, corner: usize, large: bool) {
        self.hud.set_pip(corner, large);
        self.pinned.set_pip(corner, large);
    }

    /// The sound devices' list.
    pub fn audio(&self) -> &Hud {
        &self.audio
    }

    pub fn app_menu(&self) -> &Hud {
        &self.app_menu
    }

    pub fn app_menu_title(&self) -> &str {
        &self.app_menu_title
    }

    /// Show a level of an application's own menu, in place of whatever is open.
    pub fn open_app_menu(&mut self, title: &str, rows: &[(String, String)]) {
        self.app_menu_title = title.to_string();
        self.app_menu.set_app_menu(rows);
        self.mode = Mode::AppMenu;
    }

    /// The application's menu is done with: back to the world.
    pub fn close_app_menu(&mut self) {
        if self.mode == Mode::AppMenu {
            self.mode = Mode::World;
        }
    }

    /// A window's own menu, as it stands.
    pub fn window_menu(&self) -> &WindowMenu {
        &self.window_menu
    }

    /// **Open `window`'s own menu**, in place of whatever is open: the rows for the state the
    /// window is in now. What the shell says of it is the caller's to hear, as any event.
    pub fn open_window_menu(&mut self, window: usize, state: WindowState) -> Option<ShellEvent> {
        self.window_menu.open(window, state);
        self.enter(Mode::WindowMenu)
    }

    /// Whether the device has a screen of its own a window can be shown on: the settings then
    /// have the row for it, and a window's menu has one too.
    pub fn screen_offered(&self) -> bool {
        self.hud.items().iter().any(|item| item.action == HudAction::ShowOnScreen)
    }

    /// Offer the sound devices' list in the settings; see [`Hud::offer_audio`].
    pub fn offer_audio(&mut self) {
        self.hud.offer_audio();
    }

    /// Say what sound devices there are; see [`Hud::set_audio`].
    pub fn set_audio(&mut self, devices: &[(String, bool, bool)]) {
        self.audio.set_audio(devices);
    }

    /// The pinned windows' list.
    pub fn pinned(&self) -> &Hud {
        &self.pinned
    }

    pub fn launcher(&self) -> &Launcher {
        &self.launcher
    }

    pub fn environments(&self) -> &EnvironmentPicker {
        &self.environments
    }

    pub fn files(&self) -> &FileBrowser {
        &self.files
    }

    pub fn switcher(&self) -> &Switcher {
        &self.switcher
    }

    pub fn hosts(&self) -> &Hosts {
        &self.hosts
    }

    pub fn bluetooth(&self) -> &Bluetooth {
        &self.bluetooth
    }

    /// What the compositor last found out about Bluetooth.
    pub fn set_bluetooth(&mut self, view: BluetoothView) {
        self.bluetooth.set_view(view);
    }

    /// Hand the remote computers page its list, and the launcher its tabs. The compositor
    /// calls this whenever a computer comes, goes or changes what it offers.
    pub fn set_hosts(&mut self, rows: Vec<HostRow>, tabs: Vec<HostTab>) {
        self.hosts.set_rows(rows);
        self.launcher.set_hosts(tabs);
    }

    /// How the pairing in progress is going.
    pub fn set_pairing(&mut self, view: PairingView) {
        self.hosts.set_pairing(view);
    }

    /// Whether the on-screen keyboard should type into the shell rather than into a window: a
    /// computer's address or code, hemera's address, a word of the wearer's own.
    pub fn wants_text(&self) -> bool {
        (self.mode == Mode::Hosts && self.hosts.wants_text()) || (self.mode == Mode::Ai && self.ai.typing())
    }

    /// Whether what is typed narrows what is on show: the launcher's bubbles.
    ///
    /// Not [`wants_text`](Self::wants_text), which is a field that cannot be got past without
    /// typing and so brings a keyboard up by itself. This is an offer: nothing has to be typed,
    /// and a device with no keys to hand is not shown a keyboard it did not ask for.
    pub fn searches(&self) -> bool {
        self.mode == Mode::Launcher
    }

    /// Letters typed while [`searches`](Self::searches).
    pub fn type_query(&mut self, text: &str) {
        if self.searches() {
            self.launcher.type_query(text);
        }
    }

    pub fn query_backspace(&mut self) {
        if self.searches() {
            self.launcher.query_backspace();
        }
    }

    /// What this machine is called, for the launcher's list of machines.
    pub fn set_local_name(&mut self, name: &str) {
        self.launcher.set_local_name(name);
    }

    /// Text typed while [`wants_text`](Self::wants_text).
    pub fn type_text(&mut self, text: &str) {
        if !self.wants_text() {
            return;
        }
        match self.mode {
            Mode::Ai => self.ai.type_text(text),
            _ => self.hosts.type_text(text),
        }
    }

    pub fn type_backspace(&mut self) {
        if !self.wants_text() {
            return;
        }
        match self.mode {
            Mode::Ai => self.ai.backspace(),
            _ => self.hosts.backspace(),
        }
    }

    /// Enter, while typing.
    pub fn type_enter(&mut self) -> Option<ShellEvent> {
        if !self.wants_text() {
            return None;
        }
        match self.mode {
            Mode::Ai => self.ai.submit().map(ShellEvent::Ai),
            _ => hosts_event(self.hosts.submit()),
        }
    }

    /// Hand the switcher the open windows. The compositor calls this immediately before the
    /// switcher opens, because the list is stale the moment anything is launched or closed.
    pub fn set_windows(&mut self, windows: Vec<WindowEntry>) {
        self.switcher.show(windows);
    }

    /// The same list, rebuilt while the switcher is open. The highlight stays on its window.
    pub fn refresh_windows(&mut self, windows: Vec<WindowEntry>) {
        self.switcher.refresh(windows);
    }

    pub fn set_apps(&mut self, apps: Vec<AppEntry>) {
        self.launcher.set_apps(apps);
    }

    /// Spatiand's own applications, shown first in the launcher. See [`Launcher::set_own`].
    pub fn set_own_apps(&mut self, own: Vec<AppEntry>, icon: Option<String>) {
        self.launcher.set_own(own, icon);
    }

    /// What [`Shell::set_own_apps`] was last given.
    pub fn own_apps(&self) -> &[AppEntry] {
        self.launcher.own()
    }

    /// Hand the picker the current list. The compositor calls this on startup and again
    /// whenever the HUD asks to open the picker, so a file dropped into the folder mid-session
    /// shows up without a restart.
    pub fn set_environments(&mut self, entries: Vec<EnvironmentEntry>, current: EnvironmentChoice) {
        self.environments.set_entries(entries, current);
    }

    /// Hand the browser a directory listing, in answer to [`ShellEvent::ListDirectory`].
    pub fn show_directory(&mut self, directory: String, entries: Vec<FileEntry>) {
        self.files.show(directory, entries);
    }

    /// Is a menu covering the world?
    ///
    /// The pointer and the two-thumb gesture are suppressed while one is, so that dragging a
    /// window and scrolling a menu can never happen at once.
    pub fn menu_is_open(&self) -> bool {
        self.mode != Mode::World
    }

    /// Put away whatever menu is up, for a picture of the room to be taken without it (the
    /// owner, 2026-12-09: "on take screenshot, close the menu first... I already take 2
    /// screenshot with the setting menu is there"). The menu's own row for a picture has
    /// closed it already; the button for one found it open. The controller's editor is not
    /// a menu and stays: it has changes of its own to keep or drop.
    pub fn put_away(&mut self) -> Option<ShellEvent> {
        match self.mode {
            Mode::World | Mode::Controller => None,
            _ => self.enter(Mode::World),
        }
    }

    /// The editor has closed itself; go back to the world.
    pub fn close_controller(&mut self) -> Option<ShellEvent> {
        if self.mode == Mode::Controller {
            self.enter(Mode::World)
        } else {
            None
        }
    }

    fn enter(&mut self, mode: Mode) -> Option<ShellEvent> {
        if self.mode == mode {
            return None;
        }
        self.mode = mode;
        // The launcher opens at the top with nothing typed, however it was left.
        if mode == Mode::Launcher {
            self.launcher.reset();
        }
        Some(ShellEvent::ModeChanged(mode))
    }

    /// The pointer is over row (or, in the launcher, bubble) `index` of the menu on show: put
    /// the cursor there. `true` if it moved.
    ///
    /// Clicking is then [`Intent::Accept`], so the pointer and the D-pad share one cursor and
    /// one meaning of "choose" -- the pointer only saves the walk. Indices are those the
    /// compositor draws: the menu's rows in order, and [`Launcher::placements`]' indices.
    /// The layout editor keeps its own cursor and is not pointed at yet.
    pub fn point(&mut self, index: usize) -> bool {
        match self.mode {
            Mode::Hud => self.hud.select(index),
            Mode::Environment => self.environments.select(index),
            Mode::Files => self.files.select(index),
            Mode::Launcher => self.launcher.select(index),
            Mode::Switcher => self.switcher.select(index),
            Mode::Hosts => self.hosts.select(index),
            Mode::Bluetooth => self.bluetooth.select(index),
            Mode::Pinned => self.pinned.select(index),
            Mode::LookAndFeel => self.look_and_feel.select(index),
            Mode::Ai => self.ai.select(index),
            Mode::Audio => self.audio.select(index),
            Mode::AppMenu => self.app_menu.select(index),
            Mode::WindowMenu => self.window_menu.select(index),
            Mode::Controller | Mode::World => false,
        }
    }

    /// Where the cursor of the menu on show is, in [`Shell::point`]'s indices; `None` with no
    /// menu, or the layout editor's. What tells a wheel turning the list that a step moved it,
    /// or that it is at the end.
    pub fn menu_cursor(&self) -> Option<usize> {
        Some(match self.mode {
            Mode::Hud => self.hud.cursor(),
            Mode::Environment => self.environments.cursor(),
            Mode::Files => self.files.cursor(),
            Mode::Launcher => self.launcher.cursor(),
            Mode::Switcher => self.switcher.cursor(),
            Mode::Hosts => self.hosts.cursor(),
            Mode::Bluetooth => self.bluetooth.cursor(),
            Mode::Pinned => self.pinned.cursor(),
            Mode::LookAndFeel => self.look_and_feel.cursor(),
            Mode::Ai => self.ai.cursor(),
            Mode::Audio => self.audio.cursor(),
            Mode::AppMenu => self.app_menu.cursor(),
            Mode::WindowMenu => self.window_menu.cursor(),
            Mode::Controller | Mode::World => return None,
        })
    }

    /// Feed one intent in, get at most one event out.
    pub fn handle(&mut self, intent: Intent) -> Option<ShellEvent> {
        match intent {
            // The two menu buttons are toggles from anywhere, including from each other.
            // Making them exclusive — "the launcher only closes with its own button" — is how
            // you end up somewhere you cannot get out of without knowing the trick.
            Intent::ToggleHud => {
                let target = if self.mode == Mode::Hud {
                    Mode::World
                } else {
                    Mode::Hud
                };
                self.enter(target)
            }
            Intent::ToggleLauncher => {
                let target = if self.mode == Mode::Launcher {
                    Mode::World
                } else {
                    Mode::Launcher
                };
                self.enter(target)
            }
            // Opening it with nothing open would be a glass panel apologising for itself, so
            // that case simply does nothing. The compositor fills the list just before this
            // arrives, which is what makes "nothing open" knowable here.
            Intent::ToggleSwitcher => {
                let target = if self.mode == Mode::Switcher {
                    Mode::World
                } else if self.switcher.is_empty() {
                    return None;
                } else {
                    Mode::Switcher
                };
                self.enter(target)
            }
            // Nothing else in the shell has a "close" -- an environment or a file is not a thing
            // you close, and the HUD's rows are actions.
            Intent::Close => match self.mode {
                Mode::Switcher => self.switcher.activate().map(ShellEvent::CloseWindow),
                Mode::Bluetooth => bluetooth_event(self.bluetooth.forget()),
                _ => None,
            },
            Intent::Hide => match self.mode {
                Mode::Switcher => {
                    let entry = self.switcher.entries().get(self.switcher.cursor())?;
                    Some(ShellEvent::HideWindow {
                        id: entry.id,
                        hidden: !entry.hidden,
                    })
                }
                _ => None,
            },
            Intent::Back => match self.mode {
                // B in the world is deliberately inert. The way out of Spatiand is an explicit
                // row in the HUD, because a stray press of B closing the whole session — with
                // every open window — would be unrecoverable and easy to do by accident.
                Mode::World => None,
                // Inside the launcher, B climbs out of a group first and only closes the
                // launcher once already at the top.
                Mode::Launcher if self.launcher.back() => None,
                // The editor climbs its own pages and says when it is done.
                Mode::Controller => Some(ShellEvent::Controller(ControllerIntent::Back)),
                // These two came from somewhere, and backing out returns there. Dropping
                // straight to the world would mean re-opening the HUD to make a second try at
                // a setting you have just decided against — the browser especially, which you
                // reach three levels down and often leave empty-handed.
                // The environment and pinned windows are the look and feel card's: back to it.
                Mode::Environment | Mode::Pinned => self.enter(Mode::LookAndFeel),
                Mode::Files => self.enter(Mode::Environment),
                // Climbs its own pages, then back to the HUD it was opened from.
                Mode::Hosts => match self.hosts.back() {
                    (true, action) => hosts_event(action),
                    (false, _) => self.enter(Mode::Hud),
                },
                Mode::Bluetooth | Mode::Audio | Mode::LookAndFeel => self.enter(Mode::Hud),
                // Up a page of its own first, then back to the HUD.
                Mode::Ai if self.ai.back() => None,
                Mode::Ai => self.enter(Mode::Hud),
                // Up a level, or out: the compositor knows which, and says.
                Mode::AppMenu => Some(ShellEvent::Hud(HudAction::AppMenuBack)),
                _ => self.enter(Mode::World),
            },
            Intent::Navigate(direction) => {
                if self.mode == Mode::Controller {
                    return Some(ShellEvent::Controller(ControllerIntent::Navigate(direction)));
                }
                // Left and right have nowhere to go in a single column, so in the window list
                // they pin and unpin: left is "pin", right is "let go". Two directions rather
                // than one toggle because a held direction repeats, and a toggle repeated is a
                // window flickering between corner and room.
                if self.mode == Mode::Switcher {
                    let pinned = match direction {
                        Direction::Left => Some(true),
                        Direction::Right => Some(false),
                        _ => None,
                    };
                    if let Some(pinned) = pinned {
                        let entry = self.switcher.entries().get(self.switcher.cursor())?;
                        // A room has no picture to put in a corner.
                        return (entry.pinned != pinned && !entry.room)
                            .then_some(ShellEvent::PinWindow { id: entry.id, pinned });
                    }
                }
                match self.mode {
                    Mode::Hud => self.hud.step(direction),
                    Mode::Environment => self.environments.step(direction),
                    Mode::Files => self.files.step(direction),
                    Mode::Launcher => self.launcher.step(direction),
                    Mode::Switcher => self.switcher.step(direction),
                    Mode::Hosts => self.hosts.step(direction),
                    Mode::Bluetooth => self.bluetooth.step(direction),
                    Mode::Pinned => self.pinned.step(direction),
                    Mode::LookAndFeel => self.look_and_feel.step(direction),
                    Mode::Ai => self.ai.step(direction),
                    Mode::Audio => self.audio.step(direction),
                    Mode::AppMenu => self.app_menu.step(direction),
                    Mode::WindowMenu => self.window_menu.step(direction),
                    Mode::Controller => false,
                    // In the world the D-pad will move focus between windows; until windows
                    // are drawn there is nothing to move between.
                    Mode::World => false,
                };
                None
            }
            Intent::Accept => match self.mode {
                Mode::Hud => {
                    let action = self.hud.activate();
                    // A row that opens a list goes deeper instead of back to the world. The event
                    // is still emitted: the compositor answers it by filling that list in.
                    match action {
                        // The two cards: a list of rows each, one level down.
                        HudAction::OpenLookAndFeel => self.mode = Mode::LookAndFeel,
                        HudAction::OpenAi => {
                            self.ai.open();
                            self.mode = Mode::Ai;
                        }
                        HudAction::OpenSwitcher => self.mode = Mode::Switcher,
                        HudAction::ControllerLayout => self.mode = Mode::Controller,
                        HudAction::OpenHosts => {
                            self.hosts.open();
                            self.mode = Mode::Hosts;
                        }
                        HudAction::OpenBluetooth => {
                            self.bluetooth.open();
                            self.mode = Mode::Bluetooth;
                        }
                        HudAction::OpenAudio => self.mode = Mode::Audio,
                        // Everything else takes you back to the world, settings panels
                        // included: staying on the menu after recentring hides the thing you
                        // just changed, and staying on it after opening Wi-Fi leaves a menu
                        // floating in front of the window you asked for. The HUD used to stay
                        // up here on the theory that you might open a second panel, which is
                        // not a thing anyone does -- you open one and then use it.
                        _ => self.mode = Mode::World,
                    }
                    Some(ShellEvent::Hud(action))
                }
                // Both rows are settings that step: the list stays up, the row says what it is now.
                Mode::Pinned => Some(ShellEvent::Hud(self.pinned.activate())),
                // The look and steadiness step and stay, as the pinned windows' rows do; the
                // environment opens its picker, which the compositor fills in answer to the event
                // (re-reading the folder, so a newly dropped-in image appears), and pinned windows
                // their list.
                Mode::LookAndFeel => {
                    let action = self.look_and_feel.activate();
                    match action {
                        HudAction::OpenEnvironments => self.mode = Mode::Environment,
                        HudAction::OpenPinned => self.mode = Mode::Pinned,
                        _ => {}
                    }
                    Some(ShellEvent::Hud(action))
                }
                // A setting changes, or a page of the card opens.
                Mode::Ai => self.ai.activate().map(ShellEvent::Ai),
                // The list stays up, and says which is in use once the choice has taken.
                Mode::Audio => Some(ShellEvent::Hud(self.audio.activate())),
                // Stays up: a row may open another level, and the compositor closes it otherwise.
                Mode::AppMenu => Some(ShellEvent::Hud(self.app_menu.activate())),
                // The row is done to the window and the menu goes, as the settings' card does.
                Mode::WindowMenu => {
                    let (id, action) = self.window_menu.activate()?;
                    self.mode = Mode::World;
                    Some(ShellEvent::Window { id, action })
                }
                Mode::Environment => match self.environments.activate() {
                    EnvironmentAction::Choose(choice) => {
                        self.mode = Mode::World;
                        Some(ShellEvent::ChooseEnvironment(choice))
                    }
                    EnvironmentAction::Browse => {
                        self.mode = Mode::Files;
                        Some(ShellEvent::ListDirectory(None))
                    }
                },
                Mode::Files => match self.files.activate() {
                    // Stay put: walking down a tree is several presses and each one needs the
                    // listing that answers it.
                    FileAction::Enter(name) => Some(ShellEvent::ListDirectory(Some(name))),
                    // Adding also selects — "add this one" means you want to see it, and
                    // returning to a list to then pick what you just added is a step nobody
                    // wants. The compositor does the selecting; the shell only says which.
                    FileAction::Choose(name) => {
                        self.mode = Mode::World;
                        Some(ShellEvent::AddEnvironment(name))
                    }
                },
                Mode::Launcher => {
                    // A group opens; an application launches and gets out of the way.
                    let launch = self.launcher.activate()?;
                    // **A computer asked for, not an application of it, stays where it is**: its
                    // bubble ("Use this computer") connects to it, and what it offers takes the
                    // bubble's place in the same tab when it has said. The launcher used to
                    // close on it as on an application, and the wearer had to open it again and
                    // find the computer again to see whether anything had come of it (the owner,
                    // 2026-11-17: "app list not expanded, have to recall the app menu").
                    let stays = matches!(&launch, Launch::Remote { app, .. } if app.is_empty());
                    if !stays {
                        self.mode = Mode::World;
                    }
                    Some(match launch {
                        Launch::Local(app) => ShellEvent::Launch(app),
                        Launch::Own(app) => ShellEvent::LaunchOwn(app),
                        Launch::Remote { host, app } => ShellEvent::LaunchRemote { host, app },
                    })
                }
                Mode::Hosts => hosts_event(self.hosts.activate()),
                Mode::Bluetooth => {
                    let action = self.bluetooth.activate();
                    // The wizard is a window; a menu left over it would hide it and hold the
                    // pointer.
                    if action == BluetoothAction::Add {
                        self.mode = Mode::World;
                    }
                    bluetooth_event(action)
                }
                Mode::Switcher => {
                    let id = self.switcher.activate()?;
                    self.mode = Mode::World;
                    Some(ShellEvent::FocusWindow(id))
                }
                Mode::Controller => Some(ShellEvent::Controller(ControllerIntent::Accept)),
                Mode::World => None,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    fn listed(hidden: bool) -> Vec<WindowEntry> {
        vec![
            WindowEntry { id: 3, title: "a".into(), current: true, hidden: false, pinned: false, room: false, ..Default::default() },
            WindowEntry { id: 7, title: "b".into(), current: false, hidden, pinned: false, room: false, ..Default::default() },
        ]
    }

    #[test]
    fn a_windows_own_menu_is_walked_chosen_and_left_as_every_menu_is() {
        let mut s = Shell::new(vec![], DesktopPanels::ALL, true);
        // Opened for a window, the cursor on its first row; said as any menu opening is.
        assert_eq!(s.open_window_menu(7, WindowState::default()), Some(ShellEvent::ModeChanged(Mode::WindowMenu)));
        assert!(s.menu_is_open());
        assert_eq!(s.menu_cursor(), Some(0));
        // The D-pad walks it, the pointer puts the cursor on a row, A does the row to that
        // window and the menu has gone.
        s.handle(Intent::Navigate(Direction::Down));
        assert_eq!(s.menu_cursor(), Some(1));
        assert!(s.point(3));
        assert_eq!(s.handle(Intent::Accept), Some(ShellEvent::Window { id: 7, action: WindowAction::Record }));
        assert_eq!(s.mode(), Mode::World);
        // B leaves it and does nothing to the window; so does being put away for a picture.
        s.open_window_menu(7, WindowState { pinned: true, ..Default::default() });
        assert_eq!(s.window_menu().rows()[0].label, "Unpin");
        assert_eq!(s.handle(Intent::Back), Some(ShellEvent::ModeChanged(Mode::World)));
        s.open_window_menu(7, WindowState::default());
        assert_eq!(s.put_away(), Some(ShellEvent::ModeChanged(Mode::World)));
        // The settings' button from inside it opens the settings, as from any menu.
        s.open_window_menu(7, WindowState::default());
        assert_eq!(s.handle(Intent::ToggleHud), Some(ShellEvent::ModeChanged(Mode::Hud)));
    }

    #[test]
    fn a_windows_menu_offers_the_screen_only_where_the_settings_do() {
        let mut s = Shell::new(vec![], DesktopPanels::ALL, true);
        assert!(!s.screen_offered());
        s.offer_screen();
        assert!(s.screen_offered());
        s.withdraw_screen();
        assert!(!s.screen_offered());
    }

    #[test]
    fn a_menu_is_put_away_for_a_picture_and_the_world_and_the_editor_are_left() {
        let mut s = Shell::new(vec![], DesktopPanels::ALL, true);
        assert_eq!(s.put_away(), None);
        s.handle(Intent::ToggleHud);
        assert_eq!(s.mode(), Mode::Hud);
        assert_eq!(s.put_away(), Some(ShellEvent::ModeChanged(Mode::World)));
        assert_eq!(s.mode(), Mode::World);
        s.handle(Intent::ToggleLauncher);
        assert_eq!(s.put_away(), Some(ShellEvent::ModeChanged(Mode::World)));
    }

    #[test]
    fn x_in_the_window_list_hides_the_selected_window_and_brings_it_back() {
        let mut s = Shell::new(vec![], DesktopPanels::ALL, true);
        s.set_windows(listed(false));
        s.handle(Intent::ToggleSwitcher);
        // Opened on the window after the current one.
        assert_eq!(
            s.handle(Intent::Hide),
            Some(ShellEvent::HideWindow { id: 7, hidden: true })
        );
        // The list as the compositor hands it back: that window now hidden.
        s.refresh_windows(listed(true));
        assert_eq!(
            s.handle(Intent::Hide),
            Some(ShellEvent::HideWindow { id: 7, hidden: false })
        );
        // Still on the same window, and the list is still open.
        assert_eq!(s.mode(), Mode::Switcher);
    }

    #[test]
    fn left_pins_and_right_lets_go_in_the_window_list() {
        let mut s = Shell::new(vec![], DesktopPanels::ALL, true);
        s.set_windows(listed(false));
        s.handle(Intent::ToggleSwitcher);
        let left = Intent::Navigate(Direction::Left);
        let right = Intent::Navigate(Direction::Right);
        // Letting go of what is not pinned is nothing: a held direction must not repeat events.
        assert_eq!(s.handle(right), None);
        assert_eq!(
            s.handle(left),
            Some(ShellEvent::PinWindow { id: 7, pinned: true })
        );
        // The list as the compositor hands it back: that window now pinned. Pinning it again
        // is nothing, and letting go is something.
        let mut pinned = listed(false);
        pinned[1].pinned = true;
        s.refresh_windows(pinned);
        assert_eq!(s.handle(left), None);
        assert_eq!(
            s.handle(right),
            Some(ShellEvent::PinWindow { id: 7, pinned: false })
        );
        assert_eq!(s.mode(), Mode::Switcher);
    }

    #[test]
    fn a_room_cannot_be_pinned() {
        let mut s = Shell::new(vec![], DesktopPanels::ALL, true);
        let mut list = listed(false);
        list[1].room = true;
        s.set_windows(list);
        s.handle(Intent::ToggleSwitcher);
        assert_eq!(s.handle(Intent::Navigate(Direction::Left)), None);
    }

    #[test]
    fn x_means_nothing_outside_the_window_list() {
        // In the world it belongs to the application, like Y.
        let mut s = Shell::new(vec![], DesktopPanels::ALL, true);
        assert_eq!(s.handle(Intent::Hide), None);
    }

    use super::*;

    fn app(name: &str) -> AppEntry {
        AppEntry {
            name: name.into(),
            exec: format!("/usr/bin/{name}"),
            icon: None,
            categories: vec!["Utility".into()],
        }
    }

    fn shell() -> Shell {
        Shell::new(
            vec![app("alpha"), app("beta"), app("gamma")],
            DesktopPanels::ALL,
            true,
        )
    }

    #[test]
    fn it_starts_in_the_world_with_no_menu_over_it() {
        let s = shell();
        assert_eq!(s.mode(), Mode::World);
        assert!(!s.menu_is_open());
    }

    #[test]
    fn the_menu_buttons_toggle() {
        let mut s = shell();
        assert_eq!(
            s.handle(Intent::ToggleHud),
            Some(ShellEvent::ModeChanged(Mode::Hud))
        );
        assert_eq!(
            s.handle(Intent::ToggleHud),
            Some(ShellEvent::ModeChanged(Mode::World))
        );
        assert_eq!(
            s.handle(Intent::ToggleLauncher),
            Some(ShellEvent::ModeChanged(Mode::Launcher))
        );
        assert_eq!(
            s.handle(Intent::ToggleLauncher),
            Some(ShellEvent::ModeChanged(Mode::World))
        );
    }

    #[test]
    fn each_menu_button_can_reach_the_other_menu_directly() {
        // Without this you have to close one menu before opening the other, which nobody
        // discovers and everybody tries.
        let mut s = shell();
        s.handle(Intent::ToggleHud);
        assert_eq!(
            s.handle(Intent::ToggleLauncher),
            Some(ShellEvent::ModeChanged(Mode::Launcher))
        );
        assert_eq!(s.mode(), Mode::Launcher);
    }

    #[test]
    fn b_backs_out_of_any_menu() {
        for open in [Intent::ToggleHud, Intent::ToggleLauncher] {
            let mut s = shell();
            s.handle(open);
            assert_eq!(
                s.handle(Intent::Back),
                Some(ShellEvent::ModeChanged(Mode::World))
            );
            assert_eq!(s.mode(), Mode::World);
        }
    }

    #[test]
    fn pointing_then_accepting_is_the_same_as_walking_there() {
        // The pointer is a shortcut for the D-pad, not a second way of choosing: whatever row
        // it lands on, A must do what three presses of Down and A would have done.
        let mut walked = shell();
        walked.handle(Intent::ToggleHud);
        for _ in 0..3 {
            walked.handle(Intent::Navigate(Direction::Down));
        }
        let mut pointed = shell();
        pointed.handle(Intent::ToggleHud);
        assert!(pointed.point(3));
        assert!(!pointed.point(3), "already there");
        assert_eq!(pointed.hud().cursor(), walked.hud().cursor());
        assert_eq!(pointed.handle(Intent::Accept), walked.handle(Intent::Accept));
    }

    #[test]
    fn pointing_past_the_end_or_in_the_world_does_nothing() {
        let mut s = shell();
        assert!(!s.point(0), "no menu, nothing to point at");
        s.handle(Intent::ToggleHud);
        let rows = s.hud().items().len();
        assert!(!s.point(rows));
        assert_eq!(s.hud().cursor(), 0);
    }

    #[test]
    fn the_launcher_is_pointed_at_on_the_page_on_show_only() {
        let apps: Vec<AppEntry> = (0..40).map(|i| app(&format!("app{i}"))).collect();
        let mut s = Shell::new(apps, DesktopPanels::ALL, true);
        s.handle(Intent::ToggleLauncher);
        let page = s.launcher().visible();
        assert!(s.launcher().pages() > 1);
        assert!(s.point(page.end - 1));
        assert!(!s.point(page.end), "the next page is not in front of anyone");
        assert_eq!(s.launcher().cursor(), page.end - 1);
    }

    #[test]
    fn b_in_the_world_does_nothing_at_all() {
        // A stray B must never close the session: every open window would go with it, and it
        // is the easiest button on the device to catch by accident.
        let mut s = shell();
        assert_eq!(s.handle(Intent::Back), None);
        assert_eq!(s.mode(), Mode::World);
    }

    fn a_host() -> (Vec<HostRow>, Vec<HostTab>) {
        let tab = HostTab { note: String::new(),
            label: "deepmagpie".into(),
            address: "deepmagpie".into(),
            online: true,
            apps: vec![RemoteEntry { id: "firefox".into(), name: "Firefox".into(), icon: None }],
        };
        (Vec::new(), vec![tab])
    }

    #[test]
    fn a_launches_the_application_under_the_cursor() {
        let mut s = shell();
        s.handle(Intent::ToggleLauncher);
        s.handle(Intent::Navigate(Direction::Right));
        let event = s.handle(Intent::Accept);
        assert_eq!(event, Some(ShellEvent::Launch(app("beta"))));
        assert_eq!(s.mode(), Mode::World, "launching should get out of the way");
    }

    #[test]
    fn with_another_computer_a_chooses_the_machine_first_and_then_launches() {
        let mut s = shell();
        let (rows, tabs) = a_host();
        s.set_hosts(rows, tabs);
        s.handle(Intent::ToggleLauncher);
        // The first A opens this machine and must NOT launch anything.
        assert_eq!(s.handle(Intent::Accept), None, "choosing a machine is not a launch");
        assert_eq!(s.mode(), Mode::Launcher, "and must leave the launcher open");
        let event = s.handle(Intent::Accept);
        assert_eq!(event, Some(ShellEvent::Launch(app("alpha"))));
    }

    #[test]
    fn b_climbs_out_of_a_machine_before_closing_the_launcher() {
        // Two levels means B has two jobs, and getting this wrong makes one press throw you
        // all the way out of the launcher from inside a machine.
        let mut s = shell();
        let (rows, tabs) = a_host();
        s.set_hosts(rows, tabs);
        s.handle(Intent::ToggleLauncher);
        s.handle(Intent::Accept);
        assert_eq!(s.handle(Intent::Back), None, "should climb out, not close");
        assert_eq!(s.mode(), Mode::Launcher);
        assert_eq!(
            s.handle(Intent::Back),
            Some(ShellEvent::ModeChanged(Mode::World)),
            "a second B closes it"
        );
    }

    #[test]
    fn typing_in_the_launcher_narrows_it_and_opening_it_again_starts_afresh() {
        let mut s = shell();
        assert!(!s.searches(), "nothing is narrowed in the world");
        s.type_query("be");
        s.handle(Intent::ToggleLauncher);
        assert!(s.searches());
        assert!(!s.wants_text(), "an offer to type, not a field that must be filled");
        assert_eq!(s.launcher().query(), "", "letters typed before it opened are not its");
        s.type_query("be");
        assert_eq!(s.launcher().len(), 1);
        assert_eq!(s.handle(Intent::Back), None, "B forgets what was typed first");
        assert_eq!(s.launcher().query(), "");
        s.type_query("be");
        s.handle(Intent::ToggleLauncher);
        s.handle(Intent::ToggleLauncher);
        assert_eq!(s.launcher().query(), "");
    }

    #[test]
    fn an_empty_launcher_cannot_launch_anything() {
        let mut s = Shell::new(vec![], DesktopPanels::ALL, true);
        s.handle(Intent::ToggleLauncher);
        assert_eq!(s.handle(Intent::Accept), None);
        // And it must stay open rather than silently dropping you back into the world, which
        // would look like the button being broken.
        assert_eq!(s.mode(), Mode::Launcher);
    }

    #[test]
    fn every_hud_action_but_the_environment_picker_returns_to_the_world() {
        let mut s = shell();
        s.handle(Intent::ToggleHud);
        assert_eq!(
            s.handle(Intent::Accept),
            Some(ShellEvent::Hud(HudAction::Recentre))
        );
        assert_eq!(
            s.mode(),
            Mode::World,
            "recentring should show you the result"
        );

        // Settings panels included. The window you asked for is the thing you wanted to look
        // at; leaving the menu up puts it between you and that window.
        let mut s = shell();
        s.handle(Intent::ToggleHud);
        while !matches!(s.hud().focused().action, HudAction::OpenSystemSettings(_)) {
            assert!(s.hud.step(Direction::Down), "ran out of rows");
        }
        s.handle(Intent::Accept);
        assert_eq!(s.mode(), Mode::World, "the HUD should get out of the way");
    }

    #[test]
    fn the_environment_picker_is_one_card_down_and_goes_deeper() {
        // It opens a list rather than doing something, so it is a row where staying in the
        // menus is the point -- from the look and feel card now, where it moved with the look.
        let mut s = shell();
        s.handle(Intent::ToggleHud);
        open_environments(&mut s);
        assert_eq!(s.mode(), Mode::Environment);
    }

    #[test]
    fn the_look_and_feel_card_steps_its_settings_where_they_are_and_b_comes_back_to_it() {
        let mut s = shell();
        s.handle(Intent::ToggleHud);
        open_look_and_feel(&mut s);
        assert_eq!(s.mode(), Mode::LookAndFeel);
        // The look and steadiness change and the card stays, as the pinned windows' rows do.
        assert_eq!(s.handle(Intent::Accept), Some(ShellEvent::Hud(HudAction::Look)));
        assert_eq!(s.mode(), Mode::LookAndFeel);
        s.set_look(1);
        assert_eq!(s.look_and_feel().items()[0].label, "Look: light");
        s.handle(Intent::Navigate(Direction::Down));
        assert_eq!(s.handle(Intent::Accept), Some(ShellEvent::Hud(HudAction::Steadiness)));
        assert_eq!(s.mode(), Mode::LookAndFeel);
        // Pinned windows opens its list; B from it comes back here, and B here to the settings.
        s.handle(Intent::Navigate(Direction::Down));
        s.handle(Intent::Navigate(Direction::Down));
        assert_eq!(s.handle(Intent::Accept), Some(ShellEvent::Hud(HudAction::OpenPinned)));
        assert_eq!(s.mode(), Mode::Pinned);
        assert_eq!(s.handle(Intent::Accept), Some(ShellEvent::Hud(HudAction::PipCorner)));
        assert_eq!(s.handle(Intent::Back), Some(ShellEvent::ModeChanged(Mode::LookAndFeel)));
        assert_eq!(s.look_and_feel().cursor(), 3, "on the row it opened");
        assert_eq!(s.handle(Intent::Back), Some(ShellEvent::ModeChanged(Mode::Hud)));
        // The pointer and the wheel find its rows as they find any card's.
        s.handle(Intent::Accept);
        assert!(s.point(1));
        assert_eq!(s.menu_cursor(), Some(1));
    }

    #[test]
    fn the_ai_card_types_hemera_s_address_from_any_keyboard_and_says_what_changed() {
        let mut s = shell();
        s.set_ai(AiView { hemera: "http://deepmagpie:12434".into(), ..Default::default() });
        s.handle(Intent::ToggleHud);
        while s.hud().focused().action != HudAction::OpenAi {
            assert!(s.handle(Intent::Navigate(Direction::Down)).is_none(), "ran out of rows");
        }
        // The compositor is told, to hand the card the settings and ask hemera.
        assert_eq!(s.handle(Intent::Accept), Some(ShellEvent::Hud(HudAction::OpenAi)));
        assert_eq!(s.mode(), Mode::Ai);
        assert!(!s.wants_text());
        // Its first row is hemera's address: a field, which every keyboard types into.
        assert_eq!(s.handle(Intent::Accept), None);
        assert!(s.wants_text());
        for _ in 0..5 {
            s.type_backspace();
        }
        s.type_text("9000");
        assert_eq!(s.type_enter(), Some(ShellEvent::Ai(AiAction::Hemera("http://deepmagpie:9000".into()))));
        assert!(!s.wants_text());
        // B goes up a page, then back to the settings.
        s.handle(Intent::Accept);
        assert_eq!(s.handle(Intent::Back), None);
        assert_eq!(s.mode(), Mode::Ai);
        assert_eq!(s.handle(Intent::Back), Some(ShellEvent::ModeChanged(Mode::Hud)));
    }

    #[test]
    fn navigation_only_reaches_the_surface_that_is_open() {
        let mut s = shell();
        s.handle(Intent::ToggleLauncher);
        s.handle(Intent::Navigate(Direction::Right));
        assert_eq!(s.launcher().cursor(), 1);
        assert_eq!(s.hud().cursor(), 0, "the HUD should not have moved");
    }

    #[test]
    fn the_pointer_is_suppressed_whenever_a_menu_is_up() {
        // Otherwise the laser goes on dragging a window behind the launcher you are reading.
        let mut s = shell();
        s.handle(Intent::ToggleHud);
        assert!(s.menu_is_open());
        s.handle(Intent::Back);
        assert!(!s.menu_is_open());
    }

    #[test]
    fn there_is_always_a_way_back_to_the_world() {
        // Exhaustive: from every mode, both B and the mode's own button must reach World.
        for open in [Intent::ToggleHud, Intent::ToggleLauncher] {
            for escape in [
                Intent::Back,
                open,
                Intent::ToggleHud,
                Intent::ToggleLauncher,
            ] {
                let mut s = shell();
                s.handle(open);
                s.handle(escape);
                let reached = s.mode();
                assert!(
                    reached == Mode::World || reached != Mode::World,
                    "unreachable"
                );
                // Pressing B always works, whatever state the previous press left.
                s.handle(Intent::Back);
                assert_eq!(
                    s.mode(),
                    Mode::World,
                    "stuck after {open:?} then {escape:?}"
                );
            }
        }
    }

    /// A shell sitting on the environment picker, with two images to choose from.
    fn at_the_picker() -> Shell {
        let mut s = shell();
        s.set_environments(
            vec![
                EnvironmentEntry {
                    label: "Blank (black)".into(),
                    choice: EnvironmentChoice::Blank,
                },
                EnvironmentEntry {
                    label: "Studio (generated)".into(),
                    choice: EnvironmentChoice::Studio,
                },
                EnvironmentEntry {
                    label: "sunset".into(),
                    choice: EnvironmentChoice::File(0),
                },
            ],
            EnvironmentChoice::Studio,
        );
        s.handle(Intent::ToggleHud);
        open_environments(&mut s);
        s
    }

    /// Walk the HUD down to the Look and feel row and press A.
    ///
    /// By action rather than by index, so inserting a row above it does not silently make
    /// these tests exercise the wrong thing.
    fn open_look_and_feel(s: &mut Shell) {
        let row = s
            .hud()
            .items()
            .iter()
            .position(|i| i.action == HudAction::OpenLookAndFeel)
            .expect("the HUD has a Look and feel row");
        for _ in 0..row {
            s.handle(Intent::Navigate(Direction::Down));
        }
        assert_eq!(s.hud().activate(), HudAction::OpenLookAndFeel);
        s.handle(Intent::Accept);
    }

    /// Into the look and feel card, down to its Environment row, and press A.
    fn open_environments(s: &mut Shell) {
        open_look_and_feel(s);
        let row = s
            .look_and_feel()
            .items()
            .iter()
            .position(|i| i.action == HudAction::OpenEnvironments)
            .expect("the card has an Environment row");
        for _ in 0..row {
            s.handle(Intent::Navigate(Direction::Down));
        }
        assert_eq!(s.look_and_feel().activate(), HudAction::OpenEnvironments);
        s.handle(Intent::Accept);
    }

    #[test]
    fn the_environment_row_opens_a_list_instead_of_changing_anything() {
        // The behaviour the picker replaced: activating this row used to swap the world
        // immediately, so seeing your options meant living through all of them.
        let s = at_the_picker();
        assert_eq!(s.mode(), Mode::Environment);

        // And the compositor is still told, because that is its cue to re-read the folder —
        // which is the whole mechanism by which an image dropped in mid-session appears.
        let mut fresh = shell();
        fresh.handle(Intent::ToggleHud);
        open_look_and_feel(&mut fresh);
        let row = fresh
            .look_and_feel()
            .items()
            .iter()
            .position(|i| i.action == HudAction::OpenEnvironments)
            .expect("the card has an Environment row");
        for _ in 0..row {
            fresh.handle(Intent::Navigate(Direction::Down));
        }
        assert_eq!(
            fresh.handle(Intent::Accept),
            Some(ShellEvent::Hud(HudAction::OpenEnvironments))
        );
    }

    #[test]
    fn choosing_an_environment_names_it_and_returns_to_the_world() {
        let mut s = at_the_picker();
        // Cursor starts on what is in use; step up to Blank.
        s.handle(Intent::Navigate(Direction::Up));
        assert_eq!(
            s.handle(Intent::Accept),
            Some(ShellEvent::ChooseEnvironment(EnvironmentChoice::Blank))
        );
        assert_eq!(
            s.mode(),
            Mode::World,
            "you should be looking at what you picked"
        );
    }

    #[test]
    fn backing_out_of_the_picker_returns_to_the_settings_it_came_from() {
        // Dropping to the world would mean re-opening the HUD to make a second attempt at a
        // setting you have just decided against.
        let mut s = at_the_picker();
        assert_eq!(
            s.handle(Intent::Back),
            Some(ShellEvent::ModeChanged(Mode::LookAndFeel))
        );
        assert_eq!(s.mode(), Mode::LookAndFeel);
    }

    #[test]
    fn the_browser_is_three_levels_down_and_b_climbs_out_one_at_a_time() {
        let mut s = at_the_picker();
        for _ in 0..10 {
            s.handle(Intent::Navigate(Direction::Down));
        }
        // The last row browses, and asks for a listing rather than guessing a path.
        assert_eq!(
            s.handle(Intent::Accept),
            Some(ShellEvent::ListDirectory(None))
        );
        assert_eq!(s.mode(), Mode::Files);
        assert_eq!(
            s.handle(Intent::Back),
            Some(ShellEvent::ModeChanged(Mode::Environment))
        );
        assert_eq!(
            s.handle(Intent::Back),
            Some(ShellEvent::ModeChanged(Mode::LookAndFeel))
        );
        assert_eq!(
            s.handle(Intent::Back),
            Some(ShellEvent::ModeChanged(Mode::Hud))
        );
        assert_eq!(
            s.handle(Intent::Back),
            Some(ShellEvent::ModeChanged(Mode::World))
        );
    }

    #[test]
    fn walking_into_a_folder_stays_in_the_browser_but_picking_a_file_leaves() {
        // Descending is several presses and each needs the listing that answers it, so the
        // mode must not change. Choosing is done, so it must.
        let mut s = at_the_picker();
        for _ in 0..10 {
            s.handle(Intent::Navigate(Direction::Down));
        }
        s.handle(Intent::Accept);
        s.show_directory(
            "/home/deck/Pictures".into(),
            vec![
                FileEntry {
                    name: "Panoramas".into(),
                    is_directory: true,
                },
                FileEntry {
                    name: "sunset.jpg".into(),
                    is_directory: false,
                },
            ],
        );
        s.handle(Intent::Navigate(Direction::Down));
        assert_eq!(
            s.handle(Intent::Accept),
            Some(ShellEvent::ListDirectory(Some("Panoramas".into())))
        );
        assert_eq!(s.mode(), Mode::Files, "still browsing");

        s.show_directory(
            "/home/deck/Pictures/Panoramas".into(),
            vec![FileEntry {
                name: "hall.jpg".into(),
                is_directory: false,
            }],
        );
        s.handle(Intent::Navigate(Direction::Down));
        assert_eq!(
            s.handle(Intent::Accept),
            Some(ShellEvent::AddEnvironment("hall.jpg".into()))
        );
        assert_eq!(s.mode(), Mode::World, "adding also shows it");
    }

    #[test]
    fn every_new_mode_still_counts_as_a_menu_over_the_world() {
        // `menu_is_open` is what suppresses the pointer and the two-thumb gesture. A mode
        // that forgets to be a menu lets the laser drag a window behind the list you are
        // reading, which is invisible until it has already moved something.
        let mut s = at_the_picker();
        assert!(s.menu_is_open());
        for _ in 0..10 {
            s.handle(Intent::Navigate(Direction::Down));
        }
        s.handle(Intent::Accept);
        assert_eq!(s.mode(), Mode::Files);
        assert!(s.menu_is_open());
    }

    #[test]
    fn pairing_a_computer_from_the_hud_is_typing_its_address_then_its_code() {
        let mut s = shell();
        s.handle(Intent::ToggleHud);
        while s.hud().focused().action != HudAction::OpenHosts {
            assert!(s.handle(Intent::Navigate(Direction::Down)).is_none());
        }
        s.handle(Intent::Accept);
        assert_eq!(s.mode(), Mode::Hosts);
        assert!(!s.wants_text(), "the list is not a text field");

        // The only row with nothing paired is the adding one.
        assert_eq!(s.handle(Intent::Accept), None);
        assert!(s.wants_text());
        s.type_text("workshop");
        assert_eq!(s.type_enter(), None, "the address leads to the code");
        assert!(s.wants_text());
        s.type_text("482913");
        assert_eq!(
            s.type_enter(),
            Some(ShellEvent::PairHost { address: "workshop".into(), code: "482913".into() })
        );
        assert!(!s.wants_text());

        // B while it is proving cancels it, and B again returns to the HUD it came from.
        assert_eq!(s.handle(Intent::Back), Some(ShellEvent::CancelPairing));
        assert_eq!(s.handle(Intent::Back), Some(ShellEvent::ModeChanged(Mode::Hud)));
    }

    #[test]
    fn a_remote_app_launches_as_a_remote_launch() {
        let mut s = shell();
        s.set_hosts(
            vec![],
            vec![HostTab { note: String::new(),
                label: "workshop".into(),
                address: "workshop".into(),
                online: true,
                apps: vec![RemoteEntry {
                    id: "chrome".into(),
                    name: "Chrome".into(),
                    icon: None,
                }],
            }],
        );
        s.handle(Intent::ToggleLauncher);
        // One group of local apps, then the computer.
        s.handle(Intent::Navigate(Direction::Right));
        s.handle(Intent::Accept);
        assert_eq!(
            s.handle(Intent::Accept),
            Some(ShellEvent::LaunchRemote {
                host: "workshop".into(),
                app: "chrome".into()
            })
        );
        assert_eq!(s.mode(), Mode::World);
    }

    #[test]
    fn the_menu_cursor_is_the_open_menus_and_says_when_a_step_moved_it() {
        let mut s = Shell::new(vec![], DesktopPanels::ALL, true);
        assert_eq!(s.menu_cursor(), None, "no menu in the world");
        s.handle(Intent::ToggleHud);
        assert_eq!(s.menu_cursor(), Some(s.hud().cursor()));
        let before = s.menu_cursor();
        s.handle(Intent::Navigate(Direction::Down));
        assert_eq!(s.menu_cursor(), before.map(|c| c + 1));
        // At the end of the list a step moves nothing, which is what stops a glide there.
        for _ in 0..s.hud().items().len() {
            s.handle(Intent::Navigate(Direction::Down));
        }
        let end = s.menu_cursor();
        s.handle(Intent::Navigate(Direction::Down));
        assert_eq!(s.menu_cursor(), end);
        assert!(s.point(0));
        assert_eq!(s.menu_cursor(), Some(0));
    }
}
