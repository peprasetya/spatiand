//! A Wayland compositor with no screen.
//!
//! It is a compositor for the same reason a display server is one: it is the thing
//! applications draw into, and being it is what makes everything else honest. Frames arrive
//! when the application commits them, already on the GPU; input is delivered to one window
//! rather than typed at whatever happens to be focused; and a window's size is negotiated
//! rather than cropped out of a screenshot. None of that is available to something capturing a
//! desktop from outside.
//!
//! There is no output to speak of, no rendering to a display, and no window management.
//! Applications are laid out by the headset at the other end; here they each just have a size.
//!
//! What it deliberately does not have: a shell, a cursor theme, a background, a screen
//! locker, or any notion of a desktop. A host that grew those would be a desktop being
//! streamed, which is the thing this exists not to be.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;

use smithay::backend::allocator::Format;
use smithay::backend::egl::EGLDevice;
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::backend::renderer::ImportDma;
use smithay::desktop::{PopupManager, Space, Window};
use smithay::input::{Seat, SeatHandler, SeatState};
use smithay::output::{Mode as OutputMode, Output, PhysicalProperties, Subpixel};
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State;
use smithay::reexports::wayland_server::backend::{ClientData, ClientId, DisconnectReason};
use smithay::reexports::wayland_server::protocol::wl_buffer::WlBuffer;
use smithay::reexports::wayland_server::protocol::wl_seat::WlSeat;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::{Client, Display, DisplayHandle, Resource};
use smithay::utils::{Point, Serial, Transform};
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
use smithay::wayland::socket::ListeningSocketSource;
use smithay::{
    delegate_compositor, delegate_data_device, delegate_dmabuf, delegate_output, delegate_seat,
    delegate_shm, delegate_xdg_decoration, delegate_xdg_shell,
};

use spatiand_stream::WindowId;

use crate::whose;

/// The size a window is offered before anybody has said how big it looks in the room.
///
/// A number has to be chosen, because an application asked for no size at all picks its own
/// and some pick something enormous. The session replaces it with the size the window really
/// occupies as soon as it has placed it.
pub(crate) const DEFAULT_WINDOW_SIZE: (i32, i32) = (1280, 800);

#[derive(Default)]
pub struct ClientState {
    pub compositor_state: CompositorClientState,
    /// Which catalogue entry the process that connected belongs to, or `unknown`.
    app: String,
    /// Its connection, for when it is full; and whether the loop is to be woken once there is room in it.
    connection: Option<std::os::fd::OwnedFd>,
    awaited: Arc<std::sync::atomic::AtomicBool>,
}

impl ClientData for ClientState {
    fn initialized(&self, _id: ClientId) {}
    fn disconnected(&self, _id: ClientId, _reason: DisconnectReason) {}
}

/// One window, as the host tracks it.
pub struct Tracked {
    pub id: WindowId,
    /// Which catalogue entry launched the client this window belongs to.
    pub app: String,
    pub window: Window,
    /// How many times the window has committed a new buffer, and when it last did.
    pub commits: u64,
    pub last_commit: Option<std::time::Instant>,
    /// It may have asked to be told when to draw again, and has not been: what the loop wakes for when that is due
    /// (`pace`). An application asks with a commit, so each commit is taken for that.
    pub asks: bool,
    /// What the session was last told of what hangs beside it (`beside`).
    pub told: Option<crate::beside::Picture>,
}

/// An application that was asked for, and is started when its sink has had the time to be there and its default browser
/// is found: the main loop goes on meanwhile. See `start_app` in `main.rs`.
pub struct PutOff {
    pub app: String,
    pub until: std::time::Instant,
    /// The browser being looked for, for its links (`links::Links::look`).
    pub looked: Option<crate::links::Looked>,
    /// Who asked at the host's own socket, and is told what has come of it.
    pub client: Option<u64>,
    /// It was asked to be ended first.
    pub ended: bool,
}

impl PutOff {
    /// When it can be started, for all that is known.
    pub fn due(&self) -> std::time::Instant {
        self.looked.as_ref().and_then(crate::links::Looked::waits_until).map_or(self.until, |until| until.max(self.until))
    }
}

pub struct Host {
    pub display_handle: DisplayHandle,
    pub running: bool,
    pub socket_name: String,

    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    /// Kept only so the global stays alive; see the `XdgDecorationHandler` below.
    pub _decorations: smithay::wayland::shell::xdg::decoration::XdgDecorationState,
    pub shm_state: ShmState,
    pub dmabuf_state: DmabufState,
    pub dmabuf_global: Option<DmabufGlobal>,
    /// Held because the globals live as long as it does, not because anything reads it.
    #[allow(dead_code)]
    pub output_manager_state: OutputManagerState,
    pub seat_state: SeatState<Self>,
    pub data_device_state: DataDeviceState,
    /// Where network input will be delivered from, once there is any.
    #[allow(dead_code)]
    pub seat: Seat<Self>,
    pub output: Output,

