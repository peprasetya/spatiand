//! SpatiPal's voice: sentences said through hemera's speech model, played into the room under the
//! name the room places at its figure (`spatipal-voice`), and a soft tone while the larger model
//! thinks.
//!
//! Two threads. One asks hemera for each sentence as it comes, so the next is being made while
//! this one is heard; the other plays at the pace sound is heard, because the room drops what is
//! handed it more than a third of a second ahead -- and hemera makes speech two and a half times
//! faster than it is spoken. The second also keeps the time the last sound will have been heard
//! by, for the ears: what is heard while it speaks is its own voice, not the buddy's.
//!
//! **One voice.** A voice described in words is made into a recorded voice once and every
//! sentence is said in that (`spatiand_voice::speech::made_voice`): given the description with
//! each sentence, the speech model made up a new voice for every one, and a long answer changed
//! voice from sentence to sentence (the owner, 2026-11-15). Each sentence's voice is in the log.
//!
//! **What it says is kept** ([`Played`]), sample by sample with when it is heard, so that the
//! ears can take it back out of the microphone and hear the buddy over it (`crate::ears`) --
//! what the room really played: not the soft tone while the larger model thinks, nor what a cut
//! dropped. [`Voice::interrupt`] stops it mid-word: what is waiting, what is being made, and what
//! the room has not yet played.
//!
//! **The voice shares its GPU with the models.** Alone it makes speech 2.5 times faster than it is
//! spoken; while the small model writes, 0.7 times; while the larger one does, 0.6 (measured
//! 2026-10-30), and played as it came it stuttered. So a sentence is not begun until the model is
//! done writing, if that is a moment away -- most answers are a sentence or two -- and it is not
//! played until enough has been made that the rest will arrive before it is needed.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use spatiand_voice::echo::Played;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use spatiand_voice::hemera::Cancel;
use spatiand_voice::speech::{self, Voice as Spoken, SPEECH_RATE};
use spatiand_voice::Hemera;

/// The name its sound is handed to the room under: the room places it at the figure.
pub const SOUND_KEY: &str = "spatipal-voice";

enum Line {
    /// What to say, and how many interruptions there had been when it was asked for: one since,
    /// and it is not said. (A hush needs no line of its own: what waits is dropped by this
    /// number as it comes up, and what was asked after the hush is said.)
    Say(String, u64),
}

/// To the player, each marked with the interruptions there had been when it was made: sound of
/// an older number than the last cut is not played.
enum Sound {
    /// A sentence begins, about this many seconds long.
    Begin(f32, u64),
    Pcm(Vec<i16>, u64),
    /// All of it has come.
    End(u64),
    /// Stop at once: what the room has not yet played is not played, nor anything made before
    /// this cut (its number) that is still on its way. Sent by [`Voice::hush`] itself, so that
    /// it is heard at once, whatever the sentences' thread is waiting on.
    Cut(u64),
    /// Look again: the thinking tone was switched on. The player waits for what is sent to it
    /// when it has nothing to play, rather than waking every 10 ms for the life of the process.
    Wake,
}

/// How long after a described voice could not be made it is tried again.
const MAKE_AGAIN: Duration = Duration::from_secs(60);
/// How long a sentence waits for a model that is writing to be done.
const WAIT_FOR_MODEL: Duration = Duration::from_millis(600);
/// At least this much is made before it is played, seconds.
const LEAST_AHEAD: f32 = 0.25;
/// And at most this much, whatever it looks like: the buddy is waiting.
const MOST_AHEAD: f32 = 4.0;
/// How long a slice is handed to the room at a time, in samples: it drops what is more than a
/// third of a second ahead, and speech comes in pieces of up to two thirds.
const SLICE: usize = SPEECH_RATE as usize / 20;
/// What the room's output already has when it is told to drop the rest: still heard.
const HEARD_ANYWAY: Duration = Duration::from_millis(30);
/// **The most sound made ahead of what the room has been handed**, in seconds: no sentence is
/// begun while there is more ([`wait_for_room`]). Thirty seconds is far more than a sentence takes
/// to come (some 2 s for 5 s of speech beside a writing model), and 1.4 MB.
const MOST_MADE: f32 = 30.0;
/// **How long hemera may say nothing of a sentence** before its failing is hemera not answering,
/// and what waits behind it is let go: a sentence it refuses fails at once.
const STALLED: Duration = Duration::from_secs(10);

/// The voice, to be told what to say. Cheap to clone.
#[derive(Clone)]
pub struct Voice {
    lines: Sender<Line>,
    sounds: Sender<Sound>,
    shared: Arc<Shared>,
}

struct Shared {
    /// When the last sound handed over will have been heard, in ms since `epoch`.
    quiet_at: AtomicU64,
    epoch: Instant,
    thinking: AtomicBool,
    spoken: AtomicBool,
    /// Sentences asked for and not yet heard.
    waiting: AtomicU64,
    voice: Mutex<Spoken>,
    hemera: Mutex<Hemera>,
    /// When the buddy stopped speaking, until the first sound of the answer: for the log.
    mark: Mutex<Option<Instant>>,
    /// A model is writing, on the GPU the voice needs.
    generating: AtomicBool,
    /// Counted up by each interruption: a sentence being made when it changes stops.
    cuts: AtomicU64,
    /// What was handed to the room, and when it is heard.
    played: Arc<Mutex<Played>>,
    /// The voice a description was made into, for the description and model it was made from.
    made: Mutex<Option<(String, String, String)>>,
    /// The model and description a voice could not be made from, and when that was tried: not
    /// tried again for [`MAKE_AGAIN`], or until the voice is chosen again.
    unmade: Mutex<Option<(String, String, Instant)>>,
    /// What it said, or was about to, the last half minute: the ears check what they heard over
    /// it against this, in case it was its own voice after all.
    said: Mutex<std::collections::VecDeque<(Instant, String)>>,
    /// A described voice is being made (`make`), on a voice thread of its own: one maker at a
    /// time, and neither the window's thread nor a sentence waiting for it -- which a hush lets go
    /// of -- waits on hemera.
    making: Mutex<bool>,
    /// Told when a making ends, and on a hush: a sentence waiting for its voice looks again.
    made_turn: Condvar,
    /// The sentence being made now, to be called off by a hush ([`Voice::hush`]).
    saying: Mutex<Option<Cancel>>,
    /// The last sentence could not be made into sound; and why, until that is told
    /// ([`Voice::unsaid`]).
    unsaid: Mutex<(bool, Option<String>)>,
    /// What wakes the window's thread when the voice starts or stops being heard, or has nothing
    /// more waiting to be said: its Stop and its figure's state follow that, and nothing else
    /// would wake it then.
    wake: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    /// **Sound made and not yet handed to the room**, in samples -- on its way to the player, or
    /// waiting there: counted up as it is made, down as it is handed over or dropped.
    unheard: AtomicU64,
    /// The most of it before a sentence waits to be begun ([`MOST_MADE`]; less in a test).
    most_made: AtomicU64,
    /// Held while the making waits for room ([`wait_for_room`]); told when there is, and by a hush.
    room: Mutex<()>,
    room_made: Condvar,
    /// How long hemera may say nothing of a sentence ([`STALLED`]; less in a test).
    stalled: Mutex<Duration>,
}

impl Shared {
    fn wake(&self) {
        let wake = self.wake.lock().unwrap().clone();
        if let Some(wake) = wake {
            wake();
        }
    }

