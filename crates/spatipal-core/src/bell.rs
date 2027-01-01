//! **A thread's sleep until it is rung for, or until a time of the wall clock's**: what the reminders
//! wait with (`crate::service`).
//!
//! By the wall clock, which goes on while the machine sleeps (2027-01-01): the clock a channel's wait
//! goes by stands still then, and a host that slept an hour said a reminder an hour late. One wait,
//! with no time limit of its own and nothing looked at in between: the system ends it when somebody
//! rings or when the time has come -- at once as the machine wakes, if it came in its sleep, and by the
//! clock as it is set anew.
//!
//! Linux and Android: a timer file of the wall clock's (`timerfd`). The Mac: a `kqueue`'s timer, to a
//! time of the wall clock's, by the clock that goes on in its sleep.

use std::io::Error;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

/// Rings a [`Bell`], from any thread; as often as it likes, it is one ring until it is heard.
#[derive(Clone)]
pub struct Ring(Arc<[OwnedFd; 2]>);

impl Ring {
    pub fn ring(&self) {
        // (Full: it has been rung already.)
        unsafe { libc::write(self.0[1].as_raw_fd(), [1u8].as_ptr().cast(), 1) };
    }
}

pub struct Bell {
    /// The pipe it is rung by: read at its first end. (Both ends' both: written to with nobody left
    /// to read, a pipe ends a program that has not said otherwise.)
    rung: Arc<[OwnedFd; 2]>,
    /// The timer file; on the Mac the queue, which has both to tell.
    clock: OwnedFd,
}

/// A descriptor just made, owned.
fn owned(fd: i32) -> Result<OwnedFd, Error> {
    match fd < 0 {
        true => Err(Error::last_os_error()),
        // SAFETY: new, and nobody else's.
        false => Ok(unsafe { OwnedFd::from_raw_fd(fd) }),
    }
}

/// A bell, and what rings it.
pub fn bell() -> Result<(Ring, Bell), Error> {
    let mut ends = [0; 2];
    if unsafe { libc::pipe(ends.as_mut_ptr()) } < 0 {
        return Err(Error::last_os_error());
    }
    let [rung, ring] = ends.map(owned);
    let (rung, ring) = (rung?, ring?);
    for end in [&rung, &ring] {
        unsafe {
            libc::fcntl(end.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC);
            libc::fcntl(end.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK);
        }
    }
    let clock = clock(&rung)?;
    let rung = Arc::new([rung, ring]);
    Ok((Ring(rung.clone()), Bell { rung, clock }))
}

#[cfg(not(target_os = "macos"))]
fn clock(_: &OwnedFd) -> Result<OwnedFd, Error> {
    owned(unsafe { libc::timerfd_create(libc::CLOCK_REALTIME, libc::TFD_CLOEXEC | libc::TFD_NONBLOCK) })
}

