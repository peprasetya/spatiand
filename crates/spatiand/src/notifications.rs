//! Desktop applications' notifications, shown on the room's card on the Deck.
//!
//! An application on Linux says something to the buddy by calling
//! `org.freedesktop.Notifications.Notify` on the session bus. On the desktop Plasma answers that
//! name; in the room nothing did, and a download finishing or a message arriving went nowhere. So
//! the room answers it, and shows what it is told on the same card under the status bar the Mac
//! shows its banners on: who it is from on the first line, what it says on the second. Pressing
//! the card is the notification's default action (an application usually brings its window
//! forward), and the card goes.
//!
//! **Plasma is not fought for the name.** It is asked for with `ALLOW_REPLACEMENT` and
//! `DO_NOT_QUEUE`: if someone has it, it is left to them and asked for again when the bus says
//! they have let it go (`NameOwnerChanged`), and if someone takes it away (`NameLost`) the card
//! stops showing until then. **Nothing here is on a timer**: the bus is read until it says
//! something, or until the card's notification is due to go, never once a second to look (it
//! was, on both threads, and asked for the name again every ten seconds: a room on the Deck woke
//! once a second for as long as it ran, and a host beside a desktop twice).
//! The room is its own session on the Deck, where Plasma's shell does not run, so in practice the
//! name is free; a room started anywhere else leaves the desktop's server be.
//!
//! **The D-Bus here is written out by hand**, as `bluetooth.rs` keeps BlueZ's to a command-line
//! client: the compositor carries no D-Bus stack for one card. What is needed is small -- the
//! `EXTERNAL` handshake, `Hello`, `RequestName`, the five methods of the specification and its
//! two signals -- and the one part with any depth, the hints a notification carries (an image is
//! a `(iiibiiay)` in a variant), is skipped by its signature rather than understood.
//!
//! **A host of the room's (`spatiand-host`) uses the same file** (by path), so that what an
//! application says on the machine it runs on reaches the buddy looking at it from another
//! (`HostMessage::Notice`): it answers the name on a machine with no desktop running, and where
//! somebody else has it, it *watches* instead ([`start_watching`]): a second connection made a
//! monitor of the bus (`org.freedesktop.DBus.Monitoring.BecomeMonitor`, what `dbus-monitor` is),
//! matching only `Notify` calls, so the desktop goes on showing its own notifications and the host
//! hears of them too. The room itself never watches: where a desktop shows them, they are being
//! shown.
//!
//! **A host keeps the name from no desktop.** To give it up when somebody takes it is not enough:
//! most ask for it without taking it, some once, and then a desktop shows nothing (LXQt says that its
//! notification daemon crashed too many times; MATE's, and mako, are started by the first who has
//! something to say). So a host has it only while no desktop is open there, which is for whoever
//! answers the desktop portal there to find out, by the one rule that both names have
//! (`crates/spatiand-host/src/portal.rs`): told of one it lets go of the name at once
//! ([`left_to_a_desktop`]). **The room is told nothing of the kind**: it is the desktop where it runs.
//!
//! The bus is read on a thread of its own. Replies and signals are written from whichever thread
//! has something to say -- the frame loop's press, or the reader's own -- through one shared
//! handle on the socket.
//!
//! **The wire is not only the notifications'**: what is below "the wire" is the tree's one D-Bus,
//! and the host answers the desktop portal's open-link call with it too
//! (`crates/spatiand-host/src/portal.rs`), which is why it is open to the rest of the crate.

