//! SpatiPal: Spatiand's assistant (`docs/ai-integrations.md`).
//!
//! A voice, ears and hands in the room. It hears its name ("Hei Pixel, ..."), answers aloud from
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
/// The trouble line when the brain's thread has gone.
/// Said when the host that was answering can no longer be reached.
const HOST_GONE: &str = "The host that was answering is out of reach. What it had said is kept.";
/// The owner, 2026-12-19: "No host available, spatipal disabled. I will not make local ai,
/// especially on beam-pro." The mind is a host's and nowhere else.
const NO_HOST: &str = "None of your hosts is on. SpatiPal's mind is kept by a host: start Spatiand's host on one of your computers.";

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
    /// SpatiPal's own, as kept in `assistant.json`: Pixel's name, personality, figure and voice
    /// among them.
    saved: Settings,
    /// The pal it is -- Pixel, built in, or the one chosen -- and the pals installed.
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
    /// The question the pal is asking, shown over the field.
    question: Option<Question>,
    /// What waits for the buddy on the host, as it last said: shown one at a time.
    waiting: Vec<store::Waiting>,
    /// The next turn asked is the answer to this one of them.
    answers: Option<u64>,
    /// A request whose conversation the host is being asked for (`spatipal_core::topics`):
    /// the asking's number, the words, and how they were spoken. Asked when that comes.
    routing: Option<(u64, String, Option<(Instant, bool)>)>,
    /// The request being asked has been routed: it goes on in the chat open.
    routed: bool,
    /// The room's answers to what was said to a host (`to_host`).
    host_sent: (Sender<String>, Receiver<String>),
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
            listening: $pal.settings.hear_all && $pal.ears.is_some(),
            look: $pal.look,
            status: match $pal.crafting.as_ref().filter(|_| matches!($pal.state, "idle" | "listening" | "checking" | "attentive")).or($pal.mic_in_use.as_ref()) {
                Some(line) if $pal.crafting.as_ref() == Some(line) || (($pal.settings.listening || $pal.settings.hear_all) && !$pal.deaf && matches!($pal.state, "idle" | "listening" | "checking" | "attentive" | "hearing" | "transcribing")) => line.as_str(),
                _ => status($pal.state, ($pal.settings.listening || $pal.settings.hear_all) && !$pal.deaf, $pal.settings.hear_all),
            },
            trouble: $pal.trouble.as_ref().filter(|(_, at)| at.elapsed() < Duration::from_secs(8)).map(|(t, _)| t.as_str()),
            held: $pal.held.as_ref().filter(|(_, at)| at.elapsed() < HELD_SHOWN).map(|(t, _)| t.as_slice()),
            question: $pal.question.as_ref().map(|q| ui::Asked { text: &q.text, choices: &q.choices, free: q.free, report: q.report() }),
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
}

enum Asker {
    /// The turn being answered: it goes on with the answer.
    Turn(Sender<String>),
    /// What waited on the host (`store::Waiting`): its number, its chat, its kind.
    Waited { id: u64, chat: String, kind: String },
}

impl Question {
    fn report(&self) -> bool {
        matches!(&self.from, Asker::Waited { kind, .. } if kind != "question")
    }

    /// The answer `said` is, if it is one: a choice by its words or its number, else the
    /// buddy's own words where those are taken.
    fn answer(&self, said: &str) -> Option<String> {
        let said = said.trim();
        let plain = |t: &str| t.trim().trim_end_matches(['.', '!', '?']).to_lowercase();
        if let Some(choice) = self.choices.iter().find(|c| plain(c) == plain(said)) {
            return Some(choice.clone());
        }
        if let Some(choice) = plain(said).parse::<usize>().ok().and_then(|n| self.choices.get(n.checked_sub(1)?)) {
            return Some(choice.clone());
        }
        (self.free && !said.is_empty()).then(|| said.to_string())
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
                self.ears = Some(ears::start(
                    microphone,
                    VoiceSettings::of(&self.ai).in_folder(&store::shared()),
                    self.name.clone(),
                    self.voice.clone(),
                    self.conversation.clone(),
                    self.heard_tx.clone(),
                    move || waker.wake(),
                ));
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

    /// The chat a new turn goes in. Typed, the one open (the buddy chose it). Spoken (`Some`,
    /// with whether it follows on in the conversation): a follow-up goes on in the chat open; a
    /// conversation begun anew goes on in it only if that was "Go on in the last chat"'s hours
    /// ago or less -- never, with Never -- and else in a new chat. With none open, the latest by
    /// when it was changed, if it is recent enough.
    fn chat_for_turn(&mut self, spoken: Option<bool>) -> usize {
        // None open (a voice turn with no window since it started, the open chat deleted): the
        // list is as it was read then, and the last chat may be another machine's since.
        if self.current_index().is_none() {
            self.read_chats_again();
        }
        let i = match chat_to_go_on(&self.chats, self.current_index(), spoken, self.settings.continue_hours, store::now()) {
            Some(i) => i,
            None => {
                let id = begin_chat(&mut self.chats, &self.settings.pal);
                self.chats.iter().position(|c| c.id == id).unwrap_or(0)
            }
        };
        self.current = Some(self.chats[i].id.clone());
        i
    }

    /// The chat a routed request goes on in is the one open: `chat` by its id (the everyday
    /// chat is begun if there is none yet), or a new topic titled `new`; with neither, the one
    /// it would have gone on in, as with no topics -- but a new conversation is the everyday
    /// chat, not an empty one.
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
        warm::warm(Hemera::new(&self.ai.hemera), wanted, now);
    }

