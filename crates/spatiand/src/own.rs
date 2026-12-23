//! Spatiand's own applications: SpatiShelf, SpatiReel, SpatiLoupe, SpatiQuill, SpatiMesh, SpatiPal,
//! SpatiKey.
//!
//! They are programs Spatiand carries, each a process of its own that is a client of this
//! compositor like any other (`crates/spatiand-app`), and the same programs on the Deck, the
//! Mac and the Beam Pro. The launcher shows them behind one bubble, always first; this is
//! where that list comes from and how one is started. See `docs/spatiand-apps.md`.
//!
//! An application is listed only if its program is there to run, so a build that carries two
//! of the four shows two.
//!
//! After them come the applications installed into Spatiand (`spatiand_platform::installed`:
//! folders in `~/.local/share/spatiand/apps`, put there from a `.spatiapp` dropped into the room),
//! read again each time the launcher opens.

use std::path::{Path, PathBuf};

use spatiand_shell::AppEntry;

struct Own {
    name: &'static str,
    /// The program's file name. On Android it is carried as `lib<program>.so`, which is the
    /// only name under which an APK's native directory will hold something to run.
    program: &'static str,
    icon: &'static str,
    /// What it is filed under for sound: a film's width is not a terminal's.
    categories: &'static [&'static str],
}

/// In the order the launcher shows them, which is not by name.
const OWN: &[Own] = &[
    Own {
        name: "SpatiShelf",
        program: "spatishelf",
        icon: include_str!("../../../assets/apps/spatishelf.svg"),
        categories: &["Utility"],
    },
    Own {
        name: "SpatiReel",
        program: "spatireel",
        icon: include_str!("../../../assets/apps/spatireel.svg"),
        categories: &["AudioVideo", "Video"],
    },
    Own {
        name: "SpatiLoupe",
        program: "spatiloupe",
        icon: include_str!("../../../assets/apps/spatiloupe.svg"),
        categories: &["Graphics", "Viewer"],
    },
    Own {
        name: "SpatiQuill",
        program: "spatiquill",
        icon: include_str!("../../../assets/apps/spatiquill.svg"),
        categories: &["System", "TerminalEmulator"],
    },
    Own {
        name: "SpatiMesh",
        program: "spatimesh",
        icon: include_str!("../../../assets/apps/spatimesh.svg"),
        categories: &["Network", "WebBrowser"],
    },
    Own {
        name: "SpatiPal",
        program: "spatipal",
        icon: include_str!("../../../assets/apps/spatipal.svg"),
        categories: &["Utility"],
    },
    Own {
        name: "SpatiKey",
        program: "spatikey",
        icon: include_str!("../../../assets/apps/spatikey.svg"),
        categories: &["Utility", "Security"],
    },
];

const GROUP_ICON: &str = include_str!("../../../assets/icons/spatiand.svg");

/// Where the programs are: beside this one, unless `SPATIAND_APPS_DIR` says otherwise -- which
/// it does on Android, where "beside this one" is the APK's native library directory and this
/// process is not a program in it.
fn directories() -> Vec<PathBuf> {
    let mut found = Vec::new();
    if let Some(named) = std::env::var_os("SPATIAND_APPS_DIR") {
        found.push(PathBuf::from(named));
    }
    if let Some(native) = native_library_dir() {
        found.push(native);
    }
    if let Some(beside) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(PathBuf::from)) {
        found.push(beside);
    }
    found
}

/// The folder the room's own programs are in -- the one with its chooser, of those
/// [`directories`] names -- which every program it starts is told as `SPATIAND_APPS_DIR`.
fn apps_dir() -> Option<PathBuf> {
    let found = directories();
    found
        .iter()
        .find(|dir| dir.join("spatiand-choose").exists() || dir.join("libspatiand-choose.so").exists())
        .cloned()
        .or_else(|| found.into_iter().next())
}

/// On Android, the APK's native library folder: where `libspatiand.so` -- this code -- was
/// loaded from, read off the process's own map of what it has loaded.
fn native_library_dir() -> Option<PathBuf> {
    if !cfg!(target_os = "android") {
        return None;
    }
    let maps = std::fs::read_to_string("/proc/self/maps").ok()?;
    maps.lines()
        .filter_map(|line| line.split_whitespace().last())
        .find(|path| path.ends_with("/libspatiand.so"))
        .and_then(|path| std::path::Path::new(path).parent().map(PathBuf::from))
}

/// SpatiMesh on Linux is Chromium (`third_party/chromium`): where `SPATIAND_CHROMIUM` says; in an
/// installed release, in `lib/spatimesh` beside the `bin` this program is in (tools/make-release.sh),
/// as the Mac's is in the bundle beside this program; else unpacked beside Spatiand's tree at
/// `~/spatiand-chromium`, for development. On the Beam Pro it is the same
/// browser built for Android's libc, carried in the APK as `libspatimesh_chromium.so`, its
/// resources and launcher unpacked by the app into its files (android/build.sh) and run through
/// sh, as nothing there may be run itself. On the Mac it is the same browser's Linux UI built for
/// macOS (docs/spatimesh-mac-port.md), carried in Spatiand.app's Contents/Helpers by make-app.sh,
/// started with the Deck's switches (third_party/chromium/run.sh). What starts it, its switches to
/// follow. (`None` is a device with no SpatiMesh, which tells its hosts it opens no links: see
/// `remote::session`.)
pub(crate) fn chromium_spatimesh() -> Option<String> {
    if cfg!(target_os = "macos") {
        // Contents/MacOS/<this program> -> Contents/Helpers/SpatiMesh.app
        let exe = std::env::current_exe().ok()?;
        let program = exe.parent()?.parent()?.join("Helpers/SpatiMesh.app/Contents/MacOS/SpatiMesh");
        if !program.is_file() {
            return None;
        }
        let data = PathBuf::from(std::env::var_os("HOME")?).join(".config/spatiand-chromium");
        // Drawn by the GPU: each frame an IOSurface, handed to the room as Spatiand's own
        // applications hand theirs (Chromium's ui/ozone/.../spatiand_iosurface_handover.cc).
        // **Back and forward by a sideways swipe of two fingers, here**: a Mac has a trackpad,
        // where that is what the swipe means in every browser. The Deck's switches turn it off
        // (run.sh: on its pads a sideways swipe is a thumb's drift). The feature is Chromium's
        // own and on by default only where it is built as Linux, so it is named.
        // OverlayScrollbar:mode/overlay, as in run.sh and run-android.sh: a page's scrollbars take
        // no room in the page on every system. Built as macOS the feature is on already, but in
        // the mode that asks macOS, which answers always-shown bars while a mouse is plugged in.
        // --enable-smooth-scrolling: a wheel step glides as on the Deck and the phone. Built as
        // macOS the scroll animator asks macOS's NSScrollAnimationEnabled, unset by default, and
        // the page jumps (docs/spatimesh-platform-differences.md, item 2).
        // TabHoverCardImages: a tab's hover card shows the page's picture, as on the others; built
        // as macOS it is off by default (chrome/browser/ui/ui_features.cc; item 11).
        // PdfInfoBar off: the bar on a PDF offering to make the browser macOS's default PDF viewer;
        // on by default only where built as Windows or macOS (ui_features.cc; item 16).
        return Some(format!(
            "\"{}\" --user-data-dir=\"{}\" --class=spatimesh-chromium --no-first-run --no-default-browser-check \
             --enable-wayland-ime --wayland-text-input-version=3 --enable-smooth-scrolling \
             --enable-features=EnableExtensionAutoupdate,OverlayScrollbar:mode/overlay,ProfilesReordering,TabHoverCardImages,TouchpadOverscrollHistoryNavigation,WaylandWindowDecorations \
             --disable-features=PdfInfoBar,SigninPromoOnAvatarPill",
            program.display(),
            data.display()
        ));
    }
    if cfg!(target_os = "android") {
        let program = native_library_dir()?.join("libspatimesh_chromium.so");
        // Its resources there whole: the app writes their stamp last.
        let root = PathBuf::from(std::env::var_os("HOME")?).join("spatimesh-chromium");
        return (program.is_file() && root.join(".version").is_file())
            .then(|| format!("/system/bin/sh \"{}\"", root.join("run.sh").display()));
    }
    if !cfg!(target_os = "linux") {
        return None;
    }
    let released = || {
        // <release>/bin/<this program> -> <release>/lib/spatimesh
        let exe = std::env::current_exe().ok()?;
        Some(exe.parent()?.parent()?.join("lib/spatimesh")).filter(|dir| dir.join("run.sh").is_file())
    };
    let dir = std::env::var_os("SPATIAND_CHROMIUM")
        .map(PathBuf::from)
        .or_else(released)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join("spatiand-chromium")))?;
    Some(dir.join("run.sh")).filter(|run| run.is_file()).map(|run| format!("\"{}\"", run.display()))
}

