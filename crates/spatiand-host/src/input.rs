//! Delivering what the buddy did to the window they did it to.
//!
//! The host is a compositor, so this is not injection: there is no virtual keyboard typing at
//! whatever happens to be focused, and no guessing which window a click belongs to. Each event
//! arrives naming its window and is delivered to that window's surface, exactly as a local
//! input device's event would be.
//!
//! That is the part a screen-capture streamer cannot do, and it is why the pointer lands in
//! the right place even when the session has moved the window somewhere else in the room: the
//! coordinates are the window's own.

use smithay::backend::input::{Axis, AxisSource, ButtonState, KeyState};
use smithay::input::keyboard::FilterResult;
use smithay::input::pointer::{AxisFrame, ButtonEvent, MotionEvent, RelativeMotionEvent};
use smithay::utils::{Point, SERIAL_COUNTER};
use spatiand_stream::{Input, WindowId};

use crate::state::Host;

/// Let go of everything a session left held, as it goes.
///
/// A link that drops mid-click leaves the application holding a button, and mid-keystroke
/// holding a key — which for an X11 client means it repeats until something releases it.
/// Nothing else will, so this does.
pub fn release_everything(host: &mut Host, time_ms: u32) {
    let held = std::mem::take(&mut host.held_buttons);
    let_go_of_buttons(host, held, time_ms);
    // The next session's pointer comes in somewhere else, and that is no movement: a locked one, which is told of movement
    // alone, was told of one across the window, and a game's view was thrown round by it.
    if let Some((_, _, last)) = &mut host.pointer_last {
        *last = None;
    }
    if let Some(keyboard) = host.seat.get_keyboard() {
        // **Every key still down is let go of, on the keyboard itself.** Taking the focus
        // away tells the client that had it that nothing is held, but the keyboard goes on
        // counting the key as down, and says so to whichever window is focused next: the
        // session that comes back finds Control or Shift held in the first window it types
        // in, with no release ever coming, since the press was the old connection's. Released
        // while the window still has the focus, so it hears each one as a release.
        let_go_of_keys(host, time_ms);
        // Keyboard focus going away is what tells a client its keys are no longer held; XWayland
        // turns it into the release an X11 client is waiting for.
        keyboard.set_focus(host, None, SERIAL_COUNTER.next_serial());
    }
}

fn let_go_of_buttons(host: &mut Host, held: Vec<(WindowId, u32)>, time: u32) {
    let Some(pointer) = host.seat.get_pointer().filter(|_| !held.is_empty()) else {
        return;
    };
    for (_, button) in held {
        pointer.button(host, &ButtonEvent { button, state: ButtonState::Released, serial: SERIAL_COUNTER.next_serial(), time });
    }
    pointer.frame(host);
    crate::x_server::at_a_button(&host.seat);
}

/// Every key that is down, as the window that has the keyboard hears it.
fn let_go_of_keys(host: &mut Host, time: u32) {
    let Some(keyboard) = host.seat.get_keyboard() else {
        return;
    };
    for key in keyboard.pressed_keys() {
        keyboard.input::<(), _>(host, key, KeyState::Released, SERIAL_COUNTER.next_serial(), time, |_, _, _| FilterResult::Forward);
    }
}

/// **A mouse button that is down in a window that goes is let go of with it**: a session says nothing more of it. The pointer
/// stayed that window's, and whatever it was over next heard neither of it nor of the next click. (Its keys the session does say.)
pub fn windows_gone(host: &mut Host, gone: &[WindowId]) {
    let held: Vec<_> = host.held_buttons.extract_if(.., |(window, _)| gone.contains(window)).collect();
    let_go_of_buttons(host, held, 0);
}

/// The session moved its keyboard: to one of the windows here, or off all of them.
///
/// **Nothing is down after it but what the session says is**, which is said anew with it of a Shift or a Control that is held
/// still. What was let go of elsewhere meanwhile nobody may ever say: Command-Tab on a Mac, out of a window of this host's, left
/// Control down here, and every key after it was a shortcut.
///
/// Acted on when it is said, not when the first key arrives: an application that has not yet
/// become the active window ignores a shortcut, so a first key that was Ctrl+Shift+V pasted
/// nothing. Off all of them is a real state too -- the buddy is typing somewhere else -- and
/// a window here that still believed itself active would draw a caret nobody is typing into.
pub fn focus(host: &mut Host, window: Option<WindowId>) {
    host.session_focus = window;
    let_go_of_keys(host, 0);
    let target = window.and_then(|w| {
        host.windows
            .iter()
            .find(|t| t.id == w)
            .map(|t| t.window.clone())
    });
    match target {
        Some(target) => {
            if let Some(surface) = crate::state::surface_of(&target) {
                focus_keyboard(host, &target, surface);
            }
        }
        None => {
            let Some(keyboard) = host.seat.get_keyboard() else {
                return;
            };
            if let Some(crate::state::KeyboardFocus::X11(old)) = keyboard.current_focus() {
                let _ = old.set_activated(false);
            }
            keyboard.set_focus(host, None, SERIAL_COUNTER.next_serial());
        }
    }
}

