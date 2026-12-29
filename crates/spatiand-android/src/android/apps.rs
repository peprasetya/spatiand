//! Android's own apps in the room: listed in the launcher, each on a display of its own, and each
//! display's picture a window like any other.
//!
//! An Android app is not a Wayland client and never will be: Android draws it on a display. An
//! ordinary app may not put another app on a display it made, touch it there or hear it -- only
//! the shell user may. So Spatiand's shell helper (`android/src/.../ShellHelper.java`, run as that
//! user) makes the displays and starts the apps on them, and the app's `Shell.java` talks to it
//! for the room. Here, for each app:
//!
//! ```text
//!   AImageReader ──its window──▶ Shell.openApp ──Binder──▶ the helper: a display drawing into
//!        │                                                 it, and the app started there
//!        └── newest picture ──▶ the placeholder's token ──▶ the compositor (remote_video.rs)
//!   what the buddy does to the window ──▶ Shell.appMotion / appKey ──▶ injected on that display
//! ```
//!
//! **Each app's window is made through the same in-process Wayland client a host's windows are**
//! (`crate::remote::client`), as the Mac's own windows are (`spatiand-mac`'s `local.rs`): it is
//! framed, moved, resized, pushed away and pointed at by the Deck's code, and nothing in the
//! scene knows it is Android's. Its pictures reach the compositor as a host's decoded ones do on
//! Android: an `AImageReader`'s newest buffer, found by the placeholder's token.
//!
//! A display is as big as its window, in pixels, at `Shell.DPI`: resizing the window makes a new
//! reader of the new size and hands the display its surface, so the app lays itself out afresh.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use jni_sys::jvalue;
use smithay::reexports::wayland_server::DisplayHandle;
use spatiand_shell::AppEntry;
use spatiand_stream::Input;
use spatiand_video::android::Output;
use spatiand_video::Converted;

use super::jni;
use crate::remote::client::{self, Client, Told};
use crate::state::ClientState;

/// What the phone is called among the hosts: its apps' windows have the application ids
/// `remote.android.<package>`, so that everything keyed on one -- a controller layout, a title
/// bar's icon, where its sound is placed -- works for them as for a host's.
pub const HOST: &str = "android";

pub fn app_id(package: &str) -> String {
    crate::remote::app_id(HOST, package)
}

/// An app's window when it first opens, in pixels: a small tablet on its side.
const FIRST_SIZE: (u32, u32) = (1280, 800);
/// The displays' density, as `Shell.DPI` makes them.
const DPI: f64 = 213.0;
/// How far one unit of Android's scroll axis moves a list: 64 dp, its ViewConfiguration's.
const PIXELS_PER_SCROLL: f64 = 64.0 * DPI / 160.0;
/// One wheel notch, in the window's scroll events (a wl_pointer axis value).
const NOTCH: f64 = 15.0;
/// No display is made smaller than this on a side: the room asks for odd sizes mid-drag.
const SMALLEST: u32 = 240;
/// What an app's display draws into while its window is put away in the room: a picture this
/// small, which nobody takes ([`put_away`]).
const AWAY_SIZE: (u32, u32) = (16, 16);

// MotionEvent's actions and buttons, and KeyEvent's meta state: Android's numbers.
const ACTION_DOWN: i32 = 0;
const ACTION_UP: i32 = 1;
const ACTION_MOVE: i32 = 2;
const ACTION_HOVER_MOVE: i32 = 7;
const ACTION_SCROLL: i32 = 8;
const ACTION_HOVER_ENTER: i32 = 9;
const ACTION_HOVER_EXIT: i32 = 10;
const ACTION_BUTTON_PRESS: i32 = 11;
const ACTION_BUTTON_RELEASE: i32 = 12;
const KEY_DOWN: i32 = 0;
const KEY_UP: i32 = 1;
const KEYCODE_BACK: i32 = 4;
const KEYCODE_FORWARD: i32 = 125;

// --- the launcher's list ---

fn listed() -> &'static Mutex<Vec<AppEntry>> {
    static APPS: OnceLock<Mutex<Vec<AppEntry>>> = OnceLock::new();
    APPS.get_or_init(Default::default)
}

/// Set when the list has changed and the launcher has not yet been given it.
static CHANGED: AtomicBool = AtomicBool::new(false);
/// Whether the shell helper is there.
static READY: AtomicBool = AtomicBool::new(false);

/// The app's list of the phone's apps (`Native.apps`), replaced whole. Each one's icon is kept
/// under its application id too, for its window's title bar.
pub fn set_apps(json: &str) {
    #[derive(serde::Deserialize)]
    struct Listed {
        name: String,
        exec: String,
        #[serde(default)]
        icon: Option<String>,
    }
    let all: Vec<Listed> = match serde_json::from_str(json) {
        Ok(all) => all,
        Err(e) => return log::warn!("the phone's apps could not be read: {e}"),
    };
    let mut apps: Vec<AppEntry> = all
        .into_iter()
        .map(|a| {
            let icon = a.icon.and_then(|path| {
                let png = std::fs::read(&path).ok()?;
                crate::remote::store_icon(&app_id(package_of(&a.exec)), &png).or(Some(path))
            });
            AppEntry { name: a.name, exec: a.exec, icon, categories: Vec::new(), working_dir: None }
        })
        .collect();
    apps.sort_by_key(|a| a.name.to_lowercase());
    log::info!("{} of the phone's apps for the launcher", apps.len());
    *listed().lock().unwrap() = apps;
    CHANGED.store(true, Ordering::SeqCst);
}

pub fn apps() -> Vec<AppEntry> {
    listed().lock().unwrap().clone()
}

/// The list, if it has changed since the launcher was last given it.
pub fn changed() -> Option<Vec<AppEntry>> {
    CHANGED.swap(false, Ordering::SeqCst).then(apps)
}

