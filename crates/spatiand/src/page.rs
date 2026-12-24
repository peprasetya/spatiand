//! The way from the room's assistant to the page a window shows (`spatiand_xr_surface_v1.page`,
//! since 15; `spatiand_assist_v1`'s `page`, `page_events` and `page_close`;
//! `docs/ai-integrations.md`, "The assistant and a page").
//!
//! The room hands a window one end of a stream socket and keeps the other; over it the window
//! speaks Chromium's DevTools protocol for the page it shows, each message JSON ended by a zero
//! byte. The room is the carrier: it gives each of its assistant's questions a number, writes it,
//! and answers the assistant when the page answers that number; what the page says unasked
//! (console messages, requests) it keeps, a few hundred of them, until the assistant asks.
//!
//! **Only the assistant reaches this, and only through the room** ([`crate::assist`] refuses every
//! client that has not said the session's key): there is no port and no file another program
//! could open, and the room's end of the socket is handed to no one.
//!
//! **Two accesses, and the room says which as it opens the way** ([`wide`]; the owner,
//! 2026-12-18): *wide* while every model in the AI settings is the buddy's own (hemera, their
//! own server) -- the whole protocol, cookies and storage, the browser's other tabs and windows,
//! private windows, every field's value -- and *narrow* when any model is a provider's, unless
//! the buddy turned the wide one on for it: a short list of methods, nothing of a private
//! window, secret fields withheld. **The limits are the window's to keep** (SpatiMesh's patch
//! "the room's assistant speaks with a page"); narrow, the room keeps the same list of methods
//! ([`allowed`]), so that what a page would refuse is not carried to it at all. In both, a page
//! is sent only to an address of the web.
//!
//! Nothing here is on a timer: answers that do not come and ways no longer used are looked at
//! as the room answers its assistant's questions, each frame ([`tend`]), by deadlines of their own.

use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::assist::Asked;

/// How long a page is given to answer one question. (The assistant itself waits 15 seconds for
/// the room.)
const ANSWER_WAIT: Duration = Duration::from_secs(10);

/// How long a way to a page is kept with nothing asked over it: then the room closes its end, and
/// the window's sign that it is being worked with goes.
const IDLE: Duration = Duration::from_secs(90);

/// The most of what a page said unasked that is kept for the assistant: the oldest go first.
const EVENTS: usize = 400;

/// The longest message read from a page: a big page's accessibility tree is a few megabytes. One
/// longer ends the way.
const LONGEST: usize = 48 * 1024 * 1024;

/// An event longer than this is not kept (a console message with a megabyte logged in it).
const LONGEST_EVENT: usize = 256 * 1024;

/// Whether the assistant is given the wide access now: by the AI settings in the shared folder
/// (`spatiand_ai::AiSettings::assistant_wide_access`, where the rule is), read as a way is opened.
/// Settings that cannot be read are not taken for private ones.
pub fn wide() -> bool {
    let folder = spatiand_sync::default_folders().0;
    spatiand_ai::AiSettings::read(&folder).map(|s| s.assistant_wide_access()).unwrap_or(false)
}

/// **What may be asked of a page with the narrow access**, the same list SpatiMesh keeps (the protocol's description of
/// `page` has it in words; Chromium's `chrome/browser/spatiand/page.cc` in code -- changed
/// together). Reading its structure; its console; its requests and their failures; and acting in
/// it. Everything else is refused here, unasked: cookies and storage, the browser and its other
/// targets, security overrides, interception, files, screenshots, emulation.
pub fn allowed(method: &str) -> bool {
    const ALLOWED: &[&str] = &[
        "Accessibility.getFullAXTree",
        "Accessibility.getPartialAXTree",
        "Accessibility.queryAXTree",
        "DOM.enable",
        "DOM.disable",
        "DOM.getDocument",
        "DOM.querySelector",
        "DOM.querySelectorAll",
        "DOM.describeNode",
        "DOM.getOuterHTML",
        "DOM.getAttributes",
        "DOM.resolveNode",
        "DOM.requestNode",
        "DOM.getBoxModel",
        "DOM.performSearch",
        "DOM.getSearchResults",
        "DOM.discardSearchResults",
        "DOM.focus",
        "DOM.scrollIntoViewIfNeeded",
        "Runtime.enable",
        "Runtime.disable",
        "Runtime.evaluate",
        "Runtime.callFunctionOn",
        "Runtime.getProperties",
        "Runtime.releaseObject",
        "Runtime.releaseObjectGroup",
        "Log.enable",
        "Log.disable",
        "Log.clear",
        "Network.enable",
        "Network.disable",
        "Input.insertText",
        "Input.dispatchKeyEvent",
        "Input.dispatchMouseEvent",
        "Page.enable",
        "Page.disable",
        "Page.navigate",
        "Page.reload",
        "Page.getNavigationHistory",
        "Page.navigateToHistoryEntry",
    ];
    ALLOWED.contains(&method)
}

