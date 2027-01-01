//! The Mac without glasses: Spatiand's own applications as windows on the Mac's desktop.
//!
//! In 2D mode the app shows a host's windows itself (`RemoteWindow.swift`), and Spatiand's own
//! applications -- SpatiMesh, SpatiReel and the rest -- still need what they are written
//! against, which is this compositor. So the session runs with nothing to draw into (the
//! glasses' slot empty), and each of its windows is handed to the app to be shown as an
//! ordinary Mac window: the picture the application drew, which is an `IOSurface` already
//! (`spatiand_app::gl::mac`), named by number, and the window's title. The app sends back what
//! the mouse and keyboard did to that window, its new size when it is resized, and its close
//! button; they are given to the window here as the room's own seat would give them.
//!
//! Plugged in, the glasses take over the same windows: [`sp_desk`] off, and the app hands the
//! session the glasses' screen, as it would have at the start. Nothing is restarted.
//!
//! Unplugged, the other way: the session goes on with nothing to draw into, as the Deck's does,
//! and its windows wait in it -- put aside ([`sp_desk_park`]), not shown on the Mac, as a room
//! full of windows arriving on the desktop at once is not what taking the glasses off means.
//! The app lists them ([`sp_desk_parked`]) and one is brought to the Mac when asked for
//! ([`sp_desk_pull`]). One that an application put aside opens afterwards by itself waits with them,
//! until the buddy asks for that application here ([`super::aside`] is the rule, [`asked_for`] who
//! asks); one of an application started afterwards is the Mac's at once, as in 2D mode from the start.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{c_char, CStr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use smithay::backend::input::{Axis, AxisSource, ButtonState, KeyState};
use smithay::backend::renderer::utils::{with_renderer_surface_state, CommitCounter};
use smithay::input::keyboard::{FilterResult, Keycode};
use smithay::input::pointer::{AxisFrame, ButtonEvent, MotionEvent};
use smithay::utils::{Point, SERIAL_COUNTER};
use smithay::wayland::seat::WaylandFocus;

use super::aside::{Aside, LinkOpens, Open};
use super::ffi::{self, Asked};
use crate::state::AppKey;

static ON: AtomicBool = AtomicBool::new(false);
/// The windows there are as 2D mode next comes on are put aside, not shown.
static PARK: AtomicBool = AtomicBool::new(false);
/// The windows put aside, as the app may list them: id, title, and whether it was the one the
/// buddy was using.
static PARKED: Mutex<Vec<(u32, String, bool)>> = Mutex::new(Vec::new());

/// Whether the session's windows are the Mac's to show.
pub fn on() -> bool {
    ON.load(Ordering::SeqCst)
}

/// Whether 2D mode has begun on the compositor's thread and not yet ended there: from then the
/// Mac shows the session's windows, put away in the room or not, and none is told it is away
/// (`Spatiand::tell_away`, asked of every window as this changes).
static SHOWING: AtomicBool = AtomicBool::new(false);

pub fn showing() -> bool {
    SHOWING.load(Ordering::SeqCst)
}

/// What the app says happened to one of the windows it shows. Positions and sizes are in the
/// window's own pixels, from its top left: the Mac window is as many points as the picture is
/// pixels.
enum Input {
    Motion(u32, f64, f64),
    Leave(u32),
    Button(u32, u32, bool),
    /// Across and down, in the pixels the page moves; `true` for a wheel's notches.
    Scroll(u32, f64, f64, bool),
    Key(u32, u32, bool),
    Focus(u32, bool),
    Pinch(u32, f32),
    Resize(u32, i32, i32),
    Close(u32),
    Launch(String),
    /// A link for SpatiMesh (`sp_open_link`).
    Link(String),
    /// A window put aside, brought to the Mac.
    Pull(u32),
}

static INPUT: Mutex<Vec<Input>> = Mutex::new(Vec::new());

fn queue(input: Input) {
    INPUT.lock().unwrap().push(input);
    // Done on the loop's next pass: now, as it sleeps between.
    crate::wake::room();
}

/// What the app has been told of a window, so that only what changed is told again.
struct Told {
    window: smithay::desktop::Window,
    title: String,
    size: (i32, i32),
    commit: Option<CommitCounter>,
    picture: Option<u32>,
    /// The inside of a place in another window (`crate::embed`): that window's id and the
    /// place's rectangle, as last said. Shown in that window's Mac window, not one of its own.
    inside: Option<(u32, crate::embed::Rect)>,
}

