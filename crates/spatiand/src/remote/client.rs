//! The Wayland client half: surfaces, and buffers made from decoded pictures.
//!
//! Ordinary client code, against our own compositor. The only unusual part is where the
//! buffers come from — `zwp_linux_dmabuf_v1`, wrapping a picture the GPU decoded, so a frame
//! becomes a window without being copied.

use std::collections::HashMap;
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;

use wayland_client::globals::{registry_queue_init, GlobalList, GlobalListContents};
use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_keyboard, wl_pointer, wl_region, wl_registry, wl_seat, wl_shm,
    wl_shm_pool, wl_surface,
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols::wp::linux_dmabuf::zv1::client::{
    zwp_linux_buffer_params_v1, zwp_linux_dmabuf_feedback_v1, zwp_linux_dmabuf_v1,
};
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};

use spatiand_proto::client::{spatiand_xr_surface_v1, spatiand_xr_v1};
use spatiand_stream::Input;
use spatiand_video::Converted;

/// **Which part of a window's pictures is the window**, and what in them hangs beside it: what
/// a host says of a window whose picture is at times of more than the window
/// (`spatiand_stream::HostMessage::Part`, whose fields these are), and this Mac says of its own.
/// The window in the room stays `inside`; `beside` is shown past its edge
/// (`spatiand_xr_surface_v1.set_beside`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Part {
    /// The part of the picture that is picture, in its pixels: x, y, width, height.
    pub source: (u32, u32, u32, u32),
    /// The size that part is shown at, in the window's own pixels.
    pub across: (u32, u32),
    /// The window, within `across`.
    pub inside: (i32, i32, i32, i32),
    /// Each thing that hangs beside it, within `across`.
    pub beside: Vec<(i32, i32, i32, i32)>,
}

/// What a host has said of one window's pictures, each [`Part`] with the time of the picture that it begins with. What is said and
/// what is shown come by ways of their own, and either may be here first.
#[derive(Default)]
pub struct Parts {
    /// Said of pictures that are not here yet, in their order.
    waiting: std::collections::VecDeque<(i64, Part)>,
    /// The picture that is shown.
    shown: Option<i64>,
}

impl Parts {
    /// How many wait at most.
    const MOST: usize = 32;

    /// It is said, of the picture captured at `from` and those after it. Given back where that one is shown already: **the surface is
    /// to be told at once**, as no other picture comes of a window that stands still, and a menu that came into it was not seen.
    pub fn said(&mut self, from: u64, part: Part) -> Option<Part> {
        let from = from.min(i64::MAX as u64) as i64;
        if self.shown.is_some_and(|shown| from <= shown) {
            return Some(part);
        }
        // (A host that said more of these than pictures: the oldest are overtaken anyway.)
        if self.waiting.len() >= Self::MOST {
            self.waiting.pop_front();
        }
        self.waiting.push_back((from, part));
        None
    }

    /// The picture captured at `at` is about to be shown: what was said of it, or last before it, if that has not been told yet.
    pub fn with(&mut self, at: i64) -> Option<Part> {
        self.shown = Some(at);
        let mut due = None;
        while self.waiting.front().is_some_and(|(from, _)| *from <= at) {
            due = self.waiting.pop_front();
        }
        due.map(|(_, part)| part)
    }
}

/// A [`Part`] as a surface is told it, for a picture of one size: checked against that picture,
/// with nothing left to go wrong in the saying.
#[derive(Debug, Clone, PartialEq)]
pub struct Fitted {
    /// The picture's part and the size it is shown at, where that is not simply the picture:
    /// a `wp_viewport`'s source and destination.
    pub viewport: Option<((u32, u32, u32, u32), (u32, u32))>,
    /// The surface's size: the picture's, or the viewport's destination.
    pub across: (u32, u32),
    /// The window in the surface: its xdg window geometry.
    pub inside: (i32, i32, i32, i32),
    /// What hangs beside the window, in the surface.
    pub beside: Vec<(i32, i32, i32, i32)>,
}

impl Fitted {
    /// The whole picture is the window: what every window is that nothing was said of.
    pub fn whole(picture: (u32, u32)) -> Fitted {
        let across = (picture.0.max(1), picture.1.max(1));
        Fitted { viewport: None, across, inside: (0, 0, across.0 as i32, across.1 as i32), beside: Vec::new() }
    }

    /// The window of `size` in the corner of a picture that is larger by the codec's padding
    /// ([`unpadded`]): that much of the picture is shown, and is the window.
    fn unpadded(size: (u32, u32), picture: (u32, u32)) -> Fitted {
        let viewport = (size != picture).then_some(((0, 0, size.0, size.1), size));
        Fitted { viewport, ..Fitted::whole(size) }
    }

    /// Whether this says nothing a surface with only a picture does not say already.
    fn is_plain(&self) -> bool {
        self.viewport.is_none() && self.beside.is_empty() && self.inside == (0, 0, self.across.0 as i32, self.across.1 as i32)
    }

    /// Where a place in the surface is in the picture's part, in the picture's pixels: what the
    /// host counts in. The same place unless the picture is shown at another size than its own.
    pub fn in_picture(&self, x: f64, y: f64) -> (f64, f64) {
        match self.viewport {
            Some(((_, _, w, h), (aw, ah))) => (x * w as f64 / aw.max(1) as f64, y * h as f64 / ah.max(1) as f64),
            None => (x, y),
        }
    }
}

/// The most a surface is ever told it is across: past any picture a window has.
const ACROSS_MOST: u32 = 16384;

/// The largest block a codec codes a picture in: a picture is padded to a whole number of them,
/// so by less than one of them each way.
const BLOCK: u32 = 64;

/// The least picture a Linux host makes (`LEAST` in its `encode.rs`): no encoder takes a smaller one, so a window smaller than this,
/// either way, is drawn in the corner of one, with nothing beside it.
const LEAST: (u32, u32) = (144, 128);

/// The size of the window in a decoded picture of `picture` pixels, whose host `said` its stream is
/// of that size (`HostMessage::Stream`): the size said, where the picture is that and the codec's
/// padding to its right and below; else the picture's, which is then of another size than the one
/// said (the last before a new size, or the first after it).
///
/// A codec works in blocks, and a stream has a place to say what of the last ones is picture. It is
/// not always right: an encoder may pad and not say so (`hevc_vaapi` on a Radeon, by an FFmpeg that
/// was built against a libva older than 2.21, does), and an odd size cannot be said there, only pairs
/// of pixels. A window of 1000x600 was shown as 1024x608, its edge drawn out, and then, its size said
/// again, asked to be larger (2026-12-24).
///
/// And a window smaller than any picture of an encoder's has more beside it than its codec pads: up to [`LEAST`], itself in whole
/// blocks. A panel 80 across was shown with 64 of black at its side.
fn unpadded(said: Option<(u32, u32)>, picture: (u32, u32)) -> (u32, u32) {
    let pads = |said: u32, is: u32, least: u32| said > 0 && is >= said && (is - said < BLOCK || is <= least.next_multiple_of(BLOCK));
    match said {
        Some((w, h)) if pads(w, picture.0, LEAST.0) && pads(h, picture.1, LEAST.1) => (w, h),
        _ => picture,
    }
}

impl Part {
    /// This part for a picture of `picture` pixels -- or the whole picture as the window, when
    /// it is not of this picture (its source is not inside it: a part said for another size) or
    /// says nothing that can be shown. A window with nothing wrong is never made smaller than
    /// its picture by a part that does not fit it.
    pub fn fitted(&self, picture: (u32, u32)) -> Fitted {
        let whole = Fitted::whole(picture);
        let (sx, sy, sw, sh) = self.source;
        let (aw, ah) = self.across;
        if sw == 0 || sh == 0 || aw == 0 || ah == 0 || aw > ACROSS_MOST || ah > ACROSS_MOST {
            return whole;
        }
        if sx.checked_add(sw).is_none_or(|right| right > picture.0) || sy.checked_add(sh).is_none_or(|bottom| bottom > picture.1) {
            return whole;
        }
        // Cut to the surface; a window with nothing of it there is the whole of it.
        let cut = |(x, y, w, h): (i32, i32, i32, i32)| {
            let (left, top) = (x.max(0), y.max(0));
            let (right, bottom) = (x.saturating_add(w).min(aw as i32), y.saturating_add(h).min(ah as i32));
            (right > left && bottom > top).then_some((left, top, right - left, bottom - top))
        };
        let inside = cut(self.inside).unwrap_or((0, 0, aw as i32, ah as i32));
        let viewport = ((sx, sy, sw, sh) != (0, 0, picture.0, picture.1) || (aw, ah) != (sw, sh)).then_some((self.source, self.across));
        Fitted { viewport, across: (aw, ah), inside, beside: self.beside.iter().copied().filter_map(cut).collect() }
    }
}

