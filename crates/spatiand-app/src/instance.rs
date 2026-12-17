//! One process for all of an application's windows in a room.
//!
//! SpatiQuill and SpatiShelf hold every window they open in one process, so that a tab -- a
//! process of its own, with everything it holds -- can be dragged from one of their windows to
//! another. Starting such an application again while it runs opens a window in the one running:
//! the new start asks it to ([`start`]) and ends once it has taken the window, and the one
//! running hears it ([`Listener::asked`]) and opens the window. One socket for each room, named
//! after the room's own, in the runtime folder.
//!
//! Starts at the same moment are told apart by a lock beside the socket, which one start at a
//! time holds while it asks the one running or, finding none, takes the socket for itself: so
//! two starts never both take it, nor one take away the other's. A start counts as handed over
//! only when the one running answers that it took the window; one that went without answering
//! (it was quitting) is asked again, or the start runs itself.
//!
//! ```no_run
//! # use spatiand_app::instance;
//! # let place: Option<&std::ffi::OsStr> = None;
//! let listener = match instance::start("spatiquill", place) {
//!     instance::Start::HandedOver => return, // the one running opens the window
//!     instance::Start::Runs(listener) => listener,
//! };
//! // ... watch `listener.fd()`, and open a window for each of `listener.asked()`; let go of the
//! // listener first when quitting, before anything else that takes time.
//! ```

use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Where `app` listens for its later starts in this room: one socket for each room, by its
/// socket's name. `None` when there is no folder of this user's own to put it in.
pub fn socket_path(app: &str) -> Option<PathBuf> {
    let dir = match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => private_dir(&std::env::temp_dir())?,
    };
    let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".into());
    let display = display.rsplit('/').next().unwrap_or("wayland").to_string();
    Some(dir.join(format!("{app}-{display}.sock")))
}

/// **A folder of this user's alone in `base`** (the system's temporary folder, shared by every
/// user), for a session with no runtime folder of its own -- a bare Linux session may set no
/// `XDG_RUNTIME_DIR`; Android and the Mac do. Made if it is not there, and then taken only if it
/// is a folder (not a link to one), this user's, and closed to everyone else: a socket put
/// straight into /tmp under a name anyone can guess could be another user's listening there,
/// told every start and keeping the application from running, and not removable in a sticky
/// folder. `None` when it is someone else's or open to others.
pub fn private_dir(base: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let uid = unsafe { libc::getuid() };
    let dir = base.join(format!("spatiand-{uid}"));
    let _ = std::fs::DirBuilder::new().mode(0o700).create(&dir);
    let meta = std::fs::symlink_metadata(&dir).ok()?;
    let own = meta.file_type().is_dir() && meta.uid() == uid && meta.mode() & 0o077 == 0;
    if !own {
        log::warn!("{} is not a folder of this user's alone: no socket is put there", dir.display());
    }
    own.then_some(dir)
}

/// What a start of an application in this room is.
pub enum Start {
    /// The application was running here, and has taken the window this start was for: the start
    /// has nothing more to do.
    HandedOver,
    /// This start is the application here. It hears the starts after it on the listener, if it
    /// could listen; if not, each start is a process of its own.
    Runs(Option<Listener>),
}

/// Start `app` in this room: if it is running, ask it for a window -- at `place`, if one is
/// given (a folder, a file: the application's to read) -- or else be it, listening for the
/// starts after this one.
pub fn start(app: &str, place: Option<&OsStr>) -> Start {
    match socket_path(app) {
        Some(path) => start_at(&path, place),
        None => Start::Runs(None),
    }
}

/// How many times a start asks before it runs itself: the one running may go without taking the
/// window, and the next asked is the start that took its place, or nobody.
const TRIES: usize = 3;

