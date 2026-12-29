//! Where a file is: on this machine, or on a remote (`remote:folder/file`), reached through
//! the storage service. Everything that reads a file or a folder asks here, so that a remote's
//! pictures are looked at exactly as this machine's are -- read into memory as they are
//! wanted, and kept nowhere. A remote's PDF is the one thing copied onto this machine: SpatiMesh,
//! which shows it, is given files of this machine only ([`fetched`]).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

use spatiand_storage::Storage;

/// A remote and the path in it, if `path` is one.
pub fn remote(path: &Path) -> Option<(String, String)> {
    spatiand_storage::virtual_place(&path.to_string_lossy())
}

/// The storage service, connected to once it is wanted and kept. Not that it could not be: one slow
/// to start -- a machine just switched on -- was "did not answer" to every remote for as long as
/// this ran.
fn storage() -> Result<&'static Storage, String> {
    static STORAGE: OnceLock<Storage> = OnceLock::new();
    match STORAGE.get() {
        Some(storage) => Ok(storage),
        None => Storage::connect().map(|storage| STORAGE.get_or_init(|| storage)),
    }
}

/// The folder a place is in.
pub fn parent(path: &Path) -> Option<PathBuf> {
    match remote(path) {
        Some((r, p)) if p.is_empty() => {
            let _ = r;
            None
        }
        Some((r, p)) => Some(PathBuf::from(match p.rsplit_once('/') {
            Some((dir, _)) => format!("{r}:{dir}"),
            None => format!("{r}:"),
        })),
        None => path.parent().map(Path::to_path_buf),
    }
}

/// A place's last name.
pub fn name(path: &Path) -> String {
    match remote(path) {
        Some((r, p)) if p.is_empty() => r,
        Some((_, p)) => p.rsplit('/').next().unwrap_or(&p).to_string(),
        None => path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned()),
    }
}

/// A file or a folder as the log has it: its kind, and that it is a remote's -- never its name nor
/// where it is, which are the buddy's own business, and which a log sent to someone else would
/// tell. (The window says them, and why a thing would not open.)
pub fn unnamed(path: &Path) -> String {
    let ending = Path::new(&name(path)).extension().and_then(|e| e.to_str()).filter(|e| e.len() <= 8 && e.chars().all(|c| c.is_ascii_alphanumeric())).map(str::to_ascii_lowercase);
    let of = if remote(path).is_some() { " of a remote" } else { "" };
    match ending {
        Some(ending) => format!("a .{ending}{of}"),
        None => format!("a folder or a file with no ending{of}"),
    }
}

/// A copy of a remote's PDF as the log has it: by the name of its folder in the cache, which is
/// made of numbers, and by which the copy can still be found there.
pub fn unnamed_copy(copy: &Path) -> String {
    format!("the copy {}", copy.parent().map(name).unwrap_or_default())
}

/// Why something came to nothing, for the log: not where the words name the file at `path`, or
/// one named after it.
pub fn unnamed_reason<'a>(why: &'a str, path: &Path) -> &'a str {
    let name = name(path);
    let stem = Path::new(&name).file_stem().and_then(|s| s.to_str()).unwrap_or(&name);
    if why.contains(stem) || why.contains('/') { "the window says why" } else { why }
}

pub fn join(folder: &Path, name: &str) -> PathBuf {
    match remote(folder) {
        Some((r, p)) if p.is_empty() => PathBuf::from(format!("{r}:{name}")),
        Some((r, p)) => PathBuf::from(format!("{r}:{}/{name}", p.trim_end_matches('/'))),
        None => folder.join(name),
    }
}

/// A file, whole, into memory.
pub fn read(path: &Path) -> Result<Vec<u8>, String> {
    match remote(path) {
        Some((r, p)) => storage()?.read(&r, &p, 2 << 30),
        None => std::fs::read(path).map_err(|e| e.to_string()),
    }
}

/// A file into memory, no more than `most` bytes of it: what a file names beside itself, which
/// may be any length, and a remote's is not fetched further than is kept.
pub fn read_most(path: &Path, most: u64) -> Result<Vec<u8>, String> {
    match remote(path) {
        Some((r, p)) => storage()?.read(&r, &p, most),
        None => {
            use std::io::Read;
            let mut bytes = Vec::new();
            std::fs::File::open(path).and_then(|file| file.take(most).read_to_end(&mut bytes)).map_err(|e| e.to_string())?;
            Ok(bytes)
        }
    }
}

/// Whether there is something at `path`.
pub fn exists(path: &Path) -> bool {
    match remote(path) {
        Some((r, p)) => storage().and_then(|s| s.exists(&r, &p)).unwrap_or(false),
        None => path.symlink_metadata().is_ok(),
    }
}

/// A file's size and when it was last changed, as its remote says them now (rclone's own words
/// for the time, only to be compared): whether the file there is still the one that was fetched.
pub type Was = (u64, String);

/// What is at `path` now, asked of the remote itself, not taken from a listing made a while ago:
/// `None` if nothing is. (A file of this machine by its own size and time.)
pub fn stamp_of(path: &Path) -> Result<Option<Was>, String> {
    match remote(path) {
        Some((r, p)) => Ok(storage()?.stat(&r, &p)?.filter(|e| !e.is_dir).map(|e| (e.size.max(0) as u64, e.modified))),
        None => match std::fs::metadata(path) {
            Ok(meta) => Ok(meta.is_file().then(|| (meta.len(), modified(&meta)))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        },
    }
}

/// A name for a file being written beside `path`, before it takes its place: hidden, and this
/// program's.
fn beside(path: &Path) -> PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let name = format!(".{}.spatiloupe-{}-{}.part", name(path), std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed));
    match parent(path) {
        Some(folder) => join(&folder, &name),
        None => PathBuf::from(name),
    }
}

/// Write `bytes` into a new file beside `path`, whole and on the disk, with `like`'s permissions
/// if it is given: the first step of writing a file that is not seen half-written.
fn write_beside(path: &Path, bytes: &[u8], like: Option<&Path>) -> Result<PathBuf, String> {
    use std::io::Write;
    let part = beside(path);
    let written = (|| -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&part)?;
        file.write_all(bytes)?;
        if let Some(meta) = like.and_then(|like| std::fs::metadata(like).ok()) {
            unless_unsupported(file.set_permissions(meta.permissions()))?;
        }
        to_disk(&file)
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&part);
        return Err(e.to_string());
    }
    Ok(part)
}

