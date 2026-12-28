//! A sound of a film of the room, kept in step with the film's pictures: one reckoning, for the Deck's recorder
//! (`spatiand`'s `record.rs`) and the phone's and the Mac's (`spatiand-android`'s).
//!
//! A sound comes into a [`Ring`] as whatever plays or hears it hands it over, and is written one frame after the
//! other: its time in the film is how many of its frames have been written. The pictures have the recorder's clock.
//! So where nothing comes for a while -- an output with nothing to play, a microphone that is still being opened, a
//! disk that stood still for longer than the ring is long -- silence is written in its place, and what comes then is
//! where it was heard.

use std::sync::Arc;
use std::time::Duration;

use crate::ring::Ring;

/// So late a piece of it may be without there being a gap: it comes in bursts.
const LAG: Duration = Duration::from_millis(150);

pub struct FilmSound {
    ring: Arc<Ring>,
    channels: usize,
    rate: usize,
    /// How many frames of it have been written.
    frames: usize,
    /// Nothing is written yet, or what was written last was silence, for a stretch with nothing in it.
    silent: bool,
    /// How much of it waited when that was last looked at.
    waited: usize,
}

impl FilmSound {
    pub fn of(ring: Arc<Ring>, channels: usize, rate: u32) -> FilmSound {
        FilmSound { ring, channels, rate: rate as usize, frames: 0, silent: true, waited: 0 }
    }

    /// Writes what has come of it, the film being so long now; `ended`, all there is, and up to there. `write` is given
    /// whole frames, no more than a fifth of a second of them, and where in the sound the first of them is.
    pub fn goes_on<E>(&mut self, now: Duration, ended: bool, mut write: impl FnMut(usize, &[f32]) -> Result<(), E>) -> Result<(), E> {
        let at = |time: Duration| (time.as_secs_f64() * self.rate as f64) as usize;
        let (now, due) = (at(now), at(if ended { now } else { now.saturating_sub(LAG) }));
        let mut waits = self.ring.available() / self.channels;
        // Not in crumbs, each of which is a block of the file; but one that no more has come of may be the last before a
        // gap, and is not to be taken for what comes after it.
        let crumb = waits < self.rate / 50 && waits != std::mem::replace(&mut self.waited, waits);
        if waits > 0 && (ended || !crumb) {
            // It was heard until now. Where it does not go on from what is written, it is not put there: from then on
            // it would be too early by all that is missing.
            let began = now.saturating_sub(waits);
            if self.silent || began > self.frames + at(LAG) {
                self.is_silent(began, &mut write)?;
            }
            if self.frames == 0 && waits > now {
                // It was listened to before the film began.
                self.ring.skip((waits - now) * self.channels);
                waits = now;
            }
            let mut left = waits;
            while left > 0 {
                let mut sound = vec![0.0; left.min(self.rate / 5) * self.channels];
                self.ring.read(&mut sound);
                write(self.frames, &sound)?;
                self.frames += sound.len() / self.channels;
                left -= sound.len() / self.channels;
            }
            self.silent = false;
        }
        if self.frames < due {
            self.is_silent(due, &mut write)?;
            self.silent = true;
        }
        Ok(())
    }

