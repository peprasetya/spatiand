//! **What wakes the main loop.** It sleeps until something happens, and is woken by that: the applications'
//! connections and the X server are sources of its own, and whatever another thread has for it -- what the session
//! says, a question at the control socket, a link asked of the portal -- is put where the loop looks for it, and
//! then this bell is rung ([`up`]). What is due at a time that is known it wakes for by itself ([`Due`]).
//!
//! It looked at all of it every 4 ms: 250 times a second for as long as the host ran, with nobody attached and no
//! window open.
//!
//! **Put there first, and rung after.** The bell is heard before anything is looked at, so what is rung for while
//! the loop is at it is seen in the turn after, at once. And it is one bell: rung ten times it is one turn.

use std::fs::File;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd};
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Duration, Instant};

use smithay::reexports::calloop::generic::Generic;
use smithay::reexports::calloop::{Interest, LoopHandle, Mode, PostAction};

/// The bell of this process's main loop, once it has one: open for as long as the process is.
static BELL: AtomicI32 = AtomicI32::new(-1);

/// Wake the main loop, or have it go round once more. From any thread, and from a signal's handler: it waits for
/// nothing and takes no memory.
pub fn up() {
    ring(BELL.load(Ordering::Acquire));
}

/// Ring this one, which may be another thread's.
pub fn ring(bell: i32) {
    if bell >= 0 {
        // SAFETY: eight bytes that are there. (It fails where it was rung 2^64 times unheard, which is well.)
        unsafe { libc::write(bell, (&1u64 as *const u64).cast(), 8) };
    }
}

/// What was rung so far is heard.
pub fn hush(bell: &File) {
    let _ = (&*bell).read(&mut [0; 8]);
}

pub fn a_bell() -> io::Result<File> {
    // SAFETY: a new descriptor that nobody else has, or an error.
    unsafe {
        match libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) {
            fd if fd < 0 => Err(io::Error::last_os_error()),
            fd => Ok(File::from(OwnedFd::from_raw_fd(fd))),
        }
    }
}

/// Have this loop woken by [`up`] from here on, and by the end of every program that this one has started.
pub fn listen<D: 'static>(handle: &LoopHandle<'static, D>) -> Result<(), Box<dyn std::error::Error>> {
    let bell = a_bell()?;
    BELL.store(hears(handle, bell.try_clone()?)?, Ordering::Release);
    // That one is this process's until it ends.
    let _ = bell.into_raw_fd();
    // SAFETY: a handler that only rings, and what it is given is whole.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = on_child as extern "C" fn(libc::c_int) as libc::sighandler_t;
        action.sa_flags = libc::SA_RESTART | libc::SA_NOCLDSTOP;
        if libc::sigaction(libc::SIGCHLD, &action, std::ptr::null_mut()) < 0 {
            return Err(io::Error::last_os_error().into());
        }
    }
    Ok(())
}

extern "C" fn on_child(_: libc::c_int) {
    from_a_handler();
}

/// [`up`], for a signal's handler: what it interrupts does not find another error than its own.
pub fn from_a_handler() {
    // SAFETY: this thread's own `errno`.
    unsafe {
        let errno = libc::__errno_location();
        let was = *errno;
        up();
        *errno = was;
    }
}

/// The loop hears this bell. The number of its descriptor.
fn hears<D: 'static>(handle: &LoopHandle<'static, D>, bell: File) -> Result<i32, Box<dyn std::error::Error>> {
    let fd = bell.as_raw_fd();
    let source = Generic::new(bell, Interest::READ, Mode::Level);
    handle
        .insert_source(source, |_, bell, _| {
            let _ = (&**bell).read(&mut [0; 8]);
            Ok(PostAction::Continue)
        })
        .map_err(|e| e.error)?;
    Ok(fd)
}

/// Have the loop go round when there is something to read from a descriptor that is somebody else's, who reads it in
/// the loop's turn: this only wakes.
pub fn when_readable<D: 'static>(handle: &LoopHandle<'static, D>, fd: OwnedFd) -> Result<(), Box<dyn std::error::Error>> {
    let source = Generic::new(File::from(fd), Interest::READ, Mode::Level);
    handle.insert_source(source, |_, _, _| Ok(PostAction::Continue)).map_err(|e| e.error)?;
    Ok(())
}

