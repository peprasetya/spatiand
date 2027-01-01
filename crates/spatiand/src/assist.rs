//! The room's side of its assistant (`spatiand_assist_v1`; `docs/ai-integrations.md`).
//!
//! The assistant is one of Spatiand's own programs, and asks here what is in the room and does
//! what it was asked to there: lists the windows and the applications, sees what the buddy sees
//! (`seen`: the window looked at as it is shown, cropped to the part in view, and the view), reads
//! a window (its own account of itself, or a picture of it), points, clicks, scrolls and types on a window as the
//! buddy would, and hands the shell what only the shell does -- opening an application,
//! focusing, hiding, pinning or closing a window, recentring.
//!
//! **Refused to all but the assistant.** Every client can bind the global, and every question is
//! answered with an error until the client has said the session's key, which the room gives to
//! the assistant's process alone when it starts it ([`key`]).
//!
//! Questions arrive while the protocol is being dispatched, where only the room's state is to
//! hand; they wait in a queue and the backend answers them each frame with [`serve`], where the
//! renderer, the windows as drawn and the shell are -- in every state the room is in, as it can
//! be there ([`Shown`]): none waits for a state to pass.

use std::os::fd::OwnedFd;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{json, Value};
use smithay::reexports::wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource};
use spatiand_proto::server::spatiand_assist_v1::{self, SpatiandAssistV1};
use spatiand_shell::ShellEvent;

use crate::state::Spatiand;

/// The session's key: what the assistant says to be listened to. Made once, from the process's
/// own randomness, and never written anywhere but the assistant's environment.
pub fn key() -> &'static str {
    static KEY: OnceLock<String> = OnceLock::new();
    KEY.get_or_init(|| {
        use std::hash::{BuildHasher, Hasher};
        let mut out = String::new();
        for i in 0..2u64 {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u64(i);
            h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
            h.write_u32(std::process::id());
            out.push_str(&format!("{:016x}", h.finish()));
        }
        out
    })
}

/// A question, waiting for the backend to answer it.
pub struct Asked {
    pub what: Value,
    answer: OwnedFd,
}

impl Asked {
    /// Answer, and close: written on a thread of its own, because a big answer (a picture) fills
    /// a pipe and waits for the assistant to read it.
    pub fn answer(self, value: Value) {
        let text = value.to_string();
        let fd = self.answer;
        std::thread::spawn(move || {
            let mut file = std::fs::File::from(fd);
            let _ = std::io::Write::write_all(&mut file, text.as_bytes());
        });
    }

    fn refuse(self, why: &str) {
        self.answer(json!({ "error": why }));
    }

    /// A question as a test makes one, its answer written into `answer`.
    #[cfg(test)]
    pub fn for_test(what: Value, answer: OwnedFd) -> Asked {
        Asked { what, answer }
    }

    fn get(&self, key: &str) -> Option<&Value> {
        self.what.get(key)
    }

    fn str(&self, key: &str) -> &str {
        self.get(key).and_then(Value::as_str).unwrap_or_default()
    }

    fn number(&self, key: &str) -> Option<f64> {
        self.get(key).and_then(Value::as_f64)
    }
}

static ASKED: Mutex<Vec<Asked>> = Mutex::new(Vec::new());

/// Questions behind a long one still being read (`ask_long`), in the order they were asked: a
/// place per question, filled when it is whole. Empty unless a long one is being read.
static IN_LINE: Mutex<std::collections::VecDeque<(u64, Option<Asked>)>> = Mutex::new(std::collections::VecDeque::new());
static PLACES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A question asked: taken at once, or in its place behind a long one being read.
fn asked(asked: Asked) {
    let mut line = IN_LINE.lock().unwrap();
    if line.is_empty() {
        ASKED.lock().unwrap().push(asked);
    } else {
        line.push_back((PLACES.fetch_add(1, Ordering::Relaxed), Some(asked)));
    }
}

/// A long question: its place kept while it is read on a thread of its own (the assistant
/// writes it as the room reads), then it and what was asked after it are taken in their order.
/// More than this is no question: refused.
const LONG_MOST: u64 = 64 << 20;

fn asked_long(question: OwnedFd, answer: OwnedFd) {
    let place = PLACES.fetch_add(1, Ordering::Relaxed);
    IN_LINE.lock().unwrap().push_back((place, None));
    std::thread::spawn(move || {
        let mut text = String::new();
        let read = std::io::Read::read_to_string(&mut std::io::Read::take(std::fs::File::from(question), LONG_MOST + 1), &mut text);
        let asked = Asked { what: serde_json::from_str(&text).unwrap_or(Value::Null), answer };
        let mut line = IN_LINE.lock().unwrap();
        let ok = read.is_ok() && (text.len() as u64) <= LONG_MOST && asked.what.is_object();
        let mut refused = None;
        match line.iter().position(|(at, _)| *at == place) {
            Some(i) if ok => line[i].1 = Some(asked),
            Some(i) => {
                line.remove(i);
                refused = Some(asked);
            }
            None => refused = Some(asked),
        }
        // Those at the front that are whole, in their order.
        let mut ready = ASKED.lock().unwrap();
        while line.front().is_some_and(|(_, asked)| asked.is_some()) {
            ready.extend(line.pop_front().and_then(|(_, asked)| asked));
        }
        drop((ready, line));
        if let Some(asked) = refused {
            asked.refuse("a long question is a JSON object, read to its end");
        }
        // Read: for a loop asleep with no room on show to answer it and what waited behind it.
        crate::wake::room();
    });
}

/// Closes asked for and not yet answered: the question, the window, and when it was asked. A
/// close is a request to the window (`xdg_toplevel.close`), which may ask something first or
/// refuse -- SpatiQuill asks "Close this window?" while a program runs in it -- so it is answered
/// once the window has gone, or, still there after [`CLOSE_WAIT`], as asked and still open.
/// Answered "done" the moment it was asked, the assistant said "Done." of a window still there.
static CLOSING: Mutex<Vec<(Asked, usize, std::time::Instant)>> = Mutex::new(Vec::new());

/// How long a window asked to close is given before the assistant is told it is still open.
const CLOSE_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// The assistant's resources, to be told what happens.
static LISTENERS: Mutex<Vec<SpatiandAssistV1>> = Mutex::new(Vec::new());

/// The assistant's own connection: its windows are its own, never what it acts on unasked.
static ASSISTANT: Mutex<Option<smithay::reexports::wayland_server::backend::ClientId>> = Mutex::new(None);

/// Whether a window is the assistant's own (its chat window): what its figure stands beside
/// (`crate::avatar`).
pub fn is_own(window: &smithay::desktop::Window) -> bool {
    let Some(assistant) = ASSISTANT.lock().unwrap().clone() else { return false };
    window.toplevel().and_then(|t| t.wl_surface().client()).is_some_and(|c| c.id() == assistant)
}

/// SpatiKey's application id: its windows show passwords, codes and the recovery code.
const SPATIKEY_APP_ID: &str = "id.prasetya.spatiand.spatikey";

/// **What the assistant never sees** -- no picture of it goes to the model server, nor its title,
/// nor its own account of itself, and a picture of the whole view is not taken while it is in
/// view: SpatiKey's windows (a password revealed, the recovery code), and SpatiMesh's window that
/// asks for a profile's PIN or password, or sets one (its titles, from Chromium patch 0012:
/// "<profile> is locked", "What opens <profile>"). By application id, here or from a host
/// (`remote.<host>.<id>`). (No client can mark a window of its own so yet: `spatiand_xr_v1` has
/// no such request; one would be the proper way for any other application with secrets.)
fn secret_by(app: &str, title: &str) -> bool {
    let is = |id: &str| app == id || app.ends_with(&format!(".{id}"));
    if is(SPATIKEY_APP_ID) {
        return true;
    }
    // A host's window has its host's name after its title (`remote::session::window_title`):
    // "Work is locked — deck". Taken widely there: what is wrongly kept from it is one window not seen.
    let locked = title.ends_with(" is locked") || (app.starts_with("remote.") && title.contains(" is locked — "));
    is(crate::audio::CHROMIUM_APP_ID) && (locked || title.starts_with("What opens "))
}

/// What it may not see ([`secret_by`]): the window, or a window shown inside one of its places
/// (`crate::embed`) -- drawn in its picture and in the view as part of it, so that a SpatiMesh
/// asking for a profile's PIN inside a viewer's window is as secret there as in a window of its
/// own. Fails closed: a window in a place whose own window is not found is taken to be one.
fn secret(state: &Spatiand, window: &smithay::desktop::Window) -> bool {
    use smithay::wayland::seat::WaylandFocus;
    let named = |w: &smithay::desktop::Window| (state.app_id_of(w).unwrap_or_default(), state.title_of(w).unwrap_or_default());
    let insides: Vec<Option<(String, String)>> = window
        .wl_surface()
        .map(|host| {
            crate::embed::guests_of(state, &host)
                .into_iter()
                .map(|(_, guest)| state.space.elements().find(|w| w.wl_surface().is_some_and(|s| *s == guest)).map(named))
                .collect()
        })
        .unwrap_or_default();
    let (app, title) = named(window);
    secret_among(&app, &title, &insides)
}

/// [`secret`] by names: a window's application and title, and those of the windows in its places
/// (`None` for one not found).
fn secret_among(app: &str, title: &str, insides: &[Option<(String, String)>]) -> bool {
    secret_by(app, title) || insides.iter().any(|inside| inside.as_ref().is_none_or(|(app, title)| secret_by(app, title)))
}

/// What the assistant is told instead of what it may not see.
const NOT_SEEN: &str = "that window is SpatiKey's or asks for a profile's PIN or password: it is never shown to the assistant";

/// What it is told when it would work such a window -- type, press keys, click, scroll or drag in
/// it. Not seen, it was still worked: clicked blind, or typed into by a model a page's words had
/// steered (a security review, 2026-12-04). The buddy works it themselves.
const NOT_WORKED: &str = "that window is SpatiKey's or asks for a profile's PIN or password: the assistant does not type, press keys or click in it";

/// What it is told when it would point, click, scroll or drag while the buddy holds a press down:
/// until it is let go, all of it goes to the window the press began in (`serve`).
const PRESS_HELD: &str = "the buddy is holding a press down: nothing is pointed at, pressed or scrolled in a window until it is let go";
const VIEW_NOT_SEEN: &str = "a password, a PIN or a code is on show in the view (SpatiKey, a locked profile, the Touch ID card or a pairing code): no picture of the view is taken while it is";

/// What one message to the assistant holds of text (a Wayland message is 4096 bytes).
const MESSAGE_MOST: usize = 4000;

/// Tell the assistant something (`happened`): the focus moved, it was asked for. What is too
/// long for a message is written into a pipe for it (`happened_long`), on a thread of its own;
/// an assistant from before that is not told it.
pub fn tell(what: Value) {
    let text = what.to_string();
    let mut listeners = LISTENERS.lock().unwrap();
    listeners.retain(|r| r.is_alive());
    for r in listeners.iter() {
        if text.len() <= MESSAGE_MOST {
            r.happened(text.clone());
            continue;
        }
        if r.version() < 2 {
            log::warn!("assist: {} bytes are more than a message holds, and the assistant is too old to be told them another way", text.len());
            continue;
        }
        let mut ends = [0i32; 2];
        // SAFETY: two descriptors are written into the array given, and owned from here.
        if unsafe { libc::pipe(ends.as_mut_ptr()) } != 0 {
            log::warn!("assist: no pipe for {} bytes to tell", text.len());
            continue;
        }
        let (read, write) = unsafe { (<OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(ends[0]), <OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(ends[1])) };
        unsafe { libc::fcntl(ends[1], libc::F_SETFD, libc::FD_CLOEXEC) };
        r.happened_long(std::os::fd::AsFd::as_fd(&read));
        let text = text.clone();
        std::thread::spawn(move || {
            let _ = std::io::Write::write_all(&mut std::fs::File::from(write), text.as_bytes());
        });
    }
}

/// Whether the assistant is in the room (has said its key).
pub fn present() -> bool {
    SHOWN_FOR_TEST.load(Ordering::Relaxed) || LISTENERS.lock().unwrap().iter().any(|r| r.is_alive())
}

/// The figure shown as a test asked, with no assistant there (`SPATIAND_FIGURE` in the snapshot
/// room).
static SHOWN_FOR_TEST: AtomicBool = AtomicBool::new(false);

/// Show the figure as `figure` says, as if the assistant had asked for it; its `level` is how
/// loud the room is heard.
pub fn show_for_test(figure: Value) {
    if let Some(level) = figure.get("level").and_then(Value::as_f64) {
        HEARD_LEVEL.store((level as f32).to_bits(), Ordering::Relaxed);
    }
    *FIGURE.lock().unwrap() = Some(figure);
    SHOWN_FOR_TEST.store(true, Ordering::Relaxed);
}

/// Whether `client` is the room's assistant: the client that said its key ([`Hello::Assistant`]).
pub fn is_the_assistant(client: &smithay::reexports::wayland_server::Client) -> bool {
    ASSISTANT.lock().unwrap().as_ref() == Some(&client.id())
}

/// Each binding of the global: whether it has said the key.
pub struct Trust(AtomicBool);

/// What a `hello` makes of the client that said it.
#[derive(Debug, PartialEq)]
enum Hello {
    Assistant,
    WrongKey,
    /// The key said right, while another client is the assistant and still connected.
    Taken,
}

/// **The room keeps its first assistant.** The key said right makes a client the assistant --
/// again, for the one that is already -- unless another is and is still connected (`connected`):
/// the key reaches a second process only by leaking (a program the assistant started, before the
/// SDK took the key out of its environment; a security review, 2026-12-04), and the last to say
/// it took the role over. Once the first has gone, the next to say it is the assistant: the
/// assistant started again (`keep_running`).
fn hello<T: PartialEq>(right: bool, said_by: Option<&T>, first: Option<&T>, connected: impl Fn(&T) -> bool) -> Hello {
    if !right {
        return Hello::WrongKey;
    }
    match first {
        Some(first) if said_by != Some(first) && connected(first) => Hello::Taken,
        _ => Hello::Assistant,
    }
}

impl GlobalDispatch<SpatiandAssistV1, ()> for Spatiand {
    fn bind(_: &mut Self, _: &DisplayHandle, _: &Client, resource: New<SpatiandAssistV1>, _: &(), init: &mut DataInit<'_, Self>) {
        init.init(resource, Trust(AtomicBool::new(false)));
    }
}

impl Dispatch<SpatiandAssistV1, Trust> for Spatiand {
    fn request(
        _: &mut Self,
        _: &Client,
        resource: &SpatiandAssistV1,
        request: spatiand_assist_v1::Request,
        trust: &Trust,
        dh: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        match request {
            spatiand_assist_v1::Request::Hello { key: said } => {
                let client = resource.client().map(|c| c.id());
                let first = ASSISTANT.lock().unwrap().clone();
                let connected = |id: &smithay::reexports::wayland_server::backend::ClientId| {
                    dh.backend_handle().get_client_data(id.clone()).is_ok()
                };
                let hello = hello(said == key(), client.as_ref(), first.as_ref(), connected);
                trust.0.store(hello == Hello::Assistant, Ordering::Relaxed);
                match hello {
                    Hello::Assistant => {
                        LISTENERS.lock().unwrap().push(resource.clone());
                        *ASSISTANT.lock().unwrap() = client;
                        log::info!("assist: the assistant is in the room");
                    }
                    Hello::WrongKey => log::warn!("assist: a client said the wrong key, and will be refused"),
                    Hello::Taken => log::warn!(
                        "assist: a second client said the assistant's key while the assistant is still connected; refused (the room keeps the first)"
                    ),
                }
            }
            spatiand_assist_v1::Request::Ask { json, answer } => {
                let asked = Asked { what: serde_json::from_str(&json).unwrap_or(Value::Null), answer };
                if !trust.0.load(Ordering::Relaxed) {
                    asked.refuse("only the room's own assistant may ask");
                } else if !asked.what.is_object() {
                    asked.refuse("a question is a JSON object");
                } else {
                    self::asked(asked);
                }
            }
            spatiand_assist_v1::Request::AskLong { question, answer } => {
                if trust.0.load(Ordering::Relaxed) {
                    asked_long(question, answer);
                } else {
                    Asked { what: Value::Null, answer }.refuse("only the room's own assistant may ask");
                }
            }
            spatiand_assist_v1::Request::Listen { fd } => {
                if trust.0.load(Ordering::Relaxed) {
                    *WANTED_EARS.lock().unwrap() = Some(fd);
                }
            }
            spatiand_assist_v1::Request::Destroy => {
                if trust.0.load(Ordering::Relaxed) {
                    STOP_EARS.store(true, Ordering::Relaxed);
                    crate::page::close_all();
                }
            }
            _ => {}
        }
    }

    fn destroyed(_: &mut Self, _: smithay::reexports::wayland_server::backend::ClientId, _: &SpatiandAssistV1, trust: &Trust) {
        if trust.0.load(Ordering::Relaxed) {
            STOP_EARS.store(true, Ordering::Relaxed);
            // Its ways to pages go with it: a window's sign that it is worked with too.
            crate::page::close_all();
            LEFT.store(true, Ordering::Relaxed);
        }
    }
}

// --- the microphone, for the assistant ---

/// A `listen` not yet acted on: the room opens the microphone for it from [`serve`].
static WANTED_EARS: Mutex<Option<OwnedFd>> = Mutex::new(None);
/// How loud what the assistant hears is, 0 to 1 (an `f32`'s bits): its figure listens visibly.
static HEARD_LEVEL: AtomicU32 = AtomicU32::new(0);

/// How loud the microphone the assistant listens to is now: 0 for the room's quiet, 1 for a
/// voice raised close by. 0 while it is not listening.
pub fn heard_level() -> f32 {
    f32::from_bits(HEARD_LEVEL.load(Ordering::Relaxed))
}
/// The assistant went: its microphone closes.
static STOP_EARS: AtomicBool = AtomicBool::new(false);

/// **Who has the microphone, and so the assistant none of it**: one answer, joined here from all
/// that take it ([`MicJoin`]), each by its own events -- nothing is looked at again and again.
///
/// - **Another application** recording from it, unmuted, as the system's own watcher says
///   ([`mic_use`]). The owner, 2026-12-19: "It only hear, even call pal name, when no app
///   actively (not muted) using mic": what is said in a call is for the people in it.
/// - **A host the room sends it to** for an application there, from the moment the host asks
///   for it until it withdraws or the link goes (`remote::microphone`); and SpatiMesh's pages on
///   the phone and the Mac, which record through the room (`own::mic`).
/// - **The room's own dictation**, while it records (`dictate`).
///
/// The owner, 2026-12-23, of Claude's dictation on the Mac through the glasses: "If spatipal
/// listen, surely only when the claude desktop not open mic, the sound goes to hemera", and "So
/// they are not conflicting": the microphone goes to a host for its application or to the
/// assistant, never to both. Until then the room's own recordings were left out by every
/// system's watcher -- they are the room's, not another application's -- and the assistant went
/// on hearing, and taking, what was said to the application on the host and what was dictated.
///
/// While anybody has it the assistant is given none of it, and is told (`happened`,
/// `{"microphone": {"in_use": .., "by": ..}}`) by the name of the first of them still using it,
/// each time that changes and only then, so that it can say why it does not listen. The same on
/// every platform: the watchers are each system's own (`spatiand_audio::mic_use`, `MicUse.java`),
/// the rest is here. The assistant's own ears and a recording of the room take nothing from it,
/// and are not counted.
///
/// The room shows it too, by a mark beside the clock ([`microphone_in_use`]).
static MIC: Mutex<MicJoin> = Mutex::new(MicJoin::new());
/// Someone has it: read by the assistant's sink, on the capture's thread, for every piece, and by
/// the status bar.
static MIC_BUSY: AtomicBool = AtomicBool::new(false);
/// Who has it changed, and the assistant is yet to be told (on the room's own thread).
static MIC_CHANGED: AtomicBool = AtomicBool::new(false);

