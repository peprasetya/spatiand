//! SpatiPal's mind on a host: one session, which devices attach to.
//!
//! The host runs the brain ([`crate::brain`]) and keeps the conversation; a device with glasses
//! is its window, ears, voice and hands, over a link ([`crate::link`]). The session goes on
//! whether or not a device is attached: an answer being given is finished and kept, and the
//! device that comes -- the same one again, or another -- is given the chat and what there is of
//! the answer so far.
//!
//! Of several hosts **one holds the session** ([`Service::set_holder`], decided by whoever links
//! them: `spatiand-host`): it is the one devices ask and the only one that says reminders, so
//! each is said once.

use std::collections::{BTreeMap, HashMap};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::json;

use crate::brain::{Brain, Told, Turn};
use crate::link::{Ask, Down, Up};
use crate::speak::{Speaks, Voice};
use crate::store::{self, Chat, Said};
use crate::tools::Room;

/// What was said is remembered this long ([`Speaks::lately_said`]).
const LATELY: Duration = Duration::from_secs(30);

/// A device attached.
struct Link {
    send: Box<dyn Fn(Down) + Send>,
    name: String,
    glasses: bool,
}

/// The answer being given.
struct Answering {
    /// The brain's number for the turn.
    turn: u64,
    /// The device it is told to, and its number for it.
    link: u64,
    tag: u64,
    chat: Chat,
    text: String,
    thinking: String,
    did: Vec<String>,
    model: String,
    handed_over: bool,
}

#[derive(Default)]
struct State {
    name: String,
    holder: bool,
    links: BTreeMap<u64, Link>,
    last_link: u64,
    /// The device the buddy was last at.
    active: Option<u64>,
    answering: Option<Answering>,
    /// The chat last talked in: what a device attaching is shown.
    chat: Option<Chat>,
    /// What the room was asked and has not answered: by which device, and where the answer goes.
    /// What the room was asked through a device and has not answered: the device, where the
    /// answer goes, and -- for a question to the buddy -- the question, which waits for them
    /// if that device goes.
    asked: HashMap<u64, (u64, Sender<String>, Option<store::Waiting>)>,
    last_asked: u64,
    said: Vec<(Instant, String)>,
}

impl State {
    fn tell(&self, link: u64, what: Down) {
        if let Some(l) = self.links.get(&link) {
            (l.send)(what);
        }
    }

    fn tell_all(&self, what: &Down, but: Option<u64>) {
        for (id, l) in &self.links {
            if Some(*id) != but {
                (l.send)(what.clone());
            }
        }
    }

    /// The device a turn's words, voice and room requests go to: the one it is told to, while
    /// that is attached.
    fn turn_link(&self) -> Option<u64> {
        self.answering.as_ref().map(|a| a.link).filter(|l| self.links.contains_key(l))
    }

    /// The device to say something unasked to: where the buddy was last, else one with glasses,
    /// else any.
    fn present(&self) -> Option<u64> {
        self.active
            .filter(|l| self.links.contains_key(l))
            .or_else(|| self.links.iter().find(|(_, l)| l.glasses).map(|(id, _)| *id))
            .or_else(|| self.links.keys().next().copied())
    }

    /// The answer being given goes to `link` from here on: it is given what there is of it.
    fn hand_answer_to(&mut self, link: u64) {
        let Some(a) = self.answering.as_mut() else { return };
        a.link = link;
        let so_far = Down::Answering { tag: a.tag, chat: a.chat.id.clone(), text: a.text.clone(), thinking: a.thinking.clone(), did: a.did.clone(), model: a.model.clone(), handed_over: a.handed_over };
        let chat = Down::Chat(Box::new(a.chat.clone()));
        self.tell(link, chat);
        self.tell(link, so_far);
    }

    /// Keep an answer, whole or what there was of it, in its chat, and show every device the
    /// chat: none of them keeps a host's answer itself.
    fn keep(&mut self, mut chat: Chat, said: Said) {
        // Stopped before a word: nothing was answered, and nothing is kept.
        if !(said.text.trim().is_empty() && said.did.is_empty()) {
            chat.take_newer(Chat::load(&chat.id));
            chat.said.push(said);
            chat.updated = store::now();
            if let Err(e) = chat.save() {
                log::warn!("the chat could not be kept: {e}");
            }
        }
        self.tell_all(&Down::Chat(Box::new(chat.clone())), None);
        self.chat = Some(chat);
    }

