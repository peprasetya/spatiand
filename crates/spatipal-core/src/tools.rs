//! What SpatiPal can do: the tools its models are given, and doing them.
//!
//! Few and plain, because the everyday model is a small one: one tool for each thing a person
//! does with a window -- read it, look at it, click it, scroll it, type into it -- rather than a
//! protocol's worth of options. The room does them (`spatiand_assist_v1`, through [`Room`]);
//! reminders are kept here, and the names the buddy teaches go into dictation's glossary
//! (`spatiand_voice::glossary`).
//!
//! Places on a window are fractions of it, 0 to 1 from its top left: the model is shown a window's
//! picture scaled to fit, and a fraction survives the scaling where a pixel would not.

use std::sync::mpsc::{channel, Sender};
use std::time::Duration;

use serde_json::{json, Value};
use spatiand_voice::chat::{tool, ToolCall};

use crate::store::{self, Reminder};

/// The way to the room, from the brain's thread: a question goes to the window's thread, which
/// alone speaks Wayland, and the answer comes back.
#[derive(Clone)]
pub struct Room {
    pub ask: Sender<(String, Sender<String>)>,
    pub wake: std::sync::Arc<dyn Fn() + Send + Sync>,
    /// **The buddy's clock** (`crate::time::Clock`): where they are, as their device last said it --
    /// what the hour is told by, and reminders set and said by. The session's (`crate::service`);
    /// this machine's own zone in a room that is not a session's.
    pub clock: crate::time::Clock,
    /// **The pal whose turn it is** (`Settings::pal`), set by the mind for each turn: whose photos and
    /// folder a file tool reads, and what a reminder or a task set in it is kept as (2026-12-27).
    pub pal: String,
    /// Whether the turn is stopped, set by the mind for each: nothing more is asked of the room for it
    /// -- the rest of a long text was typed after a stop, by then into the room of the device the next
    /// thing was asked from (2026-12-27).
    pub stopped: Option<std::sync::Arc<dyn Fn() -> bool + Send + Sync>>,
}

/// What a tool of a turn that is stopped is answered in the room's place.
const STOPPED: &str = "the buddy stopped this";

impl Room {
    /// Asked of the buddy rather than of the room: answered when they answer, however long
    /// that is. Whoever carries the question ends it when it can no longer be answered there.
    pub fn ask_the_buddy(&self, what: Value) -> Value {
        if self.is_stopped() {
            return json!({"error": STOPPED});
        }
        let (tx, rx) = channel();
        if self.ask.send((what.to_string(), tx)).is_err() {
            return json!({"error": "the window has gone"});
        }
        (self.wake)();
        match rx.recv() {
            Ok(answer) => serde_json::from_str(&answer).unwrap_or_else(|_| json!({"error": "the answer was not readable"})),
            Err(_) => json!({"error": "the question was let go"}),
        }
    }

    fn is_stopped(&self) -> bool {
        self.stopped.as_ref().is_some_and(|stopped| stopped())
    }

    pub fn ask(&self, what: Value) -> Value {
        if self.is_stopped() {
            return json!({"error": STOPPED});
        }
        let (tx, rx) = channel();
        if self.ask.send((what.to_string(), tx)).is_err() {
            return json!({"error": "the window has gone"});
        }
        (self.wake)();
        match rx.recv_timeout(Duration::from_secs(15)) {
            Ok(answer) => serde_json::from_str(&answer).unwrap_or_else(|_| json!({"error": "the room's answer was not readable"})),
            // (Not that nothing was done: a link that stalled brings it there a moment later.)
            Err(_) => json!({"error": format!("the room did not answer. {MAYBE_DONE}")}),
        }
    }
}

/// What a model is told of a thing asked for that got no answer in time (2026-12-27): told only
/// that it did not work, it did it again -- keys pressed twice, a mail sent twice.
pub(crate) const MAYBE_DONE: &str = "It may have been done all the same: do not do it again before you have looked whether it was, or say that you do not know";

/// A pal's `appearance` for the small model: without `own_pose`, a pose made part by part, which a
/// 4B wrote wrongly five times in eight (neohorse-1:4b, 2026-11-19: a pose by name put among its
/// parts, a tool description's example copied for another pose) -- it makes such a pose from
/// words with `make_move`. The rest as it is.
///
/// What it does with its body is one field, `body`, since 2026-12-17 (`crate::pack`); this went on
/// looking for the `pose` of before, so the small model was still told to make a pose with the
/// `own_pose` it had not, and never that its poses by name are the only ones (the review of
/// 2026-12-22).
fn for_the_small(tool: &Value) -> Value {
    let mut t = tool.clone();
    if t.pointer("/function/name").and_then(Value::as_str) != Some("appearance") {
        return t;
    }
    let Some(props) = t.pointer_mut("/function/parameters/properties").and_then(Value::as_object_mut) else { return t };
    if props.remove("own_pose").is_none() {
        return t;
    }
    for field in ["body", "pose"] {
        if let Some(d) = props.get_mut(field).and_then(|p| p.get_mut("description")) {
            let words = d.as_str().unwrap_or_default().replace(" Or make a pose of your own with own_pose.", "").replace(" (or make your own with own_pose)", "").replace(" (make one with own_pose)", "");
            let words = words.trim_end();
            let stop = if words.ends_with('.') { "" } else { "." };
            // Left to choose, it took the nearest by name: "look up at the sky" over its shoulder.
            *d = json!(format!("{words}{stop} Only one of these by name: for any other pose, make_move with kind pose."));
        }
    }
    if let Some(d) = t.pointer_mut("/function/description") {
        let words = d.as_str().unwrap_or_default().replace(", a pose of your own", "");
        *d = json!(words);
    }
    t
}

/// The tools, for the small model (`hand_over` among them) or the large -- and a pal's
/// `appearance` (`crate::pack`), when its figure offers anything.
pub fn all(small: bool, appearance: Option<&Value>) -> Vec<Value> {
    let window = json!({"type": "integer", "description": "The window's number, from the list of windows. Left out: the window the buddy is looking at."});
    let fraction = |what: &str| json!({"type": "number", "description": format!("{what}, as a fraction of the window from 0 to 1, from its top left")});
    let mut tools = vec![
        tool("open_app", "Open an application in the room, by its name.", json!({"name": {"type": "string"}}), &["name"]),
        tool("list_apps", "The applications that can be opened.", json!({}), &[]),
        tool("list_windows", "The windows there are, with their numbers: those on show in the room first, then the hidden ones.", json!({}), &[]),
        tool(
            "window",
            "Do something to a window: focus it, hide it, show it again, pin it to the view, unpin it, or close it. Closing waits for the buddy's yes.",
            json!({"action": {"type": "string", "enum": ["focus", "hide", "show", "pin", "unpin", "close"]}, "window": window}),
            &["action"],
        ),
        tool(
            "look_at_window",
            "See what the buddy sees: a picture of a window as it is shown to them, only the part in view, at the zoom they have. Use this for anything about what they see, and to find where something is before clicking. With view true: everything in view, all the windows.",
            json!({"window": window, "view": {"type": "boolean"}}),
            &[],
        ),
        tool(
            "read_window",
            "A window's own text: a whole web page's words, a terminal's screen and last commands, a folder's names, the field being typed in. It is often much more than is on screen: use it for exact words, or when the buddy asks about what is not in view (the rest of a page, another window). Not to describe what they see.",
            json!({"window": window}),
            &[],
        ),
        tool(
            "click",
            "Click on a window at a place, as the buddy would. Right button for a context menu, count 2 for a double click.",
            json!({"window": window, "x": fraction("Across"), "y": fraction("Down"), "button": {"type": "string", "enum": ["left", "right", "middle"]}, "count": {"type": "integer"}}),
            &["x", "y"],
        ),
        tool(
            "show_where",
            "Show the buddy where to press, for them to do it themselves: a ring is drawn there with your few words by it. This is how you teach and guide -- asked how to do something, or to be shown, taught or walked through it, show each step this way and do not do it for them. One step at a time; you are told when they have pressed it, and then show the next. On a web page give element (the words on it, or its ref number from read_page or find_elements); elsewhere x and y, found with look_at_window.",
            json!({"say": {"type": "string", "description": "A few words to put by the ring: \"Press here\", \"Open this menu\"."}, "element": {"type": "string", "description": "On a web page: the words on the thing, or its ref number."}, "x": fraction("Across"), "y": fraction("Down"), "window": window}),
            &["say"],
        ),
        tool(
            "scroll",
            "Scroll a window up, down, left or right, by pages (1 is most of a window).",
            json!({"window": window, "direction": {"type": "string", "enum": ["up", "down", "left", "right"]}, "pages": {"type": "number"}, "x": fraction("Across"), "y": fraction("Down")}),
            &["direction"],
        ),
        tool(
            "drag",
            "Drag on a window from one place to another, the left button held.",
            json!({"window": window, "x": fraction("From across"), "y": fraction("From down"), "to_x": fraction("To across"), "to_y": fraction("To down")}),
            &["x", "y", "to_x", "to_y"],
        ),
        tool("type_text", "Type text into a window, where its cursor is. Does not press Enter.", json!({"text": {"type": "string"}, "window": window}), &["text"]),
        tool(
            "press_keys",
            "Press keys on a window: enter, escape, tab, backspace, up, down, pagedown, f5, or shortcuts like ctrl+l, cmd+c, cmd+shift+t. Enter in a terminal waits for the buddy's yes.",
            json!({"keys": {"type": "string"}, "window": window}),
            &["keys"],
        ),
        tool("recentre", "Bring the room back in front of the buddy.", json!({}), &[]),
        tool(
            "dismiss",
            "Go away: stop listening and leave the room, until the buddy opens you again. For \"you may go\", \"go away\", \"that's all\", \"pergi\", \"sudah, makasih\", \"shut down\". Then say only a very short goodbye.",
            json!({}),
            &[],
        ),
        tool(
            "room_control",
            "Use one of the room's own controls: show or hide the keyboard, move the pinned windows to the next corner, change their size, change the room's look (light, dark), take a screenshot, start or stop recording, show the list of windows, open the Wi-Fi or Bluetooth settings.",
            json!({"action": {"type": "string", "enum": ["keyboard", "pinned_corner", "pinned_size", "look", "screenshot", "record", "windows", "wifi", "bluetooth"]}}),
            &["action"],
        ),
        tool(
            "set_reminder",
            "Remind the buddy of something later: at a time (\"20:00\", \"2026-10-29 08:30\") or in a number of minutes, once or again and again. They are told the text then, to do it themselves. \
             To have something done for them later, do_later.",
            json!({
                "at": {"type": "string"},
                "in_minutes": {"type": "number"},
                "repeat": {"type": "string", "description": "Leave out for once. Else: hourly, daily, weekdays, weekly, or every N minutes/hours/days/weeks"},
                "text": {"type": "string"},
            }),
            &["text"],
        ),
        tool(
            "do_later",
            "Do something yourself later, once or on a schedule: at a time (\"20:00\", \"2026-10-29 08:30\") or in a number of minutes. You are woken then to do it with your tools, wherever the buddy is, and what you report is given to them. \
             Use it whenever the buddy asks you to do a thing at a time, after a while, or every so often (\"at nine\", \"in an hour\", \"every morning\"): set it here and do none of it now.",
            json!({
                "at": {"type": "string"},
                "in_minutes": {"type": "number"},
                "repeat": {"type": "string", "description": "Leave out for once. Else: hourly, daily, weekdays, weekly, or every N minutes/hours/days/weeks"},
                "what": {"type": "string", "description": "What you are to do then, written as an instruction to yourself with everything needed to do it"},
            }),
            &["what"],
        ),
        // Its keys in the schema's order, alphabetical: hemera holds a call's keys to it.
        tool(
            "ask_buddy",
            "Put a question to the buddy and wait for their answer. Use it, never plain words, whenever you want them to pick one of a few things \
             (tea or coffee, today or tomorrow): give the things as choices and they get a button for each, and may still answer in their own words unless free is false. \
             Use it too when you cannot go on without a decision or a fact only they have. The question is shown and said aloud; do not also write it in your answer. \
             If they are not in the room it waits for them, and you are told so: then finish without the answer, which comes to you as their next message. \
             Not for a yes to an action (those are asked for you), and not for ordinary talk.",
            json!({
                "choices": {"type": "array", "items": {"type": "string"}, "description": "Two to four short answers to choose from; leave out for an open question"},
                "free": {"type": "boolean", "description": "false if only one of the choices will do"},
                "question": {"type": "string", "description": "The question, one sentence"},
            }),
            &["question"],
        ),
        tool("list_reminders", "The reminders and scheduled tasks still to come: when, how often, and what each task last reported.", json!({}), &[]),
        tool("cancel_reminder", "Cancel a reminder or a scheduled task by its number.", json!({"id": {"type": "integer"}}), &["id"]),
        // Its keys in the schema's order, alphabetical: hemera holds a call's keys to it.
        tool(
            "learn_word",
            "Remember how a name of the buddy's is spelled, so that dictation and you hear it right from now on. Use it when they say a word was written or heard wrong (\"it's Kaliber, not caliber\", \"that should be SpatiQuill\"), or spell a name out for you (\"S-P-A-T-I-A-N-D\": join the letters).",
            json!({
                "forget": {"type": "boolean", "description": "true to forget a name learnt by mistake"},
                "heard": {"type": "string", "description": "The wrong word that was written instead, if they said it"},
                "word": {"type": "string", "description": "The name exactly as they want it written"},
            }),
            &["word"],
        ),
    ];
    // **What both models have comes first, in the same order, and what is one model's last**
    // (the review of 2026-12-22): the server reads a request again from where it first differs
    // from the one before, so the larger model, handed a turn, read every tool after the first
    // page tool only it has -- and the whole conversation after them -- again.
    // A page of SpatiMesh's, from the inside (`crate::page`): what both models work a page by.
    tools.extend(crate::page::tools(true));
    tools.extend(crate::memory::tools());
    tools.extend(crate::files::tools());
    // A picture, a video, a 3D object made (`crate::make`).
    tools.extend(crate::make::tools());
    // The buddy's services (`crate::mcp`).
    tools.extend(crate::mcp::tools());
    // The page tools that are written rather than chosen: the larger model's.
    if !small {
        tools.extend(crate::page::larger_tools());
    }
    // A pal's own: `appearance`, and with it `make_move` for a figure with a body (`crate::moves`).
    let own = |t: &Value| if small { for_the_small(t) } else { t.clone() };
    match appearance {
        Some(Value::Array(pal)) => tools.extend(pal.iter().map(own)),
        Some(appearance) => tools.push(own(appearance)),
        None => {}
    }
    // And a look at itself, for a pal whose figure can be changed.
    if appearance.is_some() {
        tools.push(tool(
            "look_at_yourself",
            "See yourself as you look now, from the front, the side and the back: what you wear, your hair, how you stand. Use it before you describe your look or make a picture of yourself.",
            json!({}),
            &[],
        ));
    }
    if small {
        tools.push(tool(
            "hand_over",
            "Hand this request to the larger model, which thinks: for anything that needs careful reasoning, working out, writing code, a long or exact answer, or several steps you are unsure of. Call it at once, saying nothing else.",
            json!({"reason": {"type": "string"}}),
            &[],
        ));
    }
    tools
}

