//! What a device and a host say to each other about SpatiPal, when the mind is on the host.
//!
//! The host that holds the session ([`crate::service`]) has the conversation, the models and the
//! reminders; a device is its window, ears, voice and hands. So a device sends what was asked
//! ([`Up::Ask`]) and the room's answers ([`Up::Room`]); the host sends the answer as it is written
//! ([`Down::Told`]), what to say aloud, and what to ask the room.
//!
//! Each is one JSON object, carried however the two are linked (`spatiand_stream::side`). An end
//! passes over what it cannot read: a message added later is nothing to an older build.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use spatiand_ai::AiSettings;

use crate::brain::Told;
use crate::store::{Chat, Settings};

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
}

/// From a device to the host.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Up {
    /// The first thing said: who this is, and whether glasses are on it.
    Hello { name: String, glasses: bool },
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
    /// is the chat it would go on in. Answered with a [`Down::Routed`], always.
    Route { tag: u64, text: String, current: String, pal: String, ai: AiSettings },
    /// The buddy is at this device now: something was said or done here, with `glasses` on it or
    /// not, or they were put on here. One says less: where they were on by the last this device
    /// said and are not by this, they came off, and that is all that is said.
    Here { glasses: bool },
    /// SpatiPal on this device has closed: nothing more is for it.
    Bye,
}

/// From the host to a device.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Down {
    /// The answer to [`Up::Hello`]: the host's name, and whether it holds the session -- of
    /// several hosts one does, and a device asks that one.
    Welcome { name: String, holder: bool },
    /// Whether it holds the session, when that changes.
    Holder { holder: bool },
    /// The answer to [`Up::Route`] `tag`: the chat the request goes on in (`chat`, by its id:
    /// a topic, or the everyday chat), or a new topic of the title `new`; neither is the chat
    /// it would have gone on in.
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
    /// What waits for the buddy, all of it, oldest first: said when a device comes and when it
    /// changes. A question is answered by asking with [`Ask::answers`]; anything else by
    /// [`Up::Seen`].
    Waiting { items: Vec<crate::store::Waiting> },
    /// The buddy's services as this host has them: which answer, with how many tools, and
    /// which it is signed in to.
    Services { shown: Vec<crate::mcp::Shown> },
    /// The address to open in SpatiMesh to sign in to the service `name` ([`Up::SignIn`]).
    SignInAt { name: String, url: String },
}
