//! A remote application's sound, played where its window is.
//!
//! The host sends each application's sound on a stream of its own (see
//! `spatiand_stream::audio`). Here each stream gets a player — a `pw-cat` fed on its standard
//! input — aimed at the sink of that application's window, which is the same kind of sink a
//! local application plays into, and so is placed in the room the same way: a video playing in
//! a remote browser sounds from the browser.
//!
//! Which sink that is, is the compositor's to say, because the compositor is what gives a window
//! its sink. It says so through [`set_sinks`]; a player looks it up and moves when it changes —
//! the sound usually starts before the window has been placed. With nowhere to aim, or spatial
//! sound turned off, it plays on the default output, which is still better than on a computer in
//! another room.
//!
//! **The pipe is the buffer.** Sound over WiFi arrives in bursts, so something has to hold a
//! little back. That something is the pipe into `pw-cat`: what has arrived goes straight into it,
//! as far as the [`CUSHION`] goes, and `pw-cat` draws on it at its own steady rate. An
//! earlier attempt gathered the sound here instead, waiting for 60 ms every time the queue
//! emptied — but the queue empties constantly, because everything in it is pushed into the
//! pipe at once, so it waited every few milliseconds and stuttered far worse than the jitter
//! it was meant to absorb: "ran dry 99 times in 10 s" in the log with a video playing.
//!
//! **It is kept a little ahead.** A `pw-cat` that has nothing left misses the cycles until more comes,
//! and one that is then given its sound as it arrives never comes to be ahead of it: whatever was
//! played within a minute after a pause crackled for as long as it went on. So a sound that finds
//! nothing before it begins with the cushion in hand, silence as far as it has not come yet.
//!
//! **And it is not put off.** A link that stalls delivers late and all at once, and played as it came
//! the sound would lag the picture by the length of the stall for ever after: a film's has no pause that
//! would bring it back. So what is more than the cushion waits here, where it can still be left out, and
//! once there is too much of it the oldest is, by the rule every device has (`spatiand_audio::cushion`).

use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

#[cfg(not(any(target_os = "android", target_os = "macos")))]
use spatiand_audio::cushion::Cushion;
use spatiand_stream::audio::{channel_map, frame_bytes, is_supported, AudioHeader, RATE};

/// The most sound that may wait to be taken by its player, in milliseconds: how much of it is still to
/// be played is the player's to say.
const MAX_QUEUED_MS: usize = 250;
/// Room for the cushion and more in the pipe: 170 ms, rounded to whole pages.
#[cfg(not(any(target_os = "android", target_os = "macos")))]
const PIPE_BYTES: i32 = 32 * 1024;
/// Whole frames of `ms` milliseconds of `channels`-wide sound.
const fn bytes_for(ms: usize, channels: u16) -> usize {
    let frame = frame_bytes(channels);
    RATE as usize * frame * ms / 1000 / frame * frame
}
/// How much a player has in hand as a sound begins, with silence for what has not come yet: 60 ms, what
/// it takes over WiFi (docs/remote.md has the measurements). And the most it ever has, 150: 60 for what
/// that swings by, and room for the page it may have read and not played yet, which cannot be seen from
/// here and is counted (21 ms of stereo; see [`Given::at_most`]).
#[cfg(not(any(target_os = "android", target_os = "macos")))]
const CUSHION: Cushion = Cushion::of((60, 150), RATE as usize);
/// The same for the first sound of a `pw-cat`, which gathers the rest while it starts.
#[cfg(not(any(target_os = "android", target_os = "macos")))]
const AHEAD_AT_START_MS: usize = 40;
/// How long what arrives together may take to: what a stall of the link has held back comes all at
/// once, is as good as silence, and is not to be put off any further by some.
#[cfg(not(any(target_os = "android", target_os = "macos")))]
const TOGETHER: Duration = Duration::from_millis(4);
/// For so long nothing is left out of what a new `pw-cat` plays: what has gathered while it started is
/// the beginning of the sound, and a click is no more than that.
#[cfg(not(any(target_os = "android", target_os = "macos")))]
const BEGINNING: Duration = Duration::from_secs(1);
/// A player with nothing to play for this long lets go of its output.
///
/// Long, because the host sends nothing during silence, and every pause in a video used to
/// end in a fresh `pw-cat` — whose start is itself a glitch — when the sound came back.
const IDLE: Duration = Duration::from_secs(60);

