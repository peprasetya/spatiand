//! The audio engine where sound is handed over rather than played into a sink: the Deck's
//! placing, on AAudio (Android) or Core Audio (the Mac) instead of PipeWire.
//!
//! On the Deck an application plays into a sink of its window's, and the engine renders what
//! arrives there binaurally -- a measured head through [`crate::hrtf`] when there is one,
//! [`crate::Panner`] when not -- and plays it out. On the Beam Pro every window is a remote one
//! whose sound arrives over the network, so there is no sink to play into: the session hands
//! each window's sound to [`feed`] instead, and from there it is the Deck's path exactly -- the
//! same [`Binaural`] renderer, aimed by the same calls from the compositor, into a per-window
//! queue -- with one AAudio stream mixing the queues out to whatever the phone is playing to.
//!
//! On the Mac it is the same: remote windows' sound arrives over the network, and this Mac's own
//! applications' sound is tapped by the app and handed to [`feed`] too.
//!
//! The interface is `server.rs`'s, so the compositor drives it unchanged. What differs between
//! the two platforms is only the device at the end, which is [`device`].

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

#[cfg(target_os = "android")]
#[path = "out_aaudio.rs"]
mod device;
#[cfg(target_os = "macos")]
#[path = "out_coreaudio.rs"]
mod device;
/// Nothing: for the tests, which run on Linux and ask for the sound themselves.
#[cfg(target_os = "linux")]
mod device {
    pub const NAME: &str = "nothing";
    pub struct Output;
    impl Output {
        pub fn xruns(&self) -> i32 {
            0
        }
    }
    pub fn open_output(_rate: u32, _device: i32) -> Option<Output> {
        None
    }
    pub struct Capture;
}

use crate::cushion::{Cushion, Held, FROM_AFAR_MS, FROM_HERE_MS};
use crate::ears::Ears;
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

#[derive(Debug, Clone, Copy)]
pub enum Head {
    Measured,
    Reasoned,
}

/// The one head that every sound is heard with, opened as the engine starts.
///
/// To open a measured one takes a quarter of a second. Done as a sound's first piece comes, what comes
/// meanwhile comes all at once after it, too late to be heard: the first fifth of a second of that sound, and
/// all of a short one.
#[derive(Clone)]
struct OneHead {
    head: Arc<Mutex<Box<dyn Spatialise>>>,
    taps: usize,
}

impl OneHead {
    fn of(head: Box<dyn Spatialise>) -> OneHead {
        OneHead { taps: head.taps(), head: Arc::new(Mutex::new(head)) }
    }
}

impl Spatialise for OneHead {
    fn ears_into(&self, direction: glam::DVec3, out: &mut Ears) {
        self.head.lock().unwrap_or_else(std::sync::PoisonError::into_inner).ears_into(direction, out);
    }

    fn taps(&self) -> usize {
        self.taps
    }
}

/// One window's sound: its renderer, and the stereo waiting to go out.
struct SlotState {
    /// And beside it the same sound as 7.1.4 speakers before the HRTF, while a recording wants it;
    /// see [`record_surround`].
    queue: Held,
    render: Mutex<Option<Binaural>>,
    width: Layout,
    aim: Mutex<Option<(Vec<Speaker>, f64)>>,
    muted: AtomicBool,
    /// This window's own volume, as an f32's bits.
    gain: std::sync::atomic::AtomicU32,
    peak: AtomicU32,
    sounding: AtomicU32,
    /// Its sound is made on this machine, not sent over a network: it arrives steadily and
    /// needs only a short wait before it is played. See [`feed_local`].
    local: AtomicBool,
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
    slots: Mutex<HashMap<Slot, Arc<SlotState>>>,
    /// Sound with no window to be placed at, or with placing off: played as it came.
    unplaced: Held,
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
    head: Mutex<OneHead>,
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
    SHARED.get_or_init(|| Shared {
        slots: Mutex::new(HashMap::new()),
        unplaced: Held::new(QUEUE_FRAMES, 0),
        cues: Ring::new(QUEUE_FRAMES * 2),
        cues_unrecorded: Ring::new(QUEUE_FRAMES * 2),
        heard: Mutex::new(None),
        one: Mutex::new(None),
        surround: Mutex::new(None),
        head: Mutex::new(OneHead::of(Box::new(crate::Panner::new(48_000)))),
        directness: Mutex::new(Directness::default()),
        rate: AtomicU32::new(48_000),
        device: AtomicI32::new(0),
        reopen: AtomicBool::new(false),
        running: AtomicBool::new(false),
    })
}

