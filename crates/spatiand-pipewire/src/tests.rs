//! Against a PipeWire that is made up ([`crate::made_up`]).

use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::*;
use crate::made_up::{PipeWire, LONG};

/// The next that is told that is this.
fn until<T>(told: &Receiver<T>, what: &str, is: impl Fn(&T) -> bool) -> T {
    let end = Instant::now() + LONG;
    loop {
        match told.recv_timeout(end.saturating_duration_since(Instant::now())) {
            Ok(this) if is(&this) => return this,
            Ok(_) => {}
            Err(_) => panic!("never told: {what}"),
        }
    }
}

fn wish<'a>(name: &'a str, properties: &'a [(&'a str, &'a str)], positions: &'a [u32]) -> Wish<'a> {
    Wish { name, properties, rate: 48_000, positions }
}

#[test]
fn what_is_played_into_an_output_comes_out_of_it() {
    let Some(made) = PipeWire::made_up() else { return };
    let client = Client::start(made.options()).expect("a thread");
    let (say, told) = channel();
    let (heard, hears) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let (samples, most) = (heard.clone(), hears.clone());
    // Each sample is one more than the last, so that one left out or said twice is seen.
    let mut last = 0.0f32;
    let _output = client.records::<f32>(
        &wish("an output", &[("media.class", "Audio/Sink"), ("node.name", "output")], &[position::MONO]),
        move |sound| {
            for &sample in sound.iter().filter(|sample| **sample != 0.0) {
                assert!(last == 0.0 || (sample - last - 1.0 / 1024.0).abs() < 1e-6, "{last} and then {sample}");
                last = if sample >= 0.99 { 0.0 } else { sample };
                samples.fetch_add(1, SeqCst);
            }
            most.fetch_max(sound.len(), SeqCst);
        },
        move |state| drop(say.send(state)),
    );
    until(&told, "the output", |state| *state == State::There);
    let (mut at, asked) = (0u32, Arc::new(AtomicUsize::new(0)));
    let count = asked.clone();
    let _sound = client.plays::<f32>(
        &wish("a sound", &[("node.name", "sound")], &[position::MONO]),
        move |out: &mut [f32]| {
            count.fetch_max(out.len(), SeqCst);
            for sample in out {
                at = at % 1023 + 1;
                *sample = at as f32 / 1024.0;
            }
        },
        |_| {},
    );
    made.join("sound:output_MONO", "output:playback_MONO");
    until(&told, "the output's channels", |state| *state == State::Channels(1));
    let end = Instant::now() + LONG;
    while heard.load(SeqCst) < 48_000 {
        assert!(Instant::now() < end, "{} samples came out", heard.load(SeqCst));
        std::thread::sleep(Duration::from_millis(20));
    }
    // What is asked for is what the graph runs by, not what a buffer holds.
    assert_eq!((asked.load(SeqCst), hears.load(SeqCst)), (512, 512));
}

#[test]
fn a_recording_is_told_of_and_whose_it_is_and_whether_it_is_muted() {
    let Some(made) = PipeWire::made_up() else { return };
    let (say, told) = channel();
    let _watched = Client::watching(made.options(), move |graph, _| drop(say.send(graph.cloned()))).expect("a thread");
    let first = until(&told, "the graph", |_| true).expect("a graph");
    assert!(first.device("speaker").is_some(), "all of it is there the first time: {first:?}");

    let recorder = Client::start(made.options()).expect("a thread");
    let recording = recorder.records::<i16>(&wish("a recording", &[("node.name", "recorder"), ("media.class", "Stream/Input/Audio")], &[position::MONO]), |_| {}, |_| {});
    let named = |graph: &Option<Graph>| graph.as_ref().and_then(|graph| graph.nodes.iter().find(|(_, node)| node.name() == "recorder").map(|(id, node)| (*id, node.clone())));
    let graph = until(&told, "the recording", |graph| named(graph).is_some()).expect("a graph");
    let (id, node) = named(&Some(graph.clone())).expect("it is there");
    assert_eq!((node.class(), node.is_stream(), node.running, node.muted), ("Stream/Input/Audio", true, false, false));
    // It says that itself, or its connection does.
    let whose = until(&told, "whose it is", |graph| graph.as_ref().is_some_and(|graph| named(&Some(graph.clone())).is_some_and(|(_, node)| graph.process_of(&node).is_some())));
    let whose = whose.expect("a graph");
    assert_eq!(whose.process_of(&whose.nodes[&id]), Some(std::process::id() as i32));

    made.join("speaker:monitor_FL", "recorder:input_MONO");
    let speaker = first.device("speaker").expect("as above").0;
    let is = |graph: &Option<Graph>, holds: fn(&Graph, u32, u32) -> bool| graph.as_ref().is_some_and(|graph| holds(graph, id, speaker));
    until(&told, "that it runs, and on what", |graph| is(graph, |graph, id, speaker| graph.nodes[&id].running && graph.joined(speaker, id)));
    let muted = made.run("pw-cli").args(["set-param", &id.to_string(), "Props", "{ mute: true }"]).status().expect("pw-cli");
    assert!(muted.success());
    until(&told, "that it is muted", |graph| is(graph, |graph, id, _| graph.nodes[&id].muted));
    drop(recording);
    until(&told, "that it has gone", |graph| is(graph, |graph, id, _| !graph.nodes.contains_key(&id) && !graph.joined_to_any(id)));
}