/// The system's watcher's own in [`MicJoin`]: the room's own each have a number of their own.
const MIC_OTHER: u64 = 0;

/// **The joining of all that take the microphone** ([`MIC`]): each says when it begins and when
/// it ends, and the answer is who of them uses it -- the first of them still using it -- or nobody.
struct MicJoin {
    /// Who uses it, in the order they began: each one's number and the name it is told by.
    using: Vec<(u64, String)>,
    /// The number of the next of the room's own ([`MicTaken`]).
    next: u64,
    /// What the assistant was last told: who had it then, or nobody. One that has only begun to
    /// listen has been told nothing, and takes it to be free.
    told: Option<String>,
}

impl MicJoin {
    const fn new() -> MicJoin {
        MicJoin { using: Vec::new(), next: MIC_OTHER + 1, told: None }
    }

    /// Who uses it: the first of them still using it.
    fn by(&self) -> Option<&str> {
        self.using.first().map(|(_, by)| by.as_str())
    }

    /// `source` uses it now, by the name `by`, or no longer: whether who uses it changed.
    fn set(&mut self, source: u64, by: Option<String>) -> bool {
        let before = self.by().map(str::to_string);
        match (self.using.iter().position(|(s, _)| *s == source), by) {
            (Some(at), Some(by)) => self.using[at].1 = by,
            (Some(at), None) => {
                self.using.remove(at);
            }
            (None, Some(by)) => self.using.push((source, by)),
            (None, None) => {}
        }
        self.by() != before.as_deref()
    }

    /// What the assistant is to be told now, if anything: who uses it, when that is not what it
    /// was last told.
    fn to_tell(&mut self) -> Option<Option<String>> {
        let now = self.by().map(str::to_string);
        (now != self.told).then(|| {
            self.told = now.clone();
            now
        })
    }
}

/// Another application is recording from the microphone, unmuted, and which -- None when none
/// is: from the system's watcher, at the start and at each change ([`watch_mic_use`]; Android's
/// `MicUse.java`).
pub fn mic_use(by: Option<String>) {
    mic_used(MIC_OTHER, by);
}

/// **The microphone, taken from the assistant for as long as this is held** by something of the
/// room's own that records it for somebody else -- a host it is sent to for an application there,
/// dictation, a page of SpatiMesh's -- and told to it by `by`, as another application's use is
/// ([`MIC`]).
pub struct MicTaken(u64);

impl MicTaken {
    pub fn new(by: &str) -> MicTaken {
        let source = {
            let mut join = MIC.lock().unwrap();
            join.next += 1;
            join.next - 1
        };
        mic_used(source, Some(by.to_string()));
        MicTaken(source)
    }
}

impl Drop for MicTaken {
    fn drop(&mut self) {
        mic_used(self.0, None);
    }
}

fn mic_used(source: u64, by: Option<String>) {
    let mut join = MIC.lock().unwrap();
    let new = by.clone().filter(|_| !join.using.iter().any(|(s, _)| *s == source));
    // Said again as it was (Android tells of each recording's every change), or one more beside
    // the one the assistant is told of: nothing new for it.
    if !join.set(source, by) {
        if let Some(new) = new {
            log::info!("assist: {new} is using the microphone too");
        }
        return;
    }
    let now = join.by().map(str::to_string);
    MIC_BUSY.store(now.is_some(), Ordering::Relaxed);
    MIC_CHANGED.store(true, Ordering::Relaxed);
    drop(join);
    // Said from the system's watcher's thread, a host's or the app's: the assistant is told on
    // the room's, which may be asleep with no room on show.
    crate::wake::room();
    match now {
        Some(by) => log::info!("assist: {by} is using the microphone: the assistant is not given it"),
        None => log::info!("assist: the microphone is the assistant's again"),
    }
}

/// Whether `by` is among those that have the microphone: a test's, which shares [`MIC`] with others.
#[cfg(test)]
pub fn microphone_is_with(by: &str) -> bool {
    MIC.lock().unwrap().using.iter().any(|(_, who)| who == by)
}

/// **Whether anybody has the microphone, for the mark in the room's status bar**
/// (`crate::status::with_marks`): an application on a host above all, which nothing in the
/// room said (the owner, 2026-12-28: "make the fix"), another application here, the room's
/// dictation, a page of SpatiMesh's. The assistant's own listening is not in it: its window says so.
///
/// Read as the bar is drawn, and set by each one's own events ([`mic_used`], which wakes the room).
/// Other applications are watched from the first time it is asked, whether or not the assistant
/// ever listens; not where a test stands in for them, whose times are from when it does.
pub fn microphone_in_use() -> bool {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if std::env::var_os("SPATIAND_MIC_USE").is_none() {
            watch_mic_use();
        }
    });
    MIC_BUSY.load(Ordering::Relaxed)
}

/// Begin to be told of other applications' use of the microphone, once: by the system's own
/// events (`spatiand_audio::mic_use`), never by looking again and again.
/// `SPATIAND_MIC_USE=<seconds>:<name>,<seconds>:` stands in for it in a test: in use by that
/// name from then, free from the second time.
fn watch_mic_use() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if let Ok(steps) = std::env::var("SPATIAND_MIC_USE") {
            let steps: Vec<(f32, String)> = steps.split(',').filter_map(|s| s.split_once(':')).filter_map(|(at, by)| Some((at.trim().parse().ok()?, by.trim().to_string()))).collect();
            let began = std::time::Instant::now();
            let _ = std::thread::Builder::new().name("mic-use-test".into()).spawn(move || {
                for (at, by) in steps {
                    std::thread::sleep(std::time::Duration::from_secs_f32(at).saturating_sub(began.elapsed()));
                    mic_use((!by.is_empty()).then_some(by));
                }
            });
            return;
        }
        // (Android's own callback tells `mic_use` itself: `MicUse.java`.)
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        spatiand_audio::mic_use::watch(mic_use);
    });
}

/// What the room hears, into the assistant's pipe **in whole samples, or a piece not at all**:
/// the pipe is never waited on (the capture's thread may not wait, and the assistant may be
/// behind: then what does not fit is not heard), and a piece the pipe took only part of -- one
/// larger than the pipe's atomic size, as the phone's and the Mac's captures hand over -- has
/// the rest written first the next time, before anything newer. The assistant reads two bytes
/// to a sample: the rest dropped, an odd byte out, and every sample after it would have been
/// noise to it (the review of 2026-12-22).
#[derive(Default)]
struct WholeSamples {
    /// The rest of a piece the pipe took only part of.
    rest: Vec<u8>,
}

impl WholeSamples {
    /// `bytes` after what was left of the last piece -- or, the pipe still full of it, not at
    /// all. `Err` when the assistant has stopped reading.
    fn write(&mut self, out: &mut impl std::io::Write, bytes: &[u8]) -> std::io::Result<()> {
        let full = |e: &std::io::Error| e.kind() == std::io::ErrorKind::WouldBlock;
        if !self.rest.is_empty() {
            match out.write(&self.rest) {
                Ok(n) => drop(self.rest.drain(..n)),
                Err(e) if full(&e) => return Ok(()),
                Err(e) => return Err(e),
            }
            if !self.rest.is_empty() {
                return Ok(());
            }
        }
        match out.write(bytes) {
            Ok(n) => self.rest.extend_from_slice(&bytes[n..]),
            // Full: the assistant is behind; this much of the room is not heard.
            Err(e) if full(&e) => {}
            Err(e) => return Err(e),
        }
        Ok(())
    }
}

struct Ears {
    _microphone: crate::listen::Microphone,
    /// Set by the sink when the assistant stopped reading.
    gone: Arc<AtomicBool>,
}

thread_local! {
    static EARS: std::cell::RefCell<Option<Ears>> = const { std::cell::RefCell::new(None) };
}

fn tend_ears() {
    if STOP_EARS.swap(false, Ordering::Relaxed) {
        EARS.with(|e| *e.borrow_mut() = None);
        HEARD_LEVEL.store(0, Ordering::Relaxed);
    }
    if let Some(fd) = WANTED_EARS.lock().unwrap().take() {
        let gone = Arc::new(AtomicBool::new(false));
        let flag = gone.clone();
        let raw = std::os::fd::AsRawFd::as_raw_fd(&fd);
        unsafe { libc::fcntl(raw, libc::F_SETFL, libc::fcntl(raw, libc::F_GETFL) | libc::O_NONBLOCK) };
        let mut file = std::fs::File::from(fd);
        let mut whole = WholeSamples::default();
        let sink: crate::listen::Sink = Box::new(move |samples: &[i16]| {
            if flag.load(Ordering::Relaxed) {
                return;
            }
            // Somebody else's now -- another application's, a host's, dictation's ([`MIC`]):
            // none of it is the assistant's.
            if MIC_BUSY.load(Ordering::Relaxed) {
                HEARD_LEVEL.store(0, Ordering::Relaxed);
                return;
            }
            // A voice at arm's length is about -30 dBFS; a quiet room under -55.
            let energy = samples.iter().map(|&s| (s as f32 / 32768.0).powi(2)).sum::<f32>() / samples.len().max(1) as f32;
            let level = ((10.0 * (energy + 1e-10).log10() + 55.0) / 30.0).clamp(0.0, 1.0);
            HEARD_LEVEL.store(level.to_bits(), Ordering::Relaxed);
            let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
            if whole.write(&mut file, &bytes).is_err() {
                flag.store(true, Ordering::Relaxed);
                // Closed on the room's thread, which may be asleep with no room on show.
                crate::wake::room();
            }
        });
        // (It gives the microphone way to the buddy's applications: `open_beside`.)
        match crate::listen::Microphone::open_beside(spatiand_voice::RATE, sink) {
            Ok(microphone) => {
                log::info!("assist: the assistant is listening");
                watch_mic_use();
                // One that begins to listen while it is in use is told so: it knows nothing yet.
                MIC.lock().unwrap().told = None;
                MIC_CHANGED.store(true, Ordering::Relaxed);
                EARS.with(|e| *e.borrow_mut() = Some(Ears { _microphone: microphone, gone }));
            }
            Err(why) => {
                log::warn!("assist: the microphone would not open for the assistant: {why}");
                tell(json!({ "trouble": why }));
            }
        }
    }
    if MIC_CHANGED.swap(false, Ordering::Relaxed) {
        // (Changed and changed back since the last turn: nothing to tell.)
        let told = MIC.lock().unwrap().to_tell();
        if let Some(by) = told {
            tell(json!({"microphone": {"in_use": by.is_some(), "by": by}}));
        }
    }
    EARS.with(|e| {
        let mut e = e.borrow_mut();
        if e.as_ref().is_some_and(|ears| ears.gone.load(Ordering::Relaxed)) {
            *e = None;
            HEARD_LEVEL.store(0, Ordering::Relaxed);
            log::info!("assist: the assistant stopped listening");
        }
    });
}

// --- answering ---

/// **What the room shows as it answers its assistant**, which decides what it may be asked to do
/// there ([`refused`]). Every room loop answers it on every turn: the DRM loop with pads or none
/// (a PC has a keyboard and a mouse), it and the phone's and the Mac's with a menu of the room's
/// open or not, and the phone's and the Mac's also with no glasses, where nothing is drawn
/// ([`waiting`]). Until 2026-12-22 the questions were answered only where a turn read the pads with
/// no menu holding the pointer, and in the phone's and the Mac's loop not at all without glasses:
/// they waited for ever on a PC with no pads and on the Mac's desktop in 2D mode, and anywhere for
/// as long as such a menu was open.
#[derive(Clone, Copy, Debug)]
pub struct Shown {
    /// Where the buddy looks at the room from: a room loop's head, on the glasses or on the waiting
    /// screen, as ever. None where a loop draws no room at all -- the phone's and the Mac's with no
    /// glasses, the Mac's desktop in 2D mode, where the Mac shows the windows itself: then no view
    /// is seen, every window is seen whole, and its own picture is still drawn for the assistant.
    pub sight: Option<Sight>,
    /// A menu of the room's own is open, and has the pointer and the keys: no window hears either
    /// until it closes (`PointerState::menu`, `input_map::MenuKeys`), and nothing of the room is
    /// moved under it ([`MENU_HOLDS`]). Not one that asks for text, whose state was always served
    /// as the room with no menu is, and still is.
    pub menu: bool,
}

impl Shown {
    /// No room at all: a loop with nowhere to draw it.
    pub const NOTHING: Shown = Shown { sight: None, menu: false };
}

/// What the assistant is told when it would point, click, scroll, drag, type or press keys while a
/// menu of the room's is open. The menu has the pointer and the keys then, and no window hears
/// either until it closes: done all the same, a window behind the menu the buddy is looking at
/// was pressed or typed into, and the room's pointer, taken from the windows for the menu, knew
/// nothing of it. Said at once; reading and pictures are answered as ever.
const MENU_OPEN: &str = "a menu of the room's is open, and has the pointer and the keys: nothing is pointed at, pressed or typed in a window until the buddy closes it";

/// What it is told when it would change the room under such a menu: a window brought forward,
/// opened, closed, hidden, shown or pinned, the view recentred, the room's own controls. None of
/// it needs the pointer or the keys, but each moves what the menu is over or what it lists --
/// the keyboard given to another window, the window list's rows moved under the buddy's thumb, a
/// recentre turning the room the menu was opened in, a screenshot putting the menu itself away
/// (`Shots::ask`). Said at once, as for a click; reading, pictures, the figure, a card, a place
/// pointed out and a page's own way (`crate::page`) are answered as ever.
const MENU_HOLDS: &str = "a menu of the room's is open: no window is opened, closed, brought forward, hidden, shown or pinned, nor is the room recentred or one of its controls used, until the buddy closes it";

/// What it is told when it asks for what only the room does -- a window brought forward, hidden,
/// shown or pinned, the view recentred, the room's own controls, a place on a window pointed out
/// -- where no room is drawn: none of it would be seen until glasses show the room again, and on
/// the Mac's desktop the windows are the Mac's to arrange. A window is still closed, and an
/// application opened.
const NO_ROOM: &str = "the room is not on show now (no glasses are showing it): that is done only in the room";
const NO_FIGURE: &str = "your figure is not shown now: the room is not on show (no glasses are showing it)";
const NO_VIEW: &str = "the room is not on show now (no glasses are showing it), so there is no view to see";
const NO_SURROUNDINGS: &str = "the room is not on show now (no glasses are showing it), so its surroundings are not seen";

/// **Why a question is not done where the room is now** (`shown`), decided before anything is
/// done for it -- or none, for one answered there as anywhere. Either way it is answered at once.
fn refused(asked: &Value, shown: &Shown) -> Option<&'static str> {
    let what = asked.get("do").and_then(Value::as_str).unwrap_or_default();
    if shown.menu {
        // A window worked as the buddy works one, by the pointer or the keys: the menu has both.
        if matches!(what, "click" | "move" | "scroll" | "drag" | "type" | "key") {
            return Some(MENU_OPEN);
        }
        // And nothing of the room moved under the menu: what it is over, or what it lists.
        if matches!(what, "focus" | "open_app" | "open_link" | "close" | "hide" | "show" | "pin" | "unpin" | "recentre" | "control") {
            return Some(MENU_HOLDS);
        }
    }
    if shown.sight.is_none() {
        // (A mark taken down is none shown.)
        let clearing = asked.get("clear").and_then(Value::as_bool) == Some(true) || asked.get("x").is_none();
        match what {
            "focus" | "hide" | "show" | "pin" | "unpin" | "recentre" | "control" => return Some(NO_ROOM),
            "mark" if !clearing => return Some(NO_ROOM),
            "self" => return Some(NO_FIGURE),
            _ => {}
        }
    }
    None
}

/// **Whether anything of the assistant's is to be done**: a question not yet answered, a request
/// not yet acted on (its microphone to open or close, who has the microphone to tell it), or an
/// answer owed by a deadline of its own -- a close, a link, typing waiting for its field,
/// the view, its figure, a page's answer or its way's end. A loop that draws no room serves its
/// assistant only while this is so, on the turns it makes anyway, and otherwise does nothing for
/// it: no window collected, nothing drawn or read ([`serve_with_no_room`]).
fn waiting() -> bool {
    owed() || crate::page::waiting()
}

/// [`waiting`], but for a way to a page, whose deadlines are its own ([`crate::page::due`]).
fn owed() -> bool {
    !ASKED.lock().unwrap().is_empty()
        || !CLOSING.lock().unwrap().is_empty()
        || !OPENING.lock().unwrap().is_empty()
        || !VIEW_OWED.lock().unwrap().is_empty()
        || !SELF_OWED.lock().unwrap().is_empty()
        || OWED_TYPING.with(|owed| owed.borrow().is_some())
        || WANTED_EARS.lock().unwrap().is_some()
        || STOP_EARS.load(Ordering::Relaxed)
        || MIC_CHANGED.load(Ordering::Relaxed)
        || EARS.with(|ears| ears.borrow().as_ref().is_some_and(|ears| ears.gone.load(Ordering::Relaxed)))
}

/// **When a loop with no room on show is to come round for its assistant with nothing else
/// happening** (it sleeps until something does): a start held back, as its 20 seconds end
/// ([`look_again`]); a way to a page, as its question or itself is due ([`crate::page::due`]);
/// and what else is owed to it, as each one's own deadline comes ([`owed_due`]). None with nothing
/// of its to do.
#[cfg_attr(not(any(target_os = "android", target_os = "macos")), allow(dead_code))] // the Mac's and the Beam Pro's loop
pub fn due_with_no_room() -> Option<std::time::Duration> {
    let now = std::time::Instant::now();
    let owed = owed_due(now).map(|at| at.saturating_duration_since(now));
    let start = LOOK_AGAIN
        .load(Ordering::Relaxed)
        .then(|| STARTED.lock().unwrap().map_or(std::time::Duration::ZERO, |at| START_GIVEN.saturating_sub(at.elapsed())));
    let page = crate::page::due().map(|at| at.saturating_duration_since(now));
    owed.into_iter().chain(start).chain(page).min()
}

/// **When what is owed to the assistant is next to be looked at** ([`owed`]), by each one's own
/// deadline (the review of the one voice, 2026-12-24: the loop with no room on show came round every
/// 50 ms while any was): a close as its [`CLOSE_WAIT`] ends, a link's window as its [`OPEN_WAIT`]
/// or [`OPEN_WAIT_STARTING`] does, a look at the view or at the figure as [`VIEW_WAIT`] or
/// [`SELF_WAIT`] does, typing waiting for its field as [`TEXT_INPUT_WAIT`] does -- and before, as
/// what each waits for comes: the window gone or shown, its field in use, are a client's requests,
/// which wake the loop. What the pass acts on -- a question, the microphone to open or close, who
/// has it to tell, its ears gone -- comes with what woke it, and is done on that pass: one left is
/// due at once (`now`). None with nothing owed.
fn owed_due(now: std::time::Instant) -> Option<std::time::Instant> {
    let typing = OWED_TYPING.with(|owed| owed.borrow().as_ref().map(|o| o.until));
    // (Questions behind typing wait for it.)
    let at_once = (typing.is_none() && !ASKED.lock().unwrap().is_empty())
        || WANTED_EARS.lock().unwrap().is_some()
        || STOP_EARS.load(Ordering::Relaxed)
        || MIC_CHANGED.load(Ordering::Relaxed)
        || EARS.with(|ears| ears.borrow().as_ref().is_some_and(|ears| ears.gone.load(Ordering::Relaxed)));
    // (A little past each: what has waited longer than its wait is answered.)
    let past = std::time::Duration::from_millis(1);
    let closing = CLOSING.lock().unwrap().iter().map(|(_, _, at)| *at + CLOSE_WAIT).min();
    let opening = OPENING.lock().unwrap().iter().map(|(_, before, at)| *at + if before.is_empty() { OPEN_WAIT_STARTING } else { OPEN_WAIT }).min();
    let view = VIEW_OWED.lock().unwrap().iter().map(|o| o.at + VIEW_WAIT + past).min();
    let figure = SELF_OWED.lock().unwrap().iter().map(|(_, at)| *at + SELF_WAIT + past).min();
    at_once.then_some(now).into_iter().chain(typing).chain(closing).chain(opening).chain(view).chain(figure).min()
}

