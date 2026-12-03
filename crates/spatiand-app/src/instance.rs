//! One process for all of an application's windows in a room.
//!
//! SpatiQuill and SpatiShelf hold every window they open in one process, so that a tab -- a
//! process of its own, with everything it holds -- can be dragged from one of their windows to
//! another. Starting such an application again while it runs opens a window in the one running:
//! the new start asks it to ([`hand_over`]) and ends, and the one running hears it
//! ([`Listener::asked`]) and opens the window. One socket for each room, named after the room's
//! own, in the runtime folder.
//!
//! ```no_run
//! # use spatiand_app::instance;
//! # let place: Option<&std::ffi::OsStr> = None;
//! if instance::hand_over("spatiquill", place) {
//!     return; // the one running opens the window
//! }
//! let listener = instance::Listener::bind("spatiquill");
//! // ... watch `listener.fd()`, and open a window for each of `listener.asked()`.
//! ```

use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Where `app` listens for its later starts in this room: one socket for each room, by its
/// socket's name.
pub fn socket_path(app: &str) -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".into());
    let display = display.rsplit('/').next().unwrap_or("wayland").to_string();
    dir.join(format!("{app}-{display}.sock"))
}

/// Ask `app`, if it is running in this room, for a window: at `place`, if one is given (a
/// folder, a file -- the application's to read). Whether it was running and was asked; if so,
/// the start that asked has nothing more to do.
pub fn hand_over(app: &str, place: Option<&OsStr>) -> bool {
    hand_over_at(&socket_path(app), place)
}

fn hand_over_at(path: &Path, place: Option<&OsStr>) -> bool {
    match UnixStream::connect(path) {
        Ok(mut stream) => stream.write_all(&asking(place)).is_ok(),
        Err(_) => false,
    }
}

/// Where the start that runs hears of the starts after it. The socket goes when it does.
pub struct Listener {
    listener: UnixListener,
    path: PathBuf,
}

impl Listener {
    /// Listen for `app`'s later starts in this room, in place of a socket a start that is gone
    /// left behind. `None` if it cannot be: each start is then a process of its own.
    pub fn bind(app: &str) -> Option<Listener> {
        Listener::at(socket_path(app))
    }

    fn at(path: PathBuf) -> Option<Listener> {
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).ok()?;
        let _ = listener.set_nonblocking(true);
        Some(Listener { listener, path })
    }

    /// What to watch ([`crate::App::watch`]) to be woken by a later start.
    pub fn fd(&self) -> RawFd {
        self.listener.as_raw_fd()
    }

    /// The windows later starts have asked for since this was last asked, each with its
    /// place if it was given one.
    pub fn asked(&self) -> Vec<Option<OsString>> {
        let mut windows = Vec::new();
        while let Ok((mut stream, _)) = self.listener.accept() {
            let mut bytes = Vec::new();
            let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
            let _ = stream.read_to_end(&mut bytes);
            if let Some(place) = asked(&bytes) {
                windows.push(place);
            }
        }
        windows
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// What a start says to the one running: `window`, and the place to open it at, if any, after a
/// space. The place's bytes go as they are but for `%` and what is not printable ASCII, which go
/// as `%XX` -- a name need not be UTF-8, and may end in a space.
fn asking(place: Option<&OsStr>) -> Vec<u8> {
    let mut out = b"window".to_vec();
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

/// What [`asking`] said: a window was asked for (`None` if not), at this place, if any.
fn asked(bytes: &[u8]) -> Option<Option<OsString>> {
    let rest = bytes.trim_ascii().strip_prefix(b"window")?;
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
        assert_eq!(asked(b"window /plain/old"), Some(Some(OsString::from("/plain/old"))));
        // SpatiShelf's places: a remote's folder as remote:folder.
        assert_eq!(asked(&asking(Some(OsStr::new("drive:Photos/2024")))), Some(Some(OsString::from("drive:Photos/2024"))));
        assert_eq!(asked(b"nothing"), None);
    }

    #[test]
    fn a_later_start_hands_its_window_to_the_one_listening() {
        let dir = std::env::temp_dir().join(format!("spatiand-app-instance-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app-wayland-test.sock");
        // Nothing listening: a start of its own.
        assert!(!hand_over_at(&path, None));
        let listener = Listener::at(path.clone()).expect("a socket to listen on");
        assert!(listener.asked().is_empty());
        assert!(hand_over_at(&path, Some(OsStr::new("/home/me/caf\u{e9}"))));
        assert!(hand_over_at(&path, None));
        assert_eq!(listener.asked(), [Some(OsString::from("/home/me/caf\u{e9}")), None]);
        assert!(listener.asked().is_empty(), "each asked for once");
        // Gone, it takes its socket with it.
        drop(listener);
        assert!(!path.exists());
        assert!(!hand_over_at(&path, None));
        let _ = std::fs::remove_dir(&dir);
    }
}
