//! The C calls the app makes, and the one call made back to it. `spatiand_mac.h` is this file's
//! other half; keep the two in step.
//!
//! The app is Swift and owns everything that is AppKit's: the window on the glasses' screen,
//! the Mac's pointer and keyboard, screen capture, the menu. The compositor runs on a thread of
//! its own, started by [`sp_begin`], and the two meet only here.

use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::atomic::Ordering;
use std::sync::{Mutex, PoisonError};

use spatiand_input::Control;

use super::controller::{self, Typed};
use super::{local, pads, shared, NativeWindow};
use crate::heard::Sounds;

/// What the compositor asks of the app, or tells it. The numbers are the header's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum Asked {
    /// Leave the room: give the Mac its pointer and keyboard back.
    ReturnToDesktop = 1,
    /// Open a pane of System Settings and bring it into the room. `text` is `wifi` or `bluetooth`.
    SystemSettings = 2,
    /// Open an application and bring its windows into the room. `text` is what it was listed with.
    Launch = 3,
    /// A tick under the finger: `a` is 0 click, 1 tick, 2 alert.
    Haptic = 4,
    /// A screenshot or a video was saved at `text`.
    Saved = 5,
    /// The notification on show was pressed.
    NoticePressed = 6,
    /// The pointer is at (`a`, `b`) in window `id`'s own pixels.
    WindowMotion = 10,
    /// The pointer left window `id`.
    WindowLeave = 11,
    /// Button `a` (evdev: 0x110 left, 0x111 right, 0x112 middle) went down (`b` = 1) or up.
    WindowButton = 12,
    /// Scrolled by (`a` across, `b` down), in wheel-notch units of 15.
    WindowScroll = 13,
    /// Key `a` (a Mac virtual key code, −1 if it has none; `c` is the evdev code) went down
    /// (`b` = 1) or up.
    WindowKey = 14,
    /// The keyboard is window `id`'s now, or nobody's of this Mac's (`id` 0).
    WindowFocus = 15,
    /// Window `id` should be `a` by `b` pixels.
    WindowResize = 16,
    /// Window `id` should close.
    WindowClose = 17,
    /// Window `id` is on show in the room now: its picture is wanted.
    WindowShown = 18,
    /// Window `id` has been put away, and is only in the list: no picture is needed.
    WindowHidden = 19,
    /// No longer said: the room records itself now (`record`), as on the Deck and the Beam
    /// Pro. The numbers are kept so the rest keep theirs.
    RecordStart = 20,
    RecordStop = 21,
    /// Say what sound devices there are, with `sp_audio_devices_begin` and the rest.
    AudioList = 22,
    /// Use sound device `id`: as the microphone if `a` is 1, else for sound to come out of.
    AudioChoose = 23,
    /// Say what is in the menus of the application window `id` belongs to, from the top,
    /// with `sp_menu_begin` and the rest.
    MenuOpen = 24,
    /// Row `a` of the menu last said was chosen: say the level it opens, or do it and say
    /// the menu is done with (`sp_menu_close`).
    MenuChoose = 25,
    /// Up a level: say that one, or that the menu is done with if this was the top.
    MenuBack = 26,
    /// 2D mode (`desk`): window `id` of the session's is to be shown on the Mac, `a` by `b`
    /// pixels; `text` is its title, a new line, and its application's id. Said again of a window
    /// that is shown: it is to be brought to the front.
    DeskOpen = 30,
    /// Window `id`'s newest picture is the global `IOSurface` numbered `a`.
    DeskPicture = 31,
    /// Window `id`'s title is `text` now.
    DeskTitle = 32,
    /// Window `id` is `a` by `b` pixels now.
    DeskSize = 33,
    /// Window `id` has closed, or the glasses have it now.
    DeskClose = 34,
    /// The session's clipboard to the Mac's pasteboard (`pasteboard`): `text` is the 2D link's
    /// JSON for a host's clipboard message, `{"host": {"Clipboard": {...}}}`.
    Clipboard = 35,
    /// Say what the application with bundle id `text` shows in its focused window, through
    /// Accessibility, answering with `sp_described(id, json)`.
    Describe = 36,
    /// SpatiKey: type into a window of this Mac, as the characters themselves. `text` is
    /// `{"window": its number, "steps": [{"text": ...} | {"key": "tab" | "enter"}]}`; answered
    /// with `sp_typed(id, error)`, a null error for done.
    TypeText = 37,
    /// Force an application of this Mac to quit. `text` is its bundle id.
    ForceQuit = 38,
    /// Say what Bluetooth devices this Mac has paired with, with `sp_bluetooth_begin` and the
    /// rest (`bluetooth`).
    BluetoothList = 39,
    /// Do this to a Bluetooth device, answering with `sp_bluetooth_done`: `text` is
    /// `connect AA:BB:..`, `disconnect AA:BB:..`, `forget AA:BB:..`, `power on` or `power off`.
    BluetoothDo = 40,
    /// Something of this Mac's is being dragged -- the button went down in window `c` and is
    /// still held -- and the pointer is now at (`a`, `b`) in window `id`, another of this Mac's
    /// (or `c` again after another), or on none of them (`id` 0): the drag is to go on there,
    /// or wait where it is (`dragged_over`).
    WindowDragOver = 41,
    /// Files dragged out of an application of the room's (SpatiShelf) are over window `id` at
    /// (`a`, `b`). `text`, the first time for a window, is what is dragged: `file:` addresses,
    /// one a line. The Mac is to drag them there as its own.
    FilesOver = 42,
    /// The files are over no window of this Mac's any more, and were not let go of.
    FilesLeave = 43,
    /// The files were let go of over window `id`, where they last were said to be.
    FilesDrop = 44,
    /// The drag begun in window `id` of this Mac's, which carries files, is over an
    /// application of the room's and offered to it as a drag of the room's (`dragged_over`):
    /// the Mac's own waits, and the button's release the window is told of is not the buddy's.
    MacDragInRoom = 45,
    /// That drag has ended in the room -- let go of there, taken or not: the Mac's own is to be
    /// called off, let go of over nothing.
    MacDragEnd = 46,
    /// 2D mode: window `id` is the inside of a place in window `a` (`crate::embed`), at the
    /// rectangle `text` says ("x,y,width,height", in window `a`'s pixels from its top left): shown
    /// there, in that Mac window, rather than as a Mac window of its own. Said again when the
    /// rectangle changes; `DeskPicture` and `DeskClose` are as for any window.
    DeskEmbed = 47,
    /// A window of the room's is to be shown on a screen of this Mac's that is not the glasses
    /// ("Show this window on the screen"): make a window on it and hand its layer over with
    /// `sp_screen`.
    ScreenShow = 48,
    /// It is no longer to be shown: `sp_screen_gone`, and the window closed.
    ScreenHide = 49,
    /// The glasses are open: their own controller can be asked something (`sp_glasses_replug`).
    GlassesHeld = 50,
}

