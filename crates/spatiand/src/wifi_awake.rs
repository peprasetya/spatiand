//! The Wi-Fi kept out of its power saving while the room runs.
//!
//! The owner, 2027-01-01, of the Steam Deck in the room: now and then its Wi-Fi goes to sleep, and the
//! round trips with it; with the power saving switched off they stayed under 100 ms. Saving power, a
//! Wi-Fi card sleeps between an access point's beacons and is told only then that something has come:
//! the picture, the sound and a game's packets arrive late and all at once. On the phone the room has
//! held Android's own lock against it for long (`MainActivity.wifiLock`).
//!
//! **What is asked is SteamOS's own switch**, the one under Settings, Developer, "Wi-Fi power
//! management": `WifiPowerManagementState` of its manager on the *session* bus (1: saving, 0: not). The
//! manager has a part that runs as root and does it there, for anybody who is logged in: `iw dev ... set
//! power_save` on every Wi-Fi card, and NetworkManager told the same for every network joined from then
//! on. Nothing here is root's, and no program is started.
//!
//! **SteamOS keeps what is set, over a restart too.** So what was found is noted in a file before it is
//! changed, and the file goes when it has been given back. A room that died leaves the power saving off,
//! which costs some battery and no connection; the next one finds the note, and gives back what the first
//! had found.
//!
//! **Whoever changes it while the room runs has the last word.** The manager tells of every change that is
//! asked of it. Where it is switched on by anybody else, the room leaves it alone from then on, and gives
//! nothing back at its end either.
//!
//! **Nothing here is on a timer.** The thread sleeps until one of the two buses says something: the manager
//! a change, or NetworkManager that a device has joined a network, after which it is looked whether the
//! card saves power again.
//!
//! **Another Linux has no such switch that a user may turn.** NetworkManager has the setting
//! (`802-11-wireless.powersave`), reads it only as a network is joined, and refuses it for a connection
//! that is up (`Device.Reapply`; `can_reapply_change` in its `nm-device-wifi.c`, the same in 1.44, 1.54 and
//! what comes after); the kernel takes it from root alone. To cut the connection as the room starts, or to
//! rewrite somebody's saved network, is not the room's to do. So there it is left as it is, with a line in
//! the log; docs/state.md has the command with which its owner sets it once.
//!
//! **A host can use this file too**, by path, as it does `notifications`: [`start`] with a note of its own.

use std::collections::VecDeque;
use std::io::{self, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

use crate::notifications::{authenticate, encode, session_bus, system_bus, Conn, Header, Msg, Target, BUS, BUS_PATH, CALL, ERROR, R, RETURN, SIGNAL, W};

const MANAGER: &str = "com.steampowered.SteamOSManager1";
const MANAGER_PATH: &str = "/com/steampowered/SteamOSManager1";
const SWITCH: &str = "com.steampowered.SteamOSManager1.WifiPowerManagement1";
const STATE: &str = "WifiPowerManagementState";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const NETWORK_DEVICE: &str = "org.freedesktop.NetworkManager.Device";
/// NetworkManager's word for a device that is connected (`NM_DEVICE_STATE_ACTIVATED`).
const JOINED: u32 = 100;

/// How long the manager has for an answer. It starts two programs for one, and may have to be started itself.
const ANSWERS: Duration = Duration::from_secs(10);
/// How long the room's end waits for it to be given back. What is not done by then the next room does.
const ENDS: Duration = Duration::from_secs(2);

/// Where the room notes that the power saving was on.
pub fn note() -> PathBuf {
    spatiand_track::config::config_dir().join("wifi-saved-power")
}

/// The power saving is off for as long as this is there.
pub struct Awake {
    stop: Option<UnixStream>,
    done: Receiver<()>,
}

/// Switch it off, on a thread of its own, until what is returned is dropped.
pub fn start(note: PathBuf) -> Option<Awake> {
    start_on(session_bus(), system_bus(), note)
}

fn start_on(session: Vec<Target>, system: Vec<Target>, note: PathBuf) -> Option<Awake> {
    let (stop, stopped) = UnixStream::pair().ok()?;
    let (end, done) = channel();
    std::thread::Builder::new()
        .name("wifi-awake".into())
        .spawn(move || {
            if let Err(why) = keep(&session, &system, &note, &stopped) {
                log::info!("Wi-Fi: its power saving is left as it is ({why})");
            }
            let _ = end.send(());
        })
        .ok()?;
    Some(Awake { stop: Some(stop), done })
}

impl Awake {
    /// Given back as it was found, where it still is what this made it. Waited for, but not for long.
    pub fn give_back(&mut self) {
        // The thread hears that its other end has gone.
        if self.stop.take().is_some() && self.done.recv_timeout(ENDS) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
            log::warn!("Wi-Fi: no answer yet about its power saving; what is not given back now, the next room gives back");
        }
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        self.give_back();
    }
}