fn program(own: &Own) -> Option<PathBuf> {
    let name = if cfg!(target_os = "android") { format!("lib{}.so", own.program) } else { own.program.to_string() };
    directories().into_iter().map(|dir| dir.join(&name)).find(|path| path.is_file())
}

/// An icon as a file, which is how the launcher's icons are all loaded. Written where the
/// session keeps its sockets, once, and written again by the next session.
fn icon_file(name: &str, svg: &str) -> Option<String> {
    let runtime = match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => private_dir(&std::env::temp_dir())?,
    };
    let dir = runtime.join("spatiand-own-icons");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(format!("{name}.svg"));
    if std::fs::read_to_string(&path).ok().as_deref() != Some(svg) {
        std::fs::write(&path, svg).ok()?;
    }
    Some(path.to_string_lossy().into_owned())
}

/// **A folder of this user's alone in `base`** (the system's temporary folder, shared by every
/// user), for a session with no runtime folder of its own: made if it is not there, and taken
/// only if it is a folder (not a link to one), this user's, and closed to everyone else. Straight
/// in /tmp under a name anyone can guess, another user could have made the icons' folder first,
/// with links in it where the icons are written, and had the room write over files of the
/// buddy's. (The same as `spatiand_app::instance::private_dir`, which the room does not link.)
fn private_dir(base: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    let uid = unsafe { libc::getuid() };
    let dir = base.join(format!("spatiand-{uid}"));
    let _ = std::fs::DirBuilder::new().mode(0o700).create(&dir);
    let meta = std::fs::symlink_metadata(&dir).ok()?;
    let own = meta.file_type().is_dir() && meta.uid() == uid && meta.mode() & 0o077 == 0;
    if !own {
        log::warn!("{} is not a folder of this user's alone: nothing is written there", dir.display());
    }
    own.then_some(dir)
}

/// The applications that are here to run, in the launcher's order: Spatiand's own, then the
/// installed ones by name.
pub fn list() -> Vec<AppEntry> {
    let mut apps = carried();
    apps.extend(spatiand_platform::installed::list().iter().map(installed_entry));
    apps
}

fn installed_entry(app: &spatiand_platform::installed::Installed) -> AppEntry {
    let mut categories = app.manifest.categories.clone();
    if app.manifest.kind == spatiand_platform::installed::Kind::Vr && !categories.iter().any(|c| c == "Game") {
        categories.push("Game".into());
    }
    AppEntry {
        name: app.manifest.name.clone(),
        exec: app.command(),
        icon: app.icon().map(|p| p.to_string_lossy().into_owned()),
        categories,
    }
}

/// Whether an entry is an installed application rather than one Spatiand carries: such a one is
/// started as any other program is (the X server named, the virtual pad the only controller).
pub fn is_installed(app: &AppEntry) -> bool {
    spatiand_platform::installed::apps_dir()
        .is_some_and(|dir| spatiand_platform::split_command(&app.exec).first().is_some_and(|p| std::path::Path::new(p).starts_with(&dir)))
}

/// The programs Spatiand carries.
fn carried() -> Vec<AppEntry> {
    OWN.iter()
        .filter_map(|own| {
            // Its own switches named, so the launcher adds no Chromium switches after them
            // (`spatiand_platform::wayland_arguments`): Chromium heeds only the last of each.
            let chromium = (own.program == "spatimesh").then(chromium_spatimesh).flatten();
            let exec = match (&chromium, program(own)) {
                (Some(start), _) => format!("{start} --ozone-platform=wayland"),
                // Quoted: a Mac's home folder may have a space in its name, and so then does
                // the bundle the program is in.
                (None, Some(program)) => format!("\"{}\"", program.display()),
                (None, None) => return None,
            };
            Some(AppEntry {
                name: own.name.to_string(),
                exec,
                icon: icon_file(own.program, own.icon),
                categories: own.categories.iter().map(|c| c.to_string()).collect(),
            })
        })
        .collect()
}

/// The picture for the bubble they are all behind.
pub fn group_icon() -> Option<String> {
    icon_file("spatiand", GROUP_ICON)
}

/// Tell the shell what there is. Nothing, where nothing is installed: the launcher is then
/// exactly what it was before these existed. Called again whenever the launcher opens, so an
/// application installed or removed meanwhile is there (the shell keeps its place when nothing
/// changed).
pub fn adopt(shell: &mut spatiand_shell::Shell) {
    let own = list();
    if own.is_empty() {
        shell.set_own_apps(Vec::new(), None);
        return;
    }
    let names = own.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ");
    if shell.own_apps() != own.as_slice() {
        log::info!("Spatiand's applications: {names}");
    }
    shell.set_own_apps(own, group_icon());
}

