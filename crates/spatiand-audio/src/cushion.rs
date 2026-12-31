//! How much of a sound is in hand while it is played, where it comes from another computer or another
//! program: one rule, on every device.
//!
//! What is in hand covers for what comes late. A link that stands still for longer than that is heard,
//! and then what it had held back comes after all. Played as it is, all that follows would be late by as
//! much as was missed, in a film to its end, while the picture beside it is on time again within a few
//! frames. So there is never more than so much in hand: where there would be, the oldest is left out, in
//! one piece, and the sound is back where it was. It never catches up by being played faster.
//!
//! That also bounds what a computer brings whose clock is a little faster than this one's, and what
//! gathers before an output that stood still itself.
//!
//! **How much too much is.** What is in hand swings by itself, with how late the link brings each piece
//! and with how much is handed over at a time at either end: by up to 60 ms, over a wireless link that
//! does not stand still. So a sound from another computer may have 60 or 70 more than it begins with, or it
//! would be cut without any stall. No more: by as much as it is later than the picture it lies behind
//! it, and from 125 ms on that is noticed (ITU-R BT.1359). docs/remote.md has the measurements.
//!
//! On every device the output asks for a sound as it plays it, and what is in hand is what is [`Held`]:
//! on Linux PipeWire asks (`player.rs`, and the host's microphone in `spatiand-host`), on the phone and the
//! Mac the engine does (`server_fed.rs`). Everything that decides is here, where it is tested without any.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::ring::Ring;

/// For a sound from another computer on the phone and the Mac, in milliseconds: with how much it begins,
/// which is what a burst of WiFi can be late by without being heard, and the most there is. 80 were not
/// enough on the Beam Pro's WiFi, which loses bursts of packets.
pub const FROM_AFAR_MS: (usize, usize) = (150, 210);
/// The same on the Deck and on any other Linux: 60 is what it takes over WiFi there (docs/remote.md). With the 21 that
/// PipeWire asks for at a time there it is never later than 150.
pub const FROM_AFAR_LINUX_MS: (usize, usize) = (60, 130);
/// The same for a sound that is made on the phone or the Mac itself, which is never late: enough for the two callbacks --
/// the one it is taken in and the one it is played in -- not to be in step. It may have 90 more than it
/// begins with, as a player that was held up itself hands over all that it missed at once: as far as that
/// is not too late to be with its picture, nothing of it is left out.
pub const FROM_HERE_MS: (usize, usize) = (30, 120);

/// For the buddy's voice on a host, where an application records it.
pub const VOICE_MS: (usize, usize) = (40, 100);

/// How much is in hand, in frames of the sound, beside what an output asks for at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cushion {
    /// With so much a sound begins, silence as far as it has not come yet.
    pub ahead: usize,
    /// More there never is, once what was asked for has been taken.
    pub most: usize,
}

impl Cushion {
    /// These, in milliseconds, at so many frames a second.
    pub const fn of((ahead, most): (usize, usize), rate: usize) -> Cushion {
        Cushion { ahead: rate * ahead / 1000, most: rate * most / 1000 }
    }

    /// How much silence goes before a sound that has nothing before it, and of which so much is here.
    pub const fn silence(self, here: usize) -> usize {
        self.ahead.saturating_sub(here)
    }

    /// How much of a sound is left out, its oldest, where so much of it is in hand.
    pub const fn too_old(self, in_hand: usize) -> usize {
        if in_hand > self.most {
            in_hand - self.ahead
        } else {
            0
        }
    }
}

/// Which silences of a sound are sent to another computer: those within it, so that what follows one is not
/// heard sooner than it was played. Silence costs as much on the link as sound does, and one that lasts is not
/// sent; but the other end is told of it by nothing else than that nothing comes. What it had in hand it plays on, and
/// what came next lay directly behind that: a pause was shorter by as much as was in hand, up to [`FROM_AFAR_MS`], or
/// gone, what followed was so much before its picture, and there was that much less in hand for what the link brings
/// late. Until 2026-12-31 no silence was sent.
#[derive(Debug, Clone)]
pub struct Silences {
    /// How much silence it has been since the last sound, and how much of that was left out, in frames. More than there
    /// can be, where there has been no sound.
    lasts: usize,
    left_out: usize,
    rate: usize,
}