pub type Callback =
    extern "C" fn(user: *mut c_void, what: i32, id: u32, a: f64, b: f64, c: f64, text: *const c_char);

static CALLBACK: Mutex<Option<(Callback, usize)>> = Mutex::new(None);

fn call(what: Asked, id: u32, a: f64, b: f64, c: f64, text: &str) {
    let Some((callback, user)) = *CALLBACK.lock().unwrap() else { return };
    let text = CString::new(text.replace('\0', "")).unwrap_or_default();
    callback(user as *mut c_void, what as i32, id, a, b, c, text.as_ptr());
}

pub fn call_text(what: Asked, id: u32, a: f64, b: f64, c: f64, text: &str) {
    call(what, id, a, b, c, text);
}

pub fn tell(what: Asked, text: &str) {
    call(what, 0, 0.0, 0.0, 0.0, text);
}

/// The same, under a number the answer comes back with.
pub fn tell_numbered(what: Asked, id: u32, text: &str) {
    call(what, id, 0.0, 0.0, 0.0, text);
}

pub fn tell_number(what: Asked, a: f64) {
    call(what, 0, a, 0.0, 0.0, "");
}

pub fn tell_window(what: Asked, id: u32, a: f64, b: f64, c: f64) {
    call(what, id, a, b, c, "");
}

unsafe fn text(text: *const c_char) -> String {
    if text.is_null() {
        return String::new();
    }
    CStr::from_ptr(text).to_string_lossy().into_owned()
}

/// Start the session, once. Returns at once; the session runs on its own thread. `callback` is
/// called from the compositor's threads with whatever it asks of the app.
#[no_mangle]
pub extern "C" fn sp_begin(callback: Option<Callback>, user: *mut c_void) {
    super::prepare();
    *CALLBACK.lock().unwrap() = callback.map(|c| (c, user as usize));
    let shared = shared().clone();
    if shared.running.swap(true, Ordering::SeqCst) {
        return;
    }
    ALIVE.store(true, Ordering::SeqCst);
    // The Mac's volume, told to the room from here on (`crate::volume_shown`).
    super::volume::start();
    // ANGLE loaded here, on the main thread, not by the session's thread while AppKit makes
    // the glasses' window (see egl::load_early).
    super::egl::load_early();
    let started = std::thread::Builder::new().name("spatiand".into()).spawn(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            use smithay::reexports::calloop::EventLoop;
            use smithay::reexports::wayland_server::Display;
            let mut event_loop: EventLoop<crate::Runtime> = match EventLoop::try_new() {
                Ok(l) => l,
                Err(e) => return log::error!("no event loop: {e}"),
            };
            let mut display: Display<crate::Spatiand> = match Display::new() {
                Ok(d) => d,
                Err(e) => return log::error!("no wayland display: {e}"),
            };
            let mut display_handle = display.handle();
            let state = crate::Spatiand::new(&mut display, &event_loop.handle());
            if let Err(e) = local::attach(&mut display_handle) {
                log::error!("{e}");
            }
            let mut runtime = crate::Runtime { state, display_handle };
            log::info!("session started");
            if let Err(e) = super::backend::run(&mut event_loop, &mut display, &mut runtime, &shared) {
                log::error!("the session stopped: {e}");
            }
        }));
        if result.is_err() {
            log::error!("the session died; see the panic above");
        }
        // **Ended by itself, not by `sp_end`**: the app holds the Mac's mouse and keyboard for a room
        // that reads them no more, before a picture that stands still. It gives them back, and its
        // menu says what to do -- where the Deck's room ends with its process and starts again.
        if shared.running.load(Ordering::SeqCst) {
            if let Ok(mut status) = shared.status.lock() {
                *status = "The room has stopped: choose Restart Spatiand".into();
            }
            tell(Asked::ReturnToDesktop, "");
        }
        shared.running.store(false, Ordering::SeqCst);
        ALIVE.store(false, Ordering::SeqCst);
    });
    if let Err(e) = started {
        log::error!("could not start the session: {e}");
        super::shared().running.store(false, Ordering::SeqCst);
        ALIVE.store(false, Ordering::SeqCst);
    }
}

/// Stop the session: the glasses go back to 2D on the way.
#[no_mangle]
pub extern "C" fn sp_end() {
    shared().running.store(false, Ordering::SeqCst);
    crate::wake::room();
}

/// Whether the session's thread is still there: from its start until it has left its loop and
/// put the glasses back to one picture. Not the flag `sp_end` clears -- the Mac app waited on
/// that one after clearing it, so never waited, and quit with the glasses left in two eyes.
static ALIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[no_mangle]
pub extern "C" fn sp_running() -> bool {
    ALIVE.load(Ordering::SeqCst)
}

/// Wait, up to `seconds`, for a recording stopped with the session to have its file finished,
/// before the app quits; whether it was.
#[no_mangle]
pub extern "C" fn sp_recordings_finished(seconds: f64) -> bool {
    super::record::wait_finished(std::time::Duration::from_secs_f64(seconds.clamp(0.0, 10.0)))
}

