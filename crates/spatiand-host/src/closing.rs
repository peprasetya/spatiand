//! **What a stranger has handed over is closed by a thread that has nothing else to do.**
//!
//! Anybody on the session bus can send this host a call with descriptors of their own, and whoever has one last
//! is the one to end what it stands for. That takes as long as its sender likes: a TCP socket with `SO_LINGER`
//! and bytes that its other end does not read ends when it has lingered; a file of a file system that is a
//! program of theirs (FUSE), when that has answered. So whoever has anything else to do closes none, and gives
//! it to this thread ([`later`]), which turns the lingering off first: whoever has a socket may.
//!
//! One that takes for ever holds up the others behind it, and each of those is a place in this process's table of
//! descriptors, of which there are a thousand. So whoever takes them asks whether there are too many
//! ([`behind`]), and takes no more then.
//!
//! (That the bus refuses them, for a connection that says it takes none, is no better way: dbus-daemon closes
//! what it refuses, on the one thread that serves everybody. Asked for something by somebody else, it answered
//! after the three seconds that a socket was made to linger, on 2026-12-23.)

use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::mpsc::{channel, SendError, Sender};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How many may wait to be closed. One message brings 253 at most, which the kernel sets, and dbus-daemon 16.
const MOST: usize = 64;

/// How long the thread is given to catch up where it is behind, in any [`SPELL`]. It closes tens of thousands in
/// that, and thousands on a computer that is busy, unless one holds it up; and nobody can have whoever asks wait
/// for more than this part of their time.
const CATCHES_UP: Duration = Duration::from_millis(100);
const SPELL: Duration = Duration::from_secs(1);

fn here() -> &'static Closing {
    static HERE: LazyLock<Closing> = LazyLock::new(|| Closing::by(close));
    #[cfg(test)]
    if let Some(own) = played::OWN.get() {
        return own;
    }
    &HERE
}

/// Have it closed, soon.
pub fn later(descriptor: OwnedFd) {
    here().later(descriptor);
}

/// Whether more wait to be closed than may.
pub fn behind() -> bool {
    here().behind()
}

struct Closing {
    /// `None`, where there is no such thread to be had.
    to: Option<Sender<OwnedFd>>,
    /// What waits; and that it is no more than may.
    waiting: Arc<(Mutex<Waiting>, Condvar)>,
}

struct Waiting {
    /// How many, with the one that is being closed.
    how_many: usize,
    /// What is left of [`CATCHES_UP`], in the spell that began then.
    patience: Duration,
    since: Instant,
}

fn held(waiting: &Mutex<Waiting>) -> MutexGuard<'_, Waiting> {
    waiting.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Closing {
    fn by(close: impl Fn(OwnedFd) + Send + 'static) -> Closing {
        let (to, come) = channel();
        let waiting = Arc::new((Mutex::new(Waiting { how_many: 0, patience: CATCHES_UP, since: Instant::now() }), Condvar::new()));
        let left = waiting.clone();
        let thread = move || {
            for descriptor in come {
                close(descriptor);
                let mut waiting = held(&left.0);
                waiting.how_many -= 1;
                if waiting.how_many == MOST {
                    left.1.notify_all();
                }
            }
        };
        let started = std::thread::Builder::new().name("closing".into()).spawn(thread);
        let to = started.map(|_| to).map_err(|e| log::warn!("what others hand over is closed where it comes: no thread can be started for that ({e})")).ok();
        Closing { to, waiting }
    }

    fn later(&self, descriptor: OwnedFd) {
        let Some(to) = &self.to else { return close(descriptor) };
        held(&self.waiting.0).how_many += 1;
        if let Err(SendError(descriptor)) = to.send(descriptor) {
            held(&self.waiting.0).how_many -= 1;
            close(descriptor);
        }
    }

    fn behind(&self) -> bool {
        let (waiting, caught_up) = &*self.waiting;
        let (mut waiting, now) = (held(waiting), Instant::now());
        if waiting.how_many > MOST && now - waiting.since >= SPELL {
            (waiting.patience, waiting.since) = (CATCHES_UP, now);
        }
        let patience = waiting.patience;
        let mut waiting = caught_up.wait_timeout_while(waiting, patience, |waiting| waiting.how_many > MOST).unwrap_or_else(PoisonError::into_inner).0;
        waiting.patience = patience.saturating_sub(now.elapsed());
        waiting.how_many > MOST
    }
}

