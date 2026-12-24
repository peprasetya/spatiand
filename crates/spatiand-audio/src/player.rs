//! A sound that is handed to the room, on Linux: an application's on a host.
//!
//! The phone's and the Mac's engine is handed such a sound too and renders it itself (`server_fed.rs`, whose
//! `Player` is this one's like). Here every window has a sink, and what plays into it is rendered
//! ([`crate::server`]), so a sound from elsewhere is a stream that plays into that sink as an application of this
//! machine does; and one that has no window plays into the default output. PipeWire asks for the next of it with
//! every cycle of the graph, and what it is given is decided where it is on every device, in [`crate::cushion`].
//!
//! Until 2026-12-24 this was a `pw-cat` for each sound, fed through a pipe: what was in it could not be left out any
//! more, what it had read ahead could not be seen, and its start took so long that the first of a sound was
//! gathered here meanwhile.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use spatiand_pipewire::{Client, Fills, State, Stream, Wish};

use crate::cushion::{Cushion, Gaps, Held, FROM_AFAR_LINUX_MS};
use crate::ring::Ring;
use crate::server::{connection, positions, sink_name, Slot, SURROUND_SINK};
use crate::stage::Layout;

const RATE: usize = 48_000;

/// So much of a sound there is room for, in frames: a quarter of a second.
const ROOM: usize = RATE / 4;
/// For so long nothing is left out of what a new stream plays, in frames: what has gathered while it was made is the
/// beginning of the sound, and a click is no more than that.
const BEGINNING: usize = RATE;
/// A stream with nothing to play for this long lets its output sleep, in frames. Long, as a host sends nothing while
/// there is silence, and an output that sleeps takes a moment to wake.
const RESTS: usize = 60 * RATE;

/// Which recording takes the surround track, counted from one; none while there is none. See
/// [`crate::server::Engine::record`].
pub(crate) static RECORDING: AtomicU32 = AtomicU32::new(0);

/// What hands over one sound, on one thread at a time.
pub struct Player {
    client: Option<Arc<Client>>,
    playing: Option<Playing>,
    gaps: Gaps,
}

struct Playing {
    channels: usize,
    /// The slot of the window it is heard at, or none.
    at: Option<Slot>,
    sound: Arc<Sound>,
    stream: Stream,
    /// The same for a recording's surround track, and for which recording.
    copy: Option<(u32, Stream)>,
}

/// What the audio thread has of it too.
struct Sound {
    held: Held,
    /// Where all that is heard of it goes as well, for the surround track.
    copy: Mutex<Option<Arc<Ring>>>,
}

impl Player {
    /// Of a sound that is to be handed over and whose window is not known yet, so many frames are worth keeping.
    pub const WAITS: usize = ROOM;

    /// One for a sound from another computer.
    pub fn from_afar() -> Player {
        Player::over(connection())
    }

    fn over(client: Option<Arc<Client>>) -> Player {
        Player { client, playing: None, gaps: Gaps::default() }
    }

    /// The next of it, interleaved 16-bit, `channels` of it: heard at this slot's window, or as it is where it has
    /// none, as a VR application's own mix.
    pub fn feed(&mut self, slot: Option<Slot>, pcm: &[i16], channels: usize) {
        let (Some(client), Some(layout)) = (&self.client, Layout::from_count(channels)) else { return };
        let sound: Vec<f32> = pcm[..pcm.len() / channels * channels].iter().map(|sample| f32::from(*sample) / 32768.0).collect();
        if sound.is_empty() {
            return;
        }
        if self.playing.as_ref().is_none_or(|playing| (playing.at, playing.channels) != (slot, channels)) {
            // One that only moves goes on where it was. Its stream has ended before the next one begins, as this is
            // done in the order it is asked for: what is held has one reader at a time.
            let held = self.playing.take().filter(|playing| playing.channels == channels).map(|playing| playing.sound);
            let held = held.unwrap_or_else(|| Arc::new(Sound::of(channels)));
            *lock(&held.copy) = None;
            let stream = play(client, slot, layout, held.clone());
            self.playing = Some(Playing { channels, at: slot, sound: held, stream, copy: None });
        }
        let playing = self.playing.as_mut().expect("it was just made");
        playing.goes_with_the_recording(client, layout);
        let now = Instant::now();
        self.gaps.more_comes(&playing.sound.held, now);
        if let Some((times, too_old)) = self.gaps.tell(Duration::from_secs(10), now) {
            let (into, late) = (into(slot), too_old * 1000 / RATE);
            log::info!("spatial audio: what plays into {into} was interrupted {times} time(s), and {late} ms of it came too late to be played");
        }
        playing.sound.held.write(&sound, None);
        playing.stream.plays_on();
    }

