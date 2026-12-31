//! When each window is allowed to draw its next frame.
//!
//! A Wayland client asks "tell me when to draw again" and waits. Nothing draws a second frame
//! until a compositor answers, which is why a host that never answers sees one picture from an
//! animating application and then silence — the application is not stuck, it is being polite.
//!
//! So the callback is the throttle, and it is the most useful one this design has:
//!
//! * **In phase with the buddy's display.** The session says what its refresh is, and an
//!   application is woken just in time for a frame that will actually be shown. A host that
//!   paces to its own clock produces frames a few milliseconds too early or too late for
//!   every single one, for ever.
//! * **Cheap when nobody is looking.** A window behind the buddy is woken slowly, and one
//!   nobody is attached to at all can be woken slower still. The application keeps running —
//!   a world with other people in it, a download, a game between rounds — it simply stops
//!   spending a GPU on pictures that will never be sent anywhere.
//!
//! This is the only place that decides how often an application may draw, which is why the
//! bandwidth ceiling and the visibility reports both end up here.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use spatiand_stream::WindowId;

/// Never faster than this, whatever anybody asks for.
const MAX_FPS: u32 = 240;
/// The slowest display a session is believed to have, in millihertz.
const MIN_DISPLAY_MHZ: u32 = 24_000;
/// A window is always woken this often, even when it is out of sight and nobody is watching.
///
/// Not zero, and the reason is worth stating: an application that is never woken can be an
/// application that never finishes starting, never notices it has been resized and never
/// repaints when the buddy turns to look at it. One frame every two seconds costs nothing
/// and keeps everything alive.
const FLOOR_FPS: f32 = 0.5;

/// What a window is currently worth.
///
/// The middle two arrive from the session's visibility reports, which is the half not yet
/// written; `--run` only ever says focused or detached.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attention {
    /// The one being used. As fast as the display can show it.
    Focused,
    /// In view, but not the one being used.
    Visible,
    /// Behind the buddy, or too small to read.
    Away,
    /// Nobody is connected at all.
    Detached,
}

#[derive(Debug, Clone, Copy)]
pub struct Rates {
    /// The session's own display, in millihertz — 72000 for the glasses.
    pub refresh_mhz: u32,
    /// The ceiling the buddy set.
    pub max_fps: u8,
    /// What a window out of sight gets.
    pub away_fps: u8,
    /// What a window gets when nobody is attached.
    pub detached_fps: u8,
}

impl Default for Rates {
    fn default() -> Self {
        Rates {
            refresh_mhz: 60_000,
            max_fps: 72,
            away_fps: 1,
            detached_fps: 1,
        }
    }
}

impl Rates {
    /// These, for a session whose display runs at `refresh_mhz` (`ClientMessage::Hello`).
    ///
    /// A figure no display has -- nothing, or beyond what is ever paced to -- changes nothing:
    /// it is the session's to say, and a session can say anything.
    pub fn for_display(self, refresh_mhz: u32) -> Rates {
        if !(MIN_DISPLAY_MHZ..=MAX_FPS * 1000).contains(&refresh_mhz) {
            return self;
        }
        Rates { refresh_mhz, ..self }
    }

    /// How often a window in this state may draw.
    pub fn fps(&self, attention: Attention) -> f32 {
        let display = (self.refresh_mhz as f32 / 1000.0).clamp(1.0, MAX_FPS as f32);
        let ceiling = (self.max_fps as f32).clamp(1.0, MAX_FPS as f32);
        let fps = match attention {
            Attention::Focused => display.min(ceiling),
            // Half the display's rate: still fluid to look at out of the corner of an eye, at
            // half the pictures and half the bits.
            Attention::Visible => (display / 2.0).min(ceiling),
            Attention::Away => self.away_fps as f32,
            Attention::Detached => self.detached_fps as f32,
        };
        fps.max(FLOOR_FPS)
    }

    /// How many pictures a second an encoder's bits are shared out over: as many as are ever sent of a window.
    pub fn budgeted(&self) -> u32 {
        self.fps(Attention::Focused).round() as u32
    }

    pub fn interval(&self, attention: Attention) -> Duration {
        Duration::from_secs_f32(1.0 / self.fps(attention))
    }
}

