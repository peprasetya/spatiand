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
use spatiand_stream::{ConfigSync, Fingerprint, Gate, Identity};
use spatiand_sync::roster::Roster;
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
    /// How far its settings are from being in step with this host's, since it linked.
    opening: Opening,
}

/// **The first exchange of the settings on a device's link**: what it says it has is asked for where
/// that is newer, and until what a task is begun by has come ([`begun_by`]) the session is told to
/// wait with what waited for it (`Service::settings_to_come`).
#[derive(Default)]
struct Opening {
    /// The files still to come, once it has said what it has.
    coming: Option<HashSet<String>>,
    /// Some came.
    changed: bool,
    over: bool,
}

impl Opening {
    /// The device said `what` of the settings, and is answered `replies`: whether that is the end
    /// of it, and whether anything changed here.
    fn said(&mut self, what: &Told, replies: &[ConfigSync]) -> Option<bool> {
        if self.over {
            return None;
        }
        match what {
            Told::Has => {
                let wanted = replies.iter().filter_map(|r| if let ConfigSync::Want { paths } = r { Some(paths) } else { None }).flatten();
                self.coming = Some(wanted.filter(|path| begun_by(path)).cloned().collect());
            }
            // (Held, for a rig: it says nothing of its files.)
            Told::Nothing => self.coming = self.coming.take().or_else(|| Some(HashSet::new())),
            Told::Came(path) => {
                self.changed |= begun_by(path);
                if let Some(coming) = &mut self.coming {
                    coming.remove(path);
                }
            }
            // One that was asked for is another there now, and asked for again; or it has been deleted there, or is here
            // already, and nothing more comes of it.
            Told::Says(paths) => {
                for path in paths.iter().filter(|path| !replies.iter().any(|r| matches!(r, ConfigSync::Want { paths } if paths.contains(path)))) {
                    self.comes_no_more(path);
                }
            }
            // (The rest of it is not asked for: another link has brought it.)
            Told::Piece(path) if !replies.iter().any(|r| matches!(r, ConfigSync::More { path: more, .. } if more == path)) => self.comes_no_more(path),
            Told::Piece(_) | Told::Other => {}
        }
        self.over = self.coming.as_ref().is_some_and(HashSet::is_empty);
        self.over.then_some(self.changed)
    }

    /// This one is not waited for any longer, if it was: what is here of it is what there is, and that may be another than was.
    fn comes_no_more(&mut self, path: &String) {
        if self.coming.as_mut().is_some_and(|coming| coming.remove(path)) {
            self.changed = true;
        }
    }
}

/// What a device said of the settings, as the first exchange goes by it ([`Opening`]).
enum Told {
    /// All the files it has.
    Has,
    /// Nothing asked for, and nothing said.
    Nothing,
    /// The file is here whole, or its deletion.
    Came(String),
    /// A piece of the file, and not its last.
    Piece(String),
    /// These files have changed there, or gone.
    Says(Vec<String>),
    Other,
}

impl Told {
    fn of(what: &ConfigSync) -> Told {
        match what {
            ConfigSync::Manifest { .. } => Told::Has,
            ConfigSync::Want { paths } if paths.is_empty() => Told::Nothing,
            ConfigSync::File { path, .. } => Told::Came(path.clone()),
            ConfigSync::Part { path, total, offset, bytes, .. } if offset + bytes.len() as u64 >= *total => Told::Came(path.clone()),
            ConfigSync::Part { path, .. } => Told::Piece(path.clone()),
            ConfigSync::Changes { files } => Told::Says(files.iter().map(|f| f.path.clone()).collect()),
            _ => Told::Other,
        }
    }
}

/// Whether a task is begun by what is in this file: the AI settings, SpatiPal's own, the reminders, a
/// pal's words and memory -- not the chats, nor a figure or a move of many megabytes.
fn begun_by(path: &str) -> bool {
    path == "ai.json" || path == "assistant.json" || (path.starts_with("assistant/") && !path.starts_with("assistant/chats/") && (path.ends_with(".json") || path.ends_with(".md")))
}

