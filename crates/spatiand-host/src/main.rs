//! `spatiand-host` — applications for a headset that is somewhere else.
//!
//! It runs applications on a machine with a GPU and sends each window to a Spatiand session,
//! one encoded stream per window. It is a daemon: applications belong to it, not to whoever is
//! currently watching, so a connection can come and go without anything closing.
//!
//! It is meant to be portable and small. Nothing in this crate knows what a headset is, what
//! the Deck is, or how a window is placed in a room — that is all at the other end. What it
//! needs from the machine it runs on is a render node and, for X11 applications, Xwayland.
//!
//! ```text
//! spatiand-host                      # serve
//! spatiand-host --list               # what the catalogue holds
//! spatiand-host --fingerprint        # what this host is
//! spatiand-host --pair               # pair a device with the host running here: shows a code to type on it
//! spatiand-host --paired             # who is trusted
//! spatiand-host --trust <64 hex>     # trust one by name
//! spatiand-host --forget <its name>   # and undo it, on every machine
//! spatiand-host --devices             # the owner's devices, on every machine
//! spatiand-host --run <id>           # start an application and report its frames, no network
//! spatiand-host --run <id> --encode /tmp/out.hevc   # ...and encode them to a file
//! ```

mod apps;
mod budget;
mod bus;
mod appcontrol;
mod audio;
mod awake;
mod away;
mod beside;
mod clipboard;
mod closing;
mod xwayland;
/// The X server itself: the room's file.
#[path = "../../spatiand/src/x_server.rs"]
mod x_server;
mod compose;
mod control;
mod displays;
mod ended;
mod encode;
mod folders;
mod gpu;
mod input;
mod links;
mod menus;
mod microphone;
mod voice;
mod xr;
mod disk;
mod kept;
mod net;
mod nodes;
mod pace;
mod places;
mod pad;
mod pair;
mod pointer;
// What an application has the pointer look like is read here as the room reads its own applications'.
#[path = "../../spatiand/src/pointer_picture.rs"]
mod pointer_picture;
/// Where a menu goes: the room's file.
#[path = "../../spatiand/src/popup_place.rs"]
mod popup_place;
mod portal;
mod pose;
mod proof;
mod route;
mod sizing;
mod state;
mod wake;
mod whose;
// **This machine's notifications, for the buddy looking at it from somewhere else.** The room's
// own server for them, the same file: it answers `org.freedesktop.Notifications` where nobody
// does and watches the bus where a desktop has the name, and what is on its card is said to the
// session (`HostMessage::Notice`), which shows it on its own -- as a Mac host says its banners.
#[allow(dead_code)]
#[path = "../../spatiand/src/typed_text.rs"]
mod typed_text;
mod notices;
#[allow(dead_code)]
#[path = "../../spatiand/src/notifications.rs"]
mod notifications;

use std::collections::HashMap;
use std::time::{Duration, Instant};

use smithay::backend::renderer::gles::GlesRenderer;
use smithay::reexports::calloop::EventLoop;
use smithay::reexports::wayland_server::Display;

use compose::Composer;
use encode::{Coded, Encoder};
use net::{FromSession, Net, ToSession};
use pace::{Attention, Pacer, Rates};
use portal::log_sparingly;
use spatiand_stream::control::link_for_log;
use spatiand_stream::transport::Trust;
use spatiand_stream::pairing::{Verdict, Window};
use spatiand_stream::{Fingerprint, Gate};
use spatiand_stream::{Catalog, Codec, HostMessage, Identity, WindowId, WindowInfo};


