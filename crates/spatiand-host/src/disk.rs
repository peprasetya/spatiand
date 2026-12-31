//! **What this host has on its disk and shares with others, on a thread of its own**: the settings that all the owner's
//! machines have (`spatiand_sync`), whom it trusts, the applications it offers and its own settings. The home may be on a
//! server far away, or on a disk that sleeps: the main loop, with every window's pictures and input, waits for none of it.
//! It says what is to be read or written ([`Disk`]), and what comes of that comes back as something that happened
//! ([`Found`], with which it is woken).
//!
//! It read and wrote all of this itself, at each word of the session about the settings and each time that they had
//! changed, and waited too wherever a side link had the settings just then (`spatipal_host`: one `Sync` for them all).
//!
//! **Nothing of the settings is said to a session whose device is off the owner's list, nor taken from it.** The list on
//! the disk is asked, as the side links ask it: a removal is there before the new key it is made with, and before this host
//! has heard of either and hangs up. Until then the session was told the key, as of any other change.
//!
//! The thread sleeps until it is asked, or the system tells of a change (`kept`, `spatiand_sync::on_change`).

use std::collections::VecDeque;
use std::fs::File;
use std::io;
use std::os::fd::{AsFd, AsRawFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use spatiand_host_catalog::Settings;
use spatiand_stream::link::Held;
use spatiand_stream::{Catalog, ConfigSync, Fingerprint};
use spatiand_sync::roster::Roster;

use crate::kept::Files;
use crate::pair::Paired;
use crate::wake;

/// How often at most a session is told what has changed in the settings: a sync of another device's writes many files.
const SETTINGS_EVERY: Duration = Duration::from_secs(1);

enum Ask {
    /// Any of it may be another than was read, for all that is known.
    Look,
    /// The session of this number, which is this device's, says this of the settings, and keeps them from its first word on.
    /// (It waits until it is dealt with: no more is read of the session than may.)
    Said((u64, Fingerprint), ConfigSync, Held),
    /// The session that kept them has gone, or another has come: it does not send the rest of a file that was arriving.
    Left,
    /// These are trusted now; one who has just been paired goes on the list of the owner's devices too.
    Trusts(Paired, Option<Fingerprint>),
}

/// What came of it.
pub enum Found {
    /// Whom the list on the disk has, which was written by another program, or by this one.
    Paired(Paired),
    Catalog(Catalog),
    Settings(Settings),
    /// Who has just been paired is on the list of the owner's devices from this time on, or could not be put there.
    Listed(Fingerprint, Option<u64>),
    /// This is for the session of this number, if it is here yet.
    Say(u64, ConfigSync),
}

/// The files that are only this host's, as they were when it read them last.
#[derive(Clone)]
pub struct Own {
    pub paired: PathBuf,
    pub catalog: PathBuf,
    pub settings: PathBuf,
    pub seen: [Option<SystemTime>; 3],
    /// Nothing is offered, whatever the catalogue says.
    pub no_applications: bool,
}

impl Own {
    fn paths(&self) -> [&PathBuf; 3] {
        [&self.paired, &self.catalog, &self.settings]
    }
}

/// The main loop's end of it.
pub struct Disk {
    asks: Option<Sender<Ask>>,
    bell: Arc<File>,
    found: Receiver<(u64, Found)>,
    /// How many times it was asked to write down who is trusted.
    writes: u64,
    ends: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// The settings' watch, for as long as this is there.
    _told: spatiand_sync::Heard,
}

impl Disk {
    /// From here on it is told what changes; and what has since `own` was read is found at once. `all` are the settings
    /// that all the owner's machines have, in the folder `shared`.
    pub fn new(own: Own, all: Arc<Mutex<spatiand_sync::Sync>>, shared: &Path) -> io::Result<Disk> {
        let bell = Arc::new(wake::a_bell()?);
        let (asks, asked) = std::sync::mpsc::channel();
        let (says, found) = std::sync::mpsc::channel();
        let (ends, changed) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let told = spatiand_sync::on_change(shared, {
            let (changed, bell) = (changed.clone(), bell.clone());
            move |_| {
                changed.store(true, Ordering::Release);
                wake::ring(bell.as_raw_fd());
            }
        });
        let thread = Thread { own, all, shared: shared.to_path_buf(), files: None, keeps: None, looked: None, says, writes: 0, bell: bell.clone(), changed, ends: ends.clone() };
        let thread = std::thread::Builder::new().name("disk".into()).spawn(move || thread.runs(asked))?;
        Ok(Disk { asks: Some(asks), bell, found, writes: 0, ends, thread: Some(thread), _told: told })
    }

    fn ask(&self, what: Ask) {
        if let Some(asks) = &self.asks {
            let _ = asks.send(what);
            wake::ring(self.bell.as_raw_fd());
        }
    }

    /// Have all of it looked at again: a session has begun.
    pub fn look(&self) {
        self.ask(Ask::Look);
    }

    pub fn said(&self, session: (u64, Fingerprint), what: ConfigSync, held: Held) {
        self.ask(Ask::Said(session, what, held));
    }

    pub fn left(&self) {
        self.ask(Ask::Left);
    }

    /// Write down whom this host trusts, and on the list of the owner's devices who has just been paired.
    pub fn trusts(&mut self, paired: &Paired, new: Option<Fingerprint>) {
        self.writes += 1;
        self.ask(Ask::Trusts(paired.clone(), new));
    }

    /// What was found since. **Not a list of the trusted that is older than what the loop has**: one read before what it
    /// asked to be written was.
    pub fn found(&self) -> impl Iterator<Item = Found> + '_ {
        self.found.try_iter().filter(|(writes, found)| *writes == self.writes || !matches!(found, Found::Paired(_))).map(|(_, found)| found)
    }
}

