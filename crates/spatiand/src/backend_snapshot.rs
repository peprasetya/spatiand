//! Render one frame to a PNG, with no display, no session and no headset.
//!
//! This exists because of a specific and repeated failure: layout bugs — text running off the
//! edge, labels overlapping the row below, a panel sized for the wrong field of view — are
//! invisible in a log and invisible in a test. The only way anyone found them was to put the
//! glasses on and describe what was wrong, which is a slow and lossy way to iterate on
//! millimetres.
//!
//! A render node is enough for this. Only *scanout* needs DRM master; EGL and GBM will happily
//! give a context on `/dev/dri/renderD128`, which means this runs over SSH while the desktop
//! carries on untouched.
//!
//! ```text
//! SPATIAND_BACKEND=snapshot SPATIAND_SNAPSHOT=/tmp/hud.png SPATIAND_VIEW=hud spatiand
//! ```
//!
//! `SPATIAND_VIEW` is `world`, `hud`, `lookfeel` (the look and feel card), `ai` (the AI card),
//! `environment`, `files`, `launcher`, `keyboard`, `calibrate`, `compass`, `controller` or
//! `sidecar`; `SPATIAND_SNAPSHOT_SIZE` is
//! `WIDTHxHEIGHT` and defaults to one eye of the glasses (1920x1080). `SPATIAND_SNAPSHOT_YAW`
//! turns the head and `SPATIAND_SNAPSHOT_PITCH` tips it down, both in degrees -- which is how
//! the arc's edges and anything hanging below the eye line get checked.
//!
//! `sidecar` draws the Deck's own panel instead of the glasses, at its real 800x1280, and
//! takes `SPATIAND_VIEW_PAGE=keyboard` for its second page and `SPATIAND_VIEW_EXIT=0..1` to
//! catch the exit button part-way through its hold. `SPATIAND_VIEW_MENU=output|input` draws
//! that sound picker with its list open.
//!
//! `SPATIAND_VIEW_HOVER=g` draws that key of the world's keyboard raised, and
//! `SPATIAND_VIEW_PRESS=h` draws that one pressed — the only way to see either state without a
//! controller in hand.
//!
//! `SPATIAND_VIEW_CLICK=off` draws either keyboard with its sound turned off, which is the
//! only way to look at the muted speaker without a headset and a finger.
//!
//! `SPATIAND_VIEW=waiting` draws the screen shown when there is nothing to put the world on,
//! with `SPATIAND_VIEW_MISSING=picture` for the half-connected case — glasses answering over
//! USB with no display behind them. Both are states that need broken hardware to reach, which
//! is exactly why they are worth being able to look at without it.
//!
//! `SPATIAND_SNAPSHOT_EYE=right` draws the right eye instead of the left. Rendering both and
//! comparing them is how a stereoscopic surface is checked without a headset on.
//!
//! `SPATIAND_SNAPSHOT_POSES=1` gives the clients that ask for the pose channel a head to draw
//! for, where this room otherwise says it has none (`unavailable`): the head the run looks with
//! (`SPATIAND_SNAPSHOT_YAW` and `_PITCH`, then each `head:` step), written into the channel at
//! every turn of the loop as a session writes the glasses', each sample numbered in its
//! `reserved` field as a host numbers the viewports it is sent. It is how an application that
//! draws the two eye views itself -- a page's WebXR session in SpatiMesh, a game through the
//! OpenXR runtime -- is seen following the head without one. `rview:<path>` in the steps takes
//! the right eye's picture where `view:` takes the left's.
//!
//! `SPATIAND_FIGURE='{"state":"hearing","level":0.7}'` shows the assistant's figure as it asked
//! for that, with no assistant: how each of its gestures is looked at, since each lasts only as
//! long as a step of an answer does. It takes everything the assistant's `avatar` asks (the
//! protocol's notes): a figure of the buddy's by its `path`, its `options`, a `pose` or a
//! `move`, its `size` -- and `time`, which holds every animation at that many seconds into it,
//! so that one picture shows one moment of one, and `turn` (degrees), which turns the figure from
//! facing the buddy, to see a pose from the side.
//!
//! `SPATIAND_VIEW=sidecar SPATIAND_VIEW_PAGE=startup` draws the panel as it looks while a
//! session is still coming up, with `SPATIAND_VIEW_STAGE=link|stereo|world` for which stage.
//! That screen only exists during startup on real hardware, so this is the only way to look at
//! it without restarting a session and being quick with a camera.
//!
//! `SPATIAND_SNAPSHOT_YAW=150` looks 150 degrees round, and tells the compositor the buddy
//! is facing that way — so windows open there and an immersive layer is centred there, which
//! is what makes "the film arrived behind me" reproducible without a headset.
//!
//! `SPATIAND_IDLE_SECONDS=n` winds the idle-fade clock forward by n seconds of nobody touching
//! anything, which is how a surface that asked for `set_idle_fade` is seen fading without a
//! buddy.
//!
//! `SPATIAND_CLICK=u,v` clicks the client's window at that fraction across it once it has
//! painted, and `SPATIAND_CLICK_BUTTON=right` uses the other button. This is how a menu gets
//! opened without a person: a menu is opened *by* a click, so a harness that cannot click can
//! only photograph an application sitting there with no menu open, which proves nothing.
//! `tools/popup-probe.c` is the matching minimal client.
//!
//! `SPATIAND_CLOSE=1` then does what the title bar's close button does, and says whether the
//! window went. The button did nothing for X11 windows and only a headset could show it; with
//! an X11 client this is that same check, over SSH.
//!
//! `SPATIAND_CLIENT` goes further and launches a real Wayland application into the snapshot:
//! a full compositor runs, the client connects, commits a buffer, and the frame is rendered
//! with that window in it. That is the only way to answer "what does an app actually look like
//! in there" without wearing the glasses.
//!
//! ```text
//! SPATIAND_BACKEND=snapshot SPATIAND_CLIENT=foot SPATIAND_SNAPSHOT=/tmp/win.png spatiand
//! ```
//!
//! `SPATIAND_SNAPSHOT_MODE=flat` tells clients the buddy sees one picture rather than two
//! (`spatiand_xr_v1.display_mode`), for looking at what a Spatiand application does in 2D.
//!
//! `SPATIAND_SNAPSHOT_NO_ROOM=1` answers the assistant as the phone's and the Mac's loop does
//! with no glasses -- the Mac's desktop in 2D mode --, where no room is drawn, and by the same call
//! (`assist::serve_with_no_room`): no view, every window whole, what only the room does refused;
//! its hosts tended in it (with `SPATIAND_SIDE`), of which nobody's windows are taken.
//!
//! `SPATIAND_SNAPSHOT_BATTERY=<percent>[,charging]` draws the status pill with that battery
//! instead of the machine's own, which a desktop does not have; `none` draws it with none.
//! A low one going down (`10`, `6`) is watched as a session's is (`crate::low_battery`): the
//! pill is marked and the card says "Battery 10%". With `SPATIAND_VIEW=waiting
//! SPATIAND_VIEW_MISSING=lost` -- glasses that were there and went -- the waiting screen names
//! it too.
//!
//! `SPATIAND_SNAPSHOT_COMPASS=holding|notyet` draws the status pill as it is while the glasses'
//! compass holds the room (no mark), or does not yet (a crossed-out magnet before the time); a
//! picture has no glasses, so without it the pill is as with none (no mark).
//! `SPATIAND_SNAPSHOT_MICROPHONE=1` draws it as it is while somebody has the microphone, which
//! otherwise takes a session: an application that records, a host's, or dictation.
//!
//! `SPATIAND_SNAPSHOT_VOLUME=<percent>[,muted]` draws the volume indicator as it is just after
//! the volume changed to that (`crate::volume_shown`), which otherwise takes a sound server and
//! a button; `SPATIAND_SNAPSHOT_VOLUME_AGE=<seconds>` draws it that long after the change, for
//! its fading and its going.

use std::path::PathBuf;

/// The battery the pill is drawn with: `SPATIAND_SNAPSHOT_BATTERY`, else the machine's own.
fn snapshot_battery() -> Option<crate::status::Battery> {
    let Ok(wanted) = std::env::var("SPATIAND_SNAPSHOT_BATTERY") else {
        return crate::status::battery();
    };
    let mut parts = wanted.split(',');
    let percent = parts.next()?.trim().parse::<u8>().ok()?;
    let charging = parts.next().map(str::trim) == Some("charging");
    Some(crate::status::Battery { percent: percent.min(100), charging })
}

/// The compass, for the pill's mark: `SPATIAND_SNAPSHOT_COMPASS`, else that there is none.
fn snapshot_compass() -> spatiand_track::AnchorShown {
    match std::env::var("SPATIAND_SNAPSHOT_COMPASS").as_deref() {
        Ok("holding") => spatiand_track::AnchorShown::Holding,
        Ok("notyet") => spatiand_track::AnchorShown::NotYet,
        _ => spatiand_track::AnchorShown::NoCompass,
    }
}

/// Whether somebody has the microphone, for the pill's mark: so by `SPATIAND_SNAPSHOT_MICROPHONE=1`,
/// else as it is.
fn snapshot_microphone() -> bool {
    std::env::var("SPATIAND_SNAPSHOT_MICROPHONE").as_deref() == Ok("1") || crate::assist::microphone_in_use()
}

/// The volume indicator to draw: `SPATIAND_SNAPSHOT_VOLUME`, told to an indicator of this
/// function's own as a platform tells the room's -- the volume as it was, then the change -- and
/// asked what it shows `SPATIAND_SNAPSHOT_VOLUME_AGE` seconds later.
fn snapshot_volume() -> Option<crate::volume_shown::Shown> {
    let wanted = std::env::var("SPATIAND_SNAPSHOT_VOLUME").ok()?;
    let mut parts = wanted.split(',');
    let percent = parts.next()?.trim().parse::<f32>().ok()?;
    let muted = parts.next().map(str::trim) == Some("muted");
    let age = std::env::var("SPATIAND_SNAPSHOT_VOLUME_AGE").ok().and_then(|s| s.parse::<f32>().ok()).unwrap_or(0.0);
    let mut indicator = crate::volume_shown::Indicator::new();
    let changed = std::time::Instant::now();
    // What it was before: anything else, so that what is wanted is a change.
    indicator.tell(if percent >= 50.0 { 0.0 } else { 1.0 }, false, changed);
    indicator.tell(percent / 100.0, muted, changed);
    indicator.shown(changed + std::time::Duration::from_secs_f32(age.max(0.0)))
}

/// The pose channel this room hands out with `SPATIAND_SNAPSHOT_POSES=1`, and the head it is
/// written with: the run's, moved by `head:` steps.
#[derive(Default)]
struct SnapshotPoses {
    channel: Option<crate::pose::Channel>,
    waiting: crate::pose::Waiting,
    written: i64,
}

thread_local! {
    static SNAPSHOT_POSES: std::cell::RefCell<SnapshotPoses> = std::cell::RefCell::new(SnapshotPoses::default());
    /// The head the run looks with, in the room's own frame, and the eyes it is drawn for.
    static SNAPSHOT_HEAD: std::cell::Cell<(DQuat, StereoConfig)> = std::cell::Cell::new((DQuat::IDENTITY, StereoConfig::default()));
    /// The eye a picture is drawn for when a step asks for one (`rview:`), over `SPATIAND_SNAPSHOT_EYE`.
    static SNAPSHOT_EYE: std::cell::Cell<Option<EyeSide>> = const { std::cell::Cell::new(None) };
}

/// Answer the clients that asked for poses, at a turn of the loop: `unavailable`, as a room with
/// no head says -- or, with `SPATIAND_SNAPSHOT_POSES=1`, the channel, and the run's head written
/// into it now (see the top of this file).
fn snapshot_poses(state: &mut Spatiand) {
    if std::env::var("SPATIAND_SNAPSHOT_POSES").as_deref() != Ok("1") {
        crate::pose::refuse(state);
        return;
    }
    SNAPSHOT_POSES.with(|poses| {
        let mut poses = poses.borrow_mut();
        let SnapshotPoses { channel, waiting, written } = &mut *poses;
        let (head, stereo) = SNAPSHOT_HEAD.with(|h| h.get());
        crate::pose::answer(state, true, stereo.per_eye, channel, waiting);
        if let Some(channel) = channel.as_mut() {
            let sample = crate::pose::now_ns();
            let mut slot = crate::pose::wire_slot(head, DVec3::ZERO, &stereo, sample, sample + 16_000_000);
            *written += 1;
            slot.reserved = *written;
            channel.write_slot(slot);
        }
    });
}

use glam::{DQuat, DVec3};
#[cfg(not(target_os = "macos"))]
use smithay::backend::allocator::gbm::GbmDevice;
use smithay::backend::allocator::Fourcc;
use smithay::backend::egl::{EGLContext, EGLDisplay};
use smithay::backend::renderer::gles::{ffi, GlesRenderer, GlesTexture};
use smithay::backend::renderer::Offscreen;
#[cfg(not(target_os = "macos"))]
use smithay::utils::DeviceFd;

use smithay::reexports::calloop::EventLoop;
use smithay::reexports::wayland_server::Display;

use spatiand_render::{EyeSide, StereoConfig, TextRenderer};
use spatiand_shell::{DesktopPanels, Intent, Shell};

use crate::calib::Calibration;
use crate::environment::Environments;
use crate::scene::Scene;
use crate::{Runtime, Spatiand};

/// Which state to draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    World,
    Hud,
    Launcher,
    Calibrate,
    /// The measurement that stops the room turning. `SPATIAND_VIEW_PAGE` picks what it says:
    /// `ask`, `again`, `good` or `near` (a refusal); the default is its opening.
    Compass,
    /// The screen shown when there is no world to put anywhere. `SPATIAND_VIEW_MISSING=picture`
    /// picks the half-connected case; the default is glasses that are simply not plugged in.
    Waiting,
    Keyboard,
    Environment,
    Files,
    /// The Deck's own panel rather than the glasses, so the sidecar can be looked at without
    /// a Deck to look at. Honours `SPATIAND_VIEW_PAGE=keyboard` for its second page.
    Sidecar,
    /// The controller layout editor, on a made-up game, with the controller picture beside it.
    /// `SPATIAND_VIEW_PAGE=<row label>` opens that row first, so a deeper page can be looked at.
    Controller,
    /// Remote computers. `SPATIAND_VIEW_PAGE=address` shows an address being typed and
    /// `=pairing` a code being compared. With `SPATIAND_REMOTE` the list is the real hosts in
    /// `prefs.toml`, as they are right now; without it, a made-up pair.
    Hosts,
    /// The Bluetooth page, with this machine's real paired devices as BlueZ has them now.
    /// `SPATIAND_VIEW_PAGE=<n>` moves the cursor down that many rows first.
    Bluetooth,
    /// The settings' *Sound devices* list, with this machine's real outputs and microphones as
    /// PipeWire has them now (on Linux; the Mac's are the app's to say).
    Audio,
    /// The *Look and feel* card, its rows as the buddy chose them. `SPATIAND_VIEW_PAGE=<row
    /// label>` puts the cursor on that row.
    LookAndFeel,
    /// The *AI* card, with the settings as `ai.json` has them and hemera asked what it offers
    /// (as the card is: point `hemera` in the scratch folder's `ai.json` at a stand-in).
    /// `SPATIAND_VIEW_PAGE=<row label>` puts the cursor on that row, and a `>` after it opens
    /// its page; `SPATIAND_VIEW_TYPE=text` types that into a page that asks for text.
    Ai,
}

impl View {
    fn from_env() -> Self {
        match std::env::var("SPATIAND_VIEW").as_deref() {
            Ok("hud") => Self::Hud,
            Ok("environment") => Self::Environment,
            Ok("files") => Self::Files,
            Ok("launcher") => Self::Launcher,
            Ok("calibrate") => Self::Calibrate,
            Ok("compass") => Self::Compass,
            Ok("waiting") => Self::Waiting,
            Ok("keyboard") => Self::Keyboard,
            Ok("sidecar") => Self::Sidecar,
            Ok("controller") => Self::Controller,
            Ok("hosts") => Self::Hosts,
            Ok("bluetooth") => Self::Bluetooth,
            Ok("audio") => Self::Audio,
            Ok("lookfeel") => Self::LookAndFeel,
            Ok("ai") => Self::Ai,
            _ => Self::World,
        }
    }
}

/// Walk the settings to the row that does `action` and press A, as a thumb would. Bounded by the
/// list's own length, as navigating never reports anything back.
fn open_hud_row(shell: &mut Shell, action: spatiand_shell::HudAction) {
    for _ in 0..shell.hud().items().len() {
        if shell.hud().activate() == action {
            break;
        }
        shell.handle(Intent::Navigate(spatiand_shell::NavDirection::Down));
    }
    shell.handle(Intent::Accept);
}

fn size_from_env() -> (u32, u32) {
    let default = (1920, 1080);
    let Ok(spec) = std::env::var("SPATIAND_SNAPSHOT_SIZE") else {
        return default;
    };
    match spec.split_once(['x', 'X']) {
        Some((w, h)) => match (w.trim().parse(), h.trim().parse()) {
            (Ok(w), Ok(h)) if w > 0 && h > 0 => (w, h),
            _ => default,
        },
        None => default,
    }
}

