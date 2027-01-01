//! How a Spatiand application reaches the storage service.
//!
//! The service (`storage/`, Go, with rclone linked in) holds the remotes; this finds it --
//! starting it if nobody has -- and speaks to it. A remote is a **virtual place**: a path
//! written `remote:folder/file`, which every Spatiand application understands and no operating
//! system has mounted. Its files are listed by rclone and streamed over the service's WebDAV;
//! nothing of them is kept on disk.

pub mod address;
mod handed;

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use base64::Engine;
use serde::Deserialize;
use serde_json::{json, Value};

/// What an attempt called off answers ([`Storage::rc_in`]).
pub const CALLED_OFF: &str = "called off";

/// An attempt of one or more of the service's calls -- adding a remote -- that another thread
/// may call off ([`Storage::call_off`]): named, so that the service knows which of its running
/// calls it is.
#[derive(Debug, Clone)]
pub struct Call {
    id: String,
    off: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Call {
    pub fn new() -> Call {
        static MADE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let made = MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        Call { id: format!("{}-{at}-{made}", std::process::id()), off: Default::default() }
    }

    /// Whether it has been called off.
    pub fn is_off(&self) -> bool {
        self.off.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Whether `other` is this same attempt.
    pub fn is(&self, other: &Call) -> bool {
        self.id == other.id
    }
}

impl Default for Call {
    fn default() -> Call {
        Call::new()
    }
}

/// Where the service is, as it wrote it down.
#[derive(Debug, Clone, Deserialize)]
struct Place {
    port: u16,
    token: String,
    #[serde(default)]
    pid: i32,
    /// The program it is and which build of it (`storage/main.go`, `programStamp`); missing
    /// from a service older than these.
    #[serde(default)]
    program: Option<String>,
    #[serde(default)]
    stamp: Option<String>,
}

impl Place {
    /// Whether the running service is an older build of the program installed beside this one:
    /// Spatiand was updated, and the service, which outlives the applications, was not. A
    /// service from somewhere else (another build, a test's) is left alone.
    fn outdated_by(&self, ours: &std::path::Path) -> bool {
        let Some(program) = &self.program else { return true };
        let ours = std::fs::canonicalize(ours).unwrap_or_else(|_| ours.to_path_buf());
        std::path::Path::new(program) == ours && self.stamp.as_deref() != stamp(&ours).as_deref()
    }
}

/// A program's size and modification time, as the service writes its own.
fn stamp(program: &std::path::Path) -> Option<String> {
    let meta = std::fs::metadata(program).ok()?;
    let nanos = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    Some(format!("{}-{nanos}", meta.len()))
}

/// A connection to the service.
#[derive(Debug, Clone)]
pub struct Storage {
    port: u16,
    token: String,
    /// It is the user's own service, found where it says it is: one that has gone since may be
    /// started again ([`Storage::asked`]).
    found: bool,
}

/// One thing in a remote folder.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Entry {
    #[serde(rename = "Name")]
    pub name: String,
    #[serde(rename = "Path")]
    pub path: String,
    #[serde(rename = "Size", default)]
    pub size: i64,
    #[serde(rename = "IsDir", default)]
    pub is_dir: bool,
    #[serde(rename = "ModTime", default)]
    pub modified: String,
    #[serde(rename = "MimeType", default)]
    pub mime: String,
}

/// A remote, by name, and what kind it is (`drive`, `sftp`, `webdav`...). One added by its
/// address is the kind of its server ([`address::kind_of`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Remote {
    pub name: String,
    pub kind: String,
}

/// How far one of rclone's jobs has gone, as [`Storage::job`] tells it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Progress {
    /// Bytes moved so far.
    pub done: u64,
    /// Of how many, as far as rclone knows yet -- a folder's total grows as it is gone through.
    /// Never less than `done`.
    pub total: u64,
    /// The file being moved now, if one is: its path in what is copied.
    pub file: Option<String>,
}

/// In a folder of this machine that holds what was fetched from a remote's folder, or waits to
/// be sent to one -- the room's chooser's own (`spatiand-choose`'s `own.rs`), SpatiLoupe's copies
/// of remotes' PDFs -- the place it stands for, written as a place is (`remote:path`): a program
/// given a file in it and asking the room's chooser to begin where that file is (SpatiMesh's Save
/// as...) is shown the remote's folder, not a cache folder no one knows ([`stands_for`]).
pub const STANDS_FOR_FILE: &str = ".spatiand-place";

/// Writes in `folder` the remote's folder it stands for: `path` in `remote`.
pub fn mark_stands_for(folder: &std::path::Path, remote: &str, path: &str) -> std::io::Result<()> {
    std::fs::write(folder.join(STANDS_FOR_FILE), format!("{remote}:{}", path.trim_matches('/')))
}

/// The remote's folder `folder` stands for, as [`mark_stands_for`] wrote it: `None` for a folder
/// not marked so, or marked with anything but a remote's place.
pub fn stands_for(folder: &std::path::Path) -> Option<(String, String)> {
    // As it was written: a folder's name may end in a space.
    virtual_place(&std::fs::read_to_string(folder.join(STANDS_FOR_FILE)).ok()?)
}

/// A place written `remote:path`, split: `None` for a path on this machine. A name that is
/// not a remote's is not a remote, so a file whose name has a colon in it is still a file.
pub fn virtual_place(text: &str) -> Option<(String, String)> {
    if text.starts_with('/') || text.starts_with("http://") || text.starts_with("https://") || text.starts_with("file:") {
        return None;
    }
    let (remote, path) = text.split_once(':')?;
    if remote.is_empty() || remote.contains('/') {
        return None;
    }
    Some((remote.to_string(), path.trim_start_matches('/').to_string()))
}

/// Where the service writes down where it is: `$XDG_RUNTIME_DIR/spatiand-storage.json`, the
/// user's own; else on the Mac in the user's own temporary folder (`TMPDIR`, private there);
/// else in a folder of the service's own there, this user's alone ([`own_folder`]). Never the
/// temporary folder itself, as until 2026-12-04: any user could write the file there first, and
/// name a service of theirs -- sent every file asked for -- and a process of this user's, which
/// would be stopped as an older service.
fn runtime_file() -> Result<PathBuf, String> {
    // SAFETY: geteuid cannot fail.
    runtime_file_in(std::env::var_os("XDG_RUNTIME_DIR"), std::env::temp_dir(), unsafe { libc::geteuid() })
}

const PLACE_FILE: &str = "spatiand-storage.json";

fn runtime_file_in(runtime: Option<std::ffi::OsString>, temp: PathBuf, uid: u32) -> Result<PathBuf, String> {
    if let Some(dir) = runtime.filter(|d| !d.is_empty()) {
        return Ok(PathBuf::from(dir).join(PLACE_FILE));
    }
    if cfg!(target_os = "macos") {
        return Ok(temp.join(PLACE_FILE));
    }
    let dir = temp.join(format!("spatiand-storage-{uid}"));
    own_folder(&dir, uid)?;
    Ok(dir.join(PLACE_FILE))
}

/// `dir`, made 0700 if it is not there, if it is `uid`'s alone: one of its name another user made
/// first, one open to others, or a link, is not used (as `storage/main.go`'s `ownFolder`).
fn own_folder(dir: &std::path::Path, uid: u32) -> Result<(), String> {
    use std::os::unix::fs::DirBuilderExt;
    let _ = std::fs::DirBuilder::new().mode(0o700).create(dir);
    let refused = |why: String| {
        format!("XDG_RUNTIME_DIR is not set, and {} {why}: not a folder of this user's alone to use instead", dir.display())
    };
    let meta = std::fs::symlink_metadata(dir).map_err(|e| refused(e.to_string()))?;
    if !meta.is_dir() {
        return Err(refused("is not a folder".into()));
    }
    alone(&meta, uid).map_err(refused)
}

