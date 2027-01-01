use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
};

use tracing::{debug, info, warn};

use rustix::{io::Errno, net::SocketAddrUnix};

/// Find a free X11 display slot and setup
pub(crate) fn prepare_x11_sockets(
    display: Option<u32>,
    open_abstract_socket: bool,
) -> Result<(X11Lock, Vec<UnixStream>), std::io::Error> {
    match display {
        Some(d) => {
            if let Ok(mut lock) = X11Lock::grab(d) {
                // we got a lockfile, try and create the socket
                match lock.open_sockets(open_abstract_socket) {
                    Ok(sockets) => return Ok((lock, sockets)),
                    Err(err) => return Err(std::io::Error::from(err)),
                };
            }
        }
        None => {
            for d in 0..33 {
                // if fails, try the next one
                if let Ok(mut lock) = X11Lock::grab(d) {
                    // we got a lockfile, try and create the socket
                    match lock.open_sockets(open_abstract_socket) {
                        Ok(sockets) => return Ok((lock, sockets)),
                        Err(err) => warn!(display = d, "Failed to create sockets: {}", err),
                    }
                }
            }
            // If we reach here, all values from 0 to 32 failed
            // we need to stop trying at some point
        }
    }

    Err(std::io::Error::new(
        std::io::ErrorKind::AddrInUse,
        "Could not find a free socket for the XServer.",
    ))
}

#[derive(Debug)]
pub(crate) struct X11Lock {
    display: u32,
    /// spatiand: whether the display's socket is this lock's owner's, to be removed with it.
    has_socket: bool,
}

impl X11Lock {
    /// Try to grab a lockfile for given X display number
    fn grab(number: u32) -> Result<X11Lock, ()> {
        debug!(display = number, "Attempting to aquire an X11 display lock");
        let filename = format!("/tmp/.X{}-lock", number);
        let lockfile = ::std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&filename);
        match lockfile {
            Ok(mut file) => {
                // we got it, write our PID in it and we're good
                let ret = file.write_fmt(format_args!(
                    "{:>10}\n",
                    rustix::process::Pid::as_raw(Some(rustix::process::getpid()))
                ));
                if ret.is_err() {
                    // write to the file failed ? we abandon
                    ::std::mem::drop(file);
                    let _ = ::std::fs::remove_file(&filename);
                    Err(())
                } else {
                    debug!(display = number, "X11 lock acquired");
                    // we got the lockfile and wrote our pid to it, all is good
                    Ok(X11Lock {
                        display: number,
                        has_socket: false,
                    })
                }
            }
            Err(_) => {
                debug!(display = number, "Failed to acquire lock");
                // we could not open the file, now we try to read it
                // and if it contains the pid of a process that no longer
                // exist (so if a previous x server claimed it and did not
                // exit gracefully and remove it), we claim it
                // if we can't open it, give up
                let mut file = ::std::fs::File::open(&filename).map_err(|_| ())?;
                let mut spid = [0u8; 11];
                file.read_exact(&mut spid).map_err(|_| ())?;
                ::std::mem::drop(file);
                let pid = rustix::process::Pid::from_raw(
                    ::std::str::from_utf8(&spid)
                        .map_err(|_| ())?
                        .trim()
                        .parse::<i32>()
                        .map_err(|_| ())?,
                )
                .ok_or(())?;
                // spatiand: nor is that server dead while somebody has the number's socket. It may be that it cannot be
                // seen from here, in a container with processes of its own and this `/tmp`: a server lost its lock to
                // whoever tried the number there, who could not have it then.
                if rustix::process::test_kill_process(pid) == Err(Errno::SRCH) && !is_somebodys(number) {
                    // no process whose pid equals the contents of the lockfile exists
                    // remove the lockfile and try grabbing it again
                    if let Ok(()) = ::std::fs::remove_file(filename) {
                        debug!(
                            display = number,
                            "Lock was blocked by a defunct X11 server, trying again"
                        );
                        return X11Lock::grab(number);
                    } else {
                        // we could not remove the lockfile, abort
                        return Err(());
                    }
                }
                // if we reach here, this lockfile exists and is probably in use, give up
                Err(())
            }
        }
    }

    /// spatiand: the display's sockets, unless somebody has them already. An X server that finds its
    /// number by itself (`-displayfd`, as a display manager starts one) has no lockfile: having the lock does not
    /// make the number free, and to remove its socket's file took that display from every client that has only
    /// the file (one in a sandbox).
    fn open_sockets(&mut self, open_abstract_socket: bool) -> rustix::io::Result<Vec<UnixStream>> {
        if is_somebodys(self.display) {
            return Err(Errno::ADDRINUSE);
        }
        self.has_socket = true;
        open_x11_sockets_for_display(self.display, open_abstract_socket)
    }

    pub(crate) fn display_number(&self) -> u32 {
        self.display
    }
}

