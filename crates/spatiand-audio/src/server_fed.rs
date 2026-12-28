//! The audio engine where sound is handed over rather than played into a sink: the Deck's
//! placing, on AAudio (Android) or Core Audio (the Mac) instead of PipeWire.
//!
//! On the Deck an application plays into a sink of its window's, and the engine renders what
//! arrives there binaurally -- a measured head through [`crate::hrtf`] when there is one,
//! [`crate::Panner`] when not -- and plays it out. On the Beam Pro there is no sink to play into:
//! a host's sound arrives over the network, the phone's own applications' is taken off its
//! speakers, and Spatiand's hand theirs over. So each of them is given to a [`Player`] instead,
//! and from there it is the Deck's path exactly -- the same [`Binaural`] renderer, aimed by the
//! same calls from the compositor, into a queue -- with one AAudio stream mixing the queues out to
//! whatever the phone is playing to. On the Mac it is the same: its own applications' sound is
//! tapped by the app.
//!
//! **Every sound has a player of its own**, with a renderer and a queue of its own, and one thread
//! at a time that hands it over. More than one may be heard in one window -- a film, and the blips
//! of the page around it -- as on the Deck each has a stream of its own into the window's sink.
//!
//! The interface is `server.rs`'s, so the compositor drives it unchanged. What differs between
//! the two platforms is only the device at the end, which is [`device`].