/// Whether a file is `uid`'s alone: that user's, and closed to everyone else. Else why not.
fn alone(meta: &std::fs::Metadata, uid: u32) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    if meta.uid() != uid {
        return Err(format!("is user {}'s", meta.uid()));
    }
    if meta.mode() & 0o077 != 0 {
        return Err(format!("is open to other users (mode {:o})", meta.mode() & 0o777));
    }
    Ok(())
}

/// The file the service wrote, if it is `uid`'s alone and not a link: anyone else's is not taken
/// for where the service is.
fn read_own(path: &std::path::Path, uid: u32) -> Option<String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(path).ok()?;
    let meta = file.metadata().ok()?;
    let fit = if meta.is_file() { alone(&meta, uid) } else { Err("is not a file".into()) };
    if let Err(why) = fit {
        log::warn!("{} {why}: not taken for where the storage service is", path.display());
        return None;
    }
    let mut text = String::new();
    file.take(1 << 16).read_to_string(&mut text).ok()?;
    Some(text)
}

/// The service's program: beside this one, or in `SPATIAND_APPS_DIR` (on Android, the APK's
/// library folder, as `libspatiand-storage.so`).
fn program() -> Option<PathBuf> {
    let name = if cfg!(target_os = "android") { "libspatiand-storage.so" } else { "spatiand-storage" };
    let mut places = Vec::new();
    if let Some(dir) = std::env::var_os("SPATIAND_APPS_DIR") {
        places.push(PathBuf::from(dir));
    }
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from)) {
        places.push(dir);
    }
    places.into_iter().map(|d| d.join(name)).find(|p| p.is_file())
}

/// This program's turn to start the service, for as long as what is returned is held: a lock beside
/// the file that says where the service is, let go of by the system if this program ends. Waited for
/// no longer than another's start can take; without it the service is started all the same.
fn turn(file: &std::path::Path) -> Option<std::fs::File> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(file.with_extension("lock"))
        .map_err(|e| log::warn!("the storage service's lock: {e}"))
        .ok()?;
    let asked = Instant::now();
    // SAFETY: a libc call on a descriptor we own.
    while unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        if asked.elapsed() > Duration::from_secs(15) {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Some(lock)
}