    pub space: Space<Window>,
    pub popups: PopupManager,
    /// X11's menus, dropdowns and tooltips, oldest first. See `crate::menus`.
    pub x11_menus: Vec<crate::menus::Menu>,
    /// The window the session's pointer was last in, which is whose a new menu most likely is.
    pub pointer_window: Option<WindowId>,
    /// Windows in the order they were mapped, by the id the wire uses.
    pub windows: Vec<Tracked>,
    next_window_id: u32,
    /// The window the session has its keyboard on: the one being used, which the bandwidth is
    /// weighted towards. See `crate::budget`.
    pub session_focus: Option<spatiand_stream::WindowId>,
    /// Which catalogue entry each process that this host started is.
    ///
    /// The host knows what it launched, and a window has to be attributed to an application
    /// the moment it is mapped — the session needs to know which launcher bubble it came from,
    /// and which controller layout to use, before the first frame.
    pub started: whose::Started,
    /// The key each launch was given, for what has left the process it was started as. See `whose`.
    pub keys: whose::Keys,
    /// Those whose application is not known yet, and what waits for that. See [`Host::when_known`].
    asked_about: Vec<AskedAbout>,
    /// Applications started and not yet seen: the process each was started as and when, by
    /// catalogue id, until its first window opens or the process ends. What makes a second
    /// request for one of them, in that gap, not a second copy; see `start_app` in `main.rs`.
    pub starting: HashMap<String, (i32, std::time::Instant)>,
    /// Applications to be started in a moment.
    pub put_off: Vec<PutOff>,
    /// Each launched application's own sink, when there is a network to send sound to.
    pub sounds: Option<crate::audio::Sounds>,
    /// A read-only descriptor onto the head-pose ring, handed to each application that takes
    /// the view. The ring itself lives on the network thread, which writes it. See `pose`.
    pub pose_fd: Option<std::os::fd::OwnedFd>,
    /// What each application that takes the view, or a surface of one, has said it is: its eye
    /// layout and layer. See `appcontrol`.
    pub presentation: HashMap<crate::appcontrol::Who, (spatiand_stream::Eyes, spatiand_stream::Layer)>,
    /// Those whose presentation changed since the main loop last looked, so it can
    /// re-announce their streams and tell the session.
    pub presentation_changed: Vec<crate::appcontrol::Who>,
    /// Pose channels asked for over `spatiand_xr_v1`, to be told the session's render size. See `xr`.
    pub xr_channels: Vec<crate::xr::Channel>,
    /// The viewport each surface's latest picture was drawn for (`set_frame_pose`), so the stream
    /// can say which head it was drawn for.
    pub frame_viewports: HashMap<WlSurface, u32>,
    /// Those that draw the pointer over their windows themselves.
    /// Kept apart from `presentation` because changing it must not restart a stream.
    pub cursor_drawn: std::collections::HashSet<crate::appcontrol::Who>,
    /// Those whose `cursor_drawn` changed since the main loop last looked.
    pub cursor_changed: Vec<crate::appcontrol::Who>,
    /// Our end of each view-taking application's control socket, for saying things to it, and
    /// the render size it was last told. See `appcontrol`.
    pub app_controls: HashMap<String, (std::os::fd::OwnedFd, Option<(u32, u32)>)>,
    /// Whether the session has glasses on, as it last said. True until told otherwise: every
    /// session that has a head is the one this host was written for.
    pub glasses: bool,
    /// The most the session says it can take, in kbit/s, when it has said. The host's own
    /// ceiling still applies: this can only lower it.
    pub session_max_kbit: Option<u32>,
    /// What each view-taking application has been told about the glasses, so each is told once
    /// and again only when it changes.
    pub told_glasses: HashMap<String, bool>,
    /// The X11 window manager, once XWayland is ready. See `xwayland`.
    pub xwm: Option<smithay::xwayland::X11Wm>,
    pub xwayland_shell_state: smithay::wayland::xwayland_shell::XWaylandShellState,
    /// The X server's display number, for `DISPLAY`.
    pub x11_display: Option<u32>,
    /// And itself, for as long as it is wanted.
    pub x_server: Option<crate::xwayland::Running>,
    /// When one was last tried, or last ended ([`crate::xwayland::for_an_application`]). None in a host that starts none.
    pub x_server_tried: Option<std::time::Instant>,
    /// Pointer buttons a session has pressed and not released, so they can be let go of if
    /// it leaves while one is down. See `input::release_everything`.
    pub held_buttons: Vec<u32>,
    /// The X server as it was last typed into, and the keys that are down in it.
    pub x11_typed: Option<crate::x_server::Typed>,
    /// Where the session last put the pointer, and what it was over there, so a movement can
    /// also be told as a relative one -- which is all a locked pointer is told. See
    /// `PointerConstraintsHandler` below. No place of a session's that has gone: where the next one's
    /// pointer comes in is no movement from there.
    pub pointer_last: Option<(WlSurface, Point<f64, smithay::utils::Logical>, Option<Point<f64, smithay::utils::Logical>>)>,
    /// Held because the globals live as long as they do.
    pub _relative_pointer: smithay::wayland::relative_pointer::RelativePointerManagerState,
    pub _pointer_constraints: smithay::wayland::pointer_constraints::PointerConstraintsState,
    /// The session's event times, mapped onto this machine's. See `spatiand_stream::EventClock`.
    pub event_clock: spatiand_stream::EventClock,
    /// Copy and paste, both ways across the link. See `clipboard`.
    pub clipboard: crate::clipboard::Clipboard,
    /// Where to post to the session, once there is a network. The clipboard needs it from
    /// inside a protocol handler, where nothing else is reachable.
    pub out: Option<tokio::sync::mpsc::UnboundedSender<crate::net::ToSession>>,
    /// Links the applications here open, sent to the device where it opens them (`links`): `None`
    /// where the opener is not beside this program, or nothing is shown from here.
    pub links: Option<crate::links::Links>,
    /// Whether the session attached now said it opens links (`ClientMessage::Links`). False until
    /// it says so, and again when it goes or another comes.
    pub session_opens_links: bool,
    /// Whether it said it shows what hangs past a window's edge (`ClientMessage::Reads`): `beside`.
    pub session_shows_beside: bool,
    /// And that it has a pointer of its own, where an application shows none but the arrow: `pointer`.
    pub session_has_a_pointer: bool,
    pub pointer: crate::pointer::Pointer,
    /// The event loop, which serving an X11 selection needs in order to wait on a pipe.
    pub loop_handle: smithay::reexports::calloop::LoopHandle<'static, Host>,
    /// Windows that have appeared or gone since the last time anyone looked.
    pub arrived: Vec<WindowId>,
    pub departed: Vec<WindowId>,
    /// The windows the session says are away in the room (`crate::away`).
    pub away: std::collections::BTreeSet<WindowId>,
}

/// Whether xkbcommon would find any layouts: the folders it looks in, by its own rules.
fn keyboard_layouts_here() -> bool {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| home.as_ref().map(|h| h.join(".config")));
    let mut places = vec![
        std::path::PathBuf::from("/usr/share/X11/xkb"),
        "/usr/share/xkeyboard-config-2".into(),
        "/etc/xkb".into(),
    ];
    places.extend(std::env::var_os("XKB_CONFIG_ROOT").map(std::path::PathBuf::from));
    places.extend(std::env::var_os("XKB_CONFIG_EXTRA_PATH").map(std::path::PathBuf::from));
    places.extend(config.map(|c| c.join("xkb")));
    places.extend(home.map(|h| h.join(".xkb")));
    places.iter().any(|place| place.is_dir())
}

