//! `spatiand_xr_v1`: how an application says what it is in the world.
//!
//! The protocol lives in `crates/spatiand-proto/protocol/spatiand-xr-v1.xml` and that file is
//! the specification — this one only implements it. Read the XML first; the reasoning is
//! there, not here.
//!
//! What this module holds is the compositor half: the global, the per-surface state, and the
//! rule that state takes effect on commit and not before.
//!
//! ## Why the state is stored on the surface
//!
//! Not in a map keyed by the object, which was the obvious thing. A surface can outlive the
//! `spatiand_xr_surface_v1` that configured it, a client may destroy the extension object
//! while keeping the window, and the renderer has a `wl_surface` in its hand and nothing else.
//! Putting the state in the surface's own `data_map` means it is found by whoever has the
//! surface, which is the only party who ever needs it.

use std::sync::Mutex;

use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
};
use smithay::wayland::compositor::with_states;

use spatiand_proto::server::spatiand_xr_surface_v1::{
    self, EyeLayout as WireLayout, Layer as WireLayer, ResizeAnchor as WireAnchor,
};
use spatiand_proto::server::spatiand_xr_embed_v1::{self, SpatiandXrEmbedV1};
use spatiand_proto::server::spatiand_xr_v1::{self, SpatiandXrV1};
use spatiand_proto::server::spatiand_xr_pose_channel_v1::{self, SpatiandXrPoseChannelV1};

use crate::state::Spatiand;

/// How the two eyes' views are packed into one buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EyeLayout {
    #[default]
    Mono,
    SideBySide,
    TopBottom,
}

/// Which edge of a surface stays put when its shape changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ResizeAnchor {
    #[default]
    Centre,
    Top,
    Bottom,
}

impl ResizeAnchor {
    /// Which way the centre moves, per unit of height gained.
    ///
    /// Gaining height h with the bottom pinned means the centre rises by h/2; with the top
    /// pinned it falls by the same. Centre pins neither and moves nothing.
    pub fn drift(&self) -> f64 {
        match self {
            ResizeAnchor::Centre => 0.0,
            ResizeAnchor::Bottom => 0.5,
            ResizeAnchor::Top => -0.5,
        }
    }
}

/// What a surface is in the world.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Layer {
    #[default]
    Window,
    HeadLocked,
    Projection,
    Equirect180,
    Equirect360,
}

/// Everything `spatiand_xr_v1` says about one surface.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct XrState {
    pub layout: EyeLayout,
    pub swapped: bool,
    pub layer: Layer,
    pub yaw_offset_urad: i32,
    /// Which way the buddy was facing when this surface became the room, in microradians.
    ///
    /// Not something a client sets or sees. An immersive layer arrives centred on the buddy,
    /// the way a new window does, and then stays where it was put — so this is captured once
    /// at the moment the layer is claimed and never touched again. See
    /// [`crate::xr::XrState::sky_yaw_urad`].
    pub anchor_yaw_urad: i32,
    /// The client has handed its visibility to the compositor — see [`crate::attention`].
    pub idle_fade: bool,
    /// How long the buddy must be idle before this surface fades, in milliseconds. Zero for
    /// the compositor's own idea, which is what a surface that never said gets.
    pub idle_after_ms: u32,
    /// Which edge stays put when the surface's shape changes.
    pub resize_anchor: ResizeAnchor,
    /// The client draws the pointer over this surface itself, at the depth of whatever is
    /// under it; the compositor draws none there. See `set_cursor_drawn`.
    pub cursor_drawn: bool,
    /// The head's orientation the picture was drawn for, in the protocol's (OpenXR's) frame, if the
    /// client said. See `set_frame_pose`.
    pub frame_orientation: Option<[f32; 4]>,
    /// The number the pose's slot carried, handed back with that picture; zero is none. Nothing
    /// a room that drives the glasses itself draws by -- its slots carry none -- and kept so
    /// that what a client said can be asked for (the control socket's `frame`).
    pub frame_token: u32,
    /// The surface zooms its own content when pinched, and is told of pinches rather than
    /// being resized by them. See `set_pinch_taken`.
    pub pinch_taken: bool,
    /// The surface's own alpha is kept: where it draws nothing, the room shows. See
    /// `set_see_through`.
    pub see_through: bool,
    /// A pad's gesture over this surface is sent both ways at once rather than locked to one.
    /// See `set_scroll_free`.
    pub scroll_free: bool,
    /// The surface is playing something, and a keyboard's media keys are for it. See
    /// `set_media_keys`.
    pub media_keys: bool,
}

impl XrState {
    /// The sub-rectangle of the buffer one eye should sample, as `(u0, u1, v0, v1)`.
    ///
    /// The whole buffer for a mono surface, half of it otherwise. This is the entire rendering
    /// consequence of the protocol: the quad's position, size and orientation are identical
    /// for both eyes, and only the texture coordinates differ. One window, one place in the
    /// room, each eye seeing its own half of it.
    pub fn eye_rect(&self, left_eye: bool) -> [f32; 4] {
        let first = left_eye != self.swapped;
        match self.layout {
            EyeLayout::Mono => [0.0, 1.0, 0.0, 1.0],
            EyeLayout::SideBySide if first => [0.0, 0.5, 0.0, 1.0],
            EyeLayout::SideBySide => [0.5, 1.0, 0.0, 1.0],
            EyeLayout::TopBottom if first => [0.0, 1.0, 0.0, 0.5],
            EyeLayout::TopBottom => [0.0, 1.0, 0.5, 1.0],
        }
    }

    /// This eye's part of the surface, inside whatever part of the buffer the surface is.
    ///
    /// `crop` is [`crop_rect`] of the surface's viewport, or the whole buffer when it has none.
    /// The eye layout is about the *surface's* contents, and a viewport's source rectangle is
    /// what decides which pixels those are -- so a cropped side-by-side surface gives each eye
    /// half of the crop, not half of the buffer with the crop applied afterwards.
    pub fn eye_rect_within(&self, crop: [f32; 4], left_eye: bool) -> [f32; 4] {
        within(crop, self.eye_rect(left_eye))
    }

    /// Whether this surface stays where the buddy put it.
    ///
    /// False only for `head_locked` today, which is the one layer that moves itself. The
    /// backend reads this every frame; the distinction has to be about *placement* rather
    /// than drawing, because a window that follows the head must follow it for the pointer
    /// and for a drag as well as for the pixels.
    // Only the tests ask this now: drawing asks `is_environment`, which is the question that
    // matters there. Kept because "is this a panel the buddy placed" is still a real question.
    #[allow(dead_code)]
    pub fn is_window(&self) -> bool {
        matches!(self.layer, Layer::Window)
    }

    /// Whether this surface has become the room rather than a thing in it.
    ///
    /// Distinct from `!is_window()`, which is also true of a head-locked panel — a head-locked
    /// panel is still a window, it just moves. This one is not a window at all: it has no
    /// frame, cannot be pointed at, cannot be switched to, and must not be counted as one.
    /// A player that is the room always has two surfaces, because the sky takes no input and
    /// something has to stay the transport, so this is the ordinary case for immersive video
    /// rather than an odd one.
    pub fn is_environment(&self) -> bool {
        matches!(self.layer, Layer::Equirect180 | Layer::Equirect360 | Layer::Projection)
    }

    /// Whether this surface is the room drawn by an application that tracks the head itself:
    /// its buffer is what each eye should see, rather than a panorama to be looked around in.
    pub fn is_projection(&self) -> bool {
        matches!(self.layer, Layer::Projection)
    }