fn package_of(component: &str) -> &str {
    component.split('/').next().unwrap_or(component)
}

/// The app asked for while the helper was not there, to open once it is.
static WAITING: Mutex<Option<AppEntry>> = Mutex::new(None);

/// The shell helper has come or gone. Gone, every display it made has gone with it; come, the
/// app asked for meanwhile is opened.
pub fn set_ready(ready: bool) {
    let was = READY.swap(ready, Ordering::SeqCst);
    if was != ready {
        log::info!("the shell helper is {}", if ready { "here" } else { "gone" });
        if !ready {
            send(Command::HelperGone);
        }
    }
    if ready {
        if let Some(app) = WAITING.lock().unwrap().take() {
            NOTICE.lock().unwrap().take();
            launch(&app);
        }
    }
}

/// Open an app from the launcher in a window of its own, or bring its window out if it has one.
/// With no helper yet, the app is asked to start it (through Wireless debugging), and this app
/// opens when it comes.
pub fn launch(app: &AppEntry) {
    if !READY.load(Ordering::SeqCst) {
        log::info!("{}: starting the shell helper first", app.name);
        *WAITING.lock().unwrap() = Some(app.clone());
        say(&format!("Android apps\nStarting Spatiand's helper to open {}…", app.name));
        java_start_helper();
        return;
    }
    log::info!("opening {}", app.name);
    send(Command::Open { component: app.exec.clone(), label: app.name.clone(), data: None });
}

/// What an app's "component" is when what is opened is the notification just pressed rather
/// than its launcher activity: `<package>/!notice`. The app's side sends the notification's own
/// intent onto the display in its place (`Shell.launchOn`).
const NOTICE_COMPONENT: &str = "!notice";

fn is_notice(component: &str) -> bool {
    component.ends_with(&format!("/{NOTICE_COMPONENT}"))
}

/// What a pressed notification opens, in the room: in its app's window if it has one (brought
/// out), or in a new one, as from the launcher. With no helper yet, as [`launch`] does.
pub fn open_notice(package: &str, label: &str) {
    launch(&AppEntry { name: label.to_string(), exec: format!("{package}/{NOTICE_COMPONENT}"), icon: None, categories: Vec::new(), working_dir: None });
}

/// The window an app opened as `component` is in: the same component, or the same app when either
/// was opened from a notification.
fn same_window(open: &str, component: &str) -> bool {
    open == component || ((is_notice(open) || is_notice(component)) && package_of(open) == package_of(component))
}

