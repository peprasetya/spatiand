//! X11's menus, dropdowns and tooltips.
//!
//! To the X server each is a window of its own, marked "override-redirect": the window manager
//! is to leave it alone. A desktop shows it where it asks to be, over whatever is there. The
//! host streams windows one by one and has no desktop, so a menu is drawn into the picture of
//! the window it belongs to, and a press on it goes to it. Without this a JavaFX dropdown
//! opened and nothing was seen (SL Support Copilot's model list, 2026-11-30).
//!
//! Which window that is, X11 often does not say. Where it names one (`WM_TRANSIENT_FOR`) that
//! is the answer; otherwise it is the window of the same application that is at the menu's place on
//! X's screen ([`crate::places`]), or the one the pointer is in, or the one with the keyboard, or
//! the newest.

use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Logical, Rectangle};
use smithay::xwayland::X11Surface;
use spatiand_stream::WindowId;

use crate::state::{process_of_x11, Host};

/// One menu, and the window it is drawn in: none, until it is known which.
pub struct Menu {
    pub surface: X11Surface,
    pub owner: Option<WindowId>,
}

/// A window a menu could belong to.
struct Candidate<'a> {
    id: WindowId,
    app: &'a str,
}

/// The window a menu of `app` belongs to, where X11 named none. `windows` are the X11 windows
/// there are, oldest first; `likely` the ones that it most likely is, the likeliest first. An
/// application not recognised may own a menu of any of them.
fn choose(
    windows: &[Candidate],
    app: &str,
    likely: impl IntoIterator<Item = Option<WindowId>>,
) -> Option<WindowId> {
    let may = |c: &&Candidate| app == "unknown" || c.app == app;
    likely
        .into_iter()
        .flatten()
        .find(|id| windows.iter().filter(may).any(|c| c.id == *id))
        .or_else(|| windows.iter().filter(may).last().map(|c| c.id))
}

/// Where in its window's picture a menu is drawn, or `None` for one not to be shown.
///
/// Where the X server has it, as seen from the window's corner -- and moved inside the window where it would hang off it
/// and fits there. One that is larger than the window stays where it is and hangs past the edge, for a session that shows
/// it there (`beside`); for any other its beginning is shown. A press on it is told in the menu's own coordinates, so being
/// moved here does not move what is pressed.
fn place(
    menu: Rectangle<i32, Logical>,
    window: Rectangle<i32, Logical>,
    beside: bool,
) -> Option<Rectangle<i32, Logical>> {
    // Some toolkits keep windows of one pixel, or wholly off the screen, for their own use.
    if menu.size.w <= 1 || menu.size.h <= 1 {
        return None;
    }
    let at = crate::places::seen_from(menu, window.loc).loc;
    if at.x + menu.size.w <= 0 || at.y + menu.size.h <= 0 {
        return None;
    }
    let along = |at: i32, menu: i32, window: i32| if beside && menu > window { at } else { at.min(window - menu) }.max(0);
    Some(Rectangle::new((along(at.x, menu.size.w, window.size.w), along(at.y, menu.size.h, window.size.h)).into(), menu.size))
}

impl Host {
    /// A menu has appeared.
    pub fn adopt_x11_menu(&mut self, surface: X11Surface) {
        self.x11_menus.retain(|m| m.surface != surface);
        // The window X11 says it is for: a window, or a menu it is a submenu of.
        let named = surface.is_transient_for().and_then(|parent| {
            self.windows
                .iter()
                .find(|t| t.window.x11_surface().is_some_and(|x| x.window_id() == parent))
                .map(|t| t.id)
                .or_else(|| {
                    self.x11_menus
                        .iter()
                        .find(|m| m.surface.window_id() == parent)
                        .and_then(|m| m.owner)
                })
        });
        self.x11_menus.push(Menu { surface: surface.clone(), owner: None });
        if named.is_some() {
            return self.place_x11_menu(&surface, named);
        }
        self.when_known(process_of_x11(&surface), move |host, app| {
            let windows: Vec<Candidate> = host
                .windows
                .iter()
                .filter(|t| t.window.x11_surface().is_some())
                .map(|t| Candidate { id: t.id, app: &t.app })
                .collect();
            let place = crate::places::under(surface.geometry());
            let there = host.windows.iter().find(|t| t.window.x11_surface().is_some_and(|x11| Some(x11.geometry().loc) == place));
            let owner = choose(&windows, &app, [there.map(|t| t.id), host.pointer_window, host.session_focus]);
            host.place_x11_menu(&surface, owner);
        });
    }

    /// This menu is drawn in this window, if both are still there.
    fn place_x11_menu(&mut self, surface: &X11Surface, owner: Option<WindowId>) {
        let Some(index) = self.x11_menus.iter().position(|m| &m.surface == surface) else {
            return;
        };
        let Some(window) = owner else {
            log::debug!("an X11 menu {:?} with no window to draw it in", surface.title());
            self.x11_menus.remove(index);
            return;
        };
        log::debug!("an X11 menu on window {} at {:?}", window.0, surface.geometry());
        self.x11_menus[index].owner = owner;
        self.redraw(window);
    }

