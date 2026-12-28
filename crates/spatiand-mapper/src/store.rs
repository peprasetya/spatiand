//! Where layouts live: one file per application, like Game Mode's per-game layouts.
//!
//! Two folders: this machine's own (`~/.config/spatiand/layouts`, where every layout was kept
//! before 2026-11-14) and, where one is given, a folder every paired machine shares
//! (`~/.config/spatiand/apps/layouts`, which `spatiand-sync` keeps the same on each). A layout
//! is read from the shared folder first and from this machine's if it is not there; the editor
//! saves into the shared one. Nothing is moved: a layout kept here before goes on working here,
//! and goes to the other machines the first time it is saved again.

use std::path::{Path, PathBuf};

use crate::layout::Layout;
use crate::templates;

/// Which application a layout belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum AppKey {
    /// A Steam game, by app id — the number Steam itself files layouts under. The same game
    /// keeps its layout whichever desktop entry or window it came through.
    Steam(u32),
    /// Anything else, by its desktop-entry or Wayland app id.
    App(String),
}

impl AppKey {
    /// The Steam game a desktop entry's `Exec` line launches, if it launches one.
    pub fn from_exec(exec: &str) -> Option<AppKey> {
        let (_, rest) = exec.split_once("steam://rungameid/")?;
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        digits.parse().ok().map(AppKey::Steam)
    }

    /// From a process's `SteamAppId` environment variable, which Steam sets on every game it
    /// starts and which every process of the game inherits.
    pub fn from_steam_app_id(value: &str) -> Option<AppKey> {
        match value.trim().parse::<u32>() {
            // Steam sets 0 for things that are not a game, such as its own tools.
            Ok(0) | Err(_) => None,
            Ok(id) => Some(AppKey::Steam(id)),
        }
    }

    pub fn is_steam_game(&self) -> bool {
        matches!(self, AppKey::Steam(_))
    }

    /// A file name that is safe whatever an app id contains.
    pub fn file_stem(&self) -> String {
        match self {
            AppKey::Steam(id) => format!("steam-{id}"),
            AppKey::App(id) => {
                let safe: String = id
                    .chars()
                    .map(|c| {
                        if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                            c
                        } else {
                            '_'
                        }
                    })
                    .collect();
                format!("app-{safe}")
            }
        }
    }

    /// What an application uses until someone gives it a layout of its own.
    ///
    /// A game starts as a gamepad, which is what Game Mode gives a game with controller
    /// support. Everything else starts as the desktop Spatiand has always had, so opening a
    /// browser behaves exactly as it did before layouts existed.
    pub fn default_layout(&self) -> Layout {
        match self {
            AppKey::Steam(_) => templates::gamepad(),
            AppKey::App(_) => templates::desktop(),
        }
    }
}

pub struct Store {
    dir: PathBuf,
    /// The folder every paired machine shares, read first and saved into. See the module.
    synced: Option<PathBuf>,
}