/// The surface at a point of a window, and where that surface's corner is: an X11 menu on it
/// first, then the window's own surfaces and Wayland popups.
pub(crate) fn under(
    host: &Host,
    window: WindowId,
    target: &smithay::desktop::Window,
    location: Point<f64, smithay::utils::Logical>,
) -> Option<(
    smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
    Point<f64, smithay::utils::Logical>,
)> {
    host.x11_menus_on(window)
        .iter()
        .rev()
        .find_map(|(menu, at)| {
            smithay::desktop::utils::under_from_surface_tree(
                menu,
                location,
                at.loc,
                smithay::desktop::WindowSurfaceType::ALL,
            )
        })
        .or_else(|| target.surface_under(location, smithay::desktop::WindowSurfaceType::ALL))
        .map(|(s, at)| (s, at.to_f64()))
}

/// Point the pointer at whatever is now under it, before a press or a scroll is passed on.
///
/// The pointer's surface is chosen when it moves, and a pointer held still goes on naming the
/// one it was over then. What is under it changes without it: Chrome draws parts of a page on
/// subsurfaces of its window that come and go as the page scrolls, and a menu or a tooltip
/// closes. A scroll goes to the surface the pointer names, so one that named a surface since
/// taken away went nowhere, and so did every one after it until the pointer moved (2026-11-13:
/// "quite often the scroll is not work" in Chrome). A desktop's compositor looks again whenever
/// the surfaces change; here it is looked at when it matters.
fn under_the_pointer_again(
    host: &mut Host,
    window: WindowId,
    target: &smithay::desktop::Window,
    surface: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
    time_ms: u32,
) {
    let Some(pointer) = host.seat.get_pointer() else {
        return;
    };
    let Some((held, _, Some(location))) = host.pointer_last.clone() else {
        return;
    };
    // A surface taken away is looked for again whatever it was; one still there, only where
    // the pointer was last in this window (its place in another means nothing here) and not
    // locked (a locked pointer stays with the surface that locked it).
    if smithay::utils::IsAlive::alive(&held) {
        let mut root = held.clone();
        while let Some(parent) = smithay::wayland::compositor::get_parent(&root) {
            root = parent;
        }
        let in_this_window = &root == surface
            || smithay::desktop::PopupManager::popups_for_surface(surface)
                .any(|(popup, _)| popup.wl_surface() == &root)
            || host.x11_menu_owner(&root).as_ref() == Some(surface);
        let locked = smithay::wayland::pointer_constraints::with_pointer_constraint(&held, &pointer, |constraint| {
            constraint.is_some_and(|c| c.is_active())
        });
        if !in_this_window || locked {
            return;
        }
    }
    let focus = under(host, window, target, location)
        .unwrap_or((surface.clone(), (0.0, 0.0).into()));
    if pointer.current_focus().as_ref() == Some(&focus.0) {
        return;
    }
    log::debug!("pointer: what was under it changed while it was still; pointed again");
    pointer.motion(
        host,
        Some(focus.clone()),
        &MotionEvent {
            location,
            serial: SERIAL_COUNTER.next_serial(),
            time: time_ms,
        },
    );
    pointer.frame(host);
    host.pointer_last = Some((focus.0, focus.1, Some(location)));
}

