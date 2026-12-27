//! SpatiPal's ears: the room's microphone, cut into phrases at the pauses, each written by Whisper,
//! and kept only when it was meant for SpatiPal.
//!
//! **Meant for it** (the owner's choice): it starts with its name ("Hei Pixel, ..."), or it is
//! part of a conversation -- begun within [`FOLLOW_UP`] of the last thing it said, heard or
//! answered, so a follow-up needs no name -- or the microphone button is on, and then everything
//! said is ([`Conversation::hear_all`]). Everything else said in the room is heard and let go: it
//! is written by hemera, which keeps nothing, and goes no further.
//!
//! **Muted, one follow-up and no more**: with its answers only written an answer is over at
//! once, so talk in the room that was not for it fell into the follow-up's eight seconds, was
//! answered at once, and opened eight more -- on and on, with no name said. Muted, the first
//! thing heard without its name after it was called is taken, and the next needs the name again
//! ([`Conversation::followed_up`]; the owner, 2026-12-19: "When muted, follow-ups still need the
//! name, or the window ends after one").
//!
//! **When a phrase began is what counts**, not when Whisper's text came back: a follow-up begun
//! three seconds after the answer and spoken for four would otherwise arrive after the window
//! had shut, and be dropped without a word (the owner's test, 2026-10-29).
//!
//! **Written while the pause is still being made sure of**: at a third of a second of quiet the
//! phrase so far goes to Whisper as a draft ([`Cut::Draft`]); when the pause turns out to be the
//! end, the draft's text is the phrase's, half a second sooner than writing it after.
//!
//! **Not its own voice, but the buddy over it**: what it plays is taken back out of the
//! microphone (`spatiand_voice::echo`: a canceller against the very samples it played, and a
//! gate that knows what is left of them), so the buddy is heard while it speaks. Speaking over
//! it stops it at once -- its voice, what it was about to say, the model writing the rest -- and
//! what they say is heard from where they began ([`Heard::Interrupted`]; the owner, 2026-11-15:
//! "let user interrupt with voice if the spatipal is speaking"). Anything else heard while it
//! speaks is let go, as before. **Only its voice being heard is spoken over, and only by a
//! voice**: busy and silent -- a sentence being made, a model writing or thinking -- or with keys
//! clicking under its voice, nothing stops it (on the owner's Mac, 2026-11-19, typed questions got
//! no answer at all: the keys stopped each one before a word of it was heard).

use std::collections::VecDeque;
use std::io::Read;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use spatiand_voice::echo::{Echo, MicClock, SimulatedRoom};
use spatiand_voice::phrases::{is_hallucination, Cut, Phrases};
use spatiand_voice::{Hemera, VoiceSettings, RATE};

use crate::voice::Voice;

/// A phrase begun within this long of the last thing in a conversation needs no name.
pub const FOLLOW_UP: Duration = Duration::from_secs(8);
/// A reply without its name is this many words at most ([`Heard::Reply`]).
const REPLY_WORDS: usize = 6;
/// How long a yes or a no may take and still be words, though few for the time (`made_up`): "ya..."
/// while thinking it over. Not longer: "Okay." is what Whisper made of 25 s of the owner's silent
/// room (2026-10-30), and with nothing to bound it, that "Okay." heard while something waited for
/// an answer was a yes -- to closing a window, say (the review of 2026-12-22).
const SLOW_ANSWER: f32 = 6.0;
/// How long a pause ends a phrase. Longer than dictation's: a phrase cut in two would be two
/// requests, the second interrupting the answer to the first.
const PAUSE_MS: u32 = 800;
/// Heard over its voice in no conversation of voices, what is said is given this long to begin
/// as a phrase before the voice is all there is again (`cut`).
const OVER_BEGINS: Duration = Duration::from_millis(600);
/// A phrase begun before the microphone was the assistant's again and this much more is not
/// taken ([`Conversation::microphone_back`]).
const MIC_SETTLES: Duration = Duration::from_millis(700);

/// The microphone's button is on as it is let go: what they began to say this long before is for it.
const PRESSED_AS_THEY_SPOKE: Duration = Duration::from_millis(500);

/// What the ears heard.
#[derive(Clone, Debug, PartialEq)]
pub enum Heard {
    /// What they are doing now, for the figure and the window.
    Ear(Ear),
    /// Something asked: the words after the name, or all of a follow-up; when the buddy
    /// stopped speaking, to know how long the answer took; and whether it was begun in the
    /// conversation (a follow-up goes on in its chat, however long ago that chat began).
    Asked { text: String, ended: Instant, follow_up: bool },
    /// Only the name: the buddy wants its attention.
    Called,
    /// A few words without its name, which nothing else takes, begun soon after it asked
    /// something that waits for an answer ([`Conversation::set_awaiting`]): the window takes them
    /// only if they answer it -- a choice, a yes or a no -- and lets them go without a word if not.
    /// `over`: said while it was still asking, its voice going on.
    Reply { text: String, ended: Instant, over: bool },
    /// The buddy began speaking over it: it has stopped speaking, and stops answering -- unless
    /// it was asking, and they are answering it (the window's to tell).
    Interrupted,
    /// A phrase was heard and let go: not meant for it, not words, or not written.
    LetGo,
    /// What is said cannot be written down, and why: hemera is out of reach, or refuses. Told of
    /// the first phrase it happens to, whatever that was about -- whether its name was said is just
    /// what writing it down would have told --, and after that only of what was said to it, once a
    /// minute. `None`: something was written down again.
    Unwritten(Option<String>),
}

/// What the ears are doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ear {
    Quiet,
    /// Someone is speaking.
    Hearing,
    /// What was said is with Whisper.
    Writing,
}

/// The ears, while listening. Dropped, they stop.
pub struct Ears {
    stop: Arc<AtomicBool>,
}

impl Drop for Ears {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// When SpatiPal was last in a conversation: the latest of an answer finished, a phrase meant for
/// it, its name answered. With when its voice last went quiet, that is how long a follow-up may
/// come without the name.
pub struct Conversation {
    epoch: Instant,
    /// In ms since `epoch`; 0 for never.
    at: AtomicU64,
    /// Its answers are only written: the speaker's button is off.
    muted: AtomicBool,
    /// Something was taken without its name since its name was last said (or something typed).
    followed: AtomicBool,
    /// Everything said is for it, name or not: the microphone's button is on.
    all: AtomicBool,
    /// Since when, in ms after `epoch`.
    all_since: AtomicU64,
    /// The conversation is one of voices: begun by its name being said. One typed is not -- its
    /// answer, spoken, is followed by no time in which talk in the room is taken without the
    /// name (the owner, 2026-12-21: he typed, and it took his talk with a friend five times).
    by_voice: AtomicBool,
    /// What it asked waits for an answer -- a question shown, or the yes or no to what waits for
    /// one -- since this many ms after `epoch`; 0 when nothing does.
    awaiting: AtomicU64,
    /// It was asked aloud: only then is there a time for a reply without its name.
    aloud: AtomicBool,
    /// When its asking was heard out, in ms after `epoch`; 0 while it is still being said.
    heard_out: AtomicU64,
    /// Counted up each time somebody else takes the microphone: what the ears were hearing
    /// then is forgotten (`cut`).
    mic_taken: AtomicU64,
    /// When the microphone was the assistant's again, in ms after `epoch`; 0 if it was never
    /// taken, `u64::MAX` while it is somebody else's.
    mic_back: AtomicU64,
    /// Something said to it is being answered, and not yet heard ([`Conversation::set_answering`]).
    answering: AtomicBool,
    /// Its name alone was said last, and nothing taken since ([`Conversation::called`]).
    called: AtomicBool,
}

impl Conversation {
    pub fn new() -> Conversation {
        Conversation {
            epoch: Instant::now(),
            at: AtomicU64::new(0),
            muted: AtomicBool::new(false),
            followed: AtomicBool::new(false),
            all: AtomicBool::new(false),
            all_since: AtomicU64::new(0),
            by_voice: AtomicBool::new(false),
            awaiting: AtomicU64::new(0),
            aloud: AtomicBool::new(false),
            heard_out: AtomicU64::new(0),
            mic_taken: AtomicU64::new(0),
            mic_back: AtomicU64::new(0),
            answering: AtomicBool::new(false),
            called: AtomicBool::new(false),
        }
    }

    /// Whether what was said to it is being answered (the window says, as it changes; not while it
    /// waits on a question it asked aloud, `being_answered`): then, until its answer is heard, talk without its name is not part of the conversation, and of
    /// it only a hush is taken. Asked "what's the weather" by name, it took a word to a colleague
    /// a second later as the follow-up, and that replaced the request (the review of 2026-12-22;
    /// the owner, 2026-12-21: "my words I say to my coleagues, writen in the chat").
    pub fn set_answering(&self, on: bool) {
        self.answering.store(on, Ordering::Relaxed);
    }

    fn answering(&self) -> bool {
        self.answering.load(Ordering::Relaxed)
    }

    /// Somebody else has the microphone now -- another application, a host, dictation: the room
    /// gives the ears none of it. What they were hearing when it was taken is forgotten, not
    /// finished with what they hear once it is theirs again (`cut`), and nothing heard is taken
    /// until a moment after it is ([`Conversation::microphone_back`]).
    pub fn microphone_taken(&self) {
        self.mic_taken.fetch_add(1, Ordering::Relaxed);
        self.mic_back.store(u64::MAX, Ordering::Relaxed);
    }

    /// The microphone is the assistant's again.
    pub fn microphone_back(&self) {
        if self.mic_back.load(Ordering::Relaxed) == u64::MAX {
            self.mic_back.store((self.epoch.elapsed().as_millis() as u64).max(1), Ordering::Relaxed);
        }
    }

    /// Whether a phrase begun at `began` began before the microphone was the assistant's again
    /// and [`MIC_SETTLES`] more -- or while it is somebody else's: what was said then was for
    /// them. (The room gives it back the moment nobody else has it, and says so a little after:
    /// a call's last words, a dictation's, fall on that edge.)
    fn began_before_the_microphone_was_back(&self, began: Instant) -> bool {
        match self.mic_back.load(Ordering::Relaxed) {
            0 => false,
            u64::MAX => true,
            back => began < self.epoch + Duration::from_millis(back) + MIC_SETTLES,
        }
    }

    /// How many times the microphone has been taken.
    fn microphone_taken_times(&self) -> u64 {
        self.mic_taken.load(Ordering::Relaxed)
    }

    /// What it asked waits for an answer since `since` (the window says, as it changes), or
    /// nothing does; it was asked `aloud` or not, and was heard out at `heard_out`, if it has
    /// been. Then a yes or a no with its name ("Ya, Pixel") is that answer, and -- asked aloud --
    /// a few words without it, begun soon after its asking ended, a reply ([`Heard::Reply`]): in
    /// a conversation that was typed too, after which nothing said without its name was taken,
    /// though it had asked aloud (the review of 2026-12-22).
    pub fn set_awaiting(&self, since: Option<Instant>, aloud: bool, heard_out: Option<Instant>) {
        let ms = |at: Option<Instant>| at.map_or(0, |at| (at.saturating_duration_since(self.epoch).as_millis() as u64).max(1));
        self.heard_out.store(if since.is_some() { ms(heard_out) } else { 0 }, Ordering::Relaxed);
        self.aloud.store(since.is_some() && aloud, Ordering::Relaxed);
        self.awaiting.store(ms(since), Ordering::Relaxed);
    }

    /// Whether what it asked waits for an answer.
    pub fn awaiting(&self) -> bool {
        self.awaiting.load(Ordering::Relaxed) > 0
    }

    /// Until when a phrase begun without its name may be a reply to what it asked: the
    /// follow-up's time after its asking ended, its voice quiet. Not for as long as the question
    /// is shown: talk in the room a minute later is not taken for its answer -- a colleague's
    /// "ok" is not to close a window (the owner, 2026-12-21: it took his talk with a friend).
    /// **Nor after whatever it says later**: from when its asking was heard out, once it has been
    /// (`heard_out`), and not from its voice's last quiet -- a reminder said, a picture's being
    /// ready told, the thinking tone, each opened eight more seconds in which "ok thanks"
    /// answered the question still up, or agreed to what waited for a yes (the review of
    /// 2026-12-22). **And never for an asking not said aloud** (the same review): with its voice
    /// off, a few words said within eight seconds of a question put up were taken for its
    /// answer, though nothing had been heard to answer -- then it is its name, the field or the
    /// button.
    pub fn reply_until(&self, voice: &Voice) -> Option<Instant> {
        let since = self.awaiting.load(Ordering::Relaxed);
        if since == 0 || !self.aloud.load(Ordering::Relaxed) {
            return None;
        }
        let asked = self.epoch + Duration::from_millis(since);
        let ended = match self.heard_out.load(Ordering::Relaxed) {
            0 => voice.quiet_at().map_or(asked, |quiet| quiet.max(asked)),
            out => (self.epoch + Duration::from_millis(out)).max(asked),
        };
        Some(ended + FOLLOW_UP)
    }

    /// Whether its answers are only written. Then one follow-up is taken without the name, and
    /// the next needs it (see the module's notes).
    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Relaxed);
    }

    /// Whether everything said is heard as said to it, name or not: the microphone's button.
    /// **Pressed off, its name is needed**, whatever was said while it was on (2026-12-27: with its
    /// name among it, the follow-up's eight seconds were still running, and a word to a colleague
    /// just after the press was asked of it). Off as it was, a conversation goes on.
    pub fn hear_all(&self, all: bool) {
        if all && !self.hears_all() {
            self.all_since.store(self.epoch.elapsed().as_millis() as u64, Ordering::Relaxed);
        }
        if self.all.swap(all, Ordering::Relaxed) && !all {
            self.by_voice.store(false, Ordering::Relaxed);
        }
    }

    /// Whether a phrase begun at `began` is heard as said to it, name or not: **the button was on
    /// when it began**, or pressed as it did ([`PRESSED_AS_THEY_SPOKE`]). What was said in the room
    /// before the press is nobody's request (2026-12-27: a sentence going on then, or over and
    /// still being written down, was asked of it).
    fn hears(&self, began: Instant) -> bool {
        self.hears_all() && began + PRESSED_AS_THEY_SPOKE >= self.epoch + Duration::from_millis(self.all_since.load(Ordering::Relaxed))
    }

    /// Whether talk without its name may be for it: a conversation begun by its name, or
    /// everything heard.
    pub fn by_voice(&self) -> bool {
        self.hears_all() || self.by_voice.load(Ordering::Relaxed)
    }

    pub fn hears_all(&self) -> bool {
        self.all.load(Ordering::Relaxed)
    }

    /// It was called by its name: a conversation begun afresh, in which what is said next
    /// needs no name.
    pub fn named(&self) {
        self.called.store(false, Ordering::Relaxed);
        self.followed.store(false, Ordering::Relaxed);
        self.by_voice.store(true, Ordering::Relaxed);
        self.touch();
    }

    /// It was called by its name alone, and answers "Yes?": **what is said next is for it, though
    /// it is still answering** something said before (2026-12-27: that was let go, as talk while it
    /// is being answered -- "Spati?" "Yes?" "Never mind, open the browser", and nothing).
    pub fn called(&self) {
        self.named();
        self.called.store(true, Ordering::Relaxed);
    }

    /// It was asked something typed: what is said aloud after needs its name.
    pub fn typed(&self) {
        self.followed.store(false, Ordering::Relaxed);
        self.by_voice.store(false, Ordering::Relaxed);
        self.touch();
    }

    /// Something said without its name was taken as part of the conversation.
    pub fn followed_up(&self) {
        self.called.store(false, Ordering::Relaxed);
        self.followed.store(true, Ordering::Relaxed);
        self.touch();
    }

    /// Something happened in the conversation just now.
    pub fn touch(&self) {
        self.at.store((self.epoch.elapsed().as_millis() as u64).max(1), Ordering::Relaxed);
    }

    /// Until when a phrase may begin and still be part of it.
    pub fn open_until(&self, voice: &Voice) -> Option<Instant> {
        // Not begun by its name -- typed, or only something it announced: the name is needed.
        if !self.by_voice.load(Ordering::Relaxed) {
            return None;
        }
        // Muted, and its one follow-up taken: the name again.
        if self.muted.load(Ordering::Relaxed) && self.followed.load(Ordering::Relaxed) {
            return None;
        }
        // Being answered, and the answer not yet heard: what is said now is not its follow-up --
        // but called since, for as long after its name as a follow-up may come (not after its
        // voice's quiet: the thinking tone moves that on).
        if self.answering() && !voice.speaking() {
            let at = self.at.load(Ordering::Relaxed);
            return self.called.load(Ordering::Relaxed).then(|| self.epoch + Duration::from_millis(at) + FOLLOW_UP);
        }
        self.window_end(voice)
    }

    /// The follow-up's time after the last thing in it: something touched, its voice quiet.
    fn window_end(&self, voice: &Voice) -> Option<Instant> {
        let at = self.at.load(Ordering::Relaxed);
        let touched = (at > 0).then(|| self.epoch + Duration::from_millis(at));
        let latest = match (touched, voice.quiet_at()) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        latest.map(|at| at + FOLLOW_UP)
    }

    /// It says something by itself -- a reminder, "Your video is ready", its own turn when a
    /// picture is there: **a conversation of voices that is going on goes on** (what is said after
    /// needs no name, as before it spoke), and none is begun -- what is said after needs its name,
    /// as after something typed. (`typed` ended one that was going on: a reminder said in the
    /// middle of one, the buddy's next words needed the name; the review of 2026-12-22.)
    pub fn announced(&self, voice: &Voice) {
        let going_on = self.by_voice.load(Ordering::Relaxed) && (self.answering() || self.window_end(voice).is_some_and(|until| Instant::now() < until));
        if !going_on {
            self.followed.store(false, Ordering::Relaxed);
            self.by_voice.store(false, Ordering::Relaxed);
        }
        self.touch();
    }

    /// **The conversation of voices is over** once its time is (`open_until`) with nothing in
    /// progress (`idle`: no answer being given, its voice quiet, nothing being heard or written):
    /// the window is woken then anyway. It never lapsed: an hour later, talk over the answer to
    /// something typed still stopped it, and after the next reminder said there was time again for
    /// talk without its name (the review of 2026-12-22). `now`: the time it is.
    pub fn lapse(&self, voice: &Voice, idle: bool, now: Instant) {
        if idle && !self.answering() && self.by_voice.load(Ordering::Relaxed) && self.window_end(voice).is_none_or(|until| now >= until) {
            self.by_voice.store(false, Ordering::Relaxed);
            log::info!("ears: the conversation is over: its name is needed again");
        }
    }

    /// Whether a phrase begun now would be part of it: the figure shows it is listening for more.
    pub fn open(&self, voice: &Voice) -> bool {
        self.hears_all() || voice.busy() || self.open_until(voice).is_some_and(|until| Instant::now() < until)
    }
}