    /// One sentence less waiting to be said: the window is woken when it was the last.
    fn said_one(&self) {
        if self.waiting.fetch_sub(1, Ordering::Relaxed) == 1 {
            self.wake();
        }
    }

    /// `samples` made are no longer waiting to be handed over -- handed to the room, or dropped:
    /// the making is told when that leaves room for the next sentence.
    fn handed(&self, samples: usize) {
        let most = self.most_made.load(Ordering::Relaxed);
        let before = self.unheard.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| Some(n.saturating_sub(samples as u64))).unwrap_or(0);
        if before > most && before.saturating_sub(samples as u64) <= most {
            let _room = self.room.lock().unwrap();
            self.room_made.notify_all();
        }
    }
}

/// The samples of `seconds` of speech.
fn samples_of(seconds: f32) -> u64 {
    (seconds * SPEECH_RATE as f32) as u64
}

impl Voice {
    pub fn start(hemera: Hemera, voice: Spoken, spoken: bool) -> Voice {
        let (lines, said) = channel::<Line>();
        let (sounds, heard) = channel::<Sound>();
        let epoch = Instant::now();
        let shared = Arc::new(Shared {
            quiet_at: AtomicU64::new(0),
            epoch,
            thinking: AtomicBool::new(false),
            spoken: AtomicBool::new(spoken),
            waiting: AtomicU64::new(0),
            voice: Mutex::new(voice),
            hemera: Mutex::new(hemera),
            mark: Mutex::new(None),
            generating: AtomicBool::new(false),
            cuts: AtomicU64::new(0),
            played: Arc::new(Mutex::new(Played::new(epoch))),
            made: Mutex::new(None),
            unmade: Mutex::new(None),
            said: Mutex::new(std::collections::VecDeque::new()),
            making: Mutex::new(false),
            made_turn: Condvar::new(),
            saying: Mutex::new(None),
            unsaid: Mutex::new((false, None)),
            wake: Mutex::new(None),
            unheard: AtomicU64::new(0),
            most_made: AtomicU64::new(samples_of(MOST_MADE)),
            room: Mutex::new(()),
            room_made: Condvar::new(),
            stalled: Mutex::new(STALLED),
        });
        let s = shared.clone();
        let to_player = sounds.clone();
        std::thread::Builder::new().name("voice-say".into()).spawn(move || speak(said, sounds, s)).expect("a thread for the voice");
        let s = shared.clone();
        std::thread::Builder::new().name("voice-play".into()).spawn(move || play(heard, s)).expect("a thread for the voice");
        let voice = Voice { lines, sounds: to_player, shared };
        voice.prepare();
        voice
    }

    /// Have the voice made now, if it is a described one not made yet: the first sentence then
    /// does not wait for it.
    fn prepare(&self) {
        if !self.shared.spoken.load(Ordering::Relaxed) || !self.has_hemera() {
            return;
        }
        let shared = self.shared.clone();
        let _ = std::thread::Builder::new().name("voice-make".into()).spawn(move || {
            let hemera = shared.hemera.lock().unwrap().clone();
            let _ = one_voice(&shared, &hemera);
        });
    }

    /// Whether there is a hemera to speak with: its address is set.
    fn has_hemera(&self) -> bool {
        self.shared.hemera.lock().unwrap().is_set()
    }

    /// Say this, after what is already being said. Nothing when the voice is off, or there is no
    /// hemera to say it with (a reminder is still shown).
    pub fn say(&self, text: &str) {
        let text = text.trim();
        if text.is_empty() || !self.shared.spoken.load(Ordering::Relaxed) || !self.has_hemera() {
            return;
        }
        self.shared.waiting.fetch_add(1, Ordering::Relaxed);
        {
            let mut said = self.shared.said.lock().unwrap();
            said.push_back((Instant::now(), text.to_string()));
            while said.front().is_some_and(|(at, _)| at.elapsed() > Duration::from_secs(30)) {
                said.pop_front();
            }
        }
        let _ = self.lines.send(Line::Say(text.to_string(), self.shared.cuts.load(Ordering::Relaxed)));
    }

    /// Whether what it is asked to say is said aloud: its voice is on, and there is a hemera to
    /// say it with ([`Voice::say`]).
    pub fn speaks(&self) -> bool {
        self.shared.spoken.load(Ordering::Relaxed) && self.has_hemera()
    }

    /// Why what it was to say could not be made into sound: once, when that begins. Then not
    /// again until a sentence has been said.
    pub fn unsaid(&self) -> Option<String> {
        self.shared.unsaid.lock().unwrap().1.take()
    }

    /// What it said, or was about to, in the last half minute.
    pub fn lately_said(&self) -> String {
        self.shared.said.lock().unwrap().iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>().join(" ")
    }

    /// Stop talking: what is waiting is not said, nor the rest of what is being said.
    pub fn hush(&self) {
        let cut = self.shared.cuts.fetch_add(1, Ordering::Relaxed) + 1;
        // The sentence being made is called off at once: a speech model that has stalled sends
        // nothing for the cut to be seen at, and the voice stayed busy -- Stop shown, nothing
        // heard -- for as long as its request could last.
        if let Some(saying) = self.shared.saying.lock().unwrap().as_ref() {
            saying.cancel();
        }
        // And a sentence still waiting for its voice to be made stops waiting: the making goes on
        // on its own thread, for the sentences after. (It held the voice busy -- Stop shown, every
        // phrase heard let go -- for as long as hemera took to make it, minutes with its speech
        // stalled: the room test of 2026-12-09.) Told under the lock the waiter looks under.
        let making = self.shared.making.lock().unwrap();
        self.shared.made_turn.notify_all();
        drop(making);
        // And the making waiting for room stops waiting: what it was to make is not said.
        let room = self.shared.room.lock().unwrap();
        self.shared.room_made.notify_all();
        drop(room);
        let _ = self.sounds.send(Sound::Cut(cut));
    }

    /// **Stop now**, mid-word: the buddy has begun speaking over it. The sentence being made is
    /// stopped, nothing waiting is said, and what the room has not played yet is dropped -- a
    /// few hundredths of a second already on their way are still heard.
    pub fn interrupt(&self) {
        self.shared.thinking.store(false, Ordering::Relaxed);
        self.hush();
    }

    /// What it has played, for the ears to take back out of the microphone.
    pub fn played(&self) -> Arc<Mutex<Played>> {
        self.shared.played.clone()
    }

    /// Whether a model is writing now: what is to be said gives it a moment to finish.
    pub fn set_generating(&self, on: bool) {
        self.shared.generating.store(on, Ordering::Relaxed);
    }

    /// A soft tone while the larger model thinks, when nothing is being said.
    pub fn set_thinking(&self, on: bool) {
        self.shared.thinking.store(on, Ordering::Relaxed);
        if on {
            let _ = self.sounds.send(Sound::Wake);
        }
    }

    /// Have `wake` called when the voice starts or stops being heard, or has said all it was
    /// asked to: the window's thread, which waits for something to happen.
    pub fn set_waker(&self, wake: impl Fn() + Send + Sync + 'static) {
        *self.shared.wake.lock().unwrap() = Some(Arc::new(wake));
    }

    pub fn set_spoken(&self, on: bool) {
        self.shared.spoken.store(on, Ordering::Relaxed);
        if !on {
            self.hush();
        }
    }

