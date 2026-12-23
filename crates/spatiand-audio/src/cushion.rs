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
//! does not stand still. So a sound from another computer may have 60 more than it begins with, or it
//! would be cut without any stall. No more: by as much as it is later than the picture it lies behind
//! it, and from 125 ms on that is noticed (ITU-R BT.1359). docs/remote.md has the measurements.
//!
//! On the Deck and on any other Linux a sound goes into the pipe of a `pw-cat`, and what is in hand is
//! what is unread there and what still waits before it: `spatiand`'s `remote/sound.rs`.

/// How much is in hand, in frames of the sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cushion {
    /// With so much a sound begins, silence as far as it has not come yet.
    pub ahead: usize,
    /// More there never is.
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
