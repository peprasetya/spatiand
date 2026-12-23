//! **The sizes asked of a window and not yet answered**: the arithmetic one end keeps of what it
//! has asked a window to be, with nothing of either end's protocol in it. The room keeps one for
//! each window (`Spatiand::request_size`, `Spatiand::keep_size_in_step`); a host keeps the same of
//! the sizes the room asks of its windows and of what its own compositor asks.
//!
//! A window may answer a size long after it has acknowledged being asked it: the room's own client
//! for a host's windows acknowledges each configure at once, and the host's pictures at the new
//! size come a tenth of a second and more later, a film's at the old size meanwhile. A picture of
//! the old size after the acknowledgement is no answer. Taken for one, the next configure for any
//! other reason -- the focus, the window put away -- asked the window its old size, and a window
//! resized by the buddy's handles was resized back.
//!
//! What it holds, for one window: the size the window was when the first size still in flight was
//! asked, then each size asked since, in order; the last is the size proposed to it. And what it
//! was asked once and answered with a size of its own. Nothing is timed: it changes only as a size
//! is asked ([`Asked::ask`]) and as the window draws ([`Asked::drawn`]).

/// A width and a height, in whatever the two ends count a window in.
pub type Size = (i32, i32);

/// How many sizes asked are kept in flight: past it the oldest asked is dropped, and the size the
/// window was is kept.
pub const MOST: usize = 64;

/// What was asked of one window's size.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Asked {
    /// The size the window was when the first of them was asked, then each size asked, in order:
    /// the last is the one proposed to it. Empty while none is in flight.
    sizes: Vec<Size>,
    /// A size it was asked and answered with one of its own: (asked, got).
    refused: Option<(Size, Size)>,
}

impl Asked {
    /// Whether the window is to be asked to be `size`, where it `is` that size now and `proposed`
    /// is the size it was last told to be: if so the ask is in flight from now, and `size` is to be
    /// proposed and sent. Not when it is the size last asked and not answered yet; nor when none is
    /// in flight and the window is that size; nor when it was asked exactly this and answered with a
    /// size of its own, and still is that -- a drag held on one size does not ask, and is refused,
    /// for ever, a frame each.
    pub fn ask(&mut self, size: Size, is: Size, proposed: Option<Size>) -> bool {
        self.mind(proposed);
        if self.sizes.last() == Some(&size) || self.sizes.is_empty() && is == size || self.refused == Some((size, is)) {
            return false;
        }
        self.refused = None;
        if self.sizes.is_empty() {
            self.sizes.push(is);
        }
        self.sizes.push(size);
        if self.sizes.len() > MOST + 1 {
            self.sizes.remove(1);
        }
        true
    }

    /// The window has drawn itself at `is`, every configure it was sent acknowledged, and
    /// `proposed` is the size it was last told to be: whether the size proposed to it is now to
    /// follow the window (`true`) -- none is in flight; or this is the size last asked, which is
    /// answered; or it is a size of its own (a terminal's grid, a shape it keeps), kept as its
    /// answer to the size last asked -- or whether a size asked is still in flight and nothing
    /// changes (`false`): this is the size it was, or a size asked on the way to the last (a drag
    /// is many asks, and the pictures lag them all).
    pub fn drawn(&mut self, is: Size, proposed: Option<Size>) -> bool {
        self.mind(proposed);
        // The last time it is in the list: a drag back to where it began asks the size it was.
        match self.sizes.iter().rposition(|s| *s == is) {
            None if self.sizes.is_empty() => true,
            Some(at) if at + 1 == self.sizes.len() => {
                self.sizes.clear();
                true
            }
            Some(_) => false,
            None => {
                self.refused = self.sizes.last().map(|last| (*last, is));
                self.sizes.clear();
                true
            }
        }
    }

    /// Whether a size asked is still to be answered.
    pub fn in_flight(&self) -> bool {
        !self.sizes.is_empty()
    }

