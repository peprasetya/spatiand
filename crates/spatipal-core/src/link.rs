//! What a device and a host say to each other about SpatiPal, when the mind is on the host.
//!
//! The host that holds the session ([`crate::service`]) has the conversation, the models and the
//! reminders; a device is its window, ears, voice and hands. So a device sends what was asked
//! ([`Up::Ask`]) and the room's answers ([`Up::Room`]); the host sends the answer as it is written
//! ([`Down::Told`]), what to say aloud, and what to ask the room.
//!
//! Each is one JSON object, carried however the two are linked (`spatiand_stream::side`). An end
//! passes over what it cannot read: a message added later is nothing to an older build.
//!
//! **Each end says what it does that the first builds did not** (round 3 of the review of
//! 2026-12-22): a host in its [`Down::Welcome`] ([`CAN`]), a device in its [`Up::Hello`]
//! ([`DEVICE_CAN`]). What the other end has not said it does is not asked of it: the older way is
//! taken, or the thing is left out, and nothing is lost. An older end says nothing, and passes over
//! the list of a newer one.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use spatiand_ai::AiSettings;

use crate::brain::Told;
use crate::store::{Chat, Settings};

/// What a host of this build does that the first builds did not, as its [`Down::Welcome`] says:
///
/// - `route`: an [`Ask`] with [`Ask::route`] is sorted into the chat it belongs in beside its
///   answer, and moved there with [`Down::Routed`] when it belongs elsewhere;
/// - `forget`: [`Up::Forget`];
/// - `reply`: what a change made in the settings did is answered with [`Down::Reply`], to a device
///   that reads it ([`DEVICE_CAN`]);
/// - `spoken`: [`Up::Spoken`], a device's word that its voice has said what it was sent.
/// - `notices`: a reminder or a report it sends a device that says so too ([`Down::Notice`], said
///   aloud there) is counted in [`Up::Spoken`] as a [`Down::Say`] is: while the device says it,
///   another device's answer waits as it does for an answer's voice.
pub const CAN: &[&str] = &["route", "forget", "reply", "spoken", "notices"];

/// What a device of this build does that the first builds did not, as its [`Up::Hello`] says:
///
/// - `reply`: it reads [`Down::Reply`]; one that does not say so is answered with a
///   [`Down::Notice`];
/// - `hush`: a [`Down::Hush`] while it says nothing takes nothing from what it is hearing, and
///   opens no time in which its name is not needed (it did both, 2026-12-23). Only such a device
///   is hushed whenever the buddy asks at another; any is, when that cuts its own answer.
/// - `forget`: it reads [`Down::Forget`], a chat deleted on another device. One that does not say
///   so is not told, and a chat it still shows is a new conversation when it is asked in there
///   (`crate::service`).
/// - `spoken`: it tells a host that says it can ([`CAN`]) when its voice has said what that host
///   sent it ([`Up::Spoken`]). **Only such a device is waited for** (one voice at a time,
///   `crate::service`): another device asking while it still says an answer is answered, and its
///   voice says that once this one is done. One that does not say so is never waited for: hushed,
///   as before, when the buddy asks at another.
/// - `elsewhere`: it reads [`Down::Elsewhere`], and its own voice -- the "Yes?" to its name -- waits
///   while another device says something.
/// - `notices`: of a host that says it can ([`CAN`]), it counts each [`Down::Notice`] in what it
///   tells with [`Up::Spoken`], as a [`Down::Say`]: its voice saying a reminder is its voice
///   saying something, and is waited for (FIX5 left it uncounted: a reminder said at one device was
///   talked over by another's answer). Neither end counts it unless both say so.
pub const DEVICE_CAN: &[&str] = &["reply", "hush", "forget", "spoken", "elsewhere", "notices"];

