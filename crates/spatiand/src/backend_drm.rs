//! DRM backend — Spatiand owning the display, with no desktop environment underneath.
//!
//! This is the real session. It takes DRM master on the GPU, puts the glasses into
//! side-by-side stereo, and scans out to them directly. Nothing else is running: no KDE
//! managing modes, no other compositor holding the connector, no arbitration over who owns
//! the panel.
//!
//! The rendering strategy is worth stating, because it is not the obvious one. Smithay's
//! `DrmCompositor` wants *render elements*, and our scene is raw GL — a skybox, textured
//! quads, a glass shader. Rather than force 3D drawing into the element model, we render the
//! whole scene into one offscreen texture with plain GL and hand that to the compositor as a
//! single fullscreen element. Smithay keeps doing what it is good at (buffer management,
//! atomic commits, page-flip timing) and we keep full control of the pixels.
//!
//! Running this needs a seat. From SSH there is no logind session on seat0, so use seatd:
//!
//! ```text
//! sudo systemctl stop sddm
//! sudo systemctl start seatd
//! LIBSEAT_BACKEND=seatd spatiand   # with SPATIAND_BACKEND=drm
//! ```

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

use glam::{DQuat, DVec3, Mat4, Vec3};
use smithay::backend::allocator::gbm::{GbmAllocator, GbmBufferFlags, GbmDevice};
use smithay::backend::allocator::Fourcc;
use smithay::backend::drm::compositor::{DrmCompositor, FrameFlags};
use smithay::backend::drm::exporter::gbm::GbmFramebufferExporter;
use smithay::backend::drm::{DrmDevice, DrmDeviceFd, DrmEvent, DrmNode, NodeType};
use smithay::backend::egl::{EGLContext, EGLDisplay};
use smithay::backend::renderer::element::texture::TextureRenderElement;
use smithay::backend::renderer::element::{Id, Kind};
use smithay::backend::renderer::gles::{ffi, GlesRenderer, GlesTexture};
use smithay::backend::renderer::{Color32F, Offscreen, Renderer};
use smithay::backend::session::libseat::LibSeatSession;
use smithay::backend::session::Session;
use smithay::backend::udev;
use smithay::output::{Mode as OutputMode, Output, PhysicalProperties, Subpixel};
use smithay::reexports::calloop::EventLoop;
use smithay::reexports::drm::control::{connector, crtc, Device as ControlDevice, ModeTypeFlags};
use smithay::reexports::rustix::fs::OFlags;
use smithay::reexports::wayland_server::Display;
use smithay::utils::{DeviceFd, Transform};

use spatiand_hmd::{DisplayMode, HmdEvent};
use spatiand_render::ray::{ray_from_pad, PointerConfig};
use spatiand_render::{EyeSide, StereoConfig, TextRenderer};
use spatiand_shell::{DesktopPanels, HudAction, Mode, Shell, ShellEvent};
use spatiand_track::{AxisMap, HeadTracker, TrackerConfig};

use crate::calib::Calibration;
use crate::compass::Compass;
use crate::environment::Environments;
use crate::gl::upload_rgba;
use crate::input_map::intent_for;
use crate::pointer::{
    self, Aim, Drag, PointerState, Zone, BTN_EXTRA, BTN_LEFT, BTN_MIDDLE, BTN_RIGHT, BTN_SIDE,
};
use crate::scene::{eye_centre, Cursor, Scene};
use crate::{Runtime, Spatiand};

const PANEL_DISTANCE: f32 = 1.4;
/// Scroll distance for a full sweep of the left pad, in wl_pointer units.
///
/// A pad spans -1..1, so a corner-to-corner drag is 2 units. 260 makes that about two screens
/// of a text document, which is the same ballpark as a laptop touchpad.
const SCROLL_SCALE: f64 = 260.0;
/// How long after the left pad last scrolled a thumb lifted mid-pad has its gesture ended
/// (`axis_stop`): later than any toolkit still measures a fling from -- Chromium stops at
/// 200 ms -- so the end carries no speed and the page stays where the thumb left it.
const GESTURE_ENDS_AFTER: std::time::Duration = std::time::Duration::from_millis(250);

/// How long the headset may stay silent before it is reopened.
///
/// The glasses stream at about a kilohertz, so a second of nothing is already thousands of
/// missing samples. Three is generous enough to survive a stall without flapping.
const IMU_SILENCE_TIMEOUT: Duration = Duration::from_secs(3);

/// A gap between poll attempts longer than this means *we* stopped asking, not that the
/// headset stopped answering.
///
/// The silence watchdog reads "time since the last sample arrived", which is the right
/// question only while we are actually reading. Under a heavy client -- a browser running a
/// speed test was the case that found this -- the render loop can stall for seconds, and the
/// watchdog then blames the glasses for our own pause and tears down a healthy headset. The
/// world disappears mid-use, which is indistinguishable from a crash to anyone wearing it.
const POLL_STALL_FORGIVENESS: Duration = Duration::from_millis(500);
const PANEL_WIDTH: f32 = 0.9;

/// How long to wait for the glasses' stereo mode to appear on the connector.
///
/// Switching mode makes the DisplayPort link retrain and the kernel re-read the EDID, which
/// is not instant. The Python spike measured this at a couple of seconds; ten is generous
/// enough to cover a cold link without hanging startup if the glasses never comply.
const STEREO_MODE_TIMEOUT: Duration = Duration::from_secs(10);

/// How many consecutive failed presents before the sidecar is abandoned.
///
/// Small on purpose. A transient failure recovers within a frame or two; anything that fails
/// this many times running is a configuration the kernel will not accept, and retrying it at
/// 72 Hz achieves nothing except filling the disk.
const SIDECAR_FAILURE_LIMIT: u32 = 30;

/// How soon after rebuilding for a failing sidecar it is worth doing so again.
///
/// Long enough that a sidecar which is broken for good settles into being off rather than
/// cycling the displays forever, and short enough that a transient failure is repaired while
/// somebody is still looking at it.
const SIDECAR_REBUILD_INTERVAL: Duration = Duration::from_secs(60);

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

