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
//! **A desktop's own portal is never kept from the name** ([`decide`]). Where one is logged in, its
//! portal has the file choosers, screen sharing and settings of every application there; it asks for
//! the name without replacing an owner, and gives up if there is one. So the name is this host's only
//! while this user has no desktop open here, by all three signs of one:
//!
//! * a session of theirs that logind calls x11, wayland or mir, and not closing;
//! * the user manager's `graphical-session.target`, running or being started;
//! * `DISPLAY` or `WAYLAND_DISPLAY` in the user manager's environment, which it gives what it starts.
//!
//! One of them appears: the name is let go of at once. The last goes: it is taken again. Somebody else
//! has it: it is theirs, and asked for when they let go of it. It is asked for so that it can be taken
//! from this host, and never so as to take it from another.
//!
//! **By events, with no clock** ([`SESSION_EVENTS`], [`SYSTEM_EVENTS`]): the buses tell when any of
//! this changes, and each such word is only a reason to look at all of it again, so none needs to be
//! understood. The thread sleeps between them. Two things tell nobody: a variable put into the user
//! manager's environment, and a session that begins to close. For the first, and for any event missed,
//! a call for something not answered here has it look again before the error is sent -- a desktop's
//! applications ask for its settings as they start. After the second something else always changes.
//! One question is no sign of a desktop and is only answered: PipeWire's ([`REALTIME`]).
//!
//! **What having the name costs**: a program that asks only whether somebody has it. PipeWire's do, each
//! as it starts: with nobody there they ask RTKit for a real-time thread for their sound, and with
//! somebody there they ask the portal, and only it. So on a computer where RTKit would give this user
//! one -- somebody logged in at its own text console; over ssh alone it gives none -- the sound of what
//! starts while this host has the name goes without. xdg-desktop-portal passes that question on to
//! RTKit; this does not, yet.
//!
//! **Not here**: files (`OpenFile` and `OpenDirectory`, by descriptor) and every other interface of the
//! portal's; Snap's own launcher (`io.snapcraft.Launcher`). `SPATIAND_PORTAL=off`, or
//! `SPATIAND_LINKS=here`, said to the host, and it never asks for the name. See `docs/remote.md`, "A
//! link opened on a host".
//!
//! The bus is spoken to on a thread of its own, with the tree's own D-Bus (`notifications`, "the
//! wire"). The main loop never waits for it, nor it for the main loop.

use std::collections::{HashMap, VecDeque};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use spatiand_host_open::var;

use crate::links::{line_of, said, scheme, Process};
use crate::notifications::{
    encode, machine_id, Conn, Header, Msg, ALLOW_REPLACEMENT, BUS, BUS_PATH, CALL, DO_NOT_QUEUE, ERROR, NO_REPLY_EXPECTED, R, RETURN, SIGNAL, W,
};

/// The portal's name on the session bus, its object, and what is answered there.
const NAME: &str = "org.freedesktop.portal.Desktop";
const OBJECT: &str = "/org/freedesktop/portal/desktop";
const OPEN_URI: &str = "org.freedesktop.portal.OpenURI";
const REQUEST: &str = "org.freedesktop.portal.Request";
/// The version of [`OPEN_URI`] with `OpenURI` in it and no more: 2 has `OpenFile`, 3 `OpenDirectory`.
const VERSION: u32 = 1;

/// What PipeWire's programs ask of whoever has the name: the host's own `pw-dump` once a second, while
/// an application here has sound (`route`).
const REALTIME: &str = "org.freedesktop.portal.Realtime";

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

/// What the session bus is asked to tell of: the name changing hands, the user manager coming and
/// going, and its target -- loaded, which is all that is said of one not known before, or changed.
const SESSION_EVENTS: [&str; 4] = [
    "type='signal',sender='org.freedesktop.DBus',member='NameOwnerChanged',arg0='org.freedesktop.portal.Desktop'",
    "type='signal',sender='org.freedesktop.DBus',member='NameOwnerChanged',arg0='org.freedesktop.systemd1'",
    "type='signal',sender='org.freedesktop.systemd1',member='UnitNew',arg0='graphical-session.target'",
    "type='signal',sender='org.freedesktop.systemd1',member='PropertiesChanged',path='/org/freedesktop/systemd1/unit/graphical_2dsession_2etarget'",
];

/// And the system bus: logind coming and going, a session of anybody's beginning, ending or changing
/// (one that began on a terminal may become a desktop's).
const SYSTEM_EVENTS: [&str; 4] = [
    "type='signal',sender='org.freedesktop.DBus',member='NameOwnerChanged',arg0='org.freedesktop.login1'",
    "type='signal',sender='org.freedesktop.login1',member='SessionNew'",
    "type='signal',sender='org.freedesktop.login1',member='SessionRemoved'",
    "type='signal',sender='org.freedesktop.login1',member='PropertiesChanged',path_namespace='/org/freedesktop/login1/session'",
];

/// How long logind and the user manager are waited for in one look: they answer in a millisecond.
const PATIENCE: Duration = Duration::from_secs(2);

/// How often at most a call for something not answered here has the thread look again.
const LOOK_AGAIN: Duration = Duration::from_secs(1);

/// A message's flag: its receiver is not to be started for it.
const NO_AUTO_START: u8 = 2;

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
}

/// What says that this user has a desktop open on this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Sign {
    /// logind has a session of theirs with a display: its number, and what kind.
    Session(String, String),
    /// The user manager's [`TARGET`] runs, or is being started.
    Target,
    /// The user manager gives what it starts a display: the variable's name.
    Display(&'static str),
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
}

