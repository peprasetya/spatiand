//! Where the sound goes, and the clock it keeps.
//!
//! The device asks for samples when it wants them, on a thread of its own, and is given the
//! next of what the decoder has made. Each block of samples knows what moment of the film it
//! belongs to, so the moment being *heard* is known exactly -- and that is the film's clock:
//! pictures are shown against it, never the other way round, because an ear notices a sound
//! that stumbles long before an eye notices a picture a few milliseconds late.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[cfg(not(target_os = "linux"))]
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

/// How much decoded sound waits to be heard, in seconds: enough that a busy moment is not a
/// gap, little enough that a seek does not keep the decoder busy filling it.
const AHEAD: f64 = 0.35;

/// Samples for every channel in turn, and when in the film the first of them is.
pub(crate) struct Block {
    pub samples: Vec<f32>,
    /// How many channels `samples` has, which must be the voice's.
    pub channels: u16,
    /// Not a number, for a block whose packet did not say.
    pub time: f64,
    pub serial: u64,
}

#[derive(Default)]
struct Waiting {
    blocks: VecDeque<(Vec<f32>, f64, u64)>,
    /// How far into the first block the device has got, in samples.
    taken: usize,
    /// Samples waiting, over all blocks.
    samples: usize,
}

/// The film's time as last heard: this moment of the film reaches the ear at `at`.
#[derive(Clone, Copy)]
struct Heard {
    time: f64,
    at: Instant,
    serial: u64,
    /// The device is being given sound, so time is passing.
    running: bool,
    /// The moment of the film just after the last sound the device was given: where the film is
    /// once that has been heard, if no more comes.
    through: f64,
}

struct Inner {
    waiting: Mutex<Waiting>,
    heard: Mutex<Option<Heard>>,
    paused: AtomicBool,
    volume: AtomicU32,
    /// How fast the film is going: a second of sound heard is this many seconds of film.
    speed: AtomicU32,
    rate: u32,
    channels: u16,
    /// Where the sound was going has gone (the room's socket closed, PipeWire stopped, the device
    /// unplugged): nothing is heard any more, so the film keeps time by the wall instead. PipeWire
    /// comes back by itself: see `back`.
    dead: AtomicBool,
    /// Whether that is there again, and this has not been played on into it ([`Sound::play_on`]).
    back: AtomicBool,
    /// Rung when room is made for more, when what waits is thrown away, and when the voice
    /// dies, is made again or leaves the mix: the decoder waits on it for room. Every voice a
    /// sound is given in turn has the same one, so a decoder waiting on the old voice is told.
    bell: std::sync::Arc<crate::bell::Bell>,
    /// Told when the output has taken the last of what waited, or the voice has died
    /// ([`Sound::on_drained`]); every voice a sound is given in turn has the same, as the bell.
    drained: std::sync::Arc<Drained>,
}

/// What a voice tells when the output has taken the last of what waited for it, or it has died:
/// the film's player, whose end then comes (`Player::over_in`, `Player::ended`).
#[derive(Default)]
struct Drained(Mutex<Option<Box<dyn Fn() + Send + Sync>>>);

impl Drained {
    /// Told -- but never waited for from the output's own call (`try`): one being set meanwhile
    /// is not told this once.
    fn tell(&self, from_output: bool) {
        let held = if from_output { self.0.try_lock().ok() } else { self.0.lock().ok() };
        if let Some(told) = held.as_ref().and_then(|h| h.as_ref()) {
            told();
        }
    }
}

pub(crate) struct Sound {
    /// Its voice in the mix: made again, of another count of channels, when a track of another
    /// count is chosen (`Sound::reshape`).
    inner: Mutex<std::sync::Arc<Inner>>,
    /// The output it is mixed into, with whatever else shares it.
    bus: std::sync::Arc<Bus>,
}

/// Sounds that go out as one: one stream into the room -- one output, mixed here -- rather than
/// one each. Every sound in it keeps its own clock (what of *it* is being heard), so a film
/// still keeps time.
///
/// A film's sound (a player's own) has a group of its own.
#[derive(Clone, Default)]
pub struct SoundGroup(std::sync::Arc<Bus>);

impl SoundGroup {
    pub fn new() -> SoundGroup {
        SoundGroup::default()
    }

    /// A group handed to the room under `key` (see `spatiand_app::App::set_sound_key`), not the
    /// application's own name: placed at the window that says it is this.
    pub fn keyed(key: &str) -> SoundGroup {
        let group = SoundGroup::default();
        *group.0.key.lock().unwrap() = Some(key.to_string());
        group
    }
}

#[derive(Default)]
struct Bus {
    voices: Mutex<Vec<std::sync::Arc<Inner>>>,
    /// The output, open while there is a voice to hear; its rate and channels.
    out: Mutex<Option<(Going, u32, u16)>>,
    dead: std::sync::Arc<AtomicBool>,
    /// The name it is handed to the room under, if not the application's.
    key: Mutex<Option<String>>,
    /// Rung when a voice may have something to give again -- sound offered to one that had
    /// none, one played on -- and when the output is closed: its writer rests on it meanwhile.
    wake: std::sync::Arc<crate::bell::Bell>,
}

/// Each count of channels the room and the Deck's sink place, by name, in order.
fn channel_names(channels: u16) -> &'static [&'static str] {
    match channels {
        1 => &["MONO"],
        2 => &["FL", "FR"],
        6 => &["FL", "FR", "FC", "LFE", "RL", "RR"],
        8 => &["FL", "FR", "FC", "LFE", "RL", "RR", "SL", "SR"],
        10 => &["FL", "FR", "FC", "LFE", "RL", "RR", "TFL", "TFR", "TRL", "TRR"],
        _ => &["FL", "FR", "FC", "LFE", "RL", "RR", "SL", "SR", "TFL", "TFR", "TRL", "TRR"],
    }
}

/// The fewest channels that hold every one of these voices' own.
fn covering(counts: impl Iterator<Item = u16>) -> u16 {
    let counts: Vec<u16> = counts.collect();
    let holds = |layout: u16, voice: u16| {
        let names = channel_names(layout);
        channel_names(voice).iter().all(|n| names.contains(n) || (*n == "MONO" && names.contains(&"FL")))
    };
    crate::audio::SPATIAND_LAYOUTS.iter().map(|(c, _)| *c).find(|&layout| counts.iter().all(|&v| holds(layout, v))).unwrap_or(12)
}