/// Whether questions wait to be answered, or one is still being read (a long one, on a thread of
/// its own: [`asked_long`]): what the windows as drawn are wanted for. The one being read may be
/// whole, and taken, by the time [`serve`] looks -- with no windows collected for it, it was
/// answered with none ("not on show"). None comes any other way between this and `serve`: the
/// short ones arrive with the dispatch, on the loop's own thread.
fn questions() -> bool {
    !ASKED.lock().unwrap().is_empty() || !IN_LINE.lock().unwrap().is_empty()
}

/// What a loop with no room on show has of the room for its assistant ([`serve_with_no_room`]).
pub struct NoRoom<'a> {
    pub shell: Option<&'a spatiand_shell::Shell>,
    pub scene: &'a crate::scene::Scene,
    pub remotes: &'a mut crate::remote::Remotes,
    pub prefs: &'a crate::prefs::Prefs,
    /// Whether glasses are on this device, open and with nothing drawn into them yet.
    pub glasses: bool,
    pub time_ms: u32,
}

/// **The assistant's turn of a loop with no room on show** ([`Shown::NOTHING`]): no glasses -- the
/// Mac's desktop in 2D mode, where the Mac shows the session's windows itself, or a phone or a Mac
/// with none. On the pass such a loop makes anyway, and nothing is done on it but what waits.
///
/// - **What it asked is answered**, while something of its waits ([`waiting`]). Its questions get
///   the windows as a frame has them, from `windows`, which is called only when there is one. What
///   comes back is for the shell, as from [`serve`].
/// - **Its hosts are tended** (`crate::remote::side`), after that, so that its words for one go now
///   and not a pass later. Its mind is a host's and nowhere else: an assistant without them is
///   there and can do nothing.
///
/// A frame does these in places of its own. Here they are one call, and the snapshot room makes it
/// too (`SPATIAND_SNAPSHOT_NO_ROOM`), so what the phone and the Mac run is what the rig runs
/// (`tools/spatipal-e2e.py`, `noroom`). Until 2026-12-23 that room tended the links by itself, and
/// nothing showed that the phone's and the Mac's loop did not: started with no glasses, the
/// assistant had no host.
pub fn serve_with_no_room(
    state: &mut Spatiand,
    renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
    room: NoRoom,
    windows: impl FnOnce(&mut Spatiand, &mut smithay::backend::renderer::gles::GlesRenderer) -> Vec<crate::scene::WindowQuad>,
) -> Vec<ShellEvent> {
    let NoRoom { shell, scene, remotes, prefs, glasses, time_ms } = room;
    let mut events = Vec::new();
    if waiting() {
        let windows = if questions() { windows(state, renderer) } else { Vec::new() };
        events = serve(state, shell, &windows, renderer, time_ms, Shown::NOTHING, scene);
    }
    remotes.glasses(glasses);
    remotes.tend_with_no_room(prefs);
    events
}

/// Answer what the assistant asked since the last frame. What needs the shell comes back as its
/// events, for the backend to handle as it handles the buddy's.
///
/// `scene` is what draws the room: a window's picture is drawn by it, as the room draws the
/// window ([`picture`]). `shown` is what the room shows now, and what is not done there is
/// refused with the reason ([`refused`]).
pub fn serve(
    state: &mut Spatiand,
    shell: Option<&spatiand_shell::Shell>,
    windows: &[crate::scene::WindowQuad],
    renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
    time_ms: u32,
    shown: Shown,
    scene: &crate::scene::Scene,
) -> Vec<ShellEvent> {
    let sight = shown.sight.as_ref();
    tend_ears();
    tend_view_owed();
    tend_self_owed();
    tend_closing(state);
    tend_opening(state);
    crate::page::tend(|id| state.space.elements().any(|w| state.layout.id_of(w) == Some(id)));
    let mut events = Vec::new();
    if let Some(shell) = shell {
        events.extend(keep_running(state, shell));
    }
    // Typing waiting for its window's field goes first, and what was asked after it waits
    // behind it: a key or a click asked next is for the text already typed.
    if !tend_typing(state, time_ms, &shown) {
        return events;
    }
    let mut queue: std::collections::VecDeque<Asked> = std::mem::take(&mut *ASKED.lock().unwrap()).into();
    while let Some(asked) = queue.pop_front() {
        let what = asked.str("do").to_string();
        if let Some(why) = refused(&asked.what, &shown) {
            asked.refuse(why);
            continue;
        }
        match what.as_str() {
            "windows" => {
                let list = window_list(state, windows);
                asked.answer(json!({ "windows": list }));
            }
            "apps" | "open_app" if shell.is_none() => asked.refuse("this room has no applications to open"),
            "apps" => {
                let shell = shell.unwrap();
                let own: Vec<&str> = shell.own_apps().iter().map(|a| a.name.as_str()).collect();
                let others: Vec<&str> = shell.launcher().apps().iter().map(|a| a.name.as_str()).collect();
                asked.answer(json!({ "spatiand": own, "installed": others }));
            }
            "open_app" => {
                let shell = shell.unwrap();
                let name = asked.str("name").to_lowercase();
                let own = shell.own_apps().iter().find(|a| a.name.to_lowercase() == name);
                let other = shell.launcher().apps().iter().find(|a| a.name.to_lowercase() == name);
                let near = || shell.own_apps().iter().chain(shell.launcher().apps()).find(|a| a.name.to_lowercase().contains(&name));
                match (own, other) {
                    (Some(app), _) => {
                        events.push(ShellEvent::LaunchOwn(app.clone()));
                        asked.answer(json!({ "opened": app.name }));
                    }
                    (None, Some(app)) => {
                        events.push(ShellEvent::Launch(app.clone()));
                        asked.answer(json!({ "opened": app.name }));
                    }
                    _ => match near().filter(|_| !name.is_empty()) {
                        Some(app) if shell.own_apps().iter().any(|o| o.name == app.name) => {
                            events.push(ShellEvent::LaunchOwn(app.clone()));
                            asked.answer(json!({ "opened": app.name }));
                        }
                        Some(app) => {
                            events.push(ShellEvent::Launch(app.clone()));
                            asked.answer(json!({ "opened": app.name }));
                        }
                        None => asked.refuse("no application by that name"),
                    },
                }
            }
            "focus" | "close" | "hide" | "show" | "pin" | "unpin" => {
                let Some(id) = window_of(state, &asked) else {
                    asked.refuse("no such window");
                    continue;
                };
                events.push(match what.as_str() {
                    "focus" => ShellEvent::FocusWindow(id),
                    "close" => ShellEvent::CloseWindow(id),
                    "hide" => ShellEvent::HideWindow { id, hidden: true },
                    "show" => ShellEvent::HideWindow { id, hidden: false },
                    "pin" => ShellEvent::PinWindow { id, pinned: true },
                    _ => ShellEvent::PinWindow { id, pinned: false },
                });
                if what == "close" {
                    CLOSING.lock().unwrap().push((asked, id, std::time::Instant::now()));
                } else {
                    asked.answer(json!({ "done": what, "window": id }));
                }
            }
            "recentre" => {
                events.push(ShellEvent::Hud(spatiand_shell::HudAction::Recentre));
                asked.answer(json!({ "done": "recentre" }));
            }
            // The room's own controls, as the buddy's menu has them.
            "control" => {
                use spatiand_shell::HudAction as H;
                let action = match asked.str("action") {
                    "keyboard" => Some(H::ToggleKeyboard),
                    "pinned_corner" => Some(H::PipCorner),
                    "pinned_size" => Some(H::PipSize),
                    "look" => Some(H::Look),
                    "screenshot" => Some(H::Screenshot),
                    "record" => Some(H::Record),
                    "windows" => Some(H::OpenSwitcher),
                    "wifi" => Some(H::OpenSystemSettings("wifi")),
                    "bluetooth" => Some(H::OpenSystemSettings("bluetooth")),
                    _ => None,
                };
                match action {
                    Some(action) => {
                        events.push(ShellEvent::Hud(action));
                        let done = asked.str("action").to_string();
                        asked.answer(json!({ "done": done }));
                    }
                    None => asked.refuse("not a control the room has"),
                }
            }
            "describe" => {
                let Some(id) = window_of(state, &asked) else {
                    asked.refuse("no such window");
                    continue;
                };
                if state.space.elements().any(|w| state.layout.id_of(w) == Some(id) && secret(state, w)) {
                    asked.refuse(NOT_SEEN);
                    continue;
                }
                describe(state, id, asked);
            }
            // The assistant looks at itself: answered when its figure is next drawn (`crate::avatar`).
            "self" => {
                let figure_shown = present() && FIGURE.lock().unwrap().as_ref().and_then(|f| f.get("visible")).and_then(Value::as_bool) != Some(false);
                if figure_shown {
                    SELF_OWED.lock().unwrap().push((asked, std::time::Instant::now()));
                } else {
                    asked.refuse("your figure is not shown now");
                }
            }
            "seen" => seen(state, windows, renderer, scene, sight, shell, asked),
            "picture" => {
                let Some(id) = window_of(state, &asked) else {
                    asked.refuse("no such window");
                    continue;
                };
                if state.space.elements().any(|w| state.layout.id_of(w) == Some(id) && secret(state, w)) {
                    asked.refuse(NOT_SEEN);
                    continue;
                }
                let largest = asked.number("largest").unwrap_or(1280.0).clamp(256.0, 2048.0) as u32;
                match windows.iter().find(|q| state.layout.id_of(&q.window) == Some(id)) {
                    Some(quad) => match picture(renderer, scene, quad, largest, [0.0, 1.0, 0.0, 1.0]) {
                        Ok((png, w, h)) => asked.answer(json!({ "png": spatiand_voice::speech::encode_base64(&png), "width": w, "height": h })),
                        Err(why) => {
                            no_picture(Some(id), &why);
                            asked.refuse(&why)
                        }
                    },
                    None => asked.refuse("that window is not on show: show it first"),
                }
            }
            "click" | "move" | "scroll" | "drag" => {
                let Some(id) = window_of(state, &asked) else {
                    asked.refuse("no such window");
                    continue;
                };
                let Some(quad) = windows.iter().find(|q| state.layout.id_of(&q.window) == Some(id)) else {
                    asked.refuse("that window is not on show: show it first");
                    continue;
                };
                if is_own(&quad.window) {
                    asked.refuse(OWN_WINDOW);
                    continue;
                }
                if secret(state, &quad.window) {
                    asked.refuse(NOT_WORKED);
                    continue;
                }
                // Not while the buddy holds a press: until it is let go, the seat gives every move,
                // press and scroll to the window it began in (smithay's `ClickGrab`), and the
                // assistant's landed there, where it was not asked -- on the Mac's desktop, the
                // window under the Mac's own mouse button.
                if state.seat.get_pointer().is_some_and(|p| p.is_grabbed()) {
                    asked.refuse(PRESS_HELD);
                    continue;
                }
                let at = (asked.number("x").unwrap_or(0.5), asked.number("y").unwrap_or(0.5));
                let (window, surface, size) = (quad.window.clone(), quad.surface.clone(), quad.pixels);
                state.focus_window(&window);
                match what.as_str() {
                    "move" => point(state, &surface, size, at, None, time_ms),
                    "click" => {
                        let button = match asked.str("button") {
                            "right" => crate::pointer::BTN_RIGHT,
                            "middle" => 0x112,
                            _ => crate::pointer::BTN_LEFT,
                        };
                        let times = asked.number("count").unwrap_or(1.0).clamp(1.0, 3.0) as u32;
                        point(state, &surface, size, at, None, time_ms);
                        for _ in 0..times {
                            point(state, &surface, size, at, Some((button, true)), time_ms);
                            point(state, &surface, size, at, Some((button, false)), time_ms);
                        }
                    }
                    "drag" => {
                        let to = (asked.number("to_x").unwrap_or(at.0), asked.number("to_y").unwrap_or(at.1));
                        point(state, &surface, size, at, Some((crate::pointer::BTN_LEFT, true)), time_ms);
                        for step in 1..=8 {
                            let f = step as f64 / 8.0;
                            point(state, &surface, size, (at.0 + (to.0 - at.0) * f, at.1 + (to.1 - at.1) * f), None, time_ms);
                        }
                        point(state, &surface, size, to, Some((crate::pointer::BTN_LEFT, false)), time_ms);
                    }
                    _ => {
                        point(state, &surface, size, at, None, time_ms);
                        scroll(state, asked.number("dx").unwrap_or(0.0), asked.number("dy").unwrap_or(0.0), time_ms);
                    }
                }
                asked.answer(json!({ "done": what, "window": id }));
            }
            "type" | "key" => {
                // Into the window the request is about, as a click is -- never into whatever has
                // the keyboard when there is none: with no window on show but the assistant's
                // own, its own field was typed into (asked to count to 3000, the small model typed
                // "12345678910" into the chat's field, where Send sent it as the next question;
                // 2026-12-04), and a window number that is not there typed into the window
                // focused. Refused, the model is told why and says so.
                let window = window_of(state, &asked).and_then(|id| state.space.elements().find(|w| state.layout.id_of(w) == Some(id)).cloned());
                let Some(window) = window else {
                    let why = if asked.number("window").is_some() { "no such window" } else { "no window to type into: none is on show but the assistant's own" };
                    asked.refuse(why);
                    continue;
                };
                // Nor into the assistant's own, named: refused the window looked at, the model
                // named its own chat window's number and typed there all the same (2026-12-04).
                if is_own(&window) {
                    asked.refuse(OWN_WINDOW);
                    continue;
                }
                if secret(state, &window) {
                    asked.refuse(NOT_WORKED);
                    continue;
                }
                let had_keys = state.seat.get_keyboard().and_then(|k| k.current_focus());
                state.focus_window(&window);
                if what == "type" {
                    let text = crate::dictate::plain_punctuation(asked.str("text"));
                    let pieces = typing(&text);
                    // A window just given the keyboard has not yet said which of its fields is
                    // in use (its text input's `enable`, answered to the `enter` it was just
                    // sent), and until it has, text it is given goes on spare keys -- where
                    // SpatiMesh wrote U+F602 for 😂. So text with no key waits for that, as long
                    // as `TEXT_INPUT_WAIT` and no longer, on the room's own turns.
                    let moved = state.seat.get_keyboard().and_then(|k| k.current_focus()) != had_keys;
                    let seat = state.seat.clone();
                    if moved && pieces.iter().any(|p| matches!(p, Typed::Text(_))) && !crate::typed_text::takes_text(&seat) {
                        OWED_TYPING.with(|owed| {
                            *owed.borrow_mut() = Some(OwedTyping { asked, window, pieces, until: std::time::Instant::now() + TEXT_INPUT_WAIT });
                        });
                        // Nothing more is done until it is typed: what was asked after it waits
                        // behind it, before anything asked since.
                        let mut waiting = ASKED.lock().unwrap();
                        let since = std::mem::take(&mut *waiting);
                        waiting.extend(queue.drain(..));
                        waiting.extend(since);
                        break;
                    }
                    let skipped = type_pieces(state, pieces, time_ms);
                    asked.answer(typed_answer(skipped));
                } else {
                    match keys_of(asked.str("keys")) {
                        Some((code, shift, ctrl, alt, logo)) => {
                            stroke_keys(state, code, shift, ctrl, alt, logo, time_ms);
                            asked.answer(json!({ "done": "key" }));
                        }
                        None => asked.refuse("not keys this keyboard has"),
                    }
                }
            }
            // The page a window shows, asked in Chromium's DevTools protocol (`crate::page`).
            "page" | "page_events" | "page_close" => {
                let window = window_of(state, &asked).and_then(|id| state.space.elements().find(|w| state.layout.id_of(w) == Some(id)).cloned().map(|w| (id, w)));
                let Some((id, window)) = window else {
                    asked.refuse("no such window");
                    continue;
                };
                // Never its own, nor one it may not see or work: SpatiKey's, a profile's lock.
                if is_own(&window) {
                    asked.refuse(OWN_WINDOW);
                    continue;
                }
                if secret(state, &window) {
                    asked.refuse(NOT_WORKED);
                    continue;
                }
                match what.as_str() {
                    "page" => match window.toplevel() {
                        Some(toplevel) => crate::page::ask(id, toplevel.wl_surface(), asked),
                        None => asked.refuse("that window has no page the assistant can work with"),
                    },
                    "page_events" => crate::page::events(id, asked),
                    _ => {
                        let closed = crate::page::close(id);
                        asked.answer(json!({ "done": "page_close", "window": id, "was_open": closed }));
                    }
                }
            }
            // An address of the web opened in SpatiMesh, answered once the room sees where.
            "open_link" => {
                let before = meshes(state);
                let reply = crate::own::open_link_for_assistant(state, asked.str("url"), asked.get("new_window").and_then(Value::as_bool) == Some(true));
                let reply: Value = serde_json::from_str(&reply).unwrap_or(Value::Null);
                if reply.get("error").is_some() {
                    asked.answer(reply);
                } else {
                    OPENING.lock().unwrap().push((asked, before, std::time::Instant::now()));
                }
            }
            // The host that keeps its mind (`crate::remote::side`): something for it, and which
            // hosts are linked.
            "host" => {
                crate::remote::side::say(asked.str("to"), asked.get("say").cloned().unwrap_or(Value::Null));
                asked.answer(json!({ "done": "host" }));
            }
            "hosts" => asked.answer(crate::remote::side::linked()),
            "notice" => {
                *NOTICE.lock().unwrap() = Some((asked.str("text").to_string(), std::time::Instant::now()));
                asked.answer(json!({ "done": "notice" }));
            }
            // Something of a window pointed out to the buddy, for them to press themselves.
            "mark" => {
                if asked.get("clear").and_then(Value::as_bool) == Some(true) || asked.get("x").is_none() {
                    if MARK.lock().unwrap().take().is_some() {
                        log::info!("assist: what was pointed out is taken down");
                    }
                    asked.answer(json!({ "done": "mark", "shown": false }));
                    continue;
                }
                let Some(id) = window_of(state, &asked) else {
                    asked.refuse("no such window");
                    continue;
                };
                let Some(quad) = windows.iter().find(|q| state.layout.id_of(&q.window) == Some(id)) else {
                    asked.refuse("that window is not on show: show it first");
                    continue;
                };
                if is_own(&quad.window) {
                    asked.refuse(OWN_WINDOW);
                    continue;
                }
                if secret(state, &quad.window) {
                    asked.refuse(NOT_WORKED);
                    continue;
                }
                let at = (asked.number("x").unwrap_or(0.5).clamp(0.0, 1.0), asked.number("y").unwrap_or(0.5).clamp(0.0, 1.0));
                let label: String = asked.str("label").chars().filter(|c| !c.is_control()).take(MARK_LABEL_MOST).collect();
                log::info!("assist: pointing out ({:.3}, {:.3}) of window {id}, with {} characters by it", at.0, at.1, label.trim().chars().count());
                *MARK.lock().unwrap() = Some(Mark { window: id, at, label: label.trim().to_string(), since: std::time::Instant::now() });
                asked.answer(json!({ "done": "mark", "shown": true, "window": id }));
            }
            "focused" => {
                let id = state.layout.focused_id();
                asked.answer(json!({ "window": id }));
            }
            // The window an action with no window named would be done to.
            // What the buddy is looking at, when the room knows where they look: what they mean
            // by "this" is in front of them, focused or not. Else the one they work in.
            "target" => {
                let looked = asked.number("window").is_none().then(|| sight).flatten().and_then(|sight| {
                    let visible = seeable(state, windows);
                    let quads: Vec<spatiand_render::Quad> = visible
                        .iter()
                        .map(|&k| crate::scene::window_quad(&windows[k].placement, windows[k].pixels.0 as f64 / windows[k].pixels.1.max(1) as f64))
                        .collect();
                    let mut shown = on_show(&quads, sight);
                    for s in shown.iter_mut() {
                        s.quad = visible[s.quad];
                    }
                    looked_at(state, windows, &shown).filter(|&k| !is_own(&windows[k].window)).and_then(|k| state.layout.id_of(&windows[k].window))
                });
                let id = looked.or_else(|| window_of(state, &asked));
                asked.answer(json!({ "window": id }));
            }
            // Its figure: which, what it is doing, whether it is shown. Drawn by the scene
            // (`crate::avatar`) from this.
            // What it says is laid over what it said: a mood leaves the figure chosen as it was,
            // and `wave` counts up, each one a wave.
            "avatar" => {
                let mut figure = FIGURE.lock().unwrap();
                let mut now = figure.take().filter(Value::is_object).unwrap_or_else(|| json!({}));
                if let Some(said) = asked.what.as_object() {
                    for (key, value) in said {
                        match key.as_str() {
                            "do" => {}
                            "wave" if value.as_bool() == Some(true) => {
                                now["waves"] = json!(now.get("waves").and_then(Value::as_u64).unwrap_or(0) + 1);
                            }
                            _ => now[key.as_str()] = value.clone(),
                        }
                    }
                }
                *figure = Some(now);
                asked.answer(json!({ "done": "avatar" }));
            }
            other => asked.refuse(&format!("the room does not know how to {other:?}")),
        }
    }
    events
}