impl std::fmt::Display for Why {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Why::Off(variable) => write!(f, "{variable} is set for this host"),
            Why::Someone(who) => write!(f, "{who} has {NAME}"),
            Why::Login(Sign::Session(id, kind)) => write!(f, "a desktop is logged in here (logind's session {id}, {kind})"),
            Why::Login(Sign::Target) => write!(f, "a desktop is logged in here ({TARGET})"),
            Why::Login(Sign::Display(variable)) => write!(f, "a desktop is logged in here ({variable} in the user manager's environment)"),
            Why::CannotTell => write!(f, "this computer has a desktop portal of its own, and nothing here says whether a desktop is logged in"),
            Why::Refused(error) => write!(f, "the session bus did not give this host the name ({error})"),
        }
    }
}

/// **Whose the name should be.** One rule for taking it, leaving it, letting go of it and taking it
/// again; see the top of this file.
fn decide(look: &Look) -> Stance {
    let why = match (&look.owner, &look.login) {
        (Owner::Other(who), _) => return Stance::Leave(Why::Someone(who.clone())),
        (_, Login::Seen(sign)) => Why::Login(sign.clone()),
        // Nobody to say whether there is a desktop: then only where there is no portal of the
        // computer's own that this could be in the way of.
        (_, Login::Unknown) if look.startable => Why::CannotTell,
        (Owner::Us, _) => return Stance::Keep,
        (Owner::Nobody, _) => return Stance::Take,
    };
    match look.owner {
        Owner::Us => Stance::Release(why),
        _ => Stance::Leave(why),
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
    /// There is none here.
    Absent,
    /// There is, and it gave no answer to go by.
    Silent,
}

/// A login session of this user's, as logind describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Session {
    id: String,
    /// `user`, `greeter`, `manager`...
    class: String,
    /// `x11`, `wayland`, `mir`, `tty`...
    kind: String,
    /// `active`, `online`, `closing`...
    state: String,
}

/// What the user manager says.
#[derive(Debug, Default, PartialEq, Eq)]
struct Manager {
    /// Whether [`TARGET`] runs or is being started.
    target: bool,
    /// The environment it gives what it starts, each `NAME=value`.
    environment: Vec<String>,
}

/// Whether a desktop is open here, from what the two of them said.
fn login(sessions: &Told<Vec<Session>>, manager: &Told<Manager>) -> Login {
    if let Told::Yes(sessions) = sessions {
        let desktop = |s: &&Session| s.class.starts_with("user") && ["x11", "wayland", "mir"].contains(&s.kind.as_str()) && s.state != "closing";
        if let Some(s) = sessions.iter().find(desktop) {
            return Login::Seen(Sign::Session(s.id.clone(), s.kind.clone()));
        }
    }
    if let Told::Yes(manager) = manager {
        if manager.target {
            return Login::Seen(Sign::Target);
        }
        for name in ["WAYLAND_DISPLAY", "DISPLAY"] {
            let is_set = |entry: &String| entry.split_once('=').is_some_and(|(key, value)| key == name && !value.is_empty());
            if manager.environment.iter().any(is_set) {
                return Login::Seen(Sign::Display(name));
            }
        }
    }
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
    let end = r.p + length;
    while r.p < end {
        r.align(element_alignment)?;
        one(r)?;
    }
    Ok(())
}

/// The reader for a message's body, where it holds what was asked for.
fn holding<'a>(m: &'a Msg, signature: &str) -> Result<R<'a>, String> {
    if m.signature == signature {
        Ok(R::new(&m.body, m.big))
    } else {
        Err(format!("{:?} where {signature:?} was expected", m.signature))
    }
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

/// The strings among `a{sv}`, by name -- an object's properties, a call's options. What is not a
/// string is stepped over.
fn strings(r: &mut R) -> Result<HashMap<String, String>, String> {
    let mut found = HashMap::new();
    each(r, 8, |r| {
        let key = r.s()?;
        let kind = r.g()?;
        if kind == "s" {
            found.insert(key, r.s()?);
        } else {
            r.skip(kind.as_bytes())?;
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

// --- a bus, spoken to from this thread alone ---

/// A question with no answer to go by.
#[derive(Debug)]
enum Failed {
    /// Refused, or answered with nonsense: the error's name, or what was wrong.
    Refused(String),
    /// Not in time. The answer is an event when it comes ([`Bus::was_late`]).
    Late,
    /// The connection has gone.
    Gone(io::Error),
}

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failed::Refused(error) => f.write_str(error),
            Failed::Late => f.write_str("no answer"),
            Failed::Gone(error) => write!(f, "{error}"),
        }
    }
}

impl From<String> for Failed {
    fn from(nonsense: String) -> Failed {
        Failed::Refused(nonsense)
    }
}

impl<T> From<Result<T, Failed>> for Told<T> {
    fn from(asked: Result<T, Failed>) -> Told<T> {
        match asked {
            Ok(told) => Told::Yes(told),
            Err(Failed::Refused(error)) if NOBODY.contains(&error.as_str()) => Told::Absent,
            Err(_) => Told::Silent,
        }
    }
}

/// Sleep until one of these has something -- to read, or for `POLLOUT` room to write, or its end --
/// or `until` has passed; `None` is for as long as it takes. Whether one has.
fn wait(fds: &[RawFd], events: libc::c_short, until: Option<Instant>) -> bool {
    loop {
        let mut set: Vec<libc::pollfd> = fds.iter().map(|&fd| libc::pollfd { fd, events, revents: 0 }).collect();
        let patience = match until.map(|until| until.saturating_duration_since(Instant::now())) {
            None => -1,
            Some(Duration::ZERO) => 0,
            Some(left) => left.as_millis().saturating_add(1).min(i32::MAX as u128) as libc::c_int,
        };
        // SAFETY: `set` is this many descriptors, each open for as long as its owner, who calls this.
        let ready = unsafe { libc::poll(set.as_mut_ptr(), set.len() as libc::nfds_t, patience) };
        if ready >= 0 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return ready > 0;
        }
    }
}

