//! The Android backend: the Deck's session, with the glasses' Android display for a screen and
//! the phone for a controller.
//!
//! **The Mac runs this file too** (`crates/spatiand-mac` compiles it by path), since a Mac is the
//! same case: an app hosts the compositor, hands it a window to draw into, and tells it what its
//! pointer and keys did. Everything that differs between the two is behind a name in `super` --
//! the window and its EGL surface, the controller, the glasses' USB, the pads, the recorder --
//! which each platform's module supplies. What is written below about the phone and the Beam Pro
//! is Android's half of those; `crates/spatiand-mac/src/mac/mod.rs` says what the Mac's are.
//!
//! This is `crates/spatiand/src/backend_drm.rs`'s frame loop, kept as close to it as the
//! hardware allows, so that what happens in the room is what happens on the Deck: the same
//! menus, the same pointer, the same windows with the same frames, moved, resized and pushed
//! away the same way. Where it differs, it is because the hardware does:
//!
//! * **The picture.** No DRM: the app hands over the glasses' display as an `ANativeWindow`,
//!   and the scene is drawn straight into it through Smithay's own renderer (`super::egl`).
//!   The glasses' display goes away and comes back double-width when they switch to 3D, so a
//!   new window is a rebuild, as a hotplug is on the Deck.
//! * **The controller.** The phone, made into the Deck's controller state
//!   (`super::phone::PhoneController`): the touch area is the left pad, where the phone points
//!   the right, the orange key STEAM and the button under the touch area `⋯`. Two fingers
//!   pinching on a title bar bring that window nearer or further.
//! * **The glasses.** Opened through the usbfs descriptor the app was given, not hidraw.
//! * **The sidecar.** None: the phone's touch area is the pad and nothing else
//!   (`super::panel`); the audio pickers and the buttons are the app's own views around it.
//! * **Not here:** XWayland, local applications, PipeWire, BlueZ, the volume keys and the
//!   screen backlight. Every window on the Beam Pro is a remote one.

use std::time::{Duration, Instant};

use glam::{DQuat, DVec3, Mat4, Vec3};
use smithay::backend::egl::{EGLContext, EGLDisplay, EGLSurface};
use smithay::backend::renderer::gles::{ffi, GlesRenderer};
use smithay::backend::renderer::{Bind, Frame, Renderer};
use smithay::reexports::calloop::EventLoop;
use smithay::reexports::wayland_server::Display;
use smithay::utils::Transform;

use spatiand_hmd::{DisplayMode, Hmd, HmdEvent};
use spatiand_render::ray::{ray_from_pad, PointerConfig};
use spatiand_render::{EyeSide, StereoConfig, TextRenderer};
use spatiand_shell::{DesktopPanels, HudAction, Mode, Shell, ShellEvent};
use spatiand_track::{AxisMap, HeadTracker, TrackerConfig};

use super::controller::{Controller, Typed};
use super::{remote_video, Shared};
use crate::calib::Calibration;
use crate::compass::Compass;
use crate::environment::Environments;
use crate::gl::upload_rgba;
use crate::input_map::intent_for;
use crate::pointer::{self, Aim, Drag, PointerState, Zone, BTN_LEFT, BTN_MIDDLE, BTN_RIGHT};
use crate::scene::{eye_centre, Cursor, Scene};
use crate::{Runtime, Spatiand};

const PANEL_DISTANCE: f32 = 1.4;
/// Scroll distance for a full sweep of the left pad, in wl_pointer units. The Deck's.
const SCROLL_SCALE: f64 = 260.0;
/// How long after the wheel last scrolled its gesture is ended (`axis_stop`), as `backend_drm`'s
/// `GESTURE_ENDS_AFTER` ends the Deck's pad's: later than Chromium measures a fling from (200 ms),
/// so the end throws nothing and the page stays where the scroll left it.
const GESTURE_ENDS_AFTER: Duration = Duration::from_millis(250);
/// How long the headset may stay silent before it is let go of.
const IMU_SILENCE_TIMEOUT: Duration = Duration::from_secs(3);
/// See `backend_drm`'s.
const POLL_STALL_FORGIVENESS: Duration = Duration::from_millis(500);
/// How often the phone's touch area is redrawn: it only needs to be there. A window shown on it
/// is drawn again when it has a new picture (`sidecar::screen_due`), not on a clock.
const PANEL_EVERY: Duration = Duration::from_secs(1);
/// What the display the glasses are on is refreshed at. The Beam Pro draws every display at the
/// phone's 60 Hz.
const REFRESH_MHZ: i32 = super::REFRESH_MHZ;

/// The pad as the wire carries it. See `spatiand_stream::Pad`.
fn pad_state(report: &spatiand_input::virtual_pad::Report) -> spatiand_stream::Pad {
    use spatiand_stream::Pad;
    let bit = |on: bool, mask: u8| if on { mask } else { 0 };
    Pad {
        buttons: report.buttons,
        dpad: bit(report.dpad_up, Pad::UP)
            | bit(report.dpad_down, Pad::DOWN)
            | bit(report.dpad_left, Pad::LEFT)
            | bit(report.dpad_right, Pad::RIGHT),
        left: report.left,
        right: report.right,
        triggers: (report.left_trigger, report.right_trigger),
        extra: report.extra,
    }
}

/// **How often in a row the glasses' window is begun anew when the graphics driver will not have a
/// picture on it**, each time [`ANEW_AFTER`] later: five seconds. An error that passes costs the
/// frames until then; one that stays -- the driver has lost the whole context -- is the room's end,
/// and the app says so, where it ended at the first and the glasses stayed black with nobody told.
/// Tries are counted, not the time: glasses that go end their window before the app has said so, and
/// Android may stop the whole process in between for as long as it likes.
const ANEW_TRIES: u32 = 50;
const ANEW_AFTER: Duration = Duration::from_millis(100);

/// A window of the glasses the driver would not have a picture on.
struct Refused {
    /// Which, as its slot counts them.
    window: u64,
    /// How often since the last picture it took, and when last.
    tries: u32,
    last: Instant,
}

/// An `EGLSurface` on one of the app's windows, and which of its windows it is.
struct Output {
    surface: EGLSurface,
    generation: u64,
    size: (i32, i32),
}

/// Make a surface on whatever window `slot` holds now, if it holds one and it is new.
fn output_for(
    slot: &super::Slot,
    display: &EGLDisplay,
    context: &EGLContext,
    current: Option<Output>,
) -> Option<Output> {
    let generation = slot.generation.load(std::sync::atomic::Ordering::SeqCst);
    if let Some(current) = current {
        if current.generation == generation {
            return Some(current);
        }
        // Dropped here: the window it was made on is gone or replaced.
    }
    let window = slot.window.lock().unwrap();
    let result = window.as_ref().and_then(|window| {
        let size = window.size();
        let native = super::egl::surface_of(window);
        let pixel_format = context.pixel_format()?;
        match unsafe { EGLSurface::new(display, pixel_format, context.config_id(), native) } {
            Ok(surface) => Some(Output { surface, generation, size }),
            Err(e) => {
                log::warn!("could not draw into a window of {}x{}: {e}", size.0, size.1);
                None
            }
        }
    });
    slot.seen.store(generation, std::sync::atomic::Ordering::SeqCst);
    result
}