/// `spatiand_xr_v1.ask_system` (SpatiShelf's "Open with"): asked of `Shell.askSystem` off the
/// compositor's thread, and answered into `answer`. An app chosen to open a file is opened in the
/// room as from the launcher, handed the file.
pub fn ask_system(json: String, answer: std::os::fd::OwnedFd) {
    std::thread::spawn(move || {
        let said = jni::with_shell(|env, class| unsafe {
            let method = jni::shell_method(env, class, c"askSystem", c"(Ljava/lang/String;)Ljava/lang/String;")?;
            let args = [jvalue { l: jni::new_string(env, &json) }];
            let text = ((**env).v1_1.CallStaticObjectMethodA)(env, class, method, args.as_ptr());
            if text.is_null() {
                return None;
            }
            jni::java_string(env, text.cast())
        })
        .flatten()
        .unwrap_or_else(|| r#"{"error":"Android could not be asked."}"#.to_string());
        let reply = match serde_json::from_str::<serde_json::Value>(&said) {
            // Handed the file: opened in the room.
            Ok(v) if v.get("ok").and_then(|o| o.as_bool()) == Some(true) => {
                let field = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
                open_with(&field("component"), &field("label"), &field("uri"), &field("type"))
            }
            _ => said,
        };
        let mut file = std::fs::File::from(answer);
        let _ = std::io::Write::write_all(&mut file, reply.as_bytes());
    });
}

/// An app opened with a file to view: on a display of its own as from the launcher, or, already
/// open, handed the file where it is. What to answer.
fn open_with(component: &str, label: &str, uri: &str, kind: &str) -> String {
    if !READY.load(Ordering::SeqCst) {
        java_start_helper();
        return r#"{"error":"Spatiand's helper for Android apps is starting: try again in a moment."}"#.to_string();
    }
    log::info!("opening {uri} with {label}");
    send(Command::Open { component: component.to_string(), label: label.to_string(), data: Some((uri.to_string(), kind.to_string())) });
    r#"{"ok":true}"#.to_string()
}

/// Something the app has to say about the phone's apps: why a helper could not be started.
pub fn tell(text: &str) {
    say(text);
}

/// The helper says a display has nothing left on it: the app was closed from inside.
pub fn gone(display: i32) {
    send(Command::Gone { display });
}

/// A click at `x`,`y` (its own pixels) in the newest app's window, as the room's pointer makes
/// one: for trying the input path with no glasses (`MainActivity`'s tap extra).
pub fn tap(x: f64, y: f64) {
    send(Command::Tap { x, y });
}

/// Text typed into the newest app's window as the room types it -- each character as
/// `Input::Text`, which is what a character on a spare key reaches an app as, a line's end as
/// the Enter key: for trying typing with no glasses (ShellProvider's `type`, adb's alone).
pub fn type_in(text: &str) {
    send(Command::Type { text: text.to_string() });
}

/// The helper says an app has begun, or stopped, hiding its picture (a FLAG_SECURE window).
pub fn protected(display: i32, on: bool) {
    send(Command::Protected { display, on });
}

// --- what the buddy is told ---

static NOTICE: Mutex<Option<(String, Instant)>> = Mutex::new(None);

fn say(text: &str) {
    *NOTICE.lock().unwrap() = Some((text.to_string(), Instant::now()));
}

/// The card to show, for a while after something about the phone's apps went wrong.
pub fn notice() -> String {
    let mut n = NOTICE.lock().unwrap();
    match n.as_ref() {
        Some((text, at)) if at.elapsed() < Duration::from_secs(12) => text.clone(),
        Some(_) => {
            *n = None;
            String::new()
        }
        None => String::new(),
    }
}

pub fn notice_pressed() -> bool {
    NOTICE.lock().unwrap().take().is_some()
}

// --- windows ---

enum Command {
    /// An app opened, or brought forward; `data`: a file for it to open (its address and type).
    Open { component: String, label: String, data: Option<(String, String)> },
    Gone { display: i32 },
    HelperGone,
    Tap { x: f64, y: f64 },
    Type { text: String },
    Protected { display: i32, on: bool },
}

/// One app's window, as this side knows it.
struct Entry {
    component: String,
    label: String,
    /// The display it is on, the helper's number for it.
    display: i32,
    output: Arc<Output>,
    /// The window of `output`'s reader: what the display draws into while the window is shown.
    window: *mut ndk_sys::ANativeWindow,
    /// Whether the room has put the window away: the display draws into `away_reader` meanwhile.
    away: bool,
    /// The reader of [`AWAY_SIZE`] it is given while away, made the first time, with its window.
    away_reader: Option<(Arc<Output>, *mut ndk_sys::ANativeWindow)>,
    size: (u32, u32),
    /// Its surface's number on the client's connection: how a window in the room is known.
    surface: Option<u32>,
    /// It is to come out in front of the buddy: opened from the launcher again.
    show: bool,
    // What the pointer is doing to it, for the MotionEvents it makes.
    buttons: i32,
    down_time: i64,
    hovering: bool,
    pointer: (f32, f32),
    meta: i32,
    /// The app hides its picture (a window of it is FLAG_SECURE): the window shows the note in
    /// its place, and this is where the note's button is, in the window's pixels.
    button: Option<[f32; 4]>,
}

struct Windows {
    commands: Sender<Command>,
    /// Written to after each command: the windows' thread sleeps in `poll` on this and on its
    /// Wayland connection, so a command wakes it at once and nothing wakes it otherwise.
    wake: std::os::unix::net::UnixStream,
    /// Which surface is which window, and what is wanted of each, for the frame loop.
    shown: Mutex<HashMap<u32, (u32, bool)>>,
}

static WINDOWS: OnceLock<Windows> = OnceLock::new();

fn send(command: Command) {
    if let Some(windows) = WINDOWS.get() {
        if windows.commands.send(command).is_ok() {
            // Never waits: the socket is non-blocking, and a full one has woken the thread already.
            let _ = std::io::Write::write(&mut &windows.wake, &[1]);
        }
    }
}

/// Connect the client the phone's apps' windows are made through. Once, from the compositor's
/// thread, before its loop starts.
pub fn attach(display: &mut DisplayHandle) -> Result<(), String> {
    if WINDOWS.get().is_some() {
        return Ok(());
    }
    let (server, stream) =
        std::os::unix::net::UnixStream::pair().map_err(|e| format!("could not make a socket pair: {e}"))?;
    spatiand_proto::connection::roomy(&server);
    display
        .insert_client(server, Arc::new(ClientState { own: true, ..Default::default() }))
        .map_err(|e| format!("could not attach the phone's apps: {e}"))?;
    let (commands, inbox) = channel();
    let (wake, woken) =
        std::os::unix::net::UnixStream::pair().map_err(|e| format!("could not make a socket pair: {e}"))?;
    wake.set_nonblocking(true).map_err(|e| format!("could not make the wake socket non-blocking: {e}"))?;
    woken.set_nonblocking(true).map_err(|e| format!("could not make the wake socket non-blocking: {e}"))?;
    std::thread::Builder::new()
        .name("android-apps".into())
        .spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(stream, inbox, woken)));
            if result.is_err() {
                log::error!("the phone's apps' windows died; see the panic above");
            }
        })
        .map_err(|e| format!("could not start the phone's apps' windows: {e}"))?;
    let _ = WINDOWS.set(Windows { commands, wake, shown: Mutex::default() });
    Ok(())
}