    /// The answer being given stops: the brain first, so that nothing more of it is said, and
    /// what of it was shown is kept in its chat as it is. What the brain still says of it is not
    /// this window's any more (`told` goes by the turn's number).
    fn cut_answer(&mut self) {
        // A host's answer is stopped there, and kept there: the chat comes back with it.
        if let Some((_, host)) = self.hosts.turn.take() {
            self.to_host(&host, &Up::Stop);
            self.answering = None;
            return;
        }
        let Some(a) = self.answering.take() else { return };
        let (chat, said) = so_far(a);
        self.keep_answer(&chat, said);
    }

    /// A question is shown over the field and said aloud.
    fn show_question(&mut self, question: Question) {
        // One already there gives way: let go, as if the buddy had.
        self.let_question_go();
        log::info!("asking the buddy: {:?} ({} choices)", question.text.chars().take(60).collect::<String>(), question.choices.len());
        self.voice.say(&question.text);
        self.question = Some(question);
        self.open_window();
        self.dirty = true;
    }

    /// What waited for the buddy on the host, the oldest first, when nothing else is asked or
    /// being answered.
    fn next_waiting(&mut self) {
        if self.question.is_some() || self.answering.is_some() || self.answers.is_some() {
            return;
        }
        let Some(next) = self.waiting.first().cloned() else { return };
        let text = if next.kind == "question" { format!("While you were away I wanted to ask: {}", next.text) } else { next.text.clone() };
        self.show_question(Question { text, choices: next.choices, free: next.free, from: Asker::Waited { id: next.id, chat: next.chat, kind: next.kind } });
    }

    /// The buddy's answer to the question shown: a choice, or their own words.
    fn answer_question(&mut self, said: &str) {
        let Some(question) = self.question.as_ref() else { return };
        let Some(answer) = question.answer(said) else {
            self.say_trouble("Choose one of the answers shown.");
            return;
        };
        let Some(question) = self.question.take() else { return };
        self.voice.hush();
        self.dirty = true;
        match question.from {
            Asker::Turn(reply) => {
                log::info!("the buddy answered: {answer:?}");
                let _ = reply.send(json!({ "answer": answer }).to_string());
            }
            Asker::Waited { id, chat, kind } => {
                self.waiting.retain(|w| w.id != id);
                if kind != "question" {
                    if let Some(host) = self.hosts.holder(&self.ai.pal_host) {
                        self.to_host(&host, &Up::Seen { id });
                    }
                    self.next_waiting();
                    return;
                }
                // The answer goes on in the question's chat, as a turn of its own.
                if self.chats.iter().any(|c| c.id == chat) {
                    self.current = Some(chat);
                }
                self.answers = Some(id);
                self.ask(answer, None);
                self.answers = None;
            }
        }
    }

