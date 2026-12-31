//! The glasses made to plug themselves in again, by their own change of mode.
//!
//! Going from one eye to two, or back, the glasses' display goes and comes back some three seconds
//! later: to the computer it is unplugged and plugged in. macOS keeps some
//! displays that are plugged in out of use without a word (`docs/mac.md`, "Glasses plugged in while
//! Spatiand runs"), and this is what can be done about it with nobody touching the cable.
//!
//! Asked for by the Mac's app alone. It is made of what [`Hmd`] has, so no driver changes for it.

use crate::{DisplayMode, Hmd, Result};

/// How the glasses are to come back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Replug {
    /// In two eyes. Glasses that are in two eyes already go to one first: asked for the mode they
    /// are in they do nothing.
    TwoEyes,
    /// In whichever they are not in: one eye after two, and two after one, where an earlier
    /// [`Replug::TwoEyes`] was not taken. Either way they go and come back once.
    Other,
}

/// Ask it of them. What they came to, or why they did not. May take a few seconds: see
/// [`Hmd::start_from_one_eye`], which looks at the mode they say they are in.
pub fn replug(glasses: &mut dyn Hmd, how: Replug) -> Result<DisplayMode> {
    let put_back = glasses.start_from_one_eye();
    if how == Replug::Other && put_back {
        // (It says that it asked, and not whether they took it: one that did not is asked again, and what
        // comes of that is the answer.)
        if glasses.display_mode() != DisplayMode::Mono {
            return glasses.set_display_mode(DisplayMode::Mono);
        }
        return Ok(DisplayMode::Mono);
    }
    glasses.set_display_mode(DisplayMode::Stereo)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HmdError, HmdEvent, HmdInfo, NullHmd};
    use std::time::Duration;

    /// Glasses that keep what they were asked for, and count how often their display went and came.
    struct Asked {
        null: NullHmd,
        mode: DisplayMode,
        came: Vec<DisplayMode>,
        deaf: bool,
        /// How many of the next askings they do not take.
        misses: u32,
    }

    impl Asked {
        fn new(mode: DisplayMode) -> Self {
            Asked { null: NullHmd::new(), mode, came: Vec::new(), deaf: false, misses: 0 }
        }
    }

    impl Hmd for Asked {
        fn info(&self) -> &HmdInfo {
            self.null.info()
        }
        fn set_display_mode(&mut self, mode: DisplayMode) -> Result<DisplayMode> {
            if self.deaf || self.misses > 0 {
                self.misses = self.misses.saturating_sub(1);
                return Err(HmdError::NoAck { what: "display mode", msgid: 8 });
            }
            // (Asked for the mode they are in, they do nothing.)
            if mode != self.mode {
                self.mode = mode;
                self.came.push(mode);
            }
            Ok(mode)
        }
        fn display_mode(&self) -> DisplayMode {
            self.mode
        }
        fn poll(&mut self, _: Duration) -> Result<Option<HmdEvent>> {
            Ok(None)
        }
        fn start_from_one_eye(&mut self) -> bool {
            // (As the XREAL's: that it asked, whether or not they took it.)
            let two = self.mode == DisplayMode::Stereo;
            if two {
                let _ = self.set_display_mode(DisplayMode::Mono);
            }
            two
        }
    }

    #[test]
    fn plugged_in_in_one_eye_they_come_back_in_two() {
        let mut glasses = Asked::new(DisplayMode::Mono);
        assert_eq!(replug(&mut glasses, Replug::TwoEyes).unwrap(), DisplayMode::Stereo);
        assert_eq!(glasses.came, [DisplayMode::Stereo]);
    }

    #[test]
    fn in_two_eyes_already_they_go_to_one_first() {
        let mut glasses = Asked::new(DisplayMode::Stereo);
        assert_eq!(replug(&mut glasses, Replug::TwoEyes).unwrap(), DisplayMode::Stereo);
        assert_eq!(glasses.came, [DisplayMode::Mono, DisplayMode::Stereo]);
    }

    #[test]
    fn asked_again_they_come_back_once_whichever_way_they_were() {
        let mut glasses = Asked::new(DisplayMode::Stereo);
        assert_eq!(replug(&mut glasses, Replug::Other).unwrap(), DisplayMode::Mono);
        assert_eq!(glasses.came, [DisplayMode::Mono]);
        // The first asking was not taken: they are in one eye still.
        let mut glasses = Asked::new(DisplayMode::Mono);
        assert_eq!(replug(&mut glasses, Replug::Other).unwrap(), DisplayMode::Stereo);
        assert_eq!(glasses.came, [DisplayMode::Stereo]);
    }

    /// Not taken the first time, one eye is asked for again; and not taken then either, it is not said to be so.
    #[test]
    fn one_eye_that_was_not_taken_is_not_said_to_be() {
        let mut glasses = Asked::new(DisplayMode::Stereo);
        glasses.misses = 1;
        assert_eq!(replug(&mut glasses, Replug::Other).unwrap(), DisplayMode::Mono);
        assert_eq!(glasses.came, [DisplayMode::Mono]);
        let mut glasses = Asked::new(DisplayMode::Stereo);
        glasses.deaf = true;
        assert!(replug(&mut glasses, Replug::Other).is_err());
        assert!(glasses.came.is_empty());
    }

    #[test]
    fn glasses_that_do_not_answer_are_an_error() {
        let mut glasses = Asked::new(DisplayMode::Mono);
        glasses.deaf = true;
        assert!(replug(&mut glasses, Replug::TwoEyes).is_err());
        assert!(replug(&mut glasses, Replug::Other).is_err());
    }
}