impl Drop for X11Lock {
    fn drop(&mut self) {
        info!("Cleaning up X11 lock.");
        // Cleanup all the X11 files
        if self.has_socket {
            if let Err(e) = ::std::fs::remove_file(format!("/tmp/.X11-unix/X{}", self.display)) {
                warn!(error = ?e, "Failed to remove X11 socket");
            }
        }
        if let Err(e) = ::std::fs::remove_file(format!("/tmp/.X{}-lock", self.display)) {
            warn!(error = ?e, "Failed to remove X11 lockfile");
        }
    }
}

/// spatiand: whether either socket of this display is somebody's. It is not tried by connecting: an X server that
/// has no client yet begins anew, or ends, as the first one leaves.
#[cfg(target_os = "linux")]
fn is_somebodys(display: u32) -> bool {
    let path = format!("/tmp/.X11-unix/X{display}");
    // (Neither is too long, as below.)
    has_the_file(&SocketAddrUnix::new(path.as_bytes()).unwrap())
        || has_the_name(&SocketAddrUnix::new_abstract_name(path.as_bytes()).unwrap())
}

#[cfg(not(target_os = "linux"))]
fn is_somebodys(_display: u32) -> bool {
    false
}

/// Whether somebody has the socket whose file is there. It is asked by a socket of another kind, of datagrams, which
/// the kernel refuses with `EPROTOTYPE` where somebody has it and `ECONNREFUSED` where its file is all there is;
/// no server hears of it. And that is so whatever network its server is in, where `/proc/net/unix` lists those
/// of this one alone: a container may have one of its own, and share `/tmp`.
#[cfg(target_os = "linux")]
fn has_the_file(addr: &SocketAddrUnix) -> bool {
    use rustix::net::{connect, socket_with, AddressFamily, SocketFlags, SocketType};
    socket_with(AddressFamily::UNIX, SocketType::DGRAM, SocketFlags::CLOEXEC, None)
        .is_ok_and(|asks| connect(&asks, addr) == Err(Errno::PROTOTYPE))
}

/// Whether somebody has the socket of this name with no file, which is one network's: it is to be had if not.
#[cfg(target_os = "linux")]
fn has_the_name(addr: &SocketAddrUnix) -> bool {
    use rustix::net::{bind, socket_with, AddressFamily, SocketFlags, SocketType};
    socket_with(AddressFamily::UNIX, SocketType::STREAM, SocketFlags::CLOEXEC, None)
        .is_ok_and(|asks| bind(&asks, addr) == Err(Errno::ADDRINUSE))
}

/// Open the two unix sockets an X server listens on
///
/// Should only be done after the associated lockfile is acquired!
#[cfg(target_os = "linux")]
fn open_x11_sockets_for_display(
    display: u32,
    open_abstract_socket: bool,
) -> rustix::io::Result<Vec<UnixStream>> {
    let path = format!("/tmp/.X11-unix/X{}", display);
    let _ = ::std::fs::remove_file(&path);
    // We know this path is not too long, these unwrap cannot fail
    let fs_addr = SocketAddrUnix::new(path.as_bytes()).unwrap();
    let mut sockets = vec![open_socket(fs_addr)?];
    if open_abstract_socket {
        let abs_addr = SocketAddrUnix::new_abstract_name(path.as_bytes()).unwrap();
        sockets.push(open_socket(abs_addr)?);
    }
    Ok(sockets)
}

