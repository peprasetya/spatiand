//! Compositor state and the Wayland protocol handlers.
//!
//! This is the plumbing half of Spatiand: it makes us a working Wayland compositor that
//! clients can connect to and post buffers on. What makes it *spatial* — the stereo cameras,
//! the sphere of windows, the glass — sits on top and is deliberately kept out of here, so
//! this file stays comparable to any other Smithay compositor and can be read against
//! upstream's examples when the API moves.

use smithay::desktop::{PopupKind, PopupManager, Space};
use smithay::output::{Mode as OutputMode, Output, PhysicalProperties, Subpixel};
use smithay::input::keyboard::KeyboardTarget;
use smithay::input::{Seat, SeatHandler, SeatState};
use smithay::reexports::wayland_server::backend::{ClientData, ClientId, DisconnectReason};
use smithay::reexports::wayland_server::protocol::{wl_buffer::WlBuffer, wl_seat::WlSeat, wl_surface::WlSurface};
use smithay::reexports::wayland_server::{Client, Display, DisplayHandle};
use smithay::utils::{Logical, Point, Serial, Size, Transform};
use smithay::wayland::buffer::BufferHandler;
use smithay::wayland::compositor::{
    get_parent, is_sync_subsurface, CompositorClientState, CompositorHandler, CompositorState,
};
use smithay::wayland::dmabuf::{DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier};
use smithay::wayland::output::OutputManagerState;
use smithay::wayland::selection::data_device::{
    ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler,
};
use smithay::wayland::selection::SelectionHandler;
use smithay::wayland::shell::xdg::{
    PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState,
};
use smithay::wayland::shm::{ShmHandler, ShmState};
use smithay::wayland::xdg_activation::{XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData};
use smithay::wayland::socket::ListeningSocketSource;
use smithay::reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecorationMode;
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel;
use smithay::wayland::shell::xdg::decoration::{XdgDecorationHandler, XdgDecorationState};
use smithay::{
    delegate_compositor, delegate_data_device, delegate_dmabuf, delegate_output,
    delegate_presentation, delegate_seat, delegate_shm, delegate_viewporter,
    delegate_xdg_decoration, delegate_xdg_shell,
};

use smithay::input::pointer::PointerHandle;
use smithay::wayland::pointer_constraints::{
    with_pointer_constraint, PointerConstraintsHandler, PointerConstraintsState,
};
use smithay::wayland::relative_pointer::RelativePointerManagerState;

use crate::window::WindowLayout;

// Declared here rather than in each program's list of modules, as `pointer`'s is: it goes wherever this file does.
#[path = "popup_place.rs"]
mod popup_place;
use popup_place::place_popup;
// And how an application has the pointer look over it (`Spatiand::pointer_shape`).
#[path = "pointer_picture.rs"]
mod pointer_picture;

/// Pixel size proposed to a new toplevel.
///
/// 1280x800 across a window that fills a third of a 40 degree field works out at roughly one
/// surface pixel per display pixel, so text is neither soft nor pointlessly oversampled.
const DEFAULT_WINDOW_SIZE: (i32, i32) = (1280, 800);

/// How long after the buddy typed into a window a window the assistant opens by itself does not
/// take the keyboard: the time between two keys, and a breath ([`Spatiand::new_toplevel`]).
const TYPING_KEEPS_KEYS: std::time::Duration = std::time::Duration::from_secs(4);
/// How long after the assistant started one of Spatiand's applications by itself the window it
/// opens may come: a viewer started on the Beam Pro takes a few seconds.
const SHOWING_ARRIVES: std::time::Duration = std::time::Duration::from_secs(20);
/// How long a new window is held from the keyboard, waiting to say what it is.
const FOCUS_HELD_MOST: std::time::Duration = std::time::Duration::from_secs(3);

/// Per-client data. Smithay requires the compositor's per-client state to live here.
#[derive(Default)]
pub struct ClientState {
    pub compositor_state: CompositorClientState,
    /// The room's own connection: a host's windows, the phone's apps' and the Mac's own, made
    /// through a socket pair of this process. Never one application ([`AppKey`]).
    pub own: bool,
}

/// Which application a window is, to tell a room application's other windows from everyone
/// else's ([`Spatiand::hide_vr_companions`]): its process where the system says it (Linux and
/// Android, and an X11 window's `_NET_WM_PID`), else its Wayland connection -- on the Mac, where
/// wayland-backend knows no client's process, every window of one connection is one
/// application's (SpatiMesh's browser and the window a page's WebXR session draws in).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum AppKey {
    Process(u32),
    Connection(smithay::reexports::wayland_server::backend::ClientId),
}

impl ClientData for ClientState {
    fn initialized(&self, _id: ClientId) {}
    /// Why a client's connection ended is said: SpatiMesh went from the Mac's room on 2026-11-30
    /// with "Broken pipe" on its side and no word on this one. A protocol error names what the
    /// client did wrong; "closed" is the client gone itself, or the room unable to write to it
    /// (a client that had stopped reading until what was sent to it filled the socket).
    fn disconnected(&self, id: ClientId, reason: DisconnectReason) {
        match reason {
            DisconnectReason::ProtocolError(e) => log::warn!(
                "client {id:?} was disconnected for a protocol error: {} on {}#{} (code {})",
                e.message, e.object_interface, e.object_id, e.code
            ),
            DisconnectReason::ConnectionClosed => log::info!("client {id:?}: its connection closed"),
        }
    }
}

/// What is known of how an X11 window takes to being resized.
///
/// Most do as they are asked. A game in a window often does not: asked for a size, it answers
/// with another -- its own proportions, or the only size it has -- and asked again it answers
/// again. Left alone that is a fight carried on every frame, the window's picture one size and
/// its frame another, with a black band where they differ and every click landing beside what
/// it was aimed at. So what it answered is taken as its answer.
#[derive(Default)]
pub struct X11Sizing {
    /// What it was last asked for, and when.
    pub asked: Option<(smithay::utils::Size<i32, Logical>, std::time::Instant)>,
    /// What it was asked for that it would not be, and what it said instead.
    pub refused: Option<(smithay::utils::Size<i32, Logical>, smithay::utils::Size<i32, Logical>)>,
    /// The width to height it keeps.
    pub aspect: Option<f64>,
}

/// What the room has asked of an xdg toplevel's size and not yet seen answered
/// (`spatiand_stream::sizes::Asked`, the same arithmetic a host keeps), kept with its surface:
/// asked in [`Spatiand::request_size`], answered or not at its commits
/// ([`Spatiand::keep_size_in_step`]).
fn sizes_asked<T>(toplevel: &ToplevelSurface, f: impl FnOnce(&mut spatiand_stream::sizes::Asked) -> T) -> T {
    smithay::wayland::compositor::with_states(toplevel.wl_surface(), |states| {
        states.data_map.insert_if_missing_threadsafe(|| std::sync::Mutex::new(spatiand_stream::sizes::Asked::default()));
        let mut asked = states.data_map.get::<std::sync::Mutex<spatiand_stream::sizes::Asked>>().expect("inserted above").lock().unwrap_or_else(|e| e.into_inner());
        f(&mut asked)
    })
}

/// Whether a window is owed the news that it is the active one, or that it is no longer: it had
/// drawn nothing yet when the keyboard came or went ([`Spatiand::sync_activation`]), and is told as
/// it draws ([`Spatiand::tell_owed`]). Kept with its surface. `set` notes it; what it was is returned.
struct ActivationOwed(std::sync::atomic::AtomicBool);

fn activation_owed(toplevel: &ToplevelSurface, set: Option<bool>) -> bool {
    use std::sync::atomic::Ordering;
    smithay::wayland::compositor::with_states(toplevel.wl_surface(), |states| {
        states.data_map.insert_if_missing_threadsafe(|| ActivationOwed(std::sync::atomic::AtomicBool::new(false)));
        let owed = &states.data_map.get::<ActivationOwed>().expect("inserted above").0;
        match set {
            Some(now) => owed.swap(now, Ordering::Relaxed),
            None => owed.load(Ordering::Relaxed),
        }
    })
}

/// A size as `spatiand_stream::sizes` counts it.
fn wh(size: smithay::utils::Size<i32, Logical>) -> spatiand_stream::sizes::Size {
    (size.w, size.h)
}

pub struct Spatiand {
    pub display_handle: DisplayHandle,
    /// Windows that have appeared since the render loop last looked, each with the process id
    /// of the client that owns it.
    ///
    /// Collected here rather than acted on directly because the audio engine lives in the
    /// render loop, and a Wayland handler is not the place to reach into it. The process id is
    /// what ties a window back to the app that was launched for it — see [`crate::audio`].
    /// With the window's app id, which is how a remote application's windows find their sound.
    pub arrived_windows: Vec<(usize, Option<u32>, Option<String>)>,
    /// Windows that have gone since the render loop last looked.
    pub departed_windows: Vec<usize>,
    /// Applications of Spatiand's own that a client asked the room to start (a link for
    /// SpatiMesh: `crate::own::open_link`), for a backend that starts its applications with
    /// more than `crate::own::launch` gives them (the Deck's, a place for their sound) and
    /// takes them from here each frame. `None` where there is no such backend: they are
    /// started at once.
    pub own_launches: Option<Vec<spatiand_shell::AppEntry>>,
    pub running: bool,
    pub socket_name: String,

    // --- wayland globals ---
    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    /// A window its application asks to be brought forward: see [`XdgActivationHandler`].
    pub xdg_activation_state: XdgActivationState,
    /// Advertised only so it can be answered with "server side" — see [`XdgDecorationHandler`].
    pub xdg_decoration_state: XdgDecorationState,
    pub shm_state: ShmState,
    /// When a frame actually reached the glass — see [`crate::state::Spatiand::presented`].
    ///
    /// Held only so the global outlives the compositor; nothing is read out of it.
    pub _presentation_state: smithay::wayland::presentation::PresentationState,
    /// `wp_viewporter`: a surface saying its buffer is not its size. Held for the global's
    /// lifetime only; the state it produces is read through each surface's renderer state.
    pub _viewporter_state: smithay::wayland::viewporter::ViewporterState,
    /// `zwp_relative_pointer_v1`: mouse motion as movement rather than a position, which is what
    /// a game turning its camera reads. Held for the global's lifetime only.
    pub _relative_pointer_state: RelativePointerManagerState,
    /// `zwp_pointer_constraints_v1`: a game locking the pointer in place while it looks around.
    pub _pointer_constraints_state: PointerConstraintsState,
    /// `zwp_pointer_gestures_v1`: a pinch, which a browser zooms its page by. Held for the
    /// global's lifetime only.
    pub _pointer_gestures_state: smithay::wayland::pointer_gestures::PointerGesturesState,
    /// Handing us a picture rather than a copy of one — see [`crate::dmabuf`].
    pub dmabuf_state: DmabufState,
    /// `None` until a backend has a renderer whose import formats can be advertised.
    pub dmabuf_global: Option<DmabufGlobal>,
    /// Buffers a client has offered and is waiting to hear about.
    ///
    /// Answered from the frame loop, which is the only place with a renderer to test them
    /// against. Same shape, and the same reason, as `arrived_windows`.
    pub pending_dmabufs: Vec<(smithay::backend::allocator::dmabuf::Dmabuf, ImportNotifier)>,
    pub output_manager_state: OutputManagerState,
    pub seat_state: SeatState<Self>,
    pub data_device_state: DataDeviceState,
    /// Something an application is dragging -- between its windows, to another's, anywhere in
    /// the room -- and the picture it gave to go with it, drawn at the pointer.
    pub dragging: bool,
    pub drag_icon: Option<WlSurface>,
    /// What the application under the pointer has set for it to look like, and that again where it is more than a plain
    /// arrow (`pointer_picture`), with the point of it that points: drawn in the place of the room's own (`scene::Shape`).
    pointer_set: Option<WlSurface>,
    pub pointer_shape: Option<(WlSurface, (i32, i32))>,
    pub seat: Seat<Self>,

    /// Smithay's 2D window bookkeeping. We do not use its 2D *rendering*, but its mapping,
    /// stacking and surface-under queries are exactly right and there is no reason to
    /// reimplement them; the spatial layer reads window geometry out of here and decides
    /// where each one goes in 3D.
    pub space: Space<smithay::desktop::Window>,
    /// Where each window sits on the sphere, keyed alongside `space`.
    pub layout: WindowLayout,
    /// Menus, dropdowns, tooltips — every surface a client hangs off one of its own windows.
    ///
    /// These are not toplevels and never appear in `space`, which is why they need their own
    /// bookkeeping. Smithay's manager is what knows where each one sits relative to the window
    /// it belongs to, including submenus hanging off other popups.
    pub popups: PopupManager,
    /// Which process each X11 window belongs to, remembered from when it mapped.
    ///
    /// Kept because a window cannot be identified until its surface arrives, and by then the
    /// map request that carried the process id is long gone.
    pub x11_pids: std::collections::HashMap<u32, Option<u32>>,
    /// Override-redirect X11 windows that are currently on screen: menus, dropdowns,
    /// tooltips, drag icons.
    ///
    /// Kept apart from `space` on purpose. X11 has no notion of a popup that belongs to a
    /// window -- a menu is an ordinary top-level window that the window manager is told not to
    /// touch -- so mapping them as windows put every VLC menu in the room as a separate pane
    /// floating wherever the layout happened to put it. They are drawn instead as popups on
    /// their parent's own surface, which is what they look like everywhere else and what the
    /// Wayland path already does.
    pub x11_popups: Vec<smithay::xwayland::X11Surface>,
    /// X11 windows that have answered a size they were asked for with one of their own; see
    /// [`X11Sizing`].
    pub x11_sizing: std::cell::RefCell<Vec<(smithay::xwayland::X11Surface, X11Sizing)>>,
    /// What the keyboard was last pointed at, so the reconcile below only acts on a change.
    ///
    /// See [`Spatiand::settle_keyboard_focus`].
    pub focus_settled: Option<KeyboardFocus>,
    /// The X server as it was last typed into, and the keys that are down in it.
    pub x11_typed: Option<crate::x_server::Typed>,
    /// When the buddy last typed a key that went to a window: a window the assistant opens by
    /// itself just then does not take the keyboard ([`Self::new_toplevel`]).
    pub typed_at: Option<std::time::Instant>,
    /// Spatiand's applications the assistant started by itself, to show something (`own::open_own`):
    /// their program, and when. The window each opens is its showing.
    pub shown_unasked: Vec<(String, std::time::Instant)>,
    /// New windows not given the keyboard yet, held until they say what they are
    /// (`app_id_changed`): one may be the assistant's showing while the buddy types. And since when.
    pub focus_held: Vec<(smithay::desktop::Window, std::time::Instant)>,
    /// App-id prefixes of remote hosts that have gone quiet, set once a frame from
    /// [`crate::remote::Remotes::quiet`]. An application of theirs that is the room is not.
    pub quiet_hosts: Vec<String>,
    /// Windows put away because their application became the room ([`Self::hide_vr_companions`]),
    /// to be brought back when it no longer is.
    pub companions_put_away: Vec<smithay::desktop::Window>,
    /// Windows told they are shown again ([`Self::tell_away`]), each with when and the picture it
    /// had then, until its next picture: how long that took is said ([`Self::drew_after_shown`]).
    shown_again: Vec<(WlSurface, std::time::Instant, Option<smithay::backend::renderer::utils::CommitCounter>)>,
    /// How evenly the window in front is drawing. See [`crate::cadence`].
    pub cadence: crate::cadence::Cadence,
    /// The X11 window manager, once the X server has finished starting.
    ///
    /// `None` before then, and for the whole session if no X server could be started — which
    /// is a session where X11 applications do not run, and everything else is unaffected.
    pub xwm: Option<smithay::xwayland::X11Wm>,
    /// Copy and paste, here and across every link. See `crate::clipboard`.
    pub clipboard: crate::clipboard::Board,
    /// What the clipboard needs said to a host, from inside a protocol handler where the
    /// hosts are not reachable. Drained once a turn.
    pub clipboard_out: Vec<crate::clipboard::Say>,
    /// The event loop, which reading an X11 selection needs in order to wait on a pipe.
    pub loop_handle: smithay::reexports::calloop::LoopHandle<'static, crate::Runtime>,
    /// The protocol XWayland uses to tell us which surface belongs to which X11 window.
    pub xwayland_shell_state: smithay::wayland::xwayland_shell::XWaylandShellState,
    /// The one display clients are told about, and it is not a display.
    ///
    /// Its mode is the size of a *window*, not the size of the glasses' framebuffer, because
    /// Spatiand has no fullscreen: a window is a quad in a room, and the largest thing a
    /// client can ever fill is its own surface. An application that sizes itself from the
    /// screen — which is most media players, Kodi first among them — then picks a resolution
    /// that fits what it was actually given, instead of laying itself out for 3840x1080 and
    /// having the result squeezed onto a quad a fraction of that.
    ///
    /// The scanout outputs are deliberately *not* advertised. They exist for the DRM
    /// compositor's mode source and nothing else.
    pub screen: Output,
    /// Surfaces a client has extended with `spatiand_xr_v1`, and the object that did it.
    ///
    /// Kept as a list rather than a map because it is walked once per commit and is never
    /// more than a handful long — a client extends the surfaces it draws stereoscopically,
    /// not every surface it has.
    pub xr_surfaces: Vec<(
        WlSurface,
        spatiand_proto::server::spatiand_xr_surface_v1::SpatiandXrSurfaceV1,
    )>,
    /// The surface that has taken the environment, if any.
    ///
    /// There is one room and it can only be one thing, so this is exclusive and first come
    /// first served. Claimed when the request arrives rather than when it commits, because
    /// two clients asking in the same frame have to get different answers.
    pub sky_owner: Option<WlSurface>,
    /// Places in windows for other applications' windows, and which of those has the keyboard
    /// (`spatiand_xr_embed_v1`; see [`crate::embed`]).
    pub embeds: crate::embed::Embeds,
    /// Every client's `spatiand_xr_v1`, to be told when the buddy goes between one picture
    /// and two. See [`Spatiand::set_display_stereo`].
    pub xr_globals: Vec<spatiand_proto::server::spatiand_xr_v1::SpatiandXrV1>,
    /// Whether each eye is being drawn its own picture, as the backend last said.
    pub display_stereo: bool,
    /// Clients waiting to be handed the shared-memory pose channel.
    pub pose_clients:
        Vec<spatiand_proto::server::spatiand_xr_pose_channel_v1::SpatiandXrPoseChannelV1>,
    /// A client has asked for poses and has not been answered yet.
    ///
    /// Answered from the frame loop, because only the backend knows whether there is a head
    /// being tracked — the same reason dmabuf imports are answered there.
    pub pose_channels_to_open: bool,
    /// Whether the buddy is busy, and the alpha that follows from it.
    ///
    /// Advanced once a frame by the backend, which is the only place with a head pose and a
    /// frame time. Read by the scene when it builds a surface that asked for `set_idle_fade`.
    pub attention: crate::attention::Attention,
    /// Yaw the buddy is currently facing, radians, refreshed once a frame by the backend.
    ///
    /// Lives here because `new_toplevel` needs it and has no access to the tracker: a window
    /// has to be placed the moment it is mapped, which is deep inside a protocol callback.
    pub spawn_yaw: f64,
    /// Where the head faces (yaw and pitch, radians) and the glasses' field (degrees across, up)
    /// as the backend last said them ([`Self::aim_new_windows`]): what is in the buddy's view now,
    /// for a window its application calls ([`Self::call_window`]). Unlike `spawn_yaw` it is never
    /// held back for a finger.
    pub view: (f64, f64, (f64, f64)),
    /// Where new windows open while a finger is wanted, and those still to be announced if they
    /// open out of view. Set through [`Self::aim_new_windows`].
    pub new_windows: crate::window::NewWindows,
    /// Where pinned windows go and how big, from the preferences. See [`crate::pip`].
    pub pip: crate::pip::Settings,
    /// Which way the head points this frame and how the glasses see, set by the backend before
    /// it collects the windows, so a pinned window is placed from the pose the eyes are built
    /// from. `None` until there is a head: nothing is pinned then, because there is no view to
    /// pin it to.
    pub pip_head: Option<(glam::DQuat, spatiand_render::pip::View)>,
    /// When windows were last looked at for saying they are picture in picture.
    pub pip_looked: Option<std::time::Instant>,
    /// The X server's display number, from when it is started: `DISPLAY` for what is launched. What
    /// is read from that server directly is whether a window asked to be kept above the others.
    pub x11_display: Option<u32>,
    /// Who tells the session's services when that number changes, where they were told it
    /// ([`Spatiand::x11_display_is`]).
    pub x11_display_told: Option<crate::xwayland::Teller>,
    /// And the X server itself, for as long as it is wanted.
    pub x_server: Option<crate::xwayland::Running>,
    /// When one was last tried, or last ended (`crate::xwayland::for_an_application`). None in a room
    /// that starts none.
    pub x_server_tried: Option<std::time::Instant>,
}

impl Spatiand {
    pub fn new(
        display: &mut Display<Self>,
        loop_handle: &smithay::reexports::calloop::LoopHandle<'static, crate::Runtime>,
    ) -> Self {
        let dh = display.handle();

        let compositor_state = CompositorState::new::<Self>(&dh);
        let xdg_shell_state = XdgShellState::new::<Self>(&dh);
        let xdg_activation_state = XdgActivationState::new::<Self>(&dh);
        let xdg_decoration_state = XdgDecorationState::new::<Self>(&dh);
        let shm_state = ShmState::new::<Self>(&dh, Vec::new());
        // The global itself waits for a renderer; see `crate::dmabuf::advertise`.
        let dmabuf_state = DmabufState::new();
        // `wp_presentation`: when a frame was actually shown, and on which vblank.
        //
        // A player asked for this and the reason is worth recording, because "we already tell
        // you the refresh rate" sounds like an answer and is not. The refresh rate says how
        // often frames *can* appear. It cannot distinguish a frame that arrived late from one
        // that was dropped entirely, and those want opposite corrections: a late frame means
        // present sooner, a dropped frame means the pipeline is over budget and something has
        // to give. The sequence number here is what tells them apart.
        //
        // CLOCK_MONOTONIC, which is the clock a frame callback's time already comes from.
        let presentation_state = smithay::wayland::presentation::PresentationState::new::<Self>(
            &dh,
            libc::CLOCK_MONOTONIC as u32,
        );
        // `wp_viewporter`: a buffer that is not the surface's size.
        //
        // Asked for by a player whose window is side by side for its whole life. Each eye
        // samples half the buffer, so a 1280-wide window gave each eye 640 pixels across a
        // panel the glasses show at about 1350 -- and there was no way out from the client's
        // side: a buffer twice as wide was drawn twice as wide, and one twice as tall was
        // minified two to one and lost its thin strokes. With a destination the client commits
        // 2560x800 and says it is 1280x800; shape and pointer coordinates come from the second,
        // sampling from the first, and each eye gets 1280 pixels one to one.
        //
        // A client that never binds it is untouched: its surface is its buffer, as before.
        let viewporter_state = smithay::wayland::viewporter::ViewporterState::new::<Self>(&dh);
        // Mouse-look. A game driven by a layout's mouse output -- a trackpad or the gyro as a
        // mouse -- turns its camera by relative motion and locks the pointer so it never reaches
        // the edge of the window. Without these, XWayland has nothing to turn a pointer grab
        // into and the camera stops at the window's border.
        let relative_pointer_state = RelativePointerManagerState::new::<Self>(&dh);
        let pointer_constraints_state = PointerConstraintsState::new::<Self>(&dh);
        // Pinching: both of the Deck's pads pressed and the thumbs spread or drawn together, which
        // Chromium zooms the page by (`spatiand_input::press`).
        let pointer_gestures_state = smithay::wayland::pointer_gestures::PointerGesturesState::new::<Self>(&dh);
        let output_manager_state = OutputManagerState::new_with_xdg_output::<Self>(&dh);
        let mut seat_state = SeatState::new();
        let data_device_state = DataDeviceState::new::<Self>(&dh);

        // One seat. The Deck's controller, its touchscreen and any USB keyboard all feed
        // this; the spatial input router decides what reaches a client.
        let mut seat = seat_state.new_wl_seat(&dh, "spatiand");
        // How long a key is held before it repeats, and how fast: the machine's own setting
        // where it has one (the Mac app passes the Mac's as `SPATIAND_KEY_REPEAT=delay_ms,rate`),
        // an ordinary 400 ms and 30 a second otherwise. It was 200 ms, and a key held a little
        // long while typing came out twice.
        let (delay, rate) = std::env::var("SPATIAND_KEY_REPEAT")
            .ok()
            .and_then(|v| {
                let (d, r) = v.split_once(',')?;
                Some((d.trim().parse::<i32>().ok()?, r.trim().parse::<i32>().ok()?))
            })
            .map(|(d, r)| (d.clamp(150, 2000), r.clamp(1, 60)))
            .unwrap_or((400, 30));
        seat.add_keyboard(Default::default(), delay, rate)
            .expect("failed to create keyboard");
        seat.add_pointer();
        // Text handed to a program as text (`zwp_text_input_v3`), for what no key stands for: an
        // emoji from the on-screen keyboard (`crate::typed_text`). The room is its own input
        // method; no other is let in.
        smithay::wayland::text_input::TextInputManagerState::new::<Self>(&dh);
        smithay::wayland::text_input::TextInputSeat::text_input(&seat).set_own_method(true);

        // Stereo, head-locked and immersive surfaces. Binding it says nothing and changes
        // nothing: an application that ignores it is an ordinary window, which is the whole
        // design. See `crate::xr` and the protocol XML.
        dh.create_global::<Self, spatiand_proto::server::spatiand_xr_v1::SpatiandXrV1, _>(15, ());
        // The assistant's way into the room: bound by anyone, answered for one (`crate::assist`).
        dh.create_global::<Self, spatiand_proto::server::spatiand_assist_v1::SpatiandAssistV1, _>(2, ());

        // The screen clients see. Refresh is a placeholder until a backend reports the real
        // one; the size is the size every toplevel is offered.
        let screen = Output::new(
            "Spatiand".into(),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: "Spatiand".into(),
                model: "Window".into(),
            },
        );
        let screen_mode = OutputMode {
            size: DEFAULT_WINDOW_SIZE.into(),
            refresh: 60_000,
        };
        screen.change_current_state(
            Some(screen_mode),
            Some(Transform::Normal),
            None,
            Some((0, 0).into()),
        );
        screen.set_preferred(screen_mode);
        screen.create_global::<Self>(&dh);

        let socket_name = Self::init_socket(loop_handle);
        // Built before the struct, because `dh` is moved into it.
        let xwayland_shell_state =
            smithay::wayland::xwayland_shell::XWaylandShellState::new::<Self>(&dh);

