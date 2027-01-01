//! What is the Mac's: where the picture goes, where the input comes from, and the C calls that
//! hand both over from the app.
//!
//! The frame loop is not here. It is `spatiand-android`'s `backend.rs`, compiled by path below,
//! because the Mac is the same case as the Beam Pro: an app hosts the compositor, hands it a
//! window to draw into, and tells it what the pointer and the keys did. What that file asks of
//! "the platform it runs on" is the names in this module:
//!
//! | it asks for | on the Mac |
//! |---|---|
//! | [`NativeWindow`], [`egl`] | a `CALayer` on the glasses' screen, drawn into through ANGLE |
//! | [`controller`] | the Mac's mouse, trackpad and keyboard |
//! | [`pads`] | game controllers, as the app's `GameController` reports them |
//! | [`take_glasses`] | the glasses' USB, through IOKit |
//! | [`remote_video`] | `IOSurface`s: a host's decoded picture, or a Mac window's captured one |
//! | [`local_apps`], [`launch_local`] | this Mac's applications, whose windows come into the room |
//! | [`record`] | the glasses' view to a file |
//! | [`desk_tick`] | 2D mode: the session's windows as the Mac's own ([`desk`]) |
//! | `crate::bluetooth` | IOBluetooth, through the app ([`bluetooth`]) |

#[path = "../../../spatiand-android/src/android/backend.rs"]
pub mod backend;
mod aside;
pub mod bluetooth;
pub mod controller;
pub mod desk;
pub mod egl;
pub mod ffi;
pub mod keycodes;
/// A character as the key that types it on a US layout: Android's table, which is not Android's.
#[path = "../../../spatiand-android/src/android/keys.rs"]
pub mod keys;
pub mod local;
mod logging;
pub mod pads;
pub mod panel;
pub mod pasteboard;
/// The recorder: the Beam Pro's, with the Mac's encoder ([`record_codec`]) and the same file.
#[path = "../../../spatiand-android/src/android/record.rs"]
pub mod record;
pub mod record_codec;
/// The recording's Matroska file: the Beam Pro's writer.
#[path = "../../../spatiand-android/src/android/mkv.rs"]
pub mod mkv;
pub mod remote_video;
pub mod volume;

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Something the app handed over to draw into, let go of when dropped: a `CALayer`, or -- with
/// no layer at all -- a picture of this size that goes nowhere, which is what the tests draw.
pub struct NativeWindow {
    pub layer: *mut c_void,
    pub size: (i32, i32),
}

// Only ever drawn into from the compositor's thread; handed there through `Shared`.
unsafe impl Send for NativeWindow {}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRetain(object: *const c_void) -> *const c_void;
    fn CFRelease(object: *const c_void);
}

impl NativeWindow {
    /// Hold `layer` (the caller keeps its own reference), or nothing if it is null.
    pub fn new(layer: *mut c_void, size: (i32, i32)) -> NativeWindow {
        if !layer.is_null() {
            unsafe { CFRetain(layer) };
        }
        NativeWindow { layer, size }
    }

    pub fn size(&self) -> (i32, i32) {
        self.size
    }
}

impl Drop for NativeWindow {
    fn drop(&mut self) {
        if !self.layer.is_null() {
            unsafe { CFRelease(self.layer) };
        }
    }
}

/// A window handed over by the app, and which one it is, so the compositor can notice a new
/// one and the app can wait until an old one is let go.
#[derive(Default)]
pub struct Slot {
    pub window: Mutex<Option<NativeWindow>>,
    /// Bumped whenever the window is replaced or taken away.
    pub generation: AtomicU64,
    /// The generation the compositor has caught up with: everything older is no longer drawn.
    pub seen: AtomicU64,
}

impl Slot {
    pub fn set(&self, window: Option<NativeWindow>) -> u64 {
        *self.window.lock().unwrap() = window;
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        // Taken up, or let go of, on the loop's next pass: now, if it sleeps with no glasses.
        crate::wake::room();
        generation
    }

    /// Wait, up to a second, for the compositor to stop drawing into whatever came before
    /// `generation`.
    pub fn wait_released(&self, generation: u64) {
        let deadline = Instant::now() + Duration::from_secs(1);
        while self.seen.load(Ordering::SeqCst) < generation && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

/// What the app and the compositor's thread share.
#[derive(Default)]
pub struct Shared {
    /// The glasses' screen.
    pub glasses: Slot,
    /// Android's second window, the phone's touch area. On the Mac, a window on a monitor
    /// beside the glasses, there only while a window of the room's is shown on it (`sp_screen`).
    pub phone: Slot,
    /// Set when the glasses are to be let go of, so an open handle is closed.
    pub usb_gone: AtomicBool,
    /// A line for the app's menu.
    pub status: Mutex<String>,
    pub running: AtomicBool,
    /// Whether the app wants the glasses held at all: off, they are left for something else.
    pub glasses_wanted: AtomicBool,
}

/// The app's Recentre, for the session to do as the HUD's Recentre does.
pub fn recentre_requested() -> &'static AtomicBool {
    static REQUESTED: AtomicBool = AtomicBool::new(false);
    &REQUESTED
}

/// The app asking for the window that has the keyboard to be closed, as its bar's cross does:
/// a keyboard's way to it, for a buddy with no controller to hand.
pub fn close_requested() -> &'static AtomicBool {
    static REQUESTED: AtomicBool = AtomicBool::new(false);
    &REQUESTED
}

/// A picture of the room asked for from outside it (`kill -USR1`), taken as the settings'
/// screenshot is: whatever menu is up put away first, without the pointer, with the shutter
/// (`crate::shot`).
pub fn screenshot_requested() -> &'static AtomicBool {
    static REQUESTED: AtomicBool = AtomicBool::new(false);
    &REQUESTED
}

/// A rig asking for a picture of the room as it stands -- its menus, lists and pointer are what
/// the app's test modes take pictures of -- from the next frame drawn, silently: `sp_screenshot`.
pub fn picture_requested() -> &'static AtomicBool {
    static REQUESTED: AtomicBool = AtomicBool::new(false);
    &REQUESTED
}

