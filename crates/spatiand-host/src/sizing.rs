//! **The size each of the host's windows is asked to be**, by the rule the room keeps for its own
//! (`spatiand_stream::sizes::Asked`, the room's `Spatiand::request_size` and
//! `Spatiand::keep_size_in_step`): one rule, one type, for both ends.
//!
//! Every configure carries a size, and smithay's is the last one proposed: for an application that
//! chose its own size, the host's first offer (1280x800, `state.rs`). So the host's own configures
//! -- the focus come or gone, the decoration, `suspended` -- asked such a window to be 1280x800, and
//! an application that takes a configure's size for a resize was resized. Now what is proposed
//! follows the size the window draws at, at each of its commits with every configure acked, except
//! while a size the room asked is in flight: then the size asked stands.
//!
//! And a size from the room that is the window's own asks nothing -- compared before it is made
//! even and kept within reason, so that a window of an odd or a small size of its own is not
//! resized by a pixel, or up to 160x120, the first time the room says its size again.

use smithay::desktop::Window;
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State;
use smithay::utils::{Logical, Size};
use smithay::wayland::shell::xdg::ToplevelSurface;
use spatiand_stream::sizes::Asked;

use crate::proof::LARGEST;
use crate::state::DEFAULT_WINDOW_SIZE;

/// The most that this host's encoder takes ([`crate::proof::largest`]), which it finds out as it starts.
static MOST: std::sync::OnceLock<(u32, u32)> = std::sync::OnceLock::new();

/// No window is asked to be larger than this from now on.
pub fn at_most(most: (u32, u32)) {
    let _ = MOST.set(most);
}

/// The most that the encoder takes, as far as it is known.
pub fn most() -> (u32, u32) {
    MOST.get().copied().unwrap_or(LARGEST)
}

/// The most the encoder takes, if a window of this size is more than that.
pub fn more_than_it_takes((width, height): (u32, u32)) -> Option<(u32, u32)> {
    let most = most();
    (width > most.0 || height > most.1).then_some(most)
}

/// What was asked of this toplevel's size and not yet answered, kept with its surface.
fn asked<T>(toplevel: &ToplevelSurface, f: impl FnOnce(&mut Asked) -> T) -> T {
    smithay::wayland::compositor::with_states(toplevel.wl_surface(), |states| {
        states.data_map.insert_if_missing_threadsafe(|| std::sync::Mutex::new(Asked::default()));
        let mut asked = states.data_map.get::<std::sync::Mutex<Asked>>().expect("inserted above").lock().unwrap_or_else(|e| e.into_inner());
        f(&mut asked)
    })
}

fn wh(size: Size<i32, Logical>) -> spatiand_stream::sizes::Size {
    (size.w, size.h)
}

/// The size to ask for, of what the room says: the window's own, if that is what it says; else
/// even -- a codec works in pairs of pixels -- and within reason, so that a session asking for
/// something absurd does not take the encoder with it, and within what the encoder takes at the `most`: its
/// own size too, where that is more.
fn wanted(width: u32, height: u32, is: (i32, i32), most: (u32, u32)) -> (i32, i32) {
    if (width as i64, height as i64) == (is.0 as i64, is.1 as i64) && width <= most.0 && height <= most.1 {
        return is;
    }
    ((width.clamp(160, most.0) as i32) & !1, (height.clamp(120, most.1) as i32) & !1)
}

