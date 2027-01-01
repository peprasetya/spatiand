//! SpatiPal: Spatiand's assistant (`docs/ai-integrations.md`).
//!
//! A voice, ears and hands in the room. It hears its name ("Hei Spati, ..."), answers aloud from
//! where its figure stands, and does what it is asked with the room's windows as the buddy
//! would -- reads them, looks at them, clicks, scrolls, types -- through the room's assistant
//! protocol, which the room opens to this process alone. The everyday model is a small one; what
//! needs thought it hands to a larger one, which thinks out loud if the buddy likes.
//!
//! ```text
//! spatipal                    its window: the chats, and its settings
//! spatipal --background       no window: how the room starts it when it is switched on
//! ```
//!
//! One process at a time: started again, it asks the one running to show its window, and goes.

mod ears;
mod host;
mod sign_in;
mod ui;
mod voice;
mod work;

use spatipal_core::{brain, moves, pack, store, warm, watch};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use spatiand_app::ai::AiSettings;
use spatiand_app::instance;
use spatiand_app::ui::{theme, Input, Painter};
use spatiand_app::{App, Event, WindowId};
use spatiand_voice::speech::Voice as Spoken;
use spatiand_voice::{Hemera, VoiceSettings};

use brain::Told;
use spatipal_core::link::{self, Down, Up};
use spatipal_core::memory::Memory;
use ears::{Conversation, Ear, Ears, Heard};
use store::{Chat, Said, Settings};
use ui::{Answering, Page, View, Want, Window};
use voice::Voice;

const APP_ID: &str = "id.prasetya.spatiand.spatipal";
const WINDOW: (u32, u32) = (1500, 1000);
/// How long after the room's microphone failed it is asked for again.
const LISTEN_AGAIN: Duration = Duration::from_secs(30);
/// What follows "The settings in assistant.json could not be read."
const UNREAD: &str = "The usual ones are used for now, and nothing is saved over them.";
/// How long what waits for a yes is shown: as long as the brain keeps it.
const HELD_SHOWN: Duration = Duration::from_secs(180);
/// How long after this window last asked anything the model is given what its requests begin
/// with to read ahead (`Pal::warm`): no conversation is going on by then.
const PRIME_AFTER: Duration = Duration::from_secs(600);
/// The trouble line when the brain's thread has gone.
/// Said when the host that was answering can no longer be reached.
const HOST_GONE: &str = "The host that was answering is out of reach. What it had said is kept.";
/// The owner, 2026-12-19: "No host available, spatipal disabled. I will not make local ai,
/// especially on beam-pro." The mind is a host's and nowhere else.
const NO_HOST: &str = "None of your hosts is on. SpatiPal's mind is kept by a host: start Spatiand's host on one of your computers.";
/// Beside its name in place of "listening for its name", while nothing said is written down.
const UNHEARD: &str = "cannot hear you \u{2014} what is said could not be written down";
/// How long the room keeps the card up (`crate::assist::notice` there).
const CARD_UP: Duration = Duration::from_secs(60);
/// Presses and keys in the window tell the hosts that the buddy is here (`Up::Here`) at most this
/// often: a word for every key typed would be a message each.
const HERE_EVERY: Duration = Duration::from_secs(5);

/// A request asked with `link::Ask::route` (`Pal::moving`): its number, its words, how they were
/// spoken, and the chat it was put in.
struct Moving {
    tag: u64,
    text: String,
    spoken: Option<(Instant, bool)>,
    chat: String,
}

struct Pal {
    app: App,
    window: Option<WindowId>,
    painter: Option<Painter>,
    size: (u32, u32),
    ready: bool,
    dirty: bool,
    ui: Window,
    /// The settings as used: the pal's (`pack`) over SpatiPal's own.
    settings: Settings,
    /// SpatiPal's own, as kept in `assistant.json`: the built-in pal's name, personality, figure and voice
    /// among them.
    saved: Settings,
    /// The pal it is -- the built-in one, or the one chosen -- and the pals installed.
    pack: pack::Pack,
    pals: Vec<String>,
    /// What the pal keeps in its memory, and its last changes, as the settings show them.
    remembers: String,
    memory: Vec<ui::MemoryLine>,
    /// The buddy's services as the host last said them.
    services: Vec<spatipal_core::mcp::Shown>,
    /// SpatiMesh's profiles, read when the settings open: whose browser signs in to a service.
    profiles: Vec<spatiand_app::browser::Profile>,
    /// A sign-in to a service with the browser, asked of the host: the profile to open its
    /// address in, when the host says it.
    signing_in: Option<(String, Option<String>)>,
    /// What the browser came back with (`sign_in::listen`): a code and its state.
    came_back: (std::sync::mpsc::Sender<(String, String)>, std::sync::mpsc::Receiver<(String, String)>),
    /// The folders of the pal's files and of the reminders, watched: a change wakes the window.
    folders: watch::Folders,
    /// A move being made from words (`crate::moves`).
    /// Moves being made, each on a thread of its own, in the order asked.
    making: Vec<moves::Making>,
    /// The room's AI settings, which more than one app uses: hemera, the models, dictation's
    /// languages and words. Read again whenever the SDK says they changed.
    ai: AiSettings,
    chats: Vec<Chat>,
    /// The chat open, by its id: the list is sorted again whenever it is read.
    current: Option<String>,
    answering: Option<Answering>,
    look: bool,
    trouble: Option<(String, Instant)>,
    /// What waits for the buddy's yes, in the brain's words, and since when: shown in the
    /// window with Yes and No for as long as the brain keeps it (three minutes), and gone with
    /// the next thing asked, which settles it there one way or another.
    held: Option<(Vec<String>, Instant)>,
    voice: Voice,
    /// The question shown over the field -- the pal's, or what waited for the buddy on the host
    /// -- and what else waits there.
    asking: Asking,
    /// The turn being answered was asked aloud: what goes wrong with it is said aloud too.
    turn_spoken: bool,
    /// What it asked that waits for an answer, as the ears were last told (`tend_awaiting`):
    /// since when, whether it was asked aloud, and when its asking was heard out, once it was.
    awaited: Option<(Instant, bool, Option<Instant>)>,
    /// Its answer asked for again, in the clear, after only its own words came back over its
    /// voice (`Awaits::again`): for the asking since the first, when. Once an asking at most, so
    /// that an echo of its own asking cannot have it ask again and again.
    again: Option<(Instant, Instant)>,
    /// The host's model thinks with the tone in the turn it answers here, as it last said
    /// (`Down::Thinking`): the tone is off while that turn asks the buddy, and back after.
    tone: bool,
    /// The next turn asked is the answer to this one of them.
    answers: Option<u64>,
    /// The request being asked with `link::Ask::route`, sorted by the host beside its answer: what
    /// is needed to ask it again in the chat the host says it belongs in (`Down::Routed`).
    moving: Option<Moving>,
    /// The request being asked again where the host said it belongs: it goes on in the chat
    /// open, and is not sorted again.
    moved: bool,
    /// The buddy has just chosen the chat themselves ("+", or one in the list): the next request
    /// goes on in it, and is not sorted elsewhere.
    chose: bool,
    /// The question of the turn a host is answering here, by the turn's number, its chat and its
    /// words, until the host has shown that it kept it (`Down::Chat`). A turn over with nothing of
    /// it whose question no host kept -- the same words asked from another device a moment before
    /// -- takes it out of the chat again: this window does not keep the chat a host has.
    unconfirmed: Option<(u64, String, String)>,
    /// The chats deleted here this session, by id, with the first thing said in each: what a host
    /// still sends of one is not taken ([`deleted_here`]).
    forgotten: std::collections::HashMap<String, Option<Said>>,
    /// When the hosts were last told that the buddy is here (`Up::Here`) for what they did in the
    /// window: told again only [`HERE_EVERY`] after.
    here_at: Option<Instant>,
    /// The room's answers to what was said to a host (`to_host`).
    host_sent: (Sender<String>, Receiver<String>),
    /// **What each host sent this device to say on its link, and what it was told of that**
    /// (`link::Up::Spoken`): the host's answer for another device waits while this voice says its
    /// own ([`Pal::tell_spoken`]).
    says_from: std::collections::HashMap<String, (u64, u64)>,
    /// **Another device is saying something now**, as the host that holds the session last said
    /// (`link::Down::Elsewhere`); and the "Yes?" to its name that waits for it to be done
    /// ([`Pal::yes_when_quiet`]).
    elsewhere: bool,
    yes_waits: bool,
    /// The hosts linked, of which one may keep the mind instead (`crate::host`).
    hosts: host::Hosts,
    room_asks: Receiver<(String, Sender<String>)>,
    /// Where the room is asked from another thread, or for a host.
    asks: Sender<(String, Sender<String>)>,
    ears: Option<Ears>,
    heard_tx: Sender<Heard>,
    heard: Receiver<Heard>,
    conversation: Arc<Conversation>,
    /// What the ears are doing.
    ear: Ear,
    /// When hemera was last asked to have the models ready.
    warmed: Option<Instant>,
    /// When to ask hemera again, the settings having changed what it needs ready: a moment
    /// after the last change, so that stepping through the models warms only the one stopped at.
    warm_due: Option<Instant>,
    /// Listening has just begun: the small model reads what its requests begin with, the next
    /// time it is warmed (`warm`).
    prime_due: bool,
    /// When this window last asked a turn of its host: within [`PRIME_AFTER`] of it, nothing is
    /// read ahead (`warm`).
    asked_at: Option<Instant>,
    /// Whether its voice was busy when the window was last drawn.
    drawn_speaking: bool,
    /// When to ask the room for its microphone again, after it would not give it.
    listen_again: Option<Instant>,
    /// The room would not give its microphone: not listening, whatever the setting says, until
    /// it is asked for again (the microphone's button, the setting changed, opened again after
    /// being dismissed). Kept apart from the setting, which is the buddy's and is what is saved.
    deaf: bool,
    /// Another application is using the microphone, unmuted: its name. The room gives none of
    /// it meanwhile, and what was heard just before is not taken either.
    mic_by: Option<String>,
    /// The line that says so, in place of "listening".
    mic_in_use: Option<String>,
    /// What is said cannot be written down, so nothing is heard for as long as the ears are on:
    /// hemera is out of reach, or refuses (`Heard::Unwritten`).
    unwritten: bool,
    /// When the room's card was last given a line of its own ([`Pal::card`]).
    card_at: Option<Instant>,
    name: Arc<Mutex<String>>,
    /// Wakes the window's thread from any other: the SDK's ([`App::waker`]), which `wait` sleeps on.
    waker: spatiand_app::Waker,
    /// Where later starts in this room ask it for its window (`spatiand_app::instance`).
    listener: Option<instance::Listener>,
    /// When the window's thread was last to wake by itself, with nothing happening: it is drawn
    /// again once that has come (a line that was shown for a while goes).
    due_at: Option<Instant>,
    voices: Vec<String>,
    characters: Vec<String>,
    /// hemera's voices, as they come.
    lists: Receiver<Vec<String>>,
    lists_tx: Sender<Vec<String>>,
    /// hemera's models that make things (`spatipal_core::make`), fetched with the voices.
    makers: Vec<(spatipal_core::make::Kind, String)>,
    makers_rx: Receiver<Vec<(spatipal_core::make::Kind, String)>>,
    makers_tx: Sender<Vec<(spatipal_core::make::Kind, String)>>,
    /// A picture, a video or an object being made: what is said of it beside the name, and
    /// what its thread says as it goes.
    crafting: Option<String>,
    /// The pal has pointed something out for the buddy to press (`show_where`), and the room
    /// has it up.
    pointed: bool,
    /// The buddy pressed it: the pal is told, as soon as it is not still answering.
    pressed_due: bool,
    /// A picture made is there, at this place: the pal is asked to look at it, as the next turn.
    ready_due: Option<String>,
    /// How many pictures in a row the pal was asked to look at with nothing from the buddy between.
    looked_alone: u8,
    made_rx: Receiver<Crafting>,
    made_tx: Sender<Crafting>,
    /// Told to go: it does once it has finished speaking.
    leaving: bool,
    /// It went, but is switched on, so stays for its reminders: silent and unseen until opened.
    away: bool,
    /// What the figure was last told it is doing, and when the last answer finished (it smiles
    /// once it is heard out).
    state: &'static str,
    finished_at: Option<Instant>,
    /// The kind of work it is at, and as the figure was last told it.
    work: work::Work,
    work_told: &'static str,
    /// When it was last asked something, or last said or did something: a pose or a face held
    /// longer than `pack::HELD_FOR` since is let go. `None`: longer ago than can be told.
    stirred: Option<Instant>,
    /// When the buddy last spoke over it, and what it had been saying: what is heard next is
    /// checked against that.
    interrupted: Option<(Instant, String)>,
}

/// What the window is lent to draw from: built from the fields themselves, so that the app and
/// the window's own state can be borrowed beside it.
macro_rules! view {
    ($pal:expr) => {
        View {
            chats: &$pal.chats,
            current: $pal.current.as_ref().and_then(|id| $pal.chats.iter().position(|c| &c.id == id)),
            answering: $pal.answering.as_ref(),
            speaking: $pal.voice.busy(),
            settings: &$pal.settings,
            chosen: &$pal.saved.pal,
            listening: $pal.settings.hear_all && $pal.ears.is_some(),
            look: $pal.look,
            status: match $pal.crafting.as_ref().filter(|_| matches!($pal.state, "idle" | "listening" | "checking" | "attentive")).or($pal.mic_in_use.as_ref()) {
                None if $pal.ears.is_some() && $pal.unwritten && matches!($pal.state, "idle" | "checking") => UNHEARD,
                Some(line) if $pal.crafting.as_ref() == Some(line) || (($pal.settings.listening || $pal.settings.hear_all) && !$pal.deaf && matches!($pal.state, "idle" | "listening" | "checking" | "attentive" | "hearing" | "transcribing")) => line.as_str(),
                _ => status($pal.state, ($pal.settings.listening || $pal.settings.hear_all) && !$pal.deaf, $pal.settings.hear_all),
            },
            trouble: $pal.trouble.as_ref().filter(|(_, at)| at.elapsed() < Duration::from_secs(8)).map(|(t, _)| t.as_str()),
            held: $pal.held.as_ref().filter(|(_, at)| at.elapsed() < HELD_SHOWN).map(|(t, _)| t.as_slice()),
            question: $pal.asking.shown.as_ref().map(|q| ui::Asked { text: &q.text, choices: &q.choices, free: q.free, report: q.report() }),
            voices: &$pal.voices,
            characters: &$pal.characters,
            pack: &$pal.pack,
            pals: &$pal.pals,
            remembers: &$pal.remembers,
            memory: &$pal.memory,
            makers: &$pal.makers,
            services: &$pal.services,
            profiles: &$pal.profiles,
        }
    };
}

/// A question the pal asks the buddy (`ask_buddy`), or something that waited for them on the
/// host while they were out of the room.
struct Question {
    text: String,
    choices: Vec<String>,
    free: bool,
    from: Asker,
    /// When it was put up: a few words said without its name soon after its asking ended are
    /// heard as the answer (`ears::Conversation::set_awaiting`).
    at: Instant,
}

enum Asker {
    /// A turn being answered on a host, which waits on it: the host, and its number for the
    /// asking (`Down::Room`). Answered to that host (`Up::Room`) however long the buddy takes:
    /// relayed as the room's own asks are, it had their fifteen seconds -- then the host was told
    /// "the room did not answer" while the question stayed up and its answer went nowhere, and
    /// the next turn's asks of the room waited behind it (the review of 2026-12-22).
    Host { host: String, id: u64 },
    /// What waited on the host (`store::Waiting`): its number, its chat, its kind.
    Waited { id: u64, chat: String, kind: String },
}

/// What a host is told for a question that was a turn's, when it is let go.
const SKIPPED: &str = "{\"skipped\":true}";
/// A choice's number in words, from one, as counted: the choice that is that number, if there is
/// one, else the one in that place ([`number_said`]).
const COUNTED: &[&[&str]] = &[&["one", "satu"], &["two", "dua"], &["three", "tiga"], &["four", "empat"]];
/// A choice's place in words, from the first: always the place.
const PLACES: &[&[&str]] = &[&["first", "1st", "pertama", "kesatu"], &["second", "2nd", "kedua"], &["third", "3rd", "ketiga"], &["fourth", "4th", "keempat"]];
/// At most this many words name a choice inside them ("music, I think"): more is a sentence of its
/// own, whatever word of it is a choice's ([`Question::choice`]).
const NAMED_IN: usize = 6;

impl Question {
    fn report(&self) -> bool {
        matches!(&self.from, Asker::Waited { kind, .. } if kind != "question")
    }

    /// A turn waits on it: whatever the buddy says next is its answer.
    fn of_turn(&self) -> bool {
        matches!(self.from, Asker::Host { .. })
    }

    /// The choice `said` names, if it names one: the choice itself, or its number ("2", "two",
    /// "the second one", "dua", "yang kedua"); a yes or a no in their own words ("yes please",
    /// "nggak") for the choice that is one; or the one choice a few words name ("music, I
    /// think"). `said` as it is judged ([`as_judged`]).
    fn choice(&self, said: &str) -> Option<String> {
        let heard = plain_words(said).join(" ");
        if heard.is_empty() {
            return None;
        }
        let plain = |c: &String| plain_words(c).join(" ");
        if let Some(choice) = self.choices.iter().find(|c| plain(c) == heard) {
            return Some(choice.clone());
        }
        // **A number counted is first the choice that is that number** (the review of
        // 2026-12-22): with the choices 2, 3 and 4, "two" was the second of them -- 3. Else, and
        // said as a place ("the second one"), the choice in that place.
        if let Some((n, counted)) = number_said(said) {
            let that = self.choices.iter().find(|c| counted && is_number(&plain(c), n));
            if let Some(choice) = that.or_else(|| self.choices.get(n.checked_sub(1)?)) {
                return Some(choice.clone());
            }
        }
        if let Some(yes) = brain::agrees(said) {
            if let Some(choice) = self.choices.iter().find(|c| brain::agrees(c) == Some(yes)) {
                return Some(choice.clone());
            }
        }
        // **One choice named inside a few words, and never a yes or a no** (the review of
        // 2026-12-22): "Pixel, I have no idea what time it is" answered a Yes-or-No question
        // "No" by its "no". A sentence is no choice, and a yes or a no is chosen only by being
        // one (`brain::agrees`, above), not by a word of it anywhere.
        if heard.split(' ').count() > NAMED_IN {
            return None;
        }
        let named: Vec<&String> = self.choices.iter().filter(|c| brain::agrees(c).is_none() && !plain(c).is_empty() && format!(" {heard} ").contains(&format!(" {} ", plain(c)))).collect();
        (named.len() == 1).then(|| named[0].clone())
    }

    /// Their answer: the choice they named, else their own words as they are -- free or not,
    /// the model reads them. (Words that were no choice were refused, "Choose one of the answers
    /// shown", and a yes said otherwise than as the button has it was no answer: the owner's
    /// "yes" by voice, 2026-12-21, and the review of 2026-12-22.) `name`: the pal's.
    fn answer(&self, said: &str, name: &str) -> String {
        self.choice(&as_judged(said, name)).unwrap_or_else(|| said.trim().to_string())
    }

    /// Whether a few words heard without its name answer it (`ears::Heard::Reply`): a choice, or
    /// a yes or a no -- not any words at all, as typed ones are.
    fn answered_by(&self, said: &str, name: &str) -> bool {
        let judged = as_judged(said, name);
        self.choice(&judged).is_some() || brain::agrees(&judged).is_some()
    }

    /// Whether its choices are a plain yes and no.
    fn yes_or_no(&self) -> bool {
        let agreeing: Vec<Option<bool>> = self.choices.iter().map(|c| brain::agrees(c)).collect();
        self.choices.len() == 2 && agreeing.contains(&Some(true)) && agreeing.contains(&Some(false))
    }

    /// What is said aloud: the question, and after it its choices, unless they are a plain yes
    /// and no -- heard and not seen, "A film or music?" is answered "the second", or by name.
    fn spoken(&self) -> String {
        let Some((last, others)) = self.choices.split_last().filter(|(_, others)| !others.is_empty() && !self.yes_or_no()) else { return self.text.clone() };
        let or = if looks_indonesian(&self.text) { "atau" } else { "or" };
        format!("{} {}, {or} {last}?", self.text.trim(), others.join(", "))
    }
}

/// The words of `text` as they are compared: lower case, without the marks around them.
fn plain_words(text: &str) -> Vec<String> {
    text.split_whitespace().map(|w| w.replace('\u{2019}', "'").trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase()).filter(|w| !w.is_empty()).collect()
}

/// **What was said, as it is judged an answer**: without the pal's own name -- "yes Pixel", "ya,
/// Pixel", "the second one, Pixel" -- which the window's yes and no (`brain::agrees`) and its
/// choices do not know (the mind's yes does), and without Whisper's notes of sounds ("(laughs)
/// Yes."): each made an answer none (the review of 2026-12-22). For judging only: an answer
/// that is no choice is passed on as it was said.
fn as_judged(said: &str, name: &str) -> String {
    brain::without_notes(&ears::without_name(said, name))
}

/// The number a choice is said by, when that is all that is said -- "2", "two", "the second
/// one", "number three", "dua", "yang kedua", "nomor tiga" -- and whether it is counted ("2",
/// "two", "dua": the choice that is that number, if one is) or a place ("second", "kedua").
fn number_said(said: &str) -> Option<(usize, bool)> {
    const WITH: &[&str] = &["the", "number", "nomor", "option", "choice", "pilihan", "yang", "please", "tolong", "dong", "deh", "aja", "saja"];
    let named = |names: &[&[&str]], word: &str| names.iter().position(|names| names.contains(&word)).map(|i| i + 1);
    let mut found = None;
    for word in plain_words(said) {
        if WITH.contains(&word.as_str()) {
            continue;
        }
        // "the second one": the one after a number is no number of its own.
        if word == "one" && found.is_some() {
            continue;
        }
        let n = word.parse::<usize>().ok().or_else(|| named(COUNTED, &word)).map(|n| (n, true)).or_else(|| named(PLACES, &word).map(|n| (n, false)))?;
        if found.replace(n).is_some() {
            return None;
        }
    }
    found
}

/// Whether a choice, in plain words, is the number `n`: its digits, or its name ("two", "dua").
fn is_number(choice: &str, n: usize) -> bool {
    choice == n.to_string() || COUNTED.get(n.wrapping_sub(1)).is_some_and(|names| names.contains(&choice))
}

/// Whether a question is put in Indonesian, for the word its choices are said with.
fn looks_indonesian(text: &str) -> bool {
    const WORDS: &[&str] = &["apa", "apakah", "mau", "atau", "yang", "kamu", "aku", "saya", "ini", "itu", "dengan", "untuk", "sekarang", "boleh", "bisa", "sudah", "belum", "mana", "kapan", "gimana", "bagaimana", "nanti", "besok", "malam"];
    plain_words(text).iter().any(|w| WORDS.contains(&w.as_str()))
}

/// What is asked of the buddy: the question shown over the field -- the pal's, which a turn
/// waits on, or one that waited for them on the host -- and what else waits there, to be shown
/// one at a time. What each change is to tell a host is given back, for the window to send.
#[derive(Default)]
struct Asking {
    shown: Option<Question>,
    /// What waits for the buddy on the host, as it last said, the one shown among them.
    waiting: Vec<store::Waiting>,
}

/// What a question settled is to tell, or to ask.
#[derive(Debug, PartialEq)]
enum Settled {
    /// To the host whose turn asked it (`Up::Room`): `{"answer": …}`, or [`SKIPPED`].
    Room { host: String, id: u64, answer: String },
    /// To the host that holds the session (`Up::Seen`): what waited was read, or let go.
    Seen(u64),
    /// The answer to a question that waited: asked as a turn of its own, in its chat.
    Answers { id: u64, chat: String, answer: String },
}