fn main() {
    let begun = Begun::now();
    // An installed release's launcher (dist/spatiand-host.sh) may have put libraries this system
    // lacks on the search path. This program has them loaded by now; the applications it starts
    // are the system's own and get the path as it was.
    if let Some(was) = std::env::var_os("SPATIAND_HOST_LIBRARY_PATH_WAS") {
        if was.is_empty() {
            std::env::remove_var("LD_LIBRARY_PATH");
        } else {
            std::env::set_var("LD_LIBRARY_PATH", was);
        }
        std::env::remove_var("SPATIAND_HOST_LIBRARY_PATH_WAS");
    }
    own_runtime_folder();
    let args: Vec<String> = std::env::args().skip(1).collect();
    // `--check` answers a person at a terminal: only what went wrong, not the renderer's account
    // of itself.
    // Otherwise as the room does (`LOG` in its main.rs): smithay tells who has the keyboard at each key, and of an X11 window
    // that is four kilobytes with its title in them, which may be a letter's or a page's.
    let said = if args.iter().any(|a| a == "--check") { "error" } else { "info,smithay::input::keyboard=warn" };
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(said)).init();
    let value = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let flag = |name: &str| args.iter().any(|a| a == name);

    let config_dir = pair::Paired::path()
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| ".".into());
    let identity = match Identity::load_or_create(&config_dir) {
        Ok(identity) => identity,
        Err(e) => {
            log::error!("{e}");
            std::process::exit(1);
        }
    };
    let paired_path = pair::Paired::path();
    let mut paired = pair::Paired::load(&paired_path);

    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if spatiand_sync::roster::command_line(&arguments) {
        return;
    }
    if flag("--fingerprint") {
        println!("{}", identity.fingerprint());
        return;
    }
    if flag("--paired") {
        if paired.is_empty() {
            println!("nothing paired yet; run --pair with the headset ready");
        }
        for fingerprint in paired.fingerprints() {
            println!("{fingerprint}");
        }
        return;
    }
    if let Some(text) = value("--trust") {
        match text.parse() {
            Ok(fingerprint) => {
                let new = paired.trust(&fingerprint);
                spatiand_sync::roster::Roster::open_default().pair(&fingerprint.to_string(), "", "");
                if let Err(e) = paired.save(&paired_path) {
                    log::error!("could not write {}: {e}", paired_path.display());
                    std::process::exit(1);
                }
                println!(
                    "{} {fingerprint}",
                    if new { "trusting" } else { "already trusted" }
                );
            }
            Err(e) => {
                log::error!("{e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if let Some(which) = value("--forget") {
        // By its name on the list, from every machine; or as only this host knows it.
        let listed = spatiand_sync::roster::Roster::open_default().remove(&which);
        let (key, said) = match &listed {
            Ok(entry) => (entry.fp.clone(), entry.label()),
            Err(_) => (which.clone(), which.clone()),
        };
        match paired.forget(&key).or_else(|e| if listed.is_ok() { Ok(key.clone()) } else { Err(listed.as_ref().err().cloned().unwrap_or(e)) }) {
            Ok(_) => {
                if let Err(e) = paired.save(&paired_path) {
                    log::error!("could not write {}: {e}", paired_path.display());
                    std::process::exit(1);
                }
                println!("forgot {said}, on every machine of yours as they sync");
            }
            Err(e) => {
                log::error!("{e}");
                std::process::exit(1);
            }
        }
        return;
    }

    if flag("--check") {
        check();
        return;
    }

    // The host that is running is asked, whose applications go on: as a service, mostly. Where there is
    // none, this does not become one: it would have the port, and the service that was about to listen
    // there would not.
    if flag("--pair") {
        let paired = control::pair_with_running_host().unwrap_or_else(|| {
            eprintln!(
                "No host is running here (nobody listens at {}), so there is none to pair with.\n\
                 Start it: `systemctl --user start spatiand-host`, or `spatiand-host` in another terminal. One that has \
                 just been started takes a moment. Then run this again.",
                control::path().display()
            );
            false
        });
        std::process::exit(if paired { 0 } else { 1 });
    }

    let library = Library::load(&paired_path);
    if flag("--list") {
        println!("{}", library.own.catalog.display());
        for app in &library.served.apps {
            println!(
                "  {:<20} {:<24} {:?}/{:?}",
                app.id, app.name, app.kind, app.eyes
            );
        }
        if library.served.apps.is_empty() {
            println!("  (nothing yet)");
        }
        return;
    }

    let options = Options {
        run: value("--run"),
        seconds: value("--seconds").and_then(|v| v.parse().ok()).unwrap_or(20),
        encode_to: value("--encode"),
        port: value("--port")
            .and_then(|v| v.parse().ok())
            .unwrap_or(library.settings.port),
        // `--run` on its own is the offline check: start an application, watch it draw, and
        // involve no network at all.
        serve: !flag("--no-serve"),
    };

    if let Err(e) = run_host(library, options, identity, paired) {
        log::error!("{e}");
        std::process::exit(1);
    }
    if AGAIN.load(std::sync::atomic::Ordering::Relaxed) && !STOP.load(std::sync::atomic::Ordering::Relaxed) {
        log::error!("this host could not begin anew: {}", begun.again());
        std::process::exit(1);
    }
}

/// Where this program was when it started. **Asked of the system once**, before anything else is done: what is installed
/// over a running host takes the folder's name, and the one that it runs from is moved aside and removed. The system's
/// answer goes with that; what is beside this program is to be looked for where the new ones are.
fn program() -> std::io::Result<std::path::PathBuf> {
    static AT: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    match AT.get() {
        Some(at) => Ok(at.clone()),
        None => std::env::current_exe().map(|at| AT.get_or_init(|| at).clone()),
    }
}

/// How this program was started, for it to be started the same way again, in its own place: as the same process, so that
/// whoever looks after it goes on doing so.
struct Begun {
    program: std::io::Result<std::path::PathBuf>,
    /// Which are changed for the applications as it starts ([`main`]).
    libraries: [(&'static str, Option<std::ffi::OsString>); 2],
}

impl Begun {
    fn now() -> Begun {
        Begun { program: program(), libraries: ["LD_LIBRARY_PATH", "SPATIAND_HOST_LIBRARY_PATH_WAS"].map(|name| (name, std::env::var_os(name))) }
    }

    /// This returns only if it could not be.
    fn again(self) -> std::io::Error {
        use std::os::unix::process::CommandExt;
        let program = match self.program {
            Ok(program) => program,
            Err(e) => return e,
        };
        let mut command = std::process::Command::new(program);
        command.args(std::env::args_os().skip(1));
        for (name, was) in self.libraries {
            match was {
                Some(was) => command.env(name, was),
                None => command.env_remove(name),
            };
        }
        command.exec()
    }
}

/// The catalogue as it is served, and the host's settings: as they were when the host began, and then as [`disk`] finds
/// them.
struct Library {
    /// What is sent: the settings app first, then the file's entries, each with its icon
    /// rendered.
    served: Catalog,
    settings: spatiand_host_catalog::Settings,
    own: disk::Own,
}

impl Library {
    /// (A list of the trusted that is read before this is read again.)
    fn load(paired: &std::path::Path) -> Library {
        let (catalog, settings) = (spatiand_host_catalog::catalog_path(), spatiand_host_catalog::settings_path());
        let modified = spatiand_host_catalog::modified;
        let seen = [None, modified(&catalog), modified(&settings)];
        Library {
            served: read_catalog(&catalog).unwrap_or_default(),
            settings: read_settings(&settings).unwrap_or_default(),
            own: disk::Own { paired: paired.to_path_buf(), catalog, settings, seen, no_applications: false },
        }
    }

    /// This machine keeps settings in step and offers no applications. See [`open_renderer`].
    fn offer_no_applications(&mut self) {
        self.own.no_applications = true;
        self.served = Catalog::default();
    }

    fn rates(&self, current: Rates) -> Rates {
        Rates {
            max_fps: self.settings.max_fps,
            ..current
        }
    }
}

/// The catalogue that is on the disk, as it is served. None where it cannot be read: what was there is served on, as a
/// file saved half-edited by hand should not empty the launcher.
fn read_catalog(path: &std::path::Path) -> Option<Catalog> {
    let catalog = match spatiand_host_catalog::load_catalog(path) {
        Ok(catalog) => catalog,
        Err(e) => {
            log::error!("{e}; keeping the catalogue as it was");
            return None;
        }
    };
    let entries = spatiand_platform::scan();
    let mut apps = Vec::new();
    if let Some(settings) = program()
        .ok()
        .and_then(|exe| spatiand_host_catalog::settings_app(&exe))
    {
        apps.push(settings);
    } else {
        log::warn!("spatiand-host-config is not beside this program; no settings app to offer");
    }
    apps.extend(catalog.apps);
    for app in &mut apps {
        app.icon_png = spatiand_host_catalog::icons::icon_png(app, &entries);
    }
    let with_icons = apps.iter().filter(|a| a.icon_png.is_some()).count();
    log::info!(
        "catalogue: {} application(s), {with_icons} with an icon",
        apps.len()
    );
    Some(Catalog { apps })
}

fn read_settings(path: &std::path::Path) -> Option<spatiand_host_catalog::Settings> {
    match spatiand_host_catalog::load_settings(path) {
        Ok(settings) => {
            log::info!(
                "settings: {} kbit/s, {} fps, idle {} fps after {} ms",
                settings.max_kbit,
                settings.max_fps,
                settings.idle_fps,
                settings.idle_after_ms
            );
            Some(settings)
        }
        Err(e) => {
            log::error!("{e}; keeping the settings as they were");
            None
        }
    }
}

struct Options {
    run: Option<String>,
    seconds: u64,
    encode_to: Option<String>,
    port: u16,
    serve: bool,
}

/// One window's encoder, and what has been done with it.
/// How often a window's encoder may be rebuilt for a new share of the bandwidth: each rebuild
/// is a keyframe, and focus moving to and fro should not be a stutter every time.
const REBUDGET_EVERY: Duration = Duration::from_secs(3);

struct Stream {
    encoder: Encoder,
    /// The rate the encoder was built for, kbit/s, and when: a new share rebuilds it, and not
    /// more than every [`REBUDGET_EVERY`].
    kbit: u32,
    built: Instant,
    /// The frame rate the encoder was built for, which its rate control divides the bit rate
    /// by: a session with another display rebuilds it.
    fps: u32,
    /// The commit count last encoded, so an unchanged window costs nothing.
    encoded_at: u64,
    frame: u32,
    /// Set until the session has been sent a frame it can start decoding from.
    wants_keyframe: bool,
    /// When this window's next picture may be made, on the host's clock ([`Pacer::end_of_slot`]).
    not_before: Option<Duration>,
}

/// Set when the process is asked to stop.
static STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Set when a host that started without a GPU can have it: it ends, and begins anew.
static AGAIN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

extern "C" fn on_stop(_: libc::c_int) {
    STOP.store(true, std::sync::atomic::Ordering::Relaxed);
    wake::from_a_handler();
}

fn run_host(
    mut library: Library,
    options: Options,
    identity: Identity,
    mut paired: pair::Paired,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut event_loop: EventLoop<state::Host> = EventLoop::try_new()?;
    // It sleeps until something happens: what every other thread rings is there before any of them is.
    wake::listen(&event_loop.handle())?;
    let mut display: Display<state::Host> = Display::new()?;
    // What the applications say, which is read in the turn.
    wake::when_readable(&event_loop.handle(), display.backend().poll_fd().try_clone_to_owned()?)?;
    let mut host = state::Host::new(&mut display, &event_loop.handle());

    // A render node is all this needs. Scanout is what requires a DRM master, and there is
    // nothing to scan out to: the pictures leave over the network. That is also what lets the
    // host run on a machine whose desktop is in use, or on one with no desktop at all.
    //
    // **And a machine that cannot send pictures is still a host.** One with no GPU, or whose
    // GPU's driver has no encoder by VA-API that works, runs no applications and offers none; it is
    // still one of the owner's machines -- paired, on the list of their devices, and keeping
    // the applications' settings in step with every other (`spatiand_sync`), which is worth
    // having on a machine that is always on.
    let node = render_node();
    let mut codec = proof::CODECS[0];
    let was_ours = nodes::may_open(node.as_ref());
    let mut pictures = open_renderer(&node);
    // (Lent while it was being tried is as lent just after: asked for once more.)
    if pictures.is_err() && options.run.is_none() && !(was_ours && nodes::may_open(node.as_ref())) {
        match nodes::Awaited::new(&node) {
            Ok(awaited) if awaited.is_there() => pictures = open_renderer(&node),
            Ok(awaited) => begin_anew_with(awaited, &event_loop.handle())?,
            Err(e) => log::warn!("that {node} can be used is not told of here ({e}): this host is to be started again then"),
        }
    }
    let shown = pictures.as_ref().map(|pictures| pictures.said(&node)).map_err(String::clone);
    let mut renderer = match pictures {
        Ok(pictures) => {
            let renderer = pictures.renderer;
            sizing::at_most(pictures.most);
            codec = pictures.codec;
            for (codec, why) in &pictures.passed_over {
                log::warn!("this GPU's {} is passed over: {why}", codec.label());
            }
            log::info!("host renderer ready on {node}; windows are sent as {}", codec.label());
            if let Some(why) = &pictures.not_proved {
                log::warn!("whether its {} pictures decode was not proved: {why}", codec.label());
            }
            for line in nodes::to_have(&node) {
                log::info!("{line}");
            }
            host.advertise_dmabuf(&renderer);
            Some(renderer)
        }
        Err(why) => {
            if options.run.is_some() {
                return Err(format!("this machine cannot show applications: {why}").into());
            }
            log::warn!(
                "this machine cannot show applications: {why}. It keeps settings and the list of \
                 devices in step with the owner's other machines, and offers no applications{}",
                if nodes::may_open(node.as_ref()) { "" } else { " until it can use one" }
            );
            for line in nodes::to_have(&node) {
                log::warn!("{line}");
            }
            library.offer_no_applications();
            None
        }
    };
    // Asked to stop (systemd's, or Ctrl-C): the loop ends as it does by itself, so that what
    // follows it is done -- the other hosts told, of which one then holds SpatiPal's session at
    // once rather than when this one has been silent for a while. From before there is
    // anything to be taken down: the X server, whose lock and socket stay behind otherwise.
    // SAFETY: a handler that only sets a flag.
    unsafe {
        libc::signal(libc::SIGTERM, on_stop as extern "C" fn(libc::c_int) as libc::sighandler_t);
        libc::signal(libc::SIGINT, on_stop as extern "C" fn(libc::c_int) as libc::sighandler_t);
    }
    // An X server for applications that only speak X11 — Firestorm, and most games.
    if renderer.is_some() {
        xwayland::begin(&mut host);
    }
    let mut composer = Composer::new();

    let this_host = identity.fingerprint();
    let gate = std::sync::Arc::new(Gate::new(paired.fingerprints()));
    if paired.is_empty() {
        log::warn!("nothing is paired yet; run `spatiand-host --pair` with the headset ready");
    }
    // How a running host is asked to pair. Losing it costs pairing and nothing else, so a
    // failure is said and survived.
    let control = if options.serve {
        match control::Control::start() {
            Ok(control) => Some(control),
            Err(e) => {
                log::warn!("{e}; `--pair` will not reach this host");
                None
            }
        }
    } else {
        None
    };
    // **Links the applications here open, to the device**, where it opens them: only for a host
    // that shows applications and answers on its own socket -- what the opener asks.
    if control.is_some() && renderer.is_some() {
        host.links = links::Links::start(&control::path());
    }
    // The head, for applications that take the view. Losing it costs those applications their
    // head tracking and nothing else, so a failure is said and survived.
    let mut render_size: Option<std::sync::Arc<std::sync::atomic::AtomicU64>> = None;
    let poses = if options.serve {
        match pose::Poses::new() {
            Ok(poses) => {
                render_size = Some(poses.render_size());
                match poses.read_only() {
                    Ok(fd) => host.pose_fd = Some(fd),
                    Err(e) => log::warn!("{e}; applications here will not see the head"),
                }
                Some(poses)
            }
            Err(e) => {
                log::warn!("could not make the pose ring: {e}; applications here will not see the head");
                None
            }
        }
    } else {
        None
    };
    // The settings that all the owner's machines have: one `Sync` for the session and for every side link.
    let all_settings = std::sync::Arc::new(std::sync::Mutex::new(spatiand_sync::Sync::open_default()));
    // SpatiPal's mind, and the side links of the owner's machines (`spatipal_host`): beside the
    // session, at the port after its. A host that cannot have them is still a host.
    let minder = if options.serve {
        let name = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default().trim().to_string();
        let port = spatipal_host::side_port(options.port);
        let shared = spatiand_sync::default_folders().0;
        let settings = all_settings.clone();
        let started = format!("[::]:{port}")
            .parse::<std::net::SocketAddr>()
            .map_err(|e| e.to_string())
            .and_then(|bind| spatipal_host::Minder::start(&identity, &name, bind, settings.clone(), &shared))
            .or_else(|_| spatipal_host::Minder::start(&identity, &name, format!("0.0.0.0:{port}").parse().expect("an address"), settings, &shared));
        match started {
            Ok(minder) => {
                minder.trust(&paired.fingerprints());
                Some(minder)
            }
            Err(why) => {
                log::warn!("SpatiPal's session is not kept on this host: {why}");
                None
            }
        }
    } else {
        None
    };
    let net = if options.serve {
        let trust = Trust::Gate(gate.clone());
        let bind = format!("[::]:{}", options.port).parse().or_else(
            |_| -> Result<std::net::SocketAddr, std::net::AddrParseError> {
                format!("0.0.0.0:{}", options.port).parse()
            },
        )?;
        // The ways back a link's sign-in may take, which the network thread carries; one never
        // offered where this host sends no links.
        let ways = host.links.as_ref().map(|links| links.sent.ways.clone()).unwrap_or_default();
        Some(Net::start(bind, identity, trust, paired.fingerprints(), poses, ways)?)
    } else {
        None
    };

    // Watches the audio graph: it puts an application's sound in the right sink even when the
    // application picked its own device, and notices when one of them wants a microphone. Not on
    // a machine that shows no applications, as below.
    let router = renderer.is_some().then(route::Router::start);
    // The sinks are its connection's.
    host.sounds = net.as_ref().map(|n| audio::Sounds::new(n.sender(), router.as_ref().and_then(route::Router::client)));
    // The clipboard has to post from inside a protocol handler, where the network is not
    // otherwise reachable. See `clipboard`.
    host.out = net.as_ref().map(|n| n.sender());

    if let Some(id) = &options.run {
        match library.served.get(id) {
            Some(app) => {
                // Nobody else waits yet.
                if let Some(looked) = look_for_its_browser(&mut host, app) {
                    looked.wait();
                }
                if let Some(until) = host.sounds.as_mut().and_then(|s| s.prepare(app)) {
                    std::thread::sleep(until.saturating_duration_since(Instant::now()));
                }
                let sound = host.sounds.as_ref().map(|s| s.environment(&app.id)).unwrap_or_default();
                let pose = host.pose_fd.as_ref().map(std::os::fd::AsFd::as_fd);
                let key = host.keys.cut(&app.id);
                let launched = apps::launch(app, &host.socket_name, host.x11_display, &sound, pose, host.links.as_mut(), key.as_deref())?;
                host.started.insert(launched.pid as i32, app.id.clone());
                if let Some(links) = host.links.as_mut() {
                    links.started(&app.id, launched.env);
                }
                if let Some(control) = launched.control {
                    appcontrol::watch(&mut host, app.id.clone(), control);
                }
            }
            None => {
                return Err(format!(
                    "no application called {id} in the catalogue; --list shows what there is"
                )
                .into())
            }
        }
    }

    let started = Instant::now();
    let mut reported = Instant::now();
    let mut pairing: Option<Pairing> = None;
    let mut attached = false;
    // Held for as long as that: the computer is kept from going to sleep by itself.
    let mut awake: Option<awake::Awake> = None;
    // What was last said to the session of this machine's notifications.
    let mut noticed = String::new();
    if net.is_some() {
        notifications::start_watching();
    }
    // **And its desktop portal's open-link call**: how an application in a sandbox asks for a link.
    // Both where no desktop is logged in to answer them, for which this watches. From before the first
    // application starts.
    let mut portal = net.as_ref().and_then(|_| portal::Portal::start(host.links.is_some()));
    // Where the system had no watch left for this account (`folders`), it tells nobody when it has one again. But one
    // that the settings' sync has got after all says so.
    let _watches_again = portal.as_ref().map(|portal| {
        let look = portal.to_look();
        spatiand_sync::on_change(&spatiand_sync::default_folders().0, move |what| {
            if what == spatiand_sync::Change::Watched {
                look();
            }
        })
    });
    // Created before any application is, because a program reads the list of joysticks once.
    // Neither on a machine that shows no applications: a gamepad and a microphone nothing uses.
    let mut pads = if renderer.is_some() { pad::Pads::start() } else { pad::Pads::none() };
    if let Some(asks) = pads.asks() {
        wake::when_readable(&event_loop.handle(), asks)?;
    }
    // And the recording device, for the same reason: a program reads the list of microphones
    // once too, and one that appears when the buddy first speaks appears too late to be
    // chosen. It is quiet until there is something to put in it.
    if let Some(router) = &router {
        microphone::start(router.client());
    }
    let mut wiring = route::Wiring::default();
    let mut recording = false;
    // What the router says is looked at when it may have said something.
    if let Some(client) = router.as_ref().and_then(route::Router::client) {
        client.and_then_tell(wake::up);
    }
    // Whom it trusts, the applications it offers and its settings may be others at any time: `--trust` and `--forget`
    // edit the paired list from another process, and a service holding applications open is not something to have to
    // restart for that. All of it, and what all the owner's machines have, is read and written by a thread (`disk`).
    let crossings = all_settings.lock().unwrap_or_else(|e| e.into_inner()).crossings();
    let mut disk = disk::Disk::new(library.own.clone(), all_settings, &spatiand_sync::default_folders().0)?;
    // Who is here now, and the list of the owner's devices: one paired with any of their machines
    // is paired with this one, and one removed on any is removed here, and hung up on.
    let mut here: Option<Fingerprint> = None;
    // And which of the network's connections that is: it is let in by this, so that a yes
    // meant for one that has since gone lets nobody in. See `net::Admission`.
    let mut here_session: u64 = 0;
    let roster = {
        let me = this_host.to_string();
        let name = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default().trim().to_string();
        let address = spatiand_sync::roster::host_address(&name, options.port);
        let list = library.own.paired.clone();
        let (says, roster) = std::sync::mpsc::channel();
        spatiand_sync::roster::Roster::watch_and_say(
            move || {
                // Each time: two machines writing its entry at once can lose what this one said of itself.
                spatiand_sync::roster::Roster::open_default().note(&me, &name, &address, true);
                pair::Paired::load(&list).fingerprints().iter().map(|f| (f.to_string(), String::new())).collect()
            },
            move |entries| {
                let heard = says.send(entries).is_ok();
                wake::up();
                heard
            },
        );
        roster
    };
    // That list as it was last told, and who was paired here, which it may not have yet.
    let (mut last_list, mut list_again) = (None, false);
    let mut just_paired = pair::JustPaired::default();
    // Whether the session that is here has been let in.
    let mut admitted = false;
    // A stranger that came through an open pairing gate, if one is waiting: which connection
    // it is and whose certificate it has. It is **not** the session and has taken nothing
    // over: the network holds it beside whoever is here, tells it nothing but the pairing
    // replies addressed to it and passes on nothing it says but its pairing messages
    // (`net.rs` sees to both). It becomes the session when it has proved the code shown here
    // (`spatiand_stream::pairing`), and not before.
    let mut stranger: Option<(u64, Fingerprint)> = None;
    // Set when a session arrives: one frame of every window, whether or not anything changed.
    let mut refresh_all = false;
    let mut pacer = Pacer::new(library.rates(Rates::default()));
    let mut titles: HashMap<u32, String> = HashMap::new();
    let mut streams: HashMap<u32, Stream> = HashMap::new();
    // Windows whose encoder would not open, or failed: when, and at what size. See
    // `waiting_out_a_failure`.
    let mut encoder_failed: HashMap<u32, (Duration, (u32, u32))> = HashMap::new();
    // Whether it has been said that this account may not use the GPU any more.
    let mut encoder_refused = false;
    let mut encoded_file = options
        .encode_to
        .as_ref()
        .map(std::fs::File::create)
        .transpose()?;
    let mut ending = ended::Ending::new();
    let mut encode_ms: Vec<f32> = Vec::new();
    let mut compose_ms: Vec<f32> = Vec::new();
    let mut sent_bytes: u64 = 0;
    let mut sent_frames: u64 = 0;

    // How long the longest turn took since the last heartbeat, but for its wait for something to happen.
    let (mut turn, mut longest_turn) = (Instant::now(), Duration::ZERO);
    // When there is something to do although nothing happens: each turn finds it anew. There is much before the first.
    let mut due = wake::Due::default();
    due.now();
    while host.running {
        if STOP.load(std::sync::atomic::Ordering::Relaxed) {
            log::info!("asked to stop");
            break;
        }
        // (Not in the middle of a pairing, whose code is on somebody's screen.)
        if AGAIN.load(std::sync::atomic::Ordering::Relaxed) && pairing.is_none() {
            log::info!("{node} can be used now: this host begins anew, to show its applications");
            break;
        }
        longest_turn = longest_turn.max(turn.elapsed());
        // **Asleep until something happens**, or is due: see `wake`.
        event_loop.dispatch(due.sleeps(), &mut host)?;
        turn = Instant::now();
        due = wake::Due::default();
        display.dispatch_clients(&mut host)?;
        host.go_on_with_the_known();
        let now = started.elapsed();

        // --- what the session said ---
        if let Some(net) = &net {
            for event in net.poll() {
                match event {
                    FromSession::Joined { session, who, address } => {
                        admitted = false;
                        here = Some(who);
                        here_session = session;
                        // Whoever this is says for itself whether it opens links; what crossed to
                        // the one before, and its ways back, are not this one's. Nor is what it
                        // had put away: a session begins with none.
                        disk.left();
                        links_left(&mut host);
                        away::set(&mut host, &[]);
                        host.nothing_is_told();
                        if paired.contains(&who) {
                            log::info!("{} is a session this host knows", who.short());
                            admitted = true;
                        } else {
                            // The network seats only the paired as the session, by a list
                            // that can be a moment behind this one: a device just removed.
                            // Say no rather than serve it.
                            log::info!("session {} from {address} is not paired here", who.short());
                            net.send(ToSession::Control(HostMessage::Refused {
                                version: spatiand_stream::VERSION,
                                reason: "this host has not been paired with this headset".into(),
                            }));
                        }
                        if admitted {
                            // Only now is it listened to or spoken to. Encoding and sound wait too.
                            net.set_admitted(here_session, true);
                            attached = true;
                            // A notification on show now is said to the one who has just come.
                            noticed.clear();
                            if let Some(s) = &host.sounds {
                                s.set_attached(true);
                            }
                            greet(net, &host, &library.served, &mut streams, recording);
                            refresh_all = true;
                            disk.look();
                            // Links go to somebody from here on.
                            if let Some(portal) = &portal {
                                portal.look();
                            }
                        }
                    }
                    // **A stranger at the door.** It has taken nobody's place, and whoever is
                    // here has not noticed.
                    FromSession::Knocked { session, who, address } => {
                        if paired.contains(&who) {
                            // Paired, and the network had not heard yet: it is a session.
                            net.send(ToSession::Proved { session });
                        } else if pairing.is_some() {
                            // In through the open gate, and let in only once it proves the code.
                            log::info!("{} from {address} may pair, if it has the code", who.short());
                            stranger = Some((session, who));
                        } else {
                            // The gate let it through as pairing closed. Nothing to wait for.
                            net.send(ToSession::Stranger {
                                session,
                                message: HostMessage::Refused {
                                    version: spatiand_stream::VERSION,
                                    reason: "this host has not been paired with this headset".into(),
                                },
                            });
                            net.send(ToSession::TurnAway { session });
                        }
                    }
                    // The one waiting to pair went, by itself or hung up on. If it was part
                    // way through proving the code it has spent its attempt: it heard the
                    // host's half, which is enough to check one guess.
                    FromSession::Left { session } if !(here.is_some() && session == here_session) => {
                        let Some((_, who)) = stranger.filter(|(waiting, _)| *waiting == session) else {
                            continue;
                        };
                        stranger = None;
                        if let Some(verdict) = pairing.as_mut().and_then(|p| p.window.abandon(&who)) {
                            if pairing_failed(&mut pairing, verdict, &who, control.as_ref()) {
                                gate.set_open(false);
                            }
                        }
                    }
                    FromSession::Left { .. } => {
                        here = None;
                        disk.left();
                        links_left(&mut host);
                        // What it had put away goes with it.
                        away::set(&mut host, &[]);
                        host.nothing_is_told();
                        attached = false;
                        // What the session was holding goes with it. What was copied here
                        // stays, so a paste between two applications on this machine still
                        // works with no headset in the room.
                        host.clipboard.session_left();
                        if let Some(s) = &host.sounds {
                            s.set_attached(false);
                        }
                        // Nobody is holding any of it any more: a stick left pushed over
                        // walks an avatar into a wall, and a button or a key left down is
                        // worse, because an X11 client repeats a key nobody released.
                        pads.rest();
                        input::release_everything(&mut host, 0);
                        admitted = false;
                        net.set_admitted(here_session, false);
                    }
                    FromSession::Said { session, message, held }
                        if admitted && here.is_some() && session == here_session =>
                    {
                        let Some(who) = here else { continue };
                        // The card this machine's notification is on was pressed there: its
                        // default action, where this host is the one that was told of it.
                        if matches!(message, spatiand_stream::ClientMessage::NoticePress {}) {
                            notifications::pressed();
                            continue;
                        }
                        said(&mut host, &disk, (here_session, who), &library.served, (message, held), &mut streams, &mut pads, &mut pacer);
                    }
                    // **The one waiting to pair.** Only its pairing is listened to, and it is
                    // answered by its number, so that no answer can reach the session. What
                    // anybody else says -- a session not let in, a connection that has gone
                    // -- is dropped here.
                    FromSession::Said { session, message, .. } => {
                        let Some((_, who)) = stranger.filter(|(waiting, _)| *waiting == session) else {
                            continue;
                        };
                        let Some(p) = pairing.as_mut() else { continue };
                        use spatiand_stream::ClientMessage as Says;
                        match message {
                            Says::PairStart { spake } => match p.window.start(this_host, who, &spake) {
                                Ok(reply) => {
                                    log::info!("session {} is proving a pairing code", who.short());
                                    net.send(ToSession::Stranger { session, message: reply });
                                }
                                Err(reason) => {
                                    log::info!("session {} cannot pair: {reason}", who.short());
                                    net.send(ToSession::Stranger {
                                        session,
                                        message: HostMessage::Refused {
                                            version: spatiand_stream::VERSION,
                                            reason,
                                        },
                                    });
                                    net.send(ToSession::TurnAway { session });
                                }
                            },
                            Says::PairConfirm { confirm } => match p.window.confirm(who, &confirm) {
                                Verdict::Paired(who) => {
                                    log::info!("session {} proved the code; pairing with it", who.short());
                                    admit_pairing(&mut paired, &mut disk, &gate, &who);
                                    just_paired.paired(who);
                                    these_are_trusted(&paired, &gate, Some(net), minder.as_ref());
                                    if let Some(control) = &control {
                                        control.tell(p.client, &format!("paired {}", who.short()));
                                    }
                                    pairing = None;
                                    stranger = None;
                                    // **Only now does it take anybody's place.** The network
                                    // makes it the session, whoever was here is taken over, and
                                    // it comes back as `Joined`, where it is found in the list
                                    // just written, let in and greeted like any other.
                                    net.send(ToSession::Proved { session });
                                }
                                Verdict::Stray => {}
                                verdict => {
                                    net.send(ToSession::Stranger {
                                        session,
                                        message: HostMessage::Refused {
                                            version: spatiand_stream::VERSION,
                                            reason: spatiand_stream::pairing::WRONG_CODE.into(),
                                        },
                                    });
                                    net.send(ToSession::TurnAway { session });
                                    if pairing_failed(&mut pairing, verdict, &who, control.as_ref()) {
                                        gate.set_open(false);
                                    }
                                }
                            },
                            // A device from before codes were typed asks to be let in the old
                            // way, and would otherwise wait for an answer that never comes.
                            Says::Hello { .. } => {
                                log::info!("session {} tried to pair the old way", who.short());
                                net.send(ToSession::Stranger {
                                    session,
                                    message: HostMessage::Refused {
                                        version: spatiand_stream::VERSION,
                                        reason: "this host pairs with a code typed on the device; update \
                                                 Spatiand on this device, then pair again"
                                            .into(),
                                    },
                                });
                                net.send(ToSession::TurnAway { session });
                            }
                            _ => {}
                        }
                    }
                }
            }
        }

        if attached != awake.is_some() {
            awake = attached.then(awake::Awake::begin);
        }

        let list = roster.try_iter().last().or_else(|| if std::mem::take(&mut list_again) { last_list.take() } else { None });
        if let Some(list) = list {
            last_list = Some(list.clone());
            let entries = just_paired.on(list);
            let me = this_host.to_string();
            let i_am_gone = entries.iter().any(|e| e.fp == me && e.removed());
            let mut changed = false;
            for e in &entries {
                let Ok(fp) = e.fp.parse::<Fingerprint>() else { continue };
                if e.removed() || i_am_gone {
                    if paired.contains(&fp) {
                        let _ = paired.forget(&e.fp);
                        changed = true;
                        log::info!("{} was removed from the owner's devices", e.label());
                    }
                    if here == Some(fp) {
                        if let Some(net) = &net {
                            net.send(ToSession::Close);
                        }
                    }
                } else if e.fp != me {
                    changed |= paired.trust(&fp);
                }
            }
            if changed {
                disk.trusts(&paired, None);
                these_are_trusted(&paired, &gate, net.as_ref(), minder.as_ref());
            }
            // The side links are for the same machines; the hosts among them have an address.
            if let Some(minder) = &minder {
                let members: Vec<spatipal_host::Member> = entries
                    .iter()
                    .filter(|e| !e.removed() && !i_am_gone && e.fp != me)
                    .filter_map(|e| Some(spatipal_host::Member { fingerprint: e.fp.parse().ok()?, address: e.address.clone() }))
                    .collect();
                minder.set_members(&members);
            }
        }
        // --- what is on the disk, as it was found there ---
        for found in disk.found() {
            match found {
                disk::Found::Paired(list) => {
                    if list != paired {
                        paired = list;
                        these_are_trusted(&paired, &gate, net.as_ref(), minder.as_ref());
                        log::info!("the paired list changed on disk; {} trusted now", paired.fingerprints().len());
                    }
                }
                disk::Found::Catalog(served) => {
                    library.served = served;
                    if let Some(net) = net.as_ref().filter(|_| admitted) {
                        net.send(ToSession::Control(HostMessage::Catalog {
                            apps: library.served.apps.clone(),
                        }));
                    }
                }
                disk::Found::Settings(settings) => {
                    library.settings = settings;
                    pacer.set_rates(library.rates(pacer.rates()));
                    // An encoder's bitrate is fixed when it is made, so new settings mean new
                    // encoders. Each starts on a keyframe and tells the session what it is.
                    streams.clear();
                }
                disk::Found::Listed(who, at) => {
                    just_paired.listed(who, at);
                    // What it said while that was not known may count after all.
                    list_again = true;
                    due.now();
                }
                disk::Found::Say(session, what) => {
                    if let Some(net) = net.as_ref().filter(|_| here.is_some() && session == here_session) {
                        net.send(ToSession::Control(HostMessage::ConfigSync(what)));
                    }
                }
            }
        }

        // **A link asked of the desktop portal**, one in a turn and not in every turn. Before the
        // exited are collected: an application that asked and ended is still known here by its process.
        if let Some(portal) = &mut portal {
            if let Some(asked) = portal.next() {
                let id = asked.id;
                portal.answer(id, portal_link(&mut host, net.as_ref(), attached.then_some(here_session), asked));
            }
        }

        // **Collect applications that have exited.** Without this every one that quit — or
        // was force-quit — stayed behind as a zombie, and stayed in `Host::started`, where a later
        // force-quit would signal whatever process had been given the number since.
        let mut ended = Vec::new();
        if something_has_ended() {
            ended = collect(host.started.iter().map(|(pid, _)| pid).chain(host.links.iter().flat_map(|links| &links.openers).copied()));
        }
        for (pid, status) in ended {
            // What a link was opened here with: the opener first, and then whatever that ran, this
            // computer's own `xdg-open`, and with some the browser, until that was closed.
            let how = <std::process::ExitStatus as std::os::unix::process::ExitStatusExt>::from_raw(status);
            let failed_to_open = host.links.as_mut().is_some_and(|links| links.openers.remove(&pid)) && !how.success();
            if let Some(app) = host.started.remove(pid) {
                log_sparingly!(info, "{app} (pid {pid}) exited");
                if failed_to_open {
                    log_sparingly!(warn, "what opened {app}'s link here (pid {pid}) ended with {how}");
                }
                // One that ended before it showed anything is not on its way any more.
                if host.starting.get(&app).is_some_and(|(started, _)| *started == pid) {
                    host.starting.remove(&app);
                }
                ending.one_has(&host.started, &app);
            } else if failed_to_open {
                portal::log_for_a_caller(&format!("what opened a link here for a program that is no application of this host's (pid {pid}) ended with {how}"));
            }
        }

        // Pick up whatever the clipboard's reader threads finished, and give up on any paste
        // the other end never answered.
        if let Some(out) = host.out.clone() {
            host.clipboard.pump(&host.seat, &out);
        }

        // **Every turn, listening or not.** The kernel blocks a game's force-feedback upload
        // until it is answered, so a host that stopped collecting these would hang the first
        // game that rumbled.
        if let Some((strong, weak)) = pads.rumble() {
            if let (Some(net), true) = (&net, attached) {
                net.send(ToSession::Control(HostMessage::Rumble { strong, weak }));
            }
        }

        // A notification on this machine, and its going: said to the session when it changes.
        if let (Some(net), true) = (&net, attached) {
            let notice = notifications::notice();
            if notice != noticed {
                net.send(ToSession::Control(HostMessage::Notice { text: notice.clone() }));
                noticed = notice;
            }
        }

        // What the router needs to know: which sink belongs to which application, and which
        // process belongs to which. Sent whenever it changes, which is rarely. A machine that
        // shows no applications has neither, nor a microphone, and its graph is never read.
        let now_wiring = route::Wiring {
            sinks: host.sounds.as_ref().map(|s| s.sinks()).unwrap_or_default(),
            source: renderer.is_some().then(|| microphone::NODE.to_string()),
            apps: host.started.clone(),
            keys: host.keys.clone(),
        };
        if now_wiring != wiring {
            wiring = now_wiring.clone();
            if let Some(router) = &router {
                router.wire(now_wiring);
            }
        }
        for wanted in router.iter().flat_map(route::Router::poll) {
            recording = wanted;
            log::info!(
                "microphone: {}",
                if wanted {
                    "an application here is listening; asking the session for the buddy's microphone"
                } else {
                    "nothing here is listening any more"
                }
            );
            if let (Some(net), true) = (&net, attached) {
                net.send(ToSession::Control(HostMessage::Microphone { wanted }));
            }
        }

        // --- what was asked for a moment ago ---
        // In the order asked: one whose turn has come waits for those before it.
        while host.put_off.first().is_some_and(|one| one.due() <= Instant::now()) {
            let state::PutOff { app, client, ended, .. } = host.put_off.remove(0);
            let started = match library.served.get(&app) {
                _ if ended => Err(format!("{app} was ended before it had started")),
                None => Err(format!("{app} is not in the catalogue")),
                Some(entry) => launch_app(&mut host, entry),
            };
            say_what_came_of(&app, started, client, control.as_ref());
            // (What is running is told to the router above.)
            due.now();
        }

        // --- what a terminal asked for ---
        if let Some(control) = &control {
            for asked in control.poll() {
                // Others may wait still, and what comes of this one is seen to above.
                due.now();
                match asked {
                    control::Asked::Pair { client } => {
                        if pairing.is_some() {
                            control.tell(client, "busy");
                            continue;
                        }
                        let window = match Window::open(pair::PAIRING_WINDOW) {
                            Ok(window) => window,
                            Err(e) => {
                                log::error!("{e}");
                                control.tell(client, "failed no random numbers for a code");
                                continue;
                            }
                        };
                        // The code goes to the terminal that asked, and nowhere else: not the
                        // log, not the network.
                        control.tell(client, &format!("open {} {}", pair::PAIRING_WINDOW.as_secs(), window.code()));
                        pairing = Some(Pairing { client, window });
                        gate.set_open(true);
                        log_sparingly!(info, "pairing is open for {} seconds", pair::PAIRING_WINDOW.as_secs());
                    }
                    control::Asked::Launch { client, app } => {
                        if let Some(started) = start_app(&mut host, &library.served, &app, Some(client)) {
                            say_what_came_of(&app, started, Some(client), Some(control));
                        }
                    }
                    control::Asked::Pictures { client } => {
                        control.tell(client, &match &shown {
                            Ok(as_what) => format!("pictures yes {as_what}"),
                            Err(why) => format!("pictures no {why}"),
                        });
                    }
                    control::Asked::List { client } => {
                        for tracked in &host.windows {
                            control.tell(
                                client,
                                &format!("window {} {} {}", tracked.id.0, tracked.app, title_of(tracked)),
                            );
                        }
                        control.tell(client, "end");
                    }
                    control::Asked::Running { client, here } => match here {
                        Ok(here) => {
                            for (pid, app, name) in host.programs(here) {
                                control.tell(client, &format!("program {pid} {app} {name}"));
                            }
                            control.tell(client, "end");
                        }
                        Err(e) => control.tell(client, &format!("failed the processes here cannot be read: {e}")),
                    },
                    control::Asked::Settings { client } => {
                        for (with, ago) in crossings.lately(SETTINGS_LATELY) {
                            let entry = last_list.iter().flatten().find(|entry| entry.fp == with);
                            let name = entry.map(|entry| entry.label()).unwrap_or_default();
                            control.tell(client, &format!("settings {} {} {name}", ago.as_secs(), with.get(..8).unwrap_or(&with)));
                        }
                        control.tell(client, "settings end");
                    }
                    control::Asked::Close { client, window } => {
                        match host.windows.iter().find(|t| t.id.0 == window) {
                            Some(tracked) => {
                                close_window(&tracked.window);
                                control.tell(client, "done");
                            }
                            None => control.tell(client, "failed no such window"),
                        }
                    }
                    control::Asked::Kill { client, app } => {
                        let killed = kill_app(&mut host, &app);
                        control.tell(
                            client,
                            &if killed > 0 {
                                "done".to_string()
                            } else {
                                format!("failed {app} is not running")
                            },
                        );
                    }
                    control::Asked::Keys { client, window, strokes } => {
                        if !host.windows.iter().any(|t| t.id.0 == window) {
                            control.tell(client, &format!("failed no window {window}"));
                            continue;
                        }
                        // Stamped the way a session's keys are; see `said`.
                        let time = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_millis() as u32)
                            .unwrap_or(0);
                        for stroke in &strokes {
                            for (code, pressed) in spatiand_stream::keys::transitions(stroke) {
                                input::apply(
                                    &mut host,
                                    spatiand_stream::WindowId(window),
                                    spatiand_stream::Input::Key { code, pressed },
                                    time,
                                );
                            }
                        }
                        control.tell(client, "done");
                    }
                    control::Asked::Input { client, window, input } => {
                        if !host.windows.iter().any(|t| t.id.0 == window) {
                            control.tell(client, &format!("failed no window {window}"));
                            continue;
                        }
                        let time = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_millis() as u32)
                            .unwrap_or(0);
                        input::apply(&mut host, spatiand_stream::WindowId(window), input, time);
                        control.tell(client, "done");
                    }
                    control::Asked::Clipboard { client, into } => {
                        control.tell(client, &format!("held {}", host.clipboard.describe()));
                        paste_into(&mut host, into);
                    }
                    control::Asked::Offer { client, text } => {
                        let held = spatiand_stream::clipboard::Held {
                            mime_types: vec!["text/plain;charset=utf-8".into(), "text/plain".into()],
                            bytes: text.len() as u32,
                            text: Some(text),
                        };
                        host.clipboard.session_offered(held, &host.display_handle, &host.seat, host.xwm.as_mut());
                        control.tell(client, "done");
                    }
                    // **An application here asks for a link to be opened** (the opener, `links`):
                    // to the session, for SpatiMesh on the device, or here, and the opener told
                    // which. Neither the log nor the answer carries the link whole.
                    control::Asked::Link { client, line, said, url } => {
                        // Which application, its process shows. What it calls itself is only said.
                        let Some(app) = host.whose(&line) else {
                            let said: String = said.chars().take(40).flat_map(char::escape_debug).collect();
                            log_sparingly!(info, "a program that calls itself {said} opens a link to {} here: it is no application of this host's", link_for_log(&url));
                            control.tell(client, "here the program that asks is no application of this host's");
                            continue;
                        };
                        // An opener that has stopped waiting has opened it here already (a host
                        // held up longer than its patience): sent now, it would open twice.
                        if !control.still_there(client) {
                            log_sparingly!(info, "{app} gave up waiting for an answer about a link; not sent");
                            continue;
                        }
                        match send_link(&mut host, net.as_ref(), attached.then_some(here_session), &app, url) {
                            Ok(()) => control.tell(client, "sent"),
                            Err(why) => control.tell(client, &format!("here {why}")),
                        }
                    }
                    control::Asked::Restart { client } => {
                        log::info!("asked to restart; exiting for the service manager");
                        control.tell(client, "restarting");
                        host.running = false;
                    }
                    control::Asked::Gone { client } => {
                        if pairing.as_ref().is_some_and(|p| p.client == client) {
                            log_sparingly!(info, "the terminal that asked to pair went away; pairing closed");
                            pairing = None;
                            gate.set_open(false);
                        }
                    }
                }
            }
        }
        // A window nobody paired through closes on its own.
        if pairing.as_ref().is_some_and(|p| p.window.expired()) {
            if let (Some(client), Some(control)) = (pairing.as_ref().map(|p| p.client), &control) {
                control.tell(client, "closed");
            }
            pairing = None;
            gate.set_open(false);
            log::info!("pairing window closed with nobody pairing");
        }
        // And whoever was waiting to pair when pairing closed -- its time up, its attempts
        // gone, the terminal that asked gone -- has nothing left to wait for.
        if pairing.is_none() {
            if let (Some((session, who)), Some(net)) = (stranger.take(), &net) {
                log::info!("{} was still waiting to pair when pairing closed", who.short());
                net.send(ToSession::TurnAway { session });
            }
        }

        // --- tell the session what changed ---
        let arrived: Vec<WindowId> = std::mem::take(&mut host.arrived);
        let departed: Vec<WindowId> = std::mem::take(&mut host.departed);
        if let Some(net) = &net {
            for id in &arrived {
                if let Some(tracked) = host.windows.iter().find(|t| t.id == *id) {
                    net.send(ToSession::Control(HostMessage::Opened(info(tracked))));
                    // A window that opens after its application said what it is.
                    for said in appcontrol::said_before(&host, tracked) {
                        net.send(ToSession::Control(said));
                    }
                }
            }
            for id in &departed {
                net.send(ToSession::Control(HostMessage::Closed { window: *id }));
            }
        }
        // The last of its programs, and its windows said to be closed: what the session kept for it is over.
        for app in ending.have(&host.started, &host.keys, |app| host.windows.iter().any(|window| window.app == app)) {
            log_sparingly!(info, "{app} has ended: nothing of it runs here");
            if let (Some(net), true) = (&net, attached) {
                net.send(ToSession::Control(HostMessage::Exited { app, status: None }));
            }
        }
        for id in departed {
            away::gone(&mut host, id);
            pacer.forget(id);
            streams.remove(&id.0);
            encoder_failed.remove(&id.0);
        }

        // --- titles ---
        if let (Some(net), true) = (&net, admitted) {
            for tracked in &host.windows {
                let title = title_of(tracked);
                if titles.get(&tracked.id.0) != Some(&title) {
                    titles.insert(tracked.id.0, title.clone());
                    net.send(ToSession::Control(HostMessage::Retitled {
                        window: tracked.id,
                        title,
                    }));
                }
            }
        }

        // X11's pointer cannot leave its screen, so the screen has to be big enough.
        host.fit_screen_to_windows();

        // --- let the windows draw ---
        let watching = attached || options.run.is_some();
        let output = host.output.clone();
        for tracked in &mut host.windows {
            pacer.set_attention(
                tracked.id,
                if watching {
                    Attention::Focused
                } else {
                    Attention::Detached
                },
            );
            if std::mem::take(&mut tracked.asks) {
                pacer.asks(tracked.id, now);
            }
        }
        for tracked in &host.windows {
            if pacer.waits(tracked.id) && pacer.due(tracked.id, now) {
                tracked
                    .window
                    .send_frame(&output, now, Some(Duration::ZERO), |_, _| {
                        Some(output.clone())
                    });
                // A menu draws its next picture only once told to, as its window does.
                for (menu, _) in host.x11_menus_on(tracked.id) {
                    smithay::desktop::utils::send_frames_surface_tree(
                        &menu,
                        &output,
                        now,
                        Some(Duration::ZERO),
                        |_, _| Some(output.clone()),
                    );
                }
            }
        }

        // --- whether the buddy has glasses on, for applications that can be either ---
        appcontrol::tell_glasses(&mut host);

        // --- the size the session wants, for applications drawing two eyes ---
        if let Some(size) = &render_size {
            let wanted = pose::unpack_size(size.load(std::sync::atomic::Ordering::Relaxed));
            appcontrol::tell_render_size(&mut host, wanted);
            xr::tell_render_size(&mut host, wanted);
        }

        // --- what applications have said they became ---
        //
        // A viewer that has just logged in and become the world, typically. Its windows'
        // streams start again, which re-announces them with the new eye layout and sends a
        // keyframe -- the session opens a fresh decoder on each announcement and waits for
        // exactly that -- and the session is told what each window now is in the room. The
        // viewer resizes itself at the same moment, so the restart costs nothing that the
        // resize was not going to cost anyway.
        for who in std::mem::take(&mut host.presentation_changed) {
            for tracked in host.windows.iter().filter(|t| who.has(t)) {
                let (eyes, layer) = appcontrol::presented(&host, tracked);
                log::info!("window {} of {} is now {layer:?}, eyes {eyes:?}", tracked.id.0, tracked.app);
                streams.remove(&tracked.id.0);
                if let (Some(net), true) = (&net, attached) {
                    net.send(ToSession::Control(HostMessage::Layer {
                        window: tracked.id,
                        layer,
                    }));
                }
            }
        }

        // --- who draws the pointer over whose windows ---
        for who in std::mem::take(&mut host.cursor_changed) {
            for tracked in host.windows.iter().filter(|t| who.has(t)) {
                let drawn = appcontrol::draws_the_pointer(&host, tracked);
                if let (Some(net), true) = (&net, attached) {
                    net.send(ToSession::Control(HostMessage::CursorDrawn {
                        window: tracked.id,
                        drawn,
                    }));
                }
            }
        }

        // --- and what it looks like, where the session does ---
        if let (Some(net), true) = (&net, attached) {
            if let Some(look) = host.pointer_looks(now, &mut due) {
                net.send(ToSession::Control(look));
            }
        }

        // --- encode whatever is new, for whoever is listening ---
        if let (Some(renderer), true) = (renderer.as_mut(), net.is_some() && attached || encoded_file.is_some()) {
            let work: Vec<(u32, smithay::desktop::Window, beside::Picture, u64)> = host
                .windows
                .iter()
                // Nothing of a window the room has put away (`away`).
                .filter(|tracked| !host.away.contains(&tracked.id))
                .filter_map(|tracked| {
                    state::surface_of(&tracked.window)?;
                    // As large as the window, and as what hangs past its edge.
                    let was = streams.get(&tracked.id.0).map(|s| (s.encoder.width, s.encoder.height));
                    Some((tracked.id.0, tracked.window.clone(), host.picture_of(tracked, was), tracked.commits))
                })
                .collect();
            // The host's own ceiling, lowered to what the session says its link can take.
            let ceiling = host
                .session_max_kbit
                .map_or(library.settings.max_kbit, |s| s.min(library.settings.max_kbit));
            // Each window's share of the ceiling, for the windows there are now.
            let budget: HashMap<u32, u32> = {
                let sized: Vec<(WindowId, (u32, u32))> =
                    work.iter().map(|(id, _, picture, _)| (WindowId(*id), picture.size)).collect();
                let shares = budget::shares(ceiling, &sized, host.session_focus);
                sized.iter().map(|(id, _)| id.0).zip(shares).collect()
            };
            let mut reset = false;
            for (id, window, picture, commits) in work {
                let size = picture.size;
                if size.0 == 0 || size.1 == 0 {
                    continue;
                }
                if waiting_out_a_failure(encoder_failed.get(&id), size, now) {
                    due.at(encoder_failed.get(&id).map(|(at, _)| started + *at + ENCODER_RETRY));
                    continue;
                }
                // Unchanged, and nobody has asked for a keyframe. A request has to be answered
                // even when nothing moved: a session whose picture broke on a still page waits
                // for exactly this, and without it waited until something on the page changed.
                let unchanged = streams
                    .get(&id)
                    .is_some_and(|stream| stream.encoded_at >= commits && !stream.wants_keyframe);
                if unchanged && !refresh_all {
                    continue;
                }
                // **At most one picture per display frame, and no more than the buddy allows.** The pacer holds back frame
                // callbacks, but an application is free to commit without waiting for one, and
                // Chrome does: a busy page committed ~220 times a second, every commit was
                // encoded, and the stream ran at 90 Mbit/s against a 25 Mbit ceiling — because
                // the rate control budgets per frame at the display's rate. On a real link that
                // is loss, and every loss is a wait for a keyframe. A commit that arrives early
                // is not lost: it is still newer than what was sent, so the next slot sends it.
                //
                // **The slots are those the window is woken by**, and a picture has its own whenever in it that
                // is. Counted from the last picture instead, one that came late once made each after it wait for
                // so long too: a film's 7 ms, half of all that an application's picture took to be on the wire.
                // (As long as those of a window in front, which is the display's rate and no more than the buddy's ceiling:
                // waking it seldom holds back only a program that waits to be woken before it draws.)
                let interval = pacer.rates().interval(Attention::Focused);
                let not_before = streams.get(&id).and_then(|stream| stream.not_before).filter(|at| now < *at);
                if not_before.is_some() && !refresh_all {
                    due.at(not_before.map(|at| started + at));
                    continue;
                }
                // **Larger than the encoder takes**: it is asked to be as large as that, once for each size it
                // has. (An application may do as it likes. One that stays as large is not shown.)
                if let Some(most) = sizing::more_than_it_takes(size) {
                    streams.remove(&id);
                    if encoder_failed.insert(id, (now, size)).is_none_or(|(_, was)| was != size) {
                        log::warn!("window {id} is {}x{}, and {} here takes {}x{} at the most: it is asked to be smaller", size.0, size.1, codec.label(), most.0, most.1);
                        sizing::ask(id, &window, size.0, size.1);
                    }
                    continue;
                }
                // A window's size is not known when it opens — it has committed nothing yet —
                // so the size that matters is the one its stream is opened at, and that is
                // what the session is told. Said again whenever it changes: a resized window
                // gets a new encoder, and a session still holding the old picture size would
                // be sizing its decoder and its quad to a stream that no longer exists.
                let is_new = streams
                    .get(&id)
                    .map(|s| (s.encoder.width, s.encoder.height))
                    != Some(size);
                let began = Instant::now();
                match encode_window(
                    &mut streams,
                    &mut compose_ms,
                    &mut composer,
                    renderer,
                    &node,
                    codec,
                    id,
                    &window,
                    &host.x11_menus_on(WindowId(id)),
                    size,
                    now.as_millis() as i64,
                    pacer.rates().budgeted(),
                    // The ceiling is for everything together, so each window gets its share.
                    budget.get(&id).copied().unwrap_or(ceiling),
                ) {
                    Ok(packets) => {
                        encoder_failed.remove(&id);
                        if let Some(stream) = streams.get_mut(&id) {
                            if packets.is_empty() {
                                log::debug!("window {id}: the encoder gave nothing back yet");
                                // A new encoder can take a call or two to give anything back.
                                // Counting this window as sent would leave a still page -- one
                                // that has just been resized, say -- showing the old picture
                                // for ever, since nothing would ever make it be encoded again.
                                stream.wants_keyframe = true;
                                due.at(started + pacer.end_of_slot(WindowId(id), now, interval));
                            } else {
                                stream.encoded_at = commits;
                            }
                            stream.not_before = Some(pacer.end_of_slot(WindowId(id), now, interval));
                        }
                        if let (Some(net), true) = (&net, attached) {
                            // Which part of it is the window, before the stream that this is the first picture of.
                            if let Some(part) = host.to_say_of(WindowId(id), &picture, now.as_micros() as u64) {
                                net.send(ToSession::Control(part));
                            }
                            if is_new {
                                net.send(ToSession::Control(HostMessage::Stream {
                                    window: WindowId(id),
                                    codec,
                                    width: size.0,
                                    height: size.1,
                                    eyes: presented(&host, id).0,
                                }));
                            }
                        }
                        encode_ms.push(began.elapsed().as_secs_f32() * 1000.0);
                        for packet in packets {
                            sent_bytes += packet.bytes.len() as u64;
                            sent_frames += 1;
                            if let Some(file) = encoded_file.as_mut() {
                                use std::io::Write;
                                file.write_all(&packet.bytes)?;
                            }
                            if let (Some(net), true) = (&net, attached) {
                                let frame = streams.get_mut(&id).map(|s| {
                                    s.frame = s.frame.wrapping_add(1);
                                    s.frame
                                });
                                // The head the application drew this for, if it said: with it the session
                                // turns the picture by how far the head has moved since.
                                let viewport = host
                                    .windows
                                    .iter()
                                    .find(|t| t.id.0 == id)
                                    .and_then(|t| host.frame_viewports.get(&state::surface_of(&t.window)?))
                                    .copied()
                                    .unwrap_or(0);
                                net.send(ToSession::Video {
                                    window: id as u16,
                                    frame: frame.unwrap_or(0),
                                    viewport,
                                    keyframe: packet.keyframe,
                                    captured_us: now.as_micros() as u64,
                                    bytes: packet.bytes,
                                });
                            }
                        }
                    }
                    // Of the GPU's reset is asked before the encoder has the picture (`gpu`).
                    Err(_) if gpu::was_reset(renderer) => {
                        encoder_failed.insert(id, (now, size));
                        reset = true;
                        break;
                    }
                    Err(e) => {
                        log::error!("window {id}: {e}");
                        // It was let in as it started: whoever was logged in at the computer's own
                        // screen has gone since. Said once, and not at every try.
                        if nodes::refused(&node) && !std::mem::replace(&mut encoder_refused, true) {
                            for line in nodes::to_have(&node) {
                                log::error!("{line}");
                            }
                        }
                        streams.remove(&id);
                        encoder_failed.insert(id, (now, size));
                        due.at(started + now + ENCODER_RETRY);
                    }
                }
            }
            if reset {
                gpu::let_go(streams.drain().map(|(_, stream)| stream));
                match gpu::renderer(&node) {
                    Ok(another) => {
                        log::warn!("the GPU was reset: every window's picture begins anew");
                        *renderer = another;
                        encoder_failed.clear();
                    }
                    Err(why) => log::error!("the GPU was reset, and cannot be used yet: {why}"),
                }
                // Every window is to be drawn again, those too that nothing happens in.
                wake::up();
            }
        }

        // One pass of everything, and done. This stayed set once it was first set — a single
        // missing line — so from the moment a session attached, every window was encoded on
        // every turn of this loop, changed or not: ~200 pictures a second and 90 Mbit/s for a
        // page that animates at 60, which on a real link is loss, and every loss is a wait
        // for a keyframe.
        if net.is_some() && attached || encoded_file.is_some() {
            refresh_all = false;
        }

        display.flush_clients()?;
        if host.send_the_rest(&mut display) {
            due.at(Instant::now() + UNTIL_THERE_IS_ROOM);
        }

        // A heartbeat, so that "the host has stopped saying anything" can be told apart from
        // "the host has stopped". They look identical in a log and mean opposite things. Of what has been done
        // since the last, that is: a host that does nothing is not woken to say so.
        if reported.elapsed() >= REPORT_EVERY {
            log::debug!("the loop's longest turn: {:.1} ms", std::mem::take(&mut longest_turn).as_secs_f32() * 1000.0);
            report(
                &host,
                &mut encode_ms,
                &mut compose_ms,
                &mut sent_bytes,
                sent_frames,
                attached,
                reported.elapsed(),
            );
            reported = Instant::now();
        } else {
            due.at(reported + REPORT_EVERY);
        }
        if options.run.is_some() && !options.serve {
            let ends = started + Duration::from_secs(options.seconds);
            host.running &= Instant::now() < ends;
            due.at(ends);
        }

        // --- what else there is a time for ---
        due.at(host.put_off.first().map(state::PutOff::due));
        due.at(pairing.as_ref().map(|p| Instant::now() + p.window.remaining()));
        due.at(host.clipboard.due());
        due.at(portal.as_ref().and_then(portal::Portal::due));
        due.at(pads.due());
        due.at(if attached { notices::due() } else { None });
        due.at(pacer.next().map(|at| started + at));
    }
    // Nobody is answered at the host's own socket from here on. An application's opener that asks there now, or
    // has asked, opens its link here itself, at once.
    drop(control);
    // Whoever still waits for a link asked of the portal is told that it was not opened: nothing else would ever
    // tell them. That may take a while, which goes on beside what follows.
    if let Some(portal) = &mut portal {
        portal.end();
    }
    // The device: the links that wait there for a display are its own from here on, as nothing is opened here any
    // more.
    if let Some(net) = &net {
        net.stop();
    }
    // The other hosts are told now, and one of them holds SpatiPal's session from here.
    if let Some(minder) = &minder {
        minder.stop();
    }
    // The rest of what the portal still has to say, within a bound.
    drop(portal);
    drop(host.x_server.take());
    Ok(())
}

/// A machine whose files of the settings crossed within this time is taken to be about to say more: an open SpatiMesh profile's
/// session goes by here every half minute.
const SETTINGS_LATELY: Duration = Duration::from_secs(120);

/// How soon it is tried again to write to a connection that is full and of which nobody says when it is not.
const UNTIL_THERE_IS_ROOM: Duration = Duration::from_millis(4);

/// How often the host says in its log what it has done, for as long as it does something.
const REPORT_EVERY: Duration = Duration::from_secs(2);

/// Kill an application and everything it started. Says how many process groups it reached.
///
/// Each application is started in its own process group (see `apps::launch`), so one signal
/// to the group reaches its children too — a browser's renderers, a game started by its
/// launcher — and cannot reach the host.
fn kill_app(host: &mut state::Host, app: &str) -> usize {
    let groups: Vec<i32> = host.started.iter().filter(|(_, a)| *a == app).map(|(pid, _)| pid).collect();
    for pid in &groups {
        log_sparingly!(warn, "force-quitting {app} (process group {pid})");
        // SAFETY: a signal to a process group this host created.
        unsafe { libc::kill(-pid, libc::SIGKILL) };
    }
    let put_off = host.put_off.iter_mut().filter(|one| one.app == app).map(|one| one.ended = true).count();
    groups.len() + put_off
}

/// Where the host's sockets go -- the one applications draw to, the one `--pair` asks a running
/// host through -- is the account's runtime folder, which a login gives it (`XDG_RUNTIME_DIR`).
/// Started with none -- from `su`, from cron, on a system without logind -- the host makes its
/// own: `/tmp/spatiand-host-<uid>`, this account's alone. The same name every time, so that
/// `--pair` from another such shell finds the host that is running.
fn own_runtime_folder() {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    if std::env::var_os("XDG_RUNTIME_DIR").is_some_and(|d| !d.is_empty()) {
        return;
    }
    // SAFETY: getuid cannot fail.
    let me = unsafe { libc::getuid() };
    let folder = std::path::PathBuf::from(format!("/tmp/spatiand-host-{me}"));
    let _ = std::fs::DirBuilder::new().mode(0o700).create(&folder);
    // Somebody else's folder of that name, or a link to elsewhere, is not used.
    match std::fs::symlink_metadata(&folder) {
        Ok(m) if m.is_dir() && m.uid() == me && m.mode() & 0o077 == 0 => {
            std::env::set_var("XDG_RUNTIME_DIR", &folder);
        }
        _ => {
            eprintln!(
                "spatiand-host: XDG_RUNTIME_DIR is not set, and {} is not a folder of this account's alone to use instead",
                folder.display()
            );
            std::process::exit(1);
        }
    }
}

/// The GPU's render node: the first, unless another is named.
fn render_node() -> String {
    std::env::var("SPATIAND_RENDER_NODE").unwrap_or_else(|_| "/dev/dri/renderD128".into())
}

/// **A host that has started without the GPU begins anew when it can have it**, of which the system tells: as when it
/// was started, everything follows from what it can do then -- the applications it offers, an X server for them, the links
/// they open, a gamepad, the sound. It had none of that before, so nobody loses anything but the link, for a moment.
fn begin_anew_with(awaited: nodes::Awaited, handle: &smithay::reexports::calloop::LoopHandle<'static, state::Host>) -> Result<(), Box<dyn std::error::Error>> {
    use smithay::reexports::calloop::{generic::Generic, Interest, Mode, PostAction};
    let source = Generic::new(awaited, Interest::READ, Mode::Level);
    handle.insert_source(source, |_, awaited, _| {
        // SAFETY: it is not dropped here, and keeps its descriptor.
        let there = unsafe { awaited.get_mut() }.told();
        AGAIN.store(there, std::sync::atomic::Ordering::Relaxed);
        Ok(if there { PostAction::Remove } else { PostAction::Continue })
    })?;
    Ok(())
}

/// What a machine that shows applications does it with.
struct Pictures {
    /// What draws the windows: GLES on the render node.
    renderer: GlesRenderer,
    /// What their pictures are encoded as, by the node's driver through VA-API: its first encoder whose
    /// pictures decode ([`proof`]).
    codec: Codec,
    /// Those that would have been taken before it, and what is wrong with each.
    passed_over: Vec<(Codec, String)>,
    /// Why its pictures could not be tried, if they could not.
    not_proved: Option<String>,
    /// The largest picture it takes.
    most: (u32, u32),
}

impl Pictures {
    /// What this host does, for `--check` to print a line for each: also of one that has been running for a while, which
    /// found it out as it started ([`control::Asked::Pictures`]).
    fn said(&self, node: &str) -> String {
        let most = (self.most != proof::LARGEST).then(|| format!("; windows of {}x{} at the most", self.most.0, self.most.1));
        let not_proved = self.not_proved.as_ref().map(|why| format!("; not proved: {why}"));
        said_of(node, self.codec, &self.passed_over) + &not_proved.unwrap_or_default() + &most.unwrap_or_default()
    }
}

fn said_of(node: &str, codec: Codec, passed_over: &[(Codec, String)]) -> String {
    let not = passed_over.iter().map(|(codec, why)| format!("; not as {}: {why}", codec.label()));
    std::iter::once(format!("{} by VA-API on {node}", codec.label())).chain(not).collect()
}

/// What `--check` says of applications in the glasses: what the host that is `running` does, if one is and says so,
/// which it found out as it started; and what one would that is started `now`, by this terminal's login.
fn shown_in_the_glasses(now: &Result<String, String>, running: &Option<Result<String, String>>) -> Vec<String> {
    const WHAT: &str = "  applications shown in the glasses:  ";
    const ANEW: &str = "`systemctl --user restart spatiand-host`";
    let as_what = |said: &str| said.split("; ").next().unwrap_or_default().to_string();
    let listed = |said: &str| {
        let more = said.split("; ").skip(1).map(|more| format!("      {more}"));
        std::iter::once(format!("{WHAT}yes ({})", as_what(said))).chain(more).collect::<Vec<_>>()
    };
    match (now, running) {
        (Err(why), Some(Ok(running))) => {
            let mut lines = listed(running);
            lines.push(format!("      One that is started now would show none: {why}"));
            lines
        }
        (Err(why), _) => vec![format!("{WHAT}no -- {why}")],
        (Ok(now), None) => listed(now),
        (Ok(now), Some(Ok(running))) => {
            let mut lines = listed(running);
            // (One built before this says the codec alone.)
            let codec = |said: &str| said.split([' ', ';']).next().map(str::to_string);
            if codec(now) != codec(running) {
                lines.push(format!("      One that is started now would send them as {}: {ANEW}", as_what(now)));
            }
            lines
        }
        (Ok(now), Some(Err(why))) => vec![
            format!("{WHAT}not by the host that is running here -- {why}"),
            format!("      One that is started now would show them, as {}: {ANEW}", as_what(now)),
        ],
    }
}

/// What draws the windows and what encodes the pictures of them, proved to work. Otherwise why not, in
/// words for the person whose machine it is. An NVIDIA card on its own driver draws and has no VA-API
/// encoder; a server may have no GPU at all.
fn open_renderer(node: &str) -> Result<Pictures, String> {
    let renderer = gpu::renderer(node)?;
    // Asked before the encoder asks it, or its answer would be put down to the driver.
    spatiand_ffmpeg::usable()?;
    // Opened once here, at an ordinary size, tried and let go: a window's own is opened when it has a
    // size.
    let size = (1280, 720);
    let tried = proof::first_that_decodes(&proof::CODECS, |codec| {
        let mut encoder = Encoder::new(node, codec, size.0, size.1, 4000, 60).map_err(|e| e.to_string())?;
        Ok((encoder.some(proof::PICTURES).map_err(|e| e.to_string())?, size))
    });
    match tried {
        Ok(proof::Taken { codec, passed_over, not_proved }) => {
            // (What it says of a size it does not take is no news here.)
            let most = encode::quietly(|| proof::largest(|w, h| Encoder::new(node, codec, w, h, 4000, 60).is_ok(), size));
            Ok(Pictures { renderer, codec, passed_over, not_proved, most })
        }
        Err(wrong) => {
            let each: Vec<String> = wrong.iter().map(|(codec, why)| format!("{}: {why}", codec.label())).collect();
            Err(format!("its GPU's driver has no encoder by VA-API that works ({})", each.join("; ")))
        }
    }
}

/// Whether a program this one started has ended and is not collected yet: one look, whatever runs,
/// and it is left where it is.
fn something_has_ended() -> bool {
    // SAFETY: waitid fills in `which`, and with WNOWAIT takes nothing away.
    unsafe {
        let mut which: libc::siginfo_t = std::mem::zeroed();
        let looked = libc::waitid(libc::P_ALL, 0, &mut which, libc::WEXITED | libc::WNOHANG | libc::WNOWAIT);
        looked == 0 && which.si_pid() != 0
    }
}

/// Collect those of `children` that have ended: which, and how, as `waitpid` says it.
///
/// **Those and no other.** What a thread of this program starts and waits for is that thread's to
/// collect: when the loop took whatever had ended, the thread was told "No child processes", and never
/// how it had.
fn collect(children: impl IntoIterator<Item = i32>) -> Vec<(i32, i32)> {
    let ended = |child| {
        let mut status = 0;
        // SAFETY: waitpid with WNOHANG on a child of this process's own.
        let pid = unsafe { libc::waitpid(child, &mut status, libc::WNOHANG) };
        (pid == child).then_some((child, status))
    };
    children.into_iter().filter_map(ended).collect()
}

/// `--check`: what this machine can do as a host, said to the person installing it. Nothing is
/// started, and a running host is not disturbed.
fn check() {
    let found = |program: &str| {
        std::env::var_os("PATH")
            .map(|path| std::env::split_paths(&path).any(|folder| folder.join(program).is_file()))
            .unwrap_or(false)
    };
    println!("spatiand-host {}", env!("CARGO_PKG_VERSION"));
    println!("  settings and devices kept in step:  yes");
    let pictures = open_renderer(&render_node());
    // What can be done now, and by this terminal's login, may not be so for the host that is running.
    let running = control::shown_by_the_running_host();
    for line in shown_in_the_glasses(&pictures.as_ref().map(|pictures| pictures.said(&render_node())).map_err(String::clone), &running) {
        println!("{line}");
    }
    for line in nodes::to_have(&render_node()) {
        println!("      {line}");
    }
    if pictures.is_ok() {
        if let Ok(which) = spatiand_ffmpeg::usable() {
            println!("  their pictures encoded by:          {which}");
        }
        println!(
            "  X11 applications:                   {}",
            if found("Xwayland") { "yes" } else { "no -- Xwayland is not installed" }
        );
        println!(
            "  their sound, and the microphone:    {}",
            if let Err(why) = spatiand_pipewire::usable() {
                format!("no -- PipeWire's library is not here: {why}")
            } else {
                "yes".to_string()
            }
        );
        let uinput = std::fs::OpenOptions::new().write(true).open("/dev/uinput").is_ok();
        println!(
            "  the controller, as a gamepad here:  {}",
            if uinput { "yes" } else { "no -- /dev/uinput cannot be written to by this account: README.txt, \"The controller\"" }
        );
    }
    match would_answer_the_portal(pictures.is_ok() && !matches!(running, Some(Err(_))), links::opener().is_some(), portal::check) {
        Ok(()) => println!("  links asked of the desktop portal:  yes"),
        Err(why) => println!("  links asked of the desktop portal:  no -- {why}"),
    }
}

/// For `--check`: whether a host here answers the desktop portal's open-link call, or why not. As
/// [`run_host`] has it: only one that shows applications and has the opener beside it sends links, and
/// only one that sends links asks for the portal's name, where `portal` then says what comes of that.
fn would_answer_the_portal(shows_applications: bool, has_opener: bool, portal: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    if !shows_applications {
        return Err("this host shows no applications, so it sends no links".into());
    }
    if !has_opener {
        return Err(format!("{} is not beside this program", spatiand_host_open::PROGRAM));
    }
    portal()
}

/// Start a catalogue entry — unless it is already running.
///
/// A session asks for what it wants to see, and on a reconnection it asks again: it cannot
/// know what is already running here. Starting a second copy is the wrong answer, because the
/// point of the host owning the application is that there is one of it.
///
/// `None`: it is put off until its sink is there and its default browser is found, and what comes of it is said then, to
/// this client of the host's own socket if that is who asks.
fn start_app(host: &mut state::Host, catalog: &Catalog, app: &str, client: Option<u64>) -> Option<Result<(), String>> {
    if host.windows.iter().any(|w| w.app == app) {
        log_sparingly!(info, "{app} is already running; showing the one that is");
        return Some(Ok(()));
    }
    // **Nor while the one already asked for is on its way.** Running was judged by windows
    // alone, and an application has none for its first second or several: a session that asked,
    // lost the link and asked again on coming back -- or a launcher pressed twice -- got two.
    let put_off = host.put_off.iter_mut().find(|one| one.app == app).map(|one| one.ended = false).is_some();
    if put_off || still_starting(host.starting.get(app).map(|(_, at)| at.elapsed())) {
        log_sparingly!(info, "{app} is already starting; waiting for the one that is");
        return Some(Ok(()));
    }
    let Some(entry) = catalog.get(app) else { return Some(Err(format!("{app} is not in the catalogue"))) };
    let until = host.sounds.as_mut().and_then(|s| s.prepare(entry));
    let looked = look_for_its_browser(host, entry);
    if until.is_some() || looked.is_some() || !host.put_off.is_empty() {
        host.put_off.push(state::PutOff { app: app.to_string(), until: until.unwrap_or_else(Instant::now), looked, client, ended: false });
        return None;
    }
    Some(launch_app(host, entry))
}

/// Have the default browser looked for that this application will have, for its links. See `links::Links::look`.
fn look_for_its_browser(host: &mut state::Host, entry: &spatiand_stream::App) -> Option<links::Looked> {
    let env = apps::environment(entry, &host.socket_name, host.x11_display, None).into_iter().collect();
    host.links.as_mut()?.look(entry, &env, &|key| std::env::var(key).ok())
}

/// Say to whoever asked for an application that it has been started, or why not: a client of the host's own socket,
/// or the log of a session's.
fn say_what_came_of(app: &str, started: Result<(), String>, client: Option<u64>, control: Option<&control::Control>) {
    match (client.zip(control), started) {
        (Some((client, control)), Ok(())) => control.tell(client, &format!("launched {app}")),
        (Some((client, control)), Err(e)) => control.tell(client, &format!("failed {e}")),
        (None, Ok(())) => {}
        (None, Err(e)) => log::warn!("a session asked for {app}: {e}"),
    }
}

/// Start this now.
fn launch_app(host: &mut state::Host, entry: &spatiand_stream::App) -> Result<(), String> {
    let mut sound = host.sounds.as_ref().map(|s| s.environment(&entry.id)).unwrap_or_default();
    // And where to listen, which is the headset's own microphone once a session sends it. The
    // name is in the environment whether or not anything is arriving yet: an application reads
    // it once, at startup, and the buddy may start speaking later. See `microphone`.
    if !sound.is_empty() {
        sound.extend(microphone::environment());
    }
    // A viewer started for a session with no glasses on should start as an ordinary window, not
    // start as a room and be told a moment later; see `appcontrol::glasses_word`.
    let started_without_glasses = !host.glasses && entry.kind == spatiand_stream::AppKind::Vr;
    if started_without_glasses {
        sound.push(("SPATIAND_GLASSES".into(), "0".into()));
    }
    let x11 = xwayland::for_an_application(host);
    let pose = host.pose_fd.as_ref().map(std::os::fd::AsFd::as_fd);
    let key = host.keys.cut(&entry.id);
    let launched = apps::launch(entry, &host.socket_name, x11, &sound, pose, host.links.as_mut(), key.as_deref())
        .map_err(|e| format!("could not start {}: {e}", entry.id))?;
    host.started.insert(launched.pid as i32, entry.id.clone());
    host.starting.insert(entry.id.clone(), (launched.pid as i32, Instant::now()));
    if let Some(links) = host.links.as_mut() {
        links.started(&entry.id, launched.env);
    }
    if let Some(control) = launched.control {
        appcontrol::watch(host, entry.id.clone(), control);
        // It was told at launch, in its environment. Recorded, because otherwise the host takes
        // it for an application that assumes glasses and says nothing when they are plugged in:
        // a viewer started on a bare Mac would stay a window for good.
        if started_without_glasses {
            host.told_glasses.insert(entry.id.clone(), false);
        }
    }
    Ok(())
}

/// How long a window whose encoder failed is left alone before another is tried.
///
/// A window with no stream is one that has something new to send, so the turn after a failure
/// tried again, and the one after: an encoder the driver would not open -- a size it does not
/// do, a GPU out of surfaces -- was opened two hundred and fifty times a second, each try a VA
/// display and a line in the log, and the loop that serves every other window did little else.
const ENCODER_RETRY: Duration = Duration::from_secs(2);

/// Whether a window's encoder failed too lately to be tried again: `failed` is when it did, on
/// the loop's clock, and the size it was for. A window that has changed size since is tried at
/// once, the size being the likeliest thing to have been wrong.
fn waiting_out_a_failure(failed: Option<&(Duration, (u32, u32))>, size: (u32, u32), now: Duration) -> bool {
    failed.is_some_and(|(at, was)| *was == size && now.saturating_sub(*at) < ENCODER_RETRY)
}

/// How long an application started and not yet seen is taken to be on its way.
///
/// It stops being so the moment its first window opens or its process ends, so this is only
/// for one that does neither: alive, and showing nothing. Long enough for a game behind a
/// launcher and a compatibility layer; not for ever, because asking again is all a buddy can
/// do about an application that hung before it drew anything.
const STARTING_FOR: Duration = Duration::from_secs(60);

/// Whether an application started `ago` -- `None` if it is not one started and still unseen --
/// is still on its way, so that asking for it again starts nothing.
fn still_starting(ago: Option<Duration>) -> bool {
    ago.is_some_and(|ago| ago < STARTING_FOR)
}

/// A pairing in progress.
struct Pairing {
    /// The terminal that asked for it: where the code and what became of it are said.
    client: u64,
    /// Its code, its clock and its attempts. See `spatiand_stream::pairing`.
    window: Window,
}

/// An attempt that did not prove the code: said at the terminal, and the window closed when it
/// was the last. `true` when it closed.
fn pairing_failed(
    pairing: &mut Option<Pairing>,
    verdict: Verdict,
    who: &Fingerprint,
    control: Option<&control::Control>,
) -> bool {
    let Some(p) = pairing.as_ref() else { return false };
    let tell = |line: &str| {
        if let Some(control) = control {
            control.tell(p.client, line);
        }
    };
    match verdict {
        Verdict::Wrong { left } => {
            log::info!("session {} did not prove the pairing code; {left} attempts left", who.short());
            tell(&format!("wrong {} {left}", who.short()));
            false
        }
        Verdict::Locked => {
            log::warn!("three attempts at the pairing code failed; pairing closed");
            tell("locked");
            *pairing = None;
            true
        }
        Verdict::Paired(_) | Verdict::Stray => false,
    }
}

/// Write a session down as trusted, and shut the gate behind it.
fn admit_pairing(
    paired: &mut pair::Paired,
    disk: &mut disk::Disk,
    gate: &Gate,
    who: &Fingerprint,
) {
    if paired.trust(who) {
        log::info!("paired with {who}");
    }
    disk.trusts(paired, Some(*who));
    gate.set_open(false);
}

/// Everybody who lets somebody in here is told whom.
fn these_are_trusted(paired: &pair::Paired, gate: &Gate, net: Option<&Net>, minder: Option<&spatipal_host::Minder>) {
    gate.set_paired(paired.fingerprints());
    if let Some(minder) = minder {
        minder.trust(&paired.fingerprints());
    }
    if let Some(net) = net {
        net.set_paired(paired.fingerprints());
    }
}

/// What a window has been said to be: its eye layout and its layer.
fn presented(host: &state::Host, window: u32) -> (spatiand_stream::Eyes, spatiand_stream::Layer) {
    host.windows.iter().find(|t| t.id.0 == window).map(|t| appcontrol::presented(host, t)).unwrap_or_default()
}

/// Everything a session is told when it is let in.
fn greet(
    net: &Net,
    host: &state::Host,
    catalog: &Catalog,
    streams: &mut HashMap<u32, Stream>,
    recording: bool,
) {
    net.send(ToSession::Control(HostMessage::Welcome {
        version: spatiand_stream::VERSION,
        host: hostname(),
        reattached: !streams.is_empty(),
        reads_away: true,
    }));
    // A session arriving to find something already listening should start sending straight
    // away, rather than when the next application opens a microphone.
    if recording {
        net.send(ToSession::Control(HostMessage::Microphone { wanted: true }));
    }
    net.send(ToSession::Control(HostMessage::Catalog {
        apps: catalog.apps.clone(),
    }));
    // Whatever is already open: a session arriving second finds the room as it was left.
    for tracked in &host.windows {
        net.send(ToSession::Control(HostMessage::Opened(info(tracked))));
        // And what it is *sending*, which a session that arrived after the stream opened has
        // no other way to learn. Without this a reattached session shows a window that never
        // paints: it has been told the window exists and never told what the pictures are.
        if let Some(stream) = streams.get(&tracked.id.0) {
            net.send(ToSession::Control(HostMessage::Stream {
                window: tracked.id,
                codec: stream.encoder.codec,
                width: stream.encoder.width,
                height: stream.encoder.height,
                eyes: presented(host, tracked.id.0).0,
            }));
        }
        // And what it is in the room, if it is anything other than a window: a session that
        // arrives while a viewer is already the world has to be told, or it sees a window.
        for said in appcontrol::said_before(host, tracked) {
            net.send(ToSession::Control(said));
        }
    }
    for stream in streams.values_mut() {
        // Send the picture as it is now, even though nothing has changed.
        //
        // "Only send what changed" is right until somebody arrives, and then it is exactly
        // wrong: a still window has nothing to send, so a session that attaches to one is
        // shown nothing at all and sits looking at an empty frame for as long as the
        // application stays still. Forgetting what was last encoded forces one fresh frame.
        stream.encoded_at = 0;
        stream.wants_keyframe = true;
    }
}

/// Paste here into this, through the same path an application's paste takes. See `control`.
fn paste_into(host: &mut state::Host, into: std::io::PipeWriter) {
    // With no session there is nobody to ask, and a paste that would have asked ends empty.
    let out = host
        .out
        .clone()
        .unwrap_or_else(|| tokio::sync::mpsc::unbounded_channel().0);
    host.clipboard.paste_here(
        "text/plain;charset=utf-8".into(),
        into.into(),
        &host.seat,
        host.xwm.as_mut(),
        &host.loop_handle,
        &out,
    );
}

/// Act on one thing the session said about the clipboard.
///
/// Its own function because each arm needs a different set of the compositor's parts, and
/// because the borrow checker will not have `host.clipboard` and `host.seat` reached through
/// `host` twice -- see `clipboard::Clipboard::session_offered`.
fn clipboard_said(host: &mut state::Host, what: spatiand_stream::control::Clipboard) {
    use spatiand_stream::control::Clipboard as Says;
    let Some(out) = host.out.clone() else { return };
    match what {
        Says::Offer {
            mime_types,
            text,
            bytes,
        } => {
            let held = spatiand_stream::clipboard::Held {
                mime_types,
                text,
                bytes,
            };
            host.clipboard.session_offered(
                held,
                &host.display_handle,
                &host.seat,
                host.xwm.as_mut(),
            );
        }
        Says::Want { mime_type, pieces } => {
            crate::clipboard::Clipboard::note_session_paste(&mime_type);
            host.clipboard
                .session_wants(mime_type, pieces, &host.seat, host.xwm.as_mut(), &host.loop_handle, &out)
        }
        Says::Data { mime_type, bytes } => host.clipboard.arrived(&mime_type, bytes),
        Says::Piece { pieces, bytes, more } => host.clipboard.piece_arrived(pieces, bytes, more),
    }
}

/// This machine's clock for input, in milliseconds. Wraps; only differences mean anything.
fn arrival_ms() -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u32)
        .unwrap_or(0)
}

