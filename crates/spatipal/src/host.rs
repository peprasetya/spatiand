//! The hosts that can keep SpatiPal's mind, as this window knows them.
//!
//! The room keeps a link to every host of the owner's (its side links) and carries what the
//! assistant and a host say to each other without reading it: this window asks
//! `{"do":"host","to":…,"say":…}` and is told `{"host":{…}}` -- as it is of the glasses put on
//! this device or taken off, which it says on to them. Of the hosts linked, the one that
//! **holds the session** is asked each turn (`spatipal_core::service`); with none, the mind is
//! this window's own, as it was before there were hosts.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;

use serde_json::Value;
use spatipal_core::link::Down;

/// A host's turns are numbered from here, apart from this window's own brain's.
const TAGS_FROM: u64 = 1 << 40;

pub struct Host {
    pub fingerprint: String,
    pub name: String,
    /// Whether it holds the session: not known until it has said.
    pub holder: Option<bool>,
    /// Whether glasses are on this device, as this host was last told.
    glasses: bool,
    /// What it does that the first builds did not, as its welcome said (`link::CAN`): nothing
    /// from an older host, or one that has not said yet.
    can: Vec<String>,
}

/// What the room said of its hosts.
pub enum Said {
    /// `here`: what this device is called, for the host to be told; empty from a room that does
    /// not say.
    Linked { fingerprint: String, name: String, here: String, glasses: bool },
    Unlinked(String),
    /// The glasses were put on this device, or taken off, while there were links.
    Glasses(bool),
    From(String, Down),
}

/// One of the room's words about its hosts, read; nothing if it is about something else, or is
/// a message this build does not know.
pub fn read(said: &Value) -> Option<Said> {
    let host = said.get("host")?;
    if let Some(fingerprint) = host.get("linked").and_then(Value::as_str) {
        let word = |key: &str| host.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
        let glasses = host.get("glasses").and_then(Value::as_bool).unwrap_or(true);
        return Some(Said::Linked { fingerprint: fingerprint.to_string(), name: word("name"), here: word("here"), glasses });
    }
    if let Some(fingerprint) = host.get("unlinked").and_then(Value::as_str) {
        return Some(Said::Unlinked(fingerprint.to_string()));
    }
    if let Some(on) = host.get("glasses").and_then(Value::as_bool) {
        return Some(Said::Glasses(on));
    }
    let from = host.get("from").and_then(Value::as_str)?;
    match serde_json::from_value::<Down>(host.get("said")?.clone()) {
        Ok(down) => Some(Said::From(from.to_string(), down)),
        Err(e) => {
            log::debug!("a host said something this build does not know: {e}");
            None
        }
    }
}

pub struct Hosts {
    pub linked: Vec<Host>,
    /// The turn a host is answering: its number here, and the host.
    pub turn: Option<(u64, String)>,
    last_tag: u64,
    /// Whether glasses are on this device, as the room last said.
    pub glasses: bool,
    /// What a host asked the room, waiting to be answered: the host, its number for it, and
    /// where the answer comes.
    waiting: Sender<(String, u64, Receiver<String>)>,
    /// The room's answers for a host.
    pub answers: Receiver<(String, u64, String)>,
    /// The reminders hosts have said lately, and when.
    reminded: Vec<(String, std::time::Instant)>,
}

/// Two hosts that cannot reach each other both hold the session, and both say a reminder: said
/// again within this long, it is the same one.
const SAME_REMINDER: Duration = Duration::from_secs(120);

impl Hosts {
    /// `wake` wakes the window's thread, when the room has answered for a host.
    pub fn new(wake: impl Fn() + Send + 'static) -> Hosts {
        let (waiting, asked) = channel::<(String, u64, Receiver<String>)>();
        let (answered, answers) = channel();
        // The mind asks the room one thing at a time, so one thread waits for them in turn.
        let _ = std::thread::Builder::new().name("host-room".into()).spawn(move || {
            for (host, id, answer) in asked {
                let answer = answer.recv_timeout(Duration::from_secs(15)).unwrap_or_else(|_| "{\"error\":\"the room did not answer\"}".into());
                if answered.send((host, id, answer)).is_err() {
                    return;
                }
                wake();
            }
        });
        Hosts { linked: Vec::new(), turn: None, last_tag: 0, glasses: true, waiting, answers, reminded: Vec::new() }
    }

    /// The host to ask: the one that says it holds the session -- of two that both say so
    /// (they cannot reach each other), the one `chosen` in the AI settings, else the lower
    /// fingerprint, as they would settle it.
    pub fn holder(&self, chosen: &str) -> Option<String> {
        let holding: Vec<String> = self.linked.iter().filter(|h| h.holder == Some(true)).map(|h| h.fingerprint.clone()).collect();
        spatipal_host_holder(chosen, &holding)
    }