/// Spatiand's applications that another of them may ask the room to start with what it opens
/// (`ask_system`'s `open_own`): SpatiShelf's films, pictures and folders.
const STARTED_FOR_OTHERS: &[&str] = &["spatireel", "spatiloupe", "spatiquill"];

/// The command line of one of Spatiand's applications, `exec`, with `args` after it: each quoted,
/// as [`spatiand_platform::split_command`] reads it back -- every argument as it was, spaces,
/// quotes and backslashes and all. Nothing in it a program could take for a switch of its own
/// (`--tab`) or that is not text.
fn with_arguments(exec: &str, args: &[String]) -> Result<String, String> {
    if args.len() > 64 || args.iter().any(|a| a.is_empty() || a.starts_with('-') || a.len() > 8192 || a.chars().any(char::is_control)) {
        return Err("That is not something Spatiand's applications open.".into());
    }
    let mut line = exec.to_string();
    for arg in args {
        line.push_str(" \"");
        for c in arg.chars() {
            if c == '"' || c == '\\' {
                line.push('\\');
            }
            line.push(c);
        }
        line.push('"');
    }
    Ok(line)
}

/// One of Spatiand's own applications, started by the room for another that asked
/// (`spatiand_xr_v1.ask_system`, `open_own`), with what it is to open: as the launcher starts it,
/// so that it is the room's -- on the Deck with a sound of its own, placed at its own windows.
/// Started by the one that asked, it had that one's: a film opened from SpatiShelf played into
/// SpatiShelf's sink (the environment that names it is inherited), and ended with SpatiShelf.
pub fn own_entry(program: &str, args: &[String]) -> Result<AppEntry, String> {
    if !STARTED_FOR_OTHERS.contains(&program) {
        return Err("That is not one of Spatiand's applications that open things.".into());
    }
    let own = OWN.iter().find(|own| own.program == program).ok_or("That is not one of Spatiand's applications.")?;
    let entry = carried().into_iter().find(|entry| entry.name == own.name).ok_or_else(|| format!("{} is not installed here.", own.name))?;
    let exec = with_arguments(&entry.exec, args)?;
    Ok(AppEntry { exec, ..entry })
}

/// Start one of Spatiand's own applications for a client that asked. What to answer it. Asked by
/// the room's assistant (`by_assistant`), it shows something by itself -- a picture it made, a file
/// -- and its window does not take the keyboard from a window the buddy is typing in
/// (`Spatiand::new_toplevel`); what the buddy asks the assistant to open comes another way
/// (`open_app`), and takes it.
pub fn open_own(state: &mut crate::state::Spatiand, program: &str, args: &[String], by_assistant: bool) -> String {
    match own_entry(program, args) {
        Ok(app) => {
            log::info!("a client asked for {} to be started, with what it is to open", app.name);
            if by_assistant {
                state.shown_by_the_assistant(program);
            }
            match &mut state.own_launches {
                Some(waiting) => waiting.push(app),
                None => launch(&app, &state.socket_name.clone(), &[]),
            }
            r#"{"ok":true}"#.to_string()
        }
        Err(why) => serde_json::json!({ "error": why }).to_string(),
    }
}

/// A link for SpatiMesh, as a client asks for one to be opened (`spatiand_xr_v1.ask_system`,
/// `open_link`): SpatiMesh's own start with the address after it, and the profile named where
/// one is. A SpatiMesh that is running takes the address from the one started and opens it;
/// one that is not, starts. An address of the web, or `file:` for a file of the buddy's -- a
/// page kept as a file, which a file manager opens this way (as `open_embedded` takes one for a
/// viewer) -- and nothing in it or in the profile's name that could be read as anything else on
/// a command line.
///
/// A profile is named as its folder in the shared data is (`apps/spatimesh/profiles/<id>`):
/// `default` is Chromium's `Default`, any other its `Spatiand-<id>` (patch 0009). **A locked
/// profile asks for its lock**: the profile was chosen by the buddy, which the start says
/// (`--ask-profile-lock`, patch 0033), so SpatiMesh opens it behind its PIN window as it does
/// a new window of it from its profile menu; a link is never a way round a lock. (A start
/// that only names a locked profile, without that, opens the unlocked one used last: patch
/// 0012.)
pub fn link_entry(url: &str, profile: Option<&str>) -> Result<AppEntry, String> {
    if !link_address(url) {
        return Err("That is not an address SpatiMesh can be given.".into());
    }
    let start = chromium_spatimesh().ok_or("SpatiMesh is not installed here.")?;
    let profile = profile_switches(profile)?;
    Ok(AppEntry {
        name: "SpatiMesh".into(),
        exec: format!("{start} --ozone-platform=wayland{profile} \"{url}\""),
        icon: None,
        categories: Vec::new(),
    })
}

/// Whether SpatiMesh is given this address ([`link_entry`]): one of the web of at most 2048
/// bytes, or `file:` for a file of the buddy's of at most 8192, and [`plain`]. What of it is the
/// web is the rule a host's link is held to as well (`spatiand_stream::control::link_may_cross`),
/// which a test below keeps the same.
fn link_address(url: &str) -> bool {
    let web = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")).is_some_and(|rest| !rest.is_empty());
    let file = url.strip_prefix("file:///").is_some_and(|rest| !rest.is_empty());
    (web && url.len() <= 2048 || file && url.len() <= 8192) && plain(url)
}

/// Nothing in it that a command line could read as anything but one argument.
fn plain(text: &str) -> bool {
    !text.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '"' | '\\' | '\'' | '`'))
}

/// SpatiMesh's switches for a profile named as its folder in the shared data is: see
/// [`link_entry`].
fn profile_switches(profile: Option<&str>) -> Result<String, String> {
    let folder = match profile {
        None => None,
        Some("default") => Some("Default".to_string()),
        Some(id) if !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric()) => Some(format!("Spatiand-{id}")),
        Some(_) => return Err("That is not one of SpatiMesh's profiles.".into()),
    };
    Ok(folder.map(|f| format!(" --profile-directory={f} --ask-profile-lock")).unwrap_or_default())
}

/// A page for SpatiMesh to show inside a place in a client's window (`ask_system`'s
/// `open_embedded`; `crate::embed`): SpatiMesh's own start, as an application's window -- no tabs,
/// no address bar -- that says the place's token as it opens (`--spatiand-embed`, SpatiMesh's
/// own patch). An address of the web, or `file:` for a file of the buddy's, which is what a viewer
/// shows this way; written as an address is, with nothing a command line could split.
pub fn embedded_entry(token: &str, url: &str, profile: Option<&str>) -> Result<AppEntry, String> {
    if token.len() != 32 || !token.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("That is not a place's token.".into());
    }
    let web = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")).is_some_and(|rest| !rest.is_empty());
    let file = url.strip_prefix("file:///").is_some_and(|rest| !rest.is_empty());
    if !(web || file) || url.len() > 8192 || !plain(url) {
        return Err("That is not an address SpatiMesh can show.".into());
    }
    let start = chromium_spatimesh().ok_or("SpatiMesh is not installed here.")?;
    let profile = profile_switches(profile)?;
    Ok(AppEntry {
        name: "SpatiMesh".into(),
        exec: format!("{start} --ozone-platform=wayland{profile} --spatiand-embed={token} \"--app={url}\""),
        icon: None,
        categories: Vec::new(),
    })
}