/// A call's receiver: who, which object, which interface.
#[derive(Clone, Copy)]
struct To<'a>(&'a str, &'a str, &'a str);

/// The bus itself.
const THE_BUS: To<'static> = To(BUS, BUS_PATH, BUS);

struct Bus {
    conn: Conn,
    serial: u32,
    /// This connection's own name.
    me: String,
    /// What arrived while an answer was waited for, in order.
    kept: VecDeque<Msg>,
    /// The questions given up on, whose answers may still come.
    late: Vec<u32>,
}

impl Bus {
    /// Say hello, and ask to be told of these.
    fn open(conn: Conn, events: &[&str]) -> Result<Bus, Failed> {
        // Read for as much as is there, and waited for only in `wait`.
        conn.stream.set_nonblocking(true).map_err(Failed::Gone)?;
        let mut bus = Bus { conn, serial: 0, me: String::new(), kept: VecDeque::new(), late: Vec::new() };
        let hello = bus.ask(THE_BUS, "Hello", "", W::default(), None)?;
        bus.me = holding(&hello, "s")?.s()?;
        for rule in events {
            bus.ask(THE_BUS, "AddMatch", "s", text(rule), None)?;
        }
        Ok(bus)
    }

    fn next_serial(&mut self) -> u32 {
        self.serial = self.serial.wrapping_add(1).max(1);
        self.serial
    }