pub fn run(
    event_loop: &mut EventLoop<'static, Runtime>,
    display: &mut Display<Spatiand>,
    runtime: &mut Runtime,
) -> Result<(), Box<dyn std::error::Error>> {
    let out: PathBuf = std::env::var("SPATIAND_SNAPSHOT")
        .unwrap_or_else(|_| "/tmp/spatiand-frame.png".into())
        .into();
    let (width, height) = size_from_env();
    // The eyes a client asking for poses before the steps' session is made is told of (the pose
    // channel's `render_size`): this run's, not the glasses' default.
    SNAPSHOT_HEAD.with(|h| h.set((DQuat::IDENTITY, StereoConfig { per_eye: (width, height), ..Default::default() })));
    let view = View::from_env();
    let yaw_deg: f64 = std::env::var("SPATIAND_SNAPSHOT_YAW")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0.0);
    // Positive pitches the view DOWN, so anything that hangs below the eye line -- the
    // keyboard especially -- can be looked at without a headset. Without this the only way to
    // check something placed off the horizon is to put the glasses on, which is exactly the
    // sort of thing this backend exists to avoid.
    let pitch_deg: f64 = std::env::var("SPATIAND_SNAPSHOT_PITCH")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0.0);
    // The Deck's own panel is portrait and its content is rolled a quarter turn, which is
    // exactly the case where panel sizing has gone wrong before.
    let portrait = std::env::var("SPATIAND_SNAPSHOT_PORTRAIT").is_ok();
    log::info!("snapshot: {view:?} at {width}x{height}, yaw {yaw_deg}, pitch {pitch_deg}, portrait {portrait} -> {}", out.display());
    // Where the buddy is looking, as far as everything that places things is concerned. The
    // session refreshes this from the tracker every frame; here it is the one number the
    // harness was given, set before any client can connect.
    //
    // Without it a snapshot at yaw 150 drew the world from over there while every window and
    // every immersive layer was still placed at world zero -- which is not a picture of
    // anything the session would ever show, and hid exactly the fault this exists to catch.
    runtime.state.spawn_yaw = yaw_deg.to_radians();
    let mut snap_sound = SnapSound::from_env();
    // Pinned windows are placed from the head, which a snapshot has: the one it is taken from.
    // `SPATIAND_PIN_ALL=1` pins every window, the way to look at one without a hand to press the
    // pin button with.
    runtime.state.pip_head = Some((
        DQuat::from_axis_angle(DVec3::Z, yaw_deg.to_radians())
            * DQuat::from_axis_angle(DVec3::Y, pitch_deg.to_radians()),
        crate::pip::view_of(&StereoConfig {
            per_eye: (width, height),
            ..Default::default()
        }),
    ));

    // --- a GL context with no display attached ---
    #[cfg(not(target_os = "macos"))]
    let mut renderer = {
        let node =
            std::env::var("SPATIAND_RENDER_NODE").unwrap_or_else(|_| "/dev/dri/renderD128".into());
        let egl_display = match std::fs::OpenOptions::new().read(true).write(true).open(&node) {
            Ok(file) => {
                let gbm = GbmDevice::new(DeviceFd::from(std::os::fd::OwnedFd::from(file)))?;
                log::info!("offscreen renderer on {node}");
                unsafe { EGLDisplay::new(gbm)? }
            }
            // No GPU at all -- a container, a CI runner: Mesa's software device draws the same
            // frame, slowly. Clients hand their pictures over as shared memory then.
            Err(e) => {
                let device = smithay::backend::egl::EGLDevice::enumerate()?
                    .find(|d| d.extensions().iter().any(|x| x == "EGL_MESA_device_software"))
                    .ok_or_else(|| format!("{node}: {e}, and no software EGL device either"))?;
                log::info!("offscreen renderer in software ({node}: {e})");
                unsafe { EGLDisplay::new(device)? }
            }
        };
        let egl_context = EGLContext::new(&egl_display)?;
        unsafe { GlesRenderer::new(egl_context)? }
    };
    // The Mac has no render node: ANGLE's display, with no surface. See `mac::egl`.
    #[cfg(target_os = "macos")]
    let mut renderer = crate::mac::egl::offscreen()?;

    // --- the same objects the real backends build ---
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
    // `SPATIAND_VIEW_APPS=n` makes up that many, for a machine with none to scan: what a long
    // list looks like, and how typing narrows it.
    let apps = match std::env::var("SPATIAND_VIEW_APPS").ok().and_then(|n| n.parse::<usize>().ok()) {
        Some(n) => {
            const NAMES: [&str; 24] = [
                "Calculator", "Calendar", "Chrome", "Code", "Console", "Contacts", "Dictionary", "Files", "Firefox",
                "Mail", "Maps", "Music", "Notes", "Photos", "Preview", "Reminders", "Safari", "Settings", "Terminal",
                "Text Editor", "Videos", "Visual Studio Code", "Weather", "Xcode",
            ];
            (0..n)
                .map(|i| spatiand_shell::AppEntry {
                    name: if i < NAMES.len() { NAMES[i].to_string() } else { format!("{} {}", NAMES[i % NAMES.len()], i / NAMES.len() + 1) },
                    exec: String::new(),
                    icon: None,
                    categories: Vec::new(),
                    working_dir: None,
                })
                .collect()
        }
        None => apps,
    };
    log::info!("launcher: {} application(s)", apps.len());
    // The snapshot always draws the settled arrangement, which is the one people will see for
    // all but the first session.
    let calibrated = true;
    let mut shell = Shell::new(apps, DesktopPanels::ALL, calibrated);
    // `SPATIAND_SNAPSHOT_SCREEN`: a device with a screen of its own, in name: the settings and
    // every window's menu then offer to show a window on it, and the room says which is.
    if std::env::var_os("SPATIAND_SNAPSHOT_SCREEN").is_some() {
        shell.offer_screen();
    }
    shell.set_local_name(&crate::system::machine_name());
    crate::own::adopt(&mut shell);
    // The settings offer the sound devices' list where the session does: on the Mac always, on
    // Linux where there is PipeWire's library to hear of them with.
    if cfg!(target_os = "macos") || crate::system::can_choose_audio() {
        shell.offer_audio();
    }
    // As with glasses that have a magnetometer, which the XREAL Air's do.
    shell.offer_compass();
    // `SPATIAND_NOTIFICATIONS=seconds`: the room answers `org.freedesktop.Notifications` on the
    // session bus, as the Deck's session does, and the frame waits up to that long for one to
    // arrive -- how the card is photographed with an application's notification on it.
    #[cfg(target_os = "linux")]
    let notification_wait: Option<f64> = std::env::var("SPATIAND_NOTIFICATIONS").ok().and_then(|v| v.parse().ok());
    #[cfg(target_os = "linux")]
    if notification_wait.is_some() {
        crate::notifications::start();
    }

    // Clients need an output to be told about, and frame callbacks need one to reference.
    let output = smithay::output::Output::new(
        "spatiand-snapshot".into(),
        smithay::output::PhysicalProperties {
            size: (0, 0).into(),
            subpixel: smithay::output::Subpixel::Unknown,
            make: "Spatiand".into(),
            model: "Snapshot".into(),
        },
    );
    let output_mode = smithay::output::Mode {
        size: (width as i32, height as i32).into(),
        refresh: 72_000,
    };
    // Not advertised: clients are told about `state.screen`. See `Spatiand::screen`.
    output.change_current_state(Some(output_mode), None, None, Some((0, 0).into()));
    output.set_preferred(output_mode);
    runtime.state.set_screen_refresh(output_mode.refresh);
    crate::dmabuf::advertise(&mut runtime.state, &renderer);
    let environments = Environments::discover();
    let sky_image = environments.current();
    let mut scene = Scene::new(&mut renderer, &sky_image)?;
    let mut text = TextRenderer::new();

    match view {
        View::Hud => {
            shell.handle(Intent::ToggleHud);
            // The rows the buddy chose, as a session shows them.
            let prefs = crate::prefs::Prefs::load();
            shell.set_look(prefs.look_index());
            shell.set_steadiness(spatiand_track::SteadyView::new(prefs.steadiness).level().index());
            // `SPATIAND_VIEW_PAGE=<row label>`: the cursor on that row, the list scrolled to it.
            if let Ok(label) = std::env::var("SPATIAND_VIEW_PAGE") {
                for _ in 0..shell.hud().items().len() {
                    if shell.hud().focused().label.starts_with(label.as_str()) {
                        break;
                    }
                    shell.handle(Intent::Navigate(spatiand_shell::NavDirection::Down));
                }
            }
        }
        View::Launcher => {
            shell.handle(Intent::ToggleLauncher);
        }
        View::LookAndFeel => {
            shell.handle(Intent::ToggleHud);
            let prefs = crate::prefs::Prefs::load();
            shell.set_look(prefs.look_index());
            shell.set_steadiness(spatiand_track::SteadyView::new(prefs.steadiness).level().index());
            open_hud_row(&mut shell, spatiand_shell::HudAction::OpenLookAndFeel);
            if let Ok(label) = std::env::var("SPATIAND_VIEW_PAGE") {
                for _ in 0..shell.look_and_feel().items().len() {
                    if shell.look_and_feel().focused().label.starts_with(label.as_str()) {
                        break;
                    }
                    shell.handle(Intent::Navigate(spatiand_shell::NavDirection::Down));
                }
            }
        }
        // As the session opens it: the settings as kept, and hemera asked -- given a few seconds
        // to answer, as a buddy would wait for the list.
        View::Ai => {
            shell.handle(Intent::ToggleHud);
            open_hud_row(&mut shell, spatiand_shell::HudAction::OpenAi);
            let mut card = crate::ai::Card::default();
            card.open(&mut shell);
            let asked = std::time::Instant::now();
            while shell.ai().offered().asking && asked.elapsed() < std::time::Duration::from_secs(6) {
                card.tick(&mut shell);
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            if let Ok(page) = std::env::var("SPATIAND_VIEW_PAGE") {
                let (label, open) = match page.strip_suffix('>') {
                    Some(label) => (label.to_string(), true),
                    None => (page, false),
                };
                for _ in 0..shell.ai().rows().len() {
                    if shell.ai().rows().get(shell.ai().cursor()).is_some_and(|r| r.label.starts_with(label.as_str())) {
                        break;
                    }
                    shell.handle(Intent::Navigate(spatiand_shell::NavDirection::Down));
                }
                if open {
                    if let Some(spatiand_shell::ShellEvent::Ai(action)) = shell.handle(Intent::Accept) {
                        card.act(action, &mut shell);
                    }
                }
            }
            if let Ok(typed) = std::env::var("SPATIAND_VIEW_TYPE") {
                shell.type_text(&typed);
            }
        }
        // Both are reached by walking the real HUD rather than by setting a mode directly, so
        // a snapshot cannot show a state the buddy could not get to: into the look and feel
        // card, and from it to the picker.
        View::Environment | View::Files => {
            shell.handle(Intent::ToggleHud);
            open_hud_row(&mut shell, spatiand_shell::HudAction::OpenLookAndFeel);
            for _ in 0..shell.look_and_feel().items().len() {
                if shell.look_and_feel().activate() == spatiand_shell::HudAction::OpenEnvironments {
                    break;
                }
                shell.handle(Intent::Navigate(spatiand_shell::NavDirection::Down));
            }
            shell.handle(Intent::Accept);
            shell.set_environments(environments.entries(), environments.choice());
            if view == View::Files {
                // The browse row is always the last one.
                for _ in 0..shell.environments().rows().len() {
                    shell.handle(Intent::Navigate(spatiand_shell::NavDirection::Down));
                }
                shell.handle(Intent::Accept);
                let browser = crate::environment::Browser::new();
                shell.show_directory(browser.label(), browser.entries());
            }
        }
        View::Bluetooth => {
            shell.handle(Intent::ToggleHud);
            for _ in 0..shell.hud().items().len() {
                if shell.hud().activate() == spatiand_shell::HudAction::OpenBluetooth {
                    break;
                }
                shell.handle(Intent::Navigate(spatiand_shell::NavDirection::Down));
            }
            shell.handle(Intent::Accept);
            // The real list, from the same worker the session uses.
            let mut devices = crate::bluetooth::Devices::start();
            devices.refresh();
            let asked = std::time::Instant::now();
            while shell.bluetooth().view().powered.is_none()
                && asked.elapsed() < std::time::Duration::from_secs(5)
            {
                devices.tick(&mut shell);
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            let rows: usize = std::env::var("SPATIAND_VIEW_PAGE")
                .ok()
                .and_then(|p| p.parse().ok())
                .unwrap_or(0);
            for _ in 0..rows {
                shell.handle(Intent::Navigate(spatiand_shell::NavDirection::Down));
            }
        }
        // Through the settings' row, as the buddy opens it, filled as the Deck's session fills
        // it: the mixer's reading of PipeWire, outputs then microphones.
        View::Audio => {
            shell.handle(Intent::ToggleHud);
            for _ in 0..shell.hud().items().len() {
                if shell.hud().activate() == spatiand_shell::HudAction::OpenAudio {
                    break;
                }
                shell.handle(Intent::Navigate(spatiand_shell::NavDirection::Down));
            }
            shell.handle(Intent::Accept);
            #[cfg(target_os = "linux")]
            shell.set_audio(&crate::system::audio_devices().rows());
            let rows: usize = std::env::var("SPATIAND_VIEW_PAGE").ok().and_then(|p| p.parse().ok()).unwrap_or(0);
            for _ in 0..rows {
                shell.handle(Intent::Navigate(spatiand_shell::NavDirection::Down));
            }
        }
        // Through the HUD row too, and typed into the way the keyboard types into it.
        View::Hosts => {
            shell.handle(Intent::ToggleHud);
            for _ in 0..shell.hud().items().len() {
                if shell.hud().activate() == spatiand_shell::HudAction::OpenHosts {
                    break;
                }
                shell.handle(Intent::Navigate(spatiand_shell::NavDirection::Down));
            }
            shell.handle(Intent::Accept);
            if std::env::var("SPATIAND_REMOTE").is_err() {
                shell.set_hosts(made_up_hosts().0, made_up_hosts().1);
            }
            let page = std::env::var("SPATIAND_VIEW_PAGE").unwrap_or_default();
            if page == "address" || page == "code" || page == "pairing" {
                for _ in 0..shell.hosts().len() {
                    shell.handle(Intent::Navigate(spatiand_shell::NavDirection::Down));
                }
                shell.handle(Intent::Accept);
                shell.type_text("workshop");
            }
            if page == "code" || page == "pairing" {
                shell.type_enter();
                shell.type_text("3925");
            }
            if page == "pairing" {
                shell.type_text("24");
                shell.type_enter();
                shell.set_pairing(spatiand_shell::PairingView {
                    address: "workshop".into(),
                    status: "Proving the code with workshop…".into(),
                    ..Default::default()
                });
            }
        }
        // Through the HUD row, as a buddy reaches it, so the snapshot cannot show a state
        // they could not get to.
        View::Controller => {
            shell.handle(Intent::ToggleHud);
            for _ in 0..shell.hud().items().len() {
                if shell.hud().activate() == spatiand_shell::HudAction::ControllerLayout {
                    break;
                }
                shell.handle(Intent::Navigate(spatiand_shell::NavDirection::Down));
            }
            shell.handle(Intent::Accept);
        }
        _ => {}
    }
    // The layout being edited. A real session edits whatever has focus; here it is a game with
    // the gamepad template, which is what a game gets before anyone changes anything.
    let mut editor = (view == View::Controller).then(|| {
        let mut editor = spatiand_mapper::Editor::new(
            spatiand_mapper::AppKey::Steam(1677740),
            "Stumble Guys",
            spatiand_mapper::templates::gamepad(),
        );
        if let Ok(wanted) = std::env::var("SPATIAND_VIEW_PAGE") {
            let row = editor
                .view()
                .rows
                .iter()
                .position(|r| r.label.eq_ignore_ascii_case(&wanted));
            match row {
                Some(row) => {
                    editor.click(row);
                }
                None => log::warn!("no row called {wanted:?} on the editor's first page"),
            }
        }
        editor
    });
    // Anchor it the way a session does when a menu opens: to where the head is pointing,
    // pitch included. Without this every menu here opened at yaw 0 on the horizon whatever
    // SPATIAND_SNAPSHOT_YAW and _PITCH said -- so a menu opened looking up could not be seen
    // from here at all, which is the one thing worth checking about it.
    if shell.menu_is_open() {
        let head = DQuat::from_axis_angle(DVec3::Z, yaw_deg.to_radians())
            * DQuat::from_axis_angle(DVec3::Y, pitch_deg.to_radians());
        scene.anchor_menu(shell.mode(), head);
        // And show it arrived, as a buddy sees it a moment later -- see `finish_arrival`.
        scene.finish_arrival();
    }

    let mut keyboard = spatiand_shell::Keyboard::default();
    if view == View::Keyboard {
        keyboard.open = true;
    }
    if std::env::var("SPATIAND_VIEW_CLICK").as_deref() == Ok("off") {
        keyboard.click = false;
    }

    // --- optionally show an application from another machine ---
    //
    // The same idea as `SPATIAND_CLIENT` and for the same reason: a remote window has to be
    // looked at, and putting the glasses on to find out whether a picture arrived at all is a
    // slow way to learn it did not. With hosts configured in `prefs.toml`, this connects, waits
    // for a window, and photographs it.
    let mut windows = Vec::new();
    let mut _remotes = crate::remote::Remotes::default();
    // No room drawn, as with no glasses on the Mac's desktop: see the top of this file. And
    // whether glasses are on, which the hosts are told: the step `glasses` changes it.
    let no_room = std::env::var_os("SPATIAND_SNAPSHOT_NO_ROOM").is_some();
    let mut glasses_on = !no_room;
    // `SPATIAND_SIDE`: the hosts in the preferences linked beside any session, as a real room
    // links them (`remote::side`), and tended while the steps run -- for the assistant's mind on
    // a host. No session is made with a host that is only connected to when asked.
    let side_prefs = std::env::var("SPATIAND_SIDE").is_ok().then(crate::prefs::Prefs::load);
    if let Some(prefs) = &side_prefs {
        _remotes = crate::remote::Remotes::start(&mut runtime.display_handle, prefs);
        if no_room {
            // As a Mac's room does as its glasses go: the windows are another viewer's then.
            _remotes.let_go();
        }
    }
    if std::env::var("SPATIAND_REMOTE").is_ok() {
        let prefs = crate::prefs::Prefs::load();
        let seconds: f32 = std::env::var("SPATIAND_REMOTE_WAIT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(15.0);
        _remotes = crate::remote::Remotes::start(&mut runtime.display_handle, &prefs);
        // `SPATIAND_REMOTE_USE=<host>[,<application>]` asks for that computer as the launcher's
        // "Use this computer" does (or for one of its applications), before the wait: how a
        // computer that is only connected to when asked, and one that is locked, are looked at.
        if let Ok(asked) = std::env::var("SPATIAND_REMOTE_USE") {
            let (host, app) = asked.split_once(',').unwrap_or((asked.as_str(), ""));
            _remotes.launch(host, app);
        }
        log::info!(
            "waiting up to {seconds}s for a window from {} host(s)",
            _remotes.len()
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs_f32(seconds);
        while std::time::Instant::now() < deadline {
            display.dispatch_clients(&mut runtime.state)?;
            display.flush_clients()?;
            event_loop.dispatch(Some(std::time::Duration::from_millis(16)), runtime)?;
            crate::dmabuf::settle(&mut runtime.state, &mut renderer);
            crate::remote::open_links(&_remotes, &mut runtime.state);
            crate::window::apply_resize_anchors(&mut runtime.state);
            runtime.state.hide_vr_companions();
            runtime.state.settle_keyboard_focus();
            runtime.state.fit_screen_to_windows();
            // Frame callbacks, because a remote window is a client like any other and will not
            // send a second picture until it is told it may.
            let screen = runtime.state.screen.clone();
            runtime.state.send_frames(&screen, crate::pose::frame_time());
            snapshot_poses(&mut runtime.state);
            runtime.state.space.refresh();
            windows = crate::scene::collect_windows(&mut renderer, &runtime.state);
            if !windows.is_empty() {
                log::info!("a remote window arrived");
            }
        }
        windows = crate::scene::collect_windows(&mut renderer, &runtime.state);
        log::info!("{} window(s) to draw", windows.len());

        // And whatever the harness asked to do to it. Input has the longest way to travel of
        // anything here — through the session, the link, the host's seat and into the
        // application — so being able to click a remote window without a headset is the only
        // practical way to see that the whole chain works.
        let steps = requested_steps();
        if !steps.is_empty() {
            for (n, step) in steps.into_iter().enumerate() {
                // A pause before every step but the first, pumping as a session does: the
                // application has to answer the last one — a menu has to open before it can
                // be chosen from — and across a network that is not instant.
                if n > 0 {
                    let until = std::time::Instant::now() + std::time::Duration::from_millis(1500);
                    while std::time::Instant::now() < until {
                        let screen = runtime.state.screen.clone();
                        runtime.state.send_frames(&screen, crate::pose::frame_time());
                        snapshot_poses(&mut runtime.state);
                        runtime.state.space.refresh();
                        display.dispatch_clients(&mut runtime.state)?;
                        display.flush_clients()?;
                        event_loop.dispatch(Some(std::time::Duration::from_millis(16)), runtime)?;
                        crate::dmabuf::settle(&mut runtime.state, &mut renderer);
                    }
                    windows = crate::scene::collect_windows(&mut renderer, &runtime.state);
                }
                match step {
                    Step::Click(u, v, button) => {
                        click_on_the_window(&mut runtime.state, &windows, (u, v), button)
                    }
                    Step::Key(code) => press_key(&mut runtime.state, code),
                    Step::Swipe { at, dy, stop } => swipe_on_the_window(&mut runtime.state, &windows, at, dy, stop),
                    Step::Close => close_the_window(&runtime.state, &windows),
                    Step::Thumbs { at, dy, seconds, hover } => {
                        pointer_event(&mut runtime.state, &windows, at, None);
                        let mut thumbs = ThumbsScroll::new(at, 0.0, dy, seconds, hover, true);
                        while !thumbs.over() {
                            thumbs.frame(&mut runtime.state, &windows);
                            let screen = runtime.state.screen.clone();
                            runtime.state.send_frames(&screen, crate::pose::frame_time());
                            snapshot_poses(&mut runtime.state);
                            runtime.state.space.refresh();
                            display.dispatch_clients(&mut runtime.state)?;
                            display.flush_clients()?;
                            event_loop.dispatch(Some(std::time::Duration::from_millis(4)), runtime)?;
                            crate::dmabuf::settle(&mut runtime.state, &mut renderer);
                        }
                    }
                }
            }
            // Long enough for the click to reach the other machine, for the application to
            // react, and for the picture of it to come back.
            let settle = std::time::Instant::now() + std::time::Duration::from_secs(4);
            while std::time::Instant::now() < settle {
                let screen = runtime.state.screen.clone();
                runtime.state.send_frames(&screen, crate::pose::frame_time());
                snapshot_poses(&mut runtime.state);
                runtime.state.space.refresh();
                display.dispatch_clients(&mut runtime.state)?;
                display.flush_clients()?;
                event_loop.dispatch(Some(std::time::Duration::from_millis(16)), runtime)?;
                crate::dmabuf::settle(&mut runtime.state, &mut renderer);
                runtime.state.hide_vr_companions();
                runtime.state.settle_keyboard_focus();
                runtime.state.fit_screen_to_windows();
            }
            windows = crate::scene::collect_windows(&mut renderer, &runtime.state);
        }
    }
    // What the settings page and the launcher say about the hosts, as a session would have
    // them by now.
    if std::env::var("SPATIAND_REMOTE").is_ok() {
        let mut prefs = crate::prefs::Prefs::load();
        _remotes.tick(&mut runtime.display_handle, &mut prefs, &mut shell);
    } else if view == View::Launcher {
        let (rows, tabs) = made_up_hosts();
        shell.set_hosts(rows, tabs);
    }
    // `SPATIAND_VIEW=launcher SPATIAND_VIEW_PAGE=own` opens Spatiand's own applications,
    // `=local` this machine's and `=host` the first computer's tab; `SPATIAND_VIEW_TYPE=text`
    // types that into the launcher, to narrow it.
    if view == View::Launcher {
        // The top level is Spatiand's own, if there are any, then this machine, if it has
        // applications, then the computers.
        let own = usize::from(!shell.launcher().own().is_empty());
        let local = usize::from(!shell.launcher().apps().is_empty());
        let target = match std::env::var("SPATIAND_VIEW_PAGE").as_deref() {
            Ok("own") if own == 1 => Some(0),
            Ok("local") => Some(own),
            Ok("host") => Some(own + local),
            _ => None,
        };
        if let Some(target) = target.filter(|_| shell.launcher().level() == &spatiand_shell::Level::Machines) {
            // Walked the way a thumb would, row by row: right along a row, then down and back
            // to its start.
            use spatiand_shell::NavDirection::{Down, Left, Right};
            for _ in 0..shell.launcher().len() * 2 {
                if shell.launcher().cursor() == target {
                    break;
                }
                let before = shell.launcher().cursor();
                shell.handle(Intent::Navigate(Right));
                if shell.launcher().cursor() == before {
                    shell.handle(Intent::Navigate(Down));
                    for _ in 0..spatiand_shell::launcher::COLUMNS {
                        shell.handle(Intent::Navigate(Left));
                    }
                }
            }
            shell.handle(Intent::Accept);
        }
    }
    if let Ok(typed) = std::env::var("SPATIAND_VIEW_TYPE") {
        shell.type_query(&typed);
    }
    // A snapshot is one eye of a two-eye session unless told otherwise, which is how a client
    // that draws differently for one picture than for two is looked at both ways.
    runtime
        .state
        .set_display_stereo(std::env::var("SPATIAND_SNAPSHOT_MODE").as_deref() != Ok("flat"));
    // Dictation's card as the steps leave it, for the frame's card.
    let mut dictation_card = String::new();
    // Where the buddy put the assistant's figure, as a session keeps it: read, changed by a
    // `figure` step, and drawn by.
    let mut figure_prefs = crate::prefs::Prefs::load();
    // The room's own side of a session as the steps drive it: see `Session`.
    let mut session = Session::new(yaw_deg, pitch_deg, StereoConfig { per_eye: (width, height), ..Default::default() });
    stand_in_touch();
    if let Ok(command) = std::env::var("SPATIAND_CLIENT") {
        let seconds: f32 = std::env::var("SPATIAND_CLIENT_WAIT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(8.0);
        // An X server, so an X11 application can be photographed too. Without one the harness
        // could only ever test half the applications on the machine -- and the half it could
        // not test is the half whose bugs were being fixed by reasoning. `SPATIAND_XWAYLAND=off`
        // still turns it off, which is how a Wayland-only run is asked for.
        let x_display = crate::xwayland::start(&mut runtime.state);
        let mut environment = crate::xwayland::client_environment(x_display);
        // The assistant, if that is what is photographed, is given the room's key, as the room
        // gives it (`crate::own::launch`).
        let entry = spatiand_shell::AppEntry { name: String::new(), exec: command.clone(), icon: None, categories: Vec::new(), working_dir: None };
        if crate::own::is_assistant(&entry) {
            environment.push(("SPATIAND_ASSIST_KEY".into(), crate::assist::key().to_string()));
        }
        log::info!("launching {command:?} into the snapshot, waiting up to {seconds}s");
        match spatiand_platform::launch(&command, &runtime.state.socket_name, &environment) {
            Ok(pid) => {
                let deadline =
                    std::time::Instant::now() + std::time::Duration::from_secs_f32(seconds);
                // Whether it ever drew, which is not the same as whether it is drawing now: a
                // window that was asked to close and did has no window left to count.
                let mut mapped = false;
                while std::time::Instant::now() < deadline {
                    // Pumping the display is what lets the client bind globals, get its
                    // configure, and commit. Without this it blocks on the first roundtrip and
                    // never draws anything.
                    display.dispatch_clients(&mut runtime.state)?;
                    display.flush_clients()?;
                    event_loop.dispatch(Some(std::time::Duration::from_millis(16)), runtime)?;
                    snap_sound.tick(&mut runtime.state);

                    crate::dmabuf::settle(&mut runtime.state, &mut renderer);
                    // Noticing a shape change needs to have seen the shape before, so this runs
                    // on every pump here exactly as it does every frame in a session.
                    crate::window::apply_resize_anchors(&mut runtime.state);
                    // A session settles the keyboard focus every frame, so a pump that stands
                    // in for a session has to do it too -- otherwise the harness can only
                    // ever photograph a window that was clicked.
                    runtime.state.hide_vr_companions();
                    runtime.state.settle_keyboard_focus();
                    runtime.state.fit_screen_to_windows();
                    windows = crate::scene::collect_windows(&mut renderer, &runtime.state);
                    // An application that has become the room draws no window, so a client that
                    // is only a pair of eye views would be waited on for the whole of `seconds`
                    // and then reported as never having drawn.
                    let is_room = crate::scene::projection_surface(
                        &mut renderer,
                        &runtime.state,
                        crate::pose::eye_fovs(&StereoConfig {
                            per_eye: (width, height),
                            ..Default::default()
                        }),
                    )
                    .is_some();
                    if !windows.is_empty() || is_room {
                        // The first buffer a toolkit commits is usually blank -- it has the
                        // right size but the UI has not been painted into it. Snapshotting
                        // there gives a black rectangle that looks like a broken import.
                        // Keep pumping so the client gets to draw itself.
                        log::info!("client mapped; letting it paint");
                        let settle = std::time::Instant::now() + std::time::Duration::from_secs(3);
                        while std::time::Instant::now() < settle {
                            // Frame callbacks are what tell a client it may draw the next
                            // frame. Without them most toolkits paint once and stop.
                            let screen = runtime.state.screen.clone();
                            runtime.state.send_frames(&screen, crate::pose::frame_time());
                            snapshot_poses(&mut runtime.state);
                            runtime.state.space.refresh();
                            display.dispatch_clients(&mut runtime.state)?;
                            display.flush_clients()?;
                            event_loop
                                .dispatch(Some(std::time::Duration::from_millis(16)), runtime)?;
                            crate::dmabuf::settle(&mut runtime.state, &mut renderer);
                            // Noticing a shape change needs to have seen the shape before, so this runs
                            // on every pump here exactly as it does every frame in a session.
                            crate::window::apply_resize_anchors(&mut runtime.state);
                    // A session settles the keyboard focus every frame, so a pump that stands
                    // in for a session has to do it too -- otherwise the harness can only
                    // ever photograph a window that was clicked.
                    runtime.state.hide_vr_companions();
                    runtime.state.settle_keyboard_focus();
                    runtime.state.fit_screen_to_windows();
                        }
                        windows = crate::scene::collect_windows(&mut renderer, &runtime.state);
                        // A click, if one was asked for, and then time to answer it. A menu
                        // is two round trips away: the client has to be told, create the
                        // popup, hear its configure, and commit a buffer. A close is the same
                        // shape -- asked, then answered in the client's own time -- so it
                        // gets the same wait rather than a pump of its own.
                        let steps = requested_steps();
                        let asked_to_close = steps.iter().any(|s| matches!(s, Step::Close));
                        for step in steps {
                            match step {
                                Step::Click(u, v, button) => {
                                    click_on_the_window(&mut runtime.state, &windows, (u, v), button)
                                }
                                Step::Key(code) => press_key(&mut runtime.state, code),
                                Step::Swipe { at, dy, stop } => swipe_on_the_window(&mut runtime.state, &windows, at, dy, stop),
                                Step::Close => close_the_window(&runtime.state, &windows),
                                // A swipe over time wants pumping as it goes: `thumbs:` in
                                // SPATIAND_STEPS is this room's way to it.
                                Step::Thumbs { .. } => log::warn!("SPATIAND_THUMBS: for a remote window; use thumbs: in SPATIAND_STEPS"),
                            }
                            let answered =
                                std::time::Instant::now() + std::time::Duration::from_secs(3);
                            while std::time::Instant::now() < answered {
                                let screen = runtime.state.screen.clone();
                                runtime.state.send_frames(&screen, crate::pose::frame_time());
                                snapshot_poses(&mut runtime.state);
                                runtime.state.space.refresh();
                                display.dispatch_clients(&mut runtime.state)?;
                                display.flush_clients()?;
                                event_loop
                                    .dispatch(Some(std::time::Duration::from_millis(16)), runtime)?;
                                // The same two as the pumps above, and the missing pair was a
                                // real gap rather than a tidy-up: a scripted client changes
                                // shape during *this* phase -- a click is what drives it to
                                // the player -- so a resize anchor could not be seen working
                                // from a script at all, and a dmabuf committed in reply to a
                                // click was never imported. All three pumps must stay alike.
                                crate::dmabuf::settle(&mut runtime.state, &mut renderer);
                                crate::window::apply_resize_anchors(&mut runtime.state);
                    // A session settles the keyboard focus every frame, so a pump that stands
                    // in for a session has to do it too -- otherwise the harness can only
                    // ever photograph a window that was clicked.
                    runtime.state.hide_vr_companions();
                    runtime.state.settle_keyboard_focus();
                    runtime.state.fit_screen_to_windows();
                            }
                            windows = crate::scene::collect_windows(&mut renderer, &runtime.state);
                        }
                        // `SPATIAND_STEPS`: a script, in order, with mid-run pictures of the
                        // window. See [`Scripted`].
                        let mut pointer_at = (0.5f64, 0.5f64);
                        // How long each step is given to be answered: `pace:` changes it.
                        let mut pace = 0.5f32;
                        let mut dictation = crate::dictate::Dictation::default();
                        let mut describing: Option<std::sync::mpsc::Receiver<String>> = None;
                        // How many windows had come and gone when the window list was last told
                        // what there is: told again as they come and go, while it is open.
                        let mut listed_with = (runtime.state.arrived_windows.len(), runtime.state.departed_windows.len());
                        for step in scripted_steps() {
                            let mut settle = pace;
                            match &step {
                                Scripted::Wait(seconds) => settle = *seconds,
                                Scripted::WaitFor(_) => settle = WAITED_FOR.as_secs_f32(),
                                Scripted::Thumbs(_, seconds, ..) | Scripted::Fingers(_, _, seconds, _) => settle = *seconds as f32 + 0.6,
                                Scripted::Resize(.., seconds) => settle = *seconds as f32,
                                Scripted::Window(_) | Scripted::Dump(_) | Scripted::View(_) | Scripted::RightView(_) => settle = 0.0,
                                Scripted::Pace(seconds) => {
                                    pace = *seconds;
                                    settle = 0.0;
                                }
                                _ => {}
                            }
                            // The mic key with a file for the microphone: pressed, the file
                            // played, pressed again.
                            let mut dictating = false;
                            if let Scripted::Dictate(path) = &step {
                                std::env::set_var("SPATIAND_LISTEN_WAV", path);
                                if let Some(window) = chosen_window(&runtime.state, &windows).map(|w| w.window.clone()) {
                                    runtime.state.focus_window(&window);
                                }
                                let (focus, id) = crate::dictate::describe_focus(&runtime.state);
                                log::info!("dictate: into {:?} ({})", focus.app, if focus.is_terminal() { "a terminal" } else { "not a terminal" });
                                let _ = id;
                                dictation.press(&runtime.state, false);
                                let seconds = std::fs::read(path)
                                    .ok()
                                    .and_then(|b| spatiand_voice::hemera::read_wav(&b))
                                    .map(|(pcm, rate)| pcm.len() as f32 / rate.max(1) as f32)
                                    .unwrap_or(3.0);
                                settle = seconds + 0.8 + 1.2;
                                dictating = true;
                            }
                            if matches!(step, Scripted::Describe) {
                                let asked = chosen_window(&runtime.state, &windows)
                                    .and_then(|w| w.window.toplevel().map(|t| t.wl_surface().clone()))
                                    .and_then(|surface| crate::embed::ask_description(&runtime.state, &surface));
                                if asked.is_none() {
                                    log::warn!("describe: no window to ask, or it cannot be asked");
                                }
                                describing = asked;
                                // A place's window is asked as well, and waited for alongside.
                                settle = settle.max(2.0);
                            }
                            // SpatiKey's card, over the others while a finger is wanted: pressed,
                            // nothing, and nothing reaches the card under it -- as in a session.
                            let on_spatikey = matches!(step, Scripted::Notice) && crate::spatikey::owns_notice();
                            if on_spatikey {
                                log::info!("notice: SpatiKey's card pressed; it does nothing");
                            }
                            let pressed_the_card = matches!(step, Scripted::Notice) && !on_spatikey && dictation.owns_notice();
                            if pressed_the_card {
                                if let Some(said) = dictation.take_review() {
                                    act_scripted(&mut runtime.state, &windows, &Scripted::Type(crate::dictate::plain_punctuation(&said)), &mut pointer_at);
                                }
                            }
                            if let Scripted::Window(title) = &step {
                                std::env::set_var("SPATIAND_WINDOW", title);
                            }
                            if let Scripted::Glasses(on) = &step {
                                glasses_on = *on;
                                log::info!("glasses: {} from here on", if glasses_on { "on" } else { "off" });
                            }
                            if matches!(step, Scripted::Figure { .. } | Scripted::FigureBack) {
                                let head = DQuat::from_axis_angle(DVec3::Z, yaw_deg.to_radians()) * DQuat::from_axis_angle(DVec3::Y, pitch_deg.to_radians());
                                let stereo = StereoConfig { per_eye: (width, height), ..Default::default() };
                                figure_step(&mut renderer, &scene, &windows, head, &stereo, &mut figure_prefs, &step);
                            }
                            if let Scripted::Dump(path) = &step {
                                if let Some(first) = chosen_window(&runtime.state, &windows) {
                                    if let Err(e) = dump_texture(&mut renderer, first.texture, first.buffer, path) {
                                        log::warn!("could not dump the window to {path}: {e}");
                                    }
                                } else {
                                    log::warn!("no window to dump to {path}");
                                }
                            }
                            let rooms_own = matches!(
                                step,
                                Scripted::RoomMenu(_)
                                    | Scripted::Wheel(..)
                                    | Scripted::Control(_)
                                    | Scripted::Command(_)
                                    | Scripted::Head(..)
                                    | Scripted::View(_)
                                    | Scripted::RightView(_)
                                    | Scripted::RoomAim(_)
                                    | Scripted::RoomClick
                                    | Scripted::RoomRClick
                                    | Scripted::HudRow(_)
                            );
                            if rooms_own {
                                let mut room = Room {
                                    state: &mut runtime.state,
                                    windows: &mut windows,
                                    shell: &mut shell,
                                    scene: &mut scene,
                                    keyboard: &mut keyboard,
                                    renderer: &mut renderer,
                                    text: &mut text,
                                };
                                session.act(&step, &mut room, pointer_at)?;
                            } else if !pressed_the_card && !dictating && !on_spatikey {
                                act_scripted(&mut runtime.state, &windows, &step, &mut pointer_at);
                            }
                            let answered = std::time::Instant::now() + std::time::Duration::from_secs_f32(settle);
                            // The key pressed again once the file has played, and then as long
                            // as it takes for the last phrase to be written.
                            let mut stopped = false;
                            let gave_up = answered + std::time::Duration::from_secs(30);
                            let mut thumbs = match &step {
                                Scripted::Thumbs(dy, seconds, hover, stop) => Some(ThumbsScroll::new(pointer_at, 0.0, *dy, *seconds, *hover, *stop)),
                                Scripted::Fingers(dx, dy, seconds, rails) => Some(ThumbsScroll::new(pointer_at, *dx, *dy, *seconds, false, true).railed(*rails)),
                                _ => None,
                            };
                            let resize_began = std::time::Instant::now();
                            let mut resize_last = (0, 0);
                            loop {
                                if let Some(thumbs) = thumbs.as_mut() {
                                    thumbs.frame(&mut runtime.state, &windows);
                                }
                                held_pinch_frame(&mut runtime.state);
                                if let Scripted::Resize(a, b, c, d, t) = &step {
                                    let k = (resize_began.elapsed().as_secs_f64() / t.max(0.01)).min(1.0);
                                    let size = ((a + (c - a) * k).round() as i32, (b + (d - b) * k).round() as i32);
                                    if size != resize_last {
                                        resize_last = size;
                                        if let Some(window) = chosen_window(&runtime.state, &windows).map(|w| w.window.clone()) {
                                            runtime.state.request_size(&window, size.into());
                                        }
                                    }
                                }
                                // The assistant's questions, answered as the session answers them.
                                crate::spatikey::serve(&mut runtime.state, 0);
                                if let Some(rx) = &describing {
                                    match rx.try_recv() {
                                        Ok(said) => {
                                            log::info!("describe: said {said}");
                                            describing = None;
                                        }
                                        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                                            log::info!("describe: no answer");
                                            describing = None;
                                        }
                                        Err(std::sync::mpsc::TryRecvError::Empty) => {}
                                    }
                                }
                                // Where the snapshot looks from -- the head as the steps have turned it, as
                                // the view is drawn -- is what the assistant is told the buddy sees.
                                let sight = crate::assist::Sight { orientation: session.head(), stereo: session.stereo };
                                // What the assistant asks of a window is done here as the other
                                // rooms' shells do it (`backend_winit`), so a rig can see it done:
                                // a close asked for is then answered when the window goes. The
                                // rest needs a shell this room has not.
                                if !no_room {
                                    _remotes.glasses(glasses_on);
                                    if let Some(prefs) = &side_prefs {
                                        _remotes.tend_side(prefs);
                                    }
                                }
                                // The assistant asked for a look at itself: no frame is drawn
                                // between a script's steps, so its figure is drawn for it here,
                                // as a session's every frame draws it.
                                if crate::assist::self_wanted() {
                                    let eye = spatiand_render::eye_for(EyeSide::Left, sight.orientation, DVec3::ZERO, &sight.stereo);
                                    let fov = (sight.stereo.h_fov_deg, sight.stereo.v_fov_deg());
                                    scene.avatar_arrive();
                                    let _ = renderer.with_context(|gl| unsafe {
                                        scene.prepare_avatar(gl, sight.orientation, &[eye], fov, spatiand_render::pip::Corner::default(), &windows, &std::collections::BTreeMap::new())
                                    });
                                }
                                // As a session's loop answers it: with a menu of the room's holding
                                // the pointer or not (`roommenu:1`), and -- `SPATIAND_SNAPSHOT_NO_ROOM`
                                // -- as the phone's and the Mac's loop does with no glasses, by the
                                // one call that loop makes: its hosts are tended there or nowhere.
                                let asked = if no_room {
                                    let none = crate::prefs::Prefs::default();
                                    let room = crate::assist::NoRoom {
                                        shell: None,
                                        scene: &scene,
                                        remotes: &mut _remotes,
                                        prefs: side_prefs.as_ref().unwrap_or(&none),
                                        glasses: glasses_on,
                                        time_ms: 0,
                                    };
                                    crate::assist::serve_with_no_room(&mut runtime.state, &mut renderer, room, |state, renderer| crate::scene::collect_windows(renderer, state))
                                } else {
                                    let showing = crate::assist::Shown { sight: Some(sight), menu: shell.menu_is_open() && !shell.wants_text() };
                                    crate::assist::serve(&mut runtime.state, None, &windows, &mut renderer, 0, showing, &scene)
                                };
                                for event in asked {
                                    let window_of = |state: &Spatiand, id: usize| state.space.elements().find(|w| state.layout.id_of(w) == Some(id)).cloned();
                                    match event {
                                        spatiand_shell::ShellEvent::CloseWindow(id) => {
                                            if let Some(window) = window_of(&runtime.state, id) {
                                                runtime.state.close_window(&window);
                                            }
                                        }
                                        spatiand_shell::ShellEvent::FocusWindow(id) => {
                                            if let Some(window) = window_of(&runtime.state, id) {
                                                runtime.state.show_window(&window);
                                                runtime.state.focus_window(&window);
                                            }
                                        }
                                        // A list open meanwhile is told again what there is, as
                                        // the Deck's loop tells it after the assistant's too.
                                        spatiand_shell::ShellEvent::HideWindow { id, hidden } => {
                                            if let Some(window) = window_of(&runtime.state, id) {
                                                if hidden {
                                                    runtime.state.hide_window(&window);
                                                } else {
                                                    runtime.state.show_window(&window);
                                                }
                                                shell.refresh_windows(crate::remote::with_offered(runtime.state.open_windows()));
                                            }
                                        }
                                        spatiand_shell::ShellEvent::PinWindow { id, pinned } => {
                                            if let Some(window) = window_of(&runtime.state, id) {
                                                runtime.state.pin_window(&window, pinned);
                                                shell.refresh_windows(crate::remote::with_offered(runtime.state.open_windows()));
                                            }
                                        }
                                        event => log::info!("assist: the shell would be asked {event:?}"),
                                    }
                                }
                                dictation.follow(&runtime.state, false);
                                if let Some(said) = dictation.tick() {
                                    if dictation.in_secret() {
                                        log::info!("dictate: typing into a secret field");
                                    } else {
                                        log::info!("dictate: typing {said:?}");
                                    }
                                    act_scripted(&mut runtime.state, &windows, &Scripted::Type(crate::dictate::plain_punctuation(&said)), &mut pointer_at);
                                }
                                if dictating && !stopped && std::time::Instant::now() >= answered {
                                    dictation.toggle(spatiand_voice::Description::default(), None);
                                    stopped = true;
                                }
                                let finishing = dictating && dictation.look() != spatiand_shell::keyboard::Dictating::Off;
                                let screen = runtime.state.screen.clone();
                                runtime.state.send_frames(&screen, crate::pose::frame_time());
                                snapshot_poses(&mut runtime.state);
                                runtime.state.space.refresh();
                                display.dispatch_clients(&mut runtime.state)?;
                                display.flush_clients()?;
                                event_loop.dispatch(Some(std::time::Duration::from_millis(16)), runtime)?;
                                // A window list on show is stale the moment a window comes or goes,
                                // or a host offers one: told again, the highlight where it was, as
                                // the Deck's loop tells it (`backend_drm`). (Nothing here empties
                                // the lists of windows come and gone, but where the sound does,
                                // on the Mac and the phone: how many there are is what is looked at.)
                                let came_went = (runtime.state.arrived_windows.len(), runtime.state.departed_windows.len());
                                if (came_went != listed_with || crate::remote::offered_changed()) && shell.mode() == spatiand_shell::Mode::Switcher {
                                    shell.refresh_windows(crate::remote::with_offered(runtime.state.open_windows()));
                                }
                                listed_with = came_went;
                                snap_sound.tick(&mut runtime.state);
                                crate::dmabuf::settle(&mut runtime.state, &mut renderer);
                                crate::window::apply_resize_anchors(&mut runtime.state);
                                runtime.state.hide_vr_companions();
                                runtime.state.settle_keyboard_focus();
                                runtime.state.fit_screen_to_windows();
                                // A turn of a session's loop, for the room's own side.
                                session.frame(&mut Room {
                                    state: &mut runtime.state,
                                    windows: &mut windows,
                                    shell: &mut shell,
                                    scene: &mut scene,
                                    keyboard: &mut keyboard,
                                    renderer: &mut renderer,
                                    text: &mut text,
                                })?;
                                if std::time::Instant::now() >= answered && !(finishing && std::time::Instant::now() < gave_up) {
                                    if let Scripted::WaitFor(path) = &step {
                                        log::warn!("waitfor: {path} did not come in {} s", WAITED_FOR.as_secs());
                                    }
                                    break;
                                }
                                if let Scripted::WaitFor(path) = &step {
                                    if std::path::Path::new(path).exists() {
                                        log::info!("waitfor: {path} is there");
                                        break;
                                    }
                                }
                            }
                            if dictating {
                                log::info!("dictate: done; the card says {:?}", dictation.notice());
                            }
                            windows = crate::scene::collect_windows(&mut renderer, &runtime.state);
                        }
                        dictation_card = dictation.notice();
                        // Said either way, because a window still standing looks exactly like
                        // one that was never asked -- and the answer is the point of asking.
                        if asked_to_close {
                            if windows.is_empty() {
                                log::info!("the window closed when asked to");
                            } else {
                                log::warn!("asked the window to close; it is still open");
                            }
                        }
                        mapped = true;
                        break;
                    }
                }
                if !mapped {
                    log::warn!("{command:?} (pid {pid}) never committed a buffer");
                    log::warn!("  it may need a wayland flag, or it may have exited immediately");
                }
            }
            Err(e) => log::warn!("could not launch {command:?}: {e}"),
        }
    }
    // Idle fading, without a buddy to sit still for it.
    //
    // `SPATIAND_IDLE_SECONDS=n` winds the attention clock forward by n seconds of nobody
    // touching anything, which is the one input a harness with no headset cannot produce by waiting.
    // It is how the compositor-side fade in `crate::attention` gets looked at at all.
    if let Ok(raw) = std::env::var("SPATIAND_IDLE_SECONDS") {
        let seconds: f32 = raw.parse().unwrap_or(0.0);
        // `true` for "there is a headset": the harness has none, and without pretending
        // otherwise nothing would ever fade and there would be nothing to photograph.
        let step = std::time::Duration::from_millis(14);
        let mut left = std::time::Duration::from_secs_f32(seconds.max(0.0));
        while !left.is_zero() {
            let dt = step.min(left);
            runtime.state.attention.tick(true, dt);
            left -= dt;
        }
        for quad in windows.iter_mut() {
            quad.fade = crate::xr::fade_of(&quad.surface, &runtime.state.attention);
            // Per surface, because the threshold is per surface: reporting the default here
            // said nothing about a window that had asked for its own, which is exactly the
            // case worth looking at.
            if quad.xr.idle_fade {
                log::info!(
                    "idle for {seconds}s: a surface asking to fade after {}ms is at alpha {:.2}",
                    crate::attention::idle_after(quad.xr.idle_after_ms).as_millis(),
                    quad.fade
                );
            }
        }
    }

    // Whether an application has taken the environment. Asked once here, because a snapshot
    // is one frame -- in the session this is asked every frame. See `scene::sky_surface`.
    let sky_from_client = crate::scene::sky_surface(&mut renderer, &runtime.state);
    if sky_from_client.is_some() {
        log::info!("an application is the environment for this frame");
    }
    scene.set_sky_override(sky_from_client);
    {
        let ppd_now = TextRenderer::px_per_degree(width, 40.0);
        for quad in windows.iter_mut() {
            let title = runtime.state.display_title(&quad.window);
            quad.title = scene.title_texture(&mut renderer, &mut text, &title, ppd_now);
            if let Some(app_id) = runtime.state.app_id_of(&quad.window) {
                quad.icon = scene.window_icon(&mut renderer, &app_id);
            }
        }
        // What the assistant points out, its words made a picture.
        scene.sync_mark(&mut renderer, &mut text, ppd_now);
    }
    for w in &windows {
        log::info!(
            "window {}x{} px at yaw {:.0} deg",
            w.pixels.0,
            w.pixels.1,
            w.placement.yaw.to_degrees()
        );
    }

    // Decisive diagnostic: read the imported client texture straight back, with no scene
    // geometry involved. A black window in the world could be a bad import or a bad draw, and
    // these two look identical from outside.
    if let (Ok(path), Some(first)) = (
        std::env::var("SPATIAND_DUMP_WINDOW"),
        chosen_window(&runtime.state, &windows),
    ) {
        let (tw, th) = first.pixels;
        let mut raw = vec![0u8; (tw * th * 4) as usize];
        let tex = first.texture;
        let status = renderer.with_context(|gl| unsafe {
            let mut fbo = 0;
            gl.GenFramebuffers(1, &mut fbo);
            gl.BindFramebuffer(ffi::FRAMEBUFFER, fbo);
            gl.FramebufferTexture2D(
                ffi::FRAMEBUFFER,
                ffi::COLOR_ATTACHMENT0,
                ffi::TEXTURE_2D,
                tex,
                0,
            );
            let st = gl.CheckFramebufferStatus(ffi::FRAMEBUFFER);
            if st == ffi::FRAMEBUFFER_COMPLETE {
                gl.ReadPixels(
                    0,
                    0,
                    tw as i32,
                    th as i32,
                    ffi::RGBA,
                    ffi::UNSIGNED_BYTE,
                    raw.as_mut_ptr() as *mut _,
                );
            }
            gl.BindFramebuffer(ffi::FRAMEBUFFER, 0);
            gl.DeleteFramebuffers(1, &fbo);
            st
        })?;
        let ink = raw
            .chunks_exact(4)
            .filter(|p| p[0] > 8 || p[1] > 8 || p[2] > 8)
            .count();
        log::info!(
            "window texture {tex}: fbo status {status:#x}, {tw}x{th}, {:.1}% non-black",
            ink as f32 / (tw * th) as f32 * 100.0
        );
        image::save_buffer(&path, &raw, tw, th, image::ColorType::Rgba8)?;
        log::info!("dumped the raw client texture to {path}");
    }

    let stereo = StereoConfig {
        per_eye: (width, height),
        ..Default::default()
    };
    // Whether an application has become the room by drawing the eye views itself, asked once
    // for the same reason the sky is: a snapshot is one frame.
    let projection =
        crate::scene::projection_surface(&mut renderer, &runtime.state, crate::pose::eye_fovs(&stereo));
    if projection.is_some() {
        log::info!("an application is the room: its own eye views fill the view");
    }
    scene.set_projection(projection);
    let ppd = TextRenderer::px_per_degree(stereo.per_eye.0, stereo.h_fov_deg);
    scene.sync_apps(&mut renderer, &mut text, &shell, keyboard.open, ppd)?;
    // Icons load on a thread of their own and arrive a frame or two after they are asked for.
    // A snapshot is the only frame there is, so it waits for them rather than drawing initials
    // where they go -- which would be a picture of something the session never looks like.
    scene.wait_for_icons(&mut renderer, std::time::Duration::from_secs(10));
    scene.sync_apps(&mut renderer, &mut text, &shell, keyboard.open, ppd)?;
    // `SPATIAND_PIN_ALL=hover` also draws every window as if it were being pointed at, which is
    // the only way to see a pinned window's buttons without a hand to point with.
    let hovering = std::env::var(crate::pip::PIN_ALL_ENV).as_deref() == Ok("hover");
    for quad in windows.iter_mut() {
        quad.aimed = hovering;
        if let Some(app_id) = runtime.state.app_id_of(&quad.window) {
            quad.icon = scene.window_icon(&mut renderer, &app_id);
        }
    }
    if keyboard.open {
        scene.sync_keyboard(&mut renderer, &mut text, &keyboard, ppd)?;
    }
    // Watched as a session watches it: a low one is said on the card below.
    let battery = crate::low_battery::look_with(snapshot_battery());
    scene.sync_status(
        &mut renderer,
        &mut text,
        &crate::status::with_marks(&crate::status::line_with(battery), snapshot_microphone(), snapshot_compass()),
        crate::low_battery::is_low(battery),
        ppd,
    )?;
    scene.sync_volume(&mut renderer, &mut text, snapshot_volume(), ppd)?;
    // The card, chosen as a session chooses it: SpatiKey's while a finger is wanted on the Mac,
    // else dictation's as the steps left it, the assistant's, or what a drop into the room
    // offered for installing (or what became of it).
    let card = crate::spatikey::notice();
    let card = if card.is_empty() { dictation_card } else { card };
    let card = if card.is_empty() { crate::assist::notice() } else { card };
    let card = if card.is_empty() { crate::install::notice() } else { card };
    let card = if card.is_empty() { spatiand_platform::ended_at_once() } else { card };
    // An application's notification, as the Deck's session shows it: waited for, up to
    // `SPATIAND_NOTIFICATIONS` seconds.
    #[cfg(target_os = "linux")]
    let card = if card.is_empty() {
        if let Some(seconds) = notification_wait {
            let until = std::time::Instant::now() + std::time::Duration::from_secs_f64(seconds);
            while !crate::notifications::showing() && std::time::Instant::now() < until {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
        crate::notifications::notice()
    } else {
        card
    };
    // And last, as in a session, what a host has to say: its notification, or that it is locked
    // and waited for.
    let card = if card.is_empty() { crate::remote::host_notice() } else { card };
    if !card.is_empty() {
        log::info!("the card says {card:?}");
    }
    scene.sync_notice(&mut renderer, &mut text, &card, ppd)?;
    if crate::install::take_changed() {
        crate::own::adopt(&mut shell);
    }
    let editor_view = editor.as_mut().map(|e| e.view());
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

    // The head-locked panel, when there is one to draw.
    let panel_text = match view {
        View::Calibrate => {
            let c = Calibration::new();
            let p = c.prompt();
            format!("{}\n\n{}\n\n{}", p.heading, p.body, p.status)
        }
        View::Compass => {
            use spatiand_track::{Ask, CompassState, HardIron, Unclear};
            let asking = |again| CompassState::Asking {
                ask: Ask::TiltRight,
                step: 6,
                steps: 6,
                reach: 0.4,
                again,
                too_fast: again,
            };
            let state = match std::env::var("SPATIAND_VIEW_PAGE").as_deref() {
                Ok("ask") => Some(asking(false)),
                Ok("again") => Some(asking(true)),
                Ok("good") => Some(CompassState::Measured { fit: HardIron::NONE }),
                Ok("near") => Some(CompassState::Unclear(Unclear::UnevenField)),
                _ => None,
            };
            let p = crate::compass::words(state, std::time::Duration::from_secs(4));
            format!("{}\n\n{}\n\n{}", p.heading, p.body, p.status)
        }
        View::Waiting => {
            // The same words the DRM backend shows, from the same place, so that looking at
            // this is actually looking at what the buddy gets.
            let wanted = std::env::var("SPATIAND_VIEW_MISSING");
            let missing = match wanted.as_deref() {
                Ok("picture") => crate::waiting::Missing::Picture,
                _ => crate::waiting::Missing::Headset,
            };
            // `had_headset` follows the case: the half-connected one has, by definition, just
            // opened a headset, while "not plugged in" is the first-run screen; "lost" is
            // glasses that were there and went.
            let had = missing == crate::waiting::Missing::Picture || wanted.as_deref() == Ok("lost");
            crate::waiting::message(missing, had, crate::waiting::exit_hint(true, had), crate::low_battery::last())
        }
        // Nothing in the middle of the view: that space belongs to the windows, and the
        // readout that used to live there is in the corner status bar now.
        View::World => String::new(),
        _ => String::new(),
    };
    let panel = if panel_text.is_empty() {
        None
    } else {
        let image = text.render(
            &panel_text,
            ppd * 1.6,
            stereo.per_eye.0.saturating_sub(120).max(64),
            [235, 240, 255, 255],
        );
        log::info!(
            "panel text {}x{} px, ink {:.1}%",
            image.width,
            image.height,
            image.ink_fraction() * 100.0
        );
        let aspect = image.width as f32 / image.height.max(1) as f32;
        Some(renderer.with_context(|gl| unsafe { (crate::gl::upload_rgba(gl, &image), aspect) })?)
    };

    // The panel is a different surface with a different size and its own 2D projection, so it
    // short-circuits the whole stereo path rather than being drawn into it.
    if view == View::Sidecar {
        // `SPATIAND_ON_SCREEN=1`: the panel showing a window, as "Show this window on the
        // screen" has it (the first window: `SPATIAND_CLIENT`'s).
        let shown = std::env::var_os("SPATIAND_ON_SCREEN").and_then(|_| windows.first().map(crate::sidecar::Shown::of));
        return draw_sidecar(&mut renderer, &mut text, &mut scene, &keyboard, &out, shown);
    }

    // --- draw ---
    // From where the head looks now: the run's own yaw and pitch, or where a `head` step turned
    // it -- yaw about up, then pitch about the rotated left axis, the same order `Placement`
    // uses, so a snapshot frames things the way the world actually builds them.
    let orientation = session.head();
    // `SPATIAND_VIEW_HOVER=g` draws that key raised, which is the only way to check the
    // hover state without a controller in hand; and the key the room's pointer is on.
    let key_named = |var: &str| -> Vec<&'static spatiand_shell::keyboard::Key> {
        match std::env::var(var) {
            Ok(want) if !want.is_empty() => {
                keyboard.layout().into_iter().map(|(k, _)| k).find(|k| k.label == want).into_iter().collect()
            }
            _ => Vec::new(),
        }
    };
    let mut hovered_keys = key_named("SPATIAND_VIEW_HOVER");
    hovered_keys.extend(session.hover.iter().copied());
    // `SPATIAND_VIEW_PRESS=h` draws that key pressed, the same way.
    let pressed_keys = key_named("SPATIAND_VIEW_PRESS");
    for key in &hovered_keys {
        scene.sync_key_cap(&mut renderer, &mut text, &keyboard, key, crate::keyboard_face::Lift::Hover)?;
    }
    for key in &pressed_keys {
        scene.sync_key_cap(&mut renderer, &mut text, &keyboard, key, crate::keyboard_face::Lift::Press)?;
    }
    // A drag still held when the picture is taken: what is dragged, straight ahead, as it
    // would hang from the pointer there.
    let dragged = runtime.state.dragging.then(|| crate::scene::dragged_picture(&mut renderer, &runtime.state));
    let shape = SESSION_POINTER.with(|p| crate::scene::pointer_shape(&mut renderer, &runtime.state, &p.borrow()));
    scene.set_pointer_shape(shape);
    // The room's pointer, where a step aimed it.
    let pointer = session.ray().map(|ray| {
        let hit = if shell.menu_is_open() && !shell.wants_text() {
            let room = Room {
                state: &mut runtime.state,
                windows: &mut windows,
                shell: &mut shell,
                scene: &mut scene,
                keyboard: &mut keyboard,
                renderer: &mut renderer,
                text: &mut text,
            };
            let (on_keys, target) = session.on_menu(&ray, &room);
            on_keys.or(target.and_then(|(_, hit)| hit))
        } else {
            crate::pointer::aim(ray, &windows).hit.map(|(_, hit)| hit)
        };
        (ray, hit)
    });
    let look = Look {
        orientation,
        stereo: &stereo,
        waiting: view == View::Waiting,
        hovered: &hovered_keys,
        pressed: &pressed_keys,
        pointer,
        dragged,
        panel,
        portrait,
        figure_places: &figure_prefs.figure_places,
        settle_figure: true,
    };
    let flipped = draw_room(&mut renderer, &scene, &shell, &windows, &keyboard, &look)?;

    image::save_buffer(&out, &flipped, width, height, image::ColorType::Rgba8)?;
    log::info!("wrote {}", out.display());
    Ok(())
}

/// Render the Deck's own panel to a PNG.
///
/// The sidecar draws in the panel's pixels with its own quarter turn, so there is nothing here
/// to share with the stereo path above -- and every layout bug it has ever had was one that
/// only showed up as a picture.
fn draw_sidecar(
    renderer: &mut GlesRenderer,
    text: &mut TextRenderer,
    scene: &mut Scene,
    keyboard: &spatiand_shell::Keyboard,
    out: &std::path::Path,
    shown: Option<crate::sidecar::Shown>,
) -> Result<(), Box<dyn std::error::Error>> {
    // The Deck's panel, as it actually reports itself.
    let panel = (800u32, 1280u32);
    let mut ui = crate::sidecar::Sidecar::new(scene.white(), panel);
    if std::env::var("SPATIAND_VIEW_PAGE").as_deref() == Ok("keyboard") {
        ui.show(crate::sidecar::Page::Keyboard);
    }
    // `SPATIAND_VIEW_EXIT=0.6` draws the exit button part-way through its hold, which is the
    // only way to see the fill without a Deck and a spare finger.
    if let Ok(progress) = std::env::var("SPATIAND_VIEW_EXIT") {
        if let Ok(progress) = progress.parse::<f32>() {
            ui.pose_exit_hold(progress);
        }
    }
    let levels = crate::sidecar::Levels {
        screen: Some(0.62),
        glasses: Some(0.40),
        volume: Some(0.75),
    };
    // Made-up devices and traffic, so the pickers and the rate graphs have something to show.
    // `SPATIAND_VIEW_MENU=output` or `=input` draws that picker's list open.
    let device = |id: u32, name: &str, is_default: bool| crate::system::AudioDevice {
        id,
        name: name.into(),
        is_default,
    };
    let audio = crate::sidecar::Audio {
        outputs: vec![
            device(62, "Steam Deck Headphones", false),
            device(66, "Steam Deck Speakers", false),
            device(81, "XREAL Air 2 Pro Analog Stereo With A Very Long Driver Name", true),
            device(90, "Headset (Spatiand)", false),
        ],
        inputs: vec![
            device(50, "Glasses Microphone", true),
            device(72, "Steam Deck Microphone", false),
        ],
    };
    match std::env::var("SPATIAND_VIEW_MENU").as_deref() {
        Ok("output") => ui.open_picker(crate::system::Direction::Output),
        Ok("input") => ui.open_picker(crate::system::Direction::Input),
        _ => {}
    }
    let mut monitors = crate::system::Monitors::new();
    monitors.tick();
    for i in 0..crate::system::HISTORY {
        let t = i as f32 / 7.0;
        monitors
            .network
            .push([1.6e6 * (1.0 + t.sin()), 9.0e4 * (1.0 + (t * 0.7).cos())]);
        monitors.disk.push([
            if i % 23 < 3 { 4.0e7 } else { 2.0e5 },
            if i % 11 == 0 { 1.2e7 } else { 0.0 },
        ]);
    }

    // The startup screen is drawn instead of the running one, not as a page of it: none of
    // what the sidecar normally shows exists while a session is still coming up.
    // `SPATIAND_VIEW_PAGE=startup` picks it, and `SPATIAND_VIEW_STAGE=stereo` picks which
    // stage -- otherwise the long one, which is the one worth looking at.
    let startup = (std::env::var("SPATIAND_VIEW_PAGE").as_deref() == Ok("startup")).then(|| {
        let stage = match std::env::var("SPATIAND_VIEW_STAGE").as_deref() {
            Ok("link") => crate::startup::Stage::Link,
            Ok("world") => crate::startup::Stage::World,
            _ => crate::startup::Stage::Stereo,
        };
        let label = scene
            .title_texture(renderer, text, stage.label(), 80.0)
            .map(|t| (t.id, t.aspect));
        (stage, label)
    });

    let prepared = ui.prepare(renderer, text, &monitors, "17:04", levels, &audio, keyboard);

    let target: GlesTexture =
        renderer.create_buffer(Fourcc::Abgr8888, (panel.0 as i32, panel.1 as i32).into())?;
    let fbo = renderer.with_context(|gl| unsafe {
        let mut fbo = 0;
        gl.GenFramebuffers(1, &mut fbo);
        gl.BindFramebuffer(ffi::FRAMEBUFFER, fbo);
        gl.FramebufferTexture2D(
            ffi::FRAMEBUFFER,
            ffi::COLOR_ATTACHMENT0,
            ffi::TEXTURE_2D,
            target.tex_id(),
            0,
        );
        let status = gl.CheckFramebufferStatus(ffi::FRAMEBUFFER);
        gl.BindFramebuffer(ffi::FRAMEBUFFER, 0);
        (fbo, status)
    })?;
    if fbo.1 != ffi::FRAMEBUFFER_COMPLETE {
        return Err(format!("sidecar framebuffer incomplete: {:#x}", fbo.1).into());
    }
    let fbo = fbo.0;

    let mut pixels = vec![0u8; (panel.0 * panel.1 * 4) as usize];
    let quads = scene.quads();
    let rounded = scene.rounded();
    renderer.with_context(|gl| unsafe {
        gl.BindFramebuffer(ffi::FRAMEBUFFER, fbo);
        gl.Disable(ffi::SCISSOR_TEST);
        gl.Viewport(0, 0, panel.0 as i32, panel.1 as i32);
        gl.ClearColor(0.02, 0.03, 0.05, 1.0);
        gl.Clear(ffi::COLOR_BUFFER_BIT);
        match (&startup, shown) {
            (_, Some(shown)) => ui.draw_shown(gl, quads, shown),
            (Some((stage, label)), None) => ui.draw_startup(
                gl,
                quads,
                rounded,
                *label,
                stage.step(),
                crate::startup::STAGES.len(),
            ),
            (None, None) => ui.draw(
                gl, quads, rounded, &monitors, levels, &audio, keyboard, &prepared,
            ),
        }
        gl.ReadPixels(
            0,
            0,
            panel.0 as i32,
            panel.1 as i32,
            ffi::RGBA,
            ffi::UNSIGNED_BYTE,
            pixels.as_mut_ptr() as *mut _,
        );
        gl.BindFramebuffer(ffi::FRAMEBUFFER, 0);
    })?;

    // No flip on the way out, unlike the stereo path above. The sidecar's own projection
    // already carries the Y flip -- see `Sidecar::projection`, which explains at length why it
    // lives in `Layout::rect` rather than in the projection itself. Flipping again here
    // mirrors every label while leaving the layout looking plausible, which is precisely the
    // failure that comment was written about.
    image::save_buffer(out, &pixels, panel.0, panel.1, image::ColorType::Rgba8)?;
    log::info!("wrote {}", out.display());
    Ok(())
}

/// Where a synthetic click should land, as a fraction across the window.
///
/// `SPATIAND_CLICK=u,v`, both 0..1 -- so `0.5,0.5` is the middle of the client's surface and
/// `0.06,0.09` is a toolbar button near the top left. `SPATIAND_CLICK_BUTTON=right` sends the
/// other one. Several may be given, separated by `;`, with time to answer between each: a
/// menu item is two clicks away, and a dialog behind it is three.
///
/// This exists because of one bug, and it is worth saying which: menus in real applications
/// did not appear, and the only way to reproduce it was to put the glasses on and click
/// something. A menu is opened *by* a click, so a harness that cannot click cannot see the
/// thing at all -- it can launch an application and photograph it sitting there with no menu
/// open, which proves nothing. Pressing a real toolbar button and photographing what happens
/// next is the difference between reading the code again and knowing.
/// `SPATIAND_CLICK=u,v;u,v` — fractions across the window. A step may name its button with
/// `r:` or `m:` in front, so a right-click and then a choice from the menu it opens is one
/// script: `r:0.5,0.5;0.53,0.68`.
fn requested_clicks() -> Vec<(f64, f64, Option<u32>)> {
    let Ok(raw) = std::env::var("SPATIAND_CLICK") else {
        return Vec::new();
    };
    raw.split(';')
        .filter_map(|step| {
            let step = step.trim();
            let (button, step) = match step.split_once(':') {
                Some(("r", rest)) => (Some(crate::pointer::BTN_RIGHT), rest),
                Some(("m", rest)) => (Some(crate::pointer::BTN_MIDDLE), rest),
                Some(("l", rest)) => (Some(crate::pointer::BTN_LEFT), rest),
                _ => (None, step),
            };
            let (u, v) = step.split_once(',')?;
            let u: f64 = u.trim().parse().ok()?;
            let v: f64 = v.trim().parse().ok()?;
            Some((u.clamp(0.0, 1.0), v.clamp(0.0, 1.0), button))
        })
        .collect()
}

/// One scripted thing to do to the client's window, each followed by time for it to answer.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Step {
    /// `SPATIAND_CLICK`: a fraction across the window, and the button if the step named one.
    /// See [`requested_clicks`].
    Click(f64, f64, Option<u32>),
    /// `SPATIAND_KEY`: an evdev key code, pressed and released. See [`requested_keys`].
    Key(u32),
    /// `SPATIAND_THUMBS=u,v,dy,seconds,hover`, `;` apart: a swipe over time. See [`ThumbsScroll`].
    Thumbs { at: (f64, f64), dy: f64, seconds: f64, hover: bool },
    /// `SPATIAND_SWIPE=dy`: the left pad's scroll over the middle of the window -- a finger's,
    /// in small steps, then the finger leaving -- as `Pointers::scroll` sends it. Positive
    /// moves the content up. Several, `;` apart, each `dy`, `u,v,dy` (where, as a fraction
    /// across the window) or `u,v,dy,nostop` (no `axis_stop` after it, as the room sends a
    /// thumb lifted anywhere but the rim).
    Swipe { at: (f64, f64), dy: f64, stop: bool },
    /// `SPATIAND_CLOSE=1`: what the title bar's close button does. Always last, because
    /// nothing after it has a window to happen to.
    Close,
}

/// Keys to press, as evdev codes separated by commas: `SPATIAND_KEY=30,28` types `a` and Enter.
///
/// Evdev rather than characters because that is what everything upstream of the compositor
/// speaks -- a Bluetooth keyboard, the Deck's own buttons and the on-screen keyboard all
/// arrive as codes -- so a test that starts from a code tests the path a person's keystroke
/// actually takes.
fn requested_keys() -> Vec<u32> {
    let Ok(raw) = std::env::var("SPATIAND_KEY") else {
        return Vec::new();
    };
    raw.split(',')
        .filter_map(|code| code.trim().parse().ok())
        .collect()
}

/// The clicks asked for, then the keys, then the close if one was.
fn requested_steps() -> Vec<Step> {
    let mut steps: Vec<Step> = requested_clicks()
        .into_iter()
        .map(|(u, v, button)| Step::Click(u, v, button))
        .collect();
    steps.extend(requested_keys().into_iter().map(Step::Key));
    for swipe in std::env::var("SPATIAND_SWIPE").unwrap_or_default().split(';').filter(|s| !s.is_empty()) {
        let parts: Vec<&str> = swipe.split(',').collect();
        let number = |i: usize| parts.get(i).and_then(|p| p.parse::<f64>().ok());
        let step = match parts.len() {
            1 => number(0).map(|dy| Step::Swipe { at: (0.5, 0.5), dy, stop: true }),
            3 | 4 => match (number(0), number(1), number(2)) {
                (Some(u), Some(v), Some(dy)) => Some(Step::Swipe { at: (u, v), dy, stop: parts.get(3) != Some(&"nostop") }),
                _ => None,
            },
            _ => None,
        };
        match step {
            Some(step) => steps.push(step),
            None => log::warn!("SPATIAND_SWIPE: not a swipe: {swipe}"),
        }
    }
    for thumbs in std::env::var("SPATIAND_THUMBS").unwrap_or_default().split(';').filter(|s| !s.is_empty()) {
        let parts: Vec<f64> = thumbs.split(',').filter_map(|p| p.parse().ok()).collect();
        match parts[..] {
            [u, v, dy, seconds, hover] => steps.push(Step::Thumbs { at: (u, v), dy, seconds, hover: hover != 0.0 }),
            _ => log::warn!("SPATIAND_THUMBS: not u,v,dy,seconds,hover: {thumbs}"),
        }
    }
    if std::env::var("SPATIAND_CLOSE").as_deref() == Ok("1") {
        steps.push(Step::Close);
    }
    steps
}

/// Press and release one key on the seat, as a keyboard does.
///
/// Goes in at exactly the point a real key does -- the seat's keyboard, with the evdev-to-X11
/// offset applied once -- so what it proves is the whole path: focus, the Wayland keyboard,
/// and for an X11 client XWayland's own idea of which window should receive it.
fn press_key(state: &mut Spatiand, code: u32) {
    use smithay::backend::input::KeyState;
    use smithay::input::keyboard::{FilterResult, Keycode};
    use smithay::utils::SERIAL_COUNTER;

    let Some(keyboard) = state.seat.get_keyboard() else {
        log::warn!("asked to press a key with no keyboard on the seat");
        return;
    };
    log::info!("pressing evdev key {code}");
    if crate::media_keys::of(code).is_some() {
        crate::media_keys::key(state, code, true);
        crate::media_keys::key(state, code, false);
        return;
    }
    // As a session's loop takes a key typed into a window (`Spatiand::typed`).
    state.typed();
    for (key_state, time) in [(KeyState::Pressed, 300u32), (KeyState::Released, 360)] {
        keyboard.input::<(), _>(
            state,
            Keycode::new(code + 8),
            key_state,
            SERIAL_COUNTER.next_serial(),
            time,
            |_, _, _| FilterResult::Forward,
        );
    }
}

/// Do what the close button does to the first window, without a title bar or a finger.
///
/// Through [`Spatiand::close_window`], which is all the button does once its hit test has
/// passed -- and the hit test is geometry, already tested as geometry in `pointer`. What could
/// not be tested was the half after it: whether the application hears the request at all. For
/// an X11 window it did not, and nothing short of a headset could show that.
fn close_the_window(state: &Spatiand, windows: &[crate::scene::WindowQuad]) {
    let Some(window) = chosen_window(state, windows) else {
        log::warn!("asked to close a window with no window to close");
        return;
    };
    log::info!("asking {:?} to close", state.display_title(&window.window));
    state.close_window(&window.window);
}

/// Press and release a mouse button on the first window.
///
/// Coordinates stay the window's own even when a menu is open, because a menu here *is* drawn
/// on the window's surface -- so a menu item is addressed the same way a toolbar button is.
///
/// Deliberately *not* routed through the ray caster. There is no head, no pad and no aim here;
/// what is being tested is what a client does when the pointer arrives, and going through the
/// 3D pointer would be testing the ray maths instead. These are the same events it ends up
/// sending: enter, motion in surface pixels, press, release.
/// The window the harness acts on: the one opened first, or with `SPATIAND_WINDOW=<text>` the first opened whose
/// title is that text, else contains it — so one of several remote windows can be clicked and photographed, and
/// SpatiPal's, which is called by its pal's name, "Spati", beside a SpatiQuill. `=<text>` is that title alone.
fn chosen_window<'a>(
    state: &Spatiand,
    windows: &'a [crate::scene::WindowQuad],
) -> Option<&'a crate::scene::WindowQuad> {
    // "The first" is the one opened first, not the first in the list: the list is back to
    // front, and every step that focuses the window it acts on raises it to the end -- so with
    // two windows each step went to the other one, and the picture was of whichever came up.
    let opened = |w: &&crate::scene::WindowQuad| state.layout.id_of(&w.window).unwrap_or(usize::MAX);
    match std::env::var("SPATIAND_WINDOW") {
        Ok(wanted) => {
            let wanted = wanted.to_lowercase();
            let (alone, wanted) = wanted.strip_prefix('=').map_or((false, wanted.as_str()), |w| (true, w));
            let titled = |is: fn(&str, &str) -> bool| {
                windows.iter().filter(|w| state.title_of(&w.window).is_some_and(|t| is(&t.to_lowercase(), wanted))).min_by_key(opened)
            };
            titled(|t, wanted| t == wanted).or_else(|| if alone { None } else { titled(|t, wanted| t.contains(wanted)) })
        }
        Err(_) => windows.iter().min_by_key(opened),
    }
}

fn click_on_the_window(
    state: &mut Spatiand,
    windows: &[crate::scene::WindowQuad],
    at: (f64, f64),
    chosen: Option<u32>,
) {
    use smithay::input::pointer::{ButtonEvent, MotionEvent};
    use smithay::utils::{Point, SERIAL_COUNTER};

    let Some(window) = chosen_window(state, windows) else {
        log::warn!("asked for a click with no window to click on");
        return;
    };
    let button = chosen.unwrap_or(match std::env::var("SPATIAND_CLICK_BUTTON").as_deref() {
        Ok("right") => crate::pointer::BTN_RIGHT,
        Ok("middle") => crate::pointer::BTN_MIDDLE,
        _ => crate::pointer::BTN_LEFT,
    });
    let location = Point::from((at.0 * window.pixels.0 as f64, at.1 * window.pixels.1 as f64));
    log::info!(
        "clicking button {button:#x} at {:.0},{:.0} of {}x{}",
        location.x,
        location.y,
        window.pixels.0,
        window.pixels.1
    );
    let Some(pointer) = state.seat.get_pointer() else {
        return;
    };
    let surface = window.surface.clone();
    // Keyboard focus as well as pointer focus: several toolkits open a menu from the focused
    // widget rather than from what is under the cursor.
    let window = window.window.clone();
    state.focus_window(&window);

    // The second element is the surface's ORIGIN, not the position within it -- smithay sends
    // the client `location - origin`. Our space is one surface at a time, so it is zero.
    pointer.motion(
        state,
        Some((surface, Point::from((0.0, 0.0)))),
        &MotionEvent {
            location,
            serial: SERIAL_COUNTER.next_serial(),
            time: 100,
        },
    );
    pointer.frame(state);
    for (pressed, time) in [(true, 110u32), (false, 190u32)] {
        pointer.button(
            state,
            &ButtonEvent {
                button,
                state: if pressed {
                    smithay::backend::input::ButtonState::Pressed
                } else {
                    smithay::backend::input::ButtonState::Released
                },
                serial: SERIAL_COUNTER.next_serial(),
                time,
            },
        );
        pointer.frame(state);
    }
}

/// The left pad's scroll over the chosen window at `at` (fractions across it): the pointer put
/// there, twenty finger-source steps adding up to `dy`, then `axis_stop` if `stop` -- exactly
/// what `Pointers::scroll` and `scroll_fling` send, so a window hears it as it hears a Deck's pad.
fn swipe_on_the_window(state: &mut Spatiand, windows: &[crate::scene::WindowQuad], at: (f64, f64), dy: f64, stop: bool) {
    use smithay::backend::input::{Axis, AxisSource};
    use smithay::input::pointer::{AxisFrame, MotionEvent};
    use smithay::utils::{Point, SERIAL_COUNTER};

    let Some(window) = chosen_window(state, windows) else {
        log::warn!("asked for a swipe with no window to swipe on");
        return;
    };
    let Some(pointer) = state.seat.get_pointer() else {
        return;
    };
    let location = Point::from((at.0 * window.pixels.0 as f64, at.1 * window.pixels.1 as f64));
    log::info!("swiping {dy} at {:.0},{:.0} of {}x{}{}", location.x, location.y, window.pixels.0, window.pixels.1, if stop { "" } else { ", no axis_stop" });
    let surface = window.surface.clone();
    let window = window.window.clone();
    state.focus_window(&window);
    pointer.motion(
        state,
        Some((surface, Point::from((0.0, 0.0)))),
        &MotionEvent { location, serial: SERIAL_COUNTER.next_serial(), time: 100 },
    );
    pointer.frame(state);
    for n in 0..20u32 {
        let frame = AxisFrame::new(110 + n * 8).source(AxisSource::Finger).value(Axis::Vertical, dy / 20.0);
        pointer.axis(state, frame);
        pointer.frame(state);
    }
    if stop {
        pointer.axis(state, AxisFrame::new(280).source(AxisSource::Finger).stop(Axis::Vertical));
        pointer.frame(state);
    }
}

/// One step of `SPATIAND_STEPS`, a script run in order once the client has drawn: steps are
/// separated by `;`, each `what:arguments`, and each is given half a second to be answered.
///
/// ```text
/// click:u,v  rclick:u,v  back:u,v  forward:u,v  move:u,v  down:u,v  up:u,v  press  release  drag:u,v,u,v
/// scroll:dx,dy  thumbs:dy,seconds,hover[,stop]  fingers:dx,dy,seconds  axisstop  pinch:1.5  key:28  key:ctrl+shift+20  keydown:42  keyup:42  type:hello world  wait:2  pace:0.1  dump:/tmp/a.png  window:<title>
/// roomup  notice  dictate:/tmp/said.wav  pad:3,1  clipboard  key:rctrl+46
/// figure:-0.2,-0.4  figure:0.1,0.7,0.8,0.1  figureback  roommenu:1  roommenu:0  wheel:0,120  glasses:0
/// control:quick  control:a  command:launcher  command:keyboard  head:90,0  view:/tmp/v.png
/// roomaim:0.5,0.6  roomkey:t  roombubble:0  roomclick  hudrow:Take a screenshot
/// ```
///
/// **The room's own side of a session** -- its menus, the on-screen keyboard, where the head
/// looks, the room's pointer on them -- is driven by the steps through the functions every room
/// loop calls, kept as a session keeps it from one step to the next ([`Session`]), and done once
/// a turn of the steps' pump as a loop does it once a frame: what the shell says handled (a menu
/// pinned where the head looks as it opens, `Scene::anchor_menu`, or let go of), the scene shown
/// the shell (`Scene::sync_apps`, which lets go of a menu that closed without a word), the pointer
/// told whether a menu has it (`PointerState::menu`). Each logs what it did (`control: ...`,
/// `menu: ...`, `roomclick: ...`).
///
/// `control:<button>` is a controller's button as every loop maps it (`input_map::intent_for`):
/// `quick` (the `⋯` button, the launcher), `steam` (the settings), `a`, `b`, `x`, `y`, `up`,
/// `down`, `left`, `right`. `command:<action>` is a layout's Spatiand action from the table every
/// loop has (`controls::command_effect`) -- what a Mac's gesture or key is bound to: `launcher`,
/// `hud`, `keyboard` (the on-screen keyboard up or away), `switcher`, `recentre`, ... An
/// application chosen in the launcher is logged (`menu: the launcher starts ...`), not started.
///
/// `hudrow:<label>` walks the settings' cursor to the row that says that, with the D-pad's down
/// and up as a buddy does (`control:a` then chooses it); it logs where the cursor is.
///
/// `head:yaw[,pitch]` turns the head to look `yaw` degrees round to the left and `pitch` down, as
/// `SPATIAND_SNAPSHOT_YAW` and `_PITCH` do for the whole run: a menu opened after it opens there.
/// `view:/tmp/v.png` writes the room as the left eye sees it then, the same picture the run ends
/// with -- windows, the keyboard, an open menu and the room's pointer on it -- and logs where an
/// open menu's middle is in it (`view: ... its middle at 0.500, 0.500 of the view`).
///
/// `roomaim:u,v` aims the room's pointer through `u,v` of the view (fractions from its top left),
/// as a thumb on a pad or a trackpad aims it; `roomkey:t` at the middle of that key of the
/// on-screen keyboard (its label: `t`, `shift`, `back`, `enter`, `esc`, `space`), and
/// `roombubble:n` at the middle of the launcher's bubble `n`, where each is drawn now. Aimed, it
/// is moved as a loop moves it: with a menu of the room's open, onto the menu -- the bubble or
/// row under it is the one chosen, and while the launcher is open the keyboard is asked first
/// (`input_map::keyboard_takes_pointer`, a bubble drawn over it before it: `Scene::menu_pointed`)
/// -- and with none, onto a window (`PointerState::motion`).
/// It stays aimed the same way relative to the head as the head turns, as a thumb resting on a pad
/// does. `roomclick` is the pad's click, a trackpad's or R2 where it is: a key of the keyboard
/// under the launcher (`input_map::press_keyboard_in_launcher`), a bubble or a row (A), the
/// launcher's sky (B), or a window's left button. Each logs what the pointer is on, and what the
/// launcher shows after (`roomclick: ... the launcher's filter is "t"`).
///
/// `roommenu:1` puts the room's own pointer on the chosen window where the pointer last was (a
/// ray, as a session's) and then opens a menu of the room's over it -- the settings, as `STEAM`
/// opens them -- and the pointer is told as every room loop tells it (`PointerState::menu`);
/// `roommenu:0` closes it. `wheel:dx,dy` is a scroll as those loops send one (`dy` 15 a notch, a
/// wheel turned down above zero): with a menu of the room's open it moves the menu a row for each
/// notch and a half, as the Mac's and the Beam Pro's loop has a wheel or a trackpad's two fingers
/// do (`input_map::wheel_in_menu`), and through the same pointer it goes to the window the pointer
/// is on, and to none while the menu is open. Each logs what has the pointer (`roommenu: ...`,
/// `wheel: ...`).
///
/// `glasses:0` and `glasses:1` are the glasses taken off this device and put on, as every loop
/// notices it and tells its hosts (`Remotes::glasses`). They are on to begin with, and off with no
/// room drawn (`SPATIAND_SNAPSHOT_NO_ROOM`). What is drawn is the same either way.
///
/// `clipboard` reads the room's clipboard as a pasting window would and logs it
/// (`clipboard: held ...`, then `clipboard: text ...`), as the control socket's `clipboard`
/// does. A key's modifiers are `ctrl` (the left Control), `rctrl` (the right Control, which is
/// what a Mac's Command reaches the room's clients as), `shift`, `alt` and `logo`.
///
/// `pad:fingers,deep` is a trackpad's press, deep or not, through the room's controls and the
/// window's application's layout: see [`pad_press`].
///
/// `roomup` takes the pointer off every window and lets go of the left button there, on the room:
/// how a drag is dropped onto nothing (an application's `.spatiapp` is offered for installing so).
/// `notice` presses the notice card under the status bar.
///
/// `dictate` presses the keyboard's mic key with a WAV file as the microphone
/// (`SPATIAND_LISTEN_WAV`), lets it play, presses the key again and waits for what was said to
/// be typed into the chosen window -- or, for a terminal, to wait on the card for `notice`.
///
/// Positions are fractions across the chosen window; `scroll` is in pixels where the pointer
/// last was; `key` is an evdev code with modifiers held; `type` is text, on the US keyboard's keys and what they lack as text (`typed_text`); `dump`
/// writes the window's own picture, as `SPATIAND_DUMP_WINDOW` does, then and there -- so one
/// run can photograph every screen it passes through. `window` chooses which window the
/// steps after it act on, by a part of its title.
#[derive(Debug, Clone, PartialEq)]
enum Scripted {
    Click(f64, f64, u32),
    Move(f64, f64),
    Down(f64, f64),
    Up(f64, f64),
    /// `press` / `release`: the left button pressed or let go of where the pointer is, with no
    /// motion before it -- every other pointer step moves to its place first, so a click straight
    /// after something that changed a window's idea of where its pointer is (a tab dropped on
    /// its bar, the pointer come into it) could not be made.
    Button(bool),
    Drag(f64, f64, f64, f64),
    /// `shaky:u,v,degrees,clicks`: clicks as a buddy makes them, through the room's own
    /// pointer (a ray, [`crate::pointer::PointerState`]) rather than straight to the client:
    /// the aim trembling up to `degrees` about the place all the while, the button down for
    /// eight frames and up for eight. What shows a click staying a click; see
    /// `pointer::press_hold`.
    Shaky(f64, f64, f64, u32),
    Scroll(f64, f64),
    /// `thumbs:dy,seconds,hover`: the left pad as a session sends it, a scroll every frame and
    /// its end a quarter of a second after the last; `hover` 1 has a right thumb resting on its
    /// pad all the while, which moves the pointer a little every frame.
    /// `thumbs:dy,seconds,hover,0`: the same with no end (`axis_stop`) after it -- what the Mac
    /// room's trackpad gives a client for an up-and-down scroll; `axisstop` ends it later.
    Thumbs(f64, f64, bool, bool),
    /// `fingers:dx,dy,seconds`: two fingers on a trackpad, as the Mac's give the room: across and
    /// down together, a part every frame, and their end after. A swipe that is mostly down still
    /// has some across in it. Kept to the way it began as the Mac's room keeps it
    /// (`spatiand_input::Rails`); `fingers:dx,dy,seconds,0` sends both as they come.
    Fingers(f64, f64, f64, bool),
    /// `axisstop`: the finger's end of a scroll, `axis_stop` alone, where the pointer is.
    AxisStop,
    /// Two fingers spreading by this factor over the chosen window, as the room hands a pinch:
    /// in Spatiand's own terms to a window that zooms itself, and as the standard pinch to any
    /// other (`zwp_pointer_gestures_v1`, which Chromium zooms its page by) and to a page shown
    /// in a place of the window, when the pointer is on that (`crate::xr::tell_window_pinch`).
    /// `pinch:scale,0` keeps the fingers on and moving, as on a trackpad: the standard pinch is
    /// begun and spread to `scale` over two seconds, then on by a twentieth a second, as fingers
    /// that keep moving a little: a step every frame through the steps after it, until
    /// `pinchend` lifts them -- the room photographed meanwhile (`HELD_PINCH`).
    Pinch(f64, bool),
    PinchEnd,
    Key(Vec<u32>, u32),
    /// A key held down, or let go: `keydown:42` holds Shift for the clicks after it.
    Hold(u32, bool),
    /// `size:1400,900`: the window asked to be that size, as a drag of its corner would.
    Size(i32, i32),
    Type(String),
    Wait(f32),
    /// `pace:seconds`: each step after it given that long to be answered, not half a second.
    /// For what must follow at once -- a tab let go of off one window and the pointer coming
    /// into another, which the window waits for only so long (`ui::TabFlight`).
    Pace(f32),
    Dump(String),
    Window(String),
    RoomUp,
    Notice,
    Dictate(String),
    /// The window (`SPATIAND_WINDOW`'s, or the first) asked what it shows, as dictation and the
    /// assistant ask it (`xr::ask_description`); its answer logged as `describe: said ...`.
    Describe,
    /// `pad:fingers,deep`: a trackpad's press, as a Mac's trackpad gives it to the room. See
    /// [`pad_press`].
    Pad(u8, bool),
    /// The room's clipboard, read and logged.
    Clipboard,
    /// `resize:w0,h0,w1,h1,seconds`: the window asked for a new size on every frame, from the
    /// first to the second over that time, as the room's edge drag asks for it.
    Resize(f64, f64, f64, f64, f64),
    /// `figure:du,dv`: the assistant's figure pressed where it stands, dragged that far across
    /// and down the view (fractions of it) and let go -- through the room's own calls, as each
    /// backend makes them (`Scene::avatar_hit`, `avatar_press`, `avatar_drag`, `avatar_let_go`),
    /// and kept in `prefs.toml` as a session keeps it. `figure:u0,v0,u1,v1` from one place in the
    /// view to another (fractions from its top left). See [`figure_step`].
    Figure { from: Option<(f64, f64)>, by: (f64, f64) },
    /// `figureback`: a double press on the figure where it stands, which puts it back.
    FigureBack,
    /// `roommenu:1` / `roommenu:0`: a menu of the room's own opened over the chosen window with
    /// the room's pointer on it, or closed again. See [`Session::room_menu`].
    RoomMenu(bool),
    /// `wheel:dx,dy`: a scroll as a session's loop takes it: an open menu turned, and through
    /// the room's pointer to a window. See [`Session::wheel`].
    Wheel(f64, f64),
    /// `glasses:1` / `glasses:0`: the glasses put on this device or taken off.
    Glasses(bool),
    /// `control:<button>`: a controller's button, as every loop maps it. See [`Session::control`].
    Control(spatiand_input::Control),
    /// `command:<action>`: a layout's Spatiand action. See [`Session::command`].
    Command(spatiand_mapper::output::Command),
    /// `head:yaw[,pitch]`: where the head looks from now on, degrees round to the left and down.
    Head(f64, f64),
    /// `view:<path>`: the room as the left eye sees it now. See [`Session::view`].
    View(String),
    /// `rview:<path>`: the same, as the right eye sees it.
    RightView(String),
    /// `roomaim:u,v`, `roomkey:<label>`, `roombubble:<n>`: the room's pointer aimed. See
    /// [`Session::aim`].
    RoomAim(Aimed),
    /// `roomclick`: the pointer's press where it is aimed. See [`Session::point`].
    RoomClick,
    /// `roomrclick`: the secondary button there. See [`Session::secondary`].
    RoomRClick,
    /// `hudrow:<label>`: the settings' cursor walked to that row. See [`Session::hud_row`].
    HudRow(String),
    /// `raydown:u,v`, `raymove:u,v`, `rayup:u,v`: the room's own pointer aimed by a ray at `u,v`
    /// of the chosen window -- fractions of it, in its own plane, so below 0 or beyond 1 is that
    /// far past its edge -- and its left button pressed, nothing, or let go of there. Through
    /// `PointerState::motion` and `button`, as a session's loop sends them: what a window hears
    /// while a button is held on it is what the room makes of the ray, wherever it has gone --
    /// onto another window, between windows -- where `down`/`move`/`up` tell the chosen window
    /// directly. The pointer is the one `roommenu` and `wheel` use, kept from step to step.
    /// See [`ray_step`].
    Ray(f64, f64, Option<bool>),
    /// `clickat:<path>`: `click:` at the `u,v` the file holds when the step is reached -- written
    /// meanwhile by whatever found where to press (a rig's DevTools driver finding a page's
    /// button), so that the press is the window system's, as a buddy's is, and not a script's.
    ClickAt(String),
    /// `waitfor:<path>`: nothing done, until the file is there -- made by a rig when what the
    /// next step is to follow has happened (an answer kept, say) -- or [`WAITED_FOR`] has gone by.
    /// A wait long enough on an idle machine was too short on a busy one: a request typed before
    /// the answer before it was finished stopped that answer (the rig's `addson`, 2026-12-23).
    WaitFor(String),
    /// `openlink:address`: a link opened in SpatiMesh as an application asks for one
    /// (`spatiand_xr_v1`, `open_link`), by the room's own code for it ([`crate::own::open_link`]):
    /// SpatiMesh is started, with the room's token to call a window with. Its answer is logged.
    OpenLink(String),
    /// `place:yaw` or `place:yaw,radius`: the chosen window put `yaw` degrees round from straight
    /// ahead, at `radius` metres or the distance a window opens at -- as a buddy moves one
    /// aside. Windows open in front of the buddy and push what they cover back, so here, with
    /// no head to turn, the second window covers the first until one is put aside.
    Place(f64, Option<f64>),
    /// `places`: every window's place in the room, from the room's own layout, logged as one
    /// line of JSON: `places: [{"title", "yaw", "pitch" (degrees), "radius", "width" (metres),
    /// "hidden", "room"}]`.
    Places,
    /// `drawn`: how many new pictures each window has drawn since the last `drawn` (since it
    /// came, the first time), and in how many seconds, from the room's own count of a surface's
    /// pictures -- what a window put away still draws, and how many pictures a second reach the
    /// room from the one that is the room -- logged as one line of JSON: `drawn: [{"title",
    /// "pictures", "seconds", "hidden", "away" (told `suspended`: `Spatiand::tell_away`),
    /// "room"}]`.
    Drawn,
}

/// The most a `waitfor:` step waits ([`Scripted::WaitFor`]).
const WAITED_FOR: std::time::Duration = std::time::Duration::from_secs(120);

fn scripted_steps() -> Vec<Scripted> {
    let Ok(raw) = std::env::var("SPATIAND_STEPS") else { return Vec::new() };
    let numbers = |text: &str| -> Vec<f64> { text.split(',').filter_map(|n| n.trim().parse().ok()).collect() };
    raw.split(';')
        .filter_map(|step| {
            let (what, rest) = step.trim().split_once(':').unwrap_or((step.trim(), ""));
            let n = numbers(rest);
            Some(match (what, n.as_slice()) {
                ("clickat", _) if !rest.is_empty() => Scripted::ClickAt(rest.to_string()),
                ("waitfor", _) if !rest.is_empty() => Scripted::WaitFor(rest.to_string()),
                ("openlink", _) if !rest.is_empty() => Scripted::OpenLink(rest.to_string()),
                ("click", [u, v]) => Scripted::Click(*u, *v, crate::pointer::BTN_LEFT),
                ("rclick", [u, v]) => Scripted::Click(*u, *v, crate::pointer::BTN_RIGHT),
                // A mouse's back and forward buttons, which both of the Deck's pads pressed and
                // swept sideways are.
                ("back", [u, v]) => Scripted::Click(*u, *v, crate::pointer::BTN_SIDE),
                ("forward", [u, v]) => Scripted::Click(*u, *v, crate::pointer::BTN_EXTRA),
                ("move", [u, v]) => Scripted::Move(*u, *v),
                ("down", [u, v]) => Scripted::Down(*u, *v),
                ("up", [u, v]) => Scripted::Up(*u, *v),
                ("press", []) => Scripted::Button(true),
                ("release", []) => Scripted::Button(false),
                ("drag", [a, b, c, d]) => Scripted::Drag(*a, *b, *c, *d),
                ("shaky", [u, v, degrees]) => Scripted::Shaky(*u, *v, *degrees, 1),
                ("shaky", [u, v, degrees, clicks]) => Scripted::Shaky(*u, *v, *degrees, *clicks as u32),
                ("scroll", [dx, dy]) => Scripted::Scroll(*dx, *dy),
                ("fingers", [dx, dy, seconds]) => Scripted::Fingers(*dx, *dy, *seconds, true),
                ("fingers", [dx, dy, seconds, rails]) => Scripted::Fingers(*dx, *dy, *seconds, *rails != 0.0),
                ("thumbs", [dy, seconds, hover]) => Scripted::Thumbs(*dy, *seconds, *hover != 0.0, true),
                ("thumbs", [dy, seconds, hover, stop]) => Scripted::Thumbs(*dy, *seconds, *hover != 0.0, *stop != 0.0),
                ("axisstop", []) => Scripted::AxisStop,
                ("pinch", [scale]) => Scripted::Pinch(*scale, true),
                ("pinch", [scale, ends]) => Scripted::Pinch(*scale, *ends != 0.0),
                ("pinchend", []) => Scripted::PinchEnd,
                ("wait", [seconds]) => Scripted::Wait(*seconds as f32),
                ("pace", [seconds]) => Scripted::Pace(*seconds as f32),
                ("size", [w, h]) => Scripted::Size(*w as i32, *h as i32),
                ("resize", [a, b, c, d, t]) => Scripted::Resize(*a, *b, *c, *d, *t),
                ("key", _) => {
                    let mut held = Vec::new();
                    let mut code = None;
                    for part in rest.split('+') {
                        match part.trim() {
                            "ctrl" => held.push(29),
                            "rctrl" => held.push(97),
                            "shift" => held.push(42),
                            "alt" => held.push(56),
                            "logo" | "super" => held.push(125),
                            number => code = number.parse().ok(),
                        }
                    }
                    // Said, as every other step that is not understood is: a key by name
                    // (`key:ctrl+a`, `key:enter`) was dropped without a word, and the picture
                    // taken as if it had been pressed.
                    let Some(code) = code else {
                        log::warn!("SPATIAND_STEPS: not understood: {step:?} (a key is its evdev number)");
                        return None;
                    };
                    Scripted::Key(held, code)
                }
                ("keydown", [code]) => Scripted::Hold(*code as u32, true),
                ("keyup", [code]) => Scripted::Hold(*code as u32, false),
                ("type", _) => Scripted::Type(rest.to_string()),
                ("dump", _) => Scripted::Dump(rest.to_string()),
                ("roomup", _) => Scripted::RoomUp,
                ("notice", _) => Scripted::Notice,
                ("dictate", _) => Scripted::Dictate(rest.to_string()),
                ("describe", _) => Scripted::Describe,
                ("clipboard", _) => Scripted::Clipboard,
                ("figure", [du, dv]) => Scripted::Figure { from: None, by: (*du, *dv) },
                ("figure", [u0, v0, u1, v1]) => Scripted::Figure { from: Some((*u0, *v0)), by: (u1 - u0, v1 - v0) },
                ("figureback", []) => Scripted::FigureBack,
                ("roommenu", [open]) => Scripted::RoomMenu(*open != 0.0),
                ("wheel", [dx, dy]) => Scripted::Wheel(*dx, *dy),
                ("glasses", [on]) => Scripted::Glasses(*on != 0.0),
                ("control", _) => {
                    // By the name the code gives it (`Quick`, `A`, `Up`), in any case.
                    let wanted = rest.trim();
                    match spatiand_input::Control::ALL.into_iter().find(|c| format!("{c:?}").eq_ignore_ascii_case(wanted)) {
                        Some(control) => Scripted::Control(control),
                        None => {
                            log::warn!("SPATIAND_STEPS: no button {wanted:?} (quick, steam, a, b, up, ...)");
                            return None;
                        }
                    }
                }
                ("command", _) => match serde_json::from_value(serde_json::Value::String(rest.trim().to_string())) {
                    Ok(command) => Scripted::Command(command),
                    Err(_) => {
                        log::warn!("SPATIAND_STEPS: no command {rest:?} (launcher, hud, keyboard, switcher, ...)");
                        return None;
                    }
                },
                ("head", [yaw]) => Scripted::Head(*yaw, 0.0),
                ("head", [yaw, pitch]) => Scripted::Head(*yaw, *pitch),
                ("view", _) => Scripted::View(rest.to_string()),
                ("rview", _) => Scripted::RightView(rest.to_string()),
                ("roomaim", [u, v]) => Scripted::RoomAim(Aimed::View(*u, *v)),
                ("roomkey", _) if !rest.is_empty() => Scripted::RoomAim(Aimed::Key(rest.to_string())),
                ("roombubble", [n]) => Scripted::RoomAim(Aimed::Bubble(*n as usize)),
                ("roombar", _) if !rest.is_empty() => Scripted::RoomAim(Aimed::Bar(rest.to_string())),
                ("roomrow", [n]) => Scripted::RoomAim(Aimed::WindowRow(*n as usize)),
                ("roomrclick", []) => Scripted::RoomRClick,
                ("roomclick", []) => Scripted::RoomClick,
                ("hudrow", _) if !rest.is_empty() => Scripted::HudRow(rest.trim().to_string()),
                ("raydown", [u, v]) => Scripted::Ray(*u, *v, Some(true)),
                ("raymove", [u, v]) => Scripted::Ray(*u, *v, None),
                ("rayup", [u, v]) => Scripted::Ray(*u, *v, Some(false)),
                ("place", [yaw]) => Scripted::Place(*yaw, None),
                ("place", [yaw, radius]) => Scripted::Place(*yaw, Some(*radius)),
                ("places", []) => Scripted::Places,
                ("drawn", []) => Scripted::Drawn,
                ("pad", [fingers, deep]) if (1.0..=5.0).contains(fingers) => Scripted::Pad(*fingers as u8, *deep != 0.0),
                ("window", _) => Scripted::Window(rest.to_string()),
                _ => {
                    log::warn!("SPATIAND_STEPS: not understood: {step:?}");
                    return None;
                }
            })
        })
        .collect()
}

/// The evdev code for a character on a US keyboard, and whether Shift is held for it.
fn us_key(c: char) -> Option<(u32, bool)> {
    const ROW_DIGITS: &str = "1234567890";
    const SHIFTED_DIGITS: &str = "!@#$%^&*()";
    const QWERTY: [(&str, u32); 3] = [("qwertyuiop", 16), ("asdfghjkl", 30), ("zxcvbnm", 44)];
    if let Some(i) = ROW_DIGITS.find(c) {
        return Some((2 + i as u32, false));
    }
    if let Some(i) = SHIFTED_DIGITS.find(c) {
        return Some((2 + i as u32, true));
    }
    let lower = c.to_ascii_lowercase();
    for (row, first) in QWERTY {
        if let Some(i) = row.find(lower) {
            return Some((first + i as u32, c.is_ascii_uppercase()));
        }
    }
    Some(match c {
        ' ' => (57, false),
        '\n' => (28, false),
        '\t' => (15, false),
        '-' => (12, false),
        '_' => (12, true),
        '=' => (13, false),
        '+' => (13, true),
        '[' => (26, false),
        '{' => (26, true),
        ']' => (27, false),
        '}' => (27, true),
        ';' => (39, false),
        ':' => (39, true),
        '\'' => (40, false),
        '"' => (40, true),
        '`' => (41, false),
        '~' => (41, true),
        '\\' => (43, false),
        '|' => (43, true),
        ',' => (51, false),
        '<' => (51, true),
        '.' => (52, false),
        '>' => (52, true),
        '/' => (53, false),
        '?' => (53, true),
        _ => return None,
    })
}

fn key_event(state: &mut Spatiand, code: u32, pressed: bool) {
    if crate::media_keys::key(state, code, pressed) {
        return;
    }
    // As a session's loop takes a real key: typed into a window (`Spatiand::typed`), and a spare
    // key of typed text means its own again.
    if pressed {
        state.typed();
    }
    let seat = state.seat.clone();
    crate::typed_text::real_key(&seat, state, code, pressed);
    use smithay::backend::input::KeyState;
    use smithay::input::keyboard::{FilterResult, Keycode};
    use smithay::utils::SERIAL_COUNTER;
    let Some(keyboard) = state.seat.get_keyboard() else { return };
    let key_state = if pressed { KeyState::Pressed } else { KeyState::Released };
    keyboard.input::<(), _>(state, Keycode::new(code + 8), key_state, SERIAL_COUNTER.next_serial(), 300, |_, _, _| FilterResult::Forward);
}

/// The standard pinch to whatever the pointer is on, spreading to `scale` in ten steps.
fn standard_pinch(state: &mut Spatiand, scale: f64) {
    use smithay::input::pointer::{GesturePinchBeginEvent, GesturePinchEndEvent, GesturePinchUpdateEvent};
    use smithay::utils::{Point, SERIAL_COUNTER};
    let Some(pointer) = state.seat.get_pointer() else { return };
    pointer.gesture_pinch_begin(state, &GesturePinchBeginEvent { serial: SERIAL_COUNTER.next_serial(), time: 100, fingers: 2 });
    for step in 1..=10 {
        let update = GesturePinchUpdateEvent { time: 100 + step * 14, delta: Point::from((0.0, 0.0)), scale: scale.powf(step as f64 / 10.0), rotation: 0.0 };
        pointer.gesture_pinch_update(state, &update);
    }
    pointer.gesture_pinch_end(state, &GesturePinchEndEvent { serial: SERIAL_COUNTER.next_serial(), time: 260, cancelled: false });
}

thread_local! {
    /// A pinch whose fingers are kept on (`pinch:scale,0`): how far it spreads in its first two
    /// seconds, and when it began. Its steps are sent every frame until `pinchend`.
    static HELD_PINCH: std::cell::Cell<Option<(f64, std::time::Instant)>> = const { std::cell::Cell::new(None) };
}

/// The held pinch's spread now, from its beginning: `by` in two seconds, then on by a twentieth
/// a second the way it went.
fn held_pinch_scale(by: f64, began: std::time::Instant) -> f64 {
    let seconds = began.elapsed().as_secs_f64();
    let on = if by >= 1.0 { 1.05f64 } else { 1.0 / 1.05 };
    by.powf((seconds / 2.0).min(1.0)) * on.powf((seconds - 2.0).max(0.0))
}

/// A step of the held pinch, as the room sends one every frame while the fingers move.
fn held_pinch_frame(state: &mut Spatiand) {
    use smithay::input::pointer::GesturePinchUpdateEvent;
    let Some((by, began)) = HELD_PINCH.with(|h| h.get()) else { return };
    let Some(pointer) = state.seat.get_pointer() else { return };
    let time = 100 + began.elapsed().as_millis() as u32;
    let update = GesturePinchUpdateEvent { time, delta: smithay::utils::Point::from((0.0, 0.0)), scale: held_pinch_scale(by, began), rotation: 0.0 };
    pointer.gesture_pinch_update(state, &update);
}

thread_local! {
    /// The room's pointer as a session keeps it, from one scripted step to the next: `roommenu`
    /// and `wheel` go through it.
    static SESSION_POINTER: std::cell::RefCell<crate::pointer::PointerState> = Default::default();
}

/// The title of the window the seat's pointer is on, if it is on one.
fn pointer_is_on(state: &Spatiand) -> Option<String> {
    use smithay::wayland::seat::WaylandFocus;
    let surface = state.seat.get_pointer()?.current_focus()?;
    let window = state.space.elements().find(|w| w.wl_surface().is_some_and(|s| *s == surface));
    Some(window.and_then(|w| state.title_of(w)).unwrap_or_else(|| "a surface that is no window's own".into()))
}

/// A ray from the middle of the room to `at` of the chosen window (fractions of it), found by
/// stepping towards the place, the window being curved -- as `shaky_clicks` finds its own.
fn ray_to_window(state: &Spatiand, windows: &[crate::scene::WindowQuad], at: (f64, f64)) -> Option<spatiand_render::Ray> {
    let window = chosen_window(state, windows)?;
    let wanted = (at.0 * window.pixels.0 as f64 + window.origin.0 as f64, at.1 * window.pixels.1 as f64 + window.origin.1 as f64);
    let ahead = window.placement.position().normalize();
    let right = ahead.cross(DVec3::Z).normalize();
    let up = right.cross(ahead);
    let ray = |by: (f64, f64)| spatiand_render::Ray { origin: DVec3::ZERO, direction: (ahead + right * by.0.tan() - up * by.1.tan()).normalize() };
    let per_pixel = window.placement.width / window.pixels.0.max(1) as f64 / window.placement.radius.max(0.1);
    let mut by = (0.0, 0.0);
    for _ in 0..12 {
        let aim = crate::pointer::aim(ray(by), windows);
        let now = aim.hit.and_then(|(index, hit)| {
            let quad = windows.get(index)?;
            let p = crate::pointer::surface_position(&hit, quad.pixels, &quad.placement)?;
            Some((p.x + quad.origin.0 as f64, p.y + quad.origin.1 as f64))
        });
        let Some(now) = now else { break };
        by = (by.0 + (wanted.0 - now.0) * per_pixel, by.1 + (wanted.1 - now.1) * per_pixel);
    }
    Some(ray(by))
}

/// Where a step aims the room's pointer: through a place in the view, at a key of the on-screen
/// keyboard by its label, or at a bubble of the launcher by its index.
#[derive(Debug, Clone, PartialEq)]
enum Aimed {
    View(f64, f64),
    Key(String),
    Bubble(usize),
    /// A part of the chosen window's bar, by name: `more` (the `⋯`), `mark`, `mute`, `close`,
    /// `title` (the middle of the bar), and `oldpin` and `oldmute`, where the pin and the
    /// speaker were when the bar had four buttons.
    Bar(String),
    /// A row of the window's own menu that is open, by its number.
    WindowRow(usize),
}

/// What a step of the room's own side works with, lent by [`run`] for the step.
struct Room<'a> {
    state: &'a mut Spatiand,
    windows: &'a mut Vec<crate::scene::WindowQuad>,
    shell: &'a mut Shell,
    scene: &'a mut Scene,
    keyboard: &'a mut spatiand_shell::Keyboard,
    renderer: &'a mut GlesRenderer,
    text: &'a mut TextRenderer,
}

