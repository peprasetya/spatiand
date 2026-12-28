//! Measuring the glasses' magnetometer, shown in the world: what stops the room turning by itself.
//!
//! The gyro alone loses the room's heading, slowly, and only the magnetometer can hold it -- once
//! what the glasses' own magnets add to it is known. Ordinary wear never turns the head through
//! enough directions to tell (docs/xreal-air.md), so the buddy is asked to: six slow movements,
//! once for a pair of glasses. The measurement is the tracker's (`spatiand_track::compass`), fed by
//! the samples it is given anyway, and it takes the answer into use and has it remembered itself.
//! This is what `crate::calib` is for the axes: what is said, how long it stays, and the way out.
//!
//! Head-locked, as calibration's prompts are and for one reason more: the words have to be in sight
//! with the head turned as far as it goes.

use std::time::{Duration, Instant};

use spatiand_shell::Shell;
use spatiand_track::{AnchorShown, Ask, AxisMap, CompassState, HeadTracker, Unclear};

use crate::calib::Prompt;
use crate::prefs::Prefs;

/// Long enough to read what is coming and to be still: the movements are measured from there.
const OPENING: Duration = Duration::from_secs(4);
/// How long "All set" stays.
const GOOD: Duration = Duration::from_millis(2500);
/// How long a refusal stays when nobody presses B: it has something to do in it, so time to read.
const REFUSED: Duration = Duration::from_secs(20);
/// "A little slower" stays this long after the head has slowed down. A head at the limit crosses
/// it many times a second, and words that flicker are not read.
const SLOWER: Duration = Duration::from_millis(800);

/// One run of it, from the row in the settings until its last words have gone.
pub struct Compass {
    /// What the tracker last said, or `None` during the opening, before it was asked anything.
    state: Option<CompassState>,
    /// When the opening began, or the ending.
    since: Instant,
    /// When the head last turned too fast.
    too_fast: Option<Instant>,
    /// The axis map it began with: a measurement belongs to one map.
    axes: AxisMap,
}

impl Compass {
    pub fn new(tracker: &HeadTracker) -> Self {
        log::info!("measuring the magnetometer: started from the settings");
        Self { state: None, since: Instant::now(), too_fast: None, axes: tracker.axes() }
    }

    /// Once a frame, after the tracker has had its samples. `glasses` is whether there are any.
    /// Says whether there is still something to show; when not, the tracker's side is put away.
    pub fn tick(&mut self, tracker: &mut HeadTracker, glasses: bool) -> bool {
        let now = Instant::now();
        // Glasses that went, or an axis map that is another: what was measured so far is about
        // neither. Without a word -- the waiting screen, or the calibration, has the view.
        if glasses && tracker.axes() == self.axes {
            if self.opening_left(now) > Duration::ZERO {
                return true;
            }
            if self.state.is_none() {
                tracker.start_compass();
            }
            if self.hear(tracker.compass(), now) {
                return true;
            }
        }
        tracker.stop_compass();
        false
    }

    /// What is left of the opening; nothing once the tracker has been asked.
    fn opening_left(&self, now: Instant) -> Duration {
        match self.state {
            None => OPENING.saturating_sub(now.duration_since(self.since)),
            Some(_) => Duration::ZERO,
        }
    }

    /// What the tracker says of the measurement now. Whether there is still something to show:
    /// not once the last words have had their time, nor when the tracker has let go of it.
    fn hear(&mut self, said: Option<CompassState>, now: Instant) -> bool {
        let Some(said) = said else {
            log::info!("measuring the magnetometer: the tracker let go of it");
            return false;
        };
        let was = self.state.replace(said);
        if let CompassState::Asking { too_fast, .. } = said {
            if too_fast {
                self.too_fast = Some(now);
            }
            return true;
        }
        if matches!(was, None | Some(CompassState::Asking { .. })) {
            log::info!("measuring the magnetometer: {said:?}");
            self.since = now;
        }
        let stays = if matches!(said, CompassState::Measured { .. }) { GOOD } else { REFUSED };
        now.duration_since(self.since) < stays
    }

