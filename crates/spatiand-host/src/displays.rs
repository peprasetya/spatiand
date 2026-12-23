//! **The display servers that this user has here**: what no desktop is without, whatever is said of it.
//!
//! logind calls a login what it said of itself as it began. Whoever logs in on a terminal and starts a
//! desktop there has a text login all along: `startx`, and a compositor that has its seat from `seatd` (seen
//! of Debian 13 with openbox, and with sway, on 2026-12-23). Such a desktop tells the user manager its
//! display, and the user manager tells nobody. But its applications have to find that display, and so it has a
//! socket in one of two folders: `/tmp/.X11-unix` for X11, the runtime folder for Wayland. Of what is made
//! there the system tells ([`Displays::told`]); and of the end of the process that answers there, which may
//! leave its socket behind ([`Server::ends`]).
//!
//! **A desktop's is one that answers, that this user started, and whose applications ask on this host's
//! session bus** ([`Whose`]). So these are none:
//!
//! * a socket that a server left behind as it was killed: nobody listens there, nor ever will;
//! * another user's, or the system's: the login screen's, which has `:0` again as soon as a desktop has left
//!   it. (A desktop whose X server the system started is known by its login: logind has that as x11);
//! * a Spatiand host's own, and one that an application of a host's has made (a game's, in `gamescope`);
//! * one that says it has another session bus, or another runtime folder: under `dbus-run-session`, or in a
//!   test that is sealed off. Nobody there asks this host for anything.
//!
//! **What cannot be told counts as a desktop's**: to be out of the way of one that is not there costs a link
//! that opens nowhere; to be in the way of one that is costs it its file choosers. And so does a display that
//! nobody may be looking at (Xvfb, a VNC server's): that cannot be told either.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io::ErrorKind::{ConnectionRefused, NotFound, PermissionDenied, TimedOut};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, TcpStream};
use std::os::fd::{OwnedFd, RawFd};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::bus::{connect_at_once, Folders};
use crate::closing;
use crate::notifications::{self, Target};
use crate::whose;

/// Where the X servers of a computer have their sockets.
const X11: &str = "/tmp/.X11-unix";

/// The program of a Spatiand host.
const HOST: &str = "spatiand-host";

/// A server makes its socket and listens on it next, of which nothing tells. So that is waited for: this long,
/// where the socket is not older than that.
const BEING_MADE: Duration = Duration::from_millis(50);
const JUST_MADE: Duration = Duration::from_secs(1);

/// From this age on a socket on which nobody listens is known to be a dead one, and is not tried again.
const SETTLED: Duration = Duration::from_secs(10);

/// How long is waited for what a server was started with. One that does not let that be read cannot be told.
const PATIENCE: Duration = Duration::from_millis(100);

/// Whose a display is, as far as this host is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Whose {
    /// Nobody's: nobody listens there.
    Nobodys,
    /// Another user's, or a Spatiand host's.
    Others,
    /// This user's, for applications that ask on another session bus.
    Elsewhere,
    /// This user's, and here.
    Desktops,
}

/// Who answers at a display's socket.
#[derive(Debug, Clone)]
pub struct Server {
    pub whose: Whose,
    pub at: PathBuf,
    /// The process that listens there, if it can be told: its number, and its name.
    pub process: Option<(i32, String)>,
    /// When it began (`whose::began`).
    pub began: Option<u64>,
    /// That process: this has something to be read as soon as it has ended.
    pub ends: Option<Arc<OwnedFd>>,
    /// Whether this is so for as long as that process is there, or for good where there is none.
    stays: bool,
}

impl Server {
    fn new(whose: Whose, at: &Path) -> Server {
        Server { whose, at: at.into(), process: None, began: None, ends: None, stays: false }
    }

    /// Whether what was found of it is still so, without looking again.
    fn is_so(&self) -> bool {
        self.stays && self.ends.as_ref().is_none_or(|process| !whose::has_ended(process))
    }
}

/// Which file it is, by where it is and its number there; and that nobody has made another since that has the
/// same: when it was changed last.
type Inode = (u64, u64);
type File = (Inode, i64, i64);

