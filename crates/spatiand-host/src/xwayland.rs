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

use std::time::{Duration, Instant};

use smithay::wayland::selection::SelectionTarget;
use smithay::utils::{Logical, Rectangle};
use smithay::wayland::xwayland_shell::{XWaylandShellHandler, XWaylandShellState};
use smithay::xwayland::xwm::{Reorder, ResizeEdge, XwmId};
use smithay::xwayland::{X11Surface, X11Wm, XWayland, XWaylandEvent, XwmHandler};

use crate::state::Host;

/// How long an X server has to have been there for another to be started when it ends: one that cannot
/// live here is not started over and over.
const LASTED: Duration = Duration::from_secs(10);

/// The size an X11 window is told it has when it asks for nothing better.
const DEFAULT_SIZE: (i32, i32) = (1280, 800);

/// The host's X server, for as long as this is there: with it go its display's lock and socket,
/// `/tmp/.X<n>-lock` and `/tmp/.X11-unix/X<n>`.
///
/// Its source is taken out of the event loop, which drops the lock, whose `Drop` removes both. That did
/// not come by itself: the source's callback holds a handle of the loop, which holds the source, so
/// neither was ever dropped, and every host that ended left its two files (as every room did:
/// `spatiand`'s `xwayland::stop`). One that is killed still leaves them. The next X server to want that
/// number finds that the process is gone and takes it, and a display on whose socket nobody listens is
/// no desktop's to the portal ([`crate::displays`]).
pub struct Running {
    pub number: u32,
    since: Instant,
    source: smithay::reexports::calloop::RegistrationToken,
    of: smithay::reexports::calloop::LoopHandle<'static, Host>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.of.remove(self.source);
    }
}