use std::io::{self, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::notices::{words as card, Card};

const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
pub(crate) const BUS: &str = "org.freedesktop.DBus";
pub(crate) const BUS_PATH: &str = "/org/freedesktop/DBus";
/// How long after the bus has gone it is looked for again.
const ASK_AGAIN: Duration = Duration::from_secs(10);
/// A notification that leaves it to the server (`expire_timeout` -1).
const DEFAULT_FOR: Duration = Duration::from_secs(10);
/// One that asks never to go (0) goes when pressed or closed, or after this: a card left over a
/// room the buddy has walked away from is not worth keeping for ever.
const NEVER_FOR: Duration = Duration::from_secs(600);
/// The longest call that is read whole: a picture of 2048 by 2048 dots is this long, and none is sent
/// with a notification. Of a longer one there is what the card shows, which comes before any picture, and
/// not how long it wants to stay, which comes after.
const LONGEST_CALL: usize = 16 << 20;
/// What an application's own time is held between: shorter cannot be read, longer is in the way.
const SHORTEST: Duration = Duration::from_secs(3);
const LONGEST: Duration = Duration::from_secs(60);

// Message types and flags (the D-Bus specification's).
pub(crate) const CALL: u8 = 1;
pub(crate) const RETURN: u8 = 2;
pub(crate) const ERROR: u8 = 3;
pub(crate) const SIGNAL: u8 = 4;
pub(crate) const NO_REPLY_EXPECTED: u8 = 1;
// RequestName's flags.
pub(crate) const ALLOW_REPLACEMENT: u32 = 1;
/// The host's alone, of the desktop portal's (`portal`): the room takes no name from anybody.
#[allow(dead_code)]
pub(crate) const REPLACE_EXISTING: u32 = 2;
pub(crate) const DO_NOT_QUEUE: u32 = 4;

/// The card, by notification id: the room's one card logic (`crate::notices`), shared with the
/// Beam Pro's and the Mac's.
struct State {
    card: Card,
    /// The notification on the card, if its actions include "default", which a press is.
    default_action: Option<u32>,
    /// The last id handed out; they start at 1, as 0 means "replaces nothing".
    last_id: u32,
}

static STATE: Mutex<State> = Mutex::new(State { card: Card::new(), default_action: None, last_id: 0 });

fn id_of(key: &str) -> u32 {
    key.parse().unwrap_or(0)
}
/// The socket's writing side, shared by every thread that answers or signals.
static OUT: Mutex<Option<UnixStream>> = Mutex::new(None);
static SERIAL: AtomicU32 = AtomicU32::new(1);
/// Whose the name is to be, and what the bus was asked of it. Held as it is asked, so that nothing is
/// asked on a word that no longer holds.
struct Wish {
    /// To be this process's, where nobody has it. The room's always is. A host's not before it is known
    /// that no desktop is there ([`left_to_a_desktop`]).
    wanted: bool,
    /// There is a connection to ask on, which the bus has greeted.
    greeted: bool,
    /// The name has been asked for as this, and not answered yet.
    asking: Option<u32>,
}

static WISH: Mutex<Wish> = Mutex::new(Wish { wanted: false, greeted: false, asking: None });

impl Wish {
    /// Ask for the name, if it is wanted: so that anybody may take it, and not so as to take it, nor to
    /// wait in a line for it.
    fn ask(&mut self) -> io::Result<()> {
        if self.wanted && self.greeted && self.asking.is_none() {
            let mut w = W::default();
            w.s(NAME);
            w.u(ALLOW_REPLACEMENT | DO_NOT_QUEUE);
            self.asking = Some(call(BUS, BUS_PATH, BUS, "RequestName", "su", &w.b)?);
        }
        Ok(())
    }
}

/// Whether the name is this process's now. While it is not, a host watches the bus instead.
static OWNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Told when `OWNED` changes, to the watching thread waiting for the name not to be ours.
static OWNED_CHANGED: std::sync::Condvar = std::sync::Condvar::new();
static OWNED_LOCK: Mutex<()> = Mutex::new(());
/// The watching connection while there is one: ended from here when the name becomes this
/// process's, which ends the watching (it read the bus a second at a time to look).
static MONITOR: Mutex<Option<UnixStream>> = Mutex::new(None);

/// Whether the name is this process's now: told to the watching thread, and the watching ended
/// once it is.
fn set_owned(owned: bool) {
    let _held = OWNED_LOCK.lock().unwrap();
    if OWNED.swap(owned, Ordering::SeqCst) != owned {
        if owned {
            if let Some(monitor) = MONITOR.lock().unwrap().take() {
                let _ = monitor.shutdown(std::net::Shutdown::Both);
            }
        }
        OWNED_CHANGED.notify_all();
    }
}

/// Until the name is not this process's.
fn while_owned() {
    let held = OWNED_LOCK.lock().unwrap();
    let _held = OWNED_CHANGED.wait_while(held, |_| OWNED.load(Ordering::SeqCst)).unwrap();
}
/// Counts the notifications heard while watching: they have no number of this server's.
static WATCHED: AtomicU32 = AtomicU32::new(0);

// --- what the room asks ---

/// Start serving on the session bus, on a thread of its own. Returns at once. Takes the name with
/// `ALLOW_REPLACEMENT | DO_NOT_QUEUE`: if Plasma (or anyone) has it, it is left to them and asked for
/// again when they let it go; on `NameLost` the card stops showing until then. No session bus: said
/// once in the log, and nothing more is tried.
pub fn start() {
    WISH.lock().unwrap().wanted = true;
    start_serving();
}

fn start_serving() {
    if let Err(e) = std::thread::Builder::new().name("notifications".into()).spawn(serve) {
        log::warn!("notifications: could not start its thread: {e}");
    }
}

/// [`start`], for a host: the name is not asked for before it has been told that no desktop is there
/// ([`left_to_a_desktop`]). And where the name is not its own, hear what its owner is told: a host's
/// notifications are for a buddy somewhere else whether or not a desktop here shows them. Nothing is
/// taken from whoever has the name, and a notification heard this way cannot be answered (a press on its
/// card takes no action of it): only the name's owner can.
#[allow(dead_code)]
pub fn start_watching() {
    start_serving();
    if let Err(e) = std::thread::Builder::new().name("notifications-watch".into()).spawn(watch) {
        log::warn!("notifications: could not start the watching thread: {e}");
    }
}

/// **Whether a desktop is open on this computer**, as has just been found: a host's alone to be told. At the
/// first sign of one the name is let go of, for the desktop's own server to have it when that asks; with
/// none it is asked for (again). Whether this changed anything.
#[allow(dead_code)]
pub fn left_to_a_desktop(here: bool) -> bool {
    let mut wish = WISH.lock().unwrap();
    if wish.wanted != here {
        return false;
    }
    wish.wanted = !here;
    // What cannot be written ends the connection, and with it the name goes. (If it was asked for a moment
    // ago, that comes first.)
    let _ = match here {
        true if wish.greeted => {
            let mut w = W::default();
            w.s(NAME);
            call(BUS, BUS_PATH, BUS, "ReleaseName", "s", &w.b).map(drop)
        }
        true => Ok(()),
        false => wish.ask(),
    };
    true
}

/// The card's text: who it is from on the first line, what it says on the second; empty when
/// nothing is on show. One that has had its time is closed here.
pub fn notice() -> String {
    let (over, text) = {
        let mut state = STATE.lock().unwrap();
        let now = Instant::now();
        (state.expire(now), state.card.text(now))
    };
    has_expired(over);
    text
}

/// Whether a notification is on show now, so that a press on the card is this module's.
pub fn showing() -> bool {
    !notice().is_empty()
}

/// The card was pressed: the notification's default action, if it has one, and it is closed as
/// dismissed by the buddy.
pub fn pressed() {
    let (over, taken) = {
        let mut state = STATE.lock().unwrap();
        let now = Instant::now();
        let over = state.expire(now);
        let key = state.card.press(now);
        // Closed below: the same words sent again are a new notification.
        if let Some(key) = &key {
            state.card.forget(key);
        }
        let id = key.map(|k| id_of(&k));
        (over, id.map(|id| (id, state.default_action.take() == Some(id))))
    };
    has_expired(over);
    if let Some((id, default_action)) = taken {
        log::info!("notification {id} pressed");
        if default_action {
            invoked(id, "default");
        }
        closed(id, 2);
    }
}

fn expire() {
    let over = STATE.lock().unwrap().expire(Instant::now());
    has_expired(over);
}

/// Its application is told so of a notification whose time is over.
fn has_expired(over: Option<u32>) {
    if let Some(id) = over {
        closed(id, 1);
    }
}

impl State {
    /// The notification whose time is over, taken off the card: **whoever looks at the card or puts something on it has this
    /// first, of the same moment**, and then tells its application ([`has_expired`]). The card itself drops one that is over
    /// without a word (`Card::post`, `Card::text`), and its application was never told.
    fn expire(&mut self, now: Instant) -> Option<u32> {
        let key = self.card.expire(now)?;
        self.card.forget(&key);
        Some(id_of(&key))
    }

    /// The same before number `id` is posted, which is not over if it is that one.
    fn expire_for(&mut self, id: u32, now: Instant) -> Option<u32> {
        self.expire(now).filter(|over| *over != id)
    }
}

// --- the specification's two signals ---

/// `NotificationClosed`: 1 it expired, 2 the buddy dismissed it, 3 `CloseNotification` closed it.
fn closed(id: u32, reason: u32) {
    // One only heard of while watching is not this server's to say anything of.
    if id == 0 {
        return;
    }
    let mut w = W::default();
    w.u(id);
    w.u(reason);
    signal("NotificationClosed", "uu", &w.b);
}

fn invoked(id: u32, key: &str) {
    let mut w = W::default();
    w.u(id);
    w.s(key);
    signal("ActionInvoked", "us", &w.b);
}

fn signal(member: &str, signature: &str, body: &[u8]) {
    let header = Header { path: Some(PATH), interface: Some(NAME), member: Some(member), ..Header::default() };
    send(&encode(SIGNAL, 0, next_serial(), &header, signature, body));
}

fn next_serial() -> u32 {
    // 0 is not a serial.
    match SERIAL.fetch_add(1, Ordering::Relaxed) {
        0 => SERIAL.fetch_add(1, Ordering::Relaxed),
        n => n,
    }
}

/// Write a whole message. Nothing to write to (no bus, or it went away) is not an error: the
/// card is the room's either way.
fn send(message: &[u8]) -> bool {
    OUT.lock().unwrap().as_ref().is_some_and(|stream| write_whole(stream, message))
}

/// All of it, or that is the end of the connection, of which whoever reads it hears: it may be half a message.
/// **The frame loop waits while this does**, as it has a press to tell of; and the bus takes nothing more from a
/// connection while too much that came on it lies there unread, which anybody can see to. So this has a second.
fn write_whole(mut stream: &UnixStream, message: &[u8]) -> bool {
    let written = stream.write_all(message).is_ok();
    if !written {
        let _ = stream.shutdown(std::net::Shutdown::Both);
    }
    written
}

// --- the bus ---

fn serve() {
    let mut connected_once = false;
    loop {
        match Conn::open() {
            Ok(conn) => {
                let conn = conn.reading_at_most(LONGEST_CALL);
                connected_once = true;
                if let Err(e) = session(conn) {
                    log::warn!("notifications: the session bus went away ({e})");
                }
                {
                    let mut wish = WISH.lock().unwrap();
                    (wish.greeted, wish.asking) = (false, None);
                }
                set_owned(false);
                *OUT.lock().unwrap() = None;
                STATE.lock().unwrap().card.clear();
            }
            Err(e) if !connected_once => {
                log::info!("notifications: no session bus ({e}); desktop applications' notifications are not shown in the room");
                return;
            }
            Err(_) => {}
        }
        std::thread::sleep(ASK_AGAIN);
    }
}

/// One connection, from `Hello` until the bus goes.
fn session(mut conn: Conn) -> io::Result<()> {
    conn.stream.set_read_timeout(Some(Duration::from_secs(1)))?;
    conn.stream.set_write_timeout(Some(Duration::from_secs(1)))?;
    *OUT.lock().unwrap() = Some(conn.stream.try_clone()?);
    let hello = call(BUS, BUS_PATH, BUS, "Hello", "", &[])?;
    let asked = Instant::now();
    loop {
        if asked.elapsed() > Duration::from_secs(5) {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "the bus did not answer Hello"));
        }
        if let Some(m) = conn.next()? {
            if m.reply_serial == Some(hello) && m.from_the_bus() {
                if m.kind == ERROR {
                    return Err(io::Error::other("the bus refused Hello"));
                }
                break;
            }
        }
    }
    // Told when the name's owner changes -- whoever has it lets it go -- rather than asking for it
    // again every ten seconds.
    let mut w = W::default();
    w.s(OWNER_RULE);
    call(BUS, BUS_PATH, BUS, "AddMatch", "s", &w.b)?;
    // Asked for at the start, and again whenever its owner has let it go.
    {
        let mut wish = WISH.lock().unwrap();
        wish.greeted = true;
        wish.ask()?;
    }
    let mut owned = false;
    // What was last said in the log about the name, so that asking again does not say it again.
    let mut said: Option<bool> = None;
    loop {
        expire();
        // Read until the bus says something, or until the notification on the card is due to go.
        let due = STATE.lock().unwrap().card.until().map(|at| at.saturating_duration_since(Instant::now()).max(Duration::from_millis(1)));
        conn.stream.set_read_timeout(due)?;
        let Some(m) = conn.next()? else { continue };
        let answers = |asked: &mut Option<u32>| m.reply_serial.is_some() && m.from_the_bus() && asked.take_if(|asked| Some(*asked) == m.reply_serial).is_some();
        match m.kind {
            RETURN | ERROR if answers(&mut WISH.lock().unwrap().asking) => {
                // 1: it is ours now; 4: it already was. 3: someone has it.
                let answer = if m.kind == RETURN { R::new(&m.body, m.big).u32().ok() } else { None };
                if let Some(error) = &m.error {
                    log::warn!("notifications: asking for {NAME}: {error}");
                }
                owned = matches!(answer, Some(1) | Some(4));
            }
            SIGNAL if m.interface.as_deref() == Some(BUS) && m.from_the_bus() => {
                let mut body = R::new(&m.body, m.big);
                let about = body.s().ok();
                if about.as_deref() == Some(NAME) {
                    match m.member.as_deref() {
                        Some("NameAcquired") => owned = true,
                        Some("NameLost") => {
                            owned = false;
                            STATE.lock().unwrap().card.clear();
                        }
                        // (name, old owner, new owner): nobody's now, so asked for again.
                        Some("NameOwnerChanged") => {
                            let _old = body.s();
                            if body.s().is_ok_and(|new| new.is_empty()) && !owned {
                                WISH.lock().unwrap().ask()?;
                            }
                        }
                        _ => {}
                    }
                }
            }
            CALL => answer(&m),
            _ => {}
        }
        set_owned(owned);
        // Not while it is not known yet, nor of a name that is not wanted.
        let known = || {
            let wish = WISH.lock().unwrap();
            wish.wanted && wish.asking.is_none()
        };
        if said != Some(owned) && (owned || known()) {
            if owned {
                log::info!("notifications: serving {NAME}; desktop applications' notifications are shown on the card");
            } else {
                log::info!("notifications: {NAME} is someone else's; left to them, asked for again when they let it go");
            }
            said = Some(owned);
        }
    }
}

// --- watching, where somebody else has the name ---