/// To the thread that judges what was said: from the microphone's thread, and from Whisper's
/// helpers as they finish. Each piece of writing is a job, by number.
enum Said {
    Began,
    /// The buddy is speaking over its voice.
    Interrupted,
    /// What was heard came to nothing, or was its own voice.
    Gone,
    /// What was said so far, as a draft: its job, its samples, and when the phrase began.
    Draft { job: u64, samples: Vec<i16>, began: Instant },
    Resumed,
    /// A phrase, whole: its job is its draft's when it ended as drafted; `over`, said over its
    /// voice, which went on -- taken only if said with its name.
    Phrase { job: u64, drafted: bool, samples: Vec<i16>, began: Instant, ended: Instant, over: bool },
    /// Whisper's text for a job.
    Written { job: u64, text: Result<(String, f32), String> },
    /// The microphone's thread has ended: the ears were stopped, or the room's microphone closed.
    Closed,
}

/// Start listening to `microphone` (16 kHz mono 16-bit, from the room).
#[allow(clippy::too_many_arguments)]
pub fn start(
    microphone: std::fs::File,
    settings: VoiceSettings,
    name: Arc<Mutex<String>>,
    voice: Voice,
    conversation: Arc<Conversation>,
    heard: Sender<Heard>,
    wake: impl Fn() + Send + 'static,
) -> Ears {
    let stop = Arc::new(AtomicBool::new(false));
    let (said_tx, said_rx) = channel::<Said>();
    let written = said_tx.clone();
    let stopped = stop.clone();
    let busy = voice.clone();
    let talking = conversation.clone();
    std::thread::Builder::new()
        .name("ears".into())
        .spawn(move || {
            cut(microphone, busy, talking, stopped, said_tx.clone(), test_room());
            // The judge holds a sender to its own channel (for Whisper's helpers), so the
            // channel never ends by itself: it is told.
            let _ = said_tx.send(Said::Closed);
        })
        .expect("a thread for the ears");
    let judge_stopped = stop.clone();

    std::thread::Builder::new()
        .name("ears-judge".into())
        .spawn(move || {
            let hemera = Hemera::new(&settings.hemera);
            let terms = Arc::new(Mutex::new(spatiand_voice::glossary::Terms::open(&settings)));
            let mut ears = Judge {
                hemera,
                settings,
                terms,
                name,
                voice,
                conversation,
                stopped: judge_stopped,
                heard,
                wake: Box::new(wake),
                written_tx: written,
                hearing: false,
                writing: None,
                queue: VecDeque::new(),
                draft: None,
                drafted: None,
                written: Vec::new(),
                waiting: VecDeque::new(),
                unwritten: false,
                troubled: None,
            };
            ears.run(said_rx);
        })
        .expect("a thread for the ears");
    Ears { stop }
}

/// The microphone, cut into what was said -- with its own voice taken out of it first
/// (`spatiand_voice::echo`), and the buddy heard over it: speaking while it speaks stops it --
/// while its voice is heard, and only by a voice: busy and silent (a sentence being made, the
/// larger model thinking), or with keys clicking under its voice, nothing stops it. `room`: a
/// test's made-up room ([`test_room`]).
fn cut(mut microphone: std::fs::File, voice: Voice, conversation: Arc<Conversation>, stopped: Arc<AtomicBool>, said: Sender<Said>, room: Option<SimulatedRoom>) {
    let mut cutter = Cutter { phrases: Phrases::new(RATE, PAUSE_MS), began: Instant::now(), hearing: false, jobs: 0, draft: None, said, over: false };
    let mut bytes = vec![0u8; (RATE as usize / 50) * 2];
    let played = voice.played();
    let mut echo = Echo::new();
    let mut room = room.map(|r| (r, MicClock::new()));
    // What was heard while it spoke, cleaned of its voice: the start of what the buddy said
    // over it, which the barge-in is sure of only a quarter of a second in.
    let mut lately: VecDeque<i16> = VecDeque::new();
    // The buddy spoke over it: what follows is theirs, whatever the voice is still finishing.
    let mut over_it = false;
    // When the buddy was last heard over its voice in no conversation of voices (`cutter.over`).
    let mut over_from = Instant::now();
    // When the canceller's state was last put in the log.
    let mut told = Instant::now();
    // How many times somebody else had taken the microphone at the last look.
    let mut taken = conversation.microphone_taken_times();
    while !stopped.load(Ordering::Relaxed) {
        if microphone.read_exact(&mut bytes).is_err() {
            log::info!("ears: the room's microphone closed");
            return;
        }
        // Taken since (the room gave nothing meanwhile, and this is the first of it again): what
        // was being heard is forgotten. Kept, the start of a request said before a call was
        // finished with whatever was said once it was over, and taken.
        if conversation.microphone_taken_times() != taken {
            taken = conversation.microphone_taken_times();
            log::info!("ears: the microphone was somebody else's: what was being heard then is forgotten");
            lately.clear();
            over_it = false;
            if !cutter.forget() {
                return;
            }
        }
        let at = Instant::now();
        let mut samples: Vec<f32> = bytes.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
        // Its voice heard, or its echo still in the room: not merely busy (`Voice::audible`).
        let speaking = voice.audible();
        let blocks = {
            let played = played.lock().unwrap();
            if let Some((room, clock)) = room.as_mut() {
                // A test's room: its voice back in the microphone, as speakers by it would put it
                // -- in the microphone's own time, steady, as a device's samples are.
                let mut back = vec![0.0; samples.len()];
                let from = clock.arrived(&played, at, samples.len());
                room.echo(&played, from, &mut back);
                for (s, b) in samples.iter_mut().zip(back) {
                    *s += b;
                }
            }
            echo.hear(&played, at, &samples, speaking)
        };
        if speaking && told.elapsed() > Duration::from_secs(10) {
            told = Instant::now();
            log::info!("ears: while it speaks: {} (its voice back after {:?} ms)", echo.last, echo.delay_ms());
        }
        for heard in blocks {
            let clean: Vec<i16> = heard.left.iter().map(|s| (s * 32768.0).clamp(-32768.0, 32767.0) as i16).collect();
            // Spoken over in a conversation of voices (or with everything heard): it stops for
            // what is said. Speaking the answer to something typed, or what it announces, talk
            // in the room is not for it and does not stop it (the owner's Mac, 2026-12-21: his
            // colleagues' talk stopped it three times and was taken) -- **but its name does**:
            // what is said is cut and written while its voice goes on, and if it was said with
            // its name, or is a hush with it, it stops then (`Said::Phrase::over`; until the
            // review of 2026-12-22 nothing said over it was heard at all, its name neither).
            if heard.barge_in && !over_it && !cutter.over {
                if conversation.by_voice() {
                    over_it = true;
                    voice.interrupt();
                    log::info!("ears: the buddy began speaking over it: it stops ({}, its voice back after {:?} ms)", echo.last, echo.delay_ms());
                    if cutter.said.send(Said::Interrupted).is_err() {
                        return;
                    }
                } else {
                    cutter.over = true;
                    log::info!("ears: spoken over in no conversation of voices: heard, its voice going on, and stopped by its name only ({})", echo.last);
                }
                // From where they began, heard afresh: what the cutter kept of that same stretch,
                // heard and let go, would come before its beginning (`Phrases::forget_before`).
                let start: Vec<i16> = lately.drain(..).collect();
                cutter.phrases.forget_before();
                if !cutter.feed(&start) {
                    return;
                }
                over_from = Instant::now();
            }
            if speaking && !over_it && !cutter.over {
                // Its own voice in the room: what is heard then is let go unless it is the buddy
                // over it. Still fed, so the room's noise goes on being learnt.
                lately.extend(&clean);
                while lately.len() > RATE as usize * 6 / 10 {
                    lately.pop_front();
                }
                if !cutter.quiet(&clean) {
                    return;
                }
                continue;
            }
            if !cutter.feed(&clean) {
                return;
            }
            if over_it && !speaking && !cutter.hearing {
                over_it = false;
            }
            // Heard over its voice, and nothing of theirs has begun a moment after it was sure it
            // was them (the barge-in decided before the cutter heard a phrase begin, under a busy
            // machine's late pieces): its voice is all there is, and is let go again.
            if cutter.over && !cutter.hearing && over_from.elapsed() > OVER_BEGINS {
                cutter.over = false;
            }
        }
        if !speaking {
            lately.clear();
        }
    }
}

/// The cutter and what it has said of the phrase being heard.
struct Cutter {
    phrases: Phrases,
    began: Instant,
    hearing: bool,
    jobs: u64,
    draft: Option<u64>,
    said: Sender<Said>,
    /// The phrase being heard is said over its voice, which goes on: it stops only if it was
    /// said with its name (`Said::Phrase::over`).
    over: bool,
}

impl Cutter {
    /// What was heard, cut. `false` when no one is listening any more.
    fn feed(&mut self, samples: &[i16]) -> bool {
        for cut in self.phrases.listen(samples) {
            let sent = match cut {
                Cut::Began => {
                    self.began = Instant::now();
                    self.hearing = true;
                    self.said.send(Said::Began)
                }
                Cut::Draft(samples) => {
                    self.jobs += 1;
                    self.draft = Some(self.jobs);
                    self.said.send(Said::Draft { job: self.jobs, samples, began: self.began })
                }
                Cut::Resumed => {
                    self.draft = None;
                    self.said.send(Said::Resumed)
                }
                Cut::Phrase(samples) => {
                    self.hearing = false;
                    let ended = Instant::now() - Duration::from_millis(PAUSE_MS as u64);
                    let (job, drafted) = match self.draft.take() {
                        Some(job) => (job, true),
                        None => {
                            self.jobs += 1;
                            (self.jobs, false)
                        }
                    };
                    let over = std::mem::take(&mut self.over);
                    self.said.send(Said::Phrase { job, drafted, samples, began: self.began, ended, over })
                }
                Cut::Dropped => {
                    self.hearing = false;
                    self.over = false;
                    self.said.send(Said::Gone)
                }
            };
            if sent.is_err() {
                return false;
            }
        }
        true
    }

    /// What was being heard comes to nothing, and what comes next begins afresh.
    fn forget(&mut self) -> bool {
        let gone = self.quiet(&[]);
        self.phrases.forget_before();
        gone
    }

    /// Heard, but not to be taken as said: the room's noise is learnt, nothing is cut.
    fn quiet(&mut self, samples: &[i16]) -> bool {
        let _ = self.phrases.listen(samples);
        let _ = self.phrases.flush();
        self.over = false;
        if std::mem::take(&mut self.hearing) {
            self.draft = None;
            return self.said.send(Said::Gone).is_ok();
        }
        true
    }
}

/// `SPATIPAL_TEST_ECHO=<gain>,<delay ms>[,<drift ppm>[,<distortion>]]`: **for tests only**, a
/// made-up room puts what it plays back into the microphone, as the glasses' speakers would put
/// it into theirs -- there are no speakers on a test machine, and none may be heard on the
/// owner's. (The proper test is the glasses on a head; this is how the canceller, the gate and the
/// barge-in are driven end to end without one.)
fn test_room() -> Option<SimulatedRoom> {
    let raw = std::env::var("SPATIPAL_TEST_ECHO").ok()?;
    let n: Vec<f64> = raw.split(',').filter_map(|v| v.trim().parse().ok()).collect();
    let mut room = SimulatedRoom::new(*n.first()? as f32, n.get(1).copied().unwrap_or(150.0) / 1000.0, n.get(2).copied().unwrap_or(0.0));
    room.distortion = n.get(3).copied().unwrap_or(0.5) as f32;
    log::warn!("ears: SPATIPAL_TEST_ECHO: a made-up room puts its voice back into the microphone ({raw})");
    Some(room)
}

/// What was said, written by Whisper and judged. Whisper writes on helper threads, one job at a
/// time, so that this one always knows at once what the ears are doing; of the drafts waiting to
/// be written only the latest is kept.
struct Judge {
    hemera: Hemera,
    settings: VoiceSettings,
    /// The buddy's own terms, for Whisper's helpers.
    terms: Arc<Mutex<spatiand_voice::glossary::Terms>>,
    name: Arc<Mutex<String>>,
    voice: Voice,
    conversation: Arc<Conversation>,
    /// The ears were stopped: nothing more is told.
    stopped: Arc<AtomicBool>,
    heard: Sender<Heard>,
    wake: Box<dyn Fn() + Send>,
    /// For Whisper's helpers to answer by.
    written_tx: Sender<Said>,
    /// Someone is speaking.
    hearing: bool,
    /// The job Whisper is writing.
    writing: Option<u64>,
    /// Phrases that ended, to be written, in the order they ended: never dropped. (One was, by a
    /// sound after it that came to nothing, or another phrase that ended before its text came:
    /// the review of 2026-12-22.) Each with when it began.
    queue: VecDeque<(u64, Vec<i16>, Instant)>,
    /// The latest draft of the phrase being heard, to be written when Whisper is free: its
    /// pause may be its end. The next draft, the phrase going on or coming to nothing, takes it.
    draft: Option<(u64, Vec<i16>, Instant)>,
    /// The job the phrase being heard was last drafted as, written or being written: its text is
    /// the phrase's if it ends as drafted.
    drafted: Option<u64>,
    /// What Whisper wrote, by job, until the phrase it is for is judged.
    written: Vec<(u64, Result<(String, f32), String>)>,
    /// Phrases waiting for their job's text, in the order they ended, each judged after the one
    /// before it: the job, when it began and ended, how long it was, whether its draft is what is
    /// written, whether it was said over its voice (`Said::Phrase::over`).
    waiting: VecDeque<(u64, Instant, Instant, f32, bool, bool)>,
    /// The last phrase could not be written down ([`Heard::Unwritten`]).
    unwritten: bool,
    /// When the window was last told so: not more than once a minute.
    troubled: Option<Instant>,
}