        Self {
            display_handle: dh,
            arrived_windows: Vec::new(),
            departed_windows: Vec::new(),
            own_launches: None,
            running: true,
            socket_name,
            compositor_state,
            xdg_shell_state,
            xdg_activation_state,
            xdg_decoration_state,
            shm_state,
            _presentation_state: presentation_state,
            _viewporter_state: viewporter_state,
            _relative_pointer_state: relative_pointer_state,
            _pointer_constraints_state: pointer_constraints_state,
            _pointer_gestures_state: pointer_gestures_state,
            dmabuf_state,
            dmabuf_global: None,
            pending_dmabufs: Vec::new(),
            output_manager_state,
            seat_state,
            data_device_state,
            dragging: false,
            drag_icon: None,
            pointer_set: None,
            pointer_shape: None,
            seat,
            space: {
                let mut space = Space::default();
                space.map_output(&screen, (0, 0));
                space
            },
            layout: WindowLayout::default(),
            popups: PopupManager::default(),
            x11_pids: std::collections::HashMap::new(),
            x11_popups: Vec::new(),
            x11_sizing: Default::default(),
            focus_settled: None,
            x11_typed: None,
            typed_at: None,
            shown_unasked: Vec::new(),
            focus_held: Vec::new(),
            quiet_hosts: Vec::new(),
            companions_put_away: Vec::new(),
            shown_again: Vec::new(),
            cadence: Default::default(),
            xwm: None,
            clipboard: crate::clipboard::Board::new(),
            clipboard_out: Vec::new(),
            loop_handle: loop_handle.clone(),
            xwayland_shell_state,
            xr_surfaces: Vec::new(),
            sky_owner: None,
            embeds: Default::default(),
            xr_globals: Vec::new(),
            display_stereo: false,
            pose_clients: Vec::new(),
            pose_channels_to_open: false,
            attention: crate::attention::Attention::default(),
            screen,
            spawn_yaw: 0.0,
            view: (0.0, 0.0, (46.0, 26.0)),
            new_windows: Default::default(),
            pip: Default::default(),
            pip_head: None,
            pip_looked: None,
            x11_display: None,
            x11_display_told: None,
            x_server: None,
            x_server_tried: None,
        }
    }

    /// Open a Wayland socket and register it with the event loop.
    fn init_socket(
        loop_handle: &smithay::reexports::calloop::LoopHandle<'static, crate::Runtime>,
    ) -> String {
        let source = ListeningSocketSource::new_auto().expect("could not open a wayland socket");
        let name = source.socket_name().to_string_lossy().into_owned();
        loop_handle
            .insert_source(source, |client_stream, _, runtime| {
                spatiand_proto::connection::roomy(&client_stream);
                if let Err(e) = runtime
                    .display_handle
                    .insert_client(client_stream, std::sync::Arc::new(ClientState::default()))
                {
                    log::warn!("could not accept a client: {e}");
                }
            })
            .expect("could not register the wayland socket");
        log::info!("listening on WAYLAND_DISPLAY={name}");
        name
    }

    /// What to write on a window's title bar.
    ///
    /// Never empty: a window with no title of its own is labelled by its application, and
    /// failing that as untitled.
    ///
    /// X11 windows used to be marked "unsupported" here, as a warning that they were running
    /// through a compatibility layer that did not do everything. They are no longer marked,
    /// because it is no longer true: closing, focusing, resizing, menus and process ids all
    /// work through XWayland now, and a label saying otherwise only makes a working window
    /// look broken.
    pub fn display_title(&self, window: &smithay::desktop::Window) -> String {
        self.title_of(window)
            .filter(|t| !t.trim().is_empty())
            .or_else(|| self.app_id_of(window))
            .unwrap_or_else(|| "Untitled".into())
    }

    /// The title a client has set.
    ///
    /// Both protocols: an X11 window has no xdg toplevel to read one from, and asking only for
    /// that is how every X11 window came to be labelled "Untitled".
    pub fn title_of(&self, window: &smithay::desktop::Window) -> Option<String> {
        if let Some(x11) = window.x11_surface() {
            let title = x11.title();
            return if title.trim().is_empty() {
                Some(x11.class()).filter(|c| !c.trim().is_empty())
            } else {
                Some(title)
            };
        }
        let surface = window.toplevel()?.wl_surface().clone();
        smithay::wayland::compositor::with_states(&surface, |states| {
            states
                .data_map
                .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>()
                .and_then(|d| d.lock().ok())
                .and_then(|d| d.title.clone())
        })
    }

    /// The window's application id, which is what an icon can be looked up by.
    ///
    /// Not the title: a title is whatever the application decided to write there this second,
    /// and changes with the open document. The app id is stable for the window's whole life,
    /// which is what a texture cache needs as a key.
    /// The process a window belongs to: the Wayland connection's credentials, or for an X11
    /// window the process id remembered when it mapped.
    pub fn pid_of(&self, window: &smithay::desktop::Window) -> Option<u32> {
        if let Some(x11) = window.x11_surface() {
            return self.x11_pids.get(&x11.window_id()).copied().flatten();
        }
        use smithay::reexports::wayland_server::Resource;
        let pid = self.client_pid(&window.toplevel()?.wl_surface().client()?)?;
        // **Never this process.** A remote window's client is a thread of the session itself,
        // connected over a socket pair, so its credentials are the session's own. Answering
        // with that pid made "hold Y to force quit" on a remote window a way to kill the whole
        // session. A remote application is force-quit on its host instead; see
        // `remote::Remotes::force_quit`.
        (pid != std::process::id()).then_some(pid)
    }

    /// The process at the other end of a Wayland connection, if it can be known.
    ///
    /// **0 is not a process.** wayland-backend reads the peer's credentials on Linux and Android
    /// only; everywhere else (the Mac) it answers 0 for every client. Taken at its word, every
    /// window on a Mac was one process: SpatiWorld drawing the room made every other window its
    /// "companion", and the window list showed SpatiWorld alone.
    pub fn client_pid(&self, client: &smithay::reexports::wayland_server::Client) -> Option<u32> {
        let pid = client.get_credentials(&self.display_handle).ok()?.pid;
        (pid > 0).then_some(pid as u32)
    }

    /// The app id of the window with this layout id, if it has one yet.
    pub fn app_id_of_id(&self, id: usize) -> Option<String> {
        let window = self
            .space
            .elements()
            .find(|w| self.layout.id_of(w) == Some(id))?
            .clone();
        self.app_id_of(&window)
    }

    /// The application's id, as icons, menus and desktop files know it: one of Spatiand's own
    /// applications names its instance after an `@` (see [`State::instance_of`]), which is not
    /// part of it.
    pub fn app_id_of(&self, window: &smithay::desktop::Window) -> Option<String> {
        self.instance_of(window).map(|id| plain_app_id(&id).to_string())
    }

    /// What the window with this layout id hands its sound over as: what it said with
    /// `set_sound_key`, or else its instance (see [`State::instance_of`]).
    pub fn sound_key_of_id(&self, id: usize) -> Option<String> {
        let window = self.space.elements().find(|w| self.layout.id_of(w) == Some(id))?.clone();
        let said = window.toplevel().and_then(|t| crate::xr::sound_key_of(t.wl_surface()));
        said.or_else(|| self.instance_of(&window))
    }

    /// The key a SpatiMesh window's own sink is kept under: its client's process and its
    /// surface's protocol id, which Chromium knows of its own window too and routes each tab's
    /// sound by (`crate::audio::CHROMIUM_APP_ID`).
    ///
    /// Where the client's process cannot be read -- on the Mac, a Wayland client's socket says
    /// no process to the compositor -- the window's own word stands: Chromium says the same key
    /// with `spatiand_xr_surface_v1.set_sound_key` (patch 0020).
    pub fn window_sound_key_of_id(&self, id: usize, pid: Option<u32>) -> Option<String> {
        use smithay::reexports::wayland_server::Resource;
        let window = self.space.elements().find(|w| self.layout.id_of(w) == Some(id))?.clone();
        let surface = window.toplevel()?.wl_surface().clone();
        match pid {
            Some(pid) => Some(format!("wl:{}:{}", pid, surface.id().protocol_id())),
            None => crate::xr::sound_key_of(&surface).filter(|key| key.starts_with("wl:")),
        }
    }

    pub fn instance_of_id(&self, id: usize) -> Option<String> {
        let window = self.space.elements().find(|w| self.layout.id_of(w) == Some(id))?.clone();
        self.instance_of(&window)
    }

    /// The id as the window gave it. On the Mac and the Beam Pro, where the compositor cannot
    /// tell one process from another, Spatiand's own applications give theirs as
    /// `<app id>@<process>`, so that two films playing at once have a sound each.
    pub fn instance_of(&self, window: &smithay::desktop::Window) -> Option<String> {
        if let Some(x11) = window.x11_surface() {
            // X11's nearest equivalent, and the one desktop files are matched against.
            return Some(x11.class()).filter(|c| !c.trim().is_empty());
        }
        let surface = window.toplevel()?.wl_surface().clone();
        smithay::wayland::compositor::with_states(&surface, |states| {
            states
                .data_map
                .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>()
                .and_then(|d| d.lock().ok())
                .and_then(|d| d.app_id.clone())
        })
    }

    /// Ask a window to close itself.
    ///
    /// A request, not an order — that is the whole protocol. An application with unsaved work
    /// puts up its own dialog and stays, which is right, and is why this cannot report whether
    /// anything happened.
    ///
    /// Both protocols, and the X11 half was missing. An X11 window has no xdg toplevel, so
    /// asking only for one found nothing and sent nothing: the close button on VLC -- which
    /// only reaches us through XWayland -- did nothing at all, and the only way out was the
    /// application's own menu. X11's request is `WM_DELETE_WINDOW`, which is the same polite
    /// question; smithay destroys the window outright for the rare client that never said it
    /// understands one, which is what every X window manager does.
    pub fn close_window(&self, window: &smithay::desktop::Window) {
        if let Some(x11) = window.x11_surface() {
            if let Err(e) = x11.close() {
                log::warn!("could not ask an X11 window to close: {e}");
            }
        } else if let Some(toplevel) = window.toplevel() {
            toplevel.send_close();
        }
    }

    /// Close the connection of the application a window is of, for one that will not close and
    /// cannot be killed (`input_map::ForceClose`), and let its windows go as if it had ended.
    /// Whether there was one to close: never the room's own, which shows a host's windows, the
    /// phone's and the Mac's, nor the X server's.
    pub fn disconnect(&mut self, window: &smithay::desktop::Window) -> bool {
        use smithay::reexports::wayland_server::Resource;
        let client_of = |w: &smithay::desktop::Window| w.toplevel().and_then(|t| t.wl_surface().client());
        let Some(client) = client_of(window) else { return false };
        if client.get_data::<ClientState>().is_none_or(|c| c.own) {
            return false;
        }
        self.display_handle.backend_handle().kill_client(client.id(), DisconnectReason::ConnectionClosed);
        // At once: what it had is let go of by wayland-backend only as another client next says
        // something, and it may have been the only one.
        let its: Vec<_> = self.space.elements().filter(|w| client_of(w).is_some_and(|c| c.id() == client.id())).cloned().collect();
        for window in its {
            if let Some(toplevel) = window.toplevel() {
                crate::embed::gone(self, toplevel.wl_surface());
            }
            self.window_gone(&window);
        }
        true
    }

    /// Ask a window for a buffer of this many pixels.
    ///
    /// Only when the size is new: a resize drag asks every frame, and a configure the client
    /// has already been sent is one more thing for it to answer for no reason.
    ///
    /// Both protocols, for the same reason as [`Self::close_window`]. Asking only an xdg
    /// toplevel meant dragging an X11 window's corner grew its frame and left the application
    /// drawing at its old size inside it -- stretched, because the quad is sized by the
    /// buddy and the pixels by the client. X11 is told its size directly, at the origin like
    /// every other X11 configure here, because there is no screen for a position to be on.
    pub fn request_size(
        &self,
        window: &smithay::desktop::Window,
        size: smithay::utils::Size<i32, Logical>,
    ) {
        if let Some(x11) = window.x11_surface() {
            let mut sizing = self.x11_sizing.borrow_mut();
            let at = match sizing.iter().position(|(s, _)| s == x11) {
                Some(at) => at,
                None => {
                    sizing.push((x11.clone(), X11Sizing::default()));
                    sizing.len() - 1
                }
            };
            let known = &mut sizing[at].1;
            // It was asked for this, near enough, and said what it would be instead: that
            // stands, or the two of us ask and answer for ever, a frame each.
            if let Some((asked, _)) = known.refused {
                if (asked.w - size.w).abs() <= 8 && (asked.h - size.h).abs() <= 8 {
                    return;
                }
            }
            // The shape it keeps, if it has shown it keeps one: the same area, in that shape.
            let size = match known.aspect {
                Some(aspect) if aspect > 0.01 => {
                    let h = ((size.w as f64 * size.h as f64) / aspect).sqrt();
                    ((h * aspect).round() as i32, h.round() as i32).into()
                }
                _ => size,
            };
            if x11.geometry().size != size {
                known.refused = None;
                known.asked = Some((size, std::time::Instant::now()));
                if let Err(e) = x11.configure(smithay::utils::Rectangle::new((0, 0).into(), size))
                {
                    log::warn!("could not resize an X11 window: {e}");
                }
            }
        } else if let Some(toplevel) = window.toplevel() {
            // What was asked and not yet answered, as the window's commits answer it
            // (`keep_size_in_step`), not as it acks: the last configure it acked and committed
            // was the room's first offer to a window of a size of its own, which was then never
            // asked for exactly that, and a window that resized itself after the room had resized
            // it could not be asked back.
            // Not asked: the last asked and not answered yet; none in flight and the window is
            // that size; asked exactly this and answered with a size of its own, which it still is
            // (a drag held does not ask and is refused for ever, a frame each).
            let is = window.geometry().size;
            let proposed = toplevel.with_pending_state(|s| s.size);
            let ask = sizes_asked(toplevel, |asked| asked.ask(wh(size), wh(is), proposed.map(wh)));
            if ask {
                toplevel.with_pending_state(|s| s.size = Some(size));
                // Sent whatever smithay last sent: what is proposed now may be what it sent last
                // (the first offer) while what the window is, is not.
                if toplevel.is_initial_configure_sent() {
                    toplevel.send_configure();
                }
            }
        }
    }

    /// Give a window focus, and bring it to the front.
    ///
    /// Takes the window rather than a position, because raising reorders `Space::elements()`
    /// and any index taken before the raise refers to something else afterwards.
    ///
    /// An X11 window's keyboard focus is the surface XWayland draws it into. Looking only for
    /// an xdg toplevel meant an X11 window could be clicked, raised and highlighted and still
    /// never be given the keyboard, which stayed with whatever Wayland window had it last --
    /// and XWayland is sent no keys at all while none of its surfaces has focus. It is also
    /// raised in X's own stacking order, which is separate from ours and which nothing else
    /// here touches: every X11 window is configured at the same X origin, so they all overlap
    /// as far as X is concerned, and its idea of which is on top should be ours.
    /// Make the seat's keyboard focus agree with the window the layout says is focused.
    ///
    /// Run once a frame, and it closes a gap that was there from the beginning: a window
    /// arriving took focus in the *layout* — which is what draws the highlight, aims the
    /// pointer and chooses the controller mapping — and nothing told the seat. Only a click
    /// did that. So an application launched from the launcher and never clicked inside had no
    /// keyboard focus at all: a Bluetooth keyboard typed into the window that was in front
    /// before it, or into nothing, and a game with the X11 focus never set believed it was in
    /// the background and ignored its controller too.
    ///
    /// Reconciled against the last focus this set rather than against the seat's current one,
    /// because a client that has taken a keyboard grab for a menu *should* hold the keyboard
    /// and its grab declines to give it back. Comparing against the seat would disagree with
    /// the grab every frame and ask for the focus again on each one.
    /// Tell the window with the keyboard that it is the active one, and every other that it is
    /// not.
    ///
    /// Nothing said so to a Wayland window before -- only X11 windows were ever activated -- and
    /// a toolkit that goes by the protocol took every window for a background one. Qt does: its
    /// window shortcuts wait for an active window, so a terminal took typing and ignored
    /// Ctrl+Shift+C and Ctrl+Shift+V until something else happened to activate it.
    ///
    /// Run on every focus change and once a frame, because a new window is given the keyboard
    /// before it is in the space: at that moment there is nothing here to tell, and a window
    /// that is never refocused would never be told at all.
    ///
    /// Takes the focus rather than asking the keyboard for it. During a focus change the
    /// keyboard is locked by the change itself, and asking it then waits for ever -- which is
    /// how the first version of this stopped the session dead on the first window it opened.
    fn sync_activation(&self, focused: Option<&KeyboardFocus>) {
        use smithay::wayland::seat::WaylandFocus;
        let focused = focused.and_then(|f| f.wl_surface().map(|s| s.into_owned()));
        for window in self.space.elements() {
            let Some(toplevel) = window.toplevel() else { continue };
            let active = focused.as_ref() == Some(toplevel.wl_surface());
            let was =
                toplevel.with_pending_state(|s| s.states.contains(xdg_toplevel::State::Activated));
            if was == active {
                continue;
            }
            window.set_activated(active);
            // Before its first configure a window is told with that one, which carries whatever
            // is pending by then. **Before its first picture it is not told yet either**: until
            // then what is proposed is the room's first offer, and said a second time that is a
            // size asked for. Spatiand's own applications open at a size of their own and take
            // any later configure's size for one the room asks: SpatiPal, 1500x1000, made itself
            // 1280x800 when the keyboard went elsewhere while it started (2026-12-28). It is told
            // as it draws, with the size it is (`tell_owed`).
            if toplevel.is_initial_configure_sent() {
                let size = window.geometry().size;
                if size.w > 0 && size.h > 0 {
                    toplevel.send_pending_configure();
                } else {
                    activation_owed(toplevel, Some(true));
                }
            }
            log::debug!(
                "{} is {}active",
                self.app_id_of(window).unwrap_or_default(),
                if active { "" } else { "no longer " }
            );
        }
    }

    /// The buddy typed a key that went to a window: each backend's own way of the keyboard's
    /// (the Deck's, and the one the Beam Pro's and the Mac's loop share) says so.
    pub fn typed(&mut self) {
        self.typed_at = Some(std::time::Instant::now());
    }

    /// Whether the buddy typed into a window a moment ago ([`TYPING_KEEPS_KEYS`]).
    fn typing_now(&self) -> bool {
        self.typed_at.is_some_and(|at| at.elapsed() < TYPING_KEEPS_KEYS)
    }

    /// Whether something the assistant started by itself may still be opening its window.
    fn showing_coming(&mut self) -> bool {
        self.shown_unasked.retain(|(_, at)| at.elapsed() < SHOWING_ARRIVES);
        !self.shown_unasked.is_empty()
    }

    /// The assistant started `program`, one of Spatiand's applications, by itself, to show
    /// something (`own::open_own`).
    pub fn shown_by_the_assistant(&mut self, program: &str) {
        self.shown_unasked.push((program.to_string(), std::time::Instant::now()));
    }

    /// Whether `window` is the showing of something the assistant started by itself: of one of
    /// [`Self::shown_unasked`], by its program ("id.prasetya.spatiand.spatiloupe", on the Mac
    /// and the Beam Pro with "@<process>" after it), which then waits for no other window.
    fn is_shown_unasked(&mut self, window: &smithay::desktop::Window) -> bool {
        let Some(program) = self.instance_of(window).and_then(|id| id.split('@').next().and_then(|id| id.rsplit('.').next()).map(str::to_string)) else { return false };
        match self.shown_unasked.iter().position(|(p, _)| *p == program) {
            Some(at) => {
                self.shown_unasked.remove(at);
                true
            }
            None => false,
        }
    }

    pub fn settle_keyboard_focus(&mut self) {
        // Run every frame by every backend, which makes it the one place that is certain to be
        // reached: windows that have started saying they are picture in picture are pinned here.
        crate::pip::auto_pin(self);
        // A window held from the keyboard that has not said what it is in a moment is given it,
        // as any other new window is; one gone is let go.
        if !self.focus_held.is_empty() {
            use smithay::utils::IsAlive;
            let held = std::mem::take(&mut self.focus_held);
            for (window, since) in held {
                if !window.alive() {
                    continue;
                }
                if since.elapsed() >= FOCUS_HELD_MOST {
                    self.layout.focus(&window);
                } else {
                    self.focus_held.push((window, since));
                }
            }
        }
        // And places whose host went without a word are forgotten here.
        crate::embed::tidy(self);
        let focus = self.seat.get_keyboard().and_then(|k| k.current_focus());
        self.sync_activation(focus.as_ref());
        let focused = self
            .space
            .elements()
            .find(|w| self.layout.is_focused(w) && !self.layout.is_hidden(w))
            .cloned();
        let wanted = focused.as_ref().and_then(|w| self.keyboard_target_for(w));
        if wanted == self.focus_settled {
            return;
        }
        match focused.filter(|_| wanted.is_some()) {
            Some(window) => self.focus_window(&window),
            // Nothing left to type into. Saying so matters for an X11 window: the focus it was
            // given lives in the X server and outlives the window unless it is taken back.
            None => {
                if let Some(keyboard) = self.seat.get_keyboard() {
                    keyboard.set_focus(self, None, smithay::utils::SERIAL_COUNTER.next_serial());
                }
                self.focus_settled = None;
            }
        }
    }

    /// What the seat should be given for a window: the window inside one of its places when the
    /// buddy last pressed there (`crate::embed`), else the window itself.
    pub(crate) fn keyboard_target_for(&self, window: &smithay::desktop::Window) -> Option<KeyboardFocus> {
        use smithay::wayland::seat::WaylandFocus;
        if let Some(inside) = window.wl_surface().and_then(|s| crate::embed::keyboard_inside(self, &s)) {
            return Some(KeyboardFocus::Wayland(inside));
        }
        Self::keyboard_target(window)
    }

    /// What the seat should be given for a window: the X11 window itself where there is one.
    fn keyboard_target(window: &smithay::desktop::Window) -> Option<KeyboardFocus> {
        if let Some(x11) = window.x11_surface() {
            // An X11 window with no surface yet cannot be typed into: XWayland has nothing to
            // deliver to. It gets the keyboard on the frame after its surface arrives.
            return x11
                .wl_surface()
                .map(|_| KeyboardFocus::X11(x11.clone()));
        }
        window
            .toplevel()
            .map(|t| KeyboardFocus::Wayland(t.wl_surface().clone()))
    }

    /// Whether this window is the room: an application drawing the eye views itself, on a
    /// host that can still be heard.
    ///
    /// **A quiet host's room is not the room.** Its last picture stays on the surface, and
    /// drawn round the buddy it is a world that stopped moving while the head did -- for the
    /// fifteen seconds it took the link to be given up, every time the network dropped. Left
    /// out, the buddy's own environment is back in a moment; heard again, it returns by
    /// itself, because this is asked every frame.
    pub fn is_room(&self, window: &smithay::desktop::Window, surface: &WlSurface) -> bool {
        if !crate::xr::state_of(surface).is_projection() {
            return false;
        }
        // Put away with the hide button: not drawn and not pointed at, as a window put away is
        // not, while the application carries on. The buddy's own environment is back at once,
        // because this is asked every frame. (The owner, 2026-11-25: "the room app never able
        // to be hid".)
        if self.layout.is_hidden(window) {
            return false;
        }
        if self.quiet_hosts.is_empty() {
            return true;
        }
        !self.app_id_of(window).is_some_and(|id| {
            self.quiet_hosts.iter().any(|prefix| id.starts_with(prefix.as_str()))
        })
    }

    /// The application a surface is of ([`AppKey`]). None for the room's own connections, whose
    /// windows are a host's, the phone's or the Mac's and never one application: on Linux and
    /// Android they had this process's credentials, and were left out for that.
    fn app_of_surface(&self, surface: &WlSurface) -> Option<AppKey> {
        use smithay::reexports::wayland_server::Resource;
        self.app_of_client(&surface.client()?)
    }

    /// The application at the other end of a connection: see [`Self::app_of_surface`].
    pub fn app_of_client(&self, client: &smithay::reexports::wayland_server::Client) -> Option<AppKey> {
        if client.get_data::<ClientState>().is_some_and(|c| c.own) {
            return None;
        }
        match self.client_pid(client) {
            // Never this process: a remote host's picture arrives over a socket pair.
            Some(pid) if pid == std::process::id() => None,
            Some(pid) => Some(AppKey::Process(pid)),
            None => Some(AppKey::Connection(client.id())),
        }
    }

    /// The application a window is of: its X11 window's `_NET_WM_PID`, or its surface's
    /// ([`Self::app_of_surface`]).
    pub fn app_of(&self, window: &smithay::desktop::Window) -> Option<AppKey> {
        if let Some(x11) = window.x11_surface() {
            return self.x11_pids.get(&x11.window_id()).copied().flatten().map(AppKey::Process);
        }
        let surface = window.toplevel()?.wl_surface().clone();
        self.app_of_surface(&surface)
    }

    /// The applications whose own picture is the room: a game drawing through the OpenXR runtime,
    /// a page's WebXR session in SpatiMesh.
    fn room_apps(&self) -> std::collections::HashSet<AppKey> {
        use smithay::wayland::seat::WaylandFocus;
        self.space
            .elements()
            .filter_map(|window| {
                let surface = window.wl_surface()?.into_owned();
                if !self.is_room(window, &surface) {
                    return None;
                }
                self.app_of_surface(&surface)
            })
            .collect()
    }

    /// Whether a window is the flat window of an application that is drawing the room: Unreal's
    /// own "(Shipping)" window mirroring the headset, which is not something to look at or switch
    /// to -- the picture it shows is the room already; SpatiMesh's browser behind a page's session.
    pub fn is_vr_companion(&self, window: &smithay::desktop::Window, room_apps: &std::collections::HashSet<AppKey>) -> bool {
        use smithay::wayland::seat::WaylandFocus;
        if room_apps.is_empty() {
            return false;
        }
        if window.wl_surface().is_some_and(|s| crate::xr::state_of(&s).is_projection()) {
            return false;
        }
        self.app_of(window).is_some_and(|app| room_apps.contains(&app))
    }

    /// Put away the windows of a game that is the room, once, as they appear. They stay running.
    ///
    /// And bring them back when it is the room no longer: a page's WebXR session in SpatiMesh ends
    /// and the browser's windows are what the buddy was using, a game leaves its VR mode and goes
    /// on flat. They used to stay put away, to be found again in the window list. They come back
    /// where they stood, as the room moved no window meanwhile (`WindowLayout::bring_back`).
    pub fn hide_vr_companions(&mut self) {
        let apps = self.room_apps();
        if !self.companions_put_away.is_empty() {
            use smithay::utils::IsAlive;
            let put_away = std::mem::take(&mut self.companions_put_away);
            for window in put_away {
                if !window.alive() {
                    continue;
                }
                if self.app_of(&window).is_some_and(|app| apps.contains(&app)) {
                    self.companions_put_away.push(window);
                } else if self.layout.is_hidden(&window) {
                    log::info!("showing {:?} again: its application is no longer the room", self.display_title(&window));
                    self.bring_back_window(&window);
                }
            }
        }
        if apps.is_empty() {
            return;
        }
        let companions: Vec<_> = self
            .space
            .elements()
            .filter(|w| !self.layout.is_hidden(w) && self.is_vr_companion(w, &apps))
            .cloned()
            .collect();
        for window in companions {
            log::info!("hiding {:?}: it belongs to an application that is drawing the room", self.display_title(&window));
            self.hide_window(&window);
            self.companions_put_away.push(window);
        }
    }

    pub fn focus_window(&mut self, window: &smithay::desktop::Window) {
        self.layout.focus(window);
        // Raised and no more: which window is the active one is told with the keyboard's going
        // there (`sync_activation`, from `focus_changed`), which goes by what each was last told.
        // Raised as active, every window had that noted here with nothing sent, and none was told:
        // the one pressed never that it is the active one, the one left never that it is not.
        self.space.raise_element(window, false);
        for other in self.space.elements().filter(|w| *w != window) {
            if let Some(x11) = other.x11_surface() {
                let _ = x11.set_activated(false);
            }
        }
        if let Some(x11) = window.x11_surface() {
            if let Some(wm) = self.xwm.as_mut() {
                if let Err(e) = wm.raise_window(x11) {
                    log::warn!("could not raise an X11 window: {e}");
                }
            }
        }
        let target = self.keyboard_target_for(window);
        if let Some(target) = target {
            let Some(keyboard) = self.seat.get_keyboard() else {
                return;
            };
            // The window losing the keyboard is told so, which for an X11 window means taking
            // `_NET_WM_STATE_FOCUSED` off it. Smithay's `leave` gives back X's input focus but
            // not that property, and a Wine window left wearing it believes it is still in
            // front: two windows both convinced they are focused is how a game ends up
            // ignoring a keyboard that is being typed on.
            if let Some(KeyboardFocus::X11(old)) = keyboard.current_focus() {
                if KeyboardFocus::X11(old.clone()) != target {
                    if let Err(e) = old.set_activated(false) {
                        log::warn!("could not unfocus an X11 window: {e}");
                    }
                }
            }
            if let KeyboardFocus::X11(x11) = &target {
                if let Err(e) = x11.set_activated(true) {
                    log::warn!("could not activate an X11 window: {e}");
                }
            }
            self.focus_settled = Some(target.clone());
            keyboard.set_focus(
                self,
                Some(target),
                smithay::utils::SERIAL_COUNTER.next_serial(),
            );
        }
    }

    /// Tell every surface it may draw the next frame -- menus included.
    ///
    /// The menus are the point. A frame callback is how a toolkit is told "your last frame was
    /// shown, paint the next one", and Qt will not paint a surface until it has had one.
    /// Sending them only to windows meant a menu was created, configured, and then waited for
    /// ever for permission to draw: the log said the client had asked for a menu and committed
    /// nothing, and from inside the headset it looked exactly like a button that did nothing.
    ///
    /// A popup is a separate surface with its own callbacks, so a window's own `send_frame`
    /// does not reach it -- it walks the window's subsurfaces and stops there. This is the
    /// whole difference, and it took a client written by hand to find it: that one painted
    /// immediately without waiting to be asked, which is why it worked and every real
    /// application did not.
    pub fn send_frames(&self, output: &Output, time: std::time::Duration) {
        self.tell_hands();
        use smithay::desktop::utils::send_frames_surface_tree;
        use smithay::wayland::seat::WaylandFocus;
        // The pointer's own picture too: the X server puts no second one there before it is told.
        if let Some(pointer) = &self.pointer_set {
            send_frames_surface_tree(pointer, output, time, Some(std::time::Duration::ZERO), |_, _| Some(output.clone()));
        }
        // And the picture of what is being dragged, which is no window's either: one that moves
        // stood at its first frame for as long as the drag went on.
        if let Some(picture) = self.drag_icon.as_ref().filter(|s| smithay::reexports::wayland_server::Resource::is_alive(*s)) {
            send_frames_surface_tree(picture, output, time, Some(std::time::Duration::ZERO), |_, _| Some(output.clone()));
        }
        for window in self.space.elements() {
            window.send_frame(output, time, Some(std::time::Duration::ZERO), |_, _| {
                Some(output.clone())
            });
            let Some(surface) = window.wl_surface() else {
                continue;
            };
            for (popup, _) in smithay::desktop::PopupManager::popups_for_surface(&surface) {
                send_frames_surface_tree(
                    popup.wl_surface(),
                    output,
                    time,
                    Some(std::time::Duration::ZERO),
                    |_, _| Some(output.clone()),
                );
            }
        }
        // And an X11 application's menus, which are windows nobody manages and so are in
        // neither list above. XWayland times an application's drawing by these: without them
        // a menu that draws itself with the GPU -- Steam's -- showed the blank it was made
        // with and waited, a black box where its rows should have been.
        for x11 in &self.x11_popups {
            if let Some(surface) = x11.wl_surface() {
                send_frames_surface_tree(&surface, output, time, Some(std::time::Duration::ZERO), |_, _| {
                    Some(output.clone())
                });
            }
        }
    }

    /// The picture that is set for the pointer is another one, or has just been drawn.
    fn look_at_pointer(&mut self) {
        let shape = |surface: &WlSurface| {
            let picture = pointer_picture::of(surface).filter(|picture| !picture.plain)?;
            Some((surface.clone(), picture.hotspot))
        };
        self.pointer_shape = self.pointer_set.as_ref().and_then(shape);
    }

    /// Collect every `wp_presentation` feedback a client has committed and is waiting on.
    ///
    /// Taken when the frame is queued and answered when the flip completes, because those are
    /// two different moments and the whole value of the protocol is in the gap between them.
    /// Answering at queue time would report the compositor's intention rather than the
    /// display's behaviour, which is the thing the client already knows.
    pub fn take_presentation_feedback(
        &self,
    ) -> Vec<smithay::wayland::presentation::PresentationFeedbackCallback> {
        use smithay::desktop::utils::with_surfaces_surface_tree;
        use smithay::wayland::seat::WaylandFocus;
        let mut out = Vec::new();
        let mut take = |surface: &WlSurface| {
            with_surfaces_surface_tree(surface, |_surface, states| {
                let mut cached = states
                    .cached_state
                    .get::<smithay::wayland::presentation::PresentationFeedbackCachedState>();
                out.append(&mut cached.current().callbacks);
            });
        };
        for window in self.space.elements() {
            let Some(surface) = window.wl_surface() else {
                continue;
            };
            take(&surface);
            for (popup, _) in smithay::desktop::PopupManager::popups_for_surface(&surface) {
                take(popup.wl_surface());
            }
        }
        for x11 in &self.x11_popups {
            if let Some(surface) = x11.wl_surface() {
                take(&surface);
            }
        }
        out
    }

    /// Every open window, for the switcher.
    ///
    /// Titles rather than handles: the shell has no window type and is not being given one.
    /// A window that has not named itself is listed by what it is rather than left blank --
    /// an unlabelled row in a switcher is indistinguishable from a bug.
    ///
    /// **Everything, hidden windows and rooms included.** A hidden window has nothing on screen
    /// to press, so this list is how it comes back; and a VR application that fills the view
    /// has no title bar, so this list is how it is ended. Leaving either out is leaving it
    /// running with no way to reach it.
    pub fn open_windows(&self) -> Vec<spatiand_shell::WindowEntry> {
        let room_apps = self.room_apps();
        self.space
            .elements()
            .filter_map(|window| {
                if self.is_vr_companion(window, &room_apps) {
                    return None;
                }
                // The inside of another window's place is part of that one, not a window to go to.
                if crate::embed::is_guest_window(self, window) {
                    return None;
                }
                let id = self.layout.id_of(window)?;
                let title = self.display_title(window);
                Some(spatiand_shell::WindowEntry {
                    id,
                    title,
                    current: self.layout.is_focused(window),
                    hidden: self.layout.is_hidden(window),
                    pinned: self.layout.is_pinned(window),
                    room: Self::is_environment(window),
                    // A screen of a Mac's, its own or a host's, is announced as a window of an
                    // application called this; see the Mac app's `MacScreens`.
                    screen: self.app_id_of(window).is_some_and(|a| a.ends_with(".spatiand.screen")),
                    heading: false,
                })
            })
            .collect()
    }

    /// Put a window away: not drawn, not pointed at, still running. Its sound goes on too.
    ///
    /// If it had the keyboard, that goes to the window still showing that was used last before
    /// it -- a keystroke typed into something nobody can see is worse than one that goes nowhere.
    pub fn hide_window(&mut self, window: &smithay::desktop::Window) {
        self.layout.set_hidden(window, true);
        self.tell_away(window);
        if !self.layout.is_focused(window) {
            return;
        }
        match self.used_before(window).filter(|next| !Self::is_environment(next)) {
            Some(next) => self.focus_window(&next),
            None => {
                if let Some(keyboard) = self.seat.get_keyboard() {
                    self.focus_settled = None;
                    keyboard.set_focus(self, None, smithay::utils::SERIAL_COUNTER.next_serial());
                }
            }
        }
    }

    /// The window that has the keyboard next as `window` closes or is put away: of those on show,
    /// the one used last before it (each is raised in the `Space` as it is given the keyboard) --
    /// one that is the room only where there is no other.
    pub(crate) fn used_before(&self, window: &smithay::desktop::Window) -> Option<smithay::desktop::Window> {
        let on_show = || {
            self.space
                .elements()
                .rev()
                .filter(|w| *w != window && self.layout.get(w).is_some() && !self.layout.is_hidden(w))
        };
        on_show().find(|w| !Self::is_environment(w)).or_else(|| on_show().next()).cloned()
    }

    /// A window has gone: out of the room, and the keyboard, if it had it, to the one used before
    /// it. The layout by itself hands it to any window it has a place for -- one put away among
    /// them, and then nobody had it.
    fn window_gone(&mut self, window: &smithay::desktop::Window) {
        if let Some(id) = self.layout.id_of(window) {
            self.departed_windows.push(id);
        }
        let next = if self.layout.is_focused(window) { self.used_before(window) } else { None };
        self.layout.remove(window);
        self.space.unmap_elem(window);
        if let Some(next) = next {
            self.layout.focus(&next);
        }
    }

    /// Bring a hidden window back where it was, in front of whatever is there now: a window
    /// called is one the buddy wants to see.
    ///
    /// One with no place in the room is given one where he looks, as a new window is: what was
    /// inside another window's place and did not close with it ([`Self::place_left_over`]).
    pub fn show_window(&mut self, window: &smithay::desktop::Window) {
        self.place_left_over(window);
        self.layout.set_hidden(window, false);
        self.layout.bring_to_front(window);
        self.tell_away(window);
    }

    /// **A window left over from a place that has gone** (`crate::embed`) is a window of the
    /// room's from when he calls it. It was asked to close as the place went, and had none of its
    /// own; one that stays -- a page that asks first, a program that does not answer -- ran on
    /// unseen, and chosen from the list it had the keyboard, unseen still. Not placed as the
    /// other window closes: nearly every one closes a moment after, and would show for that moment.
    fn place_left_over(&mut self, window: &smithay::desktop::Window) {
        if self.layout.get(window).is_none() && !crate::embed::is_guest_window(self, window) {
            self.layout.place(window, self.spawn_yaw);
        }
    }

    /// Whether a window is in the buddy's view now, by the room's one rule for that
    /// ([`crate::window::seen_from`], which says of a new window that it "opened to your left"):
    /// its middle, or a quarter of its width past it, in the glasses' field. A window standing edge
    /// to edge beside the one he looks at is in view by it.
    fn in_view(&self, window: &smithay::desktop::Window) -> bool {
        let (yaw, pitch, fov_deg) = self.view;
        self.layout.get(window).is_some_and(|placement| crate::window::seen_from(yaw, pitch, &placement, fov_deg) == crate::window::Seen::InView)
    }

    /// **A window its application calls** ([`XdgActivationHandler`]): one the buddy asked that
    /// application for -- a profile chosen in SpatiMesh's menu that has a window already, a tab a
    /// link went to in another window. Nothing answered that until 2026-12-29, and nothing
    /// happened: the owner chose a profile whose window stood behind others and "can't open" it.
    ///
    /// In his view it comes to the front where it stands, which keeps what he arranged. Out of
    /// his view, or put away, it comes before him as a window chosen from the list of windows
    /// does: turned to where he looks, then shown, which puts it in front of what is there. The
    /// keyboard goes to it either way. One that has the keyboard already is left alone:
    /// applications call the window being used at every turn. So is where a window stands while
    /// something is dragged: SpatiMesh calls the window a dragged tab comes onto, which is under
    /// the pointer then, and one moved from there takes the place the tab is let go of with it.
    /// What a SpatiMesh the room starts is given in its environment, to call a window with
    /// (`XDG_ACTIVATION_TOKEN`, as a desktop gives what it starts): nothing for any other program.
    ///
    /// SpatiMesh that is running already is not started twice: the new start hands what it was
    /// to open -- a link an application asked for, the assistant's, a host's -- to the running
    /// one and ends, and the link opens as a tab of a window that may be behind the buddy or put
    /// away. Chromium hands the token on with it and calls that window by it; without one it
    /// has only the token of an application that is not the one being used, which is worth
    /// nothing (`token_created`), and the link opened where nobody saw it.
    ///
    /// Chromium reads it where it is built as Linux -- the Deck, other Linux and the phone. On
    /// the Mac, built as macOS with the Linux UI, that reading is compiled out
    /// (`BUILDFLAG(IS_LINUX)` in `startup_browser_creator_impl.cc`): a patch for the next build
    /// of SpatiMesh there; until then the token goes unused there, and is forgotten.
    pub fn launch_token(&mut self, app: &spatiand_shell::AppEntry) -> Vec<(String, String)> {
        if !crate::own::is_spatimesh(app) {
            return Vec::new();
        }
        vec![("XDG_ACTIVATION_TOKEN".to_string(), self.token_to_call_with())]
    }

    /// A token of the room's own making that calls a window ([`Self::call_window`]) for as long
    /// as one of an application's does (`CALLED_WITHIN`), once. Ones never used are dropped here.
    pub fn token_to_call_with(&mut self) -> String {
        self.xdg_activation_state.retain_tokens(|_, made| made.timestamp.elapsed() <= CALLED_WITHIN);
        let (token, _) = self.xdg_activation_state.create_external_token(None);
        token.as_str().to_string()
    }

    pub fn call_window(&mut self, window: &smithay::desktop::Window) {
        if Self::is_environment(window) || crate::embed::is_guest_window(self, window) {
            return;
        }
        let hidden = self.layout.is_hidden(window);
        if self.layout.is_focused(window) && !hidden {
            return;
        }
        let stays = self.layout.is_pinned(window) || (!hidden && (self.dragging || self.in_view(window)));
        if !stays {
            if let Some(mut placement) = self.layout.get(window) {
                (placement.yaw, placement.pitch) = (self.spawn_yaw, crate::window::clamp_pitch(self.layout.view_pitch));
                self.layout.set(window, placement);
            }
        }
        log::info!(
            "a window of {} is called by its application: {}",
            self.app_id_of(window).unwrap_or_default(),
            if stays { "to the front where it stands" } else { "brought before the buddy" }
        );
        self.show_window(window);
        self.focus_window(window);
    }

    /// Bring a window put away while its application was the room back where it stood
    /// (`WindowLayout::bring_back`), and tell it so.
    pub fn bring_back_window(&mut self, window: &smithay::desktop::Window) {
        self.layout.bring_back(window);
        self.tell_away(window);
    }

    /// Pin a window to the glass, or let it go back to where it was in the room.
    ///
    /// A room cannot be pinned: it has no picture to put in a corner, and it is the one window
    /// the buddy cannot point at to undo it.
    pub fn pin_window(&mut self, window: &smithay::desktop::Window, pinned: bool) {
        if pinned && Self::is_environment(window) {
            return;
        }
        if pinned {
            self.place_left_over(window);
        }
        self.layout.set_pinned(window, pinned);
        // Pinned, it is out of hiding.
        self.tell_away(window);
        log::info!(
            "{} {:?}",
            if pinned { "pinned" } else { "unpinned" },
            self.title_of(window).unwrap_or_default()
        );
    }

    /// **Tell a window whether it is away** -- put away by the room and shown nowhere else --
    /// in xdg-shell's own word, the toplevel state `suspended` (version 6). An application that
    /// heeds it stops drawing: Chromium takes the window for hidden, and its pages with it --
    /// behind a page's WebXR session the browser's other windows drew their pages at the room's
    /// rate, unseen -- but for the page that holds the session, which it keeps visible. It is told
    /// the state has gone the moment it is brought back, so that it draws at once; how long its
    /// first picture then takes is said ([`Self::drew_after_shown`]).
    ///
    /// Told where a window is put away or brought back ([`Self::hide_window`], `show_window`,
    /// `bring_back_window`, `pin_window`, a window pinned for saying it is picture in picture)
    /// and where one starts or stops being shown elsewhere ([`Self::shown_elsewhere`]); never on
    /// a frame. Its frame callbacks go on as every window's (`send_frames`): an X11 game's mirror
    /// waits on them, and withholding them is not what this is.
    ///
    /// Told nothing: an X11 window, which has no such state, and a client that bound
    /// `xdg_wm_base` below version 6, which may not be sent it ([`away_to_tell`]).
    ///
    /// **The room's own connection is told as well**: its windows are a host's, the phone's own
    /// apps' and the Mac's, whose pictures come from elsewhere and went on coming for nobody --
    /// its client reads the state (`remote::client::Client::away_changed`) and has the host, the
    /// phone or the Mac stop making them. It was told nothing until 2026-12-24, and every such
    /// window was drawn, captured, encoded and sent while put away.
    ///
    /// **The windows inside its places go with it** (`crate::embed`): SpatiMesh's viewer of a PDF
    /// in SpatiLoupe's window, a page in another application's. Such a window has no place of its
    /// own among the windows, is never hidden itself, and drew on while its holder was put away;
    /// it is away with its holder, and told so here, and as it goes into a place or comes out of
    /// one ([`crate::embed`]'s `go_in`, `come_out`).
    pub fn tell_away(&mut self, window: &smithay::desktop::Window) {
        self.tell_away_within(window, PLACES_DEEP);
    }

    /// [`Self::tell_away`], and the windows inside its places `deeper` levels down at most: two
    /// clients' windows could each name the other's place, and that went round for ever.
    fn tell_away_within(&mut self, window: &smithay::desktop::Window, deeper: usize) {
        self.tell_away_one(window);
        use smithay::wayland::seat::WaylandFocus;
        let Some(holder) = window.wl_surface().map(|s| s.into_owned()) else { return };
        if deeper == 0 {
            return;
        }
        let guests: Vec<smithay::desktop::Window> = self
            .embeds
            .slots
            .iter()
            .filter(|slot| slot.host == holder)
            .filter_map(|slot| slot.guest.as_ref())
            .filter_map(|guest| self.space.elements().find(|w| w.wl_surface().is_some_and(|s| *s == *guest)).cloned())
            .collect();
        for guest in guests {
            self.tell_away_within(&guest, deeper - 1);
        }
    }

    /// Whether a window is put away in the room: hidden itself, or the inside of a place in a
    /// window that is (as far up as places go inside places) -- or of a place that is not shown:
    /// one of no size, as SpatiLoupe makes the PDF's while its carousel slides, or one whose
    /// rectangle its holder has yet to commit. Neither is drawn ([`crate::embed::guests_of`]).
    fn put_away(&self, window: &smithay::desktop::Window) -> bool {
        use smithay::wayland::seat::WaylandFocus;
        if self.layout.is_hidden(window) {
            return true;
        }
        let mut inside = window.wl_surface().map(|s| s.into_owned());
        for _ in 0..PLACES_DEEP {
            let Some(host) = inside.as_ref().and_then(|s| crate::embed::host_of(self, s)) else { return false };
            if !inside.as_ref().is_some_and(|s| crate::embed::place_shows(self, s)) {
                return true;
            }
            let Some(holder) = self.space.elements().find(|w| w.wl_surface().is_some_and(|s| *s == host)) else { return false };
            if self.layout.is_hidden(holder) {
                return true;
            }
            inside = Some(host);
        }
        false
    }

    /// [`Self::tell_away`] for the window alone.
    fn tell_away_one(&mut self, window: &smithay::desktop::Window) {
        use smithay::reexports::wayland_server::Resource;
        use smithay::utils::IsAlive;
        let toplevel = window.toplevel().filter(|t| t.alive()).cloned();
        let told = away_to_tell(
            toplevel.as_ref().map(|t| t.version()),
            self.put_away(window),
            self.shown_elsewhere(window),
        );
        let (Some(away), Some(toplevel)) = (told, toplevel) else { return };
        let was = toplevel.with_pending_state(|s| s.states.contains(xdg_toplevel::State::Suspended));
        if was == away {
            return;
        }
        // With the size the window is, as every configure of the room's (`keep_size_in_step`).
        toplevel.with_pending_state(|s| {
            if away {
                s.states.set(xdg_toplevel::State::Suspended);
            } else {
                s.states.unset(xdg_toplevel::State::Suspended);
            }
        });
        // Before its first configure a window is told with that one, which carries whatever is
        // pending by then.
        if toplevel.is_initial_configure_sent() {
            toplevel.send_pending_configure();
        }
        let surface = toplevel.wl_surface().clone();
        self.shown_again.retain(|(s, ..)| *s != surface && s.alive());
        if away {
            log::info!("{:?} is told it is away (suspended): it is shown nowhere", self.display_title(window));
        } else {
            log::info!("{:?} is told it is shown again", self.display_title(window));
            let drawn = smithay::backend::renderer::utils::with_renderer_surface_state(&surface, |s| s.current_commit());
            self.shown_again.push((surface, std::time::Instant::now(), drawn));
        }
    }

    /// **A window's proposed size kept in step with the size it is**, at each of its commits:
    /// whatever the room tells it next -- its focus come or gone, its being put away or brought
    /// back, its decoration -- goes with the size it has, never with a size nobody meant. Every
    /// configure carries a size, and smithay's is the last one sent: for a window that chose its
    /// own, the room's first offer (1280x800), which the Rust SDK -- it opens its windows at their
    /// own size -- took for a resize as the focus came and went. Not for a window full screen or
    /// maximised, which is the size the room says, nor for the inside of a place, which is the
    /// place's size ([`crate::embed`]), nor while a configure is yet to be acked.
    ///
    /// **Nor while a resize the room asked is in flight** (`spatiand_stream::sizes`): a picture of the size
    /// the window was, or of a size asked on the way to the last, is no answer to it, and the size
    /// last asked stays proposed. A client may ack first and draw later -- the room's own client
    /// acks each configure at once, and a host's pictures at the new size come a while after:
    /// taken for the answer, the next configure for any reason asked the host for its old size,
    /// and a window resized by the handles was resized back. The size last asked is the answer;
    /// another is a size of its own (a terminal's grid, a shape it keeps), followed, and kept as
    /// its answer to what was asked. A window that stays the size it was is asked the room's
    /// size again with each configure, as it always was.
    fn keep_size_in_step(&self, window: &smithay::desktop::Window) {
        let Some(toplevel) = window.toplevel() else { return };
        let size = window.geometry().size;
        if size.w <= 0 || size.h <= 0 || !toplevel.is_initial_configure_sent() || crate::embed::is_guest(self, toplevel.wl_surface()) {
            return;
        }
        let acked = smithay::wayland::compositor::with_states(toplevel.wl_surface(), |states| {
            states
                .data_map
                .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>()
                .and_then(|data| data.lock().ok().map(|d| d.pending_configures().is_empty()))
                .unwrap_or(false)
        });
        if !acked {
            return;
        }
        let proposed = toplevel.with_pending_state(|s| s.size);
        if !sizes_asked(toplevel, |asked| asked.drawn(wh(size), proposed.map(wh))) {
            return;
        }
        toplevel.with_pending_state(|s| {
            let floating = !s.states.contains(xdg_toplevel::State::Fullscreen) && !s.states.contains(xdg_toplevel::State::Maximized);
            if floating && s.size != Some(size) {
                s.size = Some(size);
            }
        });
    }

    /// Tells a window what it was not told before its first picture ([`Self::sync_activation`]):
    /// that it is the active one, or no longer -- now that it has drawn, and what is proposed to
    /// it is the size it is ([`Self::keep_size_in_step`], just before this at each commit). While
    /// another size is still proposed (a configure yet to be acked, a size the room asked and it
    /// has not drawn), not yet: at a later commit, or with that size's own configure.
    fn tell_owed(&self, window: &smithay::desktop::Window) {
        let Some(toplevel) = window.toplevel() else { return };
        let size = window.geometry().size;
        if size.w <= 0 || size.h <= 0 || !activation_owed(toplevel, None) {
            return;
        }
        if toplevel.with_pending_state(|s| s.size).is_some_and(|proposed| proposed != size) {
            return;
        }
        activation_owed(toplevel, Some(false));
        toplevel.send_pending_configure();
    }

    /// Whether a window put away in the room is still shown somewhere: on a Mac in 2D mode the
    /// session's windows are the Mac's to show, put away in the room or not (`mac::desk`), and
    /// none is away. Nothing else reads a hidden window's picture -- the device's own screen, a
    /// window's recording and the assistant's pictures take the windows on show (`scene`), and
    /// let go of one that is put away.
    fn shown_elsewhere(&self, _window: &smithay::desktop::Window) -> bool {
        #[cfg(target_os = "macos")]
        if crate::mac::desk::showing() {
            return true;
        }
        false
    }

    /// Tell every window whether it is away: where what shows them changes for all at once (the
    /// Mac's 2D mode begun or ended).
    pub fn tell_all_away(&mut self) {
        let windows: Vec<smithay::desktop::Window> = self.space.elements().cloned().collect();
        for window in windows {
            self.tell_away(&window);
        }
    }

    /// The first new picture of a window told it is shown again ([`Self::tell_away`]): how long
    /// it took is said, once.
    fn drew_after_shown(&mut self, root: &WlSurface) {
        use smithay::wayland::seat::WaylandFocus;
        let Some(at) = self.shown_again.iter().position(|(s, ..)| s == root) else { return };
        let drawn = smithay::backend::renderer::utils::with_renderer_surface_state(root, |s| s.current_commit());
        if drawn == self.shown_again[at].2 {
            return;
        }
        let (_, since, _) = self.shown_again.swap_remove(at);
        let title = self.space.elements().find(|w| w.wl_surface().is_some_and(|s| *s == *root)).map(|w| self.display_title(w));
        log::info!("{:?} drew again {} ms after it was told it is shown", title.unwrap_or_default(), since.elapsed().as_millis());
    }

    /// Whether this window has become the room rather than a thing in it.
    ///
    /// See [`crate::xr::XrState::is_environment`]. A window holding an immersive layer has no
    /// panel, cannot be pointed at and cannot be switched to, so counting it produced a status
    /// bar reading "2 windows" for a player showing one film — which is the normal shape for
    /// immersive video, not an odd one.
    pub fn is_environment(window: &smithay::desktop::Window) -> bool {
        use smithay::wayland::seat::WaylandFocus;
        window
            .wl_surface()
            .map(|s| crate::xr::state_of(&s).is_environment())
            .unwrap_or(false)
    }

    /// How many windows the buddy would say are open.
    ///
    /// Not `space.elements().count()`, which counts the sky.
    pub fn window_count(&self) -> usize {
        self.space
            .elements()
            .filter(|w| !Self::is_environment(w))
            .count()
    }

    /// Tell clients how often the world is redrawn.
    ///
    /// The size stays a window's size; only the rate is real. A media player picking a
    /// deinterlacer or a frame-doubling mode reads this, and 60 when the glasses are running
    /// at 72 is the kind of small lie that shows up as judder.
    pub fn set_screen_refresh(&self, refresh_mhz: i32) {
        let current = self.screen.current_mode();
        if current.map(|m| m.refresh) == Some(refresh_mhz) {
            return;
        }
        let mode = OutputMode {
            size: current.map(|m| m.size).unwrap_or(DEFAULT_WINDOW_SIZE.into()),
            refresh: refresh_mhz,
        };
        self.screen.change_current_state(Some(mode), None, None, None);
        self.screen.set_preferred(mode);
    }

    /// Keep the screen at least as big as the biggest window.
    ///
    /// X11 has a screen and a pointer that lives on it, and a pointer cannot leave it. XWayland
    /// takes its screen from the outputs it is shown, which here is one output the size of a
    /// window — so an X11 window dragged bigger than that had a corner the pointer could not
    /// reach. Measured on the Deck: a window 1804x1174 on a screen `xdpyinfo` reported as
    /// 1280x800, with the compositor sending a click at 1786,1162 and the X server putting the
    /// cursor wherever its edge was instead. The application draws its own cursor from what the
    /// X server tells it, which is why the window resized and the pointer did not follow.
    ///
    /// Grown to fit rather than simply made huge, because the screen's size is also the answer
    /// to "how big is the display": Wine hands it to a Windows game as the desktop size, and a
    /// game that opens at the desktop size would then open at whatever arbitrary maximum was
    /// chosen here. A screen that is exactly as big as the largest window is both true and the
    /// smallest thing that works.
    ///
    /// It shrinks back, so closing a large window does not leave every game after it opening at
    /// that size for the rest of the session.
    pub fn fit_screen_to_windows(&mut self) {
        // A mode is in physical pixels and a window's geometry is logical, and here they are
        // the same number: a surface's pixels are stretched across a quad, never scaled.
        let size: Size<i32, smithay::utils::Physical> = screen_size_for(
            self.space
                .elements()
                // **Every window, not only X11's.** A Wayland application takes the screen's
                // size as the most a page may be told its window is: SpatiMesh, whose pages are
                // shown an emulated window (Cromite's viewport protection), drew a page into
                // the screen's 1280 by 800 corner of a window dragged bigger and left the rest
                // bare, or stretched it after a reload (Google Sheets, Dropbox; 2026-11-12).
                .map(|w| match w.x11_surface() {
                    Some(x11) => x11.geometry().size,
                    None => w.geometry().size,
                })
                .map(|size| (size.w, size.h)),
        )
        .into();
        let current = self.screen.current_mode();
        if current.map(|m| m.size) == Some(size) {
            return;
        }
        let mode = OutputMode {
            size,
            refresh: current.map(|m| m.refresh).unwrap_or(60_000),
        };
        log::info!("the screen applications see is now {}x{}", size.w, size.h);
        self.screen.change_current_state(Some(mode), None, None, None);
        self.screen.set_preferred(mode);
    }

    /// The surface under a point, for pointer focus.
    pub fn surface_under(
        &self,
        pos: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        self.space
            .element_under(pos)
            .and_then(|(window, location)| {
                window
                    .surface_under(
                        pos - location.to_f64(),
                        smithay::desktop::WindowSurfaceType::ALL,
                    )
                    .map(|(s, p)| (s, (p + location).to_f64()))
            })
    }
}