/// **The assistant runs when it is switched on** (`assistant.json` in the settings every machine
/// shares, `"on": true`): started with the session, in the background -- its avatar, its ears
/// and its reminders need no window -- and started again if it goes. Looked at every few seconds,
/// from the frame ([`start_if_switched_on`]); a loop with no frame looks on its events instead.
///
/// Started as the buddy would start it, through the shell, so that each backend gives it what it
/// gives the assistant: its key, and on the Deck the sink its voice is placed by.
fn keep_running(_state: &Spatiand, shell: &spatiand_shell::Shell) -> Option<ShellEvent> {
    static LOOKED: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    {
        let mut looked = LOOKED.lock().unwrap();
        if looked.is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(5)) {
            return None;
        }
        *looked = Some(std::time::Instant::now());
    }
    start_if_switched_on(shell).map(ShellEvent::LaunchOwn)
}

/// When the assistant was last started for being switched on: it is given time to start and say
/// its key before it is started again ([`START_GIVEN`]).
static STARTED: Mutex<Option<std::time::Instant>> = Mutex::new(None);
const START_GIVEN: std::time::Duration = std::time::Duration::from_secs(20);

/// A start made, or held back for [`START_GIVEN`], since a loop with no frame last looked again
/// ([`look_again`]).
static LOOK_AGAIN: AtomicBool = AtomicBool::new(false);

/// **The assistant to start, in the background, if it is switched on and not in the room**: its
/// entry, as the shell has it, with `--background`. What [`keep_running`] looks at every few
/// seconds from the frame, and what a loop with no frame to look from -- the phone's and the
/// Mac's with no glasses, the Mac's desktop in 2D mode -- asks on its events instead: that state
/// come to, the setting changed ([`SETTING`]), the assistant gone ([`left`]), a start's time over
/// ([`look_again`]). Never more than once in 20 seconds.
pub fn start_if_switched_on(shell: &spatiand_shell::Shell) -> Option<spatiand_shell::AppEntry> {
    if present() || !switched_on() {
        return None;
    }
    let mut started = STARTED.lock().unwrap();
    if started.is_some_and(|at| at.elapsed() < START_GIVEN) {
        LOOK_AGAIN.store(true, Ordering::Relaxed);
        return None;
    }
    let app = shell.own_apps().iter().find(|a| crate::own::is_assistant(a))?;
    log::info!("assist: starting the assistant, which is switched on");
    *started = Some(std::time::Instant::now());
    LOOK_AGAIN.store(true, Ordering::Relaxed);
    let mut background = app.clone();
    background.exec = format!("{} --background", app.exec);
    Some(background)
}

/// **Whether a loop with no frame is to look again** ([`start_if_switched_on`]), once, now that
/// the last start has had its 20 seconds: the assistant may not have come, may have gone in them
/// (its leaving then held back), or the setting may have changed in them. The frame's look every
/// few seconds finds each of these (`keep_running`); without one, an assistant that went soon
/// after it was started was not started again until glasses came. A deadline of its own, looked
/// at on the pass the loop makes anyway: a flag read, and the clock only for those 20 seconds.
#[cfg_attr(not(any(target_os = "android", target_os = "macos")), allow(dead_code))] // the Mac's and the Beam Pro's loop
pub fn look_again() -> bool {
    LOOK_AGAIN.load(Ordering::Relaxed) && STARTED.lock().unwrap().is_none_or(|at| at.elapsed() >= START_GIVEN) && LOOK_AGAIN.swap(false, Ordering::Relaxed)
}

/// The assistant's setting's file, in the folder every machine shares.
pub const SETTING: &str = "assistant.json";

/// The assistant has left the room since this was last asked: for a loop with no frame to look
/// from, to start it again if it is still switched on ([`start_if_switched_on`]).
#[cfg_attr(not(any(target_os = "android", target_os = "macos")), allow(dead_code))] // the Mac's and the Beam Pro's loop
pub fn left() -> bool {
    LEFT.swap(false, Ordering::Relaxed)
}

static LEFT: AtomicBool = AtomicBool::new(false);

/// Whether the buddy has switched the assistant on.
pub fn switched_on() -> bool {
    let path = spatiand_sync::default_folders().0.join(SETTING);
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v.get("on").and_then(Value::as_bool))
        .unwrap_or(false)
}

/// The assistant's figure, as it last asked for it.
pub static FIGURE: Mutex<Option<Value>> = Mutex::new(None);

/// What the assistant asked the room to show on its notice card, and since when.
static NOTICE: Mutex<Option<(String, std::time::Instant)>> = Mutex::new(None);

/// **Something pointed out to the buddy** (`{"do": "mark"}`): a ring on a place of a window,
/// with a few words by it, for them to press themselves -- the assistant showing how, not
/// doing it.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    /// The layout's id of the window it is on.
    pub window: usize,
    /// Where, in the window's own surface: fractions from its top left.
    pub at: (f64, f64),
    pub label: String,
    pub since: std::time::Instant,
}

static MARK: Mutex<Option<Mark>> = Mutex::new(None);
/// How long a mark nobody pressed stays: looked at when it is drawn, not timed.
const MARK_FOR: std::time::Duration = std::time::Duration::from_secs(300);
const MARK_LABEL_MOST: usize = 60;
/// How near a press counts as on it, in window heights: the ring's own reach and a little.
pub const MARK_REACH: f64 = 0.075;

/// What is pointed out now, if anything: until pressed, taken back, another is asked for, or
/// five minutes.
pub fn mark() -> Option<Mark> {
    let mut mark = MARK.lock().unwrap();
    if mark.as_ref().is_some_and(|m| m.since.elapsed() > MARK_FOR) {
        *mark = None;
    }
    mark.clone()
}

/// The buddy pressed `window` at `at` (fractions of its surface, which is `aspect` times as
/// wide as tall): where the mark is, the mark has done its work -- taken down, and the
/// assistant told, so that it may show the next thing. The press itself goes to the window as
/// any other.
pub fn mark_pressed(window: usize, at: (f64, f64), aspect: f64) -> bool {
    let mut mark = MARK.lock().unwrap();
    let on = mark.as_ref().is_some_and(|m| m.window == window && (((at.0 - m.at.0) * aspect).powi(2) + (at.1 - m.at.1).powi(2)).sqrt() <= MARK_REACH);
    if on {
        *mark = None;
        drop(mark);
        log::info!("assist: the buddy pressed what was pointed out in window {window}");
        tell(json!({ "mark": { "pressed": true, "window": window } }));
    }
    on
}

/// The assistant's card, if it has one up: for a minute, or until pressed.
pub fn notice() -> String {
    let mut n = NOTICE.lock().unwrap();
    match n.as_ref() {
        Some((text, at)) if at.elapsed() < std::time::Duration::from_secs(60) => text.clone(),
        Some(_) => {
            *n = None;
            String::new()
        }
        None => String::new(),
    }
}

/// The card was pressed: put away, and the assistant told.
pub fn notice_pressed() -> bool {
    let had = NOTICE.lock().unwrap().take().is_some();
    if had {
        tell(json!({ "notice_pressed": true }));
    }
    had
}

/// Links asked to be opened and not yet answered: the question, SpatiMesh's windows as they
/// were (number and title), and when it was asked.
static OPENING: Mutex<Vec<(Asked, Vec<(usize, String)>, std::time::Instant)>> = Mutex::new(Vec::new());

/// How long the room looks for the window a link opened in: a SpatiMesh that is running shows
/// it within a second; one that has to start takes longer, and is waited for longer.
const OPEN_WAIT: std::time::Duration = std::time::Duration::from_secs(4);
const OPEN_WAIT_STARTING: std::time::Duration = std::time::Duration::from_secs(12);

/// SpatiMesh's windows, here or from a host: each one's number and its title.
fn meshes(state: &Spatiand) -> Vec<(usize, String)> {
    let is = |app: &str| app == crate::audio::CHROMIUM_APP_ID || app.ends_with(&format!(".{}", crate::audio::CHROMIUM_APP_ID));
    state
        .space
        .elements()
        .filter(|w| !crate::embed::is_guest_window(state, w) && is(&state.app_id_of(w).unwrap_or_default()))
        .filter_map(|w| Some((state.layout.id_of(w)?, state.title_of(w).unwrap_or_default())))
        .collect()
}

/// Which window a link came to, by SpatiMesh's windows `before` and `now`: a new one; else the
/// one whose title changed (a new tab shown in it). None while neither is seen.
fn opened_in(before: &[(usize, String)], now: &[(usize, String)]) -> Option<(usize, bool)> {
    if let Some((id, _)) = now.iter().find(|(id, _)| !before.iter().any(|(b, _)| b == id)) {
        return Some((*id, true));
    }
    now.iter().find(|(id, title)| before.iter().any(|(b, was)| b == id && was != title)).map(|(id, _)| (*id, false))
}

/// The links asked for, each answered once the room sees the window it came to, or once it
/// has had its wait. Looked at as the room answers its questions, each frame: a deadline of
/// each one's own, not a timer.
fn tend_opening(state: &Spatiand) {
    let mut opening = OPENING.lock().unwrap();
    if opening.is_empty() {
        return;
    }
    let now = meshes(state);
    for (asked, before, at) in std::mem::take(&mut *opening) {
        let wait = if before.is_empty() { OPEN_WAIT_STARTING } else { OPEN_WAIT };
        match opened_in(&before, &now) {
            Some((id, new)) => asked.answer(json!({ "ok": true, "window": id, "new_window": new })),
            None if at.elapsed() >= wait => asked.answer(json!({ "ok": true })),
            None => opening.push((asked, before, at)),
        }
    }
}

/// The closes asked for, answered once their window has gone, or once it has had
/// [`CLOSE_WAIT`] to go and has not. Looked at as the room answers its questions, each frame:
/// a deadline of each close's own, not a timer.
fn tend_closing(state: &Spatiand) {
    let mut closing = CLOSING.lock().unwrap();
    if closing.is_empty() {
        return;
    }
    for (asked, id, at) in std::mem::take(&mut *closing) {
        let gone = !state.space.elements().any(|w| state.layout.id_of(w) == Some(id));
        match close_answer(id, gone, at.elapsed()) {
            Some(answer) => asked.answer(answer),
            None => closing.push((asked, id, at)),
        }
    }
}

/// What a close is answered, the window `gone` or not after `waited`: done once it has gone; asked
/// and still open once it has had [`CLOSE_WAIT`]; nothing yet before.
fn close_answer(id: usize, gone: bool, waited: std::time::Duration) -> Option<Value> {
    if gone {
        Some(json!({ "done": "close", "window": id }))
    } else if waited >= CLOSE_WAIT {
        Some(json!({ "done": "close", "window": id, "asked": true, "still_open": true }))
    } else {
        None
    }
}

/// How long typing waits for a window just given the keyboard to say which of its fields is in
/// use. Chromium says so within a frame or two of being told it has the keyboard.
const TEXT_INPUT_WAIT: std::time::Duration = std::time::Duration::from_millis(150);

/// Typing asked for into a window just given the keyboard, waiting for its field
/// ([`TEXT_INPUT_WAIT`]).
struct OwedTyping {
    asked: Asked,
    window: smithay::desktop::Window,
    pieces: Vec<Typed>,
    until: std::time::Instant,
}

thread_local! {
    // The room's loop's own: it holds a window.
    static OWED_TYPING: std::cell::RefCell<Option<OwedTyping>> = const { std::cell::RefCell::new(None) };
}

/// The typing that waits for its window's field, typed and answered once the field is in use
/// or the wait is over -- looked at as the room answers its questions, each turn: a deadline of
/// its own, not a timer. False while it still waits.
fn tend_typing(state: &mut Spatiand, time_ms: u32, shown: &Shown) -> bool {
    let Some(owed) = OWED_TYPING.with(|owed| owed.borrow_mut().take()) else { return true };
    // A menu opened meanwhile has the keys: what was asked before it is typed once it has closed,
    // as it always was, and what was asked after waits behind it.
    if shown.menu {
        OWED_TYPING.with(|slot| *slot.borrow_mut() = Some(owed));
        return false;
    }
    let seat = state.seat.clone();
    let there = state.space.elements().any(|w| *w == owed.window);
    let has_keys = state.keyboard_target_for(&owed.window).is_some_and(|target| seat.get_keyboard().and_then(|k| k.current_focus()) == Some(target));
    if !there {
        owed.asked.refuse("the window went before the text could be typed");
        return true;
    }
    if !has_keys {
        owed.asked.refuse("the window lost the keyboard before the text could be typed");
        return true;
    }
    if !crate::typed_text::takes_text(&seat) && std::time::Instant::now() < owed.until {
        OWED_TYPING.with(|slot| *slot.borrow_mut() = Some(owed));
        return false;
    }
    // Its field in use, or the wait over: what cannot then be typed whole -- a character above
    // U+FFFF, to a program that speaks text input with no field in use -- is counted, not typed
    // wrongly (`typed_text::type_text_counted`).
    let skipped = type_pieces(state, owed.pieces, time_ms);
    owed.asked.answer(typed_answer(skipped));
    true
}

/// Type the pieces into whatever has the keyboard. How many characters were not typed.
fn type_pieces(state: &mut Spatiand, pieces: Vec<Typed>, time_ms: u32) -> usize {
    let mut skipped = 0;
    for piece in pieces {
        match piece {
            Typed::Key(stroke) => stroke_keys(state, stroke.code, stroke.shift, false, false, false, time_ms),
            Typed::Text(text) => {
                let seat = state.seat.clone();
                skipped += crate::typed_text::type_text_counted(&seat, state, &text, time_ms);
            }
            Typed::Skipped(n) => skipped += n,
        }
    }
    skipped
}

/// What typing is answered: what could not be typed is said -- "typed" of "日本語" that typed
/// nothing was taken as done.
fn typed_answer(skipped: usize) -> Value {
    let mut answer = json!({ "done": "type" });
    if skipped > 0 {
        answer["skipped"] = json!(skipped);
    }
    answer
}

/// A piece of text as the assistant's typing, and dictation's in the room, types it.
#[derive(Debug, PartialEq)]
pub(crate) enum Typed {
    /// On the keyboard's own key.
    Key(spatiand_shell::keyboard::Stroke),
    /// Characters no key types -- "日本語", an emoji, "ß" -- given as text, as the on-screen
    /// keyboard's emoji are (`crate::typed_text`).
    Text(String),
    /// Control characters, which nothing types.
    Skipped(usize),
}

/// `text` in the pieces it is typed in, in its order: a character on a key of the room's keymap
/// as that key, so a program that reads keys (a terminal, a game, a shortcut) gets real key
/// presses for plain text; the rest -- "é", "日本", an emoji -- as text, as written. A line's end
/// of a carriage return, alone or before a line feed, is one Enter.
pub(crate) fn typing(text: &str) -> Vec<Typed> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut pieces = Vec::new();
    for c in text.chars() {
        let piece = match spatiand_shell::keyboard::stroke_for(c) {
            Some(stroke) => Typed::Key(stroke),
            None if c.is_control() => Typed::Skipped(1),
            None => Typed::Text(c.to_string()),
        };
        match (pieces.last_mut(), piece) {
            (Some(Typed::Text(run)), Typed::Text(more)) => run.push_str(&more),
            (Some(Typed::Skipped(n)), Typed::Skipped(more)) => *n += more,
            (_, piece) => pieces.push(piece),
        }
    }
    pieces
}

/// The windows in the room, as the assistant is told them.
fn window_list(state: &Spatiand, windows: &[crate::scene::WindowQuad]) -> Vec<Value> {
    let focused = state.layout.focused_id();
    state
        .space
        .elements()
        .filter_map(|w| {
            // The inside of another window's place is shown as part of that one.
            if crate::embed::is_guest_window(state, w) {
                return None;
            }
            let id = state.layout.id_of(w)?;
            let size = windows.iter().find(|q| &q.window == w).map(|q| q.pixels);
            let private = secret(state, w);
            let mut listed = json!({
                "window": id,
                "app": state.app_id_of_id(id).unwrap_or_default(),
                "title": if private { String::new() } else { state.title_of(w).unwrap_or_default() },
                "private": private,
                "focused": focused == Some(id),
                "hidden": state.layout.is_hidden(w),
                "pinned": state.layout.is_pinned(w),
                "own": is_own(w),
                "size": size.map(|(w, h)| json!([w, h])),
            });
            // Not a window in the room but the room itself: an immersive film all round.
            if is_surroundings(w) {
                listed["surroundings"] = json!(true);
            }
            Some(listed)
        })
        .collect()
}

/// What the assistant is told when it would work its own chat window -- type, press keys, click,
/// scroll or drag in it: its own field typed into is a question sent to itself. Read and looked
/// at, it may be.
const OWN_WINDOW: &str = "that is your own chat window: you do not type, press keys or click in it";

/// The window a question is about: its `window`, else the one the buddy is working in -- the
/// focused one, unless that is the assistant's own (they have just been typing to it) or hidden,
/// and then the one on top of the others.
fn window_of(state: &Spatiand, asked: &Asked) -> Option<usize> {
    if let Some(id) = asked.number("window").map(|n| n as usize) {
        return state.space.elements().any(|w| state.layout.id_of(w) == Some(id)).then_some(id);
    }
    let focused = state.space.elements().find(|w| state.layout.id_of(w) == state.layout.focused_id() && state.layout.focused_id().is_some());
    if let Some(w) = focused.filter(|w| !is_own(w) && !state.layout.is_hidden(w)) {
        return state.layout.id_of(w);
    }
    // The space lists windows bottom to top: the last that is not the assistant's.
    state.space.elements().filter(|w| !is_own(w) && !state.layout.is_hidden(w)).last().and_then(|w| state.layout.id_of(w))
}

