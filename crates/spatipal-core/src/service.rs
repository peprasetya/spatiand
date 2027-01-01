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
use std::time::{Duration, Instant, SystemTime};

use serde_json::json;

use crate::bell::{Bell, Ring};
use crate::brain::{Brain, Routing, Told, Turn};
use crate::link::{Ask, Down, Up};
use crate::speak::{Speaks, Voice};
use crate::store::{self, Chat, Said};
use crate::tools::Room;

/// What was said is remembered this long ([`Speaks::lately_said`]).
const LATELY: Duration = Duration::from_secs(30);
/// **How long a question to the buddy keeps a scheduled task waiting** (the review of
/// 2026-12-22): a turn waits on its question for as long as the buddy takes, and a task is not
/// done over a turn -- so a question nobody answered held every task back, for as long as the
/// device stayed. A task due once its question has waited this long lets it go as not answered
/// (`State::let_unanswered_go`), the turn ends by itself, and the task is done.
const QUESTION_KEEPS: Duration = Duration::from_secs(120);

/// How long after a request the same words asked from another device are taken for the same
/// request, heard by both ([`State::lately_asked`]).
const SAME_ASK: Duration = Duration::from_secs(5);

/// **The longest a device's voice is waited for** ([`Link::saying`]): what it was sent to say, at
/// this many letters a second -- slower than a voice speaks, 15 or so -- and [`A_SENTENCE_STALLS`]
/// for each sentence besides. A device that says it tells its voice's end (`link::DEVICE_CAN`) and
/// does not is so not waited for longer than its saying could last.
const SPOKEN_LETTERS: f64 = 8.0;
/// What a device's voice may wait on hemera for a sentence before it lets it go (its `STALLED`),
/// and a little more.
const A_SENTENCE_STALLS: Duration = Duration::from_secs(12);

/// [`A_SENTENCE_STALLS`] -- in a test, what the test set (`tests::STALLS_MS`), so that the bound
/// passes in a test's time.
fn a_sentence_stalls() -> Duration {
    #[cfg(test)]
    if let ms @ 1.. = tests::STALLS_MS.load(std::sync::atomic::Ordering::Relaxed) {
        return Duration::from_millis(ms);
    }
    A_SENTENCE_STALLS
}

/// A device attached.
struct Link {
    send: Box<dyn Fn(Down) + Send>,
    name: String,
    glasses: bool,
    /// What it reads that the first builds did not, as its hello said (`link::DEVICE_CAN`).
    can: Vec<String>,
    /// Its offset from UTC, in minutes, as it last said it (`link::Ask::utc_offset`); none from an
    /// older device.
    utc_offset: Option<i32>,
    /// What it was sent to say on this link ([`Down::Say`]), and of that what it said it has said
    /// (`Up::Spoken`): [`Link::saying`].
    says: u64,
    spoken: u64,
    /// When what it was sent to say will have been said, at the latest ([`SPOKEN_LETTERS`]).
    voice_until: Option<Instant>,
    /// What it was last told of the other devices' voices (`Down::Elsewhere`).
    told_elsewhere: bool,
    /// The reminders and reports it was sent to say and has not said it has said (`Up::Spoken`),
    /// each with its number among [`Link::says`]: a device that goes with one has not given it
    /// ([`State::give_again`]). Only of a device that tells what it has said.
    unsaid: Vec<(u64, String)>,
    /// Told what waits for the buddy ([`State::tell_waiting`]).
    knows_waiting: bool,
    /// **Its settings are still on their way** ([`Service::settings_to_come`]): what waits for
    /// somebody in the room waits for them too.
    settling: bool,
}

/// How long a device that is out of reach is still on its link (`spatiand_stream`'s
/// `IDLE_TIMEOUT_MS`), and a little more.
const LINK_LASTS: Duration = Duration::from_secs(20);

impl Link {
    /// Whether the device said it does `what` (`link::DEVICE_CAN`).
    fn can(&self, what: &str) -> bool {
        self.can.iter().any(|c| c == what)
    }

    /// **Whether its voice is still saying what it was sent** (`Up::Spoken`): only of a device that
    /// says it tells that, and for no longer than what it was sent could take to say.
    fn saying(&self) -> bool {
        self.can("spoken") && self.spoken < self.says && self.voice_until.is_some_and(|until| Instant::now() < until)
    }
}

/// **The asking device's voice waits for another's** (the owner, 2026-12-24, of two voices heard at
/// once: "Keep the one that's still saying until finish. Then let the one device asking take the
/// control."): a device asks while another is still saying an answer the host has finished. The
/// request is taken and answered, its words shown as they come (`Down::Told`); what would be heard
/// of it -- its voice, its thinking tone, a question it asks the buddy (`ask_buddy`, said there) --
/// and the turn's end, which lets the device's voice go, are held here until the other's voice is
/// done ([`State::look_at_held`]). (A question held when the turn is let go unsaid goes with the
/// turn: `State::cut` lets it go.)
struct Held {
    /// The device asking, and the chat it asked in.
    link: u64,
    chat: String,
    /// What waits for it, in order.
    downs: Vec<Down>,
    /// The devices still saying, which it waits for; and all it waited for.
    behind: Vec<u64>,
    waited: Vec<u64>,
    /// The buddy asked (not a turn of the window's own): the conversation is at the asking device,
    /// and those it waited for are hushed when they are done, as any other device is at once.
    hush_after: bool,
}

/// The request a turn was last begun for: its words, plain ([`plain_words`]), the device, when,
/// and its chat.
struct LatelyAsked {
    words: String,
    link: u64,
    at: Instant,
    chat: String,
}

/// The answer being given.
struct Answering {
    /// The brain's number for the turn.
    turn: u64,
    /// The device it is told to, and its number for it.
    link: u64,
    tag: u64,
    /// The pal whose turn it is (`Settings::pal`).
    pal: String,
    chat: Chat,
    text: String,
    thinking: String,
    did: Vec<String>,
    model: String,
    handed_over: bool,
    /// A scheduled task being done, not a turn the buddy asked: its number and what it is
    /// called.
    task: Option<(u64, String)>,
    /// When it began, in seconds since 1970: a question to the buddy put since is this turn's.
    began: u64,
    /// What the task has to do needs a device in the room, and none is there.
    needs_room: bool,
    /// Which chat it belongs in is being decided beside it (`link::Ask::route`, `brain::Routing`).
    routing: Option<Arc<Routing>>,
    /// Its question, the last of `chat`, is not in the chat's file yet: a routed turn's is kept
    /// there only once the router has answered that it stays ([`State::keep_question`]), so that a
    /// turn moved elsewhere leaves no trace in the chat it was asked in.
    unsaved: bool,
}

/// What the room was asked through a device, and has not answered.
struct Asked {
    /// The device it was asked through.
    link: u64,
    /// Where the answer goes.
    answer: Sender<String>,
    /// A question to the buddy (`ask_buddy`): it waits for them if that device goes.
    question: Option<store::Waiting>,
    /// When it was asked: a question to the buddy that has waited [`QUESTION_KEEPS`] is let go
    /// when a task is due.
    at: Instant,
}

#[derive(Default)]
struct State {
    name: String,
    holder: bool,
    links: BTreeMap<u64, Link>,
    last_link: u64,
    /// **The device the buddy is at**, as far as this host knows: what nobody asked for just then
    /// -- a reminder, a report, a thing made meanwhile -- is told there ([`State::present`]). It is
    ///
    /// - the device last asked from, or that last said the buddy is there ([`Up::Here`]: something
    ///   was said or done there, or the glasses were put on), with glasses on it or not;
    /// - not one that has only come ([`Up::Hello`], [`State::arrived`]): that is where the buddy is
    ///   if it has glasses on and the one before has not, or if there was none and no other device
    ///   has them on;
    /// - not one whose glasses came off ([`State::here`]), while another device has them on. With
    ///   none anywhere, the buddy is taken to be where they were.
    active: Option<u64>,
    answering: Option<Answering>,
    /// The chat last talked in: what a device attaching is shown.
    chat: Option<Chat>,
    /// What the room was asked through a device and has not answered, by its number.
    asked: HashMap<u64, Asked>,
    last_asked: u64,
    said: Vec<(Instant, String)>,
    /// How the buddy last asked: the pal's settings, models and look, which a scheduled task
    /// is done with.
    last: Option<(store::Settings, spatiand_ai::AiSettings, Option<serde_json::Value>, String)>,
    /// **The request a turn was last begun for**: the same words from another device within
    /// [`SAME_ASK`] are that request, heard by both, and not asked again (round 3 of the review
    /// of 2026-12-22: two devices that heard the name at once each asked, the second cut the
    /// first's turn, and the first stayed "answering" for good).
    lately_asked: Option<LatelyAsked>,
    /// **The device that was shown what waits for a yes** ([`Told::Held`]), by its name -- a link that
    /// comes back is the same device --, and the pal that asks. Only a yes there, to that pal, is one to it (`link::Ask::may_agree`): each
    /// device shows what it was told until its next request, and the mind holds one turn's at a time
    /// -- a yes to what the deck still showed closed what the Mac had asked about since (2026-12-27).
    held_at: Option<(String, String)>,
    /// **The buddy's clock** (`crate::time`): the offset the device the buddy is at said last
    /// ([`State::follow_the_buddy`]); this host's zone while none has. The mind runs with it
    /// (`tools::Room::clock`), and the reminders are said by it.
    clock: crate::time::Clock,
    /// What of a turn waits for another device's voice to be done ([`Held`]).
    held: Option<Held>,
    /// **Reminders and reports for a device that wait for another's voice** ([`State::tell_voice`]):
    /// the device and the line, in order.
    notices: Vec<(u64, String)>,
    /// What wakes the session's thread that waits for the reminders ([`Service::remind`]): it sleeps
    /// until the bound of a voice waited for, too ([`State::voice_due`]).
    look: Option<Ring>,
}

/// The chat `id` as its file has it, if that is not a conversation forgotten (`Up::Forget`) -- here
/// or by another host of the session, before or since this one started ([`store::is_forgotten`]).
fn kept_of(id: &str) -> Option<Chat> {
    Chat::load(id).filter(|c| !store::is_forgotten(c))
}