/// Show a page inside a place in a client's window, for that client. What to answer it. The
/// place must be one of the asker's own: a token is not a way into another's window.
pub fn open_embedded(state: &mut crate::state::Spatiand, asker: &smithay::reexports::wayland_server::Client, token: &str, url: &str, profile: Option<&str>) -> String {
    use smithay::reexports::wayland_server::Resource;
    let ours = state.embeds.slots.iter().any(|s| s.token == token && s.host.client().is_some_and(|c| c.id() == asker.id()));
    if !ours {
        return serde_json::json!({ "error": "That place is not in one of your windows." }).to_string();
    }
    match embedded_entry(token, url, profile) {
        Ok(app) => {
            log::info!("a client asked for a page of SpatiMesh's inside a place in its window");
            crate::embed::awaiting(state, token);
            match &mut state.own_launches {
                Some(waiting) => waiting.push(app),
                None => launch(&app, &state.socket_name.clone(), &[]),
            }
            r#"{"ok":true}"#.to_string()
        }
        Err(why) => serde_json::json!({ "error": why }).to_string(),
    }
}

/// Open a link in SpatiMesh for a client that asked. What to answer it.
pub fn open_link(state: &mut crate::state::Spatiand, url: &str, profile: Option<&str>) -> String {
    match link_entry(url, profile) {
        Ok(app) => {
            log::info!("a client asked for a link to be opened in SpatiMesh{}", if profile.is_some() { ", in a profile it named" } else { "" });
            match &mut state.own_launches {
                Some(waiting) => waiting.push(app),
                None => launch(&app, &state.socket_name.clone(), &[]),
            }
            r#"{"ok":true}"#.to_string()
        }
        Err(why) => serde_json::json!({ "error": why }).to_string(),
    }
}

/// A link for SpatiMesh as the room's assistant asks for one (`spatiand_assist_v1`, `open_link`):
/// an address of the web only -- a file of the buddy's is theirs to open, never a page's words'
/// through the assistant -- in a new tab of the window SpatiMesh used last, or, `new_window`, in
/// a window of its own (Chromium's own `--new-window`). What to answer it.
pub fn open_link_for_assistant(state: &mut crate::state::Spatiand, url: &str, new_window: bool) -> String {
    match assistant_link_entry(url, new_window) {
        Ok(app) => {
            log::info!("the assistant asked for a link to be opened in SpatiMesh{}", if new_window { ", in a new window" } else { "" });
            match &mut state.own_launches {
                Some(waiting) => waiting.push(app),
                None => launch(&app, &state.socket_name.clone(), &[]),
            }
            r#"{"ok":true}"#.to_string()
        }
        Err(why) => serde_json::json!({ "error": why }).to_string(),
    }
}

/// See [`open_link_for_assistant`].
fn assistant_link_entry(url: &str, new_window: bool) -> Result<AppEntry, String> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("Only an address of the web (http or https) is opened for the assistant.".into());
    }
    let mut app = link_entry(url, None)?;
    if new_window {
        let address = format!(" \"{url}\"");
        let start = app.exec.strip_suffix(&address).ok_or("That is not an address SpatiMesh can be given.")?;
        app.exec = format!("{start} --new-window{address}");
    }
    Ok(app)
}

/// Start one, as a client of this compositor.
pub fn launch(app: &AppEntry, wayland_display: &str, extra: &[(String, String)]) {
    let mut extra = extra.to_vec();
    extra.extend(xr_runtime_environment());
    // On Android the programs and the libraries they need (FFmpeg's) are all in the APK's
    // library folder, and nothing tells the dynamic linker so but this.
    if let Some(native) = native_library_dir() {
        let dir = native.to_string_lossy().into_owned();
        extra.push(("SPATIAND_APPS_DIR".into(), dir.clone()));
        extra.push(("LD_LIBRARY_PATH".into(), dir));
    } else if let Some(dir) = apps_dir() {
        // Elsewhere too, where the room's own programs are: SpatiMesh asks the room's chooser
        // there, on every system alike (its patch "files chosen in Spatiand's chooser").
        extra.push(("SPATIAND_APPS_DIR".into(), dir.to_string_lossy().into_owned()));
    }
    // The assistant's key into the room (`crate::assist`): to the assistant alone, and not to
    // any other program, whose children -- a terminal's shells -- would inherit it.
    if is_assistant(app) {
        extra.push(("SPATIAND_ASSIST_KEY".into(), crate::assist::key().to_string()));
    }
    if let Err(e) = spatiand_platform::launch_named(Some(&app.name), &app.exec, wayland_display, &extra) {
        log::warn!("could not start {}: {e}", app.name);
    }
}

/// Whether an entry is Spatiand's assistant, by the program it runs.
pub fn is_assistant(app: &AppEntry) -> bool {
    // The program, quoted or not: an own application's is quoted (see `carried`).
    let exec = app.exec.trim_start();
    let program = match exec.strip_prefix('"') {
        Some(rest) => rest.split('"').next().unwrap_or_default(),
        None => exec.split_whitespace().next().unwrap_or_default(),
    };
    let file = std::path::Path::new(program).file_name().and_then(|f| f.to_str()).unwrap_or_default();
    file == "spatipal" || file == "libspatipal.so"
}

/// Where Spatiand's OpenXR runtime is, for an application that takes the view, when the session
/// has not said already (`tools/install-openxr.sh` puts it in the session's environment, and
/// this is the same file).
pub fn xr_runtime_environment() -> Vec<(String, String)> {
    if std::env::var_os("XR_RUNTIME_JSON").is_some() {
        return Vec::new();
    }
    let Some(home) = std::env::var_os("HOME") else {
        return Vec::new();
    };
    let manifest = std::path::Path::new(&home).join(".local/share/spatiand-openxr/spatiand_openxr.json");
    if manifest.is_file() {
        vec![("XR_RUNTIME_JSON".into(), manifest.to_string_lossy().into_owned())]
    } else {
        Vec::new()
    }
}

