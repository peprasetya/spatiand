//! SpatiKey: Spatiand's passwords, passkeys and two-factor codes (docs/spatikey.md).
//!
//! This is its window. The vault is never read here: SpatiKey's service holds it, and this asks
//! the service for what the buddy wants to see or have typed, one entry at a time, over the
//! service's local socket and inside a *session* -- which one touch begins, and which ends when
//! this window closes or sits unused. On a Mac the touch is its own Touch ID; on the Deck and the
//! Beam Pro it is asked of a paired Mac on the same network.
//!
//! ```text
//! spatikey                 the window
//! spatikey --demo[=...]    the same screens over made-up entries, with no service (see `demo`)
//! ```
//!
//! Nothing of the vault leaves the window. Its title is always "SpatiKey"; when the room asks what
//! the window shows, for dictation or the assistant, the answer is that title and nothing more;
//! no secret goes onto the clipboard, which is the room's and every linked computer's; and the
//! log says what was asked, never what came back.

mod ask;
mod demo;
mod generate;
mod locked;
mod open;
mod ui;

use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde_json::Value;
use spatiand_app::ui::{look, theme, Confirm, Input, Painter};
use spatiand_app::{App, Description, Event, WindowId};
use spatikey_core::clock::Moment;
use spatikey_core::entry::Summary;
use spatikey_core::wire::{
    Code, DevicesAnswer, FindAnswer, ForgetAnswer, GetAnswer, IdAnswer, ListAnswer, OpenAnswer, PairAnswer, Refusal, Request, Settings, SettingsAnswer, SetupAnswer,
    StatusAnswer, TargetAnswer, TotpAnswer,
};
use zeroize::Zeroizing;

use ask::{Answer, Asked, Asker, Trouble};
use locked::{After, Away, Join, Locked, Pair, Recover, SetUp, ShowCode, Stage, TwoVaults};
use open::{Current, Edit, EntryPage, ListPage, SettingsPage};
use ui::{Screen, View, Want};

const APP_ID: &str = "id.prasetya.spatiand.spatikey";
const WINDOW: (u32, u32) = (1280, 860);
/// The window's one title, whatever it shows: a title is read by the room's dictation and its
/// assistant, and listed to any program that asks what windows there are.
const TITLE: &str = "SpatiKey";
/// How long something done is said at the foot.
const SAID_FOR: Duration = Duration::from_secs(5);
/// How often a device looks again whether its Mac is on this network, while it is locked.
const LOOK_FOR_MAC: Duration = Duration::from_secs(15);
/// How often a device waiting to be added as a holder looks whether it has been.
const LOOK_FOR_ADDED: Duration = Duration::from_secs(3);
/// What a recovery code that replaces another is shown with.
const REPLACES: &str = "This replaces your recovery code: the one before it no longer opens the vault. Save this one in its place.";
/// How often an open settings page looks again for devices asking to be added.
const LOOK_FOR_ASKING: Duration = Duration::from_secs(3);
/// How often, at most, the service is told that an open SpatiKey is being used: well inside the
/// shortest time it may be set to stay open.
const KEEP_OPEN: Duration = Duration::from_secs(5);

struct SpatiKey {
    app: App,
    window: WindowId,
    painter: Option<Painter>,
    ready: bool,
    dirty: bool,
    asker: Asker,
    /// The asking thread is gone (a fault in it): "Try again" starts another.
    asker_gone: bool,
    /// What asks: `--demo`'s scenario, or None for the service.
    demo: Option<String>,
    /// Wakes the window's loop from the asking thread: the SDK's ([`App::waker`]).
    wake: spatiand_app::Waker,
    status: StatusAnswer,
    /// The Mac that opens the vault, by name, as the status has it.
    mac: String,
    /// The open session, while SpatiKey is open.
    session: Option<String>,
    settings: Settings,
    entries: Vec<Summary>,
    target: Option<TargetAnswer>,
    devices: Option<DevicesAnswer>,
    screen: Screen,
    /// The list as the buddy left it for an entry or settings -- searched, on a tab, a row
    /// chosen -- to come back to as it was.
    kept_list: Option<ListPage>,
    /// What is being waited on: the request, since when, and the words for it.
    waiting: Option<(Asked, Instant, String)>,
    trouble: Option<String>,
    /// What was just done, and until when it is said.
    said: Option<(String, Instant)>,
    fingers_changed: bool,
    /// When the buddy last did something to this window. An open SpatiKey that sits unused
    /// shuts itself, rather than leave its list on show until the service's own clock runs out
    /// -- which a code being kept fresh on an entry's page would never let it do.
    used: Moment,
    /// When the service was last told that this window is in use (`keep_open`).
    kept: Moment,
    /// When the paired Macs were last looked for, for the locked screen's line on a device.
    looked: Instant,
    /// Quitting (Command-Q, Control-Q, the window closed) with an entry's changes not saved:
    /// asked first, over the editor.
    asking: Option<Confirm>,
    /// An entry being changed when its session ended under it (the service's clock, the service
    /// starting again): kept, and brought back once SpatiKey is opened again, rather than lost
    /// with the screen that held it. Only that: locking, and shutting unused, let it go.
    kept_edit: Option<Edit>,
    /// A new recovery code may be on its way (a new code asked for, a holder being removed): the
    /// window does not close before it has come, and been shown.
    code_coming: bool,
}

/// What the screen is lent, from the fields themselves, so that the screen itself can be
/// borrowed beside it.
macro_rules! view {
    ($key:expr) => {
        View {
            status: &$key.status,
            mac: &$key.mac,
            entries: &$key.entries,
            settings: $key.settings,
            waiting: $key.waiting.as_ref().map(|(_, since, words)| (*since, words.as_str())),
            trouble: $key.trouble.as_deref(),
            said: $key.said.as_ref().filter(|(_, until)| Instant::now() < *until).map(|(said, _)| said.as_str()),
            target: $key.target.as_ref(),
            devices: $key.devices.as_ref(),
            fingers_changed: $key.fingers_changed,
        }
    };
}