/// Act on one thing the session said: its number, and whose it is.
fn said(
    host: &mut state::Host,
    disk: &disk::Disk,
    session: (u64, Fingerprint),
    catalog: &Catalog,
    (message, held): (spatiand_stream::ClientMessage, spatiand_stream::link::Held),
    streams: &mut HashMap<u32, Stream>,
    pads: &mut pad::Pads,
    pacer: &mut Pacer,
) {
    use spatiand_stream::ClientMessage as Says;
    match message {
        Says::Clipboard(what) => clipboard_said(host, what),
        Says::ConfigSync(what) => {
            // What there is to say to that comes back as something found, for this session alone.
            disk.said(session, what, held);
        }
        Says::Bandwidth(b) => {
            let kbit = b.max_kbit.clamp(1_000, 400_000);
            if host.session_max_kbit != Some(kbit) {
                log::info!("the session can take {kbit} kbit/s");
            }
            host.session_max_kbit = Some(kbit);
        }
        Says::Glasses { on } => {
            if host.glasses != on {
                log::info!("the session {} glasses on", if on { "has" } else { "has no" });
            }
            host.glasses = on;
        }
        // Whether it has SpatiMesh to open links in: from now on the links the applications here
        // open go to it (`links`).
        Says::Links { opens, says_had } => {
            log::info!(
                "the session {}",
                match (opens, host.links.is_some()) {
                    (true, true) => "opens links: those the applications here open go to it",
                    (true, false) => "opens links, but this host sends none (no spatiand-host-open beside it)",
                    (false, _) => "opens no links: those the applications here open open here",
                }
            );
            host.session_opens_links = opens;
            if let Some(links) = host.links.as_mut() {
                links.sent.says_had = says_had;
            }
        }
        // From now on a menu that its window is too small for hangs past the edge (`beside`).
        Says::Reads { beside, shapes } => {
            (host.session_shows_beside, host.session_has_a_pointer) = (beside, shapes);
            host.pointer.is_untold();
        }
        // It has that link: not one to be opened here when it goes.
        Says::LinkHad { id } => {
            if let Some(links) = host.links.as_mut() {
                links.sent.had(id);
            }
        }
        // **That link, here instead**: the buddy asked from the application's window's menu, or
        // the device could not open it or give it its way back.
        Says::LinkHere { id } => link_here(host, id),
        Says::Hello {
            version,
            session,
            refresh_mhz,
            ..
        } => {
            log::info!("session {session} speaks version {version}");
            // **Its display's rate is the rate here.** It was read and dropped, so every
            // session was paced and budgeted as a 60 Hz one: the glasses' 72 got sixty
            // pictures a second, one in six of their frames showing the last picture again.
            // The encoders made for the old rate are made again for this one, where they are
            // used (see `encode_window`).
            let rates = pacer.rates().for_display(refresh_mhz);
            if rates.refresh_mhz != pacer.rates().refresh_mhz {
                log::info!("the session's display runs at {:.1} Hz", rates.refresh_mhz as f32 / 1000.0);
                pacer.set_rates(rates);
            }
            // A session's event times are its own clock; a new one starts a new mapping.
            host.session_max_kbit = None;
            host.event_clock = spatiand_stream::EventClock::default();
        }
        Says::Launch { app } => {
            if let Some(started) = start_app(host, catalog, &app, None) {
                say_what_came_of(&app, started, None, None);
            }
        }
        Says::Input { window, input } => {
            input::apply(host, window, input, arrival_ms());
        }
        // The same, at the time the buddy did it: the intervals between events are the
        // buddy's, not the link's. See `spatiand_stream::EventClock`.
        Says::InputAt {
            window,
            input,
            time_ms,
        } => {
            let time = host.event_clock.place(time_ms, arrival_ms());
            input::apply(host, window, input, time);
        }
        Says::Focus { window } => input::focus(host, window),
        Says::Pad(state) => pads.apply(&state),
        Says::WantKeyframe { window } => {
            if let Some(stream) = streams.get_mut(&window.0) {
                // And a frame to put it in: asking for a keyframe when the window is still
                // would otherwise be answered by silence, which is what the asking was about.
                stream.encoded_at = 0;
                stream.wants_keyframe = true;
            }
        }
        Says::Configure {
            window,
            width,
            height,
        } => {
            // The buddy dragged the window's frame. Resizing the *application* is what makes
            // this feel like a window rather than a video of one: the picture stops being
            // stretched, and the application lays itself out for the shape it now has. Asked by
            // the rule both ends keep (`sizing`): a size that is the window's own asks nothing.
            let Some(tracked) = host.windows.iter().find(|t| t.id == window) else {
                return;
            };
            sizing::ask(tracked.id.0, &tracked.window, width, height);
        }
        // **Which windows nobody sees**: none of their pictures is made from now on, and each
        // that is back is sent a key frame at once, without waiting for its next slot.
        Says::Away { windows } => {
            for id in away::set(host, &windows) {
                if let Some(stream) = streams.get_mut(&id.0) {
                    stream.encoded_at = 0;
                    stream.wants_keyframe = true;
                    stream.not_before = None;
                }
            }
        }
        Says::Close { window } => {
            if let Some(tracked) = host.windows.iter().find(|t| t.id == window) {
                close_window(&tracked.window);
            }
        }
        Says::ForceQuit { app } => {
            if kill_app(host, &app) == 0 {
                log::warn!("asked to force-quit {app}, which is not running");
            }
        }
        other => log::debug!("nothing yet handles {other:?}"),
    }
}