// --- compositor ---

impl CompositorHandler for Spatiand {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    /// Per-client compositor state, for whichever kind of client this is.
    ///
    /// **Nothing here may panic**, and that is not a style preference. This runs inside a
    /// callback the Wayland C library invokes through libffi, and a panic cannot unwind across
    /// that boundary — Rust aborts the process instead. The result is a session that dies with
    /// no message at all and is restarted by the session manager, which restarts it into the
    /// same abort: a flickering screen and no way to stop it. That is exactly what an
    /// `unwrap()` here did.
    ///
    /// It was reached the moment XWayland connected, because XWayland is a client we did not
    /// create and its data is smithay's own [`XWaylandClientData`] rather than our
    /// [`ClientState`] — so asking for ours found nothing.
    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        if let Some(ours) = client.get_data::<ClientState>() {
            return &ours.compositor_state;
        }
        // XWayland's client is made by smithay, not by us, and carries its own.
        if let Some(theirs) = client.get_data::<smithay::xwayland::XWaylandClientData>() {
            return &theirs.compositor_state;
        }
        // Any other client is one nobody has accounted for. A shared, empty state is wrong in
        // that two such clients would share buffer bookkeeping; it is right in that the
        // session survives to say so, which the alternative does not.
        static UNACCOUNTED: std::sync::OnceLock<CompositorClientState> = std::sync::OnceLock::new();
        log::warn!("a client arrived with no compositor state of its own");
        UNACCOUNTED.get_or_init(CompositorClientState::default)
    }

    /// A surface has gone. **One that was a window's takes the window with it**, whatever became
    /// of its toplevel: the protocol has the toplevel destroyed first, and a program that does it
    /// the other way round -- or never destroys the toplevel -- left a place in the room with no
    /// window in it. The `Space` lets a window without a surface go by itself (`refresh`), so the
    /// toplevel's own end found no window to take out of the layout, and that place had the
    /// keyboard: what was typed went nowhere until another window was pressed.
    fn destroyed(&mut self, surface: &WlSurface) {
        let toplevel = self.space.elements().filter_map(|w| w.toplevel()).find(|t| t.wl_surface() == surface).cloned();
        if let Some(toplevel) = toplevel {
            self.toplevel_destroyed(toplevel);
        }
    }

    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);
        if self.pointer_set.as_ref() == Some(surface) {
            self.look_at_pointer();
        }

        // A sync subsurface's commit is not applied until its parent commits, so there is
        // nothing to do for it yet.
        if !is_sync_subsurface(surface) {
            let mut root = surface.clone();
            while let Some(parent) = get_parent(&root) {
                root = parent;
            }
            // Matched on the surface itself rather than on an xdg toplevel, because an X11
            // window does not have one. Asking for a toplevel here meant an X11 window never
            // had `on_commit` called, so its buffer state never advanced -- and a window whose
            // buffer never advances has nothing to draw, however correctly everything else
            // about it worked. VLC reached the room, negotiated a surface, and stayed blank.
            use smithay::wayland::seat::WaylandFocus;
            if let Some(window) = self
                .space
                .elements()
                .find(|w| w.wl_surface().is_some_and(|s| *s == root))
                .cloned()
            {
                window.on_commit();
                self.keep_size_in_step(&window);
                self.tell_owed(&window);
                crate::sidecar::committed(&root);
                if self.layout.is_focused(&window) {
                    self.cadence.drew(&root, std::time::Instant::now());
                }
            }
            if !self.shown_again.is_empty() {
                self.drew_after_shown(&root);
            }
        }

        // Whatever the client asked `spatiand_xr_v1` for since its last commit takes effect
        // now, which is what makes every request in that protocol double-buffered like the
        // rest of a surface's state.
        if let Some(object) = self.xr_surfaces.iter().find(|(s, _)| s == surface).map(|(_, o)| o.clone()) {
            crate::xr::commit(self, surface, &object);
            // A host's places take their new rectangles with its picture, and a window that
            // said a place's token goes inside it -- before its initial configure, below, so
            // that the first size it is offered is the place's.
            let embedded = crate::xr::take_embedded(&object);
            crate::embed::committed(self, surface, embedded);
        } else {
            // A window with no xr object of its own names no place; its first commit still
            // tells a place waiting for SpatiMesh that it will not come (`embed::committed`).
            crate::embed::committed(self, surface, None);
        }
        // A window is the room or one of the windows by its layer, from the commit that applies
        // it: the room has no place among the windows (`WindowLayout::set_room`).
        {
            use smithay::wayland::seat::WaylandFocus;
            if let Some(window) = self.space.elements().find(|w| w.wl_surface().is_some_and(|s| *s == *surface)).cloned() {
                self.layout.set_room(&window, crate::xr::state_of(surface).is_environment());
            }
        }

        // Popup bookkeeping is keyed on the popup's own surface, not on the root found above:
        // a menu's root is the toplevel it belongs to, and passing that would leave the popup
        // itself never advancing its state.
        self.popups.commit(surface);
        self.ensure_initial_configure(surface);
    }
}