/// Sound from Spatiand's own applications, placed where their windows are.
///
/// On the Mac and the Beam Pro there is no PipeWire to play into a window's sink, so an
/// application of Spatiand's own hands its sound to the session instead: it connects to
/// `$XDG_RUNTIME_DIR/spatiand-sound`, says `SPSN`, its channel count (u16), rate (u32, 48000)
/// and application id (u16 length, then the bytes), and then writes interleaved little-endian
/// 16-bit samples as they are to be heard. The session gives the windows of that application
/// id a slot (by id and not by process: a Mac's Wayland clients have no process number the
/// compositor can read) of the spatial audio engine -- the same as a Mac
/// application's, with the same mute and volume on its bar -- and every channel of a film,
/// 5.1 or 7.1, is placed in the room through the HRTF.
///
/// A feed may come under a name of its own -- a browser tab's, `<app id>/page<n>` -- which the
/// application then routes to one of its windows' names: `SPRT`, the feed's name (u16 length,
/// bytes), the window's (the same; empty to drop the route), on a connection of its own. A
/// feed follows its route as it changes, so a tab's sound moves with the tab.
///
/// Not on the Deck, where an application plays into its window's PipeWire sink.
#[cfg(any(target_os = "macos", target_os = "android"))]
pub mod sound {
    use std::collections::{HashMap, VecDeque};
    use std::io::Read;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Mutex, OnceLock};

    use spatiand_audio::server::Slot;

    /// Each name sound comes with (an application's instance, or a window of it: see
    /// `set_sound_key`), what is waiting from each connection under it, and the slot of its
    /// window once that is known.
    ///
    /// More than one connection may hand sound over under one name -- a browser's own player and
    /// its engine's -- and a window has one place in the room: what they send is added together
    /// here, a hundredth of a second at a time, before it is placed, so that the HRTF hears one
    /// sound of one layout and not two taking turns.
    #[derive(Default)]
    struct Named {
        feeds: HashMap<u64, Feed>,
        slot: Option<Slot>,
    }

    struct Feed {
        channels: usize,
        waiting: VecDeque<i16>,
        /// When it last sent: one that has not for a while is not waited for.
        heard: std::time::Instant,
    }

    fn senders() -> &'static Mutex<HashMap<String, Named>> {
        static SENDERS: OnceLock<Mutex<HashMap<String, Named>>> = OnceLock::new();
        SENDERS.get_or_init(Default::default)
    }

    /// Feeds' own names, to the window names they are heard under.
    fn routes() -> &'static Mutex<HashMap<String, String>> {
        static ROUTES: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
        ROUTES.get_or_init(Default::default)
    }

    fn routed(name: &str) -> String {
        routes().lock().unwrap().get(name).cloned().unwrap_or_else(|| name.to_string())
    }

    /// How long a feed that has stopped sending is still waited for before the others go on.
    const STILL_SOUNDING: std::time::Duration = std::time::Duration::from_millis(60);

    /// Each channel count the room places, by its channels' names, in order.
    fn names(channels: usize) -> &'static [&'static str] {
        match channels {
            1 => &["MONO"],
            2 => &["FL", "FR"],
            6 => &["FL", "FR", "FC", "LFE", "RL", "RR"],
            8 => &["FL", "FR", "FC", "LFE", "RL", "RR", "SL", "SR"],
            10 => &["FL", "FR", "FC", "LFE", "RL", "RR", "TFL", "TFR", "TRL", "TRR"],
            _ => &["FL", "FR", "FC", "LFE", "RL", "RR", "SL", "SR", "TFL", "TFR", "TRL", "TRR"],
        }
    }

    /// The fewest channels that hold every feed's.
    fn covering(counts: impl Iterator<Item = usize>) -> usize {
        let counts: Vec<usize> = counts.collect();
        let holds = |layout: usize, feed: usize| {
            let have = names(layout);
            names(feed).iter().all(|n| have.contains(n) || (*n == "MONO" && have.contains(&"FL")))
        };
        [1, 2, 6, 8, 10, 12].into_iter().find(|&layout| counts.iter().all(|&c| holds(layout, c))).unwrap_or(12)
    }

    /// A hundredth of a second of every feed under a name, added together: its samples and
    /// channel count; `None` until there is that much to give. With more than one feed, it is
    /// given once every feed still sounding has its hundredth -- two players at once are each
    /// heard whole, not one in pieces -- while one that has stopped sending (an engine's tap
    /// with nothing playing, a paused page) holds nothing up; one that falls a tenth of a second
    /// behind the others is not waited for either.
    fn mixed(named: &mut Named, frames: usize) -> Option<(Vec<i16>, usize)> {
        if named.feeds.len() > 1 {
            let full = |f: &Feed| f.waiting.len() >= frames * f.channels;
            let anyone = named.feeds.values().any(full);
            let far_ahead = named.feeds.values().any(|f| f.waiting.len() >= 8 * frames * f.channels);
            let waited_for = named.feeds.values().all(|f| full(f) || f.heard.elapsed() > STILL_SOUNDING);
            if !anyone || !(waited_for || far_ahead) {
                return None;
            }
        }
        if named.feeds.len() == 1 {
            let feed = named.feeds.values_mut().next()?;
            let n = frames * feed.channels;
            if feed.waiting.len() < n {
                return None;
            }
            return Some((feed.waiting.drain(..n).collect(), feed.channels));
        }
        let channels = covering(named.feeds.values().map(|f| f.channels));
        let to_names = names(channels);
        let mut out = vec![0f32; frames * channels];
        for feed in named.feeds.values_mut() {
            let own = feed.channels;
            let n = (frames * own).min(feed.waiting.len() / own * own);
            let taken: Vec<i16> = feed.waiting.drain(..n).collect();
            let to: Vec<Vec<(usize, f32)>> = names(own)
                .iter()
                .map(|n| match to_names.iter().position(|m| m == n) {
                    Some(i) => vec![(i, 1.0)],
                    None if *n == "MONO" && channels >= 2 => vec![(0, std::f32::consts::FRAC_1_SQRT_2), (1, std::f32::consts::FRAC_1_SQRT_2)],
                    None => Vec::new(),
                })
                .collect();
            for (f, frame) in taken.chunks_exact(own).enumerate() {
                for (c, v) in frame.iter().enumerate() {
                    for &(i, gain) in &to[c] {
                        out[f * channels + i] += *v as f32 * gain;
                    }
                }
            }
        }
        Some((out.into_iter().map(|v| v.clamp(-32768.0, 32767.0) as i16).collect(), channels))
    }

    pub fn socket_path() -> Option<std::path::PathBuf> {
        std::env::var_os("XDG_RUNTIME_DIR").map(|d| std::path::PathBuf::from(d).join("spatiand-sound"))
    }

    fn serve(mut stream: UnixStream) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let mut head = [0u8; 12];
        // A sink seeing whether the session is there says nothing and goes.
        if stream.read_exact(&mut head).is_err() {
            return;
        }
        if &head[..4] == b"SPRT" {
            // A route: the rest of the head is the start of the feed's name.
            let feed_len = u16::from_le_bytes([head[4], head[5]]) as usize;
            let mut rest = vec![0u8; feed_len.min(512)];
            rest[..6.min(feed_len)].copy_from_slice(&head[6..6 + 6.min(feed_len)]);
            if feed_len > 6 && stream.read_exact(&mut rest[6..]).is_err() {
                return;
            }
            let mut len = [0u8; 2];
            if stream.read_exact(&mut len).is_err() {
                return;
            }
            let mut to = vec![0u8; (u16::from_le_bytes(len) as usize).min(512)];
            if stream.read_exact(&mut to).is_err() {
                return;
            }
            let (feed, to) = (String::from_utf8_lossy(&rest).into_owned(), String::from_utf8_lossy(&to).into_owned());
            log::info!("sound from {feed} is heard at {}", if to.is_empty() { "its own name" } else { &to });
            let mut routes = routes().lock().unwrap();
            if to.is_empty() {
                routes.remove(&feed);
            } else {
                routes.insert(feed, to);
            }
            return;
        }
        if &head[..4] != b"SPSN" {
            return;
        }
        let channels = u16::from_le_bytes([head[4], head[5]]).max(1) as usize;
        let length = u16::from_le_bytes([head[10], head[11]]) as usize;
        let mut id = vec![0u8; length.min(256)];
        if stream.read_exact(&mut id).is_err() {
            return;
        }
        let own = String::from_utf8_lossy(&id).into_owned();
        let me = NEXT.fetch_add(1, Ordering::Relaxed);
        // Heard under its route, if it has one, and followed as that changes.
        let mut app = routed(&own);
        log::info!("sound from {own}: {channels} channels, heard as {app}");
        senders().lock().unwrap().entry(app.clone()).or_default().feeds.insert(me, Feed { channels, waiting: VecDeque::new(), heard: std::time::Instant::now() });
        // A hundredth of a second at a time, as it comes.
        const FRAMES: usize = 480;
        let mut bytes = vec![0u8; FRAMES * channels * 2];
        // SPATIAND_DEBUG_OWN_SOUND: how loud it is, once a second, for a test to read.
        let debug = std::env::var_os("SPATIAND_DEBUG_OWN_SOUND").is_some();
        let (mut peak, mut blocks) = (0i32, 0u32);
        let ended = loop {
            if let Err(e) = stream.read_exact(&mut bytes) {
                break e;
            }
            let pcm: Vec<i16> = bytes.chunks_exact(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]])).collect();
            if debug {
                peak = peak.max(pcm.iter().map(|s| (*s as i32).abs()).max().unwrap_or(0));
                blocks += 1;
                if blocks == 100 {
                    log::info!("sound from {app}: peak {peak} in the last second");
                    (peak, blocks) = (0, 0);
                }
            }
            // Queued under the name, and as much handed over as there is to give.
            let out = {
                let now = routed(&own);
                let mut all = senders().lock().unwrap();
                if now != app {
                    // The tab moved to another window: so does its sound.
                    let moved = all.get_mut(&app).and_then(|named| named.feeds.remove(&me));
                    if all.get(&app).is_some_and(|named| named.feeds.is_empty()) {
                        all.remove(&app);
                    }
                    let feed = moved.unwrap_or(Feed { channels, waiting: VecDeque::new(), heard: std::time::Instant::now() });
                    all.entry(now.clone()).or_default().feeds.insert(me, feed);
                    log::info!("sound from {own} is now heard as {now}");
                    app = now;
                }
                let Some(named) = all.get_mut(&app) else { continue };
                if let Some(feed) = named.feeds.get_mut(&me) {
                    feed.heard = std::time::Instant::now();
                    feed.waiting.extend(pcm.iter().copied());
                    // Never more than a tenth of a second behind: a feed that runs ahead of
                    // the one setting the pace loses its oldest.
                    let most = FRAMES * 10 * feed.channels;
                    if feed.waiting.len() > most {
                        let extra = feed.waiting.len() - most;
                        feed.waiting.drain(..extra);
                    }
                }
                let mut out = Vec::new();
                while let Some((pcm, ch)) = mixed(named, FRAMES) {
                    out.push((pcm, ch, named.slot));
                }
                out
            };
            for (pcm, ch, slot) in out {
                spatiand_audio::server::feed_local(slot, &pcm, ch);
            }
        };
        {
            let mut all = senders().lock().unwrap();
            if let Some(named) = all.get_mut(&app) {
                named.feeds.remove(&me);
                if named.feeds.is_empty() {
                    all.remove(&app);
                }
            }
        }
        log::info!("sound from {own} has ended ({ended})");
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn feed(channels: usize, samples: usize, value: i16) -> Feed {
            Feed { channels, waiting: std::iter::repeat_n(value, samples * channels).collect(), heard: std::time::Instant::now() }
        }

        #[test]
        fn one_feed_that_sends_nothing_holds_nothing_up() {
            let mut named = Named::default();
            let mut quiet = feed(2, 0, 0);
            quiet.heard -= STILL_SOUNDING * 2;
            named.feeds.insert(1, quiet);
            named.feeds.insert(2, feed(2, 480, 1000));
            let (pcm, channels) = mixed(&mut named, 480).expect("the sounding one sets the pace");
            assert_eq!((pcm.len(), channels), (960, 2));
            assert!(pcm.iter().all(|s| *s == 1000));
        }

        #[test]
        fn two_sounding_feeds_are_each_heard_whole() {
            let mut named = Named::default();
            named.feeds.insert(1, feed(2, 480, 1000));
            named.feeds.insert(2, feed(2, 200, 100));
            assert!(mixed(&mut named, 480).is_none(), "the second, still sending, is waited for");
            named.feeds.get_mut(&2).unwrap().waiting.extend(std::iter::repeat_n(100, 280 * 2));
            let (pcm, _) = mixed(&mut named, 480).unwrap();
            assert!(pcm.iter().all(|s| *s == 1100), "both whole, added together");
        }

        #[test]
        fn mono_and_stereo_are_added_into_stereo() {
            let mut named = Named::default();
            named.feeds.insert(1, feed(1, 960, 1000));
            named.feeds.insert(2, feed(2, 960, 100));
            let (pcm, channels) = mixed(&mut named, 480).unwrap();
            assert_eq!(channels, 2);
            assert_eq!(pcm[0], 100 + (1000.0 * std::f32::consts::FRAC_1_SQRT_2) as i16);
        }
    }

    /// Start listening, once, where the session's own applications will look.
    pub fn listen() {
        static STARTED: OnceLock<()> = OnceLock::new();
        STARTED.get_or_init(|| {
            let Some(path) = socket_path() else { return };
            let _ = std::fs::remove_file(&path);
            match UnixListener::bind(&path) {
                Ok(listener) => {
                    let _ = std::thread::Builder::new().name("own-sound".into()).spawn(move || {
                        for stream in listener.incoming().flatten() {
                            let _ = std::thread::Builder::new().name("own-sound-in".into()).spawn(move || serve(stream));
                        }
                    });
                    log::info!("Spatiand's applications' sound is taken at {}", path.display());
                }
                Err(e) => log::warn!("no socket for Spatiand's applications' sound: {e}"),
            }
        });
    }

    /// The applications sounding that have no slot yet, by id.
    pub fn waiting() -> Vec<String> {
        senders().lock().unwrap().iter().filter(|(_, s)| s.slot.is_none()).map(|(a, _)| a.clone()).collect()
    }

    /// Hear sound sent under `feed` as `to`'s, or under its own name again (`None`): what an
    /// application's own `SPRT` does, done by the room for a name nothing routes -- SpatiMesh's
    /// tabs before they are routed to their windows (`spatimesh-chromium`), heard as its newest
    /// window's. Heard *as* that window's, not merely placed at its slot: its sound is then added
    /// to that window's other tabs' rather than written into the same slot beside them, where
    /// the two took turns, and it follows when that window goes.
    pub fn route(feed: &str, to: Option<&str>) {
        let mut routes = routes().lock().unwrap();
        let before = routes.get(feed).cloned();
        match to {
            Some(to) => {
                routes.insert(feed.to_string(), to.to_string());
            }
            None => {
                routes.remove(feed);
            }
        }
        if before.as_deref() != to {
            log::info!("sound from {feed} is heard at {}", to.unwrap_or("its own name"));
        }
    }

    /// Only these slots are any window's now: a name placed through any other has lost its window,
    /// and is placed afresh. Kept, a closed window's slot silenced what went on sounding under it
    /// -- a SpatiMesh tab not yet routed, after the window it had been placed at closed.
    pub fn keep_slots(live: &std::collections::HashSet<Slot>) {
        for (app, named) in senders().lock().unwrap().iter_mut() {
            if let Some(slot) = named.slot.filter(|s| !live.contains(s)) {
                log::info!("sound from {app} lost slot {slot} with its window");
                named.slot = None;
            }
        }
    }

    /// Say which slot a sounding application's windows have.
    pub fn assign(app: &str, slot: Slot) {
        if let Some(entry) = senders().lock().unwrap().get_mut(app) {
            if entry.slot.is_none() {
                log::info!("sound from {app} is placed through slot {slot}");
            }
            entry.slot = Some(slot);
        }
    }
}

