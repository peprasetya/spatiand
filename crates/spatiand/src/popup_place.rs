//! Where the menus of an application that speaks Wayland go: one rule, for the room's own applications and for a host's
//! (`crates/spatiand-host`, which has this file by its path).

use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_positioner::ConstraintAdjustment;
use smithay::utils::{Logical, Point, Rectangle, Size};
use smithay::wayland::shell::xdg::PositionerState;

/// Where a menu goes: where its positioner says, kept within its window where it fits there.
///
/// A window in the room is its own plane with no screen round it, and for a long time the room
/// took that to mean there was no edge to mind: every menu went exactly where the client first
/// asked (`PositionerState::get_geometry`), and what the client said to do when that is past an
/// edge -- flip to the other side of the anchor, slide along it -- was never done. A client that
/// leaves the edges to the compositor, as Chromium does on Wayland, then opens every submenu of
/// a menu at the window's right edge to the right, wholly outside the window: over whatever
/// window is beside it, or over nothing. "The spatimesh Chromium menu is going to right outside
/// the window" (the owner, 2026-12-11).
///
/// The edge is the window: `window` is its size, and `parent_at` where the menu's parent starts
/// in it (nothing for the window's own menu, the menu's place for a submenu's), both as the
/// positioner counts, from the window's geometry. The answer is counted from the parent, as
/// `xdg_popup.configure` gives it.
///
/// * Across and down are settled apart. Where the menu is no larger than the window it is kept
///   inside it by the positioner's own flip and slide.
/// * Where it is larger than the window -- Chromium's own menu is taller than a small window --
///   it goes where it was asked on that axis and hangs past the edge: it is drawn and pressed
///   there as anywhere (`pointer::aim`).
/// * Never resized. A screen's edge cuts a menu off, so a desktop may shrink one to fit and
///   have it scroll; nothing is cut off here, and a whole menu past the edge is better than a
///   scrolling one inside it.
pub fn place_popup(
    positioner: &PositionerState,
    window: Size<i32, Logical>,
    parent_at: Point<i32, Logical>,
) -> Rectangle<i32, Logical> {
    let asked = positioner.get_geometry();
    // The window, counted from the menu's parent; on an axis the menu cannot fit in, exactly
    // what was asked, which leaves that axis as it is.
    let mut within = Rectangle::new((-parent_at.x, -parent_at.y).into(), window);
    if asked.size.w > window.w {
        within.loc.x = asked.loc.x;
        within.size.w = asked.size.w;
    }
    if asked.size.h > window.h {
        within.loc.y = asked.loc.y;
        within.size.h = asked.size.h;
    }
    let mut positioner = *positioner;
    positioner.constraint_adjustment.remove(ConstraintAdjustment::ResizeX | ConstraintAdjustment::ResizeY);
    positioner.get_unconstrained_geometry(within)
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_positioner::{Anchor, Gravity};

    const WINDOW: (i32, i32) = (1280, 800);

    fn positioner(
        size: (i32, i32),
        anchor_rect: (i32, i32, i32, i32),
        anchor: Anchor,
        gravity: Gravity,
        adjustment: u32,
    ) -> PositionerState {
        PositionerState {
            rect_size: size.into(),
            anchor_rect: Rectangle::new((anchor_rect.0, anchor_rect.1).into(), (anchor_rect.2, anchor_rect.3).into()),
            anchor_edges: anchor,
            gravity,
            constraint_adjustment: ConstraintAdjustment::from_bits_truncate(adjustment),
            ..PositionerState::default()
        }
    }

    fn placed(p: &PositionerState, parent_at: (i32, i32)) -> (i32, i32, i32, i32) {
        let r = place_popup(p, Size::from(WINDOW), parent_at.into());
        (r.loc.x, r.loc.y, r.size.w, r.size.h)
    }

    // What Chromium 159 asks for, read off its own side of the wire (`WAYLAND_DEBUG=client`) in
    // a 1280x800 window: its menu under the three dots, then "History" inside that.

    #[test]
    fn a_menu_taller_than_its_window_goes_where_it_was_asked_and_is_not_shrunk() {
        // slide_x | flip_y | resize_y. Flipped it would not fit either; resized it would
        // scroll. It hangs below the window, whole.
        let menu = positioner((375, 801), (1240, 47, 34, 35), Anchor::BottomRight, Gravity::BottomLeft, 41);
        assert_eq!(placed(&menu, (0, 0)), (899, 82, 375, 801));
    }

    #[test]
    fn a_submenu_at_the_windows_right_edge_opens_to_the_left_of_its_menu() {
        // slide_y | flip_x | resize_x | resize_y, from the right edge of a menu at 899, 82:
        // asked for at 375 across the menu, which is 1274 across the window, all of it outside.
        let submenu = positioner((362, 146), (0, 213, 375, 1), Anchor::TopRight, Gravity::BottomRight, 54);
        assert_eq!(submenu.get_geometry().loc.x, 375);
        let (x, y, w, h) = placed(&submenu, (899, 82));
        assert_eq!((x, y, w, h), (-362, 213, 362, 146));
        // In the window: wholly inside it.
        assert!(899 + x >= 0 && 899 + x + w <= WINDOW.0);
    }

    #[test]
    fn a_submenu_low_in_a_menu_is_slid_up_into_the_window_not_shrunk() {
        let submenu = positioner((330, 355), (0, 632, 375, 1), Anchor::TopRight, Gravity::BottomRight, 54);
        let (x, y, w, h) = placed(&submenu, (899, 82));
        assert_eq!((x, w, h), (-330, 330, 355));
        // Its bottom on the window's: 82 + y + 355 = 800.
        assert_eq!(82 + y + h, WINDOW.1);
    }

    #[test]
    fn a_menu_with_room_stays_where_it_was_asked() {
        let menu = positioner((200, 300), (400, 200, 1, 1), Anchor::BottomRight, Gravity::BottomRight, 0x3f);
        assert_eq!(placed(&menu, (0, 0)), (401, 201, 200, 300));
    }

    #[test]
    fn a_context_menu_near_the_bottom_right_corner_flips_both_ways() {
        // flip_x | flip_y | slide_x | slide_y.
        let menu = positioner((300, 400), (1200, 700, 1, 1), Anchor::BottomRight, Gravity::BottomRight, 15);
        let (x, y, w, h) = placed(&menu, (0, 0));
        assert_eq!((x + w, y + h), (1200, 700));
    }

    #[test]
    fn a_menu_that_says_nothing_of_edges_is_left_past_them() {
        let menu = positioner((300, 400), (1200, 700, 1, 1), Anchor::BottomRight, Gravity::BottomRight, 0);
        assert_eq!(placed(&menu, (0, 0)), (1201, 701, 300, 400));
    }

    #[test]
    fn a_menu_wider_than_its_window_is_left_across_but_still_kept_in_down() {
        let menu = positioner((1400, 300), (10, 700, 1, 1), Anchor::BottomRight, Gravity::BottomRight, 15);
        let (x, y, w, h) = placed(&menu, (0, 0));
        assert_eq!((x, w), (11, 1400));
        assert!(y >= 0 && y + h <= WINDOW.1);
    }
}