/// **A link that an application here asked to open**, by the opener or by the desktop portal, sent to
/// the session `session` -- whoever is attached -- for SpatiMesh on the device; or why it stays here
/// (`links::Links::ask`). Neither the log nor the answer carries the link whole.
fn send_link(host: &mut state::Host, net: Option<&Net>, session: Option<u64>, app: &str, url: String) -> Result<(), String> {
    let who = match (session, host.session_opens_links) {
        (None, _) => links::Session::Away,
        (Some(_), false) => links::Session::Keeps,
        (Some(_), true) => links::Session::Opens,
    };
    let site = link_for_log(&url);
    let now = Instant::now();
    let decided = match (net, host.links.as_mut()) {
        (Some(net), Some(links)) => links.ask(app, &url, who, now).map(|(id, back)| (net, links, id, back)).map_err(|stays| stays.why()),
        (None, _) => Err("this host is not serving a session".to_string()),
        (_, None) => Err("this host sends no links".to_string()),
    };
    match decided {
        Ok((net, links, id, back)) => {
            // Its sign-in's way back, for as long as a sign-in takes, to this session and no other
            // connection.
            if let (false, Some(session)) = (back.is_empty(), session) {
                links.sent.ways.offer(session, id, &back, now + spatiand_stream::way_back::OPEN_FOR);
            }
            log::info!(
                "{app} opens a link to {site}: sent to the session, for SpatiMesh{}",
                if back.is_empty() { String::new() } else { format!(", with its way back to port {back:?} here") }
            );
            net.send(ToSession::Control(HostMessage::OpenLink { id, app: app.to_string(), url, back }));
            Ok(())
        }
        Err(why) => {
            log_sparingly!(info, "{app} opens a link to {site} here: {why}");
            Err(why)
        }
    }
}