/// Whether a recording is taking the surround track; see `crate::record`.
static RECORDING: AtomicBool = AtomicBool::new(false);

/// Say a recording has started or stopped.
///
/// A remote application that plays to the default output rather than into a window -- a VR
/// viewer, whose own mix is already turned with the head -- is in the recording's stereo
/// track by being on the output, but the surround track is made of windows. So while
/// recording it also plays into the surround track's sink, where its stereo lands on the
/// front pair exactly as it was mixed.
pub fn set_recording(on: bool) {
    RECORDING.store(on, Ordering::Relaxed);
}

fn sinks() -> &'static Mutex<HashMap<String, String>> {
    static SINKS: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    SINKS.get_or_init(Default::default)
}

/// Which sink each remote application's sound belongs in, by app id. The compositor's call.
pub fn set_sinks(map: HashMap<String, String>) {
    if let Ok(mut s) = sinks().lock() {
        *s = map;
    }
}

/// The engine's slot for an application's sound, where the engine is fed rather than played
/// into: for sound that does not come from a host -- the Mac's own applications'.
#[cfg(any(target_os = "android", target_os = "macos"))]
pub fn slot_for(app_id: &str) -> Option<spatiand_audio::server::Slot> {
    sink_for(app_id).and_then(|sink| spatiand_audio::server::slot_of_sink(&sink))
}

fn sink_for(app_id: &str) -> Option<String> {
    sinks().lock().ok().and_then(|s| s.get(app_id).cloned())
}

/// Read one sound stream from the host until it ends, playing it as it comes.
pub async fn receive(mut stream: quinn::RecvStream, host: String) {
    let mut first = [0u8; 8];
    if stream.read_exact(&mut first).await.is_err() {
        return;
    }
    let Some(length) = AudioHeader::length(&first) else {
        log::warn!("remote {host}: a stream that is not sound; ignoring it");
        return;
    };
    let mut body = vec![0u8; length];
    if stream.read_exact(&mut body).await.is_err() {
        return;
    }
    let Some(header) = AudioHeader::decode(&body) else {
        log::warn!("remote {host}: a sound stream with an unreadable header");
        return;
    };
    if header.rate != RATE || !is_supported(header.channels) {
        log::warn!(
            "remote {host}: {} sends {} Hz × {}, which this cannot play yet",
            header.app,
            header.rate,
            header.channels
        );
        return;
    }
    let app_id = super::app_id(&host, &header.app);
    log::info!("remote {host}: sound from {}", header.app);
    let channels = header.channels;
    let frame = frame_bytes(channels);
    let player = Player::start(app_id, channels);
    let mut buffer = vec![0u8; 8192];
    // Bytes of an incomplete frame, held until the rest arrives: dropping or queueing half a
    // frame would swap left and right from then on.
    let mut carry: Vec<u8> = Vec::new();
    loop {
        match stream.read(&mut buffer).await {
            Ok(Some(n)) => {
                carry.extend_from_slice(&buffer[..n]);
                let whole = carry.len() / frame * frame;
                if whole > 0 {
                    player.push(&carry[..whole]);
                    carry.drain(..whole);
                }
            }
            Ok(None) | Err(_) => break,
        }
    }
    log::info!("remote {host}: sound from {} ended", header.app);
}

struct Shared {
    queue: Mutex<VecDeque<u8>>,
    stop: AtomicBool,
    /// How wide the sound is: stereo, or a surround layout for an application whose sink was
    /// asked to be one. Every size and every frame below is in terms of it.
    channels: u16,
}

/// One application's sound, on its way out through `pw-cat`.
struct Player {
    shared: Arc<Shared>,
}

impl Player {
    fn start(app_id: String, channels: u16) -> Player {
        let shared = Arc::new(Shared {
            queue: Mutex::new(VecDeque::with_capacity(bytes_for(MAX_QUEUED_MS, channels) * 2)),
            stop: AtomicBool::new(false),
            channels,
        });
        let thread = shared.clone();
        let spawned = std::thread::Builder::new()
            .name("remote-sound".into())
            .spawn(move || play(&app_id, &thread));
        if let Err(e) = spawned {
            log::warn!("remote sound: could not start a player: {e}");
        }
        Player { shared }
    }