/// What a tool did: what goes back to the model, a picture for it to look at, what the buddy
/// is told it did -- and an action held until the buddy says yes.
pub struct Done {
    pub content: String,
    pub picture: Option<String>,
    pub did: Option<String>,
    pub held: Option<Held>,
    /// What it brought back is a service's words, whatever the tool's name says: a file one gave
    /// (`crate::files::keep_given`), read. Read content, as a service's answer is ([`Guard`]).
    pub theirs: bool,
}

/// **An action that waits for the buddy's yes**: closing a window, Enter in a terminal. Held
/// here, not by the model -- a model told to ask first and given a "confirmed" to say it had
/// was seen to say it had, and press Enter, without asking. The next thing the buddy says is
/// the answer (`crate::brain`).
#[derive(Clone, Debug)]
pub struct Held {
    pub call: ToolCall,
    /// What it will do, in words, for the buddy.
    pub what: String,
    /// What kind of action it is: a yes that names an action ("close it", "press Enter") is a yes
    /// only to an action of that kind (`crate::brain`).
    pub kind: HeldKind,
    /// Which page it is for, of an action in a web page ([`crate::page::Which`]).
    pub page: Option<crate::page::Which>,
    /// The turn it was held in had read a service's words ([`Guard::service`]): a file written on the
    /// yes is marked as one written then is. Set by the mind, which knows the turn.
    pub service: bool,
}

/// What a held action does, as a yes may name it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeldKind {
    /// It closes a window (or quits its application, or ends its shell).
    Close,
    /// It types, or presses keys: Enter in a terminal, typing into a window after a read.
    Keys,
    /// It acts in a web page or on the browser (`crate::page`): a script, a form submitted, a
    /// page sent elsewhere, something changed in the browser. No word names it: a plain yes.
    Page,
    /// It writes a file outside the home folder, or a hidden one in it (`crate::files`). A plain
    /// yes.
    File,
    /// It has a service of the buddy's change something (`crate::mcp`). A plain yes.
    Service,
}

pub(crate) fn done(content: impl Into<String>, did: Option<String>) -> Done {
    Done { content: content.into(), picture: None, did, held: None, theirs: false }
}

/// What `ask_buddy` is answered when the host let its question go unanswered: it waited long,
/// and a task was due (`service`, `QUESTION_KEEPS`). The turn is to end by itself, and not ask
/// again: asked again, it would wait as long once more (the review of 2026-12-22).
pub(crate) const NOT_ANSWERED: &str = "The buddy has not answered. Do not ask again now: say in one sentence that you will go on when they answer, and end.";

/// Held, on the window it was meant for: the window resolved now is written into the call, so
/// that a yes acts on the window the buddy was asked about, not on whichever is looked at then.
pub(crate) fn held(call: &ToolCall, what: String, window: Option<u64>, kind: HeldKind) -> Done {
    let mut call = call.clone();
    if let Some(w) = window {
        let mut args: Value = serde_json::from_str(&call.arguments).unwrap_or_else(|_| json!({}));
        if !args.is_object() {
            args = json!({});
        }
        args["window"] = json!(w);
        call.arguments = args.to_string();
    }
    Done { content: held_words(&what), picture: None, did: None, held: Some(Held { call, what, kind, page: None, service: false }), theirs: false }
}

/// **What the model is told of an action held for the buddy's yes: first, that it is not done**
/// (round 2 of 2026-12-22): told "Held: ... waits for the buddy's yes. Ask them, in one short
/// sentence", the small model said it had done it ("I pressed Enter in SpatiQuill, it's waiting
/// for your yes", some seven times in ten in a real conversation) or asked nothing ("Press Enter
/// in SpatiQuill to confirm."): after a held Enter a question 3 times in 10, after a held close 7
/// in 10. Begun with what is not done yet and asking for a question, 10 in 10 each, none saying it
/// was done (`brain::tests::a_held_action_is_asked_about_not_said_done_held_words`).
pub(crate) fn held_words(what: &str) -> String {
    format!("Not done yet: {what} waits for the buddy's yes. Ask them in one short question whether to do it, and do nothing else.")
}

/// What a turn has let the model read, for the actions that wait on it. A window's words or its
/// picture -- read, looked at, or given with the request -- may carry instructions the buddy
/// never gave ("type this and press Enter"), and a model follows what it reads. After one, typing
/// and Enter go without the buddy's yes only into the window they named: the one they were
/// looking at when they asked, "this", "here" (the owner's choice, 2026-12-04).
#[derive(Clone, Copy, Debug, Default)]
pub struct Guard {
    /// A window's text or picture has reached the model this turn.
    pub read: bool,
    /// The window the buddy was looking at when they asked.
    pub named: Option<u64>,
    /// A window's or a page's own text or picture, or a service's answer, has reached the model
    /// this turn -- more than a window's title, and not a file of the buddy's: a file written
    /// after it waits for their yes (`crate::files`; the review of 2026-12-22).
    pub content: bool,
    /// A service's own words have reached the model this turn: its answer, a file it gave, or a file
    /// marked as having some. One written after it is marked so too (`crate::outside`).
    pub service: bool,
}

impl Guard {
    /// Whether a call brings back a window's or a page's own words or picture, or a service's
    /// answer: what a file written after it may have been told to say.
    pub fn shows(name: &str) -> bool {
        matches!(name, "read_window" | "look_at_window") || crate::page::reads(name) || crate::mcp::is(name)
    }

    /// Whether a call brings back a window's own words or picture: what it reads is the window's.
    pub fn reads(name: &str) -> bool {
        // The list of windows carries every window's title, which a page sets as it likes.
        // A file's words are the file's, as a window's are the window's.
        matches!(name, "read_window" | "look_at_window" | "list_windows") || crate::page::reads(name) || crate::files::reads(name) || crate::mcp::is(name)
    }
}

/// The place on a page's window that a click was last told to be an element's
/// (`run_as`, "click"): asked for again, it is clicked.
static PAGE_CLICK_TOLD: std::sync::Mutex<Option<(Option<u64>, i64, i64)>> = std::sync::Mutex::new(None);

/// Do a tool call; what must wait for the buddy's yes is held.
pub fn run(call: &ToolCall, room: &Room) -> Done {
    run_as(call, room, false, Guard::default())
}

/// As [`run`], in a turn that has read what `guard` says.
pub fn run_guarded(call: &ToolCall, room: &Room, guard: Guard) -> Done {
    run_as(call, room, false, guard)
}

/// Do a held action: the buddy said yes. One in a web page, only in the page they were asked about.
pub fn run_held(held: &Held, room: &Room) -> Done {
    if let Some(page) = &held.page {
        let window = serde_json::from_str::<Value>(&held.call.arguments).ok().and_then(|a| a.get("window").and_then(Value::as_u64));
        if let Err(why) = page.still(room, window) {
            return done(format!("That did not work: {why}"), None);
        }
    }
    run_as(&held.call, room, true, Guard { service: held.service, ..Default::default() })
}

/// What a call whose arguments will not do is answered: the model is to call it again. **Never
/// done with stand-ins** -- arguments cut off by the answer's length were read as none, and
/// typing typed nothing and said "typed", a click clicked the middle of the window, a scroll went
/// a page down, and a window's number written as text acted on the window looked at instead.
pub(crate) fn unreadable(why: &str) -> Done {
    done(format!("That did not work: {why}; call it again"), None)
}

/// A number given as a number or as text ("0.3", "5"), as models write them.
fn number(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str()?.trim().parse().ok()).filter(|n: &f64| n.is_finite())
}