/// **A link asked of the desktop portal**, which this host answers where no desktop does (`portal`):
/// what the opener would have done with it, had the same program run `xdg-open`, by the opener's own
/// rules. Whether it was opened, there or here.
fn portal_link(host: &mut state::Host, net: Option<&Net>, session: Option<u64>, asked: portal::Asked) -> bool {
    use spatiand_host_open::{asked as opener_asked, gives_up, may_ask, turn, Asked};
    let app = host.whose(&asked.line);
    // What whoever asks can cause is in the log only so often, and what a stranger does hides nothing of an
    // application's.
    let log = |line: String| match app {
        Some(_) => log_sparingly!(info, "portal: {line}"),
        None => portal::log_for_a_caller(&line),
    };
    let site = link_for_log(&asked.url);
    let Some(links) = host.links.as_mut() else { return false };
    // An environment of this host's making, whoever asks.
    let env = links.env_for(app.as_deref(), &asked.line);
    // Asked for by what this computer's own opener started, again and again.
    if gives_up(&env) {
        log(format!("{site} came back here {} times through this computer's own opener; not opened", turn(&env)));
        return false;
    }
    match &app {
        Some(app) => {
            let ask = may_ask(&env) && matches!(opener_asked(&[asked.url.as_str().into()]), Asked::Link(_));
            if ask && send_link(host, net, session, app, asked.url.clone()).is_ok() {
                return true;
            }
        }
        // **Nobody's of this host's, and never sent to the device.** The one place that says so.
        None => match links.for_a_stranger(&asked.url, Instant::now()) {
            Ok(()) => log(format!("{site} was asked for by a program that is no application of this host's; it opens here")),
            Err(why) => {
                log(format!("{site} was asked for by a program that is no application of this host's, and is not opened: {why}"));
                return false;
            }
        },
    }
    let Some(links) = host.links.as_mut() else { return false };
    match links.open_in(&asked.url, &env) {
        Ok(opener) => {
            let pid = opener.id() as i32;
            links.openers.insert(pid);
            log(format!("{site} is handed to this computer's own opener{} (pid {pid})", app.as_ref().map(|app| format!(", for {app}")).unwrap_or_default()));
            if let Some(app) = app {
                host.started.insert(pid, app);
            }
            true
        }
        Err(why) => {
            log(format!("{site} is not opened: {why}"));
            false
        }
    }
}

