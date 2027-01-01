//! The shared folder watched, once for a process: what changes in it is told by the system
//! (`notify`: inotify on Linux and Android, FSEvents on the Mac), never looked for on a timer.
//!
//! Two read it whatever happened before: the roster, every two seconds in each program that keeps
//! it ([`crate::roster::Roster::watch`]), and the settings' sync, which listed the whole folder each
//! time a link asked what had changed (every second in the host, every three in the room;
//! [`crate::Sync::changed`]). With nothing changing, that was some ten wakes a second of the room's
//! and the host's roster threads, forty listings of every folder in thirty seconds, and reads that
//! woke other programs' watchers (the rig's `wakes`, 2026-12-24). Now the roster is read when its
//! folder changes, and a sync lists the folder again only after a change in it.
//!
//! **One watch for the process** (for each folder), made when first asked for and kept: a room makes
//! a new roster watch each time it takes its hosts again (on the phone and the Mac, each time the
//! glasses come) and a settings' sync for each session, and a watcher each would take one of the
//! system's watches (inotify's instances, 128 for a user on Linux and Android). Only changes are
//! asked for (`EventKindMask::CORE`: made, removed, written, renamed, its details changed), never a
//! file opened or read. A watch that has lost track -- events lost, the folder itself removed or
//! moved away -- says so ([`Watched::lost`]) and is made again by the next to ask.
//!
//! **A folder made in it is watched only after the system has told of it** (inotify has a watch for each folder), and
//! what was put in it before that is told by nobody: a host's `assistant` folder, say, made as it starts. So when there
//! is one, and once it is watched, everything is to be looked at ([`Folders`]).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

/// How long a change of the roster is given to be whole -- a file written beside and renamed over,
/// several entries brought by one sync -- before it is read: until this has gone by with nothing
/// more, and never more than [`SETTLED_MOST`] after the first.
const SETTLED: Duration = Duration::from_millis(150);
const SETTLED_MOST: Duration = Duration::from_secs(1);

#[derive(Default)]
struct Counts {
    /// Changes anywhere in the folder, counted.
    any: AtomicU64,
    /// Changes in the roster's folder (`roster/`), or of it, counted; told to those waiting.
    roster: Mutex<u64>,
    roster_changed: Condvar,
    /// What went while it was watched, by its path in the folder, and when it was told of that.
    went: Mutex<BTreeMap<PathBuf, u64>>,
    /// Nothing more is told by this watch.
    lost: AtomicBool,
}

impl Counts {
    fn roster_changed(&self) {
        *self.roster.lock().unwrap() += 1;
        self.roster_changed.notify_all();
    }

    /// Something was told of `path` (`rel` in the folder): it is gone now, or is there.
    fn went_or_came(&self, path: &Path, rel: &Path) {
        if rel.file_name().is_some_and(|name| crate::ignored(&name.to_string_lossy())) {
            return;
        }
        let mut went = self.went.lock().unwrap();
        match std::fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                went.insert(rel.to_path_buf(), crate::now_ms());
            }
            // (A folder that is there again may be another: what went with the last one and is not in it went then.)
            Ok(meta) if meta.is_dir() => {}
            _ => {
                went.remove(rel);
            }
        }
    }

    fn lose(&self) {
        self.lost.store(true, Ordering::SeqCst);
        self.any.fetch_add(1, Ordering::SeqCst);
        self.roster_changed();
    }
}

/// A folder watched, and what has changed in it.
pub(crate) struct Watched {
    counts: Arc<Counts>,
    /// (None in the tests that tell it themselves what changed.)
    _watcher: Option<Arc<Mutex<notify::RecommendedWatcher>>>,
}

/// New folders in one that is watched: the thread that sees to them sleeps until there is one, and ends with the watch.
struct Folders {
    watcher: Weak<Mutex<notify::RecommendedWatcher>>,
    folder: PathBuf,
    counts: Arc<Counts>,
}