/// Apply one event to one window.
pub fn apply(host: &mut Host, window: WindowId, input: Input, time_ms: u32) {
    let target = host.windows.iter().find(|t| t.id == window).map(|t| t.window.clone());
    let Some((target, surface)) = target.and_then(|target| Some((target.clone(), crate::state::surface_of(&target)?))) else {
        // **What is let go of is let go of, whatever window it was for.** The keyboard is one for
        // every window, and a key still down on it after its window closed -- Control, when a
        // shortcut closed it -- was held for ever, every key after it a shortcut (2026-11-10).
        // (Nor is it lost where the window is there, and an X11 one has no surface yet or any more.)
        match input {
            Input::Key { code, pressed: false } => {
                if let Some(keyboard) = host.seat.get_keyboard() {
                    keyboard.input::<(), _>(
                        host,
                        smithay::input::keyboard::Keycode::from(code.wrapping_add(8)),
                        KeyState::Released,
                        SERIAL_COUNTER.next_serial(),
                        time_ms,
                        |_, _, _| FilterResult::Forward,
                    );
                }
            }
            Input::Button { button, pressed: false } => {
                let held = host.held_buttons.extract_if(.., |(_, held)| *held == button).collect();
                let_go_of_buttons(host, held, time_ms);
            }
            _ => {}
        }
        return;
    };

    match input {
        Input::Motion { x, y } => {
            let Some(pointer) = host.seat.get_pointer() else {
                return;
            };
            // The session's coordinates are the picture's, which starts at the window's
            // geometry — inside any shadow the client draws. The surface's own coordinates
            // start at the shadow's edge.
            let origin = target.geometry().loc;
            let location =
                Point::<f64, smithay::utils::Logical>::from((x + origin.x as f64, y + origin.y as f64));
            host.pointer_window = Some(window);
            // Whatever is under the point, menus first: a click on an open context menu is
            // for the menu, not for the page underneath it.
            let focus = under(host, window, &target, location)
                .unwrap_or((surface, (0.0, 0.0).into()));
            // How far it moved, for relative motion: the whole of what a locked pointer is
            // told, and alongside every absolute move otherwise, as a real mouse gives both.
            let delta = host
                .pointer_last
                .as_ref()
                .and_then(|(_, _, last)| *last)
                .map(|last| location - last)
                .unwrap_or_default();
            // Locked -- see `PointerConstraintsHandler` in state.rs -- the pointer stays where
            // it is and only the movement is passed on.
            let locked = host.pointer_last.as_ref().is_some_and(|(held, _, _)| {
                pointer.current_focus().as_ref() == Some(held)
                    && smithay::wayland::pointer_constraints::with_pointer_constraint(
                        held,
                        &pointer,
                        |constraint| {
                            constraint.is_some_and(|c| {
                                c.is_active()
                                    && matches!(
                                        &*c,
                                        smithay::wayland::pointer_constraints::PointerConstraint::Locked(_)
                                    )
                            })
                        },
                    )
            });
            {
                use std::sync::atomic::{AtomicBool, Ordering};
                static WAS_LOCKED: AtomicBool = AtomicBool::new(false);
                if WAS_LOCKED.swap(locked, Ordering::Relaxed) != locked {
                    log::info!("pointer: {}", if locked { "locked; passing movement on as relative only" } else { "unlocked" });
                }
            }
            if locked {
                let (held, origin, _) = host.pointer_last.clone().expect("locked implies a last");
                pointer.relative_motion(
                    host,
                    Some((held.clone(), origin)),
                    &RelativeMotionEvent {
                        delta,
                        delta_unaccel: delta,
                        utime: time_ms as u64 * 1000,
                    },
                );
                pointer.frame(host);
                host.pointer_last = Some((held, origin, Some(location)));
                return;
            }
            // **Coming onto a surface is not a movement on it.** Its place there comes with the enter,
            // and the enter is all a client is told: with a relative movement in the same frame and
            // no absolute one, Xwayland takes it for more movement and adds it to the place, so the
            // first click after the pointer jumped onto a window or a menu landed as far again past
            // it (2026-12-22, found with a program whose X11 events were watched).
            let entering = pointer.current_focus().as_ref() != Some(&focus.0);
            pointer.motion(
                host,
                Some(focus.clone()),
                &MotionEvent {
                    location,
                    serial: SERIAL_COUNTER.next_serial(),
                    time: time_ms,
                },
            );
            if delta != Point::default() && !entering {
                pointer.relative_motion(
                    host,
                    Some(focus.clone()),
                    &RelativeMotionEvent {
                        delta,
                        delta_unaccel: delta,
                        utime: time_ms as u64 * 1000,
                    },
                );
            }
            pointer.frame(host);
            // A lock asked for before the pointer arrived is granted now it has.
            smithay::wayland::pointer_constraints::with_pointer_constraint(
                &focus.0,
                &pointer,
                |constraint| {
                    if let Some(constraint) = constraint {
                        if !constraint.is_active() {
                            constraint.activate();
                        }
                    }
                },
            );
            host.pointer_last = Some((focus.0, focus.1, Some(location)));
        }
        Input::Leave => {
            // Coming back in is a new position, not a movement from where it left.
            host.pointer_last = None;
            let Some(pointer) = host.seat.get_pointer() else {
                return;
            };
            // Focus of `None` is how a pointer leaves; the location goes with it and is not
            // read by anything once there is nothing under it.
            pointer.motion(
                host,
                None,
                &MotionEvent {
                    location: (0.0, 0.0).into(),
                    serial: SERIAL_COUNTER.next_serial(),
                    time: time_ms,
                },
            );
            pointer.frame(host);
        }
        Input::Button { button, pressed } => {
            let Some(pointer) = host.seat.get_pointer() else {
                return;
            };
            under_the_pointer_again(host, window, &target, &surface, time_ms);
            // A press anywhere but on a menu closes the menus, as it does on a desktop. The
            // host takes no popup grabs, so nothing else would ever tell the client its menu
            // is over.
            log::debug!(
                "window {}: button {button:#x} {}",
                window.0,
                if pressed { "pressed" } else { "released" }
            );
            if pressed {
                // Up to the surface the menu *is*: a menu's items can be drawn on a
                // subsurface of it, and a press on one of those is still a press on the menu.
                let on_menu = pointer.current_focus().is_some_and(|mut focused| {
                    while let Some(parent) = smithay::wayland::compositor::get_parent(&focused) {
                        focused = parent;
                    }
                    host.popups.find_popup(&focused).is_some()
                });
                log::debug!(
                    "window {}: press {} a menu",
                    window.0,
                    if on_menu { "on" } else { "outside" }
                );
                if !on_menu {
                    let open: Vec<_> = smithay::desktop::PopupManager::popups_for_surface(&surface)
                        .map(|(popup, _)| popup)
                        .collect();
                    for popup in open.iter().rev() {
                        let _ = smithay::desktop::PopupManager::dismiss_popup(&surface, popup);
                    }
                }
            }
            host.held_buttons.retain(|(_, held)| *held != button);
            if pressed {
                host.held_buttons.push((window, button));
            }
            pointer.button(
                host,
                &ButtonEvent {
                    button,
                    state: if pressed {
                        ButtonState::Pressed
                    } else {
                        ButtonState::Released
                    },
                    serial: SERIAL_COUNTER.next_serial(),
                    time: time_ms,
                },
            );
            pointer.frame(host);
            crate::x_server::at_a_button(&host.seat);
        }
        Input::Scroll {
            horizontal,
            vertical,
        } => {
            let Some(pointer) = host.seat.get_pointer() else {
                return;
            };
            under_the_pointer_again(host, window, &target, &surface, time_ms);
            crate::x_server::before_a_scroll(&host.seat.clone(), host, time_ms);
            // And in notches, 15 each, as the room says a wheel's to its own applications: X11 counts one from the
            // length alone at 10, and a wheel turned by three notches was five.
            let mut frame = AxisFrame::new(time_ms).source(AxisSource::Wheel);
            let notches = |length: f64| (length / 15.0 * 120.0).round() as i32;
            if horizontal != 0.0 {
                frame = frame.value(Axis::Horizontal, horizontal).v120(Axis::Horizontal, notches(horizontal));
            }
            if vertical != 0.0 {
                frame = frame.value(Axis::Vertical, vertical).v120(Axis::Vertical, notches(vertical));
            }
            pointer.axis(host, frame);
            pointer.frame(host);
        }
        // A pad's scroll as a touchpad's: exact, and flung on by the application when it stops.
        Input::FingerScroll {
            horizontal,
            vertical,
        } => {
            let Some(pointer) = host.seat.get_pointer() else {
                return;
            };
            under_the_pointer_again(host, window, &target, &surface, time_ms);
            crate::x_server::before_a_scroll(&host.seat.clone(), host, time_ms);
            let mut frame = AxisFrame::new(time_ms).source(AxisSource::Finger);
            if horizontal != 0.0 {
                frame = frame.value(Axis::Horizontal, horizontal);
            }
            if vertical != 0.0 {
                frame = frame.value(Axis::Vertical, vertical);
            }
            pointer.axis(host, frame);
            pointer.frame(host);
        }
        Input::ScrollStop => {
            let Some(pointer) = host.seat.get_pointer() else {
                return;
            };
            let frame = AxisFrame::new(time_ms).source(AxisSource::Finger).stop(Axis::Vertical).stop(Axis::Horizontal);
            pointer.axis(host, frame);
            pointer.frame(host);
        }
        Input::Text { character } => {
            // Typed as the session's own room types it into a program of its own: handed over
            // as text where the program takes text, else on a spare key of the keymap made to
            // mean this character (`typed_text`).
            focus_keyboard(host, &target, surface);
            let seat = host.seat.clone();
            crate::typed_text::type_text(&seat, host, &character.to_string(), time_ms);
        }
        Input::Key { code, pressed } => {
            let Some(keyboard) = host.seat.get_keyboard() else {
                return;
            };
            // Focus follows the keys as well as `ClientMessage::Focus`: a key is never meant
            // for any other window, whatever the session has or has not said.
            focus_keyboard(host, &target, surface);
            // A spare key of the text this host was given to type (an F13 or a Yen pressed in
            // the session) means what it says on it again (`typed_text::real_key`).
            let seat = host.seat.clone();
            crate::typed_text::real_key(&seat, host, code, pressed);
            let serial = SERIAL_COUNTER.next_serial();
            keyboard.input::<(), _>(
                host,
                // The wire carries evdev codes; smithay's keyboard takes XKB codes, which are
                // eight above them for reasons inherited from X11 (its own libinput backend
                // adds the same 8). Subtracting instead shifted every key two rows of the
                // table down: P arrived as 8.
                smithay::input::keyboard::Keycode::from(code.wrapping_add(8)),
                if pressed {
                    KeyState::Pressed
                } else {
                    KeyState::Released
                },
                serial,
                time_ms,
                |_, _, _| FilterResult::Forward,
            );
        }
    }
}