/// So much of a silence is sent, in milliseconds.
const SILENCE_MS: usize = 1000;
/// What was left out of one is made up for as the sound goes on, up to so much: more than any other end has in hand,
/// [`FROM_AFAR_MS`] and what an output asks for at a time. After a longer one it begins as a sound does.
const MADE_UP_MS: usize = 300;

impl Silences {
    pub fn new(rate: usize) -> Silences {
        Silences { lasts: usize::MAX, left_out: usize::MAX, rate }
    }

    /// The next so many frames of the sound, silent or not: whether they are sent, and if so after how many frames of
    /// silence.
    pub fn sends(&mut self, frames: usize, silent: bool) -> Option<usize> {
        if !silent {
            self.lasts = 0;
            let left_out = std::mem::take(&mut self.left_out);
            return Some(if left_out <= self.rate * MADE_UP_MS / 1000 { left_out } else { 0 });
        }
        self.lasts = self.lasts.saturating_add(frames);
        if self.lasts <= self.rate * SILENCE_MS / 1000 {
            return Some(0);
        }
        self.left_out = self.left_out.saturating_add(frames);
        None
    }
}

/// **What a piece of a picture leaves of its packet to the sound, while there is any**, on the way from a host. A
/// packet takes what waits of the pictures first, which are datagrams, and what fits beside that of the streams,
/// whatever their priority. While the link keeps up nothing waits. But after it stood still, and on one that the
/// pictures fill, each packet was full of a picture, and the sound came when none was left: a second later, or never as
/// it should (until 2026-12-31).
#[derive(Debug, Clone, Default)]
pub struct Beside {
    /// When there was a sound to send last.
    sounded: Option<Instant>,
}

impl Beside {
    /// So much is the sound of one application on a link of 8 Mbit/s, and of three on one of 24.
    const LEFT: usize = 300;
    /// How long after the last of a sound it may still wait to be sent.
    const LASTS: Duration = Duration::from_secs(1);

    /// There is sound to send.
    pub fn a_sound(&mut self) {
        self.sounded = Some(Instant::now());
    }

    /// How large a piece of a picture is made now, where the path takes one of so much.
    pub fn a_picture(&self, path: Option<usize>) -> usize {
        let path = path.unwrap_or(1200);
        let sounds = self.sounded.is_some_and(|at| at.elapsed() < Beside::LASTS);
        let left = if sounds { path.saturating_sub(Beside::LEFT).max(path / 2) } else { path };
        left.min(1400)
    }
}

/// A sound that is held until an output asks for it, in so many channels; and beside it the same sound as so
/// many speakers, frame for frame, while a recording wants it.
///
/// As with a [`Ring`], one thread writes and one reads, and neither waits for the other.
pub struct Held {
    sound: Ring,
    channels: usize,
    beside: Ring,
    speakers: usize,
    /// How much silence is still to go before it, in frames: none while it is played, and [`NOTHING`]
    /// while there is nothing to play. The reader's.
    silence: AtomicUsize,
    /// What was in hand has been let go of, and the reader is yet to see it.
    cleared: AtomicBool,
    /// There is no output that would play it.
    away: AtomicBool,
    /// Whether there is anything beside it. The writer's, as is the next.
    has_beside: AtomicBool,
    /// By how many samples what is beside the sound's first frame lies further on in its own ring. What
    /// lies there is found by its place, so that the two stay together whatever is left out of either.
    offset: AtomicUsize,
    /// How often it has run dry, and how many frames came too late, since [`Gaps`] looked.
    dry: AtomicUsize,
    too_old: AtomicUsize,
}

/// Nothing to play, and nothing has come: see [`Held::silence`].
const NOTHING: usize = usize::MAX;

/// What became of a sound that was read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Read {
    /// It ran dry.
    pub dry: bool,
    /// So many frames came too late to be played, and were left out.
    pub too_old: usize,
    /// There was nothing of it to play, or it has not begun yet.
    pub silent: bool,
}

