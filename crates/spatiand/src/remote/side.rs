//! This device's side links: to every host of the owner's, beside any session.
//!
//! A session ([`super::session`]) is with the hosts whose windows are shown here; a host on the
//! owner's list that nobody has asked for is not connected to at all, since connecting takes its
//! windows. A side link (`spatiand_stream::side`) takes nothing: there is one to every host,
//! always, and on it
//!
//! - the shared settings are kept in step, as a session keeps them, with hosts no session is
//!   with as well;
//! - **the assistant talks to the host that keeps its mind** (`spatipal_host`). The room does
//!   not read what they say: the assistant asks `{"do":"host","to":…,"say":…}` and is told
//!   `{"host":{"from":…,"said":…}}`, of links coming and going
//!   (`{"host":{"linked":…}}`, `{"host":{"unlinked":…}}`), and of the glasses put on or taken off
//!   while there are links (`{"host":{"glasses":…}}`).
//!
//! What the assistant has changed in its folder goes ahead of what it asks a host: the chat it
//! asks about is there when the question is.
//!
//! A session that draws the room tends them once a frame ([`SideLinks::tend`]); one that draws
//! none has no frame, and tends them when something has happened for it ([`SideLinks::stirred`]). It
//! waits for no disk there: what is said of the settings, and what goes in order with it, is each link's
//! own thread's ([`super::settings`]).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use spatiand_stream::side::{Event, Side, Sides};
use spatiand_stream::{Fingerprint, Identity};

use super::settings::Exchange;

/// As a session says its settings: looked at this often, said when they changed.
const SETTINGS_EVERY: Duration = Duration::from_secs(3);

/// The assistant's folder in the shared one.
const PALS_FOLDER: &str = "assistant";

/// What the assistant asked to have said, and to which host (its fingerprint).
static TO_SAY: Mutex<Vec<(String, Value)>> = Mutex::new(Vec::new());

/// The hosts linked now: fingerprint and name.
static LINKED: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// Something came on a link, or the assistant has something for a host, since the links were last
/// tended for it ([`SideLinks::stirred`]). Raised after what it tells of is there to be found, and
/// taken down before that is looked for: nothing is missed between the two.
static STIRRED: AtomicBool = AtomicBool::new(false);

fn stir() {
    STIRRED.store(true, Ordering::Release);
    // Tended on the loop's next pass: now, where it sleeps with no glasses (the phone's, the Mac's).
    crate::wake::room();
}

/// The assistant has this for the host `to`.
pub fn say(to: &str, what: Value) {
    TO_SAY.lock().unwrap().push((to.to_string(), what));
    stir();
}

/// The hosts linked now, for the assistant.
pub fn linked() -> Value {
    let hosts: Vec<Value> = LINKED.lock().unwrap().iter().map(|(fp, name)| json!({"fingerprint": fp, "name": name})).collect();
    json!({"hosts": hosts, "glasses": glasses()})
}

fn glasses() -> bool {
    super::GLASSES_ON.load(std::sync::atomic::Ordering::Relaxed)
}

/// What the assistant is told of a host that is linked: which one, and what to tell it of this
/// device -- what it is called, and whether glasses are on.
fn linked_with(who: &Fingerprint, name: &str) -> Value {
    json!({"host": {"linked": who.to_string(), "name": name, "here": crate::system::machine_name(), "glasses": glasses()}})
}

/// A room that stops says so: its hosts know at once that the buddy has gone from it (a
/// question asked there then waits for them), not after the link's silence.
impl Drop for SideLinks {
    fn drop(&mut self) {
        self.sides.close();
        // The goodbyes are sent from the links' own thread: a moment for them to go.
        std::thread::sleep(std::time::Duration::from_millis(120));
    }
}

/// A link that is up.
struct Linked {
    who: Fingerprint,
    name: String,
    /// The settings on it, and whatever else is said on it, in its turn.
    settings: Exchange,
    /// What of the assistant's folder its host has been sent ahead.
    sent: Arc<Mutex<HashMap<String, u64>>>,
}