pub fn run(
    event_loop: &mut EventLoop<'static, Runtime>,
    display: &mut Display<Spatiand>,
    runtime: &mut Runtime,
    shared: &Shared,
) -> Result<(), Box<dyn std::error::Error>> {
    // A write to an application that has died is an error, never the room's end: the room is a
    // library in an Android process here, as it is in a Swift one on the Mac, where a killed
    // SpatiPal took the room with it (2026-11-23).
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_IGN) };
    // **Woken by what happens**: with no glasses the loop sleeps until something is to be done
    // (see where it does). A client's request wakes it through the display's own descriptor; the
    // app, the Mac's desktop and the room's own threads through `crate::wake`.
    crate::wake::install(&event_loop.handle())?;
    {
        use smithay::reexports::calloop::generic::Generic;
        use smithay::reexports::calloop::{Interest, Mode, PostAction};
        let requests = display.backend().poll_fd().try_clone_to_owned()?;
        // Read by the pass after it (`dispatch_clients`), not here.
        event_loop
            .handle()
            .insert_source(Generic::new(requests, Interest::READ, Mode::Level), |_, _, _| Ok(PostAction::Continue))
            .map_err(|e| e.error)?;
    }
    // --- renderer ---
    let egl_display = super::egl::open_display()?;
    let egl_context = EGLContext::new_with_config(
        &egl_display,
        smithay::backend::egl::context::GlAttributes {
            version: (3, 0),
            profile: None,
            debug: false,
            vsync: true,
        },
        smithay::backend::egl::context::PixelFormatRequirements::_8_bit(),
    )?;
    let mut renderer = unsafe { GlesRenderer::new(egl_context)? };
    log::info!("renderer ready");

    let mut hmd: Option<Box<dyn Hmd>> = None;
    // Whether `hmd` is the headset that is not there, standing in with the stand-in display.
    let mut null_stands_in = false;
    let mut had_headset = false;
    let mut text = TextRenderer::new();
    let mut panel: Option<(u32, f32)> = None;
    // The window shown on the device's own screen (the phone's touch area; on a Mac, a monitor
    // beside the glasses), if one is: see `crate::sidecar::Shown`.
    let mut on_screen: Option<smithay::desktop::Window> = None;
    let mut shown: Option<crate::sidecar::Shown> = None;
    // What the device's own screen was last drawn with.
    let mut shown_drawn: Option<crate::sidecar::Shown> = None;
    let mut last_prompt = String::new();
    let mut last_status_update = Instant::now();
    let mut last_poll_attempt = Instant::now();
    let mut status_text = String::new();
    // The compass, for the mark before the clock, read when the clock is.
    let mut compass_shown = spatiand_track::AnchorShown::NoCompass;
    let mut controller = Controller::new();
    let mut controls = crate::controls::Controls::new();
    let mut controls_focus: Option<usize> = None;
    let mut gesture = spatiand_input::TwoPadGesture::new();
    let pointer_config = PointerConfig::default();
    let mut pointers = PointerState::default();
    let started = Instant::now();
    let mut right_was_down = false;
    let mut left_was_down = false;
    // Another pad's triggers as the pointer's buttons, as on the Deck.
    let mut pointer_triggers = spatiand_input::PointerTriggers::default();
    let mut left_scroll = spatiand_input::PadScroll::default();
    // When the wheel (a Mac's trackpad or mouse) last scrolled a gesture not yet ended.
    let mut wheel_scrolled_at: Option<Instant> = None;
    // When a finger on the phone's touch area last scrolled, while its gesture has not been ended to
    // the client.
    let mut scrolled_at: Option<Instant> = None;
    // A trackpad's swipe kept to the way it began (`spatiand_input::Rails`): a Mac's two fingers.
    let mut wheel_rails = spatiand_input::Rails::default();
    // Its steps, each spread over the frames after it, as on the Deck. See `spatiand_input::ScrollSpread`.
    let mut left_spread = spatiand_input::ScrollSpread::default();
    // The room's two thumbs, held still while they only wander. See `spatiand_input::steady`.
    let mut steady_left = spatiand_input::SteadyPad::default();
    let mut steady_right = spatiand_input::SteadyPad::default();
    let mut prefs = crate::prefs::Prefs::load();
    // How far the pointer is held where its button went down, where the buddy has set it.
    {
        let (hold, mouse) = prefs.pointer_hold();
        pointers.set_hold(hold, mouse);
    }
    super::adopt_paired_hosts(&mut prefs);
    // A Mac in 2D mode watches no host: its own 2D view has them, and a host shows its windows
    // to one viewer at a time. They are watched from when the glasses have the session. The links
    // beside the windows it has all the same (`Remotes::beside`): the assistant's mind is there.
    let mut remotes_started = !super::desk_on();
    let mut remotes = if remotes_started {
        crate::remote::Remotes::start(&mut runtime.display_handle, &prefs)
    } else {
        crate::remote::Remotes::beside()
    };
    // This machine's own clipboard, where it is not the session's (a Mac's pasteboard).
    remotes.local_clipboard = super::local_clipboard();
    let mut typed_event: Option<ShellEvent> = None;
    let mut keyboard_for_shell = false;
    // The click plays into the session's own output here (see `crate::click`).
    let clicks = crate::click::Clicks::new();
    let mut keyboard = spatiand_shell::Keyboard {
        click: prefs.keyboard_click,
        ..Default::default()
    };
    keyboard.set_frequent(&prefs.emoji_frequent);
    // The keyboard's mic key: what is said is typed (`crate::dictate`).
    let mut dictation = crate::dictate::Dictation::default();
    crate::heard::begins();
    let mut spatial_audio = crate::audio::Audio::new(prefs.spatial_audio, prefs.directness());
    // Spatiand's own applications hand their sound to the session (crate::own::sound), and
    // take the microphone from it (crate::own::mic: SpatiMesh's pages).
    if spatial_audio.is_on() {
        crate::own::sound::listen();
    }
    crate::own::mic::listen();
    type KeyboardResize = (f32, f64);
    let mut keyboard_resize: Option<KeyboardResize> = None;
    let mut keyboard_border_hot = false;
    use spatiand_shell::keyboard::Key;
    let mut keyboard_hover: Vec<&'static Key> = Vec::new();
    const PRESS_SHOWN: Duration = Duration::from_millis(130);
    let mut keyboard_struck: Vec<(&'static Key, Instant)> = Vec::new();
    let mut nav_repeat = crate::input_map::NavRepeat::default();
    let mut menu_keys = crate::input_map::MenuKeys::default();
    let mut force_close = crate::input_map::ForceClose::default();
    let mut pointed_events: Vec<ShellEvent> = Vec::new();
    let mut menu_click_was = false;
    let mut keyboard_reach: [Option<spatiand_render::ray::Hit>; 2] = [None, None];
    let mut drag_left_y: Option<f32> = None;
    // The window a pinch on a title bar took hold of, and when its last step came.
    let mut pinch_held: Option<(smithay::desktop::Window, std::time::Instant)> = None;
    // A pinch's steps come every frame or two while the fingers move; this long without one
    // and the next is a new pinch, of whatever the pointer is on then.
    const PINCH_LETS_GO: std::time::Duration = std::time::Duration::from_millis(400);
    // A pinch over what a window shows, passed on as Wayland's own pinch gesture: how far the
    // fingers have spread since it began, and when its last step came.
    let mut content_pinch: Option<(f64, std::time::Instant)> = None;
    // The touch area turning an open menu's list: its travel, filtered as a page's is, and the
    // rows that makes. See where they are used.
    let mut menu_pad = spatiand_input::PadScroll::default();
    let mut menu_turn = spatiand_input::MenuWheel::touchscreen(MENU_SWIPE_STEP);
    // A window's speaker button held: the window, where the pointer was and the volume then,
    // whether it has been slid, and whether it was muted.
    let mut speaker_slide: Option<(usize, f32, f32, bool, bool)> = None;
    // How far a wheel has turned over an open menu, short of the next row.
    let mut menu_wheel = 0.0f32;
    // Where the window is whose application's menu is open, for the menu to open over it.
    #[allow(unused_mut, unused_variables)]
    let mut app_menu_at: Option<(f64, f64)> = None;
    // Where the pointer's pad was last frame while a menu was open: see where it is used.
    let mut menu_pad_was: Option<(f32, f32)> = None;
    let mut test_turn = std::env::var_os("SPATIAND_TEST_TURN").map(|_| TestTurn::new());
    super::record::publish_leftovers();
    // How far a finger travels on the touch area, in pad units (2 across), for a menu row.
    const MENU_SWIPE_STEP: f32 = 0.18;
    // A layout's volume key being held, and the thread that turns the volume: as on the Deck
    // (`crate::volume_keys`). The volume keys of the phone or the Mac itself are the system's.
    let mut volume_repeat = crate::volume_keys::Repeat::default();
    let mixer = crate::volume_keys::Mixer::start();
    // A thumb on a pad's touchpad, which moves the pointer by how far it slides.
    let mut pad_touch = spatiand_input::ThumbTravel::default();
    let mut panel_drawn = Instant::now() - PANEL_EVERY;

    // The launcher has only remote applications here: Android's own are not windows yet.
    // On the Mac, the Mac's own.
    let shell_apps: Vec<spatiand_shell::AppEntry> = super::local_apps();
    let panels = super::PANELS;
    // On the Mac the glasses say how their sensors sit, and nothing needs measuring first.
    let calibrated = spatiand_track::config::load_axes().is_some() || cfg!(target_os = "macos");
    let mut shell = Shell::new(shell_apps, panels, calibrated);
    shell.set_local_name(&crate::system::machine_name());
    crate::own::adopt(&mut shell);
    // On a Mac the menu bar that chooses where sound comes out is out of sight in the glasses;
    // on the Beam Pro, the phone's pickers are (`super::audio_devices_changed`).
    shell.offer_audio();
    // The settings' Bluetooth page, the Deck's (`crate::bluetooth`), with this platform's
    // Bluetooth behind it: IOBluetooth through the app on the Mac, Android's on the Beam Pro.
    let mut bluetooth = super::bluetooth_devices();
    // The settings' AI card, the Deck's (`crate::ai`): the same file, hemera asked the same way.
    let mut ai_card = crate::ai::Card::default();
    // Where windows pinned to the view go and how big: the buddy's, from last time.
    crate::pip::adopt(&mut runtime.state, &prefs, &mut shell);
    shell.set_look(prefs.look_index());
    // How still the room and the pointer are held while the head moves a little, as on the
    // Deck: the buddy's level, for the view and for a press alike, and the row shows the level
    // in effect (`SPATIAND_STEADY` overrides the buddy's, to compare).
    // The view held still while the head only sways, at the buddy's steadiness
    // (`spatiand_track::SteadyView`).
    let mut steady_view = spatiand_track::SteadyView::new(prefs.steadiness);
    shell.set_steadiness(steady_view.level().index());
    pointers.set_steadiness(steady_view.level());
    let mut environments = Environments::discover();
    shell.set_environments(environments.entries(), environments.choice());
    let mut browser = crate::environment::Browser::new();
    let sky_image = environments.current();
    let mut sky_loader = crate::environment::SkyLoader::start();
    let mut scene = Scene::new(&mut renderer, &sky_image)?;
    drop(sky_image);
    let stored = spatiand_track::config::load_axes();
    let mut calibration: Option<Calibration> = None;
    // The magnetometer's measurement, one of the two at a time, as on the Deck.
    let mut compass: Option<Compass> = None;
    let mut tracker = HeadTracker::new(stored.unwrap_or(AxisMap::XREAL_AIR), TrackerConfig::default());
    let mut sensor_memory = spatiand_track::SensorMemory::new();
    // Whether the glasses are on a head, which dictation stops by, as on the Deck.
    let mut wear = spatiand_track::Wear::default();
    let mut awaiting_app_id: Vec<(usize, Instant, Option<u32>)> = Vec::new();
    // Asked once per pair of glasses, when they are opened: the display then goes away and
    // comes back double-width, which is a rebuild.
    let mut stereo_asked = false;
    // Whether the glasses are lent to one of the phone's apps, flat: see `Shared::flat`.
    #[cfg(target_os = "android")]
    let mut lent = false;

    crate::dmabuf::advertise(&mut runtime.state, &renderer);
    runtime.state.set_screen_refresh(REFRESH_MHZ);
    // See `backend_drm`: the session's count of frames shown, which a new window for the
    // glasses does not start again.
    let mut presented_seq: u64 = 0;
    let mut pose_channel: Option<crate::pose::Channel> = None;
    // Clients told there were none yet, for when there are. See `crate::pose::Waiting`.
    let mut pose_waiting = crate::pose::Waiting::default();
    let frame_ns: i64 = 1_000_000_000_000i64 / REFRESH_MHZ as i64;

    let mut glasses: Option<Output> = None;
    let mut phone: Option<Output> = None;
    // The glasses' window while the driver will not have a picture on it, and what it said once that
    // has been too often (`ANEW_TRIES`).
    let mut refused: Option<Refused> = None;
    let mut given_up: Option<String> = None;
    // Whether the last pass had no glasses to draw into; and the assistant's setting, watched from
    // the first such pass on (`SettingWatch`).
    let mut away = false;
    let mut setting_watch: Option<SettingWatch> = None;
    // The phone's touch area as it was last filled with no glasses: its window's generation.
    let mut phone_filled: Option<u64> = None;

    // --- the session ---
    //
    // One pass per glasses window. The Wayland state -- clients, windows, the layout -- lives
    // in `runtime` and outlives every pass, as it outlives a rebuild on the Deck.
    while shared.running.load(std::sync::atomic::Ordering::Relaxed) {
        // Half made on glasses that have gone, as on the Deck.
        crate::compass::put_away(&mut compass, &mut tracker);
        // The old glasses let go of first, then any new ones opened: replugged, the app says
        // both at once, and the other way round closed the glasses just opened -- the world
        // came back as "Plug in your XR glasses".
        if shared.usb_gone.swap(false, std::sync::atomic::Ordering::SeqCst) && hmd.is_some() {
            log::info!("the glasses were let go of");
            if let Some(x) = hmd.as_mut() {
                let _ = x.set_display_mode(DisplayMode::Mono);
            }
            hmd = None;
        }
        // New glasses on the USB side: open them, in 60 Hz side-by-side.
        if let Some(opened) = super::take_glasses(shared, &mut hmd) {
            match opened {
                Ok(x) => {
                    let info = x.info().clone();
                    log::info!("headset: {}", info.name);
                    settle_axes(&info, stored, &mut tracker, &mut calibration);
                    sensor_memory.restore(&info.name, &mut tracker);
                    dictation.glasses(wear.forget());
                    had_headset = true;
                    stereo_asked = false;
                    hmd = Some(x);
                    null_stands_in = false;
                    *shared.status.lock().unwrap() = format!("{} connected", info.name);
                }
                Err(e) => {
                    log::warn!("could not open the glasses: {e}");
                    *shared.status.lock().unwrap() = format!("could not open the glasses: {e}");
                }
            }
        }

        // A Mac's glasses whose display macOS keeps back, asked to plug themselves in again: what
        // comes back may be one eye, of which two are then to be asked anew.
        #[cfg(target_os = "macos")]
        if super::replug_glasses(&mut hmd) {
            stereo_asked = false;
        }

        // The glasses lent to one of the phone's apps, flat (`apps`): mono for as long, and side
        // by side asked for again once they are given back and the room's window is there again.
        #[cfg(target_os = "android")]
        {
            let flat = shared.flat.load(std::sync::atomic::Ordering::SeqCst);
            if flat != lent {
                lent = flat;
                if flat {
                    if let Some(x) = hmd.as_mut() {
                        match x.set_display_mode(DisplayMode::Mono) {
                            Ok(m) => log::info!("the glasses are lent flat: display mode -> {m:?}"),
                            Err(e) => log::warn!("could not put the glasses in mono: {e}"),
                        }
                    }
                }
                stereo_asked = false;
            }
        }

        glasses = output_for(&shared.glasses, &egl_display, renderer.egl_context(), glasses.take());
        // Another window, or none: what the one before it did is no matter. A try that did not even
        // give a surface is counted here; one that gave no picture, where the frame is drawn.
        refused = refused.filter(|r| r.window == shared.glasses.generation.load(std::sync::atomic::Ordering::SeqCst));
        if let Some(r) = refused.as_mut().filter(|r| glasses.is_none() && r.last.elapsed() >= ANEW_AFTER) {
            r.tries += 1;
            r.last = Instant::now();
            if r.tries > ANEW_TRIES {
                given_up = Some("no surface could be made on it".into());
                break;
            }
        }
        phone = output_for(&shared.phone, &egl_display, renderer.egl_context(), phone.take());
        // The stand-in for the glasses (tools/beam-stand-in): a display with no glasses behind
        // it, for testing the room on the phone alone. A headset that is not there stands in
        // for theirs, so the world is drawn as on the glasses. The hosts' windows are let go of
        // while it lasts, as a host shows them to one viewer at a time and a test is not to take
        // them from whoever is watching; and nothing is remembered of the sensors, which are
        // not the glasses'.
        // The Beam Pro's alone: the Mac's glasses are always its own.
        #[cfg(target_os = "android")]
        let standing_in = glasses.is_some() && shared.stand_in.load(std::sync::atomic::Ordering::SeqCst);
        #[cfg(not(target_os = "android"))]
        let standing_in = false;
        if standing_in && hmd.is_none() {
            log::info!("stand-in glasses: the world is drawn with a headset that is not there");
            hmd = Some(Box::new(spatiand_hmd::NullHmd::new()));
            null_stands_in = true;
            // Its samples are made in the head's own frame: no mounting to undo.
            tracker.set_axes(AxisMap::IDENTITY);
            sensor_memory = spatiand_track::SensorMemory::new();
            if remotes_started {
                log::info!("stand-in glasses: the hosts' windows are let go of while it lasts");
                remotes.let_go();
                remotes_started = false;
            }
        } else if !standing_in && null_stands_in {
            log::info!("stand-in glasses gone");
            hmd = None;
            null_stands_in = false;
            if !remotes_started && !super::desk_on() {
                remotes.take_hosts(&mut runtime.display_handle, &prefs);
                remotes_started = true;
            }
        }
        let Some(output) = glasses.as_ref() else {
            // A window shown on the device's own screen is shown no longer: with the glasses gone
            // nothing draws it there, and on a Mac the monitor beside them would stay covered by
            // the app's window for it (black, over everything, the mouse going through) until the
            // glasses came back and "Stop showing" was pressed. The Deck's `on_screen` goes with
            // its output; here it outlives the glasses, so it is let go of by hand.
            let shown_there = on_screen.take().is_some();
            if shown_there {
                super::screen_show(false);
            }
            let came = !std::mem::replace(&mut away, true);
            // Nor is a game's rumble read here, its stop among it: the motors run until told.
            if came {
                super::pads::set_rumble(0, 0);
            }
            // Nor does anything say here that the microphone is open.
            dictation.no_room();
            // Nowhere to draw the world. Keep the clients answered and the panel drawn -- and on
            // a Mac in 2D mode, the windows shown on its desktop (`super::desk_tick`). The panel
            // only when there is something new to fill (its window new, or the room's last
            // picture on it): it keeps what it was given, and was filled every pass, twenty times
            // a second, each waiting for the display.
            if let Some(p) = phone.as_mut() {
                if came || shown_there || phone_filled != Some(p.generation) {
                    draw_phone(&mut renderer, p, None);
                    phone_filled = Some(p.generation);
                }
            }
            // What the clients asked first: woken by one, the pass is for what it asked -- on a
            // Mac in 2D mode a new picture to show, a frame to be asked for.
            runtime.state.space.refresh();
            display.dispatch_clients(&mut runtime.state)?;
            let desk = super::desk_tick(&mut runtime.state);
            if desk {
                // The glasses gone from a Mac: the hosts are its own 2D view's (see where `remotes_started` is
                // set), which connects to one when the owner asks it to, never by itself: a window with something
                // secret is not to open on the desktop unasked. The room has them back when the glasses return.
                if remotes_started {
                    log::info!("2D: the hosts' windows are left to the Mac's own view");
                    remotes.let_go();
                    remotes_started = false;
                }
                crate::clipboard::exchange(&mut remotes, &mut runtime.state);
            }
            // **Each window that comes is given its sound's slot, and each that goes takes it
            // back**, as with glasses: heard flat, as nothing aims it, but at its own volume and
            // through its own slot, and placed the moment there are glasses. (Not done here before
            // 2026-12-24: a window opened meanwhile was heard as it came, unplaced, and one closed
            // kept its slot, until the glasses were back.) On the clients' events, which wake this
            // loop, and on one deadline: a window that has not said whose it is in its time.
            crate::audio::place_window_sounds(&mut runtime.state, &mut spatial_audio, &mut awaiting_app_id);
            crate::audio::say_where_sounds_go(&mut spatial_audio);
            // (No keyboard is typed on with no glasses: the output may rest, whatever was up when they went.)
            clicks.wanted(false);
            // **A switched-on assistant is started here too**, where no frame looks every few
            // seconds as the room's does (`assist::keep_running`): on this state's events, never
            // on a pass -- the loop just come to it, the setting changed (here, or brought from
            // another machine: `SettingWatch`), the assistant gone, and a start's 20 seconds over
            // (`assist::look_again`: one that did not come, or went in them). A pass costs three
            // flags read.
            if came && setting_watch.is_none() {
                setting_watch = SettingWatch::start();
            }
            let changed = setting_watch.as_ref().is_some_and(SettingWatch::changed);
            if came | changed | crate::assist::left() | crate::assist::look_again() {
                if let Some(app) = crate::assist::start_if_switched_on(&shell) {
                    crate::own::launch(&app, &runtime.state.socket_name, &[]);
                }
            }
            // And the assistant answered, as it is in the room, and its hosts tended: what was asked
            // is in from the dispatch just made, and what is told it goes out with the flush after.
            serve_with_no_room(
                runtime,
                &mut renderer,
                crate::assist::NoRoom {
                    shell: Some(&shell),
                    scene: &scene,
                    remotes: &mut remotes,
                    prefs: &prefs,
                    glasses: hmd.is_some(),
                    time_ms: started.elapsed().as_millis() as u32,
                },
            );
            display.flush_clients()?;
            // **Asleep until something happens** (the owner, 2026-12-08: checks on events, nothing
            // on a timer), where this came round every 50 ms -- every 4 ms on the Mac's desktop --
            // with nothing to do: a client's request (the display's descriptor), and from other
            // threads through `crate::wake` -- the app handing over the glasses, their display or
            // the phone's touch area, letting them go, the stand-in, the glasses lent flat; the
            // Mac's desktop's input and its pasteboard; the assistant's setting (`SettingWatch`),
            // a long question read, its microphone taken or given back, its ears gone; a sound
            // waiting for its window to be known (`crate::heard`). And by deadlines that are real:
            // the Mac's desktop's next frame or list while it holds one back
            // (`super::desk_due`), the assistant's start given its time, and what is owed to it --
            // a close, a window opening, typing waiting for its field, a look at the view -- at each
            // one's own deadline (`assist::due_with_no_room`), where it came round every 50 ms.
            // And the glasses' window that is there and could not be begun anew: tried again.
            let anew = refused.as_ref().map(|_| ANEW_AFTER);
            let due = [super::desk_due(), crate::assist::due_with_no_room(), crate::audio::window_sounds_due(&awaiting_app_id), anew]
                .into_iter()
                .flatten()
                .min();
            event_loop.dispatch(due, runtime)?;
            // Its windows' sound has been looked at (above), with no place to aim it.
            crate::heard::been_round();
            continue;
        };
        if std::mem::replace(&mut away, false) {
            for code in forget_unseen(&mut controller, tracker.orientation()) {
                // As the frame loop hands on a key let go of: the menu's where it went down in one.
                let now = started.elapsed().as_millis() as u32;
                let down = crate::media_keys::of(code).is_some()
                    || runtime.state.seat.get_keyboard().is_some_and(|k| k.pressed_keys().contains(&smithay::input::keyboard::Keycode::new(code + 8)));
                if !menu_keys.key(&mut shell, code, false, &mut pointed_events) && down {
                    send_key_state(&mut runtime.state, code, false, now);
                }
            }
        }
        phone_filled = None;
        if !remotes_started && !null_stands_in {
            // Said before they are connected to: each is told as it is, not that nobody has
            // glasses on and a frame later that somebody has.
            remotes.glasses(hmd.is_some());
            remotes.take_hosts(&mut runtime.display_handle, &prefs);
            remotes_started = true;
        }
        let generation = output.generation;
        let (w, h) = output.size;
        let on_glasses = hmd.is_some() && w >= h * 3;
        log::info!("presenting at {w}x{h}, stereo: {on_glasses}");
        runtime.state.set_display_stereo(on_glasses);

        // Side by side, once the glasses are open, unless they are already in it. A window
        // already double-width is not enough: a Mac goes on sending the wide picture to glasses
        // that have gone back to one eye under it, which then show its left half to both eyes.
        if let Some(x) = hmd.as_mut() {
            if (!on_glasses || x.display_mode() != DisplayMode::Stereo) && !stereo_asked {
                stereo_asked = true;
                match x.set_display_mode(DisplayMode::Stereo) {
                    Ok(m) => log::info!("headset display mode -> {m:?}; waiting for its display"),
                    Err(e) => log::warn!("could not switch to stereo ({e}); staying mono"),
                }
            }
        }

        let stereo = StereoConfig {
            h_fov_deg: hmd.as_ref().map(|x| x.info().h_fov_deg).unwrap_or(40.0),
            ipd_m: hmd.as_ref().map(|x| x.info().default_ipd_mm).unwrap_or(63.0) / 1000.0,
            per_eye: if on_glasses {
                (w as u32 / 2, h as u32)
            } else {
                (w as u32, h as u32)
            },
            ..Default::default()
        };

        let mut frames = 0u32;
        let mut last_report = Instant::now();
        let mut in_flight: Vec<smithay::wayland::presentation::PresentationFeedbackCallback> = Vec::new();
        let mut last_hands = crate::attention::Hands::default();
        let mut last_tick = Instant::now();
        let mut last_imu = Instant::now();
        // Pictures asked for, each waiting for the frame it is taken from: one drawn with no
        // menu of the room's in it. See `crate::shot`.
        let mut shots = crate::shot::Shots::default();
        // A video being recorded of this window. Belongs to it: rebuilt, it stops and the file
        // is finished.
        let mut recorder: Option<super::record::Recorder> = None;
        // A window's own menu: what its rows owe this loop, and the recording of one window
        // alone with the buffer that window is drawn into for it (`crate::window_menu`).
        let mut window_tools = crate::window_menu::Tools::default();
        let mut window_recorder: Option<(super::record::Recorder, crate::window_menu::Canvas)> = None;
        shell.set_recording(false);

        while shared.running.load(std::sync::atomic::Ordering::Relaxed) {
            // A new window, a window taken away, or new glasses: go round again.
            if shared.glasses.generation.load(std::sync::atomic::Ordering::SeqCst) != generation
                || super::glasses_waiting(shared, hmd.is_some())
                || shared.usb_gone.load(std::sync::atomic::Ordering::SeqCst)
            {
                break;
            }
            let mut shell_events: Vec<ShellEvent> = std::mem::take(&mut pointed_events);
            // A window that closed under its own menu takes the menu with it, before a press is read.
            shell_events.extend(crate::window_menu::gone_with_its_window(&runtime.state, &mut shell));
            if super::recentre_requested().swap(false, std::sync::atomic::Ordering::SeqCst) {
                shell_events.push(ShellEvent::Hud(HudAction::Recentre));
            }
            if super::close_requested().swap(false, std::sync::atomic::Ordering::SeqCst) {
                if let Some(id) = runtime.state.layout.focused_id() {
                    shell_events.push(ShellEvent::CloseWindow(id));
                }
            }
            let mut pads: Option<spatiand_input::ControllerState> = None;

            let missing = if hmd.is_none() {
                Some(crate::waiting::Missing::Headset)
            } else {
                None
            };
            // The waiting screen is no room: nothing on it would say that the microphone is open.
            if missing.is_some() {
                dictation.no_room();
            }
            let two_handed: Option<spatiand_input::GestureDelta> = None;
            // A picture asked for from outside the room (the Mac's `kill -USR1`): the buddy's
            // kind, of the room with its menus put away.
            if super::screenshot_requested().swap(false, std::sync::atomic::Ordering::SeqCst) {
                shell_events.extend(shots.ask(&mut shell));
            }
            // A rig's (the Mac's `sp_screenshot`): the room as it stands, menus and all.
            if super::picture_requested().swap(false, std::sync::atomic::Ordering::SeqCst) {
                shots.ask_as_it_stands();
            }
            // The settings' Record row below, or a platform's own asking (the Mac's `sp_record`).
            let mut record_toggle = super::record::toggle_asked().swap(false, std::sync::atomic::Ordering::SeqCst);
            // "Show this window on the screen", chosen or chosen again.
            let mut screen_toggle = false;

            // --- input ---
            controller.poll(tracker.orientation());
            if let Some(devices) = super::audio_devices_changed() {
                shell.set_audio(&devices);
            }
            // An application's own menus, a level at a time as they are read: this Mac's own
            // windows' by the app, a host's Mac windows' by that host (`remote::menu`).
            match crate::remote::menu::said() {
                Some(crate::remote::menu::Said::Level { title, rows }) => {
                    shell.open_app_menu(&title, &rows);
                    // Over the window it is the menu of, not wherever the buddy happens to look.
                    let (yaw, pitch) = app_menu_at.unwrap_or_else(|| crate::window::facing(tracker.recentred_orientation()));
                    scene.anchor_menu_at(Mode::AppMenu, yaw, pitch);
                }
                Some(crate::remote::menu::Said::Done) => {
                    shell.close_app_menu();
                    scene.forget_anchor();
                }
                None => {}
            }
            // **A wheel, or two fingers on a trackpad, moves through an open menu** a row at a
            // time, as it scrolls a page anywhere else: the pointer alone reaches only the rows
            // in view (`input_map::wheel_in_menu`).
            if shell.menu_is_open() {
                crate::input_map::wheel_in_menu(&mut shell, &mut menu_wheel, controller.take_wheel().1, &mut shell_events);
            } else {
                menu_wheel = 0.0;
                menu_pad_was = None;
            }
            {
                let c = &controller;
                if missing.is_none() {
                    let pointing = c.state().right_pad.touched && !shell.menu_is_open();
                    for control in c.pressed() {
                        if pointing
                            && matches!(
                                control,
                                spatiand_input::Control::A
                                    | spatiand_input::Control::B
                                    | spatiand_input::Control::X
                            )
                            && !matches!(control, spatiand_input::Control::B)
                        {
                            continue;
                        }
                        if *control == spatiand_input::Control::B && calibration.is_some() {
                            match calibration.as_mut() {
                                Some(c) if c.is_finished() => calibration = None,
                                Some(c) => c.cancel(),
                                None => {}
                            }
                            continue;
                        }
                        if *control == spatiand_input::Control::B
                            && crate::compass::put_away(&mut compass, &mut tracker)
                        {
                            continue;
                        }
                        if let Some(intent) = intent_for(*control) {
                            if intent == spatiand_shell::Intent::ToggleSwitcher {
                                shell.set_windows(crate::remote::with_offered(runtime.state.open_windows()));
                            }
                            if let Some(event) = shell.handle(intent) {
                                shell_events.push(event);
                            }
                        }
                    }
                    let held = shell
                        .menu_is_open()
                        .then(|| {
                            crate::input_map::held_direction(c.state().buttons)
                                .or(controls.pad_held_direction())
                        })
                        .flatten();
                    if let Some(intent) = nav_repeat.tick(held, Instant::now()) {
                        if let Some(event) = shell.handle(intent) {
                            shell_events.push(event);
                        }
                    }
                    let input = *c.state();
                    let _two_handed = gesture.update(&input.left_pad, &input.right_pad);
                }
            }

            // A room app's own other windows put away while it is the room, as on the Deck
            // (a game's mirror, SpatiMesh's browser window behind a page's WebXR session).
            runtime.state.hide_vr_companions();
            runtime.state.settle_keyboard_focus();
            runtime.state.fit_screen_to_windows();

            // --- the controller layout ---
            {
                let focused = runtime
                    .state
                    .space
                    .elements()
                    .find(|w| runtime.state.layout.is_focused(w))
                    .cloned()
                    .or_else(|| crate::pointer::room_window(&runtime.state));
                let id = focused.as_ref().and_then(|w| runtime.state.layout.id_of(w));
                if id != controls_focus {
                    controls_focus = id;
                    match focused.as_ref() {
                        Some(window) => {
                            let key = crate::controls::app_key(
                                runtime.state.pid_of(window),
                                runtime.state.app_id_of(window).as_deref(),
                            );
                            let name = runtime
                                .state
                                .title_of(window)
                                .unwrap_or_else(|| "this application".into());
                            controls.focus(key, &name);
                        }
                        None => controls.focus(spatiand_mapper::AppKey::App(String::new()), "the desktop"),
                    }
                }
            }
            let mut deck_input = Some(*controller.state());
            let snapshot = controls.gather(deck_input.as_ref());
            super::pads::settle();
            // **A PlayStation pad's touchpad moves the pointer as a mouse does**: by how far the
            // thumb slides, held at the edge of the view, and it is the phone's pointer -- one
            // pointer, whichever moved it last. Absolute, the whole pad was the whole view, and
            // a millimetre of thumb was a degree. How far is one function on every platform
            // (`spatiand_input::touchpad`). After `gather`, so the layout still sees the phone
            // exactly as it is.
            let touch = controls.touchpad().filter(|t| t.touched || t.clicked);
            if let Some((dx, dy)) = pad_touch.frame(touch.as_ref()) {
                let (px, py) = controller.nudge(dx, dy);
                if let Some(state) = deck_input.as_mut() {
                    state.right_pad.x = px;
                    state.right_pad.y = py;
                    state.right_pad.touched = true;
                }
            }
            if let (Some(touch), Some(state)) = (touch, deck_input.as_mut()) {
                // Pressing the pad clicks where the pointer is, as the phone's tap does.
                state.right_pad.clicked |= touch.clicked;
                state.right_pad.touched = true;
            }
            // **The room reads the thumbs held still**, as on the Deck: the pointer, whether a
            // touchpad or the phone moves it, and the wheel. After `gather`, so a game's layout
            // reads the pads as they are.
            if let Some(state) = deck_input.as_mut() {
                let now = Instant::now();
                state.left_pad = steady_left.update(&state.left_pad, now);
                state.right_pad = steady_right.update(&state.right_pad, now);
            }
            // **A finger sliding on the touch area turns an open menu's list**, a row for every
            // step of travel, up revealing what is below, as the Deck's left thumb turns it: the
            // same filtered travel a page is scrolled by (`PadScroll`), the same rows
            // (`MenuWheel`, `input_map::turn_menu`). A flick carries the list on by itself and
            // slows, as a phone's list does, and a finger landing on it stops it. The pointer
            // alone could reach only the rows in view. (A Mac's left pad is never touched: its
            // wheel turns menus above.)
            if shell.menu_is_open() && missing.is_none() {
                let pad = deck_input.map(|p| p.left_pad).unwrap_or_default();
                let scroll = menu_pad.update(&pad);
                let steps = menu_turn.update(scroll, &pad, Instant::now());
                if crate::input_map::turn_menu(&mut shell, &mut menu_turn, steps, &mut shell_events) && steps.by_hand {
                    controller.pulse(spatiand_input::HapticPad::Left, spatiand_input::Feel::Tick);
                }
            } else {
                menu_pad.forget();
                menu_turn.forget();
            }
            let measuring = calibration.is_some() || compass.is_some();
            let layout_resting = shell.menu_is_open() || missing.is_some() || measuring;
            let delivery = controls.step(&snapshot, layout_resting);
            let focused_app_id = runtime
                .state
                .space
                .elements()
                .find(|w| runtime.state.layout.is_focused(w))
                .cloned()
                .or_else(|| crate::pointer::room_window(&runtime.state))
                .and_then(|w| runtime.state.app_id_of(&w));
            remotes.pad(focused_app_id.as_deref(), pad_state(&controls.report()));
            // The motors are the pad's; the app plays what is asked for on it.
            if let Some((strong, weak)) = controls.rumble().or_else(|| remotes.rumble()) {
                super::pads::set_rumble(strong, weak);
            }
            for (fired, intent) in [
                (delivery.guide, spatiand_shell::Intent::ToggleHud),
                (delivery.guide_held, spatiand_shell::Intent::ToggleLauncher),
            ] {
                if fired {
                    if let Some(event) = shell.handle(intent) {
                        shell_events.push(event);
                    }
                }
            }
            if shell.menu_is_open() && !measuring {
                for control in &delivery.menu_presses {
                    if let Some(event) = intent_for(*control).and_then(|i| shell.handle(i)) {
                        shell_events.push(event);
                    }
                }
            }
            // What a layout's Spatiand actions ask of the room (`controls::command_effect`, the
            // same table in every room loop).
            for command in &delivery.commands {
                use crate::controls::Effect;
                let intent = match crate::controls::command_effect(*command, runtime.state.layout.focused_id()) {
                    Effect::Intent(intent) => Some(intent),
                    Effect::Event(event) => {
                        shell_events.push(event);
                        None
                    }
                    Effect::Keyboard => {
                        keyboard.open = !keyboard.open;
                        None
                    }
                    Effect::Screenshot => {
                        // A picture of the room, not of the menu that happened to be up: the
                        // menu is put away, and the picture taken once it has gone.
                        shell_events.extend(shots.ask(&mut shell));
                        None
                    }
                    // The list is filled first: the shell opens it only with something in it.
                    Effect::Switcher => {
                        shell.set_windows(crate::remote::with_offered(runtime.state.open_windows()));
                        Some(spatiand_shell::Intent::ToggleSwitcher)
                    }
                    Effect::Dictate => {
                        dictation.press(&runtime.state, shell.wants_text());
                        None
                    }
                    Effect::Nothing => None,
                };
                if let Some(event) = intent.and_then(|i| shell.handle(i)) {
                    shell_events.push(event);
                }
            }
            for (code, pressed) in &delivery.keys {
                let turn = |key| mixer.send(crate::volume_keys::Change::Key(key));
                if volume_repeat.take(*code, *pressed, Instant::now(), turn) {
                    continue;
                }
                let now = started.elapsed().as_millis() as u32;
                send_key_state(&mut runtime.state, *code, *pressed, now);
            }
            if let Some(key) = volume_repeat.due(Instant::now()) {
                mixer.send(crate::volume_keys::Change::Key(key));
            }
            if let Some(input) = deck_input {
                // A menu that wants text is the exception to "a menu takes the pads", as on the
                // Deck: the pointer is how the keyboard under it is typed on, and without it there
                // was nothing to aim with (adding a computer, littleotter 2026-11-09).
                if !shell.menu_is_open() || shell.wants_text() {
                    pads = Some(input);
                }
            }

            // --- what was typed on the phone ---
            //
            // Keys go to whatever has focus, as a keyboard's do on the Deck; while the shell is
            // asking for text -- a computer's address -- they are that text instead.
            for typed in controller.take_keys() {
                let now = started.elapsed().as_millis() as u32;
                if shell.wants_text() {
                    match typed {
                        Typed::Char(c) if c == '\n' => typed_event = typed_event.or(shell.type_enter()),
                        Typed::Char(c) => shell.type_text(&c.to_string()),
                        // A keyboard's keys -- a Mac's, or one on the phone -- as the Deck's:
                        // letters, Backspace, Enter, and Escape to leave (input_map).
                        Typed::Key { code, pressed } => {
                            // (Not taken: a key let go of that went down in a window.)
                            if !menu_keys.text(&mut shell, code, pressed, &mut pointed_events) {
                                send_key_state(&mut runtime.state, code, pressed, now);
                            }
                        }
                    }
                    continue;
                }
                // A menu that is open has the keys: arrows, Enter, Escape, and in the launcher
                // the letters that narrow it.
                match typed {
                    Typed::Key { code, pressed } if menu_keys.key(&mut shell, code, pressed, &mut pointed_events) => continue,
                    Typed::Char(c) if shell.searches() => {
                        shell.type_query(&c.to_string());
                        continue;
                    }
                    _ => {}
                }
                match typed {
                    Typed::Key { code, pressed } => send_key_state(&mut runtime.state, code, pressed, now),
                    Typed::Char(c) => {
                        if let Some((code, shift)) = super::keys::from_char(c) {
                            send_stroke(
                                &mut runtime.state,
                                spatiand_shell::keyboard::Stroke {
                                    code,
                                    shift,
                                    ctrl: false,
                                    alt: false,
                                },
                                now,
                            );
                        }
                    }
                }
            }

            force_close.tick(
                &mut runtime.state,
                &shell,
                &remotes,
                menu_keys.y_held()
                    || (missing.is_none() && controller.state().buttons.is_down(spatiand_input::Control::Y))
                    || controls.pad_holds(spatiand_input::Control::Y),
            );

            shell_events.extend(typed_event.take());
            // This machine's own applications, when their list has changed: the phone's arrive
            // after the session has started, and again whenever one is installed or removed.
            if let Some(apps) = super::local_apps_changed() {
                shell.set_apps(apps);
            }
            remotes.tick(&mut runtime.display_handle, &mut prefs, &mut shell);
            runtime.state.quiet_hosts = remotes.quiet();
            crate::clipboard::exchange(&mut remotes, &mut runtime.state);
            crate::remote::open_links(&remotes, &mut runtime.state);
            // The Bluetooth page kept filled while it is open. Adding a device opens the system's
            // own page itself (System Settings' pane, Android's Bluetooth page), so there is no
            // wizard to start here.
            if let Some(command) = bluetooth.tick(&mut shell) {
                log::warn!("no way to launch a pairing wizard here: {command}");
            }
            // hemera's answer to the AI card, once it has come.
            ai_card.tick(&mut shell);
            if shell.wants_text() && !keyboard.open {
                keyboard.open = true;
                keyboard_for_shell = true;
            } else if !shell.wants_text() && keyboard_for_shell {
                keyboard.open = false;
                keyboard_for_shell = false;
            }

            for event in shell_events {
                match event {
                    ShellEvent::LaunchRemote { host, app } => remotes.launch(&host, &app),
                    ShellEvent::PairHost { address, code } => remotes.pair(address, code),
                    ShellEvent::CancelPairing => remotes.cancel(),
                    ShellEvent::ForgetHost(address) => remotes.forget(&address, &mut prefs),
                    ShellEvent::Bluetooth(action) => {
                        bluetooth.act(action);
                    }
                    ShellEvent::Ai(action) => ai_card.act(action, &mut shell),
                    ShellEvent::ModeChanged(mode) => {
                        if mode == Mode::Launcher {
                            // As on the Deck: what has come since is there (SpatiMesh's
                            // Chromium, once the app has unpacked it).
                            crate::own::adopt(&mut shell);
                        }
                        if mode == Mode::World {
                            scene.forget_anchor();
                        } else {
                            scene.anchor_menu(mode, tracker.recentred_orientation());
                        }
                    }
                    ShellEvent::Launch(app) => super::launch_local(&app),
                    ShellEvent::LaunchOwn(app) => {
                        let token = runtime.state.launch_token(&app);
                        crate::own::launch(&app, &runtime.state.socket_name, &token)
                    }
                    ShellEvent::ChooseEnvironment(choice) => {
                        environments.select(choice);
                        sky_loader.load(&environments);
                    }
                    ShellEvent::ListDirectory(name) => {
                        if let Some(name) = name {
                            browser.enter(&name);
                        }
                        shell.show_directory(browser.label(), browser.entries());
                    }
                    ShellEvent::AddEnvironment(name) => {
                        let path = browser.resolve(&name);
                        let choice = environments.add(&path);
                        environments.select(choice);
                        sky_loader.load(&environments);
                    }
                    ShellEvent::FocusWindow(id) => {
                        // A window a host is offering, not one of the room's: asked for there.
                        if remotes.show_offered(id) {
                            continue;
                        }
                        let window = runtime
                            .state
                            .space
                            .elements()
                            .find(|w| runtime.state.layout.id_of(w) == Some(id))
                            .cloned();
                        if let Some(window) = window {
                            // A pinned window has no place in the room to be brought from.
                            let in_room = !runtime.state.layout.is_pinned(&window);
                            if let Some(placement) =
                                runtime.state.layout.get(&window).filter(|_| in_room)
                            {
                                let placement =
                                    crate::window::brought_here(placement, tracker.recentred_orientation());
                                runtime.state.layout.set(&window, placement);
                            }
                            runtime.state.show_window(&window);
                            runtime.state.focus_window(&window);
                        }
                    }
                    ShellEvent::CloseWindow(id) => {
                        let window = runtime
                            .state
                            .space
                            .elements()
                            .find(|w| runtime.state.layout.id_of(w) == Some(id))
                            .cloned();
                        if let Some(window) = window {
                            log::info!("closing {}", runtime.state.display_title(&window));
                            runtime.state.close_window(&window);
                        }
                    }
                    // A row of a window's own menu.
                    ShellEvent::Window { id, action } => window_tools.act(&mut runtime.state, id, action),
                    // Pinning moves a window from the room to the corner of the view, or back,
                    // and changes nothing about it running. The list stays open, refreshed.
                    ShellEvent::PinWindow { id, pinned } => {
                        let window = runtime
                            .state
                            .space
                            .elements()
                            .find(|w| runtime.state.layout.id_of(w) == Some(id))
                            .cloned();
                        if let Some(window) = window {
                            runtime.state.pin_window(&window, pinned);
                            shell.refresh_windows(crate::remote::with_offered(runtime.state.open_windows()));
                        }
                    }
                    // Hiding keeps the application running and its sound going; it only stops
                    // being drawn or pointed at. The list stays open, refreshed in place.
                    ShellEvent::HideWindow { id, hidden } => {
                        let window = runtime
                            .state
                            .space
                            .elements()
                            .find(|w| runtime.state.layout.id_of(w) == Some(id))
                            .cloned();
                        if let Some(window) = window {
                            log::info!(
                                "{} {}",
                                if hidden { "hiding" } else { "showing" },
                                runtime.state.display_title(&window)
                            );
                            if hidden {
                                runtime.state.hide_window(&window);
                            } else {
                                runtime.state.show_window(&window);
                            }
                            shell.refresh_windows(crate::remote::with_offered(runtime.state.open_windows()));
                        }
                    }
                    ShellEvent::Controller(intent) => {
                        use spatiand_mapper::editor::Input;
                        use spatiand_shell::grid::Direction;
                        let input = match intent {
                            spatiand_shell::ControllerIntent::Navigate(Direction::Up) => Input::Up,
                            spatiand_shell::ControllerIntent::Navigate(Direction::Down) => Input::Down,
                            spatiand_shell::ControllerIntent::Navigate(Direction::Left) => Input::Left,
                            spatiand_shell::ControllerIntent::Navigate(Direction::Right) => Input::Right,
                            spatiand_shell::ControllerIntent::Accept => Input::Accept,
                            spatiand_shell::ControllerIntent::Back => Input::Back,
                        };
                        if !controls.editor_input(input) && shell.close_controller().is_some() {
                            scene.forget_anchor();
                        }
                    }
                    ShellEvent::Hud(action) => match action {
                        HudAction::Recentre => {
                            let anchor = runtime
                                .state
                                .layout
                                .focused_placement()
                                .map(|p| (p.yaw, p.pitch))
                                .unwrap_or_else(|| {
                                    let e = tracker.euler_degrees();
                                    (e.yaw.to_radians(), e.pitch.to_radians())
                                });
                            tracker.recenter();
                            // The view goes to the new forward at once, as on the Deck.
                            steady_view.reset();
                            runtime.state.layout.rotate_all(-anchor.0, -anchor.1);
                            crate::xr::rotate_sky_anchor(&mut runtime.state, -anchor.0);
                            // And the phone aims where the head now faces, from the next frame.
                            controller.reaim();
                            log::info!("recentred; brought the room round by {:.0} deg", (-anchor.0).to_degrees());
                        }
                        HudAction::Calibrate => {
                            log::info!("restarting axis calibration from the HUD");
                            crate::compass::put_away(&mut compass, &mut tracker);
                            calibration = Some(Calibration::new());
                        }
                        HudAction::MeasureCompass => {
                            calibration = None;
                            compass = Some(Compass::new(&tracker));
                            // Whoever chose the row need not be told where it is.
                            if let Some(h) = hmd.as_ref() {
                                prefs.tell_compass(&h.info().name);
                            }
                        }
                        HudAction::OpenEnvironments => {
                            environments.refresh();
                            shell.set_environments(environments.entries(), environments.choice());
                        }
                        // The row has closed the card, which is still leaving: the picture
                        // is taken from the first frame without it (`crate::shot`).
                        HudAction::Screenshot => pointed_events.extend(shots.ask(&mut shell)),
                        HudAction::Record => record_toggle = true,
                        HudAction::ShowOnScreen => screen_toggle = true,
                        HudAction::PipCorner => {
                            crate::pip::next_corner(&mut runtime.state, &mut prefs, &mut shell)
                        }
                        HudAction::PipSize => {
                            crate::pip::toggle_size(&mut runtime.state, &mut prefs, &mut shell)
                        }
                        HudAction::Look => shell.set_look(prefs.next_look()),
                        HudAction::Steadiness => {
                            steady_view.set_level(prefs.next_steadiness());
                            shell.set_steadiness(steady_view.level().index());
                            pointers.set_steadiness(steady_view.level());
                        }
                        HudAction::OpenSwitcher => shell.set_windows(crate::remote::with_offered(runtime.state.open_windows())),
                        HudAction::ControllerLayout => controls.open_editor(),
                        HudAction::ToggleKeyboard => {
                            keyboard.open = !keyboard.open;
                            log::info!("keyboard {}", if keyboard.open { "shown" } else { "hidden" });
                        }
                        HudAction::OpenHosts | HudAction::OpenPinned | HudAction::OpenLookAndFeel => {}
                        // As on the Deck: the settings as kept, and hemera asked.
                        HudAction::OpenAi => ai_card.open(&mut shell),
                        HudAction::OpenAudio => super::audio_devices_wanted(),
                        HudAction::ChooseAudio(index) => super::audio_device_chosen(index),
                        HudAction::ChooseAppMenu(index) => crate::remote::menu::chosen(index),
                        HudAction::AppMenuBack => crate::remote::menu::back(),
                        // The page has opened: asked now rather than at the tick, as on the Deck.
                        HudAction::OpenBluetooth => {
                            bluetooth.refresh();
                        }
                        HudAction::ReturnToDesktop => super::return_to_desktop(),
                        HudAction::OpenSystemSettings(panel) => super::system_settings(panel),
                        HudAction::Dismiss => {}
                    },
                }
            }

            // --- the glasses ---
            let stall = last_poll_attempt.elapsed();
            if stall > POLL_STALL_FORGIVENESS {
                last_imu = (last_imu + stall).min(Instant::now());
            }
            last_poll_attempt = Instant::now();
            if hmd.is_some() && last_imu.elapsed() >= IMU_SILENCE_TIMEOUT {
                log::warn!("no IMU samples for {IMU_SILENCE_TIMEOUT:?}; letting the glasses go until they are plugged in again");
                hmd = None;
                *shared.status.lock().unwrap() = "the glasses went quiet; unplug and replug them".into();
                break;
            }
            sensor_memory.tick(&tracker, &mut wear);
            let mut lost = false;
            if let Some(x) = hmd.as_mut() {
                while let Ok(Some(event)) = x.poll(Duration::ZERO) {
                    match event {
                        HmdEvent::Imu(sample) => {
                            last_imu = Instant::now();
                            if let Some(c) = calibration.as_mut() {
                                c.feed(&sample);
                            }
                            tracker.integrate(&sample);
                            dictation.glasses(wear.sample(&sample));
                            controls.glasses_gyro(tracker.axes().apply(sample.gyro) - tracker.gyro_bias());
                        }
                        HmdEvent::Button { button, pressed: true } => match button {
                            spatiand_hmd::HmdButton::BrightnessUp => controls.glasses_button(true),
                            spatiand_hmd::HmdButton::BrightnessDown => controls.glasses_button(false),
                            spatiand_hmd::HmdButton::Unknown(_) => {}
                        },
                        HmdEvent::Disconnected => {
                            log::warn!("headset disconnected");
                            lost = true;
                            break;
                        }
                        HmdEvent::Worn(worn) => dictation.glasses(wear.sensor(worn)),
                        _ => {}
                    }
                }
            }
            if lost {
                hmd = None;
                *shared.status.lock().unwrap() = "the glasses were unplugged".into();
                break;
            }
            if let Some(c) = calibration.as_mut() {
                c.tick();
                if c.is_finished() {
                    if let Some(map) = c.result() {
                        let known = hmd
                            .as_ref()
                            .and_then(|h| h.info().sensor_axes)
                            .and_then(AxisMap::from_mounting);
                        match known {
                            Some(known) if known != map => log::warn!(
                                "calibration measured {} but these glasses are built {}; keeping the hardware answer",
                                map.summary(),
                                known.summary()
                            ),
                            Some(_) => log::info!("calibration agrees with the hardware: {}", map.summary()),
                            None => {
                                log::info!("adopting measured axes: {}", map.summary());
                                tracker.set_axes(map);
                                if let Some(h) = hmd.as_ref() {
                                    sensor_memory.restore(&h.info().name, &mut tracker);
                                }
                            }
                        }
                    }
                    if matches!(c.stage(), crate::calib::Stage::Done | crate::calib::Stage::Cancelled) {
                        calibration = None;
                    }
                }
            }
            if compass.as_mut().is_some_and(|c| !c.tick(&mut tracker, hmd.is_some())) {
                compass = None;
            }

            // Where new windows open (held while a finger is wanted on the Mac), and one that
            // opened out of view said on a card, as on the Deck.
            runtime.state.aim_new_windows(
                tracker.euler_degrees().yaw.to_radians(),
                crate::window::facing(tracker.recentred_orientation()).1,
                (stereo.h_fov_deg, stereo.v_fov_deg()),
            );

            // Two frames ahead: this one through Android's compositor on its next tick, then
            // scanout -- the Beam Pro's latency, measured as smoothest.
            let orientation = tracker.predicted_orientation(super::PREDICT_AHEAD_S, spatiand_track::DEFAULT_PREDICTION_MAX_DEGREES);
            // Held still while the head only sways, and let go of as it turns, at the buddy's
            // steadiness, as on the Deck: see `spatiand_track::SteadyView`. Before the head-locked
            // windows are placed, so they stay where they are in the view drawn.
            let orientation = steady_view.filter(orientation);
            {
                let view_yaw = crate::window::facing(orientation).0;
                let locked: Vec<smithay::desktop::Window> = runtime
                    .state
                    .space
                    .elements()
                    .filter(|w| {
                        use smithay::wayland::seat::WaylandFocus;
                        w.wl_surface()
                            .map(|s| crate::xr::state_of(&s).layer == crate::xr::Layer::HeadLocked)
                            .unwrap_or(false)
                    })
                    .cloned()
                    .collect();
                for window in locked {
                    if let Some(mut placement) = runtime.state.layout.get(&window) {
                        placement.yaw = view_yaw;
                        placement.pitch = 0.0;
                        runtime.state.layout.set(&window, placement);
                    }
                }
            }

            {
                let dt = last_tick.elapsed();
                last_tick = Instant::now();
                runtime.state.attention.tick(hmd.is_some(), dt);
            }
            crate::window::apply_resize_anchors(&mut runtime.state);
            pointers.hold_edge(&mut runtime.state);

            crate::pose::answer(&mut runtime.state, hmd.is_some(), stereo.per_eye, &mut pose_channel, &mut pose_waiting);
            let sample = crate::pose::now_ns();
            let slot = crate::pose::wire_slot(orientation, DVec3::ZERO, &stereo, sample, sample + frame_ns);
            if let Some(channel) = pose_channel.as_mut() {
                channel.write_slot(slot);
            }
            // (The headset that stands in for glasses is on nobody's head.)
            remotes.glasses(hmd.is_some() && !null_stands_in);
            if hmd.is_some() {
                remotes.viewport(&slot, (stereo.per_eye.0 * 2, stereo.per_eye.1));
            }
            let prompt = match (&calibration, &compass) {
                (Some(c), _) => Some(c.prompt()),
                (None, c) => c.as_ref().map(Compass::prompt),
            };
            let prompt_text = match prompt {
                _ if missing.is_some() => crate::waiting::message(
                    missing.unwrap_or(crate::waiting::Missing::Headset),
                    had_headset,
                    super::PLUG_HINT.into(),
                    crate::low_battery::last(),
                ),
                Some(p) => format!("{}\n\n{}\n\n{}", p.heading, p.body, p.status),
                None => String::new(),
            };
            let waiting = missing.is_some();

            let ppd = TextRenderer::px_per_degree(stereo.per_eye.0, stereo.h_fov_deg);
            if prompt_text.is_empty() {
                if let Some((id, _)) = panel.take() {
                    renderer.with_context(|gl| unsafe { gl.DeleteTextures(1, &id) })?;
                }
                last_prompt.clear();
            } else if prompt_text != last_prompt {
                last_prompt = prompt_text.clone();
                let image = text.render(&prompt_text, ppd * 1.6, stereo.per_eye.0.saturating_sub(120).max(64), [235, 240, 255, 255]);
                let old = panel.take();
                panel = Some(renderer.with_context(|gl| unsafe {
                    if let Some((id, _)) = old {
                        gl.DeleteTextures(1, &id);
                    }
                    (upload_rgba(gl, &image), image.width as f32 / image.height.max(1) as f32)
                })?);
            }

            if let Some(image) = sky_loader.take() {
                renderer.with_context(|gl| unsafe { scene.set_sky(gl, &image) })?;
                log::info!("environment now {}", environments.describe());
            }
            // The reading the status line takes is watched for a low battery, as on the Deck
            // (`crate::low_battery`).
            if last_status_update.elapsed() >= Duration::from_secs(1) || status_text.is_empty() {
                status_text = crate::status::line_with(crate::low_battery::look());
                last_status_update = Instant::now();
                let worn = hmd.as_ref().filter(|_| missing.is_none()).map(|h| h.info().name.as_str());
                crate::compass::offer(&tracker, worn, &mut prefs, &mut shell);
                compass_shown = crate::compass::shown(&tracker, hmd.as_ref().map(|h| h.info().name.as_str()));
            }
            let low = crate::low_battery::is_low(crate::low_battery::last());
            let status_shown = crate::status::with_marks(&status_text, crate::assist::microphone_in_use(), compass_shown);
            scene.sync_status(&mut renderer, &mut text, &status_shown, low, ppd)?;
            // The volume, while a change of it is on show (`crate::volume_shown`): told by the
            // phone's Java side, or the Mac's listeners.
            scene.sync_volume(&mut renderer, &mut text, crate::volume_shown::shown(), ppd)?;
            // Dictation's card first (a terminal's text waiting to be typed, or that the room is
            // listening), then this machine's own notification, or failing one, a host's.
            // SpatiKey's first while a finger is wanted on the Mac (this Mac's own asking too, in
            // its room): someone is to touch its sensor now. The card it covers is back as it was
            // when it goes.
            let said = crate::spatikey::notice();
            let said = if said.is_empty() { dictation.notice() } else { said };
            let said = if said.is_empty() { crate::assist::notice() } else { said };
            // Where a window opened out of view, as on the Deck.
            let said = if said.is_empty() { crate::window::opened_notice() } else { said };
            // An application dropped into the room, offered for installing, as on the Deck
            // (`crate::install`).
            let said = if said.is_empty() { crate::install::notice() } else { said };
            // An application that stopped as it started, as on the Deck.
            let said = if said.is_empty() { spatiand_platform::ended_at_once() } else { said };
            let said = if said.is_empty() { super::notice() } else { said };
            let said = if said.is_empty() { crate::remote::host_notice() } else { said };
            scene.sync_notice(&mut renderer, &mut text, &said, ppd)?;
            if crate::install::take_changed() {
                crate::own::adopt(&mut shell);
            }
            keyboard.dictating = dictation.look();
            // Its output stays awake while there is a keyboard that clicks, as on the Deck.
            clicks.wanted(keyboard.click && keyboard.open);
            if keyboard.open {
                scene.sync_keyboard(&mut renderer, &mut text, &keyboard, ppd)?;
                keyboard_struck.retain(|(_, when)| when.elapsed() < PRESS_SHOWN);
                for key in &keyboard_hover {
                    scene.sync_key_cap(&mut renderer, &mut text, &keyboard, key, crate::keyboard_face::Lift::Hover)?;
                }
                for (key, _) in &keyboard_struck {
                    scene.sync_key_cap(&mut renderer, &mut text, &keyboard, key, crate::keyboard_face::Lift::Press)?;
                }
            }
            scene.sync_apps(&mut renderer, &mut text, &shell, keyboard.open, ppd)?;
            if shell.mode() != Mode::Controller && controls.editor_open() {
                controls.close_editor();
            }
            let editor_view = if shell.mode() == Mode::Controller { controls.editor_view() } else { None };
            if shell.mode() == Mode::Controller && editor_view.is_none() && shell.close_controller().is_some() {
                scene.forget_anchor();
            }
            scene.set_compact_card(editor_view.is_some());
            let menu_model = match editor_view.as_ref() {
                Some(view) => Some(crate::menu::from_editor(view)),
                None => crate::menu::model(&shell),
            };
            scene.sync_menu(&mut renderer, &mut text, menu_model.as_ref(), ppd, (stereo.h_fov_deg, stereo.v_fov_deg()))?;
            scene.sync_diagram(
                &mut renderer,
                &mut text,
                editor_view.as_ref().map(|v| v.callouts.as_slice()).unwrap_or(&[]),
            )?;
            scene.sync_radial(&mut renderer, &mut text, delivery.radial.as_ref(), ppd)?;

            // **The display's refresh is waited for here, before the clients are read**, as the
            // Deck reads them when its last page flip has completed (backend_drm.rs, which reads
            // them every 4 ms while the flip is pending). What a client commits while the room
            // waits is then in this frame, and its frame callback goes out when this frame is
            // presented. Left to the driver, the wait came later, inside this frame's first draw
            // into the glasses' window -- on Android that is where the next buffer is handed out,
            // about 13.5 ms of each frame on the Beam Pro, while the swap itself took under one --
            // so the clients were read some 15 ms before the refresh. A window whose frame arrived
            // after that was shown a frame late and was told a frame late to draw the next:
            // SpatiMesh's Chromium, which commits the moment its callback comes, made it only when
            // it won a race of a third of a millisecond, and a 60 fps film in it dropped one frame
            // in thirteen (2026-11-17). Read only once a frame, after the swap, as at first, a
            // window that takes most of a frame to draw was shown every other frame, at 30 fps.
            if let Some(output) = glasses.as_mut() {
                super::egl::wait_for_refresh(&mut renderer, &mut output.surface, (w, h));
            }
            display.dispatch_clients(&mut runtime.state)?;
            display.flush_clients()?;

            crate::dmabuf::settle(&mut runtime.state, &mut renderer);
            // Nothing a client's GPU has not finished is drawn: the room's GPU waits for it.
            #[cfg(target_os = "android")]
            super::explicit_sync::wait_for_clients(&mut renderer);
            let sky_from_client = crate::scene::sky_surface(&mut renderer, &runtime.state);
            scene.set_sky_override(sky_from_client);
            let projection = crate::scene::projection_surface(&mut renderer, &runtime.state, crate::pose::eye_fovs(&stereo));
            scene.set_projection(projection);
            pointers.set_room(crate::pointer::room(&runtime.state, orientation, crate::pose::eye_fovs(&stereo)[0]));
            // Where pinned windows go is worked out from this frame's head, inside the collect.
            runtime.state.pip_head = Some((orientation, crate::pip::view_of(&stereo)));
            let mut windows = crate::scene::collect_windows(&mut renderer, &runtime.state);
            // What is being dragged between windows, and the picture it came with.
            let dragged = runtime.state.dragging.then(|| crate::scene::dragged_picture(&mut renderer, &runtime.state));
            scene.set_pointer_shape(crate::scene::pointer_shape(&mut renderer, &runtime.state, &pointers));
            let dragged_at = pointers.last_aim;
            // A window that has just shown its first picture is given its size in the room,
            // where the platform has a view on that: a Mac's own windows.
            super::size_new_windows(&mut runtime.state, &mut windows);
            for quad in windows.iter_mut() {
                let title = runtime.state.display_title(&quad.window);
                quad.title = scene.title_texture(&mut renderer, &mut text, &title, ppd);
                if let Some(app_id) = runtime.state.app_id_of(&quad.window) {
                    quad.icon = scene.window_icon(&mut renderer, &app_id);
                }
            }
            // What the assistant points out, its words made a picture.
            scene.sync_mark(&mut renderer, &mut text, ppd);

            // (And when a host offers a window or stops offering one, as on the Deck.)
            let offered_changed = crate::remote::offered_changed();
            if shell.mode() == Mode::Switcher
                && (offered_changed || !(runtime.state.arrived_windows.is_empty() && runtime.state.departed_windows.is_empty()))
            {
                shell.refresh_windows(crate::remote::with_offered(runtime.state.open_windows()));
            }
            crate::audio::place_window_sounds(&mut runtime.state, &mut spatial_audio, &mut awaiting_app_id);

            // Where every window's sound is, now, and what it is doing. The head has moved
            // since the last frame even if nothing else has, so the aim is unconditional --
            // and cheap when the answer has not changed, because the renderer only fetches
            // new filters once a direction has moved further than anyone can hear.
            if spatial_audio.is_on() {
                // The head the picture is drawn from: recentred. A recentre turns the view by
                // the head's yaw as well as bringing the windows round, so the raw head is off
                // from the room by however far it was turned when the buddy recentred, and
                // every window's sound was heard that far round from its picture.
                let head = tracker.recentred_orientation();
                // A test with no head to turn: SPATIAND_TEST_TURN turns the one the sound is
                // placed for, a sixth of a circle left, back, right, back, four seconds each,
                // and says once a second how loud each ear is. A window straight ahead must be
                // heard to cross from one ear to the other.
                let head = match test_turn.as_mut() {
                    Some(turn) => turn.head(head),
                    None => head,
                };
                // Every window that could be what an app's sound is coming from -- including
                // the one that has become the room, which has no quad to be found among and
                // so was silently left out of this for as long as environments have existed.
                // Its sound stopped being pointed the moment it took the room, which meant it
                // stopped counter-rotating with the head as well.
                let mut sources: Vec<crate::audio::Source> = Vec::new();
                for window in runtime.state.space.elements() {
                    use smithay::wayland::seat::WaylandFocus;
                    let (Some(id), Some(surface)) =
                        (runtime.state.layout.id_of(window), window.wl_surface())
                    else {
                        continue;
                    };
                    let xr = crate::xr::state_of(&surface);
                    let kind = if xr.is_environment() {
                        crate::audio::Kind::Environment {
                            yaw: xr.sky_yaw_urad() as f64 * 1e-6,
                        }
                    } else if runtime.state.layout.is_pinned(&crate::embed::heard_from(&runtime.state, window)) {
                        crate::audio::Kind::glass(head)
                    } else if let Some(placement) = runtime.state.layout.get(&crate::embed::heard_from(&runtime.state, window)) {
                        // The inside of another window's place is heard from that window.
                        crate::audio::Kind::Window(placement)
                    } else {
                        continue;
                    };
                    // The window's own picture, which is what decides whose sound this is;
                    // see `audio::Source::rank`.
                    let pixels = smithay::backend::renderer::utils::with_renderer_surface_state(
                        &surface,
                        |s| s.surface_size(),
                    )
                    .flatten()
                    .map(|size| (size.w.max(0) as u32, size.h.max(0) as u32))
                    .unwrap_or((0, 0));
                    sources.push(crate::audio::Source {
                        window: id,
                        pixels,
                        kind,
                        focused: runtime.state.layout.is_focused(window),
                        launcher: crate::audio::is_launcher(runtime.state.app_id_of(window).as_deref()),
                        marked: crate::audio::says_it_plays(runtime.state.title_of(window).as_deref()),
                        held: false,
                    });
                }
                // The assistant's voice, from its figure.
                if let Some(at) = scene.avatar_position() {
                    spatial_audio.adopt_keyed(crate::audio::Audio::VOICE, "own:spatipal-voice", spatiand_audio::server::Width::Stereo);
                    sources.push(crate::audio::Audio::voice_source(at));
                }
                spatial_audio.aim_all(&sources, head);
                crate::audio::say_where_sounds_go(&mut spatial_audio);
                for quad in windows.iter_mut() {
                    let Some(id) = runtime.state.layout.id_of(&quad.window) else {
                        continue;
                    };
                    // A window only grows a speaker once it has actually made a sound, and
                    // keeps it from then on: one that vanished between tracks would be a
                    // control that moved out from under a thumb reaching for it.
                    if let Some(status) = spatial_audio.status(id) {
                        let ever = quad.sound.is_some() || status.sounding.is_some();
                        quad.sound = ever.then_some(crate::scene::WindowSound {
                            muted: status.muted,
                            sounding: status.sounding,
                            peak: status.peak,
                            gain: status.gain,
                        });
                    }
                }
            }
            // Also with spatial audio off, where no window has a sink and all is heard as it comes.
            crate::heard::been_round();

            // For looking at the speaker's knob without a sound to make one: every window is
            // given a speaker at this volume, as though pointed at.
            if let Some(gain) = std::env::var("SPATIAND_TEST_KNOB").ok().and_then(|v| v.parse::<f32>().ok()) {
                for quad in windows.iter_mut() {
                    quad.sound = Some(crate::scene::WindowSound { muted: false, sounding: None, peak: 0.0, gain });
                    quad.mute_hot = true;
                }
            }

            // --- pointing and clicking ---
            let time_ms = started.elapsed().as_millis() as u32;
            let origin = eye_centre(orientation, &stereo);
            // **An open menu of the room's own is modal**: the pointer leaves the window it was
            // on and no window hears it until the menu has closed, in every room loop alike
            // (`PointerState::menu`). On the Mac that is also what makes a two-finger scroll the
            // menu's and not the Mac window's behind it.
            pointers.menu(&mut runtime.state, shell.menu_is_open(), &windows, time_ms);
            // A button that went down in the room keeps the pointer there: no window is aimed at
            // until it is let go. See `Pointers::held_by_room`.
            let past_windows = pointers.held_by_room();
            let aim_of = |pad: &spatiand_input::Pad| -> Option<Aim> {
                pad.touched.then(|| {
                    pointer::aim(
                        ray_from_pad(pad.x, pad.y, orientation, origin, &pointer_config),
                        if past_windows { &[] } else { &windows[..] },
                    )
                })
            };
            let mut right_aim = pads.as_ref().and_then(|p| aim_of(&p.right_pad));
            // On the Mac the pointer is the mouse's or the trackpad's unless a pad's touchpad is
            // moving it: a pointer held where its button went down is then let go by the hand's
            // own movement far sooner than by the head's. See `pointer::press_hold`.
            pointers.aimed_by_mouse(
                (cfg!(target_os = "macos") && touch.is_none() && right_aim.is_some()).then_some(orientation),
            );
            // The phone's touch area is a wheel and not a second pointer: where a thumb rests on
            // it says nothing about where in the room it means.
            let _left_aim: Option<Aim> = None;

            // A press chooses the row the pointer rested on before pressing moved it, as a press
            // on a window does (`press_hold`), as on the Deck.
            // (Or another pad's right trigger.)
            let menu_pressing = delivery.menu_click || (deck_input.is_some_and(|p| p.right_pad.clicked) && !menu_click_was);
            // **The on-screen keyboard is the pointer's too while the launcher is open**, where
            // its letters narrow the bubbles as a real keyboard's do (`Scene::menu_pointed`): a
            // ray on it is on it, but for a bubble drawn over it, as on the Deck.
            let menu_aim = (shell.menu_is_open() && !shell.wants_text())
                .then_some(deck_input.as_ref())
                .flatten()
                .filter(|p| p.right_pad.touched)
                .map(|p| {
                    let ray = pointers.menu_ray(
                        ray_from_pad(p.right_pad.x, p.right_pad.y, orientation, origin, &pointer_config),
                        menu_pressing,
                        time_ms,
                    );
                    let crate::scene::MenuPointed { on_keys, target } =
                        scene.menu_pointed(&shell, &keyboard, &windows, orientation, (stereo.h_fov_deg, stereo.v_fov_deg()), &ray);
                    // **Only a pointer that has moved chooses the row it is on.** One at rest
                    // over the list chose its row again every frame, so a wheel or a swipe
                    // moved the highlight and had it put straight back: the list would not
                    // scroll for as long as the pointer was anywhere on it.
                    //
                    // **And none while the touch area is turning the list.** The phone is the
                    // pointer as well as the touch area: a thumb swiping on it tilts it, and the
                    // pointer, moving with it, chose its row again at every frame, so a swipe
                    // could not get past the rows in view (the owner, 2026-11-17: "Swipe on
                    // screen on the settings window does not scroll the menu").
                    let here = (p.right_pad.x, p.right_pad.y);
                    let moved = menu_pad_was.map_or(true, |was: (f32, f32)| (here.0 - was.0).abs() + (here.1 - was.1).abs() > 0.003);
                    menu_pad_was = Some(here);
                    if let Some((crate::scene::MenuTarget::Row(index), _)) = target.filter(|_| moved && !menu_turn.turning()) {
                        // A tick per row crossed, as on the Deck.
                        if shell.point(index) {
                            controller.pulse(spatiand_input::HapticPad::Right, spatiand_input::Feel::Tick);
                        }
                    }
                    let aim = pointer::Aim {
                        ray,
                        // On the keyboard, the pointer is drawn on the keyboard.
                        hit: on_keys.or(target.and_then(|(_, hit)| hit)).map(|hit| (usize::MAX, hit)),
                        popup: None,
                        on_title: false,
                        zone: None,
                    };
                    (aim, target.map(|(t, _)| t), on_keys)
                });
            let menu_pointed = menu_aim.as_ref().and_then(|(_, target, _)| *target);
            let menu_on_keys = menu_aim.as_ref().and_then(|(_, _, on_keys)| *on_keys);
            let menu_aim = menu_aim.map(|(aim, _, _)| aim);
            let pad_clicked = deck_input.is_some_and(|p| p.right_pad.clicked);
            // A tap that stopped a gliding list is that, and chooses nothing.
            let pad_click = (delivery.menu_click || pad_clicked && !menu_click_was) && !menu_turn.caught(Instant::now());
            menu_click_was = pad_clicked;
            // A menu that has the pointer has the keyboard's look as well: no key is left raised
            // from before it opened, and the pointer is not drawn at a depth it was last at.
            if shell.menu_is_open() && !shell.wants_text() {
                keyboard_hover.clear();
                keyboard_reach = [None, None];
                keyboard_border_hot = false;
            }
            if let Some(hit) = menu_on_keys {
                if let Some(spatiand_shell::keyboard::Target::Key(key)) = keyboard.target_at(hit.u, hit.v) {
                    keyboard_hover.push(key);
                }
                if pad_click {
                    if let Some(key) =
                        crate::input_map::press_keyboard_in_launcher(&mut shell, &mut keyboard, hit.u, hit.v, &mut pointed_events)
                    {
                        controller.pulse(spatiand_input::HapticPad::Right, spatiand_input::Feel::Click);
                        if keyboard.click {
                            clicks.play();
                        }
                        keyboard_struck.retain(|(k, _)| k.code != key.code);
                        keyboard_struck.push((key, Instant::now()));
                    }
                }
            }
            if let Some(target) = menu_pointed {
                if pad_click {
                    controller.pulse(spatiand_input::HapticPad::Right, spatiand_input::Feel::Click);
                    // What is pressed is the row under the pointer, wherever the highlight
                    // had been scrolled to.
                    if let crate::scene::MenuTarget::Row(index) = target {
                        shell.point(index);
                    }
                    let intent = match target {
                        crate::scene::MenuTarget::Row(_) => spatiand_shell::Intent::Accept,
                        crate::scene::MenuTarget::Back => spatiand_shell::Intent::Back,
                    };
                    if let Some(event) = shell.handle(intent) {
                        pointed_events.push(event);
                    }
                }
            }
            {
                let touched = |pad: &spatiand_input::Pad| pad.touched.then_some((pad.x, pad.y));
                let hands = crate::attention::Hands {
                    right: pads.as_ref().and_then(|p| touched(&p.right_pad)),
                    left: pads.as_ref().and_then(|p| touched(&p.left_pad)),
                    mouse: None,
                };
                if hands.moved_from(&last_hands) {
                    runtime.state.attention.stir();
                }
                last_hands = hands;
            }

            // Each window's mark, for the state it is in, and the `⋯` of the one whose menu is open.
            window_tools.mark(&mut windows, &shell, on_screen.as_ref());

            let mut over_speaker: Option<(usize, f32)> = None;
            for aim in [right_aim.as_ref()].into_iter().flatten() {
                // On a menu, its own window: not the one behind where it hangs past its edge.
                let Some(index) = aim.window() else { continue };
                let Some(quad) = windows.get_mut(index) else { continue };
                // Over the window at all: a pinned window shows its buttons only then.
                quad.aimed = true;
                match aim.zone {
                    Some(Zone::More) => quad.more_hot = true,
                    Some(Zone::Close) => quad.close_hot = true,
                    Some(Zone::Mark) => quad.mark_hot = true,
                    Some(Zone::Menu) => quad.menu_hot = true,
                    Some(Zone::Mute) => {
                        quad.mute_hot = true;
                        // Scrolled over, the speaker is this window's own volume.
                        over_speaker = runtime.state.layout.id_of(&quad.window).map(|id| (id, quad.sound.map(|s| s.gain).unwrap_or(1.0)));
                    }
                    _ => {}
                }
            }

            pointers.over_speaker = over_speaker.is_some();
            let turn = std::mem::take(&mut pointers.volume_turn);
            if let (Some((id, gain)), true) = (over_speaker, turn != 0.0) {
                // A notch of a wheel is fifteen, and a tenth of the volume.
                spatial_audio.set_gain(id, (gain + turn as f32 / 150.0).clamp(0.0, 3.0));
            }

            if shell.menu_is_open() || pointers.drag.is_some() {
                left_scroll.forget();
                left_spread.forget();
            }

            // Two fingers pinching: on a title bar the window nearer or further; over a window,
            // its application's zoom if it has one.
            let pinch = controller.take_pinch();
            // A window being held takes the pinch as its distance, below with the drag.
            let drag_pinch = if matches!(pointers.drag, Some(Drag::Move { .. })) { pinch } else { 1.0 };
            // **A pinch that began on a title bar has hold of that window until the fingers
            // are done**, wherever the bar goes meanwhile. The bar is thin, and bringing the
            // window nearer moves it: asked afresh every frame, the pointer was soon off the
            // bar and the window stopped part of the way, the rest of the pinch going to
            // whatever the page made of it. There is no word of the fingers lifting, so a
            // pinch is one for as long as its steps keep coming.
            if pinch_held.as_ref().is_some_and(|(w, at)| at.elapsed() > PINCH_LETS_GO || !smithay::utils::IsAlive::alive(w)) {
                pinch_held = None;
            }
            if content_pinch.as_ref().is_some_and(|(_, at)| at.elapsed() > PINCH_LETS_GO) {
                content_pinch = None;
                pointers.pinch_end(&mut runtime.state, time_ms);
            }
            if (pinch - 1.0).abs() > 1e-4 && !shell.menu_is_open() && drag_pinch == 1.0 {
                if let Some((window, at)) = pinch_held.as_mut() {
                    *at = std::time::Instant::now();
                    if let Some(mut placement) = runtime.state.layout.get(window) {
                        let radius = (placement.radius / pinch as f64).clamp(0.8, 8.0);
                        // About the pointer, so the bar stays under it: the spot of the
                        // window the ray is on is the one that does not move.
                        match right_aim.as_ref() {
                            Some(a) => {
                                let d = a.ray.direction;
                                placement.set_radius_about(radius, d.y.atan2(d.x), d.z.clamp(-1.0, 1.0).asin());
                            }
                            None => placement.radius = radius,
                        }
                        runtime.state.layout.set(window, placement);
                    }
                } else {
                let target = right_aim
                    .as_ref()
                    .and_then(|a| a.window())
                    .and_then(|i| windows.get(i))
                    .map(|q| q.window.clone())
                    .or_else(|| {
                        runtime
                            .state
                            .space
                            .elements()
                            .find(|w| runtime.state.layout.is_focused(w))
                            .cloned()
                    });
                // **Only on the title bar is the window what is taken hold of**: spreading the
                // fingers brings it closer. Over what it shows the pinch is the application's --
                // a picture, a page -- and one with nothing to zoom is left as it is: a scroll
                // taken for a pinch must not move the window. (It used to move it, and before
                // that made it wider, which only magnified its pixels.)
                let on_title = right_aim.as_ref().is_some_and(|a| a.on_title);
                // (Not the window's over a page shown in a place of it: a PDF in SpatiLoupe is
                // SpatiMesh's viewer's to zoom, by Wayland's own pinch below. The window was
                // asked first there too, took the pinch and had nothing to zoom.)
                let taken = !on_title && target.as_ref().is_some_and(|w| crate::xr::tell_window_pinch(&runtime.state, w, pinch));
                // **An application that has not asked for Spatiand's pinch gets Wayland's own**
                // (pointer-gestures), as the Deck's room gives it: a browser zooms its page by
                // it as on any desktop. Here the pinch was offered through `spatiand_xr_v1`
                // alone, which Chromium does not take, so two fingers spreading over a page in
                // SpatiMesh did nothing (owner, 2026-11-13). One gesture for as long as its
                // steps keep coming, as above.
                if !on_title && !taken && target.is_some() {
                    let spread = content_pinch.map_or(1.0, |(spread, _)| spread) * pinch as f64;
                    pointers.pinch(&mut runtime.state, spread, time_ms);
                    content_pinch = Some((spread, std::time::Instant::now()));
                }
                if let Some(window) = target.filter(|_| on_title && !taken) {
                    if let Some(mut placement) = runtime.state.layout.get(&window) {
                        let radius = (placement.radius / pinch as f64).clamp(0.8, 8.0);
                        match right_aim.as_ref() {
                            Some(a) => {
                                let d = a.ray.direction;
                                placement.set_radius_about(radius, d.y.atan2(d.x), d.z.clamp(-1.0, 1.0).asin());
                            }
                            None => placement.radius = radius,
                        }
                        runtime.state.layout.set(&window, placement);
                    }
                    pinch_held = Some((window, std::time::Instant::now()));
                }
                }
            }

            // The assistant's figure is held only while the room's drag is its own: a menu that
            // took the pointer away let go of it too, as on the Deck.
            if !matches!(pointers.drag, Some(Drag::Figure)) {
                scene.avatar_let_go_unplaced();
            }
            if shell.menu_is_open() && !shell.wants_text() {
                pointers.release_all(&mut runtime.state, time_ms);
                // **The assistant is answered while it is up**, as on the Deck: what it asks to
                // read or see as ever, and a window it would point at, press or type in refused at
                // once, and why. Its questions waited for as long as the menu was open.
                pointed_events.extend(crate::assist::serve(&mut runtime.state, Some(&shell), &windows, &mut renderer, time_ms, crate::assist::Shown { sight: Some(crate::assist::Sight { orientation, stereo }), menu: true }, &scene));
            } else {
                match pointers.drag {
                    Some(Drag::Move { ref window, ref mut yaw_offset, ref mut pitch_offset }) => {
                        if let Some(mut placement) = runtime.state.layout.get(window) {
                            // The finger sliding on the touch area while holding sets the
                            // distance, as the left thumb does on the Deck -- and as there,
                            // the spot that was grabbed stays under the pointer at any
                            // distance (`Placement::held_at`), aimed or not.
                            if let Some(p) = pads.as_ref() {
                                if p.left_pad.touched {
                                    if let Some(previous) = drag_left_y {
                                        let delta = (p.left_pad.y - previous) as f64;
                                        let radius = (placement.radius + delta * 2.5).clamp(0.8, 8.0);
                                        let nearer = placement.held_at(radius);
                                        *yaw_offset *= nearer;
                                        *pitch_offset *= nearer;
                                    }
                                    drag_left_y = Some(p.left_pad.y);
                                } else {
                                    drag_left_y = None;
                                }
                            }
                            // A pinch while holding does the same.
                            if (drag_pinch - 1.0).abs() > 1e-4 {
                                let radius = (placement.radius / drag_pinch as f64).clamp(0.8, 8.0);
                                let nearer = placement.held_at(radius);
                                *yaw_offset *= nearer;
                                *pitch_offset *= nearer;
                            }
                            if let Some(a) = right_aim.as_ref() {
                                let d = a.ray.direction;
                                placement.yaw = d.y.atan2(d.x) + *yaw_offset;
                                placement.pitch = crate::window::clamp_pitch(d.z.clamp(-1.0, 1.0).asin() + *pitch_offset);
                            }
                            runtime.state.layout.set(window, placement);
                        }
                    }
                    Some(Drag::Resize { ref window, .. }) => {
                        if let Some(a) = right_aim.as_ref() {
                            if let Some(out) = pointers.drag.as_ref().and_then(|d| d.resized(&a.ray)) {
                                // (Moved as it answers: `PointerState::hold_edge`.)
                                runtime
                                    .state
                                    .request_size(window, (out.pixels.0 as i32, out.pixels.1 as i32).into());
                                // A window of the Mac's own is resized once, at the end; until
                                // then its picture is drawn in the shape being asked for.
                                #[cfg(target_os = "macos")]
                                if runtime.state.app_id_of(window).is_some_and(|a| a.starts_with("remote.mac.")) {
                                    crate::mac::resizing(window, (out.pixels.0 as u32, out.pixels.1 as u32));
                                }
                            }
                        }
                    }
                    // The assistant's figure, held: it goes with the pointer (`crate::avatar`).
                    Some(Drag::Figure) => {
                        if let Some(a) = right_aim.as_ref() {
                            scene.avatar_drag(&a.ray);
                        }
                    }
                    None => {
                        let gesturing = two_handed.map(|d| !d.is_negligible()).unwrap_or(false);
                        if !gesturing {
                            if let Some(a) = right_aim.as_ref() {
                                pointers.motion(&mut runtime.state, a, &windows, time_ms);
                            }
                            // Not while the button is held: the finger that holds it is on the
                            // same glass, and a drag that also scrolled would fight itself.
                            if let Some(p) = pads.as_ref().filter(|p| !p.right_pad.clicked) {
                                // Both ways at once over a window that moves both ways under
                                // the hand (`set_scroll_free`): SpatiLoupe's pictures.
                                left_scroll.set_free(pointers.scroll_is_free(&runtime.state));
                                let scroll = left_scroll.update(&p.left_pad);
                                // This frame's share, as on the Deck; all of it before a fling.
                                let (dx, dy) = match scroll {
                                    spatiand_input::Scroll::By { dx, dy } => left_spread.step(dx, dy),
                                    spatiand_input::Scroll::Fling => left_spread.flush(),
                                    spatiand_input::Scroll::Idle => left_spread.step(0.0, 0.0),
                                };
                                if dx != 0.0 || dy != 0.0 {
                                    pointers.scroll(&mut runtime.state, -(dx as f64) * SCROLL_SCALE, dy as f64 * SCROLL_SCALE, time_ms);
                                    scrolled_at = Some(Instant::now());
                                }
                                // **A finger lifted short of the edge ends its gesture too, late**, as
                                // the Deck's thumb does: unended, Chromium keeps every swipe after the
                                // first as one gesture, held to what the first one scrolled.
                                let ends = !p.left_pad.touched
                                    && !left_spread.owes()
                                    && scrolled_at.is_some_and(|at| at.elapsed() >= GESTURE_ENDS_AFTER);
                                if scroll == spatiand_input::Scroll::Fling || ends {
                                    pointers.scroll_fling(&mut runtime.state, time_ms);
                                    scrolled_at = None;
                                }
                            }
                        }
                    }
                }

                // A mouse's wheel scrolls what the pointer is on, as the Deck's pad does.
                let (wheel_right, wheel_up) = controller.take_wheel();
                if (wheel_right, wheel_up) != (0.0, 0.0) && pointers.drag.is_none() {
                    wheel_rails.set_free(pointers.scroll_is_free(&runtime.state));
                    let (dx, dy) = wheel_rails.step(wheel_right as f64 * 15.0, -(wheel_up as f64) * 15.0, Instant::now());
                    if (dx, dy) != (0.0, 0.0) {
                        pointers.scroll(&mut runtime.state, dx, dy, time_ms);
                    }
                    wheel_scrolled_at = Some(Instant::now());
                }
                // A trackpad's fingers have lifted from a scroll (a Mac's): the gesture is ended
                // for the client as the Deck's pad ends it, `axis_stop`, after its last movement.
                if super::scroll_ended() {
                    pointers.scroll_fling(&mut runtime.state, time_ms);
                    wheel_scrolled_at = None;
                    wheel_rails.end();
                } else if wheel_scrolled_at.is_some_and(|at| at.elapsed() >= GESTURE_ENDS_AFTER) {
                    // **Every other scroll is ended too, late**, as the Deck's pad ends one its
                    // thumb left mid-pad: an up-and-down one, which the room carries on itself
                    // (`RoomTap`'s glide), once that has stopped. Unended, Chromium keeps every
                    // scroll after the first ended one (a sideways swipe) as one gesture, held to
                    // the scroller it began on -- and a stretch past an edge never let go: the
                    // owner's Gmail list pushed further down with every scroll up (2026-11-16).
                    pointers.scroll_fling(&mut runtime.state, time_ms);
                    wheel_scrolled_at = None;
                }

                // What the layout does with the mouse, as on the Deck: to the window in front, or to
                // the room.
                if !shell.menu_is_open() {
                    pointers.layout_mouse(&mut runtime.state, &delivery, &windows, time_ms);
                }

                if let Some(p) = pads.as_ref() {
                    let right_click = p.right_pad.clicked || controller.just_pressed(spatiand_input::Control::RPadClick);
                    let left_click = p.left_pad.clicked || controller.just_pressed(spatiand_input::Control::LPadClick);

                    // Felt under the thumb, as the Deck's pads are: the press registered.
                    if right_click && !right_was_down {
                        controller.pulse(spatiand_input::HapticPad::Right, spatiand_input::Feel::Click);
                    }
                    if left_click && !left_was_down {
                        controller.pulse(spatiand_input::HapticPad::Left, spatiand_input::Feel::Click);
                    }
                    // **A pad's triggers click too where the layout says so**, R2 the left button
                    // and L2 the right one, as on the Deck and by the same function. (Not felt here:
                    // the finger is on the pad.)
                    let [l2, r2] = pointer_triggers.frame(delivery.pointer_clicks, p, controls.pad_triggers()).held;
                    let (right_click, left_click) = (right_click || r2, left_click || l2);
                    // A press is on what the pointer rested on before pressing moved it, for the
                    // room's own targets -- a key, a title-bar button, a card -- as for an
                    // application's (`press_hold`), as on the Deck: every decision below on this
                    // frame's aim.
                    if right_click && !right_was_down {
                        right_aim = right_aim.take().map(|a| pointers.pressed_aim(a, &windows, time_ms));
                    }

                    let keyboard_quad = keyboard.open.then(|| {
                        let focus = windows.iter().find(|w| w.focused);
                        let (centre, facing, width, height) = scene.keyboard_placement(
                            focus.map(|w| &w.placement),
                            focus.map(|w| w.pixels).unwrap_or((16, 9)),
                            orientation,
                            (stereo.h_fov_deg, stereo.v_fov_deg()),
                            keyboard.scale,
                        );
                        spatiand_render::Quad {
                            centre: centre.as_dvec3(),
                            orientation: facing.as_dquat(),
                            width: width as f64,
                            height: height as f64,
                            bend: None,
                        }
                    });

                    keyboard_hover.clear();
                    keyboard_reach = [None, None];
                    keyboard_border_hot = keyboard_resize.is_some();
                    if let Some(q) = keyboard_quad.as_ref() {
                        if let Some(aim) = right_aim.as_ref() {
                            if let Some(hit) = spatiand_render::intersect_quad(&aim.ray, q) {
                                keyboard_reach[0] = Some(hit);
                                match keyboard.target_at(hit.u, hit.v) {
                                    Some(spatiand_shell::keyboard::Target::Key(k)) => keyboard_hover.push(k),
                                    Some(spatiand_shell::keyboard::Target::Border) => keyboard_border_hot = true,
                                    _ => {}
                                }
                            }
                        }
                    }

                    // A trackpad's press that the application's layout binds is the layout's,
                    // not the pointer's: the same in every room loop (`Controls::route_pad_press`).
                    // A Mac's trackpad reports them; the phone's controller does not.
                    let (right_click, left_click) = controls.route_pad_press(
                        p.pad_press,
                        || {
                            shell.menu_is_open()
                                || keyboard_reach.iter().any(Option::is_some)
                                || keyboard_resize.is_some()
                                || pointers.drag.is_some()
                                || right_aim.as_ref().is_some_and(|a| {
                                    a.on_title
                                        || a.zone.is_some_and(|z| z != Zone::Content)
                                        || scene.notice_hit(&a.ray, orientation)
                                })
                        },
                        right_click,
                        left_click,
                    );

                    if let (Some(start), Some(q)) = (keyboard_resize, keyboard_quad.as_ref()) {
                        if right_click {
                            if let Some(a) = right_aim.as_ref() {
                                if let Some(hit) = spatiand_render::ray::intersect_plane(&a.ray, q) {
                                    let now = span(hit.u, hit.v);
                                    if start.1 > 1e-4 {
                                        keyboard.scale = (start.0 * (now / start.1) as f32).clamp(
                                            spatiand_shell::keyboard::MIN_SCALE,
                                            spatiand_shell::keyboard::MAX_SCALE,
                                        );
                                    }
                                }
                            }
                        } else {
                            log::info!("keyboard resized to {:.2}x", keyboard.scale);
                            keyboard_resize = None;
                        }
                    }

                    let mut typed = false;
                    // The notification card is pressed like anything else in view, and the press
                    // is its alone.
                    if right_click && !right_was_down && !shell.menu_is_open() {
                        if right_aim.as_ref().is_some_and(|a| scene.notice_hit(&a.ray, orientation)) {
                            if crate::spatikey::owns_notice() {
                                // SpatiKey's card, over the others while a finger is wanted on
                                // the Mac: pressed, nothing, and nothing reaches the card under it.
                            } else if dictation.owns_notice() {
                                if let Some(said) = dictation.take_review() {
                                    type_text(&mut runtime.state, &mut shell, &said, time_ms);
                                }
                            } else if !crate::assist::notice_pressed() && !crate::window::opened_pressed() {
                                if crate::install::asking() {
                                    // The card asking whether to install what was dropped into
                                    // the room: pressing it is "yes", as on the Deck.
                                    crate::install::accept();
                                } else if crate::install::notice().is_empty() {
                                    if !super::notice().is_empty() {
                                        super::notice_pressed();
                                    } else {
                                        // A host's notification, as on the Deck: the host does
                                        // what pressing it there does, and the card goes.
                                        remotes.notice_pressed();
                                    }
                                }
                            }
                            typed = true;
                        }
                    }
                    if !typed && keyboard_resize.is_none() && right_click && !right_was_down {
                        if let (Some(a), Some(q)) = (right_aim.as_ref(), keyboard_quad.as_ref()) {
                            if let Some(hit) = spatiand_render::intersect_quad(&a.ray, q) {
                                match keyboard.target_at(hit.u, hit.v) {
                                    Some(spatiand_shell::keyboard::Target::Key(key)) => {
                                        typed = true;
                                        if keyboard.click {
                                            clicks.play();
                                        }
                                        if key.role == spatiand_shell::keyboard::Role::Dictate {
                                            dictation.press(&runtime.state, shell.wants_text());
                                        } else if crate::input_map::press_emoji(&mut runtime.state, &mut shell, &mut keyboard, &mut prefs, key, time_ms) {
                                            // An emoji: typed as the text it is.
                                        } else if let Some(stroke) = keyboard.press(key) {
                                            if shell.wants_text() {
                                                typed_event = typed_event.or(type_into_shell(&mut shell, key, &stroke));
                                            } else if shell.searches() {
                                                typed_event = typed_event
                                                    .or(crate::input_map::stroke_in_launcher(&mut shell, key, &stroke));
                                            } else {
                                                send_stroke(&mut runtime.state, stroke, time_ms);
                                            }
                                        }
                                        keyboard.after_press(key);
                                        keyboard_struck.retain(|(k, _)| k.code != key.code);
                                        keyboard_struck.push((key, Instant::now()));
                                    }
                                    Some(spatiand_shell::keyboard::Target::SoundToggle) => {
                                        typed = true;
                                        let on = keyboard.toggle_click();
                                        prefs.keyboard_click = on;
                                        prefs.save();
                                        log::info!("keyboard click {}", if on { "on" } else { "off" });
                                        if on {
                                            clicks.play();
                                        }
                                    }
                                    Some(spatiand_shell::keyboard::Target::Border) => {
                                        typed = true;
                                        keyboard_resize = Some((keyboard.scale, span(hit.u, hit.v)));
                                    }
                                    None => {}
                                }
                            }
                        }
                    }

                    // Dictation follows the focus, and types what was said into it.
                    if missing.is_none() {
                        dictation.follow(&runtime.state, shell.wants_text());
                        if let Some(said) = dictation.tick() {
                            type_text(&mut runtime.state, &mut shell, &said, time_ms);
                        }
                    }
                    // The assistant's questions and actions (`crate::assist`); what needs the shell is
                    // done next frame, as a pointer's is.
                    pointed_events.extend(crate::assist::serve(&mut runtime.state, Some(&shell), &windows, &mut renderer, time_ms, crate::assist::Shown { sight: Some(crate::assist::Sight { orientation, stereo }), menu: false }, &scene));
                    crate::spatikey::serve(&mut runtime.state, time_ms);

                    if !typed && !shell.wants_text() && right_click && pointers.drag.is_none() && !right_was_down {
                        if !right_aim.as_ref().map(|a| a.on_popup()).unwrap_or(false) {
                            pointers.dismiss_popups(&mut runtime.state);
                        }
                        match right_aim.as_ref() {
                            // The assistant's figure, drawn in front of every window: taken hold
                            // of to be put somewhere else, or put back by a double press
                            // (`crate::avatar::place`), as on the Deck.
                            Some(a) if scene.avatar_hit(&a.ray) => {
                                if let Some(put) = scene.avatar_press(&a.ray) {
                                    prefs.put_figure(put);
                                }
                                pointers.drag = Some(Drag::Figure);
                            }
                            Some(a) if a.zone == Some(Zone::Mute) => {
                                if let Some(quad) = a.hit.and_then(|(i, _)| windows.get(i)) {
                                    if let Some(id) = runtime.state.layout.id_of(&quad.window) {
                                        // **Pressed and let go, it mutes; pressed and slid,
                                        // it is this window's volume** -- left or down for
                                        // quieter, right or up for louder than the application made it.
                                        let sound = quad.sound;
                                        speaker_slide = Some((
                                            id,
                                            p.right_pad.x + p.right_pad.y,
                                            sound.map(|s| s.gain).unwrap_or(1.0),
                                            false,
                                            sound.map(|s| s.muted).unwrap_or(false),
                                        ));
                                    }
                                }
                            }
                            // Its application's own menus, as a list.
                            Some(a) if a.zone == Some(Zone::Menu) => {
                                if let Some(quad) = a.hit.and_then(|(i, _)| windows.get(i)) {
                                    runtime.state.focus_window(&quad.window);
                                    app_menu_at = Some((quad.placement.yaw, quad.placement.pitch));
                                    crate::remote::menu::open(&runtime.state, &quad.window);
                                }
                            }
                            // The window's own menu: pin, hide, a picture, a recording, the
                            // screen. Before the title bar, as the other buttons.
                            Some(a) if a.zone == Some(Zone::More) => {
                                if let Some(quad) = a.hit.and_then(|(i, _)| windows.get(i)) {
                                    pointed_events.extend(window_tools.open(&mut runtime.state, &mut shell, &quad.window, on_screen.as_ref()));
                                }
                            }
                            // The lit mark beside it: the state it is lit for ends.
                            Some(a) if a.zone == Some(Zone::Mark) => {
                                if let Some(quad) = a.hit.and_then(|(i, _)| windows.get(i)) {
                                    window_tools.mark_pressed(&mut runtime.state, quad);
                                }
                            }
                            Some(a) if a.zone == Some(Zone::Close) => {
                                if let Some(quad) = a.hit.and_then(|(i, _)| windows.get(i)) {
                                    log::info!(
                                        "closing {}",
                                        runtime.state.title_of(&quad.window).unwrap_or_else(|| "a window".into())
                                    );
                                    runtime.state.close_window(&quad.window);
                                }
                            }
                            Some(a) if a.on_title => {
                                if let Some((index, _)) = a.hit {
                                    if let Some(quad) = windows.get(index) {
                                        runtime.state.focus_window(&quad.window);
                                        let d = a.ray.direction;
                                        let (ray_yaw, ray_pitch) = (d.y.atan2(d.x), d.z.clamp(-1.0, 1.0).asin());
                                        let (yaw_offset, pitch_offset) = runtime
                                            .state
                                            .layout
                                            .get(&quad.window)
                                            .map(|p| (p.yaw - ray_yaw, p.pitch - ray_pitch))
                                            .unwrap_or((0.0, 0.0));
                                        drag_left_y = None;
                                        pointers.drag = Some(Drag::Move {
                                            window: quad.window.clone(),
                                            yaw_offset,
                                            pitch_offset,
                                        });
                                    }
                                }
                            }
                            Some(a) if matches!(a.zone, Some(Zone::Resize(_))) => {
                                if let (Some((index, hit)), Some(Zone::Resize(edge))) = (a.hit, a.zone) {
                                    if let Some(quad) = windows.get(index) {
                                        runtime.state.focus_window(&quad.window);
                                        if let Some(placement) = runtime.state.layout.get(&quad.window) {
                                            pointers.drag = Some(Drag::Resize {
                                                window: quad.window.clone(),
                                                edge,
                                                start_quad: crate::pointer::quad_of(quad.pixels, &placement),
                                                start_u: hit.u,
                                                start_v: hit.v,
                                                start_placement: placement,
                                                start_pixels: quad.pixels,
                                            });
                                        }
                                    }
                                }
                            }
                            Some(a) => {
                                pointers.motion(&mut runtime.state, a, &windows, time_ms);
                                // The window the press is on -- its menu's own, where a menu
                                // hangs over another window (`Aim::window`).
                                crate::pointer::focus_pressed(&mut runtime.state, a, &windows, keyboard_reach[0].is_some());
                                pointers.button(&mut runtime.state, BTN_LEFT, true, time_ms);
                            }
                            None => {}
                        }
                    } else if !right_click && right_was_down {
                        if matches!(pointers.drag, Some(Drag::Figure)) {
                            // Put where it was let go, and kept for that pal.
                            if let Some(put) = scene.avatar_let_go() {
                                prefs.put_figure(put);
                            }
                            pointers.drag = None;
                        } else if matches!(pointers.drag, Some(Drag::Move { .. } | Drag::Resize { .. })) {
                            pointers.drag = None;
                        } else {
                            pointers.button(&mut runtime.state, BTN_LEFT, false, time_ms);
                        }
                    }

                    // A long press is the right button, where the phone points -- and nothing on the
                    // keyboard, as on the Deck.
                    if left_click && !left_was_down {
                        if let Some(a) = crate::pointer::second_press(right_aim.as_ref(), None, &keyboard_reach) {
                            if !a.on_popup() {
                                pointers.dismiss_popups(&mut runtime.state);
                            }
                            pointers.motion(&mut runtime.state, a, &windows, time_ms);
                            crate::pointer::focus_pressed(&mut runtime.state, a, &windows, keyboard_reach.iter().any(Option::is_some));
                            pointers.button(&mut runtime.state, BTN_RIGHT, true, time_ms);
                        }
                    } else if !left_click && left_was_down {
                        pointers.button(&mut runtime.state, BTN_RIGHT, false, time_ms);
                    }
                    if let Some((id, from, gain, moved, muted)) = speaker_slide {
                        if right_click {
                            // Right or up for louder, left or down for softer.
                            let across = p.right_pad.x + p.right_pad.y - from;
                            let moved = moved || across.abs() > 0.015;
                            if moved {
                                // The whole range in about a quarter of the view.
                                spatial_audio.set_gain(id, (gain + across * 6.0).clamp(0.0, 3.0));
                                if muted {
                                    spatial_audio.set_muted(id, false);
                                }
                            }
                            speaker_slide = Some((id, from, gain, moved, muted && !moved));
                        } else {
                            if !moved {
                                spatial_audio.set_muted(id, !muted);
                            }
                            speaker_slide = None;
                        }
                    }
                    right_was_down = right_click;
                    left_was_down = left_click;
                    let _ = BTN_MIDDLE;
                }
            }

            // adb's test of a window's menu with no glasses and so no pointer (ShellProvider's
            // `window`): the same calls a press on the bar's `⋯`, on a row and on the mark make,
            // for the window in use.
            #[cfg(target_os = "android")]
            for asked in std::mem::take(&mut *super::window_asked().lock().unwrap_or_else(|e| e.into_inner())) {
                let quad = windows.iter().find(|w| w.focused).or(windows.last());
                match (asked.as_str(), quad) {
                    ("menu", Some(quad)) => pointed_events.extend(window_tools.open(&mut runtime.state, &mut shell, &quad.window, on_screen.as_ref())),
                    ("mark", Some(quad)) => window_tools.mark_pressed(&mut runtime.state, quad),
                    ("back", _) if shell.mode() == Mode::WindowMenu => pointed_events.extend(shell.handle(spatiand_shell::Intent::Back)),
                    (row, _) if shell.mode() == Mode::WindowMenu && row.starts_with("row ") => {
                        if let Ok(n) = row[4..].parse::<usize>() {
                            shell.point(n);
                            pointed_events.extend(shell.handle(spatiand_shell::Intent::Accept));
                        }
                    }
                    _ => log::warn!("window: {asked:?} asked with no window, or no menu open"),
                }
            }

            // A secondary press on a window's bar -- a mouse's right button, a two-finger tap,
            // the left pad -- opens the same menu as its `⋯`.
            if let Some(window) = pointers.bar_secondary.take() {
                pointed_events.extend(window_tools.open(&mut runtime.state, &mut shell, &window, on_screen.as_ref()));
            }

            // --- the recording ---
            // One that stopped by itself (the storage full) is stopped here too: the room says
            // so, and no longer says it is recording.
            if let Some(why) = recorder.as_ref().and_then(|r| r.failed()) {
                if let Some(r) = recorder.take() {
                    r.stop(&mut renderer);
                }
                shell.set_recording(false);
                crate::remote::room_word(format!("The recording stopped: {why}. What was recorded until then is kept."));
            }
            if screen_toggle {
                on_screen = match on_screen.take() {
                    Some(_) => None,
                    // The window being used; with none in use, the one in front.
                    None => windows.iter().find(|w| w.focused).or(windows.first()).map(|w| w.window.clone()),
                };
                if on_screen.is_none() && windows.is_empty() {
                    crate::remote::room_word("There is no window to show on the screen.".to_string());
                }
                super::screen_show(on_screen.is_some());
            }
            // The window on the device's own screen, chosen in its menu or ended by its mark.
            if let Some(window) = window_tools.screen.take() {
                on_screen = crate::window_menu::screen_after(on_screen.take(), window);
                super::screen_show(on_screen.is_some());
            }
            // What the screen shows of it this frame. A window that has gone (closed, or
            // hidden) is no longer shown, and the screen is its own again.
            shown = on_screen
                .as_ref()
                .and_then(|window| windows.iter().find(|w| &w.window == window))
                .map(crate::sidecar::Shown::of);
            if on_screen.is_some() && shown.is_none() {
                on_screen = None;
                super::screen_show(false);
            }
            // A start chosen in the settings waits for the card to have gone (`crate::shot`).
            if shots.recording(record_toggle, recorder.is_some(), scene.is_dismissing()) {
                match recorder.take() {
                    Some(r) => {
                        r.stop(&mut renderer);
                        shell.set_recording(false);
                    }
                    // One recording at a time: the device has one encoder to give.
                    None if window_recorder.is_some() => {
                        crate::remote::room_word("A window is being recorded: stop that first (the red mark on its bar).".to_string())
                    }
                    None => match super::record::Recorder::start((w, h), &egl_display, renderer.egl_context()) {
                        Ok(r) => {
                            recorder = Some(r);
                            shell.set_recording(true);
                        }
                        Err(e) => {
                            log::warn!("could not start recording: {e}");
                            crate::remote::room_word(format!("The room could not be recorded: {e}."));
                        }
                    },
                }
            }
            // --- one window's recording ---
            // Stopped by itself, or its window gone (closed, hidden): the file is finished.
            let window_recorded = window_tools.recording.as_ref().and_then(|window| windows.iter().find(|w| &w.window == window));
            let ended = match (&window_recorder, window_recorded) {
                (Some((r, _)), _) if r.failed().is_some() => r.failed().map(|why| format!("The window's recording stopped: {why}. What was recorded until then is kept.")),
                (Some(_), None) => Some(String::new()),
                _ => None,
            };
            let stop_window_recording = |window_recorder: &mut Option<(super::record::Recorder, crate::window_menu::Canvas)>, window_tools: &mut crate::window_menu::Tools, renderer: &mut GlesRenderer| {
                if let Some((r, canvas)) = window_recorder.take() {
                    r.stop(renderer);
                    let _ = renderer.with_context(|gl| unsafe { canvas.destroy(gl) });
                }
                window_tools.recording = None;
            };
            if let Some(why) = ended {
                stop_window_recording(&mut window_recorder, &mut window_tools, &mut renderer);
                if !why.is_empty() {
                    crate::remote::room_word(why);
                }
            }
            // Its menu's "Record" or "Stop recording", or the mark: the one being recorded
            // stops; another, or none, and this one starts (the other's file is finished).
            if let Some(window) = window_tools.record.take() {
                let was = window_tools.recording.clone();
                stop_window_recording(&mut window_recorder, &mut window_tools, &mut renderer);
                if was.as_ref() != Some(&window) {
                    if recorder.is_some() {
                        crate::remote::room_word("The room is being recorded: stop that first, in the settings.".to_string());
                    } else if let Some(quad) = windows.iter().find(|w| w.window == window) {
                        let size = crate::window_menu::recording_size(quad);
                        let slot = quad.id.and_then(|id| spatial_audio.slot_of(id));
                        let canvas = renderer
                            .with_context(|gl| unsafe {
                                let canvas = crate::window_menu::Canvas::new(gl, size);
                                gl.BindFramebuffer(ffi::FRAMEBUFFER, 0);
                                canvas
                            })
                            .map_err(|e| e.to_string())
                            .and_then(|canvas| canvas);
                        match canvas.and_then(|canvas| {
                            super::record::Recorder::start_window((size.0 as i32, size.1 as i32), &egl_display, renderer.egl_context(), slot).map(|r| (r, canvas))
                        }) {
                            Ok(started) => {
                                window_recorder = Some(started);
                                window_tools.recording = Some(window);
                            }
                            Err(e) => {
                                log::warn!("could not start recording a window: {e}");
                                crate::remote::room_word(format!("The window could not be recorded: {e}."));
                            }
                        }
                    }
                }
            }
            // The window being recorded, drawn by itself and copied for its recorder when a
            // frame of it is due; and a picture owed of a window, taken once its menu has gone
            // from over it. Before the glasses' window is bound for the room's frame.
            if let Some((r, canvas)) = window_recorder.as_mut() {
                if let Some(quad) = window_tools.recording.as_ref().and_then(|window| windows.iter().find(|w| &w.window == window)) {
                    if r.due() {
                        // As GL holds a picture, which is how the encoder's way in takes one
                        // from the glasses' window.
                        let _ = renderer.with_context(|gl| unsafe {
                            canvas.draw(gl, &scene, quad, false);
                            r.copy_from(gl, canvas.fbo);
                            gl.BindFramebuffer(ffi::FRAMEBUFFER, 0);
                        });
                    }
                }
            }
            if let Some(window) = window_tools.shot_due(&shell, scene.is_dismissing()) {
                match windows.iter().find(|w| w.window == window) {
                    Some(quad) => match crate::window_menu::take_picture(&mut renderer, &scene, quad) {
                        Ok(()) => crate::shot::shutter(recorder.is_some() || window_recorder.is_some()),
                        Err(e) => log::warn!("could not save a window's screenshot: {e}"),
                    },
                    None => log::warn!("the window a picture was asked of has gone"),
                }
            }

            // --- draw, straight into the glasses' window ---
            let Some(output) = glasses.as_mut() else { break };
            let drawn: Result<(), String> = 'frame: {
                let scene = &scene;
                let shell = &shell;
                let windows = &windows;
                let pinned_corner = prefs.pip_corner;
                let figure_places = &prefs.figure_places;
                let right_aim = &right_aim;
                let menu_aim = &menu_aim;
                let keyboard_open = keyboard.open;
                let keyboard_state = &keyboard;
                let keyboard_hot = keyboard_border_hot;
                let keyboard_raised = &keyboard_hover;
                let pressed_now: Vec<&'static Key> = keyboard_struck.iter().map(|(key, _)| *key).collect();
                let keyboard_down = &pressed_now;
                let snapshot = panel;
                let drag_edge = match pointers.drag {
                    Some(Drag::Resize { edge, .. }) => Some(edge),
                    _ => None,
                };
                // Not while a menu of the room's own is open: the pointer is the menu's then.
                let own_menu_open = shell.menu_is_open() || delivery.radial.is_some();
                let room_draws_cursor = |ray: &spatiand_render::Ray| !own_menu_open && pointers.room_draws_cursor(ray);
                // Where the pointer is held while a button is down, not where the head has
                // trembled to: what is seen is what is clicked.
                let shown_ray = |ray: &spatiand_render::Ray| pointers.shown(ray);
                let record_now = recorder.as_mut().is_some_and(|r| r.due());
                let recorder_ref = &mut recorder;
                // A picture owed, and this the frame it is to be read from: none of the room's
                // menus in it, and drawn without the pointer.
                let take_shot = shots.due(shell, scene.is_dismissing());
                let no_pointer = take_shot.is_some_and(|take| take.bare);
                let recording = recorder_ref.is_some();
                let mut shot: Option<Vec<u8>> = None;
                // What the assistant asked to see of the view: the left eye, as drawn -- with
                // nothing it may not see in this frame (`assist::view_allowed`).
                let want_view = crate::assist::view_wanted() && crate::assist::view_allowed(&runtime.state, Some(shell), windows, Some(&crate::assist::Sight { orientation, stereo }));
                let eye_w = if on_glasses { w / 2 } else { w };
                let mut view: Option<Vec<u8>> = None;
                let mut target = match renderer.bind(&mut output.surface) {
                    Ok(target) => target,
                    Err(e) => break 'frame Err(e.to_string()),
                };
                let mut frame = match renderer.render(&mut target, (w, h).into(), Transform::Normal) {
                    Ok(frame) => frame,
                    Err(e) => break 'frame Err(e.to_string()),
                };
                let painted = frame.with_context(|gl| unsafe {
                    gl.BindFramebuffer(ffi::FRAMEBUFFER, 0);
                    gl.Disable(ffi::SCISSOR_TEST);
                    gl.ClearColor(0.02, 0.02, 0.05, 1.0);
                    gl.Viewport(0, 0, w, h);
                    gl.Clear(ffi::COLOR_BUFFER_BIT);
                    let views: &[(EyeSide, i32, i32)] = if on_glasses {
                        &[(EyeSide::Left, 0, w / 2), (EyeSide::Right, w / 2, w / 2)]
                    } else {
                        &[(EyeSide::Left, 0, w)]
                    };
                    // The assistant's figure, drawn for each eye before the eyes are.
                    if !waiting {
                        let eyes: Vec<spatiand_render::Eye> =
                            views.iter().map(|(side, _, _)| spatiand_render::eye_for(*side, orientation, DVec3::ZERO, &stereo)).collect();
                        scene.prepare_avatar(gl, orientation, &eyes, (stereo.h_fov_deg, stereo.v_fov_deg()), pinned_corner, windows, figure_places);
                    }
                    // Straight into a window, which GL presents with its own convention: no flip,
                    // as the nested winit backend on the Deck.
                    for (side, x, vw) in views {
                        gl.Viewport(*x, 0, *vw, h);
                        let eye = spatiand_render::eye_for(*side, orientation, DVec3::ZERO, &stereo);
                        if !waiting {
                            scene.draw_sky(gl, &eye);
                            scene.draw_windows(gl, &eye, windows);
                            scene.draw_avatar(gl, &eye);
                            // The time and the battery in the corner of the view, and under
                            // them a notification while there is one. Not over a menu, which is
                            // the whole view while it is open.
                            if !shell.menu_is_open() {
                                scene.draw_status(gl, &eye, orientation);
                            }
                            // The card too, unless dictation listens: that is said whatever is open.
                            if !shell.menu_is_open() || dictation.look() == spatiand_shell::keyboard::Dictating::Listening {
                                scene.draw_notice(gl, &eye, orientation);
                            }
                        }
                        // Not on the waiting screen, which is not a place: the keyboard left open in the
                        // room stood on the Deck's own panel when the glasses were unplugged. A menu
                        // asking for text there still gets it.
                        if keyboard_open && (!waiting || shell.wants_text()) {
                            let focus = windows.iter().find(|w| w.focused);
                            scene.draw_keyboard(
                                gl,
                                &eye,
                                focus.map(|w| &w.placement),
                                focus.map(|w| w.pixels).unwrap_or((16, 9)),
                                orientation,
                                (stereo.h_fov_deg, stereo.v_fov_deg()),
                                keyboard_state,
                                keyboard_hot,
                                keyboard_raised,
                                keyboard_down,
                            );
                        }
                        scene.draw_menu(gl, &eye, shell, (stereo.h_fov_deg, stereo.v_fov_deg()));
                        scene.draw_radial(gl, &eye, orientation);
                        // The volume, for a moment after it changes. Over a menu too -- it answers a
                        // button just pressed, whatever is open -- but not on the waiting screen, which
                        // is not the room.
                        if !waiting {
                            scene.draw_volume(gl, &eye, orientation);
                        }
                        // The frame a picture is read from has no pointer in it.
                        if let Some(a) = right_aim.as_ref().or(menu_aim.as_ref()).filter(|_| !no_pointer) {
                            // On a menu past its window's edge it is drawn on the menu
                            // (`Aim::reach`), and drawn there over a room that draws its own.
                            if !(a.reach().is_none() && keyboard_reach[0].is_none() && room_draws_cursor(&a.ray)) {
                                let cursor = match (drag_edge, a.zone) {
                                    (Some(edge), _) => Cursor::for_edge(edge),
                                    (_, Some(Zone::Resize(edge))) => Cursor::for_edge(edge),
                                    _ => Cursor::Point,
                                };
                                scene.draw_pointer_ray(
                                    gl,
                                    &eye,
                                    orientation,
                                    &shown_ray(&a.ray),
                                    nearer(a.reach(), keyboard_reach[0]),
                                    crate::scene::Pointing::RightThumb,
                                    cursor,
                                    1.0,
                                );
                            }
                        }
                        if let (Some(picture), Some((ray, distance))) = (dragged, dragged_at) {
                            scene.draw_dragged(gl, &eye, &ray, distance, picture);
                        }
                        if let Some((tex, aspect)) = snapshot {
                            let (pw, ph) = fit_panel(aspect, stereo.h_fov_deg, stereo.v_fov_deg());
                            let model = head_locked_panel_sized(orientation, pw, ph);
                            scene.quads().draw(gl, tex, &(eye.view_projection() * model), [1.0, 1.0, 1.0, 1.0], (0.0, 1.0));
                        }
                    }
                    // What the platform needs done to a finished frame before it is shown.
                    super::egl::finish_frame(gl, (w, h));
                    // The recording's copy of the frame, while it is still in the window.
                    if record_now {
                        if let Some(r) = recorder_ref.as_mut() {
                            r.copy(gl);
                        }
                    }
                    // What is on the glass, read back before it is presented.
                    if take_shot.is_some() {
                        let mut pixels = vec![0u8; (w * h * 4) as usize];
                        gl.ReadPixels(0, 0, w, h, ffi::RGBA, ffi::UNSIGNED_BYTE, pixels.as_mut_ptr() as *mut _);
                        shot = Some(pixels);
                    }
                    if want_view {
                        let mut pixels = vec![0u8; (eye_w * h * 4) as usize];
                        gl.ReadPixels(0, 0, eye_w, h, ffi::RGBA, ffi::UNSIGNED_BYTE, pixels.as_mut_ptr() as *mut _);
                        view = Some(pixels);
                    }
                });
                if let Err(e) = painted {
                    break 'frame Err(e.to_string());
                }
                if let Some(pixels) = view {
                    crate::assist::view_read(pixels, eye_w as u32, h as u32, true);
                }
                // The swap below flushes; nothing here waits on the GPU.
                if let Err(e) = frame.finish() {
                    break 'frame Err(e.to_string());
                }
                if let Some(pixels) = shot {
                    save_screenshot(pixels, w as u32, h as u32, !no_pointer);
                    // Heard as the picture is taken, and not in a recording; a rig's is silent.
                    if no_pointer {
                        crate::shot::shutter(recording);
                    }
                }
                Ok(())
            };
            // The swap waits for the display's next refresh: this is the frame clock.
            let presented = drawn.and_then(|()| output.surface.swap_buffers(None).map_err(|e| format!("{e:?}")));
            // **Whatever the driver would not do of it, the window is begun anew** (`ANEW_TRIES`), as
            // only a swap refused was: an error a step earlier ended the room.
            if let Err(e) = presented {
                let tries = refused.as_ref().map_or(0, |r| r.tries) + 1;
                if tries == 1 {
                    log::warn!("the glasses' window would not take a picture ({e}); beginning it anew");
                }
                refused = Some(Refused { window: generation, tries, last: Instant::now() });
                if tries > ANEW_TRIES {
                    given_up = Some(e);
                }
                glasses = None;
                break;
            }
            if let Some(r) = refused.take() {
                log::info!("the glasses' window takes pictures again, begun anew {} times", r.tries);
            }
            // The recording's frame, after the glasses have theirs.
            if let Some(r) = recorder.as_mut() {
                r.present(&mut renderer);
            }
            if let Some((r, _)) = window_recorder.as_mut() {
                r.present(&mut renderer);
            }
            remote_video::end_frame(&mut renderer);

            // The phone's touch area, now and then; with a window shown on it, whenever the
            // window has a new picture -- a commit, or a decoder's picture -- and at once when it
            // is shown or no longer is.
            // **And at once when its window is another, or going**: the app waits for the room to let
            // go of it (`Slot::wait_released`), on its main thread, up to a second -- as long as the
            // ground was looked at once a second, the phone stood still for as long each time its
            // screen went off or another app came in front, and a touch area made smaller by
            // Android's keyboard kept its old picture, stretched.
            let screen_new = {
                use std::sync::atomic::Ordering::SeqCst;
                shared.phone.generation.load(SeqCst) != shared.phone.seen.load(SeqCst)
            };
            if screen_new || crate::sidecar::screen_due(shown, shown_drawn, panel_drawn.elapsed(), PANEL_EVERY) {
                panel_drawn = Instant::now();
                phone = output_for(&shared.phone, &egl_display, renderer.egl_context(), phone.take());
                // Offered where there is such a screen, and not where there is none.
                match (super::screen_there(phone.is_some()), on_screen.is_some()) {
                    (true, _) => shell.offer_screen(),
                    (false, showing) => {
                        shell.withdraw_screen();
                        if showing {
                            on_screen = None;
                            shown = None;
                            super::screen_show(false);
                        }
                    }
                }
                if let Some(p) = phone.as_mut() {
                    draw_phone(&mut renderer, p, shown.map(|shown| (shown, scene.white_texture(), scene.quads())));
                    if shown.is_some() {
                        super::screen_drawn();
                    }
                }
                shown_drawn = shown;
            }

            // Every callback that asked for this frame has now been shown.
            if !in_flight.is_empty() {
                let now = crate::pose::now_ns().max(0) as u64;
                let refresh = Duration::from_nanos(frame_ns.max(1) as u64);
                let screen = runtime.state.screen.clone();
                for feedback in in_flight.drain(..) {
                    feedback.presented(
                        &screen,
                        Duration::from_nanos(now),
                        smithay::wayland::presentation::Refresh::fixed(refresh),
                        presented_seq,
                        smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind::Vsync,
                    );
                }
            }
            presented_seq += 1;
            in_flight = runtime.state.take_presentation_feedback();

            frames += 1;
            if last_report.elapsed() >= Duration::from_secs(5) {
                let secs = last_report.elapsed().as_secs_f32();
                let window = runtime.state.cadence.take().map(|w| format!("; {w}")).unwrap_or_default();
                log::info!("presented {frames} frames in {secs:.1}s ({:.0} fps){window}", frames as f32 / secs);
                *shared.status.lock().unwrap() = format!(
                    "{}, {:.0} fps",
                    hmd.as_ref().map(|x| x.info().name.clone()).unwrap_or_else(|| "no glasses".into()),
                    frames as f32 / secs
                );
                frames = 0;
                last_report = Instant::now();
            }

            let screen = runtime.state.screen.clone();
            runtime.state.send_frames(&screen, crate::pose::frame_time());
            runtime.state.space.refresh();
            display.dispatch_clients(&mut runtime.state)?;
            display.flush_clients()?;
            event_loop.dispatch(Some(Duration::ZERO), runtime)?;
        }
        // **The window has gone (or the glasses, or the session is ending): a recording going
        // is stopped properly**, giving back its GL objects (on the Mac its IOSurfaces) while
        // the context they belong to is still here; dropped, they leaked. The file is finished
        // by its thread either way.
        if let Some(r) = recorder.take() {
            r.stop(&mut renderer);
            shell.set_recording(false);
        }
        if let Some((r, canvas)) = window_recorder.take() {
            r.stop(&mut renderer);
            let _ = renderer.with_context(|gl| unsafe { canvas.destroy(gl) });
        }
        if given_up.is_some() {
            break;
        }
        // Not at once again: what ails the driver may be over in a moment.
        if refused.is_some() {
            std::thread::sleep(ANEW_AFTER);
        }
    }

    if let Some(x) = hmd.as_mut() {
        let _ = x.set_display_mode(DisplayMode::Mono);
    }
    match given_up {
        Some(e) => Err(format!("the glasses' window was begun anew {ANEW_TRIES} times and took no picture: {e}").into()),
        None => Ok(()),
    }
}