    /// Where the image's centre goes, in radians of world yaw.
    ///
    /// The anchor plus whatever the client asked for on top. Two different things are being
    /// added here and keeping them apart is the point:
    ///
    /// * the **anchor** is where the buddy was looking when the layer was claimed, and it
    ///   exists because an immersive layer should arrive in front of the person watching. A
    ///   window does; the sky did not, and a VR180 film has nothing behind you, so facing away
    ///   from world zero when you pressed play put the whole film at your back.
    /// * `set_yaw_offset` is a statement about the *image* — which part of a panorama is the
    ///   interesting part — and presupposes that "forward" already points at image centre.
    ///
    /// Once claimed neither moves. A film that follows the head is not a film.
    pub fn sky_yaw_urad(&self) -> i32 {
        self.anchor_yaw_urad.wrapping_add(self.yaw_offset_urad)
    }
}

/// The state a client has asked for but not yet committed.
#[derive(Debug, Default)]
struct Pending {
    surface: Option<WlSurface>,
    next: XrState,
    /// The place this surface's window said it is the inside of, since the last commit: a
    /// token, or empty for none (`set_embedded`). Not in `XrState`, which is copied every frame.
    embedded: Option<String>,
    /// What the surface said hangs beside its window since the last commit (`set_beside`):
    /// rectangles in its own coordinates, none for nothing. Not in `XrState` either.
    beside: Option<Vec<(i32, i32, i32, i32)>>,
    /// What the surface said its sound is handed over as since the last commit (`set_sound_key`):
    /// a name, or none. Kept apart as well: it is wanted once, when the window arrives.
    sound_key: Option<Option<String>>,
}

/// What a surface said about being the inside of a place since its last commit, taken: the
/// commit handler's to act on (`crate::embed::committed`).
pub fn take_embedded(object: &spatiand_xr_surface_v1::SpatiandXrSurfaceV1) -> Option<String> {
    object.data::<Mutex<Pending>>()?.lock().ok()?.embedded.take()
}

/// A host said something to the window inside its place: told on that window's own object, if
/// it is new enough to be told.
pub fn tell_host_message(surface: &WlSurface, message: String) {
    let object = with_states(surface, |states| states.data_map.get::<Object>().and_then(|o| o.0.lock().ok()?.clone()));
    if let Some(object) = object.filter(|o| o.version() >= 13) {
        object.host_message(message);
    }
}

/// What the surface is currently being drawn as.
#[derive(Debug, Default)]
struct Applied(Mutex<XrState>);

/// The extension object a surface was last committed through: what events about the surface
/// are sent on.
#[derive(Debug, Default)]
struct Object(Mutex<Option<spatiand_xr_surface_v1::SpatiandXrSurfaceV1>>);

/// How many things beside a window are drawn: far more than a window has menus open.
const BESIDE_MOST: usize = 16;

/// What hangs beside a surface's window, as last committed (`set_beside`).
#[derive(Debug, Default)]
struct Beside(Mutex<Vec<(i32, i32, i32, i32)>>);

/// The parts of a surface outside its window that are shown past the window's edge, as
/// `(x, y, width, height)` in the surface's own coordinates: `set_beside`, as committed. None
/// for every surface that never said.
pub fn beside_of(surface: &WlSurface) -> Vec<(i32, i32, i32, i32)> {
    with_states(surface, |states| states.data_map.get::<Beside>().and_then(|b| b.0.lock().ok().map(|b| b.clone()))).unwrap_or_default()
}

/// Whether the surface has ever said what hangs beside its window (`set_beside`, a region or
/// none): one whose window is the part its geometry says, in size too. See
/// [`crate::scene::window_size`].
pub fn says_beside(surface: &WlSurface) -> bool {
    with_states(surface, |states| states.data_map.get::<Beside>().is_some())
}

/// The name a surface's sound is handed to the session with (`set_sound_key`), as committed.
#[derive(Default)]
struct SoundKey(Mutex<Option<String>>);

/// What a surface said its sound is handed over as, if it said.
pub fn sound_key_of(surface: &WlSurface) -> Option<String> {
    with_states(surface, |states| states.data_map.get::<SoundKey>().and_then(|k| k.0.lock().ok()?.clone()))
}

/// Read a surface's committed stereo state.
///
/// `XrState::default()` for a surface nobody has configured, which is a mono window — so the
/// renderer never needs to ask whether a surface has this extension.
pub fn state_of(surface: &WlSurface) -> XrState {
    with_states(surface, |states| {
        states
            .data_map
            .get::<Applied>()
            .and_then(|a| a.0.lock().ok().map(|s| *s))
            .unwrap_or_default()
    })
}

/// Apply whatever a client asked for since its last commit.
///
/// Called from the compositor's commit handler, which is what makes every request here
/// double-buffered in the ordinary Wayland way: a client that changes layout and attaches a
/// buffer in one go gets both at the same frame, and never a frame of one without the other.
pub fn commit(state: &mut Spatiand, surface: &WlSurface, object: &spatiand_xr_surface_v1::SpatiandXrSurfaceV1) {
    let Some(pending) = object.data::<Mutex<Pending>>() else {
        return;
    };
    let Ok(mut pending) = pending.lock() else {
        return;
    };
    let beside = pending.beside.take();
    let sound_key = pending.sound_key.take();
    with_states(surface, |states| {
        // What hangs beside its window, with the picture and the geometry it was said for.
        if let Some(beside) = beside {
            states.data_map.insert_if_missing_threadsafe(Beside::default);
            if let Some(held) = states.data_map.get::<Beside>() {
                if let Ok(mut held) = held.0.lock() {
                    *held = beside;
                }
            }
        }
        if let Some(key) = sound_key {
            states.data_map.insert_if_missing_threadsafe(SoundKey::default);
            if let Some(held) = states.data_map.get::<SoundKey>() {
                if let Ok(mut held) = held.0.lock() {
                    *held = key;
                }
            }
        }
        states.data_map.insert_if_missing_threadsafe(Applied::default);
        if let Some(applied) = states.data_map.get::<Applied>() {
            if let Ok(mut applied) = applied.0.lock() {
                *applied = pending.next;
            }
        }
        states.data_map.insert_if_missing_threadsafe(Object::default);
        if let Some(held) = states.data_map.get::<Object>() {
            if let Ok(mut held) = held.0.lock() {
                *held = Some(object.clone());
            }
        }
    });
    // Leaving the sky for something else gives it back, as it is left.
    if !pending.next.is_environment() && state.sky_owner.as_ref() == Some(surface) {
        state.sky_owner = None;
        log::info!("the environment is free again; its application left it");
    }
}

/// Hand a pinch to the surface if it takes them: `false` when it does not, and the window is
/// to be zoomed as any other is.
pub fn tell_pinch(surface: &WlSurface, scale: f32) -> bool {
    if !state_of(surface).pinch_taken {
        return false;
    }
    let object = with_states(surface, |states| states.data_map.get::<Object>().and_then(|o| o.0.lock().ok()?.clone()));
    match object.filter(|o| o.is_alive() && o.version() >= 6) {
        Some(object) => {
            object.pinch((scale as f64 * 1e6).round() as i32);
            true
        }
        None => false,
    }
}

