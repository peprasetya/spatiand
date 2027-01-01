//! The conversation: what the session asks for, and what the host says is happening.
//!
//! Everything here is reliable and ordered. It is small and infrequent — a window opening, a
//! title changing, a bandwidth ceiling being moved — and none of it is worth losing to save a
//! packet. Pictures and sound do not come this way; see [`crate::video`].
//!
//! ## Windows belong to the host
//!
//! The host invents [`WindowId`]s and the session never does. An application can open a window
//! nobody asked for, a splash screen can come and go before its game appears, and the session
//! has to cope either way — so "the host tells you what exists" is the only rule that does not
//! fall apart. The same list arrives again after a reconnection, which is what makes a
//! reattach indistinguishable from a first connection on this side.
//!
//! ## The session says what it can see
//!
//! [`ClientMessage::Visibility`] is the unusual one, and it is the whole reason a headset can
//! afford several remote windows at once. The session knows how big each window looks and
//! whether the buddy is facing it; the host knows nothing of the kind. Sent that, the host
//! can spend its budget on the window being looked at and let the one behind the buddy cost
//! nothing at all.

use serde::{Deserialize, Serialize};

/// What the session's control stream starts with, so the host can tell it from sound.
///
/// **One stream, in order, for everything the session says.** It used to be a stream per
/// message — which QUIC delivers reliably and, between streams, in whatever order it likes.
/// A key's press and its release are two messages, so under load the release could arrive
/// first and the key stayed down for ever, repeating; the same for a mouse button, which is
/// how a single click in a viewer became a drag that never ended. Order is not a detail here,
/// it is the whole meaning of a press and a release.
pub const CONTROL_MAGIC: [u8; 4] = *b"SPct";

use crate::catalog::{App, Eyes, Layer};
use crate::video::Codec;

/// A window on the host, named by the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct WindowId(pub u32);

