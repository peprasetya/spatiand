//! Each application's sound, caught on its own and sent to the session.
//!
//! An application launched here is given a sink of its own — `spatiand-host.<app>` — and told
//! to play into it, through the environment, the same way Spatiand routes a local app to its
//! window: `PULSE_SINK` for the many apps that speak PulseAudio (Chrome, Firefox, most games),
//! `PIPEWIRE_PROPS` for native PipeWire ones. Children inherit both, which is what catches a
//! browser's separate audio process.
//!
//! **The sink is a stream of the host's own** ([`spatiand_pipewire`]) that records, and says of itself that
//! it is an `Audio/Sink`: applications can pick it, and whatever they play into it is handed to the host. So
//! there is nothing to install on any desktop that runs PipeWire. It lasts as long as the host does, is there again
//! whenever PipeWire is, and goes when the host goes, however that is — a sink left behind by a crash would
//! be a device in the desktop's sound menu that plays into nothing. While nobody plays into it, it is not
//! handed anything and costs nothing. Until 2026-12-24 it was a `pw-record` for each application, read
//! through a pipe.
//!
//! Silence that lasts is dropped here, so an app that is not playing costs nothing on the link; the pauses
//! within a sound are sent with it ([`Silences`]).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use spatiand_audio::cushion::Silences;
use spatiand_pipewire::{position, Client, Pieces, State, Wish};
use spatiand_stream::audio::{channels_for, positions, RATE};
use spatiand_stream::App;
use tokio::sync::mpsc::UnboundedSender;

use crate::net::ToSession;
use crate::portal::log_sparingly;

/// How long after it was asked for a sink is in the audio graph for the application that is to play into it. One that
/// looks for it sooner plays on this computer.
const UNTIL_THERE: Duration = Duration::from_millis(200);

/// Ten milliseconds of sound: what is sent at a time.
const PIECE: usize = RATE as usize / 100;

pub struct Sounds {
    out: UnboundedSender<ToSession>,
    attached: Arc<AtomicBool>,
    /// None where there is no graph, which has been said ([`crate::route`]).
    client: Option<Arc<Client>>,
    /// By catalogue id: with how many channels each was made.
    sinks: HashMap<String, (u16, Pieces)>,
}

impl Sounds {
    pub fn new(out: UnboundedSender<ToSession>, client: Option<Arc<Client>>) -> Sounds {
        Sounds { out, attached: Arc::default(), client, sinks: HashMap::new() }
    }

    /// A session came or went. Sound is only sent while one is here.
    pub fn set_attached(&self, attached: bool) {
        self.attached.store(attached, Ordering::Relaxed);
    }

    /// Make sure `app` has a sink. Where that has only just been made: when the application is to be
    /// started, so that the sink is there for it. Nobody waits for that here: this is the main loop.
    pub fn prepare(&mut self, app: &App) -> Option<Instant> {
        // Where PipeWire is not installed the application is started at once, and plays wherever it would have.
        // As wide as the catalogue entry says, and stereo when it says nothing: an application
        // that mixes for however many speakers it is told about is given the speakers it was
        // asked to be, and the session places them. See `spatiand_stream::audio::channels_for`.
        let channels = channels_for(app.audio);
        // One that has another width than the entry says by now is made again: nothing plays into it, as this is for an
        // application that is to be started.
        if self.sinks.get(&app.id).is_some_and(|(wide, _)| *wide == channels) || spatiand_pipewire::usable().is_err() {
            return None;
        }
        let client = self.client.clone()?;
        // First: the two have one name.
        self.sinks.remove(&app.id);
        match self.open(&client, app, channels) {
            Ok(sink) => {
                self.sinks.insert(app.id.clone(), (channels, sink));
                Some(Instant::now() + UNTIL_THERE)
            }
            Err(e) => {
                log::warn!("sound: no thread for {}'s ({e}); it will play on this computer instead of in the headset", app.id);
                None
            }
        }
    }

