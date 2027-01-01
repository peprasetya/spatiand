//! Windows from applications that only speak X11.
//!
//! A great many programs have no Wayland support and never will — this is the compatibility
//! layer that lets them run anyway. XWayland is an X server that draws into Wayland surfaces
//! instead of onto hardware; it needs a window manager on the X11 side to tell it where things
//! go and which window has focus, and that is what this module is.
//!
//! Once a window is mapped it is an ordinary [`smithay::desktop::Window`] in the same `Space`
//! as everything else, so the rest of the compositor — placement, the pointer ray, the title
//! bar, the audio — never learns that it came from X11. That is the whole design: the seam is
//! here and nowhere else.
//!
//! ## What made this necessary
//!
//! A Flatpak of VLC would not start at all. Its manifest asks only for `sockets=x11`, its Qt
//! interface has no Wayland support compiled in, and with no X server to fall back to it gave
//! up silently and shut down. That is not a rare shape: an application built before Wayland, or
//! packaged by someone who did not think about it, has no other way in.
//!
//! ## Two things X11 does that Wayland does not
//!
//! **Windows place themselves.** An X11 client asks for a position on a screen, in pixels, and
//! expects to get it. There is no screen here and pixels mean nothing on a sphere, so the
//! request is answered rather than obeyed: the client is told the size it asked for at the
//! origin, and where the window actually *is* is decided by the same placement every other
//! window gets. Refusing to answer at all is not an option — a client that never receives a
//! configure will sit waiting and never draw.
//!
//! **Override-redirect windows.** Menus, tooltips and drag icons bypass the window manager
//! entirely; the client says "do not manage this" and positions it itself. On a desktop they
//! are drawn wherever the client asked. Here they are mapped as ordinary windows, which is
//! wrong in the sense that a dropdown will not hang off its parent — and right in the sense
//! that it is visible and can be clicked, which is what a menu is for. Doing better means
//! treating them as popups against their parent's quad, which is the same work the Wayland
//! popup path already does and is worth doing once, later, for both.

use smithay::utils::{Logical, Rectangle};
use smithay::wayland::xwayland_shell::{XWaylandShellHandler, XWaylandShellState};
use smithay::xwayland::xwm::{Reorder, ResizeEdge, XwmId};
use smithay::xwayland::{X11Surface, X11Wm, XwmHandler};

use crate::state::Spatiand;
use crate::Runtime;

/// The size an X11 window is told it has, when it asks and we have nothing better to say.
///
/// The same number a Wayland toplevel is given, for the same reason: it is a count of surface
/// pixels stretched across a quad, not a size on any screen.
const DEFAULT_SIZE: (i32, i32) = (1280, 800);

/// Set to `off` to run the session without an X server.
///
/// An escape hatch, and it exists because of how this fails when it fails. A compositor that
/// dies during startup is restarted by the session manager, into the same death: a flickering
/// screen, no way in, and nothing to read. Being able to turn off the newest moving part
/// without a rebuild is what turns that into a diagnosis.
pub const DISABLE_ENV: &str = "SPATIAND_XWAYLAND";

/// The room's X server, for as long as this is there ([`crate::x_server`], the host's file too).
pub type Running = crate::x_server::Running<Runtime>;

/// Start an X server for this session.
///
/// Returns the display number, which is what `DISPLAY` has to be set to for a client to find
/// it -- as long as this X server lasts: `Spatiand::x11_display` is the one there is now. Failure is
/// reported and swallowed: a session with no X server is a session where X11 applications do not
/// start, which is much better than no session at all.
pub fn start(state: &mut Spatiand) -> Option<u32> {
    if std::env::var(DISABLE_ENV).as_deref() == Ok("off") {
        log::info!("{DISABLE_ENV}=off: no X server, so X11-only applications will not start");
        return None;
    }
    state.x_server_tried = Some(std::time::Instant::now());
    state.x_server = run(state);
    state.x11_display = state.x_server.as_ref().map(|x| x.number);
    state.x11_display
}

/// The X server's number for an application that is being started. Where there is none any more, one is tried again
/// ([`crate::x_server::again`]).
pub fn for_an_application(state: &mut Spatiand) -> Option<u32> {
    if crate::x_server::again(&state.x_server, &mut state.x_server_tried) {
        state.x_server = run(state);
        let number = state.x_server.as_ref().map(|x| x.number);
        state.x11_display_is(number);
    }
    state.x11_display
}

/// The X server goes with the room, and its display's two files with it.
pub fn stop(state: &mut Spatiand) {
    state.x_server = None;
}

fn run(state: &Spatiand) -> Option<Running> {
    crate::x_server::start(&state.display_handle, &state.loop_handle, |runtime: &mut Runtime, wm| {
        let state = &mut runtime.state;
        match wm {
            Some(wm) => {
                state.xwm = Some(wm);
                // What was copied before it was there can be pasted in it.
                state.clipboard.tell_new_x11(state.xwm.as_mut());
            }
            // It never came: a `DISPLAY` that points at nothing is worse than none.
            None => {
                state.x_server = None;
                state.x11_display_is(None);
            }
        }
    })
}

/// Whether an X11 window has asked to be kept above the others: `_NET_WM_STATE_ABOVE` among its
/// `_NET_WM_STATE` atoms.
///
/// Smithay's window manager reads the state atoms it acts on -- fullscreen, maximised, hidden --
/// and keeps the rest to itself, so this reads the property straight from the X server over a
/// connection of its own. It is the only request an application *can* make that means "keep me
/// in front", and a browser's picture-in-picture window, run as an X11 program, makes it.
///
/// Read from the property the application set when it mapped. A request made later, by message
/// to the window manager, is ours to act on and write back, and nothing here does.
///
/// A failure -- no server, a window that has gone -- is `false`: not asking.
pub fn asks_to_stay_above(display: u32, window: u32) -> bool {
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};
    use x11rb::rust_connection::RustConnection;

    struct Probe {
        display: u32,
        connection: RustConnection,
        state: u32,
        above: u32,
    }

    impl Probe {
        fn connect(display: u32) -> Option<Self> {
            let (connection, _) = RustConnection::connect(Some(&format!(":{display}"))).ok()?;
            let state = connection.intern_atom(false, b"_NET_WM_STATE").ok()?.reply().ok()?.atom;
            let above = connection
                .intern_atom(false, b"_NET_WM_STATE_ABOVE")
                .ok()?
                .reply()
                .ok()?
                .atom;
            Some(Self { display, connection, state, above })
        }

        fn above(&self, window: u32) -> Option<bool> {
            let reply = self
                .connection
                .get_property(false, window, self.state, AtomEnum::ATOM, 0, 64)
                .ok()?
                .reply()
                .ok()?;
            Some(reply.value32().is_some_and(|mut atoms| atoms.any(|a| a == self.above)))
        }
    }

    // One connection for the session, opened on first use and kept: opening one is a handshake
    // and this is asked about every window a few times a second.
    thread_local! {
        static PROBE: std::cell::RefCell<Option<Probe>> = const { std::cell::RefCell::new(None) };
    }
    PROBE.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.as_ref().map(|p| p.display) != Some(display) {
            *slot = Probe::connect(display);
        }
        let Some(probe) = slot.as_ref() else {
            return false;
        };
        match probe.above(window) {
            Some(answer) => answer,
            // The connection is bad, or the window is gone. Start afresh next time.
            None => {
                *slot = None;
                false
            }
        }
    })
}

