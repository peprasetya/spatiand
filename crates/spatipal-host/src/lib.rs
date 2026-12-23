//! SpatiPal's mind on a host.
//!
//! A host -- a Linux machine running `spatiand-host`, a Mac that is one -- keeps SpatiPal's
//! session (`spatipal_core::service`) and listens for the side links
//! (`spatiand_stream::side`) of the owner's machines:
//!
//! - **a device** says what was asked and answers for its room, and is told the answer
//!   (`spatipal_core::link`, as [`Side::Pal`]). It is attached to the session from the moment
//!   its SpatiPal says hello to the moment it says goodbye or the link ends.
//! - **every machine**, device or host, keeps the shared settings in step over it
//!   ([`Side::Sync`]) -- so two hosts are in step with no device linked to both, which a
//!   session's link alone never gave them.
//! - **the hosts** link to each other, the one with the lower fingerprint dialling, and one of
//!   them **holds the session**: devices ask that one, and only it says reminders. It is the
//!   host chosen in the AI settings (`AiSettings::pal_host`) while that one is on; with none
//!   chosen, or the chosen one off, the lowest fingerprint of those linked. One that goes off is
//!   no longer linked, and the next holds it. Two hosts that cannot reach each other both hold
//!   it, and a device that reaches both asks the chosen one, or the lower.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use spatiand_stream::side::{self, Event, Side, Sides};
use spatiand_stream::{ConfigFile, ConfigSync, Fingerprint, Gate, Identity};
use spatiand_sync::Sync;
use spatipal_core::link::{Down, Up};
use spatipal_core::service::Service;

/// SpatiPal's folder in the shared one: what of it changed during a turn is sent to the device
/// ahead of what the room is asked next.
const PALS_FOLDER: &str = "assistant";

/// One of the owner's machines: trusted, and dialled when it is a host (it has an address).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub fingerprint: Fingerprint,
    /// Where its session is, when it is a host; empty for a device.
    pub address: String,
}

#[derive(Default)]
struct Device {
    /// Its number in the session, while its SpatiPal is there.
    attached: Option<u64>,
    /// When it last asked: what changed in SpatiPal's folder since is sent ahead of a request
    /// for its room, each file once as it then is.
    asked_ms: u64,
    sent: HashMap<String, u64>,
}

#[derive(Default)]
struct State {
    /// The links there are, and which of them are to hosts.
    links: HashSet<u64>,
    hosts: HashMap<u64, Fingerprint>,
    devices: HashMap<u64, Device>,
    dialled: HashSet<Fingerprint>,
    /// Who is let in: paired at this host, and on the roster.
    paired: Vec<Fingerprint>,
    members: Vec<Fingerprint>,
    /// The settings as last said on the links: said again when they are no longer these.
    said: Option<Vec<ConfigFile>>,
}

/// A change in the shared folder is said this long after the last of a burst of them, and at
/// most this long after the first.
const SETTLED: Duration = Duration::from_millis(300);
const SETTLED_MOST: Duration = Duration::from_secs(2);

/// What a host runs for SpatiPal.
#[derive(Clone)]
pub struct Minder {
    me: Fingerprint,
    sides: Arc<Sides>,
    gate: Arc<Gate>,
    sync: Arc<Mutex<Sync>>,
    state: Arc<Mutex<State>>,
    service: Service,
    /// The shared folder: the AI settings in it say which host is chosen.
    shared: Arc<std::path::PathBuf>,
}