#[derive(Default)]
struct Desk {
    told: HashMap<u32, Told>,
    /// Was on at the last tick: going off lets the app's windows go, coming on tells them all.
    was_on: bool,
    started: Option<Instant>,
    last_frames: Option<Instant>,
    /// Keys held down, to be let go when their window loses the keyboard: a Mac window that
    /// loses it never hears the key come up.
    held: Vec<u32>,
    /// The window the keyboard is on, as the app last said.
    keyboard: Option<u32>,
    /// The window the Mac's pointer was last in, and where in it.
    pointer_at: Option<(u32, f64, f64)>,
    /// Put aside as the glasses went, and what those applications open by themselves since: not
    /// the Mac's until asked for.
    aside: Aside<AppKey>,
    /// The one of them the buddy was using.
    active: Option<u32>,
    last_listed: Option<Instant>,
    /// When a pass is next wanted with nothing else happening: the frames or the list held back
    /// for their pace ([`due`]).
    due: Option<Instant>,
    /// A trackpad's swipe kept to the way it began, as in the room (`spatiand_input::Rails`).
    rails: spatiand_input::Rails,
}

thread_local! {
    // The compositor's thread's alone, as the windows are.
    static DESK: RefCell<Desk> = RefCell::new(Desk::default());
}

/// Every window this session has that the Mac could show: Wayland's, which Spatiand's own
/// applications' are. By the layout's id, which is the window's for its whole life. Never one
/// of this Mac's own, which is on the Mac already.
fn windows(state: &crate::Spatiand) -> Vec<(u32, smithay::desktop::Window)> {
    state
        .space
        .elements()
        .filter(|w| w.toplevel().is_some())
        .filter(|w| !state.app_id_of(w).is_some_and(|app| super::is_mac_window(&app)))
        // The inside of another window's place is shown in that window's Mac window.
        .filter(|w| !crate::embed::is_guest_window(state, w))
        .filter_map(|w| Some((state.layout.id_of(w)? as u32, w.clone())))
        .collect()
}

/// Every window of the session's as [`Aside`] decides on it, the insides of places among them.
fn open_now(state: &crate::Spatiand) -> Vec<Open<AppKey>> {
    let all: Vec<(u32, smithay::desktop::Window)> = state
        .space
        .elements()
        .filter(|w| w.toplevel().is_some())
        .filter(|w| !state.app_id_of(w).is_some_and(|app| super::is_mac_window(&app)))
        .filter_map(|w| Some((state.layout.id_of(w)? as u32, w.clone())))
        .collect();
    let id_of = |surface: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface| {
        all.iter().find(|(_, w)| w.wl_surface().is_some_and(|s| *s == *surface)).map(|(id, _)| *id)
    };
    all.iter()
        .map(|(id, w)| Open {
            id: *id,
            app: state.app_of(w),
            app_id: state.app_id_of(w).unwrap_or_default(),
            parent: w.toplevel().and_then(|t| t.parent()).and_then(|parent| id_of(&parent)),
            inside: crate::embed::is_guest_window(state, w),
            drawn: picture_of(w).is_some(),
        })
        .collect()
}

/// The windows inside the places of the windows shown: id, window, the host's id, the place.
fn insides(state: &crate::Spatiand, shown: &[(u32, smithay::desktop::Window)]) -> Vec<(u32, smithay::desktop::Window, u32, crate::embed::Rect)> {
    let mut found = Vec::new();
    for (host_id, host) in shown {
        let Some(host_surface) = host.wl_surface().map(|s| s.into_owned()) else { continue };
        for (rect, guest) in crate::embed::guests_of(state, &host_surface) {
            let Some(window) = state.space.elements().find(|w| w.wl_surface().is_some_and(|s| *s == guest)).cloned() else { continue };
            let Some(id) = state.layout.id_of(&window) else { continue };
            found.push((id as u32, window, *host_id, rect));
        }
    }
    found
}

/// The picture a window shows: the `IOSurface` its placeholder names, and the commit it came
/// with. `None` for a picture in shared memory, which no application of Spatiand's sends.
fn picture_of(window: &smithay::desktop::Window) -> Option<(u32, CommitCounter, (i32, i32))> {
    let surface = window.wl_surface()?;
    let (surface_id, _) = super::remote_video::shared_surface_of(&surface)?;
    let (commit, size) = with_renderer_surface_state(&surface, |st| (st.current_commit(), st.buffer_size()))?;
    let size = size.map(|s| (s.w, s.h)).unwrap_or((0, 0));
    Some((surface_id, commit, size))
}

/// The size a window is, as the pointer measures it: its picture's, or the shape it asked for
/// (a film's two eyes side by side are a picture twice the window's width).
fn size_of(window: &smithay::desktop::Window) -> (i32, i32) {
    let size = window.geometry().size;
    (size.w.max(1), size.h.max(1))
}

