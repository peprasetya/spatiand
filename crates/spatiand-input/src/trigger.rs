//! An analogue trigger read as a button.
//!
//! The controller reports both: a digital bit that closes at the very bottom of the travel,
//! and the analogue pull it took to get there. Using only the bit means every click needs the
//! trigger bottomed out against its stop, which is a firm squeeze for something that is meant
//! to be the mouse button you use all day. Using the analogue value with a single threshold is
//! worse — a finger resting near it chatters the button on and off several times a second.
//!
//! So: two thresholds. It takes a deliberate pull to press, and letting go most of the way to
//! release, with a band in between where nothing changes. The digital bit is honoured as well,
//! since a fully-pulled trigger is a press by any reading, and it is the one part of this whose
//! meaning does not depend on a threshold we chose.
//!
//! [`PointerTriggers`] is what every room loop clicks its pointer by, with the machine's own
//! triggers and with another pad's.

use crate::layout::Control;
use crate::report::ControllerState;

/// Pull past this and the trigger is down.
const PRESS: f32 = 0.55;
/// Release back past this and it is up again. The gap between the two is the anti-chatter band.
const RELEASE: f32 = 0.30;

/// One trigger's press state.
#[derive(Debug, Default, Clone, Copy)]
pub struct Trigger {
    down: bool,
}

impl Trigger {
    /// Feed this frame's pull (0..1) and the digital full-pull bit. Returns whether it is down.
    ///
    /// Must be called every frame, including frames where the answer is obviously no: the
    /// hysteresis is state, and a call skipped is a release that never happened.
    pub fn update(&mut self, pull: f32, bottomed: bool) -> bool {
        self.down = if self.down {
            bottomed || pull > RELEASE
        } else {
            bottomed || pull >= PRESS
        };
        self.down
    }

    pub fn is_down(&self) -> bool {
        self.down
    }
}

/// A trigger as another pad says it.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Pull {
    /// 0..1.
    pub pull: f32,
    /// Pulled all the way, or down, for one that says no more than that.
    pub bottomed: bool,
}

/// What the triggers do to the pointer's two buttons, `[left, right]`: R2 is the left button, L2
/// the right one.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct TriggerClicks {
    /// Whether each side's click is held, by whichever trigger.
    pub held: [bool; 2],
    /// Whether it is by the machine's own, under a finger that can be told so.
    pub own: [bool; 2],
}

/// **The triggers that click the pointer, where the layout says so ("Pointer click")**: the
/// machine's own and any other pad's alike, in every room loop. The owner, 2026-12-28, asked
/// whether another pad's should too: "yes, pointer click on all three".
///
/// Another pad's is read as the Deck's own is, by [`Trigger`]. Each is held by itself, and either
/// holds the click: with both pulled it goes down once, and comes up when the last is let go.
#[derive(Debug, Default, Clone, Copy)]
pub struct PointerTriggers {
    own: [Trigger; 2],
    others: [Trigger; 2],
}