    /// The answer being given ends here, kept as far as it came.
    fn cut(&mut self) {
        if let Some(a) = self.answering.take() {
            let said = Said { role: "assistant".into(), text: a.text, thinking: a.thinking, did: a.did, calls: Vec::new(), model: if a.handed_over { a.model } else { String::new() }, at: store::now() };
            self.keep(a.chat, said);
        }
    }
}

/// The voice of a mind that is not where it is heard: what it says goes to the device.
struct Far(Arc<Mutex<State>>);

impl Far {
    fn tell(&self, what: Down) {
        let state = self.0.lock().unwrap();
        if let Some(link) = state.turn_link() {
            state.tell(link, what);
        }
    }
}

impl Speaks for Far {
    fn say(&self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        {
            let mut state = self.0.lock().unwrap();
            state.said.retain(|(at, _)| at.elapsed() < LATELY);
            state.said.push((Instant::now(), text.to_string()));
        }
        self.tell(Down::Say { text: text.to_string() });
    }
    fn hush(&self) {
        self.0.lock().unwrap().said.clear();
        self.tell(Down::Hush);
    }
    // The device marks it itself, as it asks.
    fn mark(&self, _ended: Instant) {}
    fn set_thinking(&self, on: bool) {
        self.tell(Down::Thinking { on });
    }
    fn set_generating(&self, on: bool) {
        self.tell(Down::Generating { on });
    }
    fn lately_said(&self) -> String {
        self.0.lock().unwrap().said.iter().filter(|(at, _)| at.elapsed() < LATELY).map(|(_, t)| t.as_str()).collect::<Vec<_>>().join(" ")
    }
}

/// The session a host keeps.
#[derive(Clone)]
pub struct Service {
    state: Arc<Mutex<State>>,
    brain: Arc<Brain>,
    /// Look at the reminders again.
    look: Sender<()>,
}

/// Put a question to wait for the buddy: what the tool that asked it is answered.
fn wait_with(question: store::Waiting) -> serde_json::Value {
    match store::wait_for_buddy(question) {
        Ok(id) => {
            log::info!("pal: a question waits for the buddy ({id})");
            json!({ "queued": id })
        }
        Err(why) => json!({ "error": format!("the buddy is not in the room, and the question could not be kept for them: {why}") }),
    }
}

impl Service {
    /// The session, begun: `name` is this host's, as devices are told it. It holds the session
    /// until told otherwise.
    pub fn start(name: &str) -> Service {
        let state = Arc::new(Mutex::new(State { name: name.to_string(), holder: true, ..Default::default() }));
        let (ask, asks) = channel::<(String, Sender<String>)>();
        let room = Room { ask, wake: Arc::new(|| {}) };
        let (tell, told) = channel();
        let brain = Arc::new(Brain::start(room, Voice::new(Far(state.clone())), tell));
        let (look, looks) = channel();
        let service = Service { state, brain, look };
        let s = service.clone();
        std::thread::Builder::new().name("pal-room".into()).spawn(move || s.ask_the_room(asks)).expect("a thread");
        let s = service.clone();
        std::thread::Builder::new().name("pal-told".into()).spawn(move || s.pass_on(told)).expect("a thread");
        let s = service.clone();
        std::thread::Builder::new().name("pal-reminders".into()).spawn(move || s.remind(looks)).expect("a thread");
        service
    }

    /// A device has linked: what is for it is given to `send`. Its number, for [`Service::heard`]
    /// and [`Service::detach`].
    pub fn attach(&self, send: impl Fn(Down) + Send + 'static) -> u64 {
        let mut state = self.state.lock().unwrap();
        state.last_link += 1;
        let id = state.last_link;
        state.links.insert(id, Link { send: Box::new(send), name: String::new(), glasses: false });
        id
    }