impl Bus {
    /// The output's call: every voice's sound for the moment `at`, added together.
    fn mix(&self, out: &mut [f32], channels: u16, at: Instant, scratch: &mut Vec<f32>) {
        out.fill(0.0);
        let frames = out.len() / channels.max(1) as usize;
        let names = channel_names(channels);
        let voices = self.voices.lock().unwrap().clone();
        for voice in voices {
            let own = voice.channels as usize;
            scratch.resize(frames * own, 0.0);
            voice.fill(scratch, at);
            if own == channels as usize {
                for (to, from) in out.iter_mut().zip(scratch.iter()) {
                    *to += from;
                }
                continue;
            }
            // Each of the voice's channels to the output's of the same name; a mono voice to
            // the front two, as a voice from the middle.
            // Only places the output has: a count of channels with no names of its own here (a
            // device of four) is given the twelve's names, which run past its frame.
            let to: Vec<Vec<(usize, f32)>> = channel_names(own as u16)
                .iter()
                .map(|n| match names.iter().position(|m| m == n).filter(|&i| i < channels as usize) {
                    Some(i) => vec![(i, 1.0)],
                    None if *n == "MONO" && channels >= 2 => vec![(0, std::f32::consts::FRAC_1_SQRT_2), (1, std::f32::consts::FRAC_1_SQRT_2)],
                    None => Vec::new(),
                })
                .collect();
            for f in 0..frames {
                for (c, targets) in to.iter().enumerate() {
                    let v = scratch[f * own + c];
                    for &(i, gain) in targets {
                        out[f * channels as usize + i] += v * gain;
                    }
                }
            }
        }
    }

    /// Whether any voice has sound to give now: not dead or paused, and something waiting.
    fn giving(&self) -> bool {
        self.voices.lock().unwrap().iter().any(|voice| !voice.dead.load(Ordering::Relaxed) && !voice.paused.load(Ordering::Relaxed) && voice.waiting.lock().unwrap().samples > 0)
    }

    /// Where the output has gone: none of its voices is heard any more.
    fn died(&self) {
        self.dead.store(true, Ordering::Relaxed);
        let voices = self.voices.lock().unwrap().clone();
        for voice in voices {
            voice.back.store(false, Ordering::Relaxed);
            voice.dead.store(true, Ordering::Relaxed);
            voice.bell.ring();
            voice.drained.tell(false);
        }
    }

    /// The output is there, for the first time or again, and `say` says so. Whoever has a voice in it plays on, from
    /// where that is by now.
    #[cfg(target_os = "linux")]
    fn lives(&self, say: impl FnOnce()) {
        let voices = self.voices.lock().unwrap();
        self.dead.store(false, Ordering::Relaxed);
        for voice in voices.iter().filter(|voice| voice.dead.load(Ordering::Relaxed)) {
            voice.back.store(true, Ordering::Release);
        }
        say();
    }

    /// The output was waited for and is not there: dead until it is. Whether that is so -- it may have come this
    /// moment, which is not said a second time: [`Bus::lives`] is over by now, or still to begin.
    #[cfg(target_os = "linux")]
    fn is_late(&self, there: &std::sync::mpsc::Receiver<()>) -> bool {
        let _voices = self.voices.lock().unwrap();
        let late = there.try_recv().is_err();
        if late {
            self.dead.store(true, Ordering::Relaxed);
        }
        late
    }
}

#[cfg(not(target_os = "linux"))]
enum Going {
    Device(#[allow(dead_code)] cpal::Stream),
    /// Into the room: the thread writing to the session's socket, the word that stops it, and
    /// the bell that wakes it to hear that word.
    Room(std::sync::Arc<AtomicBool>, std::sync::Arc<crate::bell::Bell>),
}

#[cfg(not(target_os = "linux"))]
impl Going {
    /// The machine's own sound device, which has the channels it has: a voice into it is made
    /// for those, and does not ask for it to be opened again with more.
    fn is_device(&self) -> bool {
        matches!(self, Going::Device(_))
    }
}

#[cfg(not(target_os = "linux"))]
impl Drop for Going {
    fn drop(&mut self) {
        if let Going::Room(stop, wake) = self {
            stop.store(true, Ordering::Relaxed);
            wake.ring();
        }
    }
}
// SAFETY: the stream is made, played, and then only ever dropped; nothing calls into it from
// two threads.
#[cfg(not(target_os = "linux"))]
unsafe impl Send for Going {}

/// On the Deck and other Linux: the stream in PipeWire, the connection it is made over, and the word
/// that stops the thread mixing for it.
#[cfg(target_os = "linux")]
struct Going {
    stop: std::sync::Arc<AtomicBool>,
    wake: std::sync::Arc<crate::bell::Bell>,
    _playing: spatiand_pipewire::Pieces,
    _client: std::sync::Arc<spatiand_pipewire::Client>,
}

#[cfg(target_os = "linux")]
impl Going {
    /// A stream takes whatever channels it is made with, and the sink places them.
    fn is_device(&self) -> bool {
        false
    }
}

#[cfg(target_os = "linux")]
impl Drop for Going {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.wake.ring();
    }
}

/// This program's one connection to PipeWire, while any sound is held.
#[cfg(target_os = "linux")]
fn pipewire() -> Result<std::sync::Arc<spatiand_pipewire::Client>, String> {
    static ONE: Mutex<std::sync::Weak<spatiand_pipewire::Client>> = Mutex::new(std::sync::Weak::new());
    let mut one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(client) = one.upgrade() {
        return Ok(client);
    }
    let client = spatiand_pipewire::Client::start(Default::default()).map_err(|e| format!("no thread for sound: {e}"))?;
    let client = std::sync::Arc::new(client);
    *one = std::sync::Arc::downgrade(&client);
    Ok(client)
}

impl Sound {
    fn inner(rate: u32, channels: u16, bell: std::sync::Arc<crate::bell::Bell>, drained: std::sync::Arc<Drained>) -> std::sync::Arc<Inner> {
        std::sync::Arc::new(Inner {
            waiting: Mutex::new(Waiting::default()),
            heard: Mutex::new(None),
            paused: AtomicBool::new(false),
            // `SPATIAND_MEDIA_MUTE=1` keeps the device and its clock and plays nothing: a film
            // looked at by a test should not be heard by whoever is at the machine.
            volume: AtomicU32::new(if std::env::var_os("SPATIAND_MEDIA_MUTE").is_some() { 0f32 } else { 1f32 }.to_bits()),
            speed: AtomicU32::new(1f32.to_bits()),
            rate,
            channels,
            dead: AtomicBool::new(false),
            back: AtomicBool::new(false),
            bell,
            drained,
        })
    }

    /// The voice, as it is now.
    fn voice(&self) -> std::sync::Arc<Inner> {
        self.inner.lock().unwrap().clone()
    }