/// A window's own account of itself, answered when it comes (or with what the room knows, if it
/// does not come in time).
fn describe(state: &Spatiand, id: usize, asked: Asked) {
    let window = state.space.elements().find(|w| state.layout.id_of(w) == Some(id)).cloned();
    let app = state.app_id_of_id(id).unwrap_or_default();
    let title = window.as_ref().and_then(|w| state.title_of(w)).unwrap_or_default();
    // With the windows shown in its places: a PDF SpatiLoupe shows through SpatiMesh.
    let own = window.as_ref().and_then(|w| w.toplevel()).and_then(|t| crate::embed::ask_description(state, t.wl_surface()));
    // (One of this Mac's own is asked through its application, whatever its surface has of
    // the protocol: see `dictate`.)
    #[cfg(target_os = "macos")]
    let own = crate::mac::describe_window(window.as_ref(), &app).or(own);
    let basic = json!({ "app": app, "title": title });
    match own {
        Some(answer) => {
            std::thread::spawn(move || {
                let said = answer.recv_timeout(std::time::Duration::from_secs(2)).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok());
                let mut said = said.filter(Value::is_object).unwrap_or_else(|| json!({}));
                for key in ["app", "title"] {
                    if said.get(key).and_then(Value::as_str).unwrap_or_default().is_empty() {
                        said[key] = basic[key].clone();
                    }
                }
                asked.answer(said);
            });
        }
        None => asked.answer(basic),
    }
}

/// **A window's picture as the buddy is shown it**, at most `largest` pixels across, as PNG: the
/// part `part` of it (`[u0, u1, v0, v1]`, fractions from its top left), at the window's own
/// pixels or fewer.
///
/// Drawn by the room's own drawing of the window, on its own into a buffer of that size, and
/// read back (`window_menu::drawn_alone`): the same for every kind of window on every platform
/// -- a picture the GPU only samples (a hardware decoder's, an EXTERNAL texture), one swapped in
/// at the draw (a host's window, the phone's apps', the Mac's own), a surface with a picture for
/// each eye (its left eye's), its subsurfaces and menus over it. Reading the window's texture
/// back as a 2D one, as this did until 2026-12-22, could read none of the first, the wrong part
/// of a swapped one, both eyes of the third, and nothing of the fourth.
fn picture(
    renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
    scene: &crate::scene::Scene,
    quad: &crate::scene::WindowQuad,
    largest: u32,
    part: [f32; 4],
) -> Result<(Vec<u8>, u32, u32), String> {
    // A picture of it, or of a menu or subsurface over it, that this GL cannot draw as it is.
    if (quad.external || quad.popups.iter().any(|p| p.external)) && !scene.quads().draws_external() {
        return Err(NOT_DRAWN.into());
    }
    // `SPATIAND_PICTURE_FAILS=<why>`: no window's own picture can be drawn, for a rig to see
    // what is given instead (`tools/spatipal-e2e.py`, case `sightshown`).
    if let Ok(why) = std::env::var("SPATIAND_PICTURE_FAILS") {
        return Err(why);
    }
    let own = crate::scene::window_picture_size(quad);
    let [u0, u1, v0, v1] = part;
    let across = (own.0 as f32 * (u1 - u0).max(0.0)).round().max(1.0);
    let down = (own.1 as f32 * (v1 - v0).max(0.0)).round().max(1.0);
    // At the window's own pixels -- no wider than asked, nor taller than twice that.
    let scale = (largest as f32 / across).min(2.0 * largest as f32 / down).min(1.0);
    let size = (((across * scale).round() as u32).max(1), ((down * scale).round() as u32).max(1));
    let pixels = crate::window_menu::drawn_alone(renderer, scene, quad, size, part)?;
    let image = image::RgbaImage::from_raw(size.0, size.1, pixels).ok_or("the window's picture was the wrong size")?;
    encode(image, largest)
}

/// Why a window's picture is not given when the room cannot draw it either: what the buddy is
/// shown of it is not its picture, and is not given in its place.
const NOT_DRAWN: &str = "the window's picture is one the graphics here can only sample as an external image, and this room has no way to draw those: it is not shown as it is";

/// **Said once for each window and reason** that a picture of it could not be given: why the
/// assistant was not shown it. No title: what a window shows is not the log's.
fn no_picture(window: Option<usize>, why: &str) {
    static SAID: Mutex<Vec<(Option<usize>, String)>> = Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap();
    if said.iter().any(|(w, said)| *w == window && said == why) {
        return;
    }
    said.push((window, why.to_string()));
    let what = window.map_or("the view".to_string(), |w| format!("window {w}"));
    // Refused by the room's rule, or with no room on show, it is no fault.
    if [NOT_SEEN, VIEW_NOT_SEEN, NO_VIEW, NO_SURROUNDINGS].contains(&why) {
        log::info!("assist: no picture of {what}: {why}");
    } else {
        log::warn!("assist: no picture of {what}: {why}");
    }
}

/// Whether a window is the surroundings: a surface that has become the environment -- an
/// immersive film -- and is not put away. It is no panel in the room, and is not among the
/// windows drawn (`scene::collect_windows`); it is seen in the view.
fn is_surroundings(window: &smithay::desktop::Window) -> bool {
    use smithay::wayland::seat::WaylandFocus;
    window.wl_surface().is_some_and(|surface| crate::xr::state_of(&surface).is_environment())
}

/// The surroundings' window, if there are any and they are not put away.
fn surroundings(state: &Spatiand) -> Option<usize> {
    state.space.elements().filter(|w| !state.layout.is_hidden(w)).find(|w| is_surroundings(w)).and_then(|w| state.layout.id_of(w))
}

/// The pointer on a window at a fraction of it across and down, with a button going down or up.
fn point(
    state: &mut Spatiand,
    surface: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
    size: (u32, u32),
    at: (f64, f64),
    button: Option<(u32, bool)>,
    time_ms: u32,
) {
    use smithay::input::pointer::{ButtonEvent, MotionEvent};
    use smithay::utils::{Point, SERIAL_COUNTER};
    let Some(pointer) = state.seat.get_pointer() else { return };
    let location = Point::from((at.0.clamp(0.0, 1.0) * size.0 as f64, at.1.clamp(0.0, 1.0) * size.1 as f64));
    pointer.motion(state, Some((surface.clone(), Point::from((0.0, 0.0)))), &MotionEvent { location, serial: SERIAL_COUNTER.next_serial(), time: time_ms });
    pointer.frame(state);
    if let Some((button, pressed)) = button {
        let button_state = if pressed { smithay::backend::input::ButtonState::Pressed } else { smithay::backend::input::ButtonState::Released };
        pointer.button(state, &ButtonEvent { button, state: button_state, serial: SERIAL_COUNTER.next_serial(), time: time_ms });
        pointer.frame(state);
        crate::x_server::at_a_button(&state.seat);
    }
}

/// Scroll where the pointer is, in pixels: down and right are positive.
fn scroll(state: &mut Spatiand, dx: f64, dy: f64, time_ms: u32) {
    use smithay::backend::input::{Axis, AxisSource};
    use smithay::input::pointer::AxisFrame;
    let Some(pointer) = state.seat.get_pointer() else { return };
    crate::x_server::before_a_scroll(&state.seat.clone(), state, time_ms);
    let mut frame = AxisFrame::new(time_ms).source(AxisSource::Finger);
    if dx != 0.0 {
        frame = frame.value(Axis::Horizontal, dx);
    }
    if dy != 0.0 {
        frame = frame.value(Axis::Vertical, dy);
    }
    pointer.axis(state, frame);
    pointer.frame(state);
}

/// A key, with modifiers held around it.
/// One key, with Shift held if `shift`: SpatiKey's typing (`crate::spatikey`).
pub fn stroke(state: &mut Spatiand, code: u32, shift: bool, time_ms: u32) {
    stroke_keys(state, code, shift, false, false, false, time_ms);
}

fn stroke_keys(state: &mut Spatiand, code: u32, shift: bool, ctrl: bool, alt: bool, logo: bool, time_ms: u32) {
    use spatiand_shell::keyboard as kb;
    let held: Vec<u32> = [(ctrl, kb::KEY_LEFTCTRL), (alt, kb::KEY_LEFTALT), (shift, kb::KEY_LEFTSHIFT), (logo, 125)]
        .iter()
        .filter(|(on, _)| *on)
        .map(|(_, code)| *code)
        .collect();
    for c in &held {
        press(state, *c, true, time_ms);
    }
    press(state, code, true, time_ms);
    press(state, code, false, time_ms);
    for c in held.iter().rev() {
        press(state, *c, false, time_ms);
    }
}

fn press(state: &mut Spatiand, code: u32, pressed: bool, time_ms: u32) {
    use smithay::backend::input::KeyState;
    use smithay::input::keyboard::{FilterResult, Keycode};
    use smithay::utils::SERIAL_COUNTER;
    state.attention.stir();
    let Some(keyboard) = state.seat.get_keyboard() else { return };
    let key_state = if pressed { KeyState::Pressed } else { KeyState::Released };
    keyboard.input::<(), _>(state, Keycode::new(code + 8), key_state, SERIAL_COUNTER.next_serial(), time_ms, |_, _, _| FilterResult::Forward);
}

/// Keys as a person writes them -- `enter`, `ctrl+l`, `cmd+shift+t`, `pagedown`, `a` -- as an
/// evdev code and the modifiers held: (code, shift, ctrl, alt, logo).
fn keys_of(text: &str) -> Option<(u32, bool, bool, bool, bool)> {
    let (mut shift, mut ctrl, mut alt, mut logo) = (false, false, false, false);
    let mut code = None;
    for part in text.split('+').map(|p| p.trim().to_lowercase()) {
        match part.as_str() {
            "shift" => shift = true,
            "ctrl" | "control" => ctrl = true,
            "alt" | "option" | "opt" => alt = true,
            "cmd" | "command" | "super" | "logo" | "meta" | "win" => logo = true,
            name => {
                code = Some(match name {
                    "enter" | "return" => 28,
                    "escape" | "esc" => 1,
                    "tab" => 15,
                    "backspace" => 14,
                    "delete" | "del" => 111,
                    "space" => 57,
                    "up" => 103,
                    "down" => 108,
                    "left" => 105,
                    "right" => 106,
                    "home" => 102,
                    "end" => 107,
                    "pageup" => 104,
                    "pagedown" => 109,
                    f if f.starts_with('f') && f.len() <= 3 && f[1..].parse::<u32>().is_ok() => {
                        let n: u32 = f[1..].parse().ok()?;
                        match n {
                            1..=10 => 58 + n,
                            11 => 87,
                            12 => 88,
                            _ => return None,
                        }
                    }
                    one if one.chars().count() == 1 => {
                        let stroke = spatiand_shell::keyboard::stroke_for(one.chars().next()?)?;
                        shift |= stroke.shift;
                        stroke.code
                    }
                    _ => return None,
                })
            }
        }
    }
    Some((code?, shift, ctrl, alt, logo))
}

// --- what the buddy sees ---

/// Where the buddy is looking from: the head as the frame is drawn, and the eyes' field. The
/// backend hands it to [`serve`] so that "what do you see" is answered with what is in front of
/// them, not with everything a window holds.
#[derive(Clone, Copy, Debug)]
pub struct Sight {
    pub orientation: glam::DQuat,
    pub stereo: spatiand_render::StereoConfig,
}

/// One window as the buddy sees it now.
#[derive(Clone, Debug, PartialEq)]
pub struct OnShow {
    /// Its index among the windows drawn.
    pub quad: usize,
    /// The part of it inside the view, `[u0, u1, v0, v1]`: fractions of the window, from its top
    /// left. `[0, 1, 0, 1]` when all of it is in view.
    pub part: [f32; 4],
    /// How much of the view it fills, not hidden behind another window: 0 to 1.
    pub share: f32,
    /// It is what the middle of the view falls on.
    pub centre: bool,
}

/// The windows in view, from the left eye: the part of each inside its field (a grid of points
/// on the window, each projected), and how much of the view each fills in front of the others
/// (a grid of rays from the eye, each finding the window drawn on top there). Hidden windows are not
/// drawn, so are not here.
pub fn on_show(quads: &[spatiand_render::Quad], sight: &Sight) -> Vec<OnShow> {
    use glam::{DVec3, Vec4};
    let eye = spatiand_render::eye_for(spatiand_render::EyeSide::Left, sight.orientation, DVec3::ZERO, &sight.stereo);
    let vp = eye.view_projection();
    let (tx, ty) = ((sight.stereo.h_fov_deg / 2.0).to_radians().tan(), (sight.stereo.v_fov_deg() / 2.0).to_radians().tan());
    // How much of the view each fills: rays across it.
    let (across, down) = (64usize, 36usize);
    let mut hits = vec![0usize; quads.len()];
    let mut centre = None;
    for j in 0..=down {
        for i in 0..=across {
            let (x, y) = (2.0 * i as f64 / across as f64 - 1.0, 1.0 - 2.0 * j as f64 / down as f64);
            let direction = (sight.orientation * DVec3::new(1.0, -x * tx, y * ty)).normalize();
            let ray = spatiand_render::Ray { origin: eye.position, direction };
            if let Some(k) = drawn_on_top(&ray, quads) {
                hits[k] += 1;
                if i == across / 2 && j == down / 2 {
                    centre = Some(k);
                }
            }
        }
    }
    let total = ((across + 1) * (down + 1)) as f32;
    let mut out = Vec::new();
    for (k, quad) in quads.iter().enumerate() {
        // The part inside the field: points on the window that project inside it.
        let n = 48;
        let (mut u0, mut u1, mut v0, mut v1) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
        for j in 0..=n {
            for i in 0..=n {
                let (u, v) = (i as f64 / n as f64, j as f64 / n as f64);
                let p = point_on(quad, u, v);
                let clip = vp * Vec4::new(p.x as f32, p.y as f32, p.z as f32, 1.0);
                if clip.w > 0.0 && (clip.x / clip.w).abs() <= 1.0 && (clip.y / clip.w).abs() <= 1.0 {
                    u0 = u0.min(u as f32);
                    u1 = u1.max(u as f32);
                    v0 = v0.min(v as f32);
                    v1 = v1.max(v as f32);
                }
            }
        }
        if u0 > u1 || hits[k] == 0 && centre != Some(k) {
            continue;
        }
        // Out to the edge of the field, half a step past the last point inside it.
        let half = 0.5 / n as f32;
        let widen = |a: f32, inward: bool| if inward { (a - half).max(0.0) } else { (a + half).min(1.0) };
        let part = [if u0 > 0.0 { widen(u0, true) } else { 0.0 }, if u1 < 1.0 { widen(u1, false) } else { 1.0 }, if v0 > 0.0 { widen(v0, true) } else { 0.0 }, if v1 < 1.0 { widen(v1, false) } else { 1.0 }];
        out.push(OnShow { quad: k, part, share: hits[k] as f32 / total, centre: centre == Some(k) });
    }
    out
}

/// Which of the windows a ray is on is the one drawn on top there: by the order they are drawn in
/// (`crate::pointer::drawn_order`), told here from their quads -- one that is flat is pinned to the
/// glass, and a bent one's radius is its distance.
fn drawn_on_top(ray: &spatiand_render::Ray, quads: &[spatiand_render::Quad]) -> Option<usize> {
    let nearness = |k: usize| quads[k].bend.map_or(f64::INFINITY, |bend| -bend.radius);
    (0..quads.len())
        .filter(|&k| spatiand_render::intersect_quad(ray, &quads[k]).is_some())
        .max_by(|&a, &b| nearness(a).total_cmp(&nearness(b)).then(a.cmp(&b)))
}

/// The point of a window at `u` across and `v` down (fractions from its top left), in the room:
/// on the cylinder it is drawn bent round the buddy by (`spatiand_render::Bend`), or on its plane.
fn point_on(quad: &spatiand_render::Quad, u: f64, v: f64) -> glam::DVec3 {
    let (y, z) = ((0.5 - u) * quad.width, (0.5 - v) * quad.height);
    let local = match quad.bend {
        Some(bend) => crate::window::on_cylinder(bend.radius, y + bend.offset, z).0,
        None => glam::DVec3::new(0.0, y, z),
    };
    quad.centre + quad.orientation * local
}

/// The windows that count for what the buddy sees: those on show, **without the assistant's own**
/// -- its chat window is looked through, not at: asked "what do I see?" while it is in front of a
/// page (it opens where the buddy looks), the page is what is meant. Its own window only when
/// there is no other. Never one it may not see ([`secret_by`]).
fn seeable(state: &Spatiand, windows: &[crate::scene::WindowQuad]) -> Vec<usize> {
    let shown: Vec<usize> =
        (0..windows.len()).filter(|&k| !state.layout.is_hidden(&windows[k].window) && !secret(state, &windows[k].window)).collect();
    let theirs: Vec<usize> = shown.iter().copied().filter(|&k| !is_own(&windows[k].window)).collect();
    if theirs.is_empty() {
        shown
    } else {
        theirs
    }
}

/// The window the buddy is looking at, among those on show: the one in the middle of the view;
/// else the focused one, if it is in view; else the one filling the most of it. Never the
/// assistant's own chat window unless it is the only one.
fn looked_at(state: &Spatiand, windows: &[crate::scene::WindowQuad], shown: &[OnShow]) -> Option<usize> {
    let theirs: Vec<&OnShow> = shown.iter().filter(|s| !is_own(&windows[s.quad].window)).collect();
    let pick = |list: &[&OnShow]| -> Option<usize> {
        if let Some(c) = list.iter().find(|s| s.centre) {
            return Some(c.quad);
        }
        let focused = state.layout.focused_id();
        if let Some(f) = list.iter().find(|s| focused.is_some() && state.layout.id_of(&windows[s.quad].window) == focused) {
            return Some(f.quad);
        }
        list.iter().max_by(|a, b| a.share.partial_cmp(&b.share).unwrap_or(std::cmp::Ordering::Equal)).map(|s| s.quad)
    };
    pick(&theirs).or_else(|| pick(&shown.iter().collect::<Vec<_>>()))
}