    /// The device has gone. What the room was asked through it is answered as not there; an
    /// answer being given to it goes on, to another device if one is attached.
    pub fn detach(&self, link: u64) {
        let mut state = self.state.lock().unwrap();
        let Some(gone) = state.links.remove(&link) else { return };
        log::info!("pal: {} has gone", if gone.name.is_empty() { "a device" } else { &gone.name });
        let unanswered: Vec<u64> = state.asked.iter().filter(|(_, (l, _, _))| *l == link).map(|(id, _)| *id).collect();
        for id in unanswered {
            match state.asked.remove(&id) {
                // A question to the buddy, who has gone: it waits for them.
                Some((_, answer, Some(question))) => {
                    let _ = answer.send(wait_with(question).to_string());
                }
                Some((_, answer, None)) => {
                    let _ = answer.send(json!({"error": "the device has gone"}).to_string());
                }
                None => {}
            }
        }
        if state.active == Some(link) {
            state.active = None;
        }
        if state.answering.as_ref().is_some_and(|a| a.link == link) {
            if let Some(other) = state.present() {
                state.hand_answer_to(other);
            }
        }
    }

    /// Whether this host holds the session, of several: devices are told when it changes.
    pub fn set_holder(&self, holder: bool) {
        let mut state = self.state.lock().unwrap();
        if state.holder != holder {
            state.holder = holder;
            log::info!("pal: this host {} the session", if holder { "holds" } else { "no longer holds" });
            state.tell_all(&Down::Holder { holder }, None);
        }
        drop(state);
        let _ = self.look.send(());
    }

    pub fn holder(&self) -> bool {
        self.state.lock().unwrap().holder
    }

    /// What a device said.
    pub fn heard(&self, link: u64, said: Up) {
        let mut state = self.state.lock().unwrap();
        if !state.links.contains_key(&link) {
            return;
        }
        match said {
            Up::Hello { name, glasses } => {
                log::info!("pal: {name} is here{}", if glasses { ", with glasses" } else { "" });
                if let Some(l) = state.links.get_mut(&link) {
                    l.name = name;
                    l.glasses = glasses;
                }
                state.tell(link, Down::Welcome { name: state.name.clone(), holder: state.holder });
                if state.active.is_none() {
                    state.active = Some(link);
                }
                // An answer whose device went away is this one's now; else it sees the chat.
                if state.answering.is_some() && state.turn_link().is_none() {
                    state.hand_answer_to(link);
                } else if let Some(chat) = state.chat.clone() {
                    state.tell(link, Down::Chat(Box::new(chat)));
                }
                // What waited for the buddy while they were out of the room.
                if state.holder {
                    let items = store::waiting();
                    if !items.is_empty() {
                        log::info!("pal: {} thing(s) waited for the buddy", items.len());
                        state.tell(link, Down::Waiting { items });
                    }
                }
                drop(state);
                let _ = self.look.send(());
            }
            Up::Here { glasses } => {
                state.active = Some(link);
                if let Some(l) = state.links.get_mut(&link) {
                    l.glasses = glasses;
                }
                if state.answering.is_some() && state.turn_link().is_none() {
                    state.hand_answer_to(link);
                }
            }
            Up::Ask(ask) => {
                let Ask { tag, mut chat, look, settings, ai, appearance, looks, ended_ms, may_agree, answers } = *ask;
                log::info!("pal: asked from {}", state.links.get(&link).map(|l| l.name.as_str()).unwrap_or_default());
                state.active = Some(link);
                // Asked over an answer, from here or another device: that one ends as it is.
                if state.answering.is_some() {
                    self.brain.stop();
                    state.cut();
                }
                let Some(question) = chat.said.pop() else { return };
                // Gone on with from another device meanwhile: the question is added to that.
                // The file may be the device's own, come ahead of its asking, question and all.
                chat.take_newer(Chat::load(&chat.id));
                if chat.said.last() == Some(&question) {
                    chat.said.pop();
                }
                // The answer to a question that waited: the question is in the chat before it,
                // as the pal's, and waits no more.
                if let Some(id) = answers {
                    let asked = store::change_waiting(|all| all.iter().position(|w| w.id == id).map(|i| all.remove(i))).ok().flatten();
                    if let Some(asked) = asked {
                        if chat.said.last().map(|s| s.text.as_str()) != Some(asked.text.as_str()) {
                            chat.said.push(Said { role: "assistant".into(), text: asked.text, at: asked.at, ..Default::default() });
                        }
                    }
                    state.tell_all(&Down::Waiting { items: store::waiting() }, None);
                }
                let history = chat.said.clone();
                let text = question.text.clone();
                chat.said.push(question);
                chat.updated = store::now();
                if let Err(e) = chat.save() {
                    log::warn!("the chat could not be kept: {e}");
                }
                let ended = ended_ms.and_then(|ms| Instant::now().checked_sub(Duration::from_millis(ms)));
                let turn = Turn { number: 0, text, history, look, settings, ai, appearance, looks, ended, may_agree };
                match self.brain.ask(turn) {
                    Some(turn) => {
                        state.tell_all(&Down::Chat(Box::new(chat.clone())), Some(link));
                        state.chat = Some(chat.clone());
                        state.answering = Some(Answering { turn, link, tag, chat, text: String::new(), thinking: String::new(), did: Vec::new(), model: String::new(), handed_over: false });
                    }
                    None => state.tell(link, Down::Told { tag, told: Told::Trouble("The host's mind has stopped.".into()) }),
                }
            }
            Up::Stop => {
                self.brain.stop();
                // A question to the buddy the turn waits on is let go with it.
                let asking: Vec<u64> = state.asked.iter().filter(|(_, (_, _, question))| question.is_some()).map(|(id, _)| *id).collect();
                for id in asking {
                    if let Some((_, answer, _)) = state.asked.remove(&id) {
                        let _ = answer.send(json!({"skipped": true}).to_string());
                    }
                }
                state.cut();
            }
            Up::LetGo => self.brain.let_go(),
            // Whoever carries the link detaches it.
            Up::Bye => {}
            Up::Seen { id } => {
                let _ = store::change_waiting(|all| all.retain(|w| w.id != id));
                state.tell_all(&Down::Waiting { items: store::waiting() }, None);
            }
            Up::Room { id, answer } => {
                if let Some((_, to, _)) = state.asked.remove(&id) {
                    let _ = to.send(answer);
                }
            }
        }
    }