/// What a monitor of the bus is sent: the calls asking for a notification, and nothing else.
const WATCH_RULE: &str = "type='method_call',interface='org.freedesktop.Notifications',member='Notify'";

/// What the server is told besides what is addressed to it: the name's owner changing.
const OWNER_RULE: &str = "type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',member='NameOwnerChanged',arg0='org.freedesktop.Notifications'";

fn watch() {
    let mut said = false;
    let mut reached = false;
    loop {
        // Ours: they come to the server itself. Waited out, not looked at each second.
        while_owned();
        // A moment for the server to have asked for the name first.
        std::thread::sleep(Duration::from_secs(2));
        if OWNED.load(Ordering::SeqCst) {
            continue;
        }
        let watched = Conn::open().and_then(|conn| {
            reached = true;
            watching(conn.reading_at_most(LONGEST_CALL), &mut said)
        });
        match watched {
            Ok(()) => {}
            // Ended because the name became this process's (`set_owned`).
            Err(_) if OWNED.load(Ordering::SeqCst) => said = false,
            // No bus at all: nothing more is tried, as the server tries nothing more.
            Err(e) if !reached => {
                log::info!("notifications: the bus cannot be watched ({e}); what a desktop here is told is not heard");
                return;
            }
            // The bus went: tried again, as the server tries it again.
            Err(e) => {
                if !said {
                    log::info!("notifications: the bus cannot be watched ({e}); what a desktop here is told is not heard");
                    said = true;
                }
                std::thread::sleep(ASK_AGAIN);
            }
        }
    }
}

/// One connection as a monitor, until the name becomes this process's or the bus goes.
fn watching(mut conn: Conn, said: &mut bool) -> io::Result<()> {
    conn.stream.set_read_timeout(Some(Duration::from_secs(1)))?;
    let mut out = conn.stream.try_clone()?;
    let mut ask = |serial: u32, interface: &str, member: &str, signature: &str, body: &[u8]| -> io::Result<()> {
        let header = Header {
            path: Some(BUS_PATH),
            interface: Some(interface),
            member: Some(member),
            destination: Some(BUS),
            ..Header::default()
        };
        out.write_all(&encode(CALL, 0, serial, &header, signature, body))
    };
    let answered = |conn: &mut Conn, serial: u32, what: &str| -> io::Result<()> {
        let asked = Instant::now();
        loop {
            if asked.elapsed() > Duration::from_secs(5) {
                return Err(io::Error::new(io::ErrorKind::TimedOut, format!("the bus did not answer {what}")));
            }
            if let Some(m) = conn.next()? {
                if m.reply_serial == Some(serial) && m.from_the_bus() {
                    return match m.kind {
                        ERROR => Err(io::Error::other(format!("the bus refused {what}: {}", m.error.unwrap_or_default()))),
                        _ => Ok(()),
                    };
                }
            }
        }
    };
    ask(1, BUS, "Hello", "", &[])?;
    answered(&mut conn, 1, "Hello")?;
    let mut w = W::default();
    w.array(4, |w| w.s(WATCH_RULE));
    w.u(0);
    ask(2, "org.freedesktop.DBus.Monitoring", "BecomeMonitor", "asu", &w.b)?;
    answered(&mut conn, 2, "BecomeMonitor")?;
    log::info!("notifications: {NAME} is someone else's here; watching what they are told");
    *said = false;
    // Read until the bus says something: the name becoming this process's ends the connection
    // from the server's thread (`set_owned`), where it was looked at once a second.
    conn.stream.set_read_timeout(None)?;
    *MONITOR.lock().unwrap() = Some(conn.stream.try_clone()?);
    loop {
        if OWNED.load(Ordering::SeqCst) {
            MONITOR.lock().unwrap().take();
            return Ok(());
        }
        let Some(m) = conn.next()? else { continue };
        if m.kind == CALL && m.member.as_deref() == Some("Notify") && m.interface.as_deref() == Some(NAME) && m.signature == "susssasa{sv}i" {
            match read_notify(&m) {
                Ok(n) => watched(&n),
                Err(e) => log::debug!("notifications: a Notify that could not be read ({e})"),
            }
        }
    }
}

/// A notification heard while watching: on the card, under a key of this module's own (the
/// number its server gives it is in a reply this does not wait for).
fn watched(n: &Notify) {
    let text = card(&n.app, &n.summary, &n.body);
    let key = format!("w{}", WATCHED.fetch_add(1, Ordering::Relaxed));
    let mut state = STATE.lock().unwrap();
    let now = Instant::now();
    let over = state.expire(now);
    let posted = state.card.post(&key, text, lasting(n.timeout), now);
    if posted.shown {
        state.default_action = None;
    }
    drop(state);
    has_expired(over);
    log::info!("notification from {:?}, heard on its way to this desktop's own server", n.app);
}

fn call(destination: &str, path: &str, interface: &str, member: &str, signature: &str, body: &[u8]) -> io::Result<u32> {
    let serial = next_serial();
    let header = Header {
        path: Some(path),
        interface: Some(interface),
        member: Some(member),
        destination: Some(destination),
        ..Header::default()
    };
    if send(&encode(CALL, 0, serial, &header, signature, body)) {
        Ok(serial)
    } else {
        Err(io::Error::new(io::ErrorKind::BrokenPipe, "could not write to the bus"))
    }
}

const INTROSPECTION: &str = r#"<!DOCTYPE node PUBLIC "-//freedesktop//DTD D-BUS Object Introspection 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd">
<node>
  <interface name="org.freedesktop.Notifications">
    <method name="GetCapabilities"><arg direction="out" type="as"/></method>
    <method name="Notify">
      <arg name="app_name" direction="in" type="s"/>
      <arg name="replaces_id" direction="in" type="u"/>
      <arg name="app_icon" direction="in" type="s"/>
      <arg name="summary" direction="in" type="s"/>
      <arg name="body" direction="in" type="s"/>
      <arg name="actions" direction="in" type="as"/>
      <arg name="hints" direction="in" type="a{sv}"/>
      <arg name="expire_timeout" direction="in" type="i"/>
      <arg name="id" direction="out" type="u"/>
    </method>
    <method name="CloseNotification"><arg name="id" direction="in" type="u"/></method>
    <method name="GetServerInformation">
      <arg name="name" direction="out" type="s"/>
      <arg name="vendor" direction="out" type="s"/>
      <arg name="version" direction="out" type="s"/>
      <arg name="spec_version" direction="out" type="s"/>
    </method>
    <signal name="NotificationClosed"><arg name="id" type="u"/><arg name="reason" type="u"/></signal>
    <signal name="ActionInvoked"><arg name="id" type="u"/><arg name="action_key" type="s"/></signal>
  </interface>
  <interface name="org.freedesktop.DBus.Introspectable">
    <method name="Introspect"><arg name="xml" direction="out" type="s"/></method>
  </interface>
  <interface name="org.freedesktop.DBus.Peer">
    <method name="Ping"/>
    <method name="GetMachineId"><arg name="machine_uuid" direction="out" type="s"/></method>
  </interface>
</node>
"#;

/// Answer a method call, unless it asked for no answer.
fn answer(m: &Msg) {
    let interface = m.interface.as_deref();
    let member = m.member.as_deref().unwrap_or("");
    let mut w = W::default();
    let reply: Result<&str, (&str, String)> = match (interface, member) {
        (Some(NAME) | None, "Notify") => notify(m).map(|id| {
            w.u(id);
            "u"
        }),
        (Some(NAME) | None, "GetCapabilities") => {
            // Only "body": no markup, no buttons, no icons -- the card is two lines of text.
            w.array(4, |w| w.s("body"));
            Ok("as")
        }
        (Some(NAME) | None, "GetServerInformation") => {
            for part in ["Spatiand", "Spatiand", env!("CARGO_PKG_VERSION"), "1.2"] {
                w.s(part);
            }
            Ok("ssss")
        }
        (Some(NAME) | None, "CloseNotification") => close(m).map(|()| ""),
        (Some("org.freedesktop.DBus.Introspectable") | None, "Introspect") => {
            w.s(INTROSPECTION);
            Ok("s")
        }
        (Some("org.freedesktop.DBus.Peer") | None, "Ping") => Ok(""),
        (Some("org.freedesktop.DBus.Peer") | None, "GetMachineId") => {
            w.s(&machine_id());
            Ok("s")
        }
        _ => Err((
            "org.freedesktop.DBus.Error.UnknownMethod",
            format!("{} has no {}.{member}", m.path.as_deref().unwrap_or(PATH), interface.unwrap_or("?")),
        )),
    };
    if m.flags & NO_REPLY_EXPECTED != 0 {
        return;
    }
    let mut header = Header { reply_serial: Some(m.serial), destination: m.sender.as_deref(), ..Header::default() };
    let message = match reply {
        Ok(signature) => encode(RETURN, NO_REPLY_EXPECTED, next_serial(), &header, signature, &w.b),
        Err((name, text)) => {
            header.error = Some(name);
            let mut w = W::default();
            w.s(&text);
            encode(ERROR, NO_REPLY_EXPECTED, next_serial(), &header, "s", &w.b)
        }
    };
    send(&message);
}

