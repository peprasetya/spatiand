//! What SpatiKey's screens share: what they are lent to draw from and what they ask for, the
//! words for every refusal, and the pieces set large -- the recovery code, the six digits of a
//! pairing -- or laid over a page, the yes-or-no card.

use std::time::Instant;

use spatiand_app::ui::{draw_icon, look, theme, Button, Color, Icon, Input, List, Painter, Rect};
use spatiand_app::{Gl, Key};
use spatikey_core::entry::{Entry, Summary};
use spatikey_core::wire::{Code, DevicesAnswer, Field, Found, OtherVault, Refusal, Settings, StatusAnswer, TargetAnswer};
use zeroize::Zeroizing;

use crate::locked::{Away, Join, Locked, Pair, Recover, SetUp, ShowCode, TwoVaults};
use crate::open::{Edit, EntryPage, ListPage, SettingsPage};

/// What the window knows, lent to the screen each time it is drawn or touched.
pub struct View<'a> {
    pub status: &'a StatusAnswer,
    /// The Mac that opens the vault, by name: this one, or the paired Mac this device asks.
    pub mac: &'a str,
    /// Every entry's summary, while SpatiKey is open.
    pub entries: &'a [Summary],
    pub settings: Settings,
    /// What is being waited on, since when, in words: "Touch ID on darkPhoenix".
    pub waiting: Option<(Instant, &'a str)>,
    pub trouble: Option<&'a str>,
    /// What was just done, said for a moment: "Typed into Steam."
    pub said: Option<&'a str>,
    /// The window SpatiKey types into: the one the buddy was in before it.
    pub target: Option<&'a TargetAnswer>,
    pub devices: Option<&'a DevicesAnswer>,
    /// The last refusal was Touch ID's fingers having changed: the recovery code is the way on.
    pub fingers_changed: bool,
}

impl View<'_> {
    /// Whether this device has biometrics of its own (a Mac's Touch ID, a phone's fingerprint):
    /// one that opens the vault itself, or could.
    pub fn on_mac(&self) -> bool {
        self.status.opens_here || self.status.can_set_up
    }

    pub fn busy(&self) -> bool {
        self.waiting.is_some()
    }

    /// What this device's own sensor is called: "Touch ID", "your fingerprint".
    pub fn sensor(&self) -> &'static str {
        sensor(&self.status.kind)
    }

    /// What the sensor of the device that answers for this one is called (`view.mac`).
    pub fn there_sensor(&self) -> &'static str {
        sensor_of(self.status, self.mac)
    }

    /// This device, by name.
    pub fn me(&self) -> String {
        if self.status.name.is_empty() {
            "this device".into()
        } else {
            self.status.name.clone()
        }
    }
}

/// What a holder's sensor is called, by its kind (spatikey-core's `holders`).
pub fn sensor(kind: &str) -> &'static str {
    match kind {
        "android-biometric" => "your fingerprint",
        _ => "Touch ID",
    }
}

/// The kind of the sensor of the holder named `name` that answers for this device, as the
/// vault's holders list it; "" when the list does not have it.
pub fn kind_of<'a>(status: &'a StatusAnswer, name: &str) -> &'a str {
    let approver = status.approvers.iter().find(|a| a.name == name);
    status.holders.iter().find(|h| approver.is_some_and(|a| a.fp.eq_ignore_ascii_case(&h.fp)) || h.name == name).map_or("", |h| h.kind.as_str())
}

/// The sensor of the holder `name` by its words ("Touch ID", "your fingerprint"): Touch ID when
/// its kind is not known.
pub fn sensor_of(status: &StatusAnswer, name: &str) -> &'static str {
    sensor(kind_of(status, name))
}

/// A word with its first letter capital.
fn capital(words: &str) -> String {
    let mut chars = words.chars();
    chars.next().map_or(String::new(), |c| c.to_uppercase().chain(chars).collect())
}