    /// The brain's questions for the room, each sent to the device the turn is for.
    fn ask_the_room(&self, asks: Receiver<(String, Sender<String>)>) {
        for (ask, answer) in asks {
            let mut state = self.state.lock().unwrap();
            // A question to the buddy (`ask_buddy`): asked on the turn's device while it is
            // there, and waiting for them when it is not.
            let question = ask.contains("\"ask_buddy\"").then(|| serde_json::from_str::<serde_json::Value>(&ask).ok()).flatten().filter(|a| a["do"] == "ask_buddy").map(|a| {
                store::Waiting {
                    kind: "question".into(),
                    chat: state.answering.as_ref().map(|a| a.chat.id.clone()).unwrap_or_default(),
                    text: a["with"]["question"].as_str().unwrap_or_default().to_string(),
                    choices: a["with"]["choices"].as_array().map(|c| c.iter().filter_map(|c| c.as_str().map(str::to_string)).collect()).unwrap_or_default(),
                    free: a["with"]["free"].as_bool().unwrap_or(true),
                    ..Default::default()
                }
            });
            match state.turn_link() {
                Some(link) => {
                    state.last_asked += 1;
                    let id = state.last_asked;
                    state.asked.insert(id, (link, answer, question));
                    state.tell(link, Down::Room { id, ask });
                }
                None if question.is_some() => {
                    let _ = answer.send(wait_with(question.unwrap_or_default()).to_string());
                    // A device that is there, though the turn is not its own, is shown it.
                    state.tell_all(&Down::Waiting { items: store::waiting() }, None);
                }
                None => {
                    let _ = answer.send(json!({"error": "no device is in the room now: nothing of the room can be seen or done until one is"}).to_string());
                }
            }
        }
    }