use std::collections::HashMap;
use std::sync::atomic::{fence, AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

#[cfg(target_os = "android")]
#[path = "out_aaudio.rs"]
mod device;
#[cfg(target_os = "macos")]
#[path = "out_coreaudio.rs"]
mod device;
/// Nothing: for the tests, which run on Linux and ask for the sound themselves.
#[cfg(target_os = "linux")]
mod device {
    use std::sync::atomic::{AtomicBool, Ordering};
    pub const NAME: &str = "nothing";
    /// Whether the output stands still, for the tests to see.
    pub static RESTS: AtomicBool = AtomicBool::new(false);
    pub struct Output;
    impl Output {
        pub fn xruns(&self) -> i32 {
            0
        }
        pub fn pause(&self) -> bool {
            RESTS.store(true, Ordering::SeqCst);
            true
        }
        pub fn resume(&self) -> bool {
            RESTS.store(false, Ordering::SeqCst);
            true
        }
    }
    pub fn open_output(_rate: u32, _device: i32) -> Option<Output> {
        RESTS.store(false, Ordering::SeqCst);
        Some(Output)
    }
    pub struct Capture;
}

use crate::cushion::{Cushion, Held, FROM_AFAR_MS, FROM_HERE_MS};
pub use crate::head::Head;
use crate::render::{Binaural, Directness};
use crate::ring::Ring;
use crate::stage::{Layout, Speaker};
use crate::Spatialise;

pub const ROUTING_ENV: &str = "PIPEWIRE_PROPS";
/// See `server.rs`; nothing is recorded here yet.
pub const SURROUND_SINK: &str = "spatiand.recording.surround";
pub const BED_CHANNELS: usize = 12;
pub const PULSE_ROUTING_ENV: &str = "PULSE_SINK";

/// A quarter of a second of stereo, as the Deck's queue.
const QUEUE_FRAMES: usize = 12_000;

/// How wide a window's sink should be. See `server.rs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Width {
    Stereo,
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

pub type Slot = u64;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Status {
    pub layout: Option<Layout>,
    pub sounding: Option<Layout>,
    pub peak: f32,
    pub muted: bool,
    /// This window's own volume: 1 as it comes.
    pub gain: f32,
}

pub const SINK_DESCRIPTION: &str = "Spatiand window";

pub fn sink_name(slot: Slot) -> String {
    format!("spatiand.window.{slot}")
}

/// The slot a sink name names, for the session, which knows windows' sinks by name.
pub fn slot_of_sink(name: &str) -> Option<Slot> {
    name.strip_prefix("spatiand.window.")?.parse().ok()
}

pub fn routing_env(slot: Slot) -> Vec<(String, String)> {
    let sink = sink_name(slot);
    vec![
        (ROUTING_ENV.to_string(), format!("{{ target.object = \"{sink}\" }}")),
        (PULSE_ROUTING_ENV.to_string(), sink),
    ]
}

/// One window: where its sound is heard from and how loud, whatever plays in it.
struct Window {
    aim: Mutex<Aim>,
    muted: AtomicBool,
    /// This window's own volume, as an f32's bits.
    gain: AtomicU32,
    closed: AtomicBool,
}

impl Window {
    /// Nothing of it is heard any more, nor what its players have in hand.
    fn closes(&self, slot: Slot) {
        self.closed.store(true, Ordering::Relaxed);
        // Either what a player is just handing over is seen here, or the player sees that its window has closed.
        fence(Ordering::SeqCst);
        for sound in playing_now().iter().filter(|sound| sound.slot.load(Ordering::Relaxed) == slot) {
            sound.queue.clear();
        }
    }
}

/// Where a window's speakers are.
#[derive(Default)]
struct Aim {
    /// How often it was said, so that each of its players takes it once.
    times: u64,
    speakers: Vec<Speaker>,
    off_axis: f64,
}

/// One player's sound, on its way from the player to the output.
struct Playing {
    /// The stereo waiting to go out, and beside it the same sound as 7.1.4 speakers before the HRTF,
    /// while a recording wants it; see [`record_surround`].
    queue: Held,
    /// How much of it is in hand while it plays: [`FROM_HERE_MS`] or [`FROM_AFAR_MS`].
    cushion: (usize, usize),
    /// The slot of the window it is heard at, or [`NOWHERE`].
    slot: AtomicU64,
    layout: AtomicU32,
    sounding: AtomicU32,
    peak: AtomicU32,
    /// Since when its player has gone.
    ended: OnceLock<Instant>,
}

/// No window's slot.
const NOWHERE: Slot = Slot::MAX;

/// What hands over one sound, on one thread at a time. It has a cushion of its own, whatever else sounds in the
/// same window, or in none: what two of them give is added together only as the output asks for it. So neither
/// waits for the other, and one that stops or is late makes no hole in the other.
pub struct Player {
    playing: Arc<Playing>,
    render: Option<Binaural>,
    /// Which window it was aimed at last, and which of its aims that was.
    aimed: Option<(Slot, u64)>,
    /// That aim.
    speakers: Vec<Speaker>,
}

impl Player {
    /// Of a sound that is to be handed over and whose window is not known yet, so many frames are worth keeping:
    /// the 120 ms that the cushion of one from here has room for.
    pub const WAITS: usize = 5_760;

    /// One for a sound that is made on this machine -- Spatiand's own applications', or another's that is taken
    /// off its speakers: it arrives like clockwork, and needs only a short wait before it is played. With more
    /// it would only be behind its picture.
    pub fn local() -> Player {
        Player::with(FROM_HERE_MS)
    }

    /// One for a sound from another computer, which waits longer, so that a late burst is not heard.
    pub fn from_afar() -> Player {
        Player::with(FROM_AFAR_MS)
    }

    fn with(cushion: (usize, usize)) -> Player {
        let playing = Arc::new(Playing {
            queue: Held::new(QUEUE_FRAMES, 2, SURROUND_CHANNELS),
            cushion,
            slot: AtomicU64::new(NOWHERE),
            layout: AtomicU32::new(0),
            sounding: AtomicU32::new(0),
            peak: AtomicU32::new(0),
            ended: OnceLock::new(),
        });
        now_playing(Some(playing.clone()));
        Player { playing, render: None, aimed: None, speakers: Vec::new() }
    }

    /// The next of it, interleaved 16-bit, `channels` of it: heard at this slot's window, or as it is
    /// where it has none, as a VR application's own mix. One whose window has closed is not heard, rather
    /// than heard unplaced in both ears.
    pub fn feed(&mut self, slot: Option<Slot>, pcm: &[i16], channels: usize) {
        let frames = pcm.len().checked_div(channels).unwrap_or(0);
        let window = slot.and_then(window);
        if frames == 0 || window.is_some() != slot.is_some() {
            return;
        }
        let input: Vec<f32> = pcm[..frames * channels].iter().map(|s| *s as f32 / 32768.0).collect();
        // The recording's surround: the same aim, as speakers instead of ears.
        let mut bed = SURROUND_ON.load(Ordering::Relaxed).then(|| vec![0.0f32; frames * SURROUND_CHANNELS]);
        let output = match slot.zip(window.as_deref()) {
            Some((slot, window)) => self.place(slot, window, &input, channels, bed.as_deref_mut()),
            None => {
                self.playing.slot.store(NOWHERE, Ordering::Relaxed);
                self.render = None;
                let stereo = unplaced(&input, channels);
                if let Some(bed) = &mut bed {
                    front_pair(&stereo, bed);
                }
                stereo
            }
        };
        self.playing.queue.write(&output, bed.as_deref());
        wanted();
        // It may have closed since: see [`Window::closes`].
        fence(Ordering::SeqCst);
        if window.is_some_and(|window| window.closed.load(Ordering::Relaxed)) {
            self.playing.queue.clear();
        }
    }

    /// Nothing more of it is heard, nor what is in hand: its window has closed.
    pub fn stop(&mut self) {
        self.playing.queue.clear();
    }

    /// The same as two ears hear it where the window is, and as the speakers round them do.
    fn place(&mut self, slot: Slot, window: &Window, input: &[f32], channels: usize, bed: Option<&mut [f32]>) -> Vec<f32> {
        let shared = shared();
        let layout = Layout::from_count(channels).unwrap_or(Layout::Stereo);
        let directness = *shared.directness.lock().unwrap();
        if self.render.as_ref().is_none_or(|r| r.layout() != layout) {
            log::info!("spatial audio: a window is sending {layout:?}");
            let head = shared.head.lock().unwrap().clone();
            self.render = Some(Binaural::new(layout, Box::new(head), directness, shared.rate.load(Ordering::Relaxed)));
            self.aimed = None;
        }
        let Some(render) = self.render.as_mut() else { return Vec::new() };
        if self.playing.slot.swap(slot, Ordering::Relaxed) != slot {
            render.changes_window();
        }
        if self.playing.queue.is_silent() {
            render.begins();
        }
        render.set_directness(directness);
        // Only copied under the lock: the room says with every picture where a window is, and is not to wait
        // until all the directions of a film have been looked up.
        let aimed = {
            let aim = window.aim.lock().unwrap();
            let new = aim.times > 0 && self.aimed != Some((slot, aim.times));
            if new {
                self.speakers.clone_from(&aim.speakers);
                self.aimed = Some((slot, aim.times));
            }
            new.then_some(aim.off_axis)
        };
        if let Some(off_axis) = aimed {
            render.aim(&self.speakers, off_axis);
        }
        render.set_gain(f32::from_bits(window.gain.load(Ordering::Relaxed)));
        render.set_muted(window.muted.load(Ordering::Relaxed));
        let mut output = vec![0.0f32; input.len() / channels * 2];
        render.render(input, &mut output);
        if let Some(bed) = bed {
            render.render_bed(input, bed);
        }
        self.playing.layout.store(layout_code(layout), Ordering::Relaxed);
        self.playing.sounding.store(render.sounding_layout().map(layout_code).unwrap_or(0), Ordering::Relaxed);
        self.playing.peak.store(render.peak().to_bits(), Ordering::Relaxed);
        output
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        // What it has given is still heard.
        let _ = self.playing.ended.set(Instant::now());
        now_playing(None);
    }
}

/// Every player's sound, as a list that is replaced and never changed.
type List = Arc<Vec<Arc<Playing>>>;

/// So the output always has one to play: where it cannot look, as somebody is at it, the one that it had.
#[derive(Default)]
struct Players {
    now: List,
    /// Those before it, for as long as anybody has them: the last of a list is let go of here, and never by
    /// the output, whose callback has no time to take one apart.
    before: Vec<List>,
}

fn playing_now() -> List {
    shared().playing.lock().unwrap_or_else(PoisonError::into_inner).now.clone()
}

/// Changes what the output plays: this is added, and what has ended is taken out, once it has been heard to
/// its end. Where there is no output to hear it, that is a second later.
fn now_playing(new: Option<Arc<Playing>>) {
    let over = |playing: &Playing| {
        playing.ended.get().is_some_and(|at| !playing.queue.waits() || at.elapsed() > Duration::from_secs(1))
    };
    let mut all = shared().playing.lock().unwrap_or_else(PoisonError::into_inner);
    let next = all.now.iter().filter(|playing| !over(playing)).cloned().chain(new).collect();
    let last = std::mem::replace(&mut all.now, Arc::new(next));
    all.before.push(last);
    // Nobody can come to have one of these again: only the list there is now is ever given out.
    let gone: Vec<_> = all.before.extract_if(.., |list| Arc::strong_count(list) == 1).collect();
    // The others may look again before what has gone is taken apart.
    drop(all);
    drop(gone);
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

/// Everything the engine shares with the session's sound threads and the device's callback.
struct Shared {
    slots: Mutex<HashMap<Slot, Arc<Window>>>,
    /// Every player's sound, changed as one comes or goes ([`now_playing`]), and looked at by the room with
    /// every picture. The output's callback waits for neither.
    playing: Mutex<Players>,
    /// The output's own, and so there for it whenever it asks.
    mixer: Mutex<Mixer>,
    /// The session's own short sounds -- the keyboard's click -- written only by its render
    /// thread, since a ring has one writer.
    cues: Ring,
    /// The session's sounds that a recording is not to have -- the shutter of a picture taken --
    /// mixed in after the recording's "what you heard" is taken. Written only by the render
    /// thread, as `cues`.
    cues_unrecorded: Ring,
    /// Where what is played goes as well, while a video is being recorded: "what you heard".
    /// Written only by AAudio's callback.
    heard: Mutex<Option<Arc<Ring>>>,
    /// Where one window's sound goes as well, as it is heard from where the window is, while
    /// that window alone is being recorded. Written only by the callback.
    one: Mutex<Option<(Slot, Arc<Ring>)>>,
    /// Where the 7.1.4 surround mix goes while a recording wants it. Written only by the callback.
    surround: Mutex<Option<Arc<Ring>>>,
    /// The one head that every sound is heard with, opened as the engine starts.
    ///
    /// To open a measured one takes a quarter of a second. Done as a sound's first piece comes, what comes
    /// meanwhile comes all at once after it, too late to be heard: the first fifth of a second of that sound,
    /// and all of a short one.
    head: Mutex<Arc<dyn Spatialise>>,
    directness: Mutex<Directness>,
    rate: AtomicU32,
    /// Where to play: the platform's audio device id, or 0 for wherever the system routes it.
    device: AtomicI32,
    /// The stream went away -- the device was unplugged -- or a new device was chosen.
    reopen: AtomicBool,
    running: AtomicBool,
}

fn shared() -> &'static Shared {
    static SHARED: OnceLock<Shared> = OnceLock::new();
    SHARED.get_or_init(|| {
        let playing = Players::default();
        Shared {
            slots: Mutex::new(HashMap::new()),
            mixer: Mutex::new(Mixer::new(playing.now.clone())),
            playing: Mutex::new(playing),
            cues: Ring::new(QUEUE_FRAMES * 2),
            cues_unrecorded: Ring::new(QUEUE_FRAMES * 2),
            heard: Mutex::new(None),
            one: Mutex::new(None),
            surround: Mutex::new(None),
            head: Mutex::new(Arc::new(crate::Panner::new(48_000))),
            directness: Mutex::new(Directness::default()),
            rate: AtomicU32::new(48_000),
            device: AtomicI32::new(0),
            reopen: AtomicBool::new(false),
            running: AtomicBool::new(false),
        }
    })
}

fn window(slot: Slot) -> Option<Arc<Window>> {
    shared().slots.lock().ok()?.get(&slot).cloned()
}

/// How loud a window is while it is open: nothing if it is muted, or else its own volume, which is 1 as it comes.
/// For whoever has no [`Engine`] at hand, on any thread.
pub fn level_of(slot: Slot) -> Option<f32> {
    let window = window(slot)?;
    let muted = window.muted.load(Ordering::Relaxed);
    Some(if muted { 0.0 } else { f32::from_bits(window.gain.load(Ordering::Relaxed)) })
}

/// A sound as it came, for two ears: the first two of its channels.
fn unplaced(input: &[f32], channels: usize) -> Vec<f32> {
    input.chunks_exact(channels).flat_map(|frame| [frame[0], frame[usize::from(channels > 1)]]).collect()
}

/// A stereo sound that has no place -- a VR application's own mix -- as the front pair of the surround, as it is.
fn front_pair(stereo: &[f32], bed: &mut [f32]) {
    for (speakers, pair) in bed.chunks_exact_mut(SURROUND_CHANNELS).zip(stereo.chunks_exact(2)) {
        speakers[0] += pair[0];
        speakers[1] += pair[1];
    }
}

/// Copy what the output plays, stereo at the engine's rate, into `into` from now on, or stop.
pub fn record_heard(into: Option<Arc<Ring>>) {
    *shared().heard.lock().unwrap() = into;
    wanted();
}

/// Copy what one window's slot plays -- stereo at the engine's rate, placed where the window
/// is, before anything else is mixed with it -- into the ring from now on, or stop: the sound of
/// a recording of that window alone. Silence while nothing plays in it.
pub fn record_slot(into: Option<(Slot, Arc<Ring>)>) {
    *shared().one.lock().unwrap() = into;
    wanted();
}

/// A short sound of the session's own, mono 16-bit at the engine's rate, played at once and
/// unplaced. From one thread only: the render loop's.
///
/// The same on the Deck (`server.rs`), where they are a stream of their own.
pub fn cue(pcm: &[i16]) {
    let stereo: Vec<f32> = pcm
        .iter()
        .flat_map(|s| {
            let v = *s as f32 / 32768.0;
            [v, v]
        })
        .collect();
    shared().cues.write(&stereo);
    wanted();
}

/// Whether short sounds may be wanted at any moment -- a keyboard that clicks is up: the output does not rest
/// meanwhile, so that a click after a pause in typing is not late by the time the output takes to play again
/// (88 to 103 ms on the Beam Pro, measured 2026-12-25), as the Deck's stream for them is kept awake.
pub fn cues_wanted(are: bool) {
    CUES_WANTED.store(are, Ordering::Relaxed);
    if are {
        wanted();
    }
}

static CUES_WANTED: AtomicBool = AtomicBool::new(false);

/// A short sound of the session's own that a recording is not to have -- the shutter, heard as a
/// picture is taken -- mono 16-bit at the engine's rate, played at once and unplaced, into the
/// output the room already has open. From one thread only: the render loop's.
pub fn cue_unrecorded(pcm: &[i16]) {
    let stereo: Vec<f32> = pcm
        .iter()
        .flat_map(|s| {
            let v = *s as f32 / 32768.0;
            [v, v]
        })
        .collect();
    shared().cues_unrecorded.write(&stereo);
    wanted();
}

/// Play to this audio device from now on -- the platform's own id for it -- or 0 for wherever
/// the system routes it.
pub fn set_output_device(id: i32) {
    let shared = shared();
    if shared.device.swap(id, Ordering::SeqCst) != id {
        shared.reopen.store(true, Ordering::SeqCst);
        keeper_wakes();
    }
}

/// Fill `out`, interleaved stereo, with everything that is to be heard now. The device's own
/// callback calls this, on its own thread: it waits for nobody, and neither takes memory nor
/// gives any back.
fn mix(out: &mut [f32]) {
    let mut mixer = shared().mixer.lock().unwrap_or_else(PoisonError::into_inner);
    for out in out.chunks_mut(Mixer::MOST * 2) {
        mixer.fill(out);
    }
}

/// What is played next, so many frames of it: for the tests, here and in the room, which ask for it as a device
/// does.
#[cfg(target_os = "linux")]
pub fn played(frames: usize) -> Vec<f32> {
    let mut out = vec![0.0; frames * 2];
    mix(&mut out);
    out
}

/// What the output plays, and the room it needs to add it together.
struct Mixer {
    playing: List,
    /// For how many frames it has had nothing to play: see [`REST_AFTER`].
    quiet: usize,
    scratch: Vec<f32>,
    alone: Vec<f32>,
    bed: Vec<f32>,
    bed_scratch: Vec<f32>,
}

impl Mixer {
    /// The most frames that are filled at a time: more than any device asks for.
    const MOST: usize = 4096;

    fn new(playing: List) -> Mixer {
        let room = |channels: usize| vec![0.0f32; Mixer::MOST * channels];
        Mixer {
            playing,
            quiet: 0,
            scratch: room(2),
            alone: room(2),
            bed: room(SURROUND_CHANNELS),
            bed_scratch: room(SURROUND_CHANNELS),
        }
    }

    fn fill(&mut self, out: &mut [f32]) {
        let shared = shared();
        if let Ok(all) = shared.playing.try_lock() {
            if !Arc::ptr_eq(&all.now, &self.playing) {
                // The one it had is not the last of its list: that is among those before.
                self.playing = all.now.clone();
            }
        }
        let frames = out.len() / 2;
        // Whether it has anything to play, or a recording or a keyboard to keep up: if not for long enough, the output may rest.
        let busy = shared.cues.available() > 0
            || shared.cues_unrecorded.available() > 0
            || self.playing.iter().any(|sound| sound.queue.waits())
            || shared.heard.try_lock().map_or(true, |heard| heard.is_some())
            || shared.one.try_lock().map_or(true, |one| one.is_some())
            || SURROUND_ON.load(Ordering::Relaxed)
            || CUES_WANTED.load(Ordering::Relaxed);
        if busy {
            self.quiet = 0;
        } else {
            let rest_after = REST_AFTER.as_millis() as usize * shared.rate.load(Ordering::Relaxed) as usize / 1000;
            let was = self.quiet;
            self.quiet = self.quiet.saturating_add(frames);
            if was < rest_after && self.quiet >= rest_after {
                QUIET.store(true, Ordering::SeqCst);
                keeper_wakes();
            }
        }
        if PLAYS_AGAIN.swap(false, Ordering::Relaxed) {
            PLAYED_AGAIN_AT.store(since_start(), Ordering::Relaxed);
            self.quiet = 0;
        }
        let scratch = &mut self.scratch[..out.len()];
        let alone = &mut self.alone[..out.len()];
        let bed = &mut self.bed[..frames * SURROUND_CHANNELS];
        let bed_scratch = &mut self.bed_scratch[..frames * SURROUND_CHANNELS];
        out.fill(0.0);
        // Short reads come back as silence rather than a stall, as on the Deck.
        let rate = shared.rate.load(Ordering::Relaxed) as usize;
        let surround = shared.surround.try_lock();
        let surround = surround.as_ref().ok().and_then(|into| into.as_deref());
        bed.fill(0.0);
        // The session's own clicks are made here and never late: straight out.
        scratch.fill(0.0);
        shared.cues.read(scratch);
        for (o, s) in out.iter_mut().zip(&*scratch) {
            *o += *s;
        }
        let one = shared.one.try_lock();
        let one = one.as_ref().ok().and_then(|one| one.as_ref());
        alone.fill(0.0);
        for sound in self.playing.iter() {
            read_cushioned(&sound.queue, sound.cushion, rate, scratch, surround.is_some().then_some(&mut *bed_scratch));
            // The one window being recorded by itself: its sound alone, as it is heard.
            if one.is_some_and(|(slot, _)| sound.slot.load(Ordering::Relaxed) == *slot) {
                for (o, s) in alone.iter_mut().zip(&*scratch) {
                    *o += *s;
                }
            }
            for (o, s) in out.iter_mut().zip(&*scratch) {
                *o += *s;
            }
            if surround.is_some() {
                for (b, s) in bed.iter_mut().zip(&*bed_scratch) {
                    *b += *s;
                }
            }
        }
        if let Some((_, ring)) = one {
            ring.write(alone);
        }
        for o in out.iter_mut() {
            *o = o.clamp(-1.0, 1.0);
        }
        // Never waits: a callback that cannot look this once leaves the recording a gap, which
        // the recorder fills with silence, rather than the output a glitch.
        if let Ok(heard) = shared.heard.try_lock() {
            if let Some(ring) = heard.as_ref() {
                ring.write(out);
            }
        }
        if let Some(ring) = surround {
            ring.write(bed);
        }
        // After the recording has taken what it hears: the shutter is heard and not recorded.
        scratch.fill(0.0);
        shared.cues_unrecorded.read(scratch);
        for (o, s) in out.iter_mut().zip(&*scratch) {
            *o = (*o + *s).clamp(-1.0, 1.0);
        }
    }
}

/// The device went away under the output: open it again. Only AAudio says so (`out_aaudio.rs`).
#[cfg(target_os = "android")]
fn lost() {
    shared().reopen.store(true, Ordering::SeqCst);
    keeper_wakes();
}

/// How often network sound ran dry while playing, and how often too much was waiting and was
/// dropped: said every ten seconds, to tell a late network from a late phone.
static RAN_DRY: AtomicU32 = AtomicU32::new(0);
static TRIMMED: AtomicU32 = AtomicU32::new(0);

/// The next of a sound that waits, and of its 7.1.4 surround while recording.
fn read_cushioned(queue: &Held, cushion_ms: (usize, usize), rate: usize, out: &mut [f32], bed: Option<&mut [f32]>) {
    let read = queue.read(Cushion::of(cushion_ms, rate), out, bed);
    RAN_DRY.fetch_add(u32::from(read.dry), Ordering::Relaxed);
    TRIMMED.fetch_add(u32::from(read.too_old > 0), Ordering::Relaxed);
}

/// Channels in a recording's surround track: the Deck's 7.1.4 bed, in its order --
/// FL FR FC LFE BL BR SL SR TFL TFR TBL TBR.
pub const SURROUND_CHANNELS: usize = BED_CHANNELS;

static SURROUND_ON: AtomicBool = AtomicBool::new(false);

/// Mix the 7.1.4 surround -- every window's sound on the speakers it points at, before the HRTF,
/// and unplaced sound on the front pair as it is -- into `into` from now on, or stop.
pub fn record_surround(into: Option<Arc<Ring>>) {
    SURROUND_ON.store(into.is_some(), Ordering::Relaxed);
    *shared().surround.lock().unwrap() = into;
    wanted();
}

/// **With nothing to play the output rests** after so long: stopped, so that neither the device's callback -- some
/// 500 times a second on the phone -- nor anything else of the sound wakes while nothing sounds. A sound that comes
/// then starts it again, and waits in its cushion meanwhile: nothing of it is lost as long as the output plays again
/// before more than the cushion's most is in hand (120 ms of one from here), and it is no later than before as long
/// as it does so within the cushion's start (30 ms). How long that took is said as the output rests again.
/// Never while a recording is made: it is of what is heard, all the while. Nor while a keyboard is up ([`cues_wanted`]).
pub const REST_AFTER: Duration = Duration::from_secs(2);

/// The thread that keeps the output: asleep but for what it is told.
static KEEPER: OnceLock<std::thread::Thread> = OnceLock::new();
/// There is no output playing -- it rests, or there is none -- and the keeper is to be woken when there is something
/// to play.
static RESTS: AtomicBool = AtomicBool::new(false);
/// The output's callback has had nothing to play for [`REST_AFTER`].
static QUIET: AtomicBool = AtomicBool::new(false);
/// The output has been asked to play again, and has not yet; and when it first did, since [`since_start`]'s start.
static PLAYS_AGAIN: AtomicBool = AtomicBool::new(false);
static PLAYED_AGAIN_AT: AtomicU64 = AtomicU64::new(0);
/// How often the keeper has woken, for the tests.
static KEEPER_WOKE: AtomicU32 = AtomicU32::new(0);

fn keeper_wakes() {
    if let Some(keeper) = KEEPER.get() {
        keeper.unpark();
    }
}

/// Something has been given to play: an output that rests plays again.
fn wanted() {
    fence(Ordering::SeqCst);
    if RESTS.load(Ordering::SeqCst) {
        keeper_wakes();
    }
}

/// Microseconds since the first time this was asked: a time the output's callback can keep in an atomic.
fn since_start() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_micros() as u64
}

