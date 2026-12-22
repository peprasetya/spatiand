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
/// And of [`REALTIME`], which has had no other.
const VERSION: u32 = 1;

/// What PipeWire's programs ask of whoever has the name: each as it starts, and so this host's own
/// `pw-dump` once a second while an application here has sound (`route`).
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

/// How long logind is waited for in one look, and the user manager, and RTKit for one question: they
/// answer in a millisecond.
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
    /// Say hello, and ask to be told of these: until `until`, as for [`Bus::ask`].
    fn open(conn: Conn, events: &[&str], until: Option<Instant>) -> Result<Bus, Failed> {
        // Read for as much as is there, and waited for only in `wait`.
        conn.stream.set_nonblocking(true).map_err(Failed::Gone)?;
        let mut bus = Bus { conn, serial: 0, me: String::new(), kept: VecDeque::new(), late: Vec::new() };
        let hello = bus.ask(THE_BUS, "Hello", "", W::default(), until)?;
        bus.me = holding(&hello, "s")?.s()?;
        for rule in events {
            bus.ask(THE_BUS, "AddMatch", "s", text(rule), until)?;
        }
        Ok(bus)
    }

    fn next_serial(&mut self) -> u32 {
        self.serial = self.serial.wrapping_add(1).max(1);
        self.serial
    }

    /// All of it, waiting for room until `until`. Given up on, it may be half a message, and then the
    /// connection is of no more use: it is closed, which reading from it says next.
    fn write(&mut self, message: &[u8], until: Option<Instant>) -> io::Result<()> {
        let mut left = message;
        while !left.is_empty() {
            match (&self.conn.stream).write(left) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => left = &left[n..],
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if !wait(&[self.conn.stream.as_raw_fd()], libc::POLLOUT, until) {
                        let _ = self.conn.stream.shutdown(std::net::Shutdown::Both);
                        return Err(io::ErrorKind::TimedOut.into());
                    }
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
        let _ = self.write(&encode(kind, NO_REPLY_EXPECTED, serial, header, signature, &body.b), None);
    }

    /// Put a question, with these flags. The number its answer will carry.
    fn put(&mut self, to: To, member: &str, signature: &str, body: &W, flags: u8, until: Option<Instant>) -> Result<u32, Failed> {
        let serial = self.next_serial();
        let To(destination, path, interface) = to;
        let header = Header { path: Some(path), interface: Some(interface), member: Some(member), destination: Some(destination), ..Header::default() };
        self.write(&encode(CALL, flags, serial, &header, signature, &body.b), until).map_err(Failed::Gone)?;
        Ok(serial)
    }

    /// Ask, and wait for the answer: until `until`, or for the bus itself, without which there is
    /// nothing to do here at all, for as long as it takes. What else arrives meanwhile is kept.
    fn ask(&mut self, to: To, member: &str, signature: &str, body: W, until: Option<Instant>) -> Result<Msg, Failed> {
        let serial = self.put(to, member, signature, &body, NO_AUTO_START, until)?;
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
        let bus = Bus::open(Conn::open().map_err(Failed::Gone)?, &SESSION_EVENTS, None)?;
        Ok(Watch { bus, system: None, had_system: false, tells_of_units: false })
    }

    /// Everything that decides whose the name should be, asked for again.
    fn look(&mut self) -> Look {
        // To each its own. The user manager is not to be late because logind was: its answer would come
        // after all, be news, and have this look again, for as long as logind said nothing.
        let until = || Some(Instant::now() + PATIENCE);
        let owner = self.owner();
        let sessions = self.sessions(until());
        let manager = self.manager(until()).into();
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
            let conn = match Conn::system() {
                Ok(conn) => conn,
                // There never was one. Any other failure is of one that is here and does not answer.
                Err(e) if !self.had_system && matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) => return Told::Absent,
                Err(_) => return Told::Silent,
            };
            let Ok(bus) = Bus::open(conn, &SYSTEM_EVENTS, until) else { return Told::Silent };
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
    /// What was passed on to RTKit and is not answered yet, oldest first.
    passed: VecDeque<Passed>,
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
            match self.watch.system.as_mut().map(Bus::read) {
                Some(Ok(Some(m))) => {
                    self.heard_on_the_system_bus(m);
                    continue;
                }
                Some(Ok(None)) | None => {}
                Some(Err(_)) => {
                    self.watch.system = None;
                    self.again = true;
                }
            }
            self.give_up_on_rtkit();
            // All that has arrived is in: one look for the lot.
            if std::mem::take(&mut self.again) {
                self.look();
                continue;
            }
            let mut fds = vec![self.watch.bus.conn.stream.as_raw_fd(), self.wake.as_raw_fd()];
            fds.extend(self.watch.system.as_ref().map(|system| system.conn.stream.as_raw_fd()));
            // For as long as it takes, or while somebody waits for RTKit's word, as long as it is given.
            wait(&fds, libc::POLLIN, self.passed.front().map(|passed| passed.until));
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

    /// A message on the system bus: RTKit's word for somebody, or an event.
    fn heard_on_the_system_bus(&mut self, m: Msg) {
        if let Some(at) = self.passed.iter().position(|passed| m.reply_serial == Some(passed.serial)) {
            if let Some(passed) = self.passed.remove(at) {
                self.reply(&passed.caller, passed.question.answered(&m));
            }
            return;
        }
        let own_name = m.interface.as_deref() == Some(BUS) && m.member.as_deref() == Some("NameAcquired");
        let late = self.watch.system.as_mut().is_some_and(|system| system.was_late(&m));
        self.again |= late || (m.kind == SIGNAL && !own_name);
    }

    fn call(&mut self, m: &Msg) {
        if let (true, Some(question)) = (self.ours, for_rtkit(m)) {
            // Whatever comes of it, it is no sign of a desktop, and nothing is looked at for it: every
            // program of PipeWire's asks.
            if let Err(refused) = self.pass_on(m, question) {
                self.reply(&Caller::of(m), Err(refused));
            }
            return;
        }
        let answer = match self.ours {
            true => self.answer(m),
            // On its way here as the name was let go of, or sent to this connection by its own name.
            false => Err(("org.freedesktop.DBus.Error.ServiceUnknown", format!("{NAME} is not here any more"))),
        };
        // **The net under a missed event**: somebody wants what a desktop's portal does. If there is
        // a desktop after all the name is let go of before they hear, so that asked again they get it.
        if answer.is_err() && self.ours && self.looked.elapsed() >= LOOK_AGAIN {
            self.look();
        }
        self.reply(&Caller::of(m), answer);
        for (id, opened) in std::mem::take(&mut self.answered) {
            self.respond(id, opened);
        }
    }

    /// The answer to a call, for whoever wants one.
    fn reply(&mut self, to: &Caller, answer: Answer) {
        if !to.waits {
            return;
        }
        let mut header = Header { reply_serial: Some(to.serial), destination: to.name.as_deref(), ..Header::default() };
        match answer {
            Ok((signature, body)) => self.watch.bus.tell(RETURN, &header, signature, &body),
            Err((name, why)) => {
                header.error = Some(name);
                self.watch.bus.tell(ERROR, &header, "s", &text(&why));
            }
        }
    }

    /// **Ask RTKit what was asked of the portal.** Its answer goes back when it comes
    /// ([`Service::heard_on_the_system_bus`]); nothing waits for it here. Refused at once: a thread
    /// that is not the caller's own ([`its_own`]), and where there is no RTKit to ask.
    fn pass_on(&mut self, m: &Msg, question: ForRtkit) -> Result<(), (&'static str, String)> {
        let (interface, member, signature, body) = match &question {
            ForRtkit::Limit(name) => {
                let mut body = text(RTKIT);
                body.s(name);
                (PROPERTIES, "Get", "ss", body)
            }
            ForRtkit::Limits => (PROPERTIES, "GetAll", "s", text(RTKIT)),
            ForRtkit::Thread(call, takes) => {
                let caller = m.sender.as_deref().and_then(|sender| self.watch.process_of(sender));
                (RTKIT, *call, *takes, thread_of(m, takes, caller)?)
            }
        };
        let not_found = || (FAILED, "RealtimeKit was not found".to_string());
        let system = self.watch.system.as_mut().ok_or_else(not_found)?;
        let until = Instant::now() + PATIENCE;
        // It is started if it does not run yet, as it is for whoever asks it themselves.
        let serial = system.put(To(RTKIT, RTKIT_PATH, interface), member, signature, &body, 0, Some(until)).map_err(|_| not_found())?;
        self.passed.push_back(Passed { serial, question, caller: Caller::of(m), until });
        Ok(())
    }

    /// Whoever has waited for RTKit's word as long as it is given, or waits for one that cannot come
    /// any more, is told that there is none.
    fn give_up_on_rtkit(&mut self) {
        let (now, no_bus) = (Instant::now(), self.watch.system.is_none());
        while self.passed.front().is_some_and(|passed| no_bus || passed.until <= now) {
            if let Some(passed) = self.passed.pop_front() {
                self.reply(&passed.caller, Err((NO_REPLY, "RealtimeKit gave no answer".into())));
            }
        }
    }

    /// What a call is answered with. Where this and the portal of a desktop both have an answer it is
    /// the same, down to the name of the error: applications know that one.
    fn answer(&mut self, m: &Msg) -> Answer<'static> {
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
    fn open_uri(&mut self, m: &Msg, sender: &str) -> Answer<'static> {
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
        (_, None) => Err((INVALID_ARGS, format!("No such interface {interface:?}"))),
        (_, Some(name)) => Err((INVALID_ARGS, format!("No such property {name:?} of {interface:?}"))),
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
fn thread_of(m: &Msg, takes: &str, caller: Option<i32>) -> Result<W, (&'static str, String)> {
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
fn its_own(caller: Option<i32>, process: u64, thread: u64) -> Result<(), (&'static str, String)> {
    let status = caller.and_then(|pid| std::fs::read_to_string(format!("/proc/{pid}/status")).ok()).unwrap_or_default();
    if !numbered_here(&status) {
        return Err((UNKNOWN_METHOD, "Not answered here for a program in a sandbox, whose processes have other numbers outside it".into()));
    }
    let own = caller.is_some_and(|pid| process == pid as u64)
        // 0 is the process's first thread, to RTKit.
        && (thread == 0 || std::path::Path::new(&format!("/proc/{process}/task/{thread}")).exists());
    if own {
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
    /// RTKit, goes back as it is.
    fn answered<'a>(&self, m: &'a Msg) -> Answer<'a> {
        if m.kind == ERROR {
            let why = holding(m, "s").and_then(|mut r| r.s()).unwrap_or_default();
            return Err((m.error.as_deref().unwrap_or(FAILED), why));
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
                        if !LIMITS.contains(&name.as_str()) {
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
                passed: VecDeque::new(),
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

    /// A caller's own bytes reach the reply the host sends back: a property's name into an error's
    /// text (shown with `{:?}`, so a control byte grows sixfold), a `handle_token` into a request's
    /// path. None of it is bounded, so a legal call -- one this host's own `frame_len` lets in,
    /// under the 2^27 bytes a D-Bus message may have -- turns into a reply the bus will not carry.
    /// The bus drops a connection that sends one, and `Service::run` ends the portal thread for good
    /// on that read error: no desktop portal here again until the host is started afresh, which
    /// closes every application it holds. Reproduced end to end on a sealed host (28 MiB of control
    /// bytes to `Properties.Get`: "the session bus has gone ...").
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
    /// (`Watch::process_of` -> `GetConnectionUnixProcessID`). But the standard dbus-daemon session
    /// bus -- the policy its `session.conf` ships, which the rig mirrors -- delivers a reply to a
    /// peer that never made the call (confirmed on a sealed bus). So any caller on the bus can answer
    /// that question first, naming whatever process id it likes, and the host opens the link as that
    /// application: in its environment, under its name to the device, with its window's row. The host
    /// must not take a reply from a sender it did not ask; here `Bus::ask` matches by `reply_serial`
    /// alone and never reads `Msg::sender`, and the serial is one a caller can predict from its own
    /// traffic.
    #[test]
    fn a_reply_is_matched_by_its_serial_with_no_regard_for_who_sent_it() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        let mut bus = Bus { conn: Conn { stream: ours, inbox: Vec::new() }, serial: 10, me: ":1.1".into(), kept: VecDeque::new(), late: Vec::new() };
        // A forged answer to the question the host is about to ask (serial 11): a process id of the
        // forger's choosing, in place of the bus driver's.
        let mut body = W::default();
        body.u(4242);
        (&theirs).write_all(&encode(RETURN, 0, 77, &Header { reply_serial: Some(11), ..Header::default() }, "u", &body.b)).unwrap();
        let got = bus.ask(THE_BUS, "GetConnectionUnixProcessID", "s", text(":1.500"), Some(Instant::now() + Duration::from_secs(1))).unwrap();
        let pid = holding(&got, "u").unwrap().u32().unwrap();
        assert_ne!(pid, 4242, "the host took a process id from a reply it matched by serial alone, not from the bus");
    }

    /// The service on one end of a socket, and the bus, played by the test, on the other.
    struct Stage {
        service: Service,
        bus: Conn,
        /// The other end of the system bus, once there is one.
        system: Option<Conn>,
        /// The process that the bus says a caller is.
        pid: u32,
        inbox: Receiver<Asked>,
        _outbox: Sender<(u64, bool)>,
        _wake: UnixStream,
        serial: u32,
    }

    /// A bus, and its other end.
    fn a_bus() -> (Bus, Conn) {
        let (ours, theirs) = UnixStream::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        theirs.set_nonblocking(true).unwrap();
        let bus = Bus { conn: Conn { stream: ours, inbox: Vec::new() }, serial: 0, me: ":1.1".into(), kept: VecDeque::new(), late: Vec::new() };
        (bus, Conn { stream: theirs, inbox: Vec::new() })
    }

    impl Stage {
        fn new() -> Stage {
            let (bus, theirs) = a_bus();
            let (asked, inbox) = channel();
            let (_outbox, answers) = channel();
            let (_wake, wake) = UnixStream::pair().unwrap();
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
                passed: VecDeque::new(),
                asked,
                answers,
                wake,
            };
            Stage { service, bus: theirs, system: None, pid: std::process::id(), inbox, _outbox, _wake, serial: 100 }
        }

        /// With a system bus too, where the test is RTKit.
        fn with_rtkit() -> Stage {
            let mut stage = Stage::new();
            let (system, theirs) = a_bus();
            stage.service.watch.system = Some(system);
            stage.system = Some(theirs);
            stage
        }

        /// What RTKit is asked next, if anything.
        fn asked_of_rtkit(&mut self) -> Option<Msg> {
            self.system.as_mut().unwrap().next().unwrap()
        }

        /// RTKit answers `question`, and all that is sent for it.
        fn rtkit_says(&mut self, question: &Msg, answer: Result<(&str, W), (&str, &str)>) -> Vec<Msg> {
            let mut header = Header { reply_serial: Some(question.serial), ..Header::default() };
            let message = match answer {
                Ok((signature, body)) => encode(RETURN, 0, 7, &header, signature, &body.b),
                Err((name, why)) => {
                    header.error = Some(name);
                    encode(ERROR, 0, 7, &header, "s", &text(why).b)
                }
            };
            (&self.system.as_ref().unwrap().stream).write_all(&message).unwrap();
            let m = self.service.watch.system.as_mut().unwrap().read().unwrap().unwrap();
            self.service.heard_on_the_system_bus(m);
            self.sent()
        }

        /// A call from `:1.42`, and all that is sent for it.
        fn call(&mut self, path: &str, interface: &str, member: &str, signature: &str, body: W) -> Vec<Msg> {
            self.call_from(":1.42", path, interface, member, signature, body)
        }

        fn call_from(&mut self, sender: &str, path: &str, interface: &str, member: &str, signature: &str, body: W) -> Vec<Msg> {
            self.serial += 1;
            // The bus's own answer, for the one question that a link or a thread has asked of it:
            // which process. Written before it is asked, under the number the question will have.
            if member == "OpenURI" || member.starts_with("MakeThread") {
                let header = Header { reply_serial: Some(self.service.watch.bus.serial + 1), ..Header::default() };
                let mut w = W::default();
                w.u(self.pid);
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
        stage.service.ours = false;
        assert_eq!(stage.open("https://example.com/", None)[0].error.as_deref(), Some("org.freedesktop.DBus.Error.ServiceUnknown"));
        assert!(stage.inbox.try_recv().is_err());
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
        assert!(stage.service.passed.is_empty() && !stage.service.again);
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
        assert_eq!(its_own(None, pid, tid).unwrap_err().0, UNKNOWN_METHOD);
        assert_eq!(its_own(Some(i32::MAX), i32::MAX as u64, 0).unwrap_err().0, UNKNOWN_METHOD);
        assert!(stage.asked_of_rtkit().is_none() && stage.service.passed.is_empty(), "RTKit was asked");
        assert_eq!(its_own(Some(pid as i32), pid, tid), Ok(()));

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
        assert!(stage.rtkit_says(&asked, Ok(("v", number("x", 200_000)))).is_empty() && !stage.service.again);
        // The system bus goes while somebody waits.
        stage.service.watch.system = None;
        stage.service.give_up_on_rtkit();
        assert_eq!(stage.sent()[0].error.as_deref(), Some(NO_REPLY));
        assert!(stage.service.passed.is_empty());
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
