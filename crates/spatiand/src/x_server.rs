//! An X server of this program's own (Xwayland, by smithay), for applications that speak only X11: how
//! it is started, how long it is there, and what comes after one that has ended by itself.
//!
//! The room and the host each have one, and this is the one file of both (`spatiand-host` compiles it by
//! its path). What each does with the windows is its own: the `xwayland.rs` of either.

use std::time::{Duration, Instant};

use smithay::backend::input::KeyState;
use smithay::input::keyboard::KeysymHandle;
use smithay::input::{Seat, SeatHandler};
use smithay::output::Output;
use smithay::reexports::calloop::{LoopHandle, RegistrationToken};
use smithay::reexports::wayland_server::{Client, DisplayHandle, Resource};
use smithay::utils::{IsAlive, Rectangle, Serial};
use smithay::wayland::seat::WaylandFocus;
use smithay::wayland::xwayland_shell::XWaylandShellHandler;
use smithay::xwayland::{X11Surface, X11Wm, XWayland, XWaylandClientData, XWaylandEvent, XwmHandler};

/// How long an X server has to have been there for another to be started when it ends: one that cannot
/// live here is not started over and over.
pub const LASTED: Duration = Duration::from_secs(10);

/// An X server, for as long as this is there: with it go its display's lock and socket,
/// `/tmp/.X<n>-lock` and `/tmp/.X11-unix/X<n>`.
///
/// Its source is taken out of the event loop, which drops the lock, whose `Drop` removes both. That did
/// not come by itself: the source's callback holds a handle of the loop, which holds the source, so
/// neither was ever dropped, and every room and every host that ended left its two files (2026-12-24:
/// nine in /tmp after a day of test rooms, the oldest two days old). One that is killed still leaves
/// them. The next X server to want that number finds that the process is gone and takes it, and a
/// display on whose socket nobody listens is no desktop's to a host's portal (its `displays.rs`).
pub struct Running<D: 'static> {
    pub number: u32,
    pub since: Instant,
    source: RegistrationToken,
    of: LoopHandle<'static, D>,
}

impl<D: 'static> Drop for Running<D> {
    fn drop(&mut self) {
        self.of.remove(self.source);
    }
}

/// Whether this is an X server of this program's, which is the one client that all its X11 applications are.
pub fn is_one(client: &Client) -> bool {
    client.get_data::<XWaylandClientData>().is_some()
}