/// What `org.freedesktop.DBus.Peer.GetMachineId` is answered with.
pub(crate) fn machine_id() -> String {
    ["/etc/machine-id", "/var/lib/dbus/machine-id"]
        .iter()
        .find_map(|p| std::fs::read_to_string(p).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

/// A notice of one of the room's own applications (`crate::notices::post_own`), on the same card.
pub fn post_own(key: &str, words: String) {
    let (over, displaced) = {
        let mut state = STATE.lock().unwrap();
        let now = Instant::now();
        let over = state.expire(now);
        let posted = state.card.post(key, words, crate::notices::GLANCE, now);
        if let Some(old) = &posted.displaced {
            state.card.forget(old);
        }
        (over, posted.displaced)
    };
    has_expired(over);
    // The notification it pushed off the card is over, as `Notify` tells one (its key is not a
    // number of this server's when it was another own notice, and then nothing is said).
    if let Some(old) = displaced {
        closed(id_of(&old), 1);
    }
}

/// `Notify`: put it on the card, in place of whatever was there.
fn notify(m: &Msg) -> Result<u32, (&'static str, String)> {
    let invalid = |e: String| ("org.freedesktop.DBus.Error.InvalidArgs", e);
    if m.signature != "susssasa{sv}i" {
        return Err(invalid(format!("Notify takes susssasa{{sv}}i, not {}", m.signature)));
    }
    let n = read_notify(m).map_err(invalid)?;
    let text = card(&n.app, &n.summary, &n.body);
    let default_action = n.actions.chunks(2).any(|pair| pair[0] == "default");
    let (id, over, posted) = {
        let mut state = STATE.lock().unwrap();
        let id = if n.replaces != 0 {
            state.last_id = state.last_id.max(n.replaces);
            n.replaces
        } else {
            state.last_id = state.last_id.checked_add(1).unwrap_or(1);
            state.last_id
        };
        let now = Instant::now();
        let over = state.expire_for(id, now);
        let posted = state.card.post(&id.to_string(), text, lasting(n.timeout), now);
        if let Some(old) = &posted.displaced {
            state.card.forget(old);
        }
        if posted.shown {
            state.default_action = default_action.then_some(id);
        }
        (id, over, posted)
    };
    log::info!("notification {id} from {:?}", n.app);
    has_expired(over);
    // The one it pushed off the card is over, as far as its application need know.
    if let Some(old) = posted.displaced {
        closed(id_of(&old), 1);
    }
    if !posted.shown {
        // Nothing to show: over as soon as it began.
        closed(id, 1);
    }
    Ok(id)
}

fn close(m: &Msg) -> Result<(), (&'static str, String)> {
    let id = R::new(&m.body, m.big).u32().map_err(|e| ("org.freedesktop.DBus.Error.InvalidArgs", e))?;
    if STATE.lock().unwrap().card.remove(&id.to_string()) {
        closed(id, 3);
    }
    Ok(())
}

/// `Notify`'s arguments, as far as the card needs them.
#[derive(Debug, PartialEq)]
struct Notify {
    app: String,
    replaces: u32,
    summary: String,
    body: String,
    actions: Vec<String>,
    timeout: i32,
}

fn read_notify(m: &Msg) -> Result<Notify, String> {
    let mut r = R::new(&m.body, m.big);
    let app = r.s()?;
    let replaces = r.u32()?;
    let _icon = r.s()?;
    let summary = r.s()?;
    let text = r.s()?;
    let length = r.u32()? as usize;
    r.align(4)?;
    let end = r.p + length;
    let mut actions = Vec::new();
    while r.p < end {
        actions.push(r.s()?);
    }
    if r.p != end {
        return Err("the actions run past their array".into());
    }
    // The hints: an urgency, a category, perhaps a picture. None of them changes a card of text. One that
    // ends among them stays for as long as one that leaves it to the server.
    let timeout = match r.skip(b"a{sv}").and_then(|()| r.i32()) {
        Err(_) if m.cut => -1,
        timeout => timeout?,
    };
    Ok(Notify { app, replaces, summary, body: text, actions, timeout })
}

/// How long a notification stays, from what it asked for.
fn lasting(expire_ms: i32) -> Duration {
    match expire_ms {
        i32::MIN..=-1 => DEFAULT_FOR,
        0 => NEVER_FOR,
        ms => Duration::from_millis(ms as u64).clamp(SHORTEST, LONGEST),
    }
}

// --- the wire ---

/// A message, as far as this needs one.
#[derive(Debug, Default)]
pub(crate) struct Msg {
    pub(crate) kind: u8,
    pub(crate) flags: u8,
    pub(crate) serial: u32,
    pub(crate) path: Option<String>,
    pub(crate) interface: Option<String>,
    pub(crate) member: Option<String>,
    pub(crate) error: Option<String>,
    pub(crate) reply_serial: Option<u32>,
    pub(crate) sender: Option<String>,
    pub(crate) signature: String,
    pub(crate) body: Vec<u8>,
    /// Whether its sender wrote it big-endian. Everything this writes is little-endian.
    pub(crate) big: bool,
    /// Whether it was longer than is read ([`Conn::reading_at_most`]), and `body` is only its beginning.
    pub(crate) cut: bool,
    /// The descriptors that came with it, on a connection that takes them ([`Conn::reading_by`]).
    #[allow(dead_code)]
    pub(crate) descriptors: Vec<Came>,
}

impl Msg {
    /// Whether the bus itself sent this. **It says so itself of every message, and nobody else can say
    /// it**: `sender` is the bus's to write, and its name can be no connection's. An answer from it is
    /// told so from one that anybody else on the bus made up, under the number the question had.
    pub(crate) fn from_the_bus(&self) -> bool {
        self.sender.as_deref() == Some(BUS)
    }
}

#[derive(Default)]
pub(crate) struct Header<'a> {
    pub(crate) path: Option<&'a str>,
    pub(crate) interface: Option<&'a str>,
    pub(crate) member: Option<&'a str>,
    pub(crate) error: Option<&'a str>,
    pub(crate) reply_serial: Option<u32>,
    pub(crate) destination: Option<&'a str>,
    /// For a test that plays the bus. The bus writes its own over whatever a connection says here.
    pub(crate) sender: Option<&'a str>,
    /// How many descriptors go with it, or a bus hands on none.
    pub(crate) descriptors: u32,
}

pub(crate) fn encode(kind: u8, flags: u8, serial: u32, h: &Header, signature: &str, body: &[u8]) -> Vec<u8> {
    fn field(w: &mut W, code: u8, signature: &str, put: impl FnOnce(&mut W)) {
        w.pad(8);
        w.y(code);
        w.g(signature);
        put(w);
    }
    let mut w = W::default();
    w.y(b'l');
    w.y(kind);
    w.y(flags);
    w.y(1);
    w.u(body.len() as u32);
    w.u(serial);
    w.array(8, |w| {
        if let Some(v) = h.path {
            field(w, 1, "o", |w| w.s(v));
        }
        if let Some(v) = h.interface {
            field(w, 2, "s", |w| w.s(v));
        }
        if let Some(v) = h.member {
            field(w, 3, "s", |w| w.s(v));
        }
        if let Some(v) = h.error {
            field(w, 4, "s", |w| w.s(v));
        }
        if let Some(v) = h.reply_serial {
            field(w, 5, "u", |w| w.u(v));
        }
        if let Some(v) = h.destination {
            field(w, 6, "s", |w| w.s(v));
        }
        if let Some(v) = h.sender {
            field(w, 7, "s", |w| w.s(v));
        }
        if !signature.is_empty() {
            field(w, 8, "g", |w| w.g(signature));
        }
        if h.descriptors > 0 {
            field(w, 9, "u", |w| w.u(h.descriptors));
        }
    });
    w.pad(8);
    w.b.extend_from_slice(body);
    w.b
}

fn round8(n: usize) -> usize {
    n.div_ceil(8) * 8
}

/// The longest message that anybody may send (the specification's), and how much longer one may be that
/// a bus hands on: it writes the sender's name into it, and whatever else it comes to think of. One that
/// is sent as long as it may be arrives longer.
const LONGEST_MESSAGE: usize = 1 << 27;
const WRITTEN_IN: usize = 1 << 16;

/// How long the message at the start of `bytes` is, once its fixed part has arrived: its header, with
/// what fills it up to the body, and all of it. An error only for what can be the beginning of none, and
/// then nobody knows where the next one begins either.
fn frame(bytes: &[u8]) -> io::Result<Option<(usize, usize)>> {
    if bytes.len() < 16 {
        return Ok(None);
    }
    let big = match bytes[0] {
        b'l' => false,
        b'B' => true,
        _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "not a D-Bus message")),
    };
    let word = |at: usize| {
        let b = [bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]];
        if big { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) }
    };
    let head = round8(16 + word(12) as usize);
    let total = head + word(4) as usize;
    if total > LONGEST_MESSAGE + WRITTEN_IN {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "a message longer than any bus hands on"));
    }
    Ok(Some((head, total)))
}

/// A message, whole or as much of its body as is there.
fn parse(bytes: &[u8]) -> Result<Msg, String> {
    let big = bytes[0] == b'B';
    let mut r = R { b: bytes, p: 4, big };
    let body_len = r.u32()? as usize;
    let serial = r.u32()?;
    let fields_len = r.u32()? as usize;
    let end = 16 + fields_len;
    let mut m = Msg { kind: bytes[1], flags: bytes[2], serial, big, ..Msg::default() };
    let mut f = R { b: bytes.get(..end).ok_or("short header")?, p: 16, big };
    while f.p < end {
        f.align(8)?;
        let code = f.y()?;
        let signature = f.g()?;
        match (code, signature.as_str()) {
            (1, "o") => m.path = Some(f.s()?),
            (2, "s") => m.interface = Some(f.s()?),
            (3, "s") => m.member = Some(f.s()?),
            (4, "s") => m.error = Some(f.s()?),
            (5, "u") => m.reply_serial = Some(f.u32()?),
            (7, "s") => m.sender = Some(f.s()?),
            (8, "g") => m.signature = f.g()?,
            _ => f.skip(signature.as_bytes())?,
        }
    }
    let body = bytes.get(round8(end)..).ok_or("short header")?;
    m.cut = body.len() < body_len;
    m.body = body[..body_len.min(body.len())].to_vec();
    Ok(m)
}