pub struct Displays {
    /// The runtime folder, where Wayland's are, and X11's.
    folders: [Option<PathBuf>; 2],
    /// The process of this host.
    host: i32,
    /// Its session bus, and its runtime folder.
    bus: Vec<Target>,
    runtime: Option<PathBuf>,
    watched: Option<Watched>,
    /// What was found of each socket that is there.
    known: HashMap<PathBuf, (File, Server)>,
    /// That nothing tells of them has been said.
    said: bool,
}

struct Watched {
    folders: Folders,
    /// Which folder each number is of, and which that was at the time. (Of the end of one that is removed with
    /// a socket in it the system does not tell before that is closed.)
    of: Vec<(i32, PathBuf, Option<Inode>)>,
    /// Of a folder that is not there: the one that it would be in, and its name.
    awaited: Vec<(i32, OsString)>,
}

impl Displays {
    /// This computer's.
    pub fn here() -> Displays {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
        Displays::of([runtime.clone(), Some(X11.into())], std::process::id() as i32, notifications::session_bus(), runtime)
    }

    /// Nowhere at all.
    #[cfg(test)]
    pub fn none() -> Displays {
        Displays::of([None, None], -1, Vec::new(), None)
    }

    /// In these folders, for a host that is this process and has this session bus and this runtime folder.
    pub fn of(folders: [Option<PathBuf>; 2], host: i32, bus: Vec<Target>, runtime: Option<PathBuf>) -> Displays {
        Displays { folders, host, bus, runtime, watched: None, known: HashMap::new(), said: false }
    }

    /// What tells of them, for whoever sleeps to be woken by.
    pub fn fd(&self) -> Option<RawFd> {
        self.watched.as_ref().map(|watched| watched.folders.fd())
    }

    /// Whether that has told of a display that is new, or of a desktop's that is not there any more. Whatever
    /// else happens in those folders, which are everybody's, is passed over.
    pub fn told(&mut self) -> bool {
        let Some(watched) = &self.watched else { return false };
        let (mut anew, mut touched) = (false, Vec::new());
        watched.folders.each(|folder, what, name| {
            anew |= what & Folders::LOST_SIGHT != 0 || watched.awaited.iter().any(|(its, awaited)| *its == folder && awaited == name);
            let of = watched.of.iter().find(|(its, ..)| *its == folder).map(|(_, folder, _)| folder);
            touched.extend(of.filter(|_| is_a_displays(name)).map(|folder| folder.join(name)));
        });
        if anew {
            // The next look watches anew, before it looks.
            self.watched = None;
        }
        anew || touched.iter().any(|at| match (file_at(at), self.known.get(at)) {
            (Some(is), known) => known.is_none_or(|(was, _)| *was != is),
            (None, Some((_, server))) => [Whose::Elsewhere, Whose::Desktops].contains(&server.whose),
            (None, None) => false,
        })
    }

    /// Have the system tell of both folders from now on.
    fn watch(&mut self) {
        let still = |watched: &Watched| watched.of.iter().all(|(_, folder, was)| inode_at(folder) == *was);
        if self.folders.iter().all(Option::is_none) || self.watched.as_ref().is_some_and(still) {
            return;
        }
        let watch = |folders: Folders| {
            let mut watched = Watched { folders, of: Vec::new(), awaited: Vec::new() };
            for folder in self.folders.iter().flatten() {
                let into = libc::IN_CREATE | libc::IN_MOVED_TO;
                // Twice: one that is not there may be made before the folder it is in is watched for that.
                for _ in 0..2 {
                    let is = inode_at(folder);
                    if let Some(number) = watched.folders.watch(folder, into | libc::IN_DELETE | libc::IN_MOVED_FROM) {
                        watched.of.push((number, folder.clone(), is));
                        break;
                    }
                    let (Some(parent), Some(name)) = (folder.parent(), folder.file_name()) else { break };
                    watched.awaited.extend(watched.folders.watch(parent, into).map(|number| (number, name.to_os_string())));
                }
            }
            watched
        };
        self.watched = Folders::new()
            .map(watch)
            .map_err(|e| {
                if !std::mem::replace(&mut self.said, true) {
                    log::warn!("a desktop's display that is new will not be told of here ({e}): it is only looked for as something else happens");
                }
            })
            .ok();
    }