/// Hand a pinch over a window to the window itself, if it takes them and the pinch is its to
/// take: `false` when not, and the pinch is for the surface the pointer is on, as Wayland's own
/// (`PointerState::pinch`).
///
/// It is not the window's over a page shown in a place of it ([`crate::embed::pointer_inside`]):
/// that page is another application's, and zooms itself. For the backends that offer a pinch
/// to the window the ray is on before the surface under the pointer -- the Mac's and the
/// phone's room, the room of the tests. The Deck's asks the surface under the pointer alone,
/// which over such a page is the page's, and never asked the window around it.
pub fn tell_window_pinch(state: &Spatiand, window: &smithay::desktop::Window, scale: f32) -> bool {
    if crate::embed::pointer_inside(state) {
        return false;
    }
    window.toplevel().map(|t| t.wl_surface().clone()).is_some_and(|surface| tell_pinch(&surface, scale))
}

/// Hand a media key to a surface that said it is playing (`set_media_keys`): `false` when it
/// did not, or cannot be told.
pub fn tell_media_key(surface: &WlSurface, key: u32, pressed: bool) -> bool {
    if !state_of(surface).media_keys {
        return false;
    }
    let object = with_states(surface, |states| states.data_map.get::<Object>().and_then(|o| o.0.lock().ok()?.clone()));
    match object.filter(|o| o.is_alive() && o.version() >= 12) {
        Some(object) => {
            let Ok(key) = spatiand_xr_surface_v1::MediaKey::try_from(key) else { return false };
            object.media_key(key, pressed as u32);
            true
        }
        None => false,
    }
}