/// Where a bus's socket is.
pub(crate) enum Target {
    Path(PathBuf),
    Abstract(Vec<u8>),
}

/// Where the session bus may be: every `unix:` address in `DBUS_SESSION_BUS_ADDRESS`, in order,
/// or failing any, the usual socket in the runtime folder.
pub(crate) fn session_bus() -> Vec<Target> {
    let address = std::env::var("DBUS_SESSION_BUS_ADDRESS").ok();
    let runtime = std::env::var("XDG_RUNTIME_DIR").ok();
    targets(address.as_deref(), runtime.as_deref())
}

/// And the system bus (`wifi_awake`, and the host's).
pub(crate) fn system_bus() -> Vec<Target> {
    let address = std::env::var("DBUS_SYSTEM_BUS_ADDRESS").unwrap_or_else(|_| "unix:path=/run/dbus/system_bus_socket".into());
    targets(Some(&address), None)
}

/// The same of somebody else's `DBUS_SESSION_BUS_ADDRESS` and runtime folder.
pub(crate) fn targets(address: Option<&str>, runtime: Option<&str>) -> Vec<Target> {
    use std::os::unix::ffi::OsStrExt;
    let mut found = Vec::new();
    for entry in address.unwrap_or_default().split(';') {
        let Some(rest) = entry.strip_prefix("unix:") else { continue };
        for pair in rest.split(',') {
            match pair.split_once('=') {
                Some(("path", v)) => found.push(Target::Path(std::ffi::OsStr::from_bytes(&unescape(v)).into())),
                Some(("abstract", v)) => found.push(Target::Abstract(unescape(v))),
                _ => {}
            }
        }
    }
    if found.is_empty() {
        if let Some(runtime) = runtime {
            found.push(Target::Path(PathBuf::from(runtime).join("bus")));
        }
    }
    found
}

/// A D-Bus address's value, its `%xx` escapes undone.
fn unescape(value: &str) -> Vec<u8> {
    let b = value.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("x"), 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// A descriptor that came with a message. **It is somebody else's, and closing one may take as long as they
/// like.** So where nobody takes it out of this it is given to whoever reads for this connection
/// ([`Conn::reading_by`]), to be closed where that keeps nobody. The host's alone, as they are.
#[derive(Debug)]
pub(crate) struct Came(Option<OwnedFd>, fn(OwnedFd));

#[allow(dead_code)]
impl Came {
    pub(crate) fn new(descriptor: OwnedFd, close: fn(OwnedFd)) -> Came {
        Came(Some(descriptor), close)
    }

    pub(crate) fn take(mut self) -> Option<OwnedFd> {
        self.0.take()
    }
}

impl Drop for Came {
    fn drop(&mut self) {
        if let Some(descriptor) = self.0.take() {
            self.1(descriptor);
        }
    }
}

/// Reads what has arrived on a stream: how much, and the descriptors that came with it.
pub(crate) type Reader = fn(&UnixStream, &mut [u8]) -> io::Result<(usize, Vec<Came>)>;

/// How much is read at once.
const ROOM: usize = 16 * 1024;

/// Whatever descriptors came the system closes.
fn read_plainly(mut stream: &UnixStream, buffer: &mut [u8]) -> io::Result<(usize, Vec<Came>)> {
    Ok((stream.read(buffer)?, Vec::new()))
}

/// The connection's reading side, and what has arrived of a message not yet whole.
pub(crate) struct Conn {
    pub(crate) stream: UnixStream,
    inbox: Vec<u8>,
    /// The longest message that is read whole.
    longest: usize,
    /// How much is still to come of one that was longer, to be passed over.
    passing: usize,
    read: Reader,
    /// The descriptors that came with what is in `inbox`, each with how long that was with all it came
    /// with. **It is the message's that the last byte of that is in**: a bus sends each message by
    /// itself, and the system lets nothing sent after a descriptor be read together with it. (No count is
    /// kept of how many a message says it has: whoever got it wrong would have their own taken for the
    /// next one's.)
    came: Vec<(usize, Came)>,
}

impl Conn {
    pub(crate) fn over(stream: UnixStream) -> Conn {
        Conn { stream, inbox: Vec::new(), longest: LONGEST_MESSAGE, passing: 0, read: read_plainly, came: Vec::new() }
    }

    /// Of a message only this much is read, and the rest passed over as it comes ([`Msg::cut`]): so that
    /// what somebody else sends takes no more memory than this, and whoever sent it can still be told that
    /// it is too long. One whose header alone is longer is passed over whole, and is a message of no kind:
    /// nothing real has such a header, and who sent it is in the part that is not read.
    pub(crate) fn reading_at_most(mut self, longest: usize) -> Conn {
        self.longest = longest;
        self
    }

    /// Read by this, which takes descriptors. The host's alone: the room is sent none it knows of.
    #[allow(dead_code)]
    pub(crate) fn reading_by(mut self, read: Reader) -> Conn {
        self.read = read;
        self
    }

    /// The session bus, which has five seconds for each of its words.
    pub(crate) fn open() -> io::Result<Conn> {
        Conn::first_of(&session_bus(), |stream| {
            stream.set_read_timeout(Some(Duration::from_secs(5)))?;
            authenticate(stream, false, &|_| false)
        })
    }

    /// The first of these that is there and lets this process in, for which `greet` asks it
    /// ([`authenticate`]).
    pub(crate) fn first_of(targets: &[Target], greet: impl Fn(&UnixStream) -> io::Result<()>) -> io::Result<Conn> {
        let mut last = io::Error::new(io::ErrorKind::NotFound, "no address for the bus");
        for target in targets {
            let stream = match target {
                Target::Path(path) => UnixStream::connect(path),
                Target::Abstract(name) => connect_abstract(name),
            };
            match stream.and_then(|stream| greet(&stream).map(|()| stream)) {
                Ok(stream) => return Ok(Conn::over(stream)),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    /// The next message, or `None` when the stream's read timeout (a second here) passed without one.
    /// **An error is the end of the connection, and nothing that somebody sends over a bus is one**: what is
    /// too long to be read whole is cut, and what cannot be understood is a message of no kind.
    pub(crate) fn next(&mut self) -> io::Result<Option<Msg>> {
        loop {
            let here = self.passing.min(self.inbox.len());
            self.take(here);
            self.passing -= here;
            if let Some((head, total)) = frame(&self.inbox)? {
                if head > self.longest {
                    self.passing = total;
                    return Ok(Some(Msg::default()));
                }
                let read = total.min(self.longest);
                if self.inbox.len() >= read {
                    let (bytes, descriptors) = self.take(read);
                    self.passing = total - read;
                    // Where it ends is known, whatever is in it: the next one is read.
                    return Ok(Some(parse(&bytes).map_or_else(|_| Msg::default(), |m| Msg { descriptors, ..m })));
                }
            }
            let mut buffer = [0u8; ROOM];
            match (self.read)(&self.stream, &mut buffer) {
                Ok((0, _)) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the bus closed the connection")),
                Ok((n, descriptors)) => {
                    self.inbox.extend_from_slice(&buffer[..n]);
                    self.came.extend(descriptors.into_iter().map(|descriptor| (self.inbox.len(), descriptor)));
                }
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => return Ok(None),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }

    /// The first `n` bytes of what has arrived, which are of one message, and the descriptors that came
    /// with it.
    fn take(&mut self, n: usize) -> (Vec<u8>, Vec<Came>) {
        let bytes = self.inbox.drain(..n).collect();
        // What a long one has taken is given back.
        if self.inbox.len() < ROOM && self.inbox.capacity() > 16 * ROOM {
            self.inbox.shrink_to(ROOM);
        }
        let (its, others): (Vec<_>, Vec<_>) = std::mem::take(&mut self.came).into_iter().partition(|(upto, _)| *upto <= n);
        self.came = others.into_iter().map(|(upto, descriptor)| (upto - n, descriptor)).collect();
        (bytes, its.into_iter().map(|(_, descriptor)| descriptor).collect())
    }
}

#[cfg(target_os = "linux")]
fn connect_abstract(name: &[u8]) -> io::Result<UnixStream> {
    use std::os::linux::net::SocketAddrExt;
    UnixStream::connect_addr(&std::os::unix::net::SocketAddr::from_abstract_name(name)?)
}

#[cfg(not(target_os = "linux"))]
fn connect_abstract(_name: &[u8]) -> io::Result<UnixStream> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "abstract sockets are Linux's"))
}

/// The `EXTERNAL` handshake: this process's uid, which the bus checks against the socket's own
/// word for who connected; and whether `descriptors` are taken here ([`Conn::reading_by`]), of which it
/// may not know: it sends none to who has not said so. Where the bus has said nothing for as long as the
/// stream waits for it, `more` says whether it is waited for any longer.
pub(crate) fn authenticate(stream: &UnixStream, descriptors: bool, more: &dyn Fn(&UnixStream) -> bool) -> io::Result<()> {
    let (mut from, mut to) = (stream, stream);
    let mut answer = || -> io::Result<Vec<u8>> {
        let mut line = Vec::new();
        let mut byte = [0u8; 1];
        while !line.ends_with(b"\r\n") {
            match from.read(&mut byte) {
                Ok(0) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the bus closed the connection")),
                Ok(_) if line.len() > 1024 => return Err(io::Error::new(io::ErrorKind::InvalidData, "the bus said nothing sensible")),
                Ok(_) => line.push(byte[0]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                    if !more(stream) {
                        return Err(io::Error::new(io::ErrorKind::TimedOut, "the bus gave no answer"));
                    }
                }
                Err(e) => return Err(e),
            }
        }
        Ok(line)
    };
    // SAFETY: getuid cannot fail and touches no memory.
    let uid = unsafe { libc::getuid() }.to_string();
    let hex: String = uid.bytes().map(|b| format!("{b:02x}")).collect();
    to.write_all(b"\0")?;
    to.write_all(format!("AUTH EXTERNAL {hex}\r\n").as_bytes())?;
    let line = answer()?;
    if !line.starts_with(b"OK ") {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("the bus refused us: {}", String::from_utf8_lossy(&line).trim()),
        ));
    }
    if descriptors {
        // `AGREE_UNIX_FD`, or an error, and then none come.
        to.write_all(b"NEGOTIATE_UNIX_FD\r\n")?;
        answer()?;
    }
    to.write_all(b"BEGIN\r\n")
}

/// Writing, little-endian, each value at its alignment from the start of the message (a body
/// starts on a multiple of 8, so from the body's start is the same).
#[derive(Default)]
pub(crate) struct W {
    pub(crate) b: Vec<u8>,
}

impl W {
    pub(crate) fn pad(&mut self, n: usize) {
        while self.b.len() % n != 0 {
            self.b.push(0);
        }
    }
    fn y(&mut self, v: u8) {
        self.b.push(v);
    }
    pub(crate) fn u(&mut self, v: u32) {
        self.pad(4);
        self.b.extend_from_slice(&v.to_le_bytes());
    }
    #[cfg(test)]
    fn i(&mut self, v: i32) {
        self.u(v as u32);
    }
    pub(crate) fn s(&mut self, v: &str) {
        self.u(v.len() as u32);
        self.b.extend_from_slice(v.as_bytes());
        self.b.push(0);
    }
    pub(crate) fn g(&mut self, v: &str) {
        self.b.push(v.len() as u8);
        self.b.extend_from_slice(v.as_bytes());
        self.b.push(0);
    }
    /// An array: its length in bytes, the padding to its first element (counted out of the
    /// length, and there even when it is empty), then what `elements` writes.
    pub(crate) fn array(&mut self, element_alignment: usize, elements: impl FnOnce(&mut W)) {
        self.pad(4);
        let at = self.b.len();
        self.b.extend_from_slice(&[0; 4]);
        self.pad(element_alignment);
        let start = self.b.len();
        elements(self);
        let length = (self.b.len() - start) as u32;
        self.b[at..at + 4].copy_from_slice(&length.to_le_bytes());
    }
}

/// Reading, in either byte order.
pub(crate) struct R<'a> {
    b: &'a [u8],
    pub(crate) p: usize,
    big: bool,
}

