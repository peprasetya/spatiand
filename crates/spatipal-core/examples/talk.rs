//! A conversation with SpatiPal's mind as it is in the product -- its brain, its tools, the
//! services set up -- in a made-up room, for measuring with a real model (tools/service-tools.py).
//!
//!     talk <conversations.json>
//!
//! The file: `[{"name": "...", "yes": "yes", "turns": ["any new mail from Lena?", ...]}, ...]`. Each
//! turn is asked when the one before has ended; what is held for a yes is answered `yes`. A line
//! of JSON for each turn on standard output: what was asked, the calls, what was held, the
//! answer, how long it took -- to the larger model's being handed it (`handed`), to its first
//! thought (`thought`), to the first words (`first`) and to the end (`seconds`), in seconds from
//! the turn's being asked -- and what the mind logged of it, each line after its time in the turn
//! (the tokens read among it).
//!
//! `HEMERA`, `SPATIPAL_MODEL`: whom to ask. `TALK_NAME`: the pal's name (Spati's by default) -- a
//! made-up one for each run, and its system text shares nothing with another run's: the server
//! reads each model's first request afresh, as it would a new pal's. **`SPATIAND_APPS_CONFIG` and
//! `HOME` must be a test's own**: the services, reminders and files are those (it will not run
//! without the first).
//! `TALK_SEEN=<PNG>:<PNG>:<PNG>`: the letter as the buddy sees it, once something was typed into it,
//! and the window of an application opened. Nothing is made by hemera but words: a picture asked
//! for is said to be begun, and is not.

use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use serde_json::{json, Value};
use spatipal_core::brain::{Brain, Told, Turn};
use spatipal_core::speak::Voice;
use spatipal_core::store::{self, Said, Settings};
use spatipal_core::tools::Room;

/// What the mind logged, and when.
static LOGGED: Mutex<Vec<(Instant, String)>> = Mutex::new(Vec::new());

/// What the mind logged since it was last taken, each line after its time from `since`.
fn logged(since: Instant) -> Vec<String> {
    std::mem::take(&mut *LOGGED.lock().unwrap()).into_iter().map(|(at, line)| format!("{:.2} {line}", at.saturating_duration_since(since).as_secs_f32())).collect()
}

struct Kept;

impl log::Log for Kept {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, record: &log::Record) {
        if record.level() <= log::Level::Info && record.target().starts_with("spatipal") {
            LOGGED.lock().unwrap().push((Instant::now(), record.args().to_string()));
        }
    }
    fn flush(&self) {}
}