use smithay::backend::renderer::utils::on_commit_buffer_handler;

impl BufferHandler for Spatiand {
    fn buffer_destroyed(&mut self, _buffer: &WlBuffer) {}
}

impl ShmHandler for Spatiand {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

// --- decorations ---

/// Every window is decorated by Spatiand, and no client is allowed to decorate itself.
///
/// A client drawing its own header is right on a desktop and wrong here. The frame in this
/// world is a pane of glass with the title on it, drawn *around* the surface at a size and
/// distance the buddy set, and a second bar drawn *inside* the surface duplicates the title
/// and puts a close button somewhere the 3D chrome does not know about. That is what KDE's
/// applications do by default, because they see no decoration protocol and reasonably conclude
/// they are on their own.
///
/// So the mode is not negotiated. `request_mode` ignores what was asked for and answers
/// `ServerSide` regardless, which the protocol explicitly allows — the compositor's mode is
/// final. There is nothing to be gained by honouring a request for client-side decorations in
/// a compositor that has no flat screen to draw them on.
///
/// Minimise and maximise are not answered anywhere, and that is deliberate rather than
/// unfinished: neither means anything in a room. A window is moved, pushed away or closed.
impl XdgDecorationHandler for Spatiand {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        Self::decorate(&toplevel);
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, _mode: DecorationMode) {
        Self::decorate(&toplevel);
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        Self::decorate(&toplevel);
    }
}

impl Spatiand {
    /// The pixel size a toplevel is already working at -- its window's, as it last drew -- or
    /// else the size it was offered.
    ///
    /// Used to answer every "resize me" request, because in a room there is nothing bigger to
    /// resize *to*: the buddy chose how large this window is, and an application asking to
    /// be maximised is asking about a screen that does not exist. It was the size last offered,
    /// which for a window that chose its own was the room's first offer: full screen, it was
    /// asked to be 1280x800.
    fn surface_size(&self, toplevel: &ToplevelSurface) -> smithay::utils::Size<i32, Logical> {
        self.space
            .elements()
            .find(|w| w.toplevel() == Some(toplevel))
            .map(|w| w.geometry().size)
            .filter(|s| s.w > 0 && s.h > 0)
            .or_else(|| toplevel.current_state().size.filter(|s| s.w > 0 && s.h > 0))
            .unwrap_or_else(|| DEFAULT_WINDOW_SIZE.into())
    }

    fn decorate(toplevel: &ToplevelSurface) {
        toplevel.with_pending_state(|state| {
            state.decoration_mode = Some(DecorationMode::ServerSide);
        });
        // Only once the client has had its initial configure. Sending one before that is a
        // protocol error, and it is reachable here: a client may create its decoration object
        // in the same batch as the toplevel itself.
        if toplevel.is_initial_configure_sent() {
            toplevel.send_pending_configure();
        }
    }
}

impl Spatiand {
    /// Where `popup` goes by `positioner`: [`place_popup`] with the window it belongs to --
    /// through however many menus it hangs off -- or the positioner's first word where that
    /// window cannot be found (a menu whose parent has gone, or is no xdg window).
    fn popup_place(
        &self,
        popup: &PopupSurface,
        positioner: &PositionerState,
    ) -> smithay::utils::Rectangle<i32, Logical> {
        let kind = PopupKind::Xdg(popup.clone());
        // As large as it is, not as it was last offered: a window that chose a size of its own is
        // told that one only with its next configure, and until its focus next moved its menus
        // were kept within the room's first offer -- past a smaller window's edge, or slid away
        // from what was pressed in a larger one.
        let window = smithay::desktop::find_popup_root_surface(&kind).ok().and_then(|root| {
            self.space
                .elements()
                .find(|window| window.toplevel().is_some_and(|toplevel| *toplevel.wl_surface() == root))
                .and_then(|window| {
                    let is = Some(window.geometry().size).filter(|size| size.w > 0 && size.h > 0);
                    is.or_else(|| window.toplevel()?.current_state().size.filter(|size| size.w > 0 && size.h > 0))
                })
        });
        match window {
            Some(window) => {
                place_popup(positioner, window, smithay::desktop::get_popup_toplevel_coords(&kind))
            }
            None => positioner.get_geometry(),
        }
    }
}

// --- xdg shell ---

impl XdgShellHandler for Spatiand {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        // Say up front that this compositor decorates, whether or not the client asks. A
        // toolkit that never binds the decoration protocol still reads this out of the
        // toplevel's state, and it is the difference between one title bar and two.
        surface.with_pending_state(|state| {
            state.decoration_mode = Some(DecorationMode::ServerSide);
        });
        // Propose a size before anything else. A toplevel configured with 0x0 is telling the
        // client "pick your own", and while most do, several toolkits wait for a real size and
        // never commit a buffer -- which presents as an app that launches, appears in the
        // window count, and draws nothing.
        //
        // The number is the surface's pixel resolution, not its size in the world: a window is
        // a quad of whatever width the layout gives it, and this is how many pixels get
        // stretched across that quad.
        surface.with_pending_state(|state| {
            state.size = Some(DEFAULT_WINDOW_SIZE.into());
        });
        let window = smithay::desktop::Window::new_wayland_window(surface);
        // Smithay's Space is 2D, so every window is given a slot on a notional plane. The
        // spatial layer never reads these coordinates as pixels — it reads the *ordering* and
        // maps each window onto the sphere. Position here only has to be unique and stable.
        let index = self.space.elements().count() as i32;
        self.space
            .map_element(window.clone(), (index * 32, index * 32), false);
        self.layout.place(&window, self.spawn_yaw);
        // Newly opened windows take focus, so the thing you just launched is the thing the
        // pointer and keyboard talk to -- **but not one the assistant opened by itself while the
        // buddy types in another** (a picture it made, a file it shows: it took the keys in the
        // middle of their sentence, the review of 2026-12-22). One may be coming, and they have
        // just typed: what it is is known once it says (`app_id_changed`), and until then the keys
        // stay where they are. Asked for by the buddy -- "open the browser" -- or with nothing of
        // the assistant's coming, a window takes the focus at once, as ever.
        if self.typing_now() && self.showing_coming() {
            self.focus_held.push((window.clone(), std::time::Instant::now()));
        } else {
            self.layout.focus(&window);
        }
        // Which process this window belongs to, so its sound can be found. Read from the
        // Wayland connection's own credentials, which the kernel supplies and a client cannot
        // lie about.
        let pid = window
            .toplevel()
            .and_then(|t| {
                use smithay::reexports::wayland_server::Resource;
                t.wl_surface().client()
            })
            .and_then(|c| self.client_pid(&c));
        if let Some(id) = self.layout.id_of(&window) {
            let app_id = self.instance_of(&window);
            self.arrived_windows.push((id, pid, app_id));
            self.new_windows.placed(id);
        }
        log::info!(
            "new toplevel at yaw {:.0} deg ({} windows), offered {}x{}",
            self.spawn_yaw.to_degrees(),
            self.window_count(),
            DEFAULT_WINDOW_SIZE.0,
            DEFAULT_WINDOW_SIZE.1
        );
    }

    /// A window says what it is: one held from the keyboard ([`Self::new_toplevel`]) that is the
    /// assistant's showing leaves the keys where they are; any other is focused now, as it would
    /// have been when it opened.
    fn app_id_changed(&mut self, surface: ToplevelSurface) {
        let Some(at) = self.focus_held.iter().position(|(w, _)| w.toplevel().is_some_and(|t| t.wl_surface() == surface.wl_surface())) else { return };
        let (window, _) = self.focus_held.remove(at);
        if self.is_shown_unasked(&window) {
            log::info!("a window the assistant opened by itself while the buddy types in another: the keyboard is left where it is");
        } else {
            self.layout.focus(&window);
        }
    }

    /// "Make me as big as the screen."
    ///
    /// Which here means: as big as your window, because that is the whole screen as far as
    /// this compositor is concerned. The state is granted — refusing it makes players hide
    /// their own controls and wait forever for a change that never comes — and the size sent
    /// back is the one the surface already has, so nothing moves and nothing is rescaled.
    /// What the client does with the permission is its own business: Kodi, for one, drops its
    /// window chrome and fills the surface, which is exactly what was wanted.
    ///
    /// The output the client asked for is ignored because there is only one, and it is a
    /// fiction.
    fn fullscreen_request(
        &mut self,
        surface: ToplevelSurface,
        _output: Option<smithay::reexports::wayland_server::protocol::wl_output::WlOutput>,
    ) {
        let size = self.surface_size(&surface);
        surface.with_pending_state(|state| {
            state.states.set(xdg_toplevel::State::Fullscreen);
            state.size = Some(size);
        });
        surface.send_pending_configure();
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        let size = self.surface_size(&surface);
        surface.with_pending_state(|state| {
            state.states.unset(xdg_toplevel::State::Fullscreen);
            state.size = Some(size);
        });
        surface.send_pending_configure();
    }

    /// Same answer as fullscreen, for the same reason.
    fn maximize_request(&mut self, surface: ToplevelSurface) {
        let size = self.surface_size(&surface);
        surface.with_pending_state(|state| {
            state.states.set(xdg_toplevel::State::Maximized);
            state.size = Some(size);
        });
        surface.send_pending_configure();
    }

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        let size = self.surface_size(&surface);
        surface.with_pending_state(|state| {
            state.states.unset(xdg_toplevel::State::Maximized);
            state.size = Some(size);
        });
        surface.send_pending_configure();
    }

    /// A menu, a dropdown, a tooltip — anything a client hangs off one of its own surfaces.
    ///
    /// There is nothing spatial to decide: a popup is positioned relative to the window it
    /// belongs to, and that window already has a place in the world. What there *is* to do is
    /// take the positioner's word for where it goes and start tracking it, because a popup
    /// nobody tracks is a popup nobody can configure, and an xdg_surface that has never been
    /// configured may not attach a buffer. That is why menus were not merely invisible — they
    /// were never mapped at all.
    ///
    /// Where it goes is the positioner's word *with* what it says to do at an edge: see
    /// [`place_popup`] and [`Spatiand::popup_place`].
    fn new_popup(&mut self, surface: PopupSurface, positioner: PositionerState) {
        let geometry = self.popup_place(&surface, &positioner);
        surface.with_pending_state(|state| {
            state.geometry = geometry;
            state.positioner = positioner;
        });
        // Menus are rare enough to log every one, and a menu that does not appear is the sort
        // of thing where knowing whether the client even asked for it is half the answer.
        log::info!(
            "a client asked for a menu, {}x{} at ({}, {})",
            geometry.size.w,
            geometry.size.h,
            geometry.loc.x,
            geometry.loc.y
        );
        if let Err(e) = self.popups.track_popup(PopupKind::Xdg(surface)) {
            log::warn!("could not track a popup: {e}");
        }
    }

    /// A client asking to own the pointer and keyboard for the duration of a menu.
    ///
    /// Not honoured, and the choice is deliberate rather than unfinished. A grab is a promise
    /// that every event goes to the menu until it is dismissed, and the only input here is a
    /// ray cast through a room — one that can quite reasonably be pointing at another window,
    /// at the keyboard, or at nothing. Enforcing an exclusive grab would mean a menu that ate
    /// every click in the world until it closed, and the buddy's obvious escape (look
    /// somewhere else and click) is exactly the thing a grab forbids.
    ///
    /// Instead a click that lands outside the popup dismisses it, which is what a grab is for
    /// from the buddy's side. See the pointer's `dismiss_popups`.
    fn grab(&mut self, _surface: PopupSurface, _seat: WlSeat, _serial: Serial) {
        // Not taken, but worth saying: a toolkit that asks for one is a toolkit that believes
        // it has a valid input serial, which is half of what makes a menu open at all.
        log::info!("a client asked to grab the input for its menu; not granted");
    }

    /// "Put my menu somewhere else."
    ///
    /// Answering this is not optional, and not answering it is why no menu in any real
    /// application ever appeared.
    ///
    /// Qt opens a menu in two steps: it creates the popup, and then immediately repositions it
    /// once the widget knows its own size. The protocol says the compositor must reply with
    /// `repositioned` carrying the client's token, followed by a configure -- and Qt will not
    /// attach a buffer until it arrives. Doing nothing here left every menu created, correctly
    /// configured, and then waiting for ever for permission to draw. From inside the headset
    /// it looked exactly like a button that did nothing.
    ///
    /// It survived so long because a client written by hand to test popups does not do this:
    /// it paints at the first configure and works perfectly, which is what made the popup path
    /// look sound. The bug is only reachable through a toolkit -- which is to say through
    /// every application anyone actually runs.
    fn reposition_request(
        &mut self,
        surface: PopupSurface,
        positioner: PositionerState,
        token: u32,
    ) {
        let geometry = self.popup_place(&surface, &positioner);
        surface.with_pending_state(|state| {
            state.geometry = geometry;
            state.positioner = positioner;
        });
        // Carries the token *and* the configure: smithay sends `repositioned` and then the
        // same configure `send_configure` would have.
        surface.send_repositioned(token);
        log::info!("a menu asked to move; repositioned (token {token})");
    }

    /// A menu has closed: forgotten. Smithay keeps each until it is asked to let the dead ones go,
    /// and nothing asked: every menu ever opened was gone over again at each commit of any window
    /// (`PopupManager::find_popup`), 10 microseconds more for every thousand.
    fn popup_destroyed(&mut self, _surface: PopupSurface) {
        self.popups.cleanup();
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        // Out of the place it was inside, and its own places' windows asked to close.
        crate::embed::gone(self, surface.wl_surface());
        // The room no longer, if it was that, whatever becomes of its surface.
        crate::xr::window_gone(self, surface.wl_surface());
        // Closed before it drew again: nothing is said of it.
        self.shown_again.retain(|(s, ..)| s != surface.wl_surface());
        // Resolve to an owned Window before touching `space` again: `elements()` holds an
        // immutable borrow for as long as the iterator chain is alive.
        let window = self
            .space
            .elements()
            .find(|w| w.toplevel().map(|t| t == &surface).unwrap_or(false))
            .cloned();
        if let Some(window) = window {
            self.window_gone(&window);
        }
    }
}

impl Spatiand {
    /// Put a newly mapped X11 window into the room.
    ///
    /// Deliberately the same three steps `new_toplevel` takes, and in the same order: a slot
    /// in the `Space`, a place on the sphere, and focus. Everything downstream reads those and
    /// nothing downstream asks which protocol the window came from.
    pub fn adopt_x11_window(&mut self, surface: smithay::xwayland::X11Surface) {
        let pid = x11_client_pid(&surface);
        let title = surface.title();
        self.x11_pids.insert(surface.window_id(), pid);
        // Whether XWayland has already told us which surface this window draws into. It can
        // arrive either side of the map request, and a window with none yet is invisible until
        // it does -- so this is the number to look at when a window runs and never appears.
        let has_surface = surface.wl_surface().is_some();
        let window = smithay::desktop::Window::new_x11_window(surface);
        let index = self.space.elements().count() as i32;
        self.space
            .map_element(window.clone(), (index * 32, index * 32), false);
        // Placed only if it can be identified yet, which needs its surface. When that has not
        // arrived, `place_x11_window` does it as soon as it does.
        self.place_x11_window(&window);
        log::info!(
            "new X11 window {:?} at yaw {:.0} deg ({} windows), surface {}",
            title,
            self.spawn_yaw.to_degrees(),
            self.window_count(),
            if has_surface {
                "already attached"
            } else {
                "not attached yet"
            }
        );
    }

    /// Give an X11 window a place in the room, once it can be identified.
    ///
    /// Called both when the window maps and when its surface arrives, because either can come
    /// first. Doing nothing the second time is the normal case.
    pub fn place_x11_window(&mut self, window: &smithay::desktop::Window) {
        if self.layout.get(window).is_some() {
            return;
        }
        if self.layout.id_of(window).is_none() && Self::has_no_surface(window) {
            return;
        }
        self.layout.place(window, self.spawn_yaw);
        self.layout.focus(window);
        if let Some(id) = self.layout.id_of(window) {
            let pid = window
                .x11_surface()
                .and_then(|x| self.x11_pids.get(&x.window_id()).copied())
                .flatten();
            let app_id = self.instance_of(window);
            self.arrived_windows.push((id, pid, app_id));
            self.new_windows.placed(id);
            log::info!(
                "X11 window placed at yaw {:.0} deg ({} windows)",
                self.spawn_yaw.to_degrees(),
                self.space.elements().count()
            );
        }
    }

    /// Once a frame, from each frame loop: the head's yaw and pitch (radians, as
    /// [`crate::window::facing`] gives them) and the glasses' field (degrees across, up).
    ///
    /// New windows open where the head points -- except while a finger is wanted on the Mac
    /// (SpatiKey's card) and for [`crate::window::HELD_AFTER_FINGER`] after, when they open where
    /// it pointed when the finger was first asked for: he turns to the Mac's sensor, and the
    /// profile the touch unlocks is to open where he asked for it (the owner, 2026-11-17, a
    /// locked SpatiMesh profile opened at yaw -127, at the Mac). And a window that opens out of
    /// view, whatever the reason, is said on a card: "<title> opened to your left".
    pub fn aim_new_windows(&mut self, yaw: f64, pitch: f64, fov_deg: (f64, f64)) {
        self.view = (yaw, pitch, fov_deg);
        let hold = crate::spatikey::finger_wanted_recently();
        let (spawn_yaw, spawn_pitch) = self.new_windows.aim(hold, crate::spatikey::finger_asked(), yaw, pitch);
        self.spawn_yaw = spawn_yaw;
        self.layout.view_pitch = spawn_pitch;
        for id in self.new_windows.waiting() {
            let Some(window) = self.space.elements().find(|w| self.layout.id_of(w) == Some(id)).cloned() else {
                self.new_windows.done(id);
                continue;
            };
            let size = match window.x11_surface() {
                Some(x11) => x11.geometry().size,
                None => window.geometry().size,
            };
            if size.w <= 0 || size.h <= 0 {
                // Nothing drawn yet: where it is matters once there is something to see.
                continue;
            }
            self.new_windows.done(id);
            if self.layout.is_hidden(&window) || self.layout.is_pinned(&window) {
                continue;
            }
            let Some(placement) = self.layout.get(&window).filter(|p| !p.pip) else { continue };
            let title = self.title_of(&window).filter(|t| !t.trim().is_empty()).or_else(|| self.app_id_of(&window)).unwrap_or_default();
            if let Some(words) = crate::window::opened_words(&title, crate::window::seen_from(yaw, pitch, &placement, fov_deg)) {
                crate::window::say_opened(words);
            }
        }
    }

    fn has_no_surface(window: &smithay::desktop::Window) -> bool {
        use smithay::wayland::seat::WaylandFocus;
        window.wl_surface().is_none()
    }

    /// A menu, a dropdown or a tooltip from an X11 application.
    ///
    /// Not given a place in the room: it is drawn on the surface of the window it belongs to,
    /// at the position X put it. See `x11_popups`.
    pub fn adopt_x11_popup(&mut self, surface: smithay::xwayland::X11Surface) {
        if self.x11_popups.iter().any(|s| *s == surface) {
            return;
        }
        let geometry = surface.geometry();
        log::info!(
            "an X11 application opened a menu, {}x{} at ({}, {})",
            geometry.size.w,
            geometry.size.h,
            geometry.loc.x,
            geometry.loc.y
        );
        self.x11_popups.push(surface);
    }

    /// An X11 window asks to be a size. If that is its answer to a size the room has just
    /// asked it for, it is a window that decides its own shape -- a game that keeps its
    /// picture's proportions -- and is remembered as one; see [`X11Sizing`].
    pub fn x11_asked_for(&self, surface: &smithay::xwayland::X11Surface, size: smithay::utils::Size<i32, Logical>) {
        let mut sizing = self.x11_sizing.borrow_mut();
        let Some((_, known)) = sizing.iter_mut().find(|(s, _)| s == surface) else { return };
        let Some((asked, when)) = known.asked else { return };
        if when.elapsed() > std::time::Duration::from_secs(2) || asked == size || size.w < 8 || size.h < 8 {
            return;
        }
        if known.refused.is_none() {
            log::info!(
                "an X11 window asked to be {}x{} answered {}x{}: it keeps its own shape, and is resized in it",
                asked.w, asked.h, size.w, size.h
            );
        }
        known.refused = Some((asked, size));
        known.aspect = Some(size.w as f64 / size.h as f64);
    }

    /// Which window an X11 menu should be drawn on.
    ///
    /// The focused X11 window, and failing that the first one there is. X11 gives a menu no
    /// reliable parent -- an override-redirect window is by definition one nobody is managing
    /// -- so this is a guess, and it is the same guess the buddy is making: menus belong to
    /// the application you are using.
    pub fn x11_menu_host(&self) -> Option<smithay::desktop::Window> {
        let x11: Vec<_> = self
            .space
            .elements()
            .filter(|w| w.x11_surface().is_some())
            .cloned()
            .collect();
        x11.iter()
            .find(|w| self.layout.is_focused(w))
            .or(x11.first())
            .cloned()
    }

    /// An X11 window has gone. Take it out of everything that was tracking it.
    pub fn forget_x11_window(&mut self, surface: &smithay::xwayland::X11Surface) {
        // A menu closing comes through here too, and closes by being unmapped rather than
        // destroyed -- so this runs for surfaces that are still perfectly alive.
        self.x11_popups.retain(|s| s != surface);
        self.x11_sizing.borrow_mut().retain(|(s, _)| s != surface);
        let window = self
            .space
            .elements()
            .find(|w| w.x11_surface() == Some(surface))
            .cloned();
        if let Some(window) = window {
            self.window_gone(&window);
        }
    }

    /// xdg_surface requires a configure before the client may attach a buffer.
    fn ensure_initial_configure(&mut self, surface: &WlSurface) {
        // Popups first, and they need their own branch rather than falling through the
        // toplevel search below: a popup is not in `space`, so looking for it there finds
        // nothing and it is silently never configured. A client that has asked for a menu then
        // waits for a configure that never comes, and the menu does not appear -- with no
        // error anywhere, because nothing has gone wrong. It is simply still waiting.
        if let Some(popup) = self.popups.find_popup(surface) {
            let PopupKind::Xdg(ref popup) = popup else {
                return;
            };
            let sent = smithay::wayland::compositor::with_states(surface, |states| {
                states
                    .data_map
                    .get::<smithay::wayland::shell::xdg::XdgPopupSurfaceData>()
                    .and_then(|data| data.lock().ok().map(|d| d.initial_configure_sent))
            });
            match sent {
                Some(false) => {
                    // Cannot fail on a live surface with an unsent initial configure, but a
                    // client that raced its own destroy can still get here.
                    match popup.send_configure() {
                        Ok(serial) => log::info!("configured a menu (serial {serial:?})"),
                        Err(e) => log::warn!("could not configure a menu: {e}"),
                    }
                }
                Some(true) => log::debug!("a menu committed again"),
                // No popup data on a surface the popup manager says is a popup. Worth a word:
                // it would mean the configure never gets sent and the menu waits for ever.
                None => log::warn!("a menu has no popup state to configure from"),
            }
            return;
        }

        if let Some(window) = self
            .space
            .elements()
            .find(|w| {
                w.toplevel()
                    .map(|t| t.wl_surface() == surface)
                    .unwrap_or(false)
            })
            .cloned()
        {
            if let Some(toplevel) = window.toplevel() {
                // Read defensively rather than unwrapping, even though the `find` above means
                // the role data should always be there. This runs inside a Wayland request
                // handler, and a panic in one of those does not fail a request — it unwinds
                // through the dispatch loop and takes the compositor with it, which costs
                // every window belonging to every client. A misjudged invariant here would be
                // indistinguishable from a crash, and the price of being wrong is far higher
                // than the price of an `if let`.
                let initial_configure_sent =
                    smithay::wayland::compositor::with_states(surface, |states| {
                        states
                            .data_map
                            .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>()
                            .and_then(|data| data.lock().ok().map(|d| d.initial_configure_sent))
                    });
                // `None` means the surface has no toplevel role data, or another thread
                // panicked holding that lock. Neither is a reason to configure it again.
                if initial_configure_sent == Some(false) {
                    // The size every window is offered, within what the window said it can
                    // be (xdg_toplevel's min and max size, committed before this first
                    // configure). A dialog of a fixed size -- SpatiMesh's PIN window, a GTK
                    // message -- was offered 1280x800 and took it on the Deck, drawn huge
                    // and mostly empty, while a client that ignores the offer stayed small
                    // (2026-11-15).
                    let (min, max) = smithay::wayland::compositor::with_states(surface, |states| {
                        let mut cached = states.cached_state.get::<smithay::wayland::shell::xdg::SurfaceCachedState>();
                        let current = cached.current();
                        (current.min_size, current.max_size)
                    });
                    let fit = |offered: i32, min: i32, max: i32| {
                        let at_most = if max > 0 { offered.min(max) } else { offered };
                        if min > 0 { at_most.max(min) } else { at_most }
                    };
                    let size = (
                        fit(DEFAULT_WINDOW_SIZE.0, min.w, max.w),
                        fit(DEFAULT_WINDOW_SIZE.1, min.h, max.h),
                    );
                    if size != DEFAULT_WINDOW_SIZE {
                        log::info!("a window that can be at most {}x{} is offered {}x{}", max.w, max.h, size.0, size.1);
                        toplevel.with_pending_state(|state| state.size = Some(size.into()));
                    }
                    toplevel.send_configure();
                }
            }
        }
    }
}

/// How big the screen has to be to hold these X11 windows.
///
/// Rounded up in steps rather than fitted exactly, because a resize drag changes a window's
/// size on almost every frame and every change is broadcast to every client as a mode change.
/// In steps, dragging a window across half the room crosses two or three of them.
fn screen_size_for(windows: impl Iterator<Item = (i32, i32)>) -> (i32, i32) {
    /// Wide enough that a drag crosses one now and then, small enough that the screen is never
    /// far bigger than the window that asked for it.
    const STEP: i32 = 256;

    // Rounded up by hand: `div_ceil` is not stable on the compiler this builds with.
    let up = |n: i32| (n + STEP - 1) / STEP * STEP;
    let mut size = DEFAULT_WINDOW_SIZE;
    for (w, h) in windows {
        size.0 = size.0.max(up(w));
        size.1 = size.1.max(up(h));
    }
    size
}

// --- seat ---

/// What the keyboard is pointed at: a Wayland surface, or an X11 window.
///
/// It was the surface in both cases, and for an X11 window that is only half of it. XWayland
/// draws every X window into a Wayland surface, so handing the seat that surface delivers the
/// keys *to the X server* — where they stop, because X decides which of its own windows gets a
/// key from its own input focus, and nothing here had ever set it. Measured with `xdpyinfo`
/// against a window that had been clicked, raised and given the keyboard: `focus: PointerRoot`,
/// which means "whatever the cursor happens to be over" — so an application that hides or
/// grabs the cursor, which is every full-screen game, received nothing at all.
///
/// Smithay's [`X11Surface`](smithay::xwayland::X11Surface) is itself a `KeyboardTarget`, and
/// its `enter` does the three things the X side needs: `SetInputFocus` to the window,
/// `WM_TAKE_FOCUS` to a client that asked to be told, and the focused state on the window. The
/// last two are what Wine reads to decide whether its window is in the foreground, and a game
/// that believes it is in the background ignores the *gamepad* as well as the keyboard. That
/// is how this came to light: a mapped controller that worked everywhere except in the game it
/// was mapped for.
#[derive(Debug, Clone, PartialEq)]
pub enum KeyboardFocus {
    Wayland(WlSurface),
    X11(smithay::xwayland::X11Surface),
}