impl Held {
    /// Room for so many frames of so many channels, and beside them for as many of so many speakers.
    pub fn new(frames: usize, channels: usize, speakers: usize) -> Held {
        Held {
            sound: Ring::of(frames, channels),
            channels,
            beside: Ring::of(frames, speakers),
            speakers,
            silence: AtomicUsize::new(NOTHING),
            cleared: AtomicBool::new(false),
            away: AtomicBool::new(false),
            has_beside: AtomicBool::new(false),
            offset: AtomicUsize::new(0),
            dry: AtomicUsize::new(0),
            too_old: AtomicUsize::new(0),
        }
    }

    /// More of the sound, and what goes beside it.
    pub fn write(&self, sound: &[f32], beside: Option<&[f32]>) {
        if self.away.load(Ordering::Acquire) {
            return;
        }
        if let Some(beside) = beside {
            if !self.has_beside.load(Ordering::Relaxed) {
                // What waits already has nothing beside it.
                self.beside.clear();
                self.offset.store(self.beside.written().wrapping_sub(self.sound.written() / self.channels * self.speakers), Ordering::Relaxed);
            }
            self.beside.write(beside);
        }
        self.has_beside.store(beside.is_some(), Ordering::Release);
        self.sound.write(sound);
    }

    /// Whether there is any of it to play still.
    pub fn waits(&self) -> bool {
        self.sound.available() > 0
    }

    /// Whether nothing of it is heard any more, so that what is written next follows a silence. The writer's
    /// to ask.
    pub fn is_silent(&self) -> bool {
        !self.waits() && (self.cleared.load(Ordering::Relaxed) || self.silence.load(Ordering::Relaxed) == NOTHING)
    }

    /// Nothing that is in hand is to be played, and what comes next begins as a sound does. Anybody's to
    /// say, whoever writes and reads meanwhile.
    pub fn clear(&self) {
        self.sound.clear();
        self.cleared.store(true, Ordering::Release);
    }

    /// What played it has gone, for as long as that takes: all that comes until it is back is too old by then. It is
    /// let go of as it comes, with what was in hand.
    pub fn has_no_output(&self) {
        self.away.store(true, Ordering::Release);
        self.clear();
    }

    /// It is back, and what comes now begins as a sound does.
    pub fn has_an_output(&self) {
        if self.away.load(Ordering::Relaxed) {
            // With what was on its way in as it went.
            self.clear();
            self.away.store(false, Ordering::Release);
        }
    }

    /// The next of it, and of what is beside it: silence as far as there is none.
    ///
    /// A sound begins once its cushion is here; and one that is shorter, when it has waited for as long
    /// as the cushion is. It begins where that is, in the middle of what is asked for if need be: an output
    /// may ask for 20 ms at a time, and by so much it would be late for good.
    pub fn read(&self, cushion: Cushion, out: &mut [f32], beside: Option<&mut [f32]>) -> Read {
        let asked = out.len() / self.channels;
        let here = self.sound.available() / self.channels;
        // Whatever is asked for at a time is there when it begins, and is not what is in hand.
        let cushion = Cushion { ahead: cushion.ahead.max(asked), most: cushion.most + asked };
        let was = if self.cleared.swap(false, Ordering::Acquire) { NOTHING } else { self.silence.load(Ordering::Relaxed) };
        let waits = if was == NOTHING && here > 0 { cushion.ahead } else { was };
        let silence = if here >= asked { waits.min(cushion.silence(here)) } else { waits };
        if silence > 0 && silence >= asked {
            out.fill(0.0);
            if let Some(beside) = beside {
                beside.fill(0.0);
            }
            let left = if waits == NOTHING { NOTHING } else { waits - asked };
            self.silence.store(left, Ordering::Relaxed);
            return Read { silent: true, ..Read::default() };
        }
        let too_old = cushion.too_old(here);
        self.sound.skip(too_old * self.channels);
        if let Some(beside) = beside {
            let (before, beside) = beside.split_at_mut(silence * self.speakers);
            before.fill(0.0);
            self.read_beside(beside);
        }
        let (before, out) = out.split_at_mut(silence * self.channels);
        before.fill(0.0);
        let dry = self.sound.read(out) > 0;
        self.silence.store(if dry { NOTHING } else { 0 }, Ordering::Relaxed);
        self.dry.fetch_add(dry.into(), Ordering::Relaxed);
        self.too_old.fetch_add(too_old, Ordering::Relaxed);
        Read { dry, too_old, silent: false }
    }

