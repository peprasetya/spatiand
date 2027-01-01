//! Windows from applications that only speak X11.
//!
//! Firestorm is the reason this exists on the host: its Linux build draws through GLX, and
//! offered only Wayland it opened an SDL window there and crashed setting up OpenGL — "We're
//! not running under X11? Wild." Most games through Proton and Wine are X11 too. So the host
//! runs an XWayland of its own, with a window manager, and an X11 window becomes a
//! [`smithay::desktop::Window`] tracked and streamed like any other.
//!
//! This is Spatiand's own `xwayland.rs`, cut down to what a headless host needs: there is no
//! room to place windows in, so X11's requests for a size are granted, requests for a position
//! are answered at the origin, and everything else — the lessons in `docs/x11.md` — applies
//! unchanged. Override-redirect windows (X11's menus, dropdowns and tooltips) are drawn into
//! the window they belong to; see [`crate::menus`].

use smithay::wayland::selection::SelectionTarget;
use smithay::utils::{Logical, Rectangle};
use smithay::wayland::xwayland_shell::{XWaylandShellHandler, XWaylandShellState};
use smithay::xwayland::xwm::{Reorder, ResizeEdge, XwmId};
use smithay::xwayland::{X11Surface, X11Wm, XwmHandler};

use crate::state::Host;

/// The size an X11 window is told it has when it asks for nothing better.
const DEFAULT_SIZE: (i32, i32) = (1280, 800);

/// The host's X server, for as long as this is there ([`crate::x_server`], the room's file too).
pub type Running = crate::x_server::Running<Host>;

/// Start an X server for the host's applications: it is there until what is returned is dropped.
pub fn start(
    display_handle: &smithay::reexports::wayland_server::DisplayHandle,
    loop_handle: &smithay::reexports::calloop::LoopHandle<'static, Host>,
) -> Option<Running> {
    crate::x_server::start(display_handle, loop_handle, |host: &mut Host, wm| match wm {
        Some(wm) => {
            host.xwm = Some(wm);
            // What was copied before it was there can be pasted in it.
            host.clipboard.tell_new_x11(host.xwm.as_mut());
        }
        // It never came: a `DISPLAY` that points at nothing is worse than none.
        None => {
            host.x_server = None;
            host.x11_display = None;
        }
    })
}

/// Have an X server for the host's applications, and its number.
pub fn begin(host: &mut Host) {
    host.x_server_tried = Some(std::time::Instant::now());
    host.x_server = start(&host.display_handle, &host.loop_handle);
    host.x11_display = host.x_server.as_ref().map(|x| x.number);
}

/// The X server's number for an application that is being started. Where there is none any more, one is tried again
/// ([`crate::x_server::again`]).
pub fn for_an_application(host: &mut Host) -> Option<u32> {
    if crate::x_server::again(&host.x_server, &mut host.x_server_tried) {
        begin(host);
    }
    host.x11_display
}

impl XWaylandShellHandler for Host {
    fn xwayland_shell_state(&mut self) -> &mut XWaylandShellState {
        &mut self.xwayland_shell_state
    }

    fn surface_associated(
        &mut self,
        _xwm: XwmId,
        _wl_surface: smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
        surface: X11Surface,
    ) {
        // (Which program's, and not what the window is called: that may be a letter's subject.)
        log::info!("X11 window of {:?} has a surface to draw into", surface.class());
        self.x11_has_a_surface(&surface);
    }
}

impl XwmHandler for Host {
    fn xwm_state(&mut self, _xwm: XwmId) -> &mut X11Wm {
        self.xwm.as_mut().expect("the window manager asked for itself")
    }

    fn new_window(&mut self, _xwm: XwmId, _window: X11Surface) {}

    // --- the clipboard, X11's half ---
    //
    // Xwayland bridges nothing by itself: without these an X11 application — Firestorm, Wine,
    // anything under Proton — can neither copy to nor paste from anything else, on this machine
    // or across the link. See `crate::clipboard`.

    /// Yes: an X11 client here may read what the compositor is holding.
    ///
    /// The default is `false`, and the default is why copying in a Wayland application and
    /// pasting into an X11 one did nothing at all.
    fn allow_selection_access(&mut self, _xwm: XwmId, _selection: SelectionTarget) -> bool {
        true
    }