/// `{"do": "seen"}`: **what the buddy sees** -- the window they are looking at as it is shown
/// (its picture cropped to the part in view, at whatever zoom it is drawn at), which part that is,
/// how much of the view it fills, and the other windows in view. With `"window"`, that window's
/// part in view instead (all of it, said as not on show, if it is out of view). With
/// `"view": true`, also the view itself as the left eye was last shown it, every window in it
/// (`view_png`) -- for a question about more than one window. `"picture": false` for the account
/// without pictures. The same in every room, for every kind of window: the room's own picture,
/// not the application's account of itself (that is `describe`).
///
/// **The surroundings** -- an application's picture that has become the environment, an
/// immersive film -- are what is looked at when they are named, or when no window is in the
/// middle of the view (`"surroundings": true`): their picture is what the left eye is shown.
///
/// A picture that cannot be given is said why (`looking_at.picture_error`, `view_error`), and
/// the room says so in its log, once for each window and reason ([`no_picture`]). Where the
/// window's own picture cannot be drawn but the window is in view, what the buddy is shown of
/// it is given instead -- its part of the left eye's frame -- and said to be (`from_view`).
///
/// What it may not see ([`secret_by`]) is neither looked at nor among the others; named, it is
/// said to be private, with no picture and no title. While anything of the kind is shown in the
/// view ([`secret_shown`]), neither the view, nor the surroundings, nor a window's part of the
/// view is given -- looked at again for the frame they are read from ([`view_allowed`]).
fn seen(
    state: &Spatiand,
    windows: &[crate::scene::WindowQuad],
    renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
    scene: &crate::scene::Scene,
    sight: Option<&Sight>,
    shell: Option<&spatiand_shell::Shell>,
    asked: Asked,
) {
    let largest = asked.number("largest").unwrap_or(1280.0).clamp(256.0, 2048.0) as u32;
    let pictures = asked.get("picture").and_then(Value::as_bool) != Some(false);
    let visible = seeable(state, windows);
    let quads: Vec<spatiand_render::Quad> = visible.iter().map(|&k| quad_of_window(&windows[k])).collect();
    let mut shown = match sight {
        Some(sight) => on_show(&quads, sight),
        None => Vec::new(),
    };
    for s in shown.iter_mut() {
        s.quad = visible[s.quad];
    }
    // Anything it may not see shown in the view: then neither the view nor the surroundings
    // are given, nor a window's part of the view.
    let secret_in_view = secret_shown(state, shell, windows, sight);
    let named = asked.number("window").map(|n| n as usize);
    // The surroundings, named; or looked at, with no window of the buddy's in the middle of the
    // view -- only where there is a view to see them in.
    let around = surroundings(state);
    let on_surroundings = match named {
        Some(id) => around == Some(id),
        None => sight.is_some() && around.is_some() && !shown.iter().any(|s| s.centre && !is_own(&windows[s.quad].window)),
    };
    // No head to look from (a flat room, a desktop), or nothing found in view: every window is
    // seen whole, and the one worked in is the one looked at.
    let flat = shown.is_empty() && !on_surroundings;
    if flat {
        shown = visible.iter().map(|&k| OnShow { quad: k, part: [0.0, 1.0, 0.0, 1.0], share: 0.0, centre: false }).collect();
    }
    // (Not one put away since the frame was drawn: it is not seen.)
    let quad_of = |id: usize| windows.iter().position(|q| state.layout.id_of(&q.window) == Some(id) && !state.layout.is_hidden(&q.window));
    let target = match named {
        _ if on_surroundings => None,
        Some(id) => quad_of(id),
        None if flat => window_of(state, &asked).and_then(quad_of),
        None => looked_at(state, windows, &shown),
    };
    let describe = |k: usize, s: Option<&OnShow>| {
        let w = &windows[k];
        let id = state.layout.id_of(&w.window);
        let private = secret(state, &w.window);
        json!({
            "window": id,
            "app": id.and_then(|id| state.app_id_of_id(id)).unwrap_or_default(),
            "title": if private { String::new() } else { state.title_of(&w.window).unwrap_or_default() },
            "private": private,
            "own": is_own(&w.window),
            "in_view": s.is_some(),
            "part": s.map(|s| s.part),
            "share": s.map(|s| (s.share * 100.0).round() / 100.0),
        })
    };
    let around_of = |id: usize| {
        let window = state.space.elements().find(|w| state.layout.id_of(w) == Some(id));
        let private = window.is_some_and(|w| secret(state, w));
        json!({
            "window": id,
            "app": state.app_id_of_id(id).unwrap_or_default(),
            "title": if private { String::new() } else { window.and_then(|w| state.title_of(w)).unwrap_or_default() },
            "private": private,
            "surroundings": true,
            "in_view": sight.is_some(),
        })
    };
    let mut answer = json!({ "flat": flat });
    // What is to be read back from the left eye's frame for this answer.
    let mut look = None;
    if on_surroundings {
        let id = around.expect("the surroundings are there");
        let mut about = around_of(id);
        about["own"] = json!(false);
        about["whole"] = json!(true);
        if pictures {
            let why = if secret_in_view {
                Some(VIEW_NOT_SEEN)
            } else if sight.is_none() {
                Some(NO_SURROUNDINGS)
            } else {
                look = Some(FromView::Surroundings);
                None
            };
            if let Some(why) = why {
                no_picture(Some(id), why);
                about["picture_error"] = json!(why);
            }
        }
        answer["looking_at"] = about;
    } else if let Some(k) = target {
        let s = shown.iter().find(|s| s.quad == k);
        let mut about = describe(k, s);
        // On the device's own screen it is shown whole, whatever part of it the glasses show.
        let on_screen = windows[k].on_screen;
        let part = if on_screen { [0.0, 1.0, 0.0, 1.0] } else { s.map_or([0.0, 1.0, 0.0, 1.0], |s| s.part) };
        if on_screen {
            about["on_screen"] = json!(true);
            about["in_view"] = json!(true);
            about["part"] = json!(part);
        }
        about["whole"] = json!(part == [0.0, 1.0, 0.0, 1.0]);
        let id = state.layout.id_of(&windows[k].window);
        if secret(state, &windows[k].window) {
            no_picture(id, NOT_SEEN);
            about["picture_error"] = json!(NOT_SEEN);
        } else if pictures {
            match picture(renderer, scene, &windows[k], largest, part) {
                Ok((png, w, h)) => {
                    about["png"] = json!(spatiand_voice::speech::encode_base64(&png));
                    about["width"] = json!(w);
                    about["height"] = json!(h);
                }
                Err(why) => {
                    no_picture(id, &why);
                    // At least what the buddy is shown of it, where they are shown it.
                    let rect = sight.filter(|_| s.is_some() && !secret_in_view && why != NOT_DRAWN).and_then(|sight| rect_in_view(&quad_of_window(&windows[k]), part, sight));
                    match rect {
                        Some(rect) => look = Some(FromView::Window { rect, why }),
                        None => about["picture_error"] = json!(why),
                    }
                }
            }
        }
        answer["looking_at"] = about;
    }
    // Named, and not drawn: put away, or nothing drawn yet -- said, as a picture not given.
    if let (Some(id), None, false) = (named, target, on_surroundings) {
        if let Some(w) = state.space.elements().find(|w| state.layout.id_of(w) == Some(id)) {
            let private = secret(state, w);
            let why = if private {
                NOT_SEEN
            } else if state.layout.is_hidden(w) {
                "that window is hidden: it is not drawn until it is shown again"
            } else {
                "that window has drawn nothing yet"
            };
            no_picture(Some(id), why);
            answer["looking_at"] = json!({
                "window": id,
                "app": state.app_id_of_id(id).unwrap_or_default(),
                "title": if private { String::new() } else { state.title_of(w).unwrap_or_default() },
                "private": private,
                "own": is_own(w),
                "in_view": false,
                "picture_error": why,
            });
        }
    }
    let mut others: Vec<Value> = shown.iter().filter(|s| Some(s.quad) != target).map(|s| describe(s.quad, Some(s))).collect();
    if let Some(id) = around.filter(|_| !on_surroundings) {
        others.push(around_of(id));
    }
    answer["others"] = json!(others);
    let mut view = false;
    if asked.get("view").and_then(Value::as_bool) == Some(true) {
        if secret_in_view {
            no_picture(None, VIEW_NOT_SEEN);
            answer["view_error"] = json!(VIEW_NOT_SEEN);
        } else if sight.is_some() {
            view = true;
        } else {
            no_picture(None, NO_VIEW);
            answer["view_error"] = json!(NO_VIEW);
        }
    }
    // The surroundings' picture is the view's: given once, as the view, when that is asked too.
    if view && matches!(look, Some(FromView::Surroundings)) {
        look = None;
    }
    if view || look.is_some() {
        // Answered once the frame being drawn is: what the eye was shown.
        VIEW_OWED.lock().unwrap().push(Owed { asked, answer, largest, at: std::time::Instant::now(), view, look });
        return;
    }
    asked.answer(answer);
}

/// A window's quad in the room, as it is drawn and pointed at.
fn quad_of_window(window: &crate::scene::WindowQuad) -> spatiand_render::Quad {
    crate::scene::window_quad(&window.placement, window.pixels.0 as f64 / window.pixels.1.max(1) as f64)
}

/// **Whether anything it may not see is shown in the view now** -- the left eye's, which is what
/// a picture of the view is: a card of the room's that carries a secret (SpatiKey's Touch ID
/// card, the hosts' page where a pairing code is typed), surroundings that are such a window's
/// own picture, or such a window by any part of it or of what is drawn with it, in front of
/// others or behind them ([`shown_quad`], [`any_in_view`]). With no view (`sight`: a flat room)
/// only the cards count.
pub fn secret_shown(state: &Spatiand, shell: Option<&spatiand_shell::Shell>, windows: &[crate::scene::WindowQuad], sight: Option<&Sight>) -> bool {
    if !crate::spatikey::notice().is_empty() || shell.is_some_and(|s| s.mode() == spatiand_shell::Mode::Hosts) {
        return true;
    }
    let Some(sight) = sight else { return false };
    // Surroundings are all round the buddy: in every view.
    if state.space.elements().any(|w| !state.layout.is_hidden(w) && is_surroundings(w) && secret(state, w)) {
        return true;
    }
    let private: Vec<spatiand_render::Quad> = windows.iter().filter(|q| !state.layout.is_hidden(&q.window) && secret(state, &q.window)).map(shown_quad).collect();
    any_in_view(&private, sight)
}

/// A window as far as it is drawn: its quad, widened and heightened about its middle to hold all
/// that is drawn with it -- menus, subsurfaces and the windows in its places, which may hang past
/// its edges ([`reach`]).
fn shown_quad(window: &crate::scene::WindowQuad) -> spatiand_render::Quad {
    let mut quad = quad_of_window(window);
    let (across, down) = reach(window.pixels, window.popups.iter().map(|p| (p.offset, p.pixels)));
    quad.width *= across;
    quad.height *= down;
    quad
}

/// How many times its own width and height a window's drawing spans about its middle, with the
/// parts drawn over it (`parts`: each one's top left and size, in the window's pixels from its top
/// left): 1 for a window with nothing hanging past its edges.
fn reach(pixels: (u32, u32), parts: impl Iterator<Item = ((i32, i32), (u32, u32))>) -> (f64, f64) {
    let (w, h) = (pixels.0.max(1) as f64, pixels.1.max(1) as f64);
    let (mut across, mut down) = (0.5f64, 0.5f64);
    for ((x, y), (pw, ph)) in parts {
        let (x0, x1) = (x as f64 / w, (x as f64 + pw as f64) / w);
        let (y0, y1) = (y as f64 / h, (y as f64 + ph as f64) / h);
        across = across.max(0.5 - x0).max(x1 - 0.5);
        down = down.max(0.5 - y0).max(y1 - 0.5);
    }
    (2.0 * across, 2.0 * down)
}

/// **Whether any of `quads` is in the view at all**, by any part: a point of one inside the left
/// eye's field (a grid of points on each, as [`on_show`] finds the part in view), or a ray of the
/// view meeting one (a grid of rays across it, as `on_show` finds how much each fills). `on_show`
/// counts a window only by both -- a small one between its rays, or a sliver between its points,
/// is not one the buddy sees -- which is right for what is looked at, and wrong for what may not
/// be: for that, either is enough.
fn any_in_view(quads: &[spatiand_render::Quad], sight: &Sight) -> bool {
    use glam::{DVec3, Vec4};
    if quads.is_empty() {
        return false;
    }
    let eye = spatiand_render::eye_for(spatiand_render::EyeSide::Left, sight.orientation, DVec3::ZERO, &sight.stereo);
    let vp = eye.view_projection();
    let inside = |p: DVec3| {
        let clip = vp * Vec4::new(p.x as f32, p.y as f32, p.z as f32, 1.0);
        clip.w > 0.0 && (clip.x / clip.w).abs() <= 1.0 && (clip.y / clip.w).abs() <= 1.0
    };
    let n = 48;
    if quads.iter().any(|quad| (0..=n).any(|j| (0..=n).any(|i| inside(point_on(quad, i as f64 / n as f64, j as f64 / n as f64))))) {
        return true;
    }
    let (tx, ty) = ((sight.stereo.h_fov_deg / 2.0).to_radians().tan(), (sight.stereo.v_fov_deg() / 2.0).to_radians().tan());
    let (across, down) = (64usize, 36usize);
    (0..=down).any(|j| {
        (0..=across).any(|i| {
            let (x, y) = (2.0 * i as f64 / across as f64 - 1.0, 1.0 - 2.0 * j as f64 / down as f64);
            let direction = (sight.orientation * DVec3::new(1.0, -x * tx, y * ty)).normalize();
            spatiand_render::pick(&spatiand_render::Ray { origin: eye.position, direction }, quads).is_some()
        })
    })
}

/// **The last word on a picture read back from the view** -- the view's, the surroundings', a
/// window's part of it --, asked by the backend just before it reads back the frame it has drawn,
/// and only while one waits ([`view_wanted`]). What was shown was looked at when it was asked
/// (`seen`), but the frame read is drawn later: the next one drawn, from a head that has turned
/// since, perhaps with a window opened or a card put up in between. So the frame being read is
/// looked at again, with the windows, the head and the shell it was drawn with. With anything it
/// may not see shown in it ([`secret_shown`]), what waits is answered without it, and why, and
/// nothing is read (false).
pub fn view_allowed(state: &Spatiand, shell: Option<&spatiand_shell::Shell>, windows: &[crate::scene::WindowQuad], sight: Option<&Sight>) -> bool {
    if !secret_shown(state, shell, windows, sight) {
        return true;
    }
    let owed: Vec<Owed> = std::mem::take(&mut *VIEW_OWED.lock().unwrap());
    if !owed.is_empty() {
        no_picture(None, VIEW_NOT_SEEN);
    }
    for Owed { asked, answer, view, look, .. } in owed {
        asked.answer(without_the_view(answer, view, look.as_ref(), VIEW_NOT_SEEN));
    }
    false
}

/// An answer that waited for the view, given without it: why (`why`) where the view's picture
/// would have been, and where the surroundings' -- and for a window whose own picture could not be
/// drawn, that reason, as when nothing of the view could be given for it (`seen`).
fn without_the_view(mut answer: Value, view: bool, look: Option<&FromView>, why: &str) -> Value {
    if view {
        answer["view_error"] = json!(why);
    }
    match look {
        Some(FromView::Surroundings) => answer["looking_at"]["picture_error"] = json!(why),
        Some(FromView::Window { why: own, .. }) => answer["looking_at"]["picture_error"] = json!(own),
        None => {}
    }
    answer
}

/// Where the part `part` of a window (`quad`) is in the left eye's picture: `[x0, x1, y0, y1]`,
/// fractions of the picture from its top left. None if it is not in front of the eye.
fn rect_in_view(quad: &spatiand_render::Quad, part: [f32; 4], sight: &Sight) -> Option<[f32; 4]> {
    use glam::{DVec3, Vec4};
    let eye = spatiand_render::eye_for(spatiand_render::EyeSide::Left, sight.orientation, DVec3::ZERO, &sight.stereo);
    let vp = eye.view_projection();
    let (mut x0, mut x1, mut y0, mut y1) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
    // Round the part's edge, which a bent window curves.
    let edge = (0..=8).map(|i| i as f32 / 8.0).flat_map(|t| {
        let (u, v) = (part[0] + (part[1] - part[0]) * t, part[2] + (part[3] - part[2]) * t);
        [(u, part[2]), (u, part[3]), (part[0], v), (part[1], v)]
    });
    for (u, v) in edge {
        let p = point_on(quad, u as f64, v as f64);
        let clip = vp * Vec4::new(p.x as f32, p.y as f32, p.z as f32, 1.0);
        if clip.w <= 0.0 {
            return None;
        }
        let (x, y) = ((clip.x / clip.w + 1.0) * 0.5, (1.0 - clip.y / clip.w) * 0.5);
        (x0, x1, y0, y1) = (x0.min(x), x1.max(x), y0.min(y), y1.max(y));
    }
    let rect = [x0.clamp(0.0, 1.0), x1.clamp(0.0, 1.0), y0.clamp(0.0, 1.0), y1.clamp(0.0, 1.0)];
    (rect[1] > rect[0] && rect[3] > rect[2]).then_some(rect)
}

/// What of the left eye's frame an answer waits for.
enum FromView {
    /// The surroundings: the whole of it.
    Surroundings,
    /// A window whose own picture could not be drawn (`why`): its part of the frame, `rect`.
    Window { rect: [f32; 4], why: String },
}

/// A `seen` question waiting for the frame being drawn: for the view (`view`), what it looks at
/// (`look`), or both.
struct Owed {
    asked: Asked,
    answer: Value,
    largest: u32,
    at: std::time::Instant,
    view: bool,
    look: Option<FromView>,
}

/// `seen` questions that want the view, waiting for the frame being drawn.
static VIEW_OWED: Mutex<Vec<Owed>> = Mutex::new(Vec::new());

/// Whether the assistant is waiting for a picture of the view: the backend reads the frame back
/// for it ([`view_read`]) only then.
pub fn view_wanted() -> bool {
    !VIEW_OWED.lock().unwrap().is_empty()
}

/// The frame has been drawn into `fbo`, the left eye in `eye` (`x, y, width, height`): what
/// asked for the view is answered with it, read back as the screenshot is -- exactly what was on
/// the glass. Called by the backend after it draws; what waits more than half a second (no frame
/// drawn: the glasses off) is answered without it. `allowed` is [`view_allowed`] of the frame
/// drawn, asked only while something waits.
pub fn frame_drawn(renderer: &mut smithay::backend::renderer::gles::GlesRenderer, fbo: u32, eye: (i32, i32, i32, i32), allowed: impl FnOnce() -> bool) {
    if !view_wanted() || !allowed() {
        return;
    }
    use smithay::backend::renderer::gles::ffi;
    let (x, y, w, h) = eye;
    let raw = renderer
        .with_context(|gl| unsafe {
            let mut raw = vec![0u8; (w.max(0) * h.max(0) * 4) as usize];
            gl.BindFramebuffer(ffi::FRAMEBUFFER, fbo);
            gl.ReadPixels(x, y, w, h, ffi::RGBA, ffi::UNSIGNED_BYTE, raw.as_mut_ptr() as *mut _);
            gl.BindFramebuffer(ffi::FRAMEBUFFER, 0);
            raw
        })
        .unwrap_or_default();
    // The scene is drawn flipped into this framebuffer, so read top row first it is the right way up.
    view_read(raw, w as u32, h as u32, false);
}

/// The left eye's picture, read back by the backend (`bottom_up` when its rows came bottom
/// first, as from a window's own framebuffer): what asked for the view is answered with it --
/// and what looks at the surroundings, or at a window of which nothing else could be had.
pub fn view_read(raw: Vec<u8>, w: u32, h: u32, bottom_up: bool) {
    let owed: Vec<Owed> = std::mem::take(&mut *VIEW_OWED.lock().unwrap());
    if owed.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        let raw = if bottom_up && w > 0 { raw.chunks((w * 4) as usize).rev().flatten().copied().collect() } else { raw };
        let image = image::RgbaImage::from_raw(w, h, raw);
        for Owed { asked, mut answer, largest, view, look, .. } in owed {
            if view {
                match image.as_ref().map(|i| encode(i.clone(), largest)) {
                    Some(Ok((png, pw, ph))) => {
                        answer["view_png"] = json!(spatiand_voice::speech::encode_base64(&png));
                        answer["view_width"] = json!(pw);
                        answer["view_height"] = json!(ph);
                    }
                    Some(Err(why)) => answer["view_error"] = json!(why),
                    None => answer["view_error"] = json!("the view could not be read back"),
                }
            }
            if let Some(look) = look {
                let (part, why) = match &look {
                    FromView::Surroundings => ([0.0, 1.0, 0.0, 1.0], "the view could not be read back".to_string()),
                    FromView::Window { rect, why } => (*rect, why.clone()),
                };
                let cut = image.as_ref().filter(|_| w > 0 && h > 0).map(|i| {
                    let (x, y) = (((part[0] * w as f32) as u32).min(w.saturating_sub(1)), ((part[2] * h as f32) as u32).min(h.saturating_sub(1)));
                    let (cw, ch) = ((((part[1] - part[0]) * w as f32) as u32).clamp(1, w - x), (((part[3] - part[2]) * h as f32) as u32).clamp(1, h - y));
                    image::imageops::crop_imm(i, x, y, cw, ch).to_image()
                });
                let about = &mut answer["looking_at"];
                match cut.map(|c| encode(c, largest)) {
                    Some(Ok((png, pw, ph))) => {
                        about["png"] = json!(spatiand_voice::speech::encode_base64(&png));
                        about["width"] = json!(pw);
                        about["height"] = json!(ph);
                        if let FromView::Window { why, .. } = &look {
                            about["from_view"] = json!(true);
                            about["picture_note"] = json!(format!("its own picture could not be drawn ({why}): this is its part of what the buddy is shown, with whatever is in front of it"));
                        }
                    }
                    Some(Err(e)) => about["picture_error"] = json!(e),
                    None => about["picture_error"] = json!(why),
                }
            }
            asked.answer(answer);
        }
    });
}

/// `{"do": "self"}` questions, waiting for the figure to be drawn.
static SELF_OWED: Mutex<Vec<(Asked, std::time::Instant)>> = Mutex::new(Vec::new());