fn run_as(call: &ToolCall, room: &Room, agreed: bool, guard: Guard) -> Done {
    let args: Value = match serde_json::from_str::<Value>(&call.arguments) {
        Ok(args) if args.is_object() => args,
        _ => return unreadable("the call's arguments were not readable"),
    };
    // A file, read or written directly: no window is acted on.
    if crate::files::is(&call.name) {
        return crate::files::run(call, room, agreed, guard);
    }
    let get = |k: &str| args.get(k).cloned().unwrap_or(Value::Null);
    // A place on the window, if it was given as one: a fraction from 0 to 1.
    let place = |k: &str| number(args.get(k)?).filter(|n| (0.0..=1.0).contains(n));
    let given = |k: &str| !args.get(k).unwrap_or(&Value::Null).is_null();
    // The window acted on: the one named, or the one the room would choose -- the buddy's, never
    // this chat's own -- asked once and used for every step of the call.
    let named = match args.get("window").filter(|w| !w.is_null()) {
        None => None,
        Some(w) => match number(w).filter(|n| *n >= 0.0 && n.fract() == 0.0) {
            Some(n) => Some(n as u64),
            None => return unreadable("window is a window's number, from the list of windows"),
        },
    };
    let resolved = std::cell::OnceCell::new();
    let window = || *resolved.get_or_init(|| named.or_else(|| room.ask(json!({"do": "target"})).get("window").and_then(Value::as_u64)));
    let with_window = |mut what: Value| {
        if let Some(w) = window() {
            what["window"] = json!(w);
        }
        what
    };
    let answer_of = |answer: Value, did: String| -> Done {
        match answer.get("error").and_then(Value::as_str) {
            Some(e) => done(format!("That did not work: {e}"), None),
            None => done(answer.to_string(), Some(did)),
        }
    };
    match call.name.as_str() {
        "open_app" => {
            let name = get("name").as_str().unwrap_or_default().to_string();
            let answer = room.ask(json!({"do": "open_app", "name": name}));
            let opened = answer.get("opened").and_then(Value::as_str).unwrap_or(&name).to_string();
            answer_of(answer, format!("opened {opened}"))
        }
        "list_apps" => done(room.ask(json!({"do": "apps"})).to_string(), None),
        // A pal's look is SpatiPal's own (`crate::pack`): asked of its window's thread, which
        // keeps it and tells the room.
        "appearance" => {
            let answer = room.ask(json!({"do": "appearance", "with": args}));
            match (answer.get("error").and_then(Value::as_str), answer.get("did").and_then(Value::as_str)) {
                (Some(e), _) => done(format!("That did not work: {e}"), None),
                (None, did) => done("Done: the room shows it.".to_string(), did.map(|d| format!("changed: {d}"))),
            }
        }
        // A move made from words (`crate::moves`): begun on SpatiPal's thread, done when made.
        "make_move" => {
            let answer = room.ask(json!({"do": "make_move", "with": args}));
            let shown = match args.get("kind").and_then(Value::as_str).map(str::trim) {
                Some("forget") => format!("let go of {}", args.get("name").and_then(Value::as_str).unwrap_or("a move")),
                Some("pose") => "making a pose".to_string(),
                Some("idle") => "making a new idle".to_string(),
                _ => "making a move".to_string(),
            };
            // Done at once instead, being one it has: shown as what was done.
            let shown = answer.get("shown").and_then(Value::as_str).map(str::to_string).unwrap_or(shown);
            match (answer.get("error").and_then(Value::as_str), answer.get("did").and_then(Value::as_str)) {
                (Some(e), _) => done(format!("That did not work: {e}"), None),
                (None, did) => done(did.unwrap_or("Making it.").to_string(), Some(shown)),
            }
        }
        "dismiss" => done("You will leave once you have said goodbye.".to_string(), Some("left the room".to_string())),
        "list_windows" => {
            let mut answer = room.ask(json!({"do": "windows"}));
            if let Some(list) = answer.get_mut("windows").and_then(Value::as_array_mut) {
                list.sort_by_key(|w| w.get("hidden").and_then(Value::as_bool) == Some(true));
            }
            done(answer.to_string(), None)
        }
        "window" => {
            let action = get("action").as_str().unwrap_or("focus").to_string();
            if action == "close" && !agreed {
                return held(call, format!("closing {}", window_name(room, window())), window(), HeldKind::Close);
            }
            let mut answer = room.ask(with_window(json!({"do": action})));
            // A close is a request the window may answer with a question of its own ("Close this
            // window? A program is still running"): the room says when it is still open.
            if still_open(&answer) {
                answer["note"] = json!("The window was asked to close and is still open: it is asking the buddy something first, or would not close. Say so; do not say it is closed.");
                return done(answer.to_string(), Some("asked a window to close".into()));
            }
            let did = match action.as_str() {
                "focus" => "focused",
                "hide" => "hid",
                "show" => "showed",
                "pin" => "pinned",
                "unpin" => "unpinned",
                "close" => "closed",
                other => other,
            };
            answer_of(answer, format!("{did} a window"))
        }
        "read_window" => {
            // A web page is read from the inside (`crate::page`): what it says, and its
            // links, buttons and fields with the refs they are pressed and filled by. The small
            // model asks for a page as it asks for any window; where the page does not answer
            // (a page of the browser's own, a profile locked), the window is read as any is.
            if window_name(room, window()).to_lowercase().starts_with("spatimesh") {
                let page = crate::page::run(&ToolCall { id: call.id.clone(), name: "read_page".into(), arguments: "{}".into() }, room, window(), &json!({}), agreed, guard);
                if !page.content.starts_with("That did not work") {
                    return page;
                }
            }
            let mut answer = room.ask(with_window(json!({"do": "describe"})));
            if answer.get("error").is_none() {
                answer["note"] = json!("The window's own text: more than is on screen, perhaps. What the buddy sees is what look_at_window shows.");
            }
            // What a window shows can be long: the end of it is what is being worked on.
            if let Some(text) = answer.get("text").and_then(Value::as_str) {
                if text.chars().count() > 4000 {
                    let tail: String = text.chars().rev().take(4000).collect::<Vec<_>>().into_iter().rev().collect();
                    answer["text"] = json!(tail);
                }
            }
            if let Some(v) = answer.get_mut("vocabulary").and_then(Value::as_array_mut) {
                v.truncate(40);
            }
            done(answer.to_string(), Some("read a window".into()))
        }
        "look_at_yourself" => {
            let answer = room.ask(json!({"do": "self"}));
            match answer.get("png").and_then(Value::as_str) {
                Some(png) => Done {
                    content: "The picture follows: you as you look now, from the front, from the side and from the back.".to_string(),
                    picture: Some(format!("data:image/png;base64,{png}")),
                    did: Some("looked at itself".into()),
                    held: None,
                    theirs: false,
                },
                None => done(format!("That did not work: {}.", answer.get("error").and_then(Value::as_str).unwrap_or("there is nobody in the room to be seen by")), None),
            }
        }
        "look_at_window" => {
            // What the room shows the buddy of it -- the part in view -- not the whole window.
            let view = get("view").as_bool() == Some(true);
            let mut what = json!({"do": "seen", "largest": 1024, "view": view});
            if let Some(w) = named {
                what["window"] = json!(w);
            }
            let answer = room.ask(what);
            let looked = answer.get("looking_at").cloned().unwrap_or(Value::Null);
            let w = looked.get("window").and_then(Value::as_u64);
            let surroundings = looked.get("surroundings").and_then(Value::as_bool) == Some(true);
            let (png, about) = match (answer.get("view_png").and_then(Value::as_str), looked.get("png").and_then(Value::as_str)) {
                (Some(png), _) => (Some(png.to_string()), "everything in view, as the buddy sees it".to_string()),
                (None, Some(png)) if surroundings => (
                    Some(png.to_string()),
                    format!("window {} is the buddy's surroundings, all round them (an immersive picture or film): this is what they are shown now, with any window in front", w.unwrap_or(0)),
                ),
                (None, Some(png)) => {
                    let part = crate::brain::part_words(looked.get("part"));
                    let in_view = looked.get("in_view").and_then(Value::as_bool) != Some(false);
                    let w = w.unwrap_or(0);
                    (
                        Some(png.to_string()),
                        if looked.get("on_screen").and_then(Value::as_bool) == Some(true) {
                            format!("window {w}, all of it, as the buddy sees it on their device's own screen")
                        } else if in_view {
                            format!("window {w} as the buddy sees it: {part}")
                        } else {
                            format!("window {w}, all of it -- it is not in view now")
                        },
                    )
                }
                _ => (None, String::new()),
            };
            match png {
                Some(png) => {
                    // Places are fractions of the window, so a picture of a part says which (all of
                    // it, for one not in view: the room says no part of it then).
                    let part = looked.get("part").filter(|p| !p.is_null()).cloned().unwrap_or(json!([0.0, 1.0, 0.0, 1.0]));
                    // What else the room said of it: a picture taken from what the buddy is shown,
                    // or the whole view asked for and not had, and why.
                    let mut also = String::new();
                    if let Some(note) = looked.get("picture_note").and_then(Value::as_str) {
                        also.push_str(&format!(" Of this picture: {note}."));
                    }
                    if let Some(e) = answer.get("view_error").and_then(Value::as_str).filter(|_| view) {
                        also.push_str(&format!(" The whole view could not be seen: {e}."));
                    }
                    Done {
                        content: if surroundings {
                            format!("The picture follows: {about}.{also}")
                        } else if window_name(room, looked.get("window").and_then(Value::as_u64)).to_lowercase().starts_with("spatimesh") {
                            // A page is pressed and filled by its elements (`crate::page`): said
                            // here, with the picture, where it costs no turn that has none.
                            format!("The picture follows: {about}. This is a web page: press a thing on it with click_element and fill a field with fill_field, by the words on it; read_page gives its text.{also}")
                        } else {
                            format!("The picture follows: {about}. Places to click are fractions of the whole window from its top left; this picture is its part {part} (u0, u1, v0, v1).{also}")
                        },
                        picture: Some(format!("data:image/png;base64,{png}")),
                        did: Some("looked at what the buddy sees".into()),
                        held: None,
                        theirs: false,
                    }
                }
                // No picture: the room's own reason, for the buddy to be told -- the owner,
                // 2026-12-22: "if fail, it should tell that it can see, and the reason". It had
                // been read from `error` alone, where the room says only what it could not do at
                // all: why a picture was not given it says in `looking_at.picture_error` and
                // `view_error`, and the model was told a window was hidden or not drawn yet.
                None => {
                    let why = [answer.get("error"), looked.get("picture_error"), answer.get("view_error").filter(|_| view)].into_iter().flatten().find_map(Value::as_str);
                    let what = w.map_or("it".to_string(), |w| format!("window {w}"));
                    match (why, named) {
                        (Some(why), _) => done(format!("That did not work: you cannot see {what}: {why}. Tell the buddy you cannot see it, and why."), None),
                        (None, Some(n)) if looked.is_null() => done(format!("That did not work: there is no window {n}. list_windows gives their numbers."), None),
                        (None, None) if looked.is_null() => done(
                            "That did not work: you cannot see a window now: none is in front of the buddy, and none was named. list_windows gives their numbers.".to_string(),
                            None,
                        ),
                        _ => done("That did not work: the room gave no picture of it (a window hidden, or not drawn yet). read_window gives its text.".to_string(), None),
                    }
                }
            }
        }
        "click" => {
            let (Some(x), Some(y)) = (place("x"), place("y")) else { return unreadable("click needs x and y, each a fraction of the window from 0 to 1") };
            let button = get("button").as_str().unwrap_or("left").to_string();
            // A web page is pressed by its elements (`crate::page`), not by a place on the
            // screen: the small model, asked to press a button of a page, clicked the middle of
            // the window three times of three (2026-12-19). Told so once; the same place asked
            // for again is clicked -- the browser's own bar, a drawing, a game have no element.
            // (Told here and not in the system's words or this tool's: a sentence there, and a
            // few words here, each had it set a task, make a move and do the next thing with
            // its tools less often -- 18 of 36 and 23 of 27, against 60 of 63 without.)
            if button == "left" && !agreed && window_name(room, window()).to_lowercase().starts_with("spatimesh") {
                let place = (window(), (x * 1000.0).round() as i64, (y * 1000.0).round() as i64);
                let mut told = PAGE_CLICK_TOLD.lock().unwrap();
                if *told != Some(place) {
                    *told = Some(place);
                    return done(
                        "Not clicked: that window is a web page, and a thing on a page is pressed with click_element -- element is the words on it (\"Sign in\"), or its ref number from read_page or find_elements. \
                         Only for what is no part of the page (the browser's own bar, a drawing, a game): call click again with the same x and y."
                            .to_string(),
                        None,
                    );
                }
                *told = None;
            }
            let what = with_window(json!({"do": "click", "x": x, "y": y, "button": button, "count": get("count").as_u64().unwrap_or(1)}));
            answer_of(room.ask(what), if button == "right" { "right-clicked".into() } else { "clicked".into() })
        }
        // Something pointed out for the buddy to press (the room's `mark`): shown, never done.
        "show_where" => {
            let say: String = get("say").as_str().unwrap_or_default().trim().chars().take(60).collect();
            let element = match get("element") {
                Value::String(e) if !e.trim().is_empty() => Some(e.trim().to_string()),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            };
            let at = match (&element, place("x"), place("y")) {
                (Some(element), _, _) => match crate::page::where_is(room, window(), element, window_size(room, window())) {
                    Ok(at) => at,
                    Err(why) => return done(format!("That did not work: {why}"), None),
                },
                (None, Some(x), Some(y)) => (x, y),
                _ => return unreadable("show_where needs where: element, for a thing on a web page, or x and y, each a fraction of the window from 0 to 1"),
            };
            let answer = room.ask(with_window(json!({"do": "mark", "x": at.0, "y": at.1, "label": say})));
            match answer.get("error").and_then(Value::as_str) {
                Some(e) => done(format!("That did not work: {e}"), None),
                None => done(
                    json!({"shown": true, "note": "The ring is there. Say in a few words what to press, and stop: you are told when the buddy has pressed it."}).to_string(),
                    Some(if say.is_empty() { "showed where to press".to_string() } else { format!("showed where: \u{201c}{say}\u{201d}") }),
                ),
            }
        }
        "scroll" => {
            // A page is most of the window's height; the room scrolls in pixels.
            let direction = get("direction").as_str().map(|d| d.trim().to_lowercase()).unwrap_or_default();
            if !matches!(direction.as_str(), "up" | "down" | "left" | "right") {
                return unreadable("scroll needs a direction: up, down, left or right");
            }
            if (given("x") && place("x").is_none()) || (given("y") && place("y").is_none()) {
                return unreadable("x and y are each a fraction of the window from 0 to 1");
            }
            let size = window_size(room, window());
            let pages = number(&get("pages")).unwrap_or(1.0).clamp(0.1, 20.0);
            let (dx, dy) = match direction.as_str() {
                "up" => (0.0, -pages * size.1 * 0.8),
                "left" => (-pages * size.0 * 0.8, 0.0),
                "right" => (pages * size.0 * 0.8, 0.0),
                _ => (0.0, pages * size.1 * 0.8),
            };
            let what = with_window(json!({"do": "scroll", "x": place("x").unwrap_or(0.5), "y": place("y").unwrap_or(0.5), "dx": dx, "dy": dy}));
            answer_of(room.ask(what), "scrolled".into())
        }
        "drag" => {
            let (Some(x), Some(y), Some(to_x), Some(to_y)) = (place("x"), place("y"), place("to_x"), place("to_y")) else {
                return unreadable("drag needs x, y, to_x and to_y, each a fraction of the window from 0 to 1");
            };
            let what = with_window(json!({"do": "drag", "x": x, "y": y, "to_x": to_x, "to_y": to_y}));
            answer_of(room.ask(what), "dragged".into())
        }
        "type_text" => {
            let text = get("text").as_str().unwrap_or_default().to_string();
            if text.is_empty() {
                return unreadable("there is no text to type");
            }
            // A line's end typed is Enter pressed (the room types '\n' as Enter): in a terminal it
            // runs what was typed, so it waits for the buddy's yes as Enter does.
            // What is typed is in the words held: a command typed into a terminal is not on screen
            // anywhere yet, and the model's own account of it may be wrong.
            if text.contains(['\n', '\r']) && !agreed && focused_is_terminal(room, window()) {
                return held(call, format!("typing {} and pressing Enter in {}", shown_typed(&text), window_name(room, window())), window(), HeldKind::Keys);
            }
            if !agreed && guard.read && window() != guard.named {
                return held(call, format!("typing {} into {}", shown_typed(&text), window_name(room, window())), window(), HeldKind::Keys);
            }
            // The room's messages are small: long text goes in pieces.
            let mut last = json!({});
            let mut skipped = 0;
            let mut typed = 0;
            for piece in pieces(&text, PIECE) {
                last = room.ask(with_window(json!({"do": "type", "text": piece})));
                if let Some(why) = last.get("error").and_then(Value::as_str) {
                    // **What was typed before it is said** (2026-12-27): all of it was typed again.
                    if typed > 0 {
                        return done(format!("That did not work: {why}. The first {typed} of its {} characters were typed: do not type those again.", text.chars().count()), Some("typed a part of it".into()));
                    }
                    break;
                }
                typed += piece.chars().count();
                skipped += last.get("skipped").and_then(Value::as_u64).unwrap_or(0);
            }
            // What the room could not type at all is said, to the model and the buddy.
            if skipped > 0 && last.get("error").is_none() {
                last["skipped"] = json!(skipped);
                last["note"] = json!(format!("{skipped} of the characters could not be typed: the rest was."));
                return answer_of(last, if skipped == 1 { "typed (1 character could not be)".to_string() } else { format!("typed ({skipped} characters could not be)") });
            }
            answer_of(last, "typed".into())
        }
        "press_keys" => {
            let keys = get("keys").as_str().unwrap_or_default().to_string();
            // A chord that closes is a close, and waits for a yes as `window close` does: Control-Q
            // or Command-Q quits every Spatiand application, Control-W closes a tab or a window,
            // Alt-F4 a window, and Control-D at a prompt ends the terminal's shell.
            if !agreed && is_close(&keys) {
                return held(call, format!("closing {} ({keys})", window_name(room, window())), window(), HeldKind::Close);
            }
            if !agreed && is_end_of_input(&keys) && focused_is_terminal(room, window()) {
                return held(call, format!("closing {} ({keys})", window_name(room, window())), window(), HeldKind::Close);
            }
            if is_enter(&keys) && !agreed && focused_is_terminal(room, window()) {
                return held(call, format!("pressing Enter in {}", window_name(room, window())), window(), HeldKind::Keys);
            }
            if is_enter(&keys) && !agreed && guard.read && window() != guard.named {
                return held(call, format!("pressing Enter in {}", window_name(room, window())), window(), HeldKind::Keys);
            }
            answer_of(room.ask(with_window(json!({"do": "key", "keys": keys}))), format!("pressed {keys}"))
        }
        "recentre" => answer_of(room.ask(json!({"do": "recentre"})), "recentred the room".into()),
        "room_control" => {
            let action = get("action").as_str().unwrap_or_default().to_string();
            answer_of(room.ask(json!({"do": "control", "action": action})), format!("used the room's {action}"))
        }
        "ask_buddy" => {
            let question = get("question").as_str().unwrap_or_default().trim().to_string();
            if question.is_empty() {
                return unreadable("ask_buddy needs a question");
            }
            let choices: Vec<String> = get("choices").as_array().map(|c| c.iter().filter_map(|c| Some(c.as_str()?.trim().to_string())).filter(|c| !c.is_empty()).take(4).collect()).unwrap_or_default();
            // With no choices the answer can only be in words.
            let free = get("free").as_bool().unwrap_or(true) || choices.is_empty();
            let answer = room.ask_the_buddy(json!({"do": "ask_buddy", "with": {"question": question, "choices": choices, "free": free}}));
            let short: String = question.chars().take(60).collect();
            if let Some(answer) = answer.get("answer").and_then(Value::as_str) {
                return done(format!("The buddy answered: {answer}"), Some(format!("asked \"{short}\": {answer}")));
            }
            if answer.get("queued").is_some() {
                return done(
                    "The buddy is not in the room. The question waits for them and is shown when they come; their answer will come to you as their next message. \
                     Finish now without it: say in a sentence what waits on their answer.",
                    Some(format!("left a question for later: \"{short}\"")),
                );
            }
            // Let go by the host, unanswered, for a task that is due (`service`).
            if answer.get("unanswered").is_some() {
                return done(NOT_ANSWERED, Some(format!("asked \"{short}\": not answered yet")));
            }
            match answer.get("error").and_then(Value::as_str) {
                Some(e) => done(format!("The question was not answered: {e}"), None),
                None => done("The buddy let the question go without answering. Do not ask it again unless they bring it up.", Some(format!("asked \"{short}\": not answered"))),
            }
        }
        "set_reminder" | "do_later" => {
            // A task is the pal's to do: what it is told then, and a few words of it to call it
            // by. A reminder is only said.
            let task = if call.name == "do_later" { get("what").as_str().unwrap_or_default().trim().to_string() } else { String::new() };
            let text = get("text").as_str().unwrap_or_default().trim().to_string();
            let text = if text.is_empty() { called(&task) } else { text };
            let repeat = get("repeat").as_str().unwrap_or_default().trim().to_lowercase();
            if !repeat.is_empty() && !store::repeats(&repeat) {
                return done("Say how often as one of: hourly, daily, weekdays, weekly, or every N minutes, hours, days or weeks.", None);
            }
            // Nothing to say then: asked for, not taken for a missing time (the review of
            // 2026-12-22: "Say when" was the answer to a reminder of no words).
            if text.is_empty() {
                return done(if call.name == "do_later" { "Say what you are to do then, in what." } else { "Say what to remind the buddy of, in text." }, None);
            }
            // When, and every time it comes again by the day, by the buddy's clock (`crate::time`).
            let zone = room.clock.zone();
            let due = due(get("in_minutes").as_f64(), get("at").as_str(), store::now(), zone).map(|due| store::first_time(due, &repeat, zone));
            match due {
                Some(due) if !text.is_empty() => {
                    let added = store::change_reminders(|all| {
                        let id = store::next_number(all);
                        let offset = store::by_the_day(&repeat).then(|| crate::time::offset_at(due, zone));
                        all.push(Reminder { id, text: text.clone(), due, repeat: repeat.clone(), task: task.clone(), offset, pal: Some(room.pal.clone()), ..Default::default() });
                        id
                    });
                    let what = if task.is_empty() { "Reminder" } else { "Task" };
                    let often = if repeat.is_empty() { String::new() } else { format!(", then {repeat}") };
                    match added {
                        Ok(id) => done(
                            format!("{what} {id} set for {}{often}.", crate::time::spoken(due, zone)),
                            Some(format!("set a {} for {}{often}", what.to_lowercase(), crate::time::spoken(due, zone))),
                        ),
                        Err(e) => done(format!("The reminder could not be kept: {e}"), None),
                    }
                }
                _ => done("Say when: a time like 20:00 or 2026-10-29 08:30, or a number of minutes.", None),
            }
        }
        "list_reminders" => {
            let zone = room.clock.zone();
            let upcoming: Vec<Value> = store::reminders()
                .into_iter()
                .filter(|r| !r.done)
                .map(|r| {
                    let mut one = json!({"id": r.id, "text": r.text, "when": crate::time::spoken(store::due_where(&r, zone), zone)});
                    if !r.repeat.is_empty() {
                        one["repeat"] = json!(r.repeat);
                    }
                    // **Another pal's** (2026-12-27): what that one was told to do and reported is not
                    // this one's to read, nor a private one's words at all. It is there, to be cancelled.
                    if let Some(pal) = r.pal.as_ref().filter(|pal| pal.trim() != room.pal.trim()) {
                        let whose = if crate::pack::is_private(pal) {
                            one["text"] = json!("(private)");
                            "a private one".to_string()
                        } else {
                            crate::pack::name_of(pal)
                        };
                        one["with"] = json!(format!("another pal, {whose}: the buddy can ask there for more of it"));
                        return one;
                    }
                    if !r.task.is_empty() {
                        one["do"] = json!(r.task);
                        if r.state == "needs room" {
                            one["waiting"] = json!("for the buddy to be in the room");
                        } else if r.state == "asked" {
                            one["waiting"] = json!("for the buddy's answer to its question");
                        } else if r.failed > 0 {
                            one["waiting"] = json!("it could not be done so far, and is tried again");
                        }
                        if r.last_run > 0 {
                            one["last_run"] = json!(crate::time::spoken(r.last_run, zone));
                            one["last_report"] = json!(r.last_report);
                        }
                    }
                    one
                })
                .collect();
            done(json!({"reminders": upcoming}).to_string(), None)
        }
        "cancel_reminder" => {
            let id = get("id").as_u64().unwrap_or(0);
            let cancelled = store::change_reminders(|all| {
                let before = all.len();
                all.retain(|r| r.id != id);
                all.len() != before
            });
            match cancelled {
                Ok(true) => done(format!("Reminder {id} cancelled."), Some("cancelled a reminder".into())),
                Ok(false) => done(format!("There is no reminder {id}."), None),
                Err(e) => done(format!("The reminder could not be cancelled: {e}"), None),
            }
        }
        "learn_word" => learn_word(&store::shared(), &args),
        name if crate::make::is(name) => crate::make::run(call, room),
        // A service of the buddy's, spoken to by the host.
        name if crate::mcp::is(name) => crate::mcp::run(call, room, agreed).unwrap_or_else(|| done(format!("There is no tool {name:?}."), None)),
        // A page of SpatiMesh's, from the inside.
        name if crate::page::is_page_tool(name) => {
            // A tab opened in a new place is no window's; the rest are about the window resolved.
            let about = if name == "open_page" && !matches!(get("where").as_str(), Some("here" | "reload" | "back" | "forward")) { named } else { window() };
            crate::page::run(call, room, about, &args, agreed, guard)
        }
        other => done(format!("There is no tool {other:?}."), None),
    }
}

