//! A recording for whoever does more with it than may be done while the sound card waits: writes it to somebody,
//! takes memory for it, encodes it.

use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::*};
use std::sync::Arc;

use crate::{Client, Sample, State, Stream, Wish};

/// A recording that is handed on in pieces, for as long as this is held. The last piece may still be on its way as this
/// goes.
pub struct Pieces {
    // The first to go: nothing is written any more when the thread is told.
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
        for (at, sample) in (read..).zip(&mut *out) {
            // SAFETY: this is the only reader, and it has been written.
            *sample = unsafe { *self.room[at % self.room.len()].get() };
        }
        self.read.store(read + out.len(), Release);
        true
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
