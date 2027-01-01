//! Putting each application's sound where it belongs, whatever the application asked for.
//!
//! [`audio`](crate::audio) gives every application a sink of its own and names it in the
//! environment — `PULSE_SINK`, `PIPEWIRE_PROPS` — which is enough for the many programs that
//! open "the default output" and let the system decide what that is. It is not enough for the
//! ones that pick a device by name.
//!
//! Firestorm is one. FMOD enumerates the sound devices itself and opens the first, so with
//! `PULSE_SINK` set to its own sink it still played into the machine's line output:
//!
//! ```text
//! LLAudioEngine_FMODSTUDIO::init(): r_name="Ryzen HD Audio Controller Line Output"
//! ```
//!
//! Nothing in the environment can reach a program that does that. What can is the graph
//! itself: PipeWire will move a stream that is already playing, the same way a volume-control
//! panel does, and the session manager honours it. So this watches the graph, finds the
//! streams belonging to applications the host started, and moves any that ended up somewhere
//! else.
//!
//! **It hears of the graph as it changes**, by the host's own connection to PipeWire
//! ([`spatiand_pipewire`]), and is on no timer. Until 2026-12-24 it read all of it once a second, by
//! starting `pw-dump`, and moved a stream with `pw-metadata`: an application that began to record was
//! seen up to a second late, half of one as a rule, and the first word of a dictation is said in less.
//!
//! The value that a stream is moved by is the sink's `object.serial` — a node *name* is accepted
//! and quietly ignored by WirePlumber, which is an hour nobody else needs to spend.
//!
//! The same graph answers a second question: **is anything here recording?** An application
//! that opens a capture stream is asking for a microphone, and the only microphone worth
//! giving it is the one on the headset. That is reported back, and the session is asked for
//! the buddy's microphone only while it is true — see [`crate::microphone`].
//!
//! It is told on the connection's thread and talks in messages: whose a stream is takes a look at
//! the processes here, and the compositor waits for nobody.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use spatiand_pipewire::{Client, Graph, Node, Options};

use crate::whose::{line_of, who_says_to_be, whose, Keys, Started};

/// How long the session manager is given to join a stream to the device it was sent to, and one that
/// has just begun to the device it asks for: a stream is in the graph a moment before it is joined to
/// anything, and most ask for the right one ([`crate::audio`]). It takes a few milliseconds.
const SETTLES: Duration = Duration::from_secs(1);

/// How many times one stream is moved before giving up on it.
///
/// A move that does not take hold means the session manager disagrees, and repeating it for
/// ever would be a fight nobody wins and a line in the log every second.
const ATTEMPTS: u8 = 3;

/// What the compositor knows and the router needs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Wiring {
    /// Catalogue id → the sink node its sound belongs in.
    pub sinks: HashMap<String, String>,
    /// The node every application here should record from, once there is one.
    pub source: Option<String>,
    /// Which application each process that the host started is, and each launch.
    pub apps: Started,
    pub keys: Keys,
}

impl Wiring {
    /// Which application of this host's a stream is, by the process that it says it is of. That is looked for among the
    /// processes here, which may take a moment.
    fn whose(&self, graph: &Graph, stream: &Node) -> Option<String> {
        let pid = graph.process_of(stream)?;
        let is = |pid| whose(&line_of(pid), &self.apps, &self.keys);
        if let Some(app) = self.apps.above(pid).map(str::to_string).or_else(|| is(pid)) {
            return Some(app);
        }
        // Or one in a sandbox, by its number there. Two may have the same, and may both run the same program, one of them
        // for whoever sits at this computer: then it is not to be known.
        let mut all = who_says_to_be(pid, graph.program_of(stream)?).into_iter().map(is);
        let app = all.next()??;
        all.all(|other| other.as_ref() == Some(&app)).then_some(app)
    }
}

pub struct Router {
    /// None where the graph cannot be watched, which has been said.
    client: Option<Arc<Client>>,
    wiring: Arc<Mutex<Wiring>>,
    /// Whether any application here has a capture stream open, as it changes.
    from: Receiver<bool>,
}

impl Router {
    pub fn start() -> Router {
        Router::over(Options::default())
    }

