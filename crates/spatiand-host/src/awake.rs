//! **This computer stays awake while a device uses it**, as a Mac that is a host does (`MacHost.stayAwake`): from the
//! moment a device is let in until it has gone. Nobody touches the computer itself meanwhile -- what comes from the
//! glasses is no input of its own -- so whoever looks after an idle computer here puts it to sleep in the middle of a
//! film: GNOME after a quarter of an hour, as it is installed.
//!
//! **Only the sleep that comes of idleness is held off.** The screen may go dark and lock, and somebody who chooses
//! Suspend, shuts the lid or presses the button gets it. Who is asked for that, and for what, is by what each of them
//! goes by, read in their sources on 2027-01-01:
//!
//! * **GNOME** (gnome-settings-daemon 48.1 and 50.0, `gsd-power-manager.c`: `idle_configure`, `is_action_inhibited`)
//!   does not suspend an idle computer while its session is inhibited for [`SUSPEND`], locked or not, and darkens and
//!   locks the screen as ever. But gnome-session makes a lock of logind's for "sleep" of it (`gsm-systemd.c`,
//!   `gsm_systemd_set_inhibitors`): from 50 on a weak one, which this account's own Suspend passes, and a strong one
//!   before. A strong one is nothing to an account's own Suspend up to systemd 256, and refuses that too from 257 on
//!   (`logind-inhibit.c`, `manager_is_inhibited`; `logind-dbus.c`, `verify_shutdown_creds`). **There** the session is
//!   kept from being [`IDLE`] instead: nobody's Suspend is refused, but the screen stays lit and does not lock by
//!   itself; and one that is locked by hand sleeps all the same, as `idle_configure` leaves that out then.
//! * **KDE** (PowerDevil 5.27.11 and 6.6.0) does not suspend by itself while its
//!   `org.freedesktop.PowerManagement.Inhibit` is asked (`powerdevilfdoconnector.cpp`: `InterruptSession`), from five
//!   seconds after; what somebody chooses, the lid and the button are "Explicit", and pass it (`powerdevilaction.cpp`,
//!   `handlebuttonevents.cpp`). XFCE has the same interface.
//! * **logind** (systemd 259, `logind-core.c`, `manager_get_idle_hint`; `logind.c`, `manager_dispatch_idle_action`),
//!   which is all there is where nobody is logged in at the screen: its `IdleAction` waits while there is a lock for
//!   "idle". Not where KDE is asked, which takes such a lock for one on its screen going dark
//!   (`powerdevilpolicyagent.cpp`, `policiesInLogindWhat`). **Never one for "sleep"**: that is somebody's Suspend.
//!
//! GNOME's login screen is an account of its own with a clock of its own, which nobody else can tell anything but by a
//! lock for "sleep": it has a setting (docs/install-host.md).
//!
//! **Asked by a thread of its own, on connections of its own**, and never given back but by their end: each of these
//! forgets what a connection asked for when that closes, so what ends with the session ends with this program too,
//! however it ends. A desktop that somebody logs in to meanwhile is asked as it comes.

use std::io::Read;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::bus::{holding, text, wait, Bus, Door, Failed, To};
use crate::notifications::{self, Came, Target, W};
use crate::portal::log_sparingly;

const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
/// Whoever is GNOME's session manager: Cinnamon's and MATE's have its name too.
const GNOME: To = To("org.gnome.SessionManager", "/org/gnome/SessionManager", "org.gnome.SessionManager");
const SHELL: To = To("org.gnome.Shell", "/org/gnome/Shell", PROPERTIES);
const POWER: To = To("org.freedesktop.PowerManagement", "/org/freedesktop/PowerManagement/Inhibit", "org.freedesktop.PowerManagement.Inhibit");
const LOGIND: To = To("org.freedesktop.login1", "/org/freedesktop/login1", "org.freedesktop.login1.Manager");

/// What a GNOME session can be inhibited for (`gsm-inhibitor-flag.h`).
const SUSPEND: u32 = 4;
const IDLE: u32 = 8;

/// The first GNOME whose session manager asks logind for a weak lock.
const WEAK_SINCE: u32 = 50;