/// **What a window is first told**, when it has asked with its first commit, which shows nothing -- and again when it was
/// taken off and is to be shown once more. By then it has said what it is, and is offered what fits it: a dialog, which
/// has a window it belongs to, the size it chooses itself; any other window the first offer, within the least and the most
/// that it said it can be, as the room offers its own windows (its `ensure_initial_configure`). Every one was offered
/// 1280x800 before it had said anything, and a question of six words came as large as that, with the words in one corner
/// and the button in the other.
pub fn first_said(window: &Window) {
    let Some(toplevel) = window.toplevel() else { return };
    if toplevel.is_initial_configure_sent() {
        return;
    }
    let (least, most) = smithay::wayland::compositor::with_states(toplevel.wl_surface(), |states| {
        let mut cached = states.cached_state.get::<smithay::wayland::shell::xdg::SurfaceCachedState>();
        (wh(cached.current().min_size), wh(cached.current().max_size))
    });
    let belongs = toplevel.parent().is_some();
    toplevel.with_pending_state(|state| {
        let fills = state.states.contains(State::Fullscreen) || state.states.contains(State::Maximized);
        // A size the room asked already stands.
        if state.size.is_none() && (fills || !belongs) {
            state.size = Some(offered(least, most).into());
        }
    });
    toplevel.send_configure();
}

/// The first offer to a window that can be from `least` to `most`: 0 is no such end.
fn offered(least: (i32, i32), most: (i32, i32)) -> (i32, i32) {
    let fit = |offer: i32, least: i32, most: i32| if most > 0 { offer.min(most) } else { offer }.max(least);
    (fit(DEFAULT_WINDOW_SIZE.0, least.0, most.0), fit(DEFAULT_WINDOW_SIZE.1, least.1, most.1))
}

/// **Full screen, or maximised, or no longer**: as asked, at the size that the window has, there being no screen for it to
/// fill. An application that is told nothing of it stays as it was: the full-screen button of a film in a browser did
/// nothing.
pub fn becomes(toplevel: &ToplevelSurface, what: State, on: bool) {
    toplevel.with_pending_state(|state| {
        if on {
            state.states.set(what);
        } else {
            state.states.unset(what);
        }
    });
    // Answered always, and with the first of all where there was none yet.
    if toplevel.is_initial_configure_sent() {
        toplevel.send_configure();
    }
}

/// The room asks a window to be this size (`ClientMessage::Configure`).
pub fn ask(id: u32, window: &Window, width: u32, height: u32) {
    if let Some(x11) = window.x11_surface() {
        let is = x11.geometry().size;
        let size: Size<i32, Logical> = wanted(width, height, wh(is), most()).into();
        if is != size {
            log::info!("window {id} resized: {}x{} -> {}x{}", is.w, is.h, size.w, size.h);
            if let Err(e) = x11.configure(smithay::utils::Rectangle::new(crate::places::of(x11), size)) {
                log::warn!("could not resize an X11 window: {e}");
            }
        }
        return;
    }
    let Some(toplevel) = window.toplevel() else { return };
    let is = window.geometry().size;
    let size: Size<i32, Logical> = wanted(width, height, wh(is), most()).into();
    let proposed = toplevel.with_pending_state(|s| s.size);
    if asked(toplevel, |asked| asked.ask(wh(size), wh(is), proposed.map(wh))) {
        log::info!("window {id} resized: {}x{} -> {}x{}", is.w, is.h, size.w, size.h);
        toplevel.with_pending_state(|s| s.size = Some(size));
        // Sent whatever smithay last sent: what is proposed now may be what it sent last (the
        // first offer) while what the window is, is not.
        if toplevel.is_initial_configure_sent() {
            toplevel.send_configure();
        }
    }
}