    fn over(options: Options) -> Router {
        let wiring = Arc::<Mutex<Wiring>>::default();
        let (say, from) = std::sync::mpsc::channel();
        let mut watch = Watch::new(wiring.clone(), say);
        let client = Client::watching(options, move |graph, hands| {
            if let Some(again) = watch.look(graph, Instant::now(), |stream, to| hands.move_to(stream, to)) {
                hands.look_again_in(again);
            }
        });
        let client = client
            .map_err(|e| log::warn!("sound: could not watch the audio graph ({e}); an application that picks its own output device will play on this computer"))
            .ok()
            .map(Arc::new);
        Router { client, wiring, from }
    }

    /// The host's connection, for its applications' sinks and its microphone too.
    pub fn client(&self) -> Option<Arc<Client>> {
        self.client.clone()
    }

    /// Say what is running now.
    pub fn wire(&self, wiring: Wiring) {
        *self.wiring.lock().unwrap_or_else(|e| e.into_inner()) = wiring;
        if let Some(client) = &self.client {
            client.look_again();
        }
    }

    /// Whether anything here has come to record since this was asked last, or has ceased to, in that order.
    pub fn poll(&self) -> Vec<bool> {
        self.from.try_iter().collect()
    }
}

/// What is known of the graph from one time it is told to the next.
struct Watch {
    wiring: Arc<Mutex<Wiring>>,
    say: Sender<bool>,
    recording: bool,
    /// The streams that are not where they belong, by their ids.
    astray: HashMap<u32, Astray>,
    /// Whose each stream is, by its id: found once for each as it comes, and again when an application comes or goes.
    known: HashMap<u32, Known>,
    wired: Wiring,
    /// Whose graph was told last.
    of: Option<u32>,
}

/// Whose a stream is, that has this serial and says that it is of this process.
struct Known {
    serial: Option<u64>,
    of: Option<i32>,
    app: Option<String>,
}

/// A stream that is not where it belongs.
#[derive(Debug, Clone, Copy)]
struct Astray {
    /// Where it belongs, by the device's serial.
    to: u64,
    /// How many times it has been moved there, and when that was last, or when it was first seen.
    moved: u8,
    at: Instant,
}

impl Watch {
    fn new(wiring: Arc<Mutex<Wiring>>, say: Sender<bool>) -> Watch {
        Watch { wiring, say, recording: false, astray: HashMap::new(), known: HashMap::new(), wired: Wiring::default(), of: None }
    }

    /// The graph has changed, or what is known of the applications here has; or PipeWire has gone. In
    /// what time to look again, whether anything has changed by then or not.
    fn look(&mut self, graph: Option<&Graph>, now: Instant, move_to: impl FnMut(u32, u64) -> bool) -> Option<Duration> {
        let wiring = self.wiring.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if self.of != graph.map(|graph| graph.cookie) {
            // What was tried in the one before is nothing to this one, whose numbers are its own.
            self.astray.clear();
            self.known.clear();
            self.of = graph.map(|graph| graph.cookie);
        }
        if self.wired != wiring {
            self.known.clear();
            self.wired = wiring.clone();
        }
        let none = Graph::default();
        let graph = graph.unwrap_or(&none);
        let recording = self.act(graph, &wiring, now, move_to);
        if std::mem::replace(&mut self.recording, recording) != recording {
            // Nobody listens any more as the host ends.
            let _ = self.say.send(recording);
        }
        let waited = |astray: &Astray| (astray.moved <= ATTEMPTS).then(|| (astray.at + SETTLES).saturating_duration_since(now));
        self.astray.values().filter_map(waited).min()
    }