/// Have the loop go round once when there is room to write to this descriptor, and do that then.
pub fn once_writable<D: 'static>(handle: &LoopHandle<'static, D>, fd: OwnedFd, then: impl Fn() + 'static) -> Result<(), Box<dyn std::error::Error>> {
    let source = Generic::new(File::from(fd), Interest::WRITE, Mode::Level);
    handle
        .insert_source(source, move |_, _, _| {
            then();
            Ok(PostAction::Remove)
        })
        .map_err(|e| e.error)?;
    Ok(())
}

/// **When the loop wakes although nothing has happened**: at the first time that something is due. Nothing due, it
/// sleeps for as long as it takes.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Due(Option<Instant>);

impl Due {
    /// Something is due then; or nothing is, by this.
    pub fn at(&mut self, when: impl Into<Option<Instant>>) {
        self.0 = match (self.0, when.into()) {
            (Some(one), Some(other)) => Some(one.min(other)),
            (one, other) => one.or(other),
        };
    }

    /// There is more to do already.
    pub fn now(&mut self) {
        self.at(Instant::now());
    }

    /// How long to sleep. `None` is until something happens.
    pub fn sleeps(self) -> Option<Duration> {
        self.0.map(|at| at.saturating_duration_since(Instant::now()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::reexports::calloop::EventLoop;

    #[test]
    fn who_does_not_read_is_written_to_again_once_there_is_room() {
        use std::io::Write;
        let mut event_loop: EventLoop<()> = EventLoop::try_new().unwrap();
        let (mut ours, mut theirs) = std::os::unix::net::UnixStream::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        while ours.write(&[0; 4096]).is_ok() {}
        let there = std::rc::Rc::new(std::cell::Cell::new(false));
        let told = there.clone();
        once_writable(&event_loop.handle(), ours.try_clone().unwrap().into(), move || told.set(true)).unwrap();
        event_loop.dispatch(Some(Duration::from_millis(20)), &mut ()).unwrap();
        assert!(!there.get(), "it is full");
        theirs.set_nonblocking(true).unwrap();
        while theirs.read(&mut [0; 65536]).is_ok() {}
        event_loop.dispatch(Some(Duration::from_secs(10)), &mut ()).unwrap();
        assert!(there.take() && ours.write(&[0]).is_ok());
        event_loop.dispatch(Some(Duration::from_millis(20)), &mut ()).unwrap();
        assert!(!there.get(), "it is told of it once");
    }

    #[test]
    fn it_sleeps_until_the_first_of_what_is_due_and_with_nothing_due_until_it_is_woken() {
        let mut due = Due::default();
        assert_eq!(due.sleeps(), None);
        let soon = Instant::now() + Duration::from_secs(60);
        due.at(None);
        due.at(soon + Duration::from_secs(60));
        due.at(soon);
        due.at(None);
        assert_eq!(due, Due(Some(soon)));
        due.now();
        assert_eq!(due.sleeps(), Some(Duration::ZERO));
    }

    #[test]
    fn a_ring_wakes_the_loop_once_whoever_rings_and_however_often() {
        let mut event_loop: EventLoop<()> = EventLoop::try_new().unwrap();
        let bell = hears(&event_loop.handle(), a_bell().unwrap()).unwrap();
        let slept = |event_loop: &mut EventLoop<()>, most: u64| {
            let began = Instant::now();
            event_loop.dispatch(Some(Duration::from_millis(most)), &mut ()).unwrap();
            began.elapsed()
        };
        // Rung before it sleeps, three times: that is one turn, and then it sleeps.
        (0..3).for_each(|_| ring(bell));
        assert!(slept(&mut event_loop, 20_000) < Duration::from_secs(10));
        assert!(slept(&mut event_loop, 50) >= Duration::from_millis(50));
        // And while it sleeps, by another thread.
        let rings = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            ring(bell);
        });
        assert!(slept(&mut event_loop, 20_000) < Duration::from_secs(10));
        rings.join().unwrap();
        // With no bell yet, nobody minds.
        ring(-1);
    }
}