/// **`kill -USR1` asks for a picture and `kill -USR2` starts or stops a recording**, as on the
/// Deck (`spatiand::shutdown`): a way to see what the glasses show from outside, over ssh, with
/// no one wearing them. Before this, SIGUSR1 to the Mac's room had no handler and ended it.
///
///     kill -USR1 $(pgrep -x Spatiand)
///
/// Installed as the app starts (`sp_catch_requests`, from main.swift's `handleSignals`) and again
/// as the room does (`prepare`), so a request is never the app's end whether or not the room is
/// up; one asked for while no frame is drawn waits for the next. The handlers only store to an
/// atomic, which is async-signal-safe, and stay installed: these are asked for again and again.
pub fn catch_requests() {
    extern "C" fn picture(_: libc::c_int) {
        screenshot_requested().store(true, Ordering::SeqCst);
    }
    extern "C" fn recording(_: libc::c_int) {
        record::toggle_asked().store(true, Ordering::SeqCst);
    }
    logging::init();
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // SAFETY: both handlers do nothing but an atomic store.
        unsafe {
            libc::signal(libc::SIGUSR1, picture as extern "C" fn(libc::c_int) as libc::sighandler_t);
            libc::signal(libc::SIGUSR2, recording as extern "C" fn(libc::c_int) as libc::sighandler_t);
        }
        log::info!("kill -USR1 asks for a screenshot, -USR2 starts or stops a recording");
    });
}

pub fn shared() -> &'static Arc<Shared> {
    static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();
    SHARED.get_or_init(|| {
        let shared = Shared::default();
        shared.glasses_wanted.store(true, Ordering::SeqCst);
        Arc::new(shared)
    })
}

// --- what `backend` asks of the platform it runs on ---

/// The trackpad's two fingers have lifted from a scroll since this was last asked
/// (`sp_scroll_end`): the frame loop ends the gesture for the client.
pub fn scroll_ended() -> bool {
    ffi::SCROLL_END.swap(false, std::sync::atomic::Ordering::SeqCst)
}

/// With nothing to draw into: the session's windows shown on the Mac's desktop, if the app has
/// asked for 2D mode. True while it has, so the loop goes round at a window's pace.
pub fn desk_tick(state: &mut crate::Spatiand) -> bool {
    desk::tick(state)
}

/// Whether the session was asked for 2D mode, and has no glasses yet.
pub fn desk_on() -> bool {
    desk::on()
}

/// When the loop is next to go round with nothing to draw into and nothing else happening: 2D mode's
/// next frame or list ([`desk::due`]), or glasses that are there and would not open tried once
/// more ([`Again`]).
pub fn desk_due() -> Option<Duration> {
    let again = AGAIN.lock().unwrap().due(Instant::now());
    [desk::due(), again].into_iter().flatten().min()
}

/// The Mac's pasteboard, a peer of the session's clipboard as a host is ([`pasteboard`]).
pub fn local_clipboard() -> Option<crate::remote::LocalClipboard> {
    Some(pasteboard::peer())
}

/// macOS is offered the glasses' two-eye picture at 60 Hz only: asked for the Deck's 72, the
/// glasses agree and the Mac goes on showing one eye.
pub const REFRESH_MHZ: i32 = 60_000;
/// How far ahead the head is predicted: this frame through the window server on its next
/// refresh, then scanout.
pub const PREDICT_AHEAD_S: f64 = 2.0 / 60.0;
/// What to do about there being no glasses, under the message that says so.
pub const PLUG_HINT: &str = "Plug the glasses into this Mac.";
/// Wi-Fi and Bluetooth are System Settings' own panes, brought here as windows.
pub const PANELS: spatiand_shell::DesktopPanels = spatiand_shell::DesktopPanels::ALL;

/// The room's Bluetooth page's devices: this Mac's, through IOBluetooth ([`bluetooth`]), as the
/// Deck's are BlueZ's and the Beam Pro's Android's (`crate::bluetooth::Adapter`).
pub fn bluetooth_devices() -> crate::bluetooth::Devices {
    crate::bluetooth::Devices::start_with(bluetooth::Mac, bluetooth::add_device)
}

/// This Mac's applications, as the app listed them.
pub fn local_apps() -> Vec<spatiand_shell::AppEntry> {
    local::apps()
}

pub fn launch_local(app: &spatiand_shell::AppEntry) {
    local::launch(app);
}

/// The Mac's list is given before the session starts, and again whenever an application is
/// installed, removed or updated in /Applications, /System/Applications or ~/Applications: the
/// app watches them (FSEvents) and lists them anew, as the Beam Pro's list follows the phone's
/// installs and the Deck's launcher re-reads its entries.
pub fn local_apps_changed() -> Option<Vec<spatiand_shell::AppEntry>> {
    local::apps_changed()
}

pub fn return_to_desktop() {
    ffi::tell(ffi::Asked::ReturnToDesktop, "");
}

pub fn system_settings(panel: &str) {
    ffi::tell(ffi::Asked::SystemSettings, panel);
}

/// Whether this Mac has a monitor beside the glasses, as the app last said (`sp_screen_available`).
pub static SCREEN_THERE: AtomicBool = AtomicBool::new(false);

/// Whether there is a screen of the device's own to show a window on. The Mac's is a monitor,
/// and its window is made only when one is shown, so the second window says nothing here.
pub fn screen_there(_second_window: bool) -> bool {
    SCREEN_THERE.load(Ordering::SeqCst)
}

/// A picture was drawn for that screen. ANGLE puts its Metal layer into the window's when it
/// first presents, from the compositor's thread, which has no run loop to commit that: it is
/// committed here, as the glasses' is in `egl::pace` -- but that one's turn comes only every
/// 120 frames once the glasses' window is old, and this window is new each time.
pub fn screen_drawn() {
    egl::flush_layers();
}

/// A window is to be shown on that screen, or no longer: the app makes or closes its window.
pub fn screen_show(on: bool) {
    ffi::tell(if on { ffi::Asked::ScreenShow } else { ffi::Asked::ScreenHide }, "");
}