/// Ask a surface what it shows (`describe`, since 9): its answer, the JSON it wrote, arrives on
/// the receiver within a second or not at all. `None` for a surface that cannot be asked.
///
/// Read on a thread of its own: a client is under no obligation to answer promptly, and the
/// room's frame does not wait for one.
pub fn ask_description(surface: &WlSurface) -> Option<std::sync::mpsc::Receiver<String>> {
    use std::os::fd::{AsFd, FromRawFd, OwnedFd};
    let object = with_states(surface, |states| states.data_map.get::<Object>().and_then(|o| o.0.lock().ok()?.clone()));
    let object = object.filter(|o| o.is_alive() && o.version() >= 9)?;
    let mut ends = [0i32; 2];
    if unsafe { libc::pipe(ends.as_mut_ptr()) } != 0 {
        return None;
    }
    let (read, write) = unsafe { (OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1])) };
    for fd in [&read, &write] {
        unsafe { libc::fcntl(std::os::fd::AsRawFd::as_raw_fd(fd), libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    object.describe(write.as_fd());
    drop(write);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("describe".into())
        .spawn(move || {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
            let raw = std::os::fd::AsRawFd::as_raw_fd(&read);
            let mut said = Vec::new();
            let mut buffer = [0u8; 16 * 1024];
            loop {
                let left = deadline.saturating_duration_since(std::time::Instant::now()).as_millis() as i32;
                if left <= 0 {
                    break;
                }
                let mut poll = libc::pollfd { fd: raw, events: libc::POLLIN, revents: 0 };
                if unsafe { libc::poll(&mut poll, 1, left) } <= 0 {
                    break;
                }
                let n = unsafe { libc::read(raw, buffer.as_mut_ptr().cast(), buffer.len()) };
                if n <= 0 {
                    break;
                }
                said.extend_from_slice(&buffer[..n as usize]);
                // Far more than a description needs: the rest is not waited for.
                if said.len() > 256 * 1024 {
                    break;
                }
            }
            if !said.is_empty() {
                let _ = tx.send(String::from_utf8_lossy(&said).into_owned());
            }
        })
        .ok()?;
    Some(rx)
}

/// Hand a surface one end of a stream socket to speak for its page over (`page`, since 15), and
/// keep the other: `None` for a surface that cannot be asked -- no extension object, or a client
/// older than 15. `wide` is the access it is told to give (`crate::page::wide`). What is spoken
/// over it is `crate::page`'s.
pub fn open_page(surface: &WlSurface, wide: bool) -> Option<std::os::unix::net::UnixStream> {
    use std::os::fd::AsFd;
    let object = with_states(surface, |states| states.data_map.get::<Object>().and_then(|o| o.0.lock().ok()?.clone()));
    let object = object.filter(|o| o.is_alive() && o.version() >= 15)?;
    // (`pair` makes both ends close-on-exec: neither is a program's the room starts.)
    let (ours, theirs) = std::os::unix::net::UnixStream::pair().ok()?;
    object.page(theirs.as_fd(), if wide { spatiand_xr_surface_v1::PageAccess::Wide } else { spatiand_xr_surface_v1::PageAccess::Narrow });
    Some(ours)
}

/// How visible this surface should be drawn, 0..1.
///
/// One line, because [`crate::attention`] keeps no per-surface state: the answer is a pure
/// function of the shared clock and this surface's own threshold. A surface that never asked
/// to fade is always fully visible, whatever the buddy is doing.
pub fn fade_of(surface: &WlSurface, attention: &crate::attention::Attention) -> f32 {
    let state = state_of(surface);
    if !state.idle_fade {
        return 1.0;
    }
    attention.alpha(crate::attention::idle_after(state.idle_after_ms))
}

/// Forget a surface's stereo state, as though it had never been configured.
pub fn reset(surface: &WlSurface) {
    with_states(surface, |states| {
        if let Some(applied) = states.data_map.get::<Applied>() {
            if let Ok(mut applied) = applied.0.lock() {
                *applied = XrState::default();
            }
        }
    });
}

// --- the global ---

impl GlobalDispatch<SpatiandXrV1, ()> for Spatiand {
    fn bind(
        state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<SpatiandXrV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        let global = data_init.init(resource, ());
        // Said at once, so a client lays itself out for one picture or two before it has
        // drawn anything, and never from a guess.
        if global.version() >= 6 {
            global.display_mode(display_mode(state.display_stereo));
        }
        state.xr_globals.push(global);
    }
}

fn display_mode(stereo: bool) -> spatiand_xr_v1::DisplayMode {
    if stereo {
        spatiand_xr_v1::DisplayMode::Stereo
    } else {
        spatiand_xr_v1::DisplayMode::Flat
    }
}

impl Spatiand {
    /// The backend's word on whether each eye is drawn its own picture, passed on to every
    /// client that can do something about it. Cheap to call every frame: it says nothing
    /// unless the answer changed.
    pub fn set_display_stereo(&mut self, stereo: bool) {
        if std::mem::replace(&mut self.display_stereo, stereo) == stereo {
            return;
        }
        log::info!("clients are told the buddy now sees {}", if stereo { "two pictures" } else { "one picture" });
        for global in &self.xr_globals {
            if global.version() >= 6 {
                global.display_mode(display_mode(stereo));
            }
        }
    }
}

/// The stirs last passed on, and when: `spatiand_xr_v1.hands` is said at most every 120 ms.
static HANDS_TOLD: std::sync::Mutex<(u64, Option<std::time::Instant>)> = std::sync::Mutex::new((0, None));

impl Spatiand {
    /// Tell every client that can hear it that the buddy's hands stirred, if they have since
    /// it was last said. Called with each frame's callbacks.
    pub fn tell_hands(&self) {
        let stirs = self.attention.stirs();
        let Ok(mut told) = HANDS_TOLD.lock() else { return };
        if told.0 == stirs || told.1.is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(120)) {
            return;
        }
        *told = (stirs, Some(std::time::Instant::now()));
        for global in &self.xr_globals {
            if global.version() >= 7 {
                global.hands();
            }
        }
    }
}

/// What answers `spatiand_xr_v1.ask_system` on this platform: set by a backend whose system
/// only the room can ask (Android's, whose PackageManager only the app's Java may reach). It
/// is handed the question and the descriptor to write the answer into, and closes it when
/// done; it is called on the compositor's thread and must not keep it waiting.
type SystemAsker = Box<dyn Fn(String, std::os::fd::OwnedFd) + Send + Sync>;
static SYSTEM_ASKER: std::sync::OnceLock<SystemAsker> = std::sync::OnceLock::new();

/// Answer the clients' `ask_system` with `asker` (once, at start).
#[allow(dead_code)]
pub fn answer_system_with(asker: impl Fn(String, std::os::fd::OwnedFd) + Send + Sync + 'static) {
    let _ = SYSTEM_ASKER.set(Box::new(asker));
}

/// A short answer into a client's descriptor, without waiting: this is the compositor's thread,
/// and a pipe nobody reads would otherwise hold every window. Written whole into a pipe with
/// room, or not at all.
fn answer_at_once(answer: std::os::fd::OwnedFd, reply: &[u8]) {
    use std::os::fd::AsRawFd;
    let fd = answer.as_raw_fd();
    unsafe { libc::fcntl(fd, libc::F_SETFL, libc::fcntl(fd, libc::F_GETFL) | libc::O_NONBLOCK) };
    let mut file = std::fs::File::from(answer);
    let _ = std::io::Write::write_all(&mut file, reply);
}

fn ask_system(json: String, answer: std::os::fd::OwnedFd) {
    match SYSTEM_ASKER.get() {
        Some(asker) => asker(json, answer),
        // Here a client asks the system itself (desktop entries, Launch Services).
        None => answer_at_once(answer, br#"{"error":"Here an application asks the system itself."}"#),
    }
}

impl Dispatch<SpatiandXrV1, ()> for Spatiand {
    fn request(
        state: &mut Self,
        client: &Client,
        resource: &SpatiandXrV1,
        request: spatiand_xr_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            spatiand_xr_v1::Request::GetXrSurface { id, surface } => {
                // One per surface for its lifetime: two objects setting the layout of one
                // surface have no defined resolution, so the protocol makes it an error
                // rather than picking a winner.
                let taken = state.xr_surfaces.iter().any(|(s, _)| *s == surface);
                if taken {
                    resource.post_error(
                        spatiand_xr_v1::Error::SurfaceExists,
                        "this surface already has an xr object",
                    );
                    return;
                }
                let object = data_init.init(
                    id,
                    Mutex::new(Pending {
                        surface: Some(surface.clone()),
                        next: XrState::default(),
                        embedded: None,
                        beside: None,
                        sound_key: None,
                    }),
                );
                state.xr_surfaces.push((surface, object));
            }
            spatiand_xr_v1::Request::GetPoseChannel { id } => {
                let channel = data_init.init(id, ());
                state.pose_clients.push(channel);
                // Answered from the frame loop, which is the only place that knows whether
                // there is a head to track. See `crate::pose`.
                state.pose_channels_to_open = true;
            }
            spatiand_xr_v1::Request::AskSystem { json, answer } => {
                // A link for SpatiMesh, and a page of SpatiMesh's inside a place in the asker's
                // window, are the room's own to open, on every platform; the rest is the
                // system's (`ask_system`).
                let asked = serde_json::from_str::<serde_json::Value>(&json).ok();
                let what = asked.as_ref().and_then(|v| v.get("do")).and_then(|d| d.as_str()).unwrap_or_default().to_string();
                let text = |key: &str| asked.as_ref().and_then(|v| v.get(key)).and_then(|t| t.as_str()).map(str::to_string);
                match what.as_str() {
                    "open_link" => {
                        crate::own::asked_for(state, "SpatiMesh", Some(client));
                        let reply = crate::own::open_link(state, &text("url").unwrap_or_default(), text("profile").as_deref());
                        answer_at_once(answer, reply.as_bytes());
                    }
                    "open_own" => {
                        let args: Option<Vec<String>> = asked
                            .as_ref()
                            .and_then(|v| v.get("args"))
                            .map_or(Some(Vec::new()), |a| a.as_array().and_then(|a| a.iter().map(|a| a.as_str().map(str::to_string)).collect()));
                        let by_assistant = crate::assist::is_the_assistant(client);
                        // (What the assistant shows by itself, nobody asked for: `open_own`.)
                        if !by_assistant {
                            crate::own::asked_for(state, &text("app").unwrap_or_default(), Some(client));
                        }
                        let reply = match args {
                            Some(args) => crate::own::open_own(state, &text("app").unwrap_or_default(), &args, by_assistant),
                            None => serde_json::json!({ "error": "That is not something Spatiand's applications open." }).to_string(),
                        };
                        answer_at_once(answer, reply.as_bytes());
                    }
                    "notify" => {
                        let app = text("app").filter(|a| !a.trim().is_empty()).unwrap_or_else(|| "An application".into());
                        crate::notices::post_own(&app, &text("summary").unwrap_or_default(), &text("body").unwrap_or_default());
                        answer_at_once(answer, br#"{"ok":true}"#);
                    }
                    "open_embedded" => {
                        let reply = crate::own::open_embedded(
                            state,
                            client,
                            &text("token").unwrap_or_default(),
                            &text("url").unwrap_or_default(),
                            text("profile").as_deref(),
                        );
                        answer_at_once(answer, reply.as_bytes());
                    }
                    _ => ask_system(json, answer),
                }
            }
            spatiand_xr_v1::Request::Destroy => {}
            _ => {}
        }
    }

    fn destroyed(
        state: &mut Self,
        _client: smithay::reexports::wayland_server::backend::ClientId,
        resource: &SpatiandXrV1,
        _data: &(),
    ) {
        state.xr_globals.retain(|global| global != resource);
    }
}

impl Dispatch<spatiand_xr_surface_v1::SpatiandXrSurfaceV1, Mutex<Pending>> for Spatiand {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &spatiand_xr_surface_v1::SpatiandXrSurfaceV1,
        request: spatiand_xr_surface_v1::Request,
        data: &Mutex<Pending>,
        _dh: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        let Ok(mut pending) = data.lock() else {
            return;
        };
        match request {
            spatiand_xr_surface_v1::Request::SetEyeLayout { layout } => {
                match layout.into_result() {
                    Ok(WireLayout::Mono) => pending.next.layout = EyeLayout::Mono,
                    Ok(WireLayout::SideBySide) => pending.next.layout = EyeLayout::SideBySide,
                    Ok(WireLayout::TopBottom) => pending.next.layout = EyeLayout::TopBottom,
                    _ => resource.post_error(
                        spatiand_xr_v1::Error::BadLayout,
                        "not an eye layout this version knows",
                    ),
                }
            }
            spatiand_xr_surface_v1::Request::SetEyeSwapped { swapped } => {
                pending.next.swapped = swapped != 0;
            }
            spatiand_xr_surface_v1::Request::SetLayer { layer } => {
                // Kept in the protocol's own type as well as ours: `layer_refused` has to
                // name what was asked for, and a client that asked for two things needs to
                // know which one came back.
                let Ok(wire) = layer.into_result() else {
                    resource.post_error(
                        spatiand_xr_v1::Error::BadLayer,
                        "not a layer this version knows",
                    );
                    return;
                };
                let wanted = match wire {
                    WireLayer::Window => Layer::Window,
                    WireLayer::HeadLocked => Layer::HeadLocked,
                    WireLayer::Projection => Layer::Projection,
                    WireLayer::Equirect180 => Layer::Equirect180,
                    WireLayer::Equirect360 => Layer::Equirect360,
                    _ => {
                        resource.post_error(
                            spatiand_xr_v1::Error::BadLayer,
                            "not a layer this version knows",
                        );
                        return;
                    }
                };
                // Refused rather than half-honoured. A layer that is accepted and then drawn
                // as something else is worse than one that is declined: the client believes
                // it is immersive and lays itself out accordingly.
                //
                // Every refusal leaves through one place below, because a refusal has to be
                // logged as well as sent and two exits meant one of them was silent.
                let surface = pending.surface.clone();
                let mut refused: Option<String> = refusal(wanted).map(String::from);
                if refused.is_none() {
                    // The environment is exclusive: there is one room and it can only be one
                    // thing. Claimed here rather than on commit, because two clients asking
                    // in the same frame must get different answers and a commit is too late
                    // to be one of them. (Given back on commit, as any state: what is drawn is the
                    // room until then. But one that has asked to leave refuses nobody.)
                    // A projection is the room just as a panorama is -- the application's own
                    // eye views instead of a picture wrapped round -- so it shares the one claim.
                    if matches!(wanted, Layer::Equirect180 | Layer::Equirect360 | Layer::Projection) {
                        release_dead_sky(state);
                        match (&state.sky_owner, &surface) {
                            (Some(owner), Some(mine)) if owner != mine && !leaves_sky(state, owner) => {
                                refused =
                                    Some("another application is already the environment".into());
                            }
                            (_, Some(mine)) => {
                                // A *fresh* claim faces the buddy. Re-anchoring on every
                                // request would be wrong twice over: a client switching
                                // between 180 and 360 would have its film jump, and one that
                                // resends the layer each frame -- which nothing forbids --
                                // would have the sky follow its head.
                                if state.sky_owner.as_ref() != Some(mine) {
                                    pending.next.anchor_yaw_urad =
                                        (state.spawn_yaw * 1e6) as i32;
                                    log::info!(
                                        "an application became the environment, centred at \
                                         {:.0} deg",
                                        state.spawn_yaw.to_degrees()
                                    );
                                }
                                state.sky_owner = Some(mine.clone());
                            }
                            (_, None) => {}
                        }
                    }
                }
                if let Some(reason) = refused {
                    // Said here as well as sent. A refusal used to go to the client and
                    // nowhere else, which made "the second application will not take the
                    // room" invisible from the only side that can see both applications --
                    // and cost somebody an afternoon that should have been five minutes.
                    log::info!("layer_refused({}): {reason}", layer_name(wanted));
                    resource.layer_refused(wire, reason);
                    return;
                }
                pending.next.layer = wanted;
            }
            spatiand_xr_surface_v1::Request::SetYawOffset { microradians } => {
                pending.next.yaw_offset_urad = microradians;
            }
            spatiand_xr_surface_v1::Request::SetIdleFade { enable } => {
                pending.next.idle_fade = enable != 0;
            }
            spatiand_xr_surface_v1::Request::SetIdleAfter { milliseconds } => {
                // Held as the client said it and clamped where it is used, so that a
                // compositor changing its mind about what is sensible does not need every
                // client to ask again.
                pending.next.idle_after_ms = milliseconds;
            }
            spatiand_xr_surface_v1::Request::SetResizeAnchor { anchor } => {
                match anchor.into_result() {
                    Ok(WireAnchor::Centre) => pending.next.resize_anchor = ResizeAnchor::Centre,
                    Ok(WireAnchor::Top) => pending.next.resize_anchor = ResizeAnchor::Top,
                    Ok(WireAnchor::Bottom) => pending.next.resize_anchor = ResizeAnchor::Bottom,
                    _ => resource.post_error(
                        spatiand_xr_v1::Error::BadAnchor,
                        "not a resize anchor this version knows",
                    ),
                }
            }
            spatiand_xr_surface_v1::Request::SetCursorDrawn { enable } => {
                pending.next.cursor_drawn = enable != 0;
            }
            spatiand_xr_surface_v1::Request::SetPinchTaken { enable } => {
                pending.next.pinch_taken = enable != 0;
            }
            spatiand_xr_surface_v1::Request::SetSeeThrough { enable } => {
                pending.next.see_through = enable != 0;
            }
            spatiand_xr_surface_v1::Request::SetScrollFree { enable } => {
                pending.next.scroll_free = enable != 0;
            }
            spatiand_xr_surface_v1::Request::SetMediaKeys { enable } => {
                pending.next.media_keys = enable != 0;
            }
            spatiand_xr_surface_v1::Request::SetSoundKey { key } => {
                pending.sound_key = Some((!key.is_empty()).then_some(key));
            }
            spatiand_xr_surface_v1::Request::SetFramePose { token, x, y, z, w } => {
                let q = [x, y, z, w].map(|c| c as f32 / 1e6);
                // A zero quaternion is a client that meant "none" and has nothing to normalise.
                let length = q.iter().map(|c| c * c).sum::<f32>().sqrt();
                pending.next.frame_orientation = (length > 1e-3).then(|| q.map(|c| c / length));
                pending.next.frame_token = token;
            }
            // A place in this window for another's (`crate::embed`).
            spatiand_xr_surface_v1::Request::GetEmbed { id } => {
                let object = data_init.init(id, ());
                match pending.surface.clone() {
                    Some(host) => crate::embed::made(state, host, object),
                    // The surface is gone: a place nobody will see, and no token to give out.
                    None => {}
                }
            }
            spatiand_xr_surface_v1::Request::SetEmbedded { token } => {
                pending.embedded = Some(token);
            }
            spatiand_xr_surface_v1::Request::SetBeside { region } => {
                // Copied now, as the protocol says: the region may be gone by the commit.
                // Only what it adds; a region that takes away is not what this is for.
                pending.beside = Some(match region {
                    Some(region) => smithay::wayland::compositor::get_region_attributes(&region)
                        .rects
                        .iter()
                        .filter(|(kind, r)| matches!(kind, smithay::wayland::compositor::RectangleKind::Add) && r.size.w > 0 && r.size.h > 0)
                        .map(|(_, r)| (r.loc.x, r.loc.y, r.size.w, r.size.h))
                        .take(BESIDE_MOST)
                        .collect(),
                    None => Vec::new(),
                });
            }
            spatiand_xr_surface_v1::Request::PostToHost { message } => {
                if let Some(surface) = pending.surface.clone() {
                    crate::embed::post_to_host(state, &surface, message);
                }
            }
            spatiand_xr_surface_v1::Request::Destroy => release(state, &mut pending),
            _ => {}
        }
    }

    /// The object has gone, however it went.
    ///
    /// This is the path a client that *crashed* takes, and it is the one that mattered: the
    /// polite `destroy` request was releasing the environment and this was not, so one
    /// SIGKILL left `sky_owner` pointing at a surface that no longer existed and every later
    /// request for the room -- from the same application restarted, or from any other -- was
    /// refused for the life of the compositor. Nothing could give it back, because the only
    /// thing that could was gone.
    ///
    /// Both paths now run the same body. `release` takes the surface, so whichever arrives
    /// first does the work and the other finds nothing to do.
    fn destroyed(
        state: &mut Self,
        _client: smithay::reexports::wayland_server::backend::ClientId,
        resource: &spatiand_xr_surface_v1::SpatiandXrSurfaceV1,
        data: &Mutex<Pending>,
    ) {
        state.xr_surfaces.retain(|(_, object)| object != resource);
        if let Ok(mut pending) = data.lock() {
            release(state, &mut pending);
        }
    }
}

impl Dispatch<SpatiandXrEmbedV1, ()> for Spatiand {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &SpatiandXrEmbedV1,
        request: spatiand_xr_embed_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            spatiand_xr_embed_v1::Request::SetRect { x, y, width, height } => {
                crate::embed::set_rect(state, resource, crate::embed::Rect { x, y, w: width, h: height });
            }
            spatiand_xr_embed_v1::Request::Send { message } => crate::embed::send(state, resource, message),
            spatiand_xr_embed_v1::Request::Focus => crate::embed::focus(state, resource),
            spatiand_xr_embed_v1::Request::Destroy => crate::embed::destroyed(state, resource),
            _ => {}
        }
    }

    fn destroyed(
        state: &mut Self,
        _client: smithay::reexports::wayland_server::backend::ClientId,
        resource: &SpatiandXrEmbedV1,
        _data: &(),
    ) {
        crate::embed::destroyed(state, resource);
    }
}

