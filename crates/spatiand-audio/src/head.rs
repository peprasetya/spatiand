//! The head that all sound is heard with: one, opened once, by whichever engine this device has.

use std::sync::Arc;

use crate::{Ears, Spatialise};

/// How the head is made: measured if the machine has a dataset, worked out if not.
#[derive(Debug, Clone, Copy)]
pub enum Head {
    /// Load a SOFA dataset, falling back to the arithmetic head if it cannot be read.
    Measured,
    /// Always the arithmetic head. For a machine with no dataset, and for telling the two
    /// apart when something sounds wrong.
    Reasoned,
}

impl Head {
    /// Opened, which for a measured one takes a quarter of a second. Said once, rather than as the first sound
    /// arrives: whether sound can come from behind is worth knowing before anything plays.
    pub fn open(self, rate: u32) -> Arc<dyn Spatialise> {
        match self {
            Head::Measured => match crate::hrtf::Hrtf::system(rate) {
                Ok(head) => return Arc::new(head),
                Err(e) => log::warn!("spatial audio: no measured head ({e}); sounds will be placed but not convincingly behind you"),
            },
            Head::Reasoned => {}
        }
        Arc::new(crate::Panner::new(rate))
    }
}

/// A head that several sounds are heard with, each on a thread of its own perhaps.
impl Spatialise for Arc<dyn Spatialise> {
    fn ears_into(&self, direction: glam::DVec3, out: &mut Ears) {
        (**self).ears_into(direction, out);
    }

    fn taps(&self) -> usize {
        (**self).taps()
    }
}