    /// The question shown is let go without an answer; a report is read.
    fn let_question_go(&mut self) {
        let Some(question) = self.question.take() else { return };
        self.dirty = true;
        match question.from {
            Asker::Turn(reply) => {
                let _ = reply.send(json!({ "skipped": true }).to_string());
            }
            Asker::Waited { id, .. } => {
                self.waiting.retain(|w| w.id != id);
                if let Some(host) = self.hosts.holder(&self.ai.pal_host) {
                    self.to_host(&host, &Up::Seen { id });
                }
                self.next_waiting();
            }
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
                self.say_trouble(&format!("The host could not be asked: {why}"));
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
        // (The pal's own folder, for its photos: this machine's word, not the model's.)
        let mut with = with.clone();
        with["own"] = json!(self.pack.dir.to_string_lossy());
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
        let _ = self.app.room_ask(&json!({"do": "notice", "text": format!("{}\n{}", self.settings.name, line)}).to_string(), channel().0);
        // Something it says by itself begins no conversation: what is said after needs its name.
        self.conversation.typed();
    }

    /// A chat as a host has it: kept here if it is newer than this machine's, shown, and the
    /// one a turn goes on in -- the conversation is the same on whichever device.
    fn take_chat(&mut self, chat: Chat) {
        if chat.id.is_empty() {
            return;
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
        if self.answering.as_ref().is_none_or(|a| a.chat == chat.id) {
            self.current = Some(chat.id);
        }
        self.dirty = true;
    }

    /// What the room said of its hosts, or passed on from one.
    fn host_said(&mut self, said: host::Said) {
        match said {
            host::Said::Linked { fingerprint, name, glasses } => {
                log::info!("the host {name} is linked");
                self.hosts.glasses = glasses;
                self.hosts.link(fingerprint.clone(), name);
                self.to_host(&fingerprint, &Up::Hello { name: host::device_name(), glasses });
            }
            host::Said::Unlinked(fingerprint) => {
                let name = self.hosts.linked.iter().find(|h| h.fingerprint == fingerprint).map(|h| h.name.clone()).unwrap_or_default();
                log::info!("the host {name} is no longer linked");
                self.hosts.linked.retain(|h| h.fingerprint != fingerprint);
                self.tend_ears();
                // A request whose conversation it was being asked for: asked where it would have gone.
                if let Some((_, text, spoken)) = self.routing.take() {
                    self.go_to(None, None);
                    self.routed = true;
                    self.ask(text, spoken);
                }
                // It was answering: what there is of the answer is kept here. If the host goes
                // on and finishes it, its chat is the newer one when it is linked again.
                if self.hosts.turn.as_ref().is_some_and(|(_, host)| *host == fingerprint) {
                    self.hosts.turn = None;
                    if let Some(a) = self.answering.take() {
                        let (chat, said) = so_far(a);
                        self.keep_answer(&chat, said);
                    }
                    self.voice.set_generating(false);
                    self.voice.set_thinking(false);
                    self.say_trouble(HOST_GONE);
                }
                self.dirty = true;
            }
            host::Said::From(from, down) => match down {
                Down::Welcome { holder, name } => {
                    log::info!("the host {name} {} the session", if holder { "holds" } else { "does not hold" });
                    self.hosts.holds(&from, holder);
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
                        self.dirty = true;
                    }
                }
                Down::Chat(chat) => self.take_chat(*chat),
                // Where the request waiting belongs: asked there.
                Down::Routed { tag, chat, new } => {
                    if let Some((_, text, spoken)) = self.routing.take_if(|(asked, _, _)| *asked == tag) {
                        self.go_to(chat, new);
                        self.routed = true;
                        self.ask(text, spoken);
                    }
                }
                // Asked as this window's own mind asks: of the room, or of the pal's figure here.
                Down::Room { id, ask } => {
                    let (answer, answered) = channel();
                    self.hosts.wait_for(&from, id, answered);
                    let _ = self.asks.send((ask, answer));
                }
                Down::Say { text } => self.voice.say(&text),
                Down::Hush => self.voice.hush(),
                Down::Thinking { on } => self.voice.set_thinking(on),
                Down::Generating { on } => self.voice.set_generating(on),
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
                    self.waiting = items;
                    // One shown that waits no more (answered on another device) is taken down.
                    if matches!(self.question.as_ref().map(|q| &q.from), Some(Asker::Waited { id, .. }) if !self.waiting.iter().any(|w| w.id == *id)) {
                        self.question = None;
                        self.dirty = true;
                    }
                    self.next_waiting();
                }
                Down::Notice { line } => {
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

    /// Ask the brain. `spoken`: when the buddy stopped speaking, and whether it followed on in
    /// the conversation; `None` when typed.
    /// Have hemera ready again once the settings have been left alone a moment.
    fn warm_soon(&mut self) {
        self.warm_due = Some(Instant::now() + Duration::from_secs(2));
    }

    fn ask(&mut self, text: String, spoken: Option<(Instant, bool)>) {
        let ended = spoken.map(|(ended, _)| ended);
        // (What the buddy asks, not a picture's being ready, lets the pal look by itself again.)
        if !text.starts_with(READY) {
            self.looked_alone = 0;
        }
        // What the pal pointed out before is over with whatever is asked now.
        if std::mem::take(&mut self.pointed) {
            let _ = self.app.room_ask(&json!({"do": "mark", "clear": true}).to_string(), channel().0);
        }
        // A question is being asked: what is typed or said is its answer.
        if self.question.as_ref().is_some_and(|q| !q.report()) && self.answers.is_none() {
            self.answer_question(&text);
            return;
        }
        // No host, no mind: said, and nothing is asked or kept.
        let Some(host) = self.hosts.holder(&self.ai.pal_host) else {
            self.say_trouble(NO_HOST);
            return;
        };
        // **Which conversation it belongs in** is asked first (`spatipal_core::topics`): the
        // everyday chat, a topic, a new one. Not for its own turns, an answer to what waits
        // for a yes, or a look: those are of the chat they came in.
        let routed = std::mem::take(&mut self.routed);
        if !routed && self.settings.topics && !text.starts_with('(') && self.held.is_none() && self.answers.is_none() && !self.look {
            let tag = self.hosts.next_tag();
            let follow_up = spoken.map(|(_, follow_up)| follow_up);
            let current = match chat_to_go_on(&self.chats, self.current_index(), follow_up, self.settings.continue_hours, store::now()) {
                Some(i) => self.chats[i].id.clone(),
                None => spatipal_core::topics::main_id(&self.settings.pal),
            };
            self.to_host(&host, &Up::Route { tag, text: text.clone(), current, pal: self.settings.pal.clone(), ai: self.pal_ai() });
            self.routing = Some((tag, text, spoken));
            return;
        }
        if spoken.is_none() && text != PRESSED {
            // Typed, or its own turn when a picture is there: what is said aloud after its
            // answer needs its name -- talk in the room after it is not for it.
            self.conversation.typed();
        }
        if self.answering.is_some() {
            self.cut_answer();
            self.voice.hush();
        }
        // (Routed, it is the chat open: the one the host named.)
        let i = match self.current_index().filter(|_| routed) {
            Some(i) => i,
            None => self.chat_for_turn(spoken.map(|(_, follow_up)| follow_up)),
        };
        let chat_id = self.chats[i].id.clone();
        // Gone on with on another machine meanwhile (the folder is synchronised): that is the
        // chat, not what this one remembers of it, which would be saved over it.
        if self.chats[i].take_newer(Chat::load(&chat_id)) {
            log::info!("chat {chat_id} changed elsewhere: taken as its file has it");
        }
        let chat = &mut self.chats[i];
        chat.said.push(Said { role: "user".into(), text: text.clone(), at: store::now(), ..Default::default() });
        if chat.title.is_empty() {
            chat.title = text.chars().take(48).collect();
        }
        chat.updated = store::now();
        if let Err(e) = chat.save() {
            log::warn!("the chat could not be kept: {e}");
        }
        // The chat just talked in is the most recent: at the top, as the list read again has it.
        to_top(&mut self.chats, &chat_id);
        let looks = self.pack.note();
        // An answer to what waits for a yes only if the window was showing it: what a turn cut
        // short held, unseen, is not agreed to by the next "ok" (the brain lets it go).
        let may_agree = self.held.as_ref().is_some_and(|(_, at)| at.elapsed() < HELD_SHOWN);
        // Whatever waited for a yes is settled by this turn: done, let go, or dropped for it.
        self.held = None;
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
            };
            self.to_host(&host, &Up::Ask(Box::new(ask)));
            self.hosts.turn = Some((tag, host));
            self.answering = Some(Answering { turn: tag, chat: chat_id, ..Default::default() });
            self.dirty = true;
        }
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
                if let Some(a) = self.answering.take() {
                    if hosts {
                        self.hosts.turn = None;
                    } else {
                        let (chat, said) = so_far(a);
                        self.keep_answer(&chat, said);
                    }
                }
                self.say_trouble(&why);
            }
            Told::Held(what) => self.held = Some((what, Instant::now())),
            Told::Done(said) => {
                let chat = std::mem::take(&mut a.chat);
                self.answering = None;
                self.conversation.touch();
                self.finished_at = Some(Instant::now());
                // A host's answer is kept by the host, and its chat has come with it.
                if self.hosts.is_turn(turn) {
                    self.hosts.turn = None;
                } else {
                    self.keep_answer(&chat, said);
                }
            }
        }
        self.dirty = true;
    }