impl Drop for Disk {
    /// What is to be written of whom it trusts is written; what the session said of the settings last is not looked at any
    /// more: it says it again to the next host that runs here.
    fn drop(&mut self) {
        self.ends.store(true, Ordering::Release);
        self.asks = None;
        wake::ring(self.bell.as_raw_fd());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Thread {
    own: Own,
    all: Arc<Mutex<spatiand_sync::Sync>>,
    shared: PathBuf,
    files: Option<Files>,
    /// Which session keeps the settings, whose it is, and when it was last looked what is to be said to it.
    keeps: Option<(u64, Fingerprint)>,
    looked: Option<Instant>,
    says: Sender<(u64, Found)>,
    writes: u64,
    bell: Arc<File>,
    /// Of the settings something has.
    changed: Arc<AtomicBool>,
    ends: Arc<AtomicBool>,
}

impl Thread {
    fn runs(mut self, asked: Receiver<Ask>) {
        let mut asks = VecDeque::new();
        self.look();
        loop {
            wake::hush(&self.bell);
            // Before it is asked for more: once nobody can ask, all that was asked for has come.
            let over = loop {
                match asked.try_recv() {
                    Ok(ask) => asks.push_back(ask),
                    Err(e) => break e == std::sync::mpsc::TryRecvError::Disconnected,
                }
            };
            if self.ends.load(Ordering::Acquire) {
                asks.retain(|ask| matches!(ask, Ask::Trusts(..)));
            } else if let Some(told) = self.files.as_mut().map(Files::told) {
                self.read(|n| told[n]);
            }
            // Whom it trusts comes before all that a session has to say of the settings.
            let next = asks.iter().position(|ask| matches!(ask, Ask::Trusts(..))).unwrap_or(0);
            match asks.remove(next) {
                Some(ask) => self.does(ask),
                None if over => return,
                None => {
                    let until = self.says_what_changed();
                    let fds = [Some(self.bell.as_raw_fd()), self.files.as_ref().map(|files| files.as_fd().as_raw_fd())];
                    crate::bus::wait(&fds.into_iter().flatten().collect::<Vec<_>>(), libc::POLLIN, until);
                }
            }
        }
    }

    fn does(&mut self, ask: Ask) {
        match ask {
            Ask::Look => {
                self.changed.store(true, Ordering::Release);
                self.look();
            }
            Ask::Said(session, what, _held) => {
                self.keeps = Some(session);
                let replies = {
                    let mut all = self.all();
                    let mut replies = Vec::new();
                    if !is_removed(&all, &session.1) {
                        let whose = session.1.to_string();
                        all.crossed(&whose, [&what]);
                        replies = all.handle(what);
                        all.crossed(&whose, &replies);
                    }
                    // (Asked after too: a new key is written after the removal it is for.)
                    if is_removed(&all, &session.1) { Vec::new() } else { replies }
                };
                for reply in replies {
                    self.says(Found::Say(session.0, reply));
                }
            }
            Ask::Left => {
                self.keeps = None;
                self.all().session_left();
            }
            Ask::Trusts(paired, new) => {
                if let Some(new) = new {
                    let at = Roster::open_default().pair(&new.to_string(), "", "");
                    self.says(Found::Listed(new, at));
                }
                self.writes += 1;
                match paired.save(&self.own.paired) {
                    // It is read back, and with that everybody is told of it.
                    Ok(()) => self.own.seen[0] = None,
                    Err(e) => log::error!("could not write {}: {e}", self.own.paired.display()),
                }
                self.read(|n| n == 0);
            }
        }
    }

    /// Look at this host's own files, and have the system tell of them from here on, if it does not yet.
    fn look(&mut self) {
        if self.files.is_none() {
            match Files::new(&self.own.paths().map(PathBuf::as_path)) {
                Ok(files) => self.files = Some(files),
                Err(e) => log::warn!("the system does not tell this host when its own files change ({e}): it looks at them when a session begins"),
            }
        }
        self.read(|_| true);
    }

    /// Read those of its own files that `may` be others than were read, and are.
    fn read(&mut self, may: impl Fn(usize) -> bool) {
        for n in 0..3 {
            if !may(n) {
                continue;
            }
            let written = spatiand_host_catalog::modified(self.own.paths()[n]);
            if written == self.own.seen[n] {
                continue;
            }
            self.own.seen[n] = written;
            let found = match n {
                0 => Some(Found::Paired(Paired::load(&self.own.paired))),
                1 if self.own.no_applications => None,
                1 => crate::read_catalog(&self.own.catalog).map(Found::Catalog),
                _ => crate::read_settings(&self.own.settings).map(Found::Settings),
            };
            if let Some(found) = found {
                self.says(found);
            }
        }
    }

    /// **What changed in the settings here -- by another session, before this one came -- is said to a session that keeps
    /// them**: at once, and then once a second for as long as they go on changing. When to look again, if there is a time.
    fn says_what_changed(&mut self) -> Option<Instant> {
        let (session, who) = self.keeps?;
        let can_be = self.looked.map(|looked| looked + SETTINGS_EVERY).filter(|at| *at > Instant::now());
        if can_be.is_none() && self.changed.swap(false, Ordering::AcqRel) {
            self.looked = Some(Instant::now());
            let what = {
                let mut all = self.all();
                // (Looked at before the list is, as above.)
                all.changed().filter(|_| !is_removed(&all, &who))
            };
            if let Some(what) = what {
                self.says(Found::Say(session, what));
            }
            // Where the system has no watch for them, which the log says, they are looked at as they were.
            if !spatiand_sync::is_watched(&self.shared) {
                self.changed.store(true, Ordering::Release);
            }
        }
        self.changed.load(Ordering::Acquire).then(|| self.looked.map_or_else(Instant::now, |looked| looked + SETTINGS_EVERY))
    }

    fn all(&self) -> std::sync::MutexGuard<'_, spatiand_sync::Sync> {
        // What a side link's thread left as it panicked is a list of files like any other.
        self.all.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn says(&self, what: Found) {
        let _ = self.says.send((self.writes, what));
        wake::up();
    }
}

fn is_removed(all: &spatiand_sync::Sync, who: &Fingerprint) -> bool {
    Roster::is_removed(all.folder(), &who.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held() -> Held {
        spatiand_stream::link::Waiting::default().holds(1)
    }

    /// The files that are named or sent to the session.
    fn files(found: &[Found]) -> Vec<String> {
        let mut files = Vec::new();
        for found in found {
            match found {
                Found::Say(_, ConfigSync::Manifest { files: named, .. } | ConfigSync::Changes { files: named }) => files.extend(named.iter().map(|f| f.path.clone())),
                Found::Say(_, ConfigSync::File { path, .. }) => files.push(path.clone()),
                _ => {}
            }
        }
        files
    }

    /// **A session whose device was just removed is told nothing more**, the new key of the list least of all, though it is
    /// hung up on only once this host has heard of the removal; and what it says is not taken.
    #[test]
    fn a_session_whose_device_is_removed_is_told_nothing_more() {
        const KEY: &str = "roster/user.key";
        let root = std::env::temp_dir().join(format!("spatiand-host-removed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (apps, local) = (root.join("apps"), root.join("local"));
        let roster = Roster::open(&apps, &local);
        let device = spatiand_stream::Identity::new().unwrap().fingerprint();
        roster.note(&device.to_string(), "lost phone", "", true);
        let all = Arc::new(Mutex::new(spatiand_sync::Sync::open(apps.clone(), local)));
        let own = Own { paired: root.join("paired"), catalog: root.join("apps.toml"), settings: root.join("host.toml"), seen: [None; 3], no_applications: true };
        let disk = Disk::new(own, all.clone(), &apps).unwrap();
        let mut theirs = spatiand_sync::Sync::open(root.join("theirs/apps"), root.join("theirs/local"));
        let session = (7, device);
        // On the list, it is told of the list's key, and given it, and of what changes.
        disk.said(session, theirs.hello(), held());
        until(&disk, |found| files(std::slice::from_ref(found)).contains(&KEY.to_string()));
        std::fs::write(apps.join("ai.json"), "{}").unwrap();
        until(&disk, |found| files(std::slice::from_ref(found)).contains(&"ai.json".to_string()));

        // And whoever asks what restarting this host would end is told whose files went by.
        assert_eq!(all.lock().unwrap().crossings().lately(Duration::from_secs(60)).into_iter().map(|(with, _)| with).collect::<Vec<_>>(), [device.to_string()]);

        roster.remove("lost phone").unwrap();
        disk.found().count();
        std::fs::write(apps.join("sign-ins.json"), "{}").unwrap();
        disk.said(session, ConfigSync::Want { paths: vec![KEY.into()] }, held());
        disk.said(session, ConfigSync::File { path: "from-it.json".into(), modified_ms: 5, bytes: Some(b"{}".to_vec()) }, held());
        // (Whatever it would be told of all that, it would be by the time that something asked after it, and a change since, have been
        // seen to.)
        let mut told = Vec::new();
        for _ in 0..3 {
            std::thread::sleep(SETTINGS_EVERY);
            disk.look();
            told.extend(disk.found());
        }
        assert_eq!(files(&told), [""; 0], "it was told of these");
        assert!(!apps.join("from-it.json").exists(), "what it says was taken");
        drop(disk);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// All that it finds, until what is waited for is among it.
    fn until(disk: &Disk, is_it: impl Fn(&Found) -> bool) -> Vec<Found> {
        let (end, mut all) = (Instant::now() + Duration::from_secs(20), Vec::new());
        while !all.iter().any(&is_it) {
            assert!(Instant::now() < end, "it never came");
            all.extend(disk.found());
            std::thread::sleep(Duration::from_millis(2));
        }
        all
    }

    #[test]
    fn nobody_waits_for_the_disk_and_what_was_read_before_a_write_is_not_taken_for_newer() {
        let dir = std::env::temp_dir().join(format!("spatiand-host-disk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let shared = dir.join("apps");
        std::fs::create_dir_all(&shared).unwrap();
        std::fs::write(shared.join("ai.json"), "{}").unwrap();
        let own = Own { paired: dir.join("paired"), catalog: dir.join("apps.toml"), settings: dir.join("host.toml"), seen: [None; 3], no_applications: true };
        let list = own.paired.clone();
        let of = |who: &[u8]| {
            let mut paired = Paired::default();
            who.iter().for_each(|who| assert!(paired.trust(&format!("{who:02x}").repeat(32).parse().unwrap())));
            paired
        };
        let is = |found: &Found, who: &[u8]| matches!(found, Found::Paired(list) if *list == of(who));
        let all = Arc::new(Mutex::new(spatiand_sync::Sync::open(shared.clone(), dir.join("local"))));
        let mut disk = Disk::new(own.clone(), all.clone(), &shared).unwrap();
        // Another program writes it.
        of(&[1]).save(&list).unwrap();
        until(&disk, |found| is(found, &[1]));
        // The settings' files are at somebody else's disposal, for long: nothing here waits for that.
        let busy = all.lock().unwrap();
        disk.said((7, Fingerprint([9; 32])), ConfigSync::Manifest { files: Vec::new(), reads_changes: true }, held());
        of(&[1, 2]).save(&list).unwrap();
        disk.trusts(&of(&[1, 3]), None);
        assert_eq!(disk.found().count(), 0);
        drop(busy);
        let found = until(&disk, |found| is(found, &[1, 3]));
        assert!(!found.iter().any(|found| is(found, &[1, 2])));
        assert_eq!(Paired::load(&list), of(&[1, 3]));
        // What the session is to be told, by its number: what it has not got, and what changes.
        std::fs::write(shared.join("another.json"), "{}").unwrap();
        let told = until(&disk, |found| matches!(found, Found::Say(7, ConfigSync::Changes { files } | ConfigSync::Manifest { files, .. }) if files.iter().any(|file| file.path == "another.json")));
        let sent = found.iter().chain(&told).any(|found| matches!(found, Found::Say(7, ConfigSync::File { path, .. }) if path == "ai.json"));
        assert!(sent, "it was not sent what it has not got");
        // What was arriving of a file as the session went is let go of.
        let arriving = || std::fs::read_dir(&shared).unwrap().flatten().any(|file| file.file_name().to_string_lossy().starts_with("large.glb"));
        disk.said((7, Fingerprint([9; 32])), ConfigSync::Part { path: "large.glb".into(), modified_ms: 1, hash: 1, total: 4, offset: 0, bytes: vec![1, 2] }, held());
        until(&disk, |found| matches!(found, Found::Say(7, ConfigSync::More { offset: 2, .. })));
        assert!(arriving());
        disk.left();
        let end = Instant::now() + Duration::from_secs(20);
        while arriving() {
            assert!(Instant::now() < end, "it is kept");
            std::thread::sleep(Duration::from_millis(2));
        }
        // A host that ends has written down whom it trusts.
        let busy = all.lock().unwrap();
        disk.said((7, Fingerprint([9; 32])), ConfigSync::Want { paths: vec!["ai.json".into()] }, held());
        disk.trusts(&of(&[3]), None);
        std::thread::scope(|scope| {
            scope.spawn(move || drop(disk));
            std::thread::sleep(Duration::from_millis(20));
            drop(busy);
        });
        assert_eq!(Paired::load(&list), of(&[3]));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