// --- what is done when ---

/// What is known of the power saving, and whose it is.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Hold {
    /// Not seen yet: there is no Wi-Fi card, or it is switched off.
    Unseen,
    /// Kept off here. `owed`: it was on before.
    Ours { owed: bool },
    /// Somebody switched it on while the room ran: theirs.
    Theirs,
}

/// What the end does.
#[derive(Debug, PartialEq)]
enum End {
    Nothing,
    /// It is on already: only the note goes.
    Forget,
    GiveBack,
}

impl Hold {
    /// It was looked at, at the start or after a network was joined: whether it is to be switched off now.
    /// `noted`: a room before this one switched it off and never gave it back.
    fn seen(&mut self, saving: bool, noted: bool) -> bool {
        if *self == Hold::Unseen {
            *self = Hold::Ours { owed: saving || noted };
        }
        saving && *self != Hold::Theirs
    }

    /// The manager says that it was set to this. On is never set here before the end: whether somebody
    /// else has taken it just now.
    fn set_by_anybody(&mut self, saving: bool) -> bool {
        let taken = saving && matches!(self, Hold::Ours { .. });
        if taken {
            *self = Hold::Theirs;
        }
        taken
    }

    fn end(self, saving: bool) -> End {
        match self {
            Hold::Ours { owed: true } if saving => End::Forget,
            Hold::Ours { owed: true } => End::GiveBack,
            _ => End::Nothing,
        }
    }
}

// --- the thread ---

/// Until `stopped` ends. An error where there is no such switch here.
fn keep(session: &[Target], system: &[Target], note: &Path, stopped: &UnixStream) -> Result<(), String> {
    let mut manager = Bus::open(session).map_err(|e| format!("no session bus: {e}"))?;
    manager.follow(&format!("type='signal',sender='{MANAGER}',path='{MANAGER_PATH}',interface='{PROPERTIES}',member='PropertiesChanged',arg0='{SWITCH}'"));
    let mut hold = Hold::Unseen;
    match look(&mut manager, &mut hold, note) {
        Err(No::Switch(why)) => return Err(why),
        Err(No::Answer(why)) => log::info!("Wi-Fi: nothing known of its power saving yet ({why})"),
        Ok(()) if hold == (Hold::Ours { owed: false }) => log::info!("Wi-Fi: its power saving is off already"),
        Ok(()) => log::info!("Wi-Fi: its power saving is off while this runs, and on again after"),
    }
    let mut networks = Bus::open(system).map_err(|e| log::info!("Wi-Fi: no system bus ({e}); a network joined anew is not heard of")).ok();
    if let Some(networks) = networks.as_mut() {
        networks.follow(&format!("type='signal',sender='org.freedesktop.NetworkManager',interface='{NETWORK_DEVICE}',member='StateChanged'"));
    }

    loop {
        // The manager first: who switched it on is known before the card is looked at again.
        while let Some(said) = manager.signal().map_err(|e| format!("the session bus went away: {e}"))? {
            if changed(&said).is_some_and(|saving| hold.set_by_anybody(saving)) {
                let _ = std::fs::remove_file(note);
                log::info!("Wi-Fi: its power saving was switched on by somebody else, and stays so");
            }
        }
        let mut joined = false;
        while let Some(bus) = networks.as_mut() {
            match bus.signal() {
                Ok(Some(said)) => joined |= has_joined(&said),
                Ok(None) => break,
                Err(_) => networks = None,
            }
        }
        if joined {
            let was = hold;
            match look(&mut manager, &mut hold, note) {
                Ok(()) if was == Hold::Unseen => log::info!("Wi-Fi: there now; its power saving is off while this runs"),
                Ok(()) => {}
                Err(No::Switch(why) | No::Answer(why)) => log::debug!("Wi-Fi: not looked at after a network was joined ({why})"),
            }
            // What the manager said meanwhile lies here and wakes nobody.
            continue;
        }
        let of = |bus: &Bus| bus.conn.stream.as_raw_fd();
        let ready = wait(&[stopped.as_raw_fd(), of(&manager), networks.as_ref().map_or(-1, of)], None).map_err(|e| e.to_string())?;
        if ready[0] {
            break;
        }
    }

    // What was still unread of the manager's counts too.
    while let Ok(Some(said)) = manager.signal() {
        if changed(&said).is_some_and(|saving| hold.set_by_anybody(saving)) {
            let _ = std::fs::remove_file(note);
        }
    }
    if !matches!(hold, Hold::Ours { owed: true }) {
        return Ok(());
    }
    let given = saving(&mut manager).and_then(|now| match hold.end(now) {
        End::GiveBack => set(&mut manager, true).map(|()| log::info!("Wi-Fi: its power saving is on again, as it was found")),
        End::Forget | End::Nothing => Ok(()),
    });
    match given {
        Ok(()) => {
            let _ = std::fs::remove_file(note);
        }
        Err(No::Switch(why) | No::Answer(why)) => log::warn!("Wi-Fi: its power saving was not given back ({why}); the next room does it"),
    }
    Ok(())
}