impl smithay::utils::IsAlive for KeyboardFocus {
    fn alive(&self) -> bool {
        match self {
            KeyboardFocus::Wayland(surface) => surface.alive(),
            KeyboardFocus::X11(x11) => x11.alive(),
        }
    }
}

impl smithay::wayland::seat::WaylandFocus for KeyboardFocus {
    fn wl_surface(&self) -> Option<std::borrow::Cow<'_, WlSurface>> {
        use smithay::wayland::seat::WaylandFocus;
        match self {
            KeyboardFocus::Wayland(surface) => Some(std::borrow::Cow::Borrowed(surface)),
            // Named explicitly: `X11Surface` has an inherent `wl_surface` of its own that
            // hands back an owned surface, and it is the one that would be picked here.
            KeyboardFocus::X11(x11) => WaylandFocus::wl_surface(x11),
        }
    }
}

impl smithay::input::keyboard::KeyboardTarget<Spatiand> for KeyboardFocus {
    fn enter(
        &self,
        seat: &Seat<Spatiand>,
        data: &mut Spatiand,
        keys: Vec<smithay::input::keyboard::KeysymHandle<'_>>,
        serial: Serial,
    ) {
        match self {
            KeyboardFocus::Wayland(surface) => {
                KeyboardTarget::enter(surface, seat, data, keys, serial)
            }
            KeyboardFocus::X11(x11) => {
                data.x11_typed = crate::x_server::Typed::entered(x11, &keys);
                KeyboardTarget::enter(x11, seat, data, keys, serial)
            }
        }
    }

    fn leave(&self, seat: &Seat<Spatiand>, data: &mut Spatiand, serial: Serial) {
        match self {
            KeyboardFocus::Wayland(surface) => KeyboardTarget::leave(surface, seat, data, serial),
            KeyboardFocus::X11(x11) => {
                KeyboardTarget::leave(x11, seat, data, serial);
                if let Some(typed) = data.x11_typed.take() {
                    typed.left(x11, seat, serial);
                }
            }
        }
    }

    fn key(
        &self,
        seat: &Seat<Spatiand>,
        data: &mut Spatiand,
        key: smithay::input::keyboard::KeysymHandle<'_>,
        state: smithay::backend::input::KeyState,
        serial: Serial,
        time: u32,
    ) {
        match self {
            KeyboardFocus::Wayland(surface) => {
                KeyboardTarget::key(surface, seat, data, key, state, serial, time)
            }
            KeyboardFocus::X11(x11) => {
                if crate::x_server::Typed::key(&mut data.x11_typed, x11, seat, &key, state, serial, time) {
                    KeyboardTarget::key(x11, seat, data, key, state, serial, time)
                }
            }
        }
    }

    fn modifiers(
        &self,
        seat: &Seat<Spatiand>,
        data: &mut Spatiand,
        modifiers: smithay::input::keyboard::ModifiersState,
        serial: Serial,
    ) {
        match self {
            KeyboardFocus::Wayland(surface) => {
                KeyboardTarget::modifiers(surface, seat, data, modifiers, serial)
            }
            KeyboardFocus::X11(x11) => {
                KeyboardTarget::modifiers(x11, seat, data, modifiers, serial)
            }
        }
    }
}

impl SeatHandler for Spatiand {
    type KeyboardFocus = KeyboardFocus;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seat_state
    }

    /// **Give the clipboard to whoever has the keyboard.**
    ///
    /// This was an empty stub, and the whole of why copy and paste worked nowhere: without it
    /// no application is ever the data device's focus, so none is told what is on the
    /// clipboard and none may put anything there. Every application could still paste its own
    /// copy — that never leaves its own process — which makes the failure look like each
    /// application having a private clipboard rather than like a compositor serving none.
    ///
    /// A client with the keyboard may read the selection. That is the rule the protocol sets,
    /// and it is why this hangs off focus rather than being granted outright.
    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&KeyboardFocus>) {
        use smithay::reexports::wayland_server::Resource;
        use smithay::wayland::seat::WaylandFocus;
        let client = focused
            .and_then(|focus| focus.wl_surface().map(|s| s.into_owned()))
            .and_then(|surface| self.display_handle.get_client(surface.id()).ok());
        smithay::wayland::selection::data_device::set_data_device_focus(
            &self.display_handle,
            seat,
            client,
        );
        self.sync_activation(focused);
    }
    fn cursor_image(
        &mut self,
        _seat: &Seat<Self>,
        image: smithay::input::pointer::CursorImageStatus,
    ) {
        // Counted: a game that shows its cursor when the mouse moves has switched into a mode of
        // its own. See `crate::cadence`.
        self.cadence
            .cursor(!matches!(image, smithay::input::pointer::CursorImageStatus::Hidden));
        // Hidden, the room's own reticle stays: what aims is the head or a hand, and is to be seen.
        self.pointer_set = match image {
            smithay::input::pointer::CursorImageStatus::Surface(surface) => Some(surface),
            _ => None,
        };
        self.look_at_pointer();
    }
}

// --- dmabuf ---

impl DmabufHandler for Spatiand {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf_state
    }

    /// A client has offered us a buffer and wants to know whether we can use it.
    ///
    /// Parked rather than answered: the renderer that decides this is in the frame loop, and a
    /// protocol callback cannot reach it. See [`crate::dmabuf::settle`], which answers it a
    /// frame later — and the module note for why answering "yes" unconditionally, which is one
    /// line and very tempting, is the wrong trade.
    fn dmabuf_imported(
        &mut self,
        _global: &DmabufGlobal,
        dmabuf: smithay::backend::allocator::dmabuf::Dmabuf,
        notifier: ImportNotifier,
    ) {
        self.pending_dmabufs.push((dmabuf, notifier));
    }
}

delegate_dmabuf!(Spatiand);

// --- output ---

impl smithay::wayland::output::OutputHandler for Spatiand {}

// --- data device (clipboard, dnd) ---

/// Clipboard payloads pass straight through; Spatiand attaches nothing of its own to a
/// selection, so the associated data is unit.
impl SelectionHandler for Spatiand {
    type SelectionUserData = ();

    /// A window here copied something.
    fn new_selection(
        &mut self,
        ty: smithay::wayland::selection::SelectionTarget,
        source: Option<smithay::wayland::selection::SelectionSource>,
        _seat: smithay::input::Seat<Self>,
    ) {
        // The primary selection — middle-click paste — is left alone on purpose. It changes
        // with every drag over text, and announcing that across a link would be a stream of
        // messages nobody asked for.
        if ty != smithay::wayland::selection::SelectionTarget::Clipboard {
            return;
        }
        match source {
            Some(source) => {
                self.clipboard
                    .copied_here(source.mime_types(), false, self.xwm.as_mut());
                // Only the application typed into may copy.
                let by = self.seat.get_keyboard().and_then(|k| k.current_focus()).and_then(|on| {
                    use smithay::{reexports::wayland_server::Resource, wayland::seat::WaylandFocus};
                    Some(on.wl_surface()?.client()?.id())
                });
                self.clipboard.copied_by(by);
            }
            // The window set its selection to nothing. The X11 windows here were offered it
            // on its behalf, and are no longer.
            None => {
                self.clipboard.let_go_here(false, self.xwm.as_mut());
            }
        }
    }

    /// A window here is pasting what a host holds.
    fn send_selection(
        &mut self,
        ty: smithay::wayland::selection::SelectionTarget,
        mime_type: String,
        fd: std::os::fd::OwnedFd,
        _seat: smithay::input::Seat<Self>,
        _user_data: &(),
    ) {
        if ty != smithay::wayland::selection::SelectionTarget::Clipboard {
            return;
        }
        // Whatever this asks of a host is picked up by `Remotes` on the next turn, along with
        // everything else the board has to say.
        if let Some(say) = self.clipboard.paste_here(
            mime_type,
            fd,
            &self.seat,
            self.xwm.as_mut(),
            &self.loop_handle,
        ) {
            self.clipboard_out.push(say);
        }
    }
}

impl DataDeviceHandler for Spatiand {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}
/// A drag is the client's from start to drop: smithay sends enter, motion and drop to whichever
/// surface the pointer's focus is on as it moves -- in the room, the window the ray is on, at
/// the point of it the ray meets -- and the compositor's part is to show what is dragged. Spatiand
/// itself takes one thing from drags: a `.spatiapp` let go of over the room, which it offers to
/// install (`crate::install`).
impl ClientDndGrabHandler for Spatiand {
    fn started(
        &mut self,
        source: Option<smithay::reexports::wayland_server::protocol::wl_data_source::WlDataSource>,
        icon: Option<WlSurface>,
        _seat: Seat<Self>,
    ) {
        log::info!("a drag began{}", if icon.is_some() { ", with a picture" } else { "" });
        self.dragging = true;
        self.drag_icon = icon;
        match source {
            Some(source) => {
                let mime_types =
                    smithay::wayland::selection::data_device::with_source_metadata(&source, |m| m.mime_types.clone())
                        .unwrap_or_default();
                crate::install::drag_started(&mime_types, |fd| {
                    use std::os::fd::AsFd;
                    source.send("text/uri-list".into(), fd.as_fd());
                });
            }
            None => crate::install::drag_started(&[], |_| {}),
        }
    }

    fn dropped(&mut self, target: Option<WlSurface>, validated: bool, _seat: Seat<Self>) {
        log::info!("a drag ended: {}", match (target.is_some(), validated) {
            (true, true) => "taken",
            (true, false) => "not taken where it was let go",
            _ => "let go over nothing",
        });
        self.dragging = false;
        self.drag_icon = None;
        #[cfg(target_os = "macos")]
        crate::mac::drag_let_go();
        crate::install::drag_ended(target.is_none());
    }
}
/// A drag the room itself offers: on the Mac, the files of a drag of the Mac's own that is over
/// an application of the room's (`crate::mac::dragged_over`). Nowhere else is one begun.
#[cfg(not(target_os = "macos"))]
impl ServerDndGrabHandler for Spatiand {}
#[cfg(target_os = "macos")]
impl ServerDndGrabHandler for Spatiand {
    fn send(&mut self, mime_type: String, fd: std::os::fd::OwnedFd, _seat: Seat<Self>) {
        crate::mac::native_drag_send(&mime_type, fd);
    }
    fn finished(&mut self, _seat: Seat<Self>) {
        crate::mac::native_drag_ended(self, "taken");
    }
    fn cancelled(&mut self, _seat: Seat<Self>) {
        crate::mac::native_drag_ended(self, "not taken");
    }
}

/// How long after it was given a token calls a window: the act it stands for is past after that.
const CALLED_WITHIN: std::time::Duration = std::time::Duration::from_secs(10);

/// **A window is brought forward when its application asks** (`xdg_activation_v1`), which is how
/// an application says "the window he just asked me for is that one": Chromium for a profile
/// chosen in its menu that is open already, for a tab opened in another window, for a window a
/// notification belongs to.
///
/// Only for the application the buddy is using: the token has to be asked for by the one whose
/// window has the keyboard, and to name something of this room's seat -- a press, a key, or no
/// more than the pointer's coming onto its window, which is what Chromium names when nothing
/// has been pressed yet (and it names its last press for as long as it runs: what was named
/// says little, whose window has the keyboard says it). One in the background calls nothing --
/// a window that comes before him unasked is a window that takes his keystrokes. So a link
/// another application hands to a SpatiMesh that is running opens behind, as it did before.
impl XdgActivationHandler for Spatiand {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.xdg_activation_state
    }

    fn token_created(&mut self, _token: XdgActivationToken, data: XdgActivationTokenData) -> bool {
        use smithay::reexports::wayland_server::Resource;
        use smithay::wayland::seat::WaylandFocus;
        // One that was never used is not kept for ever.
        self.xdg_activation_state.retain_tokens(|_, made| made.timestamp.elapsed() <= CALLED_WITHIN);
        let ours = data.serial.as_ref().is_some_and(|(_, seat)| Seat::<Self>::from_resource(seat).is_some_and(|seat| seat == self.seat));
        let used = self
            .space
            .elements()
            .find(|w| self.layout.is_focused(w))
            .and_then(|w| w.wl_surface())
            .and_then(|surface| surface.client())
            .map(|client| client.id());
        let granted = ours && data.client_id.is_some() && data.client_id == used;
        if !granted {
            // Not worth a line each: Chromium calls every window it opens, with nothing to name
            // until something was pressed or pointed at.
            log::debug!(
                "a token to call a window with is worth nothing: {}",
                if ours { "its application is not the one being used" } else { "it names nothing of this room's seat" }
            );
        }
        granted
    }

    fn request_activation(&mut self, token: XdgActivationToken, data: XdgActivationTokenData, surface: WlSurface) {
        use smithay::wayland::seat::WaylandFocus;
        // Once: the act it stands for called one window.
        self.xdg_activation_state.remove_token(&token);
        if data.timestamp.elapsed() > CALLED_WITHIN {
            return;
        }
        let Some(window) = self.space.elements().find(|w| w.wl_surface().is_some_and(|s| *s == surface)).cloned() else {
            return;
        };
        self.call_window(&window);
    }
}

delegate_compositor!(Spatiand);
smithay::delegate_xdg_activation!(Spatiand);
delegate_shm!(Spatiand);
delegate_xdg_shell!(Spatiand);
delegate_xdg_decoration!(Spatiand);
delegate_seat!(Spatiand);
smithay::delegate_text_input_manager!(Spatiand);
delegate_output!(Spatiand);
delegate_presentation!(Spatiand);
delegate_viewporter!(Spatiand);
delegate_data_device!(Spatiand);
smithay::delegate_xwayland_shell!(Spatiand);

// --- pointer lock and relative motion ---

impl PointerConstraintsHandler for Spatiand {
    /// A lock is granted at once to the surface the pointer is over. There is no desktop
    /// cursor here for a lock to take away from anyone: the pointer only reaches a game through
    /// its layout, and a game asks for the lock precisely so that it can read that motion.
    fn new_constraint(&mut self, surface: &WlSurface, pointer: &PointerHandle<Self>) {
        if pointer.current_focus().as_ref() == Some(surface) {
            with_pointer_constraint(surface, pointer, |constraint| {
                if let Some(constraint) = constraint {
                    constraint.activate();
                }
            });
        }
    }

    fn cursor_position_hint(
        &mut self,
        _surface: &WlSurface,
        _pointer: &PointerHandle<Self>,
        _location: Point<f64, Logical>,
    ) {
    }
}

smithay::delegate_pointer_constraints!(Spatiand);
smithay::delegate_relative_pointer!(Spatiand);
smithay::delegate_pointer_gestures!(Spatiand);

#[cfg(test)]
mod screen_tests {
    use super::{screen_size_for, DEFAULT_WINDOW_SIZE};

    #[test]
    fn with_nothing_open_the_screen_is_a_windows_size() {
        assert_eq!(screen_size_for(std::iter::empty()), DEFAULT_WINDOW_SIZE);
    }

    #[test]
    fn a_small_window_does_not_shrink_the_screen() {
        // The default is a floor, not a starting point: a game handed a 320x240 desktop
        // because somebody opened a small X11 window is worse than one handed a normal one.
        assert_eq!(
            screen_size_for([(320, 240)].into_iter()),
            DEFAULT_WINDOW_SIZE
        );
    }

    #[test]
    fn a_window_bigger_than_the_screen_grows_it_past_itself() {
        // Past, not to: the pointer has to reach the far corner, and a screen exactly as wide
        // as the window leaves the last pixel column on the boundary.
        let (w, h) = screen_size_for([(1804, 1174)].into_iter());
        assert!(w >= 1804 && h >= 1174, "{w}x{h} does not hold the window");
    }

    #[test]
    fn a_drag_of_a_few_pixels_does_not_change_the_screen() {
        // What the rounding is for: a resize drag changes the window on nearly every frame,
        // and every screen change is sent to every client on the machine.
        let first = screen_size_for([(1500, 900)].into_iter());
        for width in 1501..1530 {
            assert_eq!(screen_size_for([(width, 900)].into_iter()), first);
        }
    }

    #[test]
    fn the_widest_and_the_tallest_window_are_both_held() {
        let (w, h) = screen_size_for([(2000, 600), (900, 1500)].into_iter());
        assert!(w >= 2000 && h >= 1500, "{w}x{h} loses one of them");
    }
}

/// The `xdg_wm_base` version from which a toplevel may be told `suspended`.
const SUSPENDED_SINCE: u32 = 6;

/// How many places inside places a window put away takes with it ([`Spatiand::tell_away`]):
/// more than any application makes, and an end to two windows inside each other's places.
const PLACES_DEEP: usize = 4;

/// What a window is told of being away ([`Spatiand::tell_away`]): `Some(true)` the state
/// `suspended`, put away and shown nowhere else; `Some(false)` not; `None` nothing at all -- an
/// X11 window (no xdg toplevel: `version` None) and a client that bound `xdg_wm_base` below
/// version 6. The room's own connection's windows -- a host's, the phone's, the Mac's -- are told
/// as every other.
fn away_to_tell(version: Option<u32>, hidden: bool, shown_elsewhere: bool) -> Option<bool> {
    let version = version?;
    if version < SUSPENDED_SINCE {
        return None;
    }
    Some(hidden && !shown_elsewhere)
}

/// An application id without the instance one of Spatiand's own may give after an `@`.
pub fn plain_app_id(id: &str) -> &str {
    match id.split_once('@') {
        Some((app, _)) if app.starts_with("id.prasetya.spatiand.") => app,
        _ => id,
    }
}

/// The process an X11 window belongs to: the one the X server itself knows connected it (the
/// X-Resource extension, from the kernel's credentials on the client's socket), and only where
/// it cannot say, the window's own word (`_NET_WM_PID`).
///
/// **The window's word is the process number as its program knows itself**, which in a sandbox
/// is the sandbox's own (a Flatpak's 2 or 30), and means nothing here: its sound could not be
/// traced to the launch it came from (`audio::Audio::adopt`). The server's answer is the
/// number on this side, whatever namespace the program is in.
fn x11_client_pid(surface: &smithay::xwayland::X11Surface) -> Option<u32> {
    let said = surface.pid();
    let known = surface.get_client_pid().ok().filter(|pid| *pid > 1);
    if let (Some(known), Some(said)) = (known, said) {
        if known != said {
            log::info!("X11 window {:?}: its process is {known} (it says {said})", surface.title());
        }
    }
    known.or(said)
}

#[cfg(test)]
mod instance_tests {
    use super::plain_app_id;

    #[test]
    fn an_instance_is_its_application_to_everything_but_sound() {
        assert_eq!(plain_app_id("id.prasetya.spatiand.spatireel@4242"), "id.prasetya.spatiand.spatireel");
        assert_eq!(plain_app_id("id.prasetya.spatiand.spatireel"), "id.prasetya.spatiand.spatireel");
        // Anyone else's id is theirs, `@` and all.
        assert_eq!(plain_app_id("org.example.app@2"), "org.example.app@2");
    }
}