/// The windows' thread: it sleeps until the compositor says something or a command comes, and
/// does nothing in between (no look every few milliseconds, as it did until 2026-12-09, for as
/// long as Spatiand ran, apps open or not).
fn run(stream: std::os::unix::net::UnixStream, inbox: Receiver<Command>, woken: std::os::unix::net::UnixStream) {
    // The connection's socket, to sleep on: a second descriptor of it, as the client keeps its own.
    let wayland = match stream.try_clone() {
        Ok(s) => s,
        Err(e) => return log::error!("the phone's apps: could not keep the connection's socket: {e}"),
    };
    let (mut client, mut queue) = match Client::new(stream) {
        Ok(pair) => pair,
        Err(e) => return log::error!("the phone's apps: {e}"),
    };
    let mut entries: HashMap<u32, Entry> = HashMap::new();
    let mut next_id = 1u32;
    loop {
        loop {
            let command = match inbox.try_recv() {
                Ok(command) => command,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            };
            match command {
                Command::Open { component, label, data } => {
                    if let Some(entry) = entries.values_mut().find(|e| same_window(&e.component, &component)) {
                        entry.show = true;
                        // Open already: handed the file where it is, or the notification's intent.
                        if let Some((uri, kind)) = &data {
                            java_relaunch(entry.display, &component, uri, kind);
                        } else if is_notice(&component) {
                            java_relaunch(entry.display, &component, "", "");
                        }
                        continue;
                    }
                    let id = next_id;
                    next_id += 1;
                    match open(&mut client, id, &component, &label, data.as_ref()) {
                        Ok(entry) => {
                            entries.insert(id, entry);
                        }
                        Err(e) => {
                            log::warn!("{label}: {e}");
                            say(&format!("Android apps\n{label} could not open here: {e}"));
                        }
                    }
                }
                Command::Gone { display } => {
                    let gone: Vec<u32> = entries.iter().filter(|(_, e)| e.display == display).map(|(id, _)| *id).collect();
                    for id in gone {
                        close(&mut client, &mut entries, id);
                    }
                }
                Command::Tap { x, y } => {
                    if let Some(entry) = entries.iter_mut().max_by_key(|(id, _)| **id).map(|(_, e)| e) {
                        pass_on(entry, Input::Motion { x, y });
                        pass_on(entry, Input::Button { button: 0x110, pressed: true });
                        pass_on(entry, Input::Button { button: 0x110, pressed: false });
                    }
                }
                Command::Type { text } => {
                    if let Some(entry) = entries.iter_mut().max_by_key(|(id, _)| **id).map(|(_, e)| e) {
                        for character in text.chars() {
                            if character == '\n' {
                                pass_on(entry, Input::Key { code: 28, pressed: true });
                                pass_on(entry, Input::Key { code: 28, pressed: false });
                            } else {
                                pass_on(entry, Input::Text { character });
                            }
                        }
                    }
                }
                Command::Protected { display, on } => {
                    if let Some((id, entry)) = entries.iter_mut().find(|(_, e)| e.display == display) {
                        protect(&mut client, *id, entry, on);
                    }
                }
                Command::HelperGone => {
                    let all: Vec<u32> = entries.keys().copied().collect();
                    for id in all {
                        client.close(id);
                        entries.remove(&id);
                    }
                }
            }
        }
        // Until a pump brings nothing to act on: what acting on it asked of the compositor (a
        // new picture after a resize, a window closed) is sent by the next pump, before sleeping.
        loop {
            if let Err(e) = client::pump(&mut client, &mut queue) {
                return log::error!("the phone's apps: {e}");
            }
            let resized = std::mem::take(&mut client.resized);
            let closing = std::mem::take(&mut client.closing);
            let input = std::mem::take(&mut client.input);
            let away_changed = std::mem::take(&mut client.away_changed);
            if resized.is_empty() && closing.is_empty() && input.is_empty() && !away_changed {
                break;
            }
            for (id, width, height) in resized {
                if let Some(entry) = entries.get_mut(&id) {
                    resize(&mut client, id, entry, width, height);
                }
            }
            if away_changed {
                let away = client.away();
                for (id, entry) in entries.iter_mut() {
                    put_away(entry, away.contains(id));
                }
            }
            for id in closing {
                close(&mut client, &mut entries, id);
            }
            for told in input {
                match told {
                    Told::Input { window, input, .. } => {
                        if let Some(entry) = entries.get_mut(&window) {
                            pass_on(entry, input);
                        }
                    }
                    // Spatiand's input method, selected for an app's text field, is given up
                    // when the room's keyboard leaves that app (Shell.appFocus, RoomInput).
                    Told::Focus(window) => java_focus(window.and_then(|w| entries.get(&w)).map_or(-1, |e| e.display)),
                }
            }
        }
        // What the frame loop reads: which surface is which window, and which is to come out.
        if let Some(windows) = WINDOWS.get() {
            let mut shown = windows.shown.lock().unwrap();
            // A wish the frame loop has not taken yet is kept: it looks once a frame, and this
            // list is made again every few milliseconds.
            let waiting: Vec<u32> = shown.values().filter(|(_, show)| *show).map(|(id, _)| *id).collect();
            shown.clear();
            for (id, entry) in entries.iter_mut() {
                if let Some(surface) = entry.surface {
                    let show = std::mem::take(&mut entry.show) || waiting.contains(id);
                    shown.insert(surface, (*id, show));
                }
            }
        }
        if !sleep(&wayland, &woken) {
            return log::error!("the phone's apps: the compositor has closed the connection");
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
            log::warn!("the phone's apps: poll: {}", std::io::Error::last_os_error());
            break;
        }
    }
    // Every wake read off at once: the commands themselves are in the channel.
    let mut bytes = [0u8; 64];
    while matches!(std::io::Read::read(&mut &*woken, &mut bytes), Ok(n) if n > 0) {}
    // Data still to read comes first: the pump reads it and notices the end itself after.
    fds[0].revents & libc::POLLIN != 0 || fds[0].revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) == 0
}

/// A new reader the window's size, a display drawing into it, and the app started there.
fn open(client: &mut Client, id: u32, component: &str, label: &str, data: Option<&(String, String)>) -> Result<Entry, String> {
    let size = FIRST_SIZE;
    let (output, window) = Output::for_window(size).map_err(|e| e.to_string())?;
    let display = java_open(component, window, size, data).ok_or("the helper could not put it on a display")?;
    client.open(id, &app_id(package_of(component)), label);
    let surface = client.windows.get(&id).map(|w| wayland_client::Proxy::id(&w.surface).protocol_id());
    if let Err(e) = client.show(id, Converted::of(output.clone(), size)) {
        // The display and its app are made already: not left running where nobody sees them.
        java_close(display);
        client.close(id);
        return Err(e);
    }
    log::info!("{label} is on display {display}, window {id}");
    hear(display, package_of(component));
    Ok(Entry {
        component: component.to_string(),
        label: label.to_string(),
        display,
        output,
        window,
        away: false,
        away_reader: None,
        size,
        surface,
        show: false,
        buttons: 0,
        down_time: 0,
        hovering: false,
        pointer: (0.0, 0.0),
        meta: 0,
        button: None,
    })
}