/// Give a window the keyboard, if it does not have it already.
///
/// The window the session names is the window the buddy is using. An X11 window is focused as
/// itself, raised and activated; see `state::KeyboardFocus`.
fn focus_keyboard(
    host: &mut Host,
    target: &smithay::desktop::Window,
    surface: smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
) {
    let Some(keyboard) = host.seat.get_keyboard() else {
        return;
    };
    let wanted = match target.x11_surface() {
        Some(x11) => crate::state::KeyboardFocus::X11(x11.clone()),
        None => crate::state::KeyboardFocus::Wayland(surface),
    };
    if keyboard.current_focus().as_ref() == Some(&wanted) {
        return;
    }
    if let Some(crate::state::KeyboardFocus::X11(old)) = keyboard.current_focus() {
        let _ = old.set_activated(false);
    }
    if let crate::state::KeyboardFocus::X11(x11) = &wanted {
        if let Some(wm) = host.xwm.as_mut() {
            let _ = wm.raise_window(x11);
        }
        let _ = x11.set_activated(true);
    }
    keyboard.set_focus(host, Some(wanted), SERIAL_COUNTER.next_serial());
}

/// A client of this host's own compositor, in the test's own thread: what a window's application is told.
#[cfg(test)]
pub(crate) mod played {
    use super::*;
    use crate::state::ClientState;
    use smithay::reexports::calloop::EventLoop;
    use smithay::reexports::wayland_server::Display;
    use spatiand_proto::client::{spatiand_xr_surface_v1, spatiand_xr_v1};
    use std::os::fd::{AsFd, FromRawFd, OwnedFd};
    use wayland_client::protocol::{wl_buffer, wl_callback, wl_compositor, wl_pointer, wl_registry, wl_seat, wl_shm, wl_shm_pool, wl_surface};
    use wayland_client::{delegate_noop, Connection, Dispatch, EventQueue, Proxy, QueueHandle};
    use wayland_protocols::wp::pointer_constraints::zv1::client::{zwp_locked_pointer_v1, zwp_pointer_constraints_v1};
    use wayland_protocols::wp::relative_pointer::zv1::client::{zwp_relative_pointer_manager_v1, zwp_relative_pointer_v1};
    use wayland_protocols::xdg::shell::client::{xdg_popup, xdg_positioner, xdg_surface, xdg_toplevel, xdg_wm_base};