impl Asking {
    /// `question` shown. The one there gives way: a turn's is let go, as if the buddy had; one
    /// that waited goes back among the waiting, to be shown again when nothing else is asked
    /// (taken as seen, it was never shown again: the review of 2026-12-22).
    fn show(&mut self, question: Question) -> Option<Settled> {
        let gave_way = match self.shown.replace(question)?.from {
            Asker::Host { host, id } => Some(Settled::Room { host, id, answer: SKIPPED.into() }),
            Asker::Waited { .. } => None,
        };
        gave_way
    }

    /// A turn's question goes with its turn -- stopped, done, failed, its host gone (`host`:
    /// only that one's) -- and nothing is said: its host lets go of it with the turn
    /// (`service::State::cut`), or keeps it for the buddy when this device went. Shown on, what
    /// was said next was taken as its answer and sent to a turn that was no more (the owner,
    /// 2026-12-21). Whether one went.
    fn drop_turn(&mut self, host: Option<&str>) -> bool {
        let goes = matches!(&self.shown, Some(Question { from: Asker::Host { host: asker, .. }, .. }) if host.is_none_or(|h| h == asker));
        if goes {
            self.shown = None;
        }
        goes
    }

    /// The buddy's answer to the question shown, `said`, the pal called `name`: what it is to tell.
    fn answer(&mut self, said: &str, name: &str) -> Option<Settled> {
        let question = self.shown.take()?;
        let answer = question.answer(said, name);
        Some(match question.from {
            Asker::Host { host, id } => Settled::Room { host, id, answer: json!({ "answer": answer }).to_string() },
            Asker::Waited { id, chat, kind } => {
                self.waiting.retain(|w| w.id != id);
                if kind == "question" {
                    Settled::Answers { id, chat, answer }
                } else {
                    Settled::Seen(id)
                }
            }
        })
    }

    /// The question shown let go, if it is a turn's: told to be quiet, or Stop pressed. One that
    /// waited stays (`Pal::let_turn_question_go`).
    fn let_turn_go(&mut self) -> Option<Settled> {
        self.shown.as_ref().is_some_and(Question::of_turn).then(|| self.let_go()).flatten()
    }

    /// The question shown let go without an answer, or a report read.
    fn let_go(&mut self) -> Option<Settled> {
        Some(match self.shown.take()?.from {
            Asker::Host { host, id } => Settled::Room { host, id, answer: SKIPPED.into() },
            Asker::Waited { id, .. } => {
                self.waiting.retain(|w| w.id != id);
                Settled::Seen(id)
            }
        })
    }

    /// What waited on the host, the oldest first, to be shown: only when `free` -- nothing else
    /// asked, answered or waiting for a yes -- and nothing is shown.
    fn next(&self, free: bool) -> Option<Question> {
        if !free || self.shown.is_some() {
            return None;
        }
        let next = self.waiting.first()?;
        let text = if next.kind == "question" { format!("While you were away I wanted to ask: {}", next.text) } else { next.text.clone() };
        Some(Question { text, choices: next.choices.clone(), free: next.free, from: Asker::Waited { id: next.id, chat: next.chat.clone(), kind: next.kind.clone() }, at: Instant::now() })
    }

    /// What waits on the host, as it says now: one shown that waits no more (answered on
    /// another device) is taken down.
    fn waiting_now(&mut self, items: Vec<store::Waiting>) {
        self.waiting = items;
        if matches!(&self.shown, Some(Question { from: Asker::Waited { id, .. }, .. }) if !self.waiting.iter().any(|w| w.id == *id)) {
            self.shown = None;
        }
    }
}

/// What being spoken over stops, by what it is asking.
#[derive(Debug, PartialEq)]
enum Over {
    /// A turn waits on its question: the buddy is answering it. Only its voice stops; the turn
    /// goes on with what they say.
    Answering,
    /// What waits for a yes is shown, or a question that waited: they may be answering it. It
    /// stays, and what they say decides (`Pal::ask`); an answer being given stops.
    Awaited,
    /// Nothing is asked: the answer stops, and what waited for a yes is let go.
    All,
}

/// What speaking over it stops (`Heard::Interrupted`). The owner, 2026-12-21: "I replied my
/// voice... it does not answering the approval... so I need to press button" -- his "yes", said
/// as it was finishing its question, stopped the turn, and went to a question that was no more.
fn spoken_over(question: Option<&Question>, held_shown: bool) -> Over {
    match question {
        Some(q) if q.of_turn() => Over::Answering,
        Some(q) if !q.report() => Over::Awaited,
        _ if held_shown => Over::Awaited,
        _ => Over::All,
    }
}

/// **Whether what was said to it is being answered, for the ears** (`ears::Conversation::
/// set_answering`: of talk without its name they then take only a hush): a turn asked aloud -- **but
/// not while it waits on a question of its own asked aloud**. The turn goes on with what they say
/// next, in their own words (2026-12-27: "What shall I call it?" was answered by a yes, a no or a
/// choice only, and "the trip to Kyoto" was let go without a word).
fn being_answered(answering: bool, turn_spoken: bool, question: Option<&Question>, aloud: bool) -> bool {
    answering && turn_spoken && !(aloud && question.is_some_and(Question::of_turn))
}

/// What it asked that waits for an answer: the question shown -- a turn's, or one that waited
/// and is not a report -- or the yes or the no to what waits for one (the bar). **What waits for
/// a yes before a question that waited**, as the window shows them (`answers_question`); a
/// turn's question before both.
#[derive(Clone, Copy)]
enum Awaits<'a> {
    Question(&'a Question),
    Bar,
}

/// What waits for an answer now, if anything does.
fn awaits(question: Option<&Question>, held_shown: bool) -> Option<Awaits<'_>> {
    match question.filter(|q| !q.report()) {
        Some(q) if q.of_turn() || !held_shown => Some(Awaits::Question(q)),
        _ if held_shown => Some(Awaits::Bar),
        _ => None,
    }
}

impl Awaits<'_> {
    /// Whether `said`, as it is judged ([`as_judged`]), names an answer to it: a choice of the
    /// question's, or a yes or a no to the bar -- not just any words.
    fn named(&self, judged: &str) -> bool {
        match self {
            Awaits::Question(q) => q.choice(judged).is_some(),
            Awaits::Bar => brain::agrees(judged).is_some(),
        }
    }

    /// What it says for its answer to be said again, in the clear ([`Pal::heard`], over its
    /// voice): which one, for choices; yes or no, for the bar and a yes-or-no question; again,
    /// for words. In Indonesian when the question, or what it said last (`lately`), is.
    fn again(&self, lately: &str) -> &'static str {
        let indonesian = looks_indonesian(lately) || matches!(self, Awaits::Question(q) if looks_indonesian(&q.text));
        match (self, indonesian) {
            (Awaits::Question(q), false) if q.choices.is_empty() => "Sorry, say it again?",
            (Awaits::Question(q), true) if q.choices.is_empty() => "Maaf, bisa diulang?",
            (Awaits::Question(q), false) if !q.yes_or_no() => "Sorry, which one?",
            (Awaits::Question(q), true) if !q.yes_or_no() => "Maaf, yang mana?",
            (_, false) => "Sorry, yes or no?",
            (_, true) => "Maaf, ya atau tidak?",
        }
    }
}

/// Whether a few words heard without its name (`Heard::Reply`) are taken: only if they answer
/// what it asked -- a question shown, or what waits for a yes -- so that the room's talk is not
/// taken for an answer (the owner, 2026-12-21: it heard his talk with a friend). What waits for
/// a yes before a question that waited, as `answers_question` has it. `name`: the pal's.
fn takes_reply(question: Option<&Question>, held_shown: bool, text: &str, name: &str) -> bool {
    match awaits(question, held_shown) {
        Some(Awaits::Question(q)) => q.answered_by(text, name),
        Some(Awaits::Bar) => brain::agrees(&as_judged(text, name)).is_some(),
        None => false,
    }
}

/// Whether what the buddy said (`spoken`) or typed is the answer to `question`, shown: typed,
/// anything is; said, anything is when a turn waits on it, and for one that waited only what
/// answers it (`Question::answered_by`) -- else it is a request of its own, and the question
/// stays. **What waits for a yes comes first**, before a question that waited, as the window
/// shows them (the bar over the field, the question hidden behind it): a request said over a
/// question that waited left it shown, the request's turn held a close, and the bar's Yes --
/// asked as "Yes" -- went to the hidden question, whose answer was asked with the yes to the
/// close: the window closed, and the question was taken off the host unanswered (the review of
/// 2026-12-22).
fn answers_question(question: &Question, held_shown: bool, spoken: bool, said: &str, name: &str) -> bool {
    if held_shown && !question.of_turn() {
        return false;
    }
    !spoken || question.of_turn() || question.answered_by(said, name)
}

/// Whether a turn asked is the answer to what waits for a yes (`link::Ask::may_agree`): the
/// buddy's words -- said or typed, whatever they begin with ("(laughs) Yes.") -- while the bar is
/// shown, and not the answer to a question that waited (`answers`), nor one of its own turns
/// (`own`: `Pal::ask_own`), which leave it waiting and its bar shown. Its own turns were told by
/// a '(' at the start, and Whisper's "(laughs) Yes." said to the bar was taken for one: no answer
/// (the review of 2026-12-22).
fn may_agree(own: bool, answers: bool, held_shown: bool) -> bool {
    !own && !answers && held_shown
}

/// **Whether a request is for the host to sort into the chat it belongs in** (`link::Ask::route`;
/// round 3 of the review of 2026-12-22) -- of a host that can: with topics on, and none of the
/// window's own turns, an answer to what waits for a yes (`may_agree`) or to a question
/// (`answers`), a look, the request right after the buddy chose the chat themselves ("+", or one
/// in the list), two words or fewer, or a yes or a no. Each of those is of the chat it is asked
/// in.
fn routable(text: &str, topics: bool, own: bool, may_agree: bool, answers: bool, look: bool, chose: bool) -> bool {
    topics && !own && !may_agree && !answers && !look && !chose && text.split_whitespace().count() > 2 && brain::agrees(text).is_none()
}

/// What is taken of words heard over its voice ([`heard_over`]).
#[derive(Debug, PartialEq)]
enum Overheard {
    /// These words, asked as said in the conversation.
    Words(String),
    /// None of them: they were its own. Its answer is asked for again, in these words.
    Again(&'static str),
    /// None of them, and nothing said.
    Nothing,
}

/// What words heard over its voice (`text`) are taken as, `said` being what it said lately: what
/// was not its own words (`ears::not_its_own`) -- and, **while it waits for an answer**
/// (`awaited`), the words whole when they name an answer to it, and none of them when they were
/// all its own, its answer then asked for again (`Pal::ask_again`). "A film please", said over
/// "A film or some music tonight? A film, or Music?", went as the answer "please", and "A film"
/// alone was let go as its own voice (the review of 2026-12-22): its own words must not cut an
/// answer down, and an echo of its asking must not choose one.
fn heard_over(text: &str, said: &str, awaited: Option<Awaits>, name: &str) -> Overheard {
    match (ears::not_its_own(text, said), awaited) {
        (Some(rest), Some(awaited)) if rest != text && awaited.named(&as_judged(text, name)) => Overheard::Words(text.to_string()),
        (Some(rest), _) => Overheard::Words(rest),
        (None, Some(awaited)) => Overheard::Again(awaited.again(said)),
        (None, None) => Overheard::Nothing,
    }
}

/// When an asking that waits for an answer since `since` was heard out: kept once known
/// (`before`, as last found), else now if its voice has said everything (`busy`: not), at its
/// voice's quiet (`quiet`) or the asking, the later. So what it says after -- a reminder, a
/// picture's being ready, its thinking tone -- does not open more time for a reply without its
/// name (`ears::Conversation::reply_until`; the review of 2026-12-22).
fn heard_out(since: Instant, before: Option<(Instant, Option<Instant>)>, busy: bool, quiet: Option<Instant>) -> Option<Instant> {
    match before {
        Some((was, Some(out))) if was == since => Some(out),
        _ if busy => None,
        _ => Some(quiet.map_or(since, |q| q.max(since))),
    }
}

/// What it is doing, beside its name: the figure's state in words.
fn status(state: &str, listening: bool, all: bool) -> &'static str {
    match state {
        "talking" => "speaking",
        "working" => "working in the room",
        "pondering" => "thinking it through",
        "thinking" => "thinking",
        "transcribing" => "writing down what you said",
        "hearing" => "listening to you",
        "attentive" if all => "listening to everything said",
        "attentive" => "listening \u{2014} no need to say its name",
        "listening" | "checking" => "listening for its name",
        "idle" if !listening => "not listening",
        _ => "",
    }
}

/// The figure's state as one of the five moods every room knows, for a room older than the
/// state's name.
fn mood_of(state: &str) -> &'static str {
    match state {
        "talking" => "talking",
        "working" | "pondering" | "thinking" | "transcribing" => "thinking",
        "hearing" | "attentive" | "listening" | "checking" => "listening",
        "happy" => "happy",
        _ => "idle",
    }
}

impl Pal {
    fn open_window(&mut self) {
        if self.window.is_some() {
            return;
        }
        // The pal's files and the reminders as they are now.
        self.look_at_pack();
        let window = self.app.open(&self.settings.name, WINDOW);
        self.window = Some(window);
        self.ready = false;
        self.dirty = true;
        // The settings as they are now: another machine may have changed them.
        self.read_settings();
        // The chat that was open stays open, wherever the list now puts it.
        self.read_chats_again();
        if self.current.is_none() {
            self.current = self.chats.first().map(|c| c.id.clone());
        }
    }

    /// The list of chats read again from the folder: what other machines began or went on in
    /// since is in it. See [`chats_read_again`] for what becomes of the one open.
    fn read_chats_again(&mut self) {
        let read = store::chats_with(&self.settings.pal);
        let (chats, current) = chats_read_again(std::mem::take(&mut self.chats), read, self.current.take());
        self.chats = chats;
        self.current = current;
    }

    fn close_window(&mut self) {
        if let Some(w) = self.window.take() {
            self.app.close(w);
        }
        self.painter = None;
    }

    /// Dismissed, and done speaking: it goes. **Switched on it must stay** -- the room would only
    /// start it again, and its reminders need it -- but deaf and unseen, until it is opened again.
    /// `false` when the process should end.
    fn leave(&mut self) -> bool {
        self.leaving = false;
        log::info!("dismissed");
        if !self.settings.on {
            return false;
        }
        self.close_window();
        self.ears = None;
        self.ear = Ear::Quiet;
        self.away = true;
        let _ = self.app.room_ask(&json!({"do": "avatar", "visible": false}).to_string(), channel().0);
        true
    }

    /// Opened again after being dismissed.
    fn come_back(&mut self) {
        if std::mem::take(&mut self.away) {
            self.deaf = false;
            self.tend_ears();
            self.tell_figure();
        }
    }

    /// Listen for its name, or stop, as the settings say -- and never with no hemera to write
    /// what is heard: then the room's microphone is not asked for, quietly, until its address
    /// is set ([`Pal::follow_ai`]).
    fn tend_ears(&mut self) {
        if self.away {
            return;
        }
        // What the buddy chose stays what they chose: a room that will not give its microphone
        // is this session's trouble (`deaf`), not a setting to be saved as "not listening".
        // With no host there is no mind to hear for: nothing is listened to, and nothing sent.
        let minded = self.hosts.holder(&self.ai.pal_host).is_some();
        match ((self.settings.listening || self.settings.hear_all) && !self.deaf && self.ai.has_hemera() && minded, self.ears.is_some()) {
            (true, false) => {
                let Some(microphone) = self.app.room_listen() else {
                    self.say_trouble("The room would not give its microphone.");
                    self.deaf = true;
                    return;
                };
                let waker = self.waker.clone();
                self.unwritten = false;
                self.ears = Some(ears::start(
                    microphone,
                    VoiceSettings::of(&self.ai).in_folder(&store::shared()),
                    self.name.clone(),
                    self.voice.clone(),
                    self.conversation.clone(),
                    self.heard_tx.clone(),
                    move || waker.wake(),
                ));
                self.prime_due = true;
                self.warm_soon();
                log::info!("listening for {:?}", self.settings.name);
            }
            (false, true) => {
                self.ears = None;
                self.ear = Ear::Quiet;
                log::info!("not listening");
            }
            _ => {}
        }
    }

    fn say_trouble(&mut self, why: &str) {
        log::warn!("{why}");
        // A whole sentence: its first letter capital, a full stop at its end.
        let mut said = why.trim().to_string();
        if let Some(first) = said.chars().next() {
            said.replace_range(..first.len_utf8(), &first.to_uppercase().to_string());
        }
        if !said.is_empty() && !said.ends_with(['.', '!', '?']) {
            said.push('.');
        }
        self.trouble = Some((said, Instant::now()));
        self.dirty = true;
    }

    /// What went wrong, shown where the buddy is: the window's line, and with the window closed the
    /// room's card. For what cannot be said aloud, as its voice is hemera's too. Not in place of a
    /// card that is up: it is a reminder, or what it has made, and is on no other.
    fn trouble_shown(&mut self, why: &str) {
        self.say_trouble(why);
        if self.window.is_none() && !self.away && self.card_at.is_none_or(|at| at.elapsed() >= CARD_UP) {
            if let Some((line, _)) = self.trouble.clone() {
                self.card(&line);
            }
        }
    }

    /// A line of its own on the room's card, under its name.
    fn card(&mut self, line: &str) {
        self.card_at = Some(Instant::now());
        let _ = self.app.room_ask(&json!({"do": "notice", "text": format!("{}\n{}", self.settings.name, line)}).to_string(), channel().0);
    }

    /// What went wrong with a request, shown -- and said aloud when it was asked aloud
    /// (`spoken`) or the window is not on show: asked by voice in the glasses, no host on, or
    /// the host gone mid-answer, was met with silence and a line nobody saw (the review of
    /// 2026-12-22). Not while it is away: dismissed, it is silent.
    fn trouble_aloud(&mut self, why: &str, spoken: bool) {
        self.say_trouble(why);
        if (spoken || self.window.is_none()) && !self.away {
            if let Some((line, _)) = self.trouble.clone() {
                self.voice.say(&line);
            }
        }
    }

    /// What waits for a yes is on show: the window shows it with Yes and No for as long as the
    /// brain keeps it.
    fn held_shown(&self) -> bool {
        self.held.as_ref().is_some_and(|(_, at)| at.elapsed() < HELD_SHOWN)
    }

    /// Since when what it asked waits for an answer, if anything does: a question shown, or what
    /// waits for a yes -- the later of them.
    fn asking_since(&self) -> Option<Instant> {
        let question = self.asking.shown.as_ref().filter(|q| !q.report()).map(|q| q.at);
        let held = self.held.as_ref().filter(|_| self.held_shown()).map(|(_, at)| *at);
        question.into_iter().chain(held).max()
    }

    /// The ears are told whether what it asked waits for an answer, and since when (a question
    /// shown, or what waits for a yes: the later of them; or its answer asked for again since,
    /// `ask_again`), and when that asking was heard out: a few words said without its name soon
    /// after are heard as the answer, in a typed conversation too
    /// (`ears::Conversation::set_awaiting`). **Only after an asking said aloud** (the review of
    /// 2026-12-22): with its voice off, a few words said within eight seconds of a question put
    /// up were taken for its answer, though nothing had been heard to answer. Then its name is
    /// needed ("Ya, Pixel"), or the field, or the button.
    fn tend_awaiting(&mut self) {
        let since = self.asking_since().map(|at| self.again.filter(|(of, _)| *of == at).map_or(at, |(_, again)| again));
        self.awaited = since.map(|at| {
            // (Aloud or not as its voice was when it asked: known at the first look after.)
            let (aloud, before) = match self.awaited {
                Some((was, aloud, out)) if was == at => (aloud, Some((was, out))),
                _ => (self.voice.speaks(), None),
            };
            (at, aloud, aloud.then(|| heard_out(at, before, self.voice.busy(), self.voice.quiet_at())).flatten())
        });
        let (aloud, out) = self.awaited.map_or((false, None), |(_, aloud, out)| (aloud, out));
        self.conversation.set_awaiting(since, aloud, out);
    }

    /// What was heard over its voice, while it waits for an answer, was only its own words (an
    /// echo of its asking): not taken -- it must never choose an answer -- and the answer asked
    /// for again, aloud, in `words` ([`Awaits::again`]). Once an asking, so that an echo of this
    /// cannot have it ask for ever; the reply's time counts from it (`tend_awaiting`).
    fn ask_again(&mut self, words: &str) {
        let Some(since) = self.asking_since() else { return };
        if self.again.is_some_and(|(of, _)| of == since) {
            log::info!("heard over it: only its own words again, and asked again once already: let go");
            return;
        }
        log::info!("heard over it: only its own words, while it waits for an answer: asked again ({words:?})");
        self.voice.say(words);
        self.again = Some((since, Instant::now()));
    }

    /// The chat a new turn goes in. Typed, the one open (the buddy chose it). Spoken (`Some`,
    /// with whether it follows on in the conversation): a follow-up goes on in the chat open; a
    /// conversation begun anew goes on in it only if that was "Go on in the last chat"'s hours
    /// ago or less -- never, with Never -- and else in a new chat. With none open, the latest by
    /// when it was changed, if it is recent enough. **With topics on, the everyday chat in place
    /// of a new one**: a request goes on there, and the host sorts it into the topic it belongs
    /// in (`link::Ask::route`) -- not into a new empty chat each time.
    fn chat_for_turn(&mut self, spoken: Option<bool>) -> usize {
        // None open (a voice turn with no window since it started, the open chat deleted): the
        // list is as it was read then, and the last chat may be another machine's since.
        if self.current_index().is_none() {
            self.read_chats_again();
        }
        let i = match chat_to_go_on(&self.chats, self.current_index(), spoken, self.settings.continue_hours, store::now()) {
            Some(i) => i,
            None if self.settings.topics => self.everyday(),
            None => {
                let id = begin_chat(&mut self.chats, &self.settings.pal);
                self.chats.iter().position(|c| c.id == id).unwrap_or(0)
            }
        };
        self.current = Some(self.chats[i].id.clone());
        i
    }

    /// The everyday chat's place in the list (`spatipal_core::topics::main_id`), begun if there
    /// is none yet.
    fn everyday(&mut self) -> usize {
        let id = spatipal_core::topics::main_id(&self.settings.pal);
        if !self.chats.iter().any(|c| c.id == id) {
            // (Begun on another machine since the list was read, perhaps.)
            self.read_chats_again();
        }
        if let Some(i) = self.chats.iter().position(|c| c.id == id) {
            return i;
        }
        let pal = self.settings.pal.clone();
        self.chats.insert(0, Chat { id, pal, title: spatipal_core::topics::MAIN_TITLE.into(), ..Chat::new() });
        0
    }