/// Once a pass of the session's loop while there are no glasses to draw into: what is new is
/// told to the app, and what the app said is done. Returns whether 2D mode is on, so the loop
/// goes round as often as a window's frames want.
pub fn tick(state: &mut crate::Spatiand) -> bool {
    let on = on();
    DESK.with(|desk| {
        let mut desk = desk.borrow_mut();
        if !on {
            leave(state, &mut desk);
            return;
        }
        if !desk.was_on {
            desk.was_on = true;
            desk.started = Some(Instant::now());
            // A window put away in the room is the Mac's to show now: it is away no longer.
            SHOWING.store(true, Ordering::SeqCst);
            state.tell_all_away();
            // One picture: the applications draw for a flat screen.
            state.set_display_stereo(false);
            if PARK.swap(false, Ordering::SeqCst) {
                desk.aside.begin(&open_now(state));
                desk.active = state.layout.focused_id().map(|id| id as u32).filter(|id| desk.aside.holds(*id));
                log::info!("the glasses have gone: {} windows put aside", desk.aside.count());
            }
        }
        desk.due = None;
        if desk.aside.watches() {
            for id in desk.aside.look(&open_now(state)) {
                log::info!("2D: window {id}, which an application put aside has opened by itself, waits with the others");
                desk.last_listed = None;
            }
        }
        list_parked(state, &mut desk);
        tell(state, &mut desk);
        apply(state, &mut desk);
        // A window's next picture, asked for at the display's pace: on the pass a picture or
        // anything else woke, or, too soon after the last, when that pace allows.
        let now = Instant::now();
        let next = desk.last_frames.map(|t| t + FRAMES_EVERY);
        if next.is_none_or(|next| now >= next) {
            desk.last_frames = Some(now);
            let screen = state.screen.clone();
            state.send_frames(&screen, now.duration_since(desk.started.unwrap_or(now)));
        } else {
            desk.due = desk.due.min(next).or(next);
        }
    });
    on
}

/// How often the windows are asked for their next picture, at most.
const FRAMES_EVERY: Duration = Duration::from_millis(15);
/// How often the windows put aside are listed for the app, at most.
const LIST_EVERY: Duration = Duration::from_millis(250);

/// **When the loop is next to come round for 2D mode with nothing else happening**: where a pass
/// held back the windows' frames or the list for their pace. It sleeps otherwise, until the app
/// says something (`queue`, `sp_desk`), a window asks something, or anything else wakes it -- where
/// it came round every 4 ms.
pub fn due() -> Option<Duration> {
    if !on() {
        return None;
    }
    DESK.with(|desk| desk.borrow().due).map(|at| at.saturating_duration_since(Instant::now()))
}

/// 2D mode is off: the Mac's windows of the session go, and what was asked of them is dropped.
/// **But an application asked for is opened all the same**: "Spatiand App" in the menu bar
/// asks here whichever mode the session is in, and with the glasses on what it asked was thrown
/// away with the rest -- nothing opened, or it opened unasked when the glasses next went.
fn leave(state: &mut crate::Spatiand, desk: &mut Desk) {
    if desk.was_on {
        // The glasses have the windows now: the Mac's go.
        for (id, _) in desk.told.drain() {
            ffi::tell_window(Asked::DeskClose, id, 0.0, 0.0, 0.0);
        }
        desk.was_on = false;
        // And a window put away in the room is away again.
        SHOWING.store(false, Ordering::SeqCst);
        state.tell_all_away();
    }
    desk.aside.end();
    desk.active = None;
    // The room gives the keys to whom it likes meanwhile: remembered, a click on the
    // window that had them here was taken as nothing to do, and its keys went elsewhere.
    desk.keyboard = None;
    desk.held.clear();
    PARKED.lock().unwrap().clear();
    let asked = std::mem::take(&mut *INPUT.lock().unwrap());
    for input in asked {
        match input {
            Input::Launch(name) => launch(state, &name),
            Input::Link(url) => {
                if let Some(window) = link(state, desk, &url) {
                    state.call_window(&window);
                }
            }
            _ => {}
        }
    }
}

/// Once a frame while the glasses have the session, where `tick` is not run: 2D mode's own
/// leaving is done here too (the glasses can have their display before a pass without them
/// has been made, and the Mac's windows of the session then stayed, frozen), and an
/// application asked for from the menu bar is opened.
pub fn in_glasses(state: &mut crate::Spatiand) {
    if on() {
        return;
    }
    DESK.with(|desk| leave(state, &mut desk.borrow_mut()));
}

