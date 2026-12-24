//! Against a PipeWire that is made up ([`crate::made_up`]).

use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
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