    /// What to put in the environment of the application with this id so it plays into its sink. Empty
    /// when there is no way to catch its sound; it then plays wherever it would have.
    pub fn environment(&self, app: &str) -> Vec<(String, String)> {
        if !self.sinks.contains_key(app) {
            return Vec::new();
        }
        let node = sink_name(app);
        vec![
            ("PULSE_SINK".into(), node.clone()),
            (
                "PIPEWIRE_PROPS".into(),
                format!("{{ target.object = \"{node}\" }}"),
            ),
        ]
    }

    /// Which sink each application has, by catalogue id. What [`crate::route`] aims at.
    pub fn sinks(&self) -> HashMap<String, String> {
        self.sinks.keys().map(|app| (app.clone(), sink_name(app))).collect()
    }

    fn open(&self, client: &Client, app: &App, channels: u16) -> std::io::Result<Pieces> {
        let node = sink_name(&app.id);
        let positions: Vec<u32> = positions(channels).split(' ').filter_map(position::named).collect();
        let properties = [
            ("media.class", "Audio/Sink"),
            ("node.name", &node),
            ("node.description", &format!("{} (Spatiand)", app.name)),
            ("node.latency", "480/48000"),
        ];
        let (out, attached, id) = (self.out.clone(), self.attached.clone(), app.id.clone());
        let mut silences = Silences::new(RATE as usize);
        let takes = move |sound: &[i16]| {
            let before = silences.sends(PIECE, sound.iter().all(|sample| *sample == 0));
            if let (true, Some(before)) = (attached.load(Ordering::Relaxed), before) {
                let silence = std::iter::repeat_n(0, before * usize::from(channels) * 2);
                let pcm = silence.chain(sound.iter().flat_map(|sample| sample.to_le_bytes())).collect();
                // Nobody takes it any more as the host ends.
                let _ = out.send(ToSession::Audio { app: id.clone(), channels, pcm });
            }
        };
        let (id, name) = (app.id.clone(), node.clone());
        let told = move |now| match now {
            State::There => log_sparingly!(info, "sound: {id} plays into {name}, {channels} channel(s)"),
            State::Gone => log_sparingly!(info, "sound: {id}'s sink has gone with PipeWire"),
            State::Failed(why) => log::warn!("sound: {id} has no sink, and will play on this computer instead of in the headset: {why}"),
            State::Channels(_) => {}
        };
        client.records_in_pieces(&format!("sound-{}", app.id), &Wish { name: &node, properties: &properties, rate: RATE, positions: &positions }, PIECE, takes, told)
    }
}

