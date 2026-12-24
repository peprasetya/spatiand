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
                if let Err(Errno::SRCH) = rustix::process::test_kill_process(pid) {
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

    /// spatiand: the display's sockets, unless somebody listens on them already. An X server that finds its
    /// number by itself (`-displayfd`, as a display manager starts one) has no lockfile: having the lock does not
    /// make the number free, and to remove its socket's file took that display from every client that has only
    /// the file (one in a sandbox).
    fn open_sockets(&mut self, open_abstract_socket: bool) -> rustix::io::Result<Vec<UnixStream>> {
        if is_listened_on(self.display) {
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

/// spatiand: whether somebody listens on either socket of this display, by the kernel's table of them. It is not
/// tried by connecting: an X server that has no client yet begins anew, or ends, as the first one leaves.
#[cfg(target_os = "linux")]
fn is_listened_on(display: u32) -> bool {
    listens_in(&::std::fs::read("/proc/net/unix").unwrap_or_default(), display)
}

#[cfg(not(target_os = "linux"))]
fn is_listened_on(_display: u32) -> bool {
    false
}

/// The same of a table: `Num RefCount Protocol Flags Type St Inode Path`, a socket a line, of which the flags
/// are `00010000` where somebody listens, and the path begins with `@` where it has no file.
#[cfg(any(target_os = "linux", test))]
fn listens_in(table: &[u8], display: u32) -> bool {
    let path = format!("/tmp/.X11-unix/X{display}");
    table.split(|b| *b == b'\n').any(|line| {
        let mut fields = line.split(|b| *b == b' ').filter(|field| !field.is_empty());
        let (flags, name) = (fields.nth(3), fields.nth(3));
        flags == Some(b"00010000") && name.is_some_and(|name| name.strip_prefix(b"@").unwrap_or(name) == path.as_bytes())
    })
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

#[cfg(test)]
mod tests {
    use super::listens_in;

    #[test]
    fn who_listens_is_read_of_the_kernels_table() {
        let table = b"Num       RefCount Protocol Flags    Type St Inode Path
0000000000000000: 00000002 00000000 00010000 0001 01 60111 /tmp/.X11-unix/X1
0000000000000000: 00000002 00000000 00010000 0001 01 60112 @/tmp/.X11-unix/X2
0000000000000000: 00000003 00000000 00000000 0001 03 60113 /tmp/.X11-unix/X3
0000000000000000: 00000003 00000000 00000000 0001 03 60114
0000000000000000: 00000002 00000000 00010000 0001 01     7 /tmp/.X11-unix/X44
";
        // By its file or by its name alone; not of a connection, nor of a number that begins alike.
        let listened: Vec<u32> = (0..60).filter(|n| listens_in(table, *n)).collect();
        assert_eq!(listened, [1, 2, 44]);
    }
}
