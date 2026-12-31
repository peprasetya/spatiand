//! Putting the renderer into the audio graph.
//!
//! This is the only part of the crate that talks to anything outside the process, and it is
//! deliberately thin: everything it decides has already been decided in [`crate::stage`] and
//! [`crate::render`]. What it does is arrange for a window's app to have somewhere to play
//! into, for that audio to be rendered, and for the result to reach the glasses.
//!
//! ## One sink per window
//!
//! Each window that makes a sound gets its own sink, named after the window, with as many
//! channels as the app asked for. An app plays into it exactly as it would into a sound card,
//! and knows nothing about any of this — which is the point, and is why an unmodified Firefox
//! or mpv or game works.
//!
//! Getting an app's audio to *its own* window's sink is the part that is normally guesswork.
//! It is not guesswork here: an app is launched with [`ROUTING_ENV`] set, which stamps the
//! target onto every stream that process and its children open. Browsers and games that play
//! audio from a child process are the usual reason this sort of matching fails, and inheriting
//! through the environment is exactly what makes them work. See [`routing_env`].
//!
//! ## Why there is a queue in the middle
//!
//! A window's audio arrives when its app produces some; the glasses ask for audio when the
//! sound card's clock says so. Two callbacks, two schedules, neither allowed to wait for the
//! other. [`crate::ring`] sits between them and absorbs the difference, at a cost of one
//! buffer's worth of delay; and no more than that is ever in hand for long ([`crate::cushion`]).
//!
//! ## What runs where
//!
//! Three threads, and the split matters because two of them have deadlines:
//!
//! * The **compositor** thread calls the methods on [`Engine`]. Everything it does is a word
//!   left for another thread, and returns immediately.
//! * The **connection's** thread (`spatiand-pipewire`'s, as the third) makes and ends the
//!   streams, and makes what renders each. The head they share is opened once, by a thread that ends
//!   with that: it takes a quarter of a second.
//! * The **data** thread is PipeWire's, and runs the process callbacks. Nothing here may
//!   block it: no allocation, no waiting on a lock. Where it needs something another thread
//!   also touches, it takes the lock only if it is free and skips the update otherwise —
//!   which is safe precisely because every such update is the *latest* state rather than a
//!   step in a sequence, so missing one costs a few milliseconds of staleness and nothing else.
//!
//! **PipeWire may be started again under a room that runs**, by an update as a rule. Every
//! window's sink is in the next one as it was in the last, by the same name, so what plays into
//! it by that name finds it there again. (Until 2026-12-24 the connection was not made anew, and
//! no window had a sound until the room was started again.)

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};

use spatiand_pipewire::{position, Client, Fills, Options, Pieces, State, Stream, Wish};

pub use crate::head::Head;
pub use crate::player::Player;
use crate::cushion::{Cushion, FROM_HERE_MS};
use crate::player::{beside, play_beside, RECORDING};
use crate::render::{Binaural, Directness};
use crate::ring::Ring;
use crate::stage::{Channel, Layout, Speaker};
use crate::Spatialise;

/// Tells a **native PipeWire** client which window its sound belongs to.
///
/// PipeWire reads this when any stream is created and copies the properties onto the node, and
/// a child process inherits it — which is what makes a browser's audio process land on the
/// same sink as the tab that spawned it.
pub const ROUTING_ENV: &str = "PIPEWIRE_PROPS";

/// Tells a **PulseAudio** client the same thing.
///
/// Both are needed, and finding out why cost a debugging session. Most desktop applications do
/// not speak PipeWire: Chrome, Firefox and anything built on the usual audio libraries speak
/// the PulseAudio protocol, which PipeWire also serves — and such a client never looks at
/// [`ROUTING_ENV`] at all. Its stream shows `client.api = pipewire-pulse`, and it went
/// straight to the machine's default sink while a window's own sink sat idle beside it.
///
/// There is no identifying it after the fact either, which is why this has to be got right
/// before the app starts. A sandboxed app reports the process id it has *inside* its sandbox —
/// Chrome in a Flatpak said 271 — so there is nothing to match against a process we launched.
///
/// Verified on the hardware: it reaches inside a Flatpak sandbox, and it takes precedence over
/// PulseAudio's memory of where that application's sound went last time, which otherwise
/// quietly puts every stream back where it was.
pub const PULSE_ROUTING_ENV: &str = "PULSE_SINK";

/// How much audio the queue between the two callbacks can hold, in stereo frames.
///
/// A quarter of a second. Far more than the millisecond or two of jitter it is there to
/// absorb, because the cost of it being large is only memory, while the cost of it being too
/// small is a dropout whenever the graph hiccups.
const QUEUE_FRAMES: usize = 12_000;

/// How wide a window's sink should be.
///
/// Not a preference: it decides what an application is *told* the output is, and an
/// application that adapts to its output will believe it.
///
/// **A game mixes for the device it is given.** Offered a 7.1.4 sink, Stumble Guys mixed for
/// twelve speakers — and what arrived was a mix with its front-right channel silent and its
/// music somewhere between the centre and the low-frequency channel. Recorded off the sink's
/// own monitor while it played, so this is what the game sent, before anything here touched
/// it. There are no twelve speakers; there is a window and a pair of ears, and asking a game
/// to imagine a room it cannot hear is how an afternoon's music gets lost.
///
/// **A film carries a mix somebody else made.** Its 5.1 was authored for a room, and taking it
/// at full width is the whole point of placing channels: the surrounds go behind the buddy
/// because that is where the mix says they are.
///
/// So the width follows the application, decided once when it is launched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Width {
    /// Two channels, placed at the window's edges. What a game should be given.
    Stereo,
    /// As wide as anything can be placed, for an app playing a mix it did not make.
    Full,
}

impl Width {
    pub fn layout(self) -> Layout {
        match self {
            Width::Stereo => Layout::Stereo,
            Width::Full => Layout::Surround714,
        }
    }
}

/// Identifies one window's audio, for as long as that window exists.
pub type Slot = u64;

/// What the shell needs to know about a window's sound, to show it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Status {
    /// The width of the connection, once an app has negotiated one.
    pub layout: Option<Layout>,
    /// What the app is *actually* using of it, which is what a window should say about itself.
    /// `None` while it is silent.
    pub sounding: Option<Layout>,
    /// Loudest sample in the last block, before anything here touched it.
    pub peak: f32,
    pub muted: bool,
    /// This window's own volume: 1 as it comes.
    pub gain: f32,
}

/// Where one of our channels is, as PipeWire says it. The app's own channel map is matched against
/// this, so an error here does not fail loudly — it puts somebody's surrounds where their mains
/// should be.
fn spa_position(channel: Channel) -> u32 {
    match channel {
        Channel::Mono => position::MONO,
        Channel::FrontLeft => position::FRONT_LEFT,
        Channel::FrontRight => position::FRONT_RIGHT,
        Channel::FrontCentre => position::FRONT_CENTRE,
        Channel::Lfe => position::LFE,
        Channel::SideLeft => position::SIDE_LEFT,
        Channel::SideRight => position::SIDE_RIGHT,
        Channel::RearLeft => position::REAR_LEFT,
        Channel::RearRight => position::REAR_RIGHT,
        Channel::TopFrontLeft => position::TOP_FRONT_LEFT,
        Channel::TopFrontRight => position::TOP_FRONT_RIGHT,
        Channel::TopRearLeft => position::TOP_REAR_LEFT,
        Channel::TopRearRight => position::TOP_REAR_RIGHT,
    }
}

/// What a window's sink calls itself to anything listing audio devices.
///
/// Every window's sink shares it, deliberately: they are not devices anyone chooses between,
/// and the one place they might be offered as such — the sidecar's output picker — filters
/// them out by this exact string.
pub const SINK_DESCRIPTION: &str = "Spatiand window";

/// The name a window's sink is given in the audio graph.
pub fn sink_name(slot: Slot) -> String {
    format!("spatiand.window.{slot}")
}

/// Whose sink this is.
pub fn slot_of_sink(name: &str) -> Option<Slot> {
    name.strip_prefix("spatiand.window.")?.parse().ok()
}

/// This program's connection to PipeWire, for as long as anything here has it: the engine, and each sound from another
/// computer. None where there can be no thread for it.
pub(crate) fn connection() -> Option<Arc<Client>> {
    static ROOM: Mutex<Weak<Client>> = Mutex::new(Weak::new());
    let mut room = lock(&ROOM);
    if let Some(client) = room.upgrade() {
        return Some(client);
    }
    let client = Client::start(Options::default()).map_err(|e| log::error!("spatial audio: no thread for it: {e}")).ok().map(Arc::new)?;
    *room = Arc::downgrade(&client);
    Some(client)
}

/// A short sound of the session's own, mono 16-bit at the engine's rate, played at once and unplaced: the click of a
/// key. From one thread only, the render loop's, which does not wait.
pub fn cue(pcm: &[i16]) {
    if let Some(cues) = cues() {
        cues.play(pcm);
    }
}

/// The same for a sound that a recording is not to have, on the phone and the Mac. **Here it has it**: what is recorded
/// is what the output is given, by whatever plays. Whoever plays it leaves it out while the room is recorded.
pub fn cue_unrecorded(pcm: &[i16]) {
    cue(pcm);
}