    pub fn next_tag(&mut self) -> u64 {
        self.last_tag += 1;
        TAGS_FROM + self.last_tag
    }

    pub fn is_turn(&self, turn: u64) -> bool {
        self.turn.as_ref().is_some_and(|(tag, _)| *tag == turn)
    }

    /// A host is linked, and is told now whether `glasses` are on this device.
    pub fn link(&mut self, fingerprint: String, name: String, glasses: bool) {
        self.glasses = glasses;
        self.linked.retain(|h| h.fingerprint != fingerprint);
        self.linked.push(Host { fingerprint, name, holder: None, glasses, can: Vec::new() });
    }

    /// A host's welcome: whether it holds the session, and what it can do (`link::CAN`).
    pub fn welcomed(&mut self, fingerprint: &str, holder: bool, can: Vec<String>) {
        if let Some(h) = self.linked.iter_mut().find(|h| h.fingerprint == fingerprint) {
            h.holder = Some(holder);
            h.can = can;
        }
    }

    /// Whether the host `fingerprint` said it does `what` (`link::CAN`): what it has not said is
    /// not asked of it.
    pub fn can(&self, fingerprint: &str, what: &str) -> bool {
        self.linked.iter().any(|h| h.fingerprint == fingerprint && h.can.iter().any(|c| c == what))
    }

    /// The buddy did something here: each host is to be told they are at this device
    /// (`link::Up::Here`), with the glasses as that host was last told -- a change of them is a
    /// message of its own, [`Hosts::glasses_are`]: told "off" with a press after "on", a host takes
    /// it for the glasses coming off, and the buddy not to be here.
    pub fn here(&self) -> Vec<(String, bool)> {
        self.linked.iter().map(|h| (h.fingerprint.clone(), h.glasses)).collect()
    }

    /// The glasses are on this device now, or are not: the hosts to tell, which are those last
    /// told otherwise. (One linked just as they changed was told as it was linked.)
    pub fn glasses_are(&mut self, on: bool) -> Vec<String> {
        self.glasses = on;
        self.linked.iter_mut().filter(|h| h.glasses != on).map(|h| {
            h.glasses = on;
            h.fingerprint.clone()
        }).collect()
    }

    pub fn holds(&mut self, fingerprint: &str, holder: bool) {
        if let Some(h) = self.linked.iter_mut().find(|h| h.fingerprint == fingerprint) {
            h.holder = Some(holder);
        }
    }

    /// Whether a reminder a host has said is to be said here: not if a host said the same a
    /// moment ago.
    pub fn new_reminder(&mut self, line: &str) -> bool {
        self.reminded.retain(|(_, at)| at.elapsed() < SAME_REMINDER);
        if self.reminded.iter().any(|(said, _)| said == line) {
            return false;
        }
        self.reminded.push((line.to_string(), std::time::Instant::now()));
        true
    }

    /// The room is being asked `id` for `host`: its answer, when it comes, is the host's.
    pub fn wait_for(&self, host: &str, id: u64, answer: Receiver<String>) {
        let _ = self.waiting.send((host.to_string(), id, answer));
    }
}