/// How long the output took to play again after it was asked at this [`since_start`], if it has.
fn took_to_play_again(asked: u64) -> Option<Duration> {
    let at = PLAYED_AGAIN_AT.load(Ordering::Relaxed);
    (at >= asked).then(|| Duration::from_micros(at - asked))
}

/// Whether anything waits to be played, or a recording or a keyboard wants the output to go on.
fn anything_to_play() -> bool {
    let shared = shared();
    shared.cues.available() > 0
        || shared.cues_unrecorded.available() > 0
        || playing_now().iter().any(|sound| sound.queue.waits())
        || shared.heard.lock().map_or(true, |heard| heard.is_some())
        || shared.one.lock().map_or(true, |one| one.is_some())
        || SURROUND_ON.load(Ordering::Relaxed)
        || CUES_WANTED.load(Ordering::Relaxed)
}

/// The keeper's own: the output opened, opened again when its device changes or goes, rested while nothing plays and
/// started again when something does. Woken only for those, and while the output plays every ten seconds to say how
/// it went; never on a period while it rests.
fn keep_output(rate: u32) {
    // Before anything can want it woken.
    let _ = KEEPER.set(std::thread::current());
    let shared = shared();
    let mut output = device::open_output(rate, 0);
    let mut resting = false;
    let mut failed: Option<Instant> = output.is_none().then(Instant::now);
    RESTS.store(output.is_none(), Ordering::SeqCst);
    let mut said = Instant::now();
    let mut xruns_before = 0;
    let mut asked_again: Option<u64> = None;
    let mut played_since = Instant::now();
    while shared.running.load(Ordering::SeqCst) {
        KEEPER_WOKE.fetch_add(1, Ordering::Relaxed);
        if shared.reopen.swap(false, Ordering::SeqCst) {
            // The old one closes before the new one opens: two on one device fight.
            drop(output.take());
            failed = None;
            resting = false;
        }
        if output.is_none() && failed.is_none_or(|at| at.elapsed() >= Duration::from_secs(1)) {
            output = device::open_output(rate, shared.device.load(Ordering::SeqCst));
            failed = output.is_none().then(Instant::now);
            xruns_before = 0;
            resting = false;
            played_since = Instant::now();
            RESTS.store(output.is_none(), Ordering::SeqCst);
        }
        if let Some(playing) = output.as_ref().filter(|_| !resting) {
            if QUIET.swap(false, Ordering::SeqCst) {
                // Said first, then looked: either what is given meanwhile sees it and wakes this, or it is seen here.
                RESTS.store(true, Ordering::SeqCst);
                fence(Ordering::SeqCst);
                if !anything_to_play() && playing.pause() {
                    resting = true;
                    let again = asked_again.take().and_then(took_to_play_again).map(|took| {
                        format!("; it had begun to play again {} ms after it was asked", took.as_millis())
                    });
                    log::info!(
                        "spatial audio: the output rests, nothing having played for {} s (it played for {} s{})",
                        REST_AFTER.as_secs(),
                        played_since.elapsed().as_secs(),
                        again.unwrap_or_default()
                    );
                } else {
                    RESTS.store(false, Ordering::SeqCst);
                }
            }
        } else if let Some(rested) = output.as_ref().filter(|_| resting) {
            if anything_to_play() {
                QUIET.store(false, Ordering::SeqCst);
                PLAYED_AGAIN_AT.store(0, Ordering::Relaxed);
                PLAYS_AGAIN.store(true, Ordering::Relaxed);
                asked_again = Some(since_start());
                if rested.resume() {
                    resting = false;
                    played_since = Instant::now();
                    RESTS.store(false, Ordering::SeqCst);
                } else {
                    // Opened anew, as one that went away.
                    log::warn!("spatial audio: the output would not play again; opening it anew");
                    drop(output.take());
                    resting = false;
                    continue;
                }
            }
        }
        if output.is_some() && !resting && said.elapsed() >= Duration::from_secs(10) {
            said = Instant::now();
            let dry = RAN_DRY.swap(0, Ordering::Relaxed);
            let trimmed = TRIMMED.swap(0, Ordering::Relaxed);
            // Late network: the queues run dry. Late phone: the output itself
            // underran (AAudio's xruns), with sound waiting to go.
            let xruns = output.as_ref().map(|o| o.xruns()).unwrap_or(0);
            let new_xruns = xruns - xruns_before;
            xruns_before = xruns;
            if dry + trimmed > 0 || new_xruns > 0 {
                log::info!(
                    "spatial audio: in 10 s, network sound ran dry {dry} times and was trimmed {trimmed}; the output underran {new_xruns} times"
                );
            }
        }
        match (&output, resting) {
            // Playing: woken by what it is told, and to say how it went.
            (Some(_), false) => std::thread::park_timeout(Duration::from_secs(10).saturating_sub(said.elapsed())),
            // None to be had: again in a second, if something wants one meanwhile.
            (None, _) if anything_to_play() => {
                std::thread::park_timeout(Duration::from_secs(1).saturating_sub(failed.map_or(Duration::ZERO, |at| at.elapsed())))
            }
            _ => std::thread::park(),
        }
    }
    drop(output);
}