/// A window committed: what is proposed to it follows the size it is now, by the rule
/// (`Asked::drawn`), once every configure it was sent is acked. Not for one full screen or
/// maximised, which is the size it was told.
pub fn keep_in_step(window: &Window) {
    let Some(toplevel) = window.toplevel() else { return };
    let size = window.geometry().size;
    if size.w <= 0 || size.h <= 0 || !toplevel.is_initial_configure_sent() {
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
    if !asked(toplevel, |asked| asked.drawn(wh(size), proposed.map(wh))) {
        return;
    }
    toplevel.with_pending_state(|s| {
        let floating = !s.states.contains(State::Fullscreen) && !s.states.contains(State::Maximized);
        if floating && s.size != Some(size) {
            s.size = Some(size);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_size_that_is_the_windows_own_is_kept_as_it_is() {
        // An X11 window of an odd size, and one smaller than the least asked.
        assert_eq!(wanted(801, 601, (801, 601), LARGEST), (801, 601));
        assert_eq!(wanted(100, 80, (100, 80), LARGEST), (100, 80));
        // Another size: even, and within reason.
        assert_eq!(wanted(801, 601, (800, 600), LARGEST), (800, 600));
        assert_eq!(wanted(100, 80, (640, 480), LARGEST), (160, 120));
        assert_eq!(wanted(9000, 5000, (640, 480), LARGEST), (7680, 4320));
    }

    /// Nor larger than the encoder takes, which would leave it without a picture: asked by the room, or by itself.
    #[test]
    fn no_window_is_asked_to_be_more_than_the_encoder_takes() {
        let h264 = (4096, 4096);
        assert_eq!(wanted(5120, 1440, (1920, 1080), h264), (4096, 1440));
        assert_eq!(wanted(5120, 1440, (5120, 1440), h264), (4096, 1440), "it opened so");
        assert_eq!(wanted(4096, 1441, (4096, 1441), h264), (4096, 1441));
    }

    /// **A dialog is as large as it chooses**, and a window that can be no larger than so much is offered no more: it is
    /// offered when it has said what it is, once.
    #[test]
    fn a_window_is_offered_what_fits_it() {
        let mut played = crate::input::played::a_host();
        let mut client = played.client();
        let main = played.asked_for(&mut client, |_| ());
        assert_eq!(client.told(), [(1280, 800, vec![])]);
        let _question = played.asked_for(&mut client, |question| question.set_parent(Some(&main.toplevel)));
        assert_eq!(client.told(), [(0, 0, vec![])], "a dialog");
        let _fixed = played.asked_for(&mut client, |fixed| {
            fixed.set_min_size(300, 226);
            fixed.set_max_size(300, 226);
        });
        assert_eq!(client.told(), [(300, 226, vec![])], "a window of one size");
        let _large = played.asked_for(&mut client, |large| large.set_min_size(1400, 0));
        assert_eq!(client.told(), [(1400, 800, vec![])]);
    }

    /// **Full screen is granted, and taken back**, at the size the window has; and maximised alike.
    #[test]
    fn full_screen_is_granted_and_taken_back() {
        use wayland_protocols::xdg::shell::client::xdg_toplevel::State as Told;
        let mut played = crate::input::played::a_host();
        let mut client = played.client();
        let (_, film) = played.window(&mut client);
        client.told();
        let mut answer = |asks: &dyn Fn()| {
            asks();
            played.turn(&mut client);
            client.told()
        };
        assert_eq!(answer(&|| film.toplevel.set_fullscreen(None)), [(64, 64, vec![Told::Fullscreen])]);
        assert_eq!(answer(&|| film.toplevel.unset_fullscreen()), [(64, 64, vec![])]);
        assert_eq!(answer(&|| film.toplevel.set_maximized()), [(64, 64, vec![Told::Maximized])]);
        assert_eq!(answer(&|| film.toplevel.unset_maximized()), [(64, 64, vec![])]);
        // One that asks before it is shown is told with the first word, at the first offer.
        let _starts_so = played.asked_for(&mut client, |starts_so| starts_so.set_fullscreen(None));
        assert_eq!(client.told(), [(1280, 800, vec![Told::Fullscreen])]);
    }

    /// **The screen is as large as the largest window**, an application's menus being kept on it, and small again after.
    #[test]
    fn the_screen_holds_every_window() {
        let mut played = crate::input::played::a_host();
        let mut client = played.client();
        let (_, window) = played.window(&mut client);
        let mut screen = |width, height| {
            played.drawn(&mut client, &window, width, height);
            played.host.fit_screen_to_windows();
            played.host.output.current_mode().expect("a mode").size
        };
        assert_eq!(screen(64, 64), DEFAULT_WINDOW_SIZE.into());
        assert_eq!(screen(1900, 1100), (2048, 1280).into());
        assert_eq!(screen(640, 480), DEFAULT_WINDOW_SIZE.into());
    }
}