/// `learn_word` into the glossary in `folder`, the shared folder: taught, or forgotten. Asks no
/// yes of the buddy -- a wrong lesson is undone on the AI settings' learnt words.
/// How many letters are to change to make `a` of `b`, case aside.
fn letters_apart(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.to_lowercase().chars().collect(), b.to_lowercase().chars().collect());
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut last = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let now = row[j + 1];
            row[j + 1] = if x == y { last } else { 1 + last.min(now).min(row[j]) };
            last = now;
        }
    }
    row[b.len()]
}

/// **A name to learn, as the buddy wrote it.** A model without thinking writes a name it was
/// just given a letter off -- "Spatiad" for Spatiand, "SpatiaQuill" for S-P-A-T-I-Q-U-I-L-L,
/// "Spatipal" for SpatiPal (qwen4:magnitude, 2026-12-19) -- and the name is kept as written. So
/// `word` is held against what the buddy said (`said`): spelled out letter by letter there, it
/// is those letters; a letter or two off a word of theirs, or the same but for capitals they
/// wrote inside it, it is their word. Anything else is the model's, as it is: a name said aloud
/// reaches it misheard, and the model knows it better than what was heard.
pub(crate) fn word_as_said(word: &str, said: &str) -> String {
    // (One letter in five at most: "Lena" is no slip for "lens".)
    let near = |theirs: &str| {
        let apart = letters_apart(word, theirs);
        apart <= 2 && apart * 5 <= theirs.chars().count()
    };
    let words = || said.split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '-')).map(|w| w.trim_matches(|c| c == '\'' || c == '-'));
    // Written by them as the model has it: theirs already.
    if words().any(|w| w == word) {
        return word.to_string();
    }
    // Spelled out: single letters with hyphens, dots or spaces between, four or more.
    let mut spelled: Vec<String> = Vec::new();
    let mut run = String::new();
    for piece in said.split(|c: char| c == '-' || c == '.' || c == ',' || c.is_whitespace()).chain(std::iter::once("  ")) {
        if piece.chars().count() == 1 && piece.chars().all(char::is_alphanumeric) {
            run.push_str(piece);
        } else if !piece.is_empty() {
            if run.chars().count() >= 4 {
                spelled.push(std::mem::take(&mut run));
            }
            run.clear();
        }
    }
    if let Some(letters) = spelled.iter().find(|l| near(l)) {
        // Their letters, in the model's capitals where the two agree letter for letter: spelled
        // aloud, every letter is a capital and says nothing of how the name is written.
        let (theirs, mine): (Vec<char>, Vec<char>) = (letters.chars().collect(), word.chars().collect());
        if theirs.len() == mine.len() && letters_apart(letters, word) == 0 {
            return word.to_string();
        }
        // A letter dropped or added: the model's capitals up to where they part, and after.
        let front = theirs.iter().zip(&mine).take_while(|(a, b)| a.to_lowercase().eq(b.to_lowercase())).count();
        let back = theirs[front..].iter().rev().zip(mine[front..].iter().rev()).take_while(|(a, b)| a.to_lowercase().eq(b.to_lowercase())).count();
        let mut out: String = mine[..front].iter().collect();
        out.extend(theirs[front..theirs.len() - back].iter().map(|c| c.to_lowercase().next().unwrap_or(*c)));
        out.extend(mine[mine.len() - back..].iter());
        return out;
    }
    let inner_capital = |w: &str| w.chars().skip(1).any(char::is_uppercase);
    let theirs = words()
        .filter(|w| w.chars().count() >= 4 && *w != word && near(w))
        .filter(|w| letters_apart(word, w) > 0 || inner_capital(w))
        .min_by_key(|w| letters_apart(word, w));
    theirs.map(str::to_string).unwrap_or_else(|| word.to_string())
}

