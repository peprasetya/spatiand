//! An application ends when the Spatiand that started it is gone: as a child of a Spatiand that
//! has quit or been restarted it would otherwise go on, orphaned, for as long as the machine is up.
//!
//! The parent's end is an event the system tells, waited for on a thread that sleeps until then:
//! on Linux and Android a descriptor for the parent process (`pidfd_open`, Linux 5.3 and later),
//! readable once it has ended; on a Mac a kqueue told of its exit (`EVFILT_PROC`, `NOTE_EXIT`).
//! Before, the thread woke every 500 ms in every application to compare `getppid` with the parent
//! (the owner, 2026-12-08: checks on events, nothing on a timer).
//!
//! Where neither can be had at run time: on Linux older than 5.3 (the Deck's and the Beam Pro's
//! kernels are newer) the kernel is asked to send SIGTERM when the parent ends
//! (`PR_SET_PDEATHSIG`) -- which it sends when the parent's *thread* that started this one ends,
//! sooner than the process if that thread was not its main one, hence only the fallback; and only
//! where even that is refused, the old look every 500 ms.

/// End this process when `parent`, this one's parent now, ends.
pub(crate) fn end_with(parent: libc::pid_t) {
    // At once, without the process's exit handlers: the main thread is usually ending too -- the
    // room that went closed its socket -- and its GL being let go of while exit's handlers tore
    // the driver down under it panicked in eglDestroyContext (seen in SpatiQuill's room test,
    // 2026-12-09, once the parent's end was told at once rather than half a second later).
    let exit = || unsafe { libc::_exit(0) };
    match on_exit_of(parent, exit) {
        Ok(()) => {
            // The parent may have ended before the watch on it was set: the watch is then on
            // nothing (a parent's pid is not reused while this, its child, is not reparented).
            // Reparented by now, this ends now.
            if unsafe { libc::getppid() } != parent {
                exit();
            }
        }
        Err(e) => {
            log::debug!("the parent's end cannot be waited for ({e}): asked of the kernel instead");
            fallback(parent);
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn fallback(parent: libc::pid_t) {
    // SAFETY: prctl with integer arguments only.
    if unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) } == 0 {
        // As above: a parent gone before the kernel was asked is not told of.
        if unsafe { libc::getppid() } != parent {
            std::process::exit(0);
        }
        return;
    }
    look_every_while(parent);
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn fallback(parent: libc::pid_t) {
    look_every_while(parent);
}

/// The last way, where the system will tell nothing: the parent looked for every 500 ms.
fn look_every_while(parent: libc::pid_t) {
    log::warn!("the parent's end cannot be waited for: looked for every 500 ms instead");
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_millis(500));
        if unsafe { libc::getppid() } != parent {
            std::process::exit(0);
        }
    });
}

/// Call `gone` on a thread of its own when the process `pid` ends: armed before this returns, so
/// an end from then on is not missed. An error where the system cannot be asked.
pub(crate) fn on_exit_of(pid: libc::pid_t, gone: impl FnOnce() + Send + 'static) -> Result<(), String> {
    let wait = arm(pid)?;
    std::thread::Builder::new()
        .name("parent".into())
        .spawn(move || {
            wait.wait();
            gone();
        })
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[cfg(any(target_os = "linux", target_os = "android"))]
struct Armed(std::os::fd::OwnedFd);

#[cfg(any(target_os = "linux", target_os = "android"))]
fn arm(pid: libc::pid_t) -> Result<Armed, String> {
    use std::os::fd::FromRawFd;
    // SAFETY: the system call with a pid and no flags; a descriptor or -1.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    if fd < 0 {
        // ENOSYS: a kernel older than 5.3. ESRCH: already gone.
        return Err(format!("pidfd_open: {}", std::io::Error::last_os_error()));
    }
    let fd = fd as i32;
    // SAFETY: the descriptor just made, this process's alone.
    unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    Ok(Armed(unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) }))
}