/// Which of the hosts that are on holds the session: the one chosen if it is among them, else
/// the lowest fingerprint. `on` is this host and those linked.
pub fn holder(chosen: &str, on: &[String]) -> Option<String> {
    on.iter().find(|fp| !chosen.is_empty() && fp.eq_ignore_ascii_case(chosen)).or_else(|| on.iter().min()).cloned()
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

impl Minder {
    /// Begin: the session, and the side links listened for at `listen` (the host's own address,
    /// at the side port). `sync` is the host's shared settings, in the folder `shared`, which
    /// its session's link uses too. The folder is watched: what changes in it -- by this host,
    /// by its session, by another machine's link -- is said on every link, with nothing looked
    /// at in between.
    pub fn start(identity: &Identity, name: &str, listen: SocketAddr, sync: Arc<Mutex<Sync>>, shared: &std::path::Path) -> Result<Minder, String> {
        // Itself too: a machine that is a host and a room in one links its room to its host.
        let gate = Arc::new(Gate::new(vec![identity.fingerprint()]));
        let (sides, events) = Sides::start(identity, name, Some((listen, gate.clone())), || {})?;
        let minder = Minder { me: identity.fingerprint(), sides: Arc::new(sides), gate, sync, state: Default::default(), service: Service::start(name), shared: Arc::new(shared.to_path_buf()) };
        minder.settle();
        let m = minder.clone();
        std::thread::Builder::new().name("minder".into()).spawn(move || m.run(events)).map_err(|e| e.to_string())?;
        let (changed, changes) = std::sync::mpsc::channel::<()>();
        // Told of changes only (`spatipal_core::watch::watcher`): a file or folder opened or read
        // in the shared folder -- the roster read, the folders listed by the room and the host --
        // woke this watcher's thread for each, some 12 times a second with nothing changing.
        // A watch that lost track -- a rescan, an error -- is a change too: looked at again
        // (`spatipal_core::watch::is_change`).
        let watcher = spatipal_core::watch::watcher(move |event: notify::Result<notify::Event>| {
            if spatipal_core::watch::is_change(&event) {
                let _ = changed.send(());
            }
        });
        let _ = std::fs::create_dir_all(shared);
        match watcher.and_then(|mut w| notify::Watcher::watch(&mut w, shared, notify::RecursiveMode::Recursive).map(|_| w)) {
            Ok(watcher) => {
                let m = minder.clone();
                std::thread::Builder::new()
                    .name("minder-settings".into())
                    .spawn(move || {
                        let _watcher = watcher;
                        while changes.recv().is_ok() {
                            let first = Instant::now();
                            while first.elapsed() < SETTLED_MOST && changes.recv_timeout(SETTLED).is_ok() {}
                            m.say_settings();
                            // The host chosen may be another now.
                            m.settle();
                        }
                    })
                    .map_err(|e| e.to_string())?;
            }
            Err(e) => log::warn!("side: {} cannot be watched ({e}): what changes here is said when another machine says its own", shared.display()),
        }
        log::info!("pal: this host keeps SpatiPal's session; side links at {}", minder.listening().map(|a| a.to_string()).unwrap_or_default());
        Ok(minder)
    }

    /// This host is stopping: every link is ended, so that another host holds the session at
    /// once.
    pub fn stop(&self) {
        self.service.set_holder(false);
        self.sides.close();
    }

    /// Where the side links are listened for.
    pub fn listening(&self) -> Option<SocketAddr> {
        self.sides.listening
    }

    /// Whether this host holds the session now.
    pub fn holds(&self) -> bool {
        self.service.holder()
    }

    /// These are let in as well as the roster's: the machines paired at this host, before the
    /// roster has been read or when it has none.
    pub fn trust(&self, paired: &[Fingerprint]) {
        let mut state = self.state.lock().unwrap();
        state.paired = paired.to_vec();
        let mut all = state.paired.clone();
        all.extend(state.members.iter().copied());
        all.push(self.me);
        self.gate.set_paired(all);
    }

    /// The owner's machines, as the roster has them now: these are let in, and the hosts among
    /// them that this one is to dial are dialled.
    pub fn set_members(&self, members: &[Member]) {
        let mut state = self.state.lock().unwrap();
        state.members = members.iter().map(|m| m.fingerprint).collect();
        let mut all = state.paired.clone();
        all.extend(state.members.iter().copied());
        all.push(self.me);
        self.gate.set_paired(all);
        let to_dial: HashSet<Fingerprint> = members.iter().filter(|m| !m.address.is_empty() && self.me.to_string() < m.fingerprint.to_string()).map(|m| m.fingerprint).collect();
        for gone in state.dialled.difference(&to_dial) {
            self.sides.forget(*gone);
        }
        for m in members.iter().filter(|m| to_dial.contains(&m.fingerprint)) {
            // Said again each time: an address that changed is the one dialled from now.
            self.sides.dial(m.fingerprint, &m.address);
        }
        state.dialled = to_dial;
    }

    /// The settings as they are now, said on every link if they are not as last said there.
    /// (Its own account of what was said: [`Sync::changed`]'s is the session's link's.)
    fn say_settings(&self) {
        let files = {
            let mut sync = self.sync.lock().unwrap();
            // Held, for a rig (`spatiand_sync::Sync::held`): nothing said, and the manifest said
            // anew whatever it is once the hold has gone.
            if sync.held() {
                self.state.lock().unwrap().said = None;
                return;
            }
            sync.manifest()
        };
        let links: Vec<u64> = {
            let mut state = self.state.lock().unwrap();
            if state.said.as_ref() == Some(&files) {
                return;
            }
            state.said = Some(files.clone());
            state.links.iter().copied().collect()
        };
        for link in links {
            self.sides.say(link, Side::Sync(ConfigSync::Manifest { files: files.clone() }));
        }
    }

    /// Whether this host holds the session, of those linked and itself ([`holder`]).
    fn settle(&self) {
        let me = self.me.to_string();
        let mut on: Vec<String> = self.state.lock().unwrap().hosts.values().map(|f| f.to_string()).collect();
        on.push(me.clone());
        let chosen = spatiand_ai::AiSettings::load(&self.shared).pal_host;
        self.service.set_holder(holder(&chosen, &on).as_deref() == Some(me.as_str()));
    }

    fn run(&self, events: Receiver<Event>) {
        for event in events {
            match event {
                Event::Linked { link, who, name, host, .. } => {
                    log::info!("side: linked with {name} ({})", who.short());
                    {
                        let mut state = self.state.lock().unwrap();
                        state.links.insert(link);
                        if host {
                            state.hosts.insert(link, who);
                        } else {
                            state.devices.insert(link, Device::default());
                        }
                    }
                    let hello = self.sync.lock().unwrap().hello();
                    self.sides.say(link, Side::Sync(hello));
                    if host {
                        self.settle();
                    }
                }
                Event::Unlinked { link } => {
                    let (device, was_host) = {
                        let mut state = self.state.lock().unwrap();
                        state.links.remove(&link);
                        (state.devices.remove(&link), state.hosts.remove(&link).is_some())
                    };
                    if let Some(attached) = device.and_then(|d| d.attached) {
                        self.service.detach(attached);
                    }
                    if was_host {
                        self.settle();
                    }
                }
                Event::Said { link, said: Side::Sync(what) } => {
                    let replies = self.sync.lock().unwrap().handle(what);
                    for reply in replies {
                        self.sides.say(link, Side::Sync(reply));
                    }
                }
                Event::Said { link, said: Side::Pal(json) } => match serde_json::from_str::<Up>(&json) {
                    Ok(up) => self.pal_said(link, up),
                    Err(e) => log::debug!("pal: something this host does not know: {e}"),
                },
                Event::Said { .. } => {}
            }
        }
    }

    /// **The session is never called with this minder's lock held** (round 3 of the review of
    /// 2026-12-22): the session tells a device what is for it under its own lock, and that comes
    /// here ([`Minder::tell`]), which takes this one's -- so a hello that attached the device under
    /// this lock took the session's inside it, the other order, and the two could each wait for
    /// the other for good. What is to be done is decided under this lock, which is let go; the
    /// session is called; the lock is taken again to keep what it said.
    fn pal_said(&self, link: u64, up: Up) {
        let (attached, attach) = {
            let mut state = self.state.lock().unwrap();
            let Some(device) = state.devices.get_mut(&link) else { return };
            match &up {
                Up::Hello { .. } if device.attached.is_none() => (None, true),
                Up::Bye => {
                    let gone = device.attached.take();
                    drop(state);
                    if let Some(gone) = gone {
                        self.service.detach(gone);
                    }
                    return;
                }
                Up::Ask(_) => {
                    device.asked_ms = now_ms();
                    device.sent.clear();
                    (device.attached, false)
                }
                _ => (device.attached, false),
            }
        };
        let attached = if attach {
            let minder = self.clone();
            let number = self.service.attach(move |down| minder.tell(link, down));
            let mut state = self.state.lock().unwrap();
            match state.devices.get_mut(&link) {
                Some(device) if device.attached.is_none() => {
                    device.attached = Some(number);
                    Some(number)
                }
                // (Gone meanwhile, or attached already: the one just made is let go.)
                device => {
                    let kept = device.and_then(|d| d.attached);
                    drop(state);
                    self.service.detach(number);
                    kept
                }
            }
        } else {
            attached
        };
        if let Some(attached) = attached {
            self.service.heard(attached, up);
        }
    }

    /// What the session has for the device on `link`. Before its room is asked anything, what
    /// the turn has changed in SpatiPal's folder goes ahead on the same link: the room is asked
    /// to show what was made a moment ago.
    fn tell(&self, link: u64, down: Down) {
        if matches!(down, Down::Room { .. }) {
            let since = self.state.lock().unwrap().devices.get(&link).map(|d| d.asked_ms);
            if let Some(since) = since.filter(|s| *s > 0) {
                let files = self.sync.lock().unwrap().files_since(since, PALS_FOLDER);
                let mut state = self.state.lock().unwrap();
                if let Some(device) = state.devices.get_mut(&link) {
                    for (path, modified, message) in files {
                        if device.sent.insert(path, modified) != Some(modified) {
                            self.sides.say(link, Side::Sync(message));
                        }
                    }
                }
            }
        }
        match serde_json::to_string(&down) {
            Ok(json) => self.sides.say(link, Side::Pal(json)),
            Err(e) => log::warn!("pal: could not be said: {e}"),
        }
    }
}

/// The side port of a host whose session is at `port`.
pub fn side_port(port: u16) -> u16 {
    side::port(port)
}

#[cfg(test)]
mod chosen {
    #[test]
    fn the_host_chosen_holds_the_session_while_it_is_on_and_the_lowest_otherwise() {
        let on = ["bb".to_string(), "aa".to_string(), "cc".to_string()];
        assert_eq!(super::holder("", &on).as_deref(), Some("aa"));
        assert_eq!(super::holder("CC", &on).as_deref(), Some("cc"));
        // The one chosen is off: settled as with none chosen.
        assert_eq!(super::holder("dd", &on).as_deref(), Some("aa"));
        assert_eq!(super::holder("dd", &[]), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spatipal_core::brain::testing::stand_in;
    use spatipal_core::brain::Told;
    use spatipal_core::link::Ask;
    use spatipal_core::store::{self, Chat, Said, Settings};
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    /// A folder of this test's own, beside its program (on the share).
    fn scratch(name: &str) -> PathBuf {
        let folder = std::env::current_exe().unwrap().with_extension(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    struct Host {
        identity: Identity,
        minder: Minder,
        shared: PathBuf,
    }

    impl Host {
        fn start(name: &str) -> Host {
            let identity = Identity::new().unwrap();
            let folder = scratch(name);
            let shared = folder.join("apps");
            std::fs::create_dir_all(&shared).unwrap();
            let sync = Arc::new(Mutex::new(Sync::open(shared.clone(), folder.join("local"))));
            let minder = Minder::start(&identity, name, "127.0.0.1:0".parse().unwrap(), sync, &shared).unwrap();
            Host { identity, minder, shared }
        }

        /// As the roster would have it: where its session would be, the port before.
        fn member(&self) -> Member {
            Member { fingerprint: self.identity.fingerprint(), address: format!("127.0.0.1:{}", self.minder.listening().unwrap().port() - 1) }
        }
    }

    fn until(what: &str, mut is: impl FnMut() -> bool) {
        let began = Instant::now();
        while !is() {
            assert!(began.elapsed() < Duration::from_secs(15), "{what}: not in 15 s");
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    /// A device's side: links to both hosts, and what each said to its SpatiPal.
    struct Device {
        sides: Sides,
        events: Receiver<Event>,
        /// By link: whose it is.
        hosts: HashMap<u64, Fingerprint>,
    }

    impl Device {
        fn pal(&mut self, link: u64, up: &Up) {
            self.sides.say(link, Side::Pal(serde_json::to_string(up).unwrap()));
        }

        /// What comes next for SpatiPal, and on which link; links coming and going are noted,
        /// and a room asked is answered with nothing.
        fn next(&mut self) -> (u64, Down) {
            loop {
                match self.events.recv_timeout(Duration::from_secs(15)).expect("the hosts said nothing more") {
                    Event::Linked { link, who, .. } => {
                        self.hosts.insert(link, who);
                        self.pal(link, &Up::Hello { name: "deck".into(), glasses: true, can: Vec::new(), utc_offset: None });
                    }
                    Event::Unlinked { link } => {
                        self.hosts.remove(&link);
                    }
                    Event::Said { link, said: Side::Pal(json) } => {
                        let down: Down = serde_json::from_str(&json).unwrap();
                        if let Down::Room { id, .. } = &down {
                            self.pal(link, &Up::Room { id: *id, answer: "{}".into() });
                            continue;
                        }
                        return (link, down);
                    }
                    Event::Said { .. } => {}
                }
            }
        }
    }

    #[test]
    fn two_hosts_keep_in_step_one_holds_the_session_and_the_other_takes_it_when_that_one_stops() {
        store::keep_in(scratch("pal").join("apps"));
        let (a, b) = (Host::start("alder"), Host::start("birch"));
        let device = Identity::new().unwrap();
        let members = vec![a.member(), b.member(), Member { fingerprint: device.fingerprint(), address: String::new() }];
        a.minder.set_members(&members);
        b.minder.set_members(&members);
        // Linked, the lower fingerprint holds the session and the other does not.
        until("one host to hold the session", || a.minder.holds() != b.minder.holds());
        let (holder, other) = if a.minder.holds() { (&a, &b) } else { (&b, &a) };
        assert!(holder.identity.fingerprint().to_string() < other.identity.fingerprint().to_string());

        // What is kept on one is on the other, with no device between them and nobody asking:
        // the folder's change is seen and said.
        std::fs::create_dir_all(other.shared.join("assistant")).unwrap();
        std::fs::write(other.shared.join("assistant/note.json"), "{\"kept\":1}").unwrap();
        until("the file to reach the other host", || std::fs::read_to_string(holder.shared.join("assistant/note.json")).is_ok_and(|t| t == "{\"kept\":1}"));

        // A device links to both; each says whether it holds the session.
        let (sides, events) = Sides::start(&device, "deck", None, || {}).unwrap();
        let mut deck = Device { sides, events, hosts: HashMap::new() };
        deck.sides.dial(a.identity.fingerprint(), &a.member().address);
        deck.sides.dial(b.identity.fingerprint(), &b.member().address);
        let mut holds: HashMap<Fingerprint, bool> = HashMap::new();
        while holds.len() < 2 {
            if let (link, Down::Welcome { holder, .. }) = deck.next() {
                holds.insert(deck.hosts[&link], holder);
            }
        }
        assert!(holds[&holder.identity.fingerprint()] && !holds[&other.identity.fingerprint()]);

        // It asks the one that holds it, and is answered.
        let server = stand_in(|_| vec![(0, "Here.".into())]);
        let ask = |tag: u64, text: &str| {
            let mut ai = spatiand_ai::AiSettings::default();
            ai.hemera = server.clone();
            ai.models.everyday = "a-small-model".into();
            ai.models.larger = String::new();
            let mut chat = Chat::new();
            chat.said.push(Said { role: "user".into(), text: text.into(), at: store::now(), ..Default::default() });
            Up::Ask(Box::new(Ask { tag, chat, settings: Settings::default(), ai, ..Default::default() }))
        };
        let to_holder = *deck.hosts.iter().find(|(_, who)| **who == holder.identity.fingerprint()).unwrap().0;
        deck.pal(to_holder, &ask(1, "are you there?"));
        loop {
            if let (link, Down::Told { tag: 1, told: Told::Done(said) }) = deck.next() {
                assert_eq!((link, said.text.as_str()), (to_holder, "Here."));
                break;
            }
        }

        // That host stops: the other is told at once, holds the session, says so, and answers.
        holder.minder.stop();
        let to_other = loop {
            if let (link, Down::Holder { holder: true }) = deck.next() {
                break link;
            }
        };
        assert_eq!(deck.hosts[&to_other], other.identity.fingerprint());
        assert!(other.minder.holds());
        deck.pal(to_other, &ask(2, "and you?"));
        loop {
            if let (link, Down::Told { tag: 2, told: Told::Done(said) }) = deck.next() {
                assert_eq!((link, said.text.as_str()), (to_other, "Here."));
                break;
            }
        }
    }
}