fn launch(state: &mut crate::Spatiand, name: &str) {
    // A program by its path rather than one of Spatiand's own by name: the self-tests' (the
    // SDK's examples, `Spatiand --selftest-desk <path>`); the menu bar names its applications.
    if name.starts_with('/') {
        log::info!("opening {name} (a self-test's program)");
        let app = spatiand_shell::AppEntry { name: name.to_string(), exec: format!("\"{name}\""), icon: None, categories: Vec::new(), working_dir: None };
        crate::own::launch(&app, &state.socket_name.clone(), &[]);
        return;
    }
    match crate::own::list().into_iter().find(|a| a.name.eq_ignore_ascii_case(name)) {
        Some(app) => {
            log::info!("opening {} (asked for from the Mac's menu bar)", app.name);
            crate::own::launch(&app, &state.socket_name.clone(), &[]);
        }
        None => log::warn!("no application of Spatiand's called {name}"),
    }
}

/// **A link macOS handed to the app, opened in SpatiMesh** as one a client of the session asks for is
/// (`crate::own::open_link`): a SpatiMesh that is running takes it as a tab, else it starts. What is
/// returned is the window that takes it where one is open, to be brought forward: SpatiMesh's last used.
///
/// Brought forward from here, by which was used last, because the Mac's SpatiMesh does not yet read what
/// it is started with to call the window itself (`Spatiand::launch_token` says why): the link would open
/// in a window behind the others, or put away. With a SpatiMesh that does, that one is called as well.
///
/// **Never a window put aside** as the glasses went, which has every other tab it had in the room (the
/// owner, 2027-01-01): while any of SpatiMesh's is, the link opens in a new window ([`Aside::link_opens`]),
/// shown as it comes, and there is none to bring forward. That holds for a SpatiMesh that calls its window
/// by itself as well: it is which window the link goes to, not which comes forward.
fn link(state: &mut crate::Spatiand, desk: &mut Desk, url: &str) -> Option<smithay::desktop::Window> {
    let opens = desk.aside.link_opens(SPATIMESH);
    ask(desk, SPATIMESH);
    if opens == LinkOpens::NewWindow {
        if crate::own::open_link_in_new_window(state, url).contains("\"error\"") {
            log::warn!("a link macOS handed over was not opened: SpatiMesh is not here any more");
        } else {
            log::info!("2D: a link opens in a new window of SpatiMesh's: those put aside go on waiting");
        }
        return None;
    }
    let last = state
        .space
        .elements()
        .filter(|w| w.toplevel().is_some() && !crate::embed::is_guest_window(state, w))
        .filter(|w| state.app_id_of(w).is_some_and(|app| app == crate::audio::CHROMIUM_APP_ID))
        .last()
        .cloned();
    // (Refused, it was before it came here: `sp_open_link`.)
    if crate::own::open_link(state, url, None).contains("\"error\"") {
        log::warn!("a link macOS handed over was not opened: SpatiMesh is not here any more");
        return None;
    }
    last
}

/// The windows put aside, for the app's menu: a few times a second, and only those still open.
fn list_parked(state: &crate::Spatiand, desk: &mut Desk) {
    let now = Instant::now();
    if let Some(next) = desk.last_listed.map(|t| t + LIST_EVERY).filter(|next| now < *next) {
        desk.due = desk.due.min(Some(next)).or(Some(next));
        return;
    }
    desk.last_listed = Some(now);
    let open = windows(state);
    let mut list: Vec<(u32, String, bool)> = open
        .iter()
        .filter(|(id, _)| desk.aside.holds(*id))
        .map(|(id, w)| (*id, state.title_of(w).unwrap_or_default(), desk.active == Some(*id)))
        .collect();
    // The one in use first.
    list.sort_by_key(|(_, _, active)| !active);
    *PARKED.lock().unwrap() = list;
}

