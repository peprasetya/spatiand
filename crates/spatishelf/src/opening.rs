//! Opening things: with what a double click opens them with, or with one chosen from "Open
//! with" (`openwith.rs`: the applications of this machine for the kind, Spatiand's own among
//! them; "Other..."; "always open this kind with it").

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use spatiand_app::ui::{Icon, Row, Texture};

use crate::openwith::{self, Always, Choice};
use crate::proto::{Item, Kind, Op, Place, ToTab};
use crate::{own_program, Action, Done, Shelf};

/// Whether a file of this name is a page of the web kept as a file: SpatiMesh's to open, in the
/// room, on every platform -- not the system's browser's (on the Mac a double click opened
/// Safari; the owner, 2026-12-03: "should default on spatimesh in spatiand").
pub fn is_page(name: &str) -> bool {
    let ending = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    matches!(ending.as_str(), "html" | "htm" | "xhtml" | "xht" | "mhtml" | "mht")
}

/// Spatiand's own applications for a kind of thing, the first the one a double click uses.
/// SpatiMesh is not a program beside this one: the room starts it (`App::open_link`), wherever
/// it is on this system.
pub fn own_for(kind: Kind, name: &str) -> Vec<&'static str> {
    if kind != Kind::Folder && is_page(name) {
        return vec!["spatimesh"];
    }
    let all: &[&'static str] = match kind {
        Kind::Picture | Kind::Pdf | Kind::Model | Kind::Motion => &["spatiloupe"],
        Kind::Film | Kind::Music => &["spatireel"],
        Kind::Folder => &["spatiquill"],
        _ => &[],
    };
    all.iter().copied().filter(|p| own_program(p).is_some()).collect()
}

/// What a thing is opened as: its kind by its name, but for a file told by what it holds -- JSON,
/// NumPy's arrays (`.npy`, `.npz`) and Python's pickles that are a body's motion (hemera's,
/// Three.js's, SMPL's, AMASS's, AIST++'s, HumanML3D's ...: `spatiand_voice::motions::sniff`),
/// which SpatiLoupe plays; an `.anim`, Second Life's or Unity's, that moves a body; an FBX that
/// has an animation (one that has none stays a model). Only a file of this machine's is looked
/// into, its first and last few kilobytes; a remote's stays what its name says. Lottie's JSON, a
/// flat drawing that moves, stays JSON.
pub fn kind_to_open(kind: Kind, name: &str, place: &Place) -> Kind {
    use spatiand_voice::motions::{needs_a_look, sniff, Sniffed};
    if kind == Kind::Folder || !needs_a_look(name) {
        return kind;
    }
    let Place::Local(p) = place else { return kind };
    let Some((head, tail)) = ends_of(&crate::proto::path_of(p)) else { return kind };
    match sniff(name, &head, &tail) {
        Sniffed::Motion(_) => Kind::Motion,
        _ if kind == Kind::Motion => Kind::Other,
        _ => kind,
    }
}

/// A file's first and last few kilobytes, the last empty when the first are all of it.
fn ends_of(path: &Path) -> Option<(Vec<u8>, Vec<u8>)> {
    use std::io::{Read, Seek, SeekFrom};
    let most = spatiand_voice::motions::HEAD as u64;
    let mut file = std::fs::File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    let mut head = Vec::new();
    (&mut file).take(most).read_to_end(&mut head).ok()?;
    let mut tail = Vec::new();
    if size > most {
        file.seek(SeekFrom::Start(size.saturating_sub(most).max(most))).ok()?;
        file.take(most).read_to_end(&mut tail).ok()?;
    }
    Some((head, tail))
}

fn own_name(program: &str) -> String {
    match program {
        "spatiloupe" => "SpatiLoupe".into(),
        "spatireel" => "SpatiReel".into(),
        "spatiquill" => "SpatiQuill".into(),
        "spatimesh" => "SpatiMesh".into(),
        other => other.into(),
    }
}