/// The room's own side of a session as the steps keep it from one to the next: where the head
/// looks, what a press chose, the keys the pointer is on and struck, the wheel's turn short of a
/// row -- each what a session's loop keeps from one frame to the next. Everything done with it
/// goes through the functions every room loop calls; see [`scripted_steps`].
struct Session {
    /// Where the head looks: degrees round to the left, and down.
    yaw: f64,
    pitch: f64,
    stereo: StereoConfig,
    /// The way the room's pointer is aimed, relative to the head -- as a thumb resting on a pad
    /// aims it, turning with the head -- once a step has aimed it.
    aimed: Option<DVec3>,
    /// What a press chose, said at the next turn, as a loop's `pointed_events`.
    pointed: Vec<spatiand_shell::ShellEvent>,
    /// The key of the keyboard the pointer is over, and keys struck a moment ago.
    hover: Vec<&'static spatiand_shell::keyboard::Key>,
    struck: Vec<(&'static spatiand_shell::keyboard::Key, std::time::Instant)>,
    /// The wheel's turn short of a row (`input_map::wheel_in_menu`).
    menu_wheel: f32,
    /// The keyboard brought up by a menu that asks for text, to be put away after.
    keyboard_for_shell: bool,
    /// Pictures asked for -- the settings' row, a layout's command -- waiting for their frame,
    /// as every room loop keeps them (`crate::shot`).
    shots: crate::shot::Shots,
    /// Windows' own menus: what their rows owe the loop (`crate::window_menu`), the window on
    /// the device's screen -- which this room has only in name, when
    /// `SPATIAND_SNAPSHOT_SCREEN` says it has one -- and the recording of one window.
    tools: crate::window_menu::Tools,
    on_screen: Option<smithay::desktop::Window>,
    #[cfg(target_os = "linux")]
    window_recorder: Option<(crate::record::Recorder, crate::window_menu::Canvas, crate::audio::Audio)>,
    started: std::time::Instant,
}

/// How long a struck key is drawn down, as in the loops.
const PRESS_SHOWN: std::time::Duration = std::time::Duration::from_millis(130);

impl Session {
    fn new(yaw: f64, pitch: f64, stereo: StereoConfig) -> Self {
        let head = DQuat::from_axis_angle(DVec3::Z, yaw.to_radians()) * DQuat::from_axis_angle(DVec3::Y, pitch.to_radians());
        SNAPSHOT_HEAD.with(|h| h.set((head, stereo)));
        Session {
            yaw,
            pitch,
            stereo,
            aimed: None,
            pointed: Vec::new(),
            hover: Vec::new(),
            struck: Vec::new(),
            menu_wheel: 0.0,
            keyboard_for_shell: false,
            shots: crate::shot::Shots::default(),
            tools: crate::window_menu::Tools::default(),
            on_screen: None,
            #[cfg(target_os = "linux")]
            window_recorder: None,
            started: std::time::Instant::now(),
        }
    }