fn percent(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

impl Storage {
    fn read_place(file: &std::path::Path) -> Option<(Storage, Place)> {
        // SAFETY: geteuid cannot fail.
        let raw = read_own(file, unsafe { libc::geteuid() })?;
        let place: Place = serde_json::from_str(&raw).ok()?;
        let storage = Storage { port: place.port, token: place.token.clone(), found: true };
        storage.ping().then_some((storage, place))
    }

    /// Stop a service that is out of date, and wait until it no longer answers.
    fn replace(storage: &Storage, place: &Place, file: &std::path::Path) {
        log::info!("the storage service running (pid {}) is older than the one installed: replacing it", place.pid);
        #[cfg(unix)]
        if place.pid > 0 {
            unsafe { libc::kill(place.pid, libc::SIGTERM) };
        }
        let started = Instant::now();
        while storage.ping() && started.elapsed() < Duration::from_secs(4) {
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = std::fs::remove_file(file);
    }

    /// The service said to be at `port` on this machine, let in with `token`: for an
    /// application's own tests of what it asks of the service, a service of the test's making.
    #[cfg(feature = "testing")]
    pub fn at(port: u16, token: &str) -> Storage {
        Storage { port, token: token.to_string(), found: false }
    }

    fn ping(&self) -> bool {
        self.pinged().is_ok()
    }

    fn pinged(&self) -> Result<(), ureq::Error> {
        within(agent().get(&format!("{}/ping", self.base())).header("Authorization", &self.auth()), Duration::from_millis(800)).call().map(|_| ())
    }

    /// The service as it is now: this one, or the one started anew if there is nobody any more where
    /// this was ([`Storage::asked`]). For an address ([`Storage::url`]) that somebody else is to open
    /// -- FFmpeg, a player -- and that an application makes from what it was told long before: the
    /// address of a service that had ended was given out as it was, and did not open. May wait for
    /// the service's start, so not for the thread a window is drawn on.
    pub fn standing(&self) -> Storage {
        self.asked(|service| service.pinged().map(|()| service.clone())).unwrap_or_else(|_| self.clone())
    }

    /// The service, started if it is not running. Errs only when it cannot be started.
    pub fn connect() -> Result<Storage, String> {
        let file = runtime_file()?;
        let program = program();
        let outdated = |place: &Place| program.as_ref().is_some_and(|ours| place.outdated_by(ours));
        if let Some((storage, place)) = Storage::read_place(&file) {
            if !outdated(&place) {
                return Ok(storage);
            }
        }
        // One application at a time starts or replaces it: those that start with the session ask all
        // at once, and each that found none started one. Whoever waited looks again.
        let _turn = turn(&file);
        if let Some((storage, place)) = Storage::read_place(&file) {
            if !outdated(&place) {
                return Ok(storage);
            }
            Storage::replace(&storage, &place, &file);
        }
        let program = program.ok_or("the storage service is not installed beside this program")?;
        // On its own, not a child of this application: it serves native applications too, and
        // outlives whichever Spatiand application started it.
        let mut command = Command::new(&program);
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
            // Nothing of this application's but the three standard ones: the service outlives
            // it, and a lock or a socket it inherited would be held as long as it runs.
            unsafe {
                command.pre_exec(|| {
                    let top = (libc::sysconf(libc::_SC_OPEN_MAX) as i32).clamp(64, 65536);
                    for fd in 3..top {
                        libc::close(fd);
                    }
                    Ok(())
                });
            }
        }
        command.spawn().map_err(|e| format!("the storage service would not start: {e}"))?;
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(8) {
            std::thread::sleep(Duration::from_millis(100));
            if let Some((storage, _)) = Storage::read_place(&file) {
                return Ok(storage);
            }
        }
        Err("the storage service did not answer".into())
    }

    /// `call` answered by the service -- by one started anew, if there is nobody any more where it
    /// was: an application keeps what it was told once for as long as it runs, and with the service
    /// ended (killed for memory, say) no remote opened in it until it was started again itself.
    /// Nobody there is nothing asked, so that asking again does nothing twice.
    fn asked<T>(&self, call: impl Fn(&Storage) -> Result<T, ureq::Error>) -> Result<T, ureq::Error> {
        match call(self) {
            Err(ureq::Error::Io(e)) if self.found && e.kind() == std::io::ErrorKind::ConnectionRefused => match Storage::connect() {
                Ok(again) => call(&again),
                Err(why) => {
                    log::warn!("the storage service has gone, and is not started again: {why}");
                    Err(ureq::Error::Io(e))
                }
            },
            answer => answer,
        }
    }

    fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn auth(&self) -> String {
        format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("spatiand:{}", self.token)))
    }

    /// One of rclone's remote-control calls.
    pub fn rc(&self, method: &str, input: Value) -> Result<Value, String> {
        self.rc_waiting(method, input, Duration::from_secs(60))
    }

    /// The same, waiting as long as `timeout` -- signing in through a browser is minutes.
    pub fn rc_waiting(&self, method: &str, input: Value, timeout: Duration) -> Result<Value, String> {
        self.rc_named(None, method, input, timeout)
    }

    /// One of rclone's calls made as part of `call`, which another thread may call off
    /// ([`Storage::call_off`]): refused at once once it has been, and given up at once if it is
    /// while the service runs it.
    pub fn rc_in(&self, call: &Call, method: &str, input: Value, timeout: Duration) -> Result<Value, String> {
        if call.is_off() {
            return Err(CALLED_OFF.into());
        }
        let answer = self.rc_named(Some(&call.id), method, input, timeout);
        if call.is_off() {
            return Err(CALLED_OFF.into());
        }
        answer
    }

    /// Call off `call`: what of it the service is running is ended (a sign-in through the
    /// browser it waits for, too), and nothing more of it is asked. Its thread is told at once
    /// ([`Call::is_off`]); the service is asked on this thread, briefly.
    pub fn call_off(&self, call: &Call) {
        call.off.store(true, std::sync::atomic::Ordering::SeqCst);
        let request = agent().post(&format!("{}/call-off", self.base())).header("Authorization", &self.auth());
        if let Err(e) = within(request, Duration::from_secs(5)).send_json(json!({"call": call.id})) {
            log::warn!("the storage service was not reached to call an attempt off: {}", words(&e));
        }
    }

    fn rc_named(&self, call: Option<&str>, method: &str, input: Value, timeout: Duration) -> Result<Value, String> {
        // A refusal's body says why, so a 4xx or 5xx is an answer to read here, not ureq's error.
        let answer = self.asked(|service| {
            let mut request = agent().post(&format!("{}/rc/{method}", service.base())).header("Authorization", &service.auth());
            if let Some(call) = call {
                request = request.header("Spatiand-Call", call);
            }
            within(request, timeout).config().http_status_as_error(false).build().send_json(&input)
        });
        match answer {
            Ok(response) if response.status().as_u16() >= 400 => {
                let body: Value = json_of(response).unwrap_or(Value::Null);
                Err(body.get("error").and_then(|e| e.as_str()).unwrap_or("the storage service refused").to_string())
            }
            Ok(response) => json_of(response).map_err(|e| words(&e)),
            Err(e) => Err(words(&e)),
        }
    }

    pub fn remotes(&self) -> Result<Vec<Remote>, String> {
        let dump = self.rc("config/dump", json!({}))?;
        let mut remotes: Vec<Remote> = dump
            .as_object()
            .map(|all| all.iter().map(|(name, v)| Remote { name: name.clone(), kind: address::kind_of(v.get("type").and_then(|t| t.as_str()).unwrap_or(""), v.get("remote").and_then(|t| t.as_str())) }).collect())
            .unwrap_or_default();
        remotes.sort_by_key(|r| r.name.to_lowercase());
        Ok(remotes)
    }

    /// What is in a remote folder.
    pub fn list(&self, remote: &str, path: &str) -> Result<Vec<Entry>, String> {
        let answer = self.rc("operations/list", json!({"fs": format!("{remote}:"), "remote": path, "opt": {"noMimeType": false}}))?;
        let list = answer.get("list").cloned().unwrap_or(Value::Array(Vec::new()));
        serde_json::from_value(list).map_err(|e| e.to_string())
    }

    /// The address a remote file is streamed from -- by this program's own FFmpeg -- with what lets
    /// it in written into it: never on a command line, which any user of the machine can read. For
    /// another program there are `page_to` and `playlist_in` (`handed.rs`).
    pub fn url(&self, remote: &str, path: &str) -> String {
        format!("http://spatiand:{}@127.0.0.1:{}/dav/{}/{}", self.token, self.port, percent(remote), percent(path.trim_start_matches('/')))
    }

    /// The network folder of all the remotes, for a native file manager.
    pub fn dav_root(&self) -> (String, String, String) {
        (format!("http://127.0.0.1:{}/dav/", self.port), "spatiand".to_string(), self.token.clone())
    }

    /// A remote file, whole, into memory: no more than `limit` bytes of it.
    pub fn read(&self, remote: &str, path: &str, limit: u64) -> Result<Vec<u8>, String> {
        let inside = format!("/dav/{}/{}", percent(remote), percent(path.trim_start_matches('/')));
        let response = self
            .asked(|service| within(agent().get(&format!("{}{inside}", service.base())).header("Authorization", &service.auth()), Duration::from_secs(120)).call())
            .map_err(|e| words(&e))?;
        let mut bytes = Vec::new();
        // ureq's reader has no limit of its own (as in ureq 2): the caller's is the one.
        std::io::Read::read_to_end(&mut std::io::Read::take(response.into_body().into_reader(), limit), &mut bytes).map_err(|e| e.to_string())?;
        Ok(bytes)
    }

    /// Part of a remote file: `len` bytes from `start` (fewer at its end, none past it), and how
    /// long the whole file is if the answer says. Asked for by a range, so only that part is
    /// fetched from the remote; a service that sends the whole file anyway is read only as far as
    /// `len` from its start, and refused for a part further in.
    pub fn read_part(&self, remote: &str, path: &str, start: u64, len: u64) -> Result<(Vec<u8>, Option<u64>), String> {
        let inside = format!("/dav/{}/{}", percent(remote), percent(path.trim_start_matches('/')));
        let range = format!("bytes={start}-{}", start + len.max(1) - 1);
        let response = self
            .asked(|service| {
                let request = agent().get(&format!("{}{inside}", service.base())).header("Authorization", &service.auth()).header("Range", &range);
                within(request, Duration::from_secs(120)).config().http_status_as_error(false).build().call()
            })
            .map_err(|e| words(&e))?;
        let status = response.status().as_u16();
        let header = |name: &str| response.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
        let total = match status {
            // "bytes 0-65535/1234567"; the total may be "*", not known.
            206 => header("content-range").and_then(|r| r.rsplit_once('/').and_then(|(_, total)| total.trim().parse().ok())),
            // Past its end: nothing there.
            416 => return Ok((Vec::new(), header("content-range").and_then(|r| r.rsplit_once('/').and_then(|(_, total)| total.trim().parse().ok())))),
            200 if start == 0 => header("content-length").and_then(|l| l.trim().parse().ok()),
            200 => return Err("the storage service would not read part of a file".into()),
            _ => return Err(refused(status, "read", remote)),
        };
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut std::io::Read::take(response.into_body().into_reader(), len), &mut bytes).map_err(|e| e.to_string())?;
        Ok((bytes, total))
    }

    /// Write `bytes` as the remote file `path`, made or written over: through the service's
    /// WebDAV, which hands it to rclone as it comes (nothing is kept on disk on the way).
    pub fn write(&self, remote: &str, path: &str, bytes: &[u8]) -> Result<(), String> {
        let inside = format!("/dav/{}/{}", percent(remote), percent(path.trim_start_matches('/')));
        let response = self
            .asked(|service| {
                let request = agent().put(&format!("{}{inside}", service.base())).header("Authorization", &service.auth());
                within(request, Duration::from_secs(600)).config().http_status_as_error(false).build().send(bytes)
            })
            .map_err(|e| words(&e))?;
        match response.status().as_u16() {
            200..=299 => Ok(()),
            status => Err(refused(status, "write", remote)),
        }
    }

    /// One of rclone's calls run as a job of its own (`_async`), looked at every `every` until it
    /// is over: as long as a large file's copy takes, past any one call's time. `progress` is
    /// told how far it has gone after each look, and stops the job by answering false
    /// (`job/stop`, then waited on a few seconds so that it is over before this returns).
    /// `Ok(true)` once it has finished, `Ok(false)` once it was stopped, its error if it failed.
    pub fn job(&self, method: &str, mut input: Value, every: Duration, mut progress: impl FnMut(&Progress) -> bool) -> Result<bool, String> {
        input["_async"] = json!(true);
        let started = self.rc(method, input)?;
        let job = started.get("jobid").and_then(|j| j.as_i64()).ok_or("the storage service did not start the job")?;
        let finished = |status: &Value| status.get("finished").and_then(|f| f.as_bool()) == Some(true);
        loop {
            std::thread::sleep(every);
            let status = self.rc("job/status", json!({"jobid": job}))?;
            let stats = self.rc("core/stats", json!({"group": format!("job/{job}")})).unwrap_or_default();
            let done = stats.get("bytes").and_then(|b| b.as_u64()).unwrap_or(0);
            let total = stats.get("totalBytes").and_then(|b| b.as_u64()).unwrap_or(0);
            let file = stats
                .get("transferring")
                .and_then(|t| t.as_array())
                .and_then(|t| t.first())
                .and_then(|t| t.get("name"))
                .and_then(|n| n.as_str())
                .map(str::to_string);
            let going = progress(&Progress { done, total: total.max(done), file });
            if finished(&status) {
                let error = status.get("error").and_then(|e| e.as_str()).unwrap_or("");
                return if error.is_empty() { Ok(true) } else { Err(error.to_string()) };
            }
            if !going {
                let _ = self.rc("job/stop", json!({"jobid": job}));
                let asked = Instant::now();
                while asked.elapsed() < Duration::from_secs(5) {
                    match self.rc("job/status", json!({"jobid": job})) {
                        Ok(status) if !finished(&status) => std::thread::sleep(Duration::from_millis(100)),
                        _ => break,
                    }
                }
                return Ok(false);
            }
        }
    }

    /// What is at `path` in the remote, if anything (rclone's `operations/stat`): nothing where a
    /// folder on the way is missing too.
    pub fn stat(&self, remote: &str, path: &str) -> Result<Option<Entry>, String> {
        let answer = self.rc("operations/stat", json!({"fs": format!("{remote}:"), "remote": path.trim_matches('/')}))?;
        match answer.get("item").filter(|item| !item.is_null()) {
            Some(item) => serde_json::from_value(item.clone()).map(Some).map_err(|e| e.to_string()),
            None => Ok(None),
        }
    }

    /// Whether there is a file or a folder at `path` in the remote.
    pub fn exists(&self, remote: &str, path: &str) -> Result<bool, String> {
        let answer = self.rc("operations/stat", json!({"fs": format!("{remote}:"), "remote": path.trim_start_matches('/')}))?;
        Ok(answer.get("item").is_some_and(|item| !item.is_null()))
    }

    /// The remote file `from` given the name `to` in the same remote, over whatever had it:
    /// the last step of writing a file in full before it takes the place of the one there. The
    /// move is rclone's own (on the remote itself where it can be), which the service's WebDAV
    /// does not see: its view of both names is let go of, or a file read through it straight
    /// after would be read at its old length for half a minute.
    pub fn rename(&self, remote: &str, from: &str, to: &str) -> Result<(), String> {
        let fs = format!("{remote}:");
        let (from, to) = (from.trim_start_matches('/'), to.trim_start_matches('/'));
        self.rc("operations/movefile", json!({"srcFs": fs, "srcRemote": from, "dstFs": fs, "dstRemote": to}))?;
        // No WebDAV view of the remote yet is nothing to forget.
        let _ = self.rc("vfs/forget", json!({"fs": fs, "file": from, "file2": to}));
        Ok(())
    }

    /// Folders of the remote that rclone has just changed by its own hand -- a move, a copy, a
    /// deletion, a folder made -- let go of in the service's WebDAV view, which keeps what it
    /// last listed for half a minute and does not see rclone's own changes: a file read or a
    /// folder listed through it straight after is the remote's as it now is. Forgetting a folder
    /// forgets what is in it. No WebDAV view of the remote yet is nothing to forget; and nothing
    /// is asked with no folders, which rclone would take as "forget everything".
    pub fn forget_folders(&self, remote: &str, folders: &[&str]) {
        if folders.is_empty() {
            return;
        }
        let mut input = json!({"fs": format!("{remote}:")});
        for (i, folder) in folders.iter().enumerate() {
            input[format!("dir{i}")] = json!(folder.trim_matches('/'));
        }
        let _ = self.rc("vfs/forget", input);
    }

    /// The remote file at `path` deleted.
    pub fn delete(&self, remote: &str, path: &str) -> Result<(), String> {
        self.rc("operations/deletefile", json!({"fs": format!("{remote}:"), "remote": path.trim_start_matches('/')})).map(|_| ())
    }

    /// Copy the user's own rclone remotes in. Returns their names.
    pub fn import(&self) -> Result<Vec<String>, String> {
        self.import_within(Duration::from_secs(60))
    }

    /// The same, waiting no longer than `timeout` for the service: as long as any call of its is
    /// given ([`Storage::rc`]), where it was waited for without an end.
    fn import_within(&self, timeout: Duration) -> Result<Vec<String>, String> {
        // POSTed as JSON, as every control call is: the service takes nothing else for them.
        let response = self
            .asked(|service| within(agent().post(&format!("{}/import", service.base())).header("Authorization", &service.auth()), timeout).send_json(json!({})))
            .map_err(|e| words(&e))?;
        let answer: Value = json_of(response).map_err(|e| words(&e))?;
        Ok(answer.get("copied").and_then(|c| c.as_array()).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default())
    }
}