/// One remote window, as a client sees it.
pub struct Window {
    pub surface: wl_surface::WlSurface,
    toplevel: xdg_toplevel::XdgToplevel,
    xdg: xdg_surface::XdgSurface,
    /// Buffers still held by the compositor, with the picture each was made from.
    ///
    /// A buffer may not be reused until the compositor says it has finished with it, and the
    /// picture behind it may not be freed either — the buffer *is* that picture.
    in_flight: HashMap<u32, (wl_buffer::WlBuffer, Converted)>,
    /// The picture currently on screen, kept alive for as long as it is on screen.
    ///
    /// **A release is not permission to free this.** A compositor releases a buffer when it
    /// has taken what it needs to *draw* — but what it took is a handle to this memory, and it
    /// keeps drawing from it every frame until something replaces it. Freeing it on release
    /// hands the memory back to the decoder's pool, which writes the next picture into it
    /// while the old one is still being shown: the window turns flat grey and stays that way.
    showing: Option<(wl_buffer::WlBuffer, Converted)>,
    next_buffer: u32,
    /// What the compositor last asked this window to be, if anything.
    pub configured: Option<(i32, i32)>,
    /// Whether the compositor's first configure has come. That one is only its default for a
    /// window it has just been handed, and the window already has a size -- the host's, which
    /// is where the application lives. Passed on, it resized a viewer that was drawing both
    /// eyes at 3840x1080 down to 1280x800 whenever the session came back after a dropout.
    first_configured: bool,
    /// Whether the room has put it away and shows it nowhere: xdg-shell's `suspended`, as its last
    /// configure said ([`Client::away_changed`]).
    pub away: bool,
    /// What the configure on its way says of that, taken as it is acked.
    away_told: Option<bool>,
    pub closed: bool,
    /// This window's `spatiand_xr_v1` surface, made the first time its application says it is
    /// anything other than an ordinary mono window.
    xr: Option<spatiand_xr_surface_v1::SpatiandXrSurfaceV1>,
    /// Which part of its pictures is the window, as last said ([`Client::set_part`]); nothing
    /// said is all of them.
    part: Option<Part>,
    /// The size its host said its stream is of ([`Client::set_size`]): a decoded picture may be
    /// larger, by the codec's padding.
    said_size: Option<(u32, u32)>,
    /// What its surface was last told of that ([`Fitted`]), with the picture it was told for:
    /// said again only when it changes. Nothing for a window that never had anything to say,
    /// which is every window whose pictures are of its own size and of whose parts its host says
    /// nothing -- its surface is told nothing at all, as before there were any.
    told_part: Option<Fitted>,
    /// The size of the picture that is shown.
    shown: Option<(u32, u32)>,
    /// Its `wp_viewport`, once a picture was shown at another size than its own.
    viewport: Option<wp_viewport::WpViewport>,
    /// On Android, what stands in for the picture: see [`Placeholder`].
    #[cfg(any(target_os = "android", target_os = "macos"))]
    placeholder: Option<Placeholder>,
    /// A still image of this side's own making shown in place of the picture: see
    /// [`Client::show_pixels`].
    #[cfg(any(target_os = "android", target_os = "macos"))]
    still: Option<wl_buffer::WlBuffer>,
}

/// A buffer the size of a remote window's picture, carrying a token instead of the picture.
///
/// Android's decoder writes `AHardwareBuffer`s, which `linux-dmabuf` cannot carry. So the window
/// is given this -- which makes it the right size, and so placed, framed and pointed at like any
/// other -- and the compositor draws the decoder's newest picture in its place, finding it by
/// the token in the first eight bytes. See `spatiand_video::android`.
#[cfg(any(target_os = "android", target_os = "macos"))]
struct Placeholder {
    buffer: wl_buffer::WlBuffer,
    token: u32,
    size: (u32, u32),
    output: std::sync::Arc<spatiand_video::placeholder::Output>,
}

/// The most bytes of a title or of an application's name that go to the room's server: more than
/// any bar shows.
///
/// A host's strings are as long as whatever runs there makes them -- a web page's title is the
/// page's to choose -- and a Wayland message is 4096 bytes. One that does not fit is not sent short,
/// it ends the connection, and with it every window of that host.
pub(super) const STRING_MOST: usize = 1000;

/// `said`, or as much of its beginning as fits in `most` bytes with an ellipsis after it, as the
/// room's server can be handed it: ending between two characters as they are seen, and with no zero
/// in it, which no Wayland string can carry (making the request of one ended the thread this is on;
/// an X11 program may count the zero its title ends with).
pub(super) fn cut(said: &str, most: usize) -> String {
    let said: std::borrow::Cow<str> = if said.contains('\0') { said.replace('\0', "").into() } else { said.into() };
    if said.len() <= most {
        return said.into_owned();
    }
    const CUT: char = '\u{2026}';
    let mut end = most.saturating_sub(CUT.len_utf8());
    while !said.is_char_boundary(end) {
        end -= 1;
    }
    // Not between a character and the accents, the joined ones or the skin tone after it. A few steps
    // back at most: a pile of them longer than that is cut where it is.
    let joined = |at: usize| said[at..].starts_with(joins) || said[..at].ends_with('\u{200d}');
    let mut back = end;
    for _ in 0..16 {
        if !joined(back) {
            end = back;
            break;
        }
        let Some(before) = said[..back].chars().next_back() else { break };
        back -= before.len_utf8();
    }
    format!("{}{CUT}", said[..end].trim_end())
}

/// Whether a character is drawn as part of the one before it: the common combining marks, the
/// joiner, the variation selectors and the skin tones.
fn joins(c: char) -> bool {
    matches!(
        c,
        '\u{300}'..='\u{36f}' | '\u{1ab0}'..='\u{1aff}' | '\u{1dc0}'..='\u{1dff}' | '\u{20d0}'..='\u{20ff}'
            | '\u{3099}' | '\u{309a}' | '\u{fe00}'..='\u{fe0f}' | '\u{fe20}'..='\u{fe2f}' | '\u{200d}'
            | '\u{1f3fb}'..='\u{1f3ff}' | '\u{e0020}'..='\u{e01ef}'
    )
}

/// Everything the client half owns.
///
/// The event queue is deliberately **not** in here: dispatching hands the queue a mutable
/// reference to this, so the two cannot live in the same structure. The session owns both and
/// keeps them side by side.
pub struct Client {
    pub handle: QueueHandle<Client>,
    compositor: wl_compositor::WlCompositor,
    shell: xdg_wm_base::XdgWmBase,
    #[cfg(not(any(target_os = "android", target_os = "macos")))]
    dmabuf: zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
    /// Only for the diagnostic path below.
    shm: wl_shm::WlShm,
    /// How a remote window claims a layer or an eye layout: the same protocol any local
    /// application uses, so a remote world is judged — granted, refused, made exclusive — by
    /// exactly the rules a local one is. Absent only against a compositor too old to offer it.
    xr: Option<spatiand_xr_v1::SpatiandXrV1>,
    /// For a picture that is shown at another size than its own, or in part: see [`Part`].
    viewporter: Option<wp_viewporter::WpViewporter>,
    pub windows: HashMap<u32, Window>,
    /// Windows whose buffers the compositor has released since the last look.
    released: Vec<(u32, u32)>,
    /// Sizes the compositor has asked for since the last look.
    pub resized: Vec<(u32, i32, i32)>,
    pub closing: Vec<u32>,
    /// **Some window has been put away by the room, or brought back**, since this was last taken
    /// (each window's `away`), or one that was away has closed. The room tells it so in its
    /// toplevel's configure, as it tells every window it puts away (`Spatiand::tell_away`): a host
    /// is then told which of its windows nobody sees, and the phone and the Mac stop capturing
    /// their own while they are away.
    pub away_changed: bool,
    /// What the buddy has done, waiting to be sent to the host, in the order it happened.
    pub input: Vec<Told>,
    /// The session's time for the last event heard, for the ones this end makes up itself --
    /// a release after focus left, a pointer that left -- which have no time of their own.
    last_time: u32,
    /// Which window the pointer is over, so a button knows where it landed.
    pointer_on: Option<u32>,
    /// What it is heard by, and the latest entering of a window, which its picture is set by; and the picture the host has
    /// for it ([`Client::set_cursor`]), with the point of that that points.
    pointer: Option<wl_pointer::WlPointer>,
    entered: u32,
    cursor: Option<(wl_surface::WlSurface, wl_buffer::WlBuffer, (i32, i32))>,
    /// This frame's scroll is a finger's (`axis_source`), not a wheel's.
    scroll_by_finger: bool,
    /// Which window has the keys.
    keyboard_on: Option<u32>,
    /// What is being held down, so it can be let go of when focus leaves.
    ///
    /// A belt to the ordered stream's braces. Wayland says a client may hear no more key
    /// events after a leave, and a key whose release never happens is a key the application
    /// at the other end holds for ever — which for an X11 one means it repeats for ever too.
    held_keys: Vec<(u32, u32)>,
    held_buttons: Vec<(u32, u32)>,
    /// Surfaces by window id, for turning an event's surface back into a window.
    ids: HashMap<wl_surface::WlSurface, u32>,
    /// Format and modifier pairs the compositor says it can import.
    importable: std::collections::HashSet<(u32, u64)>,
}

/// Something to tell the host about what the buddy's hands did.
///
/// One queue for both kinds, because their order is the meaning: the key releases for a window
/// that has lost the keyboard must reach the host before the news of where the keyboard went,
/// or applying them hands the keyboard straight back.
#[derive(Debug, Clone, PartialEq)]
pub enum Told {
    /// Something done to a window, at the session's time for it, in milliseconds.
    Input { window: u32, input: Input, time_ms: u32 },
    /// The keyboard moved to this window, or off every window of this host.
    Focus(Option<u32>),
}