    /// The head, as `SPATIAND_SNAPSHOT_YAW` and `_PITCH` make it: yaw about up, then pitch.
    fn head(&self) -> DQuat {
        DQuat::from_axis_angle(DVec3::Z, self.yaw.to_radians()) * DQuat::from_axis_angle(DVec3::Y, self.pitch.to_radians())
    }

    fn fov(&self) -> (f64, f64) {
        (self.stereo.h_fov_deg, self.stereo.v_fov_deg())
    }

    /// The milliseconds a loop stamps its events with; after `ray_step`'s and `roommenu`'s
    /// fixed ones, so time only goes on.
    fn time_ms(&self) -> u32 {
        200_000 + self.started.elapsed().as_millis() as u32
    }

    /// The room's pointer now: from between the eyes, as the loops cast it, the way it is aimed.
    fn ray(&self) -> Option<spatiand_render::Ray> {
        let head = self.head();
        self.aimed.map(|local| spatiand_render::Ray { origin: crate::scene::eye_centre(head, &self.stereo), direction: (head * local).normalize() })
    }

    /// One turn of a session's loop, for the parts the steps drive: what a press chose said to
    /// the room, the keyboard for a menu that asks for text, the scene shown the shell -- which
    /// lets go of a menu that closed without a word (`Scene::sync_apps`, `MenuAnchor::follow`) --
    /// and the pointer told whether a menu has it (`PointerState::menu`).
    fn frame(&mut self, room: &mut Room) -> Result<(), String> {
        for event in std::mem::take(&mut self.pointed) {
            self.said(event, room);
        }
        if let Some(event) = crate::window_menu::gone_with_its_window(room.state, room.shell) {
            self.said(event, room);
        }
        if room.shell.wants_text() && !room.keyboard.open {
            room.keyboard.open = true;
            self.keyboard_for_shell = true;
        } else if !room.shell.wants_text() && self.keyboard_for_shell {
            room.keyboard.open = false;
            self.keyboard_for_shell = false;
        }
        let ppd = TextRenderer::px_per_degree(self.stereo.per_eye.0, self.stereo.h_fov_deg);
        if room.keyboard.open {
            room.scene.sync_keyboard(room.renderer, room.text, room.keyboard, ppd)?;
        }
        room.scene.sync_apps(room.renderer, room.text, room.shell, room.keyboard.open, ppd)?;
        room.scene.set_compact_card(false);
        let model = crate::menu::model(room.shell);
        room.scene.sync_menu(room.renderer, room.text, model.as_ref(), ppd, self.fov())?;
        let time = self.time_ms();
        // The room, when an application is drawing it, as every room loop tells the pointer each
        // frame (`pointer::room`): a ray that meets no window lands in it, so a press there is the
        // application's -- a WebXR page's select, a game's trigger.
        let room_now = crate::pointer::room(room.state, self.head(), crate::pose::eye_fovs(&self.stereo)[0]);
        SESSION_POINTER.with(|p| p.borrow_mut().set_room(room_now));
        SESSION_POINTER.with(|p| p.borrow_mut().menu(room.state, room.shell.menu_is_open(), room.windows, time));
        self.struck.retain(|(_, at)| at.elapsed() < PRESS_SHOWN);
        self.window_tools(room);
        // The view, while the assistant waits for it (`crate::assist`): the left eye as this
        // room draws it, as a session reads its frame back. Between a script's steps no frame
        // is drawn, so it is drawn for it here -- with nothing in it the assistant may not see
        // (`assist::view_allowed`).
        let sight = crate::assist::Sight { orientation: self.head(), stereo: self.stereo };
        if crate::assist::view_wanted() && crate::assist::view_allowed(room.state, Some(&*room.shell), room.windows, Some(&sight)) {
            let pixels = self.picture(room, true).map_err(|e| e.to_string())?;
            crate::assist::view_read(pixels, self.stereo.per_eye.0, self.stereo.per_eye.1, false);
        }
        // A picture owed, and this the turn it is taken on: as every room loop asks of the
        // frame it is about to draw (`crate::shot`). The left eye, where a session's is both.
        if let Some(take) = self.shots.due(room.shell, room.scene.is_dismissing()) {
            let pixels = self.picture(room, !take.bare).map_err(|e| e.to_string())?;
            let (w, h) = self.stereo.per_eye;
            let dir = crate::shot::folder();
            let path = dir.join(format!("spatiand-{}.png", crate::shot::stamp()));
            let saved = std::fs::create_dir_all(&dir).map_err(|e| e.to_string()).and_then(|()| image::save_buffer(&path, &pixels, w, h, image::ColorType::Rgba8).map_err(|e| e.to_string()));
            match saved {
                Ok(()) => {
                    log::info!("screenshot saved to {} ({}the pointer; the shell in {:?})", path.display(), if take.bare { "without " } else { "with " }, room.shell.mode());
                    if take.bare {
                        crate::shot::shutter(false);
                    }
                }
                Err(e) => log::warn!("could not save a screenshot: {e}"),
            }
        }
        Ok(())
    }

