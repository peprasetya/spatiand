//! The folders SpatiPal keeps an eye on, watched rather than looked at on a timer: its own in the
//! shared folder (the reminders another machine may have set or said) and the folders of the
//! pal's files (edited here, or brought from another machine). A change wakes the window's
//! thread, which reads what it needs again (the owner, 2026-12-08: checks on events, nothing
//! run in the background on a timer).
//!
//! One mechanism on every system, the `notify` crate's, as SpatiShelf's folders: inotify on Linux
//! and Android, FSEvents on the Mac. Each folder by itself, not what is inside it: the chats, in
//! a folder of their own below, are not watched. A file only read is no change (inotify says
//! when one is opened): reading the reminders must not wake the window to read them again.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use notify::{EventKind, RecursiveMode, Watcher};

pub struct Folders {
    watcher: Option<notify::RecommendedWatcher>,
    watched: Vec<PathBuf>,
    changed: Arc<AtomicBool>,
}

impl Folders {
    /// Watching nothing yet; `wake` is called on the watcher's thread when a folder changes.
    pub fn new(wake: impl Fn() + Send + 'static) -> Folders {
        let changed = Arc::new(AtomicBool::new(false));
        let flag = changed.clone();
        let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            let Ok(event) = event else { return };
            if matches!(event.kind, EventKind::Access(_)) {
                return;
            }
            flag.store(true, Ordering::Relaxed);
            wake();
        });
        let watcher = match watcher {
            Ok(w) => Some(w),
            Err(e) => {
                log::warn!("watch: the folders cannot be watched ({e}): reminders set elsewhere are seen when the window opens or a turn ends");
                None
            }
        };
        Folders { watcher, watched: Vec::new(), changed }
    }

    /// Watch these folders, and no others.
    pub fn watch_only(&mut self, mut folders: Vec<PathBuf>) {
        folders.sort();
        folders.dedup();
        let Some(watcher) = self.watcher.as_mut() else { return };
        for gone in self.watched.iter().filter(|w| !folders.contains(w)) {
            let _ = watcher.unwatch(gone);
        }
        let mut now = Vec::new();
        for folder in folders {
            if self.watched.contains(&folder) || watcher.watch(&folder, RecursiveMode::NonRecursive).is_ok() {
                now.push(folder);
            }
        }
        self.watched = now;
    }

    /// Whether anything watched has changed since this was last asked.
    pub fn changed(&self) -> bool {
        self.changed.swap(false, Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_file_written_wakes_and_one_read_does_not() {
        let dir = std::env::temp_dir().join(format!("spatipal-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("below")).unwrap();
        std::fs::write(dir.join("reminders.json"), b"[]").unwrap();
        let (woke, woken) = std::sync::mpsc::channel();
        let mut folders = Folders::new(move || {
            let _ = woke.send(());
        });
        folders.watch_only(vec![dir.clone()]);
        // FSEvents also tells what was made in the folder just before the watch began (seen on
        // the Mac, 2026-12-09: the folder, the one below and the file, created a moment before):
        // let that pass first. inotify tells nothing of it.
        while woken.recv_timeout(Duration::from_millis(700)).is_ok() {}
        let _ = folders.changed();
        // Read, and written in the folder below: nothing.
        let _ = std::fs::read(dir.join("reminders.json")).unwrap();
        std::fs::write(dir.join("below").join("chat.json"), b"{}").unwrap();
        assert!(woken.recv_timeout(Duration::from_millis(500)).is_err(), "woken by a read or by the folder below");
        assert!(!folders.changed());
        // Written: woken, and changed once.
        std::fs::write(dir.join("reminders.json"), b"[{}]").unwrap();
        woken.recv_timeout(Duration::from_secs(5)).expect("woken");
        assert!(folders.changed() && !folders.changed());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
