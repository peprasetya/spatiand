//! Dictation end to end against a real hemera: speech made by hemera's own voice model, fed in
//! as a microphone would, written back by Whisper and the small model.
//!
//! Needs a hemera, so it is ignored by default:
//! `cargo test -p spatiand-voice --test hemera -- --ignored --nocapture`
//! (`SPATIAND_HEMERA` for its address; else the one in the AI settings saved on this machine --
//! the defaults name none).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use spatiand_voice::dictation::{Dictation, Event};
use spatiand_voice::hemera::read_wav;
use spatiand_voice::{Description, VoiceSettings, RATE};

fn settings() -> VoiceSettings {
    let hemera = std::env::var("SPATIAND_HEMERA").unwrap_or_else(|_| {
        // The shared folder, found as the room and the SDK find it.
        let root = std::env::var_os("SPATIAND_APPS_CONFIG").map(PathBuf::from).unwrap_or_else(|| {
            std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into())).join(".config"))
                .join("spatiand")
        });
        VoiceSettings::load(&root.join("apps")).hemera
    });
    let s = VoiceSettings { hemera, ..VoiceSettings::default() };
    assert!(s.has_hemera(), "no hemera: SPATIAND_HEMERA=<address>, or one set in the AI settings");
    s
}

/// `text` said by hemera's voice model, at [`RATE`].
fn say(text: &str) -> Vec<i16> {
    let body = serde_json::json!({"model": "voxcpm2", "input": text, "response_format": "wav", "voice": "fleurs-id-male"});
    let reply = ureq::post(&format!("{}/v1/audio/speech", settings().hemera))
        .config()
        .timeout_global(Some(Duration::from_secs(120)))
        .build()
        .send_json(body)
        .expect("hemera's voice");
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut reply.into_body().into_reader(), &mut bytes).unwrap();
    let (pcm, rate) = read_wav(&bytes).expect("a WAV");
    resample(&pcm, rate, RATE)
}

fn resample(pcm: &[i16], from: u32, to: u32) -> Vec<i16> {
    let n = (pcm.len() as u64 * to as u64 / from as u64) as usize;
    (0..n)
        .map(|i| {
            let x = i as f64 * from as f64 / to as f64;
            let (a, f) = (x.floor() as usize, x.fract());
            let s0 = pcm[a.min(pcm.len() - 1)] as f64;
            let s1 = pcm[(a + 1).min(pcm.len() - 1)] as f64;
            (s0 + (s1 - s0) * f) as i16
        })
        .collect()
}

/// A room's quiet: faint noise, never digital silence.
fn quiet(ms: u32, seed: &mut u32) -> Vec<i16> {
    (0..RATE * ms / 1000)
        .map(|_| {
            *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((*seed >> 16) as i16 % 40) as i16
        })
        .collect()
}