impl Host {
    pub fn new(
        display: &mut Display<Self>,
        loop_handle: &smithay::reexports::calloop::LoopHandle<'static, Host>,
    ) -> Host {
        let dh = display.handle();

        let compositor_state = CompositorState::new::<Self>(&dh);
        let xdg_shell_state = XdgShellState::new::<Self>(&dh);
        let xdg_decoration_state =
            smithay::wayland::shell::xdg::decoration::XdgDecorationState::new::<Self>(&dh);
        let shm_state = ShmState::new::<Self>(&dh, Vec::new());
        // The global waits for a renderer: until there is one, there are no formats that can
        // honestly be advertised. See [`advertise_dmabuf`].
        let dmabuf_state = DmabufState::new();
        let output_manager_state = OutputManagerState::new_with_xdg_output::<Self>(&dh);
        let mut seat_state = SeatState::new();
        let data_device_state = DataDeviceState::new::<Self>(&dh);
        // How XWayland says which surface is which X11 window.
        let xwayland_shell_state =
            smithay::wayland::xwayland_shell::XWaylandShellState::new::<Self>(&dh);
        // Relative motion and pointer locks: what XWayland needs to let an X11 client warp the
        // pointer. See `PointerConstraintsHandler` below.
        let relative_pointer =
            smithay::wayland::relative_pointer::RelativePointerManagerState::new::<Self>(&dh);
        let pointer_constraints =
            smithay::wayland::pointer_constraints::PointerConstraintsState::new::<Self>(&dh);

        // One seat, fed entirely from the network. Nothing local ever types here.
        let mut seat = seat_state.new_wl_seat(&dh, "spatiand-host");
        // A machine with no desktop may have no keyboard layouts at all (xkeyboard-config), and
        // xkbcommon asked for one then takes the program down with it, where the machine is
        // still a host that keeps settings in step. No keyboard there; everything that types
        // asks the seat for one first.
        if keyboard_layouts_here() {
            if let Err(e) = seat.add_keyboard(Default::default(), 200, 25) {
                log::warn!("no keyboard ({e}); nothing can be typed into applications here");
            }
        } else {
            log::warn!(
                "no keyboard layouts on this machine (xkeyboard-config's, in /usr/share/X11/xkb); \
                 nothing can be typed into applications here"
            );
        }
        seat.add_pointer();
        // Text handed to a program as text, for a character a session's keyboard has no key
        // for (`typed_text`).
        smithay::wayland::text_input::TextInputManagerState::new::<Self>(&dh);
        smithay::wayland::text_input::TextInputSeat::text_input(&seat).set_own_method(true);

        // Clients need an output to be told about; frame callbacks reference one. Its refresh
        // is a placeholder until a session says what its display does, because pacing
        // applications to the buddy's own vblank is the point of having it at all.
        let output = Output::new(
            "spatiand-host".into(),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: "Spatiand".into(),
                model: "Remote".into(),
            },
        );
        let mode = OutputMode {
            size: DEFAULT_WINDOW_SIZE.into(),
            refresh: 60_000,
        };
        output.change_current_state(Some(mode), Some(Transform::Normal), None, Some((0, 0).into()));
        output.set_preferred(mode);
        output.create_global::<Self>(&dh);
        crate::xr::create_global(&dh);

        let socket_name = Self::init_socket(loop_handle);

        let mut space = Space::default();
        space.map_output(&output, (0, 0));