/// A turn asked of the host: what [`crate::brain::Turn`] is on a device, and the chat whole --
/// the host may not have it yet.
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Ask {
    /// The device's own number for the turn: what the host tells of it comes marked with it.
    pub tag: u64,
    /// The chat, with the question as its last.
    pub chat: Chat,
    pub look: bool,
    pub settings: Settings,
    pub ai: AiSettings,
    pub appearance: Option<Value>,
    pub looks: String,
    /// How long ago the buddy stopped speaking, when it was said aloud.
    pub ended_ms: Option<u64>,
    pub may_agree: bool,
    /// The question's last words are the buddy's answer to this one of what waited for them
    /// (`store::Waiting`): it is taken off the list, and the model is given the question too.
    #[serde(default)]
    pub answers: Option<u64>,
    /// A turn the device began itself, not the buddy's words: a picture it began is ready, the
    /// buddy pressed what it pointed out (`brain::Turn::own`). Said outright, not told by a '('
    /// at the start of the words: Whisper writes "(laughs)" before what was said, and the buddy
    /// may type one too -- "(laughs) Yes." said to what waited for a yes was taken for the pal's
    /// own turn, and was no yes (the review of 2026-12-22). False from a device older than this.
    #[serde(default)]
    pub own: bool,
    /// **Where the request belongs is decided beside its answer** (`crate::topics`; round 3 of
    /// the review of 2026-12-22): the host asks the router as it begins the turn, and nothing of
    /// the turn is told, said or done until the router has answered (`brain::Routing`). In the
    /// chat it was asked in, the turn goes on; elsewhere, it is dropped unseen and the device told
    /// where with [`Down::Routed`], to ask there without this. Set only of a host that says it
    /// can ([`CAN`]): asked before the answer as [`Up::Route`], an older host never answered, and
    /// the request was lost. False from a device older than this, and an older host passes over
    /// it: then the request is answered where it was asked.
    #[serde(default)]
    pub route: bool,
    /// **The device's offset from UTC, in minutes, as it asks** (`crate::time`; the review of round
    /// 3B, 2026-12-23): where the buddy is, for the hour the mind tells and reads -- it changes with
    /// travel and summer time. None from a device older than this, and the host's own zone is used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub utc_offset: Option<i32>,
}

/// From a device to the host.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Up {
    /// The first thing said: who this is, whether glasses are on it, and what it reads that the
    /// first builds did not ([`DEVICE_CAN`]; none from an older device).
    Hello {
        name: String,
        glasses: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        can: Vec<String>,
        /// Its offset from UTC, in minutes ([`Ask::utc_offset`]); none from an older device.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        utc_offset: Option<i32>,
    },
    Ask(Box<Ask>),
    /// Stop the answer being given.
    Stop,
    /// Forget what waits for a yes.
    LetGo,
    /// What waited for the buddy and was shown ([`Down::Waiting`]) has been seen: a report
    /// read, or a question let go without an answer. It waits no more.
    Seen { id: u64 },
    /// The room's answer to [`Down::Room`] `id`.
    Room { id: u64, answer: String },
    /// Undo the change `id` of the pal `pal`'s memory (`crate::memory`), or make it again if it
    /// was undone: the buddy pressed it in the settings. Answered with a [`Down::Notice`].
    Undo { pal: String, id: u64 },
    /// The buddy's services (`crate::mcp`) as the host has them, please: the settings are
    /// open. Answered with a [`Down::Services`].
    Services,
    /// A change to the services' setup, or to this host's sign-in for one, made in the
    /// settings. Answered with a [`Down::Notice`], and a [`Down::Services`] once it has taken.
    Service(crate::mcp::Change),
    /// Sign in to the service `name` with the browser (`crate::sign_in`): the buddy chose it
    /// in the settings. The service is to send the browser back to `redirect`, on this device.
    /// Answered with a [`Down::SignInAt`], or a [`Down::Notice`] of why not.
    SignIn { name: String, redirect: String },
    /// The browser came back to this device with these, for a sign-in begun by [`Up::SignIn`].
    /// Answered with a [`Down::Notice`], and a [`Down::Services`] once it has taken.
    SignedIn { code: String, state: String },
    /// Of a thing the host made with nobody in the room and keeps for the buddy
    /// (`crate::make`, [`Down::Made`]): this device has `have` bytes of it, in order. Answered
    /// with the next piece; when it has all of it, the host deletes its own.
    Made { name: String, have: u64 },
    /// Where does this request belong (`crate::topics`): asked before it is asked. `current`
    /// is the chat it would go on in. Answered with a [`Down::Routed`], always. **Sent only by
    /// devices older than [`Ask::route`]**, which a host still answers; a device now asks at
    /// once, and the host sorts the request beside its answer.
    Route { tag: u64, text: String, current: String, pal: String, ai: AiSettings },
    /// The buddy is at this device now: something was said or done here, with `glasses` on it or
    /// not, or they were put on here. One says less: where they were on by the last this device
    /// said and are not by this, they came off, and that is all that is said. **So a device says
    /// it for what the buddy did there with `glasses` as it last told that host** -- a change of
    /// them goes first, in a message of its own: told "on" before and "off" with a press, the
    /// host would take the press for the glasses coming off, and the buddy not to be there.
    /// Never for a link that comes back: that says [`Up::Hello`]. With its offset from UTC, in
    /// minutes ([`Ask::utc_offset`]): the buddy's clock is where they are; none from an older device.
    Here {
        glasses: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        utc_offset: Option<i32>,
    },
    /// The chat `id` is deleted on the device: an answer being given in it is stopped and kept
    /// nowhere, the host's file goes, and the host does not show it again. Sent only to a host
    /// that says it can ([`CAN`]); to an older one, [`Up::Stop`] when its turn is in it.
    Forget { id: String },
    /// **Its voice has said what the host sent it** (the owner, 2026-12-24: "Keep the one that's
    /// still saying until finish. Then let the one device asking take the control."): of the
    /// [`Down::Say`] sent on this link, `says` -- all of them it was sent, said, or let go of: by a
    /// hush, a Stop, its voice turned off. Told as its voice falls quiet, so a count, not a
    /// word: one more sent meanwhile is still to be said. Sent only to a host that says it can
    /// ([`CAN`]), by a device that says so in its hello ([`DEVICE_CAN`]).
    Spoken { says: u64 },
    /// SpatiPal on this device has closed: nothing more is for it.
    Bye,
}

