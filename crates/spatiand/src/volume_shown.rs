//! The volume, shown when it changes.
//!
//! Each system has its own way to turn the sound up and down -- the Deck's rocker and the
//! sidecar's slider, a Mac's keys, a phone's buttons -- and each showed the result somewhere the
//! wearer is not looking: the Deck nowhere at all, the Mac on its own screen, the phone on its
//! own. The owner, 2026-11-29: "on audio volume change, I want something shown for the volume
//! ... on all 3 platforms, while each have they own to control volume".
//!
//! So this is one place every platform tells "the output's volume is now this, muted or not"
//! ([`tell`]), and the room shows it, the same on all three: a speaker (crossed when muted), a
//! bar and the percent, locked to the head at the top of the view for [`SHOWN_FOR`] after the
//! last change (`Scene::draw_volume`). It is only looked at: it takes no focus and nothing
//! points at it.
//!
//! Who tells:
//!
//! * the Deck and other Linux: the volume thread (`crate::volume_keys`), after each change it
//!   makes and at each reading it takes -- which is when PipeWire says something changed -- so
//!   a change by anything else shows too;
//! * the Mac: listeners on the default output device (`mac::volume`);
//! * the Beam Pro: the app's Java side, hearing the media stream change (`Volume.java`,
//!   `Native.volume`).
//!
//! The first telling after start shows nothing -- that is the volume as it was, not a change --
//! and neither does one that says what the last one said.

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long the indicator stays after the last change.
pub const SHOWN_FOR: Duration = Duration::from_millis(1500);

/// The end of that time over which it fades, so that it goes rather than vanishes.
const FADE: Duration = Duration::from_millis(250);

/// What the wearer is shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shown {
    /// The volume, 0 to 100.
    pub percent: u8,
    pub muted: bool,
    /// How much of it is there: 1 until it starts to go, then down to 0.
    pub alpha: f32,
}

/// What was last told, and until when it is on show.
#[derive(Debug)]
pub struct Indicator {
    last: Option<(u8, bool)>,
    until: Option<Instant>,
}

impl Default for Indicator {
    fn default() -> Self {
        Self::new()
    }
}

impl Indicator {
    pub const fn new() -> Indicator {
        Indicator { last: None, until: None }
    }

    /// The output's volume is `level` (0 to 1) and it is muted or not. True when that is a
    /// change, which is shown from `now`.
    ///
    /// Compared as the percent that is shown: a level read back a hair off what was set (the
    /// Deck's `wpctl` prints two decimals) is the same number on the indicator and no change.
    pub fn tell(&mut self, level: f32, muted: bool, now: Instant) -> bool {
        let level = if level.is_finite() { level } else { 0.0 };
        let told = ((level.clamp(0.0, 1.0) * 100.0).round() as u8, muted);
        let changed = self.last.is_some_and(|last| last != told);
        self.last = Some(told);
        if changed {
            self.until = Some(now + SHOWN_FOR);
        }
        changed
    }

    /// There is no volume to read any more (no sound server, no output): what was known is
    /// forgotten, so that the next reading is a first one and shows nothing.
    pub fn forget(&mut self) {
        self.last = None;
        self.until = None;
    }

    /// What to show at `now`, if anything.
    pub fn shown(&self, now: Instant) -> Option<Shown> {
        let (until, (percent, muted)) = (self.until?, self.last?);
        let left = until.checked_duration_since(now).filter(|left| !left.is_zero())?;
        let alpha = (left.as_secs_f32() / FADE.as_secs_f32()).min(1.0);
        Some(Shown { percent, muted, alpha })
    }
}

static ROOM: Mutex<Indicator> = Mutex::new(Indicator::new());

/// The output's volume is `level` (0 to 1), muted or not. From any thread; never waits on
/// anything but the indicator's own lock.
pub fn tell(level: f32, muted: bool) {
    if let Ok(mut room) = ROOM.lock() {
        room.tell(level, muted, Instant::now());
    }
}

/// The volume cannot be read: see [`Indicator::forget`].
#[allow(dead_code)] // the Deck's and the Mac's
pub fn forget() {
    if let Ok(mut room) = ROOM.lock() {
        room.forget();
    }
}