#[cfg(any(target_os = "linux", target_os = "android"))]
impl Armed {
    /// Sleep until the process has ended: its descriptor is then readable.
    fn wait(self) {
        use std::os::fd::AsRawFd;
        loop {
            let mut fd = libc::pollfd { fd: self.0.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // SAFETY: one pollfd, the process's descriptor.
            let ready = unsafe { libc::poll(&mut fd, 1, -1) };
            if ready > 0 || (ready < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted) {
                return;
            }
        }
    }
}

#[cfg(target_os = "macos")]
struct Armed(std::os::fd::OwnedFd);

#[cfg(target_os = "macos")]
fn arm(pid: libc::pid_t) -> Result<Armed, String> {
    use std::os::fd::{AsRawFd, FromRawFd};
    // SAFETY: a new kqueue, owned at once.
    let kq = unsafe { libc::kqueue() };
    if kq < 0 {
        return Err(format!("kqueue: {}", std::io::Error::last_os_error()));
    }
    let kq = unsafe { std::os::fd::OwnedFd::from_raw_fd(kq) };
    unsafe { libc::fcntl(kq.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
    let change = libc::kevent {
        ident: pid as libc::uintptr_t,
        filter: libc::EVFILT_PROC,
        flags: libc::EV_ADD | libc::EV_ONESHOT,
        fflags: libc::NOTE_EXIT,
        data: 0,
        udata: std::ptr::null_mut(),
    };
    // SAFETY: one change registered, nothing read back.
    if unsafe { libc::kevent(kq.as_raw_fd(), &change, 1, std::ptr::null_mut(), 0, std::ptr::null()) } < 0 {
        // ESRCH: already gone.
        return Err(format!("kevent: {}", std::io::Error::last_os_error()));
    }
    Ok(Armed(kq))
}

#[cfg(target_os = "macos")]
impl Armed {
    /// Sleep until the process has ended: the kqueue then has its exit to tell.
    fn wait(self) {
        use std::os::fd::AsRawFd;
        loop {
            let mut event: libc::kevent = unsafe { std::mem::zeroed() };
            // SAFETY: one event read back into `event`, no timeout.
            let got = unsafe { libc::kevent(self.0.as_raw_fd(), std::ptr::null(), 0, &mut event, 1, std::ptr::null()) };
            if got > 0 || (got < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted) {
                return;
            }
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos")))]
struct Armed;

#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos")))]
fn arm(_: libc::pid_t) -> Result<Armed, String> {
    Err("no way to wait for a process here".into())
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos")))]
impl Armed {
    fn wait(self) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use std::time::{Duration, Instant};

    #[test]
    fn a_process_ending_ends_the_wait_for_it() {
        let mut child = Command::new("sleep").arg("30").spawn().unwrap();
        let (told, heard) = std::sync::mpsc::channel();
        on_exit_of(child.id() as libc::pid_t, move || told.send(()).unwrap()).unwrap();
        // Alive: nothing told.
        assert!(heard.recv_timeout(Duration::from_millis(300)).is_err());
        child.kill().unwrap();
        heard.recv_timeout(Duration::from_secs(5)).expect("the end was not told");
        let _ = child.wait();
    }

    #[test]
    fn a_process_already_gone_cannot_be_waited_for() {
        let mut child = Command::new("true").spawn().unwrap();
        child.wait().unwrap();
        // Reaped: no such process any more.
        assert!(on_exit_of(child.id() as libc::pid_t, || {}).is_err());
    }

    /// The child of a child: started by a shell that then ends, it ends too, by `end_with`
    /// (this test's binary, run again as that child with SPATIAND_APP_PARENT_TEST set).
    #[test]
    fn a_child_ends_when_its_parent_does() {
        if let Some(pid_file) = std::env::var_os("SPATIAND_APP_PARENT_TEST") {
            // The grandchild: its pid said, then it waits for its parent's end, which ends it.
            end_with(unsafe { libc::getppid() });
            std::fs::write(pid_file, std::process::id().to_string()).unwrap();
            std::thread::sleep(Duration::from_secs(30));
            panic!("not ended with its parent");
        }
        let dir = std::env::temp_dir().join(format!("spatiand-app-parent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let pid_file = dir.join("pid");
        let me = std::env::current_exe().unwrap();
        // The shell starts the grandchild, waits until it has said its pid (so its watch is
        // armed), and ends.
        let script = format!(
            "\"{}\" --exact parent::tests::a_child_ends_when_its_parent_does --test-threads=1 >/dev/null 2>&1 & \
             for i in $(seq 100); do [ -s \"{}\" ] && exit 0; sleep 0.05; done; exit 1",
            me.display(),
            pid_file.display()
        );
        let status = Command::new("sh").arg("-c").arg(script).env("SPATIAND_APP_PARENT_TEST", &pid_file).status().unwrap();
        assert!(status.success(), "the grandchild never said its pid");
        let pid: libc::pid_t = std::fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();
        // Its parent gone, it goes: soon, not 30 s later.
        let until = Instant::now() + Duration::from_secs(5);
        while alive(pid) {
            assert!(Instant::now() < until, "the grandchild {pid} outlived its parent");
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Whether a process runs: there, and not a zombie waiting for its new parent to reap it.
    fn alive(pid: libc::pid_t) -> bool {
        if unsafe { libc::kill(pid, 0) } != 0 {
            return false;
        }
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(stat) => !stat.rsplit_once(')').is_some_and(|(_, rest)| rest.trim_start().starts_with('Z')),
            // No /proc (a Mac): there is as much as kill says.
            Err(_) => true,
        }
    }
}