/// The thread that asks: the service, or `--demo`'s stand-in for it. `wake` is nudged after each
/// answer.
fn start_asking(demo: &Option<String>, wake: spatiand_app::Waker) -> Asker {
    let service: Box<dyn ask::Service> = match demo {
        Some(scenario) => {
            log::info!("a demonstration: nothing in this SpatiKey is real");
            Box::new(demo::Fake::new(scenario))
        }
        None => Box::new(ask::Socket::new()),
    };
    Asker::start(service, move || wake.wake())
}

/// The Mac that opens the vault, by name: this one on a Mac, else the paired Mac on this network
/// (or the first paired).
fn mac_of(status: &StatusAnswer) -> String {
    // A device with biometrics that does not open the vault yet asks a holder meanwhile, if it can.
    if status.opens_here || (status.can_set_up && status.approvers.is_empty()) {
        return if status.name.is_empty() { "this device".into() } else { status.name.clone() };
    }
    status.approvers.iter().find(|a| a.near).or(status.approvers.first()).map_or_else(|| "a device that opens SpatiKey".into(), |a| a.name.clone())
}

/// The screen a closed SpatiKey shows, from how things stand.
fn door(status: &StatusAnswer) -> Screen {
    if status.opens_here {
        Screen::Locked(Locked::new())
    } else if status.can_set_up && !status.vault {
        Screen::SetUp(SetUp::new())
    } else if status.can_set_up {
        // A device with biometrics the vault has reached, whose sensor has no key to it: added by
        // a device that opens it, or by the recovery code.
        Screen::Join(Join::new())
    } else if !status.approvers.is_empty() {
        Screen::Locked(Locked::new())
    } else {
        Screen::Pair(Pair::new())
    }
}

/// An answer as what it should be; None, said in the log by its type only, if it is not.
fn read<T: DeserializeOwned>(value: Value) -> Option<T> {
    match serde_json::from_value(value) {
        Ok(read) => Some(read),
        Err(_) => {
            log::warn!("an answer that is not a {}", std::any::type_name::<T>());
            None
        }
    }
}

impl SpatiKey {
    fn ask(&mut self, asked: Asked, request: Request) {
        self.asker.ask(asked, request);
    }

    /// Ask, with the three dots and the words for what is waited on until the answer comes.
    fn ask_waiting(&mut self, asked: Asked, request: Request, words: impl Into<String>) {
        self.waiting = Some((asked.clone(), Instant::now(), words.into()));
        self.ask(asked, request);
    }

    /// Whether this device has biometrics of its own: a Mac with Touch ID, a phone that holds.
    fn on_mac(&self) -> bool {
        self.status.opens_here || self.status.can_set_up
    }

    /// The kind of this device's own sensor, when it opens the vault itself or could: what the
    /// words for a refusal name.
    fn here(&self) -> Option<&str> {
        self.on_mac().then_some(self.status.kind.as_str())
    }

    fn say(&mut self, said: impl Into<String>) {
        self.said = Some((said.into(), Instant::now() + SAID_FOR));
    }

    /// Ask how things stand, and show what follows from it.
    fn route(&mut self) {
        self.ask(Asked::Status { route: true }, Request::Status);
    }

    /// Everything an open SpatiKey knew, gone: the session ended.
    fn forget_open(&mut self) {
        self.session = None;
        self.entries.clear();
        self.devices = None;
        self.target = None;
        self.kept_list = None;
    }

    /// Show `screen`, keeping the list if it is the list being left.
    fn set_screen(&mut self, screen: Screen) {
        if let Screen::List(list) = std::mem::replace(&mut self.screen, screen) {
            self.kept_list = Some(list);
        }
    }

    /// An editor with changes on show is put aside, to come back when SpatiKey is opened again;
    /// whether there was one.
    fn keep_editor(&mut self) -> bool {
        if !matches!(&self.screen, Screen::Edit(edit) if edit.changed()) {
            return false;
        }
        let Screen::Edit(edit) = std::mem::replace(&mut self.screen, Screen::Waiting(Instant::now())) else { return false };
        self.kept_edit = Some(edit);
        true
    }

    /// Show a recovery code, over whatever is up -- the settings it was asked from, as a rule.
    fn show_code(&mut self, code: ShowCode) {
        self.set_screen(Screen::Code(code));
    }

    /// Ask for the summaries again: what another device changed shows.
    fn ask_list(&mut self) {
        if let Some(session) = self.session.clone() {
            self.ask(Asked::List, Request::List { session });
        }
    }

    /// The list, as it was left.
    fn show_list(&mut self) {
        let list = self.kept_list.take().unwrap_or_else(ListPage::new);
        self.screen = Screen::List(list);
    }

    /// Close the session and show the locked screen.
    fn lock(&mut self) {
        // What was being edited is gone with the session: there is nothing to ask about.
        self.asking = None;
        if let Some(session) = self.session.clone() {
            self.ask(Asked::Close, Request::Close { session });
        }
        self.forget_open();
        self.waiting = None;
        // What was just done was done in the session, and is not the locked screen's to say.
        self.said = None;
        self.screen = Screen::Locked(Locked::new());
        self.ask(Asked::Status { route: false }, Request::Status);
    }

    fn show_entry(&mut self, id: String) {
        let Some(session) = self.session.clone() else { return self.route() };
        self.set_screen(Screen::Entry(EntryPage::new(id.clone())));
        self.ask(Asked::Get(id.clone()), Request::Get { session, id });
        self.ask_target();
    }

    /// The window to type into, asked again each time a page that types opens: it is whichever
    /// the buddy was in before SpatiKey, which changes.
    fn ask_target(&mut self) {
        self.target = None;
        self.ask(Asked::Target, Request::Target);
    }

    fn show_settings(&mut self) {
        let Some(session) = self.session.clone() else { return self.route() };
        self.set_screen(Screen::Settings(SettingsPage::new()));
        self.ask(Asked::Devices, Request::Devices { session: session.clone() });
        self.ask(Asked::Settings, Request::Settings { session, set: None });
        // Whether another vault has arrived since: on a holder alone, where it is said and where the
        // answer is at once (a device that asks another first looks for it on the network).
        if self.status.opens_here {
            self.ask(Asked::Status { route: false }, Request::Status);
        }
    }

