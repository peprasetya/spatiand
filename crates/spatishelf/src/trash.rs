//! The trash, as each system has it, so that SpatiShelf's trash and the system's own file
//! manager's are one trash both ways.
//!
//! * **Linux (the Deck)**: the freedesktop.org Trash specification
//!   (<https://specifications.freedesktop.org/trash-spec/latest/>), which Dolphin, Nautilus and
//!   every other file manager there follow: the home trash `$XDG_DATA_HOME/Trash` (by default
//!   `~/.local/share/Trash`) with `files/` and `info/<name>.trashinfo`; for what is on another
//!   disk, that disk's own `$topdir/.Trash/$uid` (made by its administrator, sticky, not a link)
//!   or else `$topdir/.Trash-$uid`, made when first wanted -- the spec's own rule for a machine
//!   that has no trash yet. A disk where neither can be made has its things copied into the
//!   home trash (the spec allows it) and taken off the disk.
//! * **Android (the Beam Pro)**: Android has no trash for files (MediaStore's covers its own
//!   media only), so SpatiShelf keeps one in the same format, at the top of each storage
//!   volume: `/storage/emulated/0/.Trash-spatiand` (what `/sdcard` is), and
//!   `/storage/XXXX-XXXX/.Trash-spatiand` on a card. On the volume, so that putting something
//!   in it is a rename, not a copy; in shared storage, so that it outlives the app being
//!   reinstalled (the app's own folders do not); named for Spatiand rather than for the uid,
//!   which Android changes when the app is installed again; hidden and with a `.nomedia`, so
//!   that the gallery and other apps do not show what is in it.
//! * **The Mac**: Finder's own Trash (`trash_mac.rs`): put there by `NSFileManager`, so that
//!   Finder's Put Back works for it too, listed from `~/.Trash` and each disk's
//!   `.Trashes/<uid>`, where each thing came from read from the Trash's `.DS_Store`
//!   (`ds_store.rs`) as Finder wrote it.
//!
//! Everything but the Mac's few calls is plain file work, tested below (and the `.DS_Store`
//! reader in its own file, on every system).

use std::ffi::OsString;
use std::io::{self, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;

#[cfg(target_os = "macos")]
#[path = "trash_mac.rs"]
mod mac;

/// Finder's records, read: used on the Mac, tested everywhere.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[path = "ds_store.rs"]
pub mod ds_store;

/// Something in the trash.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// Where it is now, in the trash.
    pub file: PathBuf,
    /// Its name as it was (the trash's own may have a number added).
    pub name: String,
    /// Where it was, when known.
    pub origin: Option<PathBuf>,
    /// When it was put in the trash, in seconds since 1970.
    pub deleted: Option<i64>,
    pub folder: bool,
    /// All of it, a folder's things included.
    pub size: u64,
}

/// A freedesktop trash: its `files` and `info` folders, and, for one at the top of a disk,
/// that top, which the paths in its info files are written from.
#[derive(Debug, Clone, PartialEq)]
pub struct Can {
    pub root: PathBuf,
    pub top: Option<PathBuf>,
}

impl Can {
    pub fn files(&self) -> PathBuf {
        self.root.join("files")
    }

    pub fn info(&self) -> PathBuf {
        self.root.join("info")
    }

    fn info_of(&self, name: &std::ffi::OsStr) -> PathBuf {
        let mut file = name.to_os_string();
        file.push(".trashinfo");
        self.info().join(file)
    }

    /// Make its folders, as the spec has them made: for the user alone.
    pub fn make(&self) -> io::Result<()> {
        use std::os::unix::fs::DirBuilderExt;
        for dir in [&self.root, &self.files(), &self.info()] {
            if !dir.is_dir() {
                std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
            }
        }
        Ok(())
    }

    /// What its info files say `path` was: relative to the disk's top for a disk's own trash
    /// (when it is on it), else whole.
    fn written(&self, path: &Path) -> PathBuf {
        match &self.top {
            Some(top) => path.strip_prefix(top).map(Path::to_path_buf).unwrap_or_else(|_| path.to_path_buf()),
            None => path.to_path_buf(),
        }
    }

    /// Where an info file's `Path` was.
    fn origin(&self, written: &Path) -> PathBuf {
        match &self.top {
            Some(top) if written.is_relative() => top.join(written),
            _ => written.to_path_buf(),
        }
    }