#[derive(Default)]
struct State {
    /// The links there are, each with whose it is, and which of them are to hosts.
    links: HashMap<u64, Fingerprint>,
    hosts: HashMap<u64, Fingerprint>,
    devices: HashMap<u64, Device>,
    dialled: HashSet<Fingerprint>,
    /// Who is let in: paired at this host, and on the roster.
    paired: Vec<Fingerprint>,
    members: Vec<Fingerprint>,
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
        // By the watch that the settings' sync has of it, which is told of changes only, never of a file opened
        // or read; one that lost track is a change too. (This had one of its own: one more of the 128 that
        // the system lets an account have, and where there was none left it heard of nothing here again.)
        let _ = std::fs::create_dir_all(shared);
        let heard = spatiand_sync::on_change(shared, move |_| {
            let _ = changed.send(());
        });
        let m = minder.clone();
        std::thread::Builder::new()
            .name("minder-settings".into())
            .spawn(move || {
                let _heard = heard;
                while changes.recv().is_ok() {
                    let first = Instant::now();
                    while first.elapsed() < SETTLED_MOST && changes.recv_timeout(SETTLED).is_ok() {}
                    m.say_settings();
                    // The host chosen may be another now.
                    m.settle();
                }
            })
            .map_err(|e| e.to_string())?;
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
        self.let_in_only_these(&state);
    }

    /// Those paired here and those on the roster, and this host itself, are let in; and a link that is up with any
    /// other is ended. **A device removed was kept from linking again and not hung up on**: with its side link up,
    /// as every device has one all the time, it was told each change of the settings -- the new key of the list, sign-ins,
    /// chats -- for as long as it held the link, and what it changed was taken.
    fn let_in_only_these(&self, state: &State) {
        let mut all = state.paired.clone();
        all.extend(state.members.iter().copied());
        all.push(self.me);
        let out: HashSet<Fingerprint> = state.links.values().filter(|who| !all.contains(who)).copied().collect();
        self.gate.set_paired(all);
        for who in out {
            self.hang_up(who);
        }
    }

    fn hang_up(&self, who: Fingerprint) {
        log::info!("side: {} is not one of the owner's machines any more: hung up on", who.short());
        self.sides.hang_up(who);
    }

    /// Whether `who` may be told anything, and heard: let in, and not removed a moment ago -- the list on the disk is
    /// asked, which is there before whoever keeps it has told this host of it.
    fn may_hear(&self, who: &Fingerprint) -> bool {
        self.gate.admits(who) && !Roster::is_removed(&self.shared, &who.to_string())
    }

    /// The owner's machines, as the roster has them now: these are let in, and the hosts among
    /// them that this one is to dial are dialled.
    pub fn set_members(&self, members: &[Member]) {
        let mut state = self.state.lock().unwrap();
        state.members = members.iter().map(|m| m.fingerprint).collect();
        self.let_in_only_these(&state);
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

    /// What changed in the settings, said on every link that has not been told it: as only what
    /// changed to an end that reads that, else as the whole manifest ([`Sync::changed_on`], which
    /// keeps each link's account apart from the others' and from the session's). Held, for a rig
    /// (`spatiand_sync::Sync::held`), nothing is said, and the manifest is said anew once the hold
    /// has gone.
    fn say_settings(&self) {
        let (links, out): (Vec<_>, Vec<_>) = self.state.lock().unwrap().links.clone().into_iter().partition(|(_, who)| self.may_hear(who));
        for (_, who) in out {
            self.hang_up(who);
        }
        let said: Vec<(u64, ConfigSync)> = {
            let mut sync = self.sync.lock().unwrap();
            links.into_iter().filter_map(|(link, _)| sync.changed_on(link).map(|what| (link, what))).collect()
        };
        for (link, what) in said {
            self.sides.say(link, Side::Sync(what));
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
                    // (Let in as it knocked, and taken off the list before it had said its name.)
                    {
                        let mut state = self.state.lock().unwrap();
                        if !self.may_hear(&who) {
                            self.hang_up(who);
                            continue;
                        }
                        log::info!("side: linked with {name} ({})", who.short());
                        state.links.insert(link, who);
                        if host {
                            state.hosts.insert(link, who);
                        } else {
                            state.devices.insert(link, Device::default());
                        }
                    }
                    let hello = self.sync.lock().unwrap().hello_on(link);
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
                    self.sync.lock().unwrap().unlinked(link);
                    if let Some(attached) = device.and_then(|d| d.attached) {
                        self.service.detach(attached);
                    }
                    if was_host {
                        self.settle();
                    }
                }
                Event::Said { link, said: Side::Sync(what), .. } => {
                    let who = self.state.lock().unwrap().links.get(&link).copied();
                    let Some(who) = who.filter(|who| self.may_hear(who)) else { continue };
                    let told = Told::of(&what);
                    let replies = {
                        let (mut sync, who) = (self.sync.lock().unwrap(), who.to_string());
                        sync.crossed(&who, [&what]);
                        let replies = sync.handle_on(link, what);
                        sync.crossed(&who, &replies);
                        replies
                    };
                    let settled = self.state.lock().unwrap().devices.get_mut(&link).and_then(|d| d.opening.said(&told, &replies).map(|changed| (d.attached, changed)));
                    for reply in replies {
                        self.sides.say(link, Side::Sync(reply));
                    }
                    if let Some((Some(attached), changed)) = settled {
                        self.service.settings_are_here(attached, changed);
                    }
                }
                Event::Said { link, said: Side::Pal(json), .. } => match serde_json::from_str::<Up>(&json) {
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
            // (Its settings may all be here before it says hello -- the room links first, its SpatiPal
            // after: then how the buddy last asked is from before them all the same, and that some
            // came was told to nobody.)
            let (to_come, came) = self.state.lock().unwrap().devices.get_mut(&link).map_or((false, false), |d| (!d.opening.over, d.opening.over && std::mem::take(&mut d.opening.changed)));
            if to_come {
                self.service.settings_to_come(number);
            } else if came {
                self.service.settings_are_here(number, true);
            }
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
            let (since, who) = {
                let state = self.state.lock().unwrap();
                (state.devices.get(&link).map(|d| d.asked_ms), state.links.get(&link).map(|who| who.to_string()).unwrap_or_default())
            };
            if let Some(since) = since.filter(|s| *s > 0) {
                let files = {
                    let mut sync = self.sync.lock().unwrap();
                    let files = sync.files_since(since, PALS_FOLDER);
                    sync.crossed(&who, files.iter().map(|(_, _, message)| message));
                    files
                };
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
                    Event::Said { link, said: Side::Pal(json), .. } => {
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
        keep_the_pal_here();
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
        // And each knows that a file went by between them, for whoever asks before it is restarted.
        for (one, its_other) in [(&a, &b), (&b, &a)] {
            let lately = one.minder.sync.lock().unwrap().crossings().lately(Duration::from_secs(60));
            assert_eq!(lately.into_iter().map(|(with, _)| with).collect::<Vec<_>>(), [its_other.identity.fingerprint().to_string()]);
        }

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

    /// SpatiPal's own folder, one for this program's tests, which run at once.
    fn keep_the_pal_here() {
        static HERE: std::sync::Once = std::sync::Once::new();
        HERE.call_once(|| store::keep_in(scratch("pal").join("apps")));
    }

    /// What a device that says nothing hears of the settings on its links to a host in this time: the files named to it,
    /// and whether its last link has ended.
    fn heard(events: &Receiver<Event>, time: Duration) -> (Vec<String>, bool) {
        let (mut files, mut ended) = (Vec::new(), false);
        let until = Instant::now() + time;
        while let Ok(event) = events.recv_timeout(until.saturating_duration_since(Instant::now())) {
            match event {
                Event::Linked { .. } => ended = false,
                Event::Unlinked { .. } => ended = true,
                Event::Said { said: Side::Sync(ConfigSync::Manifest { files: named, .. } | ConfigSync::Changes { files: named }), .. } => files.extend(named.into_iter().map(|f| f.path)),
                Event::Said { .. } => {}
            }
        }
        (files, ended)
    }

    /// **A device that is removed is hung up on, on the side link too, and told nothing of what comes after**: neither
    /// the key made for the list as it is removed, before the host has been told of the removal, nor a setting changed later.
    #[test]
    fn a_device_that_is_removed_is_hung_up_on_and_told_nothing_more() {
        keep_the_pal_here();
        // (By the list on the disk alone; and by what whoever keeps the list tells the host, for one that the disk
        // says nothing of.)
        for by_the_disk in [true, false] {
            let host = Host::start(if by_the_disk { "hazel" } else { "rowan" });
            let roster = Roster::open(&host.shared, &host.shared.with_file_name("local"));
            let device = Identity::new().unwrap();
            roster.note(&host.identity.fingerprint().to_string(), "host", "somewhere", true);
            roster.note(&device.fingerprint().to_string(), "lost phone", "", true);
            let member = Member { fingerprint: device.fingerprint(), address: String::new() };
            host.minder.set_members(&[member.clone()]);
            let (sides, events) = Sides::start(&device, "lost phone", None, || {}).unwrap();
            sides.dial(host.identity.fingerprint(), &host.member().address);
            let (files, ended) = heard(&events, Duration::from_secs(3));
            assert!(files.contains(&"roster/user.key".into()) && !ended, "linked, and told of the settings: {files:?}");
            if by_the_disk {
                roster.remove("lost phone").unwrap();
            } else {
                host.minder.set_members(&[]);
                std::thread::sleep(Duration::from_millis(300));
            }
            std::fs::write(host.shared.join("sign-ins.json"), "{}").unwrap();
            let (files, ended) = heard(&events, Duration::from_secs(4));
            assert!(files.is_empty(), "it was told of {files:?}");
            assert!(ended, "it is still linked");
            // Paired again, it is let in again.
            roster.pair(&device.fingerprint().to_string(), "lost phone", "");
            host.minder.set_members(&[member]);
            until("the device to be linked again", || heard(&events, Duration::from_secs(1)).0.contains(&"sign-ins.json".into()));
        }
    }

    /// **The first exchange is over though a file asked for does not come**: the device has deleted it meanwhile, and says that;
    /// or another link has brought it -- its session's, on which it is asked for as well -- and the rest of its pieces are not asked
    /// for. What waited for the device's settings waited for that file until the buddy did something there.
    #[test]
    fn the_first_exchange_ends_though_a_file_asked_for_does_not_come() {
        let folder = scratch("first-exchange");
        let end = |name: &str| (Sync::open(folder.join(name).join("apps"), folder.join(name).join("local")), folder.join(name).join("apps"));
        let ((mut host, _), (mut device, there)) = (end("host"), end("device"));
        const SMALL: &str = "assistant/reminders.json";
        const LARGE: &str = "assistant/pals/her/moves/dance.json";
        for by_deletion in [true, false] {
            let link = if by_deletion { 1 } else { 2 };
            let file = there.join(if by_deletion { SMALL } else { LARGE });
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, vec![b'x'; if by_deletion { 10 } else { 1_200_000 }]).unwrap();
            let mut opening = Opening::default();
            let mut said = |host: &mut Sync, what: ConfigSync| {
                let told = super::Told::of(&what);
                let replies = host.handle_on(link, what);
                (opening.said(&told, &replies), replies)
            };
            let (hosts, devices) = (host.hello_on(link), device.hello_on(link));
            device.handle_on(link, hosts);
            let (over, replies) = said(&mut host, devices);
            let wants = replies.into_iter().find(|r| matches!(r, ConfigSync::Want { .. })).expect("asked for");
            assert_eq!(over, None, "it is still to come");
            let over = if by_deletion {
                std::fs::remove_file(&file).unwrap();
                assert!(device.handle_on(link, wants).is_empty(), "there is nothing to send");
                until("the deletion to be said", || device.changed_on(link).is_some_and(|what| said(&mut host, what).0 == Some(true)));
                Some(true)
            } else {
                let first = device.handle_on(link, wants).remove(0);
                let (over, mut more) = said(&mut host, first);
                assert_eq!((over, more.len()), (None, 1), "the next piece is asked for");
                // All of it comes on another link before the next piece does here.
                let (hosts, devices) = (host.hello_on(9), device.hello_on(9));
                let mut to_device = host.handle_on(9, devices);
                device.handle_on(9, hosts);
                while !to_device.is_empty() {
                    let to_host: Vec<ConfigSync> = to_device.drain(..).flat_map(|m| device.handle_on(9, m)).collect();
                    to_device = to_host.into_iter().flat_map(|m| host.handle_on(9, m)).collect();
                }
                let second = device.handle_on(link, more.remove(0)).remove(0);
                said(&mut host, second).0
            };
            assert_eq!(over, Some(true), "waited for still, by deletion: {by_deletion}");
        }
        let _ = std::fs::remove_dir_all(&folder);
    }
}