    fn want(&mut self, want: Want) {
        if matches!(want, Want::Nothing) {
            return;
        }
        self.dirty = true;
        // Whatever went wrong, or was just done, was about what came before.
        self.trouble = None;
        self.said = None;
        match want {
            Want::Nothing => {}
            Want::Status => {
                if std::mem::take(&mut self.asker_gone) {
                    log::info!("asking again, on a new thread");
                    self.asker = start_asking(&self.demo, self.wake.clone());
                }
                self.screen = Screen::Waiting(Instant::now());
                self.route();
            }
            Want::SetUp => {
                let name = self.status.name.clone();
                let words = format!("{} on this device", ui::sensor(&self.status.kind));
                self.ask_waiting(Asked::Setup, Request::Setup { name }, words);
            }
            Want::CodeSaved { after, code } => {
                // The service's copy, kept until now in case this window went first, goes.
                self.ask(Asked::RecoverySaved, Request::RecoverySaved { code: code.to_string() });
                drop(code);
                match after {
                    After::Settings if self.session.is_some() => self.show_settings(),
                    After::List if self.session.is_some() => {
                        self.show_list();
                        self.ask_list();
                    }
                    // Set up, or SpatiKey shut meanwhile: the screen that follows from how things
                    // stand.
                    _ => {
                        self.screen = Screen::Waiting(Instant::now());
                        self.route();
                    }
                }
            }
            Want::Open => {
                self.fingers_changed = false;
                let words = if self.status.opens_here {
                    format!("{} on this device", ui::sensor(&self.status.kind))
                } else if self.on_mac() || !self.status.approvers.is_empty() {
                    format!("Asking {}\u{2026}", self.mac)
                } else {
                    format!("{} on {}", ui::sensor_of(&self.status, &self.mac), self.mac)
                };
                self.ask_waiting(Asked::Open, Request::Open, words);
            }
            Want::Lock => self.lock(),
            Want::RecoverPage => {
                let page = match &self.screen {
                    Screen::Join(_) => Recover::from_join(),
                    _ => Recover::new(self.session.is_some()),
                };
                self.set_screen(Screen::Recover(page));
            }
            Want::AskToHold => {
                let name = self.status.name.clone();
                self.ask_waiting(Asked::HolderRequest, Request::HolderRequest { name }, "Making this device\u{2019}s key\u{2026}");
            }
            Want::Approve { fp, code } => {
                if let Some(session) = self.session.clone() {
                    let words = format!("{} on this device", ui::sensor(&self.status.kind));
                    self.ask_waiting(Asked::Approve, Request::HolderApprove { session, fp, code }, words);
                }
            }
            Want::TurnDown(fp) => {
                if let Some(session) = self.session.clone() {
                    self.ask(Asked::TurnDown, Request::HolderRefuse { session, fp });
                }
            }
            Want::Recover(code) => {
                let words = format!("{} on this device", ui::sensor(&self.status.kind));
                self.ask_waiting(Asked::Recover, Request::Recover { code: code.to_string() }, words);
            }
            Want::OtherVault => self.set_screen(Screen::TwoVaults(TwoVaults::new(self.session.is_some()))),
            Want::MovePage(other) => self.set_screen(Screen::Recover(Recover::moving(other))),
            Want::KeepVault(other) => {
                let words = format!("{} on this device", ui::sensor(&self.status.kind));
                self.ask_waiting(Asked::KeepVault, Request::VaultKeep { other }, words);
            }
            Want::MoveVault { other, code } => {
                let words = format!("{} on this device", ui::sensor(&self.status.kind));
                self.ask_waiting(Asked::MoveVault, Request::VaultMove { other, code: code.to_string() }, words);
            }
            Want::Find => self.ask_waiting(Asked::Find, Request::Find, "Looking for Macs on this network\u{2026}"),
            Want::PairWith(mac) => {
                let (fp, words) = (mac.fp.clone(), format!("Waiting for {}\u{2026}", mac.name));
                self.ask_waiting(Asked::PairWith(mac), Request::PairWith { fp }, words);
            }
            Want::PairConfirm(fp, ok) => {
                if !ok {
                    if let Screen::Pair(pair) = &mut self.screen {
                        pair.stage = Stage::Found;
                    }
                    self.trouble = Some("Not paired: the digits were not the same. Choose the device again to start over.".into());
                    self.ask(Asked::PairConfirm(false), Request::PairConfirm { fp, ok });
                } else {
                    // The Mac's owner may still be reading the digits there: its yes is waited for.
                    let words = format!("Waiting for {} to allow it\u{2026}", self.mac_named());
                    self.ask_waiting(Asked::PairConfirm(true), Request::PairConfirm { fp, ok }, words);
                }
            }
            Want::Show(id) => self.show_entry(id),
            Want::List => {
                if self.session.is_some() {
                    self.show_list();
                    self.ask_list();
                }
            }
            Want::Add => {
                self.set_screen(Screen::Edit(Edit::new()));
                self.ask_target();
            }
            Want::Edit(id) => {
                if let Some(session) = self.session.clone() {
                    self.ask_waiting(Asked::Fresh(id.clone()), Request::Get { session, id }, "Opening\u{2026}");
                }
            }
            Want::Reload(id) => {
                if let Some(session) = self.session.clone() {
                    self.ask_waiting(Asked::Fresh(id.clone()), Request::Get { session, id }, "Loading the newer version\u{2026}");
                }
            }
            Want::Save { entry, based_on } => {
                if let Some(session) = self.session.clone() {
                    self.ask_waiting(Asked::Put, Request::Put { session, entry: *entry, based_on }, "Saving\u{2026}");
                }
            }
            Want::Delete(id) => {
                if let Some(session) = self.session.clone() {
                    self.ask(Asked::Delete, Request::Delete { session, id });
                }
            }
            Want::Type { id, fields } => {
                let (Some(session), Some(target)) = (self.session.clone(), self.target.clone()) else { return };
                let name = ui::target_name(&target);
                let words = format!("Typing into {name}\u{2026}");
                self.ask_waiting(Asked::Type(name), Request::Type { session: Some(session), id, fields, window: Some(target.window) }, words);
            }
            Want::Settings => self.show_settings(),
            Want::SetSettings(settings) => {
                if let Some(session) = self.session.clone() {
                    self.ask(Asked::Settings, Request::Settings { session, set: Some(settings) });
                }
            }
            Want::Forget(fp) => {
                if let Some(session) = self.session.clone() {
                    // A holder goes with a new touch here, and may bring a new recovery code.
                    let holder = self.devices.as_ref().is_some_and(|d| d.holders.iter().any(|h| h.fp.eq_ignore_ascii_case(&fp)));
                    let words = if holder { format!("{} on this device", ui::sensor(&self.status.kind)) } else { "Forgetting\u{2026}".to_string() };
                    self.code_coming = true;
                    self.ask_waiting(Asked::Forget, Request::ForgetDevice { session, fp, recovery_code: None }, words);
                }
            }
            Want::NewCode => {
                if let Some(session) = self.session.clone() {
                    self.code_coming = true;
                    self.ask_waiting(Asked::RecoveryNew, Request::RecoveryNew { session }, "Making a new code\u{2026}");
                }
            }
        }
    }