/// A step a disk may not have -- a network share's, a camera card's -- is no failure of the
/// writing: only what it has and fails at is.
fn unless_unsupported(done: std::io::Result<()>) -> std::io::Result<()> {
    match done {
        Err(e) if e.kind() == std::io::ErrorKind::Unsupported || e.raw_os_error() == Some(libc::EINVAL) => Ok(()),
        other => other,
    }
}

/// What was written to `file`, on its disk before it takes its place. A Mac's own way of that
/// (`F_FULLFSYNC`, which is what `sync_all` is there) is refused by disks that are not its own
/// -- "os error 45" on a network share, 2026-11-24 -- and the plain way is then asked for; a
/// disk with neither has the file as written.
fn to_disk(file: &std::fs::File) -> std::io::Result<()> {
    match file.sync_all() {
        Ok(()) => Ok(()),
        Err(_) => {
            use std::os::fd::AsRawFd;
            let plain = if unsafe { libc::fsync(file.as_raw_fd()) } == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) };
            unless_unsupported(plain)
        }
    }
}

/// The folder `path` is in, told that what is in it changed for good.
fn sync_folder(path: &Path) {
    if let Some(folder) = path.parent().and_then(|f| std::fs::File::open(f).ok()) {
        let _ = folder.sync_all();
    }
}

/// Write `bytes` as the file `p` in the remote `r` -- `path`, whole: beside it under another name,
/// then moved to its own if `may` still says so. A write that failed part way may have left what
/// it wrote: taken away, as after a move that failed.
fn write_remote(storage: &Storage, r: &str, p: &str, path: &Path, bytes: &[u8], may: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    let part = remote(&beside(path)).map(|(_, p)| p).ok_or("not a remote's")?;
    storage.write(r, &part, bytes).and_then(|()| may()).and_then(|()| storage.rename(r, &part, p)).inspect_err(|_| {
        let _ = storage.delete(r, &part);
    })
}

/// Write `bytes` over the file at `path`, whole or not at all: into a new file in the same
/// folder, which is then renamed over it -- with its permissions. A remote's, through the storage
/// service: written beside it under another name, then moved over it.
pub fn replace(path: &Path, bytes: &[u8]) -> Result<(), String> {
    match remote(path) {
        Some((r, p)) => write_remote(storage()?, &r, &p, path, bytes, || Ok(())),
        None => {
            // A link is written through, to the file it names: the new file is made beside
            // that one and takes its place, the link left a link. (Renamed over the link's own
            // name, the new file took the link's place, and the file it named stayed as it was.)
            let whole = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
            let path = whole.as_path();
            let part = write_beside(path, bytes, Some(path))?;
            std::fs::rename(&part, path).map_err(|e| {
                let _ = std::fs::remove_file(&part);
                e.to_string()
            })?;
            sync_folder(path);
            Ok(())
        }
    }
}

/// Whether the process `pid` of this machine is running, as far as can be told: one that may not
/// be asked about is.
fn running(pid: i32) -> bool {
    pid > 0 && (unsafe { libc::kill(pid, 0) } == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM))
}

/// How long a part-written file is left alone whoever's it seems to be: one on a shared disk may
/// be another machine's SpatiLoupe's, being written now, whose process is not one of this machine's.
const PART_LEFT_FOR: Duration = Duration::from_secs(600);

/// Whether `name`, last changed `modified`, is a file SpatiLoupe was writing beside another
/// ([`beside`]) when it ended -- killed, or the machine switched off: named as those are, by a
/// process that is not running, and not written to for a while. Such a file is no one's any more.
fn left_part(name: &str, modified: Option<SystemTime>) -> bool {
    let Some(pid) = name.strip_suffix(".part").filter(|_| name.starts_with('.')).and_then(|n| n.rsplit_once(".spatiloupe-")).and_then(|(_, tail)| tail.split_once('-')).and_then(|(pid, count)| count.parse::<u32>().ok().and(pid.parse::<i32>().ok())) else {
        return false;
    };
    let old = modified.and_then(|t| SystemTime::now().duration_since(t).ok()).is_some_and(|age| age > PART_LEFT_FOR);
    old && !running(pid)
}

/// Write `bytes` as a new file at `path`, not over anything there: whole, or not at all.
pub fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let taken = || format!("{} is there already", name(path));
    match remote(path) {
        Some((r, p)) => {
            // (Written by its own name, a copy cut off part way was half a picture by that name.)
            let storage = storage()?;
            let free = || if storage.exists(&r, &p)? { Err(taken()) } else { Ok(()) };
            free()?;
            write_remote(storage, &r, &p, path, bytes, free)
        }
        None => {
            let part = write_beside(path, bytes, None)?;
            if path.symlink_metadata().is_ok() {
                let _ = std::fs::remove_file(&part);
                return Err(taken());
            }
            std::fs::rename(&part, path).map_err(|e| {
                let _ = std::fs::remove_file(&part);
                e.to_string()
            })?;
            sync_folder(path);
            Ok(())
        }
    }
}

/// A remote file to be read about in -- its camera's account -- without fetching it whole: what
/// is read is fetched a piece at a time, as far as it is wanted, by a range each. None for a
/// place on this machine, which is read about in its file.
pub fn pieces(path: &Path) -> Option<Pieces<impl FnMut(u64, u64) -> std::io::Result<(Vec<u8>, Option<u64>)>>> {
    let (r, p) = remote(path)?;
    Some(Pieces::new(move |start, len| storage().and_then(|s| s.read_part(&r, &p, start, len)).map_err(std::io::Error::other)))
}