/// The machine's microphone, for Spatiand's own applications that ask for it: SpatiMesh's pages
/// on the Beam Pro, which on the Deck reach the microphone through PipeWire.
///
/// A program connects to `$XDG_RUNTIME_DIR/spatiand-mic` and says `SPMC`. While anyone is
/// connected the session records the microphone -- as a voice, with the platform's echo
/// cancelling and noise suppression, as for a call -- and sends each of them 48 kHz mono
/// little-endian 16-bit samples as they come; recording stops when the last has gone. Chromium
/// asks each site first, as it does everywhere (media/audio/spatiand in its build for Android).
#[cfg(any(target_os = "macos", target_os = "android"))]
pub mod mic {
    use std::io::{Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::sync::{Mutex, OnceLock};
    use std::time::Duration;

    /// What it is sent at: what Chromium's side says its microphone is.
    pub const RATE: u32 = 48_000;

    /// The most kept for one that is not reading, in bytes: half a second.
    const MOST_WAITING: usize = RATE as usize;

    struct Listener {
        stream: UnixStream,
        /// Bytes not yet taken; the first of them is `sent % 2` into a sample.
        waiting: Vec<u8>,
        sent: usize,
    }

    #[derive(Default)]
    struct Recording {
        listeners: Vec<Listener>,
        /// What records, and the room's assistant none of it meanwhile: a page that records is
        /// another application's use of the microphone, as SpatiMesh's on the Deck is to
        /// PipeWire's watcher (`assist::MicTaken`).
        capture: Option<(crate::listen::Microphone, crate::assist::MicTaken)>,
    }

    fn recording() -> &'static Mutex<Recording> {
        static RECORDING: OnceLock<Mutex<Recording>> = OnceLock::new();
        RECORDING.get_or_init(Default::default)
    }

