//! A queue between the thread that renders a window's sound and the thread that plays it.
//!
//! There are two of them and they are not in step. A window's audio arrives when its app
//! decides to produce some; the glasses ask for audio when the sound card's clock says so.
//! Neither may wait for the other — both are real-time callbacks where blocking is a dropout —
//! so what sits between them has to be a queue that never locks, never allocates, and never
//! makes either side wait for the other to finish.
//!
//! Exactly one thread writes and exactly one reads, which is what makes this possible without
//! locks: each side has one of the two counters. Only where there is no more room does the writer
//! move the reader's, and then neither may take it back: see [`Ring::read_to`]. The counters run
//! forever and are wrapped only when used, so a full ring and an empty one are never mistaken for
//! each other — the bug that a plain pair of wrapped indices invites.
//!
//! ## What happens when it runs dry, and why that is the right answer
//!
//! An under-run is filled with silence rather than by waiting or by repeating what came
//! before. Waiting would stall the sound card and take out every other window's audio with it,
//! and repeating turns a gap into a buzz. A window whose app has stopped producing should go
//! quiet, which is exactly what silence does.
//!
//! An over-run drops the oldest audio instead of the newest. A window that produces faster than
//! the card consumes is drifting, and the listener would rather lose a moment than fall
//! progressively further behind the picture.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

/// A single-producer, single-consumer queue of samples.
pub struct Ring {
    /// The samples, as their bits. The counters keep apart what is written and what is read, but for
    /// the oldest where there is no more room: of that a reader gets the old one or the new.
    samples: Box<[AtomicU32]>,
    /// How many samples have ever been written. Owned by the producer.
    written: AtomicUsize,
    /// How many samples have ever been read, or never will be. The consumer's; see [`Ring::read_to`].
    read: AtomicUsize,
    capacity: usize,
    /// How many samples it holds at the most: as many whole frames as there is room for. What is left out
    /// where there is no more room is so many less than was written, so the reader stays at a frame's start.
    holds: usize,
}

impl Ring {
    /// A ring holding `capacity` samples, rounded up to a power of two so wrapping is a mask.
    pub fn new(capacity: usize) -> Ring {
        Ring::of(capacity, 1)
    }

    /// A ring for frames of so many channels, with room for `frames` of them or more. It is written and read
    /// in whole frames, and where there is no more room whole frames are left out: with a count of channels
    /// that is no power of two (5.1, 7.1.4) the room is no whole number of them, and the oldest sample that
    /// still fits is in the middle of one. Left there, the reader took every channel for another from then
    /// on.
    pub fn of(frames: usize, channels: usize) -> Ring {
        let channels = channels.max(1);
        let capacity = (frames * channels).next_power_of_two().max(2);
        Ring {
            samples: (0..capacity).map(|_| AtomicU32::new(0)).collect(),
            written: AtomicUsize::new(0),
            read: AtomicUsize::new(0),
            capacity,
            holds: capacity - capacity % channels,
        }
    }

    /// How many samples it holds at the most.
    pub fn capacity(&self) -> usize {
        self.holds
    }

    /// How many samples are waiting to be read.
    pub fn available(&self) -> usize {
        self.written
            .load(Ordering::Acquire)
            .wrapping_sub(self.read.load(Ordering::Acquire))
    }

    /// Add samples, dropping the oldest if there is no room.
    ///
    /// Returns how many had to be dropped, which is worth logging: a ring that keeps
    /// overflowing means the two clocks have genuinely diverged rather than merely jittered.
    pub fn write(&self, input: &[f32]) -> usize {
        let written = self.written.load(Ordering::Relaxed);
        let read = self.read.load(Ordering::Acquire);
        let free = self.holds.saturating_sub(written.wrapping_sub(read));

        // More than the whole ring: only the tail could ever be heard anyway. Whatever is
        // trimmed here counts as dropped just as much as what is pushed out below -- it is
        // audio that was handed over and will not be played -- and leaving it out of the
        // count would report a healthy ring while it threw sound away.
        let (input, trimmed) = if input.len() > self.holds {
            (
                &input[input.len() - self.holds..],
                input.len() - self.holds,
            )
        } else {
            (input, 0)
        };
        let dropped = trimmed + input.len().saturating_sub(free);
        // It has its place all the same: see [`Ring::written`].
        let written = written.wrapping_add(trimmed);

        for (i, &s) in input.iter().enumerate() {
            self.samples[written.wrapping_add(i) % self.capacity].store(s.to_bits(), Ordering::Relaxed);
        }
        self.written
            .store(written.wrapping_add(input.len()), Ordering::Release);

        if dropped > 0 {
            // The oldest audio is now behind the reader; move it up so the reader does not
            // read samples that have been overwritten underneath it.
            self.read_to(written.wrapping_add(input.len()).wrapping_sub(self.holds));
        }
        dropped
    }

