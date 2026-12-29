//! This Mac's own applications: listed in the launcher, and their windows in the room.
//!
//! A Mac application is not a Wayland client and never will be. Its windows are captured by the
//! app (`ScreenCaptureKit`) and arrive here as `IOSurface`s; what the buddy does to them goes
//! back to the app, which does it to the real window. In between, **each Mac window is an
//! ordinary window of the compositor** -- made through the same in-process Wayland client a
//! host's windows are (`crate::remote::client`), with the same placeholder for a picture. So a
//! Mac window is framed, moved, resized, pushed away, pinned, hidden and pointed at by the
//! Deck's code, like every other window, and nothing in the scene knows it is a Mac's.
//!
//! This is the remote session's job with the network taken out: the same calls on the client,
//! fed by the app instead of a host.

use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, OnceLock};

use smithay::reexports::wayland_server::DisplayHandle;
use spatiand_shell::AppEntry;
use spatiand_stream::Input;
use spatiand_video::mac::{Output, Surface};
use spatiand_video::Converted;

use super::ffi::{self, Asked};
use crate::remote::client::{self, Client, Part, Told};
use crate::state::ClientState;

/// What this Mac is called among the hosts: its windows' application ids are
/// `remote.mac.<bundle id>`, so that everything keyed on an application id -- a controller
/// layout, a title bar's icon, where its sound is placed -- works for them as for a host's.
pub const HOST: &str = "mac";

pub fn app_id(bundle: &str) -> String {
    crate::remote::app_id(HOST, bundle)
}

// --- the launcher's list ---

fn listed() -> &'static Mutex<Vec<AppEntry>> {
    static APPS: OnceLock<Mutex<Vec<AppEntry>>> = OnceLock::new();
    APPS.get_or_init(Default::default)
}

