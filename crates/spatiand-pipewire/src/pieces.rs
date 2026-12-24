//! A recording or a sound for whoever does more with it than may be done while the sound card waits: writes it to
//! somebody, takes memory for it, encodes it, waits for more of it to be decoded.

use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::*};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use crate::stream::PlaysOn;
use crate::{Client, Fills, Sample, State, Stream, Wish};

/// A recording that is handed on in pieces, or a sound that is made in them, for as long as this is held. The last piece
/// may still be on its way as this goes, and whoever makes a sound may still be waited for.
pub struct Pieces {
    // It goes after the thread has been told to end: what the thread gives or is given in between is let go with it.
    _stream: Stream,
    ends: Arc<AtomicBool>,
    thread: std::thread::Thread,
}

impl Drop for Pieces {
    fn drop(&mut self) {
        self.ends.store(true, Release);
        self.thread.unpark();
    }
}

impl Client {
    /// As [`Client::records`], but `takes` is called on a thread of the recording's own, named `name`, which it may keep
    /// for a while, and always with so many frames. A quarter of a second may wait meanwhile; what comes after that is
    /// left out.
    pub fn records_in_pieces<S: Sample>(
        &self,
        name: &str,
        wish: &Wish,
        frames: usize,
        mut takes: impl FnMut(&[S]) + Send + 'static,
        told: impl FnMut(State) + Send + 'static,
    ) -> std::io::Result<Pieces> {
        let channels = wish.positions.len();
        let piece = frames * channels;
        let between = Arc::new(Between::<S>::of((wish.rate as usize / 4).max(2 * frames) * channels));
        let ends = Arc::new(AtomicBool::new(false));
        let (reads, ended) = (between.clone(), ends.clone());
        let thread = std::thread::Builder::new().name(name.into()).spawn(move || {
            let mut out = vec![S::SILENCE; piece];
            while !ended.load(Acquire) {
                match reads.read(&mut out) {
                    true => takes(&out),
                    false => std::thread::park(),
                }
            }
        })?;
        let thread = thread.thread().clone();
        let reader = thread.clone();
        let hears = move |sound: &[S]| {
            // Woken when there is a piece for it, and not by each that is not.
            if between.write(sound, channels) >= piece {
                reader.unpark();
            }
        };
        Ok(Pieces { _stream: self.records(wish, hears, told), ends, thread })
    }

    /// As [`Client::plays`], but `gives` is asked for the next so many frames on a thread of the sound's own, named
    /// `name`. It may take its time, and wait for as long as there is nothing to play: the output sleeps meanwhile. False
    /// from it ends the sound. `ahead` is how much waits for PipeWire at the least, and so how long `gives` may take; what
    /// waits as PipeWire goes is not heard by the next.
    pub fn plays_in_pieces<S: Sample>(
        &self,
        name: &str,
        wish: &Wish,
        frames: usize,
        ahead: Duration,
        mut gives: impl FnMut(&mut [S], &Clock) -> bool + Send + 'static,
        mut told: impl FnMut(State) + Send + 'static,
    ) -> std::io::Result<Pieces> {
        let channels = wish.positions.len();
        let ahead = (ahead.as_secs_f64() * wish.rate as f64) as usize;
        let clock = Clock(Arc::new(Taken {
            rate: wish.rate,
            channels,
            between: Default::default(),
            began: Instant::now(),
            zero: AtomicU64::new(0),
            until: AtomicU64::new(0),
            asked: AtomicUsize::new(0),
        }));
        // Twice what PipeWire may ask for at once (8192 frames), and what is asked to wait.
        let between = Arc::new(Between::<S>::of((2 * 8192 + ahead + 2 * frames) * channels));
        let _ = clock.0.between.set(between.clone());
        let writer = Arc::new(OnceLock::<std::thread::Thread>::new());
        let (left, asked) = (between.clone(), writer.clone());
        let told = move |state| {
            if matches!(state, State::Gone | State::Failed(_)) {
                // Nobody reads it now: that stream has ended, and the next is not made yet.
                left.read.store(left.written.load(Acquire), Release);
                // There is room again, and what is written into it says that there is a sound to play.
                if let Some(writer) = asked.get() {
                    writer.unpark();
                }
            }
            told(state);
        };
        let stream = self.plays(wish, Next { clock: clock.clone(), between: between.clone(), writer: writer.clone(), silent: 0 }, told);
        let ends = Arc::new(AtomicBool::new(false));
        let (ended, plays_on): (_, PlaysOn) = (ends.clone(), stream.handle());
        let thread = std::thread::Builder::new().name(name.into()).spawn(move || {
            let mut out = vec![S::SILENCE; frames * channels];
            while !ended.load(Acquire) {
                // What it asks for at once, and once more: the second is there as the first is taken.
                if clock.waits() >= ahead.max(2 * clock.0.asked.load(Relaxed).min(8192)) {
                    std::thread::park();
                } else if gives(&mut out, &clock) {
                    between.write(&out, channels);
                    plays_on.now();
                } else {
                    return;
                }
            }
        })?;
        let thread = thread.thread().clone();
        let _ = writer.set(thread.clone());
        thread.unpark();
        Ok(Pieces { _stream: stream, ends, thread })
    }
}