/// Whether the assistant is waiting for a look at its own figure: `crate::avatar` draws it from
/// three sides and reads them back only then.
pub fn self_wanted() -> bool {
    !SELF_OWED.lock().unwrap().is_empty()
}

/// The figure from the front, the side and the back, each `px` square as GL reads a picture
/// back (bottom row first, its colours already multiplied by how solid they are): the assistant
/// is answered with them side by side on plain grey, each cut to the figure (`png`, its `views`
/// from left to right), and with the front alone (`front_png`).
pub fn self_read(views: Vec<Vec<u8>>, px: u32) {
    let owed: Vec<_> = std::mem::take(&mut *SELF_OWED.lock().unwrap());
    if owed.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        let answer = match self_pictures(views, px) {
            Ok((sheet, front)) => json!({
                "png": spatiand_voice::speech::encode_base64(&sheet),
                "front_png": spatiand_voice::speech::encode_base64(&front),
                "views": ["front", "side", "back"],
            }),
            Err(why) => json!({ "error": why }),
        };
        for (asked, _) in owed {
            asked.answer(answer.clone());
        }
    });
}

/// The sheet of all the views, and the first alone, as PNGs.
fn self_pictures(views: Vec<Vec<u8>>, px: u32) -> Result<(Vec<u8>, Vec<u8>), String> {
    const GREY: [f32; 3] = [176.0, 178.0, 184.0];
    let mut cut = Vec::new();
    for raw in views {
        let image = image::RgbaImage::from_raw(px, px, raw).ok_or("the figure's picture could not be read back")?;
        // The part the figure is in, with a little around it.
        let solid = image.enumerate_pixels().filter(|(_, _, p)| p[3] > 8);
        let (mut x0, mut y0, mut x1, mut y1) = (px, px, 0, 0);
        for (x, y, _) in solid {
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
        }
        if x1 < x0 {
            return Err("your figure is not drawn now".into());
        }
        let margin = px / 24;
        let (x0, y0) = (x0.saturating_sub(margin), y0.saturating_sub(margin));
        let (x1, y1) = ((x1 + margin).min(px - 1), (y1 + margin).min(px - 1));
        // On grey, the right way up.
        let mut flat = image::RgbaImage::new(x1 - x0 + 1, y1 - y0 + 1);
        for (x, y, out) in flat.enumerate_pixels_mut() {
            let p = image.get_pixel(x0 + x, y1 - y);
            let through = 1.0 - p[3] as f32 / 255.0;
            *out = image::Rgba([0, 1, 2].map(|c| (p[c] as f32 + GREY[c] * through).min(255.0) as u8).into_iter().chain([255]).collect::<Vec<u8>>().try_into().unwrap());
        }
        cut.push(flat);
    }
    let first = cut.first().cloned().ok_or("your figure is not in the room now")?;
    let (wide, tall) = (cut.iter().map(|c| c.width()).sum::<u32>(), cut.iter().map(|c| c.height()).max().unwrap_or(1));
    let mut sheet = image::RgbaImage::from_pixel(wide, tall, image::Rgba([GREY[0] as u8, GREY[1] as u8, GREY[2] as u8, 255]));
    let mut x = 0;
    for c in &cut {
        image::imageops::overlay(&mut sheet, c, x as i64, (tall - c.height()) as i64);
        x += c.width();
    }
    Ok((encode(sheet, 1536)?.0, encode(first, 1024)?.0))
}

/// How long a look at the figure waits for it to be drawn ([`tend_self_owed`]), and one at the
/// view for a frame ([`tend_view_owed`]).
const SELF_WAIT: std::time::Duration = std::time::Duration::from_millis(1500);
const VIEW_WAIT: std::time::Duration = std::time::Duration::from_millis(500);

/// What waited too long for its figure to be drawn (no frame: the glasses off): answered so.
fn tend_self_owed() {
    let mut owed = SELF_OWED.lock().unwrap();
    let (late, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut *owed).into_iter().partition(|(_, at)| at.elapsed() > SELF_WAIT);
    *owed = waiting;
    drop(owed);
    for (asked, _) in late {
        asked.refuse("your figure was not drawn: nothing is being shown now");
    }
}

/// What waited too long for a frame: answered without the view -- and what looked at the
/// surroundings, or at a window by what the eye was shown, without a picture of it, and why.
fn tend_view_owed() {
    let mut owed = VIEW_OWED.lock().unwrap();
    let (late, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut *owed).into_iter().partition(|o| o.at.elapsed() > VIEW_WAIT);
    *owed = waiting;
    drop(owed);
    for Owed { asked, mut answer, view, look, .. } in late {
        const NO_FRAME: &str = "no frame was drawn to see it in: nothing is being shown now";
        if view {
            answer["view_error"] = json!("no frame was drawn to see the view in");
        }
        match look {
            Some(FromView::Surroundings) => {
                no_picture(answer.pointer("/looking_at/window").and_then(Value::as_u64).map(|w| w as usize), NO_FRAME);
                answer["looking_at"]["picture_error"] = json!(NO_FRAME);
            }
            Some(FromView::Window { why, .. }) => answer["looking_at"]["picture_error"] = json!(why),
            None => {}
        }
        asked.answer(answer);
    }
}

