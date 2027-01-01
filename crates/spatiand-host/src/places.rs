//! **Where the X11 windows are on X's screen.** X11 has one screen for all its programs, and goes by where things are on it:
//! a program whose menu is open takes a press for its own that is made where the menu is, what is dragged is for the window
//! that is where it is let go of, and of two windows at one place the upper one gets the wheel. A session has windows and no
//! screen, and they were all put into its corner, one over another: a press in one chose a row of the menu of another.
//!
//! So each has a place of its own there, out of reach of the next, with a screen for itself: an output that the X server
//! alone is told of, as of one more monitor. It is as large as the one screen that all others see is
//! ([`Host::fit_screen_to_windows`]), for that window alone; and where the window fills its screen it is as large as the
//! window, which a game takes for the size of the display.
//!
//! The first is always there, in the corner, and is the first window's: with one window all is as if there were no others.

use std::sync::atomic::{AtomicUsize, Ordering};

use smithay::output::{Mode, Output, PhysicalProperties, Subpixel};
use smithay::reexports::wayland_server::backend::GlobalId;
use smithay::reexports::wayland_server::DisplayHandle;
use smithay::utils::{Logical, Physical, Point, Rectangle, Size, Transform};
use smithay::xwayland::X11Surface;

use crate::state::{Host, DEFAULT_WINDOW_SIZE};

/// From one place to the next, across and down: more than a window and the menus that hang from it take.
const APART: i32 = 4096;
/// How many there are in a row, and how many rows: a place on X's screen is counted to 32767. (Any more share the first.)
const ROW: usize = 8;

/// Which place a window has, kept with it: none, for one that has not been shown or has gone.
#[derive(Default)]
struct At(AtomicUsize);

/// Where this window is on X's screen: in the corner, if it has no place.
pub fn of(window: &X11Surface) -> Point<i32, Logical> {
    let at = window.user_data().get::<At>().map_or(0, |at| at.0.load(Ordering::Relaxed));
    Places::corner(at)
}

fn is_at(window: &X11Surface, index: usize) {
    window.user_data().get_or_insert_threadsafe(At::default).0.store(index, Ordering::Relaxed);
}

/// One place, and the window that is at it, which filled the whole screen when it was last looked at (`full`).
struct Place {
    screen: Output,
    global: GlobalId,
    window: Option<X11Surface>,
    full: bool,
}

impl Place {
    fn fills(&self) -> bool {
        self.window.as_ref().is_some_and(|window| window.is_fullscreen())
    }
}

pub struct Places {
    display: DisplayHandle,
    places: Vec<Place>,
    /// Withdrawn, and not taken away yet: the X server may be about to ask for one that it has just been told of.
    withdrawn: Vec<GlobalId>,
}

impl Places {
    pub fn new(display: &DisplayHandle) -> Places {
        let mut places = Places { display: display.clone(), places: Vec::new(), withdrawn: Vec::new() };
        places.one_more();
        places
    }

    /// The corner of one of them.
    fn corner(index: usize) -> Point<i32, Logical> {
        ((index % ROW) as i32 * APART, (index / ROW) as i32 * APART).into()
    }

    fn one_more(&mut self) {
        let index = self.places.len();
        let screen = a_screen(format!("spatiand-host-x{}", index + 1), Self::corner(index));
        let global = screen.create_global_with_filter::<Host, _>(&self.display, crate::x_server::is_one);
        self.places.push(Place { screen, global, window: None, full: false });
    }

    /// Where this window is, which has its place from here on: the first that is free, or one more.
    pub fn give(&mut self, window: &X11Surface) -> Point<i32, Logical> {
        self.places.iter_mut().for_each(|place| {
            place.window.take_if(|there| !smithay::utils::IsAlive::alive(there));
        });
        let has = |place: &Place| place.window.as_ref() == Some(window);
        let free = |place: &Place| place.window.is_none();
        let index = self.places.iter().position(has).or_else(|| self.places.iter().position(free)).unwrap_or(self.places.len());
        if index < ROW * ROW {
            if index == self.places.len() {
                self.one_more();
            }
            self.places[index].window = Some(window.clone());
            is_at(window, index);
        }
        of(window)
    }