/// A window's sound, as it arrives: interleaved 16-bit, `channels` of it. `None` plays it
/// unplaced.
pub fn feed(slot: Option<Slot>, pcm: &[i16], channels: usize) {
    let shared = shared();
    if channels == 0 || pcm.is_empty() {
        return;
    }
    let input: Vec<f32> = pcm.iter().map(|s| *s as f32 / 32768.0).collect();
    let state = slot.and_then(|slot| shared.slots.lock().ok()?.get(&slot).cloned());
    let Some(state) = state else {
        // Unplaced: straight to stereo.
        let frames = input.len() / channels;
        let mut stereo = Vec::with_capacity(frames * 2);
        for frame in input.chunks(channels) {
            let left = frame[0];
            let right = if channels > 1 { frame[1] } else { frame[0] };
            stereo.push(left);
            stereo.push(right);
        }
        shared.unplaced.write(&stereo, None);
        return;
    };
    let Ok(mut render) = state.render.lock() else { return };
    let layout = Layout::from_count(channels).unwrap_or(Layout::Stereo);
    if render.as_ref().is_none_or(|r| r.layout() != layout) {
        let rate = shared.rate.load(Ordering::Relaxed);
        let head = shared.head.lock().unwrap().clone();
        let directness = *shared.directness.lock().unwrap();
        log::info!("spatial audio: a window is sending {layout:?}");
        *render = Some(Binaural::new(layout, Box::new(head), directness, rate));
    }
    let Some(render) = render.as_mut() else { return };
    if let Ok(mut aim) = state.aim.try_lock() {
        if let Some((speakers, off_axis)) = aim.take() {
            render.aim(&speakers, off_axis);
        }
    }
    render.set_gain(f32::from_bits(state.gain.load(Ordering::Relaxed)));
    render.set_muted(state.muted.load(Ordering::Relaxed));
    let frames = input.len() / channels;
    let mut output = vec![0.0f32; frames * 2];
    render.render(&input[..frames * channels], &mut output);
    state.peak.store(render.peak().to_bits(), Ordering::Relaxed);
    state
        .sounding
        .store(render.sounding_layout().map(layout_code).unwrap_or(0), Ordering::Relaxed);
    // The recording's surround: the same aim, as speakers instead of ears.
    let bed = SURROUND_ON.load(Ordering::Relaxed).then(|| {
        let mut bed = vec![0.0f32; frames * SURROUND_CHANNELS];
        render.render_bed(&input[..frames * channels], &mut bed);
        bed
    });
    state.queue.write(&output, bed.as_deref());
}

/// Sound made on this machine -- an application's, tapped -- for a window's slot.
///
/// The same as [`feed`], except for how long it waits: network sound is held back 150 ms so that
/// a late burst is not heard, and sound that was made a moment ago in the next process arrives
/// like clockwork and would only be 150 ms behind its picture for it.
pub fn feed_local(slot: Option<Slot>, pcm: &[i16], channels: usize) {
    if let Some(slot) = slot {
        let Some(state) = shared().slots.lock().ok().and_then(|slots| slots.get(&slot).cloned()) else {
            // Its window has closed: what it still sends is not heard, rather than heard
            // unplaced in both ears.
            return;
        };
        state.local.store(true, Ordering::Relaxed);
    }
    feed(slot, pcm, channels);
}

/// Copy what the output plays, stereo at the engine's rate, into `into` from now on, or stop.
pub fn record_heard(into: Option<Arc<Ring>>) {
    *shared().heard.lock().unwrap() = into;
}

/// Copy what one window's slot plays -- stereo at the engine's rate, placed where the window
/// is, before anything else is mixed with it -- into the ring from now on, or stop: the sound of
/// a recording of that window alone. Silence, which the recorder writes, while the slot plays
/// nothing or has gone.
pub fn record_slot(into: Option<(Slot, Arc<Ring>)>) {
    *shared().one.lock().unwrap() = into;
}