/// Whether an address is one a page may be sent to (`Page.navigate`): of the web, and nothing
/// else -- not a file, the browser's own pages, a script.
pub fn web_address(url: &str) -> bool {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"));
    rest.is_some_and(|rest| !rest.is_empty()) && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// What a question is refused for before it is carried, if it is: narrow, a method not on the
/// list or a question for another target; in either access, an address that is not the web's, or
/// no method at all.
pub fn refusal(wide: bool, method: &str, params: &Value, session: Option<&str>) -> Option<String> {
    if !wide && session.is_some() {
        return Some("there is only the window's own page to ask while a model that is not the buddy's own is in use".into());
    }
    if !wide && !allowed(method) {
        return Some(format!("{method} is not among what the assistant may ask of a page while a model that is not the buddy's own is in use"));
    }
    let named = method.split_once('.').is_some_and(|(domain, name)| !domain.is_empty() && !name.is_empty() && method.chars().all(|c| c.is_ascii_alphanumeric() || c == '.'));
    if !named {
        return Some("a question to a page names a method, as Domain.name".into());
    }
    if method == "Page.navigate" && !params.get("url").and_then(Value::as_str).is_some_and(web_address) {
        return Some("a page is sent only to an address of the web (http or https)".into());
    }
    // Nor is a tab opened anywhere else (or empty): a file opened in one could then be read.
    let empty = |url: Option<&str>| matches!(url, None | Some("") | Some("about:blank"));
    if method == "Target.createTarget" && !empty(params.get("url").and_then(Value::as_str)) && !params.get("url").and_then(Value::as_str).is_some_and(web_address) {
        return Some("a tab is opened only at an address of the web (http or https)".into());
    }
    None
}

/// What a way holds, behind one lock: the reader and the room agree through it on whether it
/// has ended, so that no question is left waiting on a way that ended as it was asked.
#[derive(Default)]
struct Held {
    /// Questions written and not yet answered, by their number, and when each was asked.
    waiting: HashMap<u64, (Asked, Instant)>,
    /// What the page said unasked, the oldest first.
    events: VecDeque<Value>,
    /// How many were dropped as too many.
    dropped: usize,
    /// Why it ended, once it has: the window's own reason, or that it closed.
    gone: Option<String>,
}

/// One window's way to its page.
struct Way {
    window: usize,
    /// The access it was opened with: a way is not widened or narrowed, it is opened again.
    wide: bool,
    socket: UnixStream,
    held: Arc<Mutex<Held>>,
    next: u64,
    used: Instant,
}

impl Drop for Way {
    fn drop(&mut self) {
        // The reader's read ends, and the window sees its end closed.
        let _ = self.socket.shutdown(std::net::Shutdown::Both);
    }
}

static WAYS: Mutex<Vec<Way>> = Mutex::new(Vec::new());

/// A page's message, as its reader takes it: an answer to a number, the window's word that it
/// refuses or has ended, or something that happened.
#[derive(Debug, PartialEq)]
enum Message {
    Answer(u64, Value),
    Ended(String),
    Event(Value),
    Nothing,
}

/// What an answer from the page is to the assistant: its result, or its error in words.
fn read_message(text: &[u8]) -> Message {
    let Ok(Value::Object(mut said)) = serde_json::from_slice::<Value>(text) else { return Message::Nothing };
    if let Some(id) = said.get("id").and_then(Value::as_u64) {
        let answer = match said.remove("error") {
            Some(error) => {
                let why = error.get("message").and_then(Value::as_str).unwrap_or("the page refused").to_string();
                json!({ "error": why })
            }
            None => json!({ "result": said.remove("result").unwrap_or_else(|| json!({})) }),
        };
        return Message::Answer(id, answer);
    }
    match said.get("method").and_then(Value::as_str) {
        Some("Spatiand.refused") | Some("Spatiand.detached") => {
            let why = said.get("params").and_then(|p| p.get("reason")).and_then(Value::as_str).unwrap_or("the window ended it");
            Message::Ended(why.to_string())
        }
        Some(_) if text.len() <= LONGEST_EVENT => Message::Event(Value::Object(said)),
        _ => Message::Nothing,
    }
}

/// Read a way until it ends: on a thread of its own, since a page answers when it answers.
fn read(mut socket: UnixStream, held: Arc<Mutex<Held>>) {
    let mut pending: Vec<u8> = Vec::new();
    let mut buffer = vec![0u8; 64 * 1024];
    let mut why = "the window closed its end".to_string();
    'reading: loop {
        let n = match socket.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        pending.extend_from_slice(&buffer[..n]);
        while let Some(end) = pending.iter().position(|b| *b == 0) {
            let message = read_message(&pending[..end]);
            pending.drain(..=end);
            match message {
                Message::Answer(id, answer) => {
                    let asked = held.lock().unwrap().waiting.remove(&id);
                    if let Some((asked, _)) = asked {
                        asked.answer(answer);
                    }
                }
                Message::Ended(reason) => {
                    why = reason;
                    break 'reading;
                }
                Message::Event(event) => {
                    let mut held = held.lock().unwrap();
                    if held.events.len() >= EVENTS {
                        held.events.pop_front();
                        held.dropped += 1;
                    }
                    held.events.push_back(event);
                }
                Message::Nothing => {}
            }
        }
        if pending.len() > LONGEST {
            why = "the page's answer was too long".into();
            break;
        }
    }
    let _ = socket.shutdown(std::net::Shutdown::Both);
    let waiting = {
        let mut held = held.lock().unwrap();
        held.gone = Some(why.clone());
        std::mem::take(&mut held.waiting)
    };
    for (_, (asked, _)) in waiting {
        asked.answer(json!({ "error": why }));
    }
}