    /// The chat a request the host moved goes on in is the one open (`Down::Routed`): `chat` by
    /// its id (the everyday chat is begun if there is none yet), or a new topic titled `new`; with
    /// neither, the one it would have gone on in, as with no topics -- but a new conversation is
    /// the everyday chat, not an empty one.
    fn go_to(&mut self, chat: Option<String>, new: Option<String>) {
        let pal = self.settings.pal.clone();
        let main = spatipal_core::topics::main_id(&pal);
        if let Some(title) = new {
            let chat = Chat { pal, title, ..Chat::new() };
            self.current = Some(chat.id.clone());
            self.chats.insert(0, chat);
            return;
        }
        let id = match chat {
            Some(id) => id,
            None => match chat_to_go_on(&self.chats, self.current_index(), None, self.settings.continue_hours, store::now()).filter(|_| self.current_index().is_some()) {
                Some(i) => self.chats[i].id.clone(),
                None => main.clone(),
            },
        };
        if !self.chats.iter().any(|c| c.id == id) {
            self.read_chats_again();
        }
        if !self.chats.iter().any(|c| c.id == id) {
            // (A topic that has gone since -- deleted on another machine -- is not begun again.)
            let id = main.clone();
            if !self.chats.iter().any(|c| c.id == id) {
                self.chats.insert(0, Chat { id: id.clone(), pal, title: spatipal_core::topics::MAIN_TITLE.into(), ..Chat::new() });
            }
            self.current = Some(id);
            return;
        }
        self.current = Some(id);
    }

    /// A request the host says belongs in another chat (`Down::Routed`): out of the chat it was
    /// put in, and asked in `chat` (by its id) or a new topic titled `new`. A chat it leaves with
    /// nothing else in it -- begun with "+" and never used -- is that new topic, or goes; the
    /// everyday chat stays. **Where it went is shown as the window goes there** (`ui::Window::went`),
    /// and nothing is stored of it in either chat; by voice nothing more is said.
    fn move_request(&mut self, moving: Moving, chat: Option<String>, new: Option<String>) {
        match moved_out(&mut self.chats, &moving.chat, &moving.text, new.as_deref(), Chat::load(&moving.chat).is_some()) {
            Some(id) => self.current = Some(id),
            None => self.go_to(chat, new),
        }
        // (The chat it left keeps the time its file has: what it no longer holds changed nothing.)
        if let (Some(kept), Some(left)) = (Chat::load(&moving.chat), self.chats.iter_mut().find(|c| c.id == moving.chat)) {
            left.updated = kept.updated;
        }
        let title = self.current_index().map(|i| self.chats[i].title.clone()).unwrap_or_default();
        log::info!("the request belongs in another chat, {}: asked there", store::quoted(&title));
        self.ui.went(if title.is_empty() { "New chat".to_string() } else { title });
        self.moved = true;
        self.ask(moving.text, moving.spoken);
    }

    /// Where the chat open is in the list.
    fn current_index(&self) -> Option<usize> {
        self.current.as_ref().and_then(|id| self.chats.iter().position(|c| &c.id == id))
    }

    /// Have hemera ready with what the next answer needs (`crate::warm`); not again for a few
    /// minutes unless `now`.
    fn warm(&mut self, now: bool) {
        // No hemera: nothing to have ready, and nothing asked. No host: no mind to ask it.
        if !self.ai.has_hemera() || self.hosts.holder(&self.ai.pal_host).is_none() {
            self.warm_due = None;
            return;
        }
        if !now && self.warmed.is_some_and(|at| at.elapsed() < warm::EVERY) {
            return;
        }
        self.warmed = Some(Instant::now());
        self.warm_due = None;
        // **What every request begins with is read ahead only where no conversation goes on**
        // (the review of 2026-12-22): a request asked between the turns of a conversation made
        // the next turn's request one that did not only add to the one before it, and hemera
        // read all of it again every eighth such request -- with a prime every turn, the whole
        // conversation at turns 11 and 16 (probe `cache8.py`). So it is read when listening
        // begins, when the window has asked nothing for ten minutes (or nothing yet), and when
        // the model had to be started (`warm::warm`); not when the settings change mid-talk.
        let prime = std::mem::take(&mut self.prime_due) || self.asked_at.is_none_or(|at| at.elapsed() >= PRIME_AFTER);
        let mut models = Vec::new();
        if self.ears.is_some() {
            models.push(self.ai.models.transcription.clone());
        }
        if self.settings.spoken {
            models.push(self.settings.speech_model.clone());
        }
        // The pal's own models, when it names any, over the room's.
        let ai = self.pal_ai();
        let wanted = warm::Wanted {
            models,
            small: ai.models.everyday.clone(),
            prime: brain::prime(&self.settings, &ai, false, self.appearance().as_ref()),
            effort: brain::prime_effort(&ai, false),
            large: ai.models.larger.clone(),
            prime_large: brain::prime(&self.settings, &ai, true, self.appearance().as_ref()),
            effort_large: brain::prime_effort(&ai, true),
        };
        warm::warm(Hemera::new(&self.ai.hemera), wanted, prime);
    }

    /// The answer being given stops: the brain first, so that nothing more of it is said, and
    /// what of it was shown is kept in its chat as it is. What the brain still says of it is not
    /// this window's any more (`told` goes by the turn's number).
    fn cut_answer(&mut self) {
        // Its question goes with it (`Asking::drop_turn`).
        self.drop_turn_question();
        // The thinking tone and the voice's waiting for the model end with it: a host tells
        // only the device of the turn it is answering, so a device that stopped its turn was
        // never told they were off, and the tone played on after Stop (the review of 2026-12-22).
        self.voice.set_thinking(false);
        self.voice.set_generating(false);
        // A host's answer is stopped there, and kept there: the chat comes back with it, its
        // question too, sorted or not.
        if let Some((_, host)) = self.hosts.turn.take() {
            self.to_host(&host, &Up::Stop);
            self.answering = None;
            self.moving = None;
            self.unconfirmed = None;
            return;
        }
        let Some(a) = self.answering.take() else { return };
        let (chat, said) = so_far(a);
        self.keep_answer(&chat, said);
    }

    /// A question is shown over the field and said aloud, with its choices.
    fn show_question(&mut self, question: Question) {
        log::info!("asking the buddy: {:?} ({} choices)", question.text.chars().take(60).collect::<String>(), question.choices.len());
        self.voice.say(&question.spoken());
        // One already there gives way (`Asking::show`).
        if let Some(settled) = self.asking.show(question) {
            self.settled(settled, None);
        }
        // **Asking, it is not thinking**: the tone stops while a turn waits on the buddy, and
        // comes back with their word (`settled`). The host turns it off only at the turn's end:
        // with no time limit on the question, the larger model's tone played on every two
        // seconds for as long as it waited, and each one kept the conversation open -- whatever
        // was said in the room was taken as the answer (the review of 2026-12-22).
        if self.asking.shown.as_ref().is_some_and(Question::of_turn) {
            self.voice.set_thinking(false);
        }
        self.open_window();
        self.ui.show_question();
        self.dirty = true;
    }

    /// What waited for the buddy on the host, the oldest first, when nothing else is asked or
    /// being answered -- nor what waits for a yes, which is theirs to answer first, nor while
    /// it is away (dismissed, it opened its window for it). (A request being sorted is being
    /// answered: `link::Ask::route`.) Nor over another device's voice: it is said once that is done.
    fn next_waiting(&mut self) {
        let free = self.answering.is_none() && self.answers.is_none() && !self.held_shown() && !self.away && !self.elsewhere;
        if let Some(next) = self.asking.next(free) {
            self.show_question(next);
        }
    }

    /// The buddy's answer to the question shown: a choice, or their own words. `spoken`: when
    /// they said it, as `ask` has it.
    fn answer_question(&mut self, said: &str, spoken: Option<(Instant, bool)>) {
        let name = self.settings.name.clone();
        let Some(settled) = self.asking.answer(said, &name) else { return };
        self.voice.hush();
        self.settled(settled, spoken);
    }

    /// The question shown is let go without an answer; a report is read.
    fn let_question_go(&mut self) {
        if let Some(settled) = self.asking.let_go() {
            self.settled(settled, None);
        }
    }

    /// A turn's question is let go with its turn, its host told (told to be quiet, Stop
    /// pressed). **One that waited stays** -- shown, silent, and the host's -- until its own
    /// dismiss or an answer: let go by a hush, a task's question was gone from the host for good,
    /// unanswered (the review of 2026-12-22). A report as well: it is read when they next ask.
    fn let_turn_question_go(&mut self) {
        if let Some(settled) = self.asking.let_turn_go() {
            self.settled(settled, None);
        }
    }

    /// A turn's question goes with its turn, with no word to its host (`Asking::drop_turn`).
    fn drop_turn_question(&mut self) {
        if self.asking.drop_turn(None) {
            log::info!("the question goes with its turn");
            self.dirty = true;
        }
    }

    /// What a question settled tells, told; or its answer asked. (What waited is shown next by
    /// the window's thread, when nothing else is asked: `next_waiting`.)
    fn settled(&mut self, settled: Settled, spoken: Option<(Instant, bool)>) {
        self.dirty = true;
        match settled {
            Settled::Room { host, id, answer } => {
                match answer.as_str() {
                    SKIPPED => log::info!("the question is let go"),
                    _ => log::info!("the buddy answered: {}", store::quoted(serde_json::from_str::<Value>(&answer).ok().and_then(|a| a["answer"].as_str().map(str::to_string)).as_deref().unwrap_or_default())),
                }
                self.to_host(&host, &Up::Room { id, answer });
                // The turn goes on with their word: thinking again, if it was (`show_question`).
                if self.tone && self.hosts.turn.as_ref().is_some_and(|(_, h)| *h == host) {
                    self.voice.set_thinking(true);
                }
            }
            Settled::Seen(id) => {
                if let Some(host) = self.hosts.holder(&self.ai.pal_host) {
                    self.to_host(&host, &Up::Seen { id });
                }
            }
            // The answer goes on in the question's chat, as a turn of its own -- said, as said:
            // a spoken answer was asked as typed, and the conversation of voices ended with it
            // (the review of 2026-12-22). It follows on, in the chat the question was in.
            Settled::Answers { id, chat, answer } => {
                if self.chats.iter().any(|c| c.id == chat) {
                    self.current = Some(chat);
                }
                self.answers = Some(id);
                self.ask(answer, spoken.map(|(ended, _)| (ended, true)));
                self.answers = None;
            }
        }
    }

    /// **The buddy is at this device** -- they said its name here, did something in its window,
    /// opened it -- and every host is told so (`Up::Here`; round 3 of the review of 2026-12-22:
    /// only the glasses put on or taken off were said, and a reminder went to the device last
    /// asked from, wherever the buddy was since): what nobody asked for goes where they are
    /// (`service::State::active`). With the glasses as each host was last told them.
    fn here_now(&mut self) {
        self.here_at = Some(Instant::now());
        for (host, glasses) in self.hosts.here() {
            // (With where the buddy is as this device's clock has it: `spatipal_core::time`.)
            self.to_host(&host, &Up::Here { glasses, utc_offset: Some(spatipal_core::time::offset_here()) });
        }
    }

    /// Say something to a host, through the room's link to it.
    fn to_host(&mut self, host: &str, what: &Up) {
        self.app.room_ask(&json!({"do": "host", "to": host, "say": what}).to_string(), self.host_sent.0.clone());
    }

    /// What the room answered to what was said to a host: nothing to do unless it could not be
    /// said, which is then shown rather than waited on for ever.
    fn look_at_host_sent(&mut self) {
        for answer in self.host_sent.1.try_iter().collect::<Vec<_>>() {
            let Some(why) = serde_json::from_str::<Value>(&answer).ok().and_then(|a| a.get("error").and_then(Value::as_str).map(str::to_string)) else { continue };
            log::warn!("the host was not told: {why}");
            if self.hosts.turn.take().is_some() {
                self.answering = None;
                self.voice.set_generating(false);
                self.voice.set_thinking(false);
                self.drop_turn_question();
                self.trouble_aloud(&format!("The host could not be asked: {why}"), self.turn_spoken);
            }
        }
    }

    /// What waits for a yes is forgotten, wherever the mind is.
    fn let_go(&mut self) {
        if let Some(host) = self.hosts.holder(&self.ai.pal_host) {
            self.to_host(&host, &Up::LetGo);
        }
    }

    /// A reminder, said and shown.
    /// Begin to make what the mind asked for; what it is told at once.
    fn make(&mut self, with: &Value) -> Value {
        use spatipal_core::make;
        if self.crafting.is_some() {
            return json!({"error": "one thing is being made already: it is shown when it is ready, and the next can be asked for then"});
        }
        let hemera = Hemera::new(&self.ai.hemera);
        if !hemera.is_set() {
            return json!({"error": "no hemera is set to make it with"});
        }
        let s = &self.settings;
        // (The pal's own folder, for its photos: by the host's word of whose turn it is, not the model's.)
        let mut with = with.clone();
        with["own"] = json!(make::own_of(&with, &self.pack.folder).to_string_lossy());
        let with = &with;
        let asked = match make::asked(with, [s.picture_model.as_str(), s.video_model.as_str(), s.object_model.as_str()]) {
            Ok(asked) => asked,
            Err(why) => return json!({"error": why}),
        };
        let begun = asked.begun();
        let said = asked.kind.said();
        log::info!("making a {said}");
        self.crafting = Some(format!("making a {said}"));
        self.dirty = true;
        let (tx, waker) = (self.made_tx.clone(), self.waker.clone());
        std::thread::spawn(move || {
            let (to, wake) = (tx.clone(), waker.clone());
            let progress = move |hundredths: u64| {
                let _ = to.send(Crafting::Far(format!("making a {said} \u{2014} {hundredths}%")));
                wake.wake();
            };
            let _ = tx.send(Crafting::Done(said, make::make(&hemera, &asked, &progress)));
            waker.wake();
        });
        json!({"content": begun})
    }

    /// What a thing being made says: how far it is, or that it is there -- told, and shown in
    /// the viewer that shows its kind.
    fn crafted(&mut self, told: Crafting) {
        use spatipal_core::make::Kind;
        self.dirty = true;
        match told {
            Crafting::Far(line) => {
                if self.crafting.is_some() {
                    self.crafting = Some(line);
                }
            }
            Crafting::Done(said, Ok(made)) => {
                self.crafting = None;
                let place = made.place();
                log::info!("made a {said}");
                // (SpatiLoupe shows pictures and 3D objects, SpatiReel videos.)
                let viewer = match made.kind {
                    Kind::Picture | Kind::Object => "spatiloupe",
                    Kind::Video => "spatireel",
                };
                if let (viewer, Some(path)) = (viewer, made.path.to_str()) {
                    if let Err(why) = self.app.open_own(viewer, &[path]) {
                        log::warn!("the {said} could not be shown: {why}");
                    }
                }
                // A picture made here is the pal's to look at: asked as the next turn, so that
                // it sees how it came out, says so in its own words and may make it once more
                // (the owner, 2026-12-21: "remember to review... if not match remake it" -- it
                // could not: it was never told the picture was there). Twice in a row at most
                // with nothing from the buddy between; then, as for a video or an object, said.
                if made.kind == Kind::Picture && self.looked_alone < 2 {
                    self.looked_alone += 1;
                    self.ready_due = Some(place);
                } else {
                    self.remind(&format!("Your {said} is ready: {place}"));
                }
            }
            Crafting::Done(said, Err(why)) => {
                self.crafting = None;
                log::warn!("a {said} could not be made: {why}");
                self.remind(&format!("The {said} could not be made: {why}"));
            }
        }
    }

    fn remind(&mut self, line: &str) {
        log::info!("{}", store::quoted(line));
        self.voice.say(line);
        self.card(line);
        // Something it says by itself begins no conversation -- what is said after needs its
        // name -- and ends none that goes on (`ears::Conversation::announced`).
        self.conversation.announced(&self.voice);
    }

    /// A chat as a host has it: kept here if it is newer than this machine's, shown, and the
    /// one a turn goes on in -- the conversation is the same on whichever device. **Not one
    /// deleted here** (round 3 of the review of 2026-12-22): a host that still had it showed it
    /// again, and it was written here again.
    fn take_chat(&mut self, chat: Chat) {
        // (An id that can be no file's name here is no chat's: `store::is_name`.)
        if !store::is_name(&chat.id) {
            log::warn!("a chat from a host whose id, {}, can be no file's name: not taken", store::named(&chat.id));
            return;
        }
        if deleted_here(&self.forgotten, &chat) {
            log::info!("a chat deleted here, as a host has it: not taken");
            return;
        }
        // (One begun anew under its id is another conversation: not refused again.)
        self.forgotten.remove(&chat.id);
        // The host has the question of the turn it answers here: it kept it.
        if self.unconfirmed.as_ref().is_some_and(|(_, id, text)| *id == chat.id && chat.said.iter().any(|s| s.role == "user" && s.text == *text)) {
            self.unconfirmed = None;
        }
        match self.chats.iter_mut().find(|c| c.id == chat.id) {
            Some(mine) => {
                mine.take_newer(Chat::load(&chat.id));
                if !mine.older_than(&chat) {
                    return;
                }
                *mine = chat.clone();
            }
            // Not one this window has: another pal's, or one begun on another device -- whose
            // file may be here already, by the settings' link, and is then the one shown.
            None => {
                if chat.pal != self.settings.pal {
                    return;
                }
                let mut mine = chat.clone();
                mine.take_newer(Chat::load(&chat.id));
                self.chats.push(mine);
            }
        }
        log::info!("a chat as the host has it: {} said", chat.said.len());
        if Chat::load(&chat.id).is_none_or(|disk| disk.older_than(&chat)) {
            if let Err(e) = chat.save() {
                log::warn!("the chat could not be kept: {e}");
            }
        }
        to_top(&mut self.chats, &chat.id);
        self.current = open_after(self.current.as_deref(), self.answering.as_ref().map(|a| a.chat.as_str()), &chat.id);
        self.dirty = true;
    }

    /// What the room said of its hosts, or passed on from one.
    fn host_said(&mut self, said: host::Said) {
        match said {
            host::Said::Linked { fingerprint, name, here, glasses } => {
                log::info!("the host {name} is linked");
                // (Its count of what it sent to say begins again with the link.)
                self.says_from.remove(&fingerprint);
                self.hosts.link(fingerprint.clone(), name, glasses);
                self.to_host(&fingerprint, &Up::Hello { name: host::device_name(&here), glasses, can: can_here(), utc_offset: Some(spatipal_core::time::offset_here()) });
            }
            // What a host says unasked goes where the buddy is (`service::State::active`).
            host::Said::Glasses(on) => {
                for host in self.hosts.glasses_are(on) {
                    self.to_host(&host, &Up::Here { glasses: on, utc_offset: Some(spatipal_core::time::offset_here()) });
                }
            }
            host::Said::Unlinked(fingerprint) => {
                let name = self.hosts.linked.iter().find(|h| h.fingerprint == fingerprint).map(|h| h.name.clone()).unwrap_or_default();
                log::info!("the host {name} is no longer linked");
                self.hosts.linked.retain(|h| h.fingerprint != fingerprint);
                // (What it said of the other devices' voices is nobody's word now.)
                if std::mem::take(&mut self.elsewhere) {
                    self.yes_when_quiet();
                }
                self.tend_ears();
                // It was answering: what there is of the answer is kept here. If the host goes
                // on and finishes it, its chat is the newer one when it is linked again. (A
                // request it was sorting goes on where it was asked, there: `service::detach`.)
                if self.hosts.turn.as_ref().is_some_and(|(_, host)| *host == fingerprint) {
                    self.hosts.turn = None;
                    self.moving = None;
                    self.unconfirmed = None;
                    if let Some(a) = self.answering.take() {
                        let (chat, said) = so_far(a);
                        self.keep_so_far(&chat, said);
                    }
                    self.voice.set_generating(false);
                    self.voice.set_thinking(false);
                    self.trouble_aloud(HOST_GONE, self.turn_spoken);
                }
                // A question its turn waited on goes with it: the host keeps it for the buddy now
                // (`service::Service::detach`), and shows it again once it is linked again.
                if self.asking.drop_turn(Some(&fingerprint)) {
                    log::info!("the question goes with its host");
                }
                self.dirty = true;
            }
            host::Said::From(from, down) => match down {
                // (An older host says nothing of what it can: nothing new is asked of it.)
                Down::Welcome { holder, name, can } => {
                    log::info!("the host {name} {} the session{}", if holder { "holds" } else { "does not hold" }, if can.is_empty() { String::new() } else { format!(", and can {}", can.join(", ")) });
                    self.hosts.welcomed(&from, holder, can);
                    self.tend_ears();
                }
                Down::Holder { holder } => {
                    self.hosts.holds(&from, holder);
                    self.tend_ears();
                }
                Down::Told { tag, told } => self.told(tag, told),
                Down::Answering { tag, chat, text, thinking, did, model, handed_over } => {
                    if self.answering.is_none() {
                        self.answering = Some(Answering { turn: tag, chat, text, thinking, did, model, handed_over, doing: None });
                        self.hosts.turn = Some((tag, from));
                        self.turn_spoken = false;
                        self.tone = false;
                        self.dirty = true;
                    }
                }
                Down::Chat(chat) => self.take_chat(*chat),
                // **The request belongs in another chat** (`link::Ask::route`): its turn was
                // dropped on the host unseen. Its question comes out of the chat it was put in,
                // and it is asked in the one named -- shown as the window goes there -- and not
                // sorted again.
                Down::Routed { tag, chat, new } => {
                    let Some(moving) = self.moving.take_if(|m| m.tag == tag && self.hosts.is_turn(tag)) else { return };
                    self.hosts.turn = None;
                    self.answering = None;
                    self.unconfirmed = None;
                    self.move_request(moving, chat, new);
                }
                // What a change made in the settings did: a line in the window, never said
                // (`link::Down::Reply`).
                Down::Reply { line } => {
                    log::info!("the host: {}", store::quoted(&line));
                    self.trouble = Some((line, Instant::now()));
                    self.dirty = true;
                }
                // Asked as this window's own mind asks: of the room, or of the pal's figure here.
                Down::Room { id, ask } => {
                    // A question to the buddy (`ask_buddy`): shown and said, and answered to the
                    // host when they answer, however long that takes (`Asker::Host`).
                    let asked = ask.contains("\"ask_buddy\"").then(|| serde_json::from_str::<Value>(&ask).ok()).flatten().filter(|a| a["do"] == "ask_buddy");
                    if let Some(with) = asked.map(|a| a["with"].clone()) {
                        let question = Question {
                            text: with["question"].as_str().unwrap_or_default().to_string(),
                            choices: with["choices"].as_array().map(|c| c.iter().filter_map(|c| c.as_str().map(str::to_string)).collect()).unwrap_or_default(),
                            free: with["free"].as_bool().unwrap_or(true),
                            from: Asker::Host { host: from, id },
                            at: Instant::now(),
                        };
                        self.show_question(question);
                        return;
                    }
                    let (answer, answered) = channel();
                    self.hosts.wait_for(&from, id, answered);
                    let _ = self.asks.send((ask, answer));
                }
                // What a host says, and how its models work, of the turn it answers here -- not
                // of one stopped here since, whose words and tone still coming were said and left
                // on after the stop (the review of 2026-12-22), nor of a scheduled task's, which
                // is done quietly.
                Down::Say { text } if self.hosts.turn.as_ref().is_some_and(|(_, host)| *host == from) => {
                    self.says_from.entry(from).or_default().0 += 1;
                    self.voice.say(&text);
                }
                // (Counted all the same: what it was sent and does not say is said, for the host.)
                Down::Say { .. } => {
                    self.says_from.entry(from).or_default().0 += 1;
                    log::debug!("a host spoke of no turn of this device's: not taken");
                }
                Down::Thinking { on } if self.hosts.turn.as_ref().is_some_and(|(_, host)| *host == from) => {
                    self.tone = on;
                    self.voice.set_thinking(on);
                }
                Down::Generating { on } if self.hosts.turn.as_ref().is_some_and(|(_, host)| *host == from) => self.voice.set_generating(on),
                Down::Thinking { .. } | Down::Generating { .. } => log::debug!("a host spoke of no turn of this device's: not taken"),
                // The buddy asked at another device (or deleted there the chat this one was
                // answering in): what is being said here ends, **and so does the conversation** --
                // it is one, and it is there now. What is said near this device after needs its
                // name, as after something typed here: talk in the room is not for it (12-23).
                Down::Hush => {
                    self.voice.hush();
                    self.conversation.typed();
                    self.yes_waits = false;
                    // **And what waited for a yes here waits no more** (2026-12-27): the host let go
                    // of it as the buddy asked there, and this window's bar went on asking for a yes
                    // that did nothing, for the rest of its three minutes.
                    if self.held.take().is_some() {
                        log::info!("what waited for a yes here is let go: the buddy asked at another device");
                        self.dirty = true;
                    }
                }
                // Whether another device is saying something: the "Yes?" that waited for it is said
                // once none is.
                Down::Elsewhere { saying } => {
                    self.elsewhere = saying;
                    if !saying {
                        self.yes_when_quiet();
                    }
                }
                Down::Services { shown } => {
                    self.services = shown;
                    self.dirty = true;
                }
                // A piece of a thing the host made while nobody was in the room: kept here as
                // if made here, and the host told how much of it there is now -- which brings
                // the next piece, or lets it delete its own. Whole, it is said and shown.
                Down::Made { name, offset, total, data } => {
                    match spatipal_core::make::take_piece(&name, offset, total, &data) {
                        Ok((have, made)) => {
                            self.to_host(&from, &Up::Made { name, have });
                            if let Some(made) = made {
                                self.crafted(Crafting::Done(made.kind.said(), Ok(made)));
                            }
                        }
                        Err(why) => log::warn!("a thing the host made could not be kept here: {why}"),
                    }
                }
                // The host has the address: opened in SpatiMesh, in the profile chosen.
                Down::SignInAt { name, url } => {
                    let Some((_, profile)) = self.signing_in.take().filter(|(asked, _)| asked == &name) else { return };
                    match self.app.open_link(&url, profile.as_deref()) {
                        Ok(()) => {
                            log::info!("signing in to {name} in SpatiMesh");
                            self.trouble = Some((format!("Sign in to {name} in SpatiMesh; it is kept on the host when you have."), Instant::now()));
                        }
                        Err(why) => self.say_trouble(&format!("SpatiMesh could not be opened to sign in: {why}")),
                    }
                    self.dirty = true;
                }
                Down::Waiting { items } => {
                    self.asking.waiting_now(items);
                    self.dirty = true;
                    self.next_waiting();
                }
                // **A chat deleted on another device goes here too** (the review of round 3B,
                // 2026-12-23): it was the chat open here, and asked in, it came back whole.
                Down::Forget { id } => {
                    if !store::is_name(&id) {
                        return;
                    }
                    let shown = self.chats.iter().any(|c| c.id == id);
                    log::info!("a chat deleted on another device{}", if shown { ": gone here too" } else { ", not shown here" });
                    self.forget_chat(id, false);
                }
                Down::Notice { line } => {
                    // Counted as what it was sent to say, said or not, where the host counts it too
                    // (`link::DEVICE_CAN`'s `notices`): another device's answer waits while this says it.
                    if self.hosts.can(&from, "notices") {
                        self.says_from.entry(from.clone()).or_default().0 += 1;
                    }
                    if !self.hosts.new_reminder(&line) {
                        return;
                    }
                    self.let_go();
                    self.held = None;
                    self.remind(&line);
                    self.dirty = true;
                }
            },
        }
    }