impl PointerTriggers {
    /// Once for every frame the pointer's buttons are read in, whatever is pulled: see
    /// [`Trigger::update`]. `clicks` is what the layout says of each side
    /// (`Delivery::pointer_clicks`); a trigger it uses for anything else reads as let go here, so
    /// the pointer does not also click with it.
    pub fn frame(&mut self, clicks: [bool; 2], own: &ControllerState, others: [Pull; 2]) -> TriggerClicks {
        let own = [
            Pull { pull: own.left_trigger, bottomed: own.buttons.is_down(Control::L2) },
            Pull { pull: own.right_trigger, bottomed: own.buttons.is_down(Control::R2) },
        ];
        let mut out = TriggerClicks::default();
        for side in 0..2 {
            let read = |trigger: &mut Trigger, by: Pull| {
                let by = if clicks[side] { by } else { Pull::default() };
                trigger.update(by.pull, by.bottomed)
            };
            out.own[side] = read(&mut self.own[side], own[side]);
            out.held[side] = read(&mut self.others[side], others[side]) || out.own[side];
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Buttons;

    fn pulled(pull: f32) -> Pull {
        Pull { pull, bottomed: pull >= 0.95 }
    }

    /// The Deck's own controls with its triggers `[left, right]` this far.
    fn deck(pulls: [f32; 2]) -> ControllerState {
        let mut raw = 0;
        for (pull, control) in pulls.into_iter().zip([Control::L2, Control::R2]) {
            if pull >= 0.95 {
                raw |= 1 << control.bit().expect("a bit of the report's");
            }
        }
        ControllerState { left_trigger: pulls[0], right_trigger: pulls[1], buttons: Buttons::from_raw(raw), ..Default::default() }
    }

    const PULLS: [f32; 14] = [0.0, 0.2, 0.4, 0.54, 0.55, 0.7, 0.94, 1.0, 0.94, 0.5, 0.31, 0.3, 0.1, 0.0];

    /// A pull and its letting go, by the machine's own trigger and by another pad's: the click is
    /// the same, frame for frame.
    #[test]
    fn another_pads_trigger_clicks_as_the_decks_own() {
        for side in 0..2 {
            let (mut own, mut other) = (PointerTriggers::default(), PointerTriggers::default());
            let mut told = Vec::new();
            for pull in PULLS {
                let (mut ours, mut theirs) = ([0.0; 2], [Pull::default(); 2]);
                ours[side] = pull;
                theirs[side] = pulled(pull);
                let a = own.frame([true; 2], &deck(ours), [Pull::default(); 2]);
                let b = other.frame([true; 2], &deck([0.0; 2]), theirs);
                assert_eq!(a.held, b.held, "at {pull}");
                assert_eq!((a.own, b.own), (a.held, [false; 2]));
                assert!(!b.held[1 - side], "the other button");
                if told.last() != Some(&b.held[side]) {
                    told.push(b.held[side]);
                }
            }
            assert_eq!(told, [false, true, false]);
        }
    }

    /// The Deck's own by themselves: as they were read until there were others.
    #[test]
    fn the_decks_own_triggers_are_as_they_were() {
        let mut now = PointerTriggers::default();
        let mut before = [Trigger::default(); 2];
        for (i, pull) in PULLS.into_iter().chain(PULLS).enumerate() {
            // The layout takes the left one away in the middle of a pull.
            let clicks = [i != 7, true];
            let state = deck([pull, pull]);
            let was = [
                before[0].update(if clicks[0] { pull } else { 0.0 }, clicks[0] && pull >= 0.95),
                before[1].update(pull, pull >= 0.95),
            ];
            let is = now.frame(clicks, &state, [Pull::default(); 2]);
            assert_eq!((is.held, is.own), (was, was), "frame {i}");
        }
    }

    #[test]
    fn a_layouts_own_trigger_does_not_click() {
        let mut triggers = PointerTriggers::default();
        let all = [pulled(1.0); 2];
        assert_eq!(triggers.frame([false; 2], &deck([1.0; 2]), all), TriggerClicks::default());
        assert_eq!(triggers.frame([true, false], &deck([0.0; 2]), all).held, [true, false]);
        // Taken over while it is held, it lets go.
        assert_eq!(triggers.frame([false; 2], &deck([0.0; 2]), all).held, [false; 2]);
    }

    #[test]
    fn two_triggers_on_one_side_are_one_press() {
        let mut triggers = PointerTriggers::default();
        // Ours, theirs: overlapped, and then the one that was first let go of first, the other
        // resting where it was never a press.
        let frames = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.4, 1.0), (0.4, 0.6), (0.4, 0.0), (0.0, 0.0), (0.0, 1.0), (1.0, 1.0), (1.0, 0.4), (0.0, 0.4)];
        let mut told = Vec::new();
        for (ours, theirs) in frames {
            let now = triggers.frame([true; 2], &deck([0.0, ours]), [Pull::default(), pulled(theirs)]).held[1];
            if told.last() != Some(&now) {
                told.push(now);
            }
        }
        // (0.4 is still held by one that was pressed: in the sixth frame ours is, in the last theirs.)
        assert_eq!(told, [false, true, false, true]);
        assert!(!triggers.frame([true; 2], &deck([0.0; 2]), [Pull::default(); 2]).held[1]);
    }

    #[test]
    fn a_deliberate_pull_presses_and_letting_go_releases() {
        let mut t = Trigger::default();
        assert!(!t.update(0.0, false));
        assert!(!t.update(0.4, false), "half a pull is not a click");
        assert!(t.update(0.7, false));
        assert!(t.update(0.0, false) == false);
    }

    #[test]
    fn a_finger_resting_on_the_threshold_does_not_chatter() {
        // The failure this prevents: a trigger held right at the edge sending dozens of clicks
        // a second into whatever is under the cursor.
        let mut t = Trigger::default();
        t.update(0.6, false);
        for pull in [0.54, 0.56, 0.53, 0.57, 0.52] {
            assert!(t.is_down() == t.update(pull, false), "chattered at {pull}");
            assert!(t.is_down(), "released inside the band at {pull}");
        }
        assert!(
            !t.update(0.2, false),
            "past the release threshold it lets go"
        );
    }

    #[test]
    fn the_digital_bit_presses_on_its_own() {
        // Belt and braces: if the analogue field is ever wrong or dead, a bottomed-out trigger
        // still clicks.
        let mut t = Trigger::default();
        assert!(t.update(0.0, true));
        assert!(!t.update(0.0, false));
    }
}