        Host {
            display_handle: dh,
            running: true,
            socket_name,
            compositor_state,
            xdg_shell_state,
            shm_state,
            dmabuf_state,
            dmabuf_global: None,
            output_manager_state,
            seat_state,
            data_device_state,
            seat,
            output,
            space,
            popups: PopupManager::default(),
            x11_menus: Vec::new(),
            pointer_window: None,
            _decorations: xdg_decoration_state,
            windows: Vec::new(),
            next_window_id: 1,
            session_focus: None,
            started: whose::Started::default(),
            keys: whose::Keys::default(),
            asked_about: Vec::new(),
            starting: HashMap::new(),
            put_off: Vec::new(),
            sounds: None,
            pose_fd: None,
            xr_channels: Vec::new(),
            frame_viewports: HashMap::new(),
            presentation: HashMap::new(),
            presentation_changed: Vec::new(),
            cursor_drawn: std::collections::HashSet::new(),
            cursor_changed: Vec::new(),
            app_controls: HashMap::new(),
            glasses: true,
            session_max_kbit: None,
            told_glasses: HashMap::new(),
            xwm: None,
            xwayland_shell_state,
            x11_display: None,
            x_server: None,
            x_server_tried: None,
            held_buttons: Vec::new(),
            x11_typed: None,
            pointer_last: None,
            _relative_pointer: relative_pointer,
            _pointer_constraints: pointer_constraints,
            event_clock: Default::default(),
            clipboard: crate::clipboard::Clipboard::new(),
            out: None,
            links: None,
            session_opens_links: false,
            session_shows_beside: false,
            session_has_a_pointer: false,
            pointer: Default::default(),
            loop_handle: loop_handle.clone(),
            arrived: Vec::new(),
            departed: Vec::new(),
            away: Default::default(),
        }
    }

    /// Open a Wayland socket of our own and register it with the event loop.
    ///
    /// Of our own, and never the session's: an application launched here talks to this
    /// compositor, on this machine. `WAYLAND_DISPLAY` is handed to it at launch.
    fn init_socket(loop_handle: &smithay::reexports::calloop::LoopHandle<'static, Host>) -> String {
        let source = ListeningSocketSource::new_auto().expect("could not open a wayland socket");
        let name = source.socket_name().to_string_lossy().into_owned();
        loop_handle
            .insert_source(source, |stream, _, host| {
                spatiand_proto::connection::roomy(&stream);
                // What it asks waits in its connection until it is known whose it is, so that every window
                // is its application's from the first.
                let pid = whose::peer(&stream).map_or(0, |(pid, _)| pid);
                host.when_known(pid, |host, app| {
                    let connection = stream.try_clone().ok().map(Into::into);
                    let client = ClientState { app, connection, ..ClientState::default() };
                    if let Err(e) = host.display_handle.insert_client(stream, Arc::new(client)) {
                        log::warn!("could not accept a client: {e}");
                    }
                });
            })
            .expect("could not register the wayland socket");
        log::info!("host listening on WAYLAND_DISPLAY={name}");
        name
    }

    #[allow(dead_code)]
    pub fn tracked(&self, surface: &WlSurface) -> Option<&Tracked> {
        self.windows
            .iter()
            .find(|t| surface_of(&t.window).as_ref() == Some(surface))
    }

    fn tracked_mut(&mut self, surface: &WlSurface) -> Option<&mut Tracked> {
        self.windows
            .iter_mut()
            .find(|t| surface_of(&t.window).as_ref() == Some(surface))
    }

    /// Keep the screen that applications see at least as big as the biggest window.
    ///
    /// X11's pointer lives on a screen and cannot leave it. XWayland takes its screen from the
    /// output it is shown, which starts at one window's worth — so Firestorm's 1421x954 login
    /// screen had its Log In button below the 1280x800 edge, and clicks there stopped at the
    /// boundary: the picture was whole, the pointer could not reach the bottom of it. Grown in
    /// steps rather than fitted exactly, because the size is also the answer to "how big is the
    /// display", which Wine hands to a game. Spatiand does the same; see `docs/x11.md`.
    ///
    /// **A Wayland window's size counts as an X11 window's does**: Qt keeps its menus on the screen it was told of, and in
    /// a window made larger than that a menu asked for near the corner opened 340 across and 290 up from the pointer.
    pub fn fit_screen_to_windows(&mut self) {
        const STEP: i32 = 256;
        let up = |n: i32| (n + STEP - 1) / STEP * STEP;
        let mut size = DEFAULT_WINDOW_SIZE;
        for window in self.space.elements() {
            let geometry = window.x11_surface().map_or_else(|| window.geometry(), |x11| x11.geometry()).size;
            size.0 = size.0.max(up(geometry.w));
            size.1 = size.1.max(up(geometry.h));
        }
        let size: smithay::utils::Size<i32, smithay::utils::Physical> = size.into();
        let current = self.output.current_mode();
        if current.map(|m| m.size) == Some(size) {
            return;
        }
        let mode = OutputMode {
            size,
            refresh: current.map(|m| m.refresh).unwrap_or(60_000),
        };
        log::info!("the screen applications see is now {}x{}", size.w, size.h);
        self.output.change_current_state(Some(mode), None, None, None);
        self.output.set_preferred(mode);
    }

    /// The id a window opening now is known by.
    fn next_id(&mut self) -> WindowId {
        let id = free_id(self.next_window_id, |id| self.windows.iter().any(|t| t.id.0 == id));
        self.next_window_id = id + 1;
        WindowId(id)
    }

    /// Track a newly mapped X11 window exactly as a new toplevel is tracked.
    pub fn adopt_x11(&mut self, surface: smithay::xwayland::X11Surface) {
        if self.space.elements().any(|w| w.x11_surface() == Some(&surface)) {
            return;
        }
        let pid = process_of_x11(&surface);
        let window = Window::new_x11_window(surface);
        self.space.map_element(window.clone(), (0, 0), false);
        self.when_known(pid, |host, app| {
            // It may have gone since.
            if host.space.elements().any(|w| *w == window) {
                host.track(window, app);
            }
        });
    }

    /// This window, which is in the space, is one of this application's: the session hears of it.
    fn track(&mut self, window: Window, app: String) {
        let id = self.next_id();
        log::info!("window {} opened for {app}{}", id.0, if window.is_x11() { " (X11)" } else { "" });
        self.starting.remove(&app);
        self.windows.push(Tracked {
            id,
            app,
            window,
            commits: 0,
            last_commit: None,
            // (What it has committed before it was known whose it is.)
            asks: true,
            told: None,
        });
        self.arrived.push(id);
    }

    pub fn forget_x11(&mut self, surface: &smithay::xwayland::X11Surface) {
        self.forget_x11_menu(surface);
        let gone = self.untrack(|window| window.x11_surface() == Some(surface));
        self.x11_menus.retain(|m| !m.owner.is_some_and(|owner| gone.contains(&owner)));
    }

    /// These windows are not here any more, neither in the space nor for the session: which they were.
    fn untrack(&mut self, which: impl Fn(&Window) -> bool) -> Vec<WindowId> {
        for window in self.space.elements().filter(|w| which(w)).cloned().collect::<Vec<_>>() {
            self.space.unmap_elem(&window);
        }
        let gone: Vec<WindowId> = self.windows.iter().filter(|t| which(&t.window)).map(|t| t.id).collect();
        self.windows.retain(|t| !gone.contains(&t.id));
        for id in &gone {
            log::info!("window {} closed", id.0);
            self.departed.push(*id);
        }
        gone
    }

    /// **What an application has not read is sent once it does**: what of the events for a window's client did not
    /// go into its connection, full as that is, waits in the display. Whether there is one of which nobody will say
    /// that there is room (Xwayland's connection is its own).
    pub fn send_the_rest(&mut self, display: &mut smithay::reexports::wayland_server::Display<Host>) -> bool {
        use smithay::wayland::seat::WaylandFocus;
        use std::sync::atomic::Ordering::Relaxed;
        let mut unknown = false;
        let mut looked: Vec<ClientId> = Vec::new();
        for client in self.windows.iter().filter_map(|tracked| tracked.window.wl_surface()?.client()) {
            if looked.contains(&client.id()) {
                continue;
            }
            looked.push(client.id());
            if !display.backend().flush(Some(client.id())).is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock) {
                continue;
            }
            let Some(ours) = client.get_data::<ClientState>() else {
                unknown = true;
                continue;
            };
            if ours.awaited.swap(true, Relaxed) {
                continue;
            }
            let awaited = ours.awaited.clone();
            let connection = ours.connection.as_ref().and_then(|connection| connection.try_clone().ok());
            let told = connection.is_some_and(|connection| crate::wake::once_writable(&self.loop_handle, connection, move || awaited.store(false, Relaxed)).is_ok());
            if !told {
                ours.awaited.store(false, Relaxed);
                unknown = true;
            }
        }
        unknown
    }

    /// Which application a client belongs to, as it was when it connected.
    ///
    /// A client that was not launched from the catalogue — something a launched application
    /// started for itself, or anything else that found the socket — is still served, and is
    /// attributed to whatever its parent was launched as when that can be seen.
    pub(crate) fn app_for(&self, client: Option<&Client>) -> String {
        client.and_then(|client| client.get_data::<ClientState>()).map_or_else(|| "unknown".into(), |ours| ours.app.clone())
    }

    /// **Go on with this when it is known which catalogue entry a process belongs to**, or that it is
    /// `unknown`: one with a window here, which is served whoever it is.
    ///
    /// By what it descends from, that is at once. One that has left its parents -- whose launcher ended once
    /// it ran, as VS Code's `code` does -- is known by the key of its launch, which it has in its own memory;
    /// and a process can keep whoever reads that waiting. So another thread does, and everything else here goes
    /// on. What waits for one process is gone on with in the order that it came.
    pub(crate) fn when_known(&mut self, pid: i32, then: impl FnOnce(&mut Host, String) + 'static) {
        let process = (pid, whose::began(pid));
        if let Some(asked) = self.asked_about.iter_mut().find(|asked| asked.process == process) {
            asked.then.push(Box::new(then));
        } else if let Some(app) = self.started.above(pid).map(str::to_string) {
            then(self, app);
        } else {
            let (tell, line) = channel();
            whose::line_later(pid, move |read| {
                let _ = tell.send(read);
                crate::wake::up();
            });
            self.asked_about.push(AskedAbout { process, line, then: vec![Box::new(then)] });
        }
    }

    /// Go on with what has waited for that, where it is known now. In each turn of the main loop.
    pub fn go_on_with_the_known(&mut self) {
        let mut at = 0;
        while let Some(asked) = self.asked_about.get(at) {
            let line = match asked.line.try_recv() {
                Err(TryRecvError::Empty) => {
                    at += 1;
                    continue;
                }
                line => line.unwrap_or_default(),
            };
            let app = self.whose(&line).unwrap_or_else(|| "unknown".into());
            for then in self.asked_about.remove(at).then {
                then(self, app.clone());
            }
        }
    }

    /// Which application of this host's a process is, by the process and those it descends from. `None`:
    /// nobody's. The one answer to that, for a window, a link the opener asks about and one asked of the
    /// desktop portal.
    pub(crate) fn whose(&self, line: &[whose::Process]) -> Option<String> {
        whose::whose(line, &self.started, &self.keys)
    }

    /// Offer dmabuf in whatever formats this renderer can import.
    ///
    /// Called once, after the renderer exists. Clients without this fall back to shared memory,
    /// which for a 3D application means reading every frame back off the GPU — the one thing
    /// this design cannot afford.
    pub fn advertise_dmabuf(&mut self, renderer: &GlesRenderer) {
        if self.dmabuf_global.is_some() {
            return;
        }
        // The device is asked of the renderer rather than of the GBM handle, because what a
        // client needs is the *render* node its buffers will be imported on, and the renderer
        // is the only thing that can say which that is.
        let node = match EGLDevice::device_for_display(renderer.egl_context().display())
            .and_then(|device| device.try_get_render_node())
        {
            Ok(Some(node)) => Some(node),
            Ok(None) => {
                log::warn!("EGL names no render node for this display");
                None
            }
            Err(e) => {
                log::warn!("could not identify this renderer's EGL device ({e})");
                None
            }
        };
        let formats: Vec<Format> = renderer.dmabuf_formats().into_iter().collect();
        if formats.is_empty() {
            log::warn!("this renderer imports no dmabuf formats; clients will fall back to shm");
            return;
        }
        let feedback = node.map(|node| {
            smithay::wayland::dmabuf::DmabufFeedbackBuilder::new(node.dev_id(), formats.clone())
                .build()
        });
        let global = match feedback {
            Some(Ok(feedback)) => {
                log::info!(
                    "offering dmabuf v4, {} format/modifier pair(s)",
                    formats.len()
                );
                self.dmabuf_state
                    .create_global_with_default_feedback::<Host>(&self.display_handle, &feedback)
            }
            other => {
                // Worth saying loudly: with no device named, a GL client has no way to find
                // the GPU and quietly renders in software, which looks like "the host is slow"
                // rather than like a missing line of setup.
                if let Some(Err(e)) = other {
                    log::warn!("could not build dmabuf feedback ({e})");
                }
                log::warn!(
                    "offering dmabuf v3 with no device; clients may render in software"
                );
                self.dmabuf_state
                    .create_global::<Host>(&self.display_handle, formats.clone())
            }
        };
        self.dmabuf_global = Some(global);
    }

    /// **What runs here for the applications**, with a window or without: of these processes
    /// (`whose::everything_here`) each this host started and each that came of one ([`Host::whose`]),
    /// with the application's id and the process's own name. What was started since they were read is
    /// here too, by its application's.
    pub fn programs(&self, here: Vec<(Vec<whose::Process>, String)>) -> Vec<(i32, String, String)> {
        let read: HashSet<i32> = here.iter().filter_map(|(line, _)| Some(line.first()?.pid)).collect();
        let since = self.started.iter().filter(|(pid, _)| !read.contains(pid)).map(|(pid, app)| (pid, app.to_string(), app.to_string()));
        let of_applications = here.into_iter().filter_map(|(line, name)| Some((line.first()?.pid, self.whose(&line)?, name)));
        of_applications.chain(since).collect()
    }
}