    fn answered(&mut self, answer: Answer) {
        let Answer { asked, result } = answer;
        if self.waiting.as_ref().is_some_and(|(waited, _, _)| *waited == asked) {
            self.waiting = None;
        }
        self.dirty = true;
        let value = match result {
            Ok(value) => value,
            Err(Trouble::Away(why)) => {
                self.keep_editor();
                self.forget_open();
                self.waiting = None;
                if matches!(asked, Asked::Forget | Asked::RecoveryNew) {
                    self.code_coming = false;
                }
                // A recovery code on show stays until it is said to be saved: the old one is
                // already dead, and this is the one showing of the new.
                if !matches!(self.screen, Screen::Code(_)) {
                    self.screen = Screen::Away(Away::new(why));
                }
                return;
            }
            Err(Trouble::Refused(refusal)) => return self.refused(asked, refusal),
        };
        // What a session that has since ended was asked (the window locked, or shut unused,
        // while its answer was on its way): nothing of it is kept or shown -- the list and the
        // devices were let go of with the session, and a "Deleted." would put the list back on
        // a locked SpatiKey. Not a new recovery code: that is shown whatever has ended (below).
        if self.session.is_none() && asked.in_session() && !matches!(asked, Asked::RecoveryNew | Asked::Forget) {
            return;
        }
        // What an answer leads to asking next, asked once the screen is let go of.
        let mut then: Vec<(Asked, Request)> = Vec::new();
        match asked {
            Asked::Status { route } => {
                let Some(status) = read::<StatusAnswer>(value) else { return };
                // A request to be added that goes without this device being added was turned
                // down: said, rather than the screen going quietly back to asking.
                let turned_down = !self.status.request_code.is_empty() && status.request_code.is_empty() && !status.opens_here;
                self.status = status;
                if turned_down && matches!(self.screen, Screen::Join(_)) {
                    self.said = None;
                    self.trouble = Some(format!("Turned down: {} did not add this device. It can ask again.", ui::holders_named(&self.status)));
                }
                self.mac = mac_of(&self.status);
                let unsettled = matches!(self.screen, Screen::Waiting(_) | Screen::Away(_));
                // A device that asked to be added, and has been: it opens SpatiKey itself now.
                let added = matches!(self.screen, Screen::Join(_)) && self.status.opens_here;
                if added {
                    self.say(format!("Added: {} on this device opens SpatiKey now.", ui::sensor(&self.status.kind)));
                }
                if self.session.is_none() && (route || unsettled || added) && !matches!(self.screen, Screen::Code(_)) {
                    self.screen = door(&self.status);
                }
            }
            Asked::HolderRequest => then.push((Asked::Status { route: false }, Request::Status)),
            Asked::Approve => {
                self.say("Added. It opens SpatiKey with its own finger from now on.");
                if let Some(session) = self.session.clone() {
                    then.push((Asked::Devices, Request::Devices { session }));
                }
            }
            Asked::TurnDown => {
                self.say("Turned down.");
                if let Some(session) = self.session.clone() {
                    then.push((Asked::Devices, Request::Devices { session }));
                }
            }
            Asked::Setup => {
                let Some(answer) = read::<SetupAnswer>(value) else { return };
                self.screen = Screen::Code(ShowCode::new(Zeroizing::new(answer.recovery_code), After::SetUp));
                then.push((Asked::Status { route: false }, Request::Status));
            }
            Asked::Open => {
                let Some(answer) = read::<OpenAnswer>(value) else { return };
                log::info!("SpatiKey is open: {} entries", answer.entries.len());
                self.said = None;
                self.entries = answer.entries;
                self.used = Moment::now();
                self.kept_list = None;
                self.screen = Screen::List(ListPage::new());
                then.push((Asked::Settings, Request::Settings { session: answer.session.clone(), set: None }));
                self.session = Some(answer.session);
                // What was being changed when SpatiKey shut under it, back as it was left.
                if let Some(edit) = self.kept_edit.take() {
                    self.screen = Screen::Edit(edit);
                    self.ask_target();
                }
                if !answer.recovery_code.is_empty() {
                    // A code made here whose showing was not seen through (the window went): its
                    // one showing, now.
                    let note = "This recovery code was made on this device, and SpatiKey closed before it was said to be saved. The one before it no longer opens the vault: save this one in its place.";
                    self.show_code(ShowCode::new(Zeroizing::new(answer.recovery_code), After::List).noting(note));
                }
            }
            Asked::Close | Asked::PairConfirm(false) => {}
            Asked::List => {
                if let Some(answer) = read::<ListAnswer>(value) {
                    self.entries = answer.entries;
                }
            }
            Asked::Get(id) => {
                let Some(answer) = read::<GetAnswer>(value) else { return };
                let mut entry = answer.entry;
                match &mut self.screen {
                    Screen::Entry(page) if page.id == id => page.entry = Some(entry),
                    // Left before it came: not kept.
                    _ => entry.wipe(),
                }
            }
            Asked::Fresh(id) => {
                let Some(answer) = read::<GetAnswer>(value) else { return };
                let mut entry = answer.entry;
                match &mut self.screen {
                    // The editor, on the entry as it is now.
                    Screen::Entry(page) if page.id == id => {
                        self.set_screen(Screen::Edit(Edit::of(entry)));
                        self.ask_target();
                    }
                    // The newer version, under what was typed.
                    Screen::Edit(edit) if edit.id() == Some(id.as_str()) => edit.rebase(entry),
                    _ => entry.wipe(),
                }
            }
            Asked::Put => {
                let Some(answer) = read::<IdAnswer>(value) else { return };
                self.say("Saved.");
                if let Some(session) = self.session.clone() {
                    then.push((Asked::List, Request::List { session }));
                }
                self.show_entry(answer.id);
            }
            Asked::Delete => {
                self.say("Deleted.");
                if let Some(session) = self.session.clone() {
                    then.push((Asked::List, Request::List { session }));
                }
                self.show_list();
            }
            Asked::Totp(id) => {
                let Some(answer) = read::<TotpAnswer>(value) else { return };
                if let Screen::Entry(page) = &mut self.screen {
                    if page.id == id {
                        page.totp_asked = false;
                        page.totp = Some(Current { code: Zeroizing::new(answer.code), until: Instant::now() + Duration::from_secs(answer.remaining.max(1)), period: answer.period });
                    }
                }
            }
            Asked::Type(title) => self.say(format!("Typed into {title}.")),
            Asked::Target => self.target = read::<TargetAnswer>(value),
            Asked::RecoveryNew => {
                self.code_coming = false;
                let Some(answer) = read::<SetupAnswer>(value) else { return };
                self.show_code(ShowCode::new(Zeroizing::new(answer.recovery_code), After::Settings).noting(REPLACES));
            }
            Asked::RecoverySaved => {}
            Asked::Recover => {
                self.fingers_changed = false;
                self.say(format!("{} is set up for SpatiKey on this device.", ui::sensor(&self.status.kind)));
                if self.session.is_some() {
                    self.show_settings();
                } else {
                    self.route();
                }
            }
            Asked::KeepVault => {
                self.status.other_vault = None;
                self.say("Kept: this vault goes back to every device you have linked.");
                match self.session {
                    Some(_) => self.show_settings(),
                    None => self.route(),
                }
            }
            Asked::MoveVault => {
                self.status.other_vault = None;
                // What was open was the vault before, and the service has closed it.
                self.forget_open();
                self.fingers_changed = false;
                self.say("Moved: this device opens the other vault now.");
                self.route();
            }
            Asked::Devices => self.devices = read::<DevicesAnswer>(value),
            Asked::Forget => {
                // A holder removed is new keys for the vault. Where its record of the recovery
                // code was from before (only the code itself could carry such a one over), a
                // new code was made: shown now, once, as at setting up.
                self.code_coming = false;
                let done = read::<ForgetAnswer>(value).unwrap_or_default();
                let mut said = if done.rekeyed { "Removed, and the vault has new keys.".to_string() } else { "Forgotten.".to_string() };
                if !done.left_out.is_empty() {
                    said.push_str(&format!(" Add again: {}.", done.left_out.join(", ")));
                }
                if let Some(session) = self.session.clone() {
                    then.push((Asked::Devices, Request::Devices { session }));
                }
                self.say(said);
                if !done.recovery_code.is_empty() {
                    self.show_code(ShowCode::new(Zeroizing::new(done.recovery_code), After::Settings).noting(REPLACES));
                }
            }
            Asked::Settings => {
                if let Some(answer) = read::<SettingsAnswer>(value) {
                    self.settings = answer.settings;
                }
            }
            Asked::Find => {
                let Some(answer) = read::<FindAnswer>(value) else { return };
                if let Screen::Pair(pair) = &mut self.screen {
                    pair.found(answer.macs);
                }
            }
            Asked::PairWith(mac) => {
                let Some(answer) = read::<PairAnswer>(value) else { return };
                match &mut self.screen {
                    // Both ends have the digits now: the buddy is asked about them, while the
                    // Mac's owner is asked the same there.
                    Screen::Pair(pair) if pair.chosen.as_ref().is_some_and(|m| m.fp == mac.fp) && ui::six_digits(&answer.code) => {
                        pair.digits(answer.code);
                    }
                    Screen::Pair(pair) if pair.chosen.as_ref().is_some_and(|m| m.fp == mac.fp) => {
                        pair.stage = Stage::Found;
                        self.trouble = Some(format!("{} did not give six digits. Nothing was paired.", mac.name));
                        then.push((Asked::PairConfirm(false), Request::PairConfirm { fp: mac.fp, ok: false }));
                    }
                    // The pairing screen was left meanwhile: nobody here will answer, and the
                    // Mac lets nothing in for it.
                    _ => then.push((Asked::PairConfirm(false), Request::PairConfirm { fp: mac.fp, ok: false })),
                }
            }
            Asked::PairConfirm(true) => {
                self.say(format!("Paired with {}.", self.mac_named()));
                self.route();
            }
        }
        for (asked, request) in then {
            self.ask(asked, request);
        }
    }