/// What the session sends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ClientMessage {
    /// Always first. Carries what this end can decode, so the host never offers a codec that
    /// would arrive as a black rectangle.
    Hello {
        version: u32,
        /// In preference order, best first.
        #[serde(deserialize_with = "crate::listed")]
        codecs: Vec<Codec>,
        /// The largest picture this end's decoder will take, in pixels.
        max_size: (u32, u32),
        /// The display's own rate. The host paces applications to it rather than to a number
        /// it chose, so frames arrive just in time instead of just too late.
        refresh_mhz: u32,
        /// Empty on a first connection; the session's own name for itself when reattaching.
        session: String,
    },
    /// Start an application, or adopt the windows it already has.
    Launch { app: String },
    /// The buddy closed the window. The application is asked to close, not killed.
    Close { window: WindowId },
    /// The buddy resized the window, in the pixels it should now render.
    Configure {
        window: WindowId,
        width: u32,
        height: u32,
    },
    /// Keyboard focus moved. Exactly one window has it, or none.
    Focus { window: Option<WindowId> },
    /// How big each window looks from where the buddy is, and whether it is in view at all.
    ///
    /// Sent when it changes by enough to matter, not every frame.
    Visibility { #[serde(deserialize_with = "crate::listed")] windows: Vec<Seen> },
    /// Move the ceiling. Everything under it is the host's decision.
    Bandwidth(Bandwidth),
    /// Something was lost or a window is about to be looked at. Answered with a keyframe.
    WantKeyframe { window: WindowId },
    /// Something the buddy did to a window. See [`Input`].
    Input { window: WindowId, input: Input },
    /// The whole state of the gamepad, for whatever is being played there. See [`Pad`].
    Pad(Pad),
    /// The buddy's head, as an absolute view rather than a nudge.
    ///
    /// Sent unreliably in the real thing; it is here because it is part of the same
    /// conversation and has to be defined once. See [`Viewport`].
    Viewport(Viewport),
    /// The session's clipboard changed. See [`Clipboard`].
    Clipboard(Clipboard),
    /// Goodbye. Applications keep running; only the viewer goes away.
    Detach,
    /// Kill an application outright — every process it started — when asking it to close has
    /// not worked. Named by catalogue id, because that is what owns the processes; a window
    /// is only one of the things an application has open.
    ForceQuit { app: String },
    /// [`ClientMessage::Input`], with the session's own time for it, in milliseconds.
    ///
    /// The host used to stamp each event with the moment it arrived, so the link's jitter was
    /// written into every interval between two events. Two clicks made 80 ms apart could
    /// arrive half a second apart, and a double click -- the way a word is selected in a
    /// terminal, before it can be copied -- became two single ones. The host keeps these
    /// intervals exactly; see [`EventClock`].
    InputAt {
        window: WindowId,
        input: Input,
        time_ms: u32,
    },
    /// Whether the buddy has glasses on, and so whether an application that can be either a
    /// world or a window should be the world.
    ///
    /// A session with a head -- the Deck, the Beam Pro, a Mac with glasses plugged in -- is
    /// `on`, which is also what a host assumes until it is told otherwise. A Mac with nothing
    /// plugged in says `off`, and a VR application is then asked to draw an ordinary flat view
    /// it can be pointed at with a mouse. Said again when it changes: unplugging is the same
    /// message as never having plugged in.
    ///
    /// Last in this enum, and must stay so: a host built before it reads an unknown variant
    /// rather than mistaking it for something else. See `crate::VERSION`.
    Glasses { on: bool },
    /// Show a window the host offered ([`HostMessage::Offered`]). Answered with `Opened` and
    /// its pictures, as for any other.
    Show { window: WindowId },
    /// Spatiand's applications' settings, kept the same on every paired machine. See
    /// [`ConfigSync`]. Placed so that a host that predates it reads every other message as
    /// before, and this one as something it does not know and passes over.
    ConfigSync(ConfigSync),
    /// Pairing, first: this device's SPAKE2 message, made from the code the person typed and
    /// both certificates' fingerprints. Said instead of `Hello` by a device that is not paired
    /// yet; see `crate::pairing`. A host that predates it passes it over, and a device that
    /// hears `Welcome` without a `PairReply` first knows it is talking to one.
    PairStart { spake: Vec<u8> },
    /// Pairing, last: this device's key confirmation, said only once the host's has checked
    /// out. The host writes nothing down before it has checked this.
    ///
    /// These two last in this enum, and must stay so: see `crate::VERSION`.
    PairConfirm { confirm: Vec<u8> },
    /// The buddy is using a window's application menus, which the host has offered
    /// ([`MenuSaid::Offered`]). See [`MenuAsk`].
    ///
    /// After the pairing pair, so a host that predates it reads every other message as before
    /// and this one as something it does not know; it is only said to a host that offered.
    Menu(MenuAsk),
    /// The buddy pressed the card a notification of this host's is shown on
    /// ([`HostMessage::Notice`]): the host does what pressing it there does -- on a Mac the
    /// banner is pressed, which opens the application it came from, whose windows are then
    /// shown to the session; on Linux the notification's default action is taken.
    ///
    /// Last, and must stay so: a host built before it passes it over.
    NoticePress {},
    /// Whether this session opens links: `opens` when SpatiMesh is on this device. Said once,
    /// after `Hello`, to every host. A host that has heard `opens` sends this session the links
    /// its applications ask to open ([`HostMessage::OpenLink`]) instead of opening them in its
    /// own browser, where nobody is looking; a session that never says it -- one built before it
    /// -- is sent none.
    ///
    /// The owner, 2026-12-22: "when an app offer to open a link, instead using default browser on
    /// the host, send the link to the running spatiand and open in spatimesh on device".
    ///
    /// `says_had`: it also says of each link that it has it, when it does
    /// ([`ClientMessage::LinkHad`]), so that a link sent into a connection that had already died is
    /// known not to have arrived. At the end, and absent from an older session: such a one says
    /// nothing of the links it has, and a host does not wait to hear it.
    ///
    /// After `NoticePress`: a host built before it passes it over.
    Links {
        opens: bool,
        #[serde(default, deserialize_with = "absent_at_end")]
        says_had: bool,
    },
    /// **Open that link on the host instead** ([`HostMessage::OpenLink`]'s `id`): in the host's
    /// own browser, as it would have opened before links came to the device. Said when the buddy
    /// presses the row for it in the menu of the application's window (a sign-in that cannot end
    /// on the device), and by the session itself when it cannot open the link, or cannot give it
    /// its way back (a port of it in use here). The host opens it as the application that asked
    /// would have, and its ways back close.
    ///
    /// After `Links`: a host built before it passes it over.
    LinkHere { id: u32 },
    /// **This session has that link** ([`HostMessage::OpenLink`]'s `id`): said when it has been
    /// handed to SpatiMesh, by a session that says so of every one ([`ClientMessage::Links`]'s
    /// `says_had`). One it cannot open is answered with `LinkHere` instead, and `LinkHere` may
    /// still follow this, when the buddy asks for it. While one waits at a device with no display
    /// to show it on, however long, nothing is said of it. Of a link it has heard neither, a host
    /// knows when the session ends that it was not opened there -- it waited still, or it never
    /// arrived: a device that went to sleep, or out of reach, is only known to be gone a quarter of
    /// a minute later -- and opens it itself; the session lets go of those that wait.
    ///
    /// After `LinkHere`: a host built before it passes it over.
    LinkHad { id: u32 },
    /// **These of the host's windows are put away in the room and shown nowhere**: hidden from the
    /// list of windows, behind a page's WebXR session, inside a place whose holder is away. The
    /// whole set, never a difference: said whenever it differs from what was last said on this
    /// connection, which begins with none away -- so a set that is not empty is said once as the
    /// session attaches -- and taken away with the session when it detaches.
    ///
    /// The host composes, encodes and sends nothing of a window in it, and tells its application
    /// xdg-shell's `suspended`; its sound goes on. The moment a window leaves it, `suspended` is
    /// taken back and a key frame of it is sent at once. Only said to a host that says it reads it
    /// ([`HostMessage::Welcome`]'s `reads_away`); one that never hears it is as it was before.
    ///
    /// After `LinkHad`: a host built before it passes it over.
    Away { #[serde(deserialize_with = "crate::listed")] windows: Vec<WindowId> },
    /// **What this session does with what a host says, that one built before this did not**: said once, after `Hello`, to
    /// every host.
    ///
    /// `beside`: it shows what hangs past a window's edge ([`HostMessage::Part`]). A host that draws an application's menus
    /// into its window's own picture then lets one that the window is too small for hang past the edge, and makes the
    /// picture as much larger. For any other session the menu is kept inside the window, and cut off there.
    ///
    /// `shapes`: it has a pointer of its own for where an application shows no more than an arrow, or none, and is told that
    /// with a picture of no width and no height ([`HostMessage::Cursor`]). Any other session is sent the arrow as the picture
    /// that it is, and a clear one for none.
    ///
    /// Last, and must stay so: a host built before it passes it over.
    Reads { beside: bool, shapes: bool },
}

/// What the host sends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum HostMessage {
    /// The answer to `Hello`. A refusal carries both version numbers rather than a silence.
    Welcome {
        version: u32,
        host: String,
        /// True when this host already had windows for this session and is handing them back.
        reattached: bool,
        /// It reads [`ClientMessage::Away`]: only a host that says so is told which of its windows
        /// are away. At the end, and absent from an older host's, which is told nothing of it.
        #[serde(default, deserialize_with = "absent_at_end")]
        reads_away: bool,
    },
    Refused { version: u32, reason: String },
    /// Everything this host can run. Sent after `Welcome`, and again whenever it changes —
    /// which is what makes the configurator's edits appear in the launcher without a restart.
    Catalog { #[serde(deserialize_with = "crate::listed")] apps: Vec<App> },
    Opened(WindowInfo),
    Closed { window: WindowId },
    Retitled { window: WindowId, title: String },
    /// How this window's pictures are encoded from now on. Always before the first packet, and
    /// again whenever the size or the codec changes.
    Stream {
        window: WindowId,
        codec: Codec,
        width: u32,
        height: u32,
        eyes: Eyes,
    },
    /// What the pointer should look like over this host's windows, as premultiplied BGRA: as the application it is over has
    /// it, with what is being dragged. Said whenever it is another. Of no width and no height it is the session's own, which
    /// only a session is told that says it reads that ([`ClientMessage::Reads`]'s `shapes`).
    ///
    /// (No host said this before 2027, and a room from before passes it over.)
    Cursor {
        width: u32,
        height: u32,
        hotspot: (u32, u32),
        pixels: Vec<u8>,
    },
    /// The host's clipboard changed.
    Clipboard(Clipboard),
    /// Whether anything here is listening for a microphone.
    ///
    /// True when an application the host started has opened a capture stream, and false when
    /// the last of them closes it. The session sends the buddy's microphone only while it is
    /// true: a microphone in someone's room should not be open because a program on another
    /// machine happens to be running. See the host's `route` and `microphone`.
    Microphone { wanted: bool },
    /// The application has ended, the last of its programs, by itself or not: what a session kept for it is over, such as
    /// that its sound was muted as its window closed. It may be started again. (`status`: how, where that is known. No
    /// host said any of this before 2027, and a session from before passes it over.)
    Exited { app: String, status: Option<i32> },
    /// A game asked the pad to rumble. Two motor strengths, as a force-feedback effect gives
    /// them; the headset end decides what its own hardware does with them.
    Rumble { strong: u16, weak: u16 },
    /// What a window has become in the room, whenever that changes.
    ///
    /// Not a property of the catalogue entry, because the application decides it, and at a
    /// moment of its own choosing: a viewer that logs in on an ordinary window and only then
    /// becomes the world. Its eye layout travels separately, in [`HostMessage::Stream`] — an
    /// application that starts drawing two eyes changes the shape of its picture at the same
    /// moment, so the stream is re-announced then anyway.
    ///
    Layer { window: WindowId, layer: Layer },
    /// Whether a window's application draws the pointer over it itself, whenever that changes.
    ///
    /// A world knows how far away each of its pixels is and the session does not, so a viewer
    /// that is the room draws its own cursor at the right depth and asks for the session's to
    /// be left off. Carried to `spatiand_xr_surface_v1.set_cursor_drawn` on the session's side.
    ///
    /// Last in this enum, and must stay so: a session built before it reports it as unknown
    /// rather than mistaking it for something else. See `crate::VERSION`.
    CursorDrawn { window: WindowId, drawn: bool },
    /// A notification on the host -- a message arrived, a download finished -- for the buddy,
    /// who cannot see that computer's screen: who it is from on the first line and what it says
    /// after. Empty takes the last one away. Shown in the corner of the view, not in the room.
    ///
    /// After `CursorDrawn`, and for the same reason must stay behind everything before it.
    Notice { text: String },
    /// A window that is open on the host and not being shown: listed in the session, put away,
    /// until the buddy asks for it ([`ClientMessage::Show`]). For a host whose windows are its
    /// own desktop's -- a Mac -- where what is open was opened by whoever sits at it, not by
    /// this session. `Closed` takes it off the list; `Opened` with the same number means it is
    /// now being shown.
    Offered { window: WindowId, title: String },
    /// The same, for a whole screen of the host's rather than a window on it: offered, shown
    /// when asked for with `Show`, and from then on a window like any other -- whose picture
    /// is everything on that screen, and whose pointer is the host's own.
    OfferedScreen { window: WindowId, title: String },
    /// The answer to a session's [`ClientMessage::ConfigSync`], and what changed here since.
    /// Only ever said to a session that has said one first, so that a session that predates
    /// it is never sent a message it cannot read.
    ConfigSync(ConfigSync),
    /// How many of a window's picture's pixels make one of the host's points: 2 for a Mac's
    /// window on a Retina screen. The session sizes the window in the room by its points, as it
    /// does its own (`window::METRES_PER_POINT`), so a window is as big as it is to its
    /// application wherever it runs. Said after `Stream`; one not said is 1.
    ///
    /// Placed so that a session built before it reports it as unknown.
    Density { window: WindowId, pixels_per_point: f64 },
    /// The host's answer to [`ClientMessage::PairStart`]: its SPAKE2 message and its key
    /// confirmation. The only thing besides `Refused` a device that is not paired is ever
    /// told. See `crate::pairing`.
    ///
    /// Last, and must stay so: a session built before it reports it as unknown.
    PairReply { spake: Vec<u8>, confirm: Vec<u8> },
    /// A window's application menus: offered, and a level of them at a time once opened. See
    /// [`MenuSaid`]. After `PairReply`, so a session built before it reports it as unknown.
    Menu(MenuSaid),
    /// Whether something at the host is in the way of its windows, and what. See [`Held`].
    /// Said when it changes, and to a session that attaches while it is so.
    ///
    /// Last, and must stay so: a session built before it reports it as unknown (and is still
    /// told in words, by a `Notice`).
    Held(Held),
    /// **Which part of a window's pictures is the window**, from the picture captured at
    /// `from` (the time its packets carry) until the next of these. For a host whose picture
    /// of a window is at times of more than the window: a Mac's, where a menu dropped from a
    /// toolbar, a list hung under a field or a card shown for what the pointer is over is a
    /// window of its own that may hang past the edge, and the capture is then of the window
    /// and that together (it has to be, for what hangs there to be seen and pressed at all).
    /// Taken as one, the window in the room changed size and place each time something came
    /// and went (the owner, 2026-12-15: "it's give a pop-up view on mouse hovering on some
    /// topic, and the windows become [weird]"). Told this, the session keeps the window what
    /// it is -- `inside` -- and shows `beside` past its edge, where it is on the host.
    ///
    /// `source` is the part of the picture that is picture, in its pixels (x, y, width,
    /// height): all of it, but for the moment a capture is being made to fit. `across` is the
    /// size that part is shown at, in the window's own pixels (`Density` is of these): the
    /// source's, unless the capture squeezed what it shows into a picture too small for it.
    /// `inside` is the window within `across`, and `beside` each thing that hangs by it
    /// (it may reach into the window). Where the pointer is goes back as before, in the
    /// picture's pixels. A window nothing is said of is its whole picture, as is one whose
    /// `inside` is all of `across`.
    ///
    /// Said before the `Stream` it goes with when the picture's size changes too, so that
    /// the first picture of the new size is already known for what it is.
    ///
    /// A Linux host says it only to a session that says it shows what hangs there ([`ClientMessage::Reads`]'s `beside`).
    ///
    /// After `Held`: a session built before it reports it as unknown, and shows
    /// the whole picture as the window, as before.
    Part {
        window: WindowId,
        from: u64,
        source: (u32, u32, u32, u32),
        across: (u32, u32),
        inside: (i32, i32, i32, i32),
        #[serde(deserialize_with = "crate::listed")]
        beside: Vec<(i32, i32, i32, i32)>,
    },
    /// **A link an application here asked to open**, for the session to open in SpatiMesh on
    /// the device. Only ever said to a session that has said [`ClientMessage::Links`] with
    /// `opens`, so one built before it is never sent a message it would pass over without a
    /// word -- its links open here as before. Only a link that [may cross](link_may_cross), and
    /// the session asks that again before it opens one: never a file, never another scheme.
    ///
    /// A link carries what signs somebody in as often as not: neither end writes one whole into
    /// its log, only its scheme and host.
    ///
    /// Answered with [`ClientMessage::LinkHad`] once it has been opened there, or with
    /// [`ClientMessage::LinkHere`], by a session that says so ([`ClientMessage::Links`]'s
    /// `says_had`).
    ///
    /// After `Part`: a session built before it reports it as unknown.
    OpenLink {
        /// The link's number for the rest of the session: what [`ClientMessage::LinkHere`] names
        /// it by.
        id: u32,
        /// The catalogue id of the application that asked (`App::id`): whose windows' menu has
        /// the row that opens it on the host instead.
        app: String,
        url: String,
        /// The host's loopback ports the link's sign-in comes back to (a parameter of it is
        /// `http://localhost:PORT/...`): for ten minutes the session listens on its own loopback
        /// at each and carries every connection to the host ([`crate::way_back`]). Empty for an
        /// ordinary link.
        #[serde(deserialize_with = "crate::listed")]
        back: Vec<u16>,
    },
    /// **This host is being stopped**: the last thing it says, after all it sent before, and it waits
    /// for the session to hang up, by which it knows that it was heard (a second at most). It opens
    /// nothing from here on, and what it started ends with it: so the links it sent that still wait
    /// at the session ([`ClientMessage::LinkHad`]) are the session's own now, where at any other end
    /// of a session they are the host's.
    ///
    /// After `OpenLink`, and last: a session built before it passes it over, and is hung up on.
    Stopping,
}

/// The longest link that crosses from a host to a session: the most SpatiMesh is given of one
/// (the room's `own::link_entry`).
pub const LINK_LONGEST: usize = 2048;

/// Whether a link may go from a host to the session to be opened there
/// ([`HostMessage::OpenLink`]): an address of the web -- `http://` or `https://` with something
/// after it -- of at most [`LINK_LONGEST`] bytes, with nothing in it that a command line could
/// take for more than one argument (no white space or control character, no quote of either
/// kind, no backslash or backtick).
///
/// One rule for both ends: the host asks it before it sends a link, and the session again
/// before it opens one, so that a host can never have a file of the device's opened, nor a
/// program's own scheme. It is what SpatiMesh takes of the web from anybody (the room's
/// `own::link_entry`), and a test there holds the two together.
pub fn link_may_cross(url: &str) -> bool {
    let web = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .is_some_and(|rest| !rest.is_empty());
    web && url.len() <= LINK_LONGEST
        && !url.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '"' | '\\' | '\'' | '`'))
}