/// Of whom it is asked whose it is, while another thread reads what it has in its memory: its number and when
/// it began, and what is gone on with once that is known ([`Host::when_known`]).
struct AskedAbout {
    process: (i32, Option<u64>),
    line: Receiver<Vec<whose::Process>>,
    then: Vec<Box<dyn FnOnce(&mut Host, String)>>,
}

/// The process an X11 window is of: the one that connected, as the X server knows it, from the kernel's
/// credentials on its client's socket. Only where the server cannot say, by the window's own word
/// (`_NET_WM_PID`), which may be anybody's number and in a sandbox is the sandbox's own. 0, which is none, where
/// there is neither.
pub(crate) fn process_of_x11(surface: &smithay::xwayland::X11Surface) -> i32 {
    let known = surface.get_client_pid().ok().filter(|pid| *pid > 1);
    known.or_else(|| surface.pid()).and_then(|pid| i32::try_from(pid).ok()).unwrap_or(0)
}

/// The first window id at or after `from` that no open window has, going round.
///
/// **Never more than sixteen bits**, though the id is thirty-two in every message: a picture's
/// packets name their window in sixteen (`spatiand_stream::video::Packet`), and a session
/// finds the window by that. Counted up without end, the 65536th window a host opened -- a
/// service runs for weeks, and every menu-less dialog is one -- was announced under a number
/// its pictures could not carry, and they arrived for window 0, or for some older window still
/// open. So the count goes round at what a packet can say, passing over the ids still in use.
/// An id comes back only after sixty-five thousand others, long after the session was told
/// its last window closed.
fn free_id(from: u32, in_use: impl Fn(u32) -> bool) -> u32 {
    const LAST: u32 = u16::MAX as u32;
    let mut id = if (1..=LAST).contains(&from) { from } else { 1 };
    for _ in 0..LAST {
        if !in_use(id) {
            break;
        }
        id = if id >= LAST { 1 } else { id + 1 };
    }
    id
}