    /// The Mac just paired with, by name, before the status has caught up.
    fn mac_named(&self) -> String {
        match &self.screen {
            Screen::Pair(pair) => pair.chosen.as_ref().map_or_else(|| self.mac.clone(), |m| m.name.clone()),
            _ => self.mac.clone(),
        }
    }

    fn refused(&mut self, asked: Asked, refusal: Refusal) {
        if matches!(asked, Asked::Forget | Asked::RecoveryNew) {
            self.code_coming = false;
        }
        // An older service does not know the request: its copy is not there to let go of.
        if asked == Asked::RecoverySaved {
            return;
        }
        // A recovery code on show stays until it is said to be saved, session or not: the
        // session goes, the screen does not.
        if refusal.code == Code::BadSession && matches!(self.screen, Screen::Code(_)) {
            self.forget_open();
            self.waiting = None;
            return;
        }
        // The same refusal for whatever else that session was asked: already said, and said
        // again it would take the place of what was said then (that an entry is kept).
        if refusal.code == Code::BadSession && self.session.is_none() && asked.in_session() {
            return;
        }
        // A session that has ended -- unused too long, or the service started again -- ends
        // here too; an entry being changed is kept for when it is opened again.
        if refusal.code == Code::BadSession && self.session.is_some() {
            let kept = self.keep_editor();
            self.lock();
            let mut said = ui::meaning(&refusal, &self.mac, self.here(), ui::kind_of(&self.status, &self.mac));
            if kept {
                said.push_str(" The entry you were changing is kept: it is back when SpatiKey opens.");
            }
            self.trouble = Some(said);
            return;
        }
        match &asked {
            // No window to type into is said where the buttons would be, not as trouble.
            Asked::Target => {
                self.target = None;
                return;
            }
            Asked::Totp(_) => {
                if let Screen::Entry(page) = &mut self.screen {
                    page.totp_asked = false;
                    page.totp_refused = true;
                }
                return;
            }
            Asked::Status { route: false } | Asked::Close => return,
            // Changed or deleted elsewhere since the editor opened: asked whether to load it.
            Asked::Put if refusal.code == Code::Stale => {
                if let Screen::Edit(edit) = &mut self.screen {
                    edit.stale();
                    return;
                }
            }
            // An entry deleted on another device: back to the list, as it is now.
            Asked::Get(id) | Asked::Fresh(id) if refusal.code == Code::NoMatch => {
                match &mut self.screen {
                    Screen::Edit(edit) if edit.id() == Some(id.as_str()) => {
                        edit.orphan();
                        return;
                    }
                    Screen::Entry(page) if page.id == *id => {
                        self.show_list();
                        self.ask_list();
                        self.said = None;
                        self.trouble = Some("That entry is no longer in SpatiKey: it was deleted on another device.".into());
                        return;
                    }
                    _ => return,
                }
            }
            // Any other refusal of an entry's page: not left waiting on it.
            Asked::Get(id) if matches!(&self.screen, Screen::Entry(page) if page.id == *id) => {
                self.show_list();
                self.ask_list();
            }
            Asked::Status { route: true } if matches!(self.screen, Screen::Waiting(_)) => {
                self.screen = Screen::Away(Away::new(ui::meaning(&refusal, &self.mac, self.here(), ui::kind_of(&self.status, &self.mac))));
                return;
            }
            // A pairing that did not happen, in the words the service gave for it: they say what
            // to do ("Update Spatiand on darkPhoenix to pair this device").
            Asked::PairWith(_) | Asked::PairConfirm(true) => {
                if let Screen::Pair(pair) = &mut self.screen {
                    pair.stage = Stage::Found;
                }
                self.said = None;
                self.trouble = Some(ui::pairing_meaning(&refusal, &self.mac_named()));
                return;
            }
            // A refused opening may mean things stand otherwise now -- this device removed from
            // the holders, a vault gone: the screen follows from how they stand.
            Asked::Open => {
                if refusal.code == Code::FingerprintsChanged {
                    self.fingers_changed = true;
                }
                self.ask(Asked::Status { route: true }, Request::Status);
            }
            // That asking refused as well: what was said of the opening stays.
            Asked::Status { route: true } if self.trouble.is_some() => return,
            // A code that is not the vault's is said as that, not as a finger refused: the
            // service answers it `no_match` (one before 2026-11-18 said `denied`, which reads as
            // a cancelled touch -- it cannot be told from one here).
            Asked::Recover if refusal.code == Code::NoMatch => {
                self.said = None;
                self.trouble = Some(format!("That is not this vault\u{2019}s recovery code. Check it against \u{201C}SpatiKey recovery\u{201D} in {}.", ui::keeper()));
                return;
            }
            Asked::MoveVault if refusal.code == Code::NoMatch => {
                self.said = None;
                self.trouble = Some("That is not the other vault\u{2019}s recovery code. If it is lost, make a new one in SpatiKey on the device that vault came from.".into());
                return;
            }
            // Yet another has arrived, or there is none any more: the choice as it stands now.
            Asked::KeepVault | Asked::MoveVault if refusal.code == Code::Stale => {
                self.said = None;
                self.trouble = Some("The vaults have changed since this was shown: look again.".into());
                self.set_screen(Screen::TwoVaults(TwoVaults::new(self.session.is_some())));
                self.ask(Asked::Status { route: false }, Request::Status);
                return;
            }
            Asked::Recover | Asked::MoveVault if refusal.code == Code::BadRequest => {
                let why = if refusal.message.trim().is_empty() { String::new() } else { format!(": {}", refusal.message.trim()) };
                self.said = None;
                self.trouble = Some(format!("That is not a recovery code{why}. Check it against \u{201C}SpatiKey recovery\u{201D} in {}.", ui::keeper()));
                return;
            }
            _ => {}
        }
        self.said = None;
        self.trouble = Some(ui::meaning(&refusal, &self.mac, self.here(), ui::kind_of(&self.status, &self.mac)));
    }