fn tell(state: &mut crate::Spatiand, desk: &mut Desk) {
    let now: Vec<_> = windows(state).into_iter().filter(|(id, _)| !desk.aside.holds(*id)).collect();
    let inside = insides(state, &now);
    let gone: Vec<u32> = desk
        .told
        .keys()
        .filter(|id| !now.iter().any(|(n, _)| n == *id) && !inside.iter().any(|(n, ..)| n == *id))
        .copied()
        .collect();
    for id in gone {
        desk.told.remove(&id);
        if desk.keyboard == Some(id) {
            desk.keyboard = None;
            desk.held.clear();
        }
        ffi::tell_window(Asked::DeskClose, id, 0.0, 0.0, 0.0);
    }
    for (id, window) in now {
        let title = state.title_of(&window).unwrap_or_default();
        let size = size_of(&window);
        let picture = picture_of(&window);
        // Nothing until there is something to show: a window opened on nothing is a grey box.
        let Some((surface, commit, _)) = picture else { continue };
        match desk.told.get_mut(&id) {
            None => {
                let app = state.app_id_of(&window).unwrap_or_default();
                ffi::call_text(Asked::DeskOpen, id, size.0 as f64, size.1 as f64, 0.0, &format!("{title}\n{app}"));
                ffi::tell_window(Asked::DeskPicture, id, surface as f64, 0.0, 0.0);
                desk.told.insert(id, Told { window, title, size, commit: Some(commit), picture: Some(surface), inside: None });
            }
            Some(told) => {
                if told.title != title {
                    ffi::call_text(Asked::DeskTitle, id, 0.0, 0.0, 0.0, &title);
                    told.title = title;
                }
                if told.size != size {
                    ffi::tell_window(Asked::DeskSize, id, size.0 as f64, size.1 as f64, 0.0);
                    told.size = size;
                }
                if told.commit != Some(commit) || told.picture != Some(surface) {
                    ffi::tell_window(Asked::DeskPicture, id, surface as f64, 0.0, 0.0);
                    told.commit = Some(commit);
                    told.picture = Some(surface);
                }
            }
        }
    }
    // The insides of places, in the Mac windows of the windows they are in: after those, which
    // they go into.
    for (id, window, host, rect) in inside {
        let Some((surface, commit, _)) = picture_of(&window) else { continue };
        let place = || format!("{},{},{},{}", rect.x, rect.y, rect.w, rect.h);
        match desk.told.get_mut(&id) {
            None => {
                ffi::call_text(Asked::DeskEmbed, id, host as f64, 0.0, 0.0, &place());
                ffi::tell_window(Asked::DeskPicture, id, surface as f64, 0.0, 0.0);
                desk.told.insert(id, Told { window, title: String::new(), size: (rect.w, rect.h), commit: Some(commit), picture: Some(surface), inside: Some((host, rect)) });
            }
            Some(told) => {
                if told.inside != Some((host, rect)) {
                    ffi::call_text(Asked::DeskEmbed, id, host as f64, 0.0, 0.0, &place());
                    told.inside = Some((host, rect));
                }
                if told.commit != Some(commit) || told.picture != Some(surface) {
                    ffi::tell_window(Asked::DeskPicture, id, surface as f64, 0.0, 0.0);
                    told.commit = Some(commit);
                    told.picture = Some(surface);
                }
            }
        }
    }
}