/// Start an X server: it is there until what is returned is dropped. Once it is ready `came` is given its
/// window manager, or nothing where it has failed to start.
///
/// Failure is said and survived: without it, X11-only applications do not start, and everything else
/// carries on, which is much better than no session at all.
pub fn start<D>(
    display_handle: &DisplayHandle,
    loop_handle: &LoopHandle<'static, D>,
    came: impl Fn(&mut D, Option<X11Wm>) + 'static,
) -> Option<Running<D>>
where
    D: XwmHandler + XWaylandShellHandler + 'static,
{
    let (xwayland, client) = match XWayland::spawn(
        display_handle,
        None,
        std::iter::empty::<(String, String)>(),
        true,
        // X server chatter is voluminous and almost never the thing that is wrong. When it is,
        // it is reachable by running Xwayland by hand.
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
    let inserted = loop_handle.insert_source(xwayland, move |event, _, data| match event {
        XWaylandEvent::Ready {
            x11_socket,
            display_number,
        } => match X11Wm::start_wm(handle.clone(), x11_socket, client.clone()) {
            Ok(wm) => {
                log::info!("X server ready on :{display_number}");
                came(data, Some(wm));
            }
            Err(e) => {
                log::warn!("could not manage the X server's windows: {e}");
                came(data, None);
            }
        },
        XWaylandEvent::Error => {
            log::warn!("the X server failed to start; X11 applications will not run");
            came(data, None);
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

/// **What comes after an X server that has ended by itself** (`XwmHandler::disconnected`): another, by
/// `start`, unless it had not lasted.
pub fn after<D>(ended: Option<Running<D>>, start: impl FnOnce() -> Option<Running<D>>) -> Option<Running<D>> {
    // Its number is given back here, before the next one takes one.
    if ended.is_some_and(|ended| ended.since.elapsed() >= LASTED) {
        return start();
    }
    log::error!("it did not last {} s: no other is started, and applications that only speak X11 will not start", LASTED.as_secs());
    None
}

/// **Whether one is tried again where there is none any more**, for an application that is being started: it ended twice within
/// [`LASTED`], or could not start, which was the end of X11 until the program was restarted. Tried by an application's start and
/// nothing else, and as long after the last try as one has to last, so one that cannot live here is not started over and over.
/// `tried` is when one was last tried, or last ended: none, in a program that starts none.
pub fn again<D>(there_is: &Option<Running<D>>, tried: &mut Option<Instant>) -> bool {
    let again = there_is.is_none() && tried.is_some_and(|at| at.elapsed() >= LASTED);
    if again {
        log::info!("no X server is left: one is tried again, for the application being started");
        *tried = Some(Instant::now());
    }
    again
}

/// **What is down in the X server.** It has one keyboard for all its windows, and has a key down until
/// it is told that it came up. A window that closes takes its surface with it, and with that the way
/// smithay has of telling: a dialog answered with Enter was gone at the press, the keyboard went on to
/// a Wayland window, and the X server had Enter down until an X11 window next had the keyboard.
#[derive(Debug, Clone)]
pub struct Typed {
    server: Client,
    /// As evdev counts them.
    down: Vec<u32>,
    /// When the last of them was pressed or let go.
    time: u32,
}

fn is_there(window: &X11Surface) -> bool {
    window.wl_surface().is_some_and(|surface| surface.alive())
}

impl Typed {
    /// The keyboard has come to this window, with these keys down.
    pub fn entered(window: &X11Surface, keys: &[KeysymHandle<'_>]) -> Option<Typed> {
        let server = window.wl_surface()?.client()?;
        Some(Typed { server, down: keys.iter().map(|key| key.raw_code().raw() - 8).collect(), time: 0 })
    }

    /// The keyboard has left this window. Told by its surface, the X server lets every key go itself; a window that has closed
    /// has none, so nothing was told.
    pub fn left<D>(self, window: &X11Surface, seat: &Seat<D>, serial: Serial)
    where
        D: SeatHandler + 'static,
        D::KeyboardFocus: WaylandFocus,
    {
        if !is_there(window) {
            self.down.iter().for_each(|key| self.lets_go(seat, *key, serial, self.time));
        }
    }

    /// A key is pressed or let go of in this window, which has the keyboard: whether its surface is there to be told. Where it
    /// is not, the window has closed and the keyboard has not yet gone on.
    pub fn key<D>(typed: &mut Option<Typed>, window: &X11Surface, seat: &Seat<D>, key: &KeysymHandle<'_>, to: KeyState, serial: Serial, time: u32) -> bool
    where
        D: SeatHandler + 'static,
        D::KeyboardFocus: WaylandFocus,
    {
        let code = key.raw_code().raw() - 8;
        let there = is_there(window);
        let Some(typed) = typed else { return there };
        typed.time = time;
        let was_down = typed.down.iter().position(|down| *down == code);
        match (was_down, to) {
            (Some(at), KeyState::Released) => {
                typed.down.swap_remove(at);
                if !there {
                    typed.lets_go(seat, code, serial, time);
                }
            }
            (None, KeyState::Pressed) if there => typed.down.push(code),
            _ => {}
        }
        there
    }

    /// Tell the X server that a key came up, whichever of its windows is there.
    fn lets_go<D>(&self, seat: &Seat<D>, key: u32, serial: Serial, time: u32)
    where
        D: SeatHandler + 'static,
        D::KeyboardFocus: WaylandFocus,
    {
        use smithay::reexports::wayland_server::protocol::wl_keyboard::KeyState::Released;
        let Some(keyboard) = seat.get_keyboard() else { return };
        for its in keyboard.client_keyboards(&self.server) {
            its.key(serial.into(), time, key, Released);
        }
    }
}

/// **A window that fills the screen is told its size anew.** It keeps the size it has, and an SDL 2 game takes a window that
/// fills the screen to be as large as the screen, whatever it was told: it drew 1280x800 into a window of 640x480, of which a
/// corner was seen. It believes a size that is another than the last, so it is told of one a pixel taller, and at once of its
/// own. A window as large as the screen is told nothing.
///
/// A WORKAROUND, for SDL 2, which is the place to cure it. A screen of its own for the window, of the window's size, is not enough:
/// the host gives it one (`crates/spatiand-host/src/places.rs`), and SDL goes by the size that the screen had before.
pub fn tell_size_anew(window: &X11Surface, screen: &Output) {
    let Rectangle { loc, size } = window.geometry();
    if screen.current_mode().is_none_or(|screen| (screen.size.w, screen.size.h) == (size.w, size.h)) {
        return;
    }
    for size in [(size.w, size.h + 1).into(), size] {
        if let Err(e) = window.configure(Rectangle::new(loc, size)) {
            log::warn!("could not say an X11 window's size anew: {e}");
        }
    }
}
