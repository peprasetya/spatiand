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
//! none has no frame, and tends them when something has happened for it ([`SideLinks::stirred`]).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, TryLockError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use spatiand_stream::side::{Event, Side, Sides};
use spatiand_stream::{Fingerprint, Identity};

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

pub struct SideLinks {
    sides: Sides,
    events: Receiver<Event>,
    /// The room's one list of the shared settings, which a session has too: each link by an
    /// account of its own.
    settings: Arc<Mutex<spatiand_sync::Sync>>,
    settings_said: Instant,
    /// The links that are up, whose, and the settings on each.
    links: HashMap<u64, (Fingerprint, String, spatiand_sync::Link)>,
    /// The hosts dialled: fingerprint and address.
    hosts: Vec<(Fingerprint, String)>,
    /// What of the assistant's folder each host has been sent ahead, and since when it is
    /// looked for.
    sent: HashMap<u64, HashMap<String, u64>>,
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
            Ok((sides, events)) => Some(SideLinks {
                sides,
                events,
                settings: spatiand_sync::shared(),
                settings_said: Instant::now(),
                links: HashMap::new(),
                hosts: Vec::new(),
                sent: HashMap::new(),
                since_ms: now_ms(),
                assistant: false,
                glasses: glasses(),
            }),
            Err(why) => {
                log::warn!("side: no links to the owner's hosts beside a session: {why}");
                None
            }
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
        self.links.iter().filter(|(_, (fp, ..))| fp.to_string().eq_ignore_ascii_case(fingerprint)).map(|(link, _)| *link).collect()
    }

    fn list(&self) {
        *LINKED.lock().unwrap() = self.links.values().map(|(fp, name, _)| (fp.to_string(), name.clone())).collect();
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
                    let settings = spatiand_sync::Link::new(self.settings.clone());
                    self.sides.say(link, Side::Sync(settings.hello()));
                    self.links.insert(link, (who, name.clone(), settings));
                    self.list();
                    crate::assist::tell(linked_with(&who, &name));
                }
                // Only hosts are dialled.
                Event::Linked { .. } => {}
                Event::Unlinked { link } => {
                    self.sent.remove(&link);
                    if let Some((who, name, _)) = self.links.remove(&link) {
                        log::info!("side: the link with {name} has ended");
                        self.list();
                        crate::assist::tell(json!({"host": {"unlinked": who.to_string()}}));
                    }
                }
                Event::Said { link, said: Side::Sync(what) } => {
                    if let Some((.., settings)) = self.links.get(&link) {
                        for reply in settings.handle(what) {
                            self.sides.say(link, Side::Sync(reply));
                        }
                    }
                }
                Event::Said { link, said: Side::Pal(said) } => {
                    if let (Some((who, ..)), Ok(said)) = (self.links.get(&link), serde_json::from_str::<Value>(&said)) {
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
            for (who, name, _) in self.links.values() {
                crate::assist::tell(linked_with(who, name));
            }
        } else if assistant && glasses != self.glasses {
            crate::assist::tell(json!({"host": {"glasses": glasses}}));
        }
        self.glasses = glasses;
        if self.assistant && !assistant {
            for link in self.links.keys() {
                self.sides.say(*link, Side::Pal("\"Bye\"".into()));
            }
        }
        self.assistant = assistant;
        for (to, what) in std::mem::take(&mut *TO_SAY.lock().unwrap()) {
            for link in self.links_to(&to) {
                // Its question's chat, and whatever else of its own it has changed, first.
                if what.get("Ask").is_some() {
                    let files = self.settings.lock().unwrap_or_else(|e| e.into_inner()).files_since(self.since_ms, PALS_FOLDER);
                    let sent = self.sent.entry(link).or_default();
                    for (path, modified, message) in files {
                        if sent.insert(path, modified) != Some(modified) {
                            self.sides.say(link, Side::Sync(message));
                        }
                    }
                }
                self.sides.say(link, Side::Pal(what.to_string()));
            }
        }
        // (Not while a session is at them, with a file to write or the folder to read: this is the frame's
        // thread, and the next frame asks again.)
        if self.settings_said.elapsed() >= SETTINGS_EVERY && !matches!(self.settings.try_lock(), Err(TryLockError::WouldBlock)) {
            self.settings_said = Instant::now();
            // Each link by its own account: what it reads, and what it has been told.
            for (link, (.., settings)) in &self.links {
                if let Some(changed) = settings.changed() {
                    self.sides.say(*link, Side::Sync(changed));
                }
            }
        }
    }
}
