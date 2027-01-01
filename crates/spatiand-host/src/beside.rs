//! **What hangs past a window's edge.** The host streams windows one by one, and a menu is drawn into the picture of the
//! window it belongs to. One that the window is too small for goes where it was asked, as those of the room's own
//! applications do ([`crate::popup_place`]), and hangs past the edge there. The picture is then as large as the window and
//! that together, and the session is told which part of it is the window and what hangs beside it ([`HostMessage::Part`], as
//! a Mac's host says it): the window stays as large as it is in the room, and the menu is shown past its edge.
//!
//! **A picture begins at its window's corner, whatever hangs there**: nothing goes further to the left or up than that. So a
//! place in the picture is that place in the window with a menu open or without, and what was pressed as one came or went is
//! pressed where it was meant.
//!
//! Only to a session that says it shows it ([`ClientMessage::Reads`]). To any other a menu is kept inside the window, and is
//! cut off where it is larger than that.
//!
//! [`ClientMessage::Reads`]: spatiand_stream::ClientMessage::Reads

use smithay::backend::renderer::utils::with_renderer_surface_state;
use smithay::desktop::PopupManager;
use smithay::utils::{Logical, Point, Rectangle, Size};
use smithay::wayland::shell::xdg::PositionerState;
use spatiand_stream::{Eyes, HostMessage, Layer, WindowId};

use crate::popup_place::place_popup;
use crate::state::{surface_of, Host, Tracked};

/// A picture with something beside its window is made larger by this much at a time, and is not made smaller until nothing
/// is there any more: every size is an encoder of its own, and the menus of a menu come and go as the pointer passes them.
const STEP: i32 = 256;

/// What is made a picture of: a window, and the menus that reach past its edge.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Picture {
    /// The size of the picture.
    pub size: (u32, u32),
    /// The window, in the corner of it.
    window: (i32, i32),
    /// Each menu, whole: x, y, width, height in the picture.
    beside: Vec<(i32, i32, i32, i32)>,
}

impl Picture {
    /// Of a window with these menus on it, whose picture `was` so large, for an encoder that takes `most`.
    fn of(window: Size<i32, Logical>, menus: impl Iterator<Item = Rectangle<i32, Logical>>, was: Option<(u32, u32)>, most: (u32, u32)) -> Picture {
        let end = |menu: &Rectangle<i32, Logical>| (menu.loc.x + menu.size.w, menu.loc.y + menu.size.h);
        let over: Vec<_> = menus.filter(|menu| !menu.size.is_empty() && (end(menu).0 > window.w || end(menu).1 > window.h)).collect();
        let along = |window: i32, ends: i32, was: u32, most: u32| {
            let needed = if ends > window { (ends + STEP - 1) / STEP * STEP } else { window };
            needed.max(was as i32).min(most as i32).max(window)
        };
        let was = was.filter(|_| !over.is_empty()).unwrap_or_default();
        let (w, h) = (
            along(window.w, over.iter().map(|menu| end(menu).0).max().unwrap_or(0), was.0, most.0),
            along(window.h, over.iter().map(|menu| end(menu).1).max().unwrap_or(0), was.1, most.1),
        );
        Picture {
            size: (w.max(0) as u32, h.max(0) as u32),
            window: (window.w, window.h),
            beside: over.iter().map(|menu| (menu.loc.x, menu.loc.y, menu.size.w, menu.size.h)).collect(),
        }
    }

    /// What of it is the window, as the session is told it from the picture that is made `at` this time.
    fn part(&self, window: WindowId, at: u64) -> HostMessage {
        let all = self.size;
        HostMessage::Part {
            window,
            from: at,
            source: (0, 0, all.0, all.1),
            across: all,
            inside: (0, 0, self.window.0, self.window.1),
            beside: self.beside.clone(),
        }
    }
}

/// Where a menu of a Wayland window goes, as [`place_popup`] has it, and nowhere before its window's corner.
pub fn place(positioner: &PositionerState, window: Size<i32, Logical>, parent_at: Point<i32, Logical>) -> Rectangle<i32, Logical> {
    let mut placed = place_popup(positioner, window, parent_at);
    placed.loc = (placed.loc.x.max(-parent_at.x), placed.loc.y.max(-parent_at.y)).into();
    placed
}

