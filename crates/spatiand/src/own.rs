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
    program_in(&directories(), own.program)
}

fn program_in(directories: &[PathBuf], program: &str) -> Option<PathBuf> {
    let name = if cfg!(target_os = "android") { format!("lib{program}.so") } else { program.to_string() };
    directories.iter().map(|dir| dir.join(&name)).find(|path| path.is_file())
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
        working_dir: None,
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
                working_dir: None,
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
        working_dir: None,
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
        working_dir: None,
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

/// **One of Spatiand's own applications is asked for**, by its name: by a client (`by`), or by the
/// buddy through the assistant (None). Told to the Mac's desktop alone, where an application that
/// was put aside as the glasses went shows nothing it opens until it is asked for
/// (`crate::mac::desk::asked_for`); nothing anywhere else.
pub fn asked_for(state: &crate::state::Spatiand, name: &str, by: Option<&smithay::reexports::wayland_server::Client>) {
    #[cfg(target_os = "macos")]
    crate::mac::desk::asked_for(state, name, by);
    #[cfg(not(target_os = "macos"))]
    let _ = (state, name, by);
}

/// Open a link in SpatiMesh for a client that asked. What to answer it.
pub fn open_link(state: &mut crate::state::Spatiand, url: &str, profile: Option<&str>) -> String {
    match link_entry(url, profile) {
        Ok(app) => {
            log::info!("a client asked for a link to be opened in SpatiMesh{}", if profile.is_some() { ", in a profile it named" } else { "" });
            match &mut state.own_launches {
                Some(waiting) => waiting.push(app),
                None => launch(&app, &state.socket_name.clone(), &state.launch_token(&app)),
            }
            r#"{"ok":true}"#.to_string()
        }
        Err(why) => serde_json::json!({ "error": why }).to_string(),
    }
}

/// A link of the web opened in SpatiMesh in a window of its own, as the Mac's desktop has one opened
/// while windows of SpatiMesh's are put aside (`crate::mac::desk`). What came of it, as
/// [`open_link`] says it.
#[cfg(target_os = "macos")]
pub fn open_link_in_new_window(state: &mut crate::state::Spatiand, url: &str) -> String {
    match new_window_entry(url) {
        Ok(app) => {
            match &mut state.own_launches {
                Some(waiting) => waiting.push(app),
                None => launch(&app, &state.socket_name.clone(), &state.launch_token(&app)),
            }
            r#"{"ok":true}"#.to_string()
        }
        Err(why) => serde_json::json!({ "error": why }).to_string(),
    }
}

/// [`link_entry`], in a new window: Chromium's own `--new-window`, before the address.
fn new_window_entry(url: &str) -> Result<AppEntry, String> {
    let mut app = link_entry(url, None)?;
    let address = format!(" \"{url}\"");
    let start = app.exec.strip_suffix(&address).ok_or("That is not an address SpatiMesh can be given.")?;
    app.exec = format!("{start} --new-window{address}");
    Ok(app)
}

/// A link for SpatiMesh as the room's assistant asks for one (`spatiand_assist_v1`, `open_link`):
/// an address of the web only -- a file of the buddy's is theirs to open, never a page's words'
/// through the assistant -- in a new tab of the window SpatiMesh used last, or, `new_window`, in
/// a window of its own (Chromium's own `--new-window`). What to answer it.
pub fn open_link_for_assistant(state: &mut crate::state::Spatiand, url: &str, new_window: bool) -> String {
    match assistant_link_entry(url, new_window) {
        Ok(app) => {
            log::info!("the assistant asked for a link to be opened in SpatiMesh{}", if new_window { ", in a new window" } else { "" });
            asked_for(state, &app.name, None);
            match &mut state.own_launches {
                Some(waiting) => waiting.push(app),
                None => launch(&app, &state.socket_name.clone(), &state.launch_token(&app)),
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
    if new_window {
        new_window_entry(url)
    } else {
        link_entry(url, None)
    }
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
    if let Err(e) = spatiand_platform::launch_named_in(Some(&app.name), &app.exec, wayland_display, &extra, app.working_dir.as_deref()) {
        log::warn!("could not start {}: {e}", app.name);
    }
}

/// Whether an entry starts SpatiMesh, by how its command line begins: the launcher's own, a link
/// ([`link_entry`]), a page in a place.
pub fn is_spatimesh(app: &AppEntry) -> bool {
    chromium_spatimesh().is_some_and(|start| app.exec.starts_with(&start))
}

/// Whether an entry is Spatiand's assistant: that it starts the room's own SpatiPal, the one
/// [`program`] finds among the room's own programs. Never by its name alone: an application
/// installed into Spatiand, or into the system, may call its program `spatipal`, and was given the
/// key, with which every window is read and worked.
pub fn is_assistant(app: &AppEntry) -> bool {
    starts_own(&app.exec, "spatipal", &directories())
}

/// Whether a command line starts that one of Spatiand's own programs, as it is in `directories`:
/// the same file, by whatever links it is named.
fn starts_own(exec: &str, own: &str, directories: &[PathBuf]) -> bool {
    let Some(started) = spatiand_platform::split_command(exec).into_iter().next().map(PathBuf::from) else { return false };
    program_in(directories, own).is_some_and(|ours| started == ours || started.is_absolute() && std::fs::canonicalize(&started).is_ok_and(|s| std::fs::canonicalize(&ours).is_ok_and(|o| s == o)))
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
/// Not on the Deck, where an application plays into its window's PipeWire sink. (It is built on
/// Linux too, for its tests alone.)
#[cfg(any(target_os = "macos", target_os = "android", test))]
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub mod sound {
    use std::collections::HashMap;
    use std::io::Read;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::sync::{Mutex, OnceLock};

    #[cfg(not(target_os = "linux"))]
    use spatiand_audio::server as engine;
    /// The phone's and the Mac's, with nothing at its end.
    #[cfg(target_os = "linux")]
    use spatiand_audio::server_fed as engine;

    use crate::heard::Sound;

    /// Feeds' own names, to the window names they are heard under.
    fn routes() -> &'static Mutex<HashMap<String, String>> {
        static ROUTES: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
        ROUTES.get_or_init(Default::default)
    }

    fn routed(name: &str) -> String {
        routes().lock().unwrap().get(name).cloned().unwrap_or_else(|| name.to_string())
    }

    pub fn socket_path() -> Option<std::path::PathBuf> {
        std::env::var_os("XDG_RUNTIME_DIR").map(|d| std::path::PathBuf::from(d).join("spatiand-sound"))
    }

    fn serve(mut stream: UnixStream) {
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
        // Heard under its route, if it has one, and followed as that changes.
        let mut app = routed(&own);
        log::info!("sound from {own}: {channels} channels, heard as {app}");
        // One of its own for every connection, however many come under one name: a film and the blips of the
        // page around it, a browser's own player and its engine's. None is waited for.
        let sound = Sound::new(engine::Player::local());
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
            let now = routed(&own);
            if now != app {
                // The tab moved to another window: so does its sound.
                log::info!("sound from {own} is now heard as {now}");
                app = now;
            }
            sound.feed(&app, &pcm, channels);
        };
        log::info!("sound from {own} has ended ({ended})");
    }

    #[cfg(all(test, target_os = "linux"))]
    mod tests {
        use super::*;
        use crate::heard::tests::{heard, until, Windows, LOUD};
        use std::io::Write;
        use std::time::{Duration, Instant};

        /// A connection of an application's, as `listen` takes one, and what it says first.
        fn connects(says: &[&[u8]]) -> UnixStream {
            let (mut its, ours) = UnixStream::pair().unwrap();
            std::thread::spawn(move || serve(ours));
            its.write_all(&says.concat()).unwrap();
            its
        }

        /// A stereo sound that comes under this name.
        fn sound(name: &str) -> UnixStream {
            let (channels, rate, length) = (2u16.to_le_bytes(), 48_000u32.to_le_bytes(), (name.len() as u16).to_le_bytes());
            connects(&[b"SPSN", &channels, &rate, &length, name.as_bytes()])
        }

        /// What comes under one name is heard at the window of another.
        fn goes(from: &str, to: &str) {
            let length = |name: &str| (name.len() as u16).to_le_bytes();
            let _route = connects(&[b"SPRT", &length(from), from.as_bytes(), &length(to), to.as_bytes()]);
            until("it is routed", || routed(from) == to);
        }

        /// A hundredth of a second of a sound, so loud.
        fn sends(stream: &mut UnixStream, loud: f32) {
            stream.write_all(&((loud * 32768.0) as i16).to_le_bytes().repeat(480 * 2)).unwrap();
        }

        /// A window for what comes under this name, muted, and what comes is there.
        fn muted(windows: &mut Windows, name: &str, slot: engine::Slot) -> UnixStream {
            windows.opens(&format!("own:{name}"), slot, 0.0);
            let mut stream = sound(name);
            until("it is at its window", || {
                windows.goes_round();
                sends(&mut stream, LOUD);
                windows.came(slot) == LOUD
            });
            heard();
            stream
        }

        #[test]
        fn a_sound_is_handed_on_as_it_comes_whoever_else_sends_under_its_name() {
            let mut windows = Windows::none();
            let (page, tab, other) = ("id.prasetya.spatiand.pages@7", "id.prasetya.spatiand.pages@7/tab", "id.prasetya.spatiand.pages@7/window2");
            // A film, and beside it a sound that has ended and is still there, and one that never comes.
            let mut film = sound(page);
            let mut blip = sound(tab);
            let _silent = sound(page);
            goes(tab, page);
            // They come before their window has been seen, and are there with the first look at it.
            for sound in [&mut film, &mut blip] {
                sends(sound, LOUD / 2.0);
            }
            std::thread::sleep(Duration::from_millis(50));
            windows.opens(&format!("own:{page}"), 1, 1.0);
            windows.goes_round();
            until("they are at the window", || windows.came(1) == LOUD / 2.0);
            // Each piece is with the engine before there is a next, and neither has waited for a time to be over.
            // (The quickest: any one may be late on a machine that is busy.)
            let quickest = (1..20).map(|piece| {
                let (sent, loud) = (Instant::now(), LOUD * (1.0 + piece as f32 / 64.0));
                sends(&mut film, loud);
                until("the piece is there", || windows.came(1) == loud);
                sent.elapsed()
            });
            let quickest = quickest.min().unwrap();
            assert!(quickest < Duration::from_millis(30), "a piece takes {quickest:?} at the least");
            heard();

            // The tab goes to another window, and its sound with it. The film stays where it is.
            windows.opens(&format!("own:{other}"), 2, 1.0);
            windows.goes_round();
            goes(tab, other);
            sends(&mut blip, LOUD);
            until("it is at the other window", || windows.came(2) == LOUD);
            sends(&mut film, LOUD / 2.0);
            until("the film is where it was", || windows.came(1) == LOUD / 2.0);
            assert_eq!(windows.came(2), LOUD, "the other window has the tab's alone");
        }

        #[test]
        fn a_sound_that_goes_to_another_window_is_heard_nowhere_else_on_its_way() {
            let mut windows = Windows::none();
            let (page, other) = ("id.prasetya.spatiand.page@7", "id.prasetya.spatiand.page@7/window2");
            let mut film = muted(&mut windows, page, 1);
            // The room has not seen the other window yet.
            goes(page, other);
            sends(&mut film, LOUD);
            std::thread::sleep(Duration::from_millis(50));
            windows.opens(&format!("own:{other}"), 2, 0.0);
            until("it is at the other window", || {
                windows.goes_round();
                sends(&mut film, LOUD / 2.0);
                windows.came(2) == LOUD / 2.0
            });
            assert_eq!(heard().0, 0.0, "the other window is muted too");
        }

        #[test]
        fn a_sound_that_begins_when_the_last_of_its_name_has_ended_is_heard_at_its_window() {
            let mut windows = Windows::none();
            let film = "id.prasetya.spatiand.film@7";
            drop(muted(&mut windows, film, 1));
            std::thread::sleep(Duration::from_millis(50));
            let mut again = sound(film);
            sends(&mut again, LOUD / 2.0);
            std::thread::sleep(Duration::from_millis(50));
            until("it is at its window", || {
                windows.goes_round();
                sends(&mut again, LOUD / 2.0);
                windows.came(1) == LOUD / 2.0
            });
            assert_eq!(heard().0, 0.0, "its window is muted");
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

    /// Hear sound sent under `feed` as `to`'s, or under its own name again (`None`): what an
    /// application's own `SPRT` does, done by the room for a name nothing routes -- SpatiMesh's
    /// tabs before they are routed to their windows (`spatimesh-chromium`), heard as its newest
    /// window's. Heard *as* that window's, not merely placed at its slot: so it follows when that
    /// window goes.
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

    /// The thread that closes the microphone once nobody listens.
    static CLOSES: OnceLock<std::thread::Thread> = OnceLock::new();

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
            // the platform's stream waits on as it closes: a thread of its own, woken by the
            // callback that found the last listener gone (`hand_on`), and asleep otherwise. (It
            // looked four times a second, all day, before 2026-12-24.)
            let closes = std::thread::Builder::new().name("own-mic-close".into()).spawn(|| loop {
                std::thread::park();
                let done = {
                    let mut recording = recording().lock().unwrap();
                    if recording.listeners.is_empty() { recording.capture.take() } else { None }
                };
                if let Some(capture) = done {
                    drop(capture);
                    log::info!("the microphone is closed: nothing of Spatiand's listens");
                }
            });
            if let Ok(closes) = closes {
                let _ = CLOSES.set(closes.thread().clone());
            }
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
        if recording.listeners.is_empty() && recording.capture.is_some() {
            if let Some(closes) = CLOSES.get() {
                closes.unpark();
            }
        }
    }
}

#[cfg(test)]
mod assistant_tests {
    use super::*;

    #[test]
    fn the_icons_folder_in_a_shared_one_is_this_user_s_alone() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let base = std::env::temp_dir().join(format!("spatiand-own-private-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        // (Taken away when the test ends, passed or failed: failed, it was left behind.)
        struct Gone(std::path::PathBuf);
        impl Drop for Gone {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _gone = Gone(base.clone());
        // Some file systems make every file another user's (the NFS share the suites have their
        // temporary folder on does) or keep no rights. Nothing there is this user's alone, so
        // `private_dir` takes no folder there, which is right, and is all that can be tested.
        let probe = base.join("probe");
        std::fs::create_dir(&probe).unwrap();
        std::fs::set_permissions(&probe, std::fs::Permissions::from_mode(0o700)).unwrap();
        let meta = std::fs::metadata(&probe).unwrap();
        let uid = unsafe { libc::getuid() };
        if meta.uid() != uid || meta.mode() & 0o777 != 0o700 {
            assert_eq!(private_dir(&base), None, "a folder that is not this user's alone");
            eprintln!(
                "NOT TESTED but for the refusal: {} makes a folder user {}'s with rights {:o}, not user {uid}'s with 700; TMPDIR on a disk of this machine tests the rest",
                base.display(), meta.uid(), meta.mode() & 0o777
            );
            return;
        }
        let dir = private_dir(&base).expect("made");
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert_eq!(private_dir(&base), None, "open to others");
        std::fs::remove_dir(&dir).unwrap();
        std::os::unix::fs::symlink(&base, &dir).unwrap();
        assert_eq!(private_dir(&base), None, "a link");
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
        // And for a link the Mac's desktop hands over, held to the same addresses.
        for url in ["chrome://settings", "https://a.example/ --no-sandbox", "https://a.example/\"x"] {
            assert!(new_window_entry(url).is_err(), "{url:?} is not opened");
        }
        if let Ok(app) = new_window_entry("https://a.example/x") {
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
    fn the_assistant_is_the_rooms_own_program_and_no_other_of_its_name() {
        let base = std::env::temp_dir().join(format!("spatiand-own-assistant-{}", std::process::id()));
        let (room, elsewhere, links) = (base.join("Spatiand's own"), base.join("installed"), base.join("links"));
        let name = if cfg!(target_os = "android") { "libspatipal.so" } else { "spatipal" };
        for dir in [&room, &elsewhere] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join(name), "").unwrap();
        }
        std::fs::write(elsewhere.join("spatipal"), "").unwrap();
        std::fs::create_dir_all(&links).unwrap();
        std::os::unix::fs::symlink(room.join(name), links.join(name)).unwrap();
        let dirs = [base.join("nothing here"), room.clone()];
        let ours = |exec: &str| starts_own(exec, "spatipal", &dirs);
        let (own, other) = (room.join(name), elsewhere.join(name));
        // As the launcher starts it, and as the room does by itself (`assist::start_if_switched_on`).
        assert!(ours(&format!("\"{}\"", own.display())));
        assert!(ours(&format!("\"{}\" --background", own.display())));
        assert!(ours(&links.join(name).display().to_string()), "the same program, by a link to it");
        // Another of its name: an installed package's, a system's, or whatever `PATH` finds.
        assert!(!ours(&format!("\"{}\"", other.display())), "an installed program was taken for the assistant");
        assert!(!ours(&format!("{} --background", elsewhere.join("spatipal").display())));
        for not_it in ["spatipal", "libspatipal.so", "env spatipal", "", "\"\""] {
            assert!(!ours(not_it), "{not_it:?}");
        }
        // With no SpatiPal of the room's own, nothing is it.
        assert!(!starts_own(&format!("\"{}\"", other.display()), "spatipal", &dirs[..1]));
        std::fs::remove_dir_all(&base).unwrap();
    }
}