#[test]
fn what_was_asked_for_is_there_again_when_pipewire_is() {
    let Some(mut made) = PipeWire::made_up() else { return };
    made.stop();
    // Before there is one, and with a wait that is longer than it is tried for.
    let (say, graphs) = channel();
    let client = Client::watching(made.options(), move |graph, _| {
        let _ = say.send(graph.map(|graph| (graph.cookie, graph.device("microphone").is_some())));
    }).expect("a thread");
    let (say, told) = channel();
    let microphone = client.plays::<i16>(&wish("a microphone", &[("media.class", "Audio/Source"), ("node.name", "microphone")], &[position::MONO]), |out: &mut [i16]| out.fill(0), move |state| drop(say.send(state)));
    std::thread::sleep(Duration::from_millis(1500));
    assert!(told.try_recv().is_err() && graphs.try_recv().is_err(), "nothing is told of a PipeWire that is not there");
    made.start();
    until(&told, "that it is there", |state| *state == State::There);
    let first = until(&graphs, "that it is in the graph", |graph| graph.is_some_and(|(_, there)| there)).expect("a graph").0;

    made.stop();
    until(&told, "that it has gone", |state| *state == State::Gone);
    until(&graphs, "that PipeWire has", Option::is_none);
    std::thread::sleep(Duration::from_millis(1500));
    made.start();
    until(&told, "that it is there again", |state| *state == State::There);
    let next = until(&graphs, "that it is in the next one's graph", |graph| graph.is_some_and(|(_, there)| there)).expect("a graph").0;
    assert_ne!(first, next, "another PipeWire is another");

    drop(microphone);
    until(&graphs, "that it is taken away", |graph| graph.is_some_and(|(_, there)| !there));
}

#[test]
fn a_stream_is_moved_and_the_watcher_is_told_again_when_it_asks_to_be() {
    let Some(made) = PipeWire::made_up() else { return };
    let (say, told) = channel();
    let look = Arc::new(AtomicBool::new(false));
    let asked = look.clone();
    let client = Client::watching(made.options(), move |graph, hands| {
        let Some(speaker) = graph.and_then(|graph| graph.device("speaker")) else { return };
        if asked.swap(false, SeqCst) {
            // Twice: what is asked for again is asked for anew.
            let moved = [hands.move_to(speaker.0, 7), hands.move_to(speaker.0, 7)];
            hands.look_again_in(Duration::from_millis(300));
            let _ = say.send((Instant::now(), speaker.0, moved));
        } else {
            let _ = say.send((Instant::now(), speaker.0, [false; 2]));
        }
    })
    .expect("a thread");
    until(&told, "the graph", |_| true);
    look.store(true, SeqCst);
    client.look_again();
    let (first, stream, moved) = until(&told, "what was asked for", |(_, _, moved)| moved[0]);
    assert_eq!(moved, [true, true]);
    let (again, ..) = until(&told, "the time that was asked for", |(_, _, moved)| !moved[0]);
    assert!((300..2000).contains(&(again - first).as_millis()), "{:?}", again - first);
    assert!(told.recv_timeout(Duration::from_millis(700)).is_err(), "once");
    let has = made.run("pw-metadata").args(["-n", "default", &stream.to_string()]).stdout(Stdio::piped()).output().expect("pw-metadata");
    let has = String::from_utf8_lossy(&has.stdout).into_owned();
    assert!(has.contains("key:'target.object' value:'7' type:'Spa:Id'"), "{has}");
}