/// The scheme of an address, or `None` for what has none (RFC 3986: a letter, then letters, digits,
/// `+`, `-` and `.`, and a colon).
pub fn scheme(url: &str) -> Option<&str> {
    let (scheme, _) = url.split_once(':')?;
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.');
    (scheme.starts_with(|c: char| c.is_ascii_alphabetic()) && scheme.chars().all(allowed)).then_some(scheme)
}

/// A link as it may be written in a log: the scheme and the host of one of the web, never the rest,
/// which is where a sign-in's code is. **Of any other the scheme alone**: what follows `myapp://` is
/// that program's own and no host, and may be the code itself.
pub fn link_for_log(url: &str) -> String {
    let Some(scheme) = scheme(url) else {
        return "an address with no scheme".into();
    };
    let web = scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https");
    let Some(rest) = url[scheme.len() + 1..].strip_prefix("//").filter(|_| web) else {
        return format!("a {}: address", scheme.chars().take(16).collect::<String>());
    };
    let authority = rest.split(['/', '?', '#', '\\']).next().unwrap_or_default();
    // Who signs in is not the host: a name and password before the `@` are left out.
    let host = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    // Letters of any script, and nothing that a terminal could take for more than a letter.
    let host: String = host.chars().take(80).filter(|c| c.is_alphanumeric() || c.is_ascii_graphic()).collect();
    format!("{scheme}://{host}")
}

/// What is in the way of a host's windows being shown.
///
/// **The session has to know it as a state, not as a sentence that passes.** A Mac that is
/// locked shows nothing of its windows to anything (macOS's own rule, not to be got round), and
/// said so in a [`HostMessage::Notice`]: nine seconds in a corner, and then nothing -- not that
/// it was still waiting, and not that the wait was over. Whoever unlocked it, with a finger on
/// its sensor in another room, came back to a launcher that looked as it had before and
/// had to open it again to find out (the owner, 2026-11-17: "when touch id validate, no
/// konfirmation, app list not expanded, have to recall the app menu"). So the room is told when
/// it begins and when it ends: it says what is waited for and on which machine for as long as
/// it is, says that it is over when it is, and shows what the host then offers where the buddy
/// was already looking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Held {
    /// Nothing is in the way, or no longer.
    No,
    /// The host is locked. `unlock` is how it is unlocked there, in words that finish "unlock
    /// it with ...": "Touch ID or its password" on a Mac with a sensor, "its password" on one
    /// without.
    Locked { unlock: String },
}

/// What the buddy does with a window's application menus.
///
/// **A Mac application's menus are not in its window**: they are on the Mac's menu bar, at the
/// top of the Mac's screen, which no window shows -- not in the Mac's own room, and not on a Deck
/// or a Beam Pro the window is streamed to. So the host reads them (on a Mac through
/// Accessibility) and says them a level at a time ([`MenuSaid::Level`]), the room shows them as
/// one of its own lists -- the same list on every platform -- and what is chosen there is
/// pressed in the real menu on the host. Nothing drops down on the host's screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MenuAsk {
    /// The menu button on this window's title bar was pressed: say its application's menus,
    /// from the top (the menu bar's own items).
    Open { window: WindowId },
    /// Row `row` of the level last said was chosen: say the level it opens, or press it and say
    /// [`MenuSaid::Done`]. `level` is the number of the level it was chosen in
    /// ([`MenuSaid::Level`]'s), for the host to pass over a choice made in a level it has since
    /// left (a second press before the next level arrived). At the end, and absent from an
    /// older session: then the choice is taken as before.
    Choose {
        row: u32,
        #[serde(default, deserialize_with = "absent_at_end")]
        level: Option<u32>,
    },
    /// Up a level: say that one, or `Done` if this was the top.
    Back,
}

/// A field added at the end of a message, read as its default -- no number, `false` -- from an
/// older peer's, which ends before it: postcard, which is not self-describing, says so as an error
/// (`#[serde(default)]` alone is only for formats that can say a field is missing, as JSON can).
fn absent_at_end<'de, D: serde::Deserializer<'de>, T: Deserialize<'de> + Default>(d: D) -> Result<T, D::Error> {
    Ok(T::deserialize(d).unwrap_or_default())
}

/// What the host says of a window's application menus.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MenuSaid {
    /// This window's application has menus the session can open ([`MenuAsk::Open`]): its title
    /// bar gets a menu button. Said after the window's `Opened`.
    Offered { window: WindowId },
    /// The level of the menu that is open: what it is called, and its rows; and its number,
    /// new for each level said, to be given back with what is chosen in it. At the end, and
    /// absent from an older host.
    Level {
        title: String,
        #[serde(deserialize_with = "crate::listed")]
        rows: Vec<MenuRow>,
        #[serde(default, deserialize_with = "absent_at_end")]
        level: Option<u32>,
    },
    /// The menu is done with: something was chosen and pressed, it was backed out of, or the
    /// application would not say.
    Done,
}

/// One row of a menu: its words as shown -- a tick, an arrow for a row that opens more and the
/// keys that do the same are already in them -- and what is said under them ("Opens more",
/// "Not available now").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MenuRow {
    pub label: String,
    pub detail: String,
}

/// A window the host has.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowInfo {
    pub window: WindowId,
    /// Which catalogue entry it belongs to. The session builds the layout's app id from this,
    /// so every window of one application shares its controller layout.
    pub app: String,
    pub title: String,
    pub width: u32,
    pub height: u32,
    /// Set for a menu or a tooltip: the window it hangs off, and where on it.
    #[serde(default)]
    pub parent: Option<(WindowId, i32, i32)>,
}