/// The engine: the session's handle on the windows' sound.
pub struct Engine {
    rate: u32,
}

impl Engine {
    pub fn start(rate: u32, head: Head, directness: Directness) -> Engine {
        let shared = shared();
        // On the phone one session may follow another in one process, and its windows are numbered from the
        // first again: none is to have what another of its number had, a volume or a place.
        let last = std::mem::take(&mut *shared.slots.lock().unwrap_or_else(PoisonError::into_inner));
        last.iter().for_each(|(slot, window)| window.closes(*slot));
        *shared.directness.lock().unwrap() = directness;
        shared.rate.store(rate, Ordering::Relaxed);
        if !shared.running.swap(true, Ordering::SeqCst) {
            // One thread keeps the output open: opening one is not something to do from a
            // callback, and a device going away is reported from one.
            if let Err(e) = std::thread::Builder::new().name("spatial-audio".into()).spawn(move || keep_output(rate)) {
                log::warn!("spatial audio: no thread for the output: {e}");
            }
        }
        *shared.head.lock().unwrap() = head.open(rate);
        log::info!("spatial audio: running at {rate} Hz, on {}", device::NAME);
        Engine { rate }
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// How wide its sink is matters on the Deck alone: what is fed here comes as wide as it is.
    pub fn open(&self, slot: Slot, _width: Width) {
        let Ok(mut slots) = shared().slots.lock() else { return };
        slots.entry(slot).or_insert_with(|| {
            log::info!("spatial audio: opened {}", sink_name(slot));
            Arc::new(Window {
                aim: Mutex::default(),
                muted: AtomicBool::new(false),
                gain: AtomicU32::new(1.0f32.to_bits()),
                closed: AtomicBool::new(false),
            })
        });
    }

    pub fn close(&self, slot: Slot) {
        let gone = shared().slots.lock().ok().and_then(|mut slots| slots.remove(&slot));
        if let Some(window) = gone {
            window.closes(slot);
        }
    }

    pub fn aim(&self, slot: Slot, speakers: Vec<Speaker>, off_axis: f64) {
        if let Some(window) = window(slot) {
            if let Ok(mut aim) = window.aim.lock() {
                *aim = Aim { times: aim.times + 1, speakers, off_axis };
            }
        }
    }

    pub fn set_gain(&self, slot: Slot, gain: f32) {
        if let Some(window) = window(slot) {
            window.gain.store(gain.clamp(0.0, 4.0).to_bits(), Ordering::Relaxed);
        }
    }

    pub fn set_muted(&self, slot: Slot, muted: bool) {
        if let Some(window) = window(slot) {
            window.muted.store(muted, Ordering::Relaxed);
        }
    }

    /// Accepted and ignored, so the session drives both engines the same way: the Beam Pro's
    /// recorder asks for its tracks directly -- [`record_heard`] and [`record_surround`].
    pub fn record(&self, _into: Option<Arc<Ring>>) {}

    pub fn set_directness(&self, directness: Directness) {
        *shared().directness.lock().unwrap() = directness;
    }

    /// What plays in a window, of all its players the loudest and the widest.
    pub fn status(&self, slot: Slot) -> Option<Status> {
        let window = window(slot)?;
        let playing = playing_now();
        let its = || playing.iter().filter(|sound| sound.slot.load(Ordering::Relaxed) == slot);
        // One that has stopped is not sounding, whatever the last of it was.
        let heard = || its().filter(|sound| sound.queue.waits());
        let widest = |layouts: &mut dyn Iterator<Item = u32>| layouts.filter_map(layout_from_code).max_by_key(|layout| layout.count());
        Some(Status {
            layout: widest(&mut its().map(|sound| sound.layout.load(Ordering::Relaxed))),
            sounding: widest(&mut heard().map(|sound| sound.sounding.load(Ordering::Relaxed))),
            peak: heard().map(|sound| f32::from_bits(sound.peak.load(Ordering::Relaxed))).fold(0.0, f32::max),
            muted: window.muted.load(Ordering::Relaxed),
            gain: f32::from_bits(window.gain.load(Ordering::Relaxed)),
        })
    }

    pub fn sounding(&self, floor: f32) -> Vec<(Slot, Status)> {
        let slots: Vec<Slot> = shared().slots.lock().map(|s| s.keys().copied().collect()).unwrap_or_default();
        let mut out: Vec<(Slot, Status)> = slots
            .into_iter()
            .filter_map(|slot| Some((slot, self.status(slot)?)))
            .filter(|(_, s)| s.peak >= floor)
            .collect();
        out.sort_by(|a, b| b.1.peak.total_cmp(&a.1.peak));
        out
    }
}

// --- the microphone ---

/// Which audio device to record from: the platform's id, or 0 for the system's choice.
static INPUT_DEVICE: AtomicI32 = AtomicI32::new(0);

/// Record from this audio device from the next capture on; 0 for the system's choice.
pub fn set_input_device(id: i32) {
    INPUT_DEVICE.store(id, Ordering::SeqCst);
}

pub use device::Capture;
#[cfg(target_os = "android")]
pub use device::records_as;

/// What a capture hands its samples to.
pub type Sink = Box<dyn FnMut(&[i16]) + Send>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ears::Ears;
    use crate::stage::{bed_gains, place, Channel, Stage};
    use std::alloc::{GlobalAlloc, System};
    use std::any::Any;
    use std::cell::Cell;
    use std::sync::mpsc::{channel, Receiver, Sender};
    use std::sync::MutexGuard;