    /// An answer, into the chat it was asked in -- by its id, whichever chat is open now. A chat
    /// forgotten meanwhile is not made again.
    fn keep_answer(&mut self, chat: &str, said: Said) {
        // Stopped before a word: nothing was answered, and nothing is kept.
        if said.text.trim().is_empty() && said.did.is_empty() {
            return;
        }
        match self.chats.iter_mut().find(|c| c.id == chat) {
            Some(chat) => {
                // Gone on in on another machine while this answer came: added to that, not
                // saved over it.
                if chat.take_newer(Chat::load(&chat.id)) {
                    log::info!("chat {} changed elsewhere while its answer came: taken as its file has it", chat.id);
                }
                chat.said.push(said);
                chat.updated = store::now();
                if let Err(e) = chat.save() {
                    log::warn!("the chat could not be kept: {e}");
                }
            }
            None => return log::info!("an answer for a chat since forgotten: not kept"),
        }
        to_top(&mut self.chats, chat);
    }

    /// What there was of an answer whose host is out of reach, in its chat ([`kept_unfinished`]),
    /// its file dated as the chat is: the host's own answer goes over both.
    fn keep_so_far(&mut self, chat: &str, said: Said) {
        if said.text.trim().is_empty() && said.did.is_empty() {
            return;
        }
        let Some(chat) = self.chats.iter_mut().find(|c| c.id == chat) else { return };
        // (Finished already, by its file: another host's link brought it.)
        if chat.take_newer(Chat::load(&chat.id)) && chat.said.last().is_some_and(|s| s.role == "assistant") {
            return;
        }
        kept_unfinished(chat, said);
        if let Err(e) = chat.save_as_of_then() {
            log::warn!("the chat could not be kept: {e}");
        }
    }

    /// Ask the brain. `spoken`: when the buddy stopped speaking, and whether it followed on in
    /// the conversation; `None` when typed.
    /// Have hemera ready again once the settings have been left alone a moment.
    fn warm_soon(&mut self) {
        self.warm_due = Some(Instant::now() + Duration::from_secs(2));
    }

    fn ask(&mut self, text: String, spoken: Option<(Instant, bool)>) {
        self.ask_as(text, spoken, false);
    }

    /// One of its own turns -- a picture it began is there ([`READY`]), the buddy pressed where
    /// it showed ([`PRESSED`]) -- asked as theirs are, and said to be its own (`link::Ask::own`):
    /// not the buddy's words, so no answer to what it asked, nor to what waits for a yes. **Said
    /// so, not told by its words**: a '(' at the start was taken for one, and Whisper writes its
    /// notes of sounds there -- "(laughs) Yes." said to the bar was no yes (the review of
    /// 2026-12-22).
    fn ask_own(&mut self, text: String) {
        self.ask_as(text, None, true);
    }

    fn ask_as(&mut self, text: String, spoken: Option<(Instant, bool)>, own: bool) {
        let ended = spoken.map(|(ended, _)| ended);
        let name = self.settings.name.clone();
        // Asked again where the host said it belongs (`move_request`): in the chat open, as it is.
        let moved = std::mem::take(&mut self.moved);
        // (What the buddy asks, not a picture's being ready, lets the pal look by itself again.)
        if !(own && text.starts_with(READY)) {
            self.looked_alone = 0;
        }
        // What the pal pointed out before is over with whatever is asked now.
        if std::mem::take(&mut self.pointed) {
            let _ = self.app.room_ask(&json!({"do": "mark", "clear": true}).to_string(), channel().0);
        }
        // A question is being asked: what is typed or said is its answer -- to one that waited
        // on the host, said, only if it answers it (a choice, a yes or a no): anything else said
        // is a request of its own, and the question stays (the review of 2026-12-22: whatever
        // was said while it was shown was taken as its answer). What waits for a yes before
        // one that waited (`answers_question`).
        if !own && !moved && self.answers.is_none() {
            if let Some(question) = self.asking.shown.as_ref().filter(|q| !q.report()) {
                if answers_question(question, self.held_shown(), spoken.is_some(), &text, &name) {
                    self.answer_question(&text, spoken);
                    return;
                }
            }
        }
        // No host, no mind: said, and nothing is asked or kept.
        let Some(host) = self.hosts.holder(&self.ai.pal_host) else {
            self.trouble_aloud(NO_HOST, spoken.is_some());
            return;
        };
        // A report shown is read once the buddy asks anything.
        if !own && self.asking.shown.as_ref().is_some_and(Question::report) {
            self.let_question_go();
        }
        // The chat was just chosen by the buddy, for this request (`chose`).
        let chose = !own && std::mem::take(&mut self.chose);
        if spoken.is_none() && !own {
            // Typed: what is said aloud after its answer needs its name -- talk in the room
            // after it is not for it.
            self.conversation.typed();
        } else if own && text != PRESSED {
            // Its own turn when a picture is there: as something it announces -- a conversation
            // of voices that goes on goes on, and none is begun.
            self.conversation.announced(&self.voice);
        }
        if self.answering.is_some() {
            self.cut_answer();
            self.voice.hush();
        }
        // (Moved by the host, it is the chat open: the one the host named.)
        let i = match self.current_index().filter(|_| moved) {
            Some(i) => i,
            None => self.chat_for_turn(spoken.map(|(_, follow_up)| follow_up)),
        };
        let chat_id = self.chats[i].id.clone();
        // Gone on with on another machine meanwhile (the folder is synchronised): that is the
        // chat, not what this one remembers of it, which would be saved over it.
        if self.chats[i].take_newer(Chat::load(&chat_id)) {
            log::info!("chat {chat_id} changed elsewhere: taken as its file has it");
        }
        // **The request is in its chat at once, shown, and not kept here** (round 3 of the review
        // of 2026-12-22): the host keeps the chat it is asked in and sends it back (`Down::Chat`);
        // written here as well, with a newer time, a copy of this device's that lacked what the
        // host had added could go over the host's fuller file by the settings' link.
        let chat = &mut self.chats[i];
        chat.said.push(Said { role: "user".into(), text: text.clone(), at: store::now(), ..Default::default() });
        if chat.title.is_empty() {
            chat.title = text.chars().take(48).collect();
        }
        chat.updated = store::now();
        // The chat just talked in is the most recent: at the top, as the list read again has it.
        to_top(&mut self.chats, &chat_id);
        let looks = self.pack.note();
        // An answer to what waits for a yes only if the window was showing it: what a turn cut
        // short held, unseen, is not agreed to by the next "ok" (the brain lets it go).
        // Its own turns are no answer to it, and leave it waiting, its bar shown: a picture
        // being ready was taken as the answer to what waited for a yes, and let it go (the
        // review of 2026-12-22). Nor is the answer to a question that waited (`answers`): its
        // choice pressed while the bar was hidden behind the question (both up, the voice still
        // speaking) did the close held as well, the same review.
        let may_agree = may_agree(own, self.answers.is_some(), self.held_shown());
        // Whatever waited for a yes is settled by this turn: done, let go, or dropped for it.
        if !own {
            self.held = None;
            // (And a "Yes?" that waited for another device's voice: asked, it is answered.)
            self.yes_waits = false;
        }
        // **Which conversation it belongs in is decided by the host beside its answer**
        // (`link::Ask::route`, `spatipal_core::topics`): the everyday chat, a topic, or a new one.
        // Not with a host that does not say it can -- then it is answered where it was asked --,
        // nor for its own turns, an answer to what waits for a yes or to a question, a look, the
        // request right after the buddy chose the chat, two words or fewer, or a yes or a no:
        // each is of the chat it was asked in.
        let route = !moved
            && self.hosts.can(&host, "route")
            && routable(&text, self.settings.topics, own, may_agree, self.answers.is_some(), self.look, chose);
        // The host that holds the session is asked, with the chat whole; this window is its
        // ears, voice and hands.
        {
            let tag = self.hosts.next_tag();
            if let Some(ended) = ended {
                self.voice.mark(ended);
            }
            let ask = link::Ask {
                tag,
                chat: self.chats.iter().find(|c| c.id == chat_id).cloned().unwrap_or_default(),
                look: std::mem::take(&mut self.look),
                settings: self.settings.clone(),
                ai: self.pal_ai(),
                appearance: self.appearance(),
                looks,
                ended_ms: ended.map(|at| at.elapsed().as_millis() as u64),
                may_agree,
                answers: self.answers.take(),
                own,
                route,
                // Where the buddy is, for the hour the mind tells and reads (`spatipal_core::time`).
                utc_offset: Some(spatipal_core::time::offset_here()),
            };
            self.moving = route.then(|| Moving { tag, text: text.clone(), spoken, chat: chat_id.clone() });
            self.unconfirmed = Some((tag, chat_id.clone(), text.clone()));
            self.to_host(&host, &Up::Ask(Box::new(ask)));
            self.asked_at = Some(Instant::now());
            self.hosts.turn = Some((tag, host));
            self.turn_spoken = spoken.is_some();
            self.tone = false;
            self.answering = Some(Answering { turn: tag, chat: chat_id, ..Default::default() });
            self.dirty = true;
        }
    }

    /// The question of the host's turn `turn`, which no host kept (`unconfirmed`), out of the chat
    /// it was put in.
    fn take_back(&mut self, turn: u64) {
        let Some((_, id, text)) = self.unconfirmed.take_if(|(tag, _, _)| *tag == turn) else { return };
        if self.chats.iter_mut().find(|c| c.id == id).is_some_and(|chat| taken_out(chat, &text)) {
            log::info!("a request no host kept: out of its chat again");
        }
        self.dirty = true;
    }

    /// What the brain said of turn `turn`: only the answer being given is shown.
    fn told(&mut self, turn: u64, told: Told) {
        let Some(a) = self.answering.as_mut().filter(|a| a.turn == turn) else { return };
        match told {
            Told::Text(t) => {
                a.doing = None;
                a.text.push_str(&t);
            }
            Told::Thinking(t) => a.thinking.push_str(&t),
            Told::Doing(name) => a.doing = Some(name),
            Told::Dismissed => self.leaving = true,
            Told::Did(d) => {
                a.doing = None;
                a.did.push(d);
            }
            Told::HandedOver(model) => {
                a.handed_over = true;
                a.model = model;
            }
            // **What it had done is kept**, as a cut answer's is: a turn that failed midway --
            // hemera restarted, its stream broken -- after opening SpatiQuill and typing into it
            // left only the question in the chat, which went with the next one as unanswered,
            // and the model opened and typed again.
            Told::Trouble(why) => {
                // A host's answer is kept by the host, and its chat has come with it.
                let hosts = self.hosts.is_turn(turn);
                self.moving = None;
                self.unconfirmed = None;
                if let Some(a) = self.answering.take() {
                    if hosts {
                        self.hosts.turn = None;
                    } else {
                        let (chat, said) = so_far(a);
                        self.keep_answer(&chat, said);
                    }
                }
                self.drop_turn_question();
                self.trouble_aloud(&why, self.turn_spoken);
            }
            Told::Held(what) => {
                log::info!("waiting for the buddy's yes: {} action(s) shown", what.len());
                self.held = Some((what, Instant::now()));
            }
            Told::Done(said) => {
                let chat = std::mem::take(&mut a.chat);
                self.answering = None;
                self.moving = None;
                self.conversation.touch();
                self.finished_at = Some(Instant::now());
                // A host's answer is kept by the host, and its chat has come with it.
                if self.hosts.is_turn(turn) {
                    self.hosts.turn = None;
                    // **Over with nothing of it, and its question kept by no host** -- the same
                    // words asked from another device a moment before, asked once there: the
                    // question comes out of the chat it was put in again (round 3 of the review of
                    // 2026-12-22). One a host kept came back in its chat first (`take_chat`).
                    if said.text.trim().is_empty() && said.did.is_empty() {
                        log::info!("a turn of the host's is over with nothing of it");
                        self.take_back(turn);
                    }
                    self.unconfirmed = None;
                } else {
                    self.keep_answer(&chat, said);
                }
                self.drop_turn_question();
            }
        }
        self.dirty = true;
    }

    fn heard(&mut self, heard: Heard) {
        // Said while another application had the microphone: for the people there, not for it.
        if self.mic_by.is_some() && !matches!(heard, Heard::Ear(_) | Heard::LetGo | Heard::Unwritten(_)) {
            log::info!("heard while another application uses the microphone: not taken");
            return;
        }
        match heard {
            Heard::Ear(ear) => {
                // Someone speaking: a model stopped since is started while they talk.
                if ear == Ear::Hearing && self.ear != Ear::Hearing {
                    self.warm(false);
                }
                self.ear = ear;
            }
            // The phrase after speaking over it came to nothing: what is heard later is not
            // checked against its voice.
            Heard::LetGo => self.interrupted = None,
            Heard::Unwritten(Some(why)) => {
                self.unwritten = true;
                self.trouble_shown(&format!("What you said could not be written down: {why}"));
            }
            Heard::Unwritten(None) => {
                log::info!("what is said is written down again");
                self.unwritten = false;
                self.dirty = true;
            }
            Heard::Called => {
                // Its name heard here: the buddy is here. (What it said before is no part of what
                // they say next, which is not said over it: `interrupted`.)
                self.interrupted = None;
                self.here_now();
                let _ = self.app.room_ask(&json!({"do": "avatar", "wave": true}).to_string(), channel().0);
                // Its name alone: it answers, and listens for what comes next without it --
                // attentive, not smiling as after an answer. Not while they are speaking again
                // already: its "Yes?" over what they say next was spoken over (the review of
                // 2026-12-22); they go on, and it listens.
                // **Nor over another device's voice** (the owner, 2026-12-24: "Keep the one that's
                // still saying until finish. Then let the one device asking take the control."): it
                // waits for it to be done (`Down::Elsewhere`).
                if self.ear != Ear::Hearing {
                    if self.elsewhere {
                        log::info!("its name heard while another device speaks: its answer waits for that");
                        self.yes_waits = true;
                    } else {
                        self.say_yes();
                    }
                }
                self.conversation.touch();
                self.finished_at = None;
            }
            Heard::Interrupted => {
                // Its voice has stopped already (the ears stopped it).
                self.interrupted = Some((Instant::now(), self.voice.lately_said()));
                self.voice.interrupt();
                self.finished_at = None;
                // **Spoken over while it asks, they are answering** (`spoken_over`): what they
                // say next is the answer, which `ask` settles -- the question's, or the yes or
                // no to what waits for one. Else the answer stops too, what waited for a yes is
                // let go, and what they say next is the next thing asked.
                match spoken_over(self.asking.shown.as_ref(), self.held_shown()) {
                    Over::Answering => log::info!("spoken over while it asks: listening for the answer"),
                    Over::Awaited => {
                        self.cut_answer();
                        log::info!("spoken over while something waits for an answer: listening to the buddy");
                    }
                    Over::All => {
                        self.cut_answer();
                        self.let_go();
                        self.held = None;
                        log::info!("interrupted: listening to the buddy");
                    }
                }
            }
            // Heard over its voice: what was its own voice is not asked. **While it waits for an
            // answer, an answer said over it is not cut down to what was not its own words** (the
            // review of 2026-12-22): "a film please", said over "A film or some music tonight? A
            // film, or Music?", went as the answer "please", and "A film" alone was let go as its
            // own voice. So words that name an answer whole are taken whole; and words that were
            // all its own are never an answer -- an echo of its asking must not choose one -- but
            // the answer is asked for again, aloud, once (`ask_again`).
            Heard::Asked { text, ended, .. } if self.interrupted.as_ref().is_some_and(|(at, _)| at.elapsed() < Duration::from_secs(15)) => {
                let (_, said) = self.interrupted.take().unwrap();
                let awaited = awaits(self.asking.shown.as_ref(), self.held_shown());
                match heard_over(&text, &said, awaited, &self.settings.name) {
                    Overheard::Words(words) => {
                        if words != text {
                            log::debug!("heard over it {} characters: its own words left out, {} are the buddy's", text.chars().count(), words.chars().count());
                        }
                        self.heard(Heard::Asked { text: words, ended, follow_up: true });
                    }
                    Overheard::Again(words) => self.ask_again(words),
                    Overheard::Nothing => log::debug!("heard over it {} characters: its own voice, not the buddy's -- nothing asked", text.chars().count()),
                }
            }
            // "Stop", "quiet", "diam": only that -- nothing is asked of the model.
            Heard::Asked { text, .. } if ears::is_hush(&text, &self.settings.name) => {
                log::info!("told to be quiet ({}): quiet", store::quoted(&text));
                // A turn's question is let go with the rest: shown on, the next request was taken
                // as its answer (the review of 2026-12-22). One that waited stays, silent.
                self.let_turn_question_go();
                self.cut_answer();
                self.voice.interrupt();
                // What waited for a yes is not waiting any more.
                self.let_go();
                self.held = None;
                self.finished_at = None;
            }
            Heard::Asked { text, ended, follow_up } => self.ask(text, Some((ended, follow_up))),
            // A few words without its name soon after it asked (`ears`): taken only if they
            // answer what it asked (`takes_reply`), then as if said in the conversation.
            Heard::Reply { text, ended, over } => {
                if takes_reply(self.asking.shown.as_ref(), self.held_shown(), &text, &self.settings.name) {
                    log::info!("a reply to what it asked{}: {}", if over { ", said over it" } else { "" }, store::quoted(&text));
                    // Said while it was asking: it stops. Its own words are not the answer, as in a
                    // conversation of voices (`heard_over`): it asks for it again.
                    if over {
                        let said = self.voice.lately_said();
                        self.voice.interrupt();
                        if let Some(awaited) = awaits(self.asking.shown.as_ref(), self.held_shown()).filter(|_| ears::all_said(&text, &said)) {
                            let words = awaited.again(&said);
                            self.ask_again(words);
                            return;
                        }
                    }
                    self.conversation.touch();
                    self.heard(Heard::Asked { text, ended, follow_up: true });
                } else {
                    log::info!("a few words that answer nothing it asked: let go");
                }
            }
        }
    }

    fn want(&mut self, want: Want) {
        match want {
            Want::Ask(text) => self.ask(text, None),
            Want::Choose(i) => {
                if let Some(choice) = self.asking.shown.as_ref().and_then(|q| q.choices.get(i).cloned()) {
                    self.answer_question(&choice, None);
                }
            }
            Want::LetGo => self.let_question_go(),
            // The buddy chose the chat: the next request goes on in it, and is not sorted
            // elsewhere (`routable`).
            Want::NewChat => {
                self.current = Some(begin_chat(&mut self.chats, &self.settings.pal));
                self.chose = true;
            }
            Want::OpenChat(i) => {
                if let Some(c) = self.chats.get(i) {
                    self.current = Some(c.id.clone());
                    self.chose = true;
                }
            }
            // By its id: the chat the buddy chose, wherever it is in the list now. Only it is
            // closed if it was the one open.
            Want::ForgetChat(id) => self.forget_chat(id, true),
            Want::Listening => {
                // The microphone's button: on, everything said is heard, name or not, until it is
                // pressed again; off, its name is needed (if it listens for it at all). Kept, as
                // the speaker's is. Switched on, a microphone the room refused before is asked
                // for again. (Until 2026-12-19 it listened to the one next thing said.)
                let on = !self.saved.hear_all;
                if on {
                    self.deaf = false;
                }
                self.keep_saved(Settings { hear_all: on, ..self.saved.clone() }, false);
                if on && self.ears.is_none() && !self.ai.has_hemera() {
                    self.say_trouble(spatiand_voice::hemera::NOT_SET);
                }
            }
            // The buddy's own settings are what is kept, never a pal's over them.
            Want::Spoken => self.keep_saved(Settings { spoken: !self.settings.spoken, ..self.saved.clone() }, false),
            Want::Look => self.look = !self.look,
            Want::Stop => {
                // (A question that waited stays, silent: `let_turn_question_go`.)
                self.let_turn_question_go();
                self.cut_answer();
                self.let_go();
                self.held = None;
                self.voice.hush();
                // The buddy is here: in a conversation of voices their next words need no name,
                // stopped while it was speaking or while it was thinking.
                self.conversation.touch();
            }
            Want::Settings => {
                self.ui.page = Page::Settings;
                self.look_at_pack();
                self.read_memory();
                // As they are now: another machine may have changed them.
                self.read_settings();
                self.fetch_lists();
                self.profiles = spatiand_app::browser::profiles();
                // The services are the host's to say: which answer, and which it is signed in to.
                if let Some(host) = self.hosts.holder(&self.ai.pal_host) {
                    self.to_host(&host, &Up::Services);
                }
            }
            Want::Chat => {
                self.ui.page = Page::Chat;
                // Out of the settings: what they changed is made ready now.
                if self.warm_due.is_some() {
                    self.warm(true);
                }
            }
            Want::Keep(settings) => self.keep(settings),
            // The host writes the memory: it is asked to undo, and says what it did.
            Want::UndoMemory(id) => match self.hosts.holder(&self.ai.pal_host) {
                Some(host) => self.to_host(&host, &Up::Undo { pal: self.settings.pal.clone(), id }),
                None => self.say_trouble(NO_HOST),
            },
            // The host keeps the services' setup and its own sign-ins.
            Want::Service(change) => match self.hosts.holder(&self.ai.pal_host) {
                Some(host) => self.to_host(&host, &Up::Service(change)),
                None => self.say_trouble(NO_HOST),
            },
            // The host finds the address to open; the browser comes back to this device.
            Want::SignIn { name, profile } => match self.hosts.holder(&self.ai.pal_host) {
                Some(host) => match sign_in::listen(self.came_back.0.clone(), self.waker.clone()) {
                    Ok(redirect) => {
                        self.signing_in = Some((name.clone(), profile));
                        self.to_host(&host, &Up::SignIn { name, redirect });
                    }
                    Err(why) => self.say_trouble(&why),
                },
                None => self.say_trouble(NO_HOST),
            },
            Want::Note(note) => {
                self.trouble = Some((note, Instant::now()));
            }
        }
        self.dirty = true;
    }