// --- compositor ---

impl CompositorHandler for Host {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        if let Some(ours) = client.get_data::<ClientState>() {
            return &ours.compositor_state;
        }
        // XWayland is a client smithay inserts with data of its own. Unwrapping ours here
        // panicked inside a Wayland callback, which cannot unwind, the moment the X server
        // connected — and systemd restarted the host into the same death every three seconds.
        if let Some(xwayland) = client.get_data::<smithay::xwayland::XWaylandClientData>() {
            return &xwayland.compositor_state;
        }
        static UNACCOUNTED: std::sync::OnceLock<CompositorClientState> = std::sync::OnceLock::new();
        log::warn!("a client arrived with no compositor state of its own");
        UNACCOUNTED.get_or_init(CompositorClientState::default)
    }

    fn commit(&mut self, surface: &WlSurface) {
        // A subsurface that is in sync with its parent has not produced anything to send on
        // its own; the parent's commit is the one that matters.
        if is_sync_subsurface(surface) {
            return;
        }
        let mut root = surface.clone();
        while let Some(parent) = get_parent(&root) {
            root = parent;
        }
        // A popup is not a subsurface: it belongs to its window by the popup tree instead.
        // Without this a menu opening changed nothing that counted, so it was never sent.
        if let Some(popup) = self.popups.find_popup(&root) {
            // And a popup is only shown once it has been told where it is. xdg-shell says
            // that answer follows the popup's first commit, so this is where it goes.
            if let smithay::desktop::PopupKind::Xdg(ref xdg) = popup {
                if !xdg.is_initial_configure_sent() {
                    if let Err(e) = xdg.send_configure() {
                        log::warn!("could not configure a popup: {e}");
                    }
                }
            }
            if let Ok(owner) = smithay::desktop::find_popup_root_surface(&popup) {
                root = owner;
            }
        }
        // Nor is an X11 menu, which is a window of its own to the X server.
        if let Some(owner) = self.x11_menu_owner(&root) {
            root = owner;
        }
        smithay::backend::renderer::utils::on_commit_buffer_handler::<Self>(surface);
        if let Some(window) = self
            .space
            .elements()
            .find(|w| surface_of(w).as_ref() == Some(&root))
            .cloned()
        {
            window.on_commit();
            if window.toplevel().is_some_and(|toplevel| toplevel.wl_surface() == surface) {
                crate::sizing::first_said(&window);
            }
            crate::sizing::keep_in_step(&window);
        }
        self.popups.commit(surface);
        self.pointer.drawn(surface);
        if let Some(tracked) = self.tracked_mut(&root) {
            tracked.commits += 1;
            tracked.last_commit = Some(std::time::Instant::now());
            tracked.asks = true;
        }
    }
}

impl Host {
    /// Where a popup goes: within its window's rectangle, where it fits there.
    fn unconstrained(
        &self,
        popup: &PopupSurface,
        positioner: &PositionerState,
    ) -> smithay::utils::Rectangle<i32, smithay::utils::Logical> {
        let kind = smithay::desktop::PopupKind::Xdg(popup.clone());
        let Ok(root) = smithay::desktop::find_popup_root_surface(&kind) else {
            return positioner.get_geometry();
        };
        let Some(window) = self
            .windows
            .iter()
            .find(|t| surface_of(&t.window).as_ref() == Some(&root))
        else {
            return positioner.get_geometry();
        };
        let (size, parent_at) = (window.window.geometry().size, smithay::desktop::get_popup_toplevel_coords(&kind));
        if self.hangs_past(window) {
            return crate::beside::place(positioner, size, parent_at);
        }
        // The window's rectangle, in the coordinates of this popup's parent.
        let mut target = smithay::utils::Rectangle::from_size(size);
        target.loc -= parent_at;
        positioner.get_unconstrained_geometry(target)
    }
}

impl BufferHandler for Host {
    fn buffer_destroyed(&mut self, _buffer: &WlBuffer) {}
}

impl ShmHandler for Host {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

impl DmabufHandler for Host {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf_state
    }

    fn dmabuf_imported(
        &mut self,
        _global: &DmabufGlobal,
        _dmabuf: smithay::backend::allocator::dmabuf::Dmabuf,
        notifier: ImportNotifier,
    ) {
        // Accepted here and proved by the encoder on the next frame. A client told its buffer
        // is fine and then never asked for another one is the worst of both answers, so the
        // import is not refused blindly — but nor is it claimed to have worked before anything
        // has touched it.
        let _ = notifier.successful::<Host>();
    }
}

// --- shell ---

impl XdgShellHandler for Host {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        let window = Window::new_wayland_window(surface.clone());
        // Somewhere to be. The space's coordinates mean nothing here — the session decides
        // where a window is in the room — but smithay's window bookkeeping wants a position.
        // (It is told its size as it asks what that is, with its first commit: `sizing::first_said`.)
        self.space.map_element(window.clone(), (0, 0), false);