/// The layer on the glasses' screen to draw into, its size in pixels, and which display it is on
/// (a `CGDirectDisplayID`; 0 for the Mac's own), whose refresh is the frame clock. A null layer
/// draws into nothing, at that size: the tests'.
///
/// # Safety
/// `layer` must be a live `CALayer` or null.
#[no_mangle]
pub unsafe extern "C" fn sp_glasses(layer: *mut c_void, width: i32, height: i32, display: u32) {
    if !layer.is_null() {
        super::egl::follow_display(display);
    }
    // Their display is there: they are not to go again for an asking that was still to be done.
    super::REPLUG.store(0, Ordering::SeqCst);
    shared().glasses.set(Some(NativeWindow::new(layer, (width, height))));
}

/// The glasses' screen has gone. Returns once nothing is drawing into its layer.
#[no_mangle]
pub extern "C" fn sp_glasses_gone() {
    let slot = &shared().glasses;
    let generation = slot.set(None);
    slot.wait_released(generation);
}

/// Whether this Mac has a screen beside the glasses that a window of the room's could be shown
/// on (a monitor; not the glasses, not the virtual screen): the room's settings offer it then.
#[no_mangle]
pub extern "C" fn sp_screen_available(there: bool) {
    super::SCREEN_THERE.store(there, Ordering::SeqCst);
}

/// The layer on that screen to draw the shown window into, and its size in pixels: asked for
/// with `ScreenShow`.
///
/// # Safety
/// `layer` must be a live `CALayer`.
#[no_mangle]
pub unsafe extern "C" fn sp_screen(layer: *mut c_void, width: i32, height: i32) {
    if !layer.is_null() {
        shared().phone.set(Some(NativeWindow::new(layer, (width, height))));
    }
}

/// That layer is going. Returns once nothing is drawing into it.
#[no_mangle]
pub extern "C" fn sp_screen_gone() {
    let slot = &shared().phone;
    let generation = slot.set(None);
    slot.wait_released(generation);
}

/// Whether the glasses' sensors are to be held at all. Off, they are let go of and left alone.
#[no_mangle]
pub extern "C" fn sp_hold_glasses(hold: bool) {
    shared().glasses_wanted.store(hold, Ordering::SeqCst);
    super::AGAIN.lock().unwrap().anew();
    // (Nor is what was seen a moment ago true of them now: unplugged and plugged in within a second, they were
    // not there by it, and with no display of theirs nothing looks a second time.)
    *super::LOOKED.lock().unwrap() = None;
    if !hold {
        super::REPLUG.store(0, Ordering::SeqCst);
        shared().usb_gone.store(true, Ordering::SeqCst);
    }
    crate::wake::room();
}

/// How many of the glasses' USB interfaces are there, each time that changes: they come one after another,
/// and glasses that could not be opened for want of one are looked for again as it comes ([`super::Again`]).
#[no_mangle]
pub extern "C" fn sp_glasses_interfaces(count: i32) {
    if super::AGAIN.lock().unwrap().interfaces(count) {
        // (What was seen a moment ago was seen without it.)
        *super::LOOKED.lock().unwrap() = None;
        crate::wake::room();
    }
}

/// The glasses are plugged in and macOS shows no display of theirs: they are to plug themselves in
/// again, by a change of mode of their own -- in two eyes, or (`two_eyes` false) in whichever mode
/// they are not in. Returns at once; what they answered is in the log. Dropped if their display is
/// given (`sp_glasses`) or they are let go of first.
#[no_mangle]
pub extern "C" fn sp_glasses_replug(two_eyes: bool) {
    super::REPLUG.store(if two_eyes { 1 } else { 2 }, Ordering::SeqCst);
    crate::wake::room();
}

/// The Mac's pointer: its travel in points (+y down), the buttons down (1 primary, 2 secondary,
/// 4 middle), and scrolling in wheel notches (+ right, + up).
#[no_mangle]
pub extern "C" fn sp_pointer(dx: f32, dy: f32, buttons: i32, wheel_right: f32, wheel_up: f32) {
    let mut input = controller::input().lock().unwrap();
    input.travel.0 += dx;
    input.travel.1 += dy;
    input.buttons.say(buttons);
    input.wheel.0 += wheel_right;
    input.wheel.1 += wheel_up;
}

/// Whether the room has the Mac's pointer. Without it there is no laser in the room.
#[no_mangle]
pub extern "C" fn sp_pointer_held(held: bool) {
    let mut input = controller::input().lock().unwrap();
    input.held = held;
    if !held {
        input.buttons.forget();
    }
}

/// Where the room's pointer is, across and up, each from -1 to 1 over the view. For tracing.
///
/// # Safety
/// `x` and `y` must be valid to write.
#[no_mangle]
pub unsafe extern "C" fn sp_pointer_where(x: *mut f32, y: *mut f32) {
    let pad = *controller::PAD_NOW.lock().unwrap();
    *x = pad.0;
    *y = pad.1;
}

/// The trackpad's press, as it is now: the fingers on the pad as it began (0 for a mouse's
/// click, which is no press), the stage macOS says (0 none -- the press has ended, 1 clicked, 2
/// the deep click) and its pressure (0..1). `two_finger_deep` is the pressure at which two
/// fingers make a deep click, 0 for never. Returns whether the pad should tap under the fingers
/// now: as a two-finger deep click begins, which macOS does not confirm itself.
///
/// What it means is decided in the core (`spatiand_input::PressReader`), the same for any pad;
/// the room reads it as `ControllerState::pad_press`, and a layout binds it.
#[no_mangle]
pub extern "C" fn sp_pad_press(fingers: i32, stage: i32, pressure: f32, two_finger_deep: f32) -> bool {
    let mut input = controller::input().lock().unwrap();
    let two = (two_finger_deep > 0.0).then_some(two_finger_deep);
    let (press, tap) = input.press_reader.update(
        fingers.clamp(0, 255) as u8,
        stage.clamp(0, 2) as u8,
        if pressure.is_finite() { pressure } else { 0.0 },
        two,
    );
    input.presses_known = true;
    if input.press_now != press {
        input.press_now = press;
        input.presses.push(press);
    }
    tap
}

