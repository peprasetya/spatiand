//! The outputs and inputs of this computer, how loud its sound is, and which of them are the ones it is given to: told as
//! any of it changes, and set.
//!
//! On Linux alone, and by the session manager's own way: which output is the default one is asked of it
//! (`default.configured.audio.sink`, as the desktop's settings do), and it is what moves what plays there. How loud an
//! output is belongs to the way out of its sound card, where it has one, as in every mixer.
//!
//! One connection for the room, which tells of the graph; until 2026-12-24 a `wpctl` was run for each question, and a
//! `pw-mon` watched.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use spatiand_pipewire::{Client, Graph, Hands, Node, Options};

/// Somewhere sound can come from or go to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    /// PipeWire's number for it, until it is unplugged.
    pub id: u32,
    /// What it is called for people to read, as its driver has it.
    pub name: String,
    pub is_default: bool,
}

/// All of it, at one moment. Nothing where there is no PipeWire.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Now {
    pub outputs: Vec<Device>,
    pub inputs: Vec<Device>,
    /// How loud the default output is, as a mixer shows it, and whether it is muted.
    pub volume: Option<(f32, bool)>,
    /// How many channels the default input has, if that is known.
    pub input_channels: Option<usize>,
}

/// What is asked for.
enum Ask {
    Volume(f32),
    Muted(bool),
    Choose(u32),
}

/// For so long at the most what was set is what is read, until the graph says so too: it may still be telling of the
/// change before, and a key that is held goes a step on from here. Shorter than what the room waits before it reads
/// again (`volume_keys::OWN_ECHO`).
const SET: Duration = Duration::from_millis(250);

/// What was set last, and when.
#[derive(Default)]
struct Set {
    volume: Option<(f32, Instant)>,
    muted: Option<(bool, Instant)>,
    /// Which output and which input was chosen: the session manager has to say so, and until then the graph has the old.
    chosen: Vec<(u32, Instant)>,
}

impl Set {
    fn chosen(&self) -> impl Iterator<Item = u32> + '_ {
        self.chosen.iter().filter(|(_, at)| at.elapsed() < SET).map(|(id, _)| *id)
    }
}

/// As the graph has it.
#[derive(Clone, Default)]
struct Told {
    now: Now,
    /// How loud each output is, for one that is about to be the default.
    levels: HashMap<u32, (f32, bool)>,
}

#[derive(Default)]
struct Shared {
    now: Mutex<Option<Told>>,
    set: Mutex<Set>,
    /// Rung with the first of it.
    met: Condvar,
    asks: Mutex<Vec<Ask>>,
    told: Mutex<Vec<Box<dyn Fn() + Send>>>,
}

/// The watch on them.
pub struct Devices {
    shared: Arc<Shared>,
    client: Client,
    /// Until when the first of it is waited for by whoever asks: where there is a PipeWire it is there in some 10 ms.
    met_by: Instant,
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(|e| e.into_inner())
}

/// The room's own, for as long as it runs; none where a thread cannot be made.
pub fn devices() -> Option<&'static Devices> {
    static ONE: OnceLock<Option<Devices>> = OnceLock::new();
    ONE.get_or_init(|| Devices::over(Options::default()).map_err(|e| log::warn!("sound devices: not watched ({e})")).ok()).as_ref()
}

/// Whether there is a PipeWire's library here to watch them with.
pub fn usable() -> bool {
    spatiand_pipewire::usable().is_ok()
}

impl Devices {
    pub fn over(options: Options) -> std::io::Result<Devices> {
        let shared = Arc::<Shared>::default();
        let tells = shared.clone();
        let client = Client::watching(Options { devices: true, ..options }, move |graph, hands| tells.hear(graph, hands))?;
        Ok(Devices { shared, client, met_by: Instant::now() + Duration::from_millis(500) })
    }

    /// Have this called, on a thread of the watch's own, whenever any of it has changed.
    pub fn on_change(&self, told: impl Fn() + Send + 'static) {
        lock(&self.shared.told).push(Box::new(told));
    }

    pub fn now(&self) -> Now {
        let wait = self.met_by.saturating_duration_since(Instant::now());
        drop(self.shared.met.wait_timeout_while(lock(&self.shared.now), wait, |now| now.is_none()));
        self.shared.read()
    }