    /// What the brain tells of the turn being answered, kept here and passed to its device.
    fn pass_on(&self, told: Receiver<(u64, Told)>) {
        for (turn, told) in told {
            let mut state = self.state.lock().unwrap();
            let Some(a) = state.answering.as_mut().filter(|a| a.turn == turn) else { continue };
            let tag = a.tag;
            match &told {
                Told::Text(t) => a.text.push_str(t),
                Told::Thinking(t) => a.thinking.push_str(t),
                Told::Did(d) => a.did.push(d.clone()),
                Told::HandedOver(model) => {
                    a.handed_over = true;
                    a.model = model.clone();
                }
                Told::Doing(_) | Told::Dismissed | Told::Held(_) => {}
                // What it had done is kept, as a cut answer's is.
                Told::Trouble(_) => {
                    let link = state.turn_link();
                    state.cut();
                    if let Some(link) = link {
                        state.tell(link, Down::Told { tag, told });
                    }
                    continue;
                }
                Told::Done(said) => {
                    let link = state.turn_link();
                    if let Some(a) = state.answering.take() {
                        state.keep(a.chat, said.clone());
                    }
                    if let Some(link) = link {
                        state.tell(link, Down::Told { tag, told });
                    }
                    drop(state);
                    // A turn may have set or cancelled a reminder.
                    let _ = self.look.send(());
                    continue;
                }
            }
            if let Some(link) = state.turn_link() {
                state.tell(link, Down::Told { tag, told });
            }
        }
    }