/// The room: SpatiQuill with a letter in front of the buddy, and what is asked of it done -- an
/// application opened is a window more, what is typed is in the letter.
fn room(seen: Vec<String>) -> Room {
    let (ask, asks) = channel::<(String, Sender<String>)>();
    std::thread::spawn(move || {
        let (mut opened, mut typed) = (Vec::<String>::new(), String::new());
        for (asked, reply) in asks {
            let asked: Value = serde_json::from_str(&asked).unwrap_or_default();
            let quill = "id.prasetya.spatiand.spatiquill";
            let answer = match asked["do"].as_str().unwrap_or_default() {
                "windows" => {
                    let mut windows = vec![
                        json!({"window": 1, "app": "id.prasetya.spatiand.spatipal", "title": "Spati", "own": true, "size": [900, 700]}),
                        json!({"window": 3, "app": quill, "title": "letter.txt", "focused": true, "size": [1200, 800]}),
                    ];
                    windows.extend(opened.iter().enumerate().map(|(n, app)| json!({"window": 5 + n, "app": app, "title": app, "size": [1200, 800]})));
                    json!({"windows": windows})
                }
                "type" => {
                    typed.push_str(asked["text"].as_str().unwrap_or_default());
                    json!({"done": "type", "window": 3})
                }
                "seen" => {
                    // (An application opened comes before the buddy, as in the room.)
                    let of = asked["window"].as_u64().unwrap_or(if opened.is_empty() { 3 } else { 4 + opened.len() as u64 });
                    let (app, title) = opened.get(of.saturating_sub(5) as usize).filter(|_| of > 4).map_or((quill.to_string(), "letter.txt"), |app: &String| (app.clone(), app.as_str()));
                    let mut looking = json!({"window": of, "app": app, "title": title, "in_view": true, "part": [0.0, 1.0, 0.0, 1.0]});
                    if let (Some(seen), true) = (seen.get(if of > 4 { 2 } else { usize::from(!typed.is_empty()) }), asked["picture"] == true || asked.get("largest").is_some() && asked.get("picture").is_none()) {
                        looking["png"] = json!(seen);
                    }
                    json!({"flat": false, "looking_at": looking, "others": []})
                }
                "target" => json!({"window": 3}),
                "describe" => json!({"window": 3, "text": format!("Dear neighbour,\nthank you for watering the plants.\n{typed}")}),
                "apps" => json!({"apps": ["SpatiQuill", "SpatiMesh", "SpatiReel", "SpatiLoupe", "SpatiShelf", "SpatiKey"]}),
                "open_app" => {
                    opened.push(asked["name"].as_str().unwrap_or_default().to_string());
                    json!({"opened": asked["name"], "window": 4 + opened.len()})
                }
                "file" => {
                    let mut answer = spatipal_core::files::here(&asked["with"]);
                    if let Some(answer) = answer.as_object_mut() {
                        answer.remove("open");
                    }
                    answer
                }
                "make" => json!({"content": "Begun: it takes about a minute. The buddy is shown it when it is ready."}),
                // Yes to what it is about to do; anything else it can find out by itself.
                "ask_buddy" => match asked.pointer("/with/choices/0").and_then(Value::as_str) {
                    Some(yes @ ("Yes" | "Ya")) => json!({"answer": yes}),
                    _ => json!({"answer": "I don't know. Look it up yourself, please."}),
                },
                "self" => json!({"error": "nobody can see you now"}),
                what => json!({"done": what}),
            };
            let _ = reply.send(answer.to_string());
        }
    });
    Room { ask, wake: Arc::new(|| {}), clock: Default::default(), pal: String::new(), stopped: None }
}

/// The account's own home folder, as the system has it (not `$HOME`).
fn real_home() -> Option<std::path::PathBuf> {
    // SAFETY: getpwuid's answer is read at once, on this one thread, before anything else asks.
    unsafe {
        let entry = libc::getpwuid(libc::getuid());
        (!entry.is_null() && !(*entry).pw_dir.is_null()).then(|| std::path::PathBuf::from(std::ffi::CStr::from_ptr((*entry).pw_dir).to_string_lossy().into_owned()))
    }
}

