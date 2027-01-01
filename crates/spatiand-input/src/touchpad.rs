//! A PlayStation pad's touchpad as the room's pointer: moved as a mouse moves it.
//!
//! **By how far the thumb slides, on every platform.** The owner, 2026-12-28: "Relative on all."
//! On the phone and the Mac it was so already; on the Deck the place of the thumb was the place of
//! the pointer, as on the Deck's own trackpads, so the whole touchpad was the whole view, a
//! millimetre of thumb was a degree, and each touch threw the pointer to wherever the thumb had
//! come down. A thumb lifted and put down elsewhere is a hand making room, and moves nothing.
//!
//! [`ThumbTravel`] is what every room loop turns the touchpad into the pointer by. What it moves
//! is the pointer the platform has: the phone's or the Mac's (their controllers' `nudge`), or on
//! the Deck, whose own pads say where a thumb is and keep nothing, [`TouchpadPointer`].
//!
//! The Deck's own trackpads are as they were: [`RoomPads`] hands them on first and untouched.

use std::time::{Duration, Instant};

use crate::gamepad::Touchpad;
use crate::report::{ControllerState, Pad};
use crate::steady::SteadyPad;

/// The pointer's travel for the thumb's, both in pad units: the whole touchpad, which is 2 wide,
/// is about three quarters of the view, so a corner is a slide and a half away and a word is easy.
pub const GAIN: f32 = 0.75;

/// How long a pointer that is moved by travel may be still before it goes. While the thumb is
/// off the pad making room it has to stay where it is, or it would be gone between two slides.
pub const HIDE_AFTER: Duration = Duration::from_secs(4);

/// How far a thumb slid since the last frame.
#[derive(Debug, Default)]
pub struct ThumbTravel {
    /// Where the thumb was last frame, if it was on, and which touch it was.
    last: Option<(f32, f32, u32)>,
}

impl ThumbTravel {
    /// Once a frame: how far to move the pointer, in its pad units, for the thumb on `touch`.
    /// Nothing for the frame a thumb comes down in, wherever it does, nor for the one another
    /// thumb is followed from ([`Touchpad::contact`]); `None` with no thumb on.
    pub fn frame(&mut self, touch: Option<&Touchpad>) -> Option<(f32, f32)> {
        let here = touch.filter(|t| t.touched).map(|t| (t.x, t.y, t.contact));
        let was = std::mem::replace(&mut self.last, here);
        let here = here?;
        let was = was.filter(|was| was.2 == here.2).unwrap_or(here);
        Some(((here.0 - was.0) * GAIN, (here.1 - was.1) * GAIN))
    }
}

/// The Deck's pointer while a PlayStation pad's touchpad moves it, which stays where it was left.
#[derive(Debug, Default)]
pub struct TouchpadPointer {
    travel: ThumbTravel,
    /// Where the pointer is, −1..1 each way, whatever moved it last.
    at: (f32, f32),
    /// The thumb's wander kept off it: see [`SteadyPad`].
    steady: SteadyPad,
    /// When a thumb was last on, while the pointer is still there for it.
    stirred: Option<Instant>,
    thumb: bool,
}

impl TouchpadPointer {
    /// Once a frame, with the touchpad if there is a thumb on it or it is pressed: the right pad
    /// the pointer is, while it is this one's.
    fn frame(&mut self, touch: Option<&Touchpad>, now: Instant) -> Option<Pad> {
        if let Some((dx, dy)) = self.travel.frame(touch) {
            self.at.0 = (self.at.0 + dx).clamp(-1.0, 1.0);
            self.at.1 = (self.at.1 + dy).clamp(-1.0, 1.0);
        }
        self.thumb = touch.is_some();
        if self.thumb {
            self.stirred = Some(now);
        }
        if self.stirred.is_none_or(|since| now.duration_since(since) >= HIDE_AFTER) {
            self.let_go();
            return None;
        }
        let pad = Pad {
            x: self.at.0,
            y: self.at.1,
            touched: true,
            // Pressing the touchpad clicks where the pointer is.
            clicked: touch.is_some_and(|t| t.clicked),
            // It says nothing of pressure. Anything steady will do for what reads it, which
            // looks at change rather than at the value.
            pressure: 8000,
        };
        let pad = self.steady.update(&pad, now);
        if !self.thumb {
            // Where it was seen to be left is where the next slide goes on from.
            self.at = (pad.x, pad.y);
        }
        Some(pad)
    }