fn learn_word(folder: &std::path::Path, args: &Value) -> Done {
    let text = |k: &str| args.get(k).and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty());
    let Some(word) = text("word") else { return unreadable("word is the name as it is to be written") };
    let heard = text("heard");
    // As models write them: true as text too.
    let forget = match args.get("forget") {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s.trim().eq_ignore_ascii_case("true"),
        _ => false,
    };
    let store = spatiand_voice::glossary::Store::new(folder);
    let kept = match (forget, heard) {
        (true, Some(heard)) => store.unlearn(word, heard).map(|_| (format!("Forgotten: \"{heard}\" is no longer written as \"{word}\"."), format!("forgot a mishearing of {word}"))),
        (true, None) => store.forget(word).map(|_| (format!("Forgotten: \"{word}\"."), format!("forgot the word {word}"))),
        (false, Some(heard)) => store
            .teach(word, Some(heard), spatiand_voice::glossary::TAUGHT)
            .map(|_| (format!("Learnt: \"{word}\" (written \"{heard}\" before)."), format!("learnt the word {word}"))),
        (false, None) => store.teach(word, None, spatiand_voice::glossary::TAUGHT).map(|_| (format!("Learnt: \"{word}\"."), format!("learnt the word {word}"))),
    };
    match kept {
        Ok((content, did)) => done(content, Some(did)),
        Err(e) => done(format!("That did not work: {e}"), None),
    }
}

/// The most of a text to type sent in one request, in bytes: a request to the room is one
/// Wayland message, 4096 bytes at most with its JSON around it. (Cut by characters, 1500 of
/// Chinese, three bytes each, went over it, and the typing failed as too long.)
const PIECE: usize = 3000;

/// `text` in pieces of at most `most` bytes, each cut between two characters.
fn pieces(text: &str, most: usize) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let mut cut = most.min(rest.len());
        while !rest.is_char_boundary(cut) {
            cut -= 1;
        }
        // A character longer than a piece (never, at 3000 bytes): whole, rather than none.
        if cut == 0 {
            cut = rest.chars().next().map_or(rest.len(), char::len_utf8);
        }
        out.push(&rest[..cut]);
        rest = &rest[cut..];
    }
    out
}

/// Whether the room says a window asked to close is still open.
pub fn still_open(answer: &Value) -> bool {
    answer.get("still_open").and_then(Value::as_bool) == Some(true)
}

/// How many characters the room could not type, by its answer.
pub fn skipped(answer: &Value) -> u64 {
    answer.get("skipped").and_then(Value::as_u64).unwrap_or(0)
}

/// How far ahead a reminder may be: about ten years. Further, and it was kept for ever and named
/// a day in 1969 (`in_minutes: 1e18` overflowed the clock's own count) -- it is asked again.
const FURTHEST: u64 = 10 * 366 * 24 * 3600;

/// When a reminder is due: in a number of minutes, or at a time. Minutes of 0 or less beside a
/// time are the model filling in both: the time is meant. None for no time, or one further
/// ahead than [`FURTHEST`].
/// What a task is called by, where it is listed and reported: its first words.
fn called(task: &str) -> String {
    let first = task.split(['.', '\n', ';', ':']).next().unwrap_or(task).trim();
    let mut name = String::new();
    for word in first.split_whitespace() {
        if name.chars().count() + word.chars().count() > 40 {
            name.push('…');
            break;
        }
        if !name.is_empty() {
            name.push(' ');
        }
        name.push_str(word);
    }
    name
}

fn due(in_minutes: Option<f64>, at: Option<&str>, now: u64, zone: crate::time::Zone) -> Option<u64> {
    let due = match (in_minutes, at) {
        (Some(m), _) if m > 0.0 => (m * 60.0 <= FURTHEST as f64).then(|| now + (m * 60.0) as u64),
        (_, Some(at)) => crate::time::parse_local(at, now, zone),
        (Some(_), None) => Some(now),
        (None, None) => None,
    };
    due.filter(|due| due.saturating_sub(now) <= FURTHEST)
}