/// When what is given next is taken by PipeWire.
#[derive(Clone)]
pub struct Clock(Arc<Taken>);

struct Taken {
    rate: u32,
    channels: usize,
    between: OnceLock<Arc<dyn Waits>>,
    began: Instant,
    /// When the first frame of all would have been taken, had none waited since, in nanoseconds; and until when that
    /// holds: the next is asked for by then, or the output sleeps or has gone.
    zero: AtomicU64,
    until: AtomicU64,
    /// How many frames were asked for last.
    asked: AtomicUsize,
}

trait Waits: Send + Sync {
    /// How many samples ever were written, and how many read.
    fn counts(&self) -> (usize, usize);
}

impl<S: Send> Waits for Between<S> {
    fn counts(&self) -> (usize, usize) {
        let read = self.read.load(Acquire);
        (self.written.load(Acquire), read)
    }
}

impl Clock {
    /// When the next frame given is taken, by the pace at which the others are: a device that it goes into has it in the
    /// same moment, and it is heard whatever that takes later.
    pub fn next(&self) -> Instant {
        let (written, read) = self.counts();
        let now = self.0.began.elapsed();
        let at = if now.as_nanos() as u64 <= self.0.until.load(Acquire) {
            Duration::from_nanos(self.0.zero.load(Acquire)) + self.time(written)
        } else {
            now + self.time(written - read)
        };
        self.0.began + at.max(now)
    }

    fn counts(&self) -> (usize, usize) {
        let (written, read) = self.0.between.get().expect("set as it is made").counts();
        (written / self.0.channels, read / self.0.channels)
    }

    fn waits(&self) -> usize {
        let (written, read) = self.counts();
        written - read
    }

    fn time(&self, frames: usize) -> Duration {
        Duration::from_nanos((frames as u128 * 1_000_000_000 / self.0.rate as u128) as u64)
    }
}

/// PipeWire's side of what is given in pieces.
struct Next<S> {
    clock: Clock,
    between: Arc<Between<S>>,
    writer: Arc<OnceLock<std::thread::Thread>>,
    /// Frames of silence since the last sound.
    silent: usize,
}

impl<S: Sample> Fills<S> for Next<S> {
    fn fill(&mut self, out: &mut [S]) {
        let taken = &self.clock.0;
        let (now, read, asked) = (taken.began.elapsed(), self.clock.counts().1, out.len() / taken.channels);
        let lasts = self.clock.time(asked);
        taken.zero.store(now.saturating_sub(self.clock.time(read)).as_nanos() as u64, Release);
        taken.until.store((now + 2 * lasts).as_nanos() as u64, Release);
        taken.asked.store(asked, Relaxed);
        let had = self.between.read_some(out);
        out[had..].fill(S::SILENCE);
        self.silent = if had > 0 { 0 } else { self.silent.saturating_add(asked) };
        if let Some(writer) = self.writer.get() {
            writer.unpark();
        }
    }

