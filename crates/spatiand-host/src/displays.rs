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
//! **No display server is connected to**: who listens is read, of what the kernel and the server itself have
//! written down ([`Displays::read`]). An X server that has no client yet begins anew once whoever connected has
//! hung up, and ends every connection that it had by then; one started with `-terminate` ends. (Every X server
//! does, Xvfb and Xwayland too, that is not given `-noreset`; seen on 2026-12-24 of those of 21.1 and of 24.1.)
//! LightDM connects to its own as that says that it is ready, once, and where that was ended by a host's look
//! there was no login screen. A Wayland compositor bears it; it is read all the same, as it is asked for
//! nothing.
//!
//! **A desktop's is one where somebody listens, that this user started, and whose applications ask on this
//! host's session bus** ([`Whose`]). So these are none:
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
//!
//! **But not where the socket is the system's**, and no X server is found that this user started. Such a server
//! is a login screen's, or came by a login that logind has as x11, and tells of: the desktop is seen all the
//! same. The login screen taken for one is there at every hour at which nobody is logged in, and the host would
//! never have its names. (So it was on 2026-12-24 with SDDM's, whose X server leaves no lock.)

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::os::fd::{OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::folders::Folders;
use crate::notifications::{self, Target};
use crate::whose;

/// Where the X servers of a computer have their sockets.
const X11: &str = "/tmp/.X11-unix";

/// The program of a Spatiand host.
const HOST: &str = "spatiand-host";

/// A server makes its socket and listens on it next, or says next who it is, of which nothing tells. So that is
/// waited for: this long, where the socket is not older than that.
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
    /// The process whose it is, if it can be told: its number, and its name.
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
    /// The process of this host, and whose it is.
    host: i32,
    me: u32,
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
        // SAFETY: getuid cannot fail and touches no memory.
        let me = unsafe { libc::getuid() };
        Displays { folders, host, me, bus, runtime, watched: None, known: HashMap::new(), said: false }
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
        self.watched = match Folders::new() {
            Ok(folders) => {
                self.said = false;
                Some(watch(folders))
            }
            Err(e) => {
                if !std::mem::replace(&mut self.said, true) {
                    log::warn!("a desktop's display that is new is not told of here ({e}): it is looked for, and that asked for again, as something else happens");
                }
                None
            }
        };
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
        let read = |here: &Displays| here.read(at, at, SystemTime::now().duration_since(made).unwrap_or_default());
        let mut server = read(self);
        if has_ended(&server) {
            // Just now. The socket may have gone with it, or be another's too, of whose end nothing tells.
            server = read(self);
            server.ends = server.ends.filter(|process| !whose::has_ended(process));
            server.stays &= server.process.is_none() || server.ends.is_some();
        }
        self.known.insert(at.into(), (file, server.clone()));
        Some(server)
    }

    /// The same of an X server whose socket somebody has removed. It has one more, of the same name and with no
    /// file to it, and applications try that one first.
    fn without_a_file(&self, at: &Path) -> Server {
        self.read(at, &Path::new("@").join(at.strip_prefix("/").unwrap_or(at)), SETTLED)
    }

    /// Who answers there, **by what is written down of it**: whether anybody listens, in the kernel's table, where
    /// the socket has this `name`; and who, in the server's lock ([`Displays::lock_of`]). `age` is how long it has been
    /// there.
    fn read(&self, at: &Path, name: &Path, age: Duration) -> Server {
        let until = Instant::now() + BEING_MADE;
        let (socket, lock) = loop {
            let ((is, socket), lock) = (bound(name), self.lock_of(at));
            if is == Bound::Listens && lock != Lock::BeingWritten {
                break (socket, lock);
            } else if age < JUST_MADE && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(1));
            } else if is == Bound::Not && !is_somebodys(at) {
                return Server { stays: age >= SETTLED, ..Server::new(Whose::Nobodys, name) };
            } else {
                // Somebody has it, and may listen yet. Or has it in a container, of which that table has nothing.
                break (socket, lock);
            }
        };
        // SAFETY: as it says of itself; the path ends with a nought.
        if std::ffi::CString::new(at.as_os_str().as_bytes()).is_ok_and(|at| unsafe { libc::access(at.as_ptr(), libc::W_OK) } != 0) && at.exists() {
            // Nor could an application of this user's connect to it.
            return Server::new(Whose::Others, name);
        }
        // Before anything is asked of it by its number. (Who left that lock may have ended, and somebody else listens.)
        let is_there = |(pid, user)| match whose::descriptor_of(pid) {
            Ok(ends) => Some((pid, user, Some(Arc::new(ends)))),
            Err(e) if e.raw_os_error() == Some(libc::ESRCH) => None,
            Err(_) => Some((pid, user, None)),
        };
        let locked = if let Lock::Of { pid, user } = lock { is_there((pid, user)) } else { None };
        let owner = std::fs::symlink_metadata(at).map(|socket| socket.uid()).ok();
        let Some((pid, user, ends)) = locked.or_else(|| is_there(self.without_a_lock(at, socket, owner)?)) else {
            return Server::new(if owner.is_none_or(|owner| owner == self.me) { Whose::Desktops } else { Whose::Others }, name);
        };
        let of = |file: &str| std::fs::read_to_string(format!("/proc/{pid}/{file}")).unwrap_or_default();
        let called = of("comm").trim_end().to_string();
        // Who started it: an X server may have the system's rights and be a person's all the same.
        let whose = if user != self.me && started_by(&of("status")) != Some(self.me) {
            Whose::Others
        } else if called == HOST || whose::is_of_a_host(pid, self.host) {
            Whose::Others
        } else if self.is_elsewhere(pid) {
            Whose::Elsewhere
        } else {
            Whose::Desktops
        };
        Server { whose, at: name.into(), process: Some((pid, called)), began: whose::began(pid), stays: ends.is_some(), ends }
    }

    /// **What a server has beside its socket, for others to keep off**: an X server a file with its number in it,
    /// `/tmp/.X0-lock`; a compositor `wayland-0.lock`, which is empty, and which it holds locked: whose lock it is
    /// is in the kernel's table of them. (So it is with libwayland, and with everything that has its place. Both
    /// have it before they have the socket, but that wlroots writes the number into an X server's just after.)
    fn lock_of(&self, at: &Path) -> Lock {
        let is_an_x_servers = self.folders[1].as_deref().is_some_and(|folder| at.parent() == Some(folder));
        if !is_an_x_servers {
            let lock = PathBuf::from([at.as_os_str(), OsStr::new(".lock")].into_iter().collect::<OsString>());
            let Ok(is) = std::fs::symlink_metadata(&lock) else { return Lock::None };
            return holder_of(&is).map_or(Lock::None, |pid| Lock::Of { pid, user: is.uid() });
        }
        let (Some(folder), Some(name)) = (at.parent().and_then(Path::parent), at.file_name()) else { return Lock::None };
        let lock = folder.join([OsStr::new("."), name, OsStr::new("-lock")].into_iter().collect::<OsString>());
        // Everybody may put things there: a link, or what nobody would ever have done reading.
        let opened = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(lock);
        let Ok((file, is)) = opened.and_then(|file| file.metadata().map(|is| (file, is))) else { return Lock::None };
        // It is whose the socket is, where that has a file; else this user's, or the system's.
        let owners = std::fs::symlink_metadata(at).map_or([0, self.me], |socket| [socket.uid(); 2]);
        if !is.is_file() || !owners.contains(&is.uid()) {
            return Lock::None;
        }
        let mut says = String::new();
        match file.take(32).read_to_string(&mut says).ok().and_then(|_| says.trim().parse().ok()) {
            Some(pid) if pid > 0 => Lock::Of { pid, user: is.uid() },
            _ if says.is_empty() => Lock::BeingWritten,
            _ => Lock::None,
        }
    }

    /// **Which process serves an X11 `socket` that has no lock**, and whose rights that has: a server that is to
    /// find a number by itself (`-displayfd`, as SDDM and GDM start theirs) leaves none. It is called as an X
    /// server is, has the rights of the socket's `owner`, was given no other number, and has that socket open.
    /// What one with the system's rights has open is not for everybody to read: so of those it may be any, and one
    /// that this user has started comes first.
    fn without_a_lock(&self, at: &Path, socket: Option<u64>, owner: Option<u32>) -> Option<(i32, u32)> {
        let folder = self.folders[1].as_deref()?;
        let number = at.strip_prefix(folder).ok()?.to_str()?.strip_prefix('X')?;
        let of = |pid: i32, file: &str| std::fs::read(format!("/proc/{pid}/{file}")).unwrap_or_default();
        let running = std::fs::read_dir("/proc").into_iter().flatten().flatten().filter_map(|entry| entry.file_name().to_str()?.parse().ok());
        let servers = running.filter(|pid| of(*pid, "comm").starts_with(b"X")).filter_map(|pid| {
            let status = String::from_utf8_lossy(&of(pid, "status")).into_owned();
            let rights = rights_of(&status)?;
            let may_be = owner.is_none_or(|owner| owner == rights) && !is_given_another(&of(pid, "cmdline"), number) && socket.is_none_or(|socket| may_have_open(pid, socket));
            may_be.then(|| (started_by(&status) != Some(self.me), pid, rights))
        });
        servers.min().map(|(_, pid, rights)| (pid, rights))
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

/// Whether somebody has the socket at this place, **whatever network they are in**: the kernel's table is of one
/// network's sockets, and a container may have one of its own, beside displays that both see. It is asked by a socket
/// of another kind, of datagrams, which the kernel refuses with a word for this and one for a socket that is dead:
/// nobody is connected to, and no server hears of it. (Our Smithay asks the same before it takes a number, patch 0007.)
fn is_somebodys(at: &Path) -> bool {
    let refused = std::os::unix::net::UnixDatagram::unbound().and_then(|asks| asks.connect(at));
    refused.is_err_and(|e| e.raw_os_error() == Some(libc::EPROTOTYPE))
}

/// What the kernel's table of sockets says of one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Bound {
    /// Nobody has it.
    Not,
    /// Somebody has it, and does not listen on it.
    Somebodys,
    Listens,
}