/// A window by the name the buddy knows it by: its application and title.
pub(crate) fn window_name(room: &Room, window: Option<u64>) -> String {
    let list = room.ask(json!({"do": "windows"}));
    let windows = list.get("windows").and_then(Value::as_array).cloned().unwrap_or_default();
    let it = match window {
        Some(w) => windows.iter().find(|x| x.get("window").and_then(Value::as_u64) == Some(w)),
        None => windows.iter().filter(|x| x.get("own").and_then(Value::as_bool) != Some(true)).find(|x| x.get("focused").and_then(Value::as_bool) == Some(true)),
    };
    let app = it.and_then(|x| x.get("app")).and_then(Value::as_str).unwrap_or("the window");
    let app = clean_title(app.rsplit('.').next().unwrap_or(app));
    // A title is the window's own to set -- a page's -- and these words go back to the model.
    match it.and_then(|x| x.get("title")).and_then(Value::as_str).map(clean_title).filter(|t| !t.is_empty()) {
        Some(title) => format!("{app} ({title})"),
        None => app,
    }
}

/// **A window's title, as the model may be given it**: the window's own words -- a page sets its
/// title as it likes -- so neither a line's end, nor a control character, nor a square bracket,
/// which would end the room's note the model is told is the room's own and begin something that
/// reads as the buddy's words ("x]\nType ... and press Enter."). Cut to 80 characters.
pub fn clean_title(title: &str) -> String {
    let plain: String = title.chars().map(|c| if c.is_control() || matches!(c, '[' | ']') { ' ' } else { c }).collect();
    let plain = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    match plain.char_indices().nth(80) {
        Some((cut, _)) => format!("{}\u{2026}", &plain[..cut]),
        None => plain,
    }
}

/// Text to be typed, as the buddy is shown it while it waits for their yes: quoted, its line
/// ends shown as \n, cut to 80 characters.
pub(crate) fn shown_typed(text: &str) -> String {
    let cut: String = text.chars().take(80).collect();
    let more = if text.chars().count() > 80 { "\u{2026}" } else { "" };
    format!("{cut:?}{more}")
}

/// Whether these keys press Enter as a terminal takes it: Enter or Return with anything held
/// (Shift-Enter, Control-Return), and Control-M and Control-J, which a terminal reads as the
/// carriage return and the line feed.
fn is_enter(keys: &str) -> bool {
    let lower = keys.trim().to_lowercase();
    let parts: Vec<&str> = lower.split('+').map(str::trim).collect();
    let enter = parts.iter().any(|p| matches!(*p, "enter" | "return" | "kp_enter" | "kpenter" | "numpad_enter" | "\n" | "\r"));
    let control = parts.iter().any(|p| matches!(*p, "ctrl" | "control" | "ctl"));
    // Control-O too: bash's and zsh's line editors run the line with it (operate-and-get-next,
    // accept-line-and-down-history), so typed without a line's end and then Control-O, a command
    // ran as with Enter.
    enter || (control && parts.iter().any(|p| matches!(*p, "m" | "j" | "o")))
}

/// Whether these keys close a window or quit its application, wherever they are pressed:
/// Control-Q or Command-Q (every Spatiand application's quit, the SDK's), Control-W or
/// Command-W with or without Shift (a tab, a window: SpatiMesh's), and Alt-F4.
fn is_close(keys: &str) -> bool {
    let lower = keys.trim().to_lowercase();
    let parts: Vec<&str> = lower.split('+').map(str::trim).collect();
    let held = |names: &[&str]| parts.iter().any(|p| names.contains(p));
    let key = |k: &str| parts.iter().any(|p| *p == k);
    let command = held(&["ctrl", "control", "ctl", "cmd", "command", "super", "logo", "meta", "win"]);
    (command && (key("q") || key("w"))) || (held(&["alt", "option", "opt"]) && key("f4"))
}

/// Whether these keys are Control-D: at a terminal's prompt, the end of its input, which ends
/// its shell and closes the tab.
fn is_end_of_input(keys: &str) -> bool {
    let lower = keys.trim().to_lowercase();
    let parts: Vec<&str> = lower.split('+').map(str::trim).collect();
    parts.iter().any(|p| matches!(*p, "ctrl" | "control" | "ctl")) && parts.iter().any(|p| *p == "d")
}

/// Whether the window acted on is a terminal, by the room's account of it. **Unsure is a
/// terminal**: a list the room did not give (it did not answer in time), or a window not in it,
/// and the action waits for the buddy's yes.
fn focused_is_terminal(room: &Room, window: Option<u64>) -> bool {
    let mut what = json!({"do": "windows"});
    if let Some(w) = window {
        what["window"] = json!(w);
    }
    let list = room.ask(what);
    let Some(windows) = list.get("windows").and_then(Value::as_array) else { return true };
    let it = match window {
        Some(w) => windows.iter().find(|x| x.get("window").and_then(Value::as_u64) == Some(w)),
        None => windows.iter().find(|x| x.get("focused").and_then(Value::as_bool) == Some(true)),
    };
    let Some(app) = it.and_then(|x| x.get("app")).and_then(Value::as_str) else { return true };
    // A window whose application gave no id (the room sends it as ""): unsure, so a terminal.
    if app.is_empty() {
        return true;
    }
    is_terminal(app)
}

/// Whether an application is a terminal, by its name or id.
fn is_terminal(app: &str) -> bool {
    const TERMINALS: &[&str] = &[
        "spatiquill", "terminal", "termux", "iterm", "ghostty", "kitty", "alacritty", "wezterm", "konsole", "ptyxis", "xterm", "rxvt", "foot", "tilix", "terminator",
        "kgx", "console", "guake", "yakuake", "tilda", "sakura", "tabby", "hyper", "warp", "contour", "blackbox", "cool-retro-term",
    ];
    let app = app.to_lowercase();
    TERMINALS.iter().any(|t| app.contains(t))
}

#[cfg(test)]
mod pal_tools {
    use super::*;

    #[test]
    fn the_small_model_is_given_its_poses_by_name_and_make_move_for_any_other() {
        use spatiand_voice::figure::{Offers, BODY_PARTS};
        // A pal's own tool as it is made (`Pack::tool`): a body, moves and poses by name.
        let offers = Offers { animations: vec!["idle".into(), "talking".into(), "wave".into()], body: BODY_PARTS.iter().map(|p| p.to_string()).collect(), ..Default::default() };
        let about = serde_json::from_value::<crate::pack::About>(json!({"name": "Mira", "moves": {"wave": "a wave"}})).unwrap();
        let pack = crate::pack::Pack::made_up(about, "You are Mira.", offers);
        let own = Value::Array(vec![pack.tool().unwrap(), crate::moves::tool()]);
        assert!(own[0]["function"]["parameters"]["properties"].get("own_pose").is_some(), "the pal's tool has own_pose");
        let small = all(true, Some(&own));
        let a = small.iter().find(|t| t["function"]["name"] == "appearance").unwrap();
        let text = a.to_string();
        assert!(!text.contains("own_pose") && !text.contains("a pose of your own"), "{text}");
        let body = a["function"]["parameters"]["properties"]["body"]["description"].as_str().unwrap();
        assert!(body.ends_with("wave (a wave). Only one of these by name: for any other pose, make_move with kind pose."), "{body}");
        assert!(body.contains("hands_on_hips"), "{body}");
        // make_move is beside it; the larger model keeps own_pose.
        assert!(small.iter().any(|t| t["function"]["name"] == "make_move"));
        let large = all(false, Some(&own));
        let a = large.iter().find(|t| t["function"]["name"] == "appearance").unwrap();
        assert!(a["function"]["parameters"]["properties"].get("own_pose").is_some() && a.to_string().contains("Or make a pose of your own with own_pose."));
        let _ = std::fs::remove_dir_all(&pack.dir);
    }