/// Where the recovery code is to be kept, in the words of the platform they are read on
/// (`std::env::consts::OS`): Apple Passwords on a Mac, the buddy's own password manager on a
/// phone or a Linux machine, which have no Apple Passwords.
pub fn keeper_on(os: &str) -> &'static str {
    match os {
        "macos" => "Apple Passwords",
        _ => "your password manager",
    }
}

/// [`keeper_on`] this platform.
pub fn keeper() -> &'static str {
    keeper_on(std::env::consts::OS)
}

/// How to save the recovery code now, on the platform the words are read on.
pub fn save_code_on(os: &str) -> &'static str {
    match os {
        "macos" => "Save it now in Apple Passwords: open Passwords, press +, call it \u{201C}SpatiKey recovery\u{201D}, and put the code in as its password. iCloud Keychain then keeps it behind Face ID or Touch ID on your Apple devices.",
        _ => "Save it now in your password manager: a new entry called \u{201C}SpatiKey recovery\u{201D}, with the code as its password, kept behind your phone\u{2019}s or computer\u{2019}s own lock.",
    }
}

/// A sensor by its name, in the middle of a sentence: "Touch ID", "the fingerprint sensor".
pub fn sensor_named(kind: &str) -> &'static str {
    match sensor(kind) {
        "Touch ID" => "Touch ID",
        _ => "the fingerprint sensor",
    }
}

/// The other holders of the vault by name, as a sentence: "darkPhoenix", "darkPhoenix or Pixel".
pub fn holders_named(status: &StatusAnswer) -> String {
    let names: Vec<&str> = status.holders.iter().filter(|h| h.fp != status.fp).map(|h| h.name.as_str()).collect();
    match names.as_slice() {
        [] => "a device that opens SpatiKey".into(),
        [one] => (*one).to_string(),
        [rest @ .., last] => format!("{} or {last}", rest.join(", ")),
    }
}

/// Whose the vault is that has arrived from a linked device: the device it was set up on, by name.
pub fn maker(other: &OtherVault) -> String {
    match other.by.trim() {
        "" => "a linked device".into(),
        by => by.into(),
    }
}

/// What the buddy asked for, for the window to do.
pub enum Want {
    Nothing,
    /// Ask how things stand, and show the screen that follows from it.
    Status,
    SetUp,
    /// The recovery code shown is said to be saved: the code, for the service to let go of the copy
    /// it keeps until then, and where the window goes next.
    CodeSaved { after: crate::locked::After, code: Zeroizing<String> },
    Open,
    Lock,
    /// The screen that takes the recovery code.
    RecoverPage,
    Recover(Zeroizing<String>),
    Find,
    PairWith(Found),
    PairConfirm(String, bool),
    /// An entry, by its id.
    Show(String),
    List,
    Add,
    /// Change an entry, by its id: asked for again first, as it is now.
    Edit(String),
    /// Keep an entry; `based_on` is the `changed` of the one the change was begun from.
    Save { entry: Box<Entry>, based_on: Option<u64> },
    /// The editor's entry was changed elsewhere: load the newer one under what was typed.
    Reload(String),
    Delete(String),
    Type { id: String, fields: Vec<Field> },
    Settings,
    SetSettings(Settings),
    Forget(String),
    NewCode,
    /// Ask a device that opens SpatiKey to add this one.
    AskToHold,
    /// Add the device `fp` that asked, which shows `code`.
    Approve { fp: String, code: String },
    /// Turn its request down.
    TurnDown(String),
    /// Another vault has arrived: the screen where one of the two is chosen.
    OtherVault,
    /// Keep this one, now that the vault of this id has arrived.
    KeepVault(String),
    /// The screen that takes the recovery code of the vault of this id, to move to it.
    MovePage(String),
    MoveVault { other: String, code: Zeroizing<String> },
}