impl Store {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into(), synced: None }
    }

    /// Read layouts from `synced` before this machine's own folder, and save them there.
    pub fn with_synced(mut self, synced: impl Into<PathBuf>) -> Self {
        self.synced = Some(synced.into());
        self
    }

    /// Where layouts are saved.
    pub fn dir(&self) -> &Path {
        self.synced.as_deref().unwrap_or(&self.dir)
    }

    /// Where this application's layout is saved.
    pub fn path(&self, app: &AppKey) -> PathBuf {
        self.dir().join(format!("{}.toml", app.file_stem()))
    }

    /// The folders read, the shared one first.
    fn folders(&self) -> impl Iterator<Item = &Path> {
        self.synced.as_deref().into_iter().chain(std::iter::once(self.dir.as_path()))
    }

    /// This application's own layout, if it has one that can be read.
    ///
    /// A file that does not parse is reported and treated as absent rather than as fatal: the
    /// fallback is a working layout, and a typo in a hand edit must not leave a game with no
    /// controls at all.
    pub fn load(&self, app: &AppKey) -> Option<Layout> {
        let name = format!("{}.toml", app.file_stem());
        self.folders().find_map(|folder| {
            let path = folder.join(&name);
            let text = std::fs::read_to_string(&path).ok()?;
            match toml::from_str::<Layout>(&text) {
                Ok(layout) => Some(layout.repaired()),
                Err(e) => {
                    log::warn!("ignoring the layout in {}: {e}", path.display());
                    None
                }
            }
        })
    }

    /// The layout in effect for an application, and whether it is the app's own.
    pub fn layout_for(&self, app: &AppKey) -> (Layout, bool) {
        match self.load(app) {
            Some(layout) => (layout, true),
            None => (app.default_layout(), false),
        }
    }

    /// Written beside the destination and renamed over it, so a crash mid-write leaves the old
    /// layout rather than half a file.
    ///
    /// **A layout there that cannot be read is kept**, beside it with `.unread` on its name. One
    /// is written by hand with a slip in it, or by another of the paired machines whose Spatiand is
    /// newer and has an action this one does not know. The application is played with the default
    /// then ([`Self::load`]), the editor opens on that, and the first change saved put it over the
    /// owner's own -- on every machine that shares the folder.
    pub fn save(&self, app: &AppKey, layout: &Layout) -> std::io::Result<()> {
        std::fs::create_dir_all(self.dir())?;
        let text = toml::to_string_pretty(layout)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let path = self.path(app);
        let temporary = path.with_extension("toml.new");
        std::fs::write(&temporary, text)?;
        if std::fs::read(&path).is_ok_and(|there| !readable(&there)) {
            let kept = path.with_extension("toml.unread");
            std::fs::rename(&path, &kept)?;
            log::warn!("the layout that could not be read is kept as {}", kept.display());
        }
        std::fs::rename(&temporary, &path)
    }

    /// Every layout saved here, other than `except`'s, each with a name a person would know it
    /// by. For copying one application's layout to another: a new application usually wants the
    /// same controls as one already set up — a second viewer, a second browser — and making the
    /// buddy rebuild them by hand is the worst way to get there. Unreadable files are left out
    /// rather than failing the list.
    pub fn saved_except(&self, except: &AppKey) -> Vec<(String, Layout)> {
        let mine = except.file_stem();
        let mut found: Vec<(String, String, Layout)> = Vec::new();
        for folder in self.folders() {
            let Ok(dir) = std::fs::read_dir(folder) else { continue };
            for entry in dir {
                let Ok(entry) = entry else { continue };
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("toml") {
                    continue;
                }
                let Some(stem) = path.file_stem().and_then(|s| s.to_str()).map(String::from) else { continue };
                // The shared folder's copy is the one in force.
                if stem == mine || found.iter().any(|(s, _, _)| *s == stem) {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(&path) else { continue };
                let Ok(layout) = toml::from_str::<Layout>(&text) else { continue };
                found.push((stem.clone(), describe(&stem), layout));
            }
        }
        found.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
        found.into_iter().map(|(_, name, layout)| (name, layout)).collect()
    }

    /// Go back to the default for this application: from both folders, or the older copy
    /// would come back in place of the default.
    pub fn forget(&self, app: &AppKey) -> std::io::Result<()> {
        let name = format!("{}.toml", app.file_stem());
        for folder in self.folders() {
            match std::fs::remove_file(folder.join(&name)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        Ok(())
    }
}

/// Whether a layout's file is one.
fn readable(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes).is_ok_and(|text| toml::from_str::<Layout>(text).is_ok())
}

/// A stored layout's file name, as the application a person would recognise.
///
/// The store keeps no record of which application a file was made for beyond its name, so the
/// name is read back: `steam-1677740` is a Steam game, `app-remote.<host>_<port>.<id>` is an
/// application on another machine, anything else is its own id.
pub fn describe(stem: &str) -> String {
    if let Some(id) = stem.strip_prefix("steam-") {
        return format!("Steam game {id}");
    }
    let app = stem.strip_prefix("app-").unwrap_or(stem);
    if let Some(rest) = app.strip_prefix("remote.") {
        if let Some((host, id)) = rest.rsplit_once('.') {
            // The port is in the name only to keep two hosts on one address apart.
            let host = host.rsplit_once('_').map(|(h, _)| h).unwrap_or(host);
            return format!("{id} on {host}");
        }
    }
    app.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "spatiand-mapper-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_stored_layout_is_named_the_way_a_person_would_name_it() {
        assert_eq!(describe("app-remote.192.0.2.7_47600.firestorm"), "firestorm on 192.0.2.7");
        assert_eq!(describe("steam-1677740"), "Steam game 1677740");
        assert_eq!(describe("app-org.mozilla.firefox"), "org.mozilla.firefox");
    }

    #[test]
    fn every_other_saved_layout_is_offered_but_not_the_applications_own() {
        let dir = scratch("saved-except");
        let store = Store::new(&dir);
        let viewer = AppKey::App("remote.192.0.2.7:47600.firestorm".into());
        let world = AppKey::App("remote.192.0.2.7:47600.spatiworld".into());
        store.save(&viewer, &templates::gamepad()).expect("save");
        store.save(&world, &templates::desktop()).expect("save");
        // Something that is not a layout at all is passed over, not fatal.
        std::fs::write(dir.join("app-broken.toml"), "this is not = [a layout").unwrap();
        let offered = store.saved_except(&world);
        let names: Vec<&str> = offered.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, vec!["firestorm on 192.0.2.7"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_steam_desktop_entry_names_its_game() {
        assert_eq!(
            AppKey::from_exec("steam steam://rungameid/1677740"),
            Some(AppKey::Steam(1677740))
        );
        assert_eq!(AppKey::from_exec("/usr/bin/firefox %u"), None);
    }

    #[test]
    fn steam_app_id_zero_is_not_a_game() {
        assert_eq!(AppKey::from_steam_app_id("0"), None);
        assert_eq!(
            AppKey::from_steam_app_id("1677740\n"),
            Some(AppKey::Steam(1677740))
        );
    }

    #[test]
    fn an_app_id_cannot_escape_the_layouts_folder() {
        let stem = AppKey::App("../../etc/passwd".into()).file_stem();
        assert!(!stem.contains('/'));
    }

    #[test]
    fn games_start_as_a_gamepad_and_everything_else_as_the_desktop() {
        assert_eq!(AppKey::Steam(1).default_layout().name, "Gamepad");
        assert_eq!(
            AppKey::App("org.kde.dolphin".into()).default_layout().name,
            "Spatial desktop"
        );
    }

    #[test]
    fn a_saved_layout_comes_back_and_forgetting_it_restores_the_default() {
        let store = Store::new(scratch("roundtrip"));
        let app = AppKey::Steam(42);
        let mut layout = templates::keyboard_and_mouse();
        layout.name = "Mine".into();
        store.save(&app, &layout).unwrap();
        assert_eq!(store.layout_for(&app), (layout, true));
        store.forget(&app).unwrap();
        assert_eq!(store.layout_for(&app).1, false);
        // Forgetting twice is not an error.
        store.forget(&app).unwrap();
    }

    #[test]
    fn the_shared_folder_wins_and_is_saved_into_and_the_old_one_still_reads() {
        let own = scratch("own");
        let shared = scratch("shared");
        let old = Store::new(&own);
        let app = AppKey::App("spatimesh".into());
        let mut before = templates::keyboard_and_mouse();
        before.name = "Kept here".into();
        old.save(&app, &before).unwrap();

        // A layout from before the shared folder still applies, untouched where it is.
        let store = Store::new(&own).with_synced(&shared);
        assert_eq!(store.layout_for(&app), (before.clone(), true));
        assert!(!shared.join("app-spatimesh.toml").exists());

        // Saved again, it goes to the shared folder, and that copy is the one in force.
        let mut after = before.clone();
        after.name = "Shared".into();
        store.save(&app, &after).unwrap();
        assert!(shared.join("app-spatimesh.toml").exists());
        assert_eq!(store.layout_for(&app), (after.clone(), true));
        assert!(own.join("app-spatimesh.toml").exists(), "nothing moved or deleted");

        // Offered for copying once, as the copy in force.
        let other = AppKey::App("other".into());
        let offered = store.saved_except(&other);
        assert_eq!(offered.len(), 1);
        assert_eq!(offered[0].1.name, "Shared");

        // Forgetting it forgets both, so the default is what is left.
        store.forget(&app).unwrap();
        assert_eq!(store.layout_for(&app).1, false);
        let _ = std::fs::remove_dir_all(&own);
        let _ = std::fs::remove_dir_all(&shared);
    }

    #[test]
    fn a_layout_that_cannot_be_read_is_not_written_over() {
        let store = Store::new(scratch("unread"));
        let app = AppKey::Steam(9);
        // As a newer Spatiand on another machine may write it: an action this one has not.
        let newer = toml::to_string_pretty(&templates::gamepad()).unwrap()
            + "\n[[sets.controls.buttons.r4.activators]]\nactions = [{ type = \"teleport\" }]\n";
        std::fs::create_dir_all(store.dir()).unwrap();
        std::fs::write(store.path(&app), &newer).unwrap();
        assert_eq!(store.load(&app), None);
        // The editor, opened on the default, saves.
        store.save(&app, &templates::gamepad()).unwrap();
        assert_eq!(store.load(&app), Some(templates::gamepad()));
        let kept = store.dir().join("steam-9.toml.unread");
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), newer, "the owner's layout is gone");
        // One that can be read is saved over as ever, and what was kept stays, offered to nobody.
        store.save(&app, &templates::desktop()).unwrap();
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), newer);
        assert!(store.saved_except(&AppKey::Steam(1)).len() == 1);
        let _ = std::fs::remove_dir_all(store.dir());
    }

    #[test]
    fn a_broken_file_falls_back_to_the_default_instead_of_failing() {
        let store = Store::new(scratch("broken"));
        let app = AppKey::Steam(7);
        std::fs::create_dir_all(store.dir()).unwrap();
        std::fs::write(store.path(&app), "name = = =").unwrap();
        let (layout, own) = store.layout_for(&app);
        assert!(!own);
        assert_eq!(layout.name, "Gamepad");
    }
}