impl Judge {
    fn run(&mut self, said: Receiver<Said>) {
        while let Ok(next) = said.recv() {
            // Stopped (dropped, or started again with other settings): a phrase still being
            // written is not this one's to tell.
            if self.stopped.load(Ordering::Relaxed) {
                return;
            }
            let listened = match next {
                Said::Closed => return,
                Said::Began => {
                    self.hearing = true;
                    self.tell(Heard::Ear(Ear::Hearing))
                }
                Said::Interrupted => {
                    self.conversation.touch();
                    self.tell(Heard::Interrupted)
                }
                Said::Gone => {
                    // What was being heard came to nothing: its draft goes, and what was written
                    // of it. What ended before it is still to be judged.
                    self.hearing = false;
                    self.forget_draft();
                    self.tell(Heard::Ear(if self.waiting.is_empty() { Ear::Quiet } else { Ear::Writing }))
                }
                Said::Resumed => {
                    // The draft is not the phrase; one being written is let finish, and forgotten.
                    self.forget_draft();
                    true
                }
                Said::Draft { job, samples, began } => {
                    self.draft = Some((job, samples, began));
                    self.drafted = Some(job);
                    self.start_writing();
                    true
                }
                Said::Phrase { job, drafted, samples, began, ended, over } => {
                    self.hearing = false;
                    let seconds = samples.len() as f32 / RATE as f32;
                    self.waiting.push_back((job, began, ended, seconds, drafted, over));
                    // Ended as drafted, its draft is it: written, being written, or to be.
                    if self.drafted == Some(job) {
                        self.drafted = None;
                    }
                    let have = self.writing == Some(job) || self.written.iter().any(|(j, _)| *j == job);
                    if !have {
                        let draft = self.draft.take_if(|(j, ..)| *j == job);
                        self.queue.push_back(draft.unwrap_or((job, samples, began)));
                    }
                    self.start_writing();
                    if self.waiting.front().is_some_and(|(first, ..)| self.written.iter().any(|(j, _)| j == first)) {
                        self.finish()
                    } else {
                        self.tell(Heard::Ear(Ear::Writing))
                    }
                }
                Said::Written { job, text } => {
                    self.writing = None;
                    // Kept for a phrase that waits for it, or for the one being heard if it ends
                    // as drafted; else it was of a draft taken back.
                    if self.waiting.iter().any(|(j, ..)| *j == job) || self.drafted == Some(job) {
                        self.written.push((job, text));
                    }
                    self.start_writing();
                    self.finish()
                }
            };
            if !listened {
                return;
            }
        }
    }

    /// The draft of the phrase being heard is not it, nor anything written of it.
    fn forget_draft(&mut self) {
        self.draft = None;
        if let Some(job) = self.drafted.take() {
            self.written.retain(|(j, _)| *j != job);
        }
    }

    /// Whisper writes the next job, if it is free: the phrases that ended first, then the draft.
    fn start_writing(&mut self) {
        if self.writing.is_some() {
            return;
        }
        let Some((job, samples, began)) = self.queue.pop_front().or_else(|| self.draft.take()) else { return };
        self.writing = Some(job);
        let hemera = self.hemera.clone();
        let name = self.name.lock().unwrap().clone();
        let (settings, terms) = (self.settings.clone(), self.terms.clone());
        let (conversation, voice) = (self.conversation.clone(), self.voice.clone());
        let answer = self.written_tx.clone();
        let spawned = std::thread::Builder::new().name("ears-write".into()).spawn(move || {
            let started = Instant::now();
            let text = write(&hemera, &settings, &terms, &name, &samples, |text| may_be_taken(text, &name, &conversation, &voice, began));
            log::debug!("ears: job {job} written in {:.2} s", started.elapsed().as_secs_f32());
            let _ = answer.send(Said::Written { job, text });
        });
        if spawned.is_err() {
            self.writing = None;
        }
    }

    /// The phrases waited for that have their text, judged in the order they ended. `false` when
    /// no one is listening any more.
    fn finish(&mut self) -> bool {
        while let Some(&(job, began, ended, seconds, drafted, over)) = self.waiting.front() {
            let Some(at) = self.written.iter().position(|(j, _)| *j == job) else { break };
            let (_, text) = self.written.remove(at);
            self.waiting.pop_front();
            log::info!(
                "ears: {seconds:.1} s of speech {} {:.2} s after it ended{}",
                if text.is_ok() { "written" } else { "not written," },
                ended.elapsed().as_secs_f32(),
                if drafted { ", from its draft" } else { "" }
            );
            if !self.judge(text, began, ended, seconds, over) {
                return false;
            }
        }
        true
    }

    /// Whether what was said was meant for SpatiPal, and if so, hand it on. `false` when no one
    /// is listening any more.
    fn judge(&mut self, text: Result<(String, f32), String>, began: Instant, ended: Instant, seconds: f32, over: bool) -> bool {
        // What the ears are doing now: someone may have begun speaking again meanwhile, or
        // another phrase is still being written.
        let now = if self.hearing { Ear::Hearing } else if !self.waiting.is_empty() { Ear::Writing } else { Ear::Quiet };
        // Begun while somebody else had the microphone, or as it came back: theirs, whatever it
        // says (the review of 2026-12-22).
        if self.conversation.began_before_the_microphone_was_back(began) {
            log::info!("ears: {seconds:.1} s of speech begun before the microphone was the assistant's again: let go");
            return self.tell(Heard::Ear(now)) && self.tell(Heard::LetGo);
        }
        let called = self.name.lock().unwrap().clone();
        let awaiting = self.conversation.awaiting();
        if text.is_ok() && std::mem::take(&mut self.unwritten) && !self.tell(Heard::Unwritten(None)) {
            return false;
        }
        let text = match text {
            Ok((t, sure)) => match made_up(&t, seconds, sure, awaiting && is_answer(&t, &called)) {
                None => t,
                Some(why) => {
                    if !t.is_empty() {
                        // What was said in the room, not to it: not its words in the log.
                        log::debug!("ears: let go, {why}: {} characters ({seconds:.1} s, sure {sure:.2})", t.chars().count());
                    }
                    return self.tell(Heard::Ear(now)) && self.tell(Heard::LetGo);
                }
            },
            Err(why) => {
                log::warn!("ears: {why}");
                // Said to it -- the microphone's button on, or in the conversation -- and lost:
                // the buddy is told, not left waiting for an answer. And told once whatever was
                // said: its name called with hemera out of reach was met with nothing at all, its
                // figure standing there as if it listened (a phone at home, 2026-12-23).
                let to_it = self.conversation.hears(began) || self.conversation.open_until(&self.voice).is_some_and(|until| began <= until);
                let first = !std::mem::replace(&mut self.unwritten, true);
                if first || (to_it && self.troubled.is_none_or(|at| at.elapsed() >= Duration::from_secs(60))) {
                    self.troubled = Some(Instant::now());
                    if !self.tell(Heard::Unwritten(Some(why))) {
                        return false;
                    }
                }
                return self.tell(Heard::Ear(now)) && self.tell(Heard::LetGo);
            }
        };
        // Said over its voice, which went on (no conversation of voices): taken only if said with
        // its name, or a hush with it -- and then its voice stops first. Else it goes on. **And
        // while it asks something, the answer** (2026-12-27: "Yes" and "No, Pixel", said before it
        // had finished asking, were let go, and what waited for one waited on): with its name after
        // it, as any time; or a few words, as just after its asking, for the window to take if they
        // answer it.
        let mut hushed_over = None;
        if over {
            let by_name = addressed(&text, &called).is_some() || (awaiting && named_answer(&text, &called).is_some());
            let named_hush = is_hush(&text, &called) && without_name(&text, &called) != text.trim();
            if !by_name && !named_hush {
                if awaiting && text.split_whitespace().count() <= REPLY_WORDS && self.conversation.reply_until(&self.voice).is_some_and(|until| began <= until) {
                    log::info!("ears: a few words over its voice while it asks: a reply, if they answer it");
                    return self.tell(Heard::Ear(now)) && self.tell(Heard::Reply { text: text.trim().to_string(), ended, over: true });
                }
                log::info!("ears: heard over its voice, without its name: let go, and it goes on");
                return self.tell(Heard::Ear(now)) && self.tell(Heard::LetGo);
            }
            log::info!("ears: heard over its voice, with its name: it stops");
            self.conversation.touch();
            if !self.tell(Heard::Interrupted) {
                return false;
            }
            hushed_over = (!by_name).then(|| text.trim().to_string());
        }
        let in_conversation = self.conversation.open_until(&self.voice).is_some_and(|until| began <= until);
        let replying = self.conversation.reply_until(&self.voice).is_some_and(|until| began <= until);
        let heard = heard_as(&text, &called, in_conversation, self.conversation.hears(began), awaiting, replying)
            // While what was said to it is being answered, a hush without its name is still one.
            .or_else(|| (self.conversation.answering() && is_hush(&text, &called)).then(|| (Heard::Asked { text: text.trim().to_string(), ended, follow_up: true }, false)))
            // "Stop, Spati" said over it: its name not first, and a hush.
            .or_else(|| hushed_over.map(|text| (Heard::Asked { text, ended, follow_up: false }, true)));
        let Some((meant, by_name)) = heard else {
            log::debug!("ears: not for us: {} characters", text.chars().count());
            return self.tell(Heard::Ear(now)) && self.tell(Heard::LetGo);
        };
        match (by_name, in_conversation) {
            (true, _) if meant == Heard::Called => self.conversation.called(),
            (true, _) => self.conversation.named(),
            // A reply is the window's to take or not: it touches the conversation if it does.
            _ if matches!(meant, Heard::Reply { .. }) => {}
            // Without its name, in the conversation: muted, the one follow-up there is.
            (false, true) => self.conversation.followed_up(),
            // Heard only because everything is: neither a call nor a follow-up.
            (false, false) => self.conversation.touch(),
        }
        let what = match &meant {
            Heard::Asked { text, .. } => crate::store::quoted(text),
            Heard::Reply { text, .. } => format!("{} as a reply, if it answers what it asked", crate::store::quoted(text)),
            Heard::Called => "its name".to_string(),
            other => format!("{other:?}"),
        };
        log::info!("ears: heard {what}{}", if in_conversation { " (in the conversation)" } else { "" });
        let meant = match meant {
            Heard::Asked { text, .. } => Heard::Asked { text, ended, follow_up: in_conversation },
            Heard::Reply { text, over, .. } => Heard::Reply { text, ended, over },
            other => other,
        };
        // The ears first: the figure goes from hearing straight to what the asking makes it.
        self.tell(Heard::Ear(now)) && self.tell(meant)
    }

    fn tell(&self, heard: Heard) -> bool {
        let gone = self.heard.send(heard).is_err();
        (self.wake)();
        !gone
    }
}

/// One phrase written by Whisper, with the ears' prompt and the buddy's own terms as dictation
/// hears them (`spatiand_voice::glossary`: the ones said lately and the hand-kept list in the
/// prompt; the ears know of no window, so nothing fits by what has focus) -- **and put right
/// against them only if it may be taken** (`may`, asked of what Whisper wrote): putting right may
/// ask the small model about a word, up to four seconds, and it was asked of every phrase heard,
/// the room's talk to anyone else included (the review of 2026-12-22). Noise -- what Whisper
/// barely believes (`made_up`) -- is not worth putting right either.
fn write(hemera: &Hemera, settings: &VoiceSettings, terms: &Mutex<spatiand_voice::glossary::Terms>, name: &str, samples: &[i16], may: impl Fn(&str) -> bool) -> Result<(String, f32), String> {
    let focus = spatiand_voice::Description::default();
    let mut terms = terms.lock().unwrap_or_else(|e| e.into_inner());
    let chosen = terms.choose(settings, &focus, &[]);
    let prompt = prompt(name, settings, &chosen.names);
    hemera.transcribe_words(&settings.transcription_model, samples, RATE, settings.whisper_language(), &prompt).map(|heard| {
        let text = if heard.sure < 0.4 || !may(&heard.text) { heard.text.clone() } else { terms.put_right(hemera, settings, &chosen, &heard.text, &heard) };
        (text, heard.sure)
    })
}

/// Whether what Whisper wrote, of a phrase begun at `began`, may be taken -- as the judge will
/// have it ([`heard_as`]), on the words as written: its name at its start; or without it,
/// everything being heard, an answer awaited, or a conversation open when it began.
fn may_be_taken(text: &str, name: &str, conversation: &Conversation, voice: &Voice, began: Instant) -> bool {
    addressed(text, name).is_some() || conversation.hears(began) || conversation.awaiting() || conversation.open_until(voice).is_some_and(|until| began <= until)
}

/// What Whisper is given to lean on: its name as the buddy says it -- calling it, at the start of
/// a sentence -- before a sentence in the way they speak.
///
/// **Not the name last**: Whisper given noise reads back the end of its prompt, and "Pixel, can you
/// check the log?" there was heard, over and over, in a silent room (2026-10-30). And not the name
/// alone: given "Pixel." it left the name out of "Pixel, write a short Python function...".
///
/// **Called with what nobody says to it** ([`READ_BACK`]): given sentences a buddy might say
/// ("Pixel, buka browser. Pixel, what do you think?"), Whisper wrote them down for clicks and for
/// noise, sure of them, and a room with nobody speaking asked its pal what it thinks. Of a kite,
/// it wrote none of 71 sounds that were no words; and with a greeting before the first name, 98 of
/// 100 calls in ten voices were heard, where 94 were (2026-12-22).
///
/// Between them the buddy's own names, the ones that fit best (`names`, ranked): in a sentence
/// of their own, since Whisper copies a prompt's style as well as its words.
fn prompt(name: &str, settings: &VoiceSettings, names: &[String]) -> String {
    let indonesian = settings.languages.iter().any(|l| l == "id");
    let [kite, layangan, sky] = READ_BACK;
    let (first, second) = if indonesian { (format!("Hei {name}, {layangan}."), format!("{name}, {kite}.")) } else { (format!("Hey {name}, {kite}."), format!("{name}, {sky}.")) };
    let names = spatiand_voice::context::names_sentence(names);
    let names = if names.is_empty() { String::new() } else { format!("{names}. ") };
    format!("{first} {second} {names}{}", settings.primer())
}

/// What the name is called with in Whisper's prompt: heard, it is the prompt read back.
const READ_BACK: [&str; 3] = ["the kite is blue", "layangannya biru", "the sky is wide"];

/// Why this is not something said, if it is not: Whisper writes something for anything it is given.
///
/// - One of its favourites.
/// - Words it barely believes (noise came back at 0.06-0.2, speech at 0.88 or more).
/// - Far too few for the time they took: "Okay." from 25 s of a silent room -- but not an
///   `answer` to what it asked, which may come slowly: "ya..." while thinking it over, up to
///   [`SLOW_ANSWER`].
/// - One sentence over and over, which is how it runs away with a sentence from its prompt.
/// - What the name is called with in its prompt, and nothing else ([`READ_BACK`]).
fn made_up(text: &str, seconds: f32, sure: f32, answer: bool) -> Option<&'static str> {
    if is_hallucination(text) {
        return Some("one of Whisper's favourites");
    }
    if sure < 0.4 {
        return Some("Whisper barely believes it");
    }
    let letters = text.chars().filter(|c| c.is_alphanumeric()).count();
    if seconds > 2.0 && (letters as f32) < 1.5 * seconds && !(answer && seconds <= SLOW_ANSWER) {
        return Some("too few words for the time");
    }
    let lower = text.to_lowercase();
    let sentences: Vec<&str> = lower.split(['.', '?', '!']).map(str::trim).filter(|s| !s.is_empty()).collect();
    if sentences.iter().any(|s| sentences.iter().filter(|o| o == &s).count() >= 3) {
        return Some("one sentence over and over");
    }
    if !sentences.is_empty() && sentences.iter().all(|s| READ_BACK.iter().any(|read| s.ends_with(read))) {
        return Some("its prompt, read back");
    }
    None
}

/// What `text` asks of a figure called `name`: anything at all when it is in a conversation (or
/// was asked to listen), else only what begins with its name.
fn meant(text: &str, name: &str, in_conversation: bool) -> Option<Heard> {
    match addressed(text, name) {
        Some(rest) if rest.is_empty() => Some(Heard::Called),
        Some(rest) => Some(Heard::Asked { text: rest, ended: Instant::now(), follow_up: in_conversation }),
        None if in_conversation => Some(Heard::Asked { text: text.to_string(), ended: Instant::now(), follow_up: true }),
        None => None,
    }
}

/// What is taken of `text` by a figure called `name`, and whether it was by its name: what begins
/// with the name always; anything at all in a conversation (`in_conversation`: begun within the
/// follow-up's time, and muted only once), or while everything said is heard (`all`: the
/// microphone's button).
fn taken(text: &str, name: &str, in_conversation: bool, all: bool) -> Option<(Heard, bool)> {
    let by_name = addressed(text, name).is_some();
    meant(text, name, in_conversation || all).map(|heard| (heard, by_name))
}

/// What is taken of `text`, as [`taken`] has it -- and, while what it asked waits for an answer
/// (`awaiting`): a yes or a no with its name after it ("Ya, Pixel", "No, Pixel") is that answer,
/// whenever said (the greeting before its name made "Ya, Pixel" a call, answered "Yes?"); and a
/// few words that nothing else takes, begun soon after its asking ended (`replying`), are a
/// reply, which the window takes only if it answers what was asked ([`Heard::Reply`]).
fn heard_as(text: &str, name: &str, in_conversation: bool, all: bool, awaiting: bool, replying: bool) -> Option<(Heard, bool)> {
    if awaiting {
        if let Some(answer) = named_answer(text, name) {
            return Some((Heard::Asked { text: answer, ended: Instant::now(), follow_up: in_conversation }, true));
        }
    }
    match taken(text, name, in_conversation, all) {
        Some(taken) => Some(taken),
        None if awaiting && replying && text.split_whitespace().count() <= REPLY_WORDS => Some((Heard::Reply { text: text.trim().to_string(), ended: Instant::now(), over: false }, false)),
        None => None,
    }
}

