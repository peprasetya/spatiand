//! The buddy's microphone, as a recording device on this computer.
//!
//! A remote application that wants to be spoken into — a viewer with voice chat, a call, a
//! game with a squad in it — needs a microphone, and the only one that is any use is the one
//! on the headset, in another building perhaps. So the session sends it, on a stream of its
//! own with the same header as sound coming the other way, and here it becomes a **source in
//! the audio graph**: `pw-cat --playback` declaring itself `Audio/Source`, which is the mirror
//! of the sink trick in [`crate::audio`] and needs nothing installed either.
//!
//! **The device exists from the moment the host starts, whether or not anybody is speaking.**
//! This is the same rule [`crate::pad`] follows, for the same reason, and it was learned here
//! the same way. An application reads the list of recording devices once — Firestorm does it
//! at startup, and again when its voice preferences are opened — and a device that appears
//! afterwards is one it will never offer:
//!
//! ```text
//! 15:48:28  LLWebRTCVoiceClient::addCaptureDevice : 'Ryzen HD Audio Controller Stereo Microphone'
//! 15:48:28  LLWebRTCVoiceClient::addCaptureDevice : 'Ryzen HD Audio Controller Digital Microphone'
//! 15:48:29  microphone: an application here is listening; asking the session for the buddy's
//! 15:48:29  microphone: microphone at 48000 Hz x 1
//! ```
//!
//! One second too late, every time, and necessarily so: the old arrangement only built the
//! device once something was already recording, and nothing records from a device it cannot
//! see. So the source is opened at startup and **fed silence** whenever the buddy's voice is
//! not arriving, which costs a few kilobytes a second and nothing else.
//!
//! **Silence in the graph is not an open microphone in somebody's room.** The two questions
//! are separate and stay separate: this device is always here, and the session is only asked
//! to *capture* while an application is actually recording — see [`crate::route`]. Nothing on
//! the headset is listening because a program on this machine is running.
//!
//! Applications are pointed at it the same way their sound is caught: by name in the
//! environment, and by moving the stream when an application picks its own device — see
//! [`crate::route`].
//!
//! It goes when the host goes, however that is: see [`crate::audio::goes_with_the_host`]. A source
//! left behind would be a microphone in the desktop's sound menu that hears nothing, and of the
//! same name as the next host's.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use spatiand_stream::audio::RATE;

use crate::audio::goes_with_the_host;

/// What applications here record from.
pub const NODE: &str = "spatiand-host.microphone";

/// One channel, which is what the session sends: a voice is one thing.
const CHANNELS: u16 = 1;

/// How long to wait for the buddy before writing silence instead.
///
/// Long enough that a lull between two lumps of speech is never mistaken for silence — the
/// link delivers in bursts, and a gap cut into a sentence is heard. While nothing is arriving
/// the only cost of waiting is that the source underruns, which is silence by another name.
const PATIENCE: Duration = Duration::from_millis(200);

/// How much silence is written at a time when there is nothing else to write: twenty
/// milliseconds, so that speech starting again is never behind more than that.
const SILENCE_BYTES: usize = (RATE as usize / 50) * CHANNELS as usize * 2;

/// How much silence goes in front of a piece of speech that finds nothing left before the source: ten
/// milliseconds.
///
/// **What a source is given late is lost, not only late.** It takes a little with every cycle of the
/// graph, about ten milliseconds, and where the pipe has less than that `pw-cat` waits for the rest in
/// the middle of the cycle: the cycle is missed, and what it had waited for with it. So a voice written
/// as it arrives never comes to be ahead of the source, however long it goes on. A quarter of it was
/// missing, in some twenty gaps a second, on a link with no jitter at all (2026-12-23).
///
/// Each time the source has run dry, this much silence puts the voice that much further ahead of it. So
/// what lies before the source is found by trying, and is no more than this device and this link need:
/// from [`BEGINS_BYTES`] on. What a stall of the link leaves there is within [`ALLOWANCE`], as it was. The
/// measurements, and what this costs in delay, are in docs/remote.md.
///
/// Also how much is written at a time: see [`in_packets`].
const LEAD_BYTES: usize = SILENCE_BYTES / 2;

/// How much lies before the source as a voice begins, silence as far as there is nothing else: forty
/// milliseconds.
///
/// It comes to that by itself, on a cable and with every program that records, or to ten more; but in
/// gaps of ten milliseconds each, and in the first second, into which the first word of a dictation
/// falls. More than that at once would put the voice off for some that need no more.
const BEGINS_BYTES: usize = 4 * LEAD_BYTES;

/// How much speech may wait for the writer before some is dropped.
///
/// Reaching this means the source has stopped draining, and holding the network task until it
/// starts again would be worse than a gap. Small on purpose: see [`ALLOWANCE`].
const QUEUE: usize = 8;