/// A picture scaled to at most `largest` across, as PNG.
fn encode(image: image::RgbaImage, largest: u32) -> Result<(Vec<u8>, u32, u32), String> {
    let image = if image.width() > largest {
        let h = (image.height() as u64 * largest as u64 / image.width() as u64).max(1) as u32;
        image::imageops::resize(&image, largest, h, image::imageops::FilterType::Triangle)
    } else {
        image
    };
    let (w, h) = image.dimensions();
    let rgb = image::DynamicImage::ImageRgba8(image).to_rgb8();
    let mut png = Vec::new();
    rgb.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok((png, w, h))
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_press_on_what_is_pointed_out_takes_it_down_and_one_beside_it_does_not() {
        use super::{mark, mark_pressed, Mark, MARK, MARK_FOR};
        let up = |at| *MARK.lock().unwrap() = Some(Mark { window: 3, at, label: "Press here".into(), since: std::time::Instant::now() });
        up((0.2, 0.4));
        // Another window, and a place well away on its own: it stays.
        assert!(!mark_pressed(4, (0.2, 0.4), 1.6));
        assert!(!mark_pressed(3, (0.6, 0.4), 1.6));
        assert!(!mark_pressed(3, (0.2, 0.6), 1.6));
        assert_eq!(mark().map(|m| m.at), Some((0.2, 0.4)));
        // Within the ring's reach, which is the same length across as down however wide the
        // window: 0.03 of the width of a window 1.6 times as wide as tall is 0.048 heights.
        assert!(mark_pressed(3, (0.23, 0.43), 1.6));
        assert_eq!(mark(), None);
        assert!(!mark_pressed(3, (0.2, 0.4), 1.6), "taken down, it is pressed no more");
        // Not pressed in five minutes: gone when next looked for.
        *MARK.lock().unwrap() = Some(Mark { window: 3, at: (0.5, 0.5), label: String::new(), since: std::time::Instant::now() - MARK_FOR - std::time::Duration::from_secs(1) });
        assert_eq!(mark(), None);
    }

    use super::{close_answer, hello, keys_of, on_show, opened_in, secret_by, typing, Hello, Sight, Typed, CLOSE_WAIT};

    #[test]
    fn a_link_is_said_to_have_come_to_the_new_window_or_the_one_whose_title_changed() {
        let t = |list: &[(usize, &str)]| list.iter().map(|(id, title)| (*id, title.to_string())).collect::<Vec<_>>();
        assert_eq!(opened_in(&t(&[(3, "News")]), &t(&[(3, "News")])), None);
        assert_eq!(opened_in(&t(&[(3, "News")]), &t(&[(3, "Example Domain")])), Some((3, false)));
        assert_eq!(opened_in(&t(&[(3, "News")]), &t(&[(3, "News"), (6, "")])), Some((6, true)));
        assert_eq!(opened_in(&[], &t(&[(2, "New Tab")])), Some((2, true)));
        assert_eq!(opened_in(&t(&[(3, "News"), (4, "Mail")]), &t(&[(4, "Mail")])), None, "a window closed is not one opened");
    }
    use serde_json::json;

    /// The first assistant keeps the room while it is connected; a second saying the key is
    /// refused, and is the assistant only once the first has gone.
    #[test]
    fn the_room_keeps_its_first_assistant() {
        let alive = |_: &u32| true;
        let gone = |_: &u32| false;
        assert_eq!(hello(true, Some(&1), None, alive), Hello::Assistant, "the first");
        assert_eq!(hello(true, Some(&1), Some(&1), alive), Hello::Assistant, "the same client again");
        assert_eq!(hello(true, Some(&2), Some(&1), alive), Hello::Taken, "a second while the first is there");
        assert_eq!(hello(true, None, Some(&1), alive), Hello::Taken);
        assert_eq!(hello(true, Some(&2), Some(&1), gone), Hello::Assistant, "started again after the first went");
        assert_eq!(hello(false, Some(&2), None, alive), Hello::WrongKey);
        assert_eq!(hello(false, Some(&1), Some(&1), alive), Hello::WrongKey);
    }

    #[test]
    fn spatikey_and_a_profiles_lock_are_never_seen() {
        assert!(secret_by("id.prasetya.spatiand.spatikey", "SpatiKey"));
        assert!(secret_by("id.prasetya.spatiand.spatikey", ""));
        assert!(secret_by("remote.littleotter.id.prasetya.spatiand.spatikey", "SpatiKey"), "from a host too");
        assert!(secret_by("spatimesh-chromium", "Work is locked"));
        assert!(secret_by("spatimesh-chromium", "What opens Work"));
        assert!(secret_by("remote.deck.spatimesh-chromium", "Work is locked"));
        assert!(secret_by("remote.deck.spatimesh-chromium", "Work is locked — deck"), "as a host's window is titled");
        assert!(secret_by("remote.deck.spatimesh-chromium", "What opens Work — deck"));
        assert!(!secret_by("spatimesh-chromium", "Work is locked — deck"), "a page here may be called so");
        assert!(!secret_by("remote.deck.spatimesh-chromium", "Example Domain — deck"));
        assert!(!secret_by("spatimesh-chromium", "Example Domain"), "a page is seen");
        assert!(!secret_by("org.gnome.TextEditor", "Work is locked"), "only SpatiMesh's lock");
        assert!(!secret_by("id.prasetya.spatiand.spatikeyboard", "x"));
    }
    use glam::{DQuat, DVec3};

    fn window(yaw_deg: f64, pitch_deg: f64, radius: f64, width: f64, aspect: f64) -> spatiand_render::Quad {
        let placement = crate::window::Placement { yaw: yaw_deg.to_radians(), pitch: pitch_deg.to_radians(), radius, width, ..Default::default() };
        crate::scene::window_quad(&placement, aspect)
    }

    fn ahead() -> Sight {
        Sight { orientation: DQuat::IDENTITY, stereo: spatiand_render::StereoConfig::default() }
    }

    #[test]
    fn a_window_straight_ahead_and_in_view_is_seen_whole() {
        let shown = on_show(&[window(0.0, 0.0, 2.2, 1.1, 1.6)], &ahead());
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].part, [0.0, 1.0, 0.0, 1.0]);
        assert!(shown[0].centre && shown[0].share > 0.3 && shown[0].share < 0.9, "{shown:?}");
    }

    #[test]
    fn a_window_too_big_for_the_view_is_seen_in_part() {
        // Brought close, or made huge: wider and taller than the field; only its middle is seen.
        let shown = on_show(&[window(0.0, 0.0, 1.0, 3.0, 1.6)], &ahead());
        let [u0, u1, v0, v1] = shown[0].part;
        assert!(u0 > 0.2 && u1 < 0.8 && v0 > 0.1 && v1 < 0.9, "{:?}", shown[0].part);
        // Near the middle: the left eye sits a little left of the head and its neck above it.
        assert!((u0 + u1 - 1.0).abs() < 0.05 && (v0 + v1 - 1.0).abs() < 0.12, "centred: {:?}", shown[0].part);
        assert!(shown[0].share > 0.95);
    }

    #[test]
    fn turned_away_the_window_leaves_the_view_by_its_side() {
        // A window to the left (+yaw), the head turned so that only its right part is in view.
        let quads = [window(25.0, 0.0, 2.2, 1.1, 1.6), window(0.0, 0.0, 2.2, 1.1, 1.6)];
        let sight = Sight { orientation: DQuat::from_axis_angle(DVec3::Z, (-5f64).to_radians()), ..ahead() };
        let shown = on_show(&quads, &sight);
        let left = shown.iter().find(|s| s.quad == 0).expect("the window to the left, in part");
        assert!(left.part[0] > 0.3 && left.part[1] == 1.0, "{:?}", left.part);
        assert!(!left.centre);
        assert!(shown.iter().find(|s| s.quad == 1).is_some_and(|s| s.centre));
        // Turned right round, neither is seen.
        let behind = Sight { orientation: DQuat::from_axis_angle(DVec3::Z, std::f64::consts::PI), ..ahead() };
        assert!(on_show(&quads, &behind).is_empty());
    }

    #[test]
    fn a_near_window_is_seen_by_the_part_drawn_where_the_buddy_looks() {
        // Very near and wider than the view, it wraps round the head as it is drawn (bent by its
        // distance). Looked at 50 degrees to its left, the part in view is the one drawn there:
        // the middle of the view 0.52 m round a 0.6 m curve, u 0.15 of its 1.5 m. Taken as flat
        // -- as until 2026-12-22 -- that place was 0.72 m out, at its very edge.
        let near = window(0.0, 0.0, 0.6, 1.5, 1.6);
        let sight = Sight { orientation: DQuat::from_axis_angle(DVec3::Z, 50f64.to_radians()), ..ahead() };
        let shown = on_show(&[near], &sight);
        let [u0, u1, v0, v1] = shown[0].part;
        assert!(u0 < 0.08 && u1 > 0.2 && u1 < 0.33 && v0 > 0.0 && v1 < 1.0, "{:?}", shown[0].part);
        assert!(shown[0].centre && shown[0].share > 0.9, "{shown:?}");
    }

    #[test]
    fn a_window_is_found_in_the_eyes_picture_where_it_is_drawn() {
        // Straight ahead at 2.2 m, 1.1 m wide: about 14 degrees either side of the middle of a
        // view 40 degrees across -- from the left eye, a little forward of the head, above it
        // and left of it, so a little wider and lower and to the right: [0.15, 0.89, 0.18, 1.0].
        let ahead_window = window(0.0, 0.0, 2.2, 1.1, 1.6);
        let [x0, x1, y0, y1] = super::rect_in_view(&ahead_window, [0.0, 1.0, 0.0, 1.0], &ahead()).unwrap();
        assert!((0.1..0.2).contains(&x0) && (0.82..0.93).contains(&x1) && (0.12..0.25).contains(&y0) && y1 > 0.9, "{:?}", [x0, x1, y0, y1]);
        // Its right half, the right half of that.
        let [x0, half, ..] = super::rect_in_view(&ahead_window, [0.5, 1.0, 0.0, 1.0], &ahead()).unwrap();
        assert!((x0 - 0.52).abs() < 0.04 && (half - x1).abs() < 0.01, "{:?}", [x0, half]);
        // Behind the head: nowhere.
        let behind = Sight { orientation: DQuat::from_axis_angle(DVec3::Z, std::f64::consts::PI), ..ahead() };
        assert!(super::rect_in_view(&ahead_window, [0.0, 1.0, 0.0, 1.0], &behind).is_none());
    }

    #[test]
    fn what_may_not_be_seen_counts_as_in_view_by_any_part_of_it() {
        // A small window in the view, between the rays across it: no part of the view is said
        // to be it, so it is not what the buddy looks at -- and it is in the view, so a secret
        // one keeps the view's picture from being taken.
        let sight = ahead();
        let eye = spatiand_render::eye_for(spatiand_render::EyeSide::Left, sight.orientation, DVec3::ZERO, &sight.stereo);
        let (tx, ty) = ((sight.stereo.h_fov_deg / 2.0).to_radians().tan(), (sight.stereo.v_fov_deg() / 2.0).to_radians().tan());
        // Half a ray's step right of the middle and half a row's down, 10 m out.
        let between = (sight.orientation * DVec3::new(1.0, -0.5 / 32.0 * tx, -0.5 / 18.0 * ty)).normalize();
        let step = 10.0 * tx / 32.0;
        let small = spatiand_render::Quad { centre: eye.position + between * 10.0, orientation: DQuat::IDENTITY, width: step / 4.0, height: step / 4.0, bend: None };
        assert!(on_show(&[small], &sight).is_empty());
        assert!(super::any_in_view(&[small], &sight));
        // One so large and near that it fills the view with none of its points in it -- they are
        // 4 m apart, half a step off the middle: the rays meet it.
        let huge = spatiand_render::Quad { centre: DVec3::new(2.0, 200.0 / 96.0, 200.0 / 96.0), orientation: DQuat::IDENTITY, width: 200.0, height: 200.0, bend: None };
        assert!(on_show(&[huge], &sight).is_empty());
        assert!(super::any_in_view(&[huge], &sight));
        // Behind the head, or with nothing to see: not in view.
        let behind = Sight { orientation: DQuat::from_axis_angle(DVec3::Z, std::f64::consts::PI), ..ahead() };
        assert!(!super::any_in_view(&[window(0.0, 0.0, 2.2, 1.1, 1.6)], &behind));
        assert!(!super::any_in_view(&[], &sight));
    }

    #[test]
    fn a_window_reaches_as_far_as_what_hangs_off_it() {
        // Nothing over it, or a menu inside it: its own size.
        assert_eq!(super::reach((800, 600), std::iter::empty()), (1.0, 1.0));
        assert_eq!(super::reach((800, 600), [((100, 100), (200, 300))].into_iter()), (1.0, 1.0));
        // A menu hanging 100 px past its right edge and 60 past its bottom, and one 200 px off its
        // left: about its middle, as far as the furthest.
        let (across, down) = super::reach((800, 600), [((700, 500), (200, 160)), ((-200, 0), (100, 100))].into_iter());
        assert!((across - 1.5).abs() < 1e-9 && (down - 1.2).abs() < 1e-9, "{across} {down}");
    }

    #[test]
    fn a_window_with_a_secret_one_inside_it_is_secret_itself() {
        let mesh = crate::audio::CHROMIUM_APP_ID;
        let inside = |title: &str| Some((mesh.to_string(), title.to_string()));
        let viewer = "id.prasetya.spatiand.spatiloupe";
        assert!(!super::secret_among(viewer, "a.pdf", &[]));
        assert!(!super::secret_among(viewer, "a.pdf", &[inside("a.pdf")]));
        assert!(super::secret_among(viewer, "a.pdf", &[inside("a.pdf"), inside("Work is locked")]));
        assert!(super::secret_among(viewer, "a.pdf", &[inside("What opens Work")]));
        // One whose window is not found: taken to be.
        assert!(super::secret_among(viewer, "a.pdf", &[None]));
        assert!(super::secret_among("id.prasetya.spatiand.spatikey", "SpatiKey", &[]));
    }

    #[test]
    fn what_waited_for_the_view_is_answered_without_it_and_why() {
        use super::{without_the_view, FromView};
        use serde_json::json;
        let answer = || json!({"flat": false, "looking_at": {"window": 3}});
        // The view, and the surroundings looked at: why, in both places.
        let both = without_the_view(answer(), true, Some(&FromView::Surroundings), "secret");
        assert_eq!((both["view_error"].as_str(), both["looking_at"]["picture_error"].as_str()), (Some("secret"), Some("secret")));
        assert!(both.pointer("/looking_at/png").is_none() && both.get("view_png").is_none());
        // A window whose own picture could not be drawn: that reason, as when no part of the view
        // could be given for it.
        let window = without_the_view(answer(), false, Some(&FromView::Window { rect: [0.0, 1.0, 0.0, 1.0], why: "its own".into() }), "secret");
        assert_eq!((window.get("view_error"), window["looking_at"]["picture_error"].as_str()), (None, Some("its own")));
        assert_eq!(without_the_view(answer(), false, None, "secret"), answer());
    }

    /// Every question is answered at once wherever the room is: done as ever, or refused with why
    /// -- with a menu of the room's open, what would work a window by the pointer or the keys, and
    /// what would change the room under it; with no room on show, what only the room does.
    /// Reading and pictures are refused by neither. Every question `serve` knows is in one list.
    #[test]
    fn what_cannot_be_done_where_the_room_is_is_refused_and_all_else_answered() {
        use super::{refused, Shown, MENU_HOLDS, MENU_OPEN, NO_FIGURE, NO_ROOM};
        let asked = |what: &str| json!({ "do": what, "window": 3, "x": 0.5, "y": 0.5, "text": "hi", "keys": "enter" });
        let reading = ["windows", "apps", "describe", "picture", "seen", "focused", "target", "page", "page_events", "page_close", "hosts"];
        let working = ["click", "move", "scroll", "drag", "type", "key"];
        // The room's own: a window brought, hidden, shown or pinned, the view, the controls.
        let rooms_own = ["focus", "hide", "show", "pin", "unpin", "recentre", "control"];
        // A window opened or closed.
        let coming_and_going = ["close", "open_app", "open_link"];
        // Nothing of the room moved: the figure, its card, the host that keeps its mind, a place
        // pointed out.
        let others = ["avatar", "notice", "host", "mark"];
        let room = Shown { sight: Some(ahead()), menu: false };
        for what in reading.iter().chain(&working).chain(&rooms_own).chain(&coming_and_going).chain(&others).chain(&["self"]) {
            assert_eq!(refused(&asked(what), &room), None, "the room on show: {what}");
        }
        let menu = Shown { sight: Some(ahead()), menu: true };
        for what in working {
            assert_eq!(refused(&asked(what), &menu), Some(MENU_OPEN), "a menu open: {what}");
        }
        for what in rooms_own.iter().chain(&coming_and_going) {
            assert_eq!(refused(&asked(what), &menu), Some(MENU_HOLDS), "a menu open: {what}");
        }
        for what in reading.iter().chain(&others).chain(&["self"]) {
            assert_eq!(refused(&asked(what), &menu), None, "a menu open: {what}");
        }
        let nothing = Shown::NOTHING;
        for what in rooms_own.iter().chain(&["mark"]) {
            assert_eq!(refused(&asked(what), &nothing), Some(NO_ROOM), "no room: {what}");
        }
        assert_eq!(refused(&asked("self"), &nothing), Some(NO_FIGURE));
        // A window is still read, pictured, worked, closed and opened with no room on show; a mark
        // taken down is taken down.
        for what in reading.iter().chain(&working).chain(&coming_and_going).chain(&["avatar", "notice", "host"]) {
            assert_eq!(refused(&asked(what), &nothing), None, "no room: {what}");
        }
        assert_eq!(refused(&json!({"do": "mark", "clear": true}), &nothing), None);
        assert_eq!(refused(&json!({"do": "mark"}), &nothing), None);
        // Both at once (no loop asks so now): each refused, the menu's reason first.
        let both = Shown { sight: None, menu: true };
        assert_eq!(
            (refused(&asked("click"), &both), refused(&asked("pin"), &both), refused(&asked("self"), &both), refused(&asked("picture"), &both)),
            (Some(MENU_OPEN), Some(MENU_HOLDS), Some(NO_FIGURE), None)
        );
    }

    /// A loop that draws no room does something for its assistant only while something of its
    /// waits, and then knows whether it is questions, which the windows are collected for --
    /// a long one still being read too, which may be whole by the time they are taken.
    #[test]
    fn a_loop_with_no_room_has_work_only_while_something_of_the_assistants_waits() {
        use super::{questions, waiting, Asked, ASKED, IN_LINE, MIC_CHANGED};
        use std::sync::atomic::Ordering;
        let _one = OWED_ONE.lock().unwrap_or_else(|e| e.into_inner());
        assert!(!waiting() && !questions(), "nothing asked, nothing owed");
        let mut ends = [0i32; 2];
        assert_eq!(unsafe { libc::pipe(ends.as_mut_ptr()) }, 0);
        let (read, write) = unsafe { (<std::os::fd::OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(ends[0]), <std::os::fd::OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(ends[1])) };
        super::asked(Asked::for_test(json!({"do": "windows"}), write));
        assert!(waiting() && questions(), "a question");
        drop(std::mem::take(&mut *ASKED.lock().unwrap()));
        drop(read);
        assert!(!waiting() && !questions());
        // A long one being read on its own thread: nothing to do until it is whole, but should
        // anything else be done meanwhile, the windows are collected for it.
        IN_LINE.lock().unwrap().push_back((u64::MAX, None));
        assert!(!waiting() && questions(), "a long question being read");
        IN_LINE.lock().unwrap().clear();
        assert!(!questions());
        // Who has the microphone changed, for the assistant to be told: no question.
        MIC_CHANGED.store(true, Ordering::Relaxed);
        assert!(waiting() && !questions());
        MIC_CHANGED.store(false, Ordering::Relaxed);
        assert!(!waiting());
    }

    /// The tests of what is owed to the assistant, one at a time: it is the room's, for all of them.
    static OWED_ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// **A loop with no room on show comes round for what is owed to its assistant at that one's own
    /// deadline** (the review of the one voice, 2026-12-24), where it came round every 50 ms while
    /// anything was: a close as its 2 s end, a link's window as its 4 s or 12 s do, a look at the
    /// view or the figure as theirs do; and at once for what the pass acts on, should one be left.
    #[test]
    fn a_loop_with_no_room_comes_round_for_what_is_owed_at_its_deadline() {
        use super::{due_with_no_room, Asked, CLOSE_WAIT, CLOSING, OPENING, OPEN_WAIT, OPEN_WAIT_STARTING, STOP_EARS};
        use std::sync::atomic::Ordering;
        use std::time::{Duration, Instant};
        let _one = OWED_ONE.lock().unwrap_or_else(|e| e.into_inner());
        let pipe = || {
            let mut ends = [0i32; 2];
            assert_eq!(unsafe { libc::pipe(ends.as_mut_ptr()) }, 0);
            unsafe { (<std::os::fd::OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(ends[0]), <std::os::fd::OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(ends[1])) }
        };
        let near = |due: Option<Duration>, want: Duration| due.is_some_and(|due| due <= want && due + Duration::from_millis(100) >= want);
        assert_eq!(due_with_no_room(), None, "nothing owed");
        // A close asked 1.5 s ago: looked at again as its 2 s end.
        let (_read, write) = pipe();
        CLOSING.lock().unwrap().push((Asked::for_test(json!({"do": "close"}), write), 7, Instant::now() - Duration::from_millis(1500)));
        let due = due_with_no_room();
        assert!(near(due, CLOSE_WAIT - Duration::from_millis(1500)), "{due:?}");
        // A link opened just now, SpatiMesh starting: the close's end first, then the link's.
        let (_read2, write2) = pipe();
        OPENING.lock().unwrap().push((Asked::for_test(json!({"do": "open_link"}), write2), Vec::new(), Instant::now()));
        assert!(near(due_with_no_room(), CLOSE_WAIT - Duration::from_millis(1500)));
        drop(std::mem::take(&mut *CLOSING.lock().unwrap()));
        let due = due_with_no_room();
        assert!(near(due, OPEN_WAIT_STARTING) && OPEN_WAIT < OPEN_WAIT_STARTING, "{due:?}");
        // What the pass acts on, left: at once.
        STOP_EARS.store(true, Ordering::Relaxed);
        assert_eq!(due_with_no_room(), Some(Duration::ZERO));
        STOP_EARS.store(false, Ordering::Relaxed);
        drop(std::mem::take(&mut *OPENING.lock().unwrap()));
        assert_eq!(due_with_no_room(), None);
    }

    /// With no frame to look every few seconds, a start of the assistant is looked at once more as
    /// its 20 seconds end -- not before, not twice, and not with none made.
    #[test]
    fn a_start_is_looked_at_again_once_its_time_is_over() {
        use super::{look_again, LOOK_AGAIN, STARTED, START_GIVEN};
        use std::sync::atomic::Ordering;
        let _one = OWED_ONE.lock().unwrap_or_else(|e| e.into_inner());
        let now = std::time::Instant::now();
        *STARTED.lock().unwrap() = Some(now);
        LOOK_AGAIN.store(true, Ordering::Relaxed);
        assert!(!look_again(), "started just now");
        assert!(LOOK_AGAIN.load(Ordering::Relaxed), "and still to be looked at");
        *STARTED.lock().unwrap() = now.checked_sub(START_GIVEN);
        assert!(look_again(), "its time over");
        assert!(!look_again(), "once");
        *STARTED.lock().unwrap() = None;
        assert!(!look_again(), "none started since");
    }

    #[test]
    fn a_window_in_front_hides_the_one_behind_it() {
        let quads = [window(0.0, 0.0, 3.0, 1.2, 1.6), window(0.0, 0.0, 2.0, 1.2, 1.6)];
        let shown = on_show(&quads, &ahead());
        let far = shown.iter().find(|s| s.quad == 0);
        let near = shown.iter().find(|s| s.quad == 1).unwrap();
        assert!(near.centre && far.is_none_or(|f| f.share < near.share / 3.0), "{shown:?}");
    }

    #[test]
    fn of_windows_at_one_distance_or_pinned_the_one_drawn_on_top_is_the_one_looked_at() {
        // At one distance, the later in the list is drawn over the earlier, whichever that is.
        for yaws in [[2.0, -2.0], [-2.0, 2.0]] {
            let quads = yaws.map(|yaw| window(yaw, 0.0, 2.2, 1.1, 1.6));
            let shown = on_show(&quads, &ahead());
            assert!(shown.iter().find(|s| s.quad == 1).is_some_and(|s| s.centre), "{shown:?}");
        }
        // One pinned to the glass is drawn over one brought nearer than it.
        let pinned = spatiand_render::Quad { bend: None, ..window(0.0, 0.0, 1.6, 0.3, 1.6) };
        let shown = on_show(&[pinned, window(0.0, 0.0, 1.0, 1.1, 1.6)], &ahead());
        assert!(shown.iter().find(|s| s.quad == 0).is_some_and(|s| s.centre), "{shown:?}");
    }

    #[test]
    fn what_has_no_key_is_typed_as_text_and_only_what_nothing_types_is_skipped() {
        use spatiand_shell::keyboard::stroke_for;
        let key = |c| Typed::Key(stroke_for(c).unwrap());
        assert_eq!(typing("a\u{65e5}\u{672c}\u{8a9e}b"), [key('a'), Typed::Text("\u{65e5}\u{672c}\u{8a9e}".into()), key('b')]);
        assert_eq!(typing("\u{df}\u{20ac}\u{7}\u{1b}x"), [Typed::Text("\u{df}\u{20ac}".into()), Typed::Skipped(2), key('x')]);
        // A carriage return is a line's end, once.
        assert_eq!(typing("ls\r\n"), [key('l'), key('s'), key('\n')]);
        assert_eq!(typing("\r"), [key('\n')]);
    }

    #[test]
    fn letters_with_accents_are_typed_as_written() {
        use spatiand_shell::keyboard::stroke_for;
        let said = "café naïve Ünïcödé 日本 😂";
        let pieces = typing(&crate::dictate::plain_punctuation(said));
        // Every character is in a piece, in its order, none skipped.
        let mut back = String::new();
        for piece in &pieces {
            match piece {
                Typed::Key(stroke) => back.extend(said.chars().find(|&c| stroke_for(c) == Some(*stroke))),
                Typed::Text(text) => back.push_str(text),
                Typed::Skipped(n) => panic!("{n} skipped in {pieces:?}"),
            }
        }
        assert_eq!(back, said);
        assert_eq!(pieces[3], Typed::Text("é".into()));
        // Plain ASCII goes on keys, all of it.
        assert!(typing("Hello, world!").iter().all(|p| matches!(p, Typed::Key(_))));
    }

    #[test]
    fn a_close_is_answered_when_the_window_goes_or_says_it_is_still_open() {
        use std::time::Duration;
        assert_eq!(close_answer(4, false, Duration::from_millis(300)), None);
        assert_eq!(close_answer(4, true, Duration::from_millis(300)), Some(json!({"done": "close", "window": 4})));
        assert_eq!(close_answer(4, false, CLOSE_WAIT), Some(json!({"done": "close", "window": 4, "asked": true, "still_open": true})));
    }

    #[test]
    fn keys_are_read_as_people_write_them() {
        assert_eq!(keys_of("enter"), Some((28, false, false, false, false)));
        assert_eq!(keys_of("ctrl+l"), Some((38, false, true, false, false)));
        assert_eq!(keys_of("cmd+shift+t"), Some((20, true, false, false, true)));
        assert_eq!(keys_of("f5"), Some((63, false, false, false, false)));
        assert_eq!(keys_of("?"), Some((53, true, false, false, false)));
        assert_eq!(keys_of("ctrl+nothing"), None);
    }

    /// A pipe that is never waited on, which takes only part of a piece -- an odd number of
    /// bytes, as a pipe that counts in bytes can -- and the assistant behind it now and then:
    /// what it reads is whole samples in order, each piece given whole or not at all. (Linux's
    /// pipes free and fill whole pages, so a piece there is cut only between two samples; a
    /// stand-in shows what any other would do.)
    #[test]
    fn the_assistant_is_given_whole_samples_however_its_pipe_fills() {
        struct Pipe {
            read: Vec<u8>,
            room: usize,
        }
        impl std::io::Write for Pipe {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                if self.room == 0 && !bytes.is_empty() {
                    return Err(std::io::ErrorKind::WouldBlock.into());
                }
                let n = bytes.len().min(self.room);
                self.read.extend_from_slice(&bytes[..n]);
                self.room -= n;
                Ok(n)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        // Each sample one more than the last: a gap is a piece let go, a sample cut in two is
        // not whole.
        let mut next = 0u16;
        let mut piece = |samples: usize| -> Vec<u8> {
            (0..samples)
                .flat_map(|_| {
                    next = next.wrapping_add(1);
                    next.to_le_bytes()
                })
                .collect()
        };
        let mut pipe = Pipe { read: Vec::new(), room: 1001 };
        let mut whole = super::WholeSamples::default();
        for round in 0..400usize {
            whole.write(&mut pipe, &piece(160 + round % 7)).unwrap();
            // The assistant reads an odd amount now and then, sometimes nothing for a while.
            if round % 5 != 4 && round % 50 < 40 {
                pipe.room += 333;
            }
        }
        // It catches up: the rest of the last piece goes with the next.
        pipe.room += 1 << 20;
        whole.write(&mut pipe, &piece(160)).unwrap();
        let read = &pipe.read;
        assert_eq!(read.len() % 2, 0, "whole samples");
        let samples: Vec<u16> = read.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
        let gaps = samples.windows(2).filter(|w| w[1] != w[0].wrapping_add(1)).count();
        assert!(samples.windows(2).all(|w| w[1] == w[0].wrapping_add(1) || w[1].wrapping_sub(w[0]) > 160), "every sample whole and in order, each gap a piece or more");
        assert!(gaps > 0 && samples.len() > 30_000, "full at times ({gaps} gaps), and much heard ({} samples)", samples.len());
    }

    // --- who has the microphone (`MicJoin`): what the assistant is told, and when ---

    // (Pure: the room's own `MIC` is global, and another test asks it whether anything waits.)
    use super::{MicJoin, MIC_OTHER};

    /// What the assistant is told after each step, `None` for nothing.
    fn told_after(join: &mut MicJoin, steps: &[(u64, Option<&str>)]) -> Vec<Option<Option<String>>> {
        steps.iter().map(|(source, by)| {
            join.set(*source, by.map(str::to_string));
            join.to_tell()
        }).collect()
    }

    const HOST: u64 = 1;
    const DICTATION: u64 = 2;

    #[test]
    fn each_that_takes_the_microphone_is_told_alone_when_it_begins_and_when_it_ends() {
        for (source, by) in [(MIC_OTHER, "Made-up Meeting"), (HOST, "littleOtter"), (DICTATION, "dictation")] {
            let mut join = MicJoin::new();
            assert_eq!(told_after(&mut join, &[(source, Some(by)), (source, None)]), [Some(Some(by.to_string())), Some(None)], "{by}");
            assert_eq!(join.to_tell(), None, "{by}: nothing more");
        }
    }

    #[test]
    fn the_status_bar_marks_the_microphone_while_anybody_has_it_and_is_as_it_was_after() {
        use crate::status::with_marks;
        let bar = |join: &MicJoin| with_marks("14:05  82%", join.by().is_some(), spatiand_track::AnchorShown::Holding).into_owned();
        let mut join = MicJoin::new();
        assert_eq!(bar(&join), "14:05  82%");
        join.set(HOST, Some("littleOtter".into()));
        assert_eq!(bar(&join), "\u{1F3A4}  14:05  82%");
        // Dictation beside it, and the host's application done: still in use.
        join.set(DICTATION, Some("dictation".into()));
        join.set(HOST, None);
        assert_eq!(bar(&join), "\u{1F3A4}  14:05  82%");
        join.set(DICTATION, None);
        assert_eq!(bar(&join), "14:05  82%");
    }

    #[test]
    fn two_at_once_are_told_once_by_the_first_and_by_the_other_when_the_first_ends() {
        let mut join = MicJoin::new();
        let told = told_after(&mut join, &[(MIC_OTHER, Some("Made-up Meeting")), (HOST, Some("littleOtter")), (MIC_OTHER, None), (HOST, None)]);
        assert_eq!(told, [Some(Some("Made-up Meeting".into())), None, Some(Some("littleOtter".into())), Some(None)]);
        // The first goes on while the other ends: nothing changes for the assistant.
        let mut join = MicJoin::new();
        let told = told_after(&mut join, &[(DICTATION, Some("dictation")), (HOST, Some("littleOtter")), (HOST, None), (DICTATION, None)]);
        assert_eq!(told, [Some(Some("dictation".into())), None, None, Some(None)]);
        // All three, ended in the order they began.
        let mut join = MicJoin::new();
        let told = told_after(&mut join, &[(HOST, Some("deepmagpie")), (DICTATION, Some("dictation")), (MIC_OTHER, Some("another application")), (HOST, None), (DICTATION, None), (MIC_OTHER, None)]);
        assert_eq!(told, [Some(Some("deepmagpie".into())), None, None, Some(Some("dictation".into())), Some(Some("another application".into())), Some(None)]);
    }

    #[test]
    fn nothing_is_told_twice() {
        // Said again as it was (Android tells of each recording's every change), an end of one
        // that never began, and a use begun and ended between two turns of the room: nothing.
        let mut join = MicJoin::new();
        let told = told_after(&mut join, &[(MIC_OTHER, None), (MIC_OTHER, Some("another application")), (MIC_OTHER, Some("another application")), (HOST, None), (MIC_OTHER, None), (MIC_OTHER, None)]);
        assert_eq!(told, [None, Some(Some("another application".into())), None, None, Some(None), None]);
        join.set(DICTATION, Some("dictation".into()));
        join.set(DICTATION, None);
        assert_eq!(join.to_tell(), None);
        // Another application's name changing while it records is a change.
        let told = told_after(&mut join, &[(MIC_OTHER, Some("Made-up Meeting")), (MIC_OTHER, Some("Made-up Call"))]);
        assert_eq!(told, [Some(Some("Made-up Meeting".into())), Some(Some("Made-up Call".into()))]);
        // One that has only begun to listen knows nothing: it is told again.
        join.told = None;
        assert_eq!(join.to_tell(), Some(Some("Made-up Call".into())));
        assert_eq!(join.to_tell(), None);
    }
}