    /// A host with nothing to draw with and nobody attached, and nothing run but what a test asks of it.
    pub struct Played {
        event_loop: EventLoop<'static, Host>,
        display: Display<Host>,
        pub host: Host,
    }

    pub fn a_host() -> Played {
        let event_loop = EventLoop::<'static, Host>::try_new().expect("an event loop");
        let mut display = Display::<Host>::new().expect("a display");
        let host = Host::new(&mut display, &event_loop.handle());
        Played { event_loop, display, host }
    }

    #[derive(Default)]
    struct Seen {
        globals: Vec<(u32, String, u32)>,
        /// Where the pointer was said to be on its windows, and how far to have moved.
        places: Vec<(f64, f64)>,
        moved: Vec<(f64, f64)>,
        /// The wheel's notches, down.
        notches: Vec<i32>,
        /// What its windows were told to be: across, down, and in which states.
        told: Vec<(i32, i32, Vec<xdg_toplevel::State>)>,
        /// Where its menus were told to be: from their window's corner, and how large.
        placed: Vec<(i32, i32, i32, i32)>,
        /// The latest entering of the pointer, which a picture for it is set by; and how often it was told to draw it again.
        entered: u32,
        drawn_again: u32,
    }

    pub struct Client {
        /// What the host knows it by.
        id: smithay::reexports::wayland_server::backend::ClientId,
        connection: Connection,
        queue: EventQueue<Seen>,
        registry: wl_registry::WlRegistry,
        seen: Seen,
        /// What it has the pointer's picture on.
        pointer: Option<wl_surface::WlSurface>,
    }

    impl Played {
        pub fn client(&mut self) -> Client {
            let (server, client) = std::os::unix::net::UnixStream::pair().expect("a socket pair");
            let id = self.display.handle().insert_client(server, std::sync::Arc::new(ClientState::default())).expect("the client").id();
            let connection = Connection::from_socket(client).expect("a connection");
            let queue = connection.new_event_queue();
            let registry = connection.display().get_registry(&queue.handle(), ());
            let mut client = Client { id, connection, queue, registry, seen: Seen::default(), pointer: None };
            self.turn(&mut client);
            client
        }

        /// What each side has to say, said and answered, a few times over.
        pub fn turn(&mut self, client: &mut Client) {
            for _ in 0..4 {
                client.connection.flush().expect("the client's requests sent");
                self.display.dispatch_clients(&mut self.host).expect("the host's dispatch");
                self.display.flush_clients().expect("the host's events sent");
                if let Some(guard) = client.queue.prepare_read() {
                    let _ = guard.read();
                }
                client.queue.dispatch_pending(&mut client.seen).expect("the client's dispatch");
            }
        }

        /// Everything that comes, by the event loop, until this is so.
        pub fn until(&mut self, what: &str, mut is: impl FnMut(&Host) -> bool) {
            let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while !is(&self.host) {
                assert!(std::time::Instant::now() < end, "waited for in vain: {what}");
                self.event_loop.dispatch(Some(std::time::Duration::from_millis(5)), &mut self.host).expect("a turn of the loop");
                self.display.dispatch_clients(&mut self.host).expect("the host's dispatch");
                self.host.go_on_with_the_known();
                self.display.flush_clients().expect("the host's events sent");
            }
        }