    /// Windows' own menus, as every room loop turns them once a frame: each window's mark lit, a
    /// recording of one window started, fed and stopped, the window on the screen changed, and
    /// a picture owed of a window taken once its menu has gone (`crate::window_menu`).
    fn window_tools(&mut self, room: &mut Room) {
        self.tools.mark(room.windows, room.shell, self.on_screen.as_ref());
        #[cfg(target_os = "linux")]
        {
            let gone = self.tools.recording.as_ref().is_some_and(|window| !room.windows.iter().any(|w| &w.window == window));
            let failed = self.window_recorder.as_ref().and_then(|(r, _, _)| r.failed());
            let asked = self.tools.record.take();
            if gone || failed.is_some() || asked.is_some() {
                let was = self.tools.recording.take();
                if let Some((r, canvas, audio)) = self.window_recorder.take() {
                    r.stop(&audio);
                    let _ = room.renderer.with_context(|gl| unsafe { canvas.destroy(gl) });
                    log::info!("window: the recording of a window stopped{}", failed.map(|why| format!(" by itself: {why}")).unwrap_or_default());
                }
                if let Some(quad) = asked.filter(|window| was.as_ref() != Some(window)).and_then(|window| room.windows.iter().find(|w| w.window == window)) {
                    let size = crate::window_menu::recording_size(quad);
                    // No sound is placed in this room, so no window has a sink of its own: the
                    // track is there, and silent -- unless `SPATIAND_SNAPSHOT_WINDOW_SINK` names
                    // a sink to take for the window's, as a session takes its application's.
                    let sink = std::env::var("SPATIAND_SNAPSHOT_WINDOW_SINK").ok();
                    let audio = crate::audio::Audio::new(false, spatiand_audio::Directness::default());
                    let canvas = room
                        .renderer
                        .with_context(|gl| unsafe {
                            let canvas = crate::window_menu::Canvas::new(gl, size);
                            gl.BindFramebuffer(ffi::FRAMEBUFFER, 0);
                            canvas
                        })
                        .map_err(|e| e.to_string())
                        .and_then(|canvas| canvas);
                    match canvas.and_then(|canvas| crate::record::Recorder::start_window(size, &audio, sink).map(|r| (r, canvas))) {
                        Ok((r, canvas)) => {
                            log::info!("window: recording {:?} alone, {}x{}", room.state.title_of(&quad.window), size.0, size.1);
                            self.tools.recording = Some(quad.window.clone());
                            self.window_recorder = Some((r, canvas, audio));
                        }
                        Err(e) => log::warn!("window: could not start recording a window: {e}"),
                    }
                }
            }
            if let Some((r, canvas, _)) = self.window_recorder.as_mut() {
                if let Some(quad) = self.tools.recording.as_ref().and_then(|window| room.windows.iter().find(|w| &w.window == window)) {
                    let _ = room.renderer.with_context(|gl| unsafe { canvas.draw(gl, room.scene, quad, true) });
                    r.frame(room.renderer, canvas.fbo);
                }
            }
        }
        #[cfg(not(target_os = "linux"))]
        if self.tools.record.take().is_some() {
            log::info!("window: a recording of a window is asked for (not made in this room here)");
        }
        if let Some(window) = self.tools.screen.take() {
            self.on_screen = crate::window_menu::screen_after(self.on_screen.take(), window);
            log::info!("window: on the device's screen is {:?}", self.on_screen.as_ref().and_then(|w| room.state.title_of(w)));
        }
        if self.on_screen.as_ref().is_some_and(|window| !room.windows.iter().any(|w| &w.window == window)) {
            self.on_screen = None;
        }
        self.tools.mark(room.windows, room.shell, self.on_screen.as_ref());
        if let Some(window) = self.tools.shot_due(room.shell, room.scene.is_dismissing()) {
            match room.windows.iter().find(|w| w.window == window) {
                Some(quad) => match crate::window_menu::take_picture(room.renderer, room.scene, quad) {
                    Ok(()) => crate::shot::shutter(false),
                    Err(e) => log::warn!("could not save a window's screenshot: {e}"),
                },
                None => log::warn!("the window a picture was asked of has gone"),
            }
        }
    }