/// How the service is asked, as ureq 2's own `ureq::get` asked it: an agent for the one call,
/// 30 seconds to connect and no limit on a read (a call is given its whole time by
/// [`within`]), four redirects followed and an error at the fifth. Two of ureq 3's defaults
/// would differ: it takes a proxy from the environment, which on a machine with `HTTP_PROXY`
/// set would send these calls to 127.0.0.1 through it; and it follows ten redirects.
fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .tls_config(spatiand_tls::https())
        .timeout_connect(Some(Duration::from_secs(30)))
        .max_redirects(4)
        .proxy(None)
        .build()
        .into()
}

/// The request given `timeout` for all of it, from connecting to the answer's last byte: what
/// ureq 2's `Request::timeout` was.
fn within<B>(request: ureq::RequestBuilder<B>, timeout: Duration) -> ureq::RequestBuilder<B> {
    request.config().timeout_global(Some(timeout)).build()
}

/// The most of a JSON answer that is read. ureq 2 read JSON with no limit; ureq 3 stops at 10 MB
/// unless told. A listing of a folder of a hundred thousand files is some tens of megabytes, so
/// this is past anything real while still not letting a broken answer fill memory.
const JSON_LIMIT: u64 = 256 * 1024 * 1024;

fn json_of(response: ureq::http::Response<ureq::Body>) -> Result<Value, ureq::Error> {
    response.into_body().into_with_config().limit(JSON_LIMIT).read_json()
}

/// What a refusal by the service's WebDAV means, in words a person can act on: the buddy saw
/// "the storage service answered 405" where the remote would not take the file. The number is
/// kept in the log, for whoever looks into it.
fn refused(status: u16, doing: &str, remote: &str) -> String {
    log::warn!("the storage service answered {status} to a {doing} on {remote}");
    match status {
        401 => "the storage service would not let this application in".to_string(),
        403 | 405 if doing == "write" => format!("{remote} does not allow writing there (it is read-only, or the file is not yours to change)"),
        403 | 405 => format!("{remote} does not allow that file to be read"),
        404 | 409 | 410 if doing == "write" => format!("the folder is not there any more on {remote}"),
        404 | 410 => format!("the file is not there any more on {remote}"),
        413 | 507 => format!("there is no space left on {remote}"),
        423 => "the file is locked by someone else on the remote".to_string(),
        429 => format!("{remote} is asking for fewer requests; try again in a while"),
        502..=504 => format!("{remote} could not be reached"),
        _ => format!("the storage service refused it (it answered {status})"),
    }
}

/// ureq's error in words fit to show: a socket's own error without the "io: " ureq 3 puts in
/// front of it.
fn words(error: &ureq::Error) -> String {
    match error {
        ureq::Error::Io(e) => e.to_string(),
        ureq::Error::Timeout(_) => format!("no answer in time ({error})"),
        other => other.to_string(),
    }
}