/// The screen being shown: one at a time.
pub enum Screen {
    /// Before the service has said how things stand.
    Waiting(Instant),
    Away(Away),
    SetUp(SetUp),
    Code(ShowCode),
    Recover(Recover),
    /// A device with biometrics the vault has reached, which does not open it yet.
    Join(Join),
    Pair(Pair),
    Locked(Locked),
    /// Another vault has arrived from a linked device: which of the two this one is to open.
    TwoVaults(TwoVaults),
    List(ListPage),
    Entry(EntryPage),
    Edit(Edit),
    Settings(SettingsPage),
}

impl Screen {
    pub fn draw(&mut self, p: &mut Painter, gl: &Gl, view: &View) {
        match self {
            Screen::Waiting(since) => {
                let mut all = page(p);
                look::header(p, gl, &mut all, "SpatiKey", "");
                let row = Rect { y: all.y + all.h * 0.4, h: theme::ROW_HEIGHT, ..all };
                look::waiting(p, gl, row, *since);
            }
            Screen::Away(screen) => screen.draw(p, gl, view),
            Screen::SetUp(screen) => screen.draw(p, gl, view),
            Screen::Code(screen) => screen.draw(p, gl, view),
            Screen::Recover(screen) => screen.draw(p, gl, view),
            Screen::Join(screen) => screen.draw(p, gl, view),
            Screen::Pair(screen) => screen.draw(p, gl, view),
            Screen::Locked(screen) => screen.draw(p, gl, view),
            Screen::TwoVaults(screen) => screen.draw(p, gl, view),
            Screen::List(screen) => screen.draw(p, gl, view),
            Screen::Entry(screen) => screen.draw(p, gl, view),
            Screen::Edit(screen) => screen.draw(p, gl, view),
            Screen::Settings(screen) => screen.draw(p, gl, view),
        }
    }

    pub fn input(&mut self, input: &Input, view: &View) -> Want {
        match self {
            Screen::Waiting(_) => Want::Nothing,
            Screen::Away(screen) => screen.input(input),
            Screen::SetUp(screen) => screen.input(input, view),
            Screen::Code(screen) => screen.input(input),
            Screen::Recover(screen) => screen.input(input, view),
            Screen::Join(screen) => screen.input(input, view),
            Screen::Pair(screen) => screen.input(input, view),
            Screen::Locked(screen) => screen.input(input, view),
            Screen::TwoVaults(screen) => screen.input(input, view),
            Screen::List(screen) => screen.input(input, view),
            Screen::Entry(screen) => screen.input(input, view),
            Screen::Edit(screen) => screen.input(input, view),
            Screen::Settings(screen) => screen.input(input, view),
        }
    }

    /// The window lost the keys: whatever secret is shown goes back to dots.
    pub fn hide(&mut self) {
        match self {
            Screen::Entry(page) => page.hide(),
            Screen::Edit(edit) => edit.hide(),
            _ => {}
        }
    }

    /// Whether it changes with nothing done: a code's seconds running down.
    pub fn ticking(&self) -> bool {
        matches!(self, Screen::Entry(page) if page.totp.is_some())
    }
}

/// How wide prose and forms are let go: wider than this, a line is hard to follow back.
pub const COLUMN: f32 = 1040.0;
/// Prose: a little smaller than a row's label.
pub const PROSE_EM: f32 = theme::ROW_EM * 0.8;

/// Where a screen's content goes: the window, less its margin.
pub fn page(p: &Painter) -> Rect {
    p.bounds().inset(theme::PAD)
}

/// The left part of `all`, no wider than `width`.
pub fn column(all: Rect, width: f32) -> Rect {
    Rect { w: all.w.min(width), ..all }
}

/// Words wrapped to `all`'s width, taken off its top with a little room after them.
pub fn prose(p: &mut Painter, gl: &Gl, all: &mut Rect, text: &str, color: Color) {
    let (_, h) = p.text_left(gl, text, all.x, all.y, PROSE_EM, all.w, color);
    all.take_top(h + PROSE_EM * 0.7);
}