fn apply(state: &mut crate::Spatiand, desk: &mut Desk) {
    let inputs = std::mem::take(&mut *INPUT.lock().unwrap());
    let started = desk.started;
    let time = || desk_time(started);
    for input in inputs {
        match input {
            Input::Launch(name) => {
                ask(desk, &name);
                launch(state, &name);
            }
            Input::Link(url) => {
                let Some(window) = link(state, desk, &url) else { continue };
                let Some(id) = state.layout.id_of(&window).map(|id| id as u32) else { continue };
                if let Some(told) = desk.told.get(&id) {
                    // Said again of one that is shown, it is brought to the front (DeskWindows.swift).
                    let app = state.app_id_of(&window).unwrap_or_default();
                    ffi::call_text(Asked::DeskOpen, id, told.size.0 as f64, told.size.1 as f64, 0.0, &format!("{}\n{app}", told.title));
                }
            }
            Input::Motion(id, x, y) => {
                let Some(surface) = surface(desk, id) else { continue };
                let Some(pointer) = state.seat.get_pointer() else { continue };
                desk.pointer_at = Some((id, x, y));
                pointer.motion(
                    state,
                    Some((surface, Point::from((0.0, 0.0)))),
                    &MotionEvent { location: Point::from((x, y)), serial: SERIAL_COUNTER.next_serial(), time: time() },
                );
                pointer.frame(state);
            }
            Input::Leave(id) => {
                if surface(desk, id).is_none() {
                    continue;
                }
                let Some(pointer) = state.seat.get_pointer() else { continue };
                pointer.motion(state, None, &MotionEvent { location: Point::from((0.0, 0.0)), serial: SERIAL_COUNTER.next_serial(), time: time() });
                pointer.frame(state);
            }
            Input::Button(id, button, pressed) => {
                let Some(window) = desk.told.get(&id).map(|t| t.window.clone()) else { continue };
                if pressed {
                    focus(state, desk, id, &window);
                    // A press elsewhere in a window gives it back the keyboard a place in it had.
                    crate::embed::pressed(state, surface(desk, id).as_ref());
                    pointer_back(state, desk, id, time());
                }
                let Some(pointer) = state.seat.get_pointer() else { continue };
                let button_state = if pressed { ButtonState::Pressed } else { ButtonState::Released };
                pointer.button(state, &ButtonEvent { button, state: button_state, serial: SERIAL_COUNTER.next_serial(), time: time() });
                pointer.frame(state);
                crate::x_server::at_a_button(&state.seat);
            }
            Input::Scroll(id, dx, dy, wheel) => {
                let Some(on) = surface(desk, id) else { continue };
                // Two fingers: kept to the way they began (a mouse's wheel goes as it is).
                let (dx, dy) = if wheel {
                    (dx, dy)
                } else {
                    desk.rails.set_free(crate::xr::state_of(&on).scroll_free);
                    desk.rails.step(dx, dy, Instant::now())
                };
                if (dx, dy) == (0.0, 0.0) {
                    continue;
                }
                pointer_back(state, desk, id, time());
                let Some(pointer) = state.seat.get_pointer() else { continue };
                crate::x_server::before_a_scroll(&state.seat.clone(), state, time());
                let mut frame = AxisFrame::new(time()).source(if wheel { AxisSource::Wheel } else { AxisSource::Finger });
                if dx != 0.0 {
                    frame = frame.value(Axis::Horizontal, dx);
                    if wheel {
                        frame = frame.v120(Axis::Horizontal, (dx / 15.0 * 120.0).round() as i32);
                    }
                }
                if dy != 0.0 {
                    frame = frame.value(Axis::Vertical, dy);
                    if wheel {
                        frame = frame.v120(Axis::Vertical, (dy / 15.0 * 120.0).round() as i32);
                    }
                }
                pointer.axis(state, frame);
                pointer.frame(state);
            }
            Input::Key(id, code, pressed) => {
                let Some(window) = desk.told.get(&id).map(|t| t.window.clone()) else { continue };
                focus(state, desk, id, &window);
                if pressed {
                    if !desk.held.contains(&code) {
                        desk.held.push(code);
                    }
                } else {
                    desk.held.retain(|&c| c != code);
                }
                key(state, code, pressed, time());
            }
            Input::Focus(id, focused) => {
                let Some(window) = desk.told.get(&id).map(|t| t.window.clone()) else { continue };
                if focused {
                    focus(state, desk, id, &window);
                } else if desk.keyboard == Some(id) {
                    for code in std::mem::take(&mut desk.held) {
                        key(state, code, false, time());
                    }
                }
            }
            Input::Pinch(id, scale) => {
                if let Some(surface) = surface(desk, id) {
                    crate::xr::tell_pinch(&surface, scale);
                }
            }
            Input::Resize(id, w, h) => {
                if let Some(told) = desk.told.get(&id) {
                    let window = told.window.clone();
                    state.request_size(&window, (w.max(64), h.max(64)).into());
                }
            }
            Input::Close(id) => {
                if let Some(told) = desk.told.get(&id) {
                    let window = told.window.clone();
                    state.close_window(&window);
                }
            }
            Input::Pull(id) => {
                if desk.aside.pull(id) {
                    log::info!("2D: bringing window {id} to the Mac");
                    desk.last_listed = None;
                }
            }
        }
    }
}

/// SpatiMesh, as the menu calls it.
const SPATIMESH: &str = "SpatiMesh";

/// The buddy asked for the application called `name`: if it was put aside, what it opens from now
/// on is shown ([`Aside::ask`]).
fn ask(desk: &mut Desk, name: &str) {
    if desk.aside.ask(name) {
        log::info!("2D: {name} is asked for here: what it opens from now on is shown, what waits of it goes on waiting");
    }
}

/// One of Spatiand's own applications is asked for from inside the session (`crate::own::asked_for`):
/// by the client `by`, or by the buddy's word to the assistant. An application that is itself put
/// aside asks for nothing: nobody is using it. By the name the menu has, whose program is the same
/// in small letters.
pub fn asked_for(state: &crate::Spatiand, name: &str, by: Option<&smithay::reexports::wayland_server::Client>) {
    if !on() {
        return;
    }
    let by = by.and_then(|client| state.app_of_client(client));
    DESK.with(|desk| {
        let mut desk = desk.borrow_mut();
        if !by.is_some_and(|by| desk.aside.app_waits(&by)) {
            ask(&mut desk, name);
        }
    });
}

fn surface(desk: &Desk, id: u32) -> Option<smithay::reexports::wayland_server::protocol::wl_surface::WlSurface> {
    desk.told.get(&id).and_then(|t| t.window.wl_surface().map(|s| s.into_owned()))
}