/// Two fingers spreading (above 1) or closing, since the last call.
#[no_mangle]
pub extern "C" fn sp_pinch(scale: f32) {
    if scale.is_finite() && scale > 0.0 {
        controller::input().lock().unwrap().pinch *= scale;
    }
}

pub static SCROLL_END: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub static OVER_CLIENT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The fingers have lifted from a scroll made with `sp_pointer`'s wheel: the client under the
/// pointer is told the gesture is over (`wl_pointer.axis_stop`, finger source), as the Deck's
/// pad tells it. A toolkit carries the page on from there by itself, and a browser takes a
/// sideways swipe that scrolled nothing for back or forward only once it has ended.
#[no_mangle]
pub extern "C" fn sp_scroll_end() {
    SCROLL_END.store(true, Ordering::SeqCst);
}

/// Whether the room's pointer is on a window of a client's (which carries a scroll on by
/// itself after `sp_scroll_end`), and not on the room's own things, which do not.
#[no_mangle]
pub extern "C" fn sp_scroll_over_client() -> bool {
    OVER_CLIENT.load(Ordering::Relaxed)
}

/// **Command is the applications' Control** (the owner, 2026-11-12: "I use to press cmd and
/// click to open link in new tab", "in mac we used to use cmd-c and v, also x for cut"). The
/// session's applications are Linux's, whose shortcuts are Control's; a Mac's hand goes to
/// Command. So while the keys are a client's -- one of Spatiand's own applications, SpatiMesh,
/// a host's window -- either Command key is told as a Control key (the right one, so the real
/// left Control is its own key still, and Control itself stays Control: a terminal's Ctrl-C).
/// While the keys are a window of this Mac's own, Command is Command: that window is a Mac
/// application's. The keys changing hands with Command held changes what is held with them.
struct Command {
    /// Each Command key (left, right) while it is down: whether it was told as Control.
    held: [Option<bool>; 2],
    /// Whether the keys are a window of this Mac's own.
    on_mac: bool,
}

static COMMAND: std::sync::Mutex<Command> = std::sync::Mutex::new(Command { held: [None, None], on_mac: false });

const SUPER: [u32; 2] = [125, 126];
const RIGHT_CONTROL: u32 = 97;

impl Command {
    fn as_control(&self) -> usize {
        self.held.iter().filter(|h| **h == Some(true)).count()
    }

    /// A key's press or release, as what the session is to be told (nothing, or keys).
    fn key(&mut self, code: u32, pressed: bool) -> Vec<(u32, bool)> {
        let Some(which) = SUPER.iter().position(|c| *c == code) else { return vec![(code, pressed)] };
        if pressed {
            if self.held[which].is_some() {
                return Vec::new();
            }
            let control = !self.on_mac;
            let first = self.as_control() == 0;
            self.held[which] = Some(control);
            match (control, first) {
                (false, _) => vec![(code, true)],
                (true, true) => vec![(RIGHT_CONTROL, true)],
                (true, false) => Vec::new(),
            }
        } else {
            match self.held[which].take() {
                None => Vec::new(),
                Some(false) => vec![(code, false)],
                Some(true) if self.as_control() == 0 => vec![(RIGHT_CONTROL, false)],
                Some(true) => Vec::new(),
            }
        }
    }

    /// The keys are a window of this Mac's own now, or no longer: what is held is told anew.
    fn keys_on_mac(&mut self, on_mac: bool) -> Vec<(u32, bool)> {
        if self.on_mac == on_mac {
            return Vec::new();
        }
        self.on_mac = on_mac;
        let mut out = Vec::new();
        let was_control = self.as_control() > 0;
        for which in 0..2 {
            if let Some(control) = self.held[which] {
                if control == on_mac {
                    self.held[which] = Some(!on_mac);
                    if on_mac {
                        out.push((SUPER[which], true));
                    } else {
                        out.push((SUPER[which], false));
                    }
                }
            }
        }
        let is_control = self.as_control() > 0;
        if was_control && !is_control {
            out.insert(0, (RIGHT_CONTROL, false));
        } else if !was_control && is_control {
            out.push((RIGHT_CONTROL, true));
        }
        out
    }
}

/// Said once a frame by the loop: whether the keys are a window of this Mac's own.
pub fn keys_on_mac(on_mac: bool) {
    let keys = COMMAND.lock().unwrap().keys_on_mac(on_mac);
    if !keys.is_empty() {
        let mut input = controller::input().lock().unwrap();
        input.keys.extend(keys.into_iter().map(|(code, pressed)| Typed::Key { code, pressed }));
    }
}

/// A key of the Mac's keyboard, by its virtual key code.
#[no_mangle]
pub extern "C" fn sp_key(mac_code: u16, pressed: bool) {
    if let Some(code) = super::keycodes::evdev_of(mac_code) {
        let keys = COMMAND.lock().unwrap().key(code, pressed);
        let mut input = controller::input().lock().unwrap();
        input.keys.extend(keys.into_iter().map(|(code, pressed)| Typed::Key { code, pressed }));
    }
}

/// One of the Mac keyboard's media keys (F7 to F9, which are not keys with a virtual key code
/// but the system's own events), as the kernel's number for it: `crate::media_keys` takes it
/// from the room's keys like any keyboard's.
#[no_mangle]
pub extern "C" fn sp_media_key(code: u32, pressed: bool) {
    if crate::media_keys::of(code).is_some() {
        controller::input().lock().unwrap().keys.push(Typed::Key { code, pressed });
    }
}

/// A drag begun in window `pressed` of this Mac's has left that window carrying these files
/// (`file:` addresses, one a line; none: nothing the room can offer) -- or, with `pressed` 0,
/// the button has been let go of and there is no drag (`mod.rs`, drags).
///
/// # Safety
/// `files` is a C string or null.
#[no_mangle]
pub unsafe extern "C" fn sp_mac_drag(pressed: u32, files: *const c_char) {
    super::mac_drag(pressed, text(files));
}