fn start_at(path: &Path, place: Option<&OsStr>) -> Start {
    for _ in 0..TRIES {
        let lock = Lock::take(path);
        match UnixStream::connect(path) {
            Ok(stream) => {
                let asked = ask(&stream, place);
                // Let go of before the answer is waited for: the one running may be going, and it
                // takes the lock to take its socket away.
                drop(lock);
                if asked && taken(stream) {
                    return Start::HandedOver;
                }
            }
            // Nobody listening: a socket a start that is gone left behind, or none. Taken away
            // and this start's put in its place, the lock held: another start at this moment
            // asks this one instead, and does not take it away in turn.
            Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused) => {
                let _ = std::fs::remove_file(path);
                return Start::Runs(Listener::bind_at(path));
            }
            Err(_) => return Start::Runs(None),
        }
    }
    Start::Runs(None)
}

/// What a start asks, sent whole: its side of the socket is shut after it, so that the one
/// running reads it to its end at once.
fn ask(mut stream: &UnixStream, place: Option<&OsStr>) -> bool {
    stream.write_all(&asking(place)).is_ok() && stream.shutdown(std::net::Shutdown::Write).is_ok()
}

/// What the one running answers once it has taken a window.
const TAKEN: &[u8] = b"taken";

/// How long a start waits for the answer: the one running hears it between its frames, but may
/// be busy.
const ANSWER_WAIT: Duration = Duration::from_secs(5);

/// Whether the one asked took the window. Closed without an answer, it went before it did (it
/// was quitting: its socket closed with the start's question unread), or it was an older build
/// that does not know `open` and so opened nothing. No answer in time and still open, it is
/// busy: it will open the window when it comes to it, and a second start would make it two.
fn taken(mut stream: UnixStream) -> bool {
    let _ = stream.set_read_timeout(Some(ANSWER_WAIT));
    let mut answer = Vec::new();
    let read = (&mut stream).take(64).read_to_end(&mut answer);
    match read {
        _ if answer.starts_with(TAKEN) => true,
        Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => true,
        _ => false,
    }
}

