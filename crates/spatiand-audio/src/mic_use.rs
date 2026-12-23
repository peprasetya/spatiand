//! Whether another application is recording from the microphone, not muted.
//!
//! The owner, 2026-12-19: "Is spatiand/spatipal, can detect if one app using mic? ... It only
//! hear, even call pal name, when no app actively (not muted) using mic." In a call, what is
//! said is for the people in it, and the pal's name said there is not for the pal.
//!
//! On Linux an application records through a PipeWire stream (`Stream/Input/Audio`), whether it
//! speaks PipeWire or PulseAudio. The registry says when one comes and goes, each node says
//! when it runs (a stream paused by its application is not running) and its properties say
//! when it is muted in the system's mixer. All of it arrives as events on a connection of this
//! module's own: nothing is polled.
//!
//! **Not seen from here**: a mute inside the application that leaves its stream running and
//! records silence (a meeting's own mute button, in most of them). To the system that is an
//! application still recording.
//!
//! Left out: the room's own streams (dictation, the assistant's ears, a remote host's
//! microphone, a recording), streams that only measure a level (a mixer's meters), and streams
//! that record what is played rather than the microphone (a screen recording's sound). Of its
//! own, the room counts dictation's and a host's itself, as it knows them (`assist::MicTaken`),
//! the same on every platform.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use pipewire as pw;
use pw::spa;
use pw::types::ObjectType;

/// A stream recording, as far as it has said.
#[derive(Default)]
struct Recorder {
    name: String,
    running: bool,
    muted: bool,
}

/// Whether a node's properties are a recording stream of someone else's, from the microphone;
/// and its name to say.
fn theirs(props: &spa::utils::dict::DictRef) -> Option<String> {
    if props.get("media.class") != Some("Stream/Input/Audio") {
        return None;
    }
    let ours = ["node.name", "media.name", "node.description", "application.name"].iter().any(|k| props.get(k).is_some_and(|v| v.to_lowercase().starts_with("spatiand")));
    let meter = props.get("stream.monitor") == Some("true") || props.get("media.name") == Some("Peak detect");
    let played = props.get("stream.capture.sink") == Some("true");
    if ours || meter || played {
        return None;
    }
    let name = ["application.name", "node.description", "node.name"].iter().find_map(|k| props.get(k).filter(|v| !v.is_empty()));
    Some(name.unwrap_or("an application").to_string())
}

/// Whether a Props parameter says the stream is muted, if it says.
fn muted(pod: &spa::pod::Pod) -> Option<bool> {
    let (_, value) = spa::pod::deserialize::PodDeserializer::deserialize_any_from(pod.as_bytes()).ok()?;
    let spa::pod::Value::Object(object) = value else { return None };
    object.properties.iter().find(|p| p.key == spa::sys::SPA_PROP_mute).and_then(|p| match p.value {
        spa::pod::Value::Bool(b) => Some(b),
        _ => None,
    })
}

/// Watch for other applications recording, on a thread of its own: `changed` is told the name
/// of one that records unmuted, or None when none does, each time that changes -- and once at
/// the start. Runs for as long as the process does; if PipeWire is not there, it says so in
/// the log and `changed` is never called.
///
/// **PipeWire started again** -- its service restarted, an update -- breaks the connection, and
/// with it every event this watched by: the assistant went on hearing a call begun after it,
/// unwarned (the review of 2026-12-22). So it is connected to again at once, and while PipeWire
/// is not back, after pauses that grow to half a minute, for two minutes; only after it went,
/// never while it runs. What was last said is kept: PipeWire back is no news by itself.
pub fn watch(changed: impl Fn(Option<String>) + Send + 'static) {
    let started = std::thread::Builder::new().name("mic-use".into()).spawn(move || {
        pw::init();
        let changed: Rc<dyn Fn(Option<String>)> = Rc::new(changed);
        let last: Rc<RefCell<Option<Option<String>>>> = Rc::new(RefCell::new(None));
        // Whether a connection has worked: until one has, PipeWire is not there to wait for.
        let mut worked = false;
        let mut waited = Duration::ZERO;
        let mut wait = Duration::from_secs(1);
        loop {
            match run(changed.clone(), last.clone()) {
                Ok(()) => {
                    log::info!("microphone use: PipeWire's connection broke (it stopped or was started again): connecting again");
                    (worked, waited, wait) = (true, Duration::ZERO, Duration::from_secs(1));
                }
                Err(why) if !worked || waited >= GIVE_UP => {
                    log::warn!("microphone use: not watched ({why})");
                    return;
                }
                Err(why) => {
                    log::info!("microphone use: PipeWire is not back ({why}): again in {} s", wait.as_secs());
                    std::thread::sleep(wait);
                    waited += wait;
                    wait = (wait * 2).min(Duration::from_secs(30));
                }
            }
        }
    });
    if let Err(why) = started {
        log::warn!("microphone use: not watched ({why})");
    }
}