#[cfg(test)]
mod command_tests {
    use super::*;

    fn fresh() -> Command {
        Command { held: [None, None], on_mac: false }
    }

    #[test]
    fn command_is_control_for_a_client_and_control_stays_control() {
        let mut c = fresh();
        assert_eq!(c.key(125, true), vec![(97, true)]);
        assert_eq!(c.key(46, true), vec![(46, true)]);
        assert_eq!(c.key(46, false), vec![(46, false)]);
        assert_eq!(c.key(125, false), vec![(97, false)]);
        assert_eq!(c.key(29, true), vec![(29, true)]);
        assert_eq!(c.key(29, false), vec![(29, false)]);
    }

    #[test]
    fn both_commands_are_one_control_let_go_with_the_last() {
        let mut c = fresh();
        assert_eq!(c.key(125, true), vec![(97, true)]);
        assert_eq!(c.key(126, true), vec![]);
        assert_eq!(c.key(125, false), vec![]);
        assert_eq!(c.key(126, false), vec![(97, false)]);
    }

    #[test]
    fn command_is_command_for_a_window_of_the_macs() {
        let mut c = fresh();
        assert_eq!(c.keys_on_mac(true), vec![]);
        assert_eq!(c.key(125, true), vec![(125, true)]);
        assert_eq!(c.key(125, false), vec![(125, false)]);
    }

    #[test]
    fn the_keys_changing_hands_change_what_is_held() {
        let mut c = fresh();
        assert_eq!(c.key(125, true), vec![(97, true)]);
        assert_eq!(c.keys_on_mac(true), vec![(97, false), (125, true)]);
        assert_eq!(c.keys_on_mac(false), vec![(125, false), (97, true)]);
        assert_eq!(c.key(125, false), vec![(97, false)]);
    }
}

/// One of the Deck's buttons, which the app gives its own shortcuts: 0 STEAM (the settings),
/// 1 `⋯` (the launcher), 2 A, 3 B, 4 X, 5 Y, 6 up, 7 down, 8 left, 9 right, 10 menu, 11 view.
#[no_mangle]
pub extern "C" fn sp_control(control: i32, pressed: bool) {
    let control = match control {
        0 => Control::Steam,
        1 => Control::Quick,
        2 => Control::A,
        3 => Control::B,
        4 => Control::X,
        5 => Control::Y,
        6 => Control::Up,
        7 => Control::Down,
        8 => Control::Left,
        9 => Control::Right,
        10 => Control::Menu,
        11 => Control::View,
        _ => return,
    };
    controller::input().lock().unwrap().controls.push((control, pressed));
}

/// Make where the buddy is looking the new forward, as the settings' Recentre does.
#[no_mangle]
pub extern "C" fn sp_recentre() {
    super::recentre_requested().store(true, Ordering::SeqCst);
}

/// Close the window that has the keyboard, as the cross on its bar does.
#[no_mangle]
pub extern "C" fn sp_close_window() {
    super::close_requested().store(true, Ordering::SeqCst);
}

/// Save a picture of what the glasses show **as it stands**, from the next frame drawn: menus,
/// lists and the pointer in it, and no shutter. The app's test modes are what call this, and
/// what they take pictures of is mostly those. (The settings' screenshot, a mapped button's and
/// `kill -USR1`'s are of the room alone: `crate::shot`.)
#[no_mangle]
pub extern "C" fn sp_screenshot() {
    super::picture_requested().store(true, Ordering::SeqCst);
}

/// `kill -USR1` and `kill -USR2` as the Deck's: a picture, a recording (`super::catch_requests`).
/// From the app's start, so neither signal ends it before the room is up.
#[no_mangle]
pub extern "C" fn sp_catch_requests() {
    super::catch_requests();
}

/// Start recording what the glasses show and hear, or stop, as the settings' Record row does.
#[no_mangle]
pub extern "C" fn sp_record() {
    super::record::toggle_asked().store(true, Ordering::SeqCst);
}

// --- game controllers ---

/// A pad's button: see `pads::Button` for the numbers.
#[no_mangle]
pub extern "C" fn sp_pad_button(pad: i32, button: i32, down: bool) {
    pads::button(pad, button, down);
}

#[no_mangle]
pub extern "C" fn sp_pad_axes(pad: i32, lx: f32, ly: f32, rx: f32, ry: f32, lt: f32, rt: f32) {
    pads::axes(pad, lx, ly, rx, ry, lt, rt);
}

#[no_mangle]
pub extern "C" fn sp_pad_touch(pad: i32, x: f32, y: f32, touched: bool, clicked: bool) {
    pads::touch(pad, x, y, touched, clicked);
}

#[no_mangle]
pub extern "C" fn sp_pad_gyro(pad: i32, x: f32, y: f32, z: f32) {
    pads::gyro(pad, x, y, z);
}

#[no_mangle]
pub extern "C" fn sp_pad_gone(pad: i32) {
    pads::gone(pad);
}

/// The rumble a game asked for since the last call, strong << 16 | weak, or −1 for none.
#[no_mangle]
pub extern "C" fn sp_pad_rumble() -> i64 {
    pads::take_rumble()
}

// --- this Mac's applications and their windows ---

/// Forget the launcher's list, before giving it again with [`sp_app`].
#[no_mangle]
pub extern "C" fn sp_apps_begin() {
    APPS.lock().unwrap().clear();
}

static APPS: Mutex<Vec<spatiand_shell::AppEntry>> = Mutex::new(Vec::new());

/// One application: its name, what to hand back to open it, and a PNG of its icon (or null).
///
/// # Safety
/// The strings must be valid C strings or null.
#[no_mangle]
pub unsafe extern "C" fn sp_app(name: *const c_char, open_with: *const c_char, icon: *const c_char) {
    let icon = text(icon);
    APPS.lock().unwrap().push(spatiand_shell::AppEntry {
        name: text(name),
        exec: text(open_with),
        icon: (!icon.is_empty()).then_some(icon),
        categories: Vec::new(),
        working_dir: None,
    });
}