/// The Wayland side: XWayland tells us which surface belongs to which X11 window through a
/// protocol of its own, and that is dispatched against the compositor state like any other.
impl XWaylandShellHandler for Spatiand {
    fn xwayland_shell_state(&mut self) -> &mut XWaylandShellState {
        &mut self.xwayland_shell_state
    }

    /// An X11 window has been matched to the surface it draws into.
    ///
    /// Worth a line, because until this happens the window exists, has a place in the room and
    /// counts towards the window count, and has nothing to draw. A window that never reaches
    /// here is one that will never appear, and from the outside those two look identical.
    fn surface_associated(
        &mut self,
        _xwm: smithay::xwayland::xwm::XwmId,
        _wl_surface: smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
        surface: smithay::xwayland::X11Surface,
    ) {
        log::info!(
            "X11 window {:?} now has a surface to draw into",
            surface.title()
        );
        // The first moment this window can be identified, and therefore the first moment it
        // can be given a place. Until it has one the scene throws it away, however good its
        // texture is.
        let window = self
            .space
            .elements()
            .find(|w| w.x11_surface() == Some(&surface))
            .cloned();
        if let Some(window) = window {
            self.place_x11_window(&window);
        }
    }
}

/// And again for the event loop's own data, which is what the X11 window manager is handed.
///
/// Two implementations of one trait for what is really one piece of state, because the Wayland
/// display dispatches against [`Spatiand`] while the event loop carries a [`Runtime`] that
/// holds it. Forwarding is the whole body.
impl XWaylandShellHandler for Runtime {
    fn xwayland_shell_state(&mut self) -> &mut XWaylandShellState {
        &mut self.state.xwayland_shell_state
    }

    /// Forwarded, and it matters: a surface can be associated through the window manager or
    /// through the commit hook, and those two arrive on different types. Implementing only one
    /// of them meant half the associations were silently not acted on.
    fn surface_associated(
        &mut self,
        xwm: smithay::xwayland::xwm::XwmId,
        wl_surface: smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
        surface: X11Surface,
    ) {
        self.state.surface_associated(xwm, wl_surface, surface)
    }
}

impl XwmHandler for Spatiand {
    fn xwm_state(&mut self, _xwm: XwmId) -> &mut X11Wm {
        self.xwm
            .as_mut()
            .expect("the window manager asked for itself")
    }

    fn new_window(&mut self, _xwm: XwmId, _window: X11Surface) {}

    // --- the clipboard, X11's half ---
    //
    // Without these an X11 application here can neither copy to nor paste from anything else,
    // on this machine or on a host. See `crate::clipboard`.

    /// Yes: an X11 client here may read what the compositor is holding. The default is `false`,
    /// which is why pasting into an X11 window used to do nothing at all.
    fn allow_selection_access(
        &mut self,
        _xwm: XwmId,
        _selection: smithay::wayland::selection::SelectionTarget,
    ) -> bool {
        true
    }

    fn new_selection(
        &mut self,
        _xwm: XwmId,
        selection: smithay::wayland::selection::SelectionTarget,
        mime_types: Vec<String>,
    ) {
        if selection != smithay::wayland::selection::SelectionTarget::Clipboard {
            return;
        }
        // Offered to this session's own Wayland windows as well as to the hosts, so copying in
        // an X11 window and pasting into a Wayland one works with no host in the picture.
        smithay::wayland::selection::data_device::set_data_device_selection(
            &self.display_handle,
            &self.seat,
            mime_types.clone(),
            (),
        );
        self.clipboard.copied_here(mime_types, true, None);
    }

    /// The X11 application that held the clipboard is gone, or gave it up. Of one that is gone the
    /// text is kept, as of a Wayland one (`Board::keep_of_x11`). Otherwise the Wayland windows
    /// here were offered its copy in `new_selection` above, and stop being offered it: the
    /// default does nothing, which left them a paste that gave nothing.
    fn cleared_selection(
        &mut self,
        _xwm: XwmId,
        selection: smithay::wayland::selection::SelectionTarget,
    ) {
        if selection != smithay::wayland::selection::SelectionTarget::Clipboard {
            return;
        }
        let gone = self.xwm.as_ref().is_some_and(|xwm| xwm.selection_went_with_its_owner(selection));
        if let Some(kept) = gone.then(|| self.clipboard.keep_of_x11()).flatten() {
            crate::clipboard::offer_kept(self, kept, true);
        } else if self.clipboard.let_go_here(true, None) {
            smithay::wayland::selection::data_device::clear_data_device_selection(
                &self.display_handle,
                &self.seat,
            );
        }
    }

    fn send_selection(
        &mut self,
        _xwm: XwmId,
        selection: smithay::wayland::selection::SelectionTarget,
        mime_type: String,
        fd: std::os::fd::OwnedFd,
    ) {
        if selection != smithay::wayland::selection::SelectionTarget::Clipboard {
            return;
        }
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

    fn new_override_redirect_window(&mut self, _xwm: XwmId, _window: X11Surface) {}

    /// The client wants its window on screen.
    ///
    /// Answering the configure is not optional. An X11 client that asks to be mapped and never
    /// hears back waits, and an application that starts, appears in no window list and draws
    /// nothing is indistinguishable from one that crashed.
    fn map_window_request(&mut self, _xwm: XwmId, window: X11Surface) {
        let size = window.geometry().size;
        let size = if size.w > 0 && size.h > 0 {
            size
        } else {
            DEFAULT_SIZE.into()
        };
        // At the origin, because there is no screen for a position to be on. Where it ends up
        // is `WindowLayout`'s business, exactly as for a Wayland window.
        if let Err(e) = window.configure(Rectangle::new((0, 0).into(), size)) {
            log::warn!("could not configure an X11 window: {e}");
        }
        if let Err(e) = window.set_mapped(true) {
            log::warn!("could not map an X11 window: {e}");
            return;
        }
        self.adopt_x11_window(window);
    }

    /// A menu, a dropdown, a tooltip: a window X11 has told the window manager to keep its
    /// hands off.
    ///
    /// Drawn on the surface of the application it belongs to rather than given a place in the
    /// room of its own. Mapping these as ordinary windows -- which is what this used to do --
    /// is why opening VLC's menu put a second pane in the room, and its submenu a third.
    fn mapped_override_redirect_window(&mut self, _xwm: XwmId, window: X11Surface) {
        self.adopt_x11_popup(window);
    }

    fn unmapped_window(&mut self, _xwm: XwmId, window: X11Surface) {
        self.forget_x11_window(&window);
    }

    fn destroyed_window(&mut self, _xwm: XwmId, window: X11Surface) {
        self.forget_x11_window(&window);
    }

    /// The client would like to be somewhere, or some size.
    ///
    /// The size is granted and the position is not. A window's place in the room is not a
    /// number an application can have an opinion about, and every X11 application has one.
    fn configure_request(
        &mut self,
        _xwm: XwmId,
        window: X11Surface,
        _x: Option<i32>,
        _y: Option<i32>,
        w: Option<u32>,
        h: Option<u32>,
        _reorder: Option<Reorder>,
    ) {
        let mut geometry = window.geometry();
        if let Some(w) = w {
            geometry.size.w = w as i32;
        }
        if let Some(h) = h {
            geometry.size.h = h as i32;
        }
        geometry.loc = (0, 0).into();
        self.x11_asked_for(&window, geometry.size);
        if let Err(e) = window.configure(geometry) {
            log::warn!("could not answer an X11 configure request: {e}");
        }
    }

    fn configure_notify(
        &mut self,
        _xwm: XwmId,
        _window: X11Surface,
        _geometry: Rectangle<i32, Logical>,
        _above: Option<u32>,
    ) {
    }

    /// "Make me fullscreen."
    ///
    /// Granted, and the window keeps the size it has, which the buddy decides here and not the
    /// screen's -- and is told it anew, because an SDL 2 game takes itself to be as large as the
    /// screen from then on ([`crate::x_server::tell_size_anew`]): the screen is as large as the
    /// largest window and never smaller than 1280x800 (`Spatiand::fit_screen_to_windows`), and of
    /// a game in a smaller window a corner was seen. What the property buys is the client's own
    /// behaviour -- Kodi and
    /// VLC both drop their window chrome and hide the cursor when they believe they are
    /// fullscreen, which is the useful half of the request.
    ///
    /// Saying nothing at all, which is the default, leaves a player waiting for a resize that
    /// is never coming and toggling itself back out again.
    fn fullscreen_request(&mut self, _xwm: XwmId, window: X11Surface) {
        crate::x_server::tell_size_anew(&window, &self.screen);
        Self::grant(&window, true, X11Surface::set_fullscreen);
    }

    fn unfullscreen_request(&mut self, _xwm: XwmId, window: X11Surface) {
        Self::grant(&window, false, X11Surface::set_fullscreen);
    }

    fn maximize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        Self::grant(&window, true, X11Surface::set_maximized);
    }