    pub fn set_voice(&self, voice: Spoken, hemera: Hemera) {
        *self.shared.voice.lock().unwrap() = voice;
        *self.shared.hemera.lock().unwrap() = hemera;
        // Chosen again: a voice that could not be made is tried again now.
        *self.shared.unmade.lock().unwrap() = None;
        self.prepare();
    }

    /// Whether it is talking, or has something waiting to be said, or was heard less than a
    /// moment ago: the ears ignore the microphone then.
    pub fn busy(&self) -> bool {
        let now = self.shared.epoch.elapsed().as_millis() as u64;
        self.shared.waiting.load(Ordering::Relaxed) > 0 || now < self.shared.quiet_at.load(Ordering::Relaxed) + 350
    }

    /// Whether its voice is being heard now -- not only waiting to be made: the figure's mouth
    /// moves then and only then.
    pub fn speaking(&self) -> bool {
        let now = self.shared.epoch.elapsed().as_millis() as u64;
        now < self.shared.quiet_at.load(Ordering::Relaxed)
    }

    /// Whether its voice is heard now, or was a moment ago -- its echo may still be in the room:
    /// the ears take the room for its voice then and only then. Busy and silent -- a sentence
    /// being made, a line waiting for the model -- they hear it as at any other time: deaf for as
    /// long as it was busy, what the buddy went on to say after its name, while its "Yes?" was
    /// being made, was let go (the review of 2026-12-22).
    pub fn audible(&self) -> bool {
        let now = self.shared.epoch.elapsed().as_millis() as u64;
        now < self.shared.quiet_at.load(Ordering::Relaxed) + 350
    }

    /// When the last thing it said will have been heard by, if it said anything: a follow-up
    /// without the name counts from then.
    pub fn quiet_at(&self) -> Option<Instant> {
        let at = self.shared.quiet_at.load(Ordering::Relaxed);
        (at > 0).then(|| self.shared.epoch + Duration::from_millis(at))
    }

    /// The buddy stopped speaking at `ended`: the first sound after this is logged with how long
    /// it took to come.
    pub fn mark(&self, ended: Instant) {
        *self.shared.mark.lock().unwrap() = Some(ended);
    }

    /// A voice that says nothing and plays nothing: for tests.
    #[cfg(test)]
    pub fn silent() -> Voice {
        Voice::unheard(false)
    }

    /// A voice that plays nothing, for tests: with `spoken`, what it is asked to say is still
    /// noted ([`Voice::lately_said`]).
    #[cfg(test)]
    pub fn unheard(spoken: bool) -> Voice {
        let (lines, _) = channel::<Line>();
        let (sounds, _) = channel::<Sound>();
        let shared = Arc::new(Shared {
            quiet_at: AtomicU64::new(0),
            epoch: Instant::now(),
            thinking: AtomicBool::new(false),
            spoken: AtomicBool::new(spoken),
            waiting: AtomicU64::new(0),
            voice: Mutex::new(Spoken::default()),
            hemera: Mutex::new(Hemera::new("http://localhost:9")),
            mark: Mutex::new(None),
            generating: AtomicBool::new(false),
            cuts: AtomicU64::new(0),
            played: Arc::new(Mutex::new(Played::new(Instant::now()))),
            made: Mutex::new(None),
            unmade: Mutex::new(None),
            said: Mutex::new(std::collections::VecDeque::new()),
            making: Mutex::new(false),
            made_turn: Condvar::new(),
            saying: Mutex::new(None),
            unsaid: Mutex::new((false, None)),
            wake: Mutex::new(None),
            unheard: AtomicU64::new(0),
            most_made: AtomicU64::new(samples_of(MOST_MADE)),
            room: Mutex::new(()),
            room_made: Condvar::new(),
            stalled: Mutex::new(STALLED),
        });
        Voice { lines, sounds, shared }
    }

    /// A voice with its player running, into a room where nobody hears it, for tests: what a hush
    /// and a sentence's sound do to when it was last heard ([`Voice::hush_and_wait`],
    /// [`Voice::sound_of`]).
    #[cfg(test)]
    pub fn to_nobody() -> Voice {
        struct Nobody;
        impl Outlet for Nobody {
            fn push(&mut self, _: &[f32]) {}
            fn clear(&mut self) {}
        }
        let (sounds, heard) = channel::<Sound>();
        let voice = Voice { sounds, ..Voice::unheard(true) };
        let shared = voice.shared.clone();
        std::thread::spawn(move || play_into(Nobody, heard, shared));
        voice
    }

    /// A voice that says what it is asked through `hemera` -- a stand-in's -- in `voice`, into a
    /// room where nobody hears it, for tests: its two threads as they run.
    #[cfg(test)]
    pub fn speaking_to_nobody(hemera: Hemera, voice: Spoken) -> Voice {
        struct Nobody;
        impl Outlet for Nobody {
            fn push(&mut self, _: &[f32]) {}
            fn clear(&mut self) {}
        }
        let (lines, said) = channel::<Line>();
        let (sounds, heard) = channel::<Sound>();
        let unheard = Voice::unheard(true);
        *unheard.shared.voice.lock().unwrap() = voice;
        *unheard.shared.hemera.lock().unwrap() = hemera;
        let shared = unheard.shared.clone();
        let (s, to_player) = (shared.clone(), sounds.clone());
        std::thread::spawn(move || speak(said, sounds, s));
        let s = shared.clone();
        std::thread::spawn(move || play_into(Nobody, heard, s));
        Voice { lines, sounds: to_player, shared }
    }

    /// For tests: the most sound made ahead of what is heard ([`MOST_MADE`]), and how long hemera
    /// may say nothing of a sentence before its failing is its not answering ([`STALLED`]).
    #[cfg(test)]
    pub fn bound_for_test(&self, most_made: f32, stalled: Duration) {
        self.shared.most_made.store(samples_of(most_made), Ordering::Relaxed);
        *self.shared.stalled.lock().unwrap() = stalled;
    }

    /// For tests, of [`Voice::to_nobody`]: hushed, and the player has taken it.
    #[cfg(test)]
    pub fn hush_and_wait(&self) {
        let (taken, wait) = channel();
        self.set_waker(move || {
            let _ = taken.send(());
        });
        self.hush();
        wait.recv_timeout(Duration::from_secs(20)).expect("the player takes a hush");
        self.set_waker(|| {});
    }

    /// For tests, of [`Voice::to_nobody`]: a sentence's sound, `seconds` long, comes to the player.
    #[cfg(test)]
    pub fn sound_of(&self, seconds: f32) {
        let cut = self.shared.cuts.load(Ordering::Relaxed);
        self.shared.unheard.fetch_add((seconds * SPEECH_RATE as f32) as u64, Ordering::Relaxed);
        for sound in [Sound::Begin(seconds, cut), Sound::Pcm(vec![3000; (seconds * SPEECH_RATE as f32) as usize], cut), Sound::End(cut)] {
            self.sounds.send(sound).expect("a player");
        }
    }

    /// For tests: a line waiting to be said -- busy, and nothing heard -- or none.
    #[cfg(test)]
    pub fn pretend_waiting(&self, waiting: bool) {
        self.shared.waiting.store(waiting as u64, Ordering::Relaxed);
    }

