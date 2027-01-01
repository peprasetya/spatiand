//! Turning the machine's installed applications into catalogue entries.
//!
//! Every desktop environment already keeps a list of what is installed, as `.desktop` files;
//! offering those is how "add Chrome" becomes one choice instead of typing
//! `/usr/bin/google-chrome` into a field. The parsing is `spatiand-platform`'s, shared with the
//! headset's own launcher, so a quirk fixed there is fixed here.

use std::collections::HashSet;

use spatiand_platform::DesktopEntry;
use spatiand_stream::{App, Catalog};

/// One installed application that could be added.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub app: App,
    pub categories: Vec<String>,
    /// Already in the catalogue — by id, or because it runs the same program with the same arguments.
    pub already: bool,
}

/// Everything installed, as entries ready to add, alphabetically.
pub fn candidates(entries: &[DesktopEntry], catalog: &Catalog) -> Vec<Candidate> {
    let taken_ids: HashSet<&str> = catalog.apps.iter().map(|a| a.id.as_str()).collect();
    // With what they are given: every Flatpak is run by one program, and every Snap, and an office
    // suite's word processor and its spreadsheet.
    let taken_commands: HashSet<(std::path::PathBuf, &[String])> =
        catalog.apps.iter().filter_map(|a| Some((crate::icons::resolve_program(&a.exec)?, a.args.as_slice()))).collect();
    let mut seen = HashSet::new();
    let mut out: Vec<Candidate> = entries
        .iter()
        .filter_map(|entry| {
            let app = from_entry(entry)?;
            // One entry per id: the search path puts the user's own entries first, and those
            // are the ones that should win.
            if !seen.insert(app.id.clone()) {
                return None;
            }
            let already = taken_ids.contains(app.id.as_str())
                || crate::icons::resolve_program(&app.exec)
                    .is_some_and(|p| taken_commands.contains(&(p, app.args.as_slice())));
            Some(Candidate {
                app,
                categories: entry.categories.clone(),
                already,
            })
        })
        .collect();
    out.sort_by_key(|c| c.app.name.to_lowercase());
    out
}

/// A catalogue entry for a desktop entry, or `None` for one with nothing to run, and for one the
/// session's bus starts: that opens on this computer's own desktop, never in the host's display.
pub fn from_entry(entry: &DesktopEntry) -> Option<App> {
    if entry.started_by_the_bus() {
        return None;
    }
    let command = spatiand_platform::launch::split_command(&entry.exec);
    let (program, args) = command.split_first()?;
    let id = id_for(entry);
    // Started where its entry says (Path), as the room starts one of its own machine's: a game that looks for
    // its files beside itself. A program that is named from there is named whole, for whoever else looks for it.
    let started_in = entry.working_dir.as_deref();
    let program = match started_in {
        Some(dir) if program.contains('/') => dir.join(program).components().collect::<std::path::PathBuf>().to_string_lossy().into_owned(),
        _ => program.clone(),
    };
    let mut app = App::new(id, entry.name.clone(), program);
    app.args = args.to_vec();
    app.workdir = started_in.map(|dir| dir.to_string_lossy().into_owned());
    app.icon = entry.icon.clone();
    // Its `Path` key: a game or a packed program looks for its files where it is started.
    app.workdir = entry.working_dir.as_ref().map(|folder| folder.to_string_lossy().into_owned());
    Some(app)
}

/// An id from the desktop file's name: `google-chrome.desktop` is `google-chrome`,
/// `org.kde.kate.desktop` is `org.kde.kate`. Stable across renames of the display name, and
/// what the headset keys a controller layout on.
fn id_for(entry: &DesktopEntry) -> String {
    let stem = entry
        .path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| entry.name.clone());
    make_id(&stem)
}

/// Letters, digits, dots and dashes, lower case. What an id may be.
pub fn make_id(text: &str) -> String {
    let mut id: String = text
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    while id.contains("--") {
        id = id.replace("--", "-");
    }
    let id = id.trim_matches('-').to_string();
    if id.is_empty() {
        "app".into()
    } else {
        id
    }
}