/// The room has asked the window to be this size: the display follows, with a new reader to
/// draw into at that size.
fn resize(client: &mut Client, id: u32, entry: &mut Entry, width: i32, height: i32) {
    if width <= 0 || height <= 0 {
        return;
    }
    let size = ((width as u32).max(SMALLEST), (height as u32).max(SMALLEST));
    if size == entry.size {
        return;
    }
    let (output, window) = match Output::for_window(size) {
        Ok(made) => made,
        Err(e) => return log::warn!("window {id}: no reader for {}x{}: {e}", size.0, size.1),
    };
    // Away, it goes on drawing into the small one, at its new size; the new reader waits.
    let into = entry.away_reader.as_ref().filter(|_| entry.away).map_or(window, |(_, small)| *small);
    java_resize(entry.display, into, size);
    // The old reader lives on in any picture of it the compositor still draws.
    entry.output = output.clone();
    entry.window = window;
    entry.size = size;
    if entry.button.is_some() {
        return protect(client, id, entry, true);
    }
    if let Err(e) = client.show(id, Converted::of(output, size)) {
        log::warn!("window {id}: {e}");
    }
}

/// **An app's window put away in the room, or brought back** (`Client::away_changed`): while it is
/// away its display draws into a reader of [`AWAY_SIZE`] that nobody takes, and into its own again
/// the moment it is back, so that the next picture is its own -- until then the last one before it
/// went away is shown. Android composes a display's picture for every one its app draws, and the
/// room took each and threw all but the newest away while nobody saw it; the app goes on as it was,
/// its sound too.
///
/// A workaround, named: the proper way is a display that is on and composes nothing, which Android
/// does not give the shell -- a display given no surface at all is off, and Android puts the app on
/// it to sleep (a film stops; its sound with it). What is left while away is the app's own drawing
/// and Android's composing of it into 16 by 16 pixels.
fn put_away(entry: &mut Entry, away: bool) {
    if away == entry.away {
        return;
    }
    if away && entry.away_reader.is_none() {
        match Output::for_window(AWAY_SIZE) {
            Ok(made) => entry.away_reader = Some(made),
            Err(e) => return log::warn!("{}: no reader to draw into while it is away: {e}", entry.label),
        }
    }
    let into = if away { entry.away_reader.as_ref().map_or(entry.window, |(_, small)| *small) } else { entry.window };
    java_resize(entry.display, into, entry.size);
    entry.away = away;
    log::info!("{}: {}", entry.label, if away { "put away: its display draws into a reader nobody takes" } else { "shown again: its display draws into its window" });
}

/// Show the note in place of an app's picture while it hides it, or its picture again.
fn protect(client: &mut Client, id: u32, entry: &mut Entry, on: bool) {
    let shown = if on {
        log::info!("{} hides its picture: the note in its place", entry.label);
        let (pixels, button) = note(&entry.label, entry.size);
        entry.button = Some(button);
        client.show_pixels(id, entry.size, &pixels)
    } else {
        log::info!("{} shows its picture again", entry.label);
        entry.button = None;
        client.show(id, Converted::of(entry.output.clone(), entry.size))
    };
    if let Err(e) = shown {
        log::warn!("window {id}: {e}");
    }
}

/// The note an app that hides its picture gets in its place -- Android shows such an app only
/// on the phone's own screen and on the glasses', never in a picture of a display that is not
/// secure, which only a system app may make -- with a button that lends it the glasses: flat,
/// as on a screen. Xrgb8888 at `size`, and the button's place in it.
fn note(label: &str, size: (u32, u32)) -> (Vec<u8>, [f32; 4]) {
    use spatiand_render::text::{TextImage, TextRenderer};
    thread_local! {
        static TEXT: std::cell::RefCell<Option<TextRenderer>> = const { std::cell::RefCell::new(None) };
    }
    const PAPER: [u8; 3] = [24, 27, 36];
    const BUTTON: [u8; 3] = [58, 108, 228];
    let (w, h) = (size.0 as usize, size.1 as usize);
    let mut pixels = Vec::with_capacity(w * h * 4);
    for _ in 0..w * h {
        pixels.extend_from_slice(&[PAPER[2], PAPER[1], PAPER[0], 255]);
    }
    // A straight-alpha RGBA image laid on the BGRX paper, its top-left at (x, y).
    let lay = |pixels: &mut Vec<u8>, image: &TextImage, x: usize, y: usize| {
        for row in 0..image.height as usize {
            for col in 0..image.width as usize {
                let (px, py) = (x + col, y + row);
                if px >= w || py >= h {
                    continue;
                }
                let s = &image.rgba[(row * image.width as usize + col) * 4..][..4];
                let a = s[3] as u32;
                let d = &mut pixels[(py * w + px) * 4..][..4];
                for (channel, source) in [(0usize, 2usize), (1, 1), (2, 0)] {
                    d[channel] = ((s[source] as u32 * a + d[channel] as u32 * (255 - a)) / 255) as u8;
                }
            }
        }
    };
    let scale = (h as f32 / 800.0).clamp(0.35, 3.0);
    TEXT.with(|text| {
        let mut text = text.borrow_mut();
        let text = text.get_or_insert_with(TextRenderer::new);
        let title = text.render(&format!("{label} hides its picture"), 46.0 * scale, (w as f32 * 0.86) as u32, [240, 244, 255, 255]);
        let body = text.render(
            "Android shows it only on the phone's own screen and on the glasses', so here it would be black.",
            27.0 * scale,
            (w as f32 * 0.72) as u32,
            [176, 186, 206, 255],
        );
        let words = text.render("Show it on the glasses, flat", 31.0 * scale, (w as f32 * 0.7) as u32, [255, 255, 255, 255]);
        let top = (h as f32 * 0.24) as usize;
        lay(&mut pixels, &title, w.saturating_sub(title.width as usize) / 2, top);
        let below = top + title.height as usize + (22.0 * scale) as usize;
        lay(&mut pixels, &body, w.saturating_sub(body.width as usize) / 2, below);
        let (bw, bh) = (words.width as f32 + 88.0 * scale, words.height as f32 + 44.0 * scale);
        let (bx, by) = ((w as f32 - bw) / 2.0, (h as f32 * 0.68 - bh / 2.0).max((below + body.height as usize) as f32 + 30.0 * scale));
        let radius = bh / 2.0;
        for py in by as usize..((by + bh) as usize).min(h) {
            for px in bx as usize..((bx + bw) as usize).min(w) {
                // Round ends: a pill.
                let (fx, fy) = (px as f32 + 0.5, py as f32 + 0.5);
                let cx = fx.clamp(bx + radius, bx + bw - radius);
                let cy = by + radius;
                if (fx - cx).powi(2) + (fy - cy).powi(2) > radius * radius {
                    continue;
                }
                pixels[(py * w + px) * 4..][..3].copy_from_slice(&[BUTTON[2], BUTTON[1], BUTTON[0]]);
            }
        }
        lay(&mut pixels, &words, (bx + (bw - words.width as f32) / 2.0) as usize, (by + (bh - words.height as f32) / 2.0) as usize);
        (pixels, [bx, by, bx + bw, by + bh])
    })
}