impl Client {
    /// Connect over an already-made socket pair, returning the client and its queue.
    pub fn new(stream: UnixStream) -> Result<(Client, EventQueue<Client>), String> {
        let connection = Connection::from_socket(stream)
            .map_err(|e| format!("could not speak to the compositor: {e}"))?;
        let (globals, queue): (GlobalList, EventQueue<Client>) = registry_queue_init(&connection)
            .map_err(|e| format!("could not read the compositor's globals: {e}"))?;
        let handle = queue.handle();

        let compositor: wl_compositor::WlCompositor = globals
            .bind(&handle, 4..=6, ())
            .map_err(|e| format!("no wl_compositor: {e}"))?;
        let shell: xdg_wm_base::XdgWmBase = globals
            .bind(&handle, 1..=6, ())
            .map_err(|e| format!("no xdg_wm_base: {e}"))?;
        // Version 3 is enough: the parameters interface has not changed, and asking for 4 means
        // handling the feedback objects, which a client that is told what to send does not need.
        // Not on Android, whose pictures go by placeholder: see [`Placeholder`].
        #[cfg(not(any(target_os = "android", target_os = "macos")))]
        let dmabuf: zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1 = globals
            .bind(&handle, 3..=3, ())
            .map_err(|e| format!("no linux-dmabuf, so pictures cannot be shown without a copy: {e}"))?;
        // The seat is how the buddy reaches a remote application at all: what arrives here as
        // ordinary pointer and keyboard events is forwarded to the host, which delivers it to
        // that window. Without it a remote window is a picture that cannot be touched.
        let _seat: wl_seat::WlSeat = globals
            .bind(&handle, 5..=9, ())
            .map_err(|e| format!("no seat, so nothing can be typed or clicked: {e}"))?;

        let shm: wl_shm::WlShm = globals
            .bind(&handle, 1..=2, ())
            .map_err(|e| format!("no wl_shm: {e}"))?;
        let xr: Option<spatiand_xr_v1::SpatiandXrV1> = globals.bind(&handle, 1..=14, ()).ok();
        // To 5 and not 4: `set_frame_pose` is the protocol's fifth version, and bound at 4 it
        // was never sent -- a remote world's picture stood unturned however the head moved.
        // To 14 for `set_beside` ([`Part`]). What the versions between bring this client it
        // has no use for and passes over: it is asked what its windows show (`describe`,
        // since 9) and closes the question unanswered at once, which is saying nothing.
        let viewporter: Option<wp_viewporter::WpViewporter> = globals.bind(&handle, 1..=1, ()).ok();
        if xr.is_none() {
            log::warn!("remote: the compositor offers no spatiand_xr_v1; remote worlds stay windows");
        }

        let client = Client {
            handle,
            compositor,
            shell,
            #[cfg(not(any(target_os = "android", target_os = "macos")))]
            dmabuf,
            shm,
            xr,
            viewporter,
            windows: HashMap::new(),
            released: Vec::new(),
            resized: Vec::new(),
            closing: Vec::new(),
            away_changed: false,
            input: Vec::new(),
            last_time: 0,
            pointer_on: None,
            pointer: None,
            entered: 0,
            cursor: None,
            scroll_by_finger: false,
            keyboard_on: None,
            held_keys: Vec::new(),
            held_buttons: Vec::new(),
            ids: HashMap::new(),
            importable: std::collections::HashSet::new(),
        };
        Ok((client, queue))
    }

    /// The windows the room has put away and shows nowhere, by id, in order.
    pub fn away(&self) -> Vec<u32> {
        let mut away: Vec<u32> = self.windows.iter().filter(|(_, w)| w.away).map(|(id, _)| *id).collect();
        away.sort_unstable();
        away
    }

    /// The number of remote window `id`'s surface on this connection: the compositor's number
    /// for it too, which is how the room tells which host's window it is looking at.
    pub fn surface_id(&self, id: u32) -> Option<u32> {
        self.windows.get(&id).map(|w| wayland_client::Proxy::id(&w.surface).protocol_id())
    }

    /// Open a window for a remote one.
    pub fn open(&mut self, id: u32, app_id: &str, title: &str) {
        let surface = self.compositor.create_surface(&self.handle, ());
        let xdg = self.shell.get_xdg_surface(&surface, &self.handle, id);
        let toplevel = xdg.get_toplevel(&self.handle, id);
        // The application id is what the session keys a controller layout on, so a remote
        // application gets its own layout, per host. See `remote::app_id`.
        toplevel.set_app_id(cut(app_id, STRING_MOST));
        toplevel.set_title(cut(title, STRING_MOST));
        surface.commit();
        self.ids.insert(surface.clone(), id);
        self.windows.insert(
            id,
            Window {
                surface,
                toplevel,
                xdg,
                in_flight: HashMap::new(),
                showing: None,
                next_buffer: 0,
                configured: None,
                first_configured: false,
                away: false,
                away_told: None,
                closed: false,
                xr: None,
                part: None,
                said_size: None,
                told_part: None,
                shown: None,
                viewport: None,
                #[cfg(any(target_os = "android", target_os = "macos"))]
                placeholder: None,
                #[cfg(any(target_os = "android", target_os = "macos"))]
                still: None,
            },
        );
    }

    /// Say what a remote window is in the room and how its two eyes are packed, as its
    /// application has just told its host.
    ///
    /// Claimed through `spatiand_xr_v1`, and committed straight away rather than on the next
    /// picture: a viewer that has just become the world may not send another frame until it
    /// has one worth sending, and the room should change when it said so, not when it next
    /// happens to draw. A claim the compositor refuses comes back as `layer_refused` and is
    /// logged; the window simply stays a window.
    pub fn present(&mut self, id: u32, eyes: spatiand_stream::Eyes, layer: spatiand_stream::Layer) {
        use spatiand_xr_surface_v1::{EyeLayout, Layer};
        let Some(xr) = self.xr.as_ref() else { return };
        let Some(window) = self.windows.get_mut(&id) else { return };
        let surface = window
            .xr
            .get_or_insert_with(|| xr.get_xr_surface(&window.surface, &self.handle, id));
        surface.set_eye_layout(match eyes {
            spatiand_stream::Eyes::Mono => EyeLayout::Mono,
            spatiand_stream::Eyes::SideBySide => EyeLayout::SideBySide,
            spatiand_stream::Eyes::TopBottom => EyeLayout::TopBottom,
        });
        surface.set_layer(match layer {
            spatiand_stream::Layer::Window => Layer::Window,
            spatiand_stream::Layer::Projection => Layer::Projection,
        });
        window.surface.commit();
    }

    /// The head a remote window's next picture was drawn for, in the protocol's frame, so the
    /// compositor turns it by how far the head has moved since. Takes effect with the next commit,
    /// which is the picture's. Only a compositor at version 5 understands it.
    pub fn set_frame_pose(&mut self, id: u32, token: u32, orientation: [f32; 4]) {
        let Some(xr) = self.xr.as_ref() else { return };
        if xr.version() < 5 {
            return;
        }
        let Some(window) = self.windows.get_mut(&id) else { return };
        let surface = window
            .xr
            .get_or_insert_with(|| xr.get_xr_surface(&window.surface, &self.handle, id));
        let [x, y, z, w] = orientation.map(|c| (c * 1e6).round() as i32);
        surface.set_frame_pose(token, x, y, z, w);
    }

    /// **The pointer over this host's windows looks like this**: premultiplied BGRA, and the point of it that points. Set as
    /// every application sets it, and so drawn as theirs is. Of no size, it is the room's own.
    pub fn set_cursor(&mut self, (width, height): (u32, u32), hotspot: (u32, u32), pixels: &[u8]) {
        let was = self.cursor.take();
        let is_one = (1..=1024).contains(&width) && (1..=1024).contains(&height) && pixels.len() == (width * height * 4) as usize;
        if let Some(file) = is_one.then(|| shared_memory(pixels).map_err(|e| log::warn!("remote: no picture for the pointer: {e}")).ok()).flatten() {
            let pool = self.shm.create_pool(file.as_fd(), pixels.len() as i32, &self.handle, ());
            let (w, h) = (width as i32, height as i32);
            let buffer = pool.create_buffer(0, w, h, w * 4, wl_shm::Format::Argb8888, &self.handle, (u32::MAX, u32::MAX));
            pool.destroy();
            let surface = self.compositor.create_surface(&self.handle, ());
            surface.attach(Some(&buffer), 0, 0);
            surface.damage_buffer(0, 0, w, h);
            surface.commit();
            self.cursor = Some((surface, buffer, (hotspot.0.min(width) as i32, hotspot.1.min(height) as i32)));
        }
        self.point();
        if let Some((surface, buffer, _)) = was {
            surface.destroy();
            buffer.destroy();
        }
    }