impl Dispatch<SpatiandXrPoseChannelV1, ()> for Spatiand {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &SpatiandXrPoseChannelV1,
        _request: spatiand_xr_pose_channel_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
    }

    fn destroyed(
        state: &mut Self,
        _client: smithay::reexports::wayland_server::backend::ClientId,
        resource: &SpatiandXrPoseChannelV1,
        _data: &(),
    ) {
        state.pose_clients.retain(|c| c != resource);
    }
}

/// Turn the environment with the rest of the room.
///
/// Recentring moves every window at once; the sky has to come with them or an immersive film
/// and the controls in front of it part company, which is worse than either being wrong on its
/// own. Both halves of the surface's state are moved -- what is being drawn now, and what the
/// client's next commit will apply -- because updating only the applied half means the anchor
/// springs back the moment the client sends anything at all.
pub fn rotate_sky_anchor(state: &mut Spatiand, delta_radians: f64) {
    let Some(surface) = state.sky_owner.clone() else {
        return;
    };
    let delta = (delta_radians * 1e6) as i32;
    with_states(&surface, |states| {
        if let Some(applied) = states.data_map.get::<Applied>() {
            if let Ok(mut applied) = applied.0.lock() {
                applied.anchor_yaw_urad = applied.anchor_yaw_urad.wrapping_add(delta);
            }
        }
    });
    for (owned, object) in &state.xr_surfaces {
        if *owned != surface {
            continue;
        }
        if let Some(pending) = object.data::<Mutex<Pending>>() {
            if let Ok(mut pending) = pending.lock() {
                pending.next.anchor_yaw_urad = pending.next.anchor_yaw_urad.wrapping_add(delta);
            }
        }
    }
}