/// **A link that crossed, opened on this computer instead** (`ClientMessage::LinkHere`): by this
/// computer's own opener, in the environment of the application that asked, and belonging to it
/// -- its windows and its sound are that application's -- as a browser it started itself would be.
/// Its ways back close. Where it cannot be (the link is not kept) the session is told why, on its
/// card.
fn link_here(host: &mut state::Host, id: u32) {
    let Some(links) = host.links.as_mut() else { return };
    let opened = match links.sent.take(id) {
        None => Err("that link is no longer kept here".to_string()),
        Some(crossed) => {
            let what = format!("{} opens a link to {} here", crossed.app, link_for_log(&crossed.url));
            open_crossed(host, crossed).map(|pid| log::info!("{what}, as the session asked (pid {pid})"))
        }
    };
    if let Err(why) = opened {
        log::info!("the session asked for a link to be opened here, and it was not: {why}");
        if let Some(out) = host.out.as_ref() {
            let _ = out.send(crate::net::ToSession::Control(HostMessage::Notice { text: format!("{}\nA link was not opened here: {why}", hostname()) }));
        }
    }
}

/// **The session has gone**, or another has come: nobody opens links until one says so again, and
/// the ways back it had close. A link it was sent and never said it had was on its way as the
/// connection died -- a device that goes to sleep or out of reach says nothing, and is only known to
/// be gone when it has been silent for a while -- and the application was told that it was opened:
/// it is opened here, as [`link_here`] would have.
fn links_left(host: &mut state::Host) {
    host.session_opens_links = false;
    for crossed in host.links.as_mut().map(|links| links.sent.session_changed()).unwrap_or_default() {
        let what = format!("{}'s link to {}", crossed.app, link_for_log(&crossed.url));
        match open_crossed(host, crossed) {
            Ok(pid) => log::info!("{what} is opened here (pid {pid}): the session has gone, and never said that it had it"),
            Err(why) => log::warn!("{what} was not opened here ({why}), and the session it was sent to has gone"),
        }
    }
}

