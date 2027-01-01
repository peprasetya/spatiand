//! Spatiand's applications' settings, kept the same on every paired machine.
//!
//! The folder is `~/.config/spatiand/apps` (`spatiand_app::config`): SpatiReel's servers, the
//! storage service's remotes, where films were left. Whenever two Spatiands are linked -- a
//! session and a host, in either direction, the Mac being both -- they compare what each has
//! and each takes what is newer at the other. Every machine that is ever linked to another
//! therefore ends up with one set of settings, whichever it was changed on.
//!
//! **The newest version of a file wins**, a deletion being a version too: a deleted file is
//! remembered (`~/.config/spatiand/local/sync-state.json`) with when it went, so that the
//! machine that still has it does not hand it back. A file is compared by when it last
//! changed and, at the same moment, by what is in it, so two ends with the same file agree
//! without sending it. A file taken from the other end is written with the other end's time,
//! so that it is not then taken for a newer one here.
//!
//! **What is done here after a version is the newer one, whatever the clocks say** ([`date_after`]): a file
//! written over, or deleted, by a machine whose clock is behind the one that the version came from is
//! dated a moment after that version.
//!
//! **A deletion is remembered for good**, and said in every manifest: one that expired would let
//! a machine away for longer bring the file back. So a link opens with the whole manifest, every
//! deletion in it, and after that says only what changed ([`ConfigSync::Changes`]) to an end
//! that reads it -- each link by its own account of what it has told the other end and what that
//! end has shown it has. An end built before it says nothing of reading it, and is told every
//! change by the whole manifest, as before. (A year of two deleted chats a day is some 1460
//! entries, 83 KB a manifest; a change is about 60 bytes.)
//!
//! What is this machine's alone -- tokens a native application is let in with, a device's name
//! to a media server -- is kept in `local/`, which is never sent.

pub mod roster;
mod watched;
pub use watched::{is_watched, on_change, Change, Heard};

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use spatiand_stream::{ConfigFile, ConfigSync};

/// Larger than this is not a setting, and is not sent. A pal's figure is one of the settings
/// (`assistant/pals/<pal>/figure.glb`), and at 4 MiB a figure had to be made coarse to travel
/// (the owner, 2026-12-16: "do B, raise the sync limit", then "make the limit 64MB then").
const LARGEST: u64 = 64 << 20;

/// A file larger than this travels in pieces of this size ([`ConfigSync::Part`]), each asked for
/// by the end taking it once it has the one before ([`ConfigSync::More`]). It goes down the
/// control stream in order with everything else said there, keys and the pointer among them:
/// one piece at a time, they wait behind half a megabyte at most, not the whole file.
const PART: u64 = 512 << 10;

/// A scan that finds this share of what was here gone, of at least [`MANY_GONE`] files, is taken
/// for something wrong here (a folder not mounted, a restored backup) and not as deletions. (But one folder of SpatiPal's that was
/// seen to be deleted: [`Sync::manifest`].)
const MOST_GONE: f32 = 0.5;
const MANY_GONE: usize = 8;

/// What is seen of the files is saved this long after it last was, at the next look ([`Sync::remember`]).
const REMEMBERED: std::time::Duration = std::time::Duration::from_secs(600);

/// While one message comes after another, what they change of what is remembered is written this often. (All of it was written for each file that
/// came, and the whole folder looked at: a new machine took sixteen times as long for four times as many.)
const NOTED: Duration = Duration::from_secs(2);

/// What was deleted here because another machine said so is kept this long, in this much, in
/// `local/sync-bin`: nothing of it is sent anywhere. Two of the largest files that travel: with less than one, as it was
/// (20 MiB, from when a file was 4 at the most), such a file was thrown away as it came, and all else in the bin with it.
const BIN_DAYS: u64 = 30;
const BIN_BYTES: u64 = 2 * LARGEST;

/// The longest name that a file is given beside another, or in the bin: as long as one may be in an encrypted home of Ubuntu's, and not the 255 bytes that other
/// disks take. A name near that could not be made longer, and such a file never arrived, and was deleted with no copy kept.
const LONGEST: usize = 143;

/// The folder every machine shares, and this machine's own, as `spatiand_app::config` has them.
pub fn default_folders() -> (PathBuf, PathBuf) {
    let root = match std::env::var_os("SPATIAND_APPS_CONFIG") {
        Some(named) => PathBuf::from(named),
        None => std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into())).join(".config"))
            .join("spatiand"),
    };
    (root.join("apps"), root.join("local"))
}

/// One copy in the bin. See [`Sync::in_bin`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binned {
    pub name: String,
    pub path: String,
    pub deleted_ms: u64,
    pub bytes: u64,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct State {
    /// Files deleted here, or taken as deleted from elsewhere, and when.
    deleted: BTreeMap<String, u64>,
    /// What was here when last looked, to tell a file deleted from one never had.
    known: BTreeSet<String>,
    /// **Gone with most of the folder at once, and not taken as deletions** ([`MOST_GONE`]): never
    /// taken as such until each is here again or deleted elsewhere. The guard held for the look
    /// that found them gone only: as the other ends' copies came back, one message each, the rest
    /// fell under [`MANY_GONE`] and became deletions, on every machine.
    #[serde(default)]
    held_gone: BTreeSet<String>,
    /// **What each file here was when this program last saw it**, for its next start ([`Sync::before`]): its time, what it holds, and the
    /// latest time that that was dated. As it was when this was last saved, which it is not for every change ([`Sync::remember`]).
    #[serde(default)]
    seen: BTreeMap<String, (u64, u64, u64)>,
}

/// What one link has been told, and what it reads. See [`Sync::changed`].
#[derive(Debug, Default, Clone)]
struct Peer {
    /// The files last said to the other end, by path: what changes after is said as what differs
    /// from these, and nothing when nothing does.
    said: Option<BTreeMap<String, ConfigFile>>,
    /// The other end has said it reads [`ConfigSync::Changes`]: in a manifest of its own, or by a
    /// `Changes` of its own. Until then -- and always to an end that predates them -- every
    /// change is said as the whole manifest, as before.
    reads_changes: bool,
    /// **Files that did not arrive** on this link, either way: the other end asked for one this
    /// end could not read, or sent one this end could not write. Said again, as this end has
    /// them, with the next thing said on the link at either end, as the whole manifest that
    /// every change was said by showed them again; the other end then sends or asks for each.
    unsettled: BTreeSet<String>,
    /// What the other end last said of each file, in `Changes`: what did not arrive is said again when something **new** is
    /// among them, and not in answer to the other end's own saying again. Two ends that each could not take a
    /// file of the other's answered each other for as long as that was so, as fast as the link went.
    heard: BTreeMap<String, ConfigFile>,
}

/// A link, as the one [`Sync`] that serves several names it: the session's (the calls without a
/// link: [`Sync::hello`], [`Sync::changed`], [`Sync::handle`]) or one of the side links, by its
/// number ([`Sync::hello_on`] and the rest).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum LinkKey {
    Session,
    Side(u64),
}

/// **When a file of the settings last went to each of the owner's machines or came from it**, on whichever link. For whoever is
/// about to end this program, and would end that with it: to be asked while the settings themselves are at somebody's disposal.
#[derive(Clone, Default)]
pub struct Crossings(Arc<Mutex<BTreeMap<String, Instant>>>);

impl Crossings {
    fn held(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Instant>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The machines, by their fingerprints, that a file went to or came from within this time, and how long ago it did last.
    pub fn lately(&self, within: Duration) -> Vec<(String, Duration)> {
        self.held().iter().map(|(with, at)| (with.clone(), at.elapsed())).filter(|(_, ago)| *ago <= within).collect()
    }
}

pub struct Sync {
    shared: PathBuf,
    bin: PathBuf,
    state_path: PathBuf,
    state: State,
    /// That could not be read yet ([`Sync::remembers`]).
    unread: bool,
    /// Which file it was read from, or written to, last: another is another program's ([`Sync::save_state`]).
    record: Option<(SystemTime, u64)>,
    /// **What each link has been told**, kept apart: one `Sync` serves a host's session and every
    /// side link it has (`spatipal_host`), and a room's side links. The session's link and the
    /// side links' were said one account between them, and a side link opening took a change
    /// that the session had not been told yet for one it had.
    peers: BTreeMap<LinkKey, Peer>,
    crossings: Crossings,
    /// What each file was found to hold, by its size and when it last changed: a file is read
    /// and hashed again only when either differs. The folder is looked at every few seconds, and
    /// with figures in it that was tens of megabytes read and hashed each time.
    hashes: BTreeMap<String, (u64, u64, u64)>,
    /// Those of them that were read within two seconds of that time: written once more in the same one, which for some disks is a second and for others
    /// the tick of a clock, a file has no other time, and may be no longer or shorter. It is read again at the next look.
    young: BTreeSet<String>,
    /// **The latest time that what a file holds was dated**, by its hash, where the file here has an earlier one: the same was
    /// written once more, by a clock that is ahead (the other end's says so) or here by one behind it. What is changed after
    /// that is newer than it all the same ([`Sync::version_of`]), here and at every end: it is said with this time ([`Sync::said_of`]).
    dated: BTreeMap<String, (u64, u64)>,
    /// What the program before this one saw of files that this one has not seen yet ([`State::seen`]).
    before: BTreeMap<String, (u64, u64, u64)>,
    /// When what is seen here was last saved whole ([`Sync::remember`]).
    remembered: std::time::Instant,
    /// Files that the last looks did not find any more, and the time that each had: its deletion is after it.
    went: BTreeMap<String, u64>,
    /// The time that each had which is deleted, by its file: for one that is there again ([`made_since_with_an_older_time`]).
    was: BTreeMap<String, u64>,
    /// The folder watched for this process (`watched`), and what the last look found with the
    /// count of its changes then: looked at again only once something in it has changed. A link
    /// asks every second or three what has changed, and each time the whole folder was listed.
    watch: bool,
    watched: Option<std::sync::Arc<watched::Watched>>,
    looked: Option<(u64, BTreeMap<String, (u64, u64)>, Vec<String>)>,
    /// How many times the folder was listed, and what is remembered was written: for the tests.
    looks: u64,
    saves: u64,
    /// **Files arriving in pieces, each on the link that it is asked for on**: the same file on two links is two
    /// of them, each with a place of its own to be written to until it is whole. Then the newer version stays,
    /// whichever came first. And they go with their link ([`Sync::let_go_of_what_arrives`]): nobody sends the rest, and on the
    /// next link it begins again.
    arriving: BTreeMap<(LinkKey, String), Arriving>,
    /// **A hold, for a rig** (`SPATIAND_SYNC_HOLD=<file>`): while that file is there, this end says
    /// nothing and takes nothing ([`Sync::held`]). And whether it was there at the last look.
    hold: Option<PathBuf>,
    was_held: bool,
    /// The versions the message being handled showed both ends to have, as this end has them:
    /// the link it came on is not told them again ([`Sync::handle`]).
    agreed: Vec<ConfigFile>,
    /// The files that did not arrive in the message being handled, either way: kept with the
    /// link it came on ([`Peer::unsettled`]).
    unsettled: Vec<String>,
    /// What is remembered here is another than is on the disk: it is written at the next look, or sooner ([`Sync::handle_from`]).
    unsaved: bool,
    /// When it last was; and whether the disk would not take it then, which is said once.
    saved: Option<Instant>,
    refused: bool,
    /// The folders in which files came or went since.
    names: BTreeSet<PathBuf>,
    /// This end stands for one whose disk does not tell `Mira` from `mira`, as a Mac's.
    #[cfg(test)]
    ignores_case: bool,
}

/// **The one `Sync` of this program's settings**, on the usual folders, opened the first time it is
/// wanted: for every link it has, each by an account of its own ([`Link`]).
///
/// Two of them in one program undo each other. Each has a list of its own of what is here and what
/// was deleted, and saves the whole of it (`sync-state.json`): a file that came and went while one of
/// them did not look is in the other's list alone, as a deletion, and is not in the file any more once
/// the one that never saw it has saved last. After the next start the deletion was forgotten, and a third
/// machine that still had the file gave it back. (The room had one for its sessions and one for its side links.)
pub fn shared() -> Arc<Mutex<Sync>> {
    static SHARED: OnceLock<Arc<Mutex<Sync>>> = OnceLock::new();
    SHARED.get_or_init(|| Arc::new(Mutex::new(Sync::open_default()))).clone()
}

/// A link of a [`Sync`] that several have, for as long as this is there: with a number that is no other
/// link's ([`Sync::hello_on`] and the rest), and let go of with it ([`Sync::unlinked`]).
pub struct Link {
    of: Arc<Mutex<Sync>>,
    number: u64,
}

/// The numbers of [`Link`]s are from here on: apart from those that whoever has side links of its own gives them
/// (`spatipal_host`: from 1), and from the Mac app's (`spatiand-mac-core`: from `1 << 63`).
const LINKS: u64 = 1 << 62;

impl Link {
    pub fn new(of: Arc<Mutex<Sync>>) -> Link {
        static NEXT: AtomicU64 = AtomicU64::new(LINKS);
        Link { of, number: NEXT.fetch_add(1, Ordering::Relaxed) }
    }

    fn sync(&self) -> std::sync::MutexGuard<'_, Sync> {
        // What another link's thread left as it panicked is a list of files like any other.
        self.of.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The manifest, which it opens with ([`Sync::hello_on`]).
    pub fn hello(&self) -> ConfigSync {
        self.sync().hello_on(self.number)
    }

    /// What is to be said on it by now ([`Sync::changed_on`]).
    pub fn changed(&self) -> Option<ConfigSync> {
        self.sync().changed_on(self.number)
    }

    /// What its other end said, and what to say back ([`Sync::handle_on`]).
    pub fn handle(&self, message: ConfigSync) -> Vec<ConfigSync> {
        self.sync().handle_on(self.number, message)
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.sync().unlinked(self.number);
    }
}

/// **Where a file is written before it is in its place**: beside it, under a name that the folder's look passes over ([`ignored`]), and that
/// nobody else writes to meanwhile. Not another link of this program's: a room has a session's link and side links, the same host on both, and takes
/// what the host has new on both; the pieces arriving on both went into one file, and neither arrived. Nor another program on the same
/// folder, a host and a room of one machine, both told of what a third has new: so it is locked while it is written. What a killed program left
/// is locked by nobody, and is written over by the next to come to that name.
#[derive(Debug)]
struct Beside {
    at: PathBuf,
    file: std::fs::File,
}

/// What is being written by this program, where a disk knows no locks.
static BESIDE: std::sync::Mutex<BTreeSet<PathBuf>> = std::sync::Mutex::new(BTreeSet::new());

impl Beside {
    fn of(full: &Path) -> std::io::Result<Beside> {
        let mut name = full.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        if name.len() > LONGEST - 20 {
            let tells = hash(name.as_bytes());
            while name.len() > LONGEST - 40 {
                name.pop();
            }
            name = format!("{name}-{tells:016x}");
        }
        let mut number = 0;
        loop {
            let at = full.with_file_name(if number == 0 { format!("{name}.sync.new") } else { format!("{name}.sync-{number}.new") });
            if !BESIDE.lock().unwrap_or_else(|e| e.into_inner()).insert(at.clone()) {
                number += 1;
                continue;
            }
            let mut open = std::fs::OpenOptions::new();
            open.write(true).create(true).truncate(false);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
            let file = open.open(&at).inspect_err(|_| Beside::free(&at))?;
            if matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock)) {
                Beside::free(&at);
                number += 1;
                continue;
            }
            // (Opened as another was about to put it in its place: it is that file by now.)
            #[cfg(unix)]
            if !file.metadata().is_ok_and(|its| std::fs::metadata(&at).is_ok_and(|there| is_same(&its, &there))) {
                Beside::free(&at);
                continue;
            }
            let beside = Beside { at, file };
            beside.file.set_len(0)?;
            return Ok(beside);
        }
    }

    fn free(at: &Path) {
        BESIDE.lock().unwrap_or_else(|e| e.into_inner()).remove(at);
    }

    /// It is whole: it goes to its place, `dated` so. On the disk before it has its name: with the power gone a moment later, the name and the
    /// time were there and what is in it was not.
    fn put(mut self, full: &Path, dated: Option<u64>) -> std::io::Result<()> {
        #[cfg(unix)]
        let _ = self.file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o600));
        if let Some(ms) = dated {
            self.file.set_modified(UNIX_EPOCH + Duration::from_millis(ms))?;
        }
        is_kept(&self.file)?;
        std::fs::rename(&self.at, full)?;
        Beside::free(&std::mem::take(&mut self.at));
        Ok(())
    }
}

/// What did not get to its place is let go of.
impl Drop for Beside {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.at);
        Beside::free(&self.at);
    }
}

/// A file as it is to be, in its place: whole, or as it was.
fn write_whole(full: &Path, bytes: &[u8], dated: Option<u64>) -> std::io::Result<()> {
    use std::io::Write;
    let mut beside = Beside::of(full)?;
    beside.file.write_all(bytes)?;
    beside.put(full, dated)
}

/// A copy of this file there, likewise.
fn copy_whole(file: &Path, full: &Path) -> std::io::Result<()> {
    let mut beside = Beside::of(full)?;
    std::io::copy(&mut std::fs::File::open(file)?, &mut beside.file)?;
    beside.put(full, None)
}

/// Which file this is, of those that have been here by this name.
fn which(full: &Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(full).ok()?;
    #[cfg(unix)]
    return Some((meta.modified().ok()?, std::os::unix::fs::MetadataExt::ino(&meta)));
    #[cfg(not(unix))]
    Some((meta.modified().ok()?, meta.len()))
}

/// Whether the two are of one file.
#[cfg(unix)]
fn is_same(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    (a.dev(), a.ino()) == (b.dev(), b.ino())
}

#[cfg(not(unix))]
fn is_same(_: &std::fs::Metadata, _: &std::fs::Metadata) -> bool {
    false
}

/// What is in this file is on the disk, where the disk can say so: one of a network's, or of FUSE's, may call it an error to be asked, and a Mac's does on
/// another computer (45, which has no kind of its own). It is written there all the same. That it is full, or fails, is an error as ever.
fn is_kept(file: &std::fs::File) -> std::io::Result<()> {
    use std::io::ErrorKind::{InvalidInput, Unsupported};
    file.sync_all().or_else(|e| if matches!(e.kind(), InvalidInput | Unsupported) || cfg!(target_vendor = "apple") && e.raw_os_error() == Some(45) { Ok(()) } else { Err(e) })
}

/// The names that came and went in this folder are on the disk, as what is in the files is: where it can say so.
fn names_are_kept(folder: &Path) {
    let _ = std::fs::File::open(folder).and_then(|folder| folder.sync_all());
}

#[derive(Debug)]
struct Arriving {
    modified_ms: u64,
    hash: u64,
    total: u64,
    received: u64,
    /// Where it is kept until it is whole.
    beside: Beside,
}

fn now_ms() -> u64 {
    by_its_clock(SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0))
}

/// A time that the system gave: it is the time. (In the tests that make histories each end has a clock of its own.)
#[cfg(not(test))]
fn by_its_clock(ms: u64) -> u64 {
    ms
}

#[cfg(test)]
use histories::clock::by_its_clock;

/// FNV-1a: what is in a file, for telling two copies apart.
fn hash(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Whether there is no such file.
fn is_gone(e: &std::io::Error) -> bool {
    [std::io::ErrorKind::NotFound, std::io::ErrorKind::NotADirectory].contains(&e.kind())
}

/// Whether there is no such file, or none for this program to read -- and not a disk that fails in this moment, a share that is slow to come back.
fn is_none(e: &std::io::Error) -> bool {
    use std::io::ErrorKind::{IsADirectory, NotADirectory, NotFound, PermissionDenied};
    [NotFound, PermissionDenied, IsADirectory, NotADirectory].contains(&e.kind())
}

/// When it last changed, in milliseconds since 1970.
fn changed_ms(meta: &std::fs::Metadata) -> u64 {
    by_its_clock(meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0))
}

/// When it was made, where the disk says so.
fn made_ms(meta: &std::fs::Metadata) -> Option<u64> {
    #[cfg(test)]
    if !histories::clock::says_when_made() {
        return None;
    }
    meta.created().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| by_its_clock(d.as_millis() as u64))
}

/// These folders go, where there is nothing in them but folders.
fn let_empty_ones_go(folder: &Path) {
    let within = std::fs::read_dir(folder).into_iter().flatten().flatten();
    within.filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir())).for_each(|entry| let_empty_ones_go(&entry.path()));
    let _ = std::fs::remove_dir(folder);
}

/// Whether its time is the one that this machine's clock had as it was written, and not one that it was given (a copy
/// with the time of what it is a copy of, a backup put back): then the system noted its change at that same time.
#[cfg(unix)]
fn dated_by_the_clock(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    let noted = meta.ctime().saturating_mul(1000).saturating_add(meta.ctime_nsec() / 1_000_000);
    by_its_clock(noted.max(0) as u64).abs_diff(changed_ms(meta)) < 2_000
}

#[cfg(not(unix))]
fn dated_by_the_clock(_: &std::fs::Metadata) -> bool {
    false
}

/// A file dated before this, the first minute of 1970, yields to any other, and is no older one put back: SpatiMesh's first record.
const LONG_AGO: u64 = 60_000;

/// Whether this file was made after `at` and given a time before it, on purpose: a password sealed again under a new key, a
/// millisecond after the one that it was (`was`: of the version that was deleted, if that is known), or a first record that
/// yields to any other (SpatiMesh's, of 1970). It goes by the time given. A copy put back, from a backup or from what it was
/// installed from, has the time of what it is a copy of, and is no such one. (Where the disk does not say when a file was
/// made, it is not known to be one.)
///
/// **A Mac's disk says of a file that is given a time before it was made that it was made at that time.** So there the one
/// sealed again is known by that: made, as it says, in the very millisecond that it was given. Without it every password
/// sealed again at a Mac while its deletion was on the way came back everywhere. (A first record of 1970 is not known from
/// one renamed back there, and is dated after the deletion: nothing is lost by it.)
fn made_since_with_an_older_time(file: &Path, at: u64, was: Option<u64>) -> bool {
    let Ok(meta) = std::fs::metadata(file) else { return false };
    let given = changed_ms(&meta);
    if given > LONG_AGO && was.is_none_or(|was| given != was + 1) {
        return false;
    }
    let set_back = |made: u64| cfg!(target_vendor = "apple") && given > LONG_AGO && made == given;
    made_ms(&meta).is_some_and(|made| made > at || set_back(made)) && !dated_by_the_clock(&meta)
}