    /// What to draw this frame.
    pub fn prompt(&self) -> Prompt {
        self.prompt_at(Instant::now())
    }

    fn prompt_at(&self, now: Instant) -> Prompt {
        let mut state = self.state;
        if let Some(CompassState::Asking { too_fast, .. }) = &mut state {
            *too_fast |= self.too_fast.is_some_and(|t| now.duration_since(t) < SLOWER);
        }
        words(state, self.opening_left(now))
    }
}

/// Put it away if it is running -- B, the glasses gone, calibration begun -- and say whether it
/// was. What was in use before is still in use, or the new answer if it had already come.
pub fn put_away(compass: &mut Option<Compass>, tracker: &mut HeadTracker) -> bool {
    if compass.take().is_none() {
        return false;
    }
    log::info!("measuring the magnetometer: put away");
    tracker.stop_compass();
    true
}

/// Offer it, once a second from the frame loops: the row in the settings, once the glasses have
/// shown that they have a magnetometer; and one word on the card saying where that row is, the
/// first time the measurement would help. Once for a pair of glasses, ever: whoever does not want
/// it has been told, and a room that keeps asking is worse than one that turns.
///
/// `glasses` is the name of the glasses on the buddy's head, or `None` with nobody to tell.
pub fn offer(tracker: &HeadTracker, glasses: Option<&str>, prefs: &mut Prefs, shell: &mut Shell) {
    if !tracker.has_magnetometer() {
        return;
    }
    shell.offer_compass();
    if tracker.compass_wanted() && glasses.is_some_and(|name| prefs.tell_compass(name)) {
        let (first, second) = NOTICE;
        crate::notices::post_room("compass", first, second);
    }
}

/// What the mark before the clock is to say of the compass (`crate::status::with_marks`): read by
/// the frame loops when they read the clock and the battery, once a second. `glasses` is the name
/// of the glasses that are open. Without any there is no compass, whatever the tracker still knows
/// of the last ones; nor with the headset that is not there, whose readings are made up.
pub fn shown(tracker: &HeadTracker, glasses: Option<&str>) -> AnchorShown {
    match glasses {
        Some(name) if name != spatiand_hmd::NullHmd::NAME => tracker.anchor_shown(),
        _ => AnchorShown::NoCompass,
    }
}

/// The card's two lines: what it is about, then what to do. The row is named as it is written.
const NOTICE: (&str, &str) = ("If the room turns by itself", "Choose \"Stop the room turning\" in the settings.");

/// What is asked for, in the buddy's own left and right: the heading, and how. The second is the
/// widest line of its prompt, always: the panel is fitted to the widest, so one that came and went
/// with the progress would have the whole of it grow and shrink as the head moves.
fn asked(ask: Ask) -> (&'static str, &'static str) {
    match ask {
        Ask::Left => ("Look left", "Turn your head slowly to the left."),
        Ask::Right => ("Look right", "Turn your head slowly to the right."),
        Ask::Up => ("Look up", "Tip your head slowly back, chin up."),
        Ask::Down => ("Look down", "Nod slowly down, chin to chest."),
        Ask::TiltLeft => ("Tilt left", "Left ear slowly to left shoulder."),
        Ask::TiltRight => ("Tilt right", "Right ear slowly to right shoulder."),
    }
}