    /// Open `window`'s own menu, as its `⋯` and a secondary press on its bar do.
    fn open_window_menu(&mut self, window: &smithay::desktop::Window, room: &mut Room) {
        log::info!("window: the menu of {:?} is asked for", room.state.title_of(window));
        if let Some(event) = self.tools.open(room.state, room.shell, window, self.on_screen.as_ref()) {
            self.said(event, room);
        }
    }

    /// What the shell says, as every room loop takes it: a menu opening is pinned where the head
    /// looks (`Scene::anchor_menu`), and one closing is let go of. What was chosen is logged,
    /// not done: the snapshot room starts nothing.
    fn said(&mut self, event: spatiand_shell::ShellEvent, room: &mut Room) {
        use spatiand_shell::{HudAction, Mode, ShellEvent};
        match event {
            ShellEvent::ModeChanged(mode) => {
                if mode == Mode::Launcher {
                    crate::own::adopt(room.shell);
                }
                if mode == Mode::World {
                    room.scene.forget_anchor();
                } else {
                    room.scene.anchor_menu(mode, self.head());
                }
                log::info!("menu: the shell is in {mode:?}, the head at yaw {}, pitch {}", self.yaw, self.pitch);
            }
            ShellEvent::Hud(HudAction::ToggleKeyboard) => {
                room.keyboard.open = !room.keyboard.open;
                log::info!("menu: the keyboard {}", if room.keyboard.open { "is up" } else { "is put away" });
            }
            // The settings' row for a picture: the card it was chosen from has closed and is
            // leaving; the picture is taken once it has gone (`Session::frame`).
            ShellEvent::Hud(HudAction::Screenshot) => {
                log::info!("menu: a picture of the room is asked for");
                if let Some(event) = self.shots.ask(room.shell) {
                    self.said(event, room);
                }
            }
            // A row of a window's own menu, or the list's: done, as the loops do them.
            ShellEvent::Window { id, action } => {
                log::info!("window: {action:?} is asked of window {id}");
                self.tools.act(room.state, id, action);
            }
            // The window list's Y and X (an application that is the room has no title bar, so the
            // list is where it is ended or put away): done as every loop does them.
            ShellEvent::CloseWindow(id) | ShellEvent::HideWindow { id, .. } => {
                let window = room.state.space.elements().find(|w| room.state.layout.id_of(w) == Some(id)).cloned();
                match (window, &event) {
                    (Some(window), ShellEvent::CloseWindow(_)) => {
                        log::info!("menu: closing window {id} ({:?})", room.state.title_of(&window));
                        room.state.close_window(&window);
                    }
                    (Some(window), ShellEvent::HideWindow { hidden, .. }) => {
                        log::info!("menu: {} window {id}", if *hidden { "putting away" } else { "showing" });
                        if *hidden {
                            room.state.hide_window(&window);
                        } else {
                            room.state.show_window(&window);
                        }
                        // The list stays open, told again what there is with the highlight where
                        // it was, as the Deck's loop tells it (`backend_drm`): it was made anew,
                        // the highlight on the window after the one in front, and the next X put
                        // away or showed another window than the one just put away.
                        room.shell.refresh_windows(crate::remote::with_offered(room.state.open_windows()));
                    }
                    // A window asked to close goes when its application says (and may ask first);
                    // the list is told as it goes, by the loop (`listed_with`), as the Deck's is.
                    _ => log::info!("menu: no window {id}"),
                }
            }
            ShellEvent::FocusWindow(id) => {
                let window = room.state.space.elements().find(|w| room.state.layout.id_of(w) == Some(id)).cloned();
                if let Some(window) = window {
                    log::info!("menu: {:?} is brought back and given the keyboard", room.state.title_of(&window));
                    room.state.show_window(&window);
                    room.state.focus_window(&window);
                }
            }
            ShellEvent::Launch(app) | ShellEvent::LaunchOwn(app) => log::info!("menu: the launcher starts {:?} (not started here)", app.name),
            other => log::info!("menu: the shell asks {other:?} (not done here)"),
        }
    }

    /// The steps that drive the room's own side.
    fn act(&mut self, step: &Scripted, room: &mut Room, at: (f64, f64)) -> Result<(), Box<dyn std::error::Error>> {
        log::info!("step: {step:?}");
        // The frame's windows are made anew between steps: their marks with them.
        self.tools.mark(room.windows, room.shell, self.on_screen.as_ref());
        match step {
            Scripted::Control(control) => self.control(*control, room),
            Scripted::Command(command) => self.command(*command, room),
            Scripted::Head(yaw, pitch) => {
                (self.yaw, self.pitch) = (*yaw, *pitch);
                // The head the pose channel hands out from now (`SPATIAND_SNAPSHOT_POSES`).
                SNAPSHOT_HEAD.with(|h| h.set((self.head(), self.stereo)));
                // Where a window opens is where the head looks, as a session refreshes it.
                room.state.spawn_yaw = yaw.to_radians();
                room.state.pip_head = Some((self.head(), crate::pip::view_of(&self.stereo)));
                log::info!("head: looking {yaw} degrees round, {pitch} down");
            }
            Scripted::View(path) => self.view(path, room)?,
            Scripted::RightView(path) => {
                SNAPSHOT_EYE.with(|e| e.set(Some(EyeSide::Right)));
                let taken = self.view(path, room);
                SNAPSHOT_EYE.with(|e| e.set(None));
                taken?
            }
            Scripted::RoomAim(aimed) => self.aim(aimed, room),
            Scripted::RoomClick => self.point(true, room),
            Scripted::RoomRClick => self.secondary(room),
            Scripted::HudRow(label) => self.hud_row(label, room),
            Scripted::Wheel(dx, dy) => self.wheel(*dx, *dy, room),
            Scripted::RoomMenu(open) => self.room_menu(*open, at, room),
            _ => {}
        }
        // Said at once, as a loop says in the same frame what its buttons asked.
        self.frame(room)?;
        Ok(())
    }

    /// `hudrow:<label>`: the settings' cursor walked down, then up, to the row that says
    /// `label`, a D-pad's step at a time.
    fn hud_row(&mut self, label: &str, room: &mut Room) {
        use spatiand_shell::grid::Direction;
        if room.shell.mode() != spatiand_shell::Mode::Hud {
            log::warn!("hudrow: the settings are not open (the shell is in {:?})", room.shell.mode());
            return;
        }
        let rows = room.shell.hud().items().len();
        for direction in [Direction::Down, Direction::Up] {
            for _ in 0..rows {
                if room.shell.hud().focused().label == label {
                    log::info!("hudrow: the settings' cursor is on {label:?} (row {})", room.shell.hud().cursor());
                    return;
                }
                room.shell.handle(Intent::Navigate(direction));
            }
        }
        log::warn!("hudrow: the settings have no row {label:?}");
    }

    /// A controller's button, as every room loop maps it (`input_map::intent_for`).
    fn control(&mut self, control: spatiand_input::Control, room: &mut Room) {
        let Some(intent) = crate::input_map::intent_for(control) else {
            log::warn!("control: {control:?} means nothing to the room");
            return;
        };
        let event = room.shell.handle(intent);
        log::info!("control: {control:?} is {intent:?}; the shell says {event:?}");
        if let Some(event) = event {
            self.said(event, room);
        }
    }

    /// A layout's Spatiand action, from the table every room loop has (`controls::command_effect`).
    fn command(&mut self, command: spatiand_mapper::output::Command, room: &mut Room) {
        use crate::controls::Effect;
        let effect = crate::controls::command_effect(command, room.state.layout.focused_id());
        log::info!("command: {command:?} is {effect:?}");
        let intent = match effect {
            Effect::Intent(intent) => Some(intent),
            Effect::Event(event) => {
                self.said(event, room);
                None
            }
            Effect::Keyboard => {
                room.keyboard.open = !room.keyboard.open;
                log::info!("command: the keyboard {}", if room.keyboard.open { "is up" } else { "is put away" });
                None
            }
            Effect::Switcher => {
                room.shell.set_windows(crate::remote::with_offered(room.state.open_windows()));
                Some(Intent::ToggleSwitcher)
            }
            // A picture of the room, not of the menu that happened to be up.
            Effect::Screenshot => {
                if let Some(event) = self.shots.ask(room.shell) {
                    self.said(event, room);
                }
                None
            }
            _ => None,
        };
        if let Some(event) = intent.and_then(|i| room.shell.handle(i)) {
            self.said(event, room);
        }
    }

    /// What the ray is on while a menu of the room's own has the pointer, as every room loop
    /// asks it (`Scene::menu_pointed`): a bubble or row of the menu, the keyboard under the
    /// launcher, or the menu's way back.
    #[allow(clippy::type_complexity)]
    fn on_menu(
        &self,
        ray: &spatiand_render::Ray,
        room: &Room,
    ) -> (Option<spatiand_render::ray::Hit>, Option<(crate::scene::MenuTarget, Option<spatiand_render::ray::Hit>)>) {
        let on = room.scene.menu_pointed(room.shell, room.keyboard, room.windows, self.head(), self.fov(), ray);
        (on.on_keys, on.target)
    }

    /// The room's pointer aimed by a step, and moved there.
    fn aim(&mut self, aimed: &Aimed, room: &mut Room) {
        let head = self.head();
        let origin = crate::scene::eye_centre(head, &self.stereo);
        let towards = match aimed {
            Aimed::View(u, v) => {
                // Through that place of the left eye's picture, as `view` draws it.
                let eye = spatiand_render::eye_for(EyeSide::Left, head, DVec3::ZERO, &self.stereo);
                let inverse = eye.view_projection().as_dmat4().inverse();
                let (x, y) = (2.0 * u - 1.0, 1.0 - 2.0 * v);
                let far = inverse * glam::DVec4::new(x, y, 1.0, 1.0);
                let near = inverse * glam::DVec4::new(x, y, -1.0, 1.0);
                let (near, far) = (near.truncate() / near.w, far.truncate() / far.w);
                // A point along that line far off, so that it is the same place from between the eyes.
                Some(near + (far - near).normalize() * 50.0)
            }
            Aimed::Key(label) => {
                let quad = room.scene.keyboard_quad(room.windows, head, self.fov(), room.keyboard.scale);
                let key = room.keyboard.layout().into_iter().find(|(k, _)| k.label == *label);
                match (room.keyboard.open, key) {
                    (false, _) => {
                        log::warn!("roomkey: the keyboard is not up");
                        None
                    }
                    (_, None) => {
                        log::warn!("roomkey: no key {label:?}");
                        None
                    }
                    (true, Some((_, rect))) => {
                        let (fw, fh) = spatiand_shell::keyboard::face_fraction();
                        let (u, v) = ((1.0 - fw) * 0.5 + rect.u * fw, (1.0 - fh) * 0.5 + rect.v * fh);
                        Some(quad.centre + quad.orientation * DVec3::new(0.0, (0.5 - u) * quad.width, (0.5 - v) * quad.height))
                    }
                }
            }
            Aimed::Bar(part) => match chosen_window(room.state, room.windows) {
                None => {
                    log::warn!("roombar: no window");
                    None
                }
                Some(quad) => {
                    let frame = crate::pointer::Frame::of(quad.pixels, &quad.placement);
                    let marked = quad.mark.is_some();
                    let more = frame.more();
                    // Where the pin and the speaker were, two and three places in from close,
                    // at a button's spacing. (Where hide was is where the `⋯` is.)
                    let step = frame.close().u - more.u;
                    let at = match part.as_str() {
                        "more" => Some((more.u, more.v)),
                        "mark" => Some((frame.mark().u, frame.mark().v)),
                        "mute" => Some((frame.mute(marked).u, frame.mute(marked).v)),
                        "close" => Some((frame.close().u, frame.close().v)),
                        "title" => Some((0.5, more.v)),
                        "oldpin" => Some((more.u - step, more.v)),
                        "oldmute" => Some((more.u - step * 2.0, more.v)),
                        _ => None,
                    };
                    if at.is_none() {
                        log::warn!("roombar: no part {part:?}");
                    }
                    at.map(|(u, v)| crate::pointer::frame_point(quad.pixels, &quad.placement, u, v))
                }
            },
            Aimed::WindowRow(n) => {
                let menu = room.shell.window_menu();
                let quad = room.windows.iter().find(|w| w.id == Some(menu.window())).filter(|_| room.shell.mode() == spatiand_shell::Mode::WindowMenu);
                let row = quad.and_then(|quad| {
                    let panel = crate::pointer::Frame::of(quad.pixels, &quad.placement).menu_panel(menu.rows().len(), room.scene.window_menu_widest() as f64);
                    panel.rows.get(*n).map(|row| crate::pointer::frame_point(quad.pixels, &quad.placement, row.whole.u, row.whole.v))
                });
                match quad {
                    Some(quad) if row.is_some() => {
                        let panel = crate::pointer::Frame::of(quad.pixels, &quad.placement).menu_panel(menu.rows().len(), room.scene.window_menu_widest() as f64).panel;
                        log::info!(
                            "roomrow: the menu spans {:.3} to {:.3} of its window's width, bar and frame included, and {:.3} to {:.3} of its height; its rows are {:?}",
                            panel.u - panel.half_u,
                            panel.u + panel.half_u,
                            panel.v - panel.half_v,
                            panel.v + panel.half_v,
                            menu.rows().iter().map(|row| row.label).collect::<Vec<_>>()
                        );
                    }
                    _ => log::warn!("roomrow: no row {n} of a window's menu on show"),
                }
                row
            }
            Aimed::Bubble(n) => {
                let centre = room.scene.bubble_centre(room.shell, *n);
                if centre.is_none() {
                    log::warn!("roombubble: no bubble {n} on the page on show");
                }
                centre
            }
        };
        let Some(towards) = towards else { return };
        self.aimed = Some(head.inverse() * (towards - origin).normalize());
        self.point(false, room);
    }

    /// The pointer where it is aimed this turn, pressed if `press`, as the loops move it and
    /// press it: on an open menu of the room's own (not one that asks for text, whose pointer is
    /// the keyboard's in the room), its bubble or row chosen by a pointer that moved, or the
    /// key under it raised; a press there a key of the keyboard
    /// (`input_map::press_keyboard_in_launcher`), A on a row or bubble, B on the launcher's sky.
    /// With no menu open, a window's (`PointerState::motion`, and its left button).
    fn point(&mut self, press: bool, room: &mut Room) {
        use crate::scene::MenuTarget;
        let Some(ray) = self.ray() else {
            log::warn!("roomclick: the room's pointer has not been aimed");
            return;
        };
        let time = self.time_ms();
        let what = if press { "roomclick" } else { "roomaim" };
        if room.shell.menu_is_open() && !room.shell.wants_text() {
            let ray = SESSION_POINTER.with(|p| p.borrow_mut().menu_ray(ray, press, time));
            let (on_keys, target) = self.on_menu(&ray, room);
            // An aim is a pointer that moved: the row or bubble under it is chosen.
            if !press {
                if let Some((MenuTarget::Row(index), _)) = target {
                    room.shell.point(index);
                }
            }
            self.hover.clear();
            let key = on_keys.and_then(|hit| match room.keyboard.target_at(hit.u, hit.v) {
                Some(spatiand_shell::keyboard::Target::Key(key)) => Some(key),
                _ => None,
            });
            self.hover.extend(key);
            let on = match (on_keys, target) {
                (Some(_), _) => match key {
                    Some(key) => format!("the key {:?} of the on-screen keyboard", key.label),
                    None => "the on-screen keyboard, on no key".to_string(),
                },
                (None, Some((MenuTarget::Row(index), _))) => format!("the menu's row or bubble {index}"),
                (None, Some((MenuTarget::Back, _))) => "the menu's way back (the launcher's sky, a card's title)".to_string(),
                (None, None) => "nothing of the menu".to_string(),
            };
            if press {
                if let Some(hit) = on_keys {
                    match crate::input_map::press_keyboard_in_launcher(room.shell, room.keyboard, hit.u, hit.v, &mut self.pointed) {
                        Some(key) => {
                            self.struck.retain(|(k, _)| k.code != key.code);
                            self.struck.push((key, std::time::Instant::now()));
                        }
                        None => log::info!("{what}: that does nothing while the launcher is open"),
                    }
                } else if let Some((target, _)) = target {
                    if let MenuTarget::Row(index) = target {
                        room.shell.point(index);
                    }
                    let intent = match target {
                        MenuTarget::Row(_) => Intent::Accept,
                        MenuTarget::Back => Intent::Back,
                    };
                    self.pointed.extend(room.shell.handle(intent));
                }
            }
            log::info!("{what}: on {on}; {}", launcher_now(room.shell));
        } else if let Some(hit) = (room.keyboard.open)
            .then(|| room.scene.keyboard_quad(room.windows, self.head(), self.fov(), room.keyboard.scale))
            .and_then(|quad| spatiand_render::intersect_quad(&ray, &quad))
        {
            // The on-screen keyboard, with no menu open: the key under the ray, pressed as every
            // room loop presses it -- an emoji typed as its text, a key's stroke sent, a
            // modifier or the emoji's own keys latched and turned.
            let key = match room.keyboard.target_at(hit.u, hit.v) {
                Some(spatiand_shell::keyboard::Target::Key(key)) => Some(key),
                _ => None,
            };
            self.hover.clear();
            self.hover.extend(key);
            if let (true, Some(key)) = (press, key) {
                if let Some(text) = room.keyboard.text_of(key) {
                    room.keyboard.press(key);
                    let seat = room.state.seat.clone();
                    crate::typed_text::type_text(&seat, room.state, text, time);
                } else if let Some(stroke) = room.keyboard.press(key) {
                    let held: Vec<u32> = [(stroke.ctrl, 29), (stroke.alt, 56), (stroke.shift, 42)].iter().filter(|(on, _)| *on).map(|(_, code)| *code).collect();
                    for m in &held {
                        key_event(room.state, *m, true);
                    }
                    key_event(room.state, stroke.code, true);
                    key_event(room.state, stroke.code, false);
                    for m in held.iter().rev() {
                        key_event(room.state, *m, false);
                    }
                }
                room.keyboard.after_press(key);
                self.struck.retain(|(k, _)| k.code != key.code);
                self.struck.push((key, std::time::Instant::now()));
            }
            log::info!("{what}: on {}", key.map_or_else(|| "the on-screen keyboard, on no key".to_string(), |key| format!("the key {:?} of the on-screen keyboard", key.label)));
        } else {
            let aim = crate::pointer::aim(ray, room.windows);
            let on = aim
                .hit
                .and_then(|(index, _)| room.windows.get(index))
                .and_then(|quad| room.state.title_of(&quad.window))
                .map_or_else(|| "no window".to_string(), |title| format!("{title:?}"));
            // A press on the bar's `⋯` or its mark is the room's, as in every loop; elsewhere
            // it is the window's.
            let quad = aim.hit.and_then(|(index, _)| room.windows.get(index));
            let bar = match (press, aim.zone, quad) {
                (true, Some(crate::pointer::Zone::More), Some(quad)) => Some((true, quad.window.clone())),
                (true, Some(crate::pointer::Zone::Mark), Some(quad)) => {
                    log::info!("window: the mark of {:?} is pressed, lit for {:?}", room.state.title_of(&quad.window), quad.mark);
                    self.tools.mark_pressed(room.state, quad);
                    Some((false, quad.window.clone()))
                }
                _ => None,
            };
            SESSION_POINTER.with(|p| {
                let p = &mut *p.borrow_mut();
                p.motion(room.state, &aim, room.windows, time);
                if press && bar.is_none() {
                    p.button(room.state, crate::pointer::BTN_LEFT, true, time);
                    p.button(room.state, crate::pointer::BTN_LEFT, false, time + 90);
                }
            });
            if let Some((true, window)) = &bar {
                self.open_window_menu(window, room);
            }
            log::info!(
                "{what}: no menu of the room's is open; the ray is on {on}, its {:?}, and the seat's pointer on {}",
                aim.zone,
                pointer_is_on(room.state).unwrap_or_else(|| "no window".into())
            );
        }
    }

    /// `roomrclick`: the secondary button pressed and let go where the room's pointer is aimed.
    /// On a window's bar it opens that window's own menu (`PointerState::bar_secondary`);
    /// anywhere else it is the window's, as a right click is.
    fn secondary(&mut self, room: &mut Room) {
        let Some(ray) = self.ray() else {
            log::warn!("roomrclick: the room's pointer has not been aimed");
            return;
        };
        if room.shell.menu_is_open() {
            log::info!("roomrclick: a menu of the room's has the pointer");
            return;
        }
        let time = self.time_ms();
        let aim = crate::pointer::aim(ray, room.windows);
        let on_bar = SESSION_POINTER.with(|p| {
            let p = &mut *p.borrow_mut();
            p.motion(room.state, &aim, room.windows, time);
            p.button(room.state, crate::pointer::BTN_RIGHT, true, time);
            p.button(room.state, crate::pointer::BTN_RIGHT, false, time + 90);
            p.bar_secondary.take()
        });
        log::info!("roomrclick: the ray is on {:?}; {}", aim.zone, if on_bar.is_some() { "a secondary press on a window's bar" } else { "the press is the window's" });
        if let Some(window) = on_bar {
            self.open_window_menu(&window, room);
        }
    }

    /// `wheel:dx,dy`: with a menu of the room's open, the menu turned a row for each notch and a
    /// half (`input_map::wheel_in_menu`), as the Mac's and the Beam Pro's loop turns it with a
    /// wheel or a trackpad's two fingers; and the scroll through the room's pointer
    /// (`PointerState::scroll`), which reaches no window while a menu is open.
    fn wheel(&mut self, dx: f64, dy: f64, room: &mut Room) {
        let before = room.shell.menu_cursor();
        let mut events = Vec::new();
        let rows = crate::input_map::wheel_in_menu(room.shell, &mut self.menu_wheel, (-dy / 15.0) as f32, &mut events);
        for event in events {
            self.said(event, room);
        }
        let on = pointer_is_on(room.state);
        let time = self.time_ms();
        let hear = SESSION_POINTER.with(|p| {
            let p = &mut *p.borrow_mut();
            p.scroll(room.state, dx, dy, time);
            p.windows_hear()
        });
        let menu = if room.shell.menu_is_open() {
            format!("turned the open menu {rows} row(s), its cursor {before:?} -> {:?}; {}", room.shell.menu_cursor(), launcher_now(room.shell))
        } else {
            "no menu of the room's is open".to_string()
        };
        log::info!(
            "wheel: {dx},{dy}: {menu}; {}",
            match (hear, on) {
                (false, _) => "to no window: a menu of the room's is open".to_string(),
                (true, Some(title)) => format!("to {title:?}"),
                (true, None) => "to nothing: the pointer is on no window".to_string(),
            }
        );
    }

    /// `roommenu:1`: the room's pointer put on the chosen window at `at` by a ray, as a session
    /// aims it, and the settings opened over it as `STEAM` opens them; `roommenu:0`: closed. What
    /// has the pointer before and after logged: the window must not have it while the menu is
    /// open, and must have it again after.
    fn room_menu(&mut self, open: bool, at: (f64, f64), room: &mut Room) {
        let before = pointer_is_on(room.state);
        if open {
            let Some(ray) = ray_to_window(room.state, room.windows, at) else {
                log::warn!("roommenu: no window to have the pointer on");
                return;
            };
            let aim = crate::pointer::aim(ray, room.windows);
            let time = self.time_ms();
            SESSION_POINTER.with(|p| p.borrow_mut().motion(room.state, &aim, room.windows, time));
            if !room.shell.menu_is_open() {
                self.control(spatiand_input::Control::Steam, room);
            }
        } else {
            // Backed out of as B does, to the world.
            for _ in 0..8 {
                if !room.shell.menu_is_open() {
                    break;
                }
                if let Some(event) = room.shell.handle(Intent::Back) {
                    self.said(event, room);
                }
            }
        }
        let on = pointer_is_on(room.state);
        let time = self.time_ms();
        SESSION_POINTER.with(|p| p.borrow_mut().menu(room.state, room.shell.menu_is_open(), room.windows, time));
        let after = pointer_is_on(room.state);
        let name = |on: &Option<String>| on.as_ref().map(|t| format!("{t:?}")).unwrap_or_else(|| "no window".into());
        log::info!(
            "roommenu: {}; the pointer was on {}, and is on {}",
            if open { "opened" } else { "closed" },
            name(if open { &on } else { &before }),
            name(&after)
        );
    }

    /// `view:<path>`: the room as the left eye sees it now, drawn as the run's last picture is,
    /// with the room's pointer where it is aimed; and where an open menu's middle is in it.
    fn view(&mut self, path: &str, room: &mut Room) -> Result<(), Box<dyn std::error::Error>> {
        let pixels = self.picture(room, true)?;
        let head = self.head();
        let (w, h) = self.stereo.per_eye;
        image::save_buffer(path, &pixels, w, h, image::ColorType::Rgba8)?;
        let eye = spatiand_render::eye_for(EyeSide::Left, head, DVec3::ZERO, &self.stereo);
        let menu = if room.shell.menu_is_open() {
            let c = eye.view_projection().as_dmat4() * room.scene.menu_middle().extend(1.0);
            let (u, v) = ((c.x / c.w + 1.0) * 0.5, (1.0 - c.y / c.w) * 0.5);
            let (yaw, pitch) = room.scene.menu_anchor().direction();
            format!(
                "the {:?} menu pinned at yaw {:.1}, pitch {:.1} up, its middle at {u:.3}, {v:.3} of the view{}; {}",
                room.shell.mode(),
                yaw.to_degrees(),
                pitch.to_degrees(),
                if c.w <= 0.0 { " (behind the head)" } else { "" },
                launcher_now(room.shell)
            )
        } else {
            "no menu open".to_string()
        };
        let placed: Vec<String> = room
            .windows
            .iter()
            .map(|w| format!("{:?} at yaw {:.1}, pitch {:.1}{}", room.state.title_of(&w.window).unwrap_or_default(), w.placement.yaw.to_degrees(), w.placement.pitch.to_degrees(), if w.focused { " (focused)" } else { "" }))
            .collect();
        log::info!(
            "view: {path}, the head at yaw {}, pitch {} down: {menu}; the keyboard {}; windows: {}",
            self.yaw,
            self.pitch,
            if room.keyboard.open { "up" } else { "away" },
            placed.join("; ")
        );
        Ok(())
    }