impl<'a> R<'a> {
    pub(crate) fn new(b: &'a [u8], big: bool) -> Self {
        R { b, p: 0, big }
    }
    pub(crate) fn align(&mut self, n: usize) -> Result<(), String> {
        let p = self.p.div_ceil(n) * n;
        if p > self.b.len() {
            return Err("the message ends early".into());
        }
        self.p = p;
        Ok(())
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.p.checked_add(n).filter(|e| *e <= self.b.len()).ok_or("the message ends early")?;
        let part = &self.b[self.p..end];
        self.p = end;
        Ok(part)
    }
    fn y(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    pub(crate) fn u32(&mut self) -> Result<u32, String> {
        self.align(4)?;
        let b: [u8; 4] = self.take(4)?.try_into().unwrap();
        Ok(if self.big { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) })
    }
    fn i32(&mut self) -> Result<i32, String> {
        Ok(self.u32()? as i32)
    }
    pub(crate) fn s(&mut self) -> Result<String, String> {
        let n = self.u32()? as usize;
        let text = String::from_utf8_lossy(self.take(n)?).into_owned();
        self.take(1)?;
        Ok(text)
    }
    pub(crate) fn g(&mut self) -> Result<String, String> {
        let n = self.y()? as usize;
        let text = String::from_utf8_lossy(self.take(n)?).into_owned();
        self.take(1)?;
        Ok(text)
    }

    /// Step over values of these types, without understanding them.
    pub(crate) fn skip(&mut self, signature: &[u8]) -> Result<(), String> {
        let mut at = 0;
        while at < signature.len() {
            at = self.skip_one(signature, at, 0)?;
        }
        Ok(())
    }

    /// Step over one value of the complete type starting at `at`; where the next type starts.
    fn skip_one(&mut self, signature: &[u8], at: usize, depth: u32) -> Result<usize, String> {
        if depth > 64 {
            return Err("types nested too deep".into());
        }
        let c = *signature.get(at).ok_or("the signature ends early")?;
        match c {
            b'y' => {
                self.take(1)?;
            }
            b'n' | b'q' => {
                self.align(2)?;
                self.take(2)?;
            }
            b'b' | b'i' | b'u' | b'h' => {
                self.align(4)?;
                self.take(4)?;
            }
            b'x' | b't' | b'd' => {
                self.align(8)?;
                self.take(8)?;
            }
            b's' | b'o' => {
                self.s()?;
            }
            b'g' => {
                self.g()?;
            }
            b'v' => {
                let inner = self.g()?.into_bytes();
                if self.skip_one(&inner, 0, depth + 1)? != inner.len() {
                    return Err("a variant holds more than one value".into());
                }
            }
            b'a' => {
                // Its length says how far: the elements need not be looked at.
                let length = self.u32()? as usize;
                let element = *signature.get(at + 1).ok_or("an array of nothing")?;
                self.align(alignment(element))?;
                self.take(length)?;
                return end_of(signature, at + 1, depth + 1);
            }
            b'(' | b'{' => {
                let close = if c == b'(' { b')' } else { b'}' };
                self.align(8)?;
                let mut i = at + 1;
                while signature.get(i) != Some(&close) {
                    if i >= signature.len() {
                        return Err("an unclosed struct".into());
                    }
                    i = self.skip_one(signature, i, depth + 1)?;
                }
                return Ok(i + 1);
            }
            _ => return Err(format!("no such type {:?}", c as char)),
        }
        Ok(at + 1)
    }
}

/// Where the complete type starting at `at` ends.
fn end_of(signature: &[u8], at: usize, depth: u32) -> Result<usize, String> {
    if depth > 64 {
        return Err("types nested too deep".into());
    }
    match signature.get(at).ok_or("the signature ends early")? {
        b'a' => end_of(signature, at + 1, depth + 1),
        c @ (b'(' | b'{') => {
            let close = if *c == b'(' { b')' } else { b'}' };
            let mut i = at + 1;
            while signature.get(i) != Some(&close) {
                if i >= signature.len() {
                    return Err("an unclosed struct".into());
                }
                i = end_of(signature, i, depth + 1)?;
            }
            Ok(i + 1)
        }
        _ => Ok(at + 1),
    }
}