        /// The client has gone, whether it said so or not. (The host hears of that a moment later where another test
        /// starts a program just now: that has a copy of the client's end, until it is what it is to be.)
        pub fn hangs_up(&mut self, client: Client) {
            let id = client.id.clone();
            drop(client);
            let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while self.display.handle().backend_handle().get_client_data(id.clone()).is_ok() {
                assert!(std::time::Instant::now() < end, "the host still has the client");
                self.display.dispatch_clients(&mut self.host).expect("the host's dispatch");
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }

        /// A window of the client's, with a picture in it.
        pub fn window(&mut self, client: &mut Client) -> (WindowId, Shown) {
            let shown = self.asked_for(client, |_| ());
            self.drawn(client, &shown, 64, 64);
            (self.host.windows.last().expect("the host's window").id, shown)
        }

        /// A window that says this of itself and asks what it is to be, with nothing in it yet.
        pub fn asked_for(&mut self, client: &mut Client, says: impl FnOnce(&xdg_toplevel::XdgToplevel)) -> Shown {
            let qh = client.queue.handle();
            let compositor: wl_compositor::WlCompositor = client.bind("wl_compositor", 4);
            let wm: xdg_wm_base::XdgWmBase = client.bind("xdg_wm_base", 3);
            let surface = compositor.create_surface(&qh, ());
            let xdg = wm.get_xdg_surface(&surface, &qh, ());
            let toplevel = xdg.get_toplevel(&qh, ());
            says(&toplevel);
            surface.commit();
            self.turn(client);
            Shown { surface, xdg, toplevel }
        }

        /// A menu of the window's, asked for to the right of and below this place, which may be moved and made smaller as is
        /// needed: where it was told to be, with a picture in it that is so large. It is there for as long as it is kept.
        pub fn menu(&mut self, client: &mut Client, shown: &Shown, at: (i32, i32), size: (i32, i32)) -> ((i32, i32, i32, i32), Menu) {
            self.menu_of(client, &shown.xdg, at, size, 0)
        }

        /// The same of what may be a menu itself, and all of it this colour.
        pub fn menu_of(&mut self, client: &mut Client, parent: &xdg_surface::XdgSurface, at: (i32, i32), size: (i32, i32), colour: u32) -> ((i32, i32, i32, i32), Menu) {
            let qh = client.queue.handle();
            let compositor: wl_compositor::WlCompositor = client.bind("wl_compositor", 4);
            let wm: xdg_wm_base::XdgWmBase = client.bind("xdg_wm_base", 3);
            let positioner = wm.create_positioner(&qh, ());
            positioner.set_size(size.0, size.1);
            positioner.set_anchor_rect(at.0, at.1, 1, 1);
            positioner.set_anchor(xdg_positioner::Anchor::TopLeft);
            positioner.set_gravity(xdg_positioner::Gravity::BottomRight);
            positioner.set_constraint_adjustment(xdg_positioner::ConstraintAdjustment::all());
            let surface = compositor.create_surface(&qh, ());
            let xdg = wm.get_xdg_surface(&surface, &qh, ());
            let menu = Menu { popup: xdg.get_popup(Some(parent), &positioner, &qh, ()), xdg, surface };
            menu.surface.commit();
            self.turn(client);
            let told = client.seen.placed.pop().expect("told where to be");
            self.painted(client, &menu.surface, (told.2, told.3), None, |_, _| colour);
            (told, menu)
        }

        /// The pointer over its windows is a picture of this size, all of it black, and points with the fourth of its fifth
        /// row; or there is none.
        pub fn points_with(&mut self, client: &mut Client, pointer: &wl_pointer::WlPointer, size: Option<(i32, i32)>) {
            let qh = client.queue.handle();
            let surface = match client.pointer.take() {
                Some(surface) => surface,
                None => client.bind::<wl_compositor::WlCompositor>("wl_compositor", 4).create_surface(&qh, ()),
            };
            client.pointer = Some(surface.clone());
            pointer.set_cursor(client.seen.entered, size.map(|_| &surface), 3, 4);
            if let Some((width, height)) = size {
                surface.frame(&qh, ());
                self.drawn_in(client, &surface, width, height);
            }
            self.turn(client);
        }

        /// A picture of this size in it.
        pub fn drawn(&mut self, client: &mut Client, shown: &Shown, width: i32, height: i32) {
            self.drawn_in(client, &shown.surface, width, height);
        }

        fn drawn_in(&mut self, client: &mut Client, surface: &wl_surface::WlSurface, width: i32, height: i32) {
            self.painted(client, surface, (width, height), None, |_, _| 0);
        }

        /// A picture of this size in it, `0xRRGGBB` each of its pixels, and which part of it is said to be another than before.
        pub fn painted(&mut self, client: &mut Client, surface: &wl_surface::WlSurface, (width, height): (i32, i32), changed: Option<[i32; 4]>, colour: impl Fn(i32, i32) -> u32) {
            let qh = client.queue.handle();
            let shm: wl_shm::WlShm = client.bind("wl_shm", 1);
            // SAFETY: a new descriptor, owned from here.
            let mut file = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(libc::memfd_create(c"played".as_ptr(), libc::MFD_CLOEXEC)) });
            let pixels: Vec<u8> = (0..width * height).flat_map(|i| colour(i % width, i / width).to_le_bytes()).collect();
            std::io::Write::write_all(&mut file, &pixels).expect("the picture's memory");
            let pool = shm.create_pool(file.as_fd(), width * height * 4, &qh, ());
            let buffer = pool.create_buffer(0, width, height, width * 4, wl_shm::Format::Xrgb8888, &qh, ());
            surface.attach(Some(&buffer), 0, 0);
            if let Some([x, y, across, down]) = changed {
                surface.damage_buffer(x, y, across, down);
            }
            surface.commit();
            self.turn(client);
        }
    }

    pub struct Shown {
        pub surface: wl_surface::WlSurface,
        pub xdg: xdg_surface::XdgSurface,
        pub toplevel: xdg_toplevel::XdgToplevel,
    }

    pub struct Menu {
        popup: xdg_popup::XdgPopup,
        pub xdg: xdg_surface::XdgSurface,
        surface: wl_surface::WlSurface,
    }

    impl Drop for Menu {
        fn drop(&mut self) {
            self.popup.destroy();
            self.xdg.destroy();
            self.surface.destroy();
        }
    }

    impl Client {
        fn bind<I: Proxy + 'static>(&self, interface: &str, most: u32) -> I
        where
            Seen: Dispatch<I, ()>,
        {
            let (name, _, version) = self.seen.globals.iter().find(|(_, i, _)| i == interface).cloned().expect("the global");
            self.registry.bind::<I, (), Seen>(name, version.min(most), &self.queue.handle(), ())
        }

        /// It listens to the pointer, and locks it on this window as a game does, for as long as these are kept.
        pub fn locks_the_pointer(&self, shown: &Shown) -> impl Sized {
            let qh = self.queue.handle();
            let seat: wl_seat::WlSeat = self.bind("wl_seat", 5);
            let relative: zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1 = self.bind("zwp_relative_pointer_manager_v1", 1);
            let constraints: zwp_pointer_constraints_v1::ZwpPointerConstraintsV1 = self.bind("zwp_pointer_constraints_v1", 1);
            let pointer = seat.get_pointer(&qh, ());
            let lock = constraints.lock_pointer(&shown.surface, &pointer, None, zwp_pointer_constraints_v1::Lifetime::Persistent, &qh, ());
            (relative.get_relative_pointer(&pointer, &qh, ()), lock, pointer)
        }

        /// It listens to the pointer.
        pub fn listens(&self) -> wl_pointer::WlPointer {
            self.bind::<wl_seat::WlSeat>("wl_seat", 5).get_pointer(&self.queue.handle(), ())
        }

        /// The notches told since this was last asked.
        pub fn notches(&mut self) -> Vec<i32> {
            std::mem::take(&mut self.seen.notches)
        }

        /// The places and the movements told since this was last asked.
        pub fn pointed(&mut self) -> (Vec<(f64, f64)>, Vec<(f64, f64)>) {
            (std::mem::take(&mut self.seen.places), std::mem::take(&mut self.seen.moved))
        }

        /// How often it was told to draw the pointer again since this was last asked.
        pub fn drawn_again(&mut self) -> u32 {
            std::mem::take(&mut self.seen.drawn_again)
        }

        /// What its windows were told to be since this was last asked.
        pub fn told(&mut self) -> Vec<(i32, i32, Vec<xdg_toplevel::State>)> {
            std::mem::take(&mut self.seen.told)
        }

        pub fn xr(&self, shown: &Shown) -> spatiand_xr_surface_v1::SpatiandXrSurfaceV1 {
            let xr: spatiand_xr_v1::SpatiandXrV1 = self.bind("spatiand_xr_v1", 5);
            xr.get_xr_surface(&shown.surface, &self.queue.handle(), ())
        }
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for Seen {
        fn event(seen: &mut Self, _: &wl_registry::WlRegistry, event: wl_registry::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
            if let wl_registry::Event::Global { name, interface, version } = event {
                seen.globals.push((name, interface, version));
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
                let states = states.chunks_exact(4).filter_map(|n| u32::from_ne_bytes([n[0], n[1], n[2], n[3]]).try_into().ok());
                seen.told.push((width, height, states.collect()));
            }
        }
    }

    impl Dispatch<xdg_popup::XdgPopup, ()> for Seen {
        fn event(seen: &mut Self, _: &xdg_popup::XdgPopup, event: xdg_popup::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
            if let xdg_popup::Event::Configure { x, y, width, height } = event {
                seen.placed.push((x, y, width, height));
            }
        }
    }

    impl Dispatch<wl_pointer::WlPointer, ()> for Seen {
        fn event(seen: &mut Self, _: &wl_pointer::WlPointer, event: wl_pointer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
            if let wl_pointer::Event::Enter { surface_x, surface_y, .. } | wl_pointer::Event::Motion { surface_x, surface_y, .. } = event {
                seen.places.push((surface_x, surface_y));
            }
            if let wl_pointer::Event::Enter { serial, .. } = event {
                seen.entered = serial;
            }
            if let wl_pointer::Event::AxisDiscrete { discrete, .. } = event {
                seen.notches.push(discrete);
            }
        }
    }

    impl Dispatch<wl_callback::WlCallback, ()> for Seen {
        fn event(seen: &mut Self, _: &wl_callback::WlCallback, _: wl_callback::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
            seen.drawn_again += 1;
        }
    }

    impl Dispatch<zwp_relative_pointer_v1::ZwpRelativePointerV1, ()> for Seen {
        fn event(seen: &mut Self, _: &zwp_relative_pointer_v1::ZwpRelativePointerV1, event: zwp_relative_pointer_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
            if let zwp_relative_pointer_v1::Event::RelativeMotion { dx, dy, .. } = event {
                seen.moved.push((dx, dy));
            }
        }
    }

    delegate_noop!(Seen: ignore wl_seat::WlSeat);
    delegate_noop!(Seen: ignore zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1);
    delegate_noop!(Seen: ignore zwp_pointer_constraints_v1::ZwpPointerConstraintsV1);
    delegate_noop!(Seen: ignore zwp_locked_pointer_v1::ZwpLockedPointerV1);
    delegate_noop!(Seen: ignore wl_compositor::WlCompositor);
    delegate_noop!(Seen: ignore wl_surface::WlSurface);
    delegate_noop!(Seen: ignore wl_shm::WlShm);
    delegate_noop!(Seen: ignore wl_shm_pool::WlShmPool);
    delegate_noop!(Seen: ignore wl_buffer::WlBuffer);
    delegate_noop!(Seen: ignore xdg_wm_base::XdgWmBase);
    delegate_noop!(Seen: ignore xdg_positioner::XdgPositioner);
    delegate_noop!(Seen: ignore spatiand_xr_v1::SpatiandXrV1);
    delegate_noop!(Seen: ignore spatiand_xr_surface_v1::SpatiandXrSurfaceV1);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **A game that has the pointer locked is told of movement alone**, and where the pointer of a session comes in is none:
    /// from where the last session's was left it is any distance, and threw the game's view round.
    #[test]
    fn where_a_sessions_pointer_comes_in_is_no_movement_for_a_locked_one() {
        let mut played = played::a_host();
        let mut client = played.client();
        let (game, shown) = played.window(&mut client);
        let _locked = client.locks_the_pointer(&shown);
        played.turn(&mut client);
        let mut points = |played: &mut played::Played, to: [(f64, f64); 2]| {
            for (x, y) in to {
                apply(&mut played.host, game, Input::Motion { x, y }, 0);
            }
            played.turn(&mut client);
            client.pointed()
        };
        assert_eq!(points(&mut played, [(10.0, 10.0), (12.0, 11.0)]), (vec![(10.0, 10.0)], vec![(2.0, 1.0)]));
        release_everything(&mut played.host, 0);
        // It comes in, and moves by three: that is all there is to tell, and never a place, as the pointer is locked still.
        let (places, moved) = points(&mut played, [(50.0, 60.0), (53.0, 60.0)]);
        assert_eq!(places, []);
        assert_eq!(moved.into_iter().filter(|moved| *moved != (0.0, 0.0)).collect::<Vec<_>>(), [(3.0, 0.0)]);
    }

    /// **A wheel's notch is one notch**, however far it goes in pixels.
    #[test]
    fn a_wheel_is_told_in_its_notches() {
        let mut played = played::a_host();
        let mut client = played.client();
        let (page, _shown) = played.window(&mut client);
        let _pointer = client.listens();
        played.turn(&mut client);
        apply(&mut played.host, page, Input::Motion { x: 10.0, y: 10.0 }, 0);
        for vertical in [15.0, 15.0, -30.0] {
            apply(&mut played.host, page, Input::Scroll { horizontal: 0.0, vertical }, 0);
        }
        played.turn(&mut client);
        assert_eq!(client.notches(), [1, 1, -2]);
    }

    /// **A key whose letting go never came is up once the keyboard goes elsewhere**, or nowhere, and once the session has left:
    /// Shift, held for ever, made a selection of every click.
    #[test]
    fn a_shift_whose_release_was_lost_is_not_held_for_ever() {
        const SHIFT: u32 = 42;
        let mut played = played::a_host();
        let mut client = played.client();
        let (one, _shown) = played.window(&mut client);
        let (other, _shown) = played.window(&mut client);
        let keyboard = played.host.seat.get_keyboard().unwrap();
        let held = || (keyboard.pressed_keys().len(), keyboard.modifier_state().shift);
        let elsewhere: [fn(&mut Host, WindowId); 3] =
            [|host, other| focus(host, Some(other)), |host, _| focus(host, None), |host, _| release_everything(host, 0)];
        for goes in elsewhere {
            focus(&mut played.host, Some(one));
            apply(&mut played.host, one, Input::Key { code: SHIFT, pressed: true }, 0);
            assert_eq!(held(), (1, true));
            goes(&mut played.host, other);
            assert_eq!(held(), (0, false));
        }
        // One that is held still is said anew, and counts.
        focus(&mut played.host, Some(other));
        apply(&mut played.host, other, Input::Key { code: SHIFT, pressed: true }, 0);
        assert_eq!(held(), (1, true));
    }

    /// **A button that is down in a window that closes does not keep the pointer there**: the window beside it has it.
    #[test]
    fn a_button_down_in_a_window_that_closes_is_let_go_of() {
        let mut played = played::a_host();
        let mut client = played.client();
        let (question, shown) = played.window(&mut client);
        let (page, _shown) = played.window(&mut client);
        let _pointer = client.listens();
        played.turn(&mut client);
        apply(&mut played.host, question, Input::Motion { x: 10.0, y: 10.0 }, 0);
        apply(&mut played.host, question, Input::Button { button: 0x110, pressed: true }, 0);
        played.turn(&mut client);
        client.pointed();
        shown.toplevel.destroy();
        played.turn(&mut client);
        assert!(played.host.windows.iter().all(|window| window.id != question));
        assert_eq!(played.host.held_buttons, []);
        // (And said of it after all, as an older session may: nothing more.)
        apply(&mut played.host, question, Input::Button { button: 0x110, pressed: false }, 0);
        apply(&mut played.host, page, Input::Motion { x: 20.0, y: 30.0 }, 0);
        played.turn(&mut client);
        assert_eq!(client.pointed().0, [(20.0, 30.0)]);
    }
}