    /// Have the default output so loud. What is read from now on says so.
    pub fn set_volume(&self, volume: f32) {
        lock(&self.shared.set).volume = Some((volume, Instant::now()));
        self.ask(Ask::Volume(volume));
    }

    pub fn set_muted(&self, muted: bool) {
        lock(&self.shared.set).muted = Some((muted, Instant::now()));
        self.ask(Ask::Muted(muted));
    }

    /// Have this output or input be the default one, to which what plays there already is moved.
    pub fn choose(&self, id: u32) {
        let mut set = lock(&self.shared.set);
        // Which has a volume of its own.
        (set.volume, set.muted) = Default::default();
        set.chosen.retain(|(_, at)| at.elapsed() < SET);
        set.chosen.push((id, Instant::now()));
        drop(set);
        self.ask(Ask::Choose(id));
    }

    fn ask(&self, ask: Ask) {
        lock(&self.shared.asks).push(ask);
        self.client.look_again();
    }
}

impl Shared {
    fn read(&self) -> Now {
        let Told { mut now, levels } = lock(&self.now).clone().unwrap_or_default();
        let set = lock(&self.set);
        for id in set.chosen() {
            for list in [&mut now.outputs, &mut now.inputs] {
                if list.iter().any(|device| device.id == id) {
                    list.iter_mut().for_each(|device| device.is_default = device.id == id);
                }
            }
            if now.outputs.iter().any(|device| device.id == id) {
                now.volume = levels.get(&id).copied();
            }
        }
        if let Some((volume, muted)) = &mut now.volume {
            *volume = set.volume.filter(|(_, at)| at.elapsed() < SET).map_or(*volume, |(set, _)| set);
            *muted = set.muted.filter(|(_, at)| at.elapsed() < SET).map_or(*muted, |(set, _)| set);
        }
        now
    }

    fn hear(&self, graph: Option<&Graph>, hands: &mut Hands) {
        for ask in std::mem::take(&mut *lock(&self.asks)) {
            // The one that was chosen a moment ago, if that is not the default yet.
            let output = |graph: &Graph| {
                let is_output = |id: &u32| graph.nodes.get(id).is_some_and(|node| node.class() == "Audio/Sink");
                let chosen = lock(&self.set).chosen().filter(is_output).last();
                chosen.or_else(|| graph.device(&graph.default_output).map(|(id, _)| id))
            };
            let done = graph.is_some_and(|graph| match ask {
                Ask::Volume(volume) => output(graph).is_some_and(|id| hands.set_volume(id, volume)),
                Ask::Muted(muted) => output(graph).is_some_and(|id| hands.set_muted(id, muted)),
                Ask::Choose(id) => graph.nodes.get(&id).is_some_and(|node| hands.choose(recordable(graph, node))),
            });
            if !done {
                match ask {
                    Ask::Choose(id) => log::warn!("sound: {id} cannot be chosen: it has gone, or there is no session manager"),
                    _ => log::warn!("sound: the volume cannot be set: there is no output that has one"),
                }
            }
        }
        let now = graph.map_or(Now::default(), Now::of);
        let nodes = graph.into_iter().flat_map(|graph| &graph.nodes);
        let levels = nodes.filter(|(_, node)| node.class() == "Audio/Sink").filter_map(|(id, node)| Some((*id, (node.volume?, node.muted)))).collect();
        let mut is = lock(&self.now);
        if let Some(told) = is.as_mut().filter(|told| told.now == now) {
            told.levels = levels;
            return;
        }
        let mut set = lock(&self.set);
        set.chosen.retain(|(id, _)| !now.outputs.iter().chain(&now.inputs).any(|device| device.id == *id && device.is_default));
        if let (Some((volume, muted)), true) = (now.volume, set.chosen.is_empty()) {
            // From here on it is the graph's word again, whoever changes it.
            set.volume = set.volume.filter(|(set, _)| (set - volume).abs() > 1e-3);
            set.muted = set.muted.filter(|(set, _)| *set != muted);
        }
        drop(set);
        *is = Some(Told { now, levels });
        drop(is);
        self.met.notify_all();
        lock(&self.told).iter().for_each(|told| told());
    }
}