    /// Nothing more of it is heard, nor what is in hand: its window has closed.
    pub fn stop(&mut self) {
        self.playing = None;
    }
}

impl Playing {
    /// One that plays as it comes is in a recording's stereo track by being on the output, but the surround track is
    /// made of windows. So while one is recorded it plays into that as well, where its stereo lands on the front pair
    /// as it was mixed.
    fn goes_with_the_recording(&mut self, client: &Client, layout: Layout) {
        let recording = if self.at.is_none() { RECORDING.load(Ordering::Relaxed) } else { 0 };
        if self.copy.as_ref().map_or(0, |(which, _)| *which) == recording {
            return;
        }
        *lock(&self.sound.copy) = None;
        self.copy = (recording > 0).then(|| {
            let ring = Arc::new(Ring::new(ROOM * self.channels));
            let stream = play_beside(client, layout, ring.clone());
            *lock(&self.sound.copy) = Some(ring);
            (recording, stream)
        });
    }
}

impl Sound {
    fn of(channels: usize) -> Sound {
        Sound { held: Held::new(ROOM, channels, 0), copy: Mutex::new(None) }
    }
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(|e| e.into_inner())
}

fn into(slot: Option<Slot>) -> String {
    slot.map_or("the default output".into(), sink_name)
}

/// What PipeWire asks for the next of a sound.
struct Plays {
    sound: Arc<Sound>,
    channels: usize,
    /// How much it has been asked for since it began, and how much of that was silence at the end of it, in frames.
    asked: usize,
    silent: usize,
}

impl Plays {
    fn of(sound: Arc<Sound>, channels: usize) -> Plays {
        Plays { sound, channels, asked: 0, silent: 0 }
    }
}

impl Fills<f32> for Plays {
    fn fill(&mut self, out: &mut [f32]) {
        const CUSHION: Cushion = Cushion::of(FROM_AFAR_LINUX_MS, RATE);
        let frames = out.len() / self.channels;
        let most = if self.asked < BEGINNING { ROOM } else { CUSHION.most };
        let read = self.sound.held.read(Cushion { most, ..CUSHION }, out, None);
        self.asked = self.asked.saturating_add(frames);
        self.silent = if read.silent { self.silent.saturating_add(frames) } else { 0 };
        if self.silent >= RESTS {
            self.asked = 0;
        }
        // Whoever has it is about to give it another, or none.
        if let Some(copy) = self.sound.copy.try_lock().ok().as_deref().and_then(Option::as_ref) {
            copy.write(out);
        }
    }

    fn rests(&self) -> bool {
        self.silent >= RESTS && !self.sound.held.waits()
    }
}