/// Which windows are due to be woken.
#[derive(Debug, Default)]
pub struct Pacer {
    rates: Rates,
    attention: HashMap<WindowId, Attention>,
    last: HashMap<WindowId, Duration>,
    /// Those that wait to be woken: the host wakes for no other.
    waiting: HashSet<WindowId>,
}

impl Pacer {
    pub fn new(rates: Rates) -> Pacer {
        Pacer {
            rates,
            ..Default::default()
        }
    }

    /// Moved when the session says what its display does, or the buddy moves the ceiling.
    #[allow(dead_code)]
    pub fn set_rates(&mut self, rates: Rates) {
        self.rates = rates;
    }

    #[allow(dead_code)]
    pub fn rates(&self) -> Rates {
        self.rates
    }

    /// What the session says about a window.
    pub fn set_attention(&mut self, window: WindowId, attention: Attention) {
        self.attention.insert(window, attention);
    }

    pub fn attention(&self, window: WindowId) -> Attention {
        self.attention
            .get(&window)
            .copied()
            .unwrap_or(Attention::Detached)
    }

    pub fn forget(&mut self, window: WindowId) {
        self.attention.remove(&window);
        self.last.remove(&window);
        self.waiting.remove(&window);
    }

    /// **This window waits to be woken from now on**, after a time in which it did not. The slots went by meanwhile
    /// with nobody counting them, as nothing wakes the host for a window that does not wait: it has the next one
    /// that there would have been, in phase with those before it, and not one at once.
    pub fn asks(&mut self, window: WindowId, now: Duration) {
        if !self.waiting.insert(window) {
            return;
        }
        let interval = self.rates.interval(self.attention(window));
        if let Some(last) = self.last.get_mut(&window) {
            let gone_by = now.saturating_sub(*last).as_nanos() / interval.as_nanos().max(1);
            *last += interval * u32::try_from(gone_by).unwrap_or(0);
        }
    }

    pub fn waits(&self, window: WindowId) -> bool {
        self.waiting.contains(&window)
    }

    /// When the next of those that wait is due, on the clock of [`Pacer::due`].
    pub fn next(&self) -> Option<Duration> {
        let due = |window: &WindowId| self.last.get(window).map_or(Duration::ZERO, |last| *last + self.rates.interval(self.attention(*window)));
        self.waiting.iter().map(due).min()
    }

    /// When the slot ends that `now` is in, of slots as long as this that follow the window's last wake. **What an
    /// application draws when it is woken is drawn in a slot of its own**, however long it takes over it; and one
    /// that waits for nobody has one picture in each.
    pub fn end_of_slot(&self, window: WindowId, now: Duration, length: Duration) -> Duration {
        let Some(last) = self.last.get(&window) else { return now + length };
        let gone_by = now.saturating_sub(*last).as_nanos() / length.as_nanos().max(1);
        *last + length * u32::try_from(gone_by + 1).unwrap_or(u32::MAX)
    }