    /// An X11 client copied something.
    fn new_selection(&mut self, _xwm: XwmId, selection: SelectionTarget, mime_types: Vec<String>) {
        if selection != SelectionTarget::Clipboard {
            return;
        }
        // Offered to this compositor's Wayland clients as well as to the session, so that
        // copying in Firestorm and pasting into a Wayland application on the same machine
        // works whether or not a headset is attached.
        smithay::wayland::selection::data_device::set_data_device_selection(
            &self.display_handle,
            &self.seat,
            mime_types.clone(),
            (),
        );
        let Some(out) = self.out.clone() else { return };
        self.clipboard.copied_here_by_x11(
            mime_types,
            self.xwm.as_mut(),
            &self.loop_handle,
            &out,
        );
    }

    /// An X11 client is pasting what the session holds.
    fn send_selection(
        &mut self,
        _xwm: XwmId,
        selection: SelectionTarget,
        mime_type: String,
        fd: std::os::fd::OwnedFd,
    ) {
        if selection != SelectionTarget::Clipboard {
            return;
        }
        // With no session attached there is nobody to ask, but what another application here
        // copied is still pasted: the sender then leads nowhere, and is only used for asking.
        let out = self.out.clone().unwrap_or_else(|| tokio::sync::mpsc::unbounded_channel().0);
        self.clipboard.paste_here(
            mime_type,
            fd,
            &self.seat,
            self.xwm.as_mut(),
            &self.loop_handle,
            &out,
        );
    }

    /// An X11 client that had copied let go of it, or has gone. The Wayland clients here were offered its copy, in
    /// `new_selection` above, and no longer are: they pasted nothing, and were not told that there was nothing.
    fn cleared_selection(&mut self, _xwm: XwmId, selection: SelectionTarget) {
        if selection == SelectionTarget::Clipboard && self.clipboard.let_go_here(true, None) {
            smithay::wayland::selection::data_device::clear_data_device_selection(&self.display_handle, &self.seat);
        }
    }

    fn new_override_redirect_window(&mut self, _xwm: XwmId, _window: X11Surface) {}

    /// Answered, always: an X11 client that asks to be mapped and hears nothing waits for ever.
    fn map_window_request(&mut self, _xwm: XwmId, window: X11Surface) {
        let size = window.geometry().size;
        let size = if size.w > 0 && size.h > 0 {
            size
        } else {
            DEFAULT_SIZE.into()
        };
        if let Err(e) = window.configure(Rectangle::new(self.x11_places.give(&window), size)) {
            log::warn!("could not configure an X11 window: {e}");
        }
        if let Err(e) = window.set_mapped(true) {
            log::warn!("could not map an X11 window: {e}");
            return;
        }
        self.adopt_x11(window);
    }

    fn mapped_override_redirect_window(&mut self, _xwm: XwmId, window: X11Surface) {
        self.adopt_x11_menu(window);
    }

    fn unmapped_window(&mut self, _xwm: XwmId, window: X11Surface) {
        self.forget_x11(&window);
    }

    fn destroyed_window(&mut self, _xwm: XwmId, window: X11Surface) {
        self.forget_x11(&window);
    }

    /// The size is granted and the position is not: where it is on X's screen is for this host to say (`places`).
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
        geometry.loc = crate::places::of(&window);
        if let Err(e) = window.configure(geometry) {
            log::warn!("could not answer an X11 configure request: {e}");
        }
    }

    /// A menu that moved is part of its window's picture, which has therefore changed.
    fn configure_notify(
        &mut self,
        _xwm: XwmId,
        window: X11Surface,
        _geometry: Rectangle<i32, Logical>,
        _above: Option<u32>,
    ) {
        self.x11_menu_moved(&window);
    }

    /// The window keeps the size that the session gave it, and is told it anew ([`crate::x_server::tell_size_anew`]).
    fn fullscreen_request(&mut self, _xwm: XwmId, window: X11Surface) {
        crate::x_server::tell_size_anew(&window, self.x11_places.screen(&window));
        grant(&window, true, X11Surface::set_fullscreen);
    }

    fn unfullscreen_request(&mut self, _xwm: XwmId, window: X11Surface) {
        grant(&window, false, X11Surface::set_fullscreen);
    }

    fn maximize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        grant(&window, true, X11Surface::set_maximized);
    }

    fn unmaximize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        grant(&window, false, X11Surface::set_maximized);
    }

    /// **The X server has ended by itself**, with every application that had a window there. Nobody is left to say
    /// that those have gone, so it is said here -- they stood in the room as they were last drawn, and could not
    /// be closed -- and another server is started, for the next application that speaks only X11.
    fn disconnected(&mut self, xwm: XwmId) {
        let gone: Vec<X11Surface> = self.space.elements().filter_map(|w| w.x11_surface().cloned()).collect();
        log::error!("the X server has ended, and {} window(s) with it", gone.len());
        for window in &gone {
            self.forget_x11(window);
        }
        self.x11_menus.clear();
        // What was copied in one of them cannot be pasted any more.
        self.cleared_selection(xwm, SelectionTarget::Clipboard);
        // (The window manager stays until the next is there: what was being pasted asks for it still.)
        self.x_server_tried = Some(std::time::Instant::now());
        self.x_server = crate::x_server::after(self.x_server.take(), || start(&self.display_handle, &self.loop_handle));
        self.x11_display = self.x_server.as_ref().map(|x| x.number);
    }

    /// Declined: the session moves and resizes windows, not the applications in them.
    fn resize_request(&mut self, _xwm: XwmId, _window: X11Surface, _button: u32, _edge: ResizeEdge) {}

    fn move_request(&mut self, _xwm: XwmId, _window: X11Surface, _button: u32) {}
}