fn close(client: &mut Client, entries: &mut HashMap<u32, Entry>, id: u32) {
    if let Some(entry) = entries.remove(&id) {
        java_close(entry.display);
        log::info!("{} closed, display {}", entry.component, entry.display);
    }
    client.close(id);
}

/// The app's sound, which the helper takes off the speakers, placed at its window as the room
/// places a host's: 16-bit stereo at 48 kHz from a pipe, fed to its window's slot until the
/// helper closes it (the window closed, or the helper went).
fn hear(display: i32, package: &str) {
    let Some(fd) = java_sound(display, package) else {
        return log::info!("{package}: its sound stays where Android plays it");
    };
    let app_id = app_id(package);
    let started = std::thread::Builder::new().name(format!("sound {display}")).spawn(move || {
        use std::io::Read;
        use std::os::fd::FromRawFd;
        let mut pipe = unsafe { std::fs::File::from_raw_fd(fd) };
        let mut bytes = vec![0u8; 3840];
        let mut held: Vec<u8> = Vec::new();
        let mut samples: Vec<i16> = Vec::new();
        let sound = crate::heard::Sound::new(spatiand_audio::server::Player::local());
        // The first second of sound is measured and said once: what reached the room, how loud.
        let mut heard = false;
        let mut measured = 0usize;
        let mut loudest = 0u16;
        loop {
            let n = match pipe.read(&mut bytes) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            held.extend_from_slice(&bytes[..n]);
            // Whole frames only: two channels of two bytes.
            let whole = held.len() / 4 * 4;
            samples.clear();
            samples.extend(held[..whole].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])));
            held.drain(..whole);
            let peak = samples.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
            heard |= peak > 64;
            if heard && measured < 48000 * 2 {
                measured += samples.len();
                loudest = loudest.max(peak);
                if measured >= 48000 * 2 {
                    let slot = crate::heard::slot_of(&app_id);
                    log::info!("{app_id}: its sound has reached the room (slot {slot:?}, peak {loudest} in its first second)");
                }
            }
            sound.feed(&app_id, &samples, 2);
        }
        log::info!("{app_id}: its sound has ended");
    });
    if let Err(e) = started {
        log::warn!("{package}: no thread for its sound: {e}");
        unsafe { libc::close(fd) };
    }
}

// --- what the buddy does, as Android's events ---

fn pass_on(entry: &mut Entry, input: Input) {
    let display = entry.display;
    let now = uptime_ms();
    // The note on an app that hides its picture: its button is the one thing to press, and
    // nothing pointed at the black behind it reaches the app. Keys still do.
    if let Some([x0, y0, x1, y1]) = entry.button {
        match input {
            Input::Motion { x, y } => entry.pointer = (x as f32, y as f32),
            Input::Button { button: 0x110, pressed: false } => {
                let (x, y) = entry.pointer;
                if (x0..=x1).contains(&x) && (y0..=y1).contains(&y) {
                    log::info!("{}: shown flat on the glasses", entry.label);
                    java_show_flat(display, &entry.label);
                }
            }
            Input::Key { .. } => {}
            _ => {}
        }
        if !matches!(input, Input::Key { .. }) {
            return;
        }
    }
    match input {
        Input::Motion { x, y } => {
            entry.pointer = (x as f32, y as f32);
            if entry.buttons != 0 {
                java_motion(display, ACTION_MOVE, entry.buttons, 0, entry.pointer, (0.0, 0.0), entry.down_time);
            } else {
                if !entry.hovering {
                    entry.hovering = true;
                    java_motion(display, ACTION_HOVER_ENTER, 0, 0, entry.pointer, (0.0, 0.0), 0);
                }
                java_motion(display, ACTION_HOVER_MOVE, 0, 0, entry.pointer, (0.0, 0.0), 0);
            }
        }
        Input::Leave => {
            if entry.hovering && entry.buttons == 0 {
                entry.hovering = false;
                java_motion(display, ACTION_HOVER_EXIT, 0, 0, entry.pointer, (0.0, 0.0), 0);
            }
        }
        Input::Button { button, pressed } => {
            let bit = match button {
                0x110 => 1, // BTN_LEFT: BUTTON_PRIMARY
                0x111 => 2, // BTN_RIGHT: BUTTON_SECONDARY
                0x112 => 4, // BTN_MIDDLE: BUTTON_TERTIARY
                // The side buttons are back and forward, as Android's own mice have them.
                0x113 => return java_key(display, if pressed { KEY_DOWN } else { KEY_UP }, KEYCODE_BACK, 0, now),
                0x114 => return java_key(display, if pressed { KEY_DOWN } else { KEY_UP }, KEYCODE_FORWARD, 0, now),
                _ => return,
            };
            if pressed {
                if entry.buttons & bit != 0 {
                    return;
                }
                if entry.buttons == 0 {
                    if entry.hovering {
                        entry.hovering = false;
                        java_motion(display, ACTION_HOVER_EXIT, 0, 0, entry.pointer, (0.0, 0.0), 0);
                    }
                    entry.down_time = now;
                    entry.buttons = bit;
                    java_motion(display, ACTION_DOWN, entry.buttons, 0, entry.pointer, (0.0, 0.0), entry.down_time);
                } else {
                    entry.buttons |= bit;
                }
                java_motion(display, ACTION_BUTTON_PRESS, entry.buttons, bit, entry.pointer, (0.0, 0.0), entry.down_time);
            } else {
                if entry.buttons & bit == 0 {
                    return;
                }
                entry.buttons &= !bit;
                java_motion(display, ACTION_BUTTON_RELEASE, entry.buttons, bit, entry.pointer, (0.0, 0.0), entry.down_time);
                if entry.buttons == 0 {
                    java_motion(display, ACTION_UP, 0, 0, entry.pointer, (0.0, 0.0), entry.down_time);
                    entry.hovering = true;
                    java_motion(display, ACTION_HOVER_ENTER, 0, 0, entry.pointer, (0.0, 0.0), 0);
                }
            }
        }
        // Android's scroll axis is up for positive; the room's, down.
        Input::Scroll { horizontal, vertical } => java_motion(
            display,
            ACTION_SCROLL,
            entry.buttons,
            0,
            entry.pointer,
            ((-vertical / NOTCH) as f32, (horizontal / NOTCH) as f32),
            0,
        ),
        Input::FingerScroll { horizontal, vertical } => java_motion(
            display,
            ACTION_SCROLL,
            entry.buttons,
            0,
            entry.pointer,
            ((-vertical / PIXELS_PER_SCROLL) as f32, (horizontal / PIXELS_PER_SCROLL) as f32),
            0,
        ),
        Input::ScrollStop => {}
        // Typed whole, as the Mac and a host type the same character: as the keys Android's
        // virtual keyboard makes it with (the helper's `text`), or -- what no key makes, an
        // emoji, CJK -- committed into the app's text field by Spatiand's own input method
        // (RoomInput), selected for it while it is needed.
        Input::Text { character } => java_text(display, &character.to_string()),
        Input::Key { code, pressed } => {
            let Some(key) = super::keys::to_android(code) else { return };
            entry.meta = meta_after(entry.meta, key, pressed);
            java_key(display, if pressed { KEY_DOWN } else { KEY_UP }, key, entry.meta, now);
        }
    }
}

