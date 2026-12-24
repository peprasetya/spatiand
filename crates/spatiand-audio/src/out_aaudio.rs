//! Android's end of the fed engine: one AAudio stream out, and the microphone in.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};

use ndk_sys as ndk;

use super::Sink;

pub const NAME: &str = "AAudio";

unsafe extern "C" fn lost(_stream: *mut ndk::AAudioStream, _user: *mut c_void, error: ndk::aaudio_result_t) {
    log::info!("spatial audio: the output went away ({error}); opening it again");
    super::lost();
}

unsafe extern "C" fn play(
    _stream: *mut ndk::AAudioStream,
    _user: *mut c_void,
    data: *mut c_void,
    frames: i32,
) -> ndk::aaudio_data_callback_result_t {
    super::mix(std::slice::from_raw_parts_mut(data as *mut f32, frames.max(0) as usize * 2));
    ndk::AAUDIO_CALLBACK_RESULT_CONTINUE as ndk::aaudio_data_callback_result_t
}

/// One AAudio output stream, closed when dropped.
pub struct Output(*mut ndk::AAudioStream);

impl Output {
    /// How often the device ran out of sound to play.
    pub fn xruns(&self) -> i32 {
        unsafe { ndk::AAudioStream_getXRunCount(self.0) }
    }

    /// Stop playing, while nothing is to be heard: its callback is not called meanwhile.
    pub fn pause(&self) -> bool {
        unsafe { ndk::AAudioStream_requestStop(self.0) == ndk::AAUDIO_OK as i32 }
    }

    /// Play again.
    pub fn resume(&self) -> bool {
        unsafe { ndk::AAudioStream_requestStart(self.0) == ndk::AAUDIO_OK as i32 }
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        unsafe { ndk::AAudioStream_close(self.0) };
    }
}

pub fn open_output(rate: u32, device: i32) -> Option<Output> {
    unsafe {
        let mut builder = std::ptr::null_mut();
        if ndk::AAudio_createStreamBuilder(&mut builder) != ndk::AAUDIO_OK as i32 {
            return None;
        }
        ndk::AAudioStreamBuilder_setFormat(builder, ndk::AAUDIO_FORMAT_PCM_FLOAT as i32);
        ndk::AAudioStreamBuilder_setChannelCount(builder, 2);
        ndk::AAudioStreamBuilder_setSampleRate(builder, rate as i32);
        ndk::AAudioStreamBuilder_setDeviceId(builder, device);
        ndk::AAudioStreamBuilder_setPerformanceMode(builder, ndk::AAUDIO_PERFORMANCE_MODE_LOW_LATENCY as i32);
        ndk::AAudioStreamBuilder_setDataCallback(builder, Some(play), std::ptr::null_mut());
        ndk::AAudioStreamBuilder_setErrorCallback(builder, Some(lost), std::ptr::null_mut());
        let mut stream = std::ptr::null_mut();
        let opened = ndk::AAudioStreamBuilder_openStream(builder, &mut stream);
        ndk::AAudioStreamBuilder_delete(builder);
        if opened != ndk::AAUDIO_OK as i32 || stream.is_null() {
            log::warn!("spatial audio: could not open an output ({opened})");
            return None;
        }
        let output = Output(stream);
        // Four bursts queued at the device rather than the fewest it will run on: a few more
        // milliseconds of delay, and a callback that is late once in a while is not heard.
        let burst = ndk::AAudioStream_getFramesPerBurst(stream);
        let buffer = ndk::AAudioStream_setBufferSizeInFrames(stream, burst * 4);
        if ndk::AAudioStream_requestStart(stream) != ndk::AAUDIO_OK as i32 {
            log::warn!("spatial audio: the output would not start");
            return None;
        }
        log::info!(
            "spatial audio: playing at {} Hz ({burst}-frame bursts, {buffer} buffered) to {}",
            ndk::AAudioStream_getSampleRate(stream),
            if device == 0 { "the default output".to_string() } else { format!("device {device}") }
        );
        Some(output)
    }
}

// --- the microphone ---

/// The microphone, being recorded: 16-bit samples handed to a sink as they arrive, on AAudio's
/// own thread. Stops when dropped. What `server.rs` has PipeWire do on the Deck.
pub struct Capture {
    stream: *mut ndk::AAudioStream,
    _sink: Box<Sink>,
    /// Its audio session, by which Android names this recording among all that are going.
    session: i32,
}

/// The sessions of the room's own recordings now: what Android lists as recording that is
/// not another application's (`MicUse.java`).
static OUR_SESSIONS: std::sync::Mutex<Vec<i32>> = std::sync::Mutex::new(Vec::new());

/// Whether a recording with this audio session is the room's own.
pub fn records_as(session: i32) -> bool {
    OUR_SESSIONS.lock().unwrap().contains(&session)
}

unsafe impl Send for Capture {}

