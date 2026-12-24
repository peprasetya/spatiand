//! The buddy's microphone, as a recording device on this computer.
//!
//! A remote application that wants to be spoken into — a viewer with voice chat, a call, a
//! game with a squad in it — needs a microphone, and the only one that is any use is the one
//! on the headset, in another building perhaps. So the session sends it, on a stream of its
//! own with the same header as sound coming the other way, and here it becomes a **source in
//! the audio graph**: a stream of the host's own ([`spatiand_pipewire`]) that says of itself that it
//! is an `Audio/Source`, which needs nothing installed. Until 2026-12-24 it was a `pw-cat`, fed
//! through a pipe.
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
//! see. So the source is opened at startup, and what records from it while the buddy's voice is not
//! arriving is given silence. While nobody does, it is not asked for anything and costs nothing. It
//! is there again whenever PipeWire is, by itself.
//!
//! **Silence in the graph is not an open microphone in somebody's room.** The two questions
//! are separate and stay separate: this device is always here, and the session is only asked
//! to *capture* while an application is actually recording — see [`crate::route`]. Nothing on
//! the headset is listening because a program on this machine is running.
//!
//! **Late sound is worse than missing sound.** A voice half a second behind a face is harder to talk
//! over than one with a gap in it, and nothing brings it back: who records takes one second of sound
//! a second, and no more. So there is never more than so much of it before the source, and what is
//! too old is left out; and it is kept a little ahead of the source, as far as the link brings it
//! late. That is the rule for every sound that crosses the link, [`spatiand_audio::cushion`].
//!
//! Applications are pointed at it the same way their sound is caught: by name in the
//! environment, and by moving the stream when an application picks its own device — see
//! [`crate::route`]. It goes when the host goes, however that is.

use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use spatiand_audio::cushion::{Cushion, Gaps, Held, VOICE_MS};
use spatiand_pipewire::{position, Client, State, Stream, Wish};
use spatiand_stream::audio::RATE;

/// What applications here record from.
pub const NODE: &str = "spatiand-host.microphone";

/// One channel, which is what the session sends: a voice is one thing.
const CHANNELS: u16 = 1;

/// The one microphone, made when the host starts and lasting as long as it does.
///
/// There is only ever one: one node name, one device in every application's list.
static MICROPHONE: OnceLock<Mutex<Microphone>> = OnceLock::new();

/// Where the host shows no applications there is no device, and nobody asks the session for a voice.
pub fn shared() -> &'static Mutex<Microphone> {
    MICROPHONE.get_or_init(|| Mutex::new(Microphone::new(None)))
}

/// Open the device, before any application looks for one. See the module notes.
pub fn start(client: Option<Arc<Client>>) {
    let _ = MICROPHONE.set(Mutex::new(Microphone::new(client)));
}

/// The buddy's microphone, as this machine sees it.
pub struct Microphone {
    client: Option<Arc<Client>>,
    device: Option<Device>,
    gaps: Gaps,
}

/// The device, for as long as this is held.
struct Device {
    /// What shape it was opened in, so a stream that arrives in another is answered with a
    /// new one.
    shape: (u32, u16),
    voice: Arc<Held>,
    _stream: Stream,
}

impl Microphone {
    /// Open the source at the shape the session sends.
    fn new(client: Option<Arc<Client>>) -> Microphone {
        let device = client.as_ref().and_then(|client| Device::open(client, RATE, CHANNELS));
        Microphone { client, device, gaps: Gaps::default() }
    }

    /// Play a piece of what the buddy said into the graph: 16-bit samples.
    pub fn feed(&mut self, pcm: &[u8], rate: u32, channels: u16) {
        if self.device.as_ref().is_some_and(|device| device.shape != (rate, channels)) {
            log::info!("microphone: the buddy's is {rate} Hz x {channels}; opening it again");
            self.device = None;
            self.device = self.client.as_ref().and_then(|client| Device::open(client, rate, channels));
        }
        let Some(device) = &self.device else { return };
        let voice: Vec<f32> = pcm.chunks_exact(2).map(|two| f32::from(i16::from_le_bytes([two[0], two[1]])) / 32768.0).collect();
        self.gaps.more_comes(&device.voice, Instant::now());
        device.voice.write(&voice, None);
    }

    /// The session has stopped sending. **The device stays**; it goes quiet, which is what a
    /// real microphone in a silent room does, and an application recording from it carries on
    /// without noticing that anything happened.
    ///
    /// What is left of the voice goes: whoever records next, for another application perhaps, would hear
    /// the end of this recording first.
    pub fn quiet(&mut self) {
        let Some(device) = &self.device else { return };
        device.voice.clear();
        if let Some((times, too_old)) = self.gaps.tell(Duration::ZERO, Instant::now()) {
            let late = too_old * 1000 / device.shape.0 as usize;
            log::info!("microphone: the voice was interrupted {times} time(s), and {late} ms of it came too late to be heard");
        }
    }
}