/// KeyEvent's meta state after a key: the modifiers held, each side's own bit and the bit for
/// either; caps lock turned over on each press.
fn meta_after(meta: i32, key: i32, pressed: bool) -> i32 {
    const SHIFT: i32 = 0x1;
    const ALT: i32 = 0x2;
    const CTRL: i32 = 0x1000;
    const META: i32 = 0x10000;
    const CAPS: i32 = 0x100000;
    let side = match key {
        59 => 0x40,     // SHIFT_LEFT
        60 => 0x80,     // SHIFT_RIGHT
        57 => 0x10,     // ALT_LEFT
        58 => 0x20,     // ALT_RIGHT
        113 => 0x2000,  // CTRL_LEFT
        114 => 0x4000,  // CTRL_RIGHT
        117 => 0x20000, // META_LEFT
        118 => 0x40000, // META_RIGHT
        115 => return if pressed { meta ^ CAPS } else { meta },
        _ => return meta,
    };
    let mut meta = if pressed { meta | side } else { meta & !side };
    for (either, sides) in [(SHIFT, 0xC0), (ALT, 0x30), (CTRL, 0x6000), (META, 0x60000)] {
        meta = if meta & sides != 0 { meta | either } else { meta & !either };
    }
    meta
}

fn uptime_ms() -> i64 {
    let mut now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) };
    now.tv_sec * 1000 + now.tv_nsec / 1_000_000
}

// --- the frame loop's side: which of its windows are these ---

/// Bring out a window opened again from the launcher, as the Mac's own are (`size_new_windows`).
pub fn size_new_windows(state: &mut crate::Spatiand) {
    use smithay::reexports::wayland_server::Resource;
    use smithay::wayland::seat::WaylandFocus;
    let Some(windows) = WINDOWS.get() else { return };
    let wanted: Vec<u32> = {
        let mut shown = windows.shown.lock().unwrap();
        shown.iter_mut().filter_map(|(surface, (_, show))| std::mem::take(show).then_some(*surface)).collect()
    };
    if wanted.is_empty() {
        return;
    }
    // Only the phone's apps' own windows: a surface's number is its connection's alone, and a
    // host's first window, made by the same client code, has the same one.
    let prefix = format!("remote.{HOST}.");
    let all: Vec<smithay::desktop::Window> = state.space.elements().cloned().collect();
    for window in all {
        if !state.app_id_of(&window).is_some_and(|a| a.starts_with(&prefix)) {
            continue;
        }
        let Some(surface) = window.wl_surface() else { continue };
        if !wanted.contains(&surface.id().protocol_id()) {
            continue;
        }
        if let Some(mut placement) = state.layout.get(&window).filter(|_| !state.layout.is_pinned(&window)) {
            placement.yaw = state.spawn_yaw;
            placement.pitch = crate::window::clamp_pitch(state.layout.view_pitch);
            state.layout.set(&window, placement);
        }
        state.show_window(&window);
        state.focus_window(&window);
    }
}

// --- the calls on Shell.java ---

fn java_sound(display: i32, package: &str) -> Option<i32> {
    let fd = jni::with_shell(|env, class| unsafe {
        let method = jni::shell_method(env, class, c"appSound", c"(ILjava/lang/String;)I")?;
        let args = [jvalue { i: display }, jvalue { l: jni::new_string(env, package) }];
        Some(((**env).v1_1.CallStaticIntMethodA)(env, class, method, args.as_ptr()))
    })??;
    (fd >= 0).then_some(fd)
}