    /// **A display that is a desktop's**, if there is one now.
    pub fn open(&mut self) -> Option<Server> {
        // Before it is looked, so that nothing falls between the two.
        self.watch();
        self.known.retain(|at, (file, _)| file_at(at) == Some(*file));
        // Wayland's before X11's: a desktop that has both may only start its X server for whoever connects.
        for folder in self.folders.clone().into_iter().flatten() {
            for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                if is_a_displays(&entry.file_name()) {
                    let server = self.at(&entry.path()).filter(|server| server.whose == Whose::Desktops);
                    if server.is_some() {
                        return server;
                    }
                }
            }
        }
        None
    }

    /// **The displays that an environment names and that are there**: which variable names it, and who answers
    /// there -- `None` for one of another computer's, of which that cannot be told.
    pub fn named_by(&mut self, value_of: &dyn Fn(&str) -> Option<String>) -> Vec<(&'static str, Option<Server>)> {
        let mut named = Vec::new();
        if let Some(name) = value_of("WAYLAND_DISPLAY").filter(|name| !name.is_empty()) {
            let runtime = value_of("XDG_RUNTIME_DIR").map(PathBuf::from).or_else(|| self.runtime.clone()).unwrap_or_default();
            // (A whole path stays what it is.) It may be a link to another's socket.
            let at = runtime.join(name).canonicalize().ok();
            named.extend(at.and_then(|at| self.at(&at)).map(|server| ("WAYLAND_DISPLAY", Some(server))));
        }
        let folder = self.folders[1].clone().unwrap_or_default();
        named.extend(match value_of("DISPLAY").as_deref().and_then(x_display) {
            Some(XDisplay::Here(number)) => {
                let at = folder.join(format!("X{number}"));
                Some(self.at(&at).unwrap_or_else(|| self.without_a_file(&at))).map(Some)
            }
            Some(XDisplay::Forwarded(port)) => answers_here(port).then_some(None),
            Some(XDisplay::Far) => Some(None),
            None => None,
        }.map(|server| ("DISPLAY", server)));
        named.retain(|(_, server)| server.as_ref().is_none_or(|server| server.whose != Whose::Nobodys));
        named
    }

    /// Who answers at this socket, if there is one that this user or the system has made.
    fn at(&mut self, at: &Path) -> Option<Server> {
        let file = file_at(at)?;
        if let Some((_, known)) = self.known.get(at).filter(|(was, known)| *was == file && known.is_so()) {
            return Some(known.clone());
        }
        let has_ended = |server: &Server| server.ends.as_ref().is_some_and(|process| whose::has_ended(process));
        let made = UNIX_EPOCH + Duration::new(file.1.max(0) as u64, file.2 as u32);
        let asked = |here: &Displays| here.asked(&Target::Path(at.into()), at, SystemTime::now().duration_since(made).unwrap_or_default());
        let mut server = asked(self);
        if has_ended(&server) {
            // Just now. The socket may have gone with it, or be another's too, of whose end nothing tells.
            server = asked(self);
            server.ends = server.ends.filter(|process| !whose::has_ended(process));
            server.stays &= server.process.is_none() || server.ends.is_some();
        }
        self.known.insert(at.into(), (file, server.clone()));
        Some(server)
    }

    /// The same of an X server whose socket somebody has removed. It has one more, of the same name and with no
    /// file to it, and applications try that one first.
    fn without_a_file(&self, at: &Path) -> Server {
        let name = at.as_os_str().as_encoded_bytes().to_vec();
        self.asked(&Target::Abstract(name), &Path::new("@").join(at.strip_prefix("/").unwrap_or(at)), SETTLED)
    }

    /// Who answers there, found by connecting to it. `at` is what the kernel's table calls it, `age` how long
    /// it has been there.
    fn asked(&self, to: &Target, at: &Path, age: Duration) -> Server {
        let until = Instant::now() + BEING_MADE;
        let stream = loop {
            match connect_at_once(to) {
                Ok(stream) => break stream,
                Err(e) if e.kind() == ConnectionRefused => {
                    if age < JUST_MADE && Instant::now() < until {
                        std::thread::sleep(Duration::from_millis(1));
                    } else if is_bound(at) {
                        // Somebody has it, and may listen yet.
                        return Server::new(Whose::Desktops, at);
                    } else {
                        return Server { stays: age >= SETTLED, ..Server::new(Whose::Nobodys, at) };
                    }
                }
                Err(e) if e.kind() == NotFound => return Server::new(Whose::Nobodys, at),
                // Nor could an application of this user's.
                Err(e) if e.kind() == PermissionDenied => return Server::new(Whose::Others, at),
                // As many wait to be let in as may.
                Err(_) => return Server::new(Whose::Desktops, at),
            }
        };
        let peer = whose::peer(&stream);
        // And not closed here: whoever is there may have sent something that takes long to close.
        closing::later(stream.into());
        let Some((pid, user)) = peer else { return Server::new(Whose::Desktops, at) };
        // Before anything is asked of it by its number.
        let ends = whose::descriptor_of(pid).ok().map(Arc::new);
        // SAFETY: getuid cannot fail and touches no memory.
        let me = unsafe { libc::getuid() };
        let of = |file: &str| std::fs::read_to_string(format!("/proc/{pid}/{file}")).unwrap_or_default();
        let name = of("comm").trim_end().to_string();
        // Who started it: an X server may have the system's rights and be a person's all the same.
        let whose = if user != me && started_by(&of("status")) != Some(me) {
            Whose::Others
        } else if pid <= 0 {
            Whose::Desktops
        } else if name == HOST || whose::is_of_a_host(pid, self.host) {
            Whose::Others
        } else if self.is_elsewhere(pid) {
            Whose::Elsewhere
        } else {
            Whose::Desktops
        };
        Server { whose, at: at.into(), process: (pid > 0).then_some((pid, name)), began: whose::began(pid), stays: ends.is_some(), ends }
    }

    /// Whether a server's applications ask on another session bus than this host's, by what it was started
    /// with: theirs is what it had, or what is in its runtime folder.
    fn is_elsewhere(&self, pid: i32) -> bool {
        let (address, runtime) = ("DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR");
        let Some(said) = whose::started_with(pid, &[address, runtime], Instant::now() + PATIENCE) else { return false };
        let (address, runtime) = (said.get(address).map(String::as_str), said.get(runtime).map(String::as_str));
        if let (Some(theirs), Some(ours)) = (runtime, &self.runtime) {
            if !is_same(Path::new(theirs), ours) {
                return true;
            }
        }
        let theirs = notifications::targets(address, runtime);
        let ours = |theirs: &Target| {
            self.bus.iter().any(|ours| match (theirs, ours) {
                (Target::Path(theirs), Target::Path(ours)) => is_same(theirs, ours),
                (Target::Abstract(theirs), Target::Abstract(ours)) => theirs == ours,
                _ => false,
            })
        };
        !theirs.is_empty() && !self.bus.is_empty() && !theirs.iter().any(ours)
    }
}