/// Whether short sounds may be wanted at any moment, as while a keyboard is up: the output is kept awake for them then.
/// It takes some tens of milliseconds to wake otherwise, and a click that comes so late is an echo.
pub fn cues_wanted(wanted: bool) {
    if let Some(cues) = cues() {
        cues.are_wanted(wanted);
    }
}

fn cues() -> Option<&'static Cues> {
    static CUES: OnceLock<Option<Cues>> = OnceLock::new();
    CUES.get_or_init(|| connection().map(Cues::over)).as_ref()
}

/// The session's own short sounds: one stream into the default output, that rests while there are none.
struct Cues {
    sound: Arc<Cue>,
    stream: Stream,
    _client: Arc<Client>,
}

struct Cue {
    /// What is still to be played.
    waits: Ring,
    wanted: AtomicBool,
    /// There is no output that would play it: a sound that comes seconds after its key is worse than none.
    away: AtomicBool,
    /// Until there has been one, the last that was asked for, and when: the first of all comes before its output.
    first: Mutex<Option<First>>,
    /// For how many frames there has been nothing. The data thread's.
    silent: AtomicUsize,
    /// How often it was asked for sound.
    #[cfg(test)]
    asked: AtomicU32,
}

type First = Option<(std::time::Instant, Vec<f32>)>;

/// So late the very first sound may be heard.
const FRESH: std::time::Duration = std::time::Duration::from_millis(250);

/// So long there must have been nothing before the output may sleep, in frames.
const CUES_REST: usize = 24_000;