/// Open the two unix sockets an X server listens on
///
/// Should only be done after the associated lockfile is acquired!
#[cfg(not(target_os = "linux"))]
fn open_x11_sockets_for_display(
    display: u32,
    _open_abstract_socket: bool,
) -> rustix::io::Result<Vec<UnixStream>> {
    let path = format!("/tmp/.X11-unix/X{}", display);
    let _ = ::std::fs::remove_file(&path);
    // We know this path is not too long, these unwrap cannot fail
    let fs_addr = SocketAddrUnix::new(path.as_bytes()).unwrap();
    Ok(vec![open_socket(fs_addr)?])
}

/// Open an unix socket for listening and bind it to given path
fn open_socket(addr: SocketAddrUnix) -> rustix::io::Result<UnixStream> {
    // create an unix stream socket
    let fd = rustix::net::socket_with(
        rustix::net::AddressFamily::UNIX,
        rustix::net::SocketType::STREAM,
        // spatiand/mac: macOS has no SOCK_CLOEXEC. X11 never runs there; this only has to build.
        #[cfg(not(target_vendor = "apple"))]
        rustix::net::SocketFlags::CLOEXEC,
        #[cfg(target_vendor = "apple")]
        rustix::net::SocketFlags::empty(),
        None,
    )?;
    // bind it to requested address
    rustix::net::bind(&fd, &addr)?;
    rustix::net::listen(&fd, 1)?;
    Ok(UnixStream::from(fd))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::{linux::net::SocketAddrExt, unix::net::{SocketAddr, UnixListener}};

    /// (In a `/tmp` with a folder for the sockets, as there is where an X server runs or has run.)
    #[test]
    fn a_lock_whose_process_is_not_seen_is_kept_while_somebody_listens_there() {
        if !std::path::Path::new("/tmp/.X11-unix").is_dir() {
            return eprintln!("no folder for the sockets: not tried");
        }
        let number = 1_000_000 + std::process::id();
        let (lock, socket) = (format!("/tmp/.X{number}-lock"), format!("/tmp/.X11-unix/X{number}"));
        let mut gone = std::process::Command::new("true").spawn().unwrap();
        gone.wait().unwrap();
        std::fs::write(&lock, format!("{:>10}\n", gone.id())).unwrap();
        let listens = UnixListener::bind(&socket).unwrap();
        assert!(X11Lock::grab(number).is_err());
        assert!(std::fs::read_to_string(&lock).is_ok_and(|pid| pid.trim() == gone.id().to_string()), "its server's still");
        drop(listens);
        // (Nobody is there, and nothing is left of it but the file.)
        drop(X11Lock::grab(number).expect("a dead server's"));
        assert!(!std::path::Path::new(&lock).exists());
        std::fs::remove_file(&socket).unwrap();
    }

    #[test]
    fn a_socket_is_somebodys_until_they_let_go_of_it() {
        let at = std::env::temp_dir().join(format!("somebodys-{}", std::process::id()));
        let addr = SocketAddrUnix::new(&at).unwrap();
        assert!(!has_the_file(&addr), "there is none");
        let listens = UnixListener::bind(&at).unwrap();
        assert!(has_the_file(&addr));
        // Nobody came to it.
        listens.set_nonblocking(true).unwrap();
        assert!(listens.accept().is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock));
        drop(listens);
        assert!(!has_the_file(&addr), "its file is all there is");
        let _ = std::fs::remove_file(&at);

        let name = at.as_os_str().as_encoded_bytes();
        let addr = SocketAddrUnix::new_abstract_name(name).unwrap();
        assert!(!has_the_name(&addr));
        let _listens = UnixListener::bind_addr(&SocketAddr::from_abstract_name(name).unwrap()).unwrap();
        assert!(has_the_name(&addr));
    }
}