    /// Tell the service that this window is in use. The service closes a session by its own
    /// clock, from the last thing asked in it; typing in the editor, reading an entry or
    /// scrolling the list asks it nothing, so without this a long entry written past the idle
    /// time would be refused when saved, and lost with the screen that held it. Asked only when
    /// something was done here since the last asking, and no more often than `KEEP_OPEN`: an
    /// untouched window still runs out, there as here. The settings are what is asked for --
    /// they are small, and nothing of the vault's.
    fn keep_open(&mut self, session: &str) {
        if self.used > self.kept && self.kept.elapsed() >= KEEP_OPEN {
            self.kept = Moment::now();
            self.ask(Asked::Settings, Request::Settings { session: session.to_string(), set: None });
        }
    }

    /// Whether nothing was done here for as long as SpatiKey stays open, the computer asleep or not.
    fn sat_unused(&self) -> bool {
        self.used.elapsed() >= Duration::from_secs(self.settings.open_secs.max(30))
    }

    /// What happens with time alone: an unused SpatiKey shutting, a code running out, a device
    /// looking again for its Mac.
    fn tick(&mut self) {
        // A new recovery code is shown this once, to be typed by eye into another window: it is
        // not taken down for this window's sitting unused meanwhile (the old code stopped working
        // when it was made), and nothing is asked in the session while it is up -- the service
        // closes the session by its own clock, and an answer that it has would take the screen.
        let code_shown = matches!(self.screen, Screen::Code(_));
        let unused = self.sat_unused();
        // An entry kept from a session that ended is kept no longer than an open SpatiKey would
        // be: unused as long, it goes (overwritten as it drops).
        if unused && self.session.is_none() && self.kept_edit.take().is_some() {
            log::info!("an entry kept from a closed SpatiKey sat unused: let go");
            self.trouble = None;
            self.dirty = true;
        }
        if let Some(session) = self.session.clone().filter(|_| !code_shown) {
            if unused {
                let unused = ui::span(self.settings.open_secs).to_lowercase();
                log::info!("SpatiKey sat unused for {unused}: shut");
                self.lock();
                // Said for longer than what was just done: it explains the screen.
                self.said = Some((format!("SpatiKey shut after {unused} unused."), Instant::now() + Duration::from_secs(600)));
                return;
            }
            self.keep_open(&session);
            // A device asking to be added shows in settings while they are open.
            if matches!(&self.screen, Screen::Settings(page) if !page.confirming())
                && self.asker.out == 0
                && self.looked.elapsed() >= LOOK_FOR_ASKING
            {
                self.looked = Instant::now();
                self.ask(Asked::Devices, Request::Devices { session: session.clone() });
            }
            let mut code = None;
            if let Screen::Entry(page) = &mut self.screen {
                if page.wants_code() {
                    page.totp_asked = true;
                    code = Some(page.id.clone());
                }
            }
            if let Some(id) = code {
                self.ask(Asked::Totp(id.clone()), Request::Totp { session: Some(session), id });
            }
        } else if matches!(self.screen, Screen::Locked(_)) && !self.on_mac() && self.asker.out == 0 && self.looked.elapsed() >= LOOK_FOR_MAC {
            self.looked = Instant::now();
            self.ask(Asked::Status { route: false }, Request::Status);
        } else if matches!(self.screen, Screen::Join(_))
            && !self.status.request_code.is_empty()
            && self.asker.out == 0
            && self.looked.elapsed() >= LOOK_FOR_ADDED
        {
            // Waiting to be added: the record arrives through the synced folder.
            self.looked = Instant::now();
            self.ask(Asked::Status { route: false }, Request::Status);
        }
        if self.said.as_ref().is_some_and(|(_, until)| Instant::now() >= *until) {
            self.said = None;
            self.dirty = true;
        }
    }