    /// Put `path` (whole, as it is) in this trash, `stamp` being when (see [`stamp`]). The
    /// name in the trash is the thing's own, or with a number if that is taken; it is claimed by
    /// making its info file first, as the spec says, so that two putting at once cannot take
    /// one name. Moved by renaming when `copy` is false, else copied and taken away (another
    /// disk's thing into the home trash). Where it is in the trash.
    pub fn put(&self, path: &Path, stamp: &str, copy: bool) -> io::Result<PathBuf> {
        self.make()?;
        let name = path.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "that cannot be put in the trash"))?.to_os_string();
        let (stem, ending) = split_name(&name);
        let mut n = 1;
        let (target, info) = loop {
            let candidate = numbered(&stem, &ending, n, NAME_MOST - ".trashinfo".len());
            n += 1;
            let target = self.files().join(&candidate);
            if target.symlink_metadata().is_ok() {
                continue;
            }
            let info = self.info_of(&candidate);
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&info) {
                Ok(mut file) => {
                    file.write_all(info_text(&self.written(path), stamp).as_bytes())?;
                    break (target, info);
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        };
        let mut moved = if copy { Err(io::Error::from_raw_os_error(libc::EXDEV)) } else { std::fs::rename(path, &target) };
        // Copied to another disk's -- or what the system takes for one, though its number is the
        // same (a folder mounted a second time, a part of a disk of its own).
        if moved.as_ref().is_err_and(|e| e.raw_os_error() == Some(libc::EXDEV)) {
            moved = copy_then_remove(path, || target.clone()).map(|_| ());
        }
        if let Err(e) = moved {
            // Its info file goes only with nothing in the trash by it: a folder taken partly off
            // its disk is kept whole in the trash, where it came from known.
            if target.symlink_metadata().is_err() {
                let _ = std::fs::remove_file(&info);
            }
            return Err(e);
        }
        Ok(target)
    }

    /// What is in it: each info file and its thing; a thing with no info file too (where it
    /// came from not known), and an info file with no thing is not shown.
    pub fn list(&self) -> Vec<Entry> {
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for entry in std::fs::read_dir(self.info()).into_iter().flatten().flatten() {
            let file_name = entry.file_name();
            let Some(stem) = file_name.as_bytes().strip_suffix(b".trashinfo") else { continue };
            let stem = OsString::from_vec(stem.to_vec());
            let file = self.files().join(&stem);
            let Ok(meta) = file.symlink_metadata() else { continue };
            let (origin, deleted) = std::fs::read_to_string(entry.path()).map(|t| parse_info(&t)).unwrap_or((None, None));
            let origin = origin.map(|o| self.origin(&o));
            let name = origin.as_ref().and_then(|o| o.file_name()).unwrap_or(&stem).to_string_lossy().into_owned();
            out.push(Entry { size: size_of(&file), file, name, origin, deleted: deleted.as_deref().and_then(parse_stamp), folder: meta.is_dir() });
            seen.insert(stem);
        }
        for entry in std::fs::read_dir(self.files()).into_iter().flatten().flatten() {
            if seen.contains(&entry.file_name()) || is_part(&entry.file_name().to_string_lossy()) {
                continue;
            }
            let file = entry.path();
            let folder = file.symlink_metadata().is_ok_and(|m| m.is_dir());
            out.push(Entry { size: size_of(&file), name: entry.file_name().to_string_lossy().into_owned(), file, origin: None, deleted: None, folder });
        }
        out
    }

    /// Put a thing back where it was. A folder it was in that is not there any more is made
    /// again; something there by its name already, it comes back beside it with a number.
    /// Where it went.
    pub fn restore(&self, file: &Path) -> Result<PathBuf, String> {
        let name = file.file_name().ok_or("not in the trash")?;
        let info = self.info_of(name);
        let text = std::fs::read_to_string(&info).map_err(|_| "Where it came from is not known: drag it to where it is to go.".to_string())?;
        let origin = parse_info(&text).0.map(|o| self.origin(&o)).ok_or("Where it came from is not known: drag it to where it is to go.")?;
        let to = put_back(file, &origin)?;
        let _ = std::fs::remove_file(&info);
        Ok(to)
    }

    /// Gone for good, and its info file with it.
    pub fn purge(&self, file: &Path) -> io::Result<()> {
        remove_shut(file)?;
        if let Some(name) = file.file_name() {
            let _ = std::fs::remove_file(self.info_of(name));
        }
        Ok(())
    }

    /// Everything in it gone for good, info files left over included. One that cannot be deleted
    /// does not keep the rest: it stays, with where it came from; what became of each.
    pub fn empty(&self) -> Vec<io::Result<()>> {
        let gone = std::fs::read_dir(self.files()).into_iter().flatten().flatten().map(|entry| self.purge(&entry.path())).collect();
        for entry in std::fs::read_dir(self.info()).into_iter().flatten().flatten() {
            let of = entry.file_name().as_bytes().strip_suffix(b".trashinfo").map(|name| self.files().join(OsString::from_vec(name.to_vec())));
            if of.is_none_or(|file| file.symlink_metadata().is_err()) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        let _ = std::fs::remove_file(self.root.join("directorysizes"));
        gone
    }
}

/// Move a thing out of the trash to `origin`, making the folders on the way, numbered beside
/// what is there already; copied when it is on another disk.
pub fn put_back(file: &Path, origin: &Path) -> Result<PathBuf, String> {
    let folder = origin.parent().ok_or("Where it came from is not known.")?;
    std::fs::create_dir_all(folder).map_err(|e| format!("{} could not be made again: {e}", folder.display()))?;
    let name = origin.file_name().ok_or("Where it came from is not known.")?;
    let to = free_place(folder, name);
    match std::fs::rename(file, &to) {
        Ok(()) => Ok(to),
        Err(e) if e.raw_os_error() == Some(libc::EXDEV) => copy_then_remove(file, || free_place(folder, name)).map_err(|e| e.to_string()),
        Err(e) => Err(e.to_string()),
    }
}

/// `name` in `folder`, or with a number ("a 2.jpg") if something is there by it.
fn free_place(folder: &Path, name: &std::ffi::OsStr) -> PathBuf {
    let first = folder.join(name);
    if first.symlink_metadata().is_err() {
        return first;
    }
    let (stem, ending) = split_name(name);
    (2..).map(|n| folder.join(numbered(&stem, &ending, n, NAME_MOST))).find(|p| p.symlink_metadata().is_err()).unwrap()
}

/// How long a name may be, in bytes, on nearly every disk.
const NAME_MOST: usize = 255;

/// A name's part before its ending and the ending with its dot (none for ".bashrc").
fn split_name(name: &std::ffi::OsStr) -> (Vec<u8>, Vec<u8>) {
    let bytes = name.as_bytes();
    match bytes.iter().rposition(|&b| b == b'.') {
        Some(at) if at > 0 => (bytes[..at].to_vec(), bytes[at..].to_vec()),
        _ => (bytes.to_vec(), Vec::new()),
    }
}

/// The `n`th of a name: itself, then "a 2.jpg"; its stem cut short, at a letter, where that would
/// be more than `most` bytes. (What the trash keeps a thing by needs room for its info file's
/// name, or a long name could not be put there; its own name is in the info file.)
fn numbered(stem: &[u8], ending: &[u8], n: usize, most: usize) -> OsString {
    let number = if n == 1 { String::new() } else { format!(" {n}") };
    let mut end = stem.len().min(most.saturating_sub(number.len() + ending.len()));
    while end < stem.len() && end > 0 && stem[end] & 0xC0 == 0x80 {
        end -= 1;
    }
    OsString::from_vec([&stem[..end], number.as_bytes(), ending].concat())
}

pub fn remove(path: &Path) -> io::Result<()> {
    match path.symlink_metadata() {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(e) => Err(e),
    }
}

/// The same of something in the trash, folders that may not be written in it and all (copied off
/// a disc, a Go module): what is asked to go for good goes.
fn remove_shut(path: &Path) -> io::Result<()> {
    fn open(dir: &Path) {
        use std::os::unix::fs::PermissionsExt;
        if let Some(meta) = dir.symlink_metadata().ok().filter(|m| m.is_dir()) {
            let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(meta.permissions().mode() | 0o700));
            std::fs::read_dir(dir).into_iter().flatten().flatten().for_each(|e| open(&e.path()));
        }
    }
    remove(path).or_else(|e| {
        if e.kind() != io::ErrorKind::PermissionDenied {
            return Err(e);
        }
        open(path);
        remove(path)
    })
}