/// A file read in pieces, each fetched by `fetch(start, len)` (its bytes, and the file's whole
/// length if known) as the reading comes to it and kept: read in order, a file's head is one
/// fetch, and a jump further in -- to where a HEIF's meta box says its Exif is -- one more. No
/// more than [`MOST_PIECES`] is fetched in all, so a reader wanting the whole file is refused,
/// not given it.
pub struct Pieces<F> {
    fetch: F,
    /// The file's length, once an answer has said it.
    length: Option<u64>,
    at: u64,
    /// What has been fetched: where each piece starts, and its bytes.
    held: Vec<(u64, Vec<u8>)>,
    fetched: u64,
}

/// How much of a file is fetched at a time: a phone's HEIC's boxes before its pictures, and its
/// Exif.
pub const PIECE: u64 = 64 << 10;

/// The most of a file fetched in pieces, all told: well past any camera's account (Exif is at
/// most 64 KB).
pub const MOST_PIECES: u64 = 1 << 20;

impl<F: FnMut(u64, u64) -> std::io::Result<(Vec<u8>, Option<u64>)>> Pieces<F> {
    pub fn new(fetch: F) -> Pieces<F> {
        Pieces { fetch, length: None, at: 0, held: Vec::new(), fetched: 0 }
    }

    /// How many bytes have been fetched.
    #[cfg(test)]
    pub fn fetched(&self) -> u64 {
        self.fetched
    }

    /// The piece holding `at`, and where in it `at` is.
    fn piece(&self, at: u64) -> Option<(usize, usize)> {
        self.held.iter().position(|(start, bytes)| at >= *start && at < start + bytes.len() as u64).map(|i| (i, (at - self.held[i].0) as usize))
    }
}

impl<F: FnMut(u64, u64) -> std::io::Result<(Vec<u8>, Option<u64>)>> std::io::BufRead for Pieces<F> {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        if self.piece(self.at).is_none() {
            if self.length.is_some_and(|length| self.at >= length) {
                return Ok(&[]);
            }
            // Up to the next piece held, so that none is fetched twice.
            let next = self.held.iter().map(|(start, _)| *start).filter(|&start| start > self.at).min();
            let len = PIECE.min(next.map_or(u64::MAX, |next| next - self.at));
            if self.fetched + len > MOST_PIECES {
                return Err(std::io::Error::other("read about in further than a file's head"));
            }
            let (bytes, length) = (self.fetch)(self.at, len)?;
            self.fetched += len;
            self.length = self.length.or(length);
            if bytes.is_empty() {
                // Past its end.
                self.length = Some(self.length.unwrap_or(self.at).min(self.at));
                return Ok(&[]);
            }
            self.held.push((self.at, bytes));
        }
        let (i, offset) = self.piece(self.at).expect("held");
        Ok(&self.held[i].1[offset..])
    }

    fn consume(&mut self, amount: usize) {
        self.at += amount as u64;
    }
}

impl<F: FnMut(u64, u64) -> std::io::Result<(Vec<u8>, Option<u64>)>> std::io::Read for Pieces<F> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let held = std::io::BufRead::fill_buf(self)?;
        let n = held.len().min(out.len());
        out[..n].copy_from_slice(&held[..n]);
        std::io::BufRead::consume(self, n);
        Ok(n)
    }
}

impl<F: FnMut(u64, u64) -> std::io::Result<(Vec<u8>, Option<u64>)>> std::io::Seek for Pieces<F> {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        let at = match to {
            std::io::SeekFrom::Start(n) => Some(n),
            std::io::SeekFrom::Current(d) => self.at.checked_add_signed(d),
            std::io::SeekFrom::End(d) => {
                // The length, from the first piece's answer if nothing has been read yet.
                if self.length.is_none() && self.held.is_empty() {
                    let at = std::mem::replace(&mut self.at, 0);
                    std::io::BufRead::fill_buf(self)?;
                    self.at = at;
                }
                let length = self.length.ok_or_else(|| std::io::Error::other("a file of a length not known"))?;
                length.checked_add_signed(d)
            }
        };
        self.at = at.ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "before the file's start"))?;
        Ok(self.at)
    }
}

/// What FFmpeg is to open for a file: its path, or the stream of it.
pub fn source(path: &Path) -> String {
    match remote(path).and_then(|(r, p)| storage().ok().map(|s| s.url(&r, &p))) {
        Some(url) => url,
        None => path.to_string_lossy().into_owned(),
    }
}

/// A folder's things: (name to show, where it is, is a folder, bytes, when it was last changed).
/// Where it is is the system's own name for it: a name that is not UTF-8 is shown as near as it
/// can be, and opened by what it is. When it was changed is only to be compared: a remote's own
/// words for it (rclone's ModTime), or this machine's time as seconds and nanoseconds.
pub fn list(folder: &Path) -> Result<Vec<(String, PathBuf, bool, u64, String)>, String> {
    match remote(folder) {
        Some((r, p)) => Ok(storage()?.list(&r, &p)?.into_iter().map(|e| (e.name.clone(), join(folder, &e.name), e.is_dir, e.size.max(0) as u64, e.modified)).collect()),
        None => {
            let read = std::fs::read_dir(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
            Ok(read
                .flatten()
                .filter_map(|entry| {
                    let path = entry.path();
                    let meta = std::fs::metadata(&path).ok()?;
                    // What a SpatiLoupe that was killed left half-written here is taken away
                    // as the folder is listed: nothing else ever would.
                    if meta.is_file() && left_part(&entry.file_name().to_string_lossy(), meta.modified().ok()) {
                        let _ = std::fs::remove_file(&path);
                        return None;
                    }
                    Some((entry.file_name().to_string_lossy().into_owned(), path, meta.is_dir(), meta.len(), modified(&meta)))
                })
                .collect())
        }
    }
}

/// When a file on this machine was last changed, as words only to be compared: none where the
/// system does not say.
pub fn modified(meta: &std::fs::Metadata) -> String {
    match meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()) {
        Some(d) => format!("{}.{:09}", d.as_secs(), d.subsec_nanos()),
        None => String::new(),
    }
}

/// A file of this machine as an address for SpatiMesh: `file://` and its whole path, every byte of
/// it but the letters, the digits, `-._~` and `/` written as `%XX` -- a space, a quote, a `#` or a
/// `?` in a name is the name's, not the address's (and the room takes no address with a space or
/// a quote in it), and a name that is not UTF-8 is its bytes, as a file's address is.
pub fn file_url(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let whole = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut url = String::from("file://");
    for &byte in whole.as_os_str().as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => url.push(byte as char),
            _ => url.push_str(&format!("%{byte:02X}")),
        }
    }
    url
}