    /// The chat `id` deleted -- `here`, by the buddy in this window, or on another device, as a host
    /// says (`Down::Forget`) -- and gone here as it is gone there. **Deleted, it stays deleted**
    /// (round 3 of the review of 2026-12-22): deleted here, the host is told to forget it too
    /// (`Up::Forget`) -- an answer being given in it stopped and kept nowhere, its file deleted,
    /// and never shown again, here or on another device -- and what a host still sends of it is not
    /// taken here (`take_chat`). An older host is only told to stop the answer, as before.
    fn forget_chat(&mut self, id: String, here: bool) {
        let holder = self.hosts.holder(&self.ai.pal_host);
        let forgets = holder.as_ref().is_some_and(|h| self.hosts.can(h, "forget"));
        // The chat being answered in: its answer is stopped -- the brain before the
        // voice -- and kept nowhere (it went on being said, and doing what it meant to
        // in the room, for a chat that was no more). (Deleted elsewhere, the host has ended
        // the answer, or goes on with a request asked meanwhile as a conversation of its own.)
        if self.answering.as_ref().is_some_and(|a| a.chat == id) {
            if let Some((_, host)) = self.hosts.turn.take() {
                if here && !(forgets && holder.as_deref() == Some(host.as_str())) {
                    self.to_host(&host, &Up::Stop);
                }
            }
            self.moving = None;
            self.unconfirmed = None;
            self.answering = None;
            self.drop_turn_question();
            self.voice.set_thinking(false);
            self.voice.set_generating(false);
            self.let_go();
            self.held = None;
            self.voice.hush();
        }
        if let (Some(host), true) = (holder.filter(|_| here), forgets) {
            self.to_host(&host, &Up::Forget { id: id.clone() });
        }
        let gone = self.chats.iter().find(|c| c.id == id).cloned().unwrap_or(Chat { id: id.clone(), ..Default::default() });
        deleted(&mut self.forgotten, &gone);
        if let Some(i) = self.chats.iter().position(|c| c.id == id) {
            self.chats.remove(i).forget();
            if self.current.as_deref() == Some(id.as_str()) {
                self.current = None;
            }
        }
        self.dirty = true;
    }

    fn keep(&mut self, settings: Settings) {
        // An installed pal's own lines go into its folder; SpatiPal's settings keep the rest,
        // and Spati's own as they are. Spati's own are SpatiPal's settings.
        let written = match self.pack.edit(&settings, &self.settings) {
            Ok(written) => written,
            Err(why) => {
                self.say_trouble(&why);
                false
            }
        };
        if written {
            log::info!("pal {}: its own lines written into its folder", self.pack.folder);
        }
        // The pal's own lines are in its folder, not in what is saved: it is read again when
        // they were written, though nothing saved changed.
        self.keep_saved(self.pack.under(&settings, &self.saved), written);
    }

    /// SpatiPal's own settings as the buddy has just made them, `after`: what they changed is
    /// put into the file as it is now ([`Settings::keep`]), and the settings are then what the
    /// file has -- their change, and whatever another machine changed meanwhile. A file that
    /// cannot be read is not written over: said, and the change holds for this session only.
    /// `again`: the pal's own files were written too.
    fn keep_saved(&mut self, after: Settings, again: bool) {
        let now = match Settings::keep(&self.saved, &after) {
            Ok(now) => now,
            Err(why) => {
                self.say_trouble(&why);
                after
            }
        };
        self.use_saved(now, again);
    }

    /// The settings file read again -- the window or its settings opened: what another machine
    /// changed since is taken up. A file that cannot be read is said, and what is held stays.
    fn read_settings(&mut self) {
        match Settings::read() {
            (_, Some(why)) => self.say_trouble(&format!("{why} {UNREAD}")),
            (now, None) => self.use_saved(now, false),
        }
    }

    /// `saved` are SpatiPal's own settings from now on, and what follows from them is done:
    /// only what changed (`again`: the pal's files were written, so it is read again whatever).
    fn use_saved(&mut self, saved: Settings, again: bool) {
        if saved == self.saved && !again {
            return;
        }
        // Speak answers alone (its button): nothing to read again or make ready.
        if !again && saved == (Settings { spoken: saved.spoken, ..self.saved.clone() }) {
            self.voice.set_spoken(saved.spoken);
            self.conversation.set_muted(!saved.spoken);
            self.settings.spoken = saved.spoken;
            // Switched on: hemera is asked to have its speech ready.
            if saved.spoken {
                self.warm_soon();
            }
            self.saved = saved;
            return;
        }
        // Hearing everything alone (the microphone's button): the ears follow, nothing is read again.
        if !again && saved == (Settings { hear_all: saved.hear_all, ..self.saved.clone() }) {
            self.conversation.hear_all(saved.hear_all);
            self.settings.hear_all = saved.hear_all;
            self.saved = saved;
            self.tend_ears();
            self.dirty = true;
            return;
        }
        self.saved = saved;
        let before = self.settings.clone();
        // Read again as it is now: another pal, its files just written, or Spati's settings.
        self.load_pack();
        // (The pal it is, not the one chosen: one that cannot be read is Spati, as none is.)
        let pal_changed = self.settings.pal != before.pal;
        if pal_changed {
            self.held_since_kept();
        }
        let settings = self.settings.clone();
        self.settings = before;
        self.use_settings(settings, pal_changed);
    }

    /// Settings as used from now on: its voice, ears, window, figure and models made to follow.
    fn use_settings(&mut self, settings: Settings, pal_changed: bool) {
        *self.name.lock().unwrap() = settings.name.clone();
        self.voice.set_spoken(settings.spoken);
        self.conversation.set_muted(!settings.spoken);
        self.conversation.hear_all(settings.hear_all);
        self.voice.set_voice(spoken_voice(&settings), Hemera::new(&self.ai.hemera));
        let listening_changed = (settings.listening, settings.hear_all) != (self.settings.listening, self.settings.hear_all);
        let name_changed = settings.name != self.settings.name;
        // What hemera is asked to have ready: only then is it asked again.
        let wanted = |s: &Settings| (s.speech_model.clone(), s.spoken);
        let models_changed = wanted(&settings) != wanted(&self.settings);
        self.settings = settings;
        if listening_changed {
            // Changed by the buddy: a microphone the room refused is asked for again.
            self.deaf = false;
            self.tend_ears();
        }
        if pal_changed {
            // Another pal: its own chats are the ones shown.
            self.chats = store::chats_with(&self.settings.pal);
            self.current = self.chats.first().map(|c| c.id.clone());
        }
        if pal_changed || name_changed {
            if let Some(w) = self.window {
                self.app.set_title(w, &self.settings.name);
            }
        }
        self.tell_figure();
        // Another voice, or another pal's models and system message: have them ready, once the
        // buddy has stopped stepping through them.
        if models_changed || pal_changed {
            self.warm_soon();
        }
    }

    /// The AI settings changed -- on the room's AI card, or on another machine and synchronised
    /// here: hemera, the models, dictation's languages and words are taken up as they are now,
    /// with no restart. The next turn asks with them; the ears hear with them from now.
    fn follow_ai(&mut self) {
        let ai = spatiand_app::ai::settings();
        if ai == self.ai {
            return;
        }
        log::info!("the AI settings changed: hemera {}, everyday {}, larger {}", spatiand_app::ai::shown(&ai.hemera), ai.models.everyday, ai.models.larger);
        let hemera_changed = ai.hemera != self.ai.hemera;
        let ears_changed = VoiceSettings::of(&ai) != VoiceSettings::of(&self.ai);
        // What hemera is asked to have ready, or where hemera is.
        let wanted = |a: &AiSettings| (a.hemera.clone(), a.models.everyday.clone(), a.models.larger.clone(), a.models.transcription.clone());
        let models_changed = wanted(&ai) != wanted(&self.ai);
        self.ai = ai;
        if hemera_changed {
            self.voice.set_voice(spoken_voice(&self.settings), Hemera::new(&self.ai.hemera));
        }
        if ears_changed && self.ears.is_some() {
            // Started again, hearing with what changed -- or, hemera's address cleared, not.
            self.ears = None;
            self.ear = Ear::Quiet;
            self.tend_ears();
        } else if hemera_changed {
            // hemera's address set: it listens now, if it is to.
            self.tend_ears();
        }
        if models_changed {
            self.warm_soon();
        }
        self.dirty = true;
    }

    /// The figure, as the pal is: which, how it looks, and whether it is shown.
    fn tell_figure(&mut self) {
        let figure = self.pack.figure_request(self.settings.shown);
        let _ = self.app.room_ask(&figure.to_string(), channel().0);
    }

    /// The room's AI settings as this pal has them: its own everyday and larger models, when it
    /// names any, over the room's.
    fn pal_ai(&self) -> AiSettings {
        self.pack.ai_over(&self.ai)
    }

    /// The pal chosen in the settings, read -- Spati, or an installed one; Spati too while the
    /// one chosen cannot be read -- and with it what is said kept out of the log or not.
    fn load_pack(&mut self) {
        let (p, unread) = pack::chosen(&self.saved);
        if !p.is_built_in() {
            log::info!(
                "pal {}: {} groups of options, {} animations, {} expressions{}{}",
                p.folder,
                p.offers.groups.len(),
                p.offers.animations.len(),
                p.offers.expressions.len(),
                if p.about.private { ", private" } else { "" },
                if p.writable { "" } else { ", its files read-only here" }
            );
        }
        if let Some(why) = unread {
            self.say_trouble(&format!("The pal {} could not be read: {why}", self.saved.pal.trim()));
        }
        self.pack = p;
        store::set_private(self.pack.about.private);
        self.settings = self.pack.over(&self.saved);
        self.watch_folders();
    }

    /// Watch the folders whose changes matter: SpatiPal's own (the reminders) and the pal's.
    fn watch_folders(&mut self) {
        let mut folders = self.pack.watched_folders();
        folders.push(store::folder());
        // The pal's memory, which its host writes: there to be watched, though nothing is kept.
        let memory = Memory::of(&self.settings.pal);
        let _ = std::fs::create_dir_all(memory.folder());
        folders.push(memory.folder().to_path_buf());
        self.folders.watch_only(folders);
        self.read_memory();
    }

    /// What the pal keeps and what it changed, read again for the settings' page: the last
    /// changes, the newest first.
    fn read_memory(&mut self) {
        let memory = Memory::of(&self.settings.pal);
        let kept = match memory.list().len() {
            0 => "No notes yet".to_string(),
            1 => "1 note".to_string(),
            n => format!("{n} notes"),
        };
        self.remembers = match memory.buddy() {
            Some(name) => format!("{kept} \u{00b7} calls you {name}"),
            None => kept,
        };
        self.memory = memory
            .log()
            .into_iter()
            .rev()
            .take(12)
            .map(|c| {
                let mut when = spatipal_core::time::spoken(c.at, spatipal_core::time::Zone::Local);
                if let Some(first) = when.get_mut(..1) {
                    first.make_ascii_uppercase();
                }
                ui::MemoryLine { id: c.id, words: format!("{when}: {}", c.shown()), undone: c.undone }
            })
            .collect();
        self.dirty = true;
    }

    /// The pal's files, edited (here, or on another machine): read again, and what changed told.
    /// A pal that cannot be read now (a file half synchronised) stays as it was. Looked at when a
    /// folder of theirs changes, and when the window or its settings open -- not on a timer.
    fn look_at_pack(&mut self) {
        if self.pack.is_awaiting() {
            // (Its folder may have come since, and is watched from now: then looked at.)
            self.watch_folders();
        }
        if !self.pack.changed() {
            return;
        }
        let folder = self.pack.folder.clone();
        let read = if self.pack.is_built_in() { Ok(pack::Pack::built_in(&self.saved)) } else { pack::Pack::load(&folder) };
        match read {
            Ok(_) => {
                log::info!("pal {}: its files changed: read again", self.pack.key());
                let before = self.settings.clone();
                self.load_pack();
                let after = self.settings.clone();
                self.settings = before;
                // (Another pal, when it is the one chosen that has come, and Spati was in its place.)
                let pal_changed = after.pal != self.settings.pal;
                if pal_changed {
                    self.held_since_kept();
                }
                self.use_settings(after, pal_changed);
                // Its persona may be new: the model reads it before it is needed.
                self.warm_soon();
            }
            Err(why) => {
                log::warn!("pal {folder}: its files changed but cannot be read ({why}): it stays as it was");
                self.pack.mark_read();
            }
        }
    }

    /// The pal's own tools: `appearance`, when its figure offers anything, and `make_move` for a
    /// figure with a body.
    fn appearance(&self) -> Option<Value> {
        let p = &self.pack;
        let make = (!p.offers.body.is_empty()).then(moves::tool);
        match (p.tool(), make) {
            (Some(a), Some(m)) => Some(Value::Array(vec![a, m])),
            (a, m) => a.or(m),
        }
    }

    /// A move asked for in words (`tools.rs`'s `make_move`): begun, and answered at once.
    fn make_move(&mut self, with: &Value) -> Value {
        // The pal it is, the built-in one too: one whose figure has a body.
        let p = &self.pack;
        if p.offers.body.is_empty() {
            return json!({"error": "your figure has no body to move"});
        }
        match moves::asked(with) {
            // One it has already, by that name: done now, not made again -- after making a pose,
            // the small model made the next one asked for, "fold your arms", one of its poses
            // (2026-11-20), and would have waited seconds for what it had.
            Ok(moves::Asked::Make { name, kind, .. }) if kind != moves::Kind::Idle && p.known(&name, kind == moves::Kind::Pose).is_some() => {
                let (key, what) = if kind == moves::Kind::Pose { ("pose", "poses") } else { ("move", "moves") };
                let Some(known) = p.known(&name, kind == moves::Kind::Pose) else { return json!({"error": "no such move"}) };
                log::info!("make_move asked for {known}, one of its {what} already: done, not made");
                match self.appear(&json!({key: known})).get("error").and_then(Value::as_str) {
                    Some(why) => json!({"error": why}),
                    None => json!({
                        // Not "already ... done": a small model took that as done before, and
                        // told the buddy it had "already danced earlier" (2026-11-20).
                        "did": format!(
                            "You are {} {known} now. Answer in character as you do it. (It is one of your {what}: appearance does it by its name; make_move only makes new ones, by new names.)",
                            if key == "pose" { "holding" } else { "doing" }
                        ),
                        "shown": format!("changed: {key}: {known}"),
                    }),
                }
            }
            // Several at once, each done as it comes: one at a time, "Forget that, do a cartwheel
            // instead" was answered "still making the pose -- ask again once it is done", and
            // the buddy was told to wait for what they had let go of (2026-11-20).
            Ok(moves::Asked::Make { ref name, .. }) if self.making.iter().any(|m| &m.name == name) => json!({"error": format!("{name} is being made already: a moment")}),
            Ok(moves::Asked::Make { ask, name, kind }) => {
                log::info!("making the {} {name}: {}", kind.word(), store::quoted(&ask.prompt));
                // Kept in the pal's own folder: Spati's is made now, the buddy's alone, if it
                // was not there yet.
                if let Err(e) = p.own_dir() {
                    return json!({"error": format!("its folder could not be made: {e}")});
                }
                let shelf = if kind == moves::Kind::Pose { p.pose_shelf() } else { p.shelf() };
                let waker = self.waker.clone();
                let mut making = moves::start(&self.ai.hemera, ask, name.clone(), kind, shelf.dir, move || waker.wake());
                making.held_then = p.look.holding();
                // A pose or move asked for after a pose still being made is what is wanted now: that
                // pose is kept, not taken (2026-11-20: "Forget that, I don't want it. Do a little
                // cartwheel instead." -- the small model made the cartwheel and let nothing go,
                // and the pose came after it).
                if kind != moves::Kind::Idle {
                    for m in self.making.iter_mut().filter(|m| m.kind == moves::Kind::Pose) {
                        m.take = false;
                    }
                }
                let others: Vec<String> = self.making.iter().filter(|m| !m.forget && m.take).map(|m| format!("the {} {}", m.kind.word(), m.name)).collect();
                self.making.push(making);
                let mut did = moves::begun(&name, kind);
                if !others.is_empty() {
                    did.push_str(&format!(" ({} still being made too, and done when made: if the buddy no longer wants it, make_move with kind forget and its name.)", others.join(", ")));
                }
                json!({"did": did})
            }
            // One being made: let go of once it is made, never done.
            Ok(moves::Asked::Forget(name)) if self.making.iter().any(|m| m.name == name) => {
                let Some(m) = self.making.iter_mut().find(|m| m.name == name) else { return json!({"error": "nothing is being made"}) };
                m.forget = true;
                log::info!("the {} {name} is let go of while it is made", m.kind.word());
                json!({"did": format!("{name} will not be kept: it is let go of as soon as it is made, and not done.")})
            }
            // Let go of: the room is told, and plays the figure's own of that name, if it has one.
            Ok(moves::Asked::Forget(name)) => {
                let p = &mut self.pack;
                match p.forget(&name) {
                    Ok(()) => {
                        let mut room = p.figure_request(true);
                        room.as_object_mut().map(|o| o.remove("visible"));
                        self.app.room_ask(&room.to_string(), channel().0);
                        json!({"did": format!("{name} is forgotten.")})
                    }
                    Err(why) => json!({"error": why}),
                }
            }
            Err(why) => json!({"error": why}),
        }
    }

    /// Moves made, each as it comes: done at once -- an idle is simply the figure's idle from
    /// now on -- or why not.
    fn look_at_moves(&mut self) {
        let mut i = 0;
        while i < self.making.len() {
            match self.making[i].done() {
                None => i += 1,
                Some(done) => {
                    let making = self.making.remove(i);
                    self.made(making, done);
                }
            }
        }
    }

    fn made(&mut self, making: moves::Making, done: Result<std::path::PathBuf, String>) {
        let (word, name) = (making.kind.word(), &making.name);
        match done {
            Ok(file) => {
                log::info!("the {word} {name} made in {:.1} s", making.since.elapsed().as_secs_f32());
                if making.forget {
                    let _ = std::fs::remove_file(&file);
                    log::info!("the {word} {name} let go of, as asked while it was made");
                    return;
                }
                // Kept with the pal it was made for, and done only if that pal is still here.
                let p = &mut self.pack;
                if p.dir != making.pal {
                    log::info!("the {word} {name} kept for {}, no longer in the room", making.pal.display());
                    return;
                }
                let room = match making.kind {
                    moves::Kind::Idle => {
                        let mut r = p.figure_request(true);
                        r.as_object_mut().map(|o| o.remove("visible"));
                        Ok(r)
                    }
                    moves::Kind::Move => p.apply(&json!({"move": name})).map(|(r, _)| r),
                    // Another pose taken or asked for while it was made stays: this one is kept,
                    // to take later.
                    moves::Kind::Pose if p.look.holding() != making.held_then || !making.take => {
                        log::info!("the pose {name} kept, not taken: another pose or move came after it");
                        return;
                    }
                    // Held, as a pose by name is, and kept as how it looks.
                    moves::Kind::Pose => p.apply(&json!({"pose": name})).map(|(r, _)| r),
                };
                match room {
                    Ok(r) => self.app.room_ask(&r.to_string(), channel().0),
                    Err(why) => log::warn!("the {word} {name} was made but cannot be done: {why}"),
                }
            }
            Err(why) => {
                log::warn!("the {word} {name} could not be made: {why}");
                self.say_trouble(&format!("The {word} {name} could not be made: {why}"));
            }
        }
    }

    /// A pal just read holds what it holds since its look was kept, as far as can be told: a pose
    /// kept from another day is let go at once.
    fn held_since_kept(&mut self) {
        self.stirred = self.pack.look_kept().and_then(|ago| Instant::now().checked_sub(ago));
    }

    /// A pose or a face held is let go once nothing has been asked of it, said or done by it for
    /// `pack::HELD_FOR`: it stands as its figure does by itself again, looking at the buddy.
    fn tend_pose(&mut self) {
        if self.answering.is_some() || self.voice.speaking() || !self.making.is_empty() {
            self.stirred = Some(Instant::now());
            return;
        }
        if !self.pack.holds() || self.stirred.is_some_and(|at| at.elapsed() < pack::HELD_FOR) {
            return;
        }
        if let Some(room) = self.pack.rest() {
            log::info!("pal {}: the pose and face it held let go, nothing said for a while", self.pack.key());
            self.app.room_ask(&room.to_string(), channel().0);
        }
    }

    /// A pal's look changed by its model (`tools.rs`'s `appearance`): kept, and the room told.
    fn appear(&mut self, with: &Value) -> Value {
        match self.pack.apply(with) {
            Ok((room, did)) => {
                self.app.room_ask(&room.to_string(), channel().0);
                json!({"did": did})
            }
            Err(why) => json!({"error": why}),
        }
    }

    /// "Yes?" to its name, in the buddy's language.
    fn say_yes(&mut self) {
        self.voice.say(if self.ai.dictation.languages.iter().any(|l| l == "id") { "Ya?" } else { "Yes?" });
    }

    /// **The "Yes?" that waited for another device's voice is said now** ([`Pal::elsewhere`]) --
    /// if it is still the answer: nothing asked since (which lets it go, `ask`) and the buddy not
    /// speaking. The conversation its name opened is kept open meanwhile (`lapse`), and its time
    /// counts from now.
    fn yes_when_quiet(&mut self) {
        if std::mem::take(&mut self.yes_waits) && self.answering.is_none() && self.ear != Ear::Hearing {
            self.say_yes();
            self.conversation.touch();
        }
    }

    /// **Each host that sent this device something to say is told once its voice has said it**
    /// (`link::Up::Spoken`; the owner, 2026-12-24: "Keep the one that's still saying until finish.
    /// Then let the one device asking take the control."): another device's answer waits for it on
    /// the host. Told as the voice falls quiet -- all said, hushed, stopped, turned off, or a
    /// sentence hemera said nothing of let go -- which wakes the window (`Voice::set_waker`,
    /// `next_due`'s `quiet`); a count, so that one sent meanwhile is still waited for. Only to a
    /// host that says it reads it.
    fn tell_spoken(&mut self) {
        if self.voice.busy() {
            return;
        }
        let due: Vec<(String, u64)> = self.says_from.iter_mut().filter(|(_, (sent, told))| sent > told).map(|(host, (sent, told))| {
            *told = *sent;
            (host.clone(), *sent)
        }).collect();
        for (host, says) in due {
            if self.hosts.can(&host, "spoken") {
                self.to_host(&host, &Up::Spoken { says });
            }
        }
    }