fn main() {
    let started = Instant::now();
    let file = std::env::args().nth(1).expect("talk <conversations.json>");
    assert!(std::env::var_os("SPATIAND_APPS_CONFIG").is_some(), "SPATIAND_APPS_CONFIG names a folder of the test's own");
    // **`HOME` a test's own too** (the review of 444043b9): the file tools act on it, and keep
    // the model only from the Spatiand folder that SPATIAND_APPS_CONFIG names -- the account's
    // own, with its sign-ins, would have been read and written as any other folder.
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from).expect("HOME names a folder of the test's own");
    let real = |path: &std::path::Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let own = real(&real_home().expect("the account's home folder"));
    assert!(!own.starts_with(real(&home)), "HOME ({}) is the account's own home folder, or holds it: give it a folder of the test's own", home.display());
    let _ = log::set_logger(&Kept).map(|()| log::set_max_level(log::LevelFilter::Info));
    let conversations: Vec<Value> = serde_json::from_slice(&std::fs::read(file).expect("the conversations")).expect("JSON");
    let mut ai = spatiand_ai::AiSettings { hemera: std::env::var("HEMERA").expect("HEMERA"), ..Default::default() };
    let model = std::env::var("SPATIPAL_MODEL").unwrap_or_else(|_| "qwen4:magnitude".into());
    (ai.models.everyday, ai.models.larger) = (model.clone(), model);
    let mut settings = Settings::default();
    if let Ok(name) = std::env::var("TALK_NAME") {
        settings.name = name;
    }
    let pack = spatipal_core::pack::Pack::built_in(&settings);
    let appearance = pack.tool().map(|tool| json!([tool, spatipal_core::moves::tool()]));
    spatipal_core::mcp::refresh();
    let theirs = spatipal_core::mcp::tools();
    println!("{}", json!({"services": spatipal_core::mcp::shown().iter().map(|s| json!([s.name, s.tools, s.trouble])).collect::<Vec<_>>(), "offered": theirs.len(), "characters": Value::Array(theirs.clone()).to_string().chars().count(), "tools": theirs, "all": spatipal_core::tools::all(true, appearance.as_ref()), "log": logged(started)}));

    let seen = std::env::var("TALK_SEEN").unwrap_or_default();
    let seen = seen.split(':').filter(|png| !png.is_empty()).map(|png| base64::engine::general_purpose::STANDARD.encode(std::fs::read(png).expect("TALK_SEEN"))).collect();
    let (tell, told) = channel();
    let brain = Brain::start(room(seen), Voice::silent(), tell);
    for (n, conversation) in conversations.iter().enumerate() {
        let name = conversation["name"].as_str().unwrap_or_default();
        let yes = conversation["yes"].as_str().unwrap_or("yes");
        let mut history: Vec<Said> = Vec::new();
        let mut waits = false;
        for (at, asked) in conversation["turns"].as_array().into_iter().flatten().filter_map(Value::as_str).enumerate() {
            let mut say = asked.to_string();
            // (Three yeses to one request at the most: a label found, then given, then more.)
            for again in 0..4 {
                let began = Instant::now();
                let turn = Turn {
                    number: 0,
                    chat: format!("talk-{n}"),
                    text: say.clone(),
                    history: history.clone(),
                    look: false,
                    settings: settings.clone(),
                    ai: ai.clone(),
                    appearance: appearance.clone(),
                    looks: pack.note(),
                    ended: None,
                    may_agree: waits,
                    unattended: false,
                    own: false,
                    route: None,
                };
                history.push(Said { role: "user".into(), text: say.clone(), at: store::now(), ..Default::default() });
                let number = brain.ask(turn).expect("the brain is there");
                let (mut held, mut first, mut said, mut trouble) = (Vec::new(), None, None, None);
                let (mut handed, mut thought) = (None, None);
                while let Ok((of, told)) = told.recv_timeout(Duration::from_secs(300)) {
                    if of != number {
                        continue;
                    }
                    match told {
                        Told::Text(_) => {
                            first.get_or_insert(began.elapsed().as_secs_f32());
                        }
                        Told::HandedOver(_) => {
                            handed.get_or_insert(began.elapsed().as_secs_f32());
                        }
                        Told::Thinking(_) => {
                            thought.get_or_insert(began.elapsed().as_secs_f32());
                        }
                        Told::Held(what) => held = what,
                        Told::Done(answer) => {
                            said = Some(answer);
                            break;
                        }
                        Told::Trouble(why) => {
                            trouble = Some(why);
                            break;
                        }
                        _ => {}
                    }
                }
                waits = !held.is_empty();
                let calls: Vec<Value> = said.iter().flat_map(|s: &Said| &s.calls).map(|c| json!({"name": c.name, "arguments": c.arguments, "answer": c.answer})).collect();
                println!(
                    "{}",
                    json!({"conversation": name, "turn": at, "yes": again > 0, "say": say, "calls": calls, "held": held, "text": said.as_ref().map(|s| s.text.clone()), "trouble": trouble, "handed": handed, "thought": thought, "first": first, "seconds": began.elapsed().as_secs_f32(), "log": logged(began)})
                );
                if let Some(said) = said {
                    history.push(said);
                }
                if !waits || again == 3 {
                    waits = false;
                    break;
                }
                say = yes.to_string();
            }
        }
    }
}