/// Of the socket at this place, or of this name where it has no file: that begins with `@`. And its number.
fn bound(at: &Path) -> (Bound, Option<u64>) {
    let table = std::fs::read("/proc/net/unix").unwrap_or_default();
    let mut found = (Bound::Not, None);
    for line in table.split(|b| *b == b'\n') {
        // Its flags are the fourth, its state the sixth; then come its number, with blanks before it, and its
        // name, which may hold some and which not all have.
        let mut fields = line.splitn(7, |b| *b == b' ');
        let (Some(flags), Some(state), Some(rest)) = (fields.nth(3), fields.nth(1), fields.next()) else { continue };
        let mut rest = rest.trim_ascii_start().splitn(2, |b| *b == b' ');
        let (Some(number), Some(name)) = (rest.next(), rest.next()) else { continue };
        if !is_called(at, Path::new(OsStr::from_bytes(name))) {
            continue;
        }
        let number = std::str::from_utf8(number).ok().and_then(|number| number.parse().ok());
        match (flags, state) {
            (b"00010000", _) => return (Bound::Listens, number),
            (_, b"01") => found = (Bound::Somebodys, number),
            // A connection that was let in there, which has its name too.
            _ => {}
        }
    }
    found
}

/// Whether the socket at this place may be the one that whoever made it called so: it may have come there by
/// another way, `/var/run`, or have gone by where it was itself.
fn is_called(at: &Path, name: &Path) -> bool {
    let has_no_file = |name: &Path| name.as_os_str().as_bytes().starts_with(b"@");
    let may_be = || name.is_relative() || inode_at(name).is_some_and(|it| inode_at(at) == Some(it));
    at == name || (!has_no_file(at) && !has_no_file(name) && at.file_name() == name.file_name() && may_be())
}