/// Whether a name in either folder is of a display's socket: `X0`, `wayland-1`. (`wayland-1.lock`, beside it,
/// is none.)
fn is_a_displays(name: &OsStr) -> bool {
    let Some(name) = name.to_str() else { return false };
    let is_a_number = |number: &str| (1..=5).contains(&number.len()) && number.bytes().all(|b| b.is_ascii_digit());
    name.strip_prefix('X').is_some_and(is_a_number) || (name.starts_with("wayland-") && !name.ends_with(".lock"))
}

/// The socket at this place, if this user or the system has made one there. Everybody may put things into
/// X11's folder, and a link there is followed nowhere.
fn file_at(at: &Path) -> Option<File> {
    let is = std::fs::symlink_metadata(at).ok()?;
    // SAFETY: getuid cannot fail and touches no memory.
    let me = unsafe { libc::getuid() };
    (is.file_type().is_socket() && [0, me].contains(&is.uid())).then(|| ((is.dev(), is.ino()), is.ctime(), is.ctime_nsec()))
}

fn inode_at(at: &Path) -> Option<Inode> {
    std::fs::metadata(at).map(|is| (is.dev(), is.ino())).ok()
}

fn is_same(one: &Path, other: &Path) -> bool {
    one == other || inode_at(one).is_some_and(|one| inode_at(other) == Some(one))
}

