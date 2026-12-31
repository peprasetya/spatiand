//! A task that waited for somebody in the room is begun once the settings of the device that comes
//! are in step with the host's, not the moment it says hello. (A program of its own: SpatiPal's
//! folder is the process's, and every session in it would take the task.)

use std::path::Path;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use spatiand_stream::side::{Event, Side, Sides};
use spatiand_stream::{ConfigFile, ConfigSync, Identity};
use spatipal_core::brain::testing::stand_in;
use spatipal_core::link::{Down, Up};
use spatipal_core::store;
use spatipal_host::{Member, Minder};

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64
}

/// A made-up model that answers "Done." and keeps what it was asked.
fn model() -> (String, Arc<Mutex<Vec<String>>>) {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let kept = asked.clone();
    let server = stand_in(move |body| {
        kept.lock().unwrap().push(body.to_string());
        vec![(0, "Done.".into())]
    });
    (server, asked)
}

fn ai(hemera: &str) -> String {
    format!(r#"{{"hemera": "{hemera}", "models": {{"everyday": "a-small-model", "larger": ""}}}}"#)
}

/// Two tasks that wait for the room, the second of them done or not.
fn tasks(second_done: bool) -> String {
    let due = now_ms() / 1000 - 60;
    format!(
        r#"[{{"id": 8, "text": "open the terminal", "task": "Look at the first thing.", "due": {due}, "done": false, "state": "needs room"}},
            {{"id": 9, "text": "send the letter", "task": "Send the second thing.", "due": {due}, "done": {second_done}, "state": "needs room"}}]"#
    )
}

/// The device answers its room's questions with nothing, for this long or until `is`.
fn tend(sides: &Sides, events: &Receiver<Event>, time: Duration, is: impl Fn() -> bool) {
    let until = Instant::now() + time;
    while Instant::now() < until && !is() {
        if let Ok(Event::Said { link, said: Side::Pal(json), .. }) = events.recv_timeout(Duration::from_millis(50)) {
            if let Ok(Down::Room { id, .. }) = serde_json::from_str::<Down>(&json) {
                sides.say(link, Side::Pal(serde_json::to_string(&Up::Room { id, answer: "{}".into() }).unwrap()));
            }
        }
    }
}

#[test]
fn a_task_that_waited_for_the_room_begins_once_the_devices_settings_are_here() {
    let folder = std::env::current_exe().unwrap().with_extension(format!("settings-first-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let shared = folder.join("apps");
    std::fs::create_dir_all(shared.join("assistant")).unwrap();
    store::keep_in(shared.clone());
    // The host as the device left it: another model, and both tasks to do. They changed on the device
    // since -- or on another host of theirs, which it was with meanwhile: the second is done.
    let (before, asked_before) = model();
    let (since, asked_since) = model();
    let write = |path: &Path, text: &str| std::fs::write(path, text).unwrap();
    write(&shared.join("ai.json"), &ai(&before));
    write(&shared.join("assistant/reminders.json"), &tasks(false));

    let host = Identity::new().unwrap();
    let sync = Arc::new(Mutex::new(spatiand_sync::Sync::open(shared.clone(), folder.join("local"))));
    let minder = Minder::start(&host, "alder", "127.0.0.1:0".parse().unwrap(), sync, &shared).unwrap();
    let device = Identity::new().unwrap();
    minder.set_members(&[Member { fingerprint: device.fingerprint(), address: String::new() }]);
    std::thread::sleep(Duration::from_millis(1200));
    let (sides, events) = Sides::start(&device, "deck", None, || {}).unwrap();
    sides.dial(host.fingerprint(), &format!("127.0.0.1:{}", minder.listening().unwrap().port() - 1));
    let link = loop {
        if let Event::Linked { link, .. } = events.recv_timeout(Duration::from_secs(15)).expect("linked") {
            break link;
        }
    };
    // It says what files it has and that it is here, and its files are slow to come.
    let at = now_ms();
    let file = |path: &str| ConfigFile { path: path.into(), modified_ms: at, hash: 1, deleted: false };
    sides.say(link, Side::Sync(ConfigSync::Manifest { files: vec![file("ai.json"), file("assistant/reminders.json")], reads_changes: true }));
    sides.say(link, Side::Pal(serde_json::to_string(&Up::Hello { name: "deck".into(), glasses: true, can: Vec::new(), utc_offset: None }).unwrap()));
    tend(&sides, &events, Duration::from_secs(2), || !asked_before.lock().unwrap().is_empty());
    let early = asked_before.lock().unwrap().clone();
    assert!(early.is_empty(), "begun before the device's settings were here, of the model the host had: {early:?}");
    // One come is not all.
    sides.say(link, Side::Sync(ConfigSync::File { path: "ai.json".into(), modified_ms: at, bytes: Some(ai(&since).into_bytes()) }));
    tend(&sides, &events, Duration::from_secs(1), || !asked_since.lock().unwrap().is_empty());
    assert!(asked_since.lock().unwrap().is_empty(), "begun before the list of tasks was here");
    // Here: the first is done, of the model the device's settings name, and the second -- done since -- not.
    sides.say(link, Side::Sync(ConfigSync::File { path: "assistant/reminders.json".into(), modified_ms: at, bytes: Some(tasks(true).into_bytes()) }));
    let done = || store::reminders().iter().any(|r| r.id == 8 && r.done);
    tend(&sides, &events, Duration::from_secs(15), done);
    assert!(done(), "the task that waited is not done: {:?}", store::reminders());
    tend(&sides, &events, Duration::from_secs(1), || false);
    let asked = asked_since.lock().unwrap().join("\n");
    assert!(asked.contains("Look at the first thing.") && !asked.contains("Send the second thing."), "{asked}");
    assert!(asked_before.lock().unwrap().is_empty(), "the model from before was asked");

    // A device whose file does not come -- gone there meanwhile -- keeps nothing waiting once the
    // buddy does something there.
    let other = Identity::new().unwrap();
    minder.set_members(&[Member { fingerprint: other.fingerprint(), address: String::new() }]);
    // (The deck is let go of by that: nobody is there as the task is set.)
    std::thread::sleep(Duration::from_millis(1000));
    write(&shared.join("assistant/reminders.json"), &tasks(false).replace("the first thing", "the third thing").replace("\"id\": 8", "\"id\": 10"));
    let (sides, events) = Sides::start(&other, "phone", None, || {}).unwrap();
    sides.dial(host.fingerprint(), &format!("127.0.0.1:{}", minder.listening().unwrap().port() - 1));
    let link = loop {
        if let Event::Linked { link, .. } = events.recv_timeout(Duration::from_secs(15)).expect("linked") {
            break link;
        }
    };
    sides.say(link, Side::Sync(ConfigSync::Manifest { files: vec![ConfigFile { modified_ms: now_ms() + 1000, ..file("ai.json") }], reads_changes: true }));
    sides.say(link, Side::Pal(serde_json::to_string(&Up::Hello { name: "phone".into(), glasses: true, can: Vec::new(), utc_offset: None }).unwrap()));
    let third = || asked_since.lock().unwrap().iter().any(|a| a.contains("the third thing"));
    tend(&sides, &events, Duration::from_secs(1), third);
    assert!(!third(), "begun while its settings were still to come");
    sides.say(link, Side::Pal(serde_json::to_string(&Up::Here { glasses: true, utc_offset: None }).unwrap()));
    tend(&sides, &events, Duration::from_secs(15), third);
    assert!(third(), "a file that does not come keeps the task from being done");
    minder.stop();
    let _ = std::fs::remove_dir_all(&folder);
}