/// Give up everything this object was holding, and forget how its surface was drawn.
///
/// Idempotent: the surface is taken, so calling it twice is calling it once. That matters
/// because both ends of an object's life lead here -- the `destroy` request and the object
/// simply ceasing to exist -- and which of them happens, or whether both do, is not something
/// this code should have to know.
fn release(state: &mut Spatiand, pending: &mut Pending) {
    let Some(surface) = pending.surface.take() else {
        return;
    };
    // Its places, and its being inside one, go with it.
    crate::embed::gone(state, &surface);
    if state.sky_owner.as_ref() == Some(&surface) {
        state.sky_owner = None;
        log::info!("the environment is free again; the application holding it has gone");
    }
    reset(&surface);
}

/// Let go of the environment if whoever claimed it no longer exists.
///
/// Belt and braces on top of [`release`], and deliberately so. The claim is a promise that
/// exactly one application is the room; the cost of getting that wrong in one direction is
/// two clients drawing the sky for a frame, and in the other it is nobody being able to have
/// it ever again. Those are not the same size of mistake, and this is the cheap guard against
/// the expensive one -- including against a `wl_surface` destroyed while its extension object
/// lives on, which neither destroy path sees.
fn release_dead_sky(state: &mut Spatiand) {
    if state.sky_owner.as_ref().is_some_and(|owner| !owner.is_alive()) {
        log::info!("the environment was still claimed by a surface that has gone; releasing it");
        state.sky_owner = None;
    }
}

/// Whether the surface that is the environment has asked to be something else with its next commit.
fn leaves_sky(state: &Spatiand, owner: &WlSurface) -> bool {
    state
        .xr_surfaces
        .iter()
        .find(|(surface, _)| surface == owner)
        .and_then(|(_, object)| object.data::<Mutex<Pending>>()?.lock().ok().map(|pending| !pending.next.is_environment()))
        .unwrap_or(false)
}

/// A window has gone: the room is free again if it was that, **also when its surface is kept** --
/// Chromium hides a window so. The claim stayed with a surface that was nowhere, and no other
/// application could be the room for as long as that one ran.
///
/// A surface made a window again is an ordinary one until it asks, and its application is told that
/// it is (`layer_lost`), or it would lay itself out for a room it is not.
pub fn window_gone(state: &mut Spatiand, surface: &WlSurface) {
    if state.sky_owner.as_ref() != Some(surface) {
        return;
    }
    state.sky_owner = None;
    log::info!("the environment is free again; its window has gone");
    with_states(surface, |states| {
        if let Some(mut applied) = states.data_map.get::<Applied>().and_then(|a| a.0.lock().ok()) {
            applied.layer = Layer::Window;
        }
    });
    let Some(object) = state.xr_surfaces.iter().find(|(s, _)| s == surface).map(|(_, object)| object) else { return };
    let Some(mut pending) = object.data::<Mutex<Pending>>().and_then(|pending| pending.lock().ok()) else { return };
    let lost = match std::mem::take(&mut pending.next.layer) {
        Layer::Projection => WireLayer::Projection,
        Layer::Equirect180 => WireLayer::Equirect180,
        Layer::Equirect360 => WireLayer::Equirect360,
        // Left already, with a commit that will not come.
        Layer::Window | Layer::HeadLocked => return,
    };
    if object.is_alive() {
        object.layer_lost(lost);
    }
}

/// The protocol's own spelling for a layer, for logs that can be read against the XML.
fn layer_name(layer: Layer) -> &'static str {
    match layer {
        Layer::Window => "window",
        Layer::HeadLocked => "head_locked",
        Layer::Projection => "projection",
        Layer::Equirect180 => "equirect_180",
        Layer::Equirect360 => "equirect_360",
    }
}

/// Why a layer cannot be had, or `None` if it can.
///
/// Only the two immersive layers are refusable today, and only because they are not built
/// yet. Saying so is the whole point: a client that asks for the sky and is silently drawn as
/// a window has no way to find that out.
fn refusal(layer: Layer) -> Option<&'static str> {
    match layer {
        Layer::Window
        | Layer::HeadLocked
        | Layer::Equirect180
        | Layer::Equirect360
        | Layer::Projection => None,
    }
}