/// This device's name, as a host is told it: the room's word for it (`here`) -- it knows what a
/// phone is called, whose system answers "localhost" --, else the system's.
pub fn device_name(here: &str) -> String {
    if !here.is_empty() {
        return here.to_string();
    }
    let mut buffer = [0u8; 256];
    // SAFETY: a buffer of the length said, which the call fills with a C string.
    let ok = unsafe { libc::gethostname(buffer.as_mut_ptr() as *mut libc::c_char, buffer.len() - 1) } == 0;
    let name = if ok { std::ffi::CStr::from_bytes_until_nul(&buffer).ok().map(|c| c.to_string_lossy().into_owned()).unwrap_or_default() } else { String::new() };
    if name.is_empty() { "a device".into() } else { name }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_rooms_words_about_hosts_are_read_and_others_passed_over() {
        assert!(matches!(read(&json!({"host": {"linked": "ab", "name": "alder", "glasses": false}})), Some(Said::Linked { glasses: false, here, .. }) if here.is_empty()));
        assert!(matches!(read(&json!({"host": {"linked": "ab", "name": "alder", "here": "Beam Pro", "glasses": true}})), Some(Said::Linked { here, .. }) if device_name(&here) == "Beam Pro"));
        assert!(!device_name("").is_empty());
        assert!(matches!(read(&json!({"host": {"unlinked": "ab"}})), Some(Said::Unlinked(fp)) if fp == "ab"));
        assert!(matches!(read(&json!({"host": {"glasses": false}})), Some(Said::Glasses(false))));
        assert!(matches!(read(&json!({"host": {"from": "ab", "said": {"Holder": {"holder": true}}}})), Some(Said::From(_, Down::Holder { holder: true }))));
        assert!(matches!(read(&json!({"host": {"from": "ab", "said": "Hush"}})), Some(Said::From(_, Down::Hush))));
        // A message of a later build, and something not about hosts.
        assert!(read(&json!({"host": {"from": "ab", "said": {"Later": 1}}})).is_none());
        assert!(read(&json!({"trouble": "no microphone"})).is_none());
    }

    #[test]
    fn the_host_asked_is_the_one_that_holds_the_session() {
        let mut hosts = Hosts::new(|| {});
        assert_eq!(hosts.holder(""), None);
        hosts.link("cc".into(), "cedar".into(), true);
        hosts.link("bb".into(), "birch".into(), true);
        // Linked, but neither has said.
        assert_eq!(hosts.holder(""), None);
        hosts.holds("cc", true);
        hosts.holds("bb", false);
        assert_eq!(hosts.holder("").as_deref(), Some("cc"));
        // Both say so: the lower, as they would settle it between them.
        hosts.holds("bb", true);
        assert_eq!(hosts.holder("").as_deref(), Some("bb"));
        // Unless the buddy chose the other in the AI settings; one chosen that is not on is none.
        assert_eq!(hosts.holder("CC").as_deref(), Some("cc"));
        assert_eq!(hosts.holder("dd").as_deref(), Some("bb"));
        // Said by both, a reminder is said here once.
        assert!(hosts.new_reminder("Reminder: stretch"));
        assert!(!hosts.new_reminder("Reminder: stretch"));
        assert!(hosts.new_reminder("Reminder: drink"));
        let (first, second) = (hosts.next_tag(), hosts.next_tag());
        assert!(first > 1 << 39 && second == first + 1);
    }

    #[test]
    fn a_host_is_asked_only_what_its_welcome_says_it_can() {
        let mut hosts = Hosts::new(|| {});
        hosts.link("cc".into(), "cedar".into(), true);
        hosts.link("bb".into(), "birch".into(), true);
        assert!(!hosts.can("cc", "route"), "nothing before its welcome");
        hosts.welcomed("cc", true, vec!["route".into(), "forget".into()]);
        // An older host's welcome says nothing: nothing new is asked of it.
        hosts.welcomed("bb", false, Vec::new());
        assert!(hosts.can("cc", "route") && hosts.can("cc", "forget") && !hosts.can("cc", "reply"));
        assert!(!hosts.can("bb", "route") && !hosts.can("dd", "route"));
        assert_eq!(hosts.holder("").as_deref(), Some("cc"));
    }

    /// **The buddy is here is said with the glasses as each host was last told** (round 3 of the
    /// review of 2026-12-22): a change of them is its own message, sent first; said afresh with a
    /// press, "off" after "on" was taken by the host for the glasses coming off.
    #[test]
    fn the_buddy_here_is_said_with_the_glasses_as_each_host_was_last_told() {
        let mut hosts = Hosts::new(|| {});
        hosts.link("cc".into(), "cedar".into(), true);
        assert_eq!(hosts.here(), [("cc".to_string(), true)]);
        // Off now, and told: the next word that the buddy is here says so.
        assert_eq!(hosts.glasses_are(false), ["cc"]);
        hosts.link("bb".into(), "birch".into(), false);
        assert_eq!(hosts.here(), [("cc".to_string(), false), ("bb".to_string(), false)]);
    }

    #[test]
    fn the_glasses_put_on_or_taken_off_are_told_once_to_each_host_that_does_not_know() {
        let mut hosts = Hosts::new(|| {});
        assert!(hosts.glasses_are(false).is_empty(), "nobody to tell");
        hosts.link("cc".into(), "cedar".into(), false);
        assert!(hosts.glasses_are(false).is_empty(), "told as it was linked");
        assert_eq!(hosts.glasses_are(true), ["cc"]);
        // Another, linked as they come off: it knows, and the first is still to be told.
        hosts.link("bb".into(), "birch".into(), false);
        assert_eq!(hosts.glasses_are(false), ["cc"]);
        assert!(hosts.glasses_are(false).is_empty());
        assert_eq!(hosts.glasses_are(true), ["cc", "bb"]);
        assert!(hosts.glasses);
    }
}

/// As the hosts settle it (`spatipal_host::holder`, which this window does not link for one
/// line): the one chosen if it is among them, else the lowest.
fn spatipal_host_holder(chosen: &str, on: &[String]) -> Option<String> {
    on.iter().find(|fp| !chosen.is_empty() && fp.eq_ignore_ascii_case(chosen)).or_else(|| on.iter().min()).cloned()
}