impl Folders {
    fn runs(self, new: Receiver<()>) {
        use notify::Watcher;
        while new.recv().is_ok() {
            while new.try_recv().is_ok() {}
            let Some(watcher) = self.watcher.upgrade() else { return };
            // Asked for again, it answers once it has watched each new one it was told of, and any that it was not.
            // (Where that fails the folder itself has gone, which it says by itself.)
            let _ = watcher.lock().unwrap().watch(&self.folder, notify::RecursiveMode::Recursive);
            self.counts.any.fetch_add(1, Ordering::SeqCst);
            self.counts.roster_changed();
            tell(&self.folder, Change::Any);
        }
    }
}

/// Whether each folder in the one that is watched has a watch of its own, which a new one gets only a moment after it is there
/// ([`Folders`]): inotify's do. FSEvents tells of whatever is in the folder by the one.
const EACH_FOLDER_HAS_ITS_OWN: bool = cfg!(any(target_os = "linux", target_os = "android"));

/// Whether this tells of a new folder where each has a watch of its own.
fn is_a_new_folder(event: &notify::Event) -> bool {
    use notify::event::{CreateKind, ModifyKind, RenameMode};
    EACH_FOLDER_HAS_ITS_OWN
        && match event.kind {
            notify::EventKind::Create(CreateKind::Folder) => true,
            notify::EventKind::Modify(ModifyKind::Name(RenameMode::To)) => event.paths.iter().any(|path| path.is_dir()),
            _ => false,
        }
}

impl Watched {
    /// One that is told what changed by the test: `path`, in the folder at `root`.
    #[cfg(test)]
    pub(crate) fn told_by_hand() -> Watched {
        Watched { counts: Arc::default(), _watcher: None }
    }

    #[cfg(test)]
    pub(crate) fn tell(&self, root: &Path, rel: &Path) {
        self.counts.went_or_came(&root.join(rel), rel);
        self.counts.any.fetch_add(1, Ordering::SeqCst);
    }

    /// How many changes there have been anywhere in the folder: when it is what it was, nothing
    /// in the folder has changed since.
    pub(crate) fn changes(&self) -> u64 {
        self.counts.any.load(Ordering::SeqCst)
    }

    /// When this file went, or the folder that it was in, if that was while it was watched.
    pub(crate) fn went(&self, path: &Path) -> Option<u64> {
        let went = self.counts.went.lock().unwrap();
        path.ancestors().find_map(|gone| went.get(gone).copied())
    }

    /// How many changes there have been in the roster's folder.
    pub(crate) fn roster_changes(&self) -> u64 {
        *self.counts.roster.lock().unwrap()
    }

    /// Until the roster's folder has changed since its count was `seen`, and then until the change
    /// has settled; at once if this watch has lost track.
    pub(crate) fn wait_for_roster(&self, seen: u64) {
        let mut count = self.counts.roster_changed.wait_while(self.counts.roster.lock().unwrap(), |count| *count == seen).unwrap();
        let first = Instant::now();
        loop {
            let at = *count;
            let left = SETTLED_MOST.saturating_sub(first.elapsed()).min(SETTLED);
            if left.is_zero() || self.lost() {
                return;
            }
            count = self.counts.roster_changed.wait_timeout_while(count, left, |count| *count == at).unwrap().0;
            if *count == at {
                return;
            }
        }
    }

    /// Whether this watch has lost track: whoever uses it asks for the folder again ([`shared`]).
    pub(crate) fn lost(&self) -> bool {
        self.counts.lost.load(Ordering::SeqCst)
    }
}

/// What is told of a change ([`on_change`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change<'a> {
    /// Of this, by its path in the folder.
    Of(&'a Path),
    /// Of what, is not known: the watch lost track, or a folder was made and something may have been put in it
    /// before that was watched. Everything is to be looked at.
    Any,
    /// The folder is watched, which it was not until now: for the first time, or again. Everything is to be looked at.
    Watched,
}

type Hears = dyn Fn(Change) + Send + Sync;

/// Everybody who is told, each by its number, with the folder it asked for.
static HEARERS: Mutex<Vec<(u64, PathBuf, Arc<Hears>)>> = Mutex::new(Vec::new());

/// Whoever asked is told for as long as this is there ([`on_change`]).
pub struct Heard(u64);

impl Drop for Heard {
    fn drop(&mut self) {
        HEARERS.lock().unwrap().retain(|(number, ..)| *number != self.0);
    }
}