fn play(client: &Client, slot: Option<Slot>, layout: Layout, sound: Arc<Sound>) -> Stream {
    let name = into(slot);
    let mut properties = vec![("media.role", "Music"), ("node.name", "spatiand.remote"), ("node.description", "Spatiand, from another computer"), ("node.latency", "1920/48000")];
    if slot.is_some() {
        properties.push(("target.object", &name));
    }
    let wish = Wish { name: "from another computer", properties: &properties, rate: RATE as u32, positions: &positions(layout) };
    client.plays(&wish, Plays::of(sound, layout.count()), {
        let name = name.clone();
        move |now| match now {
            State::There => log::info!("spatial audio: a sound from another computer plays into {name}"),
            State::Failed(why) => log::warn!("spatial audio: a sound from another computer does not play into {name}: {why}"),
            State::Channels(_) | State::Gone => {}
        }
    })
}

/// The same sound into the recording's surround track, once it is heard: from `ring`, as it is played.
fn play_beside(client: &Client, layout: Layout, ring: Arc<Ring>) -> Stream {
    let properties = [("node.name", "spatiand.remote.surround"), ("node.description", "Spatiand, for the recording"), ("target.object", SURROUND_SINK), ("node.dont-reconnect", "true")];
    let wish = Wish { name: "for the recording", properties: &properties, rate: RATE as u32, positions: &positions(layout) };
    let mut begun = false;
    let fill = move |out: &mut [f32]| {
        if !std::mem::replace(&mut begun, true) {
            // What was heard while this was made.
            ring.clear();
        }
        ring.read(out);
    };
    client.plays(&wish, fill, |now| {
        if let State::Failed(why) = now {
            log::warn!("spatial audio: a sound from another computer is not in the surround track: {why}");
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use spatiand_pipewire::made_up::{PipeWire, LONG};

    const CYCLE: usize = 1024;

    const fn ms(ms: usize) -> usize {
        RATE * ms / 1000
    }

    /// A sound of which every frame says which it is, from one, and every channel its place; and what is heard of it.
    struct Asked {
        plays: Plays,
        sent: usize,
        heard: Vec<usize>,
    }

    impl Asked {
        fn new(channels: usize) -> Asked {
            Asked { plays: Plays::of(Arc::new(Sound::of(channels)), channels), sent: 0, heard: Vec::new() }
        }

        fn arrives(&mut self, frames: usize) {
            let channels = self.plays.channels;
            let sound: Vec<f32> = (self.sent + 1..=self.sent + frames).flat_map(|n| (0..channels).map(move |channel| n as f32 + channel as f32 / 16.0)).collect();
            self.plays.sound.held.write(&sound, None);
            self.sent += frames;
        }

        fn cycle(&mut self) {
            let mut out = vec![9.0; CYCLE * self.plays.channels];
            self.plays.fill(&mut out);
            self.heard.extend(out.chunks(self.plays.channels).map(|frame| {
                let all = |(channel, sample): (usize, &f32)| *sample == if frame[0] == 0.0 { 0.0 } else { frame[0] + channel as f32 / 16.0 };
                assert!(frame.iter().enumerate().all(all), "each channel has its own: {frame:?}");
                frame[0] as usize
            }));
        }

        /// The sound comes as it is made, ten milliseconds at a time.
        fn goes_on(&mut self, frames: usize) {
            let (from, sent) = (self.heard.len(), self.sent);
            while self.heard.len() < from + frames {
                self.cycle();
                let due = (self.heard.len() - from) / ms(10) * ms(10);
                self.arrives(due - (self.sent - sent));
            }
        }

        fn later(&self) -> usize {
            self.sent - self.heard.last().expect("something")
        }
    }

    #[test]
    fn a_click_is_heard_whole_however_long_its_stream_takes_to_be_made() {
        for channels in [2, 6, 8, 12] {
            let mut asked = Asked::new(channels);
            asked.arrives(ms(240));
            while asked.heard.len() < RATE {
                asked.cycle();
            }
            asked.heard.retain(|n| *n > 0);
            assert!(asked.heard.iter().copied().eq(1..=ms(240)), "{} of {}, {channels} channels", asked.heard.len(), ms(240));
        }
    }

    #[test]
    fn what_goes_on_is_not_late_for_how_long_its_stream_took_to_be_made() {
        let mut asked = Asked::new(2);
        asked.arrives(ms(240));
        asked.goes_on(ms(900));
        assert!(asked.later() > ms(200), "{}", asked.later());
        asked.goes_on(ms(1000));
        assert!(asked.later() <= ms(60) + 2 * CYCLE, "{}", asked.later());
        // It was left out once, in one piece.
        assert_eq!(asked.heard.windows(2).filter(|two| two[1] != two[0] + 1).count(), 1);
    }

    #[test]
    fn its_output_sleeps_a_minute_after_the_last_of_it_and_no_sooner() {
        let mut asked = Asked::new(2);
        asked.goes_on(ms(500));
        let cycles = |asked: &mut Asked, frames: usize| (0..frames / CYCLE).for_each(|_| asked.cycle());
        cycles(&mut asked, 59 * RATE);
        assert!(!asked.plays.rests());
        cycles(&mut asked, 2 * RATE);
        assert!(asked.plays.rests());
        // It comes again: it is not to sleep before any of that is heard, and it begins as it did.
        asked.arrives(ms(200));
        assert!(!asked.plays.rests());
        let from = asked.heard.len();
        cycles(&mut asked, ms(500));
        assert_eq!(asked.heard[from..].iter().filter(|n| **n > 0).count(), ms(200));
        assert!(!asked.plays.rests());
    }

    #[test]
    fn a_sound_is_heard_at_its_window_and_then_as_it_comes_and_in_a_recording() {
        let Some(mut made) = PipeWire::made_up() else { return };
        let client = Arc::new(Client::start(made.options()).expect("a thread"));
        // A window's sink, the recording's, and the glasses; and what each has heard.
        let sinks = [sink_name(7), SURROUND_SINK.to_string(), "glasses".to_string()].map(|name| {
            let heard: Arc<Mutex<Vec<f32>>> = Arc::default();
            let hears = heard.clone();
            let properties = [("media.class", "Audio/Sink"), ("node.name", &*name)];
            let wish = Wish { name: &name, properties: &properties, rate: RATE as u32, positions: &positions(Layout::Stereo) };
            let stream = client.records(&wish, move |sound: &[f32]| lock(&hears).extend(sound), |_| {});
            (name, heard, stream)
        });
        let mut player = Player::over(Some(client.clone()));
        let hears = |player: &mut Player, slot, made: &PipeWire, from: &str, to: &str, level: i16| {
            player.feed(slot, &[level; 2 * ms(10)], 2);
            for ear in ["FL", "FR"] {
                made.join(&format!("{from}:output_{ear}"), &format!("{to}:playback_{ear}"));
            }
            let (_, heard, _) = sinks.iter().find(|(name, ..)| name == to).expect("one of them");
            lock(heard).clear();
            let end = Instant::now() + LONG;
            let level = f32::from(level) / 32768.0;
            while !lock(heard).contains(&level) {
                assert!(Instant::now() < end, "{from} is not heard at {to}");
                player.feed(slot, &[(level * 32768.0) as i16; 2 * ms(10)], 2);
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        hears(&mut player, Some(7), &made, "spatiand.remote", &sink_name(7), 1000);
        hears(&mut player, None, &made, "spatiand.remote", "glasses", 2000);
        RECORDING.store(1, Ordering::Relaxed);
        hears(&mut player, None, &made, "spatiand.remote.surround", SURROUND_SINK, 3000);
        // PipeWire is started again.
        made.stop();
        made.start();
        hears(&mut player, None, &made, "spatiand.remote", "glasses", 4000);
        hears(&mut player, None, &made, "spatiand.remote.surround", SURROUND_SINK, 5000);
        RECORDING.store(0, Ordering::Relaxed);
        player.feed(None, &[1; 4], 2);
        assert!(player.playing.as_ref().is_some_and(|playing| playing.copy.is_none()));
        player.stop();
        assert!(player.playing.is_none());
    }
}