    /// Whether this window should be woken now, and remember that it was.
    ///
    /// `now` is the session's clock as the host knows it; a window that has never been woken
    /// is always due, so a newly mapped one draws immediately rather than waiting out an
    /// interval.
    ///
    /// The next wake is counted from **when it was due**, not from when this loop got round to
    /// it, so the rate stays the rate and stays in phase with the display. Counting from "now"
    /// adds the loop's own lateness to every interval, and a first attempt at this — allowing
    /// a wake three quarters of an interval early so a coarse loop would not skip frames —
    /// produced 84 wakes a second from a 72 Hz setting. Both of those are tested below.
    ///
    /// A window that has fallen more than one interval behind — the loop was blocked, or its
    /// rate has just been raised — starts again from now instead of trying to catch up on
    /// frames nobody will ever see.
    pub fn due(&mut self, window: WindowId, now: Duration) -> bool {
        let interval = self.rates.interval(self.attention(window));
        let Some(&last) = self.last.get(&window) else {
            self.last.insert(window, now);
            self.waiting.remove(&window);
            return true;
        };
        let next = last + interval;
        if now < next {
            return false;
        }
        self.last
            .insert(window, if now > next + interval { now } else { next });
        self.waiting.remove(&window);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glasses() -> Rates {
        Rates {
            refresh_mhz: 72_000,
            ..Default::default()
        }
    }

    #[test]
    fn the_window_in_front_gets_the_displays_own_rate() {
        assert_eq!(glasses().fps(Attention::Focused), 72.0);
    }

    #[test]
    fn a_window_behind_the_buddy_is_woken_rarely() {
        let rates = glasses();
        assert!(rates.fps(Attention::Away) <= 1.0);
        assert!(
            rates.fps(Attention::Away) > 0.0,
            "a window that is never woken never repaints when it comes back into view"
        );
    }

    #[test]
    fn the_sessions_display_sets_the_rate_and_nonsense_does_not() {
        let rates = Rates::default().for_display(72_000);
        assert_eq!(rates.refresh_mhz, 72_000);
        assert_eq!(rates.fps(Attention::Focused), 72.0);
        // Only the display's rate: the buddy's ceiling and the rest stay as they were.
        let slow = Rates { max_fps: 30, ..Default::default() }.for_display(90_000);
        assert_eq!((slow.refresh_mhz, slow.max_fps), (90_000, 30));
        for nonsense in [0, 1, 23_999, 240_001, u32::MAX] {
            assert_eq!(rates.for_display(nonsense).refresh_mhz, 72_000);
        }
    }

    #[test]
    fn the_ceiling_is_a_ceiling() {
        let rates = Rates {
            refresh_mhz: 144_000,
            max_fps: 30,
            ..Default::default()
        };
        assert_eq!(rates.fps(Attention::Focused), 30.0);
    }

    /// Its encoder shares out what it may use over the pictures there are: over the display's 90 a second, a window held to 30 of
    /// them used a third of its bits, and was as blurred as if the link were three times as slow.
    #[test]
    fn a_ceiling_on_the_pictures_leaves_each_of_them_more_bits() {
        for (refresh_mhz, max_fps, over) in [(90_000, 30, 30), (72_000, 72, 72), (60_000, 72, 60), (59_940, 72, 60), (144_000, 0, 1)] {
            assert_eq!(Rates { refresh_mhz, max_fps, ..Default::default() }.budgeted(), over, "{refresh_mhz} mHz, {max_fps} at the most");
        }
    }

    /// **A program that draws as fast as it likes and waits for nobody is held to the buddy's ceiling too**: how many of its
    /// pictures are sent in ten seconds, by a loop that comes round every four milliseconds.
    #[test]
    fn a_program_that_waits_for_nobody_is_held_to_the_ceiling_too() {
        for (refresh_mhz, max_fps, most) in [(90_000, 30, 300), (90_000, 72, 720), (60_000, 72, 600), (72_000, 72, 720), (120_000, 10, 100)] {
            let (mut pacer, one) = (Pacer::new(Rates { refresh_mhz, max_fps, ..Default::default() }), WindowId(1));
            pacer.set_attention(one, Attention::Focused);
            let slot = pacer.rates().interval(Attention::Focused);
            let (mut sent, mut not_before) = (0, Duration::ZERO);
            for now in (0..2500).map(|turn| Duration::from_millis(turn * 4)) {
                pacer.asks(one, now);
                pacer.due(one, now);
                if now >= not_before {
                    sent += 1;
                    not_before = pacer.end_of_slot(one, now, slot);
                }
            }
            assert!((most - 3..=most + 3).contains(&sent), "{sent} pictures in ten seconds, for {most}, on a display of {refresh_mhz} mHz");
        }
    }

    #[test]
    fn a_new_window_draws_at_once() {
        let mut pacer = Pacer::new(glasses());
        assert!(pacer.due(WindowId(1), Duration::from_secs(0)));
    }

    #[test]
    fn a_focused_window_is_woken_once_per_display_frame() {
        let mut pacer = Pacer::new(glasses());
        pacer.set_attention(WindowId(1), Attention::Focused);
        let mut woken = 0;
        // One second of a loop running at 250 Hz, as the real one does between network events.
        for tick in 0..250 {
            if pacer.due(WindowId(1), Duration::from_millis(tick * 4)) {
                woken += 1;
            }
        }
        assert!(
            (71..=73).contains(&woken),
            "woken {woken} times in a second at 72 Hz"
        );
    }

    #[test]
    fn an_unattended_window_is_woken_about_once_a_second() {
        let mut pacer = Pacer::new(glasses());
        pacer.set_attention(WindowId(1), Attention::Detached);
        let mut woken = 0;
        for tick in 0..2500 {
            if pacer.due(WindowId(1), Duration::from_millis(tick * 4)) {
                woken += 1;
            }
        }
        assert!((9..=11).contains(&woken), "woken {woken} times in ten seconds");
    }

    #[test]
    fn the_host_wakes_for_a_window_that_waits_and_keeps_its_phase_while_it_does_not() {
        let (mut pacer, one) = (Pacer::new(glasses()), WindowId(1));
        let ms = |ms: f64| Duration::from_secs_f64(ms / 1000.0);
        pacer.set_attention(one, Attention::Focused);
        assert_eq!(pacer.next(), None);
        pacer.asks(one, ms(100.0));
        assert_eq!(pacer.next(), Some(Duration::ZERO), "one that was never woken is due at once");
        assert!(pacer.waits(one) && pacer.due(one, ms(100.0)));
        // It draws nothing for a while: nobody wakes for it.
        assert!(!pacer.waits(one));
        assert_eq!(pacer.next(), None);
        // Then it asks in the middle of a slot, the 72nd: it has that slot's end, and asking twice changes nothing.
        let interval = 1000.0 / 72.0;
        for later in [71.3, 71.6] {
            pacer.asks(one, ms(100.0 + later * interval));
            let next = pacer.next().unwrap().as_secs_f64() * 1000.0;
            assert!((next - (100.0 + 72.0 * interval)).abs() < 0.01, "{next}");
        }
        assert!(!pacer.due(one, ms(100.0 + 71.9 * interval)));
        assert!(pacer.due(one, ms(100.0 + 72.1 * interval)));
        // One that is gone is waited for no more.
        pacer.asks(one, ms(2000.0));
        pacer.forget(one);
        assert_eq!(pacer.next(), None);
    }

    #[test]
    fn a_picture_that_was_late_once_makes_no_other_late_and_there_is_one_to_a_slot() {
        let (mut pacer, one) = (Pacer::new(glasses()), WindowId(1));
        let (slot, ms) = (Duration::from_nanos(1_000_000_000 / 72), Duration::from_millis);
        pacer.set_attention(one, Attention::Focused);
        // Woken at each slot's beginning; drawn 2 ms later, and once 12.
        let mut not_before = Duration::ZERO;
        for n in 0..200 {
            let woken = ms(1000) + (slot + Duration::from_nanos(10)) * n;
            assert!(pacer.due(one, woken), "slot {n}");
            let drawn = woken + if n == 5 { ms(12) } else { ms(2) };
            assert!(drawn >= not_before, "picture {n} has to wait {:?}", not_before - drawn);
            not_before = pacer.end_of_slot(one, drawn, slot);
            pacer.asks(one, drawn);
        }
        // One that draws 500 times a second and never waits to be woken has 72 pictures in that second.
        let (mut pictures, mut not_before) = (0, Duration::ZERO);
        for now in (0..500).map(|n| ms(10_000 + 2 * n)) {
            if now >= not_before {
                pictures += 1;
                not_before = pacer.end_of_slot(one, now, slot);
            }
        }
        assert!((72..=73).contains(&pictures), "{pictures}");
        // Nor does it matter that there is no wake to count from.
        assert_eq!(pacer.end_of_slot(WindowId(2), ms(5), slot), ms(5) + slot);
    }

    #[test]
    fn a_forgotten_window_starts_over() {
        let mut pacer = Pacer::new(glasses());
        pacer.set_attention(WindowId(1), Attention::Focused);
        assert!(pacer.due(WindowId(1), Duration::from_secs(0)));
        assert!(!pacer.due(WindowId(1), Duration::from_millis(1)));
        pacer.forget(WindowId(1));
        assert!(pacer.due(WindowId(1), Duration::from_millis(1)));
    }
}