    fn unmaximize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        Self::grant(&window, false, X11Surface::set_maximized);
    }

    /// The client wants to be dragged or resized by its own decorations.
    ///
    /// Declined, both of them. Windows here are moved and resized by their own title bar and
    /// frame, which the compositor draws and which works the same on every window whatever
    /// protocol it speaks. An X11 client driving its own move would fight that.
    fn resize_request(
        &mut self,
        _xwm: XwmId,
        _window: X11Surface,
        _button: u32,
        _edge: ResizeEdge,
    ) {
    }

    fn move_request(&mut self, _xwm: XwmId, _window: X11Surface, _button: u32) {}

    /// **The X server has ended by itself** -- a fault of its own, or the GPU's reset, which it does not
    /// live through -- with every application that had a window there. Nobody is left to say that those
    /// have gone, so it is said here: they stood in the room as they were last drawn, and could not be
    /// closed. And another server is started, for the next application that speaks only X11.
    fn disconnected(&mut self, xwm: XwmId) {
        let gone: Vec<X11Surface> = self.space.elements().filter_map(|w| w.x11_surface().cloned()).collect();
        log::error!("the X server has ended, and {} window(s) with it", gone.len());
        for window in &gone {
            self.forget_x11_window(window);
        }
        // What is kept of windows by a number of the server's, or of one never closed: the next
        // server gives the same numbers again.
        self.x11_popups.clear();
        self.x11_sizing.borrow_mut().clear();
        self.x11_pids.clear();
        // What was copied in one of them is kept if it is text, and cannot be pasted any more if not.
        match self.clipboard.keep_of_x11() {
            Some(kept) => crate::clipboard::offer_kept(self, kept, false),
            None => self.cleared_selection(xwm, smithay::wayland::selection::SelectionTarget::Clipboard),
        }
        // (The window manager stays until the next is there: what was being pasted asks for it still.)
        self.x_server_tried = Some(std::time::Instant::now());
        self.x_server = crate::x_server::after(self.x_server.take(), || run(self));
        self.x11_display_is(self.x_server.as_ref().map(|x| x.number));
    }
}