/// The buddy's cache folder, on the disk, as the room's chooser keeps what it fetches from a remote
/// (`crates/spatiand-choose/src/own.rs`): `~/.cache` (or `XDG_CACHE_HOME`), a Mac's
/// `~/Library/Caches`, and on Android the app's runtime folder, which is on the disk there (the app's
/// `files/run`, as crates/spatiand-android's jni sets it). Not the runtime folder elsewhere: on the
/// Deck that is in memory, and a tenth of it.
fn cache_base() -> PathBuf {
    let var = |name: &str| std::env::var_os(name).filter(|d| !d.is_empty()).map(PathBuf::from);
    let cache = if cfg!(target_os = "android") {
        var("XDG_RUNTIME_DIR")
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|home| home.join("Library/Caches"))
    } else {
        var("XDG_CACHE_HOME").or_else(|| var("HOME").map(|home| home.join(".cache")))
    };
    cache.unwrap_or_else(std::env::temp_dir)
}

/// Where SpatiLoupe keeps its copies of remotes' PDFs: a folder of its own in the cache.
pub fn copies() -> PathBuf {
    cache_base().join("spatiloupe").join("remote")
}

/// How long a copy of a remote's PDF is kept after it was last opened: a day, as the chooser keeps
/// what it fetched.
const KEPT_FOR: Duration = Duration::from_secs(24 * 3600);