        let app = self.app_for(surface.wl_surface().client().as_ref());
        self.track(window, app);
    }

    fn new_popup(&mut self, surface: PopupSurface, positioner: PositionerState) {
        // **Kept inside its window, where it fits there.** A context menu is drawn into the window's
        // own picture, and the positioner's own rules (flip, slide) move one that would hang past the
        // edge back inside, which is what a desktop does at the edge of the screen. One that is larger
        // than the window hangs past it (`beside`), or is made smaller for a session that cannot show that.
        let geometry = self.unconstrained(&surface, &positioner);
        log::debug!("a menu opened at {:?}", geometry);
        surface.with_pending_state(|state| {
            state.geometry = geometry;
            state.positioner = positioner;
        });
        if let Err(e) = self.popups.track_popup(smithay::desktop::PopupKind::Xdg(surface)) {
            log::warn!("could not track a popup: {e}");
        }
    }

    fn grab(&mut self, _surface: PopupSurface, _seat: WlSeat, _serial: Serial) {}

    fn reposition_request(
        &mut self,
        surface: PopupSurface,
        positioner: PositionerState,
        token: u32,
    ) {
        let geometry = self.unconstrained(&surface, &positioner);
        surface.with_pending_state(|state| {
            state.geometry = geometry;
            state.positioner = positioner;
        });
        surface.send_repositioned(token);
    }

    fn fullscreen_request(&mut self, surface: ToplevelSurface, _output: Option<smithay::reexports::wayland_server::protocol::wl_output::WlOutput>) {
        crate::sizing::becomes(&surface, State::Fullscreen, true);
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        crate::sizing::becomes(&surface, State::Fullscreen, false);
    }

    fn maximize_request(&mut self, surface: ToplevelSurface) {
        crate::sizing::becomes(&surface, State::Maximized, true);
    }

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        crate::sizing::becomes(&surface, State::Maximized, false);
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        // Out of the space too. Nothing else ever took one out, so every window an application
        // had closed stayed in it for as long as the host ran -- a service, for weeks -- still
        // holding its surface's state, and gone over again at every change of focus.
        self.untrack(|window| window.toplevel() == Some(&surface));
        // And the menus that closed with it, or before it: the popup manager keeps each until
        // it is asked to let the dead ones go, and this is the only place that asks.
        self.popups.cleanup();
    }
}

// --- seat, selection, output ---

impl SeatHandler for Host {
    type KeyboardFocus = KeyboardFocus;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seat_state
    }

    /// The session is told what it looks like (`pointer`). Whether an application hid it is worth
    /// knowing here too: XWayland locks the pointer for a warp only while it is hidden.
    fn cursor_image(&mut self, _seat: &Seat<Self>, image: smithay::input::pointer::CursorImageStatus) {
        use std::sync::atomic::{AtomicBool, Ordering};
        static HIDDEN: AtomicBool = AtomicBool::new(false);
        let hidden = matches!(image, smithay::input::pointer::CursorImageStatus::Hidden);
        if HIDDEN.swap(hidden, Ordering::Relaxed) != hidden {
            log::info!("pointer: the application {} its cursor", if hidden { "hid" } else { "showed" });
        }
        self.pointer.is(image);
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
        use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel;
        use smithay::wayland::seat::WaylandFocus;
        let client = focused
            .and_then(|focus| focus.wl_surface().map(|s| s.into_owned()))
            .and_then(|surface| self.display_handle.get_client(surface.id()).ok());
        smithay::wayland::selection::data_device::set_data_device_focus(
            &self.display_handle,
            seat,
            client,
        );
        // And the window with the keyboard is told it is the active one; every other is told
        // it is not. Nothing said so to a Wayland window before -- only X11 windows were ever
        // activated -- and a toolkit that goes by the protocol took every window for a
        // background one. Qt does: its window shortcuts need an active window, so a terminal
        // took typing and ignored Ctrl+Shift+C and Ctrl+Shift+V, which is to say a terminal
        // could neither copy nor paste. Chrome opened new windows with the keyboard in the
        // address bar rather than the page for the same reason.
        let focused_surface = focused.and_then(|f| f.wl_surface()).map(|s| s.into_owned());
        for window in self.space.elements() {
            let Some(toplevel) = window.toplevel() else { continue };
            let active = focused_surface.as_ref() == Some(toplevel.wl_surface());
            let was = toplevel.with_pending_state(|s| s.states.contains(xdg_toplevel::State::Activated));
            if was != active {
                window.set_activated(active);
                if toplevel.is_initial_configure_sent() {
                    toplevel.send_pending_configure();
                }
            }
        }
    }
}

impl SelectionHandler for Host {
    type SelectionUserData = ();

    /// An application here copied something, or stopped offering what it had.
    fn new_selection(
        &mut self,
        ty: smithay::wayland::selection::SelectionTarget,
        source: Option<smithay::wayland::selection::SelectionSource>,
        _seat: Seat<Self>,
    ) {
        // The primary selection — middle-click paste — is deliberately left alone. It changes
        // with every drag of a mouse over text, and sending that across a link would be a
        // stream of announcements nobody asked for.
        if ty != smithay::wayland::selection::SelectionTarget::Clipboard {
            return;
        }
        let Some(out) = self.out.as_ref() else { return };
        let _ = out;
        match source {
            Some(source) => self.clipboard.copied_here(source, self.xwm.as_mut()),
            // It set its selection to nothing: the X11 applications were offered it on its behalf, and are no longer.
            None => _ = self.clipboard.let_go_here(false, self.xwm.as_mut()),
        }
    }

    /// Something here is pasting what the session holds.
    fn send_selection(
        &mut self,
        ty: smithay::wayland::selection::SelectionTarget,
        mime_type: String,
        fd: std::os::fd::OwnedFd,
        _seat: Seat<Self>,
        _user_data: &(),
    ) {
        if ty != smithay::wayland::selection::SelectionTarget::Clipboard {
            return;
        }
        let Some(out) = self.out.clone() else { return };
        self.clipboard.paste_here(
            mime_type,
            fd,
            &self.seat,
            self.xwm.as_mut(),
            &self.loop_handle,
            &out,
        );
    }
}

impl DataDeviceHandler for Host {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}
impl ClientDndGrabHandler for Host {
    fn started(
        &mut self,
        _source: Option<smithay::reexports::wayland_server::protocol::wl_data_source::WlDataSource>,
        icon: Option<WlSurface>,
        _seat: Seat<Self>,
    ) {
        self.pointer.drags(icon);
    }

    fn dropped(&mut self, _target: Option<WlSurface>, _validated: bool, _seat: Seat<Self>) {
        self.pointer.drags(None);
    }
}
impl ServerDndGrabHandler for Host {}

impl smithay::wayland::output::OutputHandler for Host {}

delegate_compositor!(Host);
delegate_shm!(Host);
delegate_dmabuf!(Host);
delegate_xdg_shell!(Host);
delegate_xdg_decoration!(Host);

