//! **The desktop portal's open-link call, answered where no desktop does.**
//!
//! The owner, 2026-12-22: "I think the Spatiand host acts as desktop portal on the remote computer.
//! So it just needs to answer over d-bus. Am I right?"
//!
//! An application in a sandbox opens a link by asking the desktop portal for it:
//! `org.freedesktop.portal.OpenURI` at `org.freedesktop.portal.Desktop` on the session bus. Every
//! Flatpak does (the `xdg-open` inside it is a script that asks, and GIO, Qt and libportal ask by
//! themselves), and some Snaps. With no desktop logged in nobody answers: the bus starts
//! xdg-desktop-portal, which waits for a display that never comes and is stopped after 90 seconds.
//! So there this host has the name and answers that one call. The link goes to the main loop
//! ([`Asked`]), which finds whose it is and treats it as the same application's `xdg-open` (`links`).
//! Everything else asked of the name gets the standard error at once, never silence: whoever is left
//! without a reply waits 25 seconds for one.
//!
//! **Whoever asks is a stranger, and may mean harm**: the session bus is open to all that this account
//! runs, and to much of it that is in a sandbox. So whose a link is, is found from the process that the
//! bus names (`whose`), never from what it says; an answer counts only from whom it was asked (`bus`);
//! what is longer than anything real is refused, and little of it said back; a caller has [`EACH`]
//! links waiting at most, and all of them together [`TOGETHER`], of which the main loop takes one at a
//! time ([`PACE`]); and one that does not let itself be read has nobody wait but itself ([`Asking`]).
//!
//! **A desktop's own portal is never kept from the name** ([`decide`]). Where one is open, its portal has
//! the file choosers, screen sharing and settings of every application there; it asks for the name without
//! replacing an owner, and gives up if there is one. So the name is this host's only while this user has no
//! desktop open here. **Each sign of one is asked for by itself, in this order, and at the first there is
//! the name is let go of**, before anything else is asked ([`Watch::signs`]):
//!
//! * a display server that this user has started, for this session bus, and that answers (`displays`). Every
//!   desktop has one, also one that was started on a terminal, which logind goes on calling a text login;
//! * a session of theirs that logind calls x11, wayland or mir, and not closing;
//! * the user manager's `graphical-session.target`, running or being started;
//! * a display that `DISPLAY` or `WAYLAND_DISPLAY` names in the user manager's environment, which it gives
//!   what it starts, **and that answers**. The variable stays there when the desktop has gone.
//!
//! Where logind or the user manager was here and is gone -- for the moment that its package is upgraded
//! -- nobody says that there is no desktop, and nothing is taken for that ([`Told::of`]).
//!
//! The last sign goes: the name is taken again. Somebody else has it: it is theirs, and asked for when they
//! let go of it. It is asked for so that it can be taken from this host, and not so as to take it from
//! another; but for one, **the portal that a desktop has left behind** ([`Watch::is_left_behind`]), which
//! would go on having the name for as long as the user manager runs, and show nobody what it is asked for.
//!
//! **The notifications' name goes the same way**, `org.freedesktop.Notifications`, which the host has for
//! what applications here say to reach the device (`notifications`): some desktops' own servers ask for it
//! once, too, and give up. One look and one answer ([`a_desktops`]) for both, so this watches on every host
//! that a device can reach, also on one that answers no links.
//!
//! **By events, with no clock.** The buses tell when a login, the target or the name changes
//! ([`SESSION_EVENTS`], [`SYSTEM_EVENTS`]); the system tells of a display's socket that is new or gone
//! (`Displays::told`), and of the end of the process that what was found last stands and falls with
//! ([`Watch::rests_on`]). Each such word is only a reason to look at all of it again, and the thread sleeps
//! between them. One thing tells nobody: that the user manager has been given a display which is in neither
//! of the folders where displays are. For that, and for any event missed, **whoever calls has this host look
//! before they are answered** ([`Service::hear`]). So at the worst one call finds a host here that then lets
//! go of the name, and is told so; asked again, the desktop's portal has it.
//!
//! **And a thread for sound** ([`REALTIME`]). A program of PipeWire's asks, as it starts, whether
//! somebody has the name. With nobody there it asks RTKit for a real-time thread; with somebody there it
//! asks the portal, and never RTKit. So that having the name costs nobody's sound its priority, that
//! question is passed on to RTKit and what RTKit says is passed back, as xdg-desktop-portal does
//! ([`Service::pass_on`]). It has the same outcome: RTKit judges the process whose thread it is, not who
//! asks. It is passed on only for a thread of the process that asks ([`its_own`]). A program in a
//! sandbox knows its threads by other numbers, which xdg-desktop-portal looks up and this does not: it
//! is refused, as it could not reach RTKit before either.
//!
//! **Not here**: files (`OpenFile` and `OpenDirectory`, by descriptor) and every other interface of the
//! portal's; Snap's own launcher (`io.snapcraft.Launcher`). `SPATIAND_PORTAL=off`, or
//! `SPATIAND_LINKS=here`, said to the host, and it never asks for the portal's name. See `docs/remote.md`, "A
//! link opened on a host".
//!
//! The bus is spoken to on a thread of its own (`bus`). The main loop never waits for it, nor it for the
//! main loop, but at the host's end, for so long ([`LAST_WORDS`]): whoever still waits for a link is told
//! that it was not opened.
//!
//! **Nothing else ends it** ([`Service::run`]). A connection that is lost is made again, at once or when
//! the bus is there again, also where there was none as the host started (`bus::Door`, which says what that
//! costs at most); and a failure in this file's own code costs the one thing that it came of.

use std::collections::{HashMap, VecDeque};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use spatiand_host_open::var;
use spatiand_stream::control::{link_for_log, scheme};

use crate::bus::{holding, text, wait, Bus, Door, Failed, Heard, To, LIMITS_EXCEEDED, THE_BUS};
use crate::displays::{Displays, Server, Whose};
use crate::notifications::{self, machine_id, Header, Msg, ALLOW_REPLACEMENT, DO_NOT_QUEUE, ERROR, NO_REPLY_EXPECTED, R, REPLACE_EXISTING, RETURN, SIGNAL, W};
use crate::whose::{began, descriptor_of, has_ended, in_time, line_later, soon, started_with, Process};

/// The portal's name on the session bus, its object, and what is answered there.
const NAME: &str = "org.freedesktop.portal.Desktop";
const OBJECT: &str = "/org/freedesktop/portal/desktop";
const OPEN_URI: &str = "org.freedesktop.portal.OpenURI";
const REQUEST: &str = "org.freedesktop.portal.Request";
/// The version of [`OPEN_URI`] with `OpenURI` in it and no more: 2 has `OpenFile`, 3 `OpenDirectory`.
/// And of [`REALTIME`], which has had no other.
const VERSION: u32 = 1;

/// What PipeWire's programs ask of whoever has the name, each as it starts; and this host's own connection to
/// PipeWire (`route`), as it is made.
const REALTIME: &str = "org.freedesktop.portal.Realtime";
/// Its calls, which RTKit has under the same names, and what they take: a process, a thread of its and
/// the priority.
const THREAD_CALLS: [(&str, &str); 2] = [("MakeThreadRealtimeWithPID", "ttu"), ("MakeThreadHighPriorityWithPID", "tti")];
/// Its properties that are RTKit's, under the same names.
const LIMITS: [&str; 3] = ["MaxRealtimePriority", "MinNiceLevel", "RTTimeUSecMax"];

/// RTKit, on the system bus: its name, its object and its interface.
const RTKIT: &str = "org.freedesktop.RealtimeKit1";
const RTKIT_PATH: &str = "/org/freedesktop/RealtimeKit1";

const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const INTROSPECTABLE: &str = "org.freedesktop.DBus.Introspectable";
const PEER: &str = "org.freedesktop.DBus.Peer";

/// Who knows of a desktop: logind on the system bus, the user manager on the session bus.
const LOGIND: &str = "org.freedesktop.login1";
const LOGIND_PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.systemd1";
const MANAGER_PATH: &str = "/org/freedesktop/systemd1";
/// What the user manager runs while a desktop is logged in.
const TARGET: &str = "graphical-session.target";

/// What the session bus is asked to tell of, beside the name and the user manager's changing hands
/// ([`Bus::follow`]): the manager's target -- loaded, which is all that is said of one not known before,
/// or changed.
const SESSION_EVENTS: [&str; 2] = [
    "type='signal',sender='org.freedesktop.systemd1',member='UnitNew',arg0='graphical-session.target'",
    "type='signal',sender='org.freedesktop.systemd1',member='PropertiesChanged',path='/org/freedesktop/systemd1/unit/graphical_2dsession_2etarget'",
];

/// And the system bus, beside logind's: a session of anybody's beginning, ending or changing (one that
/// began on a terminal may become a desktop's).
const SYSTEM_EVENTS: [&str; 3] = [
    "type='signal',sender='org.freedesktop.login1',member='SessionNew'",
    "type='signal',sender='org.freedesktop.login1',member='SessionRemoved'",
    "type='signal',sender='org.freedesktop.login1',member='PropertiesChanged',path_namespace='/org/freedesktop/login1/session'",
];

/// How long logind is waited for in one look, and the user manager, and RTKit for one question: they
/// answer in a millisecond.
const PATIENCE: Duration = Duration::from_secs(2);

/// How often at most in one look something else is gone by first while the user manager is waited for.
const PUT_OFF: usize = 3;

/// The program of a desktop's portal.
const THEIRS: &str = "xdg-desktop-portal";

/// How many links one caller may have waiting to be opened, and all of them together. A person opens
/// one at a time; the rest are refused at once, and the main loop never hears of them.
const EACH: usize = 16;
const TOGETHER: usize = 64;

/// The main loop takes one link in this long: a program is started for each, on the loop that serves the
/// pictures and the input.
const PACE: Duration = Duration::from_millis(50);

/// How many of one caller's questions, and of all, are with RTKit at once. A program of PipeWire's has
/// one at a time.
const WITH_RTKIT: (usize, usize) = (8, 64);

/// How many messages of one bus are seen to before the other's.
const ROUND: usize = 64;

/// The longest link there is: an argument of a command holds no more, so nothing could open it.
const LONGEST_LINK: usize = 128 * 1024 - 1;

/// The longest name that is looked at: an interface's, a property's, or a request's token.
const LONGEST_NAME: usize = 255;

/// How long the host waits, at its end, for this thread's last words. They take a moment, but where the
/// session bus itself is slow, or stands still.
const LAST_WORDS: Duration = Duration::from_secs(5);

/// How many lines anybody else can have written in the log at once ([`Sparing`]).
const LINES: u64 = 20;

/// The errors that say there is nobody of that name to ask.
const NOBODY: [&str; 2] = ["org.freedesktop.DBus.Error.NameHasNoOwner", "org.freedesktop.DBus.Error.ServiceUnknown"];

// --- whose the name should be ---

/// Who has the name.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Owner {
    Nobody,
    Us,
    /// Somebody else: the program, as the log names it.
    Other(String),
    /// A desktop's portal, whose desktop is not here any more ([`Watch::is_left_behind`]).
    LeftBehind(String),
}

/// What says that this user has a desktop open on this computer, in the order it is asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Sign {
    /// A display server of theirs answers (`displays`): which, as the log names it.
    Display(String),
    /// logind has a session of theirs with a display: its number, and what kind.
    Session(String, String),
    /// The user manager's [`TARGET`] runs, or is being started.
    Target,
    /// The user manager gives what it starts a display that answers: the variable's name.
    Named(&'static str),
}

/// Whether this user has a desktop open on this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Login {
    None,
    Seen(Sign),
    /// Neither logind nor a user manager is here to say, or one of them does not answer.
    Unknown,
}

/// All that decides whose the name should be.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Look {
    owner: Owner,
    login: Login,
    /// Whether the bus has something it could start for the name: a portal installed here.
    startable: bool,
}

/// What this host does about the name.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Stance {
    /// Ask for it.
    Take,
    /// Ask for it, though this one has it.
    TakeFrom(String),
    /// Go on having it.
    Keep,
    /// Let go of it, at once.
    Release(Why),
    /// Leave it alone.
    Leave(Why),
}

/// Why this host does not answer the portal here.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Why {
    /// It was told not to: by which variable.
    Off(&'static str),
    Someone(String),
    Login(Sign),
    CannotTell,
    Refused(String),
    /// There is nobody to have it from.
    NoBus(String),
}

impl std::fmt::Display for Why {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Why::Off(variable) => write!(f, "{variable} is set for this host"),
            Why::Someone(who) => write!(f, "{who} has {NAME}"),
            Why::Login(Sign::Display(server)) => write!(f, "a desktop is logged in here (the display of {server})"),
            Why::Login(Sign::Session(id, kind)) => write!(f, "a desktop is logged in here (logind's session {id}, {kind})"),
            Why::Login(Sign::Target) => write!(f, "a desktop is logged in here ({TARGET})"),
            Why::Login(Sign::Named(variable)) => write!(f, "a desktop is logged in here ({variable} in the user manager's environment)"),
            Why::CannotTell => write!(f, "this computer has a desktop portal of its own, and nothing here says whether a desktop is logged in"),
            Why::Refused(error) => write!(f, "the session bus did not give this host the name ({error})"),
            Why::NoBus(error) => write!(f, "there is no session bus here for an application to ask on ({error})"),
        }
    }
}

/// **Whether what a desktop answers is a desktop's here, and not this host's**: the portal's name, and the
/// notifications'. Why, if so.
fn a_desktops(look: &Look) -> Option<Why> {
    match &look.login {
        Login::Seen(sign) => Some(Why::Login(sign.clone())),
        // Nobody to say whether there is one: then only where there is no portal of the computer's own, as
        // each with a desktop has, that this could be in the way of.
        Login::Unknown if look.startable => Some(Why::CannotTell),
        Login::Unknown | Login::None => None,
    }
}

/// **Whose the portal's name should be.** One rule for taking it, leaving it, letting go of it and taking it
/// again; see the top of this file.
fn decide(look: &Look) -> Stance {
    match (&look.owner, a_desktops(look)) {
        (Owner::LeftBehind(who), _) if look.login == Login::None => Stance::TakeFrom(who.clone()),
        (Owner::Other(who) | Owner::LeftBehind(who), _) => Stance::Leave(Why::Someone(who.clone())),
        (Owner::Us, Some(why)) => Stance::Release(why),
        (Owner::Nobody, Some(why)) => Stance::Leave(why),
        (Owner::Us, None) => Stance::Keep,
        (Owner::Nobody, None) => Stance::Take,
    }
}

/// Whether the host was told to leave the portal alone, and by which variable.
fn off(env: &dyn Fn(&str) -> Option<String>) -> Option<&'static str> {
    if env(var::LINKS).as_deref() == Some("here") {
        return Some("SPATIAND_LINKS=here");
    }
    (env("SPATIAND_PORTAL").as_deref() == Some("off")).then_some("SPATIAND_PORTAL=off")
}

fn from_environment(key: &str) -> Option<String> {
    std::env::var(key).ok()
}

// --- what logind and the user manager say ---

/// What came of asking one of them.
#[derive(Debug, PartialEq, Eq)]
enum Told<T> {
    Yes(T),
    /// There is none here, and never was.
    Absent,
    /// There is, or was, and it gave no answer to go by.
    Silent,
}

impl<T> Told<T> {
    /// From the answer, and whether this host has ever seen the one that was asked. **One that was here
    /// and has gone does not say that there is no desktop**: logind goes for a moment as its package is
    /// upgraded, whoever is logged in.
    fn of(asked: Result<T, Failed>, was_here: bool) -> Told<T> {
        match asked {
            Ok(told) => Told::Yes(told),
            Err(Failed::Refused(error)) if !was_here && NOBODY.contains(&error.as_str()) => Told::Absent,
            Err(_) => Told::Silent,
        }
    }
}

/// A login session of this user's, as logind describes it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Session {
    id: String,
    /// Its object.
    path: String,
    /// `user`, `greeter`, `manager`...
    class: String,
    /// `x11`, `wayland`, `mir`, `tty`...
    kind: String,
    /// `active`, `online`, `closing`...
    state: String,
    /// The process that it began with, and ends with.
    leader: i32,
}

impl Session {
    /// Whether it is a desktop's, and not on its way out.
    fn is_a_desktops(&self) -> bool {
        self.class.starts_with("user") && ["x11", "wayland", "mir"].contains(&self.kind.as_str()) && self.state != "closing"
    }
}

/// What the user manager says.
#[derive(Debug, PartialEq, Eq)]
enum Manager {
    /// [`TARGET`] runs, or is being started.
    Target,
    /// It does not; and the environment it gives what it starts, each `NAME=value`.
    Environment(Vec<String>),
}

/// What a variable is in an environment as the user manager has it.
fn value_of(environment: &[String], name: &str) -> Option<String> {
    environment.iter().filter_map(|entry| entry.split_once('=')).find(|(key, _)| *key == name).map(|(_, value)| value.to_string())
}

/// With no sign of a desktop: whether there is none, from what became of asking the two who know of it.
fn unless_silent<A, B>(sessions: &Told<A>, manager: &Told<B>) -> Login {
    match (sessions, manager) {
        // One that is here and says nothing may be the one that knows.
        (Told::Silent, _) | (_, Told::Silent) | (Told::Absent, Told::Absent) => Login::Unknown,
        _ => Login::None,
    }
}

/// An array's elements, each read by `one` from where it starts.
fn each(r: &mut R, element_alignment: usize, mut one: impl FnMut(&mut R) -> Result<(), String>) -> Result<(), String> {
    let length = r.u32()? as usize;
    r.align(element_alignment)?;
    let end = r.p.checked_add(length).ok_or("an array of no real length")?;
    while r.p < end {
        r.align(element_alignment)?;
        one(r)?;
    }
    if r.p > end {
        return Err("what is in an array runs past it".into());
    }
    Ok(())
}

/// logind's `ListSessions`: the number and the object of each session of the user `uid`.
fn sessions_of(m: &Msg, uid: u32) -> Result<Vec<(String, String)>, String> {
    let mut found = Vec::new();
    each(&mut holding(m, "a(susso)")?, 8, |r| {
        let (id, user) = (r.s()?, r.u32()?);
        r.skip(b"ss")?;
        let path = r.s()?;
        if user == uid {
            found.push((id, path));
        }
        Ok(())
    })?;
    Ok(found)
}

/// The strings among `a{sv}`, by name -- an object's properties, a call's options -- and the numbers of
/// 32 bits, as they are written. What is neither is stepped over.
fn strings(r: &mut R) -> Result<HashMap<String, String>, String> {
    let mut found = HashMap::new();
    each(r, 8, |r| {
        let key = r.s()?;
        let kind = r.g()?;
        match kind.as_str() {
            "s" => drop(found.insert(key, r.s()?)),
            "u" => drop(found.insert(key, r.u32()?.to_string())),
            _ => r.skip(kind.as_bytes())?,
        }
        Ok(())
    })?;
    Ok(found)
}

/// The user manager's `ListUnitsByPatterns`: whether one of the units runs, or is being started.
fn running(m: &Msg) -> Result<bool, String> {
    let mut found = false;
    each(&mut holding(m, "a(ssssssouso)")?, 8, |r| {
        r.skip(b"sss")?;
        let state = r.s()?;
        r.skip(b"sso")?;
        let (job, what) = (r.u32()?, r.s()?);
        r.skip(b"o")?;
        found |= matches!(state.as_str(), "active" | "activating" | "reloading") || (job != 0 && what != "stop");
        Ok(())
    })?;
    Ok(found)
}

/// A list of strings, `as`: alone, or as a property's value.
fn list(m: &Msg) -> Result<Vec<String>, String> {
    let mut r = match m.signature.as_str() {
        "v" => {
            let mut r = R::new(&m.body, m.big);
            let kind = r.g()?;
            if kind != "as" {
                return Err(format!("{kind:?} where \"as\" was expected"));
            }
            r
        }
        _ => holding(m, "as")?,
    };
    let mut found = Vec::new();
    each(&mut r, 4, |r| {
        found.push(r.s()?);
        Ok(())
    })?;
    Ok(found)
}

// --- looking ---

/// Both buses, and what is asked of them; and the displays here.
struct Watch {
    bus: Bus,
    to_bus: Door,
    /// The system bus, which is gone to when it is asked something.
    system: Bus,
    to_system: Door,
    displays: Displays,
    /// **The process that what was found stands and falls with**: the display server's, or the one that a
    /// desktop's login began with. This has something to be read once it has ended, which nobody else tells of:
    /// a server may be killed, and leaves its socket; and a session that begins to close stays so for as long
    /// as anything of it runs.
    rests_on: Option<Arc<OwnedFd>>,
    /// Which of those that would know of a desktop there ever were here, while this host ran.
    seen: Seen,
    /// The user manager that was asked to tell of its units, which it does only then: its connection.
    tells_of_units: Option<String>,
}

#[derive(Default)]
struct Seen {
    system_bus: bool,
    logind: bool,
    manager: bool,
}

/// The session bus is asked to tell of all that decides whose the name should be.
fn on_the_session_bus(bus: &mut Bus, until: Option<Instant>) -> Result<(), Failed> {
    bus.follow(NAME, true, until)?;
    bus.follow(MANAGER, true, until)?;
    for rule in SESSION_EVENTS {
        bus.listen(rule, until)?;
    }
    Ok(())
}

/// The system bus, the same. RTKit's coming and going says nothing of a desktop.
fn on_the_system_bus(bus: &mut Bus, until: Option<Instant>) -> Result<(), Failed> {
    bus.follow(LOGIND, true, until)?;
    bus.follow(RTKIT, false, until)?;
    for rule in SYSTEM_EVENTS {
        bus.listen(rule, until)?;
    }
    Ok(())
}

impl Watch {
    /// With neither bus gone to yet.
    fn new(to_bus: Door, to_system: Door, displays: Displays) -> Watch {
        Watch { bus: Bus::none(), to_bus, system: Bus::none(), to_system, displays, rests_on: None, seen: Seen::default(), tells_of_units: None }
    }

    /// This computer's own.
    fn here() -> Watch {
        // The session bus tells by a descriptor who is on it ([`Connected`]).
        let to_bus = Door::to(notifications::session_bus(), true, on_the_session_bus);
        Watch::new(to_bus, Door::to(notifications::system_bus(), false, on_the_system_bus), Displays::here())
    }

    /// Whether anything has changed since the last look began, or since this was asked. What happens on one
    /// bus is a reason to go to the other, if that is away. (Not to the same: one that says something and
    /// hangs up, over and over, would be a reason without end.) What happens to a display is one to go to both.
    fn has_news(&mut self) -> bool {
        let ended = self.rests_on.take_if(|process| has_ended(process)).is_some();
        let beside = self.displays.told() || ended;
        let (here, there) = (std::mem::take(&mut self.bus.news), std::mem::take(&mut self.system.news));
        if (here || beside) && self.system.gone().is_some() {
            self.to_system.knock();
        }
        if (there || beside) && self.bus.gone().is_some() {
            self.to_bus.knock();
        }
        here || there || beside
    }