    /// For tests: `pcm` (at the speech's rate) handed to the room to be heard from `at`, as the
    /// player hands it over.
    #[cfg(test)]
    pub fn pretend_played(&self, at: Instant, pcm: &[f32]) {
        self.shared.played.lock().unwrap().push(at, pcm, SPEECH_RATE);
        let end = at + Duration::from_secs_f64(pcm.len() as f64 / SPEECH_RATE as f64);
        self.shared.quiet_at.fetch_max(end.saturating_duration_since(self.shared.epoch).as_millis() as u64, Ordering::Relaxed);
    }

    /// For tests: how many times it was told to stop.
    #[cfg(test)]
    pub fn cuts(&self) -> u64 {
        self.shared.cuts.load(Ordering::Relaxed)
    }
}

fn speak(lines: Receiver<Line>, sounds: Sender<Sound>, shared: Arc<Shared>) {
    let mut sentences = 0u64;
    let cut_since = |cut: u64| shared.cuts.load(Ordering::Relaxed) != cut;
    // When what was made of the sentences so far would all have been heard, played from when each
    // was made: while that is ahead, something of what it says is still to be heard. Of the cut
    // it was made under: a cut since, and none of it is.
    let (mut made_until, mut made_under) = (Instant::now(), 0u64);
    while let Ok(line) = lines.recv() {
        match line {
            Line::Say(text, cut) => {
                if cut_since(cut) {
                    shared.said_one();
                    continue;
                }
                // **Made no more than a while ahead of what is heard** (2026-12-24): nothing held
                // the making back, and the sound made and not yet heard grew with all there was to
                // say. Not begun while [`MOST_MADE`] waits to be handed over; nothing is let go.
                if !wait_for_room(&shared, &|| cut_since(cut)) {
                    shared.said_one();
                    continue;
                }
                if made_under != cut {
                    (made_until, made_under) = (Instant::now(), cut);
                }
                wait_for_model(&shared, made_until, &|| cut_since(cut));
                let hemera = shared.hemera.lock().unwrap().clone();
                // Cut while it waited, or while its voice was being made: not begun.
                let voice = match sentence_voice(&shared, &hemera, &|| cut_since(cut)) {
                    Some(voice) if !cut_since(cut) => voice,
                    _ => {
                        shared.said_one();
                        continue;
                    }
                };
                let said = spoken_form(&text);
                sentences += 1;
                log::info!(
                    "voice: sentence {sentences} in {} ({}): {}",
                    voice.name.as_deref().map(|n| format!("the voice {n}")).unwrap_or_else(|| "a voice made up for it".into()),
                    voice.model,
                    crate::store::quoted(&said.chars().take(60).collect::<String>())
                );
                let _ = sounds.send(Sound::Begin(said.chars().count() as f32 / 17.0, cut));
                // `SPATIPAL_TEST_RECORD=<folder>`: each sentence's sound kept as a WAV file, for a
                // test to compare the voices of a long answer without anyone listening.
                let mut kept = std::env::var_os("SPATIPAL_TEST_RECORD").map(|_| Vec::new());
                let mut made = 0usize;
                // Its own way to be called off, kept where a hush finds it; a hush that came
                // between the look above and here calls it off now.
                let cancel = Cancel::new();
                *shared.saying.lock().unwrap() = Some(cancel.clone());
                if cut_since(cut) {
                    cancel.cancel();
                }
                let asked = Instant::now();
                let result = speech::say_until(&hemera, &voice, &said, &cancel, |pcm| {
                    if let Some(k) = kept.as_mut() {
                        k.extend_from_slice(pcm);
                    }
                    made += pcm.len();
                    if cut_since(cut) {
                        return false;
                    }
                    // (Counted before it goes: the player counts it down as it hands it over.)
                    shared.unheard.fetch_add(pcm.len() as u64, Ordering::Relaxed);
                    sounds.send(Sound::Pcm(pcm.to_vec(), cut)).is_ok()
                });
                made_until = made_until.max(Instant::now()) + Duration::from_secs_f64(made as f64 / SPEECH_RATE as f64);
                shared.saying.lock().unwrap().take();
                if let (Some(dir), Some(pcm)) = (std::env::var_os("SPATIPAL_TEST_RECORD"), kept) {
                    let path = std::path::Path::new(&dir).join(format!("sentence-{sentences:03}.wav"));
                    let _ = std::fs::write(&path, spatiand_voice::hemera::wav(&pcm, SPEECH_RATE));
                }
                let _ = sounds.send(Sound::End(cut));
                match result {
                    Ok(()) if cut_since(cut) => {}
                    Ok(()) => *shared.unsaid.lock().unwrap() = (false, None),
                    Err(why) => {
                        log::warn!("voice: {why}");
                        let mut unsaid = shared.unsaid.lock().unwrap();
                        if !unsaid.0 {
                            *unsaid = (true, Some(why));
                            drop(unsaid);
                            shared.wake();
                        }
                        // **What waits behind a sentence hemera said nothing of is let go**
                        // (2026-12-24): with its speech not answering, each sentence waited its
                        // two minutes and failed, and what was asked meanwhile waited behind it,
                        // answer after answer -- the voice busy all along, and heard minutes late
                        // once hemera answered again. Only past [`STALLED`]: one hemera refuses at
                        // once fails alone. What is asked after is tried afresh.
                        let stalled = *shared.stalled.lock().unwrap();
                        if made == 0 && asked.elapsed() >= stalled {
                            let mut let_go = 0;
                            // (Each line taken is matched whole: a kind of line added later is
                            // not taken and dropped here unseen -- it does not build until this
                            // says what becomes of it.)
                            while let Ok(line) = lines.try_recv() {
                                match line {
                                    Line::Say(..) => {
                                        shared.said_one();
                                        let_go += 1;
                                    }
                                }
                            }
                            if let_go > 0 {
                                log::info!("voice: hemera said nothing of a sentence in {:.0} s: the {let_go} waiting behind it are let go", asked.elapsed().as_secs_f32());
                            }
                        }
                    }
                }
                shared.said_one();
            }
        }
    }
}

/// **Room for the next sentence**: while more than [`Shared::most_made`] of what was made waits to
/// be handed to the room, the making waits -- told by the player as it hands it over, or by a hush
/// --, whatever is still to be said waiting as words, not as sound. Whether it was not cut meanwhile.
fn wait_for_room(shared: &Shared, cut: &dyn Fn() -> bool) -> bool {
    let mut room = shared.room.lock().unwrap();
    while !cut() && shared.unheard.load(Ordering::Relaxed) > shared.most_made.load(Ordering::Relaxed) {
        room = shared.room_made.wait(room).unwrap();
    }
    !cut()
}