/// The list is complete.
#[no_mangle]
pub extern "C" fn sp_apps_end() {
    local::set_apps(std::mem::take(&mut *APPS.lock().unwrap()));
}

/// A computer this Mac has paired with, which the room is to connect to as the Deck does to the
/// hosts in its preferences.
///
/// # Safety
/// The strings must be valid C strings or null.
#[no_mangle]
pub unsafe extern "C" fn sp_paired_host(address: *const c_char, fingerprint: *const c_char) {
    super::PAIRED.lock().unwrap().push((text(address), text(fingerprint)));
}

/// Whether the microphone has been allowed: until it has, it is not opened for a host.
#[no_mangle]
pub extern "C" fn sp_microphone_allowed(allowed: bool) {
    super::MICROPHONE_ALLOWED.store(allowed, std::sync::atomic::Ordering::Relaxed);
}

/// Dictation with no glasses on: its thread, the first time it is asked for, and what it has said.
fn desktop_dictation() -> &'static std::sync::mpsc::Sender<crate::dictate::Asked> {
    use std::sync::OnceLock;
    static ASK: OnceLock<std::sync::mpsc::Sender<crate::dictate::Asked>> = OnceLock::new();
    ASK.get_or_init(|| {
        let (ask, asked) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            crate::dictate::on_a_desktop(asked, |said| {
                // What may be only a noise is offered in the room and on the Deck's desktop: the app
                // has no notification for it here (MacDictation.swift), so it is not typed.
                if matches!(said, crate::dictate::Said::Noise(_)) {
                    return;
                }
                DICTATION_SAID.lock().unwrap().push_back(said);
                // The app is woken to take it (`sp_dictation_on_said`), not left to look for it.
                let wake = *DICTATION_WAKE.lock().unwrap();
                if let Some((said, user)) = wake {
                    said(user as *mut std::ffi::c_void);
                }
            })
        });
        ask
    })
}

static DICTATION_SAID: Mutex<std::collections::VecDeque<crate::dictate::Said>> = Mutex::new(std::collections::VecDeque::new());

/// Called, from dictation's thread, each time something is ready for `sp_dictation_next`.
pub type DictationSaidFn = extern "C" fn(user: *mut std::ffi::c_void);
static DICTATION_WAKE: Mutex<Option<(DictationSaidFn, usize)>> = Mutex::new(None);

/// Be told when dictation has said something, instead of looking for it: `said(user)` is called
/// from dictation's own thread, and should only wake whoever takes it with `sp_dictation_next`.
#[no_mangle]
pub extern "C" fn sp_dictation_on_said(user: *mut std::ffi::c_void, said: Option<DictationSaidFn>) {
    *DICTATION_WAKE.lock().unwrap() = said.map(|said| (said, user as usize));
}

/// Be listening or not, for the front window of the Mac.
#[no_mangle]
pub extern "C" fn sp_dictation_listen(on: bool) {
    let _ = desktop_dictation().send(crate::dictate::Asked::Listen(on));
}

/// What is in front: the application's process, and MacDescribe's account of it.
#[no_mangle]
pub unsafe extern "C" fn sp_dictation_focus(pid: i32, description: *const c_char) {
    let focus = spatiand_voice::Description::from_json(&text(description)).unwrap_or_default();
    let _ = desktop_dictation().send(crate::dictate::Asked::Focus(focus, pid as u64));
}

/// The next thing dictation has said, or NULL: for `sp_dictation_free`. `kind` as in the header.
#[no_mangle]
pub unsafe extern "C" fn sp_dictation_next(kind: *mut i32) -> *mut c_char {
    use crate::dictate::Said;
    let Some(said) = DICTATION_SAID.lock().unwrap().pop_front() else { return std::ptr::null_mut() };
    let (number, words) = match said {
        // (Never put there: `desktop_dictation`.)
        Said::Noise(_) => return std::ptr::null_mut(),
        Said::Text(words) => (1, words),
        Said::Review(words) => (2, words),
        Said::Trouble(words) => (3, words),
        Said::Refused(words) => (4, words),
        Said::Elsewhere(words) => (5, words),
    };
    *kind = number;
    CString::new(words.replace('\0', "")).unwrap_or_default().into_raw()
}

#[no_mangle]
pub unsafe extern "C" fn sp_dictation_free(words: *mut c_char) {
    if !words.is_null() {
        drop(CString::from_raw(words));
    }
}