/// Who has a server's lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lock {
    /// There is none, or nobody can be told from it.
    None,
    /// It is there, and says nothing yet.
    BeingWritten,
    Of { pid: i32, user: u32 },
}

/// Who holds this file locked, of the kernel's table of all that are: the process is its fifth, and the file,
/// `00:3c:41`, its sixth.
fn holder_of(is: &std::fs::Metadata) -> Option<i32> {
    let file = format!("{:02x}:{:02x}:{}", libc::major(is.dev()), libc::minor(is.dev()), is.ino());
    std::fs::read_to_string("/proc/locks").ok()?.lines().find_map(|line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        // (Of one that waits for it the second is `->`.)
        (fields.len() == 8 && fields[5] == file).then(|| fields[4].parse().ok())?.filter(|pid| *pid > 0)
    })
}

/// The user who started a process, whatever rights it has: the first number after `Uid:` in its
/// `/proc/<pid>/status`.
fn started_by(status: &str) -> Option<u32> {
    users_of(status)?.next()?.parse().ok()
}

/// Whose the files are that it makes: the fourth.
fn rights_of(status: &str) -> Option<u32> {
    users_of(status)?.nth(3)?.parse().ok()
}

fn users_of(status: &str) -> Option<std::str::SplitWhitespace<'_>> {
    Some(status.lines().find_map(|line| line.strip_prefix("Uid:"))?.split_whitespace())
}