fn java_show_flat(display: i32, label: &str) {
    jni::with_shell(|env, class| unsafe {
        let Some(method) = jni::shell_method(env, class, c"showFlat", c"(ILjava/lang/String;)V") else { return };
        let args = [jvalue { i: display }, jvalue { l: jni::new_string(env, label) }];
        ((**env).v1_1.CallStaticVoidMethodA)(env, class, method, args.as_ptr());
    });
}

/// Start Spatiand's shell helper, if it is not there: something else in the room needs it.
pub fn start_helper() {
    if !READY.load(Ordering::SeqCst) {
        java_start_helper();
    }
}

fn java_start_helper() {
    jni::with_shell(|env, class| unsafe {
        let Some(method) = jni::shell_method(env, class, c"startHelper", c"()V") else { return };
        ((**env).v1_1.CallStaticVoidMethodA)(env, class, method, std::ptr::null());
    });
}

/// An app started on a display it is on already, handed a file to view.
fn java_relaunch(display: i32, component: &str, uri: &str, kind: &str) {
    jni::with_shell(|env, class| unsafe {
        let Some(method) = jni::shell_method(env, class, c"relaunch", c"(ILjava/lang/String;Ljava/lang/String;Ljava/lang/String;)I") else { return };
        let args = [jvalue { i: display }, jvalue { l: jni::new_string(env, component) }, jvalue { l: jni::new_string(env, uri) }, jvalue { l: jni::new_string(env, kind) }];
        ((**env).v1_1.CallStaticIntMethodA)(env, class, method, args.as_ptr());
    });
}

fn java_open(component: &str, window: *mut ndk_sys::ANativeWindow, size: (u32, u32), data: Option<&(String, String)>) -> Option<i32> {
    let display = jni::with_shell(|env, class| unsafe {
        let method = jni::shell_method(env, class, c"openApp", c"(Ljava/lang/String;Landroid/view/Surface;IILjava/lang/String;Ljava/lang/String;)I")?;
        let surface = ndk_sys::ANativeWindow_toSurface(env.cast(), window);
        if surface.is_null() {
            return None;
        }
        // No file: Java's nulls.
        let (uri, kind) = match data {
            Some((u, k)) => (jni::new_string(env, u), jni::new_string(env, k)),
            None => (std::ptr::null_mut(), std::ptr::null_mut()),
        };
        let args = [
            jvalue { l: jni::new_string(env, component) },
            jvalue { l: surface.cast() },
            jvalue { i: size.0 as i32 },
            jvalue { i: size.1 as i32 },
            jvalue { l: uri },
            jvalue { l: kind },
        ];
        Some(((**env).v1_1.CallStaticIntMethodA)(env, class, method, args.as_ptr()))
    })??;
    (display >= 0).then_some(display)
}

fn java_resize(display: i32, window: *mut ndk_sys::ANativeWindow, size: (u32, u32)) {
    jni::with_shell(|env, class| unsafe {
        let Some(method) = jni::shell_method(env, class, c"resizeApp", c"(ILandroid/view/Surface;II)V") else { return };
        let surface = ndk_sys::ANativeWindow_toSurface(env.cast(), window);
        if surface.is_null() {
            return;
        }
        let args = [jvalue { i: display }, jvalue { l: surface.cast() }, jvalue { i: size.0 as i32 }, jvalue { i: size.1 as i32 }];
        ((**env).v1_1.CallStaticVoidMethodA)(env, class, method, args.as_ptr());
    });
}

fn java_close(display: i32) {
    jni::with_shell(|env, class| unsafe {
        let Some(method) = jni::shell_method(env, class, c"closeApp", c"(I)V") else { return };
        let args = [jvalue { i: display }];
        ((**env).v1_1.CallStaticVoidMethodA)(env, class, method, args.as_ptr());
    });
}

fn java_motion(display: i32, action: i32, buttons: i32, action_button: i32, at: (f32, f32), scroll: (f32, f32), down_time: i64) {
    jni::with_shell(|env, class| unsafe {
        let Some(method) = jni::shell_method(env, class, c"appMotion", c"(IIIIFFFFJ)V") else { return };
        let args = [
            jvalue { i: display },
            jvalue { i: action },
            jvalue { i: buttons },
            jvalue { i: action_button },
            jvalue { f: at.0 },
            jvalue { f: at.1 },
            jvalue { f: scroll.0 },
            jvalue { f: scroll.1 },
            jvalue { j: down_time },
        ];
        ((**env).v1_1.CallStaticVoidMethodA)(env, class, method, args.as_ptr());
    });
}

fn java_text(display: i32, text: &str) {
    jni::with_shell(|env, class| unsafe {
        let Some(method) = jni::shell_method(env, class, c"appText", c"(ILjava/lang/String;)V") else { return };
        let args = [jvalue { i: display }, jvalue { l: jni::new_string(env, text) }];
        ((**env).v1_1.CallStaticVoidMethodA)(env, class, method, args.as_ptr());
    });
}

fn java_focus(display: i32) {
    jni::with_shell(|env, class| unsafe {
        let Some(method) = jni::shell_method(env, class, c"appFocus", c"(I)V") else { return };
        let args = [jvalue { i: display }];
        ((**env).v1_1.CallStaticVoidMethodA)(env, class, method, args.as_ptr());
    });
}

fn java_key(display: i32, action: i32, key: i32, meta: i32, down_time: i64) {
    jni::with_shell(|env, class| unsafe {
        let Some(method) = jni::shell_method(env, class, c"appKey", c"(IIIIJ)V") else { return };
        let args = [jvalue { i: display }, jvalue { i: action }, jvalue { i: key }, jvalue { i: meta }, jvalue { j: down_time }];
        ((**env).v1_1.CallStaticVoidMethodA)(env, class, method, args.as_ptr());
    });
}