    /// What the figure is doing, told to the room when it changes: by name (`state`), and as one
    /// of the moods every room knows (`mood`), for a room that does not know the name yet.
    ///
    /// Its voice heard is talking, whatever else; then what the buddy is saying, in a
    /// conversation (heard, being written); then the answer's work (a tool, the larger model
    /// thinking, the small one). Out of a conversation, a phrase being written is only checked
    /// for the name -- the figure barely stirs, as it may not be for it at all. After an answer
    /// is heard out it smiles a moment, then waits for more: no name needed, until the
    /// conversation lapses.
    fn tend_mood(&mut self) {
        // Only with ears is a follow-up heard: without them -- not listening, or no hemera to
        // write what is heard, or one out of reach -- an answer does not leave it "listening" for
        // more; nor does it stand there listening for its name when nothing said is written down.
        let hears = self.ears.is_some() && !self.unwritten;
        let engaged = hears && self.conversation.open(&self.voice);
        let heard_out = self.finished_at.map(|at| self.voice.quiet_at().map_or(at, |q| q.max(at)));
        let state = match (&self.answering, self.ear) {
            _ if self.voice.speaking() => "talking",
            (_, Ear::Hearing) if engaged => "hearing",
            (_, Ear::Writing) if engaged => "transcribing",
            (Some(a), _) if a.doing.is_some() => "working",
            (Some(a), _) if a.handed_over => "pondering",
            (Some(_), _) => "thinking",
            // A move being made from words (`crate::moves`): thinking it up.
            (None, _) if !self.making.is_empty() => "thinking",
            (None, Ear::Writing) => "checking",
            (None, _) if heard_out.is_some_and(|at| at.elapsed() < Duration::from_millis(1200)) => "happy",
            (None, _) if engaged => "attentive",
            (None, _) if hears => "listening",
            (None, _) => "idle",
        };
        // And the kind of work, for a figure with a picture of it (`work`).
        let heard_out = self.answering.is_none() && !self.voice.busy();
        let asked = |a: &Answering| self.chats.iter().find(|c| c.id == a.chat).and_then(|c| c.said.iter().rev().find(|s| s.role == "user")).map(|s| s.text.clone()).unwrap_or_default();
        let work = self.work.at(state, self.answering.as_ref(), heard_out, asked);
        if (state, work) != (self.state, self.work_told) {
            self.dirty |= state != self.state;
            (self.state, self.work_told) = (state, work);
            let _ = self.app.room_ask(&json!({"do": "avatar", "mood": mood_of(state), "state": state, "doing": work}).to_string(), channel().0);
        }
    }

    /// hemera's voices and the figures there are, for the settings' choices. (Its models are
    /// chosen on the room's AI card.)
    fn fetch_lists(&mut self) {
        self.characters = store::characters();
        self.pals = pack::folders();
        let hemera = Hemera::new(&self.ai.hemera);
        // No hemera, no voices to offer: none asked for.
        if !hemera.is_set() {
            self.voices.clear();
            return;
        }
        let tx = self.lists_tx.clone();
        let makers = self.makers_tx.clone();
        let waker = self.waker.clone();
        std::thread::spawn(move || {
            let _ = tx.send(ureq_voices(&hemera));
            let _ = makers.send(spatipal_core::make::models(&hemera));
            waker.wake();
        });
    }

    fn draw(&mut self) -> Result<(), String> {
        let Some(window) = self.window else { return Ok(()) };
        if !self.ready {
            return Ok(());
        }
        let animating = self.answering.is_some();
        // Stop shows while it speaks: drawn again when it starts and stops.
        let speaking = self.voice.busy();
        let speaking_changed = speaking != std::mem::replace(&mut self.drawn_speaking, speaking);
        if !std::mem::take(&mut self.dirty) && !animating && !speaking_changed {
            return Ok(());
        }
        let size = self.size;
        let view = view!(self);
        let (ui, painter) = (&mut self.ui, &mut self.painter);
        let result = self.app.draw(window, |gl, picture| {
            let p = painter.get_or_insert_with(|| Painter::new(gl).expect("the painter"));
            p.begin(gl, picture, picture.1 as f32 / size.1 as f32, theme::ground());
            spatiand_app::ui::look::backdrop(p, gl);
            ui.draw(p, gl, &view);
            p.end(gl);
        });
        result.map(|_| ())
    }

    fn handle(&mut self, event: Event) -> bool {
        if event == Event::AiSettings {
            self.follow_ai();
            return true;
        }
        if let Event::Room { json } = &event {
            if let Ok(said) = serde_json::from_str::<Value>(json) {
                if let Some(said) = host::read(&said) {
                    self.host_said(said);
                    self.waker.wake();
                    return true;
                }
                // The buddy pressed where the pal pointed: its next step is theirs to be shown.
                if said.pointer("/mark/pressed").and_then(Value::as_bool) == Some(true) && std::mem::take(&mut self.pointed) {
                    log::info!("the buddy pressed where the pal showed");
                    self.pressed_due = true;
                    self.waker.wake();
                }
                // Another application has the microphone, or has let it go.
                if let Some(mic) = said.get("microphone") {
                    let by = mic.get("in_use").and_then(Value::as_bool).unwrap_or(false).then(|| mic.get("by").and_then(Value::as_str).unwrap_or("another application").to_string());
                    log::info!("the microphone is {}", if by.is_some() { "in another application's use: not listening" } else { "free again: listening" });
                    // The ears forget what they were hearing, and take nothing begun before it was
                    // theirs again (`ears::Conversation::microphone_taken`).
                    if by.is_some() {
                        self.conversation.microphone_taken();
                    } else {
                        self.conversation.microphone_back();
                    }
                    self.mic_in_use = by.as_ref().map(|by| format!("not listening \u{2014} {by} is using the microphone"));
                    self.mic_by = by;
                    self.dirty = true;
                }
                if let Some(trouble) = said.get("trouble").and_then(Value::as_str) {
                    self.say_trouble(trouble);
                    // Its microphone would not open: deaf for now, and asked for again in a
                    // while (the room says nothing when it could open it again).
                    self.ears = None;
                    self.ear = Ear::Quiet;
                    self.listen_again = Some(Instant::now() + LISTEN_AGAIN);
                }
            }
            return true;
        }
        let Some(id) = event.window() else { return true };
        if Some(id) != self.window {
            return true;
        }
        self.dirty = true;
        match &event {
            Event::Ready { .. } => self.ready = true,
            Event::Resized { width, height, .. } => {
                self.size = ((*width).max(900), (*height).max(600));
                self.app.resize(id, self.size);
            }
            // Closed, or Command-Q or Control-Q (the SDK's `Event::Quit`): the same. Quitting is
            // the window's: the room's assistant, switched on in its settings, is not stopped by
            // a key -- switching it off is.
            Event::CloseRequested { .. } | Event::Quit { .. } => {
                self.close_window();
                // Switched on, it stays: its ears and reminders need no window. Otherwise closing
                // its window is how it is shut down.
                return self.settings.on;
            }
            Event::Describe { window } if store::private() => {
                self.app.describe(*window, &spatiand_app::Description { kind: "chat".into(), app: "SpatiPal".into(), title: self.settings.name.clone(), ..Default::default() });
                return true;
            }
            Event::Describe { window } => {
                let text = self.current_index().and_then(|i| self.chats.get(i)).map(|c| c.said.iter().rev().take(6).rev().map(|s| format!("{}: {}", s.role, s.text)).collect::<Vec<_>>().join("\n")).unwrap_or_default();
                self.app.describe(*window, &spatiand_app::Description { kind: "chat".into(), app: "SpatiPal".into(), title: self.settings.name.clone(), text, ..Default::default() });
                return true;
            }
            _ => {}
        }
        let Some(input) = Input::of(&event, 1.0) else { return true };
        // A press, a key, a scroll in the window -- not the pointer passing over it --: the buddy
        // is here. Said at most every few seconds, and only as they do it: nothing waits to say it.
        let by_hand = matches!(input, Input::Press { pressed: true, .. } | Input::Key { .. } | Input::Scroll { .. } | Input::Pinch { .. });
        let view = view!(self);
        let want = self.ui.input(input, &view);
        if by_hand && self.here_at.is_none_or(|at| at.elapsed() >= HERE_EVERY) {
            self.here_now();
        }
        if let Some(want) = want {
            self.want(want);
        }
        true
    }

    fn run(&mut self) -> Result<(), String> {
        if let Some(l) = &self.listener {
            self.app.watch(l.fd());
        }
        self.tend_ears();
        if self.warmed.is_none() {
            self.warm(true);
        }
        // Its figure in the room, as chosen.
        self.tell_figure();
        loop {
            // **Woken by what happens**: the room, a word from the brain, the ears, the voice, a
            // move made, a later start, a folder changed -- each wakes this thread (`Waker`) --
            // or by the next moment something is due. Not every 250 ms (33 while answering), for
            // the life of the process.
            self.due_at = self.next_due();
            let wait = self.due_at.map(|at| at.saturating_duration_since(Instant::now()));
            for event in self.app.wait(wait)? {
                if !self.handle(event) {
                    return Ok(());
                }
            }
            // Woken by the time something was due: drawn again, for what has changed by it.
            if self.due_at.is_some_and(|at| Instant::now() >= at) {
                self.dirty = true;
            }
            if self.folders.changed() {
                self.look_at_pack();
                self.read_memory();
            }
            for (json, reply) in self.room_asks.try_iter().collect::<Vec<_>>() {
                let asked: Value = serde_json::from_str(&json).unwrap_or_default();
                if asked.get("do").and_then(Value::as_str) == Some("appearance") {
                    let answer = self.appear(asked.get("with").unwrap_or(&Value::Null));
                    let _ = reply.send(answer.to_string());
                    continue;
                }
                // A picture, a video or an object to make (`spatipal_core::make`): begun here,
                // on a thread of its own, and answered at once.
                if asked.get("do").and_then(Value::as_str) == Some("make") {
                    let answer = self.make(asked.get("with").unwrap_or(&Value::Null));
                    let _ = reply.send(answer.to_string());
                    continue;
                }
                // A file of this machine's, read or written for the mind on the host
                // (`spatipal_core::files`): done here, off this thread, with no word to the room.
                if asked.get("do").and_then(Value::as_str) == Some("file") {
                    let with = asked.get("with").cloned().unwrap_or_default();
                    // A file to show: opened here, in the app of the room's for its kind.
                    if with.get("tool").and_then(Value::as_str) == Some("show_file") {
                        let mut answer = spatipal_core::files::here(&with);
                        if let Some(open) = answer.as_object_mut().and_then(|a| a.remove("open")) {
                            let (app, path) = (open["app"].as_str().unwrap_or_default().to_string(), open["path"].as_str().unwrap_or_default().to_string());
                            if let Err(why) = self.app.open_own(&app, &[&path]) {
                                answer = json!({"error": format!("it could not be opened: {why}")});
                            }
                        }
                        let _ = reply.send(answer.to_string());
                        continue;
                    }
                    let wake = self.app.waker();
                    std::thread::spawn(move || {
                        let _ = reply.send(spatipal_core::files::here(&with).to_string());
                        wake.wake();
                    });
                    continue;
                }
                // (A question to the buddy is not relayed: `Down::Room` shows it itself.)
                if asked.get("do").and_then(Value::as_str) == Some("make_move") {
                    let answer = self.make_move(asked.get("with").unwrap_or(&Value::Null));
                    let _ = reply.send(answer.to_string());
                    continue;
                }
                // What the pal points out is the room's to draw; whether one is up is kept
                // here, for the press that answers it.
                if asked.get("do").and_then(Value::as_str) == Some("mark") {
                    self.pointed = asked.get("x").is_some();
                    self.pressed_due = false;
                }
                self.app.room_ask(&json, reply);
            }
            if self.ready_due.is_some() && self.answering.is_none() {
                let place = self.ready_due.take().unwrap_or_default();
                self.ask_own(ready(&place));
            }
            if self.pressed_due && self.answering.is_none() {
                self.pressed_due = false;
                self.ask_own(PRESSED.to_string());
            }
            self.look_at_host_sent();
            for (host, id, answer) in self.hosts.answers.try_iter().collect::<Vec<_>>() {
                self.to_host(&host, &Up::Room { id, answer });
            }
            for heard in self.heard.try_iter().collect::<Vec<_>>() {
                self.heard(heard);
            }
            // The browser came back from a service's sign-in: its code goes to the host.
            while let Ok((code, state)) = self.came_back.1.try_recv() {
                match self.hosts.holder(&self.ai.pal_host) {
                    Some(host) => self.to_host(&host, &Up::SignedIn { code, state }),
                    None => self.say_trouble(NO_HOST),
                }
            }
            if let Ok(makers) = self.makers_rx.try_recv() {
                self.makers = makers;
                self.dirty = true;
            }
            for told in self.made_rx.try_iter().collect::<Vec<_>>() {
                self.crafted(told);
            }
            if let Ok(voices) = self.lists.try_recv() {
                self.voices = voices;
                self.dirty = true;
            }
            // A sentence that could not be made into sound: nobody hears that, so it is shown.
            if let Some(why) = self.voice.unsaid() {
                self.trouble_shown(&format!("It could not be said aloud: {why}"));
            }
            // Started again: the one running shows its window -- opened by the buddy, here.
            let asked = self.listener.as_ref().map(instance::Listener::asked).unwrap_or_default();
            if !asked.is_empty() {
                self.come_back();
                self.open_window();
                self.here_now();
            }
            if self.leaving && self.answering.is_none() && !self.voice.busy() && !self.leave() {
                return Ok(());
            }
            if self.listen_again.is_some_and(|at| Instant::now() >= at) {
                self.listen_again = None;
                self.tend_ears();
            }
            if self.warm_due.is_some_and(|at| Instant::now() >= at) {
                self.warm(true);
            }
            // What waited, once nothing else is asked -- after all that may have settled a
            // question this time round, the buddy's words among them -- and the ears told what
            // waits for an answer now.
            self.next_waiting();
            self.tend_awaiting();
            // The ears know whether something said to it is being answered (`ears::Conversation::
            // set_answering`): however its turn ended -- done, failed, cut, hushed -- by now.
            let aloud = self.awaited.is_some_and(|(_, aloud, _)| aloud);
            self.conversation.set_answering(being_answered(self.answering.is_some(), self.turn_spoken, self.asking.shown.as_ref(), aloud));
            // A host told when this voice has said what it sent: what waits for it may be said.
            self.tell_spoken();
            // And the conversation of voices ends when its time is up with nothing going on
            // (woken then by `next_due`'s `open`).
            let idle = self.answering.is_none() && !self.voice.busy() && self.ear == Ear::Quiet && !self.yes_waits;
            self.conversation.lapse(&self.voice, idle, Instant::now());
            self.look_at_moves();
            self.tend_pose();
            self.tend_mood();
            self.draw()?;
        }
    }
}

/// An answer that ended before its end -- cut, or failed -- as it is kept: what it said and what
/// it did, by the chat it was asked in. Its calls are not kept (what it did is told with its words,
/// as a note: `brain::conversation`); nothing said and nothing done is not kept at all
/// (`Pal::keep_answer`).
fn so_far(a: Answering) -> (String, Said) {
    let said = Said {
        role: "assistant".into(),
        text: a.text,
        thinking: a.thinking,
        did: a.did,
        calls: Vec::new(),
        model: if a.handed_over { a.model } else { String::new() },
        at: store::now(),
    };
    (a.chat, said)
}

/// **What there is of an answer whose host was lost, in its chat -- for the host's own to go
/// over** (2026-12-27): the host goes on and finishes it, and by the time the link is known to be
/// gone, up to 15 s after it is, it often has. Kept as changed at that time, the half was the newer
/// of the two: the whole answer was not taken when the host was back, and by the next request, or
/// the settings' link, the half stood in its place on the host too. So the chat is as changed just
/// before it was asked in: older than whatever the host has with an answer, and with more said in it
/// than the question alone, which is all there is on one that stopped.
fn kept_unfinished(chat: &mut Chat, said: Said) {
    chat.said.push(said);
    chat.updated = chat.updated.saturating_sub(1);
}

impl Pal {
    /// The next moment something is due that nothing else will wake the window for: models to
    /// warm, the microphone to ask for again, a line shown for a while, the figure's smile or its
    /// listening for more to end, the voice to fall quiet, a reminder, a pose held too long.
    fn next_due(&self) -> Option<Instant> {
        let now = Instant::now();
        let after = |at: Instant, d: Duration| at + d;
        let heard_out = self.finished_at.map(|at| self.voice.quiet_at().map_or(at, |q| q.max(at)));
        let quiet = self.voice.quiet_at();
        let open = self.ears.as_ref().and_then(|_| self.conversation.open_until(&self.voice));
        let pose = self.stirred.filter(|_| self.pack.holds()).map(|at| after(at, pack::HELD_FOR));
        [
            self.warm_due,
            self.listen_again,
            self.trouble.as_ref().map(|(_, at)| after(*at, Duration::from_secs(8))),
            self.held.as_ref().map(|(_, at)| after(*at, HELD_SHOWN)),
            heard_out.map(|at| after(at, Duration::from_millis(1200))),
            quiet,
            quiet.map(|at| after(at, Duration::from_millis(350))),
            open,
            pose,
            self.ui.next_change(),
        ]
        .into_iter()
        .flatten()
        .filter(|at| *at > now)
        .min()
    }
}

/// The chat open (`open`) once a host has shown the chat `chat`, the window answering in `answering`
/// or in none: that one, where nothing is answered here -- the conversation is the same on
/// whichever device. **Not in place of one the buddy opened while it answered** (2026-12-27): its
/// own chat came back as the answer ended, the window went to it, and what they had begun to type
/// in a new chat was asked in the old one.
fn open_after(open: Option<&str>, answering: Option<&str>, chat: &str) -> Option<String> {
    match (open, answering) {
        (Some(open), Some(_)) => Some(open.to_string()),
        (None, Some(answering)) if answering != chat => None,
        _ => Some(chat.to_string()),
    }
}

/// Which of `chats` a turn goes on in (`Pal::chat_for_turn`), if any: `None` for a new one.
fn chat_to_go_on(chats: &[Chat], open: Option<usize>, spoken: Option<bool>, continue_hours: u32, now: u64) -> Option<usize> {
    let hours = continue_hours as u64 * 3600;
    let recent = |c: &Chat| hours > 0 && now.saturating_sub(c.updated) <= hours;
    match (open, spoken) {
        (Some(i), None | Some(true)) => Some(i),
        (Some(i), Some(false)) => Some(i).filter(|i| recent(&chats[*i])),
        // A task's chat is its record, not a conversation to fall into.
        (None, _) => chats.iter().enumerate().filter(|(_, c)| !c.is_task()).max_by_key(|(_, c)| c.updated).filter(|(_, c)| recent(c)).map(|(i, _)| i),
    }
}

/// The list of chats read again from the folder (`read`) in place of the one held, and the chat
/// open after it. A chat begun here and not kept yet (nothing said in it) is not in the folder:
/// it stays, at the top, if it is the open one. The open chat stays the open one if it is still
/// there; one that has gone (deleted on another machine) leaves none open.
fn chats_read_again(held: Vec<Chat>, mut read: Vec<Chat>, current: Option<String>) -> (Vec<Chat>, Option<String>) {
    let Some(id) = current else { return (read, None) };
    if read.iter().any(|c| c.id == id) {
        return (read, Some(id));
    }
    match held.into_iter().find(|c| c.id == id) {
        Some(unkept) if unkept.said.is_empty() => {
            read.insert(0, unkept);
            (read, Some(id))
        }
        _ => (read, None),
    }
}

/// What this device says it reads that the first builds did not, in its hello (`link::DEVICE_CAN`).
/// `SPATIPAL_TEST_CAN`, for the rig, as a host's own (`spatipal_core::service`): a list of its own,
/// comma between -- empty, a hello as an older device's, which is told nothing newer (a chat deleted
/// elsewhere, `Down::Forget`; a hush, `Down::Hush`) -- so that the rig can show what an older device
/// does with no older build at hand.
fn can_here() -> Vec<String> {
    match std::env::var("SPATIPAL_TEST_CAN") {
        Ok(listed) => listed.split(',').map(str::trim).filter(|w| !w.is_empty()).map(str::to_string).collect(),
        Err(_) => link::DEVICE_CAN.iter().map(|c| c.to_string()).collect(),
    }
}

/// **The chat `chat` is deleted here**: kept in `forgotten`, by its id and its first thing said, and
/// -- for the window started again -- in SpatiPal's folder, as a host keeps it
/// (`store::forget_conversation`: the id and a hash of the first thing said, never the words;
/// bounded). One with nothing said is kept in memory only: nothing of it can come back.
fn deleted(forgotten: &mut std::collections::HashMap<String, Option<Said>>, chat: &Chat) {
    if let Some(first) = chat.said.first() {
        if let Err(why) = store::forget_conversation(&chat.id, first) {
            log::warn!("what the deleted chat was begun with could not be kept, to know it again by: {why}");
        }
    }
    forgotten.insert(chat.id.clone(), chat.said.first().cloned());
}

/// **Whether `chat`, as a host has it, is one deleted here** (`forgotten`: by id, with the first
/// thing said in each): what the host still had of it -- an answer stopped, kept, sent on -- is not
/// taken. A chat begun anew under the same id is another conversation, and is taken: the everyday
/// chat's id is always the same (`topics::main_id`), and deleted once, it was refused for the rest of
/// the session -- each answer given in it went from the window as it ended (the review of round 3B,
/// 2026-12-23). **And after the window is started again** (2026-12-24): by its record in SpatiPal's
/// folder ([`deleted`], `store::is_forgotten`) -- which knows too a chat a host was told elsewhere
/// to forget.
fn deleted_here(forgotten: &std::collections::HashMap<String, Option<Said>>, chat: &Chat) -> bool {
    forgotten.get(&chat.id).is_some_and(|first| chat.said.is_empty() || chat.said.first() == first.as_ref()) || store::is_forgotten(chat)
}

/// The buddy's words `text`, the last of theirs with them, out of `chat`: whether they were there.
fn taken_out(chat: &mut Chat, text: &str) -> bool {
    match chat.said.iter().rposition(|s| s.role == "user" && s.text == text) {
        Some(at) => {
            chat.said.remove(at);
            true
        }
        None => false,
    }
}

/// A request the host moved elsewhere (`Down::Routed`), out of the chat it was put in (`chat`, by
/// its id). A chat that leaves with nothing in it -- begun with "+" and not used -- is the new topic
/// `new`, if it is one to begin: then its id, and it is the chat to ask in. For a move to a chat
/// there is, it goes from the list. The everyday chat stays, whatever is in it, if it is `kept` (it
/// has a file); **begun for this request alone, and left with nothing, it goes** (the review of
/// round 3B, 2026-12-23: its row stayed in the list, empty, kept nowhere and on no other device) --
/// never the new topic: its id is the everyday chat's.
fn moved_out(chats: &mut Vec<Chat>, chat: &str, text: &str, new: Option<&str>, kept: bool) -> Option<String> {
    let i = chats.iter().position(|c| c.id == chat)?;
    taken_out(&mut chats[i], text);
    let main = spatipal_core::topics::is_main(&chats[i]);
    if !chats[i].said.is_empty() || (main && kept) {
        return None;
    }
    match new.filter(|_| !main) {
        Some(title) => {
            chats[i].title = title.to_string();
            Some(chats[i].id.clone())
        }
        None => {
            chats.remove(i);
            None
        }
    }
}

