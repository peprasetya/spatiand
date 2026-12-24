//! **The host's windows that the room has put away**, and what each is told of it: the session
//! says the whole set whenever it changes (`ClientMessage::Away`), and the host makes no
//! pictures of a window in it -- nothing composed, encoded or sent (main.rs, where the windows to
//! encode are chosen) -- and tells its application xdg-shell's `suspended`, as the room tells a
//! window of its own that it puts away (the room's `Spatiand::tell_away`): one behaviour for an
//! application, in the room or on a host. Its frame callbacks go on as every window's, as in the
//! room; its sound goes on. The moment it leaves the set `suspended` is taken back, and main.rs
//! sends a key frame of it at once.
//!
//! **An X11 window is told nothing**: X has no such word (the room tells its own X11 windows
//! nothing either). Its pictures are not made, and the program draws on as before.
//!
//! The set is the session's: a session that attaches begins with none away, and one that leaves
//! takes its set with it (main.rs's `Joined` and `Left`).

use std::collections::BTreeSet;

use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel;
use spatiand_stream::WindowId;

use crate::state::Host;

/// The `xdg_wm_base` version from which a toplevel may be told `suspended`.
const SUSPENDED_SINCE: u32 = 6;

/// The session says these windows are away now, and no others: each told what has changed for it.
/// The windows that are back, for a key frame of each at once.
pub fn set(host: &mut Host, windows: &[WindowId]) -> Vec<WindowId> {
    let now: BTreeSet<WindowId> = windows.iter().copied().filter(|id| host.windows.iter().any(|t| t.id == *id)).collect();
    let gone: Vec<WindowId> = now.difference(&host.away).copied().collect();
    let back: Vec<WindowId> = host.away.difference(&now).copied().collect();
    if gone.is_empty() && back.is_empty() {
        return back;
    }
    host.away = now;
    for id in &gone {
        log::info!("window {} is away in the room: no pictures of it are made", id.0);
        tell(host, *id, true);
    }
    for id in &back {
        log::info!("window {} is shown again in the room", id.0);
        tell(host, *id, false);
    }
    back
}

/// A window that has gone from here is no longer in the set.
pub fn gone(host: &mut Host, id: WindowId) {
    host.away.remove(&id);
}

/// Tell a window's application whether it is away, in its next configure -- which carries the
/// size the window is, or the size the room asked while that is in flight (`crate::sizing`).
fn tell(host: &Host, id: WindowId, away: bool) {
    let Some(tracked) = host.windows.iter().find(|t| t.id == id) else { return };
    let Some(toplevel) = tracked.window.toplevel() else { return };
    if !told(toplevel.version(), away, toplevel.with_pending_state(|s| s.states.contains(xdg_toplevel::State::Suspended))) {
        return;
    }
    toplevel.with_pending_state(|s| {
        if away {
            s.states.set(xdg_toplevel::State::Suspended);
        } else {
            s.states.unset(xdg_toplevel::State::Suspended);
        }
    });
    // Before its first configure a window is told with that one, which carries what is pending.
    if toplevel.is_initial_configure_sent() {
        toplevel.send_pending_configure();
    }
}

/// Whether a toplevel of this `xdg_wm_base` version, told `suspended` or not as `was`, is to be
/// told `away`: not when that is what it was told, nor below version 6, which may not be sent it.
fn told(version: u32, away: bool, was: bool) -> bool {
    version >= SUSPENDED_SINCE && away != was
}

#[cfg(test)]
mod tests {
    use super::told;

    #[test]
    fn a_window_is_told_once_and_an_old_client_never() {
        assert!(told(6, true, false));
        assert!(told(7, false, true));
        assert!(!told(6, true, true), "told already");
        assert!(!told(5, true, false), "xdg_wm_base 5 has no such state");
    }
}
