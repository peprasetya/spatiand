//! An X server of this program's own (Xwayland, by smithay), for applications that speak only X11: how
//! it is started, how long it is there, and what comes after one that has ended by itself.
//!
//! The room and the host each have one, and this is the one file of both (`spatiand-host` compiles it by
//! its path). What each does with the windows is its own: the `xwayland.rs` of either.

use std::time::{Duration, Instant};

use smithay::reexports::calloop::{LoopHandle, RegistrationToken};
use smithay::output::Output;
use smithay::reexports::wayland_server::DisplayHandle;
use smithay::utils::Rectangle;
use smithay::wayland::xwayland_shell::XWaylandShellHandler;
use smithay::xwayland::{X11Surface, X11Wm, XWayland, XWaylandEvent, XwmHandler};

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

/// For the tests: the X server on this number, which is this process's, is ended, as by a fault of its own.
///
/// **Of several on the number it is the last to have been started.** One that ends by itself lets go of its
/// display before it is gone, and the next test's server has the number meanwhile: the first one found was
/// then the one that was ending anyhow, and the room waited in vain for the end of the other. And it is a
/// child of this process: another's tests have numbers of the same row.
#[cfg(test)]
pub fn ends(number: u32) {
    let lock = std::fs::read_to_string(format!("/tmp/.X{number}-lock")).expect("its lock");
    assert_eq!(lock.trim(), std::process::id().to_string(), "this process's own");
    let (line, this) = (format!("Xwayland\0:{number}\0"), std::process::id().to_string());
    let started = |pid: i32| {
        if !std::fs::read(format!("/proc/{pid}/cmdline")).ok()?.starts_with(line.as_bytes()) {
            return None;
        }
        // Behind the program's name: its state, its parent, and as the twentieth when it was started.
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let said: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
        (said[1] == this).then(|| (said[19].parse::<u64>().unwrap(), pid))
    };
    let pids = std::fs::read_dir("/proc").unwrap().flatten().filter_map(|at| at.file_name().to_str()?.parse().ok());
    let (_, pid) = pids.filter_map(started).max().expect("the server");
    // SAFETY: a server that this process has started.
    assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
}

/// **A window that fills the screen is told its size anew.** It keeps the size it has, and an SDL 2 game takes a window that
/// fills the screen to be as large as the screen, whatever it was told: it drew 1280x800 into a window of 640x480, of which a
/// corner was seen. It believes a size that is another than the last, so it is told of one a pixel taller, and at once of its
/// own. A window as large as the screen is told nothing.
///
/// A WORKAROUND: the proper way is an output of its own for each X11 window, of that window's size.
pub fn tell_size_anew(window: &X11Surface, screen: &Output) {
    let size = window.geometry().size;
    if screen.current_mode().is_none_or(|screen| (screen.size.w, screen.size.h) == (size.w, size.h)) {
        return;
    }
    for size in [(size.w, size.h + 1).into(), size] {
        if let Err(e) = window.configure(Rectangle::new((0, 0).into(), size)) {
            log::warn!("could not say an X11 window's size anew: {e}");
        }
    }
}