/// A sentence waits a moment ([`WAIT_FOR_MODEL`]) for a model writing on the GPU it needs to be
/// done -- **only while something of what it says is still to be heard** (what the room has yet
/// to play, or what was made and is on its way: `made_until`), which plays over the wait. With
/// nothing to hear, the first sentence of an answer waited the whole of it, in silence, whatever
/// was playing (the review of 2026-12-22). Not past a cut (`cut`).
fn wait_for_model(shared: &Shared, made_until: Instant, cut: &dyn Fn() -> bool) {
    let asked = Instant::now();
    let to_hear = || Instant::now() < made_until.max(shared.epoch + Duration::from_millis(shared.quiet_at.load(Ordering::Relaxed)));
    while shared.generating.load(Ordering::Relaxed) && asked.elapsed() < WAIT_FOR_MODEL && to_hear() && !cut() {
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The voice every sentence is said in: the one chosen from hemera's library, or the one the
/// description was made into -- made the first time it is wanted, then kept. If it cannot be made
/// (hemera unreachable, the library refusing it), the description is given with the sentence as
/// before, and the log says the voice may change: **a workaround** until it can be made, which
/// is tried again a minute later ([`MAKE_AGAIN`]) or when the voice is chosen again -- not with
/// every sentence: each try is a look in the library, some ten seconds of speech made and a
/// recording sent, with every other sentence waiting behind it.
///
/// **Nothing the window's thread takes is held while hemera is asked**: `made` and `unmade` are
/// looked at and let go of, the voice is made under `making` (the voice's own threads alone), and
/// what came of it is stored after. Held across the asking -- a look in the library, then up to
/// two minutes of speech and a minute's upload -- the window waited for it at every start with a
/// described voice, and on every change of the settings (`Voice::set_voice`).
fn one_voice(shared: &Arc<Shared>, hemera: &Hemera) -> Spoken {
    loop {
        let (voice, made) = known(shared);
        if let Some(voice) = made {
            return voice;
        }
        let mut making = shared.making.lock().unwrap();
        if !*making {
            *making = true;
            drop(making);
            make(shared, hemera, &voice);
            continue;
        }
        // Another is making it: its turn ends, and then it is looked at again.
        while *making {
            making = shared.made_turn.wait(making).unwrap();
        }
    }
}

/// The voice a sentence is said in, as [`one_voice`] -- but a voice to be made is made on a thread
/// of its own, and waited for only until `cut` (a hush): `None` then.
fn sentence_voice(shared: &Arc<Shared>, hemera: &Hemera, cut: &dyn Fn() -> bool) -> Option<Spoken> {
    loop {
        let (voice, made) = known(shared);
        if made.is_some() {
            return made;
        }
        let mut making = shared.making.lock().unwrap();
        if !*making {
            *making = true;
            drop(making);
            let (s, h, v) = (shared.clone(), hemera.clone(), voice.clone());
            if std::thread::Builder::new().name("voice-make".into()).spawn(move || make(&s, &h, &v)).is_err() {
                *shared.making.lock().unwrap() = false;
                // No thread to make it on: this sentence in the voice described, as when it
                // cannot be made.
                return Some(voice);
            }
            making = shared.making.lock().unwrap();
        }
        while *making {
            if cut() {
                return None;
            }
            making = shared.made_turn.wait(making).unwrap();
        }
    }
}

/// The voice as chosen, and -- for a described one -- what is known of it: the voice with the
/// name it was made into, or without one when it failed a moment ago; `None` when it is to be
/// made. Looked at and let go of.
fn known(shared: &Shared) -> (Spoken, Option<Spoken>) {
    let voice = shared.voice.lock().unwrap().clone();
    let Some(described) = voice.described.clone().filter(|d| !d.trim().is_empty() && voice.name.as_deref().unwrap_or("").is_empty()) else {
        return (voice.clone(), Some(voice));
    };
    if let Some((model, from, name)) = shared.made.lock().unwrap().as_ref() {
        if *model == voice.model && *from == described {
            return (voice.clone(), Some(Spoken { name: Some(name.clone()), ..voice }));
        }
    }
    let failed = shared.unmade.lock().unwrap().as_ref().is_some_and(|(model, from, at)| *model == voice.model && *from == described && at.elapsed() < MAKE_AGAIN);
    (voice.clone(), failed.then_some(voice))
}

/// Make the described `voice` into a voice in hemera's library, the turn to make it taken
/// (`making` set): what came of it is stored, and the turn given back.
fn make(shared: &Shared, hemera: &Hemera, voice: &Spoken) {
    /// The turn given back however the making ends.
    struct Turn<'a>(&'a Shared);
    impl Drop for Turn<'_> {
        fn drop(&mut self) {
            *self.0.making.lock().unwrap() = false;
            self.0.made_turn.notify_all();
        }
    }
    let _turn = Turn(shared);
    let described = voice.described.clone().unwrap_or_default();
    // Made, or given up on, by another while this one waited its turn.
    if known(shared).1.is_some() {
        return;
    }
    match speech::made_voice(hemera, &voice.model, &described) {
        Ok(name) => {
            *shared.made.lock().unwrap() = Some((voice.model.clone(), described, name));
            *shared.unmade.lock().unwrap() = None;
        }
        Err(why) => {
            log::warn!("voice: the voice described could not be made ({why}); until it can be (tried again in a minute), each sentence gets a voice of its own, which may not be the last one's");
            *shared.unmade.lock().unwrap() = Some((voice.model.clone(), described, Instant::now()));
        }
    }
}