/// Something done to a remote window.
///
/// Deliberately thin, and in the units the other end already thinks in: surface coordinates
/// for the pointer, evdev codes for keys and buttons. A host is a compositor, so it delivers
/// these to *that window* rather than typing them at whatever happens to be focused — which is
/// the thing a screen-capture streamer cannot do.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Input {
    /// Where the pointer is, in the window's own pixels.
    Motion { x: f64, y: f64 },
    /// The pointer left this window; nothing is under it any more.
    Leave,
    /// An evdev button code (`BTN_LEFT` is 0x110).
    Button { button: u32, pressed: bool },
    /// A scroll, in the same units a wheel notch produces.
    Scroll { horizontal: f64, vertical: f64 },
    /// An evdev key code — what a keyboard reports, before any layout is applied.
    ///
    /// The layout stays on the host, which is the only end that knows what the application
    /// expects. Sending characters instead would break every game that reads scancodes.
    Key { code: u32, pressed: bool },
    /// A scroll by a finger on a pad, in pixels: to be scrolled exactly this far, as a
    /// touchpad does, not turned into wheel notches. (At the end so a host older than this
    /// skips it rather than misreading what follows.)
    FingerScroll { horizontal: f64, vertical: f64 },
    /// The finger has left the pad: the scroll carries on by its own momentum, as a touchpad's.
    ScrollStop,
    /// A character typed that no key of the session's keyboard stands for: an emoji from its
    /// on-screen keyboard, one character of it at a time. The one thing sent as what is typed
    /// and not as a key, because there is no key; the host types it as its own system can. (At
    /// the end, as above: a host older than this skips it.)
    Text { character: char },
}

/// A session's event times, turned into this machine's with the gaps between them kept.
///
/// Each event is placed at its session time plus the smallest delay any event has shown so far
/// -- the delay of the link at its best. So two events keep the interval they were made with,
/// however unevenly they arrived; none is placed later than it arrived; and none goes back in
/// time. A jump of more than [`EventClock::REBASE_MS`] either way is a different clock -- a
/// session that restarted -- and starts afresh.
#[derive(Debug, Default, Clone)]
pub struct EventClock {
    offset: Option<u32>,
    last: Option<u32>,
}

impl EventClock {
    pub const REBASE_MS: i32 = 5_000;

    /// This machine's time for an event the session made at `sent`, which arrived at `now`.
    /// Both in milliseconds, and both allowed to wrap.
    pub fn place(&mut self, sent: u32, now: u32) -> u32 {
        let seen = now.wrapping_sub(sent);
        let offset = match self.offset {
            // A smaller delay than any before: the link at a better moment.
            Some(best) if (seen.wrapping_sub(best) as i32) < 0 => {
                if (best.wrapping_sub(seen) as i32) > Self::REBASE_MS {
                    self.last = None;
                }
                seen
            }
            Some(best) if (seen.wrapping_sub(best) as i32) > Self::REBASE_MS => {
                self.last = None;
                seen
            }
            Some(best) => best,
            None => seen,
        };
        self.offset = Some(offset);
        let mut placed = sent.wrapping_add(offset);
        if let Some(last) = self.last {
            if (placed.wrapping_sub(last) as i32) < 0 {
                placed = last;
            }
        }
        self.last = Some(placed);
        placed
    }
}

/// The gamepad, whole, as a snapshot rather than as changes.
///
/// A snapshot because that is what a pad *is*: a game reads a state, not a history, and a
/// state that arrives late is still the truth while a missed change is a stick left pushed
/// over for ever. It is sent whenever it differs from the last one sent, and once more, at
/// rest, when the buddy stops playing — so nothing is ever left held down.
///
/// The shape is `spatiand_pad::Report`'s, which is the device the host creates: an Xbox pad's
/// buttons and axes, plus four spare axes a head can be put on. This crate deliberately does
/// not depend on that one — the wire is the wire — so the two are converted at each end.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Pad {
    /// Bit `i` is `spatiand_pad::BUTTON_CODES[i]`.
    pub buttons: u16,
    /// Bits 0..3: up, down, left, right.
    pub dpad: u8,
    /// Sticks, -1..1, +y up.
    pub left: (f32, f32),
    pub right: (f32, f32),
    /// Triggers, 0..1.
    pub triggers: (f32, f32),
    /// The four spare axes, -1..1.
    pub extra: [f32; 4],
}

impl Pad {
    pub const UP: u8 = 1;
    pub const DOWN: u8 = 2;
    pub const LEFT: u8 = 4;
    pub const RIGHT: u8 = 8;

    /// Nothing held and every stick centred.
    pub fn at_rest(&self) -> bool {
        *self == Pad::default()
    }
}

/// One window, as the buddy sees it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Seen {
    pub window: WindowId,
    /// How wide it looks, in milliradians. A window across the room is worth fewer bits than
    /// the same window at arm's length.
    pub angular_width_mrad: u32,
    /// Whether any of it is in the view at all.
    pub in_view: bool,
    /// Whether it is the one being used.
    pub focused: bool,
}

/// The ceiling the buddy sets. Everything below it is decided by the host, frame by frame.
///
/// There is no target bitrate here, and that is the point: a window whose pixels have not
/// changed should cost nothing, and a still one should cost almost nothing, without anybody
/// choosing a number for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bandwidth {
    /// The most this host may use, across every window, in kbit/s.
    pub max_kbit: u32,
    /// The most any one window may be encoded at.
    pub max_fps: u8,
    /// What a window that has stopped changing drops to. Zero means "send nothing at all",
    /// which is the honest answer for a window that is genuinely still.
    pub idle_fps: u8,
    /// How long a window must be unchanged to count as still.
    pub idle_after_ms: u32,
}

impl Default for Bandwidth {
    /// What a session starts with before anyone has an opinion: enough for a game on a good
    /// wireless link, and nothing for a window that is not moving.
    fn default() -> Self {
        Bandwidth {
            max_kbit: 40_000,
            max_fps: 72,
            idle_fps: 0,
            idle_after_ms: 250,
        }
    }
}

/// Where the buddy is looking, as an absolute view.
///
/// Sent as a whole view rather than as movement, because movement cannot be resynchronised: a
/// lost or late nudge leaves the two ends disagreeing about where the head is, for ever. An
/// absolute view corrects itself on the next packet, which is why it is worth sending the
/// bigger message.
///
/// The frame is `spatiand_xr_v1`'s, which is OpenXR's: +X right, +Y up, −Z forward,
/// right-handed, metres, quaternions in (x, y, z, w).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Viewport {
    /// Counts up. Each picture says which viewport it was drawn for, so the session can tell
    /// how stale what it is looking at really is — and correct the difference.
    pub seq: u32,
    /// The session's clock, in microseconds.
    pub time_us: u64,
    pub orientation: [f32; 4],
    pub position: [f32; 3],
    /// Where each eye is, index 0 the left, in the same frame as `position`.
    ///
    /// Sent rather than worked out at the other end, because an eye is not simply half an IPD
    /// either side of the head: the session puts the eyes on the end of a neck lever, so they
    /// move as the head turns. A host that rebuilt them from the head would draw from somewhere
    /// slightly different from where the session draws the room, and the two would disagree by
    /// a few millimetres that nobody could explain. Both eyes share the head's orientation.
    pub eye_position: [[f32; 3]; 2],
    /// Per eye: angleLeft, angleRight, angleUp, angleDown, in radians, signed — `XrFovf`
    /// exactly, the same four numbers the pose channel carries, so a host can copy them across
    /// without converting.
    pub fov: [[f32; 4]; 2],
    /// What the host should render, in pixels, including the overscan the session wants for
    /// correcting rotation.
    pub render_size: (u32, u32),
}

/// A clipboard that changed, on either side.
///
/// Spatiand holds the clipboard for the whole session, so this travels both ways and means the
/// same thing in both directions. Small text is carried; anything large is announced and
/// fetched only if somebody actually pastes, because a copied image should not cost the same
/// as a second of video.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Clipboard {
    /// What is on the clipboard now, with the text included when it is small enough to be
    /// worth sending unasked.
    Offer {
        #[serde(deserialize_with = "crate::listed")]
        mime_types: Vec<String>,
        /// `text/plain;charset=utf-8`, when it is under the eager limit.
        text: Option<String>,
        /// How big the largest form is, so the other end can decide whether to ask.
        bytes: u32,
    },
    /// Somebody pasted and the data was not sent with the offer.
    ///
    /// `pieces`: it may be answered in [`Clipboard::Piece`]s, which say this number, the asker's own for this
    /// question. At the end, and absent from an older end's, which is answered with `Data`. An older end passes it
    /// over, and answers with `Data` too.
    Want {
        mime_type: String,
        #[serde(default, deserialize_with = "absent_at_end")]
        pieces: Option<u32>,
    },
    /// The answer to `Want`, whole.
    Data { mime_type: String, bytes: Vec<u8> },
    /// The answer to the `Want` that said `pieces`, or what comes next of it; and whether there is `more`. **What is
    /// pasted is handed on as it comes**: a picture of 15 MB takes a link a second or more, and there are applications
    /// that give a paste up that says nothing for a second (Qt's, by Wayland). After `Data`, for the ends before it.
    Piece { pieces: u32, bytes: Vec<u8>, more: bool },
}