/// **The session's pointer on window `id` again**, where the Mac's pointer last was in it, if
/// something else has had it since: the assistant pointing in another window (`crate::assist`,
/// which works a window by the session's own pointer and keys, here as in the room). A press or a
/// scroll the Mac sends with no movement before it went to that other window.
fn pointer_back(state: &mut crate::Spatiand, desk: &Desk, id: u32, time: u32) {
    let (Some(on), Some((at, x, y))) = (surface(desk, id), desk.pointer_at) else { return };
    let Some(pointer) = state.seat.get_pointer() else { return };
    if at != id || pointer.current_focus().as_ref() == Some(&on) {
        return;
    }
    pointer.motion(state, Some((on, Point::from((0.0, 0.0)))), &MotionEvent { location: Point::from((x, y)), serial: SERIAL_COUNTER.next_serial(), time });
    pointer.frame(state);
}

/// The keyboard to a window, the keys held for the last one let go of first. For the inside of a
/// place, its host's Mac window is the one the keys come from: the keyboard goes to that window,
/// and inside it to the place's (`crate::embed::pressed`, as in the room).
fn focus(state: &mut crate::Spatiand, desk: &mut Desk, id: u32, window: &smithay::desktop::Window) {
    if let Some((host, _)) = desk.told.get(&id).and_then(|t| t.inside) {
        if let Some(surface) = window.wl_surface().map(|s| s.into_owned()) {
            crate::embed::pressed(state, Some(&surface));
        }
        if let Some(host_window) = desk.told.get(&host).map(|t| t.window.clone()) {
            focus(state, desk, host, &host_window);
        }
        return;
    }
    if desk.keyboard == Some(id) {
        // Had already -- and given back, with what is held in it still held, if the session gave
        // it to another window since: the assistant typing into one (`crate::assist`). Its keys
        // went there.
        if state.layout.focused_id() != Some(id as usize) {
            state.focus_window(window);
        }
        return;
    }
    let time = desk_time(desk.started);
    for code in std::mem::take(&mut desk.held) {
        key(state, code, false, time);
    }
    desk.keyboard = Some(id);
    state.focus_window(window);
}

fn key(state: &mut crate::Spatiand, code: u32, pressed: bool, time: u32) {
    if crate::media_keys::key(state, code, pressed) {
        return;
    }
    // A spare key of typed text pressed on the Mac's keyboard (an Apple keyboard has F13 to
    // F19) means what it says on it again (`crate::typed_text::real_key`).
    let seat = state.seat.clone();
    crate::typed_text::real_key(&seat, state, code, pressed);
    let Some(keyboard) = state.seat.get_keyboard() else { return };
    let key_state = if pressed { KeyState::Pressed } else { KeyState::Released };
    keyboard.input::<(), _>(state, Keycode::new(code + 8), key_state, SERIAL_COUNTER.next_serial(), time, |_, _, _| FilterResult::Forward);
}

fn desk_time(started: Option<Instant>) -> u32 {
    started.map_or(0, |s| s.elapsed().as_millis() as u32)
}

// --- the app's calls ---

/// Show the session's windows on the Mac (2D mode), or stop and let the glasses have them.
#[no_mangle]
pub extern "C" fn sp_desk(on: bool) {
    ON.store(on, Ordering::SeqCst);
    crate::wake::room();
}

/// The windows the session has as 2D mode next comes on are put aside, not shown on the Mac:
/// said just before [`sp_desk`] when the glasses go.
#[no_mangle]
pub extern "C" fn sp_desk_park() {
    PARK.store(true, Ordering::SeqCst);
    crate::wake::room();
}

/// Bring a window put aside to the Mac.
#[no_mangle]
pub extern "C" fn sp_desk_pull(id: u32) {
    queue(Input::Pull(id));
}

/// The windows put aside, one a line: its id, a tab, `*` for the one the buddy was using or
/// `-`, a tab, its title. As much as fits in `capacity`, with a terminating zero.
///
/// # Safety
/// `buffer` must have room for `capacity` bytes.
#[no_mangle]
pub unsafe extern "C" fn sp_desk_parked(buffer: *mut c_char, capacity: usize) {
    if buffer.is_null() || capacity == 0 {
        return;
    }
    let mut text = String::new();
    for (id, title, active) in PARKED.lock().unwrap().iter() {
        let title = title.replace(['\t', '\n'], " ");
        text.push_str(&format!("{id}\t{}\t{title}\n", if *active { "*" } else { "-" }));
    }
    let mut bytes = text.into_bytes();
    // Whole lines only.
    while bytes.len() + 1 > capacity {
        let cut = bytes[..bytes.len() - 1].iter().rposition(|&b| b == b'\n').map_or(0, |at| at + 1);
        bytes.truncate(cut);
    }
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), buffer as *mut u8, bytes.len());
    *buffer.add(bytes.len()) = 0;
}