/// How much sound may sit ahead of the source before it is delay rather than buffer.
///
/// **A pipe feeding a reader that consumes in real time never catches up.** Anything written
/// faster than real time stays ahead for the rest of the session: one burst — the link
/// delivering a lump it was holding, a scheduling hiccup, a retransmission — and every word
/// after it is late by that much, permanently. Nothing drains it, because the far end takes
/// exactly one second of sound per second and not a byte more.
///
/// That is what half a second of lag on a voice sounds like, and no amount of small quanta
/// anywhere else in the chain fixes it: measured on both machines, every node in this path
/// runs at a quantum of 512 samples or less, about ten milliseconds. The delay was never in
/// the audio graph. It was in the queue in front of it.
///
/// So the writer looks at how much of what it has put in is still there ([`Pipe::unread`]), and
/// when that passes this, it throws sound away instead of adding to it. Sixty milliseconds is
/// enough to ride out ordinary jitter and short enough that a conversation does not feel like
/// one held over a satellite.
///
/// **It looks, and does not reckon by the clock** (2026-12-23): a source that nobody records from
/// takes nothing at all, for as long as nobody does, and by the clock it was playing. The pipe
/// filled with silence, or with the last half second of what was said as a recording ended, and
/// whoever recorded next heard that first, and the buddy behind it for as long as he spoke: half
/// a second late, measured with PipeWire 1.6.2, and 20 to 45 ms late since.
const ALLOWANCE: Duration = Duration::from_millis(60);

/// The one microphone, made when the host starts and lasting as long as it does.
///
/// There is only ever one: one node name, one device in every application's list.
static MICROPHONE: OnceLock<Mutex<Microphone>> = OnceLock::new();

pub fn shared() -> &'static Mutex<Microphone> {
    MICROPHONE.get_or_init(|| Mutex::new(Microphone::new(pw_cat)))
}

/// Open the device, before any application looks for one. See the module notes.
pub fn start() {
    let _ = shared();
}

/// The device has been read in the audio graph, where applications look for one: by
/// [`crate::route`], which reads the graph for its own reasons.
pub fn in_the_graph() {
    if let Some(Ok(microphone)) = MICROPHONE.get().map(Mutex::lock) {
        microphone.source.in_the_graph();
    }
}

/// PipeWire is there, and was not when [`crate::route`] last looked, or is another than was.
pub fn met() {
    if let Some(Ok(mut microphone)) = MICROPHONE.get().map(Mutex::lock) {
        microphone.met();
    }
}

/// The buddy's microphone, as this machine sees it.
pub struct Microphone {
    source: Arc<Source>,
    live: Option<Live>,
    /// Said once, not once for every piece that cannot be written.
    complained: bool,
    /// Whether the session is sending.
    sending: bool,
}

/// An open source, and the way to put sound into it.
struct Live {
    /// What shape it was opened in, so a stream that arrives in another is answered with a
    /// new one.
    shape: (u32, u16),
    pcm: SyncSender<Vec<u8>>,
}

impl Microphone {
    /// Open the source at the shape the session sends, and start feeding it: `program`, for so
    /// many samples a second and so many channels.
    fn new(program: impl Fn(u32, u16) -> Command + Send + Sync + 'static) -> Microphone {
        let source = Arc::new(Source {
            program: Box::new(program),
            known: Mutex::default(),
        });
        Microphone {
            live: open(&source, RATE, CHANNELS),
            source,
            complained: false,
            sending: false,
        }
    }

    /// Play a piece of what the buddy said into the graph.
    ///
    /// Where there is no source, because the last one never worked, one is tried as the session
    /// starts to send, and none after it until the session has stopped and starts again, or
    /// PipeWire is met: the next piece would find what this one did, fifty times a second.
    pub fn feed(&mut self, pcm: &[u8], rate: u32, channels: u16) {
        let starts = !std::mem::replace(&mut self.sending, true);
        let other = self.live.as_ref().is_some_and(|live| live.shape != (rate, channels));
        if other {
            log::info!("microphone: the buddy's is {rate} Hz x {channels}; opening it again");
        }
        if other || starts && (self.live.is_none() || self.source.known().given_up) {
            self.live = open(&self.source, rate, channels);
        }
        let Some(live) = self.live.as_ref() else {
            return;
        };
        if starts {
            // See [`write`].
            let _ = live.pcm.try_send(Vec::new());
        }
        match live.pcm.try_send(pcm.to_vec()) {
            Ok(()) => self.complained = false,
            Err(TrySendError::Full(_)) => {
                if !self.complained {
                    self.complained = true;
                    log::warn!("microphone: the source is not keeping up; some speech is lost");
                }
            }
            // It never worked, and has said why.
            Err(TrySendError::Disconnected(_)) => {}
        }
    }

    /// See [`met`]: one that has given up is tried once more, and so is one that is only on its way
    /// out for want of a PipeWire, by [`Source::keep`].
    fn met(&mut self) {
        let mut known = self.source.known();
        known.met = true;
        let given_up = known.given_up;
        drop(known);
        if self.live.is_none() || given_up {
            let (rate, channels) = self.live.as_ref().map_or((RATE, CHANNELS), |live| live.shape);
            self.live = open(&self.source, rate, channels);
        }
    }

    /// The session has stopped sending. **The device stays**; it goes quiet, which is what a
    /// real microphone in a silent room does, and an application recording from it carries on
    /// without noticing that anything happened.
    pub fn quiet(&mut self) {
        self.sending = false;
    }
}

/// Make a source, and keep it from a thread of its own: see [`Source::keep`].
fn open(source: &Arc<Source>, rate: u32, channels: u16) -> Option<Live> {
    let (pcm, waiting) = sync_channel(QUEUE);
    source.known().given_up = false;
    let source = source.clone();
    let started = std::thread::Builder::new()
        .name("microphone".into())
        .spawn(move || source.keep(rate, channels, &waiting));
    if let Err(e) = started {
        log::warn!("microphone: could not feed the source ({e}); nothing here can be spoken into");
        return None;
    }
    Some(Live {
        shape: (rate, channels),
        pcm,
    })
}