/// Whether `text` is an answer to what waits for one, by its words alone: a yes or a no, with
/// its name after it or not. (A choice is the window's to know.)
fn is_answer(text: &str, name: &str) -> bool {
    crate::brain::agrees(text).is_some() || named_answer(text, name).is_some()
}

/// A yes or a no said with its name after it -- "Ya, Pixel", "Oke Pixel", "No, Pixel" -- as the
/// words before the name; nothing for anything else.
fn named_answer(text: &str, name: &str) -> Option<String> {
    before_name(text, name).filter(|before| crate::brain::agrees(before).is_some())
}

/// Whether every word of `text` is one it said lately: a few words heard over its voice that are
/// so may be its own.
pub fn all_said(text: &str, lately_said: &str) -> bool {
    let plain = |text: &str| text.split_whitespace().map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase()).filter(|w| !w.is_empty()).collect::<Vec<_>>();
    let said = plain(lately_said);
    plain(text).iter().all(|w| said.contains(w))
}

/// The words before `name`, when it ends what was said ("Ya, Pixel" -> "Ya"); nothing when it
/// does not, or nothing comes before it.
fn before_name(text: &str, name: &str) -> Option<String> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let wanted = plain_word(name);
    if wanted.is_empty() {
        return None;
    }
    // The name may come as one word more than it has ("Pi xel"), as many, or one.
    let most = (name.split_whitespace().count().max(1) + 1).min(words.len().saturating_sub(1));
    for n in 1..=most {
        let said: String = words[words.len() - n..].iter().map(|w| plain_word(w)).collect();
        if near(&said, &wanted, n) {
            let before = words[..words.len() - n].join(" ");
            let before = before.trim_end_matches([',', '.', '!', '?', ':', ';', ' ']).trim().to_string();
            return (!before.is_empty()).then_some(before);
        }
    }
    None
}

/// **`text` without its name**, wherever it is said in it -- "yes Pixel", "ya, Pixel", "the
/// second one, Pixel" -- for what was said to be judged an answer, which its name is no part of:
/// the window's yes and no (`brain::agrees`) and its choices do not know it, and each made such an
/// answer none (the review of 2026-12-22). Its name as it sounds (`plain_word`), anywhere; nearly
/// it -- a letter off, as [`addressed`] has it -- only at either end, where a name is said to
/// someone, so that a word in the middle that is merely like it stays. Nothing but its name: the
/// text as it was.
pub fn without_name(text: &str, name: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let wanted = plain_word(name);
    if wanted.is_empty() {
        return text.trim().to_string();
    }
    // The name may come as one word more than it has ("Pi xel"), as many, or one.
    let most = name.split_whitespace().count().max(1) + 1;
    let said = |at: usize, n: usize| words[at..at + n].iter().map(|w| plain_word(w)).collect::<String>();
    let name_at = |at: usize| {
        let fits = |n: &usize| at + n <= words.len();
        (1..=most).filter(fits).find(|&n| said(at, n) == wanted).or_else(|| (1..=most).filter(fits).filter(|&n| at == 0 || at + n == words.len()).find(|&n| near(&said(at, n), &wanted, n)))
    };
    let mut kept = Vec::new();
    let mut at = 0;
    while at < words.len() {
        match name_at(at) {
            Some(n) => at += n,
            None => {
                kept.push(words[at]);
                at += 1;
            }
        }
    }
    if kept.iter().all(|w| plain_word(w).is_empty()) {
        return text.trim().to_string();
    }
    kept.join(" ")
}

/// Whether what was said is only "be quiet" -- "stop", "shh", "quiet please", "diam", "sudah,
/// stop" -- in either language, with the name of the pal (`name`) or none: it is silenced, and
/// nothing is asked (the owner, 2026-11-15: "sometimes I just want it to be shut up"). Thanks or
/// a goodbye with it ("sudah, makasih") is not only that: the model hears it, and may go. (Its
/// name was "pixel" here whatever the pal was called: "stop, Spati" was asked of the model.)
pub fn is_hush(text: &str, name: &str) -> bool {
    let text = without_name(text, name);
    let words: Vec<String> = text.split_whitespace().map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase()).filter(|w| !w.is_empty()).collect();
    if words.is_empty() || words.len() > 5 {
        return false;
    }
    // Words that say it.
    const HUSH: &[&str] = &[
        "stop", "quiet", "hush", "shh", "shhh", "sh", "ssst", "sst", "psst", "silence", "enough", "shut", "diam", "berhenti", "stopp", "cukup", "hentikan", "setop",
    ];
    // Words that may come with them.
    const WITH: &[&str] = &[
        "please", "now", "it", "be", "up", "talking", "ok", "okay", "oke", "that's", "thats", "that", "is", "dong", "ya", "dulu", "sudah", "udah", "dah", "aja", "saja", "tolong", "deh", "you", "can", "just", "wait", "hey", "hei",
    ];
    words.iter().any(|w| HUSH.contains(&w.as_str())) && words.iter().all(|w| HUSH.contains(&w.as_str()) || WITH.contains(&w.as_str()))
}

/// What the buddy said over it, without what was its own voice: Whisper, given what the
/// microphone heard after it stopped, may write the end of its own last words first ("...a woman
/// named Mera. Wait, what is the capital of France?"), or nothing but them when the gate took its
/// voice for the buddy's. Mostly its own words -- three in four of the longer words (four
/// letters or more, at least three of them) are words it said in the last half minute -- and it
/// was its own voice: `None`. Else its own words at the start are taken off: as many as are, in
/// that order, words it said one after another (the end of its sentence, heard before the
/// buddy's), three of them or a sentence's end -- not every word it happened to say somewhere
/// ("Is that the only one?" is the buddy's, though it said "is", "that" and "one"). A safeguard behind the canceller and the
/// gate; Whisper does not write its words as they were said ("that's" for "that"), so it goes by
/// words, not by the sentence.
pub fn not_its_own(text: &str, lately_said: &str) -> Option<String> {
    let plain = |w: &str| w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase().replace('\'', "");
    let in_order: Vec<String> = lately_said.split_whitespace().map(plain).filter(|w| !w.is_empty()).collect();
    let said: std::collections::HashSet<&String> = in_order.iter().collect();
    let words: Vec<&str> = text.split_whitespace().collect();
    let long: Vec<String> = words.iter().map(|w| plain(w)).filter(|w| w.chars().count() >= 4).collect();
    let its = long.iter().filter(|w| said.contains(*w)).count();
    if long.len() >= 3 && its * 4 >= long.len() * 3 {
        return None;
    }
    // Its own words at the start: the longest run of them that it said one after another, if
    // more than two -- **or two that end as a sentence or a part of one does** ("in spring. What
    // is ..."), or are all there is. Any two were taken off until 2026-12-27, and two common words
    // are said some time in half a minute: "I don't want that one", after "I don't know if ...",
    // was asked as "want that one".
    let heard: Vec<String> = words.iter().map(|w| plain(w)).collect();
    let run = (0..in_order.len()).map(|from| in_order[from..].iter().zip(&heard).take_while(|(a, b)| a == b).count()).max().unwrap_or(0);
    let ends = |at: usize| words[at].ends_with(|c: char| matches!(c, '.' | '!' | '?' | ',' | ';' | ':' | '-' | '\u{2026}'));
    let cut = if run >= 3 || run == 2 && (ends(1) || words.len() == 2) { run } else { 0 };
    let rest = words[cut..].join(" ");
    let rest = rest.trim_start_matches(|c: char| !c.is_alphanumeric()).trim().to_string();
    if rest.chars().filter(|c| c.is_alphanumeric()).count() < 2 {
        None
    } else {
        Some(rest)
    }
}

/// What a name may be called with. "Oke Spati" is written "Oks, Spati", "Oaks, Spati" and "Oh,
/// Spati" too.
const GREETINGS: &[&str] = &["hei", "hey", "hai", "hi", "halo", "hallo", "hello", "oke", "ok", "okay", "oks", "oaks", "oh", "eh", "ya", "yo"];

/// Spati's name, as names are compared, and the other halves of Spatiand's own names, which
/// Whisper writes apart: "Spati Mesh is slow" is said of SpatiMesh, to nobody (half of 24 sentences
/// about the applications were written so, in four voices, 2026-12-22).
const SPATI: &str = "spati";
const APPLICATIONS: &[&str] = &["and", "mesh", "reel", "real", "quill", "quail", "shelf", "loupe", "loop", "pal", "pol", "key", "world"];

/// Words of their own that Whisper may write for Spati's name: its name when it is called -- after
/// a greeting, or set apart from what follows -- and else themselves ("Spatial audio is on").
/// **And the name with its "S" unheard**: said alone, first, its faint "S" and the hush of its
/// "p" before the vowel, it was written "Fatih, buka browser." and "Fati, tolong putar musik." in
/// two voices of ten (2026-12-22), and "Fatih," and "Fadi," on the Beam Pro and the desk
/// (2026-12-23): three letters off, and missed, where "Hey, Spotty!" was taken. A Fatih, a Fadi
/// or a Fati spoken of ("Fatih is coming") is not taken; one called -- "Fadi, ..." -- is.
const FOR_SPATI: &[&str] = &["spatial", "spotty", "fatih", "fati", "fadi"];

/// Whether `text` begins with `name` (after a greeting, perhaps): the rest of it, if so.
///
/// By sound as well as by letters: Whisper writes "Pixel" as "Piksel" when the sentence around it
/// is Indonesian, so both are put into one spelling first (`x` as `ks`, `ph` as `f`, ...).
///
/// **Called, not spoken of**: its name as it sounds begins a request however it is written on; a
/// word only near it -- a letter off -- or one Whisper writes for it ([`FOR_SPATI`]) only when it
/// is called: after a greeting, or set apart from what follows ("Saati, open the browser"). Of 72
/// sentences that only sound near, "Spata was a city in Greece" and "Spari tenti malam, jadi
/// enggak?" were taken for calls -- and "Pati jagung itu murah" would be -- each a word a letter
/// off with no pause after it (2026-12-22's writings). Its plural and its possessive ("Pixels",
/// "Pixel's") are spoken of, never called (the review of 2026-12-22).
pub fn addressed(text: &str, name: &str) -> Option<String> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let plain = plain_word;
    let wanted = plain(name);
    if wanted.is_empty() {
        return None;
    }
    let letters = |w: &str| -> String { w.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect() };
    let mut at = 0;
    while at < words.len() && greeting(&plain(words[at])) && at < 2 {
        at += 1;
    }
    // The name may come as one word more than it has ("Pi xel"), as many, or one.
    let most = name.split_whitespace().count().max(1) + 1;
    for n in 1..=most {
        if at + n > words.len() {
            continue;
        }
        let said: String = words[at..at + n].iter().map(|w| plain(w)).collect();
        let next = words.get(at + n);
        let apart = next.is_none() || !words[at + n - 1].ends_with(char::is_alphanumeric);
        let called = at > 0 || apart;
        // A greeting written with it, in one word ("Okspati"): only before the name itself.
        let greeted = n == 1 && said.strip_suffix(&wanted).is_some_and(greeting);
        // "Pixels", "Pixel's": its plural, its possessive.
        let spoken_of = said.strip_suffix('s') == Some(wanted.as_str());
        let nearly = called && !spoken_of && near(&said, &wanted, n);
        let for_it = n == 1 && wanted == SPATI && called && FOR_SPATI.contains(&letters(words[at]).as_str());
        if said == wanted || nearly || greeted || for_it {
            if wanted == SPATI && !apart && next.is_some_and(|w| APPLICATIONS.contains(&letters(w).as_str())) {
                return None;
            }
            let rest = words[at + n..].join(" ");
            let rest = rest.trim_start_matches([',', '.', '!', '?', ':', ';', ' ']).trim().to_string();
            return Some(rest);
        }
    }
    None
}

/// Whether a word as names are compared ([`plain_word`]) is one of the [`GREETINGS`], as they are
/// compared: "Hello" is "helo".
fn greeting(plain: &str) -> bool {
    GREETINGS.iter().any(|g| plain_word(g) == plain)
}

/// A word as names are compared: its letters and digits, in lower case, spelled as it sounds.
fn plain_word(w: &str) -> String {
    sounded(&w.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>())
}

/// One spelling for what sounds alike, in English and Indonesian; a letter written twice is said
/// once ("Spaati", the speech engine's most frequent spelling of Spati's name, is Spati).
fn sounded(w: &str) -> String {
    let mut sound = w.replace("ph", "f").replace('x', "ks").replace("ck", "k").replace('q', "k").replace('c', "k").replace('v', "f").replace('z', "s");
    sound.dedup_chars();
    sound
}

/// A letter written twice or more in a row, once.
trait Dedup {
    fn dedup_chars(&mut self);
}

impl Dedup for String {
    fn dedup_chars(&mut self) {
        let mut last = None;
        self.retain(|c| last.replace(c) != Some(c));
    }
}

/// `a` near enough to be the name `b`: a letter off, two for a long name said as one word. Said as
/// two words, only a letter off -- "pick sale" is not "Pixel".
fn near(a: &str, b: &str, words: usize) -> bool {
    if a == b {
        return true;
    }
    // (By the name's own length: by the longer of the two, "simpati" was a Spati.)
    let allowed = if words == 1 && b.chars().count() >= 7 { 2 } else { 1 };
    a.chars().count().max(b.chars().count()) >= 4 && distance(a, b) <= allowed
}

fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut diagonal = row[0];
        row[0] = i;
        for j in 1..=b.len() {
            let above = row[j];
            row[j] = (diagonal + (a[i - 1] != b[j - 1]) as usize).min(row[j - 1] + 1).min(above + 1);
            diagonal = above;
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_name_at_the_start_is_for_it() {
        assert_eq!(addressed("Hei Pixel, buka SpatiQuill.", "Pixel").as_deref(), Some("buka SpatiQuill."));
        assert_eq!(addressed("Piksel tolong ingatkan aku", "Pixel").as_deref(), Some("tolong ingatkan aku"));
        assert_eq!(addressed("Pixel.", "Pixel").as_deref(), Some(""));
        assert_eq!(addressed("Oke Pixel open the browser", "Pixel").as_deref(), Some("open the browser"));
        // A name of three words, said as three, or with one of them in two.
        assert_eq!(addressed("Hey Mister Pixel Bot, open the browser", "Mister Pixel Bot").as_deref(), Some("open the browser"));
        assert_eq!(addressed("Mister Pi xel Bot, open it", "Mister Pixel Bot").as_deref(), Some("open it"));
        assert_eq!(addressed("Mister Pixel, open it", "Mister Pixel Bot"), None);
    }

    #[test]
    fn its_own_words_heard_over_it_are_not_the_buddy_s() {
        let said = "Once there was a lighthouse. A keeper of the light in those days was a woman named Mera. She lived alone.";
        assert_eq!(not_its_own("A keeper of the light in those days was a woman named Mera. Wait, what is the capital of France?", said).as_deref(), Some("Wait, what is the capital of France?"));
        assert_eq!(not_its_own("woman named Mera.", said), None);
        assert_eq!(not_its_own("What is the capital of France?", said).as_deref(), Some("What is the capital of France?"));
        assert_eq!(not_its_own("Stop.", said).as_deref(), Some("Stop."));
        // As Whisper wrote its own voice, heard as the buddy's (2026-11-15).
        let said = "Once, on a rock that the maps argued about, there stood a light. Iwan was not a large man, and his hair had gone the colour of the sea.";
        assert_eq!(not_its_own("Once on a rock that's- Iwan was not a large man, and his hair had gone the color of-", said), None);
        assert_eq!(not_its_own("and what does Iwan do at night?", said).as_deref(), Some("and what does Iwan do at night?"));
    }

    #[test]
    fn only_its_own_words_in_their_order_are_taken_off() {
        // Words it said, but not one after another: the buddy's question, whole.
        let said = "That is the only lighthouse on the coast, and one of the oldest. What a place it is.";
        assert_eq!(not_its_own("Is that the only one?", said).as_deref(), Some("Is that the only one?"));
        assert_eq!(not_its_own("What is the capital of France?", "Is it the right time? What a day.").as_deref(), Some("What is the capital of France?"));
        // The end of its own sentence first: that much is taken off.
        assert_eq!(not_its_own("lovely in spring. What is the capital of France?", "Paris is lovely in spring.").as_deref(), Some("What is the capital of France?"));
    }

    #[test]
    fn be_quiet_is_only_that() {
        for said in ["Stop.", "stop it", "Shh!", "quiet please", "Be quiet.", "shut up", "Diam!", "sudah, stop", "Cukup dulu ya", "Berhenti.", "okay stop", "that's enough"] {
            assert!(is_hush(said, "Spati"), "{said:?}");
        }
        for said in ["stop the music in the browser", "sudah, makasih", "berhenti di halaman dua", "what is a stop sign", "yes", "wait", "enough about that, tell me about the moon"] {
            assert!(!is_hush(said, "Spati"), "{said:?}");
        }
    }

    #[test]
    fn its_name_elsewhere_is_not() {
        assert_eq!(addressed("Aku suka pixel art", "Pixel"), None);
        assert_eq!(addressed("Hei, ini pixel", "Pixel"), None);
        assert_eq!(addressed("Pick sale itu murah", "Pixel"), None);
    }

    /// As Whisper wrote what ten voices said, in English and Indonesian (2026-12-22).
    #[test]
    fn spatis_name_is_heard_and_not_in_the_names_that_begin_with_it() {
        let rest = |text: &str| addressed(text, "Spati");
        for called in ["Spati.", "Hey, Spaati.", "Spa-ti.", "Hey, Spotty!", "Spatial.", "Hei Spati!"] {
            assert_eq!(rest(called).as_deref(), Some(""), "{called}");
        }
        for asked in ["Spati, open the browser.", "Spaati, open the browser.", "Saati, open the browser.", "Oke, Sepati, open the browser.", "Oks, Spati, open the browser.", "Okspati, open the browser.", "Oh, Spati, open the browser.", "Spati open the browser.", "Hey Spatial open the browser.", "Spatial, open the browser."] {
            assert_eq!(rest(asked).as_deref(), Some("open the browser."), "{asked}");
        }
        // Of the applications and the room, and other words: to nobody.
        for not in ["Spati Mesh is slow today.", "Spaati mesh is slow today.", "Saati Reel is playing the film.", "Spati Real is playing the film.", "Spatimesh is slow today.", "Spatiand needs an update.", "Spatiquil can't open that file.", "SpatiPal is the assistant's app.", "Spatial audio is on in the glasses.", "Spatial computing is the future.", "Spotty connection in here.", "Simpati itu perlu.", "Spageti buat makan malam?", "Seperti biasa, aku pulang jam lima.", "Sepatu aku di mana ya?", "Spotify is playing in the kitchen.", "Patti is coming to the party tonight.", "Party nanti malam jadi nggak?"] {
            assert_eq!(rest(not), None, "{not}");
        }
        // Asked of an application, all the same; and only its name is so: another pal's is not.
        assert_eq!(rest("Spati, mesh the two parts together.").as_deref(), Some("mesh the two parts together."));
        assert_eq!(addressed("Nova and the others", "Nova").as_deref(), Some("and the others"));
        assert_eq!(addressed("Heypixel, open it", "Pixel").as_deref(), Some("open it"));
        // Greetings as they are compared, a letter written twice said once.
        for greeted in ["Hello Spati, open it", "Hallo, Spati, open it", "Helloo Spati open it", "Oaks, Spati, open it", "Okspati, open it"] {
            assert_eq!(rest(greeted).as_deref(), Some("open it"), "{greeted}");
        }
    }

    /// As the speech engine wrote "Spati" said first, its "S" unheard: in two voices of ten
    /// (2026-12-22), and on the Beam Pro and the desk (2026-12-23, "Fatih," and "Fadi,").
    #[test]
    fn spati_with_its_s_unheard_is_still_called_and_a_fatih_spoken_of_is_not() {
        let rest = |text: &str| addressed(text, "Spati");
        for (written, asked) in [
            ("Fatih, buka browser.", "buka browser."),
            ("Fati, tolong puta musik.", "tolong puta musik."),
            ("Fati, Tolong Putar Music.", "Tolong Putar Music."),
            ("Fadi, what is the capital of France?", "what is the capital of France?"),
            ("Fatih, tell me a long story about a small boat.", "tell me a long story about a small boat."),
            ("Hey Fadi, what time is it?", "what time is it?"),
            ("Fati.", ""),
        ] {
            assert_eq!(rest(written).as_deref(), Some(asked), "{written}");
        }
        // Spoken of, not called; and SpatiMesh written so (2026-12-22): to nobody.
        for not in ["Fatih is coming to the meeting tomorrow.", "Fadi bilang besok libur.", "Fati mesh lagi lemotni.", "Fatimah sudah pulang.", "Fadil, can you pass the salt?"] {
            assert_eq!(rest(not), None, "{not}");
        }
        // Only Spati's: a pal called otherwise is not called by them.
        assert_eq!(addressed("Fatih, buka browser.", "Pixel"), None);
    }

    /// A word only near its name is a call when it is set apart or greeted, as a name is called;
    /// at the head of a sentence that goes on, it is another word. Its name as it sounds is a call
    /// however it goes on. (The near sentences as the speech engine wrote them, 2026-12-22.)
    #[test]
    fn a_word_only_near_its_name_is_a_call_only_when_it_is_called() {
        let rest = |text: &str| addressed(text, "Spati");
        for (written, asked) in [
            ("Saati, open the browser.", "open the browser."),
            ("Sati, besok hujan gak?", "besok hujan gak?"),
            ("Hey Spaati, what time is it?", "what time is it?"),
            ("Hei spaati.", ""),
            ("Spaati, itty bad.", "itty bad."),
            ("Spati open the browser.", "open the browser."),
            ("Spati buka browser.", "buka browser."),
            ("Piksel tolong ingatkan aku", "tolong ingatkan aku"),
        ] {
            let name = if written.starts_with("Piksel") { "Pixel" } else { "Spati" };
            assert_eq!(addressed(written, name).as_deref(), Some(asked), "{written}");
        }
        for not in ["Spata was a city in Greece.", "Spari tenti malam, jadi enggak?", "Pati jagung itu murah.", "Sati ini kucingku.", "Spaati mesh is slow today."] {
            assert_eq!(rest(not), None, "{not}");
        }
        // (Said exactly, it is its name, whatever follows: "Spati nanti malam jadi enggak?",
        // which was "Party nanti malam", is taken, as it was.)
        assert_eq!(rest("Spati nanti malam jadi enggak?").as_deref(), Some("nanti malam jadi enggak?"));
    }

    #[test]
    fn its_plural_and_its_possessive_are_spoken_of_not_called() {
        for (not, name) in [("Pixels are dead on this screen.", "Pixel"), ("Pixel's battery is low.", "Pixel"), ("Pixels, everywhere pixels.", "Pixel"), ("Spati's voice is nice.", "Spati"), ("Spatis.", "Spati"), ("Novas are bright.", "Nova")] {
            assert_eq!(addressed(not, name), None, "{not}");
        }
        assert_eq!(addressed("Pixel, the battery is low.", "Pixel").as_deref(), Some("the battery is low."));
    }

    #[test]
    fn be_quiet_with_its_own_name_is_only_that() {
        for (said, name) in [("stop Spati", "Spati"), ("Spati, diam.", "Spati"), ("shh, Spaati", "Spati"), ("stop it Pixel", "Pixel"), ("Mister Pixel Bot, be quiet", "Mister Pixel Bot")] {
            assert!(is_hush(said, name), "{said:?} to {name}");
        }
        // Another's name is not its own, and its name alone is no hush.
        for (said, name) in [("stop Pixel", "Spati"), ("Spati", "Spati"), ("stop pixel art", "Pixel")] {
            assert!(!is_hush(said, name), "{said:?} to {name}");
        }
    }

    #[test]
    fn in_a_conversation_anything_said_is_for_it() {
        let asked = |h: Option<Heard>| match h {
            Some(Heard::Asked { text, .. }) => Some(text),
            _ => None,
        };
        assert_eq!(asked(meant("and the browser too", "Pixel", true)).as_deref(), Some("and the browser too"));
        assert_eq!(meant("and the browser too", "Pixel", false), None);
        assert_eq!(asked(meant("Pixel, buka browser", "Pixel", false)).as_deref(), Some("buka browser"));
        assert_eq!(meant("Pixel?", "Pixel", true), Some(Heard::Called));
    }

    #[test]
    fn whisper_hears_the_name_as_it_is_said() {
        let both = VoiceSettings::default();
        assert_eq!(
            prompt("Pixel", &both, &[]),
            format!("Hei Pixel, layangannya biru. Pixel, the kite is blue. {}", both.primer())
        );
        let english = VoiceSettings { languages: vec!["en".into()], ..Default::default() };
        assert!(prompt("Pixel", &english, &[]).starts_with("Hey Pixel, the kite is blue. Pixel, the sky is wide. "));
        // The buddy's names between its name and the way they speak, the best fit last.
        let names = vec!["Spatiand".to_string(), "hemera".to_string()];
        assert!(prompt("Pixel", &english, &names).contains("the sky is wide. hemera, Spatiand. Okay, let me"));
        // Read back, it is nobody's; said among other words, it is.
        for read in ["Pixel, the kite is blue.", "Hei Pixel, layangannya biru. Pixel, the kite is blue.", "the sky is wide"] {
            assert!(made_up(read, 1.5, 0.98, false).is_some(), "{read}");
        }
        assert_eq!(made_up("Pixel, the kite is blue and I like it.", 2.0, 0.9, false), None);
    }

    #[test]
    fn what_whisper_makes_of_a_silent_room_is_let_go() {
        // As they came from the owner's room, 2026-10-30.
        assert!(made_up("Okay.", 25.0, 0.73, false).is_some());
        assert!(made_up("the", 3.0, 0.9, false).is_some());
        assert!(made_up("Pixel, can you check the log? Pixel, can you check the log? Pixel, can you check the log?", 25.0, 0.9, false).is_some());
        assert!(made_up("Oke.", 1.0, 0.06, false).is_some());
        // What people say.
        assert_eq!(made_up("Oke.", 0.8, 0.9, false), None);
        assert_eq!(made_up("Pixel, can you check the log?", 2.0, 0.95, false), None);
        assert_eq!(made_up("ya", 1.2, 0.7, false), None);
        // A yes thought over while something waits for one: slow, and not too few for its time.
        assert!(made_up("ya", 2.6, 0.8, false).is_some());
        assert_eq!(made_up("ya", 2.6, 0.8, true), None);
        // Whisper's own favourites, and what it barely believes, are not saved by it.
        assert!(made_up("Oke.", 2.6, 0.2, true).is_some());
        // Nor what it made of a silent room: "Okay." from 25 s is no slow yes, whatever waits
        // for one (the review of 2026-12-22).
        assert!(made_up("Okay.", 25.0, 0.73, true).is_some());
        assert_eq!(made_up("iya", 5.5, 0.8, true), None);
    }

    #[test]
    fn while_it_waits_for_an_answer_a_few_words_soon_after_are_a_reply_and_its_name_after_a_yes_is_the_yes() {
        let asked = |text: &str, heard: Option<(Heard, bool)>| match heard {
            Some((Heard::Asked { text: said, .. }, by_name)) => Some(("asked", said, by_name)),
            Some((Heard::Reply { text: said, .. }, by_name)) => Some(("reply", said, by_name)),
            Some((Heard::Called, by_name)) => Some(("called", String::new(), by_name)),
            other => {
                assert!(other.is_none(), "{text:?}: {other:?}");
                None
            }
        };
        let judge = |text: &str, in_conversation: bool, all: bool, awaiting: bool, replying: bool| asked(text, heard_as(text, "Pixel", in_conversation, all, awaiting, replying));
        // Out of a conversation -- typed, or muted after its one follow-up -- soon after it asked:
        // a few words are a reply, for the window to take if they answer.
        assert_eq!(judge("yes", false, false, true, true), Some(("reply", "yes".into(), false)));
        assert_eq!(judge("ya, tutup aja", false, false, true, true), Some(("reply", "ya, tutup aja".into(), false)));
        // Not later, though the question is still shown; not more than a few words; not with
        // nothing asked.
        assert_eq!(judge("yes", false, false, true, false), None);
        assert_eq!(judge("so then he said yes to the whole plan", false, false, true, true), None);
        assert_eq!(judge("yes", false, false, false, true), None);
        // In the conversation, or with everything heard, it is asked as ever.
        assert_eq!(judge("yes", true, false, true, true), Some(("asked", "yes".into(), false)));
        assert_eq!(judge("yes", false, true, true, false), Some(("asked", "yes".into(), false)));
        // Its name after a yes or a no is that answer, any time while it waits for one; without
        // anything waiting it is a call, as a greeting and its name always were.
        assert_eq!(judge("Ya, Pixel.", false, false, true, false), Some(("asked", "Ya".into(), true)));
        assert_eq!(judge("Oke Pixel", false, false, true, false), Some(("asked", "Oke".into(), true)));
        assert_eq!(judge("No, Pixel", false, false, true, false), Some(("asked", "No".into(), true)));
        assert_eq!(judge("Ya, Pixel.", false, false, false, false), Some(("called", String::new(), true)));
        assert_eq!(judge("Hei Pixel", false, false, true, true), Some(("called", String::new(), true)));
        // Its name first is asked as it was: "Pixel, yes" is "yes".
        assert_eq!(judge("Pixel, yes", false, false, true, false), Some(("asked", "yes".into(), true)));
        // Its name at the end of something else is no answer.
        assert_eq!(judge("I like that Pixel", false, false, true, false), None);
        assert!(is_answer("Ya, Pixel", "Pixel") && is_answer("no thanks", "Pixel") && !is_answer("Hei Pixel", "Pixel") && !is_answer("music", "Pixel"));
    }

    #[test]
    fn a_reply_counts_from_when_its_asking_ended_in_a_typed_conversation_too() {
        let voice = Voice::silent();
        std::thread::sleep(Duration::from_millis(360));
        let c = Conversation::new();
        // Typed: no conversation of voices, so nothing without its name -- but what it asked
        // is answered without it for a while.
        c.typed();
        assert!(c.open_until(&voice).is_none());
        assert!(c.reply_until(&voice).is_none() && !c.awaiting());
        let asked = Instant::now();
        c.set_awaiting(Some(asked), true, None);
        let until = c.reply_until(&voice).unwrap();
        assert!(c.awaiting() && until >= asked + FOLLOW_UP - Duration::from_millis(5) && until <= asked + FOLLOW_UP + Duration::from_millis(5));
        assert!(c.open_until(&voice).is_none(), "a reply opens no conversation");
        c.set_awaiting(None, true, None);
        assert!(c.reply_until(&voice).is_none() && !c.awaiting());
        // Not asked aloud (its voice off): it waits for an answer -- its name with a yes is
        // one -- but there is no time for a reply without its name (the review of 2026-12-22).
        c.set_awaiting(Some(Instant::now()), false, None);
        assert!(c.awaiting() && c.reply_until(&voice).is_none());
        let heard = |text: &str| heard_as(text, "Pixel", false, false, c.awaiting(), c.reply_until(&voice).is_some()).map(|(h, _)| h);
        assert!(heard("yes").is_none());
        assert!(matches!(heard("Ya, Pixel"), Some(Heard::Asked { text, .. }) if text == "Ya"));
    }

    #[test]
    fn its_name_is_taken_out_of_an_answer_wherever_it_is_said() {
        // (The review of 2026-12-22: "yes Pixel" was no yes to the window.)
        assert_eq!(without_name("yes Pixel", "Pixel"), "yes");
        assert_eq!(without_name("Ya, Pixel.", "Pixel"), "Ya,");
        assert_eq!(without_name("Pixel, the second one", "Pixel"), "the second one");
        assert_eq!(without_name("the second one, Piksel", "Pixel"), "the second one,");
        assert_eq!(without_name("yes Pixel please", "Pixel"), "yes please");
        assert_eq!(without_name("Yes, Lara X, close it", "Lara X"), "Yes, close it");
        // Nearly its name at an end ("Pixil"), not in the middle: a word like it stays there.
        assert_eq!(without_name("ok Pixil", "Pixel"), "ok");
        assert_eq!(without_name("Mira a film", "Mira"), "a film");
        assert_eq!(without_name("call Mia and Tom", "Mira"), "call Mia and Tom");
        // Nothing but its name, or nothing of it: as it was.
        assert_eq!(without_name("Pixel.", "Pixel"), "Pixel.");
        assert_eq!(without_name("a film please", "Pixel"), "a film please");
    }

    #[test]
    fn what_it_says_after_its_asking_was_heard_out_opens_no_more_time_for_a_reply() {
        use spatiand_voice::speech::SPEECH_RATE;
        let near = |a: Instant, b: Instant| a.max(b).duration_since(a.min(b)) < Duration::from_millis(5);
        let voice = Voice::silent();
        let c = Conversation::new();
        let asked = Instant::now();
        // Its question said, two seconds of it: while it is being said, the time counts from its
        // voice's quiet.
        voice.pretend_played(asked, &vec![0.0; SPEECH_RATE as usize * 2]);
        c.set_awaiting(Some(asked), true, None);
        assert!(near(c.reply_until(&voice).unwrap(), asked + Duration::from_secs(2) + FOLLOW_UP));
        // Heard out; then a reminder said, a picture's being ready told, half a minute later:
        // the time still counts from the asking's end (the review of 2026-12-22).
        let out = asked + Duration::from_secs(2);
        c.set_awaiting(Some(asked), true, Some(out));
        voice.pretend_played(asked + Duration::from_secs(30), &vec![0.0; SPEECH_RATE as usize * 3]);
        assert!(near(c.reply_until(&voice).unwrap(), out + FOLLOW_UP));
        // Nothing asked: no time for a reply, and nothing left of the last.
        c.set_awaiting(None, true, Some(out));
        assert!(c.reply_until(&voice).is_none());
        c.set_awaiting(Some(asked + Duration::from_secs(40)), true, None);
        assert!(near(c.reply_until(&voice).unwrap(), asked + Duration::from_secs(40) + FOLLOW_UP));
    }

    /// The ears as they run ([`cut`]), on a microphone fed in real time through a pipe, with the
    /// test room putting its voice back into it as a speaker beside the microphone would (120 ms
    /// later, 20 dB down): for 1.5 s it has a line waiting and nothing heard -- the larger model
    /// handed it over, the sentence being made -- then its sentence plays, handed to the room as
    /// the voice hands it, 50 ms at a time a fifth of a second ahead; keys clicking all the while,
    /// as the owner typed his questions on the Mac (2026-11-19), and perhaps the buddy speaking
    /// over it from `buddy_at`. When each interruption was told, in seconds, and how many times
    /// the voice was stopped.
    fn the_ears_hear(seconds: f64, typing: f32, buddy_at: Option<f64>) -> (Vec<f64>, u64) {
        let (told, cuts, _) = the_ears_hear_in(true, seconds, seconds, typing, buddy_at);
        (told, cuts)
    }

    /// As [`the_ears_hear`], in a conversation begun by its name (`named`) or one typed, its voice
    /// playing `voice_for` seconds of the `seconds`; and how many phrases were cut as said over
    /// its voice (`Said::Phrase::over`).
    fn the_ears_hear_in(named: bool, seconds: f64, voice_for: f64, typing: f32, buddy_at: Option<f64>) -> (Vec<f64>, u64, usize) {
        use spatiand_voice::speech::SPEECH_RATE;
        use std::io::Write;
        let voice = Voice::silent();
        let (reader, mut writer) = std::io::pipe().unwrap();
        let microphone = std::fs::File::from(std::os::fd::OwnedFd::from(reader));
        let (said_tx, said_rx) = channel();
        let stopped = Arc::new(AtomicBool::new(false));
        let mut over = 0;
        let ears = {
            let (voice, stopped) = (voice.clone(), stopped.clone());
            // (A conversation begun by its name: one in which it is spoken over; or one typed.)
            let conversation = Arc::new(Conversation::new());
            if named {
                conversation.named();
            } else {
                conversation.typed();
            }
            std::thread::spawn(move || cut(microphone, voice, conversation, stopped, said_tx, Some(SimulatedRoom::new(0.1, 0.12, 0.0))))
        };
        let keys = SimulatedRoom::typing(seconds as f32 + 1.0, typing, 3);
        let own = SimulatedRoom::voice(voice_for as f32, 210.0, 1, SPEECH_RATE);
        let buddy = SimulatedRoom::voice(2.5, 120.0, 5, RATE);
        let slice = SPEECH_RATE as usize / 20;
        let piece = RATE as usize / 50;
        let started = Instant::now();
        let mut next_slice = 0;
        let mut seed = 99u32;
        let mut told = Vec::new();
        for k in 0..(seconds * 50.0) as usize {
            let t = k as f64 / 50.0;
            if let Some(wait) = (started + Duration::from_secs_f64(t + 0.02)).checked_duration_since(Instant::now()) {
                std::thread::sleep(wait);
            }
            // Its voice, until it is stopped: a line waiting from the start, played from 1.5 s.
            if voice.cuts() == 0 {
                voice.pretend_waiting(true);
                while t >= 1.5 && next_slice * slice < own.len() && 1.5 + next_slice as f64 * 0.05 < t + 0.2 {
                    let at = started + Duration::from_secs_f64(1.5 + next_slice as f64 * 0.05);
                    voice.pretend_played(at, &own[next_slice * slice..((next_slice + 1) * slice).min(own.len())]);
                    next_slice += 1;
                }
            } else {
                voice.pretend_waiting(false);
            }
            let mut bytes = Vec::with_capacity(piece * 2);
            for i in k * piece..(k + 1) * piece {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let mut s = keys[i] + ((seed >> 8) as f32 / (1 << 24) as f32 - 0.5) * 0.002;
                if let Some(from) = buddy_at.map(|w| (w * RATE as f64) as usize) {
                    s += i.checked_sub(from).and_then(|j| buddy.get(j)).map_or(0.0, |w| w * 0.9);
                }
                bytes.extend_from_slice(&((s * 32768.0).clamp(-32768.0, 32767.0) as i16).to_le_bytes());
            }
            writer.write_all(&bytes).unwrap();
            while let Ok(said) = said_rx.try_recv() {
                if matches!(said, Said::Interrupted) {
                    told.push(started.elapsed().as_secs_f64());
                }
                over += matches!(said, Said::Phrase { over: true, .. }) as usize;
            }
        }
        // The microphone closed: the ears hear what is still on its way to them, and stop.
        drop(writer);
        ears.join().unwrap();
        eprintln!("the ears were done {:.2} s after the microphone closed", started.elapsed().as_secs_f64() - seconds);
        while let Ok(said) = said_rx.try_recv() {
            if matches!(said, Said::Interrupted) {
                told.push(started.elapsed().as_secs_f64());
            }
            over += matches!(said, Said::Phrase { over: true, .. }) as usize;
        }
        drop(stopped);
        (told, voice.cuts(), over)
    }

    /// The ears as they run ([`cut`]), on a microphone fed in real time: the buddy begins a
    /// request, somebody else takes the microphone in the middle of it -- the room gives the ears
    /// nothing meanwhile -- and gives it back, and the buddy goes on. What was being heard is
    /// forgotten: the phrase that comes is what was said after only. Each phrase cut, in seconds;
    /// and whether the first came to nothing.
    fn heard_around_a_microphone_taken(taken: bool) -> (Vec<f32>, bool) {
        use std::io::Write;
        let voice = Voice::silent();
        let (reader, mut writer) = std::io::pipe().unwrap();
        let microphone = std::fs::File::from(std::os::fd::OwnedFd::from(reader));
        let (said_tx, said_rx) = channel();
        let conversation = Arc::new(Conversation::new());
        let stopped = Arc::new(AtomicBool::new(false));
        let ears = {
            let (voice, conversation, stopped) = (voice.clone(), conversation.clone(), stopped.clone());
            std::thread::spawn(move || cut(microphone, voice, conversation, stopped, said_tx, None))
        };
        let buddy = SimulatedRoom::voice(3.0, 120.0, 5, RATE);
        let mut seed = 5u32;
        let mut room: Vec<i16> = (0..RATE as usize * 6)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((seed >> 16) as i16) % 40
            })
            .collect();
        // A second of the room, the buddy from then for three seconds, then the room.
        for (i, s) in buddy.iter().enumerate() {
            room[RATE as usize + i] += (s * 0.8 * 32768.0) as i16;
        }
        let piece = RATE as usize / 50;
        let started = Instant::now();
        for (k, samples) in room.chunks(piece).enumerate() {
            let t = k as f64 / 50.0;
            // Taken at 2 s, for half a second in which the room gives nothing; then given back.
            if taken && k == 100 {
                std::thread::sleep(Duration::from_millis(100));
                conversation.microphone_taken();
                std::thread::sleep(Duration::from_millis(400));
                conversation.microphone_back();
            }
            if let Some(wait) = (started + Duration::from_secs_f64(t)).checked_duration_since(Instant::now()) {
                std::thread::sleep(wait);
            }
            writer.write_all(&samples.iter().flat_map(|s| s.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
        }
        drop(writer);
        ears.join().unwrap();
        let said: Vec<Said> = said_rx.try_iter().collect();
        let phrases = said.iter().filter_map(|s| if let Said::Phrase { samples, .. } = s { Some(samples.len() as f32 / RATE as f32) } else { None }).collect();
        let gone = said.iter().position(|s| matches!(s, Said::Gone)).is_some_and(|g| said.iter().position(|s| matches!(s, Said::Phrase { .. })).is_none_or(|p| g < p));
        (phrases, gone)
    }

    /// Its voice is the room's only while it is heard and a moment after: not while a sentence is
    /// being made, nor after a hush of a voice that said nothing.
    #[test]
    fn its_voice_is_the_rooms_only_while_it_is_heard() {
        let voice = Voice::to_nobody();
        std::thread::sleep(Duration::from_millis(400));
        assert!(!voice.audible());
        voice.hush_and_wait();
        assert!(!voice.audible(), "hushed while it said nothing");
        // A line waiting for its sound: busy, and nothing heard.
        voice.pretend_waiting(true);
        assert!(voice.busy() && !voice.audible());
        voice.pretend_waiting(false);
        // Its sound played: heard while it plays and a moment after, then not.
        voice.sound_of(1.0);
        let began = Instant::now();
        while !voice.speaking() && began.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(voice.speaking() && voice.audible());
        while voice.speaking() && began.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(voice.audible(), "its echo may still be in the room");
        std::thread::sleep(Duration::from_millis(400));
        assert!(!voice.audible());
    }

    /// The ears as they run, the buddy speaking while a sentence of its own is being made and
    /// nothing of it is heard yet: what they say is cut and written, as at any other time (it was
    /// let go: the ears were deaf for as long as the voice was busy). How many phrases were cut.
    fn heard_while_a_sentence_is_made() -> usize {
        use std::io::Write;
        let voice = Voice::silent();
        std::thread::sleep(Duration::from_millis(360));
        voice.pretend_waiting(true);
        let (reader, mut writer) = std::io::pipe().unwrap();
        let microphone = std::fs::File::from(std::os::fd::OwnedFd::from(reader));
        let (said_tx, said_rx) = channel();
        let conversation = Arc::new(Conversation::new());
        let stopped = Arc::new(AtomicBool::new(false));
        let ears = {
            let (voice, conversation, stopped) = (voice.clone(), conversation.clone(), stopped.clone());
            std::thread::spawn(move || cut(microphone, voice, conversation, stopped, said_tx, None))
        };
        let buddy = SimulatedRoom::voice(1.5, 120.0, 5, RATE);
        let mut seed = 5u32;
        let mut room: Vec<i16> = (0..RATE as usize * 4)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((seed >> 16) as i16) % 40
            })
            .collect();
        for (i, s) in buddy.iter().enumerate() {
            room[RATE as usize + i] += (s * 0.8 * 32768.0) as i16;
        }
        let started = Instant::now();
        for (k, samples) in room.chunks(RATE as usize / 50).enumerate() {
            if let Some(wait) = (started + Duration::from_secs_f64(k as f64 / 50.0)).checked_duration_since(Instant::now()) {
                std::thread::sleep(wait);
            }
            writer.write_all(&samples.iter().flat_map(|s| s.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
        }
        drop(writer);
        ears.join().unwrap();
        said_rx.try_iter().filter(|s| matches!(s, Said::Phrase { .. })).count()
    }

    #[test]
    fn the_buddy_is_heard_while_a_sentence_of_its_own_is_being_made() {
        assert_eq!(heard_while_a_sentence_is_made(), 1);
    }

    #[test]
    fn what_was_being_heard_when_the_microphone_was_taken_is_forgotten() {
        // Not taken: one phrase, three seconds and its ends.
        let (phrases, gone) = heard_around_a_microphone_taken(false);
        assert!(phrases.len() == 1 && phrases[0] > 3.0 && !gone, "{phrases:?}");
        // Taken in the middle: the first second of it comes to nothing; what is heard after is
        // its own phrase, two seconds and its ends.
        let (phrases, gone) = heard_around_a_microphone_taken(true);
        assert!(gone && phrases.len() == 1 && phrases[0] < 2.6, "{phrases:?}, the first forgotten: {gone}");
    }

    /// A phrase begun while the microphone was somebody else's, or as it came back, is not taken,
    /// whatever it says; one begun a moment after is.
    #[test]
    fn what_was_begun_before_the_microphone_was_back_is_let_go() {
        let (heard, told) = channel();
        let (written_tx, _written) = channel();
        let settings = VoiceSettings::of(&Default::default());
        let voice = Voice::silent();
        std::thread::sleep(Duration::from_millis(360));
        let conversation = Arc::new(Conversation::new());
        let mut judge = Judge {
            hemera: Hemera::new(""),
            terms: Arc::new(Mutex::new(spatiand_voice::glossary::Terms::open(&settings))),
            settings,
            name: Arc::new(Mutex::new("Spati".into())),
            voice,
            conversation: conversation.clone(),
            stopped: Default::default(),
            heard,
            wake: Box::new(|| {}),
            written_tx,
            hearing: false,
            writing: None,
            queue: VecDeque::new(),
            draft: None,
            drafted: None,
            written: Vec::new(),
            waiting: VecDeque::new(),
            unwritten: false,
            troubled: None,
        };
        let mut say = |began: Instant| {
            assert!(judge.judge(Ok(("Spati, what time is it?".to_string(), 0.9)), began, began + Duration::from_secs(2), 2.0, false));
            told.try_iter().filter(|h| !matches!(h, Heard::Ear(_))).collect::<Vec<_>>()
        };
        let before = Instant::now();
        assert!(matches!(say(before).as_slice(), [Heard::Asked { .. }]), "never taken: taken");
        conversation.microphone_taken();
        assert_eq!(say(Instant::now()), [Heard::LetGo], "while it is somebody else's");
        conversation.microphone_back();
        let back = Instant::now();
        assert_eq!(say(before), [Heard::LetGo], "begun before it was taken, judged after");
        assert_eq!(say(back + Duration::from_millis(300)), [Heard::LetGo], "begun as it came back");
        assert!(matches!(say(back + Duration::from_millis(800)).as_slice(), [Heard::Asked { .. }]), "begun after it was back");
        // Given back again and again (each change told once): the first time counts.
        conversation.microphone_back();
        assert!(matches!(say(back + Duration::from_millis(800)).as_slice(), [Heard::Asked { .. }]));
    }

    /// A judge as the ears' own, of a made-up pal "Spati", with nothing to write by.
    fn judge_of(conversation: &Arc<Conversation>, voice: Voice) -> (Judge, Receiver<Heard>) {
        let (heard, told) = channel();
        let (written_tx, _written) = channel();
        let settings = VoiceSettings::of(&Default::default());
        let judge = Judge {
            hemera: Hemera::new(""),
            terms: Arc::new(Mutex::new(spatiand_voice::glossary::Terms::open(&settings))),
            settings,
            name: Arc::new(Mutex::new("Spati".into())),
            voice,
            conversation: conversation.clone(),
            stopped: Default::default(),
            heard,
            wake: Box::new(|| {}),
            written_tx,
            hearing: false,
            writing: None,
            queue: VecDeque::new(),
            draft: None,
            drafted: None,
            written: Vec::new(),
            waiting: VecDeque::new(),
            unwritten: false,
            troubled: None,
        };
        (judge, told)
    }

    /// What the judge makes of these events, as the cutter and Whisper's helpers send them: what
    /// it tells the window, but what the ears are doing. (Its own helpers write nothing here: the
    /// test is Whisper.)
    fn judged(said: Vec<Said>) -> Vec<Heard> {
        let voice = Voice::silent();
        std::thread::sleep(Duration::from_millis(360));
        let conversation = Arc::new(Conversation::new());
        let (mut judge, told) = judge_of(&conversation, voice);
        let (tx, rx) = channel();
        for s in said.into_iter().chain([Said::Closed]) {
            tx.send(s).unwrap();
        }
        judge.run(rx);
        told.try_iter().filter(|h| !matches!(h, Heard::Ear(_))).collect()
    }

    fn phrase(job: u64, drafted: bool) -> Said {
        let now = Instant::now();
        Said::Phrase { job, drafted, samples: vec![0; RATE as usize * 2], began: now, ended: now, over: false }
    }

    fn written(job: u64, text: &str) -> Said {
        Said::Written { job, text: Ok((text.to_string(), 0.9)) }
    }

    fn asked(heard: &[Heard]) -> Vec<String> {
        heard.iter().filter_map(|h| if let Heard::Asked { text, .. } = h { Some(text.clone()) } else { None }).collect()
    }

    /// A phrase that ended is judged however what comes after it goes: a sound after it that comes
    /// to nothing, a phrase after it that ends before its text is back, a draft taken back. Each
    /// lost one before (the review of 2026-12-22).
    #[test]
    fn a_phrase_that_ended_is_judged_whatever_comes_after_it() {
        // A click after it, while it is being written.
        let heard = judged(vec![Said::Began, phrase(1, false), Said::Began, Said::Gone, written(1, "Spati, what time is it?")]);
        assert_eq!(asked(&heard), ["what time is it?"]);
        // Another ended before its text came; their texts back in the other order: both, in the
        // order they were said.
        let heard = judged(vec![Said::Began, phrase(1, false), Said::Began, phrase(2, false), written(2, "Spati, and tomorrow?"), written(1, "Spati, what time is it?")]);
        assert_eq!(asked(&heard), ["what time is it?", "and tomorrow?"]);
        // Drafted, the draft taken back as they went on, drafted again and ended so: the second
        // draft's text is the phrase's, the first's is nobody's.
        let draft = |job| Said::Draft { job, samples: vec![0; RATE as usize], began: Instant::now() };
        let heard = judged(vec![Said::Began, draft(1), Said::Resumed, draft(2), phrase(2, true), written(1, "Spati, what"), written(2, "Spati, what time is it?")]);
        assert_eq!(asked(&heard), ["what time is it?"]);
        // Ended as drafted while a phrase before it waits: both, in order.
        let heard = judged(vec![Said::Began, phrase(1, false), Said::Began, draft(2), phrase(2, true), written(2, "Spati, and tomorrow?"), written(1, "Spati, what time is it?")]);
        assert_eq!(asked(&heard), ["what time is it?", "and tomorrow?"]);
        // A sound that comes to nothing while drafted: its draft's text is let go.
        let heard = judged(vec![Said::Began, draft(1), Said::Gone, written(1, "Spati, what time is it?")]);
        assert!(asked(&heard).is_empty(), "{heard:?}");
    }

    /// Asked by name, and the answer still being thought of: a word to a colleague just after is
    /// not its follow-up -- it replaced the request (the review of 2026-12-22) -- but its name and
    /// a hush still are; once it is answered, follow-ups are as they were.
    #[test]
    fn talk_while_its_request_is_answered_is_not_a_follow_up_but_a_hush_is() {
        let voice = Voice::silent();
        std::thread::sleep(Duration::from_millis(360));
        let conversation = Arc::new(Conversation::new());
        let (mut judge, told) = judge_of(&conversation, voice);
        let mut say = |text: &str| {
            let now = Instant::now();
            assert!(judge.judge(Ok((text.to_string(), 0.9)), now, now, 2.0, false));
            told.try_iter().filter(|h| !matches!(h, Heard::Ear(_))).collect::<Vec<_>>()
        };
        assert!(matches!(say("Spati, what is the weather tomorrow?").as_slice(), [Heard::Asked { text, .. }] if text == "what is the weather tomorrow?"));
        conversation.set_answering(true);
        assert_eq!(say("yeah I will send it to you later"), [Heard::LetGo], "a word to a colleague");
        assert!(matches!(say("stop").as_slice(), [Heard::Asked { text, .. }] if text == "stop"), "a hush");
        assert!(matches!(say("Spati, and the day after?").as_slice(), [Heard::Asked { text, .. }] if text == "and the day after?"), "its name");
        // Answered: what is said next is a follow-up again.
        conversation.set_answering(false);
        assert!(matches!(say("and the day after?").as_slice(), [Heard::Asked { text, follow_up: true, .. }] if text == "and the day after?"));
    }

    #[test]
    fn a_typed_question_is_never_cut_by_the_keys() {
        // As loud as the owner's typing in the glasses on the Mac, and ten times louder.
        for typing in [0.01, 0.1] {
            let (told, cuts) = the_ears_hear(6.5, typing, None);
            assert!(told.is_empty() && cuts == 0, "typing {typing}: stopped, told at {told:?} s");
        }
    }

    /// Spoken over in a typed conversation: its voice goes on, and what is said is cut and written
    /// as said over it -- for the judge to stop it if it was its name ([`Judge::judge`]). (Its voice
    /// ends before the room does: on a machine as busy as a load of 30, what was left of it under
    /// the canceller was taken for the buddy going on, and the phrase was not over in time.)
    #[test]
    fn spoken_over_in_a_typed_conversation_it_goes_on_and_what_is_said_is_heard() {
        let (told, cuts, over) = the_ears_hear_in(false, 13.0, 9.5, 0.01, Some(6.0));
        assert!(told.is_empty() && cuts == 0, "it went on: told at {told:?}, {cuts} cuts");
        assert_eq!(over, 1, "what was said over it was cut, once");
    }

    /// Said over its voice in a typed conversation: with its name, or a hush with it, its voice
    /// stops and it is asked; else it goes on, and nothing is asked.
    #[test]
    fn said_over_its_voice_its_name_stops_it_and_other_talk_does_not() {
        let voice = Voice::silent();
        std::thread::sleep(Duration::from_millis(360));
        let conversation = Arc::new(Conversation::new());
        conversation.typed();
        let (mut judge, told) = judge_of(&conversation, voice);
        let mut over = |text: &str| {
            let now = Instant::now();
            assert!(judge.judge(Ok((text.to_string(), 0.9)), now, now, 2.0, true));
            told.try_iter().filter(|h| !matches!(h, Heard::Ear(_))).collect::<Vec<_>>()
        };
        assert_eq!(over("yeah, that is what I told him"), [Heard::LetGo]);
        assert!(matches!(over("Spati, stop talking").as_slice(), [Heard::Interrupted, Heard::Asked { text, .. }] if text == "stop talking"));
        assert!(matches!(over("Stop, Spati.").as_slice(), [Heard::Interrupted, Heard::Asked { text, .. }] if text == "Stop, Spati."));
        assert!(matches!(over("Hey Spati, what time is it?").as_slice(), [Heard::Interrupted, Heard::Asked { text, .. }] if text == "what time is it?"));
        assert_eq!(over("stop the music"), [Heard::LetGo], "no hush, no name");
    }

    #[test]
    fn the_buddy_speaking_over_its_voice_stops_it() {
        let (told, cuts) = the_ears_hear(7.5, 0.01, Some(6.0));
        eprintln!("told at {told:?} s, the buddy began at 6.0 s");
        assert_eq!(cuts, 1, "told at {told:?} s");
        assert!(told.len() == 1 && told[0] > 6.0 && told[0] < 6.9, "the buddy began at 6.0 s; told at {told:?} s");
    }

    /// **Told to be quiet while it says nothing, its ears go on hearing** (2026-12-23): a host
    /// hushes every other device when the buddy asks at one, and the phone let go the question it
    /// was hearing -- taken, for a third of a second, for its own voice.
    #[test]
    fn a_hush_while_it_says_nothing_loses_nothing_of_what_is_being_heard() {
        use std::io::Write;
        let voice = Voice::to_nobody();
        let (reader, mut writer) = std::io::pipe().unwrap();
        let microphone = std::fs::File::from(std::os::fd::OwnedFd::from(reader));
        let (said_tx, said_rx) = channel();
        let ears = {
            let voice = voice.clone();
            std::thread::spawn(move || cut(microphone, voice, Arc::new(Conversation::new()), Arc::new(AtomicBool::new(false)), said_tx, None))
        };
        // The buddy speaks from 0.5 s to 3 s, and it is hushed at 1.5 s.
        let buddy = SimulatedRoom::voice(2.5, 120.0, 5, RATE);
        let piece = RATE as usize / 50;
        let started = Instant::now();
        let mut seed = 99u32;
        for k in 0..5 * 50 {
            if let Some(wait) = (started + Duration::from_millis(k * 20 + 20)).checked_duration_since(Instant::now()) {
                std::thread::sleep(wait);
            }
            if k == 75 {
                voice.hush_and_wait();
            }
            let mut bytes = Vec::with_capacity(piece * 2);
            for i in k as usize * piece..(k as usize + 1) * piece {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = ((seed >> 8) as f32 / (1 << 24) as f32 - 0.5) * 0.002;
                let s = noise + i.checked_sub(RATE as usize / 2).and_then(|j| buddy.get(j)).map_or(0.0, |w| w * 0.9);
                bytes.extend_from_slice(&((s * 32768.0).clamp(-32768.0, 32767.0) as i16).to_le_bytes());
            }
            writer.write_all(&bytes).unwrap();
        }
        drop(writer);
        ears.join().unwrap();
        let (mut phrases, mut gone) = (Vec::new(), 0);
        for said in said_rx.try_iter() {
            match said {
                Said::Phrase { samples, .. } => phrases.push(samples.len() as f32 / RATE as f32),
                Said::Gone => gone += 1,
                _ => {}
            }
        }
        assert!(gone == 0 && phrases.len() == 1 && phrases[0] > 2.2, "let go {gone} times, heard {phrases:?} s of 2.5 s");
    }

    /// Nor does it open any time in which its name is not needed: the conversation goes by what
    /// was heard of its voice, and nothing was. (And a host's hush ends it: `Down::Hush`.)
    #[test]
    fn a_hush_while_it_says_nothing_opens_no_time_without_its_name() {
        let voice = Voice::to_nobody();
        let conversation = Conversation::new();
        conversation.named();
        let until = conversation.open_until(&voice);
        assert!(until.is_some());
        std::thread::sleep(Duration::from_millis(50));
        voice.hush_and_wait();
        assert_eq!(conversation.open_until(&voice), until);
    }

    /// What may be taken is put right against the buddy's terms -- by rule, or with the small
    /// model asked about a word Whisper was unsure of -- and the room's talk to anyone else is
    /// not, judged on what Whisper wrote.
    #[test]
    fn only_what_may_be_taken_is_put_right() {
        use spatipal_core::brain::testing::{stand_in_replies, Reply};
        use std::sync::atomic::AtomicUsize;
        let written = Arc::new(AtomicUsize::new(0));
        let counted = written.clone();
        let (server, asked) = stand_in_replies(move |body| {
            if body.contains("name=\"file\"") {
                // Whisper, unsure of one word: a name it could not spell. The first time said
                // to someone else, the next time to it.
                let named = counted.fetch_add(1, Ordering::SeqCst) % 2 == 1;
                let mut words = vec![(" please", 0.95), (" open", 0.95), (" Spazzimesh.", 0.3)];
                if named {
                    words.insert(0, (" Spati,", 0.9));
                }
                let text: String = words.iter().map(|(w, _)| *w).collect();
                Reply::Whole(0, serde_json::json!({"text": text, "segments": [{"words": words.iter().map(|(w, p)| serde_json::json!({"word": w, "probability": p})).collect::<Vec<_>>()}]}))
            } else if body.contains("speech recogniser") {
                Reply::Whole(0, serde_json::json!({"choices": [{"message": {"content": "Spazzimesh = SpatiMesh"}}]}))
            } else {
                Reply::Whole(0, serde_json::json!({"data": []}))
            }
        });
        let settings = VoiceSettings { hemera: server.clone(), ..VoiceSettings::of(&Default::default()) };
        let hemera = Hemera::new(&server);
        let terms = Mutex::new(spatiand_voice::glossary::Terms::open(&settings));
        let voice = Voice::silent();
        std::thread::sleep(Duration::from_millis(360));
        let conversation = Conversation::new();
        let samples = vec![0i16; RATE as usize];
        let cleanups = || asked.lock().unwrap().iter().filter(|h| h.body.contains("speech recogniser")).count();
        let began = Instant::now();
        let room = write(&hemera, &settings, &terms, "Spati", &samples, |text| may_be_taken(text, "Spati", &conversation, &voice, began)).unwrap();
        assert_eq!((room.0.as_str(), cleanups()), ("please open Spazzimesh.", 0), "the room's talk: not put right, nobody asked");
        let to_it = write(&hemera, &settings, &terms, "Spati", &samples, |text| may_be_taken(text, "Spati", &conversation, &voice, began)).unwrap();
        assert_eq!(to_it.0, "Spati, please open SpatiMesh.", "said to it: put right");
        // Without its name, in a conversation: put right too.
        conversation.named();
        let followed = write(&hemera, &settings, &terms, "Spati", &samples, |text| may_be_taken(text, "Spati", &conversation, &voice, Instant::now())).unwrap();
        assert_eq!(followed.0, "please open SpatiMesh.");
    }

    /// A conversation of voices ends when its time is up with nothing going on; something it
    /// says by itself keeps one that goes on, and begins none.
    #[test]
    fn a_conversation_of_voices_lapses_and_what_it_says_by_itself_ends_none_and_begins_none() {
        let voice = Voice::silent();
        std::thread::sleep(Duration::from_millis(360));
        let c = Conversation::new();
        c.named();
        let later = Instant::now() + FOLLOW_UP + Duration::from_secs(1);
        // Its time not up, or something going on: not over.
        c.lapse(&voice, true, Instant::now());
        c.lapse(&voice, false, later);
        c.set_answering(true);
        c.lapse(&voice, true, later);
        c.set_answering(false);
        assert!(c.by_voice());
        // A reminder said while it goes on: it goes on (`typed` ended it).
        c.announced(&voice);
        assert!(c.by_voice() && c.open_until(&voice).is_some_and(|until| Instant::now() < until));
        // Its time up, nothing going on: over.
        let later = Instant::now() + FOLLOW_UP + Duration::from_secs(1);
        c.lapse(&voice, true, later);
        assert!(!c.by_voice() && c.open_until(&voice).is_none());
        // Said by itself now: it begins none.
        c.announced(&voice);
        assert!(!c.by_voice() && c.open_until(&voice).is_none());
        // Its name: a conversation again.
        c.named();
        assert!(c.by_voice());
    }

    #[test]
    fn a_follow_up_counts_from_when_it_began() {
        let voice = Voice::silent();
        // A voice just made counts as only just quiet for a third of a second.
        std::thread::sleep(Duration::from_millis(360));
        let c = Conversation::new();
        assert!(c.open_until(&voice).is_none());
        c.named();
        let until = c.open_until(&voice).unwrap();
        // Begun just inside the window: in the conversation, however long Whisper then takes.
        assert!(Instant::now() + FOLLOW_UP - Duration::from_millis(100) <= until);
        assert!(Instant::now() + FOLLOW_UP + Duration::from_millis(100) > until);
        assert!(c.open(&voice));
    }

    /// Hemera out of reach: the buddy is told at the first phrase lost, whatever it was about, and
    /// not at every one; and again after something was written down.
    #[test]
    fn a_phrase_that_cannot_be_written_down_is_told_of_once_until_one_is() {
        let (heard, told) = channel();
        let (written_tx, _written) = channel();
        let settings = VoiceSettings::of(&Default::default());
        let voice = Voice::silent();
        std::thread::sleep(Duration::from_millis(360));
        let mut judge = Judge {
            hemera: Hemera::new(""),
            terms: Arc::new(Mutex::new(spatiand_voice::glossary::Terms::open(&settings))),
            settings,
            name: Arc::new(Mutex::new("Spati".into())),
            voice,
            conversation: Arc::new(Conversation::new()),
            stopped: Default::default(),
            heard,
            wake: Box::new(|| {}),
            written_tx,
            hearing: false,
            writing: None,
            queue: VecDeque::new(),
            draft: None,
            drafted: None,
            written: Vec::new(),
            waiting: VecDeque::new(),
            unwritten: false,
            troubled: None,
        };
        let mut say = |text: Result<&str, &str>| {
            let now = Instant::now();
            assert!(judge.judge(text.map(|t| (t.to_string(), 0.9)).map_err(str::to_string), now, now, 2.0, false));
            told.try_iter().filter(|h| !matches!(h, Heard::Ear(_) | Heard::LetGo)).collect::<Vec<_>>()
        };
        let lost = || Heard::Unwritten(Some("hemera could not be reached".into()));
        assert_eq!(say(Err("hemera could not be reached")), [lost()], "its name may have been in it");
        assert!(say(Err("hemera could not be reached")).is_empty(), "told already");
        let again = say(Ok("Spati, what time is it?"));
        assert!(matches!(again.as_slice(), [Heard::Unwritten(None), Heard::Asked { text, .. }] if text == "what time is it?"), "{again:?}");
        // In the conversation now, and lost: told, and for the minute after not again.
        assert_eq!(say(Err("hemera could not be reached")), [lost()]);
        assert!(say(Err("hemera could not be reached")).is_empty());
        assert_eq!(say(Ok("so what did the vet say about the cat")).first(), Some(&Heard::Unwritten(None)));
        assert!(say(Ok("nothing much")).iter().all(|h| !matches!(h, Heard::Unwritten(_))), "written all along");
    }

    #[test]
    fn muted_one_follow_up_is_taken_without_the_name_and_the_next_needs_it() {
        let voice = Voice::silent();
        // A voice just made counts as only just quiet for a third of a second.
        std::thread::sleep(Duration::from_millis(360));
        let c = Conversation::new();
        c.set_muted(true);
        assert!(c.open_until(&voice).is_none(), "nothing said yet");
        // Called by its name: what is said next needs none.
        c.named();
        assert!(c.open_until(&voice).is_some_and(|until| Instant::now() < until) && c.open(&voice));
        // That was the one: talk in the room after its written answer is not taken, though the
        // answer finishing touches the conversation again.
        c.followed_up();
        c.touch();
        assert!(c.open_until(&voice).is_none() && !c.open(&voice));
        assert_eq!(taken("so what did the vet say", "Pixel", c.open_until(&voice).is_some(), c.hears_all()), None);
        // Something typed opens no time for talk: said aloud after it, the name is needed.
        c.typed();
        c.touch();
        assert!(c.open_until(&voice).is_none() && !c.open(&voice));
        assert_eq!(taken("so what did the vet say", "Pixel", c.open_until(&voice).is_some(), c.hears_all()), None);
        // Its name, and there is one more.
        let (heard, by_name) = taken("Pixel, and tomorrow?", "Pixel", false, false).unwrap();
        assert!(by_name && matches!(heard, Heard::Asked { ref text, .. } if text == "and tomorrow?"));
        c.named();
        assert!(c.open(&voice));
        // Speaking its answers, follow-ups go on as they did: each opens the time for the next.
        c.set_muted(false);
        c.followed_up();
        c.followed_up();
        assert!(c.open(&voice));
        // Muted while one had been taken already: the name is needed from then.
        c.set_muted(true);
        assert!(!c.open(&voice));
    }

    #[test]
    fn with_the_microphone_on_everything_said_is_heard_and_off_only_its_name() {
        let voice = Voice::silent();
        // A voice just made counts as only just quiet for a third of a second.
        std::thread::sleep(Duration::from_millis(360));
        let c = Conversation::new();
        // Off, out of a conversation: only what begins with its name.
        assert_eq!(taken("turn the music down", "Pixel", false, c.hears_all()), None);
        assert!(!c.open(&voice));
        // On: anything, and it is not said to have been by its name.
        c.hear_all(true);
        let (heard, by_name) = taken("turn the music down", "Pixel", false, c.hears_all()).unwrap();
        assert!(!by_name && matches!(heard, Heard::Asked { ref text, .. } if text == "turn the music down"));
        assert!(c.open(&voice), "the figure shows that no name is needed");
        // Muted too, and after a follow-up: still everything, the button being on.
        c.set_muted(true);
        c.named();
        c.followed_up();
        assert!(c.open_until(&voice).is_none());
        assert!(taken("and louder again", "Pixel", false, c.hears_all()).is_some());
        // Its name alone is still a call, and with its name the rest is what is asked.
        assert_eq!(taken("Pixel?", "Pixel", false, true), Some((Heard::Called, true)));
        // Off again: the name.
        c.hear_all(false);
        assert_eq!(taken("and louder again", "Pixel", c.open_until(&voice).is_some(), c.hears_all()), None);
    }

    /// **Called by its name while it thinks, what is said next is for it** (2026-12-27): it answers
    /// "Yes?", and the request that followed was let go as talk while it is being answered.
    #[test]
    fn called_by_its_name_while_it_thinks_what_is_said_next_needs_no_name() {
        let voice = Voice::silent();
        std::thread::sleep(Duration::from_millis(360));
        let conversation = Arc::new(Conversation::new());
        let (mut judge, told) = judge_of(&conversation, voice);
        let mut say = |text: &str| {
            let now = Instant::now();
            assert!(judge.judge(Ok((text.to_string(), 0.9)), now, now, 2.0, false));
            told.try_iter().filter(|h| !matches!(h, Heard::Ear(_))).collect::<Vec<_>>()
        };
        assert!(matches!(say("Spati, write me a long story").as_slice(), [Heard::Asked { .. }]));
        conversation.set_answering(true);
        assert_eq!(say("yeah I will send it to you later"), [Heard::LetGo], "a word to a colleague");
        assert_eq!(say("Spati?"), [Heard::Called]);
        conversation.set_answering(true);
        assert!(matches!(say("never mind the story, open the browser").as_slice(), [Heard::Asked { text, .. }] if text == "never mind the story, open the browser"), "said to it, called by its name");
        // That was what it was called for: talk after it is not for it, while that is answered.
        conversation.set_answering(true);
        assert_eq!(say("yeah I will send it to you later"), [Heard::LetGo], "a word to a colleague, after");
        // Nor after its name with a request, which is what it answers then.
        assert!(matches!(say("Spati, and the window too").as_slice(), [Heard::Asked { .. }]));
        assert_eq!(say("yeah I will send it to you later"), [Heard::LetGo]);
    }

    /// **A yes or a no said while it still asks, in a conversation that was typed, is the answer**
    /// (2026-12-27): said over its voice without its name first, "Yes." and "No, Spati." were let
    /// go, and what waited for one went on waiting. What answers nothing goes on being let go.
    #[test]
    fn a_yes_said_over_its_asking_in_a_typed_conversation_is_heard() {
        let voice = Voice::silent();
        let conversation = Arc::new(Conversation::new());
        conversation.typed();
        let (mut judge, told) = judge_of(&conversation, voice.clone());
        let asked = Instant::now();
        // Its question said, three seconds of it, and the buddy's answer over it.
        voice.pretend_played(asked, &vec![0.0; spatiand_voice::speech::SPEECH_RATE as usize * 3]);
        conversation.set_awaiting(Some(asked), true, None);
        let mut over = |text: &str| {
            let now = Instant::now();
            assert!(judge.judge(Ok((text.to_string(), 0.9)), now, now, 1.0, true));
            told.try_iter().filter(|h| !matches!(h, Heard::Ear(_))).collect::<Vec<_>>()
        };
        for text in ["Yes.", "ya, boleh"] {
            assert!(matches!(over(text).as_slice(), [Heard::Reply { text: said, over: true, .. }] if said == text), "{text}");
        }
        assert!(matches!(over("No, Spati.").as_slice(), [Heard::Interrupted, Heard::Asked { text, .. }] if text == "No"));
        assert!(matches!(over("Ya, Spati.").as_slice(), [Heard::Interrupted, Heard::Asked { text, .. }] if text == "Ya"));
        assert_eq!(over("yeah, that is what I told him when he came"), [Heard::LetGo]);
        // Nothing asked: as before.
        conversation.set_awaiting(None, false, None);
        assert_eq!(over("Yes."), [Heard::LetGo]);
        assert_eq!(over("No, Spati."), [Heard::LetGo]);
        // (The window asks again for a few words that are all its own: an echo is no answer.)
        assert!(all_said("Music.", "A film, or Music?") && !all_said("Yes.", "Shall I close it?"));
    }

    /// **The microphone's button pressed off, its name is needed** (2026-12-27): with its name said
    /// some time while it was on, the eight seconds after went on being the conversation's, and a
    /// word to a colleague just after the press was asked of it.
    #[test]
    fn the_button_pressed_off_ends_the_conversation() {
        let voice = Voice::silent();
        std::thread::sleep(Duration::from_millis(360));
        let c = Conversation::new();
        c.hear_all(true);
        c.named();
        c.touch();
        c.hear_all(false);
        assert_eq!(taken("yeah I will send it to you later", "Spati", c.open_until(&voice).is_some(), c.hears_all()), None);
        assert!(!c.by_voice() && !c.open(&voice));
        // Off as it was -- the settings read again --, a conversation goes on.
        c.named();
        c.hear_all(false);
        assert!(c.by_voice() && c.open(&voice));
    }

    /// **The microphone's button pressed on hears what is said from then** (2026-12-27): talk begun,
    /// or over and still being written down, before the press was asked of it as if said to it.
    #[test]
    fn the_button_pressed_on_hears_what_is_said_from_then() {
        let voice = Voice::silent();
        std::thread::sleep(Duration::from_millis(360));
        let conversation = Arc::new(Conversation::new());
        let (mut judge, told) = judge_of(&conversation, voice);
        let mut say = |text: &str, began: Instant| {
            assert!(judge.judge(Ok((text.to_string(), 0.9)), began, began + Duration::from_secs(1), 1.0, false));
            told.try_iter().filter(|h| !matches!(h, Heard::Ear(_))).collect::<Vec<_>>()
        };
        let before = Instant::now();
        std::thread::sleep(Duration::from_millis(700));
        conversation.hear_all(true);
        assert_eq!(say("so what did the vet say", before), [Heard::LetGo], "said to a friend, before the press");
        assert!(matches!(say("Spati, what time is it?", before).as_slice(), [Heard::Asked { .. }]), "its name, whenever");
        // Begun as the button was pressed, which is on as it is let go: for it.
        assert!(matches!(say("what time is it?", Instant::now() - Duration::from_millis(200)).as_slice(), [Heard::Asked { .. }]));
        assert!(matches!(say("what time is it?", Instant::now()).as_slice(), [Heard::Asked { .. }]));
        // On as it was: from when it was.
        let since = Instant::now();
        std::thread::sleep(Duration::from_millis(700));
        conversation.hear_all(true);
        assert!(matches!(say("and tomorrow?", since).as_slice(), [Heard::Asked { .. }]));
    }

    /// **The buddy's own first words are not taken for the end of its sentence** (2026-12-27): any
    /// two words it had said one after another in the last half minute were taken off the start of
    /// what was said over it, and "I don't want that one" went as "want that one".
    #[test]
    fn two_common_words_at_the_start_are_the_buddys() {
        assert_eq!(not_its_own("I don't want that one", "I don't know if it is open. Shall I look?").as_deref(), Some("I don't want that one"));
        assert_eq!(not_its_own("Can you open the browser?", "I could, or can you do it?").as_deref(), Some("Can you open the browser?"));
        // The end of its sentence, as Whisper ends one, or three words of it and more: its own.
        assert_eq!(not_its_own("in spring. What is the capital of France?", "Paris is lovely in spring.").as_deref(), Some("What is the capital of France?"));
        assert_eq!(not_its_own("is lovely in spring what is the capital of France?", "Paris is lovely in spring.").as_deref(), Some("what is the capital of France?"));
    }

    /// What the speech engine writes of recordings, cut as the ears cut a microphone, given the
    /// ears' own prompt. A WAV is the microphone as `SPATIAND_LISTEN_WAV` makes it
    /// (`spatiand::listen`): put to 16 kHz the same way, after the same moment of a quiet room.
    /// One request at a time; the clean-up model is not asked. `SPATIPAL_TEST_LIST` names a file
    /// of lines `kind<TAB>label<TAB>path`; each phrase cut from them comes out as a line
    /// `kind<TAB>label#n<TAB>seconds<TAB>sure<TAB>text` in `SPATIPAL_TEST_WRITTEN`, for
    /// [`the_ears_judge_writings`] -- the same writings judged again as the rule changes, the engine
    /// not asked again. `SPATIPAL_TEST_LEAD=<ms>`: each phrase also written with that much more of
    /// what came before it, to see whether a name's first sound was cut off (`label#n+lead`).
    /// `SPATIPAL_TEST_PROMPT=none`: no prompt, as a plain request to the engine has. Needs
    /// hemera, so it is ignored by default:
    /// `HEMERA=<address> SPATIPAL_TEST_LIST=<list> SPATIPAL_TEST_WRITTEN=<out> cargo test -p spatipal the_speech_engine -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn the_speech_engine_on_recordings_as_the_ears_hear_them() {
        use std::io::Write;
        let address = std::env::var("HEMERA").expect("HEMERA=<address>: never the saved settings'");
        let list = std::fs::read_to_string(std::env::var("SPATIPAL_TEST_LIST").expect("SPATIPAL_TEST_LIST=<file>")).unwrap();
        let mut written = std::fs::File::create(std::env::var("SPATIPAL_TEST_WRITTEN").expect("SPATIPAL_TEST_WRITTEN=<file>")).unwrap();
        let lead_ms: usize = std::env::var("SPATIPAL_TEST_LEAD").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
        let name = std::env::var("SPATIPAL_TEST_NAME").unwrap_or_else(|_| "Spati".into());
        let mut settings = VoiceSettings::default();
        settings.hemera = address;
        let hemera = Hemera::new(&settings.hemera);
        let mut terms = spatiand_voice::glossary::Terms::open(&settings);
        let chosen = terms.choose(&settings, &spatiand_voice::Description::default(), &[]);
        let prompt = if std::env::var("SPATIPAL_TEST_PROMPT").is_ok_and(|p| p == "none") { String::new() } else { prompt(&name, &settings, &chosen.names) };
        println!("prompt: {prompt}");
        let rate = RATE as usize;
        let quiet = |n: usize, seed: &mut u32| -> Vec<i16> {
            (0..n)
                .map(|_| {
                    *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    ((*seed >> 16) as i16) % 40
                })
                .collect()
        };
        for line in list.lines().filter(|l| !l.trim().is_empty()) {
            let [kind, label, path] = line.splitn(3, '\t').collect::<Vec<_>>()[..] else { panic!("kind, label and path: {line:?}") };
            let bytes = std::fs::read(path).expect(path);
            let (pcm, from) = spatiand_voice::hemera::read_wav(&bytes).expect("a 16-bit WAV");
            let n = (pcm.len() as u64 * RATE as u64 / from.max(1) as u64) as usize;
            let mut seed = 1u32;
            let mut stream = quiet(rate * 8 / 10, &mut seed);
            stream.extend((0..n).map(|i| {
                let x = i as f64 * from as f64 / RATE as f64;
                let (a, f) = (x.floor() as usize, x.fract());
                let s0 = pcm[a.min(pcm.len() - 1)] as f64;
                let s1 = pcm[(a + 1).min(pcm.len() - 1)] as f64;
                (s0 + (s1 - s0) * f) as i16
            }));
            stream.extend(quiet(rate * 3, &mut seed));
            let mut phrases = Phrases::new(RATE, PAUSE_MS);
            let mut cut = Vec::new();
            for piece in stream.chunks(rate / 100) {
                cut.extend(phrases.listen(piece).into_iter().filter_map(|c| if let Cut::Phrase(s) = c { Some(s) } else { None }));
            }
            if cut.is_empty() {
                println!("{kind}\t{label}: no phrase heard");
                writeln!(written, "{kind}\t{label}#-\t0\t0\t").unwrap();
            }
            for (i, samples) in cut.iter().enumerate() {
                // Where it was cut from: its samples are the stream's, as they were.
                let at = (0..=stream.len() - samples.len()).find(|&k| stream[k] == samples[0] && stream[k..k + samples.len()] == samples[..]).unwrap();
                let seconds = samples.len() as f32 / RATE as f32;
                let from = at.saturating_sub(rate * lead_ms / 1000);
                let mut ways = vec![(format!("{label}#{i}"), &samples[..])];
                if lead_ms > 0 {
                    ways.push((format!("{label}#{i}+lead"), &stream[from..at + samples.len()]));
                }
                for (which, part) in ways {
                    let heard = hemera.transcribe_words(&settings.transcription_model, part, RATE, settings.whisper_language(), &prompt);
                    let (text, sure) = heard.map(|h| (h.text, h.sure)).unwrap_or_else(|why| (format!("<{why}>"), 0.0));
                    let text = text.replace(['\t', '\n'], " ");
                    println!("{kind}\t{which}\t{:.2}s in\t{seconds:.1} s\tsure {sure:.2}\t{text:?}", (at as f32 / RATE as f32) - 0.8);
                    writeln!(written, "{kind}\t{which}\t{seconds:.2}\t{sure:.3}\t{text}").unwrap();
                }
            }
        }
    }

    /// Writings of the speech engine (lines `kind<TAB>label<TAB>seconds<TAB>sure<TAB>text`, as
    /// [`the_speech_engine_on_recordings_as_the_ears_hear_them`] writes them) judged as the ears
    /// judge a phrase heard with no conversation open: let go as no words, called, asked, or not
    /// for it; and how many of each kind were taken. `SPATIPAL_TEST_NAME`, else Spati. Asks
    /// nothing of anyone; ignored by default, as it needs the file:
    /// `SPATIPAL_TEST_WRITINGS=<file> cargo test -p spatipal the_ears_judge -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn the_ears_judge_writings() {
        let writings = std::fs::read_to_string(std::env::var("SPATIPAL_TEST_WRITINGS").expect("SPATIPAL_TEST_WRITINGS=<file>")).unwrap();
        let name = std::env::var("SPATIPAL_TEST_NAME").unwrap_or_else(|_| "Spati".into());
        let mut counts: std::collections::BTreeMap<String, (usize, usize)> = Default::default();
        for line in writings.lines().filter(|l| !l.trim().is_empty()) {
            let parts: Vec<&str> = line.splitn(5, '\t').collect();
            let [kind, label, seconds, sure, text] = parts[..] else { panic!("five fields: {line:?}") };
            let (seconds, sure): (f32, f32) = (seconds.parse().unwrap(), sure.parse().unwrap());
            let judged = match made_up(text, seconds, sure, false) {
                Some(why) => Err(format!("let go: {why}")),
                None => match heard_as(text, &name, false, false, false, false) {
                    Some((Heard::Called, _)) => Ok("CALLED".to_string()),
                    Some((Heard::Asked { text, .. }, _)) => Ok(format!("ASKED {text:?}")),
                    Some((other, _)) => Ok(format!("{other:?}")),
                    None => Err("not for it".to_string()),
                },
            };
            let count = counts.entry(kind.to_string()).or_default();
            count.0 += 1;
            count.1 += judged.is_ok() as usize;
            println!("{kind}\t{label}\t{text:?} -> {}", judged.unwrap_or_else(|e| e));
        }
        for (kind, (all, taken)) in counts {
            println!("TAKEN {kind}: {taken} of {all}");
        }
    }
}