/// Open a link that crossed here: the opener's process, which is the application's from now on.
fn open_crossed(host: &mut state::Host, crossed: links::Crossed) -> Result<u32, String> {
    let links = host.links.as_mut().ok_or("this host sends no links")?;
    let pid = links.open_here(&crossed)?.id();
    links.openers.insert(pid as i32);
    host.started.insert(pid as i32, crossed.app);
    Ok(pid)
}

/// Ask a window to close: `xdg_toplevel.close`, or `WM_DELETE_WINDOW` for an X11 one.
fn close_window(window: &smithay::desktop::Window) {
    if let Some(x11) = window.x11_surface() {
        if let Err(e) = x11.close() {
            log::warn!("could not ask an X11 window to close: {e}");
        }
    } else if let Some(toplevel) = window.toplevel() {
        toplevel.send_close();
    }
}

/// What a window calls itself, as its application last said.
fn title_of(tracked: &state::Tracked) -> String {
    use smithay::wayland::compositor::with_states;
    use smithay::wayland::shell::xdg::XdgToplevelSurfaceData;
    if let Some(x11) = tracked.window.x11_surface() {
        let title = x11.title();
        return if title.is_empty() { x11.class() } else { title };
    }
    let Some(toplevel) = tracked.window.toplevel() else {
        return String::new();
    };
    with_states(toplevel.wl_surface(), |states| {
        states
            .data_map
            .get::<XdgToplevelSurfaceData>()
            .and_then(|data| data.lock().ok().and_then(|d| d.title.clone()))
            .unwrap_or_default()
    })
}