    /// A millisecond, in frames, and ten of them: so much is fed at a time.
    const MS: usize = 48;
    const PIECE: usize = 10 * MS;

    /// The engine, for one test at a time: there is one output, which every test's sound is mixed into.
    fn alone() -> (Engine, MutexGuard<'static, ()>) {
        static ONE: Mutex<()> = Mutex::new(());
        let one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
        // What the last one has left.
        shared().slots.lock().unwrap_or_else(PoisonError::into_inner).clear();
        let none = Players::default();
        let mut mixer = shared().mixer.lock().unwrap_or_else(PoisonError::into_inner);
        (mixer.playing, mixer.quiet) = (none.now.clone(), 0);
        drop(mixer);
        *shared().playing.lock().unwrap_or_else(PoisonError::into_inner) = none;
        *shared().head.lock().unwrap_or_else(PoisonError::into_inner) = Arc::new(crate::Panner::new(48_000));
        record_slot(None);
        record_surround(None);
        let engine = Engine { rate: 48_000 };
        engine.set_directness(Directness::default());
        (engine, one)
    }

    /// One window's sound, and what is heard of it.
    struct Fed {
        slot: Slot,
        player: Player,
        /// What a recording has of it, as speakers.
        surround: Arc<Ring>,
    }

    impl Fed {
        /// So many pieces of its sound arrive, the first with a click at its start or not.
        fn arrives(&mut self, pieces: usize, click: bool) {
            for piece in 0..pieces {
                let mut pcm = [0i16; PIECE * 2];
                pcm[..2].fill(if click && piece == 0 { 20_000 } else { 0 });
                self.player.feed(Some(self.slot), &pcm, 2);
            }
        }

        /// So many are played, and as many arrive meanwhile or none: when a click is heard, in frames
        /// from now, and when a recording has it.
        fn plays(&mut self, pieces: usize, arrive: bool) -> (Option<usize>, Option<usize>) {
            let loud = |all: Vec<f32>, channels: usize| all.chunks(channels).position(|frame| frame.iter().any(|v| v.abs() > 0.05));
            let (mut heard, mut recorded) = (vec![0.0; pieces * PIECE * 2], vec![0.0; pieces * PIECE * SURROUND_CHANNELS]);
            for (out, speakers) in heard.chunks_mut(PIECE * 2).zip(recorded.chunks_mut(PIECE * SURROUND_CHANNELS)) {
                mix(out);
                self.surround.read(speakers);
                self.arrives(usize::from(arrive), false);
            }
            (loud(heard, 2), loud(recorded, SURROUND_CHANNELS))
        }

        /// How late it is heard now, in milliseconds.
        fn late(&mut self) -> usize {
            self.arrives(1, true);
            let (heard, recorded) = self.plays(100, true);
            let (heard, recorded) = (heard.expect("it is heard"), recorded.expect("it is recorded"));
            assert!(heard.abs_diff(recorded) < 48, "heard after {heard} frames, and in the recording after {recorded}");
            heard / 48
        }
    }