/// The sink's name in the audio graph: **each application's its own**. Whatever is no letter, digit, `-` or `_` is a point
/// and its bytes, which nothing else is: "a b" and "a.b" were both `a_b`, and so had one sink, and what one played was
/// heard at the other's window. Nor is it ever the microphone's ([`crate::microphone::NODE`]).
pub fn sink_name(app: &str) -> String {
    let mut name = String::from("spatiand-host.");
    for c in app.chars() {
        if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
            name.push(c);
        } else {
            for byte in c.encode_utf8(&mut [0; 4]).bytes() {
                name.push_str(&format!(".{byte:02x}"));
            }
        }
    }
    if name == crate::microphone::NODE {
        name.push('.');
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;
    use spatiand_pipewire::made_up::{PipeWire, LONG};
    use tokio::sync::mpsc::UnboundedReceiver;

    /// What is sent of an application's sound, until there is so much of it; and that all of it is that one's.
    fn sent(session: &mut UnboundedReceiver<ToSession>, app: &str, wide: u16, samples: usize) -> Vec<i16> {
        let end = Instant::now() + LONG;
        let mut heard = Vec::new();
        while heard.len() < samples {
            assert!(Instant::now() < end, "{} samples of {app}'s are sent", heard.len());
            match session.try_recv() {
                Ok(ToSession::Audio { app: whose, channels, pcm }) => {
                    assert_eq!((whose.as_str(), channels, pcm.len()), (app, wide, PIECE * usize::from(wide) * 2));
                    heard.extend(pcm.chunks_exact(2).map(|two| i16::from_le_bytes([two[0], two[1]])));
                }
                Ok(_) => panic!("something else is sent"),
                Err(_) => std::thread::sleep(Duration::from_millis(2)),
            }
        }
        heard
    }

    /// Plays this in the only channel it has.
    fn plays(client: &Client, name: &str, level: f32) -> spatiand_pipewire::Stream {
        let properties = [("node.name", name), ("node.autoconnect", "false")];
        client.plays(&Wish { name, properties: &properties, rate: RATE, positions: &[position::MONO] }, move |out: &mut [f32]| out.fill(level), |_| {})
    }

    #[test]
    fn what_an_application_plays_is_sent_and_again_once_pipewire_is_back() {
        let Some(mut made) = PipeWire::made_up() else { return };
        let client = Arc::new(Client::start(made.options()).expect("a thread"));
        let (out, mut session) = tokio::sync::mpsc::unbounded_channel();
        let mut sounds = Sounds::new(out, Some(client.clone()));
        let film = App { audio: spatiand_stream::AudioMode::Surround51, ..App::new("film", "A \"film\"", "/bin/true") };
        assert!(sounds.environment("film").is_empty(), "it has no sink yet");
        let until = sounds.prepare(&film).expect("its sink has only just been made");
        assert!(until > Instant::now(), "the main loop has waited for the sink");
        assert_eq!(sounds.environment("film")[0], ("PULSE_SINK".into(), "spatiand-host.film".into()));
        assert_eq!(sounds.prepare(&film), None, "it has one");

        let _sound = plays(&client, "plays", 0.5);
        made.join("plays:output_MONO", "spatiand-host.film:playback_RL");
        // Nobody is there to hear it.
        std::thread::sleep(Duration::from_millis(200));
        assert!(session.try_recv().is_err());
        sounds.set_attached(true);
        let heard = sent(&mut session, "film", 6, 6 * RATE as usize / 5);
        // The fifth channel is the one behind on the left.
        let loud = |channel| heard.iter().skip(channel).step_by(6).filter(|sample| **sample == 16_384).count();
        assert_eq!([0, 1, 2, 3, 5].map(loud), [0; 5]);
        assert!(loud(4) * 6 >= heard.len() - 6 * PIECE, "{} of {}", loud(4) * 6, heard.len());

        // PipeWire is started again while the application runs on: it is heard in the headset again, not here.
        made.stop();
        std::thread::sleep(Duration::from_millis(100));
        while session.try_recv().is_ok() {}
        made.start();
        made.join("plays:output_MONO", "spatiand-host.film:playback_FL");
        sent(&mut session, "film", 6, 6 * RATE as usize / 5);
    }

    #[test]
    fn no_two_applications_have_one_sink() {
        let apps = ["a b", "a_b", "a.b", "a-b", "a.20b", "\u{65e5}\u{672c}", "\u{4e2d}\u{56fd}", "microphone", "microphone.", "film"];
        let names: std::collections::BTreeSet<String> = apps.iter().map(|app| sink_name(app)).chain([crate::microphone::NODE.to_string()]).collect();
        assert_eq!(names.len(), apps.len() + 1, "{names:?}");
        assert!(names.iter().all(|name| name.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))), "{names:?}");
        assert_eq!(sink_name("second-life_2"), "spatiand-host.second-life_2");
    }

    #[test]
    fn what_is_silent_is_not_sent() {
        let Some(made) = PipeWire::made_up() else { return };
        let client = Arc::new(Client::start(made.options()).expect("a thread"));
        let (out, mut session) = tokio::sync::mpsc::unbounded_channel();
        let mut sounds = Sounds::new(out, Some(client.clone()));
        sounds.set_attached(true);
        sounds.prepare(&App::new("quiet", "Quiet", "/bin/true"));
        let _sound = plays(&client, "says-nothing", 0.0);
        made.join("says-nothing:output_MONO", "spatiand-host.quiet:playback_FL");
        std::thread::sleep(Duration::from_millis(300));
        assert!(session.try_recv().is_err());
        // One sample of it is some.
        let _click = plays(&client, "says-something", 1.0 / 32768.0);
        made.join("says-something:output_MONO", "spatiand-host.quiet:playback_FR");
        sent(&mut session, "quiet", 2, 2 * PIECE);
    }

    #[test]
    fn a_pause_in_a_sound_is_sent_with_it() {
        let Some(made) = PipeWire::made_up() else { return };
        let client = Arc::new(Client::start(made.options()).expect("a thread"));
        let (out, mut session) = tokio::sync::mpsc::unbounded_channel();
        let mut sounds = Sounds::new(out, Some(client.clone()));
        sounds.set_attached(true);
        sounds.prepare(&App::new("beeps", "Beeps", "/bin/true"));
        // A tenth of a second of sound and as much of none, by turns.
        const TENTH: usize = RATE as usize / 10;
        let mut at = 0;
        let beeps = move |out: &mut [f32]| {
            for sample in out {
                *sample = if at / TENTH % 2 == 0 { 0.5 } else { 0.0 };
                at += 1;
            }
        };
        let _sound = client.plays(&Wish { name: "beeps", properties: &[("node.name", "beeps"), ("node.autoconnect", "false")], rate: RATE, positions: &[position::MONO] }, beeps, |_| {});
        made.join("beeps:output_MONO", "spatiand-host.beeps:playback_FL");
        let heard = sent(&mut session, "beeps", 2, 2 * RATE as usize);
        let left: Vec<bool> = heard.iter().step_by(2).map(|sample| *sample != 0).collect();
        // The first begins and the last ends somewhere within it.
        let lasts: Vec<usize> = left.chunk_by(|one, next| one == next).map(<[bool]>::len).collect();
        // (Where this computer is busy the graph may go round without one of the two, once: what was played in that round is lost to
        // whichever it was in. Before 2026-12-31 there was no pause at all.)
        let whole = lasts.iter().filter(|lasts| **lasts == TENTH).count();
        assert!((9..=12).contains(&lasts.len()) && whole >= 6, "{lasts:?}");
    }

    #[test]
    fn a_sink_is_as_wide_as_the_entry_says_when_its_application_is_started() {
        let Some(made) = PipeWire::made_up() else { return };
        let client = Arc::new(Client::start(made.options()).expect("a thread"));
        let (out, mut session) = tokio::sync::mpsc::unbounded_channel();
        let mut sounds = Sounds::new(out, Some(client.clone()));
        sounds.set_attached(true);
        let mut film = App::new("film", "A film", "/bin/true");
        assert!(sounds.prepare(&film).is_some());
        let _sound = plays(&client, "plays", 0.5);
        made.join("plays:output_MONO", "spatiand-host.film:playback_FL");
        sent(&mut session, "film", 2, 2 * PIECE);
        // It has ended, and its entry is another before it is started again.
        film.audio = spatiand_stream::AudioMode::Surround51;
        assert!(sounds.prepare(&film).is_some(), "its sink has only just been made");
        assert_eq!(sounds.prepare(&film), None, "it has one");
        made.join("plays:output_MONO", "spatiand-host.film:playback_RL");
        while session.try_recv().is_ok() {}
        sent(&mut session, "film", 6, 6 * PIECE);
    }

    #[test]
    fn where_there_is_no_graph_an_application_plays_where_it_would() {
        let (out, _session) = tokio::sync::mpsc::unbounded_channel();
        let mut sounds = Sounds::new(out, None);
        assert_eq!(sounds.prepare(&App::new("plays", "Plays", "/bin/true")), None);
        assert!(sounds.environment("plays").is_empty() && sounds.sinks().is_empty());
    }
}