fn own_icon(program: &str) -> Icon {
    match program {
        "spatireel" => Icon::Film,
        "spatiquill" => Icon::Terminal,
        "spatimesh" => Icon::Globe,
        _ => Icon::Eye,
    }
}

/// What "Open with" knows, for every window: the system's applications last found, their
/// pictures, what is remembered, and what waits to be opened once it has been fetched from a
/// remote. (What its menu is for, and whether the next choice is to open that always, is the
/// window's: `Win::open_kind`, `Win::always_next`.)
pub struct Opening {
    pub always: Always,
    pub known: HashMap<String, openwith::App>,
    pub pictures: HashMap<String, Option<Texture>>,
    /// Pictures made on the worker, to be put on the GPU when next drawn.
    pub arrived: Vec<(String, Option<(u32, u32, Vec<u8>)>)>,
    /// Fetches from a remote, by their job, and what to open them with once done.
    pub after: HashMap<u64, (Choice, Vec<String>)>,
}

impl Opening {
    /// With what is remembered (`Always::load`).
    pub fn new(always: Always) -> Opening {
        Opening { always, known: HashMap::new(), pictures: HashMap::new(), arrived: Vec::new(), after: HashMap::new() }
    }

    fn name_of(&self, choice: &Choice) -> String {
        match choice {
            Choice::Own(p) => own_name(p),
            Choice::System(id) => self.known.get(id).map(|a| a.name.clone()).unwrap_or_else(|| id.clone()),
        }
    }
}

/// What one of Spatiand's own applications is started with for a place: a file of this machine's
/// by its own name; a remote's as `remote:path`, which SpatiLoupe and SpatiReel each ask the
/// storage service about themselves. Never the service's address of it: that has the service's
/// token in it, and a program's command line is for any program of the machine to read
/// (`/proc/<pid>/cmdline`). Nothing for the trash.
fn own_argument(place: &Place) -> Option<std::ffi::OsString> {
    match place {
        Place::Local(p) => Some(crate::proto::os_of(p)),
        Place::Remote(..) => Some(place.text().into()),
        Place::Trash => None,
    }
}

/// Whether `app` is given a remote's file in a playlist, to be played as it is read: a player, and a
/// film or music.
fn streams(app: &openwith::App, place: &Place) -> bool {
    app.takes_playlists && matches!(Kind::of(&place.name(), false), Kind::Film | Kind::Music)
}

/// How many things are opened at once without asking first.
const OPEN_WITHOUT_ASKING: usize = 10;

/// Where remotes' files fetched for applications are kept.
pub fn fetched_dir() -> PathBuf {
    openwith::cache_dir().join("opened")
}

/// How long a file fetched for an application is kept after it was last fetched or read.
const FETCHED_KEPT: Duration = Duration::from_secs(7 * 24 * 3600);