    fn rests(&self) -> bool {
        // A second, so that it does not sleep between two words.
        self.silent >= self.clock.0.rate as usize && self.clock.waits() == 0
    }
}

/// What has been recorded and not been handed on: one thread writes, one reads, and neither waits for the other.
struct Between<S> {
    room: Box<[UnsafeCell<S>]>,
    /// How many samples ever were. Each has its place by its number.
    written: AtomicUsize,
    read: AtomicUsize,
}

// SAFETY: a place is the writer's until `written` is past it, and the reader's from then on until `read` is.
unsafe impl<S: Send> Sync for Between<S> {}

impl<S: Sample> Between<S> {
    fn of(samples: usize) -> Between<S> {
        Between { room: (0..samples).map(|_| UnsafeCell::new(S::SILENCE)).collect(), written: AtomicUsize::new(0), read: AtomicUsize::new(0) }
    }

    /// As much of this as there is room for, in whole frames. How much waits now.
    fn write(&self, sound: &[S], channels: usize) -> usize {
        let written = self.written.load(Relaxed);
        let waits = written - self.read.load(Acquire);
        let fits = sound.len().min((self.room.len() - waits) / channels * channels);
        for (at, sample) in (written..).zip(&sound[..fits]) {
            // SAFETY: this is the only writer, and the reader has been past what was there.
            unsafe { *self.room[at % self.room.len()].get() = *sample };
        }
        self.written.store(written + fits, Release);
        waits + fits
    }

    /// The next of it, where there is that much.
    fn read(&self, out: &mut [S]) -> bool {
        let read = self.read.load(Relaxed);
        if self.written.load(Acquire) - read < out.len() {
            return false;
        }
        self.read_some(out);
        true
    }

    /// As much of the next of it as there is. How much that was.
    fn read_some(&self, out: &mut [S]) -> usize {
        let read = self.read.load(Relaxed);
        let there = out.len().min(self.written.load(Acquire) - read);
        for (at, sample) in (read..).zip(&mut out[..there]) {
            // SAFETY: this is the only reader, and it has been written.
            *sample = unsafe { *self.room[at % self.room.len()].get() };
        }
        self.read.store(read + there, Release);
        there
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_there_is_no_room_for_is_left_out_in_whole_frames() {
        let between = Between::<i16>::of(8);
        let mut out = [0; 4];
        assert_eq!((between.write(&[1, 2, 3], 3), between.read(&mut out)), (3, false));
        assert_eq!((between.write(&[4, 5, 6, 7, 8, 9], 3), between.read(&mut out), out), (6, true, [1, 2, 3, 4]));
        assert_eq!((between.write(&[10, 11, 12, 13, 14, 15], 3), between.read(&mut out), out), (8, true, [5, 6, 10, 11]));
    }

    #[test]
    fn one_writes_and_another_reads() {
        const ALL: u32 = 100_000;
        let between = Arc::new(Between::<f32>::of(300));
        let writes = between.clone();
        let writer = std::thread::spawn(move || {
            let mut next = 0;
            while next < ALL {
                let sound: Vec<f32> = (next..next + 50).map(|sample| sample as f32).collect();
                if writes.room.len() - (writes.written.load(Relaxed) - writes.read.load(Acquire)) >= sound.len() {
                    writes.write(&sound, 1);
                    next += 50;
                }
            }
        });
        let (mut next, mut out) = (0, [0.0; 40]);
        while next < ALL {
            if between.read(&mut out) {
                assert!(out.iter().zip(next..).all(|(sample, is)| *sample == is as f32), "at {next}");
                next += 40;
            }
        }
        writer.join().unwrap();
    }
}