    /// What tells of anything that has changed, beside the session bus.
    fn beside_the_bus(&self) -> impl Iterator<Item = RawFd> + '_ {
        [self.system.fd(), self.displays.fd(), self.rests_on.as_ref().map(|process| process.as_raw_fd())].into_iter().flatten()
    }

    /// Everything that decides whose the name should be, asked for again. With a desktop here and the name
    /// this host's there is nothing more to be asked: it is to be let go of.
    fn look(&mut self) -> Look {
        self.bus.news = false;
        self.system.news = false;
        let (login, sure) = self.login();
        if matches!(login, Login::Seen(_)) {
            if self.bus.has(NAME) {
                return Look { owner: Owner::Us, login, startable: false };
            }
            // Whoever took it from this host took it for this desktop.
            self.bus.robbed_by = None;
        }
        let owner = self.owner(login == Login::None && sure);
        // Asked only where it decides.
        let startable = login == Login::Unknown && self.startable();
        Look { owner, login, startable }
    }

    /// **Whether a desktop is open here**; and, if there is no sign of one, whether logind itself was asked.
    fn login(&mut self) -> (Login, bool) {
        for _ in 0..PUT_OFF {
            if let Some(login) = self.signs(true) {
                return login;
            }
        }
        self.signs(false).unwrap_or((Login::Unknown, false))
    }

    /// **Each sign of a desktop, asked for by itself, and the first there is ends it.** The displays first,
    /// for which nobody has to be waited for. The user manager last: just as a desktop begins it has the most
    /// to do. So with `put_off` it is waited for only until something else can be heard: `None`, for this to
    /// begin again.
    fn signs(&mut self, put_off: bool) -> Option<(Login, bool)> {
        // To each its own. The user manager is not to be late because logind was: its answer would come
        // after all, be news, and have this look again, for as long as logind said nothing.
        let until = || Instant::now() + PATIENCE;
        self.rests_on = None;
        self.displays.told();
        if let Some(server) = self.displays.open() {
            let who = server.process.map_or("a program".into(), |(pid, name)| format!("{} (process {pid})", shown(&name)));
            self.rests_on = server.ends;
            return Some((Login::Seen(Sign::Display(format!("{who}, {}", shown(&server.at.to_string_lossy())))), false));
        }
        let sessions = self.sessions(Some(until()));
        if let Told::Yes(sessions) = &sessions {
            if let Some(session) = self.desktop_among(sessions, Some(until())) {
                return Some((Login::Seen(session), false));
            }
        }
        let others = self.beside_the_bus().filter(|_| put_off).collect();
        self.bus.unless = others;
        let until = until();
        let manager = self.manager(Some(until));
        self.bus.unless.clear();
        if matches!(manager, Err(Failed::Late)) && Instant::now() < until {
            return None;
        }
        self.seen.manager |= self.bus.seen(MANAGER);
        let manager = Told::of(manager, self.seen.manager);
        match &manager {
            Told::Yes(Manager::Target) => return Some((Login::Seen(Sign::Target), false)),
            Told::Yes(Manager::Environment(environment)) => {
                // One that was named to the user manager is this session's, wherever its server is.
                let named = self.displays.named_by(&|name| value_of(environment, name)).into_iter();
                let its = |server: &Server| server.whose != Whose::Others;
                if let Some((variable, server)) = named.into_iter().find(|(_, server)| server.as_ref().is_none_or(its)) {
                    self.rests_on = server.and_then(|server| server.ends);
                    return Some((Login::Seen(Sign::Named(variable)), false));
                }
            }
            _ => {}
        }
        Some((unless_silent(&sessions, &manager), matches!(sessions, Told::Yes(_))))
    }

    /// The first session with a desktop: from now on this hears of its end.
    fn desktop_among(&mut self, sessions: &[Session], until: Option<Instant>) -> Option<Sign> {
        for session in sessions.iter().filter(|session| session.is_a_desktops()) {
            self.rests_on = descriptor_of(session.leader).ok().filter(|leader| !has_ended(leader)).map(Arc::new);
            // One whose first process has just ended is closing, which logind may not have seen as it said that.
            // (Or logind knows of none, or it is not to be had: then it is as logind says.)
            let again = |system: &mut Bus| session_at(system, &session.id, &session.path, until).map_or(true, |again| again.is_some_and(|again| again.is_a_desktops()));
            if self.rests_on.is_some() || again(&mut self.system) {
                return Some(Sign::Session(session.id.clone(), session.kind.clone()));
            }
        }
        None
    }

    /// Who has the name; and with `no_desktop` here, whether that is a desktop's portal all the same.
    fn owner(&mut self, no_desktop: bool) -> Owner {
        // Followed as it is, it is asked again here with everything else.
        let _ = self.bus.ask_owner(NAME, None);
        match self.bus.owner(NAME).map(str::to_string) {
            None => Owner::Nobody,
            Some(owner) if self.bus.is_me(&owner) => Owner::Us,
            Some(owner) => {
                let Some(process) = self.process_of(&owner) else { return Owner::Other("another program".into()) };
                let who = format!("{} (process {})", program(process.pid), process.pid);
                // (Whoever took it from this host, which saw no desktop then either, knows better.)
                if no_desktop && self.bus.robbed_by.as_ref() != Some(&owner) && self.is_left_behind(&process) {
                    Owner::LeftBehind(who)
                } else {
                    Owner::Other(who)
                }
            }
        }
    }

    /// **Whether a desktop's portal has been left behind by its desktop**, for which there is no sign any more.
    /// Only the desktops that stop the user manager's [`TARGET`] have it stopped too. Of the others it goes on,
    /// with the name, and nobody sees what it shows: a link waits there for a choice that nobody can make (seen
    /// of LXQt and XFCE on 2026-12-23).
    ///
    /// To take the name from the portal of a desktop that is there would cost that one its file choosers. So
    /// this one has to be xdg-desktop-portal, to let its environment be read, and to have no display that
    /// answers by what that says, whoever has it. One whose server began later than this did is another's: the
    /// login screen's, on the number that the desktop had.
    fn is_left_behind(&mut self, portal: &Connected) -> bool {
        if program(portal.pid) != THEIRS {
            return false;
        }
        let Some(said) = started_with(portal.pid, &["WAYLAND_DISPLAY", "XDG_RUNTIME_DIR", "DISPLAY"], soon()) else { return false };
        let since = began(portal.pid);
        // One that cannot be told is taken for its.
        let is_its = |server: &Option<Server>| server.as_ref().and_then(|server| server.began).zip(since).is_none_or(|(server, portal)| server <= portal);
        let its = self.displays.named_by(&|name| said.get(name).cloned()).into_iter().map(|(_, server)| server).find(is_its);
        if let Some(server) = its {
            // Of whose end this hears, whoever had it started.
            self.rests_on = server.and_then(|server| server.ends);
            return false;
        }
        portal.is_there()
    }

    /// The process that made a connection, by the bus's word.
    fn process_of(&mut self, connection: &str) -> Option<Connected> {
        if self.bus.takes_descriptors {
            let m = self.bus.ask(THE_BUS, "GetConnectionCredentials", "s", text(connection), None).ok()?;
            return connected(m).ok()?;
        }
        // Without them there is the number alone. (dbus-broker hangs up on whoever asks for the other and has not
        // said that it takes any.)
        let m = self.bus.ask(THE_BUS, "GetConnectionUnixProcessID", "s", text(connection), None).ok()?;
        let pid = holding(&m, "u").and_then(|mut r| r.u32()).ok()?;
        Some(Connected { pid: i32::try_from(pid).ok()?, itself: None })
    }

    /// The bus has something it could start for the name.
    fn startable(&mut self) -> bool {
        let names = self.bus.ask(THE_BUS, "ListActivatableNames", "", W::default(), None);
        // Where even that cannot be told, as if it had.
        names.map_err(|_| ()).and_then(|m| list(&m).map_err(|_| ())).map_or(true, |names| names.iter().any(|n| n == NAME))
    }

    fn sessions(&mut self, until: Option<Instant>) -> Told<Vec<Session>> {
        if self.system.gone().is_some() && self.to_system.is_due() {
            match self.to_system.open(until) {
                Ok(system) => self.system = system,
                // There never was one. Any other failure is of one that is here and does not answer.
                Err(Failed::Gone(e)) if !self.seen.system_bus && matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) => return Told::Absent,
                Err(_) => {}
            }
            self.seen.system_bus = true;
        }
        let sessions = logind_sessions(&mut self.system, until);
        self.seen.logind |= self.system.seen(LOGIND);
        Told::of(sessions, self.seen.logind)
    }

    fn manager(&mut self, until: Option<Instant>) -> Result<Manager, Failed> {
        let to = To(MANAGER, MANAGER_PATH, "org.freedesktop.systemd1.Manager");
        if self.tells_of_units.is_none() || self.tells_of_units.as_deref() != self.bus.owner(MANAGER) {
            match self.bus.ask(to, "Subscribe", "", W::default(), until) {
                Ok(_) => {}
                Err(Failed::Refused(error)) if error == "org.freedesktop.systemd1.AlreadySubscribed" => {}
                Err(failed) => return Err(failed),
            }
            self.tells_of_units = self.bus.owner(MANAGER).map(str::to_string);
        }
        // Only the units it has loaded: asked for by name, one that is not would be loaded, which is
        // an event, for which this would look again.
        let mut patterns = W::default();
        patterns.array(4, |_| {});
        patterns.array(4, |w| w.s(TARGET));
        if running(&self.bus.ask(to, "ListUnitsByPatterns", "asas", patterns, until)?)? {
            return Ok(Manager::Target);
        }
        let mut property = text(to.2);
        property.s("Environment");
        Ok(Manager::Environment(list(&self.bus.ask(To(MANAGER, MANAGER_PATH, PROPERTIES), "Get", "ss", property, until)?)?))
    }
}

/// **The process that made a connection**, as the bus has it from then. The connection may outlive it,
/// and its number be another's by now.
struct Connected {
    pid: i32,
    /// The process itself, whatever has its number: a descriptor, which the bus gives (dbus-daemon from 1.16 on,
    /// and dbus-broker) where the kernel does (6.5). `None` from an older one, where there is the number alone.
    itself: Option<OwnedFd>,
}