/// **Be told of each change in this folder**, on the watch's own thread. By the one watch that this program has for its settings' sync and its roster, so
/// that it costs none of the system's more; where there can be none yet, from when there is (the roster's thread asks).
pub fn on_change(folder: &Path, heard: impl Fn(Change) + Send + Sync + 'static) -> Heard {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    HEARERS.lock().unwrap().push((number, folder.to_path_buf(), Arc::new(heard)));
    shared(folder);
    Heard(number)
}

/// Whether changes in this folder are told now ([`on_change`]): it is watched, or could be from this moment on.
pub fn is_watched(folder: &Path) -> bool {
    shared(folder).is_some()
}

fn tell(folder: &Path, what: Change) {
    // (Not called under the lock: who is told may ask for something here.)
    let theirs: Vec<Arc<Hears>> = HEARERS.lock().unwrap().iter().filter(|(_, f, _)| f == folder).map(|(.., heard)| heard.clone()).collect();
    for heard in theirs {
        heard(what);
    }
}

/// The folder `folder` watched for this process, made if it is not yet or if the one there was has
/// lost track. `None` where it cannot be watched -- it is not there, or the system's watches are all
/// taken: said once in the log --, and then whoever asked looks for themselves, as before, and asks
/// again the next time.
pub(crate) fn shared(folder: &Path) -> Option<Arc<Watched>> {
    static ALL: Mutex<Vec<(PathBuf, Arc<Watched>)>> = Mutex::new(Vec::new());
    let mut all = ALL.lock().unwrap();
    all.retain(|(_, watched)| !watched.lost());
    if let Some((_, watched)) = all.iter().find(|(f, _)| f == folder) {
        return Some(watched.clone());
    }
    let watched = Arc::new(watch(folder)?);
    all.push((folder.to_path_buf(), watched.clone()));
    drop(all);
    tell(folder, Change::Watched);
    Some(watched)
}