/// How long PipeWire gone is waited for before the watching gives up.
const GIVE_UP: Duration = Duration::from_secs(120);

/// Watch over one connection to PipeWire: `Ok` when it broke, `Err` when it could not be made.
fn run(changed: Rc<dyn Fn(Option<String>)>, last: Rc<RefCell<Option<Option<String>>>>) -> Result<(), Box<dyn std::error::Error>> {
    let mainloop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&mainloop, None)?;
    let core = context.connect_rc(None)?;
    let registry = core.get_registry_rc()?;
    log::info!("microphone use: watching PipeWire's recordings");
    let recorders: Rc<RefCell<HashMap<u32, Recorder>>> = Rc::new(RefCell::new(HashMap::new()));
    // What is bound to each, kept so that its events come: the node and its listener.
    let bound: Rc<RefCell<HashMap<u32, (pw::node::Node, pw::node::NodeListener)>>> = Rc::new(RefCell::new(HashMap::new()));
    let tell = {
        let (recorders, last, changed) = (recorders.clone(), last.clone(), changed.clone());
        Rc::new(move || {
            let now = {
                let all = recorders.borrow();
                let mut names: Vec<&String> = all.values().filter(|r| r.running && !r.muted).map(|r| &r.name).collect();
                names.sort();
                names.first().map(|n| n.to_string())
            };
            if last.borrow().as_ref() != Some(&now) {
                *last.borrow_mut() = Some(now.clone());
                changed(now);
            }
        })
    };
    let weak = registry.downgrade();
    let _listener = registry
        .add_listener_local()
        .global({
            let (recorders, bound, tell) = (recorders.clone(), bound.clone(), tell.clone());
            move |global| {
                if global.type_ != ObjectType::Node {
                    return;
                }
                let Some(name) = global.props.and_then(theirs) else { return };
                let Some(registry) = weak.upgrade() else { return };
                let Ok(node) = registry.bind::<pw::node::Node, _>(global) else { return };
                let id = global.id;
                recorders.borrow_mut().insert(id, Recorder { name, ..Default::default() });
                let listener = node
                    .add_listener_local()
                    .info({
                        let (recorders, tell) = (recorders.clone(), tell.clone());
                        move |info| {
                            // Each says only what changed (its mask): the properties in
                            // full, where one of the room's own or a meter that the
                            // registry's few did not say is let go; and whether it runs.
                            let mask = info.change_mask();
                            let still = !mask.contains(pw::node::NodeChangeMask::PROPS) || info.props().map(|p| theirs(p).is_some()).unwrap_or(true);
                            {
                                let mut all = recorders.borrow_mut();
                                if !still {
                                    all.remove(&id);
                                } else if let (Some(r), true) = (all.get_mut(&id), mask.contains(pw::node::NodeChangeMask::STATE)) {
                                    r.running = matches!(info.state(), pw::node::NodeState::Running);
                                }
                            }
                            tell();
                        }
                    })
                    .param({
                        let (recorders, tell) = (recorders.clone(), tell.clone());
                        move |_, kind, _, _, pod| {
                            if kind != spa::param::ParamType::Props {
                                return;
                            }
                            if let (Some(is), Some(r)) = (pod.and_then(muted), recorders.borrow_mut().get_mut(&id)) {
                                r.muted = is;
                            }
                            tell();
                        }
                    })
                    .register();
                node.subscribe_params(&[spa::param::ParamType::Props]);
                bound.borrow_mut().insert(id, (node, listener));
            }
        })
        .global_remove({
            let (recorders, bound, tell) = (recorders.clone(), bound.clone(), tell.clone());
            move |id| {
                bound.borrow_mut().remove(&id);
                if recorders.borrow_mut().remove(&id).is_some() {
                    tell();
                }
            }
        })
        .register();
    // Said once at the start, when what is there has been heard: nobody, unless told since.
    let pending = core.sync(0)?;
    let ended = mainloop.downgrade();
    let _core = core
        .add_listener_local()
        .done({
            let tell = tell.clone();
            move |id, seq| {
                if id == pw::core::PW_ID_CORE && seq == pending {
                    tell();
                }
            }
        })
        // The connection itself broke (`-EPIPE` on the core): this one is over.
        .error(move |id, _, res, message| {
            if id == pw::core::PW_ID_CORE && std::io::Error::from_raw_os_error(-res).kind() == std::io::ErrorKind::BrokenPipe {
                log::debug!("microphone use: {message}");
                if let Some(mainloop) = ended.upgrade() {
                    mainloop.quit();
                }
            }
        })
        .register();
    mainloop.run();
    Ok(())
}