    /// Have the room show that picture, for as long as the pointer is on a window here.
    fn point(&self) {
        if let Some(pointer) = self.pointer.as_ref().filter(|_| self.pointer_on.is_some()) {
            let (surface, at) = self.cursor.as_ref().map_or((None, (0, 0)), |(surface, _, at)| (Some(surface), *at));
            pointer.set_cursor(self.entered, surface, at.0, at.1);
        }
    }

    /// Say whether a remote window's application draws the pointer over it itself.
    ///
    /// Only a compositor at version 4 understands it; an older one keeps drawing its own
    /// reticle, which is the right thing to fall back to -- a pointer at the wrong depth is
    /// better than none.
    pub fn set_cursor_drawn(&mut self, id: u32, drawn: bool) {
        let Some(xr) = self.xr.as_ref() else { return };
        if xr.version() < 4 {
            return;
        }
        let Some(window) = self.windows.get_mut(&id) else { return };
        let surface = window
            .xr
            .get_or_insert_with(|| xr.get_xr_surface(&window.surface, &self.handle, id));
        surface.set_cursor_drawn(drawn as u32);
        window.surface.commit();
    }

    /// Which part of a window's pictures is the window, and what hangs beside it, from the next
    /// picture shown ([`Client::show`]) on: it is told the surface with that picture, in one
    /// commit, so the window never shows one without the other. `None` is the whole picture.
    pub fn set_part(&mut self, id: u32, part: Option<Part>) {
        if let Some(window) = self.windows.get_mut(&id) {
            window.part = part;
        }
    }

    /// The same of the picture that is shown already.
    pub fn set_part_now(&mut self, id: u32, part: Part) {
        self.set_part(id, Some(part));
        let Some(picture) = self.windows.get(&id).and_then(|window| window.shown) else { return };
        self.tell_part(id, picture);
        if let Some(window) = self.windows.get(&id) {
            window.surface.commit();
        }
    }

    /// The size a window's stream is of, as its host says it (`HostMessage::Stream`): what is
    /// larger in a picture of it is the codec's padding, and is not shown ([`unpadded`]).
    pub fn set_size(&mut self, id: u32, size: (u32, u32)) {
        if let Some(window) = self.windows.get_mut(&id) {
            window.said_size = Some(size);
        }
    }

    /// Tell a window's surface which part of the picture about to be committed is the window
    /// ([`Part`]), if that is not what it was last told. Before the commit, never after.
    fn tell_part(&mut self, id: u32, picture: (u32, u32)) {
        let handle = self.handle.clone();
        let Some(window) = self.windows.get_mut(&id) else { return };
        window.shown = Some(picture);
        let size = unpadded(window.said_size, picture);
        let mut want = match window.part.as_ref().map(|part| part.fitted(picture)) {
            Some(fitted) if fitted != Fitted::whole(picture) => fitted,
            _ => Fitted::unpadded(size, picture),
        };
        // What cannot be said is not half said: a window with something beside it that the
        // room will not show, or a picture's part it cannot be shown by, stays its whole
        // picture, as it was before parts were told.
        let can_beside = self.xr.as_ref().is_some_and(|xr| xr.version() >= 14);
        if (want.viewport.is_some() && self.viewporter.is_none()) || (!want.beside.is_empty() && !can_beside) {
            want = Fitted::whole(picture);
        }
        if window.told_part.as_ref() == Some(&want) || (window.told_part.is_none() && want.is_plain()) {
            return;
        }
        match (want.viewport, self.viewporter.as_ref()) {
            (Some(((x, y, w, h), (aw, ah))), Some(viewporter)) => {
                let viewport = window.viewport.get_or_insert_with(|| viewporter.get_viewport(&window.surface, &handle, ()));
                viewport.set_source(x as f64, y as f64, w as f64, h as f64);
                viewport.set_destination(aw as i32, ah as i32);
            }
            _ => {
                if let Some(viewport) = window.viewport.as_ref() {
                    viewport.set_source(-1.0, -1.0, -1.0, -1.0);
                    viewport.set_destination(-1, -1);
                }
            }
        }
        let (x, y, w, h) = want.inside;
        window.xdg.set_window_geometry(x, y, w, h);
        if let Some(xr) = self.xr.as_ref().filter(|_| can_beside) {
            // Said for every window that is not its whole picture, with nothing beside it too:
            // it is by this that the room takes the window's size from its geometry
            // (`scene::window_size`). A window that never was has no object to say it with.
            let whole = want.inside == (0, 0, want.across.0 as i32, want.across.1 as i32);
            if !want.beside.is_empty() || !whole || window.xr.is_some() {
                let object = window.xr.get_or_insert_with(|| xr.get_xr_surface(&window.surface, &handle, id));
                if want.beside.is_empty() {
                    object.set_beside(None);
                } else {
                    let region = self.compositor.create_region(&handle, ());
                    for (x, y, w, h) in &want.beside {
                        region.add(*x, *y, *w, *h);
                    }
                    object.set_beside(Some(&region));
                    region.destroy();
                }
            }
        }
        if want.beside != window.told_part.as_ref().map(|told| told.beside.clone()).unwrap_or_default() || window.told_part.as_ref().map(|told| told.inside) != Some(want.inside) {
            log::info!(
                "remote window {id}: the window is {}x{} at {},{} of {}x{}, with {} thing(s) beside it",
                w, h, x, y, want.across.0, want.across.1, want.beside.len()
            );
        }
        window.told_part = Some(want);
    }

    /// A window's application renamed it — a browser moving to another page.
    pub fn retitle(&mut self, id: u32, title: &str) {
        if let Some(window) = self.windows.get(&id) {
            window.toplevel.set_title(cut(title, STRING_MOST));
        }
    }

    /// Close every window, as the link to their host goes. The host still has them: they come
    /// back, announced afresh, when the link does.
    pub fn close_all(&mut self) {
        let ids: Vec<u32> = self.windows.keys().copied().collect();
        for id in ids {
            self.close(id);
        }
    }

    /// Queue something done to a window. `time` is the event's own; `None` for one this end
    /// makes up, which is given the time of the last real one.
    fn told(&mut self, window: u32, input: Input, time: Option<u32>) {
        let time_ms = time.unwrap_or(self.last_time);
        self.last_time = time_ms;
        // Where the pointer is, in the picture's pixels, which is what the host counts in: the
        // surface's own, unless its picture is shown at another size ([`Part`]).
        let input = match input {
            Input::Motion { x, y } => {
                let (x, y) = self.windows.get(&window).and_then(|w| w.told_part.as_ref()).map_or((x, y), |part| part.in_picture(x, y));
                Input::Motion { x, y }
            }
            other => other,
        };
        self.input.push(Told::Input {
            window,
            input,
            time_ms,
        });
    }

    /// Let go of every key that is down. Called when focus leaves, because after that the
    /// release will never arrive and the application would hold the key for ever.
    fn let_go_of_keys(&mut self) {
        for (id, code) in std::mem::take(&mut self.held_keys) {
            self.told(
                id,
                Input::Key {
                    code,
                    pressed: false,
                },
                None,
            );
        }
    }

    /// The same for the mouse: an unreleased button is a drag that never ends.
    fn let_go_of_buttons(&mut self) {
        for (id, button) in std::mem::take(&mut self.held_buttons) {
            self.told(
                id,
                Input::Button {
                    button,
                    pressed: false,
                },
                None,
            );
        }
    }

    pub fn close(&mut self, id: u32) {
        // **The keys held in it are let go of on the host**: its windows share one keyboard,
        // which still has them down after the window has gone. A window closed by a shortcut --
        // Command-W from a Mac, sent as Control -- closed with Control held, the room heard no
        // release for a surface it had destroyed, and the host held Control from then on:
        // everything typed into its other windows was a shortcut (2026-11-10, littleotter to
        // deepmagpie). Said against this window's id, which a host lets go of even with the
        // window gone. Its entries must not be left behind either, to be released against
        // whatever wears that id next. Buttons are per window, and go with it.
        let keys: Vec<u32> =
            self.held_keys.iter().filter(|(window, _)| *window == id).map(|(_, code)| *code).collect();
        self.held_keys.retain(|(window, _)| *window != id);
        for code in keys {
            self.told(id, Input::Key { code, pressed: false }, None);
        }
        // Nor is it where the keys go now: its surface is destroyed, so no `leave` comes.
        if self.keyboard_on == Some(id) {
            self.keyboard_on = None;
        }
        self.held_buttons.retain(|(window, _)| *window != id);
        if let Some(window) = self.windows.remove(&id) {
            self.away_changed |= window.away;
            self.ids.remove(&window.surface);
            if let Some(viewport) = window.viewport.as_ref() {
                viewport.destroy();
            }
            window.toplevel.destroy();
            window.xdg.destroy();
            window.surface.destroy();
            // And its buffers, said in so many words. Dropping a proxy does not destroy the
            // object it stands for, so the compositor went on holding every buffer a closed
            // window still had -- and each buffer holds its picture's dmabufs. About eleven
            // descriptors a window, for the life of the connection: a session that opened and
            // closed enough windows ran out of descriptors, and the link to the host went with
            // them ("Too many open files"). A release for one of these that is already on its
            // way finds no window in `reap` and is dropped, which is now all it needs.
            for (buffer, _picture) in window.showing.into_iter().chain(window.in_flight.into_values()) {
                buffer.destroy();
            }
            #[cfg(any(target_os = "android", target_os = "macos"))]
            if let Some(placeholder) = window.placeholder {
                spatiand_video::placeholder::forget(placeholder.token);
                placeholder.buffer.destroy();
            }
        }
    }