/// Who asks, and why, as the desktop may show it.
const WHO: &str = "Spatiand";
const WHY: &str = "A device is using this computer's windows";

/// How long each of them has for an answer. One that comes later is news, and all are asked again.
const PATIENCE: Duration = Duration::from_secs(10);

/// How many messages are read before anything else is looked at.
const ROUND: usize = 64;

/// For as long as this is there.
pub struct Awake {
    /// The thread ends as this closes.
    _until: Option<UnixStream>,
}

impl Awake {
    pub fn begin() -> Awake {
        Awake::by(notifications::session_bus(), notifications::system_bus())
    }

    fn by(session: Vec<Target>, system: Vec<Target>) -> Awake {
        let begun = UnixStream::pair().and_then(|(until, over)| {
            over.set_nonblocking(true)?;
            let keeps = move || Keeper::new(session, system, Arc::new(over)).run();
            std::thread::Builder::new().name("awake".into()).spawn(keeps).map(|_| until)
        });
        Awake { _until: begun.map_err(|e| log::warn!("this computer may go to sleep while a device uses it: no thread can be started to ask that it does not ({e})")).ok() }
    }
}

/// One of the buses, and the way to it.
struct Side {
    bus: Bus,
    door: Door,
}

impl Side {
    fn to(mut door: Door, over: &Arc<UnixStream>) -> Side {
        door.over = Some(over.clone());
        Side { bus: Bus::none(), door }
    }

    /// Read what has arrived, and go to it (again) where there is a reason to. Whether it is another connection, whether
    /// who is on it has changed, and whether there is more to read.
    fn hear(&mut self) -> (bool, bool, bool) {
        let mut more = true;
        for _ in 0..ROUND {
            match self.bus.next() {
                Ok(Some(_)) => {}
                Ok(None) => more = false,
                Err(_) => {
                    self.door.is_lost(&self.bus);
                    more = false;
                }
            }
            if !more {
                break;
            }
        }
        self.door.listen();
        let mut another = false;
        if self.bus.gone().is_some() && self.door.is_due() {
            match self.door.open(None) {
                Ok(bus) => (self.bus, another) = (bus, true),
                Err(e) => log::debug!("awake: a bus is not to be had: {e}"),
            }
            more = another || self.door.is_due();
        }
        (another, std::mem::take(&mut self.bus.news), more)
    }

    fn fds(&self) -> impl Iterator<Item = RawFd> {
        [self.bus.fd(), self.door.fd()].into_iter().flatten()
    }

    fn get(&mut self, to: To, interface: &str, property: &str) -> Result<crate::notifications::Msg, Failed> {
        let mut body = text(interface);
        body.s(property);
        self.bus.ask(To(to.0, to.1, PROPERTIES), "Get", "ss", body, soon())
    }
}

fn soon() -> Option<Instant> {
    Some(Instant::now() + PATIENCE)
}

/// What a desktop has granted.
struct Granted {
    /// By whom: its name, and its connection.
    of: &'static str,
    owner: String,
    /// For what, where that is said.
    flags: u32,
    cookie: u32,
}

struct Keeper {
    desktop: Side,
    system: Side,
    over: Arc<UnixStream>,
    granted: Option<Granted>,
    /// logind's lock, which is this descriptor, and whose it is.
    lock: Option<(String, Vec<Came>)>,
}

impl Keeper {
    fn new(session: Vec<Target>, system: Vec<Target>, over: Arc<UnixStream>) -> Keeper {
        let desktop = Door::to(session, true, |bus, until| [GNOME, SHELL, POWER].iter().try_for_each(|who| bus.follow(who.0, true, until)));
        let system = Door::to(system, true, |bus, until| bus.follow(LOGIND.0, true, until));
        Keeper { desktop: Side::to(desktop, &over), system: Side::to(system, &over), over, granted: None, lock: None }
    }