/// **The assistant's turn with no room on show** (`assist::serve_with_no_room`), on the pass the
/// loop makes anyway -- every 4 ms in 2D mode, for the windows' pictures, and every 50 otherwise,
/// to keep the clients answered. What is this loop's of it: the windows collected as its frame
/// collects them, and what the room's shell would do of what was asked -- a window closed, an
/// application opened. The rest is the room's alone, and is refused with the reason.
///
/// Until 2026-12-22 nothing here answered it: on the Mac's desktop the assistant could not see,
/// read or work a window at all, and every question waited until glasses came.
fn serve_with_no_room(runtime: &mut Runtime, renderer: &mut GlesRenderer, room: crate::assist::NoRoom) {
    let mut collected = false;
    let events = crate::assist::serve_with_no_room(&mut runtime.state, renderer, room, |state, renderer| {
        collected = true;
        crate::dmabuf::settle(state, renderer);
        #[cfg(target_os = "android")]
        super::explicit_sync::wait_for_clients(renderer);
        crate::scene::collect_windows(renderer, state)
    });
    for event in events {
        match event {
            ShellEvent::LaunchOwn(app) => {
                crate::own::asked_for(&runtime.state, &app.name, None);
                let token = runtime.state.launch_token(&app);
                crate::own::launch(&app, &runtime.state.socket_name, &token)
            }
            ShellEvent::Launch(app) => super::launch_local(&app),
            ShellEvent::CloseWindow(id) => {
                let window = runtime.state.space.elements().find(|w| runtime.state.layout.id_of(w) == Some(id)).cloned();
                if let Some(window) = window {
                    log::info!("closing {}", runtime.state.display_title(&window));
                    runtime.state.close_window(&window);
                }
            }
            // (Refused by `assist::serve` with no room on show, and never asked of here.)
            other => log::warn!("assist: {other:?} is the room's to do, and no room is on show"),
        }
    }
    // As after a frame: pictures taken off the windows' decoders go back to them in time, and
    // those of windows gone are let go of.
    if collected {
        remote_video::end_frame(renderer);
    }
}