    /// What is beside the frames of the sound that are read next.
    fn read_beside(&self, out: &mut [f32]) {
        if !self.has_beside.load(Ordering::Acquire) {
            out.fill(0.0);
            return;
        }
        let at = (self.sound.taken() / self.channels * self.speakers).wrapping_add(self.offset.load(Ordering::Relaxed));
        let behind = at.wrapping_sub(self.beside.taken()) as isize;
        self.beside.skip(behind.max(0) as usize);
        let (nothing, some) = out.split_at_mut((-behind.min(0) as usize).min(out.len()));
        nothing.fill(0.0);
        self.beside.read(some);
    }
}

/// Where a sound was interrupted, for the log: the evidence when somebody reports a flicker. Kept by whoever
/// writes the sound.
pub struct Gaps {
    /// When the last of it came, and when something was told.
    came: Instant,
    told: Instant,
    times: usize,
    too_old: usize,
}

impl Default for Gaps {
    fn default() -> Gaps {
        let now = Instant::now();
        Gaps { came: now, told: now, times: 0, too_old: 0 }
    }
}

impl Gaps {
    /// More of the sound comes.
    pub fn more_comes(&mut self, sound: &Held, now: Instant) {
        // One that has run dry was interrupted if it goes on. After longer than this it had ended.
        let dry = sound.dry.swap(0, Ordering::Relaxed) > 0;
        self.times += usize::from(dry && now.saturating_duration_since(self.came) < Duration::from_secs(1));
        self.too_old += sound.too_old.swap(0, Ordering::Relaxed);
        self.came = now;
    }