/// A short sound of the session's own, mono 16-bit at the engine's rate, played at once and
/// unplaced. From one thread only: the render loop's.
///
/// On the Deck the click is its own `pw-cat`; here there is one output, and it is this.
pub fn cue(pcm: &[i16]) {
    let stereo: Vec<f32> = pcm
        .iter()
        .flat_map(|s| {
            let v = *s as f32 / 32768.0;
            [v, v]
        })
        .collect();
    shared().cues.write(&stereo);
}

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
}

/// Play to this audio device from now on -- the platform's own id for it -- or 0 for wherever
/// the system routes it.
pub fn set_output_device(id: i32) {
    let shared = shared();
    if shared.device.swap(id, Ordering::SeqCst) != id {
        shared.reopen.store(true, Ordering::SeqCst);
    }
}

/// Fill `out`, interleaved stereo, with everything that is to be heard now. The device's own
/// callback calls this, on its own thread.
fn mix(out: &mut [f32]) {
    let shared = shared();
    out.fill(0.0);
    let mut scratch = vec![0.0f32; out.len()];
    // Short reads come back as silence rather than a stall, as on the Deck.
    let rate = shared.rate.load(Ordering::Relaxed) as usize;
    let frames = out.len() / 2;
    let surround = shared.surround.try_lock().ok().and_then(|s| s.clone());
    let mut bed = vec![0.0f32; if surround.is_some() { frames * SURROUND_CHANNELS } else { 0 }];
    let mut bed_scratch = bed.clone();
    read_cushioned(&shared.unplaced, FROM_AFAR_MS, rate, &mut scratch, None);
    for (o, s) in out.iter_mut().zip(&scratch) {
        *o += *s;
    }
    // Unplaced sound -- a VR application's own mix -- is the front pair of the surround, as is.
    if surround.is_some() {
        for (f, pair) in scratch.chunks_exact(2).enumerate() {
            bed[f * SURROUND_CHANNELS] += pair[0];
            bed[f * SURROUND_CHANNELS + 1] += pair[1];
        }
    }
    // The session's own clicks are made here and never late: straight out.
    scratch.fill(0.0);
    shared.cues.read(&mut scratch);
    for (o, s) in out.iter_mut().zip(&scratch) {
        *o += *s;
    }
    let one = shared.one.try_lock().ok().and_then(|one| one.clone());
    if let Ok(slots) = shared.slots.try_lock() {
        for (slot, state) in slots.iter() {
            let cushion = if state.local.load(Ordering::Relaxed) { FROM_HERE_MS } else { FROM_AFAR_MS };
            read_cushioned(&state.queue, cushion, rate, &mut scratch, surround.is_some().then_some(&mut bed_scratch[..]));
            // The one window being recorded by itself: its sound alone, as it is heard.
            if let Some((_, ring)) = one.as_ref().filter(|(wanted, _)| wanted == slot) {
                ring.write(&scratch);
            }
            for (o, s) in out.iter_mut().zip(&scratch) {
                *o += *s;
            }
            for (b, s) in bed.iter_mut().zip(&bed_scratch) {
                *b += *s;
            }
        }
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
        ring.write(&bed);
    }
    // After the recording has taken what it hears: the shutter is heard and not recorded.
    scratch.fill(0.0);
    shared.cues_unrecorded.read(&mut scratch);
    for (o, s) in out.iter_mut().zip(&scratch) {
        *o = (*o + *s).clamp(-1.0, 1.0);
    }
}

/// The device went away under the output: open it again. Only AAudio says so (`out_aaudio.rs`).
#[cfg(target_os = "android")]
fn lost() {
    shared().reopen.store(true, Ordering::SeqCst);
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
}

/// The engine: the session's handle on the windows' sound.
pub struct Engine {
    rate: u32,
}