    /// Take back the buffers the compositor has finished with.
    ///
    /// **Called every time round the loop, not only when a frame is shown.** Reaping inside
    /// `show` looks equivalent and is not: `show` is skipped while too many buffers are
    /// outstanding, so the count could never come down again. The window froze on its second
    /// frame and every frame after it was dropped — 1759 of them in two seconds, with the
    /// thread spinning — while the picture on the glasses sat still.
    pub fn reap(&mut self) {
        for (window, buffer) in std::mem::take(&mut self.released) {
            if let Some(window) = self.windows.get_mut(&window) {
                if let Some((buffer, _picture)) = window.in_flight.remove(&buffer) {
                    buffer.destroy();
                }
            }
        }
    }

    /// Show a picture on a window.
    #[cfg(not(any(target_os = "android", target_os = "macos")))]
    pub fn show(&mut self, id: u32, picture: Converted) -> Result<(), String> {
        self.reap();
        self.tell_part(id, (picture.width, picture.height));
        let handle = self.handle.clone();
        let dmabuf = self.dmabuf.clone();
        let self_importable = self.importable.clone();
        let Some(window) = self.windows.get_mut(&id) else {
            return Ok(());
        };
        let key = window.next_buffer;
        window.next_buffer = window.next_buffer.wrapping_add(1);

        if window.next_buffer == 1 {
            let known = self_importable.contains(&(picture.fourcc, picture.modifier));
            log::info!(
                "remote window {id}: the compositor {} this format and tiling",
                if known { "understands" } else { "DOES NOT list" }
            );
            // Said once per window: the format and modifier are exactly what a picture that
            // arrives as flat grey turns out to have got wrong.
            let fourcc = picture.fourcc.to_le_bytes();
            log::info!(
                "remote window {id}: {}x{} {} modifier {:#x}, {} plane(s)",
                picture.width,
                picture.height,
                String::from_utf8_lossy(&fourcc),
                picture.modifier,
                picture.planes.len()
            );
            for (i, (_, offset, stride)) in picture.planes.iter().enumerate() {
                log::info!(
                    "remote window {id}: plane {i} offset {offset} stride {stride}                      (a linear {}-wide picture would be {})",
                    picture.width,
                    picture.width * 4
                );
            }
        }
        let params = dmabuf.create_params(&handle, ());
        for (plane, (fd, offset, stride)) in picture.planes.iter().enumerate() {
            // SAFETY: the descriptor belongs to the picture, which is kept alive below for as
            // long as the compositor holds the buffer made from it.
            let fd = unsafe { BorrowedFd::borrow_raw(*fd) };
            params.add(
                fd.as_fd(),
                plane as u32,
                *offset,
                *stride,
                (picture.modifier >> 32) as u32,
                (picture.modifier & 0xffff_ffff) as u32,
            );
        }
        let buffer = params.create_immed(
            picture.width as i32,
            picture.height as i32,
            picture.fourcc,
            zwp_linux_buffer_params_v1::Flags::empty(),
            &handle,
            (id, key),
        );
        params.destroy();

        window.surface.attach(Some(&buffer), 0, 0);
        window.surface.damage_buffer(0, 0, picture.width as i32, picture.height as i32);
        window.surface.commit();
        // What was on screen until a moment ago may go once the compositor lets it go; what is
        // on screen now may not.
        if let Some((old_buffer, old_picture)) = window.showing.take() {
            window
                .in_flight
                .insert(key.wrapping_sub(1), (old_buffer, old_picture));
        }
        window.showing = Some((buffer, picture));
        Ok(())
    }

    /// Show a picture by copying it through shared memory.
    ///
    /// Slow on purpose — a whole picture memcpy'd every frame — and only ever used to answer
    /// one question: is the picture wrong, or is the way it is being handed over wrong? If
    /// this looks right and the dmabuf path does not, the fault is in the handover.
    pub fn show_by_copy(&mut self, id: u32, picture: &Converted) -> Result<(), String> {
        use std::io::Write;
        let pixels = picture
            .to_bgra()
            .map_err(|e| format!("could not read the picture back: {e}"))?;
        let mut file = tempfile()?;
        file.write_all(&pixels)
            .map_err(|e| format!("could not fill a shared buffer: {e}"))?;
        let handle = self.handle.clone();
        let pool = self.shm.create_pool(
            std::os::fd::AsFd::as_fd(&file),
            pixels.len() as i32,
            &handle,
            (),
        );
        let buffer = pool.create_buffer(
            0,
            picture.width as i32,
            picture.height as i32,
            picture.width as i32 * 4,
            wl_shm::Format::Xrgb8888,
            &handle,
            (id, u32::MAX),
        );
        let Some(window) = self.windows.get_mut(&id) else {
            return Ok(());
        };
        window.surface.attach(Some(&buffer), 0, 0);
        window
            .surface
            .damage_buffer(0, 0, picture.width as i32, picture.height as i32);
        window.surface.commit();
        pool.destroy();
        // Leaked deliberately: this path exists to look at one frame, not to run.
        std::mem::forget(buffer);
        std::mem::forget(file);
        Ok(())
    }

    /// Show a picture on a window, on Android: the picture stays in its decoder, and the window
    /// is committed so the compositor draws the newest one. See [`Placeholder`].
    ///
    /// Committed with no damage, so the compositor never re-reads the placeholder's memory:
    /// only a new size, or a new decoder, attaches a new one.
    #[cfg(any(target_os = "android", target_os = "macos"))]
    pub fn show(&mut self, id: u32, picture: Converted) -> Result<(), String> {
        self.reap();
        self.tell_part(id, (picture.width.max(1), picture.height.max(1)));
        let handle = self.handle.clone();
        let shm = self.shm.clone();
        let Some(window) = self.windows.get_mut(&id) else {
            return Ok(());
        };
        let size = (picture.width.max(1), picture.height.max(1));
        let current = window
            .placeholder
            .as_ref()
            .is_some_and(|p| p.size == size && std::sync::Arc::ptr_eq(&p.output, &picture.output));
        if !current {
            let token = spatiand_video::placeholder::register(picture.output.clone());
            let bytes = (size.0 * size.1 * 4) as usize;
            let file = placeholder_memory(bytes, token)?;
            let pool = shm.create_pool(std::os::fd::AsFd::as_fd(&file), bytes as i32, &handle, ());
            let buffer = pool.create_buffer(
                0,
                size.0 as i32,
                size.1 as i32,
                size.0 as i32 * 4,
                wl_shm::Format::Xrgb8888,
                &handle,
                (id, u32::MAX),
            );
            pool.destroy();
            window.surface.attach(Some(&buffer), 0, 0);
            window.surface.damage_buffer(0, 0, size.0 as i32, size.1 as i32);
            log::info!("remote window {id}: pictures of {}x{} by placeholder, token {token}", size.0, size.1);
            if let Some(old) = window.placeholder.replace(Placeholder {
                buffer,
                token,
                size,
                output: picture.output.clone(),
            }) {
                spatiand_video::placeholder::forget(old.token);
                old.buffer.destroy();
            }
        }
        window.surface.commit();
        if let Some(still) = window.still.take() {
            still.destroy();
        }
        Ok(())
    }

    /// Show pixels of this side's own making in place of a window's picture: a still image,
    /// `size` pixels of Xrgb8888 (blue, green, red, unused, in memory). On Android, the note an
    /// app that hides its picture gets (`spatiand-android`'s `apps`). The next [`Client::show`]
    /// puts the picture back.
    #[cfg(any(target_os = "android", target_os = "macos"))]
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub fn show_pixels(&mut self, id: u32, size: (u32, u32), pixels: &[u8]) -> Result<(), String> {
        let handle = self.handle.clone();
        let shm = self.shm.clone();
        let Some(window) = self.windows.get_mut(&id) else {
            return Ok(());
        };
        let bytes = (size.0 * size.1 * 4) as usize;
        if pixels.len() != bytes {
            return Err(format!("{} bytes for a picture of {}x{}", pixels.len(), size.0, size.1));
        }
        let file = shared_memory(pixels)?;
        let pool = shm.create_pool(std::os::fd::AsFd::as_fd(&file), bytes as i32, &handle, ());
        let buffer = pool.create_buffer(
            0,
            size.0 as i32,
            size.1 as i32,
            size.0 as i32 * 4,
            wl_shm::Format::Xrgb8888,
            &handle,
            (id, u32::MAX),
        );
        pool.destroy();
        window.surface.attach(Some(&buffer), 0, 0);
        window.surface.damage_buffer(0, 0, size.0 as i32, size.1 as i32);
        window.surface.commit();
        if let Some(old) = window.placeholder.take() {
            spatiand_video::placeholder::forget(old.token);
            old.buffer.destroy();
        }
        if let Some(old) = window.still.replace(buffer) {
            old.destroy();
        }
        Ok(())
    }