/// Whether somebody has a socket of this name, listening or not: of the kernel's table, its last column.
fn is_bound(at: &Path) -> bool {
    let table = std::fs::read("/proc/net/unix").unwrap_or_default();
    let name = [b" ", at.as_os_str().as_encoded_bytes()].concat();
    table.split(|b| *b == b'\n').any(|line| line.ends_with(&name))
}

/// The user who started a process, whatever rights it has: the first number after `Uid:` in its
/// `/proc/<pid>/status`.
fn started_by(status: &str) -> Option<u32> {
    status.lines().find_map(|line| line.strip_prefix("Uid:"))?.split_whitespace().next()?.parse().ok()
}

/// What `DISPLAY` names.
#[derive(Debug, PartialEq, Eq)]
enum XDisplay {
    /// One of this computer's, by its number.
    Here(u16),
    /// One that comes to a port of this computer's loopback: `ssh -X`.
    Forwarded(u16),
    /// Another computer's.
    Far,
}

/// `[protocol/][host]:number[.screen]`.
fn x_display(name: &str) -> Option<XDisplay> {
    let (host, number) = name.rsplit_once(':')?;
    let number: u16 = number.split('.').next()?.parse().ok()?;
    Some(match host.rsplit('/').next().unwrap_or_default() {
        "" | "unix" => XDisplay::Here(number),
        "localhost" | "127.0.0.1" | "[::1]" | "::1" => XDisplay::Forwarded(number.checked_add(6000)?),
        _ => XDisplay::Far,
    })
}

/// Whether anybody listens on a port of this computer's loopback, which is known at once.
fn answers_here(port: u16) -> bool {
    [IpAddr::from(Ipv4Addr::LOCALHOST), Ipv6Addr::LOCALHOST.into()].into_iter().any(|at| match TcpStream::connect_timeout(&(at, port).into(), BEING_MADE) {
        Ok(_) => true,
        // Whoever takes that long is somebody. Else there is nobody, or no such address here.
        Err(e) => e.kind() == TimedOut,
    })
}

/// A display server for the tests.
#[cfg(test)]
pub mod played {
    use super::*;
    use std::process::{Child, Command, Stdio};

    /// A display server that is another process: this program again, as nothing but `tests::serves`.
    pub struct Serving(Child);

    impl Serving {
        /// Started with these variables, beside this program's own but for the two that say which bus.
        pub fn at(at: &Path, with: &[(&str, &str)]) -> Serving {
            let mut command = Command::new(std::env::current_exe().unwrap());
            command.args(["--exact", "displays::tests::serves", "--ignored"]).stdin(Stdio::piped()).stdout(Stdio::null());
            for unsaid in ["DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR", whose::KEY] {
                command.env_remove(unsaid);
            }
            let serving = Serving(command.env("SERVES_AT", at).envs(with.iter().copied()).spawn().unwrap());
            until(|| connect_at_once(&Target::Path(at.into())).is_ok());
            serving
        }

        pub fn pid(&self) -> i32 {
            self.0.id() as i32
        }

        /// Its socket stays where it is.
        pub fn is_killed(&mut self) {
            self.0.kill().unwrap();
            self.0.wait().unwrap();
        }
    }