    /// Say the reminders that are due, to the device the buddy is at: while this host holds the
    /// session and a device is attached -- with none, they wait for one, as they wait on a
    /// device for the room. Woken when something may have changed (a device came, a turn ended,
    /// the folder changed) and when the next is due; nothing is looked at in between.
    fn remind(&self, looks: Receiver<()>) {
        let look = self.look.clone();
        let mut folders = crate::watch::Folders::new(move || {
            let _ = look.send(());
        });
        folders.watch_only(vec![store::folder()]);
        let mut next: Option<u64> = None;
        loop {
            let woken = match next.map(|due| Duration::from_secs(due.saturating_sub(store::now()))) {
                Some(wait) => match looks.recv_timeout(wait) {
                    Ok(()) => true,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => true,
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => false,
                },
                None => looks.recv().is_ok(),
            };
            if !woken {
                return;
            }
            while looks.try_recv().is_ok() {}
            {
                let state = self.state.lock().unwrap();
                if !state.holder || state.present().is_none() {
                    next = None;
                    continue;
                }
            }
            let now = store::now();
            let due = match store::take_due(now) {
                Ok((due, then)) => {
                    next = then;
                    due
                }
                Err(why) => {
                    log::warn!("reminders: {why}");
                    next = None;
                    continue;
                }
            };
            if due.is_empty() {
                continue;
            }
            // A reminder said opens the conversation, and "ok thanks" after it is not a yes to
            // whatever was waiting for one.
            self.brain.let_go();
            let state = self.state.lock().unwrap();
            if let Some(link) = state.present() {
                for line in due {
                    log::info!("{}", store::quoted(&line));
                    state.tell(link, Down::Notice { line });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brain::testing::stand_in;
    use crate::store::Settings;
    use spatiand_ai::AiSettings;

    /// The tests' own shared folder, beside the test's program (on the share, not the buddy's).
    fn own_folder() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            let folder = std::env::current_exe().unwrap().with_extension(format!("home-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            store::keep_in(folder);
        });
    }

    /// One test at a time: they share the folder, and its reminders. A session begun in a test
    /// holds nothing once the test is over, so that it says no later test's reminder.
    struct Rig {
        service: Service,
        _one: std::sync::MutexGuard<'static, ()>,
    }

    impl Rig {
        fn start(name: &str) -> Rig {
            static ONE: Mutex<()> = Mutex::new(());
            let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
            own_folder();
            let _ = store::change_reminders(|all| all.clear());
            Rig { service: Service::start(name), _one: one }
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            self.service.set_holder(false);
        }
    }

    /// A device: what it was sent. It answers what the room is asked with nothing, unless a
    /// test takes the question itself.
    struct Device {
        service: Service,
        link: u64,
        got: Receiver<Down>,
    }

    impl Device {
        fn attach(service: &Service, name: &str) -> Device {
            let (tx, got) = channel();
            let link = service.attach(move |d| {
                let _ = tx.send(d);
            });
            service.heard(link, Up::Hello { name: name.into(), glasses: true });
            Device { service: service.clone(), link, got }
        }

        /// What it is sent, until `want` picks one.
        fn until<T>(&self, want: impl Fn(&Down) -> Option<T>) -> T {
            loop {
                let got = self.got.recv_timeout(Duration::from_secs(10)).expect("the host said nothing more");
                if let Some(found) = want(&got) {
                    return found;
                }
                if let Down::Room { id, .. } = got {
                    self.service.heard(self.link, Up::Room { id, answer: "{}".into() });
                }
            }
        }

        fn done(&self) -> String {
            self.until(|d| match d {
                Down::Told { told: Told::Done(said), .. } => Some(said.text.clone()),
                _ => None,
            })
        }
    }

    fn ask(tag: u64, chat: &Chat, text: &str, server: &str) -> Up {
        let mut ai = AiSettings::default();
        ai.hemera = server.into();
        ai.models.everyday = "a-small-model".into();
        ai.models.larger = String::new();
        let mut chat = chat.clone();
        chat.said.push(Said { role: "user".into(), text: text.into(), at: store::now(), ..Default::default() });
        Up::Ask(Box::new(Ask { tag, chat, settings: Settings::default(), ai, ..Default::default() }))
    }

    #[test]
    fn a_device_asks_and_the_host_answers_keeps_the_chat_and_shows_it_to_another() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let server = stand_in(|_| vec![(0, "Paris".into()), (0, ", of course.".into())]);
        let deck = Device::attach(&service, "deck");
        assert!(deck.until(|d| matches!(d, Down::Welcome { holder: true, .. }).then_some(())) == ());
        let mac = Device::attach(&service, "mac");
        let chat = Chat::new();
        service.heard(deck.link, ask(7, &chat, "what is the capital of France?", &server));
        // The other device sees the question at once, and then the answer.
        let asked = mac.until(|d| match d {
            Down::Chat(c) => Some(c.said.len()),
            _ => None,
        });
        assert_eq!(asked, 1);
        assert_eq!(deck.done(), "Paris, of course.");
        let kept = Chat::load(&chat.id).expect("the host kept the chat");
        assert_eq!(kept.said.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(), ["what is the capital of France?", "Paris, of course."]);
        let seen = mac.until(|d| match d {
            Down::Chat(c) if c.said.len() == 2 => Some(c.said[1].text.clone()),
            _ => None,
        });
        assert_eq!(seen, "Paris, of course.");
        // A device that comes later is shown the same conversation.
        let phone = Device::attach(&service, "phone");
        let shown = phone.until(|d| match d {
            Down::Chat(c) => Some((c.id.clone(), c.said.len())),
            _ => None,
        });
        assert_eq!(shown, (chat.id.clone(), 2));
    }

    #[test]
    fn a_chat_that_came_ahead_of_its_question_has_the_question_once() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let server = stand_in(|_| vec![(0, "Yes.".into())]);
        let deck = Device::attach(&service, "deck");
        let chat = Chat::new();
        // The device's file, question and all, is here before it asks (the settings' link).
        let Up::Ask(asked) = ask(1, &chat, "is it?", &server) else { unreachable!() };
        asked.chat.save().unwrap();
        service.heard(deck.link, Up::Ask(asked));
        assert_eq!(deck.done(), "Yes.");
        assert_eq!(Chat::load(&chat.id).unwrap().said.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(), ["is it?", "Yes."]);
    }

    #[test]
    fn with_its_device_gone_the_answer_is_finished_and_kept_and_another_picks_it_up() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let server = stand_in(|_| vec![(0, "One. ".into()), (700, "Two. ".into()), (700, "Three.".into())]);
        let deck = Device::attach(&service, "deck");
        let chat = Chat::new();
        service.heard(deck.link, ask(3, &chat, "count", &server));
        deck.until(|d| matches!(d, Down::Told { tag: 3, told: Told::Text(_) }).then_some(()));
        // The Deck is put away mid-answer; the Mac is opened.
        service.detach(deck.link);
        let mac = Device::attach(&service, "mac");
        let (tag, so_far) = mac.until(|d| match d {
            Down::Answering { tag, text, chat: id, .. } if *id == chat.id => Some((*tag, text.clone())),
            _ => None,
        });
        assert_eq!(tag, 3);
        assert!(so_far.starts_with("One."), "{so_far:?}");
        assert_eq!(mac.done(), "One. Two. Three.");
        assert_eq!(Chat::load(&chat.id).unwrap().said.last().unwrap().text, "One. Two. Three.");

        // With no device at all it is finished and kept as well.
        let chat = Chat::new();
        service.heard(mac.link, ask(4, &chat, "count again", &server));
        mac.until(|d| matches!(d, Down::Told { tag: 4, told: Told::Text(_) }).then_some(()));
        service.detach(mac.link);
        let began = Instant::now();
        while Chat::load(&chat.id).is_none_or(|c| c.said.len() < 2) {
            assert!(began.elapsed() < Duration::from_secs(10), "the answer was not kept");
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(Chat::load(&chat.id).unwrap().said[1].text, "One. Two. Three.");
    }

    #[test]
    fn a_stop_keeps_what_there_was_and_the_room_is_asked_through_the_turns_device() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let server = stand_in(|_| vec![(0, "Beginning ".into()), (3000, "and the end.".into())]);
        let deck = Device::attach(&service, "deck");
        let chat = Chat::new();
        service.heard(deck.link, ask(1, &chat, "tell me", &server));
        // A turn begins by asking the room what windows there are: through this device.
        let id = deck.until(|d| match d {
            Down::Room { id, ask } if ask.contains("windows") => Some(*id),
            _ => None,
        });
        service.heard(deck.link, Up::Room { id, answer: json!({"windows": []}).to_string() });
        deck.until(|d| matches!(d, Down::Told { told: Told::Text(_), .. }).then_some(()));
        service.heard(deck.link, Up::Stop);
        let kept = deck.until(|d| match d {
            Down::Chat(c) if c.said.len() == 2 => Some(c.said[1].text.clone()),
            _ => None,
        });
        assert_eq!(kept, "Beginning ");
    }

