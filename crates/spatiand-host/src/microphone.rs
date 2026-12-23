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
//! There is nothing to clean up. `pw-cat` reads from a pipe this process holds, so when the
//! host goes the pipe closes, `pw-cat` sees the end of its input and leaves with it. A source
//! left behind would be a microphone in the desktop's sound menu that hears nothing.

use std::io::Write;
use std::os::fd::AsRawFd;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use spatiand_stream::audio::RATE;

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
pub fn shared() -> &'static Mutex<Microphone> {
    static MICROPHONE: OnceLock<Mutex<Microphone>> = OnceLock::new();
    MICROPHONE.get_or_init(|| Mutex::new(Microphone::new()))
}

/// Open the device, before any application looks for one. See the module notes.
pub fn start() {
    let _ = shared();
}

/// The buddy's microphone, as this machine sees it.
pub struct Microphone {
    live: Option<Live>,
    /// Said once, not once for every piece that cannot be written.
    complained: bool,
}

/// An open source, and the way to put sound into it.
struct Live {
    /// What shape it was opened in, so a stream that arrives in another is answered with a
    /// new one.
    shape: (u32, u16),
    pcm: SyncSender<Vec<u8>>,
}

impl Microphone {
    /// Open the source at the shape the session sends, and start feeding it.
    pub fn new() -> Microphone {
        Microphone {
            live: open(RATE, CHANNELS),
            complained: false,
        }
    }

    /// Play a piece of what the buddy said into the graph.
    pub fn feed(&mut self, pcm: &[u8], rate: u32, channels: u16) {
        if self.live.as_ref().is_some_and(|live| live.shape != (rate, channels)) {
            log::info!("microphone: the buddy's is {rate} Hz x {channels}; opening it again");
            self.live = None;
        }
        if self.live.is_none() {
            self.live = open(rate, channels);
        }
        let Some(live) = self.live.as_ref() else {
            return;
        };
        match live.pcm.try_send(pcm.to_vec()) {
            Ok(()) => self.complained = false,
            Err(TrySendError::Full(_)) => {
                if !self.complained {
                    self.complained = true;
                    log::warn!("microphone: the source is not keeping up; some speech is lost");
                }
            }
            // The writer has gone, and with it the device. The next piece opens another.
            Err(TrySendError::Disconnected(_)) => {
                log::warn!("microphone: the source stopped listening");
                self.live = None;
            }
        }
    }

    /// The session has stopped sending. **The device stays**; it goes quiet, which is what a
    /// real microphone in a silent room does, and an application recording from it carries on
    /// without noticing that anything happened.
    pub fn quiet(&mut self) {}
}

impl Default for Microphone {
    fn default() -> Microphone {
        Microphone::new()
    }
}

fn open(rate: u32, channels: u16) -> Option<Live> {
    let properties = format!(
        "{{ media.class = Audio/Source node.name = \"{NODE}\" node.description = \
         \"Headset Microphone (Spatiand)\" }}"
    );
    let child = Command::new("pw-cat")
        .args([
            "--playback",
            "--raw",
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
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(e) => {
            log::warn!("microphone: could not start pw-cat ({e}); nothing here can be spoken into");
            return None;
        }
    };
    let Some(stdin) = child.stdin.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };
    let (pcm, waiting) = sync_channel(QUEUE);
    let per_second = f64::from(rate) * f64::from(channels) * 2.0;
    let started = std::thread::Builder::new()
        .name("microphone".into())
        .spawn(move || {
            write(stdin, &waiting, per_second);
            let _ = child.kill();
            let _ = child.wait();
        });
    if let Err(e) = started {
        log::warn!("microphone: could not feed the source ({e}); nothing here can be spoken into");
        return None;
    }
    log::info!(
        "microphone: applications here will see one recording device, {NODE}, \
         quiet until the buddy speaks"
    );
    Some(Live {
        shape: (rate, channels),
        pcm,
    })
}

/// The way into the source.
trait Pipe: Write {
    /// How much of what was written the source has not taken, in bytes; also once it has ended.
    fn unread(&self) -> usize;
    /// Whether nobody holds the other end any more.
    fn ended(&self) -> bool;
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
}

/// Keep the source fed: what the buddy said when there is any, silence when there is not and
/// nothing is left in front of it, and nothing at all when what is already in front of it would
/// be heard as delay. See [`ALLOWANCE`] for why this is looked at rather than trusting the pipe
/// to push back.
fn write(mut stdin: impl Pipe, waiting: &Receiver<Vec<u8>>, per_second: f64) {
    let silence = vec![0u8; SILENCE_BYTES];
    let allowance = (per_second * ALLOWANCE.as_secs_f64()) as usize;
    let mut thrown_away = 0usize;
    let mut complained = false;
    loop {
        let said = match waiting.recv_timeout(PATIENCE) {
            Ok(said) => Some(said),
            Err(RecvTimeoutError::Timeout) => None,
            // Nobody will ever send again: the microphone itself has been dropped.
            Err(RecvTimeoutError::Disconnected) => return,
        };
        if stdin.ended() {
            return;
        }
        let ahead = stdin.unread();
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
        let bytes = match said.as_deref() {
            None if ahead > 0 => continue,
            said => said.unwrap_or(&silence),
        };
        if stdin.write_all(bytes).is_err() {
            return;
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
        assert_eq!(said(&[&[1, 2, 3, 4], &[5, 6]], |written| written), [1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn going_quiet_does_not_take_the_device_away() {
        // The failure this whole module is about: an application enumerating devices after the
        // buddy stopped speaking must still find one.
        let mut microphone = Microphone {
            live: Some(Live {
                shape: (RATE, CHANNELS),
                pcm: sync_channel(QUEUE).0,
            }),
            complained: false,
        };
        microphone.quiet();
        assert!(microphone.live.is_some());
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
        fn unread(&self) -> usize {
            self.looks.set(self.looks.get() + 1);
            self.written.len() - (self.taken)(self.written.len())
        }
        fn ended(&self) -> bool {
            self.looks.get() == self.until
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
    fn what_a_program_has_not_taken_is_read_from_its_pipe() {
        // It takes nothing, as the source does while nobody records from it.
        let mut child = Command::new("sleep").arg("60").stdin(Stdio::piped()).spawn().expect("sleep");
        let mut stdin = child.stdin.take().expect("piped");
        assert_eq!((stdin.unread(), stdin.ended()), (0, false));
        stdin.write_all(&[1, 2, 3]).expect("it is there");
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