impl Engine {
    pub fn start(rate: u32, head: Head, directness: Directness) -> Engine {
        let shared = shared();
        *shared.directness.lock().unwrap() = directness;
        shared.rate.store(rate, Ordering::Relaxed);
        if !shared.running.swap(true, Ordering::SeqCst) {
            // One thread keeps the output open: opening one is not something to do from a
            // callback, and a device going away is reported from one.
            let _ = std::thread::Builder::new().name("spatial-audio".into()).spawn(move || {
                let mut output = device::open_output(rate, 0);
                let mut said = std::time::Instant::now();
                let mut xruns_before = 0;
                while shared.running.load(Ordering::SeqCst) {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    if said.elapsed() >= std::time::Duration::from_secs(10) {
                        said = std::time::Instant::now();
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
                    if shared.reopen.swap(false, Ordering::SeqCst) || output.is_none() {
                        // The old one closes before the new one opens: two on one device fight.
                        drop(output.take());
                        output = device::open_output(rate, shared.device.load(Ordering::SeqCst));
                        xruns_before = 0;
                    }
                }
                drop(output);
            });
        }
        // Said once, at the start, rather than when the first sound arrives: whether sound can
        // come from behind is worth knowing before anything plays.
        let measured = match head {
            Head::Measured => match crate::hrtf::Hrtf::system(rate) {
                Ok(h) => {
                    log::info!("spatial audio: a measured head, {} taps", h.taps());
                    Some(h)
                }
                Err(e) => {
                    log::warn!("spatial audio: no measured head ({e}); placing by panning");
                    None
                }
            },
            Head::Reasoned => None,
        };
        *shared.head.lock().unwrap() = OneHead::of(match measured {
            Some(h) => Box::new(h),
            None => Box::new(crate::Panner::new(rate)),
        });
        log::info!("spatial audio: running at {rate} Hz, on {}", device::NAME);
        Engine { rate }
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    pub fn open(&self, slot: Slot, width: Width) {
        let Ok(mut slots) = shared().slots.lock() else { return };
        slots.entry(slot).or_insert_with(|| {
            log::info!("spatial audio: opened {}", sink_name(slot));
            Arc::new(SlotState {
                queue: Held::new(QUEUE_FRAMES, SURROUND_CHANNELS),
                render: Mutex::new(None),
                width: width.layout(),
                aim: Mutex::new(None),
                muted: AtomicBool::new(false),
                gain: std::sync::atomic::AtomicU32::new(1.0f32.to_bits()),
                peak: AtomicU32::new(0),
                sounding: AtomicU32::new(0),
                local: AtomicBool::new(false),
            })
        });
    }

    pub fn close(&self, slot: Slot) {
        if let Ok(mut slots) = shared().slots.lock() {
            slots.remove(&slot);
        }
    }

    pub fn aim(&self, slot: Slot, speakers: Vec<Speaker>, off_axis: f64) {
        if let Some(state) = shared().slots.lock().ok().and_then(|s| s.get(&slot).cloned()) {
            if let Ok(mut aim) = state.aim.lock() {
                *aim = Some((speakers, off_axis));
            }
        }
    }

    pub fn set_gain(&self, slot: Slot, gain: f32) {
        if let Some(state) = shared().slots.lock().ok().and_then(|s| s.get(&slot).cloned()) {
            state.gain.store(gain.clamp(0.0, 4.0).to_bits(), Ordering::Relaxed);
        }
    }

    pub fn set_muted(&self, slot: Slot, muted: bool) {
        if let Some(state) = shared().slots.lock().ok().and_then(|s| s.get(&slot).cloned()) {
            state.muted.store(muted, Ordering::Relaxed);
        }
    }

    /// Accepted and ignored, so the session drives both engines the same way: the Beam Pro's
    /// recorder asks for its tracks directly -- [`record_heard`] and [`record_surround`].
    pub fn record(&self, _into: Option<Arc<Ring>>) {}

    pub fn set_directness(&self, directness: Directness) {
        *shared().directness.lock().unwrap() = directness;
        if let Ok(slots) = shared().slots.lock() {
            for state in slots.values() {
                if let Ok(mut render) = state.render.lock() {
                    if let Some(render) = render.as_mut() {
                        render.set_directness(directness);
                    }
                }
            }
        }
    }

    pub fn status(&self, slot: Slot) -> Option<Status> {
        let state = shared().slots.lock().ok()?.get(&slot).cloned()?;
        let render = state.render.lock().ok()?;
        Some(Status {
            layout: render.as_ref().map(|r| r.layout()).or(Some(state.width)).filter(|_| render.is_some()),
            sounding: layout_from_code(state.sounding.load(Ordering::Relaxed)),
            peak: f32::from_bits(state.peak.load(Ordering::Relaxed)),
            muted: state.muted.load(Ordering::Relaxed),
            gain: f32::from_bits(state.gain.load(Ordering::Relaxed)),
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
    use crate::stage::Channel;

    /// Ten milliseconds, in frames: so much is fed and asked for at a time.
    const PIECE: usize = 480;

    /// There is one output, which every test's sound is mixed into: so one test at a time.
    static ALONE: Mutex<()> = Mutex::new(());

    /// One window's sound, and what is heard of it.
    struct Window {
        slot: Slot,
        feed: fn(Option<Slot>, &[i16], usize),
        /// What a recording has of it, as speakers.
        surround: Arc<Ring>,
    }

    impl Window {
        /// So many pieces of its sound arrive, the first with a click at its start or not.
        fn arrives(&self, pieces: usize, click: bool) {
            for piece in 0..pieces {
                let mut pcm = [0i16; PIECE * 2];
                pcm[..2].fill(if click && piece == 0 { 20_000 } else { 0 });
                (self.feed)(Some(self.slot), &pcm, 2);
            }
        }

        /// So many are played, and as many arrive meanwhile or none: when a click is heard, in frames
        /// from now, and when a recording has it.
        fn plays(&self, pieces: usize, arrive: bool) -> (Option<usize>, Option<usize>) {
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
        fn late(&self) -> usize {
            self.arrives(1, true);
            let (heard, recorded) = self.plays(100, true);
            let (heard, recorded) = (heard.expect("it is heard"), recorded.expect("it is recorded"));
            assert!(heard.abs_diff(recorded) < 48, "heard after {heard} frames, and in the recording after {recorded}");
            heard / 48
        }
    }

    #[test]
    fn a_sound_is_back_where_it_was_after_a_link_or_an_output_that_stood_still() {
        // One test for both kinds of sound: there is one output, which all of it is mixed into.
        let _alone = ALONE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let engine = Engine { rate: 48_000 };
        let surround = Arc::new(Ring::new(48_000 * SURROUND_CHANNELS));
        record_surround(Some(surround.clone()));
        for (slot, feed, (ahead, most)) in [(1, feed as fn(_, &_, _), FROM_AFAR_MS), (2, feed_local, FROM_HERE_MS)] {
            engine.open(slot, Width::Stereo);
            let at = |channel, y: f64| Speaker { channel, direction: Some(glam::DVec3::new(1.0, y, 0.0).normalize()) };
            engine.aim(slot, vec![at(Channel::FrontLeft, 0.3), at(Channel::FrontRight, -0.3)], 0.0);
            let window = Window { slot, feed, surround: surround.clone() };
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
        record_surround(None);
    }

    #[test]
    fn every_sound_is_heard_with_the_one_head_there_is() {
        /// A head that says which directions it was asked for: to open one takes a quarter of a second.
        struct Asked(Arc<Mutex<Vec<glam::DVec3>>>);
        impl Spatialise for Asked {
            fn ears_into(&self, direction: glam::DVec3, out: &mut Ears) {
                self.0.lock().unwrap().push(direction);
                out.blank(1);
            }
            fn taps(&self) -> usize {
                1
            }
        }
        let _alone = ALONE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let engine = Engine { rate: 48_000 };
        let asked = Arc::new(Mutex::new(Vec::new()));
        let before = std::mem::replace(&mut *shared().head.lock().unwrap(), OneHead::of(Box::new(Asked(asked.clone()))));
        // Two windows, and in one of them a sound that comes to have more channels.
        for (slot, channels) in [(11, 2), (12, 2), (12, 6)] {
            engine.open(slot, Width::Full);
            let place = crate::stage::Stage { yaw: slot as f64, pitch: 0.0, half_width: 0.3 };
            engine.aim(slot, crate::stage::place(Layout::Surround714, &place, glam::DQuat::IDENTITY), 0.0);
            asked.lock().unwrap().clear();
            feed_local(Some(slot), &vec![0; PIECE * channels], channels);
            // All but the one that has no direction.
            assert_eq!(asked.lock().unwrap().len(), if channels == 6 { 5 } else { channels }, "{channels} channels in window {slot}");
        }
        *shared().head.lock().unwrap() = before;
        engine.close(11);
        engine.close(12);
    }
}