/// Write one message, ended by its zero byte: never a signal for a window that has gone, and
/// never a wait for one that does not read (the socket's own patience, then an error).
fn write(socket: &UnixStream, message: &Value) -> bool {
    use std::os::fd::AsRawFd;
    let mut bytes = message.to_string().into_bytes();
    bytes.push(0);
    let mut sent = 0;
    while sent < bytes.len() {
        #[cfg(not(target_os = "macos"))]
        let flags = libc::MSG_NOSIGNAL;
        #[cfg(target_os = "macos")]
        let flags = 0;
        let n = unsafe { libc::send(socket.as_raw_fd(), bytes[sent..].as_ptr().cast(), bytes.len() - sent, flags) };
        if n <= 0 {
            return false;
        }
        sent += n as usize;
    }
    true
}

/// A new way to the page of the window whose surface this is.
fn open(window: usize, surface: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface, wide: bool) -> Option<Way> {
    let socket = crate::xr::open_page(surface, wide)?;
    let _ = socket.set_write_timeout(Some(Duration::from_millis(500)));
    #[cfg(target_os = "macos")]
    unsafe {
        use std::os::fd::AsRawFd;
        let on: libc::c_int = 1;
        libc::setsockopt(socket.as_raw_fd(), libc::SOL_SOCKET, libc::SO_NOSIGPIPE, (&on as *const libc::c_int).cast(), std::mem::size_of::<libc::c_int>() as libc::socklen_t);
    }
    let held = Arc::new(Mutex::new(Held::default()));
    let reader = socket.try_clone().ok()?;
    let theirs = held.clone();
    std::thread::Builder::new().name("page".into()).spawn(move || read(reader, theirs)).ok()?;
    log::info!("page: the assistant is given a way to window {window}'s page, {}", if wide { "wide (every model is the buddy's own)" } else { "narrow (a model that is not the buddy's own is in use)" });
    Some(Way { window, wide, socket, held, next: 1, used: Instant::now() })
}

/// What the assistant is told of a window that cannot be asked.
const NO_PAGE: &str = "that window has no page the assistant can work with: it is not SpatiMesh's, or its SpatiMesh is older than this";

