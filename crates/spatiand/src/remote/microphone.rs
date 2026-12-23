//! The buddy's microphone, sent up to a host that is listening.
//!
//! A remote application with voice in it — a viewer, a call, a game with a squad — needs a
//! microphone, and the useful one is here, on the headset. So this captures whatever the Deck
//! is set to record from and sends it on a stream of its own, with the same header sound
//! coming the other way carries (see `spatiand_stream::audio`): mono, because a voice is one
//! thing and mono halves what it costs.
//!
//! **Only while the host is listening.** The host asks for it when one of its applications
//! opens a capture stream and withdraws the request when the last one closes — so a
//! microphone in this room is not open because a program on another machine happens to be
//! running. If the buddy would rather it never was, `remote_microphone = false` in the
//! preferences settles it and nothing here ever starts.
//!
//! Capture is `pw-record` on the default source, which is whatever the buddy has chosen in
//! the desktop's own sound settings — the Deck's built-in microphone, the glasses, or a
//! headset. There is nothing to configure here that is not already configured there.
//!
//! **Meanwhile the room's assistant has none of it**, and is told that the host is using it, as
//! when another application records (`assist::MicTaken`): from the moment the host asks until it
//! withdraws or the link goes, whatever the capture makes of it. The owner, 2026-12-23: "If
//! spatipal listen, surely only when the claude desktop not open mic, the sound goes to hemera"
//! -- what is said to an application on the host is for it, and the pal's name said there is not
//! for the pal. The host does not say which of its applications listens, so it is told by the
//! host's name.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use spatiand_stream::audio::{AudioHeader, Coding, RATE};

/// One channel: a microphone is a voice, and stereo would be the same voice twice.
const CHANNELS: u16 = 1;
/// Ten milliseconds, to match the sound coming the other way.
const CHUNK_BYTES: usize = (RATE as usize / 100) * CHANNELS as usize * 2;
/// How many of them may wait for the link: see [`send`].
const QUEUE: usize = 4;

/// The buddy's microphone, if it is being sent.
#[derive(Default)]
pub struct Microphone {
    sending: Option<Arc<AtomicBool>>,
    /// The assistant's none of it meanwhile.
    taken: Option<crate::assist::MicTaken>,
}

impl Microphone {
    /// Start or stop sending, as the host asks. Doing either twice is harmless. `view`: the
    /// host as it has said it is, whose name the assistant is told meanwhile.
    pub fn want(&mut self, connection: &quinn::Connection, host: &str, view: &std::sync::Mutex<super::HostView>, wanted: bool) {
        // On the Mac, opening the microphone before its owner has allowed it puts a question on a
        // screen they cannot see or click, with the mouse the room's.
        #[cfg(target_os = "macos")]
        let wanted = wanted && crate::mac::MICROPHONE_ALLOWED.load(Ordering::Relaxed);
        match (wanted, self.sending.is_some()) {
            (true, false) => {
                let name = view.lock().ok().and_then(|v| v.name.clone()).unwrap_or_else(|| host.to_string());
                self.taken = Some(crate::assist::MicTaken::new(&name));
                self.start(connection, host);
            }
            (false, true) => self.stop(),
            _ => {}
        }
    }

    /// The link has gone; whatever was being captured stops with it.
    pub fn stop(&mut self) {
        if let Some(stop) = self.sending.take() {
            stop.store(true, Ordering::Relaxed);
            log::info!("remote: the microphone is no longer being sent");
        }
        self.taken = None;
    }

    fn start(&mut self, connection: &quinn::Connection, host: &str) {
        let stop = Arc::new(AtomicBool::new(false));
        self.sending = Some(stop.clone());
        let connection = connection.clone();
        let host = host.to_string();
        tokio::spawn(async move {
            if let Err(e) = send(&connection, &stop).await {
                log::warn!("remote {host}: the microphone stopped ({e})");
            }
        });
    }
}

impl Drop for Microphone {
    fn drop(&mut self) {
        self.stop();
    }
}