    fn push(&self, pcm: &[u8]) {
        let Ok(mut queue) = self.shared.queue.lock() else {
            return;
        };
        queue.extend(pcm);
        // The oldest goes, in whole frames.
        let excess = queue.len().saturating_sub(bytes_for(MAX_QUEUED_MS, self.shared.channels));
        queue.drain(..excess);
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(not(any(target_os = "android", target_os = "macos")))]
struct Output {
    child: Child,
    target: Option<String>,
    given: Given,
}

/// What a `pw-cat` has been given.
#[cfg(not(any(target_os = "android", target_os = "macos")))]
struct Given {
    channels: u16,
    /// When it was started.
    since: Instant,
    /// By when it has played it all, if it has been given anything.
    until: Option<Instant>,
}

#[cfg(not(any(target_os = "android", target_os = "macos")))]
impl Given {
    fn nothing(channels: u16, since: Instant) -> Given {
        Given { channels, since, until: None }
    }

    /// Whether all it was given has been played by now, with so much of it unread in the pipe.
    fn played(&self, now: Instant, unread: usize) -> bool {
        unread == 0 && self.until.is_some_and(|until| now > until)
    }

    /// How much a `pw-cat` that plays may have before it, where so much is unread. What has been read
    /// need not have been played: it reads through C's own buffer, which takes a page of it. So an empty
    /// pipe alone does not say that it has run dry, and silence in the middle of a sound would be a gap.
    fn at_most(unread: usize) -> usize {
        // SAFETY: a number is asked for.
        unread + unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as usize
    }

    /// How much this one has before what it is given next.
    fn before(&self, now: Instant, unread: usize) -> usize {
        if self.until.is_none() || self.played(now, unread) {
            0
        } else {
            Given::at_most(unread)
        }
    }

    /// How much silence goes in front of the next piece, where so much of the sound is `here`.
    fn silence(&self, now: Instant, unread: usize, here: usize) -> usize {
        let frame = frame_bytes(self.channels);
        match self.until {
            None => bytes_for(AHEAD_AT_START_MS, self.channels).saturating_sub(here),
            Some(_) if self.played(now, unread) => CUSHION.silence(here / frame) * frame,
            Some(_) => 0,
        }
    }

    /// What it is given next of all that waits, once what is too old has been left out: into `chunk`,
    /// and how much silence goes in front of that. In whole frames: one byte less, and every channel
    /// after it is moved by one place for good.
    fn next(&self, now: Instant, unread: usize, waits: &mut VecDeque<u8>, chunk: &mut Vec<u8>) -> usize {
        let frame = frame_bytes(self.channels);
        if now > self.since + BEGINNING {
            // What it may have read counts as late, but not as something in hand.
            let before = self.before(now, unread);
            let too_old = (CUSHION.too_old((before + waits.len()) / frame) * frame).saturating_sub(before - unread) / frame * frame;
            waits.drain(..too_old.min(waits.len()));
        }
        let silence = self.silence(now, unread, waits.len());
        // The rest waits where it can still be left out.
        let room = (CUSHION.ahead * frame).saturating_sub(unread + silence) / frame * frame;
        chunk.clear();
        chunk.extend(waits.drain(..room.min(waits.len())));
        silence
    }

    /// How much silence goes in front of the same piece for a second player of the sound, of which the
    /// first has so much before it, and `silence` of that new: so much that this one has the same, where
    /// there is a place for any. So the two are together after every pause, and stay so.
    fn beside(&self, first: usize, silence: usize, now: Instant, unread: usize) -> usize {
        let frame = frame_bytes(self.channels);
        match self.before(now, unread) {
            some if some > 0 && silence == 0 => 0,
            some => first.saturating_sub(some) / frame * frame,
        }
    }