    fn run(mut self) {
        loop {
            let (new_system, system_news, more_of_it) = self.system.hear();
            let (new_desktop, desktop_news, more) = self.desktop.hear();
            // What was asked for on the one before has gone with it.
            self.granted.take_if(|_| new_desktop);
            if matches!((&*self.over).read(&mut [0]), Ok(0)) {
                return;
            }
            if new_system || system_news || new_desktop || desktop_news {
                self.ask();
            } else if !more && !more_of_it {
                let fds: Vec<_> = self.system.fds().chain(self.desktop.fds()).chain([self.over.as_raw_fd()]).collect();
                wait(&fds, libc::POLLIN, None);
            }
        }
    }

    /// Ask whoever is here now, and has not been asked.
    fn ask(&mut self) {
        let mut wrong = Vec::new();
        if let Err(e) = self.ask_the_desktop() {
            wrong.push(format!("the desktop: {e}"));
        }
        if let Err(e) = self.ask_logind() {
            wrong.push(format!("logind: {e}"));
        }
        let by: Vec<_> = self.granted.iter().map(|granted| granted.of).chain(self.lock.as_ref().map(|_| LOGIND.0)).collect();
        if matches!((&*self.over).read(&mut [0]), Ok(0)) {
            // It has gone meanwhile.
        } else if by.is_empty() {
            let why = if wrong.is_empty() { "there is no desktop here, and no logind".into() } else { wrong.join("; ") };
            log_sparingly!(warn, "this computer may go to sleep while a device uses it, if it does so by itself: {why}");
        } else {
            let but = if wrong.is_empty() { String::new() } else { format!(" (but not {})", wrong.join("; ")) };
            log_sparingly!(info, "a device uses this computer, which does not go to sleep by itself meanwhile: by {}{but}", by.join(" and "));
        }
    }

    fn ask_the_desktop(&mut self) -> Result<(), Failed> {
        let owner = |to: To| self.desktop.bus.owner(to.0).map(str::to_string);
        let (to, owner) = match (owner(GNOME), owner(POWER)) {
            (Some(owner), _) => (GNOME, owner),
            (None, Some(owner)) => (POWER, owner),
            (None, None) => {
                self.granted = None;
                return Ok(());
            }
        };
        let gnome = to.0 == GNOME.0;
        let flags = if !gnome { 0 } else if self.a_lock_would_refuse_its_owner() { IDLE } else { SUSPEND };
        if self.granted.as_ref().is_some_and(|granted| (&granted.owner, granted.flags) == (&owner, flags)) {
            return Ok(());
        }
        let mut body = text(WHO);
        if gnome {
            // (A window's number, of X11's.)
            body.u(0);
        }
        body.s(WHY);
        if gnome {
            body.u(flags);
        }
        let answer = self.desktop.bus.ask(to, "Inhibit", if gnome { "susu" } else { "ss" }, body, soon())?;
        let cookie = holding(&answer, "u")?.u32()?;
        let before = self.granted.replace(Granted { of: to.0, owner, flags, cookie });
        // The same one, asked for something else a moment ago.
        if let Some(before) = before.filter(|before| gnome && self.granted.as_ref().is_some_and(|now| now.owner == before.owner)) {
            let mut body = W::default();
            body.u(before.cookie);
            self.desktop.bus.ask(GNOME, "Uninhibit", "u", body, soon())?;
        }
        Ok(())
    }

    /// Whether what GNOME's session manager makes of [`SUSPEND`] would have logind refuse Suspend to whoever is logged
    /// in here. Where that cannot be told, it would.
    fn a_lock_would_refuse_its_owner(&mut self) -> bool {
        // (logind says which locks are weak since there are any.)
        let strict = self.system.bus.owner(LOGIND.0).is_some() && !matches!(self.system.get(LOGIND, LOGIND.2, "BlockWeakInhibited"), Err(Failed::Refused(_)));
        strict && self.gnome().is_none_or(|version| version < WEAK_SINCE)
    }

    /// Which GNOME this is, if it is one.
    fn gnome(&mut self) -> Option<u32> {
        self.desktop.bus.owner(SHELL.0)?;
        let answer = self.desktop.get(SHELL, SHELL.0, "ShellVersion").ok()?;
        let mut r = holding(&answer, "v").ok()?;
        (r.g().ok()? == "s").then_some(())?;
        r.s().ok()?.split('.').next()?.parse().ok()
    }