async fn send(connection: &quinn::Connection, stop: &AtomicBool) -> Result<(), String> {
    let mut stream = connection
        .open_uni()
        .await
        .map_err(|e| format!("no stream for it: {e}"))?;
    // The encoder is made before the header is sent, so that a machine whose ffmpeg cannot
    // do Opus says so here and carries on with samples rather than opening a stream the other
    // end will wait on for ever.
    let mut opus = match spatiand_video::voice::Encoder::new(RATE, CHANNELS) {
        Ok(encoder) => Some(encoder),
        Err(e) => {
            log::warn!("remote: sending the microphone uncompressed ({e})");
            None
        }
    };
    let header = AudioHeader {
        app: "microphone".into(),
        rate: RATE,
        channels: CHANNELS,
        coding: if opus.is_some() { Coding::Opus } else { Coding::Pcm },
    };
    stream
        .write_all(&header.encode())
        .await
        .map_err(|e| format!("could not say what it is: {e}"))?;

    // Four chunks, forty milliseconds. A voice is only worth sending while it is still
    // roughly now: a queue deep enough to ride out a stall is also deep enough to put every
    // word behind it late by the length of the stall, and unlike a file this never catches
    // up. So it is kept short and the overflow is dropped rather than waited on.
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Vec<u8>>(QUEUE);
    let capture = record(tx)?;

    log::info!("remote: sending the microphone");
    // Whether any of it is sound. A capture that yields nothing but digital silence looks
    // exactly like a working microphone from both ends -- the stream opens, the header
    // arrives, the host builds its source -- and the only way anybody found out last time was
    // by measuring the graph from another machine. So it is said here, once, either way.
    let mut heard = false;
    let mut silent_for = 0usize;
    let result = loop {
        if stop.load(Ordering::Relaxed) {
            break Ok(());
        }
        let waited =
            tokio::time::timeout(std::time::Duration::from_millis(200), rx.recv()).await;
        let pcm = match waited {
            // Nothing for a moment: only the chance to notice that the host has stopped asking.
            Err(_) => continue,
            Ok(None) => break Err("the microphone closed".to_string()),
            Ok(Some(pcm)) => pcm,
        };
        // What actually goes out: Opus packets behind their lengths, or the samples
        // themselves when this machine has no encoder.
        let outgoing = match opus.as_mut() {
            None => pcm.clone(),
            Some(opus) => {
                let samples: Vec<i16> = pcm
                    .chunks_exact(2)
                    .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
                    .collect();
                match opus.encode(&samples) {
                    Ok(packets) => packets.iter().flat_map(|p| spatiand_stream::audio::frame(p)).collect(),
                    Err(e) => break Err(format!("the voice encoder stopped: {e}")),
                }
            }
        };
        if !heard {
            if pcm.iter().any(|b| *b != 0) {
                heard = true;
                log::info!("remote: the microphone is picking up sound");
            } else {
                silent_for += pcm.len();
                // Three seconds of perfect zeroes is not a quiet room; a quiet room has a
                // noise floor. It is a device nothing is coming out of.
                if silent_for >= CHUNK_BYTES * 300 {
                    silent_for = 0;
                    log::warn!(
                        "remote: the microphone is sending digital silence -- the chosen \
                         recording device is capturing nothing. Pick another in the sound \
                         settings."
                    );
                }
            }
        }
        // A frame that is not yet whole makes no packet, and there is nothing to send.
        if !outgoing.is_empty() && stream.write_all(&outgoing).await.is_err() {
            break Err("the host stopped listening".to_string());
        }
    };
    drop(capture);
    let _ = stream.finish();
    result
}

/// What is recording: stopped when dropped.
#[cfg(not(any(target_os = "android", target_os = "macos")))]
struct Recording(std::process::Child);