/// **This file is dated just after `at`**, the time of the version that it is newer than. Its time then; `None` where it
/// could not be. (Two milliseconds after, one of which an empty file loses as it is said: [`said_ms`]; on a disk that keeps
/// whole seconds, a second.)
fn date_after(file: &Path, at: u64) -> Option<u64> {
    [2, 1000].into_iter().find_map(|later| {
        std::fs::File::open(file).ok()?.set_modified(UNIX_EPOCH + std::time::Duration::from_millis(at.saturating_add(later))).ok()?;
        Some(changed_ms(&std::fs::metadata(file).ok()?)).filter(|now| *now > at)
    })
}

/// The later of `at` and the time that this (what a file holds, by its hash, was once dated: [`Sync::dated`]) says of `hash`.
fn latest(dated: Option<(u64, u64)>, hash: u64, at: u64) -> u64 {
    dated.filter(|(h, _)| *h == hash).map_or(at, |(_, then)| then.max(at))
}

/// A path the other end names, as one under the folder: nothing absolute, nothing that climbs. Nor another way to write one, nor one of nobody's settings
/// ([`ignored`]: an end built before knows fewer of those): no look finds such a file by that path, and it was deleted again everywhere.
fn safe(path: &str) -> Option<PathBuf> {
    let p: PathBuf = Path::new(path).components().collect();
    let all = p.components().all(|c| matches!(c, Component::Normal(name) if !ignored(&name.to_string_lossy()))) && !path.contains('\\');
    (all && !path.is_empty() && p.as_os_str() == path).then_some(p)
}

/// Whether this path is one of `these`, or in a folder that is.
fn is_among(these: &[String], path: &str) -> bool {
    these.iter().any(|u| u.is_empty() || path == u || path.strip_prefix(u.as_str()).is_some_and(|rest| rest.starts_with('/')))
}

/// Half-written files and the like, which are nobody's settings.
fn ignored(name: &str) -> bool {
    name.starts_with('.') || name.ends_with(".new") || name.ends_with(".part") || name.ends_with(".tmp") || name.ends_with('~')
}

impl Sync {
    /// The settings in `shared`, with what is remembered of them in `local`.
    pub fn open(shared: PathBuf, local: PathBuf) -> Sync {
        Sync::open_with(shared, local, true)
    }

    /// `watch`: the folder watched, and listed only once something in it has changed; or
    /// listed at each look, as where it cannot be watched (the tests that write into the folder
    /// and look at once, as no other program does).
    fn open_with(shared: PathBuf, local: PathBuf, watch: bool) -> Sync {
        let _ = std::fs::create_dir_all(&shared);
        let _ = std::fs::create_dir_all(&local);
        let state_path = local.join("sync-state.json");
        let bin = local.join("sync-bin");
        let watched = if watch { watched::shared(&shared) } else { None };
        let hold = std::env::var_os("SPATIAND_SYNC_HOLD").filter(|h| !h.is_empty()).map(PathBuf::from);
        let mut sync = Sync { shared, bin, state_path, state: State::default(), unread: true, record: None, peers: BTreeMap::new(), crossings: Crossings::default(), hashes: BTreeMap::new(), young: BTreeSet::new(), dated: BTreeMap::new(), before: BTreeMap::new(), remembered: Instant::now(), went: BTreeMap::new(), was: BTreeMap::new(), arriving: BTreeMap::new(), watch, watched, looked: None, looks: 0, saves: 0, hold, was_held: false, agreed: Vec::new(), unsettled: Vec::new(), unsaved: false, saved: None, refused: false, names: BTreeSet::new(), #[cfg(test)] ignores_case: false };
        sync.remembers();
        sync
    }

    /// **What is remembered here is read before anything is said or taken** ([`Sync::held`]): a disk that fails for a moment, a share that is
    /// slow to come back, is no machine that is new. Taken for one, what was deleted here was forgotten, and that noted; and the others
    /// gave it back. (Where there is no record, or there is one that is not for this program to read, or a damaged one, it is as new.)
    fn remembers(&mut self) -> bool {
        if self.unread {
            self.record = which(&self.state_path);
            match std::fs::read(&self.state_path) {
                Err(e) if !is_none(&e) => {
                    if !self.was_held {
                        log::warn!("settings: {} could not be read, which is tried again: {e}", self.state_path.display());
                    }
                }
                read => {
                    self.state = read.ok().and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default();
                    self.before = self.state.seen.clone();
                    self.unread = false;
                }
            }
        }
        !self.unread
    }

    /// **Whether this end's sync is held** (`SPATIAND_SYNC_HOLD=<file>`, for a rig: while that file
    /// is there). Held, it says nothing and takes nothing: its first word to a link asks for
    /// nothing, what the other end says is let go, no manifest is said and no file sent ahead --
    /// so that a case can have a file differ on two machines for as long as it needs; the rig's
    /// cases that wrote one on both sides raced the sync, and one kept a chat on a host only by a
    /// name the sync passes over. Once the file has gone, the manifest is said anew at the next look
    /// ([`Sync::changed`]), and the exchange that follows brings both ends to the same files. (Put
    /// it in the shared folder under a name that begins with a dot, which is never carried: its
    /// going is then a change of the folder, which wakes a sync that waits for one.) So it is while what is remembered here cannot be
    /// read ([`Sync::remembers`]).
    pub fn held(&mut self) -> bool {
        let held = !self.remembers() || self.hold.as_ref().is_some_and(|hold| hold.exists());
        if held != self.was_held {
            self.was_held = held;
            // (What was arriving is let go too: the pieces after it are.)
            self.arriving.clear();
            log::info!("settings: {}", if held { "held: nothing is said or taken until the hold has gone" } else { "the hold has gone: what is here is said anew" });
            if !held {
                for peer in self.peers.values_mut() {
                    peer.said = None;
                }
            }
        }
        held
    }

    /// The shared folder that it keeps.
    pub fn folder(&self) -> &Path {
        &self.shared
    }

    /// This is said to the machine `with` (its fingerprint), or was said by it: remembered where a file goes with it, or
    /// some of one ([`Crossings`]).
    pub fn crossed<'a>(&mut self, with: &str, what: impl IntoIterator<Item = &'a ConfigSync>) {
        if what.into_iter().any(|what| matches!(what, ConfigSync::File { .. } | ConfigSync::Part { .. })) {
            self.crossings.held().insert(with.to_string(), Instant::now());
        }
    }

    /// Which machines files go to and come from, for somebody who does not wait for this.
    pub fn crossings(&self) -> Crossings {
        self.crossings.clone()
    }