/// Text as it is to be said: what is only for reading -- code marks, bullets, links -- left out.
fn spoken_form(text: &str) -> String {
    // A stage direction -- "*leans in, smiling*", as a model playing someone writes an action --
    // is not said: a pal's figure acts (its `appearance`), and its voice reading the words out was
    // the first answer heard in a pal's snapshot room test (2026-11-19). Doubled asterisks and a
    // lone one are left for the line below to take out.
    // A lone asterisk on each side -- not markdown's doubled ones -- with a few words between.
    // ('*' is one byte that is never part of a longer character, so bytes are safe to step by.)
    let b = text.as_bytes();
    let lone = |i: usize| b[i] == b'*' && (i == 0 || b[i - 1] != b'*') && b.get(i + 1) != Some(&b'*');
    let mut said = String::new();
    let mut from = 0;
    let mut i = 0;
    while i < b.len() {
        if lone(i) {
            if let Some(j) = (i + 1..b.len()).find(|&j| b[j] == b'*') {
                let between = &text[i + 1..j];
                if lone(j) && !between.trim().is_empty() && between.split_whitespace().count() <= 12 {
                    said.push_str(&text[from..i]);
                    from = j + 1;
                    i = j + 1;
                    continue;
                }
            }
        }
        i += 1;
    }
    said.push_str(&text[from..]);
    said.replace(['*', '`', '#', '_'], "").replace("\u{2014}", ", ").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Where the player's sound goes: into the room, or nowhere, in a test.
trait Outlet {
    /// Mono samples at the speech's rate, heard after what was pushed before.
    fn push(&mut self, samples: &[f32]);
    /// What was pushed and is not on its way yet is not heard.
    fn clear(&mut self);
}

impl Outlet for spatiand_media::Stream {
    fn push(&mut self, samples: &[f32]) {
        spatiand_media::Stream::push(self, samples, 1, SPEECH_RATE);
    }

    fn clear(&mut self) {
        spatiand_media::Stream::clear(self);
    }
}

fn play(heard: Receiver<Sound>, shared: Arc<Shared>) {
    let group = spatiand_media::SoundGroup::keyed(SOUND_KEY);
    match spatiand_media::Stream::open_in(&group, 1) {
        Ok(stream) => play_into(stream, heard, shared),
        Err(e) => {
            log::warn!("voice: no way to be heard: {e}");
            // (Nothing made is heard: it is no longer waiting to be.)
            for sound in heard {
                if let Sound::Pcm(pcm, _) = sound {
                    shared.handed(pcm.len());
                }
            }
        }
    }
}

/// The player, for as long as something may still be said.
fn play_into(mut stream: impl Outlet, heard: Receiver<Sound>, shared: Arc<Shared>) {
    // The moment the sound handed over so far will have been heard by; the voice's beginning while
    // nothing has been.
    let mut heard_by = shared.epoch;
    let mut next_tone = Instant::now();
    let seconds_of = |n: usize| n as f32 / SPEECH_RATE as f32;
    // What has come and not been handed over; whether it is being held to let more come.
    let mut waiting: std::collections::VecDeque<i16> = std::collections::VecDeque::new();
    let mut holding = true;
    // The sentence being made: how long it should be, how much has come, since when, and whether
    // all of it has.
    let (mut expected, mut came, mut first_came) = (0.0f32, 0.0f32, None::<(Instant, f32)>);
    let mut all_came = true;
    // The last cut: what was made before it is not played.
    let mut cut_at = 0u64;
    loop {
        // **Waiting for nothing when there is nothing to do**: what is made and the cuts come as
        // messages, and the thinking tone's switching on sends one (`Sound::Wake`). Only sound
        // still to hand over, the tone's next notes, or a sentence that may run dry at
        // `heard_by`, wants a look before the next message.
        let now = Instant::now();
        let thinking = shared.thinking.load(Ordering::Relaxed);
        let next = if !waiting.is_empty() {
            Some(Duration::from_millis(10))
        } else if thinking {
            // The next soft tone, once what is playing has been heard.
            Some(next_tone.max(heard_by).saturating_duration_since(now))
        } else if !all_came && !holding && now < heard_by {
            Some(heard_by - now)
        } else {
            None
        };
        let got = match next {
            Some(wait) => heard.recv_timeout(wait),
            None => heard.recv().map_err(|_| std::sync::mpsc::RecvTimeoutError::Disconnected),
        };
        let was_heard = now < heard_by;
        match got {
            Ok(Sound::Wake) => {}
            Ok(Sound::Pcm(pcm, n)) if n < cut_at => shared.handed(pcm.len()),
            Ok(Sound::Begin(_, n) | Sound::End(n)) if n < cut_at => {}
            Ok(Sound::Begin(seconds, _)) => {
                (expected, came, first_came, all_came) = (seconds, 0.0, None, false);
                // Going on from what is playing, there is nothing to hold; else, enough first.
                holding = waiting.is_empty() && Instant::now() >= heard_by;
            }
            Ok(Sound::Pcm(pcm, _)) => {
                let now = Instant::now();
                came += seconds_of(pcm.len());
                first_came.get_or_insert((now, came));
                waiting.extend(pcm);
            }
            Ok(Sound::End(_)) => {
                all_came = true;
                holding = false;
            }
            Ok(Sound::Cut(n)) => {
                cut_at = cut_at.max(n);
                // Not even what the room has yet to play.
                shared.handed(waiting.len());
                waiting.clear();
                stream.clear();
                // **Quiet already, it stays quiet since when it was** (2026-12-23): a host hushes
                // every other device when the buddy asks at one, and a device that was saying
                // nothing was taken for just heard. Its ears let go what they were hearing, as
                // its own voice -- the phone lost a question so -- and its conversation opened
                // again: eight seconds in which talk in the room needed no name.
                heard_by = heard_by.min(Instant::now());
                // And what the room dropped was not heard: kept as played, the canceller took
                // away an echo that never came -- "the canceller went wrong (4.5 dB added)" after
                // each interruption on the owner's Mac, 2026-11-19 -- and started again from
                // nothing. What was heard stays, for the canceller and the delay's matching.
                shared.played.lock().unwrap().cut(heard_by + HEARD_ANYWAY);
                holding = true;
                all_came = true;
                shared.quiet_at.store(heard_by.saturating_duration_since(shared.epoch).as_millis() as u64, Ordering::Relaxed);
                shared.wake();
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
        }
        let now = Instant::now();
        if holding {
            let rate = first_came.and_then(|(at, then)| {
                let time = now.duration_since(at).as_secs_f32();
                (time > 0.05).then(|| (came - then) / time)
            });
            holding = !enough(seconds_of(waiting.len()), (expected - came).max(0.0), rate);
        }
        if !holding {
            // Not more than a fifth of a second ahead of the ear.
            while !waiting.is_empty() && heard_by.saturating_duration_since(now) < Duration::from_millis(200) {
                let slice: Vec<f32> = waiting.drain(..SLICE.min(waiting.len())).map(|s| s as f32 / 32768.0).collect();
                if heard_by < now {
                    heard_by = now;
                }
                stream.push(&slice);
                shared.handed(slice.len());
                shared.played.lock().unwrap().push(heard_by, &slice, SPEECH_RATE);
                if let Some(ended) = shared.mark.lock().unwrap().take() {
                    log::info!("voice: first sound {:.2} s after the buddy stopped speaking", ended.elapsed().as_secs_f32());
                }
                heard_by += Duration::from_secs_f64(slice.len() as f64 / SPEECH_RATE as f64);
                next_tone = heard_by + Duration::from_millis(900);
            }
            // Run dry with more to come: hold again rather than stutter on.
            if waiting.is_empty() && !all_came && now >= heard_by {
                log::info!("voice: ran dry, holding for more ({:.1} s of about {expected:.1} s came)", came);
                holding = true;
            }
        }
        if heard_by > shared.epoch {
            let at = heard_by + Duration::from_secs_f32(seconds_of(waiting.len()));
            shared.quiet_at.store(at.saturating_duration_since(shared.epoch).as_millis() as u64, Ordering::Relaxed);
        }
        // Begun to be heard after a silence: the window shows it speaking (it is woken again
        // for its end by the time it knows, `quiet_at`).
        if !was_heard && Instant::now() < heard_by && !shared.thinking.load(Ordering::Relaxed) {
            shared.wake();
        }
        if waiting.is_empty() && shared.thinking.load(Ordering::Relaxed) && shared.waiting.load(Ordering::Relaxed) == 0 && now >= next_tone && now >= heard_by {
            let tone = thinking_tone();
            stream.push(&tone);
            // Not kept with what it says: the tone is not its voice, and nothing is spoken over
            // it. Kept, the buddy could "speak over" a model thinking -- a key's click, under the
            // tone's echo (a pure tone, which repeats as a voice does), was taken for them -- the
            // delay was matched against two soft notes, and what was learnt of its voice from
            // them expected a roar from its next sentence.
            heard_by = now + Duration::from_secs_f64(tone.len() as f64 / SPEECH_RATE as f64);
            next_tone = now + Duration::from_millis(1800);
        }
    }
}

/// Whether what has been made is enough to start playing: `ahead` seconds of it, `left` still to
/// come at `rate` seconds of speech a second (`None` while too little has come to tell). It lasts
/// `ahead + left` seconds, and the rest takes `left / rate` to come.
fn enough(ahead: f32, left: f32, rate: Option<f32>) -> bool {
    if ahead < LEAST_AHEAD {
        return false;
    }
    if ahead >= MOST_AHEAD {
        return true;
    }
    match rate {
        Some(rate) if rate > 0.01 => ahead + left >= left / rate * 1.1,
        _ => false,
    }
}

/// Two soft notes, rising: "hmm?", a figure thinking. Quiet, and shaped so neither note clicks.
fn thinking_tone() -> Vec<f32> {
    let rate = SPEECH_RATE as f32;
    let mut out = Vec::new();
    for (frequency, length) in [(523.25f32, 0.16f32), (659.25, 0.22)] {
        let n = (length * rate) as usize;
        for i in 0..n {
            let t = i as f32 / rate;
            let envelope = (std::f32::consts::PI * i as f32 / n as f32).sin().powi(2);
            out.push(0.05 * envelope * (2.0 * std::f32::consts::PI * frequency * t).sin());
        }
        out.extend(std::iter::repeat(0.0).take((0.05 * rate) as usize));
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_stage_direction_is_acted_not_said() {
        assert_eq!(super::spoken_form("There. *leans in, smiling* Now spin me around, darling."), "There. Now spin me around, darling.");
        assert_eq!(super::spoken_form("It is **really** late."), "It is really late.");
        assert_eq!(super::spoken_form("5 * 3 is 15."), "5 3 is 15.");
    }

    use super::*;

    #[test]
    fn a_voice_that_cannot_be_made_is_not_tried_with_every_sentence() {
        // A server whose library has no such voice and whose speech comes out empty: counted.
        let asked = Arc::new(AtomicU64::new(0));
        let count = asked.clone();
        let server = spatipal_core::brain::testing::stand_in(move |_| {
            count.fetch_add(1, Ordering::SeqCst);
            Vec::new()
        });
        let voice = Voice::unheard(false);
        let described = Spoken { model: "a-speech-model".into(), name: None, described: Some("A calm voice.".into()) };
        voice.set_voice(described.clone(), Hemera::new(&server));
        let hemera = Hemera::new(&server);
        for _ in 0..5 {
            assert_eq!(one_voice(&voice.shared, &hemera).name, None);
        }
        // One try: a look in the library and the speech asked for. Not five of each.
        assert_eq!(asked.load(Ordering::SeqCst), 2);
        // Chosen again (the settings changed), it is tried again.
        voice.set_voice(described, Hemera::new(&server));
        assert_eq!(one_voice(&voice.shared, &hemera).name, None);
        assert_eq!(asked.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn a_change_of_settings_does_not_wait_for_a_voice_being_made() {
        // A library that takes its time to answer: the voice being made waits on it.
        let server = spatipal_core::brain::testing::stand_in(|_| vec![(3000, String::new())]);
        let voice = Voice::unheard(false);
        *voice.shared.voice.lock().unwrap() = Spoken { model: "a-speech-model".into(), name: None, described: Some("A calm voice.".into()) };
        let making = {
            let shared = voice.shared.clone();
            let hemera = Hemera::new(&server);
            std::thread::spawn(move || one_voice(&shared, &hemera))
        };
        std::thread::sleep(Duration::from_millis(300));
        // The window's thread, the settings changed: at once, not after the asking.
        let changed = Instant::now();
        voice.set_voice(Spoken { model: "a-speech-model".into(), name: Some("alba".into()), described: None }, Hemera::new("http://127.0.0.1:9"));
        assert!(changed.elapsed() < Duration::from_millis(500), "{:?}", changed.elapsed());
        // (The making goes on, waiting on the slow library; it is not waited for.)
        drop(making);
    }

    #[test]
    fn a_hush_does_not_wait_for_the_voice_being_made() {
        // A library that takes its time to answer: the voice being made waits on it, and the
        // sentence that wants it waits for that.
        let server = spatipal_core::brain::testing::stand_in(|_| vec![(3000, String::new())]);
        let voice = Voice::unheard(true);
        *voice.shared.voice.lock().unwrap() = Spoken { model: "a-speech-model".into(), name: None, described: Some("A calm voice.".into()) };
        let waiting = {
            let shared = voice.shared.clone();
            let hemera = Hemera::new(&server);
            std::thread::spawn(move || {
                let cut = shared.cuts.load(Ordering::Relaxed);
                let began = Instant::now();
                let voice = sentence_voice(&shared, &hemera, &|| shared.cuts.load(Ordering::Relaxed) != cut);
                (voice, began.elapsed())
            })
        };
        std::thread::sleep(Duration::from_millis(400));
        assert!(*voice.shared.making.lock().unwrap(), "being made");
        voice.hush();
        let (got, waited) = waiting.join().unwrap();
        assert_eq!(got, None);
        assert!(waited < Duration::from_millis(1500), "{waited:?}");
        // The making goes on for the sentences after; it is not called off.
        assert!(*voice.shared.making.lock().unwrap());
    }

    #[test]
    fn a_hush_calls_off_the_sentence_being_made() {
        let voice = Voice::unheard(true);
        let saying = Cancel::new();
        *voice.shared.saying.lock().unwrap() = Some(saying.clone());
        voice.hush();
        assert!(saying.cancelled());
    }

    /// **A hush while it says nothing is not its being heard** (2026-12-23): it is quiet since when
    /// it was -- since never, if it never spoke. Cut while it is heard, it is quiet from then.
    #[test]
    fn a_hush_while_it_says_nothing_is_not_its_being_heard() {
        let soon = |what: &str, done: &dyn Fn() -> bool| {
            let began = Instant::now();
            while !done() {
                assert!(began.elapsed() < Duration::from_secs(20), "{what}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let voice = Voice::to_nobody();
        // (Its first moments count as busy, whatever it says.)
        soon("busy from its beginning", &|| !voice.busy());
        voice.hush_and_wait();
        assert!(!voice.busy() && voice.quiet_at().is_none(), "never heard, and hushed: quiet since {:?} after its beginning", voice.quiet_at().map(|at| at - voice.shared.epoch));
        // Something said, and heard out.
        voice.sound_of(0.4);
        soon("never heard", &|| voice.speaking());
        soon("never heard out", &|| !voice.busy());
        let quiet = voice.quiet_at();
        voice.hush_and_wait();
        assert!(!voice.busy(), "hushed when it had been heard out, it is busy again");
        assert_eq!(voice.quiet_at(), quiet);
        // Cut in the middle of what it says.
        voice.sound_of(30.0);
        soon("not heard", &|| voice.speaking());
        let cut = Instant::now();
        voice.hush_and_wait();
        assert!(!voice.speaking(), "cut, and still heard");
        let quiet = voice.quiet_at().unwrap();
        assert!(quiet + Duration::from_millis(5) >= cut && quiet <= Instant::now(), "quiet {:?} after it was cut", quiet.saturating_duration_since(cut));
    }

    /// A sentence waits for the model writing only while something of what it says is still to be
    /// heard: not with nothing playing and nothing made, nor once the model is done.
    #[test]
    fn a_sentence_waits_for_the_model_only_while_something_is_still_to_be_heard() {
        let voice = Voice::to_nobody();
        std::thread::sleep(Duration::from_millis(400));
        let waited = |made_until: Instant| {
            let began = Instant::now();
            wait_for_model(&voice.shared, made_until, &|| false);
            began.elapsed()
        };
        voice.set_generating(true);
        assert!(waited(Instant::now()) < Duration::from_millis(100), "nothing to hear: no wait");
        // The last sentence made, and not yet heard: it waits, as long as it may.
        let w = waited(Instant::now() + Duration::from_secs(3));
        assert!(w >= WAIT_FOR_MODEL && w < WAIT_FOR_MODEL + Duration::from_millis(300), "{w:?}");
        // Its sound playing: the same.
        voice.sound_of(2.0);
        while !voice.speaking() {
            std::thread::sleep(Duration::from_millis(10));
        }
        let w = waited(Instant::now());
        assert!(w >= WAIT_FOR_MODEL - Duration::from_millis(20), "{w:?}");
        // The model done: no wait.
        voice.set_generating(false);
        assert!(waited(Instant::now() + Duration::from_secs(3)) < Duration::from_millis(100));
    }

    /// A stand-in for hemera's speech: each sentence as `answer` says for its words -- `Ok`, this
    /// many seconds of sound at once; `Err`, after this many seconds of nothing, an error -- and
    /// what it was asked, and when.
    fn speech_stand_in(answer: impl Fn(&str) -> Result<f32, f32> + Send + Sync + 'static) -> (Hemera, Arc<Mutex<Vec<spatipal_core::brain::testing::Heard>>>) {
        use spatipal_core::brain::testing::{stand_in_replies, Reply};
        let (server, heard) = stand_in_replies(move |body| {
            let asked: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
            match answer(asked["input"].as_str().unwrap_or_default()) {
                Ok(seconds) => {
                    let pcm = vec![0u8; (seconds * SPEECH_RATE as f32) as usize * 2];
                    Reply::Events(vec![(0, serde_json::json!({"type": "speech.audio.delta", "audio": speech::encode_base64(&pcm)})), (0, serde_json::json!({"type": "speech.audio.done"}))])
                }
                Err(after) => Reply::Events(vec![((after * 1000.0) as u64, serde_json::json!({"type": "error", "error": {"message": "the speech engine did not answer"}}))]),
            }
        });
        (Hemera::new(&server), heard)
    }

    fn named() -> Spoken {
        Spoken { model: "a-speech-model".into(), name: Some("alba".into()), described: None }
    }

    /// How much of what was made is still to be heard, now: what the player has, and what is on
    /// its way to it.
    fn ahead(voice: &Voice) -> f32 {
        voice.quiet_at().map(|at| at.saturating_duration_since(Instant::now()).as_secs_f32()).unwrap_or(0.0)
    }

    /// **What the voice makes is no more than a while ahead of what is heard** (2026-12-24): made
    /// two and a half times faster than it is heard, and nothing holding the making back, the sound
    /// made and not yet heard grew with all that was to be said -- some 60 % of an answer's speech,
    /// more of a larger model's thinking read aloud over many steps. Here twelve sentences of half
    /// a second come from a speech that makes each at once, with the most made ahead a second: never
    /// more than that and one sentence is still to be heard, and every one of them is said.
    #[test]
    fn the_sound_made_is_no_more_than_a_while_ahead_of_what_is_heard_and_all_of_it_is_said() {
        let (hemera, asked) = speech_stand_in(|_| Ok(0.5));
        let voice = Voice::speaking_to_nobody(hemera, named());
        voice.bound_for_test(1.0, Duration::from_secs(1));
        for n in 1..=12 {
            voice.say(&format!("Sentence number {n} of twelve."));
        }
        let began = Instant::now();
        let mut most = 0.0f32;
        while asked.lock().unwrap().len() < 12 && began.elapsed() < Duration::from_secs(15) {
            most = most.max(ahead(&voice));
            std::thread::sleep(Duration::from_millis(20));
        }
        // (The bound, one sentence begun just under it, what the player hands the room ahead of
        // the ear, and a moment.)
        assert!(most <= 1.0 + 0.5 + 0.2 + 0.3, "{most:.1} s made ahead of what was heard");
        // Every sentence was asked for, and is heard out.
        assert_eq!(asked.lock().unwrap().len(), 12, "not every sentence was said");
        while voice.busy() && began.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!voice.busy(), "still busy");
        // And a hush while the making waits for room lets go of what waits, at once.
        for n in 1..=12 {
            voice.say(&format!("Another sentence, number {n}."));
        }
        while ahead(&voice) < 1.0 && began.elapsed() < Duration::from_secs(30) {
            std::thread::sleep(Duration::from_millis(10));
        }
        let before = asked.lock().unwrap().len();
        voice.hush();
        let hushed = Instant::now();
        while voice.busy() && hushed.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!voice.busy(), "a hush left it busy");
        assert!(asked.lock().unwrap().len() <= before + 1, "made after the hush");
    }

    /// **What waits behind a sentence hemera said nothing of is let go** (2026-12-24): with its
    /// speech not answering -- each sentence waits its two minutes, and fails --, what was asked
    /// meanwhile waited its turn behind it, answer after answer, the voice busy all along, and was
    /// said minutes late once hemera answered again. Here the first sentence's speech says nothing
    /// for its while and fails: the four asked meanwhile are let go and asked of nobody, and what is
    /// said after is tried afresh. One that fails at once -- hemera refusing that sentence -- lets
    /// go nothing else.
    #[test]
    fn the_sentences_waiting_behind_one_hemera_said_nothing_of_are_let_go() {
        let (hemera, asked) = speech_stand_in(|text| if text.contains("stalls") { Err(1.5) } else if text.contains("refused") { Err(0.0) } else { Ok(0.2) });
        let voice = Voice::speaking_to_nobody(hemera, named());
        voice.bound_for_test(30.0, Duration::from_secs(1));
        let asked_for = |words: &str| asked.lock().unwrap().iter().filter(|h| h.body.contains(words)).count();
        voice.say("This one stalls.");
        for n in 1..=4 {
            voice.say(&format!("Waiting behind it, number {n}."));
        }
        let began = Instant::now();
        while voice.busy() && began.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!voice.busy(), "still busy with what waited");
        assert_eq!(asked_for("Waiting behind it"), 0, "what waited behind a sentence hemera said nothing of was asked for");
        assert!(voice.unsaid().is_some(), "why it was silent is not told");
        // What is said after is tried afresh.
        voice.say("And this one is said.");
        while asked_for("And this one") == 0 && began.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(asked_for("And this one"), 1);
        // Refused at once: only that sentence.
        voice.say("This one is refused.");
        voice.say("The next is said.");
        while asked_for("The next is said") == 0 && began.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(asked_for("The next is said"), 1, "a sentence refused at once let go what came after it");
    }

    #[test]
    fn the_thinking_tone_is_quiet_and_starts_and_ends_at_rest() {
        let t = thinking_tone();
        assert!(t.iter().all(|s| s.abs() <= 0.05));
        assert!(t[0].abs() < 1e-3 && t.last().unwrap().abs() < 1e-3);
    }

    #[test]
    fn it_plays_once_the_rest_will_come_in_time() {
        // Alone on the GPU: as soon as there is anything to speak of.
        assert!(!enough(0.16, 4.8, None));
        assert!(enough(0.3, 4.7, Some(2.5)));
        // A model writing beside it, at 0.7: the 5 s sentence wants about 2 s made first.
        assert!(!enough(0.5, 4.5, Some(0.7)));
        assert!(enough(2.0, 3.0, Some(0.7)));
        // But the buddy is not kept waiting for ever.
        assert!(enough(4.0, 20.0, Some(0.1)));
    }

    #[test]
    fn what_is_only_for_reading_is_not_said() {
        assert_eq!(spoken_form("**Siap** \u{2014} `ls` sudah"), "Siap , ls sudah");
    }
}

/// The app's own voice is what its mind speaks with (`spatipal_core::speak`).
impl spatipal_core::speak::Speaks for Voice {
    fn say(&self, text: &str) {
        Voice::say(self, text)
    }
    fn hush(&self) {
        Voice::hush(self)
    }
    fn mark(&self, ended: Instant) {
        Voice::mark(self, ended)
    }
    fn set_thinking(&self, on: bool) {
        Voice::set_thinking(self, on)
    }
    fn set_generating(&self, on: bool) {
        Voice::set_generating(self, on)
    }
    fn lately_said(&self) -> String {
        Voice::lately_said(self)
    }
}