    pub fn socket_path() -> Option<std::path::PathBuf> {
        std::env::var_os("XDG_RUNTIME_DIR").map(|d| std::path::PathBuf::from(d).join("spatiand-mic"))
    }

    /// Start listening, once.
    pub fn listen() {
        static STARTED: OnceLock<()> = OnceLock::new();
        STARTED.get_or_init(|| {
            let Some(path) = socket_path() else { return };
            let _ = std::fs::remove_file(&path);
            let listener = match UnixListener::bind(&path) {
                Ok(listener) => listener,
                Err(e) => {
                    log::warn!("no socket for the microphone of Spatiand's applications: {e}");
                    return;
                }
            };
            let _ = std::thread::Builder::new().name("own-mic".into()).spawn(move || {
                for stream in listener.incoming().flatten() {
                    let _ = std::thread::Builder::new().name("own-mic-in".into()).spawn(move || welcome(stream));
                }
            });
            // Recording stops once nobody listens. Not from the recording's own callback, which
            // the platform's stream waits on as it closes.
            let _ = std::thread::Builder::new().name("own-mic-close".into()).spawn(|| loop {
                std::thread::sleep(Duration::from_millis(250));
                let done = {
                    let mut recording = recording().lock().unwrap();
                    if recording.listeners.is_empty() { recording.capture.take() } else { None }
                };
                if let Some(capture) = done {
                    drop(capture);
                    log::info!("the microphone is closed: nothing of Spatiand's listens");
                }
            });
            log::info!("Spatiand's applications' microphone is at {}", path.display());
        });
    }

    fn welcome(mut stream: UnixStream) {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let mut head = [0u8; 4];
        if stream.read_exact(&mut head).is_err() || &head != b"SPMC" {
            return;
        }
        if stream.set_nonblocking(true).is_err() {
            return;
        }
        let mut recording = recording().lock().unwrap();
        recording.listeners.push(Listener { stream, waiting: Vec::new(), sent: 0 });
        if recording.capture.is_none() {
            match crate::listen::Microphone::open(RATE, Box::new(hand_on)) {
                Ok(capture) => {
                    recording.capture = Some((capture, crate::assist::MicTaken::new("SpatiMesh")));
                    log::info!("the microphone is open for Spatiand's applications");
                }
                Err(e) => {
                    // Closing them says so: the page's track ends.
                    log::warn!("the microphone would not open for Spatiand's applications: {e}");
                    recording.listeners.clear();
                }
            }
        }
    }