    #[test]
    fn with_nothing_to_play_the_output_rests_asleep_and_a_sound_that_comes_then_is_heard_whole_and_no_later() {
        let (_engine, _one) = alone();
        // The keeper, as the room starts it, and its output: one that does nothing here but say whether it rests.
        let _started = Engine::start(48_000, Head::Reasoned, Directness::default());
        let until = |what: &str, is_so: &dyn Fn() -> bool| {
            let began = Instant::now();
            while !is_so() {
                assert!(began.elapsed() < Duration::from_secs(10), "not after ten seconds: {what}");
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let rests = || device::RESTS.load(Ordering::SeqCst);
        // A cue played, as it plays.
        cue(&[0; 480]);
        until("it plays", &|| !rests());
        for _ in 0..REST_AFTER.as_millis() as usize / 10 - 1 {
            played(PIECE);
        }
        std::thread::sleep(Duration::from_millis(50));
        assert!(!rests(), "not before it has been quiet for {REST_AFTER:?}");
        for _ in 0..2 {
            played(PIECE);
        }
        until("it rests", &rests);
        // And nothing of the sound wakes meanwhile.
        let woke = KEEPER_WOKE.load(Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(KEEPER_WOKE.load(Ordering::Relaxed), woke, "the keeper slept");
        // A sound comes: it plays again, and the sound is heard from its beginning, as late as it would have been.
        let mut player = Player::local();
        player.feed(None, &[16_000; PIECE * 2], 2);
        until("it plays again", &|| !rests());
        let heard: Vec<f32> = (0..20).flat_map(|_| played(PIECE)).collect();
        let loud: Vec<usize> = heard.chunks(2).enumerate().filter(|(_, ears)| ears[0].abs() > 0.1).map(|(at, _)| at).collect();
        assert_eq!(loud.len(), PIECE, "all of it");
        assert_eq!(loud[0], FROM_HERE_MS.0 * MS, "after its cushion, as with an output that never rested");
        // A recording keeps it playing, quiet or not.
        record_heard(Some(Arc::new(Ring::new(48_000 * 2))));
        for _ in 0..REST_AFTER.as_millis() as usize / 10 + 20 {
            played(PIECE);
        }
        std::thread::sleep(Duration::from_millis(50));
        assert!(!rests(), "it records");
        record_heard(None);
        // And so does a keyboard that clicks, for as long as it is up; once it is away the output rests again.
        cues_wanted(true);
        for _ in 0..REST_AFTER.as_millis() as usize / 10 + 20 {
            played(PIECE);
        }
        std::thread::sleep(Duration::from_millis(50));
        assert!(!rests(), "a keyboard is up");
        cues_wanted(false);
        for _ in 0..REST_AFTER.as_millis() as usize / 10 + 2 {
            played(PIECE);
        }
        until("it rests with the keyboard away", &rests);
        // A keyboard that comes while it rests has it playing before the first click.
        cues_wanted(true);
        until("it plays for the keyboard", &|| !rests());
        cues_wanted(false);
    }

    #[test]
    fn a_sound_is_back_where_it_was_after_a_link_or_an_output_that_stood_still() {
        let (engine, _one) = alone();
        let surround = Arc::new(Ring::of(48_000, SURROUND_CHANNELS));
        record_surround(Some(surround.clone()));
        for (slot, player, (ahead, most)) in [(1, Player::from_afar(), FROM_AFAR_MS), (2, Player::local(), FROM_HERE_MS)] {
            engine.open(slot, Width::Stereo);
            let at = |channel, y: f64| Speaker { channel, direction: Some(glam::DVec3::new(1.0, y, 0.0).normalize()) };
            engine.aim(slot, vec![at(Channel::FrontLeft, 0.3), at(Channel::FrontRight, -0.3)], 0.0);
            let mut window = Fed { slot, player, surround: surround.clone() };
            window.plays(100, true);
            let before = window.late();
            assert!((ahead - 10..=ahead + 10).contains(&before), "{before} ms late");
            for held in [10, 20, 34, 70, 220] {
                window.plays(held, false);
                window.arrives(held, false);
                window.plays(20, true);
                let after = window.late();
                assert!(after <= most + 10, "{after} ms late, and {before} before the link stood still for {held}0 ms");
                window.arrives(held, false);
                window.plays(20, true);
                let after = window.late();
                assert!(after <= most + 10, "{after} ms late, and {before} before the output stood still for {held}0 ms");
            }
            engine.close(slot);
        }
    }

    #[test]
    fn every_sound_of_a_window_goes_with_it_and_is_heard_with_the_one_head_there_is() {
        /// A head that says how often it was asked for a direction: to open one takes a quarter of a second.
        struct Asked(Arc<AtomicU32>);
        impl Spatialise for Asked {
            fn ears_into(&self, _: glam::DVec3, out: &mut Ears) {
                self.0.fetch_add(1, Ordering::Relaxed);
                out.blank(1);
            }
            fn taps(&self) -> usize {
                1
            }
        }
        let (engine, _one) = alone();
        let asked = Arc::new(AtomicU32::new(0));
        *shared().head.lock().unwrap() = Arc::new(Asked(asked.clone()));
        let (mut film, mut chime, mut hosts) = (Player::local(), Player::local(), Player::from_afar());
        let mut plays = |slot: Slot, yaw: f64, channels: usize| {
            engine.open(slot, Width::Full);
            engine.aim(slot, place(Layout::Surround714, &Stage { yaw, pitch: 0.0, half_width: 0.3 }, glam::DQuat::IDENTITY), 0.0);
            film.feed(Some(slot), &vec![0; PIECE * channels], channels);
            chime.feed(Some(slot), &[0; PIECE], 1);
            hosts.feed(Some(slot), &[0; PIECE * 2], 2);
            asked.swap(0, Ordering::Relaxed)
        };
        // The film's two channels, the one of a chime, and two of a host's.
        assert_eq!(plays(1, 0.0, 2), 5);
        assert_eq!(plays(1, 0.0, 2), 0, "nothing has moved");
        assert_eq!(plays(1, 0.5, 2), 5, "the window has");
        // All of six channels but the one that has no direction.
        assert_eq!(plays(1, 0.5, 6), 5, "the film has others");
        assert_eq!(plays(2, 1.0, 6), 5 + 1 + 2, "they are in another window");
    }

    /// Where the speakers of a window are that is so far to the left.
    fn to_the_left(yaw: f64) -> Vec<Speaker> {
        place(Layout::Surround714, &Stage { yaw, pitch: 0.0, half_width: 0.3 }, glam::DQuat::IDENTITY)
    }

    /// What is heard of a piece: its first frame and its last, counted from the beginning, and how many.
    #[derive(Clone, Copy, Default)]
    struct Heard {
        first: usize,
        last: usize,
        frames: usize,
    }

    /// Two players of one window, each of which hands over a piece at each of these moments, and an output
    /// that asks for so many frames at a time: what is heard of every piece of either.
    fn heard_of(asks: usize, moments: [&[usize]; 2]) -> [Vec<Heard>; 2] {
        let (engine, _one) = alone();
        engine.open(1, Width::Full);
        // As it comes, so that the first is heard on the left alone and the second on the right, and every
        // frame says which piece it is of.
        engine.set_directness(Directness::PLAIN);
        let mut players = [Player::local(), Player::local()];
        let mut heard = moments.map(|its| vec![Heard::default(); its.len()]);
        let mut given = [0; 2];
        let until = moments.iter().filter_map(|its| its.last()).max().unwrap() + 400 * MS;
        for now in (0..until).step_by(asks) {
            for (side, player) in players.iter_mut().enumerate() {
                while moments[side].get(given[side]).is_some_and(|at| *at <= now) {
                    given[side] += 1;
                    let pcm: Vec<i16> = (0..PIECE * 2).map(|n| if n % 2 == side { given[side] as i16 } else { 0 }).collect();
                    player.feed(Some(1), &pcm, 2);
                }
            }
            for (n, sample) in played(asks).into_iter().enumerate() {
                let (at, piece) = (now + n / 2, (sample * 32768.0).round() as usize);
                if let Some(heard) = piece.checked_sub(1).map(|piece| &mut heard[n % 2][piece]) {
                    *heard = Heard { first: if heard.frames == 0 { at } else { heard.first }, last: at, frames: heard.frames + 1 };
                }
            }
        }
        heard
    }

    /// The moments a player hands over ten milliseconds at, from one time to another, in milliseconds: each
    /// up to three late, as they are.
    fn steady(from: usize, to: usize) -> impl Iterator<Item = usize> {
        (from * MS + 131..to * MS).step_by(PIECE).enumerate().map(|(n, at)| at + n * 7919 % (3 * MS))
    }

    /// Of a sound that was handed over at these moments every piece is heard whole, without a hole before it
    /// where it did not pause, and as late as its cushion is and no later.
    fn is_whole(what: &str, asks: usize, moments: &[usize], heard: &[Heard]) {
        let most = (FROM_HERE_MS.0 + 3) * MS + asks;
        for (n, (at, piece)) in moments.iter().zip(heard).enumerate() {
            let what = || format!("{what}, {asks} frames at a time: piece {n}, handed over after {} ms,", at / MS);
            assert_eq!((piece.frames, piece.last + 1 - piece.first), (PIECE, PIECE), "{} is not whole", what());
            assert!(piece.first - at <= most, "{} is heard {} ms later", what(), (piece.first - at) / MS);
            if n > 0 && at - moments[n - 1] < 20 * MS {
                assert_eq!(piece.first - heard[n - 1].last, 1, "{} has a hole before it", what());
            }
        }
    }

    #[test]
    fn a_player_that_stops_makes_no_hole_in_another_of_its_window() {
        // The phone asks for a burst at a time, the Mac for a block of its device.
        for asks in [96, 256, 512, 960] {
            let film: Vec<usize> = steady(0, 6000).collect();
            let blips: Vec<usize> = (0..6).flat_map(|n| steady(n * 1000 + 207, n * 1000 + 507)).collect();
            let paused: Vec<usize> = (0..3).flat_map(|n| steady(n * 2000, n * 2000 + 1200)).collect();
            for (what, one, other) in [
                ("another stops once", film.clone(), steady(1003, 2003).collect()),
                ("another stops again and again", film.clone(), blips),
                ("the film pauses and goes on", paused, film.clone()),
                ("another is there and says nothing", film, Vec::new()),
            ] {
                let heard = heard_of(asks, [&one, &other]);
                is_whole(what, asks, &one, &heard[0]);
                is_whole(&format!("{what}, the other"), asks, &other, &heard[1]);
            }
        }
    }

    #[test]
    fn a_player_that_is_held_up_takes_nothing_from_another_and_little_is_lost_of_its_own() {
        for asks in [96, 256, 512, 960] {
            for held_up in [20, 50, 100, 200, 400] {
                let film: Vec<usize> = steady(0, 4000).collect();
                // For so long it hands nothing over, and then all that it missed.
                let late: Vec<usize> = steady(0, 4000).map(|at| if (1000 * MS..(1000 + held_up) * MS).contains(&at) { (1000 + held_up) * MS } else { at }).collect();
                let [film_heard, heard] = heard_of(asks, [&film, &late]);
                is_whole("another is held up", asks, &film, &film_heard);
                // Of the one itself nothing is left out that is not too late, and it is never later than that.
                let lost = heard.iter().map(|piece| PIECE - piece.frames).sum::<usize>();
                let (ahead, most) = (FROM_HERE_MS.0 * MS, FROM_HERE_MS.1 * MS);
                assert!(lost <= if held_up * MS <= most { 0 } else { held_up * MS - ahead + PIECE }, "{lost} frames lost of {held_up} ms");
                for (at, piece) in late.iter().zip(&heard).filter(|(_, piece)| piece.frames > 0) {
                    assert!(piece.first - at <= most + asks, "{} ms late after {held_up} ms, {asks} at a time", (piece.first - at) / MS);
                }
            }
        }
    }

    #[test]
    fn each_sound_of_a_window_is_heard_as_it_is_alone() {
        // Of whatever layouts: nothing of either changes as the other comes and goes.
        let noise = |piece: usize, channels: usize| -> Vec<i16> {
            (0..PIECE * channels).map(|n| ((n + piece * 7 + 1) * 48_271 % 9_973) as i16 - 4_986).collect()
        };
        for channels in [1, 2, 6, 8, 10, 12] {
            // As ears hear it, and after that as a recording has it, as speakers.
            let hear = |one: bool, other: bool| -> Vec<f32> {
                let (engine, _one) = alone();
                let surround = Arc::new(Ring::of(48_000, SURROUND_CHANNELS));
                record_surround(Some(surround.clone()));
                engine.open(1, Width::Full);
                let at = Stage { yaw: 0.7, pitch: 0.2, half_width: 0.3 };
                engine.aim(1, place(Layout::Surround714, &at, glam::DQuat::IDENTITY), 0.7);
                let mut players = [Player::local(), Player::local()];
                let mut heard = Vec::new();
                for piece in 0..30 {
                    if one {
                        players[0].feed(Some(1), &noise(piece, 2), 2);
                    }
                    if other && (8..16).contains(&piece) {
                        players[1].feed(Some(1), &noise(piece, channels), channels);
                    }
                    heard.extend(played(PIECE));
                }
                let mut speakers = vec![0.0; 30 * PIECE * SURROUND_CHANNELS];
                surround.read(&mut speakers);
                heard.extend(speakers);
                heard
            };
            let (one, other, both) = (hear(true, false), hear(false, true), hear(true, true));
            for (ears, speakers) in [&one, &other].map(|sound| sound.split_at(30 * PIECE * 2)) {
                assert!([ears, speakers].iter().all(|all| all.iter().any(|v| v.abs() > 0.05)), "{channels} channels are heard");
            }
            let apart = one.iter().zip(&other).zip(&both).map(|((one, other), both)| (one + other - both).abs()).fold(0.0, f32::max);
            assert!(apart < 1e-5, "{channels} channels beside two: {apart} apart");
        }
    }

    #[test]
    fn a_window_shows_the_loudest_and_the_widest_of_what_sounds_in_it() {
        let (engine, _one) = alone();
        engine.open(1, Width::Full);
        let (mut film, mut blip) = (Player::local(), Player::local());
        let shown = |engine: &Engine| engine.status(1).map(|status| ((status.peak * 32768.0) as i32, status.sounding, status.layout)).unwrap();
        assert_eq!(shown(&engine), (0, None, None));
        for piece in 0..12 {
            if piece < 8 {
                film.feed(Some(1), &[500; PIECE * 2], 2);
            }
            if piece < 4 {
                blip.feed(Some(1), &[9_000; PIECE * 6], 6);
            }
            played(PIECE);
            match piece {
                0..4 => assert_eq!(shown(&engine), (9_000, Some(Layout::Surround51), Some(Layout::Surround51))),
                // It has been heard to its end.
                7 => assert_eq!(shown(&engine), (500, Some(Layout::Stereo), Some(Layout::Surround51))),
                11 => assert_eq!(shown(&engine), (0, None, Some(Layout::Surround51))),
                _ => {}
            }
        }
    }

    #[test]
    fn a_player_is_heard_where_its_window_is_and_to_its_end() {
        let (engine, _one) = alone();
        // One on the left, and one on the right.
        for (slot, left) in [(1, 1.2), (2, -1.2)] {
            engine.open(slot, Width::Full);
            engine.aim(slot, to_the_left(left), 1.2);
        }
        let sounds_in = |slot: Slot| engine.status(slot).is_some_and(|status| status.peak > 0.0);
        let heard = |pieces: usize| (0..pieces).flat_map(|_| played(PIECE)).filter(|v| *v != 0.0).count();
        let mut player = Player::local();
        // It has none, then one, then another.
        for (slot, places) in [(None, [false, false]), (Some(1), [true, false]), (Some(2), [false, true])] {
            for _ in 0..4 {
                player.feed(slot, &[1_000; PIECE * 2], 2);
            }
            assert_eq!([sounds_in(1), sounds_in(2)], places);
            // All of it, and from there by the end of each piece: it goes from one to the other within the first.
            for piece in 0..4 {
                let sound = played(PIECE);
                assert!(sound.iter().filter(|v| **v != 0.0).count() >= PIECE * 2 - 200, "piece {piece} at {slot:?}");
                let end = &sound[(PIECE - MS) * 2..];
                let [left, right] = [0, 1].map(|ear| end.iter().skip(ear).step_by(2).map(|v| v * v).sum::<f32>());
                assert_eq!([left > 2.0 * right, right > 2.0 * left], places, "piece {piece} at {slot:?}: {left} on the left, {right} on the right");
            }
        }
        // Its window closes: nothing more of it is heard, until it has another.
        engine.close(2);
        player.feed(Some(2), &[1_000; PIECE * 2], 2);
        assert_eq!(heard(8), 0);
        // Many of them come and go: each is heard to its end, and nothing of any stays but the last.
        drop(player);
        for _ in 0..20 {
            let mut blip = Player::local();
            blip.feed(None, &[1_000; PIECE * 2], 2);
            drop(blip);
            assert_eq!(heard(8), PIECE * 2);
        }
        let stay = || {
            let all = shared().playing.lock().unwrap();
            (all.now.len(), all.before.len())
        };
        // (And the list that the output has still, until there is another.)
        assert_eq!(stay(), (1, 1));
        // Nor where there is no output that they could be heard from.
        for _ in 0..20 {
            Player::local().feed(None, &[1_000; PIECE * 2], 2);
        }
        std::thread::sleep(Duration::from_millis(1_100));
        let _player = Player::local();
        assert_eq!(stay(), (1, 1));
    }

    #[test]
    fn a_recording_of_one_window_has_all_that_sounds_in_it_and_nothing_else() {
        let (engine, _one) = alone();
        engine.set_directness(Directness::PLAIN);
        let (window, surround) = (Arc::new(Ring::new(48_000)), Arc::new(Ring::of(48_000, SURROUND_CHANNELS)));
        record_slot(Some((1, window.clone())));
        record_surround(Some(surround.clone()));
        // The third has been opened, and the room has not said yet where it is.
        (1..=3).for_each(|slot| engine.open(slot, Width::Full));
        let places = [(1, to_the_left(0.4)), (2, to_the_left(-2.0))];
        for (slot, speakers) in &places {
            engine.aim(*slot, speakers.clone(), 0.0);
        }
        // Two in the one, one in another, one in the third, and one that has no window.
        let mut players =
            [(Some(1), 1_000), (Some(1), 2_000), (Some(2), 4_000), (Some(3), 500), (None, 8_000)].map(|(slot, loud)| (Player::local(), slot, loud));
        let mut heard = Vec::new();
        for _ in 0..10 {
            for (player, slot, loud) in &mut players {
                player.feed(*slot, &[*loud; PIECE * 2], 2);
            }
            heard = played(PIECE);
        }
        let recorded = |ring: &Ring, channels: usize| {
            let mut all = vec![0.0; 10 * PIECE * channels];
            assert_eq!(ring.read(&mut all), 0, "it has a gap");
            all.split_off(9 * PIECE * channels)
        };
        let is = |sound: &[f32], loud: f32| sound.iter().all(|v| (v * 32_768.0 - loud).abs() < 0.1);
        assert!(is(&heard, 15_500.0));
        assert!(is(&recorded(&window, 2), 3_000.0));
        // As speakers, each is where its window is. What has no window is the front pair, and what is nowhere yet is
        // not in it.
        let mut speakers = [0.0; SURROUND_CHANNELS];
        speakers[..2].fill(8_000.0);
        for ((_, place), loud) in places.iter().zip([3_000.0, 4_000.0]) {
            for speaker in &place[..2] {
                let gains = bed_gains(speaker.direction.unwrap());
                speakers.iter_mut().zip(gains).for_each(|(sum, gain)| *sum += loud * gain);
            }
        }
        for frame in recorded(&surround, SURROUND_CHANNELS).chunks(SURROUND_CHANNELS) {
            assert!(frame.iter().zip(&speakers).all(|(sound, loud)| is(&[*sound], *loud)), "{frame:?}, and {speakers:?} wanted");
        }
    }

    #[test]
    fn each_sound_without_a_window_is_heard_whole_whoever_else_has_none() {
        // A host's application that takes the view, one of this machine's before its window is here, and
        // Spatiand's own: each is handed over on a thread of its own.
        let (_engine, _one) = alone();
        let mut players = [(Player::from_afar(), [1_000, 0]), (Player::local(), [0, 2_000]), (Player::local(), [4_000, 0])];
        let mut heard = Vec::new();
        for _ in 0..60 {
            for (player, frame) in &mut players {
                player.feed(None, &frame.repeat(PIECE), 2);
            }
            heard = played(PIECE);
        }
        let as_sent = heard.chunks(2).all(|frame| (frame[0] * 32_768.0 - 5_000.0).abs() < 0.1 && (frame[1] * 32_768.0 - 2_000.0).abs() < 0.1);
        assert!(as_sent, "{:?}", &heard[..2]);
    }

    #[test]
    fn a_session_has_nothing_of_the_one_before_it() {
        let (engine, _one) = alone();
        engine.open(1, Width::Full);
        engine.set_muted(1, true);
        engine.set_gain(1, 0.5);
        engine.aim(1, place(Layout::Surround714, &Stage { yaw: 1.5, pitch: 0.0, half_width: 0.1 }, glam::DQuat::IDENTITY), 1.5);
        let mut hosts = Player::from_afar();
        hosts.feed(Some(1), &[8_000; PIECE * 2], 2);
        let engine = Engine::start(48_000, Head::Reasoned, Directness::PLAIN);
        // What still sounds of the last one finds no window of this one until there is one.
        assert!(engine.status(1).is_none() && engine.sounding(0.0).is_empty());
        engine.open(1, Width::Full);
        let status = engine.status(1).unwrap();
        assert_eq!((status.muted, status.gain), (false, 1.0));
        assert_eq!(window(1).unwrap().aim.lock().unwrap().times, 0);
        // And a sound made here is heard as soon there as any, whoever sounded in a window of that number.
        (0..60).for_each(|_| drop(played(PIECE)));
        let mut player = Player::local();
        let first = (0..30).position(|_| {
            player.feed(Some(1), &[8_000; PIECE * 2], 2);
            played(PIECE).iter().any(|v| *v != 0.0)
        });
        assert_eq!(first, Some(2), "in tens of milliseconds");
    }

    /// A head that says when it is asked for a direction, and answers when it is told to, or once nobody is
    /// left who could.
    struct Slow(Sender<()>, Mutex<Receiver<()>>);

    impl Spatialise for Slow {
        fn ears_into(&self, _: glam::DVec3, out: &mut Ears) {
            let _ = self.0.send(());
            let _ = self.1.lock().unwrap().recv();
            out.blank(1);
            (out.left[0], out.right[0]) = (1.0, 1.0);
        }
        fn taps(&self) -> usize {
            1
        }
    }

    #[test]
    fn a_sound_is_as_its_window_is_after_a_pause_and_in_another_window() {
        // The second window is muted, or turned down.
        for (muted, gain, wanted) in [(true, 1.0, 0.0), (false, 0.25, 2_000.0)] {
            for pauses in [true, false] {
                let (engine, _one) = alone();
                engine.set_directness(Directness::PLAIN);
                engine.open(1, Width::Full);
                engine.open(2, Width::Full);
                let mut player = Player::local();
                // Each piece says which it is: those at the first window are odd in the right ear.
                let mut plays = |slot: Slot, pieces: usize| -> Vec<(f32, f32)> {
                    let of = |v: f32| v * 32_768.0;
                    let piece = [8_000, if slot == 1 { 4_000 } else { 8_000 }].repeat(PIECE);
                    (0..pieces)
                        .flat_map(|_| {
                            player.feed(Some(slot), &piece, 2);
                            played(PIECE)
                        })
                        .collect::<Vec<f32>>()
                        .chunks(2)
                        .map(|two| (of(two[0]), of(two[1])))
                        .collect()
                };
                plays(1, 10);
                let slot = if pauses {
                    (0..20).for_each(|_| drop(played(PIECE)));
                    1
                } else {
                    2
                };
                engine.set_muted(slot, muted);
                engine.set_gain(slot, gain);
                let heard = plays(slot, 10);
                // What was in hand still, at the first window, and then nothing but what is right.
                let second = heard.iter().position(|two| *two != (8_000.0, 4_000.0)).unwrap();
                let right = |two: &&(f32, f32)| two.0 == 0.0 || (two.0 - wanted).abs() < 0.1;
                let wrong = heard[second..].iter().find(|two| !right(two));
                assert_eq!(wrong, None, "of 8000, after a pause: {pauses}, in a window that is muted: {muted}, and at {gain}");
                assert!(heard[second..].iter().any(|two| two.0 != 0.0) != muted);
            }
        }
    }

    #[test]
    fn nothing_of_a_window_that_has_closed_is_heard() {
        let is = |loud: i16, heard: Vec<f32>| heard.iter().all(|v| (v * 32_768.0 - loud as f32).abs() < 0.1);
        for (from, player, before) in [("a host", Player::from_afar as fn() -> Player, 17), ("here", Player::local, 5)] {
            for goes in [false, true] {
                let (engine, _one) = alone();
                engine.set_directness(Directness::PLAIN);
                engine.open(1, Width::Full);
                engine.open(2, Width::Full);
                let (mut player, mut other) = (player(), Player::local());
                for _ in 0..before {
                    player.feed(Some(1), &[8_000; PIECE * 2], 2);
                    other.feed(Some(2), &[1_000; PIECE * 2], 2);
                    played(PIECE);
                }
                assert!(player.playing.queue.waits(), "some of it is in hand");
                // Whether its player has gone before it, as an application's may, or goes on.
                let _player = (!goes).then_some(player);
                engine.close(1);
                for piece in 0..30 {
                    other.feed(Some(2), &[1_000; PIECE * 2], 2);
                    // The other window's alone, and all of it.
                    assert!(is(1_000, played(PIECE)), "piece {piece} after a sound from {from}, whose player has gone: {goes}");
                }
            }
        }
        // Nor what a player is just handing over as it closes.
        let (engine, _one) = alone();
        let (asks, asked) = channel();
        let (go_on, may_go_on) = channel();
        *shared().head.lock().unwrap() = Arc::new(Slow(asks, Mutex::new(may_go_on)));
        engine.open(1, Width::Full);
        engine.aim(1, place(Layout::Mono, &Stage { yaw: 0.0, pitch: 0.0, half_width: 0.1 }, glam::DQuat::IDENTITY), 0.0);
        let hands_over = std::thread::spawn(|| {
            let mut player = Player::local();
            player.feed(Some(1), &[8_000; 4 * PIECE], 1);
            player
        });
        asked.recv().unwrap();
        engine.close(1);
        drop(go_on);
        let _player = hands_over.join().unwrap();
        assert!((0..10).all(|_| is(0, played(PIECE))), "what was handed over as its window closed is heard");
    }

    #[test]
    fn neither_the_room_nor_another_window_waits_while_a_direction_is_looked_up() {
        let (engine, _one) = alone();
        let (asks, asked) = channel();
        let (go_on, may_go_on) = channel();
        *shared().head.lock().unwrap() = Arc::new(Slow(asks, Mutex::new(may_go_on)));
        let film = |yaw| place(Layout::Surround714, &Stage { yaw, pitch: 0.0, half_width: 0.3 }, glam::DQuat::IDENTITY);
        for slot in [1, 2] {
            engine.open(slot, Width::Full);
            engine.aim(slot, film(0.3), 0.0);
        }
        let plays = |slot| std::thread::spawn(move || Player::local().feed(Some(slot), &[0; PIECE * 2], 2));
        let playing = [plays(1), plays(2)];
        let soon = Duration::from_secs(20);
        // Both look a direction up at once, and neither has been told it.
        let both = (0..2).all(|_| asked.recv_timeout(soon).is_ok());
        let (says, said) = channel();
        let room = std::thread::spawn(move || {
            engine.aim(1, film(0.1), 0.1);
            let _ = says.send(());
        });
        let waits = said.recv_timeout(soon).is_err();
        drop(go_on);
        playing.into_iter().chain([room]).for_each(|thread| thread.join().unwrap());
        assert!(both, "the second waits for the first");
        assert!(!waits, "the room waits for a sound's lookup");
    }

    /// Counts how often a thread takes memory and gives some back.
    struct Counted;

    thread_local!(static COUNT: Cell<usize> = const { Cell::new(0) });

    // SAFETY: it is the system's, and a thread's own number has no part in it.
    unsafe impl GlobalAlloc for Counted {
        unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
            COUNT.set(COUNT.get() + 1);
            unsafe { System.alloc(layout) }
        }
        unsafe fn dealloc(&self, memory: *mut u8, layout: std::alloc::Layout) {
            COUNT.set(COUNT.get() + 1);
            unsafe { System.dealloc(memory, layout) }
        }
    }

    #[global_allocator]
    static MEMORY: Counted = Counted;

    /// A sound that goes on, while others do this: it is heard without a hole, by an output that takes no
    /// memory and gives none back.
    fn goes_on(what: &str, pieces: usize, mut meanwhile: impl FnMut(usize) -> Box<dyn Any>) {
        let mut player = Player::local();
        let mut out = vec![0.0; PIECE * 2];
        for piece in 0..pieces {
            player.feed(Some(1), &[1_000; PIECE * 2], 2);
            let held = meanwhile(piece);
            let before = COUNT.get();
            mix(&mut out);
            assert_eq!(COUNT.get(), before, "{what}: memory taken or given back with piece {piece}");
            drop(held);
            assert!(piece < 3 || out.iter().all(|v| *v != 0.0), "{what}: a hole in piece {piece}");
        }
    }

    #[test]
    fn what_the_room_does_with_its_windows_makes_no_hole() {
        let (engine, _one) = alone();
        engine.open(1, Width::Full);
        // Whoever is at the windows and at the list of what plays as the output asks: a player that comes or
        // goes, and has been held up in the middle of it, or the room. (The first time it has seen the list.)
        goes_on("somebody is at the list", 20, |piece| {
            Box::new((piece > 0).then(|| (shared().slots.lock().unwrap(), shared().playing.lock().unwrap())))
        });
        // And one comes or goes in between.
        let mut others = Vec::new();
        goes_on("others come and go", 100, |_| {
            if others.len() < 7 { others.push(Player::local()) } else { others.clear() }
            Box::new(())
        });
        // All of it together, as fast as they can: players that come and sound and go, and the room, which looks
        // at every window's sound and aims it with every picture.
        let over = AtomicBool::new(false);
        std::thread::scope(|threads| {
            for _ in 0..2 {
                threads.spawn(|| {
                    while !over.load(Ordering::Relaxed) {
                        Player::local().feed(None, &[0; PIECE * 2], 2);
                    }
                });
            }
            threads.spawn(|| {
                while !over.load(Ordering::Relaxed) {
                    engine.aim(1, Vec::new(), 0.0);
                    engine.sounding(0.0);
                }
            });
            let ends = std::panic::catch_unwind(|| goes_on("all together", 3_000, |_| Box::new(())));
            over.store(true, Ordering::Relaxed);
            ends.unwrap_or_else(|e| std::panic::resume_unwind(e));
        });
    }
}