/// What the device is made with, and what is known of the last one made.
struct Source {
    program: Box<dyn Fn(u32, u16) -> Command + Send + Sync>,
    known: Mutex<Known>,
}

#[derive(Default)]
struct Known {
    /// It has been seen in the audio graph.
    there: bool,
    /// PipeWire has been met since it was started, which may have been too early for it.
    met: bool,
    /// It never worked, and no other is made until there is a reason to.
    given_up: bool,
    /// Why, as it was said. Empty once one has worked.
    why: String,
}

impl Source {
    /// Keep a source in the graph, fed with what arrives, until nobody will send any more.
    ///
    /// **One that worked and has ended is made again at once**, as an application that records from
    /// it must find it again without the user doing anything: PipeWire was restarted, and where
    /// systemd holds its socket meanwhile the new source waits there for it. **One that never worked
    /// is not**, as the next would end as it did, until PipeWire is met or the session starts to
    /// send; it is said why, in the program's own words, and once. Which of the two it was is seen
    /// from what happened to it: it took some of the sound, or it was seen in the graph -- with
    /// nobody recording from it, it takes none.
    fn keep(&self, rate: u32, channels: u16, waiting: &Receiver<Vec<u8>>) {
        loop {
            let mut known = self.known();
            (known.there, known.met) = (false, false);
            drop(known);
            let (took, why) = match self.run(rate, channels, waiting) {
                Ok(Some(ended)) => ended,
                Ok(None) => return,
                Err(e) => (0, format!("could not start pw-cat ({e})")),
            };
            let mut known = self.known();
            if took > 0 || known.there {
                known.why.clear();
                log::warn!("microphone: the source stopped listening, and is made again; {why}");
            } else if !known.met {
                known.given_up = true;
                if known.why != why {
                    log::warn!("microphone: nothing here can be spoken into: {why}");
                    known.why = why;
                }
                return;
            }
        }
    }

    /// One source, until it ends: how much it took, and how it ended. Nothing if it is the
    /// microphone that has gone.
    fn run(&self, rate: u32, channels: u16, waiting: &Receiver<Vec<u8>>) -> std::io::Result<Option<(usize, String)>> {
        let mut child = goes_with_the_host(&mut (self.program)(rate, channels)).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn()?;
        let (stdin, stderr) = (child.stdin.take().expect("piped"), child.stderr.take().expect("piped"));
        let per_second = f64::from(rate) * f64::from(channels) * 2.0;
        in_packets(&stdin, per_second);
        // Read as they come, so that it never waits for room to say something.
        let words = std::thread::spawn(move || words(stderr));
        let took = write(stdin, waiting, per_second);
        let _ = child.kill();
        let ended = child.wait().map_or_else(|e| e.to_string(), |status| status.to_string());
        Ok(took.map(|took| {
            let words = words.join().unwrap_or_default();
            (took, format!("pw-cat ended ({ended}){}{words}", if words.is_empty() { "" } else { ": " }))
        }))
    }

    fn known(&self) -> MutexGuard<'_, Known> {
        self.known.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn in_the_graph(&self) {
        if !std::mem::replace(&mut self.known().there, true) {
            log::info!(
                "microphone: applications here will see one recording device, {NODE}, \
                 quiet until the buddy speaks"
            );
        }
    }
}

/// What a program said until it ended: its first line, and its last. Some say what is wrong and then
/// how they are used; one that has run for days ends with what is.
fn words(says: impl Read) -> String {
    let mut lines = BufReader::new(says)
        .split(b'\n')
        .map_while(Result::ok)
        .map(|line| String::from_utf8_lossy(&line).trim().chars().take(200).collect::<String>())
        .filter(|line| !line.is_empty());
    let first = lines.next().unwrap_or_default();
    match lines.last() {
        Some(last) => format!("{first} ... {last}"),
        None => first,
    }
}

/// The source: see the module notes.
fn pw_cat(rate: u32, channels: u16) -> Command {
    let properties = format!(
        "{{ media.class = Audio/Source node.name = \"{NODE}\" node.description = \
         \"Headset Microphone (Spatiand)\" }}"
    );
    let mut command = Command::new("pw-cat");
    command.args(spatiand_platform::pipewire::raw("pw-cat")).args([
        "--playback",
        "--format",
        "s16",
        "--rate",
        &rate.to_string(),
        "--channels",
        &channels.to_string(),
        "--latency",
        "20ms",
        "-P",
        &properties,
        "-",
    ]);
    command
}

/// The way into the source.
trait Pipe: Write {
    /// How much of what was written the source has not taken, in bytes; also once it has ended.
    fn unread(&self) -> usize;
    /// Whether nobody holds the other end any more.
    fn ended(&self) -> bool;
    /// Take back what is unread: how much it was.
    fn take_back(&mut self) -> usize;
}

impl Pipe for ChildStdin {
    fn unread(&self) -> usize {
        let mut unread: libc::c_int = 0;
        // SAFETY: this pipe's own descriptor, and the one number the call fills in.
        unsafe { libc::ioctl(self.as_raw_fd(), libc::FIONREAD, &mut unread) };
        unread as usize
    }

    fn ended(&self) -> bool {
        let mut end = libc::pollfd { fd: self.as_raw_fd(), events: 0, revents: 0 };
        // SAFETY: one descriptor, this pipe's own, and it is not waited for.
        unsafe { libc::poll(&mut end, 1, 0) > 0 && end.revents & libc::POLLERR != 0 }
    }

