//! The microphone, for what the room itself listens with -- dictation, the assistant -- and, on the
//! phone and the Mac, for a page of SpatiMesh's that records (`own::mic`).
//!
//! The microphone is the engine's on every platform (`spatiand_audio::server::Capture`), as a remote
//! host's is (`remote/microphone.rs`): PipeWire's default source on Linux, which is whatever the
//! desktop's sound settings chose, and the platform's own capture on the Mac and Android. 16 kHz mono,
//! Whisper's own, handed to a sink on a thread of the capture's. Stopped when dropped.
//!
//! `SPATIAND_LISTEN_WAV=<file>` makes a WAV file the microphone, played at its own pace and
//! followed by a room's quiet: how all of them are tested with nobody there to speak, and with no
//! microphone opened in anybody's room.

use spatiand_audio::server::Capture;

/// What is recording.
pub struct Microphone {
    _capture: Option<Capture>,
    /// A file playing as the microphone: told to stop when this is dropped.
    file: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}

/// Where the samples go.
pub type Sink = Box<dyn FnMut(&[i16]) + Send>;

impl Microphone {
    /// Open the microphone at `rate`, mono.
    pub fn open(rate: u32, sink: Sink) -> Result<Microphone, String> {
        Microphone::open_as(rate, sink, false)
    }

    /// As [`Microphone::open`], for what only listens beside the buddy's applications -- the
    /// room's assistant: it gives the microphone way to any of theirs that records
    /// (`spatiand_audio::server::Capture::open_beside`: on Android it is not private, and a call
    /// has the microphone while it listens; PipeWire and the Mac share it with everyone anyway).
    pub fn open_beside(rate: u32, sink: Sink) -> Result<Microphone, String> {
        Microphone::open_as(rate, sink, true)
    }

    fn open_as(rate: u32, sink: Sink, beside: bool) -> Result<Microphone, String> {
        if let Some(file) = std::env::var_os("SPATIAND_LISTEN_WAV") {
            return play_file(std::path::Path::new(&file), rate, sink);
        }
        // On the Mac, opening it before its owner has allowed it puts macOS's question on a
        // screen they cannot see or click, with the mouse the room's.
        #[cfg(target_os = "macos")]
        if !crate::mac::MICROPHONE_ALLOWED.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("Spatiand may not use the microphone yet: choose \u{201C}Allow the microphone\u{201D} in Spatiand's menu on the Mac".into());
        }
        let capture = if beside { Capture::open_beside(rate, 1, sink)? } else { Capture::open(rate, 1, sink)? };
        Ok(Microphone { _capture: Some(capture), file: None })
    }
}

impl Drop for Microphone {
    fn drop(&mut self) {
        if let Some(stop) = &self.file {
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

/// A WAV file as the microphone: at `rate`, in real time, then a quiet room until stopped.
fn play_file(path: &std::path::Path, rate: u32, mut sink: Sink) -> Result<Microphone, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let (pcm, from) = spatiand_voice::hemera::read_wav(&bytes).ok_or_else(|| format!("{} is not a 16-bit WAV file", path.display()))?;
    let n = (pcm.len() as u64 * rate as u64 / from.max(1) as u64) as usize;
    let samples: Vec<i16> = (0..n)
        .map(|i| {
            let x = i as f64 * from as f64 / rate as f64;
            let (a, f) = (x.floor() as usize, x.fract());
            let s0 = pcm[a.min(pcm.len() - 1)] as f64;
            let s1 = pcm[(a + 1).min(pcm.len() - 1)] as f64;
            (s0 + (s1 - s0) * f) as i16
        })
        .collect();
    log::info!("listen: playing {} as the microphone ({:.1} s)", path.display(), n as f32 / rate as f32);
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stopped = stop.clone();
    std::thread::Builder::new()
        .name("listen-file".into())
        .spawn(move || {
            let piece = rate as usize / 100;
            let mut seed = 1u32;
            let mut at = 0;
            // A moment of the room first, as when a person presses the key and then speaks: the
            // pause detector learns the room's noise in its first moments.
            let mut lead = 80;
            // On the clock, as a device's samples come: a sleep of ten milliseconds each time
            // ran a percent or more slow, and a microphone that slow is no microphone (the
            // assistant's echo canceller follows a device's clock against its own voice's).
            let mut due = std::time::Instant::now();
            while !stopped.load(std::sync::atomic::Ordering::Relaxed) {
                let chunk: Vec<i16> = if lead > 0 {
                    lead -= 1;
                    (0..piece)
                        .map(|_| {
                            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                            ((seed >> 16) as i16) % 40
                        })
                        .collect()
                } else if at < samples.len() {
                    let end = (at + piece).min(samples.len());
                    let chunk = samples[at..end].to_vec();
                    at = end;
                    chunk
                } else {
                    // A room's quiet: faint noise, never digital silence.
                    (0..piece)
                        .map(|_| {
                            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                            ((seed >> 16) as i16) % 40
                        })
                        .collect()
                };
                sink(&chunk);
                due += std::time::Duration::from_millis(10);
                let now = std::time::Instant::now();
                if due > now {
                    std::thread::sleep(due - now);
                }
            }
        })
        .map_err(|e| format!("no thread for the microphone: {e}"))?;
    Ok(Microphone { _capture: None, file: Some(stop) })
}