fn watch(folder: &Path) -> Option<Watched> {
    use notify::Watcher;
    let counts = Arc::new(Counts::default());
    // By the path as given and as the system has it (FSEvents tells the real one).
    let roots: Vec<PathBuf> = [Some(folder.to_path_buf()), std::fs::canonicalize(folder).ok()].into_iter().flatten().collect();
    let rosters: Vec<PathBuf> = roots.iter().map(|r| r.join("roster")).collect();
    let told = counts.clone();
    let of = folder.to_path_buf();
    let (makes, new) = std::sync::mpsc::channel();
    let config = notify::Config::default().with_event_kinds(notify::EventKindMask::CORE);
    let watcher = notify::RecommendedWatcher::new(
        move |event: notify::Result<notify::Event>| match &event {
            // The watch saying it lost track of what changed ("rescan": events dropped; FSEvents
            // names an ancestor of the folder, inotify nothing): everything is looked at again.
            Ok(event) if event.need_rescan() || event.paths.is_empty() => {
                told.went.lock().unwrap().clear();
                told.any.fetch_add(1, Ordering::SeqCst);
                told.roster_changed();
                tell(&of, Change::Any);
            }
            Ok(event) => {
                // The folder itself removed or moved away: nothing more will be told of it.
                let gone = matches!(event.kind, notify::EventKind::Remove(_) | notify::EventKind::Modify(notify::event::ModifyKind::Name(_)));
                if gone && event.paths.iter().any(|p| roots.contains(p)) {
                    told.lose();
                    tell(&of, Change::Any);
                    return;
                }
                // (Before it is counted: whoever looks because of the count finds when it went.)
                if !matches!(event.kind, notify::EventKind::Access(_)) {
                    for path in &event.paths {
                        if let Some(rel) = roots.iter().find_map(|root| path.strip_prefix(root).ok()) {
                            told.went_or_came(path, rel);
                        }
                    }
                }
                told.any.fetch_add(1, Ordering::SeqCst);
                if event.paths.iter().any(|p| rosters.iter().any(|r| p.starts_with(r))) {
                    told.roster_changed();
                }
                // (A file only opened or closed is none; it is not asked for, and one told anyway is let go.)
                if !matches!(event.kind, notify::EventKind::Access(_)) {
                    for path in &event.paths {
                        tell(&of, roots.iter().find_map(|root| path.strip_prefix(root).ok()).map_or(Change::Any, Change::Of));
                    }
                }
                if is_a_new_folder(event) {
                    let _ = makes.send(());
                }
            }
            // Events lost, or the watch broken: made again by the next to ask.
            Err(_) => {
                told.lose();
                tell(&of, Change::Any);
            }
        },
        config,
    )
    .and_then(|mut watcher| watcher.watch(folder, notify::RecursiveMode::Recursive).map(|()| watcher));
    match watcher {
        Ok(watcher) => {
            let watcher = Arc::new(Mutex::new(watcher));
            let folders = Folders { watcher: Arc::downgrade(&watcher), folder: folder.to_path_buf(), counts: counts.clone() };
            if let Err(e) = std::thread::Builder::new().name("new-folders".into()).spawn(move || folders.runs(new)) {
                log::warn!("settings: no thread for {}'s new folders ({e}): what is put in one as it is made may go unheard", folder.display());
            }
            Some(Watched { counts, _watcher: Some(watcher) })
        }
        Err(e) => {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| log::warn!("settings: {} cannot be watched ({e}): the roster is read every two seconds and the folder listed whenever a link asks, until it can be", folder.display()));
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder that is made, or lost track of, is no sign that there is a watch where there was none: the host has its
    /// portal ask the system's bus everything again for that one.
    #[test]
    fn only_a_folder_that_was_not_watched_is_told_of_as_watched() {
        let dir = std::env::temp_dir().join(format!("spatiand-watched-again-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (says, told) = std::sync::mpsc::channel();
        let _heard = on_change(&dir, move |what| {
            let _ = says.send(match what {
                Change::Of(path) => path.display().to_string(),
                other => format!("{other:?}"),
            });
        });
        let until = |last: &str| {
            let mut all = Vec::new();
            while all.last().is_none_or(|one| one != last) {
                all.push(told.recv_timeout(Duration::from_secs(10)).unwrap_or_else(|_| panic!("no {last} after {all:?}")));
            }
            all
        };
        // (What else is told, how often and in what order, is the system's.)
        until("Watched");
        std::fs::create_dir(dir.join("profile")).unwrap();
        // It is told of by its name; and then, where it is watched by itself from then on, as anything.
        let made = until(if EACH_FOLDER_HAS_ITS_OWN { "Any" } else { "profile" });
        assert!(made.contains(&"profile".to_string()) && !made.contains(&"Watched".to_string()), "{made:?}");
        // One that has gone, and is there again: from when somebody asks. (Until then all that is still told of the folder that was made
        // has come, too.)
        std::fs::remove_dir_all(&dir).unwrap();
        let gone = until("Any");
        assert!(!gone.contains(&"Watched".to_string()), "{gone:?}");
        std::fs::create_dir_all(&dir).unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        while !told.try_iter().any(|one| one == "Watched") {
            assert!(Instant::now() < end, "watched again, and nobody was told");
            is_watched(&dir);
            std::thread::sleep(Duration::from_millis(5));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Whoever looks when told finds what is there, also in a folder that was made just before: some of those were told to nobody.
    #[test]
    fn what_is_put_in_a_folder_as_it_is_made_is_heard_of() {
        let dir = std::env::temp_dir().join(format!("spatiand-new-folders-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (says, told) = std::sync::mpsc::channel();
        let _heard = on_change(&dir, move |_| {
            let _ = says.send(());
        });
        for n in 0..100 {
            let folder = dir.join(n.to_string());
            std::fs::create_dir(&folder).unwrap();
            // Some of them a little later: the watch comes at any moment of it.
            std::thread::sleep(Duration::from_micros(n % 20 * 10));
            let file = folder.join("reminders.json");
            // It is looked at now, and from here on only when something is told.
            while told.try_recv().is_ok() {}
            std::fs::write(&file, "[]").unwrap();
            let end = Instant::now() + Duration::from_secs(5);
            while told.recv_timeout(end.saturating_duration_since(Instant::now())).map(|()| !file.exists()).unwrap_or_else(|_| panic!("the file in folder {n} was told to nobody")) {}
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