/// Tells the session's services the X server's number as it changes: two short programs, waited for, so
/// not on the thread that draws. **One thread for all of them, one after another**: with a thread for each,
/// of two changes close together the older could be the last one told. What has been overtaken while
/// another was being told is not told at all. Dropped, it is ended, and waited for.
pub struct Teller {
    tell: Option<std::sync::mpsc::Sender<Option<u32>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Teller {
    pub fn start() -> Option<Teller> {
        Self::start_with(|number| match number {
            Some(number) => spatiand_platform::publish_session_environment(&[("DISPLAY", &format!(":{number}"))]),
            None => spatiand_platform::withdraw_session_environment(&["DISPLAY"]),
        })
    }

    fn start_with(say: impl Fn(Option<u32>) + Send + 'static) -> Option<Teller> {
        let (tell, told) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new().name("x11-display".into()).spawn(move || {
            while let Ok(number) = told.recv() {
                say(told.try_iter().last().unwrap_or(number));
            }
        });
        match thread {
            Ok(thread) => Some(Teller { tell: Some(tell), thread: Some(thread) }),
            Err(e) => {
                log::warn!("the session's services will not be told of another X server's number: {e}");
                None
            }
        }
    }

    fn tell(&self, number: Option<u32>) {
        if let Some(tell) = &self.tell {
            let _ = tell.send(number);
        }
    }
}

impl Drop for Teller {
    fn drop(&mut self) {
        self.tell = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Spatiand {
    /// The X server's number is this now, or there is none: `DISPLAY` for what is launched from here on,
    /// and for the session's services where they were told the one before.
    fn x11_display_is(&mut self, number: Option<u32>) {
        if std::mem::replace(&mut self.x11_display, number) == number {
            return;
        }
        if let Some(teller) = &self.x11_display_told {
            teller.tell(number);
        }
    }

    /// Say yes to a window-state request, and confirm the size while doing it.
    ///
    /// The size never changes -- it is already the whole screen -- but an X11 client that
    /// changes state and hears nothing back has no way to know it was granted, and several
    /// wait for the `ConfigureNotify` before redrawing. Sending the geometry it already has is
    /// the cheapest way to say "done".
    fn grant<E: std::fmt::Display>(
        window: &X11Surface,
        on: bool,
        set: impl Fn(&X11Surface, bool) -> Result<(), E>,
    ) {
        if let Err(e) = set(window, on) {
            log::warn!("could not change an X11 window's state: {e}");
            return;
        }
        let size = window.geometry().size;
        if size.w > 0 && size.h > 0 {
            if let Err(e) = window.configure(Rectangle::new((0, 0).into(), size)) {
                log::warn!("could not confirm an X11 window's size: {e}");
            }
        }
    }
}

/// The event loop carries a [`Runtime`]; the Wayland display dispatches against the
/// [`Spatiand`] inside it. Both therefore have to be window managers, and only one of them can
/// sensibly hold the state — so this half is forwarding and nothing else.
impl XwmHandler for Runtime {
    fn xwm_state(&mut self, xwm: XwmId) -> &mut X11Wm {
        self.state.xwm_state(xwm)
    }
    fn allow_selection_access(
        &mut self,
        xwm: XwmId,
        selection: smithay::wayland::selection::SelectionTarget,
    ) -> bool {
        self.state.allow_selection_access(xwm, selection)
    }
    fn new_selection(
        &mut self,
        xwm: XwmId,
        selection: smithay::wayland::selection::SelectionTarget,
        mime_types: Vec<String>,
    ) {
        self.state.new_selection(xwm, selection, mime_types)
    }
    fn send_selection(
        &mut self,
        xwm: XwmId,
        selection: smithay::wayland::selection::SelectionTarget,
        mime_type: String,
        fd: std::os::fd::OwnedFd,
    ) {
        self.state.send_selection(xwm, selection, mime_type, fd)
    }
    fn cleared_selection(
        &mut self,
        xwm: XwmId,
        selection: smithay::wayland::selection::SelectionTarget,
    ) {
        self.state.cleared_selection(xwm, selection)
    }
    fn new_window(&mut self, xwm: XwmId, window: X11Surface) {
        self.state.new_window(xwm, window)
    }
    fn new_override_redirect_window(&mut self, xwm: XwmId, window: X11Surface) {
        self.state.new_override_redirect_window(xwm, window)
    }
    fn map_window_request(&mut self, xwm: XwmId, window: X11Surface) {
        self.state.map_window_request(xwm, window)
    }
    fn mapped_override_redirect_window(&mut self, xwm: XwmId, window: X11Surface) {
        self.state.mapped_override_redirect_window(xwm, window)
    }
    fn unmapped_window(&mut self, xwm: XwmId, window: X11Surface) {
        self.state.unmapped_window(xwm, window)
    }
    fn destroyed_window(&mut self, xwm: XwmId, window: X11Surface) {
        self.state.destroyed_window(xwm, window)
    }
    fn configure_request(
        &mut self,
        xwm: XwmId,
        window: X11Surface,
        x: Option<i32>,
        y: Option<i32>,
        w: Option<u32>,
        h: Option<u32>,
        reorder: Option<Reorder>,
    ) {
        self.state
            .configure_request(xwm, window, x, y, w, h, reorder)
    }
    fn configure_notify(
        &mut self,
        xwm: XwmId,
        window: X11Surface,
        geometry: Rectangle<i32, Logical>,
        above: Option<u32>,
    ) {
        self.state.configure_notify(xwm, window, geometry, above)
    }
    fn fullscreen_request(&mut self, xwm: XwmId, window: X11Surface) {
        self.state.fullscreen_request(xwm, window)
    }
    fn unfullscreen_request(&mut self, xwm: XwmId, window: X11Surface) {
        self.state.unfullscreen_request(xwm, window)
    }
    fn maximize_request(&mut self, xwm: XwmId, window: X11Surface) {
        self.state.maximize_request(xwm, window)
    }
    fn unmaximize_request(&mut self, xwm: XwmId, window: X11Surface) {
        self.state.unmaximize_request(xwm, window)
    }
    fn resize_request(&mut self, xwm: XwmId, window: X11Surface, button: u32, edge: ResizeEdge) {
        self.state.resize_request(xwm, window, button, edge)
    }
    fn move_request(&mut self, xwm: XwmId, window: X11Surface, button: u32) {
        self.state.move_request(xwm, window, button)
    }
    fn disconnected(&mut self, xwm: XwmId) {
        self.state.disconnected(xwm)
    }
}

/// What to put in a launched application's environment so it can reach the X server.
///
/// `DISPLAY` alone is not enough, and is actively dangerous on its own: several toolkits
/// choose X11 the moment they see it, which would quietly move every Qt and GTK application
/// off Wayland and onto a compatibility layer they do not need. Removing `DISPLAY` is what
/// this session used to do, and the cost of that was that applications with no Wayland support
/// could not start at all.
///
/// So both are set, together with the two variables that say which to prefer. A toolkit that
/// understands them uses Wayland and keeps X11 as a fallback; one that understands neither has
/// an X server to fall back to, which is the entire point.
pub fn client_environment(display_number: Option<u32>) -> Vec<(String, String)> {
    let Some(number) = display_number else {
        return Vec::new();
    };
    vec![
        ("DISPLAY".to_string(), format!(":{number}")),
        // Qt takes a semicolon-separated list and tries them in order.
        ("QT_QPA_PLATFORM".to_string(), "wayland;xcb".to_string()),
        // GTK takes a comma-separated one.
        ("GDK_BACKEND".to_string(), "wayland,x11".to_string()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_escape_hatch_is_spelled_the_way_it_is_documented() {
        // Written down in one place, because the situation it is for is one where nothing can
        // be read off the screen and the name has to be right first time.
        assert_eq!(DISABLE_ENV, "SPATIAND_XWAYLAND");
    }

    #[test]
    fn without_an_x_server_nothing_is_promised() {
        // A session that could not start one must not tell applications otherwise: a DISPLAY
        // pointing at nothing is worse than no DISPLAY, because a toolkit will try it.
        assert!(client_environment(None).is_empty());
    }

    #[test]
    fn an_x_server_is_offered_but_not_preferred() {
        let env = client_environment(Some(7));
        let get = |k: &str| {
            env.iter()
                .find(|(key, _)| key == k)
                .map(|(_, v)| v.as_str())
                .unwrap_or("")
        };
        assert_eq!(get("DISPLAY"), ":7");
        // The order in both lists is what stops a toolkit that can do either from quietly
        // choosing the compatibility layer.
        assert!(get("QT_QPA_PLATFORM").starts_with("wayland"));
        assert!(get("GDK_BACKEND").starts_with("wayland"));
        assert!(get("QT_QPA_PLATFORM").contains("xcb"));
        assert!(get("GDK_BACKEND").contains("x11"));
    }

    // --- a room of this process's own, with an X server ---

    use crate::x_server::{ends, LASTED};
    use smithay::reexports::calloop::EventLoop;
    use smithay::reexports::wayland_server::Display;
    use std::time::{Duration, Instant};
    use x11rb::connection::Connection as _;
    use x11rb::protocol::xproto::{ClientMessageEvent, ConnectionExt as _, CreateWindowAux, EventMask, WindowClass};
    use x11rb::protocol::Event;
    use x11rb::rust_connection::RustConnection;

    /// The room as its loop turns it, with nothing drawn.
    struct Turned {
        event_loop: EventLoop<'static, Runtime>,
        display: Display<Spatiand>,
        runtime: Runtime,
    }

    impl Turned {
        fn new() -> Turned {
            let event_loop = EventLoop::<'static, Runtime>::try_new().expect("an event loop");
            let mut display = Display::<Spatiand>::new().expect("a display");
            let state = Spatiand::new(&mut display, &event_loop.handle());
            let display_handle = display.handle();
            Turned { event_loop, display, runtime: Runtime { state, display_handle } }
        }

        fn until(&mut self, what: &str, mut is: impl FnMut(&Spatiand) -> bool) {
            let end = Instant::now() + Duration::from_secs(20);
            while !is(&self.runtime.state) {
                assert!(Instant::now() < end, "waited for in vain: {what}");
                self.event_loop.dispatch(Some(Duration::from_millis(5)), &mut self.runtime).expect("a turn of the loop");
                self.runtime.state.space.refresh();
                self.runtime.state.settle_keyboard_focus();
                self.display.dispatch_clients(&mut self.runtime.state).expect("the room's dispatch");
                self.display.flush_clients().expect("the room's events sent");
            }
        }

        /// The pointer is at a place in the first window.
        fn points(&mut self) {
            use smithay::wayland::seat::WaylandFocus;
            let state = &mut self.runtime.state;
            let focus = state.space.elements().next().and_then(|w| w.wl_surface()).map(|s| (s.into_owned(), (0.0, 0.0).into()));
            let to = smithay::input::pointer::MotionEvent { location: (20.0, 20.0).into(), serial: smithay::utils::SERIAL_COUNTER.next_serial(), time: 1 };
            let pointer = state.seat.get_pointer().unwrap();
            pointer.motion(state, focus, &to);
            pointer.frame(state);
        }
    }

    fn there_is_an_xwayland() -> bool {
        let there = std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|at| at.join("Xwayland").is_file()));
        if !there {
            eprintln!("no Xwayland here: not tried");
        }
        there
    }

    /// An application that speaks X11 alone, with a window: for as long as this is there.
    fn a_program(number: u32) -> RustConnection {
        let (x, _) = RustConnection::connect(Some(&format!(":{number}"))).expect("the X server");
        let (window, root) = (x.generate_id().unwrap(), x.setup().roots[0].root);
        // And it hears what is done with it.
        let hears = CreateWindowAux::new().event_mask(EventMask::STRUCTURE_NOTIFY);
        x.create_window(0, window, root, 0, 0, 200, 100, 0, WindowClass::INPUT_OUTPUT, 0, &hears).unwrap();
        x.map_window(window).unwrap();
        x.flush().unwrap();
        x
    }

    /// **An X server that ends takes its windows out of the room**, with all the room had of them, and the
    /// next application finds another, which has the clipboard too.
    #[test]
    fn an_x_server_that_has_ended_is_followed_by_another() {
        if !there_is_an_xwayland() {
            return;
        }
        const TEXT: &str = "text/plain;charset=utf-8";
        let mut room = Turned::new();
        let wm = |state: &Spatiand| state.xwm.as_ref().map(|wm| wm.id());
        let focus = |state: &Spatiand| state.seat.get_keyboard().and_then(|keyboard| keyboard.current_focus());
        let first = start(&mut room.runtime.state).expect("a server");
        room.until("the X server is ready", |state| state.xwm.is_some());
        let program = a_program(first);
        room.until("its window is here and has the keyboard", |state| {
            state.space.elements().any(|window| state.layout.id_of(window).is_some()) && focus(state).is_some()
        });
        let id = room.runtime.state.layout.id_of(room.runtime.state.space.elements().next().unwrap()).unwrap();
        // And it has copied something.
        room.runtime.state.clipboard.copied_here(vec![TEXT.into()], true, None);
        let was = wm(&room.runtime.state);
        // It has been here for a while.
        room.runtime.state.x_server.as_mut().unwrap().since -= LASTED;
        ends(first);
        room.until("its window has gone", |state| state.space.elements().next().is_none());
        drop(program);
        assert!(room.runtime.state.departed_windows.contains(&id), "closed as any other");
        assert!(room.runtime.state.x11_pids.is_empty());
        assert_eq!(room.runtime.state.clipboard.describe(), "nobody");
        room.until("nor has it the keyboard", |state| focus(state).is_none());
        // What is copied before the next one is there can be pasted there.
        room.runtime.state.clipboard.copied_here(vec![TEXT.into()], false, None);
        room.until("another is ready", |state| wm(state) != was);
        let second = room.runtime.state.x11_display.expect("another");
        assert_eq!(room.runtime.state.x_server.as_ref().map(|x| x.number), Some(second));
        let program = a_program(second);
        room.until("the next program's window", |state| state.space.elements().any(|window| state.layout.id_of(window).is_some()));
        let clipboard = program.intern_atom(false, b"CLIPBOARD").unwrap().reply().unwrap().atom;
        assert_ne!(program.get_selection_owner(clipboard).unwrap().reply().unwrap().owner, x11rb::NONE, "the clipboard is offered there");
        // And one that did not last is the last.
        ends(second);
        room.until("that has gone too", |state| state.space.elements().next().is_none() && state.x11_display.is_none());
        assert!(room.runtime.state.x_server.is_none());
    }

    /// A program that has copied something: it owns the clipboard, and hands over what it is asked for.
    struct Copier {
        x: RustConnection,
        window: u32,
        clipboard: u32,
        forms: Vec<(u32, &'static str)>,
    }

    impl Copier {
        fn new(number: u32, forms: &[(&'static str, &'static str)]) -> Copier {
            let (x, _) = RustConnection::connect(Some(&format!(":{number}"))).expect("the X server");
            let (window, root) = (x.generate_id().unwrap(), x.setup().roots[0].root);
            x.create_window(0, window, root, 0, 0, 1, 1, 0, WindowClass::INPUT_OUTPUT, 0, &CreateWindowAux::new()).unwrap();
            let atom = |name: &str| x.intern_atom(false, name.as_bytes()).unwrap().reply().unwrap().atom;
            let (clipboard, forms) = (atom("CLIPBOARD"), forms.iter().map(|(form, what)| (atom(form), *what)).collect());
            x.set_selection_owner(window, clipboard, x11rb::CURRENT_TIME).unwrap();
            x.flush().unwrap();
            Copier { x, window, clipboard, forms }
        }

        fn answers(&self) {
            use x11rb::protocol::xproto::{AtomEnum, PropMode, SelectionNotifyEvent};
            use x11rb::wrapper::ConnectionExt as _;
            while let Ok(Some(event)) = self.x.poll_for_event() {
                let Event::SelectionRequest(asked) = event else { continue };
                let given = self.forms.iter().find(|(form, _)| *form == asked.target);
                match given {
                    Some((form, what)) => self.x.change_property8(PropMode::REPLACE, asked.requestor, asked.property, *form, what.as_bytes()).unwrap(),
                    None => {
                        let forms: Vec<u32> = self.forms.iter().map(|(form, _)| *form).collect();
                        self.x.change_property32(PropMode::REPLACE, asked.requestor, asked.property, AtomEnum::ATOM, &forms).unwrap()
                    }
                };
                let told = SelectionNotifyEvent { response_type: 31, sequence: 0, time: asked.time, requestor: asked.requestor, selection: asked.selection, target: asked.target, property: asked.property };
                self.x.send_event(false, asked.requestor, EventMask::NO_EVENT, told).unwrap();
                self.x.flush().unwrap();
            }
        }
    }

    use spatiand_stream::control::Clipboard as Wire;

    thread_local! {
        /// What a host has been told of the clipboard.
        static HEARD: std::cell::RefCell<Vec<Wire>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    impl Turned {
        /// The same, with what a frame does about the clipboard, joined as a host's is ([`HEARD`]).
        fn exchanges(&mut self, what: &str, copier: Option<&Copier>, is: impl Fn(&Spatiand) -> bool) {
            let end = Instant::now() + Duration::from_secs(20);
            while !is(&self.runtime.state) {
                assert!(Instant::now() < end, "waited for in vain: {what}: {}, told {:?}", self.runtime.state.clipboard.describe(), HEARD.take());
                let mut remotes = crate::remote::Remotes::default();
                let say = |what| HEARD.with_borrow_mut(|heard| heard.push(what));
                remotes.local_clipboard = Some(crate::remote::LocalClipboard { name: "a host", take: Vec::new, say });
                crate::clipboard::exchange(&mut remotes, &mut self.runtime.state);
                let turn = Instant::now();
                self.until("a moment", |_| {
                    copier.iter().for_each(|copier| copier.answers());
                    turn.elapsed() > Duration::from_millis(5)
                });
            }
        }

        fn pastes(&mut self, form: &str) -> String {
            use std::io::Read;
            let (mut read, write) = std::io::pipe().unwrap();
            let state = &mut self.runtime.state;
            let _ = state.clipboard.paste_here(form.into(), write.into(), &state.seat, state.xwm.as_mut(), &state.loop_handle);
            let mut text = String::new();
            read.read_to_string(&mut text).unwrap();
            text
        }
    }

    /// **The text an X11 application copied outlives it**, as a Wayland one's does: on this computer and for the hosts. Not one
    /// it takes back, nor a password.
    #[test]
    fn what_an_x11_application_copied_is_pasted_after_it_has_gone() {
        if !there_is_an_xwayland() {
            return;
        }
        const TEXT: &str = "text/plain;charset=utf-8";
        const COPIED: (&str, &str) = ("UTF8_STRING", "a path worth keeping");
        const PICTURE: (&str, &str) = ("image/png", "not one");
        let mut room = Turned::new();
        let number = start(&mut room.runtime.state).expect("a server");
        room.until("the X server is ready", |state| state.xwm.is_some());
        let told = |is: &dyn Fn(&Wire) -> bool| HEARD.with_borrow(|heard| heard.iter().any(is));
        let with_text = |said: &Wire| matches!(said, Wire::Offer { text: Some(text), .. } if text == COPIED.1);
        let (asks, _) = RustConnection::connect(Some(&format!(":{number}"))).unwrap();
        let owner = |clipboard| asks.get_selection_owner(clipboard).unwrap().reply().unwrap().owner;

        // It closes its window and goes on; or it is ended as it stands.
        for closes in [true, false] {
            HEARD.take();
        let copier = Copier::new(number, &[COPIED, PICTURE]);
            room.exchanges("the hosts are told of it", Some(&copier), |_| told(&with_text));
            assert!(room.runtime.state.clipboard.describe().starts_with("x11"));
            HEARD.take();
            let clipboard = copier.clipboard;
            let _stays = if closes {
                copier.x.destroy_window(copier.window).unwrap();
                copier.x.flush().unwrap();
                Some(copier)
            } else {
                drop(copier);
                None
            };
            room.exchanges("it has gone", None, |state| !state.clipboard.describe().starts_with("x11"));
            assert_eq!(room.runtime.state.clipboard.describe(), "kept text", "it closes its window: {closes}");
            assert_eq!(room.pastes(TEXT), COPIED.1);
            assert_eq!(room.pastes("UTF8_STRING"), COPIED.1, "under every name text has");
            // The hosts hear what is left of it, and another X11 application is offered it.
            room.exchanges("the hosts are told what is left", None, |_| told(&with_text));
            assert!(!told(&|said| matches!(said, Wire::Offer { mime_types, .. } if mime_types.contains(&PICTURE.0.to_string()))));
            room.exchanges("X11 is offered it", None, |_| owner(clipboard) != x11rb::NONE);
        }

        // One that takes its copy back has meant to.
        HEARD.take();
        let copier = Copier::new(number, &[COPIED]);
        room.exchanges("the hosts are told of it", Some(&copier), |_| told(&with_text));
        copier.x.set_selection_owner(x11rb::NONE, copier.clipboard, x11rb::CURRENT_TIME).unwrap();
        copier.x.flush().unwrap();
        room.exchanges("it has let go of it", Some(&copier), |state| !state.clipboard.describe().starts_with("x11"));
        assert_eq!(room.runtime.state.clipboard.describe(), "nobody");

        // And a password goes with its application.
        HEARD.take();
        let copier = Copier::new(number, &[COPIED, (spatiand_stream::clipboard::PASSWORD_HINT, "secret")]);
        room.exchanges("the hosts are told of it", Some(&copier), |_| told(&|said| matches!(said, Wire::Offer { text: None, .. })));
        drop(copier);
        room.exchanges("it has gone", None, |state| !state.clipboard.describe().starts_with("x11"));
        assert_eq!(room.runtime.state.clipboard.describe(), "nobody");

        // The server ends, and its applications with it.
        HEARD.take();
        let copier = Copier::new(number, &[COPIED]);
        room.exchanges("the hosts are told of it", Some(&copier), |_| told(&with_text));
        ends(number);
        room.exchanges("they have gone", None, |state| !state.clipboard.describe().starts_with("x11"));
        assert_eq!(room.runtime.state.clipboard.describe(), "kept text");
        assert_eq!(room.pastes(TEXT), COPIED.1);
    }

    /// **A paste that waits for an application of a server that has ended is over**: who pastes reads the
    /// end of it, and does not wait for good.
    #[test]
    fn a_paste_from_an_x_server_that_has_ended_is_over() {
        if !there_is_an_xwayland() {
            return;
        }
        use std::io::Read;
        let mut room = Turned::new();
        let number = start(&mut room.runtime.state).expect("a server");
        room.until("the X server is ready", |state| state.xwm.is_some());
        // It has the clipboard, and never answers.
        let program = a_program(number);
        let (window, root) = (program.generate_id().unwrap(), program.setup().roots[0].root);
        program.create_window(0, window, root, 0, 0, 1, 1, 0, WindowClass::INPUT_OUTPUT, 0, &CreateWindowAux::new()).unwrap();
        let clipboard = program.intern_atom(false, b"CLIPBOARD").unwrap().reply().unwrap().atom;
        program.set_selection_owner(window, clipboard, x11rb::CURRENT_TIME).unwrap();
        program.flush().unwrap();
        let (read, write) = std::os::unix::net::UnixStream::pair().unwrap();
        read.set_nonblocking(true).unwrap();
        let state = &mut room.runtime.state;
        let target = smithay::wayland::selection::SelectionTarget::Clipboard;
        state.xwm.as_mut().unwrap().send_selection(target, "text/plain".into(), write.into(), state.loop_handle.clone()).unwrap();
        ends(number);
        room.until("the paste is over", |_| matches!((&read).read(&mut [0]), Ok(0)));
    }

    /// A button held in a window whose X server ends is let go of, and the next server's windows are
    /// pointed at and pressed as any.
    #[test]
    fn a_button_held_as_the_x_server_ends_does_not_keep_the_pointer() {
        if !there_is_an_xwayland() {
            return;
        }
        use smithay::input::pointer::ButtonEvent;
        use smithay::utils::SERIAL_COUNTER;
        use x11rb::protocol::xproto::EventMask;
        let button = |room: &mut Turned, pressed: bool| {
            let state = &mut room.runtime.state;
            let pointer = state.seat.get_pointer().unwrap();
            let to = if pressed { smithay::backend::input::ButtonState::Pressed } else { smithay::backend::input::ButtonState::Released };
            pointer.button(state, &ButtonEvent { serial: SERIAL_COUNTER.next_serial(), time: 2, button: 0x110, state: to });
            pointer.frame(state);
        };
        let mut room = Turned::new();
        let first = start(&mut room.runtime.state).expect("a server");
        room.until("ready", |state| state.xwm.is_some());
        let program = a_program(first);
        let placed = |state: &Spatiand| state.space.elements().any(|w| state.layout.id_of(w).is_some());
        room.until("its window", placed);
        room.points();
        button(&mut room, true);
        assert!(room.runtime.state.seat.get_pointer().unwrap().is_grabbed());
        let was = room.runtime.state.xwm.as_ref().map(|wm| wm.id());
        room.runtime.state.x_server.as_mut().unwrap().since -= LASTED;
        ends(first);
        room.until("another", |state| state.xwm.as_ref().map(|wm| wm.id()) != was);
        drop(program);
        let second = room.runtime.state.x11_display.unwrap();
        // A window that hears presses.
        let (x, _) = RustConnection::connect(Some(&format!(":{second}"))).unwrap();
        let (window, root) = (x.generate_id().unwrap(), x.setup().roots[0].root);
        x.create_window(0, window, root, 0, 0, 200, 100, 0, WindowClass::INPUT_OUTPUT, 0, &CreateWindowAux::new().event_mask(EventMask::BUTTON_PRESS)).unwrap();
        x.map_window(window).unwrap();
        x.flush().unwrap();
        room.until("the next window", placed);
        room.points();
        button(&mut room, false);
        assert!(!room.runtime.state.seat.get_pointer().unwrap().is_grabbed());
        room.points();
        button(&mut room, true);
        room.until("the press is heard", |_| matches!(x.poll_for_event().unwrap(), Some(x11rb::protocol::Event::ButtonPress(_))));
    }

    /// **Every notch of a wheel counts in an X11 application**, and the first one too where the pointer has just come, or has
    /// just pressed something: what it said of the wheel before is forgotten then by GTK 3 and by Chromium.
    #[test]
    fn the_first_notch_of_a_wheel_counts_in_an_x11_application() {
        if !there_is_an_xwayland() {
            return;
        }
        let mut room = Turned::new();
        let number = start(&mut room.runtime.state).expect("a server");
        room.until("the X server is ready", |state| state.xwm.is_some());
        let mut window = crate::x_server::counts::Counts::new(number);
        room.until("its window", |state| state.space.elements().any(|w| state.layout.id_of(w).is_some()));
        let mut pointers = crate::pointer::PointerState::default();
        room.points();
        for _ in 0..3 {
            pointers.scroll(&mut room.runtime.state, 0.0, 15.0, 2);
        }
        // (By the length alone, which is all that the room says here, fifteen is a notch and a half to X.)
        // (Where it is waited for in vain, what it was told and made of it is to be read.)
        let mut said = None;
        let mut counted = |window: &mut crate::x_server::counts::Counts, all: f64| {
            let has = (window.read(), window.told);
            if said.replace(has) != Some(has) {
                eprintln!("{} notches of {all}, told {} times", has.0, has.1);
            }
            has.0 == all
        };
        room.until("all three turns as the pointer has come", |_| counted(&mut window, 4.5));
        assert_eq!(window.told, 4, "where to count from once, and not in the midst of a scroll");
        for pressed in [true, false] {
            pointers.button(&mut room.runtime.state, crate::pointer::BTN_LEFT, pressed, 3);
        }
        pointers.scroll(&mut room.runtime.state, 0.0, 15.0, 4);
        room.until("and one after a press", |_| counted(&mut window, 6.0));
    }

    /// **A room left without an X server gets one with the next application that is started**: two ends
    /// within ten seconds were the end of X11 until the room was restarted.
    #[test]
    fn a_room_left_without_an_x_server_has_one_for_the_next_application() {
        if !there_is_an_xwayland() {
            return;
        }
        let mut room = Turned::new();
        assert_eq!(for_an_application(&mut room.runtime.state), None, "a room that starts none is not given one");
        let first = start(&mut room.runtime.state).expect("a server");
        room.until("the X server is ready", |state| state.xwm.is_some());
        assert_eq!(for_an_application(&mut room.runtime.state), Some(first), "the one there is");
        ends(first);
        room.until("it is known to have ended", |state| state.x_server.is_none());
        assert_eq!(for_an_application(&mut room.runtime.state), None, "not over and over");
        *room.runtime.state.x_server_tried.as_mut().unwrap() -= LASTED;
        let was = room.runtime.state.xwm.as_ref().map(|wm| wm.id());
        let second = for_an_application(&mut room.runtime.state).expect("another");
        assert_eq!(room.runtime.state.x11_display, Some(second));
        room.until("it is ready", |state| state.xwm.as_ref().map(|wm| wm.id()) != was);
        let _program = a_program(second);
        room.until("the application's window", |state| state.space.elements().next().is_some());
    }

    /// **Of two changes close together the last is told last**, however long the first takes to tell; one
    /// overtaken meanwhile is not told; and once it is let go nothing more is.
    #[test]
    fn changes_of_the_number_are_told_in_their_order() {
        let told = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let (began, begins) = std::sync::mpsc::channel();
        let (go, goes) = std::sync::mpsc::channel::<()>();
        let goes = std::sync::Mutex::new(goes);
        let teller = Teller::start_with({
            let told = told.clone();
            move |number| {
                let _ = began.send(());
                if number == Some(4) {
                    let _ = goes.lock().unwrap().recv_timeout(std::time::Duration::from_secs(20));
                }
                told.lock().unwrap().push(number);
            }
        })
        .unwrap();
        teller.tell(Some(4));
        begins.recv_timeout(std::time::Duration::from_secs(20)).expect("the first is being told");
        teller.tell(None);
        teller.tell(Some(5));
        go.send(()).unwrap();
        drop(teller);
        assert_eq!(*told.lock().unwrap(), [Some(4), Some(5)]);
    }

    /// **The session's services are told another server's number**, and that there is none any more, where
    /// they were told the first.
    #[test]
    fn the_sessions_services_are_told_another_number() {
        use std::os::unix::fs::PermissionsExt;
        if cfg!(target_os = "macos") {
            return;
        }
        let place = std::env::temp_dir().join(format!("room-told-x-{}", std::process::id()));
        std::fs::create_dir_all(&place).unwrap();
        for name in ["dbus-update-activation-environment", "systemctl"] {
            let program = place.join(name);
            std::fs::write(&program, format!("#!/bin/sh\necho \"$@\" >> {}/told\n", place.display())).unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path = std::env::join_paths([place.clone(), "/usr/bin".into(), "/bin".into()]).unwrap();
        let ran = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "--ignored", "xwayland::tests::with_services_that_write_down_what_they_are_told"])
            .env("PATH", path)
            .env("ROOM_TOLD", place.join("told"))
            .output();
        let _ = std::fs::remove_dir_all(&place);
        let ran = ran.unwrap();
        let said = String::from_utf8_lossy(&ran.stdout);
        assert!(ran.status.success() && said.contains("1 passed"), "{said}");
    }

    #[test]
    #[ignore = "run by the one before it, with services of its own"]
    fn with_services_that_write_down_what_they_are_told() {
        // Without it these would be the session's own services.
        let Some(told) = std::env::var_os("ROOM_TOLD") else { return };
        let told = || std::fs::read_to_string(&told).unwrap_or_default();
        let mut room = Turned::new();
        room.runtime.state.x11_display = Some(3);
        room.runtime.state.x11_display_is(Some(4));
        room.runtime.state.x11_display_told = Teller::start();
        room.runtime.state.x11_display_is(Some(4));
        room.runtime.state.x11_display_is(Some(5));
        room.until("the new number is told", |_| told() == "--systemd DISPLAY=:5\n");
        room.runtime.state.x11_display_is(None);
        room.until("that there is none is told", |_| told() == "--systemd DISPLAY=:5\n--user unset-environment DISPLAY\n");
    }

    /// **A game that asks to fill the screen is told what size that is**: an SDL 2 one takes itself to be
    /// as large as the screen, and believes a size that is not the one it was told last, and no other.
    #[test]
    fn a_window_that_fills_the_screen_hears_its_size_anew() {
        if !there_is_an_xwayland() {
            return;
        }
        let mut room = Turned::new();
        let number = start(&mut room.runtime.state).expect("a server");
        room.until("the X server is ready", |state| state.xwm.is_some());
        let game = a_program(number);
        room.until("the game is here", |state| state.space.elements().any(|window| state.layout.id_of(window).is_some()));
        let window = room.runtime.state.space.elements().next().unwrap().x11_surface().cloned().expect("an X11 window");
        let atom = |name: &[u8]| game.intern_atom(false, name).unwrap().reply().unwrap().atom;
        let (state, full) = (atom(b"_NET_WM_STATE"), atom(b"_NET_WM_STATE_FULLSCREEN"));
        // What it was told as it opened.
        while game.poll_for_event().unwrap().is_some() {}
        // Asked for as every program asks: by a message to the window manager (1: to have it).
        let asks = ClientMessageEvent::new(32, window.window_id(), state, [1, full, 0, 1, 0]);
        let to = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
        game.send_event(false, game.setup().roots[0].root, to, asks).unwrap();
        game.flush().unwrap();
        room.until("it fills the screen", |_| window.is_fullscreen());
        // (Waited for: the X server hears the room and the game in whatever order it comes to them, so an
        // answer to the game says nothing of what the room has said before it.)
        let told = std::cell::RefCell::new(Vec::new());
        room.until("it is told another size, and then its own", |_| {
            let mut told = told.borrow_mut();
            while let Some(event) = game.poll_for_event().unwrap() {
                if let Event::ConfigureNotify(size) = event {
                    told.push((size.width, size.height));
                }
            }
            told.iter().any(|size| *size != (200, 100)) && told.last() == Some(&(200, 100))
        });
        assert_eq!(window.geometry().size, (200, 100).into());
    }

    /// **A question answered with Enter does not leave Enter down in the X server**: its window is gone at
    /// the press, and the key comes up when a Wayland window has the keyboard already, or nobody yet.
    #[test]
    fn a_key_whose_x11_window_has_closed_comes_up_in_the_x_server() {
        if !there_is_an_xwayland() {
            return;
        }
        const ENTER: u32 = 28;
        let mut room = Turned::new();
        let number = start(&mut room.runtime.state).expect("a server");
        room.until("the X server is ready", |state| state.xwm.is_some());
        // A Wayland window, which is behind the question.
        let mut behind = crate::state::away_tests::Client::joining(&room.runtime.display_handle);
        fn turns(room: &mut Turned, client: &mut crate::state::away_tests::Client) {
            for _ in 0..4 {
                client.connection.flush().unwrap();
                room.display.dispatch_clients(&mut room.runtime.state).unwrap();
                room.display.flush_clients().unwrap();
                if let Some(guard) = client.queue.prepare_read() {
                    let _ = guard.read();
                }
                client.queue.dispatch_pending(&mut client.seen).unwrap();
            }
        }
        turns(&mut room, &mut behind);
        let (surface, _xdg, _toplevel) = behind.toplevel(6);
        surface.commit();
        turns(&mut room, &mut behind);
        behind.draw(&surface);
        turns(&mut room, &mut behind);
        assert_eq!(room.runtime.state.space.elements().count(), 1);

        // Another program, which asks what is down. It has no window.
        let (asks, _) = RustConnection::connect(Some(&format!(":{number}"))).unwrap();
        let is_down = || {
            let keys = asks.query_keymap().unwrap().reply().unwrap().keys;
            keys[(ENTER as usize + 8) / 8] >> ((ENTER + 8) % 8) & 1 == 1
        };
        let comes = |room: &mut Turned, down: bool, when: &str| {
            let end = Instant::now() + Duration::from_secs(5);
            while is_down() != down {
                assert!(Instant::now() < end, "{when}: Enter is {}", if down { "never down" } else { "down still" });
                let turn = Instant::now();
                room.until("a moment", |_| turn.elapsed() > Duration::from_millis(10));
            }
        };
        let enter = |room: &mut Turned, down: bool| {
            use smithay::backend::input::KeyState;
            let state = &mut room.runtime.state;
            let keyboard = state.seat.get_keyboard().unwrap();
            let to = if down { KeyState::Pressed } else { KeyState::Released };
            keyboard.input::<(), _>(state, (ENTER + 8).into(), to, smithay::utils::SERIAL_COUNTER.next_serial(), 0, |_, _, _| {
                smithay::input::keyboard::FilterResult::Forward
            });
        };
        let on_x11 = |state: &Spatiand| matches!(state.seat.get_keyboard().and_then(|k| k.current_focus()), Some(crate::state::KeyboardFocus::X11(_)));

        for at_once in [false, true] {
            let when = if at_once { "let go of before the keyboard went on" } else { "let go of on the Wayland window" };
            let question = a_program(number);
            room.until("the question has the keyboard", on_x11);
            enter(&mut room, true);
            comes(&mut room, true, when);
            drop(question);
            if at_once {
                // Not a turn of the room's between: only what the X server says is heard.
                let end = Instant::now() + Duration::from_secs(5);
                while room.runtime.state.space.elements().count() > 1 {
                    assert!(Instant::now() < end, "the question stays");
                    room.event_loop.dispatch(Some(Duration::from_millis(5)), &mut room.runtime).unwrap();
                }
                enter(&mut room, false);
            } else {
                room.until("the Wayland window has the keyboard", |state| state.space.elements().count() == 1 && !on_x11(state));
                enter(&mut room, false);
            }
            comes(&mut room, false, when);
        }
    }

    /// **One that ends before it is ready** is not named to anybody: nothing is behind that number.
    #[test]
    fn an_x_server_that_never_comes_is_not_named() {
        use std::os::unix::fs::PermissionsExt;
        if cfg!(target_os = "macos") {
            return;
        }
        let place = std::env::temp_dir().join(format!("room-no-x-{}", std::process::id()));
        std::fs::create_dir_all(&place).unwrap();
        let program = place.join("Xwayland");
        std::fs::write(&program, "#!/bin/sh\nexit 1\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        // The search path is all of a program's, so this one's is another program's: this test, again.
        let path = std::env::join_paths([place.clone(), "/usr/bin".into(), "/bin".into()]).unwrap();
        let ran = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "--ignored", "xwayland::tests::with_an_x_server_that_ends_at_once"])
            .env("PATH", path)
            .output();
        let _ = std::fs::remove_dir_all(&place);
        let ran = ran.unwrap();
        let said = String::from_utf8_lossy(&ran.stdout);
        assert!(ran.status.success() && said.contains("1 passed"), "{said}");
    }

    #[test]
    #[ignore = "run by the one before it, with its own search path"]
    fn with_an_x_server_that_ends_at_once() {
        let mut room = Turned::new();
        assert!(start(&mut room.runtime.state).is_some(), "it was found");
        room.until("it is known to have failed", |state| state.x11_display.is_none() && state.x_server.is_none());
    }
}