#[test]
fn a_sound_with_nothing_to_play_rests_until_it_is_told_that_there_is() {
    let Some(made) = PipeWire::made_up() else { return };
    let client = Client::start(made.options()).expect("a thread");
    /// Has something for so many cycles.
    struct Sound(Arc<AtomicU32>, Arc<AtomicU32>);
    impl Fills<f32> for Sound {
        fn fill(&mut self, out: &mut [f32]) {
            out.fill(0.0);
            let _ = self.0.try_update(SeqCst, SeqCst, |left| left.checked_sub(1));
            self.1.fetch_add(1, SeqCst);
        }
        fn rests(&self) -> bool {
            self.0.load(SeqCst) == 0
        }
    }
    let (left, cycles) = (Arc::new(AtomicU32::new(20)), Arc::new(AtomicU32::new(0)));
    let sound = client.plays::<f32>(&wish("a sound", &[("node.name", "sound")], &[position::MONO]), Sound(left.clone(), cycles.clone()), |_| {});
    made.join("sound:output_MONO", "speaker:playback_FL");
    let rests = |least: u32| {
        let end = Instant::now() + LONG;
        while left.load(SeqCst) > 0 {
            assert!(Instant::now() < end, "it is not asked: {} left", left.load(SeqCst));
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(200));
        let had = cycles.load(SeqCst);
        assert!(had >= least, "{had} cycles");
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(cycles.load(SeqCst), had, "it is asked although it rests");
        had
    };
    let first = rests(20);
    left.store(20, SeqCst);
    sound.plays_on();
    assert!(rests(first + 20) >= first + 20);
}

/// A stream of the name "sound" and what is told of it; and what looks at it from outside: with every graph, whether
/// it is in it and by which number.
struct Told {
    made: PipeWire,
    sound: Stream,
    of_it: Receiver<State>,
    cycles: Arc<AtomicU32>,
    graphs: Receiver<Option<u32>>,
    /// The stream's client is told that something is the matter with it.
    complains: Arc<AtomicBool>,
    outside: Client,
    client: Client,
}

impl Told {
    fn of_a(class: &'static str) -> Option<Told> {
        let made = PipeWire::made_up()?;
        let (complains, cycles, (say, graphs)) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU32::new(0)), channel());
        let asked = complains.clone();
        let outside = Client::watching(made.options(), move |graph, hands| {
            let sound = graph.and_then(|graph| graph.nodes.iter().find(|(_, node)| node.name() == "sound"));
            if let Some((id, node)) = sound.filter(|_| asked.swap(false, SeqCst)) {
                hands.complain(*id, node.client().expect("somebody's"), c"no target node available");
            }
            let _ = say.send(sound.map(|(id, _)| *id));
        });
        let client = Client::start(made.options()).expect("a thread");
        let (count, (say, of_it)) = (cycles.clone(), channel());
        let plays = move |out: &mut [f32]| {
            out.fill(0.5);
            count.fetch_add(1, SeqCst);
        };
        let sound = client.plays(&wish("a sound", &[("node.name", "sound"), ("media.class", class)], &[position::MONO]), plays, move |state| drop(say.send(state)));
        let told = Told { made, sound, of_it, cycles, graphs, complains, outside: outside.expect("a thread"), client };
        told.is_there();
        Some(told)
    }

    fn is_there(&self) -> u32 {
        until(&self.of_it, "that it is there", |state| *state == State::There);
        until(&self.graphs, "that others see it", Option::is_some).expect("as it was just said")
    }

    fn is_ended(&self) {
        let id = std::iter::from_fn(|| self.graphs.try_recv().ok()).last().flatten();
        let id = id.unwrap_or_else(|| {
            self.outside.look_again();
            until(&self.graphs, "which it is", Option::is_some).expect("as it was just said")
        });
        assert!(self.made.run("pw-cli").args(["destroy", &id.to_string()]).status().expect("pw-cli").success());
        until(&self.of_it, "that it has ended", |state| matches!(state, State::Failed(_)));
        until(&self.graphs, "that others see it no more", Option::is_none);
    }
}