/// Start an X server for the host's applications: it is there until what is returned is dropped.
///
/// Failure is said and survived: without it, X11-only applications do not start, which is where
/// the host was before, and everything else carries on.
pub fn start(
    display_handle: &smithay::reexports::wayland_server::DisplayHandle,
    loop_handle: &smithay::reexports::calloop::LoopHandle<'static, Host>,
) -> Option<Running> {
    let (xwayland, client) = match XWayland::spawn(
        display_handle,
        None,
        std::iter::empty::<(String, String)>(),
        true,
        std::process::Stdio::null(),
        std::process::Stdio::null(),
        |_| (),
    ) {
        Ok(pair) => pair,
        Err(e) => {
            log::warn!("no X server ({e}); applications that only speak X11 will not start");
            return None;
        }
    };
    // Known before the server is ready, which matters: an application launched in the first
    // moments needs `DISPLAY` too.
    let number = xwayland.display_number();
    let handle = loop_handle.clone();
    let inserted = loop_handle.insert_source(xwayland, move |event, _, host| match event {
        XWaylandEvent::Ready {
            x11_socket,
            display_number,
        } => match X11Wm::start_wm(handle.clone(), x11_socket, client.clone()) {
            Ok(wm) => {
                log::info!("X server ready on :{display_number}");
                host.xwm = Some(wm);
            }
            Err(e) => log::warn!("could not manage the X server's windows: {e}"),
        },
        XWaylandEvent::Error => {
            log::warn!("the X server failed to start; X11 applications will not run");
        }
    });
    match inserted {
        Ok(source) => Some(Running { number, since: Instant::now(), source, of: loop_handle.clone() }),
        Err(e) => {
            log::warn!("could not watch the X server: {e}");
            None
        }
    }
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
        log::info!("X11 window {:?} has a surface to draw into", surface.title());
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

    fn cleared_selection(&mut self, _xwm: XwmId, selection: SelectionTarget) {
        if selection == SelectionTarget::Clipboard {
            self.clipboard.cleared_here();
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
        if let Err(e) = window.configure(Rectangle::new((0, 0).into(), size)) {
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

    /// The size is granted and the position is not: there is no screen for it to be on.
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

    /// The window keeps the size that the session gave it, and an SDL 2 game takes a window that fills the screen to be as
    /// large as the screen, whatever it was told: it drew 1280x800 into a window of 640x480, of which a corner was seen.
    /// It believes a size that is another than the last, so it is told of one, and then of its own.
    fn fullscreen_request(&mut self, _xwm: XwmId, window: X11Surface) {
        let size = window.geometry().size;
        if self.output.current_mode().is_some_and(|screen| (screen.size.w, screen.size.h) != (size.w, size.h)) {
            if let Err(e) = window.configure(Rectangle::new((0, 0).into(), (size.w, size.h + 1).into())) {
                log::warn!("could not say an X11 window's size anew: {e}");
            }
            if let Err(e) = window.configure(Rectangle::new((0, 0).into(), size)) {
                log::warn!("could not say an X11 window's size: {e}");
            }
        }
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
    fn disconnected(&mut self, _xwm: XwmId) {
        let gone: Vec<X11Surface> = self.space.elements().filter_map(|w| w.x11_surface().cloned()).collect();
        log::error!("the X server has ended, and {} window(s) with it", gone.len());
        for window in &gone {
            self.forget_x11(window);
        }
        self.x11_menus.clear();
        // (The window manager stays until the next is there: what was being pasted asks for it still.)
        // Its number is given back before the next one takes one.
        let lasted = self.x_server.take().is_some_and(|ended| ended.since.elapsed() >= LASTED);
        if lasted {
            self.x_server = start(&self.display_handle.clone(), &self.loop_handle.clone());
        } else {
            log::error!("it did not last {} s: no other is started, and applications that only speak X11 will not start", LASTED.as_secs());
        }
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
        if let Err(e) = window.configure(Rectangle::new((0, 0).into(), size)) {
            log::warn!("could not confirm an X11 window's size: {e}");
        }
    }
}

/// What to put in an application's environment so it can reach the X server, while still
/// preferring Wayland where its toolkit can. See Spatiand's `xwayland::client_environment`.
pub fn client_environment(display_number: Option<u32>) -> Vec<(String, String)> {
    let Some(number) = display_number else {
        return Vec::new();
    };
    vec![
        ("DISPLAY".to_string(), format!(":{number}")),
        ("QT_QPA_PLATFORM".to_string(), "wayland;xcb".to_string()),
        ("GDK_BACKEND".to_string(), "wayland,x11".to_string()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::played;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;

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

    /// **A question answered with Enter does not leave Enter down**: its window is gone at the press, and the session lets
    /// go of the key as it hears of that.
    #[test]
    fn a_key_whose_window_has_closed_comes_up_in_the_x_server() {
        if !std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|at| at.join("Xwayland").is_file())) {
            eprintln!("no Xwayland here: not tried");
            return;
        }
        const ENTER: u32 = 28;
        let mut played = played::a_host();
        played.host.x_server = start(&played.host.display_handle.clone(), &played.host.loop_handle.clone());
        played.until("the X server is ready", |host| host.xwm.is_some());
        let number = played.host.x_server.as_ref().expect("a server").number;
        let mut behind = a_program(number);
        played.until("the window behind is here", |host| host.windows.len() == 1);
        let question = a_program(number);
        let shown = |host: &Host| host.windows.iter().filter(|window| crate::state::surface_of(&window.window).is_some()).count();
        played.until("both are", |host| shown(host) == 2);
        let id = played.host.windows[1].id;
        let enter = |played: &mut played::Played, pressed| crate::input::apply(&mut played.host, id, spatiand_stream::Input::Key { code: ENTER, pressed }, 0);
        // The X server reads in its own time what this host has said.
        let mut comes = |played: &mut played::Played, down: bool| {
            let end = Instant::now() + Duration::from_secs(5);
            while is_down(&mut behind, ENTER as u8 + 8) != down {
                assert!(Instant::now() < end, "Enter is {}", if down { "never down" } else { "down still" });
                let turn = Instant::now();
                played.until("a moment", |_| turn.elapsed() > Duration::from_millis(10));
            }
        };
        enter(&mut played, true);
        comes(&mut played, true);
        drop(question);
        played.until("the question has gone", |host| host.windows.len() == 1);
        enter(&mut played, false);
        comes(&mut played, false);
    }

    /// **A game that fills the screen is told what size that is**: an SDL 2 one believes a size that is not the one it was
    /// told last, and no other.
    #[test]
    fn a_window_that_fills_the_screen_hears_its_size_anew() {
        if !std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|at| at.join("Xwayland").is_file())) {
            eprintln!("no Xwayland here: not tried");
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

    /// An application that speaks X11 alone, with a window: for as long as this is there.
    fn a_program(number: u32) -> UnixStream {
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
        x
    }

    /// **An X server that ends takes its windows out of the room**, and the next application finds another.
    #[test]
    fn an_x_server_that_has_ended_is_followed_by_another() {
        if !std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|at| at.join("Xwayland").is_file())) {
            eprintln!("no Xwayland here: not tried");
            return;
        }
        let mut played = played::a_host();
        let number_of = |host: &Host| host.x_server.as_ref().map(|x| x.number);
        played.host.x_server = start(&played.host.display_handle.clone(), &played.host.loop_handle.clone());
        played.until("the X server is ready", |host| host.xwm.is_some());
        let first = number_of(&played.host).expect("a server");
        let program = a_program(first);
        played.until("its window is here", |host| host.windows.len() == 1);
        let ends = |number: u32| {
            // The one on the number that this test has the lock of.
            let lock = std::fs::read_to_string(format!("/tmp/.X{number}-lock")).expect("its lock");
            assert_eq!(lock.trim(), std::process::id().to_string());
            let runs = |pid: &i32| std::fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|line| line.starts_with(format!("Xwayland\0:{number}\0").as_bytes()));
            let pid = std::fs::read_dir("/proc").unwrap().flatten().filter_map(|at| at.file_name().to_str()?.parse().ok()).find(runs).expect("the server");
            // SAFETY: the server that this test has started.
            assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
        };
        // It has been here for a while.
        played.host.x_server.as_mut().unwrap().since -= LASTED;
        let was = played.host.xwm.as_ref().map(|wm| wm.id());
        ends(first);
        played.until("its window has gone", |host| host.windows.is_empty() && host.space.elements().next().is_none());
        drop(program);
        played.until("another is ready", |host| host.xwm.as_ref().map(|wm| wm.id()) != was);
        let second = number_of(&played.host).expect("another");
        assert_eq!(played.host.x11_display, Some(second));
        let _program = a_program(second);
        played.until("the next program's window", |host| host.windows.len() == 1);
        // And one that did not last is the last.
        ends(second);
        played.until("that has gone too", |host| host.windows.is_empty() && host.x11_display.is_none());
        assert!(played.host.x_server.is_none());
    }

    /// **One that ends before it is ready** -- it finds no `xkbcomp`, or no GPU that it can use -- is said to have
    /// failed, and then the loop sleeps again.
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
        assert!(host.x_server.is_some(), "it was found");
        let (began, mut woken) = (Instant::now(), 0);
        while began.elapsed() < Duration::from_secs(1) {
            event_loop.dispatch(Some(Duration::from_secs(1).saturating_sub(began.elapsed())), &mut host).unwrap();
            woken += 1;
        }
        assert!(woken < 10, "woken {woken} times in a second");
    }
}