    fn heard(&mut self, heard: Heard) {
        // Said while another application had the microphone: for the people there, not for it.
        if self.mic_by.is_some() && !matches!(heard, Heard::Ear(_) | Heard::LetGo | Heard::Trouble(_)) {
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
            Heard::Trouble(why) => self.say_trouble(&why),
            Heard::Called => {
                let _ = self.app.room_ask(&json!({"do": "avatar", "wave": true}).to_string(), channel().0);
                // Its name alone: it answers, and listens for what comes next without it --
                // attentive, not smiling as after an answer.
                self.voice.say(if self.ai.dictation.languages.iter().any(|l| l == "id") { "Ya?" } else { "Yes?" });
                self.conversation.touch();
                self.finished_at = None;
            }
            Heard::Interrupted => {
                // Its voice has stopped already (the ears stopped it); the answer stops too, and
                // what they say next is the next thing asked.
                self.interrupted = Some((Instant::now(), self.voice.lately_said()));
                self.cut_answer();
                self.voice.interrupt();
                self.let_go();
                self.held = None;
                self.finished_at = None;
                log::info!("interrupted: listening to the buddy");
            }
            // Heard over its voice: what was its own voice is not asked.
            Heard::Asked { text, ended, .. } if self.interrupted.as_ref().is_some_and(|(at, _)| at.elapsed() < Duration::from_secs(15)) => {
                let (_, said) = self.interrupted.take().unwrap();
                match ears::not_its_own(&text, &said) {
                    Some(rest) if rest != text => {
                        log::debug!("heard over it {} characters: its own words left out, {} are the buddy's", text.chars().count(), rest.chars().count());
                        self.heard(Heard::Asked { text: rest, ended, follow_up: true });
                    }
                    Some(_) => self.heard(Heard::Asked { text, ended, follow_up: true }),
                    None => log::debug!("heard over it {} characters: its own voice, not the buddy's -- nothing asked", text.chars().count()),
                }
            }
            // "Stop", "quiet", "diam": only that -- nothing is asked of the model.
            Heard::Asked { text, .. } if ears::is_hush(&text) => {
                log::info!("told to be quiet ({}): quiet", store::quoted(&text));
                self.cut_answer();
                self.voice.interrupt();
                // What waited for a yes is not waiting any more.
                self.let_go();
                self.held = None;
                self.finished_at = None;
            }
            Heard::Asked { text, ended, follow_up } => self.ask(text, Some((ended, follow_up))),
        }
    }