/// Whether an X server was started for another display than the one of this number: `:1`, among its arguments.
fn is_given_another(arguments: &[u8], number: &str) -> bool {
    let given = |argument: &[u8]| argument.strip_prefix(b":").is_some_and(|given| given != number.as_bytes() && given.first().is_some_and(u8::is_ascii_digit));
    arguments.split(|b| *b == 0).skip(1).any(given)
}

/// Whether a process has this socket open; or does not let it be read what it has. (Nor does one that is ending, of
/// whoever's: that has no arguments any more, which are everybody's to read.)
fn may_have_open(pid: i32, socket: u64) -> bool {
    let Ok(open) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
        return std::fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|arguments| !arguments.is_empty());
    };
    let socket = format!("socket:[{socket}]");
    open.flatten().any(|open| std::fs::read_link(open.path()).is_ok_and(|is| is.as_os_str() == OsStr::new(&socket)))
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

/// Whether anybody listens on this port of this computer, of the kernel's tables: `ssh -X` does, and whoever
/// connects there connects to the X server at the other end of it.
fn answers_here(port: u16) -> bool {
    let port = format!(":{port:04X}");
    ["/proc/net/tcp", "/proc/net/tcp6"].iter().filter_map(|table| std::fs::read_to_string(table).ok()).any(|table| {
        table.lines().map(|line| line.split_whitespace().collect::<Vec<_>>()).any(|fields| fields.len() > 3 && fields[1].ends_with(&port) && fields[3] == "0A")
    })
}

/// A display server for the tests.
#[cfg(test)]
pub mod played {
    use super::*;
    use std::io::Write;
    use std::os::unix::net::UnixListener;
    use std::process::{Child, Command, Stdio};