/// Whether the user has remotes of their own in rclone's usual place, to offer to bring in.
pub fn own_rclone_config() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    let path = home.join(".config/rclone/rclone.conf");
    path.is_file().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_virtual_place_is_a_remote_and_a_path() {
        assert_eq!(virtual_place("Drive:Photos/2024/a.jpg"), Some(("Drive".into(), "Photos/2024/a.jpg".into())));
        assert_eq!(virtual_place("Drive:"), Some(("Drive".into(), String::new())));
        assert_eq!(virtual_place("/Users/me/a:b.txt"), None);
        assert_eq!(virtual_place("http://example.com/x"), None);
        assert_eq!(virtual_place("notes.txt"), None);
        assert_eq!(virtual_place("dir/a:b"), None);
    }

    #[test]
    fn a_folder_marked_stands_for_the_remote_s_folder_it_names() {
        let dir = std::env::temp_dir().join(format!("spatiand-storage-stands-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(stands_for(&dir), None, "not marked");
        mark_stands_for(&dir, "Drive", "/Docs/2024/").unwrap();
        assert_eq!(std::fs::read_to_string(dir.join(STANDS_FOR_FILE)).unwrap(), "Drive:Docs/2024", "written as a place is");
        assert_eq!(stands_for(&dir), Some(("Drive".into(), "Docs/2024".into())));
        mark_stands_for(&dir, "NAS", "").unwrap();
        assert_eq!(stands_for(&dir), Some(("NAS".into(), String::new())), "a remote's top");
        // A folder of this machine is not a remote's: the folder is itself.
        std::fs::write(dir.join(STANDS_FOR_FILE), "/home/me/Documents\n").unwrap();
        assert_eq!(stands_for(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn addresses_are_escaped_and_carry_the_token() {
        let s = Storage { port: 47731, token: "t0k".into(), found: false };
        assert_eq!(s.url("My Drive", "a b/ü.jpg"), "http://spatiand:t0k@127.0.0.1:47731/dav/My%20Drive/a%20b/%C3%BC.jpg");
    }

    /// Known answer, as base64 0.22 wrote it: the header the service is asked with. Standard
    /// alphabet, padded, as HTTP's Basic wants.
    #[test]
    fn the_basic_header_is_byte_for_byte_what_it_was() {
        let s = Storage { port: 47731, token: "t0k?>".into(), found: false };
        assert_eq!(s.auth(), "Basic c3BhdGlhbmQ6dDBrPz4=");
    }

    #[test]
    fn an_older_build_of_our_own_service_is_replaced_and_anyone_elses_is_not() {
        let dir = std::env::temp_dir().join(format!("spatiand-storage-stamp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ours = dir.join("spatiand-storage");
        std::fs::write(&ours, b"new build").unwrap();
        let ours = std::fs::canonicalize(&ours).unwrap();
        let place = |program: Option<&std::path::Path>, stamp: Option<String>| Place {
            port: 1,
            token: String::new(),
            pid: 0,
            program: program.map(|p| p.to_string_lossy().into_owned()),
            stamp,
        };
        assert!(place(None, None).outdated_by(&ours), "a service from before services said what they are");
        assert!(place(Some(&ours), Some("1-2".into())).outdated_by(&ours));
        assert!(!place(Some(&ours), stamp(&ours)).outdated_by(&ours));
        assert!(!place(Some(&dir.join("elsewhere")), Some("1-2".into())).outdated_by(&ours));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// With no runtime folder, where the service is is written in a folder of its own, made 0700
    /// and used only while it is this user's alone; and only a file of this user's alone is read.
    #[test]
    fn where_the_service_is_is_this_users_alone() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let me = unsafe { libc::geteuid() };
        let temp = std::env::temp_dir().join(format!("spatiand-storage-alone-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(&temp).unwrap();
        let mode = |p: &std::path::Path, m: u32| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
        assert_eq!(
            runtime_file_in(Some("/run/user/7".into()), temp.clone(), me).unwrap(),
            PathBuf::from("/run/user/7/spatiand-storage.json")
        );
        let own = temp.join(format!("spatiand-storage-{me}"));
        if cfg!(target_os = "macos") {
            assert_eq!(runtime_file_in(None, temp.clone(), me).unwrap(), temp.join(PLACE_FILE), "TMPDIR, the user's own");
        } else {
            assert_eq!(runtime_file_in(Some("".into()), temp.clone(), me).unwrap(), own.join(PLACE_FILE));
            assert_eq!(std::fs::metadata(&own).unwrap().mode() & 0o7777, 0o700, "made this user's alone");
            assert!(runtime_file_in(None, temp.clone(), me + 1).is_err(), "another user's folder of that name");
            for open in [0o1777, 0o755] {
                mode(&own, open);
                assert!(runtime_file_in(None, temp.clone(), me).is_err(), "{open:o}");
            }
            mode(&own, 0o700);
            std::fs::remove_dir(&own).unwrap();
            let elsewhere = temp.join("elsewhere");
            std::fs::create_dir(&elsewhere).unwrap();
            mode(&elsewhere, 0o700);
            std::os::unix::fs::symlink(&elsewhere, &own).unwrap();
            assert!(runtime_file_in(None, temp.clone(), me).is_err(), "a link");
        }
        // The file: read only while it is this user's alone, and not through a link.
        let file = temp.join("place.json");
        std::fs::write(&file, br#"{"port":1,"token":"t"}"#).unwrap();
        mode(&file, 0o600);
        assert!(read_own(&file, me).is_some());
        assert!(read_own(&file, me + 1).is_none(), "another user's");
        mode(&file, 0o644);
        assert!(read_own(&file, me).is_none(), "open to others");
        mode(&file, 0o600);
        let link = temp.join("link.json");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert!(read_own(&link, me).is_none(), "a link");
        std::fs::remove_dir_all(&temp).ok();
    }

    /// A stand-in for the service on 127.0.0.1, answering each request with what `answer` makes
    /// of it (head and body as text), one a connection; and the requests it saw.
    fn serve(answer: impl Fn(&str) -> Vec<u8> + Send + Sync + 'static) -> (Storage, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let answer = std::sync::Arc::new(answer);
        let kept = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let (seen, answer) = (kept.clone(), answer.clone());
                std::thread::spawn(move || {
                    let mut head = Vec::new();
                    let mut byte = [0u8; 1];
                    while !head.ends_with(b"\r\n\r\n") {
                        if stream.read(&mut byte).unwrap_or(0) == 0 {
                            return;
                        }
                        head.push(byte[0]);
                    }
                    let head = String::from_utf8_lossy(&head).to_string();
                    let length = head
                        .lines()
                        .find_map(|line| line.split_once(':').filter(|(name, _)| name.eq_ignore_ascii_case("content-length")))
                        .and_then(|(_, value)| value.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    let mut body = vec![0; length];
                    let _ = stream.read_exact(&mut body);
                    let request = head + &String::from_utf8_lossy(&body);
                    seen.lock().unwrap().push(request.clone());
                    let _ = stream.write_all(&answer(&request));
                });
            }
        });
        (Storage { port, token: "t0k".into(), found: false }, seen)
    }

    /// Adding a remote by its address, called off while the service tries the address: the
    /// service is told which call to end, the attempt answers "called off" at once, and the
    /// remote is never made.
    #[test]
    fn an_address_being_tried_is_called_off_and_nothing_is_made() {
        let ended = std::sync::Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
        let told = ended.clone();
        let (storage, seen) = serve(move |request| {
            let path = request.split_whitespace().nth(1).unwrap_or("");
            match path {
                "/rc/config/dump" => reply("200 OK", b"{}"),
                // The service trying the address, until it is called off.
                "/rc/operations/list" => {
                    let (lock, changed) = &*told;
                    let mut off = lock.lock().unwrap();
                    let until = Instant::now() + Duration::from_secs(20);
                    while !*off && Instant::now() < until {
                        off = changed.wait_timeout(off, Duration::from_millis(100)).unwrap().0;
                    }
                    reply("500 Internal Server Error", br#"{"error":"context canceled"}"#)
                }
                "/call-off" => {
                    *told.0.lock().unwrap() = true;
                    told.1.notify_all();
                    reply("200 OK", br#"{"called_off":true}"#)
                }
                _ => reply("200 OK", b"{}"),
            }
        });
        let storage = std::sync::Arc::new(storage);
        let call = Call::new();
        let address = address::Address::parse("smb://me@192.168.1.10/share").unwrap();
        let attempt = {
            let (storage, call) = (storage.clone(), call.clone());
            std::thread::spawn(move || storage.add_address_in(&call, "share", &address))
        };
        let until = Instant::now() + Duration::from_secs(5);
        while !seen.lock().unwrap().iter().any(|r| r.starts_with("POST /rc/operations/list")) {
            assert!(Instant::now() < until, "the address was never tried");
            std::thread::sleep(Duration::from_millis(10));
        }
        let asked = Instant::now();
        storage.call_off(&call);
        assert_eq!(attempt.join().unwrap(), Err(CALLED_OFF.to_string()));
        assert!(asked.elapsed() < Duration::from_secs(3), "called off only after {:?}", asked.elapsed());
        let seen = seen.lock().unwrap();
        let list = seen.iter().find(|r| r.starts_with("POST /rc/operations/list")).unwrap();
        let off = seen.iter().find(|r| r.starts_with("POST /call-off")).unwrap();
        let id = list.lines().find_map(|l| l.strip_prefix("spatiand-call: ").or_else(|| l.strip_prefix("Spatiand-Call: "))).expect("the call named").trim();
        assert!(off.contains(&format!("\"{id}\"")), "{off}");
        assert!(!seen.iter().any(|r| r.contains("config/create")), "the remote was made");
    }

    fn reply(status: &str, body: &[u8]) -> Vec<u8> {
        let mut out = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).into_bytes();
        out.extend_from_slice(body);
        out
    }

    /// The service's answers, its refusals in its own words, and a listing past ureq's own
    /// 10 MB limit read whole, as it was when JSON had no limit.
    #[test]
    fn the_service_is_asked_and_its_refusals_said() {
        let mut list = String::from(r#"{"list":["#);
        for n in 0..60_000 {
            if n > 0 {
                list.push(',');
            }
            list.push_str(&format!(r#"{{"Name":"f{n}","Path":"a/f{n}","Size":{n},"IsDir":false,"MimeType":"{}"}}"#, "x".repeat(150)));
        }
        list.push_str("]}");
        assert!(list.len() > 11 * 1024 * 1024);
        let (storage, seen) = serve(move |request| {
            let path = request.split_whitespace().nth(1).unwrap_or("");
            match path {
                "/rc/operations/list" if request.contains("\"Drive:\"") => reply("200 OK", list.as_bytes()),
                "/rc/operations/list" => reply("500 Internal Server Error", br#"{"error":"didn't find section in config file","status":500}"#),
                "/rc/config/dump" => reply("403 Forbidden", b"no"),
                "/import" => reply("200 OK", br#"{"copied":["Drive","Box"]}"#),
                "/ping" => reply("200 OK", b"{}"),
                _ => reply("404 Not Found", b""),
            }
        });
        let entries = storage.list("Drive", "a").unwrap();
        assert_eq!(entries.len(), 60_000);
        assert_eq!(entries[59_999].name, "f59999");
        assert_eq!(storage.list("Nowhere", "").unwrap_err(), "didn't find section in config file");
        assert_eq!(storage.remotes().unwrap_err(), "the storage service refused");
        assert_eq!(storage.import().unwrap(), vec!["Drive".to_string(), "Box".to_string()]);
        assert!(storage.ping());
        let asked = seen.lock().unwrap()[0].clone();
        let auth = format!("authorization: basic {}", base64::engine::general_purpose::STANDARD.encode("spatiand:t0k")).to_ascii_lowercase();
        assert!(asked.to_ascii_lowercase().contains(&auth), "{asked}");
    }

    /// A ping is given 0.8 seconds, all told, and a file's reading stops at its limit.
    #[test]
    fn a_ping_waits_no_longer_than_it_should_and_a_read_stops_at_its_limit() {
        let file: Vec<u8> = (0..3_000_000u32).map(|i| (i % 249) as u8).collect();
        let served = file.clone();
        let (storage, _) = serve(move |request| {
            if request.starts_with("GET /ping") {
                std::thread::sleep(Duration::from_secs(3));
                return reply("200 OK", b"{}");
            }
            let mut out = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", served.len()).into_bytes();
            out.extend_from_slice(&served);
            out
        });
        let started = Instant::now();
        assert!(!storage.ping());
        assert!(started.elapsed() < Duration::from_millis(1500), "{:?}", started.elapsed());
        assert_eq!(storage.read("Drive", "a.bin", 1_000_000).unwrap(), file[..1_000_000]);
        assert_eq!(storage.read("Drive", "a.bin", 10_000_000).unwrap(), file);
        let nobody = Storage { port: std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port(), token: "t".into(), found: false };
        assert!(!nobody.ping());
        assert!(nobody.import().unwrap_err().contains("Connection refused"));
    }

    /// A service that takes the call and never answers is not waited for without an end.
    #[test]
    fn an_import_that_is_not_answered_is_given_up() {
        let (storage, seen) = serve(|request| {
            if request.starts_with("POST /import") {
                std::thread::sleep(Duration::from_secs(20));
            }
            reply("200 OK", b"{}")
        });
        let started = Instant::now();
        let said = storage.import_within(Duration::from_millis(400)).unwrap_err();
        assert!(said.starts_with("no answer in time"), "{said}");
        assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
        assert_eq!(seen.lock().unwrap().len(), 1, "and not asked twice");
    }

    /// A file written to a remote is put there whole, under its own name; whether a name is
    /// taken is asked of rclone; and a file is given another's name by rclone's move.
    #[test]
    fn a_file_is_written_asked_after_and_renamed() {
        let (storage, seen) = serve(move |request| {
            let path = request.split_whitespace().nth(1).unwrap_or("");
            match (request.split_whitespace().next().unwrap_or(""), path) {
                ("PUT", "/dav/My%20Drive/Photos/a%20%28edited%29.jpg") => reply("201 Created", b""),
                ("PUT", _) => reply("403 Forbidden", b""),
                (_, "/rc/operations/stat") if request.contains("there.jpg") => reply("200 OK", br#"{"item":{"Name":"there.jpg"}}"#),
                (_, "/rc/operations/stat") => reply("200 OK", br#"{"item":null}"#),
                (_, "/rc/operations/movefile") => reply("200 OK", b"{}"),
                _ => reply("404 Not Found", b""),
            }
        });
        let bytes: Vec<u8> = (0..100_000u32).map(|i| (i % 253) as u8).collect();
        storage.write("My Drive", "Photos/a (edited).jpg", &bytes).unwrap();
        assert_eq!(storage.write("My Drive", "elsewhere.jpg", b"x").unwrap_err(), "My Drive does not allow writing there (it is read-only, or the file is not yours to change)");
        assert!(storage.exists("My Drive", "Photos/there.jpg").unwrap());
        assert!(!storage.exists("My Drive", "Photos/not.jpg").unwrap());
        storage.rename("My Drive", "Photos/.a.tmp", "Photos/a.jpg").unwrap();
        storage.forget_folders("My Drive", &["/Photos/", ""]);
        storage.forget_folders("My Drive", &[]);
        let seen = seen.lock().unwrap();
        // The body went whole, as it was.
        assert!(seen[0].starts_with("PUT /dav/My%20Drive/Photos/a%20%28edited%29.jpg"));
        assert!(seen[0].contains("content-length: 100000") || seen[0].contains("Content-Length: 100000"), "{}", &seen[0][..300]);
        let body = |path: &str| -> Value {
            let asked = seen.iter().find(|r| r.contains(path)).unwrap_or_else(|| panic!("{path} asked"));
            serde_json::from_str(&asked[asked.find("\r\n\r\n").unwrap() + 4..]).unwrap()
        };
        assert_eq!(body("/rc/operations/movefile"), json!({"srcFs": "My Drive:", "srcRemote": "Photos/.a.tmp", "dstFs": "My Drive:", "dstRemote": "Photos/a.jpg"}));
        // And the service's WebDAV told to look again at both names.
        assert_eq!(body("/rc/vfs/forget"), json!({"fs": "My Drive:", "file": "Photos/.a.tmp", "file2": "Photos/a.jpg"}));
        // Folders changed by rclone: forgotten by name, and never everything at once.
        let forgets: Vec<Value> = seen.iter().filter(|r| r.contains("/rc/vfs/forget")).map(|r| serde_json::from_str(&r[r.find("\r\n\r\n").unwrap() + 4..]).unwrap()).collect();
        assert_eq!(forgets.len(), 2, "no call for no folders");
        assert_eq!(forgets[1], json!({"fs": "My Drive:", "dir0": "Photos", "dir1": ""}));
    }

    /// A job is started on its own, looked at until it is over and told as it goes; its error is
    /// its own; and one that is stopped is told to stop and waited on.
    #[test]
    fn a_job_is_watched_to_its_end_or_stopped() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let looks = std::sync::Arc::new(AtomicUsize::new(0));
        let counted = looks.clone();
        // The JSON asked with, as it is sent (pretty), with no spaces to match against.
        let compact = |request: &str| request.chars().filter(|c| !c.is_whitespace()).collect::<String>();
        let (storage, seen) = serve(move |request| {
            let path = request.split_whitespace().nth(1).unwrap_or("");
            let asked = compact(request);
            match path {
                "/rc/sync/copy" if asked.contains("\"broken\"") => reply("200 OK", br#"{"jobid":8}"#),
                "/rc/sync/copy" | "/rc/operations/copyfile" => reply("200 OK", br#"{"jobid":7}"#),
                // Job 7 finishes at its third look, or once it has been told to stop; 8 fails.
                "/rc/job/status" if asked.contains("\"jobid\":8") => reply("200 OK", br#"{"finished":true,"error":"directory not found"}"#),
                "/rc/job/status" => {
                    let n = counted.fetch_add(1, Ordering::SeqCst);
                    if n >= 2 { reply("200 OK", br#"{"finished":true,"error":""}"#) } else { reply("200 OK", br#"{"finished":false}"#) }
                }
                "/rc/job/stop" => {
                    counted.store(2, Ordering::SeqCst);
                    reply("200 OK", b"{}")
                }
                "/rc/core/stats" => reply("200 OK", br#"{"bytes":50,"totalBytes":40,"transferring":[{"name":"Holiday/a.jpg","bytes":50}]}"#),
                "/rc/operations/stat" if request.contains("there.jpg") => reply("200 OK", br#"{"item":{"Name":"there.jpg","Path":"Photos/there.jpg","Size":12,"IsDir":false}}"#),
                "/rc/operations/stat" if request.contains("Photos") => reply("200 OK", br#"{"item":{"Name":"Photos","Path":"Photos","Size":-1,"IsDir":true}}"#),
                "/rc/operations/stat" => reply("200 OK", br#"{"item":null}"#),
                _ => reply("404 Not Found", b""),
            }
        });
        let mut told = Vec::new();
        let every = Duration::from_millis(10);
        let finished = storage.job("sync/copy", json!({"srcFs": "Drive:Holiday", "dstFs": "/tmp/x"}), every, |p| {
            told.push(p.clone());
            true
        });
        assert_eq!(finished, Ok(true));
        assert_eq!(told.len(), 3, "told after each look, the last included");
        assert_eq!(told[0], Progress { done: 50, total: 50, file: Some("Holiday/a.jpg".into()) }, "the total never below what is done");
        assert_eq!(storage.job("sync/copy", json!({"srcFs": "broken"}), every, |_| true), Err("directory not found".into()));
        looks.store(0, Ordering::SeqCst);
        assert_eq!(storage.job("operations/copyfile", json!({}), every, |_| false), Ok(false));
        let seen = seen.lock().unwrap();
        let started: Value = {
            let asked = seen.iter().find(|r| r.contains("/rc/sync/copy")).unwrap();
            serde_json::from_str(&asked[asked.find("\r\n\r\n").unwrap() + 4..]).unwrap()
        };
        assert_eq!(started, json!({"srcFs": "Drive:Holiday", "dstFs": "/tmp/x", "_async": true}));
        assert!(seen.iter().any(|r| r.contains("/rc/job/stop") && compact(r).contains("\"jobid\":7")), "told to stop");
        assert!(seen.iter().any(|r| r.contains("/rc/core/stats") && r.contains("job/7")), "its own stats");
        drop(seen);
        assert_eq!(storage.stat("Drive", "/Photos/there.jpg").unwrap().map(|e| (e.name, e.size, e.is_dir)), Some(("there.jpg".into(), 12, false)));
        assert!(storage.stat("Drive", "Photos").unwrap().unwrap().is_dir);
        assert_eq!(storage.stat("Drive", "Nowhere/x").unwrap(), None);
    }

    /// A part of a file is asked for by a range and read no further, and a service that sends
    /// the whole file anyway is read only as far as the part from its start.
    #[test]
    fn a_part_of_a_file_is_asked_for_by_its_range() {
        let file: Vec<u8> = (0..1_000_000u32).map(|i| (i % 251) as u8).collect();
        let served = file.clone();
        let (storage, seen) = serve(move |request| {
            let range = request.lines().find_map(|line| line.to_ascii_lowercase().strip_prefix("range: bytes=").map(str::to_string));
            let whole = request.contains("/dav/Plain/");
            match range.and_then(|r| r.split_once('-').map(|(a, b)| (a.parse::<usize>().unwrap(), b.parse::<usize>().unwrap()))) {
                Some((a, _)) if a >= served.len() && !whole => format!("HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", served.len()).into_bytes(),
                Some((a, b)) if !whole => {
                    let b = b.min(served.len() - 1);
                    let mut out = format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {a}-{b}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", served.len(), b + 1 - a).into_bytes();
                    out.extend_from_slice(&served[a..=b]);
                    out
                }
                _ => {
                    let mut out = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", served.len()).into_bytes();
                    out.extend_from_slice(&served);
                    out
                }
            }
        });
        assert_eq!(storage.read_part("Drive", "a.heic", 0, 4096).unwrap(), (file[..4096].to_vec(), Some(1_000_000)));
        assert!(seen.lock().unwrap()[0].to_ascii_lowercase().contains("range: bytes=0-4095"));
        assert_eq!(storage.read_part("Drive", "a.heic", 999_000, 4096).unwrap(), (file[999_000..].to_vec(), Some(1_000_000)));
        assert_eq!(storage.read_part("Drive", "a.heic", 2_000_000, 4096).unwrap(), (Vec::new(), Some(1_000_000)));
        // Ranges not honoured: its start only.
        assert_eq!(storage.read_part("Plain", "a.heic", 0, 4096).unwrap(), (file[..4096].to_vec(), Some(1_000_000)));
        assert!(storage.read_part("Plain", "a.heic", 8192, 4096).is_err());
    }

    /// The words of `seed`, one after another: the same ones each run.
    struct Words(u64);

    impl Words {
        fn next(&mut self, below: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as usize % below
        }

        /// One to `most` of `of`, put together.
        fn from(&mut self, of: &[&str], most: usize) -> String {
            (0..1 + self.next(most)).map(|_| of[self.next(of.len())]).collect()
        }
    }

    /// What `percent` wrote, read as the service reads it.
    fn read_back(text: &str) -> String {
        let (bytes, mut out, mut i) = (text.as_bytes(), Vec::new(), 0);
        while i < bytes.len() {
            if bytes[i] == b'%' {
                out.push(u8::from_str_radix(&text[i + 1..i + 3], 16).unwrap());
                i += 3;
            } else {
                assert!(bytes[i].is_ascii_graphic() && !b"?#".contains(&bytes[i]), "{text}");
                out.push(bytes[i]);
                i += 1;
            }
        }
        String::from_utf8(out).unwrap()
    }

    const NAMES: &[&str] = &["a", "Film", ":", " ", "%", "%41", "%2F", "..", ".", "C", "\\", "?", "#", "@", "&", "+", ";", ",", "=", "\"", "'", "\u{e9}", "\u{1f600}", "\u{202e}", "\n", "~", "$", "|", "*"];

    /// A place written and read again is the same place, in the same remote, whatever its files
    /// are called; and so is the address it is asked for by.
    #[test]
    fn a_place_is_the_same_place_written_and_read() {
        let mut words = Words(0x5eed_0024);
        let dir = std::env::temp_dir().join(format!("spatiand-storage-same-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let service = Storage { port: 47731, token: "t0k".into(), found: false };
        for n in 0..200_000 {
            let remote = words.from(&["a", "Drive", "x y", "9", "_", "+", "@", ".", "\u{e9}"], 3);
            let path = (0..words.next(4)).map(|_| words.from(NAMES, 4)).collect::<Vec<_>>().join("/");
            let place = format!("{remote}:{path}");
            assert_eq!(virtual_place(&place), Some((remote.clone(), path.clone())), "{place:?}");
            let url = service.url(&remote, &path);
            let (there, inside) = url.strip_prefix("http://spatiand:t0k@127.0.0.1:47731/dav/").unwrap().split_once('/').unwrap();
            assert_eq!((read_back(there), read_back(inside)), (remote.clone(), path.clone()), "{url}");
            if n % 400 == 0 {
                mark_stands_for(&dir, &remote, &path).unwrap();
                assert_eq!(stands_for(&dir), Some((remote, path)), "{place:?}");
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
        let long = "x/".repeat(2 << 20);
        assert_eq!(virtual_place(&format!("Drive:{long}")).unwrap().1.len(), long.len());
    }

    /// A file that stops coming part of the way is an error, never a shorter file.
    #[test]
    fn a_file_cut_off_is_not_taken_for_the_whole() {
        let (storage, _) = serve(|request| {
            let whole = vec![7u8; 100_000];
            let mut out = if request.contains("/dav/Pieces/") {
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n186a0\r\n".to_vec()
            } else if request.to_ascii_lowercase().contains("range:") {
                b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-99999/200000\r\nContent-Length: 100000\r\nConnection: close\r\n\r\n".to_vec()
            } else {
                b"HTTP/1.1 200 OK\r\nContent-Length: 100000\r\nConnection: close\r\n\r\n".to_vec()
            };
            out.extend_from_slice(&whole[..60_000]);
            out
        });
        assert!(storage.read("Drive", "a.pdf", 1 << 30).is_err(), "{:?} bytes", storage.read("Drive", "a.pdf", 1 << 30).map(|b| b.len()));
        assert!(storage.read("Pieces", "a.pdf", 1 << 30).is_err());
        assert!(storage.read_part("Drive", "a.pdf", 0, 100_000).is_err());
        assert!(storage.list("Drive", "").is_err());
    }

    /// The made-up service `connect` starts, as the real one is at its start: it goes if one
    /// answers already, takes a moment to be ready, and writes down where it is.
    const SERVICE: &str = r##"#!/usr/bin/python3 -I
import http.server, json, os, sys, time
here = os.path.dirname(os.path.realpath(__file__))
place = os.environ["XDG_RUNTIME_DIR"] + "/spatiand-storage.json"
class Answer(http.server.BaseHTTPRequestHandler):
    def do_GET(self): self.answer(b"spatiand-storage\n")
    def do_POST(self): self.rfile.read(int(self.headers["Content-Length"])); self.answer(b"{\"Drive\":{\"type\":\"drive\"}}")
    def answer(self, body):
        self.send_response(200); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
    def log_message(self, *a): pass
time.sleep(0.4)
server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Answer)
with open(here + "/started", "a") as f: f.write("%d\n" % os.getpid())
stat = os.stat(os.path.realpath(__file__))
stamp = "%d-%d" % (stat.st_size, stat.st_mtime_ns)
new = "%s.%d" % (place, os.getpid())
with open(os.open(new, os.O_CREAT | os.O_WRONLY, 0o600), "w") as f:
    json.dump({"port": server.server_port, "token": "t", "pid": os.getpid(), "program": os.path.realpath(__file__), "stamp": stamp}, f)
os.rename(new, place)
import threading; threading.Timer(60, lambda: os._exit(0)).start()
server.serve_forever()
"##;

    /// Applications that start together start one service between them: each found none, each
    /// started one, and those whose word of where they are was written over ran on with nobody
    /// to ask them. The same where one that is out of date is replaced: the second to replace it
    /// took away what the first one's new service had written. And a service that has died is
    /// started again by the application that finds it gone.
    #[test]
    fn one_service_is_started_whoever_asks() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("spatiand-storage-one-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("run")).unwrap();
        let program = dir.join("spatiand-storage");
        std::fs::write(&program, SERVICE).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Only this test asks for the service.
        std::env::set_var("SPATIAND_APPS_DIR", &dir);
        std::env::set_var("XDG_RUNTIME_DIR", dir.join("run"));
        let started = || -> Vec<i32> {
            std::fs::read_to_string(dir.join("started")).unwrap_or_default().lines().map(|l| l.parse().unwrap()).collect()
        };
        struct Ended<'a>(&'a dyn Fn() -> Vec<i32>);
        impl Drop for Ended<'_> {
            fn drop(&mut self) {
                std::thread::sleep(Duration::from_millis(700));
                for pid in (self.0)() {
                    unsafe { libc::kill(pid, libc::SIGKILL) };
                }
            }
        }
        let _ended = Ended(&started);
        let all_ask = || -> Vec<u16> {
            let asking: Vec<_> = (0..5).map(|_| std::thread::spawn(|| Storage::connect().unwrap().port)).collect();
            let ports = asking.into_iter().map(|t| t.join().unwrap()).collect();
            // Any other that was started has begun by now.
            std::thread::sleep(Duration::from_millis(700));
            ports
        };
        let mut ports = all_ask();
        ports.dedup();
        assert_eq!((started().len(), ports.len()), (1, 1), "started, and where they were told it is");
        // One from before an update: it says it is another build than the one that is installed.
        let written = std::fs::read_to_string(dir.join("run").join(PLACE_FILE)).unwrap();
        let mut place: Value = serde_json::from_str(&written).unwrap();
        place["stamp"] = json!("1-1");
        std::fs::write(dir.join("run").join(PLACE_FILE), place.to_string()).unwrap();
        let mut ports = all_ask();
        ports.dedup();
        assert_eq!((started().len(), ports.len()), (2, 1), "one more, in the old one's place");
        // And one that has died.
        let storage = Storage::connect().unwrap();
        assert_eq!(storage.remotes().unwrap().len(), 1);
        unsafe { libc::kill(*started().last().unwrap(), libc::SIGKILL) };
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(storage.remotes().map(|r| r.len()), Ok(1), "the service gone, for as long as the application runs");
        assert_eq!(started().len(), 3);
        // An address made for a player is the one that runs now -- and where none does, of one
        // started for it -- not of the service this application was told of first.
        let port = |url: &str| url.split(['@', '/']).nth(3).unwrap().to_string();
        let now = storage.standing();
        assert!(now.ping() && now.port != storage.port);
        assert_eq!(port(&now.url("Drive", "a.mkv")), format!("127.0.0.1:{}", now.port));
        assert_eq!((now.standing().port, started().len()), (now.port, 3), "one that runs is the one");
        unsafe { libc::kill(*started().last().unwrap(), libc::SIGKILL) };
        std::thread::sleep(Duration::from_millis(100));
        assert!(now.standing().ping());
        assert_eq!(started().len(), 4);
        // One told of by a test, not found: never looked for anywhere else.
        let given = Storage { found: false, ..storage.clone() };
        assert_eq!(given.standing().port, storage.port);
        drop(_ended);
        std::fs::remove_dir_all(&dir).ok();
    }
}