    /// Through the other end, opened for as long as it takes: whoever held it would not be told that the
    /// source has ended.
    fn take_back(&mut self) -> usize {
        let end = format!("/proc/self/fd/{}", self.as_raw_fd());
        let Ok(mut end) = std::fs::File::options().read(true).custom_flags(libc::O_NONBLOCK).open(end) else { return 0 };
        let mut some = [0; 4096];
        std::iter::from_fn(|| end.read(&mut some).ok().filter(|read| *read > 0)).sum()
    }
}

/// Let the program at the other end read no more at a time than was written at a time.
///
/// `pw-cat` reads through C's own buffer, which takes all the pipe has, up to 4096 bytes: 43 ms of a
/// voice that is still before the source and not to be seen from here, so that it seems to have run dry
/// when it has not, and is given more silence than it needs. A pipe that keeps each write apart hands
/// over one at each read. **That is a way round `pw-cat`**; a PipeWire client of the host's own would
/// need neither the pipe nor this. A kernel that cannot do it leaves the voice whole and later.
///
/// **It rests on this: whoever reads asks for [`LEAD_BYTES`] at least.** Of a write that is longer than
/// the read the rest is gone, and nobody is told. C's buffer asks for 4096 bytes (glibc) or 1024 (musl),
/// however short the graph's cycle is, and every `pw-cat` that plays from a pipe reads through it, from
/// PipeWire 0.3.52 to 1.6.2. Heard whole on 0.3.52, 1.0.5 and 1.6.2 with cycles of 64 and 128 samples.
///
/// **And on this: each write takes a place of its own in the pipe.** There are sixteen, and no more than
/// eight are needed: six by [`ALLOWANCE`], and two for the piece that goes behind them. Somebody with more
/// than a thousand pipes open is given two. The writer would wait for a place there, what is said meanwhile
/// would wait for the writer, and the voice be 0.2 s late after one stall of the link, for good: with
/// so few it is left as it was, which holds as much.
fn in_packets(stdin: &ChildStdin, per_second: f64) {
    let pipe = stdin.as_raw_fd();
    let needed = (per_second * ALLOWANCE.as_secs_f64()) as usize + SILENCE_BYTES;
    // SAFETY: this pipe's own descriptor, and numbers.
    unsafe {
        let places = i64::from(libc::fcntl(pipe, libc::F_GETPIPE_SZ)) / libc::sysconf(libc::_SC_PAGESIZE);
        let flags = libc::fcntl(pipe, libc::F_GETFL);
        if places >= needed.div_ceil(LEAD_BYTES) as i64 {
            libc::fcntl(pipe, libc::F_SETFL, flags | libc::O_DIRECT);
        }
    }
}

/// Keep the source fed: what the buddy said when there is any, silence when there is not and
/// nothing is left in front of it, and nothing at all when what is already in front of it would
/// be heard as delay. See [`ALLOWANCE`] for why this is looked at rather than trusting the pipe
/// to push back, and [`LEAD_BYTES`] for what goes in front of speech that finds the source dry. A piece
/// with nothing in it says that a voice begins: see [`BEGINS_BYTES`].
///
/// What is left of a voice once a recording is over is taken back, or whoever records next, for another
/// application perhaps, would hear the end of it first. **As far as it is in the pipe**: `pw-cat` has some
/// of it already, which a PipeWire client of the host's own could drop as well.
///
/// How much the source took, once it has ended; nothing if it is the microphone that has gone.
fn write(mut stdin: impl Pipe, waiting: &Receiver<Vec<u8>>, per_second: f64) -> Option<usize> {
    let mut wrote = 0usize;
    let silence = vec![0u8; SILENCE_BYTES];
    let allowance = (per_second * ALLOWANCE.as_secs_f64()) as usize;
    let mut thrown_away = 0usize;
    let mut complained = false;
    // Whether what was written last was said.
    let mut speech = false;
    loop {
        let said = match waiting.recv_timeout(PATIENCE) {
            Ok(said) => Some(said),
            Err(RecvTimeoutError::Timeout) => None,
            // Nobody will ever send again: the microphone itself has been dropped.
            Err(RecvTimeoutError::Disconnected) => return None,
        };
        if stdin.ended() {
            return Some(wrote.saturating_sub(stdin.unread()));
        }
        let ahead = stdin.unread();
        if said.is_none() && ahead > 0 {
            // Nobody has taken it in all this time.
            if std::mem::take(&mut speech) {
                wrote -= stdin.take_back();
            }
            continue;
        }
        if ahead > allowance {
            // Late sound is worse than missing sound: a voice half a second behind a face is
            // harder to talk over than one with a gap in it.
            thrown_away += said.as_deref().map_or(0, <[u8]>::len);
            if !complained && thrown_away as f64 > per_second {
                complained = true;
                log::warn!(
                    "microphone: arriving faster than it can be played; catching up by \
                     dropping some of it"
                );
            }
            continue;
        }
        speech = said.is_some();
        let bytes = said.as_deref().unwrap_or(&silence);
        let lead = match &said {
            Some(said) if said.is_empty() => BEGINS_BYTES.saturating_sub(ahead).div_ceil(LEAD_BYTES),
            Some(_) if ahead == 0 => 1,
            _ => 0,
        };
        for packet in std::iter::repeat_n(&silence[..LEAD_BYTES], lead).chain(bytes.chunks(LEAD_BYTES)) {
            if stdin.write_all(packet).is_err() {
                return Some(wrote.saturating_sub(stdin.unread()));
            }
            wrote += packet.len();
        }
    }
}