/// What the room shows now, for the frame being drawn.
pub fn shown() -> Option<Shown> {
    ROOM.lock().ok()?.shown(Instant::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn the_first_reading_shows_nothing() {
        // It is the volume as the session found it, not something the wearer just did.
        let mut it = Indicator::new();
        let t = Instant::now();
        assert!(!it.tell(0.45, false, t));
        assert_eq!(it.shown(t), None);
        assert_eq!(it.shown(t + 100 * MS), None);
    }

    #[test]
    fn an_unchanged_reading_shows_nothing() {
        // The Deck reads the volume again whenever the sound server reports a change of anything.
        let mut it = Indicator::new();
        let t = Instant::now();
        it.tell(0.45, false, t);
        for i in 1..10 {
            assert!(!it.tell(0.45, false, t + 2000 * i * MS));
            assert_eq!(it.shown(t + 2000 * i * MS), None);
        }
        // Nor one read back a hair off what was set: 45% either way.
        assert!(!it.tell(0.4512, false, t + 30_000 * MS));
        assert!(!it.tell(0.4461, false, t + 30_000 * MS));
        assert_eq!(it.shown(t + 30_000 * MS), None);
    }

    #[test]
    fn a_change_is_shown_for_a_second_and_a_half_and_then_goes() {
        let mut it = Indicator::new();
        let t = Instant::now();
        it.tell(0.45, false, t);
        assert!(it.tell(0.50, false, t + 1000 * MS));
        assert_eq!(it.shown(t + 1000 * MS), Some(Shown { percent: 50, muted: false, alpha: 1.0 }));
        assert_eq!(it.shown(t + 2000 * MS), Some(Shown { percent: 50, muted: false, alpha: 1.0 }));
        // Fading over its last quarter second.
        let going = it.shown(t + 2400 * MS).expect("still there, going");
        assert!(going.alpha > 0.0 && going.alpha < 1.0, "{going:?}");
        assert_eq!(it.shown(t + 2500 * MS), None);
        assert_eq!(it.shown(t + 60_000 * MS), None);
    }

    #[test]
    fn it_stays_while_the_volume_keeps_changing() {
        // A held rocker steps every 80 ms: one indicator for the whole run, counted from the
        // last step.
        let mut it = Indicator::new();
        let t = Instant::now();
        it.tell(0.0, false, t);
        for step in 1..=20u32 {
            let now = t + 80 * step * MS;
            assert!(it.tell(step as f32 * 0.05, false, now));
            let shown = it.shown(now).expect("shown while it changes");
            assert_eq!((shown.percent, shown.alpha), ((step * 5) as u8, 1.0));
        }
        let last = t + 1600 * MS;
        assert_eq!(it.shown(last + SHOWN_FOR - MS).map(|s| s.percent), Some(100));
        assert_eq!(it.shown(last + SHOWN_FOR), None);
    }

    #[test]
    fn muting_is_a_change_and_so_is_its_end() {
        let mut it = Indicator::new();
        let t = Instant::now();
        it.tell(0.6, false, t);
        assert!(it.tell(0.6, true, t + MS));
        assert_eq!(it.shown(t + MS), Some(Shown { percent: 60, muted: true, alpha: 1.0 }));
        assert!(!it.tell(0.6, true, t + 2 * MS));
        assert!(it.tell(0.6, false, t + 3 * MS));
        assert!(!it.shown(t + 3 * MS).unwrap().muted);
    }

    #[test]
    fn a_level_out_of_range_is_shown_as_the_nearest_end() {
        // The Deck's sound server will go above unity when something else asks it to.
        let mut it = Indicator::new();
        let t = Instant::now();
        it.tell(0.5, false, t);
        assert!(it.tell(1.4, false, t));
        assert_eq!(it.shown(t).unwrap().percent, 100);
        assert!(it.tell(-0.2, false, t));
        assert_eq!(it.shown(t).unwrap().percent, 0);
        assert!(!it.tell(f32::NAN, false, t));
    }

    #[test]
    fn a_volume_that_went_away_comes_back_as_a_first_reading() {
        // The sound server restarted, or the only output was unplugged: what it has when it
        // is back is not a change the wearer made.
        let mut it = Indicator::new();
        let t = Instant::now();
        it.tell(0.5, false, t);
        it.tell(0.6, false, t);
        it.forget();
        assert_eq!(it.shown(t), None);
        assert!(!it.tell(0.2, false, t + MS));
        assert_eq!(it.shown(t + MS), None);
    }
}