    #[test]
    fn a_reminder_is_said_once_by_the_host_that_holds_the_session_to_the_device_there() {
        let rig = Rig::start("first");
        let holder = rig.service.clone();
        let other = Service::start("second");
        other.set_holder(false);
        let at_other = Device::attach(&other, "deck");
        assert!(at_other.until(|d| match d {
            Down::Welcome { holder, .. } => Some(!*holder),
            _ => None,
        }));
        store::change_reminders(|all| all.push(store::Reminder { id: 1, text: "stretch".into(), due: store::now() + 1, done: false })).unwrap();
        // With no device at the holder nothing is said, by either.
        std::thread::sleep(Duration::from_millis(2500));
        assert!(store::reminders().iter().all(|r| !r.done));
        let deck = Device::attach(&holder, "deck");
        let line = deck.until(|d| match d {
            Down::Notice { line } => Some(line.clone()),
            _ => None,
        });
        assert_eq!(line, "Reminder: stretch");
        assert!(store::reminders().iter().all(|r| r.done));
        std::thread::sleep(Duration::from_millis(300));
        assert!(!at_other.got.try_iter().any(|d| matches!(d, Down::Notice { .. })));
        // The holder gone, the other holds it and says the next one.
        other.set_holder(true);
        assert!(at_other.until(|d| matches!(d, Down::Holder { holder: true }).then_some(true)));
        store::change_reminders(|all| all.push(store::Reminder { id: 2, text: "drink".into(), due: store::now(), done: false })).unwrap();
        let line = at_other.until(|d| match d {
            Down::Notice { line } => Some(line.clone()),
            _ => None,
        });
        assert_eq!(line, "Reminder: drink");
    }
}