/// What a state of it looks like; `None` is the opening, with `left` of it to go. Set in lines the
/// panel does not have to wrap, as the waiting screen's are (`crate::waiting::MAX_LINE`).
pub fn words(state: Option<CompassState>, left: Duration) -> Prompt {
    let (heading, body, status) = match state {
        None => (
            "Stop the room turning",
            "Look straight ahead and hold still.\nThen move your head as you are told.".to_string(),
            format!("get ready {}  ·  B to cancel", left.as_secs_f32().ceil().max(1.0)),
        ),
        Some(CompassState::Asking { ask, step, steps, reach, again, too_fast }) => {
            let (heading, how) = asked(ask);
            // In tens: the panel is set anew whenever its words change, and a number that never
            // rests is not read. Down, not to the nearest, so that 100% is never said early.
            let done = (reach.clamp(0.0, 1.0) * 10.0 + 1e-6).floor() * 10.0;
            (
                heading,
                format!(
                    "{}{how}\n\n{done:.0}%{}",
                    if again { "Once more, a little further.\n" } else { "" },
                    if too_fast { "  ·  a little slower" } else { "" },
                ),
                format!("{step} of {steps}  ·  B to cancel"),
            )
        }
        // "Should", because the magnetometer is only as good as the place: beside a loudspeaker
        // the tracker will rightly not follow it.
        Some(CompassState::Measured { .. }) => {
            ("All set", "Measured. The room should stay\nwhere it is now.".to_string(), "done".to_string())
        }
        Some(CompassState::Unclear(why)) => {
            let (what, next) = match why {
                Unclear::NoReadings => (
                    "The glasses sent no readings.",
                    "Unplug them, plug them in again,\nand try once more.",
                ),
                Unclear::TooLong => ("The movements did not come.", "Try again, and turn your head\nuntil it says 100%."),
                Unclear::UnevenField => (
                    "Something magnetic is too near.",
                    "Move away from laptops, speakers\nand phones, and try again.",
                ),
                Unclear::Undecided => (
                    "The readings were not clear enough.",
                    "Try again, a little further\neach way.",
                ),
            };
            ("Didn't work", format!("{what}\nNothing was changed.\n\n{next}"), "B to close".to_string())
        }
    };
    Prompt { heading: heading.into(), body, status }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spatiand_track::HardIron;

    fn asking(ask: Ask, reach: f64) -> CompassState {
        let step = Ask::ALL.iter().position(|a| *a == ask).unwrap() + 1;
        CompassState::Asking { ask, step, steps: Ask::ALL.len(), reach, again: false, too_fast: false }
    }

    fn quick(ask: Ask) -> CompassState {
        CompassState::Asking { ask, step: 1, steps: 6, reach: 0.3, again: false, too_fast: true }
    }

    const MEASURED: CompassState = CompassState::Measured { fit: HardIron::NONE };
    const REASONS: [Unclear; 4] =
        [Unclear::NoReadings, Unclear::TooLong, Unclear::UnevenField, Unclear::Undecided];

    /// Everything it can say.
    fn every_state() -> Vec<Option<CompassState>> {
        let mut all = vec![None, Some(MEASURED)];
        for ask in Ask::ALL {
            for (again, too_fast) in [(false, false), (true, false), (false, true), (true, true)] {
                let reach = 1.0;
                all.push(Some(CompassState::Asking { ask, step: 6, steps: 6, reach, again, too_fast }));
            }
        }
        all.extend(REASONS.map(|why| Some(CompassState::Unclear(why))));
        all
    }

    /// One begun at `at`, with no tracker: what the tracker would say is handed in.
    fn begun(at: Instant) -> Compass {
        Compass { state: None, since: at, too_fast: None, axes: AxisMap::XREAL_AIR }
    }

    #[test]
    fn only_glasses_on_the_buddy_s_head_have_a_compass_to_show() {
        let mut tracker = HeadTracker::new(AxisMap::IDENTITY, spatiand_track::TrackerConfig::default());
        assert_eq!(shown(&tracker, Some("XREAL Air")), AnchorShown::NoCompass, "none has been heard");
        tracker.integrate(&spatiand_hmd::ImuSample {
            timestamp_ns: 1_000_000,
            gyro: glam::DVec3::ZERO,
            accel: glam::DVec3::Z,
            mag: glam::DVec3::new(0.21, 0.0, -0.21),
            temperature_c: None,
        });
        assert_eq!(shown(&tracker, Some("XREAL Air")), AnchorShown::NotYet);
        // Glasses that went, and the headset that is not there, which makes its readings up.
        assert_eq!(shown(&tracker, None), AnchorShown::NoCompass);
        let stand_in = spatiand_hmd::NullHmd::new();
        assert_eq!(shown(&tracker, Some(&spatiand_hmd::Hmd::info(&stand_in).name)), AnchorShown::NoCompass);
    }

    #[test]
    fn every_state_has_words_that_fit_the_panel() {
        // 36 characters: a line of the waiting screen's (34, on the Deck's narrower panel) and two.
        for state in every_state() {
            let p = words(state, OPENING);
            for text in [&p.heading, &p.body, &p.status] {
                assert!(!text.is_empty(), "{state:?} says nothing somewhere");
                for line in text.lines() {
                    assert!(line.chars().count() <= 36, "{} characters: {line:?}", line.chars().count());
                }
            }
        }
    }

    #[test]
    fn b_is_named_as_long_as_it_waits_for_the_buddy() {
        for state in every_state() {
            if !matches!(state, Some(CompassState::Measured { .. })) {
                assert!(words(state, OPENING).status.contains("B to "), "{state:?}");
            }
        }
    }

    #[test]
    fn each_movement_is_told_apart_and_left_is_never_right() {
        let mut said = std::collections::HashSet::new();
        for ask in Ask::ALL {
            let p = words(Some(asking(ask, 0.0)), OPENING);
            let all = format!("{} {}", p.heading, p.body).to_lowercase();
            assert_eq!(all.contains("left"), matches!(ask, Ask::Left | Ask::TiltLeft), "{all}");
            assert_eq!(all.contains("right"), matches!(ask, Ask::Right | Ask::TiltRight), "{all}");
            assert!(said.insert(all), "{ask:?} is asked for in another's words");
        }
        assert_eq!(words(Some(asking(Ask::Up, 0.0)), OPENING).status, "3 of 6  ·  B to cancel");
    }

    #[test]
    fn progress_goes_in_tens_and_never_says_done_early() {
        let shown = |reach: f64| words(Some(asking(Ask::Left, reach)), OPENING).body.lines().last().unwrap().to_string();
        assert_eq!(shown(0.0), "0%");
        assert_eq!(shown(0.3), "30%");
        assert_eq!(shown(0.47), "40%");
        assert_eq!(shown(0.999), "90%");
        assert_eq!(shown(1.0), "100%");
        // Whatever the tracker hands over, it is a share.
        assert_eq!(shown(1.7), "100%");
        assert_eq!(shown(-0.2), "0%");
    }

    #[test]
    fn the_panel_keeps_its_size_while_the_head_moves() {
        let widest = |p: &Prompt| {
            let all = format!("{}\n{}\n{}", p.heading, p.body, p.status);
            all.lines().map(|l| l.chars().count()).max().unwrap()
        };
        for ask in Ask::ALL {
            for again in [false, true] {
                let at = |reach, too_fast| {
                    let state = CompassState::Asking { ask, step: 6, steps: 6, reach, again, too_fast };
                    widest(&words(Some(state), OPENING))
                };
                // Characters, not pixels, so the progress is to be clear of it by a few.
                assert_eq!(at(0.0, false), at(1.0, true), "{ask:?}");
                assert!(at(1.0, true) >= "100%  ·  a little slower".chars().count() + 4, "{ask:?}");
            }
        }
    }

    #[test]
    fn a_second_time_round_says_so() {
        let state = CompassState::Asking { ask: Ask::Down, step: 4, steps: 6, reach: 0.0, again: true, too_fast: false };
        let p = words(Some(state), OPENING);
        assert_eq!(p.heading, "Look down");
        assert!(p.body.starts_with("Once more, a little further.\n"), "{}", p.body);
    }

    #[test]
    fn a_refusal_says_that_nothing_was_changed_and_what_to_try() {
        let mut said = std::collections::HashSet::new();
        for why in REASONS {
            let body = words(Some(CompassState::Unclear(why)), OPENING).body;
            assert!(body.contains("Nothing was changed."), "{body}");
            assert!(body.contains("again"), "{why:?} leaves them with nothing to do: {body}");
            assert!(said.insert(body), "{why:?} is given another's reason");
        }
    }

    #[test]
    fn the_opening_counts_down_and_then_the_tracker_is_asked() {
        let at = Instant::now();
        let mut c = begun(at);
        assert_eq!(c.prompt_at(at).status, "get ready 4  ·  B to cancel");
        assert_eq!(c.prompt_at(at + Duration::from_millis(3500)).status, "get ready 1  ·  B to cancel");
        assert!(c.opening_left(at + Duration::from_millis(3999)) > Duration::ZERO);
        assert_eq!(c.opening_left(at + OPENING), Duration::ZERO);
        // Asked: no second opening, however soon.
        assert!(c.hear(Some(asking(Ask::Left, 0.0)), at + OPENING));
        assert_eq!(c.opening_left(at), Duration::ZERO);
        assert_eq!(c.prompt_at(at + OPENING).heading, "Look left");
    }

    #[test]
    fn a_word_about_the_speed_stays_long_enough_to_be_read() {
        let at = Instant::now();
        let mut c = begun(at);
        c.hear(Some(quick(Ask::Left)), at);
        c.hear(Some(asking(Ask::Left, 0.3)), at + Duration::from_millis(14));
        assert!(c.prompt_at(at + Duration::from_millis(500)).body.ends_with("30%  ·  a little slower"));
        assert!(c.prompt_at(at + SLOWER).body.ends_with("30%"));
    }

    #[test]
    fn a_good_ending_goes_by_itself_and_soon() {
        let at = Instant::now();
        let mut c = begun(at);
        // Minutes of asking do not count against the time the ending has.
        assert!(c.hear(Some(asking(Ask::TiltRight, 0.9)), at + Duration::from_secs(120)));
        let done = at + Duration::from_secs(121);
        assert!(c.hear(Some(MEASURED), done));
        assert_eq!(c.prompt_at(done).heading, "All set");
        assert!(c.hear(Some(MEASURED), done + Duration::from_millis(2400)));
        assert!(!c.hear(Some(MEASURED), done + GOOD));
    }

    #[test]
    fn a_refusal_stays_to_be_read_and_is_never_stuck() {
        let at = Instant::now();
        let mut c = begun(at);
        let near = Some(CompassState::Unclear(Unclear::UnevenField));
        assert!(c.hear(near, at));
        assert!(c.hear(near, at + Duration::from_secs(15)));
        assert!(!c.hear(near, at + REFUSED), "with no B in reach it has to go by itself");
    }

    #[test]
    fn it_goes_when_the_tracker_lets_go_of_it() {
        let at = Instant::now();
        let mut c = begun(at);
        assert!(c.hear(Some(asking(Ask::Left, 0.5)), at));
        assert!(!c.hear(None, at));
    }

    #[test]
    fn glasses_gone_or_another_axis_map_ends_it_at_once() {
        let mut tracker = HeadTracker::new(AxisMap::XREAL_AIR, Default::default());
        let mut c = Compass::new(&tracker);
        assert!(c.tick(&mut tracker, true), "the opening");
        assert!(!c.tick(&mut tracker, false));
        assert!(tracker.compass().is_none());
        let mut c = Compass::new(&tracker);
        tracker.set_axes(AxisMap::IDENTITY);
        assert!(!c.tick(&mut tracker, true));
    }

    #[test]
    fn b_puts_it_away_and_is_only_taken_while_it_runs() {
        let mut tracker = HeadTracker::new(AxisMap::XREAL_AIR, Default::default());
        let mut compass = Some(Compass::new(&tracker));
        assert!(put_away(&mut compass, &mut tracker));
        assert!(compass.is_none() && tracker.compass().is_none());
        assert!(!put_away(&mut compass, &mut tracker), "B is the room's again");
    }

    #[test]
    fn the_notice_names_the_row_as_it_is_written() {
        let mut shell = Shell::new(Vec::new(), Default::default(), true);
        shell.offer_compass();
        let row = shell.hud().items().iter().find(|i| i.action == spatiand_shell::HudAction::MeasureCompass).unwrap();
        assert!(NOTICE.1.contains(&format!("\"{}\"", row.label)), "{}", NOTICE.1);
        assert_eq!(words(None, OPENING).heading, row.label);
    }
}