    /// Silence up to there.
    fn is_silent<E>(&mut self, until: usize, write: &mut impl FnMut(usize, &[f32]) -> Result<(), E>) -> Result<(), E> {
        while self.frames < until {
            let frames = (until - self.frames).min(self.rate / 5);
            write(self.frames, &vec![0.0; frames * self.channels])?;
            self.frames += frames;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: usize = 48;

    /// A sound of which each frame says when it was heard, in frames since the film began and from one, in both its
    /// channels; none where nothing sounds. It is handed over 21 ms at a time, and the recorder comes round every 20.
    fn film(sounds: impl Fn(isize) -> bool, seconds: usize, stands: std::ops::Range<usize>) -> Vec<f32> {
        let ring = Arc::new(Ring::of(2 * 48_000, 2));
        let mut sound = FilmSound::of(ring.clone(), 2, 48_000);
        let mut written: Vec<f32> = Vec::new();
        // The sound is listened to from a little before the film begins.
        let mut handed = -10_000isize;
        let end = seconds * 1000;
        for ms in (0..end).step_by(20) {
            while handed + 1024 <= (ms * MS) as isize {
                let piece: Vec<f32> = (handed..handed + 1024).filter(|at| sounds(*at)).flat_map(|at| [if at < 0 { -1.0 } else { at as f32 + 1.0 }; 2]).collect();
                ring.write(&piece);
                handed += 1024;
            }
            if !stands.contains(&ms) {
                goes_on(&mut sound, ms, false, &mut written);
            }
        }
        goes_on(&mut sound, end, true, &mut written);
        written
    }

    fn goes_on(sound: &mut FilmSound, ms: usize, ended: bool, written: &mut Vec<f32>) {
        let write = |at: usize, sound: &[f32]| {
            assert_eq!(at * 2, written.len(), "one after the other");
            assert!(sound.len() <= 9600 * 2 && sound.chunks(2).all(|frame| frame.len() == 2 && frame[0] == frame[1]));
            written.extend(sound);
            Ok::<(), ()>(())
        };
        sound.goes_on(Duration::from_millis(ms as u64), ended, write).unwrap();
    }

    /// By how much each frame that is a sound's is later in the film than it was heard, at the least and at the most.
    fn late(written: &[f32]) -> (isize, isize) {
        let late: Vec<isize> = written.chunks(2).enumerate().filter(|(_, frame)| frame[0] != 0.0).map(|(at, frame)| at as isize + 1 - frame[0] as isize).collect();
        (*late.iter().min().expect("it is in the film"), *late.iter().max().unwrap())
    }

    /// It is in the film within these of when it was heard: a piece of it, and a round or two of the recorder's.
    const EXACT: std::ops::RangeInclusive<isize> = -(MS as isize)..=(50 * MS as isize);

    #[test]
    fn a_sound_is_in_the_film_when_it_was_heard_however_late_its_first_piece_comes() {
        for first in [-10_000, 0, 10, 40, 90, 140, 160, 400, 2500isize] {
            let written = film(|at| at >= first * MS as isize, 6, 0..0);
            let (least, most) = late(&written);
            assert!(EXACT.contains(&least) && EXACT.contains(&most), "one that begins after {first} ms is {} to {} ms late", least / MS as isize, most / MS as isize);
            assert_eq!(written.len(), 6 * 48_000 * 2, "and is as long as the film");
            // Of a fifth of a second that was heard before it began, no more is in it than a piece.
            assert!(written.iter().filter(|sample| **sample < 0.0).count() <= 1024 * 2);
        }
    }

    #[test]
    fn a_sound_with_gaps_in_it_is_in_the_film_when_it_was_heard() {
        for gap in [30, 100, 200, 1000isize] {
            let written = film(|at| at.rem_euclid(1500 * MS as isize) > gap * MS as isize, 9, 0..0);
            let (least, most) = late(&written);
            // Shorter ones than a piece may be late by are not told from that until there are more of them.
            let early = if gap < 150 { -(150 + 21) * MS as isize } else { *EXACT.start() };
            assert!((early..=*EXACT.end()).contains(&least) && EXACT.contains(&most), "gaps of {gap} ms: {} to {} ms late", least / MS as isize, most / MS as isize);
        }
    }

    #[test]
    fn a_sound_is_in_the_film_when_it_was_heard_after_a_disk_that_stood_still() {
        for stood_still in [100, 1000, 1900, 3000, 7000] {
            let written = film(|_| true, 12, 2000..2000 + stood_still);
            let (least, most) = late(&written);
            assert!(EXACT.contains(&least) && EXACT.contains(&most), "after {stood_still} ms: {} to {} ms late", least / MS as isize, most / MS as isize);
            // The ring has two seconds of it, and a little.
            let lost = written.chunks(2).filter(|frame| frame[0] == 0.0).count();
            assert!(lost <= (stood_still * MS).saturating_sub(2 * 48_000) + 50 * MS, "{lost} frames lost after {stood_still} ms");
        }
    }
}