/// `{"do": "page"}`: one question to the page of `window`, answered when the page answers.
/// The caller has seen that the window is one the assistant may work.
pub fn ask(window: usize, surface: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface, asked: Asked) {
    let method = asked.what.get("method").and_then(Value::as_str).unwrap_or_default().to_string();
    let params = asked.what.get("params").cloned().filter(Value::is_object).unwrap_or_else(|| json!({}));
    let session = asked.what.get("session").and_then(Value::as_str).map(str::to_string);
    let mut ways = WAYS.lock().unwrap();
    // One that has ended is let go of, and asked for again: the buddy may have opened another
    // page in the window since, one it will speak for.
    ways.retain(|w| w.window != window || w.held.lock().unwrap().gone.is_none());
    // The access is the one the settings give as the way is opened; one kept is used as it was
    // opened, and is closed by the settings' change no later than it goes unused ([`IDLE`]).
    let wide = ways.iter().find(|w| w.window == window).map_or_else(wide, |w| w.wide);
    if let Some(why) = refusal(wide, &method, &params, session.as_deref()) {
        drop(ways);
        asked.answer(json!({ "error": why }));
        return;
    }
    if !ways.iter().any(|w| w.window == window) {
        match open(window, surface, wide) {
            Some(way) => ways.push(way),
            None => {
                asked.answer(json!({ "error": NO_PAGE }));
                return;
            }
        }
    }
    let way = ways.iter_mut().find(|w| w.window == window).expect("there or just opened");
    let id = way.next;
    way.next += 1;
    way.used = Instant::now();
    {
        let mut held = way.held.lock().unwrap();
        if let Some(why) = held.gone.clone() {
            drop(held);
            asked.answer(json!({ "error": why }));
            return;
        }
        held.waiting.insert(id, (asked, Instant::now()));
    }
    let mut message = json!({ "id": id, "method": method, "params": params });
    if let Some(session) = session {
        message["sessionId"] = json!(session);
    }
    if !write(&way.socket, &message) {
        // Its end closed, or it does not read: the reader says why, if it knows; else this.
        let asked = way.held.lock().unwrap().waiting.remove(&id);
        if let Some((asked, _)) = asked {
            asked.answer(json!({ "error": "the window's page could not be asked" }));
        }
        let _ = way.socket.shutdown(std::net::Shutdown::Both);
    }
}

/// `{"do": "page_events"}`: what the page of `window` said unasked since this was last asked,
/// the oldest first, each given once.
pub fn events(window: usize, asked: Asked) {
    let mut ways = WAYS.lock().unwrap();
    let Some(way) = ways.iter_mut().find(|w| w.window == window) else {
        drop(ways);
        asked.answer(json!({ "events": [] }));
        return;
    };
    way.used = Instant::now();
    let mut held = way.held.lock().unwrap();
    let mut answer = json!({ "events": held.events.drain(..).collect::<Vec<_>>(), "access": if way.wide { "wide" } else { "narrow" } });
    if held.dropped > 0 {
        answer["dropped"] = json!(std::mem::take(&mut held.dropped));
    }
    if let Some(why) = &held.gone {
        answer["gone"] = json!(why);
    }
    drop(held);
    drop(ways);
    asked.answer(answer);
}

/// `{"do": "page_close"}`: the way to the page of `window` ended now. Whether there was one.
pub fn close(window: usize) -> bool {
    let mut ways = WAYS.lock().unwrap();
    let before = ways.len();
    ways.retain(|w| w.window != window);
    ways.len() != before
}

/// The assistant has gone: every way with it.
pub fn close_all() {
    let mut ways = WAYS.lock().unwrap();
    if !ways.is_empty() {
        log::info!("page: the assistant went; its ways to {} page(s) are closed", ways.len());
    }
    ways.clear();
}

/// Whether a way to a page is open: [`tend`] has a page's answer, or the way's end, to look to
/// (`crate::assist::waiting`).
#[cfg_attr(not(any(target_os = "android", target_os = "macos")), allow(dead_code))] // the Mac's and the Beam Pro's loop
pub fn waiting() -> bool {
    !WAYS.lock().unwrap().is_empty()
}