    fn ask_logind(&mut self) -> Result<(), Failed> {
        let owner = self.system.bus.owner(LOGIND.0).map(str::to_string);
        let Some(owner) = owner.filter(|_| self.granted.as_ref().is_none_or(|granted| granted.of != POWER.0)) else {
            self.lock = None;
            return Ok(());
        };
        if self.lock.as_ref().is_some_and(|(by, _)| *by == owner) {
            return Ok(());
        }
        let mut body = text("idle");
        [WHO, WHY, "block"].iter().for_each(|said| body.s(said));
        let mut answer = self.system.bus.ask(LOGIND, "Inhibit", "ssss", body, soon())?;
        if answer.descriptors.is_empty() {
            return Err("no lock came with its answer".to_string().into());
        }
        self.lock = Some((owner, std::mem::take(&mut answer.descriptors)));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::{played, with_descriptors, THE_BUS};
    use crate::notifications::{authenticate, encode, Conn, Header, Msg, BUS, BUS_PATH, CALL, ERROR, RETURN};
    use std::io::Write;
    use std::os::fd::OwnedFd;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc::{channel, Receiver, Sender};

    /// A bus of the test's own: a real dbus-daemon, that starts nothing for anybody.
    struct Daemon(Child, PathBuf);

    impl Daemon {
        fn at(place: &Path, name: &str) -> Daemon {
            let (at, config) = (place.join(name), place.join(format!("{name}.conf")));
            let rules = "<policy context=\"default\"><allow send_destination=\"*\" eavesdrop=\"true\"/><allow eavesdrop=\"true\"/><allow own=\"*\"/></policy>";
            std::fs::write(&config, format!("<busconfig><type>session</type><listen>unix:path={}</listen><auth>EXTERNAL</auth>{rules}</busconfig>", at.display())).unwrap();
            let child = Command::new("dbus-daemon").arg("--nofork").arg(format!("--config-file={}", config.display())).stdin(Stdio::null()).spawn().unwrap();
            let until = Instant::now() + Duration::from_secs(20);
            while UnixStream::connect(&at).is_err() {
                assert!(Instant::now() < until, "no dbus-daemon");
                std::thread::sleep(Duration::from_millis(2));
            }
            Daemon(child, at)
        }

        fn way(&self) -> Vec<Target> {
            vec![Target::Path(self.1.clone())]
        }
    }

    impl Drop for Daemon {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// What a made-up service was asked: who has it, the member, and what was said with it.
    #[derive(Debug, PartialEq)]
    struct Asked(&'static str, String, Vec<String>, String);

    /// A made-up service, until it is dropped.
    struct Service(UnixStream);

    impl Drop for Service {
        fn drop(&mut self) {
            let _ = self.0.shutdown(std::net::Shutdown::Both);
        }
    }

    /// Has `name`, tells `said` what it is asked, and has `properties`. Who asks for a lock is handed this one, and has the only
    /// end of it then.
    fn service(bus: &Daemon, name: &'static str, properties: &'static [(&'static str, &'static str)], said: &Sender<Asked>, mut lock: Option<OwnedFd>) -> Service {
        let conn = Conn::first_of(&bus.way(), |stream| authenticate(stream, true, &|_| true)).unwrap();
        let mut conn = conn.reading_by(with_descriptors);
        let (stream, said) = (conn.stream.try_clone().unwrap(), said.clone());
        let ask = |member: &str, signature: &str, body: W| {
            let header = Header { path: Some(BUS_PATH), interface: Some(BUS), member: Some(member), destination: Some(BUS), ..Header::default() };
            (&stream).write_all(&encode(CALL, 0, 1, &header, signature, &body.b)).unwrap();
        };
        ask("Hello", "", W::default());
        let mut body = text(name);
        body.u(0);
        ask("RequestName", "su", body);
        let (there, is_there) = channel();
        let answers = conn.stream.try_clone().unwrap();
        std::thread::spawn(move || {
            while let Ok(Some(m)) = conn.next() {
                if m.kind == RETURN && m.signature == "u" {
                    there.send(()).unwrap();
                }
                if m.kind != CALL {
                    continue;
                }
                let answer = |kind, error, descriptors, signature: &str, body: W| {
                    let header = Header { destination: m.sender.as_deref(), reply_serial: Some(m.serial), error, descriptors, ..Header::default() };
                    encode(kind, 0, 9, &header, signature, &body.b)
                };
                let (member, args) = (m.member.clone().unwrap(), args(&m));
                let property = properties.iter().find(|(name, _)| args.get(1).is_some_and(|asked| asked == name));
                let mut body = W::default();
                match (member.as_str(), property, lock.take_if(|_| member == "Inhibit")) {
                    ("Get", Some((_, value)), _) => {
                        body.g("s");
                        body.s(value);
                        (&answers).write_all(&answer(RETURN, None, 0, "v", body)).unwrap();
                    }
                    ("Get", None, _) => (&answers).write_all(&answer(ERROR, Some("org.freedesktop.DBus.Error.UnknownProperty"), 0, "", body)).unwrap(),
                    ("Inhibit", _, Some(lock)) => {
                        body.u(0);
                        played::hands_over(&answers, &answer(RETURN, None, 1, "h", body), &[lock.as_raw_fd()]).unwrap();
                    }
                    ("Inhibit", ..) => {
                        body.u(77);
                        (&answers).write_all(&answer(RETURN, None, 0, "u", body)).unwrap();
                    }
                    _ => (&answers).write_all(&answer(RETURN, None, 0, "", body)).unwrap(),
                }
                if member != "Get" {
                    let _ = said.send(Asked(name, member, args, m.sender.clone().unwrap()));
                }
            }
        });
        is_there.recv_timeout(Duration::from_secs(20)).unwrap();
        Service(stream)
    }

    fn args(m: &Msg) -> Vec<String> {
        let mut r = holding(m, &m.signature).unwrap();
        m.signature.chars().map(|kind| if kind == 's' { r.s().unwrap() } else { r.u32().unwrap().to_string() }).collect()
    }

    fn next(said: &Receiver<Asked>) -> (&'static str, String, Vec<String>) {
        let Asked(who, member, args, _) = said.recv_timeout(Duration::from_secs(20)).expect("nobody was asked");
        (who, member, args)
    }

    fn asks(who: &'static str, args: &[&str]) -> (&'static str, String, Vec<String>) {
        (who, "Inhibit".into(), args.iter().map(|s| s.to_string()).collect())
    }

    /// logind as it is made up here: whether it knows of weak locks. With the end that says when its lock is let go.
    fn logind(bus: &Daemon, strict: bool, said: &Sender<Asked>) -> (Service, UnixStream) {
        let (held, mine) = UnixStream::pair().unwrap();
        mine.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let properties: &[_] = if strict { &[("BlockWeakInhibited", "")] } else { &[] };
        (service(bus, LOGIND.0, properties, said, Some(held.into())), mine)
    }

    const LOCK: [&str; 4] = ["idle", WHO, WHY, "block"];

    /// Whether a connection is on that bus still, or goes soon.
    fn goes(bus: &Daemon, who: &str) -> bool {
        let until = Instant::now() + Duration::from_secs(20);
        let conn = Conn::first_of(&bus.way(), |stream| stream.set_nonblocking(true).and_then(|()| authenticate(stream, false, &|_| Instant::now() < until))).unwrap();
        let mut bus = Bus::open(conn, false, None, None).unwrap();
        while Instant::now() < until {
            let answer = bus.ask(THE_BUS, "NameHasOwner", "s", text(who), None).unwrap();
            if answer.body[..4] == [0; 4] {
                return true;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        false
    }

    #[test]
    fn who_looks_after_an_idle_computer_is_asked_as_a_device_comes_and_let_go_of_as_it_goes() {
        let place = played::Place::new("awake");
        std::fs::create_dir(&place.0).unwrap();
        let (session, system) = (Daemon::at(&place.0, "session"), Daemon::at(&place.0, "system"));
        let (says, said) = channel();
        // By which GNOME, and which systemd: what is asked of it is never what takes its owner's Suspend away.
        for (version, strict, flags) in [("50.1", true, "4"), ("48.0", true, "8"), ("48.0", false, "4")] {
            let properties: &[_] = if version == "50.1" { &[("ShellVersion", "50.1")] } else { &[("ShellVersion", "48.0")] };
            let _shell = service(&session, SHELL.0, properties, &says, None);
            let _gnome = service(&session, GNOME.0, &[], &says, None);
            let (logind, _) = logind(&system, strict, &says);
            let awake = Awake::by(session.way(), system.way());
            let Asked(who, member, args, by) = said.recv_timeout(Duration::from_secs(20)).expect("GNOME was not asked");
            assert_eq!((who, member, args), asks(GNOME.0, &[WHO, "0", WHY, flags]), "GNOME {version}");
            let Asked(who, member, args, at_logind) = said.recv_timeout(Duration::from_secs(20)).expect("logind was not asked");
            assert_eq!((who, member, args), asks(LOGIND.0, &LOCK));
            assert!(said.recv_timeout(Duration::from_millis(100)).is_err(), "each is asked once");
            drop(awake);
            assert!(goes(&session, &by) && goes(&system, &at_logind), "it is given back");
            drop(logind);
        }
    }

    #[test]
    fn a_lock_is_held_for_as_long_as_the_device_is_here_and_not_beside_kdes_own() {
        let place = played::Place::new("awake-lock");
        std::fs::create_dir(&place.0).unwrap();
        let (session, system) = (Daemon::at(&place.0, "session"), Daemon::at(&place.0, "system"));
        let (says, said) = channel();
        // Nobody is logged in here: logind alone.
        let (_logind, mut lock) = logind(&system, true, &says);
        let awake = Awake::by(session.way(), system.way());
        assert_eq!(next(&said), asks(LOGIND.0, &LOCK));
        lock.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
        assert!(lock.read(&mut [0]).is_err(), "it is held on to");
        lock.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        // Somebody logs in, to KDE: that is asked, and takes a lock of logind's for more than is meant.
        let _kde = service(&session, POWER.0, &[], &says, None);
        assert_eq!(next(&said), asks(POWER.0, &[WHO, WHY]));
        assert_eq!(lock.read(&mut [0]).unwrap(), 0, "it is let go of");
        drop(awake);
    }

    #[test]
    fn a_gnome_is_asked_for_what_is_right_once_it_can_be_told_which_it_is() {
        let place = played::Place::new("awake-login");
        std::fs::create_dir(&place.0).unwrap();
        let (session, system) = (Daemon::at(&place.0, "session"), Daemon::at(&place.0, "system"));
        let (says, said) = channel();
        let (_logind, _lock) = logind(&system, true, &says);
        let _gnome = service(&session, GNOME.0, &[], &says, None);
        let _awake = Awake::by(session.way(), system.way());
        assert_eq!(next(&said), asks(GNOME.0, &[WHO, "0", WHY, "8"]), "no Suspend is refused, whichever it is");
        assert_eq!(next(&said), asks(LOGIND.0, &LOCK));
        let _shell = service(&session, SHELL.0, &[("ShellVersion", "50.1")], &says, None);
        assert_eq!(next(&said), asks(GNOME.0, &[WHO, "0", WHY, "4"]));
        assert_eq!(next(&said), (GNOME.0, "Uninhibit".into(), vec!["77".into()]));
    }

    #[test]
    fn a_bus_that_is_not_there_or_says_nothing_holds_nobody_up() {
        let place = played::Place::new("awake-silent");
        std::fs::create_dir(&place.0).unwrap();
        let silent = place.0.join("silent");
        let listens = std::os::unix::net::UnixListener::bind(&silent).unwrap();
        let began = Instant::now();
        for way in [silent, place.0.join("none")] {
            let awake = Awake::by(vec![Target::Path(way.clone())], vec![Target::Path(way.clone())]);
            if way.exists() {
                // Asked, and in the middle of it when the device goes: it ends all the same.
                let mut asked = listens.accept().unwrap().0;
                asked.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
                assert!(asked.read(&mut [0; 64]).unwrap() > 0);
                drop(awake);
                while asked.read(&mut [0; 64]).unwrap() > 0 {}
            }
        }
        assert!(began.elapsed() < Duration::from_secs(4), "{:?}", began.elapsed());
    }
}