/// Computers the app says this Mac has paired with: (address, fingerprint).
pub static PAIRED: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// The computers the app has paired with become the preferences' remote hosts, as the Deck's
/// are: pairing happens in the app's menu, and the room connects to what was paired there.
pub fn adopt_paired_hosts(prefs: &mut crate::prefs::Prefs) {
    let mut changed = false;
    for (address, fingerprint) in PAIRED.lock().unwrap().iter() {
        if prefs.remotes.iter().any(|r| &r.host == address) {
            continue;
        }
        log::info!("adopting {address} from the app");
        prefs.remotes.push(crate::prefs::RemoteHost {
            host: address.clone(),
            fingerprint: fingerprint.clone(),
            launch: Vec::new(),
            on_demand: false,
        });
        changed = true;
    }
    if changed {
        prefs.save();
    }
}

/// When the glasses were last looked for, and whether they were there.
static LOOKED: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
const LOOK_EVERY: Duration = Duration::from_secs(1);

fn glasses_present() -> bool {
    let mut looked = LOOKED.lock().unwrap();
    match *looked {
        Some((when, present)) if when.elapsed() < LOOK_EVERY => present,
        _ => {
            let present = if std::env::var("SPATIAND_HMD").as_deref() == Ok("null") {
                true
            } else {
                spatiand_hmd::is_present()
            };
            *looked = Some((Instant::now(), present));
            present
        }
    }
}

/// **When glasses that did not open are tried again.** Plugged in, their interfaces come one after
/// another and the app starts at the first; opened then, one is missing. With a display of theirs there
/// the frames come round and try again; with none -- and macOS may be keeping it back, which only glasses
/// that are open can be asked about -- the loop sleeps until something happens. An interface coming is
/// that something: the app says each (`sp_glasses_interfaces`), and they are looked for again at once.
///
/// **A workaround, for the rest**: all their interfaces are there and they do not open -- another program
/// has seized them, or they do not answer yet -- and nothing here says when that is over: tried again a
/// second later and so many times. The proper way for the first: `kIOMessageServiceWasClosed`, by
/// `IOServiceAddInterestNotification` (`kIOGeneralInterest`) on each interface, sent as whoever had it
/// closes it. It is sent for this program's own closing too, and a refused open is closed as well
/// (IOHIDFamily counts it among the device's clients), so every try would bring on the next: such a
/// message has to be told from another program's, which is to be measured on the Mac. For glasses that do
/// not answer yet macOS has no message.
struct Again {
    at: Option<Instant>,
    left: u32,
    /// How many of their interfaces are there, as the app last said.
    interfaces: i32,
}

impl Again {
    /// (As long as the app waits for their display before it says aloud that there is none.)
    const TIMES: u32 = 30;

    const fn new() -> Again {
        Again { at: None, left: Again::TIMES, interfaces: 0 }
    }

    /// They are open, or to be held or let go of from now: nothing that was due is.
    fn anew(&mut self) {
        *self = Again { interfaces: self.interfaces, ..Again::new() };
    }

    /// So many of their interfaces are there now. Whether they are to be looked for at once: one has come.
    /// (One gone opens nothing.)
    fn interfaces(&mut self, now: i32) -> bool {
        let come = now > std::mem::replace(&mut self.interfaces, now);
        if come {
            self.anew();
        }
        come
    }

    /// They did not open, just now. With an interface missing, or none there, it is its coming that is
    /// waited for, and no time.
    fn failed(&mut self, why: &spatiand_hmd::HmdError, now: Instant) {
        use spatiand_hmd::HmdError::{InterfaceMissing, NotFound};
        if matches!(why, InterfaceMissing { .. } | NotFound) {
            self.at = None;
            return;
        }
        self.at = (self.left > 0).then(|| now + LOOK_EVERY);
        self.left = self.left.saturating_sub(1);
    }

    /// How long until they are to be tried again.
    fn due(&self, now: Instant) -> Option<Duration> {
        self.at.map(|at| at.saturating_duration_since(now))
    }

    /// The loop has come round and looks for them: what was due is done, whether they are there or not.
    fn round(&mut self, now: Instant) {
        if self.at.is_some_and(|at| at <= now) {
            self.at = None;
        }
    }
}

static AGAIN: Mutex<Again> = Mutex::new(Again::new());

/// Whether there are glasses to open that the session has not opened yet.
pub fn glasses_waiting(shared: &Shared, holding: bool) -> bool {
    !holding && shared.glasses_wanted.load(Ordering::SeqCst) && glasses_present()
}

/// Glasses plugged in and not yet held: opened, and asked for the Deck's 72 Hz.
pub fn take_glasses(
    shared: &Shared,
    held: &mut Option<Box<dyn spatiand_hmd::Hmd>>,
) -> Option<spatiand_hmd::Result<Box<dyn spatiand_hmd::Hmd>>> {
    AGAIN.lock().unwrap().round(Instant::now());
    if !glasses_waiting(shared, held.is_some()) {
        return None;
    }
    // Not asked again until the next look, whether this works or not: a pair that will not
    // open is not opened sixty times a second.
    *LOOKED.lock().unwrap() = Some((Instant::now(), false));
    if std::env::var("SPATIAND_HMD").as_deref() == Ok("null") {
        return Some(spatiand_hmd::open_any());
    }
    // Whichever headset the device table knows is plugged in, by its driver.
    let opened = spatiand_hmd::open_any();
    match &opened {
        Ok(_) => AGAIN.lock().unwrap().anew(),
        Err(why) => AGAIN.lock().unwrap().failed(why, Instant::now()),
    }
    Some(opened.map(|mut glasses| {
        log::info!("glasses opened: {}", glasses.info().name);
        glasses.prefer_refresh((REFRESH_MHZ / 1000) as u32);
        // Glasses left in a two-eye mode by whatever had them last do nothing when asked for
        // it again, and macOS, which only learns of the wide picture when they change, goes on
        // offering one eye: back to one eye first (`Hmd::start_from_one_eye`).
        glasses.start_from_one_eye();
        // (For the app, which waits for their display: they can be asked something now.)
        ffi::tell(ffi::Asked::GlassesHeld, "");
        glasses
    }))
}