/// From the host to a device.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Down {
    /// The answer to [`Up::Hello`]: the host's name, whether it holds the session -- of several
    /// hosts one does, and a device asks that one -- and what it does that the first builds did
    /// not ([`CAN`]). **The list is the field's own default**: none from an older host, whose
    /// Welcome a device must still read -- without it, it would never learn that host holds the
    /// session, and would have no mind.
    Welcome {
        name: String,
        holder: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        can: Vec<String>,
    },
    /// Whether it holds the session, when that changes.
    Holder { holder: bool },
    /// The answer to [`Up::Route`] `tag`: the chat the request goes on in (`chat`, by its id:
    /// a topic, or the everyday chat), or a new topic of the title `new`; neither is the chat
    /// it would have gone on in. **And of an [`Ask`] with [`Ask::route`]** that belongs in
    /// another chat: the turn `tag` is dropped here, nothing of it told or kept, and the device
    /// takes the question out of the chat it put it in and asks it in this one.
    Routed { tag: u64, chat: Option<String>, new: Option<String> },
    /// Of the turn the device marked `tag`.
    Told { tag: u64, told: Told },
    /// An answer is being given that this device did not ask for, or asked before it went away:
    /// what there is of it so far. What follows of it comes as [`Down::Told`] with this `tag`.
    Answering { tag: u64, chat: String, text: String, thinking: String, did: Vec<String>, model: String, handed_over: bool },
    /// A chat as the host has it now: asked in from another device, or answered.
    Chat(Box<Chat>),
    /// Ask the room this (`spatiand_assist_v1`), and answer with [`Up::Room`].
    Room { id: u64, ask: String },
    /// A piece of a thing the host made while nobody was in the room (`crate::make`): the
    /// file `name` -- its kind is in its name -- from `offset`, of `total` bytes, in base64.
    /// Kept on this device as if made here; answered with [`Up::Made`], which brings the next.
    Made { name: String, offset: u64, total: u64, data: String },
    Say { text: String },
    Hush,
    Thinking { on: bool },
    Generating { on: bool },
    /// A reminder, to say and to show.
    Notice { line: String },
    /// What a change made in the settings did -- a note undone, a service changed or signed in
    /// to -- as a line for the window: shown, never said, and no reminder. Sent only to a device
    /// that says it reads it ([`DEVICE_CAN`]); an older one is sent a [`Down::Notice`], which it
    /// says aloud (said aloud and put on the room's card as a reminder, "Undone: wrote ..." was
    /// a reminder of nothing, the review of 2026-12-22).
    Reply { line: String },
    /// What waits for the buddy, all of it, oldest first: told to the device they are at, when they
    /// come to it and when it changes -- and nothing, to one that was told, when it has changed since
    /// and they are elsewhere (each device says the first of it). A question is answered by asking
    /// with [`Ask::answers`]; anything else by [`Up::Seen`].
    Waiting { items: Vec<crate::store::Waiting> },
    /// The buddy's services as this host has them: which answer, with how many tools, and
    /// which it is signed in to.
    Services { shown: Vec<crate::mcp::Shown> },
    /// The address to open in SpatiMesh to sign in to the service `name` ([`Up::SignIn`]).
    SignInAt { name: String, url: String },
    /// **The chat `id` was deleted on another device** ([`Up::Forget`]): it goes here too, as if it
    /// had been deleted here -- from the list, from the window if it is open, and nothing the host
    /// still sends of that conversation is taken. (An answer in it was ended first, as a request
    /// from another device ends one.) Sent only to a device that says it reads it ([`DEVICE_CAN`]):
    /// an older one fails on it, and is not told (the review of round 3B, 2026-12-23: a device that
    /// still showed the chat brought it back whole, asking in it).
    Forget { id: String },
    /// **Whether another device is saying something now** (one voice at a time, the owner,
    /// 2026-12-24): what the host sent it to say, as far as it has not said it has said it
    /// (`Up::Spoken`). Told when that changes, only to a device that says it reads it
    /// ([`DEVICE_CAN`]): what it would say of its own accord -- the "Yes?" to its name -- waits
    /// until it is told no one is.
    Elsewhere { saying: bool },
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a build before round 3 of the review of 2026-12-22 knew of the link, as it read it:
    /// the shapes of its messages, no more. (Its `Ask` passed over what it did not know, as this
    /// one's does.) Their fields are there to be read, not used.
    #[allow(dead_code)]
    mod older {
        use serde::Deserialize;

        #[derive(Deserialize, Debug)]
        pub enum Down {
            Welcome { name: String, holder: bool },
            Routed { tag: u64, chat: Option<String>, new: Option<String> },
            Notice { line: String },
        }

        #[derive(Deserialize, Debug, Default)]
        #[serde(default)]
        pub struct Ask {
            pub tag: u64,
            pub own: bool,
        }

        #[derive(Deserialize, Debug)]
        pub enum Up {
            Hello { name: String, glasses: bool },
            Ask(Box<Ask>),
            Stop,
            Here { glasses: bool },
        }
    }

    #[test]
    fn a_device_reads_an_older_hosts_welcome_and_asks_it_nothing_new() {
        // An older host's welcome has no list: read all the same -- else the device would never
        // learn that the host holds the session, and would have no mind -- and it can nothing new.
        let welcome: Down = serde_json::from_str(r#"{"Welcome":{"name":"alder","holder":true}}"#).unwrap();
        assert!(matches!(welcome, Down::Welcome { holder: true, ref can, .. } if can.is_empty()));
        // This host's says what it can, in a list an older device passes over.
        let ours = serde_json::to_string(&Down::Welcome { name: "birch".into(), holder: true, can: CAN.iter().map(|c| c.to_string()).collect() }).unwrap();
        assert!(ours.contains(r#""can":["route","forget","reply","spoken","notices"]"#), "{ours}");
        assert!(matches!(serde_json::from_str::<older::Down>(&ours).unwrap(), older::Down::Welcome { holder: true, .. }));
        // With none to say (the rig's older host, `SPATIPAL_TEST_CAN=`), no list at all: as an older
        // host's on the wire.
        let none = serde_json::to_string(&Down::Welcome { name: "alder".into(), holder: false, can: Vec::new() }).unwrap();
        assert_eq!(none, r#"{"Welcome":{"name":"alder","holder":false}}"#);
    }

    #[test]
    fn a_host_reads_an_older_devices_hello_and_ask_and_an_older_host_a_new_devices() {
        // An older device: no list in its hello, nothing to sort in its asking.
        match serde_json::from_str::<Up>(r#"{"Hello":{"name":"deck","glasses":true}}"#).unwrap() {
            Up::Hello { can, glasses: true, .. } => assert!(can.is_empty()),
            other => panic!("{other:?}"),
        }
        match serde_json::from_str::<Up>(r#"{"Ask":{"tag":3,"own":false}}"#).unwrap() {
            Up::Ask(ask) => assert!(!ask.route && ask.tag == 3),
            other => panic!("{other:?}"),
        }
        // A new device to an older host: its hello and its asking are read, what is new in them
        // passed over -- the request is answered where it was asked.
        let hello = serde_json::to_string(&Up::Hello { name: "mac".into(), glasses: false, can: DEVICE_CAN.iter().map(|c| c.to_string()).collect(), utc_offset: None }).unwrap();
        assert!(matches!(serde_json::from_str::<older::Up>(&hello).unwrap(), older::Up::Hello { glasses: false, .. }));
        let asked = serde_json::to_string(&Up::Ask(Box::new(Ask { tag: 4, route: true, ..Default::default() }))).unwrap();
        assert!(matches!(serde_json::from_str::<older::Up>(&asked).unwrap(), older::Up::Ask(ask) if ask.tag == 4));
        // What an older end cannot read is not sent to it: an older host fails on `Forget`, an
        // older device on `Reply` and on the host's `Forget` -- each is sent only to an end that
        // says it can.
        assert!(serde_json::from_str::<older::Up>(&serde_json::to_string(&Up::Forget { id: "c".into() }).unwrap()).is_err());
        assert!(serde_json::from_str::<older::Down>(&serde_json::to_string(&Down::Reply { line: "Undone".into() }).unwrap()).is_err());
        assert!(serde_json::from_str::<older::Down>(&serde_json::to_string(&Down::Forget { id: "c".into() }).unwrap()).is_err());
        assert!(DEVICE_CAN.contains(&"forget") && hello.contains(r#""can":["reply","hush","forget","spoken","elsewhere","notices"]"#), "{hello}");
        // Nor its voice's end: an older host fails on it, and is not told.
        assert!(serde_json::from_str::<older::Up>(&serde_json::to_string(&Up::Spoken { says: 3 }).unwrap()).is_err());
        // Nor another's voice, to an older device.
        assert!(serde_json::from_str::<older::Down>(&serde_json::to_string(&Down::Elsewhere { saying: true }).unwrap()).is_err());
        // The device's offset from UTC, in its hello, its asking and its word that the buddy is
        // there: an older host passes over it, and an older device says none -- the host's zone.
        let hello = serde_json::to_string(&Up::Hello { name: "phone".into(), glasses: true, can: Vec::new(), utc_offset: Some(540) }).unwrap();
        assert!(hello.contains(r#""utc_offset":540"#) && matches!(serde_json::from_str::<older::Up>(&hello).unwrap(), older::Up::Hello { glasses: true, .. }));
        let asked = serde_json::to_string(&Up::Ask(Box::new(Ask { tag: 5, utc_offset: Some(-300), ..Default::default() }))).unwrap();
        assert!(matches!(serde_json::from_str::<older::Up>(&asked).unwrap(), older::Up::Ask(ask) if ask.tag == 5));
        let here = serde_json::to_string(&Up::Here { glasses: false, utc_offset: Some(60) }).unwrap();
        assert!(matches!(serde_json::from_str::<older::Up>(&here).unwrap(), older::Up::Here { glasses: false }));
        assert!(matches!(serde_json::from_str::<Up>(r#"{"Here":{"glasses":true}}"#).unwrap(), Up::Here { glasses: true, utc_offset: None }));
        assert!(matches!(serde_json::from_str::<Up>(r#"{"Hello":{"name":"deck","glasses":true}}"#).unwrap(), Up::Hello { utc_offset: None, .. }));
        match serde_json::from_str::<Up>(r#"{"Ask":{"tag":3}}"#).unwrap() {
            Up::Ask(ask) => assert_eq!(ask.utc_offset, None),
            other => panic!("{other:?}"),
        }
        // (With none to say, none is written: an older device's words exactly.)
        assert!(!serde_json::to_string(&Up::Here { glasses: true, utc_offset: None }).unwrap().contains("utc_offset"));
        // The answer to a request moved elsewhere is the one an older device knows.
        let moved = serde_json::to_string(&Down::Routed { tag: 7, chat: None, new: Some("Garden plan".into()) }).unwrap();
        assert!(matches!(serde_json::from_str::<older::Down>(&moved).unwrap(), older::Down::Routed { tag: 7, new: Some(_), .. }));
    }
}