// --- decorations ---
//
// **The headset draws every window's frame, so no application should.** Without this protocol
// a toolkit assumes it must decorate itself: winit (the settings app) draws a title bar and a
// border, and Chrome draws a shadow around its window — margins that end up inside the picture
// the headset receives, under the headset's own title bar. Saying "the server decorates" to
// every window, whatever it asks for, removes them.
impl smithay::wayland::shell::xdg::decoration::XdgDecorationHandler for Host {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        server_side(&toplevel);
    }

    fn request_mode(
        &mut self,
        toplevel: ToplevelSurface,
        _mode: smithay::reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode,
    ) {
        server_side(&toplevel);
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        server_side(&toplevel);
    }
}

fn server_side(toplevel: &ToplevelSurface) {
    use smithay::reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode;
    toplevel.with_pending_state(|state| state.decoration_mode = Some(Mode::ServerSide));
    if toplevel.is_initial_configure_sent() {
        toplevel.send_pending_configure();
    }
}
delegate_seat!(Host);
smithay::delegate_text_input_manager!(Host);
delegate_output!(Host);
delegate_data_device!(Host);

/// The surface a window draws into, whichever protocol it speaks. An X11 window has no xdg
/// toplevel, and every lookup that asked for one quietly found nothing — see `docs/x11.md`.
pub fn surface_of(window: &Window) -> Option<WlSurface> {
    if let Some(x11) = window.x11_surface() {
        return x11.wl_surface();
    }
    window.toplevel().map(|t| t.wl_surface().clone())
}

smithay::delegate_xwayland_shell!(Host);

/// **Pointer locks, for applications that steer by the mouse.** Second Life's Alt-drag camera,
/// and any game with mouse look, hides the cursor and puts it back where it started after every
/// movement, reading only how far it went. An X11 client does that with XWarpPointer, which
/// XWayland can only honour by locking the pointer and reading relative motion -- so without
/// these two protocols the warp was lost, the next absolute position from the session read as
/// the whole distance from the start all over again, and the camera spun away on its own.
///
/// A lock is granted to the surface the pointer is over as soon as it asks; while it holds,
/// the session's pointer is passed on as relative motion only. See `input::apply`.
impl smithay::wayland::pointer_constraints::PointerConstraintsHandler for Host {
    fn new_constraint(
        &mut self,
        surface: &WlSurface,
        pointer: &smithay::input::pointer::PointerHandle<Self>,
    ) {
        let focused = pointer.current_focus().as_ref() == Some(surface);
        log::info!(
            "pointer: an application asked for a pointer constraint ({})",
            if focused { "granted" } else { "waiting for the pointer" }
        );
        if focused {
            smithay::wayland::pointer_constraints::with_pointer_constraint(
                surface,
                pointer,
                |constraint| {
                    if let Some(constraint) = constraint {
                        constraint.activate();
                    }
                },
            );
        }
    }

    fn cursor_position_hint(
        &mut self,
        _surface: &WlSurface,
        _pointer: &smithay::input::pointer::PointerHandle<Self>,
        _location: Point<f64, smithay::utils::Logical>,
    ) {
        // Where the client says the cursor is when the lock ends. The session owns the
        // pointer's position, so there is nothing here to move.
    }
}
smithay::delegate_pointer_constraints!(Host);
smithay::delegate_relative_pointer!(Host);

/// What the keyboard is given: a Wayland surface, or an X11 window itself.
///
/// Not the X11 window's surface. Keys sent to that reach the X server and stop there, because X
/// hands a key to whichever of its own windows holds its input focus, and only focusing the X11
/// window sets that — along with `WM_TAKE_FOCUS` and the focused state, which Wine reads to
/// decide whether it is in the foreground. See "Keys went nowhere" in `docs/x11.md`.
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
            KeyboardFocus::X11(x11) => WaylandFocus::wl_surface(x11),
        }
    }
}

impl smithay::input::keyboard::KeyboardTarget<Host> for KeyboardFocus {
    fn enter(
        &self,
        seat: &Seat<Host>,
        data: &mut Host,
        keys: Vec<smithay::input::keyboard::KeysymHandle<'_>>,
        serial: Serial,
    ) {
        use smithay::input::keyboard::KeyboardTarget;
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

    fn leave(&self, seat: &Seat<Host>, data: &mut Host, serial: Serial) {
        use smithay::input::keyboard::KeyboardTarget;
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
        seat: &Seat<Host>,
        data: &mut Host,
        key: smithay::input::keyboard::KeysymHandle<'_>,
        state: smithay::backend::input::KeyState,
        serial: Serial,
        time: u32,
    ) {
        use smithay::input::keyboard::KeyboardTarget;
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
        seat: &Seat<Host>,
        data: &mut Host,
        modifiers: smithay::input::keyboard::ModifiersState,
        serial: Serial,
    ) {
        use smithay::input::keyboard::KeyboardTarget;
        match self {
            KeyboardFocus::Wayland(surface) => {
                KeyboardTarget::modifiers(surface, seat, data, modifiers, serial)
            }
            KeyboardFocus::X11(x11) => KeyboardTarget::modifiers(x11, seat, data, modifiers, serial),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::free_id;

    #[test]
    fn window_ids_count_up_from_where_they_were() {
        assert_eq!(free_id(1, |_| false), 1);
        assert_eq!(free_id(42, |_| false), 42);
    }

    #[test]
    fn window_ids_go_round_at_what_a_video_packet_can_say() {
        // The window after the 65535th is not 65536, which a packet would call 0.
        assert_eq!(free_id(65_536, |_| false), 1);
        assert_eq!(free_id(65_535, |_| false), 65_535);
        assert_eq!(free_id(0, |_| false), 1);
        // And every id a host hands out is the same on the wire's sixteen bits.
        for from in [1u32, 65_535, 65_536, 70_000, u32::MAX] {
            let id = free_id(from, |id| id % 3 == 0);
            assert_eq!(u32::from(id as u16), id);
            assert_ne!(id, 0);
        }
    }

    #[test]
    fn a_window_still_open_keeps_its_id_to_itself() {
        // Gone round, with the first three windows the host ever opened still open.
        assert_eq!(free_id(65_536, |id| id <= 3), 4);
        assert_eq!(free_id(65_535, |id| id == 65_535 || id == 1), 2);
    }
}
