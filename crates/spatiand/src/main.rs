//! Spatiand — a 3D spatial desktop.
//!
//! Two backends, and having both from the start is deliberate:
//!
//! * **winit** — runs Spatiand as an ordinary window under an existing desktop. This is the
//!   development path. A compositor that takes DRM master on the only display you have is a
//!   machine you cannot debug when the render loop breaks.
//! * **drm** — the real session: owns the glasses in side-by-side stereo and the Deck's
//!   panel as a sidecar.
//!
//! Select with `SPATIAND_BACKEND=winit|drm|headless|snapshot`. winit is in a build only when
//! asked for (`--features nested`; see Cargo.toml for why), and is what an unset
//! `SPATIAND_BACKEND` means, so a build without it says so and stops: the session's script sets
//! `drm`.

use smithay::reexports::calloop::EventLoop;
use smithay::reexports::wayland_server::{Display, DisplayHandle};

mod ai;
mod assist;
mod avatar;
mod attention;
mod audio;
mod cadence;
mod backend_drm;
mod backend_headless;
mod backend_snapshot;
#[cfg(feature = "nested")]
mod backend_winit;
mod bluetooth;
mod calib;
mod click;
mod clipboard;
mod compass;
mod control;
mod controls;
mod desk;
mod diagram;
mod dictate;
#[cfg(not(target_os = "macos"))]
mod desktop_dictation;
mod dmabuf;
mod environment;
mod figure;
mod gl;
mod heard;
mod icon;
#[cfg(not(target_os = "macos"))]
mod input_method;
mod imu_record;
mod input_map;
mod keyboard_face;
mod listen;
mod low_battery;
mod menu;
mod install;
mod notifications;
// The room's card for a platform's own notifications, one logic for all (the Deck's
// notifications, the Beam Pro's, the Mac's).
mod notices;
mod embed;
mod own;
mod page;
mod pip;
mod pointer;
mod motion;
mod pose;
mod posing;
mod sway;
mod prefs;
#[cfg(not(target_os = "android"))]
mod record;
mod remote;
mod scene;
mod screen_sleep;
mod shot;
mod shutdown;
mod window_menu;
mod startup;
mod sidecar;
mod spatikey;
mod state;
mod status;
mod system;
mod typed_text;
mod media_keys;
mod volume_keys;
mod volume_shown;
mod waiting;
mod wake;
mod window;
mod xr;
mod xwayland;

pub use state::Spatiand;

/// What the event loop carries. Split from [`Spatiand`] so the compositor state can be
/// borrowed independently of the backend during a frame.
pub struct Runtime {
    pub state: Spatiand,
    pub display_handle: DisplayHandle,
}