/// Say yes to a state change, and confirm the size: several clients wait for the configure
/// before they redraw.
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
        if let Err(e) = window.configure(Rectangle::new(crate::places::of(window), size)) {
            log::warn!("could not confirm an X11 window's size: {e}");
        }
    }
}

/// What to put in an application's environment so it can reach the X server, while still
/// preferring Wayland where its toolkit can. See Spatiand's `xwayland::client_environment`.
///
/// Where there is none, that is said too: what this host was itself started with may name the X server of the computer's own
/// desktop, and what it starts would open there.
pub fn client_environment(display_number: Option<u32>) -> Vec<(String, String)> {
    vec![
        ("DISPLAY".to_string(), display_number.map(|number| format!(":{number}")).unwrap_or_default()),
        ("QT_QPA_PLATFORM".to_string(), "wayland;xcb".to_string()),
        ("GDK_BACKEND".to_string(), "wayland,x11".to_string()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::played;
    use crate::x_server::LASTED;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    use std::time::{Duration, Instant};

    /// The X server's answer to `QueryKeymap`: whether this key, as X counts them, is down.
    fn is_down(x: &mut UnixStream, key: u8) -> bool {
        x.write_all(&[44, 0, 1, 0]).unwrap();
        loop {
            let mut said = [0u8; 32];
            x.read_exact(&mut said).unwrap();
            // Not an event of its window's: the answer, which is longer by two.
            if said[0] == 1 {
                let mut more = [0u8; 8];
                x.read_exact(&mut more).unwrap();
                return said[8..].iter().chain(&more).nth(key as usize / 8).unwrap() >> (key % 8) & 1 == 1;
            }
        }
    }

    /// An X server with a window in it that lies behind a question, which Enter has been pressed in and which has gone at
    /// that; then `so`, of the question's number, after which Enter is up in the X server too.
    fn answered_with_enter(played: &mut played::Played, so: impl FnOnce(&mut played::Played, spatiand_stream::WindowId)) {
        played.host.x_server = start(&played.host.display_handle.clone(), &played.host.loop_handle.clone());
        played.until("the X server is ready", |host| host.xwm.is_some());
        let number = played.host.x_server.as_ref().expect("a server").number;
        let shown = |host: &Host| host.windows.iter().filter(|window| crate::state::surface_of(&window.window).is_some()).count();
        let others = shown(&played.host);
        let mut behind = a_program(number);
        played.until("the window behind is here", |host| host.windows.len() == others + 1);
        let question = a_program(number);
        played.until("both are", |host| shown(host) == others + 2);
        let id = played.host.windows.last().unwrap().id;
        // The X server reads in its own time what this host has said.
        let mut comes = |played: &mut played::Played, down: bool| {
            let end = Instant::now() + Duration::from_secs(5);
            while is_down(&mut behind, ENTER as u8 + 8) != down {
                assert!(Instant::now() < end, "Enter is {}", if down { "never down" } else { "down still" });
                let turn = Instant::now();
                played.until("a moment", |_| turn.elapsed() > Duration::from_millis(10));
            }
        };
        enter(played, id, true);
        comes(played, true);
        drop(question);
        played.until("the question has gone", |host| host.windows.len() == others + 1);
        so(played, id);
        comes(played, false);
    }

    const ENTER: u32 = 28;

    fn enter(played: &mut played::Played, window: spatiand_stream::WindowId, pressed: bool) {
        crate::input::apply(&mut played.host, window, spatiand_stream::Input::Key { code: ENTER, pressed }, 0);
    }

    fn there_is_an_xwayland() -> bool {
        let there = std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|at| at.join("Xwayland").is_file()));
        if !there {
            eprintln!("no Xwayland here: not tried");
        }
        there
    }

    /// **A question answered with Enter does not leave Enter down**: its window is gone at the press, and the session lets
    /// go of the key as it hears of that.
    #[test]
    fn a_key_whose_window_has_closed_comes_up_in_the_x_server() {
        if there_is_an_xwayland() {
            answered_with_enter(&mut played::a_host(), |played, question| enter(played, question, false));
        }
    }

    /// **Nor where the keyboard goes to a Wayland window meanwhile, or to none here**: the Enter that comes up then is that
    /// window's to hear of, or nobody's, and the X server would have it down until an X11 window is typed into again.
    #[test]
    fn a_key_whose_window_has_closed_comes_up_as_the_keyboard_goes_elsewhere() {
        for to_a_window in [true, false] {
            if there_is_an_xwayland() {
                let mut played = played::a_host();
                let mut client = played.client();
                let (window, _shown) = played.window(&mut client);
                answered_with_enter(&mut played, |played, _| crate::input::focus(&mut played.host, to_a_window.then_some(window)));
            }
        }
    }

    /// **A game that fills the screen is told what size that is**: an SDL 2 one believes a size that is not the one it was
    /// told last, and no other.
    #[test]
    fn a_window_that_fills_the_screen_hears_its_size_anew() {
        if !there_is_an_xwayland() {
            return;
        }
        let mut played = played::a_host();
        played.host.x_server = start(&played.host.display_handle.clone(), &played.host.loop_handle.clone());
        played.until("the X server is ready", |host| host.xwm.is_some());
        let number = played.host.x_server.as_ref().expect("a server").number;
        let mut game = a_program(number);
        played.until("the game is here", |host| host.windows.first().is_some_and(|window| crate::state::surface_of(&window.window).is_some()));
        let window = played.host.windows[0].window.x11_surface().cloned().expect("an X11 window");
        let xwm = window.xwm_id().expect("its window manager");
        // What it was told as it opened.
        let _ = is_down(&mut game, 8);
        played.host.fullscreen_request(xwm, window.clone());
        assert!(window.is_fullscreen());
        let end = Instant::now() + Duration::from_secs(5);
        let mut told = Vec::new();
        while told.last() != Some(&(200, 100)) || told.len() < 2 {
            assert!(Instant::now() < end, "it was told {told:?}");
            let mut said = [0u8; 32];
            game.read_exact(&mut said).unwrap_or_else(|e| panic!("{e}: it was told {told:?}"));
            if said[0] & 0x7f == 22 {
                told.push((u16::from_le_bytes([said[20], said[21]]), u16::from_le_bytes([said[22], said[23]])));
            }
        }
        assert_ne!(told[0], (200, 100));
        assert_eq!(window.geometry().size, (200, 100).into());
    }

    /// **What is pressed in one window is nowhere in another**: a program whose menu is open is told of every press, and goes
    /// by where on X's screen it was. Each window has a place of its own there, which the next has once it is free, and a
    /// screen there, for as long as there is a window.
    #[test]
    fn a_press_in_one_window_is_not_where_another_is() {
        if !there_is_an_xwayland() {
            return;
        }
        let mut played = played::a_host();
        played.host.x_server = start(&played.host.display_handle.clone(), &played.host.loop_handle.clone());
        played.until("the X server is ready", |host| host.xwm.is_some());
        let number = played.host.x_server.as_ref().expect("a server").number;
        let drawn = |host: &Host| host.windows.iter().filter(|window| crate::state::surface_of(&window.window).is_some()).count();
        let (mut menu, window, root) = a_program_of(number);
        played.until("the one with the menu is here", |host| drawn(host) == 1);
        let other = a_program(number);
        played.until("the other is here", |host| drawn(host) == 2);
        // What it asks for, and the first thing of this kind that it is told after.
        let mut tells = |asks: &[u8], kind: u8| {
            menu.write_all(asks).unwrap();
            loop {
                let mut said = [0u8; 32];
                menu.read_exact(&mut said).unwrap();
                if said[0] & 0x7f == kind {
                    break move |i: usize| i16::from_le_bytes([said[i], said[i + 1]]);
                }
            }
        };
        // The X server reads in its own time what this host has said.
        let moment = |played: &mut played::Played| {
            let turn = Instant::now();
            played.until("a moment", |_| turn.elapsed() > Duration::from_millis(10));
        };
        // X's screen is as large as it takes for a screen each (GetGeometry of its root).
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            let root = tells(&[&[14u8, 0, 2, 0][..], &root.to_le_bytes()].concat(), 1);
            if (root(16), root(18)) == (4096 + 1280, 800) {
                break;
            }
            assert!(Instant::now() < end, "X's screen is {}x{}", root(16), root(18));
            moment(&mut played);
        }
        assert_eq!(played.host.x11_places.count(), 2);
        // GrabPointer: it is told of every press.
        let has_it = tells(&[&[26u8, 1, 6, 0][..], &window.to_le_bytes(), &[4, 0, 1, 1], &[0; 12]].concat(), 1);
        assert_eq!(has_it(0) >> 8, 0);
        let pressed = played.host.windows[1].id;
        crate::input::apply(&mut played.host, pressed, spatiand_stream::Input::Motion { x: 30.0, y: 40.0 }, 0);
        for down in [true, false] {
            crate::input::apply(&mut played.host, pressed, spatiand_stream::Input::Button { button: 0x110, pressed: down }, 1);
        }
        moment(&mut played);
        let press = tells(&[], 4);
        assert_eq!((press(20), press(22)), (4096 + 30, 40), "where in the other window it was, and nowhere in its own");
        // One that fills the screen has the corner, where a game takes itself to be.
        let places = |host: &Host| -> Vec<_> { host.windows.iter().filter_map(|window| Some(window.window.x11_surface()?.geometry().loc)).collect() };
        let full = played.host.windows[1].window.x11_surface().cloned().expect("an X11 window");
        played.host.fullscreen_request(full.xwm_id().expect("its window manager"), full.clone());
        played.host.fit_screen_to_windows();
        assert_eq!(places(&played.host), [(4096, 0).into(), (0, 0).into()]);
        // And keeps it.
        played.host.unfullscreen_request(full.xwm_id().expect("its window manager"), full);
        played.host.fit_screen_to_windows();
        assert_eq!(places(&played.host), [(4096, 0).into(), (0, 0).into()]);
        // The first closes, and another has its place; then all do.
        drop(menu);
        played.until("the one with the menu is gone", |host| host.windows.len() == 1);
        let third = a_program(number);
        played.until("a third is here", |host| host.windows.len() == 2);
        assert_eq!(places(&played.host), [(0, 0).into(), (4096, 0).into()]);
        assert_eq!(played.host.x11_places.count(), 2);
        drop((other, third));
        played.until("no window is left", |host| host.windows.is_empty());
        assert_eq!(played.host.x11_places.count(), 1);
    }

    /// **Every notch of the wheel counts in an X11 application**, and the first one too where the pointer has just come, or has
    /// just pressed something: what it said of the wheel before is forgotten then by GTK 3 and by Chromium.
    #[test]
    fn the_first_notch_of_a_wheel_counts_in_an_x11_application() {
        if !there_is_an_xwayland() {
            return;
        }
        let mut played = played::a_host();
        played.host.x_server = start(&played.host.display_handle.clone(), &played.host.loop_handle.clone());
        played.until("the X server is ready", |host| host.xwm.is_some());
        let mut window = crate::x_server::counts::Counts::new(played.host.x_server.as_ref().expect("a server").number);
        played.until("its window is here", |host| host.windows.first().is_some_and(|window| crate::state::surface_of(&window.window).is_some()));
        let id = played.host.windows[0].id;
        let mut all = 0.0;
        let mut turns = |played: &mut played::Played, when: &str, first: &[spatiand_stream::Input], notches: u32| {
            let notch = spatiand_stream::Input::Scroll { horizontal: 0.0, vertical: 15.0 };
            for input in first.iter().cloned().chain((0..notches).map(|_| notch.clone())) {
                crate::input::apply(&mut played.host, id, input, 0);
            }
            all += notches as f64;
            played.until(when, |_| window.read() == all);
            window.told
        };
        let comes = spatiand_stream::Input::Motion { x: 30.0, y: 40.0 };
        let moves = spatiand_stream::Input::Motion { x: 32.0, y: 41.0 };
        let button = |pressed| spatiand_stream::Input::Button { button: 0x110, pressed };
        let told = turns(&mut played, "three notches as the pointer has come", &[comes.clone()], 3);
        // It is told where to count from once, and not in the midst of a scroll, whose end that would be.
        assert_eq!(told, 4);
        assert_eq!(turns(&mut played, "one more where it is, and one as it has moved", &[moves], 2), 6);
        turns(&mut played, "one after a press", &[button(true), button(false)], 1);
        turns(&mut played, "and as it comes again", &[spatiand_stream::Input::Leave, comes], 1);
    }

    /// An application that speaks X11 alone, with a window: for as long as this is there.
    fn a_program(number: u32) -> UnixStream {
        a_program_of(number).0
    }

    /// And its window, and the root of the screen that is on.
    fn a_program_of(number: u32) -> (UnixStream, u32, u32) {
        let mut x = UnixStream::connect(format!("/tmp/.X11-unix/X{number}")).expect("the X server");
        x.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        x.write_all(&[b'l', 0, 11, 0, 0, 0, 0, 0, 0, 0, 0, 0]).unwrap();
        let mut head = [0u8; 8];
        x.read_exact(&mut head).unwrap();
        assert_eq!(head[0], 1, "let in");
        let mut body = vec![0u8; u16::from_le_bytes([head[6], head[7]]) as usize * 4];
        x.read_exact(&mut body).unwrap();
        let at = |i: usize| u32::from_le_bytes(body[i..i + 4].try_into().unwrap());
        let window = at(4);
        // Behind the vendor's name and the formats of pictures is the one screen, which begins with its root.
        let vendor = u16::from_le_bytes([body[16], body[17]]) as usize;
        let root = at(32 + vendor.div_ceil(4) * 4 + body[21] as usize * 8);
        let mut says = vec![1u8, 0, 9, 0];
        says.extend(window.to_le_bytes());
        says.extend(root.to_le_bytes());
        for n in [0u16, 0, 200, 100, 0, 1] {
            says.extend(n.to_le_bytes());
        }
        // And it hears what is done with it (StructureNotify).
        says.extend([0, 0, 0, 0, 0, 8, 0, 0, 0, 0, 2, 0]);
        says.extend([8, 0, 2, 0]);
        says.extend(window.to_le_bytes());
        x.write_all(&says).unwrap();
        (x, window, root)
    }

    /// Whether anybody holds the X server's clipboard.
    fn is_something_copied(x: &mut UnixStream) -> bool {
        let mut asked = |question: &[&[u8]]| {
            x.write_all(&question.concat()).unwrap();
            loop {
                let mut said = [0u8; 32];
                x.read_exact(&mut said).unwrap();
                // Not an event of its window's: the answer, no longer than this.
                if said[0] == 1 {
                    break said[8..12].to_vec();
                }
            }
        };
        // InternAtom, and GetSelectionOwner of it.
        let clipboard = asked(&[&[16, 0, 5, 0, 9, 0, 0, 0], b"CLIPBOARD\0\0\0"]);
        asked(&[&[23, 0, 2, 0], &clipboard]) != [0; 4]
    }

    /// An X11 application that has copied these bytes as a PNG and hands them over in parts, as X has it done with what is
    /// large: it says how much there is, and puts each part where the one before it has been taken.
    fn a_program_that_copied(number: u32, bytes: Vec<u8>) {
        use smithay::reexports::x11rb::connection::Connection as _;
        use smithay::reexports::x11rb::protocol::xproto::*;
        use smithay::reexports::x11rb::protocol::Event;
        use smithay::reexports::x11rb::wrapper::ConnectionExt as _;
        use smithay::reexports::x11rb::{connect, COPY_DEPTH_FROM_PARENT, COPY_FROM_PARENT, CURRENT_TIME};
        let (x, _) = connect(Some(&format!(":{number}"))).expect("the X server");
        let atom = |name: &str| x.intern_atom(false, name.as_bytes()).unwrap().reply().unwrap().atom;
        let (clipboard, targets, png, in_parts) = (atom("CLIPBOARD"), atom("TARGETS"), atom("image/png"), atom("INCR"));
        let window = x.generate_id().unwrap();
        let (root, looks) = (x.setup().roots[0].root, CreateWindowAux::new());
        x.create_window(COPY_DEPTH_FROM_PARENT, window, root, 0, 0, 1, 1, 0, WindowClass::INPUT_OUTPUT, COPY_FROM_PARENT, &looks).unwrap();
        x.set_selection_owner(window, clipboard, CURRENT_TIME).unwrap();
        x.flush().unwrap();
        std::thread::spawn(move || {
            let mut parts = bytes.chunks(65536);
            while let Ok(event) = x.wait_for_event() {
                match event {
                    Event::SelectionRequest(asked) => {
                        if asked.target == targets {
                            x.change_property32(PropMode::REPLACE, asked.requestor, asked.property, AtomEnum::ATOM, &[targets, png]).unwrap();
                        } else {
                            let hears = ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE);
                            x.change_window_attributes(asked.requestor, &hears).unwrap();
                            x.change_property32(PropMode::REPLACE, asked.requestor, asked.property, in_parts, &[bytes.len() as u32]).unwrap();
                        }
                        let (response_type, time) = (SELECTION_NOTIFY_EVENT, asked.time);
                        let SelectionRequestEvent { requestor, selection, target, property, .. } = asked;
                        let there = SelectionNotifyEvent { response_type, sequence: 0, time, requestor, selection, target, property };
                        x.send_event(false, requestor, EventMask::NO_EVENT, there).unwrap();
                    }
                    Event::PropertyNotify(taken) if taken.state == Property::DELETE => {
                        // Nothing, at the end, says that it is the end.
                        x.change_property8(PropMode::REPLACE, taken.window, taken.atom, png, parts.next().unwrap_or_default()).unwrap();
                    }
                    _ => {}
                }
                x.flush().unwrap();
            }
        });
    }

    /// **A large picture copied in an X11 application is pasted as it was copied.** How large it is, which X has said before
    /// the parts of it, was taken for the first of them: four bytes before the picture, which nothing knew for one then.
    #[test]
    fn a_large_picture_of_an_x11_application_is_the_sessions_to_paste() {
        if !there_is_an_xwayland() {
            return;
        }
        let mut played = played::a_host();
        played.host.x_server = start(&played.host.display_handle.clone(), &played.host.loop_handle.clone());
        played.until("the X server is ready", |host| host.xwm.is_some());
        let (out, mut said) = tokio::sync::mpsc::unbounded_channel();
        played.host.out = Some(out.clone());
        let picture: Vec<u8> = (0..300_000u32).map(|n| (n / 7) as u8).collect();
        a_program_that_copied(played.host.x_server.as_ref().expect("a server").number, picture.clone());
        let offered = |host: &Host| smithay::wayland::selection::data_device::current_data_device_selection_userdata(&host.seat).is_some();
        played.until("it is copied", offered);
        let Host { clipboard, seat, xwm, loop_handle, .. } = &mut played.host;
        clipboard.session_wants("image/png".into(), None, seat, xwm.as_mut(), loop_handle, &out);
        let mut pasted = None;
        played.until("it is pasted", |_| {
            while let Ok(message) = said.try_recv() {
                if let crate::net::ToSession::Control(spatiand_stream::HostMessage::Clipboard(spatiand_stream::control::Clipboard::Data { bytes, .. })) = message {
                    pasted = Some(bytes);
                }
            }
            pasted.is_some()
        });
        let pasted = pasted.unwrap();
        assert_eq!((pasted.len(), &pasted[..8]), (picture.len(), &picture[..8]));
        assert!(pasted == picture);
    }

    /// The X server of this number, which a test has started, ends by itself.
    fn ends(number: u32) {
        // The one on the number that this process has the lock of.
        let lock = std::fs::read_to_string(format!("/tmp/.X{number}-lock")).expect("its lock");
        assert_eq!(lock.trim(), std::process::id().to_string());
        let runs = |pid: &i32| std::fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|line| line.starts_with(format!("Xwayland\0:{number}\0").as_bytes()));
        let pid = std::fs::read_dir("/proc").unwrap().flatten().filter_map(|at| at.file_name().to_str()?.parse().ok()).find(runs).expect("the server");
        // SAFETY: the server that this test has started.
        assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
    }

    /// **An X server that ends takes its windows out of the room**, and the next application finds another, which has the
    /// clipboard too. What was copied in the one that has gone is on offer to nobody.
    #[test]
    fn an_x_server_that_has_ended_is_followed_by_another() {
        if !there_is_an_xwayland() {
            return;
        }
        let mut played = played::a_host();
        let number_of = |host: &Host| host.x_server.as_ref().map(|x| x.number);
        played.host.x_server = start(&played.host.display_handle.clone(), &played.host.loop_handle.clone());
        played.until("the X server is ready", |host| host.xwm.is_some());
        let first = number_of(&played.host).expect("a server");
        let program = a_program(first);
        played.until("its window is here", |host| host.windows.len() == 1);
        // It has copied something.
        const TEXT: &str = "text/plain;charset=utf-8";
        let (out, _said) = tokio::sync::mpsc::unbounded_channel();
        played.host.out = Some(out);
        let xwm = played.host.xwm.as_ref().map(|wm| wm.id());
        played.host.new_selection(xwm.unwrap(), SelectionTarget::Clipboard, vec!["image/png".into()]);
        let offered = |host: &Host| smithay::wayland::selection::data_device::current_data_device_selection_userdata(&host.seat).is_some();
        assert!(offered(&played.host));
        // It has been here for a while.
        played.host.x_server.as_mut().unwrap().since -= LASTED;
        ends(first);
        played.until("its window has gone", |host| host.windows.is_empty() && host.space.elements().next().is_none());
        drop(program);
        assert_eq!(played.host.clipboard.describe(), "nobody");
        assert!(!offered(&played.host), "a Wayland application is offered it no more");
        // What is copied before the next one is there can be pasted there.
        let held = spatiand_stream::clipboard::Held { mime_types: vec![TEXT.into()], text: Some("hello".into()), bytes: 5 };
        played.host.clipboard.session_offered(held, &played.host.display_handle, &played.host.seat, None);
        played.until("another is ready", |host| host.xwm.as_ref().map(|wm| wm.id()) != xwm);
        let second = number_of(&played.host).expect("another");
        assert_eq!(played.host.x11_display, Some(second));
        let mut program = a_program(second);
        played.until("the next program's window", |host| host.windows.len() == 1);
        assert!(is_something_copied(&mut program), "the clipboard is on offer there");
        // And one that did not last is the last.
        ends(second);
        played.until("that has gone too", |host| host.windows.is_empty() && host.x11_display.is_none());
        assert!(played.host.x_server.is_none());
    }

    /// **A host left without an X server has one for the next application that is started**: two ends within ten seconds were
    /// the end of X11 until the host was restarted.
    #[test]
    fn a_host_left_without_an_x_server_has_one_for_the_next_application() {
        if !there_is_an_xwayland() {
            return;
        }
        let place = std::env::temp_dir().join(format!("host-next-x-{}", std::process::id()));
        // An application that writes down which X server it was given.
        let started = |played: &mut played::Played| {
            let mut app = spatiand_stream::App::new("one", "One", "/bin/sh");
            app.args = vec!["-c".into(), "echo \"$DISPLAY\" > \"$0.new\" && mv \"$0.new\" \"$0\"".into(), place.display().to_string()];
            crate::launch_app(&mut played.host, &app).expect("started");
            played.until("it has written", |_| place.exists());
            let given = std::fs::read_to_string(&place).unwrap();
            std::fs::remove_file(&place).unwrap();
            given.trim().strip_prefix(':').and_then(|number| number.parse::<u32>().ok())
        };
        let mut played = played::a_host();
        begin(&mut played.host);
        let first = played.host.x11_display.expect("a server");
        played.until("the X server is ready", |host| host.xwm.is_some());
        assert_eq!(started(&mut played), Some(first), "the one there is");
        let xwm = |host: &Host| host.xwm.as_ref().map(|wm| wm.id());
        let was = xwm(&played.host);
        ends(first);
        played.until("it is known to have ended", |host| host.x_server.is_none());
        assert_eq!(started(&mut played), None, "nor is it sent to this computer's own desktop");
        assert!(client_environment(None).contains(&("DISPLAY".into(), String::new())));
        assert!(played.host.x_server.is_none(), "not over and over");
        // Ten seconds later.
        *played.host.x_server_tried.as_mut().unwrap() -= LASTED;
        let second = started(&mut played).expect("another");
        assert_eq!(played.host.x11_display, Some(second));
        played.until("it is ready", |host| xwm(host) != was);
        let _program = a_program(second);
        played.until("its window", |host| host.windows.len() == 1);
        // And a host that starts none is not given one.
        let mut without = played::a_host();
        assert_eq!(for_an_application(&mut without.host), None);
        assert!(without.host.x_server.is_none());
    }

    /// **One that ends before it is ready** -- it finds no `xkbcomp`, or no GPU that it can use -- is said to have
    /// failed, and then the loop sleeps again. Nor is it named to any program: nothing is behind that number.
    #[test]
    fn an_x_server_that_never_comes_does_not_keep_the_host_awake() {
        use std::os::unix::fs::PermissionsExt;
        let place = std::env::temp_dir().join(format!("host-no-x-{}", std::process::id()));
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
        assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stdout));
    }

    #[test]
    #[ignore = "run by the one before it, with its own search path"]
    fn with_an_x_server_that_ends_at_once() {
        let mut event_loop = smithay::reexports::calloop::EventLoop::<'static, Host>::try_new().unwrap();
        let mut display = smithay::reexports::wayland_server::Display::<Host>::new().unwrap();
        let mut host = Host::new(&mut display, &event_loop.handle());
        host.x_server = start(&host.display_handle.clone(), &host.loop_handle.clone());
        host.x11_display = host.x_server.as_ref().map(|x| x.number);
        assert!(host.x_server.is_some(), "it was found");
        let (began, mut woken) = (Instant::now(), 0);
        while began.elapsed() < Duration::from_secs(1) {
            event_loop.dispatch(Some(Duration::from_secs(1).saturating_sub(began.elapsed())), &mut host).unwrap();
            woken += 1;
        }
        assert!(woken < 10, "woken {woken} times in a second");
        assert!(host.x11_display.is_none() && host.x_server.is_none(), "it is known to have failed");
    }
}