/// Whether the list has changed since the session last took it.
static CHANGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The app's list of what is installed, replaced whole: before the session starts, and again
/// whenever an application folder changes (`Room.swift`'s watch on them).
pub fn set_apps(apps: Vec<AppEntry>) {
    let mut listed = listed().lock().unwrap();
    if *listed != apps {
        log::info!("launcher: {} applications of this Mac", apps.len());
        *listed = apps;
        CHANGED.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

pub fn apps() -> Vec<AppEntry> {
    listed().lock().unwrap().clone()
}

/// The list, if it has changed since this was last asked.
pub fn apps_changed() -> Option<Vec<AppEntry>> {
    CHANGED.swap(false, std::sync::atomic::Ordering::SeqCst).then(apps)
}

/// Open an application, and bring its windows into the room: the app's to do.
pub fn launch(app: &AppEntry) {
    log::info!("launching {}", app.name);
    ffi::tell(Asked::Launch, &app.exec);
}

// --- windows ---

enum Command {
    Open { id: u32, bundle: String, title: String, size: (u32, u32) },
    /// The window has a picture of this size, of which this part is the window: show it, or
    /// show it at its new size. `output` is where pictures of that size and part come out.
    Show { id: u32, size: (u32, u32), part: Part, output: Arc<Output> },
    Title { id: u32, title: String },
    Close { id: u32 },
}

/// One of this Mac's windows, as the compositor's side knows it.
struct Entry {
    /// Where its pictures come out: **a new one whenever the picture's size changes or the part
    /// of it that is the window does** (`picture`). The room draws whichever picture is newest
    /// in the output its surface names, with no commit; what part of that picture is the
    /// window it is told with a commit. Put into one output, a picture of the window with a
    /// menu beside it would be drawn for a frame as the window alone, squeezed -- so those go
    /// into a new output, which the surface names in the same commit that says the part.
    output: Arc<Output>,
    /// The size of the last picture put in it, or the size it was announced at.
    size: (u32, u32),
    /// Which part of its pictures is the window, as last said with one.
    part: Option<Part>,
    /// Its surface's number on the client's connection, which is the same number the compositor
    /// knows that surface by: how a window in the room is known to be this one.
    surface: Option<u32>,
    /// It is to be put away as soon as it arrives: listed, and not on show.
    start_hidden: bool,
    /// The app has asked for it to be on show.
    show: bool,
    /// Brought out before this one of the Mac's windows, not where the buddy looks (`show_before`).
    before: Option<u32>,
    /// The app has asked for it to be put away (the screen it is on is in the room itself).
    put_away: bool,
    /// The app has asked for it back where it was, not brought in front of the buddy.
    restore: bool,
}

struct Windows {
    commands: Sender<Command>,
    /// Written to after each command: the windows' thread sleeps in `poll` on this and on its
    /// Wayland connection, so a command wakes it at once and nothing wakes it otherwise.
    wake: std::os::unix::net::UnixStream,
    entries: Mutex<HashMap<u32, Entry>>,
    /// Which were on show last frame, to say when that changes.
    visible: Mutex<std::collections::HashSet<u32>>,
}

static WINDOWS: OnceLock<Windows> = OnceLock::new();

/// Connect the client the Mac's windows are made through. Once, from the compositor's thread,
/// before its loop starts.
pub fn attach(display: &mut DisplayHandle) -> Result<(), String> {
    if WINDOWS.get().is_some() {
        return Ok(());
    }
    let (server, stream) =
        std::os::unix::net::UnixStream::pair().map_err(|e| format!("could not make a socket pair: {e}"))?;
    spatiand_proto::connection::roomy(&server);
    display
        .insert_client(server, Arc::new(ClientState { own: true, ..Default::default() }))
        .map_err(|e| format!("could not attach the Mac's windows: {e}"))?;
    let (commands, inbox) = channel();
    let (wake, woken) =
        std::os::unix::net::UnixStream::pair().map_err(|e| format!("could not make a socket pair: {e}"))?;
    wake.set_nonblocking(true).map_err(|e| format!("could not make the wake socket non-blocking: {e}"))?;
    woken.set_nonblocking(true).map_err(|e| format!("could not make the wake socket non-blocking: {e}"))?;
    std::thread::Builder::new()
        .name("mac-windows".into())
        .spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(stream, inbox, woken)));
            if result.is_err() {
                log::error!("the Mac's windows died; see the panic above");
            }
        })
        .map_err(|e| format!("could not start the Mac's windows: {e}"))?;
    let _ = WINDOWS.set(Windows { commands, wake, entries: Mutex::default(), visible: Mutex::default() });
    Ok(())
}

fn send(command: Command) {
    if let Some(windows) = WINDOWS.get() {
        if windows.commands.send(command).is_ok() {
            // Never waits: the socket is non-blocking, and a full one has woken the thread already.
            let _ = std::io::Write::write(&mut &windows.wake, &[1]);
        }
    }
}

/// A window of this Mac's exists, for the room to list -- and to show at once, unless `hidden`,
/// in which case it waits in the list of windows until it is asked for. `size` is its picture's,
/// in pixels, so that it is a window of the right shape before it has a picture at all.
pub fn open(id: u32, bundle: &str, title: &str, size: (u32, u32), hidden: bool) {
    let Some(windows) = WINDOWS.get() else { return };
    windows.entries.lock().unwrap().insert(
        id,
        Entry { output: Output::new(), size, part: None, surface: None, start_hidden: hidden, show: false, before: None, put_away: false, restore: false },
    );
    send(Command::Open { id, bundle: bundle.to_string(), title: title.to_string(), size });
}

/// Put a window on show away into the list, as the buddy can: the app does when the screen the
/// window is on is in the room itself, where it already is.
pub fn put_away(id: u32) {
    if let Some(entries) = WINDOWS.get().and_then(|w| w.entries.lock().ok()) {
        let mut entries = entries;
        if let Some(e) = entries.get_mut(&id) {
            e.put_away = true;
            e.restore = false;
        }
    }
}