/// What emptying came to: how many could not be deleted, and why the first could not.
fn emptied(gone: impl IntoIterator<Item = io::Result<()>>) -> Result<(), String> {
    let left: Vec<io::Error> = gone.into_iter().filter_map(Result::err).collect();
    match left.first() {
        None => Ok(()),
        Some(e) => Err(format!("{} in the Trash could not be deleted: {e}", if left.len() == 1 { "One item".into() } else { format!("{} items", left.len()) })),
    }
}

// --- copies, whole or not at all -----------------------------------------------------------

/// What is being copied now, by the names it has until it is whole ([`whole`]).
static PARTS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
static STOPPED: AtomicBool = AtomicBool::new(false);

/// This machine, for a part's name: a shared disk's may be another machine's, being written now.
fn host() -> String {
    let mut name = [0u8; 256];
    unsafe { libc::gethostname(name.as_mut_ptr().cast(), name.len() - 1) };
    name.iter().take_while(|&&b| b != 0).filter(|b| b.is_ascii_alphanumeric()).take(32).map(|&b| b as char).collect()
}

/// A name for something being copied into `folder`: hidden, and this process's.
fn part_in(folder: &Path) -> PathBuf {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    folder.join(format!(".spatishelf-{}-{}-{}.part", host(), std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)))
}

/// Whose copy a name as [`part_in`] makes it is: the machine and the process.
fn part_of(name: &str) -> Option<(&str, i32)> {
    let mut words = name.strip_prefix(".spatishelf-")?.strip_suffix(".part")?.split('-');
    let (host, pid, count) = (words.next()?, words.next()?.parse().ok()?, words.next()?);
    (count.parse::<u32>().is_ok() && words.next().is_none()).then_some((host, pid))
}

pub fn is_part(name: &str) -> bool {
    part_of(name).is_some()
}

/// Whether `name` is what a SpatiShelf of this machine was copying when it was killed, or the
/// machine went: of no use to anyone, and nothing else would ever take it away.
pub fn left_part(name: &str) -> bool {
    part_of(name).is_some_and(|(of, pid)| of == host() && pid > 0 && unsafe { libc::kill(pid, 0) } != 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH))
}