/// How the app wants the glasses to plug themselves in again (`sp_glasses_replug`), until the loop
/// has asked them: 0 not at all, 1 in two eyes, 2 in the mode they are not in.
pub static REPLUG: AtomicI32 = AtomicI32::new(0);

/// **Glasses whose display macOS keeps back are asked to plug themselves in again**, if the app has
/// said so (GlassesScreen.swift has when, and why): the change of mode is an unplugging and a
/// plugging in to macOS ([`spatiand_hmd::replug`]). Says whether they were asked: what the loop knew
/// of their mode is then to be found out anew.
///
/// On the loop's own thread, which may wait here a few seconds for the glasses, as it does when it
/// opens them: there is no display to draw on meanwhile.
pub fn replug_glasses(held: &mut Option<Box<dyn spatiand_hmd::Hmd>>) -> bool {
    use spatiand_hmd::replug::{replug, Replug};
    let how = match REPLUG.swap(0, Ordering::SeqCst) {
        1 => Replug::TwoEyes,
        2 => Replug::Other,
        _ => return false,
    };
    let Some(glasses) = held.as_mut() else {
        log::warn!("the glasses are to plug themselves in again ({how:?}), and are not open: not asked");
        return false;
    };
    match replug(glasses.as_mut(), how) {
        Ok(mode) => log::info!("the glasses were asked to plug themselves in again ({how:?}): display mode -> {mode:?}"),
        Err(e) => log::warn!("the glasses did not take being asked to plug themselves in again ({how:?}): {e}"),
    }
    true
}