    /// A piece has been written, and so much is unread in the pipe.
    fn after(&mut self, now: Instant, unread: usize) {
        let per_second = RATE as usize * frame_bytes(self.channels);
        self.until = Some(now + Duration::from_secs_f64(Given::at_most(unread) as f64 / per_second as f64));
    }
}

#[cfg(not(any(target_os = "android", target_os = "macos")))]
impl Output {
    fn start(app_id: &str, target: Option<String>, channels: u16) -> Option<Output> {
        let mut command = Command::new("pw-cat");
        command.args(spatiand_platform::pipewire::raw("pw-cat")).args([
            "--playback",
            "--format",
            "s16",
            "--rate",
            &RATE.to_string(),
            "--channels",
            &channels.to_string(),
            // Said outright for anything wider than stereo: without it the channels are
            // whatever a default layout of that count is, which is not always this one.
            "--channel-map",
            channel_map(channels),
            // What pw-cat itself holds. Together with the pipe this is the jitter budget.
            "--latency",
            "40ms",
            "-P",
            &format!("{{ media.name = \"{app_id}\" }}"),
        ]);
        if let Some(sink) = &target {
            command.args(["--target", sink]);
        }
        command.arg("-");
        let child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        match child {
            Ok(child) => {
                // The pipe is where a burst waits; see the module notes.
                if let Some(stdin) = child.stdin.as_ref() {
                    use std::os::fd::AsRawFd;
                    unsafe {
                        // Scaled to the width, so a surround stream's pipe holds as many
                        // milliseconds as a stereo one's.
                        libc::fcntl(
                            stdin.as_raw_fd(),
                            libc::F_SETPIPE_SZ,
                            PIPE_BYTES * (channels as i32 / 2).max(1),
                        );
                    }
                }
                log::info!(
                    "remote sound: {app_id} plays into {}",
                    target.as_deref().unwrap_or("the default output")
                );
                Some(Output { child, target, given: Given::nothing(channels, Instant::now()) })
            }
            Err(e) => {
                log::warn!("remote sound: could not start pw-cat: {e}");
                None
            }
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "macos")))]
impl Output {
    /// How much of what was written for it, it has not read yet.
    fn unread(&self) -> usize {
        self.child.stdin.as_ref().map_or(0, unread)
    }

    /// Whether it has nothing left to play.
    fn dry(&self) -> bool {
        self.given.played(Instant::now(), self.unread())
    }

    /// Play so much silence, and this behind it: whether there is still something to play it.
    fn play(&mut self, silence: usize, sound: &[u8]) -> bool {
        let Some(stdin) = self.child.stdin.as_mut() else { return false };
        let written = stdin.write_all(&vec![0; silence]).and_then(|()| stdin.write_all(sound));
        self.given.after(Instant::now(), unread(stdin));
        written.is_ok()
    }
}

/// How much of what was written into a pipe is still in it, in bytes.
#[cfg(not(any(target_os = "android", target_os = "macos")))]
fn unread(pipe: &impl std::os::fd::AsRawFd) -> usize {
    let mut unread: libc::c_int = 0;
    // SAFETY: the pipe's own descriptor, and the one number the call fills in.
    unsafe { libc::ioctl(pipe.as_raw_fd(), libc::FIONREAD, &mut unread) };
    unread as usize
}

#[cfg(not(any(target_os = "android", target_os = "macos")))]
impl Drop for Output {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// On Android there is no `pw-cat` and no sink to play into: the sound goes to the audio
/// engine at its window's slot, which places it the same way (`spatiand_audio`'s
/// `server_fed.rs`). The engine's queue is the buffer the pipe is on the Deck.
#[cfg(any(target_os = "android", target_os = "macos"))]
fn play(app_id: &str, shared: &Shared) {
    let mut player = spatiand_audio::server::Player::from_afar();
    let mut samples: Vec<i16> = Vec::with_capacity(4096);
    let mut slot = None;
    let mut checked: Option<Instant> = None;
    let frame = frame_bytes(shared.channels);
    while !shared.stop.load(Ordering::Relaxed) {
        let chunk: Vec<u8> = match shared.queue.lock() {
            Ok(mut queue) => {
                let n = queue.len().min(8192) / frame * frame;
                queue.drain(..n).collect()
            }
            Err(_) => return,
        };
        if chunk.is_empty() {
            std::thread::sleep(Duration::from_millis(2));
            continue;
        }
        // Follow the window's slot: it is often given one only after the sound has started.
        if checked.is_none_or(|at| at.elapsed() > Duration::from_millis(500)) {
            checked = Some(Instant::now());
            let now = sink_for(app_id).and_then(|sink| spatiand_audio::server::slot_of_sink(&sink));
            if now != slot {
                log::info!(
                    "remote sound: {app_id} plays {}",
                    if now.is_some() { "at its window" } else { "unplaced" }
                );
                slot = now;
            }
        }
        samples.clear();
        samples.extend(chunk.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])));
        player.feed(slot, &samples, shared.channels as usize);
    }
}