/// Something made by `make` whole, or not at all: under a hidden name in the folder it goes to,
/// and given its own -- `to`, asked before and again then, as something may have come by it
/// meanwhile -- once it is all there. What is made only in part, the disk full or a file not to
/// be read, is taken away again; and so is what a tab closed meanwhile was making ([`stop`]).
/// Half a film by the film's name was taken for the film.
pub fn whole(to: impl Fn() -> PathBuf, make: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<PathBuf> {
    let part = part_in(to().parent().unwrap_or(Path::new("/")));
    PARTS.lock().unwrap().push(part.clone());
    let done = make(&part).and_then(|()| {
        let to = to();
        std::fs::rename(&part, &to).map(|()| to)
    });
    if done.is_err() {
        let _ = remove(&part);
    }
    PARTS.lock().unwrap().retain(|p| *p != part);
    done
}

/// Nothing more is copied, the process going: what is there only in part is taken away.
pub fn stop() {
    STOPPED.store(true, Ordering::SeqCst);
    for part in PARTS.lock().unwrap().iter() {
        // (A file may still be coming into a folder as it is taken away: once more, then.)
        let _ = remove(part).or_else(|_| remove(part));
    }
}

/// An error once the process is going ([`stop`]).
pub fn going() -> io::Result<()> {
    if STOPPED.load(Ordering::SeqCst) { Err(io::Error::other("stopped")) } else { Ok(()) }
}

/// Copied (links as links) to where `to` says, then the original taken away: between disks. Not
/// copied at all from a folder it cannot be taken out of (a read-only disk); a copy that fails
/// part way taken away again; and the copy taken away again if the original, a file or a link,
/// is still whole where it was. A folder that could be taken away only in part keeps its copy:
/// that is now the only whole one. Where the copy is.
fn copy_then_remove(from: &Path, to: impl Fn() -> PathBuf) -> io::Result<PathBuf> {
    if let Some(folder) = from.parent().filter(|f| !f.as_os_str().is_empty()) {
        let c = std::ffi::CString::new(folder.as_os_str().as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        if unsafe { libc::access(c.as_ptr(), libc::W_OK) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    let to = whole(to, |part| copy_all(from, part))?;
    let folder = from.symlink_metadata().is_ok_and(|m| m.is_dir());
    remove(from).inspect_err(|_| {
        if !folder {
            let _ = remove(&to);
        }
    })?;
    Ok(to)
}

/// `to`, just copied from a file or a folder that is as `was` says: given when that was last
/// changed -- a photograph's date, what a folder is put in order by -- and, a folder, who may open
/// it (its owner always, or one off a read-only disk could not be moved again). A disk that keeps
/// neither has it as it is. (A Mac's own copy of a file keeps its date by itself.)
pub fn as_it_was(was: &std::fs::Metadata, to: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if was.is_dir() {
        let _ = std::fs::set_permissions(to, std::fs::Permissions::from_mode(was.permissions().mode() & 0o777 | 0o700));
    }
    if let Ok(when) = was.modified() {
        let _ = std::fs::File::open(to).and_then(|to| to.set_modified(when));
    }
}

fn copy_all(from: &Path, to: &Path) -> io::Result<()> {
    going()?;
    let meta = from.symlink_metadata()?;
    if meta.file_type().is_symlink() {
        std::os::unix::fs::symlink(std::fs::read_link(from)?, to)
    } else if meta.is_dir() {
        std::fs::create_dir(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            copy_all(&entry.path(), &to.join(entry.file_name()))?;
        }
        as_it_was(&meta, to);
        Ok(())
    } else if meta.is_file() {
        std::fs::copy(from, to).map(|_| as_it_was(&meta, to))
    } else {
        // A pipe, a socket, a device: copying a pipe waits for ever.
        Err(io::Error::new(io::ErrorKind::Unsupported, format!("{} is not a file or a folder, and is not copied", from.display())))
    }
}

/// All of a thing, a folder's things included, links not followed.
pub fn size_of(path: &Path) -> u64 {
    match path.symlink_metadata() {
        Ok(m) if m.is_dir() => std::fs::read_dir(path).into_iter().flatten().flatten().map(|e| size_of(&e.path())).sum(),
        Ok(m) => m.len(),
        Err(_) => 0,
    }
}

// --- the info file ---------------------------------------------------------------------

/// A `.trashinfo`: where it was, URL-escaped as the spec says, and when, in local time.
pub fn info_text(path: &Path, stamp: &str) -> String {
    format!("[Trash Info]\nPath={}\nDeletionDate={stamp}\n", escape(path.as_os_str().as_bytes()))
}

/// Where a `.trashinfo` says it was, and when (as written).
pub fn parse_info(text: &str) -> (Option<PathBuf>, Option<String>) {
    let mut in_group = false;
    let (mut path, mut date) = (None, None);
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.starts_with('[') {
            in_group = line == "[Trash Info]";
            continue;
        }
        if !in_group {
            continue;
        }
        if let Some(value) = line.strip_prefix("Path=") {
            path = Some(PathBuf::from(OsString::from_vec(unescape(value))));
        } else if let Some(value) = line.strip_prefix("DeletionDate=") {
            date = Some(value.trim().to_string());
        }
    }
    (path, date)
}

/// RFC 2396's escaping, as the spec has it: every byte but the unreserved ones and `/` as
/// `%XX`.
pub fn escape(bytes: &[u8]) -> String {
    let mut out = String::new();
    for &b in bytes {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn unescape(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Some(b) = std::str::from_utf8(&bytes[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

/// A moment as an info file writes it: `YYYY-MM-DDThh:mm:ss`, this machine's local time as its zone is
/// now (`tzset`: glibc's `localtime_r` reads the zone once, and `mktime`, which [`parse_stamp`] reads
/// it back with, each time: written in the one and read in the other, it was hours off).
pub fn stamp(seconds: i64) -> String {
    let t = seconds as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    extern "C" {
        // (Of every C library here; this version of the libc crate does not have it.)
        fn tzset();
    }
    unsafe {
        tzset();
        libc::localtime_r(&t, &mut tm)
    };
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday, tm.tm_hour, tm.tm_min, tm.tm_sec)
}

/// The fields of a written moment: year, month, day, hour, minute, second.
pub fn stamp_fields(text: &str) -> Option<[i32; 6]> {
    let (date, time) = text.trim().split_once('T')?;
    let mut d = date.split('-').map(|n| n.parse::<i32>().ok());
    let mut t = time.get(..8).unwrap_or(time).split(':').map(|n| n.parse::<i32>().ok());
    Some([d.next()??, d.next()??, d.next()??, t.next()??, t.next()??, t.next().flatten().unwrap_or(0)])
}

/// A written moment, in local time, as seconds since 1970.
pub fn parse_stamp(text: &str) -> Option<i64> {
    let [y, mo, d, h, mi, s] = stamp_fields(text)?;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    tm.tm_year = y - 1900;
    tm.tm_mon = mo - 1;
    tm.tm_mday = d;
    tm.tm_hour = h;
    tm.tm_min = mi;
    tm.tm_sec = s;
    tm.tm_isdst = -1;
    let t = unsafe { libc::mktime(&mut tm) };
    (t != -1).then_some(t as i64)
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

// --- which trash ------------------------------------------------------------------------

fn uid() -> u32 {
    unsafe { libc::getuid() }
}

fn device(path: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).ok().map(|m| m.dev())
}

/// The home trash: `$XDG_DATA_HOME/Trash`, by default `~/.local/share/Trash`. None on
/// Android, whose files are on the storage volumes, not in the app's home.
pub fn home_can() -> Option<Can> {
    if cfg!(target_os = "android") {
        return None;
    }
    let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    Some(Can { root: data.join("Trash"), top: None })
}

/// The disk's own trash at `top`, for this user: `.Trash/$uid` where the administrator made a
/// `.Trash` for everyone (a folder, sticky, not a link), else `.Trash-$uid`. On Android, the
/// volume's `.Trash-spatiand`.
pub fn top_can(top: &Path, android: bool) -> Can {
    if android {
        return Can { root: top.join(".Trash-spatiand"), top: Some(top.to_path_buf()) };
    }
    let shared = top.join(".Trash");
    if let Ok(meta) = shared.symlink_metadata() {
        use std::os::unix::fs::PermissionsExt;
        if meta.is_dir() && meta.permissions().mode() & 0o1000 != 0 {
            return Can { root: shared.join(uid().to_string()), top: Some(top.to_path_buf()) };
        }
    }
    Can { root: top.join(format!(".Trash-{}", uid())), top: Some(top.to_path_buf()) }
}

/// The top of the disk `path` is on: the last folder up from it on the same disk. A link is on
/// the disk it is on, not the one it leads to: it is the link that is put in the trash.
pub fn top_of(path: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let dev = path.symlink_metadata().ok().map(|m| m.dev())?;
    let mut at = path.parent()?.to_path_buf();
    if device(&at) != Some(dev) {
        return Some(path.to_path_buf());
    }
    while let Some(up) = at.parent() {
        if device(up) != Some(dev) {
            break;
        }
        at = up.to_path_buf();
    }
    Some(at)
}

/// The Android storage volume `path` is on: `/storage/emulated/<user>` (where `/sdcard`
/// leads) or a card's `/storage/XXXX-XXXX`.
pub fn android_volume(path: &Path) -> Option<PathBuf> {
    let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let parts: Vec<_> = real.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    match parts.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["/", "storage", "emulated", user, ..] => Some(PathBuf::from(format!("/storage/emulated/{user}"))),
        ["/", "storage", card, ..] if *card != "self" && *card != "emulated" => Some(PathBuf::from(format!("/storage/{card}"))),
        _ => None,
    }
}

/// Every trash there is on this machine: the home one and each disk's (Linux), each volume's
/// (Android). Not a network disk's ([`every_can`]): the window's own thread asks this.
pub fn cans() -> Vec<Can> {
    let mut out = Vec::new();
    if cfg!(target_os = "android") {
        let mut volumes = vec![PathBuf::from("/storage/emulated/0")];
        for entry in std::fs::read_dir("/storage").into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name != "emulated" && name != "self" {
                volumes.push(entry.path());
            }
        }
        out.extend(volumes.into_iter().map(|v| top_can(&v, true)).filter(|c| c.root.is_dir()));
        return out;
    }
    out.extend(home_can());
    // Each disk's, where one has been made.
    for (top, _) in tops(&mounts()).into_iter().filter(|(_, far)| !far) {
        for can in cans_at(&top) {
            if can.root.is_dir() && !out.contains(&can) {
                out.push(can);
            }
        }
    }
    out
}

/// Where a disk's trash may be: the administrator's `.Trash`, or this user's own.
fn cans_at(top: &Path) -> [Can; 2] {
    [top.join(".Trash").join(uid().to_string()), top.join(format!(".Trash-{}", uid()))].map(|root| Can { root, top: Some(top.to_path_buf()) })
}

/// Every trash, the network disks' too: what is put in the trash there goes into that disk's own
/// ([`can_for`]), and it was in no list, never emptied and not to be put back. Each is given a
/// second to answer, on a thread of its own: a look at a disk that has gone away can hang.
fn every_can() -> Vec<Can> {
    let mut out = cans();
    if cfg!(target_os = "android") {
        return out;
    }
    let (tell, told) = std::sync::mpsc::channel();
    for (top, _) in tops(&mounts()).into_iter().filter(|(_, far)| *far) {
        let tell = tell.clone();
        std::thread::spawn(move || tell.send(cans_at(&top).into_iter().filter(|c| c.root.is_dir()).collect::<Vec<_>>()));
    }
    drop(tell);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(1);
    while let Ok(found) = told.recv_timeout(until.saturating_duration_since(std::time::Instant::now())) {
        for can in found {
            if !out.contains(&can) {
                out.push(can);
            }
        }
    }
    out
}

fn mounts() -> String {
    std::fs::read_to_string("/proc/self/mounts").unwrap_or_default()
}

/// The disks of files among a `/proc/self/mounts`, by their tops, and whether each is over the
/// network (or a program's, which may not answer either): those whose own trash is looked in,
/// and so those alone whose own trash anything is put in.
fn tops(mounts: &str) -> Vec<(PathBuf, bool)> {
    let system = |top: &Path| top == Path::new("/") || ["/proc", "/sys", "/dev"].iter().any(|s| top.starts_with(s));
    mount_points(mounts)
        .into_iter()
        .filter(|(top, kind)| !system(top) && !NOT_DISKS.contains(&kind.as_str()))
        .map(|(top, kind)| (top, NETWORK.contains(&kind.as_str()) || kind.starts_with("fuse.") && kind != "fuse.ntfs-3g"))
        .collect()
}

/// What is not a disk of files, among the mounts: the kernel's own.
const NOT_DISKS: &[&str] = &[
    "proc", "sysfs", "devtmpfs", "devpts", "cgroup", "cgroup2", "securityfs", "debugfs", "tracefs", "pstore", "bpf", "mqueue", "hugetlbfs", "configfs", "fusectl", "autofs", "binfmt_misc", "nsfs", "efivarfs", "ramfs", "rpc_pipefs", "overlay", "squashfs", "selinuxfs",
];

const NETWORK: &[&str] = &["nfs", "nfs4", "cifs", "smb3", "9p"];

/// The mount points of a `/proc/self/mounts`, with their kinds (spaces in a path written
/// `\040`).
pub fn mount_points(text: &str) -> Vec<(PathBuf, String)> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split(' ');
            let (_, at, kind) = (fields.next()?, fields.next()?, fields.next()?);
            Some((PathBuf::from(at.replace("\\040", " ").replace("\\011", "\t").replace("\\134", "\\")), kind.to_string()))
        })
        .collect()
}

/// Which trash `path` goes into, and whether it is copied there (another disk with no trash
/// of its own to be had).
fn can_for(path: &Path) -> Result<(Can, bool), String> {
    if cfg!(target_os = "android") {
        let volume = android_volume(path).ok_or("There is no trash for this place.")?;
        let can = top_can(&volume, true);
        can.make().map_err(|e| e.to_string())?;
        // What is in it is not the gallery's.
        let _ = std::fs::OpenOptions::new().create(true).append(true).open(can.root.join(".nomedia"));
        return Ok((can, false));
    }
    let home = home_can().ok_or("There is no home folder for a trash.")?;
    // The home trash's disk, from the nearest folder of it that is there.
    let mut probe = home.root.clone();
    while !probe.exists() {
        if !probe.pop() {
            break;
        }
    }
    let here = device(path.parent().unwrap_or(path));
    if here.is_some() && here == device(&probe) {
        return Ok((home, false));
    }
    // Only one that is looked in: anywhere else -- a part of a disk with a number of its own -- what
    // was put in the trash was in no trash that is shown.
    let looked_in = tops(&mounts());
    if let Some(top) = top_of(path).filter(|top| looked_in.iter().any(|(t, _)| t == top)) {
        let can = top_can(&top, false);
        if can.make().is_ok() {
            return Ok((can, false));
        }
    }
    Ok((home, true))
}

/// The trash a thing in one is in, if it is at its top.
pub fn can_holding(file: &Path) -> Option<Can> {
    #[cfg(target_os = "macos")]
    {
        let _ = file;
        None
    }
    #[cfg(not(target_os = "macos"))]
    {
        can_holding_in(file, &cans())
    }
}

/// The same, among trashes already found: the mounts are not read again.
#[cfg(not(target_os = "macos"))]
fn can_holding_in(file: &Path, cans: &[Can]) -> Option<Can> {
    {
        let files = file.parent()?;
        if files.file_name()? != "files" {
            return None;
        }
        let root = files.parent()?;
        let can = cans.iter().find(|c| c.root == root).cloned();
        can.or_else(|| {
            // One not on the list (a disk's trash looked at directly): known by its shape.
            let name = root.file_name()?.to_string_lossy().into_owned();
            let shaped = name == "Trash" || name.starts_with(".Trash-") || root.parent().and_then(|p| p.file_name()).is_some_and(|n| n == ".Trash");
            (shaped && root.join("info").is_dir()).then(|| Can { root: root.to_path_buf(), top: if name == "Trash" { None } else { root.parent().map(|p| if name.starts_with(".Trash-") { p.to_path_buf() } else { p.parent().unwrap_or(p).to_path_buf() }) } })
        })
    }
}

/// Whether `path` is in a trash, anywhere down: what is there is deleted for good, not put in
/// the trash again.
pub fn is_within(path: &Path) -> bool {
    trashes().hold(path)
}

/// The trashes there are, found once (on Linux from `/proc/self/mounts`), for asking of many
/// paths -- a selection -- whether each is in one.
pub struct Trashes {
    #[cfg(not(target_os = "macos"))]
    cans: Vec<Can>,
}

pub fn trashes() -> Trashes {
    Trashes {
        #[cfg(not(target_os = "macos"))]
        cans: cans(),
    }
}

impl Trashes {
    /// Whether `path` is in one of them, anywhere down.
    pub fn hold(&self, path: &Path) -> bool {
        #[cfg(target_os = "macos")]
        {
            return mac::is_within(path);
        }
        #[allow(unreachable_code)]
        #[cfg(not(target_os = "macos"))]
        {
            let mut at = Some(path);
            while let Some(p) = at {
                if can_holding_in(p, &self.cans).is_some() {
                    return true;
                }
                at = p.parent();
            }
            false
        }
    }
}

// --- what SpatiShelf does ---------------------------------------------------------------

/// Into the trash.
pub fn put(path: &Path) -> Result<(), String> {
    if path.symlink_metadata().is_err() {
        return Err(format!("{} is not there any more.", path.display()));
    }
    if is_within(path) {
        return Err("That is in the Trash already.".into());
    }
    #[cfg(target_os = "macos")]
    {
        return mac::put(path);
    }
    #[allow(unreachable_code)]
    {
        let (can, copy) = can_for(path)?;
        // Kept as the path was given, as the file manager shows it: a link to a folder stays
        // the link it was gone through.
        let whole = if path.is_absolute() { path.to_path_buf() } else { std::env::current_dir().map(|d| d.join(path)).unwrap_or_else(|_| path.to_path_buf()) };
        can.put(&whole, &stamp(now()), copy).map(|_| ()).map_err(|e| e.to_string())
    }
}

/// What is in every trash.
pub fn list() -> Result<Vec<Entry>, String> {
    #[cfg(target_os = "macos")]
    {
        return mac::list();
    }
    #[allow(unreachable_code)]
    Ok(every_can().iter().flat_map(Can::list).collect())
}

/// The folders whose changes change what the trash holds: to watch.
pub fn folders() -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        return mac::folders();
    }
    #[allow(unreachable_code)]
    {
        let mut out: Vec<PathBuf> = every_can().iter().flat_map(|c| [c.files(), c.info()]).collect();
        // The home trash before anything has been put in it: its folders are made now, so
        // that the first thing put in it from anywhere is seen.
        if let Some(home) = home_can() {
            if !home.root.is_dir() && home.make().is_ok() {
                out.extend([home.files(), home.info()]);
            }
        }
        out
    }
}