/// Say where what the app carries is, for the libraries that look in the environment: the
/// keyboard layouts libxkbcommon reads, and a directory for the compositor's socket. Before
/// anything else, since a compositor with no keymap has no keyboard.
pub fn prepare() {
    // A write to an application that has died is an error, never the room's end (see
    // main.swift's handleSignals): here as well, for every way in.
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_IGN) };
    logging::init();
    catch_requests();
    // Applications' pictures come in private, from Spatiand's own children (spatiand-surfaces):
    // before any is started, so that each is told where.
    if !spatiand_surfaces::listen() {
        log::warn!("applications' pictures cannot be handed over in private: none will show");
    }
    // Where the compositor's socket goes. macOS has no runtime directory; the user's own
    // temporary one is as private.
    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        let dir = std::env::temp_dir().join("spatiand-runtime");
        let _ = std::fs::create_dir_all(&dir);
        std::env::set_var("XDG_RUNTIME_DIR", &dir);
    }
    // Where the launcher's own icons are: a Mac has no icon theme, so the app carries the two
    // it asks a theme for -- this machine's and another computer's.
    if std::env::var_os("XDG_DATA_DIRS").is_none() {
        let exe = std::env::current_exe().ok();
        let dir = exe.as_deref().and_then(|e| e.parent());
        let candidates = [
            dir.map(|d| d.join("../Resources")),
            Some(std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../mac"))),
        ];
        if let Some(found) = candidates.iter().flatten().find(|p| p.join("icons/hicolor").exists()) {
            std::env::set_var("XDG_DATA_DIRS", found);
        }
    }
    if std::env::var_os("XKB_CONFIG_ROOT").is_none() {
        let exe = std::env::current_exe().ok();
        let dir = exe.as_deref().and_then(|e| e.parent());
        let candidates = [
            dir.map(|d| d.join("../Resources/xkb")),
            Some(std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../mac/xkbcommon/out/xkb"))),
        ];
        if let Some(found) = candidates.iter().flatten().find(|p| p.join("rules/evdev").exists()) {
            std::env::set_var("XKB_CONFIG_ROOT", found);
        }
    }
}

/// How many pixels a point of this Mac's screen is, as the app said: a window's picture is
/// that many times its size.
pub static DISPLAY_SCALE: Mutex<f64> = Mutex::new(1.0);
/// Whether macOS has been told this app may use the microphone.
pub static MICROPHONE_ALLOWED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// What the frame loop does for this Mac's own windows, once a frame.
///
/// **A Mac window is as big in the room as it is on the Mac, relative to the others.** The room
/// gives every window the same width -- right on the Deck, where every window is offered the
/// same 1280 pixels and takes them. A Mac's windows are the sizes their applications made them:
/// a calculator at the width of a browser is a wall of blurred buttons. So the first time one
/// is seen, its width in the room is set from its width in points, at the density the room's
/// own default window has (1280 points across 1.1 m).
///
/// **And every window open on the Mac is in the room's list, put away.** The app announces them
/// all; each arrives hidden, and is brought out from the list of windows, or by opening its
/// application in the launcher. Only the ones on show are captured.
pub fn size_new_windows(state: &mut crate::Spatiand, _windows: &mut [crate::scene::WindowQuad]) {
    // Once a frame with the glasses on: what 2D mode leaves to be done then (`desk::in_glasses`).
    desk::in_glasses(state);
    // Whether the pointer is on a client's surface, for the app to ask (`sp_scroll_over_client`).
    let over = state.seat.get_pointer().is_some_and(|p| p.current_focus().is_some());
    ffi::OVER_CLIENT.store(over, std::sync::atomic::Ordering::Relaxed);
    use smithay::reexports::wayland_server::Resource;
    use smithay::wayland::seat::WaylandFocus;
    let scale = *DISPLAY_SCALE.lock().unwrap();
    let prefix = format!("remote.{}.", local::HOST);
    let mut on_show = std::collections::HashSet::new();
    let all: Vec<smithay::desktop::Window> = state.space.elements().cloned().collect();
    // Whether the keys are a window of this Mac's own: there Command is Command (`ffi::keys_on_mac`).
    let keys_on_mac = all.iter().any(|w| {
        state.layout.is_focused(w) && !state.layout.is_hidden(w) && state.app_id_of(w).is_some_and(|a| a.starts_with(&prefix))
    });
    ffi::keys_on_mac(keys_on_mac);
    for window in all {
        if !state.app_id_of(&window).is_some_and(|a| a.starts_with(&prefix)) {
            continue;
        }
        let Some(surface) = window.wl_surface() else { continue };
        let Some((mac_id, wanted)) = local::wanted(surface.id().protocol_id()) else { continue };
        if wanted.hide || wanted.put_away {
            state.hide_window(&window);
        }
        if wanted.restore {
            state.show_window(&window);
        }
        if wanted.show {
            // In front of the buddy, as a window chosen from the list is: turned there first,
            // then shown, which brings it in front of what it finds there.
            // **A dialog before the window it belongs to**, which is where a person at the Mac
            // finds it, wherever they happen to look as it opens.
            let parent = wanted.before.and_then(|surface| {
                let of = |w: &&smithay::desktop::Window| {
                    !state.layout.is_hidden(w)
                        && !state.layout.is_pinned(w)
                        && state.app_id_of(w).is_some_and(|a| a.starts_with(&prefix))
                        && w.wl_surface().is_some_and(|s| s.id().protocol_id() == surface)
                };
                state.layout.get(state.space.elements().find(of)?)
            });
            if let Some(mut placement) = state.layout.get(&window).filter(|_| !state.layout.is_pinned(&window)) {
                (placement.yaw, placement.pitch) =
                    parent.map_or((state.spawn_yaw, crate::window::clamp_pitch(state.layout.view_pitch)), |p| (p.yaw, p.pitch));
                state.layout.set(&window, placement);
            }
            state.show_window(&window);
            state.focus_window(&window);
        }
        if !state.layout.is_hidden(&window) {
            on_show.insert(mac_id);
        }
        // Its surface is in the display's pixels; the room sizes it by its points.
        state.layout.set_pixels_per_point(&window, scale);
    }
    local::on_show(on_show);
}

/// Descriptions asked of the Mac's applications, by number, waiting for `sp_described`.
static DESCRIBING: Mutex<Vec<(u32, std::sync::mpsc::Sender<String>)>> = Mutex::new(Vec::new());

// --- drags that end in a window of this Mac's ---
//
// A Mac application takes a drop only from the Mac's own drag, which goes where the Mac's own
// cursor is on the Mac's own screen -- a place that has nothing to do with where its windows hang
// in the room. So the room says which of this Mac's windows the pointer is over while something
// is dragged, and the app's side takes the Mac's drag there (`RoomWindows.dragOver`,
// `MacDragOut`): one begun in another of this Mac's windows, or the files of a drag begun in an
// application of the room's, which it starts as a drag of the Mac's.

/// A drag of the Mac's own, begun in one of its windows, as the app's side says of it.
struct Native {
    pressed: u32,
    /// The files it carries: `file:` addresses, one a line. Empty: nothing to offer the room.
    files: String,
    /// It is over an application of the room's, and offered to it as a drag of the room's.
    in_room: bool,
}

struct Dragged {
    /// A drag begun in one of this Mac's windows has been off it.
    elsewhere: bool,
    /// The window the files of a room's drag were last said to be over.
    files_over: Option<u32>,
    native: Option<Native>,
}

static DRAGGED: Mutex<Dragged> = Mutex::new(Dragged { elsewhere: false, files_over: None, native: None });

/// Which of this Mac's windows a surface is.
fn window_of(state: &crate::Spatiand, surface: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface) -> Option<u32> {
    use smithay::reexports::wayland_server::Resource;
    use smithay::wayland::seat::WaylandFocus;
    let prefix = format!("remote.{}.", local::HOST);
    let window = state.space.elements().find(|w| w.wl_surface().is_some_and(|s| *s == *surface))?;
    state.app_id_of(window).is_some_and(|a| a.starts_with(&prefix)).then(|| local::id_of(surface.id().protocol_id())).flatten()
}

/// The app's side says what a drag begun in `pressed` carries, or (0) that there is none.
fn mac_drag(pressed: u32, files: String) {
    let mut dragged = DRAGGED.lock().unwrap();
    if pressed == 0 {
        dragged.native = None;
    } else if !dragged.native.as_ref().is_some_and(|n| n.pressed == pressed && n.in_room) {
        dragged.native = Some(Native { pressed, files, in_room: false });
    }
}

/// The pointer has moved, and is on `onto` at `at`: called with every movement.
pub fn dragged_over(
    state: &mut crate::Spatiand,
    pointer: &smithay::input::pointer::PointerHandle<crate::Spatiand>,
    onto: Option<&smithay::reexports::wayland_server::protocol::wl_surface::WlSurface>,
    at: (f64, f64),
    held: bool,
    time_ms: u32,
) {
    use smithay::utils::SERIAL_COUNTER;
    let mut dragged = DRAGGED.lock().unwrap();
    if !state.dragging && !held && !dragged.elsewhere && dragged.files_over.is_none() {
        return;
    }
    let on = onto.and_then(|s| window_of(state, s));
    // **A drag of the Mac's own that the room's applications are being offered** (below). Back
    // over a window of the Mac's it is the Mac's again: the room's drag ends there, untaken,
    // and the Mac's own -- which has waited -- goes on in that window.
    if let Some(native) = dragged.native.as_mut().filter(|n| n.in_room) {
        if let Some(window) = on {
            native.in_room = false;
            let pressed = native.pressed;
            dragged.elsewhere = true;
            drop(dragged);
            log::info!("the Mac's drag is over a window of the Mac's again: no longer offered in the room");
            state.dragging = false;
            pointer.unset_grab(state, SERIAL_COUNTER.next_serial(), time_ms);
            ffi::tell_window(ffi::Asked::WindowDragOver, window, at.0, at.1, pressed as f64);
        }
        return;
    }
    // An application of the room's is dragging: its files, over a window of this Mac's.
    if state.dragging {
        match (on, crate::install::dragged_files()) {
            (Some(id), Some(files)) => {
                let first = dragged.files_over != Some(id);
                dragged.files_over = Some(id);
                ffi::call_text(ffi::Asked::FilesOver, id, at.0, at.1, 0.0, if first { &files } else { "" });
            }
            _ => {
                if dragged.files_over.take().is_some() {
                    ffi::tell_window(ffi::Asked::FilesLeave, 0, 0.0, 0.0, 0.0);
                }
            }
        }
        return;
    }
    if !held {
        dragged.elsewhere = false;
        return;
    }
    // The button is held where it went down, on a window of this Mac's (which the app's side
    // has said, once a drag has left it: the pointer is no longer held to it after the drag
    // has been the room's for a while).
    let pressed = dragged.native.as_ref().map(|n| n.pressed).or_else(|| pointer.current_focus().and_then(|s| window_of(state, &s)));
    let Some(pressed) = pressed else { return };
    // **Over an application of the room's, carrying files: offered to it as a drag of the
    // room's**, which is the only kind it takes -- these files, by their addresses. The Mac's
    // own waits where it is until this one is let go of (then it is called off) or is back over
    // a window of the Mac's.
    if on.is_none() && onto.is_some() && dragged.native.as_ref().is_some_and(|n| !n.files.is_empty()) {
        if let Some(native) = dragged.native.as_mut() {
            native.in_room = true;
        }
        dragged.elsewhere = true;
        drop(dragged);
        log::info!("a drag of the Mac's, with files, is over an application of the room's: offered to it");
        // Said first: the window pressed is told the pointer has left it and its button is up,
        // which is not the buddy letting go.
        ffi::tell_window(ffi::Asked::MacDragInRoom, pressed, 0.0, 0.0, 0.0);
        let start = pointer.grab_start_data().unwrap_or(smithay::input::pointer::GrabStartData {
            focus: None,
            button: 0x110,
            location: (at.0, at.1).into(),
        });
        state.dragging = true;
        state.drag_icon = None;
        let display = state.display_handle.clone();
        let seat = state.seat.clone();
        smithay::wayland::selection::data_device::start_dnd(
            &display,
            &seat,
            state,
            SERIAL_COUNTER.next_serial(),
            Some(start),
            None,
            smithay::wayland::selection::data_device::SourceMetadata {
                mime_types: vec!["text/uri-list".into(), "text/plain;charset=utf-8".into()],
                dnd_action: smithay::reexports::wayland_server::protocol::wl_data_device_manager::DndAction::Copy
                    | smithay::reexports::wayland_server::protocol::wl_data_device_manager::DndAction::Move,
            },
        );
        return;
    }
    // Said while the pointer is on another of the Mac's windows, or on none (window 0) -- and
    // once more when it is back.
    if on != Some(pressed) || dragged.elsewhere {
        dragged.elsewhere = on != Some(pressed);
        ffi::tell_window(ffi::Asked::WindowDragOver, on.unwrap_or(0), at.0, at.1, pressed as f64);
    }
}

/// An application of the room's asks for what the Mac's drag carries.
pub fn native_drag_send(mime_type: &str, fd: std::os::fd::OwnedFd) {
    let files = DRAGGED.lock().unwrap().native.as_ref().map(|n| n.files.clone()).unwrap_or_default();
    let text = if mime_type == "text/uri-list" {
        files.lines().map(|l| format!("{l}\r\n")).collect::<String>()
    } else {
        files
    };
    std::thread::spawn(move || {
        use std::io::Write;
        let _ = std::fs::File::from(fd).write_all(text.as_bytes());
    });
}

/// The Mac's drag that was offered in the room has been let go of there (taken, or not).
pub fn native_drag_ended(state: &mut crate::Spatiand, how: &str) {
    let ended = {
        let mut dragged = DRAGGED.lock().unwrap();
        // (Not one that went back to the Mac's windows: ending the room's drag there says
        // "not taken" too.)
        if !dragged.native.as_ref().is_some_and(|n| n.in_room) {
            return;
        }
        dragged.elsewhere = false;
        dragged.native.take()
    };
    if let Some(native) = ended {
        log::info!("the Mac's drag offered in the room ended: {how}");
        state.dragging = false;
        ffi::tell_window(ffi::Asked::MacDragEnd, native.pressed, 0.0, 0.0, 0.0);
    }
}

/// What an application of the room's was dragging has been let go of, or its drag called off.
pub fn drag_let_go() {
    let over = DRAGGED.lock().unwrap().files_over.take();
    if let Some(id) = over {
        ffi::tell_window(ffi::Asked::FilesDrop, id, 0.0, 0.0, 0.0);
    }
}

/// What one of this Mac's windows in the room shows (`app_id` is its room id): its application,
/// asked about that window through Accessibility by the app's side, answers on the receiver. `None` for a window
/// that is not one of this Mac's.
pub fn describe_window(window: Option<&smithay::desktop::Window>, app_id: &str) -> Option<std::sync::mpsc::Receiver<String>> {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    let bundle = app_id.strip_prefix(&format!("remote.{}.", local::HOST))?;
    let (tx, rx) = std::sync::mpsc::channel();
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    {
        let mut waiting = DESCRIBING.lock().unwrap();
        // Answers that never came: the room stopped waiting for them long ago.
        while waiting.len() > 16 {
            waiting.remove(0);
        }
        waiting.push((n, tx));
    }
    ffi::call_text(ffi::Asked::Describe, n, window.and_then(app_menu_window).unwrap_or(0) as f64, 0.0, 0.0, bundle);
    Some(rx)
}

fn described(n: u32, json: String) {
    // The room counts this Mac's windows as another machine's (`remote.`) and reads none of
    // their folders: the names of the repository a document is in are said here, on the app's
    // side's describing queue, not the room's thread.
    let json = crate::dictate::with_repository_names(json);
    let mut waiting = DESCRIBING.lock().unwrap();
    if let Some(at) = waiting.iter().position(|(m, _)| *m == n) {
        let (_, tx) = waiting.remove(at);
        let _ = tx.send(json);
    }
}

/// SpatiKey's typing into this Mac's applications, by number, waiting for `sp_typed`.
static TYPING: Mutex<Vec<(u32, std::sync::mpsc::Sender<Result<(), String>>)>> = Mutex::new(Vec::new());

/// Is the room window with this app id one of this Mac's own (an application captured from it)?
pub fn is_mac_window(app_id: &str) -> bool {
    app_id.starts_with(&format!("remote.{}.", local::HOST))
}

/// Force the application behind one of this Mac's windows (`app_id` its room id) to quit.
pub fn force_quit(app_id: &str) {
    if let Some(bundle) = app_id.strip_prefix(&format!("remote.{}.", local::HOST)) {
        ffi::tell(ffi::Asked::ForceQuit, bundle);
    }
}

/// Type into one of this Mac's windows (`window` the room's window of it) as the characters
/// themselves: macOS is given each piece of text as Unicode, so neither the keyboard layout nor
/// a Shift the room added on its own can change what arrives. The app's side is told which of
/// the Mac's windows is meant, by the number it announced it with, and types only while that
/// window has the Mac's keys: an application's other window never gets them. The answer comes on
/// `answer` when the app's side has done it.
pub fn type_steps(
    window: &smithay::desktop::Window,
    steps: &[spatikey_core::hooks::Step],
    answer: std::sync::mpsc::Sender<Result<(), String>>,
) {
    use smithay::reexports::wayland_server::Resource;
    use smithay::wayland::seat::WaylandFocus;
    use spatikey_core::hooks::Step;
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    let Some(id) = window.wl_surface().and_then(|s| local::id_of(s.id().protocol_id())) else {
        let _ = answer.send(Err("not one of this Mac's windows".into()));
        return;
    };
    let steps: Vec<serde_json::Value> = steps
        .iter()
        .map(|step| match step {
            Step::Text(text) => serde_json::json!({ "text": text.as_str() }),
            Step::Tab => serde_json::json!({ "key": "tab" }),
            Step::Enter => serde_json::json!({ "key": "enter" }),
        })
        .collect();
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    {
        let mut waiting = TYPING.lock().unwrap();
        while waiting.len() > 8 {
            let (_, gone) = waiting.remove(0);
            let _ = gone.send(Err("the Mac did not answer".into()));
        }
        waiting.push((n, answer));
    }
    let text = zeroize::Zeroizing::new(serde_json::json!({ "window": id, "steps": steps }).to_string());
    ffi::call_text(ffi::Asked::TypeText, n, 0.0, 0.0, 0.0, &text);
}

fn typed(n: u32, result: Result<(), String>) {
    let mut waiting = TYPING.lock().unwrap();
    if let Some(at) = waiting.iter().position(|(m, _)| *m == n) {
        let (_, answer) = waiting.remove(at);
        let _ = answer.send(result);
    }
}

/// The banner the app shows on the room's card: the room's one card logic (`crate::notices`), the
/// Deck's and the Beam Pro's, with the banner the app has found as its one notification.
static NOTICE: Mutex<crate::notices::Card> = Mutex::new(crate::notices::Card::new());
/// What the card knows the Mac's banner by: the app shows one at a time.
const BANNER: &str = "banner";

/// The app found a banner (who it is from, then what it says, put together by the app), or the
/// one it found is over (""). The app takes each away after the card's glance
/// ([`crate::notices::GLANCE`]); the card's own time is a little longer, so that a word lost on
/// the way does not leave one there.
pub fn noticed(text: String) {
    let mut card = NOTICE.lock().unwrap();
    if text.is_empty() {
        card.remove(BANNER);
    } else {
        card.post(BANNER, text, crate::notices::GLANCE + Duration::from_secs(4), Instant::now());
    }
}

/// A notice of one of the room's own applications (`crate::notices::post_own`), on the same card.
pub fn own_notice(key: &str, words: String) {
    NOTICE.lock().unwrap().post(key, words, crate::notices::GLANCE, Instant::now());
}

/// The room's own word (`crate::notices::post_room`), on the same card: shown again when said
/// again, though the words are the same.
pub fn room_notice(key: &str, words: String) {
    let mut card = NOTICE.lock().unwrap();
    card.remove(key);
    card.post(key, words, crate::notices::GLANCE, Instant::now());
}

/// The notification to show under the status bar: who it is from, then what it says.
pub fn notice() -> String {
    NOTICE.lock().map(|mut card| card.text(Instant::now())).unwrap_or_default()
}

/// What the card knows the app's own reminder by (NotificationReminder.swift: macOS mutes
/// banners while the display is shared). Pressed, the app is told this key, not "".
const REMINDER: &str = "reminder";

/// The app's reminder about macOS's switch, on the card for 30 s: in the room, where the
/// buddy is, instead of an alert on the Mac's screen.
pub fn remind(text: String) {
    NOTICE.lock().unwrap().post(REMINDER, text, Duration::from_secs(30), Instant::now());
}

/// The card was pressed: it goes, and the app presses the banner it came from (told "") or
/// opens what its reminder is about (told "reminder").
pub fn notice_pressed() {
    let key = NOTICE.lock().unwrap().press(Instant::now());
    // One of the room's own applications' notices (`own_notice`), or the room's own word
    // (`room_notice`), has no banner behind it to press: pressed, it only goes.
    if key.as_deref().is_some_and(crate::notices::only_goes) {
        return;
    }
    let reminder = key.as_deref() == Some(REMINDER);
    ffi::tell(ffi::Asked::NoticePressed, if reminder { REMINDER } else { "" });
}

// --- a Mac window's shape while it is dragged by an edge ---

struct Resizing {
    surface: smithay::reexports::wayland_server::backend::ObjectId,
    /// What the drag is asking for, in pixels.
    wanted: (u32, u32),
    /// The picture's size when the drag began: a new one means the real window has followed.
    from: Option<(u32, u32)>,
    at: Instant,
}

thread_local! {
    static RESIZING: std::cell::RefCell<Option<Resizing>> = const { std::cell::RefCell::new(None) };
}

/// A window is being dragged to this size.
pub fn resizing(window: &smithay::desktop::Window, wanted: (u32, u32)) {
    use smithay::reexports::wayland_server::Resource;
    use smithay::wayland::seat::WaylandFocus;
    let Some(surface) = window.wl_surface().map(|s| s.id()) else { return };
    RESIZING.with(|r| {
        let mut r = r.borrow_mut();
        let from = r.as_ref().filter(|was| was.surface == surface).and_then(|was| was.from);
        *r = Some(Resizing { surface, wanted, from, at: Instant::now() });
    });
}

/// The shape to draw a window in: the one it is being dragged to, from the first frame of the
/// drag until its picture comes at a new size (or a moment has passed with neither).
pub fn shape_while_resizing(
    surface: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
    picture: (u32, u32),
) -> (u32, u32) {
    use smithay::reexports::wayland_server::Resource;
    RESIZING.with(|r| {
        let mut r = r.borrow_mut();
        let Some(now) = r.as_mut().filter(|now| now.surface == surface.id()) else { return picture };
        let from = *now.from.get_or_insert(picture);
        if from != picture || now.at.elapsed() > std::time::Duration::from_millis(1500) {
            *r = None;
            return picture;
        }
        (now.wanted.0.max(1), now.wanted.1.max(1))
    })
}

// --- an application's own menus, as a list in the room ---
//
// This Mac's own windows' half of `remote::menu`, which the room asks; a Mac window streamed
// from a host has the other half. What the app says comes back through `sp_menu_*`.

/// Whether a window is one of this Mac's own, whose menus are on the Mac's menu bar.
pub fn has_app_menu(state: &crate::Spatiand, window: &smithay::desktop::Window) -> bool {
    state.app_id_of(window).is_some_and(|a| a.starts_with(&format!("remote.{}.", local::HOST)))
}

/// The app's number for one of this Mac's own windows in the room.
pub fn app_menu_window(window: &smithay::desktop::Window) -> Option<u32> {
    use smithay::reexports::wayland_server::Resource;
    use smithay::wayland::seat::WaylandFocus;
    window.wl_surface().and_then(|s| local::id_of(s.id().protocol_id()))
}

/// The menu button on that window's bar was pressed: ask for its application's menus.
pub fn app_menu_wanted(id: u32) {
    ffi::tell_window(ffi::Asked::MenuOpen, id, 0.0, 0.0, 0.0);
}

pub fn app_menu_chosen(index: usize) {
    ffi::tell_number(ffi::Asked::MenuChoose, index as f64);
}

pub fn app_menu_back() {
    ffi::tell(ffi::Asked::MenuBack, "");
}

// --- the sound devices' list in the settings ---

/// One of this Mac's sound devices: its number, its name, whether it is a microphone, and
/// whether it is the one in use.
pub type AudioDevice = (u32, String, bool, bool);

/// What the app last said there is, and whether the settings have been told since.
pub static AUDIO_DEVICES: Mutex<(Vec<AudioDevice>, bool)> = Mutex::new((Vec::new(), false));

/// The settings' list has been opened: ask the app what there is.
pub fn audio_devices_wanted() {
    ffi::tell(ffi::Asked::AudioList, "");
}

/// The device on this row of the list is to be used.
pub fn audio_device_chosen(index: usize) {
    let chosen = AUDIO_DEVICES.lock().unwrap().0.get(index).map(|d| (d.0, d.2));
    if let Some((id, input)) = chosen {
        ffi::tell_window(ffi::Asked::AudioChoose, id, if input { 1.0 } else { 0.0 }, 0.0, 0.0);
    }
}

/// The list as the settings show it, if it has changed since this was last asked.
pub fn audio_devices_changed() -> Option<Vec<(String, bool, bool)>> {
    let mut devices = AUDIO_DEVICES.lock().unwrap();
    if !std::mem::take(&mut devices.1) {
        return None;
    }
    Some(devices.0.iter().map(|(_, name, input, current)| (name.clone(), *input, *current)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seized() -> spatiand_hmd::HmdError {
        spatiand_hmd::HmdError::Io { path: "interface 3".into(), source: std::io::Error::other("seized") }
    }

    #[test]
    fn an_interface_missing_is_waited_for_by_its_coming_and_not_by_time() {
        let start = Instant::now();
        let mut again = Again::new();
        // The first of three has come, and they are opened too early.
        assert!(again.interfaces(1));
        again.failed(&spatiand_hmd::HmdError::InterfaceMissing { device: "glasses".into(), interface: 4 }, start);
        assert_eq!(again.due(start), None);
        // Each one more is looked at; the same count again, and one gone, are not.
        assert!(again.interfaces(2));
        assert!(again.interfaces(3));
        assert!(!again.interfaces(3));
        assert!(!again.interfaces(2));
        assert!(again.interfaces(3));
        // Held or let go of, what is there is still there.
        again.anew();
        assert!(!again.interfaces(3));
        // Gone while they were being opened: nothing to wait for but their coming.
        again.failed(&spatiand_hmd::HmdError::NotFound, start);
        assert_eq!(again.due(start), None);
        assert!(!again.interfaces(0));
        assert!(again.interfaces(1));
    }

    #[test]
    fn an_interface_that_comes_is_looked_at_now_and_the_tries_begin_anew() {
        let start = Instant::now();
        let mut again = Again::new();
        again.failed(&seized(), start);
        assert!(again.due(start).is_some());
        assert!(again.interfaces(1));
        assert_eq!(again.due(start), None);
        assert_eq!(again.left, Again::TIMES);
    }

    #[test]
    fn glasses_that_are_there_and_would_not_open_are_tried_again_and_not_for_ever() {
        let start = Instant::now();
        let mut again = Again::new();
        assert_eq!(again.due(start), None);
        again.failed(&seized(), start);
        assert_eq!(again.due(start), Some(LOOK_EVERY));
        // Come round for something else before that, they are tried when it is time.
        again.round(start + LOOK_EVERY / 2);
        assert_eq!(again.due(start + LOOK_EVERY / 2), Some(LOOK_EVERY / 2));
        // Come round for them, nothing is due any more: not there, the loop sleeps.
        again.round(start + LOOK_EVERY);
        assert_eq!(again.due(start + LOOK_EVERY), None);
        let mut tries = 0;
        let mut now = start;
        let mut again = Again::new();
        again.failed(&seized(), now);
        while let Some(wait) = again.due(now) {
            now += wait;
            again.round(now);
            again.failed(&seized(), now);
            tries += 1;
        }
        assert_eq!(tries, Again::TIMES);
    }
}