    impl Drop for Serving {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    pub fn until(is: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !is() {
            assert!(Instant::now() < end, "it never came");
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::played::{until, Serving};
    use super::*;
    use crate::bus::played::{hands_over, Place, Starting};
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr, UnixListener};

    #[test]
    #[ignore = "started by the tests below, as a display server"]
    fn serves() {
        let Some(at) = std::env::var_os("SERVES_AT") else { return };
        let _listens = UnixListener::bind(at).unwrap();
        // For as long as whoever started it is there.
        let _ = std::io::stdin().read_to_end(&mut Vec::new());
    }

    /// Closed, also by a program that another test starts: that has a copy of all that is open here, until it
    /// becomes that program.
    fn closed(listens: UnixListener, at: &Path) {
        drop(listens);
        until(|| !is_bound(at));
    }

    /// A computer with these two folders, whose host is some other process.
    struct Computer(Place, Displays);

    impl Computer {
        /// That host has the session bus and the runtime folder of this process.
        fn new(name: &str) -> Computer {
            Computer::with(name, notifications::session_bus(), std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from))
        }

        fn with(name: &str, bus: Vec<Target>, runtime: Option<PathBuf>) -> Computer {
            let place = Place::new(name);
            let folders = ["run", "x"].map(|folder| place.0.join(folder));
            for folder in &folders {
                std::fs::create_dir_all(folder).unwrap();
            }
            Computer(place, Displays::of(folders.map(Some), -1, bus, runtime))
        }

        fn wayland(&self) -> PathBuf {
            self.0 .0.join("run").join("wayland-0")
        }

        fn x(&self) -> PathBuf {
            self.0 .0.join("x").join("X0")
        }

        /// Where a desktop's display is found.
        fn finds(&mut self) -> Option<PathBuf> {
            self.1.open().map(|server| server.at)
        }

        fn named(&mut self, environment: &[(&str, &str)]) -> Vec<(&'static str, Option<Whose>)> {
            let value_of = |name: &str| environment.iter().find(|(key, _)| *key == name).map(|(_, value)| value.to_string());
            self.1.named_by(&value_of).into_iter().map(|(variable, server)| (variable, server.map(|server| server.whose))).collect()
        }
    }

    #[test]
    fn a_display_is_a_desktops_for_as_long_as_somebody_answers_there() {
        let mut here = Computer::new("answers");
        assert!(here.finds().is_none() && !here.1.told());
        // What is no socket, and what is no display's.
        std::fs::write(here.wayland(), "").unwrap();
        std::fs::write(here.wayland().with_extension("lock"), "").unwrap();
        let _another = UnixListener::bind(here.wayland().with_file_name("bus")).unwrap();
        assert!(here.finds().is_none());
        assert!(!here.1.told(), "of what is no display's");
        std::fs::remove_file(here.wayland()).unwrap();

        // Made, and not listened on yet: somebody has it.
        let starting = Starting::new(&here.x());
        assert!(here.1.told());
        assert_eq!(here.finds(), Some(here.x()));
        let listens = starting.listens();
        let server = here.1.open().unwrap();
        assert_eq!((server.at, server.process.map(|(pid, _)| pid)), (here.x(), Some(std::process::id() as i32)));
        // Nobody, any more. It is the same socket, and nobody ever will.
        closed(listens, &here.x());
        here.1.known.clear();
        assert!(here.finds().is_none() && here.x().exists());

        // In another process, which is killed: what it had is told of by its end alone.
        let mut serving = Serving::at(&here.wayland(), &[]);
        assert!(here.1.told());
        let server = here.1.open().unwrap();
        let (pid, _) = server.process.clone().unwrap();
        assert_eq!((server.whose, &server.at, pid), (Whose::Desktops, &here.wayland(), serving.pid()));
        assert_eq!(server.began, whose::began(pid));
        let ends = server.ends.unwrap();
        // Nobody is asked again meanwhile.
        assert!(!whose::has_ended(&ends) && here.1.known[&here.wayland()].1.is_so());
        assert_eq!(here.finds(), Some(here.wayland()));
        serving.is_killed();
        assert!(whose::has_ended(&ends) && !here.1.told());
        assert!(here.finds().is_none() && here.wayland().exists());

        // Its socket goes, which is no news, as nobody was there; and another's, of whom it is.
        std::fs::remove_file(here.wayland()).unwrap();
        assert!(!here.1.told());
        let serving = Serving::at(&here.wayland(), &[]);
        assert!(here.1.told() && here.finds().is_some());
        std::fs::remove_file(here.wayland()).unwrap();
        assert!(here.1.told() && here.finds().is_none());
        drop(serving);
        assert!(here.1.known.len() == 1, "what is gone is forgotten");
    }

    #[test]
    fn whoever_answers_at_a_display_holds_nobody_with_what_they_hand_over() {
        let _apart = closing::played::apart();
        let mut here = Computer::new("hands-over");
        let listens = UnixListener::bind(here.x()).unwrap();
        let (socket, _other) = closing::played::lingers(1);
        // Whoever closes the connection last ends that too, unread as it is. (If it is not too late to send it.)
        let serves = std::thread::spawn(move || {
            let (stream, _) = listens.accept().unwrap();
            let _ = hands_over(&stream, b"?", &[socket.as_raw_fd()]);
            drop(socket);
            listens
        });
        let began = Instant::now();
        assert_eq!(here.finds(), Some(here.x()));
        assert!(began.elapsed() < Duration::from_millis(500), "{:?}", began.elapsed());
        serves.join().unwrap();
    }