pub struct SideLinks {
    sides: Arc<Sides>,
    events: Receiver<Event>,
    /// The room's one list of the shared settings, which a session has too: each link by an
    /// account of its own.
    settings: Arc<Mutex<spatiand_sync::Sync>>,
    settings_said: Instant,
    /// The links that are up.
    links: HashMap<u64, Linked>,
    /// The hosts dialled: fingerprint and address.
    hosts: Vec<(Fingerprint, String)>,
    /// Since when what is sent ahead of the assistant's folder is looked for.
    since_ms: u64,
    /// Whether the assistant was in the room when the links were last tended, and whether it was
    /// told then that glasses are on.
    assistant: bool,
    glasses: bool,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

impl SideLinks {
    pub fn start(identity: &Identity, name: &str) -> Option<SideLinks> {
        match Sides::start(identity, name, None, stir) {
            Ok((sides, events)) => Some(SideLinks::on(sides, events, spatiand_sync::shared())),
            Err(why) => {
                log::warn!("side: no links to the owner's hosts beside a session: {why}");
                None
            }
        }
    }

    fn on(sides: Sides, events: Receiver<Event>, settings: Arc<Mutex<spatiand_sync::Sync>>) -> SideLinks {
        SideLinks {
            sides: Arc::new(sides),
            events,
            settings,
            settings_said: Instant::now(),
            links: HashMap::new(),
            hosts: Vec::new(),
            since_ms: now_ms(),
            assistant: false,
            glasses: glasses(),
        }
    }

    /// The hosts there are now: each is dialled, and one no longer among them let go.
    pub fn set_hosts(&mut self, mut hosts: Vec<(Fingerprint, String)>) {
        // This program's own host, where it is one as well as a room (a Mac): on no list.
        if let Some((me, port)) = spatiand_stream::side::listening_here() {
            hosts.retain(|(fp, _)| *fp != me);
            hosts.push((me, format!("127.0.0.1:{}", port.wrapping_sub(1))));
        }
        if hosts == self.hosts {
            return;
        }
        for (gone, _) in self.hosts.iter().filter(|h| !hosts.contains(h)) {
            if !hosts.iter().any(|(fp, _)| fp == gone) {
                self.sides.forget(*gone);
            }
        }
        for (fp, address) in hosts.iter().filter(|h| !self.hosts.contains(h)) {
            self.sides.dial(*fp, address);
        }
        self.hosts = hosts;
    }

    fn links_to(&self, fingerprint: &str) -> Vec<u64> {
        self.links.iter().filter(|(_, linked)| linked.who.to_string().eq_ignore_ascii_case(fingerprint)).map(|(link, _)| *link).collect()
    }

    fn list(&self) {
        *LINKED.lock().unwrap() = self.links.values().map(|linked| (linked.who.to_string(), linked.name.clone())).collect();
    }

    /// Whether there is anything for [`SideLinks::tend`] to do beside its look at the settings: for
    /// a session with no frame to tend the links from, which asks on the pass it makes anyway. A
    /// link has said something, or come or gone; the assistant has something for its host; it has
    /// itself come or gone; the glasses have, with it there. Nothing else is looked at.
    pub fn stirred(&self) -> bool {
        let assistant = crate::assist::present();
        STIRRED.swap(false, Ordering::AcqRel) | (assistant != self.assistant) | (assistant && glasses() != self.glasses)
    }