/// **The assistant's setting, watched** (`assist::SETTING`, in the folder every machine shares),
/// for the passes with no glasses, which have no frame to look at it from every few seconds as the
/// room's does (`assist::keep_running`): by the system's own events on the folder -- the `notify`
/// crate's, as SpatiPal's folders are: inotify on the phone, FSEvents on the Mac --, never by
/// looking again. Changed here or brought from another machine, a switched-on assistant is
/// started (`assist::start_if_switched_on`).
struct SettingWatch {
    _watcher: notify::RecommendedWatcher,
    changed: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl SettingWatch {
    /// The folder watched from now on, or None, said once, where it cannot be: then the setting is
    /// looked at as the passes with no glasses begin and as the assistant goes, and in the room.
    /// Made first if it is not there yet, as the sync and the host's minder make it: a phone that
    /// has never had glasses on has none, and nothing would be watched until the next time the
    /// glasses went.
    fn start() -> Option<SettingWatch> {
        use notify::Watcher;
        let folder = spatiand_sync::default_folders().0;
        let _ = std::fs::create_dir_all(&folder);
        let changed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = changed.clone();
        // Changes only: a file opened or read in the shared folder (the roster, the AI settings,
        // read by the room's own threads) woke the watcher's thread for each, to be let go.
        let config = notify::Config::default().with_event_kinds(notify::EventKindMask::CORE);
        let watched = notify::RecommendedWatcher::new(
            move |event: notify::Result<notify::Event>| {
                let Ok(event) = event else { return };
                // A file only read is no change.
                if matches!(event.kind, notify::EventKind::Access(_)) {
                    return;
                }
                if event.paths.iter().any(|p| p.file_name().is_some_and(|name| name == crate::assist::SETTING)) {
                    flag.store(true, std::sync::atomic::Ordering::Relaxed);
                    // Looked at on the loop's next pass, which this is: it sleeps meanwhile.
                    crate::wake::room();
                }
            },
            config,
        )
        .and_then(|mut watcher| watcher.watch(&folder, notify::RecursiveMode::NonRecursive).map(|_| watcher));
        match watched {
            Ok(watcher) => Some(SettingWatch { _watcher: watcher, changed }),
            Err(e) => {
                static SAID: std::sync::Once = std::sync::Once::new();
                SAID.call_once(|| log::warn!("assist: the assistant's setting cannot be watched in {} ({e}): with no glasses, it is looked at only as that begins, as the assistant goes and once its start has had its time", folder.display()));
                None
            }
        }
    }

    /// Whether the setting has changed since this was last asked.
    fn changed(&self) -> bool {
        self.changed.swap(false, std::sync::atomic::Ordering::Relaxed)
    }
}

/// **What was pressed and typed while there was no room to see it in is not done as it comes
/// back.** The app goes on handing over the phone's buttons, its keyboards and its pads with no
/// glasses, and nothing read them then: all of it waited, and was done in the first frame there was
/// -- every word typed at the phone meanwhile into whatever window had the keys, every press of a
/// button, a menu opened by each. Only what is let go of counts: a key held as the glasses went
/// comes up. Gives back the keys let go of meanwhile.
fn forget_unseen(controller: &mut Controller, head: DQuat) -> Vec<u32> {
    controller.poll(head);
    let _ = (controller.take_wheel(), controller.take_pinch());
    super::pads::settle();
    let let_go = |typed| match typed {
        Typed::Key { code, pressed: false } => Some(code),
        _ => None,
    };
    controller.take_keys().into_iter().filter_map(let_go).collect()
}

/// Draw the phone's touch area: its ground, or the window being shown on it, as large as fits
/// and turned to the screen's longer side as the Deck's panel is (`Sidecar::draw_shown`). It
/// is still the pad under the thumb either way.
fn draw_phone(renderer: &mut GlesRenderer, output: &mut Output, shown: Option<(crate::sidecar::Shown, u32, &crate::gl::QuadPipeline)>) {
    let size = output.size;
    let drawn = (|| -> Result<(), Box<dyn std::error::Error>> {
        let mut target = renderer.bind(&mut output.surface)?;
        let mut frame = renderer.render(&mut target, size.into(), Transform::Normal)?;
        frame.with_context(|gl| unsafe {
            gl.BindFramebuffer(ffi::FRAMEBUFFER, 0);
            gl.Disable(ffi::SCISSOR_TEST);
            super::panel::draw(gl, (size.0 as u32, size.1 as u32));
            if let Some((shown, white, quads)) = shown {
                crate::sidecar::Sidecar::new(white, (size.0 as u32, size.1 as u32)).draw_shown(gl, quads, shown);
            }
        })?;
        let _ = frame.finish()?;
        Ok(())
    })();
    match drawn {
        // The panel is not what paces anything: never wait for its refresh.
        Ok(()) => {
            let _ = output.surface.swap_buffers(None);
        }
        Err(e) => log::debug!("the phone's panel could not be drawn: {e}"),
    }
}

/// See `backend_drm::settle_axes`: a headset that states its IMU mounting wins.
fn settle_axes(
    info: &spatiand_hmd::HmdInfo,
    stored: Option<AxisMap>,
    tracker: &mut HeadTracker,
    calibration: &mut Option<Calibration>,
) {
    if let Some(map) = info.sensor_axes.and_then(AxisMap::from_mounting) {
        log::info!("axes from {} hardware: {}", info.name, map.summary());
        tracker.set_axes(map);
        *calibration = None;
        return;
    }
    match stored {
        Some(map) => tracker.set_axes(map),
        None => {
            tracker.forget_glasses();
            if calibration.is_none() {
                *calibration = Some(Calibration::new());
            }
        }
    }
}

/// See `backend_drm::span`.
fn span(u: f64, v: f64) -> f64 {
    let (du, dv) = (u - 0.5, v - 0.5);
    (du * du + dv * dv).sqrt()
}

/// See `backend_drm::nearer`.
fn nearer(a: Option<spatiand_render::ray::Hit>, b: Option<spatiand_render::ray::Hit>) -> Option<spatiand_render::ray::Hit> {
    match (a, b) {
        (Some(a), Some(b)) => Some(if b.distance < a.distance { b } else { a }),
        (a, b) => a.or(b),
    }
}

/// See `backend_drm::type_into_shell`.
fn type_into_shell(
    shell: &mut Shell,
    key: &spatiand_shell::Key,
    stroke: &spatiand_shell::keyboard::Stroke,
) -> Option<ShellEvent> {
    use spatiand_shell::keyboard as kb;
    match stroke.code {
        kb::KEY_BACKSPACE => shell.type_backspace(),
        kb::KEY_ENTER => return shell.type_enter(),
        _ => {
            let face = key.face(stroke.shift);
            if face.chars().count() == 1 {
                shell.type_text(face);
            }
        }
    }
    None
}

/// Dictation's text, typed as it was said: into the shell's own field when it has one open, else
/// into what has focus -- what has a key as keystrokes, the rest ("café"'s é, "日本") as text
/// ([`crate::typed_text`]: its field's text input, else a spare key; to a Mac's, a host's or an
/// Android app's window, as text).
fn type_text(state: &mut Spatiand, shell: &mut Shell, text: &str, time_ms: u32) {
    let text = crate::dictate::plain_punctuation(text);
    if shell.wants_text() {
        shell.type_text(&text);
        return;
    }
    for piece in crate::assist::typing(&text) {
        match piece {
            crate::assist::Typed::Key(stroke) => send_stroke(state, stroke, time_ms),
            crate::assist::Typed::Text(text) => {
                let seat = state.seat.clone();
                let skipped = crate::typed_text::type_text_counted(&seat, state, &text, time_ms);
                if skipped > 0 {
                    log::debug!("dictation: {skipped} of {} characters could not be typed", text.chars().count());
                }
            }
            crate::assist::Typed::Skipped(_) => {}
        }
    }
}

/// See `backend_drm::send_stroke`.
fn send_stroke(state: &mut Spatiand, stroke: spatiand_shell::keyboard::Stroke, time_ms: u32) {
    use spatiand_shell::keyboard as kb;
    let mut held = Vec::new();
    if stroke.ctrl {
        held.push(kb::KEY_LEFTCTRL);
    }
    if stroke.alt {
        held.push(kb::KEY_LEFTALT);
    }
    if stroke.shift {
        held.push(kb::KEY_LEFTSHIFT);
    }
    for code in &held {
        send_key_state(state, *code, true, time_ms);
    }
    send_key_state(state, stroke.code, true, time_ms);
    send_key_state(state, stroke.code, false, time_ms);
    for code in held.iter().rev() {
        send_key_state(state, *code, false, time_ms);
    }
}

/// See `backend_drm::send_key_state`.
fn send_key_state(state: &mut Spatiand, evdev_code: u32, pressed: bool, time_ms: u32) {
    state.attention.stir();
    if crate::media_keys::key(state, evdev_code, pressed) {
        return;
    }
    // A spare key of typed text pressed on a real keyboard means what it says on it again
    // (`crate::typed_text::real_key`).
    // Typing into a window, as the room's core needs to know (`Spatiand::typed`).
    if pressed {
        state.typed();
    }
    let seat = state.seat.clone();
    crate::typed_text::real_key(&seat, state, evdev_code, pressed);
    let Some(keyboard) = state.seat.get_keyboard() else { return };
    let code = smithay::input::keyboard::Keycode::new(evdev_code + 8);
    let key_state = if pressed {
        smithay::backend::input::KeyState::Pressed
    } else {
        smithay::backend::input::KeyState::Released
    };
    keyboard.input::<(), _>(
        state,
        code,
        key_state,
        smithay::utils::SERIAL_COUNTER.next_serial(),
        time_ms,
        |_, _, _| smithay::input::keyboard::FilterResult::Forward,
    );
}

/// See `backend_drm::fit_panel`; the glasses are never portrait.
fn fit_panel(aspect: f32, h_fov_deg: f64, v_fov_deg: f64) -> (f32, f32) {
    let usable = 0.68;
    let extent = |fov: f64| 2.0 * PANEL_DISTANCE * ((fov * usable / 2.0).to_radians().tan() as f32);
    let (max_w, max_h) = (extent(h_fov_deg), extent(v_fov_deg));
    let aspect = aspect.max(0.01);
    let width = max_w.min(max_h * aspect);
    (width, width / aspect)
}

/// See `backend_drm::head_locked_panel_sized`.
fn head_locked_panel_sized(orientation: DQuat, width: f32, height: f32) -> Mat4 {
    let cfg = StereoConfig::default();
    let centre = Vec3::new((cfg.neck_forward_m as f32) + PANEL_DISTANCE, 0.0, cfg.neck_up_m as f32);
    let basis = Mat4::from_cols(
        (-Vec3::Y * width).extend(0.0),
        (Vec3::Z * height).extend(0.0),
        Vec3::X.extend(0.0),
        centre.extend(1.0),
    );
    Mat4::from_quat(orientation.as_quat()) * basis
}

/// Save a frame read back from the glasses' window: see `backend_drm::capture`. A window is
/// read bottom row first, so the rows are turned the right way up on the way to the file, on a
/// thread of its own because encoding a PNG this size takes longer than a frame.
fn save_screenshot(pixels: Vec<u8>, width: u32, height: u32, rig: bool) {
    let stamp = crate::shot::stamp();
    let _ = std::thread::Builder::new().name("screenshot".into()).spawn(move || {
        let row = (width * 4) as usize;
        let flipped: Vec<u8> = pixels.chunks(row).rev().flatten().copied().collect();
        // A rig's picture apart from the buddy's: see `shot::rig_folder`.
        let dir = if rig { crate::shot::rig_folder() } else { crate::shot::folder() };
        match crate::shot::save(&dir, &format!("spatiand-{stamp}"), &flipped, (width, height)) {
            Ok(path) => {
                log::info!("screenshot saved to {}", path.display());
                // To Pictures/Spatiand, where the gallery finds it.
                super::record::publish(path.display().to_string());
            }
            Err(e) => log::warn!("could not save a screenshot: {e}"),
        }
    });
}

/// A head turned for a test, and each ear's loudness as it turns: see `SPATIAND_TEST_TURN`.
struct TestTurn {
    began: std::time::Instant,
    heard: std::sync::Arc<spatiand_audio::ring::Ring>,
    said: u64,
}

impl TestTurn {
    fn new() -> TestTurn {
        let heard = std::sync::Arc::new(spatiand_audio::ring::Ring::new(48_000 * 2 * 4));
        spatiand_audio::server::record_heard(Some(heard.clone()));
        TestTurn { began: std::time::Instant::now(), heard, said: 0 }
    }

    fn head(&mut self, head: glam::DQuat) -> glam::DQuat {
        let seconds = self.began.elapsed().as_secs();
        let degrees = [0.0, 60.0, 0.0, -60.0][(seconds / 4 % 4) as usize];
        if seconds != self.said {
            self.said = seconds;
            let mut pcm = vec![0f32; self.heard.available()];
            self.heard.read(&mut pcm);
            let (mut left, mut right) = (0f64, 0f64);
            for pair in pcm.chunks_exact(2) {
                left += (pair[0] as f64).powi(2);
                right += (pair[1] as f64).powi(2);
            }
            let frames = (pcm.len() / 2).max(1) as f64;
            log::info!(
                "test turn: head {degrees:+.0} degrees, left ear {:.4}, right ear {:.4}",
                (left / frames).sqrt(),
                (right / frames).sqrt()
            );
        }
        head * glam::DQuat::from_axis_angle(glam::DVec3::Z, f64::to_radians(degrees))
    }
}