/// The part of a buffer a `wp_viewport` source rectangle picks out, as texture coordinates.
///
/// `src` is `(x, y, width, height)` and `buffer` the buffer's size, both in the buffer's
/// logical units -- which is what Smithay's `SurfaceView::src` and `buffer_size` are. A
/// surface with no viewport has a source rectangle that is the whole buffer, and gets
/// `[0, 1, 0, 1]`, which is what every surface was drawn with before this existed.
///
/// Out of range is clamped rather than refused. The protocol makes a source outside the
/// buffer a client error, and Smithay posts it, so nothing that reaches here should be -- but
/// sampling outside a texture is undefined and a clamp costs nothing.
pub fn crop_rect(src: (f64, f64, f64, f64), buffer: (f64, f64)) -> [f32; 4] {
    let (bw, bh) = (buffer.0.max(1e-9), buffer.1.max(1e-9));
    let u0 = (src.0 / bw).clamp(0.0, 1.0);
    let u1 = ((src.0 + src.2) / bw).clamp(0.0, 1.0);
    let v0 = (src.1 / bh).clamp(0.0, 1.0);
    let v1 = ((src.1 + src.3) / bh).clamp(0.0, 1.0);
    [u0 as f32, u1 as f32, v0 as f32, v1 as f32]
}

/// `inner`, a rectangle given in fractions of `outer`, as fractions of what `outer` is in.
///
/// Both are `(u0, u1, v0, v1)`. Composing them is how an eye's half of a surface finds its
/// place in a buffer that the surface only uses part of.
pub fn within(outer: [f32; 4], inner: [f32; 4]) -> [f32; 4] {
    let (du, dv) = (outer[1] - outer[0], outer[3] - outer[2]);
    [
        outer[0] + inner[0] * du,
        outer[0] + inner[1] * du,
        outer[2] + inner[2] * dv,
        outer[2] + inner[3] * dv,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asking_the_system_into_a_full_pipe_does_not_wait() {
        // A client that fills the pipe it hands over and never reads it must not hold the
        // compositor's thread (where no system asker is installed, as on the Deck).
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
        let mut ends = [0i32; 2];
        assert_eq!(unsafe { libc::pipe(ends.as_mut_ptr()) }, 0);
        let (read, write) = unsafe { (OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1])) };
        let fd = write.as_raw_fd();
        unsafe { libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) };
        let chunk = [0u8; 4096];
        while unsafe { libc::write(fd, chunk.as_ptr().cast(), chunk.len()) } > 0 {}
        unsafe { libc::fcntl(fd, libc::F_SETFL, 0) };
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            ask_system("{}".into(), write);
            let _ = tx.send(());
        });
        assert!(rx.recv_timeout(std::time::Duration::from_secs(5)).is_ok(), "the answer waited for a reader");
        drop(read);
    }

    #[test]
    fn a_surface_nobody_configured_is_a_mono_window() {
        // The renderer asks every surface for this, so the default has to be the ordinary
        // case rather than something that needs checking for.
        let plain = XrState::default();
        assert_eq!(plain.eye_rect(true), [0.0, 1.0, 0.0, 1.0]);
        assert_eq!(plain.eye_rect(false), [0.0, 1.0, 0.0, 1.0]);
        assert!(plain.is_window());
    }

    #[test]
    fn side_by_side_gives_each_eye_its_own_half() {
        let sbs = XrState {
            layout: EyeLayout::SideBySide,
            ..Default::default()
        };
        assert_eq!(sbs.eye_rect(true), [0.0, 0.5, 0.0, 1.0]);
        assert_eq!(sbs.eye_rect(false), [0.5, 1.0, 0.0, 1.0]);
    }

    #[test]
    fn top_bottom_puts_the_left_eye_on_top() {
        // Which way round this goes is not a matter of opinion: over-under stereo is
        // left-on-top, and getting it backwards is a picture that looks nearly right and
        // gives people a headache in ten minutes.
        let tb = XrState {
            layout: EyeLayout::TopBottom,
            ..Default::default()
        };
        assert_eq!(tb.eye_rect(true), [0.0, 1.0, 0.0, 0.5]);
        assert_eq!(tb.eye_rect(false), [0.0, 1.0, 0.5, 1.0]);
    }

    #[test]
    fn swapping_exchanges_the_eyes_and_nothing_else() {
        for layout in [EyeLayout::SideBySide, EyeLayout::TopBottom] {
            let straight = XrState {
                layout,
                ..Default::default()
            };
            let swapped = XrState {
                layout,
                swapped: true,
                ..Default::default()
            };
            assert_eq!(straight.eye_rect(true), swapped.eye_rect(false));
            assert_eq!(straight.eye_rect(false), swapped.eye_rect(true));
        }
    }

    #[test]
    fn swapping_a_mono_surface_does_nothing() {
        let swapped = XrState {
            swapped: true,
            ..Default::default()
        };
        assert_eq!(swapped.eye_rect(true), swapped.eye_rect(false));
    }

    #[test]
    fn every_layer_is_honoured() {
        // The rule this used to hold was that a layer is either honoured or refused out loud;
        // projection was the one refused. It is drawn now, so nothing is refused for being
        // unbuilt -- only for being taken, which is exclusivity's business, not this function's.
        for layer in [
            Layer::Window,
            Layer::HeadLocked,
            Layer::Equirect180,
            Layer::Equirect360,
            Layer::Projection,
        ] {
            assert!(refusal(layer).is_none(), "{layer:?} is refused");
        }
    }

    #[test]
    fn a_projection_is_the_room_and_not_a_window() {
        // It has no frame, cannot be switched to and is not counted -- the same as a panorama.
        let projection = XrState {
            layer: Layer::Projection,
            ..Default::default()
        };
        assert!(projection.is_environment());
        assert!(projection.is_projection());
        assert!(!projection.is_window());
    }

    #[test]
    fn an_equirect_surface_is_not_also_a_window() {
        // It is the room, not a panel in it. `is_window` is what the backend and the window
        // collector both read to decide that.
        for sky in [Layer::Equirect180, Layer::Equirect360] {
            let state = XrState {
                layer: sky,
                ..Default::default()
            };
            assert!(!state.is_window(), "{sky:?} would be drawn as a panel too");
        }
    }

    #[test]
    fn no_viewport_is_the_whole_buffer() {
        assert_eq!(crop_rect((0.0, 0.0, 2560.0, 800.0), (2560.0, 800.0)), [0.0, 1.0, 0.0, 1.0]);
    }

    /// The case the protocol was wanted for, and the one that has to change nothing at all.
    ///
    /// Vibrefy commits 2560x800 with a destination of 1280x800. A destination alone never
    /// crops, so each eye must still get exactly half of the buffer -- 1280 pixels, one to one.
    #[test]
    fn a_destination_alone_leaves_each_eye_its_half_of_the_buffer() {
        let sbs = XrState {
            layout: EyeLayout::SideBySide,
            ..Default::default()
        };
        let crop = crop_rect((0.0, 0.0, 2560.0, 800.0), (2560.0, 800.0));
        assert_eq!(sbs.eye_rect_within(crop, true), [0.0, 0.5, 0.0, 1.0]);
        assert_eq!(sbs.eye_rect_within(crop, false), [0.5, 1.0, 0.0, 1.0]);
    }

    #[test]
    fn a_crop_is_the_part_of_the_buffer_it_names() {
        let r = crop_rect((100.0, 50.0, 200.0, 100.0), (400.0, 200.0));
        assert_eq!(r, [0.25, 0.75, 0.25, 0.75]);
    }

    /// Each eye gets half of the crop, not half of the buffer with the crop laid over it.
    #[test]
    fn a_cropped_side_by_side_surface_splits_the_crop() {
        let sbs = XrState {
            layout: EyeLayout::SideBySide,
            ..Default::default()
        };
        let crop = [0.25, 0.75, 0.0, 1.0];
        assert_eq!(sbs.eye_rect_within(crop, true), [0.25, 0.5, 0.0, 1.0]);
        assert_eq!(sbs.eye_rect_within(crop, false), [0.5, 0.75, 0.0, 1.0]);
    }

    #[test]
    fn a_mono_surface_with_no_viewport_is_drawn_exactly_as_before() {
        let mono = XrState::default();
        let whole = [0.0, 1.0, 0.0, 1.0];
        assert_eq!(mono.eye_rect_within(whole, true), mono.eye_rect(true));
        assert_eq!(mono.eye_rect_within(whole, false), mono.eye_rect(false));
    }

    #[test]
    fn a_source_past_the_edge_is_clamped_rather_than_sampled() {
        let r = crop_rect((-10.0, 0.0, 500.0, 200.0), (400.0, 200.0));
        assert_eq!(r, [0.0, 1.0, 0.0, 1.0]);
    }
}