/// Close it here, where nobody else waits meanwhile; a socket without lingering.
pub fn close(descriptor: OwnedFd) {
    let at_once = libc::linger { l_onoff: 0, l_linger: 0 };
    // SAFETY: an option's value, of the size given, read from this frame. (What is no socket has no such option.)
    unsafe { libc::setsockopt(descriptor.as_raw_fd(), libc::SOL_SOCKET, libc::SO_LINGER, (&raw const at_once).cast(), size_of_val(&at_once) as _) };
    drop(descriptor);
}

/// Something that takes long to close, for the tests.
#[cfg(test)]
pub mod played {
    use super::*;
    use std::cell::Cell;
    use std::io::Write;
    use std::net::{TcpListener, TcpStream};

    thread_local!(pub static OWN: Cell<Option<&'static Closing>> = const { Cell::new(None) });

    /// For as long as this is there, what the test's own thread gives to be closed is closed by another than what
    /// everybody else does: for a test that has it held up, or hands over more than most.
    pub struct Apart(Option<&'static Closing>, #[allow(dead_code)] Option<Sender<()>>);

    pub fn apart() -> Apart {
        by(close, None)
    }

    /// The same, and nothing is closed by it meanwhile: the first takes so long.
    pub fn held_up() -> Apart {
        let (goes_on, held_up) = channel();
        let waits = move |descriptor| {
            let _ = held_up.recv();
            close(descriptor);
        };
        by(waits, Some(goes_on))
    }

    fn by(close: impl Fn(OwnedFd) + Send + 'static, goes_on: Option<Sender<()>>) -> Apart {
        Apart(OWN.replace(Some(Box::leak(Box::new(Closing::by(close))))), goes_on)
    }

    impl Drop for Apart {
        fn drop(&mut self) {
            OWN.set(self.0);
        }
    }

    /// A socket that lingers for so many seconds when it is closed, and what has to be kept meanwhile: an other
    /// end that does not read.
    pub fn lingers(seconds: i32) -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (other, _) = listener.accept().unwrap();
        let linger = libc::linger { l_onoff: 1, l_linger: seconds };
        // SAFETY: as in `close`.
        let set = unsafe { libc::setsockopt(socket.as_raw_fd(), libc::SOL_SOCKET, libc::SO_LINGER, (&raw const linger).cast(), size_of_val(&linger) as _) };
        assert_eq!(set, 0);
        socket.set_nonblocking(true).unwrap();
        while (&socket).write(&[0; 1 << 16]).is_ok() {}
        (socket, other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some() -> OwnedFd {
        std::fs::File::open("/dev/null").unwrap().into()
    }

    #[test]
    fn nobody_waits_for_what_takes_long_to_close_and_too_many_that_wait_are_told_of() {
        let (goes_on, held_up) = channel::<()>();
        let (closed, seen) = channel();
        let closing = Closing::by(move |descriptor| {
            drop(descriptor);
            closed.send(()).unwrap();
            // Until the test lets it go.
            let _ = held_up.recv();
        });
        let began = Instant::now();
        closing.later(some());
        seen.recv().unwrap();
        for _ in 1..MOST {
            closing.later(some());
        }
        assert!(!closing.behind());
        closing.later(some());
        assert!(closing.behind());
        assert!(began.elapsed() < Duration::from_secs(5), "{:?}", began.elapsed());
        assert!(seen.try_recv().is_err());
        // It was waited for, and is not again before that spell is over.
        assert_eq!(held(&closing.waiting.0).patience, Duration::ZERO);
        assert!(closing.behind());
        held(&closing.waiting.0).since -= SPELL;
        let began = Instant::now();
        assert!(closing.behind() && began.elapsed() >= CATCHES_UP);
        assert_eq!(held(&closing.waiting.0).patience, Duration::ZERO);
        // One less, and it is not behind any more.
        goes_on.send(()).unwrap();
        seen.recv().unwrap();
        assert!(!closing.behind());
        drop(goes_on);
        for _ in 1..MOST {
            seen.recv().unwrap();
        }
    }

    #[test]
    fn a_socket_that_lingers_is_closed_at_once() {
        let (socket, _other) = played::lingers(10);
        let began = Instant::now();
        close(socket.into());
        assert!(began.elapsed() < Duration::from_secs(5), "{:?}", began.elapsed());
        // What is no socket is closed all the same.
        close(some());
    }
}