    /// What the microphone has heard, to everyone listening: written as far as each will take,
    /// the rest kept for it, and the oldest of that let go past half a second.
    fn hand_on(samples: &[i16]) {
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut recording = recording().lock().unwrap();
        recording.listeners.retain_mut(|listener| {
            listener.waiting.extend_from_slice(&bytes);
            while !listener.waiting.is_empty() {
                match listener.stream.write(&listener.waiting) {
                    Ok(0) => return false,
                    Ok(n) => {
                        listener.waiting.drain(..n);
                        listener.sent += n;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => return false,
                }
            }
            if listener.waiting.len() > MOST_WAITING {
                // Whole samples only, after the rest of one half sent.
                let keep = listener.sent % 2;
                let extra = (listener.waiting.len() - MOST_WAITING) & !1;
                listener.waiting.drain(keep..keep + extra);
            }
            true
        });
    }
}

#[cfg(test)]
mod assistant_tests {
    use super::*;

    #[test]
    fn the_icons_folder_in_a_shared_one_is_this_user_s_alone() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("spatiand-own-private-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let dir = private_dir(&base).expect("made");
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert_eq!(private_dir(&base), None, "open to others");
        std::fs::remove_dir(&dir).unwrap();
        std::os::unix::fs::symlink(&base, &dir).unwrap();
        assert_eq!(private_dir(&base), None, "a link");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// What another application asks the room to open is each argument as it was, read back by
    /// the launch's own reading of a command line, whatever is in its name; and nothing a
    /// program would take for a switch, nor any application but those that open things.
    #[test]
    fn an_application_started_for_another_is_given_what_it_opens_as_it_was() {
        let args = ["/home/deck/Films/My \"Best\" Film\\ 3D.mkv".to_string(), "http://127.0.0.1:8/dav/a b/Füm.mkv".to_string()];
        let line = with_arguments("\"/opt/spatiand/apps dir/spatireel\"", &args).unwrap();
        assert_eq!(spatiand_platform::split_command(&line), ["/opt/spatiand/apps dir/spatireel", args[0].as_str(), args[1].as_str()]);
        for bad in ["--tab", "-x", "", "a\nb"] {
            assert!(with_arguments("spatiquill", &[bad.to_string()]).is_err(), "{bad:?}");
        }
        for not_this in ["spatipal", "spatimesh", "spatikey", "sh"] {
            assert!(own_entry(not_this, &[]).is_err(), "{not_this}");
        }
    }

    #[test]
    fn a_link_for_spatimesh_is_an_address_of_the_web_and_a_profile_is_a_folder_of_its_own() {
        // Refused before SpatiMesh is looked for, so the same wherever this is run.
        for url in ["", "https://", "file://", "file:///", "file://host/etc/passwd", "file:///a b.html", "javascript:alert(1)", "--remote-debugging-port=9222", "https://a.example/ --no-sandbox", "https://a.example/\"x", "https://a.example/\\x", "chrome://settings"] {
            assert!(link_entry(url, None).is_err(), "{url:?} is not for SpatiMesh");
        }
        for profile in ["", "../Default", "Default --no-sandbox", "a b", "aa11\""] {
            assert!(link_entry("https://a.example/", Some(profile)).is_err(), "{profile:?} is no profile");
        }
        // For the assistant, the web only; and a window of its own where asked.
        for url in ["file:///home/a/page.html", "chrome://settings", "javascript:alert(1)", "", "https://a.example/ --no-sandbox"] {
            assert!(assistant_link_entry(url, false).is_err(), "{url:?} is not opened for the assistant");
        }
        if let Ok(app) = assistant_link_entry("https://a.example/x", true) {
            assert!(app.exec.ends_with(" --new-window \"https://a.example/x\""), "{}", app.exec);
        }
        // A page kept as a file is an address too, written as one (a name's spaces as %20).
        if let Ok(app) = link_entry("file:///home/a/My%20page.html", None) {
            assert!(app.exec.ends_with(" \"file:///home/a/My%20page.html\""), "{}", app.exec);
        }
        // Where SpatiMesh is, the address is the last word, quoted, and the profile's folder named.
        if let Ok(app) = link_entry("https://a.example/pair/Ab-_9?x=1&y=2", Some("aa11")) {
            assert!(app.exec.ends_with(" --profile-directory=Spatiand-aa11 --ask-profile-lock \"https://a.example/pair/Ab-_9?x=1&y=2\""), "{}", app.exec);
        }
        if let Ok(app) = link_entry("http://a.example/", Some("default")) {
            assert!(app.exec.ends_with(" --profile-directory=Default --ask-profile-lock \"http://a.example/\""), "{}", app.exec);
        }
    }

    /// A link a host sends (`HostMessage::OpenLink`) is held to one rule at both ends, in
    /// `spatiand_stream`; this keeps that rule what SpatiMesh is given of the web from anybody --
    /// and keeps `file:`, which SpatiMesh takes from a client here, from ever crossing.
    #[test]
    fn a_link_from_a_host_is_what_spatimesh_takes_of_the_web() {
        use spatiand_stream::control::{link_may_cross, LINK_LONGEST};
        let long = |n: usize| format!("https://example.com/{}", "a".repeat(n - "https://example.com/".len()));
        let cases = [
            "https://example.com/".to_string(),
            "http://example.com".to_string(),
            "https://a.example/pair/Ab-_9?x=1&y=2#z".to_string(),
            "https://例え.テスト/パス".to_string(),
            "https://".to_string(),
            "http://".to_string(),
            "HTTP://example.com/".to_string(),
            "https://a.example/ --no-sandbox".to_string(),
            "https://a.example/\"x".to_string(),
            "https://a.example/'x".to_string(),
            "https://a.example/\\x".to_string(),
            "https://a.example/`x`".to_string(),
            "https://a.example/\u{7}".to_string(),
            "https://a.example/\u{a0}".to_string(),
            "chrome://settings".to_string(),
            "javascript:alert(1)".to_string(),
            "mailto:a@example.com".to_string(),
            "claude://sign-in?code=1".to_string(),
            String::new(),
            long(LINK_LONGEST),
            long(LINK_LONGEST + 1),
            long(2048),
            long(2049),
        ];
        for url in &cases {
            assert_eq!(link_may_cross(url), link_address(url), "{url:?}");
        }
        // A file is SpatiMesh's to open for a client here, and never a host's.
        for file in ["file:///home/a/page.html", "file:///etc/passwd"] {
            assert!(link_address(file) && !link_may_cross(file), "{file}");
        }
    }

    #[test]
    fn the_assistant_is_known_by_its_program() {
        let entry = |exec: &str| AppEntry { name: "x".into(), exec: exec.into(), icon: None, categories: Vec::new() };
        assert!(is_assistant(&entry("\"/Users/a b/Applications/Spatiand.app/Contents/MacOS/spatipal\"")));
        assert!(is_assistant(&entry("/data/app/lib/arm64/libspatipal.so --background")));
        assert!(!is_assistant(&entry("\"/Users/x/spatiquill\"")));
    }
}