/// What a client says of its surface, in a room of this process's own (`state::away_tests`).
#[cfg(test)]
mod said_tests {
    use super::{sound_key_of, state_of, Layer};
    use crate::state::away_tests::{newest, room, shown_window, turn, Client, Room};
    use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
    use spatiand_proto::client::spatiand_xr_surface_v1::{Layer as Wire, SpatiandXrSurfaceV1};
    use spatiand_proto::client::spatiand_xr_v1::SpatiandXrV1;
    use wayland_client::protocol::wl_surface;

    fn extended(client: &Client, surface: &wl_surface::WlSurface) -> SpatiandXrSurfaceV1 {
        client.bind::<SpatiandXrV1>("spatiand_xr_v1", 13).get_xr_surface(surface, &client.queue.handle(), ())
    }

    fn of(window: &smithay::desktop::Window) -> WlSurface {
        smithay::wayland::seat::WaylandFocus::wl_surface(window).expect("its surface").into_owned()
    }

    /// Another application asks to be the room: whether it was told no.
    fn another_is_refused(room: &mut Room) -> bool {
        let mut other = Client::new(room);
        let (surface, _xdg, _toplevel, _window) = shown_window(room, &mut other, 6);
        extended(&other, &surface).set_layer(Wire::Equirect360);
        turn(room, &mut other);
        let refused = other.seen.layers == [("refused", Wire::Equirect360)];
        // It goes, and what it had with it.
        drop(other);
        let _ = room.display.dispatch_clients(&mut room.state);
        refused
    }

    #[test]
    fn a_sound_key_is_the_windows_from_its_next_commit() {
        let mut room = room();
        let mut client = Client::new(&mut room);
        let (surface, _xdg, _toplevel, window) = shown_window(&mut room, &mut client, 6);
        let xr = extended(&client, &surface);
        let here = of(&window);
        xr.set_sound_key("one".into());
        turn(&mut room, &mut client);
        assert_eq!(sound_key_of(&here), None, "said, and not committed");
        surface.commit();
        turn(&mut room, &mut client);
        assert_eq!(sound_key_of(&here).as_deref(), Some("one"));
        // A commit that says nothing of it changes nothing of it; an empty one takes it back.
        surface.commit();
        xr.set_sound_key(String::new());
        turn(&mut room, &mut client);
        assert_eq!(sound_key_of(&here).as_deref(), Some("one"));
        surface.commit();
        turn(&mut room, &mut client);
        assert_eq!(sound_key_of(&here), None);
    }

    #[test]
    fn the_room_is_left_with_the_commit_that_leaves_it() {
        let mut room = room();
        let mut client = Client::new(&mut room);
        let (surface, _xdg, _toplevel, window) = shown_window(&mut room, &mut client, 6);
        let xr = extended(&client, &surface);
        let here = of(&window);
        room.state.spawn_yaw = 1.0;
        xr.set_layer(Wire::Equirect180);
        turn(&mut room, &mut client);
        assert!(another_is_refused(&mut room), "one answer for two who ask before either has committed");
        surface.commit();
        turn(&mut room, &mut client);
        assert_eq!((state_of(&here).layer, state_of(&here).sky_yaw_urad()), (Layer::Equirect180, 1_000_000));
        // He has turned, and it thinks better of leaving before it has committed that: the film
        // has been there all along, and stays where it is.
        room.state.spawn_yaw = -1.0;
        xr.set_layer(Wire::Window);
        turn(&mut room, &mut client);
        assert_eq!(state_of(&here).layer, Layer::Equirect180, "still the room");
        xr.set_layer(Wire::Equirect360);
        surface.commit();
        turn(&mut room, &mut client);
        assert_eq!((state_of(&here).layer, state_of(&here).sky_yaw_urad()), (Layer::Equirect360, 1_000_000), "where it was");
        assert!(another_is_refused(&mut room));
        // One that has asked to leave stands in nobody's way, committed or not (SpatiMesh counts on
        // it: a page's session over, and the next one's asked for before the window has gone).
        xr.set_layer(Wire::Window);
        turn(&mut room, &mut client);
        assert!(!another_is_refused(&mut room));
        surface.commit();
        turn(&mut room, &mut client);
        assert_eq!(state_of(&here).layer, Layer::Window);
        assert!(room.state.sky_owner.is_none());
        assert!(client.seen.layers.is_empty(), "nothing was refused it or taken from it: {:?}", client.seen.layers);
    }

    #[test]
    fn a_window_that_has_gone_is_the_room_no_longer_though_its_surface_is_kept() {
        let mut room = room();
        let mut client = Client::new(&mut room);
        let (surface, xdg, toplevel, window) = shown_window(&mut room, &mut client, 6);
        let xr = extended(&client, &surface);
        let here = of(&window);
        xr.set_layer(Wire::Equirect360);
        surface.commit();
        turn(&mut room, &mut client);
        assert!(another_is_refused(&mut room));
        // As Chromium hides a window.
        toplevel.destroy();
        xdg.destroy();
        surface.attach(None, 0, 0);
        surface.commit();
        turn(&mut room, &mut client);
        assert!(!another_is_refused(&mut room), "the room is nobody's");
        assert_eq!(client.seen.layers, [("lost", Wire::Equirect360)], "and it is told");
        // The surface a window's again: a window, until it asks.
        let wm = client.bind::<wayland_protocols::xdg::shell::client::xdg_wm_base::XdgWmBase>("xdg_wm_base", 6);
        let xdg = wm.get_xdg_surface(&surface, &client.queue.handle(), ());
        let _toplevel = xdg.get_toplevel(&client.queue.handle(), ());
        surface.commit();
        turn(&mut room, &mut client);
        client.draw(&surface);
        turn(&mut room, &mut client);
        assert_eq!(of(&newest(&room)), here);
        assert_eq!(state_of(&here).layer, Layer::Window);
        xr.set_layer(Wire::Equirect360);
        surface.commit();
        turn(&mut room, &mut client);
        assert_eq!(state_of(&here).layer, Layer::Equirect360);
        assert!(another_is_refused(&mut room));
        assert_eq!(client.seen.layers.len(), 1);
        // And its surface gone before its window is.
        surface.destroy();
        turn(&mut room, &mut client);
        assert!(!another_is_refused(&mut room));
    }
}