    /// Show a buffer described by hand, without a `Converted` behind it.
    ///
    /// Only for finding out what the compositor can and cannot import — the picture is not
    /// kept alive afterwards, so this is a diagnostic and not a path to use.
    #[cfg(not(any(target_os = "android", target_os = "macos")))]
    pub fn show_raw(
        &mut self,
        id: u32,
        width: u32,
        height: u32,
        fourcc: u32,
        modifier: u64,
        planes: &[(std::os::fd::RawFd, u32, u32)],
    ) -> Result<(), String> {
        let handle = self.handle.clone();
        let dmabuf = self.dmabuf.clone();
        let Some(window) = self.windows.get_mut(&id) else {
            return Ok(());
        };
        let params = dmabuf.create_params(&handle, ());
        for (plane, (fd, offset, stride)) in planes.iter().enumerate() {
            let fd = unsafe { BorrowedFd::borrow_raw(*fd) };
            params.add(
                fd.as_fd(),
                plane as u32,
                *offset,
                *stride,
                (modifier >> 32) as u32,
                (modifier & 0xffff_ffff) as u32,
            );
        }
        let buffer = params.create_immed(
            width as i32,
            height as i32,
            fourcc,
            zwp_linux_buffer_params_v1::Flags::empty(),
            &handle,
            (id, u32::MAX),
        );
        params.destroy();
        window.surface.attach(Some(&buffer), 0, 0);
        window.surface.damage_buffer(0, 0, width as i32, height as i32);
        window.surface.commit();
        log::info!(
            "remote window {id}: handed over {width}x{height} {} modifier {modifier:#x}, {} plane(s), unconverted",
            String::from_utf8_lossy(&fourcc.to_le_bytes()),
            planes.len()
        );
        Ok(())
    }

    /// Android has no dmabufs to hand over by hand.
    #[cfg(any(target_os = "android", target_os = "macos"))]
    pub fn show_raw(
        &mut self,
        id: u32,
        _width: u32,
        _height: u32,
        _fourcc: u32,
        _modifier: u64,
        _planes: &[(std::os::fd::RawFd, u32, u32)],
    ) -> Result<(), String> {
        Err(format!("remote window {id}: no raw handover on Android"))
    }

    /// How many buffers this window is waiting to get back, including the one on screen.
    ///
    /// The answer is the whole flow control: while the compositor is holding several, sending
    /// it more only builds a queue of pictures that will be stale by the time they are shown.
    pub fn in_flight(&self, id: u32) -> usize {
        self.windows
            .get(&id)
            .map_or(0, |w| w.in_flight.len() + usize::from(w.showing.is_some()))
    }

}

/// Talk to the compositor: send what is pending, take what has arrived.
///
/// Never blocks. A remote thread has a network to attend to as well, and the two are polled in
/// turn rather than either waiting on the other.
pub fn pump(client: &mut Client, queue: &mut EventQueue<Client>) -> Result<(), String> {
    client.reap();
    queue
        .flush()
        .map_err(|e| format!("could not send to the compositor: {e}"))?;
    if let Some(guard) = queue.prepare_read() {
        match guard.read() {
            Ok(_) => {}
            Err(wayland_client::backend::WaylandError::Io(e))
                if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(format!("lost the compositor: {e}")),
        }
    }
    queue
        .dispatch_pending(client)
        .map_err(|e| format!("could not read the compositor: {e}"))?;
    // Again, because dispatching is what delivered the releases in the first place.
    client.reap();
    Ok(())
}

// --- events ---

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Client {
    fn event(
        _state: &mut Self,
        _registry: &wl_registry::WlRegistry,
        _event: wl_registry::Event,
        _data: &GlobalListContents,
        _connection: &Connection,
        _handle: &QueueHandle<Self>,
    ) {
    }
}

wayland_client::delegate_noop!(Client: wp_viewporter::WpViewporter);
wayland_client::delegate_noop!(Client: wp_viewport::WpViewport);
wayland_client::delegate_noop!(Client: wl_region::WlRegion);

impl Dispatch<spatiand_xr_v1::SpatiandXrV1, ()> for Client {
    fn event(
        _: &mut Self,
        _: &spatiand_xr_v1::SpatiandXrV1,
        _: spatiand_xr_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // Nothing the global says is for this client: whether the buddy sees one picture or
        // two, and that their hands stirred, are for applications that draw.
    }
}