    #[test]
    fn whose_a_display_is_goes_by_who_serves_it() {
        let key = "0123456789abcdef0123456789abcdef";
        let computer = || Computer::with("whose", vec![Target::Path("/a/bus".into())], Some("/".into()));
        let ours = [("DBUS_SESSION_BUS_ADDRESS", "unix:path=/a/bus,guid=7"), ("XDG_RUNTIME_DIR", "/")];
        for (with, is) in [
            (&ours[..], Whose::Desktops),
            // What it does not say cannot be told.
            (&ours[..1], Whose::Desktops),
            (&[], Whose::Desktops),
            // Its applications ask elsewhere.
            (&[("DBUS_SESSION_BUS_ADDRESS", "unix:path=/another/bus"), ours[1]], Whose::Elsewhere),
            (&[("DBUS_SESSION_BUS_ADDRESS", "unix:abstract=/a/bus")], Whose::Elsewhere),
            (&[ours[0], ("XDG_RUNTIME_DIR", "/usr")], Whose::Elsewhere),
            (&[("XDG_RUNTIME_DIR", "/")], Whose::Elsewhere),
            // An application of a host's, whichever.
            (&[ours[0], ours[1], (whose::KEY, key)], Whose::Others),
        ] {
            let mut here = computer();
            let _serving = Serving::at(&here.x(), with);
            assert_eq!(here.finds().is_some(), is == Whose::Desktops, "{with:?}");
            assert_eq!(here.1.known[&here.x()].1.whose, is, "{with:?}");
            // Named, it is found all the same.
            assert_eq!(here.named(&[("DISPLAY", ":0")]), [("DISPLAY", Some(is))]);
        }
        // This host itself, and what it has started.
        for host in [None, Some(std::process::id() as i32)] {
            let mut here = computer();
            let serving = Serving::at(&here.x(), &ours);
            here.1.host = host.unwrap_or(serving.pid());
            assert!(here.finds().is_none());
            assert_eq!(here.1.known[&here.x()].1.whose, Whose::Others);
        }
    }

    #[test]
    fn a_folder_that_is_not_there_is_waited_for() {
        let mut here = Computer::new("waited-for");
        for folder in ["run", "x"] {
            std::fs::remove_dir(here.0 .0.join(folder)).unwrap();
        }
        assert!(here.finds().is_none());
        std::fs::write(here.0 .0.join("other"), "").unwrap();
        assert!(!here.1.told());
        std::fs::create_dir(here.0 .0.join("x")).unwrap();
        assert!(here.1.told() && here.finds().is_none());
        let listens = UnixListener::bind(here.x()).unwrap();
        assert!(here.1.told() && here.finds().is_some());
        // It goes, with a socket in it that is still listened on, and another comes.
        std::fs::remove_dir_all(here.0 .0.join("x")).unwrap();
        assert!(here.1.told() && here.finds().is_none());
        std::fs::create_dir(here.0 .0.join("x")).unwrap();
        assert!(here.1.told() && here.finds().is_none());
        let _another = UnixListener::bind(here.x()).unwrap();
        assert!(here.1.told() && here.finds().is_some());
        drop(listens);
    }