    /// Where a file of the settings is on this disk.
    fn place(&self, rel: &Path) -> PathBuf {
        #[cfg(test)]
        if self.ignores_case {
            return rel.components().fold(self.shared.clone(), |dir, name| {
                let same = |there: &std::ffi::OsString| there.to_string_lossy().eq_ignore_ascii_case(&name.as_os_str().to_string_lossy());
                let there = std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|entry| entry.file_name()).find(same);
                dir.join(there.unwrap_or_else(|| name.as_os_str().to_os_string()))
            });
        }
        self.shared.join(rel)
    }

    /// Whether this is there by this very name: a disk may take `Mira` for `mira` (a Mac's), and what is asked for by the one is the other's.
    fn by_its_name(&self, rel: &Path) -> bool {
        rel.ancestors().filter(|part| *part != Path::new("")).all(|part| {
            // (A folder that cannot be listed is taken at its word.)
            let there = std::fs::read_dir(self.place(part.parent().unwrap_or(part)));
            there.map_or(true, |mut there| there.any(|entry| entry.is_ok_and(|entry| Some(entry.file_name().as_os_str()) == part.file_name())))
        })
    }

    /// The path that this one is there by, where this disk takes another name for it.
    fn by_another_name(&self, rel: &Path) -> Option<PathBuf> {
        let here = std::fs::symlink_metadata(self.place(rel)).ok()?;
        let (within, name) = (rel.parent()?, rel.file_name()?);
        let there: Vec<_> = std::fs::read_dir(self.place(within)).ok()?.flatten().collect();
        if there.iter().any(|entry| entry.file_name() == name) {
            return None;
        }
        there.into_iter().find(|entry| entry.metadata().is_ok_and(|its| is_same(&its, &here))).map(|entry| within.join(entry.file_name()))
    }

    /// A path that the other end names, if it is for this end to read or to write: not where a link leads, which is out of the settings' folder. (That
    /// itself may be one.) What a link stands for is not said either, nor taken for deleted ([`Sync::look`]).
    fn ours(&self, path: &str) -> Option<PathBuf> {
        let is_link = |part: &Path| std::fs::symlink_metadata(self.place(part)).is_ok_and(|meta| meta.is_symlink());
        safe(path).filter(|rel| !rel.ancestors().filter(|part| *part != Path::new("")).any(is_link))
    }

    /// Where a file that comes is put, its folders made, and folders taken away that are empty where it is to be. One of its folders that is there by another
    /// name, `mira` for `Mira`, and has nothing of the settings' in it any more is given this one: what was put in it was found by the old name, which had
    /// been deleted, and that undid it at every end.
    ///
    /// **`None` where its place is another's**, or in another's folder, which this disk takes for the same: a Mac's `Spati` is `spati`, which are two on the
    /// machines that it is linked with. The second to come was written over the first, and each of them said to be the other: one of the two was
    /// gone everywhere.
    fn make_place(&self, rel: &Path) -> Option<PathBuf> {
        let parts: Vec<&Path> = rel.ancestors().filter(|part| *part != Path::new("")).collect();
        for part in parts.into_iter().rev() {
            let Some(other) = self.by_another_name(part) else { continue };
            if part == rel || self.state.known.iter().any(|path| Path::new(path).starts_with(&other)) {
                log::info!("settings: {} has no place here: this disk takes it for {}", rel.display(), other.display());
                return None;
            }
            let _ = std::fs::rename(self.place(&other), self.place(part.parent().unwrap_or(part)).join(part.file_name().unwrap_or_default()));
        }
        let _ = std::fs::create_dir_all(self.place(rel.parent().unwrap_or(rel)));
        let place = self.place(rel);
        if place.is_dir() {
            let_empty_ones_go(&place);
        }
        Some(place)
    }

    /// The usual folders.
    pub fn open_default() -> Sync {
        let (shared, local) = default_folders();
        Sync::open(shared, local)
    }

    /// What is known here of each file, for the next start.
    fn seen(&self) -> BTreeMap<String, (u64, u64, u64)> {
        let mut seen = self.before.clone();
        seen.extend(self.hashes.iter().map(|(path, (_, at, h))| (path.clone(), (*at, *h, latest(self.dated.get(path).copied(), *h, *at)))));
        seen
    }

    /// **What is seen here is saved if it is another than was**: as a link begins and ends, and at a look every ten minutes at the most --
    /// some files change every few seconds, and this is all of them. A file from a clock ahead of this one is saved at once ([`Sync::manifest`]):
    /// what is done to it at the next start is the older by this clock.
    fn remember(&mut self) {
        self.remembered = std::time::Instant::now();
        if self.unsaved || self.seen() != self.state.seen {
            self.save_state();
        }
    }

    /// What is remembered of this file is another now, or its name is.
    fn noted(&mut self, path: &str) {
        self.unsaved = true;
        self.names.extend(Path::new(path).ancestors().skip(1).map(Path::to_path_buf));
    }

    fn save_state(&mut self) {
        if !self.remembers() {
            return;
        }
        self.saves += 1;
        // **What came is there before it is noted to be, and what went is gone**: some disks keep the names of a folder for a while (btrfs, and a
        // phone's f2fs), and with the power gone in between, a file noted and not there was one that had been deleted here, and was everywhere.
        for folder in std::mem::take(&mut self.names) {
            names_are_kept(&self.place(&folder));
        }
        self.state.seen = self.seen();
        // **What another program noted here is not forgotten**: a host and a room of one machine keep one record, and each has in it what it saw itself. A file
        // that came and went while the one did not look, or a deletion that the other alone was told of, was not in it any more once the one wrote it.
        if which(&self.state_path) != self.record {
            let theirs: State = std::fs::read(&self.state_path).ok().and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default();
            for (path, at) in theirs.deleted.into_iter().filter(|(path, _)| !self.state.known.contains(path)) {
                let mine = self.state.deleted.entry(path).or_insert(at);
                *mine = at.max(*mine);
            }
        }
        let saved = serde_json::to_string(&self.state).map_err(std::io::Error::from).and_then(|text| write_whole(&self.state_path, text.as_bytes(), None));
        self.record = which(&self.state_path);
        if let Some(e) = saved.as_ref().err().filter(|_| !self.refused) {
            log::warn!("settings: what was deleted could not be noted in {}, which is tried again: {e}", self.state_path.display());
        }
        (self.saved, self.refused, self.unsaved) = (Some(Instant::now()), saved.is_err(), saved.is_err());
    }

    /// Every file here now, with its time and hash; and what could not be looked at, or is too
    /// large to send, which is not the same as gone. A folder that could not be read is all of it.
    /// What the last look found, if nothing in the folder has changed since (`watched`); where it
    /// cannot be watched, looked at each time, as before.
    fn scan(&mut self) -> (BTreeMap<String, (u64, u64)>, Vec<String>) {
        if self.watch && self.watched.as_ref().is_none_or(|w| w.lost()) {
            // Not watched yet, or the watch lost track (events lost, the folder removed): watched
            // anew if it can be, and looked at.
            self.watched = watched::shared(&self.shared);
            self.looked = None;
        }
        // Counted before the look: a change while it looks is looked at the next time.
        let at = self.watched.as_ref().map(|w| w.changes());
        if let (Some(at), Some((then, found, unsure))) = (at, self.looked.as_ref()) {
            if at == *then {
                return (found.clone(), unsure.clone());
            }
        }
        let (found, unsure) = self.look();
        if let Some(at) = at {
            self.looked = Some((at, found.clone(), unsure.clone()));
        }
        (found, unsure)
    }

    fn look(&mut self) -> (BTreeMap<String, (u64, u64)>, Vec<String>) {
        self.looks += 1;
        let mut found = BTreeMap::new();
        let mut unsure = Vec::new();
        let mut stack = vec![PathBuf::new()];
        let text = |path: &Path| path.to_string_lossy().replace('\\', "/");
        while let Some(rel) = stack.pop() {
            let read = match std::fs::read_dir(self.shared.join(&rel)) {
                Ok(read) => read,
                Err(e) => {
                    log::warn!("settings: could not read {}: {e}", rel.display());
                    unsure.push(text(&rel));
                    continue;
                }
            };
            for entry in read {
                // Not listed to its end: what it did not name is not gone for that.
                let Ok(entry) = entry else {
                    unsure.push(text(&rel));
                    continue;
                };
                let name = entry.file_name().to_string_lossy().into_owned();
                if ignored(&name) {
                    continue;
                }
                let rel_path = rel.join(&name);
                let Ok(meta) = entry.metadata() else {
                    unsure.push(text(&rel_path));
                    continue;
                };
                if name.contains('\\') {
                    // (It was said with a stroke for that, which is another file's path, or no file's: the others asked for it for ever.)
                    unsure.push(text(&rel_path));
                } else if meta.is_dir() {
                    stack.push(rel_path);
                } else if meta.is_file() && meta.len() <= LARGEST {
                    let key = text(&rel_path);
                    match self.version_of(&key, &self.shared.join(&rel_path), &meta) {
                        Some(version) => {
                            found.insert(key, version);
                        }
                        None => unsure.push(key),
                    }
                } else {
                    // Too large; or a link, put there for a folder or a file that was moved elsewhere: what it leads to
                    // is not sent, and what was here by its name is not gone.
                    unsure.push(text(&rel_path));
                }
            }
        }
        let (went, dated, was) = (&mut self.went, &mut self.dated, &mut self.was);
        self.hashes.retain(|path, (_, at, h)| {
            let here = found.contains_key(path);
            if !here {
                was.insert(path.clone(), *at);
                went.insert(path.clone(), latest(dated.remove(path), *h, *at));
            }
            here
        });
        // As the program that ran before this one saw them, they are gone.
        self.before.retain(|path, (had, _, at)| {
            let gone = !found.contains_key(path) && !is_among(&unsure, path);
            if gone {
                self.was.insert(path.clone(), *had);
                self.went.insert(path.clone(), *at);
            }
            !gone
        });
        (found, unsure)
    }

    /// The version of a file that is here: when it changed, and what it holds (by [`Sync::hashes`], where neither its
    /// size nor its time differs). `None` if it cannot be read.
    ///
    /// **Written here since the version that was here before, by a clock behind the one that that version is from**, it is
    /// the newer all the same, and dated so: by its own time it was the older, and the other end's copy of the
    /// version before took its place -- what a person had written last was gone, with no word of it. So is one put over it, with
    /// the time that it had elsewhere (but [`LONG_AGO`]).
    fn version_of(&mut self, path: &str, full: &Path, meta: &std::fs::Metadata) -> Option<(u64, u64)> {
        let modified = changed_ms(meta);
        let live = self.hashes.get(path).copied();
        if let Some((len, at, h)) = live {
            if len == meta.len() && at == modified && !self.young.contains(path) {
                return Some((modified, h));
            }
        }
        let bytes = std::fs::read(full).ok()?;
        let h = hash(&bytes);
        if now_ms().abs_diff(modified) < 2_000 { self.young.insert(path.to_string()) } else { self.young.remove(path) };
        // (Or before this program ran. Then one of the very same time is not another version: what a machine that lost its power has of it.)
        let before = live.map(|(_, had, was)| (had, was)).or_else(|| {
            let (had, was, at) = self.before.remove(path)?;
            self.same_dated(path, was, had, at);
            Some((had, was))
        });
        let left_so = |had: u64| live.is_none() && modified == had;
        let modified = match before {
            Some((had, was)) => {
                let at = latest(self.dated.remove(path), was, had);
                if h == was {
                    self.same_dated(path, h, modified, at);
                    modified
                } else if (modified, h) < (at, was) && !left_so(had) && modified > LONG_AGO {
                    date_after(full, at).unwrap_or(modified)
                } else {
                    modified
                }
            }
            None => modified,
        };
        self.hashes.insert(path.to_string(), (bytes.len() as u64, modified, h));
        Some((modified, h))
    }

    /// What this file holds, here with the time `here`, was dated `at` as well: kept if it is the later ([`Sync::dated`]).
    fn same_dated(&mut self, path: &str, hash: u64, here: u64, at: u64) {
        let at = latest(self.dated.get(path).copied(), hash, at);
        if at > here {
            self.dated.insert(path.to_string(), (hash, at));
        }
    }

    /// The time that a file here is said to have, which holds this and is itself dated so.
    fn said_of(&self, path: &str, modified_ms: u64, hash: u64) -> u64 {
        said_ms(latest(self.dated.get(path).copied(), hash, modified_ms), hash)
    }

    /// **When a file that is gone went, at the latest**: when the folder that it was in last changed -- the nearest that is
    /// still there --, and not when that is noticed, which is when a link next opens. A chat deleted on a phone with
    /// no link, and gone on with on a Deck an hour later, was deleted there too once the phone was back.
    ///
    /// The folder's time is that of its *last* change, which a chat begun there afterwards is as well: where the folder is
    /// watched, it is known when each went ([`watched::Watched::went`]), and the folder there now may be another, unchanged for
    /// longer. While no program was there to watch, the folder's time is all there is.
    fn gone_since(&self, path: &str) -> u64 {
        let file = self.place(Path::new(path));
        let folder = file.ancestors().skip(1).take_while(|folder| folder.starts_with(&self.shared)).find_map(|folder| std::fs::metadata(folder).ok());
        let told = self.watched.as_ref().and_then(|watched| watched.went(Path::new(path)));
        told.unwrap_or_else(|| folder.map_or(u64::MAX, |meta| changed_ms(&meta))).min(now_ms())
    }

    /// What is here, deletions included: noticing, first, what has gone since last looked.
    pub fn manifest(&mut self) -> Vec<ConfigFile> {
        let (mut found, unsure) = self.scan();
        let mut changed = false;
        // Only what is certainly gone is a deletion: a deletion is passed to every machine.
        let is_unsure = |path: &str| is_among(&unsure, path);
        // (What went with most of the folder before is still no deletion: see `held_gone`.)
        let gone: Vec<String> = self.state.known.iter().filter(|k| !found.contains_key(*k) && !is_unsure(k) && !self.state.held_gone.contains(*k)).cloned().collect();
        // (Or all there was, however few: a folder that was lost, or not there yet as the program started. The list of
        // devices is in it again at once, made anew by whoever keeps it: `roster`.)
        let all = gone.len() > 1 && found.keys().all(|path| path.starts_with("roster/"));
        // (A pal, or chats, that somebody deleted: one folder of SpatiPal's, and each seen to go -- a folder not mounted is not. It came back
        // each time to who has little else.)
        let seen_to_go = |path: &String| self.watched.as_ref().is_some_and(|watched| watched.went(Path::new(path)).is_some());
        let one_folder = gone.first().is_some_and(|first| {
            // (Not all the pals at once: that is `assistant/pals`, and as much as anybody has there.)
            let folders = Path::new(first).ancestors().skip(1).filter(|folder| folder.starts_with("assistant") && ![Path::new("assistant"), Path::new("assistant/pals")].contains(folder));
            folders.into_iter().any(|folder| gone.iter().all(|path| Path::new(path).starts_with(folder)))
        });
        let meant = one_folder && gone.iter().all(seen_to_go);
        let most = all || !meant && gone.len() >= MANY_GONE && gone.len() as f32 >= self.state.known.len() as f32 * MOST_GONE;
        if most {
            log::warn!(
                "settings: {} of {} files are gone from {} at once: not taken as deletions, and the other machines' copies come back",
                gone.len(),
                self.state.known.len(),
                self.shared.display()
            );
            self.state.held_gone.extend(gone);
            changed = true;
        } else {
            for gone in gone {
                // After the version that it was, whose time may be from a clock ahead of this one.
                let at = self.went.get(&gone).map_or(0, |last| last.saturating_add(1)).max(self.gone_since(&gone));
                self.state.deleted.insert(gone, at);
                changed = true;
            }
        }
        self.went.retain(|path, _| self.state.known.contains(path) && !self.state.deleted.contains_key(path) && !found.contains_key(path));
        for (back, version) in found.iter_mut() {
            if let Some(at) = self.state.deleted.remove(back) {
                changed = true;
                // **Here again since it was deleted, with the time that it had before**: a folder renamed and
                // renamed back, a file taken out of the trash. It is newer than its deletion, and dated so: every other
                // end remembers the deletion, and by the older time it was deleted here again.
                let file = self.place(Path::new(back));
                if version.0 < at && !made_since_with_an_older_time(&file, at, self.was.get(back).copied()) {
                    if let Some(now) = date_after(&file, at) {
                        version.0 = now;
                        if let Some(known) = self.hashes.get_mut(back) {
                            known.1 = now;
                        }
                        self.looked = None;
                    }
                }
            }
            if self.state.held_gone.remove(back) {
                changed = true;
            }
        }
        // Deleted elsewhere since: a deletion, which the guard no longer holds.
        let held = self.state.held_gone.len();
        let deleted = &self.state.deleted;
        self.state.held_gone.retain(|path| !deleted.contains_key(path));
        changed |= self.state.held_gone.len() != held;
        let mut known: BTreeSet<String> = found.keys().cloned().collect();
        // Still known: not seen, but not deleted either.
        known.extend(self.state.known.iter().filter(|k| !self.state.deleted.contains_key(*k) && !found.contains_key(*k)).cloned());
        if known != self.state.known {
            // (But as this machine's first look finds them: they are there since long.)
            let others: Vec<String> = known.symmetric_difference(&self.state.known).filter(|_| !self.state.known.is_empty()).cloned().collect();
            others.iter().for_each(|path| self.noted(path));
            self.state.known = known;
            changed = true;
        }
        let now = now_ms();
        let ahead = |(path, (_, at, h)): (&String, &(u64, u64, u64))| {
            let seen = (*at, *h, latest(self.dated.get(path).copied(), *h, *at));
            seen.2 > now && self.state.seen.get(path) != Some(&seen)
        };
        if changed || self.unsaved || self.hashes.iter().any(ahead) {
            self.save_state();
        } else if self.remembered.elapsed() > REMEMBERED {
            self.remember();
        }
        let mut files: Vec<ConfigFile> = found.into_iter().map(|(path, (modified_ms, hash))| ConfigFile { modified_ms: self.said_of(&path, modified_ms, hash), path, hash, deleted: false }).collect();
        files.extend(self.state.deleted.iter().map(|(path, at)| ConfigFile { path: path.clone(), modified_ms: *at, hash: 0, deleted: true }));
        files
    }

    /// **What has changed since last said on the session's link**, if anything has: what a link
    /// says every few seconds. With nothing changed in the folder since the last look, nothing is
    /// read or listed (`scan`).
    ///
    /// Said as only what changed ([`ConfigSync::Changes`]) to an end that reads it; to one that
    /// does not, or that has not said so yet, as the whole manifest, as before. The whole
    /// manifest, too, the first time on a link, after a hold, and when a file has left the list
    /// neither deleted nor here (unreadable, too large, most of the folder gone at once): the
    /// other end sends back what is not in a manifest, and nothing is read into what is not in a
    /// `Changes`.
    pub fn changed(&mut self) -> Option<ConfigSync> {
        self.changed_to(LinkKey::Session)
    }

    /// The same, on side link `link`.
    pub fn changed_on(&mut self, link: u64) -> Option<ConfigSync> {
        self.changed_to(LinkKey::Side(link))
    }

    fn changed_to(&mut self, key: LinkKey) -> Option<ConfigSync> {
        if self.held() {
            return None;
        }
        // A side link is told nothing before its hello ([`Sync::hello_on`]), nor after it ended.
        if matches!(key, LinkKey::Side(_)) && !self.peers.contains_key(&key) {
            return None;
        }
        let files = self.manifest();
        let peer = self.peers.entry(key).or_default();
        let said = peer.said.as_ref();
        let mut differ: Vec<ConfigFile> = files.iter().filter(|f| said.and_then(|s| s.get(&f.path)) != Some(*f)).cloned().collect();
        let left = said.is_none_or(|s| s.len() + differ.iter().filter(|f| !s.contains_key(&f.path)).count() != files.len());
        if differ.is_empty() && !left {
            return None;
        }
        // (And one that did not arrive and is not here at all, in no version, can only be shown to be missing.)
        let missing = peer.unsettled.iter().any(|path| !files.iter().any(|f| f.path == *path));
        let whole = left || missing || !peer.reads_changes;
        // What did not arrive goes with it (in a manifest, being all of it).
        let unsettled = std::mem::take(&mut peer.unsettled);
        let again: Vec<ConfigFile> = files.iter().filter(|f| unsettled.contains(&f.path) && !differ.iter().any(|d| d.path == f.path)).cloned().collect();
        differ.extend(again);
        peer.said = Some(files.iter().map(|f| (f.path.clone(), f.clone())).collect());
        Some(if whole { ConfigSync::Manifest { files, reads_changes: true } } else { ConfigSync::Changes { files: differ } })
    }

    /// The manifest, said now whatever was said before: what the session's link opens with. A
    /// link that opens again says it whole again.
    pub fn hello(&mut self) -> ConfigSync {
        self.hello_to(LinkKey::Session)
    }

    /// The same, on side link `link`, which has just opened.
    pub fn hello_on(&mut self, link: u64) -> ConfigSync {
        self.hello_to(LinkKey::Side(link))
    }

    fn hello_to(&mut self, key: LinkKey) -> ConfigSync {
        // A link anew: what the other end reads is heard from it again, and what it was sending it begins again.
        self.peers.insert(key, Peer::default());
        self.let_go_of_what_arrives(key);
        // Held: a word that asks for nothing ([`Sync::held`]); the manifest comes once it is not.
        if self.held() {
            return ConfigSync::Want { paths: Vec::new() };
        }
        let files = self.manifest();
        self.remember();
        self.peers.insert(key, Peer { said: Some(files.iter().map(|f| (f.path.clone(), f.clone())).collect()), ..Peer::default() });
        ConfigSync::Manifest { files, reads_changes: true }
    }

    /// **Side link `link` has opened, and the other end speaks first** -- a session's link to a host,
    /// where the session says its manifest and the host answers: its account begins now, with nothing
    /// said on it, as the session's does ([`Sync::handle`]). What changed is said on it whole the first
    /// time ([`Sync::changed_on`]), and as only what changed once the other end has said it reads that.
    /// (The Mac's two links, each its own: `spatiand-mac-core`'s `settings`.)
    pub fn linked(&mut self, link: u64) {
        self.peers.insert(LinkKey::Side(link), Peer::default());
        self.let_go_of_what_arrives(LinkKey::Side(link));
    }

    /// Side link `link` has ended: what it was told is let go, and what was arriving on it.
    pub fn unlinked(&mut self, link: u64) {
        self.peers.remove(&LinkKey::Side(link));
        self.let_go_of_what_arrives(LinkKey::Side(link));
        self.remember();
    }

    /// The session's link has ended, for a host, whose next session is not told of by a hello of its own.
    pub fn session_left(&mut self) {
        self.let_go_of_what_arrives(LinkKey::Session);
        self.remember();
    }

    /// The files that were arriving on this link are not going to be whole.
    fn let_go_of_what_arrives(&mut self, link: LinkKey) {
        self.arriving.retain(|(on, path), coming| {
            if *on == link {
                log::info!("settings: {path} was cut off after {} of {} bytes, and begins again on the next link", coming.received, coming.total);
            }
            *on != link
        });
    }

    /// The files under the folder `under` ("assistant") changed at or after `since_ms`, each by
    /// its path, its time and as it is sent: to send **ahead of** the next manifest, when the
    /// other end is about to be asked for something that needs them -- a move SpatiPal's mind
    /// made on a host a moment ago, which the device is next asked to show. The other end takes
    /// each as it takes any file, if it is newer than its own.
    pub fn files_since(&mut self, since_ms: u64, under: &str) -> Vec<(String, u64, ConfigSync)> {
        let Some(top) = safe(under).filter(|_| !self.held()) else { return Vec::new() };
        let mut found = Vec::new();
        let mut stack = vec![top];
        while let Some(rel) = stack.pop() {
            let Ok(read) = std::fs::read_dir(self.shared.join(&rel)) else { continue };
            for entry in read.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let Ok(meta) = entry.metadata() else { continue };
                if ignored(&name) {
                    continue;
                }
                let rel_path = rel.join(&name);
                if meta.is_dir() {
                    stack.push(rel_path);
                    continue;
                }
                let modified = changed_ms(&meta);
                if !meta.is_file() || meta.len() > LARGEST || modified < since_ms {
                    continue;
                }
                let path = rel_path.to_string_lossy().replace('\\', "/");
                if let Some(message) = self.file_message(&path) {
                    found.push((path, modified, message));
                }
            }
        }
        found.sort_by(|a, b| a.0.cmp(&b.0));
        found
    }

    fn file_message(&mut self, path: &str) -> Option<ConfigSync> {
        let rel = self.ours(path)?;
        if let Some(at) = self.state.deleted.get(path) {
            return Some(ConfigSync::File { path: path.to_string(), modified_ms: *at, bytes: None });
        }
        let full = self.place(&rel);
        let meta = std::fs::metadata(&full).ok()?;
        // (Looked at as it is now, by the rule for what was written since: the time that it is sent with is the one it will be said with.)
        let (modified_ms, holds) = self.version_of(path, &full, &meta)?;
        let said = self.said_of(path, modified_ms, holds);
        if meta.len() > PART {
            // Too large for one message: its first piece, the rest asked for one by one.
            return self.part_message(path, &full, said, holds, meta.len(), 0);
        }
        let bytes = std::fs::read(&full).ok()?;
        // (Another by now: said once it is looked at.)
        (hash(&bytes) == holds).then(|| ConfigSync::File { path: path.to_string(), modified_ms: said, bytes: Some(bytes) })
    }

    /// **What is here of this one file**, or its deletion: as [`Sync::manifest`] says it, which is asked where this one is not simply there, or was never here.
    fn mine_of(&mut self, path: &str, rel: &Path) -> Option<ConfigFile> {
        let (known, deleted) = (self.state.known.contains(path), self.state.deleted.get(path).copied());
        if !self.state.held_gone.contains(path) {
            let full = self.place(rel);
            match std::fs::symlink_metadata(&full) {
                Ok(meta) if known && deleted.is_none() && meta.is_file() && meta.len() <= LARGEST => {
                    if let Some((at, hash)) = self.version_of(path, &full, &meta) {
                        return Some(ConfigFile { path: path.to_string(), modified_ms: self.said_of(path, at, hash), hash, deleted: false });
                    }
                }
                Err(e) if !known && is_gone(&e) => return deleted.map(|at| ConfigFile { path: path.to_string(), modified_ms: at, hash: 0, deleted: true }),
                _ => {}
            }
        }
        self.manifest().into_iter().find(|f| f.path == path)
    }

    /// **A file here that is not on the list** -- too large to send, or not readable -- and changed
    /// at or after `modified_ms`: kept, not overwritten by the other end's copy, which is older.
    /// (It is said by the whole manifest, which the other end answers with its copy.)
    fn kept_off_the_list(&self, rel: &Path, modified_ms: u64) -> bool {
        std::fs::metadata(self.place(rel))
            .ok()
            .filter(|meta| meta.is_file() && self.by_its_name(rel))
            .is_some_and(|meta| changed_ms(&meta) >= modified_ms)
    }

    /// What a file holds, from what was found when it last looked as it does now.
    fn hash_of(&mut self, path: &str, full: &Path, len: u64, modified_ms: u64) -> Option<u64> {
        if let Some(&(l, at, h)) = self.hashes.get(path) {
            if l == len && at == modified_ms {
                return Some(h);
            }
        }
        let bytes = std::fs::read(full).ok()?;
        let h = hash(&bytes);
        self.hashes.insert(path.to_string(), (bytes.len() as u64, modified_ms, h));
        Some(h)
    }

    /// The piece of this version of a file from `offset` on, where that is what is here.
    fn next_piece(&mut self, path: &str, modified_ms: u64, hash: u64, offset: u64) -> Option<ConfigSync> {
        let full = self.place(&self.ours(path)?);
        let meta = std::fs::metadata(&full).ok()?;
        let at = changed_ms(&meta);
        let same = offset < meta.len() && self.hash_of(path, &full, meta.len(), at) == Some(hash) && self.said_of(path, at, hash) == modified_ms;
        same.then(|| self.part_message(path, &full, modified_ms, hash, meta.len(), offset)).flatten()
    }

    /// One piece of a file, from `offset`.
    fn part_message(&self, path: &str, full: &Path, modified_ms: u64, hash: u64, total: u64, offset: u64) -> Option<ConfigSync> {
        use std::io::{Read, Seek, SeekFrom};
        let mut file = std::fs::File::open(full).ok()?;
        file.seek(SeekFrom::Start(offset)).ok()?;
        let mut bytes = Vec::with_capacity(PART.min(total.saturating_sub(offset)) as usize);
        file.take(PART).read_to_end(&mut bytes).ok()?;
        Some(ConfigSync::Part { path: path.to_string(), modified_ms, hash, total, offset, bytes })
    }

    /// A piece of a file arriving on this link: kept beside it until it is whole, then put in its place, if
    /// no newer one is there by then. Returns what to ask for next.
    fn take_part(&mut self, on: LinkKey, path: String, modified_ms: u64, hash: u64, total: u64, offset: u64, bytes: Vec<u8>) -> Vec<ConfigSync> {
        use std::io::Write;
        let Some(rel) = self.ours(&path) else { return Vec::new() };
        if total > LARGEST {
            return Vec::new();
        }
        let full = self.place(&rel);
        let its = (on, path.clone());
        let same = |c: &Arriving| (c.modified_ms, c.hash, c.total) == (modified_ms, hash, total);
        // A piece of this version already here (sent twice: asked for, and offered as well).
        if self.arriving.get(&its).is_some_and(|c| same(c) && offset < c.received) {
            return Vec::new();
        }
        if offset > 0 && self.arriving.get(&its).is_some_and(same) && self.is_here_already(&path, &full, modified_ms, hash) {
            // Another link has brought it meanwhile, or a newer one: no more of it is asked for.
            self.arriving.remove(&its);
            return Vec::new();
        }
        if offset == 0 && !self.arriving.get(&its).is_some_and(same) {
            // Taken only if newer than what is here, as a whole file would be.
            let mine = self.mine_of(&path, &rel);
            let incoming = ConfigFile { path: path.clone(), modified_ms, hash, deleted: false };
            if mine.as_ref().is_some_and(|m| !newer(&incoming, m)) || (mine.is_none() && self.kept_off_the_list(&rel, modified_ms)) {
                return Vec::new();
            }
            // (Another version that was arriving on this link: its other end has this one now.)
            self.arriving.remove(&its);
            let Some(place) = self.make_place(&rel) else { return Vec::new() };
            match Beside::of(&place) {
                Ok(beside) => drop(self.arriving.insert(its.clone(), Arriving { modified_ms, hash, total, received: 0, beside })),
                Err(e) => {
                    log::warn!("settings: could not write {path}: {e}");
                    self.unsettled.push(path);
                    return Vec::new();
                }
            }
        }
        // (Or it is of a version that this end has let go of for the one that is arriving.)
        let Some(coming) = self.arriving.get_mut(&its).filter(|coming| same(coming)) else { return Vec::new() };
        if coming.received != offset || bytes.is_empty() {
            // A piece missed: what there is of it is let go, and it is asked for again.
            self.arriving.remove(&its);
            self.unsettled.push(path);
            return Vec::new();
        }
        if let Err(e) = coming.beside.file.write_all(&bytes) {
            log::warn!("settings: could not keep a piece of {path}: {e}");
            self.arriving.remove(&its);
            self.unsettled.push(path);
            return Vec::new();
        }
        coming.received = offset + bytes.len() as u64;
        if coming.received < total {
            return vec![ConfigSync::More { path, modified_ms, hash, offset: coming.received }];
        }
        let Some(Arriving { beside, .. }) = self.arriving.remove(&its) else { return Vec::new() };
        if std::fs::read(&beside.at).ok().is_none_or(|b| b.len() as u64 != total || !hash_matches(&b, hash)) {
            log::warn!("settings: {path} did not arrive as it was sent; let go");
            self.unsettled.push(path);
            return Vec::new();
        }
        match beside.put(&full, Some(modified_ms)) {
            Ok(()) => {
                log::info!("settings: took {path} from the other end ({total} bytes, in pieces)");
                self.agreed.push(ConfigFile { path: path.clone(), modified_ms, hash, deleted: false });
                self.hashes.insert(path.clone(), (total, modified_ms, hash));
                self.is_here(&path);
            }
            Err(e) => {
                log::warn!("settings: could not write {path}: {e}");
                self.unsettled.push(path);
            }
        }
        Vec::new()
    }

    /// Whether this version of a file is here, or a newer one or its deletion: by a look at that file alone, as
    /// each piece of one that is arriving asks it.
    fn is_here_already(&mut self, path: &str, full: &Path, modified_ms: u64, hash: u64) -> bool {
        if self.state.deleted.get(path).is_some_and(|at| *at >= modified_ms) {
            return true;
        }
        let Some(meta) = std::fs::metadata(full).ok().filter(|meta| meta.is_file()) else { return false };
        let file = |modified_ms, hash| ConfigFile { path: String::new(), modified_ms, hash, deleted: false };
        // (By the rule that it was asked for by: `newer`.)
        self.version_of(path, full, &meta).is_none_or(|(at, holds)| !newer(&file(modified_ms, hash), &file(self.said_of(path, at, holds), holds)))
    }

    /// What the other end said, and what to say back. Decided on the folder as it is now, not on
    /// the last look ([`Sync::scan`]), and none is kept after: a file another program wrote a
    /// moment ago, whose change the watch has yet to tell, is not overwritten with an older one,
    /// and what this takes or deletes is not then missed -- a file taken, missing from a look made
    /// before, would be taken for one deleted here.
    ///
    /// What the other end reads is heard here: a manifest says whether it reads `Changes`, and is
    /// answered, when it does, with an empty one, which tells it that this end does too (a host
    /// says no manifest of its own when a session's link opens). A `Changes` heard says so too.
    /// The word a held end opens with, an empty `Want`, says nothing of it: what it reads is
    /// forgotten until it says.
    pub fn handle(&mut self, message: ConfigSync) -> Vec<ConfigSync> {
        self.handle_from(LinkKey::Session, message)
    }

    /// The same, from side link `link`.
    pub fn handle_on(&mut self, link: u64, message: ConfigSync) -> Vec<ConfigSync> {
        self.handle_from(LinkKey::Side(link), message)
    }

    fn handle_from(&mut self, key: LinkKey, message: ConfigSync) -> Vec<ConfigSync> {
        // Held: let go; it comes again after the manifest said once the hold has gone.
        if self.held() {
            return Vec::new();
        }
        let reads = match &message {
            ConfigSync::Manifest { reads_changes, .. } => Some(*reads_changes),
            ConfigSync::Changes { .. } => Some(true),
            ConfigSync::Want { paths } if paths.is_empty() => Some(false),
            _ => None,
        };
        // (A side link's account begins at its hello, and is not made again after it ended.)
        let peer = if key == LinkKey::Session { Some(self.peers.entry(key).or_default()) } else { self.peers.get_mut(&key) };
        if let (Some(reads), Some(peer)) = (reads, peer) {
            peer.reads_changes = reads;
        }
        let tell = matches!(message, ConfigSync::Manifest { reads_changes: true, .. });
        // The other end said what it has, all of it (each file compared here and sent or asked
        // for), or what changed there (what did not arrive before is said again with it).
        let whole = matches!(message, ConfigSync::Manifest { .. });
        let changes = match (&message, self.peers.get_mut(&key)) {
            (ConfigSync::Changes { files }, Some(peer)) => {
                files.iter().fold(false, |new, f| peer.heard.insert(f.path.clone(), f.clone()).as_ref() != Some(f) || new)
            }
            _ => false,
        };
        self.looked = None;
        let mut replies = self.take(key, message);
        self.looked = None;
        // What the other end has just shown it has, as this end has it too, is not said to it
        // again: a file taken from it, a deletion, what both had already.
        let agreed = std::mem::take(&mut self.agreed);
        let failed = std::mem::take(&mut self.unsettled);
        let mut again = BTreeSet::new();
        if let Some(peer) = self.peers.get_mut(&key) {
            if let Some(said) = peer.said.as_mut() {
                said.extend(agreed.into_iter().map(|f| (f.path.clone(), f)));
            }
            if whole {
                peer.unsettled.clear();
            } else if changes && peer.reads_changes {
                again = std::mem::take(&mut peer.unsettled);
            }
            peer.unsettled.extend(failed);
        }
        if !again.is_empty() {
            let files: Vec<ConfigFile> = self.manifest().into_iter().filter(|f| again.contains(&f.path)).collect();
            again.retain(|path| !files.iter().any(|f| f.path == *path));
            // What is not here in any version there is nothing to say of: it is asked for.
            if !again.is_empty() {
                replies.push(ConfigSync::Want { paths: again.into_iter().collect() });
            }
            if !files.is_empty() {
                replies.push(ConfigSync::Changes { files });
            }
        }
        if tell {
            replies.push(ConfigSync::Changes { files: Vec::new() });
        }
        if self.unsaved && self.saved.is_none_or(|at| at.elapsed() > NOTED) {
            self.save_state();
        }
        replies
    }

    fn take(&mut self, on: LinkKey, message: ConfigSync) -> Vec<ConfigSync> {
        match message {
            ConfigSync::Manifest { files, .. } => self.take_files(on, files, true),
            ConfigSync::Changes { files } => self.take_files(on, files, false),
            ConfigSync::Want { paths } => {
                let mut sent = Vec::new();
                for path in paths {
                    match self.file_message(&path) {
                        Some(message) => sent.push(message),
                        // Asked for and not sent: said again later ([`Peer::unsettled`]).
                        None if self.ours(&path).is_some() => self.unsettled.push(path),
                        None => {}
                    }
                }
                sent
            }
            ConfigSync::Part { path, modified_ms, hash, total, offset, bytes } => self.take_part(on, path, modified_ms, hash, total, offset, bytes),
            ConfigSync::More { path, modified_ms, hash, offset } => {
                // The next piece, of the version asked for, if it is still the one here.
                let next = self.next_piece(&path, modified_ms, hash, offset);
                if next.is_none() && self.ours(&path).is_some() {
                    // (Not read in this moment, or changed: the other end waits for no more of it than it has, and is told of it again.)
                    self.unsettled.push(path);
                }
                next.into_iter().collect()
            }
            ConfigSync::File { path, modified_ms, bytes } => self.take_file(path, modified_ms, bytes),
        }
    }

    /// The other end's files: all of them (`whole`, a manifest), and what is here and not there
    /// is sent; or what changed there (`Changes`), and what is not in it is nothing to go by.
    fn take_files(&mut self, on: LinkKey, files: Vec<ConfigFile>, whole: bool) -> Vec<ConfigSync> {
        let mine: BTreeMap<String, ConfigFile> = self.manifest().into_iter().map(|f| (f.path.clone(), f)).collect();
        let theirs: BTreeMap<&str, &ConfigFile> = files.iter().map(|f| (f.path.as_str(), f)).collect();
        let mut want = Vec::new();
        let mut replies = Vec::new();
        for f in &files {
            if safe(&f.path).is_none() {
                continue;
            }
            match mine.get(&f.path) {
                // The same: nothing to do.
                Some(m) if m.deleted == f.deleted && (f.deleted || m.hash == f.hash) => {
                    if !f.deleted {
                        self.same_dated(&f.path, m.hash, dated_ms(m.modified_ms, m.hash), dated_ms(f.modified_ms, f.hash));
                    } else if f.modified_ms > m.modified_ms {
                        // (The later of two deletions: what is put back here is to be newer than both.)
                        self.state.deleted.insert(f.path.clone(), f.modified_ms);
                        self.unsaved = true;
                    }
                    // (Not where it was told another last: it goes by that, once that has come. It is said to be this one again;
                    // and so is a later time of what it holds.)
                    let told = self.peers.get(&on).and_then(|peer| peer.said.as_ref()).and_then(|said| said.get(&f.path));
                    if told == Some(m) || f.modified_ms >= m.modified_ms && told.is_none_or(|told| (told.deleted, told.hash) == (m.deleted, m.hash)) {
                        self.agreed.push(ConfigFile { modified_ms: f.modified_ms.max(m.modified_ms), ..m.clone() });
                    }
                }
                // Newer there: a deletion is taken at once, a file asked for.
                Some(m) if newer(f, m) => {
                    if f.deleted {
                        if self.delete(&f.path, f.modified_ms) {
                            self.agreed.push(f.clone());
                        }
                    } else {
                        want.push(f.path.clone());
                    }
                }
                // Newer here: sent.
                Some(m) => {
                    // (The other end has it empty, of the same moment. One built before `newer` had its rule for that takes
                    // the whole one only if it is later: it is dated so.)
                    if !m.deleted && !f.deleted && f.hash == hash(b"") && f.modified_ms == m.modified_ms {
                        let _ = date_after(&self.place(Path::new(&f.path)), m.modified_ms);
                    }
                    match self.file_message(&f.path) {
                        Some(message) => replies.push(message),
                        None => self.unsettled.push(f.path.clone()),
                    }
                }
                // (Where a link leads.)
                None if self.ours(&f.path).is_none() => {}
                // Here and newer, but not on the list (too large, not readable): kept.
                None if safe(&f.path).is_some_and(|rel| self.kept_off_the_list(&rel, f.modified_ms)) => {}
                // Never had it: the deletion is remembered, so that it is passed on. (Or it is here, and older, and was not seen in this moment:
                // remembered alone, it was one that somebody put back at the next look, which undid the deletion everywhere.)
                None if f.deleted => {
                    if self.delete(&f.path, f.modified_ms) {
                        self.agreed.push(f.clone());
                    }
                }
                None => want.push(f.path.clone()),
            }
        }
        // What is here and not there at all.
        for (path, m) in mine.iter().filter(|_| whole) {
            if !theirs.contains_key(path.as_str()) {
                replies.extend(if m.deleted { Some(ConfigSync::File { path: path.clone(), modified_ms: m.modified_ms, bytes: None }) } else { self.file_message(path) });
            }
        }
        // (One that is arriving on this link already goes on from where it is: the other end had no more of it for a moment.)
        want.retain(|path| {
            let its = theirs[path.as_str()];
            let here = self.arriving.get(&(on, path.clone())).filter(|coming| (coming.modified_ms, coming.hash) == (its.modified_ms, its.hash));
            replies.extend(here.map(|coming| ConfigSync::More { path: path.clone(), modified_ms: its.modified_ms, hash: its.hash, offset: coming.received }));
            here.is_none()
        });
        if !want.is_empty() {
            replies.insert(0, ConfigSync::Want { paths: want });
        }
        replies
    }

    /// One file of the other end's, or its deletion: taken if it is newer than what is here.
    fn take_file(&mut self, path: String, modified_ms: u64, bytes: Option<Vec<u8>>) -> Vec<ConfigSync> {
        let Some(rel) = self.ours(&path) else { return Vec::new() };
        let mine = self.mine_of(&path, &rel);
        let incoming = ConfigFile { path: path.clone(), modified_ms, hash: bytes.as_deref().map(hash).unwrap_or(0), deleted: bytes.is_none() };
        if mine.as_ref().is_some_and(|m| !newer(&incoming, m)) || (mine.is_none() && self.kept_off_the_list(&rel, modified_ms)) {
            return Vec::new();
        }
        match bytes {
            None => {
                if self.delete(&path, modified_ms) {
                    self.agreed.push(incoming);
                }
            }
            Some(bytes) => {
                if bytes.len() as u64 > LARGEST {
                    return Vec::new();
                }
                // (What is said of it here is to be what was said there: the other end's time, so that it is the same version here.)
                let (holds, its) = (incoming.hash, dated_ms(modified_ms, incoming.hash));
                let Some(place) = self.make_place(&rel) else { return Vec::new() };
                match write_whole(&place, &bytes, Some(its)) {
                    Ok(()) => {
                        log::info!("settings: took {path} from the other end");
                        self.agreed.push(incoming);
                        // Known by what it holds already: not read again to be hashed.
                        self.hashes.insert(path.clone(), (bytes.len() as u64, its, holds));
                        self.is_here(&path);
                    }
                    Err(e) => {
                        log::warn!("settings: could not write {path}: {e}");
                        self.unsettled.push(path);
                    }
                }
            }
        }
        Vec::new()
    }

    /// This file has come.
    fn is_here(&mut self, path: &str) {
        if self.state.deleted.remove(path).is_some() | self.state.known.insert(path.to_string()) {
            self.noted(path);
        }
    }

    /// Into the bin, and out of the oldest of it what no longer fits.
    fn to_bin(&self, path: &str, file: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.bin)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.bin, std::fs::Permissions::from_mode(0o700));
        }
        // (A name that is too long for one is that of a file in a folder, or in folders: each part after the first begins with the same sign.)
        let (mut name, mut part) = (String::new(), 0);
        for c in format!("{}~{}", now_ms(), path.replace('%', "%25").replace('/', "%2F")).chars() {
            if part + c.len_utf8() > LONGEST - 20 {
                name.push_str("/~");
                part = 1;
            }
            name.push(c);
            part += c.len_utf8();
        }
        let kept = self.bin.join(name);
        let _ = std::fs::create_dir_all(kept.parent().unwrap_or(&self.bin));
        if std::fs::rename(file, &kept).is_err() {
            // (The settings may be on another disk than the bin: a link to their folder, or to all of them.)
            copy_whole(file, &kept)?;
            std::fs::remove_file(file)?;
        }
        self.trim_bin();
        Ok(())
    }

    fn trim_bin(&self) {
        let oldest = now_ms().saturating_sub(BIN_DAYS * 24 * 60 * 60 * 1000);
        let mut kept = self.in_bin();
        let mut total: u64 = kept.iter().map(|k| k.bytes).sum();
        kept.sort_by_key(|k| k.deleted_ms);
        for k in kept {
            if k.deleted_ms < oldest || total > BIN_BYTES {
                total = total.saturating_sub(k.bytes);
                let _ = std::fs::remove_file(self.bin.join(&k.name));
                Path::new(&k.name).ancestors().skip(1).filter(|folder| *folder != Path::new("")).for_each(|folder| drop(std::fs::remove_dir(self.bin.join(folder))));
            }
        }
    }

    /// What is in the bin, newest first.
    pub fn in_bin(&self) -> Vec<Binned> {
        let (mut kept, mut folders) = (Vec::new(), vec![String::new()]);
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(self.bin.join(&folder)).into_iter().flatten().flatten() {
                let name = format!("{folder}{}", entry.file_name().to_string_lossy());
                let Ok(meta) = entry.metadata() else { continue };
                if meta.is_dir() {
                    folders.push(name + "/");
                    continue;
                }
                let whole = name.replace("/~", "");
                let Some((Ok(deleted_ms), path)) = whole.split_once('~').map(|(ms, path)| (ms.parse(), path)) else { continue };
                kept.push(Binned { deleted_ms, path: path.replace("%2F", "/").replace("%25", "%"), bytes: meta.len(), name });
            }
        }
        kept.sort_by_key(|k| std::cmp::Reverse(k.deleted_ms));
        kept
    }

    /// Put the newest copies of every file deleted at or after `since_ms` back, or only those whose
    /// path starts with `prefix`, and give them the time now: so they are the newest version on
    /// every machine, and the deletion is undone there too. Says how many came back.
    pub fn restore(&mut self, since_ms: u64, prefix: &str) -> usize {
        let mut seen = BTreeSet::new();
        let mut back = 0;
        for k in self.in_bin() {
            if k.deleted_ms < since_ms || !k.path.starts_with(prefix) || !seen.insert(k.path.clone()) {
                continue;
            }
            let Some(rel) = self.ours(&k.path).filter(|rel| !self.place(rel).is_file()) else { continue };
            let Some(full) = self.make_place(&rel) else { continue };
            // (Half of it, where the disk was full or the program ended, was the newest version everywhere, and was there already when it was
            // asked for again.)
            if let Err(e) = copy_whole(&self.bin.join(&k.name), &full) {
                log::warn!("settings: could not put {} back: {e}", k.path);
                continue;
            }
            // By the time of the deletion, which may be from a clock ahead of this one, it would be the older.
            let deleted = self.state.deleted.remove(&k.path).unwrap_or(0);
            let _ = date_after(&full, deleted.max(now_ms()));
            self.state.known.insert(k.path.clone());
            self.noted(&k.path);
            back += 1;
        }
        self.save_state();
        // Looked at anew: what came back is here now, whatever the watch has told yet.
        self.looked = None;
        back
    }

    /// The other end's deletion, made here. Whether it could be: a file that stays, in a folder that may not be written
    /// in, is not remembered as deleted -- the next look would find it here again, for one that somebody put back.
    fn delete(&mut self, path: &str, at: u64) -> bool {
        if let Some(rel) = safe(path) {
            let file = self.place(&rel);
            let there = match std::fs::metadata(&file) {
                Ok(meta) => meta.is_file() && self.by_its_name(&rel),
                // (Nobody can say in this moment: it is asked for again.)
                Err(e) if !is_gone(&e) => {
                    log::warn!("settings: {path} was deleted at the other end, and could not be looked at here: {e}");
                    self.unsettled.push(path.to_string());
                    return false;
                }
                Err(_) => false,
            };
            if there {
                match self.to_bin(path, &file) {
                    Ok(()) => log::info!("settings: {path} was deleted at the other end; a copy is in the bin"),
                    Err(e) => {
                        log::warn!("settings: {path} was deleted at the other end, and could not be kept: {e}");
                        if std::fs::remove_file(&file).is_err() && file.is_file() {
                            self.unsettled.push(path.to_string());
                            return false;
                        }
                    }
                }
            }
            if let Some((_, was, _)) = self.hashes.get(path) {
                self.was.insert(path.to_string(), *was);
            }
            self.state.known.remove(path);
            self.state.deleted.insert(path.to_string(), at);
            self.noted(path);
        }
        true
    }
}