#[cfg(not(any(target_os = "android", target_os = "macos")))]
impl Drop for Recording {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The samples `pw-record` is asked for, and the bytes of one: **twice as wide as what is sent, to have
/// them sooner.** It writes through C's own buffer and hands over 4096 bytes at a time, whatever
/// latency it was asked for. In 16 bits that is 43 ms of a voice, which is more than the queue holds:
/// six per cent of it was dropped here, on a link that took all it was given (2026-12-23). In 32 bits
/// it is 21 ms.
///
/// **That is a way round `pw-record`**; a PipeWire client of the room's own would be handed every
/// quantum as it is recorded, about ten milliseconds.
#[cfg(not(any(target_os = "android", target_os = "macos")))]
const RECORDED: (&str, usize) = ("s32", 4);

/// Record the microphone in ten-millisecond chunks into `tx`, dropping what the link has no
/// room for.
#[cfg(not(any(target_os = "android", target_os = "macos")))]
fn record(tx: tokio::sync::mpsc::Sender<Vec<u8>>) -> Result<Recording, String> {
    // `pw-record` reads whatever the desktop calls the default source. Its output is read on a
    // thread of its own -- a child's pipe is a blocking read, and blocking here would stop
    // everything else this runtime is doing.
    let mut child = Command::new("pw-record")
        .args(spatiand_platform::pipewire::raw("pw-record"))
        .args([
            "--format",
            RECORDED.0,
            "--rate",
            &RATE.to_string(),
            "--channels",
            &CHANNELS.to_string(),
            "--latency",
            "20ms",
            "-P",
            "{ media.name = \"Spatiand (remote)\" }",
            "-",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("could not start pw-record: {e}"))?;
    let out = child.stdout.take().ok_or("pw-record has no output")?;
    std::thread::Builder::new()
        .name("microphone".into())
        .spawn(move || pass_on(out, &tx))
        .map_err(|e| format!("could not read the microphone: {e}"))?;
    Ok(Recording(child))
}

/// Cut what is recorded into chunks for `tx`, until either end is closed.
#[cfg(not(any(target_os = "android", target_os = "macos")))]
fn pass_on(mut out: impl Read, tx: &tokio::sync::mpsc::Sender<Vec<u8>>) {
    let mut recorded = vec![0u8; CHUNK_BYTES / 2 * RECORDED.1];
    let mut lost = 0usize;
    let mut complained = false;
    while out.read_exact(&mut recorded).is_ok() {
        match tx.try_send(sixteen_bits(&recorded)) {
            Ok(()) => {}
            // The link has stopped taking it. Speaking into a queue would only make
            // the delay it comes back with longer.
            Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
                lost += 1;
                if !complained && lost > 100 {
                    complained = true;
                    log::warn!(
                        "remote: the microphone is going out slower than it comes in; \
                         dropping some of it rather than falling behind"
                    );
                }
            }
            Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => return,
        }
    }
}

/// The samples as they are sent, rounded as PipeWire would have.
#[cfg(not(any(target_os = "android", target_os = "macos")))]
fn sixteen_bits(recorded: &[u8]) -> Vec<u8> {
    let samples = recorded.chunks_exact(RECORDED.1).map(|s| i32::from_le_bytes([s[0], s[1], s[2], s[3]]));
    samples.flat_map(|sample| ((sample.saturating_add(1 << 15) >> 16) as i16).to_le_bytes()).collect()
}

/// On Android: Android's microphone through AAudio, in the same chunks.
#[cfg(any(target_os = "android", target_os = "macos"))]
fn record(tx: tokio::sync::mpsc::Sender<Vec<u8>>) -> Result<spatiand_audio::server::Capture, String> {
    let mut chunk: Vec<u8> = Vec::with_capacity(CHUNK_BYTES);
    spatiand_audio::server::Capture::open(
        RATE,
        CHANNELS,
        Box::new(move |samples: &[i16]| {
            for sample in samples {
                chunk.extend_from_slice(&sample.to_le_bytes());
                if chunk.len() == CHUNK_BYTES {
                    // Full is the link falling behind: dropped, as on the Deck.
                    let _ = tx.try_send(std::mem::replace(&mut chunk, Vec::with_capacity(CHUNK_BYTES)));
                }
            }
        }),
    )
}

#[cfg(all(test, not(any(target_os = "android", target_os = "macos"))))]
mod tests {
    use super::*;

    /// A recording as `pw-record` hands it over: C's buffer full at a time. The link has taken what
    /// was queued before the next is there, and no sooner.
    struct Recorded {
        samples: Vec<u8>,
        read: usize,
        queued: tokio::sync::mpsc::Receiver<Vec<u8>>,
        sent: Vec<u8>,
    }

    impl Read for Recorded {
        fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
            if self.read % 4096 == 0 {
                while let Ok(chunk) = self.queued.try_recv() {
                    self.sent.extend(chunk);
                }
            }
            let left = (4096 - self.read % 4096).min(self.samples.len() - self.read).min(into.len());
            into[..left].copy_from_slice(&self.samples[self.read..][..left]);
            self.read += left;
            Ok(left)
        }
    }

    #[test]
    fn nothing_is_lost_of_what_pw_record_hands_over_at_once() {
        let (tx, queued) = tokio::sync::mpsc::channel(QUEUE);
        let second: Vec<i16> = (0..RATE as i32).map(|sample| (sample - 20_000) as i16).collect();
        let samples = second.iter().flat_map(|sample| (i32::from(*sample) << 16).to_le_bytes()).collect();
        let mut recorded = Recorded { samples, read: 0, queued, sent: Vec::new() };
        pass_on(&mut recorded, &tx);
        while let Ok(chunk) = recorded.queued.try_recv() {
            recorded.sent.extend(chunk);
        }
        let sent: Vec<i16> = recorded.sent.chunks_exact(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]])).collect();
        assert_eq!(sent.len(), second.len(), "samples of a second");
        assert!(sent == second);
    }

    #[test]
    fn a_sample_is_rounded_to_the_nearest_it_can_be_sent_as() {
        // A quiet room's noise is not made louder, and nothing wraps round at the top.
        for (recorded, sent) in [(0, 0), (30_000, 0), (-30_000, 0), (40_000, 1), (-40_000, -1), (i32::MAX, i16::MAX), (i32::MIN, i16::MIN)] {
            assert_eq!(sixteen_bits(&i32::to_le_bytes(recorded)), i16::to_le_bytes(sent), "{recorded}");
        }
    }
}