#[cfg(not(any(target_os = "android", target_os = "macos")))]
fn play(app_id: &str, shared: &Shared) {
    let mut output: Option<Output> = None;
    // A second copy for the recording's surround track; see `set_recording`.
    let mut surround: Option<Output> = None;
    let mut last_sound = Instant::now();
    let mut checked = Instant::now();
    let mut chunk = Vec::new();
    // Gaps long enough to hear, and how much was left out, for the log: the evidence when someone
    // reports a flicker.
    let mut dropouts = 0u32;
    let mut left_out = 0;
    let mut said = Instant::now();
    let mut playing = false;
    let channels = shared.channels;
    while !shared.stop.load(Ordering::Relaxed) {
        if dropouts + left_out > 0 && said.elapsed() > Duration::from_secs(10) {
            let late = left_out as usize / bytes_for(1, channels);
            log::info!("remote sound: {app_id} was interrupted {dropouts} time(s) in 10 s, and {late} ms of it came too late to be played");
            (dropouts, left_out) = (0, 0);
            said = Instant::now();
        }
        if !shared.queue.lock().is_ok_and(|queue| !queue.is_empty()) {
            // Nothing for longer than the pipe can cover is a gap that was heard. Anything
            // shorter is ordinary: what arrived has already gone into the pipe.
            let quiet = last_sound.elapsed();
            if playing && quiet > Duration::from_millis(250) {
                dropouts += 1;
                playing = false;
            }
            if output.is_some() && quiet > IDLE {
                output = None;
            }
            std::thread::sleep(Duration::from_millis(2));
            continue;
        }
        last_sound = Instant::now();
        playing = true;
        // Follow the window's sink: it is often given one only after the sound has started.
        if output.is_none() || checked.elapsed() > Duration::from_millis(500) {
            checked = Instant::now();
            let target = sink_for(app_id);
            if output.as_ref().map(|o| &o.target) != Some(&target) {
                output = Output::start(app_id, target, channels);
            }
        }
        let Some(out) = output.as_mut() else {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        if out.dry() || surround.as_ref().is_some_and(Output::dry) {
            std::thread::sleep(TOGETHER);
        }
        let (now, unread) = (Instant::now(), out.unread());
        let before = out.given.before(now, unread);
        let Ok(mut queue) = shared.queue.lock() else { return };
        let waited = queue.len();
        let silence = out.given.next(now, unread, &mut queue, &mut chunk);
        left_out += (waited - queue.len() - chunk.len()) as u32;
        drop(queue);
        if chunk.is_empty() {
            // It has all it is to have.
            std::thread::sleep(Duration::from_millis(2));
            continue;
        }
        let written = out.play(silence, &chunk);
        let straight = out.target.is_none();
        if !written {
            output = None;
        }
        if RECORDING.load(Ordering::Relaxed) && straight {
            if surround.is_none() {
                surround = Output::start(
                    app_id,
                    Some(spatiand_audio::server::SURROUND_SINK.to_string()),
                    channels,
                );
            }
            let written = surround.as_mut().is_some_and(|out| {
                let silence = out.given.beside(before + silence, silence, Instant::now(), out.unread());
                out.play(silence, &chunk)
            });
            if !written {
                surround = None;
            }
        } else if surround.is_some() {
            surround = None;
        }
    }
}

#[cfg(all(test, not(any(target_os = "android", target_os = "macos"))))]
mod tests {
    use super::*;

    /// A `pw-cat` as it plays, in a time of its own: with every cycle of the graph it takes so many
    /// frames, through C's buffer, which takes a page at a time. Where there are fewer it waits for
    /// more, the cycles that pass meanwhile are missed, and what it is given then is not heard.
    struct Program {
        given: Given,
        cycle: usize,
        /// When the next cycle is, in frames since it was started, as every time here.
        next: usize,
        pipe: VecDeque<u8>,
        kept: VecDeque<u8>,
        starved: bool,
        missed: Vec<usize>,
        silence: usize,
        /// Which frame of the sound was heard, and when.
        heard: Vec<(usize, usize)>,
    }

    impl Program {
        fn new(channels: u16, cycle: usize, from: Instant, starts: usize) -> Program {
            Program { given: Given::nothing(channels, from), cycle, next: starts, pipe: VecDeque::new(), kept: VecDeque::new(), starved: false, missed: Vec::new(), silence: 0, heard: Vec::new() }
        }

        fn takes(&mut self) -> Option<Vec<u8>> {
            let wants = self.cycle * frame_bytes(self.given.channels);
            while self.kept.len() < wants && !self.pipe.is_empty() {
                self.kept.extend(self.pipe.drain(..self.pipe.len().min(4096)));
            }
            (self.kept.len() >= wants).then(|| self.kept.drain(..wants).collect())
        }

        fn plays_until(&mut self, now: usize) {
            let frame = frame_bytes(self.given.channels);
            while self.next <= now {
                match if self.starved { None } else { self.takes() } {
                    Some(sound) => self.heard.extend(sound.chunks(frame).enumerate().filter_map(|(i, bytes)| Some((self.next + i, number(bytes)?)))),
                    None => {
                        self.starved = true;
                        self.missed.push(self.next);
                    }
                }
                self.next += self.cycle;
            }
        }

        fn is_given(&mut self, now: Instant, silence: usize, sound: &[u8]) {
            self.silence += silence;
            self.pipe.extend(std::iter::repeat_n(0, silence).chain(sound.iter().copied()));
            assert!(self.pipe.len() <= PIPE_BYTES as usize * (self.given.channels as usize / 2).max(1), "the pipe is full");
            self.starved = self.starved && self.takes().is_none();
            self.given.after(now, self.pipe.len());
        }
    }

    /// One frame of a sound in which every frame says which it is, from one, and every channel its place.
    fn frame(number: usize, channels: u16) -> impl Iterator<Item = u8> {
        (number as u32).to_le_bytes().into_iter().chain((2..channels).flat_map(|channel| (channel + 1).to_le_bytes()))
    }

    /// Which it is; none for silence.
    fn number(bytes: &[u8]) -> Option<usize> {
        let number = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
        let channels = (bytes.len() / 2) as u16;
        assert!(number == 0 || bytes.iter().copied().eq(frame(number, channels)), "channels have changed places: {bytes:?}");
        (number > 0).then_some(number)
    }

    /// The loop that feeds it, which looks every two milliseconds, and what a host sends it.
    struct Playing {
        player: Player,
        programs: Vec<Program>,
        from: Instant,
        now: usize,
        /// It looks again then.
        looks: usize,
        dry: bool,
        sent: usize,
    }

    const fn ms(ms: usize) -> usize {
        ms * RATE as usize / 1000
    }

    impl Playing {
        fn new(channels: u16, cycle: usize, starts: usize) -> Playing {
            let shared = Arc::new(Shared { queue: Mutex::default(), stop: AtomicBool::new(false), channels });
            let from = Instant::now();
            Playing { player: Player { shared }, programs: vec![Program::new(channels, cycle, from, starts)], from, now: 0, looks: 0, dry: false, sent: 0 }
        }

        fn arrives(&mut self, frames: usize) {
            let channels = self.player.shared.channels;
            let sound: Vec<u8> = (self.sent + 1..=self.sent + frames).flat_map(|n| frame(n, channels)).collect();
            self.player.push(&sound);
            self.sent += frames;
        }

        fn until(&mut self, now: usize) {
            while self.now < now {
                self.now = now.min(self.now + 16);
                self.programs.iter_mut().for_each(|program| program.plays_until(self.now));
                if self.now >= self.looks {
                    self.looks = self.now + self.look();
                }
            }
        }

        /// As [`play`] does, and for how long it rests.
        fn look(&mut self) -> usize {
            let now = self.from + Duration::from_secs_f64(self.now as f64 / RATE as f64);
            let mut waits = self.player.shared.queue.lock().unwrap();
            let dry = self.programs.iter().any(|program| program.given.played(now, program.pipe.len()));
            if waits.is_empty() || !std::mem::replace(&mut self.dry, dry) && dry {
                return if waits.is_empty() { ms(2) } else { ms(TOGETHER.as_millis() as usize) };
            }
            let mut chunk = Vec::new();
            let (first, others) = self.programs.split_first_mut().unwrap();
            let before = first.given.before(now, first.pipe.len());
            let silence = first.given.next(now, first.pipe.len(), &mut waits, &mut chunk);
            if !chunk.is_empty() {
                first.is_given(now, silence, &chunk);
                for other in others {
                    let silence = other.given.beside(before + silence, silence, now, other.pipe.len());
                    other.is_given(now, silence, &chunk);
                }
            }
            ms(2)
        }

        /// The sound comes as it is made, ten milliseconds at a time, of which the host's own program is
        /// handed two or three at once.
        fn goes_on(&mut self, frames: usize) {
            let (from, sent) = (self.now, self.sent);
            for lump in 1..=frames / 1024 {
                self.until(from + lump * 1024);
                self.arrives((lump * 1024 / 480 * 480) - (self.sent - sent));
            }
        }

        /// How much later than it was sent the sound is heard, by the last that was.
        fn later(&self, program: usize) -> usize {
            let (at, number) = *self.programs[program].heard.last().unwrap();
            at + self.sent - self.now - number
        }

        /// Where what was heard in this time was not the next frame, and not silence.
        fn jumps(&self, since: usize) -> usize {
            self.programs[0].heard.windows(2).filter(|two| two[1].0 > since && two[1].1 != two[0].1 + 1).count()
        }
    }

    #[test]
    fn sound_after_a_pause_is_heard_whole() {
        // A second of sound, one of none, and one more, as the host sends them. However long a cycle of
        // the graph is here, and wherever in one the sound comes again.
        for cycle in [256, 512, 1024] {
            for offset in (0..44).step_by(3).map(ms) {
                let mut playing = Playing::new(2, cycle, ms(50));
                playing.goes_on(ms(1000));
                playing.until(ms(2000) + offset);
                let (again, sent) = (playing.now, playing.sent);
                playing.goes_on(ms(1000));
                let program = &playing.programs[0];
                let missed = program.missed.iter().filter(|at| **at < ms(900) || **at > again + 1024 + ms(6)).count();
                assert_eq!(missed, 0, "with a cycle of {cycle} frames, {offset} frames into one");
                let first = program.heard.iter().find(|(at, _)| *at > again).unwrap();
                assert_eq!(playing.jumps(first.0), 0);
                assert!(first.1 == sent + 1 && first.0 - again <= 1024 + ms(60) + cycle, "{first:?}, from {again} and after {sent}");
                // And no silence was put into the middle of it.
                assert_eq!(program.silence, bytes_for(AHEAD_AT_START_MS, 2) + CUSHION.ahead * 4 - 2 * 960 * 4);
            }
        }
    }

    #[test]
    fn a_sound_is_back_where_it_was_after_a_link_that_stood_still() {
        for channels in [2, 6, 12] {
            for cycle in [256, 1024] {
                for stood_still in [100, 160, 250, 700] {
                    let mut playing = Playing::new(channels, cycle, ms(20));
                    playing.goes_on(ms(300));
                    playing.until(ms(700));
                    playing.goes_on(ms(1000));
                    let before = playing.later(0);
                    let from = playing.now;
                    playing.until(from + ms(stood_still));
                    // What it held back comes in three goes, as beside a picture.
                    for held in [stood_still / 4, stood_still / 2, stood_still - stood_still / 4 - stood_still / 2] {
                        playing.arrives(ms(held));
                        playing.until(playing.now + ms(8));
                    }
                    playing.arrives(ms(24));
                    playing.goes_on(ms(300));
                    let after = playing.later(0);
                    let about = format!("{channels} channels, cycles of {cycle}, {stood_still} ms");
                    assert!(after <= before + CUSHION.most - CUSHION.ahead + ms(10) + cycle, "{after} frames later, and {before} before: {about}");
                    // What is left out is left out there, and there is no more to it.
                    playing.goes_on(ms(1500));
                    assert_eq!((playing.jumps(from + ms(stood_still + 150)), playing.later(0).abs_diff(after) <= cycle), (0, true), "{about}");
                    assert!(playing.jumps(from) <= 3, "{} jumps: {about}", playing.jumps(from));
                }
            }
        }
    }

    #[test]
    fn what_waits_for_a_player_that_takes_nothing_is_the_newest_of_it() {
        for channels in [2, 6, 12] {
            let mut playing = Playing::new(channels, 256, 0);
            for _ in 0..70 {
                playing.arrives(ms(10));
            }
            let waits: Vec<u8> = playing.player.shared.queue.lock().unwrap().iter().copied().collect();
            let numbers: Vec<_> = waits.chunks(frame_bytes(channels)).filter_map(number).collect();
            assert_eq!(numbers, (ms(450) + 1..=ms(700)).collect::<Vec<_>>());
        }
    }

    #[test]
    fn a_click_is_heard_whole_however_long_its_program_takes_to_start() {
        let mut playing = Playing::new(2, 1024, ms(240));
        playing.goes_on(ms(300));
        playing.until(ms(1500));
        let heard: Vec<usize> = playing.programs[0].heard.iter().map(|(_, number)| *number).collect();
        // As far as it fills a cycle: a program that waits for the rest of one does not play it.
        assert!(heard.len() > playing.sent - 1024 && heard.iter().copied().eq(1..=heard.len()), "{} of {}", heard.len(), playing.sent);
        // And what goes on is not late for it once that is over.
        let mut playing = Playing::new(2, 1024, ms(240));
        playing.goes_on(ms(900));
        assert!(playing.later(0) > ms(200), "{}", playing.later(0));
        playing.goes_on(ms(1000));
        assert!(playing.later(0) < ms(100) && playing.jumps(0) == 1, "{}", playing.later(0));
    }

    #[test]
    fn a_second_player_stays_with_the_first() {
        // As the copy for a recording's surround track, which starts in the middle of the sound. Through
        // pauses in it, some of which leave one of the two with a little to play; and through stalls.
        for apart in [0, 300, 700, 1000] {
            let mut playing = Playing::new(6, 256, ms(20));
            playing.goes_on(ms(1200));
            playing.programs.push(Program::new(6, 256, playing.from + Duration::from_millis(1200), playing.now + ms(20) + apart));
            playing.goes_on(ms(1200));
            let apart = |playing: &Playing| playing.later(1).abs_diff(playing.later(0));
            let most = apart(&playing) + 256;
            for pause in (30..150).step_by(6) {
                for stood_still in [false, true] {
                    playing.until(playing.now + ms(pause));
                    playing.arrives(if stood_still { ms(pause) } else { 0 });
                    playing.goes_on(ms(200));
                    assert!(apart(&playing) <= most, "{} frames apart after {pause} ms, stood still {stood_still}, and {most} at most before", apart(&playing));
                }
            }
            playing.until(playing.now + ms(300));
            playing.goes_on(ms(300));
            assert!(apart(&playing) <= 256, "{} frames apart after a pause of both", apart(&playing));
        }
    }

    #[test]
    fn what_a_stall_held_back_is_not_put_off_by_silence() {
        let now = Instant::now();
        let mut given = Given::nothing(2, now);
        given.after(now, 0);
        let later = now + Duration::from_millis(250);
        assert_eq!(given.silence(later, 0, bytes_for(250, 2)), 0);
        assert_eq!(given.silence(later, 0, bytes_for(20, 2)), bytes_for(40, 2));
        // And while something may be left there is no saying that anything was held back.
        assert_eq!(given.silence(now, 0, bytes_for(20, 2)), 0);
        assert_eq!(given.silence(later, 1, bytes_for(20, 2)), 0);
    }
}