/// Bring a window the app had put away back on show where it was, not in front of the buddy.
pub fn restore(id: u32) {
    if let Some(entries) = WINDOWS.get().and_then(|w| w.entries.lock().ok()) {
        let mut entries = entries;
        if let Some(e) = entries.get_mut(&id) {
            e.restore = true;
            e.put_away = false;
        }
    }
}

/// Bring a window that is listed out onto show, in front of the buddy.
pub fn show(id: u32) {
    show_before(id, None);
}

/// The same, **before another of the Mac's windows** where one is named: a dialog, before the window
/// it belongs to and not wherever the buddy happens to look as it opens. In front of the buddy
/// where that window is not on show.
pub fn show_before(id: u32, parent: Option<u32>) {
    if let Some(mut entries) = WINDOWS.get().and_then(|w| w.entries.lock().ok()) {
        if let Some(e) = entries.get_mut(&id) {
            e.show = true;
            e.before = parent;
        }
    }
}

/// A window's newest picture, and which part of it is the window (`remote::client::Part`, as a
/// host says it of its windows): the part of the surface that is picture, the size that is
/// shown at, the window within that, and what hangs beside it. `None` is all of it.
///
/// # Safety
/// `surface` must be a live `IOSurfaceRef`.
pub unsafe fn picture(id: u32, surface: *const std::ffi::c_void, part: Option<Part>) {
    let Some(windows) = WINDOWS.get() else { return };
    let mut entries = windows.entries.lock().unwrap();
    let Some(entry) = entries.get_mut(&id) else { return };
    let surface = Surface::hold(surface);
    let whole = surface.size();
    // One that is not of this picture is not believed: the picture is the window.
    let all = Part { source: (0, 0, whole.0, whole.1), across: whole, inside: (0, 0, whole.0 as i32, whole.1 as i32), beside: Vec::new() };
    let part = part
        .filter(|p| {
            let (x, y, w, h) = p.source;
            w > 0 && h > 0 && x.checked_add(w).is_some_and(|right| right <= whole.0) && y.checked_add(h).is_some_and(|bottom| bottom <= whole.1)
        })
        .unwrap_or(all);
    if whole != entry.size || entry.part.as_ref() != Some(&part) {
        let output = Output::new();
        output.set_clear(entry.output.clear());
        output.put(surface, [0.0, 0.0, 1.0, 1.0]);
        entry.output = output.clone();
        entry.size = whole;
        entry.part = Some(part.clone());
        send(Command::Show { id, size: whole, part, output });
    } else {
        entry.output.put(surface, [0.0, 0.0, 1.0, 1.0]);
    }
}

/// A window has something hanging beside it, or no longer has: while it does, the picture is
/// of both, and the corners that are neither are seen through.
pub fn clear(id: u32, on: bool) {
    if let Some(windows) = WINDOWS.get() {
        if let Some(entry) = windows.entries.lock().unwrap().get(&id) {
            entry.output.set_clear(on);
        }
    }
}

pub fn retitle(id: u32, title: &str) {
    send(Command::Title { id, title: title.to_string() });
}

/// The window has gone from the Mac, or is to leave the room.
pub fn close(id: u32) {
    if let Some(windows) = WINDOWS.get() {
        windows.entries.lock().unwrap().remove(&id);
    }
    // Its menu, if it is open in the room, goes with it.
    crate::remote::menu::local_window_gone(id);
    send(Command::Close { id });
}