impl Connected {
    /// Whether it still has its number. Asked **after** something was read by that: then it was read of
    /// this process. (One that has ended keeps it until whoever started it has heard of its end.)
    fn is_there(&self) -> bool {
        let Some(itself) = &self.itself else { return true };
        // Signal 0 is none: it is only seen whether there is somebody to have it.
        // SAFETY: a descriptor that this holds, and no memory that is read or written.
        let sent = unsafe { libc::syscall(libc::SYS_pidfd_send_signal, itself.as_raw_fd(), 0, std::ptr::null::<libc::siginfo_t>(), 0) };
        sent == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
}

/// The bus's `GetConnectionCredentials`. `None`: it names no process, or one with a descriptor that did
/// not come, whose number alone is not to be gone by.
fn connected(mut m: Msg) -> Result<Option<Connected>, String> {
    let (mut pid, mut descriptor) = (None, None);
    each(&mut holding(&m, "a{sv}")?, 8, |r| {
        let (name, kind) = (r.s()?, r.g()?);
        match (name.as_str(), kind.as_str()) {
            ("ProcessID", "u") => pid = i32::try_from(r.u32()?).ok(),
            ("ProcessFD", "h") => descriptor = Some(r.u32()? as usize),
            _ => r.skip(kind.as_bytes())?,
        }
        Ok(())
    })?;
    let Some(pid) = pid else { return Ok(None) };
    let itself = match descriptor {
        Some(at) if at >= m.descriptors.len() => return Ok(None),
        Some(at) => m.descriptors.swap_remove(at).take(),
        None => None,
    };
    Ok(Some(Connected { pid, itself }))
}

/// This user's sessions, asked of logind.
fn logind_sessions(bus: &mut Bus, until: Option<Instant>) -> Result<Vec<Session>, Failed> {
    // SAFETY: getuid cannot fail and touches no memory.
    let uid = unsafe { libc::getuid() };
    let all = bus.ask(To(LOGIND, LOGIND_PATH, "org.freedesktop.login1.Manager"), "ListSessions", "", W::default(), until)?;
    let mut sessions = Vec::new();
    for (id, path) in sessions_of(&all, uid)? {
        sessions.extend(session_at(bus, &id, &path, until)?);
    }
    Ok(sessions)
}

/// One of them, as it is now. `None`: it has ended.
fn session_at(bus: &mut Bus, id: &str, path: &str, until: Option<Instant>) -> Result<Option<Session>, Failed> {
    let described = match bus.ask(To(LOGIND, path, PROPERTIES), "GetAll", "s", text("org.freedesktop.login1.Session"), until) {
        Ok(m) => strings(&mut holding(&m, "a{sv}")?)?,
        Err(Failed::Refused(error)) if ["org.freedesktop.DBus.Error.UnknownObject", "org.freedesktop.login1.NoSuchSession"].contains(&error.as_str()) => return Ok(None),
        Err(failed) => return Err(failed),
    };
    let get = |key: &str| described.get(key).cloned().unwrap_or_default();
    let leader = get("Leader").parse().unwrap_or(0);
    Ok(Some(Session { id: id.into(), path: path.into(), class: get("Class"), kind: get("Type"), state: get("State"), leader }))
}

/// What a process is called: the file its command line begins with.
fn program(pid: i32) -> String {
    let read = move || {
        let mut line = Vec::new();
        if let Ok(file) = std::fs::File::open(format!("/proc/{pid}/cmdline")) {
            let _ = file.take(4096).read_to_end(&mut line);
        }
        line
    };
    let line = in_time(soon(), pid, read).unwrap_or_default();
    let first = line.split(|b| *b == 0).next().unwrap_or_default();
    let name = shown(&String::from_utf8_lossy(first.rsplit(|b| *b == b'/').next().unwrap_or_default()));
    if name.is_empty() { "a program".into() } else { name }
}

/// What somebody else wrote, as it may be said back to them, or in the log: the beginning of it, and
/// nothing in it that is not plain text.
fn shown(text: &str) -> String {
    const MOST: usize = 80;
    let mut shown: String = text.chars().take(MOST).flat_map(char::escape_debug).collect();
    if text.chars().nth(MOST).is_some() {
        shown.push_str("...");
    }
    shown
}

// --- answering ---

/// A link asked for through the portal, for the main loop to see to.
pub struct Asked {
    pub id: u64,
    pub url: String,
    /// The process that asked and those it descends from (`whose::line_of`), as they were when it
    /// did: it may have gone since. None, where it had gone already.
    pub line: Vec<Process>,
}

/// **A link while it is read who asks for it**, by a thread of its own (`whose::line_later`): a process can keep
/// whoever reads it waiting, and everybody else is answered meanwhile. Whoever asks has their answer after that,
/// and not before: a script's `gdbus call` is gone with it, and its parents with it.
struct Asking {
    id: u64,
    url: String,
    /// Its request's object, which is the answer.
    handle: String,
    caller: Caller,
    asks: Option<Connected>,
    line: Option<Vec<Process>>,
}

/// The links asked for that the main loop has not taken yet, oldest first: this thread puts them there,
/// and takes back one that nobody waits for any more.
type Waiting = Arc<Mutex<VecDeque<Asked>>>;

/// Held for a moment by either side, and by neither while it does anything else. (One that failed with
/// it in hand has left a list that is whole.)
fn held(waiting: &Waiting) -> MutexGuard<'_, VecDeque<Asked>> {
    waiting.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A request whose `Response` is owed.
struct Request {
    id: u64,
    sender: String,
}

/// An answer to a call: its signature and body, or an error's name -- one of this host's, or as RTKit
/// said it -- and text.
type Answer<'a> = Result<(&'static str, W), (&'a str, String)>;

/// Whom an answer goes to: what is kept of a call that is answered later.
struct Caller {
    name: Option<String>,
    serial: u32,
    /// Whether it wants one.
    waits: bool,
}

impl Caller {
    fn of(m: &Msg) -> Caller {
        Caller { name: m.sender.clone(), serial: m.serial, waits: m.flags & NO_REPLY_EXPECTED == 0 }
    }
}

const INVALID_ARGS: &str = "org.freedesktop.DBus.Error.InvalidArgs";
const UNKNOWN_METHOD: &str = "org.freedesktop.DBus.Error.UnknownMethod";
const NO_REPLY: &str = "org.freedesktop.DBus.Error.NoReply";
const FAILED: &str = "org.freedesktop.portal.Error.Failed";
const NOT_ALLOWED: &str = "org.freedesktop.portal.Error.NotAllowed";

/// What somebody else has written in the log, as often as they like: [`LINES`] at once, then one a
/// second, and with the next one how many there would have been.
#[derive(Default)]
pub struct Sparing {
    /// When all of them can be written at once again.
    all_by: Option<Instant>,
    left_out: u32,
}

impl Sparing {
    pub const fn new() -> Sparing {
        Sparing { all_by: None, left_out: 0 }
    }

    /// Whether a line is written now, and then what is said after it.
    pub fn say(&mut self, now: Instant) -> Option<String> {
        let all_by = self.all_by.map_or(now, |at| at.max(now)) + Duration::from_secs(1);
        if all_by > now + Duration::from_secs(LINES) {
            self.left_out = self.left_out.saturating_add(1);
            return None;
        }
        self.all_by = Some(all_by);
        Some(match std::mem::take(&mut self.left_out) {
            0 => String::new(),
            more => format!(" ({more} more lines like this one were left out)"),
        })
    }
}

/// **A line in the log that somebody else can cause as often as they like**: `log_sparingly!(info, "...")`. Each
/// place that has one has a [`Sparing`] of its own, so that whoever fills the log with one of them hides none of
/// the others.
macro_rules! log_sparingly {
    ($level:ident, $($line:tt)+) => {{
        static SPARING: std::sync::Mutex<$crate::portal::Sparing> = std::sync::Mutex::new($crate::portal::Sparing::new());
        let said = SPARING.lock().unwrap_or_else(std::sync::PoisonError::into_inner).say(std::time::Instant::now());
        if let Some(more) = said {
            log::$level!("{}{more}", format_args!($($line)+));
        }
    }};
}
pub(crate) use log_sparingly;

/// **A line in the log that anybody on the session bus can cause.**
pub fn log_for_a_caller(line: &str) {
    log_sparingly!(info, "portal: {line}");
}

/// What this thread is told by another.
enum Word {
    /// Whether the link asked for as this was opened, on the device or here.
    Answer(u64, bool),
    /// It is a good moment to look at everything again.
    Look,
    /// Who asked for this, as `whose` has it.
    Asks(u64, Vec<Process>),
}

/// How it is told: a word, and a byte that has it look.
#[derive(Clone)]
struct Says {
    words: Sender<Word>,
    wake: Arc<UnixStream>,
}

impl Says {
    fn say(&self, word: Word) {
        if self.words.send(word).is_ok() {
            // Full of bytes not yet read, it wakes for those.
            let _ = (&*self.wake).write(&[1]);
        }
    }
}

/// `notifications::left_to_a_desktop`, or a test in its place.
type Notices = Box<dyn FnMut(bool) -> bool + Send>;

struct Service {
    watch: Watch,
    /// Whether links are answered here. Where they are not, the portal's name is nothing to this host.
    links: bool,
    /// Who is told, at each look, whether the notifications' name is to be left to a desktop too.
    notices: Notices,
    /// To be looked at again, for a reason that is no event.
    to_look: bool,
    /// What the log was last told: `None`, that this host answers.
    said: Option<Option<Why>>,
    /// Whoever takes the name and lets go of it again and again is in the log no more often than this.
    sparing: Sparing,
    /// The requests open, by their object's path.
    requests: HashMap<String, Request>,
    next: u64,
    /// Requests already answered whose `Response` waits: for the call's own reply to go first, or for a
    /// connection to go out on.
    answered: Vec<(u64, bool)>,
    /// What was passed on to RTKit and is not answered yet, oldest first.
    passed: VecDeque<Passed>,
    /// The links of which it is not known yet who asks, oldest first.
    asking: VecDeque<Asking>,
    waiting: Waiting,
    words: Receiver<Word>,
    /// A byte comes for each word, and the end when the host is done with this.
    wake: Arc<UnixStream>,
    /// For the threads that read who asks.
    says: Says,
    over: bool,
    /// Which bus the requests were asked for on.
    on: String,
    /// The last connection has been lost, for this, which the log is told of with what comes of it.
    lost: Option<String>,
}

impl Service {
    /// With what the main loop says it things by.
    fn new(mut watch: Watch, links: bool, notices: Notices, waiting: Waiting) -> io::Result<(Service, Says)> {
        let (words, said) = channel();
        let (wake, woken) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        woken.set_nonblocking(true)?;
        let (says, wake) = (Says { words, wake: Arc::new(wake) }, Arc::new(woken));
        for door in [&mut watch.to_bus, &mut watch.to_system] {
            door.over = Some(wake.clone());
        }
        let service = Service {
            watch,
            links,
            notices,
            to_look: false,
            said: None,
            sparing: Sparing::default(),
            requests: HashMap::new(),
            next: 0,
            answered: Vec::new(),
            passed: VecDeque::new(),
            asking: VecDeque::new(),
            waiting,
            words: said,
            wake,
            says: says.clone(),
            over: false,
            on: String::new(),
            lost: None,
        };
        Ok((service, says))
    }

    /// Whether the name is this host's.
    fn ours(&self) -> bool {
        self.watch.bus.has(NAME)
    }

    /// **Until the host is done with this, and nothing else ends it.** Whatever this takes up is taken off
    /// its list before it is done, so that a failure on the way costs that one thing, and is not come back to.
    fn run(&mut self) {
        while !self.over {
            // So many of each at a time. Whoever calls without end keeps this neither from the other
            // bus, nor from a look that is due, nor from the host's end.
            let mut more = self.hear();
            more |= self.hear_the_system_bus();
            self.give_up_on_rtkit();
            if self.woken() {
                self.over = true;
                self.last_words();
                return;
            }
            self.watch.to_bus.listen();
            self.to_look |= self.watch.to_system.listen() | self.watch.has_news();
            if self.watch.bus.gone().is_some() {
                more |= self.go_to_the_bus();
            } else if self.to_look {
                // Once for all that has arrived.
                self.look();
                more = true;
            }
            let ways = [self.watch.bus.fd(), self.watch.to_bus.fd(), self.watch.to_system.fd()];
            let fds: Vec<_> = ways.into_iter().flatten().chain(self.watch.beside_the_bus()).chain([self.wake.as_raw_fd()]).collect();
            // For as long as it takes, or while somebody waits for RTKit's word, as long as it is given.
            let until = if more { Some(Instant::now()) } else { self.passed.front().map(|passed| passed.until) };
            wait(&fds, libc::POLLIN, until);
        }
    }

    /// What the main loop has said, of the links it took, goes out, and what is known now of who asks. Whether
    /// the host is done with this.
    fn woken(&mut self) -> bool {
        // Its bytes first, and then what they came for: what comes in between has one that is still to
        // be read.
        let over = match (&*self.wake).read(&mut [0; 64]) {
            Ok(read) => read == 0,
            Err(e) => !matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted),
        };
        while let Ok(word) = self.words.try_recv() {
            match word {
                Word::Answer(id, opened) => self.respond(id, opened),
                Word::Look => {
                    self.watch.to_bus.knock();
                    self.watch.to_system.knock();
                    self.to_look = true;
                }
                Word::Asks(id, line) => self.is_known(id, line),
            }
        }
        over
    }

    /// **To the session bus again, or for the first time**, if there is a reason to believe that somebody is
    /// there ([`Door`]). Whether there may be another at once.
    fn go_to_the_bus(&mut self) -> bool {
        let why = |bus: &Bus| bus.gone().map(io::Error::to_string).unwrap_or_default();
        if self.watch.to_bus.is_lost(&self.watch.bus) {
            self.lost = Some(why(&self.watch.bus));
        }
        if self.watch.to_bus.is_due() {
            match self.watch.to_bus.open(None) {
                Ok(bus) => {
                    self.begin_again(bus);
                    return true;
                }
                Err(Failed::Gone(e)) => self.watch.bus.is_gone_for(e),
                Err(failed) => self.watch.bus.is_gone_for(io::Error::other(failed.to_string())),
            }
            if self.watch.to_bus.is_due() {
                return true;
            }
        }
        self.log_the_loss("it is made again when something says that the bus is there");
        if !matches!(self.said, Some(Some(Why::NoBus(_)))) {
            self.say(Some(Why::NoBus(why(&self.watch.bus))));
        }
        false
    }

    /// That the last connection was lost, with what has come of it.
    fn log_the_loss(&mut self, and: &str) {
        let Some(lost) = self.lost.take() else { return };
        if let Some(more) = self.sparing.say(Instant::now()) {
            log::warn!("portal: the connection to the session bus is gone ({lost}); {and}{more}");
        }
    }

    /// What has arrived on the session bus, [`ROUND`] at most. Whether there may be more.
    ///
    /// **Nobody who calls is answered before it is looked whether a desktop is open here**, once for all of
    /// these: a sign of one that nobody told of is seen then. Then the name is let go of, and they are told that
    /// it is not here: asked again, the desktop's own portal has it.
    fn hear(&mut self) -> bool {
        let (mut calls, mut more) = (Vec::new(), true);
        for _ in 0..ROUND {
            match self.watch.bus.next() {
                Ok(Some(Heard::Call(m))) => calls.push(m),
                // Nothing is asked there whose answer is not waited for.
                Ok(Some(Heard::Answer(..) | Heard::Nothing)) => {}
                Ok(None) => {
                    more = false;
                    break;
                }
                // It has gone, which is seen to in its turn. Whoever called has heard so of the bus.
                Err(_) => return false,
            }
        }
        if !calls.is_empty() && self.ours() {
            self.look();
            if self.watch.bus.gone().is_some() {
                return false;
            }
        }
        for m in &calls {
            self.call(m);
        }
        // Whoever called while the bus was asked something for these has been read already, and wakes nobody.
        more || !calls.is_empty()
    }

    /// And on the system bus, where RTKit's word for somebody comes.
    fn hear_the_system_bus(&mut self) -> bool {
        for _ in 0..ROUND {
            match self.watch.system.next() {
                Ok(Some(Heard::Answer(serial, m))) => self.rtkit_says(serial, &m),
                Ok(Some(_)) => {}
                Ok(None) => return false,
                Err(_) => {
                    // Nobody tells of a desktop any more, until there is another ([`Watch::sessions`]).
                    self.to_look |= self.watch.to_system.is_lost(&self.watch.system);
                    return false;
                }
            }
        }
        true
    }

    /// Look at it all again, and do what follows.
    fn look(&mut self) {
        self.to_look = false;
        let looked = catch_unwind(AssertUnwindSafe(|| self.watch.look()));
        let look = looked.unwrap_or_else(|_| {
            log_for_a_caller("this host's own code failed as it looked whether a desktop is logged in here, as said above");
            // It cannot tell then, and no desktop is kept from a name for that.
            Look { owner: if self.ours() { Owner::Us } else { Owner::Nobody }, login: Login::Unknown, startable: true }
        });
        if self.links {
            self.follow(&look);
        }
        let desktop = a_desktops(&look).is_some();
        if (self.notices)(desktop) {
            let whose = if desktop { "left to the desktop here, and what its own server is told is heard" } else { "answered by this host, as no desktop is logged in here" };
            log_sparingly!(info, "portal: notifications are {whose}");
        }
    }

    /// What follows of it for the portal's name.
    fn follow(&mut self, look: &Look) {
        let why = match decide(look) {
            Stance::Keep => None,
            // So that a desktop's portal may take it from this host; and not from anybody who has it.
            Stance::Take => match self.watch.bus.request(NAME, ALLOW_REPLACEMENT | DO_NOT_QUEUE) {
                Ok(true) => None,
                // Somebody was quicker, which the bus says too.
                Ok(false) | Err(Failed::Gone(_)) => return,
                Err(failed) => Some(Why::Refused(failed.to_string())),
            },
            // But for one that no desktop has any more. It lets this be done, and ends then.
            Stance::TakeFrom(who) => match self.watch.bus.request(NAME, ALLOW_REPLACEMENT | REPLACE_EXISTING | DO_NOT_QUEUE) {
                Ok(true) => {
                    if let Some(more) = self.sparing.say(Instant::now()) {
                        log::info!("portal: {who} has been left behind by its desktop, and had {NAME} still: it is this host's now{more}");
                    }
                    None
                }
                Err(Failed::Gone(_)) => return,
                Ok(false) | Err(_) => Some(Why::Someone(who)),
            },
            Stance::Release(why) => {
                self.release();
                Some(why)
            }
            Stance::Leave(why) => Some(why),
        };
        self.say(why);
    }

    /// Whether this host answers the portal, and why not, where that has changed. One that is left out is
    /// said the next time, if it is still so.
    fn say(&mut self, why: Option<Why>) {
        if !self.links {
            return;
        }
        // Which sign of a desktop is the first there is, is nothing new.
        let as_much = |said: &Option<Why>| *said == why || matches!((said, &why), (Some(Why::Login(_)), Some(Why::Login(_))));
        if !self.said.as_ref().is_some_and(as_much) {
            if let Some(more) = self.sparing.say(Instant::now()) {
                match &why {
                    None => log::info!("portal: links asked of the desktop portal here are answered by this host{more}"),
                    Some(why) => log::info!("portal: links asked of the desktop portal here are not answered by this host: {why}{more}"),
                }
                self.said = Some(why);
            }
        }
    }

    /// Let go of the name. Nobody is left waiting for a link: what the main loop has not taken is not
    /// opened any more, and every request ends.
    fn release(&mut self) {
        // Its request's object to each first, which the `Response` is of.
        for asking in std::mem::take(&mut self.asking) {
            self.reply(&asking.caller, Ok(("o", text(&asking.handle))));
        }
        held(&self.waiting).clear();
        // While the name is still this host's: GIO does not hear a `Response` from one that no
        // longer has it, and whoever waited for it would wait for good.
        for id in self.requests.values().map(|r| r.id).collect::<Vec<_>>() {
            self.respond(id, false);
        }
        self.watch.bus.release(NAME);
    }

    /// This is over: whoever still waits is told that their link was not opened, and the name is free.
    /// All of it has reached the bus when this returns.
    fn last_words(&mut self) {
        // For which the bus is waited for, though the host's end has come.
        self.watch.bus.over = None;
        self.woken();
        self.release();
    }

    /// Go on on a new connection to the session bus. What was asked for on the last one is still opened,
    /// and its `Response` owed; whoever had a call open has had the bus end it.
    fn begin_again(&mut self, bus: Bus) {
        for asking in std::mem::take(&mut self.asking) {
            self.requests.retain(|_, request| request.id != asking.id);
        }
        if std::mem::replace(&mut self.on, bus.id.clone()) != bus.id {
            // Another bus, where nobody has asked for anything yet: who did is gone with the last one,
            // and their names here are other people's.
            self.requests.clear();
        }
        self.watch.bus = bus;
        self.watch.tells_of_units = None;
        for passed in std::mem::take(&mut self.passed) {
            self.watch.system.forget(passed.serial);
        }
        self.log_the_loss("it has been made again");
        self.said = None;
        // The name before anything else: GIO hears a `Response` only from who has it.
        self.watch.to_system.knock();
        self.look();
        self.respond_to_the_answered();
    }

    /// RTKit's answer to what was passed on to it as `serial`, or the bus's in its place.
    fn rtkit_says(&mut self, serial: u32, m: &Msg) {
        let at = self.passed.iter().position(|passed| passed.serial == serial);
        if let Some(passed) = at.and_then(|at| self.passed.remove(at)) {
            self.reply(&passed.caller, passed.question.answered(m));
        }
    }

    fn call(&mut self, m: &Msg) {
        if let (true, Some(question)) = (self.ours(), for_rtkit(m)) {
            if let Err(refused) = self.pass_on(m, question) {
                self.reply(&Caller::of(m), Err(refused));
            }
            return;
        }
        let answer = match self.ours() {
            true if m.cut => Some(Err((INVALID_ARGS, "The call is longer than anything that is answered here".into()))),
            true => self.answer(m),
            // On its way here as the name was let go of, or sent to this connection by its own name.
            false => Some(Err(("org.freedesktop.DBus.Error.ServiceUnknown", format!("{NAME} is not here any more")))),
        };
        if let Some(answer) = answer {
            self.reply(&Caller::of(m), answer);
        }
        self.respond_to_the_answered();
    }

    fn respond_to_the_answered(&mut self) {
        for (id, opened) in std::mem::take(&mut self.answered) {
            self.respond(id, opened);
        }
    }

    /// The answer to a call, for whoever wants one. Whether they have it: not sent, it is owed to nobody, as a call
    /// ends with the connection that it came on, of which the bus tells whoever called.
    fn reply(&mut self, to: &Caller, answer: Answer) -> bool {
        if self.watch.bus.gone().is_some() {
            return false;
        }
        if !to.waits {
            return true;
        }
        let mut header = Header { reply_serial: Some(to.serial), destination: to.name.as_deref(), ..Header::default() };
        match answer {
            Ok((signature, body)) => self.watch.bus.tell(RETURN, &header, signature, &body),
            Err((name, why)) => {
                header.error = Some(name);
                self.watch.bus.tell(ERROR, &header, "s", &text(&why))
            }
        }
    }

    /// **Ask RTKit what was asked of the portal.** Its answer goes back when it comes
    /// ([`Service::rtkit_says`]); nothing waits for it here. Refused at once: a thread that is not the
    /// caller's own ([`its_own`]), more questions than anybody has ([`WITH_RTKIT`]), and where there is
    /// no RTKit to ask.
    fn pass_on(&mut self, m: &Msg, question: ForRtkit) -> Result<(), (&'static str, String)> {
        let theirs = self.passed.iter().filter(|passed| passed.caller.name == m.sender).count();
        if theirs >= WITH_RTKIT.0 || self.passed.len() >= WITH_RTKIT.1 {
            return Err((LIMITS_EXCEEDED, "Too many questions for RealtimeKit at once".into()));
        }
        let (interface, member, signature, body) = match &question {
            ForRtkit::Limit(name) => {
                let mut body = text(RTKIT);
                body.s(name);
                (PROPERTIES, "Get", "ss", body)
            }
            ForRtkit::Limits => (PROPERTIES, "GetAll", "s", text(RTKIT)),
            ForRtkit::Thread(call, takes) => {
                let caller = m.sender.as_deref().and_then(|sender| self.watch.process_of(sender));
                (RTKIT, *call, *takes, thread_of(m, takes, caller.as_ref())?)
            }
        };
        let until = Instant::now() + PATIENCE;
        // It is started if it does not run yet, as it is for whoever asks it themselves.
        let asked = self.watch.system.put(To(RTKIT, RTKIT_PATH, interface), member, signature, &body, 0, Some(until));
        let serial = asked.map_err(|_| (FAILED, "RealtimeKit was not found".to_string()))?;
        self.passed.push_back(Passed { serial, question, caller: Caller::of(m), until });
        Ok(())
    }

    /// Whoever has waited for RTKit's word as long as it is given, or waits for one that cannot come
    /// any more, is told that there is none.
    fn give_up_on_rtkit(&mut self) {
        let (now, no_bus) = (Instant::now(), self.watch.system.gone().is_some());
        while let Some(passed) = self.passed.pop_front_if(|passed| no_bus || passed.until <= now) {
            self.watch.system.forget(passed.serial);
            self.reply(&passed.caller, Err((NO_REPLY, "RealtimeKit gave no answer".into())));
        }
    }

    /// What a call is answered with; `None`, when it is known who asks ([`Service::is_known`]). Where this and
    /// the portal of a desktop both have an answer it is the same, down to the name of the error: applications
    /// know that one.
    fn answer(&mut self, m: &Msg) -> Option<Answer<'static>> {
        let path = m.path.as_deref().unwrap_or("/");
        let member = m.member.as_deref().unwrap_or_default();
        let sender = m.sender.as_deref().unwrap_or_default();
        // A call may leave its interface out.
        let of = |interface: &str| m.interface.as_deref().is_none_or(|i| i == interface);
        let request = self.requests.get(path);
        let here = path == OBJECT || request.is_some();
        Some(match member {
            "OpenURI" if path == OBJECT && of(OPEN_URI) => return self.open_uri(m, sender).transpose(),
            "Close" if request.is_some_and(|r| r.sender != sender) && of(REQUEST) => {
                Err(("org.freedesktop.DBus.Error.AccessDenied", "Portal operation not allowed: Unmatched caller".into()))
            }
            "Close" if request.is_some() && of(REQUEST) => {
                // No `Response` follows. The link is not opened, if the main loop has not taken it yet.
                if let Some(request) = self.requests.remove(path) {
                    held(&self.waiting).retain(|asked| asked.id != request.id);
                }
                Ok(("", W::default()))
            }
            "Get" | "GetAll" | "Set" if here && of(PROPERTIES) => property(m, member, path == OBJECT),
            "Introspect" if of(INTROSPECTABLE) => match described(path, request.is_some()) {
                Some(xml) => Ok(("s", text(&xml))),
                None => Err((UNKNOWN_METHOD, format!("There is no object at {}", shown(path)))),
            },
            "Ping" if of(PEER) => Ok(("", W::default())),
            "GetMachineId" if of(PEER) => Ok(("s", text(&machine_id()))),
            _ if here => {
                Err((UNKNOWN_METHOD, format!("{} at {} has no method \"{}\" here", shown(m.interface.as_deref().unwrap_or("The object")), shown(path), shown(member))))
            }
            _ => Err((UNKNOWN_METHOD, format!("There is no object at {}", shown(path)))),
        })
    }

    /// `OpenURI(parent_window, uri, options)`: answered with the request's object, and the link handed
    /// to the main loop, whose answer is the request's `Response`. `None`: both when it is known who asks.
    fn open_uri(&mut self, m: &Msg, sender: &str) -> Result<Option<(&'static str, W)>, (&'static str, String)> {
        // Before anything is done for it. (Of one that was closed before it was known who asks, there is no
        // request any more.)
        let open = self.requests.values().filter(|request| request.sender == sender).count();
        let asking = self.asking.iter().filter(|asking| asking.caller.name.as_deref() == Some(sender)).count();
        if self.requests.len().max(self.asking.len()) >= TOGETHER || open.max(asking) >= EACH {
            log_for_a_caller("too many links are asked for at once; the rest are not opened");
            return Err((LIMITS_EXCEEDED, "Too many links are waiting to be opened".into()));
        }
        let read = || -> Result<(String, Option<String>), String> {
            let mut r = holding(m, "ssa{sv}")?;
            r.skip(b"s")?;
            let (url, token) = (r.s()?, strings(&mut r)?.remove("handle_token"));
            if url.len() > LONGEST_LINK || token.as_ref().is_some_and(|token| token.len() > LONGEST_NAME) {
                return Err(format!("an address has at most {LONGEST_LINK} bytes, and a token {LONGEST_NAME}"));
            }
            Ok((url, token))
        };
        let (url, token) = read().map_err(|e| (INVALID_ARGS, format!("OpenURI takes (ssa{{sv}}): {e}")))?;
        let Some(handle) = handle(sender, token.as_deref(), |path| self.requests.contains_key(path)) else {
            return Err(("org.freedesktop.portal.Error.InvalidArgument", format!("Invalid token: {}", shown(&token.unwrap_or_default()))));
        };
        self.next += 1;
        let id = self.next;
        self.requests.insert(handle.clone(), Request { id, sender: sender.into() });
        if !opens(&url) {
            log_for_a_caller(&format!("{} is not for OpenURI to open", link_for_log(&url)));
            self.answered.push((id, false));
            return Ok(Some(("o", text(&handle))));
        }
        let asks = self.watch.process_of(sender);
        let pid = asks.as_ref().map(|asks| asks.pid);
        self.asking.push_back(Asking { id, url, handle, caller: Caller::of(m), asks, line: None });
        match pid {
            Some(pid) => {
                let says = self.says.clone();
                line_later(pid, move |line| says.say(Word::Asks(id, line)));
            }
            None => self.is_known(id, Vec::new()),
        }
        Ok(None)
    }

    /// It is known who asks for that link: they are answered, and the main loop has it, unless its request has
    /// been closed. One caller's links go on in the order that they were asked for. **Whoever is told that their
    /// call has failed has no link opened by it**: where the connection has gone they have heard that of the bus,
    /// and ask again, or see to it another way.
    fn is_known(&mut self, id: u64, line: Vec<Process>) {
        if let Some(asking) = self.asking.iter_mut().find(|asking| asking.id == id) {
            asking.line = Some(line);
        }
        let mut at = 0;
        while let Some(next) = self.asking.get(at) {
            if next.line.is_none() || self.asking.range(..at).any(|before| before.caller.name == next.caller.name) {
                at += 1;
                continue;
            }
            let Some(Asking { id, url, handle, caller, asks, line }) = self.asking.remove(at) else { return };
            // Its number was its own while it was read, if it is now.
            let line = line.filter(|_| asks.is_some_and(|asks| asks.is_there())).unwrap_or_default();
            let replied = self.reply(&caller, Ok(("o", text(&handle))));
            if self.requests.get(&handle).is_none_or(|request| request.id != id) {
                continue;
            }
            if replied {
                held(&self.waiting).push_back(Asked { id, url, line });
                crate::wake::up();
            } else {
                self.requests.remove(&handle);
            }
        }
    }

    /// The end of a request: whether its link was opened, said to whoever asked and nobody else. If that
    /// cannot be sent, the connection has gone, and it is still owed on the next.
    fn respond(&mut self, id: u64, opened: bool) {
        let Some(path) = self.requests.iter().find(|(_, r)| r.id == id).map(|(path, _)| path.clone()) else { return };
        let Some(request) = self.requests.remove(&path) else { return };
        let header = Header { path: Some(&path), interface: Some(REQUEST), member: Some("Response"), destination: Some(&request.sender), ..Header::default() };
        let mut body = W::default();
        // 0, done; 2, ended some other way. (1 is a person who said no, and nobody was asked.)
        body.u(if opened { 0 } else { 2 });
        body.array(8, |_| {});
        if !self.watch.bus.tell(SIGNAL, &header, "ua{sv}", &body) {
            self.requests.insert(path, request);
            self.answered.push((id, opened));
        }
    }
}

/// The object of a request: below the portal's, the caller's unique name as a path can hold it, and
/// the token it gave, so that it can listen there before it asks -- `t` where it gave none. One that
/// is in use has a number after it. `None`: a token that is no part of a path.
fn handle(sender: &str, token: Option<&str>, in_use: impl Fn(&str) -> bool) -> Option<String> {
    let token = token.unwrap_or("t");
    if token.is_empty() || !token.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return None;
    }
    let path = format!("{OBJECT}/request/{}/{token}", sender.trim_start_matches(':').replace('.', "_"));
    if in_use(&path) {
        (1u32..).map(|n| format!("{path}/{n}")).find(|path| !in_use(path))
    } else {
        Some(path)
    }
}

/// Whether `OpenURI` opens this at all: an address, and not a file's, which the portal has another
/// call for.
fn opens(url: &str) -> bool {
    scheme(url).is_some_and(|s| !s.eq_ignore_ascii_case("file")) && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// `org.freedesktop.DBus.Properties` on the portal's object, or on a request, which has none. (Those
/// that are RTKit's are asked of it, and come here only to be set.)
fn property(m: &Msg, member: &str, portal: bool) -> Answer<'static> {
    let expected = match member {
        "Get" => "ss",
        "GetAll" => "s",
        _ => "ssv",
    };
    let read = || -> Result<(String, Option<String>), String> {
        let mut r = holding(m, expected)?;
        // `None`: all of them.
        let (interface, name) = (r.s()?, if member == "GetAll" { None } else { Some(r.s()?) });
        if [Some(&interface), name.as_ref()].into_iter().flatten().any(|name| name.len() > LONGEST_NAME) {
            return Err(format!("a name has at most {LONGEST_NAME} bytes"));
        }
        Ok((interface, name))
    };
    let (interface, name) = read().map_err(|e| (INVALID_ARGS, format!("{member} takes ({expected}): {e}")))?;
    let version = |w: &mut W| {
        w.g("u");
        w.u(VERSION);
    };
    let mut body = W::default();
    match (portal && [OPEN_URI, REALTIME].contains(&interface.as_str()), name.as_deref()) {
        (true, None) => {
            body.array(8, |w| {
                w.pad(8);
                w.s("version");
                version(w);
            });
            Ok(("a{sv}", body))
        }
        (true, Some("version")) if member == "Get" => {
            version(&mut body);
            Ok(("v", body))
        }
        (true, Some(name)) if member == "Set" && (name == "version" || (interface == REALTIME && LIMITS.contains(&name))) => {
            Err(("org.freedesktop.DBus.Error.PropertyReadOnly", format!("{name} can only be read")))
        }
        (_, None) if [REQUEST, PROPERTIES, INTROSPECTABLE, PEER].contains(&interface.as_str()) => {
            body.array(8, |_| {});
            Ok(("a{sv}", body))
        }
        (_, None) => Err((INVALID_ARGS, format!("No such interface \"{}\"", shown(&interface)))),
        (_, Some(name)) => Err((INVALID_ARGS, format!("No such property \"{}\" of \"{}\"", shown(name), shown(&interface)))),
    }
}

// --- a thread for sound, which is RTKit's to give ---