    /// Made for a track of `wanted` channels, where it was made for another count: its voice
    /// made again, and the output opened again if it now needs more channels (or fewer) -- as
    /// [`Sound::open_in`] makes them. Into the machine's own device the voice has the device's
    /// channels whatever the track's, and nothing changes. What was waiting is dropped: a track
    /// is changed with a seek. A track of six channels chosen after one of two was mixed down to
    /// the first one's two, its centre (the dialogue) and its rears heard from the front pair.
    pub(crate) fn reshape(&self, wanted: u16) -> Result<(), String> {
        let own = crate::audio::nearest_placeable(wanted.max(1));
        let old = self.voice();
        let bus = &self.bus;
        let mut out = bus.out.lock().unwrap();
        if old.channels == own || matches!(&*out, Some((going, _, _)) if going.is_device()) {
            return Ok(());
        }
        let others: Vec<u16> = bus.voices.lock().unwrap().iter().filter(|v| !std::sync::Arc::ptr_eq(v, &old)).map(|v| v.channels).collect();
        let needed = covering(others.into_iter().chain([own]));
        // A test's voice has no output to open again.
        if out.is_some() {
            let fits = matches!(&*out, Some((_, _, channels)) if *channels == needed) && !bus.dead.load(Ordering::Relaxed);
            if !fits {
                *out = None;
                bus.dead.store(false, Ordering::Relaxed);
                let opened = Sound::open_output(bus, needed)?;
                for voice in bus.voices.lock().unwrap().iter() {
                    voice.dead.store(bus.dead.load(Ordering::Relaxed), Ordering::Relaxed);
                }
                *out = Some(opened);
            }
        }
        let rate = out.as_ref().map_or(old.rate, |(_, rate, _)| *rate);
        let new = Sound::inner(rate, own, old.bell.clone(), old.drained.clone());
        new.volume.store(old.volume.load(Ordering::Relaxed), Ordering::Relaxed);
        new.speed.store(old.speed.load(Ordering::Relaxed), Ordering::Relaxed);
        new.paused.store(old.paused.load(Ordering::Relaxed), Ordering::Relaxed);
        {
            let mut voices = bus.voices.lock().unwrap();
            voices.retain(|v| !std::sync::Arc::ptr_eq(v, &old));
            new.dead.store(bus.dead.load(Ordering::Relaxed), Ordering::Relaxed);
            voices.push(new.clone());
        }
        *self.inner.lock().unwrap() = new;
        // A block made for the old voice is now refused at once rather than waited with.
        old.bell.ring();
        Ok(())
    }

    pub(crate) fn set_speed(&self, speed: f32) {
        // From where the film is now, at the new pace.
        let now = self.time_now();
        if let (Some(heard), Some(now)) = (self.voice().heard.lock().unwrap().as_mut(), now) {
            heard.time = now;
            heard.at = Instant::now();
        }
        self.voice().speed.store(speed.to_bits(), Ordering::Relaxed);
    }

    /// A sound for a track of `wanted` channels, mixed into `group`'s output -- opened now if
    /// it is not, or opened again with more channels if this needs channels it has not.
    pub(crate) fn open_in(group: &SoundGroup, wanted: u16) -> Result<Sound, String> {
        let bus = group.0.clone();
        let own = crate::audio::nearest_placeable(wanted.max(1));
        let mut out = bus.out.lock().unwrap();
        let needed = covering(bus.voices.lock().unwrap().iter().map(|v| v.channels).chain([own]));
        let fits = matches!(&*out, Some((going, _, channels)) if *channels == needed || going.is_device()) && !bus.dead.load(Ordering::Relaxed);
        if !fits {
            // Closed first: the old output's thread stops before the new one starts.
            *out = None;
            bus.dead.store(false, Ordering::Relaxed);
            let (going, rate, channels) = Sound::open_output(&bus, needed)?;
            for voice in bus.voices.lock().unwrap().iter() {
                voice.dead.store(bus.dead.load(Ordering::Relaxed), Ordering::Relaxed);
            }
            *out = Some((going, rate, channels));
        }
        let rate = out.as_ref().map_or(48_000, |(_, rate, _)| *rate);
        // Into the machine's device (no room to hand the sound to), the voice is made for the
        // device's own channels, and the decoder's resampler mixes the track down (or up) to them
        // as FFmpeg mixes: a 5.1 film into a stereo device lost its centre -- the dialogue --
        // its LFE and its rears, each placed only where the device had a channel of its name.
        let own = match out.as_ref() {
            Some((going, _, channels)) if going.is_device() => *channels,
            _ => own,
        };
        let inner = Sound::inner(rate, own, Default::default(), Default::default());
        {
            let mut voices = bus.voices.lock().unwrap();
            inner.dead.store(bus.dead.load(Ordering::Relaxed), Ordering::Relaxed);
            voices.push(inner.clone());
        }
        drop(out);
        Ok(Sound { inner: Mutex::new(inner), bus })
    }

    /// The output itself, for `channels` channels: the room's, or the machine's if there is
    /// no room to hand it to.
    #[cfg(not(target_os = "linux"))]
    fn open_output(bus: &std::sync::Arc<Bus>, channels: u16) -> Result<(Going, u32, u16), String> {
        match Sound::open_room(bus, channels) {
            Some(out) => Ok(out),
            None => Sound::open_device(bus),
        }
    }

