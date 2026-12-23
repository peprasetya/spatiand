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
//! little back. That something is the pipe into `pw-cat`, sized at [`PIPE_BYTES`]: whatever
//! has arrived goes straight into it, and `pw-cat` draws on it at its own steady rate. An
//! earlier attempt gathered the sound here instead, waiting for 60 ms every time the queue
//! emptied — but the queue empties constantly, because everything in it is pushed into the
//! pipe at once, so it waited every few milliseconds and stuttered far worse than the jitter
//! it was meant to absorb: "ran dry 99 times in 10 s" in the log with a video playing.
//!
//! **It is kept a little ahead.** A `pw-cat` that has nothing left misses the cycles until more comes,
//! and one that is then given its sound as it arrives never comes to be ahead of it: whatever was
//! played within a minute after a pause crackled for as long as it went on. So a sound that finds
//! nothing before it begins with [`AHEAD_MS`] in hand, silence as far as it has not come yet.
//!
//! What is left here is the delay bound. A link that stalls delivers late and all at once, and
//! played as it came the sound would lag the picture by the length of the stall for ever
//! after; so nothing older than [`MAX_QUEUED_MS`] waits.

use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use spatiand_stream::audio::{channel_map, frame_bytes, is_supported, AudioHeader, RATE};

/// The most sound that may wait to be played, in milliseconds.
const MAX_QUEUED_MS: usize = 250;
/// What a burst may leave waiting in the pipe: 170 ms, rounded to whole pages.
const PIPE_BYTES: i32 = 32 * 1024;
/// Whole frames of `ms` milliseconds of `channels`-wide sound.
const fn bytes_for(ms: usize, channels: u16) -> usize {
    let frame = frame_bytes(channels);
    RATE as usize * frame * ms / 1000 / frame * frame
}
/// Kept back when the queue is trimmed, so trimming does not leave it empty.
const KEEP_MS: usize = 60;
/// How much a player has in hand as a sound begins, with silence for what has not come yet: what it
/// takes over WiFi (docs/remote.md has the measurements).
#[cfg(not(any(target_os = "android", target_os = "macos")))]
const AHEAD_MS: usize = 60;
/// The same for the first sound of a `pw-cat`, which gathers the rest while it starts.
#[cfg(not(any(target_os = "android", target_os = "macos")))]
const AHEAD_AT_START_MS: usize = 40;
/// How long what arrives together may take to: what a stall of the link has held back comes all at
/// once, is as good as silence, and is not to be put off any further by some.
#[cfg(not(any(target_os = "android", target_os = "macos")))]
const TOGETHER: Duration = Duration::from_millis(4);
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
        if queue.len() > bytes_for(MAX_QUEUED_MS, self.shared.channels) {
            // The oldest goes, in whole frames.
            let excess = queue.len() - bytes_for(KEEP_MS, self.shared.channels);
            queue.drain(..excess);
        }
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
    /// By when it has played it all, if it has been given anything.
    until: Option<Instant>,
}

#[cfg(not(any(target_os = "android", target_os = "macos")))]
impl Given {
    /// Whether all it was given has been played by now, with so much of it unread in the pipe.
    fn played(&self, now: Instant, unread: usize) -> bool {
        unread == 0 && self.until.is_some_and(|until| now > until)
    }

    /// How much silence goes in front of the next piece, where so much of the sound is `here`.
    fn silence(&self, now: Instant, unread: usize, here: usize) -> usize {
        let ahead = match self.until {
            None => AHEAD_AT_START_MS,
            Some(_) if self.played(now, unread) => AHEAD_MS,
            Some(_) => 0,
        };
        bytes_for(ahead, self.channels).saturating_sub(here)
    }