    /// Move whatever is in the wrong place, and say whether anything is recording.
    fn act(&mut self, graph: &Graph, wiring: &Wiring, now: Instant, mut move_to: impl FnMut(u32, u64) -> bool) -> bool {
        let mut recording = false;
        // Only what is still astray is kept.
        let mut before = std::mem::take(&mut self.astray);
        self.known.retain(|id, _| graph.nodes.contains_key(id));
        for (&id, stream) in graph.nodes.iter().filter(|(_, node)| node.is_stream()) {
            // The host's own sinks and sources are not applications.
            if stream.name().starts_with("spatiand-host.") {
                continue;
            }
            // What an application records of what is played is where it wants it, and no microphone.
            if stream.listens_to_outputs() {
                continue;
            }
            let (serial, of) = (stream.serial(), graph.process_of(stream));
            let known = self.known.entry(id).and_modify(|known| {
                if (known.serial, known.of) != (serial, of) {
                    *known = Known { serial, of, app: wiring.whose(graph, stream) };
                }
            });
            let known = known.or_insert_with(|| Known { serial, of, app: wiring.whose(graph, stream) });
            let Some(app) = known.app.as_ref() else { continue };
            let records = stream.class() == "Stream/Input/Audio";
            recording |= records;
            let wanted = if records { wiring.source.as_ref() } else { wiring.sinks.get(app) };
            let Some((wanted, (device, serial))) = wanted.and_then(|name| {
                let (id, device) = graph.device(name)?;
                Some((name, (id, device.serial()?)))
            }) else {
                continue;
            };
            if graph.joined(id, device) {
                continue;
            }
            let mut astray = before.remove(&id).filter(|astray| astray.to == serial).unwrap_or(Astray { to: serial, moved: 0, at: now });
            // One that is joined to something is in the wrong place now; one that is joined to nothing may
            // only just have begun. And one that was moved is given time to come there.
            let waits = (astray.moved > 0 || !graph.joined_to_any(id)) && now.saturating_duration_since(astray.at) < SETTLES;
            if astray.moved <= ATTEMPTS && !waits {
                let what = if records { "recording" } else { "sound" };
                if astray.moved == ATTEMPTS {
                    log::warn!("sound: {app}'s {what} will not move to {wanted}; it stays where it is");
                } else if move_to(id, serial) {
                    log::info!("sound: moving {app}'s {what} to {wanted}");
                } else {
                    // There is nobody to ask yet. The graph is told again when there is.
                    continue;
                }
                (astray.moved, astray.at) = (astray.moved + 1, now);
            }
            self.astray.insert(id, astray);
        }
        recording
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spatiand_pipewire::made_up::{PipeWire, LONG};
    use spatiand_pipewire::{position, Node, Wish};
    use std::process::{Child, Command, Stdio};
    use std::sync::LazyLock;

    fn node(says: &[(&str, &str)]) -> Node {
        Node { properties: says.iter().map(|(key, value)| (key.to_string(), value.to_string())).collect(), ..Node::default() }
    }

    /// The process of an application that this host has started: some program, that ends with this one. (Whose it is
    /// is asked of the kernel, and this process itself is the host, and no application's.)
    fn application() -> i32 {
        static RUNS: LazyLock<Child> = LazyLock::new(|| Command::new("cat").stdin(Stdio::piped()).stdout(Stdio::null()).spawn().expect("it starts"));
        RUNS.id() as i32
    }

    fn started(app: &str) -> Started {
        let mut apps = Started::default();
        apps.insert(application(), app.to_string());
        apps
    }

    /// Two streams of one process, one playing and one recording, both somewhere else than they belong.
    fn graph() -> Graph {
        let mut graph = Graph { cookie: 1, ..Graph::default() };
        graph.nodes = [
            (111, node(&[("media.class", "Audio/Sink"), ("node.name", "spatiand-host.firestorm"), ("object.serial", "450")])),
            (56, node(&[("media.class", "Audio/Sink"), ("node.name", "alsa_output.line"), ("object.serial", "20")])),
            (57, node(&[("media.class", "Audio/Source"), ("node.name", "alsa_input.line"), ("object.serial", "21")])),
            (96, node(&[("media.class", "Audio/Source"), ("node.name", "spatiand-host.microphone"), ("object.serial", "470")])),
            (80, node(&[("media.class", "Stream/Output/Audio"), ("node.name", "Firestorm"), ("application.process.id", &application().to_string())])),
            (81, node(&[("media.class", "Stream/Input/Audio"), ("node.name", "Firestorm voice"), ("application.process.id", &application().to_string())])),
        ]
        .into();
        graph.links = [(900, (80, 56)), (901, (57, 81))].into();
        graph
    }

    fn wiring() -> Wiring {
        Wiring {
            sinks: [("firestorm".to_string(), "spatiand-host.firestorm".to_string())].into(),
            source: Some("spatiand-host.microphone".into()),
            apps: started("firestorm"),
            keys: Keys::default(),
        }
    }

    /// A watch, what it says, and the time there is to it.
    struct Looks {
        watch: Watch,
        said: Receiver<bool>,
        now: Instant,
    }

    impl Looks {
        fn with(wiring: Wiring) -> Looks {
            let (say, said) = std::sync::mpsc::channel();
            Looks { watch: Watch::new(Arc::new(Mutex::new(wiring)), say), said, now: Instant::now() }
        }

        /// Told of this after so many milliseconds: what it moves where, and in how many it wants to be told again.
        fn told(&mut self, graph: Option<&Graph>, after: u64) -> (Vec<(u32, u64)>, Option<u64>) {
            self.now += Duration::from_millis(after);
            let mut moved = Vec::new();
            let again = self.watch.look(graph, self.now, |stream, to| {
                moved.push((stream, to));
                true
            });
            (moved, again.map(|again| again.as_millis() as u64))
        }

        fn said(&self) -> Vec<bool> {
            self.said.try_iter().collect()
        }
    }

    #[test]
    fn a_stream_in_the_wrong_place_is_moved_at_once_and_recording_is_noticed() {
        // Both streams are somewhere other than where they belong, so both are moved -- and the
        // capture one means the buddy's microphone is wanted.
        let mut looks = Looks::with(wiring());
        assert_eq!(looks.told(Some(&graph()), 0), (vec![(80, 450), (81, 470)], Some(1000)));
        assert_eq!(looks.said(), [true]);
        // Said once, and again when it is over.
        let mut without = graph();
        without.nodes.remove(&81);
        looks.told(Some(&graph()), 100);
        assert!(looks.said().is_empty());
        looks.told(Some(&without), 100);
        assert_eq!(looks.said(), [false]);
    }

    #[test]
    fn a_stream_that_names_only_its_client_is_that_clients() {
        // As OpenAL Soft's are, the client after the stream.
        let mut graph = graph();
        let stream = graph.nodes.get_mut(&80).expect("it is there");
        stream.properties.remove("application.process.id");
        stream.properties.insert("client.id".into(), "66".into());
        let mut looks = Looks::with(wiring());
        assert_eq!(looks.told(Some(&graph), 0).0, [(81, 470)]);
        graph.clients.insert(66, [("application.process.id".to_string(), application().to_string())].into());
        assert_eq!(looks.told(Some(&graph), 1).0, [(80, 450)]);
    }

    /// A process that ends with this.
    struct Runs(i32);

    impl Drop for Runs {
        fn drop(&mut self) {
            // SAFETY: a number, of a process of this test's.
            unsafe { libc::kill(self.0, libc::SIGKILL) };
        }
    }

    /// The name of the program's file that a process runs, as its streams say it.
    fn program(pid: i32) -> String {
        std::fs::read_link(format!("/proc/{pid}/exe")).expect("it runs").file_name().unwrap().to_str().unwrap().to_string()
    }

    /// [`graph`], whose streams are of this process.
    fn of(pid: i32, program: &str) -> Graph {
        let mut graph = graph();
        for id in [80, 81] {
            let says = &mut graph.nodes.get_mut(&id).expect("it is there").properties;
            says.insert("application.process.id".into(), pid.to_string());
            says.insert("application.process.binary".into(), program.into());
        }
        graph
    }

    #[test]
    fn a_program_that_has_left_its_parents_is_known_by_the_key_of_its_launch() {
        // As one is that a launcher starts and does not wait for, or that is started again by itself.
        let mut keys = Keys::default();
        let key = keys.cut("firestorm").expect("random bytes");
        let left = Command::new("sh").args(["-c", "sleep 1000 >/dev/null 2>&1 & echo $!"]).env(crate::whose::KEY, key).output().expect("it starts");
        let runs = Runs(String::from_utf8_lossy(&left.stdout).trim().parse().expect("its number"));
        let mut looks = Looks::with(Wiring { apps: Started::default(), keys, ..wiring() });
        assert_eq!(looks.told(Some(&of(runs.0, "sleep")), 0).0, [(80, 450), (81, 470)]);
        assert_eq!(looks.said(), [true], "its buddy is not asked for a microphone");
    }

    #[test]
    fn a_program_in_a_sandbox_says_another_number_than_it_has() {
        // As `flatpak run` has it: the first process there is `bwrap`, and it calls itself the second.
        let sandbox = |of: &str| Command::new("bwrap").args(["--dev-bind", "/", "/", "--unshare-pid", "--proc", "/proc", "--die-with-parent", of, "1000"]).stderr(Stdio::null()).spawn();
        let Ok(mut app) = sandbox("sleep") else { return eprintln!("left out: there is no bwrap") };
        let runs = Runs(app.id() as i32);
        let end = Instant::now() + LONG;
        let program = loop {
            if app.try_wait().expect("it is this one's").is_some() {
                return eprintln!("left out: no sandbox can be made here");
            }
            let of_it = |pid: &i32| std::fs::read_to_string(format!("/proc/{pid}/status")).is_ok_and(|status| status.lines().any(|line| line.starts_with("NSpid:") && line.ends_with("\t2")));
            let everything = std::fs::read_dir("/proc").unwrap().filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok());
            let is_its = |pid: &i32| {
                let mut apps = Started::default();
                apps.insert(runs.0, "its".into());
                apps.above(*pid).is_some()
            };
            let its = everything.filter(of_it).find(is_its).map(program);
            if let Some(program) = its.filter(|program| program != "bwrap") {
                break program;
            }
            assert!(Instant::now() < end, "nothing runs in it");
            std::thread::sleep(Duration::from_millis(5));
        };
        let mut apps = Started::default();
        apps.insert(runs.0, "firestorm".into());
        let mut looks = Looks::with(Wiring { apps, ..wiring() });
        assert_eq!(looks.told(Some(&of(2, "some-other")), 0).0, [], "another program has that number in a sandbox of its own");
        assert!(looks.said().is_empty());
        let mut streams = of(2, &program);
        // They come as others.
        for (id, serial) in [(80, "900"), (81, "901")] {
            streams.nodes.get_mut(&id).unwrap().properties.insert("object.serial".into(), serial.into());
        }
        assert_eq!(looks.told(Some(&streams), 0).0, [(80, 450), (81, 470)]);
        assert_eq!(looks.said(), [true], "its buddy is not asked for a microphone");
        // The same one is run in another sandbox by whoever sits here: which of the two it is nobody can say.
        let theirs = sandbox("sleep").expect("a second");
        let theirs = Runs(theirs.id() as i32);
        let end = Instant::now() + LONG;
        while who_says_to_be(2, &program).len() < 2 {
            assert!(Instant::now() < end, "nothing runs in the second");
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut looks = Looks::with(looks.watch.wired.clone());
        assert_eq!(looks.told(Some(&streams), 0).0, []);
        drop(theirs);
    }

    #[test]
    fn what_records_the_sound_that_is_played_is_left_where_it_is_and_wants_no_microphone() {
        // A recording of the screen, as PipeWire's PulseAudio says it; a mixer's meter.
        for says in ["stream.capture.sink", "stream.monitor"] {
            let mut graph = graph();
            graph.nodes.get_mut(&81).expect("it is there").properties.insert(says.into(), "true".into());
            graph.links.insert(901, (56, 81));
            let mut looks = Looks::with(wiring());
            assert_eq!(looks.told(Some(&graph), 0).0, [(80, 450)]);
            assert!(looks.said().is_empty(), "its buddy is asked for a microphone");
        }
    }

    #[test]
    fn a_stream_already_in_the_right_place_is_left_alone() {
        let mut graph = graph();
        graph.links = [(900, (80, 111)), (901, (96, 81))].into();
        assert_eq!(Looks::with(wiring()).told(Some(&graph), 0), (vec![], None));
    }

    #[test]
    fn a_stream_that_has_just_begun_is_given_time_to_come_where_it_belongs() {
        // It is in the graph before it is joined to anything, and asks for the right device itself as a rule.
        let mut begins = graph();
        begins.links.clear();
        let mut looks = Looks::with(wiring());
        assert_eq!(looks.told(Some(&begins), 0), (vec![], Some(1000)));
        // That it records is no less so.
        assert_eq!(looks.said(), [true]);
        begins.links.insert(900, (80, 111));
        assert_eq!(looks.told(Some(&begins), 5), (vec![], Some(995)));
        // One that comes nowhere is moved, and one that comes elsewhere at once.
        assert_eq!(looks.told(Some(&begins), 995).0, [(81, 470)]);
        begins.links.insert(900, (80, 56));
        assert_eq!(looks.told(Some(&begins), 1).0, [(80, 450)]);
    }

    #[test]
    fn a_stream_that_will_not_move_is_given_up_on() {
        let mut looks = Looks::with(wiring());
        let graph = graph();
        let mut moved = 0;
        // The graph changes all the time for other reasons, and that is no reason to move it again sooner.
        for _ in 0..100 {
            moved += looks.told(Some(&graph), 100).0.iter().filter(|(stream, _)| *stream == 80).count();
        }
        assert_eq!(moved, usize::from(ATTEMPTS));
        assert_eq!(looks.told(Some(&graph), 100), (vec![], None), "nothing is waited for any more");
        // Its device was made again, and is another.
        let mut again = graph.clone();
        again.nodes.get_mut(&111).expect("it is there").properties.insert("object.serial".into(), "500".into());
        assert_eq!(looks.told(Some(&again), 100).0, [(80, 500)]);
    }

    #[test]
    fn a_stream_is_moved_once_there_is_somebody_to_ask() {
        let mut looks = Looks::with(wiring());
        assert_eq!(looks.watch.look(Some(&graph()), looks.now, |_, _| false), None);
        // The session manager comes a moment after PipeWire.
        assert_eq!(looks.told(Some(&graph()), 20).0, [(80, 450), (81, 470)]);
    }

    #[test]
    fn what_was_tried_in_one_pipewire_is_nothing_to_the_next() {
        let of = |cookie| Graph { cookie, ..graph() };
        let mut looks = Looks::with(wiring());
        let mut moved = 0;
        // The host is started before it. It goes and comes back, as another. Then it is restarted.
        for told in [None, Some(of(1)), Some(of(1)), None, Some(of(2)), None, Some(of(3)), Some(of(3))] {
            moved += looks.told(told.as_ref(), 100).0.len();
        }
        // Nothing records where there is no PipeWire.
        assert_eq!(looks.said(), [true, false, true, false, true]);
        // The same number is another stream's there.
        assert_eq!(moved, 6);
    }

    #[test]
    fn nothing_of_anybody_elses_is_touched() {
        // A stream whose process the host never started belongs to whoever is using this
        // computer, and moving their music into a headset in another room would be rude.
        let mut looks = Looks::with(Wiring { apps: Started::default(), ..wiring() });
        assert_eq!(looks.told(Some(&graph()), 0), (vec![], None));
        assert!(looks.said().is_empty());
    }

    #[test]
    fn that_an_application_records_is_heard_as_it_begins() {
        let Some(mut made) = PipeWire::made_up() else { return };
        let router = Router::over(made.options());
        let until = |word: bool| {
            let end = Instant::now() + LONG;
            while !router.poll().contains(&word) {
                assert!(Instant::now() < end, "never said: {word}");
                std::thread::sleep(Duration::from_millis(1));
            }
            Instant::now()
        };
        router.wire(Wiring { apps: started("dictation"), ..wiring() });
        let app = Client::start(made.options()).expect("a thread");
        let process = application().to_string();
        let wish = Wish { name: "dictates", properties: &[("media.class", "Stream/Input/Audio"), ("node.name", "dictates"), ("application.process.id", &process)], rate: 16_000, positions: &[position::MONO] };
        // The first takes as long as its connection.
        drop(app.records::<i16>(&wish, |_| {}, |_| {}));
        // (Most times of several: on a computer with other work one of them may take longer.)
        let mut took = [0; 5].map(|_| {
            let began = Instant::now();
            let recording = app.records::<i16>(&wish, |_| {}, |_| {});
            let took = until(true) - began;
            drop(recording);
            until(false);
            took
        });
        took.sort();
        assert!(took[2] < Duration::from_millis(500), "{took:?}");
        let _recording = app.records::<i16>(&wish, |_| {}, |_| {});
        until(true);
        made.stop();
        until(false);
        made.start();
        until(true);
    }
}