impl Host {
    /// Whether a menu of this window may hang past its edge: the session shows it there, and the window is a picture that
    /// stands in the room as it is, and not two of them or the room itself.
    pub fn hangs_past(&self, tracked: &Tracked) -> bool {
        self.session_shows_beside && crate::appcontrol::presented(self, tracked) == (Eyes::Mono, Layer::Window)
    }

    /// The picture to make of a window as it is now, whose picture `was` so large.
    pub fn picture_of(&self, tracked: &Tracked, was: Option<(u32, u32)>) -> Picture {
        let window = tracked.window.geometry().size;
        let most = crate::sizing::most();
        if !self.hangs_past(tracked) {
            return Picture::of(window, std::iter::empty(), was, most);
        }
        let x11 = self.x11_menus_on(tracked.id).into_iter().map(|(_, menu)| menu);
        let popups = surface_of(&tracked.window).into_iter().flat_map(|surface| PopupManager::popups_for_surface(&surface).collect::<Vec<_>>());
        let wayland = popups.filter_map(|(popup, at)| {
            let surface = popup.wl_surface();
            with_renderer_surface_state(surface, |state| state.buffer().is_some()).filter(|drawn| *drawn)?;
            let size = Some(popup.geometry().size).filter(|size| !size.is_empty());
            Some(Rectangle::new(at, size.unwrap_or_else(|| smithay::desktop::utils::bbox_from_surface_tree(surface, (0, 0)).size)))
        });
        Picture::of(window, x11.chain(wayland), was, most)
    }

    /// What the session is to be told before it has this picture of a window, made `at` this time: nothing where it knows it
    /// already, or where there never was anything beside that window to tell it of.
    pub fn to_say_of(&mut self, id: WindowId, picture: &Picture, at: u64) -> Option<HostMessage> {
        let tracked = self.windows.iter_mut().find(|t| t.id == id)?;
        // (Once something has been said, every size is: what it knows is of a picture as large as the one before.)
        if tracked.told.as_ref().map_or(picture.beside.is_empty(), |told| told == picture) {
            return None;
        }
        tracked.told = Some(picture.clone());
        Some(picture.part(id, at))
    }

