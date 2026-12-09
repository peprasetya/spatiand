//! A bell a thread waits on until something it depends on has changed.
//!
//! The film's threads wait on things kept in many places at once -- queues, atomics, the
//! sound's own buffer -- which no one lock guards, so a plain condition variable on one of them
//! would miss a change made under another. Each of those changes rings the bell instead; the
//! waiting thread looks at what it waits for between being told the bell's count and sleeping,
//! and sleeps only while the count has not moved, so a change made in that moment is not
//! missed. Waiting this way costs nothing while nothing happens: they slept a few milliseconds
//! at a time before, and a paused film woke its threads about 170 times a second.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};

#[derive(Default)]
pub(crate) struct Bell {
    rung: Mutex<u64>,
    told: Condvar,
    /// How many threads are waiting or about to: a ring with none is a load and nothing more,
    /// for the callers that ring at a high rate (each packet taken, each sound output's call).
    waiters: AtomicUsize,
}

impl Bell {
    /// Tell every waiting thread that something has changed.
    pub(crate) fn ring(&self) {
        let mut rung = self.rung.lock().unwrap();
        *rung = rung.wrapping_add(1);
        drop(rung);
        self.told.notify_all();
    }

    /// Ring only if a thread is waiting. The waiter counts itself before it looks at what it
    /// waits for, so a change made after that look sees it counted and rings.
    pub(crate) fn ring_if_waited(&self) {
        if self.waiters.load(Ordering::SeqCst) > 0 {
            self.ring();
        }
    }

    /// Wait for as long as `blocked` says so, looking again each time the bell rings.
    pub(crate) fn wait_while(&self, mut blocked: impl FnMut() -> bool) {
        self.waiters.fetch_add(1, Ordering::SeqCst);
        loop {
            let ticket = *self.rung.lock().unwrap();
            if !blocked() {
                break;
            }
            let mut rung = self.rung.lock().unwrap();
            while *rung == ticket {
                rung = self.told.wait(rung).unwrap();
            }
        }
        self.waiters.fetch_sub(1, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    #[test]
    fn a_change_rung_wakes_the_waiter_and_none_is_missed() {
        for _ in 0..200 {
            let bell = Arc::new(Bell::default());
            let flag = Arc::new(AtomicBool::new(false));
            let (b, f) = (bell.clone(), flag.clone());
            let waiter = std::thread::spawn(move || b.wait_while(|| !f.load(Ordering::SeqCst)));
            flag.store(true, Ordering::SeqCst);
            bell.ring_if_waited();
            let until = Instant::now() + Duration::from_secs(2);
            while !waiter.is_finished() {
                assert!(Instant::now() < until, "the waiter missed the change");
                std::thread::yield_now();
            }
            waiter.join().unwrap();
        }
    }
}