/// Look, and switch it off where it is on and ours to switch.
fn look(manager: &mut Bus, hold: &mut Hold, note: &Path) -> Result<(), No> {
    let now = saving(manager)?;
    if !hold.seen(now, note.exists()) {
        return Ok(());
    }
    // Before it is changed: whatever happens to this process, it is known what was found.
    if *hold == (Hold::Ours { owed: true }) {
        if let Some(folder) = note.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        if let Err(e) = std::fs::write(note, "The Wi-Fi's power saving was on when Spatiand switched it off. It is switched on again as Spatiand ends.\n") {
            log::warn!("Wi-Fi: {} cannot be written ({e})", note.display());
        }
    }
    set(manager, false).inspect_err(|no| {
        // Refused for good: nothing was changed.
        if matches!(no, No::Switch(_)) {
            let _ = std::fs::remove_file(note);
        }
    })
}

/// Why it is not known, or not set.
#[derive(Debug)]
enum No {
    /// There is no such switch here, and there will be none.
    Switch(String),
    /// Not now: no Wi-Fi card, or no answer.
    Answer(String),
}

fn saving(manager: &mut Bus) -> Result<bool, No> {
    let mut body = W::default();
    body.s(SWITCH);
    body.s(STATE);
    let said = manager.ask(MANAGER, MANAGER_PATH, PROPERTIES, "Get", "ss", &body.b)?;
    let mut r = R::new(&said.body, said.big);
    match (r.g().as_deref(), r.u32()) {
        (Ok("u"), Ok(state)) => Ok(state != 0),
        _ => Err(No::Switch("the manager's answer is not understood".into())),
    }
}

fn set(manager: &mut Bus, saving: bool) -> Result<(), No> {
    let mut body = W::default();
    body.s(SWITCH);
    body.s(STATE);
    body.g("u");
    body.u(saving.into());
    manager.ask(MANAGER, MANAGER_PATH, PROPERTIES, "Set", "ssv", &body.b).map(|_| ())
}

/// What the manager says it was set to, if this says so.
fn changed(said: &Msg) -> Option<bool> {
    if said.interface.as_deref() != Some(PROPERTIES) || said.member.as_deref() != Some("PropertiesChanged") {
        return None;
    }
    let read = || -> Result<Option<bool>, String> {
        let mut r = R::new(&said.body, said.big);
        if r.s()? != SWITCH {
            return Ok(None);
        }
        let length = r.u32()? as usize;
        r.align(8)?;
        let end = r.p + length;
        while r.p < end {
            r.align(8)?;
            let (name, signature) = (r.s()?, r.g()?);
            if name == STATE && signature == "u" {
                return Ok(Some(r.u32()? != 0));
            }
            r.skip(signature.as_bytes())?;
        }
        Ok(None)
    };
    read().ok().flatten()
}