unsafe extern "C" fn captured(
    _stream: *mut ndk::AAudioStream,
    user: *mut c_void,
    data: *mut c_void,
    frames: i32,
) -> ndk::aaudio_data_callback_result_t {
    let sink = &mut *(user as *mut Sink);
    let channels = CAPTURE_CHANNELS.load(Ordering::Relaxed).max(1) as usize;
    let samples = std::slice::from_raw_parts(data as *const i16, frames.max(0) as usize * channels);
    sink(samples);
    ndk::AAUDIO_CALLBACK_RESULT_CONTINUE as ndk::aaudio_data_callback_result_t
}

static CAPTURE_CHANNELS: AtomicU32 = AtomicU32::new(1);

impl Capture {
    /// Record `channels` at `rate`, as a voice: Android's echo cancelling and noise
    /// suppression on, since it is a voice going to someone else.
    pub fn open(rate: u32, channels: u16, sink: Sink) -> Result<Capture, String> {
        Capture::open_as(rate, channels, sink, true)
    }

    /// As [`Capture::open`], for what only listens beside the buddy's applications -- the room's
    /// assistant: **it gives the microphone way** to another application's recording. A
    /// recording made as a voice is private to Android (`VOICE_COMMUNICATION`), and while one is,
    /// another application's is given silence: with the assistant listening all day, a call
    /// begun on the phone was silence to the people in it, and silenced, it was not counted as
    /// using the microphone, so the assistant heard the call (the review of 2026-12-22). Not
    /// private, the call has it, and the assistant is given silence -- and is told it is in use
    /// (`MicUse.java`).
    pub fn open_beside(rate: u32, channels: u16, sink: Sink) -> Result<Capture, String> {
        Capture::open_as(rate, channels, sink, false)
    }

    fn open_as(rate: u32, channels: u16, sink: Sink, private: bool) -> Result<Capture, String> {
        let mut sink: Box<Sink> = Box::new(sink);
        CAPTURE_CHANNELS.store(channels as u32, Ordering::Relaxed);
        unsafe {
            let mut builder = std::ptr::null_mut();
            if ndk::AAudio_createStreamBuilder(&mut builder) != ndk::AAUDIO_OK as i32 {
                return Err("no AAudio".into());
            }
            ndk::AAudioStreamBuilder_setDirection(builder, ndk::AAUDIO_DIRECTION_INPUT as i32);
            ndk::AAudioStreamBuilder_setFormat(builder, ndk::AAUDIO_FORMAT_PCM_I16 as i32);
            ndk::AAudioStreamBuilder_setChannelCount(builder, channels as i32);
            ndk::AAudioStreamBuilder_setSampleRate(builder, rate as i32);
            ndk::AAudioStreamBuilder_setDeviceId(builder, super::INPUT_DEVICE.load(Ordering::SeqCst));
            ndk::AAudioStreamBuilder_setInputPreset(builder, ndk::AAUDIO_INPUT_PRESET_VOICE_COMMUNICATION as i32);
            ndk::AAudioStreamBuilder_setPerformanceMode(builder, ndk::AAUDIO_PERFORMANCE_MODE_LOW_LATENCY as i32);
            // A session of its own, so that it can be told from another application's
            // recording. (It may cost the fastest path, which a voice at 16 kHz does not need.)
            ndk::AAudioStreamBuilder_setSessionId(builder, ndk::AAUDIO_SESSION_ID_ALLOCATE as i32);
            if !private {
                ndk::AAudioStreamBuilder_setPrivacySensitive(builder, false);
            }
            let user = &mut *sink as *mut Sink as *mut c_void;
            ndk::AAudioStreamBuilder_setDataCallback(builder, Some(captured), user);
            let mut stream = std::ptr::null_mut();
            let opened = ndk::AAudioStreamBuilder_openStream(builder, &mut stream);
            ndk::AAudioStreamBuilder_delete(builder);
            if opened != ndk::AAUDIO_OK as i32 || stream.is_null() {
                return Err(format!("the microphone would not open ({opened}); has the app been allowed to record?"));
            }
            // Known before it starts: Android tells of the recording once it has.
            let session = ndk::AAudioStream_getSessionId(stream);
            OUR_SESSIONS.lock().unwrap().push(session);
            if ndk::AAudioStream_requestStart(stream) != ndk::AAUDIO_OK as i32 {
                OUR_SESSIONS.lock().unwrap().retain(|s| *s != session);
                ndk::AAudioStream_close(stream);
                return Err("the microphone would not start".into());
            }
            Ok(Capture { stream, _sink: sink, session })
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        unsafe { ndk::AAudioStream_close(self.stream) };
        let mut ours = OUR_SESSIONS.lock().unwrap();
        if let Some(at) = ours.iter().position(|s| *s == self.session) {
            ours.remove(at);
        }
    }
}