/// Put back where it came from. Where it went.
pub fn restore(file: &Path) -> Result<PathBuf, String> {
    #[cfg(target_os = "macos")]
    {
        return mac::restore(file);
    }
    #[allow(unreachable_code)]
    can_holding(file).ok_or("That is not in the Trash.")?.restore(file)
}

/// Gone for good.
pub fn purge(file: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        return mac::purge(file);
    }
    #[allow(unreachable_code)]
    match can_holding(file) {
        Some(can) => can.purge(file).map_err(|e| e.to_string()),
        None => remove(file).map_err(|e| e.to_string()),
    }
}

/// A thing at the top of a trash moved out of it some other way than Put back (dragged
/// elsewhere): its info file goes too.
pub fn moved_out(file: &Path) {
    #[cfg(target_os = "macos")]
    {
        mac::moved_out(file);
    }
    #[cfg(not(target_os = "macos"))]
    if let (Some(can), Some(name)) = (can_holding(file), file.file_name()) {
        let _ = std::fs::remove_file(can.info_of(name));
    }
}

/// Every trash emptied.
pub fn empty() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        return mac::empty();
    }
    #[allow(unreachable_code)]
    emptied(every_can().iter().flat_map(Can::empty))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **The zone is this machine's as it is now, not as it was when the program began** (glibc's
    /// `localtime_r` reads it once). In a process of its own: a process has one zone, and the other
    /// tests are in this one.
    #[test]
    fn a_zone_changed_while_the_program_runs_is_the_one_it_says() {
        if std::env::var_os("SPATIAND_TEST_ZONE").is_none() {
            let ran = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["trash::tests::a_zone_changed_while_the_program_runs_is_the_one_it_says", "--exact"])
                .env("SPATIAND_TEST_ZONE", "1")
                .env("TZ", "JKT-7")
                .output()
                .unwrap();
            let said = String::from_utf8_lossy(&ran.stdout);
            assert!(ran.status.success() && said.contains("1 passed"), "{said}");
            return;
        }
        assert_eq!(stamp(1_793_191_200), "2026-10-28T19:40:00");
        std::env::set_var("TZ", "XYZ-12");
        assert_eq!(stamp(1_793_191_200), "2026-10-29T00:40:00");
        assert_eq!(parse_stamp(&stamp(1_793_191_200)), Some(1_793_191_200));
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("spatishelf-trash-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn paths_are_escaped_as_the_spec_says() {
        assert_eq!(escape(b"/home/me/a b/caf\xc3\xa9 #1%.txt"), "/home/me/a%20b/caf%C3%A9%20%231%25.txt");
        assert_eq!(unescape("/home/me/a%20b/caf%C3%A9%20%231%25.txt"), b"/home/me/a b/caf\xc3\xa9 #1%.txt");
        assert_eq!(unescape("50%"), b"50%", "a lone % stays");
        assert_eq!(unescape("%zz"), b"%zz");
    }

    #[test]
    fn info_files_read_back() {
        let text = info_text(Path::new("/home/me/Photos/a b.jpg"), "2026-11-15T09:08:07");
        assert_eq!(text, "[Trash Info]\nPath=/home/me/Photos/a%20b.jpg\nDeletionDate=2026-11-15T09:08:07\n");
        assert_eq!(parse_info(&text), (Some(PathBuf::from("/home/me/Photos/a b.jpg")), Some("2026-11-15T09:08:07".into())));
        // Dolphin's, with a group before and a line ending of its own.
        let kde = "[Other]\nPath=/nope\n[Trash Info]\r\nPath=Music/x.flac\r\nDeletionDate=2020-01-02T03:04:05\r\n";
        assert_eq!(parse_info(kde), (Some(PathBuf::from("Music/x.flac")), Some("2020-01-02T03:04:05".into())));
        assert_eq!(stamp_fields("2026-11-15T09:08:07"), Some([2026, 11, 15, 9, 8, 7]));
        assert_eq!(stamp_fields("nonsense"), None);
    }

    #[test]
    fn a_moment_written_and_read_is_itself() {
        let t = 1_794_000_000;
        assert_eq!(parse_stamp(&stamp(t)), Some(t));
    }

    #[test]
    fn put_listed_put_back_and_names_that_clash() {
        let dir = scratch("put");
        let can = Can { root: dir.join("Trash"), top: None };
        std::fs::create_dir_all(dir.join("Photos/2024")).unwrap();
        std::fs::write(dir.join("Photos/a b.jpg"), b"one").unwrap();
        std::fs::write(dir.join("Photos/2024/a b.jpg"), b"two!").unwrap();
        let first = can.put(&dir.join("Photos/a b.jpg"), "2026-11-15T09:08:07", false).unwrap();
        let second = can.put(&dir.join("Photos/2024/a b.jpg"), "2026-11-15T09:08:08", false).unwrap();
        assert_eq!(first, can.files().join("a b.jpg"));
        assert_eq!(second, can.files().join("a b 2.jpg"), "the second of a name is numbered");
        assert!(can.info().join("a b 2.jpg.trashinfo").is_file());
        assert!(!dir.join("Photos/a b.jpg").exists());
        let listed = can.list();
        assert_eq!(listed.len(), 2);
        let numbered = listed.iter().find(|e| e.file == second).unwrap();
        assert_eq!(numbered.name, "a b.jpg", "shown by its own name");
        assert_eq!(numbered.origin.as_deref(), Some(dir.join("Photos/2024/a b.jpg").as_path()));
        assert_eq!(numbered.size, 4);
        assert!(numbered.deleted.is_some());
        // Something has come by its name meanwhile: back beside it, numbered.
        std::fs::write(dir.join("Photos/a b.jpg"), b"new").unwrap();
        assert_eq!(can.restore(&first).unwrap(), dir.join("Photos/a b 2.jpg"));
        assert_eq!(std::fs::read(dir.join("Photos/a b 2.jpg")).unwrap(), b"one");
        assert!(!can.info().join("a b.jpg.trashinfo").exists(), "its info file goes with it");
        // The folder it was in has gone: made again.
        std::fs::remove_dir_all(dir.join("Photos/2024")).unwrap();
        assert_eq!(can.restore(&second).unwrap(), dir.join("Photos/2024/a b.jpg"));
        assert_eq!(std::fs::read(dir.join("Photos/2024/a b.jpg")).unwrap(), b"two!");
        assert!(can.list().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn folders_their_size_purging_and_emptying() {
        let dir = scratch("empty");
        let can = Can { root: dir.join("Trash"), top: None };
        std::fs::create_dir_all(dir.join("Old/inner")).unwrap();
        std::fs::write(dir.join("Old/inner/f"), vec![0u8; 1000]).unwrap();
        std::fs::write(dir.join("Old/g"), vec![0u8; 24]).unwrap();
        std::os::unix::fs::symlink("/etc", dir.join("Old/link")).unwrap();
        std::fs::write(dir.join("note.txt"), b"x").unwrap();
        let old = can.put(&dir.join("Old"), "2026-11-15T09:08:07", false).unwrap();
        let note = can.put(&dir.join("note.txt"), "2026-11-15T09:08:07", false).unwrap();
        let listed = can.list();
        let folder = listed.iter().find(|e| e.file == old).unwrap();
        assert!(folder.folder);
        assert!(folder.size >= 1024 && folder.size < 1024 + 100, "the link counted as itself, not what it leads to: {}", folder.size);
        // A thing with no info file (put there by hand) is shown, from nowhere known.
        std::fs::write(can.files().join("stray"), b"s").unwrap();
        assert!(can.list().iter().any(|e| e.name == "stray" && e.origin.is_none()));
        assert!(can.restore(&can.files().join("stray")).is_err(), "where it goes back to is not known");
        can.purge(&note).unwrap();
        assert!(!note.exists() && !can.info().join("note.txt.trashinfo").exists());
        assert!(Path::new("/etc").is_dir(), "a link is taken away, not what it leads to");
        emptied(can.empty()).unwrap();
        assert!(can.list().is_empty());
        assert_eq!(std::fs::read_dir(can.info()).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_disks_trash_writes_paths_from_its_top_and_copies_when_it_must() {
        let dir = scratch("top");
        std::fs::create_dir_all(dir.join("disk/Music")).unwrap();
        std::fs::write(dir.join("disk/Music/x.flac"), b"flac").unwrap();
        let can = top_can(&dir.join("disk"), false);
        assert_eq!(can.root, dir.join(format!("disk/.Trash-{}", uid())));
        let put = can.put(&dir.join("disk/Music/x.flac"), "2026-11-15T09:08:07", true).unwrap();
        let text = std::fs::read_to_string(can.info().join("x.flac.trashinfo")).unwrap();
        assert!(text.contains("\nPath=Music/x.flac\n"), "relative to the disk's top: {text}");
        assert_eq!(can.list()[0].origin.as_deref(), Some(dir.join("disk/Music/x.flac").as_path()));
        assert_eq!(std::fs::read(&put).unwrap(), b"flac");
        assert!(!dir.join("disk/Music/x.flac").exists(), "copied, then taken away");
        // The administrator's shared .Trash, sticky: this user's folder in it.
        std::fs::create_dir_all(dir.join("disk2/.Trash")).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.join("disk2/.Trash"), std::fs::Permissions::from_mode(0o1777)).unwrap();
        assert_eq!(top_can(&dir.join("disk2"), false).root, dir.join(format!("disk2/.Trash/{}", uid())));
        // Not sticky: not to be trusted, so the user's own.
        std::fs::set_permissions(dir.join("disk2/.Trash"), std::fs::Permissions::from_mode(0o777)).unwrap();
        assert_eq!(top_can(&dir.join("disk2"), false).root, dir.join(format!("disk2/.Trash-{}", uid())));
        assert_eq!(top_can(&dir.join("disk2"), true).root, dir.join("disk2/.Trash-spatiand"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_cannot_be_taken_off_its_disk_leaves_nothing_in_the_trash() {
        use std::os::unix::fs::PermissionsExt;
        if uid() == 0 {
            return; // root may write anywhere: nothing is read-only to it.
        }
        let dir = scratch("readonly");
        let can = Can { root: dir.join("Trash"), top: None };
        std::fs::create_dir_all(dir.join("disk/Music")).unwrap();
        std::fs::write(dir.join("disk/Music/x.flac"), b"flac").unwrap();
        // A socket is not copied: a copy that fails part way.
        std::fs::create_dir_all(dir.join("disk/Old")).unwrap();
        std::fs::write(dir.join("disk/Old/a"), b"a").unwrap();
        std::os::unix::net::UnixListener::bind(dir.join("disk/Old/socket")).unwrap();
        std::fs::set_permissions(dir.join("disk/Music"), std::fs::Permissions::from_mode(0o555)).unwrap();
        assert!(can.put(&dir.join("disk/Music/x.flac"), "2026-11-15T09:08:07", true).is_err());
        std::fs::set_permissions(dir.join("disk/Music"), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(can.put(&dir.join("disk/Old"), "2026-11-15T09:08:07", true).is_err());
        assert_eq!(std::fs::read(dir.join("disk/Music/x.flac")).unwrap(), b"flac", "left where it was");
        assert!(dir.join("disk/Old/a").exists());
        assert_eq!(std::fs::read_dir(can.files()).unwrap().count(), 0, "no copy left behind");
        assert_eq!(std::fs::read_dir(can.info()).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_top_of_a_disk_is_where_its_device_ends() {
        // /proc is a disk of its own on every Linux; its files' top is it.
        if Path::new("/proc/cpuinfo").exists() {
            assert_eq!(top_of(Path::new("/proc/cpuinfo")), Some(PathBuf::from("/proc")));
        }
        assert_eq!(top_of(Path::new("/no/such/thing")), None);
        // A link to another disk is on its own: not the top of a disk, and one leading nowhere
        // has a disk too.
        let dir = scratch("toplink");
        std::os::unix::fs::symlink("/proc/cpuinfo", dir.join("cpu")).unwrap();
        std::os::unix::fs::symlink("/no/such/thing", dir.join("nowhere")).unwrap();
        let top = top_of(&dir).unwrap();
        if Path::new("/proc/cpuinfo").exists() {
            assert_eq!(top_of(&dir.join("cpu")), Some(top.clone()));
        }
        assert_eq!(top_of(&dir.join("nowhere")), Some(top));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mounts_and_android_volumes() {
        let mounts = "/dev/nvme0n1p2 / ext4 rw 0 0\nproc /proc proc rw 0 0\n/dev/sda1 /run/media/me/My\\040Disk exfat rw 0 0\n";
        assert_eq!(mount_points(mounts)[2], (PathBuf::from("/run/media/me/My Disk"), "exfat".to_string()));
        // Looked in for a trash, and put into: this machine's disks at once, the network's with
        // care, one in memory too; the kernel's own and the system's never.
        let more = format!("{mounts}nas:/data /home/me/data nfs4 rw 0 0\ntmpfs /tmp tmpfs rw 0 0\nme@pc: /home/me/pc fuse.sshfs rw 0 0\n/dev/sdb1 /mnt/old fuseblk rw 0 0\n/dev/loop1 /snap/core/1 squashfs ro 0 0\ntmpfs /dev/shm tmpfs rw 0 0\n");
        let said: Vec<(String, bool)> = tops(&more).into_iter().map(|(t, far)| (t.to_string_lossy().into_owned(), far)).collect();
        let want = [("/run/media/me/My Disk", false), ("/home/me/data", true), ("/tmp", false), ("/home/me/pc", true), ("/mnt/old", false)];
        assert_eq!(said, want.map(|(t, far)| (t.to_string(), far)));
        assert_eq!(android_volume(Path::new("/storage/emulated/0/DCIM/a.jpg")), Some(PathBuf::from("/storage/emulated/0")));
        assert_eq!(android_volume(Path::new("/storage/1A2B-3C4D/Music")), Some(PathBuf::from("/storage/1A2B-3C4D")));
        assert_eq!(android_volume(Path::new("/data/local/tmp/x")), None);
    }

    // A Mac's trash is Finder's, not known by a freedesktop shape (`can_holding` is None there).
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn a_trash_is_known_by_its_shape() {
        let dir = scratch("shape");
        let can = top_can(&dir, false);
        std::fs::write(dir.join("f"), b"").unwrap();
        let put = can.put(&dir.join("f"), "2026-11-15T09:08:07", false).unwrap();
        let found = can_holding(&put).unwrap();
        assert_eq!(found.root, can.root);
        assert_eq!(found.top.as_deref(), Some(dir.as_path()));
        assert!(is_within(&put) && !is_within(&dir));
        moved_out(&put);
        assert!(!can.info().join("f.trashinfo").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_a_killed_copy_left_is_known_and_a_running_one_s_and_another_machine_s_is_not_that() {
        let name = |host: &str, pid: i64| format!(".spatishelf-{host}-{pid}-3.part");
        let own = part_in(Path::new("/x")).file_name().unwrap().to_string_lossy().into_owned();
        assert!(is_part(&own) && !left_part(&own), "this process's own: {own}");
        // (No process has a number this high.)
        assert!(left_part(&name(&host(), i32::MAX as i64)));
        assert!(is_part(&name("another", i32::MAX as i64)) && !left_part(&name("another", i32::MAX as i64)));
        for other in [".spatishelf-notes.part", "spatishelf-a-1-1.part", ".spatishelf-a-1-1", ".spatishelf-a-b-1.part", ".a.jpg.spatiloupe-1-1.part"] {
            assert!(!is_part(other), "{other}");
        }
    }

    #[test]
    fn a_folder_that_may_not_be_written_can_be_deleted_from_the_trash_and_keeps_nothing_else_in_it() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("stubborn");
        let can = Can { root: dir.join("Trash"), top: None };
        let shut = |p: &Path, mode| std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
        // As copied from a disc, or as Go keeps its modules.
        for name in ["a", "b", "c"] {
            std::fs::create_dir_all(dir.join(name).join("inner")).unwrap();
            std::fs::write(dir.join(name).join("inner/f"), b"x").unwrap();
            shut(&dir.join(name).join("inner"), 0o555);
        }
        std::fs::write(dir.join("note.txt"), b"x").unwrap();
        let put: Vec<PathBuf> = ["a", "b", "c", "note.txt"].iter().map(|n| can.put(&dir.join(n), "2026-11-15T09:08:07", false).unwrap()).collect();
        can.purge(&put[0]).unwrap();
        assert!(!put[0].exists());
        // One that cannot be deleted -- it is there no more, here -- keeps nothing else back.
        assert!(emptied([Err(io::Error::from(io::ErrorKind::NotFound)), Ok(())]).unwrap_err().starts_with("One item in the Trash"));
        emptied(can.empty()).unwrap();
        assert!(can.list().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_long_name_goes_into_the_trash_and_comes_back_as_it_was() {
        let dir = scratch("long");
        let can = Can { root: dir.join("Trash"), top: None };
        // 255 bytes, as long as a name can be, its letters of three bytes each.
        let name = format!("{}.mp4", "\u{6620}".repeat(83)) + "xx";
        assert_eq!(name.len(), 255);
        std::fs::create_dir_all(dir.join("Films")).unwrap();
        for bytes in [b"one", b"two"] {
            std::fs::write(dir.join("Films").join(&name), bytes).unwrap();
            can.put(&dir.join("Films").join(&name), "2026-11-15T09:08:07", false).unwrap();
        }
        let listed = can.list();
        assert_eq!(listed.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), [name.as_str(); 2], "shown by its own name");
        assert!(listed.iter().all(|e| e.file.to_str().is_some()), "no letter cut through");
        let back = can.restore(&listed[0].file).unwrap();
        assert_eq!(back, dir.join("Films").join(&name));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