    /// Fill `out` from the ring, padding with silence if there is not enough.
    ///
    /// Returns how many samples were short. Silence rather than a stall: a window whose app
    /// has stopped producing should go quiet, and making the sound card wait would take out
    /// every other window with it.
    pub fn read(&self, out: &mut [f32]) -> usize {
        let read = self.read.load(Ordering::Relaxed);
        let written = self.written.load(Ordering::Acquire);
        let ready = written.wrapping_sub(read).min(out.len());

        for (i, slot) in out[..ready].iter_mut().enumerate() {
            *slot = f32::from_bits(self.samples[read.wrapping_add(i) % self.capacity].load(Ordering::Relaxed));
        }
        out[ready..].fill(0.0);
        self.read_to(read.wrapping_add(ready));
        out.len() - ready
    }

    /// Move the reader on to this place, unless it is further on by now. Whichever of the two sides
    /// does it, the other may have in the meantime; taken back behind that, the reader would be further
    /// behind the writer than the ring is long, and some of the sound be heard twice.
    fn read_to(&self, place: usize) {
        let mut read = self.read.load(Ordering::Relaxed);
        while place.wrapping_sub(read) as isize > 0 {
            match self.read.compare_exchange_weak(read, place, Ordering::Release, Ordering::Relaxed) {
                Ok(_) => return,
                Err(now) => read = now,
            }
        }
    }

    /// Where the writer is: how many samples have ever been written.
    pub fn written(&self) -> usize {
        self.written.load(Ordering::Acquire)
    }

    /// Where the reader is: how many of them have been read, or never will be.
    pub fn taken(&self) -> usize {
        self.read.load(Ordering::Acquire)
    }

    /// Leave out the next `samples` of what is waiting, or all there is of it. The reader's.
    pub fn skip(&self, samples: usize) {
        let read = self.read.load(Ordering::Relaxed);
        let ready = self.written.load(Ordering::Acquire).wrapping_sub(read);
        self.read_to(read.wrapping_add(samples.min(ready)));
    }