/// What is asked of [`REALTIME`] that RTKit has the answer to.
#[derive(Debug, PartialEq, Eq)]
enum ForRtkit {
    /// One of its [`LIMITS`].
    Limit(&'static str),
    /// All of them.
    Limits,
    /// One of the [`THREAD_CALLS`], and what it takes.
    Thread(&'static str, &'static str),
}

/// A call that was passed on to RTKit.
struct Passed {
    /// The number of the question put to it.
    serial: u32,
    question: ForRtkit,
    caller: Caller,
    until: Instant,
}

/// What a call asks of [`REALTIME`] that is for RTKit to answer, if it is one.
fn for_rtkit(m: &Msg) -> Option<ForRtkit> {
    let member = m.member.as_deref().filter(|_| m.path.as_deref() == Some(OBJECT))?;
    // A call may leave its interface out.
    let of = |interface: &str| m.interface.as_deref().is_none_or(|i| i == interface);
    if let Some((call, takes)) = THREAD_CALLS.into_iter().find(|(call, _)| *call == member && of(REALTIME)) {
        return Some(ForRtkit::Thread(call, takes));
    }
    let mut r = R::new(&m.body, m.big);
    if !of(PROPERTIES) || !m.signature.starts_with('s') || r.s().ok()? != REALTIME {
        return None;
    }
    match (member, m.signature.as_str()) {
        ("Get", "ss") => {
            let name = r.s().ok()?;
            LIMITS.into_iter().find(|limit| *limit == name).map(ForRtkit::Limit)
        }
        ("GetAll", "s") => Some(ForRtkit::Limits),
        _ => None,
    }
}

/// What RTKit is asked for a thread: the caller's own numbers, as they are, if they are its own.
/// `caller` is the process that asks, as the bus knows it.
fn thread_of(m: &Msg, takes: &str, caller: Option<&Connected>) -> Result<W, (&'static str, String)> {
    let read = || -> Result<(u64, u64, u32), String> {
        let mut r = holding(m, takes)?;
        Ok((long(&mut r, m.big)?, long(&mut r, m.big)?, r.u32()?))
    };
    let (process, thread, priority) = read().map_err(|e| (INVALID_ARGS, format!("the call takes ({takes}): {e}")))?;
    its_own(caller, process, thread)?;
    let mut body = W::default();
    put_long(&mut body, process);
    put_long(&mut body, thread);
    body.u(priority);
    Ok(body)
}

/// **Whether a thread is the asking process's own**: the one thing RTKit is asked for on somebody's
/// behalf. It asks for its own threads by the numbers it knows them by, and those mean the same here
/// only in the same pid namespace. RTKit holds what it is asked to its own rules after that.
fn its_own(caller: Option<&Connected>, process: u64, thread: u64) -> Result<(), (&'static str, String)> {
    let status = caller.and_then(|caller| std::fs::read_to_string(format!("/proc/{}/status", caller.pid)).ok()).unwrap_or_default();
    if !numbered_here(&status) {
        return Err((UNKNOWN_METHOD, "Not answered here for a program in a sandbox, whose processes have other numbers outside it".into()));
    }
    let own = |caller: &Connected| {
        process == caller.pid as u64
            // 0 is the process's first thread, to RTKit.
            && (thread == 0 || std::path::Path::new(&format!("/proc/{process}/task/{thread}")).exists())
            && caller.is_there()
    };
    if caller.is_some_and(own) {
        Ok(())
    } else {
        Err((NOT_ALLOWED, "Not one of the asking process's own threads".into()))
    }
}

/// Whether a process knows itself by the number it has here, from its `/proc/<pid>/status`: `NSpid`
/// is its number in this pid namespace and in each one inside it that it is in.
fn numbered_here(status: &str) -> bool {
    status.lines().find_map(|line| line.strip_prefix("NSpid:")).is_some_and(|numbers| numbers.split_whitespace().count() == 1)
}

impl ForRtkit {
    /// What RTKit answered, as the portal's answer. Its refusal, or the bus's word that there is no
    /// RTKit, goes back as it is (as much of it as anything real has).
    fn answered<'a>(&self, m: &'a Msg) -> Answer<'a> {
        if m.kind == ERROR {
            let why = holding(m, "s").and_then(|mut r| r.s()).unwrap_or_default();
            return Err((m.error.as_deref().unwrap_or(FAILED), why.chars().take(LONGEST_NAME).collect()));
        }
        let read = || -> Result<(&'static str, W), String> {
            let mut body = W::default();
            match self {
                ForRtkit::Thread(..) => Ok(("", body)),
                ForRtkit::Limit(_) => {
                    Number::read(&mut holding(m, "v")?, m.big)?.write(&mut body);
                    Ok(("v", body))
                }
                ForRtkit::Limits => {
                    let mut found = Vec::new();
                    each(&mut holding(m, "a{sv}")?, 8, |r| {
                        let name = r.s()?;
                        if !LIMITS.contains(&name.as_str()) || found.iter().any(|(had, _)| *had == name) {
                            return r.skip(b"v");
                        }
                        found.push((name, Number::read(r, m.big)?));
                        Ok(())
                    })?;
                    // The portal's own, which RTKit does not have.
                    found.push(("version".into(), Number("u".into(), VERSION.into())));
                    body.array(8, |w| {
                        for (name, number) in &found {
                            w.pad(8);
                            w.s(name);
                            number.write(w);
                        }
                    });
                    Ok(("a{sv}", body))
                }
            }
        };
        read().map_err(|e| (FAILED, format!("RealtimeKit's answer could not be read: {e}")))
    }
}

/// A variant that holds a number: its type, and the number.
#[derive(Debug, PartialEq, Eq)]
struct Number(String, i64);

impl Number {
    fn read(r: &mut R, big: bool) -> Result<Number, String> {
        let kind = r.g()?;
        let value = match kind.as_str() {
            "i" => (r.u32()? as i32).into(),
            "x" => long(r, big)? as i64,
            _ => return Err(format!("{kind:?} where a number was expected")),
        };
        Ok(Number(kind, value))
    }

    fn write(&self, w: &mut W) {
        w.g(&self.0);
        match self.0.as_str() {
            "x" => put_long(w, self.1 as u64),
            _ => w.u(self.1 as u32),
        }
    }
}

/// A number of 64 bits: two of 32, the lower one first, or last where its writer is big-endian.
fn long(r: &mut R, big: bool) -> Result<u64, String> {
    r.align(8)?;
    let (first, second) = (u64::from(r.u32()?), u64::from(r.u32()?));
    Ok(if big { first << 32 | second } else { second << 32 | first })
}

fn put_long(w: &mut W, value: u64) {
    w.pad(8);
    w.u(value as u32);
    w.u((value >> 32) as u32);
}

/// An object as introspection has it -- `gdbus call` looks there for the types of what it sends -- or
/// `None` where there is none.
fn described(path: &str, request: bool) -> Option<String> {
    let inside = match path {
        OBJECT => format!("{PORTAL_XML}{STANDARD_XML}"),
        _ if request => format!("{REQUEST_XML}{STANDARD_XML}"),
        // On the way to it from the root.
        _ => {
            let below = OBJECT.strip_prefix(path.trim_end_matches('/'))?.strip_prefix('/')?;
            format!("  <node name=\"{}\"/>\n", below.split('/').next()?)
        }
    };
    Some(format!("{DOCTYPE}<node>\n{inside}</node>\n"))
}

const DOCTYPE: &str = r#"<!DOCTYPE node PUBLIC "-//freedesktop//DTD D-BUS Object Introspection 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd">
"#;
const PORTAL_XML: &str = r#"  <interface name="org.freedesktop.portal.OpenURI">
    <method name="OpenURI">
      <arg name="parent_window" direction="in" type="s"/>
      <arg name="uri" direction="in" type="s"/>
      <arg name="options" direction="in" type="a{sv}"/>
      <arg name="handle" direction="out" type="o"/>
    </method>
    <property name="version" type="u" access="read"/>
  </interface>
  <interface name="org.freedesktop.portal.Realtime">
    <method name="MakeThreadRealtimeWithPID">
      <arg name="process" direction="in" type="t"/>
      <arg name="thread" direction="in" type="t"/>
      <arg name="priority" direction="in" type="u"/>
    </method>
    <method name="MakeThreadHighPriorityWithPID">
      <arg name="process" direction="in" type="t"/>
      <arg name="thread" direction="in" type="t"/>
      <arg name="priority" direction="in" type="i"/>
    </method>
    <property name="MaxRealtimePriority" type="i" access="read"/>
    <property name="MinNiceLevel" type="i" access="read"/>
    <property name="RTTimeUSecMax" type="x" access="read"/>
    <property name="version" type="u" access="read"/>
  </interface>
"#;
const REQUEST_XML: &str = r#"  <interface name="org.freedesktop.portal.Request">
    <method name="Close"/>
    <signal name="Response"><arg name="response" type="u"/><arg name="results" type="a{sv}"/></signal>
  </interface>
"#;
const STANDARD_XML: &str = r#"  <interface name="org.freedesktop.DBus.Properties">
    <method name="Get">
      <arg name="interface_name" direction="in" type="s"/>
      <arg name="property_name" direction="in" type="s"/>
      <arg name="value" direction="out" type="v"/>
    </method>
    <method name="GetAll">
      <arg name="interface_name" direction="in" type="s"/>
      <arg name="properties" direction="out" type="a{sv}"/>
    </method>
    <method name="Set">
      <arg name="interface_name" direction="in" type="s"/>
      <arg name="property_name" direction="in" type="s"/>
      <arg name="value" direction="in" type="v"/>
    </method>
  </interface>
  <interface name="org.freedesktop.DBus.Introspectable">
    <method name="Introspect"><arg name="xml" direction="out" type="s"/></method>
  </interface>
  <interface name="org.freedesktop.DBus.Peer">
    <method name="Ping"/>
    <method name="GetMachineId"><arg name="machine_uuid" direction="out" type="s"/></method>
  </interface>
"#;

// --- the main loop's side ---

/// The portal, as the main loop has it. Told that the host ends ([`Portal::end`]), or dropped, its thread answers
/// whoever still waits, lets go of the name and ends. That is waited for as this is dropped, [`LAST_WORDS`] from
/// when it was told.
pub struct Portal {
    waiting: Waiting,
    /// When the main loop last took one.
    taken: Option<Instant>,
    says: Says,
    /// When it was told that the host ends.
    told: Option<Instant>,
    /// Nothing comes here but the end, when the thread is done, whatever ended it.
    done: Receiver<()>,
}

impl Portal {
    /// Watch whether a desktop is open here, from a thread of its own, and answer the portal whenever none is:
    /// if this host has `links` answered at all, and is not told to leave the portal alone, which is said once.
    pub fn start(links: bool) -> Option<Portal> {
        let off = off(&from_environment).filter(|_| links);
        if let Some(variable) = off {
            log::info!("portal: links asked of the desktop portal here are not answered by this host: {}", Why::Off(variable));
        }
        Portal::on(Watch::here(), links && off.is_none(), Box::new(notifications::left_to_a_desktop))
    }

    /// The same, on these buses.
    fn on(watch: Watch, links: bool, notices: Notices) -> Option<Portal> {
        let start = || -> io::Result<Portal> {
            let waiting = Waiting::default();
            let (end, done) = channel();
            let (mut service, says) = Service::new(watch, links, notices, waiting.clone())?;
            let thread = move || {
                // Gone when this is, after everything else here.
                let _end: Sender<()> = end;
                while catch_unwind(AssertUnwindSafe(|| service.run())).is_err() {
                    log_for_a_caller("this host's own code failed at something it heard, as said above; it goes on without it");
                }
            };
            std::thread::Builder::new().name("portal".into()).spawn(thread)?;
            Ok(Portal { waiting, taken: None, says, told: None, done })
        };
        start().map_err(|e| log::warn!("portal: could not be started ({e})")).ok()
    }

    /// The next link asked for, if one waits: one in [`PACE`] at most, however many do. Never waits
    /// itself.
    pub fn next(&mut self) -> Option<Asked> {
        if self.taken.is_some_and(|taken| taken.elapsed() < PACE) {
            return None;
        }
        let asked = held(&self.waiting).pop_front()?;
        self.taken = Some(Instant::now());
        Some(asked)
    }

    /// When [`Portal::next`] has one, if one waits.
    pub fn due(&self) -> Option<Instant> {
        let waits = !held(&self.waiting).is_empty();
        waits.then(|| self.taken.map_or_else(Instant::now, |taken| taken + PACE))
    }

    /// Whether the link asked for as `id` was opened, on the device or here.
    pub fn answer(&self, id: u64, opened: bool) {
        self.says.say(Word::Answer(id, opened));
    }

    /// Look at everything again: whether there is a bus, and whose the name should be. For when somebody is
    /// there to whom it matters, so that no event that was missed, or never told, is missed for them.
    pub fn look(&self) {
        self.says.say(Word::Look);
    }

    /// The same, for whoever hears elsewhere of a reason to.
    pub fn to_look(&self) -> impl Fn() + Send + Sync + 'static {
        let says = self.says.clone();
        move || says.say(Word::Look)
    }

    /// The host ends: nothing that is asked for is opened any more, and whoever waits is told so, from now on.
    pub fn end(&mut self) {
        self.told.get_or_insert_with(Instant::now);
        let _ = self.says.wake.shutdown(std::net::Shutdown::Both);
    }
}

impl Drop for Portal {
    fn drop(&mut self) {
        self.end();
        let waited = self.told.map_or(Duration::ZERO, |told| told.elapsed());
        let _ = self.done.recv_timeout(LAST_WORDS.saturating_sub(waited));
    }
}