    #[test]
    fn a_display_that_is_named_counts_while_it_answers() {
        let mut here = Computer::new("named");
        let run = here.0 .0.join("run");
        let run = run.to_str().unwrap();
        for nothing in [&[][..], &[("DISPLAY", "")], &[("WAYLAND_DISPLAY", ""), ("XDG_RUNTIME_DIR", run)], &[("DISPLAY", ":0")], &[("DISPLAY", "0")], &[("DISPLAY", ":0x")],
                        &[("DISPLAY", ":99999")], &[("WAYLAND_DISPLAY", "wayland-0"), ("XDG_RUNTIME_DIR", run)], &[("WAYLAND_DISPLAY", run)]] {
            assert!(here.named(nothing).is_empty(), "{nothing:?}");
        }
        // Of no name that a display has, a link to it, and by its whole path.
        let at = here.0 .0.join("run").join("gamescope-0");
        std::os::unix::fs::symlink(&at, here.0 .0.join("run").join("a-link")).unwrap();
        let listens = UnixListener::bind(&at).unwrap();
        assert!(here.finds().is_none());
        for named in ["gamescope-0", "a-link", at.to_str().unwrap()] {
            assert_eq!(here.named(&[("WAYLAND_DISPLAY", named), ("XDG_RUNTIME_DIR", run)]).len(), 1, "{named}");
        }
        closed(listens, &at);
        here.1.known.clear();
        assert!(here.named(&[("WAYLAND_DISPLAY", "gamescope-0"), ("XDG_RUNTIME_DIR", run)]).is_empty());
        // An X server whose socket's file has been removed has another with none.
        let without_a_file = SocketAddr::from_abstract_name(here.x().as_os_str().as_encoded_bytes()).unwrap();
        let listens = UnixListener::bind_addr(&without_a_file).unwrap();
        assert_eq!(here.named(&[("DISPLAY", ":0")]), [("DISPLAY", Some(Whose::Desktops))]);
        closed(listens, &Path::new("@").join(here.x().strip_prefix("/").unwrap()));
        assert!(here.named(&[("DISPLAY", ":0")]).is_empty());
        // Another computer's cannot be told; one that comes in by way of this one's loopback can.
        assert_eq!(here.named(&[("DISPLAY", "elsewhere.example:0.0")]), [("DISPLAY", None)]);
        let (forwards, port) = (0..).map(|_| std::net::TcpListener::bind("127.0.0.1:0").unwrap()).map(|at| (at.local_addr().unwrap().port(), at)).find(|(port, _)| *port >= 6000).map(|(port, at)| (at, port)).unwrap();
        let display = format!("localhost:{}.0", port - 6000);
        assert_eq!(here.named(&[("DISPLAY", &display)]), [("DISPLAY", None)]);
        drop(forwards);
        until(|| !answers_here(port));
        assert!(here.named(&[("DISPLAY", &display)]).is_empty());
    }

    #[test]
    fn the_name_of_a_display_says_where_it_is() {
        for (name, is) in [
            (":0", Some(XDisplay::Here(0))),
            (":12.1", Some(XDisplay::Here(12))),
            ("unix:1", Some(XDisplay::Here(1))),
            ("unix/:1", Some(XDisplay::Here(1))),
            ("localhost:10.0", Some(XDisplay::Forwarded(6010))),
            ("127.0.0.1:10", Some(XDisplay::Forwarded(6010))),
            ("tcp/localhost:10.0", Some(XDisplay::Forwarded(6010))),
            ("[::1]:10", Some(XDisplay::Forwarded(6010))),
            ("192.168.1.7:0.0", Some(XDisplay::Far)),
            ("localhost:60000", None),
            ("0", None),
            (":", None),
            ("", None),
        ] {
            assert_eq!(x_display(name), is, "{name}");
        }
        for (name, is) in [("X0", true), ("X12345", true), ("X", false), ("X123456", false), ("X0_", false), ("x0", false), ("wayland-0", true), ("wayland-abc", true), ("wayland-0.lock", false), ("wayland", false), ("bus", false)] {
            assert_eq!(is_a_displays(OsStr::new(name)), is, "{name}");
        }
    }

    #[test]
    fn who_started_a_process_is_told_from_whose_rights_it_has() {
        // As Debian's `Xorg.wrap` has it: a person's, with the system's rights.
        assert_eq!(started_by("Name:\tXorg\nUmask:\t0022\nTgid:\t712\nUid:\t1000\t0\t0\t0\nGid:\t1000\t1000\t1000\t1000\n"), Some(1000));
        assert_eq!(started_by("Name:\tXorg\nUid:\t0\t0\t0\t0\n"), Some(0));
        for none in ["", "Name:\tXorg\n", "Uid:\n", "Uid:\tx\n"] {
            assert_eq!(started_by(none), None);
        }
        // SAFETY: getuid cannot fail and touches no memory.
        assert_eq!(started_by(&std::fs::read_to_string("/proc/self/status").unwrap()), Some(unsafe { libc::getuid() }));
    }
}