impl Cues {
    fn over(client: Arc<Client>) -> Cues {
        // A third of a second, where a shutter is the half of that. What comes meanwhile is played after it.
        let sound = Arc::new(Cue { waits: Ring::new(16_384), wanted: AtomicBool::new(false), away: AtomicBool::new(true), first: Mutex::new(Some(None)), #[cfg(test)] asked: AtomicU32::new(0), silent: AtomicUsize::new(0) });
        let properties = [("node.name", CUES), ("node.latency", "720/48000")];
        let cue = sound.clone();
        let told = move |now| match now {
            State::There => {
                let mut first = lock(&cue.first);
                if let Some((asked, sound)) = first.take().flatten().filter(|(asked, _)| asked.elapsed() < FRESH) {
                    log::debug!("the first of the session's own sounds waited {:?} for its output", asked.elapsed());
                    cue.waits.write(&sound);
                }
                cue.away.store(false, Ordering::Release);
            }
            State::Gone | State::Failed(_) => {
                cue.away.store(true, Ordering::Release);
                // Nothing reads it any more.
                cue.waits.clear();
            }
            State::Channels(_) => {}
        };
        let wish = Wish { name: "Spatiand", properties: &properties, rate: 48_000, positions: &[position::MONO] };
        let stream = client.plays(&wish, NextCue(sound.clone()), told);
        Cues { sound, stream, _client: client }
    }

    fn play(&self, pcm: &[i16]) {
        let sound: Vec<f32> = pcm.iter().map(|sample| f32::from(*sample) / 32768.0).collect();
        // Held for as long as it takes to put a sound where it is played from.
        let mut first = lock(&self.sound.first);
        if self.sound.away.load(Ordering::Acquire) {
            if let Some(first) = first.as_mut() {
                *first = Some((std::time::Instant::now(), sound));
            }
            return;
        }
        drop(first);
        self.sound.waits.write(&sound);
        self.stream.plays_on();
    }

    fn are_wanted(&self, wanted: bool) {
        self.sound.wanted.store(wanted, Ordering::Relaxed);
        self.stream.plays_on();
    }
}

/// What PipeWire asks for them.
struct NextCue(Arc<Cue>);

impl Fills<f32> for NextCue {
    fn fill(&mut self, out: &mut [f32]) {
        let cue = &self.0;
        #[cfg(test)]
        cue.asked.fetch_add(1, Ordering::Relaxed);
        let nothing = cue.waits.read(out) == out.len();
        let silent = if nothing { cue.silent.load(Ordering::Relaxed) + out.len() } else { 0 };
        cue.silent.store(silent, Ordering::Relaxed);
    }

    fn rests(&self) -> bool {
        let cue = &self.0;
        !cue.wanted.load(Ordering::Relaxed) && cue.waits.available() == 0 && cue.silent.load(Ordering::Relaxed) > CUES_REST
    }
}

/// What the session's own short sounds are called in the audio graph.
const CUES: &str = "spatiand.cues";

/// Where a recording's samples go, in pieces of ten milliseconds: on a thread of the recording's own, which it may
/// keep for a while.
pub type Sink = Box<dyn FnMut(&[i16]) + Send>;

/// The microphone, being recorded, for as long as this is held: whatever the desktop's own sound settings call the
/// default source -- the Deck's, the glasses', a headset's. It goes on with the next PipeWire, where that is started
/// again, and with another source where that becomes the default.
///
/// The same on the phone and the Mac (`out_aaudio.rs`, `out_coreaudio.rs`). Until 2026-12-24 it was a `pw-record` here,
/// which hands over 21 or 128 ms at a time, by how wide its samples are.
pub struct Capture {
    _recording: Pieces,
    /// Its connection, which is to outlast it.
    _client: Arc<Client>,
}

impl Capture {
    /// Record `channels` at `rate`.
    pub fn open(rate: u32, channels: u16, sink: Sink) -> Result<Capture, String> {
        spatiand_pipewire::usable()?;
        Capture::over(connection().ok_or("there is no thread for it")?, rate, channels, sink)
    }

    /// As [`Capture::open`], for what only listens beside the buddy's applications: here every recording shares the
    /// microphone, so it is the same.
    pub fn open_beside(rate: u32, channels: u16, sink: Sink) -> Result<Capture, String> {
        Capture::open(rate, channels, sink)
    }

    fn over(client: Arc<Client>, rate: u32, channels: u16, mut sink: Sink) -> Result<Capture, String> {
        let layout = Layout::from_count(channels.into()).ok_or_else(|| format!("nothing is recorded in {channels} channels"))?;
        // The name says that it is the room's: [`crate::mic_use`]. A graph that is asked for 20 ms runs by some 10, as
        // for a sound.
        let latency = format!("{}/{rate}", rate / 50);
        let properties = [("node.name", MICROPHONE), ("media.name", "Spatiand (microphone)"), ("node.latency", &*latency)];
        let wish = Wish { name: MICROPHONE, properties: &properties, rate, positions: &positions(layout) };
        let told = |now| match now {
            State::Failed(why) => log::warn!("the microphone is not recorded: {why}"),
            State::Gone => log::info!("the microphone is not recorded until PipeWire is back"),
            State::There | State::Channels(_) => {}
        };
        let recording = client.records_in_pieces("microphone", &wish, rate as usize / 100, move |sound: &[i16]| sink(sound), told);
        Ok(Capture { _recording: recording.map_err(|e| format!("no thread for the microphone: {e}"))?, _client: client })
    }
}

/// What is recorded for a film of the room.
pub enum Recorded<'a> {
    /// What the default output is given, by everything that plays into it; and with another one as that is chosen.
    Heard,
    /// What is played into this sink, and nothing where it is not there.
    Sink(&'a str),
    /// The default input.
    Microphone,
}

/// A sound being written into a ring, for as long as this is held.
pub struct Track {
    _recording: Stream,
    /// Its connection, which is to outlast it.
    _client: Arc<Client>,
}

impl Track {
    /// In one channel or two, at the engine's rate. It goes on with the next PipeWire, where that is started again.
    pub fn of(recorded: Recorded, channels: usize, ring: Arc<Ring>) -> Result<Track, String> {
        spatiand_pipewire::usable()?;
        Track::over(connection().ok_or("there is no thread for it")?, recorded, channels, ring)
    }

    fn over(client: Arc<Client>, recorded: Recorded, channels: usize, ring: Arc<Ring>) -> Result<Track, String> {
        let layout = Layout::from_count(channels).ok_or_else(|| format!("nothing is recorded in {channels} channels"))?;
        // By its name nobody takes it for another application that uses the microphone: [`crate::mic_use`].
        let mut properties = vec![("node.name", "spatiand.recording"), ("media.name", "Spatiand recording"), ("node.latency", "960/48000")];
        match recorded {
            Recorded::Heard => properties.push(("stream.capture.sink", "true")),
            // This one alone: for as long as it is not there nothing is recorded, and what the session manager says of
            // where the stream should go -- as it does of one whose own target is the default output -- is not heard.
            Recorded::Sink(sink) => properties.extend([
                ("stream.capture.sink", "true"),
                ("target.object", sink),
                ("node.dont-move", "true"),
                ("node.dont-fallback", "true"),
                ("node.linger", "true"),
            ]),
            Recorded::Microphone => {}
        }
        let wish = Wish { name: "Spatiand recording", properties: &properties, rate: 48_000, positions: &positions(layout) };
        let told = |now| {
            if let State::Failed(why) = now {
                log::warn!("recording: one of its sounds is not recorded: {why}");
            }
        };
        let recording = client.records(&wish, move |sound: &[f32]| _ = ring.write(sound), told);
        Ok(Track { _recording: recording, _client: client })
    }
}

/// What the room's own recording of the microphone is called in the audio graph.
const MICROPHONE: &str = "spatiand.microphone";

/// What to put in the environment of an app so its audio finds its window.
///
/// Set these on the process before it starts. Everything it and its children play is then
/// aimed at that window's sink, without anything having to work out afterwards which process
/// belonged to which window — which for a sandboxed app is not possible at all.
///
/// Two variables because there are two audio protocols in use on the same machine, and an
/// application picks one without telling anybody. See [`PULSE_ROUTING_ENV`].
pub fn routing_env(slot: Slot) -> Vec<(String, String)> {
    let sink = sink_name(slot);
    vec![
        (
            ROUTING_ENV.to_string(),
            format!("{{ target.object = \"{sink}\" }}"),
        ),
        (PULSE_ROUTING_ENV.to_string(), sink),
    ]
}

/// Something for the data thread, left where it takes it as soon as it is free. What it had before is
/// left in its place, so that it is not the one to give it back.
struct Left<T> {
    new: bool,
    this: T,
}

/// Everything one window's sound needs, whatever thread it is needed on.
struct SlotState {
    /// Rendered stereo, waiting to go out.
    queue: Ring,
    /// Where the sound should be.
    aim: Mutex<Left<(Vec<Speaker>, f64)>>,
    /// What makes two ears of it, once it is known how many channels the app sends.
    render: Mutex<Left<Option<Binaural>>>,
    /// The blend, and whether it is new.
    directness: Mutex<Left<Directness>>,
    muted: std::sync::atomic::AtomicBool,
    /// This window's own volume, as an f32's bits.
    gain: AtomicU32,
    /// Last block's peak, as `f32` bits, so the shell can read it without a lock.
    peak: AtomicU32,
    /// What the app negotiated, as a layout code, or 0 for "not yet".
    layout: AtomicU32,
    /// What it is actually using of that, as a layout code, or 0 for silence.
    sounding: AtomicU32,
    /// How many times the app has handed over more than there was room for, and how many of those
    /// have been said: see [`SlotState::complain`].
    dropped: AtomicU32,
    dropped_said: AtomicU32,
    /// How many times the output callback found the queue short *while the app was
    /// producing*. See the note on [`crate::ring::Ring`]: a run of these is a stutter.
    starved: AtomicU32,
    starved_said: AtomicU32,
    /// Bumped every time the app hands over audio, so the output side can tell a window whose
    /// app has gone quiet from one whose sound is not arriving fast enough.
    fed: AtomicU32,
    /// How many frames of it that last was.
    cycle: AtomicU32,
    rate: usize,
    /// Whether PipeWire has handed over any sound of its app yet, with anything here to render it or nothing.
    #[cfg(test)]
    given: AtomicBool,
    /// Where the same sound goes for the recording's surround track, while there is one. See
    /// [`Engine::record`].
    bed: Mutex<Option<Arc<Ring>>>,
}

impl SlotState {
    fn new(directness: Directness, rate: u32) -> SlotState {
        SlotState {
            queue: Ring::new(QUEUE_FRAMES * 2),
            aim: Mutex::new(Left { new: false, this: (Vec::new(), 0.0) }),
            render: Mutex::new(Left { new: false, this: None }),
            directness: Mutex::new(Left { new: false, this: directness }),
            muted: false.into(),
            gain: AtomicU32::new(1.0f32.to_bits()),
            peak: AtomicU32::new(0),
            layout: AtomicU32::new(0),
            sounding: AtomicU32::new(0),
            dropped: AtomicU32::new(0),
            dropped_said: AtomicU32::new(0),
            starved: AtomicU32::new(0),
            starved_said: AtomicU32::new(0),
            fed: AtomicU32::new(0),
            cycle: AtomicU32::new(0),
            rate: rate as usize,
            #[cfg(test)]
            given: AtomicBool::new(false),
            bed: Mutex::new(None),
        }
    }

    /// Say in the log what the data thread has only counted, as it must not wait for a log. The first
    /// of either and then one in two hundred: a clock that runs away from the other, or a stream that
    /// has stopped, would otherwise say so sixty times a second.
    fn complain(&self) {
        let more = |count: &AtomicU32, said: &AtomicU32| {
            let now = count.load(Ordering::Relaxed);
            let before = said.load(Ordering::Relaxed);
            let much = now != before && (before == 0 || now.wrapping_sub(before) >= 200);
            if much {
                said.store(now, Ordering::Relaxed);
            }
            much
        };
        if more(&self.dropped, &self.dropped_said) {
            log::warn!("spatial audio: a window is producing faster than the glasses consume");
        }
        if more(&self.starved, &self.starved_said) {
            log::warn!("spatial audio: a window's sound ran dry; this is what a stutter sounds like");
        }
    }

    /// It is rendered by this from now on, of so many channels.
    fn is_heard_with(&self, head: Arc<dyn Spatialise>, layout: Layout, rate: u32) {
        let directness = lock(&self.directness).this;
        let render = Binaural::new(layout, Box::new(head), directness, rate);
        *lock(&self.render) = Left { new: true, this: Some(render) };
    }

    /// More of its sound is to be heard, as it was rendered in one go.
    fn is_given(&self, sound: &[f32]) {
        self.fed.fetch_add(1, Ordering::Relaxed);
        self.cycle.store(sound.len() as u32 / 2, Ordering::Relaxed);
        if self.queue.write(sound) > 0 {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// There is nothing of it to be heard.
    fn is_silent(&self) {
        self.peak.store(0, Ordering::Relaxed);
        self.sounding.store(0, Ordering::Relaxed);
    }

    fn status(&self) -> Status {
        Status {
            layout: layout_from_code(self.layout.load(Ordering::Relaxed)),
            sounding: layout_from_code(self.sounding.load(Ordering::Relaxed)),
            peak: f32::from_bits(self.peak.load(Ordering::Relaxed)),
            muted: self.muted.load(Ordering::Relaxed),
            gain: f32::from_bits(self.gain.load(Ordering::Relaxed)),
        }
    }
}

fn layout_code(layout: Layout) -> u32 {
    match layout {
        Layout::Mono => 1,
        Layout::Stereo => 2,
        Layout::Surround51 => 3,
        Layout::Surround71 => 4,
        Layout::Surround714 => 5,
        Layout::Surround514 => 6,
    }
}

fn layout_from_code(code: u32) -> Option<Layout> {
    Some(match code {
        1 => Layout::Mono,
        2 => Layout::Stereo,
        3 => Layout::Surround51,
        4 => Layout::Surround71,
        5 => Layout::Surround714,
        6 => Layout::Surround514,
        _ => return None,
    })
}

/// The sink a recording's surround track is mixed in: every window's sound, placed on 7.1.4
/// speakers rather than in two ears, summed by PipeWire exactly as their stereo is summed on
/// its way to the glasses. Present only while recording.
pub const SURROUND_SINK: &str = "spatiand.recording.surround";

/// Channels in the surround track: 7.1.4.
pub const BED_CHANNELS: usize = 12;

/// The head that every window's sound is heard with. It is opened once, as the engine starts, by a thread of its own:
/// until it is there no window has any sound, so a first one that had to wait for it was heard without its beginning.
struct TheHead {
    rate: u32,
    head: Mutex<Opened>,
}

enum Opened {
    /// Not yet, and these wait for it.
    Awaited(Vec<(Weak<SlotState>, Layout)>),
    /// It is there.
    As(Arc<dyn Spatialise>),
}

impl TheHead {
    fn opens(head: Head, rate: u32) -> Arc<TheHead> {
        let the = Arc::new(TheHead { rate, head: Mutex::new(Opened::Awaited(Vec::new())) });
        let opens = the.clone();
        if let Err(e) = std::thread::Builder::new().name("spatial-head".into()).spawn(move || opens.is(head.open(rate))) {
            log::warn!("spatial audio: no thread to open the head: {e}");
            the.is(head.open(rate));
        }
        the
    }

    fn is(&self, head: Arc<dyn Spatialise>) {
        let mut now = lock(&self.head);
        if let Opened::Awaited(windows) = std::mem::replace(&mut *now, Opened::As(head.clone())) {
            windows.iter().filter_map(|(state, layout)| Some((state.upgrade()?, *layout))).for_each(|(state, layout)| state.is_heard_with(head.clone(), layout, self.rate));
        }
    }

    /// Have this window's sound, of these channels, rendered from the start: at once, or as soon as there is a head.
    fn renders(&self, state: &Arc<SlotState>, layout: Layout) {
        match &mut *lock(&self.head) {
            Opened::Awaited(windows) => windows.push((Arc::downgrade(state), layout)),
            Opened::As(head) => state.is_heard_with(head.clone(), layout, self.rate),
        }
    }
}

/// The audio engine: a PipeWire connection, and one sink per window that makes a sound.
pub struct Engine {
    client: Option<Arc<Client>>,
    rate: u32,
    head: Arc<TheHead>,
    kept: Mutex<Kept>,
}

/// What the engine has made.
struct Kept {
    nodes: HashMap<Slot, Node>,
    directness: Directness,
    /// The recording's mixing sink, while recording: see [`SURROUND_SINK`].
    surround: Option<Stream>,
}

/// One window's: a stream is in the graph for as long as it is held here.
struct Node {
    state: Arc<SlotState>,
    _sink: Option<Stream>,
    _out: Option<Stream>,
    /// The surround sound going out to [`SURROUND_SINK`], while recording.
    bed: Option<Stream>,
}

impl Engine {
    /// Start the engine.
    ///
    /// Whether PipeWire could be reached is reported in the log rather than here, because a
    /// desktop with no sound server should still be a working desktop; and it is reached as soon
    /// as there is one.
    pub fn start(rate: u32, head: Head, directness: Directness) -> Engine {
        Engine::over(connection(), rate, head, directness)
    }

    fn over(client: Option<Arc<Client>>, rate: u32, head: Head, directness: Directness) -> Engine {
        log::info!("spatial audio: running at {rate} Hz");
        Engine { client, rate, head: TheHead::opens(head, rate), kept: Mutex::new(Kept { nodes: HashMap::new(), directness, surround: None }) }
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn state(&self, slot: Slot) -> Option<Arc<SlotState>> {
        self.kept().nodes.get(&slot).map(|node| node.state.clone())
    }

    /// Give a window somewhere to play.
    ///
    /// The sink appears in the audio graph named [`sink_name`]; an app launched with
    /// [`routing_env`] will find it.
    /// `width` is how many channels the sink offers, and it is a decision about the app that
    /// will play into it rather than about the machine — see [`Width`].
    pub fn open(&self, slot: Slot, width: Width) {
        let mut kept = self.kept();
        let kept = &mut *kept;
        if kept.nodes.contains_key(&slot) {
            return;
        }
        let state = Arc::new(SlotState::new(kept.directness, self.rate));
        // Before anything plays into it, or the beginning of that would be lost.
        self.head.renders(&state, width.layout());
        let node = kept.nodes.entry(slot).or_insert(Node {
            _sink: self.client.as_ref().map(|client| open_sink(client, slot, self.rate, self.head.clone(), width.layout(), state.clone())),
            _out: self.client.as_ref().map(|client| open_out(client, slot, self.rate, state.clone())),
            state,
            bed: None,
        });
        // A window opened while recording joins the surround track at once.
        if kept.surround.is_some() {
            self.start_bed(slot, node);
        }
    }

    /// Take a window's sink away, when the window has gone.
    pub fn close(&self, slot: Slot) {
        self.kept().nodes.remove(&slot);
    }

    /// Say where a window's sound is now. Called every frame; cheap when nothing has moved.
    pub fn aim(&self, slot: Slot, speakers: Vec<Speaker>, off_axis: f64) {
        let Some(state) = self.state(slot) else { return };
        *lock(&state.aim) = Left { new: true, this: (speakers, off_axis) };
        state.complain();
    }

    pub fn set_gain(&self, slot: Slot, gain: f32) {
        if let Some(state) = self.state(slot) {
            state.gain.store(gain.clamp(0.0, 4.0).to_bits(), Ordering::Relaxed);
        }
    }

    pub fn set_muted(&self, slot: Slot, muted: bool) {
        if let Some(state) = self.state(slot) {
            state.muted.store(muted, Ordering::Relaxed);
        }
    }

    pub fn set_directness(&self, directness: Directness) {
        let mut kept = self.kept();
        kept.directness = directness;
        for node in kept.nodes.values() {
            *lock(&node.state.directness) = Left { new: true, this: directness };
        }
    }

    /// Start or stop the recording's surround track.
    ///
    /// With a ring, every window renders its sound a second time, onto the 7.1.4 speakers of
    /// [`crate::stage::BED`], and [`SURROUND_SINK`] mixes them into `into` as interleaved
    /// twelve-channel frames. With `None` all of that goes away, and a window costs what it
    /// did before. The binaural path is not touched either way.
    pub fn record(&self, into: Option<Arc<Ring>>) {
        let mut kept = self.kept();
        // A recording that was never stopped -- its displays rebuilt under it -- is replaced
        // rather than kept: its ring belongs to a file that is finished.
        for node in kept.nodes.values_mut() {
            *lock(&node.state.bed) = None;
            node.bed = None;
        }
        let had = kept.surround.take().is_some();
        // What has no window plays into it itself: see `player.rs`. Each recording has a number of its own.
        static RECORDINGS: AtomicU32 = AtomicU32::new(0);
        let (Some(client), Some(into)) = (&self.client, into) else {
            RECORDING.store(0, Ordering::Relaxed);
            if had {
                log::info!("spatial audio: the surround track stopped");
            }
            return;
        };
        kept.surround = Some(open_surround(client, self.rate, into));
        RECORDING.store(1 + RECORDINGS.fetch_add(1, Ordering::Relaxed), Ordering::Relaxed);
        for (slot, node) in &mut kept.nodes {
            self.start_bed(*slot, node);
        }
        log::info!("spatial audio: recording the surround track");
    }

    /// Send a window's surround sound to [`SURROUND_SINK`], for as long as the node holds it.
    fn start_bed(&self, slot: Slot, node: &mut Node) {
        let Some(client) = &self.client else { return };
        let (ring, copy) = beside(BED_CHANNELS);
        let name = format!("{}.surround", sink_name(slot));
        node.bed = Some(play_beside(client, &name, "Spatiand window, for the recording", crate::stage::BED, copy));
        *lock(&node.state.bed) = Some(ring);
    }

    /// What a window's sound is doing, for the shell to show. `None` if it has no sink.
    pub fn status(&self, slot: Slot) -> Option<Status> {
        self.kept().nodes.get(&slot).map(|node| node.state.status())
    }

    /// Every window currently making a sound, loudest first.
    pub fn sounding(&self, floor: f32) -> Vec<(Slot, Status)> {
        let mut out: Vec<(Slot, Status)> =
            self.kept().nodes.iter().map(|(k, node)| (*k, node.state.status())).filter(|(_, s)| s.peak >= floor).collect();
        out.sort_by(|a, b| b.1.peak.total_cmp(&a.1.peak));
        out
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // A recording's sink goes with it, whether or not it was stopped first.
        if self.kept().surround.is_some() {
            RECORDING.store(0, Ordering::Relaxed);
        }
    }
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(|e| e.into_inner())
}

/// Where each channel of a layout is, in its order.
pub(crate) fn positions(layout: Layout) -> Vec<u32> {
    layout.channels().iter().map(|channel| spa_position(*channel)).collect()
}

/// How many frames are rendered at once: a longer block, which no graph asks for as a rule, in parts.
const BLOCK: usize = 4096;

/// What the data thread has of a window's sink.
struct Renders {
    state: Arc<SlotState>,
    render: Option<Binaural>,
    /// Whether that has been told where the sound is.
    aimed: bool,
    output: Vec<f32>,
    bed_output: Vec<f32>,
}

impl Renders {
    fn of(state: Arc<SlotState>) -> Renders {
        Renders { state, render: None, aimed: false, output: vec![0.0; BLOCK * 2], bed_output: vec![0.0; BLOCK * BED_CHANNELS] }
    }

    /// What the app has just played.
    fn takes(&mut self, sound: &[f32]) {
        let state = &self.state;
        #[cfg(test)]
        state.given.fetch_or(sound.iter().any(|sample| *sample != 0.0), Ordering::Relaxed);
        // Whatever is new, if whoever writes it is not in the middle of that: see the top.
        if let Ok(mut left) = state.render.try_lock() {
            if std::mem::take(&mut left.new) {
                std::mem::swap(&mut left.this, &mut self.render);
                self.aimed = false;
            }
        }
        let Some(render) = self.render.as_mut() else { return };
        if let Ok(mut left) = state.aim.try_lock() {
            // What is new begins where the last one was: that is said once, however often there is another.
            if std::mem::take(&mut left.new) || !self.aimed {
                render.aim(&left.this.0, left.this.1);
                self.aimed = !left.this.0.is_empty();
            }
        }
        if let Ok(mut left) = state.directness.try_lock() {
            if std::mem::take(&mut left.new) {
                render.set_directness(left.this);
            }
        }
        render.set_gain(f32::from_bits(state.gain.load(Ordering::Relaxed)));
        render.set_muted(state.muted.load(Ordering::Relaxed));

        let channels = render.layout().count();
        let bed = state.bed.try_lock().ok();
        for input in sound.chunks(BLOCK * channels) {
            let frames = input.len() / channels;
            let output = &mut self.output[..frames * 2];
            render.render(input, output);
            if let Some(bed) = bed.as_deref().and_then(Option::as_ref) {
                let output = &mut self.bed_output[..frames * BED_CHANNELS];
                render.render_bed(input, output);
                bed.write(output);
            }
            state.is_given(output);
        }
        state.peak.store(render.peak().to_bits(), Ordering::Relaxed);
        state.sounding.store(render.sounding_layout().map(layout_code).unwrap_or(0), Ordering::Relaxed);
    }
}

/// The sink the app plays into.
///
/// `Audio/Sink` is what makes this a device as far as every application is concerned, so
/// nothing has to be taught about any of this. It is deliberately not a candidate for the
/// machine's default sink: a window's sink is for that window's app, and anything that
/// landed here by accident would be placed at a window it has nothing to do with.
fn open_sink(client: &Client, slot: Slot, rate: u32, head: Arc<TheHead>, width: Layout, state: Arc<SlotState>) -> Stream {
    let name = sink_name(slot);
    let properties = [
        ("media.class", "Audio/Sink"),
        ("node.name", name.as_str()),
        ("node.description", SINK_DESCRIPTION),
        ("node.virtual", "true"),
        // The sink is as wide as the widest thing we can place, and an app narrower than
        // that must be left alone rather than spread to fill it. Without this PipeWire
        // helpfully upmixes a stereo song into twelve speakers, and what then gets placed
        // is its idea of a surround mix rather than the two channels the app sent -- the
        // opposite of keeping the stereo. Silent channels cost nothing downstream, so the
        // one wide sink serves a song and a film equally.
        ("channelmix.upmix", "false"),
    ];
    let mut renders = Renders::of(state.clone());
    let told = {
        let name = name.clone();
        // What it is rendered as.
        let mut rendered = width;
        move |now| match now {
            State::There => log::info!("spatial audio: opened {name}"),
            State::Channels(channels) => {
                // What the app actually settled on, which need not be what was offered: to render
                // stereo as though it were 7.1 would read six channels of somebody else's memory.
                let Some(layout) = Layout::from_count(channels) else {
                    log::warn!("spatial audio: {channels} channels is not a layout we can place");
                    return;
                };
                log::info!("spatial audio: a window's app is sending {layout:?}");
                state.layout.store(layout_code(layout), Ordering::Relaxed);
                if std::mem::replace(&mut rendered, layout) != layout {
                    head.renders(&state, layout);
                }
            }
            State::Gone | State::Failed(_) => {
                if let State::Failed(why) = now {
                    log::warn!("spatial audio: no {name}: {why}");
                }
                // Neither of its two streams runs now. What was left in between would be heard behind
                // everything from here on.
                state.queue.clear();
                state.is_silent();
                // Nor is the end of that to be heard in what comes next.
                head.renders(&state, rendered);
            }
        }
    };
    client.records(&Wish { name: &name, properties: &properties, rate, positions: &positions(width) }, move |sound: &[f32]| renders.takes(sound), told)
}

/// The stereo that comes back out, into whatever the glasses are.
fn open_out(client: &Client, slot: Slot, rate: u32, state: Arc<SlotState>) -> Stream {
    let name = format!("{}.out", sink_name(slot));
    let properties = [("media.role", "Music"), ("node.name", name.as_str()), ("node.description", "Spatiand window, placed")];
    client.plays(&Wish { name: &name, properties: &properties, rate, positions: &positions(Layout::Stereo) }, Placed { state, last_fed: 0, nothing: 0 }, failed(name.clone()))
}

/// What the output is given of a window's sound.
struct Placed {
    state: Arc<SlotState>,
    /// The value of `SlotState::fed` at the last output cycle, so this one can tell whether
    /// the app has produced anything since. A queue that runs dry while nothing is being put
    /// into it is a silent window, not a fault.
    last_fed: u32,
    /// For how many frames there has been nothing, nor anything new.
    nothing: usize,
}

impl Fills<f32> for Placed {
    fn fill(&mut self, out: &mut [f32]) {
        let state = &self.state;
        // The two sides may be run by two sound cards, and an output may stand still: the application's by the
        // microphone's card, say, and the output by the glasses'. What gathers here by that would put the sound off
        // for as long as it plays.
        let (here, asked) = (state.queue.available() / 2, out.len() / 2);
        let at_a_time = asked.max(state.cycle.load(Ordering::Relaxed) as usize);
        let cushion = Cushion::of(FROM_HERE_MS, state.rate);
        let too_old = Cushion { ahead: cushion.ahead.max(at_a_time), most: cushion.most + 2 * at_a_time }.too_old(here);
        state.queue.skip(too_old * 2);
        // Short reads come back as silence rather than as a stall: making the
        // sound card wait would take out every other window's audio too.
        let short = state.queue.read(out);
        let fed = state.fed.load(Ordering::Relaxed);
        if short == 0 || fed != self.last_fed {
            self.nothing = 0;
            state.starved.fetch_add(u32::from(short > 0), Ordering::Relaxed);
        } else {
            // One that has stopped hands over nothing, not even silence, and what was said of its last piece would be
            // said for as long as its window is there.
            self.nothing = self.nothing.saturating_add(asked);
            if self.nothing >= state.rate / 10 {
                state.is_silent();
            }
        }
        self.last_fed = fed;
    }
}

/// The sink every window's surround stream plays into, which hands the mix to `into`.
///
/// Always processed, even with nothing playing into it, so the recording's surround track runs
/// at the audio clock's pace through the silences too rather than stopping and starting.
fn open_surround(client: &Client, rate: u32, into: Arc<Ring>) -> Stream {
    let properties = [
        ("media.class", "Audio/Sink"),
        ("node.name", SURROUND_SINK),
        ("node.description", "Spatiand recording (7.1.4)"),
        ("node.virtual", "true"),
        ("node.always-process", "true"),
        // Not a place for anything else's sound to end up.
        ("priority.session", "0"),
        ("channelmix.upmix", "false"),
    ];
    let take = move |sound: &[f32]| {
        into.write(sound);
    };
    client.records(&Wish { name: SURROUND_SINK, properties: &properties, rate, positions: &positions(crate::stage::BED) }, take, failed(SURROUND_SINK.into()))
}

/// Says in the log why a stream is not there, if it is not.
fn failed(name: String) -> impl FnMut(State) + Send {
    move |now| {
        if let State::Failed(why) = now {
            log::warn!("spatial audio: no {name}: {why}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spatiand_pipewire::made_up::{PipeWire, LONG};

    /// What is heard of a window: one ear and the other, as the glasses are given them.
    struct Heard(Arc<Mutex<Vec<f32>>>, #[allow(dead_code)] Stream);

    impl Heard {
        fn of(client: &Client) -> Heard {
            let heard: Arc<Mutex<Vec<f32>>> = Arc::default();
            let hears = heard.clone();
            let properties = [("node.name", "ears"), ("node.autoconnect", "false")];
            let wish = Wish { name: "ears", properties: &properties, rate: 48_000, positions: &positions(Layout::Stereo) };
            Heard(heard, client.records(&wish, move |sound: &[f32]| lock(&hears).extend(sound), |_| {}))
        }

        /// How loud each ear is, over the first quarter of a second in which there is a sound in either, from now.
        fn loud(&self) -> (f32, f32) {
            lock(&self.0).clear();
            let end = std::time::Instant::now() + LONG;
            loop {
                assert!(std::time::Instant::now() < end, "nothing is heard");
                std::thread::sleep(std::time::Duration::from_millis(20));
                let heard = lock(&self.0);
                let from = heard.iter().position(|sample| *sample != 0.0).unwrap_or(heard.len());
                if heard.len() - from > 24_000 {
                    let loud = |ear: usize| heard[from..].iter().skip((ear + from) % 2).step_by(2).fold(0.0, |loud: f32, sample| loud.max(sample.abs()));
                    return (loud(0), loud(1));
                }
            }
        }
    }

    #[test]
    fn a_window_is_heard_from_where_it_is_and_again_when_pipewire_is_back() {
        let Some(mut made) = PipeWire::made_up() else { return };
        let engine = Engine::over(Client::start(made.options()).ok().map(Arc::new), 48_000, Head::Reasoned, Directness::SPATIAL);
        engine.open(7, Width::Stereo);
        let place = |yaw: f64| {
            let stage = crate::stage::Stage { yaw: yaw.to_radians(), pitch: 0.0, half_width: 14f64.to_radians() };
            engine.aim(7, crate::stage::place(Layout::Stereo, &stage, glam::DQuat::IDENTITY), yaw.to_radians().abs());
        };
        place(90.0);
        let client = Client::start(made.options()).expect("a thread");
        // An application that plays the same on both sides.
        let mut at = 0u32;
        let plays = move |out: &mut [f32]| {
            for frame in out.chunks_mut(2) {
                at += 1;
                frame.fill((at as f32 * 0.05).sin() * 0.5);
            }
        };
        let properties = [("node.name", "app")];
        let _app = client.plays(&Wish { name: "app", properties: &properties, rate: 48_000, positions: &positions(Layout::Stereo) }, plays, |_| {});
        let ears = Heard::of(&client);
        let join = |made: &PipeWire| {
            for ear in ["FL", "FR"] {
                made.join(&format!("app:output_{ear}"), &format!("spatiand.window.7:playback_{ear}"));
                made.join(&format!("spatiand.window.7.out:output_{ear}"), &format!("ears:input_{ear}"));
            }
        };
        join(&made);
        let (left, right) = ears.loud();
        assert!(left > right * 1.3, "on the left: {left} and {right}");
        assert_eq!(engine.status(7).expect("it has a sink").sounding, Some(Layout::Stereo));

        made.stop();
        made.start();
        join(&made);
        let (left, right) = ears.loud();
        assert!(left > right * 1.3, "on the left still, with nothing said again: {left} and {right}");
        place(-90.0);
        std::thread::sleep(std::time::Duration::from_millis(300));
        let (left, right) = ears.loud();
        assert!(right > left * 1.3, "on the right now: {left} and {right}");
        engine.set_muted(7, true);
        std::thread::sleep(std::time::Duration::from_millis(500));
        lock(&ears.0).clear();
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(lock(&ears.0).iter().all(|sample| sample.abs() < 1e-3), "muted");
    }

    /// By which a room tells which of an application's windows its sound comes from, and shows that it does.
    #[test]
    fn a_window_whose_application_has_stopped_is_not_said_to_sound() {
        let Some(made) = PipeWire::made_up() else { return };
        let engine = Engine::over(Client::start(made.options()).ok().map(Arc::new), 48_000, Head::Reasoned, Directness::SPATIAL);
        engine.open(7, Width::Full);
        for ear in ["FL", "FR"] {
            made.join(&format!("spatiand.window.7.out:output_{ear}"), &format!("speaker:playback_{ear}"));
        }
        let client = Client::start(made.options()).expect("a thread");
        let properties = [("node.name", "app"), ("node.autoconnect", "false")];
        for unlinked in [true, false] {
            let app = client.plays(&Wish { name: "app", properties: &properties, rate: 48_000, positions: &positions(Layout::Stereo) }, |out: &mut [f32]| out.fill(0.5), |_| {});
            let ears = ["FL", "FR"].map(|ear| (format!("app:output_{ear}"), format!("spatiand.window.7:playback_{ear}")));
            // Again and again, as the one before it goes by the same name and may be there still.
            let join = || ears.iter().for_each(|(from, to)| _ = made.run("pw-link").args([from, to]).status().expect("pw-link"));
            let until = |what: &str, is: &dyn Fn(Status) -> bool| {
                let end = std::time::Instant::now() + LONG;
                while !is(engine.status(7).expect("it has a sink")) {
                    assert!(std::time::Instant::now() < end, "never {what}: {:?}, unlinked: {unlinked}", engine.status(7));
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            };
            until("heard", &|now| {
                join();
                now.peak == 0.5 && now.sounding == Some(Layout::Stereo)
            });
            // As one that is paused is, and one that has ended.
            if unlinked {
                ears.iter().for_each(|(from, to)| assert!(made.run("pw-link").args(["-d", from, to]).status().unwrap().success()));
            }
            drop(app);
            until("silent", &|now| now.peak == 0.0 && now.sounding.is_none());
            assert!(engine.sounding(0.001).is_empty());
        }
    }

    /// A window's sound, of which each frame says which it is, from one, handed over so many at a time and asked for so
    /// many at a time, for so many seconds, by a clock that is faster than the output's by so many parts in a million.
    /// How many frames are left out at a time, and how much later than it came the last of it is heard, at
    /// the most.
    fn queued(cycle: usize, asks: usize, faster: usize, seconds: usize, stands: std::ops::Range<usize>) -> (Vec<usize>, usize) {
        // Counted round, as a sample is exact only so far.
        const ROUND: usize = 8_000_000;
        let state = Arc::new(SlotState::new(Directness::PLAIN, 48_000));
        let mut plays = Placed { state: state.clone(), last_fed: 0, nothing: 0 };
        let (mut sent, mut last, mut jumps, mut latest) = (0usize, 0usize, Vec::new(), 0);
        let mut out = vec![0.0; asks * 2];
        for now in (0..seconds * 48_000).step_by(asks) {
            while sent + cycle <= now + (now as u64 * faster as u64 / 1_000_000) as usize {
                let sound: Vec<f32> = (sent + 1..=sent + cycle).flat_map(|n| [(n % ROUND + 1) as f32; 2]).collect();
                state.is_given(&sound);
                sent += cycle;
            }
            if stands.contains(&now) {
                continue;
            }
            plays.fill(&mut out);
            for frame in out.chunks_exact(2) {
                assert_eq!(frame[0], frame[1]);
                if frame[0] != 0.0 {
                    let on = (frame[0] as usize - 1 + ROUND - last % ROUND) % ROUND;
                    if on != 1 {
                        jumps.push(on - 1);
                    }
                    last += on;
                }
            }
            latest = latest.max(sent - last);
        }
        (jumps, latest)
    }

    #[test]
    fn a_windows_sound_is_whole_however_much_is_handed_over_and_asked_for_at_a_time() {
        for cycle in [64, 256, 480, 1024, 2048, 4096] {
            for asks in [64, 256, 480, 1024, 2048, 4096] {
                let (jumps, latest) = queued(cycle, asks, 0, 10, 0..0);
                assert_eq!(jumps, [], "{cycle} at a time, and {asks}");
                assert!(latest <= cycle.max(asks) + cycle, "{latest} frames late, {cycle} at a time, and {asks}");
            }
        }
    }

    /// The application's side is run by one sound card and the output's is another, as where the room listens through
    /// the Deck's microphone and is heard in the glasses.
    #[test]
    fn a_windows_sound_does_not_fall_behind_its_picture_for_a_clock_that_is_faster_or_an_output_that_stood_still() {
        for (cycle, asks) in [(256, 256), (1024, 1024), (1024, 256), (2048, 1024)] {
            // By a thousandth, for six minutes: as by a ten-thousandth, which such clocks are, in an hour.
            let (jumps, latest) = queued(cycle, asks, 1000, 360, 0..0);
            assert!(latest <= 5_760 + 2 * cycle.max(asks), "{} ms late, {cycle} at a time, and {asks}", latest / 48);
            assert!(jumps.len() <= 6, "cut {} times, {cycle} at a time, and {asks}", jumps.len());
            // Its output stood still for a third of a second.
            let (jumps, _) = queued(cycle, asks, 0, 4, 48_000..64_000);
            assert_eq!(jumps.len(), 1, "{jumps:?}");
            let left = 16_000 - jumps[0];
            assert!(left <= 1_440 + 2 * cycle.max(asks), "it is {} ms late from then on, {cycle} at a time, and {asks}", left / 48);
        }
    }

    /// What a window's first sound, of which the first tenth of a second is loud, comes to: how long after it was first
    /// asked for the first of it is heard, how much of that tenth, and how much of the sound was asked for before
    /// PipeWire handed any of it over, in milliseconds.
    fn begins(made: &PipeWire, client: &Client, engine: &Engine, slot: Slot) -> (u128, usize, usize) {
        let (sink, app, ears) = (sink_name(slot), format!("app{slot}"), format!("ears{slot}"));
        let stereo = positions(Layout::Stereo);
        let properties = [("node.name", &*ears), ("node.autoconnect", "false")];
        let heard: Arc<Mutex<(Option<std::time::Instant>, Vec<f32>)>> = Arc::default();
        let hears = heard.clone();
        let _ears = client.records(&Wish { name: &ears, properties: &properties, rate: 48_000, positions: &stereo }, move |sound: &[f32]| {
            let mut heard = lock(&hears);
            if heard.0.is_some() || sound.iter().any(|sample| *sample != 0.0) {
                heard.0.get_or_insert_with(std::time::Instant::now);
                heard.1.extend(sound);
            }
        }, |_| {});
        for ear in ["FL", "FR"] {
            made.join(&format!("{sink}.out:output_{ear}"), &format!("{ears}:input_{ear}"));
        }
        let asked: Arc<Mutex<Option<std::time::Instant>>> = Arc::default();
        let (first, mut at) = (asked.clone(), 0usize);
        let (lost, window) = (Arc::new(AtomicU32::new(0)), engine.state(slot).expect("it is open"));
        let before = lost.clone();
        let plays = move |out: &mut [f32]| {
            lock(&first).get_or_insert_with(std::time::Instant::now);
            if !window.given.load(Ordering::Relaxed) {
                before.store(at as u32, Ordering::Relaxed);
            }
            for frame in out.chunks_mut(2) {
                frame.fill((at as f32 * 0.13).sin() * if at < 4800 { 0.5 } else { 0.01 });
                at += 1;
            }
        };
        let properties = [("node.name", &*app)];
        let _app = client.plays(&Wish { name: &app, properties: &properties, rate: 48_000, positions: &stereo }, plays, |_| {});
        for ear in ["FL", "FR"] {
            made.join(&format!("{app}:output_{ear}"), &format!("{sink}:playback_{ear}"));
        }
        let end = std::time::Instant::now() + LONG;
        while lock(&heard).1.len() < 48_000 {
            assert!(std::time::Instant::now() < end, "nothing is heard");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let heard = lock(&heard);
        let loud = heard.1.chunks(96).filter(|ms| ms.iter().any(|sample| sample.abs() > 0.05)).count();
        let after = heard.0.expect("it is heard") - lock(&asked).expect("it was asked for");
        (after.as_millis(), loud, lost.load(Ordering::Relaxed) as usize / 48)
    }

    #[test]
    fn what_renders_a_sound_anew_is_told_where_it_is_with_its_first_cycle() {
        let state = Arc::new(SlotState::new(Directness::SPATIAL, 48_000));
        let mut renders = Renders::of(state.clone());
        let stage = crate::stage::Stage { yaw: 90f64.to_radians(), pitch: 0.0, half_width: 14f64.to_radians() };
        *lock(&state.aim) = Left { new: true, this: (crate::stage::place(Layout::Stereo, &stage, glam::DQuat::IDENTITY), 90f64.to_radians()) };
        let sound: Vec<f32> = (0..1024).flat_map(|at| [(at as f32 * 0.05).sin() * 0.5; 2]).collect();
        for time in 0..3 {
            // Where it is has not been said again.
            state.is_heard_with(Head::Reasoned.open(48_000), Layout::Stereo, 48_000);
            renders.takes(&sound);
            let mut heard = vec![0.0; 2048];
            state.queue.read(&mut heard);
            let loud = |ear: usize| heard.iter().skip(ear).step_by(2).fold(0.0, |loud: f32, sample| loud.max(sample.abs()));
            assert!(loud(0) > loud(1) * 1.3, "the time {time}: {} and {}", loud(0), loud(1));
        }
    }

    #[test]
    fn a_windows_first_sound_is_heard_whole_with_the_measured_head() {
        // Which takes a quarter of a second to open. Where the machine has none there is less to show.
        let Some(made) = PipeWire::made_up() else { return };
        let engine = Engine::over(Client::start(made.options()).ok().map(Arc::new), 48_000, Head::Measured, Directness::SPATIAL);
        let client = Client::start(made.options()).expect("a thread");
        let stage = crate::stage::Stage { yaw: 0.0, pitch: 0.0, half_width: 14f64.to_radians() };
        let sounds = |slot: Slot| {
            engine.open(slot, Width::Stereo);
            engine.aim(slot, crate::stage::place(Layout::Stereo, &stage, glam::DQuat::IDENTITY), 0.0);
            let begins = begins(&made, &client, &engine, slot);
            println!("window {slot}: heard after {} ms, and {} ms of the first 100; {} lost by PipeWire", begins.0, begins.1, begins.2);
            begins
        };
        // One that plays while it is still being opened is heard as soon as it is.
        sounds(7);
        // PipeWire may ask the app for a cycle before what the app plays into is run, or is handed that: one of 11 ms in
        // about two hundred times with 1.6.2; nearly each time with 0.3.48, also where the sink was running already.
        // What was not handed over nobody can play; all that was is heard.
        let most = if spatiand_pipewire::usable().unwrap().starts_with("0.3.") { 43 } else { 11 };
        for slot in [8, 9] {
            let (after, loud, lost) = sounds(slot);
            assert!(after < 100 && loud + lost >= 95 && lost <= most, "window {slot}: heard after {after} ms, and {loud} ms of the first 100; {lost} lost by PipeWire");
        }
    }

    #[test]
    fn a_films_sound_is_written_as_it_is_heard_and_again_when_pipewire_is_back() {
        let Some(mut made) = PipeWire::made_up() else { return };
        let client = Arc::new(Client::start(made.options()).expect("a thread"));
        let mut at = 0u32;
        let plays = move |out: &mut [f32]| {
            for frame in out.chunks_exact_mut(2) {
                at = at % 100_000 + 1;
                (frame[0], frame[1]) = (at as f32 / 131_072.0, -(at as f32) / 131_072.0);
            }
        };
        let properties = [("node.name", "film"), ("node.autoconnect", "false")];
        let _film = client.plays(&Wish { name: "film", properties: &properties, rate: 48_000, positions: &positions(Layout::Stereo) }, plays, |_| {});
        let ring = Arc::new(Ring::of(96_000, 2));
        let track = Track::over(client.clone(), Recorded::Sink("speaker"), 2, ring.clone()).expect("a track");
        for _ in 0..2 {
            // As the session manager joins them: into the output, and from what that is given.
            for side in ["FL", "FR"] {
                made.join(&format!("film:output_{side}"), &format!("speaker:playback_{side}"));
                made.join(&format!("speaker:monitor_{side}"), &format!("spatiand.recording:input_{side}"));
            }
            let end = std::time::Instant::now() + LONG;
            let (mut whole, mut last) = (0, 0i64);
            let mut frames = vec![0.0; 960];
            while whole < 24_000 {
                assert!(std::time::Instant::now() < end, "{whole} frames of it are recorded");
                if ring.available() < frames.len() {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    continue;
                }
                ring.read(&mut frames);
                for frame in frames.chunks_exact(2) {
                    let is = (frame[0] * 131_072.0).round() as i64;
                    // Joined one side after the other: whole from where both are.
                    whole = if is > 0 && is == last % 100_000 + 1 && frame[1] == -frame[0] { whole + 1 } else { 0 };
                    last = is;
                }
            }
            made.stop();
            std::thread::sleep(std::time::Duration::from_millis(100));
            ring.clear();
            made.start();
        }
        drop(track);
        // Its ring is let go of with it, once the connection has ended it.
        let end = std::time::Instant::now() + LONG;
        while Arc::strong_count(&ring) > 1 {
            assert!(std::time::Instant::now() < end, "it is still held");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// A session manager has a stream that was joined to the default output, by its own wish, follow the default one from
    /// then on; and one that would have no other than its own it ended for that.
    #[test]
    fn a_windows_sound_is_recorded_where_its_sink_is_the_default_output_and_where_it_comes_later() {
        let Some(made) = PipeWire::managed() else { return };
        let client = Arc::new(Client::start(made.options()).expect("a thread"));
        let tone = |name: &'static str, into: &'static str| {
            let properties = [("node.name", name), ("target.object", into)];
            client.plays(&Wish { name, properties: &properties, rate: 48_000, positions: &positions(Layout::Stereo) }, |out: &mut [f32]| out.fill(0.25), |_| {})
        };
        let recorded = |ring: &Ring, what: &str| {
            let end = std::time::Instant::now() + LONG;
            let (mut frames, mut whole) = (vec![0.0; 960], 0);
            while whole < 24_000 {
                assert!(std::time::Instant::now() < end, "{what}: {whole} frames are recorded");
                if ring.available() < frames.len() {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    continue;
                }
                ring.read(&mut frames);
                whole = if frames.iter().all(|sample| *sample == 0.25) { whole + 480 } else { 0 };
            }
        };
        let ring = || Arc::new(Ring::of(96_000, 2));
        // There is one output, which is the default therefore.
        let _tone = tone("tone", "speaker");
        let (of_default, of_later) = (ring(), ring());
        let _default = Track::over(client.clone(), Recorded::Sink("speaker"), 2, of_default.clone()).expect("a track");
        recorded(&of_default, "of the default output");
        // One that is not there yet, as when PipeWire has just been started again.
        let _later = Track::over(client.clone(), Recorded::Sink("later"), 2, of_later.clone()).expect("a track");
        std::thread::sleep(std::time::Duration::from_millis(1500));
        assert_eq!(of_later.available(), 0, "it hears another output");
        let sink = [("media.class", "Audio/Sink"), ("node.name", "later")];
        let _sink = client.records(&Wish { name: "later", properties: &sink, rate: 48_000, positions: &positions(Layout::Stereo) }, |_: &[f32]| {}, |_| {});
        let _tone = tone("another tone", "later");
        recorded(&of_later, "of one that came later");
    }

    /// How loud each piece of a sound is that something was heard in, by what is heard of the cues, with silence between.
    fn heard_of(ears: &Heard, sounds: usize) -> Vec<Vec<f32>> {
        let end = std::time::Instant::now() + LONG;
        loop {
            std::thread::sleep(std::time::Duration::from_millis(20));
            let heard: Vec<f32> = lock(&ears.0).iter().step_by(2).copied().collect();
            let mut pieces: Vec<Vec<f32>> = vec![vec![]];
            let mut quiet = 0;
            for sample in heard {
                quiet = if sample == 0.0 { quiet + 1 } else { 0 };
                let last = pieces.last_mut().expect("there is one");
                if quiet == 0 || (!last.is_empty() && quiet < 48) {
                    last.push(sample);
                } else if !last.is_empty() {
                    pieces.push(vec![]);
                }
            }
            if pieces.len() > sounds {
                pieces.pop();
                return pieces;
            }
            assert!(std::time::Instant::now() < end, "{} of {sounds} are heard", pieces.len() - 1);
        }
    }

    /// Until there is an output for the cues, or is none.
    fn output_is(there: bool, cues: &Cues) {
        let end = std::time::Instant::now() + LONG;
        while cues.sound.away.load(Ordering::Acquire) == there {
            assert!(std::time::Instant::now() < end, "{}", if there { "no output is made" } else { "the output does not go" });
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// Have the ears at the speaker, hearing it already: the cues are to be joined to an output that runs. Ears that are
    /// joined to them alone start with them, and on a slow machine missed their first cycle, and a click with it.
    fn hears_the_speaker(made: &PipeWire, ears: &Heard) {
        lock(&ears.0).clear();
        made.join("speaker:monitor_FL", "ears:input_FL");
        let end = std::time::Instant::now() + LONG;
        while lock(&ears.0).is_empty() {
            assert!(std::time::Instant::now() < end, "the speaker is not heard");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// How many samples are heard of what was asked for before now. Silence cannot be waited for; but the cues are played
    /// one after another, so a sound of its own is asked for, and all that is heard once that has been is all there was.
    /// To be called with their output there: until then they keep the last alone.
    fn heard_before_a_new_one(cues: &Cues, ears: &Heard) -> usize {
        const NEW: f32 = 4000.0 / 32768.0;
        cues.play(&[4000; 432]);
        let end = std::time::Instant::now() + LONG;
        loop {
            let (new, others) = lock(&ears.0).iter().filter(|sample| **sample != 0.0).partition::<Vec<f32>, _>(|sample| **sample == NEW);
            if new.len() >= 432 {
                assert_eq!(new.len(), 432, "a new one");
                lock(&ears.0).clear();
                return others.len();
            }
            assert!(std::time::Instant::now() < end, "of a new one {} samples are heard, and {} of others", new.len(), others.len());
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    #[test]
    fn each_short_sound_is_heard_whole_and_the_output_sleeps_after_it() {
        let Some(mut made) = PipeWire::made_up() else { return };
        let client = Arc::new(Client::start(made.options()).expect("a thread"));
        let ears = Heard::of(&client);
        let cues = Cues::over(client.clone());
        let join = |made: &PipeWire| made.join("spatiand.cues:output_MONO", "ears:input_FL");
        join(&made);
        // Nine milliseconds, as the click of a key is, that has a beginning and an end.
        let click: Vec<i16> = (0..432).map(|at| 8000 - at).collect();
        let is_whole = |piece: &Vec<f32>| {
            let samples: Vec<i16> = piece.iter().take(432).map(|sample| (sample * 32768.0).round() as i16).collect();
            assert!(samples == click, "{} samples, from {:?} to {:?}", piece.len(), samples.first(), samples.last());
        };
        // While they are wanted, one is heard soon.
        cues.are_wanted(true);
        std::thread::sleep(std::time::Duration::from_millis(700));
        for _ in 0..12 {
            lock(&ears.0).clear();
            let asked = std::time::Instant::now();
            cues.play(&click);
            heard_of(&ears, 1).iter().for_each(is_whole);
            assert!(asked.elapsed() < std::time::Duration::from_millis(150), "{:?}", asked.elapsed());
        }
        // It sleeps once they are not, and one that nobody has announced is heard whole all the same.
        cues.are_wanted(false);
        for _ in 0..3 {
            std::thread::sleep(std::time::Duration::from_millis(800));
            lock(&ears.0).clear();
            let asked = cues.sound.asked.load(Ordering::Relaxed);
            std::thread::sleep(std::time::Duration::from_millis(100));
            // (0.3.48 has these ears hear silence meanwhile, by themselves.)
            assert_eq!(cues.sound.asked.load(Ordering::Relaxed), asked, "it does not rest");
            assert!(lock(&ears.0).iter().all(|sample| *sample == 0.0), "something is heard");
            cues.play(&click);
            heard_of(&ears, 1).iter().for_each(is_whole);
        }
        // What is asked for while there is no PipeWire is not heard as there is one again.
        made.stop();
        std::thread::sleep(std::time::Duration::from_millis(200));
        lock(&ears.0).clear();
        cues.play(&click);
        made.start();
        join(&made);
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(lock(&ears.0).iter().all(|sample| *sample == 0.0), "it comes late");
        lock(&ears.0).clear();
        cues.play(&click);
        heard_of(&ears, 1).iter().for_each(is_whole);
    }

    /// The very first sound comes before its output, which is made for it: the shutter of a picture taken as the room
    /// starts. It is heard; and what was asked for long before there is any PipeWire is not.
    #[test]
    fn a_short_sound_from_before_pipewire_was_met_is_heard_only_where_it_is_fresh() {
        let Some(mut made) = PipeWire::made_up() else { return };
        let hears = Arc::new(Client::start(made.options()).expect("a thread"));
        let ears = Heard::of(&hears);
        hears_the_speaker(&made, &ears);
        // Whether it is fresh when its output is there is the machine's doing: one that took longer, by a clock that
        // was started before the cues' and is read after it, has shown nothing, and there is another.
        let end = std::time::Instant::now() + LONG;
        loop {
            let cues = Cues::over(Arc::new(Client::start(made.options()).expect("a thread")));
            let asked = std::time::Instant::now();
            cues.play(&[8000; 432]);
            output_is(true, &cues);
            let took = asked.elapsed();
            made.join("spatiand.cues:output_MONO", "speaker:playback_FL");
            let heard = heard_before_a_new_one(&cues, &ears);
            if took < FRESH {
                assert_eq!(heard, 432, "the first of all, whose output was there after {took:?}");
                println!("the first of all had its output after {took:?}");
                break;
            }
            println!("one whose output was there only after {took:?}: {heard} samples of it are heard");
            assert!(heard == 0 || heard == 432, "{heard} samples of the first of all");
            assert!(std::time::Instant::now() < end, "no output is there within {FRESH:?}, the last after {took:?}");
            // The next is called the same, and is not to be taken for this one.
            drop(cues);
            let there = |made: &PipeWire| made.run("pw-link").arg("-o").stdout(std::process::Stdio::piped()).output().expect("pw-link").stdout;
            while String::from_utf8_lossy(&there(&made)).contains(CUES) {
                assert!(std::time::Instant::now() < end + LONG, "the output of cues that are gone stays");
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
        made.stop();
        let cues = Cues::over(Arc::new(Client::start(made.options()).expect("a thread")));
        for _ in 0..3 {
            cues.play(&[8000; 432]);
        }
        std::thread::sleep(FRESH + std::time::Duration::from_millis(150));
        made.start();
        hears_the_speaker(&made, &ears);
        output_is(true, &cues);
        made.join("spatiand.cues:output_MONO", "speaker:playback_FL");
        assert_eq!(heard_before_a_new_one(&cues, &ears), 0, "clicks of before are heard");
    }

    #[test]
    fn the_microphone_is_handed_on_whole_ten_milliseconds_at_a_time() {
        let Some(mut made) = PipeWire::made_up() else { return };
        let client = Arc::new(Client::start(made.options()).expect("a thread"));
        // Each sample is one more than the last, and never none.
        let mut at = 0i16;
        let speaks = move |out: &mut [i16]| {
            for sample in out {
                at = at % 30_000 + 1;
                *sample = at;
            }
        };
        let properties = [("node.name", "voice"), ("node.autoconnect", "false")];
        let _voice = client.plays(&Wish { name: "voice", properties: &properties, rate: 48_000, positions: &[position::MONO] }, speaks, |_| {});
        let (say, told) = std::sync::mpsc::channel();
        let handed_on = Box::new(move |sound: &[i16]| drop(say.send((std::time::Instant::now(), sound.to_vec()))));
        let capture = Capture::over(client.clone(), 48_000, 1, handed_on).expect("a thread");
        for _ in 0..2 {
            made.join("voice:output_MONO", "spatiand.microphone:input_MONO");
            let (began, mut last, mut longest) = (std::time::Instant::now(), None::<(std::time::Instant, i16)>, std::time::Duration::ZERO);
            for _ in 0..100 {
                let (when, sound) = told.recv_timeout(LONG).expect("it is recorded");
                assert_eq!(sound.len(), 480);
                for sample in sound {
                    let before = last.replace((when, sample));
                    // What was over of the last PipeWire's comes first; and this one's may begin with a silent cycle.
                    let begins = began.elapsed() < std::time::Duration::from_millis(100) && sample == 0;
                    let next = begins || before.is_none_or(|(_, before)| before == 0 || (i32::from(sample) - i32::from(before % 30_000) - 1).abs() <= 1);
                    assert!(next, "{before:?} and then {sample}");
                    longest = longest.max(before.map_or(longest, |(before, _)| when - before));
                }
            }
            println!("a second within {:?}, no piece later than {longest:?} after the one before", began.elapsed());
            // PipeWire is started again, and it goes on.
            made.stop();
            while told.recv_timeout(std::time::Duration::from_millis(300)).is_ok() {}
            made.start();
        }
        made.join("voice:output_MONO", "spatiand.microphone:input_MONO");
        told.recv_timeout(LONG).expect("it is recorded");
        drop(capture);
        while told.recv_timeout(LONG).is_ok() {}
        assert_eq!(told.recv_timeout(LONG).map(drop), Err(std::sync::mpsc::RecvTimeoutError::Disconnected), "its sink is let go of");
    }

    #[test]
    fn a_window_is_told_where_to_send_its_sound_in_both_languages() {
        // The whole stream-to-window matching problem, solved by inheritance rather than by
        // guessing afterwards. Worth a test because the format is a contract with an audio
        // server: a stray quote or brace silently stops routing without failing anything.
        //
        // Both, because an application picks its audio protocol without telling anyone, and
        // the one most desktop applications pick ignores the PipeWire variable entirely. This
        // was found the hard way -- a browser's sound went to the machine's default sink
        // while its window's own sink sat idle beside it.
        let env = routing_env(42);
        let get = |k: &str| {
            env.iter()
                .find(|(key, _)| key == k)
                .map(|(_, v)| v.clone())
                .unwrap_or_else(|| panic!("nothing set {k}"))
        };
        assert_eq!(
            get("PIPEWIRE_PROPS"),
            "{ target.object = \"spatiand.window.42\" }"
        );
        assert_eq!(get("PULSE_SINK"), "spatiand.window.42");
        assert_eq!(get("PULSE_SINK"), sink_name(42));
    }

    #[test]
    fn a_layout_survives_the_trip_through_an_atomic() {
        for layout in [
            Layout::Mono,
            Layout::Stereo,
            Layout::Surround51,
            Layout::Surround71,
            Layout::Surround714,
        ] {
            assert_eq!(layout_from_code(layout_code(layout)), Some(layout));
        }
        assert_eq!(layout_from_code(0), None, "nothing negotiated yet");
    }

    #[test]
    fn every_channel_has_a_distinct_place_in_the_audio_server() {
        // Two channels sharing a position is how somebody's surrounds end up where their
        // mains should be, and the audio server would accept it without a word.
        let mut seen = std::collections::HashSet::new();
        for layout in [Layout::Surround714, Layout::Surround51, Layout::Mono] {
            for channel in layout.channels() {
                let position = spa_position(*channel);
                assert!(
                    position > 2 || *channel == Channel::Mono,
                    "{channel:?} is unnamed"
                );
                assert!(
                    seen.insert((*channel, position)) || seen.contains(&(*channel, position)),
                    "{channel:?} moved"
                );
            }
        }
        let positions: std::collections::HashSet<u32> = Layout::Surround714
            .channels()
            .iter()
            .map(|c| spa_position(*c))
            .collect();
        assert_eq!(
            positions.len(),
            Layout::Surround714.count(),
            "two channels share a position"
        );
    }
}