    fn write(&mut self, message: &[u8]) -> io::Result<()> {
        let mut left = message;
        while !left.is_empty() {
            match (&self.conn.stream).write(left) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => left = &left[n..],
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    wait(&[self.conn.stream.as_raw_fd()], libc::POLLOUT, None);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// Send what is no question: an answer, or a signal. One that cannot be sent is a connection
    /// that has gone, which reading from it says next.
    fn tell(&mut self, kind: u8, header: &Header, signature: &str, body: &W) {
        let serial = self.next_serial();
        let _ = self.write(&encode(kind, NO_REPLY_EXPECTED, serial, header, signature, &body.b));
    }

    /// Ask, and wait for the answer: until `until`, or for the bus itself, without which there is
    /// nothing to do here at all, for as long as it takes. What else arrives meanwhile is kept.
    fn ask(&mut self, to: To, member: &str, signature: &str, body: W, until: Option<Instant>) -> Result<Msg, Failed> {
        let serial = self.next_serial();
        let To(destination, path, interface) = to;
        let header = Header { path: Some(path), interface: Some(interface), member: Some(member), destination: Some(destination), ..Header::default() };
        self.write(&encode(CALL, NO_AUTO_START, serial, &header, signature, &body.b)).map_err(Failed::Gone)?;
        loop {
            while let Some(m) = self.conn.next().map_err(Failed::Gone)? {
                if m.reply_serial != Some(serial) {
                    self.kept.push_back(m);
                } else if m.kind == ERROR {
                    return Err(Failed::Refused(m.error.unwrap_or_default()));
                } else {
                    return Ok(m);
                }
            }
            if !wait(&[self.conn.stream.as_raw_fd()], libc::POLLIN, until) {
                self.late.push(serial);
                return Err(Failed::Late);
            }
        }
    }

    /// The next message, if one is here. Never waits.
    fn read(&mut self) -> io::Result<Option<Msg>> {
        match self.kept.pop_front() {
            Some(m) => Ok(Some(m)),
            None => self.conn.next(),
        }
    }

    /// Whether this is the answer to a question given up on: whoever it was asked of can say now.
    fn was_late(&mut self, m: &Msg) -> bool {
        let before = self.late.len();
        self.late.retain(|serial| m.reply_serial != Some(*serial));
        self.late.len() != before
    }
}

/// One string, as a message's body.
fn text(value: &str) -> W {
    let mut w = W::default();
    w.s(value);
    w
}

// --- looking ---

/// Both buses, and what is asked of them.
struct Watch {
    bus: Bus,
    /// The system bus, while there is one.
    system: Option<Bus>,
    /// Whether there ever was: one that has gone cannot say that nobody is logged in.
    had_system: bool,
    /// Whether the user manager was asked to tell of its units, which it does only then.
    tells_of_units: bool,
}

impl Watch {
    fn open() -> Result<Watch, Failed> {
        let bus = Bus::open(Conn::open().map_err(Failed::Gone)?, &SESSION_EVENTS)?;
        Ok(Watch { bus, system: None, had_system: false, tells_of_units: false })
    }

    /// Everything that decides whose the name should be, asked for again.
    fn look(&mut self) -> Look {
        let until = Some(Instant::now() + PATIENCE);
        let owner = self.owner();
        let sessions = self.sessions(until);
        let manager = self.manager(until).into();
        let login = login(&sessions, &manager);
        // Asked only where it decides.
        let startable = login == Login::Unknown && self.startable();
        Look { owner, login, startable }
    }

    fn owner(&mut self) -> Owner {
        let Ok(owner) = self.bus.ask(THE_BUS, "GetNameOwner", "s", text(NAME), None) else { return Owner::Nobody };
        match holding(&owner, "s").and_then(|mut r| r.s()) {
            Ok(owner) if owner == self.bus.me => Owner::Us,
            Ok(owner) => Owner::Other(match self.process_of(&owner) {
                Some(pid) => format!("{} (process {pid})", program(pid)),
                None => "another program".into(),
            }),
            Err(_) => Owner::Other("another program".into()),
        }
    }

    /// The process a connection is.
    fn process_of(&mut self, connection: &str) -> Option<i32> {
        let m = self.bus.ask(THE_BUS, "GetConnectionUnixProcessID", "s", text(connection), None).ok()?;
        holding(&m, "u").and_then(|mut r| r.u32()).ok().map(|pid| pid as i32)
    }

    /// The bus has something it could start for the name.
    fn startable(&mut self) -> bool {
        let names = self.bus.ask(THE_BUS, "ListActivatableNames", "", W::default(), None);
        // Where even that cannot be told, as if it had.
        names.map_err(|_| ()).and_then(|m| list(&m).map_err(|_| ())).map_or(true, |names| names.iter().any(|n| n == NAME))
    }

    fn sessions(&mut self, until: Option<Instant>) -> Told<Vec<Session>> {
        if self.system.is_none() {
            let nobody = if self.had_system { Told::Silent } else { Told::Absent };
            let Ok(conn) = Conn::system() else { return nobody };
            let Ok(bus) = Bus::open(conn, &SYSTEM_EVENTS) else { return Told::Silent };
            self.system = Some(bus);
            self.had_system = true;
        }
        self.system.as_mut().map_or(Told::Absent, |bus| logind_sessions(bus, until).into())
    }

    fn manager(&mut self, until: Option<Instant>) -> Result<Manager, Failed> {
        let to = To(MANAGER, MANAGER_PATH, "org.freedesktop.systemd1.Manager");
        if !self.tells_of_units {
            match self.bus.ask(to, "Subscribe", "", W::default(), until) {
                Ok(_) => {}
                Err(Failed::Refused(error)) if error == "org.freedesktop.systemd1.AlreadySubscribed" => {}
                Err(failed) => return Err(failed),
            }
            self.tells_of_units = true;
        }
        // Only the units it has loaded: asked for by name, one that is not would be loaded, which is
        // an event, for which this would look again.
        let mut patterns = W::default();
        patterns.array(4, |_| {});
        patterns.array(4, |w| w.s(TARGET));
        let target = running(&self.bus.ask(to, "ListUnitsByPatterns", "asas", patterns, until)?)?;
        let mut property = text(to.2);
        property.s("Environment");
        let environment = list(&self.bus.ask(To(MANAGER, MANAGER_PATH, PROPERTIES), "Get", "ss", property, until)?)?;
        Ok(Manager { target, environment })
    }
}

/// This user's sessions, asked of logind.
fn logind_sessions(bus: &mut Bus, until: Option<Instant>) -> Result<Vec<Session>, Failed> {
    // SAFETY: getuid cannot fail and touches no memory.
    let uid = unsafe { libc::getuid() };
    let all = bus.ask(To(LOGIND, LOGIND_PATH, "org.freedesktop.login1.Manager"), "ListSessions", "", W::default(), until)?;
    let mut sessions = Vec::new();
    for (id, path) in sessions_of(&all, uid)? {
        let described = match bus.ask(To(LOGIND, &path, PROPERTIES), "GetAll", "s", text("org.freedesktop.login1.Session"), until) {
            Ok(m) => strings(&mut holding(&m, "a{sv}")?)?,
            // It has ended since.
            Err(Failed::Refused(error)) if ["org.freedesktop.DBus.Error.UnknownObject", "org.freedesktop.login1.NoSuchSession"].contains(&error.as_str()) => continue,
            Err(failed) => return Err(failed),
        };
        let get = |key: &str| described.get(key).cloned().unwrap_or_default();
        sessions.push(Session { id, class: get("Class"), kind: get("Type"), state: get("State") });
    }
    Ok(sessions)
}

/// What a process is called: the file its command line begins with.
fn program(pid: i32) -> String {
    let line = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    let first = line.split(|b| *b == 0).next().unwrap_or_default();
    let name = String::from_utf8_lossy(first.rsplit(|b| *b == b'/').next().unwrap_or_default()).into_owned();
    if name.is_empty() { "a program".into() } else { name }
}

// --- answering ---

/// A link asked for through the portal, for the main loop to see to.
pub struct Asked {
    pub id: u64,
    pub url: String,
    /// The process that asked and those it descends from (`links::line_of`), as they were when it
    /// did: it may have gone since.
    pub line: Vec<Process>,
}

/// A request whose `Response` is owed.
struct Request {
    id: u64,
    sender: String,
}

/// An answer to a call: its signature and body, or an error's name and text.
type Answer = Result<(&'static str, W), (&'static str, String)>;

const INVALID_ARGS: &str = "org.freedesktop.DBus.Error.InvalidArgs";
const UNKNOWN_METHOD: &str = "org.freedesktop.DBus.Error.UnknownMethod";

struct Service {
    watch: Watch,
    /// Whether the name is this host's.
    ours: bool,
    /// Something has changed: look at it all again before sleeping.
    again: bool,
    looked: Instant,
    /// What the log was last told: `None`, that this host answers.
    said: Option<Option<Why>>,
    /// The requests open, by their object's path.
    requests: HashMap<String, Request>,
    next: u64,
    /// Requests already answered whose `Response` waits for the call's own reply to go first.
    answered: Vec<(u64, bool)>,
    asked: Sender<Asked>,
    answers: Receiver<(u64, bool)>,
    /// A byte comes for each answer, and the end when the host is done with this.
    wake: UnixStream,
}

impl Service {
    /// Until the host is done with this, or the session bus has gone: then why.
    fn run(&mut self) -> Option<io::Error> {
        loop {
            while let Ok((id, opened)) = self.answers.try_recv() {
                self.respond(id, opened);
            }
            match self.watch.bus.read() {
                Ok(Some(m)) => {
                    self.heard(m);
                    continue;
                }
                Ok(None) => {}
                Err(gone) => return Some(gone),
            }
            if let Some(system) = &mut self.watch.system {
                match system.read() {
                    Ok(Some(m)) => {
                        let ours = m.interface.as_deref() == Some(BUS) && m.member.as_deref() == Some("NameAcquired");
                        self.again |= (m.kind == SIGNAL && !ours) || system.was_late(&m);
                        continue;
                    }
                    Ok(None) => {}
                    Err(_) => {
                        self.watch.system = None;
                        self.again = true;
                    }
                }
            }
            // All that has arrived is in: one look for the lot.
            if std::mem::take(&mut self.again) {
                self.look();
                continue;
            }
            let mut fds = vec![self.watch.bus.conn.stream.as_raw_fd(), self.wake.as_raw_fd()];
            fds.extend(self.watch.system.as_ref().map(|system| system.conn.stream.as_raw_fd()));
            wait(&fds, libc::POLLIN, None);
            match self.wake.read(&mut [0; 64]) {
                Ok(0) => return None,
                Ok(_) => {}
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => {}
                Err(_) => return None,
            }
        }
    }

    /// Look at it all again, and do what follows.
    fn look(&mut self) {
        self.looked = Instant::now();
        let look = self.watch.look();
        self.ours = look.owner == Owner::Us;
        let why = match decide(&look) {
            Stance::Keep => None,
            Stance::Take => match self.take() {
                Ok(true) => None,
                // Somebody was quicker, which the bus says next.
                Ok(false) | Err(Failed::Gone(_)) => return,
                Err(failed) => Some(Why::Refused(failed.to_string())),
            },
            Stance::Release(why) => {
                self.release();
                Some(why)
            }
            Stance::Leave(why) => Some(why),
        };
        if self.said.as_ref() != Some(&why) {
            match &why {
                None => log::info!("portal: links asked of the desktop portal here are answered by this host"),
                Some(why) => log::info!("portal: links asked of the desktop portal here are not answered by this host: {why}"),
            }
            self.said = Some(why);
        }
    }

    /// Ask for the name: a desktop's portal may take it from this host, and this takes it from
    /// nobody. Whether it is this host's now.
    fn take(&mut self) -> Result<bool, Failed> {
        let mut w = text(NAME);
        w.u(ALLOW_REPLACEMENT | DO_NOT_QUEUE);
        let answer = self.watch.bus.ask(THE_BUS, "RequestName", "su", w, None)?;
        // 1: it is; 4: it was already.
        self.ours = matches!(holding(&answer, "u")?.u32()?, 1 | 4);
        Ok(self.ours)
    }

    fn release(&mut self) {
        // While the name is still this host's: GIO does not hear a `Response` from one that no
        // longer has it, and whoever waited for it would wait for good.
        for id in self.requests.values().map(|r| r.id).collect::<Vec<_>>() {
            self.respond(id, false);
        }
        let _ = self.watch.bus.ask(THE_BUS, "ReleaseName", "s", text(NAME), None);
        self.ours = false;
    }

    /// A message on the session bus.
    fn heard(&mut self, m: Msg) {
        match (m.kind, m.interface.as_deref(), m.member.as_deref()) {
            (CALL, ..) => self.call(&m),
            (SIGNAL, Some(BUS), Some("NameAcquired")) => {}
            // Taken from this host: it stops answering, and looks who has it. (Letting go of the name
            // is told the same way, and is no news.)
            (SIGNAL, Some(BUS), Some("NameLost")) => self.again |= std::mem::take(&mut self.ours),
            (SIGNAL, Some(BUS), Some("NameOwnerChanged")) => {
                let mut r = R::new(&m.body, m.big);
                let (Ok(name), Ok(was), Ok(is)) = (r.s(), r.s(), r.s()) else { return };
                if name == MANAGER {
                    self.watch.tells_of_units = false;
                }
                // This host's own coming and going is no news.
                self.again |= was != self.watch.bus.me && is != self.watch.bus.me;
            }
            (SIGNAL, ..) => self.again = true,
            _ => self.again |= self.watch.bus.was_late(&m),
        }
    }

    fn call(&mut self, m: &Msg) {
        let answer = match self.ours {
            true => self.answer(m),
            // On its way here as the name was let go of, or sent to this connection by its own name.
            false => Err(("org.freedesktop.DBus.Error.ServiceUnknown", format!("{NAME} is not here any more"))),
        };
        // **The net under a missed event**: somebody wants what a desktop's portal does. If there is
        // a desktop after all the name is let go of before they hear, so that asked again they get it.
        if answer.is_err() && self.ours && about(m) != REALTIME && self.looked.elapsed() >= LOOK_AGAIN {
            self.look();
        }
        if m.flags & NO_REPLY_EXPECTED == 0 {
            let mut header = Header { reply_serial: Some(m.serial), destination: m.sender.as_deref(), ..Header::default() };
            match answer {
                Ok((signature, body)) => self.watch.bus.tell(RETURN, &header, signature, &body),
                Err((name, why)) => {
                    header.error = Some(name);
                    self.watch.bus.tell(ERROR, &header, "s", &text(&why));
                }
            }
        }
        for (id, opened) in std::mem::take(&mut self.answered) {
            self.respond(id, opened);
        }
    }

    /// What a call is answered with. Where this and the portal of a desktop both have an answer it is
    /// the same, down to the name of the error: applications know that one.
    fn answer(&mut self, m: &Msg) -> Answer {
        let path = m.path.as_deref().unwrap_or("/");
        let member = m.member.as_deref().unwrap_or_default();
        let sender = m.sender.as_deref().unwrap_or_default();
        // A call may leave its interface out.
        let of = |interface: &str| m.interface.as_deref().is_none_or(|i| i == interface);
        let request = self.requests.get(path);
        let here = path == OBJECT || request.is_some();
        match member {
            "OpenURI" if path == OBJECT && of(OPEN_URI) => self.open_uri(m, sender),
            "Close" if request.is_some() && of(REQUEST) => {
                if request.is_some_and(|r| r.sender != sender) {
                    return Err(("org.freedesktop.DBus.Error.AccessDenied", "Portal operation not allowed: Unmatched caller".into()));
                }
                // No `Response` follows. The link is opened all the same, if it was not already.
                self.requests.remove(path);
                Ok(("", W::default()))
            }
            "Get" | "GetAll" | "Set" if here && of(PROPERTIES) => property(m, member, path == OBJECT),
            "Introspect" if of(INTROSPECTABLE) => match described(path, request.is_some()) {
                Some(xml) => Ok(("s", text(&xml))),
                None => Err((UNKNOWN_METHOD, format!("There is no object at {path}"))),
            },
            "Ping" if of(PEER) => Ok(("", W::default())),
            "GetMachineId" if of(PEER) => Ok(("s", text(&machine_id()))),
            _ if here => Err((UNKNOWN_METHOD, format!("{} at {path} has no method {member:?} here", m.interface.as_deref().unwrap_or("The object")))),
            _ => Err((UNKNOWN_METHOD, format!("There is no object at {path}"))),
        }
    }

    /// `OpenURI(parent_window, uri, options)`: answered with the request's object, and the link handed
    /// to the main loop, whose answer is the request's `Response`.
    fn open_uri(&mut self, m: &Msg, sender: &str) -> Answer {
        let read = || -> Result<(String, Option<String>), String> {
            let mut r = holding(m, "ssa{sv}")?;
            r.skip(b"s")?;
            Ok((r.s()?, strings(&mut r)?.remove("handle_token")))
        };
        let (url, token) = read().map_err(|e| (INVALID_ARGS, format!("OpenURI takes (ssa{{sv}}): {e}")))?;
        let Some(handle) = handle(sender, token.as_deref(), |path| self.requests.contains_key(path)) else {
            return Err(("org.freedesktop.portal.Error.InvalidArgument", format!("Invalid token: {}", token.unwrap_or_default())));
        };
        self.next += 1;
        let id = self.next;
        self.requests.insert(handle.clone(), Request { id, sender: sender.into() });
        let mut body = W::default();
        body.s(&handle);
        if opens(&url) {
            // Who asks, before they hear: a script's `gdbus call` is gone with its reply, and its
            // parents with it.
            let line = self.watch.process_of(sender).map(line_of).unwrap_or_default();
            if self.asked.send(Asked { id, url, line }).is_err() {
                self.answered.push((id, false));
            }
        } else {
            log::info!("portal: {} is not for OpenURI to open", said(&url));
            self.answered.push((id, false));
        }
        Ok(("o", body))
    }

    /// The end of a request: whether its link was opened, said to whoever asked and nobody else.
    fn respond(&mut self, id: u64, opened: bool) {
        let Some(path) = self.requests.iter().find(|(_, r)| r.id == id).map(|(path, _)| path.clone()) else { return };
        let Some(request) = self.requests.remove(&path) else { return };
        let header = Header { path: Some(&path), interface: Some(REQUEST), member: Some("Response"), destination: Some(&request.sender), ..Header::default() };
        let mut body = W::default();
        // 0, done; 2, ended some other way. (1 is a person who said no, and nobody was asked.)
        body.u(if opened { 0 } else { 2 });
        body.array(8, |_| {});
        self.watch.bus.tell(SIGNAL, &header, "ua{sv}", &body);
    }
}

/// The interface a call is about: its own, or the one whose properties it asks for.
fn about(m: &Msg) -> String {
    match m.interface.as_deref() {
        Some(PROPERTIES) => R::new(&m.body, m.big).s().unwrap_or_default(),
        interface => interface.unwrap_or_default().into(),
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

/// `org.freedesktop.DBus.Properties` on the portal's object, or on a request, which has none.
fn property(m: &Msg, member: &str, portal: bool) -> Answer {
    let mut r = R::new(&m.body, m.big);
    let expected = match member {
        "Get" => "ss",
        "GetAll" => "s",
        _ => "ssv",
    };
    let (Ok(interface), true) = (r.s(), m.signature == expected) else {
        return Err((INVALID_ARGS, format!("{member} takes ({expected})")));
    };
    // `None`: all of them.
    let name = if member == "GetAll" { None } else { r.s().ok() };
    let version = |w: &mut W| {
        w.g("u");
        w.u(VERSION);
    };
    let mut body = W::default();
    match (portal && interface == OPEN_URI, name.as_deref()) {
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
        (true, Some("version")) => Err(("org.freedesktop.DBus.Error.PropertyReadOnly", "version can only be read".into())),
        (_, None) if [REQUEST, PROPERTIES, INTROSPECTABLE, PEER].contains(&interface.as_str()) => {
            body.array(8, |_| {});
            Ok(("a{sv}", body))
        }
        (_, None) => Err((INVALID_ARGS, format!("No such interface {interface:?}"))),
        (_, Some(name)) => Err((INVALID_ARGS, format!("No such property {name:?} of {interface:?}"))),
    }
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

/// The portal, as the main loop has it. Dropped, its thread answers whoever still waits, lets go of
/// the name and ends.
pub struct Portal {
    asked: Receiver<Asked>,
    answers: Sender<(u64, bool)>,
    wake: UnixStream,
}

impl Portal {
    /// Answer the portal here whenever no desktop does, from a thread of its own. `None`, said once,
    /// where this host is told not to.
    pub fn start() -> Option<Portal> {
        if let Some(variable) = off(&from_environment) {
            log::info!("portal: links asked of the desktop portal here are not answered by this host: {}", Why::Off(variable));
            return None;
        }
        let (asked, inbox) = channel();
        let (outbox, answers) = channel();
        let (wake, woken) = UnixStream::pair().ok()?;
        wake.set_nonblocking(true).ok()?;
        woken.set_nonblocking(true).ok()?;
        let serve = move || {
            let watch = match Watch::open() {
                Ok(watch) => watch,
                Err(e) => {
                    log::info!("portal: there is no session bus here for an application to ask on ({e})");
                    return;
                }
            };
            let mut service = Service {
                watch,
                ours: false,
                again: true,
                looked: Instant::now(),
                said: None,
                requests: HashMap::new(),
                next: 0,
                answered: Vec::new(),
                asked,
                answers,
                wake: woken,
            };
            match service.run() {
                Some(why) => log::warn!("portal: the session bus has gone ({why}); this host answers no desktop portal until it is started again"),
                None if service.ours => service.release(),
                None => {}
            }
        };
        match std::thread::Builder::new().name("portal".into()).spawn(serve) {
            Ok(_) => Some(Portal { asked: inbox, answers: outbox, wake }),
            Err(e) => {
                log::warn!("portal: could not be started ({e})");
                None
            }
        }
    }

    /// The links asked for since the last look. Never waits.
    pub fn poll(&self) -> Vec<Asked> {
        self.asked.try_iter().collect()
    }

    /// Whether the link asked for as `id` was opened, on the device or here.
    pub fn answer(&self, id: u64, opened: bool) {
        if self.answers.send((id, opened)).is_ok() {
            // Full of bytes not yet read, it wakes for those.
            let _ = (&self.wake).write(&[1]);
        }
    }
}

/// For `--check`: whether a host here answers the portal, or would, and why not. Nothing is taken, and
/// nothing asked of the name itself, for which the bus might start a portal.
pub fn check() -> Result<(), String> {
    if let Some(variable) = off(&from_environment) {
        return Err(Why::Off(variable).to_string());
    }
    let look = Watch::open().map_err(|e| format!("there is no session bus here ({e})"))?.look();
    if matches!(&look.owner, Owner::Other(who) if who.starts_with("spatiand-host (")) {
        return Ok(());
    }
    match decide(&look) {
        Stance::Take | Stance::Keep => Ok(()),
        Stance::Release(why) | Stance::Leave(why) => Err(why.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            for sign in [session(), Sign::Target, Sign::Display("DISPLAY"), Sign::Display("WAYLAND_DISPLAY")] {
                assert_eq!(decide(&look(Owner::Us, Login::Seen(sign.clone()), startable)), Stance::Release(Why::Login(sign.clone())));
                assert_eq!(decide(&look(Owner::Nobody, Login::Seen(sign.clone()), startable)), Stance::Leave(Why::Login(sign)));
            }
            // Somebody has it: theirs, whatever else is so.
            for login in [Login::None, Login::Unknown, Login::Seen(session())] {
                assert_eq!(decide(&look(other(), login, startable)), Stance::Leave(Why::Someone("xdg-desktop-portal (process 7)".into())));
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
        Session { id: id.into(), class: class.into(), kind: kind.into(), state: state.into() }
    }

    fn manager(target: bool, environment: &[&str]) -> Told<Manager> {
        Told::Yes(Manager { target, environment: environment.iter().map(|e| e.to_string()).collect() })
    }

    #[test]
    fn a_desktop_is_seen_by_any_of_its_three_signs() {
        let quiet = || manager(false, &["HOME=/home/x", "PATH=/usr/bin", "DISPLAY=", "NOT_DISPLAY=:0"]);
        // As deepmagpie was on 2026-12-22: logins over ssh, the user manager's own, none with a display.
        let ssh = || vec![session("7", "user", "tty", "closing"), session("52", "user", "tty", "active"), session("2", "manager", "unspecified", "active")];
        assert_eq!(login(&Told::Yes(ssh()), &quiet()), Login::None);
        // logind's session: the user's own class, a display, and not on its way out.
        for (kind, class) in [("x11", "user"), ("wayland", "user"), ("mir", "user"), ("wayland", "user-early")] {
            for state in ["active", "online", "opening"] {
                let mut with = ssh();
                with.push(session("60", class, kind, state));
                assert_eq!(login(&Told::Yes(with), &quiet()), Login::Seen(Sign::Session("60".into(), kind.into())), "{kind} {class} {state}");
            }
        }
        for not in [session("60", "user", "wayland", "closing"), session("c1", "greeter", "wayland", "active"), session("9", "manager", "x11", "active"), session("61", "user", "web", "active")] {
            assert_eq!(login(&Told::Yes(vec![not.clone()]), &quiet()), Login::None, "{not:?}");
        }
        // The user manager's two.
        assert_eq!(login(&Told::Yes(ssh()), &manager(true, &[])), Login::Seen(Sign::Target));
        assert_eq!(login(&Told::Yes(ssh()), &manager(false, &["DISPLAY=:0"])), Login::Seen(Sign::Display("DISPLAY")));
        assert_eq!(login(&Told::Yes(ssh()), &manager(false, &["A=b", "WAYLAND_DISPLAY=wayland-0"])), Login::Seen(Sign::Display("WAYLAND_DISPLAY")));
        // One of them alone is enough to say either thing.
        assert_eq!(login(&Told::Absent, &quiet()), Login::None);
        assert_eq!(login(&Told::Yes(ssh()), &Told::Absent), Login::None);
        assert_eq!(login(&Told::Absent, &manager(true, &[])), Login::Seen(Sign::Target));
        // Neither here, or one that is here and does not answer: it cannot be told, unless the other
        // has seen a desktop.
        assert_eq!(login(&Told::Absent, &Told::Absent), Login::Unknown);
        assert_eq!(login(&Told::Silent, &quiet()), Login::Unknown);
        assert_eq!(login(&Told::Yes(ssh()), &Told::Silent), Login::Unknown);
        assert_eq!(login(&Told::Silent, &manager(true, &[])), Login::Seen(Sign::Target));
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
        assert_eq!(read.len(), 4, "{read:?}");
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
        let told = |failed: Failed| Told::<()>::from(Err(failed));
        for nobody in NOBODY {
            assert_eq!(told(Failed::Refused(nobody.into())), Told::Absent);
        }
        assert_eq!(told(Failed::Refused("org.freedesktop.DBus.Error.AccessDenied".into())), Told::Silent);
        assert_eq!(told(Failed::Late), Told::Silent);
        assert_eq!(told(Failed::Gone(io::ErrorKind::UnexpectedEof.into())), Told::Silent);
        assert_eq!(told(Failed::from("nonsense".to_string())), Told::Silent);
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

    /// The service on one end of a socket, and the bus, played by the test, on the other.
    struct Stage {
        service: Service,
        bus: Conn,
        inbox: Receiver<Asked>,
        _outbox: Sender<(u64, bool)>,
        _wake: UnixStream,
        serial: u32,
    }

    impl Stage {
        fn new() -> Stage {
            let (ours, theirs) = UnixStream::pair().unwrap();
            ours.set_nonblocking(true).unwrap();
            theirs.set_nonblocking(true).unwrap();
            let (asked, inbox) = channel();
            let (_outbox, answers) = channel();
            let (_wake, wake) = UnixStream::pair().unwrap();
            let bus = Bus { conn: Conn { stream: ours, inbox: Vec::new() }, serial: 0, me: ":1.1".into(), kept: VecDeque::new(), late: Vec::new() };
            let service = Service {
                watch: Watch { bus, system: None, had_system: false, tells_of_units: false },
                ours: true,
                again: false,
                // Not so long ago that an error has it look again: there is nobody here to ask.
                looked: Instant::now() + Duration::from_secs(3600),
                said: None,
                requests: HashMap::new(),
                next: 0,
                answered: Vec::new(),
                asked,
                answers,
                wake,
            };
            Stage { service, bus: Conn { stream: theirs, inbox: Vec::new() }, inbox, _outbox, _wake, serial: 100 }
        }

        /// A call from `:1.42`, and all that is sent for it.
        fn call(&mut self, path: &str, interface: &str, member: &str, signature: &str, body: W) -> Vec<Msg> {
            self.call_from(":1.42", path, interface, member, signature, body)
        }

        fn call_from(&mut self, sender: &str, path: &str, interface: &str, member: &str, signature: &str, body: W) -> Vec<Msg> {
            self.serial += 1;
            // The bus's own answer, for the one question a link has asked of it: which process.
            // Written before it is asked, under the number the question will have.
            if member == "OpenURI" {
                let header = Header { reply_serial: Some(self.service.watch.bus.serial + 1), ..Header::default() };
                let mut w = W::default();
                w.u(std::process::id());
                (&self.bus.stream).write_all(&encode(RETURN, 0, 9, &header, "u", &w.b)).unwrap();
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
            self.sent()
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
            self.call(OBJECT, OPEN_URI, "OpenURI", "ssa{sv}", w)
        }
    }

    fn first_string(m: &Msg) -> String {
        R::new(&m.body, m.big).s().unwrap()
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
        let asked = stage.inbox.try_recv().unwrap();
        assert_eq!((asked.url.as_str(), asked.line.len()), ("https://example.com/", 0));
        for (opened, code) in [(true, 0), (false, 2)] {
            let id = if opened { asked.id } else {
                assert!(stage.open("https://example.com/", None).len() == 1);
                stage.inbox.try_recv().unwrap().id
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
        assert!(stage.inbox.try_recv().is_err());

        // A token that is no part of a path, and arguments that are not the call's.
        let sent = stage.open("https://example.com/", Some("a/b"));
        assert_eq!((sent.len(), sent[0].error.as_deref()), (1, Some("org.freedesktop.portal.Error.InvalidArgument")));
        let sent = stage.call(OBJECT, OPEN_URI, "OpenURI", "s", text("https://example.com/"));
        assert_eq!(sent[0].error.as_deref(), Some(INVALID_ARGS));
        assert!(stage.inbox.try_recv().is_err() && stage.service.requests.is_empty());
    }

    #[test]
    fn a_request_is_closed_by_its_caller_alone() {
        let mut stage = Stage::new();
        let path = first_string(&stage.open("https://example.com/", None)[0]);
        let id = stage.inbox.try_recv().unwrap().id;
        let sent = stage.call_from(":1.9", &path, REQUEST, "Close", "", W::default());
        assert_eq!(sent[0].error.as_deref(), Some("org.freedesktop.DBus.Error.AccessDenied"));
        let sent = stage.call(&path, REQUEST, "Close", "", W::default());
        assert_eq!((sent.len(), sent[0].kind), (1, RETURN));
        stage.service.respond(id, true);
        assert!(stage.sent().is_empty(), "no Response after it is closed");
        assert_eq!(stage.call(&path, REQUEST, "Close", "", W::default())[0].error.as_deref(), Some(UNKNOWN_METHOD));
    }

    #[test]
    fn everything_else_is_answered_and_what_is_not_here_with_an_error() {
        let mut stage = Stage::new();
        let two = |a: &str, b: &str| {
            let mut w = text(a);
            w.s(b);
            w
        };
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

        // PipeWire's question is known for what it is, asked either way.
        let ask = |interface: &str, body: W| Msg { interface: Some(interface.into()), body: body.b, ..Msg::default() };
        assert_eq!(about(&ask(PROPERTIES, two(REALTIME, "RTTimeUSecMax"))), REALTIME);
        assert_eq!(about(&ask(REALTIME, W::default())), REALTIME);
        assert_eq!(about(&ask(PROPERTIES, two("org.freedesktop.portal.Settings", "version"))), "org.freedesktop.portal.Settings");
        assert_eq!(about(&ask(PROPERTIES, W::default())), "");

        // And the name no longer this host's: that nobody is here.
        stage.service.ours = false;
        assert_eq!(stage.open("https://example.com/", None)[0].error.as_deref(), Some("org.freedesktop.DBus.Error.ServiceUnknown"));
        assert!(stage.inbox.try_recv().is_err());
    }
}