/// For `--check`: whether a host here answers the portal, or would, and why not. Nothing is taken, and
/// nothing asked of the name itself, for which the bus might start a portal.
pub fn check() -> Result<(), String> {
    if let Some(variable) = off(&from_environment) {
        return Err(Why::Off(variable).to_string());
    }
    let mut watch = Watch::here();
    // Asked here as a person waits for it.
    watch.bus = watch.to_bus.open(Some(Instant::now() + LAST_WORDS)).map_err(|e| format!("there is no session bus here ({e})"))?;
    let look = watch.look();
    if matches!(&look.owner, Owner::Other(who) if who.starts_with("spatiand-host (")) {
        return Ok(());
    }
    match decide(&look) {
        Stance::Take | Stance::TakeFrom(_) | Stance::Keep => Ok(()),
        Stance::Release(why) | Stance::Leave(why) => Err(why.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::{played, played::{Place, Starting}, IN_A_ROW};
    use crate::closing;
    use crate::displays::played::Serving;
    use crate::notifications::{encode, Conn, Target, BUS, BUS_PATH, CALL};
    use std::os::unix::net::UnixListener;
    use std::path::Path;

    fn look(owner: Owner, login: Login, startable: bool) -> Look {
        Look { owner, login, startable }
    }

    #[test]
    fn the_name_is_this_hosts_only_where_no_desktop_is_and_nobody_has_it() {
        let session = || Sign::Session("3".into(), "wayland".into());
        let other = || Owner::Other("xdg-desktop-portal (process 7)".into());
        // Whether there is one it could start decides nothing where a desktop can be told of.
        for startable in [false, true] {
            // Nobody logged in: taken, and kept. The same rule takes it again.
            assert_eq!(decide(&look(Owner::Nobody, Login::None, startable)), Stance::Take);
            assert_eq!(decide(&look(Owner::Us, Login::None, startable)), Stance::Keep);
            // A desktop, by any sign: let go of, or left alone.
            for sign in [session(), Sign::Target, Sign::Display("Xorg (process 9), /tmp/.X11-unix/X0".into()), Sign::Named("WAYLAND_DISPLAY")] {
                assert_eq!(decide(&look(Owner::Us, Login::Seen(sign.clone()), startable)), Stance::Release(Why::Login(sign.clone())));
                assert_eq!(decide(&look(Owner::Nobody, Login::Seen(sign.clone()), startable)), Stance::Leave(Why::Login(sign)));
            }
            // Somebody has it: theirs, whatever else is so.
            let theirs = || Stance::Leave(Why::Someone("xdg-desktop-portal (process 7)".into()));
            for login in [Login::None, Login::Unknown, Login::Seen(session())] {
                assert_eq!(decide(&look(other(), login, startable)), theirs());
            }
            // But for a portal that a desktop has left behind, where it is known that there is none.
            let left = || Owner::LeftBehind("xdg-desktop-portal (process 7)".into());
            assert_eq!(decide(&look(left(), Login::None, startable)), Stance::TakeFrom("xdg-desktop-portal (process 7)".into()));
            for login in [Login::Unknown, Login::Seen(session())] {
                assert_eq!(decide(&look(left(), login, startable)), theirs());
            }
        }
        // Nobody to say: only where the bus has none of the computer's own to start.
        assert_eq!(decide(&look(Owner::Nobody, Login::Unknown, false)), Stance::Take);
        assert_eq!(decide(&look(Owner::Us, Login::Unknown, false)), Stance::Keep);
        assert_eq!(decide(&look(Owner::Nobody, Login::Unknown, true)), Stance::Leave(Why::CannotTell));
        assert_eq!(decide(&look(Owner::Us, Login::Unknown, true)), Stance::Release(Why::CannotTell));
    }

    #[test]
    fn a_host_told_to_leave_it_alone_does() {
        let told = |pairs: &'static [(&'static str, &'static str)]| {
            off(&move |key| pairs.iter().find(|(k, _)| *k == key).map(|(_, v)| v.to_string()))
        };
        assert_eq!(told(&[]), None);
        assert_eq!(told(&[("SPATIAND_PORTAL", "off")]), Some("SPATIAND_PORTAL=off"));
        assert_eq!(told(&[("SPATIAND_LINKS", "here")]), Some("SPATIAND_LINKS=here"));
        assert_eq!(told(&[("SPATIAND_PORTAL", "on"), ("SPATIAND_LINKS", "")]), None);
    }

    fn session(id: &str, class: &str, kind: &str, state: &str) -> Session {
        Session { id: id.into(), class: class.into(), kind: kind.into(), state: state.into(), ..Session::default() }
    }

    #[test]
    fn a_session_is_a_desktops_by_its_kind_and_its_user_and_until_it_closes() {
        // As deepmagpie was on 2026-12-22: logins over ssh, the user manager's own, none with a display.
        for not in [session("7", "user", "tty", "closing"), session("52", "user", "tty", "active"), session("2", "manager", "unspecified", "active")] {
            assert!(!not.is_a_desktops(), "{not:?}");
        }
        // The user's own class, a display, and not on its way out.
        for (kind, class) in [("x11", "user"), ("wayland", "user"), ("mir", "user"), ("wayland", "user-early")] {
            for state in ["active", "online", "opening"] {
                assert!(session("60", class, kind, state).is_a_desktops(), "{kind} {class} {state}");
            }
            assert!(!session("60", class, kind, "closing").is_a_desktops());
        }
        for not in [session("c1", "greeter", "wayland", "active"), session("9", "manager", "x11", "active"), session("61", "user", "web", "active")] {
            assert!(!not.is_a_desktops(), "{not:?}");
        }
    }

    #[test]
    fn with_no_sign_of_a_desktop_there_is_none_unless_who_knows_is_silent() {
        // One of them alone is enough to say so.
        let (yes, absent, silent) = (|| Told::Yes(()), || Told::<()>::Absent, || Told::<()>::Silent);
        for (sessions, manager) in [(yes(), yes()), (yes(), absent()), (absent(), yes())] {
            assert_eq!(unless_silent(&sessions, &manager), Login::None);
        }
        // Neither here, or one that is here and does not answer: it cannot be told.
        for (sessions, manager) in [(absent(), absent()), (silent(), yes()), (yes(), silent()), (silent(), absent()), (absent(), silent())] {
            assert_eq!(unless_silent(&sessions, &manager), Login::Unknown);
        }
    }

    #[test]
    fn an_environment_has_what_it_was_given() {
        let environment = ["HOME=/home/x", "NOT_DISPLAY=:1", "DISPLAY=", "WAYLAND_DISPLAY=a=b", "NONE"].map(String::from);
        assert_eq!(value_of(&environment, "DISPLAY").as_deref(), Some(""));
        assert_eq!(value_of(&environment, "WAYLAND_DISPLAY").as_deref(), Some("a=b"));
        assert!(value_of(&environment, "NONE").is_none() && value_of(&environment, "PATH").is_none());
    }

    #[test]
    fn a_look_remembers_who_was_ever_here() {
        let soon = || Some(Instant::now() + Duration::from_secs(5));
        // No system bus, and there never was one; and then one that was there.
        let mut stage = Stage::new();
        let watch = &mut stage.service.watch;
        assert_eq!(watch.sessions(soon()), Told::Absent);
        watch.to_system.knock();
        assert_eq!(watch.sessions(soon()), Told::Absent);
        watch.seen.system_bus = true;
        watch.to_system.knock();
        assert_eq!(watch.sessions(soon()), Told::Silent);
        // And while there is no reason to go to it.
        assert_eq!(watch.sessions(soon()), Told::Silent);

        // logind on it, and then for a moment not. The bus's own answer is the same as for one that
        // never was.
        let look = |was: Option<&str>| {
            let mut stage = Stage::with_rtkit();
            let (system, theirs) = (&mut stage.service.watch.system, stage.system.as_ref().unwrap());
            played::following(system, LOGIND, true, was);
            if let Some(was) = was {
                played::changes_hands(theirs, BUS, LOGIND, was, "");
            }
            let header = Header { reply_serial: Some(played::next_question(system)), error: Some(NOBODY[1]), ..Header::default() };
            played::says(theirs, BUS, ERROR, header, "s", &text("nobody"));
            let told = stage.service.watch.sessions(soon());
            // Its going is news, for which it is looked at again; and its coming back will be.
            assert_eq!(stage.service.watch.has_news(), was.is_some());
            told
        };
        assert_eq!(look(None), Told::Absent);
        assert_eq!(look(Some(":1.5")), Told::Silent);
    }

    fn answer(signature: &str, body: impl FnOnce(&mut W)) -> Msg {
        let mut w = W::default();
        body(&mut w);
        Msg { kind: RETURN, signature: signature.into(), body: w.b, ..Msg::default() }
    }

    #[test]
    fn what_logind_answers_is_read() {
        // `ListSessions`, as deepmagpie's answered on 2026-12-22 (the names made up).
        let all = answer("a(susso)", |w| {
            w.array(8, |w| {
                for (id, uid, user, seat, path) in [
                    ("7", 1000, "someone", "", "/org/freedesktop/login1/session/_37"),
                    ("c1", 60578, "greeter", "seat0", "/org/freedesktop/login1/session/c1"),
                    ("52", 1000, "someone", "", "/org/freedesktop/login1/session/_352"),
                ] {
                    w.pad(8);
                    w.s(id);
                    w.u(uid);
                    w.s(user);
                    w.s(seat);
                    w.s(path);
                }
            })
        });
        let of = |uid| sessions_of(&all, uid).unwrap();
        assert_eq!(of(1000), [("7".into(), "/org/freedesktop/login1/session/_37".into()), ("52".into(), "/org/freedesktop/login1/session/_352".to_string())]);
        assert_eq!(of(60578).len(), 1);
        assert!(of(0).is_empty());
        assert!(sessions_of(&answer("a(susso)", |w| w.array(8, |_| {})), 1000).unwrap().is_empty());
        assert!(sessions_of(&answer("as", |w| w.array(4, |_| {})), 1000).is_err());
        assert!(sessions_of(&answer("a(susso)", |w| w.u(400)), 1000).is_err(), "cut short");

        // A session's properties: the strings among them, whatever lies between.
        let session = answer("a{sv}", |w| {
            w.array(8, |w| {
                let key = |w: &mut W, key: &str, kind: &str| {
                    w.pad(8);
                    w.s(key);
                    w.g(kind);
                };
                key(w, "Id", "s");
                w.s("52");
                key(w, "User", "(uo)");
                w.pad(8);
                w.u(1000);
                w.s("/org/freedesktop/login1/user/_1000");
                key(w, "Timestamp", "t");
                w.pad(8);
                w.b.extend_from_slice(&1_234_567_890u64.to_le_bytes());
                key(w, "Remote", "b");
                w.u(1);
                key(w, "Leader", "u");
                w.u(4711);
                key(w, "Type", "s");
                w.s("tty");
                key(w, "Class", "s");
                w.s("user");
                key(w, "State", "s");
                w.s("active");
            })
        });
        let read = strings(&mut holding(&session, "a{sv}").unwrap()).unwrap();
        assert_eq!((read["Type"].as_str(), read["Class"].as_str(), read["State"].as_str(), read["Id"].as_str()), ("tty", "user", "active", "52"));
        assert_eq!((read.len(), read["Leader"].as_str()), (5, "4711"), "{read:?}");
    }

    #[test]
    fn what_the_user_manager_answers_is_read() {
        // `ListUnitsByPatterns`, as deepmagpie's answered: the target known, and not running.
        let unit = |state: &'static str, job: u32, what: &'static str| {
            answer("a(ssssssouso)", move |w| {
                w.array(8, |w| {
                    w.pad(8);
                    for part in [TARGET, "Current graphical user session", "loaded", state, "dead", "", "/org/freedesktop/systemd1/unit/graphical_2dsession_2etarget"] {
                        w.s(part);
                    }
                    w.u(job);
                    w.s(what);
                    w.s("/");
                })
            })
        };
        assert!(!running(&unit("inactive", 0, "")).unwrap());
        assert!(!running(&unit("failed", 0, "")).unwrap());
        assert!(!running(&unit("inactive", 41, "stop")).unwrap());
        // Running; and a target is never "activating": being started, it has that job.
        assert!(running(&unit("active", 0, "")).unwrap());
        assert!(running(&unit("active", 41, "stop")).unwrap(), "until it has stopped");
        assert!(running(&unit("inactive", 41, "start")).unwrap());
        // Not loaded: it is not in the answer.
        assert!(!running(&answer("a(ssssssouso)", |w| w.array(8, |_| {}))).unwrap());
        assert!(running(&answer("", |_| {})).is_err());

        // Its environment, a property.
        let environment = answer("v", |w| {
            w.g("as");
            w.array(4, |w| {
                w.s("HOME=/home/someone");
                w.s("DISPLAY=:0");
            });
        });
        assert_eq!(list(&environment).unwrap(), ["HOME=/home/someone", "DISPLAY=:0"]);
        // The bus's names, alone.
        assert_eq!(list(&answer("as", |w| w.array(4, |w| w.s(NAME)))).unwrap(), [NAME]);
        assert!(list(&answer("v", |w| {
            w.g("s");
            w.s("x");
        }))
        .is_err());
    }

    #[test]
    fn no_answer_is_told_from_nobody_to_ask() {
        let told = |failed: Failed| Told::<()>::of(Err(failed), false);
        for nobody in NOBODY {
            assert_eq!(told(Failed::Refused(nobody.into())), Told::Absent);
        }
        assert_eq!(told(Failed::Refused("org.freedesktop.DBus.Error.AccessDenied".into())), Told::Silent);
        assert_eq!(told(Failed::Late), Told::Silent);
        assert_eq!(told(Failed::Gone(io::ErrorKind::UnexpectedEof.into())), Told::Silent);
        assert_eq!(told(Failed::from("nonsense".to_string())), Told::Silent);
        assert_eq!(Told::of(Ok(7), true), Told::Yes(7));
    }

    /// logind goes for a moment as its package is upgraded, and the user manager as it starts anew.
    #[test]
    fn one_that_was_here_and_has_gone_says_nothing_of_a_desktop() {
        for nobody in NOBODY {
            let gone = |was_here| Told::<()>::of(Err(Failed::Refused(nobody.into())), was_here);
            // With no sign of a desktop to be seen by.
            let says_nothing = || Told::Yes(());
            for startable in [false, true] {
                // Never here: the other's word is enough.
                for (sessions, manager) in [(gone(false), says_nothing()), (says_nothing(), gone(false))] {
                    assert_eq!(decide(&look(Owner::Nobody, unless_silent(&sessions, &manager), startable)), Stance::Take);
                }
                // Here before, and gone: it is not, though the other sees no desktop. The name is left
                // alone, and let go of, where the computer has a portal of its own.
                for (sessions, manager) in [(gone(true), says_nothing()), (says_nothing(), gone(true))] {
                    let login = unless_silent(&sessions, &manager);
                    assert_eq!(login, Login::Unknown);
                    let (free, ours) = (decide(&look(Owner::Nobody, login.clone(), startable)), decide(&look(Owner::Us, login, startable)));
                    match startable {
                        true => assert_eq!((free, ours), (Stance::Leave(Why::CannotTell), Stance::Release(Why::CannotTell))),
                        false => assert_eq!((free, ours), (Stance::Take, Stance::Keep)),
                    }
                }
            }
        }
    }

    #[test]
    fn a_requests_object_is_where_its_caller_listens() {
        let free = |_: &str| false;
        assert_eq!(handle(":1.42", Some("gio7"), free).unwrap(), "/org/freedesktop/portal/desktop/request/1_42/gio7");
        assert_eq!(handle(":1.42", None, free).unwrap(), "/org/freedesktop/portal/desktop/request/1_42/t");
        // In use already: another, as the portal does.
        let first = "/org/freedesktop/portal/desktop/request/1_42/t";
        assert_eq!(handle(":1.42", None, |p| p == first).unwrap(), format!("{first}/1"));
        assert_eq!(handle(":1.42", Some("t"), |p| p == first || p.ends_with("/1")).unwrap(), format!("{first}/2"));
        for bad in ["", "a/b", "a-b", "a b", "é", "a.b"] {
            assert_eq!(handle(":1.42", Some(bad), free), None, "{bad:?}");
        }
    }

    #[test]
    fn a_file_and_what_is_no_address_are_not_for_this_call() {
        for yes in ["https://example.com/a?b=c", "http://localhost:8080/", "mailto:someone@example.com", "claude://auth", "HTTPS://EXAMPLE.COM"] {
            assert!(opens(yes), "{yes}");
        }
        for no in ["file:///etc/passwd", "FILE:///etc/passwd", "/etc/passwd", "example.com", "", "https://example.com/a b", "https://example.com/\n", "-x:y", ":x"] {
            assert!(!opens(no), "{no}");
        }
    }

    /// A caller's own bytes reach the reply the host sends back: a property's name into an error's
    /// text, a `handle_token` into a request's path. None of it was bounded, and the text was shown with
    /// `{:?}`, so a control byte grew sixfold: a legal call, under the 2^27 bytes a D-Bus message may
    /// have, turned into a reply the bus will not carry. The bus drops a connection that sends one, and
    /// that ended the portal thread for good: no desktop portal here again until the host was started
    /// afresh, which closes every application it holds. Reproduced end to end on a sealed host (28 MiB of
    /// control bytes to `Properties.Get`: "the session bus has gone ..."). `property` is asked here by
    /// itself: by way of the bus no call of that length is read (`bus::LONGEST`).
    #[test]
    fn a_legal_call_must_not_become_a_reply_the_bus_cannot_carry() {
        const MAX: usize = 1 << 27;
        // A property name of control bytes, 30 MiB: a legal body on the way in (far under 2^27, valid
        // UTF-8, no NUL), that `{:?}` shows as at least five bytes each -- over 2^27 together.
        let name = "\u{1}".repeat(30 << 20);
        let mut w = text(OPEN_URI);
        w.s(&name);
        let call = Msg { signature: "ss".into(), body: w.b, ..Msg::default() };
        let Err((_, why)) = property(&call, "Get", true) else { panic!("a property name is answered or refused") };
        // The error's text alone is the whole of a string field; past 2^27 no message holds it.
        assert!(why.len() < MAX, "a {}-byte property name becomes a {}-byte error, which the bus will not carry", name.len(), why.len());
    }

    /// Who asked for a link is found from the process id the bus gives for the caller's connection
    /// (`Watch::process_of`, then by `GetConnectionUnixProcessID`). But the standard dbus-daemon session
    /// bus -- the policy its `session.conf` ships, which the rig mirrors -- delivers a reply to a
    /// peer that never made the call (confirmed on a sealed bus). So any caller on the bus can answer
    /// that question first, naming whatever process id it likes, and the host opened the link as that
    /// application: in its environment, under its name to the device, with its window's row. The host
    /// must not take a reply from a sender it did not ask; `Bus::ask` matched by `reply_serial`
    /// alone and never read `Msg::sender`, and the serial is one a caller can predict from its own
    /// traffic.
    #[test]
    fn a_reply_is_matched_by_its_serial_with_no_regard_for_who_sent_it() {
        let (mut bus, theirs) = played::bus();
        // A forged answer to the question the host is about to ask: a process id of the forger's
        // choosing, in place of the bus driver's, which comes after it.
        let process = |pid: u32| {
            let mut body = W::default();
            body.u(pid);
            body
        };
        let next = played::next_question(&bus);
        played::answers(&theirs, ":1.66", next, "u", &process(4242));
        played::answers(&theirs, BUS, next, "u", &process(17));
        let mut ask = || bus.ask(THE_BUS, "GetConnectionUnixProcessID", "s", text(":1.500"), Some(Instant::now() + Duration::from_millis(300)));
        let pid = holding(&ask().unwrap(), "u").unwrap().u32().unwrap();
        assert_ne!(pid, 4242, "the host took a process id from a reply it matched by serial alone, not from the bus");
        assert_eq!(pid, 17);
        // With nothing but the forger's there is no answer.
        played::answers(&theirs, ":1.66", next + 1, "u", &process(4242));
        assert!(matches!(ask(), Err(Failed::Late)));
    }

    /// The service on one end of a socket, and the bus, played by the test, on the other. The name is
    /// this host's.
    struct Stage {
        service: Service,
        bus: Conn,
        /// The other end of the system bus, once there is one.
        system: Option<Conn>,
        /// The process that the bus says a caller is.
        pid: u32,
        _says: Says,
        serial: u32,
    }

    /// RTKit, on the made-up system bus.
    const IT: &str = ":1.9";

    impl Stage {
        fn new() -> Stage {
            let (mut bus, theirs) = played::bus();
            played::following(&mut bus, NAME, true, Some(":1.1"));
            let watch = Watch { bus, ..Watch::new(nowhere(), nowhere(), Displays::none()) };
            let (service, _says) = Service::new(watch, true, Box::new(|_| false), Waiting::default()).unwrap();
            Stage { service, bus: theirs, system: None, pid: std::process::id(), _says, serial: 100 }
        }

        /// With a system bus too, where the test is RTKit.
        fn with_rtkit() -> Stage {
            let mut stage = Stage::new();
            let (mut system, theirs) = played::bus();
            played::following(&mut system, RTKIT, false, Some(IT));
            stage.service.watch.system = system;
            stage.system = Some(theirs);
            stage
        }

        /// The next link that the main loop would have.
        fn taken(&mut self) -> Option<Asked> {
            held(&self.service.waiting).pop_front()
        }

        /// What RTKit is asked next, if anything.
        fn asked_of_rtkit(&mut self) -> Option<Msg> {
            self.system.as_mut().unwrap().next().unwrap()
        }

        /// RTKit answers `question`, and all that is sent for it.
        fn rtkit_says(&mut self, question: &Msg, answer: Result<(&str, W), (&str, &str)>) -> Vec<Msg> {
            self.system_bus_says(IT, question, answer)
        }

        /// The same from anybody on the system bus.
        fn system_bus_says(&mut self, sender: &str, question: &Msg, answer: Result<(&str, W), (&str, &str)>) -> Vec<Msg> {
            let mut header = Header { reply_serial: Some(question.serial), ..Header::default() };
            let theirs = self.system.as_ref().unwrap();
            match answer {
                Ok((signature, body)) => played::says(theirs, sender, RETURN, header, signature, &body),
                Err((name, why)) => {
                    header.error = Some(name);
                    played::says(theirs, sender, ERROR, header, "s", &text(why));
                }
            }
            self.service.hear_the_system_bus();
            self.sent()
        }

        /// A call from `:1.42`, and all that is sent for it, once it is known who asks.
        fn call(&mut self, path: &str, interface: &str, member: &str, signature: &str, body: W) -> Vec<Msg> {
            self.call_from(":1.42", path, interface, member, signature, body)
        }

        fn call_from(&mut self, sender: &str, path: &str, interface: &str, member: &str, signature: &str, body: W) -> Vec<Msg> {
            self.calls(sender, path, interface, member, signature, body);
            self.know_who_asks();
            self.sent()
        }

        /// Until it is known of everybody who they are.
        fn know_who_asks(&mut self) {
            while !self.service.asking.is_empty() {
                wait(&[self.service.wake.as_raw_fd()], libc::POLLIN, Some(Instant::now() + Duration::from_secs(10)));
                self.service.woken();
            }
        }

        fn calls(&mut self, sender: &str, path: &str, interface: &str, member: &str, signature: &str, body: W) {
            self.serial += 1;
            // The bus's own answer, for the one question that a link or a thread has asked of it:
            // which process. Written before it is asked, under the number the question will have.
            if member == "OpenURI" || member.starts_with("MakeThread") {
                played::answers(&self.bus, BUS, played::next_question(&self.service.watch.bus), "a{sv}", &credentials(self.pid, None));
            }
            self.service.call(&Msg {
                kind: CALL,
                serial: self.serial,
                path: Some(path.into()),
                interface: (!interface.is_empty()).then(|| interface.into()),
                member: Some(member.into()),
                sender: Some(sender.into()),
                signature: signature.into(),
                body: body.b,
                ..Msg::default()
            });
            // Refused before the bus was asked: then its answer is to no question.
            while self.service.watch.bus.next().unwrap().is_some() {}
        }

        fn sent(&mut self) -> Vec<Msg> {
            let mut sent = Vec::new();
            while let Some(m) = self.bus.next().unwrap() {
                if m.kind != CALL {
                    sent.push(m);
                }
            }
            sent
        }

        fn open(&mut self, url: &str, token: Option<&str>) -> Vec<Msg> {
            self.open_from(":1.42", url, token)
        }

        fn open_from(&mut self, sender: &str, url: &str, token: Option<&str>) -> Vec<Msg> {
            self.call_from(sender, OBJECT, OPEN_URI, "OpenURI", "ssa{sv}", link(url, token))
        }
    }

    /// What the bus says of a connection: the number of its process, and which of the message's
    /// descriptors that process is. Among the rest that it says, which is stepped over.
    fn credentials(pid: u32, descriptor: Option<u32>) -> W {
        let mut w = W::default();
        w.array(8, |w| {
            let mut field = |name: &str, kind: &str, value: &dyn Fn(&mut W)| {
                w.pad(8);
                w.s(name);
                w.g(kind);
                value(w);
            };
            field("LinuxSecurityLabel", "ay", &|w| w.array(1, |w| w.b.extend(b"unconfined\0")));
            field("ProcessID", "u", &|w| w.u(pid));
            field("UnixGroupIDs", "au", &|w| w.array(4, |w| (0..3).for_each(|group| w.u(group))));
            if let Some(at) = descriptor {
                field("ProcessFD", "h", &|w| w.u(at));
            }
            field("UnixUserID", "u", &|w| w.u(1000));
        });
        w
    }

    /// What `OpenURI` takes.
    fn link(url: &str, token: Option<&str>) -> W {
        let mut w = text("");
        w.s(url);
        w.array(8, |w| {
            if let Some(token) = token {
                w.pad(8);
                w.s("handle_token");
                w.g("s");
                w.s(token);
            }
        });
        w
    }

    /// What a request ended with.
    fn code(response: &Msg) -> u32 {
        assert_eq!((response.kind, response.member.as_deref()), (SIGNAL, Some("Response")));
        R::new(&response.body, response.big).u32().unwrap()
    }

    fn first_string(m: &Msg) -> String {
        R::new(&m.body, m.big).s().unwrap()
    }

    fn sleeper() -> std::process::Child {
        std::process::Command::new("sleep").arg("30").spawn().unwrap()
    }

    /// A process as the bus gives it.
    fn itself(process: &std::process::Child) -> OwnedFd {
        descriptor_of(process.id() as i32).unwrap()
    }

    /// A connection says which process made it, and outlives that one if it was handed on; and the number
    /// is given to another then. Whoever kept such a connection until its number had come round to an
    /// application's would have been taken for that.
    #[test]
    fn a_connections_process_counts_only_while_the_number_is_its() {
        let mut stage = Stage::new();
        let (mut first, mut second) = (sleeper(), sleeper());
        let (one, two) = (itself(&first), itself(&second));
        let mut line = |said: W, came: Option<&OwnedFd>| {
            let question = played::next_question(&stage.service.watch.bus);
            match came {
                Some(descriptor) => played::answers_with(&stage.bus, question, "a{sv}", &said, descriptor.as_raw_fd()),
                None => played::answers(&stage.bus, BUS, question, "a{sv}", &said),
            }
            assert_eq!(stage.open("https://example.com/", None).len(), 1, "it is answered whoever it is");
            let asked = stage.taken().unwrap();
            stage.service.requests.clear();
            asked.line.iter().map(|process| process.pid as u32).collect::<Vec<_>>()
        };
        assert_eq!(line(credentials(first.id(), Some(0)), Some(&one)), [first.id()]);
        // A bus that has no descriptors to give: by the number, which is all there is.
        assert_eq!(line(credentials(first.id(), None), None), [first.id()]);
        // One that says it gives one, which did not come: that is no older bus.
        assert!(line(credentials(first.id(), Some(0)), None).is_empty());
        assert!(line(credentials(first.id(), Some(1)), Some(&one)).is_empty());
        // Ended, and keeping its number until whoever started it hears of that: it is still the one.
        second.kill().unwrap();
        while !std::fs::read_to_string(format!("/proc/{}/stat", second.id())).unwrap().contains(") Z ") {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(line(credentials(second.id(), Some(0)), Some(&two)), [second.id()]);
        // And then its number is another's, as the first one's is here.
        second.wait().unwrap();
        assert!(line(credentials(first.id(), Some(0)), Some(&two)).is_empty());
        assert_eq!(line(credentials(first.id(), Some(0)), Some(&one)), [first.id()]);
        first.kill().unwrap();
        first.wait().unwrap();
        // Nobody at all, or nothing that can be read.
        for (signature, body) in [("a{sv}", W { b: vec![0; 8], ..W::default() }), ("a{sv}", credentials(u32::MAX, None)), ("u", number("u", 1))] {
            let m = Msg { signature: signature.into(), body: body.b, ..Msg::default() };
            assert!(!matches!(connected(m), Ok(Some(_))));
        }
    }

    #[test]
    fn a_link_is_answered_with_its_request_and_then_its_response() {
        let mut stage = Stage::new();
        let sent = stage.open("https://example.com/", Some("mine"));
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!((sent[0].kind, sent[0].signature.as_str(), sent[0].reply_serial), (RETURN, "o", Some(101)));
        let path = first_string(&sent[0]);
        assert_eq!(path, "/org/freedesktop/portal/desktop/request/1_42/mine");
        // The main loop has it. (Its line is empty: the process that asked is this one, which is where
        // a line ends.)
        let asked = stage.taken().unwrap();
        assert_eq!((asked.url.as_str(), asked.line.len()), ("https://example.com/", 0));
        for (opened, code) in [(true, 0), (false, 2)] {
            let id = if opened { asked.id } else {
                assert!(stage.open("https://example.com/", None).len() == 1);
                stage.taken().unwrap().id
            };
            stage.service.respond(id, opened);
            let sent = stage.sent();
            assert_eq!(sent.len(), 1);
            assert_eq!((sent[0].kind, sent[0].member.as_deref(), sent[0].interface.as_deref(), sent[0].signature.as_str()), (SIGNAL, Some("Response"), Some(REQUEST), "ua{sv}"));
            assert_eq!(R::new(&sent[0].body, false).u32().unwrap(), code);
            // Once.
            stage.service.respond(id, opened);
            assert!(stage.sent().is_empty());
        }

        // What the call does not open: its request all the same, and the end of it after the reply.
        let sent = stage.open("file:///etc/passwd", Some("mine"));
        assert_eq!(sent.iter().map(|m| m.kind).collect::<Vec<_>>(), [RETURN, SIGNAL]);
        assert_eq!(R::new(&sent[1].body, false).u32().unwrap(), 2);
        assert!(stage.taken().is_none());

        // A token that is no part of a path, and arguments that are not the call's.
        let sent = stage.open("https://example.com/", Some("a/b"));
        assert_eq!((sent.len(), sent[0].error.as_deref()), (1, Some("org.freedesktop.portal.Error.InvalidArgument")));
        let sent = stage.call(OBJECT, OPEN_URI, "OpenURI", "s", text("https://example.com/"));
        assert_eq!(sent[0].error.as_deref(), Some(INVALID_ARGS));
        assert!(stage.taken().is_none() && stage.service.requests.is_empty());
    }

    /// A process can keep whoever reads what it has in its memory waiting. What is read here comes when the
    /// test looks for it, and no sooner.
    #[test]
    fn while_it_is_read_who_asks_nobody_else_waits() {
        let mut stage = Stage::new();
        let asks = |stage: &mut Stage, sender: &str, url: &str, token: &str| {
            stage.calls(sender, OBJECT, OPEN_URI, "OpenURI", "ssa{sv}", link(url, Some(token)));
            stage.service.asking.back().unwrap().id
        };
        let first = asks(&mut stage, ":1.42", "https://one.example/", "one");
        let second = asks(&mut stage, ":1.42", "https://two.example/", "two");
        let other = asks(&mut stage, ":1.43", "https://other.example/", "other");
        let closed = asks(&mut stage, ":1.43", "https://closed.example/", "closed");
        assert!(stage.sent().is_empty() && stage.taken().is_none());
        // Others are answered, and so is whoever closes a request that has no answer yet.
        stage.calls(":1.44", "/", PEER, "Ping", "", W::default());
        stage.calls(":1.43", "/org/freedesktop/portal/desktop/request/1_43/closed", REQUEST, "Close", "", W::default());
        assert_eq!(stage.sent().iter().map(|m| (m.kind, m.reply_serial)).collect::<Vec<_>>(), [(RETURN, Some(105)), (RETURN, Some(106))]);
        // Whoever is known first goes on first, but for one caller's own, which stay in their order.
        for (known, answered, url) in [
            (second, &[][..], None),
            (other, &[103], Some("https://other.example/")),
            (closed, &[104], None),
            (first, &[101, 102], Some("https://one.example/")),
        ] {
            stage.service.is_known(known, Vec::new());
            assert_eq!(stage.sent().iter().map(|m| (m.kind, m.reply_serial.unwrap())).collect::<Vec<_>>(), answered.iter().map(|to| (RETURN, *to)).collect::<Vec<_>>());
            assert_eq!(stage.taken().map(|asked| asked.url).as_deref(), url);
        }
        assert_eq!(stage.taken().unwrap().url, "https://two.example/");
        assert!(stage.taken().is_none() && stage.service.asking.is_empty());

        // No more of them at once than of requests, whatever is closed.
        for n in 0..2 * EACH {
            stage.calls(":1.50", OBJECT, OPEN_URI, "OpenURI", "ssa{sv}", link("https://a.example/", Some("t")));
            stage.calls(":1.50", "/org/freedesktop/portal/desktop/request/1_50/t", REQUEST, "Close", "", W::default());
            assert_eq!(stage.sent()[0].error.as_deref(), (n >= EACH).then_some(LIMITS_EXCEEDED));
        }
        assert_eq!(stage.service.asking.len(), EACH);
    }

    #[test]
    fn whoever_asks_as_the_name_is_let_go_of_has_an_answer_and_one_whose_call_the_bus_ended_none() {
        let asks = |stage: &mut Stage| stage.calls(":1.42", OBJECT, OPEN_URI, "OpenURI", "ssa{sv}", link("https://a.example/", None));
        let mut stage = Stage::new();
        asks(&mut stage);
        assert!(stage.sent().is_empty());
        let mut one = W::default();
        one.u(1);
        played::answers(&stage.bus, BUS, played::next_question(&stage.service.watch.bus) + 2, "u", &one);
        stage.service.release();
        // What it asked for is the request that then ends, before the name is let go of.
        let sent: Vec<_> = (0..3).map(|_| stage.bus.next().unwrap().unwrap()).collect();
        assert_eq!((sent[0].kind, sent[0].reply_serial, code(&sent[1])), (RETURN, Some(101), 2));
        assert_eq!(Some(first_string(&sent[0])), sent[1].path);
        assert_eq!(sent[2].member.as_deref(), Some("ReleaseName"));
        // Who it was is known too late, and nothing comes of it.
        stage.know_who_asks();
        std::thread::sleep(Duration::from_millis(50));
        stage.service.woken();
        assert!(stage.sent().is_empty() && stage.taken().is_none());

        let mut stage = Stage::new();
        stage.service.on = "this bus".into();
        asks(&mut stage);
        let (ours, theirs) = played::pair();
        let bus = std::thread::spawn(move || {
            let mut bus = Daemon::on(theirs, "this bus", ":1.2");
            bus.asked("RequestName");
            bus
        });
        let mut again = Bus::open(ours, true, None, None).unwrap();
        on_the_session_bus(&mut again, None).unwrap();
        stage.service.begin_again(again);
        std::thread::sleep(Duration::from_millis(50));
        stage.service.woken();
        assert!(stage.service.requests.is_empty() && stage.taken().is_none(), "whoever asked was told that it failed");
        let mut bus = bus.join().unwrap();
        while let Some(m) = bus.conn.next().unwrap() {
            assert_ne!(m.kind, RETURN);
        }

        // The same where there is no other connection yet as it is known; or where that goes as the bus is asked
        // who it was.
        let mut stage = Stage::new();
        asks(&mut stage);
        stage.service.watch.bus.is_gone_for(io::ErrorKind::TimedOut.into());
        stage.know_who_asks();
        assert!(stage.service.requests.is_empty() && stage.taken().is_none(), "whoever asked was told that it failed");
        let [path, interface, member, sender] = [OBJECT, OPEN_URI, "OpenURI", ":1.42"].map(|part| Some(part.to_string()));
        let body = link("https://a.example/", None).b;
        stage.service.call(&Msg { kind: CALL, serial: 200, path, interface, member, sender, signature: "ssa{sv}".into(), body, ..Msg::default() });
        assert!(stage.service.requests.is_empty() && stage.service.asking.is_empty() && stage.taken().is_none(), "whoever asked was told that it failed");
    }

    #[test]
    fn a_request_is_closed_by_its_caller_alone() {
        let mut stage = Stage::new();
        let path = first_string(&stage.open("https://example.com/", None)[0]);
        let id = stage.taken().unwrap().id;
        let sent = stage.call_from(":1.9", &path, REQUEST, "Close", "", W::default());
        assert_eq!(sent[0].error.as_deref(), Some("org.freedesktop.DBus.Error.AccessDenied"));
        let sent = stage.call(&path, REQUEST, "Close", "", W::default());
        assert_eq!((sent.len(), sent[0].kind), (1, RETURN));
        stage.service.respond(id, true);
        assert!(stage.sent().is_empty(), "no Response after it is closed");
        assert_eq!(stage.call(&path, REQUEST, "Close", "", W::default())[0].error.as_deref(), Some(UNKNOWN_METHOD));
        // One that the main loop has not taken yet is not opened any more, and the next to it is.
        let path = first_string(&stage.open("https://one.example/", None)[0]);
        stage.open("https://two.example/", None);
        stage.call(&path, REQUEST, "Close", "", W::default());
        assert_eq!(stage.taken().unwrap().url, "https://two.example/");
        assert!(stage.taken().is_none());
    }

    #[test]
    fn what_is_longer_than_anything_real_is_refused_and_little_of_it_said_back() {
        let mut stage = Stage::new();
        // Every character of it grows when it is shown: in an error's text, or in the log.
        let long = "\u{1}\n\"\u{e9}".repeat(40_000);
        let path = format!("/{}", "a".repeat(200_000));
        let (member, interface) = ("m".repeat(255), format!("{}.{}", "i".repeat(127), "j".repeat(127)));
        let mut set = two(&long, "version");
        set.g("s");
        set.s(&long);
        let long_token = "t".repeat(LONGEST_NAME + 1);
        let long_link = format!("https://a.example/{}", "a".repeat(LONGEST_LINK));
        for (path, interface, member, signature, body, error) in [
            (OBJECT, PROPERTIES, "Get", "ss", two(OPEN_URI, &long), INVALID_ARGS),
            (OBJECT, PROPERTIES, "Get", "ss", two(&long, "version"), INVALID_ARGS),
            (OBJECT, PROPERTIES, "Get", "ss", two(REALTIME, &long), INVALID_ARGS),
            (OBJECT, PROPERTIES, "GetAll", "s", text(&long), INVALID_ARGS),
            (OBJECT, PROPERTIES, "Set", "ssv", set, INVALID_ARGS),
            (OBJECT, OPEN_URI, "OpenURI", "ssa{sv}", link("https://a.example/", Some(&long)), INVALID_ARGS),
            (OBJECT, OPEN_URI, "OpenURI", "ssa{sv}", link("https://a.example/", Some(&long_token)), INVALID_ARGS),
            (OBJECT, OPEN_URI, "OpenURI", "ssa{sv}", link(&long_link, None), INVALID_ARGS),
            // As long as the bus lets a name be, and a path, for which it knows no bound.
            (OBJECT, &interface, &member, "", W::default(), UNKNOWN_METHOD),
            (&path, &interface, &member, "", W::default(), UNKNOWN_METHOD),
            (&path, INTROSPECTABLE, "Introspect", "", W::default(), UNKNOWN_METHOD),
        ] {
            let sent = stage.call(path, interface, member, signature, body);
            assert_eq!((sent.len(), sent[0].error.as_deref()), (1, Some(error)), "{}", &member[..member.len().min(20)]);
            assert!(sent[0].body.len() < 1024, "{} bytes are said of it", sent[0].body.len());
        }
        assert!(stage.taken().is_none() && stage.service.requests.is_empty());
        // One too long to be read at all: known for whose it is, and answered.
        stage.service.call(&Msg { kind: CALL, serial: 7, path: Some(OBJECT.into()), member: Some("OpenURI".into()), sender: Some(":1.42".into()), signature: "ssa{sv}".into(), cut: true, ..Msg::default() });
        let sent = stage.sent();
        assert_eq!((sent.len(), sent[0].reply_serial, sent[0].error.as_deref()), (1, Some(7), Some(INVALID_ARGS)));

        // And as long as they may be.
        let (token, link) = (&long_token[1..], &long_link[..LONGEST_LINK]);
        let sent = stage.open(link, Some(token));
        assert!(first_string(&sent[0]).ends_with(token));
        assert_eq!(stage.taken().unwrap().url, link);
    }

    #[test]
    fn so_many_links_are_waited_for_and_no_more() {
        let mut stage = Stage::new();
        for _ in 0..EACH {
            assert_eq!(stage.open("https://a.example/", None)[0].kind, RETURN);
        }
        // The rest are refused as they come. The bus is not asked about them, nor the main loop.
        let asked = played::next_question(&stage.service.watch.bus);
        for n in 1..=2000 {
            let sent = stage.open("https://a.example/", Some("same"));
            assert_eq!((sent.len(), sent[0].error.as_deref()), (1, Some(LIMITS_EXCEEDED)));
            assert_eq!(played::next_question(&stage.service.watch.bus), asked + n, "more was sent than that");
        }
        assert_eq!((held(&stage.service.waiting).len(), stage.service.requests.len()), (EACH, EACH));
        // Others have their places still, until there are none.
        let mut stage = Stage::new();
        let opened = (0..200).filter(|n| stage.open_from(&format!(":1.{}", 100 + n / 10), "https://a.example/", None)[0].kind == RETURN).count();
        assert_eq!((opened, stage.service.requests.len()), (TOGETHER, TOGETHER));
        // One is answered, and there is a place for one.
        let first = stage.taken().unwrap();
        stage.service.respond(first.id, true);
        assert_eq!(code(&stage.sent()[0]), 0);
        assert_eq!(stage.open("https://a.example/", None)[0].kind, RETURN);
        assert_eq!(stage.open("https://a.example/", None)[0].error.as_deref(), Some(LIMITS_EXCEEDED));
    }

    #[test]
    fn letting_go_of_the_name_ends_every_request_first() {
        let mut stage = Stage::new();
        let taken = stage.open("https://one.example/", None);
        stage.taken().unwrap();
        let waiting = stage.open("https://two.example/", None);
        // Two answers go out, and then the bus is asked.
        let mut one = W::default();
        one.u(1);
        played::answers(&stage.bus, BUS, played::next_question(&stage.service.watch.bus) + 2, "u", &one);
        stage.service.release();
        let mut ended = Vec::new();
        for _ in 0..2 {
            let response = stage.bus.next().unwrap().unwrap();
            assert_eq!(code(&response), 2);
            ended.push(response.path.unwrap());
        }
        ended.sort();
        let mut asked = [first_string(&taken[0]), first_string(&waiting[0])];
        asked.sort();
        assert_eq!(ended, asked);
        // Whoever listens for a `Response` hears it only from who has the name.
        assert_eq!(stage.bus.next().unwrap().unwrap().member.as_deref(), Some("ReleaseName"));
        assert!(stage.taken().is_none(), "nor is it opened after that");
        assert!(!stage.service.ours());
    }

    #[test]
    fn what_anybody_can_have_said_in_the_log_is_said_so_often() {
        let start = Instant::now();
        let mut sparing = Sparing::default();
        let after = |seconds: u64| start + Duration::from_secs(seconds);
        for _ in 0..LINES {
            assert_eq!(sparing.say(start).as_deref(), Some(""));
        }
        for _ in 0..5000 {
            assert_eq!(sparing.say(start), None);
        }
        // One a second from then on, and the first tells of those that were not said.
        assert_eq!(sparing.say(after(1)).as_deref(), Some(" (5000 more lines like this one were left out)"));
        assert_eq!(sparing.say(after(1)), None);
        assert_eq!(sparing.say(after(3)).as_deref(), Some(" (1 more lines like this one were left out)"));
        assert_eq!(sparing.say(after(3)).as_deref(), Some(""));
        assert_eq!(sparing.say(after(3)), None);
        // After a quiet while as many at once as at first, and never more.
        assert_eq!((0..1000).filter(|_| sparing.say(after(9000)).is_some()).count() as u64, LINES);
    }

    #[test]
    fn everything_else_is_answered_and_what_is_not_here_with_an_error() {
        let mut stage = Stage::new();
        // The version, alone and with all there are.
        let sent = stage.call(OBJECT, PROPERTIES, "Get", "ss", two(OPEN_URI, "version"));
        let mut r = R::new(&sent[0].body, false);
        assert_eq!((sent[0].signature.as_str(), r.g().unwrap().as_str(), r.u32().unwrap()), ("v", "u", 1));
        let sent = stage.call(OBJECT, PROPERTIES, "GetAll", "s", text(OPEN_URI));
        let mut version = 0;
        each(&mut holding(&sent[0], "a{sv}").unwrap(), 8, |r| {
            assert_eq!((r.s()?.as_str(), r.g()?.as_str()), ("version", "u"));
            version = r.u32()?;
            Ok(())
        })
        .unwrap();
        assert_eq!(version, 1);
        // Described at each step of the way to it.
        for (path, holds) in [("/", "<node name=\"org\"/>"), ("/org/freedesktop", "<node name=\"portal\"/>"), (OBJECT, "<method name=\"OpenURI\">")] {
            let sent = stage.call(path, INTROSPECTABLE, "Introspect", "", W::default());
            assert!(first_string(&sent[0]).contains(holds), "{path}");
        }
        assert_eq!(stage.call("/", PEER, "Ping", "", W::default())[0].kind, RETURN);
        // A call with no interface to it.
        assert_eq!(stage.call(OBJECT, "", "Introspect", "", W::default())[0].kind, RETURN);

        let empty = W::default;
        for (path, interface, member, signature, body, error) in [
            (OBJECT, "org.freedesktop.portal.FileChooser", "OpenFile", "", empty(), UNKNOWN_METHOD),
            (OBJECT, "org.freedesktop.portal.Settings", "Read", "ss", two("a", "b"), UNKNOWN_METHOD),
            (OBJECT, OPEN_URI, "OpenDirectory", "", empty(), UNKNOWN_METHOD),
            (OBJECT, OPEN_URI, "", "", empty(), UNKNOWN_METHOD),
            ("/org/freedesktop/portal", OPEN_URI, "OpenURI", "", empty(), UNKNOWN_METHOD),
            ("/elsewhere", INTROSPECTABLE, "Introspect", "", empty(), UNKNOWN_METHOD),
            ("/org/freedesktop/portal/desktop/request/1_42/none", REQUEST, "Close", "", empty(), UNKNOWN_METHOD),
            (OBJECT, PROPERTIES, "Get", "ss", two(OPEN_URI, "colour"), INVALID_ARGS),
            (OBJECT, PROPERTIES, "Get", "ss", two("org.freedesktop.portal.Settings", "version"), INVALID_ARGS),
            (OBJECT, PROPERTIES, "GetAll", "s", text("org.freedesktop.portal.Settings"), INVALID_ARGS),
            (OBJECT, PROPERTIES, "Get", "", empty(), INVALID_ARGS),
        ] {
            let sent = stage.call(path, interface, member, signature, body);
            assert_eq!((sent.len(), sent[0].kind, sent[0].error.as_deref()), (1, ERROR, Some(error)), "{path} {interface} {member}");
            assert!(!first_string(&sent[0]).is_empty());
        }

        // And the name no longer this host's: that nobody is here.
        played::changes_hands(&stage.bus, BUS, NAME, ":1.1", ":1.7");
        stage.service.hear();
        assert_eq!(stage.open("https://example.com/", None)[0].error.as_deref(), Some("org.freedesktop.DBus.Error.ServiceUnknown"));
        assert!(stage.taken().is_none());
    }

    fn two(a: &str, b: &str) -> W {
        let mut w = text(a);
        w.s(b);
        w
    }

    /// A process, a thread and a priority, as the two calls take them.
    fn thread(process: u64, thread: u64, priority: i32) -> W {
        let mut w = W::default();
        put_long(&mut w, process);
        put_long(&mut w, thread);
        w.u(priority as u32);
        w
    }

    fn number(kind: &str, value: i64) -> W {
        let mut w = W::default();
        Number(kind.into(), value).write(&mut w);
        w
    }

    /// This process and the thread the test runs on.
    fn me() -> (u64, u64) {
        // SAFETY: gettid cannot fail and touches no memory.
        (std::process::id().into(), unsafe { libc::syscall(libc::SYS_gettid) } as u64)
    }

    #[test]
    fn what_pipewire_asks_is_asked_of_rtkit_and_its_answer_goes_back() {
        let mut stage = Stage::with_rtkit();
        let (pid, tid) = me();

        // Its limits, one after the other, with the type and the sign each has there.
        for (name, kind, value) in [("MaxRealtimePriority", "i", 20), ("MinNiceLevel", "i", -15), ("RTTimeUSecMax", "x", 200_000), ("RTTimeUSecMax", "x", -(1 << 40))] {
            assert!(stage.call(OBJECT, PROPERTIES, "Get", "ss", two(REALTIME, name)).is_empty(), "nothing is said before RTKit has");
            let asked = stage.asked_of_rtkit().unwrap();
            assert_eq!((asked.kind, asked.path.as_deref(), asked.interface.as_deref()), (CALL, Some(RTKIT_PATH), Some(PROPERTIES)));
            assert_eq!((asked.member.as_deref(), asked.signature.as_str()), (Some("Get"), "ss"));
            assert_eq!(asked.flags, 0, "it is started for it");
            let mut r = R::new(&asked.body, asked.big);
            assert_eq!((r.s().unwrap().as_str(), r.s().unwrap().as_str()), (RTKIT, name));
            let sent = stage.rtkit_says(&asked, Ok(("v", number(kind, value))));
            assert_eq!((sent.len(), sent[0].kind, sent[0].reply_serial), (1, RETURN, Some(stage.serial)));
            assert_eq!(Number::read(&mut holding(&sent[0], "v").unwrap(), false), Ok(Number(kind.into(), value)));
        }
        // All of them at once, with the version, which is the portal's own; what else RTKit has is not.
        assert!(stage.call(OBJECT, PROPERTIES, "GetAll", "s", text(REALTIME)).is_empty());
        let asked = stage.asked_of_rtkit().unwrap();
        assert_eq!((asked.member.as_deref(), first_string(&asked).as_str()), (Some("GetAll"), RTKIT));
        let mut all = W::default();
        all.array(8, |w| {
            for (name, kind, value) in [("RTTimeUSecMax", "x", 200_000), ("MaxRealtimePriority", "i", 20)] {
                w.pad(8);
                w.s(name);
                Number(kind.into(), value).write(w);
            }
            w.pad(8);
            w.s("Colour");
            w.g("s");
            w.s("red");
            w.pad(8);
            w.s("MinNiceLevel");
            Number("i".into(), -15).write(w);
        });
        let sent = stage.rtkit_says(&asked, Ok(("a{sv}", all)));
        let mut found = HashMap::new();
        each(&mut holding(&sent[0], "a{sv}").unwrap(), 8, |r| {
            let name = r.s()?;
            let value = if name == "version" { (r.g()?, r.u32()?.into()) } else { Number::read(r, false).map(|n| (n.0, n.1))? };
            found.insert(name, value);
            Ok(())
        })
        .unwrap();
        let expected = [("MaxRealtimePriority", "i", 20), ("MinNiceLevel", "i", -15), ("RTTimeUSecMax", "x", 200_000), ("version", "u", 1)];
        assert_eq!(found, expected.into_iter().map(|(name, kind, value)| (name.to_string(), (kind.to_string(), value))).collect());

        // A thread of the caller's own: the numbers it gave, and RTKit's yes or no as it said it.
        for (call, takes, thread_, priority, answer) in [
            ("MakeThreadRealtimeWithPID", "ttu", tid, 88, Ok(("", W::default()))),
            ("MakeThreadHighPriorityWithPID", "tti", 0, -11, Ok(("", W::default()))),
            ("MakeThreadRealtimeWithPID", "ttu", tid, 20, Err(("org.freedesktop.DBus.Error.AccessDenied", "Operation not permitted"))),
        ] {
            assert!(stage.call(OBJECT, REALTIME, call, takes, thread(pid, thread_, priority)).is_empty());
            let asked = stage.asked_of_rtkit().unwrap();
            assert_eq!((asked.kind, asked.path.as_deref(), asked.interface.as_deref()), (CALL, Some(RTKIT_PATH), Some(RTKIT)));
            assert_eq!((asked.member.as_deref(), asked.signature.as_str(), asked.flags), (Some(call), takes, 0));
            assert_eq!(asked.body, thread(pid, thread_, priority).b);
            let refused = answer.as_ref().err().copied();
            let sent = stage.rtkit_says(&asked, answer);
            assert_eq!((sent.len(), sent[0].reply_serial), (1, Some(stage.serial)));
            match refused {
                None => assert_eq!((sent[0].kind, sent[0].signature.as_str()), (RETURN, "")),
                Some((name, why)) => assert_eq!((sent[0].kind, sent[0].error.as_deref(), first_string(&sent[0]).as_str()), (ERROR, Some(name), why)),
            }
        }

        // Answered in the order RTKit answers, each call for itself. One that wants no answer is
        // passed on all the same, and gets none.
        stage.call(OBJECT, PROPERTIES, "Get", "ss", two(REALTIME, "MinNiceLevel"));
        stage.call(OBJECT, PROPERTIES, "Get", "ss", two(REALTIME, "MaxRealtimePriority"));
        let (first, second) = (stage.asked_of_rtkit().unwrap(), stage.asked_of_rtkit().unwrap());
        assert_eq!(stage.rtkit_says(&second, Ok(("v", number("i", 20))))[0].reply_serial, Some(stage.serial));
        assert_eq!(stage.rtkit_says(&first, Ok(("v", number("i", -15))))[0].reply_serial, Some(stage.serial - 1));
        stage.service.call(&Msg {
            kind: CALL,
            flags: NO_REPLY_EXPECTED,
            path: Some(OBJECT.into()),
            interface: Some(PROPERTIES.into()),
            member: Some("Get".into()),
            signature: "ss".into(),
            body: two(REALTIME, "MinNiceLevel").b,
            ..Msg::default()
        });
        let asked = stage.asked_of_rtkit().unwrap();
        assert!(stage.rtkit_says(&asked, Ok(("v", number("i", -15)))).is_empty());
        // Nonsense is an error, not silence.
        stage.call(OBJECT, PROPERTIES, "Get", "ss", two(REALTIME, "MinNiceLevel"));
        let asked = stage.asked_of_rtkit().unwrap();
        assert_eq!(stage.rtkit_says(&asked, Ok(("s", text("fifteen"))))[0].error.as_deref(), Some(FAILED));
        // None of it is a reason to look for a desktop.
        assert!(stage.service.passed.is_empty() && !stage.service.watch.has_news());
    }

    #[test]
    fn rtkits_answer_is_nobody_elses_to_give() {
        let mut stage = Stage::with_rtkit();
        assert!(stage.call(OBJECT, PROPERTIES, "Get", "ss", two(REALTIME, "MaxRealtimePriority")).is_empty());
        let asked = stage.asked_of_rtkit().unwrap();
        // Anybody on the system bus, by RTKit's name even, and the bus itself, which has no limits.
        for forger in [":1.66", RTKIT, BUS] {
            assert!(stage.system_bus_says(forger, &asked, Ok(("v", number("i", 99)))).is_empty(), "{forger}");
        }
        assert!(stage.system_bus_says(":1.66", &asked, Err(("org.freedesktop.DBus.Error.AccessDenied", "no"))).is_empty());
        let sent = stage.rtkit_says(&asked, Ok(("v", number("i", 20))));
        assert_eq!(Number::read(&mut holding(&sent[0], "v").unwrap(), false), Ok(Number("i".into(), 20)));
        // Whoever had its name before is nobody any more, from the moment that the bus says so.
        stage.call(OBJECT, PROPERTIES, "Get", "ss", two(REALTIME, "MinNiceLevel"));
        let asked = stage.asked_of_rtkit().unwrap();
        played::changes_hands(stage.system.as_ref().unwrap(), BUS, RTKIT, IT, ":1.10");
        assert!(stage.rtkit_says(&asked, Ok(("v", number("i", 1)))).is_empty());
        assert_eq!(stage.system_bus_says(":1.10", &asked, Ok(("v", number("i", -15)))).len(), 1);
        // The bus's word that it cannot be asked, or has gone without an answer, goes back as it is; and
        // no more of what is said with an error than anything real has.
        for why in ["The name is not activatable".to_string(), "\u{e9}".repeat(100_000)] {
            stage.call(OBJECT, PROPERTIES, "Get", "ss", two(REALTIME, "MinNiceLevel"));
            let asked = stage.asked_of_rtkit().unwrap();
            let sent = stage.system_bus_says(BUS, &asked, Err((NOBODY[1], &why)));
            assert_eq!((sent[0].error.as_deref(), first_string(&sent[0])), (Some(NOBODY[1]), why.chars().take(LONGEST_NAME).collect()));
        }
        assert!(stage.service.passed.is_empty());
    }

    #[test]
    fn so_many_questions_are_with_rtkit_and_no_more() {
        let mut stage = Stage::with_rtkit();
        let ask = |stage: &mut Stage, sender: &str| stage.call_from(sender, OBJECT, PROPERTIES, "GetAll", "s", text(REALTIME)).pop();
        for _ in 0..WITH_RTKIT.0 {
            assert!(ask(&mut stage, ":1.42").is_none());
        }
        for _ in 0..1000 {
            assert_eq!(ask(&mut stage, ":1.42").unwrap().error.as_deref(), Some(LIMITS_EXCEEDED));
        }
        assert_eq!(stage.service.passed.len(), WITH_RTKIT.0);
        // Others too, until that is enough of all of them.
        let passed = (0..1000).filter(|n| ask(&mut stage, &format!(":1.{}", 100 + n / 4)).is_none()).count();
        assert_eq!(passed, WITH_RTKIT.1 - WITH_RTKIT.0);
        // One is answered, and there is room for one.
        let asked = stage.asked_of_rtkit().unwrap();
        assert_eq!(stage.rtkit_says(&asked, Ok(("a{sv}", W { b: vec![0; 8], ..W::default() }))).len(), 1);
        assert!(ask(&mut stage, ":1.42").is_none());
        assert_eq!(ask(&mut stage, ":1.42").unwrap().error.as_deref(), Some(LIMITS_EXCEEDED));
    }

    #[test]
    fn rtkit_is_asked_for_the_callers_own_threads_alone() {
        let mut stage = Stage::with_rtkit();
        let (pid, tid) = me();
        let parent = u64::from(std::os::unix::process::parent_id());
        for (what, process, thread_) in [("another process", parent, 0), ("its thread", parent, parent), ("another's thread as its own", pid, parent), ("no such thread", pid, u64::MAX), ("no such process", 0, 0)] {
            for (call, takes) in THREAD_CALLS {
                let sent = stage.call(OBJECT, REALTIME, call, takes, thread(process, thread_, 10));
                assert_eq!((sent.len(), sent[0].error.as_deref()), (1, Some(NOT_ALLOWED)), "{what}");
            }
        }
        // The bus says who asks, whatever the call says; and a call that is not what it should be.
        stage.pid = parent as u32;
        let sent = stage.call(OBJECT, REALTIME, "MakeThreadRealtimeWithPID", "ttu", thread(pid, tid, 10));
        assert_eq!(sent[0].error.as_deref(), Some(NOT_ALLOWED));
        stage.pid = pid as u32;
        let sent = stage.call(OBJECT, REALTIME, "MakeThreadRealtimeWithPID", "tti", thread(pid, tid, 10));
        assert_eq!(sent[0].error.as_deref(), Some(INVALID_ARGS));
        // One the bus knows nothing of, or that has gone: as for a sandbox.
        let numbered = |pid| Connected { pid, itself: None };
        assert_eq!(its_own(None, pid, tid).unwrap_err().0, UNKNOWN_METHOD);
        assert_eq!(its_own(Some(&numbered(i32::MAX)), i32::MAX as u64, 0).unwrap_err().0, UNKNOWN_METHOD);
        assert!(stage.asked_of_rtkit().is_none() && stage.service.passed.is_empty(), "RTKit was asked");
        assert_eq!(its_own(Some(&numbered(pid as i32)), pid, tid), Ok(()));
        // Its number was another's when it connected, and that one has ended.
        let mut ended = sleeper();
        let itself = Some(itself(&ended));
        ended.kill().unwrap();
        ended.wait().unwrap();
        assert_eq!(its_own(Some(&Connected { pid: pid as i32, itself }), pid, tid).unwrap_err().0, NOT_ALLOWED);

        // In a sandbox it has a number of its own there, after the one it has here: `NSpid` has both.
        assert!(numbered_here("Name:\tpw-cat\nTgid:\t48213\nNStgid:\t48213\nNSpid:\t48213\nNSpgid:\t48213\n"));
        assert!(!numbered_here("Name:\tpw-cat\nTgid:\t48213\nNStgid:\t48213\t7\nNSpid:\t48213\t7\nNSpgid:\t48213\t7\n"));
        assert!(!numbered_here("Name:\tpw-cat\nNSpid:\t48213\t7\t2\n") && !numbered_here("Name:\tpw-cat\n") && !numbered_here(""));
    }

    #[test]
    fn whoever_asks_for_rtkit_is_answered_where_it_is_not() {
        let (pid, tid) = me();
        // No system bus at all: at once.
        let mut stage = Stage::new();
        for (interface, member, signature, body) in [
            (PROPERTIES, "Get", "ss", two(REALTIME, "RTTimeUSecMax")),
            (PROPERTIES, "GetAll", "s", text(REALTIME)),
            (REALTIME, "MakeThreadRealtimeWithPID", "ttu", thread(pid, tid, 88)),
        ] {
            let sent = stage.call(OBJECT, interface, member, signature, body);
            assert_eq!((sent.len(), sent[0].error.as_deref(), first_string(&sent[0]).as_str()), (1, Some(FAILED), "RealtimeKit was not found"));
        }
        // The version is not RTKit's.
        assert_eq!(stage.call(OBJECT, PROPERTIES, "Get", "ss", two(REALTIME, "version"))[0].kind, RETURN);
        // And what neither has, or only has to be read, as of any other interface.
        for (member, signature, body, error) in [
            ("Get", "ss", two(REALTIME, "colour"), INVALID_ARGS),
            ("Set", "ssv", two(REALTIME, "MinNiceLevel"), "org.freedesktop.DBus.Error.PropertyReadOnly"),
            ("Set", "ssv", two(REALTIME, "version"), "org.freedesktop.DBus.Error.PropertyReadOnly"),
            ("Set", "ssv", two(OPEN_URI, "MinNiceLevel"), INVALID_ARGS),
        ] {
            assert_eq!(stage.call(OBJECT, PROPERTIES, member, signature, body)[0].error.as_deref(), Some(error));
        }
        assert_eq!(stage.call(OBJECT, REALTIME, "MakeCoffee", "", W::default())[0].error.as_deref(), Some(UNKNOWN_METHOD));

        // One that says nothing: when its time is up, and what it says after that is nobody's.
        let mut stage = Stage::with_rtkit();
        for _ in 0..2 {
            assert!(stage.call(OBJECT, PROPERTIES, "Get", "ss", two(REALTIME, "RTTimeUSecMax")).is_empty());
        }
        let asked = stage.asked_of_rtkit().unwrap();
        stage.service.give_up_on_rtkit();
        assert!(stage.sent().is_empty(), "before its time");
        stage.service.passed[0].until = Instant::now();
        stage.service.give_up_on_rtkit();
        let sent = stage.sent();
        assert_eq!((sent.len(), sent[0].reply_serial, sent[0].error.as_deref()), (1, Some(stage.serial - 1), Some(NO_REPLY)));
        assert!(stage.rtkit_says(&asked, Ok(("v", number("x", 200_000)))).is_empty() && !stage.service.watch.has_news());
        // The system bus goes while somebody waits.
        stage.service.watch.system = Bus::none();
        stage.service.give_up_on_rtkit();
        assert_eq!(stage.sent()[0].error.as_deref(), Some(NO_REPLY));
        assert!(stage.service.passed.is_empty());
    }

    #[test]
    fn the_first_sign_of_a_desktop_is_enough_and_its_end_is_heard_of() {
        let mut leader = sleeper();
        let of = |id: &str, kind: &str, leader| Session { path: format!("/{id}"), leader, ..session(id, "user", kind, "active") };
        let mut stage = Stage::with_rtkit();
        played::following(&mut stage.service.watch.system, LOGIND, true, Some(":1.5"));
        let sessions = vec![of("7", "tty", 1), of("8", "wayland", leader.id() as i32), of("9", "x11", 1)];
        let system = Daemon::on(stage.system.take().unwrap(), "", "").serves(&Arc::new(Mutex::new(sessions)));
        let mut one = W::default();
        one.u(1);
        played::answers(&stage.bus, BUS, played::next_question(&stage.service.watch.bus), "u", &one);
        stage.service.look();
        // The name is let go of, and nobody on that bus was asked anything before.
        assert!(!stage.service.ours());
        assert_eq!(stage.bus.next().unwrap().unwrap().member.as_deref(), Some("ReleaseName"));
        assert!(stage.bus.next().unwrap().is_none());
        assert!(matches!(&stage.service.said, Some(Some(Why::Login(Sign::Session(id, kind)))) if (id.as_str(), kind.as_str()) == ("8", "wayland")));
        // It ends with the process that it began with, of which logind tells nobody.
        assert!(!stage.service.watch.has_news());
        leader.kill().unwrap();
        assert!(wait(&stage.service.watch.beside_the_bus().skip(1).collect::<Vec<_>>(), libc::POLLIN, Some(Instant::now() + Duration::from_secs(10))));
        assert!(stage.service.watch.has_news() && !stage.service.watch.has_news(), "once");
        // It has ended, and nobody has heard of it yet. If logind says all the same that the session goes on,
        // it does, and there is nothing more to be told of by.
        assert!(matches!(stage.service.watch.login(), (Login::Seen(Sign::Session(id, _)), _) if id == "8"));
        assert!(stage.service.watch.rests_on.is_none());
        leader.wait().unwrap();
        drop(stage);
        // The second time, once more: that session.
        let each = ["ListSessions", "GetAll", "GetAll", "GetAll"];
        assert_eq!(system.join().unwrap().asked, [&each[..], &each[..], &["GetAll"]].concat());
    }

    /// A desktop's portal, by what it calls itself, with this environment.
    fn portal_with(called: &str, environment: &[(&str, &str)]) -> std::process::Child {
        use std::os::unix::process::CommandExt;
        let mut command = std::process::Command::new("sleep");
        command.arg0(called).arg("30").env_clear().env("PATH", std::env::var_os("PATH").unwrap_or_default());
        let portal = command.envs(environment.iter().copied()).spawn().unwrap();
        // It is started before it is that program: for a moment it has nothing to be read.
        let end = Instant::now() + Duration::from_secs(10);
        while std::fs::read(format!("/proc/{}/environ", portal.id())).unwrap().is_empty() {
            assert!(Instant::now() < end, "it never came");
            std::thread::sleep(Duration::from_millis(1));
        }
        portal
    }

    #[test]
    fn a_desktops_portal_is_left_behind_when_no_display_that_it_knows_answers() {
        let place = Place::new("left-behind");
        std::fs::create_dir_all(place.0.join("x")).unwrap();
        let (x, own) = (place.0.join("x/X7"), place.0.join("wayland-7"));
        let mut stage = Stage::new();
        stage.service.watch.displays = Displays::of([Some(place.0.clone()), Some(place.0.join("x"))], -1, Vec::new(), None);
        // `meanwhile`, it runs.
        let mut left_with = |called: &str, environment: &[(&str, &str)], meanwhile: &dyn Fn() -> Option<Serving>| {
            let mut portal = portal_with(called, environment);
            let _server = meanwhile();
            let itself = Connected { pid: portal.id() as i32, itself: Some(itself(&portal)) };
            let left = stage.service.watch.is_left_behind(&itself);
            portal.kill().unwrap();
            portal.wait().unwrap();
            // Of one that has ended nothing is said.
            assert!(!stage.service.watch.is_left_behind(&itself));
            left
        };
        // The same number has another server by now, that began after it did: the login screen's.
        let later = || {
            std::thread::sleep(Duration::from_millis(50));
            Some(Serving::at(&x, &[]))
        };
        assert!(left_with(THEIRS, &[("DISPLAY", ":7")], &later));
        std::fs::remove_file(&x).unwrap();
        let mut left = |called: &str, environment: &[(&str, &str)]| left_with(called, environment, &|| None);
        let at = own.to_str().unwrap();
        // None of its own, or one that is not there; and it is no other program that has the name.
        assert!(left(THEIRS, &[]) && left("/usr/libexec/xdg-desktop-portal", &[("DISPLAY", ":7"), ("WAYLAND_DISPLAY", at)]));
        assert!(!left("another-portal", &[]) && !left("xdg-desktop-portal-gtk", &[]));
        // One that answers, and was there before it: this process's.
        let listens = UnixListener::bind(&x).unwrap();
        assert!(!left(THEIRS, &[("DISPLAY", ":7")]) && !left(THEIRS, &[("DISPLAY", ":7"), ("WAYLAND_DISPLAY", at)]));
        assert!(left(THEIRS, &[("DISPLAY", ":8")]) && left(THEIRS, &[("WAYLAND_DISPLAY", at)]));
        assert!(!left(THEIRS, &[("DISPLAY", "elsewhere.example:7")]), "it cannot be told");
        drop(listens);
        let _listens = UnixListener::bind(&own).unwrap();
        assert!(!left(THEIRS, &[("WAYLAND_DISPLAY", at)]));
    }

    /// A bus as the test plays it, at the other end of one connection of the host's: with nobody else on it, but
    /// for whom a test has say something.
    struct Daemon {
        conn: Conn,
        id: &'static str,
        /// The connection's name.
        host: &'static str,
        /// Whether it has the portal's.
        has_it: bool,
        /// And if not, who has: a connection, and its process. It lets itself be replaced.
        theirs: Option<(&'static str, u32)>,
        /// The user manager's environment. It does not run [`TARGET`].
        environment: Option<Vec<String>>,
        /// The user manager says nothing.
        silent: bool,
        /// logind's.
        sessions: Arc<Mutex<Vec<Session>>>,
        /// What it was asked, and with which flags for a name.
        asked: Vec<String>,
        flags: Vec<u32>,
        /// Whether the host takes descriptors on this connection.
        hands_over: bool,
    }

    impl Daemon {
        fn on(conn: Conn, id: &'static str, host: &'static str) -> Daemon {
            Daemon { conn, id, host, has_it: false, theirs: None, environment: None, silent: false, sessions: Arc::default(), asked: Vec::new(), flags: Vec::new(), hands_over: true }
        }

        /// The system's, on a thread of its own, until the host's end closes.
        fn serves(mut self, sessions: &Arc<Mutex<Vec<Session>>>) -> std::thread::JoinHandle<Daemon> {
            self.sessions = sessions.clone();
            std::thread::spawn(move || {
                loop {
                    match self.conn.next() {
                        Ok(Some(m)) => self.answer(&m),
                        Ok(None) => {
                            wait(&[self.conn.stream.as_raw_fd()], libc::POLLIN, None);
                        }
                        Err(_) => return self,
                    }
                }
            })
        }
    }

    impl Drop for Daemon {
        /// Closed whoever has a copy of it: a program that another test is starting has, for a moment.
        fn drop(&mut self) {
            let _ = self.conn.stream.shutdown(std::net::Shutdown::Both);
        }
    }

    impl Daemon {
        /// Be the bus until the host has sent what is `wanted`: that.
        fn until(&mut self, wanted: impl Fn(&Msg) -> bool) -> Msg {
            let end = Instant::now() + Duration::from_secs(20);
            loop {
                let Some(m) = self.conn.next().unwrap() else {
                    assert!(wait(&[self.conn.stream.as_raw_fd()], libc::POLLIN, Some(end)), "it never came");
                    continue;
                };
                if m.kind == CALL {
                    self.answer(&m);
                }
                if wanted(&m) {
                    return m;
                }
            }
        }

        /// Until the host asks this of the bus.
        fn asked(&mut self, member: &str) {
            self.until(|m| m.kind == CALL && m.member.as_deref() == Some(member));
        }

        /// Be the bus until the host has asked nothing of it for a while.
        fn until_nothing_is_asked(&mut self) {
            loop {
                match self.conn.next().unwrap() {
                    Some(m) => self.answer(&m),
                    None if wait(&[self.conn.stream.as_raw_fd()], libc::POLLIN, Some(Instant::now() + A_WHILE)) => {}
                    None => return,
                }
            }
        }

        /// Be the bus for a while: whether the host has asked this of it.
        fn is_asked(&mut self, member: &str) -> bool {
            let (end, before) = (Instant::now() + A_WHILE, self.asked.len());
            loop {
                match self.conn.next().unwrap() {
                    Some(m) => self.answer(&m),
                    None if wait(&[self.conn.stream.as_raw_fd()], libc::POLLIN, Some(end)) => {}
                    None => return self.asked[before..].iter().any(|asked| asked == member),
                }
            }
        }

        fn answer(&mut self, m: &Msg) {
            let member = m.member.as_deref().unwrap_or_default();
            if m.kind != CALL {
                return;
            }
            self.asked.push(member.into());
            let (from, answer) = match m.path.as_deref() {
                Some(BUS_PATH) => (BUS, self.own(member, m)),
                Some(MANAGER_PATH) if self.silent => return,
                Some(MANAGER_PATH) => (":1.3", self.managers(member)),
                _ => (":1.5", self.loginds(member, m)),
            };
            match answer {
                Some((signature, body)) => played::answers(&self.conn, from, m.serial, signature, &body),
                // Of anybody else there is nobody.
                None => {
                    let header = Header { reply_serial: Some(m.serial), error: Some(NOBODY[0]), ..Header::default() };
                    played::says(&self.conn, BUS, ERROR, header, "s", &text("nobody"));
                }
            }
        }

        fn own(&mut self, member: &str, m: &Msg) -> Option<(&'static str, W)> {
            let mut code = W::default();
            Some(match member {
                "GetNameOwner" => {
                    let owner = match first_string(m).as_str() {
                        NAME if self.has_it => Some(self.host),
                        NAME => self.theirs.map(|(theirs, _)| theirs),
                        MANAGER => self.environment.is_some().then_some(":1.3"),
                        LOGIND => Some(":1.5"),
                        _ => None,
                    };
                    ("s", text(owner?))
                }
                "Hello" => ("s", text(self.host)),
                "GetId" => ("s", text(self.id)),
                "AddMatch" => ("", W::default()),
                "ListActivatableNames" => ("as", W { b: vec![0; 4], ..W::default() }),
                "RequestName" => {
                    let mut r = R::new(&m.body, m.big);
                    r.skip(b"s").unwrap();
                    let flags = r.u32().unwrap();
                    self.flags.push(flags);
                    self.has_it = self.theirs.is_none() || flags & REPLACE_EXISTING != 0;
                    self.theirs.take_if(|_| self.has_it);
                    code.u(if self.has_it { 1 } else { 3 });
                    ("u", code)
                }
                "ReleaseName" => {
                    self.has_it = false;
                    code.u(1);
                    ("u", code)
                }
                "GetConnectionUnixProcessID" => {
                    code.u(std::process::id());
                    ("u", code)
                }
                "GetConnectionCredentials" => {
                    assert!(self.hands_over);
                    let theirs = self.theirs.filter(|(theirs, _)| first_string(m) == *theirs);
                    ("a{sv}", credentials(theirs.map_or(std::process::id(), |(_, pid)| pid), None))
                }
                _ => return None,
            })
        }

        fn managers(&self, member: &str) -> Option<(&'static str, W)> {
            let environment = self.environment.as_ref()?;
            Some(match member {
                "ListUnitsByPatterns" => ("a(ssssssouso)", W { b: vec![0; 8], ..W::default() }),
                "Get" => {
                    let mut body = W::default();
                    body.g("as");
                    body.array(4, |w| environment.iter().for_each(|entry| w.s(entry)));
                    ("v", body)
                }
                _ => ("", W::default()),
            })
        }

        fn loginds(&self, member: &str, m: &Msg) -> Option<(&'static str, W)> {
            // SAFETY: getuid cannot fail and touches no memory.
            let uid = unsafe { libc::getuid() };
            let sessions = self.sessions.lock().unwrap();
            let mut body = W::default();
            if member == "ListSessions" {
                body.array(8, |w| {
                    for session in sessions.iter() {
                        w.pad(8);
                        w.s(&session.id);
                        w.u(uid);
                        ["someone", "", &session.path].iter().for_each(|part| w.s(part));
                    }
                });
                return Some(("a(susso)", body));
            }
            let session = sessions.iter().find(|session| m.path.as_deref() == Some(&session.path))?;
            body.array(8, |w| {
                for (key, value) in [("Class", &session.class), ("Type", &session.kind), ("State", &session.state)] {
                    w.pad(8);
                    w.s(key);
                    w.g("s");
                    w.s(value);
                }
                w.pad(8);
                w.s("Leader");
                w.g("u");
                w.u(session.leader as u32);
            });
            Some(("a{sv}", body))
        }

        /// Its word that the portal's name has changed hands.
        fn changes_hands(&self, was: &str, is: &str) {
            played::changes_hands(&self.conn, BUS, NAME, was, is);
        }

        /// Somebody asks for a link to be opened: the request's object.
        fn link(&mut self, url: &str) -> String {
            let header = Header { path: Some(OBJECT), interface: Some(OPEN_URI), member: Some("OpenURI"), ..Header::default() };
            played::says(&self.conn, ":1.42", CALL, header, "ssa{sv}", &link(url, None));
            first_string(&self.until(|m| m.kind == RETURN))
        }

        fn response(&mut self) -> (String, u32) {
            let m = self.until(|m| m.kind == SIGNAL);
            (m.path.clone().unwrap(), code(&m))
        }
    }

    /// The portal, on session buses that the test plays: each connection it makes is the next that the
    /// test gives out, and with none to come there is no bus.
    fn on_played_buses(to_system: Door, displays: Displays) -> (Portal, impl FnMut(&'static str, &'static str) -> Daemon) {
        on_played_buses_for(true, Box::new(|_| false), to_system, displays)
    }

    fn on_played_buses_for(links: bool, notices: Notices, to_system: Door, displays: Displays) -> (Portal, impl FnMut(&'static str, &'static str) -> Daemon) {
        let (to, connections) = channel();
        let to_bus = Door::new(Box::new(move |_, _| connections.recv().map_err(|_| io::ErrorKind::ConnectionRefused.into())), Vec::new(), true, on_the_session_bus);
        let portal = Portal::on(Watch::new(to_bus, to_system, displays), links, notices).unwrap();
        let connect = move |id, host| {
            let (ours, theirs) = played::pair();
            to.send(ours).expect("it connects no more");
            Daemon::on(theirs, id, host)
        };
        (portal, connect)
    }

    /// The way to a bus that is not here.
    fn nowhere() -> Door {
        Door::new(Box::new(|_, _| Err(io::ErrorKind::NotFound.into())), Vec::new(), false, |_, _| Ok(()))
    }

    /// The next link, as the main loop has it.
    fn next(portal: &mut Portal) -> Asked {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(asked) = portal.next() {
                return asked;
            }
            assert!(Instant::now() < end, "it never came");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn a_connection_that_is_lost_is_made_again_and_the_last_word_is_waited_for() {
        let (mut portal, mut connect) = on_played_buses(nowhere(), Displays::none());
        let mut bus = connect("this bus", ":1.1");
        bus.asked("RequestName");
        let path = bus.link("https://one.example/");
        let asked = next(&mut portal);
        assert_eq!(asked.url, "https://one.example/");

        // The bus closes the connection, and is still there. What the main loop was at is answered once
        // the name is had again, and not before: from anybody else it is not heard.
        drop(bus);
        portal.answer(asked.id, true);
        let mut bus = connect("this bus", ":1.2");
        let first = bus.until(|m| m.kind == SIGNAL || m.member.as_deref() == Some("RequestName"));
        assert_eq!(first.kind, CALL);
        assert_eq!(bus.response(), (path, 0));

        // The host ends with one still to be opened: whoever waits is told, before it is over.
        let path = bus.link("https://two.example/");
        let host = std::thread::spawn(move || {
            let began = Instant::now();
            drop(portal);
            began.elapsed()
        });
        assert_eq!(bus.response(), (path, 2));
        assert!(!host.is_finished());
        bus.asked("ReleaseName");
        assert!(host.join().unwrap() < Duration::from_secs(2));
    }

    /// The main loop's word may come when the bus has closed the connection and this has not seen it yet.
    #[test]
    fn a_response_that_cannot_be_sent_is_owed_on_the_next_connection() {
        let mut stage = Stage::new();
        stage.service.on = "this bus".into();
        let paths: Vec<_> = (0..2).map(|_| first_string(&stage.open("https://a.example/", None)[0])).collect();
        let asked: Vec<_> = (0..2).map(|_| stage.taken().unwrap()).collect();
        stage.bus.stream.shutdown(std::net::Shutdown::Both).unwrap();
        stage.service.respond(asked[1].id, true);
        stage.service.respond(asked[0].id, false);
        assert_eq!(stage.service.requests.len(), 2);

        // The name first, and then each as it was answered, once.
        let (ours, theirs) = played::pair();
        let mut bus = Daemon::on(theirs, "this bus", ":1.2");
        let bus = std::thread::spawn(move || {
            bus.asked("RequestName");
            let heard = [bus.response(), bus.response()];
            (heard, bus)
        });
        let mut again = Bus::open(ours, true, None, None).unwrap();
        on_the_session_bus(&mut again, None).unwrap();
        stage.service.begin_again(again);
        let (heard, mut bus) = bus.join().unwrap();
        assert_eq!(heard, [(paths[1].clone(), 0), (paths[0].clone(), 2)]);
        assert!(stage.service.requests.is_empty() && stage.service.answered.is_empty());
        while let Some(m) = bus.conn.next().unwrap() {
            assert_ne!(m.kind, SIGNAL, "said twice");
        }
    }

    /// How long to be sure that something is not done.
    const A_WHILE: Duration = Duration::from_millis(300);

    #[test]
    fn a_bus_that_hangs_up_over_and_over_ends_nothing_and_costs_no_more_than_so() {
        let (mut portal, mut connect) = on_played_buses(nowhere(), Displays::none());
        for round in 0..3 {
            // The last of the round before is the first of these.
            for _ in round.min(1)..IN_A_ROW {
                connect("this bus", ":1.1").asked("RequestName");
            }
            // And not one more, until there is another reason: here, that somebody comes to whom it matters.
            let mut bus = connect("this bus", ":1.2");
            std::thread::sleep(A_WHILE);
            assert!(bus.conn.next().unwrap().is_none(), "one more in round {round}");
            portal.look();
            bus.asked("RequestName");
            let path = bus.link("https://one.example/");
            let asked = next(&mut portal);
            portal.answer(asked.id, true);
            assert_eq!(bus.response(), (path, 0));
        }
        assert_eq!(portal.done.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty));
    }

    /// The portal, on whatever bus has its socket there.
    fn on_the_bus_at(at: &Path) -> Portal {
        Portal::on(Watch::new(Door::to(vec![Target::Path(at.to_path_buf())], true, on_the_session_bus), nowhere(), Displays::none()), true, Box::new(|_| false)).unwrap()
    }

    /// A bus as libdbus starts one: it listens on its socket, and then gives it its mode.
    fn started(starting: Starting, at: &Path) -> UnixListener {
        let listener = starting.listens();
        touch(at);
        listener
    }

    fn touch(at: &Path) {
        std::fs::set_permissions(at, std::os::unix::fs::PermissionsExt::from_mode(0o777)).unwrap();
    }

    /// The next connection to it, if one comes in so long.
    fn comes(listener: &UnixListener, within: Duration) -> Option<UnixStream> {
        wait(&[listener.as_raw_fd()], libc::POLLIN, Some(Instant::now() + within)).then(|| listener.accept().unwrap().0)
    }

    /// And the bus on it, once it has let the host in.
    fn lets_in(listener: &UnixListener, id: &'static str, host: &'static str) -> Daemon {
        let stream = comes(listener, Duration::from_secs(20)).expect("it does not come");
        let line = || {
            let (mut line, mut byte) = (Vec::new(), [0]);
            while !line.ends_with(b"\r\n") {
                (&stream).read_exact(&mut byte).unwrap();
                line.push(byte[0]);
            }
            String::from_utf8(line).unwrap()
        };
        assert!(line().starts_with("\0AUTH EXTERNAL "));
        (&stream).write_all(b"OK 0123456789abcdef\r\n").unwrap();
        let mut next = line();
        let hands_over = next == "NEGOTIATE_UNIX_FD\r\n";
        if hands_over {
            (&stream).write_all(b"AGREE_UNIX_FD\r\n").unwrap();
            next = line();
        }
        assert_eq!(next, "BEGIN\r\n");
        stream.set_nonblocking(true).unwrap();
        let mut bus = Daemon::on(Conn::over(stream), id, host);
        bus.hands_over = hands_over;
        bus
    }

    #[test]
    fn a_bus_is_found_when_its_socket_is_there_whenever_that_is() {
        let place = Place::new("later");
        // Not even the folder is there as the host starts, nor the one that would be in.
        let at = place.0.join("run").join("bus");
        let mut portal = on_the_bus_at(&at);
        std::thread::sleep(A_WHILE);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at.with_extension("other"), "").unwrap();
        let starting = Starting::new(&at);
        std::thread::sleep(A_WHILE);
        let mut listener = started(starting, &at);
        let mut bus = lets_in(&listener, "the first", ":1.1");
        assert!(bus.hands_over);
        bus.asked("RequestName");
        let first = bus.link("https://one.example/");
        let asked = next(&mut portal);

        // It ends, and another is there in its place: twice and more in a minute, as when it is upgraded.
        for (id, host) in [("the second", ":1.7"), ("the third", ":1.1"), ("the fourth", ":1.3")] {
            std::fs::remove_file(&at).unwrap();
            drop((listener, bus));
            listener = started(Starting::new(&at), &at);
            bus = lets_in(&listener, id, host);
            bus.asked("RequestName");
        }
        // There nobody is told of what was asked on the first.
        portal.answer(asked.id, true);
        let path = bus.link("https://two.example/");
        assert_eq!(path, first);
        let asked = next(&mut portal);
        portal.answer(asked.id, false);
        assert_eq!(bus.response(), (path, 2));
    }

    #[test]
    fn a_connection_with_more_on_it_than_can_be_closed_is_given_up_and_the_next_takes_nothing() {
        let place = Place::new("takes-nothing");
        std::fs::create_dir_all(&place.0).unwrap();
        let at = place.0.join("bus");
        let listener = Arc::new(started(Starting::new(&at), &at));
        let mut stage = Stage::new();
        stage.service.watch.to_bus = Door::to(vec![Target::Path(at)], true, on_the_session_bus);
        // It comes to the bus, and knows there who asks.
        let comes = |stage: &mut Stage, host| {
            let listener = listener.clone();
            let bus = std::thread::spawn(move || {
                let mut bus = lets_in(&listener, "this bus", host);
                bus.until(|m| m.member.as_deref().is_some_and(|member| member.starts_with("GetConnection")));
                bus
            });
            assert!(stage.service.go_to_the_bus() && stage.service.ours());
            assert_eq!(stage.service.watch.process_of(":1.42").map(|asks| asks.pid as u32), Some(std::process::id()));
            bus.join().unwrap()
        };
        let null = std::fs::File::open("/dev/null").unwrap();
        // Somebody hands over so many: whether that is answered, and whether the connection is still there.
        let hands_over = |stage: &mut Stage, bus: &mut Daemon, how_many: usize| {
            let header = Header { path: Some(OBJECT), member: Some("Ping"), sender: Some(":1.66"), ..Header::default() };
            played::sends_with(&bus.conn, &encode(CALL, 0, 7, &header, "", &[]), &vec![null.as_raw_fd(); how_many]);
            while let Ok(Some(heard)) = stage.service.watch.bus.next() {
                if let Heard::Call(m) = heard {
                    stage.service.call(&m);
                }
            }
            let mut answered = false;
            while let Ok(Some(m)) = bus.conn.next() {
                answered |= m.reply_serial == Some(7);
            }
            (answered, stage.service.watch.bus.gone().is_none())
        };
        // As many as anybody likes, for as long as they can be closed.
        let _apart = closing::played::apart();
        let mut bus = comes(&mut stage, ":1.1");
        assert!(bus.hands_over);
        for _ in 0..20 {
            assert_eq!(hands_over(&mut stage, &mut bus, 253), (true, true));
        }
        let held_up = closing::played::held_up();
        for _ in 0..4 {
            assert_eq!(hands_over(&mut stage, &mut bus, 15), (true, true));
        }
        assert_eq!(hands_over(&mut stage, &mut bus, 253), (true, false));
        assert!(bus.conn.next().is_err(), "the bus hears of it");

        // The next takes none, whatever has become of those. The one after it does again, but not while as many
        // still wait.
        drop(held_up);
        let bus = comes(&mut stage, ":1.2");
        assert!(!bus.hands_over);
        let ends = |stage: &mut Stage, bus: Daemon| {
            drop(bus);
            assert!(stage.service.watch.bus.next().is_err());
        };
        ends(&mut stage, bus);
        let bus = comes(&mut stage, ":1.3");
        assert!(bus.hands_over);
        let _held_up = closing::played::held_up();
        for _ in 0..100 {
            closing::later(null.try_clone().unwrap().into());
        }
        ends(&mut stage, bus);
        assert!(!comes(&mut stage, ":1.4").hands_over);
    }

    #[test]
    fn a_socket_with_somebody_on_it_who_hangs_up_is_come_back_to_when_something_happens_to_it() {
        let place = Place::new("hangs-up");
        std::fs::create_dir_all(&place.0).unwrap();
        let at = place.0.join("bus");
        let listener = started(Starting::new(&at), &at);
        let _portal = on_the_bus_at(&at);
        for _ in 0..3 {
            let mut came = 0;
            while let Some(stream) = comes(&listener, Duration::from_secs(1)) {
                came += 1;
                stream.shutdown(std::net::Shutdown::Both).unwrap();
            }
            assert_eq!(came, IN_A_ROW);
            // What happens beside it is nothing.
            std::fs::write(at.with_extension("other"), "").unwrap();
            assert!(comes(&listener, A_WHILE).is_none());
            touch(&at);
        }
    }

    #[test]
    fn the_notifications_name_goes_the_portals_way_also_where_no_link_is_answered() {
        for links in [true, false] {
            let place = Place::new(if links { "both-names" } else { "one-name" });
            std::fs::create_dir_all(&place.0).unwrap();
            let displays = Displays::of([Some(place.0.clone()), None], -1, Vec::new(), None);
            let (say, told) = channel();
            let (_portal, mut connect) = on_played_buses_for(links, Box::new(move |here| say.send(here).is_ok()), nowhere(), displays);
            let mut bus = connect("this bus", ":1.1");
            bus.environment = Some(vec!["HOME=/home/x".into()]);
            // Nothing before the first look, and then whatever that found. The bus is played meanwhile.
            let next = |bus: &mut Daemon, wanted: bool| {
                while told.try_recv() != Ok(wanted) {
                    bus.is_asked("");
                }
            };
            next(&mut bus, false);
            for _ in 0..2 {
                let at = place.0.join("wayland-3");
                let _listens = UnixListener::bind(&at).unwrap();
                next(&mut bus, true);
                assert!(!bus.has_it);
                std::fs::remove_file(&at).unwrap();
                next(&mut bus, false);
            }
            let of_the_portals = bus.asked.iter().filter(|asked| ["RequestName", "ReleaseName"].contains(&asked.as_str())).count();
            assert_eq!((of_the_portals, bus.has_it), if links { (5, true) } else { (0, false) });
        }
    }

    #[test]
    fn nobody_is_answered_before_it_is_looked_whether_a_desktop_is_open() {
        let place = Place::new("looks-first");
        let (watched, elsewhere) = (place.0.join("run"), place.0.join("elsewhere"));
        for folder in [&watched, &elsewhere] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let displays = Displays::of([Some(watched.clone()), None], -1, Vec::new(), None);
        let (mut portal, mut connect) = on_played_buses(nowhere(), displays);
        let mut bus = connect("this bus", ":1.1");
        bus.environment = Some(vec!["HOME=/home/x".into()]);
        bus.asked("RequestName");

        // A display server where the system tells of it: let go of at once, before anybody is asked anything,
        // and taken again as it goes.
        for _ in 0..3 {
            let listens = UnixListener::bind(watched.join("wayland-3")).unwrap();
            assert_eq!(bus.until(|m| m.kind == CALL).member.as_deref(), Some("ReleaseName"));
            std::fs::remove_file(watched.join("wayland-3")).unwrap();
            bus.asked("RequestName");
            drop(listens);
        }

        // (What happens in any folder that this program watches has a look begin again, another test's too: what was asked in the
        // first is answered all the same, and that is news, for which it looks once more.)
        bus.until_nothing_is_asked();
        // One of which nobody tells: it is named to the user manager. The next who calls hears that this host
        // is not here, after it is not; and the one after.
        let at = elsewhere.join("a-desktops");
        let _listens = UnixListener::bind(&at).unwrap();
        bus.environment = Some(vec![format!("WAYLAND_DISPLAY={}", at.display())]);
        std::thread::sleep(A_WHILE);
        assert!(bus.has_it && bus.conn.next().unwrap().is_none());
        for _ in 0..2 {
            let header = Header { path: Some(OBJECT), interface: Some(OPEN_URI), member: Some("OpenURI"), ..Header::default() };
            played::says(&bus.conn, ":1.42", CALL, header, "ssa{sv}", &link("https://one.example/", None));
            let answer = bus.until(|m| [RETURN, ERROR].contains(&m.kind));
            assert_eq!(answer.error.as_deref(), Some("org.freedesktop.DBus.Error.ServiceUnknown"));
            assert!(!bus.has_it);
        }
        assert!(portal.next().is_none());
    }

    #[test]
    fn a_call_that_comes_while_the_host_asks_something_for_another_is_answered_too() {
        let (_portal, mut connect) = on_played_buses(nowhere(), Displays::none());
        let mut bus = connect("this bus", ":1.1");
        bus.environment = Some(vec!["HOME=/home/x".into()]);
        bus.asked("RequestName");
        let calls = |bus: &Daemon, sender| {
            let header = Header { path: Some(OBJECT), interface: Some(PEER), member: Some("Ping"), ..Header::default() };
            played::says(&bus.conn, sender, CALL, header, "", &W::default());
        };
        // Each of the questions that a look puts to the bus. It waits for the answer as the second calls, and
        // after that nothing happens any more.
        for answered in 0..3 {
            calls(&bus, ":1.42");
            for _ in 0..answered {
                bus.until(|m| m.kind == CALL);
            }
            assert!(wait(&[bus.conn.stream.as_raw_fd()], libc::POLLIN, Some(Instant::now() + Duration::from_secs(20))));
            calls(&bus, ":1.43");
            for _ in 0..2 {
                bus.until(|m| m.kind == RETURN);
            }
        }
    }

    /// A system bus with logind on it, and these sessions: the way to it, and one for a signal of its.
    fn to_logind(sessions: &Arc<Mutex<Vec<Session>>>) -> (Door, Arc<Mutex<Option<Conn>>>) {
        let (sessions, last) = (sessions.clone(), Arc::new(Mutex::new(None)));
        let connected = last.clone();
        let connect = move |_, _: &dyn Fn(&UnixStream) -> bool| {
            let (ours, theirs) = played::pair();
            *connected.lock().unwrap() = Some(Conn::over(theirs.stream.try_clone()?));
            Daemon::on(theirs, "that bus", ":1.1").serves(&sessions);
            Ok(ours)
        };
        (Door::new(Box::new(connect), Vec::new(), false, on_the_system_bus), last)
    }

    #[test]
    fn a_portal_left_behind_has_the_name_no_longer_than_that_is_seen() {
        let place = Place::new("takes-it");
        std::fs::create_dir_all(place.0.join("x")).unwrap();
        let displays = Displays::of([Some(place.0.clone()), Some(place.0.join("x"))], -1, Vec::new(), None);
        let (to_system, _) = to_logind(&Arc::default());
        // A display that is no desktop's of this user's, and that this portal has all the same: the system had
        // it started for them.
        let mut server = Serving::at(&place.0.join("x/X7"), &[(crate::whose::KEY, "0123456789abcdef0123456789abcdef")]);
        let mut portals: Vec<_> = (0..2).map(|_| portal_with(THEIRS, &[("DISPLAY", ":7")])).collect();
        let (portal, mut connect) = on_played_buses(to_system, displays);
        let mut bus = connect("this bus", ":1.1");
        (bus.environment, bus.theirs) = (Some(vec!["DISPLAY=:7".into()]), Some((":1.77", portals[0].id())));
        // (However long it takes to come to that: where the folders are on a share it may be longer than a while.)
        bus.asked("Get");
        assert!(!bus.is_asked("RequestName") && bus.flags.is_empty());
        // The display goes, and it is behind.
        server.is_killed();
        bus.asked("RequestName");
        assert_eq!(bus.flags, [ALLOW_REPLACEMENT | REPLACE_EXISTING | DO_NOT_QUEUE]);
        bus.changes_hands(":1.77", ":1.1");

        // Another takes it from this host, which has seen no desktop: that one is not in anybody's way.
        (bus.has_it, bus.theirs) = (false, Some((":1.78", portals[1].id())));
        bus.changes_hands(":1.1", ":1.78");
        bus.asked("GetConnectionCredentials");
        assert!(!bus.is_asked("RequestName") && bus.asked.ends_with(&["GetConnectionCredentials".into()]), "{:?}", bus.asked);
        // Then there is one; and it goes, and leaves it behind.
        let mut desktop = Serving::at(&place.0.join("wayland-7"), &[]);
        assert!(!bus.is_asked("RequestName"));
        desktop.is_killed();
        bus.asked("RequestName");
        assert_eq!(bus.flags.len(), 2);

        // Somebody has it for a while. From nobody it is asked for with no thought of taking it from anybody.
        bus.changes_hands(":1.78", ":1.1");
        (bus.has_it, bus.theirs) = (false, None);
        bus.changes_hands(":1.1", ":1.79");
        bus.changes_hands(":1.79", "");
        bus.asked("RequestName");
        assert_eq!(bus.flags[2], ALLOW_REPLACEMENT | DO_NOT_QUEUE);
        drop((portal, bus));
        for portal in &mut portals {
            portal.kill().unwrap();
            portal.wait().unwrap();
        }
    }

    #[test]
    fn the_user_manager_is_not_waited_for_when_logind_says_that_there_is_a_desktop() {
        let sessions = Arc::<Mutex<Vec<Session>>>::default();
        let (to_system, system) = to_logind(&sessions);
        let (_portal, mut connect) = on_played_buses(to_system, Displays::none());
        let mut bus = connect("this bus", ":1.1");
        bus.environment = Some(Vec::new());
        bus.asked("RequestName");
        // It is asked something, and has much to do.
        bus.silent = true;
        let header = || Header { path: Some(MANAGER_PATH), interface: Some("org.freedesktop.systemd1.Manager"), member: Some("UnitNew"), ..Header::default() };
        played::says(&bus.conn, ":1.3", SIGNAL, header(), "s", &text(TARGET));
        bus.asked("ListUnitsByPatterns");
        // Just then somebody logs in.
        let since = Instant::now();
        sessions.lock().unwrap().push(Session { path: "/60".into(), leader: std::process::id() as i32, ..session("60", "user", "wayland", "active") });
        let header = Header { path: Some(LOGIND_PATH), interface: Some("org.freedesktop.login1.Manager"), member: Some("SessionNew"), ..Header::default() };
        played::says(system.lock().unwrap().as_ref().unwrap(), ":1.5", SIGNAL, header, "s", &text("60"));
        bus.asked("ReleaseName");
        assert!(since.elapsed() < PATIENCE / 4, "{:?}", since.elapsed());
    }

    #[test]
    fn on_another_bus_nobody_is_told_what_somebody_else_asked() {
        let (mut portal, mut connect) = on_played_buses(nowhere(), Displays::none());
        let mut bus = connect("this bus", ":1.1");
        bus.asked("RequestName");
        bus.link("https://one.example/");
        let first = next(&mut portal);
        drop(bus);
        let mut bus = connect("another", ":1.1");
        bus.asked("RequestName");
        // `:1.42` is somebody else here. The first thing they hear is of their own.
        portal.answer(first.id, true);
        let path = bus.link("https://two.example/");
        let second = next(&mut portal);
        portal.answer(second.id, false);
        assert_eq!(bus.response(), (path, 2));
    }

    /// Where nothing should fail, for once something does: here it is the way to the system bus.
    #[test]
    fn a_look_that_fails_cannot_tell_and_ends_nothing() {
        use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
        // How often it fails yet.
        let fails = Arc::new(AtomicU32::new(1));
        let left = fails.clone();
        let to_system = move |_, _: &dyn Fn(&UnixStream) -> bool| {
            let fails = left.try_update(SeqCst, SeqCst, |left| left.checked_sub(1)).is_ok();
            assert!(!fails, "made up, for this test");
            Err(io::ErrorKind::NotFound.into())
        };
        let (mut portal, mut connect) = on_played_buses(Door::new(Box::new(to_system), Vec::new(), false, |_, _| Ok(())), Displays::none());
        let mut bus = connect("this bus", ":1.1");
        // The first look, after the last of what the bus is asked to tell of, fails. The name is not asked
        // for, before it is looked at again.
        bus.until(|m| m.member.as_deref() == Some("AddMatch") && first_string(m) == SESSION_EVENTS[1]);
        while fails.load(SeqCst) > 0 {
            std::thread::sleep(Duration::from_millis(1));
        }
        let first = |bus: &mut Daemon, fail: bool, portal: &Portal| {
            fails.store(fail.into(), SeqCst);
            portal.look();
            bus.until(|m| ["RequestName", "ReleaseName"].contains(&m.member.as_deref().unwrap_or_default())).member.unwrap()
        };
        assert_eq!(first(&mut bus, false, &portal), "RequestName");
        // It has the name, and cannot tell: it is let go of. However often.
        for _ in 0..20 {
            assert_eq!(first(&mut bus, true, &portal), "ReleaseName");
            assert_eq!(first(&mut bus, false, &portal), "RequestName");
        }
        // And everybody is answered as ever.
        let path = bus.link("https://one.example/");
        let asked = next(&mut portal);
        portal.answer(asked.id, true);
        assert_eq!(bus.response(), (path, 0));
    }

    #[test]
    fn a_bus_that_stands_still_holds_the_hosts_end_up_no_longer_than_so() {
        let ends = |portal: Portal| {
            let began = Instant::now();
            drop(portal);
            began.elapsed()
        };
        // Not even let in, or with no answer to hello: there is nothing to be said to anybody.
        let place = Place::new("still");
        std::fs::create_dir_all(&place.0).unwrap();
        let at = place.0.join("bus");
        let listener = started(Starting::new(&at), &at);
        let portal = on_the_bus_at(&at);
        let _stream = comes(&listener, Duration::from_secs(20)).unwrap();
        assert!(ends(portal) < Duration::from_secs(1));
        let (portal, mut connect) = on_played_buses(nowhere(), Displays::none());
        let _bus = connect("this bus", ":1.1");
        std::thread::sleep(A_WHILE);
        assert!(ends(portal) < Duration::from_secs(1));
        // With the name, which is to be let go of.
        let (portal, mut connect) = on_played_buses(nowhere(), Displays::none());
        let mut bus = connect("this bus", ":1.1");
        bus.asked("RequestName");
        // Whatever else the host waits for at its end, it waits for that at the same time.
        let mut portal = portal;
        let (began, else_) = (Instant::now(), Duration::from_secs(2));
        portal.end();
        assert!(began.elapsed() < Duration::from_secs(1));
        std::thread::sleep(else_);
        ends(portal);
        let held = began.elapsed();
        assert!((LAST_WORDS..LAST_WORDS + else_).contains(&held), "{held:?}");
    }

    #[test]
    fn the_main_loop_has_one_link_at_a_time() {
        let (mut portal, mut connect) = on_played_buses(nowhere(), Displays::none());
        let mut bus = connect("this bus", ":1.1");
        bus.asked("RequestName");
        for _ in 0..EACH {
            bus.link("https://a.example/");
        }
        let mut taken = Vec::new();
        while taken.len() < 4 {
            // As often as the loop likes to ask.
            let asked = Instant::now();
            if portal.next().is_some() {
                taken.push((asked, Instant::now()));
            }
        }
        assert!(taken.windows(2).all(|two| two[1].1 - two[0].0 >= PACE), "{taken:?}");
    }

    #[test]
    fn a_long_number_is_read_in_its_writers_order() {
        let number: u64 = 0x0102_0304_0506_0708;
        for (big, bytes) in [(false, number.to_le_bytes()), (true, number.to_be_bytes())] {
            // Aligned to eight, whatever is before it.
            let mut b = vec![0; 8];
            b.extend(bytes);
            let mut r = R::new(&b, big);
            r.g().unwrap();
            assert_eq!(long(&mut r, big), Ok(number));
        }
        let mut w = W::default();
        w.u(0);
        put_long(&mut w, number);
        assert_eq!((w.b.len(), &w.b[8..]), (16, &number.to_le_bytes()[..]));
        assert!(long(&mut R::new(&[0; 7], false), false).is_err());
    }
}
