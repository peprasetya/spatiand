//! Pads read by something else and handed in, by an id of its own: on Android, where an app cannot
//! open `/dev/input`, the app's `InputDevice` events; on a Mac, which has no such thing, what
//! `GameController` says. [`Gamepads::poll`](crate::gamepad::Gamepads::poll) returns them beside the
//! ones it reads itself, so everything after it treats them alike. What each platform's button
//! numbers mean is its own (`pads.rs` in `spatiand-android` and `spatiand-mac`); the rest is here.

use std::sync::{Mutex, MutexGuard};

use crate::gamepad::GamepadState;

/// Sets one of a pad's buttons by the platform's own number for it; whether it is a pad's button.
pub type Set = fn(&mut GamepadState, i32, bool) -> bool;

#[derive(Default)]
struct Inner {
    pads: Vec<(i32, GamepadState)>,
    /// Buttons pressed since the last frame, which a release must not overtake: (pad, button).
    fresh: Vec<(i32, i32)>,
    /// Buttons let go of before a frame could see them pressed. Released by [`Handed::settle`],
    /// after the frame has read them, so a quick press is never lost between frames.
    unseen: Vec<(i32, i32)>,
}

impl Inner {
    fn known(&mut self, id: i32) -> Option<&mut GamepadState> {
        self.pads.iter_mut().find(|(i, _)| *i == id).map(|(_, state)| state)
    }
}

#[derive(Default)]
pub struct Handed(Mutex<Inner>);

/// The process's own: what the app hands over, from whichever of its threads.
pub fn pads() -> &'static Handed {
    static PADS: std::sync::OnceLock<Handed> = std::sync::OnceLock::new();
    PADS.get_or_init(Handed::default)
}

impl Handed {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Something a pad said of itself: taken into its state, and the pad there from its first word.
    pub fn with<R>(&self, id: i32, f: impl FnOnce(&mut GamepadState) -> R) -> R {
        let mut inner = self.lock();
        if inner.known(id).is_none() {
            log::info!("controller {id} arrived");
            inner.pads.push((id, GamepadState::default()));
        }
        f(inner.known(id).expect("just put there"))
    }

    /// A button going down or up; whether it is a pad's.
    pub fn button(&self, id: i32, code: i32, down: bool, set: Set) -> bool {
        {
            let mut inner = self.lock();
            if down {
                inner.fresh.push((id, code));
            } else if inner.fresh.contains(&(id, code)) {
                inner.unseen.push((id, code));
                // Asked of a pad that is none: the one there keeps its button until it is seen.
                return set(&mut GamepadState::default(), code, false);
            }
        }
        self.with(id, |pad| set(pad, code, down))
    }

    /// Once a frame, after the pads were read: presses have been seen, and the releases that waited
    /// for that are applied -- to the pads that are there. One that had gone meanwhile came back by
    /// its own release, a pad nobody holds, and stayed for as long as the room ran.
    pub fn settle(&self, set: Set) {
        let mut inner = self.lock();
        inner.fresh.clear();
        for (id, code) in std::mem::take(&mut inner.unseen) {
            if let Some(pad) = inner.known(id) {
                set(pad, code, false);
            }
        }
    }

    /// A pad unplugged or switched off, and with it whatever of it was still to be told.
    pub fn gone(&self, id: i32) {
        let mut inner = self.lock();
        let before = inner.pads.len();
        inner.pads.retain(|(i, _)| *i != id);
        inner.fresh.retain(|(i, _)| *i != id);
        inner.unseen.retain(|(i, _)| *i != id);
        if inner.pads.len() != before {
            log::info!("controller {id} left");
        }
    }

    /// Every pad as it is now.
    pub fn states(&self) -> Vec<GamepadState> {
        self.lock().pads.iter().map(|(_, state)| *state).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(pad: &mut GamepadState, code: i32, down: bool) -> bool {
        match code {
            0 => pad.a = down,
            1 => pad.b = down,
            _ => return false,
        }
        true
    }

    #[test]
    fn a_pad_that_goes_as_its_press_is_let_go_of_stays_gone() {
        let pads = Handed::default();
        // Pressed and let go of between two frames, and unplugged before the next has settled it.
        assert!(pads.button(7, 0, true, set));
        assert!(pads.button(7, 0, false, set));
        pads.gone(7);
        assert!(pads.states().is_empty());
        pads.settle(set);
        assert!(pads.states().is_empty(), "no ghost of it");
        // One that comes after it under the same number begins with nothing owed.
        assert!(pads.button(7, 0, true, set));
        pads.settle(set);
        assert!(pads.states()[0].a, "held until it is let go of");
    }

    #[test]
    fn a_pad_that_goes_leaves_the_others_their_presses() {
        let pads = Handed::default();
        for id in [1, 2] {
            pads.button(id, 0, true, set);
            pads.button(id, 0, false, set);
        }
        pads.gone(1);
        assert_eq!(pads.states().len(), 1);
        assert!(pads.states()[0].a, "the frame sees it");
        pads.settle(set);
        assert_eq!(pads.states().len(), 1);
        assert!(!pads.states()[0].a, "and then its release");
    }

    #[test]
    fn a_press_shorter_than_a_frame_is_seen_by_one() {
        let pads = Handed::default();
        pads.button(3, 1, true, set);
        pads.button(3, 1, false, set);
        assert!(pads.states()[0].b);
        pads.settle(set);
        assert!(!pads.states()[0].b);
        // A longer one is let go of when it is.
        pads.button(3, 1, true, set);
        pads.settle(set);
        assert!(pads.states()[0].b);
        pads.button(3, 1, false, set);
        assert!(!pads.states()[0].b);
    }

    #[test]
    fn a_button_that_is_no_pads_is_said_to_be_none() {
        let pads = Handed::default();
        assert!(!pads.button(4, 99, true, set));
        assert!(!pads.button(4, 99, false, set));
    }
}