    /// Who listens as a display server does, an X server where the socket is called so, with its lock; and
    /// what it holds that by.
    pub fn listens(at: &Path) -> (UnixListener, std::fs::File) {
        let name = at.file_name().unwrap().to_str().unwrap();
        let lock = if name.starts_with('X') { at.ancestors().nth(2).unwrap().join(format!(".{name}-lock")) } else { at.with_file_name(format!("{name}.lock")) };
        let mut lock = std::fs::File::create(lock).unwrap();
        if name.starts_with('X') {
            writeln!(lock, "{:>10}", std::process::id()).unwrap();
        } else {
            lock.try_lock().unwrap();
        }
        (UnixListener::bind(at).unwrap(), lock)
    }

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
            until(|| bound(at).0 == Bound::Listens);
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
    use crate::bus::played::{Place, Starting};
    use std::io::ErrorKind::WouldBlock;
    use std::io::Read;
    use std::net::TcpListener;
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr, UnixListener};

    #[test]
    #[ignore = "started by the tests below, as a display server"]
    fn serves() {
        let Some(at) = std::env::var_os("SERVES_AT") else { return };
        let at = Path::new(&at);
        let _listens = match std::env::var("CALLED") {
            // An X server that finds its number by itself.
            Ok(called) => {
                std::fs::write("/proc/self/comm", called).unwrap();
                (UnixListener::bind(at).unwrap(), None)
            }
            Err(_) => {
                let (listens, lock) = played::listens(at);
                (listens, Some(lock))
            }
        };
        // For as long as whoever started it is there.
        let _ = std::io::stdin().read_to_end(&mut Vec::new());
    }

    /// Closed, also by a program that another test starts: that has a copy of all that is open here, until it
    /// becomes that program.
    fn closed(listens: UnixListener, at: &Path) {
        drop(listens);
        until(|| bound(at).0 == Bound::Not);
    }

    /// Who listens where `ssh -X` does, and at which port.
    fn forwards() -> (TcpListener, u16) {
        (0..).map(|_| TcpListener::bind("127.0.0.1:0").unwrap()).map(|at| (at.local_addr().unwrap().port(), at)).find(|(port, _)| *port >= 6000).map(|(port, at)| (at, port)).unwrap()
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
        // (It has no lock, and so who it is cannot be told.)
        assert_eq!((server.at, server.whose, server.process), (here.x(), Whose::Desktops, None));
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
    fn no_display_server_is_connected_to() {
        let mut here = Computer::new("connected-to");
        let run = here.0 .0.join("run");
        let listens = [here.wayland(), here.x()].map(|at| UnixListener::bind(at).unwrap());
        let has_no_file = SocketAddr::from_abstract_name(here.x().with_file_name("X1").as_os_str().as_encoded_bytes()).unwrap();
        let [wayland, x] = listens;
        let listens = [wayland, x, UnixListener::bind_addr(&has_no_file).unwrap()];
        let (forwards, port) = forwards();
        let display = format!("localhost:{}.0", port - 6000);
        assert!(here.finds().is_some());
        for named in [&[("WAYLAND_DISPLAY", "wayland-0"), ("XDG_RUNTIME_DIR", run.to_str().unwrap())][..], &[("DISPLAY", ":0")], &[("DISPLAY", ":1")], &[("DISPLAY", &display)]] {
            assert_eq!(here.named(named).len(), 1, "{named:?}");
        }
        for listens in &listens {
            listens.set_nonblocking(true).unwrap();
            assert_eq!(listens.accept().unwrap_err().kind(), WouldBlock, "{:?}", listens.local_addr());
        }
        forwards.set_nonblocking(true).unwrap();
        assert_eq!(forwards.accept().unwrap_err().kind(), WouldBlock);
    }

    #[test]
    fn who_serves_a_display_is_told_by_its_lock() {
        let here = Computer::new("lock");
        let process = |at: &Path, age| {
            let server = here.1.read(at, at, age);
            assert_eq!(server.whose, Whose::Desktops, "{at:?}");
            server.process.map(|(pid, _)| pid)
        };
        let me = Some(std::process::id() as i32);
        let (x, lock) = (here.x(), here.0 .0.join(".X0-lock"));
        let _listens = UnixListener::bind(&x).unwrap();
        assert_eq!(process(&x, SETTLED), None);
        // Of one that has ended, of nobody, not to be read, and not there yet: somebody listens all the same.
        let mut ended = std::process::Command::new("true").spawn().unwrap();
        ended.wait().unwrap();
        for says in [&format!("{:>10}\n", ended.id()), "somebody", "         0\n", ""] {
            std::fs::write(&lock, says).unwrap();
            assert_eq!(process(&x, SETTLED), None, "{says:?}");
        }
        let written = std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(10));
                std::fs::write(&lock, format!("{:>10}\n", std::process::id())).unwrap();
            });
            process(&x, Duration::ZERO)
        });
        assert_eq!(written, me);
        // A link to it is none, and nobody waits for what never says anything.
        std::fs::rename(&lock, lock.with_file_name("another")).unwrap();
        std::os::unix::fs::symlink("another", &lock).unwrap();
        assert_eq!(process(&x, SETTLED), None);
        std::fs::remove_file(&lock).unwrap();
        assert!(std::process::Command::new("mkfifo").arg(&lock).status().unwrap().success());
        assert_eq!(process(&x, SETTLED), None);

        // A compositor's says nothing: whose it is goes by who holds it.
        let (listens, holds) = super::played::listens(&here.wayland());
        assert_eq!(process(&here.wayland(), SETTLED), me);
        holds.unlock().unwrap();
        assert_eq!(process(&here.wayland(), SETTLED), None);
        drop(listens);
    }

    /// SDDM and GDM have theirs find its number itself, and it leaves no lock.
    #[test]
    fn an_x_server_without_a_lock_is_told_by_its_process_or_by_whose_the_socket_is() {
        let mut here = Computer::new("without-a-lock");
        let another = here.x().with_file_name("X1");
        let [first, second] = [here.x(), another.clone()].map(|at| Serving::at(&at, &[("CALLED", "Xorg")]));
        // Whoever was there before them left this.
        let mut ended = std::process::Command::new("true").spawn().unwrap();
        ended.wait().unwrap();
        std::fs::write(here.0 .0.join(".X1-lock"), format!("{:>10}\n", ended.id())).unwrap();
        for (at, serving) in [(here.x(), &first), (another.clone(), &second)] {
            let server = here.1.at(&at).unwrap();
            assert_eq!((server.whose, server.process), (Whose::Desktops, Some((serving.pid(), "Xorg".into()))));
            assert!(server.ends.is_some() && here.1.known[&at].1.is_so());
        }
        drop(second);
        std::fs::remove_file(&another).unwrap();
        // One of a host's; and one that nobody finds.
        for (more, is) in [((whose::KEY, "0123456789abcdef0123456789abcdef"), Whose::Others), (("CALLED", "another"), Whose::Desktops)] {
            let _serving = Serving::at(&another, &[("CALLED", "Xvfb"), more]);
            let server = here.1.at(&another).unwrap();
            assert_eq!((server.whose, server.process.is_some()), (is, is == Whose::Others));
            std::fs::remove_file(&another).unwrap();
        }
        // Were this user another, these would be the system's: a login screen's, whether it is found or not.
        here.1.me += 1;
        let _unknown = Serving::at(&another, &[("CALLED", "another")]);
        for (at, process) in [(here.x(), Some(first.pid())), (another, None)] {
            let server = here.1.read(&at, &at, SETTLED);
            assert_eq!((server.whose, server.process.map(|(pid, _)| pid)), (Whose::Others, process));
        }
    }

    #[test]
    fn an_x_server_is_given_its_number_or_finds_it() {
        for (arguments, is) in [("/usr/bin/X\0-nolisten\0tcp\0-displayfd\016\0vt2\0", false), ("Xorg\0:0\0-displayfd\03\0", false), ("Xorg\0-noreset\0:1\0", true), ("Xorg\0-auth\0:x\0", false), (":1\0", false), ("", false)] {
            assert_eq!(is_given_another(arguments.as_bytes(), "0"), is, "{arguments:?}");
        }
    }

    #[test]
    fn the_kernels_table_is_read_by_where_a_socket_is() {
        let here = Computer::new("table");
        let (x, wayland) = (here.x(), here.wayland());
        let _listens = [&x, &wayland].map(|at| UnixListener::bind(at).unwrap());
        // Another way to it, one of the same name elsewhere, and what it was called by one who was there.
        let another_way = here.0 .0.join("run/../x/X0");
        for (at, name, is) in [(&*x, &*x, true), (&x, &another_way, true), (&x, Path::new("X0"), true), (&x, &wayland, false), (&x, Path::new("/not/here/X0"), false),
                               (&x, Path::new("@/tmp/.X11-unix/X0"), false), (Path::new("@/x/X0"), Path::new("@/x/X0"), true), (Path::new("@/x/X0"), Path::new("/x/X0"), false)] {
            assert_eq!(is_called(at, name), is, "{at:?} {name:?}");
        }
        assert_eq!(bound(&another_way).0, Bound::Listens);
        // What is let in has the same name there, and goes on having it when nobody listens any more.
        let at = here.0 .0.join("run/a name of blanks");
        let listens = UnixListener::bind(&at).unwrap();
        let (_one, _other) = (std::os::unix::net::UnixStream::connect(&at).unwrap(), listens.accept().unwrap());
        assert_eq!(bound(&at).0, Bound::Listens);
        // Asked of the socket itself, which is so in every network: it is somebody's until they let go of it, and
        // nobody comes to the one who listens there.
        assert!(is_somebodys(&at) && is_somebodys(&another_way) && !is_somebodys(Path::new("/not/here/X0")));
        listens.set_nonblocking(true).unwrap();
        assert!(listens.accept().is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock));
        closed(listens, &at);
        assert!(!is_somebodys(&at));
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
        let (forwards, port) = forwards();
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
        assert_eq!(rights_of("Name:\tXorg\nUid:\t1000\t0\t0\t0\nGid:\t1000\t1000\t1000\t1000\n"), Some(0));
        assert_eq!(started_by("Name:\tXorg\nUid:\t0\t0\t0\t0\n"), Some(0));
        for none in ["", "Name:\tXorg\n", "Uid:\n", "Uid:\tx\n"] {
            assert_eq!(started_by(none), None);
        }
        // SAFETY: getuid cannot fail and touches no memory.
        assert_eq!(started_by(&std::fs::read_to_string("/proc/self/status").unwrap()), Some(unsafe { libc::getuid() }));
    }
}