/// The windows' thread: it sleeps until the compositor says something or a command comes, and
/// does nothing in between (no look every 3 ms, as it did until 2026-12-09, for as long as
/// Spatiand ran, windows shown or not). As the phone's apps' thread (`android/apps.rs`).
fn run(stream: std::os::unix::net::UnixStream, inbox: Receiver<Command>, woken: std::os::unix::net::UnixStream) {
    // The connection's socket, to sleep on: a second descriptor of it, as the client keeps its own.
    let wayland = match stream.try_clone() {
        Ok(s) => s,
        Err(e) => return log::error!("the Mac's windows: could not keep the connection's socket: {e}"),
    };
    let (mut client, mut queue) = match Client::new(stream) {
        Ok(pair) => pair,
        Err(e) => return log::error!("the Mac's windows: {e}"),
    };
    loop {
        loop {
            let command = match inbox.try_recv() {
                Ok(command) => command,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            };
            match command {
                Command::Open { id, bundle, title, size } => {
                    client.open(id, &app_id(&bundle), &title);
                    let surface = client.windows.get(&id).map(|w| wayland_client::Proxy::id(&w.surface).protocol_id());
                    let output = WINDOWS.get().and_then(|w| {
                        let mut entries = w.entries.lock().unwrap();
                        let entry = entries.get_mut(&id)?;
                        entry.surface = surface;
                        Some(entry.output.clone())
                    });
                    // Shown at the size it was announced with, so that it is a window -- in the
                    // list, with a place in the room -- before any picture of it exists.
                    if let (Some(output), true) = (output, size.0 > 0 && size.1 > 0) {
                        if let Err(e) = client.show(id, Converted::of(output, size)) {
                            log::warn!("Mac window {id}: {e}");
                        }
                    }
                }
                Command::Show { id, size, part, output } => {
                    // The part and the picture in one commit: see `Entry::output`.
                    client.set_part(id, Some(part));
                    if let Err(e) = client.show(id, Converted::of(output, size)) {
                        log::warn!("Mac window {id}: {e}");
                    }
                }
                Command::Title { id, title } => client.retitle(id, &title),
                Command::Close { id } => client.close(id),
            }
        }
        // Until a pump brings nothing to act on: what acting on it asked of the compositor is sent
        // by the next pump, before sleeping.
        loop {
            if let Err(e) = client::pump(&mut client, &mut queue) {
                return log::error!("the Mac's windows: {e}");
            }
            let resized = std::mem::take(&mut client.resized);
            let closing = std::mem::take(&mut client.closing);
            let input = std::mem::take(&mut client.input);
            if resized.is_empty() && closing.is_empty() && input.is_empty() {
                break;
            }
            tell(resized, closing, input);
        }
        if !sleep(&wayland, &woken) {
            return log::error!("the Mac's windows: the compositor has closed the connection");
        }
    }
}

/// Sleep until the compositor has something to say or a command has come (`send` writes to
/// `woken`'s other end), with no time limit. False when the connection has gone.
fn sleep(wayland: &std::os::unix::net::UnixStream, woken: &std::os::unix::net::UnixStream) -> bool {
    use std::os::fd::AsRawFd;
    let mut fds = [
        libc::pollfd { fd: wayland.as_raw_fd(), events: libc::POLLIN, revents: 0 },
        libc::pollfd { fd: woken.as_raw_fd(), events: libc::POLLIN, revents: 0 },
    ];
    loop {
        let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
        if n >= 0 {
            break;
        }
        if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            log::warn!("the Mac's windows: poll: {}", std::io::Error::last_os_error());
            break;
        }
    }
    // Every wake read off at once: the commands themselves are in the channel.
    let mut bytes = [0u8; 64];
    while matches!(std::io::Read::read(&mut &*woken, &mut bytes), Ok(n) if n > 0) {}
    // Data still to read comes first: the pump reads it and notices the end itself after.
    fds[0].revents & libc::POLLIN != 0 || fds[0].revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) == 0
}