/// The line at a screen's foot: what went wrong, else what was just done, else which keys do what.
pub fn foot(p: &mut Painter, gl: &Gl, all: &mut Rect, hint: &str, view: &View) {
    match (view.trouble, view.said) {
        (Some(trouble), _) => look::foot(p, gl, all, hint, Some(trouble)),
        (None, Some(said)) => {
            let line = all.take_bottom(theme::FOOTER_EM * 1.9);
            let dot = Rect::new(line.x, line.y + line.h * 0.5 - 5.0, 10.0, 10.0);
            p.fill(gl, dot, 5.0, look::TEAL);
            p.label(gl, said, Rect { x: line.x + 22.0, w: line.w - 22.0, ..line }, theme::FOOTER_EM, theme::ink_detail(), 0.0);
        }
        (None, None) => look::foot(p, gl, all, hint, None),
    }
}

/// Three dots taking turns, and the words for what is being waited on.
pub fn waiting(p: &mut Painter, gl: &Gl, row: Rect, since: Instant, words: &str) {
    look::waiting(p, gl, Rect { w: 120.0, ..row }, since);
    p.label(gl, words, Rect { x: row.x + 136.0, w: (row.w - 136.0).max(0.0), ..row }, PROSE_EM, theme::ink_detail(), 0.0);
}

/// The same, centred in `row`.
pub fn waiting_centred(p: &mut Painter, gl: &Gl, row: Rect, since: Instant, words: &str) {
    let width = (p.measure(gl, words, PROSE_EM, 8192.0 / p.scale()).0 + 136.0).min(row.w);
    waiting(p, gl, Rect { x: row.x + (row.w - width) * 0.5, w: width, ..row }, since, words);
}

/// SpatiKey's mark, large, on the screens with little else on them: a padlock in a glow of the
/// room's three colours.
pub fn mark(p: &mut Painter, gl: &Gl, rect: Rect) {
    let radius = rect.w * 0.26;
    p.glow(gl, rect, radius, [look::BLUE[0], look::BLUE[1], look::BLUE[2], 0.20], 46.0);
    let (a, b) = (look::TEAL, look::VIOLET);
    p.gradient(gl, rect, radius, [a[0], a[1], a[2], 0.30], [b[0], b[1], b[2], 0.26]);
    draw_icon(p, gl, Icon::Lock, rect.inset(rect.w * 0.24), theme::ink());
}

/// The recovery code, large, as its five groups each in a box of its own: it is read off and
/// typed by eye, and a group lost in a line of twenty-five is hard to find again.
pub fn recovery_code(p: &mut Painter, gl: &Gl, all: &mut Rect, code: &str) {
    let groups: Vec<&str> = code.split('-').filter(|g| !g.is_empty()).collect();
    let count = groups.len().max(1) as f32;
    let gap = 20.0;
    let width = ((all.w - gap * (count - 1.0)) / count).min(206.0);
    let row = all.take_top(108.0);
    for (index, group) in groups.iter().enumerate() {
        let cell = Rect::new(row.x + index as f32 * (width + gap), row.y, width, row.h);
        p.fill(gl, cell, theme::ROW_RADIUS, theme::raised());
        p.fill(gl, Rect { y: cell.bottom() - 4.0, h: 3.0, ..cell.inset(theme::ROW_RADIUS) }, 1.5, [look::TEAL[0], look::TEAL[1], look::TEAL[2], 0.6]);
        p.label(gl, group, cell, theme::TITLE_EM * 1.2, theme::ink(), 0.5);
    }
    all.take_top(30.0);
}

/// The six digits a pairing shows, large, to be compared by eye with the Mac's.
pub fn digits(p: &mut Painter, gl: &Gl, all: &mut Rect, code: &str) {
    let line = all.take_top(theme::TITLE_EM * 3.0);
    p.label(gl, code, line, theme::TITLE_EM * 2.4, look::TEAL, 0.0);
    all.take_top(16.0);
}