#[test]
fn a_stream_of_which_something_is_only_said_goes_on() {
    let Some(told) = Told::of_a("Stream/Output/Audio") else { return };
    // As with a sound that has begun while there was no output: the session manager says so, and joins it to the
    // next there is.
    told.complains.store(true, SeqCst);
    told.outside.look_again();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(told.of_it.try_iter().find(|state| matches!(state, State::Failed(_))), None);
    told.made.join("sound:output_MONO", "speaker:playback_FL");
    let end = Instant::now() + LONG;
    while told.cycles.load(SeqCst) < 10 {
        assert!(Instant::now() < end, "it is not asked for its sound");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_stream_that_somebody_ends_is_made_again() {
    let Some(told) = Told::of_a("Audio/Source") else { return };
    // It has been there for a while: it is there again.
    std::thread::sleep(Duration::from_millis(1200));
    told.is_ended();
    told.is_there();
    // Not at once where it was made only just now, as whoever ended it may do so again, but a while after, with nobody
    // doing anything.
    told.is_ended();
    let ended = Instant::now();
    assert_eq!(told.of_it.recv_timeout(Duration::from_millis(500)).ok(), None, "it is made again and again");
    told.is_there();
    assert!(ended.elapsed() < Duration::from_millis(1500), "{:?}", ended.elapsed());
    // Longer after where that happens again, but for what happens meanwhile: here that there is something to play.
    told.is_ended();
    let ended = Instant::now();
    while told.of_it.try_recv() != Ok(State::There) {
        assert!(ended.elapsed() < LONG, "it is not there again");
        told.sound.plays_on();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(ended.elapsed() < Duration::from_millis(1500), "{:?}", ended.elapsed());
    until(&told.graphs, "that others see it", Option::is_some);
    // Or here that another stream is asked for.
    told.is_ended();
    std::thread::sleep(Duration::from_millis(1100));
    let _another = told.client.records::<f32>(&wish("another", &[("node.name", "another")], &[position::MONO]), |_| {}, |_| {});
    told.is_there();
}

/// What waited for the one that has ended is not for the next: whoever makes the sound is asked for more of it, though it
/// slept with all that there is room for.
#[test]
fn a_sound_made_in_pieces_goes_on_where_its_output_is_ended() {
    let Some(made) = PipeWire::made_up() else { return };
    let client = Client::start(made.options()).expect("a thread");
    let (given, (say, of_it)) = (Arc::new(AtomicU32::new(0)), channel());
    let gives = {
        let given = given.clone();
        move |_: &mut [f32], _: &crate::Clock| {
            given.fetch_add(1, SeqCst);
            true
        }
    };
    let film = [("node.name", "film")];
    let _film = client.plays_in_pieces("film", &wish("film", &film, &[position::MONO]), 480, Duration::from_millis(40), gives, move |state| drop(say.send(state))).expect("a thread");
    until(&of_it, "that it is there", |state| *state == State::There);
    std::thread::sleep(Duration::from_millis(200));
    let had = given.load(SeqCst);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(given.load(SeqCst), had, "it is not full");
    let (say, graphs) = channel();
    let _outside = Client::watching(made.options(), move |graph, _| {
        let film = graph.and_then(|graph| graph.nodes.iter().find(|(_, node)| node.name() == "film"));
        let _ = say.send(film.map(|(id, _)| *id));
    });
    let id = until(&graphs, "which it is", Option::is_some).expect("as it was just said");
    assert!(made.run("pw-cli").args(["destroy", &id.to_string()]).status().expect("pw-cli").success());
    until(&of_it, "that it has ended", |state| matches!(state, State::Failed(_)));
    std::thread::sleep(Duration::from_millis(200));
    assert!(given.load(SeqCst) > had, "nobody asks for more");
    until(&of_it, "that it is there again", |state| *state == State::There);
}

#[test]
fn a_connection_that_breaks_with_any_error_is_made_anew() {
    let Some(mut made) = PipeWire::made_up() else { return };
    made.stop();
    let socket = made.options().properties.iter().find(|(key, _)| key == "remote.name").expect("where it is").1.clone();
    // Somebody listens there who says what cannot be: a message with more descriptors than there may be.
    let other = std::os::unix::net::UnixListener::bind(&socket).expect("its socket");
    let client = Client::start(made.options()).expect("a thread");
    let (say, told) = channel();
    let _sound = client.records::<f32>(&wish("a sound", &[("node.name", "sound")], &[position::MONO]), |_| {}, move |state| drop(say.send(state)));
    let (mut to, _) = other.accept().expect("the client");
    let message: Vec<u8> = [0u32, 0, 0, 100_000].iter().flat_map(|word| word.to_le_bytes()).collect();
    std::io::Write::write_all(&mut to, &message).expect("it is taken");
    std::thread::sleep(Duration::from_millis(300));
    std::fs::remove_file(&socket).expect("its socket");
    drop(other);
    made.start();
    until(&told, "that it is there", |state| *state == State::There);
    drop(to);
}

/// Each sample is one more than the last: what is given in pieces is heard whole and in its order, when its clock said that
/// it would be, while whoever gives it is late by as much as it may be; and the output sleeps while there is nothing.
#[test]
fn a_sound_made_in_pieces_is_heard_whole_and_when_it_was_said_to_be() {
    let Some(mut made) = PipeWire::made_up() else { return };
    let client = Client::start(made.options()).expect("a thread");
    let (says, heard) = channel();
    let hears = move |sound: &[f32]| drop(says.send((Instant::now(), sound.to_vec())));
    let sink = [("media.class", "Audio/Sink"), ("node.name", "ears"), ("node.latency", "480/48000")];
    let _ears = client.records(&wish("ears", &sink, &[position::MONO]), hears, |_| {});
    let (gives, given) = channel::<usize>();
    let (mut left, mut at, said) = (0, 0, Arc::new(Mutex::new(Vec::new())));
    let when = said.clone();
    let writes = move |out: &mut [f32], clock: &Clock| {
        // Nothing to give: waited for here.
        while left == 0 {
            match given.recv() {
                Ok(pieces) => left = pieces,
                Err(_) => return false,
            }
        }
        left -= 1;
        when.lock().unwrap().push((at + 1, clock.next()));
        for sample in out {
            at += 1;
            *sample = at as f32 / (1 << 24) as f32;
        }
        // Held up now and then, by less than is to wait.
        if at % 24_000 == 0 {
            std::thread::sleep(Duration::from_millis(30));
        }
        true
    };
    let voice = [("node.name", "voice"), ("node.latency", "480/48000")];
    let _voice = client.plays_in_pieces("voice", &wish("voice", &voice, &[position::MONO]), 480, Duration::from_millis(40), writes, |_| {}).expect("a thread");
    let mut next = 1;
    // 0.3.48 has an output play for a cycle or a few before it runs what the output plays into, and that much is lost.
    let loses = usable().unwrap().starts_with("0.3.");
    for round in 0..3 {
        // Joined still, in the second.
        if round != 1 {
            made.join("voice:output_MONO", "ears:playback_MONO");
        }
        gives.send(150).unwrap();
        let all = next + 150 * 480;
        let mut late = Vec::new();
        let mut begins = true;
        while next < all {
            let (now, sound) = heard.recv_timeout(LONG).expect("it is heard");
            for (place, sample) in sound.iter().enumerate().filter(|(_, sample)| **sample != 0.0) {
                let is = (sample * (1 << 24) as f32) as usize;
                if std::mem::take(&mut begins) && loses && is > next && is < next + 4096 {
                    println!("round {round}: {} frames of its beginning are lost", is - next);
                    next = is;
                }
                assert_eq!(is, next, "in round {round}");
                if let Some((_, said)) = said.lock().unwrap().iter().find(|(first, _)| *first == next) {
                    // The sound card would have it this much later than it was said to be taken.
                    let heard = now + Duration::from_secs_f64(place as f64 / 48_000.0);
                    late.push(heard.saturating_duration_since(*said).as_secs_f64() * 1e3 - said.saturating_duration_since(heard).as_secs_f64() * 1e3);
                }
                next += 1;
            }
        }
        // Not the first tenth of a second, when the output wakes.
        late.drain(..late.len() - 140);
        late.sort_by(f64::total_cmp);
        println!("round {round}: {:.1} ms after it was said to be taken, {:.1} at the least and {:.1} at the most", late[70], late[0], late[late.len() - 1]);
        assert!(late[late.len() - 14] - late[14] < 12.0, "{late:?}");
        // It sleeps, once a second has gone by with nothing. Nothing is lost as it wakes, nor with the next PipeWire.
        std::thread::sleep(Duration::from_millis(1300));
        if round == 1 {
            made.stop();
            std::thread::sleep(Duration::from_millis(100));
            made.start();
        }
    }
    // Whoever gives the sound is told by its own that there is no more.
    drop(gives);
}

/// The outputs and inputs there are, how loud, and which is the default one: told as it changes, and set.
#[test]
fn a_device_is_told_of_with_its_volume_and_is_set_and_chosen() {
    let Some(made) = PipeWire::made_up() else { return };
    type Asked = Box<dyn FnOnce(&Graph, &mut Hands) + Send>;
    let asked = Arc::new(Mutex::new(Vec::<Asked>::new()));
    let (says, told) = channel();
    let does = asked.clone();
    let watching = Client::watching(Options { devices: true, mutes: false, ..made.options() }, move |graph, hands| {
        let Some(graph) = graph else { return };
        does.lock().unwrap().drain(..).for_each(|ask| ask(graph, hands));
        let _ = says.send(graph.clone());
    })
    .expect("a thread");
    let ask = |asks: Asked| {
        asked.lock().unwrap().push(asks);
        watching.look_again();
    };
    let speaker = |graph: &Graph| graph.device("speaker").map(|(id, node)| (id, node.clone()));
    let now = until(&told, "the output", |graph| speaker(graph).is_some_and(|(_, node)| node.volume.is_some()));
    let (id, node) = speaker(&now).unwrap();
    assert_eq!((node.volume, node.muted, node.channels), (Some(1.0), false, 2));
    // Set here, as a mixer shows it, and by another program, which says it as it is.
    ask(Box::new(move |_, hands| assert!(hands.set_volume(id, 0.5) && hands.set_muted(id, true))));
    until(&told, "that it is at half, and muted", |graph| speaker(graph).is_some_and(|(_, node)| node.volume.is_some_and(|volume| (volume - 0.5).abs() < 1e-4) && node.muted));
    let other = made.run("pw-cli").args(["set-param", &id.to_string(), "Props", "{ mute: false, channelVolumes: [ 0.027, 0.027 ] }"]).status().unwrap();
    assert!(other.success());
    until(&told, "that it is at 30 %", |graph| speaker(graph).is_some_and(|(_, node)| node.volume.is_some_and(|volume| (volume - 0.3).abs() < 1e-4) && !node.muted));
    // The session manager says which is the default one. Here there is none, and it is said for it.
    let says = |key: &str, value: &str| assert!(made.run("pw-metadata").args(["0", key, value, "Spa:String:JSON"]).status().unwrap().success());
    says("default.audio.sink", "{ \"name\": \"speaker\" }");
    says("default.audio.source", "{\"name\":\"a \\\"mic\\\"\"}");
    until(&told, "the default ones", |graph| graph.default_output == "speaker" && graph.default_input == "a \"mic\"");
    ask(Box::new(|graph, hands| assert!(hands.choose(graph.device("speaker").unwrap().1))));
    let until_said = Instant::now() + LONG;
    loop {
        let said = made.run("pw-metadata").arg("0").stdout(Stdio::piped()).output().unwrap();
        if String::from_utf8_lossy(&said.stdout).contains("key:'default.configured.audio.sink' value:'{ \"name\": \"speaker\" }' type:'Spa:String:JSON'") {
            break;
        }
        assert!(Instant::now() < until_said, "{}", String::from_utf8_lossy(&said.stdout));
    }
    // What comes is told of as it does, with nobody asking.
    let mic = [("media.class", "Audio/Source"), ("node.name", "mic")];
    let client = Client::start(made.options()).expect("a thread");
    let mic = client.plays(&wish("mic", &mic, &[position::MONO]), |out: &mut [f32]| out.fill(0.0), |_| {});
    until(&told, "an input that has come", |graph| graph.device("mic").is_some());
    drop(mic);
    until(&told, "that it has gone", |graph| graph.device("mic").is_none());
}