fn alignment(c: u8) -> usize {
    match c {
        b'y' | b'g' | b'v' => 1,
        b'n' | b'q' => 2,
        b'x' | b't' | b'd' | b'(' | b'{' => 8,
        _ => 4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Notify`'s body as an application writes it, with a picture among the hints.
    fn notify_body(actions: &[&str], timeout: i32) -> Vec<u8> {
        let mut w = W::default();
        w.s("Firefox");
        w.u(0);
        w.s("firefox");
        w.s("Download finished");
        w.s("film.mkv <b>is</b> ready &amp; waiting");
        w.array(4, |w| {
            for a in actions {
                w.s(a);
            }
        });
        w.array(8, |w| {
            w.pad(8);
            w.s("urgency");
            w.g("y");
            w.y(1);
            w.pad(8);
            w.s("image-data");
            w.g("(iiibiiay)");
            w.pad(8);
            for v in [2, 1, 8] {
                w.i(v);
            }
            w.u(1);
            w.i(8);
            w.i(4);
            w.array(1, |w| w.b.extend_from_slice(&[9; 8]));
            w.pad(8);
            w.s("desktop-entry");
            w.g("s");
            w.s("firefox");
            w.pad(8);
            w.s("x-nested");
            w.g("v");
            w.g("as");
            w.array(4, |w| w.s("deep"));
        });
        w.i(timeout);
        w.b
    }

    /// `Notify` with this much of a body, which had more if it is `cut`.
    fn call(body: &[u8], cut: bool) -> Msg {
        Msg { kind: CALL, body: body.to_vec(), cut, ..Msg::default() }
    }

    #[test]
    fn notify_is_read_past_any_hints() {
        let n = read_notify(&call(&notify_body(&["default", "Open", "later", "Later"], 5000), false)).unwrap();
        assert_eq!(
            n,
            Notify {
                app: "Firefox".into(),
                replaces: 0,
                summary: "Download finished".into(),
                body: "film.mkv <b>is</b> ready &amp; waiting".into(),
                actions: vec!["default".into(), "Open".into(), "later".into(), "Later".into()],
                timeout: 5000,
            }
        );
        let n = read_notify(&call(&notify_body(&[], -1), false)).unwrap();
        assert!(n.actions.is_empty());
        assert_eq!(n.timeout, -1);
    }

    #[test]
    fn a_short_or_wrong_body_is_refused_not_panicked_on() {
        let body = notify_body(&[], 0);
        for end in [0, 3, 20, body.len() - 1] {
            assert!(read_notify(&call(&body[..end], false)).is_err(), "it ends at {end}");
        }
        let mut r = R::new(&[1, 0, 0, 0, 0], false);
        assert!(r.skip(b"(iz)").is_err());
        let mut r = R::new(&[], false);
        assert!(r.skip(b"a{sv").is_err());
    }

    #[test]
    fn a_message_round_trips_through_the_wire() {
        let mut w = W::default();
        w.u(7);
        w.s("default");
        let header = Header {
            path: Some(PATH),
            interface: Some(NAME),
            member: Some("ActionInvoked"),
            reply_serial: Some(41),
            destination: Some(":1.9"),
            ..Header::default()
        };
        let bytes = encode(SIGNAL, 0, 42, &header, "us", &w.b);
        assert_eq!(frame(&bytes[..15]).unwrap(), None);
        assert_eq!(frame(&bytes).unwrap(), Some((bytes.len() - w.b.len(), bytes.len())));
        let m = parse(&bytes).unwrap();
        assert_eq!((m.kind, m.serial, m.reply_serial, m.cut), (SIGNAL, 42, Some(41), false));
        assert_eq!(m.path.as_deref(), Some(PATH));
        assert_eq!(m.interface.as_deref(), Some(NAME));
        assert_eq!(m.member.as_deref(), Some("ActionInvoked"));
        assert_eq!(m.signature, "us");
        let mut r = R::new(&m.body, m.big);
        assert_eq!((r.u32().unwrap(), r.s().unwrap()), (7, "default".to_string()));
        // An empty body has no signature field and nothing after the header.
        let bytes = encode(RETURN, 1, 5, &Header { reply_serial: Some(4), ..Header::default() }, "", &[]);
        assert_eq!(bytes.len() % 8, 0);
        let m = parse(&bytes).unwrap();
        assert!(m.body.is_empty() && m.signature.is_empty());
    }

    #[test]
    fn a_message_is_the_buss_only_where_the_bus_says_so() {
        let from = |sender: Option<&str>| {
            let header = Header { interface: Some(BUS), member: Some("NameLost"), sender, ..Header::default() };
            parse(&encode(SIGNAL, 0, 1, &header, "", &[])).unwrap()
        };
        assert!(from(Some(BUS)).from_the_bus());
        for other in [Some(":1.7"), Some("org.freedesktop.DBus.Local"), Some(""), None] {
            assert!(!from(other).from_the_bus(), "{other:?}");
        }
    }

    #[test]
    fn a_message_too_long_is_passed_over_and_what_follows_it_read() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        let mut conn = Conn::over(ours).reading_at_most(1024);
        let call = |serial: u32, path: &str, body: usize| {
            let header = Header { path: Some(path), member: Some("Notify"), sender: Some(":1.7"), ..Header::default() };
            encode(CALL, 0, serial, &header, "ay", &vec![7; body])
        };
        // One too long in its body, one in its header, and one that is neither, sent in pieces of any size.
        let sent: Vec<u8> = [call(1, "/", 700_000), call(2, &format!("/{}", "a".repeat(700_000)), 9), call(3, "/", 9)].concat();
        let sender = std::thread::spawn(move || {
            for piece in sent.chunks(4097) {
                (&theirs).write_all(piece).unwrap();
            }
            theirs
        });
        let mut heard = Vec::new();
        let mut most = 0;
        let until = Instant::now() + Duration::from_secs(20);
        while heard.len() < 3 {
            assert!(Instant::now() < until, "{heard:?}");
            if let Some(m) = conn.next().unwrap() {
                heard.push((m.kind, m.serial, m.cut, m.sender.is_some(), m.body.len()));
            }
            most = most.max(conn.inbox.capacity());
        }
        // The first is known for whose it is, so that it can be answered, and its beginning is there; the
        // second for nothing at all.
        let head = call(1, "/", 0).len();
        assert_eq!(heard, [(CALL, 1, true, true, 1024 - head), (0, 0, false, false, 0), (CALL, 3, false, true, 9)]);
        assert!(most < 128 * 1024, "{most} bytes were kept of a message that is passed over");
        // Closed, whoever has a copy of it: a program that another test is starting has, for a moment.
        sender.join().unwrap().shutdown(std::net::Shutdown::Both).unwrap();
        assert!(conn.next().is_err(), "and the end of the connection is its end");
    }

    #[test]
    fn nothing_that_a_bus_hands_on_ends_the_connection() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        let mut conn = Conn::over(ours).reading_at_most(1024);
        let ping = |serial: u32| encode(CALL, 0, serial, &Header { member: Some("Ping"), sender: Some(":1.7"), ..Header::default() }, "", &[]);
        // As long as one may be that somebody sends, and the sender's name that the bus has written in.
        let longest = |serial: u32, more: usize| {
            let header = Header { member: Some("M"), sender: Some(":1.7"), ..Header::default() };
            let mut message = encode(CALL, 0, serial, &header, "ay", &[]);
            let body = LONGEST_MESSAGE + more - message.len();
            message[4..8].copy_from_slice(&(body as u32).to_le_bytes());
            (message, body)
        };
        // One whose fields are none, though its length is one: `Ping`'s name runs past the end of them.
        let mut nonsense = ping(4);
        let name = nonsense.windows(4).position(|four| four == b"Ping").unwrap();
        nonsense[name - 4] = 0xff;
        let sender = std::thread::spawn(move || {
            let mut to = &theirs;
            for (serial, more) in [(1, 8), (2, 255 + 16)] {
                let (head, mut left) = longest(serial, more);
                to.write_all(&head).unwrap();
                while left > 0 {
                    let piece = left.min(1 << 20);
                    to.write_all(&vec![0; piece]).unwrap();
                    left -= piece;
                }
                to.write_all(&ping(10 + serial)).unwrap();
            }
            to.write_all(&nonsense).unwrap();
            to.write_all(&ping(14)).unwrap();
            theirs
        });
        let mut heard = Vec::new();
        let until = Instant::now() + Duration::from_secs(60);
        while heard.len() < 6 {
            assert!(Instant::now() < until, "{heard:?}");
            if let Some(m) = conn.next().unwrap() {
                heard.push((m.kind, m.serial, m.cut));
            }
        }
        assert_eq!(heard, [(CALL, 1, true), (CALL, 11, false), (CALL, 2, true), (CALL, 12, false), (0, 0, false), (CALL, 14, false)]);
        // And what can be the beginning of no message is the end: where the next one begins nobody knows.
        let theirs = sender.join().unwrap();
        (&theirs).write_all(&[b'x'; 16]).unwrap();
        assert!(conn.next().is_err());
        for (order, body, fields) in [(b'l', LONGEST_MESSAGE as u32, 2 * WRITTEN_IN as u32), (b'l', u32::MAX, 0), (b'B', u32::MAX, u32::MAX)] {
            let mut head = vec![order, CALL, 0, 1];
            for word in [body, 1, fields] {
                head.extend(if order == b'B' { word.to_be_bytes() } else { word.to_le_bytes() });
            }
            assert!(frame(&head).is_err(), "{body} {fields}");
        }
    }

    /// Held by each test that has a connection to serve on: there is one in a process.
    static SERVES: Mutex<()> = Mutex::new(());

    /// What serving leaves behind, as `serve` has it.
    fn is_over() {
        *WISH.lock().unwrap() = Wish { wanted: false, greeted: false, asking: None };
        *OUT.lock().unwrap() = None;
        OWNED.store(false, Ordering::Relaxed);
    }

    /// The bus, as the test plays it.
    struct Bus(Conn);

    impl Bus {
        fn says(&self, kind: u8, header: Header, signature: &str, body: &[u8]) {
            (&self.0.stream).write_all(&encode(kind, 0, 1, &Header { sender: Some(BUS), ..header }, signature, body)).unwrap();
        }

        /// The next that is asked of it, which gets this for an answer: its name.
        fn asked(&mut self, answer: u32) -> String {
            let m = self.0.next().unwrap().expect("nothing is asked");
            self.says(RETURN, Header { reply_serial: Some(m.serial), ..Header::default() }, "u", &answer.to_le_bytes());
            m.member.unwrap()
        }

        /// Whether nothing is asked of it for a while.
        fn is_left_alone(&mut self) -> bool {
            self.0.stream.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
            let left = self.0.next().unwrap().is_none();
            self.0.stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
            left
        }

        /// The name goes from one to another.
        fn changes_hands(&self, was: &str, is: &str) {
            let told = |member, signature, words: &[&str]| {
                let mut w = W::default();
                words.iter().for_each(|word| w.s(word));
                self.says(SIGNAL, Header { path: Some(BUS_PATH), interface: Some(BUS), member: Some(member), ..Header::default() }, signature, &w.b);
            };
            told("NameOwnerChanged", "sss", &[NAME, was, is]);
            if was == ":1.1" {
                told("NameLost", "s", &[NAME]);
            }
        }
    }

    #[test]
    fn a_host_has_the_name_while_it_knows_of_no_desktop_and_the_room_always() {
        let _alone = SERVES.lock().unwrap_or_else(|e| e.into_inner());
        is_over();
        let serving = || {
            let (ours, theirs) = UnixStream::pair().unwrap();
            theirs.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
            std::thread::spawn(move || session(Conn::over(ours)));
            let mut bus = Bus(Conn::over(theirs));
            assert_eq!([bus.asked(0), bus.asked(0)], ["Hello", "AddMatch"]);
            bus
        };
        // A host, which has not been told yet; and is, that there is none.
        let mut bus = serving();
        assert!(bus.is_left_alone());
        assert!(!left_to_a_desktop(true) && bus.is_left_alone());
        assert!(left_to_a_desktop(false) && !left_to_a_desktop(false));
        assert_eq!(bus.asked(1), "RequestName");
        assert!(bus.is_left_alone() && OWNED.load(Ordering::SeqCst));
        // One comes: let go of. Its server, which asks once, has it; and may start again with nobody in its way.
        assert!(left_to_a_desktop(true));
        assert_eq!(bus.asked(1), "ReleaseName");
        for (was, is) in [(":1.1", ""), ("", ":1.7"), (":1.7", ""), ("", ":1.8")] {
            bus.changes_hands(was, is);
        }
        assert!(bus.is_left_alone() && !OWNED.load(Ordering::SeqCst));
        // It goes, and its server a moment after it.
        assert!(left_to_a_desktop(false));
        assert_eq!(bus.asked(3), "RequestName");
        assert!(bus.is_left_alone());
        bus.changes_hands(":1.8", "");
        assert_eq!(bus.asked(1), "RequestName");
        assert!(bus.is_left_alone() && OWNED.load(Ordering::SeqCst));
        // The room, which is told nothing.
        drop(bus);
        is_over();
        WISH.lock().unwrap().wanted = true;
        assert_eq!(serving().asked(1), "RequestName");
        is_over();
    }

    /// **One whose time is over is told so to its application, whoever finds it over**: another that is posted, a look at the
    /// card, or a press that comes too late for it.
    #[test]
    fn a_notification_whose_time_is_over_is_told_closed_whoever_finds_it() {
        let _alone = SERVES.lock().unwrap_or_else(|e| e.into_inner());
        is_over();
        let (ours, theirs) = UnixStream::pair().unwrap();
        theirs.set_read_timeout(Some(Duration::from_millis(1))).unwrap();
        *OUT.lock().unwrap() = Some(ours);
        let mut bus = Conn::over(theirs);
        let mut told = || {
            let mut told = Vec::new();
            while let Some(m) = bus.next().unwrap() {
                let mut body = R::new(&m.body, m.big);
                told.push((m.member.unwrap(), body.u32().unwrap(), body.u32().unwrap_or(0)));
            }
            told
        };
        let is_closed = |id, why| ("NotificationClosed".to_string(), id, why);
        // On the card for no longer than that.
        let on_for = |id: u32, lasting: Duration| {
            let mut state = STATE.lock().unwrap();
            state.card.clear();
            state.card.post(&id.to_string(), format!("number {id}"), lasting, Instant::now());
            state.default_action = Some(id);
        };
        let notify_of = |body: &[u8]| notify(&Msg { signature: "susssasa{sv}i".into(), ..call(body, false) }).unwrap();
        STATE.lock().unwrap().last_id = 900;
        on_for(900, Duration::ZERO);
        let next = notify_of(&notify_body(&[], 5000));
        assert_eq!(told(), [is_closed(900, 1)], "by another application's");
        assert!(notice().contains("Download finished"));
        on_for(next, Duration::ZERO);
        post_own("own:a test", "a word".into());
        assert_eq!(told(), [is_closed(next, 1)], "by the room's own");
        on_for(903, Duration::ZERO);
        pressed();
        assert_eq!(told(), [is_closed(903, 1)], "by a press, which is not its own");
        // Said again under its number, it is not over.
        on_for(904, Duration::ZERO);
        let mut again = W::default();
        again.s("Firefox");
        again.u(904);
        ["", "Half of it", ""].iter().for_each(|word| again.s(word));
        again.array(4, |_| {});
        again.array(8, |_| {});
        again.i(5000);
        assert_eq!(notify_of(&again.b), 904);
        assert_eq!(told(), []);
        // Looked at, the moment it is over whichever that is.
        let mut times = Vec::new();
        for id in 1000..6000 {
            on_for(id, Duration::from_nanos(u64::from(id % 50) * 20));
            while !notice().is_empty() {}
            times.push(told());
        }
        let wrong = times.iter().zip(1000..).filter(|(told, id)| **told != [is_closed(*id, 1)]).count();
        assert_eq!(wrong, 0, "by a look, of 5000");
        STATE.lock().unwrap().card.clear();
        is_over();
    }

    /// Somebody asks and reads no answer, until the bus takes no more of them.
    #[test]
    fn a_bus_that_takes_nothing_more_is_not_waited_for_without_end() {
        let _alone = SERVES.lock().unwrap_or_else(|e| e.into_inner());
        is_over();
        let (ours, theirs) = UnixStream::pair().unwrap();
        let (gone, until) = std::sync::mpsc::channel();
        let bus = std::thread::spawn(move || {
            let mut to = &theirs;
            let header = Header { interface: Some(NAME), member: Some("GetServerInformation"), sender: Some(":1.7"), ..Header::default() };
            // The answers to `Hello` and `RequestName`, whichever numbers they have, and then what is asked.
            for serial in (1..1000).chain(std::iter::repeat(0)) {
                let answer = Header { reply_serial: Some(serial), sender: Some(BUS), ..Header::default() };
                let message = if serial > 0 { encode(RETURN, 0, serial, &answer, "u", &1u32.to_le_bytes()) } else { encode(CALL, 0, 1, &header, "", &[]) };
                if to.write_all(&message).is_err() {
                    break;
                }
            }
            theirs
        });
        std::thread::spawn(move || gone.send(session(Conn::over(ours)).is_err()));
        assert_eq!(until.recv_timeout(Duration::from_secs(20)), Ok(true), "the connection is not over");
        let theirs = bus.join().unwrap();
        // What it was told ends in the middle of a word, maybe, and there is an end.
        theirs.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        std::io::copy(&mut &theirs, &mut std::io::sink()).unwrap();
        is_over();
    }

    #[test]
    fn a_notification_with_a_picture_too_long_to_read_is_shown_all_the_same() {
        // What the card shows comes before the picture, and how long it stays after it.
        let body = notify_body(&["default", "Open"], 5000);
        let picture = body.windows(10).position(|ten| ten == b"image-data").unwrap() + 40;
        let n = read_notify(&call(&body[..picture], true)).unwrap();
        assert_eq!((n.app.as_str(), n.summary.as_str(), n.actions.len(), n.timeout), ("Firefox", "Download finished", 2, -1));
        // But for one that is as long before that.
        assert!(read_notify(&call(&body[..60], true)).is_err());
    }

    #[test]
    fn a_big_endian_message_is_read() {
        // A method call, serial 3, member "Ping", no body, written big-endian by hand.
        let mut b = vec![b'B', CALL, 0, 1, 0, 0, 0, 0, 0, 0, 0, 3];
        let mut fields = vec![3, 1, b's', 0, 0, 0, 0, 4];
        fields.extend_from_slice(b"Ping\0");
        b.extend_from_slice(&(fields.len() as u32).to_be_bytes());
        b.extend_from_slice(&fields);
        while b.len() % 8 != 0 {
            b.push(0);
        }
        assert_eq!(frame(&b).unwrap(), Some((b.len(), b.len())));
        let m = parse(&b).unwrap();
        assert!(m.big);
        assert_eq!((m.kind, m.serial, m.member.as_deref()), (CALL, 3, Some("Ping")));
        let mut r = R::new(&[0, 0, 1, 2, 0, 0, 0, 2, b'h', b'i', 0], true);
        assert_eq!(r.u32().unwrap(), 258);
        assert_eq!(r.s().unwrap(), "hi");
    }

    #[test]
    fn how_long_a_card_stays() {
        assert_eq!(lasting(-1), DEFAULT_FOR);
        assert_eq!(lasting(-5), DEFAULT_FOR);
        assert_eq!(lasting(0), NEVER_FOR);
        assert_eq!(lasting(100), SHORTEST);
        assert_eq!(lasting(5000), Duration::from_secs(5));
        assert_eq!(lasting(i32::MAX), LONGEST);
    }

    #[test]
    fn the_bus_is_found_where_its_address_says() {
        let found = targets(Some("unix:abstract=/tmp/dbus-x,guid=1234;unix:path=/run/user/1000/my%20bus;tcp:host=x"), Some("/run/user/1000"));
        assert!(matches!(&found[0], Target::Abstract(n) if n == b"/tmp/dbus-x"));
        assert!(matches!(&found[1], Target::Path(p) if p == std::path::Path::new("/run/user/1000/my bus")));
        assert_eq!(found.len(), 2);
        let found = targets(None, Some("/run/user/1000"));
        assert!(matches!(&found[0], Target::Path(p) if p == std::path::Path::new("/run/user/1000/bus")));
        assert!(targets(Some("tcp:host=x"), None).is_empty());
        assert_eq!(unescape("a%2fb%zz%4"), b"a/b%zz%4");
    }

    /// Against a real bus, with nothing but this module: run with a private bus's address in
    /// `DBUS_SESSION_BUS_ADDRESS` and `--ignored --nocapture`, and send it notifications. It
    /// prints each card as it changes and presses any card that says "press me".
    #[test]
    #[ignore]
    fn serves_a_real_bus() {
        let _ = env_logger::builder().is_test(true).filter_level(log::LevelFilter::Info).try_init();
        start();
        let secs: u64 = std::env::var("SPATIAND_NOTIFY_TEST_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(30);
        let until = Instant::now() + Duration::from_secs(secs);
        let mut was = String::new();
        while Instant::now() < until {
            let now = notice();
            if now != was {
                eprintln!("card: {now:?} (showing {})", showing());
                if now.contains("press me") {
                    pressed();
                }
                was = now;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}