    /// The screen that it has for itself.
    pub fn screen(&self, window: &X11Surface) -> &Output {
        let its = self.places.iter().find(|place| place.window.as_ref() == Some(window));
        &its.unwrap_or(&self.places[0]).screen
    }

    /// It has gone. Its place is for the next one: the X server tells every program of each monitor that comes or goes, so
    /// those there are stay for as long as there is any window.
    pub fn take_back(&mut self, window: &X11Surface) {
        let Some(place) = self.places.iter_mut().find(|place| place.window.as_ref() == Some(window)) else { return };
        place.window = None;
        is_at(window, 0);
        if self.places.iter().all(|place| place.window.is_none()) {
            for global in self.withdrawn.drain(..) {
                self.display.remove_global::<Host>(global);
            }
            for place in self.places.drain(1..) {
                self.display.disable_global::<Host>(place.global.clone());
                self.withdrawn.push(place.global);
            }
        }
    }

    /// How many there are.
    #[cfg(test)]
    pub fn count(&self) -> usize {
        self.places.len()
    }

    /// Have each screen be as its window is now. **A window that has just become full screen gets the corner of X's screen**,
    /// and who was there its place: a game takes its window to begin at 0, 0, and puts the pointer in the middle of it.
    pub fn fit(&mut self) {
        let has_just = |place: &Place| place.fills() && !place.full;
        if let Some(at) = self.places.iter().position(has_just).filter(|at| *at != 0) {
            let was = self.places[0].window.take();
            self.places[0].window = std::mem::replace(&mut self.places[at].window, was);
            for index in [0, at] {
                let Some(window) = &self.places[index].window else { continue };
                is_at(window, index);
                if let Err(e) = window.configure(Rectangle::new(Self::corner(index), window.geometry().size)) {
                    log::warn!("could not move an X11 window: {e}");
                }
            }
        }
        for place in &mut self.places {
            place.full = place.fills();
            let Some(window) = &place.window else { continue };
            let size = window.geometry().size;
            let size = if place.full { Size::from((size.w.max(1), size.h.max(1))) } else { screen_for([size]) };
            if sized(&place.screen, size) {
                log::debug!("an X11 window's screen, {}, is now {}x{}", place.screen.name(), size.w, size.h);
            }
        }
    }
}

/// An output, as large as a window is where nobody says how large. Its refresh is a placeholder.
pub fn a_screen(name: String, at: Point<i32, Logical>) -> Output {
    let of = PhysicalProperties { size: (0, 0).into(), subpixel: Subpixel::Unknown, make: "Spatiand".into(), model: "Remote".into() };
    let screen = Output::new(name, of);
    screen.change_current_state(None, Some(Transform::Normal), None, Some(at));
    sized(&screen, DEFAULT_WINDOW_SIZE.into());
    screen
}

/// A screen that these windows fit on. In steps, because the size is also the answer to "how big is the display", which Wine
/// hands to a game, and every program hears of each.
pub fn screen_for(windows: impl IntoIterator<Item = Size<i32, Logical>>) -> Size<i32, Physical> {
    const STEP: i32 = 256;
    let up = |n: i32| (n + STEP - 1) / STEP * STEP;
    let larger = |size: (i32, i32), window: Size<i32, Logical>| (size.0.max(up(window.w)), size.1.max(up(window.h)));
    windows.into_iter().fold(DEFAULT_WINDOW_SIZE, larger).into()
}