fn has_joined(said: &Msg) -> bool {
    said.interface.as_deref() == Some(NETWORK_DEVICE)
        && said.member.as_deref() == Some("StateChanged")
        && R::new(&said.body, said.big).u32() == Ok(JOINED)
}

/// One connection to a bus. (An answer counts by its number alone. Who could make one up is a program of the same
/// user's on their own session bus, which may turn the switch itself.)
struct Bus {
    conn: Conn,
    serial: u32,
    /// Signals that came while an answer was waited for.
    heard: VecDeque<Msg>,
}

impl Bus {
    fn open(targets: &[Target]) -> io::Result<Bus> {
        let conn = Conn::first_of(targets, |stream| {
            stream.set_read_timeout(Some(Duration::from_secs(5)))?;
            authenticate(stream, false, &|_| false)
        })?;
        conn.stream.set_nonblocking(true)?;
        let mut bus = Bus { conn, serial: 0, heard: VecDeque::new() };
        match bus.ask(BUS, BUS_PATH, BUS, "Hello", "", &[]) {
            Ok(_) => Ok(bus),
            Err(No::Switch(why) | No::Answer(why)) => Err(io::Error::other(why)),
        }
    }

    /// Be sent the signals that match this.
    fn follow(&mut self, rule: &str) {
        let mut body = W::default();
        body.s(rule);
        if let Err(No::Switch(why) | No::Answer(why)) = self.ask(BUS, BUS_PATH, BUS, "AddMatch", "s", &body.b) {
            log::debug!("Wi-Fi: the bus does not tell of changes ({why})");
        }
    }

    fn ask(&mut self, whom: &str, path: &str, interface: &str, member: &str, signature: &str, body: &[u8]) -> Result<Msg, No> {
        let lost = |e: io::Error| No::Answer(e.to_string());
        self.serial += 1;
        let header = Header { path: Some(path), interface: Some(interface), member: Some(member), destination: Some(whom), ..Header::default() };
        (&self.conn.stream).write_all(&encode(CALL, 0, self.serial, &header, signature, body)).map_err(lost)?;
        let until = Instant::now() + ANSWERS;
        loop {
            match self.conn.next().map_err(lost)? {
                Some(said) if said.reply_serial == Some(self.serial) && said.kind == RETURN => return Ok(said),
                Some(said) if said.reply_serial == Some(self.serial) && said.kind == ERROR => {
                    let name = said.error.clone().unwrap_or_default();
                    let words = R::new(&said.body, said.big).s().unwrap_or_default();
                    let why = format!("{name}: {words}");
                    // `Failed` is the manager's own word for a Wi-Fi that is not there. All the others
                    // are the bus's, or say that the manager knows of no such thing.
                    let failed = ["org.freedesktop.DBus.Error.Failed", "org.freedesktop.DBus.Error.NoReply"].contains(&name.as_str());
                    return Err(if failed { No::Answer(why) } else { No::Switch(why) });
                }
                Some(said) if said.kind == SIGNAL => self.heard.push_back(said),
                Some(_) => {}
                None => {
                    let left = until.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err(No::Answer(format!("no answer to {member}")));
                    }
                    wait(&[self.conn.stream.as_raw_fd()], Some(left)).map_err(lost)?;
                }
            }
        }
    }

    /// The next signal that has come, if any. An error is the end of the connection.
    fn signal(&mut self) -> io::Result<Option<Msg>> {
        if let Some(said) = self.heard.pop_front() {
            return Ok(Some(said));
        }
        while let Some(said) = self.conn.next()? {
            if said.kind == SIGNAL {
                return Ok(Some(said));
            }
        }
        Ok(None)
    }
}