/// The default log filter.
///
/// Info, except for one talkative thing: smithay logs the keyboard's focus at info on every key
/// event, and for an X11 window that focus is an `X11Surface` whose `Debug` runs to four
/// kilobytes — every atom in the server, the window's hints and its state. Typing a sentence
/// buried the rest of the log. `RUST_LOG` overrides all of this as usual.
const LOG: &str = "info,smithay::input::keyboard=warn";

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(LOG)).init();

    // Installing applications from a terminal, without a session: what dropping a `.spatiapp`
    // into the room does (see `spatiand_platform::installed`).
    let args: Vec<String> = std::env::args().skip(1).collect();
    if spatiand_sync::roster::command_line(&args) {
        return;
    }
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        #[cfg(not(target_os = "macos"))]
        ["--spatikey-service"] => {
            if let Err(e) = spatikey::desktop_service() {
                eprintln!("SpatiKey's service did not start: {e}");
                std::process::exit(1);
            }
            return;
        }
        #[cfg(not(target_os = "macos"))]
        ["--dictation-service"] => {
            if let Err(e) = desktop_dictation::run() {
                eprintln!("Dictation did not start: {e}");
                let _ = std::process::Command::new("notify-send").args(["-a", "Dictation", "Dictation did not start", &e]).status();
                std::process::exit(1);
            }
            return;
        }
        #[cfg(not(target_os = "macos"))]
        ["--input-method"] => {
            if let Err(e) = input_method::run() {
                eprintln!("Spatiand's input method did not start: {e}");
                std::process::exit(1);
            }
            return;
        }
        ["--install", path] => {
            match spatiand_platform::installed::install(std::path::Path::new(path)) {
                Ok(app) => println!("installed {} in {}", app.manifest.name, app.dir.display()),
                Err(e) => {
                    eprintln!("could not install {path}: {e}");
                    std::process::exit(1);
                }
            }
            return;
        }
        ["--uninstall", id] => {
            if let Err(e) = spatiand_platform::installed::uninstall(id) {
                eprintln!("could not uninstall {id}: {e}");
                std::process::exit(1);
            }
            return;
        }
        ["--list-apps"] => {
            for app in own::list() {
                println!("{}\t{}", app.name, app.exec);
            }
            return;
        }
        _ => {}
    }

    // Before any backend, and so before anything claims the controller. The window between
    // claiming hardware and being able to hand it back is exactly the window this closes, so
    // it belongs at the top of `main` rather than inside whichever backend happens to run.
    shutdown::install();

    // Say what went wrong before dying, whatever the reason.
    //
    // A panic inside a Wayland callback cannot unwind across the C boundary, so Rust aborts
    // the process -- and the session manager restarts it, into the same abort. What that looks
    // like from outside is a screen flickering with no way in and nothing in the log, because
    // the default handler's message goes to a stderr that is never flushed. This writes it
    // through the logger and flushes, which is the difference between a mystery and a line
    // naming the file.
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log::error!("spatiand is about to die: {info}");
        use std::io::Write;
        let _ = std::io::stderr().flush();
        previous(info);
    }));

    let backend = std::env::var("SPATIAND_BACKEND").unwrap_or_else(|_| "winit".into());
    log::info!("starting spatiand ({backend} backend)");
    // Asked here, off the loop that draws for the glasses, and kept: see there.
    #[cfg(target_os = "linux")]
    let _ = std::thread::Builder::new().name("pipewire-knows".into()).spawn(|| spatiand_platform::pipewire::raw("pw-cat"));

    let mut event_loop: EventLoop<Runtime> =
        EventLoop::try_new().expect("could not create an event loop");
    let mut display: Display<Spatiand> =
        Display::new().expect("could not create a wayland display");
    let display_handle = display.handle();

    let state = Spatiand::new(&mut display, &event_loop.handle());
    let socket = state.socket_name.clone();
    let mut runtime = Runtime {
        state,
        display_handle,
    };

    match backend.as_str() {
        #[cfg(feature = "nested")]
        "winit" => {
            if let Err(e) = backend_winit::run(&mut event_loop, &mut display, &mut runtime) {
                log::error!("winit backend failed: {e}");
                std::process::exit(1);
            }
        }
        #[cfg(not(feature = "nested"))]
        "winit" => {
            log::error!(
                "this build has no nested (winit) backend: set SPATIAND_BACKEND=drm, headless or snapshot, \
                 or build with `cargo build -p spatiand --features nested`"
            );
            std::process::exit(1);
        }
        "drm" => {
            let ran = backend_drm::run(&mut event_loop, &mut display, &mut runtime);
            // A recording going when the session left was stopped with it: its file is
            // finished before the process ends.
            record::wait_finished(std::time::Duration::from_secs(4));
            if let Err(e) = ran {
                log::error!("drm backend failed: {e}");
                std::process::exit(1);
            }
        }
        // Everything but the pictures, for tests driven through the control socket.
        "headless" => {
            if let Err(e) = backend_headless::run(&mut event_loop, &mut display, &mut runtime) {
                log::error!("headless backend failed: {e}");
                std::process::exit(1);
            }
        }
        // Renders one frame to a PNG with no display, no session and no headset. The only
        // way to see a layout bug without putting the glasses on and describing it.
        "snapshot" => {
            if let Err(e) = backend_snapshot::run(&mut event_loop, &mut display, &mut runtime) {
                log::error!("snapshot backend failed: {e}");
                std::process::exit(1);
            }
        }
        other => {
            log::error!("unknown backend {other:?}; expected winit, drm, headless or snapshot");
            std::process::exit(1);
        }
    }

    // (Its X server's lock and socket with it: `crate::xwayland::stop`.)
    crate::xwayland::stop(&event_loop.handle());
    log::info!("spatiand exited (socket was {socket})");
}

/// Input is routed by `spatiand-input` once it exists; until then the nested backend needs
/// somewhere to send winit events so the window is not inert.
#[cfg(feature = "nested")]
pub fn input_stub(
    _state: &mut Spatiand,
    _event: smithay::backend::input::InputEvent<smithay::backend::winit::WinitInput>,
) {
}