#[cfg(target_os = "macos")]
fn clock(rung: &OwnedFd) -> Result<OwnedFd, Error> {
    let queue = owned(unsafe { libc::kqueue() })?;
    unsafe { libc::fcntl(queue.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
    told(&queue, libc::kevent { ident: rung.as_raw_fd() as usize, filter: libc::EVFILT_READ, flags: libc::EV_ADD, fflags: 0, data: 0, udata: std::ptr::null_mut() })?;
    Ok(queue)
}

/// The queue told what to wait for, or no longer.
#[cfg(target_os = "macos")]
fn told(queue: &OwnedFd, change: libc::kevent) -> Result<(), Error> {
    match unsafe { libc::kevent(queue.as_raw_fd(), &change, 1, std::ptr::null_mut(), 0, std::ptr::null()) } < 0 {
        true => Err(Error::last_os_error()),
        false => Ok(()),
    }
}

impl Bell {
    /// Asleep until rung, or until `until` by the wall clock (none: until rung). Whether it was rung
    /// -- since it last waited, too.
    pub fn wait(&self, until: Option<SystemTime>) -> Result<bool, Error> {
        // (A time that has come is waited for too, and ends the wait at once.)
        self.set(until.map(|until| until.duration_since(UNIX_EPOCH).unwrap_or_default().max(std::time::Duration::from_nanos(1))))?;
        self.sleep()?;
        let (mut rung, mut bytes) = (false, [0u8; 256]);
        while unsafe { libc::read(self.rung[0].as_raw_fd(), bytes.as_mut_ptr().cast(), bytes.len()) } > 0 {
            rung = true;
        }
        Ok(rung)
    }

    #[cfg(not(target_os = "macos"))]
    fn set(&self, until: Option<std::time::Duration>) -> Result<(), Error> {
        let until = until.unwrap_or_default();
        // SAFETY: plain numbers; all 0, the timer is off.
        let mut at: libc::itimerspec = unsafe { std::mem::zeroed() };
        at.it_value.tv_sec = until.as_secs().min(u32::MAX as u64) as _;
        at.it_value.tv_nsec = until.subsec_nanos() as _;
        match unsafe { libc::timerfd_settime(self.clock.as_raw_fd(), libc::TFD_TIMER_ABSTIME, &at, std::ptr::null_mut()) } < 0 {
            true => Err(Error::last_os_error()),
            false => Ok(()),
        }
    }

    #[cfg(target_os = "macos")]
    fn set(&self, until: Option<std::time::Duration>) -> Result<(), Error> {
        let timer = |flags: u16, data: isize| libc::kevent {
            ident: 0,
            filter: libc::EVFILT_TIMER,
            flags,
            fflags: libc::NOTE_NSECONDS | libc::NOTE_ABSOLUTE | libc::NOTE_MACH_CONTINUOUS_TIME,
            data,
            udata: std::ptr::null_mut(),
        };
        // (The last one goes first, fired and not heard among them; none there is no fault.)
        let _ = told(&self.clock, timer(libc::EV_DELETE, 0));
        match until {
            Some(until) => told(&self.clock, timer(libc::EV_ADD | libc::EV_ONESHOT, until.as_nanos().min(isize::MAX as u128) as isize)),
            None => Ok(()),
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn sleep(&self) -> Result<(), Error> {
        let mut both = [&self.rung[0], &self.clock].map(|fd| libc::pollfd { fd: fd.as_raw_fd(), events: libc::POLLIN, revents: 0 });
        while unsafe { libc::poll(both.as_mut_ptr(), both.len() as libc::nfds_t, -1) } < 0 {
            let why = Error::last_os_error();
            if why.kind() != std::io::ErrorKind::Interrupted {
                return Err(why);
            }
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn sleep(&self) -> Result<(), Error> {
        // SAFETY: plain numbers and a pointer nobody follows.
        let mut event: libc::kevent = unsafe { std::mem::zeroed() };
        while unsafe { libc::kevent(self.clock.as_raw_fd(), std::ptr::null(), 0, &mut event, 1, std::ptr::null()) } < 0 {
            let why = Error::last_os_error();
            if why.kind() != std::io::ErrorKind::Interrupted {
                return Err(why);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn a_bell_wakes_when_rung_and_at_its_time() {
        let (ring, bell) = bell().unwrap();
        // Rung before it is waited for, and more than once: one ring, heard once.
        ring.ring();
        ring.ring();
        assert!(bell.wait(None).unwrap());
        let began = Instant::now();
        assert!(!bell.wait(Some(SystemTime::now() + Duration::from_millis(300))).unwrap());
        assert!(began.elapsed() >= Duration::from_millis(250) && began.elapsed() < Duration::from_secs(5), "{:?}", began.elapsed());
        // A time that is past ends it at once; and the time of the last wait is not this one's.
        assert!(!bell.wait(Some(SystemTime::now() - Duration::from_secs(9))).unwrap());
        assert!(!bell.wait(Some(UNIX_EPOCH)).unwrap());
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            ring.ring();
        });
        let began = Instant::now();
        assert!(bell.wait(None).unwrap());
        assert!(began.elapsed() >= Duration::from_millis(250), "{:?}", began.elapsed());
    }

    /// **It waits for a time of the wall clock's**, as the kernel has it: a test cannot put the machine
    /// to sleep.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[test]
    fn a_bells_time_is_the_wall_clocks() {
        let (_ring, bell) = bell().unwrap();
        bell.set(Some(SystemTime::now().duration_since(UNIX_EPOCH).unwrap() + Duration::from_secs(3600))).unwrap();
        let told = std::fs::read_to_string(format!("/proc/self/fdinfo/{}", bell.clock.as_raw_fd())).unwrap();
        // CLOCK_REALTIME is 0, TFD_TIMER_ABSTIME is 1.
        let says = |what: &str| told.lines().any(|line| line.split_whitespace().collect::<Vec<_>>().join(" ") == what);
        assert!(says("clockid: 0") && says("settime flags: 01"), "{told}");
    }
}