/// Spatiand's applications' settings (`~/.config/spatiand/apps`), kept the same on every
/// machine that is paired: servers signed in to, remotes, where films were left.
///
/// Symmetrical: either side says what it has, asks for what is newer at the other, and sends
/// what is newer at itself. The newest version of a file wins; a deletion is a version too.
/// `crates/spatiand-sync` is the logic, shared by every end.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConfigSync {
    /// Every file this end has, and every file it has deleted.
    ///
    /// `reads_changes`: this end reads [`ConfigSync::Changes`], and is to be told what changes
    /// after this as that. At the end, and absent from an older end's, which reads none: it is
    /// told every change by a whole manifest, as before. An older end passes it over.
    Manifest {
        #[serde(deserialize_with = "crate::listed")]
        files: Vec<ConfigFile>,
        #[serde(default, deserialize_with = "absent_at_end")]
        reads_changes: bool,
    },
    /// Send these.
    Want { #[serde(deserialize_with = "crate::listed")] paths: Vec<String> },
    /// One file, or its deletion when there are no bytes.
    File { path: String, modified_ms: u64, bytes: Option<Vec<u8>> },
    /// A piece of a file too large to be one message, from `offset`, of the version said by
    /// `modified_ms` and `hash`; the file is whole when its pieces reach `total` bytes. After
    /// `File`, so that an end that predates it reads every message it knew as before and passes
    /// this one over.
    Part { path: String, modified_ms: u64, hash: u64, total: u64, offset: u64, bytes: Vec<u8> },
    /// The next piece of that version of a file, from `offset`: asked for by the end taking it,
    /// one piece at a time, so that a large file never stands long in front of what else is said.
    More { path: String, modified_ms: u64, hash: u64, offset: u64 },
    /// **What changed** since this end last said its files on this link: those of its files,
    /// and deletions, that differ from what it said then -- taken as those entries of a manifest
    /// are, and nothing read into what is not in it. A manifest carries every deletion this end
    /// remembers, for good, and was said whole on every change in the folder: hundreds of
    /// kilobytes a time after a year of deleted chats. The whole manifest is still said when a
    /// link opens. Said only to an end that has said it reads it (`Manifest::reads_changes`, or a
    /// `Changes` of its own); an end that says one reads it. Last, and must stay so: an end that
    /// predates it would pass it over, which is why it is never said to one.
    Changes { #[serde(deserialize_with = "crate::listed")] files: Vec<ConfigFile> },
}

/// One file of the settings: its path under the folder, when it last changed (ms since 1970),
/// what is in it (a hash), or that it was deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigFile {
    pub path: String,
    pub modified_ms: u64,
    pub hash: u64,
    pub deleted: bool,
}