    /// The room as the left eye sees it now, RGBA from the top row: what `view` writes, and a
    /// picture the room was asked for (`crate::shot`) -- that one without the room's pointer.
    fn picture(&mut self, room: &mut Room, with_pointer: bool) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        // The environment as an application has it now -- an immersive film, its own eye views
        // -- asked for each picture, as a session asks each frame (`scene::sky_surface`).
        let sky = crate::scene::sky_surface(room.renderer, room.state);
        room.scene.set_sky_override(sky);
        let projection = crate::scene::projection_surface(room.renderer, room.state, crate::pose::eye_fovs(&self.stereo));
        room.scene.set_projection(projection);
        let shape = SESSION_POINTER.with(|p| crate::scene::pointer_shape(room.renderer, room.state, &p.borrow()));
        room.scene.set_pointer_shape(shape);
        let ppd = TextRenderer::px_per_degree(self.stereo.per_eye.0, self.stereo.h_fov_deg);
        name_windows(room.renderer, room.text, room.scene, room.state, room.windows, ppd);
        let pressed: Vec<&'static spatiand_shell::keyboard::Key> = self.struck.iter().map(|(k, _)| *k).collect();
        if room.keyboard.open {
            room.scene.sync_keyboard(room.renderer, room.text, room.keyboard, ppd)?;
            for (key, lift) in self.hover.iter().map(|k| (*k, crate::keyboard_face::Lift::Hover)).chain(pressed.iter().map(|k| (*k, crate::keyboard_face::Lift::Press))) {
                room.scene.sync_key_cap(room.renderer, room.text, room.keyboard, key, lift)?;
            }
        }
        let battery = crate::low_battery::look_with(snapshot_battery());
        let status = crate::status::line_with(battery);
        let status = crate::status::with_marks(&status, snapshot_microphone(), snapshot_compass());
        room.scene.sync_status(room.renderer, room.text, &status, crate::low_battery::is_low(battery), ppd)?;
        let head = self.head();
        // No pointer drawn over a room that draws its own (`set_cursor_drawn`), where the ray is
        // on no window, as every room loop leaves it out (`PointerState::room_draws_cursor`).
        let ray = self.ray().filter(|_| with_pointer).filter(|ray| {
            crate::pointer::aim(*ray, room.windows).window().is_some()
                || !SESSION_POINTER.with(|p| p.borrow().room_draws_cursor(ray))
        });
        // The bar's marks, and the button under the pointer lit, as a loop lights them.
        self.tools.mark(room.windows, room.shell, self.on_screen.as_ref());
        if let Some(aim) = ray.filter(|_| !room.shell.menu_is_open()).map(|ray| crate::pointer::aim(ray, room.windows)) {
            if let Some(quad) = aim.window().and_then(|index| room.windows.get_mut(index)) {
                quad.aimed = true;
                match aim.zone {
                    Some(crate::pointer::Zone::More) => quad.more_hot = true,
                    Some(crate::pointer::Zone::Mark) => quad.mark_hot = true,
                    Some(crate::pointer::Zone::Close) => quad.close_hot = true,
                    Some(crate::pointer::Zone::Mute) => quad.mute_hot = true,
                    _ => {}
                }
            }
        }
        // Where the pointer lands, as the loops draw it: on the menu or the keyboard while a menu
        // has it, else on a window.
        let hit = ray.and_then(|ray| {
            if room.shell.menu_is_open() && !room.shell.wants_text() {
                let (on_keys, target) = self.on_menu(&ray, room);
                on_keys.or(target.and_then(|(_, hit)| hit))
            } else {
                crate::pointer::aim(ray, room.windows).hit.map(|(_, hit)| hit)
            }
        });
        let figure_places = crate::prefs::Prefs::load().figure_places;
        let look = Look {
            orientation: head,
            stereo: &self.stereo,
            waiting: false,
            hovered: &self.hover,
            pressed: &pressed,
            pointer: ray.map(|ray| (ray, hit)),
            dragged: None,
            panel: None,
            portrait: false,
            figure_places: &figure_places,
            settle_figure: false,
        };
        draw_room(room.renderer, room.scene, room.shell, room.windows, room.keyboard, &look)
    }
}

/// What the launcher shows, for the log: what was typed, and the bubbles.
fn launcher_now(shell: &Shell) -> String {
    if shell.mode() != spatiand_shell::Mode::Launcher {
        return format!("the shell is in {:?}", shell.mode());
    }
    let launcher = shell.launcher();
    let names: Vec<String> = launcher.bubbles().into_iter().map(|(name, _)| name).collect();
    format!(
        "the launcher's filter is {:?}, {} bubble(s) [{}], the cursor on {} (page {} of {})",
        launcher.query(),
        names.len(),
        names.join(", "),
        launcher.cursor(),
        launcher.page() + 1,
        launcher.pages()
    )
}

/// Each window's title and icon made into pictures for its bar, as a session makes them.
fn name_windows(
    renderer: &mut GlesRenderer,
    text: &mut TextRenderer,
    scene: &mut Scene,
    state: &Spatiand,
    windows: &mut [crate::scene::WindowQuad],
    ppd: f32,
) {
    for quad in windows.iter_mut() {
        let title = state.display_title(&quad.window);
        quad.title = scene.title_texture(renderer, text, &title, ppd);
        if let Some(app_id) = state.app_id_of(&quad.window) {
            quad.icon = scene.window_icon(renderer, &app_id);
        }
    }
    // What the assistant points out, its words made a picture.
    scene.sync_mark(renderer, text, ppd);
}

/// What a picture of the room is drawn with, besides the room itself.
struct Look<'a> {
    orientation: DQuat,
    stereo: &'a StereoConfig,
    /// The waiting screen, which is not a place: nothing of the room behind it.
    waiting: bool,
    hovered: &'a [&'static spatiand_shell::keyboard::Key],
    pressed: &'a [&'static spatiand_shell::keyboard::Key],
    /// The room's pointer: its ray, and where it lands.
    pointer: Option<(spatiand_render::Ray, Option<spatiand_render::ray::Hit>)>,
    /// What is being dragged, hanging from a pointer straight ahead.
    dragged: Option<Option<(u32, (u32, u32))>>,
    /// A head-locked panel: its texture and its aspect.
    panel: Option<(u32, f32)>,
    portrait: bool,
    figure_places: &'a std::collections::BTreeMap<String, crate::avatar::place::Put>,
    /// Wait for the assistant's figure to be ready, as the last picture does.
    settle_figure: bool,
}

/// The room as one eye sees it (`SPATIAND_SNAPSHOT_EYE`, the left unless told), in the order a
/// session draws it: the sky, the windows and the figure, the status and the card when no menu
/// is open, the keyboard, the menu, the volume, the pointer, what is dragged and a panel. RGBA,
/// top row first.
fn draw_room(
    renderer: &mut GlesRenderer,
    scene: &Scene,
    shell: &Shell,
    windows: &[crate::scene::WindowQuad],
    keyboard: &spatiand_shell::Keyboard,
    look: &Look,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let (width, height) = look.stereo.per_eye;
    let target: GlesTexture = renderer.create_buffer(Fourcc::Abgr8888, (width as i32, height as i32).into())?;
    let fbo = renderer.with_context(|gl| unsafe {
        let mut fbo = 0;
        gl.GenFramebuffers(1, &mut fbo);
        gl.BindFramebuffer(ffi::FRAMEBUFFER, fbo);
        gl.FramebufferTexture2D(ffi::FRAMEBUFFER, ffi::COLOR_ATTACHMENT0, ffi::TEXTURE_2D, target.tex_id(), 0);
        let status = gl.CheckFramebufferStatus(ffi::FRAMEBUFFER);
        gl.BindFramebuffer(ffi::FRAMEBUFFER, 0);
        (fbo, status)
    })?;
    if fbo.1 != ffi::FRAMEBUFFER_COMPLETE {
        return Err(format!("snapshot framebuffer incomplete: {:#x}", fbo.1).into());
    }
    let fbo = fbo.0;
    let orientation = look.orientation;
    let stereo = look.stereo;
    let mut pixels = vec![0u8; (width * height * 4) as usize];
    renderer.with_context(|gl| unsafe {
        gl.BindFramebuffer(ffi::FRAMEBUFFER, fbo);
        gl.Disable(ffi::SCISSOR_TEST);
        gl.Viewport(0, 0, width as i32, height as i32);
        gl.ClearColor(0.02, 0.02, 0.05, 1.0);
        gl.Clear(ffi::COLOR_BUFFER_BIT);

        // No flip: the readback below does it, so the PNG comes out the right way up while
        // the geometry stays in GL's own convention.
        // Which eye to draw. Left unless asked otherwise -- and being able to ask is the whole
        // way a stereoscopic surface gets checked without a headset: render both, and the two
        // pictures either differ in the right way or they do not.
        let side = match (SNAPSHOT_EYE.with(|e| e.get()), std::env::var("SPATIAND_SNAPSHOT_EYE").as_deref()) {
            (Some(side), _) => side,
            (None, Ok("right")) => EyeSide::Right,
            _ => EyeSide::Left,
        };
        let eye = spatiand_render::eye_for(side, orientation, DVec3::ZERO, stereo);
        // The figure asked for, in every picture: a script's pictures (`view:`) show it moving.
        if let Some(figure) = std::env::var("SPATIAND_FIGURE").ok().and_then(|j| serde_json::from_str::<serde_json::Value>(&j).ok()) {
            crate::assist::show_for_test(figure);
        }
        if !look.waiting {
            // Once to see which figure, then, after waiting for its file, to draw it -- where it
            // is going, beside the assistant's window or in the view, rather than on its way.
            let fov = (stereo.h_fov_deg, stereo.v_fov_deg());
            let corner = spatiand_render::pip::Corner::default();
            scene.avatar_arrive();
            scene.prepare_avatar(gl, orientation, &[eye], fov, corner, windows, look.figure_places);
            if look.settle_figure {
                scene.settle_avatar(std::time::Duration::from_secs(30));
                scene.avatar_arrive();
                scene.prepare_avatar(gl, orientation, &[eye], fov, corner, windows, look.figure_places);
                if let Some(stand) = scene.avatar_stand() {
                    log::info!("figure: drawn {:.2} m away, {:.3} m tall, its middle at {:.2?}", stand.middle.length(), stand.tall, stand.middle);
                }
            }
        }
        // The waiting screen is not a place, so it gets the same bare backdrop the DRM backend
        // gives it. Drawing a world behind it here would make this view a picture of something
        // that never ships -- and the whole reason for the view is to see what does.
        if !look.waiting {
            scene.draw_sky(gl, &eye);
            scene.draw_windows(gl, &eye, windows);
            scene.draw_avatar(gl, &eye);
            if !shell.menu_is_open() {
                scene.draw_status(gl, &eye, orientation);
                scene.draw_notice(gl, &eye, orientation);
            }
        }
        if keyboard.open {
            let focus = windows.iter().find(|w| w.focused);
            scene.draw_keyboard(
                gl,
                &eye,
                focus.map(|w| &w.placement),
                focus.map(|w| w.pixels).unwrap_or((16, 9)),
                orientation,
                (stereo.h_fov_deg, stereo.v_fov_deg()),
                keyboard,
                false,
                look.hovered,
                look.pressed,
            );
        }
        scene.draw_menu(gl, &eye, shell, (stereo.h_fov_deg, stereo.v_fov_deg()));
        // As a session draws it: over a menu, not on the waiting screen.
        if !look.waiting {
            scene.draw_volume(gl, &eye, orientation);
        }
        if let Some((ray, hit)) = look.pointer {
            scene.draw_pointer_ray(gl, &eye, orientation, &ray, hit, crate::scene::Pointing::RightThumb, crate::scene::Cursor::Point, 1.0);
        }
        if let Some(picture) = look.dragged {
            let ray = spatiand_render::Ray { origin: eye.position, direction: (orientation * DVec3::X).normalize() };
            scene.draw_dragged(gl, &eye, &ray, Some(1.6), picture);
        }
        if let Some((tex, aspect)) = look.panel {
            let (pw, ph) = crate::backend_drm::fit_panel(aspect, stereo.h_fov_deg, stereo.v_fov_deg(), look.portrait);
            let model = crate::backend_drm::head_locked_panel_sized(orientation, pw, ph, look.portrait);
            scene.quads().draw(gl, tex, &(eye.view_projection() * model), [1.0; 4], (0.0, 1.0));
        }

        gl.ReadPixels(0, 0, width as i32, height as i32, ffi::RGBA, ffi::UNSIGNED_BYTE, pixels.as_mut_ptr() as *mut _);
        gl.BindFramebuffer(ffi::FRAMEBUFFER, 0);
        gl.DeleteFramebuffers(1, &fbo);
    })?;

    // GL reads back bottom row first.
    let stride = (width * 4) as usize;
    let mut flipped = vec![0u8; pixels.len()];
    for y in 0..height as usize {
        let src = (height as usize - 1 - y) * stride;
        flipped[y * stride..(y + 1) * stride].copy_from_slice(&pixels[src..src + stride]);
    }
    Ok(flipped)
}

/// `raydown`/`raymove`/`rayup`: the room's own pointer aimed from the middle of the room at `at`
/// of the chosen window, in that window's plane (its cylinder, for a bent one) -- past its edges
/// too, where the ray goes on to another window or to nothing -- moved there, and its left button
/// pressed or let go of if `button` says so. The ray is found by stepping towards the place, as
/// `shaky_clicks` finds its own. A press is made as every room loop makes one: menus dismissed
/// unless it is on one, and the keyboard given to the window pressed (`pointer::focus_pressed`).
/// Logged: where the ray landed -- the window whose quad it hit, and whose menu it is on if any
/// (two windows where a menu hangs past its own over another) -- which window the seat's pointer
/// is on afterwards (smithay keeps it on the window pressed in while a button is held), and
/// whose the keyboard is.
fn ray_step(state: &mut Spatiand, windows: &[crate::scene::WindowQuad], at: (f64, f64), button: Option<bool>) {
    use glam::DVec3;
    let Some(window) = chosen_window(state, windows) else {
        log::warn!("ray: no window to aim at");
        return;
    };
    let wanted = (at.0 * window.pixels.0 as f64 + window.origin.0 as f64, at.1 * window.pixels.1 as f64 + window.origin.1 as f64);
    let ahead = window.placement.position().normalize();
    let right = ahead.cross(DVec3::Z).normalize();
    let up = right.cross(ahead);
    let ray = |by: (f64, f64)| spatiand_render::Ray {
        origin: DVec3::ZERO,
        direction: (ahead + right * by.0.tan() - up * by.1.tan()).normalize(),
    };
    let lands = |by: (f64, f64)| {
        crate::pointer::surface_position_past_edges(&ray(by), window.pixels, &window.placement, window.origin).map(|p| (p.x, p.y))
    };
    let per_pixel = window.placement.width / window.pixels.0.max(1) as f64 / window.placement.radius.max(0.1);
    let mut by = (0.0, 0.0);
    for _ in 0..16 {
        let Some(now) = lands(by) else {
            log::warn!("ray: the window's plane is not where the ray goes, on the way to {at:?}");
            return;
        };
        by = (by.0 + (wanted.0 - now.0) * per_pixel, by.1 + (wanted.1 - now.1) * per_pixel);
    }
    let aim = crate::pointer::aim(ray(by), windows);
    let on = aim
        .hit
        .and_then(|(index, _)| windows.get(index))
        .and_then(|quad| state.title_of(&quad.window))
        .map_or_else(|| "nothing".to_string(), |title| format!("{title:?}"));
    // Times that go on from one step to the next, as a session's do, and far enough apart that
    // the pointer held still at a press (`press_hold`) has let go of it by the next.
    static TIME_MS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(50_000);
    let time = TIME_MS.fetch_add(400, std::sync::atomic::Ordering::Relaxed);
    SESSION_POINTER.with(|pointers| {
        let pointers = &mut *pointers.borrow_mut();
        match button {
            // A press as every room loop makes it: open menus told they are over unless it is
            // on one, the pointer put there, the keyboard given to the window pressed -- a
            // menu's own window where the menu hangs over another -- and then the button.
            Some(true) => {
                if !aim.on_popup() {
                    pointers.dismiss_popups(state);
                }
                pointers.motion(state, &aim, windows, time);
                crate::pointer::focus_pressed(state, &aim, windows, false);
                pointers.button(state, crate::pointer::BTN_LEFT, true, time);
            }
            Some(false) => {
                pointers.motion(state, &aim, windows, time);
                pointers.button(state, crate::pointer::BTN_LEFT, false, time);
            }
            None => pointers.motion(state, &aim, windows, time),
        }
    });
    let menu = aim
        .popup
        .and_then(|(index, _, _)| windows.get(index))
        .and_then(|quad| state.title_of(&quad.window))
        .map_or_else(String::new, |title| format!(", on a menu of {title:?}"));
    let focused = state
        .seat
        .get_keyboard()
        .and_then(|keyboard| keyboard.current_focus())
        .and_then(|focus| smithay::wayland::seat::WaylandFocus::wl_surface(&focus).map(|surface| surface.into_owned()))
        .and_then(|surface| {
            windows.iter().find(|quad| quad.surface == surface).and_then(|quad| state.title_of(&quad.window))
        })
        .map_or_else(|| "no window".to_string(), |title| format!("{title:?}"));
    let after = pointer_is_on(state).map_or_else(|| "no window".to_string(), |t| format!("{t:?}"));
    log::info!(
        "ray{}: aimed at {:?} of the chosen window's plane (wanted {wanted:?}); the ray is on {on}{menu}; the seat's pointer is on {after}; the keyboard is {focused}'s",
        match button {
            Some(true) => " down",
            Some(false) => " up",
            None => "",
        },
        lands(by).map(|(x, y)| (x.round(), y.round())),
    );
}

/// Clicks at `at` of the chosen window as a buddy's are: by a ray through the room's own
/// pointer, trembling up to `degrees` about the place, held or not as the room holds it.
fn shaky_clicks(state: &mut Spatiand, windows: &[crate::scene::WindowQuad], at: (f64, f64), degrees: f64, clicks: u32) {
    use glam::DVec3;
    let Some(window) = chosen_window(state, windows) else {
        log::warn!("a scripted pointer step with no window to point at");
        return;
    };
    let w = window.window.clone();
    let wanted = (at.0 * window.pixels.0 as f64 + window.origin.0 as f64, at.1 * window.pixels.1 as f64 + window.origin.1 as f64);
    // From the middle of the room, `right` and `down` radians off the way to the window.
    let ahead = window.placement.position().normalize();
    let right = ahead.cross(DVec3::Z).normalize();
    let up = right.cross(ahead);
    let ray = |by: (f64, f64)| spatiand_render::Ray {
        origin: DVec3::ZERO,
        direction: (ahead + right * by.0.tan() - up * by.1.tan()).normalize(),
    };
    let lands = |by: (f64, f64)| -> Option<(f64, f64)> {
        let aim = crate::pointer::aim(ray(by), windows);
        let (index, hit) = aim.hit?;
        let quad = windows.get(index)?;
        let p = crate::pointer::surface_position(&hit, quad.pixels, &quad.placement)?;
        Some((p.x + quad.origin.0 as f64, p.y + quad.origin.1 as f64))
    };
    // Found by stepping towards it: a window is curved, and a ray to a place on it is not
    // worth working out the other way round for a test.
    let per_pixel = window.placement.width / window.pixels.0.max(1) as f64 / window.placement.radius.max(0.1);
    let mut by = (0.0, 0.0);
    for _ in 0..12 {
        let Some(now) = lands(by) else {
            log::warn!("shaky: the ray left the window on the way to {at:?}");
            return;
        };
        by = (by.0 + (wanted.0 - now.0) * per_pixel, by.1 + (wanted.1 - now.1) * per_pixel);
    }
    log::info!("shaky: aimed at {:?} of the window, wanted {wanted:?}; {} pixels to a degree there", lands(by), (1.0f64.to_radians() / per_pixel).round());
    state.focus_window(&w);
    let mut pointers = crate::pointer::PointerState::default();
    let (hold, mouse) = crate::prefs::Prefs::load().pointer_hold();
    pointers.set_hold(hold, mouse);
    // Times that go on from one step to the next, as a session's do: what a client counts a
    // double click by.
    static TIME_MS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(5_000);
    let mut frame = 0u32;
    let mut tremble = |pointers: &mut crate::pointer::PointerState, state: &mut Spatiand| -> u32 {
        frame += 1;
        let time = TIME_MS.fetch_add(14, std::sync::atomic::Ordering::Relaxed);
        let t = frame as f64;
        // On the place itself to begin with, so the first press is where the step says.
        let size = if frame == 1 { 0.0 } else { degrees.to_radians() * 0.7 };
        let off = (size * (t * 1.3).sin(), size * (t * 0.9).cos());
        let aim = crate::pointer::aim(ray((by.0 + off.0, by.1 + off.1)), windows);
        pointers.motion(state, &aim, windows, time);
        time
    };
    for _ in 0..clicks {
        let time = tremble(&mut pointers, state);
        pointers.button(state, crate::pointer::BTN_LEFT, true, time);
        let mut time = time;
        for _ in 0..8 {
            time = tremble(&mut pointers, state);
        }
        pointers.button(state, crate::pointer::BTN_LEFT, false, time);
        for _ in 0..8 {
            tremble(&mut pointers, state);
        }
    }
}

fn pointer_event(state: &mut Spatiand, windows: &[crate::scene::WindowQuad], at: (f64, f64), button: Option<(u32, bool)>) {
    pointer_event_on(state, windows, at, button, false)
}

/// As [`pointer_event`]; `on_room` puts the pointer over no window at all.
fn pointer_event_on(
    state: &mut Spatiand,
    windows: &[crate::scene::WindowQuad],
    at: (f64, f64),
    button: Option<(u32, bool)>,
    on_room: bool,
) {
    use smithay::input::pointer::{ButtonEvent, MotionEvent};
    use smithay::utils::{Point, SERIAL_COUNTER};
    let Some(window) = chosen_window(state, windows) else {
        log::warn!("a scripted pointer step with no window to point at");
        return;
    };
    let Some(pointer) = state.seat.get_pointer() else { return };
    let surface = window.surface.clone();
    // Past the edges too: a drag that leaves its window is what a tab torn off its bar is.
    let location = Point::from((at.0.clamp(-1.0, 2.0) * window.pixels.0 as f64, at.1.clamp(-1.0, 2.0) * window.pixels.1 as f64));
    if button.is_some_and(|(_, pressed)| pressed) {
        let w = window.window.clone();
        state.focus_window(&w);
    }
    // On a menu or a bubble if there is one there, as a ray would be: the last drawn is on top.
    let on_popup = window.popups.iter().rev().find(|p| {
        let (x, y) = (location.x - p.offset.0 as f64, location.y - p.offset.1 as f64);
        (0.0..p.pixels.0 as f64).contains(&x)
            && (0.0..p.pixels.1 as f64).contains(&y)
            && p.input.as_ref().is_none_or(|region| region.contains((x as i32, y as i32)))
    });
    let target = match on_popup {
        Some(p) => (p.surface.clone(), Point::from(((p.offset.0 - p.within.0) as f64, (p.offset.1 - p.within.1) as f64))),
        None => (surface, Point::from((0.0, 0.0))),
    };
    let focus = (!on_room).then_some(target);
    let pressed_on = focus.as_ref().map(|(surface, _)| surface.clone());
    pointer.motion(state, focus, &MotionEvent { location, serial: SERIAL_COUNTER.next_serial(), time: 100 });
    pointer.frame(state);
    if let Some((button, pressed)) = button {
        // The keyboard into the window inside a place pressed in, or back to its host, as every
        // backend's press does through `PointerState::button`.
        if pressed {
            crate::embed::pressed(state, pressed_on.as_ref());
        }
        let button_state = if pressed { smithay::backend::input::ButtonState::Pressed } else { smithay::backend::input::ButtonState::Released };
        pointer.button(state, &ButtonEvent { button, state: button_state, serial: SERIAL_COUNTER.next_serial(), time: 110 });
        pointer.frame(state);
    }
}

/// A left thumb scrolling as a session sends it, a right one resting on its pad if `hover`: a finger
/// scroll every frame at the room's 72 a second, `dy` in all over `seconds`, and its end a quarter
/// of a second after the last. The right thumb moves the pointer a little every frame.
struct ThumbsScroll {
    at: (f64, f64),
    dx: f64,
    dy: f64,
    seconds: f64,
    hover: bool,
    /// Whether its end is told (`axis_stop`) a quarter of a second after the last scroll.
    stop: bool,
    began: std::time::Instant,
    last: f64,
    ended: bool,
    /// Kept to the way it began, as the Mac's room keeps a trackpad's swipe.
    rails: Option<spatiand_input::Rails>,
}

impl ThumbsScroll {
    fn new(at: (f64, f64), dx: f64, dy: f64, seconds: f64, hover: bool, stop: bool) -> Self {
        ThumbsScroll { at, dx, dy, seconds, hover, stop, began: std::time::Instant::now(), last: 0.0, ended: false, rails: None }
    }

    fn railed(mut self, rails: bool) -> Self {
        self.rails = rails.then(spatiand_input::Rails::default);
        self
    }

    /// Its end has been sent, and a little more has gone by.
    fn over(&self) -> bool {
        self.ended && self.began.elapsed().as_secs_f64() > self.seconds + 0.6
    }

    /// Called as often as anything is; does a frame's worth when one is due.
    fn frame(&mut self, state: &mut Spatiand, windows: &[crate::scene::WindowQuad]) {
        use smithay::backend::input::{Axis, AxisSource};
        use smithay::input::pointer::{AxisFrame, MotionEvent};
        use smithay::utils::{Point, SERIAL_COUNTER};
        let elapsed = self.began.elapsed().as_secs_f64();
        if elapsed - self.last < 1.0 / 72.0 {
            return;
        }
        let Some(window) = chosen_window(state, windows) else { return };
        let Some(pointer) = state.seat.get_pointer() else { return };
        let time = (elapsed * 1000.0) as u32 + 1000;
        if self.hover {
            // A thumb at rest is never quite still.
            let location = Point::from((
                self.at.0 * window.pixels.0 as f64 + (elapsed * 40.0).sin() * 0.5,
                self.at.1 * window.pixels.1 as f64 + (elapsed * 31.0).cos() * 0.5,
            ));
            let focus = Some((window.surface.clone(), Point::from((0.0, 0.0))));
            pointer.motion(state, focus, &MotionEvent { location, serial: SERIAL_COUNTER.next_serial(), time });
            pointer.frame(state);
        }
        if self.last < self.seconds {
            let part = (elapsed.min(self.seconds) - self.last) / self.seconds;
            let (dx, dy) = match self.rails.as_mut() {
                Some(rails) => rails.step(self.dx * part, self.dy * part, std::time::Instant::now()),
                None => (self.dx * part, self.dy * part),
            };
            if (dx, dy) != (0.0, 0.0) {
                let mut frame = AxisFrame::new(time).source(AxisSource::Finger);
                if dy != 0.0 {
                    frame = frame.value(Axis::Vertical, dy);
                }
                if dx != 0.0 {
                    frame = frame.value(Axis::Horizontal, dx);
                }
                pointer.axis(state, frame);
                pointer.frame(state);
            }
        } else if elapsed >= self.seconds + 0.25 && !self.ended {
            self.ended = true;
            if self.stop {
                pointer.axis(state, AxisFrame::new(time).source(AxisSource::Finger).stop(Axis::Vertical).stop(Axis::Horizontal));
                pointer.frame(state);
            }
        }
        self.last = elapsed;
    }
}

/// An application's notification on the card (`crate::notifications`, Linux's alone).
fn notification_showing() -> bool {
    #[cfg(target_os = "linux")]
    return crate::notifications::showing();
    #[cfg(not(target_os = "linux"))]
    false
}