impl Now {
    fn of(graph: &Graph) -> Now {
        // The input that the default one is a copy of; see `recordable`.
        let input = graph.default_input.strip_prefix(LOOPBACK).filter(|name| graph.device(name).is_some()).unwrap_or(&graph.default_input);
        let list = |of: &str, default: &str| {
            let listed = |node: &&Node| node.is_device() && node.class().starts_with(of) && !is_plumbing(node);
            let nodes = graph.nodes.iter().filter(|(_, node)| listed(node));
            nodes.map(|(id, node)| Device { id: *id, name: called(node).into(), is_default: node.name() == default }).collect()
        };
        let output = graph.device(&graph.default_output).map(|(_, node)| node);
        Now {
            outputs: list("Audio/Sink", &graph.default_output),
            inputs: list("Audio/Source", input),
            volume: output.and_then(|node| Some((node.volume?, node.muted))),
            input_channels: graph.device(input).map(|(_, node)| node.channels).filter(|channels| *channels > 0),
        }
    }
}

fn called(node: &Node) -> &str {
    ["node.description", "node.nick"].iter().map(|key| node.says(key).trim()).find(|name| !name.is_empty()).unwrap_or(node.name())
}

/// What nobody would choose: one end of a filter, which is one of a group, and the sinks that the room makes for its
/// windows.
fn is_plumbing(node: &Node) -> bool {
    !node.says("node.link-group").is_empty() || called(node) == crate::server::SINK_DESCRIPTION
}

/// What a sound server calls its loopback copy of a capture device.
const LOOPBACK: &str = "alsa_loopback_device.";