    /// What is kept holds only while it ends with the size proposed: if something else has said a
    /// size since -- full screen and back, maximised and back -- it is forgotten.
    fn mind(&mut self, proposed: Option<Size>) {
        if self.sizes.last().copied() != proposed {
            self.sizes.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Asked, Size, MOST};

    /// Asked `size` of a window that `is` a size, with what was proposed being the last asked (or
    /// the size it is, with none in flight), as the room keeps it; and what is proposed after.
    fn ask(asked: &mut Asked, size: Size, is: Size, proposed: &mut Size) -> bool {
        let asking = asked.ask(size, is, Some(*proposed));
        if asking {
            *proposed = size;
        }
        asking
    }

    /// Drawn at `is`; what is proposed after.
    fn drawn(asked: &mut Asked, is: Size, proposed: &mut Size) -> bool {
        let follows = asked.drawn(is, Some(*proposed));
        if follows {
            *proposed = is;
        }
        follows
    }

    #[test]
    fn none_asked_the_proposed_size_follows_the_window() {
        let (mut asked, mut proposed) = (Asked::default(), (1280, 800));
        assert!(drawn(&mut asked, (4, 4), &mut proposed));
        assert_eq!(proposed, (4, 4));
        // It is that size: nothing asked. Another: asked.
        assert!(!ask(&mut asked, (4, 4), (4, 4), &mut proposed));
        assert!(ask(&mut asked, (8, 8), (4, 4), &mut proposed));
        assert!(asked.in_flight());
    }

    #[test]
    fn a_picture_of_the_size_it_was_after_the_ack_is_no_answer() {
        // The room's own client acks at once; the host's pictures at 8x8 come later.
        let (mut asked, mut proposed) = (Asked::default(), (4, 4));
        assert!(ask(&mut asked, (8, 8), (4, 4), &mut proposed));
        assert!(!drawn(&mut asked, (4, 4), &mut proposed), "the size it was: still in flight");
        assert_eq!(proposed, (8, 8), "the size asked stays proposed");
        assert!(drawn(&mut asked, (8, 8), &mut proposed), "the size asked: answered");
        assert!(!asked.in_flight());
        assert_eq!(proposed, (8, 8));
    }

    #[test]
    fn a_picture_of_a_size_asked_on_the_way_is_no_answer_to_the_last() {
        // A drag: many asks, the pictures lagging.
        let (mut asked, mut proposed) = (Asked::default(), (4, 4));
        for size in [(6, 6), (8, 8), (12, 12)] {
            assert!(ask(&mut asked, size, (4, 4), &mut proposed));
        }
        for late in [(6, 6), (8, 8), (4, 4)] {
            assert!(!drawn(&mut asked, late, &mut proposed), "{late:?}");
            assert_eq!(proposed, (12, 12));
        }
        assert!(drawn(&mut asked, (12, 12), &mut proposed));
        assert!(!asked.in_flight());
    }

    #[test]
    fn a_size_of_its_own_is_followed_and_kept_as_its_answer() {
        // A terminal's grid: asked 8x8, it is 6x6.
        let (mut asked, mut proposed) = (Asked::default(), (4, 4));
        assert!(ask(&mut asked, (8, 8), (4, 4), &mut proposed));
        assert!(drawn(&mut asked, (6, 6), &mut proposed));
        assert_eq!(proposed, (6, 6));
        assert_eq!(asked.refused, Some(((8, 8), (6, 6))));
        // A drag held on 8x8 asks it again and again: refused once, asked no more.
        for _ in 0..3 {
            assert!(!ask(&mut asked, (8, 8), (6, 6), &mut proposed));
        }
        // Another size is asked, and the answer forgotten; and 8x8 again after it is asked too.
        assert!(ask(&mut asked, (9, 9), (6, 6), &mut proposed));
        assert_eq!(asked.refused, None);
        assert!(ask(&mut asked, (8, 8), (6, 6), &mut proposed));
        // Once it is another size than the one it answered with, the same ask is asked.
        let mut other = Asked::default();
        let mut proposed = (4, 4);
        assert!(ask(&mut other, (8, 8), (4, 4), &mut proposed));
        assert!(drawn(&mut other, (6, 6), &mut proposed));
        assert!(drawn(&mut other, (5, 5), &mut proposed));
        assert!(ask(&mut other, (8, 8), (5, 5), &mut proposed));
    }

    #[test]
    fn a_window_that_stays_the_size_it_was_keeps_the_size_asked_proposed() {
        // Refused outright: the size asked goes with every configure, and is not asked again by
        // itself.
        let (mut asked, mut proposed) = (Asked::default(), (4, 4));
        assert!(ask(&mut asked, (8, 8), (4, 4), &mut proposed));
        for _ in 0..5 {
            assert!(!drawn(&mut asked, (4, 4), &mut proposed));
        }
        assert_eq!(proposed, (8, 8));
        assert!(!ask(&mut asked, (8, 8), (4, 4), &mut proposed), "the last asked, not answered: not asked again");
    }

    #[test]
    fn what_was_asked_is_forgotten_once_something_else_said_a_size() {
        // Full screen's end, or a maximise's, said the size the window is: what was asked before
        // it is no longer what is proposed.
        let mut asked = Asked::default();
        assert!(asked.ask((8, 8), (4, 4), Some((4, 4))));
        assert!(asked.ask((8, 8), (4, 4), Some((4, 4))), "the last asked, but 4x4 was said since: asked again");
        assert!(!asked.ask((8, 8), (4, 4), Some((8, 8))), "and now it is in flight");
        // At a picture: forgotten, and the window followed.
        assert!(asked.drawn((4, 4), Some((5, 5))));
        assert!(!asked.in_flight());
    }

    #[test]
    fn a_drag_back_to_where_it_began_is_answered_by_the_size_it_was() {
        let (mut asked, mut proposed) = (Asked::default(), (4, 4));
        assert!(ask(&mut asked, (8, 8), (4, 4), &mut proposed));
        assert!(ask(&mut asked, (4, 4), (4, 4), &mut proposed), "back: asked, the size it was being in flight");
        assert!(drawn(&mut asked, (4, 4), &mut proposed), "the size last asked");
        assert!(!asked.in_flight());
    }

    #[test]
    fn at_most_so_many_asks_are_kept_and_the_size_it_was_with_them() {
        // Asked 2x2 to 103x103, a hundred and two sizes: the last sixty-four are kept, 40x40 on.
        let (mut asked, mut proposed) = (Asked::default(), (1, 1));
        let last = MOST as i32 + 39;
        for n in 2..=last {
            assert!(ask(&mut asked, (n, n), (1, 1), &mut proposed));
        }
        assert_eq!(asked.sizes.len(), MOST + 1);
        assert_eq!(asked.sizes[0], (1, 1), "the size it was is kept");
        assert_eq!(asked.sizes[1], (last - MOST as i32 + 1, last - MOST as i32 + 1), "the oldest asks are dropped");
        assert_eq!(asked.sizes[MOST], (last, last));
        assert!(!drawn(&mut asked, (1, 1), &mut proposed), "a picture of the size it was is still none");
        // An ask dropped is no longer known: a picture of it is taken for a size of its own.
        assert!(drawn(&mut asked, (2, 2), &mut proposed));
        assert!(!asked.in_flight());
    }
}