    fn animating(&self) -> bool {
        self.waiting.is_some() || matches!(self.screen, Screen::Waiting(_)) || matches!(&self.screen, Screen::Entry(page) if page.entry.is_none())
    }

    fn draw(&mut self) -> Result<(), String> {
        if !self.ready {
            return Ok(());
        }
        if !std::mem::take(&mut self.dirty) && !self.animating() && !self.screen.ticking() {
            return Ok(());
        }
        let view = view!(self);
        let (screen, painter, asking) = (&mut self.screen, &mut self.painter, &mut self.asking);
        self.app.draw(self.window, |gl, size| {
            let p = painter.get_or_insert_with(|| Painter::new(gl).expect("the painter"));
            p.begin(gl, size, 1.0, theme::ground());
            look::backdrop(p, gl);
            screen.draw(p, gl, &view);
            if let Some(confirm) = asking.as_mut() {
                let all = p.bounds();
                confirm.draw(p, gl, all);
            }
            p.end(gl);
        })?;
        Ok(())
    }

    /// SpatiKey goes: locked, the session ended with the window -- said to the service rather
    /// than left to the connection's going. `false`, for `handle`.
    fn quit(&mut self) -> bool {
        log::info!("quit: locked and closed");
        if let Some(session) = self.session.take() {
            self.asker.finish(Asked::Close, Request::Close { session }, Duration::from_millis(1500));
        }
        false
    }

    fn handle(&mut self, event: Event) -> bool {
        match &event {
            // Closed, or Command-Q or Control-Q (the SDK's `Event::Quit`): locked and closed --
            // after asking, when an entry's changes are not saved.
            Event::CloseRequested { window } | Event::Quit { window } if *window == self.window => {
                if self.asking.is_some() {
                    return true;
                }
                // The answer may be the new recovery code, shown only here.
                if self.code_coming {
                    self.trouble = Some("A new recovery code is on its way: SpatiKey closes once it has been shown and saved.".into());
                    self.dirty = true;
                    return true;
                }
                if matches!(self.screen, Screen::Code(_)) {
                    self.asking = Some(Confirm::careful(
                        "Quit SpatiKey? This recovery code is not said to be saved yet, and the one before it no longer opens the vault. It is shown again the next time SpatiKey opens here.",
                        "Quit",
                        "Cancel",
                    ));
                    self.dirty = true;
                    return true;
                }
                if matches!(&self.screen, Screen::Edit(edit) if edit.changed()) {
                    self.asking = Some(Confirm::careful("Quit SpatiKey? The changes to this entry are not saved, and quitting loses them.", "Quit", "Cancel"));
                    self.dirty = true;
                    return true;
                }
                return self.quit();
            }
            Event::Ready { window, .. } if *window == self.window => self.ready = true,
            // Another window has the keys: a password shown here goes back to dots.
            Event::Focus { window, focused: false } if *window == self.window => self.screen.hide(),
            Event::Resized { window, width, height } if *window == self.window => {
                self.app.resize(self.window, ((*width).max(960), (*height).max(680)));
            }
            Event::Describe { window } => {
                // The title alone: nothing of the vault -- not even what is in it -- is for
                // dictation or the assistant.
                self.app.describe(*window, &Description { app: TITLE.into(), title: TITLE.into(), ..Description::default() });
                return true;
            }
            _ => {}
        }
        self.dirty = true;
        if event.window().is_some_and(|window| window != self.window) {
            return true;
        }
        // A key held on the recovery code's screen is one press: "Saved it" held would otherwise
        // go on to answer the question it brings up.
        if matches!(self.screen, Screen::Code(_)) && matches!(event, Event::Key { repeat: true, .. }) {
            return true;
        }
        let Some(input) = Input::of(&event, 1.0) else { return true };
        if matches!(input, Input::Key { .. } | Input::Press { .. } | Input::Scroll { .. }) {
            self.used = Moment::now();
        }
        // The question has the input while it is asked.
        if let Some(confirm) = self.asking.as_mut() {
            match confirm.input(&input) {
                Some(true) => return self.quit(),
                Some(false) => self.asking = None,
                None => {}
            }
            return true;
        }
        let view = view!(self);
        let want = self.screen.input(&input, &view);
        self.want(want);
        true
    }