pub fn run(
    event_loop: &mut EventLoop<'static, Runtime>,
    display: &mut Display<Spatiand>,
    runtime: &mut Runtime,
) -> Result<(), Box<dyn std::error::Error>> {
    // --- session ---
    let (session, _notifier) = LibSeatSession::new()?;
    log::info!("seat: {}", session.seat());

    // --- gpu ---
    let gpu = udev::primary_gpu(&session.seat())?
        .and_then(|p| {
            DrmNode::from_path(p)
                .ok()?
                .node_with_type(NodeType::Primary)?
                .ok()
        })
        .ok_or("no primary GPU found")?;
    log::info!("gpu: {gpu:?}");

    let mut session_for_open = session.clone();
    let fd = session_for_open.open(
        &gpu.dev_path().ok_or("gpu has no device path")?,
        OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK,
    )?;
    let device_fd = DrmDeviceFd::new(DeviceFd::from(fd));
    let (mut drm, drm_notifier) = DrmDevice::new(device_fd.clone(), true)?;
    let gbm = GbmDevice::new(device_fd)?;

    // --- renderer ---
    let egl_display = unsafe { EGLDisplay::new(gbm.clone())? };
    let egl_context = EGLContext::new(&egl_display)?;
    let mut renderer = unsafe { GlesRenderer::new(egl_context)? };
    log::info!("renderer ready");

    // --- headset ---
    //
    // Deliberately NOT opened here. The rebuild loop below opens it as its first act, and
    // opening it twice is actively harmful: dropping a handle stops the IMU stream, and
    // `hmd = open_any()` evaluates the new handle *before* dropping the old one. So the second
    // open starts the stream and the first one's Drop immediately stops it again.
    //
    // The result was a session that looked completely fine -- the world drew, stereo
    // negotiated over the MCU, the glasses lit up -- with no head tracking and no headset
    // buttons at all, because the device had been told to stop sending. Unplugging and
    // replugging appeared to "fix" it only because that resets the device and leaves whichever
    // handle opened last as the only one.
    let mut hmd: Option<Box<dyn spatiand_hmd::Hmd>>;
    // A headset opened by the frame loop, for the rebuild it then asks for: one that is on the
    // USB bus but not open -- it said it was disconnected and came back before the presence
    // check looked, or could not be opened when the displays were last built -- changes nothing
    // that check can see, and was never opened again until the buddy unplugged it for longer.
    // Opened there rather than by rebuilding to find out, so glasses that are listed but will
    // not open cost a failed open now and then and not a rebuild of both screens each time.
    let mut reopened: Option<Box<dyn spatiand_hmd::Hmd>> = None;
    // Has a headset ever been open in this session?
    //
    // The difference between "you started Spatiand without plugging the glasses in" and "your
    // glasses blinked". The first has nothing to lose and any button should back out of it;
    // the second has every open window to lose, and must not be ended by a stray press. See
    // where this is read, below.
    let mut had_headset = false;
    // Where head poses are published for clients that draw their own eye views. Created on
    // demand: a session where nothing asks for poses never makes it. The session's, not one
    // display's: a client is handed it once, and one made again at each rebuild left every
    // client that already had the old one reading a ring nobody wrote -- its picture stuck to
    // the head from the first replug of the glasses.
    // Which frame shown this is, for `wp_presentation`. It counts the frames this session has
    // put on the glass, one per completed flip -- not the display's own refreshes, which the
    // flip's event carries and nothing here reads yet: a refresh the room missed is not a gap
    // in it. The session's, so that it never runs backwards: counted from nothing again at
    // each rebuild of the displays, a client saw the sequence go back at every replug.
    let mut presented_seq: u64 = 0;
    let mut pose_channel: Option<crate::pose::Channel> = None;
    // Clients told there were none yet, for when there are. See `crate::pose::Waiting`.
    let mut pose_waiting = crate::pose::Waiting::default();
    // Leaving the waiting screen with a held button (`LeaveHold`).
    let mut leave_hold = LeaveHold::default();
    // Whether the last frame was a waiting one, so that the start of each wait can be told.
    let mut was_waiting = false;

    // Persistent across output changes: these belong to the renderer or the buddy, not
    // to whichever screen is currently being driven.
    let test_pattern = std::env::var("SPATIAND_TEST_PATTERN").is_ok();
    if test_pattern {
        log::info!("SPATIAND_TEST_PATTERN set: drawing flat colour per eye, nothing else");
    }
    let mut text = TextRenderer::new();
    let mut panel: Option<(u32, f32)> = None;
    let mut last_prompt = String::new();
    // The status readout contains live pose numbers, so as a string it changes every frame.
    // Rebuilding on every change then re-rasterises and re-uploads ~2 MB of RGBA at 72 Hz to
    // show digits nobody can read that fast. Recompute it a few times a second instead; the
    // "only rebuild when the text changes" check is right, it was the text that was wrong.
    let mut last_status_update = std::time::Instant::now();
    // When we last got as far as polling the headset. See [`POLL_STALL_FORGIVENESS`].
    let mut last_poll_attempt = std::time::Instant::now();
    let mut status_text = String::new();
    // The compass, for the mark before the clock, read when the clock is.
    let mut compass_shown = spatiand_track::AnchorShown::NoCompass;
    let mut controller = spatiand_input::DeckController::open();
    if controller.is_none() {
        log::warn!("no controller; the return-to-desktop button will not work");
    }
    // Every controller as one, through the focused application's layout, into one virtual
    // gamepad. Built here rather than inside the rebuild loop below: the pad is what a game
    // enumerates when it starts, and a game does not go looking again because the glasses were
    // replugged. See `crate::controls`.
    let mut controls = crate::controls::Controls::new();
    // Which window the layout was last chosen for. Choosing reads the window's process
    // environment, so it happens when focus moves rather than every frame.
    let mut controls_focus: Option<usize> = None;
    let mut force_close = crate::input_map::ForceClose::default();
    let mut gesture = spatiand_input::TwoPadGesture::new();
    let pointer_config = PointerConfig::default();
    let mut pointers = PointerState::default();
    let started = std::time::Instant::now();
    // Click edges. Held here rather than in PointerState because they are about the physical
    // pad, not about what the pointer is doing with it.
    let mut right_was_down = false;
    let mut left_was_down = false;
    // What each pad's press is: a click, or half of both pressed together. See
    // `spatiand_input::press`.
    let mut pad_clicks = spatiand_input::PadClicks::default();
    // Where the thumbs were as both pads went down together, which the pointers aim from until
    // they let go: the thumbs move to make the gesture, not to point.
    let mut gesture_pads: Option<(spatiand_input::Pad, spatiand_input::Pad)> = None;
    // A press is felt when the pad goes down, before its click is let through.
    let mut right_was_felt = false;
    let mut left_was_felt = false;
    let mut face_down: Vec<u32> = Vec::new();
    // The left pad read as a wheel. Absolute positions in, deltas out, and the samples taken
    // across the moment the thumb lifts thrown away rather than scrolled.
    let mut left_scroll = spatiand_input::PadScroll::default();
    // Its steps, each spread over the frames after it, so the page moves on every frame it moves
    // at all. See `spatiand_input::ScrollSpread`.
    let mut left_spread = spatiand_input::ScrollSpread::default();
    // The room's two thumbs, held still while they only wander (`spatiand_input::steady`), and the
    // pointer as a PlayStation pad's touchpad moves it (`spatiand_input::touchpad`).
    let mut room_pads = spatiand_input::RoomPads::default();
    // How far the pointer is held where its button went down, where the buddy has set it.
    {
        let (hold, mouse) = crate::prefs::Prefs::load().pointer_hold();
        pointers.set_hold(hold, mouse);
    }
    // When the left pad last scrolled, while its gesture has not been ended to the client.
    let mut scrolled_at: Option<std::time::Instant> = None;
    // The triggers read as mouse buttons, the way they are on the desktop: right pulls the left
    // button, left pulls the right one. The Deck's own and another pad's.
    let mut pointer_triggers = spatiand_input::PointerTriggers::default();
    let mut prefs = crate::prefs::Prefs::load();
    // Remote hosts, if any are configured. Held for the life of the session: dropping one
    // closes its windows. Paired and forgotten from the HUD, as the session runs.
    let mut remotes = crate::remote::Remotes::start(&mut runtime.display_handle, &prefs);
    // Asked to do what a buddy would -- focus, keys, read the clipboard -- by a test on the
    // other end of a socket. See `crate::control`.
    let control = crate::control::Control::start();
    // Bluetooth devices for the HUD's page, asked on a thread of its own.
    let mut bluetooth = crate::bluetooth::Devices::start();
    // The AI card's settings, and what hemera offers its choices, asked on a thread of its own.
    let mut ai_card = crate::ai::Card::default();
    // An event the keyboard produced after this frame's events were already handled — Enter
    // on the address page — carried over to the next frame.
    let mut typed_event: Option<ShellEvent> = None;
    // Whether the keyboard is showing because the shell asked for text, rather than because
    // the buddy opened it; only then does it close again by itself.
    let mut keyboard_for_shell = false;
    let mut keyboard = spatiand_shell::Keyboard {
        click: prefs.keyboard_click,
        ..Default::default()
    };
    keyboard.set_frequent(&prefs.emoji_frequent);
    // The keyboard's mic key: what is said is typed (`crate::dictate`).
    let mut dictation = crate::dictate::Dictation::default();
    // The sound a key makes. Nothing is started here: the first press opens the stream, so a
    // session that never types -- or one where the buddy has turned the click off -- never
    // touches the sound device at all.
    let clicks = crate::click::Clicks::new();
    // When the displays were last rebuilt because the sidecar could not present. Outside the
    // rebuild loop on purpose: its whole job is to notice the second time.
    let mut sidecar_rebuilt: Option<std::time::Instant> = None;
    // An X server for applications that cannot speak Wayland. Started before anything can be
    // launched, so the first application already has a DISPLAY to find. `None` means there is
    // no X server, which is a session where such applications do not start -- and everything
    // else is untouched.
    let x_display = crate::xwayland::start(&mut runtime.state);
    // Now that both displays exist, tell the session's own services about them.
    //
    // Only the DRM backend does this, and the distinction matters: this is the session, so
    // saying "the compositor is here" is true. The nested backend is a window inside somebody
    // else's session, and it would be pointing that session's portals at a compositor that
    // closes when the window does.
    //
    // What is published is remembered, because it has to be taken back on the way out: these
    // name our sockets, the systemd user manager outlives the session, and a value left
    // behind points whatever runs next at a compositor that is gone.
    let published_names: Vec<&'static str> = {
        let mut published: Vec<(&str, &str)> = vec![
            ("WAYLAND_DISPLAY", runtime.state.socket_name.as_str()),
            ("XDG_SESSION_TYPE", "wayland"),
        ];
        let display = x_display.map(|n| format!(":{n}"));
        if let Some(display) = display.as_deref() {
            published.push(("DISPLAY", display));
        }
        spatiand_platform::publish_session_environment(&published);
        let mut names = vec!["WAYLAND_DISPLAY", "XDG_SESSION_TYPE"];
        if display.is_some() {
            names.push("DISPLAY");
            // Another X server's number, if this one ends, is told as this one's was.
            runtime.state.x11_display_told = crate::xwayland::Teller::start();
        }
        names
    };
    // Every window's sound, placed where the window is. Started here rather than lazily
    // because the connection to the audio server is what takes the time, and doing it on the
    // first launch would stall the launcher rather than the startup.
    let mut spatial_audio = crate::audio::Audio::new(prefs.spatial_audio, prefs.directness());
    // A keyboard resize in progress: the scale when the frame was grabbed, and how far from
    // the middle the pointer was at that moment. Held rather than recomputed so the drag
    // measures against where it started instead of against the size it is producing — which
    // would feed the result back into its own input and run away.
    type KeyboardResize = (f32, f64);
    let mut keyboard_resize: Option<KeyboardResize> = None;
    let mut keyboard_border_hot = false;
    // Which keys the pointers are over, so they can be drawn raised. At most one per pad.
    use spatiand_shell::keyboard::Key;
    let mut keyboard_hover: Vec<&'static Key> = Vec::new();
    /// How long a key stays drawn as pressed after it is struck.
    ///
    /// A press through a pointer has no duration of its own -- the trigger clicks and the
    /// character is sent in the same instant -- so the key has to be held down for the eye
    /// rather than for the keymap. Shorter than this and a quick word shows nothing; longer and
    /// a key is still down when the next one is struck.
    const PRESS_SHOWN: Duration = Duration::from_millis(130);
    // Keys struck recently, and when, so a press can be seen as well as heard.
    let mut keyboard_struck: Vec<(&'static Key, std::time::Instant)> = Vec::new();
    // A direction held in a menu, going on like a held arrow key. See `NavRepeat`.
    let mut nav_repeat = crate::input_map::NavRepeat::default();
    let mut menu_keys = crate::input_map::MenuKeys::default();
    // What pointing at a menu decided, carried to the start of the next frame: the pointer is
    // worked out after this frame's shell events have already been handled, because it needs
    // this frame's head pose. One frame late is a click nobody can feel.
    let mut pointed_events: Vec<ShellEvent> = Vec::new();
    // A mouse wheel's turn short of a row of an open menu (`input_map::wheel_in_menu`).
    let mut mouse_menu_wheel = 0.0f32;
    // The left thumb turning an open menu's list, and how much of its travel, in pad units, is
    // a row. See where it is used.
    const MENU_SCROLL_STEP: f32 = 0.16;
    let mut menu_turn = spatiand_input::MenuWheel::pad(MENU_SCROLL_STEP);
    // Where the pointer's pad was last frame while a menu was open.
    let mut menu_pad_was: Option<(f32, f32)> = None;
    // Whether the right pad was clicked last frame, for a click's edge in a menu.
    let mut menu_click_was = false;
    // Where each ray meets the keyboard, as `[right, left]`, so the reticle can be put *on* it.
    //
    // The keyboard is not a window and so is not in the list the aim is cast against. Without
    // this the pointer is drawn at whatever the ray found behind the keyboard, or at the parked
    // distance when it found nothing — and while each eye's picture is separately right, the
    // disparity between them places the cursor a good way behind the keys. Shut one eye and it
    // looks correct, which is exactly what a depth error looks like.
    let mut keyboard_reach: [Option<spatiand_render::ray::Hit>; 2] = [None, None];
    // Left thumb position while a window is being dragged, for the depth adjustment.
    let mut drag_left_y: Option<f32> = None;
    let mut monitors = crate::system::Monitors::new();
    // The panel is a touchscreen, and in a spatial session nothing else is reading it.
    //
    // Opened through the session rather than with `File::open`: the event node is
    // `root:input` with no ACL for the logged-in user, so only logind can hand it over. It is
    // attached to seat0, which is what makes that possible — a device on no seat cannot be
    // taken this way, however permissive its mode bits.
    let (mut touchscreen, touchscreen_node) = match open_touchscreen(&mut session.clone()) {
        Some((t, path)) => (Some(t), Some(path)),
        None => (None, None),
    };
    // Anything a person has plugged in or paired: a keyboard, a mouse, a keyboard with a
    // trackpad on it. Until this existed none of them did anything -- one would pair, report
    // itself connected, and type into nothing.
    // The node we just took is named explicitly rather than recognised, because recognising
    // it did not work: deriving a device's identity from its path through sysfs looked right
    // and quietly matched nothing, so libinput opened the touchscreen anyway and the panel
    // went dead. The path is a fact we already have.
    let mut desk = crate::desk::Desk::new(&session, touchscreen_node.into_iter().collect());
    let mut mouse_hand = crate::desk::MouseHand::default();
    let backlight = crate::system::Backlight::find();
    // What the sidecar shows and changes. The screen is read here once so the panel has
    // something to draw before the first two-second poll comes round; the glasses are filled in
    // when one is opened, and the volume and the audio devices by the mixer, which reads them
    // as soon as it starts.
    let mut levels = crate::sidecar::Levels {
        screen: backlight.as_ref().and_then(|b| b.level()),
        glasses: None,
        volume: None,
    };
    let mut audio = crate::sidecar::Audio::default();
    let mut slow_status = std::time::Instant::now();
    // A volume button being held down, so that holding it keeps going -- and the thread that
    // actually changes the volume, because asking the audio server takes 27 ms a call and the
    // frame loop has 14 to spend. The sidecar's slider, its device picker and its reading of
    // the volume and the devices all go through it too.
    let mut volume_repeat = crate::volume_keys::Repeat::default();
    let mixer = crate::volume_keys::Mixer::start();
    // This Deck's applications' notifications, shown on the room's card as the Mac's and the
    // Beam Pro's are. The room is a session of its own, with no Plasma shell to answer them; one
    // that does hold the name keeps it (`crate::notifications`).
    crate::notifications::start();
    // The Wi-Fi out of its power saving until the room ends (`crate::wifi_awake`).
    let mut wifi_awake = crate::wifi_awake::start(crate::wifi_awake::note());

    // The shell — what is on screen and what a button means. Deliberately built once, outside
    // the output loop: unplugging the glasses must not close your launcher.
    let apps: Vec<spatiand_shell::AppEntry> = spatiand_platform::scan()
        .into_iter()
        .map(|e| spatiand_shell::AppEntry {
            name: e.name,
            exec: e.exec,
            icon: e.icon,
            categories: e.categories,
            working_dir: e.working_dir,
        })
        .collect();
    log::info!("launcher: {} application(s)", apps.len());
    // Asked per panel rather than once. "A desktop is installed" does not imply "the
    // Bluetooth module is installed", and a row that opens nothing reads as a broken HUD.
    let panels = DesktopPanels {
        network: spatiand_platform::panel_available("wifi"),
        // The page lists devices through BlueZ itself and opens the wizard only for adding
        // one, so BlueZ being there is what the row needs.
        bluetooth: crate::bluetooth::available(),
    };
    log::info!(
        "desktop settings panels: wi-fi {}, bluetooth {}",
        panels.network,
        panels.bluetooth
    );
    // Whether head tracking has ever been calibrated, which decides where the calibration row
    // sits: near the top while it is the thing most likely to be wrong, at the bottom once it
    // is done and choosing it by accident would cost the calibration you already had.
    let calibrated = spatiand_track::config::load_axes().is_some();
    let mut shell = Shell::new(apps, panels, calibrated);
    shell.set_local_name(&crate::system::machine_name());
    crate::own::adopt(&mut shell);
    // Where sound comes out and which microphone listens, chosen in the glasses as on the Mac:
    // the sidecar's picker is on a screen the buddy is not looking at, and there may be none.
    // PipeWire's lists, through the mixer's thread (`crate::volume_keys::Mixer`).
    if crate::system::can_choose_audio() {
        shell.offer_audio();
    }
    // What the settings' list last showed, so it is set again only when it changes.
    let mut audio_rows: Vec<(String, bool, bool)> = Vec::new();
    // Where windows pinned to the view go and how big: the buddy's, from last time.
    crate::pip::adopt(&mut runtime.state, &prefs, &mut shell);
    shell.set_look(prefs.look_index());
    // How still the room and the pointer are held while the head moves a little: the buddy's
    // level, for the view and for a press (`press_hold`) alike, and the row shows the level in
    // effect (`SPATIAND_STEADY` overrides the buddy's, to compare).
    // The view held still while the head only sways, at the buddy's steadiness, as on the Mac
    // and the Beam Pro: see `spatiand_track::SteadyView`.
    let mut steady_view = spatiand_track::SteadyView::new(prefs.steadiness);
    shell.set_steadiness(steady_view.level().index());
    pointers.set_steadiness(steady_view.level());
    let mut environments = Environments::discover();
    shell.set_environments(environments.entries(), environments.choice());
    let mut browser = crate::environment::Browser::new();
    // Loaded here and now for the first frame, which has nothing to show until it is. Every
    // later change goes through the loader, because by then there is a world tracking the
    // buddy's head that a decode would stop.
    let sky_image = environments.current();
    let mut sky_loader = crate::environment::SkyLoader::start();
    // Owns the three pipelines and every texture that outlives one frame.
    let mut scene = Scene::new(&mut renderer, &sky_image)?;
    // On the GPU now. The copy here is 32 MB for a 4000x2000 panorama, and nothing reads it
    // again: it used to be kept only so a later change had somewhere to be put.
    drop(sky_image);
    // Deliberately not decided here. Which axis convention applies is a fact about the
    // headset, so it cannot be settled before one is open — see `settle_axes`, called from
    // the rebuild loop below.
    let stored = spatiand_track::config::load_axes();
    let mut calibration: Option<Calibration> = None;
    // The other measurement, the magnetometer's: one of the two at a time, as each has the view,
    // the head and B for itself.
    let mut compass: Option<Compass> = None;
    let mut tracker = HeadTracker::new(
        stored.unwrap_or(AxisMap::XREAL_AIR),
        TrackerConfig::default(),
    );
    // The gyro offset and the magnetometer's own field, from last time and for next time.
    let mut sensor_memory = spatiand_track::SensorMemory::new();
    // Whether the glasses are on a head, which dictation stops by.
    let mut wear = spatiand_track::Wear::default();
    // Windows that arrived before their app id was set, still to be matched to a sink.
    let mut awaiting_app_id: Vec<(usize, Option<u32>, std::time::Instant)> = Vec::new();
    // Raw samples to a file, when the session environment asks: see `imu_record`.
    let mut imu_recorder = crate::imu_record::Recorder::from_env();

    // Page-flip completion drives the render loop.
    //
    // A queued frame stays "pending" until the flip completes and we acknowledge it with
    // frame_submitted(). Skipping that acknowledgement does not fail loudly - the first frame
    // scans out and then nothing ever presents again, which looks like the display going
    // blank a moment after start. That was real: the test pattern showed red for an instant
    // and then went dark.
    // Keyed by CRTC, not a single flag. With two screens the flip completions interleave, and
    // a shared flag lets one screen consume the other's -- after which the compositor believes
    // a flip is still outstanding and never presents again. That failure is silent and looks
    // like the second screen having simply stopped.
    let vblank: Rc<RefCell<HashSet<crtc::Handle>>> = Rc::new(RefCell::new(HashSet::new()));
    let vblank_signal = vblank.clone();
    event_loop
        .handle()
        .insert_source(drm_notifier, move |event, _, _| match event {
            DrmEvent::VBlank(crtc) => {
                vblank_signal.borrow_mut().insert(crtc);
            }
            DrmEvent::Error(e) => log::error!("drm error: {e}"),
        })
        .map_err(|e| format!("could not register the drm source: {e}"))?;

    // Registered once, outside the session loop: the DRM device outlives any individual
    // output, and re-registering on every hotplug would try to move a source that has
    // already been consumed.
    // Rebuild the output whenever the glasses come or go.
    //
    // The Wayland state - clients, their surfaces, the window layout - lives in `runtime`,
    // outside this loop, so it survives a rebuild untouched. That is what lets the desktop
    // and its apps be retained while the glasses are unplugged: only the output is torn
    // down and recreated, never the session.
    loop {
        // Re-open on every rebuild. The device may have just appeared, and a handle from a
        // previous session refers to hardware that has since been unplugged.
        //
        // The old handle is let go of *first*, here, for every way of getting round to this
        // line: `hmd = open_any()` opens the new one before dropping the old, and the old one's
        // Drop then stops the stream the new one started (see where `hmd` is declared). Most
        // rebuilds had already cleared it; the ones that had not -- a display arriving for
        // glasses that were on USB, the sidecar's rebuild, the two retries below -- came back
        // with glasses that sent nothing until the IMU watchdog rebuilt everything again.
        hmd = None;
        // Head movements half made on glasses that have gone, or gone and come back, are nothing
        // to go on with.
        crate::compass::put_away(&mut compass, &mut tracker);
        // A headset the frame loop found it could open again (see `reopened`) is this one: it
        // is not opened twice.
        let opened = match reopened.take() {
            Some(h) => Ok(h),
            None => spatiand_hmd::open_any(),
        };
        hmd = match opened {
            Ok(h) => {
                log::info!("headset: {}", h.info().name);
                settle_axes(h.info(), stored, &mut tracker, &mut calibration);
                sensor_memory.restore(&h.info().name, &mut tracker);
                dictation.glasses(wear.forget());
                // Once, here, rather than on the sidecar's poll: an MCU exchange blocks for up
                // to 1.5 s waiting for its ack, and the render loop cannot afford that twice a
                // second. A headset that will not answer simply has no slider.
                let mut h = h;
                levels.glasses = match h.brightness() {
                    Ok(level) => {
                        log::info!("glasses brightness {:.0}%", level * 100.0);
                        Some(level)
                    }
                    Err(e) => {
                        log::info!("no glasses brightness control ({e})");
                        None
                    }
                };
                had_headset = true;
                Some(h)
            }
            Err(e) => {
                log::info!("no headset ({e}); showing the waiting screen");
                None
            }
        };

        // --- pick a connector, at its native mode ---
        //
        // Every failure from here to the end of setup is *retried*, not propagated. Unplugging
        // the glasses tears the connector out from under this loop mid-rebuild, and treating
        // that as fatal ended the whole session - which is exactly the opposite of what
        // unplugging should do. Whatever went wrong, the right answer is to wait and look
        // again.
        // Whether the headset is on the USB bus is read once, here, for both the connector
        // chosen and the baseline the presence check below compares with
        // (`built_with_glasses`): read twice, a cable pulled between the two kept the glasses'
        // connector yet set the baseline to "absent", so the check saw nothing change and the
        // waiting screen stayed on a dead connector.
        let glasses_on_usb = spatiand_hmd::is_present();
        let Some((connector_info, crtc, mode)) = pick_output(&drm, glasses_on_usb) else {
            log::warn!("no usable connector right now; waiting for one");
            dictation.no_room();
            std::thread::sleep(Duration::from_millis(500));
            event_loop.dispatch(Some(Duration::from_millis(50)), runtime)?;
            // No window has a place here for its sound.
            crate::heard::been_round();
            continue;
        };
        let (w, h) = mode.size();
        log::info!(
            "output: {}-{} at {w}x{h}@{}",
            connector_info.interface().as_str(),
            connector_info.interface_id(),
            mode.vrefresh()
        );

        // Two facts shape everything drawn below.
        //
        // `on_glasses` decides stereo versus mono. It is about the *connector*, not the USB side:
        // an external display with a headset attached is the only thing that can show a
        // side-by-side pair usefully. Rendering stereo onto the Deck's own screen produces two
        // squashed copies, which is exactly what happened before this distinction existed.
        let internal = matches!(
            connector_info.interface(),
            connector::Interface::EmbeddedDisplayPort | connector::Interface::LVDS
        );
        // The two halves of a pair of glasses fail independently, and when only the USB half
        // arrives the result is genuinely baffling: the headset answers, so head tracking works
        // and the world turns when you turn -- but it turns on the Deck's own screen while the
        // glasses stay black. That reads as Spatiand having put the world in the wrong place,
        // which is why this says out loud that the picture never had anywhere else to go.
        //
        // `pick_output` already prefers any external connector, so reaching here with a headset
        // open means there was no external connector to prefer.
        if internal && hmd.is_some() {
            log::warn!(
                "the headset is connected over USB, but no external display is: the glasses' \
                 DisplayPort side has not come up, so the world is on the Deck's own panel"
            );
            log::warn!(
                "  this is a link, not a setting. Check the cable actually carries video -- \
                 plenty of USB-C cables are data-only -- that it is fully seated, and that the \
                 glasses are awake rather than asleep"
            );
        }

        // The Deck's panel is mounted in portrait: 800x1280 with the top of the image along the
        // long edge. Anything drawn for it has to be rolled a quarter turn or it reads sideways.
        let portrait = h > w;
        if portrait {
            log::info!("output is portrait ({w}x{h}); rotating content a quarter turn");
        }

        let surface = match drm.create_surface(crtc, mode, &[connector_info.handle()]) {
            Ok(s) => s,
            Err(e) => {
                // Almost always "the display just went away". Retry rather than quit.
                log::warn!("could not create a surface ({e}); retrying");
                dictation.no_room();
                std::thread::sleep(Duration::from_millis(500));
                // Nor has any here.
                crate::heard::been_round();
                continue;
            }
        };
        let allocator = GbmAllocator::new(
            gbm.clone(),
            GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT,
        );
        let formats = renderer.egl_context().dmabuf_render_formats().clone();

        let output = Output::new(
            format!(
                "{}-{}",
                connector_info.interface().as_str(),
                connector_info.interface_id()
            ),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: "Spatiand".into(),
                model: "DRM".into(),
            },
        );
        let output_mode = OutputMode {
            size: (w as i32, h as i32).into(),
            refresh: (mode.vrefresh() * 1000) as i32,
        };
        // Not advertised to clients, and that is the point. This output is the *scanout*: the
        // glasses' 3840x1080 framebuffer, half of it per eye. Telling an application that its
        // screen is 3840x1080 is how Kodi ended up laying itself out for a display twice as
        // wide as the world and then having it squeezed onto a quad. Clients see
        // `state.screen` instead, whose mode is the size of a window.
        //
        // This also retires an old bug rather than working around it: a `GlobalId` is a handle
        // and not a guard, so every display rebuild used to leave another stale output on
        // offer -- and a session that started before the glasses were plugged in went on
        // advertising the Deck's own 800x1280 portrait panel for the rest of its life.
        // There is nothing to leak now, because nothing is created.
        output.change_current_state(
            Some(output_mode),
            Some(Transform::Normal),
            None,
            Some((0, 0).into()),
        );
        output.set_preferred(output_mode);

        let mut compositor: DrmCompositor<
            GbmAllocator<DrmDeviceFd>,
            GbmFramebufferExporter<DrmDeviceFd>,
            (),
            DrmDeviceFd,
        > = DrmCompositor::new(
            // Auto, not Static.
            //
            // A static mode source is fixed at construction, and construction has to happen
            // before the stereo switch (the link must be up first). Adopting 3840x1080 later
            // with use_mode resizes the surface and swapchain but leaves a static source
            // still reporting 1920 - so the compositor composites into the left half of the
            // framebuffer and never writes the right. The symptom is a perfect left eye and
            // a black right eye, which looks like a stereo bug rather than a sizing one.
            //
            // Auto follows the Output, so updating the output's mode after use_mode keeps
            // everything in step.
            smithay::output::OutputModeSource::Auto(output.clone()),
            surface,
            None,
            allocator,
            GbmFramebufferExporter::new(gbm.clone(), None),
            [Fourcc::Argb8888, Fourcc::Xrgb8888],
            formats,
            drm.cursor_size(),
            Some(gbm.clone()),
        )?;

        // --- the sidecar, on whatever screen the glasses are not using ---
        //
        // Only when the glasses have an external connector: with no headset the world is
        // already on the panel, and a sidecar competing for it would leave nowhere to show the
        // "plug in your glasses" prompt.
        let mut sidecar_surface: Option<SidecarSurface> = None;
        if !internal {
            match build_sidecar(&mut drm, &gbm, &mut renderer, connector_info.handle(), crtc) {
                Ok(Some(side)) => {
                    log::info!(
                        "sidecar on {} at {}x{}",
                        side.name,
                        side.size.0,
                        side.size.1
                    );
                    sidecar_surface = Some(side);
                }
                Ok(None) => log::info!("no second connector for a sidecar"),
                Err(e) => log::warn!("could not bring up the sidecar ({e}); carrying on"),
            }
        }
        let mut sidecar_ui = sidecar_surface
            .as_ref()
            .map(|s| crate::sidecar::Sidecar::new(scene.white_texture(), s.size));
        // The window shown on the panel in place of the dashboard, if one is
        // (`crate::sidecar::Shown`); offered where there is a panel to show it on.
        let mut on_screen: Option<smithay::desktop::Window> = None;
        if sidecar_ui.is_some() {
            shell.offer_screen();
        } else {
            shell.withdraw_screen();
        }
        // Whether the panel is asleep. Made here, inside the rebuild loop, so a panel that is
        // rebuilt -- which lights it -- is never one this still believes is dark.
        let mut screen_sleep = crate::screen_sleep::ScreenSleep::new();

        // From here the panel says what is happening. Six seconds of two black screens reads
        // as a machine that has hung, and the first thing anyone does with a hung machine is
        // press something. See `crate::startup` for where the six seconds actually go.
        //
        // A macro rather than a closure: a closure would have to capture the renderer, the
        // event loop and the runtime for the whole of setup, and every one of them is needed
        // by the setup itself a few lines later.
        macro_rules! say {
            ($stage:expr) => {
                if let (Some(side), Some(ui)) = (sidecar_surface.as_mut(), sidecar_ui.as_ref()) {
                    show_startup_stage(
                        &mut renderer,
                        &mut text,
                        &mut scene,
                        side,
                        ui,
                        &vblank,
                        event_loop,
                        runtime,
                        $stage,
                    );
                }
            };
        }
        say!(crate::startup::Stage::Link);

        let mut pending_flip = false;
        // Pictures asked for, each waiting for the frame it is taken from: one drawn with no
        // menu of the room's in it. See `crate::shot`.
        let mut shots = crate::shot::Shots::default();
        // A video being recorded of these displays. Belongs to them: rebuilt, it stops.
        let mut recorder: Option<crate::record::Recorder> = None;
        // A window's own menu: what its rows owe this loop, and the recording of one window
        // alone with the buffer that window is drawn into for it (`crate::window_menu`).
        let mut window_tools = crate::window_menu::Tools::default();
        let mut window_recorder: Option<(crate::record::Recorder, crate::window_menu::Canvas)> = None;
        // And is said to have stopped, as the Beam Pro's loop says it: the one before a rebuild
        // was dropped, which finishes its file, but the menu went on offering to stop it -- and
        // choosing that started another -- while the sound engine kept filling its track.
        shell.set_recording(false);
        spatial_audio.record(None);

        // Present one blank frame before doing anything else.
        //
        // Creating a DrmSurface does NOT perform a modeset - that happens on the first atomic
        // commit. Without this the "switch to stereo after the link is up" ordering below is a
        // lie: the link is still down, the MCU acks into the void, and no wider mode ever
        // appears. This costs one black frame and is the difference between 1920x1080 and
        // 3840x1080.
        {
            let empty: &[TextureRenderElement<GlesTexture>] = &[];
            compositor.render_frame(
                &mut renderer,
                empty,
                Color32F::from([0.0, 0.0, 0.0, 1.0]),
                FrameFlags::DEFAULT,
            )?;
            compositor.queue_frame(())?;
            // Let the link finish training before asking the glasses to renegotiate.
            std::thread::sleep(Duration::from_millis(600));
            event_loop.dispatch(Some(Duration::from_millis(50)), runtime)?;
            // Acknowledge this frame properly rather than discarding its completion.
            //
            // Clearing the flag without calling frame_submitted() leaves DrmCompositor believing
            // a flip is still outstanding, so it never flips again: the loop draws one frame and
            // then waits forever for a vblank that cannot arrive. From outside that is
            // indistinguishable from "the renderer draws nothing" - the display just stays blank
            // - which is exactly how it presented.
            if vblank.borrow_mut().remove(&crtc) {
                let _ = compositor.frame_submitted();
            } else {
                // No completion seen yet; let the main loop handle it as a normal pending flip.
                pending_flip = true;
            }
            log::info!("link up (blank frame presented)");
        }
        // The long one: the glasses are told to become a side-by-side display and the wider
        // mode turns up on the connector when it turns up. Two seconds of nothing, measured,
        // and the only stage where saying which box is busy is also the diagnosis -- a buddy
        // stuck here has glasses answering over USB that will not switch, which is a cable.
        say!(crate::startup::Stage::Stereo);

        // --- stereo negotiation, after the link is up ---
        //
        // This ordering is the whole trick, and it took a while to see. Stopping the display
        // manager brings the DisplayPort link DOWN - the connector drops to reporting 800x600
        // with no EDID. Sending the glasses a side-by-side command in that state gets a perfectly
        // happy MCU ack and changes nothing, because there is no link to renegotiate. The mode
        // never appears and Spatiand settles for 1920x1080.
        //
        // So: modeset first at the native mono mode, which brings the link up, and only then ask
        // the glasses to switch. The 3840x1080 mode appears on the connector a moment later and
        // we adopt it with use_mode.
        let mut w = w;
        let mut h = h;
        let mut on_glasses = false;
        if !internal {
            if let Some(x) = hmd.as_mut() {
                // Force a real transition: mono first, then stereo.
                //
                // Writing the mode the glasses are already in is a no-op. They ack it happily,
                // R_DISP_MODE reads back the right value, and *nothing renegotiates* - so the
                // connector keeps advertising whatever timing it learned at link-up and
                // 3840x1080 never appears. Since our own shutdown path sets mono, and a crash
                // leaves them in stereo, the glasses can easily already be in the target mode
                // when we start.
                //
                // Captured on hardware: from 0x01 (2D) the switch publishes 3840x1080 within two
                // seconds; from 0x04 (already stereo) it publishes nothing, indefinitely.
                if let Err(e) = x.set_display_mode(DisplayMode::Mono) {
                    log::warn!("could not force mono before switching ({e})");
                }
                std::thread::sleep(Duration::from_millis(800));
                match x.set_display_mode(DisplayMode::Stereo) {
                    Ok(m) => log::info!("headset display mode -> {m:?}"),
                    Err(e) => log::warn!("could not switch to stereo ({e}); staying mono"),
                }
                // Ask the *headset* how wide one eye is, not the connector.
                //
                // This used to pass `w`, the mode we had just picked, which is the widest the
                // connector advertises. That is right exactly once — on a cold start, where
                // the glasses are in 2D and the widest mode is the mono one. After a hot
                // reconnect it is wrong and self-defeating: the connector still lists the
                // 3840x1080 it learned during the previous stereo session, so `w` came back as
                // 3840 and this then waited for a mode at least 7680 wide. Nothing is ever that
                // wide, so it timed out after ten seconds every single time, reported that the
                // glasses "never advertised a double-width mode", and left the session in mono
                // while the rebuild loop above started it all over again.
                //
                // `per_eye` is a fact about the hardware and does not drift with whatever the
                // connector happens to be advertising right now.
                let mono_width = x.info().per_eye.0 as u16;
                log::info!(
                    "looking for a stereo mode at least {}px wide (one eye is {}px; connector currently offers {}px)",
                    mono_width.saturating_mul(2),
                    mono_width,
                    w
                );
                if let Some(stereo_mode) =
                    wait_for_stereo_mode(&drm, connector_info.handle(), mono_width)
                {
                    let (sw, sh) = stereo_mode.size();
                    log::info!(
                        "stereo mode {sw}x{sh}@{} appeared; adopting",
                        stereo_mode.vrefresh()
                    );
                    match compositor.use_mode(stereo_mode) {
                        Ok(()) => {
                            w = sw;
                            h = sh;
                            on_glasses = true;
                            // The compositor's mode source follows this; without it the
                            // composited area stays the old size.
                            let adopted = OutputMode {
                                size: (sw as i32, sh as i32).into(),
                                refresh: (stereo_mode.vrefresh() * 1000) as i32,
                            };
                            output.change_current_state(Some(adopted), None, None, None);
                            output.set_preferred(adopted);
                        }
                        Err(e) => log::warn!("could not adopt the stereo mode ({e}); staying mono"),
                    }
                } else {
                    log::warn!("the glasses never advertised a double-width mode; staying mono");
                }
            }
        }
        log::info!("presenting at {w}x{h}, stereo: {on_glasses}");
        runtime.state.set_display_stereo(on_glasses);
        say!(crate::startup::Stage::World);
        // Now that there is a renderer, clients can be offered dmabuf -- the formats come from
        // it, and there is nothing truthful to advertise before it exists.
        crate::dmabuf::advertise(&mut runtime.state, &renderer);
        // How long one frame is, for the predicted display time. Read from the mode rather
        // than assumed, because it is 72 Hz on the glasses and something else on a panel.
        let frame_ns: i64 = output
            .current_mode()
            .map(|m| 1_000_000_000_000i64 / m.refresh.max(1) as i64)
            .unwrap_or(1_000_000_000 / 60);
        // Read the panel's brightness *after* the mode switch, not before it.
        //
        // It is read once when the headset opens, which is early enough to have something to
        // draw and too early to be right: going mono and back to stereo makes the glasses
        // re-light their panel, and what they come back at is not what they were at. The
        // slider then said "dim" while the glasses were plainly bright, and the first thing a
        // drag did was dim them to match the handle. This is the reading that agrees with what
        // is in front of the buddy's eyes.
        //
        // It may still be early -- when the panel re-lights is the glasses' business, and the
        // stereo mode appearing on the connector does not say it has happened. That is covered
        // from the other side: the glasses' MCU thread reads the brightness again shortly after
        // the switch and every couple of seconds after that, and any change arrives in the
        // frame loop as `HmdEvent::Brightness`.
        if let Some(x) = hmd.as_mut() {
            match x.brightness() {
                Ok(level) => {
                    if levels.glasses != Some(level) {
                        log::info!(
                            "glasses brightness settled at {:.0}% after the mode switch",
                            level * 100.0
                        );
                    }
                    levels.glasses = Some(level);
                }
                // Not cleared: a read that fails here after one that worked at open is a busy
                // MCU, not a headset without the control.
                Err(e) => log::info!("could not re-read the glasses brightness ({e})"),
            }
        }
        // Clients are told how often the world is redrawn, but never how large it is: their
        // screen is a window. Getting the rate right matters to anything that picks a frame
        // cadence -- a player told 60 while the glasses run at 72 judders.
        if let Some(m) = output.current_mode() {
            runtime.state.set_screen_refresh(m.refresh);
        }

        // --- scene setup ---
        let stereo = StereoConfig {
            h_fov_deg: hmd.as_ref().map(|x| x.info().h_fov_deg).unwrap_or(40.0),
            ipd_m: hmd
                .as_ref()
                .map(|x| x.info().default_ipd_mm)
                .unwrap_or(63.0)
                / 1000.0,
            per_eye: if on_glasses {
                (w as u32 / 2, h as u32)
            } else {
                (w as u32, h as u32)
            },
            ..Default::default()
        };

        // The scene is drawn here with raw GL, then handed to DrmCompositor as one element.
        //
        // We own the framebuffer object rather than using `Renderer::bind`. Smithay's
        // `bind_texture` creates an FBO, checks it is complete, and then *unbinds* it — the FBO
        // is only made current when smithay itself renders. Raw GL calls issued afterwards
        // therefore land on framebuffer 0, which in a DRM/GBM context has no surface behind it,
        // and every call fails with GL_INVALID_FRAMEBUFFER_OPERATION while the screen stays
        // black. Attaching our own FBO to the same texture is the fix.
        let frame_target: GlesTexture =
            renderer.create_buffer(Fourcc::Abgr8888, (w as i32, h as i32).into())?;
        let target = renderer
            .with_context(|gl| unsafe { crate::gl::Framebuffer::over(gl, frame_target.tex_id()) })?
            .map_err(|e| format!("the scene's {e}"))?;
        let target_fbo = target.id();
        log::info!("scene framebuffer {target_fbo} ready at {w}x{h}");

        log::info!(
            "running; clients can connect with WAYLAND_DISPLAY={}",
            runtime.state.socket_name
        );

        // Frame accounting. "Blank" has two very different causes - a loop that presents once
        // and stalls, versus one running at full rate drawing nothing visible - and they are
        // indistinguishable from the outside. Counting is the only way to tell them apart
        // without asking someone to stare at the glasses.
        let mut frames = 0u32;
        let mut skipped = 0u32;
        // Scene draws, which should match frames presented: see the draw under `flip_waiting`.
        let mut draws = 0u32;
        let mut last_report = std::time::Instant::now();
        // Presentation feedback for the frame currently on its way to the glass, answered
        // when its flip completes. See `Spatiand::take_presentation_feedback`.
        let mut in_flight: Vec<smithay::wayland::presentation::PresentationFeedbackCallback> =
            Vec::new();
        // What the hands were doing last frame, so "a hand moved" can be told from "the pads
        // were read again". See `crate::attention::Hands`.
        let mut last_hands = crate::attention::Hands::default();
        // For the idle-fade clock, which needs a frame delta rather than a frame count.
        let mut last_tick = std::time::Instant::now();

        // What the output was built for. If reality diverges, rebuild.
        //
        // Presence, **not** `on_glasses`. Those are different questions and conflating them
        // cost a session: `on_glasses` is true only once a double-width mode has actually been
        // negotiated, while the presence check below asks whether the headset is on the USB
        // bus at all. A headset that is plugged in but fails to advertise stereo — which is
        // what a flapping cable produces, since the mode exchange needs the device to stay
        // still for a couple of seconds — therefore read as "present != built_for_glasses"
        // forever, and rebuilt the output every time round. Each rebuild tears down and
        // recreates the surfaces for *both* connectors, so the Deck's own panel flickered once
        // per cycle, and the session never settled long enough to draw anything.
        let built_with_glasses = glasses_on_usb;
        let mut last_presence_check = std::time::Instant::now();
        // Whether a headset on the bus has already been said not to open, so it is said once.
        let mut reopen_failed = false;
        // When the output was last rebuilt, so a device that is flapping cannot drive a rebuild
        // loop. A rebuild costs the better part of twenty seconds — mode forcing, link-up, and
        // up to ten seconds waiting for a stereo mode to appear — so without a floor here a
        // headset dropping every thirty seconds keeps the compositor permanently mid-rebuild.
        let last_rebuild = std::time::Instant::now();
        // Reset per rebuild: a freshly opened headset has not sent anything yet, and counting
        // from before it existed would trip the watchdog immediately.
        let mut last_imu = std::time::Instant::now();
        // Where the window is whose application's menu is open, for the menu to open over it.
        let mut app_menu_at: Option<(f64, f64)> = None;

        while runtime.state.running {
            // --- input ---
            //
            // Polled once a frame and read from a snapshot, so the menus, the pointer and the
            // two-thumb gesture all see the same instant. Reading the device separately for
            // each would let them disagree about whether a thumb is down.
            let mut shell_events: Vec<ShellEvent> = std::mem::take(&mut pointed_events);
            // A window that closed under its own menu takes the menu with it, before a press is read.
            shell_events.extend(crate::window_menu::gone_with_its_window(&runtime.state, &mut shell));
            // A Mac window's application menus, a level at a time as its host reads them
            // (`remote::menu`), as in the Beam Pro's and the Mac's room.
            match crate::remote::menu::said() {
                Some(crate::remote::menu::Said::Level { title, rows }) => {
                    shell.open_app_menu(&title, &rows);
                    // Over the window it is the menu of, not wherever the buddy happens to look.
                    let (yaw, pitch) =
                        app_menu_at.unwrap_or_else(|| crate::window::facing(tracker.recentred_orientation()));
                    scene.anchor_menu_at(Mode::AppMenu, yaw, pitch);
                }
                Some(crate::remote::menu::Said::Done) => {
                    shell.close_app_menu();
                    scene.forget_anchor();
                }
                None => {}
            }
            let mut pads: Option<spatiand_input::ControllerState> = None;
            // Hold the sound device open exactly while a keyboard is up and clicking is on.
            // The stream has to be fed without gaps to be reliable -- see `click` -- and that
            // is a wakeup every few milliseconds, which is not a thing to leave running through
            // a session nobody types in.
            clicks.wanted(
                keyboard.click
                    && (keyboard.open
                        || sidecar_ui
                            .as_ref()
                            .is_some_and(|ui| ui.page() == crate::sidecar::Page::Keyboard)),
            );

            // Whether there is anywhere the buddy can actually look at the world, and if not,
            // which half is missing. Everything below reads this rather than asking about the
            // headset directly: the case that was wrong for months is the one where the headset
            // is *present* and there is still nothing to show.
            let missing = if hmd.is_none() {
                Some(crate::waiting::Missing::Headset)
            } else if internal {
                Some(crate::waiting::Missing::Picture)
            } else {
                None
            };
            // The waiting screen is no room: nothing on it would say that the microphone is open.
            if missing.is_some() {
                dictation.no_room();
            }

            // Always `None`: the two-thumb move-and-scale gesture is computed below and then
            // discarded, so the code that reads this never runs.
            //
            // **Kept on purpose, and not to be deleted.** It was tried on hardware for
            // resizing windows and was not effective enough to leave switched on, but the
            // geometry is correct and tested and the intent is to come back to it. What is
            // missing is not the maths -- it is the decision about when a two-thumb gesture
            // should outrank the two cursors, which is a question for a headset and a pair of
            // hands, not for a compiler.
            let two_handed: Option<spatiand_input::GestureDelta> = None;
            let mut leaving = false;
            // Asked for from the HUD, or over a signal -- see `shutdown::picture_requested`.
            if crate::shutdown::picture_requested() {
                shell_events.extend(shots.ask(&mut shell));
            }
            // Likewise for starting or stopping a recording.
            let mut record_toggle = crate::shutdown::record_requested();
            // "Show this window on the screen", chosen or chosen again.
            let mut screen_toggle = false;
            if let Some(c) = controller.as_mut() {
                c.poll();
                // A button that was already down when this screen appeared does not count.
                // Spatiand is started *with* a button, and that press is still being held a
                // moment later when the waiting screen comes up -- so without this the session
                // can end itself before the buddy has looked up, which is indistinguishable
                // from never having started. Arming on the first frame with nothing held is
                // what separates "still holding what launched me" from "reaching for the exit".
                //
                // Every wait starts like that, not only the first: a link that drops in the middle
                // of a game -- X8 is a heavy start for the USB-C port -- finds the buddy holding
                // the very controls they were playing with, and two seconds of that ended the
                // session and the game with it.
                if missing.is_some() && !was_waiting {
                    leave_hold.wait_begins();
                }
                was_waiting = missing.is_some();
                // Leaving is a hold, never a press, whether or not anything is open.
                //
                // These used to be two cases: with nothing yet open there was nothing to lose, so
                // any button backed out. What that missed is that "nothing to lose" is about the
                // *cost* of leaving, while what makes an accidental exit read as a crash is that
                // it was not meant -- and that is the same either way. It was duly reported as
                // one: Spatiand started, showed the waiting screen, and quit a second later when
                // a button was pressed.
                //
                // A USB-C link that drops rarely stays dropped -- the observed case came back
                // nine seconds later on its own -- so the right behaviour while waiting is to
                // keep waiting.
                match leave_hold.frame(
                    leave_button_held(c.state()),
                    missing.is_some(),
                    std::time::Instant::now(),
                    spatiand_hmd::is_present,
                ) {
                    Some(Leave::Now) => {
                        log::info!(
                            "button held for {}s while waiting — returning to the desktop",
                            HOLD_TO_LEAVE.as_secs()
                        );
                        leaving = true;
                    }
                    Some(Leave::GlassesChanged { came: true }) => {
                        log::info!("the glasses came back while a button was held; not leaving");
                    }
                    Some(Leave::GlassesChanged { came: false }) => {
                        log::info!("the glasses went while a button was held; not leaving");
                    }
                    None => {}
                }

                // While waiting, the hold above is all a button does.
                if missing.is_none() {
                    let pointing = c.state().right_pad.touched && !shell.menu_is_open();
                    for control in c.pressed() {
                        // While a thumb is on the pad, A/B/X are mouse buttons rather than
                        // menu keys. Letting them be both means every click also opens or
                        // closes something.
                        if pointing
                            && matches!(
                                control,
                                spatiand_input::Control::A
                                    | spatiand_input::Control::B
                                    | spatiand_input::Control::X
                            )
                        {
                            continue;
                        }
                        // Calibration owns B while it runs. It takes over the whole view and
                        // drives itself on timers, so the shell's menus are unreachable
                        // anyway - and without this there is no way to abandon a run.
                        if *control == spatiand_input::Control::B && calibration.is_some() {
                            match calibration.as_mut() {
                                Some(c) if c.is_finished() => calibration = None,
                                Some(c) => c.cancel(),
                                None => {}
                            }
                            continue;
                        }
                        // And so does the magnetometer's measurement, for the same reasons.
                        if *control == spatiand_input::Control::B
                            && crate::compass::put_away(&mut compass, &mut tracker)
                        {
                            continue;
                        }
                        // In the world, the D-pad belongs to whatever window has focus.
                        //
                        // It used to move focus between windows instead, which meant an
                        // application that wants arrow keys -- a media centre, a file list,
                        // anything driven from a sofa -- could not be driven at all.
                        //
                        // Cycling windows went to the shoulder bumpers for a while, which is
                        // where every tabbed thing puts "previous" and "next". They have since
                        // been given back: the shoulders are two of the buttons a game wants
                        // most, and stepping blind through a ring of windows meant looking at
                        // each one to find out where you were. Both problems are the window
                        // switcher's now -- a paddle, and a list you can read.
                        //
                        // It is now exactly what that grew into: every control belongs to the
                        // focused application's controller layout, run below with the rest of
                        // the controls and forwarded without the application knowing -- see
                        // `crate::controls`. Only the menus are decided here.
                        if let Some(intent) = intent_for(*control) {
                            // The switcher's list is stale the moment anything is launched or
                            // closed, so it is rebuilt on the way in rather than kept up to
                            // date. This is also what lets the shell decline to open with
                            // nothing open.
                            if intent == spatiand_shell::Intent::ToggleSwitcher {
                                shell.set_windows(crate::remote::with_offered(runtime.state.open_windows()));
                            }
                            if let Some(event) = shell.handle(intent) {
                                shell_events.push(event);
                            }
                        }
                    }
                    // Held, the D-pad goes on moving through a menu -- a long list, a slider,
                    // the controller editor -- as a held arrow key would.
                    let held = shell
                        .menu_is_open()
                        .then(|| {
                            crate::input_map::held_direction(c.state().buttons)
                                .or(controls.pad_held_direction())
                        })
                        .flatten();
                    if let Some(intent) = nav_repeat.tick(held, std::time::Instant::now()) {
                        if let Some(event) = shell.handle(intent) {
                            shell_events.push(event);
                        }
                    }
                    let input = *c.state();
                    // Two thumbs down is a window gesture and takes the pads away from the
                    // pointer. Running both at once sends the laser racing across the world
                    // while you are resizing something.
                    // The two-thumb gesture still takes precedence for *scaling*, but the
                    // cursors stay visible through it: hiding them mid-gesture makes it
                    // impossible to see what is being resized.
                    // Updated so the gesture keeps its own state consistent, and dropped: see
                    // `two_handed` above for why nothing consumes it yet.
                    let _two_handed = gesture.update(&input.left_pad, &input.right_pad);
                }
            }

            // The window the layout says is focused is the window the keyboard talks to.
            // Cheap and idempotent: it does nothing at all on a frame where focus has not
            // moved. See `Spatiand::settle_keyboard_focus`.
            runtime.state.hide_vr_companions();
            runtime.state.settle_keyboard_focus();
            runtime.state.fit_screen_to_windows();

            // --- the controller layout ---
            //
            // Every controller there is -- the Deck, a Bluetooth pad, the glasses -- through the
            // layout of whatever is in front of the buddy, into one virtual gamepad plus keys
            // and a mouse. The layout is chosen again only when focus moves, since choosing it
            // reads the window's process environment for a Steam game's id.
            {
                // With nothing focused, the application that is the room: it fills the whole
                // field, so it is what the buddy is in front of, and a pad that went nowhere
                // the moment focus was lost -- to a recentre, to another window closing --
                // left an avatar that would not walk while the pointer still worked.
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
                        None => controls.focus(
                            spatiand_mapper::AppKey::App(String::new()),
                            "the desktop",
                        ),
                    }
                }
            }
            let own_input = controller.as_ref().map(|c| *c.state());
            let snapshot = controls.gather(own_input.as_ref());
            // **The room reads the thumbs held still**: one resting on a button no longer shakes
            // the pointer on it with every heartbeat, nor one drawn slowly up the pad the page.
            // The pointer, the wheel, the menus and the keyboard all read these. After `gather`:
            // a game's layout reads the pads as they are.
            //
            // **And a PlayStation pad's touchpad moves the pointer as a mouse does**, by how far
            // the thumb slides, as on the phone and the Mac (`spatiand_input::touchpad`): in the
            // world and in the menus, for as long as the Deck's own right pad is not in use.
            let mut deck_input = room_pads.frame(
                own_input.as_ref(),
                controls.touchpad().filter(|t| t.touched || t.clicked),
                std::time::Instant::now(),
            );
            // Rested under a menu, on the waiting screen and through calibration: a game must
            // never be left holding a button that was pressed to work a menu.
            let measuring = calibration.is_some() || compass.is_some();
            let layout_resting = shell.menu_is_open() || missing.is_some() || measuring;
            let delivery = controls.step(&snapshot, layout_resting);
            // The same report the local device was given goes to whichever host owns the
            // window in front. A remote game is played exactly as a local one is.
            let focused_app_id = runtime
                .state
                .space
                .elements()
                .find(|w| runtime.state.layout.is_focused(w))
                .cloned()
                .or_else(|| crate::pointer::room_window(&runtime.state))
                .and_then(|w| runtime.state.app_id_of(&w));
            remotes.pad(focused_app_id.as_deref(), pad_state(&controls.report()));
            if let Some((strong, weak)) = controls.rumble().or_else(|| remotes.rumble()) {
                if let Some(c) = controller.as_ref() {
                    c.rumble(strong, weak);
                }
            }
            // A Bluetooth pad's guide button is its STEAM button, and held, its `⋯`.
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
            // And its D-pad, A, B, X and Y work a menu as the Deck's do. In the world they are the
            // layout's, like every other button on it.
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
                // A layout's volume keys are the rocker's: the room's, and no window's.
                let turn = |key| mixer.send(crate::volume_keys::Change::Key(key));
                if volume_repeat.take(*code, *pressed, std::time::Instant::now(), turn) {
                    continue;
                }
                let now = started.elapsed().as_millis() as u32;
                send_key_state(&mut runtime.state, *code, *pressed, now);
            }
            // The trackpads are always the pointer, in every application and every layout. They
            // were briefly a layout's to take, and a game's layout took them: opening OpenTTD
            // left the buddy with no way to point at anything, including the menus that would
            // have undone it. A trigger the layout uses as a trigger is a different matter, and
            // reads as unpulled to the pointer so it does not also click with it
            // (`spatiand_input::PointerTriggers`, where the buttons are read below).
            if let Some(input) = deck_input {
                // A menu that wants text is the exception to "a menu takes the pads": the pointer
                // is how the keyboard under it is typed on, and without it there is nothing to
                // aim with (Remote computers, adding an address).
                if !shell.menu_is_open() || shell.wants_text() {
                    pads = Some(input);
                }
            }

            force_close.tick(
                &mut runtime.state,
                &shell,
                &remotes,
                menu_keys.y_held()
                    || controller.as_ref().is_some_and(|c| c.state().buttons.is_down(spatiand_input::Control::Y))
                    || controls.pad_holds(spatiand_input::Control::Y),
            );

            shell_events.extend(typed_event.take());
            remotes.tick(&mut runtime.display_handle, &mut prefs, &mut shell);
            runtime.state.quiet_hosts = remotes.quiet();

            // --- the clipboard ---
            //
            // What the hosts said, what the board says back, and what the protocol handlers
            // put down since the last turn. See `crate::clipboard::exchange`.
            if let Some(control) = &control {
                control.serve(&mut runtime.state);
            }
            crate::clipboard::exchange(&mut remotes, &mut runtime.state);
            crate::remote::open_links(&remotes, &mut runtime.state);
            if let Some(command) = bluetooth.tick(&mut shell) {
                if let Err(e) =
                    spatiand_platform::launch(&command, &runtime.state.socket_name, &[])
                {
                    log::warn!("could not open the Bluetooth wizard: {e}");
                }
            }
            // hemera's answer to the AI card, once it has come.
            ai_card.tick(&mut shell);
            // The address page wants the keyboard, so it gets it, and gives it back after (and
            // the AI card's: hemera's address, a word).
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
                    ShellEvent::Bluetooth(action) => bluetooth.act(action),
                    ShellEvent::Ai(action) => ai_card.act(action, &mut shell),
                    ShellEvent::ModeChanged(mode) => {
                        if mode == Mode::Launcher {
                            // An application installed or removed since is there.
                            crate::own::adopt(&mut shell);
                        }
                        if mode == Mode::World {
                            scene.forget_anchor();
                        } else {
                            // Pin the menu to where the buddy is looking as it opens -- up
                            // and down as well as round -- from the orientation the view
                            // itself is drawn with, recentring included.
                            scene.anchor_menu(mode, tracker.recentred_orientation());
                        }
                    }
                    ShellEvent::Launch(app) => {
                        // Claim a sink before the app starts, so its very first sound already
                        // knows which window it belongs to. Nothing here fails if spatial
                        // audio is off -- the app simply launches as it always did.
                        let claim =
                            spatial_audio.prepare_launch(crate::audio::width_for(&app.categories));
                        let mut env: Vec<(String, String)> =
                            claim.as_ref().map(|(_, e)| e.clone()).unwrap_or_default();
                        // Where the X server is, for anything that cannot speak Wayland.
                        env.extend(crate::xwayland::client_environment(crate::xwayland::for_an_application(&mut runtime.state)));
                        // And that the virtual pad is the only controller there is. Steam
                        // hands its own environment to every game it starts, so this reaches
                        // a game launched through it too -- as long as Steam is also told to
                        // keep its hands off the controller itself.
                        env.extend(crate::controls::Controls::launch_environment());
                        let exec = crate::controls::without_steam_input(&app.exec);
                        match spatiand_platform::launch_named_in(Some(&app.name), &exec, &runtime.state.socket_name, &env, app.working_dir.as_deref())
                        {
                            Ok(pid) => {
                                if let Some((slot, _)) = claim {
                                    spatial_audio.launched(pid, slot);
                                }
                            }
                            Err(e) => log::warn!("could not launch {}: {e}", app.name),
                        }
                    }
                    ShellEvent::LaunchOwn(app) => {
                        // A sink of its own, as for anything launched, so a film's sound is
                        // where its window is from its first note -- except the assistant's,
                        // whose sound is its voice, heard from its figure (`audio::VOICE`).
                        let assistant = crate::own::is_assistant(&app);
                        let claim = if assistant {
                            None
                        } else {
                            spatial_audio.prepare_launch(crate::audio::width_for(&app.categories))
                        };
                        let mut env: Vec<(String, String)> =
                            claim.as_ref().map(|(_, e)| e.clone()).unwrap_or_default();
                        if assistant && spatial_audio.is_on() {
                            env.extend(spatial_audio.voice_env());
                        }
                        if assistant {
                            env.push(("SPATIAND_ASSIST_KEY".into(), crate::assist::key().to_string()));
                        }
                        env.extend(crate::own::xr_runtime_environment());
                        env.extend(runtime.state.launch_token(&app));
                        if crate::own::is_installed(&app) {
                            // Not one of Spatiand's own: started as any program is, with the X
                            // server named and the virtual pad as the only controller.
                            env.extend(crate::xwayland::client_environment(crate::xwayland::for_an_application(&mut runtime.state)));
                            env.extend(crate::controls::Controls::launch_environment());
                        }
                        match spatiand_platform::launch_named_in(Some(&app.name), &app.exec, &runtime.state.socket_name, &env, app.working_dir.as_deref()) {
                            Ok(pid) => {
                                if let Some((slot, _)) = claim {
                                    spatial_audio.launched(pid, slot);
                                }
                            }
                            Err(e) => log::warn!("could not start {}: {e}", app.name),
                        }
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
                    // Switching to a window brings it to you rather than turning you to it.
                    // A 3DoF room has no way to move the buddy, and the alternative -- "your
                    // window is over there somewhere" -- is the problem the switcher exists to
                    // solve.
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
                            // A pinned window is already in the middle of the view's corner: it
                            // has no place in the room to be brought from.
                            let in_room = !runtime.state.layout.is_pinned(&window);
                            if let Some(placement) =
                                runtime.state.layout.get(&window).filter(|_| in_room)
                            {
                                // To the middle of where the buddy is looking, up and down as
                                // well as round -- on the horizon it was out of sight to anyone
                                // lying back. Size and distance are left alone; see
                                // `brought_here`. The same direction a menu opens in.
                                let placement = crate::window::brought_here(
                                    placement,
                                    tracker.recentred_orientation(),
                                );
                                runtime.state.layout.set(&window, placement);
                            }
                            // Choosing a hidden window brings it back, which is what the row said.
                            runtime.state.show_window(&window);
                            runtime.state.focus_window(&window);
                        }
                    }
                    // Politely: the application decides, and one with unsaved work may put up a
                    // dialog and stay. The list stays open and is refreshed as windows go.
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
                    // Pinning keeps the window running exactly as it was; it only moves it from
                    // the room to the corner of the view, or back to where it was. The list
                    // stays open, refreshed in place.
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
                    // A row of a window's own menu.
                    ShellEvent::Window { id, action } => window_tools.act(&mut runtime.state, id, action),
                    ShellEvent::Controller(intent) => {
                        use spatiand_mapper::editor::Input;
                        use spatiand_shell::grid::Direction;
                        let input = match intent {
                            spatiand_shell::ControllerIntent::Navigate(Direction::Up) => Input::Up,
                            spatiand_shell::ControllerIntent::Navigate(Direction::Down) => {
                                Input::Down
                            }
                            spatiand_shell::ControllerIntent::Navigate(Direction::Left) => {
                                Input::Left
                            }
                            spatiand_shell::ControllerIntent::Navigate(Direction::Right) => {
                                Input::Right
                            }
                            spatiand_shell::ControllerIntent::Accept => Input::Accept,
                            spatiand_shell::ControllerIntent::Back => Input::Back,
                        };
                        // Backing out of the top page closes the editor, which saves.
                        if !controls.editor_input(input) && shell.close_controller().is_some() {
                            scene.forget_anchor();
                        }
                    }
                    ShellEvent::Hud(action) => match action {
                        HudAction::Recentre => {
                            // Recentring brings the room to the buddy. It used to move only
                            // the tracker's idea of zero, which is a different thing entirely:
                            // afterwards the buddy's forward read 0 while every window kept
                            // the absolute yaw it was placed at, so everything jumped by
                            // however far they had turned since the session began. Turn round
                            // once and press it and the whole room -- including a VR180 film
                            // that had been directly in front -- was behind you. Which is
                            // exactly how it was reported.
                            //
                            // So: pick what should end up in front, re-peg the tracker, and
                            // turn the room by the same amount. Relative bearings are
                            // untouched, so what was to the left of what stays there.
                            let anchor = runtime
                                .state
                                .layout
                                .focused_placement()
                                .map(|p| (p.yaw, p.pitch))
                                // With nothing focused, hold whatever is being looked at now,
                                // which makes recentring with an empty room cost nothing
                                // visible rather than swinging an environment away.
                                .unwrap_or_else(|| {
                                    let e = tracker.euler_degrees();
                                    (e.yaw.to_radians(), e.pitch.to_radians())
                                });
                            tracker.recenter();
                            // The head has jumped to the new forward, room and all; the view
                            // goes with it at once rather than being held behind.
                            steady_view.reset();
                            runtime.state.layout.rotate_all(-anchor.0, -anchor.1);
                            crate::xr::rotate_sky_anchor(&mut runtime.state, -anchor.0);
                            log::info!(
                                "recentred; brought the room round by {:.0} deg",
                                (-anchor.0).to_degrees()
                            );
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
                        // Opening the picker re-reads the folders, so an image dropped in
                        // while Spatiand was running appears without a restart. The shell has
                        // already switched mode; all that is owed is a fresh list.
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
                        // The shell has already switched mode; all that is owed is the list,
                        // exactly as for the environment picker.
                        HudAction::OpenSwitcher => {
                            shell.set_windows(crate::remote::with_offered(runtime.state.open_windows()))
                        }
                        // The shell has already switched to the editor; what is owed is the editor,
                        // opened on whatever is in front of the buddy.
                        HudAction::ControllerLayout => controls.open_editor(),
                        HudAction::ToggleKeyboard => {
                            keyboard.open = !keyboard.open;
                            log::info!(
                                "keyboard {}",
                                if keyboard.open { "shown" } else { "hidden" }
                            );
                        }
                        // The shell has already opened the page; `remotes.tick` keeps it filled.
                        // The look and feel card and the pinned windows' list need nothing more.
                        HudAction::OpenHosts | HudAction::OpenPinned | HudAction::OpenLookAndFeel => {}
                        // The AI card has opened: the settings as kept, and hemera asked.
                        HudAction::OpenAi => ai_card.open(&mut shell),
                        // The settings' list of sound devices has opened: what is known now, and
                        // PipeWire asked again at once rather than at the mixer's next poll.
                        HudAction::OpenAudio => {
                            audio_rows = audio.rows();
                            shell.set_audio(&audio_rows);
                            mixer.look_now();
                        }
                        // On the mixer's thread, as the sidecar's picker does; the tick moves at
                        // once, before PipeWire says it has.
                        HudAction::ChooseAudio(index) => {
                            if let Some((direction, id)) = audio.at_row(index) {
                                log::info!("sound: {} {id} chosen in the room", direction.label());
                                mixer.choose_device(id);
                                audio.mark_default(direction, id);
                            }
                        }
                        HudAction::ChooseAppMenu(index) => crate::remote::menu::chosen(index),
                        HudAction::AppMenuBack => crate::remote::menu::back(),
                        // The shell has opened the page; ask BlueZ now rather than at the tick.
                        HudAction::OpenBluetooth => bluetooth.refresh(),
                        HudAction::ReturnToDesktop => leaving = true,
                        HudAction::OpenSystemSettings(panel) => {
                            // What "wifi" means on this machine is the platform crate's
                            // business, not the shell's and not this loop's.
                            match spatiand_platform::settings_command(panel) {
                                Some(command) => {
                                    log::info!("{panel}: {command}");
                                    if let Err(e) = spatiand_platform::launch(
                                        &command,
                                        &runtime.state.socket_name,
                                        &[],
                                    ) {
                                        log::warn!("could not open {panel}: {e}");
                                    }
                                }
                                None => log::warn!("no way to open {panel} on this system"),
                            }
                        }
                        HudAction::Dismiss => {}
                    },
                }
            }
            // The sidecar's exit button, which fires on the clock rather than on an event: a
            // finger resting perfectly still sends no motion, so nothing would ever notice the
            // hold completing. Decided here with every other way out, so all of them go
            // through the one block that hands the hardware back.
            if let Some(ui) = sidecar_ui.as_mut() {
                if ui.settle() == Some(crate::sidecar::Action::LeaveSession) {
                    log::info!("exit held on the sidecar — returning to the desktop");
                    leaving = true;
                }
            }
            // The power button, held. A tap is the screen's business, below.
            if screen_sleep.held_to_quit(std::time::Instant::now()) {
                log::info!("power button held — returning to the desktop");
                leaving = true;
            }
            // A signal is a request to leave, handled exactly like the button that means the
            // same thing -- so the controller gets handed back and the glasses go back to 2D.
            if crate::shutdown::requested() {
                log::info!("asked to stop; returning the hardware and exiting");
                leaving = true;
            }
            if leaving {
                // Before anything else, stop claiming to be the session.
                //
                // First because of the ordering: the switch below can have SDDM starting the
                // next session while this process is still winding down, and a session that
                // starts before the retraction lands inherits the stale value anyway. This is
                // what game mode was tripping over -- see `withdraw_session_environment`. And after
                // the last word on another X server's number, which would be one more stale value.
                runtime.state.x11_display_told = None;
                spatiand_platform::withdraw_session_environment(&published_names);
                // While there still is a session whose bus can be asked.
                if let Some(wifi) = wifi_awake.as_mut() {
                    wifi.give_back();
                }
                // A layout being edited is saved rather than lost with the session.
                controls.close_editor();
                // Exiting is not enough. SDDM restarts whatever the default session is, and
                // getting here means that is Spatiand - so quitting just relaunches us, which
                // looks like the button doing nothing. Hand the default back to Plasma first.
                return_to_desktop();
                runtime.state.running = false;
                break;
            }

            // A headset that is open but silent is worse than one that is absent: the world
            // renders, everything looks healthy, and nothing responds. Reopening costs a
            // fraction of a second and is always the right answer -- the device is either
            // wedged or something has told it to stop streaming.
            // Forgive time we spent not asking, so the watchdog only ever measures the
            // device's silence and never our own.
            let stall = last_poll_attempt.elapsed();
            if stall > POLL_STALL_FORGIVENESS {
                log::debug!("render loop stalled for {stall:?}; not counting it against the IMU");
                last_imu = (last_imu + stall).min(std::time::Instant::now());
            }
            last_poll_attempt = std::time::Instant::now();

            if hmd.is_some() && last_imu.elapsed() >= IMU_SILENCE_TIMEOUT {
                log::warn!(
                    "no IMU samples for {:?}; reopening the headset",
                    IMU_SILENCE_TIMEOUT
                );
                hmd = None;
                break;
            }

            // Poll for the glasses appearing or disappearing.
            //
            // Once a second, not per frame: this walks sysfs, and at 72 Hz that would be
            // 72 directory scans a second to answer a question that changes at human speed.
            if last_presence_check.elapsed() >= Duration::from_secs(1) {
                last_presence_check = std::time::Instant::now();
                let present = spatiand_hmd::is_present();
                if present != built_with_glasses {
                    // Wait out a device that is coming and going. Rebuilding on every edge of a
                    // flapping cable means never finishing one, and the buddy sees a machine
                    // that flickers rather than one that is waiting for hardware to settle.
                    if last_rebuild.elapsed() < REBUILD_COOLDOWN {
                        log::debug!(
                            "headset presence changed to {present} but the last rebuild was {:.1}s ago; waiting",
                            last_rebuild.elapsed().as_secs_f32()
                        );
                    } else {
                        if present {
                            log::info!("glasses connected — moving the world onto them");
                        } else {
                            // Everything the buddy had open stays open. Only the output is
                            // rebuilt, onto the Deck's own panel, showing the waiting screen.
                            log::info!("glasses disconnected — holding the session on the panel");
                        }
                        hmd = None;
                        break;
                    }
                } else if present && hmd.is_none() && last_rebuild.elapsed() >= REBUILD_COOLDOWN {
                    // On the bus and not open: nothing above sees that, since presence is what
                    // the displays were built with. The handle is kept for the rebuild.
                    match spatiand_hmd::open_any() {
                        Ok(h) => {
                            log::info!("the headset is back — opening it again");
                            reopened = Some(h);
                            break;
                        }
                        Err(e) => {
                            if !reopen_failed {
                                log::warn!(
                                    "the headset is on USB but cannot be opened ({e}); trying \
                                     again every second"
                                );
                            }
                            reopen_failed = true;
                        }
                    }
                }

                // The USB side is not the only thing that can change. When the glasses arrive
                // without their picture, what the buddy goes and fixes is the cable — and
                // reseating one usually drops USB too, which the check above would catch. It
                // does not have to, though: a DisplayPort lane can come up on its own, and then
                // presence has not changed and nothing here would rebuild. The screen telling
                // them to check the cable would still be there after they had.
                if internal && hmd.is_some() && external_connector_present(&drm) {
                    log::info!("a display arrived for the glasses — moving the world onto it");
                    break;
                }
            }

            sensor_memory.tick(&tracker, &mut wear);
            if let Some(x) = hmd.as_mut() {
                while let Ok(Some(event)) = x.poll(Duration::ZERO) {
                    match event {
                        HmdEvent::Imu(sample) => {
                            last_imu = std::time::Instant::now();
                            if let Some(r) = imu_recorder.as_mut() {
                                if !r.write(&sample) {
                                    imu_recorder = None;
                                }
                            }
                            if let Some(c) = calibration.as_mut() {
                                c.feed(&sample);
                            }
                            tracker.integrate(&sample);
                            dictation.glasses(wear.sample(&sample));
                            // The head's own rotation, for a layout that aims with the glasses:
                            // in the tracker's frame, with its bias taken out, so a still head
                            // reads still.
                            controls.glasses_gyro(
                                tracker.axes().apply(sample.gyro) - tracker.gyro_bias(),
                            );
                        }
                        HmdEvent::Button {
                            button,
                            pressed: true,
                        } => match button {
                            spatiand_hmd::HmdButton::BrightnessUp => controls.glasses_button(true),
                            spatiand_hmd::HmdButton::BrightnessDown => {
                                controls.glasses_button(false)
                            }
                            spatiand_hmd::HmdButton::Unknown(_) => {}
                        },
                        HmdEvent::Disconnected => {
                            log::warn!("headset disconnected");
                            hmd = None;
                            break;
                        }
                        // What the glasses are showing now, read by their MCU thread after a
                        // temple button, after the panel re-lit for a mode switch, and every
                        // couple of seconds otherwise. Never in the middle of a slider drag,
                        // so this cannot pull the handle away from a finger.
                        HmdEvent::Brightness(level) => {
                            if levels.glasses != Some(level) {
                                log::info!("glasses brightness now {:.0}%", level * 100.0);
                            }
                            levels.glasses = Some(level);
                        }
                        // The glasses would not take a brightness the slider sent. The row
                        // goes, as it does for glasses that will not report one: a control
                        // that visibly does nothing is worse than none.
                        HmdEvent::BrightnessFailed => levels.glasses = None,
                        HmdEvent::Worn(worn) => dictation.glasses(wear.sensor(worn)),
                        _ => {}
                    }
                }
            }
            if let Some(c) = calibration.as_mut() {
                c.tick();
                if c.is_finished() {
                    if let Some(map) = c.result() {
                        // A headset that states its mounting has already answered this, and a
                        // measurement that disagrees with the hardware is a measurement that
                        // went wrong -- almost always the nod and the tilt performed the
                        // wrong way round, which produces a valid rotation that nothing
                        // downstream can flag. Saying so is more use than adopting it.
                        let known = hmd
                            .as_ref()
                            .and_then(|h| h.info().sensor_axes)
                            .and_then(AxisMap::from_mounting);
                        match known {
                            Some(known) if known != map => log::warn!(
                                "calibration measured {} but these glasses are built {}; \
                                 keeping the hardware answer. The nod and the tilt were most \
                                 likely performed the wrong way round.",
                                map.summary(),
                                known.summary()
                            ),
                            Some(_) => log::info!(
                                "calibration agrees with the hardware: {}",
                                map.summary()
                            ),
                            None => {
                                log::info!("adopting measured axes: {}", map.summary());
                                tracker.set_axes(map);
                                if let Some(h) = hmd.as_ref() {
                                    sensor_memory.restore(&h.info().name, &mut tracker);
                                }
                            }
                        }
                    }
                    if matches!(
                        c.stage(),
                        crate::calib::Stage::Done | crate::calib::Stage::Cancelled
                    ) {
                        calibration = None;
                    }
                }
            }
            if compass.as_mut().is_some_and(|c| !c.tick(&mut tracker, hmd.is_some())) {
                compass = None;
            }

            // Where new windows will open. Refreshed every frame so an app launched after a
            // head turn appears in front of the buddy rather than at world zero -- held while a
            // finger is wanted on the Mac -- and a window that opened out of view said on a card.
            runtime.state.aim_new_windows(
                tracker.euler_degrees().yaw.to_radians(),
                crate::window::facing(tracker.recentred_orientation()).1,
                (stereo.h_fov_deg, stereo.v_fov_deg()),
            );

            let orientation = tracker.predicted_orientation(
                spatiand_track::DEFAULT_PREDICTION_SECONDS,
                spatiand_track::DEFAULT_PREDICTION_MAX_DEGREES,
            );
            // Held still while the head only sways -- a pulse, a breath, a body that is never
            // quite still -- and let go of as it turns, at the buddy's steadiness. Before the
            // pose is written for clients too, so they and the compositor draw with the same
            // head; and before the head-locked windows are placed, so they stay where they are in
            // the view the room is drawn with.
            let orientation = steady_view.filter(orientation);

            // Surfaces that asked to be head-locked follow the view, every frame.
            //
            // Kept here rather than in the scene because it is a change to where a window
            // *is*, not to how it is drawn: it has to be true for the pointer, for a drag, and
            // for anything else that reads the layout, not only for the pixels.
            //
            // This is also what makes a client that does its own head tracking possible. If
            // the compositor moved such a window as well, tracking would be applied twice and
            // the result is unusable -- see the `head_locked` layer in `spatiand_xr_v1`.
            //
            // The view's direction, as it is drawn: a head held still in a sway would otherwise
            // see such a window sway across the view by what the room held out.
            {
                let view_yaw = crate::window::facing(orientation).0;
                let locked: Vec<smithay::desktop::Window> = runtime
                    .state
                    .space
                    .elements()
                    .filter(|w| {
                        use smithay::wayland::seat::WaylandFocus;
                        // `head_locked` specifically, not "anything that is not a window".
                        // The sky is also not a window, and steering its placement to face
                        // the buddy means moving something that is not drawn as a panel at
                        // all -- harmless today only because nothing reads that placement.
                        w.wl_surface()
                            .map(|s| {
                                crate::xr::state_of(&s).layer == crate::xr::Layer::HeadLocked
                            })
                            .unwrap_or(false)
                    })
                    .cloned()
                    .collect();
                for window in locked {
                    if let Some(mut placement) = runtime.state.layout.get(&window) {
                        // Distance and size stay the buddy's business; only the direction
                        // is taken over.
                        placement.yaw = view_yaw;
                        placement.pitch = 0.0;
                        runtime.state.layout.set(&window, placement);
                    }
                }
            }

            // --- is anyone paying attention ---
            //
            // Hands only. The head deliberately does not reach this: watching an immersive
            // video *is* moving your head, so a transport bar woken by head movement is a bar
            // that never goes away. See `crate::attention`.
            {
                let dt = last_tick.elapsed();
                last_tick = std::time::Instant::now();
                runtime.state.attention.tick(hmd.is_some(), dt);
            }

            // Surfaces that named an edge keep it still when their shape changes. Here rather
            // than in the scene for the same reason the head-locked pass is: it changes where
            // a window *is*, which the pointer and a drag read as well as the pixels.
            crate::window::apply_resize_anchors(&mut runtime.state);
            pointers.hold_edge(&mut runtime.state);

            // --- poses, for clients that draw their own eye views ---
            //
            // Answered here rather than in the protocol callback for the same reason dmabuf
            // imports are: only this loop knows whether there is a head being tracked, and
            // telling a client "yes" and then never writing a pose would be worse than
            // telling it "no".
            crate::pose::answer(&mut runtime.state, hmd.is_some(), stereo.per_eye, &mut pose_channel, &mut pose_waiting);
            // The pose that is about to be drawn with, so a client reading now and the
            // compositor drawing now agree about where the head is. Built once and used twice,
            // so a local client and a host's application cannot be handed different numbers.
            let sample = crate::pose::now_ns();
            let slot =
                crate::pose::wire_slot(orientation, DVec3::ZERO, &stereo, sample, sample + frame_ns);
            if let Some(channel) = pose_channel.as_mut() {
                channel.write_slot(slot);
            }
            // As the phone's and the Mac's loop tells them (`Remotes::glasses`): with the glasses
            // unplugged the world waits on the Deck's own screen, and until 2026-12-23 every host
            // was left thinking they were on.
            remotes.glasses(hmd.is_some());
            if hmd.is_some() {
                // What a host's application draws is two eyes side by side, each the size of
                // one here.
                remotes.viewport(&slot, (stereo.per_eye.0 * 2, stereo.per_eye.1));
            }
            let prompt = match (&calibration, &compass) {
                (Some(c), _) => Some(c.prompt()),
                (None, c) => c.as_ref().map(Compass::prompt),
            };
            let prompt_text = match prompt {
                _ if missing.is_some() => {
                    // Follow HoloFrame here: with no glasses, say so plainly on whatever screen
                    // there is rather than presenting a spatial world nobody can see. Creating a
                    // stereo desktop for absent glasses is how you end up with windows scattered
                    // across a display you cannot look at.
                    // With the battery as the status line last read it: glasses that went
                    // while it was low are told so (`crate::low_battery`).
                    crate::waiting::message(
                        missing.unwrap_or(crate::waiting::Missing::Headset),
                        had_headset,
                        crate::waiting::exit_hint(controller.is_some(), had_headset),
                        crate::low_battery::last(),
                    )
                }
                Some(p) => format!("{}\n\n{}\n\n{}", p.heading, p.body, p.status),
                // Nothing in the middle of the view during normal use. That space belongs to
                // the windows; the readout that used to live there is in the corner bar now.
                None => String::new(),
            };
            // No sky, no windows: the waiting screen is not a place. This is what stops the
            // half-connected case rendering a head-tracked world onto the Deck's own panel,
            // which looked like the compositor having lost track of where the buddy was.
            let waiting = missing.is_some();

            let ppd = TextRenderer::px_per_degree(stereo.per_eye.0, stereo.h_fov_deg);
            if prompt_text.is_empty() {
                // Not the same as "unchanged": the panel has to actually go away when a menu
                // opens, or the status text hangs in front of it.
                if let Some((id, _)) = panel.take() {
                    renderer.with_context(|gl| unsafe { gl.DeleteTextures(1, &id) })?;
                }
                last_prompt.clear();
            } else if prompt_text != last_prompt {
                last_prompt = prompt_text.clone();
                let image = text.render(
                    &prompt_text,
                    ppd * 1.6,
                    stereo.per_eye.0.saturating_sub(120).max(64),
                    [235, 240, 255, 255],
                );
                // "Blank" can also mean the text rasterised to nothing. ink_fraction is the
                // cheap way to tell a drawing problem from an empty texture.
                log::info!(
                    "panel rebuilt: {}x{} px, ink {:.1}%",
                    image.width,
                    image.height,
                    image.ink_fraction() * 100.0
                );
                let old = panel.take();
                panel = Some(renderer.with_context(|gl| unsafe {
                    if let Some((id, _)) = old {
                        gl.DeleteTextures(1, &id);
                    }
                    (
                        upload_rgba(gl, &image),
                        image.width as f32 / image.height.max(1) as f32,
                    )
                })?);
            }

            // Decoded on the loader's thread; only the upload is done here, where the context is.
            if let Some(image) = sky_loader.take() {
                renderer.with_context(|gl| unsafe { scene.set_sky(gl, &image) })?;
                log::info!("environment now {}", environments.describe());
            }
            // Once a second is plenty: the clock changes once a minute and the battery
            // slower still, while rebuilding rasterises and uploads a texture.
            // The same reading is watched for a low battery, which the card says once at each
            // mark on the way down (`crate::low_battery`).
            if last_status_update.elapsed() >= Duration::from_secs(1) || status_text.is_empty() {
                status_text = crate::status::line_with(crate::low_battery::look());
                last_status_update = std::time::Instant::now();
                // Glasses that show no picture show no card either.
                let worn = hmd.as_ref().filter(|_| missing.is_none()).map(|h| h.info().name.as_str());
                crate::compass::offer(&tracker, worn, &mut prefs, &mut shell);
                compass_shown = crate::compass::shown(&tracker, hmd.as_ref().map(|h| h.info().name.as_str()));
            }
            let low = crate::low_battery::is_low(crate::low_battery::last());
            let status_shown = crate::status::with_marks(&status_text, crate::assist::microphone_in_use(), compass_shown);
            scene.sync_status(&mut renderer, &mut text, &status_shown, low, ppd)?;
            // The volume, while a change of it is on show (`crate::volume_shown`): told by the
            // mixer's thread.
            scene.sync_volume(&mut renderer, &mut text, crate::volume_shown::shown(), ppd)?;
            // Dictation's card comes first (a terminal's text waiting to be typed, or that the
            // room is listening); then an application dropped into the room, offered for
            // installing; then a notification of this Deck's own applications
            // (`crate::notifications`), as the Mac and the Beam Pro show theirs; then one from a
            // host's own screen, which the buddy cannot see.
            // SpatiKey's before them all while a finger is wanted on the Mac: someone is to touch
            // its sensor now. The card it covers is back as it was when it goes.
            let notice = crate::spatikey::notice();
            let notice = if notice.is_empty() { dictation.notice() } else { notice };
            let notice = if notice.is_empty() { crate::assist::notice() } else { notice };
            let notice = if notice.is_empty() { crate::window::opened_notice() } else { notice };
            let notice = if notice.is_empty() { crate::install::notice() } else { notice };
            // An application that stopped as it started: said, since nothing else of it is seen.
            let notice = if notice.is_empty() { spatiand_platform::ended_at_once() } else { notice };
            let notice = if notice.is_empty() { crate::notifications::notice() } else { notice };
            let notice = if notice.is_empty() { crate::remote::host_notice() } else { notice };
            scene.sync_notice(&mut renderer, &mut text, &notice, ppd)?;
            keyboard.dictating = dictation.look();
            if crate::install::take_changed() {
                crate::own::adopt(&mut shell);
            }
            // The settings' list of sound devices, kept up to date while it is open: the mixer
            // reads PipeWire when it says something changed, for as long as someone takes the lists, so a
            // headset plugged in turns up without a press. The sidecar takes them as well when
            // there is one; whichever took them, `audio` has them.
            if shell.mode() == Mode::Audio {
                if let Some(lists) = mixer.take_devices() {
                    audio = lists;
                }
                if audio.rows() != audio_rows {
                    audio_rows = audio.rows();
                    shell.set_audio(&audio_rows);
                }
            }
            if keyboard.open {
                scene.sync_keyboard(&mut renderer, &mut text, &keyboard, ppd)?;
                // A picture of each raised key. Built here rather than in the draw closure,
                // which holds the GL context and cannot also take the renderer.
                // A key is drawn down for a moment after it is struck, then comes back up.
                keyboard_struck.retain(|(_, when)| when.elapsed() < PRESS_SHOWN);
                for key in &keyboard_hover {
                    scene.sync_key_cap(
                        &mut renderer,
                        &mut text,
                        &keyboard,
                        key,
                        crate::keyboard_face::Lift::Hover,
                    )?;
                }
                for (key, _) in &keyboard_struck {
                    scene.sync_key_cap(
                        &mut renderer,
                        &mut text,
                        &keyboard,
                        key,
                        crate::keyboard_face::Lift::Press,
                    )?;
                }
                debug_assert!(keyboard_hover.len() <= 2, "at most one key per pad");
            }
            scene.sync_apps(&mut renderer, &mut text, &shell, keyboard.open, ppd)?;
            // The layout editor is a card like any menu, with the controller picture beside it.
            // Anything that took the shell elsewhere mid-edit -- STEAM, say -- closes it, which
            // is also when its changes are saved.
            if shell.mode() != Mode::Controller && controls.editor_open() {
                controls.close_editor();
            }
            let editor_view = if shell.mode() == Mode::Controller {
                controls.editor_view()
            } else {
                None
            };
            if shell.mode() == Mode::Controller
                && editor_view.is_none()
                && shell.close_controller().is_some()
            {
                scene.forget_anchor();
            }
            // The editor shares the view with its controller picture, so its card is smaller.
            scene.set_compact_card(editor_view.is_some());
            let menu_model = match editor_view.as_ref() {
                Some(view) => Some(crate::menu::from_editor(view)),
                None => crate::menu::model(&shell),
            };
            scene.sync_menu(
                &mut renderer,
                &mut text,
                menu_model.as_ref(),
                ppd,
                (stereo.h_fov_deg, stereo.v_fov_deg()),
            )?;
            scene.sync_diagram(
                &mut renderer,
                &mut text,
                editor_view
                    .as_ref()
                    .map(|v| v.callouts.as_slice())
                    .unwrap_or(&[]),
            )?;
            scene.sync_radial(&mut renderer, &mut text, delivery.radial.as_ref(), ppd)?;

            // Answer any dmabuf a client offered since the last frame, before importing:
            // a buffer nobody has said yes to yet is one the client has not committed.
            crate::dmabuf::settle(&mut runtime.state, &mut renderer);
            // And find out whether an application is the environment this frame. Asked every
            // frame rather than remembered: a client that crashes or stops posting simply
            // stops being found, and the buddy's own environment comes back by itself.
            let sky_from_client = crate::scene::sky_surface(&mut renderer, &runtime.state);
            scene.set_sky_override(sky_from_client);
            // Or whether one has become the room by drawing the eye views itself. Asked the same
            // way, every frame, so giving the room up gives the buddy theirs back by itself.
            let projection = crate::scene::projection_surface(
                &mut renderer,
                &runtime.state,
                crate::pose::eye_fovs(&stereo),
            );
            scene.set_projection(projection);
            // And the pointer is told where it is, so a ray that meets no window lands in it.
            pointers.set_room(crate::pointer::room(
                &runtime.state,
                orientation,
                crate::pose::eye_fovs(&stereo)[0],
            ));
            // Import client buffers before the draw closure takes the context.
            // Where pinned windows go is worked out from this frame's head, inside the collect.
            runtime.state.pip_head = Some((orientation, crate::pip::view_of(&stereo)));
            let mut windows = crate::scene::collect_windows(&mut renderer, &runtime.state);
            // What is being dragged between windows, and the picture it came with.
            let dragged = runtime.state.dragging.then(|| crate::scene::dragged_picture(&mut renderer, &runtime.state));
            // And how the application under the pointer has that look.
            scene.set_pointer_shape(crate::scene::pointer_shape(&mut renderer, &runtime.state, &pointers));
            for quad in windows.iter_mut() {
                let title = runtime.state.display_title(&quad.window);
                quad.title = scene.title_texture(&mut renderer, &mut text, &title, ppd);
                if let Some(app_id) = runtime.state.app_id_of(&quad.window) {
                    quad.icon = scene.window_icon(&mut renderer, &app_id);
                }
            }
            // What the assistant points out, its words made a picture.
            scene.sync_mark(&mut renderer, &mut text, ppd);

            // A keyboard and a mouse, if there are any.
            //
            // Keys go straight to whatever has focus, exactly as the on-screen keyboard's do --
            // except the volume keys, which are the machine's and not the application's. The
            // Deck's own rocker is one of those: to libinput it is a keyboard with two keys.
            // Mouse buttons and the wheel are held for the pointer section below, which is
            // where every other cursor is dealt with and where the ray has been built.
            let mut mouse_events = Vec::new();
            if let Some(d) = desk.as_mut() {
                for event in d.poll() {
                    match event {
                        crate::desk::DeskEvent::Key { code, pressed } => {
                            let turn = |key| mixer.send(crate::volume_keys::Change::Key(key));
                            if volume_repeat.take(code, pressed, std::time::Instant::now(), turn) {
                                continue;
                            }
                            // A menu asking for text has every key as that text (a computer's
                            // address); a menu that is open has the keys: arrows, Enter, Escape,
                            // and in the launcher the letters that narrow it.
                            if menu_keys.text(&mut shell, code, pressed, &mut pointed_events)
                                || menu_keys.key(&mut shell, code, pressed, &mut pointed_events)
                            {
                                continue;
                            }
                            let now = started.elapsed().as_millis() as u32;
                            send_key_state(&mut runtime.state, code, pressed, now);
                        }
                        crate::desk::DeskEvent::Power { pressed } => {
                            log::info!("power button {}", if pressed { "down" } else { "up" });
                            screen_sleep.power(pressed, std::time::Instant::now());
                        }
                        other => mouse_events.push(other),
                    }
                }
            }
            // **The mouse, where the pointer is its**, is a thumb on the right pad from here on, for
            // the menus and the room alike (`desk::MouseHand`): what follows knows one pointer that
            // presses. Its click goes to the room beside the pads' own, which wait for each other
            // and are felt under a thumb, so the pad itself is not pressed there.
            let mouse_cursor = desk.as_ref().and_then(|d| d.cursor());
            let menu_has_pointer = shell.menu_is_open() && !shell.wants_text();
            // (A touchpad's pointer that only stays from before is a thumb's until the mouse moves.)
            let mouse_since = room_pads.touchpad.resting_since().is_some_and(|since| {
                desk.as_ref().and_then(|d| d.moved()).is_some_and(|moved| moved > since)
            });
            let thumb = deck_input.is_some_and(|p| p.right_pad.touched && !mouse_since || p.left_pad.touched);
            let mouse_pad = mouse_hand.frame(&mut mouse_events, mouse_cursor, thumb, menu_has_pointer);
            if let Some(pad) = mouse_pad {
                room_pads.touchpad.moved_to(pad.x, pad.y);
                deck_input.get_or_insert_with(Default::default).right_pad = pad;
                if !menu_has_pointer {
                    pads.get_or_insert_with(Default::default).right_pad = spatiand_input::Pad { clicked: false, ..pad };
                }
            }
            // (Not under a menu, which has let go of everything by itself.)
            let held = !menu_has_pointer
                && (right_was_down
                    || left_was_down
                    || !face_down.is_empty()
                    || controls.pad_trigger_pulled(delivery.pointer_clicks));
            pads = still_held(pads, held);
            if let Some(key) = volume_repeat.due(std::time::Instant::now()) {
                mixer.send(crate::volume_keys::Change::Key(key));
            }
            // Whatever the worker last set or read, so the sidecar's slider follows the buttons
            // and anything else that changes the volume.
            if let Some(level) = mixer.take_level() {
                levels.volume = level;
            }

            // Windows that have come and gone since the last frame. Collected by the Wayland
            // handlers, which have no business reaching into an audio engine, and drained
            // here where the engine lives.
            // A window list is stale the moment something opens or closes, and closing things
            // is now something the list itself does.
            // And the moment a host offers a window or stops offering one: a host unlocked or
            // just connected to, or one whose link went.
            let offered_changed = crate::remote::offered_changed();
            if shell.mode() == Mode::Switcher
                && (offered_changed
                    || !(runtime.state.arrived_windows.is_empty()
                        && runtime.state.departed_windows.is_empty()))
            {
                shell.refresh_windows(crate::remote::with_offered(runtime.state.open_windows()));
            }
            let mut sinks_changed = false;
            for (id, pid, app_id) in std::mem::take(&mut runtime.state.arrived_windows) {
                // A remote application's windows share a sink named for the application; its
                // sound arrives over the network and is played into it. See `remote::sound`.
                match app_id {
                    Some(app_id) if app_id.starts_with("remote.") => {
                        spatial_audio.adopt_keyed(id, &app_id, crate::remote::sound_width(&app_id));
                        sinks_changed = true;
                    }
                    // A SpatiMesh window: a sink of its own, which its tabs' sound is sent to.
                    Some(app_id) if app_id == crate::audio::CHROMIUM_APP_ID => {
                        spatial_audio.adopt(id, pid);
                        if let Some(key) = runtime.state.window_sound_key_of_id(id, pid) {
                            spatial_audio.adopt_own(id, &key, spatiand_audio::server::Width::Full);
                            sinks_changed = true;
                        }
                    }
                    Some(_) => spatial_audio.adopt(id, pid),
                    // A toplevel is announced before its app id is set — the id comes with the
                    // first commit — so a window that arrived without one is looked at again
                    // until it has one. Missing this is what left a remote browser's sound on
                    // the Deck's speakers instead of at its window.
                    None => {
                        spatial_audio.adopt(id, pid);
                        awaiting_app_id.push((id, pid, std::time::Instant::now()));
                    }
                }
            }
            awaiting_app_id.retain(|(id, pid, since)| {
                match runtime.state.app_id_of_id(*id) {
                    Some(app_id) => {
                        if app_id == crate::audio::CHROMIUM_APP_ID {
                            if let Some(key) = runtime.state.window_sound_key_of_id(*id, *pid) {
                                spatial_audio.adopt_own(*id, &key, spatiand_audio::server::Width::Full);
                                sinks_changed = true;
                            }
                        } else if app_id.starts_with("remote.") {
                            spatial_audio.adopt_keyed(
                                *id,
                                &app_id,
                                crate::remote::sound_width(&app_id),
                            );
                            sinks_changed = true;
                        }
                        false
                    }
                    None => since.elapsed() < std::time::Duration::from_secs(10),
                }
            });
            for id in std::mem::take(&mut runtime.state.departed_windows) {
                awaiting_app_id.retain(|(w, _, _)| *w != id);
                spatial_audio.forget(id);
                sinks_changed = true;
            }
            if sinks_changed {
                crate::heard::say(spatial_audio.keyed_sinks());
                crate::audio::write_sink_map(&spatial_audio.keyed_sinks());
            }
            crate::heard::been_round();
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
                    if spatial_audio.is_on() {
                        let _ = spatial_audio.voice_env();
                        sources.push(crate::audio::Audio::voice_source(at));
                    }
                }
                spatial_audio.aim_all(&sources, head);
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

            // --- pointing and clicking ---
            //
            // Built from the head pose latched this frame, so the cursors track with the world
            // rather than lagging a frame behind it.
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

            // What the pads' presses mean this frame: each its click, held back a moment in case
            // the other comes too -- both pressed together are a gesture, and keep the pointer
            // where it is. Read before anything aims for that reason. With the keyboard up
            // nothing waits: both thumbs come down on keys together, and each is a key.
            let pressed = match pads.as_ref() {
                Some(p) => {
                    let within_the_frame = |control| controller.as_ref().is_some_and(|c| c.just_pressed(control));
                    pad_clicks.update(
                        &p.left_pad,
                        p.left_pad.clicked || within_the_frame(spatiand_input::Control::LPadClick),
                        &p.right_pad,
                        p.right_pad.clicked || within_the_frame(spatiand_input::Control::RPadClick),
                        !keyboard.open,
                        std::time::Instant::now(),
                    )
                }
                None => {
                    pad_clicks.forget();
                    spatiand_input::Pressed::default()
                }
            };
            if pressed.pinch.is_none() {
                pointers.pinch_end(&mut runtime.state, time_ms);
            }
            gesture_pads = match (pressed.together, pads.as_ref()) {
                (true, Some(p)) => gesture_pads.or(Some((p.left_pad, p.right_pad))),
                _ => None,
            };
            let right_aim = pads
                .as_ref()
                .and_then(|p| aim_of(gesture_pads.as_ref().map_or(&p.right_pad, |(_, right)| right)));
            let left_aim = pads
                .as_ref()
                .and_then(|p| aim_of(gesture_pads.as_ref().map_or(&p.left_pad, |(left, _)| left)));

            // --- pointing at a menu ---
            //
            // A menu used to take the pointer away and leave only the D-pad, which is fine on
            // a Deck and nothing at all on a device without one. Now the right thumb points at
            // the card's rows and the launcher's bubbles too: hovering moves the same cursor the
            // D-pad moves, and a click is A. Windows still get nothing while a menu is up --
            // this aims at the shell alone, and `pads` stays empty for everything below.
            //
            // Also while the shell wants text: the pointer is the keyboard's *and* the card's, and
            // whichever the ray is over gets the click (see `right_aim` below).
            // A press chooses the row the pointer rested on before pressing moved it, as a press
            // on a window does (`press_hold`).
            let menu_pressing = (deck_input.is_some_and(|p| p.right_pad.clicked) && !menu_click_was)
                || controller.as_ref().is_some_and(|c| {
                    c.just_pressed(spatiand_input::Control::RPadClick) || c.just_pressed(spatiand_input::Control::R2)
                });
            // **The on-screen keyboard is the pointer's too while the launcher is open**, where
            // its letters narrow the bubbles as a real keyboard's do (`Scene::menu_pointed`): a
            // ray on it is on it, but for a bubble drawn over it. It was drawn and could not be
            // pressed, and a press on it closed the launcher, being on no bubble.
            let menu_aim = shell.menu_is_open()
                .then_some(deck_input.as_ref())
                .flatten()
                .filter(|p| p.right_pad.touched)
                .map(|p| {
                    let ray = pointers.menu_ray(
                        ray_from_pad(p.right_pad.x, p.right_pad.y, orientation, origin, &pointer_config),
                        menu_pressing,
                        time_ms,
                    );
                    let crate::scene::MenuPointed { on_keys, target } = scene.menu_pointed(
                        &shell,
                        &keyboard,
                        &windows,
                        orientation,
                        (stereo.h_fov_deg, stereo.v_fov_deg()),
                        &ray,
                    );
                    // **Only a pointer that has moved chooses the row it is on.** One at rest
                    // over the list chose its row again every frame, so the left pad moved
                    // the highlight and had it put straight back. **And none while the left
                    // thumb is turning the list** (`MenuWheel::turning`): a right thumb shifting
                    // on its pad meanwhile put it back too -- on the Beam Pro, where the phone is
                    // both, at every frame of a swipe.
                    let here = (p.right_pad.x, p.right_pad.y);
                    let moved = menu_pad_was.map_or(true, |was: (f32, f32)| (here.0 - was.0).abs() + (here.1 - was.1).abs() > 0.003);
                    menu_pad_was = Some(here);
                    if let Some((crate::scene::MenuTarget::Row(index), _)) = target.filter(|_| moved && !menu_turn.turning()) {
                        // A tick per row crossed, as the D-pad's steps are felt as presses.
                        if shell.point(index) {
                            if let Some(c) = controller.as_ref() {
                                c.pulse(spatiand_input::HapticPad::Right, spatiand_input::Feel::Tick);
                            }
                        }
                    }
                    let aim = pointer::Aim {
                        ray,
                        // No window: the index is never read, only the hit's depth, which is
                        // what puts the reticle on the card rather than behind it -- or on the
                        // keyboard, when that is what the ray is on.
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
            // A ray that is on the card is not also on the keyboard behind it: the card has it, so
            // a click chooses the row and does not type a key through it.
            let mut right_aim = if menu_pointed.is_some() { None } else { right_aim };
            // Another pad's touchpad clicks as a whole, and is only seen as a state, so its
            // press is the edge of that state.
            let pad_clicked = deck_input.is_some_and(|p| p.right_pad.clicked);
            let pad_click = pad_clicked && !menu_click_was;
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
                let pressed_now = pad_click
                    || controller.as_ref().is_some_and(|c| {
                        c.just_pressed(spatiand_input::Control::RPadClick) || c.just_pressed(spatiand_input::Control::R2)
                    });
                if pressed_now && !menu_turn.caught(std::time::Instant::now()) {
                    if let Some(key) =
                        crate::input_map::press_keyboard_in_launcher(&mut shell, &mut keyboard, hit.u, hit.v, &mut pointed_events)
                    {
                        if let Some(c) = controller.as_ref() {
                            c.pulse(spatiand_input::HapticPad::Right, spatiand_input::Feel::Click);
                        }
                        if keyboard.click {
                            clicks.play();
                        }
                        keyboard_struck.retain(|(k, _)| k.code != key.code);
                        keyboard_struck.push((key, std::time::Instant::now()));
                    }
                }
            }
            if let Some(target) = menu_pointed {
                // A tap that stopped a gliding list is that, and chooses nothing.
                let caught = menu_turn.caught(std::time::Instant::now());
                if !caught
                    && (pad_click
                        || controller.as_ref().is_some_and(|c| {
                            c.just_pressed(spatiand_input::Control::RPadClick)
                                || c.just_pressed(spatiand_input::Control::R2)
                        }))
                {
                    if let Some(c) = controller.as_ref() {
                        c.pulse(spatiand_input::HapticPad::Right, spatiand_input::Feel::Click);
                    }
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
            // Whether a hand moved, in the pad's own coordinates rather than the ray's. The
            // ray is cast through the head, so it sweeps the room when the buddy turns with
            // no thumb involved -- watching it would be head tracking wearing a hat.
            {
                let touched = |pad: &spatiand_input::Pad| pad.touched.then_some((pad.x, pad.y));
                let hands = crate::attention::Hands {
                    right: pads.as_ref().filter(|_| mouse_pad.is_none()).and_then(|p| touched(&p.right_pad)),
                    left: pads.as_ref().and_then(|p| touched(&p.left_pad)),
                    mouse: desk.as_ref().and_then(|d| d.cursor()).map(|(x, y, _)| (x, y)),
                };
                if hands.moved_from(&last_hands) {
                    runtime.state.attention.stir();
                }
                last_hands = hands;
            }
            // The mouse aims the same way a thumb does: a position from -1 to 1, through the
            // head's orientation. It keeps its own position because a mouse only ever says how
            // far it has moved. (Its left button is the pads' part's, `mouse_pad` above.)
            let mouse_aim = mouse_cursor.map(|(x, y, _)| {
                pointer::aim(
                    ray_from_pad(x, y, orientation, origin, &pointer_config),
                    if past_windows { &[] } else { &windows[..] },
                )
            });
            // The mouse has the pointer only with no thumb on a pad, or while it is pressed
            // (`desk::MouseHand`), and then a pointer held where its button went down is let go by
            // the mouse's own movement far sooner than by the head's. See `pointer::press_hold`.
            pointers.aimed_by_mouse(mouse_pad.is_some().then_some(orientation));

            // Each window's mark, for the state it is in, and the `⋯` of the one whose menu is open.
            window_tools.mark(&mut windows, &shell, on_screen.as_ref());

            // Light the close button whichever hand is over it. Either pad can press it, so
            // lighting only the one under the dominant hand would leave the other pressing a
            // control that never acknowledged it was aimed at.
            let mut over_speaker: Option<(usize, f32)> = None;
            for aim in [right_aim.as_ref(), left_aim.as_ref(), mouse_aim.as_ref()]
                .into_iter()
                .flatten()
            {
                // On a menu, its own window: not the one behind where it hangs past its edge.
                let Some(index) = aim.window() else { continue };
                let Some(quad) = windows.get_mut(index) else {
                    continue;
                };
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

            // The left thumb is only a wheel while nothing else is claiming it: a menu takes the
            // pads entirely, and a drag uses that same thumb to set the window's distance. The
            // ground it covers meanwhile has to be forgotten rather than saved up, or it all
            // arrives as one scroll the moment the thumb is handed back.
            //
            // **In a menu it is the wheel still, and what it turns is the list**: a row for
            // every step of the thumb's travel, up revealing what is below as a page does, and
            // on by itself after a thumb that left from the rim, slowing (`MenuWheel`, the same
            // on the Beam Pro's touch area). The pointer reaches only the rows in view.
            if shell.menu_is_open() {
                // The page's share still owed is not sent once a menu has the wheel.
                left_spread.forget();
                // A mouse's wheel, or two fingers on a trackpad, turns the list too, a row for a
                // notch and a half, as on the Mac and the Beam Pro (`input_map::wheel_in_menu`).
                for event in &mouse_events {
                    if let crate::desk::DeskEvent::Scroll { dy, .. } = *event {
                        crate::input_map::wheel_in_menu(&mut shell, &mut mouse_menu_wheel, (-dy / 15.0) as f32, &mut pointed_events);
                    }
                }
                let pad = deck_input.as_ref().map(|p| p.left_pad).unwrap_or_default();
                let scroll = left_scroll.update(&pad);
                let steps = menu_turn.update(scroll, &pad, std::time::Instant::now());
                if crate::input_map::turn_menu(&mut shell, &mut menu_turn, steps, &mut pointed_events) && steps.by_hand {
                    if let Some(c) = controller.as_ref() {
                        c.pulse(spatiand_input::HapticPad::Left, spatiand_input::Feel::Tick);
                    }
                }
            } else {
                menu_turn.forget();
                mouse_menu_wheel = 0.0;
                menu_pad_was = None;
                if pointers.drag.is_some() {
                    left_scroll.forget();
                    left_spread.forget();
                }
            }

            // The assistant's figure is held only while the room's drag is its own: a menu that
            // took the pointer away let go of it too.
            if !matches!(pointers.drag, Some(Drag::Figure)) {
                scene.avatar_let_go_unplaced();
            }
            // A menu takes the pointer away -- except a menu asking for text, which needs it to
            // reach the keyboard. Windows still get nothing from it then; see below.
            if shell.menu_is_open() && !shell.wants_text() {
                // A menu takes the pointer away. Anything held has to be let go, or the client
                // underneath is left believing a drag is still running.
                pointers.release_all(&mut runtime.state, time_ms);
                // **The assistant is answered while it is up** (`crate::assist`): what it asks to
                // read or see as ever, and a window it would point at, press or type in refused
                // at once, and why -- the menu has the pointer and the keys. Its questions waited
                // here, unanswered, for as long as the menu was open.
                pointed_events.extend(crate::assist::serve(&mut runtime.state, Some(&shell), &windows, &mut renderer, time_ms, crate::assist::Shown { sight: Some(crate::assist::Sight { orientation, stereo }), menu: true }, &scene));
            } else {
                // A drag in progress owns the window and ignores everything else.
                match pointers.drag {
                    Some(Drag::Move {
                        ref window,
                        ref mut yaw_offset,
                        ref mut pitch_offset,
                    }) => {
                        if let Some(mut placement) = runtime.state.layout.get(window) {
                            // The left thumb sets the distance while the right holds
                            // the window. No click needed: reaching for a second
                            // button while already holding something is awkward, and
                            // the thumb is on the pad anyway.
                            //
                            // Whether or not the right thumb is still on its pad: the window
                            // is held by the click, and a thumb lifted from a pad that is
                            // being pressed by its edge must not stop the other hand's work.
                            if let Some(p) = pads.as_ref() {
                                if p.left_pad.touched {
                                    if let Some(previous) = drag_left_y {
                                        let delta = (p.left_pad.y - previous) as f64;
                                        let radius =
                                            (placement.radius + delta * 2.5).clamp(0.8, 8.0);
                                        // The window is held by the spot that was grabbed, and
                                        // that spot stays under the pointer at any distance:
                                        // see `Placement::held_at`.
                                        let nearer = placement.held_at(radius);
                                        *yaw_offset *= nearer;
                                        *pitch_offset *= nearer;
                                    }
                                    drag_left_y = Some(p.left_pad.y);
                                } else {
                                    drag_left_y = None;
                                }
                            }
                            if let Some(a) = right_aim.as_ref() {
                                let d = a.ray.direction;
                                // Relative to where it was grabbed, so the window hangs
                                // from the point you took hold of rather than snapping its
                                // centre to the ray.
                                placement.yaw = d.y.atan2(d.x) + *yaw_offset;
                                placement.pitch = crate::window::clamp_pitch(
                                    d.z.clamp(-1.0, 1.0).asin() + *pitch_offset,
                                );
                            }
                            runtime.state.layout.set(window, placement);
                        }
                    }
                    Some(Drag::Resize { ref window, .. }) => {
                        if let Some(a) = right_aim.as_ref() {
                            if let Some(out) =
                                pointers.drag.as_ref().and_then(|d| d.resized(&a.ray))
                            {
                                // Ask the client for a buffer the new size. It answers in its
                                // own time -- a configure is a request, not an assignment -- and
                                // the window is moved as it does, so that the edge opposite
                                // stays put (`PointerState::hold_edge`).
                                runtime.state.request_size(
                                    window,
                                    (out.pixels.0 as i32, out.pixels.1 as i32).into(),
                                );
                            }
                        }
                    }
                    // The assistant's figure, held: it goes with the pointer (`crate::avatar`).
                    Some(Drag::Figure) => {
                        if let Some(a) = right_aim.as_ref() {
                            scene.avatar_drag(&a.ray);
                        }
                    }
                    // Both pads pressed together: a gesture of the window under the pointer,
                    // which stays where the presses found it -- a pinch zooms about it.
                    None if pressed.together => {
                        // The left thumb is half of the gesture, not a wheel. A scroll it was in
                        // the middle of ends as any other does: late, carrying no speed.
                        left_scroll.forget();
                        left_spread.forget();
                        if scrolled_at.is_some_and(|at| at.elapsed() >= GESTURE_ENDS_AFTER) {
                            pointers.scroll_fling(&mut runtime.state, time_ms);
                            scrolled_at = None;
                        }
                        if let Some(sweep) = pressed.sweep {
                            // A mouse's own back and forward buttons, which a browser takes
                            // where the pointer is, rather than keys to whatever has the keyboard.
                            let button = match sweep {
                                spatiand_input::Sweep::Back => BTN_SIDE,
                                spatiand_input::Sweep::Forward => BTN_EXTRA,
                            };
                            pointers.button(&mut runtime.state, button, true, time_ms);
                            pointers.button(&mut runtime.state, button, false, time_ms);
                            if let Some(c) = controller.as_ref() {
                                c.pulse(spatiand_input::HapticPad::Left, spatiand_input::Feel::Tick);
                                c.pulse(spatiand_input::HapticPad::Right, spatiand_input::Feel::Tick);
                            }
                            log::info!("both pads swept: {sweep:?}");
                        }
                        if let Some(scale) = pressed.pinch {
                            pointers.pinch(&mut runtime.state, scale as f64, time_ms);
                        }
                    }
                    None => {
                        // Both thumbs moving together manipulates the focused window and takes
                        // the pads away from pointing. Merely *resting* a thumb does not --
                        // that is common while pointing with the other hand, and the gesture's
                        // deadband is what separates the two.
                        let gesturing = two_handed.map(|d| !d.is_negligible()).unwrap_or(false);
                        if gesturing {
                            // A gesture is not a scroll.
                            left_scroll.forget();
                            left_spread.forget();
                            if let Some(delta) = two_handed {
                                let focused = runtime
                                    .state
                                    .space
                                    .elements()
                                    .find(|w| runtime.state.layout.is_focused(w))
                                    .cloned();
                                if let Some(window) = focused {
                                    if let Some(mut placement) = runtime.state.layout.get(&window) {
                                        // Pad units are roughly a radian of arc across, so the
                                        // window follows the thumbs at about the rate they move.
                                        placement.yaw -= delta.pan.0 as f64 * 0.6;
                                        placement.pitch = crate::window::clamp_pitch(
                                            placement.pitch + delta.pan.1 as f64 * 0.6,
                                        );
                                        // Spreading brings it nearer: its size is its
                                        // application's (`window::METRES_PER_POINT`).
                                        placement.radius =
                                            (placement.radius / delta.scale as f64).clamp(0.8, 8.0);
                                        runtime.state.layout.set(&window, placement);
                                    }
                                }
                            }
                        } else {
                            // One cursor at a time, and the right thumb wins.
                            //
                            // Two pointers both claiming to be "the" cursor is why interacting
                            // with a real application felt arbitrary: whatever the left thumb
                            // was resting on decided where a scroll landed, while the visible
                            // thing being aimed was the right one. The right pad owns the
                            // cursor whenever it is touched; the left pad only inherits it
                            // when the right thumb is off the pad entirely.
                            // A mouse that is being used wins, because somebody with a hand on
                            // one is not also aiming a thumb; when it has faded it has no aim
                            // at all and the pads have it back.
                            // A thumb on a pad outranks the mouse, and that is the way round it
                            // has to be. A mouse cursor lingers after the last movement so it
                            // can be found again -- and while it lingered it held the cursor,
                            // so clicking the right pad clicked wherever the mouse had been
                            // left. Whoever is actively aiming owns the cursor; a resting mouse
                            // is only a mark on the view until it moves again.
                            let cursor_aim =
                                match (right_aim.as_ref(), left_aim.as_ref(), mouse_aim.as_ref()) {
                                    (Some(right), _, _) => Some(right),
                                    (None, Some(left), _) => Some(left),
                                    (None, None, mouse) => mouse,
                                };
                            // **Hover is reported, always.** A thumb resting over an
                            // application played with the gamepad used to withdraw the
                            // pointer entirely -- a game hears hover as the buddy picking up
                            // a mouse and stalls switching over, so it was only given the
                            // pointer once something was clicked. That guess cost more than
                            // it saved: a viewer with a real interface in it needs hover to
                            // work at all, and where the pointer is is not something to be
                            // clever about. It behaves like a mouse on a desk. If a pad game
                            // ever stalls on this again it comes back as a switch in that
                            // application's own layout, not as a rule about every application.
                            if let Some(a) = cursor_aim {
                                pointers.motion(&mut runtime.state, a, &windows, time_ms);
                            }
                            // The left pad is the wheel, and it turns whatever the cursor is
                            // on -- which is the right pad's target when that thumb is down.
                            if let Some(p) = pads.as_ref() {
                                // Both ways at once over a window that moves both ways under
                                // the hand (`set_scroll_free`): SpatiLoupe's pictures.
                                left_scroll.set_free(pointers.scroll_is_free(&runtime.state));
                                let scroll = left_scroll.update(&p.left_pad);
                                // This frame's share of the steps so far; all of it before a
                                // fling, which is thrown at the speed of the last steps given.
                                let (dx, dy) = match scroll {
                                    spatiand_input::Scroll::By { dx, dy } => left_spread.step(dx, dy),
                                    spatiand_input::Scroll::Fling => left_spread.flush(),
                                    spatiand_input::Scroll::Idle => left_spread.step(0.0, 0.0),
                                };
                                // Natural direction: dragging the thumb up sends the content
                                // up, which is what every touchpad does.
                                if dx != 0.0 || dy != 0.0 {
                                    pointers.scroll(
                                        &mut runtime.state,
                                        -(dx as f64) * SCROLL_SCALE,
                                        dy as f64 * SCROLL_SCALE,
                                        time_ms,
                                    );
                                    scrolled_at = Some(std::time::Instant::now());
                                }
                                match scroll {
                                    spatiand_input::Scroll::By { .. } => {}
                                    // Only ever sent when the thumb left from the rim: the
                                    // client turns this into a kinetic fling, so it is the
                                    // pad saying "carry on", not "settle down".
                                    spatiand_input::Scroll::Fling => {
                                        pointers.scroll_fling(&mut runtime.state, time_ms);
                                        scrolled_at = None;
                                    }
                                    // A gesture the thumb has left anywhere but the rim still
                                    // has to end, or a client never knows it did: Chromium
                                    // keeps the whole session's swipes as one gesture, held
                                    // to whatever the first one scrolled -- or to its back
                                    // gesture -- so nothing else would scroll. Ended late, it
                                    // throws nothing: a toolkit flings at the speed of the
                                    // last moments before `axis_stop`, and there are none
                                    // (Chromium gives up after 200 ms, the Mac host after 80).
                                    spatiand_input::Scroll::Idle => {
                                        if !p.left_pad.touched
                                            && !left_spread.owes()
                                            && scrolled_at.is_some_and(|at| at.elapsed() >= GESTURE_ENDS_AFTER)
                                        {
                                            pointers.scroll_fling(&mut runtime.state, time_ms);
                                            scrolled_at = None;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                // What the layout does with the mouse (`PointerState::layout_mouse`, every room loop's).
                if !shell.menu_is_open() {
                    pointers.layout_mouse(&mut runtime.state, &delivery, &windows, time_ms);
                }

                // What the mouse's other buttons and its wheel did. Aimed wherever its cursor is,
                // which is the only pointer it can be talking about.
                if let Some(aim) = mouse_aim.as_ref() {
                    for event in &mouse_events {
                        match *event {
                            crate::desk::DeskEvent::Button { code, pressed } => {
                                if pressed {
                                    // As a press of the pads' anywhere but on a menu.
                                    if !aim.on_popup() {
                                        pointers.dismiss_popups(&mut runtime.state);
                                    }
                                    pointers.motion(&mut runtime.state, aim, &windows, time_ms);
                                    crate::pointer::focus_pressed(&mut runtime.state, aim, &windows, false);
                                }
                                pointers.button(&mut runtime.state, code, pressed, time_ms);
                            }
                            crate::desk::DeskEvent::Scroll { dx, dy } => {
                                // A wheel notch is about fifteen units to a client, and libinput
                                // reports it in the same terms, so this is passed on as it comes.
                                pointers.scroll(&mut runtime.state, dx, dy, time_ms);
                            }
                            crate::desk::DeskEvent::Key { .. }
                            | crate::desk::DeskEvent::Power { .. } => {}
                        }
                    }
                }

                // Buttons. The pads and the face buttons both click, because pressing a pad
                // moves the thumb slightly as it goes down -- fine for a button, bad for a
                // precise click on something small.
                if let Some(p) = pads.as_ref() {
                    // The triggers are the same two buttons as the pad clicks, not a third and
                    // fourth thing to learn: R2 is the left button and L2 the right one, as
                    // they are everywhere else on this machine. Folding them in here rather
                    // than handling them separately is what makes that true without exception
                    // -- a trigger types on the keyboard, grabs a title bar and drags an edge,
                    // because as far as everything below is concerned the pad was clicked.
                    // Another pad's R2 and L2 are the same again.
                    //
                    // Updated unconditionally: hysteresis is state, and `||` would skip the
                    // call on any frame the pad was already down and strand it there.
                    let triggers = pointer_triggers.frame(delivery.pointer_clicks, p, controls.pad_triggers());
                    let [l2, r2] = triggers.held;
                    // A click is the level *or* the edge, and the edge is what makes this
                    // reliable. The controller is read at 250 Hz and drawn at 72: every frame
                    // drains several reports and keeps the last one's state, so a click that
                    // began and ended inside one frame's batch leaves no level behind at all.
                    // It was reported as roughly a third of clicks doing nothing, worked
                    // around by pressing twice -- which is exactly what you would do if the
                    // first press had fallen between two samples.
                    //
                    // The edge is recorded per report as they are drained, so it survives.
                    // Counting it here turns a press-and-release inside one frame into a
                    // press this frame and a release the next, which is a click.
                    let clicked_within_the_frame =
                        |control| controller.as_ref().is_some_and(|c| c.just_pressed(control));
                    // The pads' own clicks as `pressed` lets them through (above): late by a
                    // moment, and not at all while both are a gesture.
                    let right_click = pressed.right || r2 || mouse_hand.presses();
                    let left_click = pressed.left || l2;

                    // Confirm the press under the thumb that made it. Without this the pads
                    // feel dead: the click registers, the world responds, and the hand is
                    // told nothing -- which reads as the pad being broken rather than as
                    // missing feedback. Felt as the pad goes down, not when its click is let
                    // through: a gesture's presses are presses too. Not another pad's trigger,
                    // whose finger is not here.
                    let [l2_felt, r2_felt] = triggers.own;
                    let right_felt = p.right_pad.clicked
                        || r2_felt
                        || clicked_within_the_frame(spatiand_input::Control::RPadClick);
                    let left_felt = p.left_pad.clicked
                        || l2_felt
                        || clicked_within_the_frame(spatiand_input::Control::LPadClick);
                    if let Some(c) = controller.as_ref() {
                        if right_felt && !right_was_felt {
                            c.pulse(
                                spatiand_input::HapticPad::Right,
                                spatiand_input::Feel::Click,
                            );
                        }
                        if left_felt && !left_was_felt {
                            c.pulse(spatiand_input::HapticPad::Left, spatiand_input::Feel::Click);
                        }
                    }
                    right_was_felt = right_felt;
                    left_was_felt = left_felt;

                    // Where the keyboard is this frame, if it is up at all. Worked out once:
                    // the press, the resize drag and the drawing all have to agree, and three
                    // copies of this arithmetic is three chances for the keys to be somewhere
                    // other than where they are drawn.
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

                    // A press is on what the pointer rested on before pressing moved it, for the
                    // room's own targets -- a key, a title-bar button, a card -- as for an
                    // application's (`press_hold`): every decision below on this frame's aim.
                    if right_click && !right_was_down {
                        right_aim = right_aim.take().map(|a| pointers.pressed_aim(a, &windows, time_ms));
                    }
                    // What each pointer is over. Both pads, because both can type, and a key
                    // that lights up under one thumb but not the other would make the left one
                    // feel broken right up until you pressed it.
                    keyboard_hover.clear();
                    keyboard_reach = [None, None];
                    keyboard_border_hot = keyboard_resize.is_some();
                    if let Some(q) = keyboard_quad.as_ref() {
                        for (hand, aim) in [right_aim.as_ref(), left_aim.as_ref()]
                            .into_iter()
                            .enumerate()
                        {
                            let Some(aim) = aim else { continue };
                            let Some(hit) = spatiand_render::intersect_quad(&aim.ray, q) else {
                                continue;
                            };
                            // The whole plate, border included: the reticle belongs on the
                            // surface wherever it lands on it, not only over a key.
                            keyboard_reach[hand] = Some(hit);
                            match keyboard.target_at(hit.u, hit.v) {
                                Some(spatiand_shell::keyboard::Target::Key(k)) => {
                                    if !keyboard_hover.iter().any(|e: &&Key| e.code == k.code) {
                                        keyboard_hover.push(k);
                                    }
                                }
                                Some(spatiand_shell::keyboard::Target::Border) => {
                                    keyboard_border_hot = true
                                }
                                // Nothing to light up. The toggle does not rise the way a key
                                // does -- a raised cap is a picture of a key, and the reticle
                                // is already sitting on it saying where the ray landed.
                                Some(spatiand_shell::keyboard::Target::SoundToggle) => {}
                                None => {}
                            }
                        }
                    }

                    // A trackpad's press that the application's layout binds is the layout's,
                    // not the pointer's: the same in every room loop (`Controls::route_pad_press`).
                    // The Deck's own pads report no such presses, so here this changes nothing.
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

                    // A resize in progress owns the pointer until it is let go.
                    if let (Some(start), Some(q)) = (keyboard_resize, keyboard_quad.as_ref()) {
                        if right_click {
                            if let Some(a) = right_aim.as_ref() {
                                if let Some(hit) = spatiand_render::ray::intersect_plane(&a.ray, q)
                                {
                                    // How far out from the middle the pointer is now, against
                                    // where it was when the frame was grabbed. Measured from
                                    // the centre so the gesture is "pull it bigger" in any
                                    // direction rather than a per-edge drag -- the keyboard
                                    // keeps its aspect, so there is nothing a per-edge drag
                                    // could mean that this does not.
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

                    // The keyboard is tested before any window. It deliberately hangs in
                    // front, and a keystroke must never also click through to what is behind.
                    //
                    // **Either thumb types.** Both pads aim, so both should be able to press a
                    // key -- one finger hunting across a whole keyboard is the slowest way to
                    // type anything, and the two-thumb reach is the one thing this layout has
                    // over a phone's. Only the right pad grabs the resize frame, because the
                    // left one is also the scroll and depth control and a frame it could seize
                    // would make those unpredictable near the keyboard's edge.
                    let mut typed = false;
                    let mut left_typed = false;
                    if keyboard_resize.is_none() {
                        for (aim, went_down, right_hand) in [
                            (right_aim.as_ref(), right_click && !right_was_down, true),
                            (left_aim.as_ref(), left_click && !left_was_down, false),
                        ] {
                            if !went_down {
                                continue;
                            }
                            let (Some(a), Some(q)) = (aim, keyboard_quad.as_ref()) else {
                                continue;
                            };
                            let Some(hit) = spatiand_render::intersect_quad(&a.ray, q) else {
                                continue;
                            };
                            match keyboard.target_at(hit.u, hit.v) {
                                Some(spatiand_shell::keyboard::Target::Key(key)) => {
                                    if right_hand {
                                        typed = true;
                                    } else {
                                        left_typed = true;
                                    }
                                    // No pulse here: the block above already buzzed whichever
                                    // pad was clicked, and a second one on the same press is
                                    // felt as a rattle rather than as confirmation.
                                    if keyboard.click {
                                        clicks.play();
                                    }
                                    if key.role == spatiand_shell::keyboard::Role::Dictate {
                                        dictation.press(&runtime.state, shell.wants_text());
                                    } else if crate::input_map::press_emoji(&mut runtime.state, &mut shell, &mut keyboard, &mut prefs, key, time_ms) {
                                        // An emoji: typed as the text it is.
                                    } else if let Some(stroke) = keyboard.press(key) {
                                        if shell.wants_text() {
                                            typed_event = typed_event
                                                .or(type_into_shell(&mut shell, key, &stroke));
                                        } else if shell.searches() {
                                            typed_event = typed_event.or(
                                                crate::input_map::stroke_in_launcher(&mut shell, key, &stroke),
                                            );
                                        } else {
                                            send_stroke(&mut runtime.state, stroke, time_ms);
                                        }
                                    }
                                    keyboard.after_press(key);
                                    // Shown as pressed for a moment. See `PRESS_SHOWN`.
                                    keyboard_struck.retain(|(k, _)| k.code != key.code);
                                    keyboard_struck.push((key, std::time::Instant::now()));
                                }
                                Some(spatiand_shell::keyboard::Target::SoundToggle) => {
                                    // Counts as having typed, so this press does not also fall
                                    // through to the code that shuts a client's menus.
                                    if right_hand {
                                        typed = true;
                                    } else {
                                        left_typed = true;
                                    }
                                    toggle_click(&mut keyboard, &mut prefs, &clicks);
                                }
                                Some(spatiand_shell::keyboard::Target::Border) if right_hand => {
                                    typed = true;
                                    keyboard_resize = Some((keyboard.scale, span(hit.u, hit.v)));
                                }
                                _ => {}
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
                    // What a client asked the room to start (a link for SpatiMesh): started as
                    // from the launcher, with a place for its sound.
                    pointed_events.extend(runtime.state.own_launches.get_or_insert_with(Vec::new).drain(..).map(ShellEvent::LaunchOwn));
                    pointed_events.extend(crate::assist::serve(&mut runtime.state, Some(&shell), &windows, &mut renderer, time_ms, crate::assist::Shown { sight: Some(crate::assist::Sight { orientation, stereo }), menu: false }, &scene));
                    crate::spatikey::serve(&mut runtime.state, time_ms);

                    if !typed
                        && !shell.wants_text()
                        && right_click
                        && pointers.drag.is_none()
                        && !right_was_down
                    {
                        // Anything but a click on the menu itself closes the menus -- the title
                        // bar, another window, empty sky. Spatiand hands out no popup grabs, so
                        // this is the only thing that ever tells a client its menu is over.
                        if !right_aim.as_ref().map(|a| a.on_popup()).unwrap_or(false) {
                            pointers.dismiss_popups(&mut runtime.state);
                        }
                        match right_aim.as_ref() {
                            // SpatiKey's card, over the others while a finger is wanted on the
                            // Mac: pressed, it does nothing, and nothing reaches the card under it.
                            Some(a)
                                if crate::spatikey::owns_notice()
                                    && scene.notice_hit(&a.ray, orientation) => {}
                            // Dictation's card: a terminal's text waiting there is typed by
                            // pressing it (without Enter). It floats in front of everything.
                            Some(a)
                                if dictation.owns_notice()
                                    && scene.notice_hit(&a.ray, orientation) =>
                            {
                                if let Some(said) = dictation.take_review() {
                                    type_text(&mut runtime.state, &mut shell, &said, time_ms);
                                }
                            }
                            // The assistant's card (a reminder, say): pressed, it is put away.
                            Some(a)
                                if !crate::assist::notice().is_empty()
                                    && scene.notice_hit(&a.ray, orientation) =>
                            {
                                crate::assist::notice_pressed();
                            }
                            // The card saying where a window opened out of view: pressed, it goes.
                            Some(a)
                                if !crate::window::opened_notice().is_empty()
                                    && scene.notice_hit(&a.ray, orientation) =>
                            {
                                crate::window::opened_pressed();
                            }
                            // The card asking whether to install what was dropped into the room:
                            // pressing it is "yes". It floats in front of everything.
                            Some(a)
                                if crate::install::asking()
                                    && scene.notice_hit(&a.ray, orientation) =>
                            {
                                crate::install::accept();
                            }
                            // A notification of this Deck's own applications: pressed, its
                            // application is told (its default action) and the card goes, as
                            // pressing the Mac's banner opens what it came from.
                            Some(a)
                                if crate::install::notice().is_empty()
                                    && crate::notifications::showing()
                                    && scene.notice_hit(&a.ray, orientation) =>
                            {
                                crate::notifications::pressed();
                            }
                            // A notification of a host's, which the buddy cannot see the
                            // screen of: pressed, the host does what pressing it there does (a
                            // Mac opens what it came from, and shows it here) and the card goes.
                            Some(a)
                                if crate::install::notice().is_empty()
                                    && remotes.notice_showing()
                                    && scene.notice_hit(&a.ray, orientation) =>
                            {
                                remotes.notice_pressed();
                            }
                            // The assistant's figure, drawn in front of every window: taken hold
                            // of to be put somewhere else, or put back by a double press
                            // (`crate::avatar::place`) -- nothing of it reaches a window.
                            Some(a) if scene.avatar_hit(&a.ray) => {
                                if let Some(put) = scene.avatar_press(&a.ray) {
                                    prefs.put_figure(put);
                                }
                                pointers.drag = Some(Drag::Figure);
                            }
                            // Before the title bar: the button sits inside the bar, so testing
                            // the bar first would start a drag and never reach this.
                            Some(a) if a.zone == Some(Zone::Mute) => {
                                if let Some(quad) = a.hit.and_then(|(i, _)| windows.get(i)) {
                                    if let Some(id) = runtime.state.layout.id_of(&quad.window) {
                                        let now = quad.sound.map(|s| s.muted).unwrap_or(false);
                                        spatial_audio.set_muted(id, !now);
                                        log::info!(
                                            "{} {}",
                                            if now { "unmuted" } else { "muted" },
                                            runtime
                                                .state
                                                .title_of(&quad.window)
                                                .unwrap_or_else(|| "a window".into())
                                        );
                                    }
                                }
                            }
                            // Its application's own menus, as a list: a Mac window's, from its
                            // host. Before the title bar, for the same reason as mute and close.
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
                                        runtime
                                            .state
                                            .title_of(&quad.window)
                                            .unwrap_or_else(|| "a window".into())
                                    );
                                    runtime.state.close_window(&quad.window);
                                }
                            }
                            Some(a) if a.on_title => {
                                if let Some((index, _)) = a.hit {
                                    if let Some(quad) = windows.get(index) {
                                        runtime.state.focus_window(&quad.window);
                                        let d = a.ray.direction;
                                        let (ray_yaw, ray_pitch) =
                                            (d.y.atan2(d.x), d.z.clamp(-1.0, 1.0).asin());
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
                                if let (Some((index, hit)), Some(Zone::Resize(edge))) =
                                    (a.hit, a.zone)
                                {
                                    if let Some(quad) = windows.get(index) {
                                        runtime.state.focus_window(&quad.window);
                                        if let Some(placement) =
                                            runtime.state.layout.get(&quad.window)
                                        {
                                            pointers.drag = Some(Drag::Resize {
                                                window: quad.window.clone(),
                                                edge,
                                                start_quad: crate::pointer::quad_of(
                                                    quad.pixels,
                                                    &placement,
                                                ),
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
                                // Same reason as the right button below: the cursor is not
                                // moved on a frame the two-thumb gesture owns the pads, so a
                                // click on one of those frames would land wherever it was left.
                                pointers.motion(&mut runtime.state, a, &windows, time_ms);
                                // The window the press is on -- its menu's own, where a menu
                                // hangs over another window (`Aim::window`) -- or, on none, the
                                // room, which has no quad to hit: it takes focus back the way a
                                // window does when it is clicked.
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

                    // The left pad and the left trigger are the right mouse button, and nothing
                    // else. There used to be a second job here -- clicking left while the right
                    // pad was over a title bar pushed the window away or pulled it closer --
                    // and it had to go: it fired on the right pad merely *hovering* a bar
                    // rather than holding one, so pointing anywhere near the top of a window
                    // silently swallowed the context menu. Distance is already set by sliding
                    // the left thumb during a move, with no click at all (see Drag::Move
                    // above), so nothing was lost by taking the click back.
                    if left_click && !left_was_down && !left_typed {
                        // Aimed where the visible laser is, and only if there is one. A click
                        // with no thumb on either pad has no target but the stale one the
                        // cursor was left on, which is the same reason the face buttons below
                        // wait for an aim.
                        if let Some(a) = right_aim.as_ref().or(left_aim.as_ref()) {
                            if !a.on_popup() {
                                pointers.dismiss_popups(&mut runtime.state);
                            }
                            // Put the cursor under the ray *first*. Motion is skipped on any
                            // frame the two-thumb gesture claimed the pads, and pressing the
                            // left pad while the right thumb rests on its own is exactly that
                            // frame -- so without this the menu opens wherever the cursor was
                            // stranded rather than where the laser is pointing.
                            pointers.motion(&mut runtime.state, a, &windows, time_ms);
                            // On the room, as the left button above: a viewer's own menu
                            // is opened this way, and should find the room focused.
                            crate::pointer::focus_pressed(&mut runtime.state, a, &windows, keyboard_reach.iter().any(Option::is_some));
                            pointers.button(&mut runtime.state, BTN_RIGHT, true, time_ms);
                        }
                    } else if !left_click && left_was_down {
                        pointers.button(&mut runtime.state, BTN_RIGHT, false, time_ms);
                    }
                    right_was_down = right_click;
                    left_was_down = left_click;

                    // Face buttons, only while a thumb is on a pad -- otherwise A would click
                    // whatever the stale cursor was over, and A is also the menus' select.
                    //
                    // And only where the application's layout has not claimed them. In a game A
                    // is jump, and a jump must not also click on whatever the laser is over.
                    //
                    // A press, that is. The release of one that went to the window is sent
                    // wherever the thumb is by then, or the window is left holding the button
                    // until the thumb next comes down, and takes that for the end of a drag.
                    {
                        let aiming = right_aim.is_some() && mouse_pad.is_none();
                        for (control, button, mapped) in [
                            (spatiand_input::Control::A, BTN_LEFT, controls.binds(spatiand_mapper::Button::A)),
                            (spatiand_input::Control::B, BTN_RIGHT, controls.binds(spatiand_mapper::Button::B)),
                            (spatiand_input::Control::X, BTN_MIDDLE, controls.binds(spatiand_mapper::Button::X)),
                        ] {
                            let was = face_down.contains(&button);
                            if mapped && !was {
                                continue;
                            }
                            // A layout that takes the button over while it is held ends it too.
                            let down = p.buttons.is_down(control) && !mapped;
                            if down && !was && aiming {
                                face_down.push(button);
                                pointers.button(&mut runtime.state, button, true, time_ms);
                            } else if !down && was {
                                face_down.retain(|b| *b != button);
                                pointers.button(&mut runtime.state, button, false, time_ms);
                            }
                        }
                    }
                } else if deck_input.is_none() {
                    // The mouse has faded away: no key is left raised under it.
                    keyboard_hover.clear();
                    keyboard_reach = [None, None];
                    keyboard_border_hot = false;
                    // **No controller at all** -- a PC with only a keyboard and a mouse --: what
                    // the pads' part above does that needs no pad, in its order, done here. What
                    // was said was never typed, SpatiKey never typed, and the assistant was never
                    // answered. (Never so on the Deck, whose controller is always there: its turn
                    // is the pads' part above, as it was.)
                    if missing.is_none() {
                        dictation.follow(&runtime.state, shell.wants_text());
                        if let Some(said) = dictation.tick() {
                            type_text(&mut runtime.state, &mut shell, &said, time_ms);
                        }
                    }
                    pointed_events.extend(runtime.state.own_launches.get_or_insert_with(Vec::new).drain(..).map(ShellEvent::LaunchOwn));
                    pointed_events.extend(crate::assist::serve(&mut runtime.state, Some(&shell), &windows, &mut renderer, time_ms, crate::assist::Shown { sight: Some(crate::assist::Sight { orientation, stereo }), menu: false }, &scene));
                    crate::spatikey::serve(&mut runtime.state, time_ms);
                }
            }

            // A secondary press on a window's bar opens the same menu as its `⋯`.
            if let Some(window) = pointers.bar_secondary.take() {
                pointed_events.extend(window_tools.open(&mut runtime.state, &mut shell, &window, on_screen.as_ref()));
            }

            // --- draw the scene into the offscreen texture ---
            //
            // Only when there is somewhere for it to go. While the last frame is still on its
            // way to the glasses, this loop keeps turning every few milliseconds so input stays
            // fresh -- and it used to draw the whole stereo scene on every one of those turns
            // and throw it away: 380 waits for flip for 144 frames shown in two seconds, about
            // 260 full draws a second to show 72, on the one GPU the game in front is also
            // using. The frame that reaches the glasses is drawn on the turn its predecessor's
            // flip completes, exactly as before, so nothing is added to the head's latency.
            //
            // Nothing dispatches the event loop between here and the flip check under
            // `--- present ---`, so the answer read now is the one that check will see.
            let flip_waiting = pending_flip && !vblank.borrow().contains(&crtc);
            // A picture owed, and this the frame it is to be read from: none of the room's
            // menus in it, and drawn without the pointer. Asked only of a frame that is drawn.
            let shot = if flip_waiting { None } else { shots.due(&shell, scene.is_dismissing()) };
            let no_pointer = shot.is_some_and(|take| take.bare);
            if !flip_waiting {
                draws += 1;
                let snapshot = panel;
                let scene = &scene;
                let shell = &shell;
                let windows = &windows;
                let right_aim = &right_aim;
                let menu_aim = &menu_aim;
                let left_aim = &left_aim;
                let keyboard_open = keyboard.open;
                let keyboard_state = &keyboard;
                let keyboard_hot = keyboard_border_hot;
                let keyboard_raised = &keyboard_hover;
                let pressed_now: Vec<&'static Key> =
                    keyboard_struck.iter().map(|(key, _)| *key).collect();
                let keyboard_down = &pressed_now;
                let figure_places = &prefs.figure_places;
                renderer.with_context(|gl| unsafe {
                    gl.BindFramebuffer(ffi::FRAMEBUFFER, target_fbo);
                    gl.Disable(ffi::SCISSOR_TEST);
                    gl.ClearColor(0.02, 0.02, 0.05, 1.0);
                    gl.Viewport(0, 0, w as i32, h as i32);
                    gl.Clear(ffi::COLOR_BUFFER_BIT);

                    // SPATIAND_TEST_PATTERN bisects "is anything reaching the display at all"
                    // from "is my scene drawing correctly". It uses nothing but scissored clears
                    // - no shader, no texture, no transform - so if this does not show up, the
                    // problem is in presentation rather than in the scene. Distinct colours per
                    // eye also prove the side-by-side split is landing where it should: each eye
                    // should see ONE flat colour, not both.
                    if test_pattern {
                        gl.Enable(ffi::SCISSOR_TEST);
                        let half = if on_glasses { w as i32 / 2 } else { w as i32 };
                        gl.Scissor(0, 0, half, h as i32);
                        gl.ClearColor(0.8, 0.1, 0.1, 1.0); // left eye: red
                        gl.Clear(ffi::COLOR_BUFFER_BIT);
                        if on_glasses {
                            gl.Scissor(half, 0, half, h as i32);
                            gl.ClearColor(0.1, 0.7, 0.2, 1.0); // right eye: green
                            gl.Clear(ffi::COLOR_BUFFER_BIT);
                        }
                        gl.Disable(ffi::SCISSOR_TEST);
                        gl.BindFramebuffer(ffi::FRAMEBUFFER, 0);
                        return;
                    }

                    let views: &[(EyeSide, i32, i32)] = if on_glasses {
                        &[
                            (EyeSide::Left, 0, w as i32 / 2),
                            (EyeSide::Right, w as i32 / 2, w as i32 / 2),
                        ]
                    } else {
                        &[(EyeSide::Left, 0, w as i32)]
                    };
                    // Flip vertically when drawing into the offscreen texture.
                    //
                    // GL renders with the origin at the BOTTOM-left, so rendering into a
                    // texture stores the image with row 0 holding its bottom. The compositor
                    // then samples that texture with row 0 as the top, and everything comes
                    // out mirrored top-to-bottom. It does not read as a clean 180 degree
                    // rotation - glyphs are individually flipped while the line order
                    // reverses - which is why it is harder to read than upside-down text.
                    //
                    // Folded into the eye's projection rather than applied per draw call, so
                    // that everything downstream - the skybox's inverse view-projection
                    // included - stays consistent with it automatically.
                    //
                    // Only the offscreen path needs this. The nested winit backend draws
                    // straight into a GL surface that is presented with GL's own convention,
                    // so no correction applies there.
                    let flip_y = Mat4::from_scale(Vec3::new(1.0, -1.0, 1.0));

                    // The assistant's figure, drawn for each eye before the eyes are -- with the
                    // same flip, so that its picture and its place agree with everything else.
                    if !waiting {
                        let eyes: Vec<spatiand_render::Eye> = views
                            .iter()
                            .map(|(side, _, _)| {
                                let mut eye = spatiand_render::eye_for(*side, orientation, DVec3::ZERO, &stereo);
                                eye.projection = flip_y * eye.projection;
                                eye
                            })
                            .collect();
                        scene.prepare_avatar(gl, orientation, &eyes, (stereo.h_fov_deg, stereo.v_fov_deg()), prefs.pip_corner, windows, figure_places);
                    }

                    for (side, x, vw) in views {
                        gl.Viewport(*x, 0, *vw, h as i32);
                        let mut eye =
                            spatiand_render::eye_for(*side, orientation, DVec3::ZERO, &stereo);
                        eye.projection = flip_y * eye.projection;

                        // Behind everything, and only once there is a world to be behind: the
                        // waiting screen is not a place, so it keeps its plain dark backdrop.
                        if !waiting {
                            scene.draw_sky(gl, &eye);
                            scene.draw_windows(gl, &eye, &windows);
                            scene.draw_avatar(gl, &eye);
                            // The time and the battery, in the corner of the view. Not over a
                            // menu, which is the whole view while it is open.
                            if !shell.menu_is_open() {
                                scene.draw_status(gl, &eye, orientation);
                            }
                            // The card too, unless dictation listens: that is said whatever is open.
                            if !shell.menu_is_open() || dictation.look() == spatiand_shell::keyboard::Dictating::Listening {
                                scene.draw_notice(gl, &eye, orientation);
                            }
                        }
                        // Under the focused window, and drawn before the menus so a menu opened
                        // over it still reads as being in front.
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
                        scene.draw_menu(gl, &eye, &shell, (stereo.h_fov_deg, stereo.v_fov_deg()));
                        scene.draw_radial(gl, &eye, orientation);
                        // The volume, for a moment after it changes. Over a menu too -- it answers a
                        // button just pressed, whatever is open -- but not on the waiting screen, which
                        // is not the room.
                        if !waiting {
                            scene.draw_volume(gl, &eye, orientation);
                        }
                        // While a resize is running the cursor keeps the edge's shape even
                        // once the ray has left the window -- which it does immediately, since
                        // dragging an edge outward means aiming past where the window was.
                        let dragging_edge = match pointers.drag {
                            Some(Drag::Resize { edge, .. }) => Some(edge),
                            _ => None,
                        };
                        // Only the thumb that owns the cursor gets a pointer and a beam.
                        // Two lasers with only one of them meaning anything is worse than one:
                        // it is not discoverable which is which, and the idle one is drawn
                        // across whatever you are trying to read.
                        // Hidden only while the right pad is actually *pressed*. Merely resting
                        // a thumb on it is the normal state while the other hand does
                        // something -- during a two-thumb zoom, for instance -- and blanking
                        // the left beam then removes the pointer you are working with.
                        let right_owns =
                            pads.as_ref().map(|p| p.right_pad.clicked).unwrap_or(false);
                        for (aim, aimed_by, on_keys, fade) in [
                            (
                                right_aim.as_ref().or(menu_aim.as_ref()),
                                if mouse_pad.is_some() { crate::scene::Pointing::Mouse } else { crate::scene::Pointing::RightThumb },
                                keyboard_reach[0],
                                mouse_cursor.filter(|_| mouse_pad.is_some()).map_or(1.0, |c| c.2),
                            ),
                            (
                                left_aim.as_ref(),
                                crate::scene::Pointing::LeftThumb,
                                keyboard_reach[1],
                                1.0,
                            ),
                            // Last, and fading: a mouse nobody has touched for a while should
                            // stop covering what is behind it.
                            (
                                mouse_aim.as_ref().filter(|_| mouse_pad.is_none()),
                                crate::scene::Pointing::Mouse,
                                None,
                                mouse_cursor.map(|c| c.2).unwrap_or(0.0),
                            ),
                        ] {
                            let Some(a) = aim else { continue };
                            // The frame a picture is read from has no pointer in it.
                            if no_pointer {
                                continue;
                            }
                            let right_hand = aimed_by != crate::scene::Pointing::LeftThumb;
                            if aimed_by == crate::scene::Pointing::LeftThumb
                                && right_owns
                                && !pointers.is_dragging()
                            {
                                continue;
                            }
                            // Over a room that draws its own pointer, at the depth only it
                            // knows, draw nothing: a second reticle at the wrong depth is
                            // what that request is there to be rid of.
                            // Not while a menu of the room's own is open: the pointer is
                            // the menu's then, and the application is told nothing of it, so
                            // between the rows there was no pointer at all.
                            // On a menu past its window's edge it is drawn, and on the
                            // menu (`Aim::reach`).
                            if a.reach().is_none()
                                && on_keys.is_none()
                                && !shell.menu_is_open()
                                && delivery.radial.is_none()
                                && pointers.room_draws_cursor(&a.ray)
                            {
                                continue;
                            }
                            let cursor = match (right_hand, dragging_edge, a.zone) {
                                (true, Some(edge), _) => Cursor::for_edge(edge),
                                (_, _, Some(Zone::Resize(edge))) => Cursor::for_edge(edge),
                                _ => Cursor::Point,
                            };
                            scene.draw_pointer_ray(
                                gl,
                                &eye,
                                orientation,
                                // Where it is held while a button is down, not where the
                                // head has trembled to: what is seen is what is clicked.
                                &pointers.shown(&a.ray),
                                nearer(a.reach(), on_keys),
                                aimed_by,
                                cursor,
                                fade,
                            );
                        }
                        // What is dragged, at the pointer that is dragging it.
                        if let (Some(picture), Some((ray, distance))) = (dragged, pointers.last_aim) {
                            scene.draw_dragged(gl, &eye, &ray, distance, picture);
                        }

                        // The head-locked panel: the waiting prompt, the calibration flow, or
                        // the status readout. Drawn last so it is never behind the world.
                        if let Some((tex, aspect)) = snapshot {
                            let (pw, ph) =
                                fit_panel(aspect, stereo.h_fov_deg, stereo.v_fov_deg(), portrait);
                            let model = head_locked_panel_sized(orientation, pw, ph, portrait);
                            scene.quads().draw(
                                gl,
                                tex,
                                &(eye.view_projection() * model),
                                [1.0, 1.0, 1.0, 1.0],
                                (0.0, 1.0),
                            );
                        }
                    }
                    gl.BindFramebuffer(ffi::FRAMEBUFFER, 0);
                })?;
            }

            // Owed until a frame is actually drawn: a request made on a turn that drew nothing
            // would otherwise read back the previous frame's pixels, or be lost.
            // --- the recording ---
            // One that stopped by itself (the storage full) is stopped here too: the room says
            // so, and no longer says it is recording.
            if let Some(why) = recorder.as_ref().and_then(|r| r.failed()) {
                if let Some(r) = recorder.take() {
                    r.stop(&spatial_audio);
                }
                shell.set_recording(false);
                crate::remote::room_word(format!("The recording stopped: {why}. What was recorded until then is kept."));
            }
            // A start chosen in the settings waits for the card to have gone (`crate::shot`).
            if shots.recording(record_toggle, recorder.is_some(), scene.is_dismissing()) {
                match recorder.take() {
                    Some(r) => {
                        r.stop(&spatial_audio);
                        shell.set_recording(false);
                    }
                    // One recording at a time: the two would each take the sound's taps.
                    None if window_recorder.is_some() => {
                        crate::remote::room_word("A window is being recorded: stop that first (the red mark on its bar).".to_string())
                    }
                    None => match crate::record::Recorder::start((w as u32, h as u32), &spatial_audio) {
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
            let stop_window_recording = |window_recorder: &mut Option<(crate::record::Recorder, crate::window_menu::Canvas)>, window_tools: &mut crate::window_menu::Tools, renderer: &mut GlesRenderer| {
                if let Some((r, canvas)) = window_recorder.take() {
                    r.stop(&spatial_audio);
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
                        let sink = quad.id.and_then(|id| spatial_audio.sink_of(id));
                        let canvas = renderer
                            .with_context(|gl| unsafe {
                                let canvas = crate::window_menu::Canvas::new(gl, size);
                                gl.BindFramebuffer(ffi::FRAMEBUFFER, 0);
                                canvas
                            })
                            .map_err(|e| e.to_string())
                            .and_then(|canvas| canvas);
                        match canvas.and_then(|canvas| crate::record::Recorder::start_window(size, &spatial_audio, sink).map(|r| (r, canvas))) {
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
            // The window on the Deck's own screen, chosen in its menu or ended by its mark.
            if let Some(window) = window_tools.screen.take() {
                on_screen = crate::window_menu::screen_after(on_screen.take(), window);
                if on_screen.is_some() {
                    screen_sleep.cancel();
                }
            }
            if screen_toggle {
                on_screen = match on_screen.take() {
                    Some(_) => None,
                    // The window being used; with none in use, the one in front.
                    None => windows.iter().find(|w| w.focused).or(windows.first()).map(|w| w.window.clone()),
                };
                match on_screen {
                    // A panel put to sleep is lit for it: it was asked for to be seen.
                    Some(_) => screen_sleep.cancel(),
                    None if windows.is_empty() => crate::remote::room_word("There is no window to show on the screen.".to_string()),
                    None => {}
                }
            }
            // What the panel shows of it this frame. A window that has gone (closed, or hidden)
            // is no longer shown, and the panel is its own again.
            let shown = on_screen
                .as_ref()
                .and_then(|window| windows.iter().find(|w| &w.window == window))
                .map(crate::sidecar::Shown::of);
            if on_screen.is_some() && shown.is_none() {
                on_screen = None;
            }
            // A frame drawn this turn, offered to it. After the scene and before the sidecar,
            // which is the Deck's own screen and not in the glasses.
            if !flip_waiting {
                if let Some(r) = recorder.as_mut() {
                    r.frame(&mut renderer, target_fbo);
                }
            }

            // The window being recorded, drawn by itself and offered to its recorder; and a
            // picture owed of a window, taken once its menu has gone from over it.
            if !flip_waiting {
                if let Some((r, canvas)) = window_recorder.as_mut() {
                    if let Some(quad) = window_tools.recording.as_ref().and_then(|window| windows.iter().find(|w| &w.window == window)) {
                        // Top row first, as the room's own frame is held: the recorder copies
                        // it as it lies.
                        let _ = renderer.with_context(|gl| unsafe { canvas.draw(gl, &scene, quad, true) });
                        r.frame(&mut renderer, canvas.fbo);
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
            }

            // What the assistant asked to see of the view: this frame's left eye, as drawn.
            if !flip_waiting {
                // (Nothing it may not see in it, looked at again for this frame: `assist::view_allowed`.)
                crate::assist::frame_drawn(&mut renderer, target_fbo, (0, 0, stereo.per_eye.0 as i32, stereo.per_eye.1 as i32), || {
                    crate::assist::view_allowed(&runtime.state, Some(&shell), &windows, Some(&crate::assist::Sight { orientation, stereo }))
                });
            }

            if let Some(take) = shot {
                // Read back the frame we just drew rather than re-rendering it, so what lands
                // in the file is exactly what was on the glass -- including both eyes.
                match capture(&mut renderer, target_fbo, w as u32, h as u32) {
                    // Heard as the picture is taken; a rig's picture is silent.
                    Ok(()) if take.bare => crate::shot::shutter(recorder.is_some()),
                    Ok(()) => {}
                    Err(e) => log::warn!("could not save a screenshot: {e}"),
                }
            }

            // --- the sidecar ---
            if let (Some(side), Some(ui)) = (sidecar_surface.as_mut(), sidecar_ui.as_mut()) {
                monitors.tick();
                if slow_status.elapsed() >= Duration::from_secs(2) {
                    slow_status = std::time::Instant::now();
                    levels.screen = backlight.as_ref().and_then(|b| b.level());
                    // Not the volume or the audio devices, which the mixer's thread re-reads:
                    // the volume is picked up with the buttons' level, the lists just below.
                    // Asking the sound server for them here took 87 ms every two seconds --
                    // six frames at 72 Hz, a regular hitch in the world. See
                    // `crate::volume_keys` for the numbers.
                    //
                    // Not re-read from the glasses on this timer. Every MCU exchange waits up
                    // to 1.5 s for an ack, and doing that twice a second on the render thread
                    // would stall the frame loop far worse than a stale reading ever shows.
                    // The value is read once when the headset opens and tracked from there.
                }
                // Re-read every couple of seconds, which is how a headset or a Bluetooth
                // speaker plugged in mid-session turns up in the list without anything having
                // to watch for it. Taking them is also what keeps them being read.
                if let Some(lists) = mixer.take_devices() {
                    audio = lists;
                }

                // --- touch ---
                //
                // The cached values are updated from the finger rather than waited for on the
                // next two-second poll. Reading them back instead would leave the bar sitting
                // where it was for up to two seconds while the thumb is already elsewhere,
                // which feels like the control has stuck.
                if let Some(touch) = touchscreen.as_mut() {
                    // Read whether or not the panel is lit, because a touch is what wakes it.
                    // What comes out is nothing while it sleeps, and nothing for the finger
                    // that woke it.
                    let events = screen_sleep.touches(touch.poll(), std::time::Instant::now());
                    // And a window put there takes the panel from the fingers on it: `touched`.
                    if !events.is_empty() || shown.is_some() {
                        for action in ui.touched(&events, shown.is_some(), levels, &audio) {
                            let knob = match action {
                                crate::sidecar::Action::Moved(knob) => knob,
                                crate::sidecar::Action::ChooseDevice(direction, id) => {
                                    // On the mixer's thread, which reads the volume again
                                    // straight after: the level shown belongs to whichever
                                    // sink is default, so it has to follow the choice. Both
                                    // calls used to be made here, 27 ms each.
                                    mixer.choose_device(id);
                                    // Move the tick's mark straight away rather than waiting
                                    // for the worker to confirm it. A list that does not
                                    // respond until later reads as a tap that missed, and the
                                    // buddy taps again.
                                    for device in match direction {
                                        crate::system::Direction::Output => &mut audio.outputs,
                                        crate::system::Direction::Input => &mut audio.inputs,
                                    } {
                                        device.is_default = device.id == id;
                                    }
                                    continue;
                                }
                                // Never produced by a touch: the hold is decided on the clock,
                                // by `settle`, above. Listed so that adding a way for a touch
                                // to end the session has to be a deliberate edit here.
                                crate::sidecar::Action::LeaveSession => continue,
                                crate::sidecar::Action::PressKey(key) => {
                                    // The same keyboard the 3D one uses, so a shift latched on
                                    // the panel is latched in the world too -- two copies of
                                    // that state would let it be on in one place and off in
                                    // the other.
                                    if keyboard.click {
                                        clicks.play();
                                    }
                                    if key.role == spatiand_shell::keyboard::Role::Dictate {
                                        dictation.press(&runtime.state, shell.wants_text());
                                    } else {
                                        typed_event = typed_event.or(panel_key(&mut runtime.state, &mut shell, &mut keyboard, &mut menu_keys, &mut prefs, key, time_ms));
                                    }
                                    keyboard.after_press(key);
                                    // Shown as pressed for a moment. See `PRESS_SHOWN`.
                                    keyboard_struck.retain(|(k, _)| k.code != key.code);
                                    keyboard_struck.push((key, std::time::Instant::now()));
                                    continue;
                                }
                                crate::sidecar::Action::ToggleKeyClick => {
                                    toggle_click(&mut keyboard, &mut prefs, &clicks);
                                    continue;
                                }
                            };
                            let Some(value) = ui.knob_value(knob, levels) else {
                                continue;
                            };
                            match knob {
                                crate::sidecar::Knob::Volume => {
                                    levels.volume = Some(value);
                                    // Through the worker, like the buttons: a slider drag
                                    // sends a value per touch sample, and each one used to
                                    // stop the renderer for a call to the audio server.
                                    mixer.send(crate::volume_keys::Change::Set(value));
                                }
                                crate::sidecar::Knob::Screen => {
                                    levels.screen = Some(value);
                                    if let Some(b) = backlight.as_ref() {
                                        if let Err(e) = b.set(value) {
                                            log::warn!("could not set screen brightness: {e}");
                                        }
                                    }
                                }
                                crate::sidecar::Knob::Glasses => {
                                    // Show the finger's position straight away and correct it
                                    // to whatever step the hardware settles on. The glasses
                                    // have eight of them, so a drag that does not snap back
                                    // would let the handle sit between two settings that do
                                    // not exist.
                                    //
                                    // Asked for, not waited for: the glasses' MCU thread sends
                                    // it. Waiting here for each ack -- up to 1.5 s -- stopped
                                    // the world once per touch sample of the drag. A refusal
                                    // comes back as `BrightnessFailed`, with the IMU samples.
                                    levels.glasses = Some(value);
                                    if let Some(h) = hmd.as_mut() {
                                        match h.request_brightness(value) {
                                            Ok(reached) => levels.glasses = Some(reached),
                                            Err(e) => {
                                                log::warn!("could not set glasses brightness: {e}");
                                                levels.glasses = None;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                // Bring the panel into line with what the buddy asked for.
                //
                // Going dark waits for the frame in flight to land, because clearing the
                // surface drops its pending flip and the vblank for it would then be
                // acknowledged against nothing. Waking is just drawing again: the first
                // frame queued after a clear is a full modeset, which relights the panel.
                if screen_sleep.want_off() && !side.dark && !side.pending {
                    match side.compositor.clear() {
                        Ok(()) => {
                            side.dark = true;
                            // The sidecar is told its fingers have lifted, or a thumb on the
                            // exit button would finish its two-second hold in the dark.
                            ui.touch(&screen_sleep.lifts(), levels, &audio);
                            log::info!("sidecar asleep");
                        }
                        Err(e) => {
                            // Nothing to wait for and nothing to retry at frame rate: the
                            // buddy gets a lit screen, which is the safe way to be wrong.
                            log::warn!("could not blank the sidecar: {e}");
                            screen_sleep.cancel();
                        }
                    }
                } else if !screen_sleep.want_off() && side.dark {
                    side.dark = false;
                    log::info!("sidecar awake");
                }
                // Drawn only on a turn that can present it, for the same reason as the
                // glasses' scene: a panel drawn while its last frame is still flipping is
                // thrown away, and this loop turns several times a frame. Not at all while
                // it is dark: queueing a frame is what would light it.
                if !side.pending && !side.dark {
                    let prepared = ui.prepare(
                        &mut renderer,
                        &mut text,
                        &monitors,
                        &status_text,
                        levels,
                        &audio,
                        &keyboard,
                    );
                    let (sw, sh) = (side.size.0 as i32, side.size.1 as i32);
                    let fbo = side.fbo.id();
                    let quads = scene.quads();
                    let rounded = scene.rounded();
                    // Borrowed for the draw closure, which cannot also take `keyboard` mutably.
                    let keyboard_for_panel = &keyboard;
                    renderer.with_context(|gl| unsafe {
                        gl.BindFramebuffer(ffi::FRAMEBUFFER, fbo);
                        gl.Disable(ffi::SCISSOR_TEST);
                        gl.Viewport(0, 0, sw, sh);
                        gl.ClearColor(0.02, 0.03, 0.05, 1.0);
                        gl.Clear(ffi::COLOR_BUFFER_BIT);
                        match shown {
                            Some(shown) => ui.draw_shown(gl, quads, shown),
                            None => ui.draw(
                                gl,
                                quads,
                                rounded,
                                &monitors,
                                levels,
                                &audio,
                                keyboard_for_panel,
                                &prepared,
                            ),
                        }
                        gl.BindFramebuffer(ffi::FRAMEBUFFER, 0);
                    })?;

                    let element = TextureRenderElement::from_static_texture(
                        Id::new(),
                        renderer.context_id(),
                        (0.0, 0.0),
                        side.scene.clone(),
                        1,
                        Transform::Normal,
                        Some(1.0),
                        None,
                        None,
                        None,
                        Kind::Unspecified,
                    );
                    // The reason is kept rather than reduced to a boolean. A black second
                    // screen with `is_ok()` in front of it says only that something went
                    // wrong, and the two causes -- a mode that cannot be set and a CRTC
                    // somebody else is holding -- want opposite fixes.
                    let presented = match side.compositor.render_frame(
                        &mut renderer,
                        &[element],
                        Color32F::from([0.0, 0.0, 0.0, 1.0]),
                        FrameFlags::DEFAULT,
                    ) {
                        Ok(_) => side.compositor.queue_frame(()).map_err(|e| e.to_string()),
                        Err(e) => Err(e.to_string()),
                    };
                    match presented {
                        Ok(()) => {
                            side.pending = true;
                            side.failures = 0;
                        }
                        Err(reason) => {
                            // Said once per run of failures, not once per frame: the whole
                            // reason this counter exists is that the noisy version produced a
                            // 5.8 GB log for a screen that was simply black.
                            if side.failures == 0 {
                                log::warn!("the sidecar could not present: {reason}");
                            }
                            side.failures += 1;
                        }
                    }
                }
            }

            // A sidecar that cannot present is not worth retrying at frame rate.
            //
            // When it shared a CRTC with the main output, every commit failed and every
            // failure logged the entire atomic state -- 344,113 of them, and a 5.8 GB session
            // log, for a screen that was simply black. The commit failing is a bug to fix
            // wherever it comes from, but the compositor's job in the meantime is to give up
            // on the second screen and carry on driving the first.
            if sidecar_surface
                .as_ref()
                .is_some_and(|s| s.failures >= SIDECAR_FAILURE_LIMIT)
            {
                // Rebuilt rather than abandoned, if it has been a while since the last time.
                //
                // Giving up for the rest of the session was the wrong response, and the
                // evidence is direct: a panel that had given up came straight back when the
                // glasses were unplugged and replugged, which does nothing except force this
                // same rebuild. Whatever the sidecar loses when the panel changes hands
                // between being the main output and being the sidecar, building it again
                // recovers it.
                //
                // Bounded by time, not by nothing. Retrying at frame rate is what once
                // produced a 5.8 GB log for a black screen, and a rebuild that immediately
                // fails again would do the same thing more slowly.
                let long_enough = sidecar_rebuilt
                    .map(|at: std::time::Instant| at.elapsed() >= SIDECAR_REBUILD_INTERVAL)
                    .unwrap_or(true);
                sidecar_surface = None;
                sidecar_ui = None;
                if long_enough {
                    log::warn!(
                        "the sidecar failed to present {SIDECAR_FAILURE_LIMIT} times in a row; \
                         rebuilding the displays. The glasses are unaffected."
                    );
                    sidecar_rebuilt = Some(std::time::Instant::now());
                    break;
                }
                log::error!(
                    "the sidecar failed to present {SIDECAR_FAILURE_LIMIT} times in a row \
                     again, less than {}s after rebuilding for the same reason; leaving it \
                     off. The glasses are unaffected.",
                    SIDECAR_REBUILD_INTERVAL.as_secs()
                );
            }

            // --- present ---
            // Acknowledge a completed flip before drawing the next frame.
            if vblank.borrow_mut().remove(&crtc) {
                if let Err(e) = compositor.frame_submitted() {
                    log::error!("frame_submitted failed: {e}");
                }
                pending_flip = false;
                // The frame that was in flight is now on the glass, so answer everyone who
                // asked when it got there.
                //
                // The time is taken here rather than read out of the DRM event, because
                // smithay's `DrmEvent::VBlank` carries only the CRTC. That makes this the
                // moment the event was *serviced* rather than the moment the scanout began,
                // which is an event-loop hop late -- under a millisecond, and honest about
                // being an approximation. The sequence number is our own count of frames
                // shown (see `presented_seq`), not the display's of its refreshes.
                if !in_flight.is_empty() {
                    let now = crate::pose::now_ns().max(0) as u64;
                    let refresh = std::time::Duration::from_nanos(frame_ns.max(1) as u64);
                    let screen = runtime.state.screen.clone();
                    for feedback in in_flight.drain(..) {
                        feedback.presented(
                            &screen,
                            std::time::Duration::from_nanos(now),
                            smithay::wayland::presentation::Refresh::fixed(refresh),
                            presented_seq,
                            smithay::reexports::wayland_protocols::wp::presentation_time::server
                                ::wp_presentation_feedback::Kind::Vsync,
                        );
                    }
                }
                presented_seq += 1;
            }
            // The sidecar flips on its own schedule -- a different CRTC at a different refresh
            // -- so its completion is acknowledged independently of the glasses'.
            if let Some(side) = sidecar_surface.as_mut() {
                if vblank.borrow_mut().remove(&side.crtc) {
                    if let Err(e) = side.compositor.frame_submitted() {
                        log::error!("sidecar frame_submitted failed: {e}");
                    }
                    side.pending = false;
                }
            }
            if pending_flip {
                skipped += 1;
                // The display has not finished with the last frame. Keep servicing clients and
                // the event loop rather than piling up frames it cannot show.
                display.dispatch_clients(&mut runtime.state)?;
                display.flush_clients()?;
                event_loop.dispatch(Some(Duration::from_millis(4)), runtime)?;
                continue;
            }

            let element = TextureRenderElement::from_static_texture(
                Id::new(),
                renderer.context_id(),
                (0.0, 0.0),
                frame_target.clone(),
                1,
                Transform::Normal,
                Some(1.0),
                None,
                None,
                None,
                Kind::Unspecified,
            );
            compositor.render_frame(
                &mut renderer,
                &[element],
                Color32F::from([0.0, 0.0, 0.0, 1.0]),
                FrameFlags::DEFAULT,
            )?;
            compositor.queue_frame(())?;
            pending_flip = true;
            // Taken after the frame is queued and before the next one is built, so these are
            // exactly the callbacks belonging to the frame that was just handed to the
            // display. Anything a client commits from here on belongs to the next one.
            //
            // Anything still in the list has been superseded rather than shown -- which
            // happens when a flip is skipped -- and is discarded rather than reported, because
            // "presented" is a claim about pixels the buddy saw.
            for stale in in_flight.drain(..) {
                stale.discarded();
            }
            in_flight = runtime.state.take_presentation_feedback();
            frames += 1;
            if last_report.elapsed() >= Duration::from_secs(2) {
                let secs = last_report.elapsed().as_secs_f32();
                // The game's own cadence beside ours: a steady 60 here says nothing about
                // whether the window in front is stuttering. See `crate::cadence`.
                let window = runtime
                    .state
                    .cadence
                    .take()
                    .map(|w| format!("; {w}"))
                    .unwrap_or_default();
                log::info!(
                    "presented {frames} frames in {secs:.1}s ({:.0} fps), {skipped} waits for flip, \
                     {draws} scene draws{window}",
                    frames as f32 / secs
                );
                frames = 0;
                skipped = 0;
                draws = 0;
                last_report = std::time::Instant::now();
            }

            // Frame callbacks go out against the output the client believes it is on, which
            // is the only one it has ever been told about. Menus get them too -- see
            // `Spatiand::send_frames`.
            let screen = runtime.state.screen.clone();
            runtime.state.send_frames(&screen, crate::pose::frame_time());
            runtime.state.space.refresh();
            display.dispatch_clients(&mut runtime.state)?;
            display.flush_clients()?;
            event_loop.dispatch(Some(Duration::from_millis(4)), runtime)?;
        }

        if !runtime.state.running {
            break;
        }
        // Fell out of the frame loop without quitting: the display situation changed, so
        // go round and rebuild against whatever is there now. Nothing to withdraw from
        // clients -- what they were told about is `state.screen`, which does not change when
        // the hardware does.
    }

    if let Some(x) = hmd.as_mut() {
        let _ = x.set_display_mode(DisplayMode::Mono);
    }
    Ok(())
}

/// Choose which connector to drive, and at its native mode.
///
/// **Resolution is never a user setting.** Every display runs at whatever it natively is, the
/// way a phone or tablet does — a spatial desktop has no use for the desktop convention of
/// picking a resolution, because apparent size is controlled by moving and scaling objects in
/// the world instead. That removes mode-selection UI, mode-change races with clients, and the
/// question of what "native" means for a headset entirely.
///
/// For the glasses, native *is* the double-width mode once side-by-side has been enabled: the
/// panel genuinely takes a 3840x1080 signal and gives each eye half of it. So the only choice
/// made here is which connector, not which mode.
///
/// Prefers the glasses and falls back to whatever is connected, so running with no glasses
/// still puts something on a screen rather than failing.
/// Whether any connector that is not the machine's own built-in panel is live.
///
/// Asked once a second while the picture is missing, because the thing the buddy goes off to
/// fix is the cable, and a DisplayPort lane can come up without the USB side ever dropping.
/// Watching only USB would leave "check your cable" on screen after they had.
fn external_connector_present(drm: &DrmDevice) -> bool {
    let Ok(resources) = drm.resource_handles() else {
        return false;
    };
    resources
        .connectors()
        .iter()
        .filter_map(|c| drm.get_connector(*c, false).ok())
        .any(|c| {
            c.state() == connector::State::Connected
                && !c.modes().is_empty()
                && !matches!(
                    c.interface(),
                    connector::Interface::EmbeddedDisplayPort | connector::Interface::LVDS
                )
        })
}

/// The display a connector's EDID names, as `devices.toml` names a headset's: its manufacturer
/// ID and product code (EDID bytes 8-9, big-endian, and 10-11, little-endian -- what macOS calls
/// a display's vendor and model number).
fn edid_identity(edid: &[u8]) -> Option<(u16, u16)> {
    (edid.len() >= 12 && edid[..8] == [0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00])
        .then(|| (u16::from_be_bytes([edid[8], edid[9]]), u16::from_le_bytes([edid[10], edid[11]])))
}

/// The display a connector's EDID names, read from its EDID property.
fn connector_identity(drm: &DrmDevice, connector: connector::Handle) -> Option<(u16, u16)> {
    let props = drm.get_properties(connector).ok()?;
    let (ids, values) = props.as_props_and_values();
    let at = ids.iter().position(|id| drm.get_property(*id).is_ok_and(|p| p.name().to_bytes() == b"EDID"))?;
    let blob = drm.get_property_blob(*values.get(at)?).ok()?;
    edid_identity(&blob)
}

/// Whether a connected display may be put to use: not a headset's own when that headset is not
/// on USB. Glasses take their power from the same cable as their USB side; with that gone their
/// display is gone too, whatever its connector still says. And it says "connected" -- with the
/// modes it last had -- for a moment after the cable is out: the owner's Deck, 2026-12-04, each
/// unplug rebuilt the room onto the glasses' dead connector (the kernel failing to light it:
/// "enabling link 1 failed"), so the waiting screen that says what to do went nowhere and the
/// panel showed the sidecar's dashboard instead.
fn display_usable(internal: bool, identity: Option<(u16, u16)>, glasses_on_usb: bool) -> bool {
    internal || glasses_on_usb || !identity.is_some_and(|(vendor, product)| spatiand_hmd::device::by_display(vendor, product).is_some())
}

fn pick_output(
    drm: &DrmDevice,
    glasses_on_usb: bool,
) -> Option<(
    connector::Info,
    crtc::Handle,
    smithay::reexports::drm::control::Mode,
)> {
    let resources = drm.resource_handles().ok()?;
    let mut connected: Vec<connector::Info> = resources
        .connectors()
        .iter()
        .filter_map(|c| drm.get_connector(*c, true).ok())
        .filter(|c| c.state() == connector::State::Connected && !c.modes().is_empty())
        .collect();

    for c in &connected {
        log::info!(
            "connector {}-{}: {} modes, largest {:?}",
            c.interface().as_str(),
            c.interface_id(),
            c.modes().len(),
            c.modes().iter().map(|m| m.size()).max()
        );
    }
    connected.retain(|c| {
        let internal = matches!(
            c.interface(),
            connector::Interface::EmbeddedDisplayPort | connector::Interface::LVDS
        );
        let usable = display_usable(internal, connector_identity(drm, c.handle()), glasses_on_usb);
        if !usable {
            log::info!(
                "connector {}-{} is the glasses' display, and they are not on USB: left alone, \
                 as a connector still saying so after the cable is out",
                c.interface().as_str(),
                c.interface_id()
            );
        }
        usable
    });

    // Always prefer an external connector, whether or not the headset's HID side opened.
    // Tying this to `want_stereo` was wrong: failing to open the glasses over USB says
    // nothing about which panel the buddy is looking at, and the result was Spatiand
    // rendering a stereo pair onto the Deck's portrait screen while the glasses stayed dark.
    connected.sort_by_key(|c| {
        u8::from(matches!(
            c.interface(),
            connector::Interface::EmbeddedDisplayPort | connector::Interface::LVDS
        ))
    });

    for info in &connected {
        // Native mode, full stop: the connector's PREFERRED flag is the display telling us
        // its own resolution, and that is the only answer we accept. Resolution is never a
        // user setting - see the note above.
        let native = info
            .modes()
            .iter()
            .find(|m| m.mode_type().contains(ModeTypeFlags::PREFERRED))
            .or_else(|| info.modes().first())
            .copied();
        if let (Some(mode), Some(crtc)) = (native, first_free_crtc(drm, info, &[])) {
            return Some((info.clone(), crtc, mode));
        }
    }
    None
}

/// Wait for a double-width mode to appear after asking the glasses to go side-by-side.
///
/// The DisplayPort link has to retrain and the kernel re-read the EDID, which is not instant.
/// A forced re-probe each time is what makes the new mode visible.
fn wait_for_stereo_mode(
    drm: &DrmDevice,
    handle: connector::Handle,
    mono_width: u16,
) -> Option<smithay::reexports::drm::control::Mode> {
    let deadline = std::time::Instant::now() + STEREO_MODE_TIMEOUT;
    while std::time::Instant::now() < deadline {
        if let Ok(fresh) = drm.get_connector(handle, true) {
            // A double-width mode is how the glasses advertise that side-by-side is live -
            // the same signal XREAL's own software uses (docs/xreal-air.md §9).
            //
            // Matched by *shape* rather than against a hardcoded 3840x1080. That number is one
            // model's answer: the Air is 1920x1080 per eye, but the One Pro is 1920x1200, and
            // whatever comes next will be something else again. What is always true is that
            // the side-by-side mode is twice as wide as the mono one at the same height.
            let best = fresh
                .modes()
                .iter()
                .filter(|m| {
                    let (w, _) = m.size();
                    w >= mono_width.saturating_mul(2)
                })
                .max_by_key(|m| (m.size().0 as u32) * (m.size().1 as u32));
            if let Some(m) = best {
                return Some(*m);
            }
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    None
}

/// A CRTC this connector can be driven by, that nothing else is already using.
///
/// The `taken` set is the whole point, and it was missing. This used to return the first CRTC
/// the *encoder* could theoretically use, which on the Deck is `crtc-0` for both the panel and
/// the DisplayPort output — so the main output took crtc-0 and the sidecar then took crtc-0 as
/// well. Two `DrmCompositor`s on one scanout engine is not a thing, and the second one's every
/// atomic commit came back `EINVAL`: "New screen configuration invalid", once per frame, for
/// ever, with the Deck's screen simply staying black. Nothing failed loudly enough to say why,
/// because from the main output's point of view everything was fine — it kept presenting at
/// 72 fps throughout.
fn first_free_crtc(
    drm: &DrmDevice,
    connector: &connector::Info,
    taken: &[crtc::Handle],
) -> Option<crtc::Handle> {
    let resources = drm.resource_handles().ok()?;
    connector
        .encoders()
        .iter()
        .filter_map(|e| drm.get_encoder(*e).ok())
        .find_map(|encoder| {
            resources
                .filter_crtcs(encoder.possible_crtcs())
                .into_iter()
                .find(|c| !taken.contains(c))
        })
}

/// Open the first direct-touch panel the kernel is advertising, if there is one.
///
/// Failure is not fatal and barely worth a warning at error level: a Deck has a touchscreen,
/// a desktop with glasses attached does not, and the sidecar is perfectly readable either way.
fn open_touchscreen(
    session: &mut LibSeatSession,
) -> Option<(spatiand_input::Touchscreen, std::path::PathBuf)> {
    let node = spatiand_input::touch::find_touchscreens()
        .into_iter()
        .next()?;
    log::info!("touchscreen: {} at {}", node.name, node.path.display());
    let fd = match session.open(
        &node.path,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK,
    ) {
        Ok(fd) => fd,
        Err(e) => {
            log::warn!("could not open {}: {e}", node.path.display());
            return None;
        }
    };
    match spatiand_input::Touchscreen::from_fd(fd) {
        Ok(t) => Some((t, node.path.clone())),
        Err(e) => {
            log::warn!("touchscreen {} is unusable: {e}", node.path.display());
            None
        }
    }
}

/// A second screen, showing the sidecar.
struct SidecarSurface {
    compositor: DrmCompositor<
        GbmAllocator<DrmDeviceFd>,
        GbmFramebufferExporter<DrmDeviceFd>,
        (),
        DrmDeviceFd,
    >,
    crtc: crtc::Handle,
    scene: GlesTexture,
    fbo: crate::gl::Framebuffer,
    size: (u32, u32),
    name: String,
    pending: bool,
    /// Blanked by the power button: no frames are queued, so nothing relights it.
    /// See `crate::screen_sleep`.
    dark: bool,
    /// Consecutive failed presents. See [`SIDECAR_FAILURE_LIMIT`].
    failures: u32,
    /// Held so the wayland global lives as long as the surface.
    _output: Output,
}

/// Say on the panel what the session is doing, while the glasses are still dark.
///
/// Best effort throughout: a startup that cannot draw its own progress screen must still
/// start. Every failure here is swallowed rather than reported, because the alternative is a
/// session that refuses to begin over a message about beginning.
///
/// Presents synchronously and waits briefly for the flip, which a frame loop would never do —
/// but there is no frame loop yet, and a progress screen that is queued and never scanned out
/// is exactly as useful as no progress screen.
#[allow(clippy::too_many_arguments)]
fn show_startup_stage(
    renderer: &mut GlesRenderer,
    text: &mut TextRenderer,
    scene: &mut Scene,
    side: &mut SidecarSurface,
    ui: &crate::sidecar::Sidecar,
    vblank: &Rc<RefCell<HashSet<crtc::Handle>>>,
    event_loop: &mut EventLoop<'static, Runtime>,
    runtime: &mut Runtime,
    stage: crate::startup::Stage,
) {
    // Acknowledge whatever is still in the air, or this present is simply dropped.
    if side.pending {
        let deadline = std::time::Instant::now() + Duration::from_millis(80);
        while std::time::Instant::now() < deadline {
            if vblank.borrow_mut().remove(&side.crtc) {
                let _ = side.compositor.frame_submitted();
                side.pending = false;
                break;
            }
            let _ = event_loop.dispatch(Some(Duration::from_millis(4)), runtime);
        }
        if side.pending {
            return;
        }
    }

    // Rasterised through the same cache the window titles use, so three short strings cost
    // three textures for the life of the session.
    let label = scene
        .title_texture(renderer, text, stage.label(), 80.0)
        .map(|t| (t.id, t.aspect));

    let (sw, sh) = (side.size.0 as i32, side.size.1 as i32);
    let fbo = side.fbo.id();
    let step = stage.step();
    let total = crate::startup::STAGES.len();
    let quads = scene.quads();
    let rounded = scene.rounded();
    let drawn = renderer.with_context(|gl| unsafe {
        gl.BindFramebuffer(ffi::FRAMEBUFFER, fbo);
        gl.Disable(ffi::SCISSOR_TEST);
        gl.Viewport(0, 0, sw, sh);
        gl.ClearColor(0.02, 0.03, 0.05, 1.0);
        gl.Clear(ffi::COLOR_BUFFER_BIT);
        ui.draw_startup(gl, quads, rounded, label, step, total);
        gl.BindFramebuffer(ffi::FRAMEBUFFER, 0);
    });
    if drawn.is_err() {
        return;
    }

    let element = TextureRenderElement::from_static_texture(
        Id::new(),
        renderer.context_id(),
        (0.0, 0.0),
        side.scene.clone(),
        1,
        Transform::Normal,
        Some(1.0),
        None,
        None,
        None,
        Kind::Unspecified,
    );
    if side
        .compositor
        .render_frame(
            renderer,
            &[element],
            Color32F::from([0.0, 0.0, 0.0, 1.0]),
            FrameFlags::DEFAULT,
        )
        .is_ok()
        && side.compositor.queue_frame(()).is_ok()
    {
        side.pending = true;
        log::info!("startup {}/{}: {}", step, total, stage.label());
    }
}

/// Bring up the sidecar on a connector the main output is not using.
///
/// Returns `Ok(None)` rather than an error when there is simply no second screen: a Deck with
/// the glasses on its only external port and the panel already in use is a normal state, not a
/// failure.
fn build_sidecar(
    drm: &mut DrmDevice,
    gbm: &GbmDevice<DrmDeviceFd>,
    renderer: &mut GlesRenderer,
    used: connector::Handle,
    used_crtc: crtc::Handle,
) -> Result<Option<SidecarSurface>, Box<dyn std::error::Error>> {
    let resources = drm.resource_handles()?;
    let candidates: Vec<connector::Info> = resources
        .connectors()
        .iter()
        .filter_map(|c| drm.get_connector(*c, true).ok())
        .filter(|c| {
            c.handle() != used && c.state() == connector::State::Connected && !c.modes().is_empty()
        })
        .collect();

    for info in candidates {
        let Some(mode) = info
            .modes()
            .iter()
            .find(|m| m.mode_type().contains(ModeTypeFlags::PREFERRED))
            .or_else(|| info.modes().first())
            .copied()
        else {
            continue;
        };
        let Some(crtc) = first_free_crtc(drm, &info, &[used_crtc]) else {
            log::warn!(
                "no free CRTC for a sidecar on {}-{}; the main output has the only one it can \
                 use",
                info.interface().as_str(),
                info.interface_id()
            );
            continue;
        };
        let (w, h) = mode.size();

        let surface = drm.create_surface(crtc, mode, &[info.handle()])?;
        let allocator = GbmAllocator::new(
            gbm.clone(),
            GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT,
        );
        let formats = renderer.egl_context().dmabuf_render_formats().clone();

        let name = format!("{}-{}", info.interface().as_str(), info.interface_id());
        let output = Output::new(
            name.clone(),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: "Spatiand".into(),
                model: "Sidecar".into(),
            },
        );
        let output_mode = OutputMode {
            size: (w as i32, h as i32).into(),
            refresh: (mode.vrefresh() * 1000) as i32,
        };
        output.change_current_state(
            Some(output_mode),
            Some(Transform::Normal),
            None,
            Some((0, 0).into()),
        );
        output.set_preferred(output_mode);

        let compositor = DrmCompositor::new(
            smithay::output::OutputModeSource::Auto(output.clone()),
            surface,
            None,
            allocator,
            GbmFramebufferExporter::new(gbm.clone(), None),
            [Fourcc::Argb8888, Fourcc::Xrgb8888],
            formats,
            drm.cursor_size(),
            Some(gbm.clone()),
        )?;

        let scene: GlesTexture =
            renderer.create_buffer(Fourcc::Abgr8888, (w as i32, h as i32).into())?;
        let fbo = renderer
            .with_context(|gl| unsafe { crate::gl::Framebuffer::over(gl, scene.tex_id()) })?
            .map_err(|e| format!("the sidecar's {e}"))?;

        return Ok(Some(SidecarSurface {
            compositor,
            crtc,
            scene,
            fbo,
            size: (w as u32, h as u32),
            name,
            pending: false,
            dark: false,
            failures: 0,
            _output: output,
        }));
    }
    Ok(None)
}

/// The least time between two output rebuilds.
///
/// A rebuild is expensive — forcing the display mode, waiting for the DP link, and up to ten
/// seconds for a stereo mode to be advertised — so a headset that drops every thirty seconds
/// can otherwise keep the compositor permanently mid-rebuild, flickering both screens and
/// never settling long enough to draw. Waiting is strictly better than thrashing: the hardware
/// either comes back, in which case nothing needed doing, or it does not, in which case the
/// rebuild happens a few seconds later than it would have.
const REBUILD_COOLDOWN: Duration = Duration::from_secs(8);

/// How long a button must be held to end a session whose glasses have dropped out.
///
/// Long enough that it cannot be done by accident while fumbling for a machine that has just
/// gone dark, short enough that someone who means it does not think it is broken.
const HOLD_TO_LEAVE: Duration = Duration::from_secs(2);

/// Is a button that leaves the waiting screen down: A, B, X or Y.
///
/// The owner, 2026-12-04, asked whether the back grips and the triggers should stop counting
/// after a hold while he replugged the glasses ended his session: "just a b x y". Those, the
/// bumpers, the pads and the sticks are pressed by holding the machine -- a thumb resting on a
/// pad is how it is held, the grips are under the fingers that hold it, the bumpers beside the
/// USB-C port a cable goes into -- so none of them is a request to leave.
fn leave_button_held(state: &spatiand_input::ControllerState) -> bool {
    use spatiand_input::Control;
    [Control::A, Control::B, Control::X, Control::Y].into_iter().any(|c| state.buttons.is_down(c))
}

/// What a frame of [`LeaveHold`] came to.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Leave {
    /// Held long enough: back to the desktop.
    Now,
    /// Held long enough, but the glasses came (`came`) or went on USB meanwhile: not left, and
    /// leaving takes a new hold, from a release.
    GlassesChanged { came: bool },
}

/// Leaving the waiting screen by holding A, B, X or Y ([`HOLD_TO_LEAVE`], [`leave_button_held`];
/// the Deck's own, whose session is the machine's).
///
/// Armed only once those have been seen up -- at the session's start and at the start of
/// every wait: a button down then is the one that launched Spatiand, or one in use in the game
/// the glasses dropped out of. And a hold during which the glasses came or went on USB is not
/// one to leave on: the hand on the button was the one at the cable. The owner's Deck,
/// 2026-12-04: replugging the glasses, holding the machine, and the session ended a second after
/// they were back -- the rebuild onto them waits out [`REBUILD_COOLDOWN`] -- which read as a
/// crash.
#[derive(Debug, Default)]
struct LeaveHold {
    /// A, B, X and Y seen up since the session or this wait began.
    armed: bool,
    /// When the button now held went down, and whether the glasses were on USB then.
    since: Option<(std::time::Instant, bool)>,
}

impl LeaveHold {
    /// A wait begins: whatever is held now was in use when the glasses went.
    fn wait_begins(&mut self) {
        self.armed = false;
        self.since = None;
    }

    /// One frame: `held`, whether A, B, X or Y is down; `waiting`, whether this frame waits;
    /// `present`, whether the glasses are on USB -- asked as a hold begins and as it is long
    /// enough, not every frame (it walks sysfs).
    fn frame(&mut self, held: bool, waiting: bool, now: std::time::Instant, present: impl Fn() -> bool) -> Option<Leave> {
        if !held {
            self.armed = true;
        }
        if !waiting || !self.armed || !held {
            self.since = None;
            return None;
        }
        let (since, was_present) = *self.since.get_or_insert_with(|| (now, present()));
        if now.duration_since(since) < HOLD_TO_LEAVE {
            return None;
        }
        let is_present = present();
        if is_present != was_present {
            self.armed = false;
            self.since = None;
            return Some(Leave::GlassesChanged { came: is_present });
        }
        Some(Leave::Now)
    }
}

/// The pads this frame, with a press of theirs `held` when they were last read.
///
/// On a PC with no controls of the machine's own there are pads only while a PlayStation pad's
/// touchpad has the pointer, or a mouse's cursor shows. The pointer gone as its press came up --
/// a quick click, whose release is told a frame after its press -- or the pad gone altogether,
/// there were none any more, and nothing was let go of: the window went on dragging, the button
/// down until the next touch. So pads that hold nothing, for the frame that lets go. And for as
/// long as a pad's trigger that clicks the pointer is pulled, which without them would be a press
/// wherever a pointer next came up.
fn still_held(pads: Option<spatiand_input::ControllerState>, held: bool) -> Option<spatiand_input::ControllerState> {
    pads.or_else(|| held.then(Default::default))
}

/// How far a point on a quad is from the quad's middle, in the quad's own units.
///
/// The measurement a keyboard resize is driven by: the ratio of this now to this when the frame
/// was grabbed is how much bigger the keyboard should be.
fn span(u: f64, v: f64) -> f64 {
    let (du, dv) = (u - 0.5, v - 0.5);
    (du * du + dv * dv).sqrt()
}

/// Whichever of two surfaces a ray reached first.
///
/// The pointer is drawn at its hit's distance, and that distance is the *only* thing setting how
/// far away the two eyes agree it is. Every surface the ray can land on therefore has to be in
/// this comparison, or the reticle is drawn at the depth of something else entirely — visibly
/// on the right spot in each eye, and floating behind the thing it is pointing at in stereo.
fn nearer(
    a: Option<spatiand_render::ray::Hit>,
    b: Option<spatiand_render::ray::Hit>,
) -> Option<spatiand_render::ray::Hit> {
    match (a, b) {
        (Some(a), Some(b)) => Some(if b.distance < a.distance { b } else { a }),
        (a, b) => a.or(b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::DVec3;
    use spatiand_render::ray::Hit;

    fn hit(distance: f64) -> Hit {
        Hit {
            distance,
            u: 0.5,
            v: 0.5,
            point: DVec3::ZERO,
        }
    }

    /// The panel's keyboard is there with the settings open in the room, which take a keyboard's
    /// keys: what was typed on it went to the window behind them.
    #[test]
    fn a_key_of_the_panel_is_the_open_menus_and_not_the_window_behind_it() {
        use crate::state::away_tests::{room, shown_window, turn, Client};
        use spatiand_shell::{keyboard as kb, Mode};
        use wayland_client::protocol::wl_seat;
        let mut room = room();
        let mut client = Client::new(&mut room);
        let _keys = client.bind::<wl_seat::WlSeat>("wl_seat", 5).get_keyboard(&client.queue.handle(), ());
        let (_surface, _xdg, _toplevel, window) = shown_window(&mut room, &mut client, 6);
        room.state.focus_window(&window);
        turn(&mut room, &mut client);
        client.seen.keys.clear();
        let mut shell = Shell::new(vec![], spatiand_shell::DesktopPanels::ALL, true);
        let (mut keyboard, mut menu_keys, mut prefs) = (spatiand_shell::Keyboard { open: true, ..Default::default() }, Default::default(), Default::default());
        let mut press = |room: &mut crate::state::away_tests::Room, shell: &mut Shell, code: u32| {
            let key = kb::ROWS.iter().flat_map(|row| row.iter()).find(|key| key.code == code).expect("the key");
            let event = panel_key(&mut room.state, shell, &mut keyboard, &mut menu_keys, &mut prefs, key, 1);
            keyboard.after_press(key);
            event
        };
        assert_eq!(press(&mut room, &mut shell, 30), None);
        turn(&mut room, &mut client);
        assert_eq!(client.seen.keys, [("down", 30), ("up", 30)], "with no menu open it is the window's");
        client.seen.keys.clear();
        shell.handle(spatiand_shell::Intent::ToggleHud);
        assert_eq!(shell.mode(), Mode::Hud);
        for code in [30, kb::KEY_BACKSPACE, 108, kb::KEY_ESC] {
            let event = press(&mut room, &mut shell, code);
            assert_eq!(event, (code == kb::KEY_ESC).then_some(ShellEvent::ModeChanged(Mode::World)), "as a real keyboard's does: {code}");
        }
        turn(&mut room, &mut client);
        assert_eq!(client.seen.keys, [], "typed into the window behind the settings");
        // Closed, the next is the window's again.
        press(&mut room, &mut shell, 30);
        turn(&mut room, &mut client);
        assert_eq!(client.seen.keys, [("down", 30), ("up", 30)]);
    }

    /// The frames of a quick click on a PlayStation pad's touchpad on a PC, as the loop takes them:
    /// what it presses and lets go of.
    fn a_quick_click(still_held: impl Fn(Option<spatiand_input::ControllerState>, bool) -> Option<spatiand_input::ControllerState>) -> Vec<bool> {
        let thumb = |clicked: bool| {
            let mut state = spatiand_input::ControllerState::default();
            state.right_pad = spatiand_input::Pad { touched: true, clicked, ..Default::default() };
            Some(state)
        };
        let start = std::time::Instant::now();
        let mut clicks = spatiand_input::PadClicks::default();
        let mut was_down = false;
        let mut told = Vec::new();
        // On, pressed for 28 ms, let go of, and off the pad with that.
        for (frame, pads) in [thumb(false), thumb(true), thumb(true), thumb(false), None, None, None].into_iter().enumerate() {
            let Some(p) = still_held(pads, was_down) else {
                clicks.forget();
                continue;
            };
            let now = start + Duration::from_millis(14 * frame as u64);
            let down = clicks.update(&p.left_pad, false, &p.right_pad, p.right_pad.clicked, true, now).right;
            if down != was_down {
                told.push(down);
            }
            was_down = down;
        }
        told
    }

    #[test]
    fn a_click_whose_pad_goes_with_it_comes_up() {
        assert_eq!(a_quick_click(|pads, _| pads), [true], "as it was: down, and never up");
        assert_eq!(a_quick_click(still_held), [true, false]);
        // Pads that are there are as they are, and none are made up with nothing held.
        assert_eq!(still_held(None, false), None);
        let mut there = spatiand_input::ControllerState::default();
        there.right_pad.touched = true;
        assert_eq!(still_held(Some(there), true), Some(there));
    }

    /// A pad's trigger on a PC, where there are pads only while a pointer is: held as the pointer
    /// goes it holds on, and comes up with the trigger, or with the pad.
    #[test]
    fn a_pads_trigger_held_as_the_pointer_goes_comes_up() {
        use spatiand_input::Pull;
        let there = Some(spatiand_input::ControllerState::default());
        let (rest, pulled) = (Pull::default(), Pull { pull: 1.0, bottomed: true });
        let run = |frames: &[(Option<spatiand_input::ControllerState>, Pull)]| {
            let mut triggers = spatiand_input::PointerTriggers::default();
            let mut was_down = false;
            let mut told = Vec::new();
            for (pads, trigger) in frames {
                let Some(p) = still_held(*pads, was_down || trigger.pull > 0.0) else { continue };
                let down = triggers.frame([true; 2], &p, [rest, *trigger]).held[1];
                if down != was_down {
                    told.push((down, pads.is_some()));
                }
                was_down = down;
            }
            told
        };
        // (Whether it went down or came up, and whether there was a pointer then.)
        assert_eq!(run(&[(there, rest), (there, pulled), (None, pulled), (None, pulled), (None, rest), (None, rest)]), [(true, true), (false, false)]);
        // Pulled with no pointer, it is no press where one comes up later.
        assert_eq!(run(&[(None, rest), (None, pulled), (there, pulled), (there, rest)]), [(true, false), (false, true)]);
    }

    #[test]
    fn the_pointer_lands_on_the_nearer_of_two_surfaces() {
        // The keyboard hangs in front of whatever is behind it, so when a ray reaches both, the
        // keyboard is what the buddy is pointing at.
        assert_eq!(nearer(Some(hit(2.5)), Some(hit(1.3))), Some(hit(1.3)));
        assert_eq!(nearer(Some(hit(1.0)), Some(hit(1.3))), Some(hit(1.0)));
    }

    #[test]
    fn a_surface_reached_by_only_one_ray_still_counts() {
        // The case that was actually broken: a ray passing under every window but across the
        // keyboard used to find nothing at all and park the reticle at a fixed distance, well
        // behind the keys it was sitting on.
        assert_eq!(nearer(None, Some(hit(1.3))), Some(hit(1.3)));
        assert_eq!(nearer(Some(hit(1.3)), None), Some(hit(1.3)));
        assert_eq!(nearer(None, None), None);
    }

    #[test]
    fn the_glasses_display_is_left_alone_when_they_are_not_on_usb() {
        // An XREAL Air's EDID head: "MRG", product 0x3132 (devices.toml).
        let mut air = vec![0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00, 0x36, 0x47, 0x32, 0x31];
        air.resize(128, 0);
        let glasses = edid_identity(&air);
        assert_eq!(glasses, Some((0x3647, 0x3132)));
        // The owner's Deck, 2026-12-04: unplugged, the connector still said connected.
        assert!(!display_usable(false, glasses, false));
        // Plugged in, their display is the one to use; the Deck's own panel always may be.
        assert!(display_usable(false, glasses, true));
        assert!(display_usable(true, glasses, false));
        // A monitor, or a display whose EDID could not be read, is used with no glasses.
        let mut monitor = air.clone();
        monitor[8..12].copy_from_slice(&[0x10, 0xac, 0x34, 0x12]);
        assert!(display_usable(false, edid_identity(&monitor), false));
        assert!(display_usable(false, None, false));
        // Not an EDID: nothing named.
        assert_eq!(edid_identity(&air[1..]), None);
        assert_eq!(edid_identity(&[]), None);
    }

    /// Frames of a wait 50 ms apart from `t0`: (button down, glasses on USB) each.
    fn run_hold(hold: &mut LeaveHold, t0: std::time::Instant, frames: &[(bool, bool)]) -> Vec<Option<Leave>> {
        frames
            .iter()
            .enumerate()
            .map(|(i, &(held, present))| hold.frame(held, true, t0 + Duration::from_millis(50 * i as u64), || present))
            .collect()
    }

    #[test]
    fn a_hold_from_a_release_leaves_after_two_seconds_with_the_glasses_as_they_were() {
        let t0 = std::time::Instant::now();
        let mut hold = LeaveHold::default();
        // Released once, then held: 2 s after it went down, and not before.
        let mut frames = vec![(false, false)];
        frames.extend(std::iter::repeat_n((true, false), 41));
        let said = run_hold(&mut hold, t0, &frames);
        assert!(said[..41].iter().all(Option::is_none), "{said:?}");
        assert_eq!(said[41], Some(Leave::Now));
        // Glasses on USB but showing nothing (no picture): a hold leaves just the same.
        let mut hold = LeaveHold::default();
        let mut frames = vec![(false, true)];
        frames.extend(std::iter::repeat_n((true, true), 41));
        assert_eq!(*run_hold(&mut hold, t0, &frames).last().unwrap(), Some(Leave::Now));
    }

    #[test]
    fn a_hold_the_glasses_came_back_during_does_not_end_the_session() {
        // The owner's Deck, 2026-12-04, 23:00: the cable out, the machine held, the glasses back
        // on USB at 23:00:17 and the session gone at 23:00:18.
        let t0 = std::time::Instant::now();
        let mut hold = LeaveHold::default();
        let mut frames = vec![(false, false)];
        frames.extend(std::iter::repeat_n((true, false), 30));
        frames.extend(std::iter::repeat_n((true, true), 30));
        let said = run_hold(&mut hold, t0, &frames);
        assert_eq!(said.iter().flatten().collect::<Vec<_>>(), [&Leave::GlassesChanged { came: true }], "{said:?}");
        // Still held: nothing, for as long as it is; let go and held again, it leaves.
        let t1 = t0 + Duration::from_secs(10);
        assert!(run_hold(&mut hold, t1, &[(true, true); 60]).iter().all(Option::is_none));
        let mut again = vec![(false, true)];
        again.extend(std::iter::repeat_n((true, true), 41));
        assert_eq!(*run_hold(&mut hold, t1 + Duration::from_secs(5), &again).last().unwrap(), Some(Leave::Now));
        // And the other way: glasses that went while it was held.
        let mut hold = LeaveHold::default();
        let mut frames = vec![(false, true)];
        frames.extend(std::iter::repeat_n((true, true), 20));
        frames.extend(std::iter::repeat_n((true, false), 30));
        let said = run_hold(&mut hold, t0, &frames);
        assert_eq!(said.iter().flatten().collect::<Vec<_>>(), [&Leave::GlassesChanged { came: false }]);
    }

    #[test]
    fn a_button_down_as_a_wait_begins_or_a_session_starts_is_not_a_hold_to_leave() {
        let t0 = std::time::Instant::now();
        // Never released since the session started: the button that launched it.
        let mut hold = LeaveHold::default();
        assert!(run_hold(&mut hold, t0, &[(true, false); 100]).iter().all(Option::is_none));
        // Armed, then a wait begins with a button down (the game's): not until a release.
        let mut hold = LeaveHold::default();
        run_hold(&mut hold, t0, &[(false, false)]);
        hold.wait_begins();
        assert!(run_hold(&mut hold, t0, &[(true, false); 100]).iter().all(Option::is_none));
        // A hold outside a wait counts for nothing, and does not carry into one.
        let mut hold = LeaveHold::default();
        assert_eq!(hold.frame(false, false, t0, || false), None);
        for i in 0..60 {
            assert_eq!(hold.frame(true, false, t0 + Duration::from_millis(50 * i), || false), None);
        }
        assert_eq!(hold.frame(true, true, t0 + Duration::from_secs(3), || false), None, "a hold begins as the wait does");
        assert_eq!(hold.frame(true, true, t0 + Duration::from_secs(5), || false), Some(Leave::Now));
    }
}

/// Send one keystroke, wrapped in whatever modifiers were latched, to whatever has focus.
///
/// The modifiers are pressed around the key rather than merely changing the label. Latching
/// shift used to do nothing but redraw the face, so the keyboard showed `A` and typed `a` — a
/// failure that looks like a broken keymap from the client's side and like a working keyboard
/// from the buddy's.
///
/// Press and release together: the on-screen keyboard has no notion of holding a key, and a
/// press with no matching release leaves the client repeating that character for ever -- which
/// is a spectacular way to discover the bug. The modifiers are released in the reverse order
/// they were pressed, so the client never sees a stray one left down.
/// Flip the keyboard's click, store the choice, and let the buddy hear what they chose.
///
/// One function because both keyboards reach it and the three steps have to stay together: the
/// state that the drawing reads, the file that outlives the session, and the sound device,
/// which is handed back when the answer is "off" rather than left open and silent.
fn toggle_click(
    keyboard: &mut spatiand_shell::Keyboard,
    prefs: &mut crate::prefs::Prefs,
    clicks: &crate::click::Clicks,
) {
    let on = keyboard.toggle_click();
    prefs.keyboard_click = on;
    prefs.save();
    log::info!("keyboard click {}", if on { "on" } else { "off" });
    if on {
        // The control's own confirmation. Turning the sound on and hearing nothing until the
        // next letter leaves you unsure the button did anything.
        //
        // The output is woken first, here, and not left to the next frame's `wanted`, so that
        // it stays awake after this one. Both keyboards reach this with themselves up, so the
        // frame's own call says the same and does nothing more.
        clicks.wanted(true);
        clicks.play();
    }
    // Nothing to do when it goes off: the output is kept awake by `Clicks::wanted`, which the
    // frame below sets from this same flag, so switching the sound off lets it sleep from the
    // next pass on. A second way to say it here is a second thing to keep in step.
}

/// A key of the panel's keyboard: to the menu that asks for text, to the launcher's filter, or to
/// the window in use. What it makes the shell do is handed back for the next frame's events.
///
/// **Any other menu that is open takes it, as it takes a real keyboard's** (`MenuKeys`): the arrows
/// walk the settings, Enter chooses, Escape backs out, and the rest does nothing. In the room the
/// keyboard has no pointer then; the panel's is under a thumb all the same, and typed into the
/// window behind.
fn panel_key(
    state: &mut Spatiand,
    shell: &mut Shell,
    keyboard: &mut spatiand_shell::Keyboard,
    menu_keys: &mut crate::input_map::MenuKeys,
    prefs: &mut crate::prefs::Prefs,
    key: &spatiand_shell::Key,
    time_ms: u32,
) -> Option<ShellEvent> {
    if crate::input_map::press_emoji(state, shell, keyboard, prefs, key, time_ms) {
        // An emoji: typed as the text it is.
        return None;
    }
    let stroke = keyboard.press(key)?;
    if shell.wants_text() {
        return type_into_shell(shell, key, &stroke);
    }
    if shell.searches() {
        return crate::input_map::stroke_in_launcher(shell, key, &stroke);
    }
    // Down and up together, as a stroke is.
    let mut events = Vec::new();
    let taken = menu_keys.key(shell, stroke.code, true, &mut events);
    menu_keys.key(shell, stroke.code, false, &mut events);
    if taken {
        return events.pop();
    }
    send_stroke(state, stroke, time_ms);
    None
}

/// A key pressed while the shell is asking for text: the address of a computer to pair with.
///
/// Letters come from the key's own face, so what is typed is what the key says — including
/// shift, which is how a colon is reached. Enter submits, and the event it makes is handed
/// back for the next frame's events.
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

/// One key transition.
///
/// Wayland keycodes are evdev codes offset by 8, a historical debt from X11. The table in
/// `spatiand_shell::keyboard` stores the evdev numbers so it can be read against the kernel
/// header, and the offset is applied here, once.
fn send_key_state(state: &mut Spatiand, evdev_code: u32, pressed: bool, time_ms: u32) {
    // Typing is attention, even with the head perfectly still and the pointer nowhere near
    // what is being typed into. See `crate::attention`.
    state.attention.stir();
    // A media key is whatever is playing's, not the focused window's (`crate::media_keys`).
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
    let Some(keyboard) = state.seat.get_keyboard() else {
        return;
    };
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

/// Decide which sensor axis convention to track with, now that a headset is open.
///
/// The order of preference is the whole point, and it is the reverse of what it used to be.
///
/// A headset that publishes its IMU mounting wins outright, because the mounting is a fact
/// about where a chip is soldered — the same on every unit of that product, and not something
/// a buddy can have a different answer to. A stored map used to beat it, and that is the
/// defect this function exists to close: a calibration is three head movements, two of which
/// (nodding and tilting) are adjacent enough that performing one when asked for the other
/// records them swapped. The result is still a proper rotation, so nothing downstream can
/// tell it is wrong; the only symptom is that looking down rolls the world. It then survived
/// every restart, because the stored file beat the correct built-in answer — which is exactly
/// the loop the buddy was stuck in, reaching for "Try pitch and roll" after every launch.
///
/// Calibration remains the right answer for hardware whose mounting nobody has measured, and
/// that is the only case that now reaches it.
pub fn settle_axes(
    info: &spatiand_hmd::HmdInfo,
    stored: Option<spatiand_track::AxisMap>,
    tracker: &mut HeadTracker,
    calibration: &mut Option<Calibration>,
) {
    if let Some(mounting) = info.sensor_axes {
        match AxisMap::from_mounting(mounting) {
            Some(map) => {
                if let Some(old) = stored.filter(|s| *s != map) {
                    log::info!(
                        "ignoring the stored axis map ({}): {} states its own IMU mounting, \
                         which gives {}",
                        old.summary(),
                        info.name,
                        map.summary()
                    );
                }
                log::info!("axes from {} hardware: {}", info.name, map.summary());
                tracker.set_axes(map);
                // Nothing left to measure, so an in-progress flow is asking the buddy for
                // an answer we already have.
                *calibration = None;
                return;
            }
            // An authoring error in `devices.toml`, caught by its own unit test, so this is
            // a belt-and-braces path rather than an expected one.
            None => log::error!(
                "{} has an impossible IMU mounting in the device table ({mounting:?}); \
                 falling back to measuring it",
                info.name
            ),
        }
    }

    match stored {
        Some(map) => {
            log::info!("axes from the stored calibration: {}", map.summary());
            tracker.set_axes(map);
        }
        None if calibration.is_none() => {
            log::info!(
                "{} does not state its IMU mounting and nothing is stored — calibrating",
                info.name
            );
            tracker.forget_glasses();
            *calibration = Some(Calibration::new());
        }
        None => tracker.forget_glasses(),
    }
}

/// Save the frame just drawn.
///
/// Goes to the user's screenshot folder rather than anywhere Spatiand-specific, because the
/// point of it is to be found: with the world only visible inside the glasses, a photograph is
/// impossible and describing a layout bug is slow and lossy. A file with a timestamp is the
/// difference between "the text is off screen" and being able to see which text and by how far.
///
/// Only the readback is done here, because it needs the GL context. Encoding the PNG and
/// writing it out is 65-70 ms for the glasses' 3840x1080, measured on the Deck, and done here
/// it froze the world to the head for five frames at the moment the picture was taken -- so
/// it goes to a thread of its own, which says where the file went when it is written.
fn capture(
    renderer: &mut GlesRenderer,
    fbo: u32,
    width: u32,
    height: u32,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut pixels = vec![0u8; (width * height * 4) as usize];
    renderer.with_context(|gl| unsafe {
        gl.BindFramebuffer(ffi::FRAMEBUFFER, fbo);
        gl.ReadPixels(
            0,
            0,
            width as i32,
            height as i32,
            ffi::RGBA,
            ffi::UNSIGNED_BYTE,
            pixels.as_mut_ptr() as *mut _,
        );
        gl.BindFramebuffer(ffi::FRAMEBUFFER, 0);
    })?;

    // The scene texture already holds the image flipped (see the note on flip_y), so reading
    // it back bottom-row-first flips it a second time and lands the right way up.
    // Stamped now rather than when the thread gets to it, so two pictures taken in quick
    // succession are named in the order they were taken.
    let stamp = crate::shot::stamp();
    std::thread::Builder::new()
        .name("screenshot".into())
        .spawn(move || {
            let save = || -> Result<std::path::PathBuf, Box<dyn std::error::Error>> {
                let dir = crate::shot::folder();
                std::fs::create_dir_all(&dir)?;
                let path = dir.join(format!("spatiand-{stamp}.png"));
                image::save_buffer(&path, &pixels, width, height, image::ColorType::Rgba8)?;
                Ok(path)
            };
            match save() {
                Ok(path) => log::info!("screenshot saved to {}", path.display()),
                Err(e) => log::warn!("could not save a screenshot: {e}"),
            }
        })?;
    Ok(())
}

/// Point SDDM back at the desktop session, so exiting actually leaves spatial mode.
///
/// steamosctl owns the autologin drop-in; writing that file directly does not work, because
/// SteamOS regenerates it and ignores hand edits.
fn return_to_desktop() {
    for args in [
        ["set-default-desktop-session", "plasma.desktop"],
        ["switch-to-desktop-mode", "plasma.desktop"],
    ] {
        match std::process::Command::new("steamosctl").args(args).status() {
            Ok(s) if s.success() => {}
            Ok(s) => log::warn!("steamosctl {args:?} exited with {s}"),
            Err(e) => log::warn!("could not run steamosctl {args:?}: {e}"),
        }
    }
}

/// Largest panel size that fits the field of view, in metres at [`PANEL_DISTANCE`].
///
/// A fixed width cannot work across both outputs. 0.9 m suits the glasses, and on the Deck's
/// portrait panel the same panel is rolled a quarter turn, so the image's *width* now runs
/// along the screen's short axis and the heading runs off the edge. Fitting to the actual
/// FOV handles both, and any future headset, without a magic number per device.
pub fn fit_panel(aspect: f32, h_fov_deg: f64, v_fov_deg: f64, portrait: bool) -> (f32, f32) {
    // After a quarter turn the image's width spans the screen's vertical extent and its
    // height spans the horizontal one.
    let (fov_for_width, fov_for_height) = if portrait {
        (v_fov_deg, h_fov_deg)
    } else {
        (h_fov_deg, v_fov_deg)
    };
    // Leave a margin. Text touching the edge of the field is uncomfortable to read even when
    // it technically fits, because it sits where the optics are worst -- and the glasses'
    // usable area is smaller than their nominal field, so 0.8 was still too generous in
    // practice: every prompt reached the edge.
    let usable = 0.68;
    let extent = |fov: f64| 2.0 * PANEL_DISTANCE * ((fov * usable / 2.0).to_radians().tan() as f32);
    let max_w = extent(fov_for_width);
    let max_h = extent(fov_for_height);
    let aspect = aspect.max(0.01);
    // Fit inside both bounds while keeping the image's proportions.
    let width = max_w.min(max_h * aspect);
    (width, width / aspect)
}

/// Head-locked panel transform. See `backend_winit` for the frame conventions.
///
/// `portrait` rolls the content a quarter turn for the Deck's built-in screen, which is
/// mounted sideways. The roll is applied about the view axis (+X, forward) *after* the head
/// orientation, so it rotates the image on the glass rather than tilting the world.
///
/// The panel hangs off the **eye centre**, not the origin. The neck model puts the eyes about
/// 7.5 cm above and 10 cm in front of the pivot, so a panel centred on the origin sits a few
/// degrees below where you are looking - enough that a correctly-sized panel still loses its
/// bottom line off the edge of the field. That was the bug behind "the text is off screen":
/// the panel was the right size and in the wrong place.
pub fn head_locked_panel_sized(
    orientation: DQuat,
    width: f32,
    height: f32,
    portrait: bool,
) -> Mat4 {
    let _ = PANEL_WIDTH;
    let cfg = StereoConfig::default();
    let centre = Vec3::new(
        (cfg.neck_forward_m as f32) + PANEL_DISTANCE,
        0.0,
        cfg.neck_up_m as f32,
    );
    let basis = Mat4::from_cols(
        (-Vec3::Y * width).extend(0.0),
        (Vec3::Z * height).extend(0.0),
        Vec3::X.extend(0.0),
        centre.extend(1.0),
    );
    let roll = if portrait {
        Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2)
    } else {
        Mat4::IDENTITY
    };
    Mat4::from_quat(orientation.as_quat()) * roll * basis
}