/// Words as they are compared for the same request heard by two devices: lower case, letters and
/// numbers only, one space between.
fn plain_words(text: &str) -> String {
    text.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

/// What this host says it does in its welcome (`link::CAN`). `SPATIPAL_TEST_CAN`, for the rig: a
/// list of its own, comma between -- empty, a welcome as an older host's, with no list at all.
fn can_here() -> Vec<String> {
    match std::env::var("SPATIPAL_TEST_CAN") {
        Ok(listed) => listed.split(',').map(str::trim).filter(|w| !w.is_empty()).map(str::to_string).collect(),
        Err(_) => crate::link::CAN.iter().map(|w| w.to_string()).collect(),
    }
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

    /// The chat `id` as its file has it now -- **unless that is a conversation forgotten**
    /// ([`store::is_forgotten`]): an older device that keeps its own copy of what it asks in, and
    /// showed a chat deleted on another device, writes it back, and the settings' link brings it here.
    fn kept(&self, id: &str) -> Option<Chat> {
        kept_of(id)
    }

    /// **The chat a request is moved to, shown to its device first, as the host has it** (the review
    /// of round 3B, 2026-12-23): a device whose list had no such topic yet -- its files come by the
    /// settings' link, later -- went to the everyday chat instead, and asked there. Shown it, it has
    /// it, and asks in it with all of it, as it asks in any chat; an older device takes it as it
    /// takes any chat a host shows. (What it costs is one copy of the chat on the link before the
    /// request is asked again: 112 KB for a chat of 400 lines of 200 letters.) None for a chat with
    /// no file here: the everyday chat not begun yet, which the device begins.
    fn show_routed(&self, link: u64, chat: Option<&str>) {
        if let Some(shown) = chat.and_then(|id| self.kept(id)) {
            self.tell(link, Down::Chat(Box::new(shown)));
        }
    }

    /// The device a turn's words, voice and room requests go to: the one it is told to, while
    /// that is attached.
    fn turn_link(&self) -> Option<u64> {
        self.answering.as_ref().map(|a| a.link).filter(|l| self.links.contains_key(l))
    }

    /// The oldest thing made here with nobody in the room (`crate::make::waiting`) is begun to
    /// be sent to the device `link`: its first piece. The rest follow as the device asks.
    fn offer_made(&self, link: u64) {
        let Some(name) = crate::make::waiting().into_iter().next() else { return };
        if let Some((bytes, total)) = crate::make::piece(&name, 0) {
            log::info!("pal: a thing made while the buddy was out goes to their device ({total} bytes)");
            self.tell(link, made_piece(&name, 0, total, &bytes));
        }
    }

    /// **The buddy's clock is where the buddy is** (the review of round 3B, 2026-12-23): the offset
    /// the device they are at ([`State::active`]) said last, as it says it -- in its hello, with each
    /// request and each word that the buddy is there; that device's, or the last one said, when that
    /// device says none (an older one). Whether it changed: what is due by the clock is looked at
    /// again then ([`Service::remind`]).
    fn follow_the_buddy(&self) -> bool {
        match self.active.and_then(|at| self.links.get(&at)).and_then(|l| l.utc_offset) {
            Some(minutes) => self.clock.set(crate::time::Zone::of(Some(minutes), store::now())),
            None => false,
        }
    }

    /// The device to say something unasked to: where the buddy was last, else one with glasses,
    /// else any.
    fn present(&self) -> Option<u64> {
        self.active
            .filter(|l| self.links.contains_key(l))
            .or_else(|| self.links.iter().find(|(_, l)| l.glasses).map(|(id, _)| *id))
            .or_else(|| self.links.keys().next().copied())
    }

    /// **What waits for the buddy has changed: told where they are** (2026-12-27), and gone from the
    /// others. Each device says the first of what it is told waits, so told to all of them it was said by
    /// each, one over the other, and the next one by those in the other rooms.
    fn tell_waiting(&mut self) {
        let at = self.present();
        for (_, l) in self.links.iter_mut().filter(|(id, l)| Some(**id) != at && l.knows_waiting) {
            l.knows_waiting = false;
            (l.send)(Down::Waiting { items: Vec::new() });
        }
        if let Some(l) = at.and_then(|at| self.links.get_mut(&at)) {
            l.knows_waiting = true;
            (l.send)(Down::Waiting { items: store::waiting() });
        }
    }

    /// The buddy is at a device that has not been told what waits for them: told now, if anything does.
    /// (One that was keeps it as they go from one to another, and says it once.)
    fn waiting_where_they_are(&mut self) {
        let Some(l) = self.present().filter(|_| self.holder).and_then(|at| self.links.get_mut(&at)).filter(|l| !l.knows_waiting) else { return };
        let items = store::waiting();
        if !items.is_empty() {
            log::info!("pal: {} thing(s) waited for the buddy", items.len());
            l.knows_waiting = true;
            (l.send)(Down::Waiting { items });
        }
    }

    /// A device with glasses on, other than `but`.
    fn wearing(&self, but: u64) -> Option<u64> {
        self.links.iter().find(|(id, l)| **id != but && l.glasses).map(|(id, _)| *id)
    }

    /// The device `link` has come and said who it is: whether the buddy is there
    /// ([`State::active`]).
    fn arrived(&mut self, link: u64, name: String, glasses: bool) {
        if let Some(l) = self.links.get_mut(&link) {
            l.name = name;
            l.glasses = glasses;
        }
        let elsewhere = match self.active {
            Some(at) => at == link || !glasses || self.links.get(&at).is_some_and(|l| l.glasses),
            None => !glasses && self.wearing(link).is_some(),
        };
        if !elsewhere {
            self.active = Some(link);
        }
    }

    /// The buddy is at the device `link` ([`Up::Here`]) -- or its glasses came off, where it had
    /// them on by what it said last: then that is all it says, and the buddy is where another
    /// device has them on, if one has ([`State::active`]).
    fn here(&mut self, link: u64, glasses: bool) {
        let Some(l) = self.links.get_mut(&link) else { return };
        let before = std::mem::replace(&mut l.glasses, glasses);
        if before != glasses {
            log::info!("pal: the glasses {} at {}", if glasses { "are on" } else { "came off" }, l.name);
        }
        if !before || glasses {
            self.active = Some(link);
        } else if self.active == Some(link) {
            self.active = self.wearing(link).or(self.active);
        }
    }

    /// Whether an answer of the buddy's is being given with its device gone: the next to come, or that
    /// the buddy is at, is given it. **Not a task's** (2026-12-27): it goes on quietly as it was begun,
    /// its report said when it is done -- it was shown as an answer to the device that came.
    fn answer_is_nobodys(&self) -> bool {
        self.answering.as_ref().is_some_and(|a| a.task.is_none()) && self.turn_link().is_none()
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
    /// A task's answer, kept in the task's own chat: not the conversation, and shown to no
    /// device as it (the file reaches them with the folder).
    fn keep_task(mut chat: Chat, said: Said) {
        if !(said.text.trim().is_empty() && said.did.is_empty()) {
            chat.take_newer(Chat::load(&chat.id));
            chat.said.push(said);
            chat.updated = store::now();
            if let Err(e) = chat.save() {
                log::warn!("the task's chat could not be kept: {e}");
            }
        }
    }

    fn keep(&mut self, mut chat: Chat, said: Said) {
        // Stopped before a word: nothing was answered, and nothing is kept.
        if !(said.text.trim().is_empty() && said.did.is_empty()) {
            chat.take_newer(self.kept(&chat.id));
            chat.said.push(said);
            // (Never back: a conversation begun anew under a forgotten chat's id is newer than the
            // copy a device still has of that one, `Up::Ask`.)
            chat.updated = store::now().max(chat.updated);
            if let Err(e) = chat.save() {
                log::warn!("the chat could not be kept: {e}");
            }
        }
        self.tell_all(&Down::Chat(Box::new(chat.clone())), None);
        self.chat = Some(chat);
    }

    /// What a change made in the settings did, for the device `link` that made it: a line to show
    /// (`Down::Reply`) to a device that reads one, else a reminder (`Down::Notice`), as before.
    fn reply(&self, link: u64, line: String) {
        let reads = self.links.get(&link).is_some_and(|l| l.can("reply"));
        self.tell(link, if reads { Down::Reply { line } } else { Down::Notice { line } });
    }

    /// **The device whose turn `tag` is over without its word is told so**, as an answer of
    /// nothing (round 3 of the review of 2026-12-22): cut by a request from another device, it
    /// stayed "answering" for good -- its own Stop would then have stopped the other's turn.
    fn release(&self, link: u64, tag: u64) {
        self.tell(link, Down::Told { tag, told: Told::Done(Said::default()) });
    }

    /// **What the device `link` was saying stops**: its voice is hushed, and its thinking tone and
    /// its waiting for the model end -- as a Stop pressed there ends them (the review of round 3B,
    /// 2026-12-23). A turn's voice is told only to the turn's device, so one whose turn another
    /// device ended was told nothing more: a phone whose story the desk's request cut spoke 15 more
    /// sentences of it, 40 s, over the desk's answer, and a tone on would have played on. (Before
    /// it is told its turn is over: a device takes a tone or a wait only of its own turn.)
    fn quiet(&mut self, link: u64) {
        self.tell(link, Down::Thinking { on: false });
        self.tell(link, Down::Generating { on: false });
        self.hush(link);
    }

    /// The device `link`'s voice is hushed: what it was sent to say is not waited for.
    fn hush(&mut self, link: u64) {
        if let Some(l) = self.links.get_mut(&link) {
            l.spoken = l.says;
        }
        self.tell(link, Down::Hush);
        self.tell_elsewhere();
    }

    /// **Each device that reads it is told whether another is saying something** (`Down::Elsewhere`),
    /// when that changes: what it would say of its own accord waits meanwhile. Looked at as a voice
    /// is given something to say, says it is done, is hushed or goes, and with whatever a device or
    /// the mind says next (a voice waited for longer than it could last).
    fn tell_elsewhere(&mut self) {
        let saying: Vec<u64> = self.links.iter().filter(|(_, l)| l.saying()).map(|(id, _)| *id).collect();
        let changed: Vec<(u64, bool)> = self
            .links
            .iter_mut()
            .filter(|(_, l)| l.can("elsewhere"))
            .filter_map(|(id, l)| {
                let now = saying.iter().any(|s| s != id);
                (now != std::mem::replace(&mut l.told_elsewhere, now)).then_some((*id, now))
            })
            .collect();
        let waits = changed.iter().any(|(_, saying)| *saying);
        for (link, saying) in changed {
            self.tell(link, Down::Elsewhere { saying });
        }
        if waits {
            self.voices_waited_for();
        }
    }

    /// **When a voice waited for is waited for no longer** ([`Link::saying`]): the soonest bound of
    /// a device still saying -- what it was sent could have been said by then -- while something
    /// waits on it (an answer, a reminder, a device told another says something). Slept until by
    /// [`Service::remind`], once: a device that never tells its voice's end held the other's answer
    /// for good when nothing else came to look again (the review of the one voice, 2026-12-24).
    fn voice_due(&self) -> Option<Instant> {
        let waits = self.held.is_some() || !self.notices.is_empty() || self.links.values().any(|l| l.told_elsewhere);
        waits.then(|| self.links.values().filter(|l| l.saying()).filter_map(|l| l.voice_until).min()).flatten()
    }

    /// Something has begun to wait for a voice: [`Service::remind`] looks at when it is due
    /// ([`State::voice_due`]).
    fn voices_waited_for(&self) {
        self.look_again();
    }

    /// The device `link` is waited for no longer ([`Service::settings_to_come`]).
    fn settled(&mut self, link: u64) {
        if self.links.get_mut(&link).is_some_and(|l| std::mem::take(&mut l.settling)) {
            self.look_again();
        }
    }

    /// [`Service::remind`] looks at what is due again.
    fn look_again(&self) {
        if let Some(look) = &self.look {
            look.ring();
        }
    }

    /// **What of a turn is heard, and its end, go to its device `link` -- or wait** ([`Held`]): its
    /// voice, its tone, its waiting for the model, a reminder said there, the turn's end. A hush of
    /// the turn's own takes back what of its words waited.
    ///
    /// **A reminder or a report said at a device that is not waiting so waits too** (the review of
    /// the one voice, 2026-12-24): with the buddy at the desk while the phone still said its story,
    /// a reminder due was said at the desk at once, over it. It waits for every other device still
    /// saying something ([`State::notices`]), as an answer does, and is said once none is
    /// ([`State::look_at_held`]); at the device still saying, it goes to that voice, after what it
    /// says.
    fn tell_voice(&mut self, link: u64, what: Down) {
        if let Some(held) = self.held.as_mut().filter(|h| h.link == link) {
            match what {
                Down::Hush => held.downs.retain(|d| !matches!(d, Down::Say { .. })),
                what => held.downs.push(what),
            }
            return;
        }
        let what = match what {
            Down::Notice { line } if !self.still_saying(link).is_empty() => {
                log::info!("pal: a reminder for {} waits for another device's voice", self.links.get(&link).map(|l| l.name.as_str()).unwrap_or_default());
                self.notices.push((link, line));
                self.voices_waited_for();
                return;
            }
            what => what,
        };
        // A reminder said aloud is the device's voice saying something, as an answer's is, where both ends count it
        // (`link::DEVICE_CAN`'s `notices`).
        let spoken = match &what {
            Down::Say { text } => Some(text),
            Down::Notice { line } if self.links.get(&link).is_some_and(|l| l.can("notices")) => Some(line),
            _ => None,
        };
        let said = spoken.is_some();
        let notice = matches!(what, Down::Notice { .. });
        if let (Some(text), Some(l)) = (spoken, self.links.get_mut(&link)) {
            l.says += 1;
            if notice && l.can("spoken") {
                l.unsaid.push((l.says, text.clone()));
            }
            let from = l.voice_until.filter(|until| *until > Instant::now()).unwrap_or_else(Instant::now);
            l.voice_until = Some(from + Duration::from_secs_f64(text.chars().count() as f64 / SPOKEN_LETTERS) + a_sentence_stalls());
        }
        self.tell(link, what);
        if said {
            self.tell_elsewhere();
        }
    }

    /// The devices other than `but` still saying what they were sent ([`Link::saying`]).
    fn still_saying(&self, but: u64) -> Vec<u64> {
        self.links.iter().filter(|(id, l)| **id != but && l.saying()).map(|(id, _)| *id).collect()
    }

    /// **The asking device's voice goes on once those it waits for are done** ([`Held`]): each
    /// that said so (`Up::Spoken`), went away, or has had longer than its saying could last.
    fn look_at_held(&mut self) {
        self.tell_elsewhere();
        if let Some(held) = self.held.as_mut() {
            let links = &self.links;
            held.behind.retain(|d| links.get(d).is_some_and(Link::saying));
            if held.behind.is_empty() {
                self.let_held_go(true);
            }
        }
        // (After the answer that waited, whose voice a reminder at another device then waits for.)
        self.let_notices_go();
    }

    /// **The reminders and reports that waited for another device's voice are said** where none is
    /// saying now ([`State::notices`]); the others wait on. One whose device has gone is said where
    /// the buddy is, and with no device kept for them as a report is.
    fn let_notices_go(&mut self) {
        for (link, line) in std::mem::take(&mut self.notices) {
            match Some(link).filter(|l| self.links.contains_key(l)) {
                Some(to) => self.tell_voice(to, Down::Notice { line }),
                None => self.give(line),
            }
        }
    }

    /// **A reminder or a report given where the buddy is** -- and with no device there, kept for them
    /// as a report is.
    fn give(&mut self, line: String) {
        self.give_of(None, line);
    }

    /// [`Self::give`], of the task `task`: kept for the buddy, it goes when that has a newer report.
    fn give_of(&mut self, task: Option<u64>, line: String) {
        match self.present() {
            Some(to) => self.tell_voice(to, Down::Notice { line }),
            None => {
                if let Err(why) = store::wait_for_buddy(store::Waiting { kind: "report".into(), text: line, task, ..Default::default() }) {
                    log::warn!("pal: a reminder could not be kept for the buddy: {why}");
                }
            }
        }
    }

    /// **A task, `title`, could not be done**: tried again in a while, by any host, its claim standing
    /// until then; and the buddy is told, once, when it has gone on for an hour (`store::task_failed`).
    fn task_failed(&mut self, id: u64, title: &str, why: &str) {
        log::warn!("pal: task {id} could not be done: {why}");
        match store::task_failed(id, store::now(), why, self.clock.zone()) {
            Ok(true) => self.give_of(Some(id), format!("{title}: I could not do this yet, and go on trying for a day: {why}")),
            Ok(false) => {}
            Err(e) => log::warn!("pal: task {id}: {e}"),
        }
    }

    /// **What a device that has gone was to say and did not is given again** (2026-12-27): one out
    /// of the Wi-Fi's reach, or asleep, is on its link for 15 s more, and a reminder due in them was
    /// sent there, marked said, and never heard. Not where its voice has had the time for it and
    /// the link still held for [`LINK_LASTS`] after: it had it.
    fn give_again(&mut self, gone: Link) {
        if gone.voice_until.is_some_and(|until| Instant::now() > until + LINK_LASTS) {
            return;
        }
        for (_, line) in gone.unsaid {
            log::info!("pal: a reminder sent to {} was not said there: given again", gone.name);
            self.give(line);
        }
    }

    /// The wait is over ([`Held`]). `say`: the other voices are done, and the asking device is told
    /// all that waited -- the buddy asked there, and those it waited for are hushed now, their
    /// conversation over. Else -- asked anew, stopped, or its chat deleted -- only the turn's end
    /// and a reminder are told, and nothing of its voice.
    fn let_held_go(&mut self, say: bool) {
        let Some(held) = self.held.take() else { return };
        if say {
            let name = |l: &u64| self.links.get(l).map(|l| l.name.clone()).unwrap_or_default();
            log::info!("pal: {} said what it was sent: {}'s answer is said now", held.waited.iter().map(name).collect::<Vec<_>>().join(", "), name(&held.link));
            if held.hush_after {
                for done in &held.waited {
                    if self.links.get(done).is_some_and(|l| l.can("hush")) {
                        self.hush(*done);
                    }
                }
            }
        }
        for down in held.downs {
            match down {
                Down::Told { .. } => self.tell(held.link, down),
                // (A reminder waits on for a voice still saying: [`State::tell_voice`].)
                down @ Down::Notice { .. } => self.tell_voice(held.link, down),
                down if say => self.tell_voice(held.link, down),
                _ => {}
            }
        }
    }

    /// A routed turn goes on where it was asked (`brain::Routing`): its question is kept in the
    /// chat's file now -- after whatever another device said in it meanwhile -- and the other
    /// devices are shown it. Nothing when it is kept already.
    fn keep_question(&mut self) {
        let Some(a) = self.answering.as_mut().filter(|a| a.unsaved) else { return };
        a.unsaved = false;
        if let Some(question) = a.chat.said.pop() {
            a.chat.take_newer(kept_of(&a.chat.id));
            a.chat.said.push(question);
        }
        a.chat.updated = store::now().max(a.chat.updated);
        if let Err(e) = a.chat.save() {
            log::warn!("the chat could not be kept: {e}");
        }
        let (chat, link) = (a.chat.clone(), a.link);
        self.tell_all(&Down::Chat(Box::new(chat.clone())), Some(link));
        self.chat = Some(chat);
    }

    /// The answer being given ends here, kept as far as it came. A question to the buddy it
    /// waits on is let go with it: stopped, or cut by the next thing asked -- which left the
    /// question waiting, its turn's thread with it, and a late answer went to a turn that was
    /// no more (the review of 2026-12-22). `by`: the device whose request or Stop cut it; the
    /// turn's own device, if another, is told that it is over ([`State::release`]).
    fn cut(&mut self, by: Option<u64>) {
        self.let_questions_go();
        // A routed turn whose router has not answered stays where it was asked, its question
        // kept there as any cut turn's is.
        if let Some(routing) = self.answering.as_ref().and_then(|a| a.routing.clone()) {
            routing.stays();
        }
        self.keep_question();
        if let Some(a) = self.answering.take() {
            // (A task due meanwhile waited for its end, and nothing else tells of this one.)
            self.look_again();
            let task = a.task.clone();
            let (link, tag) = (a.link, a.tag);
            let said = Said { role: "assistant".into(), text: a.text, thinking: a.thinking, did: a.did, calls: Vec::new(), model: if a.handed_over { a.model } else { String::new() }, at: store::now() };
            match task {
                // A task cut short is nobody's again, and due as it was.
                Some((id, _)) => {
                    State::keep_task(a.chat, said);
                    store::task_let_go(id);
                }
                None => {
                    self.keep(a.chat, said);
                    // (After the chat it is shown, which holds its question; quiet first.)
                    if by.is_some_and(|by| by != link) {
                        if self.held.as_ref().is_some_and(|h| h.link == link) {
                            self.let_held_go(false);
                        }
                        self.quiet(link);
                        self.release(link, tag);
                    }
                }
            }
        }
    }

    /// The answer being given ends here, and nothing of it is kept: its chat is forgotten
    /// (`Up::Forget`). As [`State::cut`] otherwise.
    fn drop_turn(&mut self, by: Option<u64>) {
        self.let_questions_go();
        if let Some(a) = self.answering.take() {
            self.look_again();
            if let Some(routing) = &a.routing {
                routing.stays();
            }
            if by.is_some_and(|by| by != a.link) {
                if self.held.as_ref().is_some_and(|h| h.link == a.link) {
                    self.let_held_go(false);
                }
                self.quiet(a.link);
                self.release(a.link, a.tag);
            }
        }
    }

    /// The questions to the buddy the turn waits on are let go, as skipped.
    fn let_questions_go(&mut self) {
        let asking: Vec<u64> = self.asked.iter().filter(|(_, asked)| asked.question.is_some()).map(|(id, _)| *id).collect();
        for id in asking {
            if let Some(asked) = self.asked.remove(&id) {
                let _ = asked.answer.send(json!({"skipped": true}).to_string());
            }
        }
    }

    /// **A question to the buddy nobody answers does not keep a task from its time** (the review
    /// of 2026-12-22): looked at because a task is due, a question the turn has waited on for
    /// [`QUESTION_KEEPS`] is let go as not answered -- the model is told so, and ends the turn by
    /// itself (`tools::NOT_ANSWERED`), and the device takes the question down with the turn. When
    /// a question has not waited that long yet: when it will have, to look again then.
    fn let_unanswered_go(&mut self, now: Instant) -> Option<Instant> {
        let mut later: Option<Instant> = None;
        let mut old = Vec::new();
        for (id, asked) in self.asked.iter().filter(|(_, asked)| asked.question.is_some()) {
            let keeps = asked.at + QUESTION_KEEPS;
            if now >= keeps {
                old.push(*id);
            } else {
                later = Some(later.map_or(keeps, |l| l.min(keeps)));
            }
        }
        for id in old {
            if let Some(asked) = self.asked.remove(&id) {
                log::info!("pal: a question to the buddy waited {} s unanswered, and a task is due: let go", asked.at.elapsed().as_secs());
                let _ = asked.answer.send(json!({"unanswered": true}).to_string());
            }
        }
        later
    }
}

/// The voice of a mind that is not where it is heard: what it says goes to the device.
struct Far(Arc<Mutex<State>>);

impl Far {
    fn tell(&self, what: Down) {
        let mut state = self.0.lock().unwrap();
        if let Some(link) = state.turn_link() {
            state.tell_voice(link, what);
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
    look: Ring,
}

fn made_piece(name: &str, offset: u64, total: u64, bytes: &[u8]) -> Down {
    use base64::Engine;
    Down::Made { name: name.to_string(), offset, total, data: base64::engine::general_purpose::STANDARD.encode(bytes) }
}

impl Service {
    /// **Make a picture, a video or an object here**, for a turn with no device in the room (a
    /// scheduled task): begun on a thread of its own and answered at once; kept by this
    /// machine (`crate::make::waiting_folder`) and given to the buddy's device when they are
    /// in the room -- at once, if one has come meanwhile. What could not be made waits for
    /// them as a report.
    fn make_here(&self, with: &serde_json::Value, settings: &store::Settings, ai: &spatiand_ai::AiSettings) -> serde_json::Value {
        let hemera = spatiand_voice::hemera::Hemera::new(&ai.hemera);
        if !hemera.is_set() {
            return json!({"error": "no hemera is set to make it with"});
        }
        let mut with = with.clone();
        with["own"] = json!(crate::make::own_of(&with, &settings.pal).to_string_lossy());
        let asked = match crate::make::asked(&with, [settings.picture_model.as_str(), settings.video_model.as_str(), settings.object_model.as_str()]) {
            Ok(asked) => asked.on_the_host(),
            Err(why) => return json!({"error": why}),
        };
        let begun = asked.begun();
        let said = asked.kind.said();
        log::info!("pal: making a {said} here, with nobody in the room");
        let s = self.clone();
        let _ = std::thread::Builder::new().name("spatipal-make".into()).spawn(move || match crate::make::make(&hemera, &asked, &|_| {}) {
            Ok(_) => {
                log::info!("pal: made a {said}; kept until the buddy is in the room");
                let state = s.state.lock().unwrap();
                if let Some(link) = state.present() {
                    state.offer_made(link);
                }
            }
            Err(why) => {
                log::warn!("pal: a {said} could not be made: {why}");
                let _ = store::wait_for_buddy(store::Waiting { kind: "report".into(), text: format!("The {said} could not be made: {why}"), ..Default::default() });
            }
        });
        json!({"content": begun})
    }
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
        let (look, looks) = crate::bell::bell().expect("a pipe and a clock");
        let state = Arc::new(Mutex::new(State { name: name.to_string(), holder: true, look: Some(look.clone()), ..Default::default() }));
        let (ask, asks) = channel::<(String, Sender<String>)>();
        let clock = state.lock().unwrap().clock.clone();
        let room = Room { ask, wake: Arc::new(|| {}), clock, pal: String::new(), stopped: None };
        let (tell, told) = channel();
        let brain = Arc::new(Brain::start(room, Voice::new(Far(state.clone())), tell));
        let service = Service { state, brain, look };
        let s = service.clone();
        std::thread::Builder::new().name("pal-room".into()).spawn(move || s.ask_the_room(asks)).expect("a thread");
        let s = service.clone();
        std::thread::Builder::new().name("pal-told".into()).spawn(move || s.pass_on(told)).expect("a thread");
        let s = service.clone();
        std::thread::Builder::new().name("pal-reminders".into()).spawn(move || s.remind(looks)).expect("a thread");
        service.open_services();
        // (Not in the tests: the pals' folder is the process's.)
        if !cfg!(test) {
            let _ = std::thread::Builder::new().name("pal-downloads".into()).spawn(|| crate::files::downloads_kept_in_bounds(&crate::pack::root()));
        }
        service
    }

    /// The buddy's services (`crate::mcp`) brought to what their setup says, on a thread of its
    /// own -- a program may have to start -- and the devices told what there is then. Called
    /// when the host starts, when the setup is changed here, and when a turn or an open
    /// settings page finds the setup changed (by another host: the folder syncs).
    fn open_services(&self) {
        // (Not in the tests: the services open are the process's, and theirs run side by side.)
        if cfg!(test) {
            return;
        }
        let s = self.clone();
        crate::mcp::refresh_soon(move || {
            let state = s.state.lock().unwrap();
            state.tell_all(&Down::Services { shown: crate::mcp::shown() }, None);
        });
    }

    /// A device has linked: what is for it is given to `send`. Its number, for [`Service::heard`]
    /// and [`Service::detach`].
    pub fn attach(&self, send: impl Fn(Down) + Send + 'static) -> u64 {
        let mut state = self.state.lock().unwrap();
        state.last_link += 1;
        let id = state.last_link;
        state.links.insert(id, Link { send: Box::new(send), name: String::new(), glasses: false, can: Vec::new(), utc_offset: None, says: 0, spoken: 0, voice_until: None, told_elsewhere: false, unsaid: Vec::new(), knows_waiting: false, settling: false });
        id
    }

    /// **The device `link` has come, and its settings have not** (2026-12-27): what waited for
    /// somebody in the room -- a task, a reminder -- began the moment it said hello, by the settings
    /// this host had before: of a model the buddy had changed since, or a task that they had
    /// cancelled, or another host had done, while they were apart. It is not begun for that device
    /// until [`Service::settings_are_here`], or the buddy does something there.
    pub fn settings_to_come(&self, link: u64) {
        if let Some(l) = self.state.lock().unwrap().links.get_mut(&link) {
            l.settling = true;
        }
    }

    /// The settings of the device `link` are in step with this host's: what waited for it is looked
    /// at now. `changed`: some came -- how the buddy last asked ([`State::last`]) is from before them,
    /// and a task is done by what is kept.
    pub fn settings_are_here(&self, link: u64, changed: bool) {
        let mut state = self.state.lock().unwrap();
        if changed {
            state.last = None;
        }
        state.settled(link);
    }

    /// The device has gone. What the room was asked through it is answered as not there; an
    /// answer being given to it goes on, to another device if one is attached.
    pub fn detach(&self, link: u64) {
        let mut state = self.state.lock().unwrap();
        let Some(gone) = state.links.remove(&link) else { return };
        log::info!("pal: {} has gone", if gone.name.is_empty() { "a device" } else { &gone.name });
        let unanswered: Vec<u64> = state.asked.iter().filter(|(_, asked)| asked.link == link).map(|(id, _)| *id).collect();
        // (A question among them waits for the buddy now: shown at once at a device that is there.)
        let waits = unanswered.iter().any(|id| state.asked.get(id).is_some_and(|asked| asked.question.is_some()));
        for id in unanswered {
            match state.asked.remove(&id) {
                // A question to the buddy, who has gone: it waits for them.
                Some(Asked { answer, question: Some(question), .. }) => {
                    let _ = answer.send(wait_with(question).to_string());
                }
                Some(Asked { answer, question: None, .. }) => {
                    let _ = answer.send(json!({"error": "the device has gone"}).to_string());
                }
                None => {}
            }
        }
        if state.active == Some(link) {
            state.active = None;
        }
        if waits {
            state.tell_waiting();
        }
        // What of its turn waited for another's voice is nobody's now -- but a reminder among it --;
        // a voice it waited for is done.
        let held = state.held.take_if(|h| h.link == link).map(|h| h.downs).unwrap_or_default();
        state.look_at_held();
        state.give_again(gone);
        for down in held {
            if let Down::Notice { line } = down {
                state.give(line);
            }
        }
        if state.answering.as_ref().is_some_and(|a| a.link == link) {
            // A routed turn whose router has not answered: it goes on where it was asked, with
            // nobody to ask it elsewhere -- finished and kept there, as any answer whose device
            // has gone.
            if let Some(routing) = state.answering.as_ref().and_then(|a| a.routing.clone()) {
                routing.stays();
            }
            state.keep_question();
            if let Some(other) = state.present() {
                // A task goes on through the other device, quietly as before.
                match state.answering.as_mut().filter(|a| a.task.is_some()) {
                    Some(task) => task.link = other,
                    None => state.hand_answer_to(other),
                }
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
        self.look.ring();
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
        // (A voice waited for longer than its saying could last is waited for no more.)
        state.look_at_held();
        // (The buddy is at work there: a file of its settings that does not come is not waited for.)
        if matches!(said, Up::Ask(_) | Up::Here { .. }) {
            state.settled(link);
        }
        match said {
            Up::Hello { name, glasses, can, utc_offset } => {
                log::info!("pal: {name} is here{}", if glasses { ", with glasses" } else { "" });
                if let Some(l) = state.links.get_mut(&link) {
                    l.can = can;
                    l.utc_offset = utc_offset;
                }
                state.arrived(link, name, glasses);
                state.follow_the_buddy();
                state.tell(link, Down::Welcome { name: state.name.clone(), holder: state.holder, can: can_here() });
                // An answer whose device went away is this one's now; else it sees the chat --
                // **if it is still there** (round 3 of the review of 2026-12-22): one deleted on
                // a device came back to it, and was written there again.
                if state.answer_is_nobodys() {
                    state.hand_answer_to(link);
                } else if let Some(chat) = state.chat.clone().filter(|c| Chat::load(&c.id).is_some()) {
                    state.tell(link, Down::Chat(Box::new(chat)));
                }
                // What waited for the buddy while they were out of the room -- after whether another
                // device is saying something, which its voice waits for.
                state.tell_elsewhere();
                state.waiting_where_they_are();
                // And what was made for them meanwhile, by this machine.
                state.offer_made(link);
                drop(state);
                self.look.ring();
            }
            Up::Here { glasses, utc_offset } => {
                if let Some(l) = state.links.get_mut(&link).filter(|_| utc_offset.is_some()) {
                    l.utc_offset = utc_offset;
                }
                state.here(link, glasses);
                // (Moved on, a reminder by the day may be due now where they are.)
                if state.follow_the_buddy() {
                    self.look.ring();
                }
                if state.answer_is_nobodys() {
                    state.hand_answer_to(link);
                }
                state.waiting_where_they_are();
            }
            Up::Ask(ask) => {
                let Ask { tag, mut chat, look, settings, ai, appearance, looks, ended_ms, may_agree, answers, own, route, utc_offset } = *ask;
                let from = state.links.get(&link).map(|l| l.name.clone()).unwrap_or_default();
                log::info!("pal: asked from {from}");
                // **Nothing a device says names a file outside its folder** (the review of round 3B,
                // 2026-12-23): the chat's id is its file's name, the pal's its folder's.
                if !store::is_name(&chat.id) || !crate::pack::is_folder(&settings.pal) {
                    log::warn!("pal: asked in the chat {} of the pal {}, which can be no file's or folder's names: not asked", store::named(&chat.id), store::named(&settings.pal));
                    state.tell(link, Down::Told { tag, told: Told::Trouble("That chat or that pal has a name no file of the host's can have: nothing was asked.".into()) });
                    return;
                }
                // **A chat deleted on another device does not come back from this one** (the
                // review of round 3B, 2026-12-23): one that is not told (an older device), or asks
                // before it hears, asks in it with all of it. What was said in it before is not
                // kept again, nor given to the model: the question goes on as a conversation of its
                // own under the id, titled by its words -- where it would have gone on had the
                // chat been deleted there, the device's window shows it then (`Down::Chat`).
                // **Known by whichever host holds the session** (2026-12-24): forgotten by this one
                // before it was started again, or by another, it came back whole.
                if store::is_forgotten(&chat) && chat.said.len() > 1 {
                    log::info!("pal: asked from {from} in a chat deleted on another device: its question goes on in a conversation of its own");
                    let question = chat.said.pop();
                    chat.said.clear();
                    chat.said.extend(question);
                    chat.title = chat.said.last().map(|q| q.text.chars().take(48).collect()).unwrap_or_default();
                    // Newer than the copy the device has, however soon it is answered: a device
                    // shown the chat as kept takes it only if it is (`Chat::older_than`) -- with
                    // less said in it, by its time alone.
                    chat.updated = chat.updated.saturating_add(1);
                }
                // **The same words from another device a moment after are the same request,
                // heard by both** (round 3 of the review of 2026-12-22: two devices that heard
                // the name at once each asked, and the second cut the first's turn): asked once.
                // That device is told its turn is over and shown the chat it is answered in, and
                // where the buddy is does not change for it.
                let words = chat.said.last().map(|q| plain_words(&q.text)).unwrap_or_default();
                if !own && !words.is_empty() && state.lately_asked.as_ref().is_some_and(|l| l.link != link && l.words == words && l.at.elapsed() < SAME_ASK) {
                    log::info!("pal: the same words from {from} as another device asked a moment ago: heard by both, asked once");
                    state.release(link, tag);
                    let shown = state.lately_asked.as_ref().map(|l| l.chat.clone()).unwrap_or_default();
                    // (Not while its router has not answered: it may go on in another chat.)
                    let chat = match state.answering.as_ref().filter(|a| a.chat.id == shown) {
                        Some(a) if a.unsaved => None,
                        Some(a) => Some(a.chat.clone()),
                        None => state.kept(&shown),
                    };
                    if let Some(chat) = chat {
                        state.tell(link, Down::Chat(Box::new(chat)));
                    }
                    return;
                }
                // **The answer to what another pal asked is not this one's** (2026-12-27): its question went
                // into this one's chat as its own words, and to its model. Nothing is asked, the buddy is told
                // whose it is, and it waits on -- shown again, for when that pal is open.
                if let Some(id) = answers {
                    let whose = store::waiting().into_iter().find(|w| w.id == id).and_then(|w| state.kept(&w.chat)).map(|c| c.pal).filter(|pal| pal.trim() != settings.pal.trim());
                    if let Some(whose) = whose {
                        log::info!("pal: an answer from {from} to a question of another pal's: not asked, and it waits on");
                        let name = crate::pack::name_of(&whose);
                        state.release(link, tag);
                        state.reply(link, format!("{name} asked that: answer it with {name} chosen in SpatiPal's settings."));
                        state.tell(link, Down::Waiting { items: store::waiting() });
                        return;
                    }
                }
                // The services' setup changed on another host since: this turn has what is
                // open, the next what is opened now.
                if !cfg!(test) && crate::mcp::stale() {
                    self.open_services();
                }
                // A private pal's words stay out of this host's log, as they do out of its device's.
                store::set_private(crate::pack::is_private(&settings.pal));
                let may_agree = may_agree && state.held_at.as_ref().is_some_and(|(at, pal)| *at == from && *pal == settings.pal);
                state.last = Some((settings.clone(), ai.clone(), appearance.clone(), looks.clone()));
                // Where the buddy is: where they asked, before and whatever the router says of
                // the request -- what falls due while it is sorted goes there -- and their clock
                // the one they asked by.
                state.active = Some(link);
                if let Some(l) = state.links.get_mut(&link).filter(|_| utc_offset.is_some()) {
                    l.utc_offset = utc_offset;
                }
                if state.follow_the_buddy() {
                    self.look.ring();
                }
                // **The device asking takes the control** (the owner, 2026-12-24): an answer that waited
                // for another's voice ([`Held`]) is not said now; its end is told.
                state.let_held_go(false);
                // Asked over an answer, from here or another device: that one ends as it is, and
                // another device whose turn it was is told so, quiet (`State::quiet`).
                let quieted = state.answering.as_ref().filter(|a| a.task.is_none() && a.link != link).map(|a| a.link);
                if state.answering.is_some() {
                    self.brain.stop();
                    state.cut(Some(link));
                }
                // **One voice at a time** (the owner, 2026-12-24, of two voices heard at once: "Keep
                // the one that's still saying until finish. Then let the one device asking take the
                // control."): a device still saying an answer that is whole says it to its end, and
                // what of this answer is heard waits for it ([`Held`]) -- a turn of the window's own
                // as the buddy's. (One whose answer this request cut was quieted above, and is not
                // waited for; nor one that does not tell its voice's end, `link::DEVICE_CAN`.)
                let behind = state.still_saying(link);
                // **The buddy's own words here end what any other device is saying** (the review of
                // round 3B, 2026-12-23): one still saying an answer that was whole went on under this
                // one's answer -- on one device the next answer waits for the voice, two devices
                // cannot wait for each other. Not for a turn of the window's own, which is not the
                // buddy's: it ends only the answer it cuts (above); nor for the same words heard by
                // both (before), which the other device's answer is the answer to. **Nor to a
                // device that does not say it can** (`link::DEVICE_CAN`): most say nothing just then,
                // and an older one hushed in its silence let go what it was hearing, and took what
                // was said near it in the next eight seconds without its name.
                // **Nor to one still saying, now** (2026-12-24, above): it is hushed when it is done.
                if !own {
                    let others: Vec<u64> = state.links.iter().filter(|(l, of)| **l != link && Some(**l) != quieted && !behind.contains(l) && of.can("hush")).map(|(l, _)| *l).collect();
                    for other in others {
                        state.hush(other);
                    }
                }
                let Some(question) = chat.said.pop() else { return };
                // Gone on with from another device meanwhile: the question is added to that.
                // The file may be the device's own, come ahead of its asking, question and all --
                // never a conversation forgotten here (`State::kept`).
                chat.take_newer(state.kept(&chat.id));
                if chat.said.last() == Some(&question) {
                    chat.said.pop();
                }
                // The answer to a question that waited: the question is in the chat before it,
                // as the pal's, and waits no more.
                if let Some(id) = answers {
                    let asked = store::change_waiting(|all| all.iter().position(|w| w.id == id).map(|i| all.remove(i))).ok().flatten();
                    if let Some(asked) = asked {
                        // A task that waited for this answer waits no more.
                        if let Some(task) = asked.task {
                            let _ = store::change_reminders(|all| all.iter_mut().filter(|r| r.id == task && r.state == "asked").for_each(|r| r.state.clear()));
                        }
                        if chat.said.last().map(|s| s.text.as_str()) != Some(asked.text.as_str()) {
                            chat.said.push(Said { role: "assistant".into(), text: asked.text, at: asked.at, ..Default::default() });
                        }
                    }
                    state.tell_waiting();
                } else {
                    state.waiting_where_they_are();
                }
                // The everyday chat is not a subject gone on with: the model is given what was
                // said in it lately ("Go on in the last chat"'s hours), and not what is older --
                // from a step back, and the last exchange always (`brain::lately`).
                let history = if crate::topics::is_main(&chat) {
                    let since = store::now().saturating_sub(settings.continue_hours as u64 * 3600);
                    crate::brain::lately(&chat.said, since).to_vec()
                } else {
                    chat.said.clone()
                };
                let text = question.text.clone();
                // **Which chat it belongs in is decided beside its answer** (`brain::Routing`),
                // when the device asks for that: not for its own turns, an answer to what waits
                // for a yes or to a question, a look -- each of the chat it came in -- nor with
                // no hemera to ask. The router is told the chat as it was before the request.
                let routing = (route && !own && !look && !may_agree && answers.is_none() && !ai.hemera.trim().is_empty()).then(Routing::new);
                let before = routing.as_ref().map(|_| chat.clone());
                let router = routing.as_ref().map(|_| (settings.pal.clone(), ai.clone()));
                chat.said.push(question);
                chat.updated = store::now().max(chat.updated);
                // (A routed turn's question is kept once the router has answered:
                // `State::keep_question`.)
                if routing.is_none() {
                    if let Err(e) = chat.save() {
                        log::warn!("the chat could not be kept: {e}");
                    }
                }
                let ended = ended_ms.and_then(|ms| Instant::now().checked_sub(Duration::from_millis(ms)));
                if !behind.is_empty() {
                    let names: Vec<String> = behind.iter().filter_map(|l| state.links.get(l)).map(|l| l.name.clone()).collect();
                    log::info!("pal: {} still saying an answer: what of {from}'s is heard waits for it", names.join(", "));
                    state.held = Some(Held { link, chat: chat.id.clone(), downs: Vec::new(), behind: behind.clone(), waited: behind, hush_after: !own });
                    state.voices_waited_for();
                }
                let pal = settings.pal.clone();
                let turn = Turn { number: 0, chat: chat.id.clone(), text: text.clone(), history, look, settings, ai, appearance, looks, ended, may_agree, unattended: false, own, route: routing.clone() };
                match self.brain.ask(turn) {
                    Some(turn) => {
                        if routing.is_none() {
                            state.tell_all(&Down::Chat(Box::new(chat.clone())), Some(link));
                            state.chat = Some(chat.clone());
                        }
                        state.lately_asked = Some(LatelyAsked { words, link, at: Instant::now(), chat: chat.id.clone() });
                        let unsaved = routing.is_some();
                        state.answering = Some(Answering { turn, link, tag, pal, chat, text: String::new(), thinking: String::new(), did: Vec::new(), model: String::new(), handed_over: false, task: None, began: store::now(), needs_room: false, routing: routing.clone(), unsaved });
                        if let (Some(gate), Some(before), Some((pal, ai))) = (routing, before, router) {
                            drop(state);
                            self.route_beside(turn, gate, text, before, pal, ai);
                        }
                    }
                    None => {
                        state.held = None;
                        state.tell(link, Down::Told { tag, told: Told::Trouble("The host's mind has stopped.".into()) });
                    }
                }
            }
            // Where a request belongs: the small model's word, off this thread.
            Up::Route { tag, text, current, pal, ai } => {
                drop(state);
                let s = self.clone();
                let _ = std::thread::Builder::new().name("spatipal-route".into()).spawn(move || {
                    let hemera = spatiand_voice::hemera::Hemera::new(&ai.hemera);
                    // (A pal of a name that can be no folder's has no chats: where it is.)
                    let routed = if hemera.is_set() && crate::pack::is_folder(&pal) {
                        let chats = store::chats_with(&pal);
                        crate::topics::route(&hemera, &ai.models.everyday, &text, chats.iter().find(|c| c.id == current), &chats)
                    } else {
                        crate::topics::Routed::Stay
                    };
                    let (chat, new) = match routed {
                        crate::topics::Routed::Stay => (None, None),
                        crate::topics::Routed::Main => (Some(crate::topics::main_id(&pal)), None),
                        crate::topics::Routed::Topic(id) => (Some(id), None),
                        crate::topics::Routed::New(title) => (None, Some(title)),
                    };
                    let state = s.state.lock().unwrap();
                    state.show_routed(link, chat.as_deref());
                    state.tell(link, Down::Routed { tag, chat, new });
                });
            }
            // **Only the turn's own device stops it** (round 3 of the review of 2026-12-22): a
            // Stop from another is for a turn of its own that is over -- cut by this one's
            // request, or the same request asked once -- and stopped the other device's answer.
            // Nor a scheduled task's, which no device is shown.
            Up::Stop => {
                // **The same words after a Stop are asked anew** (2027-01-01): what was asked here is over,
                // so that they are not that request heard by both, from another device either
                // ([`State::lately_asked`]) -- it was shown the stopped answer, and nothing was asked.
                if state.lately_asked.as_ref().is_some_and(|l| l.link == link) {
                    state.lately_asked = None;
                }
                // What of its answer waited for another's voice is not said now ([`Held`]).
                if state.held.as_ref().is_some_and(|h| h.link == link) {
                    state.let_held_go(false);
                }
                if state.answering.as_ref().is_some_and(|a| a.link == link && a.task.is_none()) {
                    self.brain.stop();
                    // (A question to the buddy the turn waits on is let go with it: `State::cut`.)
                    state.cut(Some(link));
                } else if state.answering.is_some() {
                    log::info!("pal: a stop from a device whose turn this is not: not taken");
                }
            }
            // A chat deleted on a device: an answer in it stopped and kept nowhere -- stopped
            // with `Up::Stop`, what there was of it was kept, its file written again and the chat
            // back on every device (round 3 of the review of 2026-12-22) -- its file deleted, and
            // not shown again. (A task's chat is its record: a task done in it goes on.)
            Up::Forget { id } => {
                // (An id that is no file's name in the chats' folder is no chat's.)
                if !store::is_name(&id) {
                    log::warn!("pal: a chat to forget whose id, {}, can be no file's name: nothing forgotten", store::named(&id));
                    return;
                }
                log::info!("pal: a chat is forgotten on {}", state.links.get(&link).map(|l| l.name.as_str()).unwrap_or_default());
                // What it was begun with, to know it again by: the answer's chat, its file, or the
                // chat last shown. **Kept where every host of the session reads it** (2026-12-24,
                // `store::forget_conversation`): in this host's memory only, it was taken back whole
                // once this host was started again, or another held the session.
                let begun = state.answering.as_ref().filter(|a| a.chat.id == id).map(|a| a.chat.clone()).or_else(|| Chat::load(&id)).or_else(|| state.chat.clone().filter(|c| c.id == id));
                if let Some(first) = begun.and_then(|c| c.said.first().cloned()) {
                    if let Err(e) = store::forget_conversation(&id, &first) {
                        log::warn!("pal: what the forgotten chat was begun with could not be kept, to know it again by: {e}");
                    }
                }
                if state.held.as_ref().is_some_and(|h| h.chat == id) {
                    state.let_held_go(false);
                }
                if state.answering.as_ref().is_some_and(|a| a.chat.id == id && a.task.is_none()) {
                    self.brain.stop();
                    state.drop_turn(Some(link));
                }
                Chat { id: id.clone(), ..Default::default() }.forget();
                if state.chat.as_ref().is_some_and(|c| c.id == id) {
                    state.chat = None;
                }
                if state.lately_asked.as_ref().is_some_and(|l| l.chat == id) {
                    state.lately_asked = None;
                }
                // **And it goes on every other device at once** (the review of round 3B,
                // 2026-12-23): one that showed it asked in it, and it was back everywhere, whole.
                // Told to those that read it (`link::DEVICE_CAN`); an older one's Ask in it is a
                // conversation of its own (above).
                let others: Vec<u64> = state.links.iter().filter(|(l, of)| **l != link && of.can("forget")).map(|(l, _)| *l).collect();
                for other in others {
                    state.tell(other, Down::Forget { id: id.clone() });
                }
            }
            Up::LetGo => self.brain.let_go(),
            // Its voice has said so much of what it was sent: an answer that waited for it may be
            // said now ([`Held`]).
            Up::Spoken { says } => {
                if let Some(l) = state.links.get_mut(&link) {
                    l.spoken = l.spoken.max(says);
                    l.unsaid.retain(|(n, _)| *n > says);
                }
                state.look_at_held();
            }
            // Whoever carries the link detaches it.
            Up::Bye => {}
            Up::Seen { id } => {
                let _ = store::change_waiting(|all| all.retain(|w| w.id != id));
                state.tell_waiting();
            }
            Up::Services => {
                state.tell(link, Down::Services { shown: crate::mcp::shown() });
                if crate::mcp::stale() {
                    drop(state);
                    self.open_services();
                }
            }
            // The setup is written by the host that holds the session, and a sign-in is this
            // host's own.
            Up::Service(change) => {
                let line = match crate::mcp::change(&change) {
                    Ok(done) => {
                        log::info!("services: changed from a device");
                        done
                    }
                    Err(why) => why,
                };
                state.reply(link, line);
                state.tell_all(&Down::Services { shown: crate::mcp::shown() }, None);
                drop(state);
                self.open_services();
            }
            // Asked of the service on a thread of its own: it may take seconds to say how.
            Up::SignIn { name, redirect } => {
                let s = self.clone();
                let _ = std::thread::Builder::new().name("spatipal-sign-in".into()).spawn(move || {
                    let found = crate::mcp::sign_in_at(&name, &redirect);
                    let state = s.state.lock().unwrap();
                    match found {
                        Ok(url) => {
                            log::info!("services: a sign-in to {name} with the browser is begun");
                            state.tell(link, Down::SignInAt { name, url });
                        }
                        Err(line) => state.reply(link, line),
                    }
                });
            }
            // A device has so much of a thing made here: the next piece, or -- it has all of
            // it -- this machine's own deleted, and the next thing offered.
            Up::Made { name, have } => match crate::make::piece(&name, have) {
                Some((bytes, total)) if have < total => state.tell(link, made_piece(&name, have, total, &bytes)),
                Some(_) => {
                    log::info!("pal: what was made here is on the buddy's device now");
                    crate::make::handed_over(&name);
                    state.offer_made(link);
                }
                None => state.offer_made(link),
            },
            Up::SignedIn { code, state: begun } => {
                let s = self.clone();
                let _ = std::thread::Builder::new().name("spatipal-sign-in".into()).spawn(move || {
                    let line = match crate::mcp::signed_in(&code, &begun) {
                        Ok(done) => {
                            log::info!("services: signed in with the browser");
                            done
                        }
                        Err(why) => why,
                    };
                    {
                        let state = s.state.lock().unwrap();
                        state.reply(link, line);
                        state.tell_all(&Down::Services { shown: crate::mcp::shown() }, None);
                    }
                    s.open_services();
                });
            }
            // The mind writes the memory, and its log: a window's undo is done here.
            Up::Undo { pal, id } => {
                if !crate::pack::is_folder(&pal) {
                    log::warn!("memory: an undo for the pal {}, which can be no folder's name: nothing undone", store::named(&pal));
                    state.reply(link, "There is no pal of that name: nothing was undone.".into());
                    return;
                }
                let line = match crate::memory::Memory::of(&pal).undo(id) {
                    Ok(done) => {
                        log::info!("memory: change {id} undone or made again, from a device");
                        done
                    }
                    Err(why) => why,
                };
                state.reply(link, line);
            }
            Up::Room { id, answer } => {
                if let Some(asked) = state.asked.remove(&id) {
                    let _ = asked.answer.send(answer);
                }
            }
        }
    }

    /// **The router, asked beside the turn `turn`** (`brain::Routing`): where its request `text`
    /// belongs, of the pal `pal`'s chats, the buddy being in `current` (as it was before the
    /// request). Its word goes to [`Service::routed`]; one that cannot be asked is "where it is".
    fn route_beside(&self, turn: u64, gate: Arc<Routing>, text: String, current: Chat, pal: String, ai: spatiand_ai::AiSettings) {
        let s = self.clone();
        let asked = gate.clone();
        let spawned = std::thread::Builder::new().name("spatipal-route".into()).spawn(move || {
            let hemera = spatiand_voice::hemera::Hemera::new(&ai.hemera);
            let chats = store::chats_with(&pal);
            let (chat, new) = match crate::topics::route(&hemera, &ai.models.everyday, &text, Some(&current), &chats) {
                crate::topics::Routed::Stay => (None, None),
                crate::topics::Routed::Main => (Some(crate::topics::main_id(&pal)), None),
                crate::topics::Routed::Topic(id) => (Some(id), None),
                crate::topics::Routed::New(title) => (None, Some(title)),
            };
            s.routed(turn, &asked, chat, new);
        });
        if spawned.is_err() {
            self.routed(turn, &gate, None, None);
        }
    }

    /// The router's word on the turn `turn`: the chat its request goes on in (`chat`, by its id),
    /// or a new topic of the title `new`; neither, where it was asked. **Elsewhere, the turn is
    /// dropped unseen** -- nothing of it was told, said or done -- and its device told where, to
    /// ask it there (`Down::Routed`): the question was never kept in the chat it was asked in, so
    /// nothing of it is left there. Only with its device there to ask it, and only while the
    /// turn still waits for the word: one cut, stopped or forgotten meanwhile is over, and one
    /// that went on by itself (`brain::ROUTER_WAITED`) stays. Staying, its question is kept
    /// ([`State::keep_question`]).
    fn routed(&self, turn: u64, gate: &Arc<Routing>, chat: Option<String>, new: Option<String>) {
        let mut state = self.state.lock().unwrap();
        let Some((link, tag)) = state.answering.as_ref().filter(|a| a.turn == turn && a.routing.as_ref().is_some_and(|r| Arc::ptr_eq(r, gate))).map(|a| (a.link, a.tag)) else {
            gate.stays();
            return;
        };
        let elsewhere = chat.is_some() || new.is_some();
        if elsewhere && state.links.contains_key(&link) && gate.moves() {
            state.answering = None;
            log::info!("pal: the request belongs in {}: its turn is dropped here, unseen, and its device asks it there", if new.is_some() { "a new topic" } else { "another chat" });
            state.show_routed(link, chat.as_deref());
            state.tell(link, Down::Routed { tag, chat, new });
            drop(state);
            self.brain.let_moved_go();
            return;
        }
        gate.stays();
        state.keep_question();
    }

    /// The brain's questions for the room, each sent to the device the turn is for.
    fn ask_the_room(&self, asks: Receiver<(String, Sender<String>)>) {
        for (ask, answer) in asks {
            let mut state = self.state.lock().unwrap();
            // A question to the buddy (`ask_buddy`): asked on the turn's device while it is
            // there, and waiting for them when it is not.
            let question = ask.contains("\"ask_buddy\"").then(|| serde_json::from_str::<serde_json::Value>(&ask).ok()).flatten().filter(|a| a["do"] == "ask_buddy").map(|a| {
                store::Waiting {
                    task: state.answering.as_ref().and_then(|a| a.task.as_ref()).map(|(id, _)| *id),
                    kind: "question".into(),
                    chat: state.answering.as_ref().map(|a| a.chat.id.clone()).unwrap_or_default(),
                    text: a["with"]["question"].as_str().unwrap_or_default().to_string(),
                    choices: a["with"]["choices"].as_array().map(|c| c.iter().filter_map(|c| c.as_str().map(str::to_string)).collect()).unwrap_or_default(),
                    free: a["with"]["free"].as_bool().unwrap_or(true),
                    ..Default::default()
                }
            });
            // A file (`crate::files`), with no device to do it on: the host's own, done here.
            if state.turn_link().is_none() && ask.contains("\"file\"") {
                if let Some(asked) = serde_json::from_str::<serde_json::Value>(&ask).ok().filter(|a| a["do"] == "file") {
                    drop(state);
                    let _ = answer.send(crate::files::here(&asked["with"]).to_string());
                    continue;
                }
            }
            // A picture, a video or an object to make (`crate::make`), with no device to make
            // it on: made here, and kept until the buddy is in the room.
            if state.turn_link().is_none() && ask.contains("\"make\"") {
                if let Some(asked) = serde_json::from_str::<serde_json::Value>(&ask).ok().filter(|a| a["do"] == "make") {
                    let (settings, ai) = match state.last.clone() {
                        Some((settings, ai, _, _)) => (settings, ai),
                        None => (store::Settings::read().0, spatiand_ai::AiSettings::load(&store::shared())),
                    };
                    drop(state);
                    let _ = answer.send(self.make_here(&asked["with"], &settings, &ai).to_string());
                    continue;
                }
            }
            match state.turn_link() {
                Some(link) => {
                    state.last_asked += 1;
                    let id = state.last_asked;
                    // A question to the buddy is said aloud there: it waits with what else of the
                    // turn is heard while another device still speaks ([`Held`]).
                    let aloud = question.is_some();
                    state.asked.insert(id, Asked { link, answer, question, at: Instant::now() });
                    if aloud {
                        state.tell_voice(link, Down::Room { id, ask });
                    } else {
                        state.tell(link, Down::Room { id, ask });
                    }
                }
                None if question.is_some() => {
                    let _ = answer.send(wait_with(question.unwrap_or_default()).to_string());
                    // A device that is there, though the turn is not its own, is shown it.
                    state.tell_waiting();
                }
                // A task that needs the room, with nobody in it: it is put off until somebody is.
                None if state.answering.as_ref().is_some_and(|a| a.task.is_some()) => {
                    if let Some(a) = state.answering.as_mut() {
                        a.needs_room = true;
                    }
                    let _ = answer.send(json!({"error": "nobody is in the room, and this needs the room. Stop here and do no more: this task is done again, from its start, when the buddy is next in the room"}).to_string());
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
            // (A voice waited for longer than its saying could last is waited for no more.)
            state.look_at_held();
            let Some(a) = state.answering.as_mut().filter(|a| a.turn == turn) else { continue };
            let tag = a.tag;
            if let Told::Held(_) = &told {
                let (shown, pal) = (a.link, a.pal.clone());
                state.held_at = state.links.get(&shown).map(|l| (l.name.clone(), pal));
            }
            let Some(a) = state.answering.as_mut() else { continue };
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
                Told::Trouble(why) => {
                    // A task that could not be done is tried again in a while.
                    if let Some(a) = state.answering.take_if(|a| a.task.is_some()) {
                        // **What it had done by then is in its chat** (2026-12-27): tried again, it did
                        // all of it a second time -- a letter sent twice.
                        if !a.did.is_empty() {
                            State::keep_task(a.chat, Said { role: "assistant".into(), text: a.text, did: a.did, at: store::now(), ..Default::default() });
                        }
                        if let Some((id, title)) = &a.task {
                            state.task_failed(*id, title, why);
                        }
                        drop(state);
                        self.look.ring();
                        continue;
                    }
                    let link = state.turn_link();
                    state.cut(None);
                    if let Some(link) = link {
                        state.tell_voice(link, Down::Told { tag, told });
                    }
                    continue;
                }
                Told::Done(said) => {
                    let link = state.turn_link();
                    if let Some(a) = state.answering.take() {
                        match a.task {
                            Some((id, title)) => {
                                State::keep_task(a.chat.clone(), said.clone());
                                // (A question of a run before that nobody has answered is not this one's.)
                                let asked = store::waiting().iter().any(|w| w.task == Some(id) && w.kind == "question" && w.at >= a.began);
                                if let Err(why) = store::task_ran(id, store::now(), &said.text, a.needs_room, asked, state.clock.zone()) {
                                    log::warn!("pal: task {id}: {why}");
                                }
                                log::info!("pal: task {id} {}", if a.needs_room { "waits for the buddy to be in the room" } else if asked { "left the buddy a question" } else { "is done" });
                                // What it found: said now to the buddy if they are here, else
                                // kept for when they come -- of a task that repeats, the last.
                                let report = said.text.trim();
                                if !a.needs_room && !asked && !report.is_empty() {
                                    let line = format!("{title}: {report}");
                                    match state.present() {
                                        Some(to) => state.tell_voice(to, Down::Notice { line }),
                                        None => {
                                            let _ = store::change_waiting(|all| all.retain(|w| !(w.kind == "report" && w.task == Some(id))));
                                            let _ = store::wait_for_buddy(store::Waiting { kind: "report".into(), chat: a.chat.id.clone(), text: line, task: Some(id), ..Default::default() });
                                        }
                                    }
                                }
                            }
                            None => state.keep(a.chat, said.clone()),
                        }
                    }
                    if let Some(link) = link {
                        state.tell_voice(link, Down::Told { tag, told });
                    }
                    drop(state);
                    // A turn may have set or cancelled a reminder.
                    self.look.ring();
                    continue;
                }
            }
            // A task's words are its report, said when it is done.
            if a.task.is_some() {
                continue;
            }
            if let Some(link) = state.turn_link() {
                state.tell(link, Down::Told { tag, told });
            }
        }
    }

    /// Do a scheduled task: a turn of the mind's own, in the task's own chat. With a device in the
    /// room it is done there as any turn is; with none, nothing of the room is looked at, and what
    /// needs the room puts the task off until somebody is in it.
    ///
    /// **As the pal it was set with** (2026-12-27: it was done as the pal last talked with, told what
    /// another had been told, in the first one's chat and with its history): with the settings the
    /// buddy last asked that pal with, if it was the last, else as they are kept (`pack::as_kept`). A
    /// task that does not say whose it is -- an older end wrote the list anew -- is the pal's in whose
    /// chat it was done before; and never done yet, it is done as before, by the pal last talked with.
    fn do_task(&self, task: store::Reminder) {
        let last = self.state.lock().unwrap().last.clone();
        let whose = task.pal.clone().or_else(|| Chat::load(&Chat::of_task(task.id)).map(|c| c.pal));
        let whose = whose.or_else(|| last.is_none().then(crate::pack::chosen_here));
        let kept = match (whose, last) {
            (None, Some(last)) => Ok(Some(last)),
            (Some(pal), Some(last)) if last.0.pal.trim() == pal.trim() => Ok(Some(last)),
            (pal, _) => crate::pack::as_kept(&pal.unwrap_or_default()).map(|kept| kept.map(|(settings, ai)| (settings, ai, None, String::new()))),
        };
        let (settings, ai, appearance, looks) = match kept {
            Ok(Some(kept)) => kept,
            // (Its files half here, by the settings' link: looked at again as below.)
            Err(why) => {
                self.state.lock().unwrap().task_failed(task.id, &task.text, &format!("its pal could not be read: {why}"));
                return;
            }
            // Its pal is gone: nobody else's to do, and said.
            Ok(None) => {
                log::warn!("pal: task {} is due, and its pal is no more: not done", task.id);
                let why = "not done: the pal it was set with is not installed any more. Set it again with another, or cancel it.";
                let mut state = self.state.lock().unwrap();
                if let Err(e) = store::task_ran(task.id, store::now(), why, false, false, state.clock.zone()) {
                    log::warn!("pal: task {}: {e}", task.id);
                }
                state.give(format!("{}: {why}", task.text));
                return;
            }
        };
        let mut state = self.state.lock().unwrap();
        if state.answering.is_some() {
            // (Asked meanwhile: the task waits for that to end.)
            store::task_let_go(task.id);
            return;
        }
        // With no model to ask it is not done, and not marked done: it stays taken, and is
        // looked at again when that is old.
        if ai.hemera.trim().is_empty() {
            state.task_failed(task.id, &task.text, "hemera's address is not set in the settings");
            return;
        }
        let present = state.present();
        let mut chat = Chat::to_do_task(task.id, &settings.pal, format!("Task: {}", task.text));
        // (Tried again after it could not be done -- hemera out of reach, every quarter of an hour --,
        // what it was to do is there already, with no answer: written each time, it pushed the record
        // of what it had done out of the chat.)
        if chat.said.last().is_some_and(|s| s.role == "user" && s.text == task.task) {
            chat.said.pop();
        }
        // What it did the times before, the last few: a task that repeats knows its last run.
        let history: Vec<Said> = chat.said.iter().rev().take(8).rev().cloned().collect();
        // One begun before and broken off -- hemera gone, or the buddy asked something -- with a part of
        // it done: the last thing in its chat is that, since it was last done.
        let part = chat.said.last().is_some_and(|s| s.role == "assistant" && !s.did.is_empty() && s.at > task.last_run && s.at >= store::due_where(&task, state.clock.zone()));
        let broken = if part { " It was begun a while ago and broke off: what was done of it then is the last thing before this message. What was changed, set or sent then is done: do not do that again, only what is left." } else { "" };
        let often = if task.repeat.is_empty() { String::new() } else { format!(", which you do {}", task.repeat) };
        let where_ = if present.is_some() { "The buddy is in the room now." } else { "The buddy is not in the room now: nothing of the room can be seen or worked, so do not try." };
        let text = format!(
            "[A scheduled task{often}: it is time for it. The buddy set it up earlier; they did not just ask. {where_} Do it now with your tools, then say in a sentence or two what you did or found: that is the report they are given. If you cannot go on without their decision, ask_buddy.{broken}]\n{}",
            task.task
        );
        // Its chat is the record of what it did, kept short: what it was to do, as it was set,
        // and what it reported. The note above is for this turn only.
        chat.said.push(Said { role: "user".into(), text: task.task.clone(), at: store::now(), ..Default::default() });
        if chat.said.len() > 40 {
            let old = chat.said.len() - 40;
            chat.said.drain(..old);
        }
        chat.updated = store::now();
        if let Err(e) = chat.save() {
            log::warn!("the task's chat could not be kept: {e}");
        }
        log::info!("pal: task {} is due: doing it{}", task.id, if present.is_some() { "" } else { " with nobody in the room" });
        let settings_pal = settings.pal.clone();
        store::set_private(crate::pack::is_private(&settings_pal));
        let turn = Turn { number: 0, chat: chat.id.clone(), text, history, look: false, settings, ai, appearance, looks, ended: None, may_agree: false, unattended: present.is_none(), own: false, route: None };
        match self.brain.ask(turn) {
            Some(turn) => {
                state.answering = Some(Answering {
                    turn,
                    link: present.unwrap_or(0),
                    tag: (1 << 50) + store::now(),
                    pal: settings_pal,
                    chat,
                    text: String::new(),
                    thinking: String::new(),
                    did: Vec::new(),
                    model: String::new(),
                    handed_over: false,
                    task: Some((task.id, task.text.clone())),
                    began: store::now(),
                    needs_room: false,
                    routing: None,
                    unsaved: false,
                });
                // Done quietly: the device in the room does what it asks of the room, and is
                // shown nothing of it until its report -- the buddy's conversation stays theirs.
            }
            None => store::task_let_go(task.id),
        }
    }

    /// Say the reminders that are due, to the device the buddy is at: while this host holds the
    /// session and a device is attached -- with none, they wait for one, as they wait on a
    /// device for the room. Woken when something may have changed (a device came, a turn ended,
    /// the folder changed) and when the next is due, by the wall clock (`crate::bell`: a host that
    /// slept says a reminder as it wakes); nothing is looked at in between.
    ///
    /// **And what waits for a device's voice is looked at again when that voice is waited for no
    /// longer** ([`State::voice_due`]): woken as something begins to wait, it sleeps until then, once.
    fn remind(&self, looks: Bell) {
        let look = self.look.clone();
        // The folder is there to be watched: on a host that has kept nothing yet it was not,
        // and what another machine then put in it went unseen.
        let _ = std::fs::create_dir_all(store::folder());
        // By the watch that the settings' sync has of the shared folder, in which it is: of what is in this one
        // itself, not in the chats' folder below it.
        let _heard = spatiand_sync::on_change(&store::shared(), move |what| {
            // (Anything but one file: it may have been of these.)
            if !matches!(what, spatiand_sync::Change::Of(path) if path.parent() != Some(std::path::Path::new("assistant"))) {
                look.ring();
            }
        });
        let mut next: Option<u64> = None;
        loop {
            let due_at = next.and_then(|due| std::time::UNIX_EPOCH.checked_add(Duration::from_secs(due)));
            let voice_due = self.state.lock().unwrap().voice_due().map(|at| SystemTime::now() + at.saturating_duration_since(Instant::now()));
            let looked = match looks.wait([due_at, voice_due].into_iter().flatten().min()) {
                Ok(looked) => looked,
                Err(why) => {
                    log::error!("reminders: they can no longer be waited for, and none is said until this is started again: {why}");
                    return;
                }
            };
            // A voice waited for longer than its saying could last is waited for no more.
            self.state.lock().unwrap().look_at_held();
            // (Woken by that bound alone: nothing of the reminders is due.)
            if !looked && next.is_none_or(|due| store::now() < due) {
                continue;
            }
            let now = store::now();
            // (Due by the buddy's clock: a reminder by the day at its hour where they are,
            // `store::due_where`.)
            let (present, zone) = {
                let state = self.state.lock().unwrap();
                if !state.holder {
                    next = None;
                    continue;
                }
                // (There once its settings are: `Service::settings_to_come`.)
                (state.present().is_some_and(|at| state.links.get(&at).is_some_and(|l| !l.settling)), state.clock.zone())
            };
            // **A task that is due is done here**, with or without a device: one at a time,
            // and not over an answer being given -- nor kept from its time by a question to the
            // buddy that nobody answers: let go once it has waited long enough, and looked at
            // again when it will have (`State::let_unanswered_go`). Its turn then ends, which
            // looks again, and the task is done.
            let (free, question_keeps) = {
                let mut state = self.state.lock().unwrap();
                match state.answering.is_some() {
                    true if store::task_due(now, present, zone) => (false, state.let_unanswered_go(Instant::now())),
                    busy => (!busy, None),
                }
            };
            let question_keeps = question_keeps.map(|at| now + at.saturating_duration_since(Instant::now()).as_secs() + 1);
            let name = self.state.lock().unwrap().name.clone();
            // The reminders' file is read and written several times from here to what is said, and where the
            // settings are on a slow disk (a share) that is what makes a reminder late: said, so that a late one
            // names its cause.
            let files_from = Instant::now();
            match free.then(|| store::claim_task(now, &name, present, zone)).transpose() {
                Ok(Some(Some(task))) => self.do_task(task),
                Ok(_) => {}
                Err(why) => log::warn!("tasks: {why}"),
            }
            // A task put off (one that could not be done, or another host's) is looked at again
            // when its claim is old. (Old already and not taken above, it waits for what is told: somebody
            // in the room, the end of the turn -- its own, if that is what takes so long. Its time to
            // look again was past, and it was looked at without a pause, 2026-12-27.)
            let later = store::reminders().iter().filter(|r| !r.done && !r.task.is_empty() && store::due_where(r, zone) <= now && !r.claimed_by.is_empty()).map(store::taken_until).filter(|at| *at > now).min();
            if !present {
                // With nobody to say a reminder to, only the tasks are waited for by the clock.
                let coming = store::reminders().iter().filter(|r| !r.done && !r.task.is_empty()).map(|r| store::due_where(r, zone)).filter(|due| *due > now).min();
                next = [coming, later, question_keeps].into_iter().flatten().min();
                continue;
            }
            let due = match store::take_due(now, zone) {
                Ok((due, then)) => {
                    next = [then, later, question_keeps].into_iter().flatten().min();
                    due
                }
                Err(why) => {
                    log::warn!("reminders: {why}");
                    next = None;
                    continue;
                }
            };
            if files_from.elapsed() >= Duration::from_secs(1) {
                log::warn!("reminders: the file took {} ms to read and write", files_from.elapsed().as_millis());
            }
            if due.is_empty() {
                continue;
            }
            // A reminder said opens the conversation, and "ok thanks" after it is not a yes to
            // whatever was waiting for one.
            self.brain.let_go();
            // (Marked said by now: with the device gone in this moment they are kept for the buddy.)
            let mut state = self.state.lock().unwrap();
            for line in due {
                state.give(line);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brain::testing::{stand_in, stand_in_replies, Reply};
    use crate::store::Settings;
    use spatiand_ai::AiSettings;

    /// What a sentence may stall in the bound of a device's voice, in a test that shortens it
    /// ([`a_sentence_stalls`]); 0, as it is.
    pub(super) static STALLS_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    /// The bound shortened while it is held (a test holds the [`Rig`] meanwhile: one at a time).
    struct ShortStalls;

    impl ShortStalls {
        fn to(long: Duration) -> ShortStalls {
            STALLS_MS.store(long.as_millis() as u64, std::sync::atomic::Ordering::Relaxed);
            ShortStalls
        }
    }

    impl Drop for ShortStalls {
        fn drop(&mut self) {
            STALLS_MS.store(0, std::sync::atomic::Ordering::Relaxed);
        }
    }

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
            // (Nor the chats of a test's tasks: a new reminder's number is after theirs, and a test
            // gives its own numbers.)
            for e in std::fs::read_dir(store::folder().join("chats")).into_iter().flatten().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("task-")) {
                let _ = std::fs::remove_file(e.path());
            }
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
        /// What it told the host its voice has said (`Up::Spoken`).
        said: std::cell::Cell<u64>,
    }

    impl Device {
        fn attach(service: &Service, name: &str) -> Device {
            Device::attach_with(service, name, true)
        }

        /// (It says all the device of this build says it can, but its voice's end, which a stand-in
        /// never tells -- [`Device::attach_telling`] does: waited for, it would hold every other
        /// stand-in's voice as long as its saying could last, `Link::saying`.)
        fn attach_with(service: &Service, name: &str, glasses: bool) -> Device {
            Device::attach_can(service, name, glasses, crate::link::DEVICE_CAN.iter().filter(|c| **c != "spoken").map(|c| c.to_string()).collect())
        }

        /// A device that tells the host when its voice has said what it was sent (`Up::Spoken`):
        /// as each of this build does.
        fn attach_telling(service: &Service, name: &str) -> Device {
            Device::attach_can(service, name, true, crate::link::DEVICE_CAN.iter().map(|c| c.to_string()).collect())
        }

        fn attach_can(service: &Service, name: &str, glasses: bool, can: Vec<String>) -> Device {
            let (tx, got) = channel();
            let link = service.attach(move |d| {
                let _ = tx.send(d);
            });
            service.heard(link, Up::Hello { name: name.into(), glasses, can, utc_offset: None });
            Device { service: service.clone(), link, got, said: Default::default() }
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

    /// [`ask`], for the host to sort into the chat it belongs in (`Ask::route`).
    fn ask_routed(tag: u64, chat: &Chat, text: &str, server: &str) -> Up {
        let Up::Ask(mut asked) = ask(tag, chat, text, server) else { unreachable!() };
        asked.route = true;
        Up::Ask(asked)
    }

    impl Device {
        /// A device of a build before what each end can do was said (`link::DEVICE_CAN`): its hello
        /// as such a build wrote it.
        fn attach_older(service: &Service, name: &str) -> Device {
            let (tx, got) = channel();
            let link = service.attach(move |d| {
                let _ = tx.send(d);
            });
            let hello: Up = serde_json::from_str(&format!("{{\"Hello\":{{\"name\":\"{name}\",\"glasses\":true}}}}")).unwrap();
            service.heard(link, hello);
            Device { service: service.clone(), link, got, said: Default::default() }
        }

        /// What it is sent until `want` picks one, and when that came.
        fn until_at<T>(&self, want: impl Fn(&Down) -> Option<T>) -> (T, Instant) {
            self.until(|d| want(d).map(|found| (found, Instant::now())))
        }

        /// Whether anything of a turn -- what it says, its voice, its tone, its answer -- comes
        /// within `long`; what else comes is passed over (and the room answered).
        fn told_within(&self, long: Duration) -> Option<Down> {
            let until = Instant::now() + long;
            loop {
                let left = until.saturating_duration_since(Instant::now());
                match self.got.recv_timeout(left) {
                    Ok(d @ (Down::Told { .. } | Down::Say { .. } | Down::Thinking { .. } | Down::Generating { .. } | Down::Answering { .. } | Down::Routed { .. })) => return Some(d),
                    Ok(Down::Room { id, .. }) => self.service.heard(self.link, Up::Room { id, answer: "{}".into() }),
                    Ok(_) => {}
                    Err(_) => return None,
                }
            }
        }
    }

    /// The router's request (`crate::topics`), as a stand-in is sent it: its words for the model.
    fn router_asked(body: &str) -> Option<String> {
        let asked: serde_json::Value = serde_json::from_str(body).ok()?;
        let system = asked["messages"][0]["content"].as_str()?;
        system.starts_with("You sort what the buddy asks").then(|| asked["messages"][1]["content"].as_str().unwrap_or_default().to_string())
    }

    /// The router's word, as hemera answers a request that is not streamed.
    fn router_says(pause: u64, word: &str) -> Reply {
        Reply::Whole(pause, json!({"choices": [{"message": {"role": "assistant", "content": word}}]}))
    }

    /// The words of the last message of a request a stand-in is sent.
    fn last_said(body: &str) -> String {
        let asked: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
        let last = asked["messages"].as_array().and_then(|m| m.last()).cloned().unwrap_or_default();
        last["content"].as_str().unwrap_or_default().to_string()
    }

    fn words(text: &str) -> serde_json::Value {
        json!({"choices": [{"delta": {"content": text}}]})
    }

    /// A topic of the pal's, kept: the buddy began it with `asked`.
    fn topic(title: &str, asked: &str) -> Chat {
        let chat = Chat { title: title.into(), said: vec![Said { role: "user".into(), text: asked.into(), at: store::now(), ..Default::default() }, Said { role: "assistant".into(), text: "Gladly.".into(), at: store::now(), ..Default::default() }], ..Chat::new() };
        chat.save().unwrap();
        chat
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
    fn what_nobody_asked_for_goes_where_the_buddy_is() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let at = || service.state.lock().unwrap().present();
        // A phone with no glasses, its assistant on, and then the Deck with glasses on.
        let phone = Device::attach_with(&service, "phone", false);
        assert_eq!(at(), Some(phone.link), "nobody else is there");
        let deck = Device::attach_with(&service, "deck", true);
        assert_eq!(at(), Some(deck.link), "that is where the glasses are");
        // A Mac's desktop comes, with none: it takes nothing by coming.
        let mac = Device::attach_with(&service, "mac", false);
        assert_eq!(at(), Some(deck.link));
        // The buddy says or does something there: it is where they are, glasses or not.
        service.heard(mac.link, Up::Here { glasses: false, utc_offset: None });
        assert_eq!(at(), Some(mac.link));
        // Glasses put on where there were none, or on where the buddy is not: they are there.
        service.heard(phone.link, Up::Here { glasses: true, utc_offset: None });
        assert_eq!(at(), Some(phone.link));
        // And off again: that is no sign of the buddy there. The Deck has them on still.
        service.heard(phone.link, Up::Here { glasses: false, utc_offset: None });
        assert_eq!(at(), Some(deck.link));
        // Off where the buddy was not: nothing changes.
        service.heard(mac.link, Up::Here { glasses: false, utc_offset: None });
        service.heard(deck.link, Up::Here { glasses: false, utc_offset: None });
        assert_eq!(at(), Some(mac.link));
        // The last pair off, where the buddy was: nobody has any, and they are taken to be there.
        service.heard(deck.link, Up::Here { glasses: true, utc_offset: None });
        service.heard(deck.link, Up::Here { glasses: false, utc_offset: None });
        assert_eq!(at(), Some(deck.link));
        // Gone, and one with glasses on is there: one that comes with none is not where they are.
        service.heard(phone.link, Up::Here { glasses: true, utc_offset: None });
        service.heard(mac.link, Up::Here { glasses: false, utc_offset: None });
        service.detach(mac.link);
        let tablet = Device::attach_with(&service, "tablet", false);
        assert_eq!(at(), Some(phone.link));
        drop(tablet);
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
    fn a_turn_cut_by_the_next_request_lets_go_of_its_question_to_the_buddy() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let server = crate::brain::testing::stand_in_events(|body| {
            if body.contains("plan my evening") && !body.contains("never mind") && !body.contains("tool_call_id") {
                let call = json!({"index": 0, "id": "q1", "function": {"name": "ask_buddy", "arguments": "{\"choices\": [\"A film\", \"Music\"], \"question\": \"A film or music?\"}"}});
                vec![(0, json!({"choices": [{"delta": {"tool_calls": [call]}}]}))]
            } else {
                vec![(0, json!({"choices": [{"delta": {"content": "Fine."}}]}))]
            }
        });
        let deck = Device::attach(&service, "deck");
        let chat = Chat::new();
        service.heard(deck.link, ask(1, &chat, "plan my evening", &server));
        // The question is asked on the device, and not answered there.
        let id = deck.until(|d| match d {
            Down::Room { id, ask } if ask.contains("ask_buddy") => Some(*id),
            _ => None,
        });
        assert!(service.state.lock().unwrap().asked.get(&id).is_some_and(|asked| asked.question.is_some()));
        // Something else asked over it: the turn ends, and its question with it -- not left
        // waiting for an answer that would go to a turn that is no more.
        service.heard(deck.link, ask(2, &chat, "never mind, what time is it?", &server));
        assert!(!service.state.lock().unwrap().asked.contains_key(&id), "the cut turn's question still waits");
        assert_eq!(deck.done(), "Fine.");
        // A late answer to it is nobody's.
        service.heard(deck.link, Up::Room { id, answer: json!({"answer": "Music"}).to_string() });
    }

    #[test]
    fn a_question_nobody_answers_is_let_go_when_a_task_is_due_and_the_task_is_done() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let _ = store::change_waiting(|all| all.clear());
        let bodies = Arc::new(Mutex::new(Vec::<String>::new()));
        let noted = bodies.clone();
        let server = crate::brain::testing::stand_in_events(move |body| {
            noted.lock().unwrap().push(body.to_string());
            let words = |w: &str| vec![(0, json!({"choices": [{"delta": {"content": w}}]}))];
            if body.contains("A scheduled task") {
                words("Two new letters.")
            } else if body.contains("The buddy has not answered") {
                words("I will go on when you answer.")
            } else if body.contains("plan my evening") {
                let call = json!({"index": 0, "id": "q1", "function": {"name": "ask_buddy", "arguments": "{\"choices\": [\"A film\", \"Music\"], \"question\": \"A film or music?\"}"}});
                vec![(0, json!({"choices": [{"delta": {"tool_calls": [call]}}]}))]
            } else {
                words("Fine.")
            }
        });
        let deck = Device::attach(&service, "deck");
        let chat = Chat::new();
        service.heard(deck.link, ask(1, &chat, "plan my evening", &server));
        let id = deck.until(|d| match d {
            Down::Room { id, ask } if ask.contains("ask_buddy") => Some(*id),
            _ => None,
        });
        // Nobody answers it. A task is due a while later: it waits while the question is young...
        let task = store::Reminder { id: 5, text: "post".into(), task: "Look for new letters.".into(), due: store::now(), ..Default::default() };
        service.state.lock().unwrap().asked.get_mut(&id).unwrap().at = Instant::now() - Duration::from_secs(30);
        store::change_reminders(|all| all.push(task.clone())).unwrap();
        service.look.ring();
        std::thread::sleep(Duration::from_millis(600));
        assert!(service.state.lock().unwrap().asked.contains_key(&id), "a question of half a minute let go");
        assert!(store::reminders().iter().all(|r| r.claimed_by.is_empty()), "the task was begun over the turn");
        // ...and once it has waited two minutes, the question is let go as not answered: the
        // turn ends by itself, and the task is done.
        service.state.lock().unwrap().asked.get_mut(&id).unwrap().at = Instant::now() - QUESTION_KEEPS - Duration::from_secs(1);
        service.look.ring();
        assert_eq!(deck.done(), "I will go on when you answer.");
        assert!(!service.state.lock().unwrap().asked.contains_key(&id));
        assert!(bodies.lock().unwrap().iter().any(|b| b.contains(crate::tools::NOT_ANSWERED)));
        let line = deck.until(|d| match d {
            Down::Notice { line } => Some(line.clone()),
            _ => None,
        });
        assert_eq!(line, "post: Two new letters.");
        let _ = store::change_waiting(|all| all.clear());
    }

    #[test]
    fn only_a_question_that_has_waited_long_enough_is_let_go_and_the_next_one_is_said() {
        let mut state = State::default();
        let now = Instant::now();
        let (young_tx, young) = channel();
        let (old_tx, old) = channel();
        let (room_tx, room) = channel();
        let question = || Some(store::Waiting { kind: "question".into(), text: "A film or music?".into(), ..Default::default() });
        state.asked.insert(1, Asked { link: 1, answer: young_tx, question: question(), at: now - Duration::from_secs(20) });
        state.asked.insert(2, Asked { link: 1, answer: old_tx, question: question(), at: now - QUESTION_KEEPS - Duration::from_secs(5) });
        // A room's ask is never a question to let go, however old.
        state.asked.insert(3, Asked { link: 1, answer: room_tx, question: None, at: now - QUESTION_KEEPS * 2 });
        let later = state.let_unanswered_go(now);
        assert_eq!(later, Some(now - Duration::from_secs(20) + QUESTION_KEEPS));
        assert_eq!(old.try_recv().ok().as_deref(), Some("{\"unanswered\":true}"));
        assert!(young.try_recv().is_err() && room.try_recv().is_err());
        assert_eq!(state.asked.keys().copied().collect::<std::collections::BTreeSet<u64>>(), std::collections::BTreeSet::from([1, 3]));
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
        store::change_reminders(|all| all.push(store::Reminder { id: 1, text: "stretch".into(), due: store::now() + 1, ..Default::default() })).unwrap();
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
        // The holder gone, the other holds it and says the next one. (Gone in fact: two that
        // hold it each say what is due to their own device, whichever looks first.)
        holder.set_holder(false);
        other.set_holder(true);
        assert!(at_other.until(|d| matches!(d, Down::Holder { holder: true }).then_some(true)));
        store::change_reminders(|all| all.push(store::Reminder { id: 2, text: "drink".into(), due: store::now(), ..Default::default() })).unwrap();
        let line = at_other.until(|d| match d {
            Down::Notice { line } => Some(line.clone()),
            _ => None,
        });
        assert_eq!(line, "Reminder: drink");
        // It lives on after the test: it is not to take a later test's reminders and tasks.
        other.set_holder(false);
    }
    #[test]
    fn a_task_is_done_quietly_by_the_host_and_its_report_said_or_kept() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let _ = store::change_waiting(|all| all.clear());
        let server = stand_in(|body| if body.contains("A scheduled task") { vec![(0, "Two new letters.".into())] } else { vec![(0, "Hello.".into())] });
        let deck = Device::attach(&service, "deck");
        let chat = Chat::new();
        service.heard(deck.link, ask(1, &chat, "hello", &server));
        assert_eq!(deck.done(), "Hello.");
        let task = |id: u64, repeat: &str| store::Reminder { id, text: "post".into(), task: "Look for new letters.".into(), due: store::now(), repeat: repeat.into(), ..Default::default() };
        store::change_reminders(|all| all.push(task(3, "daily"))).unwrap();
        // The device there is told its report, and nothing else of it: the buddy's conversation
        // is not changed for the task's, and its words do not come as an answer's.
        let line = deck.until(|d| match d {
            Down::Notice { line } => Some(line.clone()),
            Down::Chat(c) if c.is_task() => panic!("the task's chat was shown as the conversation"),
            Down::Answering { .. } | Down::Told { .. } => panic!("the task was shown as an answer"),
            _ => None,
        });
        assert_eq!(line, "post: Two new letters.");
        // Its chat is the record: what it was to do, as it was set, and what it reported.
        let kept = Chat::load(&Chat::of_task(3)).expect("the task's chat");
        assert_eq!(kept.said.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(), ["Look for new letters.", "Two new letters."]);
        let again = store::reminders().into_iter().find(|r| r.id == 3).unwrap();
        assert!(!again.done && again.due > store::now() + 80_000 && again.last_report == "Two new letters." && again.claimed_by.is_empty(), "{again:?}");
        assert!(store::waiting().is_empty());
        // With nobody there it is done all the same, and its report kept for them; one that
        // does not repeat is then done for good.
        service.detach(deck.link);
        store::change_reminders(|all| all.push(task(4, ""))).unwrap();
        let began = Instant::now();
        while store::waiting().is_empty() && began.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(50));
        }
        let waits: Vec<_> = store::waiting().into_iter().map(|w| (w.kind, w.text, w.task)).collect();
        assert_eq!(waits, [("report".to_string(), "post: Two new letters.".to_string(), Some(4))], "{:?}", store::reminders());
        assert!(store::reminders().into_iter().find(|r| r.id == 4).unwrap().done);
        // The device that comes is given it.
        let back = Device::attach(&service, "deck");
        let items = back.until(|d| match d {
            Down::Waiting { items } => Some(items.len()),
            _ => None,
        });
        assert_eq!(items, 1);
        let _ = store::change_waiting(|all| all.clear());
    }
    #[test]
    fn a_device_undoes_a_change_to_the_pals_memory_through_the_host() {
        let rig = Rig::start("host");
        let pal = format!("made-up-{}", std::process::id());
        let memory = crate::memory::Memory::of(&pal);
        let _ = std::fs::remove_dir_all(memory.folder());
        let kept = memory.write("desk", "where they work", "By the window.").unwrap();
        let deck = Device::attach(&rig.service, "deck");
        // (A line for the window, `Down::Reply`, since round 3 of the review of 2026-12-22: it
        // was a reminder, said aloud.)
        let notice = |deck: &Device| {
            deck.until(|d| match d {
                Down::Reply { line } => Some(line.clone()),
                _ => None,
            })
        };
        rig.service.heard(deck.link, Up::Undo { pal: pal.clone(), id: kept.id });
        assert_eq!(notice(&deck), "Undone: wrote \u{201c}desk\u{201d}");
        assert!(memory.list().is_empty());
        // Pressed again it is made again; one that is not in the log is said so.
        rig.service.heard(deck.link, Up::Undo { pal: pal.clone(), id: kept.id });
        assert_eq!(notice(&deck), "Done again: wrote \u{201c}desk\u{201d}");
        assert_eq!(memory.read("desk").as_deref(), Some("By the window.\n"));
        rig.service.heard(deck.link, Up::Undo { pal: pal.clone(), id: 99 });
        assert!(notice(&deck).contains("no longer in the log"));
        let _ = std::fs::remove_dir_all(memory.folder());
    }

    /// **A routed request is told nothing until its router has answered, and stays where it was
    /// asked when the router says so** (`brain::Routing`; round 3 of the review of 2026-12-22): its
    /// question is in no file and on no other device until then; then it is kept, shown, answered.
    #[test]
    fn a_routed_request_waits_for_its_router_unseen_and_stays_where_it_was_asked() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let answered_at = Arc::new(Mutex::new(None::<Instant>));
        let at = answered_at.clone();
        let (server, heard) = stand_in_replies(move |body| match router_asked(body) {
            // In a chat of its own, with nothing listed that fits: where it is.
            Some(_) => {
                *at.lock().unwrap() = Some(Instant::now() + Duration::from_millis(700));
                router_says(700, "main")
            }
            None => Reply::Events(vec![(0, words("Ten past nine."))]),
        });
        let deck = Device::attach(&service, "deck");
        let mac = Device::attach(&service, "mac");
        let chat = Chat::new();
        service.heard(deck.link, ask_routed(1, &chat, "what time is it now please", &server));
        // Its request goes to the model at once; nothing of it is told, kept or shown meanwhile.
        let began = Instant::now();
        while !heard.lock().unwrap().iter().any(|h| router_asked(&h.body).is_none()) {
            assert!(began.elapsed() < Duration::from_secs(10), "the model was not asked");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(Chat::load(&chat.id).is_none(), "the question was kept before the router answered");
        let (told, when) = deck.until_at(|d| match d {
            Down::Told { tag: 1, told } => Some(told.clone()),
            Down::Say { .. } | Down::Thinking { .. } | Down::Generating { .. } => Some(Told::Doing("the voice".into())),
            _ => None,
        });
        let router = answered_at.lock().unwrap().expect("the router was asked");
        assert!(when >= router, "{told:?} came {:?} before the router answered", router - when);
        assert_eq!(deck.done(), "Ten past nine.");
        let (shown, when) = mac.until_at(|d| match d {
            Down::Chat(c) if c.id == chat.id => Some(c.said.len()),
            _ => None,
        });
        assert!(when >= router && shown >= 1, "the other device was shown the question before the router answered");
        let kept = Chat::load(&chat.id).expect("kept once it stayed");
        assert_eq!(kept.said.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(), ["what time is it now please", "Ten past nine."]);
    }

    /// How long the stand-in waits between the pieces of the answer that is let go, milliseconds:
    /// the time its asker has to close the connection after the first.
    const LET_GO_IN: u64 = 400;

    /// **A routed request that belongs in another chat leaves no trace** where it was asked: nothing
    /// of its turn is told, its question is kept nowhere and shown on no other device, its request
    /// to the model is let go at its first piece, and its device is told where it belongs -- to ask
    /// it there, as it does, without being sorted again.
    #[test]
    fn a_routed_request_that_belongs_in_a_topic_is_dropped_unseen_and_asked_there() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let kyoto = topic("Trip to Kyoto", "plan my trip to Kyoto in April");
        let (server, heard) = stand_in_replies(move |body| match router_asked(body) {
            // The topic's number, as the list in the request has it.
            Some(asked) => {
                let n = asked.lines().find(|l| l.contains("Trip to Kyoto")).and_then(|l| l.split('.').next()).unwrap_or("main").to_string();
                router_says(300, &n)
            }
            None if last_said(body).contains("which temple") && !body.contains("Gladly.") => {
                Reply::Events(std::iter::once((900, words("Kiyomizu-dera"))).chain((0..10).map(|_| (LET_GO_IN, words(" first.")))).collect())
            }
            None => Reply::Events(vec![(0, words("Kiyomizu-dera first."))]),
        });
        let deck = Device::attach(&service, "deck");
        let mac = Device::attach(&service, "mac");
        let everyday = Chat { id: crate::topics::main_id(""), title: crate::topics::MAIN_TITLE.into(), ..Chat::new() };
        service.heard(deck.link, ask_routed(1, &everyday, "which temple should I see first there", &server));
        let routed = deck.told_within(Duration::from_secs(5));
        assert!(matches!(&routed, Some(Down::Routed { tag: 1, chat: Some(id), new: None }) if *id == kyoto.id), "{routed:?}");
        // Nothing of it was kept, nor shown elsewhere; its request was let go at its first piece.
        assert!(deck.told_within(Duration::from_millis(1500)).is_none());
        assert!(Chat::load(&everyday.id).is_none_or(|c| !c.said.iter().any(|s| s.text.contains("which temple"))));
        assert!(!mac.got.try_iter().any(|d| matches!(&d, Down::Chat(c) if c.id == everyday.id)), "the other device was shown the question");
        // The stand-in looks whether it was let go before each further piece: by then the asker has
        // had `LET_GO_IN` to do so, and the look is waited for, not hoped to be past (on a machine
        // busy with builds 100 ms was not always enough, and the second piece was written too).
        let asked = (0..100)
            .find_map(|_| {
                let found = heard.lock().unwrap().iter().find(|h| router_asked(&h.body).is_none() && h.body.contains("which temple")).cloned();
                found.filter(|h| h.closed_at.is_some() || h.done).or_else(|| {
                    std::thread::sleep(Duration::from_millis(50));
                    None
                })
            })
            .expect("the request was neither let go nor read to its end in five seconds");
        assert_eq!(asked.closed_at, Some(1), "{asked:?}");
        // Asked again in the topic, it is answered there.
        service.heard(deck.link, ask(2, &kyoto, "which temple should I see first there", &server));
        assert_eq!(deck.done(), "Kiyomizu-dera first.");
        let kept = Chat::load(&kyoto.id).unwrap();
        assert_eq!(kept.said.iter().map(|s| s.text.as_str()).collect::<Vec<_>>()[2..], ["which temple should I see first there", "Kiyomizu-dera first."]);
        // An older device's way, the router asked before the request (`Up::Route`), still answered.
        service.heard(deck.link, Up::Route { tag: 9, text: "and the hotel near the temple".into(), current: everyday.id.clone(), pal: String::new(), ai: AiSettings { hemera: server.clone(), ..Default::default() } });
        let routed = deck.until(|d| match d {
            Down::Routed { tag: 9, chat, .. } => Some(chat.clone()),
            _ => None,
        });
        assert_eq!(routed, Some(kyoto.id.clone()));
    }

    /// **A request moved to a topic is shown its device the topic first, as the host has it** (the
    /// review of round 3B, 2026-12-23): a device whose list had no such topic yet went to the
    /// everyday chat instead. Shown it whole, the device has it, and asks there with all of it;
    /// and what that costs is one copy of the chat on the link.
    #[test]
    fn a_request_moved_to_a_topic_shows_its_device_the_topic_first() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let kyoto = topic("Trip to Kyoto", "plan my trip to Kyoto in April");
        let (server, _) = stand_in_replies(move |body| match router_asked(body) {
            Some(asked) => {
                let n = asked.lines().find(|l| l.contains("Trip to Kyoto")).and_then(|l| l.split('.').next()).unwrap_or("main").to_string();
                router_says(100, &n)
            }
            None => Reply::Events(vec![(900, words("Kiyomizu-dera first."))]),
        });
        let deck = Device::attach(&service, "deck");
        let everyday = Chat { id: crate::topics::main_id(""), title: crate::topics::MAIN_TITLE.into(), ..Chat::new() };
        service.heard(deck.link, ask_routed(1, &everyday, "which temple should I see first there", &server));
        let shown = std::cell::RefCell::new(None);
        let routed = deck.until(|d| match d {
            Down::Chat(c) if c.id == kyoto.id => {
                *shown.borrow_mut() = Some((**c).clone());
                None
            }
            Down::Routed { tag: 1, chat, .. } => Some(chat.clone()),
            _ => None,
        });
        assert_eq!(routed.as_ref(), Some(&kyoto.id));
        assert_eq!(shown.into_inner().map(|c| c.said), Some(kyoto.said.clone()), "the topic was not shown whole before the move");
        // What one copy of a long chat costs on the link: 400 things said of 200 letters each.
        let long = Chat { said: (0..400).map(|i| Said { role: if i % 2 == 0 { "user" } else { "assistant" }.into(), text: "x".repeat(200), at: store::now(), ..Default::default() }).collect(), ..Chat::new() };
        let bytes = serde_json::to_string(&Down::Chat(Box::new(long))).unwrap().len();
        assert!((100_000..130_000).contains(&bytes), "{bytes}");
    }

    /// A routed request that begins a subject of its own: a new topic, by its title.
    #[test]
    fn a_routed_request_that_begins_a_new_subject_goes_to_a_new_topic() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let (server, _) = stand_in_replies(|body| match router_asked(body) {
            Some(_) => router_says(100, "new: Garden plan"),
            None => Reply::Events(vec![(400, words("Tomatoes first."))]),
        });
        let deck = Device::attach(&service, "deck");
        let everyday = Chat { id: crate::topics::main_id(""), title: crate::topics::MAIN_TITLE.into(), ..Chat::new() };
        service.heard(deck.link, ask_routed(1, &everyday, "help me plan my vegetable garden", &server));
        let routed = deck.told_within(Duration::from_secs(5));
        assert!(matches!(&routed, Some(Down::Routed { tag: 1, chat: None, new: Some(title) }) if title == "Garden plan"), "{routed:?}");
    }

    /// **A router that is slow does not keep the request** (round 3 of the review of 2026-12-22):
    /// its four seconds over, the request stays where it was asked and is answered then.
    ///
    /// **By what happens, not by the clock** (2026-12-24): the router answers only when the test
    /// lets it, after the answer -- so an answer at all is one that did not wait for it (a turn
    /// that waited would be silent past `until`'s ten seconds) -- and nothing is told before its
    /// time is over. It was "answered within 6 s", and loaded machines answered in 6.1 to 9.4 s.
    /// Timed (2026-12-24, at loads of 9 to 22): the turn goes on 4.02 to 4.09 s after it was
    /// asked, when the router's own request gives up (`topics`, 4 s), never at its answer; one of
    /// those failures, 6.1 s, was before the stand-in's answer at 7 s could have come at all.
    #[test]
    fn a_slow_router_leaves_the_request_where_it_was_asked_on_time() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let (release, held) = std::sync::mpsc::channel::<()>();
        let held = Mutex::new(held);
        let (server, heard) = stand_in_replies(move |body| match router_asked(body) {
            Some(_) => {
                let _ = held.lock().unwrap().recv_timeout(Duration::from_secs(60));
                router_says(0, "new: Never heard")
            }
            None => Reply::Events(vec![(0, words("Ten past nine."))]),
        });
        let deck = Device::attach(&service, "deck");
        let chat = Chat::new();
        let began = Instant::now();
        service.heard(deck.link, ask_routed(1, &chat, "what time is it now please", &server));
        assert!(deck.told_within(Duration::from_millis(3500)).is_none(), "told before the router's time was over");
        assert_eq!(deck.done(), "Ten past nine.");
        let took = began.elapsed();
        let router = heard.lock().unwrap().iter().find(|h| router_asked(&h.body).is_some()).map(|h| h.done);
        assert_eq!(router, Some(false), "the router was not asked, or had answered before the turn was done ({took:?})");
        let _ = release.send(());
        assert_eq!(Chat::load(&chat.id).unwrap().said.len(), 2);
    }

    /// **Two devices that hear the name at once** (round 3 of the review of 2026-12-22): the same
    /// words from the second a moment after are asked once, and that device is told its turn is
    /// over and shown the chat; a request from another device that cuts a turn tells that turn's
    /// device it is over; and a Stop from a device whose turn it is not stops nothing.
    #[test]
    fn two_devices_one_session_a_request_heard_by_both_is_asked_once_and_a_cut_turn_is_released() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        // (By the last words asked: the system's text and the tools are words too.)
        let (server, heard) = stand_in_replies(|body| match last_said(body) {
            said if said.contains("something else") => Reply::Events(vec![(0, words("Something else, then."))]),
            _ => Reply::Events(vec![(0, words("One. ")), (500, words("Two. ")), (500, words("Three."))]),
        });
        let deck = Device::attach(&service, "deck");
        let mac = Device::attach(&service, "mac");
        let chat = Chat::new();
        service.heard(deck.link, ask(1, &chat, "What is the capital of France?", &server));
        deck.until(|d| matches!(d, Down::Told { tag: 1, told: Told::Text(_) }).then_some(()));
        // The Mac heard it too: the same words, asked once.
        service.heard(mac.link, ask(5, &Chat::new(), "what is the capital of France", &server));
        let released = mac.until(|d| match d {
            Down::Told { tag: 5, told: Told::Done(said) } => Some(said.text.clone()),
            Down::Told { tag: 5, .. } => panic!("the same request was answered twice"),
            _ => None,
        });
        assert_eq!(released, "");
        let shown = mac.until(|d| match d {
            Down::Chat(c) => Some(c.id.clone()),
            _ => None,
        });
        assert_eq!(shown, chat.id);
        // Its Stop is for no turn of this host's: the Deck's goes on, whole.
        service.heard(mac.link, Up::Stop);
        assert_eq!(deck.done(), "One. Two. Three.");
        // (What the model is, asked once of the server, is no request to it.)
        assert_eq!(heard.lock().unwrap().iter().filter(|h| h.body.contains("\"messages\"")).count(), 1, "the model was asked more than once");
        // Something else from the Mac, over a turn of the Deck's: the Deck is told its turn is over,
        // after the chat that keeps what there was of it.
        service.heard(deck.link, ask(2, &Chat::load(&chat.id).unwrap(), "count again please", &server));
        deck.until(|d| matches!(d, Down::Told { tag: 2, told: Told::Text(_) }).then_some(()));
        service.heard(mac.link, ask(6, &Chat::load(&chat.id).unwrap(), "something else", &server));
        let shown = std::cell::Cell::new(false);
        let released = deck.until(|d| match d {
            Down::Chat(c) if c.said.iter().any(|s| s.text == "count again please") => {
                shown.set(true);
                None
            }
            Down::Told { tag: 2, told: Told::Done(said) } => Some(said.text.clone()),
            _ => None,
        });
        assert!(shown.get(), "told its turn was over before it was shown the chat that keeps its question");
        assert_eq!(released, "");
        assert_eq!(mac.done(), "Something else, then.");
    }

    /// **A deleted chat stays deleted** (round 3 of the review of 2026-12-22): forgotten on a device
    /// while it is answered in, its answer is stopped and kept nowhere, its file goes and does not
    /// come back, and a device that comes is not shown it -- nor one whose file is gone otherwise.
    #[test]
    fn a_forgotten_chat_stays_gone() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let (server, _) = stand_in_replies(|_| Reply::Events(vec![(0, words("Once ")), (800, words("upon ")), (800, words("a time."))]));
        let deck = Device::attach(&service, "deck");
        let chat = Chat::new();
        service.heard(deck.link, ask(1, &chat, "tell me a story", &server));
        deck.until(|d| matches!(d, Down::Told { tag: 1, told: Told::Text(_) }).then_some(()));
        assert!(Chat::load(&chat.id).is_some());
        service.heard(deck.link, Up::Forget { id: chat.id.clone() });
        assert!(Chat::load(&chat.id).is_none(), "its file is still there");
        std::thread::sleep(Duration::from_millis(2500));
        assert!(Chat::load(&chat.id).is_none(), "its file came back");
        assert!(!deck.got.try_iter().any(|d| matches!(&d, Down::Chat(c) if c.id == chat.id)), "shown again");
        let mac = Device::attach(&service, "mac");
        std::thread::sleep(Duration::from_millis(300));
        assert!(!mac.got.try_iter().any(|d| matches!(&d, Down::Chat(c) if c.id == chat.id)), "shown to a device that came");
        // One answered, its file then deleted by another machine (the folder is synchronised).
        let (quick, _) = stand_in_replies(|_| Reply::Events(vec![(0, words("Done."))]));
        let other = Chat::new();
        service.heard(mac.link, ask(2, &other, "do it", &quick));
        assert_eq!(mac.done(), "Done.");
        other.forget();
        let phone = Device::attach(&service, "phone");
        std::thread::sleep(Duration::from_millis(300));
        assert!(!phone.got.try_iter().any(|d| matches!(&d, Down::Chat(c) if c.id == other.id)), "a chat whose file is gone was shown");
    }

    /// What a change made in the settings did is a line for the window (`Down::Reply`) on a device
    /// that reads it, and a reminder on an older one (`Down::Notice`), as before.
    #[test]
    fn a_settings_change_is_answered_with_a_line_and_an_older_device_with_a_notice() {
        let rig = Rig::start("host");
        let pal = format!("made-up-reply-{}", std::process::id());
        let memory = crate::memory::Memory::of(&pal);
        let _ = std::fs::remove_dir_all(memory.folder());
        let kept = memory.write("desk", "where they work", "By the window.").unwrap();
        let deck = Device::attach(&rig.service, "deck");
        let old = Device::attach_older(&rig.service, "old");
        // Welcomed as ever: told it holds the session.
        assert!(old.until(|d| match d {
            Down::Welcome { holder, .. } => Some(*holder),
            _ => None,
        }));
        rig.service.heard(deck.link, Up::Undo { pal: pal.clone(), id: kept.id });
        let line = deck.until(|d| match d {
            Down::Reply { line } => Some(line.clone()),
            Down::Notice { line } => panic!("a reminder: {line}"),
            _ => None,
        });
        assert_eq!(line, "Undone: wrote \u{201c}desk\u{201d}");
        rig.service.heard(old.link, Up::Undo { pal: pal.clone(), id: kept.id });
        let line = old.until(|d| match d {
            Down::Notice { line } => Some(line.clone()),
            Down::Reply { .. } => panic!("a line an older device does not read"),
            _ => None,
        });
        assert_eq!(line, "Done again: wrote \u{201c}desk\u{201d}");
        let _ = std::fs::remove_dir_all(memory.folder());
    }

    impl Device {
        /// What reaches its voice, in order -- hushed, its tone or its waiting for the model
        /// switched, a sentence to say -- until `end` picks a message, which is the last ("end").
        fn voice_until(&self, end: impl Fn(&Down) -> bool) -> Vec<String> {
            let heard = std::cell::RefCell::new(Vec::new());
            self.until(|d| {
                match d {
                    Down::Hush => heard.borrow_mut().push("hush".to_string()),
                    Down::Thinking { on } => heard.borrow_mut().push(format!("thinking {on}")),
                    Down::Generating { on } => heard.borrow_mut().push(format!("generating {on}")),
                    Down::Say { text } => heard.borrow_mut().push(format!("say {text}")),
                    _ => {}
                }
                end(d).then_some(())
            });
            let mut heard = heard.into_inner();
            heard.push("end".into());
            heard
        }

        /// Whether it is hushed within `long`; what else comes is passed over (and the room
        /// answered).
        fn hushed_within(&self, long: Duration) -> bool {
            let until = Instant::now() + long;
            loop {
                match self.got.recv_timeout(until.saturating_duration_since(Instant::now())) {
                    Ok(Down::Hush) => return true,
                    Ok(Down::Room { id, .. }) => self.service.heard(self.link, Up::Room { id, answer: "{}".into() }),
                    Ok(_) => {}
                    Err(_) => return false,
                }
            }
        }
    }

    /// [`ask`], as one of the window's own turns (`Ask::own`): not the buddy's words.
    fn ask_own(tag: u64, chat: &Chat, text: &str, server: &str) -> Up {
        let Up::Ask(mut asked) = ask(tag, chat, text, server) else { unreachable!() };
        asked.own = true;
        Up::Ask(asked)
    }

    /// A story of many sentences, a piece every 200 ms: what a device is still saying when
    /// another asks; what is asked about seven times eight is answered at once.
    fn storyteller() -> String {
        stand_in_replies(|body| match last_said(body) {
            said if said.contains("seven times eight") => Reply::Events(vec![(0, words("Fifty-six."))]),
            said if said.contains("short story") => Reply::Events(vec![(0, words("Once upon a time. The end."))]),
            _ => Reply::Events(std::iter::once((0, words("Once upon a time there was a pal. It walked far. "))).chain((0..30).map(|_| (200, words("It went on. ")))).collect()),
        })
        .0
    }

    /// Whether what reached a device's voice ends what it was saying of a turn cut elsewhere --
    /// its voice hushed, its tone and its waiting for the model ended -- before the turn's end.
    fn quieted(heard: &[String]) -> bool {
        let end = heard.iter().position(|h| h == "end").unwrap_or(heard.len());
        ["hush", "thinking false", "generating false"].iter().all(|w| heard[..end].iter().any(|h| h == w))
    }

    /// **A device whose answer another device's request cuts stops speaking** (the review of round
    /// 3B, 2026-12-23: a phone whose story the desk's request cut spoke 15 more sentences of it,
    /// 40 s, over the desk's answer; a tone still on would have played on). A host tells a turn's
    /// voice only to the turn's device: told that its turn was over, the phone was never told to be
    /// quiet. Now its voice is hushed and its tone and its waiting for the model end -- as a Stop
    /// pressed there ends them -- before it is told its turn is over.
    #[test]
    fn a_device_whose_answer_another_devices_request_cuts_stops_speaking() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let server = storyteller();
        let phone = Device::attach(&service, "phone");
        let desk = Device::attach(&service, "desk");
        service.heard(phone.link, ask(1, &Chat::new(), "tell me a long story please", &server));
        phone.until(|d| matches!(d, Down::Say { .. }).then_some(()));
        service.heard(desk.link, ask(2, &Chat::new(), "what is seven times eight", &server));
        let heard = phone.voice_until(|d| matches!(d, Down::Told { tag: 1, told: Told::Done(said) } if said.text.is_empty()));
        assert!(quieted(&heard), "{heard:?}");
        assert_eq!(desk.done(), "Fifty-six.");
        assert!(!phone.got.try_iter().any(|d| matches!(d, Down::Say { .. })), "more of the story was sent to the phone");
    }

    /// **The buddy's words at one device end what another is still saying of an answer that is
    /// whole** (the same run: the phone went on with its story while the desk said its answer --
    /// the two voices heard at once) -- **of a device that does not tell its voice's end**
    /// (`link::DEVICE_CAN`), which is not waited for. One that does says it to its end, and the
    /// desk's answer waits for it (2026-12-24, the test after the next).
    #[test]
    fn a_device_still_saying_a_whole_answer_is_hushed_when_the_buddy_asks_at_another() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let server = storyteller();
        let phone = Device::attach(&service, "phone");
        let desk = Device::attach(&service, "desk");
        service.heard(phone.link, ask(1, &Chat::new(), "tell me a short story please", &server));
        assert_eq!(phone.done(), "Once upon a time. The end.");
        service.heard(desk.link, ask(2, &Chat::new(), "what is seven times eight", &server));
        assert!(phone.hushed_within(Duration::from_secs(3)), "the phone was not hushed");
        assert_eq!(desk.done(), "Fifty-six.");
    }

    /// **An older device is hushed only when its own answer is cut** (`link::DEVICE_CAN`): hushed
    /// while it said nothing, such a one lost what it was hearing, and took what was said near it
    /// for eight seconds without its name (2026-12-23).
    #[test]
    fn an_older_device_is_hushed_only_when_its_own_answer_is_cut() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let server = storyteller();
        let older = Device::attach_older(&service, "older");
        let phone = Device::attach(&service, "phone");
        let desk = Device::attach(&service, "desk");
        service.heard(desk.link, ask(1, &Chat::new(), "what is seven times eight", &server));
        assert_eq!(desk.done(), "Fifty-six.");
        assert!(phone.hushed_within(Duration::from_secs(3)), "the phone, which says it can, was not hushed");
        assert!(!older.hushed_within(Duration::from_millis(500)), "the older device was hushed, saying nothing");
        service.heard(older.link, ask(2, &Chat::new(), "tell me a long story please", &server));
        older.until(|d| matches!(d, Down::Say { .. }).then_some(()));
        service.heard(desk.link, ask(3, &Chat::new(), "and once more, seven times eight", &server));
        let heard = older.voice_until(|d| matches!(d, Down::Told { tag: 2, told: Told::Done(said) } if said.text.is_empty()));
        assert!(quieted(&heard), "{heard:?}");
    }

    /// **The same words heard by both hush nothing of the answer to them**: the device answering is
    /// answering what the other asked too.
    #[test]
    fn the_same_words_heard_by_both_hush_nothing_of_the_answer_to_them() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let (server, _) = stand_in_replies(|_| Reply::Events(vec![(0, words("Paris. ")), (600, words("Since long ago."))]));
        let deck = Device::attach(&service, "deck");
        let mac = Device::attach(&service, "mac");
        service.heard(deck.link, ask(1, &Chat::new(), "What is the capital of France?", &server));
        deck.until(|d| matches!(d, Down::Told { tag: 1, told: Told::Text(_) }).then_some(()));
        service.heard(mac.link, ask(5, &Chat::new(), "what is the capital of France", &server));
        let heard = deck.voice_until(|d| matches!(d, Down::Told { tag: 1, told: Told::Done(_) }));
        assert!(!heard.iter().any(|h| h == "hush") && heard.iter().any(|h| h == "say Since long ago."), "{heard:?}");
    }

    /// **The same words asked elsewhere after a Stop are a request of their own** (2027-01-01): within five
    /// seconds of the first they were taken for it, heard by both, and nothing was asked.
    #[test]
    fn the_same_words_on_another_device_after_a_stop_are_asked_anew() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let (server, _) = stand_in_replies(|_| Reply::Events(vec![(0, words("Paris. ")), (600, words("Since long ago."))]));
        let deck = Device::attach(&service, "deck");
        let mac = Device::attach(&service, "mac");
        service.heard(deck.link, ask(1, &Chat::new(), "What is the capital of France?", &server));
        deck.until(|d| matches!(d, Down::Told { tag: 1, told: Told::Text(_) }).then_some(()));
        // (A stop from a device whose turn it is not stops nothing, and the words are still heard by both.)
        service.heard(mac.link, Up::Stop);
        assert!(service.state.lock().unwrap().lately_asked.is_some());
        service.heard(deck.link, Up::Stop);
        service.heard(mac.link, ask(5, &Chat::new(), "what is the capital of France", &server));
        assert_eq!(mac.done(), "Paris. Since long ago.");
    }

    /// **A turn of the window's own hushes only the answer it cuts**: not the buddy's words, it
    /// leaves another device saying the rest of an answer that is whole -- the buddy may be
    /// listening to it. (Over it, of a device that does not tell its voice's end; one that does is
    /// waited for, 2026-12-24.)
    #[test]
    fn a_turn_of_the_windows_own_hushes_only_the_answer_it_cuts() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let server = storyteller();
        let phone = Device::attach(&service, "phone");
        let desk = Device::attach(&service, "desk");
        let ready = "(The picture you began is ready: /made-up/bay.png. Look at it.)";
        service.heard(phone.link, ask(1, &Chat::new(), "tell me a long story please", &server));
        phone.until(|d| matches!(d, Down::Say { .. }).then_some(()));
        service.heard(desk.link, ask_own(2, &Chat::new(), ready, &server));
        let heard = phone.voice_until(|d| matches!(d, Down::Told { tag: 1, told: Told::Done(said) } if said.text.is_empty()));
        assert!(quieted(&heard), "{heard:?}");
        desk.done();
        // Whole on the phone, its voice still going: a turn of the desk's own leaves it.
        service.heard(phone.link, ask(3, &Chat::new(), "tell me a short story please", &server));
        assert_eq!(phone.done(), "Once upon a time. The end.");
        service.heard(desk.link, ask_own(4, &Chat::new(), ready, &server));
        assert!(!phone.hushed_within(Duration::from_millis(1500)), "a turn of the desk's own hushed the phone");
        desk.done();
    }

    impl Device {
        /// Whether anything reaches its voice to be said within `long`; what else comes is passed
        /// over (and the room answered).
        fn says_within(&self, long: Duration) -> bool {
            let until = Instant::now() + long;
            loop {
                match self.got.recv_timeout(until.saturating_duration_since(Instant::now())) {
                    Ok(Down::Say { .. }) => return true,
                    Ok(Down::Room { id, .. }) => self.service.heard(self.link, Up::Room { id, answer: "{}".into() }),
                    Ok(_) => {}
                    Err(_) => return false,
                }
            }
        }

        /// Its voice has said what reached it in `heard` ([`Device::voice_until`]) and all before:
        /// told to the host as a device tells it (`Up::Spoken`).
        fn spoke(&self, heard: &[String]) {
            self.said.set(self.said.get() + heard.iter().filter(|h| h.starts_with("say ")).count() as u64);
            self.service.heard(self.link, Up::Spoken { says: self.said.get() });
        }
    }

    /// **One voice at a time** (the owner, 2026-12-24, of two voices heard at once: "Keep the one
    /// that's still saying until finish. Then let the one device asking take the control."): the
    /// phone still says a story that is whole on the host when the buddy asks at the desk. The
    /// phone is not hushed; the desk's request is taken and answered, its words shown, and what of
    /// it is heard -- its voice, and the turn's end that lets the voice go -- waits until the phone
    /// tells that its voice has said what it was sent (`Up::Spoken`). Then the desk says it, and the
    /// phone is hushed, its conversation over: the buddy is at the desk.
    #[test]
    fn a_device_still_saying_a_whole_answer_says_it_to_its_end_and_the_asking_device_waits() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let server = storyteller();
        let phone = Device::attach_telling(&service, "phone");
        let desk = Device::attach_telling(&service, "desk");
        service.heard(phone.link, ask(1, &Chat::new(), "tell me a short story please", &server));
        let story = phone.voice_until(|d| matches!(d, Down::Told { tag: 1, told: Told::Done(_) }));
        assert!(story.iter().any(|h| h.starts_with("say ")), "{story:?}");
        service.heard(desk.link, ask(2, &Chat::new(), "what is seven times eight", &server));
        // Answered, and shown as it is written; nothing of it heard while the phone speaks.
        desk.until(|d| matches!(d, Down::Told { tag: 2, told: Told::Text(_) }).then_some(()));
        let meanwhile: Vec<Down> = std::iter::from_fn(|| desk.got.recv_timeout(Duration::from_millis(1500)).ok()).collect();
        assert!(
            !meanwhile.iter().any(|d| matches!(d, Down::Say { .. } | Down::Thinking { on: true } | Down::Told { told: Told::Done(_), .. })),
            "the desk spoke over the phone, or its turn ended: {meanwhile:?}"
        );
        assert!(!phone.hushed_within(Duration::from_millis(200)), "the phone was hushed mid-story");
        // Its voice done: the desk's answer is said, and the phone's conversation is over.
        phone.spoke(&story);
        let heard = desk.voice_until(|d| matches!(d, Down::Told { tag: 2, told: Told::Done(said) } if said.text == "Fifty-six."));
        assert!(heard.iter().any(|h| h == "say Fifty-six."), "{heard:?}");
        assert!(phone.hushed_within(Duration::from_secs(2)), "the phone's conversation was not ended");
    }

    /// **The same for a turn of the window's own** (a picture it began is ready: 12-23's two voices
    /// heard): not the buddy's words, it waits for the phone's voice all the same -- and leaves the
    /// phone's conversation as it is.
    #[test]
    fn a_turn_of_the_windows_own_waits_for_a_device_still_saying() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let server = storyteller();
        let phone = Device::attach_telling(&service, "phone");
        let desk = Device::attach_telling(&service, "desk");
        service.heard(phone.link, ask(1, &Chat::new(), "tell me a short story please", &server));
        let story = phone.voice_until(|d| matches!(d, Down::Told { tag: 1, told: Told::Done(_) }));
        let ready = "(The picture you began is ready: /made-up/bay.png. Look at it.)";
        service.heard(desk.link, ask_own(2, &Chat::new(), ready, &server));
        assert!(!desk.says_within(Duration::from_millis(1500)), "the desk spoke over the phone");
        phone.spoke(&story);
        let heard = desk.voice_until(|d| matches!(d, Down::Told { tag: 2, told: Told::Done(_) }));
        assert!(heard.iter().any(|h| h.starts_with("say ")), "{heard:?}");
        assert!(!phone.hushed_within(Duration::from_millis(500)), "a turn of the desk's own hushed the phone");
    }

    /// **A question the host asks aloud waits too** (`ask_buddy`, shown and said on the device): the
    /// desk's turn asks the buddy while the phone still says its story; the question reaches the
    /// desk once the phone is done -- the turn waits on it meanwhile, as it waits on the buddy.
    #[test]
    fn a_question_to_the_buddy_waits_for_a_device_still_saying() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let stories = storyteller();
        let server = crate::brain::testing::stand_in_events(move |body| {
            if body.contains("plan my evening") && !body.contains("tool_call_id") {
                let call = json!({"index": 0, "id": "q1", "function": {"name": "ask_buddy", "arguments": "{\"choices\": [\"A film\", \"Music\"], \"question\": \"A film or music?\"}"}});
                vec![(0, json!({"choices": [{"delta": {"tool_calls": [call]}}]}))]
            } else {
                vec![(0, json!({"choices": [{"delta": {"content": "Fine."}}]}))]
            }
        });
        let phone = Device::attach_telling(&service, "phone");
        let desk = Device::attach_telling(&service, "desk");
        service.heard(phone.link, ask(1, &Chat::new(), "tell me a short story please", &stories));
        let story = phone.voice_until(|d| matches!(d, Down::Told { tag: 1, told: Told::Done(_) }));
        service.heard(desk.link, ask(2, &Chat::new(), "plan my evening", &server));
        let until = Instant::now() + Duration::from_millis(2500);
        while let Ok(d) = desk.got.recv_timeout(until.saturating_duration_since(Instant::now())) {
            match d {
                Down::Room { ask, .. } if ask.contains("ask_buddy") => panic!("the question was asked over the phone's voice"),
                Down::Room { id, .. } => service.heard(desk.link, Up::Room { id, answer: "{}".into() }),
                _ => {}
            }
        }
        phone.spoke(&story);
        let id = desk.until(|d| match d {
            Down::Room { id, ask } if ask.contains("ask_buddy") => Some(*id),
            _ => None,
        });
        service.heard(desk.link, Up::Room { id, answer: json!({"answer": "Music"}).to_string() });
        assert_eq!(desk.done(), "Fine.");
    }

    /// **Each device that reads it is told whether another is saying something** (`Down::Elsewhere`):
    /// its own voice -- the "Yes?" to its name -- waits while another speaks. Told as that changes:
    /// the phone given its story to say, and done with it; an older device is told nothing.
    #[test]
    fn a_device_is_told_whether_another_is_saying_something() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let server = storyteller();
        let phone = Device::attach_telling(&service, "phone");
        let desk = Device::attach_telling(&service, "desk");
        let older = Device::attach_older(&service, "older");
        let elsewhere = |d: &Device| d.until(|d| match d {
            Down::Elsewhere { saying } => Some(*saying),
            _ => None,
        });
        service.heard(phone.link, ask(1, &Chat::new(), "tell me a short story please", &server));
        let story = phone.voice_until(|d| matches!(d, Down::Told { tag: 1, told: Told::Done(_) }));
        assert!(elsewhere(&desk));
        assert!(!phone.got.try_iter().any(|d| matches!(d, Down::Elsewhere { .. })), "the phone was told of its own voice");
        phone.spoke(&story);
        assert!(!elsewhere(&desk));
        assert!(!older.got.try_iter().any(|d| matches!(d, Down::Elsewhere { .. })), "an older device was told");
    }

    /// **What ends the wait besides the end of the saying**: the phone going away; the desk's own
    /// Stop, which ends its turn unsaid; the buddy asking anew at the phone, which takes the
    /// control there -- the desk's answer is shown, not said. And a device that does not tell its
    /// voice's end is not waited for at all: hushed, as before (`link::DEVICE_CAN`).
    #[test]
    fn a_wait_for_another_devices_voice_ends_with_its_link_a_stop_or_a_new_request() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let server = storyteller();
        let desk = Device::attach_telling(&service, "desk");
        let story_said = |phone: &Device, tag: u64| {
            service.heard(phone.link, ask(tag, &Chat::new(), "tell me a short story please", &server));
            phone.voice_until(|d| matches!(d, Down::Told { told: Told::Done(_), .. }))
        };
        let desk_asks = |tag: u64| {
            service.heard(desk.link, ask(tag, &Chat::new(), "what is seven times eight", &server));
            desk.until(|d| matches!(d, Down::Told { tag: t, told: Told::Text(_) } if *t == tag).then_some(()));
        };
        let desk_heard = |tag: u64| desk.voice_until(|d| matches!(d, Down::Told { tag: t, told: Told::Done(_) } if *t == tag));
        // Its link gone.
        let phone = Device::attach_telling(&service, "phone");
        story_said(&phone, 1);
        desk_asks(2);
        assert!(!desk.says_within(Duration::from_millis(800)), "the desk spoke over the phone");
        service.detach(phone.link);
        let heard = desk_heard(2);
        assert!(heard.iter().any(|h| h == "say Fifty-six."), "{heard:?}");
        desk.spoke(&heard);
        // The desk's Stop: nothing of its answer said, then or once the phone is done. (Its turn's
        // end is told if it had come; a turn stopped on its own device is not told it is over.)
        let phone = Device::attach_telling(&service, "phone");
        let story = story_said(&phone, 3);
        desk_asks(4);
        service.heard(desk.link, Up::Stop);
        assert!(!desk.says_within(Duration::from_millis(500)), "a stopped answer was said");
        phone.spoke(&story);
        assert!(!desk.says_within(Duration::from_millis(500)), "a stopped answer was said once the phone was done");
        // Asked anew at the phone: the desk's answer ends unsaid, the phone's is said at once.
        let story = story_said(&phone, 5);
        desk_asks(6);
        // (Other words than the desk's: the same a moment after are the same request, asked once.)
        service.heard(phone.link, ask(7, &Chat::new(), "and another short story please", &server));
        let heard = desk_heard(6);
        assert!(!heard.iter().any(|h| h.starts_with("say ")), "{heard:?}");
        let heard = phone.voice_until(|d| matches!(d, Down::Told { tag: 7, told: Told::Done(_) }));
        assert!(heard.iter().any(|h| h.starts_with("say ")), "{heard:?}");
        phone.spoke(&story);
        phone.spoke(&heard);
        // One that does not tell its voice's end: not waited for, hushed as before.
        let older = Device::attach_with(&service, "older", true);
        service.heard(older.link, ask(8, &Chat::new(), "tell me a short story please", &server));
        older.done();
        service.heard(desk.link, ask(9, &Chat::new(), "what is seven times eight", &server));
        let heard = desk_heard(9);
        assert!(heard.iter().any(|h| h == "say Fifty-six."), "{heard:?}");
        assert!(older.hushed_within(Duration::from_secs(2)), "the older device was not hushed");
    }

    /// How long a reminder or a report that is due at once is waited for. Each file it goes by is put
    /// on the disk before the next step (`store::write`), and the tests' folder is on a share, where one
    /// such write has taken 6 s while others wrote there (2027-01-01): a bound of 4 s failed by that.
    const ON_THE_SHARE: Duration = Duration::from_secs(30);

    impl Device {
        /// The reminder or report it is told within `long` (`Down::Notice`); what else comes is passed
        /// over (and the room answered).
        fn notice_within(&self, long: Duration) -> Option<String> {
            let until = Instant::now() + long;
            loop {
                match self.got.recv_timeout(until.saturating_duration_since(Instant::now())) {
                    Ok(Down::Notice { line }) => return Some(line),
                    Ok(Down::Room { id, .. }) => self.service.heard(self.link, Up::Room { id, answer: "{}".into() }),
                    Ok(_) => {}
                    Err(_) => return None,
                }
            }
        }
    }

    /// **A reminder said at a device that is not the one waiting waits too** (the review of the one
    /// voice, 2026-12-24): the phone still says its story, the buddy is at the desk -- a reminder due
    /// was said there at once, over the phone's voice. Now it waits for the phone's voice as an
    /// answer does, and is said once that is done. One for the phone itself goes to its own voice,
    /// after what it says.
    #[test]
    fn a_reminder_at_another_device_waits_for_a_device_still_saying() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let server = storyteller();
        let phone = Device::attach_telling(&service, "phone");
        let desk = Device::attach_telling(&service, "desk");
        service.heard(phone.link, ask(1, &Chat::new(), "tell me a short story please", &server));
        let story = phone.voice_until(|d| matches!(d, Down::Told { tag: 1, told: Told::Done(_) }));
        service.heard(desk.link, Up::Here { glasses: true, utc_offset: None });
        store::change_reminders(|all| all.push(store::Reminder { id: 51, text: "stretch".into(), due: store::now(), ..Default::default() })).unwrap();
        assert_eq!(desk.notice_within(Duration::from_millis(2500)), None, "the reminder was said over the phone's voice");
        assert!(store::reminders().iter().any(|r| r.id == 51 && r.done), "the reminder was not taken");
        phone.spoke(&story);
        assert_eq!(desk.notice_within(Duration::from_secs(2)).as_deref(), Some("Reminder: stretch"));
        // (Said: the desk's voice saying it is waited for too.)
        desk.said.set(desk.said.get() + 1);
        service.heard(desk.link, Up::Spoken { says: desk.said.get() });
        // At the device still saying: to its own voice, at once.
        service.heard(phone.link, ask(2, &Chat::new(), "tell me a short story please", &server));
        let story = phone.voice_until(|d| matches!(d, Down::Told { tag: 2, told: Told::Done(_) }));
        service.heard(phone.link, Up::Here { glasses: true, utc_offset: None });
        store::change_reminders(|all| all.push(store::Reminder { id: 52, text: "drink".into(), due: store::now(), ..Default::default() })).unwrap();
        assert_eq!(phone.notice_within(ON_THE_SHARE).as_deref(), Some("Reminder: drink"));
        phone.spoke(&story);
    }

    /// **A reminder being said at a device is its voice saying something** (FIX5 left it): the desk
    /// says a reminder aloud, and the phone's answer asked meanwhile waits for it as for an answer's
    /// voice, and is said once the desk tells that it has said it (`Up::Spoken`, counting the
    /// reminder: `link::DEVICE_CAN`'s `notices`). A device that does not say it counts them is not
    /// waited for: the phone's answer is said at once, as before.
    #[test]
    fn a_reminder_being_said_at_a_device_is_waited_for_as_an_answers_voice_where_both_ends_count_it() {
        for counts in [true, false] {
            let rig = Rig::start("host");
            let service = rig.service.clone();
            let server = storyteller();
            let phone = Device::attach_telling(&service, "phone");
            let can = crate::link::DEVICE_CAN.iter().filter(|c| counts || **c != "notices").map(|c| c.to_string()).collect();
            let desk = Device::attach_can(&service, "desk", true, can);
            service.heard(desk.link, Up::Here { glasses: true, utc_offset: None });
            store::change_reminders(|all| all.push(store::Reminder { id: 61, text: "stretch".into(), due: store::now(), ..Default::default() })).unwrap();
            assert_eq!(desk.notice_within(ON_THE_SHARE).as_deref(), Some("Reminder: stretch"));
            service.heard(phone.link, ask(1, &Chat::new(), "what is seven times eight", &server));
            if counts {
                assert!(!phone.says_within(Duration::from_millis(1500)), "the phone spoke over the desk's reminder");
                desk.said.set(desk.said.get() + 1);
                service.heard(desk.link, Up::Spoken { says: desk.said.get() });
            }
            let heard = phone.voice_until(|d| matches!(d, Down::Told { tag: 1, told: Told::Done(said) } if said.text == "Fifty-six."));
            assert!(heard.iter().any(|h| h == "say Fifty-six."), "counts {counts}: {heard:?}");
        }
    }

    /// **A device that never tells its voice's end holds another's answer only to the bound** (the
    /// review of the one voice, 2026-12-24): what it was sent could take so long to say
    /// ([`SPOKEN_LETTERS`], [`A_SENTENCE_STALLS`]), and past that it is waited for no more -- but
    /// that was looked at only when something next came from a device or the mind; with nothing
    /// coming, the desk's answer waited for good. Now the wait has a deadline of its own, slept until
    /// once by the session's thread that waits for the reminders.
    #[test]
    fn an_answer_waiting_for_a_voice_that_never_tells_its_end_is_said_when_the_bound_passes() {
        let rig = Rig::start("host");
        let _short = ShortStalls::to(Duration::from_millis(300));
        let service = rig.service.clone();
        let server = storyteller();
        let phone = Device::attach_telling(&service, "phone");
        let desk = Device::attach_telling(&service, "desk");
        // (Before the first of it is said, from which the bound is counted: when the story is known here to be over is later by
        // whatever the disk and this computer took.)
        let began = Instant::now();
        service.heard(phone.link, ask(1, &Chat::new(), "tell me a short story please", &server));
        let story = phone.voice_until(|d| matches!(d, Down::Told { tag: 1, told: Told::Done(_) }));
        let letters: usize = story.iter().filter_map(|h| h.strip_prefix("say ")).map(|t| t.chars().count()).sum();
        let sentences = story.iter().filter(|h| h.starts_with("say ")).count() as u32;
        let bound = Duration::from_secs_f64(letters as f64 / SPOKEN_LETTERS) + Duration::from_millis(300) * sentences;
        service.heard(desk.link, ask(2, &Chat::new(), "what is seven times eight", &server));
        // The phone never tells; nothing more comes from it, or from the desk. (And the desk is told
        // the phone says nothing now. That it is not waited for for good is seen by its coming at all: nothing else would
        // have the host look.)
        let quiet = std::cell::Cell::new(false);
        let heard = desk.voice_until(|d| {
            quiet.set(quiet.get() || matches!(d, Down::Elsewhere { saying: false }));
            matches!(d, Down::Told { tag: 2, told: Told::Done(said) } if said.text == "Fifty-six.")
        });
        let waited = began.elapsed();
        assert!(heard.iter().any(|h| h == "say Fifty-six."), "{heard:?}");
        assert!(waited >= bound, "said after {waited:?}, before the bound of {bound:?}");
        assert!(quiet.get(), "the desk was not told the phone says nothing now");
    }

    /// **Nothing a device says names a file outside its folder** (the review of round 3B,
    /// 2026-12-23): a chat's id went into `chats/<id>.json` as it came, so `Up::Forget` of `../x`
    /// deleted `x.json` beside the chats' folder and an Ask in a chat of such an id was kept
    /// there; and a pal's name, which is its folder's, took the pal's memory wherever it pointed.
    #[test]
    fn nothing_a_device_says_names_a_file_outside_its_folder() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let server = crate::brain::testing::stand_in_events(|body| {
            if body.contains("I like tea") && !body.contains("tool_call_id") {
                let call = json!({"index": 0, "id": "m1", "function": {"name": "memory_write", "arguments": "{\"about\": \"what they drink\", \"name\": \"tea\", \"text\": \"Likes tea.\"}"}});
                vec![(0, json!({"choices": [{"delta": {"tool_calls": [call]}}]}))]
            } else {
                vec![(0, json!({"choices": [{"delta": {"content": "Fine."}}]}))]
            }
        });
        let deck = Device::attach(&service, "deck");
        let told = |tag: u64| {
            deck.until(|d| match d {
                Down::Told { tag: t, told: told @ (Told::Done(_) | Told::Trouble(_)) } if *t == tag => Some(told.clone()),
                _ => None,
            })
        };
        // A file beside the chats' folder, which an id with a way out of it names.
        let beside = store::folder().join("beside.json");
        std::fs::write(&beside, "{}").unwrap();
        service.heard(deck.link, Up::Forget { id: "../beside".into() });
        assert!(beside.exists(), "a file outside the chats' folder was deleted");
        // Asked in a chat of such an id: not answered, and nothing kept outside.
        let away = Chat { id: "../away".into(), ..Chat::new() };
        service.heard(deck.link, ask(1, &away, "hello there", &server));
        assert!(matches!(told(1), Told::Trouble(_)));
        assert!(!store::folder().join("away.json").exists(), "a chat was kept outside the chats' folder");
        // A pal of such a name: asked nothing, and its memory written nowhere outside the pals'.
        let Up::Ask(mut asked) = ask(2, &Chat::new(), "remember that I like tea", &server) else { unreachable!() };
        asked.settings.pal = "../../outside".into();
        service.heard(deck.link, Up::Ask(asked));
        assert!(matches!(told(2), Told::Trouble(_)));
        assert!(!store::shared().join("outside").exists(), "the pal's memory was written outside the pals' folder");
        service.heard(deck.link, Up::Undo { pal: "../../outside".into(), id: 1 });
        let line = deck.until(|d| match d {
            Down::Reply { line } => Some(line.clone()),
            _ => None,
        });
        assert!(line.contains("no pal"), "{line}");
        // A chat's file that says another id inside -- one with a way out -- is no chat (another
        // machine's files come by the settings' link): not read, listed, kept or deleted as one.
        let sneaky = store::folder().join("chats").join("sneaky.json");
        std::fs::write(&sneaky, json!({"id": "../beside", "said": [{"role": "user", "text": "hi"}]}).to_string()).unwrap();
        std::fs::write(&beside, "{}").unwrap();
        assert!(Chat::load("sneaky").is_none() && !store::chats().iter().any(|c| c.id.contains("..")));
        // A chat begun here is one name, and kept, read and forgotten in the chats' folder.
        let mine = Chat { said: vec![Said { role: "user".into(), text: "hi".into(), ..Default::default() }], ..Chat::new() };
        mine.save().unwrap();
        assert_eq!(Chat::load(&mine.id).map(|c| c.said.len()), Some(1));
        mine.forget();
        assert!(Chat::load(&mine.id).is_none() && beside.exists());
        let _ = std::fs::remove_file(beside);
        let _ = std::fs::remove_file(sneaky);
    }

    /// **A chat deleted on one device does not come back from another that had it open** (the
    /// review of round 3B, 2026-12-23): asked in there -- an older device is not told -- the Ask
    /// carried the chat whole, the host kept it, and it was back on every device with all of it.
    #[test]
    fn a_chat_deleted_on_one_device_does_not_come_back_from_another_that_asks_in_it() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let (server, heard) = stand_in_replies(|body| match last_said(body) {
            said if said.contains("plan my trip") => Reply::Events(vec![(0, words("Kyoto in April."))]),
            _ => Reply::Events(vec![(0, words("Ten past nine."))]),
        });
        let desk = Device::attach(&service, "desk");
        let phone = Device::attach_older(&service, "phone");
        let chat = Chat { title: "Trip".into(), ..Chat::new() };
        service.heard(desk.link, ask(1, &chat, "plan my trip to Kyoto in April", &server));
        assert_eq!(desk.done(), "Kyoto in April.");
        // The phone is shown it as the host keeps it: the chat open there.
        let shown = phone.until(|d| match d {
            Down::Chat(c) if c.id == chat.id && c.said.len() == 2 => Some((**c).clone()),
            _ => None,
        });
        service.heard(desk.link, Up::Forget { id: chat.id.clone() });
        // Asked in from the phone, with all of it, a moment after.
        service.heard(phone.link, ask(2, &shown, "what time is it now please", &server));
        // (The chat as kept comes before the answer's end.)
        let seen = std::cell::RefCell::new(None);
        let done = phone.until(|d| match d {
            Down::Chat(c) if c.id == chat.id => {
                *seen.borrow_mut() = Some(c.said.len());
                None
            }
            Down::Told { tag: 2, told: Told::Done(said) } => Some(said.text.clone()),
            _ => None,
        });
        assert_eq!(done, "Ten past nine.");
        // Nothing of what was said in it before is anywhere again, nor given to the model; the
        // phone's question goes on as a conversation of its own, titled by its words.
        // (By its id or its answer: the topics of the tests of routing, in the same folder, begin
        // with the same words.)
        let back: Vec<Chat> = store::chats().into_iter().filter(|c| c.said.iter().any(|s| s.text == "Kyoto in April." || (c.id == chat.id && s.text.contains("plan my trip")))).collect();
        assert!(back.is_empty(), "the deleted chat came back: {back:?}");
        let asked = heard.lock().unwrap().iter().filter(|h| h.body.contains("what time is it now please")).map(|h| h.body.contains("plan my trip")).collect::<Vec<_>>();
        assert!(!asked.is_empty() && !asked.iter().any(|with| *with), "the model was given the deleted chat");
        let kept = Chat::load(&chat.id).expect("the phone's question kept");
        assert_eq!(kept.said.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(), ["what time is it now please", "Ten past nine."]);
        assert_eq!(kept.title, "what time is it now please");
        // Newer than the phone's copy however soon it was answered: a device takes a chat with less
        // in it only by its time (`Chat::older_than`).
        assert!(shown.older_than(&kept), "{} after {}", kept.updated, shown.updated);
        assert_eq!(seen.into_inner(), Some(2), "the phone was not shown it as kept");
    }

    /// **A chat deleted on one device is gone on every other at once** (`Down::Forget`), to each
    /// that reads it (`link::DEVICE_CAN`): not the device it was deleted on, not an older one, which
    /// fails on it. And deleted again in its new conversation, that one is what is known again.
    #[test]
    fn a_chat_deleted_on_one_device_is_gone_on_the_others_that_read_it_at_once() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let (server, _) = stand_in_replies(|_| Reply::Events(vec![(0, words("Fine."))]));
        let desk = Device::attach(&service, "desk");
        let phone = Device::attach(&service, "phone");
        let older = Device::attach_older(&service, "older");
        let chat = Chat::new();
        service.heard(desk.link, ask(1, &chat, "plan my garden for spring", &server));
        assert_eq!(desk.done(), "Fine.");
        service.heard(desk.link, Up::Forget { id: chat.id.clone() });
        let told = phone.until(|d| match d {
            Down::Forget { id } => Some(id.clone()),
            _ => None,
        });
        assert_eq!(told, chat.id);
        std::thread::sleep(Duration::from_millis(300));
        assert!(!desk.got.try_iter().any(|d| matches!(d, Down::Forget { .. })), "the device it was deleted on was told");
        assert!(!older.got.try_iter().any(|d| matches!(d, Down::Forget { .. })), "an older device was told what it cannot read");
        // Begun anew under its id (as the everyday chat is) and asked in, it is another conversation:
        // kept whole, and shown.
        let anew = Chat { id: chat.id.clone(), ..Chat::new() };
        service.heard(phone.link, ask(2, &anew, "and now the vegetables", &server));
        assert_eq!(phone.done(), "Fine.");
        let Up::Ask(asked) = ask(3, &Chat::load(&chat.id).unwrap(), "which ones first", &server) else { unreachable!() };
        service.heard(phone.link, Up::Ask(asked));
        assert_eq!(phone.done(), "Fine.");
        assert_eq!(Chat::load(&chat.id).unwrap().said.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(), ["and now the vegetables", "Fine.", "which ones first", "Fine."]);
    }

    /// **A deleted chat stays deleted when the host is started again, and when another holds the
    /// session** (2026-12-24): the host knew the chats forgotten in its session only while it ran,
    /// so an older device that still showed one -- it is not told -- asked in it with all of it
    /// after the host was started again, or of another host, and it was back whole. Here a new
    /// session over the same folder is the host started again, and another's is the next holder
    /// (whose folder the settings' link keeps the same: the record's copy is `store`'s test).
    #[test]
    fn a_chat_deleted_on_one_device_stays_deleted_when_the_host_starts_again_or_another_holds_the_session() {
        /// A session of the test's own beside the rig's: it holds nothing once the test is over,
        /// however it ends, so that it says no later test's reminder nor takes its task.
        struct Session(Service);
        impl Drop for Session {
            fn drop(&mut self) {
                self.0.set_holder(false);
            }
        }
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let (server, heard) = stand_in_replies(|body| match last_said(body) {
            said if said.contains("picnic by the lake") => Reply::Events(vec![(0, words("By the lake: bring a blanket."))]),
            said if said.contains("which bench") => Reply::Events(vec![(0, words("The one under the willow."))]),
            _ => Reply::Events(vec![(0, words("Ten past nine."))]),
        });
        let texts = |chat: &Chat| chat.said.iter().map(|s| s.text.clone()).collect::<Vec<_>>();
        // Nothing of the deleted conversation in any chat, nor given to the model with a later
        // request (its answer is in none but its own).
        let nowhere = || {
            let back: Vec<Chat> = store::chats().into_iter().filter(|c| c.said.iter().any(|s| s.text.contains("picnic by the lake") || s.text.contains("bring a blanket"))).collect();
            assert!(back.is_empty(), "the deleted chat came back: {back:?}");
            assert!(!heard.lock().unwrap().iter().any(|h| h.body.contains("bring a blanket")), "the model was given the deleted chat");
        };
        let desk = Device::attach(&service, "desk");
        let phone = Device::attach_older(&service, "phone");
        let chat = Chat { title: "Picnic".into(), ..Chat::new() };
        service.heard(desk.link, ask(1, &chat, "plan a picnic by the lake on Sunday", &server));
        assert_eq!(desk.done(), "By the lake: bring a blanket.");
        // The older phone is shown it -- the chat open there -- and is not told it was deleted.
        let shown = phone.until(|d| match d {
            Down::Chat(c) if c.id == chat.id && c.said.len() == 2 => Some((**c).clone()),
            _ => None,
        });
        service.heard(desk.link, Up::Forget { id: chat.id.clone() });
        // **The host started again**: its session anew, over the same folder. The phone comes back
        // to it and asks in the chat it still shows, with all of it.
        service.set_holder(false);
        let again = Session(Service::start("host"));
        let phone = Device::attach_older(&again.0, "phone");
        again.0.heard(phone.link, ask(2, &shown, "what time is it now please", &server));
        assert_eq!(phone.done(), "Ten past nine.");
        assert_eq!(texts(&Chat::load(&chat.id).expect("the phone's question kept")), ["what time is it now please", "Ten past nine."]);
        nowhere();
        // **Another host holds the session**: the phone asks in it once more as it showed it --
        // the question goes on in the conversation kept under the id, not in the deleted one --
        // and then in that conversation, whole, which is not the forgotten one: kept as it is.
        again.0.set_holder(false);
        let other = Session(Service::start("another host"));
        let phone = Device::attach_older(&other.0, "phone");
        other.0.heard(phone.link, ask(3, &shown, "which bench should we take", &server));
        assert_eq!(phone.done(), "The one under the willow.");
        let anew = Chat::load(&chat.id).unwrap();
        assert_eq!(texts(&anew), ["what time is it now please", "Ten past nine.", "which bench should we take", "The one under the willow."]);
        other.0.heard(phone.link, ask(4, &anew, "and the time again please", &server));
        assert_eq!(phone.done(), "Ten past nine.");
        assert_eq!(Chat::load(&chat.id).unwrap().said.len(), 6, "the conversation begun anew was taken for the deleted one");
        nowhere();
    }

    impl Device {
        /// A device whose clock is `utc_offset` minutes from UTC, as it says in its hello. (Its
        /// voice's end untold, as [`Device::attach_with`]'s.)
        fn attach_at(service: &Service, name: &str, utc_offset: Option<i32>) -> Device {
            let (tx, got) = channel();
            let link = service.attach(move |d| {
                let _ = tx.send(d);
            });
            service.heard(link, Up::Hello { name: name.into(), glasses: true, can: crate::link::DEVICE_CAN.iter().filter(|c| **c != "spoken").map(|c| c.to_string()).collect(), utc_offset });
            Device { service: service.clone(), link, got, said: Default::default() }
        }
    }

    /// **The mind's clock is the buddy's, where they are** (the review of round 3B, 2026-12-23): it
    /// told the host's hour, and "remind me at 7" went off at the host's 7. A device two hours east
    /// of the host -- as +09:00 is of +07:00 -- is told its own hour, a reminder "at 7" is 7 there,
    /// and a daily one is said at its hour where the buddy is when they have moved on.
    #[test]
    fn the_mind_tells_and_reads_the_time_where_the_buddy_is() {
        use crate::time::{offset_at, Zone};
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let host = offset_at(store::now(), Zone::Local);
        let east = host + 120;
        let bodies = Arc::new(Mutex::new(Vec::<String>::new()));
        let noted = bodies.clone();
        let server = crate::brain::testing::stand_in_events(move |body| {
            noted.lock().unwrap().push(body.to_string());
            if body.contains("remind me to stretch") && !body.contains("tool_call_id") {
                let call = json!({"index": 0, "id": "r1", "function": {"name": "set_reminder", "arguments": "{\"at\": \"07:00\", \"repeat\": \"daily\", \"text\": \"stretch\"}"}});
                vec![(0, json!({"choices": [{"delta": {"tool_calls": [call]}}]}))]
            } else {
                vec![(0, json!({"choices": [{"delta": {"content": "Done."}}]}))]
            }
        });
        let phone = Device::attach_at(&service, "phone", Some(east));
        let Up::Ask(mut asked) = ask(1, &Chat::new(), "what time is it now", &server) else { unreachable!() };
        asked.utc_offset = Some(east);
        service.heard(phone.link, Up::Ask(asked));
        assert_eq!(phone.done(), "Done.");
        // The hour told is the phone's: its offset, and its wall clock (to the hour).
        assert_eq!(service.state.lock().unwrap().clock.zone(), Zone::Offset(east));
        let told = crate::time::now_line(store::now(), Zone::Offset(east));
        let (hour, zone_said) = (&told[..told.find(':').unwrap()], &told[told.find("(UTC").unwrap()..]);
        let asked = bodies.lock().unwrap().iter().find(|b| b.contains("what time is it now") && b.contains("[It is ")).cloned().expect("the model was asked");
        assert!(asked.contains(zone_said) && asked.contains(hour), "{hour}..{zone_said} is not what the model was told");
        // "Remind me at 7, daily": 7 at the phone, not at the host; said as "at 07:00".
        let Up::Ask(mut asked) = ask(2, &Chat::new(), "remind me to stretch at 7 every day", &server) else { unreachable!() };
        asked.utc_offset = Some(east);
        service.heard(phone.link, Up::Ask(asked));
        assert_eq!(phone.done(), "Done.");
        let set = store::reminders().into_iter().find(|r| r.text == "stretch").expect("the reminder was kept");
        assert_eq!((set.due, set.offset), (crate::time::parse_local("07:00", store::now(), Zone::Offset(east)).unwrap(), Some(east)));
        assert_ne!(set.due, crate::time::parse_local("07:00", store::now(), Zone::Local).unwrap(), "set for the host's 7");
        // A daily one due in two hours where the phone was: the buddy moves two hours further east,
        // where it is its hour now, and it is said there and then.
        store::change_reminders(|all| all.push(store::Reminder { id: 7, text: "water the plants".into(), due: store::now() + 7200, repeat: "daily".into(), offset: Some(east), ..Default::default() })).unwrap();
        service.look.ring();
        std::thread::sleep(Duration::from_millis(400));
        assert!(!phone.got.try_iter().any(|d| matches!(&d, Down::Notice { line } if line.contains("water"))), "said before its hour");
        // (Its clock changed, what is due by it is looked at again: no look is sent from here.)
        service.heard(phone.link, Up::Here { glasses: true, utc_offset: Some(east + 120) });
        let line = phone.until(|d| match d {
            Down::Notice { line } if line.contains("water") => Some(line.clone()),
            _ => None,
        });
        assert_eq!(line, "Reminder: water the plants");
        let again = store::reminders().into_iter().find(|r| r.id == 7).unwrap();
        assert_eq!(again.offset, Some(east + 120));
        let at = store::due_where(&again, Zone::Offset(east + 120));
        assert!(at > store::now() + 86_000 && at < store::now() + 86_500, "next at {at}");
        // A device that says no offset (an older one) leaves the clock as it was last said.
        let older = Device::attach_older(&service, "older");
        service.heard(older.link, ask(3, &Chat::new(), "hello there", &server));
        assert_eq!(older.done(), "Done.");
        assert_eq!(service.state.lock().unwrap().clock.zone(), Zone::Offset(east + 120));
        // And a device at the host's own offset: the host's zone, its summer time with it.
        let desk = Device::attach_at(&service, "desk", Some(host));
        service.heard(desk.link, Up::Here { glasses: true, utc_offset: Some(host) });
        assert_eq!(service.state.lock().unwrap().clock.zone(), Zone::Local);
        let _ = store::change_reminders(|all| all.clear());
    }

    /// **A device whose answer another device ends by deleting its chat stops speaking** too: the
    /// answer is for a chat that is no more, as when it is deleted where it is said.
    #[test]
    fn a_device_whose_chat_another_device_deletes_while_it_answers_stops_speaking() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let server = storyteller();
        let phone = Device::attach(&service, "phone");
        let desk = Device::attach(&service, "desk");
        let chat = Chat::new();
        service.heard(phone.link, ask(1, &chat, "tell me a long story please", &server));
        phone.until(|d| matches!(d, Down::Say { .. }).then_some(()));
        service.heard(desk.link, Up::Forget { id: chat.id.clone() });
        let heard = phone.voice_until(|d| matches!(d, Down::Told { tag: 1, told: Told::Done(said) } if said.text.is_empty()));
        assert!(quieted(&heard), "{heard:?}");
    }

    /// **A chat's file that does not read is not written over** (2026-12-27): the everyday chat's
    /// edited by hand, a comma too many in it, was taken for none -- a new one was begun under the
    /// same id, and its first question went over all that had been said. It is set aside, beside.
    #[test]
    fn a_chat_whose_file_does_not_read_is_set_aside_and_not_written_over() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let server = stand_in(|_| vec![(0, "Hello.".into())]);
        let id = crate::topics::main_id("unread");
        let chats = store::folder().join("chats");
        let file = chats.join(format!("{id}.json"));
        let words = format!("{{\"id\": \"{id}\", \"pal\": \"unread\", \"said\": [{{\"role\": \"user\", \"text\": \"where I put the spare key\",}}]}}");
        std::fs::write(&file, &words).unwrap();
        let deck = Device::attach(&service, "deck");
        service.heard(deck.link, ask(1, &Chat { id: id.clone(), pal: "unread".into(), title: "Everyday".into(), ..Chat::new() }, "hello there my friend", &server));
        assert_eq!(deck.done(), "Hello.");
        assert_eq!(Chat::load(&id).unwrap().said.len(), 2);
        let aside = std::fs::read_dir(&chats).unwrap().flatten().filter(|e| std::fs::read_to_string(e.path()).is_ok_and(|t| t == words)).count();
        assert_eq!(aside, 1, "what was in the chat's file is gone");
        // (Set aside, it is no chat of the list's; and a chat that reads is written over as ever.)
        assert_eq!(store::chats_with("unread").len(), 1);
        for e in std::fs::read_dir(&chats).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains(&id)) {
            let _ = std::fs::remove_file(e.path());
        }
    }

    /// **A new task's chat is its own** (2026-12-27): a reminder's number is the next after the
    /// highest there is, and what is done goes a week later -- so once the list was empty the
    /// numbers began again, and the new task 1 went on in the chat of a task 1 of months ago: under
    /// its title, with what that one had done given to the model as its own runs before.
    #[test]
    fn a_new_task_does_not_go_on_in_the_chat_of_an_older_one_of_its_number() {
        let _rig = Rig::start("host");
        let old = Chat { id: Chat::of_task(41), title: "Task: water the fern".into(), said: vec![Said { role: "user".into(), text: "Water the fern.".into(), at: 1_760_000_000, ..Default::default() }], ..Chat::new() };
        old.save().unwrap();
        // Task 40 is the highest number there is: 41 was done, and is long gone from the list.
        store::change_reminders(|all| all.push(store::Reminder { id: 40, text: "post".into(), task: "Look for letters.".into(), due: store::now() + 90_000, ..Default::default() })).unwrap();
        let (ask, _asks) = channel();
        let room = Room { ask, wake: Arc::new(|| {}), clock: Default::default(), pal: String::new(), stopped: None };
        let call = spatiand_voice::chat::ToolCall { id: "1".into(), name: "do_later".into(), arguments: json!({"in_minutes": 90, "what": "Read me the news."}).to_string() };
        crate::tools::run(&call, &room);
        let new = store::reminders().into_iter().find(|r| r.task == "Read me the news.").expect("the task");
        assert!(Chat::load(&Chat::of_task(new.id)).is_none(), "task {} has the chat of another", new.id);
        assert!(new.id > 41);
        old.forget();
    }

    /// **A weekday reminder's first time is a weekday** (2026-12-27): set on a Friday evening or at
    /// the weekend for "7 o'clock, weekdays", it was said first on the Saturday.
    #[test]
    fn a_weekday_reminder_set_for_a_weekend_day_begins_on_the_monday() {
        let _rig = Rig::start("host");
        let (ask, _asks) = channel();
        let room = Room { ask, wake: Arc::new(|| {}), clock: Default::default(), pal: String::new(), stopped: None };
        room.clock.set(crate::time::Zone::Offset(420));
        let zone = room.clock.zone();
        // The next Saturday, and the Tuesday after it, by the buddy's clock.
        let saturday = (1..=7).map(|d| store::now() + d * 86_400).find(|at| crate::time::weekday(*at, zone) == 6).unwrap();
        let date = |at: u64| crate::time::now_line(at, zone).split(' ').nth(1).unwrap().to_string();
        let set = |name: &str, date: &str, repeat: &str| {
            let arguments = json!({"at": format!("{date} 07:00"), "repeat": repeat, "text": "stand up", "what": "Read me the news."}).to_string();
            crate::tools::run(&spatiand_voice::chat::ToolCall { id: "1".into(), name: name.into(), arguments }, &room);
            let set = store::reminders().into_iter().max_by_key(|r| r.id).unwrap();
            let line = crate::time::now_line(set.due, zone);
            line.split(' ').take(3).collect::<Vec<_>>().join(" ")
        };
        let monday = format!("Monday {} 07:00", date(saturday + 2 * 86_400));
        assert_eq!(set("set_reminder", &date(saturday), "weekdays"), monday);
        assert_eq!(set("do_later", &date(saturday + 86_400), "every weekday"), monday);
        // On a weekday it is that day; a daily one, or one for once, begins when it was set for.
        assert_eq!(set("set_reminder", &date(saturday + 3 * 86_400), "weekdays"), format!("Tuesday {} 07:00", date(saturday + 3 * 86_400)));
        assert_eq!(set("set_reminder", &date(saturday), "daily"), format!("Saturday {} 07:00", date(saturday)));
        assert_eq!(set("set_reminder", &date(saturday), ""), format!("Saturday {} 07:00", date(saturday)));
    }

    /// **A task taken long ago that cannot be done now is not looked at over and over**
    /// (2026-12-27): one that needs the room, taken by a host that then went, was "to be looked at
    /// again" at a time that had passed -- with nobody in the room, the session's thread that waits
    /// for the reminders read the file again and again without a pause, until somebody came. As it
    /// did while a task ran for more than a quarter of an hour.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_task_whose_claim_is_old_and_that_needs_the_room_is_waited_for_and_not_looked_at_over_and_over() {
        // How often the sessions' reminder threads have gone to wait (or for the disk), all of them.
        let waits = || -> u64 {
            std::fs::read_dir("/proc/self/task").unwrap().flatten().filter(|t| std::fs::read_to_string(t.path().join("comm")).is_ok_and(|c| c.trim() == "pal-reminders")).filter_map(|t| std::fs::read_to_string(t.path().join("status")).ok()).filter_map(|s| s.lines().find_map(|l| l.strip_prefix("voluntary_ctxt_switches:").and_then(|n| n.trim().parse::<u64>().ok()))).sum()
        };
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let left = |state: &str| store::Reminder { id: 9, text: "windows".into(), task: "Close the windows.".into(), due: store::now() - 2000, state: state.into(), claimed_by: "another".into(), claimed_at: store::now() - 1000, ..Default::default() };
        store::change_reminders(|all| all.push(left("needs room"))).unwrap();
        std::thread::sleep(Duration::from_millis(700));
        let before = waits();
        std::thread::sleep(Duration::from_millis(1500));
        let looked = waits() - before;
        assert!(looked < 20, "gone to wait {looked} times in a second and a half");
        // Somebody comes: it is taken at once.
        let _deck = Device::attach(&service, "deck");
        let began = Instant::now();
        while store::reminders().iter().any(|r| r.claimed_by == "another") && began.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(store::reminders().iter().all(|r| r.claimed_by == "host"), "{:?}", store::reminders());
        store::change_reminders(|all| all.clear()).unwrap();
    }

    /// **A task due while an answer was given is done when that answer is stopped** (2026-12-27): it
    /// waits for the answer's end, which was looked at when the mind told of it -- a Stop, or the
    /// answer's chat deleted, ends it without that, and the task waited for the next thing to happen.
    #[test]
    fn a_task_that_waited_for_an_answer_is_done_when_that_answer_is_stopped_or_its_chat_deleted() {
        for deleted in [false, true] {
            let rig = Rig::start("host");
            let service = rig.service.clone();
            let _ = store::change_waiting(|all| all.clear());
            let server = stand_in(|body| if body.contains("A scheduled task") { vec![(0, "Two new letters.".into())] } else { vec![(0, "Once ".into()), (60_000, "upon a time.".into())] });
            let deck = Device::attach(&service, "deck");
            let chat = Chat::new();
            service.heard(deck.link, ask(1, &chat, "tell me a long story please", &server));
            deck.until(|d| matches!(d, Down::Told { told: Told::Text(_), .. }).then_some(()));
            store::change_reminders(|all| all.push(store::Reminder { id: 6, text: "post".into(), task: "Look for new letters.".into(), due: store::now(), ..Default::default() })).unwrap();
            // (Its file's change is looked at while the story is told: it is not begun over it.)
            std::thread::sleep(Duration::from_millis(1000));
            assert!(store::reminders().iter().all(|r| r.claimed_by.is_empty() && !r.done));
            service.heard(deck.link, if deleted { Up::Forget { id: chat.id.clone() } } else { Up::Stop });
            // (Long before the story's own end, a minute on.)
            let line = deck.notice_within(ON_THE_SHARE);
            assert_eq!(line.as_deref(), Some("post: Two new letters."), "deleted {deleted}: {:?}", store::reminders());
        }
    }

    /// **A reminder told to a device that had gone is given again** (2026-12-27): a phone carried
    /// out of the Wi-Fi's reach, or a Deck put to sleep, is on its link for 15 s more
    /// (`spatiand_stream::transport::IDLE_TIMEOUT_MS`); a reminder due in them was sent there, marked
    /// said, and never heard. A device that tells what it has said (`Up::Spoken`) and goes without
    /// having said it: it is told at another, or waits for the buddy as a report does.
    #[test]
    fn a_reminder_sent_to_a_device_that_goes_without_saying_it_is_said_at_another_or_waits() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let _ = store::change_waiting(|all| all.clear());
        let remind = |id: u64, text: &str| store::change_reminders(|all| all.push(store::Reminder { id, text: text.into(), due: store::now(), ..Default::default() })).unwrap();
        // With another device there: said at that one.
        let desk = Device::attach_telling(&service, "desk");
        let phone = Device::attach_telling(&service, "phone");
        service.heard(phone.link, Up::Here { glasses: true, utc_offset: None });
        remind(71, "stretch");
        assert_eq!(phone.notice_within(ON_THE_SHARE).as_deref(), Some("Reminder: stretch"));
        service.detach(phone.link);
        assert_eq!(desk.notice_within(ON_THE_SHARE).as_deref(), Some("Reminder: stretch"), "lost with the phone");
        // Said there: it is not told again when that device goes.
        service.heard(desk.link, Up::Spoken { says: 1 });
        // With none: it waits for the buddy.
        remind(72, "drink");
        assert_eq!(desk.notice_within(ON_THE_SHARE).as_deref(), Some("Reminder: drink"));
        service.detach(desk.link);
        let waits: Vec<_> = store::waiting().into_iter().map(|w| (w.kind, w.text)).collect();
        assert_eq!(waits, [("report".to_string(), "Reminder: drink".to_string())]);
        // One that says it said it, and goes: nothing of it waits.
        let _ = store::change_waiting(|all| all.clear());
        let deck = Device::attach_telling(&service, "deck");
        remind(73, "lunch");
        assert_eq!(deck.notice_within(ON_THE_SHARE).as_deref(), Some("Reminder: lunch"));
        service.heard(deck.link, Up::Spoken { says: 1 });
        service.detach(deck.link);
        assert!(store::waiting().is_empty(), "{:?}", store::waiting());
        let _ = store::change_waiting(|all| all.clear());
    }

    /// **A task's report is given though an older question of it still waits** (2026-12-27): a daily
    /// task that asked the buddy something on a day they were out, and was not answered, was taken
    /// to have asked again on every day after -- what it did and found then was never said or kept.
    #[test]
    fn a_tasks_report_is_given_though_a_question_of_an_earlier_run_still_waits() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let _ = store::change_waiting(|all| all.clear());
        let server = stand_in(|body| if body.contains("A scheduled task") { vec![(0, "Two new letters.".into())] } else { vec![(0, "Hello.".into())] });
        let deck = Device::attach(&service, "deck");
        service.heard(deck.link, ask(1, &Chat::new(), "hello there my friend", &server));
        assert_eq!(deck.done(), "Hello.");
        service.detach(deck.link);
        let asked = store::Waiting { kind: "question".into(), text: "Shall I answer the bank?".into(), task: Some(12), chat: Chat::of_task(12), ..Default::default() };
        store::wait_for_buddy(asked).unwrap();
        store::change_waiting(|all| all[0].at -= 86_400).unwrap();
        store::change_reminders(|all| all.push(store::Reminder { id: 12, text: "post".into(), task: "Look for new letters.".into(), due: store::now(), repeat: "daily".into(), state: "asked".into(), ..Default::default() })).unwrap();
        let began = Instant::now();
        while store::reminders().iter().any(|r| r.last_run == 0) && began.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(50));
        }
        // The report is waited for, not hoped to be kept 300 ms after the run was noted (on a
        // machine busy with builds it was not yet: 2026-12-29); then the 300 ms, in which
        // nothing more may come.
        while store::waiting().len() < 2 && began.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(50));
        }
        std::thread::sleep(Duration::from_millis(300));
        let waits: Vec<_> = store::waiting().into_iter().map(|w| (w.kind, w.text)).collect();
        assert_eq!(waits, [("question".to_string(), "Shall I answer the bank?".to_string()), ("report".to_string(), "post: Two new letters.".to_string())]);
        let _ = store::change_waiting(|all| all.clear());
        Chat { id: Chat::of_task(12), ..Default::default() }.forget();
    }

    /// **A task tried again and again leaves its record as it was** (2026-12-27): with hemera out of
    /// reach it is tried every quarter of an hour, and each time what it was to do was written into
    /// its chat once more -- which keeps its last 40 lines: ten hours of that, and nothing it had
    /// ever done was in it.
    #[test]
    fn a_task_that_cannot_be_done_is_written_in_its_chat_once_however_often_it_is_tried() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let said = |role: &str, text: &str| Said { role: role.into(), text: text.into(), at: 1_760_000_000, ..Default::default() };
        let record = vec![said("user", "Look for new letters."), said("assistant", "Two new letters.")];
        Chat { id: Chat::of_task(13), title: "Task: post".into(), said: record.clone(), ..Chat::new() }.save().unwrap();
        // A hemera nobody answers at.
        let nobody = { let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); format!("http://{}", l.local_addr().unwrap()) };
        let mut ai = AiSettings::default();
        ai.hemera = nobody;
        ai.models.everyday = "a-small-model".into();
        service.state.lock().unwrap().last = Some((Settings::default(), ai, None, String::new()));
        let task = store::Reminder { id: 13, text: "post".into(), task: "Look for new letters.".into(), due: store::now(), ..Default::default() };
        for _ in 0..3 {
            service.do_task(task.clone());
            let began = Instant::now();
            while service.state.lock().unwrap().answering.is_some() {
                assert!(began.elapsed() < Duration::from_secs(30), "the task's turn did not end");
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        let kept = Chat::load(&Chat::of_task(13)).unwrap();
        assert_eq!(kept.said.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(), ["Look for new letters.", "Two new letters.", "Look for new letters."]);
        kept.forget();
    }

    /// **A task that has failed for an hour is told of, once** (2027-01-01): at the device the buddy is
    /// at, with why; or, with none there, when they come.
    #[test]
    fn a_task_that_goes_on_failing_is_told_to_the_buddy_once() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let _ = store::change_waiting(|all| all.clear());
        // A hemera nobody answers at.
        let nobody = { let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); format!("http://{}", l.local_addr().unwrap()) };
        let mut ai = AiSettings::default();
        ai.hemera = nobody;
        ai.models.everyday = "a-small-model".into();
        service.state.lock().unwrap().last = Some((Settings::default(), ai, None, String::new()));
        let fail = |failed: u32, there: &dyn Fn()| {
            let task = store::Reminder { id: 14, text: "post".into(), task: "Look for new letters.".into(), due: store::now(), claimed_by: "host".into(), claimed_at: store::now(), failed, ..Default::default() };
            store::change_reminders(|all| *all = vec![task.clone()]).unwrap();
            service.do_task(task);
            let began = Instant::now();
            while service.state.lock().unwrap().answering.is_some() {
                assert!(began.elapsed() < Duration::from_secs(30), "the task's turn did not end");
                there();
                std::thread::sleep(Duration::from_millis(50));
            }
            // (One more, and still taken: tried again later.)
            let left = store::reminders().remove(0);
            assert!(left.failed == failed + 1 && !left.done && left.claimed_by == "host", "{left:?}");
        };
        // Nobody there: kept for them, once.
        for failed in 2..5 {
            fail(failed, &|| ());
        }
        let kept: Vec<(Option<u64>, String)> = store::waiting().into_iter().map(|w| (w.task, w.text)).collect();
        assert!(kept.len() == 1 && kept[0].0 == Some(14) && kept[0].1.starts_with("post: I could not do this yet"), "{kept:?}");
        let _ = store::change_waiting(|all| all.clear());
        // At a device: said there.
        let deck = Device::attach(&service, "deck");
        let told = std::cell::RefCell::new(Vec::<String>::new());
        let there = || {
            while let Ok(d) = deck.got.recv_timeout(Duration::from_millis(100)) {
                match d {
                    Down::Room { id, .. } => service.heard(deck.link, Up::Room { id, answer: "{}".into() }),
                    Down::Notice { line } => told.borrow_mut().push(line),
                    _ => {}
                }
            }
        };
        for failed in 2..5 {
            fail(failed, &there);
        }
        there();
        let told = told.take();
        assert!(told.len() == 1 && told[0].starts_with("post: I could not do this yet"), "{told:?}");
        Chat { id: Chat::of_task(14), ..Default::default() }.forget();
    }

    /// **A yes is a yes to what that device showed** (2026-12-27): the deck asks to close one window
    /// and shows it, waiting; the buddy goes to the Mac and asks there to close another, which waits
    /// there. The deck still shows its own question, and a yes pressed there closed the Mac's.
    #[test]
    fn a_yes_on_one_device_is_not_the_yes_to_what_waits_on_another() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let server = crate::brain::testing::stand_in_events(|body| {
            let last = last_said(body);
            let close = |n: u64| vec![(0, json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "c1", "function": {"name": "window", "arguments": json!({"action": "close", "window": n}).to_string()}}]}}]}))];
            if last.starts_with("Not done yet") {
                vec![(0, words("Shall I close it?"))]
            } else if last.contains("close the first") {
                close(1)
            } else if last.contains("close the second") {
                close(2)
            } else {
                vec![(0, words("All right."))]
            }
        });
        let closed = Arc::new(Mutex::new(Vec::<u64>::new()));
        // A device whose room has two windows and notes which it closes; what it is told until its turn is over.
        let turn = |device: &Device| -> Vec<String> {
            let mut held = Vec::new();
            loop {
                match device.got.recv_timeout(Duration::from_secs(10)).expect("the host said nothing more") {
                    Down::Room { id, ask } => {
                        let ask: serde_json::Value = serde_json::from_str(&ask).unwrap();
                        let answer = match ask["do"].as_str() {
                            Some("windows") => json!({"windows": [{"window": 1, "app": "notes", "title": "first"}, {"window": 2, "app": "notes", "title": "second"}]}),
                            Some("close") => {
                                closed.lock().unwrap().push(ask["window"].as_u64().unwrap());
                                json!({"done": "close"})
                            }
                            _ => json!({}),
                        };
                        service.heard(device.link, Up::Room { id, answer: answer.to_string() });
                    }
                    Down::Told { told: Told::Held(what), .. } => held = what,
                    Down::Told { told: Told::Done(_), .. } => return held,
                    _ => {}
                }
            }
        };
        let yes = |chat: &Chat| {
            let Up::Ask(mut asked) = ask(9, chat, "yes", &server) else { unreachable!() };
            asked.may_agree = true;
            Up::Ask(asked)
        };
        let deck = Device::attach(&service, "deck");
        let mac = Device::attach(&service, "mac");
        let (here, there) = (Chat::new(), Chat::new());
        service.heard(deck.link, ask(1, &here, "close the first window", &server));
        assert_eq!(turn(&deck), ["closing notes (first)"]);
        service.heard(mac.link, ask(1, &there, "close the second window", &server));
        assert_eq!(turn(&mac), ["closing notes (second)"]);
        // The deck still shows the first: a yes there is none to the second.
        service.heard(deck.link, yes(&here));
        turn(&deck);
        assert_eq!(*closed.lock().unwrap(), Vec::<u64>::new(), "closed what the deck never showed");
        // Shown there and agreed there -- by that device's next link too -- it is done.
        service.heard(mac.link, ask(2, &there, "close the second window", &server));
        assert_eq!(turn(&mac), ["closing notes (second)"]);
        service.detach(mac.link);
        let mac = Device::attach(&service, "mac");
        service.heard(mac.link, yes(&there));
        turn(&mac);
        assert_eq!(*closed.lock().unwrap(), [2]);
    }

    /// **A question whose device went is shown at the one the buddy still has** (2026-12-27): it was
    /// kept for them to come back to, and the other device, there all the time and given the answer,
    /// was not told it waits.
    #[test]
    fn a_question_whose_device_went_is_shown_at_another_that_is_there() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let _ = store::change_waiting(|all| all.clear());
        let server = crate::brain::testing::stand_in_events(|body| {
            if body.contains("The question waits for them") {
                vec![(0, words("I left you a question."))]
            } else {
                let call = json!({"index": 0, "id": "q1", "function": {"name": "ask_buddy", "arguments": "{\"choices\": [\"A film\", \"Music\"], \"question\": \"A film or music?\"}"}});
                vec![(0, json!({"choices": [{"delta": {"tool_calls": [call]}}]}))]
            }
        });
        let mac = Device::attach(&service, "mac");
        let deck = Device::attach(&service, "deck");
        service.heard(deck.link, ask(1, &Chat::new(), "plan my evening", &server));
        deck.until(|d| matches!(d, Down::Room { ask, .. } if ask.contains("ask_buddy")).then_some(()));
        service.detach(deck.link);
        let shown = mac.until(|d| match d {
            Down::Waiting { items } => Some(items.iter().map(|w| w.text.clone()).collect::<Vec<_>>()),
            _ => None,
        });
        assert_eq!(shown, ["A film or music?"]);
        assert_eq!(mac.done(), "I left you a question.");
        let _ = store::change_waiting(|all| all.clear());
    }

    /// **A task being done as a device comes stays quiet** (2026-12-27): begun with nobody there, it
    /// was handed to the device that came as an answer of the buddy's -- its window went to the
    /// task's chat, "answering", and a Stop pressed there did nothing.
    #[test]
    fn a_task_done_as_a_device_comes_is_not_shown_as_its_answer() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let _ = store::change_waiting(|all| all.clear());
        let server = stand_in(|_| vec![(0, "Two new ".into()), (1500, "letters.".into())]);
        let mut ai = AiSettings::default();
        ai.hemera = server;
        ai.models.everyday = "a-small-model".into();
        ai.models.larger = String::new();
        service.state.lock().unwrap().last = Some((Settings::default(), ai, None, String::new()));
        store::change_reminders(|all| all.push(store::Reminder { id: 22, text: "post".into(), task: "Look for new letters.".into(), due: store::now(), ..Default::default() })).unwrap();
        let began = Instant::now();
        while service.state.lock().unwrap().answering.is_none() {
            assert!(began.elapsed() < Duration::from_secs(5), "the task was not begun");
            std::thread::sleep(Duration::from_millis(20));
        }
        let deck = Device::attach(&service, "deck");
        let line = deck.until(|d| match d {
            Down::Notice { line } => Some(line.clone()),
            Down::Chat(c) if c.is_task() => panic!("the task's chat was shown as the conversation"),
            Down::Answering { .. } | Down::Told { .. } => panic!("the task was shown as an answer: {d:?}"),
            _ => None,
        });
        assert_eq!(line, "post: Two new letters.");
        Chat { id: Chat::of_task(22), ..Default::default() }.forget();
    }

    /// **A task goes by the settings that came, not by how the buddy last asked here** (2026-12-27):
    /// the model was changed on the device while it was apart from this host, its settings came as
    /// it linked -- and the task that waited was asked of the model from before, which a host that
    /// had not been started since still had from their last request.
    #[test]
    fn a_task_goes_by_the_settings_that_came_not_by_how_the_buddy_last_asked() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let _ = store::change_waiting(|all| all.clear());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let model = |name: &'static str| {
            let asked = asked.clone();
            let mut ai = AiSettings::default();
            ai.hemera = stand_in(move |_| {
                asked.lock().unwrap().push(name);
                vec![(0, "Done.".into())]
            });
            ai.models.everyday = "a-small-model".into();
            ai.models.larger = String::new();
            ai
        };
        let (before, since) = (model("before"), model("since"));
        // As they last asked here; and what the device brought, kept and said to have come.
        service.state.lock().unwrap().last = Some((Settings::default(), before, None, String::new()));
        since.save(&store::shared()).unwrap();
        service.settings_are_here(0, true);
        service.do_task(store::Reminder { id: 23, text: "post".into(), task: "Look for new letters.".into(), due: store::now(), ..Default::default() });
        let began = Instant::now();
        while service.state.lock().unwrap().answering.is_some() {
            assert!(began.elapsed() < Duration::from_secs(30), "the task's turn did not end");
            std::thread::sleep(Duration::from_millis(50));
        }
        let asked = asked.lock().unwrap().clone();
        let _ = std::fs::remove_file(store::shared().join("ai.json"));
        Chat { id: Chat::of_task(23), ..Default::default() }.forget();
        assert!(!asked.is_empty() && asked.iter().all(|of| *of == "since"), "asked of {asked:?}");
    }

    /// **A task that broke off is not begun as if nothing of it had been done** (2026-12-27): hemera
    /// gone after it had done half -- a letter sent, a reminder set --, it was tried again a quarter
    /// of an hour later with no word of that, and did it all a second time.
    #[test]
    fn a_task_tried_again_knows_what_was_done_before_it_broke_off() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let _ = store::change_waiting(|all| all.clear());
        let (server, heard) = stand_in_replies(|body| {
            let last = last_said(body);
            if last.contains("Set me a reminder to call Ana") {
                let call = json!({"index": 0, "id": "r1", "function": {"name": "set_reminder", "arguments": "{\"in_minutes\": 90, \"text\": \"call Ana\"}"}});
                Reply::Events(vec![(0, json!({"choices": [{"delta": {"tool_calls": [call]}}]}))])
            } else {
                // Gone: nothing of an answer.
                Reply::Whole(0, json!({}))
            }
        });
        let mut ai = AiSettings::default();
        ai.hemera = server;
        ai.models.everyday = "a-small-model".into();
        ai.models.larger = String::new();
        service.state.lock().unwrap().last = Some((Settings::default(), ai, None, String::new()));
        let task = store::Reminder { id: 21, text: "Ana".into(), task: "Set me a reminder to call Ana.".into(), due: store::now(), ..Default::default() };
        for _ in 0..2 {
            service.do_task(task.clone());
            let began = Instant::now();
            while service.state.lock().unwrap().answering.is_some() {
                assert!(began.elapsed() < Duration::from_secs(30), "the task's turn did not end");
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        // The first request of the second try has what the first did, and that it broke off.
        let bodies: Vec<String> = heard.lock().unwrap().iter().map(|h| h.body.clone()).collect();
        let again = bodies.iter().rev().find(|b| last_said(b).contains("Set me a reminder to call Ana")).unwrap();
        assert!(again.contains("set a reminder for"), "not told what was done: {again}");
        assert!(last_said(again).contains("broke off"), "{}", last_said(again));
        Chat { id: Chat::of_task(21), ..Default::default() }.forget();
    }

    /// **What a private pal is told stays out of the host's log too** (2026-12-27): only the device
    /// kept to it; the mind, on the host, wrote there what waits for a yes, what was done on one --
    /// the words typed, the mail's -- and the reminders.
    #[test]
    fn a_private_pals_words_stay_out_of_the_hosts_log() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let server = stand_in(|_| vec![(0, "Hello.".into())]);
        let deck = Device::attach(&service, "deck");
        let own = format!("made-up-private-{}", std::process::id());
        std::fs::create_dir_all(crate::pack::dir_of(&own)).unwrap();
        std::fs::write(crate::pack::dir_of(&own).join("pal.json"), "{\"name\": \"Mira\", \"private\": true}").unwrap();
        for (pal, private) in [(own.as_str(), true), ("", false), ("one-that-is-not-there", true)] {
            let Up::Ask(mut asked) = ask(1, &Chat { pal: pal.into(), ..Chat::new() }, "hello there my friend", &server) else { unreachable!() };
            asked.settings.pal = pal.into();
            service.heard(deck.link, Up::Ask(asked));
            assert_eq!(deck.done(), "Hello.");
            assert_eq!(store::private(), private, "{pal:?}");
        }
        store::set_private(false);
        let _ = std::fs::remove_dir_all(crate::pack::dir_of(&own));
    }

    /// **A task is done as the pal it was set with** (2026-12-27): `Reminder` did not say which, and it
    /// ran as the pal last talked with -- told what the other was told, in the first one's chat and
    /// with that one's history.
    #[test]
    fn a_task_is_done_as_the_pal_it_was_set_with_in_that_pals_chat() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let _ = store::change_waiting(|all| all.clear());
        let made = |name: &str| {
            let folder = format!("made-up-{name}-{}", std::process::id());
            let dir = crate::pack::dir_of(&folder);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("pal.json"), json!({"name": name, "persona": format!("You are {name}, who knows the secret of {name}."), "model": format!("model-of-{name}")}).to_string()).unwrap();
            folder
        };
        let (mira, juno) = (made("Mira"), made("Juno"));
        let (server, heard) = stand_in_replies(|body| {
            let last = last_said(body);
            if last.contains("look for letters every day") {
                let call = json!({"index": 0, "id": "t1", "function": {"name": "do_later", "arguments": "{\"in_minutes\": 90, \"repeat\": \"daily\", \"what\": \"Look for new letters.\"}"}});
                Reply::Events(vec![(0, json!({"choices": [{"delta": {"tool_calls": [call]}}]}))])
            } else if last.contains("A scheduled task") {
                Reply::Events(vec![(0, words("Two new letters."))])
            } else {
                Reply::Events(vec![(0, words("Fine."))])
            }
        });
        // The room's AI settings, as every machine has them: what a pal not talked with now goes by.
        let mut room = AiSettings::default();
        room.hemera = server.clone();
        room.models.everyday = "a-small-model".into();
        std::fs::write(store::shared().join("ai.json"), serde_json::to_string(&json!({"hemera": server, "models": {"everyday": "a-small-model", "larger": ""}})).unwrap()).unwrap();
        let deck = Device::attach(&service, "deck");
        let ask_as = |tag: u64, pal: &str, name: &str, text: &str| {
            let Up::Ask(mut asked) = ask(tag, &Chat { pal: pal.into(), ..Chat::new() }, text, &server) else { unreachable!() };
            asked.settings = crate::pack::Pack::load(pal).unwrap().over(&Settings { pal: pal.into(), ..Settings::default() });
            assert_eq!(asked.settings.name, name);
            Up::Ask(asked)
        };
        service.heard(deck.link, ask_as(1, &mira, "Mira", "look for letters every day"));
        assert_eq!(deck.done(), "Fine.");
        let task = store::reminders().into_iter().find(|r| !r.task.is_empty()).expect("the task");
        assert_eq!(task.pal.as_deref(), Some(mira.as_str()));
        // The other pal is talked with, and then it is time.
        service.heard(deck.link, ask_as(2, &juno, "Juno", "how are you today my friend"));
        assert_eq!(deck.done(), "Fine.");
        let run = |id: u64| {
            store::change_reminders(|all| all.iter_mut().filter(|r| r.id == id).for_each(|r| r.due = store::now())).unwrap();
            let line = deck.until(|d| match d {
                Down::Notice { line } => Some(line.clone()),
                _ => None,
            });
            assert_eq!(line, "Look for new letters: Two new letters.");
            heard.lock().unwrap().iter().rev().map(|h| h.body.clone()).find(|b| last_said(b).contains("A scheduled task")).unwrap()
        };
        let body = run(task.id);
        assert!(body.contains("secret of Mira") && !body.contains("Juno"), "{body}");
        assert!(body.contains("\"model\":\"model-of-Mira\""), "its own model");
        let chat = Chat::load(&Chat::of_task(task.id)).unwrap();
        assert_eq!((chat.pal.as_str(), chat.said.len()), (mira.as_str(), 2));
        // An older end wrote the list anew, and dropped whose it is: its chat says so still.
        store::change_reminders(|all| all[0].pal = None).unwrap();
        let body = run(task.id);
        assert!(body.contains("secret of Mira") && !body.contains("Juno"), "{body}");
        // Neither says: as before, the pal last talked with -- and the chat is that one's.
        store::change_reminders(|all| all.push(store::Reminder { id: 90, text: "Look for new letters".into(), task: "Look for new letters.".into(), due: store::now() + 9000, ..Default::default() })).unwrap();
        let body = run(90);
        assert!(body.contains("secret of Juno") && !body.contains("Mira"), "{body}");
        assert_eq!(Chat::load(&Chat::of_task(90)).unwrap().pal, juno);
        // Its pal gone from the pals: not done as another, and said.
        let _ = std::fs::remove_dir_all(crate::pack::dir_of(&mira));
        let asked = heard.lock().unwrap().len();
        store::change_reminders(|all| all.iter_mut().filter(|r| r.id == task.id).for_each(|r| r.due = store::now())).unwrap();
        let line = deck.until(|d| match d {
            Down::Notice { line } => Some(line.clone()),
            _ => None,
        });
        assert!(line.starts_with("Look for new letters: not done"), "{line}");
        assert_eq!(heard.lock().unwrap().len(), asked, "asked of a model all the same");
        assert!(store::reminders().iter().find(|r| r.id == task.id).is_some_and(|r| r.due > store::now() && r.claimed_by.is_empty()));
        let _ = std::fs::remove_dir_all(crate::pack::dir_of(&juno));
        let _ = std::fs::remove_file(store::shared().join("ai.json"));
        for id in [task.id, 90] {
            Chat { id: Chat::of_task(id), ..Default::default() }.forget();
        }
    }

    /// **What one pal asked is not answered to another** (2026-12-27): a question of Mira's that had
    /// waited, answered while Juno was open, went into Juno's chat as her own words, and to her model.
    #[test]
    fn the_answer_to_a_question_of_another_pals_is_not_given_to_this_one() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let _ = store::change_waiting(|all| all.clear());
        let (server, heard) = stand_in_replies(|_| Reply::Events(vec![(0, words("Fine."))]));
        let mira = format!("made-up-asker-{}", std::process::id());
        std::fs::create_dir_all(crate::pack::dir_of(&mira)).unwrap();
        std::fs::write(crate::pack::dir_of(&mira).join("pal.json"), "{\"name\": \"Mira\"}").unwrap();
        let hers = Chat { pal: mira.clone(), ..Chat::new() };
        hers.save().unwrap();
        let id = store::wait_for_buddy(store::Waiting { kind: "question".into(), text: "Shall I answer the bank?".into(), chat: hers.id.clone(), ..Default::default() }).unwrap();
        let deck = Device::attach(&service, "deck");
        let answer = |pal: &str, chat: &Chat| {
            let Up::Ask(mut asked) = ask(4, chat, "yes, tell them", &server) else { unreachable!() };
            asked.settings.pal = pal.into();
            asked.answers = Some(id);
            Up::Ask(asked)
        };
        let his = Chat::new();
        service.heard(deck.link, answer("", &his));
        // Nothing asked; told whose it is, and it waits on.
        assert_eq!(deck.done(), "");
        let line = deck.until(|d| match d {
            Down::Reply { line } => Some(line.clone()),
            _ => None,
        });
        assert!(line.contains("Mira"), "{line}");
        assert!(heard.lock().unwrap().iter().all(|h| h.body.is_empty()) && Chat::load(&his.id).is_none());
        assert_eq!(store::waiting().len(), 1);
        // With her, it is answered.
        service.heard(deck.link, answer(&mira, &hers));
        assert_eq!(deck.done(), "Fine.");
        assert!(heard.lock().unwrap().iter().any(|h| h.body.contains("Shall I answer the bank?")) && store::waiting().is_empty());
        let _ = std::fs::remove_dir_all(crate::pack::dir_of(&mira));
        hers.forget();
    }

    /// **What another pal was told to do, and reported, is not this one's to read** (2026-12-27):
    /// `list_reminders` gave every pal the whole list, a private pal's tasks and their reports in it.
    #[test]
    fn the_list_of_reminders_gives_a_pal_no_other_pals_tasks_words() {
        let _rig = Rig::start("host");
        let folder = |name: &str| format!("made-up-{name}-{}", std::process::id());
        for (name, private) in [("lister", false), ("open", false), ("secret", true)] {
            std::fs::create_dir_all(crate::pack::dir_of(&folder(name))).unwrap();
            std::fs::write(crate::pack::dir_of(&folder(name)).join("pal.json"), json!({"name": name, "private": private}).to_string()).unwrap();
        }
        let of = |id: u64, pal: &str, task: bool| store::Reminder { id, text: format!("title {id}"), task: if task { format!("do {id}") } else { String::new() }, last_run: 9, last_report: format!("report {id}"), due: store::now() + 9000, pal: Some(folder(pal)), ..Default::default() };
        store::change_reminders(|all| all.extend([of(1, "lister", true), of(2, "open", true), of(3, "open", false), of(4, "secret", true), of(5, "secret", false)])).unwrap();
        let (ask, _asks) = channel();
        let room = Room { ask, wake: Arc::new(|| {}), clock: Default::default(), pal: folder("lister"), stopped: None };
        let list = crate::tools::run(&spatiand_voice::chat::ToolCall { id: "1".into(), name: "list_reminders".into(), arguments: "{}".into() }, &room).content;
        for (words, given) in [("title 1", true), ("do 1", true), ("report 1", true), ("title 2", true), ("do 2", false), ("report 2", false), ("title 3", true), ("title 4", false), ("do 4", false), ("report 4", false), ("title 5", false), ("open", true), ("secret", false)] {
            assert_eq!(list.contains(words), given, "{words}: {list}");
        }
        // Each is in it all the same, to be told of and cancelled by its number.
        assert_eq!(serde_json::from_str::<serde_json::Value>(&list).unwrap()["reminders"].as_array().unwrap().len(), 5);
        store::change_reminders(|all| all.clear()).unwrap();
        for name in ["lister", "open", "secret"] {
            let _ = std::fs::remove_dir_all(crate::pack::dir_of(&folder(name)));
        }
    }

    /// **What waited for the buddy is said where they are, once** (2026-12-27): every device was told
    /// all that waits as it linked and as it changed, and each says the first of it aloud -- the phone
    /// and the Mac one over the other in the morning, and with the first answered at the desk, the next
    /// was said by the one in the other room. And one that links while another is saying an answer is
    /// told so before it is told what waits.
    #[test]
    fn what_waits_is_told_to_the_device_the_buddy_is_at() {
        let rig = Rig::start("host");
        let service = rig.service.clone();
        let _ = store::change_waiting(|all| all.clear());
        for text in ["A film or music?", "Shall I answer the bank?"] {
            store::wait_for_buddy(store::Waiting { kind: "question".into(), text: text.into(), ..Default::default() }).unwrap();
        }
        // What a device was last told waits, and whether that was after it was told another speaks.
        let told = |device: &Device| -> Option<(Vec<String>, bool)> {
            std::thread::sleep(Duration::from_millis(100));
            let (mut last, mut elsewhere) = (None, false);
            for d in device.got.try_iter() {
                match d {
                    Down::Elsewhere { saying } => elsewhere = saying,
                    Down::Waiting { items } => last = Some((items.iter().map(|w| w.text.clone()).collect(), elsewhere)),
                    _ => {}
                }
            }
            last
        };
        let both = vec!["A film or music?".to_string(), "Shall I answer the bank?".to_string()];
        let phone = Device::attach_with(&service, "phone", false);
        assert_eq!(told(&phone), Some((both.clone(), false)));
        // The Mac links after it: the buddy is at the phone.
        let mac = Device::attach_with(&service, "mac", false);
        assert_eq!(told(&mac), None, "said at two devices at once");
        // They go to it: shown there now, and once.
        for _ in 0..2 {
            service.heard(mac.link, Up::Here { glasses: false, utc_offset: None });
            service.heard(phone.link, Up::Here { glasses: false, utc_offset: None });
        }
        service.heard(mac.link, Up::Here { glasses: false, utc_offset: None });
        assert_eq!((told(&mac), told(&phone)), (Some((both, false)), None));
        // Read at the Mac: the next is said there, and by the phone only once they are there.
        let first = store::waiting()[0].id;
        service.heard(mac.link, Up::Seen { id: first });
        let next = vec!["Shall I answer the bank?".to_string()];
        assert_eq!((told(&mac), told(&phone)), (Some((next.clone(), false)), Some((vec![], false))));
        service.heard(phone.link, Up::Here { glasses: false, utc_offset: None });
        assert_eq!(told(&phone), Some((next.clone(), false)));
        // The glasses put on, a Deck links while the phone still says its story.
        for gone in [mac.link, phone.link] {
            service.detach(gone);
        }
        let server = stand_in(|_| vec![(0, "Once upon a time there was a small robot who lived by the sea.".into())]);
        let phone = Device::attach_can(&service, "phone", false, crate::link::DEVICE_CAN.iter().map(|c| c.to_string()).collect());
        service.heard(phone.link, ask(1, &Chat::new(), "tell me a story please", &server));
        phone.done();
        let deck = Device::attach_telling(&service, "deck");
        assert_eq!(told(&deck), Some((next, true)), "not told that the phone is speaking");
        let _ = store::change_waiting(|all| all.clear());
    }
}
