//! What wakes [`crate::App::wait`] besides the room: a [`Waker`] that any thread holds, and the
//! files whose change is an event of the room's look or of the AI settings.
//!
//! An application sleeps in `wait` until something happens (the owner, 2026-12-08: "I just do not
//! like something run in background ... could it just check event based?"). Before, `wait` never
//! slept longer than a second, to read the look and the AI settings again, and every application
//! woke once a second for the life of its process. Now nothing in `wait` is on a timer: a worker
//! thread that has sent its answer on a channel wakes the loop with its `Waker`, and a change of
//! the files that the look and the AI settings are read from is told by the system's own file
//! events (the `notify` crate: inotify on Linux and Android, FSEvents on the Mac), which wake the
//! loop the same way.

use std::os::fd::{AsRawFd, OwnedFd};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

/// Something to wake an application's [`crate::App::wait`] with, from any thread: a byte down a
/// pipe that `wait` watches. Cloned freely and sent to worker threads, which call
/// [`Waker::wake`] after sending their answer on their channel; the loop then looks at the
/// channel. Waking a loop that is not asleep is harmless: its next `wait` returns at once, with
/// nothing, and the loop goes round once more.
#[derive(Clone, Debug)]
pub struct Waker(Arc<OwnedFd>);

impl Waker {
    pub fn wake(&self) {
        // A full pipe is a loop that has many wakes waiting already: one more adds nothing.
        // SAFETY: the pipe's own end, written one byte from a buffer of one.
        unsafe { libc::write(self.0.as_raw_fd(), [1u8].as_ptr().cast(), 1) };
    }
}

/// The end of the pipe that [`crate::App::wait`] watches, read empty after each wake.
pub(crate) struct Woken(OwnedFd);

impl Woken {
    pub(crate) fn fd(&self) -> i32 {
        self.0.as_raw_fd()
    }

    /// Whether it was woken since this was last asked; what was written is read away.
    pub(crate) fn drain(&self) -> bool {
        let mut woken = false;
        let mut buffer = [0u8; 64];
        // SAFETY: the pipe's own end, read into a buffer of its size; it never blocks.
        while unsafe { libc::read(self.fd(), buffer.as_mut_ptr().cast(), buffer.len()) } > 0 {
            woken = true;
        }
        woken
    }
}

/// A waker and the end it wakes: a pipe, both ends closed on exec and neither ever blocking.
pub(crate) fn pair() -> Result<(Waker, Woken), String> {
    let (read, write) = crate::wire::pipe().ok_or_else(|| format!("no pipe to wake the application with: {}", std::io::Error::last_os_error()))?;
    for fd in [read.as_raw_fd(), write.as_raw_fd()] {
        // SAFETY: the pipe's ends just made, only their flags changed.
        unsafe { libc::fcntl(fd, libc::F_SETFL, libc::fcntl(fd, libc::F_GETFL) | libc::O_NONBLOCK) };
    }
    Ok((Waker(Arc::new(write)), Woken(read)))
}

/// The first application's waker in this process, for what is said without an `App` at hand:
/// [`crate::clipboard::copy`] from a worker thread is sent to the room at the next `wait`, which
/// it wakes.
static FIRST: OnceLock<Waker> = OnceLock::new();

pub(crate) fn set_first(waker: &Waker) {
    let _ = FIRST.set(waker.clone());
}

pub(crate) fn wake_first() {
    if let Some(waker) = FIRST.get() {
        waker.wake();
    }
}

/// Files whose change is an event for the application: the look's (Spatiand's prefs.toml, the
/// desktop's colour scheme) and the AI settings'. Each one's folder is watched, not the file,
/// since a file is saved by writing another and renaming it over the first, which a watch on the
/// file itself would lose; an event in the folder for any other file is let pass without waking
/// the application. Only the folder itself, not the folders in it.
pub(crate) struct Watched {
    watcher: Option<notify::RecommendedWatcher>,
    changed: Arc<AtomicBool>,
}

impl Watched {
    /// Watch `files`, waking `waker` when one of them is written, made, renamed or removed.
    pub(crate) fn new(files: Vec<PathBuf>, waker: Waker) -> Watched {
        use notify::Watcher;
        let changed = Arc::new(AtomicBool::new(false));
        let flag = changed.clone();
        let names: Vec<std::ffi::OsString> = files.iter().filter_map(|f| f.file_name().map(|n| n.to_os_string())).collect();
        // Told of changes only, not of files and folders opened and closed in the folder -- the
        // shared one, read and listed every few seconds by the room and the host -- each of which
        // woke the watcher's thread for nothing, some 55 times in ten idle seconds of SpatiPal's
        // (the review of 2026-12-22).
        let config = notify::Config::default().with_event_kinds(notify::EventKindMask::CORE);
        let watcher = notify::RecommendedWatcher::new(move |event: notify::Result<notify::Event>| {
            // An error -- events lost, the folder gone -- is taken as a change: looked at again.
            let ours = match &event {
                Ok(event) if matches!(event.kind, notify::EventKind::Access(_)) => false,
                // An event with no path is the watch saying it lost track ("rescan"): looked at.
                // So is one that says so with a path, which FSEvents gives as an ancestor's.
                Ok(event) => event.need_rescan() || event.paths.is_empty() || event.paths.iter().any(|p| p.file_name().is_some_and(|n| names.iter().any(|m| m == n))),
                Err(_) => true,
            };
            if ours {
                flag.store(true, Ordering::Relaxed);
                waker.wake();
            }
        }, config);
        let mut watcher = match watcher {
            Ok(watcher) => watcher,
            Err(e) => {
                log::warn!("the look and the AI settings cannot be watched ({e}): they are looked at once a second instead");
                return Watched { watcher: None, changed };
            }
        };
        let mut folders: Vec<PathBuf> = files.iter().filter_map(|f| f.parent().map(|p| p.to_path_buf())).collect();
        folders.sort();
        folders.dedup();
        for folder in folders {
            // A folder that is not there (no desktop's settings on the Beam Pro) has nothing in it
            // to change: the platform's word is its default until the application is started again.
            if let Err(e) = watcher.watch(&folder, notify::RecursiveMode::NonRecursive) {
                log::debug!("{}: not watched: {e}", folder.display());
            }
        }
        Watched { watcher: Some(watcher), changed }
    }