    /// A piece has been written, and so much is unread in the pipe. What has been read need not have
    /// been played: `pw-cat` reads through C's own buffer, which takes a page of it. So an empty pipe
    /// alone does not say that it has run dry, and silence in the middle of a sound would be a gap.
    fn after(&mut self, now: Instant, unread: usize) {
        // SAFETY: a number is asked for.
        let kept = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as usize;
        let per_second = RATE as usize * frame_bytes(self.channels);
        self.until = Some(now + Duration::from_secs_f64((unread + kept) as f64 / per_second as f64));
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
                Some(Output { child, target, given: Given { channels, until: None } })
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
    /// Play this, behind which so much more is `waiting`: whether there is still something to play
    /// it. Waits once the pipe is full, which is what paces [`play`].
    fn play(&mut self, sound: &[u8], waiting: impl Fn() -> usize) -> bool {
        let Some(stdin) = self.child.stdin.as_mut() else { return false };
        if self.given.played(Instant::now(), unread(stdin)) {
            std::thread::sleep(TOGETHER);
        }
        let silence = self.given.silence(Instant::now(), unread(stdin), sound.len() + waiting());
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
        spatiand_audio::server::feed(slot, &samples, shared.channels as usize);
    }
}

#[cfg(not(any(target_os = "android", target_os = "macos")))]
fn play(app_id: &str, shared: &Shared) {
    let mut output: Option<Output> = None;
    // A second copy for the recording's surround track; see `set_recording`.
    let mut surround: Option<Output> = None;
    let mut last_sound = Instant::now();
    let mut checked = Instant::now();
    let mut chunk = Vec::with_capacity(8192);
    // Gaps long enough to hear, for the log: the evidence when someone reports a flicker.
    let mut dropouts = 0u32;
    let mut said = Instant::now();
    let mut playing = false;
    let channels = shared.channels;
    let frame = frame_bytes(channels);
    while !shared.stop.load(Ordering::Relaxed) {
        chunk.clear();
        if let Ok(mut queue) = shared.queue.lock() {
            // Whole frames: 8192 bytes is not a multiple of a surround frame, and a chunk that
            // ends inside one moves every channel after it by one place for good.
            let n = queue.len().min(8192) / frame * frame;
            chunk.extend(queue.drain(..n));
        }
        if dropouts > 0 && said.elapsed() > Duration::from_secs(10) {
            log::info!("remote sound: {app_id} was interrupted {dropouts} time(s) in 10 s");
            dropouts = 0;
            said = Instant::now();
        }
        if chunk.is_empty() {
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
        let waiting = || shared.queue.lock().map_or(0, |queue| queue.len());
        let written = out.play(&chunk, waiting);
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
            let written = surround.as_mut().is_some_and(|out| out.play(&chunk, waiting));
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
    /// samples, through C's buffer, which takes a page at a time. Where there are fewer it waits for
    /// more, the cycles that pass meanwhile are missed, and what it is given then is not heard.
    struct Playing {
        given: Given,
        cycle: usize,
        /// When the next cycle is, in bytes played since it was started, as every time here.
        next: usize,
        pipe: usize,
        kept: usize,
        waits: bool,
        missed: Vec<usize>,
        silence: usize,
    }

    const PER_SECOND: usize = RATE as usize * frame_bytes(2);

    impl Playing {
        fn takes(&mut self) -> bool {
            while self.kept < self.cycle && self.pipe > 0 {
                let read = self.pipe.min(4096);
                (self.pipe, self.kept) = (self.pipe - read, self.kept + read);
            }
            let enough = self.kept >= self.cycle;
            self.kept -= if enough { self.cycle } else { 0 };
            enough
        }

        fn arrives(&mut self, from: Instant, at: usize, bytes: usize) {
            while self.next <= at {
                self.waits = self.waits || !self.takes();
                if self.waits {
                    self.missed.push(self.next);
                }
                self.next += self.cycle;
            }
            let now = from + Duration::from_secs_f64(at as f64 / PER_SECOND as f64);
            let silence = self.given.silence(now, self.pipe, bytes);
            self.silence += silence;
            self.pipe += silence + bytes;
            self.waits = self.waits && !self.takes();
            self.given.after(now, self.pipe);
        }
    }

    #[test]
    fn sound_after_a_pause_is_heard_whole() {
        // Five seconds of sound, three of none, and five more, as the host sends them: ten milliseconds
        // at a time, of which its own program hands it two or three at once. However long a cycle of
        // the graph is here, and wherever in one the sound comes again.
        for cycle in [256, 512, 1024].map(|samples| samples * frame_bytes(2)) {
            for offset in (0..44).map(|ms| ms * PER_SECOND / 1000) {
                let mut playing = Playing {
                    given: Given { channels: 2, until: None },
                    cycle,
                    next: PER_SECOND / 20,
                    pipe: 0,
                    kept: 0,
                    waits: false,
                    missed: Vec::new(),
                    silence: 0,
                };
                let whole = |lumps: usize| lumps * 4096 / 1920 * 1920;
                let from = Instant::now();
                let again = 8 * PER_SECOND + offset;
                for start in [0, again] {
                    for lump in 1..5 * PER_SECOND / 4096 {
                        playing.arrives(from, start + lump * 4096, whole(lump) - whole(lump - 1));
                    }
                }
                let after = playing.missed.iter().filter(|at| **at > again + 4096).count();
                let before = playing.missed.iter().filter(|at| **at < 4 * PER_SECOND).count();
                assert_eq!((before, after), (0, 0), "with a cycle of {cycle} bytes, {offset} bytes into one");
                // And no silence was put into the middle of it.
                assert_eq!(playing.silence, bytes_for(AHEAD_AT_START_MS + AHEAD_MS, 2) - 2 * whole(1));
            }
        }
    }

    #[test]
    fn what_a_stall_held_back_is_not_put_off_by_silence() {
        let mut given = Given { channels: 2, until: None };
        let now = Instant::now();
        given.after(now, 0);
        let later = now + Duration::from_millis(250);
        assert_eq!(given.silence(later, 0, bytes_for(250, 2)), 0);
        assert_eq!(given.silence(later, 0, bytes_for(20, 2)), bytes_for(AHEAD_MS - 20, 2));
        // And while something may be left there is no saying that anything was held back.
        assert_eq!(given.silence(now, 0, bytes_for(20, 2)), 0);
        assert_eq!(given.silence(later, 1, bytes_for(20, 2)), 0);
    }
}