/// Dictate `phrases` into `focus`; what would be typed, in order.
fn dictate(focus: Description, phrases: &[&str]) -> Vec<(String, bool)> {
    let _ = env_logger::builder().is_test(true).filter_module("spatiand_voice", log::LevelFilter::Debug).try_init();
    let said: Vec<Vec<i16>> = phrases.iter().map(|p| say(p)).collect();
    let d = Dictation::start(settings(), focus, Default::default(), Vec::new());
    let feed = d.feeder();
    let mut seed = 11;
    let mut stream = quiet(600, &mut seed);
    for s in &said {
        stream.extend_from_slice(s);
        stream.extend(quiet(1200, &mut seed));
    }
    // In 10 ms pieces, at the microphone's pace, as the compositor will.
    for chunk in stream.chunks((RATE / 100) as usize) {
        feed.feed(chunk);
        std::thread::sleep(Duration::from_millis(2));
    }
    d.stop();
    let mut out = Vec::new();
    let until = Instant::now() + Duration::from_secs(60);
    'wait: while Instant::now() < until {
        for e in d.events() {
            match e {
                Event::Text { text, review, .. } => out.push((text, review)),
                Event::Trouble(why) => panic!("{why}"),
                Event::Done => break 'wait,
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    out
}

#[test]
#[ignore]
fn mixed_sentences_are_written_as_said() {
    let typed = dictate(
        Description { kind: "text".into(), app: "SpatiMesh".into(), title: "Notes".into(), ..Default::default() },
        &["Tolong cek lagi schedule-nya, terus kirim ke email aku ya.", "Restart Spatiand di Deck, terus coba scroll pakai left pad."],
    );
    println!("{typed:#?}");
    assert_eq!(typed.len(), 2);
    assert!(typed[0].0.contains("schedule"), "{}", typed[0].0);
    assert!(typed[0].0.contains("email"), "{}", typed[0].0);
    assert!(typed[1].0.contains("Spatiand"), "the word list: {}", typed[1].0);
    assert!(!typed[0].1 && !typed[1].1, "prose is typed straight away");
}

#[test]
#[ignore]
fn a_terminal_gets_commands() {
    let focus = Description {
        kind: "terminal".into(),
        app: "SpatiQuill".into(),
        title: "~/Documents/Linux/Spatiand".into(),
        directory: "~/Documents/Linux/Spatiand".into(),
        commands: vec!["git status".into(), "cargo build --release".into()],
        vocabulary: vec!["Cargo.toml".into(), "crates".into(), "docs".into(), "mac".into(), "android".into()],
        text: "paulus@darkphoenix Spatiand % git status\nOn branch master\nnothing to commit".into(),
        ..Default::default()
    };
    let typed = dictate(focus, &["l s slash e t c slash h t t p d", "git commit dash m quote fix scroll quote"]);
    println!("{typed:#?}");
    assert_eq!(typed.len(), 2);
    assert_eq!(typed[0].0, "ls /etc/httpd");
    assert_eq!(typed[1].0, "git commit -m \"fix scroll\"");
    assert!(typed.iter().all(|(_, review)| *review), "a terminal's text is shown first");
}

#[test]
#[ignore]
fn a_streamed_answer_calls_a_tool_and_speech_streams() {
    use spatiand_voice::chat::{converse, tool, Ask, Piece};
    use spatiand_voice::speech::{say, Voice};
    let hemera = spatiand_voice::Hemera::new(&settings().hemera);
    let ask = Ask {
        model: "neohorse-1:4b".into(),
        messages: vec![serde_json::json!({"role": "user", "content": "Tolong buka SpatiQuill"})],
        tools: vec![tool("open_app", "Open an application in the room", serde_json::json!({"name": {"type": "string"}}), &["name"])],
        max_tokens: 100,
        temperature: 0.2,
        thinking: false,
        effort: String::new(),
    };
    let mut pieces = 0;
    let answer = converse(&hemera, &ask, |_: &Piece| {
        pieces += 1;
        true
    })
    .unwrap();
    println!("{answer:#?}");
    assert_eq!(answer.calls.len(), 1);
    assert_eq!(answer.calls[0].name, "open_app");
    assert!(answer.calls[0].arguments.contains("SpatiQuill"));
    let mut samples = 0usize;
    let started = Instant::now();
    let mut first = None;
    say(&hemera, &Voice { model: "voxcpm2".into(), ..Default::default() }, "Siap, saya buka SpatiQuill.", |pcm| {
        first.get_or_insert(started.elapsed());
        samples += pcm.len();
        true
    })
    .unwrap();
    println!("speech: first sound after {:?}, {:.1} s of it", first, samples as f32 / 24_000.0);
    assert!(samples > 24_000 / 2);
}

#[test]
#[ignore]
fn an_answer_called_off_stops_at_once_and_hemera_is_free_for_the_next() {
    use spatiand_voice::chat::{converse, converse_until, Ask, Piece};
    use spatiand_voice::hemera::Cancel;
    let hemera = spatiand_voice::Hemera::new(&settings().hemera);
    let model = std::env::var("SPATIAND_TEST_MODEL").unwrap_or_else(|_| "neohorse-1:4b".into());
    let ask = |text: &str, max_tokens: u32| Ask {
        model: model.clone(),
        messages: vec![serde_json::json!({"role": "user", "content": text})],
        tools: Vec::new(),
        max_tokens,
        temperature: 0.0,
        thinking: false,
        effort: String::new(),
    };
    let now_ms = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis();
    // Loaded first, so that what is timed is answering, not loading.
    converse(&hemera, &ask("Say hello.", 10), |_: &Piece| true).unwrap();
    // A long answer, called off once it is well under way.
    let cancel = Cancel::new();
    let long = {
        let (hemera, ask, cancel) = (hemera.clone(), ask("Count from 1 to 3000, one number per line, nothing else.", 8000), cancel.clone());
        std::thread::spawn(move || {
            let mut pieces = 0;
            let answer = converse_until(&hemera, &ask, &cancel, |_: &Piece| {
                pieces += 1;
                true
            });
            (answer, pieces)
        })
    };
    std::thread::sleep(Duration::from_secs(3));
    let called_off = Instant::now();
    println!("calling off at {} ms", now_ms());
    cancel.cancel();
    let (answer, pieces) = long.join().unwrap();
    let answer = answer.unwrap();
    println!("called off after {pieces} pieces, {} characters; the call ended {:?} after", answer.text.len(), called_off.elapsed());
    assert!(answer.cut, "called off is cut");
    assert!(pieces > 20, "it was well under way: {pieces} pieces");
    assert!(called_off.elapsed() < Duration::from_secs(1), "{:?}", called_off.elapsed());
    // The next answer at once.
    std::thread::sleep(Duration::from_secs(4));
    let asked = Instant::now();
    println!("asking again at {} ms", now_ms());
    let mut first = None;
    converse(&hemera, &ask("Say hello.", 10), |_: &Piece| {
        first.get_or_insert(asked.elapsed());
        true
    })
    .unwrap();
    println!("the next answer's first piece after {first:?}; done at {} ms", now_ms());
    assert!(first.is_some_and(|f| f < Duration::from_secs(3)), "{first:?}");
}

/// Each role's thinking effort against a real hemera (2026-12-15), from the AI settings saved in
/// the folder `SPATIAND_APPS_CONFIG` names (a scratch one: its everyday model is asked at each
/// effort), and a model with only the switch (`SPATIAND_TEST_SWITCH_MODEL`, else `neohorse-1:4b`).
/// Tiny prompts; it starts no model that hemera has not up already only if both are up.
#[test]
#[ignore]
fn thinking_efforts_against_a_real_hemera() {
    use spatiand_voice::chat::{converse, Ask, Piece};
    use spatiand_voice::hemera::Message;
    let root = PathBuf::from(std::env::var_os("SPATIAND_APPS_CONFIG").expect("SPATIAND_APPS_CONFIG=<a scratch folder>"));
    let ai = spatiand_ai::AiSettings::load(&root.join("apps"));
    let hemera = spatiand_voice::Hemera::new(&ai.hemera);
    let model = ai.models.everyday.clone();
    println!("{model}: {:?}", hemera.thinking_of(&model));
    let ask = |model: &str, effort: &str, larger: bool| Ask {
        model: model.into(),
        messages: vec![serde_json::json!({"role": "user", "content": "What is 17 + 25? Answer with the number."})],
        tools: Vec::new(),
        max_tokens: 2048,
        temperature: 0.0,
        thinking: larger,
        effort: effort.into(),
    };
    let run = |model: &str, effort: &str, larger: bool| {
        let started = Instant::now();
        let answer = converse(&hemera, &ask(model, effort, larger), |_: &Piece| true).unwrap_or_else(|e| panic!("{model} at {effort:?}: {e}"));
        println!(
            "{model} effort {effort:?} (role thinks: {larger}): {:?}, {} characters of thinking, {:.1} s",
            answer.text.trim(),
            answer.thinking.chars().count(),
            started.elapsed().as_secs_f32()
        );
        answer
    };
    // The everyday role at the settings' effort, then at each the owner would choose.
    let off = run(&model, "off", false);
    assert!(off.thinking.is_empty() && off.text.contains("42"));
    for effort in ["low", "high"] {
        let a = run(&model, effort, false);
        assert!(!a.thinking.is_empty(), "{effort} thought");
        assert!(a.text.contains("42"));
    }
    // A word the model does not take, as a changed model leaves it: the role's own way, no error.
    let fallback = run(&model, "medium", false);
    assert!(fallback.thinking.is_empty());
    let larger_default = run(&model, "", true);
    assert!(!larger_default.thinking.is_empty(), "the larger role's Default thinks");
    // The clean-up, at the settings' effort ("off" in the scratch settings).
    let started = Instant::now();
    let cleaned = hemera
        .complete_thinking(&ai.models.cleanup, &[Message::system("Turn dictated speech into the exact text to type into a terminal. Output only that text."), Message::user("git status")], 160, Duration::from_secs(30), &ai.models.cleanup_effort)
        .unwrap();
    println!("clean-up with {} at {:?}: {cleaned:?} in {:.1} s", ai.models.cleanup, ai.models.cleanup_effort, started.elapsed().as_secs_f32());
    assert!(cleaned.contains("git status"));
    // A model with only the switch: off and on by it.
    let switch = std::env::var("SPATIAND_TEST_SWITCH_MODEL").unwrap_or_else(|_| "neohorse-1:4b".into());
    println!("{switch}: {:?}", hemera.thinking_of(&switch));
    assert!(run(&switch, "off", false).thinking.is_empty());
    assert!(!run(&switch, "on", false).thinking.is_empty());
    assert!(run(&switch, "xhigh", false).thinking.is_empty(), "a word it does not take: its role's way, not thinking");
}