    /// Throw away everything waiting, for when a window's sound is no longer wanted.
    pub fn clear(&self) {
        self.read_to(self.written.load(Ordering::Acquire));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_goes_in_comes_out_in_order() {
        let r = Ring::new(16);
        assert_eq!(r.write(&[1.0, 2.0, 3.0]), 0);
        let mut out = [0.0; 3];
        assert_eq!(r.read(&mut out), 0);
        assert_eq!(out, [1.0, 2.0, 3.0]);
        assert_eq!(r.available(), 0);
    }

    #[test]
    fn reading_more_than_there_is_gives_silence_rather_than_stale_audio() {
        // The under-run case, which is a window whose app has gone quiet. Repeating the last
        // buffer would turn a gap into a buzz.
        let r = Ring::new(16);
        r.write(&[1.0, 2.0]);
        let mut out = [9.0; 5];
        assert_eq!(r.read(&mut out), 3, "should have reported the shortfall");
        assert_eq!(out, [1.0, 2.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn an_empty_ring_reads_as_silence() {
        let r = Ring::new(8);
        let mut out = [1.0; 4];
        assert_eq!(r.read(&mut out), 4);
        assert_eq!(out, [0.0; 4]);
    }

    /// Six channels, each frame says which it is in every sample and each sample which channel it is. Whatever
    /// is written at once and however much does not fit, what is read begins at a frame's first channel.
    #[test]
    fn what_is_left_out_of_frames_of_six_or_twelve_is_whole_frames() {
        for channels in [6usize, 12] {
            for at_once in [1usize, 7, 100, 3_000] {
                let r = Ring::of(64, channels);
                assert_eq!(r.capacity() % channels, 0);
                let mut frame = 0;
                let mut out = vec![0.0; 2 * channels];
                for round in 0..40 {
                    let piece: Vec<f32> = (frame..frame + at_once).flat_map(|f| (0..channels).map(move |c| (f * 100 + c) as f32)).collect();
                    frame += at_once;
                    r.write(&piece);
                    // The reader takes two frames now and then, so that the ring is full most of the time.
                    if round % 3 == 0 {
                        let short = r.read(&mut out);
                        assert_eq!(short % channels, 0);
                        for (i, s) in out[..out.len() - short].iter().enumerate() {
                            assert_eq!(*s as usize % 100, i % channels, "{channels} channels, {at_once} frames at once, round {round}: {out:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn overflowing_drops_the_oldest_and_says_so() {
        // A window running fast should lose a moment rather than fall ever further behind the
        // picture, so the newest audio is the audio that survives.
        let r = Ring::new(4);
        assert_eq!(r.write(&[1.0, 2.0, 3.0, 4.0]), 0);
        assert_eq!(r.write(&[5.0, 6.0]), 2);
        let mut out = [0.0; 4];
        r.read(&mut out);
        assert_eq!(out, [3.0, 4.0, 5.0, 6.0]);
    }

    #[test]
    fn a_write_larger_than_the_whole_ring_keeps_its_tail() {
        let r = Ring::new(4);
        let dropped = r.write(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
        assert_eq!(
            dropped, 2,
            "the two trimmed samples were not counted as dropped"
        );
        assert_eq!((r.taken(), r.written()), (2, 6), "and their places are not another's");
        let mut out = [0.0; 4];
        r.read(&mut out);
        assert_eq!(out, [3.0, 4.0, 5.0, 6.0]);
    }

    #[test]
    fn what_is_left_out_is_the_oldest() {
        let r = Ring::new(16);
        r.write(&[1.0, 2.0, 3.0, 4.0]);
        r.skip(3);
        let mut out = [0.0; 1];
        assert_eq!((r.taken(), r.read(&mut out), out), (3, 0, [4.0]));
        // And no more than there is.
        r.write(&[5.0, 6.0]);
        r.skip(9);
        assert_eq!((r.available(), r.taken()), (0, 6));
    }

    #[test]
    fn the_indices_survive_running_round_many_times() {
        // A plain pair of wrapped indices cannot tell a full ring from an empty one, and the
        // symptom is audio that is fine for hours and then silent. These count forever and
        // are wrapped only where they are used.
        let r = Ring::new(8);
        let mut out = [0.0; 3];
        for round in 0..1000 {
            let v = round as f32;
            r.write(&[v, v + 0.1, v + 0.2]);
            assert_eq!(r.read(&mut out), 0, "starved on round {round}");
            assert_eq!(out, [v, v + 0.1, v + 0.2], "wrong on round {round}");
        }
    }

    #[test]
    fn clearing_leaves_nothing_behind() {
        let r = Ring::new(8);
        r.write(&[1.0, 2.0, 3.0]);
        r.clear();
        assert_eq!(r.available(), 0);
        let mut out = [9.0; 2];
        assert_eq!(r.read(&mut out), 2);
        assert_eq!(out, [0.0, 0.0]);
    }

    #[test]
    fn a_writer_and_a_reader_on_two_threads_agree_on_every_sample() {
        // The claim the whole type rests on. Run under a thread sanitiser this is where a
        // missing acquire or release would show up; run plainly it still catches an index
        // that is simply wrong.
        use std::sync::Arc;
        const TOTAL: usize = 200_000;
        let ring = Arc::new(Ring::new(1024));
        let writer = {
            let ring = Arc::clone(&ring);
            std::thread::spawn(move || {
                let mut n = 0usize;
                while n < TOTAL {
                    let chunk: Vec<f32> = (0..64).map(|i| (n + i) as f32).collect();
                    // Wait for room rather than dropping, so the test can check every sample.
                    while ring.capacity() - ring.available() < chunk.len() {
                        std::hint::spin_loop();
                    }
                    ring.write(&chunk);
                    n += 64;
                }
            })
        };
        let mut expect = 0usize;
        let mut out = [0.0f32; 64];
        while expect < TOTAL {
            if ring.available() >= out.len() {
                assert_eq!(ring.read(&mut out), 0);
                for (i, got) in out.iter().enumerate() {
                    assert_eq!(*got, (expect + i) as f32, "at sample {}", expect + i);
                }
                expect += out.len();
            } else {
                std::hint::spin_loop();
            }
        }
        writer.join().unwrap();
    }

    #[test]
    fn the_reader_keeps_its_place_while_more_is_written_than_there_is_room_for() {
        // As what a link has held back is, all at once.
        use std::sync::Arc;
        let ring = Arc::new(Ring::new(1024));
        let writer = {
            let ring = Arc::clone(&ring);
            std::thread::spawn(move || {
                for n in 0..200_000 {
                    ring.write(&[n as f32; 64]);
                }
            })
        };
        let mut out = [0.0; 48];
        while !writer.is_finished() {
            ring.read(&mut out);
        }
        writer.join().expect("there is room again for what comes next");
        assert!(ring.available() <= ring.capacity(), "{} samples wait in a ring of {}", ring.available(), ring.capacity());
    }
}