/// What to put in an application's environment so it records from the headset.
///
/// `PULSE_SOURCE` only; the PipeWire equivalent is `target.object`, which is one property for
/// every stream an application has and is already spoken for by its sink. An application that
/// speaks PipeWire natively and picks its own input is moved instead — see [`crate::route`].
pub fn environment() -> Vec<(String, String)> {
    vec![("PULSE_SOURCE".to_string(), NODE.to_string())]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::sync_channel;

    #[test]
    fn a_quiet_link_still_feeds_the_device() {
        // Nothing to say, and the source is still written to -- which is what keeps it in the
        // graph for an application that has not started yet.
        let (written, looks) = with_nothing_said(|written| written);
        assert_eq!(written, vec![0; SILENCE_BYTES * looks], "silence was written, at every look");
    }

    #[test]
    fn silence_does_not_pile_up_before_a_source_that_nobody_records_from() {
        // It takes nothing then, and all that lies in front of it is heard before the buddy is.
        let (written, looks) = with_nothing_said(|_| 0);
        assert!(looks > 1);
        assert_eq!(written, vec![0; SILENCE_BYTES]);
    }

    #[test]
    fn what_the_buddy_says_is_written_whole_and_in_order() {
        // Behind a little silence, since nothing was left before the source; and only behind that.
        let written = said(&[&[1, 2, 3, 4], &[5, 6]], |_| 0);
        let (before, said) = written.split_at(LEAD_BYTES);
        assert!(before.iter().all(|byte| *byte == 0));
        assert_eq!(said, [1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn a_voice_is_heard_whole_once_it_is_a_little_ahead_of_the_source() {
        // As the devices' programs hand on what they record: 480, 1024 or 2048 samples at a time, out of
        // which go pieces of 960. And wherever in a cycle of the graph the first of them arrives.
        for lump in [480, 1024, 2048] {
            for offset in 0..11 {
                let lump = f64::from(lump) / f64::from(RATE);
                let graph = heard(arrivals(lump, offset), false, 512);
                let missed = graph.missed.iter().filter(|at| **at > 1.0).count();
                assert_eq!(missed, 0, "in nine seconds, of {lump} s at a time, from {offset} ms");
                // And it is not a delay that it is paid with: no more lies before the source than it needs.
                let least = graph.before.iter().filter(|(at, _)| *at > 1.0).map(|(_, bytes)| *bytes).min();
                assert!(least.is_some_and(|least| least < SILENCE_BYTES), "{least:?} bytes, of {lump} s at a time, from {offset} ms");
            }
        }
    }

    #[test]
    fn a_voice_begins_as_far_ahead_of_the_source_as_it_comes_to_be() {
        // With the cycles the source asks for, and wherever in one the first of it arrives.
        for lump in [480, 1024, 2048] {
            for offset in 0..22 {
                let lump = f64::from(lump) / f64::from(RATE);
                let arrivals = arrivals(lump, offset);
                let first = arrivals[0];
                let missed = |graph: &Graph| graph.missed.iter().filter(|at| (first + 0.02..1.0).contains(*at)).count();
                let later = |graph: &Graph| graph.before.iter().filter(|(at, _)| *at > 1.0).map(|(_, bytes)| *bytes).min();
                let (by_itself, begun) = (heard(arrivals.clone(), false, 1024), heard(arrivals, true, 1024));
                assert_eq!(missed(&begun), 0, "in its first second, of {lump} s at a time, from {offset} ms");
                assert!(later(&begun) <= later(&by_itself), "{:?} bytes ahead, and {:?} by itself", later(&begun), later(&by_itself));
            }
        }
    }

    /// When the pieces of a voice arrive, in seconds: of 20 ms each, from a program that hands on so much of
    /// what it records at a time, and so many milliseconds into a cycle of the graph.
    fn arrivals(lump: f64, offset: i32) -> Vec<f64> {
        (1..500).map(|piece| (f64::from(piece) * 0.02 / lump - 1e-9).ceil() * lump + f64::from(offset) * 1e-3).collect()
    }

    /// A source as `pw-cat` is one, in a time of its own: with every cycle of the graph it takes so many
    /// samples. Where the pipe has fewer it waits for the rest, the cycles that pass meanwhile are
    /// missed, and what it is given then is not heard. It reads as C does: what the pipe gives it at one
    /// read, and what it does not need yet it keeps.
    #[derive(Default)]
    struct Graph {
        /// How many bytes it takes.
        cycle: usize,
        arrivals: std::collections::VecDeque<f64>,
        now: f64,
        pipe: std::collections::VecDeque<usize>,
        kept: usize,
        waits: bool,
        /// When a cycle was missed.
        missed: Vec<f64>,
        /// When a piece arrived, and how much was still before the source, in the pipe or kept.
        before: Vec<(f64, usize)>,
    }

    impl Graph {
        /// Whether there was enough for one cycle.
        fn takes(&mut self) -> bool {
            while self.kept < self.cycle {
                let Some(read) = self.pipe.pop_front() else { return false };
                self.kept += read;
            }
            self.kept -= self.cycle;
            true
        }
    }

    struct Playing(std::cell::RefCell<Graph>);

    impl Write for &Playing {
        fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
            let mut graph = self.0.borrow_mut();
            graph.pipe.push_back(buffer.len());
            graph.waits = graph.waits && !graph.takes();
            Ok(buffer.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Pipe for &Playing {
        fn take_back(&mut self) -> usize {
            self.0.borrow_mut().pipe.drain(..).sum()
        }
        fn unread(&self) -> usize {
            self.0.borrow().pipe.iter().sum()
        }
        /// Asked once for every piece that arrives, so this is where the time until then passes.
        fn ended(&self) -> bool {
            let mut graph = self.0.borrow_mut();
            let Some(arrives) = graph.arrivals.pop_front() else { return false };
            while graph.now <= arrives {
                graph.waits = graph.waits || !graph.takes();
                if graph.waits {
                    let now = graph.now;
                    graph.missed.push(now);
                }
                graph.now += graph.cycle as f64 / PER_SECOND;
            }
            let before = graph.kept + graph.pipe.iter().sum::<usize>();
            graph.before.push((arrives, before));
            false
        }
    }

    /// What becomes of a voice whose pieces, of 20 ms, arrive at these times, in seconds; and whether it
    /// is said that it begins. With cycles of so many samples.
    fn heard(mut arrivals: Vec<f64>, begins: bool, cycle: usize) -> Graph {
        let (pcm, waiting) = sync_channel(arrivals.len() + 1);
        if begins {
            pcm.send(Vec::new()).unwrap();
            arrivals.insert(0, arrivals[0]);
        }
        for _ in usize::from(begins)..arrivals.len() {
            pcm.send(vec![7u8; SILENCE_BYTES]).unwrap();
        }
        drop(pcm);
        let playing = Playing(Graph { cycle: cycle * 2, arrivals: arrivals.into(), ..Graph::default() }.into());
        write(&playing, &waiting, PER_SECOND);
        playing.0.into_inner()
    }

    #[test]
    fn a_program_reads_no_more_ahead_than_was_written_at_a_time() {
        // It has room for 4096 bytes, as C's buffer does, and finds more than that when it reads.
        let script = "while [ ! -e \"$0.end\" ]; do sleep 0.02; done; exec dd bs=4096 count=1 of=\"$0.heard\"";
        let work = std::env::temp_dir().join(format!("spatiand-host-packets-{}", std::process::id()));
        let mut child = Command::new("sh").args(["-c", script]).arg(&work).stdin(Stdio::piped()).stderr(Stdio::null()).spawn().expect("sh");
        let mut stdin = child.stdin.take().expect("piped");
        in_packets(&stdin, PER_SECOND);
        for piece in 0..8 {
            stdin.write_all(&[piece; LEAD_BYTES]).expect("there is room");
        }
        assert_eq!(stdin.unread(), 8 * LEAD_BYTES);
        std::fs::write(work.with_extension("end"), "").expect("a folder to write in");
        child.wait().expect("it is this one's");
        assert_eq!(std::fs::read(work.with_extension("heard")).expect("it has read").len(), LEAD_BYTES);
        assert_eq!(stdin.unread(), 7 * LEAD_BYTES);
        clear(&work);
    }

    #[test]
    fn a_pipe_with_few_places_is_left_to_hold_what_may_lie_before_the_source() {
        // As somebody with a thousand pipes open is given them. It is not waited for here, but refused.
        let mut child = Command::new("sleep").arg("60").stdin(Stdio::piped()).spawn().expect("sleep");
        let mut stdin = child.stdin.take().expect("piped");
        let pipe = stdin.as_raw_fd();
        // SAFETY: this test's own pipe, and numbers.
        let flags = unsafe {
            libc::fcntl(pipe, libc::F_SETPIPE_SZ, 2 * libc::sysconf(libc::_SC_PAGESIZE));
            libc::fcntl(pipe, libc::F_SETFL, libc::O_NONBLOCK);
            in_packets(&stdin, PER_SECOND);
            libc::fcntl(pipe, libc::F_GETFL)
        };
        assert_ne!(flags & libc::O_NONBLOCK, 0, "what else the pipe was told is kept");
        let most = (PER_SECOND * ALLOWANCE.as_secs_f64()) as usize + SILENCE_BYTES;
        for packet in vec![7; most].chunks(LEAD_BYTES) {
            stdin.write_all(packet).expect("there is room for it");
        }
        assert_eq!(stdin.unread(), most);
        child.kill().expect("it is still running");
        child.wait().expect("it is this one's");
    }

    #[test]
    fn going_quiet_does_not_take_the_device_away() {
        // The failure this whole module is about: an application enumerating devices after the
        // buddy stopped speaking must still find one.
        let (work, runs, mut microphone) = with_a_source("exec sleep 60");
        assert_eq!(runs(1), 1);
        microphone.quiet();
        assert!(!microphone.source.known().given_up);
        clear(&work);
    }

    /// A microphone whose source is this script, told in `$0` where it may write: `$0.runs` has a
    /// line for each time it was started, and what is returned waits for so many, and says how many
    /// there are.
    fn with_a_source(script: &str) -> (std::path::PathBuf, impl Fn(usize) -> usize, Microphone) {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let work = std::env::temp_dir().join(format!("spatiand-host-microphone-{}-{}", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        let runs = work.with_extension("runs");
        let (name, script) = (work.clone(), format!("echo >> \"$0.runs\"; {script}"));
        let microphone = Microphone::new(move |_, _| {
            let mut command = Command::new("sh");
            command.arg("-c").arg(&script).arg(&name);
            command
        });
        let started = move || std::fs::read(&runs).map_or(0, |lines| lines.len());
        (work, move |wanted| { until(|| started() >= wanted); started() }, microphone)
    }

    fn clear(work: &std::path::Path) {
        for left in ["runs", "heard", "end"] {
            let _ = std::fs::remove_file(work.with_extension(left));
        }
    }

    #[test]
    fn a_source_that_never_works_is_tried_once_each_time_the_session_starts_to_send() {
        let (work, runs, mut microphone) = with_a_source("echo 'error: nobody is there' >&2; exit 1");
        until(|| microphone.source.known().given_up);
        assert_eq!(runs(1), 1, "as the host starts");
        assert_eq!(microphone.source.known().why, "pw-cat ended (exit status: 1): error: nobody is there");
        for times in 2..4 {
            for _ in 0..20 {
                microphone.feed(&[1, 2], RATE, CHANNELS);
                until(|| microphone.source.known().given_up);
            }
            assert_eq!(runs(times), times);
            microphone.quiet();
        }
        clear(&work);
    }

    #[test]
    fn a_source_that_never_works_is_tried_once_more_for_each_pipewire_that_is_met() {
        let (work, runs, mut microphone) = with_a_source("exit 1");
        for times in 1..4 {
            until(|| microphone.source.known().given_up);
            assert_eq!(runs(times), times);
            microphone.met();
        }
        clear(&work);
    }

    #[test]
    fn a_source_started_just_too_early_for_the_pipewire_that_is_met_is_tried_once_more() {
        // PipeWire is met while it is still on its way out, for want of one.
        let (work, runs, mut microphone) = with_a_source("while [ ! -e \"$0.end\" ]; do sleep 0.02; done; rm \"$0.end\"; exit 1");
        assert_eq!(runs(1), 1);
        microphone.met();
        std::fs::write(work.with_extension("end"), "").expect("a folder to write in");
        assert_eq!(runs(2), 2);
        std::fs::write(work.with_extension("end"), "").expect("a folder to write in");
        until(|| microphone.source.known().given_up);
        assert_eq!(runs(2), 2);
        clear(&work);
    }

    #[test]
    fn a_source_that_worked_is_opened_again_at_once() {
        // The first takes two bytes and ends, as one does whose PipeWire is stopped; the next stays.
        let (work, runs, mut microphone) =
            with_a_source("[ $(wc -l < \"$0.runs\") = 1 ] && { head -c 2 > /dev/null; exit 1; }; exec cat > \"$0.heard\"");
        microphone.feed(&[1, 2], RATE, CHANNELS);
        assert_eq!(runs(2), 2, "with nothing more said");
        microphone.feed(&[3, 4], RATE, CHANNELS);
        let heard = work.with_extension("heard");
        until(|| std::fs::read(&heard).is_ok_and(|heard| heard.windows(2).any(|two| two == [3, 4])));
        assert_eq!(microphone.source.known().why, "");
        clear(&work);
    }

    #[test]
    fn each_time_the_session_starts_to_send_a_voice_begins() {
        let (work, _, mut microphone) = with_a_source("exec cat > \"$0.heard\"");
        let heard = work.with_extension("heard");
        let before = |said: [u8; 2]| {
            let place = || std::fs::read(&heard).ok()?.windows(2).position(|two| two == said);
            until(|| place().is_some());
            place().unwrap()
        };
        microphone.feed(&[1, 2], RATE, CHANNELS);
        let first = before([1, 2]);
        microphone.quiet();
        microphone.feed(&[3, 4], RATE, CHANNELS);
        // And what is written while nothing is said, twenty milliseconds at a time, and in front of
        // a voice that found all of it taken already, ten.
        for silence in [first, before([3, 4]) - first - 2] {
            assert!(silence >= BEGINS_BYTES && silence % LEAD_BYTES == 0, "{silence} bytes");
        }
        clear(&work);
    }

    #[test]
    fn a_source_that_was_seen_is_opened_again_though_nobody_recorded_from_it() {
        let (work, runs, microphone) = with_a_source("while [ ! -e \"$0.end\" ]; do sleep 0.02; done; rm \"$0.end\"; exit 1");
        assert_eq!(runs(1), 1);
        microphone.source.in_the_graph();
        std::fs::write(work.with_extension("end"), "").expect("a folder to write in");
        assert_eq!(runs(2), 2);
        // The second is not in the graph, and ends as well.
        std::fs::write(work.with_extension("end"), "").expect("a folder to write in");
        until(|| microphone.source.known().given_up);
        assert_eq!(runs(2), 2);
        clear(&work);
    }

    #[test]
    fn what_a_program_said_is_told_by_its_first_line_and_its_last() {
        let told = |said: &str| words(said.as_bytes());
        assert_eq!(told("error: pw_context_connect() failed: Host is down\n"), "error: pw_context_connect() failed: Host is down");
        // An older PipeWire's.
        assert_eq!(told("pw-cat: unrecognized option '--raw'\npw-cat [options] [<file>|-]\n  -h, --help\n\n"), "pw-cat: unrecognized option '--raw' ... -h, --help");
        assert_eq!(told(""), "");
    }

    #[test]
    fn a_program_that_is_not_there_is_said_once() {
        let mut microphone = Microphone::new(|_, _| Command::new("/nowhere/pw-cat"));
        for _ in 0..3 {
            microphone.feed(&[1, 2], RATE, CHANNELS);
            until(|| microphone.source.known().given_up);
            assert!(microphone.source.known().why.starts_with("could not start pw-cat (No such file"));
        }
    }

    /// 48 kHz, one channel, two bytes a sample: what the session sends.
    const PER_SECOND: f64 = 96_000.0;

    #[test]
    fn a_burst_is_thrown_away_rather_than_turned_into_delay() {
        // The half-second lag, as a test. A second of speech arrives all at once -- a lump the
        // link was holding. Writing all of it would put a second of sound in front of a reader
        // that plays one second per second, and every word after it would be a second late for
        // as long as the session lasted. What must come out the other side is the allowance
        // and not much more.
        let chunk = vec![7u8; 1920];
        let written = said(&[chunk.as_slice(); 50], |_| 0).len();
        let allowance = (PER_SECOND * ALLOWANCE.as_secs_f64()) as usize;
        assert!(
            written <= allowance + chunk.len(),
            "wrote {written} bytes, which is more than the {allowance} allowed to be waiting"
        );
        assert!(written > 0, "it must still write what it can play");
    }

    /// A source that, of so many bytes written, has taken as many as `taken` says. By nobody's
    /// clock: how busy this machine is makes no difference to it.
    struct Takes<F> {
        written: Vec<u8>,
        looks: std::cell::Cell<usize>,
        taken: F,
        /// It ends once it has been looked at so often.
        until: usize,
    }

    impl<F: Fn(usize) -> usize> Write for &mut Takes<F> {
        fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
            self.written.extend_from_slice(buffer);
            Ok(buffer.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<F: Fn(usize) -> usize> Pipe for &mut Takes<F> {
        fn take_back(&mut self) -> usize {
            let unread = self.unread();
            self.written.truncate(self.written.len() - unread);
            unread
        }
        fn unread(&self) -> usize {
            self.written.len() - (self.taken)(self.written.len())
        }
        fn ended(&self) -> bool {
            let ended = self.looks.get() == self.until;
            self.looks.set(self.looks.get() + usize::from(!ended));
            ended
        }
    }

    /// What a source is given of these pieces, all of them there when the writer first looks.
    fn said(pieces: &[&[u8]], taken: impl Fn(usize) -> usize) -> Vec<u8> {
        let (pcm, waiting) = sync_channel(pieces.len());
        for piece in pieces {
            pcm.send(piece.to_vec()).unwrap();
        }
        drop(pcm);
        let mut source = Takes { written: Vec::new(), looks: 0.into(), taken, until: usize::MAX };
        write(&mut source, &waiting, PER_SECOND);
        source.written
    }

    /// What it is given while nobody says anything, and how often it was looked at.
    fn with_nothing_said(taken: impl Fn(usize) -> usize) -> (Vec<u8>, usize) {
        let (_pcm, waiting) = sync_channel(QUEUE);
        let mut source = Takes { written: Vec::new(), looks: 0.into(), taken, until: 4 };
        write(&mut source, &waiting, PER_SECOND);
        (source.written, source.looks.into_inner())
    }

    #[test]
    fn what_nobody_took_of_a_recording_is_not_heard_as_the_next_begins() {
        let (pcm, waiting) = sync_channel(QUEUE);
        for _ in 0..QUEUE {
            pcm.send(vec![7; SILENCE_BYTES]).unwrap();
        }
        // It has taken a little of it when nobody records any more.
        let mut source = Takes { written: Vec::new(), looks: 0.into(), taken: |written: usize| written.min(LEAD_BYTES + 2), until: QUEUE + 4 };
        assert_eq!(write(&mut source, &waiting, PER_SECOND), Some(LEAD_BYTES + 2), "so much of it was taken");
        let said: Vec<usize> = source.written.iter().enumerate().filter(|(_, byte)| **byte != 0).map(|(at, _)| at).collect();
        assert_eq!(said, [LEAD_BYTES, LEAD_BYTES + 1], "what it has taken, and no more of it");
        assert_eq!(source.written.len(), LEAD_BYTES + 2 + SILENCE_BYTES, "silence is what lies before it");
    }

    #[test]
    fn what_a_program_has_not_taken_is_read_from_its_pipe() {
        // It takes nothing, as the source does while nobody records from it.
        let mut child = Command::new("sleep").arg("60").stdin(Stdio::piped()).spawn().expect("sleep");
        let mut stdin = child.stdin.take().expect("piped");
        assert_eq!((stdin.unread(), stdin.ended()), (0, false));
        stdin.write_all(&[1, 2, 3]).expect("it is there");
        assert_eq!((stdin.unread(), stdin.ended()), (3, false));
        assert_eq!((stdin.take_back(), stdin.unread(), stdin.ended()), (3, 0, false));
        stdin.write_all(&[4, 5, 6]).expect("it is still there");
        assert_eq!((stdin.unread(), stdin.ended()), (3, false));
        child.kill().expect("it is still running");
        child.wait().expect("it is this one's");
        // What another test starts in this moment has the other end as well, until it is the program.
        until(|| stdin.ended());
        assert_eq!(stdin.unread(), 3);
    }

    /// Something this machine does in its own time: waited for, however busy it is, within reason.
    fn until(done: impl Fn() -> bool) {
        for _ in 0..6000 {
            if done() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("it did not happen");
    }
}
