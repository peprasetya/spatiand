//! The wire between a Spatiand session and a remote application host.
//!
//! One crate, linked by both ends, so that a message can only be written once. It holds the
//! catalogue of what a host can run, the control conversation, and the framing that carries
//! encoded pictures and sound. It touches no GPU, no sound server and no network — which is
//! why all of it is tested on a laptop with none of those.
//!
//! ## What this is not
//!
//! It is not a remote desktop. A host serves **applications**, one window each, and the
//! session draws each of them where the buddy put it. There is no remote screen, no remote
//! cursor to chase, and nothing that assumes the two ends agree about what a display is.
//!
//! ## The shape of a session
//!
//! ```text
//! client                                host
//!   |-- Hello (what I can decode) ------->|
//!   |<------------- Welcome + Catalogue --|
//!   |-- Launch(app) --------------------->|      the host starts it, or adopts the
//!   |<----------------- WindowOpened -----|      one already running from last time
//!   |<====== pictures, sound =============|
//!   |-- input, viewport, bandwidth ------>|
//! ```
//!
//! A disconnection ends none of that on the host's side. The application keeps running, and a
//! later `Hello` from the same client is a reattach: the host answers with the windows it
//! still has, and every stream starts again with a keyframe.
//!
//! ## Two carriers, on purpose
//!
//! Control, keys and the clipboard are **ordered and reliable**; pictures, sound, pointer
//! motion and head poses are **not**. A retransmitted head pose is worse than a lost one,
//! because it is already wrong by the time it arrives. [`control`] is the first kind and
//! [`video`] the second; which transport provides them is the caller's business.

pub mod audio;
pub mod budget;
pub mod catalog;
pub mod clipboard;
pub mod control;
pub mod keys;
pub mod link;
pub mod links;
pub mod pairing;
pub mod side;
pub mod sizes;
pub mod transport;
pub mod unsent;
pub mod video;
pub mod way_back;

pub use catalog::{App, AppKind, AudioMode, Catalog, Detach, Eyes, Layer, PadProfile};
pub use control::{
    Bandwidth, ClientMessage, ConfigFile, ConfigSync, EventClock, Held, HostMessage, Input, MenuAsk, MenuRow, MenuSaid, Pad,
    Viewport, WindowId, WindowInfo, CONTROL_MAGIC,
};
pub use transport::{Fingerprint, Gate, Identity, Trust};
pub use video::{Codec, Packet, Reassembler};

/// The protocol version both ends must agree on.
///
/// There is no negotiation below this: a mismatch is refused with a message saying both
/// numbers, because "it connects and then nothing appears" is the worst way to learn that two
/// machines are running different builds. Within one version, new fields are added in ways
/// postcard tolerates — at the end of a struct, or as a new enum variant that older peers
/// report as unknown rather than treating as something else.
/// 2: catalogue entries carry the icon the owner chose, beside the rendered one.
/// 3: input carries the session's own time (`InputAt`), and keyboard focus is said as it moves
///    (`Focus`) rather than guessed from the first key. A host of 2 would ignore the first and
///    drop every key, click and scroll, so a session refuses a host of another version
///    rather than half-working.
pub const VERSION: u32 = 3;

/// Encode a message for the wire.
pub fn to_bytes<T: serde::Serialize>(value: &T) -> Result<Vec<u8>, postcard::Error> {
    postcard::to_allocvec(value)
}

/// **How many entries all the lists of one message have at the most**, the lists in lists with them: files of the settings,
/// applications, forms of a clipboard. In a message an entry can be a byte, an empty name, and in memory it is twenty to three
/// hundred of them: the largest message there may be ([`link::MAX_CONTROL`], for the sake of a paste) was read into a gigabyte
/// and a half. An honest list is of files that somebody has: at a hundred bytes each, so many of them are 26 MB.
/// (Bytes themselves, a paste, a picture or a file, are as many in memory as in the message, and are not counted.)
pub const MOST_LISTED: usize = 1 << 18;

thread_local! {
    /// How many more entries the message being read may have. What is read from anywhere else is not bounded.
    static MAY_LIST: std::cell::Cell<usize> = const { std::cell::Cell::new(usize::MAX) };
}

/// Decode a message from the wire. One that lists more than [`MOST_LISTED`] is none.
pub fn from_bytes<'a, T: serde::Deserialize<'a>>(bytes: &'a [u8]) -> Result<T, postcard::Error> {
    MAY_LIST.set(MOST_LISTED);
    let message = postcard::from_bytes(bytes);
    MAY_LIST.set(usize::MAX);
    message
}

/// A list in a message, read as any `Vec` is, and no further than [`MOST_LISTED`] allows.
pub(crate) fn listed<'de, D: serde::Deserializer<'de>, T: serde::Deserialize<'de>>(from: D) -> Result<Vec<T>, D::Error> {
    struct Listed<T>(std::marker::PhantomData<T>);
    impl<'de, T: serde::Deserialize<'de>> serde::de::Visitor<'de> for Listed<T> {
        type Value = Vec<T>;

        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a list")
        }

        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut entries: A) -> Result<Vec<T>, A::Error> {
            let mut list = Vec::new();
            while let Some(entry) = entries.next_element()? {
                let more = MAY_LIST.get().checked_sub(1).ok_or_else(|| serde::de::Error::custom("it lists too much"))?;
                MAY_LIST.set(more);
                list.push(entry);
            }
            Ok(list)
        }
    }
    from.deserialize_seq(Listed(std::marker::PhantomData))
}