fn notification_pressed() {
    #[cfg(target_os = "linux")]
    crate::notifications::pressed();
}

/// A `figure` step ([`Scripted::Figure`], [`Scripted::FigureBack`]): the assistant's figure
/// placed for the frame as a session places it, then pressed, dragged and let go through the
/// room's own calls -- what each backend does with its pointer -- and where the buddy put it
/// kept in `prefs` as a session keeps it.
fn figure_step(
    renderer: &mut GlesRenderer,
    scene: &Scene,
    windows: &[crate::scene::WindowQuad],
    head: DQuat,
    stereo: &StereoConfig,
    prefs: &mut crate::prefs::Prefs,
    step: &Scripted,
) {
    use glam::DVec4;
    let eye = spatiand_render::eye_for(EyeSide::Left, head, DVec3::ZERO, stereo);
    let fov = (stereo.h_fov_deg, stereo.v_fov_deg());
    let place = |renderer: &mut GlesRenderer, prefs: &crate::prefs::Prefs| {
        let _ = renderer.with_context(|gl| unsafe {
            scene.prepare_avatar(gl, head, &[eye], fov, spatiand_render::pip::Corner::default(), windows, &prefs.figure_places)
        });
    };
    scene.avatar_arrive();
    place(renderer, prefs);
    scene.settle_avatar(std::time::Duration::from_secs(30));
    scene.avatar_arrive();
    place(renderer, prefs);
    let vp = eye.view_projection().as_dmat4();
    let inverse = vp.inverse();
    // A ray from the eye through the view at `(u, v)`, fractions of it from its top left.
    let ray_at = |(u, v): (f64, f64)| {
        let (x, y) = (2.0 * u - 1.0, 1.0 - 2.0 * v);
        let (near, far) = (inverse * DVec4::new(x, y, -1.0, 1.0), inverse * DVec4::new(x, y, 1.0, 1.0));
        spatiand_render::Ray { origin: eye.position, direction: (far.truncate() / far.w - near.truncate() / near.w).normalize() }
    };
    let Some(stand) = scene.avatar_stand() else {
        log::warn!("figure: there is no figure to press");
        return;
    };
    let c = vp * stand.middle.extend(1.0);
    let middle = ((c.x / c.w + 1.0) * 0.5, (1.0 - c.y / c.w) * 0.5);
    log::info!("figure: stands at {:.3}, {:.3} of the view, {:.2} m away, {:.3} m tall", middle.0, middle.1, stand.middle.length(), stand.tall);
    match step {
        Scripted::FigureBack => {
            for _ in 0..2 {
                let ray = ray_at(middle);
                if !scene.avatar_hit(&ray) {
                    log::warn!("figure: the press missed it");
                    return;
                }
                if let Some(put) = scene.avatar_press(&ray) {
                    log::info!("figure: put back: {put:?}");
                    prefs.put_figure(put);
                }
                if let Some(put) = scene.avatar_let_go() {
                    prefs.put_figure(put);
                }
                std::thread::sleep(std::time::Duration::from_millis(120));
            }
        }
        Scripted::Figure { from, by } => {
            let from = from.unwrap_or(middle);
            let to = (from.0 + by.0, from.1 + by.1);
            let ray = ray_at(from);
            if !scene.avatar_hit(&ray) {
                log::warn!("figure: a press at {from:?} is not on it");
                return;
            }
            if let Some(put) = scene.avatar_press(&ray) {
                prefs.put_figure(put);
            }
            for k in 1..=24 {
                let f = k as f64 / 24.0;
                scene.avatar_drag(&ray_at((from.0 + (to.0 - from.0) * f, from.1 + (to.1 - from.1) * f)));
                place(renderer, prefs);
                std::thread::sleep(std::time::Duration::from_millis(16));
            }
            match scene.avatar_let_go() {
                Some(put) => {
                    log::info!("figure: let go at {:.3}, {:.3}: {put:?}", to.0, to.1);
                    prefs.put_figure(put);
                }
                None => log::info!("figure: let go where it was taken"),
            }
        }
        _ => {}
    }
    scene.avatar_arrive();
    place(renderer, prefs);
}

fn act_scripted(state: &mut Spatiand, windows: &[crate::scene::WindowQuad], step: &Scripted, at: &mut (f64, f64)) {
    use smithay::backend::input::{Axis, AxisSource};
    use smithay::input::pointer::AxisFrame;
    log::info!("step: {step:?}");
    match step {
        Scripted::RoomUp => {
            *at = (2.0, 0.5);
            pointer_event_on(state, windows, *at, None, true);
            pointer_event_on(state, windows, *at, Some((crate::pointer::BTN_LEFT, false)), true);
        }
        // Done by the steps' loop, which has to keep the room going while the file plays; and the
        // figure there too, which wants the renderer.
        Scripted::Dictate(_) | Scripted::Describe | Scripted::Figure { .. } | Scripted::FigureBack => {}
        Scripted::Notice => {
            if crate::install::asking() {
                crate::install::accept();
            } else if cfg!(target_os = "linux") && notification_showing() {
                notification_pressed();
            } else {
                log::warn!("notice: the card is not asking anything");
            }
        }
        Scripted::Click(u, v, button) => {
            *at = (*u, *v);
            pointer_event(state, windows, *at, Some((*button, true)));
            pointer_event(state, windows, *at, Some((*button, false)));
        }
        Scripted::ClickAt(path) => {
            let told = std::fs::read_to_string(path).unwrap_or_default();
            let n: Vec<f64> = told.trim().split(',').filter_map(|n| n.trim().parse().ok()).collect();
            match n.as_slice() {
                [u, v] => {
                    log::info!("clickat: {u:.4},{v:.4} from {path}");
                    *at = (*u, *v);
                    pointer_event(state, windows, *at, Some((crate::pointer::BTN_LEFT, true)));
                    pointer_event(state, windows, *at, Some((crate::pointer::BTN_LEFT, false)));
                }
                _ => log::warn!("clickat: {path} holds no u,v ({told:?})"),
            }
        }
        Scripted::Move(u, v) => {
            *at = (*u, *v);
            pointer_event(state, windows, *at, None);
        }
        Scripted::Down(u, v) => {
            *at = (*u, *v);
            pointer_event(state, windows, *at, Some((crate::pointer::BTN_LEFT, true)));
        }
        Scripted::Up(u, v) => {
            *at = (*u, *v);
            pointer_event(state, windows, *at, Some((crate::pointer::BTN_LEFT, false)));
        }
        Scripted::Button(pressed) => {
            use smithay::input::pointer::ButtonEvent;
            use smithay::utils::SERIAL_COUNTER;
            let Some(pointer) = state.seat.get_pointer() else { return };
            let button_state = if *pressed { smithay::backend::input::ButtonState::Pressed } else { smithay::backend::input::ButtonState::Released };
            pointer.button(state, &ButtonEvent { button: crate::pointer::BTN_LEFT, state: button_state, serial: SERIAL_COUNTER.next_serial(), time: 110 });
            pointer.frame(state);
        }
        Scripted::Drag(a, b, c, d) => {
            pointer_event(state, windows, (*a, *b), Some((crate::pointer::BTN_LEFT, true)));
            for i in 1..=12 {
                let t = i as f64 / 12.0;
                pointer_event(state, windows, (a + (c - a) * t, b + (d - b) * t), None);
            }
            *at = (*c, *d);
            pointer_event(state, windows, *at, Some((crate::pointer::BTN_LEFT, false)));
        }
        Scripted::Shaky(u, v, degrees, clicks) => {
            *at = (*u, *v);
            shaky_clicks(state, windows, *at, *degrees, *clicks);
        }
        // The room's own side, done by the steps' loop with the shell and the scene: see `Session`.
        Scripted::RoomMenu(_)
        | Scripted::Wheel(..)
        | Scripted::Control(_)
        | Scripted::Command(_)
        | Scripted::Head(..)
        | Scripted::View(_)
        | Scripted::RightView(_)
        | Scripted::RoomAim(_)
        | Scripted::RoomClick
        | Scripted::RoomRClick
        | Scripted::HudRow(_)
        | Scripted::Glasses(_) => {}
        // Done frame by frame by the steps' loop, after the pointer is put there.
        Scripted::Thumbs(..) | Scripted::Fingers(..) => pointer_event(state, windows, *at, None),
        Scripted::AxisStop => {
            pointer_event(state, windows, *at, None);
            let Some(pointer) = state.seat.get_pointer() else { return };
            pointer.axis(state, AxisFrame::new(120).source(AxisSource::Finger).stop(Axis::Vertical).stop(Axis::Horizontal));
            pointer.frame(state);
        }
        Scripted::Scroll(dx, dy) => {
            pointer_event(state, windows, *at, None);
            let Some(pointer) = state.seat.get_pointer() else { return };
            let mut frame = AxisFrame::new(120).source(AxisSource::Wheel);
            if *dx != 0.0 {
                frame = frame.value(Axis::Horizontal, *dx);
            }
            if *dy != 0.0 {
                frame = frame.value(Axis::Vertical, *dy);
            }
            pointer.axis(state, frame);
            pointer.frame(state);
        }
        Scripted::Size(w, h) => {
            if let Some(window) = chosen_window(state, windows).map(|w| w.window.clone()) {
                state.request_size(&window, (*w, *h).into());
                log::info!("asked the window to be {w}x{h}");
            }
        }
        Scripted::Pinch(scale, ends) => {
            pointer_event(state, windows, *at, None);
            let window = chosen_window(state, windows).map(|w| w.window.clone());
            let taken = window.is_some_and(|w| crate::xr::tell_window_pinch(state, &w, *scale as f32));
            if !taken && !*ends {
                use smithay::input::pointer::GesturePinchBeginEvent;
                if let Some(pointer) = state.seat.get_pointer() {
                    let event = GesturePinchBeginEvent { serial: smithay::utils::SERIAL_COUNTER.next_serial(), time: 100, fingers: 2 };
                    pointer.gesture_pinch_begin(state, &event);
                    HELD_PINCH.with(|h| h.set(Some((*scale, std::time::Instant::now()))));
                }
            } else if !taken {
                standard_pinch(state, *scale);
            }
            let whose = match (taken, crate::embed::pointer_inside(state)) {
                (true, _) => "the window zooms its content",
                (false, true) => "sent as the standard pinch to the page in the window's place",
                (false, false) => "sent as the standard pinch",
            };
            log::info!("pinch {scale}: {whose}{}", if *ends { "" } else { ", the fingers kept on" });
        }
        Scripted::PinchEnd => {
            use smithay::input::pointer::GesturePinchEndEvent;
            if let (Some((by, began)), Some(pointer)) = (HELD_PINCH.with(|h| h.take()), state.seat.get_pointer()) {
                let time = 100 + began.elapsed().as_millis() as u32;
                let event = GesturePinchEndEvent { serial: smithay::utils::SERIAL_COUNTER.next_serial(), time, cancelled: false };
                pointer.gesture_pinch_end(state, &event);
                log::info!("pinch: the fingers lifted, spread {:.3}", held_pinch_scale(by, began));
            }
        }
        Scripted::Key(held, code) => {
            if let Some(window) = chosen_window(state, windows).map(|w| w.window.clone()) {
                state.focus_window(&window);
            }
            for m in held {
                key_event(state, *m, true);
            }
            key_event(state, *code, true);
            key_event(state, *code, false);
            for m in held.iter().rev() {
                key_event(state, *m, false);
            }
        }
        Scripted::Type(text) => {
            if let Some(window) = chosen_window(state, windows).map(|w| w.window.clone()) {
                state.focus_window(&window);
            }
            // What has no key -- "é", "日本", an emoji -- as text, as the room types it
            // (`crate::typed_text`), a run at a time.
            let mut keyless = String::new();
            let mut chars = text.chars().peekable();
            while let Some(c) = chars.next() {
                let Some((code, shift)) = us_key(c) else {
                    if c.is_control() {
                        log::warn!("type: no key for {c:?}");
                        continue;
                    }
                    keyless.push(c);
                    if chars.peek().is_none_or(|&next| us_key(next).is_some() || next.is_control()) {
                        let seat = state.seat.clone();
                        if !crate::typed_text::type_text(&seat, state, &keyless, 300) {
                            log::warn!("type: {} characters could not all be typed", keyless.chars().count());
                        }
                        keyless.clear();
                    }
                    continue;
                };
                if shift {
                    key_event(state, 42, true);
                }
                key_event(state, code, true);
                key_event(state, code, false);
                if shift {
                    key_event(state, 42, false);
                }
            }
        }
        Scripted::Hold(code, down) => key_event(state, *code, *down),
        Scripted::Ray(u, v, button) => {
            *at = (*u, *v);
            ray_step(state, windows, *at, *button);
        }
        Scripted::OpenLink(address) => {
            let answer = crate::own::open_link(state, address, None);
            log::info!("openlink: {answer}");
        }
        Scripted::Place(yaw, radius) => {
            if let Some(window) = chosen_window(state, windows).map(|w| w.window.clone()) {
                if let Some(mut placement) = state.layout.get(&window) {
                    placement.yaw = yaw.to_radians();
                    placement.radius = radius.unwrap_or(crate::window::Placement::default().radius);
                    state.layout.set(&window, placement);
                    log::info!("placed the window {yaw} degrees round, {:.2} m away", placement.radius);
                }
            }
        }
        Scripted::Places => {
            let places: Vec<serde_json::Value> = state
                .space
                .elements()
                .filter_map(|window| {
                    let p = state.layout.get(window)?;
                    Some(serde_json::json!({
                        "title": state.display_title(window),
                        "yaw": p.yaw.to_degrees(),
                        "pitch": p.pitch.to_degrees(),
                        "radius": p.radius,
                        "width": p.width,
                        "hidden": state.layout.is_hidden(window),
                        "room": Spatiand::is_environment(window),
                    }))
                })
                .collect();
            log::info!("places: {}", serde_json::Value::Array(places));
        }
        Scripted::Drawn => {
            use smithay::backend::renderer::utils::{with_renderer_surface_state, CommitCounter};
            use smithay::reexports::wayland_server::{backend::ObjectId, Resource};
            use smithay::wayland::seat::WaylandFocus;
            thread_local! {
                /// Each surface's count of pictures at the last `drawn`, and when that was.
                static DRAWN: std::cell::RefCell<(Option<std::time::Instant>, std::collections::HashMap<ObjectId, CommitCounter>)> = Default::default();
            }
            DRAWN.with(|drawn| {
                let mut drawn = drawn.borrow_mut();
                let now = std::time::Instant::now();
                let seconds = drawn.0.map(|then| now.duration_since(then).as_secs_f64());
                let mut counted = std::collections::HashMap::new();
                let windows: Vec<serde_json::Value> = state
                    .space
                    .elements()
                    .filter_map(|window| {
                        let surface = window.wl_surface()?.into_owned();
                        let count = with_renderer_surface_state(&surface, |s| s.current_commit())?;
                        let before = drawn.1.get(&surface.id()).copied().unwrap_or_default();
                        counted.insert(surface.id(), count);
                        let away = window
                            .toplevel()
                            .is_some_and(|t| t.with_pending_state(|s| s.states.contains(smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State::Suspended)));
                        Some(serde_json::json!({
                            "title": state.display_title(window),
                            "pictures": count.distance(Some(before)),
                            "seconds": seconds,
                            "hidden": state.layout.is_hidden(window),
                            "away": away,
                            "room": Spatiand::is_environment(window),
                        }))
                    })
                    .collect();
                *drawn = (Some(now), counted);
                log::info!("drawn: {}", serde_json::Value::Array(windows));
            });
        }
        Scripted::Pad(fingers, deep) => pad_press(state, windows, *at, *fingers, *deep),
        Scripted::Clipboard => crate::control::read_clipboard(state, |line| log::info!("clipboard: {line}")),
        Scripted::Wait(_) | Scripted::WaitFor(_) | Scripted::Pace(_) | Scripted::Dump(_) | Scripted::Window(_) | Scripted::Resize(..) => {}
    }
}

/// A trackpad's press on the chosen window where the pointer is, as a Mac's trackpad gives it to
/// the room: the click down for a few frames, the deep click on top of it if `deep`, then both
/// let go -- through the room's own controls at its frame rate: the press routed
/// (`Controls::route_pad_press`, here never on the room's own things), the window's application's
/// layout from the store, its keys pressed in order on the seat. The click the press makes -- the
/// left button, or the right with two fingers, as macOS makes them -- reaches the window unless
/// the layout has that press instead. What happened is logged as `pad:` lines.
fn pad_press(state: &mut Spatiand, windows: &[crate::scene::WindowQuad], at: (f64, f64), fingers: u8, deep: bool) {
    use spatiand_input::{ControllerState, PadPress};
    thread_local! {
        static CONTROLS: std::cell::RefCell<Option<crate::controls::Controls>> = const { std::cell::RefCell::new(None) };
    }
    let Some(window) = chosen_window(state, windows).map(|w| w.window.clone()) else {
        log::warn!("pad: no window to press on");
        return;
    };
    state.focus_window(&window);
    let app = crate::controls::app_key(state.pid_of(&window), state.app_id_of(&window).as_deref());
    let press = |deep| Some(PadPress { fingers, deep });
    let mut frames = vec![press(false); 3];
    if deep {
        frames.extend([press(true); 4]);
    }
    frames.extend([press(false); 2]);
    frames.extend([None; 4]);
    let button = if fingers == 2 { crate::pointer::BTN_RIGHT } else { crate::pointer::BTN_LEFT };
    CONTROLS.with(|cell| {
        let mut cell = cell.borrow_mut();
        let controls = cell.get_or_insert_with(crate::controls::Controls::without_devices);
        controls.focus(app.clone(), "the chosen window");
        let mut was_down = false;
        let mut held_back = false;
        for p in frames {
            let controller = ControllerState { pad_press: p, reports_pad_presses: true, ..ControllerState::default() };
            let snapshot = controls.gather(Some(&controller));
            let clicked = p.is_some();
            let (right, left) = controls.route_pad_press(p, || false, clicked && fingers != 2, clicked && fingers == 2);
            let down = right || left;
            if clicked && !down && !was_down && !held_back {
                held_back = true;
                log::info!("pad: {fingers} fingers: the click is held back for {app:?}'s layout");
            }
            if down != was_down {
                log::info!("pad: {fingers} fingers: button {button:#x} {}", if down { "down" } else { "up" });
                pointer_event(state, windows, at, Some((button, down)));
                was_down = down;
            }
            let delivery = controls.step(&snapshot, false);
            for (code, pressed) in &delivery.keys {
                // The volume's are the room's (`volume_keys`), and here turn nothing.
                if let Some(key) = crate::volume_keys::Volume::of(*code) {
                    log::info!("pad: volume {key:?} {}", if *pressed { "down" } else { "up" });
                    continue;
                }
                log::info!("pad: key {code} {}", if *pressed { "down" } else { "up" });
                key_event(state, *code, *pressed);
            }
            for command in &delivery.commands {
                log::info!("pad: command {command:?}");
            }
            std::thread::sleep(std::time::Duration::from_millis(14));
        }
    });
}

/// A window's texture, read straight back and written as a PNG: the application's own
/// picture, with no room around it.
fn dump_texture(renderer: &mut GlesRenderer, tex: u32, size: (u32, u32), path: &str) -> Result<(), Box<dyn std::error::Error>> {
    let (tw, th) = (size.0 as i32, size.1 as i32);
    let raw = renderer.with_context(|gl| unsafe {
        gl.BindTexture(ffi::TEXTURE_2D, tex);
        let mut fbo = 0;
        gl.GenFramebuffers(1, &mut fbo);
        gl.BindFramebuffer(ffi::FRAMEBUFFER, fbo);
        gl.FramebufferTexture2D(ffi::FRAMEBUFFER, ffi::COLOR_ATTACHMENT0, ffi::TEXTURE_2D, tex, 0);
        let mut raw = Vec::new();
        if gl.CheckFramebufferStatus(ffi::FRAMEBUFFER) == ffi::FRAMEBUFFER_COMPLETE {
            if tw > 0 && th > 0 {
                raw = vec![0u8; (tw * th * 4) as usize];
                gl.ReadPixels(0, 0, tw, th, ffi::RGBA, ffi::UNSIGNED_BYTE, raw.as_mut_ptr() as *mut _);
            }
        }
        gl.BindFramebuffer(ffi::FRAMEBUFFER, 0);
        gl.DeleteFramebuffers(1, &fbo);
        raw
    })?;
    if raw.is_empty() {
        return Err("the texture could not be read".into());
    }
    image::save_buffer(path, &raw, tw as u32, th as u32, image::ColorType::Rgba8)?;
    log::info!("dumped the window ({tw}x{th}) to {path}");
    Ok(())
}

/// `SPATIAND_SNAPSHOT_TOUCH=<seconds>[,no]`: SpatiKey's service answering at the room's own
/// socket (`SPATIKEY_SOCKET`, which then must be set) as the Mac's does -- in the room's process,
/// its cards in this room, by the hook the Mac's guard uses -- with Touch ID stood in for by a
/// wait of that many seconds, then a yes (or a no). The vault is a new one, in a folder of its own
/// beside the socket, its key only in this process's memory. How the card SpatiKey shows while
/// a finger is wanted is looked at with neither a finger nor a Mac: a program on the socket asks
/// (`save`, `fill`, `open`), and the frame is taken while it waits, or after.
fn stand_in_touch() {
    use spatikey_core::service::{Guard, Me, Mode, Service};
    use spatikey_core::vault::{TouchId, VaultKey};
    use spatikey_core::wire::{Code, Envelope, Refusal, Request, Who};
    use std::sync::{Arc, Mutex};

    struct StandIn {
        wait: std::time::Duration,
        yes: bool,
        key: Mutex<Option<VaultKey>>,
    }

    impl Guard for StandIn {
        fn unlock(&self, reason: &str, _touch: &TouchId, _linger_secs: u64) -> Result<VaultKey, Refusal> {
            log::info!("touch (stood in for): {reason}; answered in {:?}", self.wait);
            std::thread::sleep(self.wait);
            if !self.yes {
                return Err(Refusal::new(Code::Denied, "Touch ID was cancelled"));
            }
            self.key.lock().unwrap().clone().ok_or_else(|| Refusal::new(Code::TouchIdUnavailable, "no key"))
        }

        fn enroll(&self, key: &VaultKey) -> Result<TouchId, Refusal> {
            *self.key.lock().unwrap() = Some(key.clone());
            Ok(TouchId { vault: String::new(), public: "c3RhbmQ=".into(), blob: "c3RhbmQ=".into(), wrapped: "c3RhbmQ=".into() })
        }

        fn can_touch(&self) -> bool {
            true
        }

        fn allow_device(&self, _name: &str, _fp: &str, _code: &str) -> bool {
            false
        }

        // As the Mac's guard says it: into the room.
        fn notice(&self, text: &str) {
            if let Some(room) = spatikey_core::hooks::room() {
                room.notice(text);
            }
        }

        fn notice_briefly(&self, text: &str) {
            if let Some(room) = spatikey_core::hooks::room() {
                room.notice_briefly(text);
            }
        }
    }

    let Ok(asked) = std::env::var("SPATIAND_SNAPSHOT_TOUCH") else { return };
    let Some(socket) = std::env::var_os("SPATIKEY_SOCKET").map(PathBuf::from) else {
        log::warn!("SPATIAND_SNAPSHOT_TOUCH: set SPATIKEY_SOCKET too; never the real service's socket");
        return;
    };
    let mut parts = asked.split(',');
    let seconds: f32 = parts.next().and_then(|s| s.trim().parse().ok()).unwrap_or(10.0);
    let yes = parts.next().map(str::trim) != Some("no");
    let folder = PathBuf::from(format!("{}.vault-{}", socket.display(), std::process::id()));
    let guard = Arc::new(StandIn { wait: std::time::Duration::from_secs_f32(seconds.max(0.0)), yes, key: Mutex::new(None) });
    let me = Me { fp: "5e".repeat(32), name: "stand-in".into() };
    let service = Service::new(Mode::Approver(guard), me, folder.join("apps"), folder.join("local"));
    let setup = service.handle(1, Envelope { id: 1, who: Who::default(), request: Request::Setup { name: "stand-in".into() } });
    if let Some(e) = setup.err {
        log::warn!("SPATIAND_SNAPSHOT_TOUCH: no vault in {}: {}", folder.display(), e.message);
        return;
    }
    // Before the room's own service is started: it leaves a socket that answers to its owner.
    match spatikey_core::socket::serve(&socket, service) {
        Ok(_) => log::info!("SpatiKey stood in for at {}: a touch answers {} after {seconds}s", socket.display(), if yes { "yes" } else { "no" }),
        Err(e) => log::warn!("SPATIAND_SNAPSHOT_TOUCH: {}: {e}", socket.display()),
    }
}

/// Two computers to draw when there is no real one to ask: one there, one asleep.
fn made_up_hosts() -> (Vec<spatiand_shell::HostRow>, Vec<spatiand_shell::HostTab>) {
    use spatiand_shell::{HostRow, HostStatus, HostTab, RemoteEntry};
    let rows = vec![
        HostRow {
            label: "workshop".into(),
            address: "workshop".into(),
            status: HostStatus::Online,
        },
        HostRow {
            label: "study-pc".into(),
            address: "192.168.10.40".into(),
            status: HostStatus::Offline,
        },
    ];
    let app = |id: &str, name: &str| RemoteEntry {
        id: id.into(),
        name: name.into(),
        icon: None,
    };
    let tabs = vec![
        HostTab { note: String::new(),
            label: "workshop".into(),
            address: "workshop".into(),
            online: true,
            apps: vec![
                app("config", "Host settings"),
                app("chrome", "Chrome"),
                app("firestorm", "Firestorm"),
            ],
        },
        HostTab { note: String::new(),
            label: "study-pc".into(),
            address: "192.168.10.40".into(),
            online: false,
            apps: Vec::new(),
        },
    ];
    (rows, tabs)
}


/// `SPATIAND_SNAPSHOT_SOUND=1`: the room's sound, as the Mac's and the Beam Pro's rooms have it
/// -- the spatial audio engine, `$XDG_RUNTIME_DIR/spatiand-sound` for the applications that hand
/// their sound to the session, and each window's slot (`crate::audio::place_window_sounds`) with
/// SpatiMesh told where its windows' sinks are (`spatiand-sinks`). So where a page's sound goes
/// can be tested with no glasses and no one listening: the log says what each feed is heard as.
/// Give the room an `XDG_RUNTIME_DIR` of its own, or its sockets are the running room's.
struct SnapSound {
    #[cfg(any(target_os = "macos", target_os = "android"))]
    inner: Option<(crate::audio::Audio, Vec<(usize, std::time::Instant, Option<u32>)>)>,
}

impl SnapSound {
    fn from_env() -> SnapSound {
        #[cfg(any(target_os = "macos", target_os = "android"))]
        {
            if std::env::var("SPATIAND_SNAPSHOT_SOUND").as_deref() != Ok("1") {
                return SnapSound { inner: None };
            }
            let audio = crate::audio::Audio::new(true, spatiand_audio::Directness::default());
            if audio.is_on() {
                crate::own::sound::listen();
            }
            log::info!("snapshot: the room's sound is on (spatial audio {})", audio.is_on());
            SnapSound { inner: Some((audio, Vec::new())) }
        }
        #[cfg(not(any(target_os = "macos", target_os = "android")))]
        {
            if std::env::var("SPATIAND_SNAPSHOT_SOUND").is_ok() {
                log::warn!("SPATIAND_SNAPSHOT_SOUND: only where applications hand their sound to the session (the Mac, the Beam Pro)");
            }
            SnapSound {}
        }
    }

    fn tick(&mut self, state: &mut crate::state::Spatiand) {
        #[cfg(any(target_os = "macos", target_os = "android"))]
        if let Some((audio, awaiting)) = self.inner.as_mut() {
            crate::audio::place_window_sounds(state, audio, awaiting);
            crate::audio::say_where_sounds_go(audio);
        }
        #[cfg(not(any(target_os = "macos", target_os = "android")))]
        let _ = state;
        crate::heard::been_round();
    }
}