impl Dispatch<spatiand_xr_surface_v1::SpatiandXrSurfaceV1, u32> for Client {
    fn event(
        _: &mut Self,
        _: &spatiand_xr_surface_v1::SpatiandXrSurfaceV1,
        event: spatiand_xr_surface_v1::Event,
        id: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // Said out loud, because the buddy's only other evidence is a world that stayed a
        // window, which looks exactly like the application never having asked.
        match event {
            spatiand_xr_surface_v1::Event::LayerRefused { layer, reason } => {
                log::warn!("remote: window {id} was refused {layer:?}: {reason}");
            }
            spatiand_xr_surface_v1::Event::LayerLost { layer } => {
                log::info!("remote: window {id} lost {layer:?} and is a window again");
            }
            _ => {}
        }
    }
}

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for Client {
    fn event(
        _state: &mut Self,
        shell: &xdg_wm_base::XdgWmBase,
        event: xdg_wm_base::Event,
        _data: &(),
        _connection: &Connection,
        _handle: &QueueHandle<Self>,
    ) {
        // Answering this is what proves a client is alive. A compositor that gets no reply is
        // entitled to assume the client has hung and close it.
        if let xdg_wm_base::Event::Ping { serial } = event {
            shell.pong(serial);
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, u32> for Client {
    fn event(
        state: &mut Self,
        surface: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        id: &u32,
        _connection: &Connection,
        _handle: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            surface.ack_configure(serial);
            if let Some(window) = state.windows.get_mut(id) {
                if let Some(away) = window.away_told.take() {
                    if away != window.away {
                        window.away = away;
                        state.away_changed = true;
                    }
                }
                let first = !std::mem::replace(&mut window.first_configured, true);
                if let Some((width, height)) = window.configured.take() {
                    // Only now is it settled, so this is where the host is told -- unless it
                    // is the compositor's opening suggestion, which the buddy never asked for.
                    if !first {
                        state.resized.push((*id, width, height));
                    }
                }
            }
        }
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, u32> for Client {
    fn event(
        state: &mut Self,
        _toplevel: &xdg_toplevel::XdgToplevel,
        event: xdg_toplevel::Event,
        id: &u32,
        _connection: &Connection,
        _handle: &QueueHandle<Self>,
    ) {
        match event {
            xdg_toplevel::Event::Configure { width, height, states } => {
                if let Some(window) = state.windows.get_mut(id) {
                    if width > 0 && height > 0 {
                        window.configured = Some((width, height));
                    }
                    window.away_told = Some(suspended(&states));
                }
            }
            xdg_toplevel::Event::Close => {
                if let Some(window) = state.windows.get_mut(id) {
                    window.closed = true;
                }
                state.closing.push(*id);
            }
            _ => {}
        }
    }
}

/// Whether a toplevel's configure says `suspended`: its states, each a 32-bit number.
fn suspended(states: &[u8]) -> bool {
    states.chunks_exact(4).any(|n| u32::from_ne_bytes([n[0], n[1], n[2], n[3]]) == xdg_toplevel::State::Suspended as u32)
}

impl Dispatch<wl_buffer::WlBuffer, (u32, u32)> for Client {
    fn event(
        state: &mut Self,
        _buffer: &wl_buffer::WlBuffer,
        event: wl_buffer::Event,
        &(window, key): &(u32, u32),
        _connection: &Connection,
        _handle: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event {
            state.released.push((window, key));
        }
    }
}

macro_rules! ignore {
    ($($interface:path => $data:ty),* $(,)?) => {
        $(impl Dispatch<$interface, $data> for Client {
            fn event(
                _state: &mut Self,
                _proxy: &$interface,
                _event: <$interface as Proxy>::Event,
                _data: &$data,
                _connection: &Connection,
                _handle: &QueueHandle<Self>,
            ) {
            }
        })*
    };
}

ignore! {
    wl_shm::WlShm => (),
    wl_shm_pool::WlShmPool => (),
    wl_compositor::WlCompositor => (),
    wl_surface::WlSurface => (),
    zwp_linux_buffer_params_v1::ZwpLinuxBufferParamsV1 => (),
}

impl Dispatch<zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1, ()> for Client {
    fn event(
        state: &mut Self,
        _dmabuf: &zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
        event: zwp_linux_dmabuf_v1::Event,
        _data: &(),
        _connection: &Connection,
        _handle: &QueueHandle<Self>,
    ) {
        // What the compositor can actually import. Worth collecting rather than assuming: a
        // buffer in a format or tiling it does not support is not refused, it is drawn wrong.
        if let zwp_linux_dmabuf_v1::Event::Modifier {
            format,
            modifier_hi,
            modifier_lo,
        } = event
        {
            let modifier = ((modifier_hi as u64) << 32) | modifier_lo as u64;
            state.importable.insert((format, modifier));
        }
    }
}

/// Memory to share with the compositor, holding `pixels`.
fn shared_memory(pixels: &[u8]) -> Result<std::fs::File, String> {
    use std::io::{Seek, Write};
    #[cfg(target_os = "android")]
    let mut file = {
        use std::os::fd::FromRawFd;
        let fd = unsafe { libc::memfd_create(c"spatiand-still".as_ptr(), libc::MFD_CLOEXEC) };
        if fd < 0 {
            return Err(format!("could not make shared memory: {}", std::io::Error::last_os_error()));
        }
        unsafe { std::fs::File::from_raw_fd(fd) }
    };
    #[cfg(not(target_os = "android"))]
    let mut file = tempfile()?;
    file.write_all(pixels)
        .and_then(|_| file.rewind())
        .map_err(|e| format!("could not fill shared memory: {e}"))?;
    Ok(file)
}

/// A placeholder's memory: `bytes` of zeroes, except its magic and token at the start.
#[cfg(any(target_os = "android", target_os = "macos"))]
fn placeholder_memory(bytes: usize, token: u32) -> Result<std::fs::File, String> {
    use std::io::{Seek, Write};
    use std::os::fd::FromRawFd;
    // An app has no writable temporary directory to make one in, so it is anonymous memory.
    #[cfg(target_os = "android")]
    let mut file = {
        let fd = unsafe { libc::memfd_create(c"spatiand-placeholder".as_ptr(), libc::MFD_CLOEXEC) };
        if fd < 0 {
            return Err(format!("could not make a placeholder: {}", std::io::Error::last_os_error()));
        }
        unsafe { std::fs::File::from_raw_fd(fd) }
    };
    // The Mac has no anonymous memory with a descriptor, and does have a temporary directory.
    #[cfg(not(target_os = "android"))]
    let mut file = tempfile()?;
    file.set_len(bytes as u64)
        .map_err(|e| format!("could not size a placeholder: {e}"))?;
    let mut head = spatiand_video::placeholder::PLACEHOLDER_MAGIC.to_le_bytes().to_vec();
    head.extend_from_slice(&token.to_le_bytes());
    file.write_all(&head)
        .and_then(|_| file.rewind())
        .map_err(|e| format!("could not mark a placeholder: {e}"))?;
    Ok(file)
}

/// A file in memory to share with the compositor.
fn tempfile() -> Result<std::fs::File, String> {
    // One name each: two hosts' threads making one at the same moment were given the same
    // file, and one window then carried the other's.
    static MADE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let path = std::env::temp_dir().join(format!(
        "spatiand-remote-{}-{}",
        std::process::id(),
        MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(&path)
        .map_err(|e| format!("could not make a shared buffer: {e}"))?;
    let _ = std::fs::remove_file(&path);
    Ok(file)
}

impl Dispatch<zwp_linux_dmabuf_feedback_v1::ZwpLinuxDmabufFeedbackV1, ()> for Client {
    fn event(
        _state: &mut Self,
        _feedback: &zwp_linux_dmabuf_feedback_v1::ZwpLinuxDmabufFeedbackV1,
        _event: zwp_linux_dmabuf_feedback_v1::Event,
        _data: &(),
        _connection: &Connection,
        _handle: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for Client {
    fn event(
        state: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _data: &(),
        _connection: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: wayland_client::WEnum::Value(capabilities),
        } = event
        {
            if capabilities.contains(wl_seat::Capability::Pointer) {
                state.pointer = Some(seat.get_pointer(handle, ()));
            }
            if capabilities.contains(wl_seat::Capability::Keyboard) {
                seat.get_keyboard(handle, ());
            }
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for Client {
    fn event(
        state: &mut Self,
        _pointer: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _data: &(),
        _connection: &Connection,
        _handle: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Enter {
                serial,
                surface,
                surface_x,
                surface_y,
            } => {
                state.pointer_on = state.ids.get(&surface).copied();
                state.entered = serial;
                state.point();
                if let Some(id) = state.pointer_on {
                    state.told(
                        id,
                        Input::Motion {
                            x: surface_x,
                            y: surface_y,
                        },
                        None,
                    );
                }
            }
            wl_pointer::Event::Leave { .. } => {
                state.let_go_of_buttons();
                if let Some(id) = state.pointer_on.take() {
                    state.told(id, Input::Leave, None);
                }
            }
            wl_pointer::Event::Motion {
                time,
                surface_x,
                surface_y,
            } => {
                if let Some(id) = state.pointer_on {
                    state.told(
                        id,
                        Input::Motion {
                            x: surface_x,
                            y: surface_y,
                        },
                        Some(time),
                    );
                }
            }
            wl_pointer::Event::Button {
                button,
                state: pressed,
                time,
                ..
            } => {
                if let Some(id) = state.pointer_on {
                    let pressed = matches!(
                        pressed,
                        wayland_client::WEnum::Value(wl_pointer::ButtonState::Pressed)
                    );
                    state.held_buttons.retain(|held| *held != (id, button));
                    if pressed {
                        state.held_buttons.push((id, button));
                    }
                    state.told(id, Input::Button { button, pressed }, Some(time));
                }
            }
            wl_pointer::Event::Axis { axis, value, time } => {
                if let Some(id) = state.pointer_on {
                    let (horizontal, vertical) = match axis {
                        wayland_client::WEnum::Value(wl_pointer::Axis::HorizontalScroll) => {
                            (value, 0.0)
                        }
                        _ => (0.0, value),
                    };
                    let input = if state.scroll_by_finger {
                        Input::FingerScroll { horizontal, vertical }
                    } else {
                        Input::Scroll { horizontal, vertical }
                    };
                    state.told(id, input, Some(time));
                }
            }
            wl_pointer::Event::AxisSource { axis_source } => {
                state.scroll_by_finger = matches!(
                    axis_source,
                    wayland_client::WEnum::Value(wl_pointer::AxisSource::Finger | wl_pointer::AxisSource::Continuous)
                );
            }
            wl_pointer::Event::AxisStop { time, .. } => {
                // Both axes stop in one frame: told once.
                if let (Some(id), true) = (state.pointer_on, state.scroll_by_finger) {
                    state.told(id, Input::ScrollStop, Some(time));
                    state.scroll_by_finger = false;
                }
            }
            wl_pointer::Event::Frame => state.scroll_by_finger = false,
            _ => {}
        }
    }
}

/// The modifier keys among those `wl_keyboard.enter` says are down (evdev codes, four bytes
/// each): Ctrl, Shift, Alt and Meta of either side. Only those: any other key held as the
/// keyboard arrives -- the Enter that opened the window -- was pressed for whatever had the keys
/// before and would be typed into this one, and Caps Lock pressed again would turn over.
fn held_modifiers(keys: &[u8]) -> Vec<u32> {
    const MODIFIERS: [u32; 8] = [29, 97, 42, 54, 56, 100, 125, 126];
    keys.chunks_exact(4)
        .map(|code| u32::from_ne_bytes([code[0], code[1], code[2], code[3]]))
        .filter(|code| MODIFIERS.contains(code))
        .collect()
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for Client {
    fn event(
        state: &mut Self,
        _keyboard: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _data: &(),
        _connection: &Connection,
        _handle: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Enter { surface, keys, .. } => {
                state.keyboard_on = state.ids.get(&surface).copied();
                // Said now, not with the first key. The host used to move its focus when a key
                // arrived, which made that key the moment of the switch -- and an application
                // not yet made the active window ignores a shortcut. Qt does: the first
                // Ctrl+Shift+V in a terminal on the host, after turning to it, pasted nothing.
                if let Some(id) = state.keyboard_on {
                    state.input.push(Told::Focus(Some(id)));
                    // A modifier already held as the keyboard arrives is pressed there too: the
                    // host has one keyboard, which let go of everything when the last window
                    // lost the keys (or never had this key), and the V of a Ctrl+V begun before
                    // the move would arrive bare. Its release comes as any key's does.
                    for code in held_modifiers(&keys) {
                        state.held_keys.retain(|held| *held != (id, code));
                        state.held_keys.push((id, code));
                        state.told(id, Input::Key { code, pressed: true }, None);
                    }
                }
            }
            wl_keyboard::Event::Leave { .. } => {
                state.let_go_of_keys();
                if state.keyboard_on.take().is_some() {
                    state.input.push(Told::Focus(None));
                }
            }
            wl_keyboard::Event::Key {
                key,
                state: pressed,
                time,
                serial,
            } => {
                // A character with no key of its own, which the room typed on a spare one
                // (`crate::typed_text`): passed on as the character, the key itself not at all --
                // its code means nothing to a host, a Mac or a phone.
                if let Some((character, press)) = crate::typed_text::character(serial) {
                    if let (true, Some(id)) = (press, state.keyboard_on) {
                        state.told(id, Input::Text { character }, Some(time));
                    }
                    return;
                }
                // A spare key that stands for a character, whose serial is not known: never
                // passed on as the key -- a Mac would press F13, a host Henkan. (A real F13 is
                // given its own meaning back before it is pressed, `typed_text::real_key`, and
                // so is passed on.)
                if crate::typed_text::spare_in_use(key) {
                    return;
                }
                if let Some(id) = state.keyboard_on {
                    let pressed = matches!(
                        pressed,
                        wayland_client::WEnum::Value(wl_keyboard::KeyState::Pressed)
                    );
                    state.held_keys.retain(|held| *held != (id, key));
                    if pressed {
                        state.held_keys.push((id, key));
                    }
                    state.told(
                        id,
                        Input::Key {
                            // `wl_keyboard.key` is already an evdev code, which is what the
                            // wire carries.
                            code: key,
                            pressed,
                        },
                        Some(time),
                    );
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{cut, held_modifiers, unpadded, Fitted, Part, Parts};

    /// What is cut fits, is cut between two characters as they are seen, and says that it was.
    #[test]
    fn a_string_is_cut_between_two_characters() {
        assert_eq!(cut("", 10), "");
        assert_eq!(cut("0123456789", 10), "0123456789");
        assert_eq!(cut("0123456789a", 10), "0123456\u{2026}");
        assert_eq!(cut("01\0234\056789\0", 10), "0123456789", "what is left out is not counted");
        // In the middle of a character of three bytes, or of four.
        assert_eq!(cut("012345\u{8a9e}678", 10), "012345\u{2026}");
        assert_eq!(cut("01234\u{1f600}678", 10), "01234\u{2026}");
        // Not an e without its accent, a family without its child, nor a hand without its colour.
        assert_eq!(cut("012345e\u{301}678", 10), "012345\u{2026}");
        assert_eq!(cut("01\u{1f469}\u{200d}\u{1f467}678", 12), "01\u{2026}");
        assert_eq!(cut("012\u{1f44b}\u{1f3fd}6789", 11), "012\u{2026}");
        // No space before the ellipsis; and a pile of accents without an end is cut in it.
        assert_eq!(cut("01234  789a", 10), "01234\u{2026}");
        let piled = format!("e{}", "\u{301}".repeat(5000));
        assert!(matches!(cut(&piled, 1000).len(), 990..=1000));
        for most in 0..12 {
            assert!(cut("0\u{8a9e}\u{1f600}\u{301}56789abc", most).len() <= most.max(3));
        }
    }

    /// A window with a card hung below it, as a Mac host says it: the window keeps its size,
    /// the card is beside it, and the pointer is told where it always was.
    #[test]
    fn a_part_fits_its_picture_and_no_other() {
        let part = Part { source: (0, 0, 1472, 1318), across: (1472, 1318), inside: (0, 0, 1472, 913), beside: vec![(900, 880, 420, 438)] };
        let fitted = part.fitted((1472, 1318));
        assert_eq!(fitted, Fitted { viewport: None, across: (1472, 1318), inside: (0, 0, 1472, 913), beside: vec![(900, 880, 420, 438)] });
        assert!(!fitted.is_plain());
        assert_eq!(fitted.in_picture(1000.0, 1200.0), (1000.0, 1200.0));
        // Said for another picture than the one in hand (the size before, or after): that
        // picture is the window, whole, as it always was.
        assert_eq!(part.fitted((1472, 913)), Fitted::whole((1472, 913)));
        assert!(Fitted::whole((1472, 913)).is_plain());
        // Nothing to show is nothing said.
        assert_eq!(Part::default().fitted((800, 600)), Fitted::whole((800, 600)));
        assert_eq!(Part { across: (40000, 600), ..part.clone() }.fitted((1472, 1318)), Fitted::whole((1472, 1318)));
    }

    /// What is said of a picture is told with it, and at once where the picture was here first.
    #[test]
    fn a_part_is_told_with_its_picture_whichever_comes_first() {
        let part = |n: u32| Part { across: (n, n), ..Part::default() };
        let mut parts = Parts::default();
        assert_eq!(parts.said(20, part(1)), None, "its picture is to come");
        assert_eq!(parts.with(10), None, "one from before it");
        assert_eq!(parts.with(20), Some(part(1)));
        assert_eq!(parts.with(30), None, "told already");
        assert_eq!(parts.said(30, part(2)), Some(part(2)), "its picture is shown");
        // Of two said since, the newest that is not of a later picture.
        assert_eq!([parts.said(40, part(3)), parts.said(50, part(4)), parts.said(60, part(5))], [None, None, None]);
        assert_eq!(parts.with(55), Some(part(4)));
        assert_eq!(parts.with(60), Some(part(5)));
    }

    /// While the capture is being made to fit: the window and the card squeezed into a picture
    /// of the window's size, shown at the size they are, so the window does not shrink for it;
    /// and the window by itself in the corner of a picture still the size of both.
    #[test]
    fn a_squeezed_picture_is_shown_at_its_size_and_pointed_at_in_its_pixels() {
        // 1472x1318 squeezed to fit 1472x913: 1020x913 of the picture.
        let part = Part { source: (0, 0, 1020, 913), across: (1472, 1318), inside: (0, 0, 1472, 913), beside: vec![(900, 880, 420, 438)] };
        let fitted = part.fitted((1472, 913));
        assert_eq!(fitted.viewport, Some(((0, 0, 1020, 913), (1472, 1318))));
        assert_eq!((fitted.across, fitted.inside), ((1472, 1318), (0, 0, 1472, 913)));
        let (x, y) = fitted.in_picture(1472.0, 1318.0);
        assert!((x - 1020.0).abs() < 1e-9 && (y - 913.0).abs() < 1e-9);
        // The window alone, in the corner of a picture of 1472x1318.
        let alone = Part { source: (0, 0, 1472, 913), across: (1472, 913), inside: (0, 0, 1472, 913), beside: vec![] };
        let fitted = alone.fitted((1472, 1318));
        assert_eq!(fitted.viewport, Some(((0, 0, 1472, 913), (1472, 913))));
        assert_eq!(fitted.inside, (0, 0, 1472, 913));
        assert_eq!(fitted.in_picture(700.0, 400.0), (700.0, 400.0));
    }

    /// What is said is cut to the surface, and a window with nothing of it there is all of it.
    #[test]
    fn a_part_is_cut_to_its_surface() {
        let part = Part { source: (0, 0, 1700, 1000), across: (1700, 1000), inside: (228, 87, 1472, 913), beside: vec![(-20, -5, 320, 405), (1690, 990, 50, 50), (2000, 0, 5, 5), (0, 0, 0, 9)] };
        let fitted = part.fitted((1700, 1000));
        assert_eq!(fitted.inside, (228, 87, 1472, 913));
        assert_eq!(fitted.beside, vec![(0, 0, 300, 400), (1690, 990, 10, 10)]);
        let lost = Part { inside: (5000, 5000, 10, 10), ..part };
        assert_eq!(lost.fitted((1700, 1000)).inside, (0, 0, 1700, 1000));
    }

    /// A stream's picture is as large as its host said it is, whatever its codec padded it to.
    #[test]
    fn a_picture_padded_by_its_codec_is_shown_at_the_size_its_host_said() {
        // As a Radeon pads HEVC, to 64 across and 16 down; and an odd size, which no stream can say.
        for (said, picture) in [((1000, 600), (1024, 608)), ((1366, 768), (1408, 768)), ((1200, 700), (1216, 704)), ((1001, 601), (1002, 602))]
            .into_iter()
            // And as a Linux host draws a window smaller than any picture of its encoder's, in the corner of the least there is:
            // H.264's as it is, HEVC's padded as well. A narrow panel, a tooltip's size, a line of a bar.
            .chain([((80, 64), (144, 128)), ((80, 64), (192, 128)), ((24, 24), (192, 128)), ((60, 900), (192, 912)), ((900, 40), (960, 128))])
        {
            assert_eq!(unpadded(Some(said), picture), said);
            let fitted = Fitted::unpadded(said, picture);
            assert_eq!(fitted.viewport, Some(((0, 0, said.0, said.1), said)));
            assert_eq!((fitted.across, fitted.inside), (said, (0, 0, said.0 as i32, said.1 as i32)));
            assert!(!fitted.is_plain() && fitted.beside.is_empty());
            assert_eq!(fitted.in_picture(700.0, 400.0), (700.0, 400.0));
        }
        // Not padded: nothing to say, as before.
        assert_eq!(unpadded(Some((1280, 720)), (1280, 720)), (1280, 720));
        assert!(Fitted::unpadded((1280, 720), (1280, 720)).is_plain());
        // Nothing said, or said of another size than this picture's: the picture is what there is.
        for said in [None, Some((0, 0)), Some((1280, 720)), Some((900, 600)), Some((960, 600)), Some((80, 64)), Some((1000, 64))] {
            assert_eq!(unpadded(said, (1024, 608)), (1024, 608), "{said:?}");
        }
        assert_eq!(unpadded(Some((150, 100)), (144, 128)), (144, 128));
    }

    /// Of the keys down as the keyboard arrives, the host is told the modifiers and no others.
    #[test]
    fn only_modifiers_held_on_enter_are_pressed() {
        // Left Ctrl, Enter, right Shift, Caps Lock, V.
        let keys: Vec<u8> = [29u32, 28, 54, 58, 47].iter().flat_map(|code| code.to_ne_bytes()).collect();
        assert_eq!(held_modifiers(&keys), vec![29, 54]);
        assert!(held_modifiers(&[]).is_empty());
        // A torn array (never sent, but not ours to trust) is read as far as it is whole.
        assert_eq!(held_modifiers(&keys[..6]), vec![29]);
    }
}