    fn want(&mut self, want: Want) {
        match want {
            Want::Ask(text) => self.ask(text, None),
            Want::Choose(i) => {
                if let Some(choice) = self.question.as_ref().and_then(|q| q.choices.get(i).cloned()) {
                    self.answer_question(&choice);
                }
            }
            Want::LetGo => self.let_question_go(),
            Want::NewChat => self.current = Some(begin_chat(&mut self.chats, &self.settings.pal)),
            Want::OpenChat(i) => {
                if let Some(c) = self.chats.get(i) {
                    self.current = Some(c.id.clone());
                }
            }
            // By its id: the chat the buddy chose, wherever it is in the list now. Only it is
            // closed if it was the one open.
            Want::ForgetChat(id) => {
                // The chat being answered in: its answer is stopped -- the brain before the
                // voice -- and kept nowhere (it went on being said, and doing what it meant to
                // in the room, for a chat that was no more).
                if self.answering.as_ref().is_some_and(|a| a.chat == id) {
                    if let Some((_, host)) = self.hosts.turn.take() {
                        self.to_host(&host, &Up::Stop);
                    }
                    self.answering = None;
                    self.let_go();
                self.held = None;
                    self.voice.hush();
                }
                if let Some(i) = self.chats.iter().position(|c| c.id == id) {
                    self.chats.remove(i).forget();
                    if self.current.as_deref() == Some(id.as_str()) {
                        self.current = None;
                    }
                }
            }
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
                self.let_question_go();
                self.cut_answer();
                self.let_go();
                self.held = None;
                self.voice.hush();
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

    fn keep(&mut self, settings: Settings) {
        // An installed pal's own lines go into its folder; SpatiPal's settings keep the rest,
        // and Pixel's own as they are. Pixel's own are SpatiPal's settings.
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
        let pal_changed = saved.pal != self.saved.pal;
        self.saved = saved;
        let before = self.settings.clone();
        // Read again as it is now: another pal, its files just written, or Pixel's settings.
        self.load_pack();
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
        log::info!("the AI settings changed: hemera {}, everyday {}, larger {}", ai.hemera, ai.models.everyday, ai.models.larger);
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

    /// The pal chosen in the settings, read -- Pixel, or an installed one; Pixel too while the
    /// one chosen cannot be read -- and with it what is said kept out of the log or not.
    fn load_pack(&mut self) {
        self.pack = match self.saved.pal.trim() {
            "" => pack::Pack::pixel(&self.saved),
            folder => match pack::Pack::load(folder) {
                Ok(p) => {
                    log::info!(
                        "pal {folder}: {} groups of options, {} animations, {} expressions{}{}",
                        p.offers.groups.len(),
                        p.offers.animations.len(),
                        p.offers.expressions.len(),
                        if p.about.private { ", private" } else { "" },
                        if p.writable { "" } else { ", its files read-only here" }
                    );
                    p
                }
                Err(why) => {
                    self.say_trouble(&format!("The pal {folder} could not be read: {why}"));
                    pack::Pack::pixel(&self.saved)
                }
            },
        };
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
                let mut when = spatipal_core::time::spoken(c.at);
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
        if !self.pack.changed() {
            return;
        }
        let folder = self.pack.folder.clone();
        let read = if self.pack.is_pixel() { Ok(pack::Pack::pixel(&self.saved)) } else { pack::Pack::load(&folder) };
        match read {
            Ok(_) => {
                log::info!("pal {}: its files changed: read again", self.pack.key());
                let before = self.settings.clone();
                self.load_pack();
                let after = self.settings.clone();
                self.settings = before;
                self.use_settings(after, false);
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
        // The pal it is, Pixel too: one whose figure has a body (the robot has none).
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
                // Kept in the pal's own folder: Pixel's is made now, the buddy's alone, if it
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
        // write what is heard -- an answer does not leave it "listening" for more.
        let engaged = self.ears.is_some() && self.conversation.open(&self.voice);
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
            (None, _) if self.ears.is_some() => "listening",
            (None, _) => "idle",
        };
        if state != self.state {
            self.state = state;
            self.dirty = true;
            let _ = self.app.room_ask(&json!({"do": "avatar", "mood": mood_of(state), "state": state}).to_string(), channel().0);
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
        let view = view!(self);
        let want = self.ui.input(input, &view);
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
                // A question to the buddy: shown and said, and answered when they answer.
                if asked.get("do").and_then(Value::as_str) == Some("ask_buddy") {
                    let with = asked.get("with").cloned().unwrap_or_default();
                    let question = Question {
                        text: with["question"].as_str().unwrap_or_default().to_string(),
                        choices: with["choices"].as_array().map(|c| c.iter().filter_map(|c| c.as_str().map(str::to_string)).collect()).unwrap_or_default(),
                        free: with["free"].as_bool().unwrap_or(true),
                        from: Asker::Turn(reply),
                    };
                    self.show_question(question);
                    continue;
                }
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
                self.ask(ready(&place), None);
            }
            if self.pressed_due && self.answering.is_none() {
                self.pressed_due = false;
                self.ask(PRESSED.to_string(), None);
            }
            self.look_at_host_sent();
            self.next_waiting();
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
            // Started again: the one running shows its window.
            let asked = self.listener.as_ref().map(instance::Listener::asked).unwrap_or_default();
            if !asked.is_empty() {
                self.come_back();
                self.open_window();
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
            pack: pack::Pack::pixel(&saved),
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
            question: None,
            waiting: Vec::new(),
            answers: None,
            routing: None,
            routed: false,
            asks: asks_tx,
            ears: None,
            heard_tx,
            heard,
            conversation: Arc::new(Conversation::new()),
            ear: Ear::Quiet,
            warmed: None,
            warm_due: None,
            drawn_speaking: false,
            listen_again: None,
            deaf: false,
            mic_by: None,
            mic_in_use: None,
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