    /// The pointer is there, moved by something else -- the Deck's own right pad, a mouse -- which
    /// has it now: a slide on the touchpad goes on from there.
    pub fn moved_to(&mut self, x: f32, y: f32) {
        self.at = (x, y);
        self.let_go();
    }

    fn let_go(&mut self) {
        self.stirred = None;
        self.steady = SteadyPad::default();
    }

    /// While the pointer is only there from before, no thumb on the touchpad: since when. A mouse
    /// moved after that has the pointer.
    pub fn resting_since(&self) -> Option<Instant> {
        self.stirred.filter(|_| !self.thumb)
    }
}

/// The pads as the Deck's room reads them, for its pointer, wheel, menus and keyboard.
#[derive(Debug, Default)]
pub struct RoomPads {
    left: SteadyPad,
    right: SteadyPad,
    pub touchpad: TouchpadPointer,
}

impl RoomPads {
    /// Once a frame: the Deck's own controls, if there are any, with their thumbs held still
    /// ([`SteadyPad`]), and in the place of a right pad nobody is touching, the pointer that a
    /// PlayStation pad's touchpad (`touch`: with a thumb on it, or pressed) moves. `None` with
    /// neither, on a PC.
    pub fn frame(&mut self, own: Option<&ControllerState>, touch: Option<Touchpad>, now: Instant) -> Option<ControllerState> {
        let mut state = own.map(|own| ControllerState {
            left_pad: self.left.update(&own.left_pad, now),
            right_pad: self.right.update(&own.right_pad, now),
            ..*own
        });
        // Read even when it is not used, so that a thumb there has no travel saved up.
        let pointer = self.touchpad.frame(touch.as_ref(), now);
        match state.as_mut() {
            Some(state) if state.right_pad.touched => self.touchpad.moved_to(state.right_pad.x, state.right_pad.y),
            Some(state) if state.right_pad.clicked => {}
            _ => {
                if let Some(pad) = pointer {
                    state.get_or_insert_with(Default::default).right_pad = pad;
                }
            }
        }
        state
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::press::PadClicks;
    use crate::scroll_trace::CONTACT_2;

    /// The room reads the pads once a frame, at the glasses' 72 Hz.
    const FRAME: Duration = Duration::from_micros(13_889);

    fn thumb(x: f32, y: f32) -> Option<Touchpad> {
        Some(Touchpad { x, y, touched: true, ..Touchpad::default() })
    }

    /// What the Deck's loop did until 2026-12-28: the thumb's place in the right pad's, then both
    /// pads held still.
    #[derive(Default)]
    struct Before {
        left: SteadyPad,
        right: SteadyPad,
    }

    impl Before {
        fn frame(&mut self, own: Option<&ControllerState>, touch: Option<Touchpad>, now: Instant) -> Option<ControllerState> {
            let mut state = own.copied();
            if let Some(t) = touch {
                let state = state.get_or_insert_with(Default::default);
                if !state.right_pad.touched {
                    state.right_pad = Pad { x: t.x, y: t.y, touched: true, clicked: t.clicked, pressure: 8000 };
                }
            }
            if let Some(state) = state.as_mut() {
                state.left_pad = self.left.update(&state.left_pad, now);
                state.right_pad = self.right.update(&state.right_pad, now);
            }
            state
        }
    }

    /// A slide from one place to another, over `frames` frames.
    fn slide(from: (f32, f32), to: (f32, f32), frames: usize) -> Vec<Option<Touchpad>> {
        (0..=frames)
            .map(|i| {
                let t = i as f32 / frames as f32;
                thumb(from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t)
            })
            .collect()
    }

    /// The room's right pad for each frame of `touches`, with no controls of the machine's own.
    fn drive(pads: &mut RoomPads, start: Instant, touches: &[Option<Touchpad>]) -> Vec<Option<Pad>> {
        touches
            .iter()
            .enumerate()
            .map(|(i, touch)| pads.frame(None, *touch, start + FRAME * i as u32).map(|state| state.right_pad))
            .collect()
    }

    fn place(pad: Option<Pad>) -> (f32, f32) {
        let pad = pad.expect("the pointer is there");
        assert!(pad.touched);
        (pad.x, pad.y)
    }

    /// Within what a thumb is held still by.
    fn near(a: (f32, f32), b: (f32, f32)) -> bool {
        (a.0 - b.0).abs() <= crate::steady::RESTING + 1e-4 && (a.1 - b.1).abs() <= crate::steady::RESTING + 1e-4
    }

    #[test]
    fn the_pointer_goes_as_far_as_the_thumb_slides_from_where_it_was() {
        let mut pads = RoomPads::default();
        let start = Instant::now();
        // Put down in a corner, the pointer is where it was: in the middle of the view.
        let seen = drive(&mut pads, start, &slide((-0.9, 0.9), (-0.5, 0.7), 30));
        assert_eq!(place(seen[0]), (0.0, 0.0), "the first touch threw the pointer");
        assert!(near(place(seen[30]), (0.4 * GAIN, -0.2 * GAIN)), "{:?}", seen[30]);
        // And no further than the edge of the view, from which it comes straight back.
        let seen = drive(&mut pads, start + FRAME * 31, &[vec![None], slide((-1.0, 0.0), (1.0, 0.0), 30), slide((1.0, 0.0), (0.8, 0.0), 10)].concat());
        assert!(near(place(seen[31]), (1.0, -0.2 * GAIN)), "{:?}", seen[31]);
        assert!(near(place(seen[42]), (1.0 - 0.2 * GAIN, -0.2 * GAIN)), "{:?}", seen[42]);
    }

    #[test]
    fn a_thumb_lifted_and_put_down_elsewhere_moves_nothing() {
        let mut pads = RoomPads::default();
        let start = Instant::now();
        let left = place(*drive(&mut pads, start, &slide((0.0, 0.0), (0.6, 0.4), 30)).last().unwrap());
        // Off for a third of a second: the pointer stays, and is not pressed.
        let off = drive(&mut pads, start + FRAME * 31, &[None; 24]);
        assert!(off.iter().all(|pad| place(*pad) == left && !pad.unwrap().clicked), "{off:?}");
        let on = drive(&mut pads, start + FRAME * 55, &[thumb(-0.8, -0.9); 5]);
        assert!(on.iter().all(|pad| place(*pad) == left), "{on:?}");
        // Off for good it goes, as the phone's and the Mac's do; and comes back where it was.
        let late = start + FRAME * 60 + HIDE_AFTER;
        assert_eq!(pads.frame(None, None, late), None);
        assert_eq!(place(pads.frame(None, thumb(0.9, 0.1), late + FRAME).map(|s| s.right_pad)), left);
    }

    #[test]
    fn pressing_the_touchpad_clicks_where_the_pointer_is() {
        let mut pads = RoomPads::default();
        let mut clicks = PadClicks::default();
        let start = Instant::now();
        drive(&mut pads, start, &slide((0.0, 0.0), (0.4, 0.0), 30));
        // Lifted, put down in a corner and pressed there for five frames, and off with the press.
        let press = |clicked| Some(Touchpad { x: -0.9, y: -0.9, touched: true, clicked, contact: 0 });
        let touches = [vec![None; 5], vec![press(false); 5], vec![press(true); 5], vec![None; 5]].concat();
        let mut told = Vec::new();
        for (i, touch) in touches.into_iter().enumerate() {
            let now = start + FRAME * (31 + i as u32);
            let state = pads.frame(None, touch, now).expect("the pointer is there");
            assert!(near((state.right_pad.x, state.right_pad.y), (0.4 * GAIN, 0.0)), "frame {i}: {:?}", state.right_pad);
            let down = clicks.update(&state.left_pad, false, &state.right_pad, state.right_pad.clicked, true, now).right;
            if told.last() != Some(&down) {
                told.push(down);
            }
        }
        assert_eq!(told, [false, true, false]);
    }

    #[test]
    fn one_stroke_goes_as_far_on_the_deck_as_on_the_phone_and_the_mac() {
        let stroke = slide((-0.3, 0.2), (0.5, -0.6), 40);
        // As the loop the phone and the Mac share does it: their controller's `nudge`, then the
        // thumb held still.
        let start = Instant::now();
        let (mut travel, mut at, mut steady) = (ThumbTravel::default(), (0.0f32, 0.0f32), SteadyPad::default());
        let phone: Vec<(f32, f32)> = stroke
            .iter()
            .enumerate()
            .map(|(i, touch)| {
                let (dx, dy) = travel.frame(touch.as_ref()).expect("a thumb is on");
                at = ((at.0 + dx).clamp(-1.0, 1.0), (at.1 + dy).clamp(-1.0, 1.0));
                let pad = steady.update(&Pad { x: at.0, y: at.1, touched: true, ..Pad::default() }, start + FRAME * i as u32);
                (pad.x, pad.y)
            })
            .collect();
        let deck: Vec<(f32, f32)> = drive(&mut RoomPads::default(), start, &stroke).into_iter().map(place).collect();
        assert_eq!(deck, phone);
    }

    /// The owner's daily tool: the Deck's own right pad, by a stroke recorded from one, is to the
    /// last bit what it was, pressed or not, whatever a PlayStation pad's touchpad is doing.
    #[test]
    fn the_decks_own_pads_are_as_they_were() {
        let own = |i: usize| {
            let (x, y, clicked, pressure) = CONTACT_2[i];
            let right_pad = Pad { x, y, touched: true, clicked, pressure };
            ControllerState { right_pad, left_pad: Pad { x: y, y: x, ..right_pad }, ..ControllerState::default() }
        };
        let start = Instant::now();
        for with_a_thumb_there in [false, true] {
            let (mut before, mut after) = (Before::default(), RoomPads::default());
            for i in 0..CONTACT_2.len() {
                let touch = if with_a_thumb_there { thumb(0.9 - i as f32 * 0.005, 0.3) } else { None };
                let now = start + FRAME * i as u32;
                assert_eq!(after.frame(Some(&own(i)), touch, now), before.frame(Some(&own(i)), touch, now), "frame {i}");
            }
            // Lifted: nothing touched, as ever.
            if !with_a_thumb_there {
                let now = start + FRAME * CONTACT_2.len() as u32;
                let up = ControllerState::default();
                assert_eq!(after.frame(Some(&up), None, now), Some(up));
            }
        }
        // Come to from a touchpad the thumb has just left: where the thumb is, at once, and once it
        // is off again nothing of the touchpad's is left.
        let mut after = RoomPads::default();
        drive(&mut after, start, &slide((0.0, 0.0), (0.5, 0.5), 30));
        let mut before = Before::default();
        for i in 0..CONTACT_2.len() {
            let now = start + FRAME * (31 + i as u32);
            assert_eq!(after.frame(Some(&own(i)), None, now), before.frame(Some(&own(i)), None, now), "frame {i}");
        }
        let up = ControllerState::default();
        assert_eq!(after.frame(Some(&up), None, start + FRAME * 400), Some(up));
    }

    #[test]
    fn a_slide_goes_on_from_wherever_the_pointer_was_put() {
        let mut pads = RoomPads::default();
        let start = Instant::now();
        // Moved by the Deck's own right pad.
        let own = ControllerState { right_pad: Pad { x: 0.6, y: -0.4, touched: true, ..Pad::default() }, ..ControllerState::default() };
        pads.frame(Some(&own), None, start);
        let up = ControllerState::default();
        let seen = pads.frame(Some(&up), thumb(-1.0, 1.0), start + FRAME).map(|s| s.right_pad);
        assert_eq!(place(seen), (0.6, -0.4));
        // Lifted, it is only there from before, and a mouse that moves has it.
        assert_eq!(pads.touchpad.resting_since(), None);
        pads.frame(Some(&up), None, start + FRAME * 2);
        assert_eq!(pads.touchpad.resting_since(), Some(start + FRAME));
        pads.touchpad.moved_to(-0.2, 0.1);
        assert_eq!(pads.frame(Some(&up), None, start + FRAME * 3), Some(up));
        assert_eq!(place(pads.frame(Some(&up), thumb(0.7, 0.7), start + FRAME * 4).map(|s| s.right_pad)), (-0.2, 0.1));
    }
}