    /// How often it was interrupted and how many frames of it came too late, if any, since that was told; and no
    /// sooner after that than this.
    pub fn tell(&mut self, after: Duration, now: Instant) -> Option<(usize, usize)> {
        let some = self.times + self.too_old > 0 && now.saturating_duration_since(self.told) >= after;
        some.then(|| {
            self.told = now;
            (std::mem::take(&mut self.times), std::mem::take(&mut self.too_old))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: usize = 48_000;
    const SPEAKERS: usize = 12;
    const FROM_AFAR: Cushion = Cushion::of(FROM_AFAR_MS, RATE);
    const FROM_AFAR_LINUX: Cushion = Cushion::of(FROM_AFAR_LINUX_MS, RATE);
    const FROM_HERE: Cushion = Cushion::of(FROM_HERE_MS, RATE);

    const fn frames(ms: usize) -> usize {
        RATE * ms / 1000
    }

    /// A sound whose every frame says which it is, and what is heard of it.
    struct Playing {
        held: Held,
        cushion: Cushion,
        /// How much the output asks for at a time, in frames.
        asks: usize,
        recorded: bool,
        written: usize,
        /// The time now, in frames, and what was heard at each: which frame, from one, or none.
        heard: Vec<usize>,
        /// The same from the speakers beside it.
        beside: Vec<usize>,
        too_old: usize,
        dry: usize,
        /// How much of it had come, at the most, as the first of what was asked for was played, with that itself.
        latest: usize,
    }

    impl Playing {
        fn new(cushion: Cushion, asks: usize) -> Playing {
            Playing { held: Held::new(12_000, 2, SPEAKERS), cushion, asks, recorded: false, written: 0, heard: Vec::new(), beside: Vec::new(), too_old: 0, dry: 0, latest: 0 }
        }

        /// So many frames of the sound arrive at once.
        fn arrive(&mut self, count: usize) {
            for piece in (0..count).step_by(480) {
                let numbers = self.written + 1 + piece..self.written + 1 + (piece + 480).min(count);
                let sound: Vec<f32> = numbers.clone().flat_map(|n| [n as f32; 2]).collect();
                let beside: Vec<f32> = numbers.flat_map(|n| (0..SPEAKERS).map(move |s| n as f32 + s as f32 / 16.0)).collect();
                self.held.write(&sound, self.recorded.then_some(&beside[..]));
            }
            self.written += count;
        }

        /// The output asks once.
        fn play(&mut self) {
            let mut out = vec![9.0f32; self.asks * 2];
            let mut beside = vec![9.0f32; if self.recorded { self.asks * SPEAKERS } else { 0 }];
            let read = self.held.read(self.cushion, &mut out, self.recorded.then_some(&mut beside[..]));
            self.too_old += read.too_old;
            self.dry += usize::from(read.dry);
            if out[0] > 0.0 {
                self.latest = self.latest.max(self.written + 1 - out[0] as usize);
            }
            self.heard.extend(out.chunks(2).map(|pair| {
                assert_eq!(pair[0], pair[1], "left and right are of one frame");
                pair[0] as usize
            }));
            self.beside.extend(beside.chunks(SPEAKERS).map(|all| {
                let n = all[0];
                assert!(all.iter().enumerate().all(|(s, v)| *v == if n == 0.0 { 0.0 } else { n + s as f32 / 16.0 }), "each speaker has its own: {all:?}");
                n as usize
            }));
        }

        /// For so long the output plays and the sound comes as it is made, ten milliseconds at a time.
        fn go_on(&mut self, ms: usize) {
            let (until, from, had) = (self.heard.len() + frames(ms), self.heard.len(), self.written);
            while self.heard.len() < until {
                self.play();
                while self.written - had + 480 <= self.heard.len() - from {
                    self.arrive(480);
                }
            }
        }

        /// For so long nothing comes, and then all of it.
        fn stand_still(&mut self, ms: usize) {
            let from = self.heard.len();
            while self.heard.len() < from + frames(ms) {
                self.play();
            }
            self.arrive(self.heard.len() - from);
        }

        /// For so long the output plays, and so many frames are handed over at each of these moments.
        fn handed_over(&mut self, ms: usize, pieces: impl Iterator<Item = (usize, usize)>) {
            let from = self.heard.len();
            let mut pieces = pieces.peekable();
            while self.heard.len() < from + frames(ms) {
                while let Some((_, count)) = pieces.next_if(|(at, _)| from + at <= self.heard.len()) {
                    self.arrive(count);
                }
                self.play();
            }
        }

        /// How much later than usual the last of it was heard: how much is in hand.
        fn later(&self) -> usize {
            self.written - self.heard.last().unwrap()
        }

        /// How often what was heard broken off or jumped, in this time to now.
        fn breaks(&self, ms: usize) -> usize {
            self.heard[self.heard.len() - frames(ms)..].windows(2).filter(|two| two[1] != two[0] + 1 && two[1] != 0).count()
        }
    }

    #[test]
    fn a_sound_is_back_where_it_was_after_a_link_that_stood_still() {
        for asks in [96, 480, 1024] {
            for stood_still in [100, 160, 200, 250, 340, 700, 2200] {
                let mut playing = Playing::new(FROM_AFAR, asks);
                playing.go_on(2000);
                let before = playing.later();
                playing.stand_still(stood_still);
                playing.go_on(500);
                assert_eq!(playing.breaks(700), usize::from(stood_still > 150), "once, for {stood_still} ms, {asks} frames at a time");
                let after = playing.later();
                assert!(after <= before + frames(60) + 480, "{after} frames in hand, and {before} before {stood_still} ms, {asks} at a time");
                // And there is no more to it.
                playing.go_on(5000);
                assert_eq!((playing.breaks(5000), playing.later().abs_diff(after) <= 480 + asks), (0, true));
            }
        }
    }

    #[test]
    fn a_hosts_sound_on_the_deck_is_never_later_than_150_ms_with_what_is_asked_for_at_a_time() {
        for asks in [480, 1024] {
            for stood_still in (20..400).step_by(5) {
                let mut playing = Playing::new(FROM_AFAR_LINUX, asks);
                playing.go_on(1000);
                playing.stand_still(stood_still);
                playing.latest = 0;
                playing.go_on(2000);
                assert!(playing.latest <= frames(152), "{} ms, after {stood_still}, {asks} at a time", playing.latest * 1000 / RATE);
            }
        }
    }

    #[test]
    fn a_sound_begins_with_its_cushion_however_much_is_asked_for_at_a_time() {
        for cushion in [FROM_AFAR, FROM_AFAR_LINUX, FROM_HERE] {
            for asks in [96, 256, 480, 1024] {
                // All that is asked for at a time is there when it begins, and some more.
                if asks * 2 > cushion.ahead {
                    continue;
                }
                let mut playing = Playing::new(cushion, asks);
                for offset in (0..1024).step_by(53) {
                    playing.handed_over(500, (0..).map(|n| (offset + n * 480, 480)));
                    let later = playing.later();
                    // Between one piece and the next, and once an output has just taken what it asked for.
                    assert!((cushion.ahead - 480 - asks..=cushion.ahead + 480).contains(&later), "{later} frames in hand, of {cushion:?}, {asks} at a time, from {offset}");
                    playing.handed_over(300, std::iter::empty());
                }
            }
        }
    }

    /// Two sounds of 300 ms with a silence of so much between them, as a host sends them: how long it is between the two
    /// where they are played, how much was in hand at the end, and how much silence was sent.
    fn with_a_silence_between(cushion: Cushion, asks: usize, ms: usize, mut sends: impl FnMut(usize, bool) -> Option<usize>) -> (usize, usize, usize) {
        let held = Held::new(12_000, 2, 0);
        let (mut heard, mut silence) = (Vec::new(), 0);
        let all = 300 + ms + 300;
        for piece in 0..all / 10 {
            let silent = (30..30 + ms / 10).contains(&piece);
            if let Some(before) = sends(480, silent) {
                silence += before + if silent { 480 } else { 0 };
                held.write(&vec![0.0; before * 2], None);
                held.write(&vec![if silent { 0.0 } else { 0.5 }; 480 * 2], None);
            }
            while heard.len() < piece * 480 * 2 {
                let mut out = vec![9.0; asks * 2];
                held.read(cushion, &mut out, None);
                heard.extend(out);
            }
        }
        let in_hand = held.sound.available() / 2;
        let loud: Vec<usize> = heard.chunks(2).enumerate().filter(|(_, frame)| frame[0] != 0.0).map(|(at, _)| at).collect();
        let between = loud.windows(2).map(|two| two[1] - two[0] - 1).max().unwrap();
        (between, in_hand, silence)
    }

    #[test]
    fn a_silence_within_a_sound_is_as_long_as_it_was() {
        for (cushion, asks) in [(FROM_AFAR, 480), (FROM_AFAR, 1024), (FROM_AFAR_LINUX, 480), (FROM_AFAR_LINUX, 1024)] {
            for ms in (0..1000).step_by(10).chain([1010, 1050, 1100, 1300, 1400, 2000]) {
                let mut silences = Silences::new(RATE);
                let (between, in_hand, sent) = with_a_silence_between(cushion, asks, ms, |frames, silent| silences.sends(frames, silent));
                // One that was left out for longer than the most in hand begins as a sound does, which is a piece early or late.
                let off = between.abs_diff(frames(ms));
                assert!(off <= if ms <= 1000 { 0 } else { frames(70) + 480 }, "{between} frames, of {ms} ms, {asks} at a time, {cushion:?}");
                assert!(in_hand + 480 + asks >= cushion.ahead, "{in_hand} in hand after {ms} ms, {asks} at a time, {cushion:?}");
                assert!(sent <= frames(SILENCE_MS + MADE_UP_MS));
            }
        }
    }

    #[test]
    fn a_picture_leaves_room_for_the_sound_there_is() {
        let mut beside = Beside::default();
        assert_eq!((beside.a_picture(Some(1414)), beside.a_picture(None)), (1400, 1200));
        beside.a_sound();
        assert_eq!((beside.a_picture(Some(1414)), beside.a_picture(Some(1162))), (1114, 862));
        // A path of the least there is, or of what no path is.
        assert_eq!((beside.a_picture(Some(400)), beside.a_picture(Some(9000))), (200, 1400));
        beside.sounded = beside.sounded.and_then(|at| at.checked_sub(Beside::LASTS));
        assert_eq!(beside.a_picture(Some(1414)), 1400);
    }

    #[test]
    fn a_silence_that_lasts_is_not_sent_nor_one_before_there_was_a_sound() {
        let mut silences = Silences::new(RATE);
        assert_eq!((0..1000).filter_map(|_| silences.sends(480, true)).count(), 0);
        assert_eq!(silences.sends(480, false), Some(0));
        assert_eq!((0..100_000).filter_map(|_| silences.sends(480, true)).count(), SILENCE_MS / 10);
        assert_eq!(silences.sends(480, false), Some(0), "it begins as a sound does");
    }

    #[test]
    fn a_short_sound_is_heard_when_it_comes_and_not_with_the_next() {
        let mut playing = Playing::new(FROM_AFAR, 480);
        for click in 0..3 {
            let came = playing.heard.len();
            playing.arrive(frames(40));
            while playing.heard.len() < came + frames(1000) {
                playing.play();
            }
            let first = playing.heard.iter().position(|n| *n == click * frames(40) + 1).expect("it is heard");
            assert!(first - came <= frames(150), "after {} frames", first - came);
            assert_eq!(playing.heard[first..first + frames(40)], (click * frames(40) + 1..=(click + 1) * frames(40)).collect::<Vec<_>>());
        }
    }

    #[test]
    fn a_sound_is_silent_when_the_output_has_found_nothing_of_it_and_not_before() {
        let held = Held::new(12_000, 2, SPEAKERS);
        let asks = |frames: usize| held.read(Cushion { ahead: 480, most: 4_800 }, &mut vec![0.0; frames * 2], None);
        let comes = |frames: usize| held.write(&vec![0.5; frames * 2], None);
        assert!(held.is_silent(), "nothing of it has come");
        comes(480);
        assert!(!held.is_silent(), "its first piece is still to be heard");
        // The output has had all of it, and what comes now is heard right after that.
        asks(480);
        assert!(!held.is_silent());
        asks(480);
        assert!(held.is_silent(), "it has ended");
        comes(480);
        held.clear();
        assert!(held.is_silent(), "what was to be heard of it is let go of");
    }

    #[test]
    fn an_interruption_is_told_and_an_end_is_not() {
        let held = Held::new(12_000, 1, 0);
        let mut gaps = Gaps::default();
        let start = Instant::now();
        let mut comes = |frames: usize, ms: u64| {
            let now = start + Duration::from_millis(ms);
            gaps.more_comes(&held, now);
            held.write(&vec![0.5; frames], None);
            // All of it is played, and more is asked for.
            for _ in 0..frames / 480 + 3 {
                held.read(Cushion { ahead: 480, most: 960 }, &mut [0.0; 480], None);
            }
            gaps.tell(Duration::from_secs(10), now)
        };
        assert_eq!(comes(480, 0), None);
        assert_eq!(comes(480, 5_000), None, "it had ended");
        assert_eq!(comes(480, 5_300), None, "it was interrupted, which is told in its time");
        assert_eq!(comes(4_800, 11_000), Some((1, 0)));
        assert_eq!(comes(480, 22_000), Some((0, 4_320)), "of ten pieces at once the newest is played");
        assert_eq!(comes(480, 40_000), None);
    }

    #[test]
    fn what_was_let_go_of_is_not_heard_and_the_next_has_a_cushion_of_its_own() {
        for asks in [96, 480, 1024] {
            let mut playing = Playing::new(FROM_HERE, asks);
            playing.go_on(1000);
            let before = playing.later();
            let (had, now) = (playing.written, playing.heard.len());
            playing.held.clear();
            // More of it comes at once, as from a player that goes on in another window.
            playing.arrive(480);
            playing.go_on(1000);
            assert!(playing.heard[now..].iter().all(|n| *n == 0 || *n > had), "{asks} at a time");
            assert_eq!((playing.breaks(900), playing.dry), (0, 0), "{asks} at a time");
            // It swings by a piece and by an ask.
            assert!(playing.later() + 480 + asks >= before, "{} frames in hand, and {before} before, {asks} at a time", playing.later());
        }
    }

    #[test]
    fn what_comes_while_there_is_no_output_is_not_heard_once_there_is() {
        for away in [40, 100, 700, 5000] {
            let mut playing = Playing::new(FROM_AFAR_LINUX, 1024);
            playing.go_on(1000);
            playing.held.has_no_output();
            playing.arrive(frames(away));
            playing.held.has_an_output();
            let (passed, now) = (playing.written, playing.heard.len());
            playing.go_on(1000);
            assert!(playing.heard[now..].iter().all(|n| *n == 0 || *n > passed), "after {away} ms");
            assert!(playing.later() <= FROM_AFAR_LINUX.ahead + 480 + 1024 && playing.breaks(900) == 0, "{} frames in hand after {away} ms", playing.later());
            // An output that was there all the time changes nothing.
            playing.held.has_an_output();
            playing.go_on(100);
            assert_eq!(playing.breaks(1000), 0);
        }
    }

    #[test]
    fn what_gathers_before_an_output_that_stood_still_is_not_put_off() {
        // As another device is opened to play to, in a second or so: the sound of this machine's own
        // applications has no pause in it, and nothing else would bring it back.
        let mut playing = Playing::new(FROM_HERE, 480);
        playing.go_on(1000);
        let before = playing.later();
        playing.arrive(frames(1000));
        playing.go_on(500);
        assert!(playing.later() <= before + 480, "{} frames in hand, and {before} before", playing.later());
        assert_eq!(playing.breaks(600), 1);
    }

    #[test]
    fn an_output_that_asks_for_much_at_a_time_is_given_all_of_it() {
        // More than the cushion of a sound from here: 85 ms at a time.
        let mut playing = Playing::new(FROM_HERE, 4096);
        playing.go_on(20_000);
        assert_eq!((playing.breaks(19_000), playing.dry, playing.too_old), (0, 0, 0));
    }

    #[test]
    fn what_is_made_on_the_device_itself_is_heard_whole_however_it_is_handed_over() {
        // Spatiand's applications: ten milliseconds at a time (`spatiand`'s `own.rs`), and once one that is
        // as much late comes with the next.
        let ours = (0..).map(|n| (if n == 500 { 501 * 480 } else { n * 480 }, 480));
        // The phone's: Android gives its recording 1024 frames at a time, and it is read 960 at a time.
        let phones = (0..).map(|n| (n * 1024, ((n + 1) * 1024 / 960 - n * 1024 / 960) * 960));
        // The Mac's: a block of the device that its sound is read through.
        let macs = (0..).map(|n| (n * 512, 512));
        let all: [(&str, Box<dyn Iterator<Item = (usize, usize)>>); 3] = [("ours", Box::new(ours)), ("the phone's", Box::new(phones)), ("the Mac's", Box::new(macs))];
        for (whose, pieces) in all {
            let mut playing = Playing::new(FROM_HERE, 96);
            playing.handed_over(20_000, pieces);
            assert_eq!((playing.breaks(19_900), playing.dry, playing.too_old), (0, 0, 0), "{whose}");
        }
    }

    #[test]
    fn a_computer_whose_clock_is_faster_does_not_put_its_sound_off_for_ever() {
        // By one part in a thousand, which is much, for five minutes.
        let mut playing = Playing::new(FROM_AFAR, 480);
        let mut most = 0;
        for _ in 0..300 {
            playing.go_on(1000);
            playing.arrive(48);
            most = most.max(playing.later());
        }
        assert!(most <= FROM_AFAR.most + 2 * 480, "{most} frames in hand");
        assert!(playing.too_old <= 300 * 48 && playing.dry == 0, "{} left out, {} times dry", playing.too_old, playing.dry);
    }

    #[test]
    fn what_a_recording_has_as_speakers_stays_with_the_sound() {
        for stood_still in [100, 250, 340, 700, 2200] {
            let mut playing = Playing::new(FROM_AFAR, 480);
            playing.go_on(1000);
            for _ in 0..2 {
                let began = playing.written;
                playing.recorded = true;
                let from = playing.heard.len();
                playing.go_on(1000);
                playing.stand_still(stood_still);
                playing.go_on(1000);
                for (sound, beside) in playing.heard[from..].iter().zip(&playing.beside) {
                    // Only what had come before the recording began has nothing beside it.
                    assert_eq!(*beside, if *sound > began { *sound } else { 0 }, "beside {sound}, of which {began} came before, after {stood_still} ms");
                }
                playing.recorded = false;
                playing.beside.clear();
                playing.go_on(300);
            }
        }
    }
}