/// An id not already in the catalogue, made from `base`.
pub fn unique_id(base: &str, catalog: &Catalog) -> String {
    let base = make_id(base);
    if catalog.get(&base).is_none() && base != crate::SETTINGS_APP_ID {
        return base;
    }
    (2..)
        .map(|n| format!("{base}-{n}"))
        .find(|id| catalog.get(id).is_none())
        .expect("some number is free")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A game or a packed program that looks for its files beside itself, as the room starts it.
    #[test]
    fn a_program_whose_entry_names_the_folder_it_is_started_in_is_started_there() {
        let mut game = entry("old-game.desktop", "Old Game", "./game --window");
        game.working_dir = Some("/opt/old game".into());
        let app = from_entry(&game).unwrap();
        assert_eq!(app.workdir.as_deref(), Some("/opt/old game"));
        assert_eq!(app.exec, "/opt/old game/game", "whole: the settings window and the icons look for it from elsewhere");
        game.exec = "game".into();
        assert_eq!(from_entry(&game).unwrap().exec, "game", "found on the path");
    }

    /// Writer and Calc are one program, as are every Flatpak and every Snap.
    #[test]
    fn an_application_is_not_there_already_because_another_is_run_by_the_same_program() {
        let entries = vec![
            entry("org.gimp.GIMP.desktop", "GIMP", "/bin/sh run org.gimp.GIMP"),
            entry("org.inkscape.Inkscape.desktop", "Inkscape", "/bin/sh run org.inkscape.Inkscape"),
            entry("shell.desktop", "Shell", "sh"),
        ];
        let mut gimp = App::new("pictures", "My pictures", "/bin/sh");
        gimp.args = vec!["run".into(), "org.gimp.GIMP".into()];
        let already: Vec<bool> = candidates(&entries, &Catalog { apps: vec![gimp] }).iter().map(|c| c.already).collect();
        assert_eq!(already, [true, false, false], "GIMP by its command, and no other");
    }

    fn entry(file: &str, name: &str, exec: &str) -> DesktopEntry {
        DesktopEntry {
            name: name.into(),
            exec: exec.into(),
            icon: Some("some-icon".into()),
            categories: vec!["Network".into()],
            path: PathBuf::from(format!("/usr/share/applications/{file}")),
            working_dir: None,
        }
    }

    /// One that only the bus starts would open on the computer's own desktop.
    #[test]
    fn what_the_bus_starts_is_not_offered() {
        assert!(from_entry(&entry("org.example.Bus.desktop", "Bus", "gapplication launch org.example.Bus")).is_none());
        assert!(from_entry(&entry("org.example.Own.desktop", "Own", "own")).is_some());
    }

    #[test]
    fn a_desktop_entry_becomes_an_entry_with_its_arguments_split_out() {
        let app = from_entry(&entry(
            "google-chrome.desktop",
            "Google Chrome",
            "/usr/bin/google-chrome-stable --incognito",
        ))
        .unwrap();
        assert_eq!(app.id, "google-chrome");
        assert_eq!(app.exec, "/usr/bin/google-chrome-stable");
        assert_eq!(app.args, vec!["--incognito"]);
        assert_eq!(app.icon.as_deref(), Some("some-icon"));
        assert_eq!(app.workdir, None);
    }

    /// **What a desktop entry is to be started in goes with it into the catalogue**, and its file; it was read of the entry
    /// and left there, and the application was started in the host's own folder.
    #[test]
    fn a_desktop_entrys_own_folder_goes_with_it() {
        let game = DesktopEntry { working_dir: Some("/opt/old game".into()), ..entry("game.desktop", "Old Game", "./game") };
        let app = from_entry(&game).unwrap();
        assert_eq!(app.workdir.as_deref(), Some("/opt/old game"));
        let written = toml::to_string(&Catalog { apps: vec![app] }).unwrap();
        assert!(written.contains("workdir = \"/opt/old game\""), "{written}");
        assert_eq!(toml::from_str::<Catalog>(&written).unwrap().apps[0].workdir.as_deref(), Some("/opt/old game"));
    }

    #[test]
    fn candidates_are_sorted_deduplicated_and_marked_when_already_added() {
        let entries = vec![
            entry("zed.desktop", "Zed", "zed"),
            entry("kate.desktop", "Kate", "kate"),
            entry("kate.desktop", "Kate (system)", "kate"),
        ];
        let catalog = Catalog {
            apps: vec![App::new("kate", "Kate", "kate")],
        };
        let found = candidates(&entries, &catalog);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].app.name, "Kate");
        assert!(found[0].already);
        assert!(!found[1].already);
    }

    #[test]
    fn ids_are_tidy_and_never_collide() {
        assert_eq!(make_id("My App (beta)!"), "my-app-beta");
        let catalog = Catalog {
            apps: vec![App::new("chrome", "Chrome", "x"), App::new("chrome-2", "C", "x")],
        };
        assert_eq!(unique_id("chrome", &catalog), "chrome-3");
        assert_eq!(unique_id("settings", &Catalog::default()), "settings-2");
    }
}