/// Sleep until one of these can be read or has ended, or for this long: which. (-1 is none.)
fn wait<const N: usize>(of: &[RawFd; N], longest: Option<Duration>) -> io::Result<[bool; N]> {
    let mut polled = of.map(|fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 });
    // Rounded up: a wait of no time at all would be asked for again and again.
    let longest = longest.map_or(-1, |d| d.as_millis() as libc::c_int + 1);
    // SAFETY: `polled` is there for the call, and N is how many it has.
    if unsafe { libc::poll(polled.as_mut_ptr(), N as libc::nfds_t, longest) } < 0 {
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
        return Ok([false; N]);
    }
    Ok(polled.map(|p| p.revents != 0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::Arc;

    #[test]
    fn what_was_found_is_what_is_given_back() {
        // Found on: off, and on again at the end.
        let mut hold = Hold::Unseen;
        assert!(hold.seen(true, false));
        assert_eq!(hold.end(false), End::GiveBack);
        // On again all by itself after a network was joined: off again.
        assert!(!hold.set_by_anybody(false));
        assert!(hold.seen(true, true));
        assert_eq!(hold.end(false), End::GiveBack);
        // On at the end, whoever it was: there is nothing to give back.
        assert_eq!(hold.end(true), End::Forget);

        // Found off: nothing to do, and off it stays.
        let mut hold = Hold::Unseen;
        assert!(!hold.seen(false, false));
        assert_eq!(hold.end(false), End::Nothing);
        // A network that is joined with it on does not make it owed.
        assert!(hold.seen(true, false));
        assert_eq!(hold.end(false), End::Nothing);

        // Never seen: nothing.
        assert_eq!(Hold::Unseen.end(false), End::Nothing);
        assert!(!Hold::Unseen.set_by_anybody(true));
    }

    #[test]
    fn who_switches_it_on_meanwhile_keeps_it() {
        let mut hold = Hold::Unseen;
        hold.seen(true, false);
        assert!(hold.set_by_anybody(true));
        assert!(!hold.seen(true, false), "a network joined anew does not undo it");
        assert_eq!(hold.end(true), End::Nothing);
        // And off again by the same hand: that is theirs as well.
        assert!(!hold.set_by_anybody(false));
        assert_eq!(hold.end(false), End::Nothing);
    }

    #[test]
    fn a_room_that_died_is_made_good_by_the_next() {
        let mut hold = Hold::Unseen;
        assert!(!hold.seen(false, true), "it is off still");
        assert_eq!(hold.end(false), End::GiveBack);
    }

    // --- with a bus: a real dbus-daemon of the test's own, and made-up services on it ---

    struct Place(PathBuf, Child);

    impl Place {
        fn new(name: &str) -> Place {
            let at = std::env::temp_dir().join(format!("wifi-awake-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&at);
            std::fs::create_dir_all(&at).unwrap();
            let config = at.join("bus.conf");
            let rules = "<policy context=\"default\"><allow send_destination=\"*\" eavesdrop=\"true\"/><allow eavesdrop=\"true\"/><allow own=\"*\"/></policy>";
            // An abstract socket: the folder may be on a share, which has none.
            std::fs::write(&config, format!("<busconfig><type>session</type><listen>unix:abstract={}</listen><auth>EXTERNAL</auth>{rules}</busconfig>", at.display())).unwrap();
            let child = Command::new("dbus-daemon").arg("--nofork").arg(format!("--config-file={}", config.display())).stdin(Stdio::null()).spawn().unwrap();
            let place = Place(at, child);
            until("the bus is there", || Bus::open(&place.way()).is_ok());
            place
        }
        fn way(&self) -> Vec<Target> {
            vec![Target::Abstract(self.0.to_str().unwrap().into())]
        }
        fn note(&self) -> PathBuf {
            self.0.join("config/wifi-saved-power")
        }
        /// A connection that has this name.
        fn named(&self, name: &str) -> Bus {
            let mut bus = Bus::open(&self.way()).unwrap();
            let mut body = W::default();
            body.s(name);
            body.u(0);
            bus.ask(BUS, BUS_PATH, BUS, "RequestName", "su", &body.b).unwrap();
            bus
        }
        fn start(&self) -> Awake {
            start_on(self.way(), self.way(), self.note()).unwrap()
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = self.1.kill();
            let _ = self.1.wait();
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[track_caller]
    fn until(what: &str, is: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !is() {
            assert!(Instant::now() < end, "never: {what}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// SteamOS's manager, as far as this goes: what the card does, whether there is one, and how often it was set.
    #[derive(Default)]
    struct Card {
        saving: AtomicBool,
        gone: AtomicBool,
        set: AtomicU32,
        asked: AtomicU32,
        stop: AtomicBool,
    }

    impl Card {
        fn is(&self) -> bool {
            self.saving.load(Ordering::SeqCst)
        }
        fn times_set(&self) -> u32 {
            self.set.load(Ordering::SeqCst)
        }
    }

    impl Drop for Running {
        fn drop(&mut self) {
            self.0.stop.store(true, Ordering::SeqCst);
        }
    }
    struct Running(Arc<Card>);

    impl std::ops::Deref for Running {
        type Target = Card;
        fn deref(&self) -> &Card {
            &self.0
        }
    }

    fn manager(place: &Place, saving: bool) -> Running {
        let card = Arc::new(Card { saving: saving.into(), ..Card::default() });
        let (mut bus, its) = (place.named(MANAGER), card.clone());
        std::thread::spawn(move || {
            while !its.stop.load(Ordering::SeqCst) {
                let Ok(said) = bus.conn.next() else { return };
                let Some(said) = said.filter(|m| m.kind == CALL) else {
                    let _ = wait(&[bus.conn.stream.as_raw_fd()], Some(Duration::from_millis(20)));
                    continue;
                };
                let mut r = R::new(&said.body, said.big);
                assert_eq!((r.s().unwrap().as_str(), r.s().unwrap().as_str()), (SWITCH, STATE));
                its.asked.fetch_add(1, Ordering::SeqCst);
                let mut send = |kind, header: Header, signature: &str, body: &[u8]| {
                    bus.serial += 1;
                    (&bus.conn.stream).write_all(&encode(kind, 0, bus.serial, &header, signature, body)).unwrap();
                };
                let answer = Header { reply_serial: Some(said.serial), destination: said.sender.as_deref(), ..Header::default() };
                if its.gone.load(Ordering::SeqCst) {
                    let mut words = W::default();
                    words.s("No interfaces found");
                    send(ERROR, Header { error: Some("org.freedesktop.DBus.Error.Failed"), ..answer }, "s", &words.b);
                    continue;
                }
                let state = |w: &mut W| {
                    w.g("u");
                    w.u(its.is().into());
                };
                if said.member.as_deref() == Some("Get") {
                    let mut body = W::default();
                    state(&mut body);
                    send(RETURN, answer, "v", &body.b);
                    continue;
                }
                assert_eq!((said.member.as_deref(), r.g().as_deref()), (Some("Set"), Ok("u")));
                its.saving.store(r.u32().unwrap() != 0, Ordering::SeqCst);
                // The change is told before the answer, as zbus does it.
                let mut body = W::default();
                body.s(SWITCH);
                body.array(8, |w| {
                    w.pad(8);
                    w.s("SomethingElse");
                    w.g("as");
                    w.array(4, |w| w.s("x"));
                    w.pad(8);
                    w.s(STATE);
                    state(w);
                });
                body.array(4, |_| {});
                let header = Header { path: Some(MANAGER_PATH), interface: Some(PROPERTIES), member: Some("PropertiesChanged"), ..Header::default() };
                send(SIGNAL, header, "sa{sv}as", &body.b);
                send(RETURN, answer, "", &[]);
                its.set.fetch_add(1, Ordering::SeqCst);
            }
        });
        Running(card)
    }

    fn says(network: &mut Bus, state: u32) {
        let mut body = W::default();
        for v in [state, 40, 0] {
            body.u(v);
        }
        network.serial += 1;
        let header = Header { path: Some("/org/freedesktop/NetworkManager/Devices/3"), interface: Some(NETWORK_DEVICE), member: Some("StateChanged"), ..Header::default() };
        (&network.conn.stream).write_all(&encode(SIGNAL, 0, network.serial, &header, "uuu", &body.b)).unwrap();
    }

    /// Says it until it has been heard: the first may come before it is listened for.
    fn joins(network: &mut Bus, card: &Card) {
        let before = card.asked.load(Ordering::SeqCst);
        let end = Instant::now() + Duration::from_secs(20);
        while card.asked.load(Ordering::SeqCst) == before {
            assert!(Instant::now() < end, "a network joined was not heard of");
            says(network, JOINED);
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn off_while_the_room_runs_and_as_found_after() {
        let place = Place::new("plain");
        let (card, mut network) = (manager(&place, true), place.named("org.freedesktop.NetworkManager"));
        let awake = place.start();
        until("switched off", || !card.is());
        assert!(place.note().exists());
        // A network joined anew, with the card saving power again and nobody having said so.
        card.saving.store(true, Ordering::SeqCst);
        joins(&mut network, &card);
        until("switched off again", || !card.is());
        // Any other word of NetworkManager's is none of ours.
        until("the card is left in peace", || {
            let before = card.asked.load(Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(100));
            before == card.asked.load(Ordering::SeqCst)
        });
        let before = card.asked.load(Ordering::SeqCst);
        says(&mut network, 30);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(before, card.asked.load(Ordering::SeqCst));
        drop(awake);
        assert!(card.is(), "given back");
        assert!(!place.note().exists());
    }

    #[test]
    fn found_off_nothing_is_set() {
        let place = Place::new("off");
        let card = manager(&place, false);
        let awake = place.start();
        until("looked at", || card.asked.load(Ordering::SeqCst) == 1);
        drop(awake);
        assert_eq!((card.is(), card.times_set()), (false, 0));
        assert!(!place.note().exists());
    }

    #[test]
    fn the_owner_s_own_change_stays() {
        let place = Place::new("theirs");
        let (card, mut network) = (manager(&place, true), place.named("org.freedesktop.NetworkManager"));
        let awake = place.start();
        until("switched off", || card.times_set() == 1);
        // As Steam's settings do it.
        set(&mut Bus::open(&place.way()).unwrap(), true).unwrap();
        until("the note is gone", || !place.note().exists());
        says(&mut network, JOINED);
        std::thread::sleep(Duration::from_millis(200));
        assert!(card.is());
        // Off by the same hand: theirs too, and not given back as on.
        set(&mut Bus::open(&place.way()).unwrap(), false).unwrap();
        drop(awake);
        assert_eq!((card.is(), card.times_set()), (false, 3));
    }

    #[test]
    fn what_a_dead_room_left_the_next_gives_back() {
        let place = Place::new("died");
        let card = manager(&place, false);
        std::fs::create_dir_all(place.note().parent().unwrap()).unwrap();
        std::fs::write(place.note(), "").unwrap();
        let awake = place.start();
        until("looked at", || card.asked.load(Ordering::SeqCst) == 1);
        assert!(!card.is());
        drop(awake);
        assert!(card.is());
        assert!(!place.note().exists());
    }

    #[test]
    fn a_card_that_comes_later_is_seen_as_it_joins() {
        let place = Place::new("later");
        let (card, mut network) = (manager(&place, true), place.named("org.freedesktop.NetworkManager"));
        card.gone.store(true, Ordering::SeqCst);
        let awake = place.start();
        until("looked at", || card.asked.load(Ordering::SeqCst) == 1);
        card.gone.store(false, Ordering::SeqCst);
        joins(&mut network, &card);
        until("switched off", || !card.is());
        drop(awake);
        assert!(card.is());
    }

    #[test]
    fn no_manager_and_no_bus_are_nothing_to_wait_for() {
        let place = Place::new("none");
        let awake = place.start();
        awake.done.recv_timeout(Duration::from_secs(20)).unwrap();
        drop(awake);
        assert!(!place.note().exists());
        let nowhere = || vec![Target::Path("/nowhere/bus".into())];
        let awake = start_on(nowhere(), nowhere(), place.note()).unwrap();
        awake.done.recv_timeout(Duration::from_secs(20)).unwrap();
    }
}