thread_local! {
    static AUDIO_BEING_SAID: std::cell::RefCell<Vec<super::AudioDevice>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// A level of an application's menu, said from one thread: begin with what it is called,
/// each row, end.
///
/// # Safety
/// `title` must be a valid C string or null.
#[no_mangle]
pub unsafe extern "C" fn sp_menu_begin(title: *const c_char) {
    let title = text(title);
    MENU_BEING_SAID.with(|menu| *menu.borrow_mut() = (title, Vec::new()));
}

/// # Safety
/// `label` and `detail` must be valid C strings or null.
#[no_mangle]
pub unsafe extern "C" fn sp_menu_row(label: *const c_char, detail: *const c_char) {
    let row = (text(label), text(detail));
    MENU_BEING_SAID.with(|menu| menu.borrow_mut().1.push(row));
}

#[no_mangle]
pub extern "C" fn sp_menu_end() {
    let (title, rows) = MENU_BEING_SAID.with(|menu| std::mem::take(&mut *menu.borrow_mut()));
    crate::remote::menu::local_said(crate::remote::menu::Said::Level { title, rows });
}

/// What an application of this Mac shows, in answer to [`Asked::Describe`] number `id`.
///
/// # Safety
/// `json` must be a valid C string, or null.
#[no_mangle]
pub unsafe extern "C" fn sp_described(id: u32, json: *const c_char) {
    let json = if json.is_null() { String::new() } else { CStr::from_ptr(json).to_string_lossy().into_owned() };
    super::described(id, json);
}

/// SpatiKey's typing into an application of this Mac, done ([`Asked::TypeText`] number `id`):
/// `error` null, or why not.
///
/// # Safety
/// `error` must be a valid C string, or null.
#[no_mangle]
pub unsafe extern "C" fn sp_typed(id: u32, error: *const c_char) {
    let result = if error.is_null() { Ok(()) } else { Err(CStr::from_ptr(error).to_string_lossy().into_owned()) };
    super::typed(id, result);
}

/// The application's menu is done with: something was chosen, or it was backed out of.
#[no_mangle]
pub extern "C" fn sp_menu_close() {
    crate::remote::menu::local_said(crate::remote::menu::Said::Done);
}

thread_local! {
    static MENU_BEING_SAID: std::cell::RefCell<(String, Vec<(String, String)>)> = Default::default();
}

/// The sound devices, said from one thread: begin, each device, end.
#[no_mangle]
pub extern "C" fn sp_audio_devices_begin() {
    AUDIO_BEING_SAID.with(|list| list.borrow_mut().clear());
}

/// # Safety
/// `name` must be a valid C string or null.
#[no_mangle]
pub unsafe extern "C" fn sp_audio_device(id: u32, name: *const c_char, input: bool, current: bool) {
    let name = text(name);
    AUDIO_BEING_SAID.with(|list| list.borrow_mut().push((id, name, input, current)));
}

#[no_mangle]
pub extern "C" fn sp_audio_devices_end() {
    let said = AUDIO_BEING_SAID.with(|list| std::mem::take(&mut *list.borrow_mut()));
    *super::AUDIO_DEVICES.lock().unwrap() = (said, true);
}

/// The Bluetooth devices, said from one thread: begin with whether Bluetooth is on (1), off (0)
/// or there is no controller (-1), each device, end. See `bluetooth`.
#[no_mangle]
pub extern "C" fn sp_bluetooth_begin(powered: i32) {
    super::bluetooth::list_begin(match powered {
        1 => Some(true),
        0 => Some(false),
        _ => None,
    });
}

/// One paired device: its address as IOBluetooth writes it, its name, its class of device's
/// major and minor parts, and whether it is connected.
///
/// # Safety
/// `address` and `name` must be valid C strings or null.
#[no_mangle]
pub unsafe extern "C" fn sp_bluetooth_device(address: *const c_char, name: *const c_char, major: u32, minor: u32, connected: bool) {
    let address = super::bluetooth::address(&text(address));
    let name = text(name);
    super::bluetooth::list_device(spatiand_shell::DeviceRow {
        label: if name.trim().is_empty() { address.clone() } else { name },
        address,
        kind: super::bluetooth::kind(major, minor).to_string(),
        connected,
        battery: None,
    });
}

#[no_mangle]
pub extern "C" fn sp_bluetooth_end() {
    super::bluetooth::list_end();
}

/// What [`Asked::BluetoothDo`] numbered `action` (its `id`) came to: `error` null for done, or
/// why not.
///
/// # Safety
/// `error` must be a valid C string or null.
#[no_mangle]
pub unsafe extern "C" fn sp_bluetooth_done(action: u32, error: *const c_char) {
    super::bluetooth::done(action, (!error.is_null()).then(|| text(error)));
}

/// How many pixels a point of this Mac's screen is: 2 on a Retina display.
#[no_mangle]
pub extern "C" fn sp_display_scale(scale: f64) {
    if scale.is_finite() && scale > 0.0 {
        *super::DISPLAY_SCALE.lock().unwrap() = scale;
    }
}

/// A window of this Mac's, for the room: `id` is the app's own and never 0, and the size is its
/// picture's in pixels. `hidden` lists it without showing it -- it is in the room's list of
/// windows, to be brought out from there -- and the app hears `WindowShown` when it is.
///
/// # Safety
/// The strings must be valid C strings or null.
#[no_mangle]
pub unsafe extern "C" fn sp_window_open(
    id: u32,
    bundle: *const c_char,
    title: *const c_char,
    width: u32,
    height: u32,
    hidden: bool,
) {
    local::open(id, &text(bundle), &text(title), (width, height), hidden);
}

/// Bring a listed window out, in front of the buddy.
#[no_mangle]
pub extern "C" fn sp_window_show(id: u32) {
    local::show(id);
}

/// Bring a listed window out before another that is on show: a dialog, before the window it
/// belongs to. In front of the buddy where that one is not on show.
#[no_mangle]
pub extern "C" fn sp_window_show_before(id: u32, parent: u32) {
    local::show_before(id, Some(parent));
}

/// Put a window on show away into the room's list; SP_WINDOW_HIDDEN follows.
#[no_mangle]
pub extern "C" fn sp_window_hide(id: u32) {
    local::put_away(id);
}

/// Bring a window put away with sp_window_hide back on show where it was; SP_WINDOW_SHOWN follows.
#[no_mangle]
pub extern "C" fn sp_window_restore(id: u32) {
    local::restore(id);
}

/// A window's newest picture, as an `IOSurfaceRef`, which is held for as long as it is shown.
///
/// # Safety
/// `surface` must be a live `IOSurfaceRef`.
#[no_mangle]
pub unsafe extern "C" fn sp_window_picture(id: u32, surface: *const c_void, x: u32, y: u32, width: u32, height: u32) {
    if !surface.is_null() {
        // The part said is the window, whole: nothing beside it.
        let part = (width > 0 && height > 0).then(|| crate::remote::client::Part {
            source: (x, y, width, height),
            across: (width, height),
            inside: (0, 0, width as i32, height as i32),
            beside: Vec::new(),
        });
        local::picture(id, surface, part);
    }
}

/// A window's newest picture, and **which part of it is the window**: for one that has
/// something hanging beside it -- a menu, a list, a card -- and is captured together with it.
/// `source` is the part of the surface that is picture (x, y, width, height, in its pixels);
/// `across` the size that is shown at, in the window's own pixels (the source's, unless the
/// capture squeezed what it shows); `inside` the window within `across`; `beside` each thing
/// that hangs by it, four numbers each, `beside_count` of them. The window in the room stays
/// `inside`, and what is beside it is shown past its edge and pressed there; where the
/// pointer is comes back in the source's pixels, as from `sp_window_picture`. The same as a
/// host says of its windows (`spatiand_stream::HostMessage::Part`).
///
/// # Safety
/// `surface` must be a live `IOSurfaceRef`; `source` and `inside` four numbers, `across` two,
/// `beside` four times `beside_count` (or null with none).
#[no_mangle]
pub unsafe extern "C" fn sp_window_picture_part(
    id: u32,
    surface: *const c_void,
    source: *const u32,
    across: *const u32,
    inside: *const i32,
    beside: *const i32,
    beside_count: u32,
) {
    if surface.is_null() || source.is_null() || across.is_null() || inside.is_null() {
        return;
    }
    let source = std::slice::from_raw_parts(source, 4);
    let across = std::slice::from_raw_parts(across, 2);
    let inside = std::slice::from_raw_parts(inside, 4);
    let beside: &[i32] = if beside.is_null() { &[] } else { std::slice::from_raw_parts(beside, beside_count.min(64) as usize * 4) };
    let part = crate::remote::client::Part {
        source: (source[0], source[1], source[2], source[3]),
        across: (across[0], across[1]),
        inside: (inside[0], inside[1], inside[2], inside[3]),
        beside: beside.chunks_exact(4).map(|r| (r[0], r[1], r[2], r[3])).collect(),
    };
    local::picture(id, surface, Some(part));
}

/// Whether a window's picture has parts that are nothing, to be seen through: it does while a
/// menu or a list hangs beside the window and the picture is of both.
#[no_mangle]
pub extern "C" fn sp_window_clear(id: u32, on: bool) {
    local::clear(id, on);
}

/// # Safety
/// `title` must be a valid C string or null.
#[no_mangle]
pub unsafe extern "C" fn sp_window_title(id: u32, title: *const c_char) {
    local::retitle(id, &text(title));
}

#[no_mangle]
pub extern "C" fn sp_window_close(id: u32) {
    local::close(id);
}

/// A notification to show under the clock: who it is from on its first line and what it says on
/// the second, or nothing to take it away.
///
/// # Safety
/// `text` must be a valid C string or null.
#[no_mangle]
pub unsafe extern "C" fn sp_notice(notice: *const c_char) {
    super::noticed(text(notice));
}

/// The app's own reminder on the card (sender, then what it says); pressed, the app is told
/// SP_NOTICE_PRESSED with "reminder".
///
/// # Safety
/// `text` must be a valid C string.
#[no_mangle]
pub unsafe extern "C" fn sp_reminder(reminder: *const c_char) {
    super::remind(text(reminder));
}

// --- sound ---

/// Play to this Core Audio device from now on; 0 for the system's default output.
#[no_mangle]
pub extern "C" fn sp_audio_output(device: i32) {
    spatiand_audio::server::set_output_device(device);
}

/// Sound one of this Mac's applications made, tapped by the app: interleaved 16-bit at 48 kHz.
/// It is placed at that application's window, if it has one in the room. Each application is tapped on a thread of
/// its own.
///
/// # Safety
/// `bundle` must be a valid C string and `pcm` must hold `frames * channels` samples.
#[no_mangle]
pub unsafe extern "C" fn sp_app_sound(bundle: *const c_char, pcm: *const i16, frames: u32, channels: u32) {
    if pcm.is_null() || frames == 0 || channels == 0 {
        return;
    }
    let samples = std::slice::from_raw_parts(pcm, (frames * channels) as usize);
    let app = local::app_id(&text(bundle));
    let sound = TAPPED.lock().unwrap_or_else(PoisonError::into_inner).of(&app, std::time::Instant::now());
    sound.feed(&app, samples, channels as usize);
}

/// The applications whose sound is tapped, or was.
static TAPPED: Mutex<Sounds> = Mutex::new(Sounds::none());

fn tapped(bundle: &str) -> Option<crate::heard::Sound> {
    TAPPED.lock().unwrap_or_else(PoisonError::into_inner).get(&local::app_id(bundle))
}

/// Whether the sound of this application is muted or turned down in the room: by a window on show or put away, or by
/// its last as that closed. Then its tap is kept for as long as it goes on playing, window or not: let go of, it would
/// be on the Mac's speakers at its full volume. (See `crate::heard`.) On any thread; it waits for no more than a piece
/// of the sound being handed on.
///
/// # Safety
/// `bundle` must be a valid C string.
#[no_mangle]
pub unsafe extern "C" fn sp_app_sound_kept(bundle: *const c_char) -> bool {
    tapped(&text(bundle)).is_some_and(|sound| sound.is_turned_down())
}

/// The tap of this application has been let go of: its sound has ended, as far as the room goes, and what was done to
/// a window that has closed is not done to the next that comes from it.
///
/// # Safety
/// `bundle` must be a valid C string.
#[no_mangle]
pub unsafe extern "C" fn sp_app_sound_ended(bundle: *const c_char) {
    if let Some(sound) = tapped(&text(bundle)) {
        sound.ends();
    }
}

/// A line saying how the session is, for the app's menu. Returns its length; at most `size − 1`
/// bytes and a terminator are written.
///
/// # Safety
/// `into` must point at `size` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn sp_status(into: *mut c_char, size: usize) -> usize {
    let status = shared().status.lock().map(|s| s.clone()).unwrap_or_default();
    if into.is_null() || size == 0 {
        return status.len();
    }
    let n = status.len().min(size - 1);
    std::ptr::copy_nonoverlapping(status.as_ptr(), into as *mut u8, n);
    *into.add(n) = 0;
    n
}