    /// Once a frame, or when [stirred](SideLinks::stirred): what the links said, what the assistant
    /// has for them, the settings.
    pub fn tend(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Linked { link, who, name, host: true, .. } => {
                    log::info!("side: linked with {name} ({})", who.short());
                    let sides = self.sides.clone();
                    let settings = Exchange::start(self.settings.clone(), who, move |what| sides.say(link, Side::Sync(what)));
                    self.links.insert(link, Linked { who, name: name.clone(), settings, sent: Default::default() });
                    self.list();
                    crate::assist::tell(linked_with(&who, &name));
                }
                // Only hosts are dialled.
                Event::Linked { .. } => {}
                Event::Unlinked { link } => {
                    if let Some(Linked { who, name, .. }) = self.links.remove(&link) {
                        log::info!("side: the link with {name} has ended");
                        self.list();
                        crate::assist::tell(json!({"host": {"unlinked": who.to_string()}}));
                    }
                }
                Event::Said { link, said: Side::Sync(what), held } => {
                    if let Some(linked) = self.links.get(&link) {
                        linked.settings.said(what, held);
                    }
                }
                Event::Said { link, said: Side::Pal(said), .. } => {
                    if let (Some(Linked { who, .. }), Ok(said)) = (self.links.get(&link), serde_json::from_str::<Value>(&said)) {
                        crate::assist::tell(json!({"host": {"from": who.to_string(), "said": said}}));
                    }
                }
                Event::Said { .. } => {}
            }
        }
        // The assistant gone: the host is not left thinking it is here. And come: it is told
        // the hosts there are, which were linked before it was in the room. There all along, it is
        // told of the glasses when they are put on or taken off, and tells its hosts: where one
        // says what nobody asked for just then depends on it.
        let assistant = crate::assist::present();
        let glasses = glasses();
        if assistant && !self.assistant {
            for Linked { who, name, .. } in self.links.values() {
                crate::assist::tell(linked_with(who, name));
            }
        } else if assistant && glasses != self.glasses {
            crate::assist::tell(json!({"host": {"glasses": glasses}}));
        }
        self.glasses = glasses;
        if self.assistant && !assistant {
            for (link, linked) in &self.links {
                self.say_in_turn(*link, linked, false, "\"Bye\"".into());
            }
        }
        self.assistant = assistant;
        for (to, what) in std::mem::take(&mut *TO_SAY.lock().unwrap()) {
            for link in self.links_to(&to) {
                // Its question's chat, and whatever else of its own it has changed, first.
                self.say_in_turn(link, &self.links[&link], what.get("Ask").is_some(), what.to_string());
            }
        }
        if self.settings_said.elapsed() >= SETTINGS_EVERY {
            self.settings_said = Instant::now();
            // Each link by its own account: what it reads, and what it has been told.
            for linked in self.links.values() {
                linked.settings.look();
            }
        }
    }

    /// Say this of the assistant's to a host, after all that was said on its link before; `with_its_files`: and
    /// after what has changed in its folder.
    fn say_in_turn(&self, link: u64, linked: &Linked, with_its_files: bool, what: String) {
        let (sides, sent, since_ms) = (self.sides.clone(), linked.sent.clone(), self.since_ms);
        linked.settings.then(move |settings| {
            if with_its_files {
                let files = settings.lock().unwrap_or_else(|e| e.into_inner()).files_since(since_ms, PALS_FOLDER);
                let mut sent = sent.lock().unwrap();
                for (path, modified, message) in files {
                    if sent.insert(path, modified) != Some(modified) {
                        sides.say(link, Side::Sync(message));
                    }
                }
            }
            sides.say(link, Side::Pal(what));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spatiand_stream::{ConfigSync, Gate};
    use spatiand_sync::Sync;

    /// **The thread that draws the room waits for nobody's disk**: with a session at the settings, or anybody, a pass over the
    /// side links is made at once; what they said is answered when the settings are free, in order: this device's
    /// manifest, then what the assistant changed, and only then what it asks.
    #[test]
    fn the_rooms_thread_does_not_wait_for_the_settings() {
        let place = std::env::temp_dir().join(format!("spatiand-side-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&place);
        let settings = Arc::new(Mutex::new(Sync::open(place.join("apps"), place.join("local"))));
        let (host, device) = (Identity::new().unwrap(), Identity::new().unwrap());
        let gate = Arc::new(Gate::new(vec![device.fingerprint()]));
        let (at_host, at_hosts) = Sides::start(&host, "host", Some(("127.0.0.1:0".parse().unwrap(), gate)), || {}).unwrap();
        let (sides, events) = Sides::start(&device, "device", None, || {}).unwrap();
        let mut side = SideLinks::on(sides, events, settings.clone());
        side.sides.dial(host.fingerprint(), &format!("127.0.0.1:{}", at_host.listening.unwrap().port() - 1));
        let hears = || at_hosts.recv_timeout(Duration::from_secs(20)).expect("the host was told nothing");
        // The settings are taken, as by a session that has a file to put in its place; from before the link is there.
        let held = settings.lock().unwrap();
        let longest = std::cell::Cell::new(Duration::ZERO);
        let passes = |side: &mut SideLinks, until: &mut dyn FnMut(&SideLinks) -> bool| {
            let begun = Instant::now();
            while !until(side) {
                assert!(begun.elapsed() < Duration::from_secs(20), "it did not come");
                let pass = Instant::now();
                side.tend();
                longest.set(longest.get().max(pass.elapsed()));
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let Event::Linked { link, .. } = hears() else { panic!("the device is not linked") };
        passes(&mut side, &mut |side| !side.links.is_empty());
        at_host.say(link, Side::Sync(ConfigSync::Want { paths: vec!["assistant/chat.json".into()] }));
        std::fs::create_dir_all(place.join("apps/assistant")).unwrap();
        std::fs::write(place.join("apps/assistant/chat.json"), "{}").unwrap();
        say(&host.fingerprint().to_string(), json!({"Ask": {"text": "hello"}}));
        side.settings_said = Instant::now() - SETTINGS_EVERY;
        let begun = Instant::now();
        passes(&mut side, &mut |_| begun.elapsed() > Duration::from_millis(300));
        assert!(longest.get() < Duration::from_millis(100), "a pass took {:?}", longest.get());
        assert!(at_hosts.try_recv().is_err(), "nothing can have been said yet");
        drop(held);
        assert!(matches!(hears(), Event::Said { said: Side::Sync(ConfigSync::Manifest { .. }), .. }));
        let mut files = 0;
        loop {
            match hears() {
                Event::Said { said: Side::Sync(ConfigSync::File { path, .. }), .. } => files += usize::from(path == "assistant/chat.json"),
                Event::Said { said: Side::Sync(_), .. } => {}
                Event::Said { said: Side::Pal(what), .. } => break assert!(what.contains("hello")),
                _ => panic!("the link ended"),
            }
        }
        assert!(files > 0, "its question came before its chat");
        // And the link gone, its account is let go of.
        drop(at_host);
        passes(&mut side, &mut |side| side.links.is_empty());
        drop(side);
        let _ = std::fs::remove_dir_all(&place);
    }

    /// **A host taken off the owner's list is told nothing more on the link that is still up**, and nothing it says is taken: the
    /// list is on the disk, with its new key, before the room has let go of the host.
    #[test]
    fn a_host_that_is_removed_is_told_nothing_more() {
        let place = std::env::temp_dir().join(format!("spatiand-side-removed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&place);
        let (apps, local) = (place.join("apps"), place.join("local"));
        let settings = Arc::new(Mutex::new(Sync::open(apps.clone(), local.clone())));
        let (host, device) = (Identity::new().unwrap(), Identity::new().unwrap());
        let roster = spatiand_sync::roster::Roster::open(&apps, &local);
        roster.note(&device.fingerprint().to_string(), "phone", "", true);
        roster.note(&host.fingerprint().to_string(), "lost laptop", "somewhere", true);
        let gate = Arc::new(Gate::new(vec![device.fingerprint()]));
        let (at_host, at_hosts) = Sides::start(&host, "host", Some(("127.0.0.1:0".parse().unwrap(), gate)), || {}).unwrap();
        let (sides, events) = Sides::start(&device, "phone", None, || {}).unwrap();
        let mut side = SideLinks::on(sides, events, settings);
        side.sides.dial(host.fingerprint(), &format!("127.0.0.1:{}", at_host.listening.unwrap().port() - 1));
        // What the host hears of the settings in this time, each message once.
        let mut link_at_host = None;
        let mut heard = |side: &mut SideLinks, time: Duration| {
            let (begun, mut said) = (Instant::now(), Vec::new());
            while begun.elapsed() < time {
                side.tend();
                match at_hosts.try_recv() {
                    Ok(Event::Linked { link, .. }) => link_at_host = Some(link),
                    Ok(Event::Said { said: Side::Sync(what), .. }) => said.push(what),
                    _ => std::thread::sleep(Duration::from_millis(5)),
                }
            }
            (link_at_host, said)
        };
        let (link, said) = heard(&mut side, Duration::from_secs(2));
        assert!(matches!(said[..], [ConfigSync::Manifest { .. }]), "{said:?}");
        let link = link.unwrap();
        at_host.say(link, Side::Sync(ConfigSync::Manifest { files: Vec::new(), reads_changes: true }));
        assert!(heard(&mut side, Duration::from_secs(1)).1.iter().any(|m| matches!(m, ConfigSync::File { path, .. } if path == "roster/user.key")), "a host of the owner's has the key");
        // Taken off the list, and the links looked at before the room has heard of it.
        roster.remove("lost laptop").unwrap();
        side.settings_said = Instant::now() - SETTINGS_EVERY;
        at_host.say(link, Side::Sync(ConfigSync::Want { paths: vec!["roster/user.key".into()] }));
        at_host.say(link, Side::Sync(ConfigSync::File { path: "ai.json".into(), modified_ms: now_ms(), bytes: Some(b"{}".to_vec()) }));
        let said = heard(&mut side, Duration::from_secs(1)).1;
        assert!(said.is_empty(), "it was told {said:?}");
        assert!(!apps.join("ai.json").exists(), "what it said was taken");
        drop(side);
        let _ = std::fs::remove_dir_all(&place);
    }
}