/// What is in `dir` and was neither fetched nor read for a while before `now` let go of, and the
/// folders that leaves empty: fetched again when it is next opened. Done as another is fetched;
/// without it every document ever opened stayed.
pub fn let_go_of_old(dir: &Path, now: SystemTime) {
    use std::os::unix::fs::MetadataExt;
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_dir() {
            let_go_of_old(&entry.path(), now);
            // (Refused while there is anything in it.)
            let _ = std::fs::remove_dir(entry.path());
            continue;
        }
        // (When it was changed is the remote's word for it; when it came is when the disk last
        // changed what it knows of it.)
        let used = UNIX_EPOCH + Duration::from_secs(meta.ctime().max(meta.atime()).max(0) as u64);
        if now.duration_since(used).is_ok_and(|age| age > FETCHED_KEPT) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Where a remote's file is fetched to for an application that takes only files.
fn fetched_into(place: &Place) -> PathBuf {
    let mut dir = fetched_dir();
    if let Place::Remote(r, p) = place {
        dir = dir.join(r);
        if let Some((folder, _)) = p.rsplit_once('/') {
            dir = dir.join(folder);
        }
    }
    dir
}

impl Shelf {
    /// The thing at the cursor and what is chosen, for opening: the cursor's item and place,
    /// and every chosen thing's place (the cursor's alone if nothing is chosen).
    fn to_open(&mut self) -> Option<(Item, Place, Vec<Place>)> {
        let (index, item) = self.tab().item_at_cursor()?;
        let item = item.clone();
        let place = self.tab().place_of(index)?;
        let mut all = self.tab().chosen();
        if !all.contains(&place) {
            all = vec![place.clone()];
        }
        Some((item, place, all))
    }

    /// A path for the system to tell the kind of a thing by: a remote's by its name alone.
    fn kind_path(place: &Place) -> PathBuf {
        match place {
            Place::Local(p) => crate::proto::path_of(p),
            _ => PathBuf::from(place.name()),
        }
    }

    /// Open what is chosen: with `with`, or with what a double click opens its kind with.
    pub(crate) fn open(&mut self, with: Option<Choice>) {
        let Some((item, place, all)) = self.to_open() else { return };
        if item.kind == Kind::Folder && with.is_none() {
            self.tab().go(place, true);
            return;
        }
        let folder = item.kind == Kind::Folder;
        let choice = match with {
            Some(choice) => Some(choice),
            None => {
                let path = Self::kind_path(&place);
                let kind = openwith::type_of(&path, folder);
                let always = self.opening.always.get(&kind).cloned();
                let own = own_for(kind_to_open(item.kind, &item.name, &place), &item.name);
                // The system is asked only when nothing nearer says.
                let system = if always.is_none() && own.is_empty() { self.system_apps(&path, &kind) } else { Vec::new() };
                openwith::first_choice(always.as_ref(), own.first().copied(), &system)
            }
        };
        let Some(choice) = choice else {
            self.fail(format!("Nothing on this machine opens {}.", item.name));
            return;
        };
        self.open_with(choice, all);
    }

    fn system_apps(&mut self, path: &Path, kind: &str) -> Vec<openwith::App> {
        let mut app = self.app.take().expect("the app");
        let found = openwith::apps_for(path, kind, &mut app);
        self.app = Some(app);
        for a in &found {
            self.opening.known.insert(a.id.clone(), a.clone());
        }
        found
    }

    /// Open these with that -- after asking, when they are more than a few: each may be a
    /// window, and a program, of its own.
    pub(crate) fn open_with(&mut self, choice: Choice, places: Vec<Place>) {
        if places.len() > OPEN_WITHOUT_ASKING {
            let name = self.opening.name_of(&choice);
            let text = format!("Open {} items with {name}? Each may open in a window of its own.", places.len());
            self.win.overlay = crate::Overlay::Confirm { confirm: spatiand_app::ui::Confirm::new(text, "Open", "Cancel"), action: Action::OpenMany(choice, places) };
            return;
        }
        self.open_now(choice, places);
    }

    /// Open these with that, now.
    pub(crate) fn open_now(&mut self, choice: Choice, places: Vec<Place>) {
        let name = self.opening.name_of(&choice);
        let what = if places.len() == 1 { places[0].name() } else { format!("{} items", places.len()) };
        let result = match &choice {
            Choice::Own(program) => places.iter().try_for_each(|p| self.open_own(program, p)),
            Choice::System(id) => {
                let Some(app) = self.opening.known.get(id).cloned() else {
                    self.fail(format!("{name} is not known here any more."));
                    return;
                };
                // Remotes' films and music: by their WebDAV addresses in a playlist, where the
                // application takes one. Anything else of a remote's is fetched first.
                let mut files = Vec::new();
                let mut streamed = Vec::new();
                for p in &places {
                    match p {
                        Place::Local(path) => files.push(path.clone()),
                        Place::Remote(r, path) if streams(&app, p) => streamed.push((r.clone(), path.clone())),
                        Place::Remote(..) => {
                            let into = fetched_into(p);
                            let id = self.next_op;
                            self.next_op += 1;
                            self.opening.after.insert(id, (choice.clone(), vec![into.join(p.name()).to_string_lossy().into_owned()]));
                            self.tab().tell(&ToTab::Do { id, op: Op::Fetch { item: p.clone(), into: into.to_string_lossy().into_owned() } });
                        }
                        Place::Trash => {}
                    }
                }
                if !streamed.is_empty() {
                    let Some(storage) = &self.storage else { return self.fail("The storage service is not running.") };
                    match storage.playlist_in(&openwith::playlists_dir(), &streamed) {
                        Ok(list) => files.push(list.to_string_lossy().into_owned()),
                        Err(e) => return self.fail(format!("{what} would not open with {name}: {e}")),
                    }
                }
                if files.is_empty() {
                    self.say(format!("Fetching {what} for {name}\u{2026}"));
                    return;
                }
                let mut app_handle = self.app.take().expect("the app");
                let result = openwith::launch(&app, &files, streamed.is_empty(), &mut app_handle);
                self.app = Some(app_handle);
                result
            }
        };
        match result {
            Ok(()) => self.say(format!("Opening {what} with {name}\u{2026}")),
            Err(e) => self.fail(format!("{what} would not open with {name}: {e}")),
        }
    }

    /// A fetch for opening is done: open what it fetched.
    pub(crate) fn fetched(&mut self, id: u64, error: Option<&str>) -> bool {
        let Some((choice, files)) = self.opening.after.remove(&id) else { return false };
        if error.is_some() {
            return true;
        }
        let Choice::System(app) = &choice else { return true };
        let Some(app) = self.opening.known.get(app).cloned() else { return true };
        let mut handle = self.app.take().expect("the app");
        let result = openwith::launch(&app, &files, true, &mut handle);
        self.app = Some(handle);
        if let Err(e) = result {
            self.fail(format!("{} would not open: {e}", app.name));
        }
        true
    }

    fn open_own(&mut self, program: &str, place: &Place) -> Result<(), String> {
        if program == "spatimesh" {
            // A file of this machine's by its `file:` address; a remote's by that of a page that
            // leads to the storage service's, which serves the page's own pictures and styles from
            // beside it: the service's address, with its token, would stand on SpatiMesh's command
            // line.
            let address = match place {
                Place::Local(p) => crate::hand::file_uri(p),
                Place::Remote(r, p) => match &self.storage {
                    Some(storage) => crate::hand::file_uri(&storage.page_to(r, p)?.to_string_lossy()),
                    None => return Err("The storage service is not running.".into()),
                },
                Place::Trash => return Ok(()),
            };
            return self.app.as_mut().expect("the app").open_link(&address, None);
        }
        let path = own_program(program).ok_or_else(|| format!("{} is not installed here.", own_name(program)))?;
        let mut command = Command::new(path);
        let Some(argument) = own_argument(place) else { return Ok(()) };
        command.arg(argument);
        if program == "spatiquill" {
            command.env("SPATIQUILL_FOLDER", match place {
                Place::Local(p) => crate::proto::os_of(p),
                _ => Default::default(),
            });
        }
        crate::start_own(self.app.as_mut().expect("the app"), program, command)
    }

    /// "Open with": the applications for the thing at the cursor, the one a double click uses
    /// first and marked; "Other..."; and whether the one chosen is to open this kind always.
    pub(crate) fn open_with_menu(&mut self, at: (f32, f32)) {
        let Some((item, place, _)) = self.to_open() else { return };
        let folder = item.kind == Kind::Folder;
        let path = Self::kind_path(&place);
        let kind = openwith::type_of(&path, folder);
        let words = openwith::kind_words(&item.name, &kind, folder);
        let system = self.system_apps(&path, &kind);
        let own = own_for(kind_to_open(item.kind, &item.name, &place), &item.name);
        let always = self.opening.always.get(&kind).cloned();
        let first = openwith::first_choice(always.as_ref(), own.first().copied(), &system);
        let order = openwith::ordered(first.as_ref(), &own, &system);
        let mut entries: Vec<(Row, Action)> = Vec::new();
        for choice in order {
            let name = self.opening.name_of(&choice);
            let mut row = if Some(&choice) == first.as_ref() { Row::with(name, "default") } else { Row::new(name) };
            row = match &choice {
                Choice::Own(p) => row.icon(own_icon(p)),
                Choice::System(_) => row.icon(Icon::Link),
            };
            entries.push((row, Action::OpenWith(choice)));
        }
        if entries.is_empty() {
            entries.push((Row::new("No application here opens it").icon(Icon::Info), Action::OtherAppsMenu));
        }
        entries.push((Row::new("Other\u{2026}").icon(Icon::Search), Action::OtherAppsMenu));
        let on = if self.win.always_next { "on" } else { "off" };
        entries.push((Row::with(format!("Always open {words} with the one chosen"), on).icon(Icon::Pin), Action::ToggleAlways));
        if let Some(choice) = &always {
            entries.push((Row::new(format!("Forget {} for {words}", self.opening.name_of(choice))).icon(Icon::Close), Action::ForgetAlways));
        }
        self.win.open_kind = Some((kind, words));
        self.ask_pictures(&system);
        self.open_menu(at, entries);
    }

    /// Every application, for a choice of any.
    pub(crate) fn other_apps_menu(&mut self, at: (f32, f32)) {
        let mut app = self.app.take().expect("the app");
        let all = openwith::all_apps(&mut app);
        self.app = Some(app);
        if all.is_empty() {
            self.fail("No other application was found.");
            return;
        }
        for a in &all {
            self.opening.known.insert(a.id.clone(), a.clone());
        }
        let entries = all.iter().map(|a| (Row::new(a.name.clone()).icon(Icon::Link), Action::OpenWith(Choice::System(a.id.clone())))).collect();
        self.ask_pictures(&all);
        self.open_menu(at, entries);
    }

    /// Pictures of applications not yet had, made on the worker.
    fn ask_pictures(&mut self, apps: &[openwith::App]) {
        for a in apps {
            if self.opening.pictures.contains_key(&a.id) {
                continue;
            }
            self.opening.pictures.insert(a.id.clone(), None);
            let app = a.clone();
            self.jobs.send(Box::new(move || Done::AppPicture(app.id.clone(), openwith::icon(&app, 64)))).ok();
        }
    }

    /// An application chosen from "Open with": remembered for the kind if asked, then used.
    pub(crate) fn chose_app(&mut self, choice: Choice) {
        if std::mem::take(&mut self.win.always_next) {
            if let Some((kind, words)) = self.win.open_kind.clone() {
                self.opening.always.set(&kind, choice.clone());
                self.opening.always.save();
                let name = self.opening.name_of(&choice);
                self.say(format!("{} now open with {name}.", crate::capitalised(&words)));
            }
        }
        let Some((_, _, all)) = self.to_open() else { return };
        self.open_with(choice, all);
    }

    pub(crate) fn forget_always(&mut self) {
        if let Some((kind, words)) = self.win.open_kind.clone() {
            if self.opening.always.forget(&kind) {
                self.opening.always.save();
                self.say(format!("{} open as they did before.", crate::capitalised(&words)));
            }
        }
    }
}

#[cfg(test)]
mod page_tests {
    use super::*;

    /// SpatiReel, as SpatiLoupe, is started with a remote's film as `remote:path`: what lets a
    /// program into the storage service is not on its command line.
    #[test]
    fn a_remotes_film_is_handed_over_by_its_place_not_its_address() {
        let film = Place::Remote("My Drive".into(), "Films/a b.mkv".into());
        assert_eq!(own_argument(&film), Some("My Drive:Films/a b.mkv".into()));
        assert_eq!(own_argument(&Place::Local("/home/me/a.mkv".into())), Some("/home/me/a.mkv".into()));
        assert_eq!(own_argument(&Place::Trash), None);
    }

    /// Only a player is given a remote's file by an address, in a playlist, and only what it plays:
    /// a browser or an editor, which takes addresses too, is given a fetched copy.
    #[test]
    fn a_remotes_film_goes_to_a_player_in_a_playlist_and_the_rest_is_fetched() {
        let app = |takes_playlists| openwith::App { id: "a".into(), name: "a".into(), system_default: false, takes_playlists };
        let of = |name: &str| Place::Remote("NAS".into(), format!("Things/{name}"));
        assert!(streams(&app(true), &of("a.mkv")) && streams(&app(true), &of("a.mp3")));
        assert!(!streams(&app(true), &of("a.pdf")) && !streams(&app(false), &of("a.mkv")));
    }

    #[test]
    fn a_fetched_file_is_let_go_of_a_while_after_it_was_last_used() {
        let dir = std::env::temp_dir().join(format!("spatishelf-fetched-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let papers = dir.join("Cloud/Papers");
        std::fs::create_dir_all(&papers).unwrap();
        std::fs::create_dir_all(dir.join("Cloud/Old")).unwrap();
        let (now, day) = (SystemTime::now(), Duration::from_secs(24 * 3600));
        let made = |path: PathBuf| {
            std::fs::write(&path, b"x").unwrap();
            // Last changed on the remote long ago, which says nothing of when it was fetched.
            let times = std::fs::FileTimes::new().set_modified(now - 900 * day).set_accessed(now - 900 * day);
            std::fs::File::options().write(true).open(&path).unwrap().set_times(times).unwrap();
            path
        };
        let (read, unread) = (made(papers.join("read.odt")), made(dir.join("Cloud/Old/unread.odt")));
        // A link out of it is not gone through.
        let outside = std::env::temp_dir().join(format!("spatishelf-fetched-outside-{}", std::process::id()));
        std::fs::create_dir_all(&outside).unwrap();
        let kept = made(outside.join("kept.odt"));
        std::os::unix::fs::symlink(&outside, papers.join("link")).unwrap();

        let_go_of_old(&dir, now + 6 * day);
        assert!(read.exists() && unread.exists());
        // One is read on the fifth day; on the eighth the other goes, and the folder it was alone in.
        std::fs::File::options().write(true).open(&read).unwrap().set_times(std::fs::FileTimes::new().set_accessed(now + 5 * day)).unwrap();
        let_go_of_old(&dir, now + 8 * day);
        assert!(read.exists() && !unread.exists() && !dir.join("Cloud/Old").exists());
        let_go_of_old(&dir, now + 13 * day);
        assert!(!dir.join("Cloud").exists() && kept.exists());
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_dir_all(&outside).unwrap();
    }

    #[test]
    fn a_page_kept_as_a_file_is_spatimesh_s_to_open() {
        for name in ["index.html", "Report.HTM", "a.b.xhtml", "saved.mhtml", "old.mht"] {
            assert!(is_page(name), "{name}");
            assert_eq!(own_for(Kind::of(name, false), name), ["spatimesh"], "{name}");
        }
        for name in ["html", "notes.md", "page.html.zip", "style.css", "data.xml"] {
            assert!(!is_page(name), "{name}");
            assert!(!own_for(Kind::of(name, false), name).contains(&"spatimesh"), "{name}");
        }
        // A folder that happens to be named like one is a folder.
        assert!(!own_for(Kind::Folder, "site.html").contains(&"spatimesh"));
        assert_eq!(own_name("spatimesh"), "SpatiMesh");
    }

    #[test]
    fn json_and_anim_are_opened_as_what_they_hold() {
        let dir = std::env::temp_dir().join(format!("spatishelf-kinds-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let place = |name: &str, bytes: &[u8]| {
            let path = dir.join(name);
            std::fs::write(&path, bytes).unwrap();
            Place::Local(path.to_string_lossy().into_owned())
        };
        let clip = br#"{"name":"wave","duration":1,"tracks":[{"name":"Hips.quaternion","times":[0,1],"values":[0,0,0,1,0,0,0,1],"type":"quaternion"}]}"#;
        let p = place("wave.json", clip);
        assert_eq!(kind_to_open(Kind::of("wave.json", false), "wave.json", &p), Kind::Motion);
        assert_eq!(own_for(Kind::Motion, "wave.json").len() <= 1, true);
        let p = place("package.json", br#"{"name": "x", "version": "1.0.0", "dependencies": {}}"#);
        assert_eq!(kind_to_open(Kind::Code, "package.json", &p), Kind::Code);
        let p = place("loader.json", br#"{"v":"5.7.4","fr":30,"ip":0,"op":90,"w":512,"h":512,"layers":[]}"#);
        assert_eq!(kind_to_open(Kind::Code, "loader.json", &p), Kind::Code, "Lottie stays JSON");
        let p = place("walk.anim", b"%YAML 1.1\n--- !u!74 &7400000\nAnimationClip:\n");
        assert_eq!(kind_to_open(Kind::of("walk.anim", false), "walk.anim", &p), Kind::Other, "Unity's .anim is not SpatiLoupe's");
        let mut sl = vec![1, 0, 0, 0];
        sl.extend([0u8; 40]);
        let p = place("dance.anim", &sl);
        assert_eq!(kind_to_open(Kind::of("dance.anim", false), "dance.anim", &p), Kind::Motion);
        assert_eq!(Kind::of("run.BVH", false), Kind::Motion);
        // NumPy's arrays, Python's pickles: by what they hold (tools/motion_samples.py made these).
        let p = place("walk_poses.npz", include_bytes!("../../spatiand-voice/src/arrays/data/amass.npz"));
        assert_eq!(kind_to_open(Kind::of("walk_poses.npz", false), "walk_poses.npz", &p), Kind::Motion);
        let p = place("dance.pkl", include_bytes!("../../spatiand-voice/src/arrays/data/aist-p4.pkl"));
        assert_eq!(kind_to_open(Kind::of("dance.pkl", false), "dance.pkl", &p), Kind::Motion);
        let p = place("evil.pkl", include_bytes!("../../spatiand-voice/src/arrays/data/evil.pkl"));
        assert_eq!(kind_to_open(Kind::of("evil.pkl", false), "evil.pkl", &p), Kind::Other, "a pickle that would run code is no motion");
        let mut npy = b"\x93NUMPY\x01\x00".to_vec();
        let header = format!("{:<117}\n", "{'descr': '<f8', 'fortran_order': False, 'shape': (64, 64), }");
        npy.extend((header.len() as u16).to_le_bytes());
        npy.extend(header.as_bytes());
        npy.extend([0u8; 64 * 64 * 8]);
        let p = place("image.npy", &npy);
        assert_eq!(kind_to_open(Kind::of("image.npy", false), "image.npy", &p), Kind::Other);
        // FBX: a motion when it moves, a model when it does not.
        let p = place("walk.fbx", include_bytes!("../../spatiand-figure/src/data/walk.fbx"));
        assert_eq!(kind_to_open(Kind::of("walk.fbx", false), "walk.fbx", &p), Kind::Motion);
        let p = place("box.fbx", include_bytes!("../../spatiand-figure/src/data/box.fbx"));
        assert_eq!(kind_to_open(Kind::of("box.fbx", false), "box.fbx", &p), Kind::Model);
        // Unity's clip of a body: a motion.
        let p = place("run.anim", include_bytes!("../../spatiand-voice/src/arrays/data/humanoid.anim"));
        assert_eq!(kind_to_open(Kind::of("run.anim", false), "run.anim", &p), Kind::Motion);
        // A remote's stays what its name says: nothing of it is fetched to tell.
        assert_eq!(kind_to_open(Kind::Code, "wave.json", &Place::Remote("r".into(), "wave.json".into())), Kind::Code);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