fn hash_matches(bytes: &[u8], h: u64) -> bool {
    hash(bytes) == h
}

/// Whether `a` is a newer version than `b`: later, or at the same moment the larger hash, so
/// that both ends make the same choice.
///
/// **At the same moment, a file with nothing in it is not the newer of the two**: it is what a machine that lost its power
/// has of the one that it was writing, by its name and time, and by its hash it was the newer four times in five.
fn newer(a: &ConfigFile, b: &ConfigFile) -> bool {
    let version = |f: &ConfigFile| (f.modified_ms, f.deleted || f.hash != hash(b""), f.hash);
    version(a) > version(b)
}

/// The time that a file is said to have: its own, and for **an empty one a millisecond less**. An end built before [`newer`] had
/// its rule for those goes by the hash, by which the empty one of the same moment took the place of the whole one there, too.
fn said_ms(modified_ms: u64, holds: u64) -> u64 {
    modified_ms.saturating_sub(u64::from(holds == hash(b"")))
}

/// The time of a file that is said to have this one: what [`said_ms`] was told.
fn dated_ms(said_ms: u64, holds: u64) -> u64 {
    said_ms.saturating_add(u64::from(holds == hash(b"")))
}

#[cfg(test)]
mod histories;
#[cfg(test)]
mod release;
#[cfg(test)]
mod versions;
#[cfg(test)]
mod world;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// **A test's folder, taken away when the test ends, passed or failed** (as 920cd0f1 did for the other
    /// crates): a run of these tests left 28 of them in TMPDIR, 70 MB.
    pub(crate) struct Dir(pub(crate) PathBuf);

    impl Dir {
        /// A folder of this name for this run, empty.
        pub(crate) fn fresh(prefix: &str, name: &str) -> Dir {
            let dir = std::env::temp_dir().join(format!("{prefix}-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            Dir(dir)
        }
    }

    impl std::ops::Deref for Dir {
        type Target = PathBuf;
        fn deref(&self) -> &PathBuf {
            &self.0
        }
    }

    impl AsRef<Path> for Dir {
        fn as_ref(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    pub(crate) fn end(name: &str) -> (Sync, Dir) {
        let dir = Dir::fresh("spatiand-sync", name);
        (Sync::open_with(dir.join("apps"), dir.join("local"), false), dir)
    }

    #[test]
    fn a_figure_travels_and_a_changed_file_is_seen() {
        // A pal's figure of several megabytes is a setting like any other.
        let (mut a, dir_a) = end("figure-a");
        let (mut b, dir_b) = end("figure-b");
        let figure: Vec<u8> = (0..10u32 << 20).map(|i| (i % 251) as u8).collect();
        std::fs::create_dir_all(dir_a.join("apps/assistant/pals/her")).unwrap();
        std::fs::write(dir_a.join("apps/assistant/pals/her/figure.glb"), &figure).unwrap();
        converse(&mut a, &mut b);
        assert_eq!(std::fs::read(dir_b.join("apps/assistant/pals/her/figure.glb")).unwrap(), figure);
        // Looked at again with nothing changed, it is the same; changed, it is seen as changed --
        // its hash remembered by its size and time, not taken for the old one.
        let before = a.manifest();
        assert_eq!(a.manifest(), before);
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(dir_a.join("apps/assistant/pals/her/figure.glb"), b"smaller now").unwrap();
        let after = a.manifest();
        let was = before.iter().find(|f| f.path.ends_with("figure.glb")).unwrap();
        let now = after.iter().find(|f| f.path.ends_with("figure.glb")).unwrap();
        assert_ne!(was.hash, now.hash);
        converse(&mut a, &mut b);
        assert_eq!(std::fs::read(dir_b.join("apps/assistant/pals/her/figure.glb")).unwrap(), b"smaller now");
    }

    #[test]
    fn a_large_file_travels_in_pieces_one_asked_at_a_time() {
        let (mut a, dir_a) = end("pieces-a");
        let (mut b, dir_b) = end("pieces-b");
        let big: Vec<u8> = (0..(3 * PART + 1234) as u32).map(|i| (i % 253) as u8).collect();
        std::fs::write(dir_a.join("apps/big.bin"), &big).unwrap();
        // The first piece is what is sent when it is asked for; each after it only when asked.
        let mut to_b = a.handle(ConfigSync::Want { paths: vec!["big.bin".into()] });
        assert!(matches!(to_b.as_slice(), [ConfigSync::Part { offset: 0, .. }]));
        let mut pieces = 0;
        while let Some(m) = to_b.pop() {
            pieces += 1;
            let asked = b.handle(m);
            assert!(asked.len() <= 1, "one piece asked for at a time");
            for q in asked {
                assert!(matches!(q, ConfigSync::More { .. }));
                to_b.extend(a.handle(q));
            }
        }
        assert_eq!(pieces, 4);
        assert_eq!(std::fs::read(dir_b.join("apps/big.bin")).unwrap(), big);
        let left = names_in(&dir_b.join("apps"));
        assert_eq!(left, vec!["big.bin".to_string()], "nothing left beside it");
        assert_eq!(b.manifest().iter().find(|f| f.path == "big.bin").map(|f| f.hash), Some(hash(&big)));
    }

    /// **Two of this process's `Sync`s taking the same file at once each take it whole**, as a room had them
    /// until it had one for all its links ([`shared`]; those are the test below's): one for its session with a
    /// host and one for its side links, on the same folder, both sent what the host has new. They wrote it beside it under
    /// one name: the pieces of a figure arriving on both were put one after the other in one
    /// file, and neither arrived ("did not arrive as it was sent"); a small file, one of the two
    /// renames found the other's gone ("could not write ...: No such file or directory", seen in a
    /// session's real run, 2026-12-24).
    #[test]
    fn two_syncs_on_one_folder_each_take_a_file_whole() {
        let (mut a, dir_a) = end("both-a");
        let (mut b1, dir_b) = end("both-b");
        let mut b2 = Sync::open_with(dir_b.join("apps"), dir_b.join("local"), false);
        let big: Vec<u8> = (0..(2 * PART + 77) as u32).map(|i| (i % 249) as u8).collect();
        std::fs::create_dir_all(dir_a.join("apps/assistant/pals/her")).unwrap();
        std::fs::write(dir_a.join("apps/assistant/pals/her/figure.glb"), &big).unwrap();
        let want = || ConfigSync::Want { paths: vec!["assistant/pals/her/figure.glb".into()] };
        // Asked for on both links; each piece to one, then to the other.
        let mut to_b1 = a.handle(want());
        let mut to_b2 = a.handle(want());
        while !to_b1.is_empty() || !to_b2.is_empty() {
            let asked1: Vec<ConfigSync> = to_b1.drain(..).flat_map(|m| b1.handle(m)).collect();
            let asked2: Vec<ConfigSync> = to_b2.drain(..).flat_map(|m| b2.handle(m)).collect();
            to_b1 = asked1.into_iter().flat_map(|m| a.handle(m)).collect();
            to_b2 = asked2.into_iter().flat_map(|m| a.handle(m)).collect();
        }
        let took = std::fs::read(dir_b.join("apps/assistant/pals/her/figure.glb")).ok();
        assert!(took.as_ref() == Some(&big), "took {:?} bytes of {}", took.map(|t| t.len()), big.len());
        assert_eq!(names_in(&dir_b.join("apps/assistant/pals/her")), ["figure.glb"], "nothing left beside it");
        let _ = std::fs::remove_dir_all(dir_a);
        let _ = std::fs::remove_dir_all(dir_b);
    }

    /// What a machine says on two links, or on one after the other, for the tests of pieces: a figure larger than one message.
    fn figure(dir: &Path, seed: u32, ms: u64) -> Vec<u8> {
        let big: Vec<u8> = (0..(3 * PART + 77) as u32).map(|i| (i % 249) as u8 ^ seed as u8).collect();
        let full = dir.join("apps/figure.glb");
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(&full, &big).unwrap();
        std::fs::OpenOptions::new().write(true).open(&full).unwrap().set_modified(UNIX_EPOCH + std::time::Duration::from_millis(ms)).unwrap();
        big
    }

    /// What is in this folder, but for a share's own, where these tests are on one: of a file that went while it was open, and gone a moment later.
    pub(crate) fn names_in(folder: &Path) -> Vec<String> {
        let names = std::fs::read_dir(folder).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned());
        let mut names: Vec<String> = names.filter(|name| !name.starts_with(".nfs")).collect();
        names.sort();
        names
    }

    fn beside(dir: &Path) -> Vec<String> {
        names_in(&dir.join("apps"))
    }

    fn asked_for() -> ConfigSync {
        ConfigSync::Want { paths: vec!["figure.glb".into()] }
    }

    /// **A large file cut off by a link that ends arrives on the next one**, whichever way it was going: at a room or
    /// a Mac, whose links have a number each, and at a host, whose session has none.
    #[test]
    fn a_large_file_cut_off_by_a_link_that_ends_arrives_on_the_next() {
        let (mut from, dir_from) = end("cut-off-from");
        let big = figure(&dir_from, 0, now_ms() - 60_000);
        let (to, dir_to) = end("cut-off-to");
        let to = Arc::new(Mutex::new(to));
        // A link of a program that has several.
        let link = Link::new(to.clone());
        link.hello();
        let first = from.handle(asked_for()).pop().unwrap();
        assert!(matches!(link.handle(first).as_slice(), [ConfigSync::More { .. }]));
        assert_eq!(beside(&dir_to).len(), 1, "one piece of it is here");
        drop(link);
        assert_eq!(beside(&dir_to), Vec::<String>::new(), "and is let go of with the link");
        let link = Link::new(to.clone());
        let mut at_from: Vec<ConfigSync> = vec![link.hello()];
        for _ in 0..12 {
            let at_to: Vec<ConfigSync> = at_from.drain(..).flat_map(|m| from.handle(m)).collect();
            at_from = at_to.into_iter().flat_map(|m| link.handle(m)).collect();
        }
        assert!(std::fs::read(dir_to.join("apps/figure.glb")).ok().as_ref() == Some(&big), "it did not arrive on the next link");
        assert_eq!(beside(&dir_to), ["figure.glb"]);
        // A host's session.
        let (mut host, dir_host) = end("cut-off-host");
        let first = from.handle(asked_for()).pop().unwrap();
        assert_eq!(host.handle(first).len(), 1);
        host.session_left();
        let mut at_host: Vec<ConfigSync> = vec![from.hello()];
        for _ in 0..12 {
            at_host = at_host.drain(..).flat_map(|m| host.handle(m)).collect::<Vec<_>>().into_iter().flat_map(|m| from.handle(m)).collect();
        }
        assert!(std::fs::read(dir_host.join("apps/figure.glb")).ok().as_ref() == Some(&big), "it did not arrive from the next session");
    }

    /// **One large file on two links at once**: the same on both is there once the first has brought it, and no more of
    /// it is asked for on the other; the first gone, the other brings it. Of two versions the newer stays, whichever
    /// is there first, and neither is in the other's way.
    #[test]
    fn a_large_file_on_two_links_arrives_and_the_newer_of_two_stays() {
        let (mut older, dir_older) = end("two-links-older");
        let (mut newer, dir_newer) = end("two-links-newer");
        let old = figure(&dir_older, 0, now_ms() - 60_000);
        let new = figure(&dir_newer, 7, now_ms() - 30_000);
        // (Whether both send the older one; how many pieces ahead the first is; whether that is the newer one's; and
        // whether the first link goes after its first piece.)
        for (n, (same, ahead, newer_first, goes)) in
            [(true, 0, false, false), (true, 2, false, false), (true, 1, false, true), (false, 0, false, false), (false, 0, true, false), (false, 2, true, false), (false, 2, false, false)].into_iter().enumerate()
        {
            let (to, dir_to) = end(&format!("two-links-to-{n}"));
            let to = Arc::new(Mutex::new(to));
            let mut links = [Some(Link::new(to.clone())), Some(Link::new(to.clone()))];
            links.iter().flatten().for_each(|link| {
                link.hello();
            });
            let sends_newer = |i: usize| !same && (i == 0) == newer_first;
            let mut asked = [vec![asked_for()], vec![asked_for()]];
            let mut pieces = [0, 0];
            for round in 0..14 {
                for i in 0..2 {
                    if i == 1 && round < ahead {
                        continue;
                    }
                    let Some(link) = &links[i] else { continue };
                    let from = if sends_newer(i) { &mut newer } else { &mut older };
                    for m in std::mem::take(&mut asked[i]).into_iter().flat_map(|m| from.handle(m)).collect::<Vec<_>>() {
                        pieces[i] += 1;
                        asked[i].extend(link.handle(m));
                    }
                }
                if goes {
                    links[0] = None;
                }
            }
            let is = std::fs::read(dir_to.join("apps/figure.glb")).ok();
            assert!(is.as_ref() == Some(if same { &old } else { &new }), "case {n}: {:?} bytes, the older one {}", is.as_ref().map(Vec::len), is.as_ref() == Some(&old));
            assert_eq!(beside(&dir_to), ["figure.glb"], "case {n}: nothing is left beside it");
            assert!(to.lock().unwrap().arriving.is_empty());
            if same && ahead == 2 {
                assert!(pieces[1] < 4, "case {n}: {pieces:?}, once it is here it is not asked for");
            }
        }
    }

    #[test]
    fn a_file_changed_while_it_travels_is_not_taken_half() {
        let (mut a, dir_a) = end("changed-a");
        let (mut b, dir_b) = end("changed-b");
        let first: Vec<u8> = vec![1u8; (2 * PART + 10) as usize];
        std::fs::write(dir_a.join("apps/big.bin"), &first).unwrap();
        let part = a.handle(ConfigSync::Want { paths: vec!["big.bin".into()] }).pop().unwrap();
        let more = b.handle(part).pop().unwrap();
        // Changed at the sending end before the next piece is asked for.
        std::thread::sleep(std::time::Duration::from_millis(20));
        let second: Vec<u8> = vec![2u8; (2 * PART + 99) as usize];
        std::fs::write(dir_a.join("apps/big.bin"), &second).unwrap();
        assert!(a.handle(more).is_empty(), "no piece of another version");
        assert!(!dir_b.join("apps/big.bin").exists());
        // The next look brings the new one, whole.
        converse(&mut a, &mut b);
        assert_eq!(std::fs::read(dir_b.join("apps/big.bin")).unwrap(), second);
    }

    #[test]
    fn a_file_too_large_to_send_is_not_a_deletion() {
        let (mut a, dir) = end("large");
        let file = dir.join("apps/grown.json");
        std::fs::write(&file, b"small").unwrap();
        a.manifest();
        std::fs::write(&file, vec![0u8; (LARGEST + 1) as usize]).unwrap();
        let files = a.manifest();
        assert!(files.iter().all(|f| !f.deleted), "it would have been deleted on every machine");
    }

    /// **A file here that is not on the list -- too large to send, or not readable -- is not
    /// overwritten by an older copy from the other end**: it left the list neither deleted nor
    /// here, so the whole manifest is said, and the other end answers with its copy, which is the
    /// older. It was taken over the newer file here, and the owner's version lost.
    #[test]
    fn a_file_here_off_the_list_is_not_overwritten_by_an_older_copy() {
        let (mut a, dir_a) = end("off-list-a");
        let (mut b, dir_b) = end("off-list-b");
        write_at(&dir_a, "assistant/pals/p/figure.glb", "small", now_ms() - 60_000);
        let mut x = At { sync: &mut a, link: Some(1), old: false };
        let mut y = At { sync: &mut b, link: Some(1), old: false };
        open(&mut x, &mut y);
        assert!(dir_b.join("apps/assistant/pals/p/figure.glb").exists());
        let figure = dir_a.join("apps/assistant/pals/p/figure.glb");
        std::fs::write(&figure, vec![7u8; (LARGEST + 1) as usize]).unwrap();
        let (by_a, _) = tick(&mut x, &mut y);
        assert_eq!(by_a.manifests, 1, "said whole: {by_a:?}");
        assert_eq!(std::fs::metadata(&figure).unwrap().len(), LARGEST + 1, "the larger, newer one here was overwritten");
        // Nor deleted by an older deletion, said either way.
        let path = "assistant/pals/p/figure.glb".to_string();
        x.handle(ConfigSync::File { path: path.clone(), modified_ms: now_ms() - 30_000, bytes: None });
        x.handle(ConfigSync::Changes { files: vec![ConfigFile { path: path.clone(), modified_ms: now_ms() - 30_000, hash: 0, deleted: true }] });
        assert_eq!(std::fs::metadata(&figure).map(|m| m.len()).ok(), Some(LARGEST + 1), "deleted by an older deletion");
        assert!(!x.sync.state.deleted.contains_key(&path));
        // An older copy only: a newer one from there is still taken over it.
        write_at(&dir_b, "assistant/pals/p/figure.glb", "smaller, newer", now_ms() + 60_000);
        tick(&mut x, &mut y);
        assert_eq!(std::fs::read_to_string(&figure).unwrap(), "smaller, newer");
        let _ = std::fs::remove_dir_all(dir_a);
        let _ = std::fs::remove_dir_all(dir_b);
    }

    #[test]
    fn most_of_the_folder_gone_at_once_is_no_deletion() {
        let (mut a, dir) = end("most");
        for i in 0..10 {
            std::fs::write(dir.join(format!("apps/{i}.json")), b"x").unwrap();
        }
        a.manifest();
        for i in 0..9 {
            std::fs::remove_file(dir.join(format!("apps/{i}.json"))).unwrap();
        }
        assert!(a.manifest().iter().all(|f| !f.deleted), "a folder not mounted would delete everywhere");
        // One gone, on purpose, still is.
        let (mut b, dir) = end("one");
        for i in 0..10 {
            std::fs::write(dir.join(format!("apps/{i}.json")), b"x").unwrap();
        }
        b.manifest();
        std::fs::remove_file(dir.join("apps/3.json")).unwrap();
        assert_eq!(b.manifest().iter().filter(|f| f.deleted).count(), 1);
    }

    /// **Most of the folder gone at once stays no deletion while its copies come back one by one**:
    /// the other end sends them back, one message each, and this end looks at its folder before
    /// each it takes. With 9 of 10 gone the guard held; with 2 of them back, 7 gone of 10 was under
    /// [`MANY_GONE`], and the 7 still to come were taken for deletions -- timed now, newer than the
    /// copies on their way, which were then refused, and said to the other end, which deleted its
    /// own: the owner's files gone from every machine. One by one, a look between each, as a link
    /// does; and the end looking at its folder again after a restart halfway.
    #[test]
    fn most_of_the_folder_gone_stays_no_deletion_as_its_copies_come_back() {
        let (mut a, dir_a) = end("most-back-a");
        let (mut b, dir_b) = end("most-back-b");
        for i in 0..10 {
            write_at(&dir_a, &format!("assistant/chats/{i}.json"), &format!("chat {i}"), now_ms() - 60_000);
        }
        {
            let mut x = At { sync: &mut a, link: Some(1), old: false };
            let mut y = At { sync: &mut b, link: Some(1), old: false };
            open(&mut x, &mut y);
        }
        assert!((0..10).all(|i| dir_b.join(format!("apps/assistant/chats/{i}.json")).exists()));
        for i in 0..9 {
            std::fs::remove_file(dir_a.join(format!("apps/assistant/chats/{i}.json"))).unwrap();
        }
        // What is here, said whole (9 left the list neither deleted nor here), and the other end's
        // copies in answer: one message each.
        let said = a.changed_on(1).expect("said");
        assert!(matches!(&said, ConfigSync::Manifest { files, .. } if files.iter().all(|f| !f.deleted)), "{said:?}");
        let copies: Vec<ConfigSync> = b.handle_on(1, said).into_iter().filter(|m| matches!(m, ConfigSync::File { .. })).collect();
        assert_eq!(copies.len(), 9);
        for copy in copies {
            let back = a.handle_on(1, copy);
            let mut x = At { sync: &mut a, link: Some(1), old: false };
            let mut y = At { sync: &mut b, link: Some(1), old: false };
            talk(&mut x, &mut y, back, vec![]);
            tick(&mut x, &mut y);
        }
        for (end, sync, dir) in [("this end", &mut a, &dir_a), ("the other", &mut b, &dir_b)] {
            let gone: Vec<String> = sync.manifest().into_iter().filter(|f| f.deleted).map(|f| f.path).collect();
            assert!(gone.is_empty(), "{end} took {gone:?} for deleted");
            for i in 0..10 {
                assert_eq!(std::fs::read_to_string(dir.join(format!("apps/assistant/chats/{i}.json"))).ok().as_deref(), Some(format!("chat {i}").as_str()), "{end}: chat {i}");
            }
        }
        // The same, the end restarted after 2 of them came back (a backup put back by hand, a
        // folder mounted again in part): what the guard held is held still.
        let (mut c, dir_c) = end("most-back-c");
        for i in 0..10 {
            write_at(&dir_c, &format!("{i}.json"), "x", now_ms() - 60_000);
        }
        c.manifest();
        for i in 0..9 {
            std::fs::remove_file(dir_c.join(format!("apps/{i}.json"))).unwrap();
        }
        assert!(c.manifest().iter().all(|f| !f.deleted));
        drop(c);
        let mut c = Sync::open_with(dir_c.join("apps"), dir_c.join("local"), false);
        for i in 0..2 {
            write_at(&dir_c, &format!("{i}.json"), "x", now_ms() - 60_000);
        }
        let gone: Vec<String> = c.manifest().into_iter().filter(|f| f.deleted).map(|f| f.path).collect();
        assert!(gone.is_empty(), "after a restart, {gone:?} taken for deleted");
        // And one deleted on purpose after it is a deletion, as ever.
        std::thread::sleep(std::time::Duration::from_millis(3));
        std::fs::remove_file(dir_c.join("apps/9.json")).unwrap();
        assert_eq!(c.manifest().into_iter().filter(|f| f.deleted).map(|f| f.path).collect::<Vec<_>>(), vec!["9.json".to_string()]);
        for dir in [dir_a, dir_b, dir_c] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn a_deletion_from_elsewhere_can_be_undone_everywhere() {
        let (mut a, dir_a) = end("bin-a");
        let (mut b, dir_b) = end("bin-b");
        std::fs::create_dir_all(dir_a.join("apps/some")).unwrap();
        std::fs::write(dir_a.join("apps/some/thing.json"), b"precious").unwrap();
        converse(&mut a, &mut b);
        assert!(dir_b.join("apps/some/thing.json").exists());
        // A deletion is timed to the millisecond it is noticed in, and at the very millisecond
        // the file was written the file is the newer of the two: as fast as this test runs
        // on a warm machine, which failed it about every other run.
        std::thread::sleep(std::time::Duration::from_millis(3));
        std::fs::remove_file(dir_a.join("apps/some/thing.json")).unwrap();
        converse(&mut a, &mut b);
        assert!(!dir_b.join("apps/some/thing.json").exists());
        let kept = b.in_bin();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].path, "some/thing.json");
        assert_eq!(b.restore(0, ""), 1);
        std::thread::sleep(std::time::Duration::from_millis(5));
        converse(&mut a, &mut b);
        assert_eq!(std::fs::read(dir_a.join("apps/some/thing.json")).unwrap(), b"precious");
    }

    #[test]
    fn the_bin_keeps_to_its_size() {
        let (a, dir) = end("trim");
        std::fs::create_dir_all(&a.bin).unwrap();
        let old = now_ms() - (BIN_DAYS + 1) * 24 * 60 * 60 * 1000;
        std::fs::write(a.bin.join(format!("{old}~old.json")), b"x").unwrap();
        std::fs::File::create(a.bin.join(format!("{}~big.json", now_ms() - 5))).unwrap().set_len(BIN_BYTES + 1).unwrap();
        std::fs::write(dir.join("apps/new.json"), b"y").unwrap();
        a.to_bin("new.json", &dir.join("apps/new.json")).unwrap();
        let names: Vec<String> = a.in_bin().into_iter().map(|k| k.path).collect();
        assert_eq!(names, vec!["new.json"], "too old and too much go; the newest stays");
    }

    /// Let two ends talk until neither has anything to say.
    /// **A held end says nothing and takes nothing, and says everything once it is not**
    /// (`SPATIAND_SYNC_HOLD`, for a rig): a host keeps a chat the device has not got, the device a
    /// setting the host has not, for as long as the hold is there -- nothing of either goes, not
    /// even ahead of a manifest, and what the other end says is let go. The hold gone, the next
    /// look says the manifest anew, nothing having changed, and both ends come to the same files.
    #[test]
    fn a_held_end_says_and_takes_nothing_and_says_everything_once_it_is_not() {
        let (mut host, dir_host) = end("held-host");
        let (mut device, dir_device) = end("held-device");
        let hold = dir_host.join("apps/.sync-hold");
        host.hold = Some(hold.clone());
        write_at(&dir_host, "assistant/chats/trip.json", "{\"id\":\"trip\"}", now_ms() - 5_000);
        write_at(&dir_device, "ai.json", "{\"hemera\":\"here\"}", now_ms() - 5_000);
        std::fs::write(&hold, b"").unwrap();
        // Held: its first word asks for nothing, it says nothing and sends nothing ahead...
        assert_eq!(host.hello(), ConfigSync::Want { paths: Vec::new() });
        assert_eq!(host.changed(), None);
        assert!(host.files_since(0, "assistant").is_empty());
        // ...and what the other end says, whole files among it, is let go.
        let said = device.hello();
        assert!(host.handle(said).is_empty());
        assert!(host.handle(ConfigSync::File { path: "ai.json".into(), modified_ms: now_ms(), bytes: Some(b"{}".to_vec()) }).is_empty());
        converse(&mut host, &mut device);
        assert!(!dir_device.join("apps/assistant/chats/trip.json").exists(), "the chat went while held");
        assert!(!dir_host.join("apps/ai.json").exists(), "a file was taken while held");
        // The hold gone: the manifest said anew, nothing having changed, and the two the same.
        std::fs::remove_file(&hold).unwrap();
        let mut to_device: Vec<ConfigSync> = host.changed().into_iter().collect();
        assert!(matches!(to_device.as_slice(), [ConfigSync::Manifest { .. }]), "{to_device:?}");
        for _ in 0..10 {
            let back: Vec<ConfigSync> = to_device.drain(..).flat_map(|m| device.handle(m)).collect();
            to_device = back.into_iter().flat_map(|m| host.handle(m)).collect();
        }
        assert_eq!(std::fs::read_to_string(dir_device.join("apps/assistant/chats/trip.json")).unwrap(), "{\"id\":\"trip\"}");
        assert_eq!(std::fs::read_to_string(dir_host.join("apps/ai.json")).unwrap(), "{\"hemera\":\"here\"}");
        // (The hold itself, a name with a dot, is never carried.)
        assert!(!dir_device.join("apps/.sync-hold").exists());
    }

    pub(crate) fn converse(a: &mut Sync, b: &mut Sync) {
        let mut to_b = vec![a.hello()];
        let mut to_a = vec![b.hello()];
        // A large file is a piece a round.
        for _ in 0..400 {
            let mut next_a = Vec::new();
            for m in to_b.drain(..) {
                next_a.extend(b.handle(m));
            }
            let mut next_b = Vec::new();
            for m in to_a.drain(..) {
                next_b.extend(a.handle(m));
            }
            to_a = next_a;
            to_b = next_b;
            if to_a.is_empty() && to_b.is_empty() {
                break;
            }
        }
    }

    pub(crate) fn write_at(dir: &Path, path: &str, text: &str, ms: u64) {
        let full = dir.join("apps").join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(&full, text).unwrap();
        let f = std::fs::OpenOptions::new().write(true).open(&full).unwrap();
        f.set_modified(UNIX_EPOCH + std::time::Duration::from_millis(ms)).unwrap();
    }

    /// The next manifest that says something changed, as a link asks for one: within `within`.
    fn change_said(sync: &mut Sync, within: std::time::Duration) -> Option<Vec<ConfigFile>> {
        let until = std::time::Instant::now() + within;
        while std::time::Instant::now() < until {
            if let Some(ConfigSync::Manifest { files, .. } | ConfigSync::Changes { files }) = sync.changed() {
                return Some(files);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        None
    }

    /// The folder watched, as every link's sync has it: listed once while nothing in it changes,
    /// however often a link asks; a file another program writes there -- the room's card keeping
    /// the AI settings, written beside and renamed over -- said once its change is told, at once;
    /// what this end takes from the other in its next manifest at once and not taken for deleted;
    /// and the folder removed and made again, watched anew.
    #[test]
    fn the_folder_is_listed_only_after_something_in_it_changed() {
        use std::time::{Duration, Instant};
        let dir = Dir::fresh("spatiand-sync", "watched");
        std::fs::create_dir_all(dir.join("apps/assistant")).unwrap();
        std::fs::write(dir.join("apps/ai.json"), b"{}").unwrap();
        let mut a = Sync::open(dir.join("apps"), dir.join("local"));
        assert!(a.watched.is_some(), "the folder is watched");
        assert!(a.changed().is_some(), "the first manifest");
        let listed = a.looks;
        for _ in 0..20 {
            assert!(a.changed().is_none());
            std::thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(a.looks, listed, "listed again with nothing changed");
        std::fs::write(dir.join("apps/ai.json.new"), b"{\"hemera\":\"elsewhere\"}").unwrap();
        let written = Instant::now();
        std::fs::rename(dir.join("apps/ai.json.new"), dir.join("apps/ai.json")).unwrap();
        let files = change_said(&mut a, Duration::from_secs(3)).expect("the change said");
        assert!(written.elapsed() < Duration::from_secs(1), "said {:?} after", written.elapsed());
        let ai = files.iter().find(|f| f.path == "ai.json").expect("ai.json");
        assert_eq!(ai.hash, hash(b"{\"hemera\":\"elsewhere\"}"));
        // A pal's file taken from another machine: in the next manifest at once, with that
        // machine's time, and still there -- not taken for a file deleted here.
        let (mut b, dir_b) = end("watched-b");
        write_at(&dir_b, "assistant/pals/p/pal.json", "{\"name\":\"P\"}", 1_700_000_000_000);
        converse(&mut a, &mut b);
        let now = a.manifest();
        let pal = now.iter().find(|f| f.path == "assistant/pals/p/pal.json").expect("taken");
        assert!(!pal.deleted && pal.modified_ms == 1_700_000_000_000, "{pal:?}");
        assert!(!a.state.deleted.contains_key("assistant/pals/p/pal.json"));
        std::thread::sleep(Duration::from_millis(300));
        assert!(!a.manifest().iter().any(|f| f.deleted), "nothing taken for deleted");
        // The whole folder removed and made again (a backup put back): watched anew, and what is
        // in it said.
        let _ = change_said(&mut a, Duration::from_millis(300));
        std::fs::remove_dir_all(dir.join("apps")).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        std::fs::create_dir_all(dir.join("apps")).unwrap();
        std::fs::write(dir.join("apps/remotes.json"), b"[]").unwrap();
        let mut seen = false;
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until && !seen {
            seen = a.manifest().iter().any(|f| f.path == "remotes.json" && !f.deleted);
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(seen, "the folder made again is looked at");
        std::fs::write(dir.join("apps/later.json"), b"{}").unwrap();
        // (Said in a manifest of its own if the folder made again was not said yet: what is asked
        // at once after the write can be listed before the system has told of it.)
        let until = Instant::now() + Duration::from_secs(3);
        let mut said = false;
        while Instant::now() < until && !said {
            said = change_said(&mut a, Duration::from_millis(200)).is_some_and(|files| files.iter().any(|f| f.path == "later.json"));
        }
        assert!(said, "and watched anew");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&dir_b);
    }

    #[test]
    fn two_machines_end_with_the_newest_of_everything() {
        let (mut mac, mac_dir) = end("mac");
        let (mut deck, deck_dir) = end("deck");
        write_at(&mac_dir, "spatireel.json", "mac's servers", 2_000_000);
        write_at(&deck_dir, "spatireel.json", "deck's older servers", 1_000_000);
        write_at(&deck_dir, "storage/remotes.conf", "[drive]", 1_500_000);
        converse(&mut mac, &mut deck);
        for dir in [&mac_dir, &deck_dir] {
            assert_eq!(std::fs::read_to_string(dir.join("apps/spatireel.json")).unwrap(), "mac's servers");
            assert_eq!(std::fs::read_to_string(dir.join("apps/storage/remotes.conf")).unwrap(), "[drive]");
        }
        // And nothing more to say after (but that this end, too, reads what changed).
        assert_eq!(mac.handle(deck.hello()), vec![ConfigSync::Changes { files: Vec::new() }]);
        let _ = std::fs::remove_dir_all(mac_dir);
        let _ = std::fs::remove_dir_all(deck_dir);
    }

    #[test]
    fn a_deletion_travels_and_is_not_handed_back() {
        let (mut mac, mac_dir) = end("mac-del");
        let (mut deck, deck_dir) = end("deck-del");
        write_at(&mac_dir, "old.json", "x", 1_000_000);
        converse(&mut mac, &mut deck);
        assert!(deck_dir.join("apps/old.json").exists());
        std::fs::remove_file(mac_dir.join("apps/old.json")).unwrap();
        converse(&mut mac, &mut deck);
        assert!(!deck_dir.join("apps/old.json").exists());
        assert!(!mac_dir.join("apps/old.json").exists());
        let _ = std::fs::remove_dir_all(mac_dir);
        let _ = std::fs::remove_dir_all(deck_dir);
    }

    /// What an end built before `ConfigSync::Changes` knew of the settings' messages: the same
    /// shapes, with no word in its manifest of what it reads, and no `Changes`.
    #[allow(dead_code)]
    mod older {
        use serde::{Deserialize, Serialize};

        #[derive(Serialize, Deserialize, Debug)]
        pub struct ConfigFile {
            pub path: String,
            pub modified_ms: u64,
            pub hash: u64,
            pub deleted: bool,
        }

        #[derive(Serialize, Deserialize, Debug)]
        pub enum ConfigSync {
            Manifest { files: Vec<ConfigFile> },
            Want { paths: Vec<String> },
            File { path: String, modified_ms: u64, bytes: Option<Vec<u8>> },
            Part { path: String, modified_ms: u64, hash: u64, total: u64, offset: u64, bytes: Vec<u8> },
            More { path: String, modified_ms: u64, hash: u64, offset: u64 },
        }
    }

    /// A message to or from an end built before `Changes`, as it crosses the wire: read in the
    /// shapes such an end knows, and what it writes read here. `None`: one it cannot read, and
    /// passes over.
    fn through_older(message: ConfigSync) -> Option<ConfigSync> {
        let bytes = spatiand_stream::to_bytes(&message).unwrap();
        let old: older::ConfigSync = spatiand_stream::from_bytes(&bytes).ok()?;
        Some(spatiand_stream::from_bytes(&spatiand_stream::to_bytes(&old).unwrap()).unwrap())
    }

    /// One end of a link in a test: which of its links it is (`None`, the session's), and whether
    /// it stands for an end built before `Changes`.
    pub(crate) struct At<'a> {
        pub(crate) sync: &'a mut Sync,
        pub(crate) link: Option<u64>,
        pub(crate) old: bool,
    }

    impl At<'_> {
        fn hello(&mut self) -> ConfigSync {
            match self.link {
                Some(link) => self.sync.hello_on(link),
                None => self.sync.hello(),
            }
        }

        fn changed(&mut self) -> Option<ConfigSync> {
            match self.link {
                Some(link) => self.sync.changed_on(link),
                None => self.sync.changed(),
            }
        }

        fn handle(&mut self, message: ConfigSync) -> Vec<ConfigSync> {
            match self.link {
                Some(link) => self.sync.handle_on(link, message),
                None => self.sync.handle(message),
            }
        }
    }

    /// What one side said on a link, by kind, and its bytes on the wire.
    #[derive(Default, Debug)]
    pub(crate) struct Said {
        pub(crate) manifests: usize,
        /// With something in them; and empty, which only say that this end reads them.
        pub(crate) changes: usize,
        told: usize,
        pub(crate) bytes: usize,
        passed_over: usize,
    }

    /// Let `a` and `b` talk, from what each has to say first, until neither has anything more;
    /// what crosses to or from an older end crosses as it would. What `a` said, and `b`.
    pub(crate) fn talk(a: &mut At, b: &mut At, mut to_b: Vec<ConfigSync>, mut to_a: Vec<ConfigSync>) -> (Said, Said) {
        let (mut by_a, mut by_b) = (Said::default(), Said::default());
        let older = a.old || b.old;
        for _ in 0..400 {
            let mut next_a = Vec::new();
            for m in to_b.drain(..) {
                note(&mut by_a, &m);
                match if older { through_older(m) } else { Some(m) } {
                    Some(m) => next_a.extend(b.handle(m)),
                    None => by_a.passed_over += 1,
                }
            }
            let mut next_b = Vec::new();
            for m in to_a.drain(..) {
                note(&mut by_b, &m);
                match if older { through_older(m) } else { Some(m) } {
                    Some(m) => next_b.extend(a.handle(m)),
                    None => by_b.passed_over += 1,
                }
            }
            (to_a, to_b) = (next_a, next_b);
            if to_a.is_empty() && to_b.is_empty() {
                break;
            }
        }
        (by_a, by_b)
    }

    fn note(said: &mut Said, m: &ConfigSync) {
        said.bytes += spatiand_stream::to_bytes(m).unwrap().len();
        match m {
            ConfigSync::Manifest { .. } => said.manifests += 1,
            ConfigSync::Changes { files } if files.is_empty() => said.told += 1,
            ConfigSync::Changes { .. } => said.changes += 1,
            _ => {}
        }
    }

    /// The link opened: both ends' hellos.
    pub(crate) fn open(a: &mut At, b: &mut At) -> (Said, Said) {
        let (ha, hb) = (a.hello(), b.hello());
        talk(a, b, vec![ha], vec![hb])
    }

    /// What changed at either end since, said as each says it every few seconds.
    pub(crate) fn tick(a: &mut At, b: &mut At) -> (Said, Said) {
        let (ca, cb) = (a.changed(), b.changed());
        talk(a, b, ca.into_iter().collect(), cb.into_iter().collect())
    }

    /// **After a link has opened, only what changed is said, and taken as those entries of a
    /// manifest are**: a file changed, a file deleted, each a `Changes` of one entry, and a file the
    /// other end has that is not in it is not sent back for that. With a year of deleted chats on
    /// the list a change was the whole list.
    #[test]
    fn after_the_opening_manifest_only_what_changed_is_said() {
        let (mut deck, dir_deck) = end("changes-deck");
        let (mut mac, dir_mac) = end("changes-mac");
        write_at(&dir_deck, "assistant/chats/a.json", "one", now_ms() - 60_000);
        write_at(&dir_deck, "assistant/chats/b.json", "two", now_ms() - 60_000);
        write_at(&dir_mac, "spatireel.json", "servers", now_ms() - 60_000);
        for i in 0..300 {
            deck.state.deleted.insert(format!("assistant/chats/gone-{i:04}.json"), 1_000_000 + i);
        }
        let mut d = At { sync: &mut deck, link: None, old: false };
        let mut m = At { sync: &mut mac, link: None, old: false };
        let (opened, _) = open(&mut d, &mut m);
        assert_eq!(opened.manifests, 1, "the link opens with the whole manifest");
        assert_eq!(std::fs::read_to_string(dir_mac.join("apps/assistant/chats/a.json")).unwrap(), "one");
        assert_eq!(std::fs::read_to_string(dir_deck.join("apps/spatireel.json")).unwrap(), "servers");
        assert_eq!(m.sync.state.deleted.len(), 300, "every deletion went with it");
        // A change: only it.
        write_at(&dir_deck, "assistant/chats/a.json", "one, answered", now_ms() - 30_000);
        let said = d.changed().expect("the change said");
        assert!(matches!(&said, ConfigSync::Changes { files } if files.len() == 1 && files[0].path == "assistant/chats/a.json"), "{said:?}");
        // Taken: asked for and arrived. The Mac's own file, not in it, is not sent for that.
        let asked = m.handle(said);
        assert!(matches!(asked.as_slice(), [ConfigSync::Want { paths }] if paths == &["assistant/chats/a.json"]), "{asked:?}");
        talk(&mut d, &mut m, vec![], asked);
        assert_eq!(std::fs::read_to_string(dir_mac.join("apps/assistant/chats/a.json")).unwrap(), "one, answered");
        // Nothing changed: nothing said, at either end.
        let (by_d, by_m) = tick(&mut d, &mut m);
        assert_eq!((by_d.bytes, by_m.manifests), (0, 0), "{by_d:?} {by_m:?}");
        // A deletion: only it, and it travels.
        std::thread::sleep(std::time::Duration::from_millis(3));
        std::fs::remove_file(dir_deck.join("apps/assistant/chats/b.json")).unwrap();
        let (by_d, _) = tick(&mut d, &mut m);
        assert_eq!((by_d.manifests, by_d.changes), (0, 1), "{by_d:?}");
        assert!(by_d.bytes < 100, "a deletion said in {} bytes", by_d.bytes);
        assert!(!dir_mac.join("apps/assistant/chats/b.json").exists());
        // And the Mac's change, the other way: it has heard that the Deck reads them too.
        write_at(&dir_mac, "spatireel.json", "servers, more", now_ms() - 1_000);
        let (_, by_m) = tick(&mut d, &mut m);
        assert_eq!((by_m.manifests, by_m.changes), (0, 1), "{by_m:?}");
        assert_eq!(std::fs::read_to_string(dir_deck.join("apps/spatireel.json")).unwrap(), "servers, more");
        let _ = std::fs::remove_dir_all(dir_deck);
        let _ = std::fs::remove_dir_all(dir_mac);
    }

    /// **A host never opens with a manifest of its own** (it answers the session's), so the session
    /// hears that the host reads what changed from the host's answer to its hello; and the host's
    /// first change on the link is said whole, after which only changes are.
    #[test]
    fn a_session_and_a_host_each_hear_that_the_other_reads_what_changed() {
        let (mut device, dir_device) = end("hear-device");
        let (mut host, dir_host) = end("hear-host");
        write_at(&dir_device, "ai.json", "{}", now_ms() - 60_000);
        let mut d = At { sync: &mut device, link: None, old: false };
        let mut h = At { sync: &mut host, link: None, old: false };
        let hello = d.hello();
        talk(&mut d, &mut h, vec![hello], vec![]);
        write_at(&dir_device, "ai.json", "{\"a\":1}", now_ms() - 30_000);
        write_at(&dir_host, "spatireel.json", "servers", now_ms() - 30_000);
        let (by_d, by_h) = tick(&mut d, &mut h);
        assert_eq!((by_d.manifests, by_d.changes), (0, 1), "the session: {by_d:?}");
        assert_eq!((by_h.manifests, by_h.changes), (1, 0), "the host's first: {by_h:?}");
        write_at(&dir_host, "spatireel.json", "servers, more", now_ms() - 1_000);
        let (_, by_h) = tick(&mut d, &mut h);
        assert_eq!((by_h.manifests, by_h.changes), (0, 1), "the host's next: {by_h:?}");
        assert_eq!(std::fs::read_to_string(dir_device.join("apps/spatireel.json")).unwrap(), "servers, more");
        assert_eq!(std::fs::read_to_string(dir_host.join("apps/ai.json")).unwrap(), "{\"a\":1}");
        let _ = std::fs::remove_dir_all(dir_device);
        let _ = std::fs::remove_dir_all(dir_host);
    }

    /// **An end built before `Changes` is never sent one**, whichever end it is: it is told every
    /// change by the whole manifest, as before, reads all that is said to it, and the two end
    /// with the same files, deletions and all -- a new session with an old host, a new host with
    /// an old session, and on a side link.
    #[test]
    fn an_end_built_before_changes_is_told_every_change_whole() {
        for (case, old_is_host, side) in [("old-host", true, false), ("old-session", false, false), ("old-side", true, true)] {
            let (mut new, dir_new) = end(&format!("{case}-new"));
            let (mut old, dir_old) = end(&format!("{case}-old"));
            write_at(&dir_new, "assistant/chats/a.json", "one", now_ms() - 60_000);
            write_at(&dir_old, "spatireel.json", "servers", now_ms() - 60_000);
            let link = side.then_some(7);
            let mut n = At { sync: &mut new, link, old: false };
            let mut o = At { sync: &mut old, link, old: true };
            // The session opens; on a side link both do.
            match (side, old_is_host) {
                (true, _) => drop(open(&mut n, &mut o)),
                (false, true) => {
                    let hello = n.hello();
                    talk(&mut n, &mut o, vec![hello], vec![]);
                }
                (false, false) => {
                    let hello = o.hello();
                    talk(&mut n, &mut o, vec![], vec![hello]);
                }
            }
            for round in 0..3 {
                write_at(&dir_new, "assistant/chats/a.json", &format!("one, {round}"), now_ms() - 30_000 + round);
                write_at(&dir_old, "spatireel.json", &format!("servers, {round}"), now_ms() - 30_000 + round);
                let (by_n, by_o) = tick(&mut n, &mut o);
                assert_eq!((by_n.manifests, by_n.changes, by_n.passed_over), (1, 0, 0), "{case}: the new end said {by_n:?}");
                assert_eq!(by_o.passed_over, 0, "{case}");
                assert_eq!(by_o.changes, 0, "{case}: an old end says none");
            }
            std::thread::sleep(std::time::Duration::from_millis(3));
            std::fs::remove_file(dir_new.join("apps/assistant/chats/a.json")).unwrap();
            let (by_n, _) = tick(&mut n, &mut o);
            assert_eq!((by_n.manifests, by_n.changes, by_n.passed_over), (1, 0, 0), "{case}: {by_n:?}");
            assert!(!dir_old.join("apps/assistant/chats/a.json").exists(), "{case}: the deletion went");
            assert_eq!(std::fs::read_to_string(dir_new.join("apps/spatireel.json")).unwrap(), "servers, 2", "{case}");
            let _ = std::fs::remove_dir_all(dir_new);
            let _ = std::fs::remove_dir_all(dir_old);
        }
    }

    /// **A machine away for long brings nothing deleted back**, however much was said on other
    /// links while it was away -- only what changed, each time: the link it opens again begins
    /// with the whole manifest, every deletion in it. A host with two side links, the Deck's and
    /// the Mac's, on one `Sync`; the Mac goes, the Deck deletes chats and talks a while, the Mac
    /// comes back with a change of its own.
    #[test]
    fn a_machine_away_long_brings_nothing_deleted_back() {
        let (mut host, dir_host) = end("away-host");
        let (mut deck, dir_deck) = end("away-deck");
        let (mut mac, dir_mac) = end("away-mac");
        for i in 0..10 {
            write_at(&dir_deck, &format!("assistant/chats/c{i}.json"), "chat", now_ms() - 600_000);
        }
        {
            let mut h = At { sync: &mut host, link: Some(1), old: false };
            let mut d = At { sync: &mut deck, link: Some(1), old: false };
            open(&mut h, &mut d);
        }
        {
            let mut h = At { sync: &mut host, link: Some(2), old: false };
            let mut m = At { sync: &mut mac, link: Some(2), old: false };
            open(&mut h, &mut m);
        }
        assert!(dir_mac.join("apps/assistant/chats/c3.json").exists());
        // The Mac goes away.
        host.unlinked(2);
        {
            let mut h = At { sync: &mut host, link: Some(1), old: false };
            let mut d = At { sync: &mut deck, link: Some(1), old: false };
            std::thread::sleep(std::time::Duration::from_millis(3));
            for i in [3, 4, 5] {
                std::fs::remove_file(dir_deck.join(format!("apps/assistant/chats/c{i}.json"))).unwrap();
            }
            let (by_h, by_d) = tick(&mut h, &mut d);
            assert_eq!((by_h.bytes, by_d.manifests, by_d.changes), (0, 0, 1), "{by_h:?} {by_d:?}");
            // A long while of answers, each said as what changed.
            for n in 0..50 {
                write_at(&dir_deck, "assistant/chats/c0.json", &format!("chat, answer {n}"), now_ms() - 300_000 + n);
                let (_, by_d) = tick(&mut h, &mut d);
                assert_eq!((by_d.manifests, by_d.changes), (0, 1), "answer {n}: {by_d:?}");
            }
        }
        assert!(!dir_host.join("apps/assistant/chats/c3.json").exists());
        assert_eq!(host.manifest().iter().filter(|f| f.deleted).count(), 3);
        // The Mac comes back, with a change of its own made while away.
        write_at(&dir_mac, "spatireel.json", "the Mac's servers", now_ms() - 100_000);
        {
            let mut h = At { sync: &mut host, link: Some(2), old: false };
            let mut m = At { sync: &mut mac, link: Some(2), old: false };
            let (by_h, _) = open(&mut h, &mut m);
            assert_eq!(by_h.manifests, 1);
        }
        for i in [3, 4, 5] {
            assert!(!dir_mac.join(format!("apps/assistant/chats/c{i}.json")).exists(), "c{i} stayed on the Mac");
            assert!(!dir_host.join(format!("apps/assistant/chats/c{i}.json")).exists(), "c{i} came back to the host");
        }
        assert_eq!(std::fs::read_to_string(dir_mac.join("apps/assistant/chats/c0.json")).unwrap(), "chat, answer 49");
        assert_eq!(mac.in_bin().len(), 3, "the Mac's copies are in its bin");
        // What the Mac brought goes on to the Deck, as a change on its link.
        {
            let mut h = At { sync: &mut host, link: Some(1), old: false };
            let mut d = At { sync: &mut deck, link: Some(1), old: false };
            let (by_h, _) = tick(&mut h, &mut d);
            assert_eq!((by_h.manifests, by_h.changes), (0, 1), "{by_h:?}");
            // And nothing deleted comes back to the Deck either.
            let (by_h, by_d) = tick(&mut h, &mut d);
            assert_eq!((by_h.bytes, by_d.bytes), (0, 0));
        }
        assert_eq!(std::fs::read_to_string(dir_deck.join("apps/spatireel.json")).unwrap(), "the Mac's servers");
        assert!(!dir_deck.join("apps/assistant/chats/c3.json").exists());
        for dir in [dir_host, dir_deck, dir_mac] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// **Each link is told each change, whatever another was told**: a host's session and its side
    /// links share one `Sync`, and a side link opening took a change the session had not been told
    /// for one it had. A link that ends and opens again is said the whole manifest again.
    #[test]
    fn each_link_keeps_its_own_account_of_what_it_was_told() {
        let (mut host, dir_host) = end("account-host");
        let (mut a, _dir_a) = end("account-a");
        let (mut b, _dir_b) = end("account-b");
        write_at(&dir_host, "ai.json", "{}", now_ms() - 60_000);
        for (sync, link) in [(&mut a, 1), (&mut b, 2)] {
            let mut h = At { sync: &mut host, link: Some(link), old: false };
            let mut other = At { sync, link: Some(link), old: false };
            open(&mut h, &mut other);
        }
        // The session's link: as a host's, opened by the session.
        let (mut session, dir_session) = end("account-session");
        {
            let mut h = At { sync: &mut host, link: None, old: false };
            let mut s = At { sync: &mut session, link: None, old: false };
            let hello = s.hello();
            talk(&mut h, &mut s, vec![], vec![hello]);
            tick(&mut h, &mut s);
        }
        write_at(&dir_host, "ai.json", "{\"changed\":1}", now_ms() - 30_000);
        assert!(host.changed_on(1).is_some());
        // A third link opens: the others are still to be told.
        let _ = host.hello_on(3);
        assert!(matches!(host.changed_on(2), Some(ConfigSync::Changes { files }) if files.len() == 1));
        assert!(matches!(host.changed(), Some(ConfigSync::Changes { files }) if files.len() == 1), "the session's link too");
        assert_eq!((host.changed_on(1), host.changed_on(2), host.changed()), (None, None, None));
        // A side link not opened, or ended, is told nothing.
        assert_eq!(host.changed_on(9), None);
        // Link 1 ends and opens again: the whole manifest, and the whole again at its first change
        // until the other end has said it reads changes.
        host.unlinked(1);
        assert_eq!(host.changed_on(1), None);
        assert!(matches!(host.hello_on(1), ConfigSync::Manifest { reads_changes: true, .. }));
        write_at(&dir_host, "ai.json", "{\"changed\":2}", now_ms() - 10_000);
        assert!(matches!(host.changed_on(1), Some(ConfigSync::Manifest { .. })));
        assert!(matches!(host.changed_on(2), Some(ConfigSync::Changes { .. })));
        for dir in [dir_host, _dir_a, _dir_b, dir_session] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// **A session's link and a side link of one program**, as the room has them: a file comes on the one and goes
    /// again, and the other, which said nothing of it, is the last to save what is here. It is still a
    /// deletion after the next start, and a machine that has it is told so and does not give it back.
    #[test]
    fn what_came_and_went_on_one_link_is_deleted_for_all_of_them_and_after_a_restart() {
        let dir = Dir::fresh("spatiand-sync", "one-for-both");
        let open = || Arc::new(Mutex::new(Sync::open_with(dir.join("apps"), dir.join("local"), false)));
        let one = open();
        let (side, session) = (Link::new(one.clone()), Link::new(one.clone()));
        assert!(side.number != session.number);
        let (mut third, dir_third) = end("one-for-both-third");
        write_at(&dir, "ai.json", "{}", now_ms() - 90_000);
        write_at(&dir_third, "ai.json", "{}", now_ms() - 90_000);
        write_at(&dir_third, "reel.json", "[]", now_ms() - 60_000);
        side.hello();
        session.hello();
        // It comes on the side link, and is deleted here, which the side link is the first to say.
        let ConfigSync::File { path, modified_ms, bytes } = third.file_message("reel.json").unwrap() else { panic!("not a file") };
        side.handle(ConfigSync::File { path, modified_ms, bytes });
        std::fs::remove_file(dir.join("apps/reel.json")).unwrap();
        let said = side.changed().expect("it has gone");
        let gone = |said: &ConfigSync| matches!(said, ConfigSync::Manifest { files, .. } | ConfigSync::Changes { files } if files.iter().any(|f| f.path == "reel.json" && f.deleted));
        assert!(gone(&said), "{said:?}");
        // Another file changes, and the session's link is the first to look: it saves.
        write_at(&dir, "loupe.json", "{}", now_ms() - 30_000);
        let said = session.changed().expect("a file more, and one deleted");
        assert!(gone(&said), "{said:?}");
        // The next start, and the machine that has it still.
        drop((side, session, one));
        let link = Link::new(open());
        assert!(gone(&link.hello()), "still deleted");
        for reply in link.handle(third.hello()) {
            assert!(!matches!(&reply, ConfigSync::Want { paths } if paths.contains(&"reel.json".to_string())), "asked for again");
        }
        assert!(!dir.join("apps/reel.json").exists());
    }

    /// **Who else has to know of the settings' changes hears of them by the sync's own watch**: what, by its path; and
    /// nothing any more once it has let go.
    #[test]
    fn a_change_is_told_to_whoever_asked_by_the_one_watch() {
        let dir = Dir::fresh("spatiand-sync", "on-change");
        std::fs::create_dir_all(dir.join("apps/assistant")).unwrap();
        let _sync = Sync::open_with(dir.join("apps"), dir.join("local"), true);
        let (tell, told) = std::sync::mpsc::channel();
        let heard = on_change(&dir.join("apps"), move |what| {
            let _ = tell.send(if let Change::Of(path) = what { Some(path.to_path_buf()) } else { None });
        });
        std::fs::write(dir.join("apps/assistant/reminders.json"), "[]").unwrap();
        let within = std::time::Duration::from_secs(5);
        while told.recv_timeout(within).expect("it was told") != Some(PathBuf::from("assistant/reminders.json")) {}
        drop(heard);
        while told.recv_timeout(std::time::Duration::from_millis(300)).is_ok() {}
        std::fs::write(dir.join("apps/ai.json"), "{}").unwrap();
        assert!(told.recv_timeout(std::time::Duration::from_millis(300)).is_err(), "let go of");
    }

    /// A link that is let go of is told nothing more, and leaves nothing behind.
    #[test]
    fn a_link_that_goes_is_unlinked() {
        let (sync, _dir) = end("link-goes");
        let one = Arc::new(Mutex::new(sync));
        let link = Link::new(one.clone());
        link.hello();
        assert_eq!(one.lock().unwrap().peers.len(), 1);
        drop(link);
        assert!(one.lock().unwrap().peers.is_empty());
    }

    /// **The Mac's two links are each its own** (as a device to a host, and as a host to a session
    /// that speaks first: [`Sync::linked`]), where one account served both and said every change
    /// whole: each is told the whole manifest first, then only what changed once its other end
    /// has said it reads that, and a file taken on one link is said on the other as a change.
    #[test]
    fn the_macs_two_links_each_say_only_what_changed_after_their_first_whole_manifest() {
        let (mut mac, dir_mac) = end("two-mac");
        let (mut host, dir_host) = end("two-host");
        let (mut session, dir_session) = end("two-session");
        // The Mac as a device: it says hello on its link to the host (1).
        let mut m = At { sync: &mut mac, link: Some(1), old: false };
        let mut h = At { sync: &mut host, link: None, old: false };
        let hello = m.hello();
        talk(&mut m, &mut h, vec![hello], vec![]);
        tick(&mut m, &mut h);
        // The host's change, said to the Mac as only it, and taken.
        write_at(&dir_host, "spatireel.json", "servers", now_ms() - 30_000);
        let (_, by_h) = tick(&mut m, &mut h);
        assert_eq!((by_h.manifests, by_h.changes), (0, 1), "{by_h:?}");
        assert_eq!(std::fs::read_to_string(dir_mac.join("apps/spatireel.json")).unwrap(), "servers");
        // A session links to the Mac's host (2) and speaks first, its manifest.
        m.sync.linked(2);
        let mut s = At { sync: &mut session, link: None, old: false };
        let opens = s.hello();
        talk(&mut s, &mut At { sync: &mut *m.sync, link: Some(2), old: false }, vec![opens], vec![]);
        // Told whole once, then only what changes; the host's link as only what changed.
        assert!(matches!(m.sync.changed_on(2), Some(ConfigSync::Manifest { .. })), "the session's link, whole the first time");
        assert_eq!(m.sync.changed_on(2), None);
        write_at(&dir_mac, "ai.json", "{}", now_ms() - 10_000);
        assert!(matches!(m.sync.changed_on(1), Some(ConfigSync::Changes { files }) if files.len() == 1 && files[0].path == "ai.json"), "to the host");
        assert!(matches!(m.sync.changed_on(2), Some(ConfigSync::Changes { files }) if files.len() == 1 && files[0].path == "ai.json"), "to the session");
        assert_eq!((m.sync.changed_on(1), m.sync.changed_on(2)), (None, None));
        // A file taken on the session's link is said to the host as a change, and not back to the session.
        write_at(&dir_session, "spatiloupe.json", "pages", now_ms() - 5_000);
        let said = s.changed().expect("the session's change");
        let (_, by_mac) = talk(&mut s, &mut At { sync: &mut *m.sync, link: Some(2), old: false }, vec![said], vec![]);
        assert_eq!(by_mac.manifests, 0, "{by_mac:?}");
        assert_eq!(std::fs::read_to_string(dir_mac.join("apps/spatiloupe.json")).unwrap(), "pages");
        assert!(matches!(m.sync.changed_on(1), Some(ConfigSync::Changes { files }) if files.iter().any(|f| f.path == "spatiloupe.json")));
        assert_eq!(m.sync.changed_on(2), None, "the session has it");
        // A link that ends is told nothing; opened again, whole again.
        m.sync.unlinked(2);
        assert_eq!(m.sync.changed_on(2), None);
        for dir in [dir_mac, dir_host, dir_session] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// **A file that has left the list neither deleted nor here is said by the whole manifest**: one
    /// that cannot be read, most of the folder gone at once (not mounted, a backup put back). The
    /// other end sends back what a manifest lacks, as before -- which it never does for a `Changes`.
    #[test]
    fn what_left_the_list_unsaid_is_said_by_the_whole_manifest() {
        use std::os::unix::fs::PermissionsExt;
        let (mut a, dir_a) = end("left-a");
        let (mut b, dir_b) = end("left-b");
        write_at(&dir_a, "ai.json", "{}", now_ms() - 60_000);
        write_at(&dir_a, "storage/remotes.conf", "[drive]", now_ms() - 60_000);
        let mut x = At { sync: &mut a, link: None, old: false };
        let mut y = At { sync: &mut b, link: None, old: false };
        open(&mut x, &mut y);
        let folder = dir_a.join("apps/storage");
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read_dir(&folder).is_ok() {
            eprintln!("(run as a user who reads what cannot be read: not tried)");
            return;
        }
        let said = x.changed().expect("said");
        let _ = std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700));
        assert!(matches!(&said, ConfigSync::Manifest { files, .. } if files.len() == 1), "{said:?}");
        assert!(y.handle(said).iter().any(|m| matches!(m, ConfigSync::File { path, .. } if path == "storage/remotes.conf")), "its copy is sent back");
        let _ = std::fs::remove_dir_all(dir_a);
        let _ = std::fs::remove_dir_all(dir_b);
    }

    /// **A file that did not arrive is tried again with the next change said on the link, at either
    /// end**, as it was when every change was said by the whole manifest, which showed again what
    /// each end had: the other end could not write it (its folder not writable for a while), or
    /// this end could not read it when it was asked for. Said as only what changed, neither end
    /// said it again for as long as the link lasted, and the two kept different files.
    #[test]
    fn a_file_that_did_not_arrive_is_tried_again_with_the_next_change() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path, mode: u32| std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        let (mut a, dir_a) = end("again-a");
        let (mut b, dir_b) = end("again-b");
        write_at(&dir_a, "storage/remotes.conf", "[drive]", now_ms() - 60_000);
        write_at(&dir_a, "spatireel.json", "servers", now_ms() - 60_000);
        write_at(&dir_b, "ai.json", "{}", now_ms() - 60_000);
        let mut x = At { sync: &mut a, link: Some(1), old: false };
        let mut y = At { sync: &mut b, link: Some(1), old: false };
        open(&mut x, &mut y);
        let storage = dir_b.join("apps/storage");
        mode(&storage, 0o500);
        if std::fs::write(storage.join("probe"), b"").is_ok() {
            eprintln!("(run as a user who writes where it may not: not tried)");
            return;
        }
        // The other end cannot write it: changed here, said, asked for, sent, and not taken.
        write_at(&dir_a, "storage/remotes.conf", "[drive] one", now_ms() - 50_000);
        tick(&mut x, &mut y);
        mode(&storage, 0o700);
        assert_eq!(std::fs::read_to_string(storage.join("remotes.conf")).unwrap(), "[drive]");
        // The next change, at the end that could not take it: it comes then.
        write_at(&dir_b, "ai.json", "{\"b\":1}", now_ms() - 40_000);
        tick(&mut x, &mut y);
        assert_eq!(std::fs::read_to_string(storage.join("remotes.conf")).unwrap(), "[drive] one", "after the next change there");
        // Again, the next change at the end that sent it.
        mode(&storage, 0o500);
        write_at(&dir_a, "storage/remotes.conf", "[drive] two", now_ms() - 30_000);
        tick(&mut x, &mut y);
        mode(&storage, 0o700);
        write_at(&dir_a, "spatireel.json", "servers, more", now_ms() - 20_000);
        tick(&mut x, &mut y);
        assert_eq!(std::fs::read_to_string(storage.join("remotes.conf")).unwrap(), "[drive] two", "after the next change here");
        // This end cannot read it when it is asked for: the next change at either end brings it.
        let conf = dir_a.join("apps/storage/remotes.conf");
        write_at(&dir_a, "storage/remotes.conf", "[drive] three", now_ms() - 10_000);
        let said = x.changed().expect("said");
        let asked = y.handle(said);
        mode(&conf, 0o000);
        let sent = x.handle(asked.into_iter().next().expect("asked for"));
        mode(&conf, 0o600);
        assert!(sent.is_empty(), "{sent:?}");
        write_at(&dir_b, "ai.json", "{\"b\":2}", now_ms() - 5_000);
        tick(&mut x, &mut y);
        assert_eq!(std::fs::read_to_string(storage.join("remotes.conf")).unwrap(), "[drive] three", "after the next change there");
        // And nothing more said after, at either end.
        let (by_a, by_b) = tick(&mut x, &mut y);
        assert_eq!((by_a.bytes, by_b.bytes), (0, 0), "{by_a:?} {by_b:?}");
        let _ = std::fs::remove_dir_all(dir_a);
        let _ = std::fs::remove_dir_all(dir_b);
    }

    /// **What a change costs with a year of deletions on the list** (2 chats deleted a day, each
    /// with its forgotten record: about 1460): the whole manifest, as before, against what changed.
    #[test]
    fn a_change_costs_what_changed_not_every_deletion() {
        let (mut a, dir_a) = end("cost-a");
        let (mut b, dir_b) = end("cost-b");
        write_at(&dir_a, "assistant/chats/0123456789abcdef.json", "chat", now_ms() - 60_000);
        for i in 0..730u64 {
            let id = format!("{:016x}", 0x5eed_0000_0000u64 + i * 7919);
            a.state.deleted.insert(format!("assistant/chats/{id}.json"), 1_790_000_000_000 + i * 86_400_000);
            a.state.deleted.insert(format!("assistant/forgotten/{id}/{:016x}.json", i * 104_729), 1_790_000_000_000 + i * 86_400_000);
        }
        let mut x = At { sync: &mut a, link: None, old: false };
        let mut y = At { sync: &mut b, link: None, old: false };
        open(&mut x, &mut y);
        write_at(&dir_a, "assistant/chats/0123456789abcdef.json", "chat, answered", now_ms() - 30_000);
        let files = x.sync.manifest();
        let whole = spatiand_stream::to_bytes(&ConfigSync::Manifest { files, reads_changes: true }).unwrap().len();
        let said = x.changed().expect("the change said");
        assert!(matches!(&said, ConfigSync::Changes { files } if files.len() == 1), "{said:?}");
        let change = spatiand_stream::to_bytes(&said).unwrap().len();
        let (by_a, by_b) = talk(&mut x, &mut y, vec![said], vec![]);
        eprintln!(
            "1460 deletions: a change said whole {whole} bytes, as what changed {change} bytes; at 200 changes a day {} KB against {} KB a day a link (the exchange it starts: {} bytes back, {} bytes more)",
            whole * 200 / 1000,
            change * 200 / 1000,
            by_b.bytes,
            by_a.bytes - change
        );
        assert!(whole > 80_000 && change < 100, "{whole} {change}");
        let _ = std::fs::remove_dir_all(dir_a);
        let _ = std::fs::remove_dir_all(dir_b);
    }

    #[test]
    fn nothing_outside_the_folder_is_touched() {
        let (mut mac, mac_dir) = end("mac-safe");
        for path in ["../escape", "/etc/passwd", "a/../../b", ""] {
            mac.handle(ConfigSync::File { path: path.into(), modified_ms: u64::MAX / 2, bytes: Some(b"no".to_vec()) });
        }
        assert!(!mac_dir.join("escape").exists());
        assert_eq!(mac.manifest().len(), 0);
        let _ = std::fs::remove_dir_all(mac_dir);
    }

    pub(crate) fn text_of(dir: &Path, path: &str) -> Option<String> {
        std::fs::read_to_string(dir.join("apps").join(path)).ok()
    }

    /// **What is changed here after a version from a machine whose clock is ahead is the newer version**.
    #[test]
    fn a_change_made_after_a_version_from_a_clock_ahead_is_kept() {
        let (mut a, dir_a) = end("ahead-a");
        let (mut b, dir_b) = end("ahead-b");
        // B's clock is an hour ahead.
        write_at(&dir_b, "assistant/chats/c.json", "one", now_ms() + 3_600_000);
        let mut x = At { sync: &mut a, link: Some(1), old: false };
        let mut y = At { sync: &mut b, link: Some(1), old: false };
        open(&mut x, &mut y);
        assert_eq!(text_of(&dir_a, "assistant/chats/c.json").as_deref(), Some("one"));
        // The person goes on with it here, with the right time.
        std::fs::write(dir_a.join("apps/assistant/chats/c.json"), "one, two").unwrap();
        tick(&mut x, &mut y);
        for (end, dir) in [("here", &dir_a), ("there", &dir_b)] {
            assert_eq!(text_of(dir, "assistant/chats/c.json").as_deref(), Some("one, two"), "{end}: what was written last is lost");
        }
        let (by_a, by_b) = tick(&mut x, &mut y);
        assert_eq!((by_a.bytes, by_b.bytes), (0, 0), "{by_a:?} {by_b:?}");
        // And deleted here, it is.
        std::fs::remove_file(dir_a.join("apps/assistant/chats/c.json")).unwrap();
        tick(&mut x, &mut y);
        for (end, dir) in [("here", &dir_a), ("there", &dir_b)] {
            assert_eq!(text_of(dir, "assistant/chats/c.json"), None, "{end}: it came back");
        }
    }

    /// **A folder renamed, and renamed back, is there at every end**.
    #[test]
    fn a_folder_renamed_and_renamed_back_is_kept() {
        let (mut a, dir_a) = end("renamed-a");
        let (mut b, dir_b) = end("renamed-b");
        write_at(&dir_a, "assistant/pals/her/pal.json", "her", now_ms() - 60_000);
        write_at(&dir_a, "ai.json", "{}", now_ms() - 60_000);
        let mut x = At { sync: &mut a, link: Some(1), old: false };
        let mut y = At { sync: &mut b, link: Some(1), old: false };
        open(&mut x, &mut y);
        let pals = dir_a.join("apps/assistant/pals");
        std::fs::rename(pals.join("her"), pals.join("she")).unwrap();
        tick(&mut x, &mut y);
        assert_eq!((text_of(&dir_b, "assistant/pals/her/pal.json"), text_of(&dir_b, "assistant/pals/she/pal.json").as_deref()), (None, Some("her")));
        std::fs::rename(pals.join("she"), pals.join("her")).unwrap();
        tick(&mut x, &mut y);
        tick(&mut x, &mut y);
        for (end, dir) in [("here", &dir_a), ("there", &dir_b)] {
            assert_eq!(text_of(dir, "assistant/pals/her/pal.json").as_deref(), Some("her"), "{end}: deleted by the name it had before");
            assert_eq!(text_of(dir, "assistant/pals/she/pal.json"), None, "{end}");
        }
    }

    /// **A deletion that could not be made here is made with the next change**, and does not bring the file back
    /// at the other end.
    #[test]
    fn a_deletion_that_could_not_be_made_is_made_later() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path, mode: u32| std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        let (mut a, dir_a) = end("undeleted-a");
        let (mut b, dir_b) = end("undeleted-b");
        write_at(&dir_a, "assistant/chats/c.json", "one", now_ms() - 60_000);
        write_at(&dir_a, "ai.json", "{}", now_ms() - 60_000);
        let mut x = At { sync: &mut a, link: Some(1), old: false };
        let mut y = At { sync: &mut b, link: Some(1), old: false };
        open(&mut x, &mut y);
        let chats = dir_b.join("apps/assistant/chats");
        mode(&chats, 0o500);
        if std::fs::write(chats.join("probe"), b"").is_ok() {
            eprintln!("(run as a user who writes where it may not: not tried)");
            return;
        }
        std::fs::remove_file(dir_a.join("apps/assistant/chats/c.json")).unwrap();
        tick(&mut x, &mut y);
        tick(&mut x, &mut y);
        mode(&chats, 0o700);
        assert_eq!(text_of(&dir_a, "assistant/chats/c.json"), None, "the deletion was undone");
        write_at(&dir_a, "ai.json", "{ }", now_ms() - 30_000);
        tick(&mut x, &mut y);
        assert_eq!((text_of(&dir_a, "assistant/chats/c.json"), text_of(&dir_b, "assistant/chats/c.json")), (None, None));
    }

    /// **A folder moved elsewhere, with a link to it in its place, is no deletion**.
    #[test]
    fn a_link_put_in_the_place_of_a_folder_or_a_file_is_no_deletion() {
        let (mut a, dir_a) = end("symlink-a");
        let (mut b, dir_b) = end("symlink-b");
        for (path, text) in [("assistant/pals/her/pal.json", "her"), ("ai.json", "{}"), ("spatireel.json", "servers"), ("storage/remotes.conf", "[drive]")] {
            write_at(&dir_a, path, text, now_ms() - 60_000);
        }
        let mut x = At { sync: &mut a, link: Some(1), old: false };
        let mut y = At { sync: &mut b, link: Some(1), old: false };
        open(&mut x, &mut y);
        std::fs::create_dir_all(dir_a.join("elsewhere")).unwrap();
        for name in ["assistant/pals", "ai.json"] {
            let moved = dir_a.join("elsewhere").join(name.replace('/', "-"));
            std::fs::rename(dir_a.join("apps").join(name), &moved).unwrap();
            std::os::unix::fs::symlink(&moved, dir_a.join("apps").join(name)).unwrap();
        }
        tick(&mut x, &mut y);
        tick(&mut x, &mut y);
        for (path, text) in [("assistant/pals/her/pal.json", "her"), ("ai.json", "{}")] {
            assert_eq!(text_of(&dir_b, path).as_deref(), Some(text), "{path} was deleted at the other end");
            assert_eq!(text_of(&dir_a, path).as_deref(), Some(text), "{path} was deleted here");
        }
    }

    /// **All of a small folder gone at once is no deletion either**.
    #[test]
    fn all_of_a_small_folder_gone_is_no_deletion() {
        let (mut a, dir_a) = end("all-gone-a");
        let (mut b, dir_b) = end("all-gone-b");
        for i in 0..5 {
            write_at(&dir_a, &format!("{i}.json"), "x", now_ms() - 60_000);
        }
        roster::Roster::open(&dir_a.join("apps"), &dir_a.join("local")).note("aa", "deck", "", true);
        converse(&mut a, &mut b);
        drop(a);
        std::fs::remove_dir_all(dir_a.join("apps")).unwrap();
        // (As a program that starts does: it is on its own list of devices, with a key made anew.)
        roster::Roster::open(&dir_a.join("apps"), &dir_a.join("local")).note("aa", "deck", "", true);
        let mut a = Sync::open_with(dir_a.join("apps"), dir_a.join("local"), false);
        converse(&mut a, &mut b);
        for i in 0..5 {
            assert_eq!(text_of(&dir_b, &format!("{i}.json")).as_deref(), Some("x"), "{i} was deleted at the other end");
            assert_eq!(text_of(&dir_a, &format!("{i}.json")).as_deref(), Some("x"), "{i} did not come back");
        }
    }

    /// **The largest file that travels can be had back too**, and does not take the rest of the bin with it.
    #[test]
    fn the_largest_file_deleted_elsewhere_is_kept_in_the_bin() {
        let (mut a, dir) = end("bin-large");
        write_at(&dir, "small.json", "small", now_ms() - 60_000);
        std::fs::File::create(dir.join("apps/figure.glb")).unwrap().set_len(LARGEST).unwrap();
        a.handle(ConfigSync::File { path: "small.json".into(), modified_ms: now_ms() + 1_000, bytes: None });
        a.handle(ConfigSync::File { path: "figure.glb".into(), modified_ms: now_ms() + 1_000, bytes: None });
        let mut kept: Vec<String> = a.in_bin().into_iter().map(|k| k.path).collect();
        kept.sort();
        assert_eq!(kept, ["figure.glb", "small.json"]);
    }

    /// **Two ends that each cannot take a file of the other's are quiet after a change**.
    #[test]
    fn two_ends_that_cannot_take_each_others_files_do_not_talk_for_ever() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path, mode: u32| std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        let (mut a, dir_a) = end("clash-a");
        let (mut b, dir_b) = end("clash-b");
        for path in ["layouts/one.json", "storage/remotes.conf", "ai.json"] {
            write_at(&dir_a, path, "old", now_ms() - 60_000);
        }
        let mut x = At { sync: &mut a, link: Some(1), old: false };
        let mut y = At { sync: &mut b, link: Some(1), old: false };
        open(&mut x, &mut y);
        // Each changes a file in a folder that the other cannot write in.
        write_at(&dir_a, "layouts/one.json", "new", now_ms() - 30_000);
        write_at(&dir_b, "storage/remotes.conf", "new", now_ms() - 30_000);
        let shut = [dir_b.join("apps/layouts"), dir_a.join("apps/storage")];
        shut.iter().for_each(|folder| mode(folder, 0o500));
        if std::fs::write(shut[0].join("probe"), b"").is_ok() {
            eprintln!("(run as a user who writes where it may not: not tried)");
            return;
        }
        tick(&mut x, &mut y);
        write_at(&dir_a, "ai.json", "newer", now_ms() - 20_000);
        let (by_a, by_b) = tick(&mut x, &mut y);
        shut.iter().for_each(|folder| mode(folder, 0o700));
        assert!(by_a.changes + by_b.changes < 8, "for one change: {by_a:?} {by_b:?}");
        assert_eq!(text_of(&dir_b, "ai.json").as_deref(), Some("newer"));
        // And once they can be written, the next change brings both.
        write_at(&dir_b, "ai.json", "newest", now_ms() - 10_000);
        tick(&mut x, &mut y);
        for (end, dir) in [("a", &dir_a), ("b", &dir_b)] {
            for (path, text) in [("layouts/one.json", "new"), ("storage/remotes.conf", "new"), ("ai.json", "newest")] {
                assert_eq!(text_of(dir, path).as_deref(), Some(text), "{end}: {path}");
            }
        }
    }

    /// **A file that was never here and could not be written is asked for again with the next change**.
    #[test]
    fn a_new_file_that_could_not_be_written_is_asked_for_again() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path, mode: u32| std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        let (mut a, dir_a) = end("new-again-a");
        let (mut b, dir_b) = end("new-again-b");
        write_at(&dir_a, "ai.json", "{}", now_ms() - 60_000);
        let mut x = At { sync: &mut a, link: Some(1), old: false };
        let mut y = At { sync: &mut b, link: Some(1), old: false };
        open(&mut x, &mut y);
        for (n, at_b) in [(0, false), (1, true)] {
            let apps = dir_b.join("apps");
            mode(&apps, 0o500);
            if std::fs::write(apps.join("probe"), b"").is_ok() {
                eprintln!("(run as a user who writes where it may not: not tried)");
                return;
            }
            write_at(&dir_a, &format!("new-{n}.json"), "new", now_ms() - 50_000);
            tick(&mut x, &mut y);
            mode(&apps, 0o700);
            write_at(if at_b { &dir_b } else { &dir_a }, "ai.json", &format!("{{\"n\":{n}}}"), now_ms() - 40_000 + n);
            tick(&mut x, &mut y);
            tick(&mut x, &mut y);
            assert_eq!(text_of(&dir_b, &format!("new-{n}.json")).as_deref(), Some("new"), "after the next change {}", if at_b { "there" } else { "here" });
        }
    }

    /// **A file emptied by a machine that lost its power does not empty the other's**.
    #[test]
    fn a_file_left_empty_with_the_time_of_the_whole_one_is_not_the_newer() {
        for text in ["one", "two", "three", "four", "five", "six"] {
            let (mut a, dir_a) = end("emptied-a");
            let (mut b, dir_b) = end("emptied-b");
            let at = now_ms() - 60_000;
            write_at(&dir_a, "storage/remotes.conf", text, at);
            write_at(&dir_b, "storage/remotes.conf", "", at);
            converse(&mut a, &mut b);
            for (end, dir) in [("the whole", &dir_a), ("the emptied", &dir_b)] {
                assert_eq!(text_of(dir, "storage/remotes.conf").as_deref(), Some(text), "{end} one");
            }
        }
    }

    /// **A deletion is as old as it is, not as when it was noticed**.
    #[test]
    fn a_file_deleted_before_it_was_changed_elsewhere_is_kept() {
        let (mut a, dir_a) = end("noticed-a");
        let (mut b, dir_b) = end("noticed-b");
        write_at(&dir_a, "assistant/chats/c.json", "one", now_ms() - 600_000);
        converse(&mut a, &mut b);
        // Deleted here with no link, and no program running; five minutes later it is changed there.
        std::fs::remove_file(dir_a.join("apps/assistant/chats/c.json")).unwrap();
        std::fs::File::open(dir_a.join("apps/assistant/chats")).unwrap().set_modified(UNIX_EPOCH + std::time::Duration::from_millis(now_ms() - 500_000)).unwrap();
        write_at(&dir_b, "assistant/chats/c.json", "one, two", now_ms() - 200_000);
        converse(&mut a, &mut b);
        for (end, dir) in [("here", &dir_a), ("there", &dir_b)] {
            assert_eq!(text_of(dir, "assistant/chats/c.json").as_deref(), Some("one, two"), "{end}: the later change is lost");
        }
    }

    /// **What is made anew with a time before its deletion, on purpose, goes by that time**, as one renamed back does not.
    #[test]
    fn a_file_made_again_with_an_older_time_goes_by_it() {
        let (mut a, dir_a) = end("made-older-a");
        let (mut b, dir_b) = end("made-older-b");
        let was = now_ms() - 60_000;
        write_at(&dir_a, "spatikey/entry.json", "sealed", was);
        if std::fs::metadata(dir_a.join("apps/spatikey/entry.json")).unwrap().created().is_err() {
            eprintln!("(a disk that does not say when a file was made: not tried)");
            return;
        }
        converse(&mut a, &mut b);
        std::fs::remove_file(dir_b.join("apps/spatikey/entry.json")).unwrap();
        converse(&mut a, &mut b);
        // Sealed again here, by one who had read it before the deletion came: as the one it was, a millisecond after.
        std::thread::sleep(std::time::Duration::from_millis(20));
        write_at(&dir_a, "spatikey/entry.json", "sealed anew", was + 1);
        converse(&mut a, &mut b);
        assert_eq!((text_of(&dir_a, "spatikey/entry.json"), text_of(&dir_b, "spatikey/entry.json")), (None, None), "what was deleted came back");
        // And one made again now is one.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(dir_a.join("apps/spatikey/entry.json"), "another").unwrap();
        converse(&mut a, &mut b);
        assert_eq!(text_of(&dir_b, "spatikey/entry.json").as_deref(), Some("another"));
    }

    /// **A large file whose place an empty one of the same moment has arrives too**: piece by piece it was asked whether it is
    /// here already, by the time and the hash alone, and by those the empty one was the newer four times in five.
    #[test]
    fn a_large_file_left_empty_with_the_time_of_the_whole_one_arrives() {
        for seed in 0..6 {
            let (mut a, dir_a) = end("emptied-large-a");
            let (mut b, dir_b) = end("emptied-large-b");
            let at = now_ms() - 60_000;
            let whole = figure(&dir_a, seed, at);
            write_at(&dir_b, "figure.glb", "", at);
            converse(&mut a, &mut b);
            for (end, dir) in [("the whole", &dir_a), ("the emptied", &dir_b)] {
                assert!(std::fs::read(dir.join("apps/figure.glb")).unwrap() == whole, "{end} one, {seed}");
            }
        }
    }

    /// **And so it is after the same was written once more** by a machine whose clock is ahead, or by one behind it: what is in
    /// the file is what that version holds, and by its time here alone a change after it was the older.
    #[test]
    fn a_change_after_the_same_was_written_again_by_a_clock_ahead_is_kept() {
        for (n, again_there, deleted) in [(0, false, false), (1, true, false), (2, false, true), (3, true, true)] {
            let (mut a, dir_a) = end(&format!("again-a{n}"));
            let (mut b, dir_b) = end(&format!("again-b{n}"));
            let chat = "assistant/chats/c.json";
            // B's clock is an hour ahead.
            write_at(&dir_b, chat, "one", if again_there { now_ms() - 60_000 } else { now_ms() + 3_600_000 });
            let mut x = At { sync: &mut a, link: Some(1), old: false };
            let mut y = At { sync: &mut b, link: Some(1), old: false };
            open(&mut x, &mut y);
            // An application saves what it has, though nothing in it is another: there, or here.
            if again_there {
                write_at(&dir_b, chat, "one", now_ms() + 3_600_000);
            } else {
                std::fs::write(dir_a.join("apps").join(chat), "one").unwrap();
            }
            tick(&mut x, &mut y);
            // And then the person goes on with it here, or deletes it.
            let last = if deleted { None } else { Some("one, two") };
            match last {
                Some(text) => std::fs::write(dir_a.join("apps").join(chat), text).unwrap(),
                None => std::fs::remove_file(dir_a.join("apps").join(chat)).unwrap(),
            }
            tick(&mut x, &mut y);
            tick(&mut x, &mut y);
            for (end, dir) in [("here", &dir_a), ("there", &dir_b)] {
                assert_eq!(text_of(dir, chat).as_deref(), last, "{n}, {end}: what was done last is lost");
            }
        }
    }

    /// **A deletion is as old as it is, though something else in its folder was changed after it**: the time of the folder is
    /// that of its last change, and a chat deleted with no link, before another was begun, was deleted that late.
    #[test]
    fn a_file_deleted_before_its_folder_changed_again_is_kept_as_it_was_changed_elsewhere() {
        let pause = || std::thread::sleep(std::time::Duration::from_millis(400));
        for whole_folder in [false, true] {
            let name = format!("folder-later-{whole_folder}");
            let dir_a = Dir::fresh("spatiand-sync", &format!("{name}-a"));
            let mut a = Sync::open_with(dir_a.join("apps"), dir_a.join("local"), true);
            let (mut b, dir_b) = end(&format!("{name}-b"));
            let (gone, also) = ("assistant/pals/her/chat.json", "assistant/pals/her/also.json");
            for path in [gone, also, "ai.json", "spatireel.json"] {
                write_at(&dir_a, path, "one", now_ms() - 60_000);
            }
            converse(&mut a, &mut b);
            pause();
            // With no link: deleted here, gone on with there, and then something else is made here beside it.
            let pals = dir_a.join("apps/assistant/pals");
            if whole_folder { std::fs::rename(pals.join("her"), dir_a.join("away")).unwrap() } else { std::fs::remove_file(dir_a.join("apps").join(gone)).unwrap() }
            pause();
            write_at(&dir_b, gone, "one, two", now_ms());
            pause();
            std::fs::write(if whole_folder { pals.join("new.json") } else { pals.join("her/new.json") }, "new").unwrap();
            pause();
            converse(&mut a, &mut b);
            for (end, dir) in [("here", &dir_a), ("there", &dir_b)] {
                assert_eq!(text_of(dir, gone).as_deref(), Some("one, two"), "{end}: the later change is lost");
                assert_eq!(text_of(dir, also).as_deref(), if whole_folder { None } else { Some("one") }, "{end}");
            }
        }
    }

    /// **Nor by the rule of an end built before**, which goes by the time and then the hash alone: said to it, the empty one is
    /// the older of the two, and the whole one, in answer to its empty one, the later.
    #[test]
    fn an_empty_file_is_not_the_newer_for_an_end_built_before_either() {
        let before = |a: &ConfigFile, b: &ConfigFile| (a.modified_ms, a.hash) > (b.modified_ms, b.hash);
        for text in ["one", "two", "three", "four", "five", "six"] {
            let at = now_ms() - 60_000;
            let (whole, empty) = [text, ""].map(|t| ConfigFile { path: "storage/remotes.conf".into(), modified_ms: at, hash: hash(t.as_bytes()), deleted: false }).into();
            // This end has it empty, that one whole.
            let (mut a, dir_a) = end("before-empty");
            write_at(&dir_a, "storage/remotes.conf", "", at);
            assert!(a.manifest().iter().all(|said| before(&whole, said)), "{text}: that end asks for the empty one");
            // And the other way round.
            let (mut b, dir_b) = end("before-whole");
            write_at(&dir_b, "storage/remotes.conf", text, at);
            let replies = b.handle(ConfigSync::Manifest { files: vec![empty.clone()], reads_changes: false });
            let Some(ConfigSync::File { modified_ms, bytes: Some(bytes), .. }) = replies.first() else { panic!("{replies:?}") };
            assert!(before(&ConfigFile { modified_ms: *modified_ms, hash: hash(bytes), ..whole.clone() }, &empty) && bytes == text.as_bytes(), "{text}: that end keeps the empty one");
        }
        // One emptied after a version is newer than it, by both, also where that is from a clock ahead.
        let (mut c, dir) = end("before-emptied");
        write_at(&dir, "notes.md", "one", now_ms() + 3_600_000);
        let then = c.manifest()[0].clone();
        std::fs::write(dir.join("apps/notes.md"), "").unwrap();
        let now = c.manifest()[0].clone();
        assert!(before(&now, &then) && newer(&now, &then), "{then:?} {now:?}");
    }

    /// **This end's record is read by a build that keeps no `seen` in it, and that one's is read here**: a file changed after an update, or
    /// after a way back, is told of as ever, and nothing is taken for deleted.
    #[test]
    fn the_record_is_read_by_a_build_before_it_and_the_other_way_round() {
        // (The record as it was, whole.)
        #[derive(Serialize, Deserialize)]
        struct Before {
            deleted: BTreeMap<String, u64>,
            known: BTreeSet<String>,
            #[serde(default)]
            held_gone: BTreeSet<String>,
        }
        let (mut a, dir) = end("record");
        let record = dir.join("local/sync-state.json");
        write_at(&dir, "ai.json", "{}", now_ms() + 3_600_000);
        write_at(&dir, "gone.json", "{}", now_ms() - 60_000);
        a.manifest();
        std::fs::remove_file(dir.join("apps/gone.json")).unwrap();
        a.hello_on(1);
        let now = a.manifest();
        drop(a);
        let state: State = serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
        assert_eq!(state.seen.keys().collect::<Vec<_>>(), ["ai.json"]);
        let theirs: Before = serde_json::from_slice(&std::fs::read(&record).unwrap()).expect("a build before reads it");
        assert_eq!((theirs.deleted.len(), theirs.known.len(), theirs.held_gone.len()), (1, 1, 0));
        // What that build saves, without it, is read here.
        std::fs::write(&record, serde_json::to_vec(&theirs).unwrap()).unwrap();
        let mut a = Sync::open_with(dir.join("apps"), dir.join("local"), false);
        assert!(a.before.is_empty());
        assert_eq!(a.manifest(), now);
        std::fs::write(dir.join("apps/ai.json"), "{ }").unwrap();
        assert!(a.manifest().iter().all(|f| f.path != "ai.json" || f.hash == hash(b"{ }") && f.modified_ms > now_ms() + 1_000_000), "{:?}", a.manifest());
    }

    /// **What is seen of the files is not saved for each of their changes**: some change every few seconds, and it is all of them. It is
    /// as a link begins and ends, and at once for a file from a clock ahead of this one.
    #[test]
    fn what_is_seen_is_saved_with_a_link_and_not_for_every_change() {
        let (mut a, dir) = end("seen-saved");
        let record = dir.join("local/sync-state.json");
        let saved = || serde_json::from_slice::<State>(&std::fs::read(&record).unwrap()).unwrap().seen.get("beat.json").copied().map(|(at, ..)| at);
        let then = now_ms() - 60_000;
        write_at(&dir, "beat.json", "0", then);
        a.hello_on(1);
        for n in 1..5 {
            write_at(&dir, "beat.json", &n.to_string(), then + n);
            assert!(a.changed_on(1).is_some());
            a.handle_on(1, ConfigSync::File { path: "theirs.json".into(), modified_ms: then + n, bytes: Some(vec![n as u8; 2]) });
        }
        // (Another file came with the first of them, and that is noted with the next look: one more of many, as it may be.)
        assert_eq!(saved(), Some(then + 2), "saved for a change, or not as another file came");
        a.unlinked(1);
        assert_eq!(saved(), Some(then + 4));
        write_at(&dir, "beat.json", "ahead", now_ms() + 3_600_000);
        a.manifest();
        assert!(saved().unwrap() > now_ms());
    }

    /// **A name that differs only in its capitals is another name, also at an end whose disk does not tell the two apart**, a Mac's: a pal's
    /// folder renamed from `mira` to `Mira` at one end is that at every one, and nobody goes on renaming it.
    /// (Such a disk is stood for: [`Sync::place`]. None of the kind was at hand.)
    #[test]
    fn a_folder_renamed_in_its_capitals_alone_is_so_at_every_end() {
        for (n, macs, at_mac) in [(0, [true, false], false), (1, [true, true], false), (2, [true, false], true), (3, [true, true], true)] {
            let (mut host, dir_host) = end(&format!("capitals-host-{n}"));
            let (mut a, dir_a) = end(&format!("capitals-a-{n}"));
            let (mut b, dir_b) = end(&format!("capitals-b-{n}"));
            (a.ignores_case, b.ignores_case) = (macs[0], macs[1]);
            write_at(&dir_host, "ai.json", "{}", now_ms() - 60_000);
            for file in ["pal.json", "notes/memory.md"] {
                write_at(&dir_host, &format!("assistant/pals/mira/{file}"), file, now_ms() - 60_000);
            }
            for (end, link) in [(&mut a, 1), (&mut b, 2)] {
                open(&mut At { sync: &mut host, link: Some(link), old: false }, &mut At { sync: end, link: Some(link), old: false });
            }
            let round = |host: &mut Sync, a: &mut Sync, b: &mut Sync| {
                [(a, 1), (b, 2)].into_iter().fold(0, |bytes, (end, link)| {
                    let (x, y) = tick(&mut At { sync: host, link: Some(link), old: false }, &mut At { sync: end, link: Some(link), old: false });
                    bytes + x.bytes + y.bytes
                })
            };
            round(&mut host, &mut a, &mut b);
            let pals = if at_mac { &dir_a } else { &dir_host }.join("apps/assistant/pals");
            std::fs::rename(pals.join("mira"), pals.join("Mira")).unwrap();
            let said: Vec<usize> = (0..8).map(|_| round(&mut host, &mut a, &mut b)).collect();
            for (end, dir) in [("host", &dir_host), ("a", &dir_a), ("b", &dir_b)] {
                // (By what the folder is listed as: this may be a disk that finds the one by the other's name.)
                let there: Vec<String> = world::all_in(&dir.join("apps")).into_keys().collect();
                assert_eq!(there, ["ai.json", "assistant/pals/Mira/notes/memory.md", "assistant/pals/Mira/pal.json"], "{n}, {end}");
            }
            assert_eq!(said[4..], [0; 4], "{n}: {said:?}");
        }
    }

    /// **And the deletion of the one name is not that of the other**: a Mac that says what it has is told by a host of a deletion that it never
    /// heard of, `anna`'s, and has `Anna`.
    #[test]
    fn a_deletion_of_a_name_in_other_capitals_takes_nothing() {
        let (mut mac, dir_mac) = end("capitals-mac");
        mac.ignores_case = true;
        for (path, text) in [("assistant/pals/Anna/pal.json", "Anna"), ("ai.json", "{}")] {
            write_at(&dir_mac, path, text, now_ms() - 60_000);
        }
        mac.hello_on(1);
        mac.handle_on(1, ConfigSync::File { path: "assistant/pals/anna/pal.json".into(), modified_ms: now_ms() - 30_000, bytes: None });
        assert_eq!(text_of(&dir_mac, "assistant/pals/Anna/pal.json").as_deref(), Some("Anna"));
        assert!(mac.manifest().iter().any(|f| f.path == "assistant/pals/Anna/pal.json" && !f.deleted), "and is told to nobody as deleted");
    }

    /// **A pal can be deleted by somebody who has little else**: its folder, seen to go while a program runs, is a deletion though it is most of the
    /// files that there are. Seen by nobody, or anything but SpatiPal's, or all that there is, or every pal at once, it is something wrong here as ever.
    #[test]
    fn a_pal_that_is_most_of_the_files_can_be_deleted() {
        let pause = || std::thread::sleep(std::time::Duration::from_millis(400));
        for (n, folder, seen, deleted) in [(0, "assistant/pals/her", true, true), (1, "assistant/chats", true, true), (2, "assistant/pals/her", false, false), (3, "spatikey/entries", true, false), (4, "assistant", true, false), (5, "assistant/pals", true, false)] {
            let dir_a = Dir::fresh("spatiand-sync", &format!("most-{n}-a"));
            let open_a = || Sync::open_with(dir_a.join("apps"), dir_a.join("local"), true);
            let mut a = open_a();
            let (mut b, dir_b) = end(&format!("most-{n}-b"));
            for i in 0..9 {
                write_at(&dir_a, &format!("{folder}/{i}.json"), "x", now_ms() - 60_000);
            }
            for i in 0..5 {
                write_at(&dir_a, &format!("{i}.json"), "x", now_ms() - 60_000);
            }
            converse(&mut a, &mut b);
            pause();
            if !seen {
                drop(a);
            }
            std::fs::remove_dir_all(dir_a.join("apps").join(folder)).unwrap();
            pause();
            // (The watch is the process's, and there still in this test: a program that was not running has none.)
            let mut a = if seen { open_a() } else { Sync::open_with(dir_a.join("apps"), dir_a.join("local"), false) };
            converse(&mut a, &mut b);
            for dir in [&dir_a, &dir_b] {
                assert_eq!(text_of(dir, &format!("{folder}/3.json")).is_none(), deleted, "{n}: {folder}");
            }
        }
    }

    /// **What was deleted and is copied back from somewhere, with the time that it has there, is there at every end**: a pal's
    /// folder from a backup, or from what it was installed from, by a file manager. A copy is made after the deletion, as what is
    /// sealed again is; that one is dated just after the version that it was.
    #[test]
    fn what_is_copied_back_with_its_old_time_is_kept() {
        let (mut a, dir_a) = end("copied-back-a");
        let (mut b, dir_b) = end("copied-back-b");
        let (pal, seen) = ("assistant/pals/her/pal.json", "assistant/pals/her/figure.glb");
        write_at(&dir_a, pal, "her, as the person has changed her", now_ms() - 60_000);
        let made = now_ms() - 90_000;
        write_at(&dir_a, seen, "figure", made);
        write_at(&dir_a, "ai.json", "{}", now_ms() - 60_000);
        if std::fs::metadata(dir_a.join("apps").join(pal)).unwrap().created().is_err() {
            eprintln!("(a disk that does not say when a file was made: not tried)");
            return;
        }
        converse(&mut a, &mut b);
        for (n, by_there, restarted) in [(0, false, false), (1, true, false), (2, false, true)] {
            std::fs::remove_dir_all(if by_there { &dir_b } else { &dir_a }.join("apps/assistant/pals/her")).unwrap();
            converse(&mut a, &mut b);
            assert_eq!((text_of(&dir_a, pal), text_of(&dir_b, pal)), (None, None), "{n}");
            if restarted {
                drop(a);
                a = Sync::open_with(dir_a.join("apps"), dir_a.join("local"), false);
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
            write_at(&dir_a, pal, "her", now_ms() - 3_600_000);
            write_at(&dir_a, seen, "figure", made);
            converse(&mut a, &mut b);
            for (end, dir) in [("here", &dir_a), ("there", &dir_b)] {
                assert_eq!((text_of(dir, pal).as_deref(), text_of(dir, seen).as_deref()), (Some("her"), Some("figure")), "{n}, {end}: gone again");
            }
        }
    }
}