#[cfg(test)]
pub(crate) mod away_tests {
    //! What a window is told of being put away (`Spatiand::tell_away`): the rule for every kind
    //! of window, then a room of this process's own with a client of it, to see what is sent.
    use super::{away_to_tell, ClientState, Spatiand};
    use std::os::fd::AsFd;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    use std::os::fd::{FromRawFd, OwnedFd};
    use wayland_client::protocol::{wl_buffer, wl_compositor, wl_keyboard, wl_registry, wl_seat, wl_shm, wl_shm_pool, wl_surface};
    use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};
    use wayland_protocols::xdg::activation::v1::client::{xdg_activation_token_v1, xdg_activation_v1};
    use wayland_protocols::xdg::shell::client::{xdg_popup, xdg_positioner, xdg_surface, xdg_toplevel, xdg_wm_base};
    use spatiand_proto::client::{spatiand_xr_embed_v1, spatiand_xr_surface_v1, spatiand_xr_v1};

    #[test]
    fn a_window_put_away_is_suspended_and_one_on_show_is_not() {
        assert_eq!(away_to_tell(Some(6), true, false), Some(true));
        assert_eq!(away_to_tell(Some(7), true, false), Some(true));
        assert_eq!(away_to_tell(Some(6), false, false), Some(false));
    }

    #[test]
    fn a_window_put_away_but_shown_elsewhere_is_not_away() {
        // The Mac's 2D mode shows the session's windows on its desktop, put away in the room or not.
        assert_eq!(away_to_tell(Some(6), true, true), Some(false));
    }

    #[test]
    fn an_old_client_and_an_x11_window_are_told_nothing() {
        assert_eq!(away_to_tell(Some(5), true, false), None);
        assert_eq!(away_to_tell(Some(1), false, false), None);
        // An X11 window has no xdg toplevel to be told with.
        assert_eq!(away_to_tell(None, true, false), None);
    }

    /// A room with nothing to draw into, as the room starts (`Spatiand::new`), and nothing run
    /// but what a test asks of it.
    pub(crate) struct Room {
        _event_loop: smithay::reexports::calloop::EventLoop<'static, crate::Runtime>,
        pub(crate) display: smithay::reexports::wayland_server::Display<Spatiand>,
        pub(crate) state: Spatiand,
    }

    /// **What a room needs of its surroundings, where the system has none of it**: a Mac has no
    /// runtime folder for the room's socket and no keyboard layouts, and the app says where its own
    /// are before it makes the room (`mac::prepare`, crates/spatiand-mac). The same here, once, for
    /// what is not said already: without it every test of a room failed on a Mac in
    /// `Spatiand::new` -- "failed to create keyboard: BadKeymap", then "could not open a wayland
    /// socket" (2026-12-24, the first time they were run there).
    #[cfg(target_os = "macos")]
    fn surroundings() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
                let dir = std::env::temp_dir().join("spatiand-tests-runtime");
                let _ = std::fs::create_dir_all(&dir);
                std::env::set_var("XDG_RUNTIME_DIR", &dir);
            }
            if std::env::var_os("XKB_CONFIG_ROOT").is_none() {
                let layouts = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../mac/xkbcommon/out/xkb"));
                if layouts.join("rules/evdev").exists() {
                    std::env::set_var("XKB_CONFIG_ROOT", layouts);
                }
            }
        });
    }

    #[cfg(not(target_os = "macos"))]
    fn surroundings() {}

    pub(crate) fn room() -> Room {
        surroundings();
        let event_loop = smithay::reexports::calloop::EventLoop::<'static, crate::Runtime>::try_new().expect("an event loop");
        let mut display = smithay::reexports::wayland_server::Display::<Spatiand>::new().expect("a display");
        let state = Spatiand::new(&mut display, &event_loop.handle());
        Room { _event_loop: event_loop, display, state }
    }

    /// What a client of the room has been told.
    #[derive(Default)]
    pub(crate) struct Seen {
        globals: Vec<(u32, String, u32)>,
        /// Each configure of its toplevel: whether it said `suspended`.
        pub(crate) configures: Vec<bool>,
        /// And the size each asked for.
        pub(crate) sizes: Vec<(i32, i32)>,
        /// Whether the last configure said it is the active window.
        pub(crate) active: bool,
        /// The token of the place this client asked its window for (`spatiand_xr_embed_v1`).
        token: Option<String>,
        /// Where each of its menus was told to be, and how large (`xdg_popup.configure`).
        pub(crate) menus: Vec<(i32, i32, i32, i32)>,
        /// What its keyboard was told: `("enter", keys held)`, `("leave", 0)`, `("down", key)`,
        /// `("up", key)`.
        pub(crate) keys: Vec<(&'static str, u32)>,
        /// What it may paste now, if anything.
        pub(crate) pasteable: Option<wayland_client::protocol::wl_data_offer::WlDataOffer>,
        /// The forms its own copy has been asked for in.
        pub(crate) given: Vec<String>,
        /// One that takes its time over what it has copied: the pipes it was given to write that into, once it is asked.
        pub(crate) slow: Option<Vec<(String, std::fs::File)>>,
        /// The media keys it was told of: which, and 1 as it went down or 0 as it came up.
        pub(crate) media: Vec<(u32, u32)>,
        /// The serial its keyboard came to its window with, and the token it was given to call a
        /// window with (`xdg_activation_v1`).
        pub(crate) entered: Option<u32>,
        pub(crate) token_to_call: Option<String>,
        /// The serial its pointer came to its window with.
        pub(crate) pointed: Option<u32>,
        /// The layers it was refused, and those it lost (`spatiand_xr_surface_v1`).
        pub(crate) layers: Vec<(&'static str, spatiand_xr_surface_v1::Layer)>,
        /// How many of its frame callbacks have been answered.
        pub(crate) frames: u32,
    }

    /// A client of the room in this thread, turned by hand ([`turn`]).
    pub(crate) struct Client {
        pub(crate) connection: Connection,
        pub(crate) queue: EventQueue<Seen>,
        registry: wl_registry::WlRegistry,
        pub(crate) seen: Seen,
    }

    impl Client {
        pub(crate) fn new(room: &mut Room) -> Client {
            let mut client = Client::joining(&room.display.handle());
            turn(room, &mut client);
            client
        }

        /// The same, before the room has answered it.
        pub(crate) fn joining(room: &smithay::reexports::wayland_server::DisplayHandle) -> Client {
            let (server, client) = std::os::unix::net::UnixStream::pair().expect("a socket pair");
            let mut room = room.clone();
            room.insert_client(server, std::sync::Arc::new(ClientState::default()))
                .expect("the client in the room");
            let connection = Connection::from_socket(client).expect("a connection");
            let queue = connection.new_event_queue();
            let registry = connection.display().get_registry(&queue.handle(), ());
            Client { connection, queue, registry, seen: Seen::default() }
        }

        pub(crate) fn bind<I: Proxy + 'static>(&self, interface: &str, most: u32) -> I
        where
            Seen: Dispatch<I, ()>,
        {
            let (name, _, version) = self.seen.globals.iter().find(|(_, i, _)| i == interface).cloned().expect("the global");
            self.registry.bind::<I, (), Seen>(name, version.min(most), &self.queue.handle(), ())
        }

        /// A toplevel, before anything is committed: the room has it as a window from now.
        pub(crate) fn toplevel(&self, xdg_version: u32) -> (wl_surface::WlSurface, xdg_surface::XdgSurface, xdg_toplevel::XdgToplevel) {
            let qh = self.queue.handle();
            let compositor: wl_compositor::WlCompositor = self.bind("wl_compositor", 4);
            let wm: xdg_wm_base::XdgWmBase = self.bind("xdg_wm_base", xdg_version);
            let surface = compositor.create_surface(&qh, ());
            let xdg = wm.get_xdg_surface(&surface, &qh, ());
            let toplevel = xdg.get_toplevel(&qh, ());
            (surface, xdg, toplevel)
        }

        /// A picture: 4 by 4 pixels in shared memory, attached and committed.
        pub(crate) fn draw(&self, surface: &wl_surface::WlSurface) {
            self.draw_sized(surface, 4, 4);
        }

        /// Memory with a descriptor, for a picture: anonymous where there is such a thing; a Mac
        /// has none and does have a temporary directory (as `spatiand_app`'s own buffers). These
        /// tests are the Mac's too -- its crate builds this file -- and did not compile there.
        fn memory() -> std::fs::File {
            #[cfg(any(target_os = "linux", target_os = "android"))]
            {
                // SAFETY: a new descriptor, owned from here.
                let fd = unsafe { OwnedFd::from_raw_fd(libc::memfd_create(c"away-test".as_ptr(), libc::MFD_CLOEXEC)) };
                std::fs::File::from(fd)
            }
            #[cfg(not(any(target_os = "linux", target_os = "android")))]
            {
                static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
                let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let path = std::env::temp_dir().join(format!("spatiand-away-test-{}-{n}", std::process::id()));
                let file = std::fs::OpenOptions::new().read(true).write(true).create_new(true).open(&path).expect("the picture's memory");
                // Gone from the folder at once: the descriptor is what is shared.
                let _ = std::fs::remove_file(&path);
                file
            }
        }

        /// A picture of `w` by `h` pixels.
        pub(crate) fn draw_sized(&self, surface: &wl_surface::WlSurface, w: i32, h: i32) {
            self.draw_these(surface, (w, h), &vec![0; (w * h * 4) as usize], wl_shm::Format::Xrgb8888);
        }

        /// A picture of these.
        pub(crate) fn draw_these(&self, surface: &wl_surface::WlSurface, (w, h): (i32, i32), pixels: &[u8], format: wl_shm::Format) {
            let shm: wl_shm::WlShm = self.bind("wl_shm", 1);
            let file = Self::memory();
            std::os::unix::fs::FileExt::write_all_at(&file, pixels, 0).expect("the picture's memory");
            let pool = shm.create_pool(file.as_fd(), pixels.len() as i32, &self.queue.handle(), ());
            let buffer = pool.create_buffer(0, w, h, w * 4, format, &self.queue.handle(), ());
            surface.attach(Some(&buffer), 0, 0);
            surface.damage_buffer(0, 0, w, h);
            surface.commit();
        }
    }

    /// What each side has to say, said and answered, a few times over.
    pub(crate) fn turn(room: &mut Room, client: &mut Client) {
        for _ in 0..4 {
            client.connection.flush().expect("the client's requests sent");
            room.display.dispatch_clients(&mut room.state).expect("the room's dispatch");
            room.display.flush_clients().expect("the room's events sent");
            if let Some(guard) = client.queue.prepare_read() {
                let _ = guard.read();
            }
            client.queue.dispatch_pending(&mut client.seen).expect("the client's dispatch");
        }
    }

    /// The room's window of the client's newest toplevel.
    pub(crate) fn newest(room: &Room) -> smithay::desktop::Window {
        room.state.space.elements().last().cloned().expect("a window in the room")
    }

    /// A client's window, configured and drawn once: what it was told so far, and its window.
    pub(crate) fn shown_window(room: &mut Room, client: &mut Client, xdg_version: u32) -> (wl_surface::WlSurface, xdg_surface::XdgSurface, xdg_toplevel::XdgToplevel, smithay::desktop::Window) {
        let (surface, xdg, toplevel) = client.toplevel(xdg_version);
        turn(room, client);
        let window = newest(room);
        surface.commit();
        turn(room, client);
        client.draw(&surface);
        turn(room, client);
        assert_eq!(client.seen.configures.first(), Some(&false), "its first configure says nothing of being away");
        (surface, xdg, toplevel, window)
    }

    /// A client with a keyboard and two windows, the first of them the one being used; and what
    /// keeps them alive.
    fn two_of_one_application(room: &mut Room) -> (Client, [(wl_surface::WlSurface, smithay::desktop::Window); 2], Vec<Box<dyn std::any::Any>>) {
        let mut client = Client::new(room);
        let seat: wl_seat::WlSeat = client.bind("wl_seat", 5);
        let keys = seat.get_keyboard(&client.queue.handle(), ());
        let (first, xdg1, top1, window1) = shown_window(room, &mut client, 6);
        let (second, xdg2, top2, window2) = shown_window(room, &mut client, 6);
        room.state.focus_window(&window1);
        room.state.settle_keyboard_focus();
        turn(room, &mut client);
        assert!(room.state.layout.is_focused(&window1));
        assert!(client.seen.entered.is_some(), "its keyboard came to its window");
        (client, [(first, window1), (second, window2)], vec![Box::new(seat), Box::new(keys), Box::new(xdg1), Box::new(top1), Box::new(xdg2), Box::new(top2)])
    }

    /// The client asks for a token as Chromium does -- the serial its keyboard came with, the
    /// window it is asked from -- and calls `surface` with it.
    fn call(room: &mut Room, client: &mut Client, from: &wl_surface::WlSurface, serial: Option<u32>, surface: &wl_surface::WlSurface) {
        let qh = client.queue.handle();
        let activation: xdg_activation_v1::XdgActivationV1 = client.bind("xdg_activation_v1", 1);
        let seat: wl_seat::WlSeat = client.bind("wl_seat", 5);
        let token = activation.get_activation_token(&qh, ());
        if let Some(serial) = serial {
            token.set_serial(serial, &seat);
        }
        token.set_surface(from);
        token.commit();
        client.seen.token_to_call = None;
        turn(room, client);
        let given = client.seen.token_to_call.clone().expect("a token, whatever it is worth");
        activation.activate(given, surface);
        turn(room, client);
    }

    /// The owner, 2026-12-29: a profile chosen in SpatiMesh's menu that had a window already --
    /// behind others, out of his view -- did nothing, as nothing answered `xdg_activation_v1`.
    #[test]
    fn a_window_its_application_calls_comes_before_the_buddy_with_the_keyboard() {
        let mut room = room();
        let (mut client, [(first, _window1), (second, window2)], _kept) = two_of_one_application(&mut room);
        // Out of his view, and put away as well.
        let mut placement = room.state.layout.get(&window2).expect("its place");
        placement.yaw = room.state.spawn_yaw - 1.2;
        room.state.layout.set(&window2, placement);
        room.state.hide_window(&window2);
        let serial = client.seen.entered;
        call(&mut room, &mut client, &first, serial, &second);
        assert!(!room.state.layout.is_hidden(&window2), "out of hiding");
        assert!(room.state.layout.is_focused(&window2), "the keyboard is on it");
        let now = room.state.layout.get(&window2).expect("its place");
        assert_eq!((now.yaw, now.pitch), (room.state.spawn_yaw, crate::window::clamp_pitch(room.state.layout.view_pitch)), "where he looks");
        assert_eq!((now.width, now.radius > 0.0), (placement.width, true), "its size is his");
    }

    #[test]
    fn a_window_called_that_he_can_see_stays_where_he_put_it() {
        let mut room = room();
        let (mut client, [(first, window1), (second, window2)], _kept) = two_of_one_application(&mut room);
        let mut placement = room.state.layout.get(&window2).expect("its place");
        placement.yaw = room.state.spawn_yaw + 10f64.to_radians();
        room.state.layout.set(&window2, placement);
        let serial = client.seen.entered;
        call(&mut room, &mut client, &first, serial, &second);
        assert!(room.state.layout.is_focused(&window2), "the keyboard is on it");
        let now = room.state.layout.get(&window2).expect("its place");
        assert_eq!((now.yaw, now.pitch), (placement.yaw, placement.pitch), "in his view: not moved from where it stood");
        // Nor one that stands edge to edge beside the window he looks at (28 degrees wide each at
        // their distance), of which he sees a part: what he arranged is kept.
        room.state.focus_window(&window1);
        room.state.settle_keyboard_focus();
        turn(&mut room, &mut client);
        placement.yaw = room.state.spawn_yaw + 29f64.to_radians();
        room.state.layout.set(&window2, placement);
        let serial = client.seen.entered;
        call(&mut room, &mut client, &first, serial, &second);
        assert!(room.state.layout.is_focused(&window2));
        assert_eq!(room.state.layout.get(&window2).map(|p| p.yaw), Some(placement.yaw), "beside the one he looks at: where it stood");
        // He turns away from both: called, it comes before him.
        room.state.focus_window(&window1);
        room.state.settle_keyboard_focus();
        turn(&mut room, &mut client);
        room.state.aim_new_windows(placement.yaw - 90f64.to_radians(), 0.0, (46.0, 26.0));
        let serial = client.seen.entered;
        call(&mut room, &mut client, &first, serial, &second);
        assert_eq!(room.state.layout.get(&window2).map(|p| p.yaw), Some(room.state.spawn_yaw), "out of his view: where he looks");
    }

    /// A tab of SpatiMesh dragged onto the window beside: Chromium calls that window with the
    /// button still held, and it was turned to where he looks, from under the pointer.
    #[test]
    fn a_window_called_while_something_is_dragged_stays_where_it_stands() {
        let mut room = room();
        let (mut client, [(first, window1), (second, window2)], _kept) = two_of_one_application(&mut room);
        let mut placement = room.state.layout.get(&window2).expect("its place");
        placement.yaw = room.state.spawn_yaw + 60f64.to_radians();
        room.state.layout.set(&window2, placement);
        room.state.dragging = true;
        let serial = client.seen.entered;
        call(&mut room, &mut client, &first, serial, &second);
        assert!(room.state.layout.is_focused(&window2), "the keyboard is on it");
        assert_eq!(room.state.layout.get(&window2).map(|p| p.yaw), Some(placement.yaw), "under the pointer still");
        // Let go of: called again from the other, it comes before him.
        room.state.dragging = false;
        room.state.focus_window(&window1);
        room.state.settle_keyboard_focus();
        turn(&mut room, &mut client);
        let serial = client.seen.entered;
        call(&mut room, &mut client, &first, serial, &second);
        assert_eq!(room.state.layout.get(&window2).map(|p| p.yaw), Some(room.state.spawn_yaw), "where he looks");
    }

    #[test]
    fn a_window_is_not_called_by_an_application_he_is_not_using_nor_without_an_act_of_his() {
        let mut room = room();
        let (mut client, [(first, window1), (second, window2)], _kept) = two_of_one_application(&mut room);
        let mut placement = room.state.layout.get(&window2).expect("its place");
        placement.yaw = room.state.spawn_yaw - 1.2;
        room.state.layout.set(&window2, placement);
        // No press or key of his is named.
        call(&mut room, &mut client, &first, None, &second);
        assert!(room.state.layout.is_focused(&window1), "nothing named: the keyboard stays");
        assert_eq!(room.state.layout.get(&window2).map(|p| p.yaw), Some(placement.yaw));
        // Another application has the keyboard: this one, in the background, calls nothing.
        let mut other = Client::new(&mut room);
        let (_surface, _xdg, _top, used) = shown_window(&mut room, &mut other, 6);
        room.state.focus_window(&used);
        room.state.settle_keyboard_focus();
        turn(&mut room, &mut client);
        let serial = client.seen.entered;
        call(&mut room, &mut client, &first, serial, &second);
        assert!(room.state.layout.is_focused(&used), "the keyboard stays with the application he is using");
        assert_eq!(room.state.layout.get(&window2).map(|p| p.yaw), Some(placement.yaw), "and the window where it was");
        // The one being used calls its own window that has the keyboard already: left alone.
        room.state.focus_window(&window1);
        room.state.settle_keyboard_focus();
        turn(&mut room, &mut client);
        let before = room.state.layout.get(&window1);
        let serial = client.seen.entered;
        call(&mut room, &mut client, &first, serial, &first);
        assert_eq!(room.state.layout.get(&window1).map(|p| (p.yaw, p.radius)), before.map(|p| (p.yaw, p.radius)));
    }

    /// A link an application asks for opens in a SpatiMesh that may be running already, as a tab
    /// of a window behind the buddy: SpatiMesh is started with a token of the room's own, hands
    /// it to the one that is running, and that one calls the window by it -- though it is not the
    /// application being used.
    #[test]
    fn a_window_called_by_the_token_the_room_gave_its_application_comes_before_the_buddy() {
        let mut room = room();
        let (mut client, [(_first, _window1), (second, window2)], _kept) = two_of_one_application(&mut room);
        let mut placement = room.state.layout.get(&window2).expect("its place");
        placement.yaw = room.state.spawn_yaw + 100f64.to_radians();
        room.state.layout.set(&window2, placement);
        // Another application is the one being used.
        let mut other = Client::new(&mut room);
        let (_surface, _xdg, _top, used) = shown_window(&mut room, &mut other, 6);
        room.state.focus_window(&used);
        room.state.settle_keyboard_focus();
        turn(&mut room, &mut client);
        let activation: xdg_activation_v1::XdgActivationV1 = client.bind("xdg_activation_v1", 1);
        // A token nobody gave it calls nothing.
        activation.activate("not-a-token-of-the-rooms".into(), &second);
        turn(&mut room, &mut client);
        assert!(room.state.layout.is_focused(&used));
        assert_eq!(room.state.layout.get(&window2).map(|p| p.yaw), Some(placement.yaw));
        // The room's own: the window comes before the buddy, with the keyboard.
        let token = room.state.token_to_call_with();
        activation.activate(token.clone(), &second);
        turn(&mut room, &mut client);
        assert!(room.state.layout.is_focused(&window2), "called by the room's token: it has the keyboard");
        assert_eq!(room.state.layout.get(&window2).map(|p| p.yaw), Some(room.state.spawn_yaw), "and stands where he looks");
        // Once: the same token again, after he went back to the other, calls nothing.
        room.state.focus_window(&used);
        room.state.settle_keyboard_focus();
        turn(&mut room, &mut client);
        activation.activate(token, &second);
        turn(&mut room, &mut client);
        assert!(room.state.layout.is_focused(&used), "a token is good for one call");
        // And a program that is not SpatiMesh is given none (SpatiMesh is not installed in a test).
        let app = spatiand_shell::AppEntry { name: "Notes".into(), exec: "/usr/bin/notes".into(), icon: None, categories: Vec::new(), working_dir: None };
        assert!(room.state.launch_token(&app).is_empty());
    }

    #[test]
    fn a_window_put_away_is_told_it_is_suspended_and_told_it_is_not_when_shown_again() {
        let mut room = room();
        let mut client = Client::new(&mut room);
        let (surface, _xdg, _toplevel, window) = shown_window(&mut room, &mut client, 6);
        let before = client.seen.configures.len();
        room.state.hide_window(&window);
        turn(&mut room, &mut client);
        assert_eq!(client.seen.configures.last(), Some(&true), "put away: suspended");
        assert!(client.seen.configures.len() > before);
        // Told once: put away again, nothing more is sent.
        let told = client.seen.configures.len();
        room.state.hide_window(&window);
        turn(&mut room, &mut client);
        assert_eq!(client.seen.configures.len(), told);
        room.state.show_window(&window);
        turn(&mut room, &mut client);
        assert_eq!(client.seen.configures.last(), Some(&false), "shown again: no longer suspended");
        // Its next picture is the one waited for, and said once.
        assert_eq!(room.state.shown_again.len(), 1);
        client.draw(&surface);
        turn(&mut room, &mut client);
        assert!(room.state.shown_again.is_empty(), "it drew again");
    }

    #[test]
    fn a_window_put_away_and_shown_again_is_asked_to_be_the_size_it_is() {
        // Not the room's first offer, which is still pending for a window that chose its own size:
        // the Rust SDK takes a configure's size for a resize, and its window came back resized.
        let mut room = room();
        let mut client = Client::new(&mut room);
        let (_surface, _xdg, _toplevel, window) = shown_window(&mut room, &mut client, 6);
        assert_eq!(client.seen.sizes.first(), Some(&(1280, 800)), "the room's first offer");
        let told = client.seen.sizes.len();
        room.state.hide_window(&window);
        turn(&mut room, &mut client);
        room.state.show_window(&window);
        turn(&mut room, &mut client);
        assert!(client.seen.sizes.len() >= told + 2);
        assert!(client.seen.sizes[told..].iter().all(|s| *s == (4, 4)), "the size it drew at, 4x4: {:?}", client.seen.sizes);
    }

    #[test]
    fn a_window_brought_back_from_the_room_or_pinned_is_told_it_is_not_away() {
        let mut room = room();
        let mut client = Client::new(&mut room);
        let (_surface, _xdg, _toplevel, window) = shown_window(&mut room, &mut client, 6);
        // As a page's WebXR session's browser window is put away and brought back.
        room.state.hide_window(&window);
        turn(&mut room, &mut client);
        room.state.bring_back_window(&window);
        turn(&mut room, &mut client);
        assert_eq!(client.seen.configures.last(), Some(&false));
        assert!(!room.state.layout.is_hidden(&window));
        // Pinned to the glass, a window is out of hiding.
        room.state.hide_window(&window);
        turn(&mut room, &mut client);
        assert_eq!(client.seen.configures.last(), Some(&true));
        room.state.pin_window(&window, true);
        turn(&mut room, &mut client);
        assert_eq!(client.seen.configures.last(), Some(&false));
    }

    #[test]
    fn a_window_put_away_before_its_first_configure_is_told_with_that_one() {
        // A browser's new window while its page's session is the room is put away as it arrives.
        let mut room = room();
        let mut client = Client::new(&mut room);
        let (surface, _xdg, _toplevel) = client.toplevel(6);
        turn(&mut room, &mut client);
        let window = newest(&room);
        room.state.hide_window(&window);
        turn(&mut room, &mut client);
        assert!(client.seen.configures.is_empty(), "nothing before its first commit");
        surface.commit();
        turn(&mut room, &mut client);
        assert_eq!(client.seen.configures, [true]);
    }

    #[test]
    fn an_old_client_is_sent_nothing_when_its_window_is_put_away_or_shown() {
        let mut room = room();
        let mut client = Client::new(&mut room);
        let (_surface, _xdg, _toplevel, window) = shown_window(&mut room, &mut client, 5);
        let told = client.seen.configures.len();
        room.state.hide_window(&window);
        turn(&mut room, &mut client);
        room.state.show_window(&window);
        turn(&mut room, &mut client);
        assert_eq!(client.seen.configures.len(), told, "a client of xdg_wm_base 5 is sent no configure for it");
        assert!(room.state.shown_again.is_empty());
    }

    #[test]
    fn a_window_closed_while_away_or_before_it_drew_again_is_told_nothing_more() {
        let mut room = room();
        let mut client = Client::new(&mut room);
        let (surface, xdg, toplevel, window) = shown_window(&mut room, &mut client, 6);
        room.state.hide_window(&window);
        turn(&mut room, &mut client);
        room.state.show_window(&window);
        turn(&mut room, &mut client);
        assert_eq!(room.state.shown_again.len(), 1);
        room.state.hide_window(&window);
        turn(&mut room, &mut client);
        let told = client.seen.configures.len();
        // Closed while away, then brought back by a room that still holds it.
        toplevel.destroy();
        xdg.destroy();
        surface.destroy();
        turn(&mut room, &mut client);
        room.state.show_window(&window);
        room.state.bring_back_window(&window);
        turn(&mut room, &mut client);
        assert_eq!(client.seen.configures.len(), told);
        assert!(room.state.shown_again.is_empty());
        assert!(room.state.space.elements().next().is_none(), "the window is gone from the room");
    }

    /// A place in a client's window for another's: its token, once the room has said it.
    pub(crate) fn place(room: &mut Room, holder: &mut Client, surface: &wl_surface::WlSurface) -> (spatiand_xr_embed_v1::SpatiandXrEmbedV1, String) {
        let xr: spatiand_xr_v1::SpatiandXrV1 = holder.bind("spatiand_xr_v1", 13);
        let object = xr.get_xr_surface(surface, &holder.queue.handle(), ());
        let embed = object.get_embed(&holder.queue.handle(), ());
        embed.set_rect(0, 0, 4, 4);
        surface.commit();
        turn(room, holder);
        let token = holder.seen.token.clone().expect("the place's token");
        (embed, token)
    }

    /// A client's window that goes into the place of this token from its first commit, as
    /// SpatiMesh's viewer goes into SpatiLoupe's.
    pub(crate) fn guest_in(room: &mut Room, guest: &mut Client, token: &str) -> (wl_surface::WlSurface, spatiand_xr_surface_v1::SpatiandXrSurfaceV1) {
        let (surface, _xdg, _toplevel) = guest.toplevel(6);
        let xr: spatiand_xr_v1::SpatiandXrV1 = guest.bind("spatiand_xr_v1", 13);
        let object = xr.get_xr_surface(&surface, &guest.queue.handle(), ());
        object.set_embedded(token.to_string());
        surface.commit();
        turn(room, guest);
        guest.draw(&surface);
        turn(room, guest);
        (surface, object)
    }

    #[test]
    fn a_window_inside_a_place_is_away_with_its_holder() {
        let mut room = room();
        let mut holder = Client::new(&mut room);
        let (surface, _xdg, _toplevel, window) = shown_window(&mut room, &mut holder, 6);
        let (_embed, token) = place(&mut room, &mut holder, &surface);
        let mut guest = Client::new(&mut room);
        let (inside, object) = guest_in(&mut room, &mut guest, &token);
        assert_eq!(guest.seen.configures, [false], "inside a holder on show: not away");
        assert!(room.state.embeds.slots.iter().any(|s| s.guest.is_some()), "it is the place's inside");
        // Put away with its holder, and back with it; and back with it pinned.
        room.state.hide_window(&window);
        turn(&mut room, &mut guest);
        assert_eq!(guest.seen.configures.last(), Some(&true), "its holder put away: away");
        room.state.show_window(&window);
        turn(&mut room, &mut guest);
        assert_eq!(guest.seen.configures.last(), Some(&false), "its holder back: back");
        room.state.hide_window(&window);
        turn(&mut room, &mut guest);
        room.state.pin_window(&window, true);
        turn(&mut room, &mut guest);
        assert_eq!(guest.seen.configures.last(), Some(&false), "its holder pinned: back");
        // Out of the place while its holder is away: a window of its own, on show, and told so.
        room.state.pin_window(&window, false);
        room.state.hide_window(&window);
        turn(&mut room, &mut guest);
        assert_eq!(guest.seen.configures.last(), Some(&true));
        object.set_embedded(String::new());
        inside.commit();
        turn(&mut room, &mut guest);
        assert!(room.state.embeds.slots.iter().all(|s| s.guest.is_none()), "out of the place");
        assert_eq!(guest.seen.configures.last(), Some(&false), "out of a holder put away: on show");
        // And another window going into the place of a holder that is away is away from its
        // first configure.
        let mut late = Client::new(&mut room);
        let _ = guest_in(&mut room, &mut late, &token);
        assert_eq!(late.seen.configures, [true], "into a holder put away: away from the first");
        room.state.show_window(&window);
        turn(&mut room, &mut late);
        assert_eq!(late.seen.configures.last(), Some(&false));
    }

    /// The room's own client for a host's windows, the phone's and the Mac's
    /// (`crate::remote::client`), on a connection of the room's own, as `remote::session` makes it.
    pub(crate) fn own_client(room: &mut Room) -> (crate::remote::client::Client, wayland_client::EventQueue<crate::remote::client::Client>) {
        let (server, stream) = std::os::unix::net::UnixStream::pair().expect("a socket pair");
        room.display
            .handle()
            .insert_client(server, std::sync::Arc::new(ClientState { own: true, ..Default::default() }))
            .expect("the room's own client");
        // What it binds for pictures on Linux, which a room with no GPU does not offer.
        #[cfg(not(any(target_os = "android", target_os = "macos")))]
        let _dmabuf = room.state.dmabuf_state.create_global::<Spatiand>(&room.display.handle(), Vec::new());
        // It waits for the room's answers as it starts: the room is turned meanwhile.
        let making = std::thread::spawn(move || crate::remote::client::Client::new(stream));
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !making.is_finished() && std::time::Instant::now() < until {
            room.display.dispatch_clients(&mut room.state).expect("the room's dispatch");
            room.display.flush_clients().expect("the room's events sent");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        making.join().expect("the client's thread").expect("the client")
    }

    /// What the room and its own client have to say to each other, a few times over.
    pub(crate) fn own_turn(room: &mut Room, client: &mut crate::remote::client::Client, queue: &mut wayland_client::EventQueue<crate::remote::client::Client>) {
        for _ in 0..4 {
            crate::remote::client::pump(client, queue).expect("the client's pump");
            room.display.dispatch_clients(&mut room.state).expect("the room's dispatch");
            room.display.flush_clients().expect("the room's events sent");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    #[test]
    fn a_hosts_window_put_away_is_known_away_by_the_rooms_own_client() {
        // A host's window, the phone's own app's, the Mac's: their pictures come from elsewhere,
        // and the room told them nothing -- the host drew, encoded and sent for nobody.
        let mut room = room();
        let (mut client, mut queue) = own_client(&mut room);
        client.open(7, "remote.test.app", "A host's window");
        own_turn(&mut room, &mut client, &mut queue);
        let window = newest(&room);
        assert!(client.away().is_empty());
        client.away_changed = false;
        room.state.hide_window(&window);
        own_turn(&mut room, &mut client, &mut queue);
        assert!(std::mem::take(&mut client.away_changed), "put away: its client is told");
        assert_eq!(client.away(), [7]);
        room.state.show_window(&window);
        own_turn(&mut room, &mut client, &mut queue);
        assert!(std::mem::take(&mut client.away_changed));
        assert!(client.away().is_empty(), "shown again: not away");
        // Closed while away: the set changes too.
        room.state.hide_window(&window);
        own_turn(&mut room, &mut client, &mut queue);
        client.away_changed = false;
        client.close(7);
        assert!(client.away_changed && client.away().is_empty());
    }

    /// A program may destroy a window's surface and keep its toplevel: the window is out of the
    /// room's `Space` from then, and its place in the layout stayed, with the keyboard.
    #[test]
    fn a_window_whose_surface_has_gone_leaves_the_room_and_the_keyboard_goes_to_another() {
        let mut room = room();
        let mut client = Client::new(&mut room);
        let seat: wl_seat::WlSeat = client.bind("wl_seat", 5);
        let _keys = seat.get_keyboard(&client.queue.handle(), ());
        let (_first, _xdg1, _top1, window1) = shown_window(&mut room, &mut client, 6);
        let (second, _xdg2, top2, window2) = shown_window(&mut room, &mut client, 6);
        for window in [&window1, &window2] {
            room.state.focus_window(window);
            room.state.settle_keyboard_focus();
            turn(&mut room, &mut client);
        }
        let id = room.state.layout.id_of(&window2).expect("its number");
        client.seen.keys.clear();
        second.destroy();
        turn(&mut room, &mut client);
        // A frame of any loop.
        room.state.space.refresh();
        room.state.settle_keyboard_focus();
        turn(&mut room, &mut client);
        assert_eq!(room.state.layout.len(), 1, "its place has gone with it");
        assert!(room.state.departed_windows.contains(&id), "and is said to have, as any window that closes");
        assert!(room.state.layout.is_focused(&window1), "the one used before it is the one in use");
        assert_eq!(client.seen.keys.last().map(|(what, _)| *what), Some("enter"), "and the keyboard is on it: {:?}", client.seen.keys);
        // The toplevel going after it changes nothing more, and the room goes on.
        top2.destroy();
        turn(&mut room, &mut client);
        assert_eq!(room.state.departed_windows.iter().filter(|gone| **gone == id).count(), 1);
        assert!(room.state.layout.is_focused(&window1));
    }

    /// What still has hold of a window as it closes -- a pull at its edge, a row of a list, a press
    /// -- may put it somewhere or give it the keyboard once more. It was given a new number and a
    /// place by that, which nothing ever took away: a place with no window in it, in use.
    #[test]
    fn a_window_that_has_gone_is_given_no_place_and_no_keyboard() {
        let mut room = room();
        let mut client = Client::new(&mut room);
        let (_first, _xdg1, _top1, window1) = shown_window(&mut room, &mut client, 6);
        let (_second, xdg2, top2, window2) = shown_window(&mut room, &mut client, 6);
        room.state.focus_window(&window2);
        let held = room.state.layout.get(&window2).expect("its place");
        top2.destroy();
        xdg2.destroy();
        turn(&mut room, &mut client);
        assert_eq!(room.state.layout.len(), 1);
        let put = room.state.layout.times_put();
        room.state.layout.set(&window2, held);
        assert_eq!(room.state.layout.len(), 1, "a place for a window that has gone");
        assert_eq!(room.state.layout.times_put(), put, "and nothing was put anywhere");
        room.state.layout.focus(&window2);
        assert_eq!(room.state.layout.id_of(&window2), None, "a number for a window that has gone");
        assert!(room.state.layout.is_focused(&window1), "the one that is left is still the one in use");
        // One that is there is put where it is put, as ever.
        room.state.layout.set(&window1, crate::window::Placement { yaw: 1.0, ..held });
        assert_eq!(room.state.layout.get(&window1).map(|p| p.yaw), Some(1.0));
        assert_ne!(room.state.layout.times_put(), put);
    }

    /// SpatiMesh's page in a place whose window closes is asked to close, and may stay: it has
    /// something to ask first. It was listed from then, and called it had the keyboard, unseen.
    #[test]
    fn a_window_left_by_the_place_it_was_inside_is_in_the_room_when_he_calls_it() {
        for pinned in [false, true] {
            let mut room = room();
            let mut holder = Client::new(&mut room);
            let (surface, xdg, toplevel, window) = shown_window(&mut room, &mut holder, 6);
            let (_embed, token) = place(&mut room, &mut holder, &surface);
            let mut guest = Client::new(&mut room);
            let _inside = guest_in(&mut room, &mut guest, &token);
            let inside = room.state.space.elements().find(|w| **w != window).cloned().expect("the window inside");
            assert!(crate::embed::is_guest_window(&room.state, &inside));
            // While it is inside, nothing gives it a place of its own.
            room.state.show_window(&inside);
            assert!(room.state.layout.get(&inside).is_none(), "the inside of a place has none");
            toplevel.destroy();
            xdg.destroy();
            surface.destroy();
            turn(&mut room, &mut holder);
            turn(&mut room, &mut guest);
            assert!(room.state.layout.is_empty(), "asked to close: not put before him for the moment that takes");
            let listed = room.state.open_windows();
            assert_eq!(listed.iter().map(|w| Some(w.id)).collect::<Vec<_>>(), [room.state.layout.id_of(&inside)], "it did not: it is in the list");
            if pinned {
                room.state.pin_window(&inside, true);
            } else {
                // As a loop does with a window chosen from the list.
                room.state.show_window(&inside);
                room.state.focus_window(&inside);
                assert!(room.state.layout.is_focused(&inside));
            }
            let there = room.state.layout.get(&inside).expect("a place in the room, to be drawn and pointed at");
            assert_eq!(there.yaw, room.state.spawn_yaw, "where he looks");
            assert_eq!(room.state.layout.is_pinned(&inside), pinned);
        }
    }

    #[test]
    fn a_window_inside_a_place_of_no_size_is_away_until_the_place_has_one() {
        // SpatiLoupe hides the PDF's place with a rectangle of no size while its carousel
        // slides: SpatiMesh's page inside drew on into it, unseen.
        let mut room = room();
        let mut holder = Client::new(&mut room);
        let (surface, _xdg, _toplevel, window) = shown_window(&mut room, &mut holder, 6);
        let (embed, token) = place(&mut room, &mut holder, &surface);
        let mut guest = Client::new(&mut room);
        let _inside = guest_in(&mut room, &mut guest, &token);
        assert_eq!(guest.seen.configures, [false], "inside a place on show: not away");
        embed.set_rect(0, 0, 0, 0);
        surface.commit();
        turn(&mut room, &mut holder);
        turn(&mut room, &mut guest);
        assert_eq!(guest.seen.configures.last(), Some(&true), "its place has no size: away");
        // The holder drawing again with the place still of no size says nothing more.
        let told = guest.seen.configures.len();
        holder.draw(&surface);
        turn(&mut room, &mut holder);
        turn(&mut room, &mut guest);
        assert_eq!(guest.seen.configures.len(), told);
        embed.set_rect(0, 0, 4, 4);
        surface.commit();
        turn(&mut room, &mut holder);
        turn(&mut room, &mut guest);
        assert_eq!(guest.seen.configures.last(), Some(&false), "its place has a size again: shown");
        // With its holder put away, a place given a size keeps it away.
        room.state.hide_window(&window);
        embed.set_rect(0, 0, 0, 0);
        surface.commit();
        turn(&mut room, &mut holder);
        embed.set_rect(0, 0, 4, 4);
        surface.commit();
        turn(&mut room, &mut holder);
        turn(&mut room, &mut guest);
        assert_eq!(guest.seen.configures.last(), Some(&true), "its holder is away");
        room.state.show_window(&window);
        turn(&mut room, &mut guest);
        assert_eq!(guest.seen.configures.last(), Some(&false));
    }

    /// The keyboard given to `window`, as a focus change tells the windows which is active
    /// (`sync_activation`: this room has no keyboard of its own to move).
    fn activate(room: &mut Room, window: &smithay::desktop::Window) {
        let surface = window.toplevel().expect("a toplevel").wl_surface().clone();
        room.state.sync_activation(Some(&super::KeyboardFocus::Wayland(surface)));
    }

    #[test]
    fn a_window_of_a_size_of_its_own_is_asked_for_that_size_as_its_focus_comes_and_goes() {
        // The Rust SDK opens a window at its own size and takes a configure's size for a resize:
        // the room's first offer, still pending, came again with the focus.
        let mut room = room();
        let mut client = Client::new(&mut room);
        let (_surface, _xdg, _toplevel, window) = shown_window(&mut room, &mut client, 6);
        let mut other = Client::new(&mut room);
        let (_s, _x, _t, elsewhere) = shown_window(&mut room, &mut other, 6);
        assert_eq!(client.seen.sizes.first(), Some(&(1280, 800)), "the room's first offer");
        let told = client.seen.sizes.len();
        activate(&mut room, &window);
        turn(&mut room, &mut client);
        activate(&mut room, &elsewhere);
        turn(&mut room, &mut client);
        assert!(client.seen.sizes.len() >= told + 2, "told of its focus as it came and went: {:?}", client.seen.sizes);
        assert!(client.seen.sizes[told..].iter().all(|s| *s == (4, 4)), "the size it is, 4x4: {:?}", client.seen.sizes);
    }

    #[test]
    fn a_window_resized_by_the_room_is_asked_that_size_after_as_its_focus_moves() {
        let mut room = room();
        let mut client = Client::new(&mut room);
        let (surface, _xdg, _toplevel, window) = shown_window(&mut room, &mut client, 6);
        let mut other = Client::new(&mut room);
        let (_s, _x, _t, elsewhere) = shown_window(&mut room, &mut other, 6);
        // The handles drag it to 8x8: asked, and while the asking is in flight the focus moves --
        // the size asked stands.
        room.state.request_size(&window, (8, 8).into());
        activate(&mut room, &window);
        turn(&mut room, &mut client);
        assert_eq!(client.seen.sizes.last(), Some(&(8, 8)), "the room's size: {:?}", client.seen.sizes);
        client.draw_sized(&surface, 8, 8);
        turn(&mut room, &mut client);
        let told = client.seen.sizes.len();
        activate(&mut room, &elsewhere);
        turn(&mut room, &mut client);
        assert!(client.seen.sizes.len() > told && client.seen.sizes[told..].iter().all(|s| *s == (8, 8)), "the size it was resized to: {:?}", client.seen.sizes);
    }

    #[test]
    fn a_window_full_screen_is_the_size_the_room_says_and_a_floating_one_its_own() {
        let mut room = room();
        let mut client = Client::new(&mut room);
        let (surface, _xdg, toplevel, window) = shown_window(&mut room, &mut client, 6);
        // Full screen is granted at the size it is, not the room's first offer.
        toplevel.set_fullscreen(None);
        turn(&mut room, &mut client);
        assert_eq!(client.seen.sizes.last(), Some(&(4, 4)), "full screen at the size it is: {:?}", client.seen.sizes);
        // Resized by the room while full screen: that size, kept as it draws at another.
        room.state.request_size(&window, (8, 8).into());
        turn(&mut room, &mut client);
        assert_eq!(client.seen.sizes.last(), Some(&(8, 8)));
        client.draw(&surface);
        turn(&mut room, &mut client);
        room.state.hide_window(&window);
        turn(&mut room, &mut client);
        assert_eq!(client.seen.sizes.last(), Some(&(8, 8)), "full screen, the room's size stands: {:?}", client.seen.sizes);
        // Out of full screen, floating at the size it draws at.
        toplevel.unset_fullscreen();
        turn(&mut room, &mut client);
        room.state.show_window(&window);
        turn(&mut room, &mut client);
        assert_eq!(client.seen.sizes.last(), Some(&(4, 4)), "floating, its own size: {:?}", client.seen.sizes);
    }

    /// Two clients' windows, each drawn once at 4x4: the one to resize, and one for its focus to
    /// go to.
    fn two_windows(room: &mut Room) -> (Client, wl_surface::WlSurface, xdg_toplevel::XdgToplevel, smithay::desktop::Window, Client, smithay::desktop::Window) {
        let mut client = Client::new(room);
        let (surface, _xdg, toplevel, window) = shown_window(room, &mut client, 6);
        let mut other = Client::new(room);
        let (_s, _x, _t, elsewhere) = shown_window(room, &mut other, 6);
        (client, surface, toplevel, window, other, elsewhere)
    }

    /// The window's focus comes, then goes to `elsewhere`: two configures for another reason than a size.
    fn focus_comes_and_goes(room: &mut Room, client: &mut Client, window: &smithay::desktop::Window, elsewhere: &smithay::desktop::Window) {
        activate(room, window);
        turn(room, client);
        activate(room, elsewhere);
        turn(room, client);
    }

    #[test]
    fn a_window_resized_that_draws_its_old_size_after_the_ack_is_not_asked_it_back() {
        // The room's own client for a host's windows acks every configure at once, and the
        // host's pictures at the new size come a while after: one at the old size after the
        // ack was taken for the answer, and the next configure asked the host for its old size.
        let mut room = room();
        let (mut client, surface, _toplevel, window, _other, elsewhere) = two_windows(&mut room);
        room.state.request_size(&window, (8, 8).into());
        turn(&mut room, &mut client);
        let told = client.seen.sizes.len();
        client.draw_sized(&surface, 4, 4);
        turn(&mut room, &mut client);
        focus_comes_and_goes(&mut room, &mut client, &window, &elsewhere);
        assert!(client.seen.sizes.len() > told && client.seen.sizes[told - 1..].iter().all(|s| *s == (8, 8)), "the size asked, not the old: {:?}", client.seen.sizes);
    }

    #[test]
    fn a_window_that_draws_a_size_asked_on_the_way_is_still_asked_the_last() {
        // A drag is many asks, and the pictures lag them.
        let mut room = room();
        let (mut client, surface, _toplevel, window, _other, elsewhere) = two_windows(&mut room);
        room.state.request_size(&window, (8, 8).into());
        turn(&mut room, &mut client);
        room.state.request_size(&window, (12, 12).into());
        turn(&mut room, &mut client);
        client.draw_sized(&surface, 8, 8);
        turn(&mut room, &mut client);
        let told = client.seen.sizes.len();
        focus_comes_and_goes(&mut room, &mut client, &window, &elsewhere);
        assert!(client.seen.sizes.len() > told && client.seen.sizes[told..].iter().all(|s| *s == (12, 12)), "the last asked: {:?}", client.seen.sizes);
        client.draw_sized(&surface, 12, 12);
        turn(&mut room, &mut client);
        let told = client.seen.sizes.len();
        focus_comes_and_goes(&mut room, &mut client, &window, &elsewhere);
        assert!(client.seen.sizes.len() > told && client.seen.sizes[told..].iter().all(|s| *s == (12, 12)), "answered, the size it is: {:?}", client.seen.sizes);
    }

    #[test]
    fn a_window_that_answers_with_a_size_of_its_own_is_left_it_and_not_asked_again() {
        // A terminal's grid, a shape it keeps: asked 8x8, it is 6x6.
        let mut room = room();
        let (mut client, surface, _toplevel, window, _other, elsewhere) = two_windows(&mut room);
        room.state.request_size(&window, (8, 8).into());
        turn(&mut room, &mut client);
        client.draw_sized(&surface, 6, 6);
        turn(&mut room, &mut client);
        let told = client.seen.sizes.len();
        focus_comes_and_goes(&mut room, &mut client, &window, &elsewhere);
        assert!(client.seen.sizes.len() > told && client.seen.sizes[told..].iter().all(|s| *s == (6, 6)), "its own answer: {:?}", client.seen.sizes);
        // A drag held on 8x8 asks it again and again: refused once, asked no more.
        let told = client.seen.sizes.len();
        for _ in 0..3 {
            room.state.request_size(&window, (8, 8).into());
            turn(&mut room, &mut client);
        }
        assert_eq!(client.seen.sizes.len(), told, "not asked again: {:?}", client.seen.sizes);
        room.state.request_size(&window, (9, 9).into());
        turn(&mut room, &mut client);
        assert_eq!(client.seen.sizes.last(), Some(&(9, 9)), "another size is asked: {:?}", client.seen.sizes);
    }

    #[test]
    fn a_window_that_stays_the_size_it_was_is_asked_the_rooms_size_with_every_configure() {
        // Refused outright: as before, the size asked goes with each configure, and is not asked
        // again by itself.
        let mut room = room();
        let (mut client, surface, _toplevel, window, _other, elsewhere) = two_windows(&mut room);
        room.state.request_size(&window, (8, 8).into());
        turn(&mut room, &mut client);
        let told = client.seen.sizes.len();
        client.draw_sized(&surface, 4, 4);
        turn(&mut room, &mut client);
        client.draw_sized(&surface, 4, 4);
        turn(&mut room, &mut client);
        focus_comes_and_goes(&mut room, &mut client, &window, &elsewhere);
        room.state.hide_window(&window);
        turn(&mut room, &mut client);
        assert!(client.seen.sizes.len() > told + 1 && client.seen.sizes[told..].iter().all(|s| *s == (8, 8)), "the room's size each time: {:?}", client.seen.sizes);
        let told = client.seen.sizes.len();
        room.state.request_size(&window, (8, 8).into());
        turn(&mut room, &mut client);
        assert_eq!(client.seen.sizes.len(), told, "asked it again, nothing sent: {:?}", client.seen.sizes);
    }

    #[test]
    fn a_window_of_a_size_of_its_own_asked_for_the_rooms_first_offer_is_asked_it() {
        // Drawn at 4x4 where 1280x800 was offered: the last configure it took was 1280x800, and
        // a size the window was compared with that was never asked.
        let mut room = room();
        let mut client = Client::new(&mut room);
        let (_surface, _xdg, _toplevel, window) = shown_window(&mut room, &mut client, 6);
        let told = client.seen.sizes.len();
        room.state.request_size(&window, (1280, 800).into());
        turn(&mut room, &mut client);
        assert!(client.seen.sizes.len() > told && client.seen.sizes.last() == Some(&(1280, 800)), "asked: {:?}", client.seen.sizes);
    }

    #[test]
    fn a_resize_asked_while_full_screen_is_asked_again_once_floating() {
        // What was asked while full screen was undone by its end, which said a size of its own.
        let mut room = room();
        let mut client = Client::new(&mut room);
        let (_surface, _xdg, toplevel, window) = shown_window(&mut room, &mut client, 6);
        toplevel.set_fullscreen(None);
        turn(&mut room, &mut client);
        room.state.request_size(&window, (8, 8).into());
        turn(&mut room, &mut client);
        assert_eq!(client.seen.sizes.last(), Some(&(8, 8)));
        toplevel.unset_fullscreen();
        turn(&mut room, &mut client);
        assert_eq!(client.seen.sizes.last(), Some(&(4, 4)), "floating at the size it is: {:?}", client.seen.sizes);
        let told = client.seen.sizes.len();
        room.state.request_size(&window, (8, 8).into());
        turn(&mut room, &mut client);
        assert!(client.seen.sizes.len() > told && client.seen.sizes.last() == Some(&(8, 8)), "asked again: {:?}", client.seen.sizes);
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for Seen {
        fn event(seen: &mut Self, _: &wl_registry::WlRegistry, event: wl_registry::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
            if let wl_registry::Event::Global { name, interface, version } = event {
                seen.globals.push((name, interface, version));
            }
        }
    }

    impl Dispatch<xdg_wm_base::XdgWmBase, ()> for Seen {
        fn event(_: &mut Self, wm: &xdg_wm_base::XdgWmBase, event: xdg_wm_base::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
            if let xdg_wm_base::Event::Ping { serial } = event {
                wm.pong(serial);
            }
        }
    }

    impl Dispatch<xdg_surface::XdgSurface, ()> for Seen {
        fn event(_: &mut Self, xdg: &xdg_surface::XdgSurface, event: xdg_surface::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
            if let xdg_surface::Event::Configure { serial } = event {
                xdg.ack_configure(serial);
            }
        }
    }

    impl Dispatch<xdg_toplevel::XdgToplevel, ()> for Seen {
        fn event(seen: &mut Self, _: &xdg_toplevel::XdgToplevel, event: xdg_toplevel::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
            if let xdg_toplevel::Event::Configure { width, height, states } = event {
                let suspended = u32::from(xdg_toplevel::State::Suspended);
                seen.configures.push(states.chunks_exact(4).any(|s| u32::from_ne_bytes([s[0], s[1], s[2], s[3]]) == suspended));
                seen.sizes.push((width, height));
                let activated = u32::from(xdg_toplevel::State::Activated);
                seen.active = states.chunks_exact(4).any(|s| u32::from_ne_bytes([s[0], s[1], s[2], s[3]]) == activated);
            }
        }
    }

    impl Dispatch<xdg_popup::XdgPopup, ()> for Seen {
        fn event(seen: &mut Self, _: &xdg_popup::XdgPopup, event: xdg_popup::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
            if let xdg_popup::Event::Configure { x, y, width, height } = event {
                seen.menus.push((x, y, width, height));
            }
        }
    }

    impl Dispatch<wl_keyboard::WlKeyboard, ()> for Seen {
        fn event(seen: &mut Self, _: &wl_keyboard::WlKeyboard, event: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
            match event {
                wl_keyboard::Event::Enter { serial, keys, .. } => {
                    seen.entered = Some(serial);
                    seen.keys.push(("enter", keys.len() as u32 / 4));
                }
                wl_keyboard::Event::Leave { .. } => seen.keys.push(("leave", 0)),
                wl_keyboard::Event::Key { key, state, .. } => {
                    let down = state == wayland_client::WEnum::Value(wl_keyboard::KeyState::Pressed);
                    seen.keys.push((if down { "down" } else { "up" }, key));
                }
                _ => {}
            }
        }
    }

    impl Dispatch<xdg_activation_token_v1::XdgActivationTokenV1, ()> for Seen {
        fn event(seen: &mut Self, _: &xdg_activation_token_v1::XdgActivationTokenV1, event: xdg_activation_token_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
            if let xdg_activation_token_v1::Event::Done { token } = event {
                seen.token_to_call = Some(token);
            }
        }
    }

    wayland_client::delegate_noop!(Seen: ignore xdg_activation_v1::XdgActivationV1);
    wayland_client::delegate_noop!(Seen: ignore wl_seat::WlSeat);
    wayland_client::delegate_noop!(Seen: ignore xdg_positioner::XdgPositioner);
    wayland_client::delegate_noop!(Seen: ignore wl_compositor::WlCompositor);
    wayland_client::delegate_noop!(Seen: ignore wl_surface::WlSurface);
    wayland_client::delegate_noop!(Seen: ignore wl_shm::WlShm);
    wayland_client::delegate_noop!(Seen: ignore wl_shm_pool::WlShmPool);
    wayland_client::delegate_noop!(Seen: ignore wl_buffer::WlBuffer);
    wayland_client::delegate_noop!(Seen: ignore spatiand_xr_v1::SpatiandXrV1);

    impl Dispatch<spatiand_xr_surface_v1::SpatiandXrSurfaceV1, ()> for Seen {
        fn event(seen: &mut Self, _: &spatiand_xr_surface_v1::SpatiandXrSurfaceV1, event: spatiand_xr_surface_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
            match event {
                spatiand_xr_surface_v1::Event::LayerRefused { layer, .. } => seen.layers.extend(layer.into_result().ok().map(|layer| ("refused", layer))),
                spatiand_xr_surface_v1::Event::LayerLost { layer } => seen.layers.extend(layer.into_result().ok().map(|layer| ("lost", layer))),
                spatiand_xr_surface_v1::Event::MediaKey { key, pressed } => seen.media.push((key.into(), pressed)),
                _ => {}
            }
        }
    }

    impl Dispatch<spatiand_xr_embed_v1::SpatiandXrEmbedV1, ()> for Seen {
        fn event(seen: &mut Self, _: &spatiand_xr_embed_v1::SpatiandXrEmbedV1, event: spatiand_xr_embed_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
            if let spatiand_xr_embed_v1::Event::Token { token } = event {
                seen.token = Some(token);
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod client_tests {
    //! What a client may do to the room, and what the room does for it: a room of this process's
    //! own and clients of it (`away_tests`' room and client).
    use super::away_tests::{room, shown_window, turn, Client, Room, Seen};
    use wayland_client::protocol::{wl_callback, wl_compositor, wl_data_device, wl_data_device_manager, wl_data_offer, wl_data_source, wl_keyboard, wl_pointer, wl_seat, wl_shm, wl_surface};
    use spatiand_voice::Field;
    use wayland_protocols::wp::text_input::zv3::client::{zwp_text_input_manager_v3, zwp_text_input_v3};
    use wayland_protocols::xdg::shell::client::{xdg_popup, xdg_positioner, xdg_surface, xdg_wm_base};

    /// A surface with an xdg surface and no role yet.
    fn roleless(client: &Client) -> (wl_surface::WlSurface, xdg_surface::XdgSurface) {
        let qh = client.queue.handle();
        let compositor: wl_compositor::WlCompositor = client.bind("wl_compositor", 4);
        let wm: xdg_wm_base::XdgWmBase = client.bind("xdg_wm_base", 6);
        let surface = compositor.create_surface(&qh, ());
        let xdg = wm.get_xdg_surface(&surface, &qh, ());
        (surface, xdg)
    }

    /// Where a menu of `size` is asked to be: below and to the right of `at`, flipped and slid at
    /// an edge.
    fn below_right(client: &Client, at: (i32, i32), size: (i32, i32)) -> xdg_positioner::XdgPositioner {
        let wm: xdg_wm_base::XdgWmBase = client.bind("xdg_wm_base", 6);
        let positioner = wm.create_positioner(&client.queue.handle(), ());
        positioner.set_size(size.0, size.1);
        positioner.set_anchor_rect(at.0, at.1, 1, 1);
        positioner.set_anchor(xdg_positioner::Anchor::BottomRight);
        positioner.set_gravity(xdg_positioner::Gravity::BottomRight);
        positioner.set_constraint_adjustment(
            xdg_positioner::ConstraintAdjustment::FlipX
                | xdg_positioner::ConstraintAdjustment::FlipY
                | xdg_positioner::ConstraintAdjustment::SlideX
                | xdg_positioner::ConstraintAdjustment::SlideY,
        );
        positioner
    }

    pub(crate) fn menu(client: &Client, parent: &xdg_surface::XdgSurface, at: (i32, i32), size: (i32, i32)) -> (wl_surface::WlSurface, xdg_surface::XdgSurface, xdg_popup::XdgPopup) {
        let (surface, xdg) = roleless(client);
        let popup = xdg.get_popup(Some(parent), &below_right(client, at, size), &client.queue.handle(), ());
        (surface, xdg, popup)
    }

    /// How many menus the room keeps account of, closed ones with them.
    fn menus_kept(room: &Room) -> usize {
        format!("{:?}", room.state.popups).matches("PopupSurface {").count()
    }

    #[test]
    fn a_menu_that_has_closed_is_forgotten_and_one_still_open_is_not() {
        let mut room = room();
        let mut client = Client::new(&mut room);
        let (_surface, xdg, _toplevel, _window) = shown_window(&mut room, &mut client, 6);
        let (open, open_xdg, open_popup) = menu(&client, &xdg, (0, 0), (10, 10));
        open.commit();
        turn(&mut room, &mut client);
        let one = menus_kept(&room);
        assert!(one > 0, "the one open: {:?}", room.state.popups);
        for _ in 0..20 {
            let (surface, its, popup) = menu(&client, &xdg, (2, 2), (10, 10));
            surface.commit();
            turn(&mut room, &mut client);
            popup.destroy();
            its.destroy();
            surface.destroy();
            turn(&mut room, &mut client);
        }
        assert!(menus_kept(&room) <= one, "{} kept with one open", menus_kept(&room));
        let root = room.state.space.elements().next().and_then(|w| w.toplevel().cloned()).expect("the window");
        assert_eq!(smithay::desktop::PopupManager::popups_for_surface(root.wl_surface()).count(), 1, "the one open is its window's still");
        // And one opened after the last has closed is known as the first was.
        open_popup.destroy();
        open_xdg.destroy();
        open.destroy();
        turn(&mut room, &mut client);
        assert_eq!(menus_kept(&room), 0);
        let (again, _again_xdg, _again_popup) = menu(&client, &xdg, (0, 0), (10, 10));
        again.commit();
        turn(&mut room, &mut client);
        assert_eq!(smithay::desktop::PopupManager::popups_for_surface(root.wl_surface()).count(), 1);
        assert!(menus_kept(&room) > 0, "and is kept account of");
    }

    /// `what` done in a room of its own, or the room did not come back from it in ten seconds.
    fn comes_back(what: impl FnOnce() + Send + 'static) {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            what();
            let _ = tx.send(());
        });
        assert!(rx.recv_timeout(std::time::Duration::from_secs(10)).is_ok(), "the room never came back (or panicked)");
    }

    /// The client's requests said and the room's dispatch run, whatever becomes of the client.
    fn told(room: &mut Room, client: &mut Client) {
        for _ in 0..4 {
            let _ = client.connection.flush();
            let _ = room.display.dispatch_clients(&mut room.state);
            let _ = room.display.flush_clients();
            if let Some(guard) = client.queue.prepare_read() {
                let _ = guard.read();
            }
            let _ = client.queue.dispatch_pending(&mut client.seen);
        }
    }

    wayland_client::delegate_noop!(Seen: ignore zwp_text_input_manager_v3::ZwpTextInputManagerV3);
    wayland_client::delegate_noop!(Seen: ignore zwp_text_input_v3::ZwpTextInputV3);

    #[test]
    fn the_room_knows_what_the_field_with_the_keyboard_takes() {
        use zwp_text_input_v3::{ContentHint as Hint, ContentPurpose as Purpose};
        let mut room = room();
        let mut client = Client::new(&mut room);
        let (_surface, _xdg, _toplevel, window) = shown_window(&mut room, &mut client, 6);
        room.state.focus_window(&window);
        turn(&mut room, &mut client);
        let qh = client.queue.handle();
        let seat: wl_seat::WlSeat = client.bind("wl_seat", 7);
        let manager: zwp_text_input_manager_v3::ZwpTextInputManagerV3 = client.bind("zwp_text_input_manager_v3", 1);
        let input = manager.get_text_input(&seat, &qh, ());
        turn(&mut room, &mut client);
        let mut takes = |client: &mut Client| {
            turn(&mut room, client);
            crate::dictate::field_of(&room.state, false)
        };
        assert_eq!(takes(&mut client), Field::Text, "no field in use");
        // As SpatiMesh says it of a password's field, in one commit with the enabling.
        let enable = |hint: Hint, purpose: Purpose| {
            input.enable();
            input.set_content_type(hint, purpose);
        };
        enable(Hint::None, Purpose::Password);
        assert_eq!(takes(&mut client), Field::Text, "not said until it is committed");
        input.commit();
        assert_eq!(takes(&mut client), Field::Secret);
        // More said of the same field is said of a secret one still.
        input.set_cursor_rectangle(1, 2, 3, 4);
        input.commit();
        assert_eq!(takes(&mut client), Field::Secret);
        // The next field, which says nothing; one for a number; a password shown by its eye.
        input.disable();
        input.commit();
        assert_eq!(takes(&mut client), Field::Text);
        input.enable();
        input.commit();
        assert_eq!(takes(&mut client), Field::Text, "what was said of the field before is not this one's");
        input.set_content_type(Hint::None, Purpose::Number);
        input.commit();
        assert_eq!(takes(&mut client), Field::Numbers);
        input.set_content_type(Hint::HiddenText | Hint::SensitiveData, Purpose::Normal);
        input.commit();
        assert_eq!(takes(&mut client), Field::Secret);
        // A field of the room's own has the keys: whatever the window behind it says.
        assert_eq!(crate::dictate::field_of(&room.state, true), Field::Text);
        // Another window in front, whose program has no text input.
        let mut other = Client::new(&mut room);
        let (_s, _x, _t, front) = shown_window(&mut room, &mut other, 6);
        room.state.focus_window(&front);
        turn(&mut room, &mut other);
        assert_eq!(crate::dictate::field_of(&room.state, false), Field::Text);
    }

    impl wayland_client::Dispatch<wl_pointer::WlPointer, ()> for Seen {
        fn event(seen: &mut Seen, _: &wl_pointer::WlPointer, event: wl_pointer::Event, _: &(), _: &wayland_client::Connection, _: &wayland_client::QueueHandle<Seen>) {
            if let wl_pointer::Event::Enter { serial, .. } = event {
                seen.pointed = Some(serial);
            }
        }
    }

    /// **The pointer looks as the application under it has it**: an I-beam over its text. Where it shows an arrow or none, and
    /// once the pointer has gone from it, the room's own is there.
    #[test]
    fn an_applications_own_pointer_stands_for_the_rooms() {
        let mut room = room();
        let mut client = Client::new(&mut room);
        let (_surface, _xdg, _toplevel, window) = shown_window(&mut room, &mut client, 6);
        let qh = client.queue.handle();
        let pointer = client.bind::<wl_seat::WlSeat>("wl_seat", 5).get_pointer(&qh, ());
        turn(&mut room, &mut client);
        let points_at = |room: &mut Room, window: Option<&smithay::desktop::Window>| {
            let on = window.and_then(smithay::wayland::seat::WaylandFocus::wl_surface).map(|surface| (surface.into_owned(), (0.0, 0.0).into()));
            let event = smithay::input::pointer::MotionEvent { location: (1.0, 1.0).into(), serial: smithay::utils::SERIAL_COUNTER.next_serial(), time: 1 };
            room.state.seat.get_pointer().expect("a pointer").motion(&mut room.state, on, &event);
        };
        points_at(&mut room, Some(&window));
        turn(&mut room, &mut client);
        let entered = client.seen.pointed.expect("the pointer is on its window");
        let picture = client.bind::<wl_compositor::WlCompositor>("wl_compositor", 4).create_surface(&qh, ());
        let looks = |room: &mut Room, client: &mut Client| {
            turn(room, client);
            room.state.pointer_shape.as_ref().map(|(_, hotspot)| *hotspot)
        };
        pointer.set_cursor(entered, Some(&picture), 3, 4);
        assert_eq!(looks(&mut room, &mut client), None, "there is nothing on it yet");
        client.draw_sized(&picture, 9, 20);
        assert_eq!(looks(&mut room, &mut client), Some((3, 4)));
        // The arrow: of all there is to say of a place, that there is nothing to say of it.
        let super::pointer_picture::Picture { size: (w, h), pixels: arrow, .. } = super::pointer_picture::of_the_x_server();
        client.draw_these(&picture, (w as i32, h as i32), &arrow, wl_shm::Format::Argb8888);
        assert_eq!(looks(&mut room, &mut client), None, "an arrow");
        client.draw_sized(&picture, 9, 20);
        assert!(looks(&mut room, &mut client).is_some());
        pointer.set_cursor(entered, None, 0, 0);
        assert_eq!(looks(&mut room, &mut client), None, "hidden, as by a film");
        pointer.set_cursor(entered, Some(&picture), 3, 4);
        assert!(looks(&mut room, &mut client).is_some());
        points_at(&mut room, None);
        assert_eq!(looks(&mut room, &mut client), None, "the pointer is on no window");
    }

    #[test]
    fn a_menu_that_is_its_own_parent_does_not_hang_the_room() {
        comes_back(|| {
            let mut room = room();
            let mut other = Client::new(&mut room);
            let _kept = shown_window(&mut room, &mut other, 6);
            let mut client = Client::new(&mut room);
            let (surface, xdg) = roleless(&client);
            let _popup = xdg.get_popup(Some(&xdg), &below_right(&client, (0, 0), (10, 10)), &client.queue.handle(), ());
            surface.commit();
            told(&mut room, &mut client);
            // The other client's window goes on.
            turn(&mut room, &mut other);
            assert_eq!(room.state.space.elements().count(), 1);
        });
    }

    #[test]
    fn two_menus_that_are_each_others_parent_do_not_hang_the_room() {
        comes_back(|| {
            let mut room = room();
            let mut client = Client::new(&mut room);
            let (first, first_xdg) = roleless(&client);
            // A menu whose parent has no role yet, and then that parent made a menu of it.
            let (second, second_xdg, _popup) = menu(&client, &first_xdg, (0, 0), (10, 10));
            let _other = first_xdg.get_popup(Some(&second_xdg), &below_right(&client, (0, 0), (10, 10)), &client.queue.handle(), ());
            second.commit();
            first.commit();
            told(&mut room, &mut client);
        });
    }

    #[test]
    fn menus_nested_beyond_all_reason_do_not_end_the_room() {
        comes_back(|| {
            let mut room = room();
            let mut client = Client::new(&mut room);
            let (_surface, xdg, _toplevel, window) = shown_window(&mut room, &mut client, 6);
            let mut parents = vec![menu(&client, &xdg, (0, 0), (10, 10))];
            for n in 0..20_000 {
                let next = menu(&client, &parents[parents.len() - 1].1, (0, 0), (10, 10));
                next.0.commit();
                parents.push(next);
                if n % 50 == 0 {
                    told(&mut room, &mut client);
                    if client.connection.protocol_error().is_some() {
                        break;
                    }
                }
            }
            told(&mut room, &mut client);
            let surface = window.toplevel().unwrap().wl_surface().clone();
            let _ = smithay::desktop::PopupManager::popups_for_surface(&surface).count();
        });
    }

    #[test]
    fn a_menu_is_kept_in_the_window_as_large_as_it_is_not_as_it_was_offered() {
        // Drawn at 600x400 where 1280x800 was offered: a menu asked for at its right edge.
        let mut room = room();
        let mut client = Client::new(&mut room);
        let (surface, xdg, _toplevel) = client.toplevel(6);
        turn(&mut room, &mut client);
        surface.commit();
        turn(&mut room, &mut client);
        client.draw_sized(&surface, 600, 400);
        turn(&mut room, &mut client);
        let (popup, _x, _p) = menu(&client, &xdg, (590, 200), (200, 100));
        popup.commit();
        turn(&mut room, &mut client);
        let (x, y, w, h) = *client.seen.menus.last().expect("the menu was configured");
        assert!(x >= 0 && x + w <= 600 && y >= 0 && y + h <= 400, "outside its 600x400 window: {:?}", (x, y, w, h));
        // And one of a window larger than the offer opens where it was asked, not slid back.
        let (surface, xdg, _toplevel) = client.toplevel(6);
        turn(&mut room, &mut client);
        surface.commit();
        turn(&mut room, &mut client);
        client.draw_sized(&surface, 1900, 1000);
        turn(&mut room, &mut client);
        let (popup, _x, _p) = menu(&client, &xdg, (1500, 850), (200, 100));
        popup.commit();
        turn(&mut room, &mut client);
        assert_eq!(client.seen.menus.last(), Some(&(1501, 851, 200, 100)), "there is room for it in its 1900x1000 window");
    }

    fn keyboard(client: &Client) -> wl_keyboard::WlKeyboard {
        let seat: wl_seat::WlSeat = client.bind("wl_seat", 5);
        seat.get_keyboard(&client.queue.handle(), ())
    }

    /// A client with one window of its own and a keyboard, its window settled as the room's frame does.
    fn typed_into(room: &mut Room) -> (Client, smithay::desktop::Window, Vec<Box<dyn std::any::Any>>) {
        let mut client = Client::new(room);
        let keys = keyboard(&client);
        let (surface, xdg, toplevel, window) = shown_window(room, &mut client, 6);
        room.state.settle_keyboard_focus();
        turn(room, &mut client);
        (client, window, vec![Box::new(keys), Box::new(surface), Box::new(xdg), Box::new(toplevel)])
    }

    fn has_keyboard(seen: &Seen) -> bool {
        matches!(seen.keys.iter().rev().find(|(what, _)| matches!(*what, "enter" | "leave")), Some(("enter", _)))
    }

    #[test]
    fn as_a_window_closes_the_keyboard_goes_to_the_one_used_before_it_never_to_one_put_away() {
        for _ in 0..6 {
            let mut room = room();
            let (mut away, away_window, _a) = typed_into(&mut room);
            let (mut old, _old_window, _o) = typed_into(&mut room);
            let (mut before, _before_window, _b) = typed_into(&mut room);
            let (mut last, last_window, held) = typed_into(&mut room);
            assert!(has_keyboard(&last.seen));
            room.state.hide_window(&away_window);
            room.state.settle_keyboard_focus();
            assert!(room.state.layout.is_focused(&last_window));
            for proxy in &held {
                if let Some(toplevel) = proxy.downcast_ref::<wayland_protocols::xdg::shell::client::xdg_toplevel::XdgToplevel>() {
                    toplevel.destroy();
                }
            }
            turn(&mut room, &mut last);
            room.state.settle_keyboard_focus();
            for client in [&mut away, &mut old, &mut before] {
                turn(&mut room, client);
            }
            assert!(has_keyboard(&before.seen), "not to the window used last before it: put away {}, older {}", has_keyboard(&away.seen), has_keyboard(&old.seen));
        }
    }

    #[test]
    fn as_a_window_is_put_away_the_keyboard_goes_to_the_one_used_before_it() {
        let mut room = room();
        let (mut old, _old_window, _o) = typed_into(&mut room);
        let (mut before, _before_window, _b) = typed_into(&mut room);
        let (_last, last_window, _l) = typed_into(&mut room);
        room.state.hide_window(&last_window);
        room.state.settle_keyboard_focus();
        for client in [&mut old, &mut before] {
            turn(&mut room, client);
        }
        assert!(has_keyboard(&before.seen) && !has_keyboard(&old.seen), "to the oldest: {}", has_keyboard(&old.seen));
    }

    /// Spatiand's own applications open at a size of their own (SpatiPal at 1500x1000) and take the size
    /// of any configure after their first for a size the room asks. Told that it is the active window,
    /// or that it is no more, such a one is told the size it is: the room's first offer came with
    /// that, and the window made itself 1280x800 the first time the keyboard went elsewhere.
    #[test]
    fn a_window_of_a_size_of_its_own_is_told_that_size_as_the_keyboard_comes_and_goes() {
        for drawn_first in [true, false] {
            let mut room = room();
            let mut one = Client::new(&mut room);
            let _keys = keyboard(&one);
            let (surface, _xdg, _toplevel) = one.toplevel(6);
            turn(&mut room, &mut one);
            let one_window = super::away_tests::newest(&room);
            surface.commit();
            turn(&mut room, &mut one);
            assert_eq!(one.seen.sizes, [super::DEFAULT_WINDOW_SIZE], "the room's first offer");
            if drawn_first {
                one.draw_sized(&surface, 1500, 1000);
                turn(&mut room, &mut one);
            }
            room.state.settle_keyboard_focus();
            turn(&mut room, &mut one);
            // Another window opens and has the keyboard; then each is pressed in turn.
            let (mut two, two_window, _t) = typed_into(&mut room);
            turn(&mut room, &mut one);
            if !drawn_first {
                // Its first picture comes only now, after the keyboard has gone elsewhere.
                one.draw_sized(&surface, 1500, 1000);
                turn(&mut room, &mut one);
            }
            for window in [&one_window, &two_window, &one_window, &two_window] {
                room.state.focus_window(window);
                for _ in 0..2 {
                    room.state.settle_keyboard_focus();
                    turn(&mut room, &mut one);
                    turn(&mut room, &mut two);
                }
            }
            assert!(!one.seen.active && two.seen.active, "the second was pressed last");
            assert!(one.seen.sizes.len() > 1, "told of the keyboard's going: {:?}", one.seen.sizes);
            assert!(
                one.seen.sizes[1..].iter().all(|size| *size == (1500, 1000)),
                "asked a size it is not (drawn before the keyboard went: {drawn_first}): {:?}",
                one.seen.sizes
            );
        }
    }

    #[test]
    fn the_window_given_the_keyboard_is_told_it_is_the_active_one_and_the_other_that_it_is_not() {
        let mut room = room();
        let (mut one, one_window, _o) = typed_into(&mut room);
        let (mut two, two_window, _t) = typed_into(&mut room);
        turn(&mut room, &mut one);
        assert_eq!((one.seen.active, two.seen.active), (false, true), "the newest");
        for (window, expected) in [(&one_window, (true, false)), (&two_window, (false, true)), (&one_window, (true, false))] {
            // As a press on it, and the frames after.
            room.state.focus_window(window);
            for _ in 0..2 {
                room.state.settle_keyboard_focus();
                turn(&mut room, &mut one);
                turn(&mut room, &mut two);
            }
            assert_eq!((has_keyboard(&one.seen), has_keyboard(&two.seen)), expected);
            assert_eq!((one.seen.active, two.seen.active), expected);
        }
    }

    #[test]
    fn a_window_going_into_a_place_leaves_the_keyboard_with_the_window_typed_into() {
        // A PDF opened in SpatiLoupe, and the buddy typing in another window by the time
        // SpatiMesh's page comes into its place; and a holder put away meanwhile.
        for put_away in [false, true] {
            let mut room = room();
            let mut holder = Client::new(&mut room);
            let _keys = keyboard(&holder);
            let (surface, _xdg, _toplevel, window) = shown_window(&mut room, &mut holder, 6);
            let (_embed, token) = super::away_tests::place(&mut room, &mut holder, &surface);
            let (mut typing, _window, _held) = typed_into(&mut room);
            if put_away {
                room.state.hide_window(&window);
            }
            room.state.settle_keyboard_focus();
            turn(&mut room, &mut typing);
            assert!(has_keyboard(&typing.seen));
            let mut guest = Client::new(&mut room);
            let _inside = super::away_tests::guest_in(&mut room, &mut guest, &token);
            for _ in 0..2 {
                room.state.settle_keyboard_focus();
                turn(&mut room, &mut typing);
                turn(&mut room, &mut holder);
            }
            assert!(has_keyboard(&typing.seen), "taken from the window typed into (holder put away: {put_away}); the holder has it: {}", has_keyboard(&holder.seen));
        }
    }

    /// A window 400 by 300, taken hold of by its right edge, and the ray at so far from there.
    fn pulled_by_its_right_edge(room: &mut Room) -> (Client, wl_surface::WlSurface, smithay::desktop::Window, crate::pointer::PointerState, impl Fn(f64) -> spatiand_render::ray::Ray, Box<dyn std::any::Any>) {
        use crate::pointer::{Drag, Edge, PointerState};
        let mut client = Client::new(room);
        let (surface, xdg, toplevel, window) = shown_window(room, &mut client, 6);
        client.draw_sized(&surface, 400, 300);
        turn(room, &mut client);
        crate::window::apply_resize_anchors(&mut room.state);
        let start = room.state.layout.get(&window).unwrap();
        let edge_at = start.yaw - start.width * 0.5 / start.radius;
        let ray = move |by: f64| {
            let yaw = edge_at - by;
            spatiand_render::ray::Ray { origin: glam::DVec3::ZERO, direction: glam::DVec3::new(yaw.cos(), yaw.sin(), 0.0) }
        };
        let start_quad = crate::pointer::quad_of((400, 300), &start);
        let hit = spatiand_render::ray::intersect_plane(&ray(0.0), &start_quad).unwrap();
        let mut pointers = PointerState::default();
        pointers.drag = Some(Drag::Resize { window: window.clone(), edge: Edge::Right, start_quad, start_u: hit.u, start_v: hit.v, start_placement: start, start_pixels: (400, 300) });
        (client, surface, window, pointers, ray, Box::new((xdg, toplevel)))
    }

    /// What a frame of the room's loop does with a pull: the size asked, the window's answer (the
    /// one asked, or its own), and where it is then. What was asked.
    fn pull(room: &mut Room, client: &mut Client, surface: &wl_surface::WlSurface, pointers: &mut crate::pointer::PointerState, to: Option<spatiand_render::ray::Ray>, own: Option<(i32, i32)>) -> (i32, i32) {
        let mut asked = own.unwrap_or_default();
        if let (Some(ray), Some(drag)) = (to, pointers.drag.clone()) {
            let out = drag.resized(&ray).unwrap();
            asked = (out.pixels.0 as i32, out.pixels.1 as i32);
            let crate::pointer::Drag::Resize { window, .. } = &drag else { unreachable!() };
            room.state.request_size(window, asked.into());
        }
        turn(room, client);
        let drawn = own.unwrap_or(asked);
        client.draw_sized(surface, drawn.0, drawn.1);
        turn(room, client);
        crate::window::apply_resize_anchors(&mut room.state);
        pointers.hold_edge(&mut room.state);
        asked
    }

    #[test]
    fn a_window_of_a_fixed_size_pulled_by_its_edge_stays_where_it_is() {
        let mut room = room();
        let (mut client, surface, window, mut pointers, ray, _held) = pulled_by_its_right_edge(&mut room);
        let start = room.state.layout.get(&window).unwrap();
        for step in 0..10 {
            pull(&mut room, &mut client, &surface, &mut pointers, Some(ray(step as f64 * 0.01)), Some((400, 300)));
        }
        let now = room.state.layout.get(&window).unwrap();
        assert!((now.width - start.width).abs() < 1e-9);
        assert!((now.yaw - start.yaw).abs() < 1e-6, "slid by {:.1} degrees, its size as it was", (now.yaw - start.yaw).to_degrees());
    }

    #[test]
    fn a_window_pulled_wider_keeps_its_other_edge_also_as_its_last_answer_comes_late() {
        let mut room = room();
        let (mut client, surface, window, mut pointers, ray, _held) = pulled_by_its_right_edge(&mut room);
        let left = |room: &Room| {
            let p = room.state.layout.get(&window).unwrap();
            p.yaw + p.width * 0.5 / p.radius
        };
        let (was, width) = (left(&room), room.state.layout.get(&window).unwrap().width);
        let mut asked = (0, 0);
        for step in 0..10 {
            // It draws each size asked a frame after the next is.
            let drawn = if step == 0 { (400, 300) } else { asked };
            asked = pull(&mut room, &mut client, &surface, &mut pointers, Some(ray(step as f64 * 0.01)), Some(drawn));
            assert!((left(&room) - was).abs() < 1e-6, "step {step}: its left edge moved by {:.2} degrees", (left(&room) - was).to_degrees());
        }
        // Let go of, and then it answers the last.
        pointers.drag = None;
        pull(&mut room, &mut client, &surface, &mut pointers, None, Some(asked));
        assert!((left(&room) - was).abs() < 1e-6 && room.state.layout.get(&window).unwrap().width > width + 0.1);
        // Brought elsewhere, it stays there, whatever size it draws at next.
        let elsewhere = crate::window::Placement { yaw: 1.0, ..room.state.layout.get(&window).unwrap() };
        room.state.layout.set(&window, elsewhere);
        pull(&mut room, &mut client, &surface, &mut pointers, None, Some((500, 300)));
        assert_eq!(room.state.layout.get(&window).unwrap().yaw, 1.0);
    }

    /// What an application copies in these tests.
    const COPIED: &str = "a path worth keeping";

    impl wayland_client::Dispatch<wl_data_source::WlDataSource, ()> for Seen {
        fn event(seen: &mut Self, _: &wl_data_source::WlDataSource, event: wl_data_source::Event, _: &(), _: &wayland_client::Connection, _: &wayland_client::QueueHandle<Self>) {
            if let wl_data_source::Event::Send { fd, mime_type } = event {
                if let Some(slow) = &mut seen.slow {
                    return slow.push((mime_type, fd.into()));
                }
                let what = if mime_type == PASSWORD_HINT { "secret" } else { COPIED };
                let _ = std::io::Write::write_all(&mut std::fs::File::from(fd), what.as_bytes());
                seen.given.push(mime_type);
            }
        }
    }

    impl wayland_client::Dispatch<wl_data_device::WlDataDevice, ()> for Seen {
        fn event(seen: &mut Self, _: &wl_data_device::WlDataDevice, event: wl_data_device::Event, _: &(), _: &wayland_client::Connection, _: &wayland_client::QueueHandle<Self>) {
            if let wl_data_device::Event::Selection { id } = event {
                seen.pasteable = id;
            }
        }

        wayland_client::event_created_child!(Seen, wl_data_device::WlDataDevice, [
            wl_data_device::EVT_DATA_OFFER_OPCODE => (wl_data_offer::WlDataOffer, ()),
        ]);
    }

    wayland_client::delegate_noop!(Seen: ignore wl_data_device_manager::WlDataDeviceManager);
    wayland_client::delegate_noop!(Seen: ignore wl_data_offer::WlDataOffer);

    fn data_device(client: &Client) -> wl_data_device::WlDataDevice {
        let manager: wl_data_device_manager::WlDataDeviceManager = client.bind("wl_data_device_manager", 3);
        manager.get_data_device(&client.bind("wl_seat", 5), &client.queue.handle(), ())
    }

    impl wayland_client::Dispatch<wl_callback::WlCallback, ()> for Seen {
        fn event(seen: &mut Self, _: &wl_callback::WlCallback, event: wl_callback::Event, _: &(), _: &wayland_client::Connection, _: &wayland_client::QueueHandle<Self>) {
            if let wl_callback::Event::Done { .. } = event {
                seen.frames += 1;
            }
        }
    }

    /// The picture an application gives with what it drags is drawn by the room and no window's:
    /// it was never told that it was shown, and one that moves stood at its first frame.
    #[test]
    fn the_picture_of_a_drag_is_told_that_it_was_shown() {
        let mut room = room();
        let mut client = Client::new(&mut room);
        let (surface, _xdg, _toplevel, window) = shown_window(&mut room, &mut client, 6);
        let qh = client.queue.handle();
        let _pointer = client.bind::<wl_seat::WlSeat>("wl_seat", 5).get_pointer(&qh, ());
        let device = data_device(&client);
        turn(&mut room, &mut client);
        // Pressed on its window, which takes it for the beginning of a drag.
        let on = smithay::wayland::seat::WaylandFocus::wl_surface(&window).map(|s| (s.into_owned(), (0.0, 0.0).into()));
        let serial = smithay::utils::SERIAL_COUNTER.next_serial();
        let pointer = room.state.seat.get_pointer().expect("a pointer");
        let to = smithay::input::pointer::MotionEvent { location: (1.0, 1.0).into(), serial, time: 1 };
        pointer.motion(&mut room.state, on, &to);
        let press = |serial, state| smithay::input::pointer::ButtonEvent { serial, time: 2, button: 0x110, state };
        pointer.button(&mut room.state, &press(serial, smithay::backend::input::ButtonState::Pressed));
        turn(&mut room, &mut client);
        let picture = client.bind::<wl_compositor::WlCompositor>("wl_compositor", 4).create_surface(&qh, ());
        device.start_drag(None, &surface, Some(&picture), serial.into());
        turn(&mut room, &mut client);
        assert!(room.state.drag_icon.is_some(), "the drag and its picture");

        let output = room.state.space.outputs().next().cloned().expect("the room's screen");
        for shown in 1..=3 {
            picture.frame(&qh, ());
            client.draw(&picture);
            turn(&mut room, &mut client);
            assert_eq!(client.seen.frames, shown - 1, "not before it was shown");
            room.state.send_frames(&output, std::time::Duration::from_millis(shown as u64 * 16));
            turn(&mut room, &mut client);
            assert_eq!(client.seen.frames, shown, "shown: the next may be drawn");
        }
        // Its surface gone before the drag is: nothing to tell, and the room goes on.
        picture.destroy();
        turn(&mut room, &mut client);
        room.state.send_frames(&output, std::time::Duration::from_secs(1));
        let serial = smithay::utils::SERIAL_COUNTER.next_serial();
        pointer.button(&mut room.state, &press(serial, smithay::backend::input::ButtonState::Released));
        turn(&mut room, &mut client);
        assert!(room.state.drag_icon.is_none());
    }

    /// The window in use copies text, and the room's loop has its turns.
    fn copies(room: &mut Room, client: &mut Client, forms: &[&str]) -> Box<dyn std::any::Any> {
        let manager: wl_data_device_manager::WlDataDeviceManager = client.bind("wl_data_device_manager", 3);
        let device = data_device(client);
        let source = manager.create_data_source(&client.queue.handle(), ());
        for form in forms {
            source.offer(form.to_string());
        }
        device.set_selection(Some(&source), 1);
        turn(room, client);
        for _ in 0..20 {
            frame(room);
            turn(room, client);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        Box::new((device, source))
    }

    /// What a frame of the room's loop does about the clipboard, joined as a host's is to one that
    /// hears all that is said to the hosts ([`HEARD`]) and says what it is told to ([`TO_SAY`]).
    fn frame(room: &mut Room) {
        room.state.settle_keyboard_focus();
        let mut remotes = crate::remote::Remotes::default();
        remotes.local_clipboard = Some(crate::remote::LocalClipboard {
            name: "a host",
            take: || TO_SAY.take(),
            say: |what| HEARD.with_borrow_mut(|heard| heard.push(what)),
        });
        crate::clipboard::exchange(&mut remotes, &mut room.state);
    }

    use spatiand_stream::clipboard::PASSWORD_HINT;
    use spatiand_stream::control::Clipboard as Wire;

    thread_local! {
        static HEARD: std::cell::RefCell<Vec<Wire>> = const { std::cell::RefCell::new(Vec::new()) };
        static TO_SAY: std::cell::RefCell<Vec<Wire>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// What the client is given when it pastes; `None` with nothing to paste.
    fn pastes(room: &mut Room, client: &mut Client, form: &str) -> Option<String> {
        let offer = client.seen.pasteable.clone()?;
        let (read, write) = std::io::pipe().unwrap();
        offer.receive(form.into(), std::os::fd::AsFd::as_fd(&write));
        turn(room, client);
        drop(write);
        let mut text = String::new();
        std::io::Read::read_to_string(&mut { read }, &mut text).unwrap();
        Some(text)
    }

    #[test]
    fn what_was_copied_is_pasted_after_its_application_has_gone() {
        let mut room = room();
        let (mut other, _window, _other_held) = typed_into(&mut room);
        let _device = data_device(&other);
        turn(&mut room, &mut other);
        let (mut client, _window, _held) = typed_into(&mut room);
        let _copied = copies(&mut room, &mut client, &["text/plain;charset=utf-8", "text/html"]);
        drop((client, _held, _copied));
        for _ in 0..3 {
            let _ = room.display.dispatch_clients(&mut room.state);
            frame(&mut room);
            turn(&mut room, &mut other);
        }
        assert!(has_keyboard(&other.seen));
        assert_eq!(pastes(&mut room, &mut other, "text/plain;charset=utf-8").as_deref(), Some(COPIED));
        assert_eq!(pastes(&mut room, &mut other, "UTF8_STRING").as_deref(), Some(COPIED), "under every name text has");
    }

    #[test]
    fn a_password_copied_is_announced_without_its_text_and_a_host_that_pastes_is_given_it() {
        const TEXT: &str = "text/plain;charset=utf-8";
        let mut room = room();
        let (mut client, _window, _held) = typed_into(&mut room);
        let _copied = copies(&mut room, &mut client, &[TEXT, PASSWORD_HINT]);
        let offer = Wire::Offer { mime_types: vec![TEXT.into(), PASSWORD_HINT.into()], text: None, bytes: 0 };
        assert_eq!(HEARD.take(), vec![offer.clone()]);
        assert_eq!(client.seen.given, Vec::<String>::new(), "the room read it for the announcement");
        // Something pastes there; and its clipboard's history looks at the hint, to leave it out.
        for (form, bytes) in [(PASSWORD_HINT, "secret"), (TEXT, COPIED)] {
            TO_SAY.set(vec![Wire::Want { mime_type: form.into(), pieces: None }]);
            for _ in 0..20 {
                frame(&mut room);
                turn(&mut room, &mut client);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert_eq!(HEARD.take(), vec![Wire::Data { mime_type: form.into(), bytes: bytes.into() }]);
        }
        // Another password is announced as well, though it is announced alike.
        let _copied = copies(&mut room, &mut client, &[TEXT, PASSWORD_HINT]);
        assert_eq!(HEARD.take(), vec![offer.clone()]);
        // And one a host announces in the same words is a copy of its own, not that one come back.
        TO_SAY.set(vec![offer]);
        frame(&mut room);
        assert!(room.state.clipboard.describe().starts_with("host a host"), "{}", room.state.clipboard.describe());
        // Text that nobody marked goes with its announcement, as it did.
        let _copied = copies(&mut room, &mut client, &[TEXT]);
        assert_eq!(HEARD.take(), vec![Wire::Offer { mime_types: vec![TEXT.into()], text: Some(COPIED.into()), bytes: COPIED.len() as u32 }]);
    }

    /// **What a program is slow to hand over goes on as it comes, and one that hands nothing more over is not waited for**: a
    /// host gives up a paste of which it hears nothing for five seconds, and heard of it when all of it was there. And a program
    /// that never closes its pipe had a thread here for good.
    #[test]
    fn what_a_slow_program_copied_is_pasted_on_a_host_as_it_comes() {
        use std::io::Write;
        use std::time::{Duration, Instant};
        const TEXT: &str = "text/plain;charset=utf-8";
        let mut room = room();
        let (mut client, _window, _held) = typed_into(&mut room);
        client.seen.slow = Some(Vec::new());
        let copied = Instant::now();
        let _copied = copies(&mut room, &mut client, &[TEXT, "image/png"]);
        TO_SAY.set(vec![Wire::Want { mime_type: "image/png".into(), pieces: Some(7) }]);
        let mut until = |client: &mut Client, most: Duration, what: &str, is: &dyn Fn(&Seen, &[Wire]) -> bool| {
            let since = Instant::now();
            loop {
                frame(&mut room);
                turn(&mut room, client);
                if HEARD.with_borrow(|heard| is(&client.seen, heard)) {
                    return;
                }
                assert!(since.elapsed() < most, "{what}: {:?}", HEARD.take());
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let soon = Duration::from_secs(2);
        until(&mut client, soon, "it is asked for both", &|seen, _| seen.slow.as_ref().unwrap().len() == 2);
        let mut asked = client.seen.slow.replace(Vec::new()).unwrap();
        assert_eq!((asked[0].0.as_str(), asked[1].0.as_str()), (TEXT, "image/png"));
        // The text it never hands over, and the picture a part at a time: for longer than nothing is waited for.
        for part in [b"\x89PNG", b"more", b"most"] {
            let wanted = Wire::Piece { pieces: 7, bytes: part.to_vec(), more: true };
            asked[1].1.write_all(part).expect("it is still read");
            until(&mut client, soon, "a part goes on at once", &|_, heard| heard.contains(&wanted));
            let pause = Instant::now();
            until(&mut client, soon * 2, "a while", &|_, _| pause.elapsed() > Duration::from_millis(2800));
        }
        assert!(copied.elapsed() > Duration::from_secs(8));
        // (The hosts are told of the copy all the same, without the text.)
        let offer = Wire::Offer { mime_types: vec![TEXT.into(), "image/png".into()], text: None, bytes: 0 };
        assert!(HEARD.with_borrow(|heard| heard.contains(&offer)), "{:?}", HEARD.take());
        // And then nothing more comes of it.
        let end = Wire::Piece { pieces: 7, bytes: Vec::new(), more: false };
        until(&mut client, Duration::from_secs(6), "it is over", &|_, heard| heard.last() == Some(&end));
        for (form, pipe) in &mut asked {
            assert_eq!(pipe.write(b"late").map_err(|e| e.kind()), Err(std::io::ErrorKind::BrokenPipe), "{form} is still waited for");
        }
    }

    /// **A picture copied on a host after one copied here is the one that is pasted here**: both are told of as `image/png`, and the
    /// second was taken for the first come back.
    #[test]
    fn a_picture_copied_on_a_host_is_not_taken_for_the_one_copied_here() {
        let mut room = room();
        let (mut client, _window, _held) = typed_into(&mut room);
        let _copied = copies(&mut room, &mut client, &["image/png"]);
        let picture = Wire::Offer { mime_types: vec!["image/png".into()], text: None, bytes: 0 };
        assert_eq!(HEARD.take(), vec![picture.clone()]);
        TO_SAY.set(vec![picture]);
        frame(&mut room);
        assert!(room.state.clipboard.describe().starts_with("host a host"), "{}", room.state.clipboard.describe());
    }

    #[test]
    fn a_password_copied_goes_with_its_application() {
        let mut room = room();
        let (mut other, _window, _other_held) = typed_into(&mut room);
        let _device = data_device(&other);
        turn(&mut room, &mut other);
        let (mut client, _window, _held) = typed_into(&mut room);
        let _copied = copies(&mut room, &mut client, &["text/plain;charset=utf-8", "x-kde-passwordManagerHint"]);
        drop((client, _held, _copied));
        for _ in 0..3 {
            let _ = room.display.dispatch_clients(&mut room.state);
            frame(&mut room);
            turn(&mut room, &mut other);
        }
        assert_eq!(pastes(&mut room, &mut other, "text/plain;charset=utf-8"), None);
    }
}