/// What the window SpatiKey types into is called: its title, or failing that its application.
pub fn target_name(target: &TargetAnswer) -> String {
    match (target.title.trim(), target.app.trim()) {
        ("", "") => "the window".into(),
        ("", app) => app.into(),
        (title, _) => title.into(),
    }
}

/// Whether a pairing's code is six digits, as both ends show it.
pub fn six_digits(code: &str) -> bool {
    code.chars().filter(char::is_ascii_digit).count() == 6 && code.chars().all(|c| c.is_ascii_digit() || c == ' ')
}

/// What a pairing that did not happen means, for the buddy: the service's own words, which are
/// written for whoever pairs and name the device and what to do ("Update Spatiand on darkPhoenix
/// to pair this device"), as a sentence -- but for the network, whose usual words say more
/// (the same Wi-Fi, Tailscale).
pub fn pairing_meaning(refusal: &Refusal, mac: &str) -> String {
    let said = refusal.message.trim();
    match refusal.code {
        Code::NotReachable | Code::NotSameLan => meaning(refusal, mac, None, ""),
        _ if said.is_empty() => format!("Not paired with {mac}."),
        _ => {
            let mut chars = said.chars();
            let first: String = chars.next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
            let rest = chars.as_str().trim_end_matches('.');
            format!("{first}{rest}.")
        }
    }
}

/// A one-time code as it is read: in two halves, "492 038".
pub fn grouped(code: &str) -> String {
    let half = code.chars().count() / 2;
    if code.chars().count() < 6 {
        return code.to_string();
    }
    let (a, b): (String, String) = (code.chars().take(half).collect(), code.chars().skip(half).collect());
    format!("{a} {b}")
}

/// What a refusal means, in words for the buddy: what happened, and what to do about it. `mac`
/// is the device that approves; `here`, the kind of this device's own sensor when it is this one
/// (a Mac's Touch ID, a phone's fingerprint), named by it and called "this device".
pub fn meaning(refusal: &Refusal, mac: &str, here: Option<&str>, there: &str) -> String {
    let on_mac = here.is_some();
    let theirs = if on_mac { "this device".to_string() } else { mac.to_string() };
    // This device's sensor, as a sentence begins with it.
    let sensor = match here.map(sensor) {
        Some("Touch ID") | None => "Touch ID",
        Some(_) => "The fingerprint sensor",
    };
    // The sensor of the device that answers, as a sentence begins with it.
    let theirs_sensor = self::sensor(there);
    let said = refusal.message.trim();
    let with_said = |plain: &str| if said.is_empty() { plain.to_string() } else { format!("{plain} ({said})") };
    match refusal.code {
        Code::NoVault if on_mac => "There is no SpatiKey vault yet: set it up first.".into(),
        Code::NoVault => format!("There is no SpatiKey vault yet: set it up in SpatiKey on {mac} first."),
        Code::VaultExists => format!("There is a SpatiKey vault already. Its recovery code sets {} up for it on this device.", here.map_or("Touch ID", sensor_named)),
        Code::Denied if on_mac => format!("{sensor} was cancelled, or did not know the finger. Nothing was opened."),
        Code::Denied => format!("{} on {mac} was cancelled, or did not know the finger. Nothing was opened.", capital(theirs_sensor)),
        Code::TouchIdUnavailable if on_mac && sensor != "Touch ID" => {
            format!("{sensor} cannot be used on this device now: it may be locked, or no finger is enrolled.")
        }
        Code::TouchIdUnavailable if theirs_sensor == "Touch ID" => format!("Touch ID cannot be used on {theirs} now: its lid may be shut, it may be locked, or no finger is enrolled."),
        Code::TouchIdUnavailable => format!("{} cannot be used on {theirs} now: it may be locked, or no finger is enrolled.", capital(theirs_sensor)),
        Code::FingerprintsChanged if on_mac => format!(
            "The fingers enrolled in {} have changed, so this device's key to SpatiKey was retired. The recovery code sets it up again.",
            here.map_or("Touch ID", sensor_named)
        ),
        Code::FingerprintsChanged => {
            let named = sensor_named(there);
            format!("The fingers enrolled in {named} on {mac} have changed, so its key to SpatiKey was retired. Set {named} up again on {mac} with the recovery code.")
        }
        Code::NoApprover => "This device has nothing to ask yet: pair it first with SpatiKey on a device that opens SpatiKey.".into(),
        Code::NotReachable => format!(
            "{mac} did not answer on this network. It answers only on the same network: awake, with Spatiand running, on the same Wi-Fi as this device. Tailscale does not count."
        ),
        Code::NotSameLan => format!(
            "{mac} refused: it does not see this device on its own network, and SpatiKey never answers over Tailscale or across a router. If Tailscale is on here, leave Spatiand out of it or turn its subnet routes off."
        ),
        Code::NoMatch => "SpatiKey has nothing for that.".into(),
        Code::Excluded => "The site already has a passkey from SpatiKey for this account.".into(),
        Code::BadRequest => with_said("SpatiKey could not do what was asked"),
        Code::BadSession => "SpatiKey closed: it sat unused, or Spatiand restarted. Open it again.".into(),
        Code::NotHere => with_said("That cannot be done on this computer"),
        Code::Timeout => format!("{theirs} did not answer in time."),
        Code::Failed => with_said("Something went wrong in SpatiKey"),
        Code::Stale => "That entry was changed or deleted on another device since this change was begun.".into(),
        Code::AnotherVault => "That is for the other vault, the one that has arrived from a linked device. Choose first which of the two this device is to open.".into(),
    }
}