/// The name a copy is kept under: the place it is a copy of, and its size and time as the remote
/// says them -- another file there since is another copy. FNV-1a, which is the same from one
/// build to the next.
fn copy_key(path: &Path, size: u64, modified: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let said = format!("{}\0{size}\0{modified}", path.to_string_lossy());
    for byte in said.bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// In a copy's folder while the copy holds changes its remote has not got: SpatiMesh's viewer
/// saved it and it is not sent yet, or could not be. The process that is to send it, then the
/// remote's file it is a copy of. A copy so marked is never swept away, is shown again as it is
/// rather than fetched over, and is sent by the next SpatiLoupe to start if this one goes first.
const UNSENT_FILE: &str = ".unsent";

/// In a copy's folder: the remote's file as it was when the copy was fetched from it, or last
/// sent to it -- its size, then its time. What a send compares the remote's file with, so that
/// one changed there meanwhile is not written over.
const FETCHED_FILE: &str = ".fetched";

/// The copy marked as holding changes not sent to `remote`, to be sent by this process.
pub fn mark_unsent(copy: &Path, remote: &Path) {
    let Some(folder) = copy.parent() else { return };
    if let Err(e) = std::fs::write(folder.join(UNSENT_FILE), format!("{}\n{}", std::process::id(), remote.to_string_lossy())) {
        log::warn!("{}: not marked as unsent: {e}", unnamed_copy(copy));
    }
}

/// The copy's changes are on its remote: its mark taken away.
pub fn unmark_unsent(copy: &Path) {
    if let Some(folder) = copy.parent() {
        let _ = std::fs::remove_file(folder.join(UNSENT_FILE));
    }
}

/// Whose a folder's unsent copy is and what it is a copy of, if it is marked so.
fn unsent_in(folder: &Path) -> Option<(i32, PathBuf)> {
    let said = std::fs::read_to_string(folder.join(UNSENT_FILE)).ok()?;
    let (pid, remote) = said.split_once('\n')?;
    Some((pid.trim().parse().ok()?, PathBuf::from(remote)))
}

/// What the remote's file was when `copy` was fetched from it or last sent to it, written down
/// beside the copy; `None`, not known any more, and nothing is then written over it.
pub fn note_fetched(copy: &Path, was: Option<&Was>) {
    let Some(folder) = copy.parent() else { return };
    let done = match was {
        Some((size, modified)) => std::fs::write(folder.join(FETCHED_FILE), format!("{size}\n{modified}")),
        None => match std::fs::remove_file(folder.join(FETCHED_FILE)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        },
    };
    if let Err(e) = done {
        log::warn!("{}: what it was fetched as not written down: {e}", unnamed_copy(copy));
    }
}

/// What [`note_fetched`] wrote down beside `copy`.
pub fn fetched_as(copy: &Path) -> Option<Was> {
    let said = std::fs::read_to_string(copy.parent()?.join(FETCHED_FILE)).ok()?;
    let (size, modified) = said.split_once('\n')?;
    Some((size.trim().parse().ok()?, modified.to_string()))
}

/// A copy left with changes its remote has not got.
#[derive(Debug, Clone, PartialEq)]
pub struct Left {
    pub copy: PathBuf,
    pub remote: PathBuf,
    /// The remote's file as the copy was fetched, if that is still known.
    pub was: Option<Was>,
}

/// The copies in `root` marked unsent whose SpatiLoupe is gone -- it could not send them before
/// it went, or was killed: each taken as this process's to send. One marked by a SpatiLoupe still
/// running is that one's.
fn unsent_left_in(root: &Path) -> Vec<Left> {
    let Ok(read) = std::fs::read_dir(root) else { return Vec::new() };
    let mut left = Vec::new();
    for entry in read.flatten() {
        let folder = entry.path();
        let Some((pid, remote)) = unsent_in(&folder) else { continue };
        if pid != std::process::id() as i32 && running(pid) {
            continue;
        }
        let copy = folder.join(name(&remote));
        if !copy.is_file() {
            continue;
        }
        mark_unsent(&copy, &remote);
        left.push(Left { was: fetched_as(&copy), copy, remote });
    }
    left
}

/// The same, of SpatiLoupe's own copies ([`copies`]): looked for once, as SpatiLoupe starts.
pub fn unsent_left() -> Vec<Left> {
    unsent_left_in(&copies())
}

/// The copy `name` in `root`'s folder `key`, if it is there whole: as long as the remote said
/// (`size`, where it said one). Marked used now, so that it is kept a day from now: its folder's
/// time is changed by a file arriving in it, which `.used` does, made anew.
fn kept_copy(root: &Path, key: &str, name: &str, size: u64) -> Option<PathBuf> {
    let file = root.join(key).join(name);
    let meta = std::fs::metadata(&file).ok()?;
    if !meta.is_file() || (size > 0 && meta.len() != size) {
        return None;
    }
    let used = root.join(key).join(".used");
    let _ = std::fs::remove_file(&used);
    let _ = std::fs::write(&used, b"");
    Some(file)
}

/// The copy `name` in `root`'s folder `key` if it holds changes not sent: whatever its size.
fn unsent_copy(root: &Path, key: &str, name: &str) -> Option<PathBuf> {
    let file = root.join(key).join(name);
    (root.join(key).join(UNSENT_FILE).is_file() && file.is_file()).then_some(file)
}

/// The copies in `root` last used longer than `kept` ago, taken away: a folder's own time is when
/// something last arrived in it (a copy, or its `.used`). Half-made ones too (`.<key>-...`), left
/// by a SpatiLoupe that ended while it copied. Never one that holds changes not sent (a save
/// written in place does not change its folder's time, and what it holds is nowhere else), nor
/// one of `held`, the folders of the copies this SpatiLoupe has open -- for more than a day, it
/// may be.
fn sweep(root: &Path, kept: Duration, held: &[PathBuf]) {
    let Ok(read) = std::fs::read_dir(root) else { return };
    let now = SystemTime::now();
    for entry in read.flatten() {
        let folder = entry.path();
        if folder.join(UNSENT_FILE).exists() || held.contains(&folder) {
            continue;
        }
        let old = entry.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| now.duration_since(t).ok()).is_some_and(|age| age > kept);
        if old {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
}

/// A copy made in `root` as `key`/`name` by `fetch`, which is given the folder to write `name` into
/// and says whether it finished (false: it was stopped). Made in a folder of its own and moved
/// into its place whole, so that a copy there is never half one. One there already is taken in
/// its stead only if it is as long as the remote says its file is (`size`, where it said) --
/// another SpatiLoupe's that got there first -- or holds changes not sent; any other is not the
/// remote's file, and the one just fetched takes its place.
fn make_copy(root: &Path, key: &str, name: &str, size: u64, fetch: impl FnOnce(&Path) -> Result<bool, String>) -> Result<Option<PathBuf>, String> {
    use std::os::unix::fs::DirBuilderExt;
    use std::sync::atomic::{AtomicU32, Ordering};
    static COUNT: AtomicU32 = AtomicU32::new(0);
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(root).map_err(|e| format!("{}: {e}", root.display()))?;
    let making = root.join(format!(".{key}-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
    std::fs::DirBuilder::new().mode(0o700).create(&making).map_err(|e| e.to_string())?;
    let done = fetch(&making);
    if !matches!(done, Ok(true)) || !making.join(name).is_file() {
        let _ = std::fs::remove_dir_all(&making);
        return match done {
            Ok(true) => Err("the copy did not arrive".into()),
            Ok(false) => Ok(None),
            Err(e) => Err(e),
        };
    }
    let place = root.join(key);
    let there = place.join(name);
    let as_good = std::fs::metadata(&there).is_ok_and(|m| m.is_file() && (size == 0 || m.len() == size));
    if as_good || unsent_copy(root, key, name).is_some() {
        let _ = std::fs::remove_dir_all(&making);
        return Ok(Some(there));
    }
    let _ = std::fs::remove_dir_all(&place);
    if std::fs::rename(&making, &place).is_err() && !there.is_file() {
        let _ = std::fs::remove_dir_all(&making);
        return Err("the copy could not be put in its place".into());
    }
    let _ = std::fs::remove_dir_all(&making);
    Ok(Some(there))
}

/// A remote's file as it is on this machine for SpatiMesh.
#[derive(Debug, Clone, PartialEq)]
pub struct Fetched {
    pub copy: PathBuf,
    /// The remote's file as it was when the copy was fetched (or last sent, for a copy kept with
    /// changes): what a send compares the remote's with.
    pub was: Option<Was>,
    /// The copy is one kept from before with changes its remote has not got: shown as it is.
    pub unsent: bool,
}

/// A remote's file copied onto this machine, for SpatiMesh, which is given only this machine's
/// files: into SpatiLoupe's folder in the buddy's cache ([`copies`]) by the storage service's
/// rclone, as the room's chooser fetches (`operations/copyfile`), told how far it has come
/// (`going(done, total)`) and stopped when that says no. The remote is asked what the file is
/// now, its size and time -- `size` and `modified`, what the folder's listing said, may be from a
/// while ago, and stand in only if the remote will not say: a copy of the same, made in the last
/// day, is opened again rather than fetched again, and one kept with changes not sent is shown
/// with them. `None` if it was stopped. `held` are the folders of the copies open now, which are
/// not swept away. The copy's folder is marked with the remote's folder it came from
/// ([`mark_copy`]) and what the remote's file was ([`note_fetched`]).
pub fn fetched(path: &Path, size: u64, modified: &str, held: &[PathBuf], mut going: impl FnMut(u64, u64) -> bool) -> Result<Option<Fetched>, String> {
    let (remote, inside) = remote(path).ok_or("it is not a remote's")?;
    let name = self::name(path);
    if name.is_empty() || name == "." || name == ".." || name.contains('/') {
        return Err("it has no name to be copied by".into());
    }
    let inside = inside.trim_matches('/');
    let (dir, leaf) = inside.rsplit_once('/').unwrap_or(("", inside));
    let root = copies();
    let (size, modified) = match stamp_of(path) {
        Ok(Some(now)) => now,
        _ => (size, modified.to_string()),
    };
    let key = copy_key(path, size, &modified);
    let now = (size, modified);
    if let Some(copy) = unsent_copy(&root, &key, &name) {
        mark_copy(&copy, &remote, dir);
        return Ok(Some(Fetched { was: fetched_as(&copy), copy, unsent: true }));
    }
    let copy = match kept_copy(&root, &key, &name, size) {
        Some(kept) => Some(kept),
        None => {
            sweep(&root, KEPT_FOR, held);
            let storage = storage()?;
            make_copy(&root, &key, &name, size, |into| {
                let asked = serde_json::json!({ "srcFs": format!("{remote}:{dir}"), "srcRemote": leaf, "dstFs": into.to_string_lossy(), "dstRemote": name });
                storage.job("operations/copyfile", asked, Duration::from_millis(250), |p| going(p.done, p.total.max(size)))
            })?
        }
    };
    let Some(copy) = copy else { return Ok(None) };
    mark_copy(&copy, &remote, dir);
    // (Another SpatiLoupe's, come first and changed there already, is told by its mark.)
    let unsent = unsent_copy(&root, &key, &name).is_some();
    if !unsent {
        note_fetched(&copy, Some(&now));
    }
    Ok(Some(Fetched { was: if unsent { fetched_as(&copy) } else { Some(now) }, copy, unsent }))
}

/// The folder of `copy` marked as standing for `dir` in `remote`, where the copy came from, as
/// the room's chooser marks what it fetches (`spatiand_storage::mark_stands_for`): SpatiMesh's
/// viewer, given the copy, begins its Save as... in the folder of its file, and the room's
/// chooser, asked to begin there, begins in that remote's folder instead -- not in SpatiLoupe's
/// cache. A copy kept from before it was marked is marked as it is opened again.
fn mark_copy(copy: &Path, remote: &str, dir: &str) {
    let Some(folder) = copy.parent() else { return };
    if spatiand_storage::stands_for(folder).is_some_and(|(r, d)| r == remote && d == dir.trim_matches('/')) {
        return;
    }
    if let Err(e) = spatiand_storage::mark_stands_for(folder, remote, dir) {
        log::warn!("{}: not marked as its remote's folder's: {e}", unnamed_copy(copy));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_s_address_has_its_whole_path_and_nothing_a_name_holds_is_taken_for_the_address_s() {
        assert_eq!(file_url(Path::new("/home/me/Documents/report.pdf")), "file:///home/me/Documents/report.pdf");
        // A space, quotes, a hash, a question mark, a percent and a backslash: the name's own.
        assert_eq!(file_url(Path::new("/tmp/a b/it's \"x\" #2?.pdf")), "file:///tmp/a%20b/it%27s%20%22x%22%20%232%3F.pdf");
        assert_eq!(file_url(Path::new("/tmp/100%\\x.pdf")), "file:///tmp/100%25%5Cx.pdf");
        // Other scripts as their UTF-8, and a name that is not UTF-8 as its bytes.
        assert_eq!(file_url(Path::new("/tmp/Grüße 你好.pdf")), "file:///tmp/Gr%C3%BC%C3%9Fe%20%E4%BD%A0%E5%A5%BD.pdf");
        use std::os::unix::ffi::OsStrExt;
        assert_eq!(file_url(Path::new(std::ffi::OsStr::from_bytes(b"/tmp/caf\xe9.pdf"))), "file:///tmp/caf%E9.pdf");
        // Nothing the room refuses in an address is left in one.
        let url = file_url(Path::new("/x/ a'b`c\"d\\e\n.pdf"));
        assert!(!url.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '"' | '\\' | '\'' | '`')), "{url}");
    }

    #[test]
    fn a_remote_s_copy_is_made_whole_kept_and_found_again_and_an_old_one_swept_away() {
        let root = std::env::temp_dir().join(format!("spatiloupe-copies-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let key = copy_key(Path::new("Drive:Docs/report.pdf"), 9, "2026-11-27T10:00:00Z");
        // Another time or size there is another copy.
        assert_ne!(key, copy_key(Path::new("Drive:Docs/report.pdf"), 9, "2026-11-27T10:00:01Z"));
        assert_ne!(key, copy_key(Path::new("Drive:Docs/report.pdf"), 10, "2026-11-27T10:00:00Z"));
        assert_eq!(kept_copy(&root, &key, "report.pdf", 9), None);
        // Stopped part way: nothing of it left.
        let stopped = make_copy(&root, &key, "report.pdf", 8, |into| {
            std::fs::write(into.join("report.pdf"), b"%PDF").unwrap();
            Ok(false)
        });
        assert_eq!(stopped, Ok(None));
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0, "no half copy left");
        // Failed: said, and nothing left either.
        assert_eq!(make_copy(&root, &key, "report.pdf", 8, |_| Err("the remote is gone".into())), Err("the remote is gone".to_string()));
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
        // Made: in its place, under its own name, whole.
        let made = make_copy(&root, &key, "report.pdf", 8, |into| {
            std::fs::write(into.join("report.pdf"), b"%PDF-1.7").unwrap();
            Ok(true)
        });
        let file = root.join(&key).join("report.pdf");
        assert_eq!(made, Ok(Some(file.clone())));
        assert_eq!(std::fs::read(&file).unwrap(), b"%PDF-1.7");
        let names: Vec<String> = std::fs::read_dir(&root).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, [key.clone()]);
        // Found again as it is; not if the remote's is another size now.
        assert_eq!(kept_copy(&root, &key, "report.pdf", 8), Some(file.clone()));
        assert_eq!(kept_copy(&root, &key, "report.pdf", 0), Some(file.clone()), "a size not known");
        assert_eq!(kept_copy(&root, &key, "report.pdf", 9), None);
        // A day old: swept away. A fresh one stays.
        sweep(&root, Duration::from_secs(3600), &[]);
        assert!(file.is_file());
        std::thread::sleep(Duration::from_millis(20));
        sweep(&root, Duration::from_millis(1), &[]);
        assert!(!root.join(&key).exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_copy_with_changes_not_sent_or_open_now_is_never_swept_away() {
        let root = std::env::temp_dir().join(format!("spatiloupe-unswept-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let copy = |key: &str| {
            let made = make_copy(&root, key, "report.pdf", 0, |into| {
                std::fs::write(into.join("report.pdf"), b"%PDF-1.7").unwrap();
                Ok(true)
            });
            made.unwrap().unwrap()
        };
        let (unsent, open, plain) = (copy("unsent"), copy("open"), copy("plain"));
        mark_unsent(&unsent, Path::new("Drive:Docs/report.pdf"));
        std::thread::sleep(Duration::from_millis(20));
        // Old, all three: the one with changes not sent stays, and the one open; the third goes.
        sweep(&root, Duration::from_millis(1), &[root.join("open")]);
        assert!(unsent.is_file() && open.is_file() && !plain.exists());
        // Sent, and no longer open: swept as any other.
        unmark_unsent(&unsent);
        std::thread::sleep(Duration::from_millis(20));
        sweep(&root, Duration::from_millis(1), &[]);
        assert!(!unsent.exists() && !open.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_copy_that_is_not_the_remote_s_file_makes_way_for_it_unless_it_has_changes_not_sent() {
        let root = std::env::temp_dir().join(format!("spatiloupe-fresh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let fetch = |bytes: &'static [u8]| move |into: &Path| std::fs::write(into.join("report.pdf"), bytes).map(|_| true).map_err(|e| e.to_string());
        let file = make_copy(&root, "k", "report.pdf", 8, fetch(b"%PDF-1.7")).unwrap().unwrap();
        // Another SpatiLoupe got there first with the same file: its copy is as good.
        std::fs::write(&file, b"%PDF-one").unwrap();
        assert_eq!(make_copy(&root, "k", "report.pdf", 8, fetch(b"%PDF-two")), Ok(Some(file.clone())));
        assert_eq!(std::fs::read(&file).unwrap(), b"%PDF-one");
        // One of another length is not the remote's file: the one fetched takes its place.
        std::fs::write(&file, b"%PDF-1.7 with a note").unwrap();
        assert_eq!(kept_copy(&root, "k", "report.pdf", 8), None);
        assert_eq!(make_copy(&root, "k", "report.pdf", 8, fetch(b"%PDF-new")), Ok(Some(file.clone())));
        assert_eq!(std::fs::read(&file).unwrap(), b"%PDF-new");
        // But not one that holds changes its remote has not got: that one is kept, and found.
        std::fs::write(&file, b"%PDF-1.7 with a note").unwrap();
        mark_unsent(&file, Path::new("Drive:Docs/report.pdf"));
        assert_eq!(unsent_copy(&root, "k", "report.pdf"), Some(file.clone()));
        assert_eq!(make_copy(&root, "k", "report.pdf", 8, fetch(b"%PDF-new")), Ok(Some(file.clone())));
        assert_eq!(std::fs::read(&file).unwrap(), b"%PDF-1.7 with a note");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn copies_left_unsent_by_a_spatiloupe_that_is_gone_are_taken_and_a_running_one_s_are_not() {
        let root = std::env::temp_dir().join(format!("spatiloupe-left-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let copy = |key: &str, name: &str| {
            let made = make_copy(&root, key, name, 0, |into| std::fs::write(into.join(name), b"%PDF-1.7 edited").map(|_| true).map_err(|e| e.to_string()));
            made.unwrap().unwrap()
        };
        let (gone, _running, _sent, lost) = (copy("gone", "a.pdf"), copy("running", "b.pdf"), copy("sent", "c.pdf"), copy("lost", "d.pdf"));
        // One whose SpatiLoupe is gone (no process has a number this high), with what it was
        // fetched as; one whose SpatiLoupe is running (this test's parent); one with no mark; and
        // a mark whose copy is gone.
        std::fs::write(root.join("gone").join(UNSENT_FILE), format!("{}\nDrive:Docs/2024/a.pdf", i32::MAX)).unwrap();
        note_fetched(&gone, Some(&(8, "2026-12-09T10:00:00Z".to_string())));
        std::fs::write(root.join("running").join(UNSENT_FILE), format!("{}\nDrive:b.pdf", std::os::unix::process::parent_id())).unwrap();
        std::fs::write(root.join("lost").join(UNSENT_FILE), format!("{}\nDrive:d.pdf", i32::MAX)).unwrap();
        std::fs::remove_file(&lost).unwrap();
        let left = unsent_left_in(&root);
        assert_eq!(left, [Left { copy: gone.clone(), remote: "Drive:Docs/2024/a.pdf".into(), was: Some((8, "2026-12-09T10:00:00Z".into())) }]);
        // It is this process's now, and found again by this one (a second look in the same run).
        assert_eq!(unsent_in(&root.join("gone")), Some((std::process::id() as i32, PathBuf::from("Drive:Docs/2024/a.pdf"))));
        assert_eq!(unsent_left_in(&root).len(), 1);
        // What it was fetched as, written down and let go of.
        note_fetched(&gone, None);
        assert_eq!(fetched_as(&gone), None);
        note_fetched(&gone, None);
        unmark_unsent(&gone);
        assert!(unsent_left_in(&root).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_file_written_over_through_a_link_is_the_file_the_link_names() {
        let dir = std::env::temp_dir().join(format!("spatiloupe-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("real")).unwrap();
        let (real, link) = (dir.join("real/a.png"), dir.join("b.png"));
        std::fs::write(&real, b"old").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        replace(&link, b"new").unwrap();
        assert!(link.symlink_metadata().unwrap().file_type().is_symlink(), "the link is still a link");
        assert_eq!(std::fs::read(&real).unwrap(), b"new");
        assert_eq!(std::fs::read(&link).unwrap(), b"new");
        // Nothing left beside either.
        let names = |folder: &Path| std::fs::read_dir(folder).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert_eq!(names(&dir.join("real")), ["a.png"]);
        assert_eq!(names(&dir).len(), 2);
        // A file that is no link as before; and what the remote's stamp is of a file here.
        replace(&real, b"newer").unwrap();
        assert_eq!(std::fs::read(&real).unwrap(), b"newer");
        assert_eq!(stamp_of(&real).unwrap().map(|(size, _)| size), Some(5));
        assert_eq!(stamp_of(&dir.join("nothing.png")), Ok(None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_a_killed_spatiloupe_left_half_written_is_taken_away_as_its_folder_is_listed() {
        let dir = std::env::temp_dir().join(format!("spatiloupe-parts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let long_ago = SystemTime::now() - Duration::from_secs(3600);
        let aged = |name: &str, when: SystemTime| {
            std::fs::write(dir.join(name), b"half").unwrap();
            std::fs::File::options().write(true).open(dir.join(name)).unwrap().set_modified(when).unwrap();
        };
        // A dead SpatiLoupe's, old; a dead one's, written just now (another machine's, it may
        // be); this process's own, old; a file only named something like one; a picture.
        let dead = format!(".a.jpg.spatiloupe-{}-0.part", i32::MAX);
        let fresh = format!(".b.jpg.spatiloupe-{}-3.part", i32::MAX);
        let own = format!(".c.jpg.spatiloupe-{}-1.part", std::process::id());
        aged(&dead, long_ago);
        aged(&fresh, SystemTime::now());
        aged(&own, long_ago);
        aged(".d.jpg.spatiloupe-notes.part", long_ago);
        aged("e.spatiloupe-1-1.part", long_ago);
        aged("a.jpg", long_ago);
        let mut names: Vec<String> = list(&dir).unwrap().into_iter().map(|e| e.0).collect();
        names.sort();
        let mut kept = vec![fresh.clone(), own.clone(), ".d.jpg.spatiloupe-notes.part".to_string(), "a.jpg".to_string(), "e.spatiloupe-1-1.part".to_string()];
        kept.sort();
        assert_eq!(names, kept);
        assert!(!dir.join(&dead).exists() && dir.join(&fresh).exists() && dir.join(&own).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_copy_s_folder_stands_for_the_remote_s_folder_it_came_from() {
        let root = std::env::temp_dir().join(format!("spatiloupe-marked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let key = copy_key(Path::new("Drive:Docs/2024/report.pdf"), 8, "2026-12-05T04:00:00Z");
        let made = make_copy(&root, &key, "report.pdf", 8, |into| {
            std::fs::write(into.join("report.pdf"), b"%PDF-1.7").unwrap();
            Ok(true)
        });
        let copy = made.unwrap().unwrap();
        // A copy kept from before copies were marked: not marked yet.
        assert_eq!(spatiand_storage::stands_for(&root.join(&key)), None);
        mark_copy(&copy, "Drive", "Docs/2024");
        assert_eq!(spatiand_storage::stands_for(&root.join(&key)), Some(("Drive".into(), "Docs/2024".into())));
        // Marked again as it is: left as it is. The copy is still found, as it was.
        mark_copy(&copy, "Drive", "Docs/2024");
        assert_eq!(kept_copy(&root, &key, "report.pdf", 8), Some(copy.clone()));
        // A file at a remote's top.
        mark_copy(&copy, "NAS", "");
        assert_eq!(spatiand_storage::stands_for(&root.join(&key)), Some(("NAS".into(), String::new())));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn copies_are_kept_in_the_buddy_s_cache_on_the_disk() {
        let copies = copies();
        assert!(copies.ends_with("spatiloupe/remote"), "{}", copies.display());
        if cfg!(target_os = "macos") {
            assert!(copies.to_string_lossy().contains("/Library/Caches/"));
        } else if cfg!(target_os = "linux") {
            let cache = std::env::var_os("XDG_CACHE_HOME").filter(|d| !d.is_empty()).map(PathBuf::from).unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap()).join(".cache"));
            assert_eq!(copies, cache.join("spatiloupe/remote"));
        }
    }

    #[test]
    fn the_log_has_a_file_s_kind_and_never_its_name() {
        assert_eq!(unnamed(Path::new("/home/me/Divorce/letter to Ann.pdf")), "a .pdf");
        assert_eq!(unnamed(Path::new("Drive:Divorce/scan.JPG")), "a .jpg of a remote");
        // An ending that is not one is not said either.
        for path in ["/home/me/Divorce", "/home/me/notes.about Ann", "Drive:Ann", "Drive:", "/"] {
            assert!(unnamed(Path::new(path)).starts_with("a folder or a file with no ending"), "{path}: {}", unnamed(Path::new(path)));
        }
        assert_eq!(unnamed_copy(Path::new("/home/me/.cache/spatiloupe/remote/0123456789abcdef/letter to Ann.pdf")), "the copy 0123456789abcdef");
        let letter = Path::new("Drive:letter to Ann.pdf");
        assert_eq!(unnamed_reason("the remote could not be reached", letter), "the remote could not be reached");
        for why in ["letter to Ann (edited).pdf is there already", "/home/me/x: permission denied"] {
            assert_eq!(unnamed_reason(why, letter), "the window says why");
        }
    }

    /// Every line this program logs, looked at as it is written: none names a file. (What is said
    /// of one goes through [`unnamed`] and its kin.)
    #[test]
    fn no_line_logged_names_a_file() {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = vec![source];
        let mut lines = 0;
        while let Some(path) = files.pop() {
            if path.is_dir() {
                files.extend(std::fs::read_dir(&path).unwrap().flatten().map(|e| e.path()));
                continue;
            }
            for (n, line) in std::fs::read_to_string(&path).unwrap().lines().enumerate() {
                let logged = ["info!(", "warn!(", "error!(", "debug!("].iter().find_map(|m| line.split_once(&format!("log::{m}")).map(|(_, said)| said));
                let Some(said) = logged else { continue };
                lines += 1;
                for named in [".display()", "entry.name", "{name}", "{path", "{href}", "{message}", "{message:"] {
                    assert!(!said.contains(named), "{}:{}: {said}", path.display(), n + 1);
                }
            }
        }
        assert!(lines > 30, "{lines}");
    }

    #[test]
    fn remote_places_go_up_to_the_remote_and_no_further() {
        assert_eq!(parent(Path::new("Drive:Photos/a.jpg")), Some(PathBuf::from("Drive:Photos")));
        assert_eq!(parent(Path::new("Drive:Photos")), Some(PathBuf::from("Drive:")));
        assert_eq!(parent(Path::new("Drive:")), None);
        assert_eq!(join(Path::new("Drive:"), "a.jpg"), PathBuf::from("Drive:a.jpg"));
        assert_eq!(name(Path::new("Drive:Photos/a.jpg")), "a.jpg");
        assert_eq!(parent(Path::new("/Users/me/a.jpg")), Some(PathBuf::from("/Users/me")));
    }
}