/// A new chat with the pal `pal`, at the top of `chats`: its id. One begun and never used is
/// that chat, not one more -- "+" pressed twice was two rows of "New chat".
fn begin_chat(chats: &mut Vec<Chat>, pal: &str) -> String {
    if let Some(unused) = chats.iter().find(|c| c.said.is_empty()) {
        return unused.id.clone();
    }
    let chat = Chat { pal: pal.to_string(), ..Chat::new() };
    let id = chat.id.clone();
    chats.insert(0, chat);
    id
}

/// The chat `id` moved to the top of the list: it is the one changed last. Under a chat begun
/// and not used yet, which stays first, as the list read again has it.
fn to_top(chats: &mut Vec<Chat>, id: &str) {
    let top = chats.iter().take_while(|c| c.said.is_empty() && c.id != id).count();
    if let Some(i) = chats.iter().position(|c| c.id == id).filter(|&i| i > top) {
        let chat = chats.remove(i);
        chats.insert(top, chat);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_heading_over_a_pictures_text_is_the_one_applications_write() {
        assert_eq!(spatipal_core::LIVE_TEXT_HEADING, spatiand_app::live_text::HEADING);
    }

    use super::*;

    #[test]
    fn the_open_chat_is_the_same_chat_after_the_list_is_read_again() {
        let said = |text: &str| store::Said { role: "user".into(), text: text.into(), ..Default::default() };
        let kept = |id: &str| Chat { id: id.into(), title: id.to_uppercase(), said: vec![said(id)], ..Default::default() };
        let ids = |chats: &[Chat]| chats.iter().map(|c| c.id.clone()).collect::<Vec<_>>();
        // Chats a and b kept; "+": a chat not kept yet, at the top; then a opened (the third row).
        let mut held = vec![kept("b"), kept("a")];
        let unkept = begin_chat(&mut held, "");
        assert_eq!(ids(&held), [unkept.as_str(), "b", "a"]);
        // The window closed and opened: the list is read again, without the chat never kept.
        // The open chat is a still -- it was kept as a place in the list, the third of two.
        let (chats, current) = chats_read_again(held.clone(), vec![kept("b"), kept("a")], Some("a".into()));
        assert_eq!((ids(&chats), current.as_deref()), (vec!["b".to_string(), "a".to_string()], Some("a")));
        // An unkept chat that is the open one is kept through it, at the top.
        let (chats, current) = chats_read_again(held.clone(), vec![kept("b"), kept("a")], Some(unkept.clone()));
        assert_eq!((ids(&chats), current), (vec![unkept.clone(), "b".into(), "a".into()], Some(unkept.clone())));
        // "+" twice is one new chat, not two rows; with something said in it, the next is new.
        let mut chats = chats;
        assert_eq!(begin_chat(&mut chats, ""), unkept);
        assert_eq!(chats.len(), 3);
        chats[0].said.push(said("hello"));
        assert_ne!(begin_chat(&mut chats, "mira"), unkept);
        assert_eq!((chats.len(), chats[0].pal.as_str()), (4, "mira"));
        // The open chat deleted on another machine: none is open. Another machine's new chat is
        // in the list read again.
        let (chats, current) = chats_read_again(held.clone(), vec![kept("c"), kept("b")], Some("a".into()));
        assert_eq!((ids(&chats), current), (vec!["c".to_string(), "b".to_string()], None));
        let (chats, current) = chats_read_again(held, vec![kept("c")], None);
        assert_eq!((ids(&chats), current), (vec!["c".to_string()], None));
    }

    #[test]
    fn an_answer_that_failed_midway_keeps_what_it_did() {
        let a = Answering { turn: 4, chat: "c".into(), text: "Opening it".into(), did: vec!["opened SpatiQuill".into(), "typed".into()], ..Default::default() };
        let (chat, said) = so_far(a);
        assert_eq!((chat.as_str(), said.role.as_str(), said.text.as_str()), ("c", "assistant", "Opening it"));
        assert_eq!(said.did, ["opened SpatiQuill", "typed"]);
        assert!(said.calls.is_empty(), "what it did goes back as a note with its words");
    }

    #[test]
    fn a_chat_just_talked_in_is_at_the_top() {
        let said = || vec![store::Said::default()];
        let mut chats: Vec<Chat> = ["a", "b", "c"].iter().map(|id| Chat { id: id.to_string(), said: said(), ..Default::default() }).collect();
        to_top(&mut chats, "c");
        assert_eq!(chats.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["c", "a", "b"]);
        to_top(&mut chats, "c");
        to_top(&mut chats, "gone");
        assert_eq!(chats.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["c", "a", "b"]);
        // An answer that ends in another chat while a new one, not used yet, is open: the new
        // one stays first (the list jumped under the pointer, and "+" made one more), and is
        // still the chat "+" gives.
        let mut chats = vec![Chat { id: "new".into(), ..Default::default() }, Chat { id: "x".into(), said: said(), ..Default::default() }, Chat { id: "y".into(), said: said(), ..Default::default() }];
        to_top(&mut chats, "y");
        assert_eq!(chats.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["new", "y", "x"]);
        assert_eq!(begin_chat(&mut chats, ""), "new");
        // Talked in, the new chat is a chat as any other.
        chats[0].said = said();
        to_top(&mut chats, "x");
        assert_eq!(chats.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["x", "new", "y"]);
    }

    fn question(text: &str, choices: &[&str], from: Asker) -> Question {
        Question { text: text.into(), choices: choices.iter().map(|c| c.to_string()).collect(), free: true, from, at: Instant::now() }
    }

    fn of_host(id: u64) -> Asker {
        Asker::Host { host: "cedar".into(), id }
    }

    fn waited(id: u64, kind: &str) -> store::Waiting {
        store::Waiting { id, kind: kind.into(), chat: format!("chat-{id}"), text: format!("waited {id}"), choices: vec!["Yes".into(), "No".into()], free: true, ..Default::default() }
    }

    #[test]
    fn an_answer_is_never_refused_and_names_a_choice_however_it_is_said() {
        let evening = question("A film or some music tonight?", &["A film", "Music"], of_host(1));
        // The choice itself, or its number, in either language.
        for said in ["music", "Music.", "2", "two", "the second one", "Second", "dua", "yang kedua", "number 2"] {
            assert_eq!(evening.choice(said).as_deref(), Some("Music"), "{said:?}");
        }
        assert_eq!(evening.choice("the first").as_deref(), Some("A film"));
        assert_eq!(evening.choice("satu").as_deref(), Some("A film"));
        // The one choice their words name.
        assert_eq!(evening.choice("I think music tonight").as_deref(), Some("Music"));
        assert_eq!(evening.choice("a film please").as_deref(), Some("A film"));
        // Neither, or both, or a number there is no choice for: their own words, as they are --
        // free or not (the model reads them); never "Choose one of the answers shown".
        for said in ["music or a film, you choose", "7", "neither, I am tired"] {
            assert_eq!(evening.choice(said), None, "{said:?}");
            assert_eq!(evening.answer(said, "Pixel"), said);
        }
        let only = Question { free: false, ..question("Which of the two?", &["Walk", "Read"], of_host(2)) };
        assert_eq!(only.answer("7", "Pixel"), "7");
        assert_eq!(only.answer("read", "Pixel"), "Read");
        // A yes or a no in their own words is the choice that is one.
        let shall = question("Shall I type it into SpatiQuill?", &["Yes", "No"], of_host(3));
        for (said, choice) in [("yes please", "Yes"), ("yeah", "Yes"), ("ok", "Yes"), ("go ahead", "Yes"), ("no", "No"), ("nope", "No"), ("tidak", "No"), ("don't", "No")] {
            assert_eq!(shall.choice(said).as_deref(), Some(choice), "{said:?}");
        }
        let indonesian = question("Boleh aku ketik?", &["Ya", "Tidak"], of_host(4));
        assert_eq!(indonesian.choice("iya boleh").as_deref(), Some("Ya"));
        assert_eq!(indonesian.choice("nggak").as_deref(), Some("Tidak"));
        // With no yes among the choices, a yes is their words.
        assert_eq!(evening.answer("yes", "Pixel"), "yes");
        // Spoken, the choices follow the question -- unless they are a yes and a no.
        assert_eq!(evening.spoken(), "A film or some music tonight? A film, or Music?");
        assert_eq!(question("Teh atau kopi untuk besok?", &["Teh", "Kopi", "Air"], of_host(5)).spoken(), "Teh atau kopi untuk besok? Teh, Kopi, atau Air?");
        assert_eq!(shall.spoken(), "Shall I type it into SpatiQuill?");
        assert_eq!(question("What is it called?", &[], of_host(6)).spoken(), "What is it called?");
    }

    #[test]
    fn a_choice_is_named_inside_a_few_words_only_and_never_a_yes_or_a_no() {
        // (The review of 2026-12-22: "no" in a sentence answered a yes-or-no question "No".)
        let shall = question("Shall I close it?", &["Yes", "No"], of_host(1));
        let said = "Pixel, I have no idea what time it is";
        assert_eq!(shall.choice(said), None);
        assert_eq!(shall.answer(said, "Pixel"), said);
        assert_eq!(shall.choice("no idea"), None);
        assert_eq!(shall.choice("no"), Some("No".into()));
        // A choice that is no yes or no, named in a few words -- not in a sentence.
        let evening = question("A film or some music tonight?", &["A film", "Music"], of_host(2));
        assert_eq!(evening.choice("music, I think").as_deref(), Some("Music"));
        assert_eq!(evening.choice("well, I said music to him before you came in"), None);
    }

    #[test]
    fn a_number_counted_is_the_choice_that_is_that_number_and_a_place_is_the_place() {
        // (The review of 2026-12-22: with 2, 3 and 4, "two" was the second of them.)
        let how_many = question("How many copies?", &["2", "3", "4"], of_host(1));
        for (said, choice) in [("two", "2"), ("2", "2"), ("dua", "2"), ("number 2", "2"), ("four", "4"), ("the second one", "3"), ("second", "3"), ("kedua", "3"), ("yang kedua", "3"), ("2nd", "3"), ("the first", "2")] {
            assert_eq!(how_many.choice(said).as_deref(), Some(choice), "{said:?}");
        }
        // A number no choice is: the choice in that place, as before.
        assert_eq!(how_many.choice("one").as_deref(), Some("2"));
        let named = question("Which floor?", &["One", "Two", "Three"], of_host(2));
        assert_eq!(named.choice("two").as_deref(), Some("Two"));
        assert_eq!(named.choice("the third").as_deref(), Some("Three"));
        let evening = question("A film or some music tonight?", &["A film", "Music"], of_host(3));
        assert_eq!(evening.choice("two").as_deref(), Some("Music"));
    }

    #[test]
    fn its_name_and_whispers_notes_are_no_part_of_an_answer() {
        // (The review of 2026-12-22: the window's yes and choices do not know its name.)
        let shall = question("Shall I close it?", &["Yes", "No"], of_host(1));
        let evening = question("A film or some music tonight?", &["A film", "Music"], of_host(2));
        assert_eq!(shall.answer("yes Pixel", "Pixel"), "Yes");
        assert_eq!(shall.answer("ya, Pixel", "Pixel"), "Yes");
        assert_eq!(shall.answer("(laughs) Yes.", "Pixel"), "Yes");
        assert_eq!(evening.answer("the second one, Pixel", "Pixel"), "Music");
        assert!(takes_reply(None, true, "yes Pixel", "Pixel") && takes_reply(Some(&evening), false, "music, Pixel", "Pixel"));
        // Words that are no choice go as they were said, its name and all.
        assert_eq!(evening.answer("Pixel, surprise me", "Pixel"), "Pixel, surprise me");
    }

    #[test]
    fn a_few_words_heard_without_its_name_are_taken_only_if_they_answer_what_it_asked() {
        let evening = question("A film or some music tonight?", &["A film", "Music"], of_host(1));
        let shall = question("Shall I close it?", &["Yes", "No"], of_host(2));
        // A question: a choice, a yes or a no.
        let takes = |question: Option<&Question>, held: bool, text: &str| takes_reply(question, held, text, "Pixel");
        assert!(takes(Some(&evening), false, "music"));
        assert!(takes(Some(&evening), false, "the second one"));
        assert!(takes(Some(&shall), false, "yes please"));
        assert!(takes(Some(&evening), false, "okay"));
        assert!(!takes(Some(&evening), false, "and then we went home"));
        // What waits for a yes: a yes or a no, and nothing else -- talk in the room is not one.
        assert!(takes(None, true, "yes"));
        assert!(takes(None, true, "no, don't"));
        assert!(!takes(None, true, "so how was the trip"));
        // Nothing asked, or only a report shown: nothing is a reply.
        assert!(!takes(None, false, "yes"));
        let report = question("The backup is done.", &[], Asker::Waited { id: 1, chat: "c".into(), kind: "report".into() });
        assert!(!takes(Some(&report), false, "okay"));
    }

    #[test]
    fn what_waits_for_a_yes_is_answered_before_a_question_that_waited() {
        let waited = question("While you were away I wanted to ask: the domain?", &["Renew", "Let it lapse"], Asker::Waited { id: 2, chat: "c".into(), kind: "question".into() });
        let asked = question("A film or some music tonight?", &["A film", "Music"], of_host(1));
        // The bar shown over a question that waited: its Yes -- typed or pressed, asked as "Yes"
        // -- and what is said are the bar's, not the hidden question's (the review of 2026-12-22).
        let answers = |question: &Question, held: bool, spoken: bool, said: &str| answers_question(question, held, spoken, said, "Pixel");
        let takes = |question: Option<&Question>, held: bool, text: &str| takes_reply(question, held, text, "Pixel");
        assert!(!answers(&waited, true, false, "Yes"));
        assert!(!answers(&waited, true, true, "renew"));
        assert!(takes(Some(&waited), true, "yes please") && !takes(Some(&waited), true, "renew"));
        // Without the bar, the question that waited is answered as before: typed, anything;
        // said, what answers it.
        assert!(answers(&waited, false, false, "renew it next week") && takes(Some(&waited), false, "renew"));
        assert!(answers(&waited, false, true, "renew") && !answers(&waited, false, true, "open the browser"));
        // A turn's question waits on what is said next, whatever is shown.
        assert!(answers(&asked, true, true, "open the browser") && takes(Some(&asked), true, "music"));
    }

    #[test]
    fn what_is_said_is_the_buddys_whatever_it_begins_with_and_its_own_turns_leave_the_bar() {
        // Said while the bar is shown, Whisper's note of a sound before it: a reply taken, and
        // the answer to what waits for a yes (the review of 2026-12-22: taken for its own turn).
        assert!(takes_reply(None, true, "(laughs) Yes.", "Pixel"));
        assert!(may_agree(false, false, true));
        // Its own turns -- a picture ready, a press -- leave it waiting; the answer to a question
        // that waited is no yes to it either; and nothing is with no bar shown.
        assert!(!may_agree(true, false, true) && !may_agree(false, true, true) && !may_agree(false, false, false));
        // Said to the host outright, and nothing from an older device that does not say it.
        let own = serde_json::to_value(link::Ask { own: true, ..Default::default() }).unwrap();
        assert_eq!(own["own"], json!(true));
        let mut older = own.clone();
        older.as_object_mut().unwrap().remove("own");
        assert!(!serde_json::from_value::<link::Ask>(older).unwrap().own);
    }

    #[test]
    fn an_answer_said_over_its_asking_is_taken_whole_and_its_own_words_ask_again() {
        let evening = question("A film or some music tonight?", &["A film", "Music"], of_host(1));
        let said = evening.spoken();
        let over = |text: &str, awaited: Option<Awaits>| heard_over(text, &said, awaited, "Pixel");
        let asked = Some(Awaits::Question(&evening));
        // Its own words left out, "a film please" went as "please": whole, it names an answer
        // (the review of 2026-12-22). What names none is cut down as before.
        assert_eq!(over("a film please", asked), Overheard::Words("a film please".into()));
        assert_eq!(over("music please", asked), Overheard::Words("music please".into()));
        assert_eq!(over("or some music tonight, or cake please", asked), Overheard::Words("or cake please".into()));
        assert_eq!(over("or some cake please", asked), Overheard::Words("or some cake please".into()));
        // All its own words: never an answer -- it asks for one again.
        assert_eq!(over("A film", asked), Overheard::Again("Sorry, which one?"));
        // Nothing waiting for an answer: two words of its own and more is the buddy's, those two
        // alone are nothing.
        assert_eq!(over("a film please", None), Overheard::Words("a film please".into()));
        assert_eq!(over("A film", None), Overheard::Nothing);
        // A yes-or-no question, and the bar: yes or no; a question in words: again.
        let shall = question("Shall I close it?", &["Yes", "No"], of_host(2));
        assert_eq!(heard_over("close it", "Shall I close it?", Some(Awaits::Question(&shall)), "Pixel"), Overheard::Again("Sorry, yes or no?"));
        assert_eq!(heard_over("close SpatiQuill", "Shall I close SpatiQuill?", Some(Awaits::Bar), "Pixel"), Overheard::Again("Sorry, yes or no?"));
        assert_eq!(heard_over("Shall I? yes", "Shall I close SpatiQuill?", Some(Awaits::Bar), "Pixel"), Overheard::Words("yes".into()));
        let called = question("What is it called?", &[], of_host(3));
        assert_eq!(heard_over("it called", "What is it called?", Some(Awaits::Question(&called)), "Pixel"), Overheard::Again("Sorry, say it again?"));
        // In Indonesian when it was asked so.
        let malam = question("Mau nonton film atau dengar musik?", &["Film", "Musik"], of_host(4));
        assert_eq!(heard_over("Film atau Musik", &malam.spoken(), Some(Awaits::Question(&malam)), "Pixel"), Overheard::Again("Maaf, yang mana?"));
        assert_eq!(heard_over("tutup SpatiQuill", "Boleh saya tutup SpatiQuill sekarang?", Some(Awaits::Bar), "Pixel"), Overheard::Again("Maaf, ya atau tidak?"));
    }

    #[test]
    fn what_the_test_hook_reads_from_a_plain_file_is_told_once() {
        // (The review of 2026-12-22: opened again at its end, it was told over and over.)
        let file = std::env::current_exe().unwrap().with_extension(format!("heard-{}", std::process::id()));
        std::fs::write(&file, "called\nasked:yes\n").unwrap();
        let (tx, rx) = channel();
        test_heard(file.clone(), tx, || {});
        let mut told = Vec::new();
        while let Ok(heard) = rx.recv_timeout(Duration::from_millis(800)) {
            told.push(heard);
            assert!(told.len() <= 2, "read again and again");
        }
        let _ = std::fs::remove_file(&file);
        assert!(matches!(told.as_slice(), [Heard::Called, Heard::Asked { text, .. }] if text == "yes"), "{told:?}");
    }

    #[test]
    fn a_hush_or_stop_lets_a_turns_question_go_and_leaves_one_that_waited() {
        let mut asking = Asking::default();
        asking.waiting_now(vec![waited(1, "question")]);
        let first = asking.next(true).unwrap();
        asking.show(first);
        // One that waited: shown still, and the host's -- no Seen (the review of 2026-12-22).
        assert_eq!(asking.let_turn_go(), None);
        assert!(asking.shown.as_ref().is_some_and(|q| !q.of_turn()) && asking.waiting.len() == 1);
        // A turn's: let go, its host told.
        asking.show(question("A film or music?", &["A film", "Music"], of_host(9)));
        assert_eq!(asking.let_turn_go(), Some(Settled::Room { host: "cedar".into(), id: 9, answer: SKIPPED.into() }));
        // Its own dismiss lets one that waited go.
        let again = asking.next(true).unwrap();
        asking.show(again);
        assert_eq!(asking.let_go(), Some(Settled::Seen(1)));
    }

    #[test]
    fn a_reply_counts_from_when_its_asking_was_heard_out_not_from_what_it_says_after() {
        let asked = Instant::now();
        let quiet = asked + Duration::from_secs(3);
        // Still being said: not yet heard out.
        assert_eq!(heard_out(asked, None, true, Some(quiet)), None);
        // Said: heard out at its voice's quiet; with nothing heard after it (its sentence could
        // not be said), when it was asked. (Not asked aloud at all, there is no time for a reply:
        // `tend_awaiting`.)
        assert_eq!(heard_out(asked, Some((asked, None)), false, Some(quiet)), Some(quiet));
        assert_eq!(heard_out(asked, None, false, Some(asked - Duration::from_secs(60))), Some(asked));
        assert_eq!(heard_out(asked, None, false, None), Some(asked));
        // Once heard out it stays: a reminder said, the thinking tone, a picture's being ready
        // told later move its voice's quiet, not the time for a reply.
        let later = asked + Duration::from_secs(40);
        assert_eq!(heard_out(asked, Some((asked, Some(quiet))), true, Some(later)), Some(quiet));
        assert_eq!(heard_out(asked, Some((asked, Some(quiet))), false, Some(later)), Some(quiet));
        // Something else asked since: its own.
        assert_eq!(heard_out(later, Some((asked, Some(quiet))), true, Some(later)), None);
    }

    #[test]
    fn spoken_over_while_it_asks_they_are_answering() {
        let asked = question("Shall I close it?", &["Yes", "No"], of_host(1));
        let waited = question("While you were away I wanted to ask: tea?", &["Yes", "No"], Asker::Waited { id: 2, chat: "c".into(), kind: "question".into() });
        let report = question("The backup is done.", &[], Asker::Waited { id: 3, chat: "c".into(), kind: "report".into() });
        // A turn waits on its question: it goes on, with what they say next.
        assert_eq!(spoken_over(Some(&asked), false), Over::Answering);
        assert_eq!(spoken_over(Some(&asked), true), Over::Answering);
        // What waits for a yes, or a question that waited: kept, for what they say to decide.
        assert_eq!(spoken_over(None, true), Over::Awaited);
        assert_eq!(spoken_over(Some(&waited), false), Over::Awaited);
        assert_eq!(spoken_over(Some(&report), true), Over::Awaited);
        // Nothing asked: it stops, all of it.
        assert_eq!(spoken_over(None, false), Over::All);
        assert_eq!(spoken_over(Some(&report), false), Over::All);
    }

    #[test]
    fn a_turns_question_lives_as_long_as_its_turn_and_what_waited_comes_back_after_it() {
        let mut asking = Asking::default();
        // A turn's question, answered: to its host, with the choice named.
        assert_eq!(asking.show(question("A film or music?", &["A film", "Music"], of_host(7))), None);
        assert_eq!(asking.answer("the second one", "Pixel"), Some(Settled::Room { host: "cedar".into(), id: 7, answer: json!({"answer": "Music"}).to_string() }));
        assert!(asking.shown.is_none() && asking.answer("again", "Pixel").is_none());
        // Let go ("Not now", Stop): its host is told it was skipped.
        asking.show(question("A film or music?", &["A film", "Music"], of_host(8)));
        assert_eq!(asking.let_go(), Some(Settled::Room { host: "cedar".into(), id: 8, answer: SKIPPED.into() }));
        // Its turn stopped, done, failed: it goes, and nothing is said -- the host lets go of it.
        asking.show(question("A film or music?", &["A film", "Music"], of_host(9)));
        assert!(asking.drop_turn(None) && asking.shown.is_none());
        // Its host gone: only that host's goes.
        asking.show(question("A film or music?", &[], of_host(10)));
        assert!(!asking.drop_turn(Some("birch")) && asking.drop_turn(Some("cedar")));
        // A second question of a turn's: the first is let go, to its host.
        asking.show(question("First?", &[], of_host(11)));
        assert_eq!(asking.show(question("Second?", &[], of_host(12))), Some(Settled::Room { host: "cedar".into(), id: 11, answer: SKIPPED.into() }));
        asking.drop_turn(None);

        // What waited, shown when nothing else is: not while something is asked or answered.
        asking.waiting_now(vec![waited(1, "question"), waited(2, "report")]);
        assert!(asking.next(false).is_none());
        let first = asking.next(true).expect("the first that waited");
        assert!(first.text.starts_with("While you were away I wanted to ask: waited 1") && !first.of_turn());
        asking.show(first);
        assert!(asking.next(true).is_none(), "one at a time");
        // A turn's question over it: it goes back among the waiting, unseen -- no Seen.
        assert_eq!(asking.show(question("A film or music?", &[], of_host(13))), None);
        assert_eq!(asking.waiting.len(), 2);
        // Its turn over, what waited comes back, and answered goes on as a turn in its chat.
        asking.drop_turn(None);
        let again = asking.next(true).expect("what waited, again");
        assert!(matches!(again.from, Asker::Waited { id: 1, .. }));
        asking.show(again);
        assert_eq!(asking.answer("yes please", "Pixel"), Some(Settled::Answers { id: 1, chat: "chat-1".into(), answer: "Yes".into() }));
        // The report after it: read, it is seen, and waits no more.
        let report = asking.next(true).expect("the report");
        assert!(report.report() && !report.of_turn());
        asking.show(report);
        assert!(!asking.drop_turn(None), "a turn's end leaves what waited");
        assert_eq!(asking.let_go(), Some(Settled::Seen(2)));
        assert!(asking.waiting.is_empty() && asking.next(true).is_none());
        // One shown that is answered on another device is taken down.
        asking.waiting_now(vec![waited(5, "question")]);
        let shown = asking.next(true).unwrap();
        asking.show(shown);
        asking.waiting_now(Vec::new());
        assert!(asking.shown.is_none());
    }

    /// **What the host is asked to sort** (round 3 of the review of 2026-12-22): a request of the
    /// buddy's, with topics on; not its own turns, an answer to what waits for a yes or to a
    /// question, a look, the request right after the buddy chose the chat, two words or fewer, nor
    /// a yes or a no.
    #[test]
    fn a_request_is_sorted_by_the_host_unless_it_is_of_the_chat_it_is_asked_in() {
        let sorted = |text: &str| routable(text, true, false, false, false, false, false);
        assert!(sorted("which temple should I see first in Kyoto?"));
        assert!(sorted("(laughs) plan my trip to Kyoto"));
        for of_its_chat in ["thanks", "go on", "yes please", "no, don't", "ya, tutup aja", "sure, go ahead"] {
            assert!(!sorted(of_its_chat), "{of_its_chat:?}");
        }
        // Three words are the host's to keep where they are, without asking (`topics::route`).
        assert!(sorted("make it shorter"));
        let text = "plan my trip to Kyoto in April";
        assert!(!routable(text, false, false, false, false, false, false), "topics off");
        assert!(!routable(text, true, true, false, false, false, false), "its own turn");
        assert!(!routable(text, true, false, true, false, false, false), "an answer to what waits for a yes");
        assert!(!routable(text, true, false, false, true, false, false), "an answer to a question");
        assert!(!routable(text, true, false, false, false, true, false), "a look");
        assert!(!routable(text, true, false, false, false, false, true), "right after the buddy chose the chat");
    }

    /// A request the host moved elsewhere comes out of the chat it was put in; a chat that leaves
    /// with nothing in it is the new topic, or goes; the everyday chat stays.
    #[test]
    fn a_moved_request_comes_out_of_its_chat_and_an_empty_one_is_the_new_topic_or_goes() {
        let asked = |text: &str| Said { role: "user".into(), text: text.into(), ..Default::default() };
        let answered = Said { role: "assistant".into(), text: "Hello.".into(), ..Default::default() };
        let main = Chat { id: spatipal_core::topics::main_id(""), said: vec![asked("hello"), answered.clone(), asked("plan my trip to Kyoto")], ..Default::default() };
        let plus = Chat { id: "plus".into(), title: "plan my garden".into(), said: vec![asked("plan my garden")], ..Default::default() };
        let mut chats = vec![main.clone(), plus.clone()];
        // Out of the everyday chat, which keeps the rest.
        assert_eq!(moved_out(&mut chats, &main.id, "plan my trip to Kyoto", Some("Trip to Kyoto"), true), None);
        assert_eq!(chats[0].said, [asked("hello"), answered.clone()]);
        // A "+" chat with nothing else in it: the new topic itself.
        assert_eq!(moved_out(&mut chats, "plus", "plan my garden", Some("Garden plan"), false).as_deref(), Some("plus"));
        assert!(chats[1].said.is_empty() && chats[1].title == "Garden plan");
        // Moved to a chat there is: it goes. The everyday chat stays, even empty, when it is kept.
        let mut chats = vec![Chat { id: spatipal_core::topics::main_id(""), said: vec![asked("tell me more")], ..Default::default() }, plus.clone()];
        assert_eq!(moved_out(&mut chats, "plus", "plan my garden", None, false), None);
        assert_eq!(moved_out(&mut chats, &main.id, "tell me more", None, true), None);
        assert_eq!(chats.iter().map(|c| (c.id.as_str(), c.said.len())).collect::<Vec<_>>(), [(main.id.as_str(), 0)]);
        // A chat not in the list, or words not in it: nothing changes.
        assert_eq!(moved_out(&mut chats, "gone", "plan my garden", None, false), None);
        assert!(!taken_out(&mut chats[0], "never said"));
    }

    /// **A chat deleted here is refused after the window starts again** (the review of 2026-12-24):
    /// the list of what was deleted was in the window's memory only, and a host that still had the
    /// chat -- an answer kept, sent on -- gave it back to the window started again. It is kept as a
    /// host keeps it (`store::forget_conversation`, in SpatiPal's folder: the id and a hash of the
    /// first thing said, never the words): known again with nothing in memory, and one begun anew
    /// under the id is not refused.
    #[test]
    fn a_chat_deleted_here_is_refused_after_the_window_starts_again() {
        let dir = std::env::temp_dir().join(format!("spatipal-deleted-here-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        store::keep_in(dir.clone());
        let said = |role: &str, text: &str, at: u64| Said { role: role.into(), text: text.into(), at, ..Default::default() };
        let trip = Chat { id: "1766500000-0a1b-0deleted0".into(), said: vec![said("user", "plan my trip", 300), said("assistant", "Gladly.", 301)], ..Default::default() };
        let mut forgotten = std::collections::HashMap::new();
        deleted(&mut forgotten, &trip);
        assert!(deleted_here(&forgotten, &trip));
        // Started again: nothing in memory.
        let started_again = std::collections::HashMap::new();
        assert!(deleted_here(&started_again, &trip), "a chat deleted here came back after the window started again");
        assert!(!deleted_here(&started_again, &Chat { said: vec![said("user", "what time is it", 400)], ..trip.clone() }));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// **A chat deleted here is not taken again as a host has it, but one begun anew under its id
    /// is** (the review of round 3B, 2026-12-23): the everyday chat deleted, and talked in again
    /// here or on another device, was refused for the rest of the session.
    #[test]
    fn a_chat_deleted_here_is_refused_as_a_host_has_it_and_one_begun_anew_under_its_id_is_not() {
        let said = |role: &str, text: &str, at: u64| Said { role: role.into(), text: text.into(), at, ..Default::default() };
        let main = spatipal_core::topics::main_id("");
        let deleted = Chat { id: main.clone(), said: vec![said("user", "hello there", 100), said("assistant", "Hello!", 101)], ..Default::default() };
        let forgotten: std::collections::HashMap<String, Option<Said>> = [(main.clone(), deleted.said.first().cloned()), ("topic".to_string(), Some(said("user", "plan my garden", 50)))].into();
        // What the host still had of it, and more of it: not taken.
        assert!(deleted_here(&forgotten, &deleted));
        let mut more = deleted.clone();
        more.said.push(said("user", "and now", 102));
        assert!(deleted_here(&forgotten, &more));
        assert!(deleted_here(&forgotten, &Chat { id: "topic".into(), said: vec![said("user", "plan my garden", 50)], ..Default::default() }));
        assert!(deleted_here(&forgotten, &Chat { id: main.clone(), ..Default::default() }));
        // The everyday chat begun anew, here or on another device: taken.
        assert!(!deleted_here(&forgotten, &Chat { id: main.clone(), said: vec![said("user", "what time is it right now please", 200), said("assistant", "Ten past nine.", 201)], ..Default::default() }));
        // A chat never deleted here: taken.
        assert!(!deleted_here(&forgotten, &Chat { id: "other".into(), said: vec![said("user", "hello there", 100)], ..Default::default() }));
    }

    /// **An everyday chat begun for a request alone goes with it** (the review of round 3B,
    /// 2026-12-23): from a fresh start the first request is put in a new everyday chat; moved to a
    /// topic, the chat was left in the list empty -- a row "Everyday" with nothing in it, no file
    /// and on no other device. It goes, and is never taken for the new topic: its id is the
    /// everyday chat's.
    #[test]
    fn an_everyday_chat_begun_for_a_moved_request_alone_goes_with_it() {
        let asked = |text: &str| Said { role: "user".into(), text: text.into(), ..Default::default() };
        let fresh = || vec![Chat { id: spatipal_core::topics::main_id(""), title: spatipal_core::topics::MAIN_TITLE.into(), said: vec![asked("plan my trip to Kyoto")], ..Default::default() }];
        let mut chats = fresh();
        assert_eq!(moved_out(&mut chats, &spatipal_core::topics::main_id(""), "plan my trip to Kyoto", Some("Trip to Kyoto"), false), None);
        assert!(chats.is_empty(), "{chats:?}");
        let mut chats = fresh();
        assert_eq!(moved_out(&mut chats, &spatipal_core::topics::main_id(""), "plan my trip to Kyoto", None, false), None);
        assert!(chats.is_empty(), "{chats:?}");
    }

    /// **A question it asks aloud in a turn is answered in the buddy's own words** (2026-12-27):
    /// the turn waits on them, but the ears were told that it was still being answered, and of what
    /// was said without its name took only a yes, a no or a choice: "What shall I call it?" -- "the
    /// trip to Kyoto" was let go.
    #[test]
    fn while_its_question_waits_it_is_not_being_answered() {
        let asked = question("What shall I call it?", &[], of_host(1));
        assert!(being_answered(true, true, None, false));
        assert!(!being_answered(true, true, Some(&asked), true));
        // Asked with its voice off, nobody has heard it: its name, as before. A question that
        // waited is not the turn's. And what was typed is not followed without its name at all.
        assert!(being_answered(true, true, Some(&asked), false));
        let waited = question("While you were away I wanted to ask: tea?", &["Yes", "No"], Asker::Waited { id: 2, chat: "c".into(), kind: "question".into() });
        assert!(being_answered(true, true, Some(&waited), true));
        assert!(!being_answered(true, false, None, false) && !being_answered(false, true, None, false));
    }

    /// **What there was of an answer whose host was lost gives way to the host's own** (2026-12-27):
    /// the link is known to be gone seconds after it is, and the host has finished the answer by
    /// then. Kept with the time it was noticed, the half was the newer of the two: the whole answer
    /// was not taken when the host was back, and the half went over it on the host.
    #[test]
    fn what_there_was_of_an_answer_whose_host_was_lost_gives_way_to_the_whole() {
        let said = |role: &str, text: &str, at: u64| Said { role: role.into(), text: text.into(), at, ..Default::default() };
        let now = store::now();
        // Asked fifteen seconds ago, and finished on the host three seconds after.
        let asked = Chat { id: "c".into(), said: vec![said("user", "tell me of the harbour", now - 15)], updated: now - 15, ..Default::default() };
        let mut here = asked.clone();
        kept_unfinished(&mut here, said("assistant", "The harbour was", now));
        assert_eq!(here.said.len(), 2, "shown and kept meanwhile");
        let mut whole = asked.clone();
        whole.said.push(said("assistant", "The harbour was built in 1890.", now - 12));
        whole.updated = now - 12;
        assert!(here.older_than(&whole) && !whole.older_than(&here), "the half stands over the whole");
        // Finished within the second it was asked in, or by a clock behind: the host's all the same.
        whole.updated = asked.updated;
        assert!(here.older_than(&whole) && !whole.older_than(&here));
        // And over the question alone, which is all a host that stopped has.
        assert!(asked.older_than(&here));
    }

    /// **The chat the buddy opened while it answers stays open** (2026-12-27): as the answer ended
    /// the window went back to the chat it was asked in, and what was typed in the other -- "+" --
    /// was asked there.
    #[test]
    fn the_chat_opened_while_it_answers_stays_open() {
        assert_eq!(open_after(Some("new"), Some("a"), "a").as_deref(), Some("new"));
        assert_eq!(open_after(Some("a"), Some("a"), "a").as_deref(), Some("a"));
        assert_eq!(open_after(None, Some("a"), "a").as_deref(), Some("a"));
        // One asked in from another device, nothing being answered here: shown, as before; and not
        // while an answer is given here in another.
        assert_eq!(open_after(Some("b"), None, "a").as_deref(), Some("a"));
        assert_eq!(open_after(Some("b"), Some("b"), "a").as_deref(), Some("b"));
    }

    #[test]
    fn a_conversation_goes_on_in_the_last_chat_only_while_it_is_recent() {
        let now = 1_000_000;
        let chat = |hours_ago: u64| Chat { updated: now - hours_ago * 3600, ..Default::default() };
        let chats = [chat(30), chat(2)];
        // Spoken anew, days after the chat open: a new chat; hours after, within 4: that one.
        assert_eq!(chat_to_go_on(&chats, Some(0), Some(false), 4, now), None);
        assert_eq!(chat_to_go_on(&chats, Some(1), Some(false), 4, now), Some(1));
        // Never: a new chat for every conversation -- but a follow-up goes on in its own.
        assert_eq!(chat_to_go_on(&chats, Some(1), Some(false), 0, now), None);
        assert_eq!(chat_to_go_on(&chats, Some(1), Some(true), 0, now), Some(1));
        // Typed: the chat the buddy has open, however old.
        assert_eq!(chat_to_go_on(&chats, Some(0), None, 4, now), Some(0));
        // None open: the latest by when it changed, not the first in the list.
        assert_eq!(chat_to_go_on(&chats, None, Some(false), 4, now), Some(1));
        assert_eq!(chat_to_go_on(&chats, None, Some(false), 1, now), None);
        // A task's chat, though the latest, is not fallen into.
        let chats = [chat(2), Chat { id: Chat::of_task(3), ..chat(0) }];
        assert_eq!(chat_to_go_on(&chats, None, Some(false), 4, now), Some(0));
    }
}

/// hemera's voice library, by name.
/// What the thread that makes a picture, a video or an object says.
enum Crafting {
    /// How far it is, as a line.
    Far(String),
    /// It is there, or why not; with what it was, as it is said.
    Done(&'static str, Result<spatipal_core::make::Made, String>),
}

fn ureq_voices(hemera: &Hemera) -> Vec<String> {
    let Ok(reply) = ureq_get(&format!("{}/v1/audio/voices", hemera.base())) else { return Vec::new() };
    reply.get("data").and_then(Value::as_array).into_iter().flatten().filter_map(|v| v.get("id").and_then(Value::as_str).map(str::to_string)).collect()
}

fn ureq_get(url: &str) -> Result<Value, String> {
    // Through the voice crate's client, which already knows how hemera answers.
    let hemera = Hemera::new(url.rsplit_once("/v1/").map(|(b, _)| b).unwrap_or(url));
    hemera.get_json(&url[hemera.base().len()..])
}

fn spoken_voice(s: &Settings) -> Spoken {
    Spoken {
        model: s.speech_model.clone(),
        name: (!s.voice.is_empty()).then(|| s.voice.clone()),
        described: (!s.described.is_empty()).then(|| s.described.clone()),
    }
}

/// What the pal is told when the buddy pressed where it pointed (`show_where`): in the chat as
/// theirs, since it is what they did.
const PRESSED: &str = "(I pressed it.)";
/// What the pal is asked when a picture it began is there.
const READY: &str = "(The picture you began is ready: ";
fn ready(place: &str) -> String {
    format!("{READY}{place}. Look at it with read_file and tell me in a sentence or two how it came out. Only if it clearly is not what I asked for, make it once more.)")
}

/// `SPATIPAL_TEST_HEARD=<a named pipe>`: **for tests only**, what the ears would tell, a line at a
/// time -- `interrupted`, `called`, `asked:<words>`, `reply:<words>`, `over:<words>` -- given to the window as
/// the ears give it, so that a test drives speaking over it, answering by voice and replying
/// without its name through the real host and mind, with no microphone and nobody speaking. Read
/// on a thread of its own, which waits on the pipe (opened again after each writer): nothing is
/// looked at on a timer. **A plain file is read once**: opened again at its end, the same lines
/// were told over and over, as fast as they could be read (the review of 2026-12-22).
fn test_heard(fifo: std::path::PathBuf, heard: Sender<Heard>, wake: impl Fn() + Send + 'static) {
    use std::io::BufRead;
    log::warn!("SPATIPAL_TEST_HEARD: what is heard is read from {}", fifo.display());
    let spawned = std::thread::Builder::new().name("test-heard".into()).spawn(move || loop {
        // (A pipe is neither a plain file nor a folder; whatever cannot be told is read once.)
        let again = std::fs::metadata(&fifo).is_ok_and(|m| !m.is_file() && !m.is_dir());
        let Ok(pipe) = std::fs::File::open(&fifo) else {
            log::warn!("SPATIPAL_TEST_HEARD: {} cannot be read", fifo.display());
            return;
        };
        if !again {
            log::warn!("SPATIPAL_TEST_HEARD: {} is no pipe: read once", fifo.display());
        }
        for line in std::io::BufReader::new(pipe).lines().map_while(Result::ok) {
            let line = line.trim_end();
            let told = match line.split_once(':') {
                _ if line == "interrupted" => Heard::Interrupted,
                _ if line == "called" => Heard::Called,
                _ if line == "hearing" => Heard::Ear(Ear::Hearing),
                _ if line == "quiet" => Heard::Ear(Ear::Quiet),
                Some(("asked", words)) => Heard::Asked { text: words.trim().to_string(), ended: Instant::now(), follow_up: true },
                Some(("reply", words)) => Heard::Reply { text: words.trim().to_string(), ended: Instant::now(), over: false },
                Some(("over", words)) => Heard::Reply { text: words.trim().to_string(), ended: Instant::now(), over: true },
                _ => {
                    log::warn!("SPATIPAL_TEST_HEARD: {line:?} is nothing the ears say");
                    continue;
                }
            };
            log::info!("test: heard {line:?}");
            if heard.send(told).is_err() {
                return;
            }
            wake();
        }
        if !again {
            return;
        }
    });
    if let Err(e) = spawned {
        log::warn!("SPATIPAL_TEST_HEARD: no thread for it: {e}");
    }
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let background = std::env::var("SPATIPAL_BACKGROUND").as_deref() == Ok("1") || std::env::args().any(|a| a == "--background");
    // Another start in this room: the one running shows its window, and this one goes. The SDK's
    // one process for each room (`spatiand_app::instance`), as SpatiQuill's and SpatiShelf's: a
    // socket of SpatiPal's own, for each user and not each room, had a SpatiPal started in a test
    // room open the real session's window and go; on the Mac a start's word was read as nothing
    // and no window opened; and with no runtime folder the socket was in /tmp for anyone to take.
    let listener = match instance::start("spatipal", None) {
        instance::Start::HandedOver => return,
        instance::Start::Runs(listener) => listener,
    };
    let run = move || -> Result<(), String> {
        let app = App::connect(APP_ID)?;
        if !app.assisting() {
            log::warn!("not started by the room as its assistant: the room will refuse what it is asked");
        }
        let (saved, unread) = Settings::read();
        let settings = saved.clone();
        // The room's AI settings: carried over from this app's older files the first time.
        let ai = spatiand_app::ai::settings();
        let waker = app.waker();
        let voice = Voice::start(Hemera::new(&ai.hemera), spoken_voice(&settings), settings.spoken);
        let w = waker.clone();
        voice.set_waker(move || w.wake());
        let (asks_tx, room_asks) = channel();
        let w = waker.clone();
        let hosts = host::Hosts::new(move || w.wake());
        let (heard_tx, heard) = channel();
        if let Some(fifo) = std::env::var_os("SPATIPAL_TEST_HEARD") {
            let w = waker.clone();
            test_heard(fifo.into(), heard_tx.clone(), move || w.wake());
        }
        let (lists_tx, lists) = channel();
        let (makers, made) = (channel(), channel());
        let name = Arc::new(Mutex::new(settings.name.clone()));
        let mut pal = Pal {
            app,
            window: None,
            painter: None,
            size: WINDOW,
            ready: false,
            dirty: true,
            ui: Window::new(),
            pack: pack::Pack::built_in(&saved),
            settings,
            saved,
            pals: pack::folders(),
            remembers: String::new(),
            memory: Vec::new(),
            services: Vec::new(),
            profiles: Vec::new(),
            signing_in: None,
            came_back: std::sync::mpsc::channel(),
            folders: {
                let waker = waker.clone();
                watch::Folders::new(move || waker.wake())
            },
            making: Vec::new(),
            ai,
            chats: Vec::new(),
            current: None,
            answering: None,
            look: false,
            trouble: None,
            held: None,
            voice,
            hosts,
            room_asks,
            host_sent: channel(),
            says_from: Default::default(),
            elsewhere: false,
            yes_waits: false,
            asking: Asking::default(),
            turn_spoken: false,
            awaited: None,
            again: None,
            tone: false,
            answers: None,
            moving: None,
            moved: false,
            chose: false,
            unconfirmed: None,
            forgotten: Default::default(),
            here_at: None,
            asks: asks_tx,
            ears: None,
            heard_tx,
            heard,
            conversation: Arc::new(Conversation::new()),
            ear: Ear::Quiet,
            warmed: None,
            warm_due: None,
            prime_due: false,
            asked_at: None,
            drawn_speaking: false,
            listen_again: None,
            deaf: false,
            mic_by: None,
            mic_in_use: None,
            unwritten: false,
            card_at: None,
            name,
            waker,
            listener,
            due_at: None,
            voices: Vec::new(),
            characters: store::characters(),
            lists,
            lists_tx,
            makers: Vec::new(),
            makers_rx: makers.1,
            makers_tx: makers.0,
            crafting: None,
            pointed: false,
            pressed_due: false,
            ready_due: None,
            looked_alone: 0,
            made_rx: made.1,
            made_tx: made.0,
            leaving: false,
            away: false,
            state: "",
            finished_at: None,
            work: Default::default(),
            work_told: "",
            stirred: None,
            interrupted: None,
        };
        // A settings file that is there and does not read: said, in the log now and in the
        // window when it opens (`read_settings`); the usual ones meanwhile, the file left alone.
        if let Some(why) = unread {
            pal.say_trouble(&format!("{why} {UNREAD}"));
        }
        // The pal chosen, over the settings: its name, voice and chats from the start.
        pal.load_pack();
        pal.held_since_kept();
        *pal.name.lock().unwrap() = pal.settings.name.clone();
        pal.conversation.set_muted(!pal.settings.spoken);
        pal.conversation.hear_all(pal.settings.hear_all);
        pal.voice.set_voice(spoken_voice(&pal.settings), Hemera::new(&pal.ai.hemera));
        pal.chats = store::chats_with(&pal.settings.pal);
        if !background {
            pal.open_window();
        }
        pal.run()
    };
    // (The listener goes with the Pal, its socket with it if it is still its own.)
    let result = run();
    if let Err(e) = result {
        log::error!("{e}");
        std::process::exit(1);
    }
}