/// How long, in words: "every use", "1 minute", "5 minutes".
pub fn span(secs: u64) -> String {
    match secs {
        0 => "Every use".into(),
        s if s % 60 == 0 && s / 60 == 1 => "1 minute".into(),
        s if s % 60 == 0 => format!("{} minutes", s / 60),
        s => format!("{s} seconds"),
    }
}

/// When, given in milliseconds, as the buddy's clock has it and every app says it:
/// "Today 14:47", "29 Oct", "29 Oct 2025" (`look::when`).
pub fn date(ms: u64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    look::when(Some(look::local((ms / 1000) as i64)), look::local(now))
}

/// A button that has the keys from the start: a screen's one thing to do.
pub fn keyed_button() -> Button {
    let mut button = Button::default();
    button.focused = true;
    button
}

/// A list that has the keys from the start.
pub fn keyed_list() -> List {
    let mut list = List::default();
    list.focused = true;
    list
}

/// Moves which of a page's `count` things has the keys: Tab and Down onwards, Shift-Tab and Up
/// back, round at the ends. Whether it moved.
pub fn step(focus: &mut usize, count: usize, input: &Input) -> bool {
    let Input::Key { key, modifiers, .. } = input else { return false };
    if count == 0 {
        return false;
    }
    match key {
        Key::Tab if modifiers.shift => *focus = (*focus + count - 1) % count,
        Key::Tab | Key::Down => *focus = (*focus + 1) % count,
        Key::Up => *focus = (*focus + count - 1) % count,
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_refusal_has_words_and_none_is_the_code() {
        let codes = [
            Code::NoVault, Code::VaultExists, Code::Denied, Code::TouchIdUnavailable, Code::FingerprintsChanged, Code::NoApprover, Code::NotReachable,
            Code::NotSameLan, Code::NoMatch, Code::Excluded, Code::BadRequest, Code::BadSession, Code::NotHere, Code::Timeout, Code::Failed, Code::Stale,
            Code::AnotherVault,
        ];
        for code in codes {
            for here in [Some("mac-touch-id"), Some("android-biometric"), None] {
                let words = meaning(&Refusal::new(code, ""), "darkPhoenix", here, "");
                assert!(words.len() > 20, "{code:?}: {words}");
                assert!(!words.contains('_'), "{code:?} reads as a code: {words}");
            }
        }
        // On a device the Mac is named; on the device itself it is "this device", by its sensor.
        assert!(meaning(&Refusal::new(Code::NotReachable, ""), "darkPhoenix", None, "").starts_with("darkPhoenix"));
        assert!(meaning(&Refusal::new(Code::TouchIdUnavailable, ""), "darkPhoenix", Some("mac-touch-id"), "").contains("this device"));
        for code in [Code::Denied, Code::TouchIdUnavailable, Code::FingerprintsChanged, Code::VaultExists] {
            let phone = meaning(&Refusal::new(code, ""), "darkPhoenix", Some("android-biometric"), "");
            assert!(!phone.contains("Touch ID") && !phone.contains("Mac"), "{code:?}: {phone}");
        }
        // A device that asks a phone names the phone's sensor, not Touch ID.
        for code in [Code::Denied, Code::TouchIdUnavailable, Code::FingerprintsChanged] {
            let asked = meaning(&Refusal::new(code, ""), "Pixel", None, "android-biometric");
            assert!(!asked.contains("Touch ID") && !asked.contains("Mac") && !asked.contains("lid"), "{code:?}: {asked}");
        }
        assert!(meaning(&Refusal::new(Code::Denied, ""), "Pixel", None, "android-biometric").starts_with("Your fingerprint on Pixel"));
    }

    #[test]
    fn words_off_the_mac_never_name_apple_passwords() {
        for os in ["android", "linux"] {
            for words in [keeper_on(os), save_code_on(os)] {
                assert!(!words.contains("Apple") && !words.contains("iCloud") && !words.contains("Touch ID"), "{os}: {words}");
            }
        }
        assert_eq!(keeper_on("macos"), "Apple Passwords");
        assert!(save_code_on("macos").contains("Apple Passwords"));
        // The fingerprint-changed words go by the device's own sensor.
        assert!(!sensor_named("android-biometric").contains("Touch ID"));
    }

    #[test]
    fn a_pairings_digits_are_six_however_spaced() {
        assert!(six_digits("381 204") && six_digits("381204"));
        assert!(!six_digits("38 120") && !six_digits("") && !six_digits("381 2045") && !six_digits("381-204"));
    }

    /// A refused pairing says what the service said, as a sentence, but for the network, whose
    /// usual words say more.
    #[test]
    fn a_refused_pairing_is_said_in_its_own_words() {
        let said = |code, message: &str| pairing_meaning(&Refusal::new(code, message), "darkPhoenix");
        assert_eq!(
            said(Code::NotHere, "Update Spatiand on darkPhoenix to pair this device: it pairs the older way, which is no longer safe"),
            "Update Spatiand on darkPhoenix to pair this device: it pairs the older way, which is no longer safe."
        );
        assert_eq!(said(Code::Denied, "the owner of darkPhoenix did not allow it: nothing was paired"), "The owner of darkPhoenix did not allow it: nothing was paired.");
        assert_eq!(said(Code::Failed, ""), "Not paired with darkPhoenix.");
        assert!(said(Code::NotReachable, "that Mac did not answer on this network").contains("Tailscale"));
    }

    #[test]
    fn codes_are_read_in_halves() {
        assert_eq!(grouped("492038"), "492 038");
        assert_eq!(grouped("49203817"), "4920 3817");
        assert_eq!(grouped("1234"), "1234");
    }

    #[test]
    fn spans_in_words() {
        assert_eq!(span(0), "Every use");
        assert_eq!(span(60), "1 minute");
        assert_eq!(span(300), "5 minutes");
        assert_eq!(span(90), "90 seconds");
    }
}