/// When [`tend`] next has something to do with nothing else happening: a question's
/// [`ANSWER_WAIT`] over, or a way's [`IDLE`]. For a loop that sleeps with no room on show.
#[cfg_attr(not(any(target_os = "android", target_os = "macos")), allow(dead_code))] // the Mac's and the Beam Pro's loop
pub fn due() -> Option<Instant> {
    let ways = WAYS.lock().unwrap();
    ways.iter()
        .map(|way| {
            let held = way.held.lock().unwrap();
            held.waiting.values().map(|(_, at)| *at + ANSWER_WAIT).fold(way.used + IDLE, Instant::min)
        })
        .min()
}

/// Looked at as the room answers its assistant, each frame: a question a page has not answered
/// in [`ANSWER_WAIT`] is answered so; a way whose window has gone (`there` says which windows
/// are), or over which nothing was asked for [`IDLE`], is closed.
pub fn tend(there: impl Fn(usize) -> bool) {
    let mut ways = WAYS.lock().unwrap();
    if ways.is_empty() {
        return;
    }
    let now = Instant::now();
    let mut late = Vec::new();
    ways.retain(|way| {
        let mut held = way.held.lock().unwrap();
        let overdue: Vec<u64> = held.waiting.iter().filter(|(_, (_, at))| now.duration_since(*at) >= ANSWER_WAIT).map(|(id, _)| *id).collect();
        for id in overdue {
            late.extend(held.waiting.remove(&id).map(|(asked, _)| asked));
        }
        let keep = there(way.window) && (!held.waiting.is_empty() || now.duration_since(way.used) < IDLE);
        if !keep {
            log::info!("page: the way to window {}'s page is closed ({})", way.window, if there(way.window) { "not asked for a while" } else { "its window went" });
        }
        keep
    });
    drop(ways);
    for asked in late {
        asked.answer(json!({ "error": "the page did not answer in time" }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_a_page_is_asked_only_what_is_on_the_list() {
        for method in ["Accessibility.getFullAXTree", "DOM.querySelectorAll", "Runtime.evaluate", "Log.enable", "Network.enable", "Page.reload", "Input.insertText"] {
            assert!(refusal(false, method, &json!({}), None).is_none(), "{method}");
            assert!(refusal(false, method, &json!({}), Some("S1")).is_some(), "{method}: no other target, narrow");
        }
        const WIDE_ONLY: &[&str] = &[
            "Network.getCookies",
            "Network.getAllCookies",
            "Network.setCookie",
            "Network.getResponseBody",
            "Storage.getCookies",
            "DOMStorage.getDOMStorageItems",
            "IndexedDB.requestData",
            "Browser.getVersion",
            "Target.getTargets",
            "Target.attachToTarget",
            "Target.createTarget",
            "Target.closeTarget",
            "DOMSnapshot.captureSnapshot",
            "Page.captureScreenshot",
            "Emulation.setUserAgentOverride",
            "Runtime.addBinding",
        ];
        for method in WIDE_ONLY {
            assert!(refusal(false, method, &json!({}), None).is_some(), "{method:?} narrow");
            assert!(refusal(true, method, &json!({}), None).is_none(), "{method:?} wide");
            assert!(refusal(true, method, &json!({}), Some("S1")).is_none(), "{method:?} wide, another target");
        }
        for not_a_method in ["", "evaluate", "Runtime.", ".evaluate", "Runtime.evaluate ", "Runtime.evaluate\u{0}"] {
            assert!(refusal(true, not_a_method, &json!({}), None).is_some(), "{not_a_method:?}");
            assert!(refusal(false, not_a_method, &json!({}), None).is_some(), "{not_a_method:?}");
        }
    }

    #[test]
    fn a_page_is_sent_only_to_the_web_in_either_access() {
        for wide in [false, true] {
            assert!(refusal(wide, "Page.navigate", &json!({"url": "https://example.com/a?b=c"}), None).is_none());
            assert!(refusal(wide, "Page.navigate", &json!({"url": "http://127.0.0.1:8000/"}), None).is_none());
            for url in ["", "https://", "file:///etc/passwd", "chrome://settings/passwords", "javascript:alert(1)", "data:text/html,x", "view-source:https://a.example/", "about:blank", "https://a.example/ x", "https://a.example/\n"] {
                assert!(refusal(wide, "Page.navigate", &json!({ "url": url }), None).is_some(), "{url:?}");
            }
            assert!(refusal(wide, "Page.navigate", &json!({}), None).is_some());
            assert!(refusal(wide, "Page.navigate", &json!({"url": 7}), None).is_some());
        }
        assert!(refusal(true, "Target.createTarget", &json!({"url": "https://a.example/"}), None).is_none());
        assert!(refusal(true, "Target.createTarget", &json!({"url": "about:blank"}), None).is_none());
        for url in ["file:///etc/passwd", "chrome://settings", "javascript:alert(1)"] {
            assert!(refusal(true, "Target.createTarget", &json!({ "url": url }), None).is_some(), "{url}");
        }
    }

    #[test]
    fn a_pages_messages_are_answers_endings_and_events() {
        assert_eq!(read_message(br#"{"id":3,"result":{"x":1}}"#), Message::Answer(3, json!({"result": {"x": 1}})));
        assert_eq!(read_message(br#"{"id":4}"#), Message::Answer(4, json!({"result": {}})));
        assert_eq!(read_message(br#"{"id":5,"error":{"code":-32601,"message":"not allowed"}}"#), Message::Answer(5, json!({"error": "not allowed"})));
        assert_eq!(read_message(br#"{"method":"Spatiand.refused","params":{"reason":"a private window"}}"#), Message::Ended("a private window".into()));
        assert_eq!(read_message(br#"{"method":"Spatiand.detached"}"#), Message::Ended("the window ended it".into()));
        assert_eq!(
            read_message(br#"{"method":"Log.entryAdded","sessionId":"x","params":{"entry":{"text":"hi"}}}"#),
            Message::Event(json!({"method": "Log.entryAdded", "sessionId": "x", "params": {"entry": {"text": "hi"}}}))
        );
        assert_eq!(read_message(b"not json"), Message::Nothing);
        assert_eq!(read_message(b"[1,2]"), Message::Nothing);
        let long = format!(r#"{{"method":"Runtime.consoleAPICalled","params":{{"x":"{}"}}}}"#, "y".repeat(LONGEST_EVENT));
        assert_eq!(read_message(long.as_bytes()), Message::Nothing, "an event too long is not kept");
    }

    /// A way read to its end: answers go to their questions, events are kept in order and the
    /// oldest dropped, and what still waits when the window ends it is answered with its reason.
    #[test]
    fn a_way_is_read_until_the_window_ends_it() {
        use std::io::Write;
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        let held = Arc::new(Mutex::new(Held::default()));
        let pipe = |held: &Arc<Mutex<Held>>, id: u64| {
            let mut ends = [0i32; 2];
            assert_eq!(unsafe { libc::pipe(ends.as_mut_ptr()) }, 0);
            let (read, write) = unsafe { (<std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(ends[0]), <std::os::fd::OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(ends[1])) };
            held.lock().unwrap().waiting.insert(id, (Asked::for_test(json!({}), write), Instant::now()));
            read
        };
        let (mut first, mut second) = (pipe(&held, 1), pipe(&held, 2));
        let reader = {
            let held = held.clone();
            std::thread::spawn(move || read(ours, held))
        };
        // In two pieces, cut in the middle of a message.
        theirs.write_all(b"{\"method\":\"Log.entryAdded\",\"params\":{\"n\":1}}\0{\"id\":1,\"res").unwrap();
        theirs.write_all(b"ult\":{\"ok\":true}}\0").unwrap();
        for n in 2..=(EVENTS + 2) {
            theirs.write_all(format!("{{\"method\":\"Log.entryAdded\",\"params\":{{\"n\":{n}}}}}\0").as_bytes()).unwrap();
        }
        theirs.write_all(b"{\"method\":\"Spatiand.detached\",\"params\":{\"reason\":\"another tab is shown\"}}\0").unwrap();
        reader.join().unwrap();
        let mut said = String::new();
        first.read_to_string(&mut said).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&said).unwrap(), json!({"result": {"ok": true}}));
        said.clear();
        second.read_to_string(&mut said).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&said).unwrap(), json!({"error": "another tab is shown"}));
        let held = held.lock().unwrap();
        assert_eq!(held.gone.as_deref(), Some("another tab is shown"));
        assert_eq!((held.events.len(), held.dropped), (EVENTS, 2));
        assert_eq!(held.events[0]["params"]["n"], 3);
        assert!(held.waiting.is_empty());
    }
}