    /// Whether the files are watched: where they cannot be (the system's watches all taken), the
    /// application looks at them once a second, as all did before.
    pub(crate) fn watching(&self) -> bool {
        self.watcher.is_some()
    }

    /// Whether one of the files has changed since this was last asked.
    pub(crate) fn changed(&self) -> bool {
        self.changed.swap(false, Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// Whether the woken end becomes readable within `within`: poll, as `wait` does.
    fn woken_within(woken: &Woken, within: Duration) -> bool {
        let mut fd = libc::pollfd { fd: woken.fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one pollfd, the pipe's own end.
        let ready = unsafe { libc::poll(&mut fd, 1, within.as_millis() as i32) };
        ready > 0 && woken.drain()
    }

    #[test]
    fn a_wake_from_another_thread_ends_a_wait_with_no_timeout() {
        let (waker, woken) = pair().unwrap();
        // A connection that says nothing, as a room with nothing to say, and the waker's end:
        // what `wire::pump` sleeps on, with no timeout.
        let (room, _quiet) = std::os::unix::net::UnixStream::pair().unwrap();
        let started = Instant::now();
        let thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            waker.wake();
            waker.wake();
        });
        let mut fds = [libc::pollfd { fd: room.as_raw_fd(), events: libc::POLLIN, revents: 0 }, libc::pollfd { fd: woken.fd(), events: libc::POLLIN, revents: 0 }];
        // SAFETY: two pollfds, both this test's.
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
        assert_eq!(ready, 1, "only the waker's end");
        assert!(started.elapsed() >= Duration::from_millis(100), "woken before the wake");
        thread.join().unwrap();
        // Two wakes, one round of the loop; then nothing waits.
        assert!(woken.drain());
        assert!(!woken.drain());
    }

    /// None of the SDK's pipes is a started program's too: the waker's, and the one that a
    /// clipboard, a drop and the assistant's answer are read from.
    #[test]
    fn a_program_started_inherits_no_pipe() {
        let (waker, woken) = pair().unwrap();
        let (read, write) = crate::wire::pipe().unwrap();
        for fd in [waker.0.as_raw_fd(), woken.fd(), read.as_raw_fd(), write.as_raw_fd()] {
            // SAFETY: a descriptor of this test's, only asked about.
            assert_ne!(unsafe { libc::fcntl(fd, libc::F_GETFD) } & libc::FD_CLOEXEC, 0);
        }
        // A program running on does not hold the pipe open: its reader sees the end at once.
        let mut child = std::process::Command::new("sleep").arg("20").spawn().unwrap();
        drop(write);
        let mut end = libc::pollfd { fd: read.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one pollfd, this test's.
        let ready = unsafe { libc::poll(&mut end, 1, 5000) };
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(ready, 1, "a program that was started holds the pipe");
    }

    #[test]
    fn a_settings_file_written_wakes_and_another_file_does_not() {
        let dir = std::env::temp_dir().join(format!("spatiand-app-wake-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("spatiand/apps")).unwrap();
        std::fs::write(dir.join("spatiand/prefs.toml"), "look = \"dark\"\n").unwrap();
        let (waker, woken) = pair().unwrap();
        let files = vec![dir.join("spatiand/prefs.toml"), dir.join("kdeglobals"), dir.join("spatiand/apps/ai.json")];
        let watched = Watched::new(files, waker);
        assert!(watched.watching());
        // FSEvents tells what was made just before the watch began (SpatiPal's watch test, on the
        // Mac): let that pass first. inotify tells nothing of it.
        while woken_within(&woken, Duration::from_millis(700)) {}
        let _ = watched.changed();
        // Another file in a watched folder, a file read, a file in a folder below: no wake.
        std::fs::write(dir.join("plasmashellrc"), "x").unwrap();
        let _ = std::fs::read(dir.join("spatiand/prefs.toml")).unwrap();
        std::fs::write(dir.join("spatiand/apps/remotes.json"), "{}").unwrap();
        assert!(!woken_within(&woken, Duration::from_millis(500)), "woken by a file that is not the look's");
        assert!(!watched.changed());
        // The look chosen in the settings: woken, and changed once.
        std::fs::write(dir.join("spatiand/prefs.toml"), "look = \"light\"\n").unwrap();
        assert!(woken_within(&woken, Duration::from_secs(5)), "prefs.toml written, no wake");
        assert!(watched.changed() && !watched.changed());
        // The desktop's scheme saved as KDE saves it: another file renamed over it.
        std::fs::write(dir.join("kdeglobals.new"), "ColorScheme=BreezeLight\n").unwrap();
        while woken_within(&woken, Duration::from_millis(300)) {}
        let _ = watched.changed();
        std::fs::rename(dir.join("kdeglobals.new"), dir.join("kdeglobals")).unwrap();
        assert!(woken_within(&woken, Duration::from_secs(5)), "kdeglobals renamed into place, no wake");
        assert!(watched.changed());
        // The AI settings kept by the room's card, in the shared folder.
        spatiand_ai::AiSettings::default().save(&dir.join("spatiand/apps")).unwrap();
        assert!(woken_within(&woken, Duration::from_secs(5)), "ai.json written, no wake");
        assert!(watched.changed());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