/// Open one of Spatiand's own applications by its name (`SpatiMesh`), in whatever mode the
/// session is in.
///
/// # Safety
/// `name` is a C string.
#[no_mangle]
pub unsafe extern "C" fn sp_desk_launch(name: *const c_char) {
    if name.is_null() {
        return;
    }
    queue(Input::Launch(CStr::from_ptr(name).to_string_lossy().into_owned()));
}

/// Open a link in SpatiMesh, in whatever mode the session is in, also before it has started: opened
/// once it has. `false`, with nothing done, for one SpatiMesh is not given: an address that is not of
/// the web, one past what it takes (`crate::own::link_entry`), or no SpatiMesh here. Once `true` it is
/// SpatiMesh's. Never written whole anywhere.
///
/// # Safety
/// `url` is a C string, or null.
#[no_mangle]
pub unsafe extern "C" fn sp_open_link(url: *const c_char) -> bool {
    if url.is_null() {
        return false;
    }
    let Ok(url) = CStr::from_ptr(url).to_str() else { return false };
    if !(url.starts_with("https://") || url.starts_with("http://")) || crate::own::link_entry(url, None).is_err() {
        return false;
    }
    queue(Input::Link(url.to_owned()));
    true
}

/// Spatiand's own applications that are here to run, by name, one a line, into `buffer`.
///
/// # Safety
/// `buffer` holds `capacity` bytes.
#[no_mangle]
pub unsafe extern "C" fn sp_desk_apps(buffer: *mut c_char, capacity: usize) {
    if buffer.is_null() || capacity == 0 {
        return;
    }
    let names = crate::own::list().into_iter().map(|a| a.name).collect::<Vec<_>>().join("\n");
    let bytes = names.as_bytes();
    let n = bytes.len().min(capacity - 1);
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), buffer as *mut u8, n);
    *buffer.add(n) = 0;
}

#[no_mangle]
pub extern "C" fn sp_desk_motion(id: u32, x: f64, y: f64) {
    queue(Input::Motion(id, x, y));
}

#[no_mangle]
pub extern "C" fn sp_desk_leave(id: u32) {
    queue(Input::Leave(id));
}

/// `button`: evdev's, 0x110 left, 0x111 right, 0x112 middle.
#[no_mangle]
pub extern "C" fn sp_desk_button(id: u32, button: u32, pressed: bool) {
    queue(Input::Button(id, button, pressed));
}

/// Across and down by this many pixels; `wheel` for a mouse wheel's notches (15 a notch).
#[no_mangle]
pub extern "C" fn sp_desk_scroll(id: u32, dx: f64, dy: f64, wheel: bool) {
    queue(Input::Scroll(id, dx, dy, wheel));
}

/// A Mac key (virtual key code) down or up.
#[no_mangle]
pub extern "C" fn sp_desk_key(id: u32, mac_code: u16, pressed: bool) {
    if let Some(code) = super::keycodes::evdev_of(mac_code) {
        // Command is the applications' Control here too (see `ffi::sp_key`): every window of
        // 2D mode is a client's. The right Control for either, so the real left Control is its own key.
        let code = match code {
            125 | 126 => 97,
            other => other,
        };
        queue(Input::Key(id, code, pressed));
    }
}

/// One of the Mac keyboard's media keys while a window of 2D mode has the keyboard: see
/// `ffi::sp_media_key`.
#[no_mangle]
pub extern "C" fn sp_desk_media_key(id: u32, code: u32, pressed: bool) {
    if crate::media_keys::of(code).is_some() {
        queue(Input::Key(id, code, pressed));
    }
}

#[no_mangle]
pub extern "C" fn sp_desk_focus(id: u32, focused: bool) {
    queue(Input::Focus(id, focused));
}

/// Two fingers spread by this factor since the last: for a window that zooms what it shows.
#[no_mangle]
pub extern "C" fn sp_desk_pinch(id: u32, scale: f32) {
    queue(Input::Pinch(id, scale));
}

#[no_mangle]
pub extern "C" fn sp_desk_resize(id: u32, width: i32, height: i32) {
    queue(Input::Resize(id, width, height));
}

#[no_mangle]
pub extern "C" fn sp_desk_close(id: u32) {
    queue(Input::Close(id));
}