    /// How long the loop may sleep: a frame while something is waited for on screen, a quarter
    /// of a second while a one-time code counts down; else until the next thing `tick` does with
    /// time alone -- shutting when unused, telling the service it is used, the looks again for
    /// the Mac, for being added, for devices asking -- or a line said going; else until something
    /// happens: the room, or an answer from the asking thread (which wakes it). It woke four times
    /// a second for as long as it ran (the owner, 2026-12-08: checks on events, nothing on a timer).
    ///
    /// Put away (`Event::Away`), its screen is seen by nobody: neither the frames of what is
    /// waited for nor a code's count are woken for, and what `tick` does with time still is.
    fn next_wait(&self) -> Option<Duration> {
        let away = self.app.away(self.window);
        if self.animating() && !away {
            return Some(Duration::from_millis(33));
        }
        if self.screen.ticking() && !away {
            return Some(Duration::from_millis(250));
        }
        let now = Instant::now();
        let open_for = Duration::from_secs(self.settings.open_secs.max(30));
        let code_shown = matches!(self.screen, Screen::Code(_));
        // How long until each, of those there are.
        let until = |at: Instant| at.saturating_duration_since(now);
        let mut due: Vec<Duration> = Vec::new();
        if self.session.is_some() && !code_shown || self.session.is_none() && self.kept_edit.is_some() {
            due.push(open_for.saturating_sub(self.used.elapsed()));
        }
        if self.session.is_some() && !code_shown {
            if self.used > self.kept {
                due.push(KEEP_OPEN.saturating_sub(self.kept.elapsed()));
            }
            if matches!(&self.screen, Screen::Settings(page) if !page.confirming()) && self.asker.out == 0 {
                due.push(until(self.looked + LOOK_FOR_ASKING));
            }
        } else if self.session.is_none() && self.asker.out == 0 {
            if matches!(self.screen, Screen::Locked(_)) && !self.on_mac() {
                due.push(until(self.looked + LOOK_FOR_MAC));
            } else if matches!(self.screen, Screen::Join(_)) && !self.status.request_code.is_empty() {
                due.push(until(self.looked + LOOK_FOR_ADDED));
            }
        }
        if let Some((_, gone)) = &self.said {
            due.push(until(*gone));
        }
        // A millisecond over, so that what is due is due when the wait ends.
        due.into_iter().min().map(|left| left + Duration::from_millis(1))
    }

    fn run(&mut self) -> Result<(), String> {
        self.route();
        loop {
            let wait = self.next_wait();
            let events = self.app.wait(wait)?;
            // First of all: the computer may have slept meanwhile, and the press that woke it is not
            // a use of what was open before.
            if self.sat_unused() {
                self.tick();
            }
            for event in events {
                if !self.handle(event) {
                    return Ok(());
                }
            }
            match self.asker.answers() {
                Some(answers) => {
                    for answer in answers {
                        self.answered(answer);
                    }
                }
                None if !self.asker_gone => {
                    // What it held of the vault went with it: SpatiKey starts again from asking --
                    // once a recovery code on show has been said to be saved.
                    self.asker_gone = true;
                    self.code_coming = false;
                    self.forget_open();
                    self.waiting = None;
                    if !matches!(self.screen, Screen::Code(_)) {
                        self.screen = Screen::Away(Away::new("Something went wrong inside SpatiKey while it was asking.".into()));
                    }
                    self.dirty = true;
                }
                None => {}
            }
            self.tick();
            self.draw()?;
        }
    }
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    // `--demo`, or `--demo=deck` and the like: see `demo`.
    let demo = std::env::args().skip(1).find_map(|a| a.strip_prefix("--demo").map(|rest| rest.trim_start_matches('=').to_string()));
    let run = || -> Result<(), String> {
        let mut app = App::connect(APP_ID)?;
        let window = app.open(TITLE, WINDOW);
        let wake = app.waker();
        let asker = start_asking(&demo, wake.clone());
        let mut key = SpatiKey {
            app,
            window,
            painter: None,
            ready: false,
            dirty: true,
            asker,
            asker_gone: false,
            demo,
            wake,
            status: StatusAnswer::default(),
            mac: "a device that opens SpatiKey".into(),
            session: None,
            settings: Settings::default(),
            entries: Vec::new(),
            target: None,
            devices: None,
            screen: Screen::Waiting(Instant::now()),
            kept_list: None,
            waiting: None,
            trouble: None,
            said: None,
            fingers_changed: false,
            used: Moment::now(),
            kept: Moment::now(),
            looked: Instant::now(),
            asking: None,
            code_coming: false,
            kept_edit: None,
        };
        key.run()
    };
    if let Err(e) = run() {
        log::error!("{e}");
        std::process::exit(1);
    }
}