/// The lock that one start at a time holds while it asks the one running or takes the socket,
/// and the one going holds while it takes its socket away. A file beside the socket, never
/// removed (a lock on a file that another start has removed and made again would lock nothing);
/// let go of when it is closed, and not inherited by what the program starts.
struct Lock(#[allow(dead_code)] std::fs::File);

impl Lock {
    /// The longest a start waits for another to finish with the lock: past that it goes on
    /// without it, as starts did before there was one, rather than hang.
    const WAIT: Duration = Duration::from_secs(3);

    fn take(socket: &Path) -> Option<Lock> {
        let mut name = socket.as_os_str().to_owned();
        name.push(".lock");
        let file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(name).ok()?;
        let since = Instant::now();
        loop {
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                return Some(Lock(file));
            }
            let error = std::io::Error::last_os_error();
            let busy = error.kind() == std::io::ErrorKind::WouldBlock || error.kind() == std::io::ErrorKind::Interrupted;
            if !busy || since.elapsed() > Lock::WAIT {
                return None;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// Where the start that runs hears of the starts after it. The socket goes when it does -- if it
/// is still this one's.
pub struct Listener {
    /// Taken out as it goes, to be closed before its socket is taken away.
    listener: Option<UnixListener>,
    path: PathBuf,
    /// The socket as the file system knows it (its device, number and when it was made): what
    /// is taken away when this goes, and nothing that has taken its place since. The number
    /// alone is not enough: a socket taken away and another made at once may get the same one.
    file: Option<(u64, u64, i64, i64)>,
}

impl Listener {
    fn bind_at(path: &Path) -> Option<Listener> {
        let listener = UnixListener::bind(path).ok()?;
        let _ = listener.set_nonblocking(true);
        let file = identity(path);
        Some(Listener { listener: Some(listener), path: path.to_path_buf(), file })
    }

    /// What to watch ([`crate::App::watch`]) to be woken by a later start.
    pub fn fd(&self) -> RawFd {
        self.listener.as_ref().map_or(-1, |l| l.as_raw_fd())
    }

    /// The windows later starts have asked for since this was last asked, each with its place if
    /// it was given one. Each start is answered that its window is taken, and ends.
    pub fn asked(&self) -> Vec<Option<OsString>> {
        let Some(listener) = &self.listener else { return Vec::new() };
        let mut windows = Vec::new();
        while let Ok((mut stream, _)) = listener.accept() {
            let bytes = read_asking(&mut stream);
            if let Some(place) = asked(&bytes) {
                let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
                let _ = stream.write_all(TAKEN);
                windows.push(place);
            }
        }
        windows
    }
}

/// What a start asked, read to its end. Blocking first, for as long as a start takes to say it:
/// BSD's accept -- the Mac's -- gives the socket it makes the listener's O_NONBLOCK, and read at
/// once a question not yet come was read as nothing, and its window never opened.
fn read_asking(stream: &mut UnixStream) -> Vec<u8> {
    let mut bytes = Vec::new();
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = (&*stream).take(64 * 1024).read_to_end(&mut bytes);
    bytes
}

impl Drop for Listener {
    fn drop(&mut self) {
        // The lock first, then closed and taken away under it. A start asking again meanwhile
        // (one that asked and was not answered hears so through `taken`) waits for the lock, then
        // finds no socket and runs itself. Closed before the lock was had, a start could find
        // nobody listening, put its own socket in this one's place, and have it taken away here
        // as this one's -- which CI saw on 2026-12-17, the new socket having this one's number.
        let _lock = Lock::take(&self.path);
        drop(self.listener.take());
        let now = identity(&self.path);
        if now.is_some() && now == self.file {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// A socket's device, number and when it was made, to tell it from one made in its place.
fn identity(path: &Path) -> Option<(u64, u64, i64, i64)> {
    std::fs::symlink_metadata(path).ok().map(|m| (m.dev(), m.ino(), m.ctime(), m.ctime_nsec()))
}

/// What a start says to the one running: `open`, and the place to open its window at, if any,
/// after a space. The place's bytes go as they are but for `%` and what is not printable ASCII,
/// which go as `%XX` -- a name need not be UTF-8, and may end in a space. (Starts before the
/// answer said `window`, and an older build running would open the window and not answer, so a
/// start of this build would ask again: it says `open`, which such a build does not know.)
fn asking(place: Option<&OsStr>) -> Vec<u8> {
    let mut out = b"open".to_vec();
    if let Some(place) = place {
        out.push(b' ');
        for &b in place.as_bytes() {
            if b == b'%' || !b.is_ascii_graphic() {
                out.extend_from_slice(format!("%{b:02X}").as_bytes());
            } else {
                out.push(b);
            }
        }
    }
    out
}

/// What [`asking`] said -- or a start of an older build, `window` -- a window was asked for
/// (`None` if not), at this place, if any.
fn asked(bytes: &[u8]) -> Option<Option<OsString>> {
    let bytes = bytes.trim_ascii();
    let rest = bytes.strip_prefix(b"open").or_else(|| bytes.strip_prefix(b"window"))?;
    if !rest.is_empty() && !rest[0].is_ascii_whitespace() {
        return None;
    }
    let place = unescape(rest.trim_ascii());
    Some((!place.is_empty()).then(|| OsString::from_vec(place)))
}

/// `%XX` back to its byte.
fn unescape(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        // Two hex digits, read as bytes: slicing the text there could cut a character in two,
        // and from_str_radix would take a sign ("%+5").
        let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push(hi << 4 | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};

    /// A folder of its own for a test's socket, gone with it.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Scratch {
            // Short: a socket's path has room for 103 bytes on a Mac, whose temporary folder
            // takes 49 of them (/var/folders/../T/); with the longer name every start there ran
            // without listening (littleotter, 2026-12-09).
            let dir = std::env::temp_dir().join(format!("sai-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }

        fn socket(&self) -> PathBuf {
            self.0.join("app-wayland-test.sock")
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn runs(start: Start) -> Listener {
        match start {
            Start::Runs(Some(listener)) => listener,
            Start::Runs(None) => panic!("ran without listening"),
            Start::HandedOver => panic!("handed over"),
        }
    }

    /// What `listener` is asked until `count` windows have been, or a few seconds have gone.
    fn hear(listener: &Listener, count: usize) -> Vec<Option<OsString>> {
        let since = Instant::now();
        let mut all = Vec::new();
        while all.len() < count && since.elapsed() < Duration::from_secs(10) {
            all.extend(listener.asked());
            std::thread::sleep(Duration::from_millis(5));
        }
        all
    }

    #[test]
    fn a_folder_for_sockets_in_a_shared_one_is_this_user_s_alone() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = Scratch::new("private");
        let uid = unsafe { libc::getuid() };
        let dir = scratch.0.join(format!("spatiand-{uid}"));
        // Not there: made, closed to others.
        assert_eq!(private_dir(&scratch.0), Some(dir.clone()));
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        // There already, and as it should be: taken.
        assert_eq!(private_dir(&scratch.0), Some(dir.clone()));
        // Open to others: not taken.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(private_dir(&scratch.0), None);
        std::fs::remove_dir(&dir).unwrap();
        // A link to a folder of this user's own, put there by someone: not taken.
        let elsewhere = scratch.0.join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::fs::set_permissions(&elsewhere, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &dir).unwrap();
        assert_eq!(private_dir(&scratch.0), None);
        std::fs::remove_file(&dir).unwrap();
        // A file in its place: not taken.
        std::fs::write(&dir, b"").unwrap();
        assert_eq!(private_dir(&scratch.0), None);
    }

    /// From SpatiQuill, whose starts this was (its `asking_tests`).
    #[test]
    fn a_folder_asked_for_comes_as_its_own_bytes() {
        for folder in [&b"/tmp/caf\xe9"[..], b"/home/me/My Files ", b"/tmp/100%", b"/tmp/\xff\xfe", "/tmp/\u{65e5}\u{672c}".as_bytes()] {
            let place = OsString::from_vec(folder.to_vec());
            let said = asking(Some(&place));
            assert!(said.is_ascii());
            assert_eq!(asked(&said), Some(Some(place)));
        }
        assert_eq!(asked(&asking(None)), Some(None));
        // A start of an older build.
        assert_eq!(asked(b"window /plain/old"), Some(Some(OsString::from("/plain/old"))));
        assert_eq!(asked(b"window"), Some(None));
        // SpatiShelf's places: a remote's folder as remote:folder.
        assert_eq!(asked(&asking(Some(OsStr::new("drive:Photos/2024")))), Some(Some(OsString::from("drive:Photos/2024"))));
        assert_eq!(asked(b"nothing"), None);
        assert_eq!(asked(b"opener /x"), None);
    }

    #[test]
    fn a_later_start_hands_its_window_to_the_one_listening() {
        let scratch = Scratch::new("later");
        let path = scratch.socket();
        // Nothing listening: this start runs.
        let listener = runs(start_at(&path, None));
        assert!(listener.asked().is_empty());
        // Each later start waits for the one running to take its window.
        let later = |place: Option<&'static str>| {
            let path = path.clone();
            std::thread::spawn(move || matches!(start_at(&path, place.map(OsStr::new)), Start::HandedOver))
        };
        let first = later(Some("/home/me/caf\u{e9}"));
        assert_eq!(hear(&listener, 1), [Some(OsString::from("/home/me/caf\u{e9}"))]);
        assert!(first.join().unwrap(), "handed over once taken");
        let second = later(None);
        assert_eq!(hear(&listener, 1), [None]);
        assert!(second.join().unwrap());
        assert!(listener.asked().is_empty(), "each asked for once");
        // Gone, it takes its socket with it, and the next start runs.
        drop(listener);
        assert!(!path.exists());
        let next = runs(start_at(&path, None));
        drop(next);
    }

    /// SpatiShelf's "Open in SpatiQuill" on three folders starts three SpatiQuills in a loop:
    /// starts at the same moment each took the socket away from the one before it, and ran as
    /// processes of their own. Now one runs and the others hand their windows to it.
    #[test]
    fn starts_at_the_same_moment_make_one_that_runs() {
        let scratch = Scratch::new("together");
        let path = scratch.socket();
        let count = 8;
        let together = Arc::new(Barrier::new(count));
        let starts: Vec<_> = (0..count)
            .map(|n| {
                let (path, together) = (path.clone(), together.clone());
                std::thread::spawn(move || {
                    let place = OsString::from(format!("/folder/{n}"));
                    together.wait();
                    match start_at(&path, Some(&place)) {
                        Start::HandedOver => None,
                        Start::Runs(listener) => {
                            let listener = listener.expect("listening");
                            let heard = hear(&listener, count - 1);
                            Some((listener, heard))
                        }
                    }
                })
            })
            .collect();
        let ran: Vec<_> = starts.into_iter().filter_map(|s| s.join().unwrap()).collect();
        assert_eq!(ran.len(), 1, "one start runs; the others hand over to it");
        let (listener, heard) = &ran[0];
        assert_eq!(heard.len(), count - 1, "every other start's window comes to it");
        // Its socket is the one at the path.
        let later = {
            let path = path.clone();
            std::thread::spawn(move || matches!(start_at(&path, None), Start::HandedOver))
        };
        assert_eq!(hear(listener, 1), [None]);
        assert!(later.join().unwrap());
    }

    /// A start's socket put where another's was (as two starts at once could) is not taken away
    /// when the other goes.
    #[test]
    fn a_listener_takes_away_only_its_own_socket() {
        let scratch = Scratch::new("own");
        let path = scratch.socket();
        let old = runs(start_at(&path, None));
        std::fs::remove_file(&path).unwrap();
        let new = runs(start_at(&path, None));
        drop(old);
        assert!(path.exists(), "the socket in its place stays");
        let later = {
            let path = path.clone();
            std::thread::spawn(move || matches!(start_at(&path, Some(OsStr::new("/x"))), Start::HandedOver))
        };
        assert_eq!(hear(&new, 1), [Some(OsString::from("/x"))]);
        assert!(later.join().unwrap());
    }

    /// The one running quits with a start's question unread: the start is not handed over to
    /// nobody -- it asks again, finds no one, and runs itself.
    #[test]
    fn a_start_asking_one_that_goes_without_answering_runs_itself() {
        let scratch = Scratch::new("going");
        let path = scratch.socket();
        let going = runs(start_at(&path, None));
        let start = {
            let path = path.clone();
            std::thread::spawn(move || start_at(&path, Some(OsStr::new("/late"))))
        };
        // Asked, and never heard.
        std::thread::sleep(Duration::from_millis(300));
        drop(going);
        let started = Instant::now();
        let listener = runs(start.join().unwrap());
        assert!(started.elapsed() < Duration::from_secs(2), "told at once, not after waiting");
        assert!(path.exists());
        drop(listener);
    }

    /// A question read from a socket that does not wait (as BSD's accept makes it), asked a
    /// moment after it was taken: read whole, not as nothing.
    #[test]
    fn a_question_still_coming_is_waited_for() {
        let (mut theirs, mut ours) = UnixStream::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            theirs.write_all(b"open /slow").unwrap();
            theirs.shutdown(std::net::Shutdown::Write).unwrap();
            theirs
        });
        assert_eq!(asked(&read_asking(&mut ours)), Some(Some(OsString::from("/slow"))));
        drop(writer.join().unwrap());
    }
}