    /// Another session, or none: it says for itself what it shows, and has been told nothing of any window.
    pub fn nothing_is_told(&mut self) {
        (self.session_shows_beside, self.session_has_a_pointer) = (false, false);
        self.pointer.is_untold();
        for tracked in &mut self.windows {
            tracked.told = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_positioner::{Anchor, ConstraintAdjustment, Gravity};

    const MOST: (u32, u32) = (4096, 4096);

    fn rect(x: i32, y: i32, w: i32, h: i32) -> Rectangle<i32, Logical> {
        Rectangle::new((x, y).into(), (w, h).into())
    }

    #[test]
    fn a_picture_is_its_window_until_something_hangs_past_the_edge() {
        let window = (601, 401).into();
        let plain = Picture::of(window, std::iter::empty(), None, MOST);
        assert_eq!(plain, Picture { size: (601, 401), window: (601, 401), beside: vec![] });
        // A menu within it changes nothing, nor does the size of a picture that something hung in before.
        assert_eq!(Picture::of(window, [rect(0, 25, 200, 376)].into_iter(), Some((601, 768)), MOST), plain);
        // One that hangs below: as much larger as is needed, in steps; and as wide as it was.
        let long = Picture::of(window, [rect(10, 25, 100, 620), rect(30, 40, 100, 100)].into_iter(), Some((601, 401)), MOST);
        assert_eq!(long, Picture { size: (601, 768), window: (601, 401), beside: vec![(10, 25, 100, 620)] });
        // Its own menu, to the side: wider too, and as high as it is, until neither is there.
        let both = Picture::of(window, [rect(10, 25, 100, 620), rect(110, 30, 700, 90)].into_iter(), Some(long.size), MOST);
        assert_eq!((both.size, both.beside.len()), ((1024, 768), 2));
        assert_eq!(Picture::of(window, [rect(10, 25, 100, 620)].into_iter(), Some(both.size), MOST).size, (1024, 768));
        assert_eq!(Picture::of(window, std::iter::empty(), Some(both.size), MOST), plain);
    }

    /// An encoder takes so much and no more: what is past that is cut off, and never the window.
    #[test]
    fn a_picture_is_no_larger_than_the_encoder_takes() {
        let window = Size::from((4000, 2000));
        assert_eq!(Picture::of(window, [rect(0, 0, 100, 5000)].into_iter(), None, MOST).size, (4000, 4096));
        // A window that is larger itself is asked to be smaller, by its own size (`sizing::more_than_it_takes`).
        assert_eq!(Picture::of((5000, 2000).into(), [rect(0, 0, 100, 5000)].into_iter(), None, MOST).size, (5000, 4096));
    }

    /// **A menu that its window is too small for is as large as it asks to be**, and the session is told of what hangs past the
    /// edge with the picture that has it; one that cannot show that has it made to fit, as before there was any telling.
    #[test]
    fn a_session_that_shows_it_is_told_of_a_menu_past_the_edge() {
        let mut played = crate::input::played::a_host();
        let mut client = played.client();
        let (id, shown) = played.window(&mut client);
        let now = |played: &crate::input::played::Played| played.host.picture_of(&played.host.windows[0], None);
        let plain = Picture { size: (64, 64), window: (64, 64), beside: vec![] };
        let (placed, menu) = played.menu(&mut client, &shown, (10, 20), (30, 300));
        assert_eq!(placed, (10, 0, 30, 64));
        assert_eq!(now(&played), plain);
        drop(menu);
        played.host.session_shows_beside = true;
        let (placed, menu) = played.menu(&mut client, &shown, (10, 20), (30, 300));
        assert_eq!(placed, (10, 20, 30, 300));
        let with = now(&played);
        assert_eq!(with, Picture { size: (64, 512), window: (64, 64), beside: vec![placed] });
        let part = |from, size, beside| HostMessage::Part { window: id, from, source: (0, 0, size, size * 8), across: (size, size * 8), inside: (0, 0, 64, 64), beside };
        assert_eq!(played.host.to_say_of(id, &with, 7), Some(part(7, 64, vec![placed])));
        assert_eq!(played.host.to_say_of(id, &with, 8), None, "it knows");
        // Gone: the window is its picture again, and is that of every size it has from here on.
        drop(menu);
        played.turn(&mut client);
        assert_eq!(now(&played), plain);
        for size in [(64, 64), (80, 50)] {
            let whole = Picture { size, window: (size.0 as i32, size.1 as i32), beside: vec![] };
            let said = HostMessage::Part { window: id, from: 9, source: (0, 0, size.0, size.1), across: size, inside: (0, 0, size.0 as i32, size.1 as i32), beside: vec![] };
            assert_eq!(played.host.to_say_of(id, &whole, 9), Some(said));
        }
        // The next session has been told nothing, and is told nothing of a window that has nothing.
        played.host.nothing_is_told();
        assert_eq!(played.host.to_say_of(id, &plain, 10), None);
        assert!(!played.host.session_shows_beside);
    }

    #[test]
    fn no_menu_goes_before_its_windows_corner() {
        let (window, all) = (Size::from((600, 400)), ConstraintAdjustment::all());
        let positioner = |anchor: (i32, i32), size: (i32, i32)| PositionerState {
            rect_size: size.into(),
            anchor_rect: rect(anchor.0, anchor.1, 1, 1),
            anchor_edges: Anchor::TopLeft,
            gravity: Gravity::TopLeft,
            constraint_adjustment: all,
            ..PositionerState::default()
        };
        // Up from a place near the bottom, and higher than all there is above it: down from the top, all of it shown.
        assert_eq!(place(&positioner((300, 390), (100, 700)), window, (0, 0).into()), rect(200, 0, 100, 700));
        // Of a menu that is itself at 100, 50: counted from that.
        assert_eq!(place(&positioner((200, 340), (100, 700)), window, (100, 50).into()), rect(100, -50, 100, 700));
        // One that fits goes as in the room.
        assert_eq!(place(&positioner((300, 390), (100, 200)), window, (0, 0).into()), rect(200, 190, 100, 200));
    }
}