    pub fn forget_x11_menu(&mut self, surface: &X11Surface) {
        let Some(index) = self.x11_menus.iter().position(|m| &m.surface == surface) else {
            return;
        };
        if let Some(owner) = self.x11_menus.remove(index).owner {
            self.redraw(owner);
        }
    }

    pub fn x11_menu_moved(&mut self, surface: &X11Surface) {
        if let Some(owner) = self.x11_menus.iter().find(|m| &m.surface == surface).and_then(|m| m.owner) {
            self.redraw(owner);
        }
    }

    /// **It is known which surface an X11 window or menu is drawn into**, of which the X server tells on one connection
    /// and draws on another: what it drew there before this was nobody's, and it waits to be told when to draw again.
    pub fn x11_has_a_surface(&mut self, surface: &X11Surface) {
        match self.windows.iter().find(|t| t.window.x11_surface() == Some(surface)).map(|t| t.id) {
            Some(window) => self.redraw(window),
            None => self.x11_menu_moved(surface),
        }
    }

    /// The menus shown on a window, oldest first, each with its place in the window's picture.
    pub fn x11_menus_on(&self, window: WindowId) -> Vec<(WlSurface, Rectangle<i32, Logical>)> {
        let Some((rect, beside)) = self
            .windows
            .iter()
            .find(|t| t.id == window)
            .and_then(|t| Some((t.window.x11_surface()?.geometry(), self.hangs_past(t))))
        else {
            return Vec::new();
        };
        self.x11_menus
            .iter()
            .filter(|m| m.owner == Some(window))
            .filter_map(|m| Some((m.surface.wl_surface()?, place(m.surface.geometry(), rect, beside)?)))
            .collect()
    }

    /// The surface of the window a menu's surface is drawn in.
    pub fn x11_menu_owner(&self, surface: &WlSurface) -> Option<WlSurface> {
        let menu = self
            .x11_menus
            .iter()
            .find(|m| m.surface.wl_surface().as_ref() == Some(surface))?;
        let owner = self.windows.iter().find(|t| Some(t.id) == menu.owner)?;
        crate::state::surface_of(&owner.window)
    }

    /// Count a window as changed, so that its picture is sent again.
    fn redraw(&mut self, window: WindowId) {
        if let Some(tracked) = self.windows.iter_mut().find(|t| t.id == window) {
            tracked.commits += 1;
            tracked.last_commit = Some(std::time::Instant::now());
            tracked.asks = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, w: i32, h: i32) -> Rectangle<i32, Logical> {
        Rectangle::new((x, y).into(), (w, h).into())
    }

    #[test]
    fn a_menu_is_drawn_where_it_is_and_kept_inside_its_window() {
        let window = rect(0, 0, 1280, 800);
        for beside in [false, true] {
            assert_eq!(place(rect(100, 200, 150, 300), window, beside), Some(rect(100, 200, 150, 300)));
            // Hanging off the right and bottom, and off the top left.
            assert_eq!(place(rect(1200, 700, 150, 300), window, beside), Some(rect(1130, 500, 150, 300)));
            assert_eq!(place(rect(-20, -10, 150, 300), window, beside), Some(rect(0, 0, 150, 300)));
        }
    }

    /// **One that its window is too small for**: shown where it is, past the edge, to a session that shows that; its top to any other.
    #[test]
    fn a_menu_larger_than_its_window_hangs_past_the_edge() {
        let window = rect(0, 0, 600, 400);
        assert_eq!(place(rect(10, 50, 150, 620), window, true), Some(rect(10, 50, 150, 620)));
        assert_eq!(place(rect(10, 50, 150, 620), window, false), Some(rect(10, 0, 150, 620)));
        // Across and down apart: the one it fits in is kept to.
        assert_eq!(place(rect(500, 50, 150, 620), window, true), Some(rect(450, 50, 150, 620)));
        // Never before the corner, where no picture is.
        assert_eq!(place(rect(10, -30, 150, 620), window, true), Some(rect(10, 0, 150, 620)));
    }

    #[test]
    fn a_window_a_toolkit_parks_out_of_sight_is_not_shown() {
        let window = rect(0, 0, 1280, 800);
        for beside in [false, true] {
            assert_eq!(place(rect(10, 10, 1, 1), window, beside), None);
            assert_eq!(place(rect(-1000, -1000, 200, 200), window, beside), None);
        }
    }

    #[test]
    fn a_menu_goes_to_its_own_applications_window_in_use() {
        let windows = [
            Candidate { id: WindowId(1), app: "viewer" },
            Candidate { id: WindowId(2), app: "support" },
            Candidate { id: WindowId(3), app: "support" },
        ];
        let id = |n| Some(WindowId(n));
        assert_eq!(choose(&windows, "support", [id(2), id(3)]), id(2));
        // The likeliest is another application's window: the next.
        assert_eq!(choose(&windows, "support", [id(1), id(2)]), id(2));
        // None of them: the newest.
        assert_eq!(choose(&windows, "support", [id(1), None]), id(3));
        assert_eq!(choose(&windows, "unknown", [id(1), None]), id(1));
        assert_eq!(choose(&windows, "other", [id(1), id(2)]), None);
    }
}