    /// **Into the room**, where there is a session to hand sound to (the Mac, the Beam Pro):
    /// every channel of the film, placed at its window through Spatiand's HRTF and under the
    /// window's own mute and volume -- not straight out of the machine's speakers past it. The
    /// session's side is `crates/spatiand/src/own.rs`'s `sound`.
    #[cfg(not(target_os = "linux"))]
    fn open_room(bus: &std::sync::Arc<Bus>, wanted: u16) -> Option<(Going, u32, u16)> {
        use std::io::Write;
        if std::env::var("SPATIAND_MEDIA_ROOM").as_deref() == Ok("off") {
            return None;
        }
        let path = std::path::PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join("spatiand-sound");
        let mut socket = std::os::unix::net::UnixStream::connect(&path).ok()?;
        let channels = crate::audio::nearest_placeable(wanted.max(1));
        let rate = 48_000u32;
        let mut head = b"SPSN".to_vec();
        head.extend_from_slice(&channels.to_le_bytes());
        head.extend_from_slice(&rate.to_le_bytes());
        // Whose sound it is: the session gives that application's windows the slot.
        let app = bus.key.lock().unwrap().clone().or_else(|| std::env::var("SPATIAND_APP_ID").ok()).unwrap_or_else(|| "id.prasetya.spatiand.spatireel".into());
        head.extend_from_slice(&(app.len() as u16).to_le_bytes());
        head.extend_from_slice(app.as_bytes());
        socket.write_all(&head).ok()?;
        let feed = std::sync::Arc::downgrade(bus);
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let wake = bus.wake.clone();
        std::thread::Builder::new()
            .name("film-to-room".into())
            .spawn(move || {
                // As the Deck's writer does, heard about this much after it is written. The
                // session waits for no player: one that writes nothing holds up no other (own.rs).
                const BEHIND: Duration = Duration::from_millis(60);
                let mut bytes = Vec::new();
                write_on_clock(&feed, &wake, &stopped, channels, rate, BEHIND, |block| {
                    bytes.resize(block.len() * 2, 0);
                    for (sample, out) in block.iter().zip(bytes.chunks_exact_mut(2)) {
                        out.copy_from_slice(&((sample.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
                    }
                    match socket.write_all(&bytes) {
                        Ok(()) => true,
                        Err(e) => {
                            // Closed on purpose: nothing to say, and nobody else's voices to
                            // mark -- the bus may have another output by now.
                            if !stopped.load(Ordering::Relaxed) {
                                log::warn!("the room stopped taking sound: {e}");
                                if let Some(feed) = feed.upgrade() {
                                    feed.died();
                                }
                            }
                            false
                        }
                    }
                });
            })
            .ok()?;
        log::info!("sound: {channels} channels at {rate} Hz into the room, placed at the window");
        Some((Going::Room(stop, bus.wake.clone()), rate, channels))
    }

    /// The machine's own sound device, for a film played with no room around it.
    #[cfg(not(target_os = "linux"))]
    fn open_device(bus: &std::sync::Arc<Bus>) -> Result<(Going, u32, u16), String> {
        let device = cpal::default_host().default_output_device().ok_or("this machine has nowhere for sound to go")?;
        let supported = device.default_output_config().map_err(|e| format!("the sound device would not say what it takes: {e}"))?;
        let config: cpal::StreamConfig = supported.config();
        let (rate, channels) = (config.sample_rate, config.channels);
        let feed = std::sync::Arc::downgrade(bus);
        let failed = feed.clone();
        let mut scratch = Vec::new();
        let stream = device
            .build_output_stream(
                config,
                move |out: &mut [f32], info: &cpal::OutputCallbackInfo| {
                    let stamp = info.timestamp();
                    // How long from now until what is written here is heard.
                    let delay = stamp.playback.duration_since(stamp.callback);
                    match feed.upgrade() {
                        Some(feed) => feed.mix(out, channels, Instant::now() + delay, &mut scratch),
                        None => out.fill(0.0),
                    }
                },
                move |e| {
                    log::warn!("the sound device: {e}");
                    // A device gone (unplugged): nothing will be heard from it again.
                    if e.kind() == cpal::ErrorKind::DeviceNotAvailable {
                        if let Some(bus) = failed.upgrade() {
                            bus.died();
                        }
                    }
                },
                None,
            )
            .map_err(|e| format!("the sound device would not open: {e}"))?;
        stream.play().map_err(|e| format!("the sound device would not start: {e}"))?;
        log::info!("sound: {channels} channels at {rate} Hz");
        Ok((Going::Device(stream), rate, channels))
    }

    /// A stream in PipeWire for a track of `wanted` channels.
    ///
    /// It is this process's own, whose environment is where Spatiand says which window's sink its sound
    /// is for (`PIPEWIRE_PROPS`, docs/apps.md). The sink places channels by what they are, so the track is
    /// given one of the counts it knows, each channel named: a 5.1 film's six stay six and are heard from
    /// six places.
    ///
    /// The bus is dead for as long as there is no PipeWire to hear it, and is no longer as soon as there is.
    #[cfg(target_os = "linux")]
    fn open_output(bus: &std::sync::Arc<Bus>, wanted: u16) -> Result<(Going, u32, u16), String> {
        Sound::open_stream(bus, wanted, pipewire()?)
    }

    #[cfg(target_os = "linux")]
    fn open_stream(bus: &std::sync::Arc<Bus>, wanted: u16, client: std::sync::Arc<spatiand_pipewire::Client>) -> Result<(Going, u32, u16), String> {
        use spatiand_pipewire::{position, State, Wish};
        /// What a window's sink has is heard about this much later: the room's own way to the ears. (Of the 70 ms
        /// that a `pw-cat` was reckoned with here until 2026-12-24, 38 lay before the sink, measured.)
        const BEHIND: Duration = Duration::from_millis(32);
        /// What waits for PipeWire: what the film's own threads may be late by.
        const WAITS: Duration = Duration::from_millis(40);
        let channels = crate::audio::nearest_placeable(wanted.max(1));
        let positions: Vec<u32> = channel_names(channels).iter().map(|name| position::named(name).expect("a place of PipeWire's")).collect();
        let rate = 48_000u32;
        let wish = Wish {
            name: "Playback",
            properties: &[("node.name", "spatiand-media"), ("media.role", "Movie"), ("node.latency", "1920/48000")],
            rate,
            positions: &positions,
        };
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let (feed, wake, stopped) = (std::sync::Arc::downgrade(bus), bus.wake.clone(), stop.clone());
        let mut scratch = Vec::new();
        let gives = move |out: &mut [f32], clock: &spatiand_pipewire::Clock| {
            let Some(bus) = giving(&feed, &wake, &stopped) else { return false };
            bus.mix(out, channels, clock.next() + BEHIND, &mut scratch);
            true
        };
        let (feed, stopped) = (std::sync::Arc::downgrade(bus), stop.clone());
        let (heard, is_heard) = std::sync::mpsc::channel();
        let told = move |state| {
            let Some(bus) = feed.upgrade().filter(|_| !stopped.load(Ordering::Relaxed)) else { return };
            match state {
                State::There => bus.lives(|| _ = heard.send(())),
                State::Channels(_) => {}
                State::Gone => {
                    log::warn!("sound: PipeWire has gone; what plays keeps time without it until it is back");
                    bus.died();
                }
                State::Failed(why) => {
                    log::warn!("sound: PipeWire does not take it: {why}");
                    bus.died();
                }
            }
        };
        let playing = client.plays_in_pieces("film-speaker", &wish, rate as usize / 100, WAITS, gives, told).map_err(|e| format!("no thread for sound: {e}"))?;
        // There in some ten milliseconds, where there is a PipeWire. Without, nothing is waited for to be heard.
        if is_heard.recv_timeout(Duration::from_millis(250)).is_err() && bus.is_late(&is_heard) {
            log::warn!("sound: no PipeWire takes it yet; what plays keeps time without it until one does");
        }
        log::info!("sound: {channels} channels at {rate} Hz into PipeWire ({})", channel_names(channels).join(","));
        Ok((Going { stop, wake: bus.wake.clone(), _playing: playing, _client: client }, rate, channels))
    }

    /// A voice in an output of its own, over this connection to PipeWire: a test's.
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn over(wanted: u16, client: std::sync::Arc<spatiand_pipewire::Client>) -> Sound {
        let bus = std::sync::Arc::new(Bus::default());
        let (going, rate, channels) = Sound::open_stream(&bus, wanted, client).expect("a thread");
        *bus.out.lock().unwrap() = Some((going, rate, channels));
        let inner = Sound::inner(rate, channels, Default::default(), Default::default());
        inner.dead.store(bus.dead.load(Ordering::Relaxed), Ordering::Relaxed);
        bus.voices.lock().unwrap().push(inner.clone());
        Sound { inner: Mutex::new(inner), bus }
    }

    /// A voice in an output of its own that nothing pulls from: a test's, which hears it by
    /// hand ([`Sound::pull`]).
    #[cfg(test)]
    pub(crate) fn unpulled(wanted: u16) -> Sound {
        let bus = std::sync::Arc::new(Bus::default());
        let inner = Sound::inner(48_000, crate::audio::nearest_placeable(wanted.max(1)), Default::default(), Default::default());
        bus.voices.lock().unwrap().push(inner.clone());
        Sound { inner: Mutex::new(inner), bus }
    }

    /// Hear `seconds` of what is waiting, as an output's call does, heard from `at`.
    #[cfg(test)]
    pub(crate) fn pull(&self, seconds: f64, at: Instant) -> Vec<f32> {
        let mut out = vec![0f32; (seconds * self.voice().rate as f64) as usize * self.voice().channels as usize];
        self.voice().fill(&mut out, at);
        out
    }

    /// The output gone, as when PipeWire is stopped.
    #[cfg(test)]
    pub(crate) fn unplug(&self) {
        self.bus.died();
    }

    pub(crate) fn rate(&self) -> u32 {
        self.voice().rate
    }

    pub(crate) fn channels(&self) -> u16 {
        self.voice().channels
    }

    /// Whether the sound is still going anywhere.
    pub(crate) fn alive(&self) -> bool {
        !self.voice().dead.load(Ordering::Relaxed)
    }

    /// Whether it has nowhere to go but could again: then [`Sound::play_on`].
    pub(crate) fn is_back(&self) -> bool {
        self.voice().back.load(Ordering::Acquire)
    }

    /// Where its output is back, what is offered from now on is heard.
    pub(crate) fn play_on(&self) {
        let voice = self.voice();
        if voice.back.swap(false, Ordering::AcqRel) {
            *voice.waiting.lock().unwrap() = Waiting::default();
            voice.dead.store(false, Ordering::Relaxed);
        }
    }

    /// Take a block if there is room for it; `false` is "not yet". Sound with nowhere to go is
    /// taken and dropped, so that the decoders go on.
    pub(crate) fn offer(&self, block: &Block) -> bool {
        if !self.alive() {
            return true;
        }
        let voice = self.voice();
        // Made for the voice before the one there is now: not to be heard.
        if block.channels != voice.channels {
            return true;
        }
        let mut waiting = voice.waiting.lock().unwrap();
        let most = (AHEAD * voice.rate as f64) as usize * voice.channels as usize;
        if waiting.samples >= most {
            return false;
        }
        let had = waiting.samples;
        waiting.samples += block.samples.len();
        waiting.blocks.push_back((block.samples.clone(), block.time, block.serial));
        drop(waiting);
        // Something to give where there was nothing: the output's writer, resting, goes on.
        if had == 0 {
            self.bus.wake.ring_if_waited();
        }
        true
    }

    /// Offer a block, waiting while there is no room for it -- until the output has made some,
    /// or `given_up` says the block is no longer wanted. Nothing here wakes on a clock: what
    /// could change the answer rings the voice's bell, and `given_up`'s own causes (the film
    /// stopping, a seek) are rung by [`Sound::clear`] and [`Sound::stop`], which come with them.
    pub(crate) fn offer_waiting(&self, block: &Block, mut given_up: impl FnMut() -> bool) {
        let bell = self.voice().bell.clone();
        // Asked first: the room a seek makes is not for a block of before it.
        bell.wait_while(|| !given_up() && !self.offer(block));
        // Given up on in the moment between that and the offer: all that waits is as old.
        if given_up() {
            *self.voice().waiting.lock().unwrap() = Waiting::default();
        }
    }

    pub(crate) fn clear(&self) {
        let voice = self.voice();
        *voice.waiting.lock().unwrap() = Waiting::default();
        let mut heard = voice.heard.lock().unwrap();
        if let Some(heard) = heard.as_mut() {
            heard.running = false;
        }
        drop(heard);
        voice.bell.ring();
    }

    pub(crate) fn empty(&self) -> bool {
        self.voice().waiting.lock().unwrap().samples == 0
    }

    /// **`told` once the output has taken the last of what waits** ([`Sound::empty`] from not),
    /// from the output's own call, and when the voice dies: what a film's end waits for once its
    /// time has passed (`Player::over_in`), which was looked at every 8 ms until it came.
    pub(crate) fn on_drained(&self, told: impl Fn() + Send + Sync + 'static) {
        *self.voice().drained.0.lock().unwrap() = Some(Box::new(told));
    }

    pub(crate) fn set_paused(&self, paused: bool) {
        // Frozen where it is, and started again from there.
        let now = self.time_now();
        self.voice().paused.store(paused, Ordering::Relaxed);
        // Started again with nothing waiting to be heard -- the sound ended before the
        // pictures -- time goes on from here as it did before the pause: held until the next
        // block, which is not coming, it stood the film still for good.
        let nothing = !paused && self.voice().waiting.lock().unwrap().samples == 0;
        if let (Some(heard), Some(now)) = (self.voice().heard.lock().unwrap().as_mut(), now) {
            heard.time = now;
            heard.at = Instant::now();
            heard.running = nothing;
        }
        // Played on with sound waiting: the output's writer, resting while it was paused, goes on.
        if !paused {
            self.bus.wake.ring_if_waited();
        }
    }

    pub(crate) fn set_volume(&self, volume: f32) {
        self.voice().volume.store(volume.clamp(0.0, 1.5).to_bits(), Ordering::Relaxed);
    }

    fn time_now(&self) -> Option<f64> {
        let heard = (*self.voice().heard.lock().unwrap())?;
        let now = Instant::now();
        let speed = f32::from_bits(self.voice().speed.load(Ordering::Relaxed)) as f64;
        Some(if heard.running && now >= heard.at {
            heard.time + (now - heard.at).as_secs_f64() * speed
        } else if heard.running {
            heard.time - (heard.at - now).as_secs_f64() * speed
        } else {
            heard.time
        })
    }

    /// The moment of the film being heard, once something since the seek numbered `serial` has
    /// been.
    pub(crate) fn time(&self, serial: u64) -> Option<f64> {
        let heard = (*self.voice().heard.lock().unwrap())?;
        if heard.serial != serial {
            return None;
        }
        self.time_now()
    }

    /// The moment of the film just after the last sound given to the output since the seek
    /// numbered `serial`: where the film is once that has been heard, if nothing more comes.
    pub(crate) fn heard_through(&self, serial: u64) -> Option<f64> {
        let heard = (*self.voice().heard.lock().unwrap())?;
        (heard.serial == serial).then_some(heard.through)
    }

    /// Out of the mix; the output closes when nothing is left in it.
    pub(crate) fn stop(&self) {
        let mut out = self.bus.out.lock().unwrap();
        let mut voices = self.bus.voices.lock().unwrap();
        let voice = self.voice();
        voices.retain(|v| !std::sync::Arc::ptr_eq(v, &voice));
        if voices.is_empty() {
            drop(voices);
            out.take();
        }
        voice.bell.ring();
    }
}

impl Drop for Sound {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Whether sound from overhead is heard as such, so that a track with objects is worth twelve channels
/// (`crate::objects`): where a room of Spatiand's places it. On Linux the room, and a host for the
/// room at its other end, names the sink of what it starts in its environment. Without one the
/// sound goes to the machine's own output, which hardly ever has a ceiling, and there PipeWire
/// folds twelve channels down: before 1.4.10 it left the four overhead out, and it halves them
/// since, where FFmpeg's own decoder gives all of the track in the channels under the objects.
#[cfg(target_os = "linux")]
pub(crate) fn overhead_is_heard() -> bool {
    room_is_named(|name| std::env::var(name).ok())
}

/// Whether an environment names a sink of the room's (`spatiand.window.7`) or a host's
/// (`spatiand-host.<application>`), in PipeWire's way or PulseAudio's.
#[cfg(target_os = "linux")]
fn room_is_named(environment: impl Fn(&str) -> Option<String>) -> bool {
    ["PIPEWIRE_PROPS", "PULSE_SINK"].iter().any(|name| environment(name).is_some_and(|sink| sink.contains("spatiand")))
}

/// Elsewhere what the output takes says it: a room's twelve channels, or the device's own.
#[cfg(not(target_os = "linux"))]
pub(crate) fn overhead_is_heard() -> bool {
    true
}

/// The bus, once a voice in it has sound to give; none once the output is closed. Until then it rests
/// on the bus's bell. The bus is held only while it is looked at -- it closes its output when it goes,
/// which is what wakes this.
fn giving(feed: &std::sync::Weak<Bus>, wake: &crate::bell::Bell, stopped: &AtomicBool) -> Option<std::sync::Arc<Bus>> {
    loop {
        if stopped.load(Ordering::Relaxed) {
            return None;
        }
        let bus = feed.upgrade()?;
        if bus.giving() {
            return Some(bus);
        }
        drop(bus);
        wake.wait_while(|| !stopped.load(Ordering::Relaxed) && feed.upgrade().is_some_and(|bus| !bus.giving()));
    }
}

/// An output's writer: the bus's sound a hundredth of a second at a time, on the clock, handed
/// to `write` (`false` from it ends the writer), heard `behind` after it is written -- for as
/// long as any voice has sound to give. While none has (every film paused, or nothing decoded
/// yet, or the sound over) it rests on the bus's bell, which a voice given sound again or
/// played on rings, and the output's close; and then begins again from now, never with a burst
/// to catch up. It wrote silence on the clock, a hundred times a second, for as long as a film
/// stood paused; what is heard is the same, since a voice with nothing to give gave silence and
/// moved no clock.
#[cfg(any(test, not(target_os = "linux")))]
fn write_on_clock(
    feed: &std::sync::Weak<Bus>,
    wake: &crate::bell::Bell,
    stopped: &AtomicBool,
    channels: u16,
    rate: u32,
    behind: Duration,
    mut write: impl FnMut(&[f32]) -> bool,
) {
    let step = Duration::from_millis(10);
    let mut block = vec![0f32; (rate as usize / 100) * channels as usize];
    let mut scratch = Vec::new();
    let mut due = Instant::now();
    loop {
        let asked = Instant::now();
        let Some(bus) = giving(feed, wake, stopped) else { return };
        if asked.elapsed() > step {
            // It rested.
            due = Instant::now();
        }
        let now = Instant::now();
        if now < due {
            std::thread::sleep(due - now);
        } else if now - due > Duration::from_millis(250) {
            // Held up -- the machine slept, or stalled: start again from now and not with a
            // burst to catch up.
            due = now;
        }
        due += step;
        bus.mix(&mut block, channels, Instant::now() + behind, &mut scratch);
        drop(bus);
        if !write(&block) {
            return;
        }
    }
}

impl Inner {
    /// The device's call: fill `out`, all of which will be heard starting at `at`.
    fn fill(&self, out: &mut [f32], at: Instant) {
        let volume = f32::from_bits(self.volume.load(Ordering::Relaxed));
        let mut written = 0;
        let mut first: Option<(f64, u64)> = None;
        let mut through = None;
        let mut drained = false;
        if !self.paused.load(Ordering::Relaxed) {
            let mut guard = self.waiting.lock().unwrap();
            let waiting = &mut *guard;
            while written < out.len() {
                let taken = waiting.taken;
                let Some((samples, time, serial)) = waiting.blocks.front() else { break };
                if first.is_none() && time.is_finite() {
                    // The moment of the film the first sample written here belongs to.
                    let speed = f32::from_bits(self.speed.load(Ordering::Relaxed)) as f64;
                    let into = (taken / self.channels as usize) as f64 / self.rate as f64 * speed;
                    let before = (written / self.channels as usize) as f64 / self.rate as f64 * speed;
                    first = Some((time + into - before, *serial));
                }
                let take = (samples.len() - taken).min(out.len() - written);
                for (to, from) in out[written..written + take].iter_mut().zip(&samples[taken..taken + take]) {
                    *to = from * volume;
                }
                written += take;
                waiting.taken += take;
                waiting.samples -= take;
                if time.is_finite() {
                    let speed = f32::from_bits(self.speed.load(Ordering::Relaxed)) as f64;
                    through = Some(time + (waiting.taken / self.channels as usize) as f64 / self.rate as f64 * speed);
                }
                if waiting.taken >= samples.len() {
                    waiting.blocks.pop_front();
                    waiting.taken = 0;
                }
            }
            drained = written > 0 && waiting.samples == 0;
        }
        out[written..].fill(0.0);
        // Room made: a decoder waiting for it is told. Only then, and only if one waits -- this
        // is the output's own call, which must not be kept.
        if written > 0 {
            self.bell.ring_if_waited();
        }
        let mut heard = self.heard.lock().unwrap();
        match first {
            Some((time, serial)) => *heard = Some(Heard { time, at, serial, running: true, through: through.unwrap_or(time) }),
            // Nothing to give. Time goes on from where it was -- at the end of a film whose
            // sound is shorter than its pictures, that is what keeps the pictures coming.
            None => {}
        }
        drop(heard);
        // The last of it taken: told, after the time it is heard through is set.
        if drained {
            self.drained.tell(true);
        }
    }
}

/// Sound made by something other than a film -- the assistant's voice -- played as a film's is:
/// into the room at the window its group names, or the machine's speakers where there is no
/// room. Pushed as it is made; what would wait more than a third of a second is dropped, so a
/// source that runs ahead never builds up a delay.
pub struct Stream {
    sound: Sound,
    /// Resampling from the source's rate, carried from one push to the next.
    phase: f64,
    last: Vec<f32>,
}

impl Stream {
    /// Open for sound of `channels` channels, mixed into `group`'s output.
    pub fn open_in(group: &SoundGroup, channels: u16) -> Result<Stream, String> {
        let sound = Sound::open_in(group, channels.max(1))?;
        let last = vec![0.0; sound.channels() as usize];
        Ok(Stream { sound, phase: 0.0, last })
    }

    /// Interleaved samples of `channels` channels at `rate` a second.
    pub fn push(&mut self, samples: &[f32], channels: usize, rate: u32) {
        let channels = channels.max(1);
        let frames = samples.len() / channels;
        if frames == 0 {
            return;
        }
        let out_channels = self.sound.channels() as usize;
        let step = rate as f64 / self.sound.rate() as f64;
        let mut out = Vec::with_capacity(((frames as f64 / step) as usize + 2) * out_channels);
        let pick = |frame: &[f32], c: usize| -> f32 {
            // Missing channels from those there are: mono to both, stereo's two to the front.
            if c < frame.len() {
                frame[c]
            } else if frame.len() == 1 {
                frame[0]
            } else {
                0.0
            }
        };
        let mut position = self.phase;
        while position <= (frames - 1) as f64 {
            let a = position.floor() as isize;
            let t = (position - a as f64) as f32;
            let b = ((a + 1) as usize).min(frames - 1);
            let later = &samples[b * channels..b * channels + channels];
            for c in 0..out_channels {
                let before = if a < 0 { *self.last.get(c).unwrap_or(&0.0) } else { pick(&samples[a as usize * channels..a as usize * channels + channels], c) };
                out.push(before * (1.0 - t) + pick(later, c) * t);
            }
            position += step;
        }
        self.phase = position - frames as f64;
        let tail = &samples[(frames - 1) * channels..frames * channels];
        self.last = (0..out_channels).map(|c| pick(tail, c)).collect();
        self.sound.play_on();
        let _ = self.sound.offer(&Block { samples: out, channels: out_channels as u16, time: f64::NAN, serial: 0 });
    }

    pub fn set_volume(&self, volume: f32) {
        self.sound.set_volume(volume);
    }

    /// Drop what was pushed and not yet handed on: it is not to be heard (an assistant told to
    /// be quiet). What the output already has -- a few hundredths of a second -- is still heard.
    pub fn clear(&self) {
        self.sound.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A track with objects is worth twelve channels where a room or a host has named a sink for the
    /// sound; on a desktop they went to two loudspeakers, and what was overhead was lost on the way.
    #[cfg(target_os = "linux")]
    #[test]
    fn overhead_is_heard_where_a_room_is_named() {
        let heard = |name: &'static str, sink: &'static str| room_is_named(|asked| (asked == name).then(|| sink.to_string()));
        assert!(heard("PIPEWIRE_PROPS", "{ target.object = \"spatiand.window.7\" }"));
        assert!(heard("PULSE_SINK", "spatiand-host.film"));
        assert!(!heard("PULSE_SINK", "alsa_output.pci-0000_04_00.5.analog-stereo"));
        assert!(!room_is_named(|_| None));
    }

    /// A voice of more channels than an output whose count has no names here (a device of four)
    /// is mixed into the channels it has, and nothing is written past them: it indexed past the
    /// frame, and past the end of the buffer at its last.
    #[test]
    fn a_voice_is_mixed_only_into_the_channels_there_are() {
        let bus = Bus::default();
        let voice = Sound::inner(48_000, 6, Default::default(), Default::default());
        {
            let mut waiting = voice.waiting.lock().unwrap();
            let samples = vec![0.5f32; 6 * 64];
            waiting.samples = samples.len();
            waiting.blocks.push_back((samples, 0.0, 0));
        }
        bus.voices.lock().unwrap().push(voice);
        let mut out = vec![0f32; 4 * 64];
        bus.mix(&mut out, 4, Instant::now(), &mut Vec::new());
        // FL, FR, FC and LFE are the device's four, by the names the twelve give them.
        assert!(out.iter().all(|&v| (v - 0.5).abs() < 1e-6), "{:?}", &out[..8]);
    }

    /// A block waiting for room as the film is moved is let go of, and not put into the room the
    /// move made: up to a tenth of a second of the old place was heard at the new one, at every
    /// move of a film being heard, whose decoder always waits so.
    #[test]
    fn a_block_waiting_as_the_film_is_moved_is_not_heard_after_it() {
        use std::sync::Arc;
        let sound = Arc::new(Sound::unpulled(2));
        let block = |serial| Block { samples: vec![0.1; 48_000], channels: 2, time: 0.0, serial };
        assert!(sound.offer(&block(0)));
        let moved = Arc::new(AtomicBool::new(false));
        let (decoder, given_up) = (sound.clone(), moved.clone());
        let waits = std::thread::spawn(move || decoder.offer_waiting(&block(0), || given_up.load(Ordering::SeqCst)));
        std::thread::sleep(Duration::from_millis(100));
        assert!(!waits.is_finished(), "there was room for it");
        // As the reader moves: the number first, then what waits is thrown away.
        moved.store(true, Ordering::SeqCst);
        sound.clear();
        waits.join().unwrap();
        assert!(sound.empty(), "a block of before the move waits to be heard after it");
    }

    /// An output's writer writes on the clock only while a voice has sound to give: not before
    /// any is decoded, not while the film is paused, not once it is all heard; it goes on when
    /// sound is offered or the film plays on, and ends when the output is closed. It wrote
    /// silence a hundred times a second for as long as a film stood paused.
    #[test]
    fn the_writer_rests_while_nothing_is_to_be_heard() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::Arc;
        let sound = Sound::unpulled(2);
        let stopped = Arc::new(AtomicBool::new(false));
        let written = Arc::new(AtomicUsize::new(0));
        let (feed, wake, stop, count) = (Arc::downgrade(&sound.bus), sound.bus.wake.clone(), stopped.clone(), written.clone());
        let writer = std::thread::spawn(move || {
            write_on_clock(&feed, &wake, &stop, 2, 48_000, Duration::ZERO, |_| {
                count.fetch_add(1, Ordering::SeqCst);
                true
            })
        });
        let still_for = |what: &str| {
            let before = written.load(Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(300));
            assert_eq!(written.load(Ordering::SeqCst), before, "written to {what}");
        };
        let grows = |what: &str| {
            let before = written.load(Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(100));
            assert!(written.load(Ordering::SeqCst) > before, "nothing written {what}");
        };
        still_for("before any sound was offered");
        // A third of a second of sound, all the voice takes at once.
        assert!(sound.offer(&Block { samples: vec![0.1; 48_000 / 3 * 2], channels: 2, time: 0.0, serial: 0 }));
        grows("once sound was offered");
        sound.set_paused(true);
        std::thread::sleep(Duration::from_millis(30));
        still_for("while paused");
        sound.set_paused(false);
        grows("once played on");
        std::thread::sleep(Duration::from_millis(400));
        still_for("once it was all heard");
        stopped.store(true, Ordering::SeqCst);
        sound.bus.wake.ring();
        let until = Instant::now() + Duration::from_secs(1);
        while !writer.is_finished() {
            assert!(Instant::now() < until, "the writer did not end when its output closed");
            std::thread::yield_now();
        }
        writer.join().unwrap();
    }

    /// What is heard at an output with these channels, each piece with when it came.
    #[cfg(target_os = "linux")]
    type Ears = (spatiand_pipewire::Stream, std::sync::mpsc::Receiver<(Instant, Vec<f32>)>);
    #[cfg(target_os = "linux")]
    fn ears(client: &spatiand_pipewire::Client, channels: u16) -> Ears {
        let (says, heard) = std::sync::mpsc::channel();
        let positions: Vec<u32> = channel_names(channels).iter().map(|name| spatiand_pipewire::position::named(name).unwrap()).collect();
        let sink = [("media.class", "Audio/Sink"), ("node.name", "ears"), ("node.latency", "512/48000")];
        let wish = spatiand_pipewire::Wish { name: "ears", properties: &sink, rate: 48_000, positions: &positions };
        (client.records(&wish, move |sound: &[f32]| drop(says.send((Instant::now(), sound.to_vec()))), |_| {}), heard)
    }

    /// A film's six channels are heard whole, each from its own place, and when the film's clock says; nothing is while
    /// it is paused; and where PipeWire is stopped and started the voice is dead meanwhile and then heard again.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_films_channels_are_heard_from_pipewire_when_its_clock_says() {
        use spatiand_pipewire::made_up::{PipeWire, LONG};
        let Some(mut made) = PipeWire::made_up() else { return };
        let client = std::sync::Arc::new(spatiand_pipewire::Client::start(made.options()).expect("a thread"));
        let (_stream, heard) = ears(&client, 6);
        let sound = std::sync::Arc::new(Sound::over(6, client.clone()));
        assert!(sound.alive());
        let join = |made: &PipeWire| for name in channel_names(6) {
            made.join(&format!("spatiand-media:output_{name}"), &format!("ears:playback_{name}"));
        };
        join(&made);
        // Each frame says which it is, and each channel its own.
        let sample = |frame: usize, channel: usize| ((frame % 100_000) * 8 + channel + 1) as f32 / (1 << 20) as f32;
        let feeds = sound.clone();
        let ends = std::sync::Arc::new(AtomicBool::new(false));
        let ended = ends.clone();
        let decoder = std::thread::spawn(move || {
            let mut at = 0;
            while !ended.load(Ordering::Relaxed) {
                let samples: Vec<f32> = (at..at + 1024).flat_map(|frame| (0..6).map(move |channel| sample(frame, channel))).collect();
                let block = Block { samples, channels: 6, time: at as f64 / 48_000.0, serial: 0 };
                while !feeds.offer(&block) && !ended.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                at += 1024;
            }
        });
        // The next so many frames that are heard: the first of them, and how far the film's clock was from each piece.
        let next = |frames: usize| {
            let (mut first, mut last, mut apart, mut so_far) = (None, None::<usize>, Vec::new(), 0);
            while so_far < frames {
                let (now, piece) = heard.recv_timeout(LONG).expect("it is heard");
                for (place, frame) in piece.chunks_exact(6).enumerate() {
                    // Nothing yet; or its channels are being joined, one after the other.
                    if frame.iter().all(|sample| *sample == 0.0) || first.is_none() && frame.contains(&0.0) {
                        continue;
                    }
                    let is = (frame[0] * (1 << 20) as f32) as usize / 8;
                    assert!((0..6).all(|channel| frame[channel] == sample(is, channel)), "{frame:?} is not frame {is}");
                    assert!(last.is_none_or(|last| is == (last + 1) % 100_000), "{is} after {last:?}");
                    so_far += 1;
                    if place == 0 && first.is_some() {
                        // The room's way to the ears is what is left between the two.
                        let clock = sound.time(0).expect("it is heard") - now.elapsed().as_secs_f64();
                        apart.push((is as f64 / 48_000.0 - clock) * 1e3);
                    }
                    first.get_or_insert(is);
                    last = Some(is);
                }
            }
            apart.sort_by(f64::total_cmp);
            (first.unwrap(), last.unwrap(), apart)
        };
        let (first, _, apart) = next(48_000);
        println!("in the sink {:.1} ms before the clock says it is heard, {:.1} to {:.1}", apart[apart.len() / 2], apart[2], apart[apart.len() - 3]);
        // PipeWire itself may lose the first cycle: see the test of a window's first sound, in spatiand-audio.
        assert!(first == 0 || first == 512, "from frame {first}");
        assert!(apart[2] > 26.0 && apart[apart.len() - 3] < 38.0, "{apart:?}");
        // Paused, and played on with what comes next: nothing is lost, and nothing heard between.
        sound.set_paused(true);
        std::thread::sleep(Duration::from_millis(100));
        while heard.try_recv().is_ok() {}
        std::thread::sleep(Duration::from_millis(300));
        assert!(heard.try_iter().all(|(_, piece)| piece.iter().all(|sample| *sample == 0.0)), "heard while paused");
        sound.set_paused(false);
        next(4_800);
        made.stop();
        let until = Instant::now() + LONG;
        while sound.alive() {
            assert!(Instant::now() < until, "it is not said that there is nowhere for it to go");
            std::thread::sleep(Duration::from_millis(5));
        }
        made.start();
        while !sound.is_back() {
            assert!(Instant::now() < until, "it is not heard again");
            std::thread::sleep(Duration::from_millis(5));
        }
        while heard.try_recv().is_ok() {}
        join(&made);
        assert!(!sound.alive());
        sound.play_on();
        next(4_800);
        ends.store(true, Ordering::Relaxed);
        decoder.join().unwrap();
        // Let go of, it leaves the graph, and its thread ends.
        let bus = std::sync::Arc::downgrade(&sound.bus);
        drop(sound);
        assert!(bus.upgrade().is_none());
    }

    /// PipeWire takes the sound just as it is given up on, before that and after: heard in the end each time.
    #[test]
    #[cfg(target_os = "linux")]
    fn an_output_that_comes_as_it_is_given_up_on_is_heard() {
        let (say, there) = std::sync::mpsc::channel();
        let bus = Bus::default();
        bus.lives(|| say.send(()).unwrap());
        assert!(!bus.is_late(&there) && !bus.dead.load(Ordering::Relaxed), "it has come, and is given up on");
        assert!(bus.is_late(&there) && bus.dead.load(Ordering::Relaxed));
        let voice = Sound::inner(48_000, 2, Default::default(), Default::default());
        voice.dead.store(true, Ordering::Relaxed);
        bus.voices.lock().unwrap().push(voice.clone());
        bus.lives(|| say.send(()).unwrap());
        assert!(!bus.dead.load(Ordering::Relaxed) && voice.back.load(Ordering::Relaxed), "it came after, and plays on");
        // Both at once, however they fall.
        for _ in 0..2_000 {
            let (say, there) = std::sync::mpsc::channel();
            let bus = Bus::default();
            std::thread::scope(|both| {
                both.spawn(|| bus.lives(|| _ = say.send(())));
                bus.is_late(&there);
            });
            assert!(!bus.dead.load(Ordering::Relaxed));
        }
    }

    /// Without any PipeWire a sound is opened all the same, and says at once that it is not heard.
    #[test]
    #[cfg(target_os = "linux")]
    fn without_pipewire_a_voice_is_dead_and_what_is_offered_it_is_taken() {
        let nowhere = std::env::temp_dir().join("no-pipewire-here").to_string_lossy().into_owned();
        let client = spatiand_pipewire::Client::start(spatiand_pipewire::Options { properties: vec![("remote.name".into(), nowhere)], ..Default::default() }).expect("a thread");
        let sound = Sound::over(2, std::sync::Arc::new(client));
        assert!(!sound.alive());
        assert!((0..100).all(|_| sound.offer(&Block { samples: vec![0.1; 9600], channels: 2, time: 0.0, serial: 0 })));
    }
}