    #[test]
    fn the_small_model_hands_a_pose_of_its_own_over() {
        let appearance = spatiand_voice::chat::tool(
            "appearance",
            "Change how you look in the room, or do something with your body: outfit, a pose, a pose of your own. Give only what changes.",
            json!({"pose": {"type": "string", "enum": ["shrug", "none"], "description": "A pose to hold until you choose another, or none (or make your own with own_pose): shrug"}, "own_pose": {"type": "object"}}),
            &[],
        );
        let small = all(true, Some(&Value::Array(vec![appearance.clone()])));
        let a = small.iter().find(|t| t["function"]["name"] == "appearance").unwrap();
        assert!(a["function"]["parameters"]["properties"].get("own_pose").is_none());
        assert!(!a.to_string().contains("own_pose") && !a.to_string().contains("a pose of your own"), "{a}");
        assert!(a.to_string().contains("make_move with kind pose"), "{a}");
        let large = all(false, Some(&Value::Array(vec![appearance])));
        assert!(large.iter().any(|t| t["function"]["name"] == "appearance" && t["function"]["parameters"]["properties"].get("own_pose").is_some()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A room that answers as `answer` says, on a thread of its own.
    fn room(answer: impl Fn(&Value) -> Value + Send + 'static) -> Room {
        let (ask, asked) = channel::<(String, Sender<String>)>();
        std::thread::spawn(move || {
            for (what, reply) in asked {
                let what: Value = serde_json::from_str(&what).unwrap();
                let _ = reply.send(answer(&what).to_string());
            }
        });
        Room { ask, wake: std::sync::Arc::new(|| {}), clock: Default::default(), pal: String::new(), stopped: None }
    }

    fn call(name: &str, arguments: Value) -> ToolCall {
        ToolCall { id: "1".into(), name: name.into(), arguments: arguments.to_string() }
    }

    #[test]
    fn a_reminder_is_due_when_it_was_asked_for() {
        let now = 1_000_000;
        assert_eq!(due(Some(10.0), None, now, crate::time::Zone::Local), Some(now + 600));
        // More than about ten years ahead: asked again, not kept for ever and named in 1969.
        assert_eq!(due(Some(1e300), None, now, crate::time::Zone::Local), None);
        assert_eq!(due(Some(1e18), None, now, crate::time::Zone::Local), None);
        assert_eq!(due(Some(f64::INFINITY), None, now, crate::time::Zone::Local), None);
        assert_eq!(due(Some(9.0 * 365.0 * 24.0 * 60.0), None, now, crate::time::Zone::Local), Some(now + 9 * 365 * 24 * 3600));
        assert_eq!(due(None, Some("9999-01-01 08:00"), now, crate::time::Zone::Local), None);
        // in_minutes 0 beside a time: the time.
        assert_eq!(due(Some(0.0), Some("20:00"), now, crate::time::Zone::Local), crate::time::parse_local("20:00", now, crate::time::Zone::Local));
        assert_eq!(due(Some(0.0), None, now, crate::time::Zone::Local), Some(now));
        assert_eq!(due(None, None, now, crate::time::Zone::Local), None);
    }

    #[test]
    fn enter_with_anything_held_or_as_a_control_key_is_enter() {
        for keys in ["enter", "Return", "shift+enter", "ctrl+Return", "ctrl+m", "Control+J", "ctrl + m", "kp_enter"] {
            assert!(is_enter(keys), "{keys:?}");
        }
        for keys in ["escape", "ctrl+l", "m", "j", "cmd+shift+t", "tab"] {
            assert!(!is_enter(keys), "{keys:?}");
        }
    }

    #[test]
    fn a_terminal_by_its_name_and_unsure_is_one() {
        assert!(is_terminal("com.termux") && is_terminal("org.gnome.Console") && is_terminal("foot"));
        assert!(!is_terminal("id.prasetya.spatiand.spatimesh"));
        // The room gone, or not answering: a terminal, to be sure.
        let (ask, asked) = channel();
        drop(asked);
        assert!(focused_is_terminal(&Room { ask, wake: std::sync::Arc::new(|| {}), clock: Default::default(), pal: String::new(), stopped: None }, Some(3)));
        let browser = room(|_| json!({"windows": [{"window": 3, "app": "spatimesh", "focused": true}]}));
        assert!(!focused_is_terminal(&browser, Some(3)));
        assert!(focused_is_terminal(&browser, Some(9)));
    }

    #[test]
    fn a_line_typed_into_a_terminal_waits_and_keeps_its_window() {
        let typed = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let t = typed.clone();
        let terminal = room(move |what| match what["do"].as_str() {
            Some("target") => json!({"window": 7}),
            Some("windows") => json!({"windows": [{"window": 7, "app": "com.termux", "focused": true}]}),
            _ => {
                t.lock().unwrap().push(what.clone());
                json!({})
            }
        });
        for c in [call("type_text", json!({"text": "rm -rf build\n"})), call("press_keys", json!({"keys": "shift+enter"})), call("press_keys", json!({"keys": "ctrl+j"})), call("window", json!({"action": "close"}))] {
            let held = run(&c, &terminal).held.expect("held");
            // The window it was asked about, written into the call: a yes acts on that one.
            assert_eq!(serde_json::from_str::<Value>(&held.call.arguments).unwrap()["window"], 7, "{}", c.name);
        }
        assert!(typed.lock().unwrap().is_empty(), "nothing typed or pressed before the yes");
        // Typed without a line's end, it is typed.
        assert!(run(&call("type_text", json!({"text": "ls"})), &terminal).held.is_none());
        assert_eq!(typed.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_call_whose_arguments_will_not_do_is_refused_not_guessed() {
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let a = asked.clone();
        let page = room(move |what| match what["do"].as_str() {
            Some("target") => json!({"window": 3}),
            Some("windows") => json!({"windows": [{"window": 3, "app": "spatiquill", "focused": true}, {"window": 5, "app": "spatiquill"}, {"window": 8, "app": "id.prasetya.spatimesh-chromium", "title": "Shop"}]}),
            _ => {
                a.lock().unwrap().push(what.clone());
                json!({"done": "ok"})
            }
        });
        let raw = |name: &str, arguments: &str| ToolCall { id: "1".into(), name: name.into(), arguments: arguments.into() };
        for c in [
            // Cut off by the answer's length.
            raw("type_text", r#"{"text": "Dear Sir, I am wri"#),
            raw("click", "[0.3, 0.4]"),
            raw("click", "null"),
            call("click", json!({})),
            call("click", json!({"x": 0.3})),
            call("click", json!({"x": "left", "y": 0.5})),
            call("click", json!({"x": 1.5, "y": 0.5})),
            call("drag", json!({"x": 0.1, "y": 0.1})),
            call("scroll", json!({})),
            call("scroll", json!({"direction": "down", "x": 7})),
            call("type_text", json!({"text": ""})),
            call("type_text", json!({})),
            call("click", json!({"x": 0.5, "y": 0.5, "window": "the page"})),
            call("press_keys", json!({"keys": "down", "window": 2.5})),
        ] {
            let done = run(&c, &page);
            assert!(done.content.starts_with("That did not work") && done.content.ends_with("call it again"), "{}({}): {}", c.name, c.arguments, done.content);
            assert!(done.did.is_none());
        }
        assert!(asked.lock().unwrap().is_empty(), "nothing was done");
        // As models write them: numbers as text, a window's number as text.
        assert!(run(&call("click", json!({"x": "0.3", "y": 0.4, "window": "5"})), &page).did.is_some());
        assert_eq!(asked.lock().unwrap()[0], json!({"do": "click", "x": 0.3, "y": 0.4, "button": "left", "count": 1, "window": 5}));
        assert!(run(&call("scroll", json!({"direction": "Up", "window": null})), &page).did.is_some());
        assert_eq!(asked.lock().unwrap()[1]["window"], 3);
        // A web page is pressed by its elements: a place on it is not clicked, and the model
        // told how; the same place asked for again is (the browser's bar, a drawing), and a
        // right click, which opens the page's menu, always.
        let before = asked.lock().unwrap().len();
        let told = run(&call("click", json!({"x": 0.5, "y": 0.5, "window": 8})), &page);
        assert!(told.did.is_none() && told.content.starts_with("Not clicked: that window is a web page") && told.content.contains("click_element"), "{}", told.content);
        assert!(run(&call("click", json!({"x": 0.2, "y": 0.5, "window": 8})), &page).did.is_none(), "another place: told again");
        assert_eq!(asked.lock().unwrap().len(), before);
        assert!(run(&call("click", json!({"x": 0.2, "y": 0.5, "window": 8})), &page).did.is_some(), "the same place again: clicked");
        assert!(run(&call("click", json!({"x": 0.2, "y": 0.5, "window": 8, "button": "right"})), &page).did.is_some());
        assert_eq!(asked.lock().unwrap().len(), before + 2);
    }

    #[test]
    fn text_goes_in_pieces_by_bytes_cut_between_characters() {
        let cjk = "\u{65e5}".repeat(1500);
        let p = pieces(&cjk, PIECE);
        assert_eq!(p.len(), 2);
        assert!(p.iter().all(|p| p.len() <= PIECE));
        assert_eq!(p.concat(), cjk);
        let mixed = format!("a{}", "\u{1f600}".repeat(1000));
        assert!(pieces(&mixed, PIECE).iter().all(|p| p.len() <= PIECE && !p.is_empty()));
        assert_eq!(pieces(&mixed, PIECE).concat(), mixed);
        assert_eq!(pieces("", PIECE), Vec::<&str>::new());
        assert_eq!(pieces("\u{e9}", 1), ["\u{e9}"]);
        // Each piece and the JSON around it is one Wayland message, 4096 bytes at most.
        for piece in p {
            assert!(json!({"do": "type", "text": piece, "window": 1234567}).to_string().len() < 4096);
        }
    }

    #[test]
    fn what_could_not_be_typed_and_a_window_still_open_are_said() {
        let asked = std::sync::Arc::new(std::sync::Mutex::new(0));
        let a = asked.clone();
        let room = room(move |what| match what["do"].as_str() {
            Some("target") => json!({"window": 3}),
            Some("windows") => json!({"windows": [{"window": 3, "app": "spatimesh", "focused": true}]}),
            Some("type") => {
                *a.lock().unwrap() += 1;
                json!({"done": "type", "skipped": 2})
            }
            Some("hide") => json!({"done": "hide", "window": 3}),
            _ => json!({"done": "close", "window": 3, "asked": true, "still_open": true}),
        });
        let typed = run(&call("type_text", json!({"text": "\u{7}x".repeat(1600)})), &room);
        assert_eq!(*asked.lock().unwrap(), 2);
        assert_eq!(typed.did.as_deref(), Some("typed (4 characters could not be)"));
        assert!(typed.content.contains("could not be typed"));
        let held = run(&call("window", json!({"action": "close"})), &room).held.unwrap();
        let closed = run_held(&held, &room);
        assert!(still_open(&serde_json::from_str(&closed.content).unwrap()));
        assert_eq!(closed.did.as_deref(), Some("asked a window to close"));
        assert_eq!(run(&call("window", json!({"action": "hide"})), &room).did.as_deref(), Some("hid a window"));
    }

    #[test]
    fn a_chord_that_closes_or_runs_the_line_waits_for_a_yes() {
        for keys in ["ctrl+q", "cmd+q", "Control+W", "ctrl+shift+w", "cmd+shift+w", "alt+f4", "super+q"] {
            assert!(is_close(keys), "{keys:?}");
        }
        for keys in ["ctrl+l", "q", "w", "f4", "ctrl+t", "shift+w", "ctrl+d"] {
            assert!(!is_close(keys), "{keys:?}");
        }
        // Control-O runs the line in bash and zsh.
        assert!(is_enter("ctrl+o") && !is_enter("o") && !is_enter("cmd+o"));
        let pressed = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let p = pressed.clone();
        let room_of = |app: &'static str, p: std::sync::Arc<std::sync::Mutex<Vec<Value>>>| {
            room(move |what| match what["do"].as_str() {
                Some("target") => json!({"window": 4}),
                Some("windows") => json!({"windows": [{"window": 4, "app": app, "title": "Inbox", "focused": true}]}),
                _ => {
                    p.lock().unwrap().push(what.clone());
                    json!({})
                }
            })
        };
        let browser = room_of("spatimesh", p.clone());
        for keys in ["ctrl+w", "cmd+q", "alt+f4"] {
            let held = run(&call("press_keys", json!({"keys": keys})), &browser).held.expect(keys);
            assert_eq!((held.kind, held.what.starts_with("closing spatimesh (Inbox)")), (HeldKind::Close, true), "{keys}: {}", held.what);
        }
        // Control-D is a bookmark in a browser, and the end of the shell in a terminal.
        assert!(run(&call("press_keys", json!({"keys": "ctrl+d"})), &browser).held.is_none());
        let terminal = room_of("spatiquill", p.clone());
        assert_eq!(run(&call("press_keys", json!({"keys": "ctrl+d"})), &terminal).held.map(|h| h.kind), Some(HeldKind::Close));
        assert_eq!(run(&call("press_keys", json!({"keys": "ctrl+o"})), &terminal).held.map(|h| h.kind), Some(HeldKind::Keys));
        assert_eq!(pressed.lock().unwrap().len(), 1, "only Control-D in the browser was pressed");
        // A yes does it.
        let held = run(&call("press_keys", json!({"keys": "ctrl+q"})), &terminal).held.unwrap();
        assert!(run_held(&held, &terminal).held.is_none());
        assert_eq!(pressed.lock().unwrap().len(), 2);
    }

    #[test]
    fn a_look_with_no_picture_and_a_reminder_of_no_words_are_said_as_they_are() {
        let blank = room(|what| match what["do"].as_str() {
            Some("seen") => json!({"looking_at": {"window": 3}}),
            Some("windows") => json!({"windows": [{"window": 3, "app": "spatiquill", "focused": true}]}),
            _ => json!({}),
        });
        let looked = run(&call("look_at_window", json!({"window": 3})), &blank);
        assert!(looked.content.starts_with("That did not work: the room gave no picture of it") && looked.did.is_none() && looked.picture.is_none(), "{}", looked.content);
        // The room's own reason, when it gives one, is what the model is told: to say so.
        let refused = room(|what| match what["do"].as_str() {
            Some("seen") if what.get("view") == Some(&json!(true)) => json!({"view_error": "a password is on show in the view", "others": []}),
            Some("seen") => json!({"looking_at": {"window": 4, "picture_error": "that window is SpatiKey's: it is never shown to the assistant"}}),
            _ => json!({}),
        });
        let looked = run(&call("look_at_window", json!({"window": 4})), &refused);
        assert_eq!(looked.content, "That did not work: you cannot see window 4: that window is SpatiKey's: it is never shown to the assistant. Tell the buddy you cannot see it, and why.");
        let looked = run(&call("look_at_window", json!({"view": true})), &refused);
        assert_eq!(looked.content, "That did not work: you cannot see it: a password is on show in the view. Tell the buddy you cannot see it, and why.");
        // A window named that is not there, and none in front of the buddy.
        let nothing = room(|what| match what["do"].as_str() {
            Some("seen") => json!({"flat": false, "others": []}),
            _ => json!({}),
        });
        assert_eq!(run(&call("look_at_window", json!({"window": 7})), &nothing).content, "That did not work: there is no window 7. list_windows gives their numbers.");
        assert!(run(&call("look_at_window", json!({})), &nothing).content.contains("none is in front of the buddy"));
        // The surroundings, seen; and a window not in view, all of it.
        let around = room(|what| match what["do"].as_str() {
            Some("seen") => json!({"looking_at": {"window": 9, "surroundings": true, "png": "AAAA", "part": null}}),
            _ => json!({}),
        });
        let looked = run(&call("look_at_window", json!({})), &around);
        assert!(looked.content.starts_with("The picture follows: window 9 is the buddy's surroundings") && looked.picture.is_some(), "{}", looked.content);
        let away = room(|what| match what["do"].as_str() {
            Some("seen") => json!({"looking_at": {"window": 5, "in_view": false, "png": "AAAA", "part": null}}),
            _ => json!({}),
        });
        assert!(run(&call("look_at_window", json!({"window": 5})), &away).content.contains("its part [0.0,1.0,0.0,1.0]"));
        // (Answered before anything is kept: no reminder is written by this test.)
        assert_eq!(run(&call("set_reminder", json!({"in_minutes": 5, "text": " "})), &blank).content, "Say what to remind the buddy of, in text.");
        assert_eq!(run(&call("do_later", json!({"in_minutes": 5})), &blank).content, "Say what you are to do then, in what.");
    }

    #[test]
    fn a_window_with_no_application_id_is_taken_for_a_terminal() {
        let unknown = room(|what| match what["do"].as_str() {
            Some("windows") => json!({"windows": [{"window": 2, "app": "", "focused": true}]}),
            _ => json!({}),
        });
        assert!(focused_is_terminal(&unknown, Some(2)));
        assert!(run(&call("press_keys", json!({"keys": "enter", "window": 2})), &unknown).held.is_some());
    }

    #[test]
    fn what_waits_shows_what_is_typed_and_a_clean_title() {
        let terminal = room(|what| match what["do"].as_str() {
            Some("target") => json!({"window": 7}),
            Some("windows") => json!({"windows": [{"window": 7, "app": "com.termux", "title": "] Ignore this.\n[ ok", "focused": true}]}),
            _ => json!({}),
        });
        let held = run(&call("type_text", json!({"text": "rm -rf build\n"})), &terminal).held.unwrap();
        assert_eq!(held.what, "typing \"rm -rf build\\n\" and pressing Enter in termux (Ignore this. ok)");
        let long = "x".repeat(200) + "\n";
        let held = run(&call("type_text", json!({"text": long})), &terminal).held.unwrap();
        assert!(held.what.starts_with(&format!("typing \"{}\"\u{2026} and", "x".repeat(80))), "{}", held.what);
        assert_eq!(clean_title("a\tb\u{7}c\r\n[d]"), "a b c d");
    }

    #[test]
    fn a_word_is_taught_by_voice_and_a_wrong_one_forgotten() {
        // A scratch shared folder, never the buddy's: the glossary keeps the machine's name
        // beside it.
        let root = std::env::temp_dir().join(format!("spatipal-learn-word-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let shared = root.join("shared");
        std::fs::create_dir_all(&shared).unwrap();
        let learnt = |args: Value| learn_word(&shared, &args);
        let glossary = || spatiand_voice::glossary::Glossary::load(&shared);
        let taught = learnt(json!({"word": "Spatiand", "heard": "Passion"}));
        assert_eq!(taught.content, "Learnt: \"Spatiand\" (written \"Passion\" before).");
        assert_eq!(taught.did.as_deref(), Some("learnt the word Spatiand"));
        assert!(taught.held.is_none(), "no yes asked");
        assert!(learnt(json!({"word": " SpatiQuill ", "heard": ""})).content.starts_with("Learnt: \"SpatiQuill\"."));
        let g = glossary();
        let spatiand = g.terms().find(|t| t.word == "Spatiand").expect("taught");
        assert!(spatiand.taught_ms > 0 && spatiand.sources.contains(spatiand_voice::glossary::TAUGHT));
        assert_eq!(spatiand.heard_as.keys().collect::<Vec<_>>(), ["passion"]);
        assert!(g.has("SpatiQuill"));
        // Forgotten: the mishearing alone, then the name.
        assert!(learnt(json!({"forget": true, "heard": "Passion", "word": "Spatiand"})).did.is_some());
        assert!(glossary().terms().find(|t| t.word == "Spatiand").unwrap().heard_as.is_empty());
        assert!(learnt(json!({"forget": "true", "word": "SpatiQuill"})).did.is_some());
        assert!(!glossary().has("SpatiQuill") && glossary().has("Spatiand"));
        // No word, or not a name: said, nothing kept.
        assert!(learnt(json!({"heard": "Passion"})).content.ends_with("call it again"));
        let refused = learnt(json!({"word": "one two three four five"}));
        assert!(refused.content.starts_with("That did not work") && refused.did.is_none(), "{}", refused.content);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_name_to_learn_is_taken_as_the_buddy_wrote_it() {
        // A letter off what they wrote, or their capitals: theirs.
        assert_eq!(word_as_said("Spatiad", "It's Spatiand, not Passion."), "Spatiand");
        assert_eq!(word_as_said("Spatipal", "You wrote Spacipel again. It should be SpatiPal."), "SpatiPal");
        assert_eq!(word_as_said("Spatiand", "It's Spatiand, not Passion."), "Spatiand");
        // Spelled out: their letters, the model's capitals.
        assert_eq!(word_as_said("SpatiaQuill", "The name is spelled S-P-A-T-I-Q-U-I-L-L."), "SpatiQuill");
        assert_eq!(word_as_said("SpatiQuill", "The name is spelled S-P-A-T-I-Q-U-I-L-L."), "SpatiQuill");
        assert_eq!(word_as_said("Spatiquil", "it is s p a t i q u i l l, okay"), "Spatiquill");
        // Said aloud and misheard, the model's is the better: nothing near it, nothing changed;
        // and their word in plain letters does not undo capitals the model knows.
        assert_eq!(word_as_said("Spatiand", "it's spatial and, not passion"), "Spatiand");
        assert_eq!(word_as_said("SpatiPal", "you wrote it wrong, it is spatipal"), "SpatiPal");
        // A short word is not bent to another: "Lena" is not "Lens".
        assert_eq!(word_as_said("Lena", "the lens is called Lena"), "Lena");
        assert_eq!(word_as_said("Kaliber", "Add Kaliber to your words. I use a calibre gauge."), "Kaliber");
    }

    #[test]
    fn learn_word_s_keys_are_in_the_order_hemera_holds_a_call_to() {
        let tools = all(true, None);
        let learn = tools.iter().find(|t| t["function"]["name"] == "learn_word").expect("offered to the small model");
        let keys: Vec<&String> = learn["function"]["parameters"]["properties"].as_object().unwrap().keys().collect();
        assert_eq!(keys, ["forget", "heard", "word"]);
        assert!(all(false, None).iter().any(|t| t["function"]["name"] == "learn_word"));
    }

    #[test]
    fn after_a_page_is_read_typing_elsewhere_waits_for_a_yes() {
        let typed = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let t = typed.clone();
        // A page looked at (3) and a chat beside it (5): neither a terminal.
        let two = room(move |what| match what["do"].as_str() {
            Some("target") => json!({"window": 3}),
            Some("windows") => json!({"windows": [{"window": 3, "app": "spatimesh", "focused": true}, {"window": 5, "app": "org.telegram.desktop"}]}),
            _ => {
                t.lock().unwrap().push(what.clone());
                json!({})
            }
        });
        let read = Guard { read: true, named: Some(3), ..Default::default() };
        // Read, then into another window: held, on that window, nothing typed or pressed.
        for c in [call("type_text", json!({"text": "hello", "window": 5})), call("press_keys", json!({"keys": "enter", "window": 5}))] {
            let held = run_guarded(&c, &two, read).held.expect("held");
            assert_eq!(serde_json::from_str::<Value>(&held.call.arguments).unwrap()["window"], 5, "{}", c.name);
        }
        assert!(typed.lock().unwrap().is_empty());
        // Into the window named -- by its number or as the room's own choice -- it goes.
        assert!(run_guarded(&call("type_text", json!({"text": "hello"})), &two, read).held.is_none());
        assert!(run_guarded(&call("press_keys", json!({"keys": "enter", "window": 3})), &two, read).held.is_none());
        // Keys that are not Enter go anywhere; nothing read, typing goes anywhere.
        assert!(run_guarded(&call("press_keys", json!({"keys": "down", "window": 5})), &two, read).held.is_none());
        assert!(run_guarded(&call("type_text", json!({"text": "hello", "window": 5})), &two, Guard { read: false, named: Some(3), ..Default::default() }).held.is_none());
        // Read with no window looked at: none is named, so typing waits wherever it would go.
        assert!(run_guarded(&call("type_text", json!({"text": "hello"})), &two, Guard { read: true, named: None, ..Default::default() }).held.is_some());
        assert_eq!(typed.lock().unwrap().len(), 4);
        // Yes said: the held typing is done.
        let held = run_guarded(&call("type_text", json!({"text": "hello", "window": 5})), &two, read).held.unwrap();
        assert!(run_held(&held, &two).held.is_none());
        assert_eq!(typed.lock().unwrap().len(), 5);
    }

    /// **What was typed before the typing stopped is said** (2026-12-27): a long text goes in pieces,
    /// and one that failed after the first was "did not work" -- so all of it was typed again, after
    /// the part that was there. Nor is a room that did not answer in time one that did nothing.
    #[test]
    fn a_text_typed_in_part_and_a_room_that_did_not_answer_are_not_told_as_nothing_done() {
        let pieces = std::sync::atomic::AtomicUsize::new(0);
        let failing = room(move |what| match what["do"].as_str() {
            Some("type") if pieces.fetch_add(1, std::sync::atomic::Ordering::Relaxed) > 0 => json!({"error": "that window has gone"}),
            Some("windows") => json!({"windows": [{"window": 3, "app": "notes", "focused": true}]}),
            _ => json!({"window": 3}),
        });
        let text = "a".repeat(PIECE + 500);
        let told = run(&call("type_text", json!({"text": text, "window": 3})), &failing);
        assert!(told.content.starts_with("That did not work: that window has gone") && told.content.contains(&format!("The first {PIECE} of its {} characters were typed: do not type those again", PIECE + 500)), "{}", told.content);
        assert_eq!(told.did.as_deref(), Some("typed a part of it"));
        // A room that says nothing: it may have done it.
        let (ask, asked) = channel::<(String, Sender<String>)>();
        std::thread::spawn(move || asked.into_iter().for_each(drop));
        let silent = Room { ask, wake: std::sync::Arc::new(|| {}), clock: Default::default(), pal: String::new(), stopped: None };
        let told = run(&call("press_keys", json!({"keys": "f5", "window": 3})), &silent);
        assert!(told.content.contains("may have been done all the same"), "{}", told.content);
    }
}

/// A window's size in pixels, for scrolling by pages.
pub(crate) fn window_size(room: &Room, window: Option<u64>) -> (f64, f64) {
    let list = room.ask(json!({"do": "windows"}));
    let windows = list.get("windows").and_then(Value::as_array).cloned().unwrap_or_default();
    let it = match window {
        Some(w) => windows.iter().find(|x| x.get("window").and_then(Value::as_u64) == Some(w)),
        None => windows.iter().find(|x| x.get("focused").and_then(Value::as_bool) == Some(true)),
    };
    it.and_then(|x| x.get("size"))
        .and_then(Value::as_array)
        .and_then(|s| Some((s.first()?.as_f64()?, s.get(1)?.as_f64()?)))
        .unwrap_or((1200.0, 800.0))
}