/// Have an output be of this size, and of no other that it had before: whether it was not.
pub fn sized(screen: &Output, size: Size<i32, Physical>) -> bool {
    let was = screen.current_mode();
    if was.is_some_and(|mode| mode.size == size) {
        return false;
    }
    let mode = Mode { size, refresh: was.map_or(60_000, |mode| mode.refresh) };
    screen.change_current_state(Some(mode), None, None, None);
    screen.set_preferred(mode);
    if let Some(was) = was {
        screen.delete_mode(was);
    }
    true
}

/// The corner of the place where a menu is: of its far end, as it hangs out of its window by less than its own size to the
/// left, or up.
pub fn under(menu: Rectangle<i32, Logical>) -> Option<Point<i32, Logical>> {
    let corner = |at: i32, size: i32| Some((at + size - 1).div_euclid(APART) * APART).filter(|corner| *corner >= 0);
    Some((corner(menu.loc.x, menu.size.w)?, corner(menu.loc.y, menu.size.h)?).into())
}

/// A menu as it is seen from the corner of its window, which is `window` on X's screen. One that is at another place
/// altogether is as it is seen from there: a program may take the corner of the screen for its window's.
pub fn seen_from(menu: Rectangle<i32, Logical>, window: Point<i32, Logical>) -> Rectangle<i32, Logical> {
    let at = menu.loc - window;
    let here = |at: i32, size: i32| -size < at && at < APART;
    let from = Some(window).filter(|_| here(at.x, menu.size.w) && here(at.y, menu.size.h)).or_else(|| under(menu));
    Rectangle::new(menu.loc - from.unwrap_or(window), menu.size)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, w: i32, h: i32) -> Rectangle<i32, Logical> {
        Rectangle::new((x, y).into(), (w, h).into())
    }

    #[test]
    fn a_menu_is_seen_from_its_windows_corner() {
        let (first, second) = (Places::corner(0), Places::corner(1));
        assert_eq!((first, second), ((0, 0).into(), (APART, 0).into()));
        assert_eq!(Places::corner(ROW + 2), (2 * APART, APART).into());
        // Of the first window, and of the second; and hanging out of it to the left and up.
        assert_eq!(seen_from(rect(100, 200, 150, 300), first), rect(100, 200, 150, 300));
        assert_eq!(seen_from(rect(APART + 100, 200, 150, 300), second), rect(100, 200, 150, 300));
        assert_eq!(seen_from(rect(APART - 20, -10, 150, 300), second), rect(-20, -10, 150, 300));
        assert_eq!(under(rect(APART - 20, -10, 150, 300)), Some(second));
        assert_eq!(under(rect(100, 200, 150, 300)), Some(first));
        // Of the second, by a program that takes its window for the one in the corner.
        assert_eq!(seen_from(rect(100, 200, 150, 300), second), rect(100, 200, 150, 300));
        // Parked out of sight.
        assert_eq!(seen_from(rect(-1000, -1000, 200, 200), first), rect(-1000, -1000, 200, 200));
        assert_eq!(seen_from(rect(-1000, -1000, 200, 200), second).loc.x, -1000 - APART);
        assert_eq!(under(rect(-1000, -1000, 200, 200)), None);
    }

    #[test]
    fn a_screen_holds_its_windows() {
        assert_eq!(screen_for([]), DEFAULT_WINDOW_SIZE.into());
        assert_eq!(screen_for([(640, 480).into()]), DEFAULT_WINDOW_SIZE.into());
        assert_eq!(screen_for([(1900, 400).into(), (300, 1100).into()]), (2048, 1280).into());
    }

    /// It has one size, and is told as having no other.
    #[test]
    fn a_screen_is_of_one_size() {
        let screen = a_screen("one".into(), (0, 0).into());
        assert!(!sized(&screen, DEFAULT_WINDOW_SIZE.into()), "it is already");
        assert!(sized(&screen, (640, 480).into()));
        assert_eq!(screen.modes().len(), 1);
        assert_eq!((screen.current_mode(), screen.current_mode()), (screen.preferred_mode(), screen.modes().first().copied()));
    }
}