/// The node that can actually be recorded from, which is not always the one chosen.
///
/// **On the Deck the real capture nodes deliver nothing.** Both microphones appear twice: once as the ALSA device,
/// `alsa_input.usb-…Air…mono-fallback`, and once as a loopback copy of it, a filter. Recording from the ALSA node yields a
/// header and not one frame of sound, every time, from either microphone:
///
/// ```text
///        0 bytes  <- alsa_input.usb-Vendor_Air_…mono-fallback
///   563200 bytes  <- alsa_loopback_device.alsa_input.usb-Vendor_Air_…mono-fallback
///        0 bytes  <- alsa_input.pci-…HiFi__Internal_Mic__source
///   563200 bytes  <- alsa_loopback_device.alsa_input.pci-…HiFi__Internal_Mic__source
/// ```
///
/// Neither is muted and both sit in the same state; the copy is simply what this system intends clients to use, which is
/// why the sound server's own default pointed at one before anybody touched it. The list has the ALSA nodes because those
/// are what carries a readable name -- "Air Mono" rather than a bus path -- so choosing "Glasses Microphone" used to set the
/// default to a device that cannot be recorded from, and every microphone on the machine went quiet.
///
/// On a machine with no such copy nothing matches and the chosen device is used unchanged. A sink has none either.
fn recordable<'a>(graph: &'a Graph, node: &'a Node) -> &'a Node {
    let twin = graph.device(&format!("{LOOPBACK}{}", node.name()));
    twin.map_or(node, |(_, twin)| {
        log::info!("audio: recording from {} rather than the device itself", twin.name());
        twin
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use spatiand_pipewire::made_up::{PipeWire, LONG};
    use spatiand_pipewire::{position, Wish};

    fn node(says: &[(&str, &str)]) -> Node {
        Node { properties: says.iter().map(|(key, value)| (key.to_string(), value.to_string())).collect(), ..Node::default() }
    }

    /// A key is held, and the graph tells of its first step only after the second was set.
    #[test]
    fn a_late_word_of_the_change_before_does_not_take_back_what_was_set() {
        let shared = Shared::default();
        let says = |volume: f32, muted: bool| *lock(&shared.now) = Some(Told { now: Now { volume: Some((volume, muted)), ..Now::default() }, ..Told::default() });
        says(0.5, false);
        *lock(&shared.set) = Set { volume: Some((0.6, Instant::now())), muted: Some((true, Instant::now())), ..Set::default() };
        says(0.55, false);
        assert_eq!(shared.read().volume, Some((0.6, true)));
        // And what somebody else has set meanwhile is read once that has passed.
        std::thread::sleep(SET);
        assert_eq!(shared.read().volume, Some((0.55, false)));
        // Nothing has a volume where there is no output.
        *lock(&shared.set) = Set { volume: Some((0.6, Instant::now())), ..Set::default() };
        *lock(&shared.now) = Some(Told::default());
        assert_eq!(shared.read().volume, None);
    }

    /// With a session manager, which has to be asked, and answers: the old one is never read again meanwhile, and what is
    /// set at once after is the chosen one's.
    #[test]
    fn an_output_that_was_chosen_is_the_default_from_then_on_with_its_own_volume() {
        let Some(made) = PipeWire::managed() else { return };
        let client = spatiand_pipewire::Client::start(made.options()).expect("a thread");
        let glasses = [("media.class", "Audio/Sink"), ("node.name", "glasses")];
        let _glasses = client.records(&Wish { name: "glasses", properties: &glasses, rate: 48_000, positions: &[3, 4] }, |_: &[f32]| {}, |_| {});
        let devices = Devices::over(made.options()).expect("a thread");
        let until = |what: &str, is: &dyn Fn(&Now) -> bool| {
            let end = Instant::now() + LONG;
            while !is(&devices.now()) {
                assert!(Instant::now() < end, "never: {what}: {:?}", devices.now());
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let id = |now: &Now, name: &str| now.outputs.iter().find(|device| device.name == name).map(|device| device.id);
        let default = |now: &Now| now.outputs.iter().find(|device| device.is_default).map(|device| device.name.clone());
        until("both are there, and one of them is the default", &|now| {
            let levels = lock(&devices.shared.now).as_ref().map_or(0, |told| told.levels.len());
            now.outputs.len() == 2 && default(now).is_some() && levels == 2
        });
        for (round, name) in ["glasses", "speaker", "glasses"].into_iter().enumerate() {
            devices.choose(id(&devices.now(), name).unwrap());
            let volume = 0.3 + round as f32 / 10.0;
            devices.set_volume(volume);
            let chosen = Instant::now();
            while chosen.elapsed() < Duration::from_millis(600) {
                let now = devices.now();
                assert_eq!(default(&now).as_deref(), Some(name), "after {:?}", chosen.elapsed());
                assert!(now.volume.is_some_and(|(is, _)| (is - volume).abs() < 1e-3), "{name} after {:?}: {:?}, not {volume}", chosen.elapsed(), now.volume);
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        // The other one was left as it was.
        devices.choose(id(&devices.now(), "speaker").unwrap());
        assert!(devices.now().volume.is_some_and(|(is, _)| (is - 0.4).abs() < 1e-3), "{:?}", devices.now());
    }

    /// As on the Deck: each microphone has a copy of it, which is what is recorded from and not what is shown.
    #[test]
    fn the_copy_of_a_microphone_is_chosen_and_the_microphone_shown() {
        let sink = ("media.class", "Audio/Sink");
        let source = ("media.class", "Audio/Source");
        let mut graph = Graph::default();
        graph.nodes = [
            node(&[sink, ("node.name", "alsa_output.air"), ("node.description", "Air Analog Stereo")]),
            node(&[sink, ("node.name", "spatiand.window.7"), ("node.description", crate::server::SINK_DESCRIPTION)]),
            node(&[source, ("node.name", "alsa_input.air"), ("node.description", "Air Mono")]),
            node(&[source, ("node.name", "alsa_loopback_device.alsa_input.air"), ("node.description", "Air Mono"), ("node.link-group", "loopback-7")]),
            node(&[source, ("node.name", "alsa_input.internal"), ("node.nick", "Internal Mic")]),
            node(&[("media.class", "Stream/Output/Audio"), ("node.name", "a song")]),
        ]
        .into_iter()
        .zip(40..)
        .map(|(node, id)| (id, node))
        .collect();
        graph.nodes.get_mut(&40).unwrap().volume = Some(0.4);
        graph.nodes.get_mut(&42).unwrap().channels = 1;
        graph.default_output = "alsa_output.air".into();
        graph.default_input = "alsa_loopback_device.alsa_input.air".into();
        let device = |id, name: &str, is_default| Device { id, name: name.into(), is_default };
        let now = Now::of(&graph);
        assert_eq!(now.outputs, [device(40, "Air Analog Stereo", true)]);
        assert_eq!(now.inputs, [device(42, "Air Mono", true), device(44, "Internal Mic", false)]);
        assert_eq!((now.volume, now.input_channels), (Some((0.4, false)), Some(1)));
        assert_eq!(recordable(&graph, &graph.nodes[&42]).name(), "alsa_loopback_device.alsa_input.air");
        assert_eq!(recordable(&graph, &graph.nodes[&44]).name(), "alsa_input.internal");
    }

    /// Set and read at once, told when another program changes it, and gone and back with PipeWire.
    #[test]
    fn the_volume_and_the_outputs_are_told_as_they_change() {
        let Some(mut made) = PipeWire::made_up() else { return };
        let devices = Devices::over(made.options()).expect("a thread");
        let (says, told) = std::sync::mpsc::channel();
        devices.on_change(move || _ = says.send(()));
        assert_eq!(devices.now().outputs.len(), 1, "it is waited for");
        let until = |what: &str, is: &dyn Fn(&Now) -> bool| {
            let end = Instant::now() + LONG;
            while !is(&devices.now()) {
                assert!(told.recv_timeout(end.saturating_duration_since(Instant::now())).is_ok(), "never told: {what}: {:?}", devices.now());
            }
        };
        let run = |made: &PipeWire, program: &str, says: &[&str]| assert!(made.run(program).args(says).status().unwrap().success());
        let default = ["0", "default.audio.sink", "{ \"name\": \"speaker\" }", "Spa:String:JSON"];
        run(&made, "pw-metadata", &default);
        until("the default output", &|now| now.volume == Some((1.0, false)) && now.outputs[0].is_default);
        // Three steps, each from where the one before has got to, as with a key that is held.
        for step in [0.9, 0.8, 0.7] {
            let (volume, _) = devices.now().volume.unwrap();
            assert!((volume - step - 0.1).abs() < 1e-3, "{volume}");
            devices.set_volume(volume - 0.1);
            std::thread::sleep(Duration::from_millis((step * 10.0) as u64 % 3));
        }
        devices.set_muted(true);
        assert!(devices.now().volume.is_some_and(|(_, muted)| muted));
        let end = Instant::now() + LONG;
        loop {
            let said = made.run("wpctl").args(["get-volume", "@DEFAULT_AUDIO_SINK@"]).stdout(std::process::Stdio::piped()).output();
            // It asks the session manager's own objects, which are not here: only looked at where it answers.
            let Ok(said) = said else { break };
            let said = String::from_utf8_lossy(&said.stdout).into_owned();
            if said.is_empty() || said.contains("0.70 [MUTED]") {
                println!("wpctl says {said:?}");
                break;
            }
            assert!(Instant::now() < end, "{said}");
        }
        let id = devices.now().outputs[0].id.to_string();
        run(&made, "pw-cli", &["set-param", &id, "Props", "{ mute: false, channelVolumes: [ 0.027, 0.027 ] }"]);
        until("that another set it", &|now| now.volume.is_some_and(|(volume, muted)| (volume - 0.3).abs() < 1e-3 && !muted));
        // One is plugged in, chosen, and unplugged.
        let client = Client::start(made.options()).expect("a thread");
        let glasses = [("media.class", "Audio/Sink"), ("node.name", "glasses"), ("node.description", "Air Analog Stereo")];
        let wish = Wish { name: "glasses", properties: &glasses, rate: 48_000, positions: &[position::MONO] };
        let plugged = client.records(&wish, |_: &[f32]| {}, |_| {});
        until("one that was plugged in", &|now| now.outputs.len() == 2);
        let id = devices.now().outputs.iter().find(|device| device.name == "Air Analog Stereo").unwrap().id;
        devices.choose(id);
        let end = Instant::now() + LONG;
        loop {
            let said = made.run("pw-metadata").arg("0").stdout(std::process::Stdio::piped()).output().unwrap();
            if String::from_utf8_lossy(&said.stdout).contains("default.configured.audio.sink' value:'{ \"name\": \"glasses\" }'") {
                break;
            }
            assert!(Instant::now() < end, "it is not chosen");
        }
        drop(plugged);
        until("that it was unplugged", &|now| now.outputs.len() == 1);
        made.stop();
        until("that there is nothing", &|now| *now == Now::default());
        made.start();
        until("that it is back", &|now| now.outputs.len() == 1);
    }
}