/// Text at or under this size travels with the offer; anything bigger waits to be asked for.
pub const CLIPBOARD_EAGER_BYTES: u32 = 256 * 1024;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn density_crosses_as_the_mac_host_writes_it() {
        let json = r#"{"Density":{"window":7,"pixels_per_point":2.0}}"#;
        assert_eq!(
            serde_json::from_str::<HostMessage>(json).unwrap(),
            HostMessage::Density { window: WindowId(7), pixels_per_point: 2.0 }
        );
    }

    #[test]
    fn settings_cross_as_the_mac_host_writes_them() {
        // The Mac's own host speaks JSON (serde's), and hands it to the same logic.
        let message = HostMessage::ConfigSync(ConfigSync::Want { paths: vec!["spatireel.json".into()] });
        let json = serde_json::to_string(&message).unwrap();
        assert_eq!(json, r#"{"ConfigSync":{"Want":{"paths":["spatireel.json"]}}}"#);
        assert_eq!(serde_json::from_str::<HostMessage>(&json).unwrap(), message);
    }

    #[test]
    fn every_message_survives_the_wire() {
        let client = [
            ClientMessage::Hello {
                version: crate::VERSION,
                codecs: vec![Codec::H265, Codec::Av1, Codec::H264],
                max_size: (3840, 2160),
                refresh_mhz: 72_000,
                session: "deck".into(),
            },
            ClientMessage::Launch {
                app: "firestorm".into(),
            },
            ClientMessage::Visibility {
                windows: vec![Seen {
                    window: WindowId(3),
                    angular_width_mrad: 700,
                    in_view: true,
                    focused: false,
                }],
            },
            ClientMessage::Bandwidth(Bandwidth::default()),
            ClientMessage::Glasses { on: false },
            ClientMessage::Glasses { on: true },
            ClientMessage::ConfigSync(ConfigSync::Manifest { files: vec![ConfigFile { path: "spatireel.json".into(), modified_ms: 1_791_989_283_000, hash: 42, deleted: false }], reads_changes: true }),
            ClientMessage::ConfigSync(ConfigSync::Changes { files: vec![ConfigFile { path: "assistant/chats/a.json".into(), modified_ms: 9, hash: 0, deleted: true }] }),
            ClientMessage::ConfigSync(ConfigSync::File { path: "storage/remotes.conf".into(), modified_ms: 7, bytes: Some(b"[drive]".to_vec()) }),
            ClientMessage::Viewport(Viewport {
                seq: 9,
                time_us: 1_234_567,
                orientation: [0.0, 0.0, 0.0, 1.0],
                position: [0.0, 1.6, 0.0],
                eye_position: [[-0.032, 1.6, 0.0], [0.032, 1.6, 0.0]],
                fov: [[-1.0, 1.0, 1.0, -1.0]; 2],
                render_size: (2304, 1296),
            }),
            ClientMessage::Input {
                window: WindowId(1),
                input: Input::Motion { x: 12.5, y: 400.0 },
            },
            ClientMessage::Input {
                window: WindowId(1),
                input: Input::Key {
                    code: 30,
                    pressed: true,
                },
            },
            ClientMessage::InputAt {
                window: WindowId(1),
                input: Input::Button {
                    button: 0x110,
                    pressed: true,
                },
                time_ms: 4_000_000_000,
            },
            ClientMessage::Clipboard(Clipboard::Want {
                mime_type: "image/png".into(),
                pieces: None,
            }),
            ClientMessage::Clipboard(Clipboard::Want { mime_type: "image/png".into(), pieces: Some(70_000) }),
            ClientMessage::Clipboard(Clipboard::Piece { pieces: 70_000, bytes: vec![0x89; 3], more: true }),
            ClientMessage::Detach,
            ClientMessage::PairStart { spake: vec![0x41; 33] },
            ClientMessage::PairConfirm { confirm: vec![7; 32] },
            ClientMessage::Menu(MenuAsk::Open { window: WindowId(4) }),
            ClientMessage::Menu(MenuAsk::Choose { row: 2, level: None }),
            ClientMessage::Menu(MenuAsk::Choose { row: 2, level: Some(7) }),
            ClientMessage::Menu(MenuAsk::Back),
            ClientMessage::NoticePress {},
            ClientMessage::Links { opens: true, says_had: true },
            ClientMessage::LinkHere { id: 7 },
            ClientMessage::LinkHad { id: 8 },
            ClientMessage::Away { windows: vec![] },
            ClientMessage::Away { windows: vec![WindowId(3), WindowId(9)] },
            ClientMessage::Reads { beside: true, shapes: false },
        ];
        for message in client {
            let bytes = crate::to_bytes(&message).expect("encodes");
            let back: ClientMessage = crate::from_bytes(&bytes).expect("decodes");
            assert_eq!(back, message);
        }

        let host = [
            HostMessage::Welcome {
                version: crate::VERSION,
                host: "workshop".into(),
                reattached: true,
                reads_away: true,
            },
            HostMessage::Opened(WindowInfo {
                window: WindowId(1),
                app: "firestorm".into(),
                title: "Firestorm".into(),
                width: 1920,
                height: 1080,
                parent: None,
            }),
            HostMessage::Stream {
                window: WindowId(1),
                codec: Codec::H265,
                width: 1920,
                height: 1080,
                eyes: Eyes::Mono,
            },
            HostMessage::Clipboard(Clipboard::Offer {
                mime_types: vec!["text/plain;charset=utf-8".into()],
                text: Some("hello".into()),
                bytes: 5,
            }),
            HostMessage::Exited {
                app: "firestorm".into(),
                status: Some(0),
            },
            HostMessage::Stream {
                window: WindowId(1),
                codec: Codec::H265,
                width: 3840,
                height: 1080,
                eyes: Eyes::SideBySide,
            },
            HostMessage::Layer {
                window: WindowId(1),
                layer: Layer::Projection,
            },
            HostMessage::CursorDrawn {
                window: WindowId(1),
                drawn: true,
            },
            HostMessage::PairReply { spake: vec![0x42; 33], confirm: vec![9; 32] },
            HostMessage::Menu(MenuSaid::Offered { window: WindowId(4) }),
            HostMessage::Menu(MenuSaid::Level {
                title: "TextEdit".into(),
                rows: vec![MenuRow { label: "File  \u{203A}".into(), detail: "Opens more".into() }],
                level: Some(3),
            }),
            HostMessage::Menu(MenuSaid::Done),
            HostMessage::Held(Held::Locked { unlock: "Touch ID or its password".into() }),
            HostMessage::Held(Held::No),
            HostMessage::Notice { text: "Messages\nLunch at one?".into() },
            HostMessage::OpenLink { id: 1, app: "claude".into(), url: "https://example.com/sign-in".into(), back: vec![] },
            HostMessage::OpenLink { id: 2, app: "claude".into(), url: "https://example.com/sign-in".into(), back: vec![8123, 53682] },
            HostMessage::Stopping,
        ];
        for message in host {
            let bytes = crate::to_bytes(&message).expect("encodes");
            let back: HostMessage = crate::from_bytes(&bytes).expect("decodes");
            assert_eq!(back, message);
        }
    }

    #[test]
    fn menus_cross_as_the_mac_host_writes_and_reads_them() {
        // The Mac's host speaks JSON (serde's) to its app, both ways.
        let json = r#"{"Menu":{"Level":{"title":"TextEdit \u2014 File","rows":[{"label":"New    \u2318N","detail":"Also \u2318N on the keyboard"},{"label":"Open Recent  \u203a","detail":"Opens more"}]}}}"#;
        let said: HostMessage = serde_json::from_str(json).unwrap();
        match said {
            HostMessage::Menu(MenuSaid::Level { title, rows, level }) => {
                assert_eq!(level, None, "an older host's level has no number");
                assert_eq!(title, "TextEdit \u{2014} File");
                assert_eq!(rows.len(), 2);
                assert_eq!(rows[1].detail, "Opens more");
            }
            other => panic!("{other:?}"),
        }
        let offered: HostMessage = serde_json::from_str(r#"{"Menu":{"Offered":{"window":3}}}"#).unwrap();
        assert_eq!(offered, HostMessage::Menu(MenuSaid::Offered { window: WindowId(3) }));
        assert_eq!(serde_json::from_str::<HostMessage>(r#"{"Menu":"Done"}"#).unwrap(), HostMessage::Menu(MenuSaid::Done));
        // What the app is handed of what a session says.
        assert_eq!(serde_json::to_string(&ClientMessage::Menu(MenuAsk::Open { window: WindowId(3) })).unwrap(), r#"{"Menu":{"Open":{"window":3}}}"#);
        assert_eq!(serde_json::to_string(&ClientMessage::Menu(MenuAsk::Choose { row: 1, level: None })).unwrap(), r#"{"Menu":{"Choose":{"row":1,"level":null}}}"#);
        assert_eq!(
            serde_json::to_string(&ClientMessage::Menu(MenuAsk::Choose { row: 1, level: Some(4) })).unwrap(),
            r#"{"Menu":{"Choose":{"row":1,"level":4}}}"#
        );
        let numbered: HostMessage = serde_json::from_str(r#"{"Menu":{"Level":{"title":"TextEdit","rows":[],"level":4}}}"#).unwrap();
        assert_eq!(numbered, HostMessage::Menu(MenuSaid::Level { title: "TextEdit".into(), rows: vec![], level: Some(4) }));
        assert_eq!(serde_json::to_string(&ClientMessage::Menu(MenuAsk::Back)).unwrap(), r#"{"Menu":"Back"}"#);
    }

    #[test]
    fn a_menu_is_a_message_an_older_peer_passes_over() {
        // The new messages are new variants at the end: their tag is one no older build has,
        // so it reads them as unknown rather than as something else.
        let bytes = crate::to_bytes(&ClientMessage::Menu(MenuAsk::Back)).unwrap();
        let pair = crate::to_bytes(&ClientMessage::PairConfirm { confirm: vec![] }).unwrap();
        assert_eq!(bytes[0], pair[0] + 1);
        let bytes = crate::to_bytes(&HostMessage::Menu(MenuSaid::Done)).unwrap();
        let reply = crate::to_bytes(&HostMessage::PairReply { spake: vec![], confirm: vec![] }).unwrap();
        assert_eq!(bytes[0], reply[0] + 1);
    }

    #[test]
    fn a_windows_part_crosses_as_the_mac_host_writes_it_and_an_older_session_passes_it_over() {
        // As MacHost.swift writes it (`say`), read by the core's `from_app_json`.
        let json = r#"{"Part":{"window":7,"from":123456,"source":[0,0,1472,1318],"across":[1472,1318],"inside":[0,0,1472,913],"beside":[[900,880,420,438]]}}"#;
        let said: HostMessage = serde_json::from_str(json).unwrap();
        let part = HostMessage::Part {
            window: WindowId(7),
            from: 123456,
            source: (0, 0, 1472, 1318),
            across: (1472, 1318),
            inside: (0, 0, 1472, 913),
            beside: vec![(900, 880, 420, 438)],
        };
        assert_eq!(said, part);
        let bytes = crate::to_bytes(&part).unwrap();
        assert_eq!(crate::from_bytes::<HostMessage>(&bytes).unwrap(), part);
        // The last variant: a tag no older build has.
        let held = crate::to_bytes(&HostMessage::Held(Held::No)).unwrap();
        assert_eq!(bytes[0], held[0] + 1);
    }

    #[test]
    fn a_menu_levels_number_crosses_to_and_from_an_older_peer() {
        // What an older build wrote, and reads: the same messages without the number at the end.
        #[derive(Serialize, Deserialize, Debug, PartialEq)]
        enum OldAsk {
            Open { window: WindowId },
            Choose { row: u32 },
        }
        #[derive(Serialize, Deserialize, Debug, PartialEq)]
        enum OldSaid {
            Offered { window: WindowId },
            Level { title: String, rows: Vec<MenuRow> },
        }
        // Older to newer: no number.
        let old = crate::to_bytes(&OldAsk::Choose { row: 5 }).unwrap();
        assert_eq!(crate::from_bytes::<MenuAsk>(&old).unwrap(), MenuAsk::Choose { row: 5, level: None });
        let old = crate::to_bytes(&OldSaid::Level { title: "Edit".into(), rows: vec![] }).unwrap();
        assert_eq!(crate::from_bytes::<MenuSaid>(&old).unwrap(), MenuSaid::Level { title: "Edit".into(), rows: vec![], level: None });
        // Newer to older: the number is passed over.
        let new = crate::to_bytes(&MenuAsk::Choose { row: 5, level: Some(9) }).unwrap();
        assert_eq!(crate::from_bytes::<OldAsk>(&new).unwrap(), OldAsk::Choose { row: 5 });
        let new = crate::to_bytes(&MenuSaid::Level { title: "Edit".into(), rows: vec![], level: Some(9) }).unwrap();
        assert_eq!(crate::from_bytes::<OldSaid>(&new).unwrap(), OldSaid::Level { title: "Edit".into(), rows: vec![] });
    }

    #[test]
    fn a_held_host_and_a_pressed_notice_cross_as_the_mac_host_writes_and_reads_them() {
        let locked: HostMessage = serde_json::from_str(r#"{"Held":{"Locked":{"unlock":"Touch ID or its password"}}}"#).unwrap();
        assert_eq!(locked, HostMessage::Held(Held::Locked { unlock: "Touch ID or its password".into() }));
        assert_eq!(serde_json::from_str::<HostMessage>(r#"{"Held":"No"}"#).unwrap(), HostMessage::Held(Held::No));
        // What the app is handed when the card is pressed: a name with no fields, as an object.
        assert_eq!(serde_json::to_string(&ClientMessage::NoticePress {}).unwrap(), r#"{"NoticePress":{}}"#);
    }

    #[test]
    fn what_holds_a_host_and_a_pressed_notice_are_messages_an_older_peer_passes_over() {
        // Appended, each after the last variant an older build knows.
        let held = crate::to_bytes(&HostMessage::Held(Held::No)).unwrap();
        let menu = crate::to_bytes(&HostMessage::Menu(MenuSaid::Done)).unwrap();
        assert_eq!(held[0], menu[0] + 1);
        let press = crate::to_bytes(&ClientMessage::NoticePress {}).unwrap();
        let menu = crate::to_bytes(&ClientMessage::Menu(MenuAsk::Back)).unwrap();
        assert_eq!(press[0], menu[0] + 1);
    }

    #[test]
    fn whether_a_session_opens_links_and_a_link_to_open_survive_the_wire() {
        for message in [
            ClientMessage::Links { opens: true, says_had: true },
            ClientMessage::Links { opens: true, says_had: false },
            ClientMessage::Links { opens: false, says_had: true },
            ClientMessage::LinkHad { id: 3 },
        ] {
            let bytes = crate::to_bytes(&message).unwrap();
            assert_eq!(crate::from_bytes::<ClientMessage>(&bytes).unwrap(), message);
        }
        let link = HostMessage::OpenLink { id: 3, app: "claude".into(), url: "https://github.com/peprasetya/spatiand/pull/7?tab=files#top".into(), back: vec![8123] };
        let bytes = crate::to_bytes(&link).unwrap();
        assert_eq!(crate::from_bytes::<HostMessage>(&bytes).unwrap(), link);
        let here = ClientMessage::LinkHere { id: 3 };
        assert_eq!(crate::from_bytes::<ClientMessage>(&crate::to_bytes(&here).unwrap()).unwrap(), here);
        // As the Mac's host hands what a session says to its app, and as its app would write one.
        assert_eq!(serde_json::to_string(&ClientMessage::Links { opens: true, says_had: true }).unwrap(), r#"{"Links":{"opens":true,"says_had":true}}"#);
        assert_eq!(serde_json::from_str::<ClientMessage>(r#"{"Links":{"opens":true}}"#).unwrap(), ClientMessage::Links { opens: true, says_had: false });
        assert_eq!(serde_json::to_string(&ClientMessage::LinkHere { id: 3 }).unwrap(), r#"{"LinkHere":{"id":3}}"#);
        assert_eq!(
            serde_json::from_str::<HostMessage>(r#"{"OpenLink":{"id":1,"app":"claude","url":"https://example.com/","back":[]}}"#).unwrap(),
            HostMessage::OpenLink { id: 1, app: "claude".into(), url: "https://example.com/".into(), back: vec![] }
        );
    }

    /// What an end built before `Changes` knew of the settings' messages, as it read them.
    #[allow(dead_code)]
    mod older {
        use serde::{Deserialize, Serialize};

        #[derive(Serialize, Deserialize, Debug, PartialEq)]
        pub struct ConfigFile {
            pub path: String,
            pub modified_ms: u64,
            pub hash: u64,
            pub deleted: bool,
        }

        #[derive(Serialize, Deserialize, Debug, PartialEq)]
        pub enum ConfigSync {
            Manifest { files: Vec<ConfigFile> },
            Want { paths: Vec<String> },
            File { path: String, modified_ms: u64, bytes: Option<Vec<u8>> },
            Part { path: String, modified_ms: u64, hash: u64, total: u64, offset: u64, bytes: Vec<u8> },
            More { path: String, modified_ms: u64, hash: u64, offset: u64 },
        }

        /// The host's first word as it was before `reads_away` (its first variant: the same tag).
        #[derive(Serialize, Deserialize, Debug, PartialEq)]
        pub enum HostMessage {
            Welcome { version: u32, host: String, reattached: bool },
        }

        /// The clipboard before `Piece`.
        #[derive(Serialize, Deserialize, Debug, PartialEq)]
        pub enum Clipboard {
            Offer { mime_types: Vec<String>, text: Option<String>, bytes: u32 },
            Want { mime_type: String },
            Data { mime_type: String, bytes: Vec<u8> },
        }

        #[derive(Serialize, Deserialize, Debug, PartialEq)]
        pub enum Side {
            Hello { name: String, host: bool },
            Sync(ConfigSync),
            Pal(String),
        }
    }

    /// **Whether the other end reads `Changes` is said in its manifest**, at the end of it: an end
    /// that predates it reads a new end's manifest whole and passes the flag over, and its own
    /// manifest is read here as one that reads none. `Changes` comes after `More`: a tag such an
    /// end has not got, an error there and not something else (and never said to it).
    #[test]
    fn whether_an_end_reads_changes_is_understood_whichever_end_is_older() {
        let file = ConfigFile { path: "ai.json".into(), modified_ms: 5, hash: 7, deleted: false };
        let old_file = older::ConfigFile { path: "ai.json".into(), modified_ms: 5, hash: 7, deleted: false };
        // On the session's control stream, and on a side link: newer to older.
        let new = crate::to_bytes(&ClientMessage::ConfigSync(ConfigSync::Manifest { files: vec![file.clone()], reads_changes: true })).unwrap();
        let tag = crate::to_bytes(&ClientMessage::ConfigSync(ConfigSync::Want { paths: vec![] })).unwrap()[0];
        assert_eq!(new[0], tag);
        assert_eq!(crate::from_bytes::<older::ConfigSync>(&new[1..]).unwrap(), older::ConfigSync::Manifest { files: vec![old_file] });
        let side = crate::to_bytes(&crate::side::Side::Sync(ConfigSync::Manifest { files: vec![file.clone()], reads_changes: true })).unwrap();
        assert!(matches!(crate::from_bytes::<older::Side>(&side).unwrap(), older::Side::Sync(older::ConfigSync::Manifest { files }) if files.len() == 1));
        // Older to newer: it reads none.
        let old = crate::to_bytes(&older::Side::Sync(older::ConfigSync::Manifest { files: vec![older::ConfigFile { path: "ai.json".into(), modified_ms: 5, hash: 7, deleted: false }] })).unwrap();
        assert_eq!(crate::from_bytes::<crate::side::Side>(&old).unwrap(), crate::side::Side::Sync(ConfigSync::Manifest { files: vec![file.clone()], reads_changes: false }));
        // As the Mac's host hands it to its app and back: JSON, the flag absent from an older one's.
        let json = serde_json::to_string(&ConfigSync::Manifest { files: vec![], reads_changes: true }).unwrap();
        assert_eq!(json, r#"{"Manifest":{"files":[],"reads_changes":true}}"#);
        assert_eq!(serde_json::from_str::<older::ConfigSync>(&json).unwrap(), older::ConfigSync::Manifest { files: vec![] });
        assert_eq!(serde_json::from_str::<ConfigSync>(r#"{"Manifest":{"files":[]}}"#).unwrap(), ConfigSync::Manifest { files: vec![], reads_changes: false });
        // `Changes`: the tag after `More`, which an older end cannot read.
        let more = crate::to_bytes(&ConfigSync::More { path: "a".into(), modified_ms: 1, hash: 2, offset: 3 }).unwrap();
        let changes = crate::to_bytes(&ConfigSync::Changes { files: vec![file] }).unwrap();
        assert_eq!(changes[0], more[0] + 1);
        assert!(crate::from_bytes::<older::ConfigSync>(&changes).is_err());
    }

    #[test]
    fn links_are_messages_an_older_peer_passes_over() {
        // Each after the last variant an older build knows: a tag it has not got.
        let links = crate::to_bytes(&ClientMessage::Links { opens: true, says_had: true }).unwrap();
        let press = crate::to_bytes(&ClientMessage::NoticePress {}).unwrap();
        assert_eq!(links[0], press[0] + 1);
        let here = crate::to_bytes(&ClientMessage::LinkHere { id: 1 }).unwrap();
        assert_eq!(here[0], links[0] + 1);
        let had = crate::to_bytes(&ClientMessage::LinkHad { id: 1 }).unwrap();
        assert_eq!(had[0], here[0] + 1);
        let open = crate::to_bytes(&HostMessage::OpenLink { id: 1, app: "a".into(), url: "https://example.com/".into(), back: vec![] }).unwrap();
        let part = crate::to_bytes(&HostMessage::Part {
            window: WindowId(1),
            from: 0,
            source: (0, 0, 1, 1),
            across: (1, 1),
            inside: (0, 0, 1, 1),
            beside: vec![],
        })
        .unwrap();
        assert_eq!(open[0], part[0] + 1);
        let stopping = crate::to_bytes(&HostMessage::Stopping).unwrap();
        assert_eq!(stopping, [open[0] + 1]);
        // And a tag one past what an end knows is an error there, not something else: what an
        // older end does with these two (the host's `listen_control`, the session's
        // `link::hear`) is to say so and read the next message.
        let mut unknown = had.clone();
        unknown[0] += 1;
        assert!(crate::from_bytes::<ClientMessage>(&unknown).is_err());
        let mut unknown = stopping.clone();
        unknown[0] += 1;
        assert!(crate::from_bytes::<HostMessage>(&unknown).is_err());
    }

    /// `Away` comes after `LinkHad`, and a host says it reads it at the end of its `Welcome`:
    /// either end may have been built before them.
    #[test]
    fn windows_away_are_said_only_to_a_host_that_reads_it_whichever_end_is_older() {
        let had = crate::to_bytes(&ClientMessage::LinkHad { id: 1 }).unwrap();
        let away = crate::to_bytes(&ClientMessage::Away { windows: vec![WindowId(2)] }).unwrap();
        assert_eq!(away[0], had[0] + 1, "the tag after LinkHad: an older host passes it over");
        // A host of this build says it reads it; a session built before reads its welcome as ever.
        let welcome = HostMessage::Welcome { version: crate::VERSION, host: "h".into(), reattached: false, reads_away: true };
        let bytes = crate::to_bytes(&welcome).unwrap();
        assert_eq!(crate::from_bytes::<HostMessage>(&bytes).unwrap(), welcome);
        assert_eq!(
            crate::from_bytes::<older::HostMessage>(&bytes).unwrap(),
            older::HostMessage::Welcome { version: crate::VERSION, host: "h".into(), reattached: false }
        );
        // A host built before says nothing of it: it is told nothing.
        let old = crate::to_bytes(&older::HostMessage::Welcome { version: crate::VERSION, host: "h".into(), reattached: true }).unwrap();
        assert_eq!(
            crate::from_bytes::<HostMessage>(&old).unwrap(),
            HostMessage::Welcome { version: crate::VERSION, host: "h".into(), reattached: true, reads_away: false }
        );
        // And as the Mac's host hands it to its app, and its app writes its welcome.
        assert_eq!(serde_json::to_string(&ClientMessage::Away { windows: vec![WindowId(2), WindowId(5)] }).unwrap(), r#"{"Away":{"windows":[2,5]}}"#);
        assert_eq!(
            serde_json::from_str::<HostMessage>(r#"{"Welcome":{"version":3,"host":"m","reattached":false}}"#).unwrap(),
            HostMessage::Welcome { version: 3, host: "m".into(), reattached: false, reads_away: false }
        );
        assert_eq!(
            serde_json::from_str::<HostMessage>(r#"{"Welcome":{"version":3,"host":"m","reattached":false,"reads_away":true}}"#).unwrap(),
            HostMessage::Welcome { version: 3, host: "m".into(), reattached: false, reads_away: true }
        );
    }

    /// **Who asks for what is on the clipboard says whether it reads pieces**, at the end of the question: an end that
    /// predates them passes that over and answers whole, and its own question is answered so.
    #[test]
    fn a_paste_comes_in_pieces_to_an_end_that_asks_for_them_whichever_end_is_older() {
        let mime_type = || "image/png".to_string();
        let asks = Clipboard::Want { mime_type: mime_type(), pieces: Some(70_000) };
        // On both control streams, the host's and the session's.
        for bytes in [crate::to_bytes(&ClientMessage::Clipboard(asks.clone())).unwrap(), crate::to_bytes(&HostMessage::Clipboard(asks.clone())).unwrap()] {
            assert_eq!(crate::from_bytes::<older::Clipboard>(&bytes[1..]).unwrap(), older::Clipboard::Want { mime_type: mime_type() });
        }
        let old = crate::to_bytes(&older::Clipboard::Want { mime_type: mime_type() }).unwrap();
        assert_eq!(crate::from_bytes::<Clipboard>(&old).unwrap(), Clipboard::Want { mime_type: mime_type(), pieces: None });
        // As the Mac's host hands it to its app, and as its app asks.
        assert_eq!(serde_json::to_string(&asks).unwrap(), r#"{"Want":{"mime_type":"image/png","pieces":70000}}"#);
        assert_eq!(serde_json::from_str::<Clipboard>(r#"{"Want":{"mime_type":"image/png"}}"#).unwrap(), Clipboard::Want { mime_type: mime_type(), pieces: None });
        // `Piece`: the tag after `Data`, which an older end cannot read.
        let data = crate::to_bytes(&Clipboard::Data { mime_type: mime_type(), bytes: vec![1] }).unwrap();
        let piece = crate::to_bytes(&Clipboard::Piece { pieces: 1, bytes: vec![1], more: false }).unwrap();
        assert_eq!(piece[0], data[0] + 1);
        assert!(crate::from_bytes::<older::Clipboard>(&piece).is_err());
    }

    /// `Reads` comes after `Away`: a host built before it reports it as unknown, and sends what it did.
    #[test]
    fn what_a_session_reads_is_a_message_an_older_host_passes_over() {
        let away = crate::to_bytes(&ClientMessage::Away { windows: vec![] }).unwrap();
        let reads = crate::to_bytes(&ClientMessage::Reads { beside: true, shapes: true }).unwrap();
        assert_eq!(reads[0], away[0] + 1);
        // And as the Mac's host hands it to its app.
        assert_eq!(serde_json::to_string(&ClientMessage::Reads { beside: true, shapes: false }).unwrap(), r#"{"Reads":{"beside":true,"shapes":false}}"#);
    }

    /// `says_had` came after `opens`: either end may have been built before it.
    #[test]
    fn whether_a_session_says_it_has_links_is_understood_whichever_end_is_older() {
        #[derive(Deserialize)]
        struct OldLinks {
            opens: bool,
        }
        for opens in [true, false] {
            let new = crate::to_bytes(&ClientMessage::Links { opens, says_had: true }).unwrap();
            // An older host reads what it knows of it.
            assert_eq!(crate::from_bytes::<OldLinks>(&new[1..]).unwrap().opens, opens);
            // An older session's ends before it, and it says nothing of the links it gets.
            assert_eq!(crate::from_bytes::<ClientMessage>(&new[..new.len() - 1]).unwrap(), ClientMessage::Links { opens, says_had: false });
        }
    }

    #[test]
    fn only_a_link_of_the_web_may_cross() {
        for (url, crosses) in [
            ("https://example.com/", true),
            ("http://example.com", true),
            ("https://example.com/a?b=c&d=e#f", true),
            ("https://example.com/caf%C3%A9", true),
            ("https://例え.テスト/パス", true),
            ("https://", false),
            ("http://", false),
            ("HTTPS://example.com/", false),
            ("file:///home/buddy/page.html", false),
            ("file:///etc/passwd", false),
            ("mailto:someone@example.com", false),
            ("claude://login?code=1", false),
            ("javascript:alert(1)", false),
            ("ftp://example.com/", false),
            ("example.com", false),
            ("", false),
            ("https://example.com/a b", false),
            ("https://example.com/a\tb", false),
            ("https://example.com/a\nb", false),
            ("https://example.com/a\u{0}b", false),
            ("https://example.com/\"", false),
            ("https://example.com/'", false),
            ("https://example.com/\\", false),
            ("https://example.com/`", false),
        ] {
            assert_eq!(link_may_cross(url), crosses, "{url:?}");
        }
        let longest = format!("https://example.com/{}", "a".repeat(LINK_LONGEST - "https://example.com/".len()));
        assert_eq!(longest.len(), LINK_LONGEST);
        assert!(link_may_cross(&longest));
        assert!(!link_may_cross(&format!("{longest}a")));
    }

    #[test]
    fn a_link_in_a_log_is_its_scheme_and_host() {
        assert_eq!(link_for_log("https://accounts.example.com/o/oauth2?code=SECRET&state=x#token"), "https://accounts.example.com");
        assert_eq!(link_for_log("http://user:password@example.com:8080/path"), "http://example.com:8080");
        assert_eq!(link_for_log("https://[::1]:3000/cb?code=SECRET"), "https://[::1]:3000");
        assert_eq!(link_for_log("HTTPS://EXAMPLE.COM/SECRET"), "HTTPS://EXAMPLE.COM");
        assert_eq!(link_for_log("https://b\u{fc}cher.example/SECRET"), "https://b\u{fc}cher.example");
        assert!(!link_for_log("https://example.com?code=SECRET").contains("SECRET"));
        // A backslash is a slash to a browser: such a link never crosses, but it is logged that it stays.
        assert_eq!(link_for_log("https://example.com\\in\\SECRET"), "https://example.com");
        // Nothing a terminal would obey, and no more than a line of it.
        assert_eq!(link_for_log("https://a\u{1b}[31m\u{202e}\nb.example/"), "https://a[31mb.example");
        assert_eq!(link_for_log(&format!("https://{}/", "a".repeat(5000))).len(), "https://".len() + 80);
    }

    #[test]
    fn a_link_that_is_not_of_the_webs_is_its_scheme_alone_in_a_log() {
        for (url, said) in [
            // A program's own: what follows is no host, and may be the code its sign-in waits for.
            ("custom://SECRET", "a custom: address"),
            ("custom://SECRET@SECRET:1/SECRET?SECRET#SECRET", "a custom: address"),
            ("com.example.app:/callback?code=SECRET", "a com.example.app: address"),
            ("mailto:SECRET@example.com?body=http://SECRET/", "a mailto: address"),
            ("ftp://SECRET.example/", "a ftp: address"),
            ("a-scheme-of-more-than-sixteen-letters://SECRET", "a a-scheme-of-more: address"),
            // Of the web, but with no `//` for a host to follow.
            ("https:SECRET", "a https: address"),
            ("http:/SECRET", "a http: address"),
            // No scheme at all.
            ("SECRET", "an address with no scheme"),
            ("/SECRET:x", "an address with no scheme"),
            ("SECRET?x=y:z", "an address with no scheme"),
            ("9x://SECRET", "an address with no scheme"),
            ("se\ncret://SECRET", "an address with no scheme"),
            ("://SECRET", "an address with no scheme"),
            ("", "an address with no scheme"),
        ] {
            assert_eq!(link_for_log(url), said, "{url:?}");
        }
    }

    #[test]
    fn a_scheme_is_what_the_standard_says() {
        for (url, wanted) in [
            ("https://a.example/", Some("https")),
            ("X-Scheme+1.0:rest", Some("X-Scheme+1.0")),
            ("mailto:a@b", Some("mailto")),
            ("a:", Some("a")),
            ("1a:b", None),
            ("a b:c", None),
            ("\u{e9}:c", None),
            (":c", None),
            ("abc", None),
        ] {
            assert_eq!(scheme(url), wanted, "{url:?}");
        }
    }

    #[test]
    fn the_default_ceiling_sends_nothing_for_a_still_window() {
        let b = Bandwidth::default();
        assert_eq!(b.idle_fps, 0);
        assert!(b.idle_after_ms > 0, "or a window would stop mid-animation");
    }

    #[test]
    fn a_viewport_is_small_enough_to_send_often() {
        let v = ClientMessage::Viewport(Viewport {
            seq: u32::MAX,
            time_us: u64::MAX,
            orientation: [0.5; 4],
            position: [1.5; 3],
            eye_position: [[1.5; 3]; 2],
            fov: [[1.0; 4]; 2],
            render_size: (4096, 4096),
        });
        // 250 a second has to be unremarkable next to the pictures.
        let bytes = crate::to_bytes(&v).expect("encodes").len();
        assert!(bytes < 128, "a viewport is {bytes} bytes");
    }

    #[test]
    fn two_clicks_keep_their_interval_however_the_link_delivers_them() {
        let mut clock = EventClock::default();
        // Made 80 ms apart; the second is held up 400 ms more on the way.
        let first = clock.place(1_000, 51_000);
        let second = clock.place(1_080, 51_480);
        assert_eq!(second - first, 80, "a double click must stay a double click");
    }

    #[test]
    fn nothing_is_placed_after_it_arrived_or_before_the_one_before_it() {
        let mut clock = EventClock::default();
        // The first held up, the second not: the link was better than the first one showed.
        // Ordered delivery means the second can never arrive before the first.
        let a = clock.place(1_000, 50_200);
        let b = clock.place(1_010, 50_205);
        assert!(a <= 50_200 && b <= 50_205, "placed after it arrived");
        assert!(b >= a, "placed before the event before it");
    }

    #[test]
    fn a_session_that_restarts_is_a_new_clock() {
        let mut clock = EventClock::default();
        clock.place(9_000_000, 50_000);
        // A new session process, counting from nearly zero.
        let t = clock.place(300, 60_000);
        let u = clock.place(380, 60_080);
        assert_eq!(u - t, 80);
        assert!(u <= 60_080);
    }

    #[test]
    fn the_clocks_may_wrap() {
        let mut clock = EventClock::default();
        let a = clock.place(u32::MAX - 20, 100);
        let b = clock.place(u32::MAX.wrapping_add(60), 180);
        assert_eq!(b.wrapping_sub(a), 80);
    }
}