impl Device {
    fn open(client: &Client, rate: u32, channels: u16) -> Option<Device> {
        let positions: &[u32] = match channels {
            1 => &[position::MONO],
            2 => &[position::FRONT_LEFT, position::FRONT_RIGHT],
            _ => {
                log::warn!("microphone: a voice of {channels} channels cannot be played here");
                return None;
            }
        };
        let properties = [
            ("media.class", "Audio/Source"),
            ("node.name", NODE),
            ("node.description", "Headset Microphone (Spatiand)"),
            ("node.latency", "960/48000"),
        ];
        let second = rate as usize;
        let cushion = Cushion::of(VOICE_MS, second);
        let voice = Arc::new(Held::new(second / 4, channels.into(), 0));
        let (heard, plays) = (voice.clone(), voice.clone());
        let fill = move |out: &mut [f32]| {
            heard.read(cushion, out, None);
        };
        let told = move |now| match now {
            State::There => {
                plays.has_an_output();
                log::info!("microphone: applications here will see one recording device, {NODE}, quiet until the buddy speaks");
            }
            State::Gone => plays.has_no_output(),
            State::Failed(why) => {
                plays.has_no_output();
                log::warn!("microphone: nothing here can be spoken into: {why}");
            }
            State::Channels(_) => {}
        };
        let stream = client.plays(&Wish { name: NODE, properties: &properties, rate, positions }, fill, told);
        Some(Device { shape: (rate, channels), voice, _stream: stream })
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
    use spatiand_pipewire::made_up::{PipeWire, LONG};

    /// An application that records from the device: what it has heard since it was last asked.
    struct Records(Arc<Mutex<Vec<f32>>>, #[allow(dead_code)] Stream);

    impl Records {
        fn from_the_device(client: &Client, made: &PipeWire) -> Records {
            let heard: Arc<Mutex<Vec<f32>>> = Arc::default();
            let hears = heard.clone();
            let wish = Wish { name: "records", properties: &[("node.name", "records"), ("node.autoconnect", "false")], rate: RATE, positions: &[position::MONO] };
            let stream = client.records(&wish, move |sound: &[f32]| hears.lock().unwrap().extend(sound), |_| {});
            made.join(&format!("{NODE}:capture_MONO"), "records:input_MONO");
            Records(heard, stream)
        }

        fn heard(&self) -> Vec<f32> {
            std::mem::take(&mut *self.0.lock().unwrap())
        }

        /// What is heard, silence apart, until there is some and then for so long.
        fn voice(&self, then: Duration) -> Vec<f32> {
            let end = Instant::now() + LONG;
            let mut heard = Vec::new();
            while heard.iter().all(|sample| *sample == 0.0) {
                assert!(Instant::now() < end, "nothing is heard");
                std::thread::sleep(Duration::from_millis(5));
                heard.extend(self.heard());
            }
            std::thread::sleep(then);
            heard.extend(self.heard());
            heard.retain(|sample| *sample != 0.0);
            heard
        }
    }

    /// So many milliseconds of a voice whose every sample is this.
    fn voice(level: i16, ms: usize) -> Vec<u8> {
        level.to_le_bytes().repeat(RATE as usize * ms / 1000)
    }

    fn is(level: i16) -> f32 {
        f32::from(level) / 32768.0
    }

    #[test]
    fn what_the_buddy_says_is_heard_whole_and_nothing_of_it_in_the_next_recording() {
        let Some(mut made) = PipeWire::made_up() else { return };
        let client = Arc::new(Client::start(made.options()).expect("a thread"));
        let mut microphone = Microphone::new(Some(client.clone()));
        let records = Records::from_the_device(&client, &made);
        // The device is there, and silent.
        let end = Instant::now() + LONG;
        while records.heard().is_empty() {
            assert!(Instant::now() < end, "nothing is recorded");
            std::thread::sleep(Duration::from_millis(5));
        }
        microphone.feed(&voice(1000, 60), RATE, CHANNELS);
        assert_eq!(records.voice(Duration::from_millis(200)), vec![is(1000); 60 * 48]);
        // What is said as nobody records any more is not heard by whoever records next.
        drop(records);
        std::thread::sleep(Duration::from_millis(100));
        microphone.feed(&voice(2000, 100), RATE, CHANNELS);
        microphone.quiet();
        let records = Records::from_the_device(&client, &made);
        microphone.feed(&voice(3000, 60), RATE, CHANNELS);
        assert_eq!(records.voice(Duration::from_millis(200)), vec![is(3000); 60 * 48]);
        // PipeWire is started again, and the device is in it.
        drop(records);
        made.stop();
        (0..10).for_each(|_| microphone.feed(&voice(5000, 20), RATE, CHANNELS));
        made.start();
        let records = Records::from_the_device(&client, &made);
        records.heard();
        microphone.feed(&voice(4000, 60), RATE, CHANNELS);
        assert_eq!(records.voice(Duration::from_millis(200)), vec![is(4000); 60 * 48]);
    }

    #[test]
    fn a_voice_of_another_shape_has_a_device_of_that_shape() {
        // With no PipeWire there: nobody's own.
        let nowhere = std::env::temp_dir().join("no-pipewire").display().to_string();
        let client = Client::start(spatiand_pipewire::Options { properties: vec![("remote.name".into(), nowhere)], ..Default::default() }).expect("a thread");
        let mut microphone = Microphone::new(Some(Arc::new(client)));
        let shape = |microphone: &Microphone| microphone.device.as_ref().map(|device| device.shape);
        assert_eq!(shape(&microphone), Some((RATE, CHANNELS)));
        microphone.feed(&[0; 8], 16_000, 2);
        assert_eq!(shape(&microphone), Some((16_000, 2)));
        // Going quiet does not take it away: whoever looks for one after the buddy stopped speaking finds it.
        microphone.quiet();
        assert_eq!(shape(&microphone), Some((16_000, 2)));
    }

    #[test]
    fn a_host_that_shows_no_applications_takes_a_voice_and_plays_it_nowhere() {
        let mut microphone = Microphone::new(None);
        microphone.feed(&voice(1000, 20), RATE, CHANNELS);
        microphone.quiet();
        assert!(microphone.device.is_none());
    }
}