fn info(tracked: &state::Tracked) -> WindowInfo {
    let size = tracked.window.geometry().size;
    WindowInfo {
        window: tracked.id,
        app: tracked.app.clone(),
        title: title_of(tracked),
        width: size.w.max(0) as u32,
        height: size.h.max(0) as u32,
        parent: None,
    }
}

fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|name| name.trim().to_string())
        .unwrap_or_else(|_| "host".into())
}

/// Composite one window and encode the result, opening an encoder the first time.
#[allow(clippy::too_many_arguments)]
fn encode_window(
    streams: &mut HashMap<u32, Stream>,
    compose_ms: &mut Vec<f32>,
    composer: &mut Composer,
    renderer: &mut GlesRenderer,
    node: &str,
    codec: Codec,
    id: u32,
    window: &smithay::desktop::Window,
    menus: &[(
        smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
        smithay::utils::Rectangle<i32, smithay::utils::Logical>,
    )],
    size: (u32, u32),
    pts_ms: i64,
    fps: u32,
    kbit: u32,
) -> Result<Vec<Coded>, String> {
    // Asked before an encoder may be let go of, and before one has what was drawn: see `gpu`.
    let reset = |renderer: &mut GlesRenderer| if gpu::was_reset(renderer) { Err("the GPU was reset".to_string()) } else { Ok(()) };
    reset(renderer)?;
    // An encoder is fixed to one picture size, so a resized window gets a new one rather than a
    // stretched stream. It also owns the buffer everything is drawn into.
    let stale = streams.get(&id).is_some_and(|s| {
        s.encoder.width != size.0
            || s.encoder.height != size.1
            || s.fps != fps
            || (budget::worth_changing(s.kbit, kbit) && s.built.elapsed() >= REBUDGET_EVERY)
    });
    if let Some(s) = streams.get(&id).filter(|_| stale) {
        if s.encoder.width == size.0 && s.encoder.height == size.1 {
            log::info!("window {id}: {} -> {kbit} kbit/s", s.kbit);
        }
    }
    // The frame number carries on across a new encoder. A session drops any frame numbered at or
    // below the last one it showed, so starting again from 0 made every picture after a resize
    // -- or a change of bit rate -- "stale" until the count had caught up with the old one.
    let carried = if stale {
        streams.remove(&id).map_or(0, |s| s.frame)
    } else {
        0
    };
    if !streams.contains_key(&id) {
        // The rate the session's display runs at, or the buddy's ceiling where that is lower, which is
        // what the bits are shared out over. Not how often this window will actually draw.
        let encoder = Encoder::new(node, codec, size.0, size.1, kbit.max(500), fps)
            .map_err(|e| e.to_string())?;
        streams.insert(
            id,
            Stream {
                encoder,
                kbit,
                built: Instant::now(),
                fps,
                encoded_at: 0,
                frame: carried,
                wants_keyframe: true,
                not_before: None,
            },
        );
    }
    let stream = streams.get_mut(&id).expect("just made one");
    let drawing = Instant::now();
    composer.compose_into(renderer, window, menus, stream.encoder.canvas(), size)?;
    reset(renderer)?;
    compose_ms.push(drawing.elapsed().as_secs_f32() * 1000.0);
    let key = std::mem::take(&mut stream.wants_keyframe);
    stream
        .encoder
        .encode(pts_ms, key)
        .map_err(|e| e.to_string())
}

fn report(
    host: &state::Host,
    encode_ms: &mut Vec<f32>,
    compose_ms: &mut Vec<f32>,
    sent_bytes: &mut u64,
    sent_frames: u64,
    attached: bool,
    over: Duration,
) {
    if host.windows.is_empty() {
        log::debug!("loop alive, no windows");
        return;
    }
    log::debug!("loop alive, {} window(s)", host.windows.len());
    let secs = over.as_secs_f32().max(0.001);
    for tracked in &host.windows {
        let size = tracked.window.geometry().size;
        log::debug!(
            "window {} ({}) {}x{}",
            tracked.id.0,
            tracked.app,
            size.w,
            size.h
        );
    }
    if encode_ms.is_empty() {
        log::info!(
            "{} window(s), nothing to send{}",
            host.windows.len(),
            if attached { "" } else { ", nobody attached" }
        );
    } else {
        let n = encode_ms.len();
        let mean: f32 = encode_ms.iter().sum::<f32>() / n as f32;
        let worst = encode_ms.iter().cloned().fold(0.0f32, f32::max);
        let drawing: f32 = compose_ms.iter().sum::<f32>() / compose_ms.len().max(1) as f32;
        log::info!(
            "{windows} window(s), {n} frames in {secs:.1}s, {mean:.1} ms each ({drawing:.1} \
             drawing, worst {worst:.1}), {mbit:.1} Mbit/s, {sent_frames} sent",
            windows = host.windows.len(),
            mbit = *sent_bytes as f32 * 8.0 / secs / 1_000_000.0
        );
    }
    encode_ms.clear();
    compose_ms.clear();
    *sent_bytes = 0;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **`--check` speaks of the host that is running**: of the codec that one took as it started, and why not the one before it,
    /// whatever its own try has taken just now.
    #[test]
    fn a_check_says_what_the_running_host_does() {
        let node = "/dev/dri/renderD128";
        let hevc = said_of(node, Codec::H265, &[]);
        let fell_back = said_of(node, Codec::H264, &[(Codec::H265, "of 4 pictures its encoder made, 0 decode".into())]);
        let says = |now: &Result<String, String>, running| shown_in_the_glasses(now, &running).join("\n");
        let (yes, no) = ("  applications shown in the glasses:  yes", "  applications shown in the glasses:  no");
        assert_eq!(says(&Ok(hevc.clone()), None), format!("{yes} (HEVC by VA-API on {node})"));
        assert_eq!(says(&Ok(hevc.clone()), Some(Ok(hevc.clone()))), format!("{yes} (HEVC by VA-API on {node})"));
        let it_did = format!("{yes} (H.264 by VA-API on {node})\n      not as HEVC: of 4 pictures its encoder made, 0 decode");
        assert_eq!(says(&Ok(fell_back.clone()), None), it_did);
        let said = says(&Ok(hevc.clone()), Some(Ok(fell_back)));
        assert!(said.starts_with(&format!("{it_did}\n      One that is started now would send them as HEVC by VA-API")), "{said}");
        assert_eq!(says(&Ok(hevc.clone()), Some(Ok("HEVC".into()))), format!("{yes} (HEVC)"));
        let said = says(&Ok(hevc), Some(Err("no GPU".into())));
        assert!(said.starts_with(&format!("{no}t by the host that is running here -- no GPU\n      One that is started now")), "{said}");
        assert_eq!(says(&Err("no GPU".into()), None), format!("{no} -- no GPU"));
        assert_eq!(says(&Err("no GPU".into()), Some(Err("no node".into()))), format!("{no} -- no GPU"));
        assert_eq!(says(&Err("no GPU".into()), Some(Ok("HEVC".into()))), format!("{yes} (HEVC)\n      One that is started now would show none: no GPU"));
    }

    #[test]
    fn the_end_of_a_program_that_a_thread_here_waits_for_is_left_to_it() {
        let ends = |with: &str| std::process::Command::new("sh").args(["-c", &format!("exit {with}")]).spawn().unwrap();
        let (app, mut other) = (ends("3"), ends("4"));
        for child in [&app, &other] {
            // SAFETY: waits for this test's own child to end, and leaves it to be collected.
            let waited = unsafe { libc::waitid(libc::P_PID, child.id(), &mut std::mem::zeroed(), libc::WEXITED | libc::WNOWAIT) };
            assert_eq!(waited, 0);
        }
        let pid = app.id() as i32;
        assert!(something_has_ended());
        let ended = collect([pid]);
        assert_eq!(other.wait().expect("this one's to collect").code(), Some(4));
        assert_eq!(ended, [(pid, 3 << 8)]);
        assert_eq!(collect([pid]), [], "collected already");
    }

    /// **"Host settings" stays in the launcher when another release is installed over a running host**, as
    /// `tools/install-host.sh` does it. (Tried by another process, which is in a folder of its own.)
    #[test]
    fn what_is_beside_this_program_is_found_after_another_was_installed_over_it() {
        let me = std::env::current_exe().unwrap();
        let folder = me.with_extension(format!("installed-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let there = folder.join("spatiand-host");
        // (A copy is 200 MB.)
        std::fs::hard_link(&me, &there).unwrap();
        let ran = std::process::Command::new(&there).args(["--exact", "--ignored", "--nocapture", "tests::installed_over"]).output();
        for folder in [&folder, &folder.with_extension("old")] {
            let _ = std::fs::remove_dir_all(folder);
        }
        let ran = ran.unwrap();
        let said = String::from_utf8_lossy(&ran.stdout);
        assert!(ran.status.success() && said.contains("1 passed"), "{said}{}", String::from_utf8_lossy(&ran.stderr));
    }

    #[test]
    #[ignore = "run by the one before it, from a folder that it may move"]
    fn installed_over() {
        let folder = program().unwrap().parent().unwrap().to_path_buf();
        let settings = |at: &std::path::Path| std::fs::write(at.join("spatiand-host-config"), "").unwrap();
        settings(&folder);
        let offered = || read_catalog(&folder.join("no-apps.toml")).unwrap().apps.iter().any(|app| app.name == "Host settings");
        assert!(offered(), "as it starts");
        let old = folder.with_extension("old");
        std::fs::rename(&folder, &old).unwrap();
        std::fs::create_dir(&folder).unwrap();
        settings(&folder);
        let _ = std::fs::remove_dir_all(&old);
        assert!(offered(), "when another is installed");
    }

    #[test]
    fn a_window_whose_encoder_failed_is_left_alone_for_a_while() {
        let size = (1280, 800);
        let failed = (Duration::from_secs(10), size);
        // Never failed: nothing to wait for.
        assert!(!waiting_out_a_failure(None, size, Duration::from_secs(10)));
        // The next turn of the loop, four milliseconds on, and for the rest of the wait.
        assert!(waiting_out_a_failure(Some(&failed), size, Duration::from_millis(10_004)));
        assert!(waiting_out_a_failure(Some(&failed), size, Duration::from_millis(11_999)));
        assert!(!waiting_out_a_failure(Some(&failed), size, Duration::from_secs(10) + ENCODER_RETRY));
        // Resized meanwhile: tried at once.
        assert!(!waiting_out_a_failure(Some(&failed), (1920, 1080), Duration::from_millis(10_004)));
    }

    #[test]
    fn the_service_has_its_limit_where_systemd_reads_it() {
        let (mut section, mut limits) = ("", Vec::new());
        for line in include_str!("../dist/spatiand-host.service").lines() {
            match line.strip_prefix("StartLimit") {
                Some(limit) => limits.push((section, limit)),
                None if line.starts_with('[') => section = line,
                None => {}
            }
        }
        assert_eq!(limits, [("[Unit]", "IntervalSec=120"), ("[Unit]", "Burst=5")]);
    }

    #[test]
    fn check_says_yes_of_the_portal_only_where_the_host_would_ask_for_its_name() {
        let not_asked = || -> Result<(), String> { panic!("the bus was asked about a name that this host never asks for") };
        let why = would_answer_the_portal(false, true, not_asked).unwrap_err();
        assert!(why.contains("shows no applications"), "{why}");
        assert_eq!(would_answer_the_portal(false, false, not_asked).unwrap_err(), why);
        let why = would_answer_the_portal(true, false, not_asked).unwrap_err();
        assert!(why.contains(spatiand_host_open::PROGRAM), "{why}");
        assert_eq!(would_answer_the_portal(true, true, || Err("somebody has it".into())).unwrap_err(), "somebody has it");
        assert_eq!(would_answer_the_portal(true, true, || Ok(())), Ok(()));
    }

    #[test]
    fn an_application_just_started_is_not_started_again() {
        assert!(still_starting(Some(Duration::ZERO)));
        assert!(still_starting(Some(Duration::from_secs(20))));
        // Seen, ended, or never asked for: nothing is on its way.
        assert!(!still_starting(None));
        // Alive and showing nothing for this long: asking again is allowed to start it.
        assert!(!still_starting(Some(STARTING_FOR)));
    }
}