/// What the compositor said of the Mac's windows, passed on to the app.
fn tell(resized: Vec<(u32, i32, i32)>, closing: Vec<u32>, input: Vec<Told>) {
    for (id, width, height) in resized {
        ffi::tell_window(Asked::WindowResize, id, width as f64, height as f64, 0.0);
    }
    for id in closing {
        ffi::tell_window(Asked::WindowClose, id, 0.0, 0.0, 0.0);
    }
    for told in input {
        match told {
            Told::Focus(window) => ffi::tell_window(Asked::WindowFocus, window.unwrap_or(0), 0.0, 0.0, 0.0),
            Told::Input { window, input, .. } => match input {
                Input::Motion { x, y } => ffi::tell_window(Asked::WindowMotion, window, x, y, 0.0),
                Input::Leave => ffi::tell_window(Asked::WindowLeave, window, 0.0, 0.0, 0.0),
                Input::Button { button, pressed } => {
                    ffi::tell_window(Asked::WindowButton, window, button as f64, pressed as u8 as f64, 0.0)
                }
                Input::Scroll { horizontal, vertical } | Input::FingerScroll { horizontal, vertical } => {
                    ffi::tell_window(Asked::WindowScroll, window, horizontal, vertical, 0.0)
                }
                Input::ScrollStop => {}
                Input::Text { character } => {
                    // As SpatiKey types into a window of this Mac's: the character itself,
                    // as Unicode, while that window has the Mac's keys. (Number 0: nobody
                    // waits for the answer.)
                    let text = serde_json::json!({ "window": window, "steps": [{ "text": character.to_string() }] }).to_string();
                    ffi::call_text(Asked::TypeText, 0, 0.0, 0.0, 0.0, &text)
                }
                Input::Key { code, pressed } => {
                    // As the Mac's own key code, which is what the app posts.
                    let mac = super::keycodes::mac_of(code).map(|m| m as f64).unwrap_or(-1.0);
                    ffi::tell_window(Asked::WindowKey, window, mac, pressed as u8 as f64, code as f64)
                }
            },
        }
    }
}

// --- the compositor's side: which of its windows are these, and which are on show ---

/// What the frame loop is to do with one of this Mac's windows this frame.
#[derive(Default, Clone, Copy)]
pub struct Wanted {
    /// Put it away: it has just arrived, and only to be listed.
    pub hide: bool,
    /// Bring it out, in front of the buddy.
    pub show: bool,
    /// And before this one of the Mac's windows, if it is on show (`show_before`): its surface.
    pub before: Option<u32>,
    /// Put it away (`put_away`).
    pub put_away: bool,
    /// Back on show where it was (`restore`).
    pub restore: bool,
}

/// Which of this Mac's windows a surface is, by its number on this client's connection, and
/// what is wanted of it. Each wish is handed over once.
pub fn wanted(surface: u32) -> Option<(u32, Wanted)> {
    let windows = WINDOWS.get()?;
    let mut entries = windows.entries.lock().ok()?;
    let (id, entry) = entries.iter_mut().find(|(_, e)| e.surface == Some(surface))?;
    let (id, before) = (*id, if entry.show { entry.before.take() } else { None });
    let mut wanted = Wanted {
        hide: std::mem::take(&mut entry.start_hidden),
        show: std::mem::take(&mut entry.show),
        put_away: std::mem::take(&mut entry.put_away),
        restore: std::mem::take(&mut entry.restore),
        before: None,
    };
    wanted.before = before.and_then(|parent| entries.get(&parent)?.surface);
    Some((id, wanted))
}

/// Which of this Mac's windows a surface is, and no more.
pub fn id_of(surface: u32) -> Option<u32> {
    let entries = WINDOWS.get()?.entries.lock().ok()?;
    entries.iter().find(|(_, e)| e.surface == Some(surface)).map(|(id, _)| *id)
}

/// Which of this Mac's windows are on show this frame. The app is told of each that has come
/// out or been put away since the last, so that only what can be seen is captured.
pub fn on_show(now: std::collections::HashSet<u32>) {
    let Some(windows) = WINDOWS.get() else { return };
    let Ok(mut before) = windows.visible.lock() else { return };
    if *before == now {
        return;
    }
    for id in now.difference(&before) {
        ffi::tell_window(Asked::WindowShown, *id, 0.0, 0.0, 0.0);
    }
    for id in before.difference(&now) {
        ffi::tell_window(Asked::WindowHidden, *id, 0.0, 0.0, 0.0);
    }
    *before = now;
}
