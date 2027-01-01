//! Turning touchpad contacts into pointer events, window drags, and clicks.
//!
//! This is where the 3D world meets ordinary 2D applications. A ray is cast from the eye
//! through wherever the thumb is on the pad, intersected with the window quads, and the hit's
//! surface coordinates are fed to `wl_pointer` — after which a Wayland client is having an
//! entirely normal day and has no idea it is floating in space.
//!
//! ## Which pad does what
//!
//! Both pads point. Two rays, two cursors, because the pads are physically two hands and
//! pretending otherwise makes the two-handed gestures unexplainable.
//!
//! | control | in a window | on a title bar | in the world |
//! |---|---|---|---|
//! | right pad | move the pointer | — | — |
//! | right pad click | left mouse button | grab and move the window | — |
//! | left pad | scroll | — | — |
//! | left pad click | right mouse button | change the window's distance | — |
//! | both pads moving | move and resize the focused window | | |
//! | A / B / X | left / right / middle button | — | — |
//!
//! The precedence is: **both thumbs moving beats one**. Resting a thumb on the left pad while
//! pointing with the right is common and must not be mistaken for a two-handed gesture, which
//! is why the gesture only takes over once there is actual correlated movement — the deadband
//! in `spatiand_input::gesture` is what makes that distinction possible.
//!
//! The face buttons duplicate the pad clicks deliberately: clicking a pad moves your thumb
//! slightly as you press, which is fine for a button and bad for a precise click. Holding the
//! thumb still and pressing A is the accurate way to click on something small.

use smithay::backend::input::{Axis, AxisSource};
use smithay::input::pointer::{
    AxisFrame, ButtonEvent, GesturePinchBeginEvent, GesturePinchEndEvent, GesturePinchUpdateEvent,
    MotionEvent, RelativeMotionEvent,
};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Logical, Point, SERIAL_COUNTER};
use smithay::wayland::pointer_constraints::with_pointer_constraint;

use spatiand_render::ray::{intersect_plane, Quad, Ray};
use spatiand_render::Hit;

use crate::scene::WindowQuad;
use crate::state::Spatiand;

// Declared here rather than beside `pointer` in each program's list of modules: this file is the
// Deck's, the Beam Pro's and the Mac's alike, and the rule goes wherever it does.
#[path = "press_hold.rs"]
pub mod press_hold;

/// Linux button codes, as `wl_pointer` expects them.
pub const BTN_LEFT: u32 = 0x110;
pub const BTN_RIGHT: u32 = 0x111;
pub const BTN_MIDDLE: u32 = 0x112;
/// A mouse's back and forward buttons, which browsers and file managers take as such.
pub const BTN_SIDE: u32 = 0x113;
pub const BTN_EXTRA: u32 = 0x114;

/// How tall the title bar is, as a fraction of the window's height.
///
/// Generous, and it has to be. This is a target hit with a head-anchored ray at 2.2 m, where
/// the whole window is only about 17° tall — so a desktop-proportioned bar works out at a
/// degree or so, which is roughly the tremor in holding your head still. 11% gives a little
/// over 2°, which is comfortably aimable. The test below is what caught 7.5% being too thin.
pub const TITLE_BAR_FRACTION: f64 = 0.11;

/// How thick the window's frame is, as a fraction of the content's height.
///
/// Sized by the same argument as the title bar, and for the same reason it had to be
/// generous. The frame used to be 0.012 m — about a third of a degree at 2.2 m — which is
/// fine for something whose only job is to make the window's edge visible against a dark sky,
/// and hopeless as a target. At 10% of the content's height it comes out near 1.8°, which is
/// a little under the bar and still comfortably aimable. `the_frame_is_a_reachable_target`
/// is what holds that.
pub const BORDER_FRACTION: f64 = 0.10;

/// How much of the bar's height the icon and the close button occupy.
///
/// Comfortably under the whole bar, so both sit *in* it with glass showing around them rather
/// than filling it edge to edge. At the bar's ~1.5° this leaves a target of about 1°, which is
/// the smallest thing on the window anyone is asked to hit — and the reason the close button is
/// at the end of the bar, where overshooting lands on the bar rather than on the surface.
const FURNITURE_FRACTION: f64 = 0.66;

/// The smallest the title bar may be, in radians as the buddy sees it.
///
/// The bar and everything on it are sized as a share of the *content's* height, which is
/// right for an ordinary window and falls apart for a short one. A client that turns itself
/// into a transport bar -- same width, a fifth of the height -- got a bar of 0.7 degrees with
/// a close button of half a degree in it, which is not a target, it is a dare.
///
/// So the share becomes a floor instead. 1.5 degrees is a little under what a default window
/// already gets (2.2), so nothing ordinary changes and only windows that had shrunk past
/// usefulness are affected. What grows is the chrome, not the content: the surface keeps
/// exactly the size the client asked for.
const MIN_BAR_RADIANS: f64 = 0.0262;

/// The smallest the frame may be, in radians. Same argument as the bar.
///
/// The frame is the resize target, so a short window losing its bar to unclickability was
/// losing its handles at the same time and for the same reason. 1.2 degrees, again under the
/// 1.8 a default window has.
const MIN_BORDER_RADIANS: f64 = 0.0209;

/// How much taller than its content a window's chrome may ever be.
///
/// A guard rather than a design: at some point a buffer is short enough that a floored bar and
/// two floored borders would dwarf it, and a window that is mostly frame is worse than one
/// with a small bar. Nothing real reaches this -- a transport bar lands at about 0.66.
const MAX_CHROME_OVERHEAD: f64 = 1.5;

/// How thick the frame of a pinned window is, as a fraction of the picture's height.
///
/// A hairline: the picture is in the corner of the view to be looked past, and a frame as thick
/// as an ordinary window's would be a third of what it shows. It is a *border*, not a target --
/// nothing about a pinned window is grabbed by its edge, because where it sits is a setting.
pub const PIP_BORDER_FRACTION: f64 = 0.035;

/// How big the buttons on a pinned window are, as a fraction of the picture's height.
///
/// They have no bar to sit in, so they float inside the top right corner of the picture and
/// show only while it is aimed at. Big enough to hit at a metre and a half, which is nearer
/// than the room's windows and so wants less -- and no bigger, because the row of them is a
/// share of the width of a small picture, and a fifth of its height made them over half.
const PIP_BUTTON_FRACTION: f64 = 0.17;

/// How far in from the picture's top and right edges the buttons float, as a fraction of its
/// height.
const PIP_BUTTON_INSET: f64 = 0.04;

/// How far apart two pieces of furniture sit, as a multiple of their own width.
///
/// A little over one, so they are neighbours with a gap rather than a single wide control.
/// Aiming at these is done down a ray from a couple of metres away, where two touching
/// buttons are one button.
const FURNITURE_SPACING: f64 = 1.25;

/// A row of a window's own menu, its edge, its icon and its words, against a bar button's side.
const MENU_ROW: f64 = 1.3;
const MENU_PAD: f64 = 0.36;
const MENU_ICON: f64 = 0.74;
const MENU_TEXT: f64 = 0.60;

/// A window's own menu on the window's plane. See [`Frame::menu_panel`].
#[derive(Debug, Clone, PartialEq)]
pub struct MenuPanel {
    pub panel: Box2,
    pub rows: Vec<MenuRow>,
}

/// One row: all of it (what is pressed, and lit under the cursor), its icon, and the place its
/// words start in -- as wide as the widest row's, a shorter label fills the left of it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MenuRow {
    pub whole: Box2,
    pub icon: Box2,
    pub label: Box2,
}

/// What a ray is on in a window's own menu, the window being `pixels` at `placement`: a row,
/// by its number; `None` on the panel between rows or off it. With where the ray meets the
/// window's plane, for the pointer's picture.
pub fn window_menu_at(ray: &Ray, pixels: (u32, u32), placement: &crate::window::Placement, rows: usize, widest: f64) -> (Option<usize>, Option<Hit>) {
    let Some(hit) = spatiand_render::ray::intersect_plane(ray, &quad_of(pixels, placement)) else {
        return (None, None);
    };
    let menu = Frame::of(pixels, placement).menu_panel(rows, widest);
    (menu.rows.iter().position(|row| row.whole.contains(hit.u, hit.v)), Some(hit))
}

/// The place in the room of a point of a window's quad -- bar and frame included -- given in
/// the quad's own fractions, which may run past 0..1: the reverse of what a ray's hit says.
pub fn frame_point(pixels: (u32, u32), placement: &crate::window::Placement, u: f64, v: f64) -> glam::DVec3 {
    let quad = quad_of(pixels, placement);
    let (y, z) = (-(u - 0.5) * quad.width, (0.5 - v) * quad.height);
    let local = match quad.bend {
        Some(bend) => crate::window::on_cylinder(bend.radius, y, z).0,
        None => glam::DVec3::new(0.0, y, z),
    };
    quad.centre + quad.orientation * local
}

/// How big the mark beside `⋯` is, against a button: smaller, so that it reads as a light on
/// the bar and not as a fourth control, and still a target (0.9 degrees on the smallest bar).
const MARK_FRACTION: f64 = 0.62;

/// How far along the bottom edge counts as a corner rather than a side, in border widths.
///
/// Two, so a corner is roughly a 3.6° square. Smaller and it is a target you hit by luck;
/// much larger and the bottom edge stops existing on a narrow window.
const CORNER_REACH: f64 = 2.0;

/// The smallest a window may be dragged, in degrees across.
///
/// Not zero, and not a pixel count. A window below about 8° is a few hundred pixels of
/// squinting, and one dragged to nothing cannot be grabbed again to undo it — the frame it
/// would be grabbed by has gone with it.
const MINIMUM_ANGLE_DEG: f64 = 8.0;

/// And the largest. 90° is already wider than either eye can see at once; past that a window
/// is simply hiding the world with no way to tell how much of it is left.
const MAXIMUM_ANGLE_DEG: f64 = 90.0;

/// Which edge of a window is being dragged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
    Bottom,
    BottomLeft,
    BottomRight,
}

/// What a point on a window's quad means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    /// The bar along the top. Grab to move.
    Title,
    /// The button at the right of the bar. Press to ask the window to close.
    Close,
    /// The `⋯` left of close: the window's own menu -- pin, hide, a picture, a recording, the
    /// device's screen. The bar has its sound, this and close, and nothing else to press
    /// (the owner, 2026-12-11): what is done to a window is a row of that menu.
    More,
    /// The lit mark left of `⋯`, there only while the window is in a state the menu put it in
    /// (pinned, on the screen, being recorded). Pressed, it ends that state.
    Mark,
    /// The speaker, left of those. Press to silence this window alone.
    ///
    /// Only ever reached when the window is actually making a sound: a button that is not
    /// drawn must not be pressable, or the bar has an invisible dead spot in it.
    Mute,
    /// The menu button, at the left of the bar: the application's own menus, as a list. Only
    /// on a window whose menus are not in it -- a Mac's, whose menu bar is on the Mac's screen.
    Menu,
    /// The client's own surface. Everything here is forwarded.
    Content,
    /// The frame. Grab to resize.
    Resize(Edge),
}

/// A box on a window's quad, in the quad's own 0..1 coordinates.
///
/// Expressed in quad fractions rather than in metres so that one definition serves both the
/// hit test, which has `(u, v)` from the ray, and the drawing, which has the quad's size. A
/// close button drawn from one set of numbers and aimed at from another is the specific bug
/// this shape exists to make impossible — and it is not a bug anyone finds by reading, only by
/// pressing a thing and having nothing happen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Box2 {
    pub u: f64,
    pub v: f64,
    pub half_u: f64,
    pub half_v: f64,
}

impl Box2 {
    pub fn contains(&self, u: f64, v: f64) -> bool {
        (u - self.u).abs() <= self.half_u && (v - self.v).abs() <= self.half_v
    }
}

/// A window's quad broken into its parts, in units of the content's height.
///
/// Proportional rather than metric, so the same numbers describe a window at any size or
/// distance and the whole thing is testable without a placement. Multiplying by the content
/// height gives metres, which is all [`quad_of`] does.
///
/// ```text
///   ┌─────────────────────────┐  ─┐ border
///   │        title bar        │   ├ bar
///   ├──┬───────────────────┬──┤  ─┘
///   │  │                   │  │
///   │  │      content      │  │   1.0
///   │  │                   │  │
///   ├──┴───────────────────┴──┤  ─┐ border
///   └─────────────────────────┘  ─┘
/// ```
#[derive(Debug, Clone, Copy)]
pub struct Frame {
    /// The content's width — which, in units of its own height, is its aspect ratio.
    pub content_width: f64,
    pub border: f64,
    pub bar: f64,
    /// A pinned window: no bar, a hairline frame, and buttons laid over the picture. Nothing
    /// about it can be dragged or resized, because where it is is a setting.
    pub overlay: bool,
    /// A pinned window in the lower half of the view: its menu hangs upwards ([`Self::menu_panel`]).
    pub low: bool,
}

impl Frame {
    /// The frame for a window of this shape, in this place.
    ///
    /// The placement is needed for the angular floors and nothing else: the fractions are
    /// still fractions, but a share of a short window's height can be too small to aim at, and
    /// how small "too small" is depends on how far away the window is. Everything else here
    /// stays proportional, which is what keeps one set of numbers serving both the drawing and
    /// the hit test.
    pub fn of(pixels: (u32, u32), placement: &crate::window::Placement) -> Self {
        let content_width = pixels.0 as f64 / pixels.1.max(1) as f64;
        if placement.pip {
            return Self {
                content_width,
                border: PIP_BORDER_FRACTION,
                bar: 0.0,
                overlay: true,
                // Below the eyes, in the head's own frame, which is the way it faces.
                low: (placement.orientation().inverse() * placement.position()).z < spatiand_render::StereoConfig::default().neck_up_m,
            };
        }
        let content_height = placement.width / content_width.max(0.01);
        // One radian of arc at this window's distance, in content-height units -- which is
        // what turns an angular floor into a fraction this struct can hold.
        let per_radian = if content_height > 1e-6 {
            placement.radius / content_height
        } else {
            0.0
        };
        // TITLE_BAR_FRACTION is a share of the bar-plus-content height, which is how the
        // drawing has always expressed it; here everything is relative to the content
        // alone, so it has to be rebased.
        let bar = (TITLE_BAR_FRACTION / (1.0 - TITLE_BAR_FRACTION))
            .max(MIN_BAR_RADIANS * per_radian)
            .min(MAX_CHROME_OVERHEAD * 0.6);
        let border = BORDER_FRACTION
            .max(MIN_BORDER_RADIANS * per_radian)
            .min(MAX_CHROME_OVERHEAD * 0.2);
        Self {
            content_width,
            border,
            bar,
            overlay: false,
            low: false,
        }
    }

    pub fn width(&self) -> f64 {
        self.content_width + self.border * 2.0
    }

    pub fn height(&self) -> f64 {
        1.0 + self.bar + self.border * 2.0
    }

    /// Where a place of the content -- fractions from its top left -- is in the quad: the
    /// reverse of [`Self::content_at`].
    pub fn quad_at(&self, x: f64, y: f64) -> (f64, f64) {
        ((x * self.content_width + self.border) / self.width(), (y + self.border + self.bar) / self.height())
    }

    /// Where a quad hit falls, in content coordinates — 0..1 inside, outside that beyond.
    fn content_at(&self, u: f64, v: f64) -> (f64, f64) {
        (
            (u * self.width() - self.border) / self.content_width.max(1e-6),
            v * self.height() - self.border - self.bar,
        )
    }

    /// Where the title bar's furniture sits, in quad fractions.
    ///
    /// Both are square, sized against the bar's height, and inset from the chrome's outer edge
    /// by the border — so they sit over the glass rather than over the surface, whatever the
    /// window's aspect ratio.
    fn furniture(&self, from_right: bool) -> Box2 {
        self.furniture_at(from_right, 0)
    }

    /// Furniture `slot` places in from one end of the bar, counting from zero.
    fn furniture_at(&self, from_right: bool, slot: usize) -> Box2 {
        let side = if self.overlay {
            PIP_BUTTON_FRACTION
        } else {
            self.bar * FURNITURE_FRACTION
        };
        let (w, h) = (self.width(), self.height());
        // The bar's centre is half a content-height above the quad's centre — the chrome
        // reaches further above the content than below it, so the two centres do not coincide.
        // A pinned window has no bar: its buttons sit inside the picture, just under its top.
        let v = if self.overlay {
            (self.border + PIP_BUTTON_INSET + side * 0.5) / h
        } else {
            0.5 - 0.5 / h
        };
        // Spaced by a little more than their own width, so two buttons read as two things
        // rather than as one wide one — which matters more here than on a desktop, because
        // they are aimed at down a ray from across the room.
        let step = side * FURNITURE_SPACING / w;
        let inset = if self.overlay {
            (self.border + PIP_BUTTON_INSET + side * 0.5) / w
        } else {
            (self.border + side * 0.5) / w
        } + step * slot as f64;
        Box2 {
            u: if from_right { 1.0 - inset } else { inset },
            v,
            half_u: side * 0.5 / w,
            half_v: side * 0.5 / h,
        }
    }

    /// The `⋯`, immediately left of the close button: the window's own menu.
    ///
    /// Next to close because the right end of the bar is where a hand already goes, and the
    /// further in of the two: overshooting the end of the bar lands on close, which asks
    /// politely, rather than the reverse.
    pub fn more(&self) -> Box2 {
        self.furniture_at(true, 1)
    }

    /// The mark, left of `⋯`: a smaller thing than a button, lit while the window is pinned, on
    /// the screen or being recorded, and not there otherwise.
    pub fn mark(&self) -> Box2 {
        let mut mark = self.furniture_at(true, 2);
        mark.half_u *= MARK_FRACTION;
        mark.half_v *= MARK_FRACTION;
        mark
    }

    /// The mute button, left of `⋯` -- and of the mark, on a window that has one lit.
    pub fn mute(&self, mark: bool) -> Box2 {
        self.furniture_at(true, if mark { 3 } else { 2 })
    }

    /// **The window's own menu, where it hangs**: a panel under the `⋯`, its right edge under
    /// the button's, moved left or right to stay within the window's width where it fits (a
    /// menu wider than a narrow window starts at its left edge and hangs past its right), and
    /// as far down as its rows need -- over the window's picture, and past its bottom edge on
    /// a window shorter than the menu. **Upwards from the button for a window pinned in the lower
    /// half of the view**: that is a small picture near the view's foot and goes with the head, so
    /// what hung past the view's edge could not be looked at, nor pointed at. One row for each of `rows`; `widest` is the widest
    /// label's width over its height. In the quad's own fractions, which run past 0..1 where
    /// the menu does: drawn from these (`Scene::draw_windows`) and pressed by them
    /// ([`window_menu_at`]).
    pub fn menu_panel(&self, rows: usize, widest: f64) -> MenuPanel {
        let more = self.more();
        let (w, h) = (self.width(), self.height());
        let side = more.half_v * 2.0 * h;
        let (row, pad, icon, text) = (side * MENU_ROW, side * MENU_PAD, side * MENU_ICON, side * MENU_TEXT);
        let width = pad + icon + pad + widest * text + pad * 1.5;
        let height = rows as f64 * row + pad;
        let right = (more.u + more.half_u) * w;
        let left = (right - width).min(w - self.border - width).max(self.border);
        let top = if self.low { (more.v - more.half_v) * h - pad * 0.5 - height } else { (more.v + more.half_v) * h + pad * 0.5 };
        let boxed = |x: f64, y: f64, bw: f64, bh: f64| Box2 { u: (x + bw * 0.5) / w, v: (y + bh * 0.5) / h, half_u: bw * 0.5 / w, half_v: bh * 0.5 / h };
        MenuPanel {
            panel: boxed(left, top, width, height),
            rows: (0..rows)
                .map(|i| {
                    let y = top + pad * 0.5 + i as f64 * row;
                    MenuRow {
                        whole: boxed(left + pad * 0.5, y, width - pad, row),
                        icon: boxed(left + pad, y + (row - icon) * 0.5, icon, icon),
                        label: boxed(left + pad + icon + pad, y + (row - text) * 0.5, widest * text, text),
                    }
                })
                .collect(),
        }
    }

    /// The application's icon, at the left of the bar. Decoration only — nothing to press.
    pub fn icon(&self) -> Box2 {
        self.furniture(false)
    }

    /// The menu button, where the icon would be: the top left, where a menu bar begins.
    pub fn menu(&self) -> Box2 {
        self.furniture(false)
    }

    /// The icon on a window that has a menu button: one place in from it.
    pub fn icon_beside_menu(&self) -> Box2 {
        self.furniture_at(false, 1)
    }

    /// The close button, at the right of the bar.
    ///
    /// There is no minimise and no maximise, and that is a statement rather than an omission:
    /// neither means anything in a room. A window that is in the way is moved or pushed
    /// further off, and one you are finished with is closed.
    pub fn close(&self) -> Box2 {
        self.furniture(true)
    }

    /// What the buddy is pointing at.
    ///
    /// `sounding` says whether this window has a mute button at all. A window that makes no
    /// sound has no speaker drawn on it, and passing that through here is what stops the bar
    /// having an invisible dead spot where the button would have been.
    pub fn zone(&self, u: f64, v: f64, sounding: bool) -> Zone {
        self.zone_marked(u, v, sounding, false)
    }

    /// [`Self::zone`] for a window whose mark is lit (`mark`): the mark is then a thing to
    /// press, and the speaker is one place further in.
    pub fn zone_marked(&self, u: f64, v: f64, sounding: bool, mark: bool) -> Zone {
        // The bar's buttons, the same on a bar and floating over a pinned picture.
        let button = if self.close().contains(u, v) {
            Some(Zone::Close)
        } else if self.more().contains(u, v) {
            Some(Zone::More)
        } else if mark && self.mark().contains(u, v) {
            Some(Zone::Mark)
        } else if sounding && self.mute(mark).contains(u, v) {
            Some(Zone::Mute)
        } else {
            None
        };
        if self.overlay {
            // Buttons, and otherwise the picture: no bar to grab, no edge to drag.
            return button.unwrap_or(Zone::Content);
        }
        let (x, y) = self.content_at(u, v);
        // Everything above the content is the bar, including the frame above it: a strip of
        // border one degree tall that behaves differently from the bar it touches would be
        // impossible to aim at and pointless if you could.
        if y < 0.0 {
            // Except the close button, which is inside the bar and has to be tested first or
            // it is simply a piece of the bar that happens to have a cross drawn on it.
            return button.unwrap_or(Zone::Title);
        }
        let left = x < 0.0;
        let right = x > 1.0;
        let bottom = y > 1.0;
        if !left && !right && !bottom {
            return Zone::Content;
        }
        // An L-shaped corner region wrapping the bottom of each side, as every 2D desktop
        // does it — the corner has to be reachable along both the side and the bottom, or it
        // is only ever found by accident.
        let reach_x = self.border * CORNER_REACH / self.content_width.max(1e-6);
        let reach_y = self.border * CORNER_REACH;
        let near_bottom = y > 1.0 - reach_y;
        let near_left = x < reach_x;
        let near_right = x > 1.0 - reach_x;
        Zone::Resize(match (left, right, bottom) {
            (true, _, _) if near_bottom => Edge::BottomLeft,
            (_, true, _) if near_bottom => Edge::BottomRight,
            (true, _, _) => Edge::Left,
            (_, true, _) => Edge::Right,
            (_, _, _) if near_left => Edge::BottomLeft,
            (_, _, _) if near_right => Edge::BottomRight,
            _ => Edge::Bottom,
        })
    }
}

/// What a resize drag has arrived at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Resized {
    pub placement: crate::window::Placement,
    pub pixels: (u32, u32),
}

/// Work out a window's new size and position, part-way through a resize drag.
///
/// `dx` and `dy` are how far the ray has travelled since the grab, in metres across and down
/// the window's own plane.
///
/// The opposite edge stays put, which is what makes this feel like resizing rather than
/// scaling: drag the right edge and the left one does not move. That is entirely a matter of
/// shifting the centre by half of whatever the size changed by, in the right direction.
///
/// Pixels follow the world size at a **constant density**, so the client is asked for more
/// buffer rather than a bigger picture of the same buffer. Text keeps its angular size and
/// more of it fits — which is the difference between resizing a window and zooming it, and
/// the thing the two-thumb gesture deliberately does not do.
pub fn resize(
    edge: Edge,
    start: &crate::window::Placement,
    start_pixels: (u32, u32),
    dx: f64,
    dy: f64,
) -> Resized {
    let aspect = start_pixels.0 as f64 / start_pixels.1.max(1) as f64;
    let start_height = start.width / aspect.max(0.01);
    // Pixels per metre, held fixed for the whole drag.
    let density = start_pixels.0 as f64 / start.width.max(1e-6);

    let (grow_x, grow_y) = match edge {
        Edge::Left => (-dx, 0.0),
        Edge::Right => (dx, 0.0),
        Edge::Bottom => (0.0, dy),
        Edge::BottomLeft => (-dx, dy),
        Edge::BottomRight => (dx, dy),
    };

    // Limits in metres, from angles at this radius, so a window pushed far away is still
    // allowed to be as big on screen as a near one.
    let limit = |degrees: f64| 2.0 * start.radius * (degrees.to_radians() / 2.0).tan();
    let (min_w, max_w) = (limit(MINIMUM_ANGLE_DEG), limit(MAXIMUM_ANGLE_DEG));
    let width = (start.width + grow_x).clamp(min_w, max_w);
    // The least height is the least width's, by the window's shape -- which for a window
    // narrower than about a fourteenth of its height is more than the most there may be, and
    // `clamp` does not survive limits the wrong way round: dragging the edge of a 60 by 900
    // strip ended the session. The most wins.
    let height = (start_height + grow_y).clamp((min_w / aspect.max(0.01)).min(max_w), max_w);

    // Clamping changes how much the window actually grew, and the centre has to follow *that*
    // rather than the drag — otherwise a window held at its minimum keeps sliding sideways.
    let moved_x = width - start.width;
    let moved_y = height - start_height;

    let (yaw, pitch) = opposite_kept(edge, start, moved_x, moved_y);

    Resized {
        placement: crate::window::Placement { yaw, pitch, radius: start.radius, width, ..*start },
        // Whole pairs of pixels (the bounds are even): a host makes every size it is asked even,
        // its encoder working in pairs, and answered three asks in four with a size of its own a
        // pixel less -- not the size asked on the way that its picture was, which the room keeps
        // the size last asked proposed through (`spatiand_stream::sizes`).
        pixels: (
            (width * density).round().clamp(160.0, 4096.0) as u32 & !1,
            (height * density).round().clamp(120.0, 4096.0) as u32 & !1,
        ),
    }
}

/// Where the middle of a window at `start` is once it has grown by this much, metres across and
/// up, with the edge opposite the one it is pulled by where it was: half the growth, towards the
/// edge pulled. `+u` is rightwards and `+v` downwards, and both are a negative rotation: yaw is
/// positive to the left, pitch positive upwards.
fn opposite_kept(edge: Edge, start: &crate::window::Placement, across: f64, up: f64) -> (f64, f64) {
    let right = match edge {
        Edge::Left | Edge::BottomLeft => -across * 0.5,
        Edge::Right | Edge::BottomRight => across * 0.5,
        Edge::Bottom => 0.0,
    };
    let down = match edge {
        Edge::Bottom | Edge::BottomLeft | Edge::BottomRight => up * 0.5,
        _ => 0.0,
    };
    (start.yaw - right / start.radius, crate::window::clamp_pitch(start.pitch - down / start.radius))
}

/// A window pulled by an edge, or that was a moment ago: see [`PointerState::hold_edge`].
#[derive(Debug, Clone)]
struct EdgeHeld {
    window: smithay::desktop::Window,
    edge: Edge,
    start: crate::window::Placement,
    /// How large it was in the room as it was taken hold of.
    from: (f64, f64),
    /// Since when it is let go of.
    let_go: Option<std::time::Instant>,
    /// [`crate::window::WindowLayout::times_put`] when it was last seen held.
    put: u64,
}

/// How long after an edge is let go of a size asked on the way may still come: the application's
/// next frame or two, a host's over a slow link, the Mac's own window, resized once at the end.
const EDGE_ANSWERED_WITHIN: std::time::Duration = std::time::Duration::from_secs(2);

/// What the buddy is doing with a window.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum Drag {
    /// Moving it around the sphere.
    ///
    /// The offsets are the angle between where the window was and where the ray was pointing
    /// at the moment it was grabbed. Without them the window snaps its *centre* to the ray,
    /// so grabbing the corner of a title bar throws the window sideways before you have moved
    /// at all — it should hang from the point you took hold of, like anything else.
    Move {
        window: smithay::desktop::Window,
        yaw_offset: f64,
        pitch_offset: f64,
    },
    /// Dragging an edge or a corner of the frame.
    Resize {
        window: smithay::desktop::Window,
        edge: Edge,
        /// The quad as it stood when the edge was grabbed.
        ///
        /// Measured against throughout, rather than against the window as it is now. The live
        /// quad moves and changes size as the drag proceeds, so measuring against it would
        /// feed the result back into its own input: the window would accelerate away from the
        /// pointer in whichever direction it was first nudged.
        start_quad: Quad,
        start_u: f64,
        start_v: f64,
        start_placement: crate::window::Placement,
        start_pixels: (u32, u32),
    },
    /// The assistant's figure, taken hold of to be put somewhere else. Where it is and where it
    /// goes are the figure's own (`crate::avatar::place::Grip`): this says only that the press
    /// is its, so that no window is told of the button, its motion or its letting go.
    Figure,
}

impl Drag {
    /// Where a resize drag has got to, given where the pointer is now.
    ///
    /// `None` for the other kinds of drag, and for a ray that has swung round behind the
    /// window's plane — at which point there is no sensible answer and holding the last size
    /// is better than jumping to a reflected one.
    pub fn resized(&self, ray: &Ray) -> Option<Resized> {
        let Drag::Resize {
            edge,
            start_quad,
            start_u,
            start_v,
            start_placement,
            start_pixels,
            ..
        } = self
        else {
            return None;
        };
        let now = intersect_plane(ray, start_quad)?;
        Some(resize(
            *edge,
            start_placement,
            *start_pixels,
            (now.u - start_u) * start_quad.width,
            (now.v - start_v) * start_quad.height,
        ))
    }
}

/// The room, for a pointer that passes every window by.
///
/// A surface that has become the room by drawing its own eye views has no quad to hit -- it is
/// everywhere at once -- but it is still an application with menus and a world to click in. So
/// a ray that meets no window lands on it: the ray's direction is taken back into the camera
/// the picture was drawn with and through that eye's field of view, the same arithmetic the
/// room is drawn with, so the pixel the buddy points at is the pixel that is clicked.
#[derive(Debug, Clone)]
pub struct Room {
    pub surface: WlSurface,
    /// The camera the picture was drawn with. Today, the head as it is now.
    pub frame: glam::DQuat,
    /// The left eye's field of view as `XrFovf`. The left eye's picture is the one a click is
    /// put into, because that is the half an application's own UI is laid out in.
    pub fov: [f32; 4],
    /// The left eye's part of the surface, `(u0, u1, v0, v1)`.
    pub rect: [f32; 4],
    /// The surface's size in its own pixels.
    pub size: (f64, f64),
}

impl Room {
    /// Where on the room's surface a ray lands, if it lands on the picture at all.
    pub fn point(&self, ray: &Ray) -> Option<Point<f64, Logical>> {
        room_point(self.frame, self.fov, self.rect, self.size, ray.direction)
            .map(|(x, y)| Point::from((x, y)))
    }
}

/// [`Room::point`]'s arithmetic, apart from the surface it is about, so it can be tested.
///
/// The inverse of `PROJECTION_FRAG`: a direction into the picture's camera, then its tangents
/// through the field of view, then into this eye's part of the surface.
fn room_point(
    frame: glam::DQuat,
    fov: [f32; 4],
    rect: [f32; 4],
    size: (f64, f64),
    direction: glam::DVec3,
) -> Option<(f64, f64)> {
    let dir = frame.inverse() * direction;
    if dir.x <= 1e-4 {
        return None;
    }
    let tan = |a: f32| (a as f64).tan();
    let (left, right, up, down) = (tan(fov[0]), tan(fov[1]), tan(fov[2]), tan(fov[3]));
    // Right is -Y and up is +Z in spatiand's frame.
    let tx = -dir.y / dir.x;
    let ty = dir.z / dir.x;
    let u = (tx - left) / (right - left);
    let v = (up - ty) / (up - down);
    if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
        return None;
    }
    let mix = |a: f32, b: f32, t: f64| a as f64 + (b as f64 - a as f64) * t;
    Some((mix(rect[0], rect[1], u) * size.0, mix(rect[2], rect[3], v) * size.1))
}

/// The room as the pointer should see it this frame, if a surface is drawing it.
pub fn room(state: &Spatiand, head: glam::DQuat, fov: [f32; 4]) -> Option<Room> {
    use smithay::backend::renderer::utils::with_renderer_surface_state;
    use smithay::wayland::seat::WaylandFocus;
    state.space.elements().find_map(|window| {
        let surface = window.wl_surface()?.into_owned();
        if !state.is_room(window, &surface) {
            return None;
        }
        let xr = crate::xr::state_of(&surface);
        let size = with_renderer_surface_state(&surface, |s| s.surface_size()).flatten()?;
        Some(Room {
            surface,
            frame: head,
            fov,
            rect: xr.eye_rect(true),
            size: (size.w as f64, size.h as f64),
        })
    })
}

/// The window that is the room, when an application has become it.
///
/// It has no quad for a ray to hit, so nothing that focuses "the window under the pointer" ever
/// finds it: a click on the room, or a pad with nothing else focused, has to ask for it here.
pub fn room_window(state: &Spatiand) -> Option<smithay::desktop::Window> {
    use smithay::wayland::seat::WaylandFocus;
    state
        .space
        .elements()
        .find(|window| {
            window
                .wl_surface()
                .is_some_and(|surface| state.is_room(window, &surface))
        })
        .cloned()
}

/// Everything the pointer layer remembers between frames.
#[derive(Debug, Default)]
pub struct PointerState {
    /// Whether the pointer is on a window's speaker button, where a scroll is its volume.
    pub over_speaker: bool,
    /// How far that has been scrolled since it was last taken, up being louder.
    pub volume_turn: f64,
    pub drag: Option<Drag>,
    /// The window whose bar the pointer was last moved onto, while it is on it: its title, or a
    /// button of it. A secondary press there is the room's ([`Self::bar_secondary`]).
    on_bar: Option<smithay::desktop::Window>,
    /// **A secondary press landed on this window's bar** -- the right button of a mouse, the
    /// left pad's click, a two-finger tap -- and the loop has not taken it yet: it opens the
    /// window's own menu, as its `⋯` does (`crate::window_menu`). The bar is the room's, so
    /// no application is told of the press.
    pub bar_secondary: Option<smithay::desktop::Window>,
    /// The window pulled by an edge, or just let go of. See [`Self::hold_edge`].
    edge_held: Option<EdgeHeld>,
    /// Buttons currently held, so a release is only sent for something that was pressed.
    held: Vec<u32>,
    /// What the first of them went down on, while any is held. See [`Self::held_by_room`].
    pressed_on: Option<WlSurface>,
    /// Which window the cursor was last over, to notice when it leaves.
    last_focus: Option<usize>,
    /// Where a controller layout's mouse is inside the focused window, surface pixels.
    mapped_cursor: Option<(f64, f64)>,
    /// The room, when an application is drawing it; set each frame. See [`Room`].
    room: Option<Room>,
    /// The ray that last moved the pointer, and how far along it the pointer landed: where
    /// something dragged between windows is drawn ([`crate::scene::Scene::draw_dragged`]).
    pub last_aim: Option<(Ray, Option<f64>)>,
    /// A pinch under way: the scale last sent, and whether it went out as the standard pinch
    /// (which has to be ended) rather than in Spatiand's own terms. See [`Self::pinch`].
    pinching: Option<(f64, bool)>,
    /// The pointer held where its button went down; see [`press_hold`].
    hold: press_hold::PressHold,
    /// The head's orientation, while what aims the pointer is a mouse: what tells the mouse's
    /// own movement from the head's it rides on. Said by the backend; see [`Self::aimed_by_mouse`].
    mouse_head: Option<glam::DQuat>,
    /// The ray last given to [`Self::motion`] and the one the pointer was held on instead, when
    /// they differ: where the room draws its pointer ([`Self::shown`]).
    steadied: Option<(Ray, Ray)>,
    /// The ray last given to [`Self::motion`].
    given: Option<Ray>,
    /// The pointer on an open menu (the settings, the launcher), which goes nowhere near
    /// [`Self::motion`]: only for where a press on it looks back to ([`Self::menu_ray`]).
    menu_hold: press_hold::PressHold,
    /// The buddy's steadiness; see [`Self::set_steadiness`].
    steadiness: spatiand_track::Steadiness,
    /// What applications were told of where the pointer is, a frame at a time over the last few
    /// hundred milliseconds: for a press that goes down where the pointer rested before pressing
    /// moved it ([`press_hold::PressHold::rested`]), which has to be said again before the button.
    told: std::collections::VecDeque<Told>,
    /// Whether what applications last heard of the pointer came from [`Self::motion`].
    told_last: bool,
    /// A menu of the room's own is open, and has the pointer: see [`Self::menu`].
    menu_open: bool,
    /// The ray the pointer was on a window by when the menu took it, to be put back by.
    before_menu: Option<Ray>,
}

/// One frame's motion as an application was told it. See [`PointerState::told`].
#[derive(Debug, Clone)]
struct Told {
    time_ms: u32,
    /// The direction it was shown in, as the hold gave it.
    direction: glam::DVec3,
    ray: Ray,
    distance: Option<f64>,
    focus: Option<WlSurface>,
    location: Point<f64, Logical>,
    /// Where in a window it was, for a layout's mouse, when not on a menu.
    mapped: Option<(f64, f64)>,
}

/// A ray plus what it currently hits.
pub struct Aim {
    pub ray: Ray,
    pub hit: Option<(usize, Hit)>,
    /// An open menu the ray landed on: which window owns it, which of its popups, and where.
    ///
    /// Separate from `hit` rather than folded into it because a popup is not part of its
    /// window's quad and must not be treated as one. A menu item is not a title bar, is not a
    /// resize edge, and must not start a drag — keeping it in its own field means every one of
    /// those tests below simply never sees it, instead of each having to remember to exclude it.
    pub popup: Option<(usize, usize, Hit)>,
    /// True when the hit landed in the window's title bar rather than its content.
    pub on_title: bool,
    /// Which part of the window the ray is over, if any.
    pub zone: Option<Zone>,
}

impl Aim {
    /// True while the ray is on an open menu.
    pub fn on_popup(&self) -> bool {
        self.popup.is_some()
    }

    /// **The window the pointer is on**, by its place in the frame's windows: the one whose menu
    /// the ray is on, and only without a menu the one whose quad it hit.
    ///
    /// These are two windows wherever a menu hangs past its own window's edge over another's:
    /// `hit` is the window *behind* the menu there. Every backend took `hit` for the window a
    /// press belongs to, so a press on that part of a menu gave the keyboard to the window
    /// behind it -- and an application whose window stops being the active one closes its
    /// menus, before the press's release can choose anything. "When outside the window, they
    /// are not clickable. When I click, it just close and not do the action" (the owner,
    /// 2026-12-11, of SpatiMesh's submenus). What a press focuses, what a pinch zooms and which
    /// window counts as pointed at all go by this.
    pub fn window(&self) -> Option<usize> {
        self.popup.map(|(window, _, _)| window).or(self.hit.map(|(window, _)| window))
    }

    /// Where the ray stops: on the menu it is on, else on the window it hit. For the pointer's
    /// own picture, which is drawn at this distance -- a pointer on the part of a menu past its
    /// window's edge was drawn on the window behind, or with nothing behind at a distance of its
    /// own, off the menu's plane to either eye.
    pub fn reach(&self) -> Option<Hit> {
        self.popup.map(|(_, _, hit)| hit).or(self.hit.map(|(_, hit)| hit))
    }
}

/// A button going down where `aim` is gives the keyboard to the window it is on
/// ([`Aim::window`]: a menu's own window, wherever the menu hangs), or -- on no window, and
/// unless `on_keyboard`, the press being on the room's own keyboard -- to the room application,
/// which has no quad to hit. Every room loop's press, after its motion and before its button.
pub fn focus_pressed(state: &mut Spatiand, aim: &Aim, windows: &[WindowQuad], on_keyboard: bool) {
    // Where the assistant pointed (`crate::assist::Mark`): pressed, it has shown what it was to.
    if let Some((quad, hit)) = aim.hit.as_ref().and_then(|(index, hit)| Some((windows.get(*index)?, hit))) {
        if let (Some(id), Some(place)) = (quad.id, surface_position(hit, quad.pixels, &quad.placement)) {
            let (w, h) = (quad.pixels.0.max(1) as f64, quad.pixels.1.max(1) as f64);
            crate::assist::mark_pressed(id, (place.x / w, place.y / h), w / h);
        }
    }
    match aim.window() {
        Some(index) => {
            if let Some(quad) = windows.get(index) {
                state.focus_window(&quad.window);
            }
        }
        None if !on_keyboard => {
            if let Some(room) = room_window(state) {
                state.focus_window(&room);
            }
        }
        None => {}
    }
}

/// Where the second button's press goes -- the left pad's, a phone's long press --, `right` and
/// `left` being where each thumb aims and `on_keys` where each is on the room's own keyboard: to
/// what the right one is on, or the left one where that is the only one. **Nowhere when that is on
/// the keyboard**, which is drawn over every window: between its keys and on its border this press
/// means nothing, and it used to open the menu of the window behind.
pub fn second_press<'a>(right: Option<&'a Aim>, left: Option<&'a Aim>, on_keys: &[Option<Hit>; 2]) -> Option<&'a Aim> {
    let (aim, on_keys) = match (right, left) {
        (Some(right), _) => (right, on_keys[0]),
        (None, left) => (left?, on_keys[1]),
    };
    on_keys.is_none().then_some(aim)
}

/// **The order windows are drawn in**, by their places in the list: the furthest first, so that the
/// nearest is on top, and of two at one distance the one later in the list, which is the one raised
/// last. Those pinned to the glass go last, whatever their distance: they are the buddy's view, not
/// the room's, and a window dragged in front of one in the room must not paint over it.
///
/// One order for the drawing (`Scene::draw_windows`) and for the pointer ([`aim`]), or a press lands
/// on another window than the one seen under the pointer.
pub fn drawn_order<'a>(placements: impl Iterator<Item = &'a crate::window::Placement>) -> Vec<usize> {
    let mut order: Vec<(usize, &crate::window::Placement)> = placements.enumerate().collect();
    order.sort_by(|(_, a), (_, b)| a.pip.cmp(&b.pip).then(b.radius.total_cmp(&a.radius)));
    order.into_iter().map(|(index, _)| index).collect()
}

/// Cast a ray and work out what it means.
pub fn aim(ray: Ray, windows: &[WindowQuad]) -> Aim {
    // **What is drawn on top there**, asked in the order the windows are drawn, last first
    // ([`drawn_order`]): of two windows on the ray, not the one the ray meets first. The two are
    // the same for windows at distances of their own, and part company where the press then went to
    // a window behind the one seen: a window pinned to the glass is drawn over every other, however
    // near one was brought, and two at one distance are met at one distance, a rounding apart.
    //
    // Menus are tested with their window, before its quad, and win outright.
    //
    // They need their own quads because a popup routinely hangs off the edge of the window
    // that opened it — a context menu near the bottom of a page, a dropdown wider than the
    // control it belongs to — and those parts are outside the window's quad entirely. Testing
    // only the window would leave the overhanging half of every menu visible and dead.
    //
    // The last of a window's is drawn over the others -- a submenu over its menu, a menu over the
    // page inside the window (`crate::embed`) -- and is asked first: by distance they cannot be told
    // apart, all being tested in the window's own plane, and the press on a menu went to the page
    // under it.
    //
    // Not through another window in front of it: a menu is there for a moment, but a subsurface
    // for as long as its window likes, and a browser behind this window would otherwise take the
    // clicks that land on its status bubble.
    let mut hit: Option<(usize, Hit)> = None;
    let mut popup: Option<(usize, usize, Hit)> = None;
    for w in drawn_order(windows.iter().map(|w| &w.placement)).into_iter().rev() {
        let window = &windows[w];
        if popup.is_none() {
            popup = window.popups.iter().enumerate().rev().find_map(|(p, quad)| {
                let h = spatiand_render::ray::intersect_quad(
                    &ray,
                    &popup_quad(window.pixels, &window.placement, quad.offset, quad.pixels),
                )?;
                // Only where it takes the pointer: past that, what is behind it does.
                let takes = quad.input.as_ref().is_none_or(|region| {
                    region.contains(((h.u * quad.pixels.0 as f64) as i32, (h.v * quad.pixels.1 as f64) as i32))
                });
                takes.then_some((w, p, h))
            });
        }
        if let Some(h) = spatiand_render::ray::intersect_quad(&ray, &quad_of(window.pixels, &window.placement)) {
            hit = Some((w, h));
            break;
        }
    }

    // The bar and the frame occupy the edges of the same quad rather than quads of their own:
    // a second quad would need its own intersection test and could disagree with the first
    // about which window is in front.
    let zone = match popup {
        // A menu covers whatever chrome is behind it. Reporting the zone underneath would let
        // a click on the top row of a menu grab the title bar it happens to be sitting over.
        Some(_) => Some(Zone::Content),
        None => hit.and_then(|(index, h)| {
            let window = windows.get(index)?;
            let frame = Frame::of(window.pixels, &window.placement);
            let zone = frame.zone_marked(h.u, h.v, window.sound.is_some(), window.mark.is_some());
            // The menu button is a piece of the bar on the windows that have one.
            Some(if window.has_menu && zone == Zone::Title && frame.menu().contains(h.u, h.v) { Zone::Menu } else { zone })
        }),
    };
    Aim {
        ray,
        hit,
        popup,
        on_title: zone == Some(Zone::Title),
        zone,
    }
}

/// Give a surface the pointer lock or confinement it has asked for, now that the pointer is on
/// it at `at`.
///
/// A constraint is given when it is made only if the pointer is on its surface at that moment
/// (`PointerConstraintsHandler::new_constraint`), and smithay takes it back whenever the pointer
/// leaves (`PointerTarget::leave` for a surface) and never gives it again itself -- "this is not
/// sent automatically", its `activate` says. So a game that asked for its lock before the
/// pointer was on its window, or whose window the pointer left for a moment, kept a lock that
/// was never `locked` for as long as it lived: its camera turned by a cursor that stopped at the
/// window's edge. Given here, each time the pointer is moved onto or within the surface, as the
/// protocol says of a lasting lock: it "may again reactivate" when the pointer comes back.
fn grant_constraint(
    pointer: &smithay::input::pointer::PointerHandle<Spatiand>,
    surface: &WlSurface,
    at: Point<f64, Logical>,
) {
    if pointer.current_focus().as_ref() != Some(surface) {
        return;
    }
    with_pointer_constraint(surface, pointer, |constraint| {
        let Some(constraint) = constraint else { return };
        // Only inside the part of the surface it was asked for, where it named one.
        let inside = constraint.region().is_none_or(|region| region.contains(at.to_i32_round()));
        if !constraint.is_active() && inside {
            constraint.activate();
        }
    });
}

/// The quad an open popup occupies, on its parent window's plane.
///
/// Takes plain geometry rather than the `WindowQuad` so it can be tested without a compositor,
/// and mirrors the arithmetic in `Scene::draw_windows` exactly — these two must agree, or a
/// menu is drawn in one place and pressed in another.
///
/// The forward lift the drawing applies is deliberately *not* included: it is a millimetre, it
/// exists only to keep two coplanar quads from fighting over pixels, and folding it in here
/// would couple the hit test to a rendering detail for no measurable change in where the ray
/// lands.
pub fn popup_quad(
    pixels: (u32, u32),
    placement: &crate::window::Placement,
    offset: (i32, i32),
    popup_pixels: (u32, u32),
) -> Quad {
    let aspect = pixels.0 as f64 / pixels.1.max(1) as f64;
    let content_width = placement.width;
    let content_height = content_width / aspect.max(0.01);
    let (w, h) = (pixels.0.max(1) as f64, pixels.1.max(1) as f64);
    // Centre of the popup as a fraction across the parent's surface. `v` runs down from the
    // top while the world's z runs up, which is where the sign comes from.
    let u = (offset.0 as f64 + popup_pixels.0 as f64 * 0.5) / w;
    let v = (offset.1 as f64 + popup_pixels.1 as f64 * 0.5) / h;
    let orientation = placement.orientation();
    let local = glam::DVec3::new(0.0, -(u - 0.5) * content_width, (0.5 - v) * content_height);
    Quad {
        centre: placement.position() + orientation * local,
        orientation,
        width: popup_pixels.0 as f64 * content_width / w,
        height: popup_pixels.1 as f64 * content_height / h,
        // Across the window by `local.y`, on the same cylinder as the window itself -- none for
        // a window pinned to the glass, which is flat.
        bend: placement.bend_radius().map(|radius| spatiand_render::Bend {
            radius,
            offset: local.y,
        }),
    }
}

/// The quad a window occupies, including its title bar.
///
/// Takes the geometry rather than the whole [`WindowQuad`] so it can be tested: a `WindowQuad`
/// carries a live Wayland window, which cannot be conjured up without a compositor.
pub fn quad_of(pixels: (u32, u32), placement: &crate::window::Placement) -> Quad {
    let frame = Frame::of(pixels, placement);
    let aspect = pixels.0 as f64 / pixels.1.max(1) as f64;
    let content_height = placement.width / aspect.max(0.01);
    Quad {
        centre: centre_of(pixels, placement),
        orientation: placement.orientation(),
        // The bar sits above the content and the frame surrounds it, so the quad the ray hits
        // is bigger than the surface on every side. A quad the size of the content alone
        // leaves the chrome visible and unclickable, which is how the title bar behaved
        // before it was included here.
        width: content_height * frame.width(),
        height: content_height * frame.height(),
        // Curved round the buddy by the window's own distance: see `Bend`. Drawn the same way
        // in `Scene::draw_windows`, which is what keeps the pointer on what it is aimed at. Not
        // for a window pinned to the glass, which is flat.
        bend: placement.bend_radius().map(|radius| spatiand_render::Bend {
            radius,
            offset: 0.0,
        }),
    }
}

/// The centre of the whole quad, which is not the centre of the content.
///
/// The bar hangs above the content, so the chrome is taller upwards than downwards and its
/// midpoint sits above the surface's. Missing this offsets every hit by half a title bar —
/// about a degree — which is small enough to look like poor aim rather than a bug.
fn centre_of(pixels: (u32, u32), placement: &crate::window::Placement) -> glam::DVec3 {
    let frame = Frame::of(pixels, placement);
    let aspect = pixels.0 as f64 / pixels.1.max(1) as f64;
    let content_height = placement.width / aspect.max(0.01);
    let up = placement.orientation() * glam::DVec3::Z;
    placement.position() + up * (content_height * frame.bar * 0.5)
}

/// Surface coordinates for a hit, in the client's own pixels.
///
/// Returns `None` for a hit on the title bar: that is Spatiand's chrome, and forwarding it as
/// a pointer position would put the cursor above the top edge of the surface.
pub fn surface_position(
    hit: &Hit,
    pixels: (u32, u32),
    placement: &crate::window::Placement,
) -> Option<Point<f64, Logical>> {
    let frame = Frame::of(pixels, placement);
    // Whether there is a speaker on the bar cannot change whether this is the client's
    // surface: both answers are chrome, and chrome is not forwarded.
    if frame.zone(hit.u, hit.v, false) != Zone::Content {
        return None;
    }
    let (x, y) = frame.content_at(hit.u, hit.v);
    Some(Point::from((x * pixels.0 as f64, y * pixels.1 as f64)))
}

/// Where a ray is in a window's own surface, carried past its edges: the window's quad taken as
/// its whole plane (its cylinder, for a window bent round the buddy), so that the place runs
/// below zero and beyond the surface's size once the ray has left it. `None` only where the ray
/// never meets that plane -- running along it, or pointing away. For a press held while the ray
/// goes on elsewhere: see [`PointerState::motion`].
pub fn surface_position_past_edges(
    ray: &Ray,
    pixels: (u32, u32),
    placement: &crate::window::Placement,
    origin: (i32, i32),
) -> Option<Point<f64, Logical>> {
    let hit = spatiand_render::ray::intersect_plane(ray, &quad_of(pixels, placement))?;
    let (x, y) = Frame::of(pixels, placement).content_at(hit.u, hit.v);
    Some(Point::from((x * pixels.0 as f64 + origin.0 as f64, y * pixels.1 as f64 + origin.1 as f64)))
}

/// The same for an open menu, in the menu's own surface.
fn popup_position_past_edges(
    ray: &Ray,
    pixels: (u32, u32),
    placement: &crate::window::Placement,
    offset: (i32, i32),
    popup_pixels: (u32, u32),
    within: (i32, i32),
) -> Option<Point<f64, Logical>> {
    let hit = spatiand_render::ray::intersect_plane(ray, &popup_quad(pixels, placement, offset, popup_pixels))?;
    Some(Point::from((hit.u * popup_pixels.0 as f64 + within.0 as f64, hit.v * popup_pixels.1 as f64 + within.1 as f64)))
}

/// What a held button makes of where the pointer is told: see [`PointerState::motion`].
enum Held {
    /// No button held on a window or one of its menus -- or one held on the room, or something
    /// being dragged and dropped: the pointer is told where the ray is, as always.
    No,
    /// Held on a window whose plane the ray no longer meets: nothing new to tell it.
    Lost,
    /// Held on a window: this is the place in its own surface, wherever the ray has gone.
    At(Point<f64, Logical>),
}

impl PointerState {
    /// Where the pointer is in the window (or menu) a held button went down on, past its edges:
    /// see [`PointerState::motion`].
    fn held_place(&self, ray: &Ray, windows: &[WindowQuad], dragging: bool, in_room: bool) -> Held {
        if self.held.is_empty() || in_room || dragging {
            return Held::No;
        }
        let Some(pressed) = self.pressed_on.as_ref() else { return Held::No };
        for window in windows {
            if window.surface == *pressed {
                return surface_position_past_edges(ray, window.pixels, &window.placement, window.origin)
                    .map_or(Held::Lost, Held::At);
            }
            if let Some(popup) = window.popups.iter().find(|popup| popup.surface == *pressed) {
                return popup_position_past_edges(ray, window.pixels, &window.placement, popup.offset, popup.pixels, popup.within)
                    .map_or(Held::Lost, Held::At);
            }
        }
        Held::No
    }

    /// Where the room is this frame; see [`Room`]. Set every frame, so a room given up stops
    /// taking the pointer the moment it is given up.
    pub fn set_room(&mut self, room: Option<Room>) {
        self.room = room;
    }

    /// Whether a ray that met no window lands on a room that draws its own pointer, so the
    /// compositor should draw none. Its reticle would be at the room's depth, which for a
    /// world with a table in front of a mountain is the wrong depth nearly everywhere.
    pub fn room_draws_cursor(&self, ray: &Ray) -> bool {
        self.room.as_ref().is_some_and(|room| {
            crate::xr::state_of(&room.surface).cursor_drawn && room.point(ray).is_some()
        })
    }

    /// How far a pointer is held where its button went down, in degrees: the buddy's own
    /// setting (`prefs.toml`) in place of [`press_hold::HOLD_DEGREES`] and
    /// [`press_hold::MOUSE_HOLD_DEGREES`].
    pub fn set_hold(&mut self, degrees: f64, mouse_degrees: f64) {
        let mut hold = press_hold::PressHold::new(degrees, mouse_degrees);
        hold.set_steadiness(self.steadiness);
        self.hold = hold;
    }

    /// The buddy's steadiness, which says how far back a press looks for where the pointer
    /// rested before pressing moved it (`press_hold`). The room's view is held by the same.
    pub fn set_steadiness(&mut self, level: spatiand_track::Steadiness) {
        self.steadiness = level;
        self.hold.set_steadiness(level);
        self.menu_hold.set_steadiness(level);
    }

    /// The pointer on an open menu this frame, aimed along `ray`, and the ray to choose by: on a
    /// press (`pressed`, the frame the button went down), where it rested before pressing moved
    /// it, as a press on a window does (`press_hold`); else `ray` itself. It is never held: the
    /// highlight follows the thumb as it did.
    pub fn menu_ray(&mut self, ray: Ray, pressed: bool, time_ms: u32) -> Ray {
        self.menu_hold.aim(ray.direction, None, time_ms);
        match self.menu_hold.put_back(time_ms).filter(|_| pressed) {
            Some(direction) => Ray { origin: ray.origin, direction },
            None => ray,
        }
    }

    /// Whether what aims the pointer this frame is a mouse or a trackpad, and if so the head it
    /// is cast through. A hand on a mouse that moves it means to, so a held pointer is let go
    /// after much less of the mouse's own travel than of the head's; see [`press_hold`].
    pub fn aimed_by_mouse(&mut self, head: Option<glam::DQuat>) {
        self.mouse_head = head;
    }

    /// What a press at `time_ms` is on, for the room's own targets (a settings row, a title-bar
    /// button, a key, a card) as for an application's: `aim` aimed again along the ray the
    /// pointer rested on before pressing moved it, or held on, if either -- see [`press_hold`].
    /// Called after this frame's [`Self::motion`] with the same aim; else `aim` as it is.
    pub fn pressed_aim(&self, aim: Aim, windows: &[WindowQuad], time_ms: u32) -> Aim {
        if self.given != Some(aim.ray) {
            // Not what the pointer was aimed with this frame: nothing to look back on.
            return aim;
        }
        let ray = match self.hold.put_back(time_ms) {
            Some(direction) => Ray { origin: aim.ray.origin, direction },
            None => self.shown(&aim.ray),
        };
        if ray == aim.ray {
            aim
        } else {
            self::aim(ray, windows)
        }
    }

    /// Where the room is to draw the pointer aimed along `ray`: on the ray the pointer was held
    /// on, if that is the ray applications were last told of, so that what is seen is what a
    /// click will land on.
    pub fn shown(&self, ray: &Ray) -> Ray {
        match self.steadied {
            Some((given, held)) if given == *ray => held,
            _ => *ray,
        }
    }

    /// **A button that went down in the room keeps the pointer in the room**, wherever it is
    /// taken until the last button is let go. The owner, 2026-11-26, turning SpatiWorld's
    /// camera by a drag: "if the pointer pressed in the room app, no matter where the pointer...
    /// it should owned by the room app... when the pointer reach a window... then the panning in
    /// room app jumping randomly". A held button keeps the surface it went down on, but the
    /// place told was the place in whatever window the ray had come to, counted from that
    /// window's corner: a place in another surface altogether. While this holds nothing of a
    /// window is aimed at -- not its content, its bar or its menus -- and the place is the
    /// room's. A backend aims at no window meanwhile either, so that the room's own furniture
    /// keeps out of it.
    pub fn held_by_room(&self) -> bool {
        !self.held.is_empty()
            && match (&self.pressed_on, &self.room) {
                (Some(surface), Some(room)) => *surface == room.surface,
                _ => false,
            }
    }

    /// Whether windows hear the pointer at all: not while a menu of the room's own is open.
    /// See [`Self::menu`].
    pub fn windows_hear(&self) -> bool {
        !self.menu_open
    }

    /// Say whether a menu of the room's own is open (the settings and their cards, the
    /// launcher, the list of windows, an application's menus as a list): once a frame, by every
    /// room loop, before anything of the pointer's is sent.
    ///
    /// **An open menu is modal: no window hears the pointer while it is up.** When it opens,
    /// every button is let go and the pointer *leaves* the window it was on; until it closes
    /// nothing said here of the pointer -- [`Self::motion`], [`Self::button`], [`Self::scroll`],
    /// [`Self::pinch`], [`Self::nudge`] -- reaches a window; when it closes the pointer is back on
    /// what the ray it was aimed by is on then (so a scroll after the menu still goes where it
    /// went before it, without the hand having to move first).
    ///
    /// It used only to stop being moved. The window behind kept the pointer -- its hover, its
    /// highlighted row -- and on the Mac that was more than a blemish: the app asks whether the
    /// pointer is in one of the Mac's own windows (it is told `enter`, motion and `leave` like
    /// any client) to decide whose a two-finger scroll is, and makes the scroll the
    /// *application's* there, as a real trackpad event to the Mac, never coming to the room at
    /// all. So with the launcher opened while the pointer was on a Mac window, the scroll moved
    /// that window's page and not the menu -- and with the pointer on one of Spatiand's own
    /// applications or on nothing, it turned the menu: "Sometimes, not always, I cannot scroll
    /// the application menu ... I see the application in the background scrolling" (the owner,
    /// 2026-12-03). Left, the Mac window says so to the app, and the scroll is the room's.
    ///
    /// `windows` are this frame's, for what the ray is on when the menu closes.
    pub fn menu(&mut self, state: &mut Spatiand, open: bool, windows: &[WindowQuad], time_ms: u32) {
        if open == self.menu_open {
            return;
        }
        if open {
            self.release_all(state, time_ms);
            self.pinch_end(state, time_ms);
            let on = state.seat.get_pointer().and_then(|p| p.current_focus());
            // Only a pointer a ray put there is put back by one: a layout's mouse
            // ([`Self::nudge`]) gives itself its window again at its next movement.
            self.before_menu = on.as_ref().and(self.given).filter(|_| self.told_last);
            self.withdraw(state, time_ms);
            self.menu_open = true;
            log::debug!(
                "a menu has the pointer: it left {}",
                if on.is_some() { "the window it was on" } else { "nothing, being on no window" }
            );
        } else {
            self.menu_open = false;
            if let Some(ray) = self.before_menu.take() {
                let aim = self::aim(ray, windows);
                self.motion(state, &aim, windows, time_ms);
            }
            log::debug!("the menu has closed: windows hear the pointer again");
        }
    }

    /// Send motion for wherever the pointer is now.
    pub fn motion(
        &mut self,
        state: &mut Spatiand,
        aim: &Aim,
        windows: &[WindowQuad],
        time_ms: u32,
    ) {
        if self.menu_open {
            return;
        }
        let Some(pointer) = state.seat.get_pointer() else {
            return;
        };
        // **Held where its button went down**, and for the next click of several: every
        // pointer there is comes through here, so this is the one place for it. The held ray is
        // aimed afresh, so what it is on -- the window, the menu, the place in it -- is all the
        // held ray's. See `press_hold`.
        let hand = self.mouse_head.map(|head| head.inverse() * aim.ray.direction);
        let direction = self.hold.aim(aim.ray.direction, hand, time_ms);
        self.given = Some(aim.ray);
        let held;
        let aim = if direction != aim.ray.direction {
            let ray = Ray { origin: aim.ray.origin, direction };
            self.steadied = Some((aim.ray, ray));
            held = self::aim(ray, windows);
            &held
        } else {
            self.steadied = None;
            aim
        };
        // On a window's bar, and whose: see `bar_secondary`.
        self.on_bar = match (aim.zone, aim.hit) {
            (Some(Zone::Title | Zone::More | Zone::Mark | Zone::Mute | Zone::Menu), Some((index, _))) => windows.get(index).map(|quad| quad.window.clone()),
            _ => None,
        };
        // Held by the room: past every window, whatever the ray is on. See `held_by_room`.
        let in_room = self.held_by_room();
        let past;
        let aim = if in_room {
            past = self::aim(aim.ray, &[]);
            &past
        } else {
            aim
        };
        // The second element of `focus` is the surface's ORIGIN in the same space as
        // `event.location`, not the position within it -- smithay delivers `location - origin`
        // to the client. Passing the surface-local position for both made every one of those
        // subtractions zero, so every client saw the pointer pinned to its top-left corner
        // for ever. Motion looked like it was working; nothing was ever under the cursor.
        //
        // Our "global" space is one surface at a time, so the origin is simply zero.
        // A menu takes the pointer whenever the ray is on one, and its coordinates are its
        // own: a client positions a popup itself and expects events in the popup's surface,
        // not in the window's. Sending window-local coordinates to a menu would highlight the
        // wrong row -- or, where the menu overhangs the window, no row at all.
        let on_popup = aim.popup.and_then(|(w, p, hit)| {
            let popup = windows.get(w)?.popups.get(p)?;
            // (From where the quad starts in its surface: a part of the window's own surface
            // shown beside it is told the surface's coordinates, as the window is.)
            let position = Point::from((
                hit.u * popup.pixels.0 as f64 + popup.within.0 as f64,
                hit.v * popup.pixels.1 as f64 + popup.within.1 as f64,
            ));
            Some((popup.surface.clone(), position))
        });

        let focus = match on_popup.clone() {
            Some((surface, _)) => Some((surface, Point::from((0.0, 0.0)))),
            None => aim.hit.and_then(|(index, hit)| {
                let window = windows.get(index)?;
                let _ = surface_position(&hit, window.pixels, &window.placement)?;
                // Straight off the quad, rather than looked up by position -- see the note on
                // WindowQuad::window for why an index cannot be trusted between frames.
                Some((window.surface.clone(), Point::from((0.0, 0.0))))
            }),
        };
        let local = match on_popup {
            Some((_, position)) => Some(position),
            None => aim
                .hit
                .and_then(|(index, hit)| {
                    let window = windows.get(index)?;
                    // In the window, and the client counts from its surface: where it drew more
                    // than its window (a shadow), the window starts that far in.
                    let at = surface_position(&hit, window.pixels, &window.placement)?;
                    Some(Point::from((at.x + window.origin.0 as f64, at.y + window.origin.1 as f64)))
                }),
        };
        // **Past every window and every menu, the room.** Only when the ray touched nothing
        // else at all: a hit on a window's own chrome leaves `local` empty too, and that must
        // stay a hit on the window, not fall through into the world behind it.
        let (focus, local) = match (focus, local, aim.hit) {
            (None, None, None) => match self.room.as_ref().and_then(|room| {
                room.point(&aim.ray).map(|point| (room.surface.clone(), point))
            }) {
                Some((surface, point)) => (Some((surface, Point::from((0.0, 0.0)))), Some(point)),
                None => (None, None),
            },
            (focus, local, _) => (focus, local),
        };
        if in_room && focus.is_none() {
            // Aimed past the edge of the room's picture with its button held: there is no place
            // to tell, and "nowhere" told to a held pointer is its surface's corner.
            return;
        }
        // **A button held on a window keeps the pointer in that window's own plane**, past its
        // edges, as a desktop's does: what the window hears while it is held is the place in
        // its own surface, below zero or beyond its size once the ray has left it -- never the
        // place in whatever other window the ray has come to, counted from that window's corner
        // (smithay's click grab sends the pressed window every motion, wherever it is aimed),
        // and never its own corner when the ray is on nothing. That was a text selection
        // carried past a window's edge jumping about, and a tab torn off one window and let go
        // over another's bar taken for a tab moved along its own bar: "I can't drag the tab to
        // make new window (and move to another window)" (the owner, 2026-12-03). As the room's
        // own press is kept the room's (`held_by_room`). Not while something is being dragged
        // and dropped: that is for the window the ray is on.
        let held_at = match self.held_place(&aim.ray, windows, state.dragging, in_room) {
            Held::No => None,
            Held::Lost => return,
            Held::At(at) => Some(at),
        };

        // **Where the laser is, a layout's mouse is too.** A button a controller layout
        // turns into a mouse click — L2 as right-click — is delivered at the layout's own
        // cursor, which used to start in the middle of the window and never follow the laser.
        // So pointing at a link and pulling L2 moved the pointer to the centre of the page and
        // clicked there. Following the laser whenever it is on a window makes the click land
        // where the buddy is pointing; a game that drives the cursor by relative motion
        // carries on from the same place.
        if on_popup.is_none() {
            if let Some(point) = local {
                self.mapped_cursor = Some((point.x, point.y));
            }
        }

        // Leaving a window has to be reported, or it keeps its hover state for ever.
        let index_now = aim.hit.map(|(i, _)| i);
        if index_now != self.last_focus {
            self.last_focus = index_now;
        }

        if focus.is_some() {
            state.cadence.pointed();
        }
        let distance = aim.popup.map(|(_, _, h)| h.distance).or(aim.hit.map(|(_, h)| h.distance));
        self.last_aim = Some((aim.ray, distance));
        let location = local.unwrap_or_else(|| Point::from((0.0, 0.0)));
        let onto = focus.as_ref().map(|(surface, _)| surface.clone());
        // Kept a moment, for a press that looks back to it; the last word for a frame told twice.
        let told = Told {
            time_ms,
            direction,
            ray: aim.ray,
            distance,
            focus: onto.clone(),
            location,
            mapped: if on_popup.is_none() { local.map(|p| (p.x, p.y)) } else { None },
        };
        match self.told.back_mut() {
            Some(last) if last.time_ms == time_ms => *last = told,
            _ => self.told.push_back(told),
        }
        while self.told.front().is_some_and(|t| time_ms.wrapping_sub(t.time_ms) > 300) {
            self.told.pop_front();
        }
        self.told_last = true;
        // Held on a window, smithay's one space is that window's surface for as long as the
        // button is down: the window is told its own place, and what the ray is on now has its
        // origin where it lies in that space, so that the focus smithay keeps for afterwards
        // counts from that surface's own corner.
        let (sent, focus) = match held_at {
            Some(at) => (at, focus.map(|(surface, _)| (surface, Point::from((at.x - location.x, at.y - location.y))))),
            None => (location, focus),
        };
        pointer.motion(
            state,
            focus,
            &MotionEvent {
                location: sent,
                serial: SERIAL_COUNTER.next_serial(),
                time: time_ms,
            },
        );
        // What is dragged goes on to a window of the Mac's own as the Mac's own drag.
        #[cfg(target_os = "macos")]
        crate::mac::dragged_over(state, &pointer, onto.as_ref(), (location.x, location.y), !self.held.is_empty(), time_ms);
        if let Some(surface) = onto {
            grant_constraint(&pointer, &surface, location);
        }
        pointer.frame(state);
    }

    /// Take the pointer off whatever it was on, without moving it anywhere new.
    ///
    /// For a laser passing over a game played with the gamepad. Such a game treats pointer
    /// motion as the buddy switching to a mouse: it swaps its prompts, shows a cursor, and
    /// stalls doing so -- measured in Stumble Guys as frames missing for 160 to 290 ms, most
    /// of all when its cursor came or went. Leaving is said once and then nothing more is
    /// sent, so a window the laser came from is not left believing it is still hovered.
    ///
    /// Refused while a button is held, returning `false` so the caller moves the pointer as
    /// usual: a held button grabs the pointer to the window it went down on, and motion sent
    /// "nowhere" during that grab lands on the window at its top-left corner instead.
    pub fn withdraw(&mut self, state: &mut Spatiand, time_ms: u32) -> bool {
        if !self.held.is_empty() {
            return false;
        }
        let Some(pointer) = state.seat.get_pointer() else {
            return true;
        };
        if pointer.current_focus().is_none() {
            return true;
        }
        self.last_focus = None;
        self.told_last = false;
        pointer.motion(
            state,
            None,
            &MotionEvent {
                location: Point::from((0.0, 0.0)),
                serial: SERIAL_COUNTER.next_serial(),
                time: time_ms,
            },
        );
        pointer.frame(state);
        true
    }

    /// Close every open menu.
    ///
    /// Ordinarily a client does this itself when its popup grab is broken. Spatiand does not
    /// hand out grabs — see `XdgShellHandler::grab` for why a ray through a room is a bad fit
    /// for a promise that all input goes to one surface — so the compositor has to say so
    /// explicitly, or a menu dismissed by looking away stays on screen for ever.
    ///
    /// Innermost first: dismissing a parent destroys its children, and a client told about a
    /// popup whose parent has already gone is a protocol error on our side.
    pub fn dismiss_popups(&mut self, state: &mut Spatiand) {
        let open: Vec<smithay::desktop::PopupKind> = state
            .space
            .elements()
            .filter_map(|w| w.toplevel())
            .flat_map(|t| {
                smithay::desktop::PopupManager::popups_for_surface(t.wl_surface())
                    .map(|(popup, _)| popup)
            })
            .collect();
        let mut dismissed = 0;
        // Smithay's list already has each submenu before the menu it hangs from.
        for popup in open {
            if let smithay::desktop::PopupKind::Xdg(popup) = popup {
                popup.send_popup_done();
                dismissed += 1;
            }
        }
        // Said out loud because this is the one thing in the session that can close a menu the
        // buddy has just opened, and "the menu never appeared" and "the menu appeared and was
        // shut in the same frame" look identical from outside.
        if dismissed > 0 {
            log::info!("dismissed {dismissed} menu(s)");
        }
    }

    /// Press or release a mouse button.
    pub fn button(&mut self, state: &mut Spatiand, button: u32, pressed: bool, time_ms: u32) {
        state.attention.stir();
        // A menu of the room's own has the pointer ([`Self::menu`]); what was held was let go
        // of when it opened.
        if self.menu_open {
            return;
        }
        let Some(pointer) = state.seat.get_pointer() else {
            return;
        };
        // A secondary press on a window's bar is the room's: the loop opens that window's menu.
        // Its release finds nothing held and goes nowhere.
        if pressed && button == BTN_RIGHT && self.held.is_empty() {
            if let Some(window) = self.on_bar.clone() {
                self.bar_secondary = Some(window);
                return;
            }
        }
        if pressed {
            if self.held.contains(&button) {
                return;
            }
            self.held.push(button);
        } else if let Some(at) = self.held.iter().position(|b| *b == button) {
            self.held.remove(at);
            if self.held.is_empty() {
                self.pressed_on = None;
            }
        } else {
            // Never send a release for something that was not pressed. Clients track button
            // state themselves and a stray release leaves them convinced a drag is running.
            return;
        }
        // The pointer stays where this went down; see `press_hold`. Which may be where it rested
        // a moment ago, before pressing moved it: then the application is told it is back there
        // first, so that is where the button goes down.
        if pressed {
            // Only where what the application last heard of the pointer came from here, this
            // frame: a layout's mouse moves it by itself (`nudge`), and its click is its own.
            let told = self
                .hold
                .put_back(time_ms)
                .filter(|_| self.told_last && self.told.back().is_some_and(|t| t.time_ms == time_ms))
                .and_then(|direction| self.told.iter().rev().find(|t| t.direction == direction).cloned())
                .filter(|told| told.focus.as_ref().is_none_or(|surface| {
                    use smithay::reexports::wayland_server::Resource;
                    surface.is_alive()
                }));
            self.hold.pressed_at(time_ms, told.as_ref().map(|t| t.direction));
            if let Some(told) = told {
                self.put_back(state, &pointer, told, time_ms);
            }
            if self.held.len() == 1 {
                self.pressed_on = pointer.current_focus();
                // A press in the window inside another's place gives it the keyboard; one
                // elsewhere in that window gives it back (`crate::embed`). Here, so that every
                // backend's press does it.
                crate::embed::pressed(state, self.pressed_on.as_ref());
            }
        } else if self.held.is_empty() {
            self.hold.released();
        }

        pointer.button(
            state,
            &ButtonEvent {
                button,
                state: if pressed {
                    smithay::backend::input::ButtonState::Pressed
                } else {
                    smithay::backend::input::ButtonState::Released
                },
                serial: SERIAL_COUNTER.next_serial(),
                time: time_ms,
            },
        );
        pointer.frame(state);
        crate::x_server::at_a_button(&state.seat);
    }

    /// Tell applications the pointer is where it was a moment ago, as they were told then: on the
    /// same surface at the same place. For a press that goes down where the pointer rested before
    /// pressing moved it; see `press_hold`.
    fn put_back(
        &mut self,
        state: &mut Spatiand,
        pointer: &smithay::input::pointer::PointerHandle<Spatiand>,
        told: Told,
        time_ms: u32,
    ) {
        pointer.motion(
            state,
            told.focus.clone().map(|surface| (surface, Point::from((0.0, 0.0)))),
            &MotionEvent {
                location: told.location,
                serial: SERIAL_COUNTER.next_serial(),
                time: time_ms,
            },
        );
        pointer.frame(state);
        if let Some(mapped) = told.mapped {
            self.mapped_cursor = Some(mapped);
        }
        self.last_aim = Some((told.ray, told.distance));
        if let Some(given) = self.given {
            self.steadied = (given != told.ray).then_some((given, told.ray));
        }
        log::debug!("press put back where the pointer rested, {} ms before", time_ms.wrapping_sub(told.time_ms));
    }

    /// Scroll the surface under the pointer.
    ///
    /// Reported as a finger source rather than a wheel, because it is one: clients use that to
    /// decide between smooth pixel scrolling and notched jumps, and a touchpad claiming to be
    /// a wheel scrolls in ugly steps.
    pub fn scroll(&mut self, state: &mut Spatiand, dx: f64, dy: f64, time_ms: u32) {
        state.attention.stir();
        if self.menu_open {
            return;
        }
        // Over a window's speaker the scroll is that window's volume, and nothing's page.
        // The way the fingers go: down or left for softer, up or right for louder. (A page
        // goes the other way to the fingers, which is why these signs look backwards.)
        if self.over_speaker {
            self.volume_turn += dy - dx;
            return;
        }
        let Some(pointer) = state.seat.get_pointer() else {
            return;
        };
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        crate::x_server::before_a_scroll(&state.seat.clone(), state, time_ms);
        let mut frame = AxisFrame::new(time_ms).source(AxisSource::Finger);
        if dx != 0.0 {
            frame = frame.value(Axis::Horizontal, dx);
        }
        if dy != 0.0 {
            frame = frame.value(Axis::Vertical, dy);
        }
        pointer.axis(state, frame);
        pointer.frame(state);
    }

    /// Whether what a scroll now goes to moves both ways under the hand, as its window said
    /// (`set_scroll_free`, Spatiand's protocol): then a pad's gesture is not locked to one axis.
    /// Asked of the window, whichever of its surfaces the pointer is on. See
    /// `spatiand_input::PadScroll::set_free`.
    pub fn scroll_is_free(&self, state: &Spatiand) -> bool {
        let Some(mut surface) = state.seat.get_pointer().and_then(|p| p.current_focus()) else {
            return false;
        };
        while let Some(parent) = smithay::wayland::compositor::get_parent(&surface) {
            surface = parent;
        }
        crate::xr::state_of(&surface).scroll_free
    }

    /// Hand the page on to the client's own inertia.
    ///
    /// The wire event is `axis_stop`, which reads as the opposite of what it does. It reports
    /// the *finger* stopping, and a toolkit answers it by flinging the content on at the speed
    /// the scroll was doing — so this is what starts kinetic scrolling, not what settles it.
    /// Sent only when [`spatiand_input::Scroll::Fling`] asks for it; a gesture that ends
    /// without it simply leaves the page where the thumb left it, exactly as a mouse wheel
    /// does, since a wheel never sends `axis_stop` at all.
    pub fn scroll_fling(&mut self, state: &mut Spatiand, time_ms: u32) {
        let Some(pointer) = state.seat.get_pointer() else {
            return;
        };
        let frame = AxisFrame::new(time_ms)
            .source(AxisSource::Finger)
            .stop(Axis::Vertical)
            .stop(Axis::Horizontal);
        pointer.axis(state, frame);
        pointer.frame(state);
    }

    /// Pinch the surface under the pointer: `scale` since the pinch began, 1 at its start.
    ///
    /// A surface that zooms its own content (`set_pinch_taken`, Spatiand's protocol) is told in
    /// its own terms, the change since the last; any other gets the standard pinch
    /// (`zwp_pointer_gestures_v1`), which Chromium answers by zooming the page about the pointer.
    pub fn pinch(&mut self, state: &mut Spatiand, scale: f64, time_ms: u32) {
        state.attention.stir();
        if self.menu_open {
            return;
        }
        let Some(pointer) = state.seat.get_pointer() else {
            return;
        };
        let Some(surface) = pointer.current_focus() else {
            return;
        };
        let (was, standard) = self.pinching.unwrap_or((1.0, false));
        if self.pinching.is_some() && (scale - was).abs() < 1e-4 {
            return;
        }
        if !standard && crate::xr::tell_pinch(&surface, (scale / was) as f32) {
            self.pinching = Some((scale, false));
            return;
        }
        if !standard {
            pointer.gesture_pinch_begin(
                state,
                &GesturePinchBeginEvent { serial: SERIAL_COUNTER.next_serial(), time: time_ms, fingers: 2 },
            );
        }
        pointer.gesture_pinch_update(
            state,
            &GesturePinchUpdateEvent { time: time_ms, delta: Point::from((0.0, 0.0)), scale, rotation: 0.0 },
        );
        self.pinching = Some((scale, true));
    }

    /// End a pinch, if one is under way.
    pub fn pinch_end(&mut self, state: &mut Spatiand, time_ms: u32) {
        let Some((_, standard)) = self.pinching.take() else {
            return;
        };
        if let (true, Some(pointer)) = (standard, state.seat.get_pointer()) {
            pointer.gesture_pinch_end(
                state,
                &GesturePinchEndEvent { serial: SERIAL_COUNTER.next_serial(), time: time_ms, cancelled: false },
            );
        }
    }

    /// Release everything. Used when the pointer is taken away — a menu opening, the glasses
    /// being unplugged — so no client is left believing a button is still down.
    pub fn release_all(&mut self, state: &mut Spatiand, time_ms: u32) {
        for button in std::mem::take(&mut self.held) {
            if let Some(pointer) = state.seat.get_pointer() {
                pointer.button(
                    state,
                    &ButtonEvent {
                        button,
                        state: smithay::backend::input::ButtonState::Released,
                        serial: SERIAL_COUNTER.next_serial(),
                        time: time_ms,
                    },
                );
                pointer.frame(state);
            }
        }
        self.hold.released();
        self.drag = None;
    }

    /// **A window pulled by an edge keeps the opposite one where it is**, as large as its
    /// application has made it: each frame, after the windows' sizes are taken from what they
    /// drew ([`crate::window::apply_resize_anchors`]) and before they are drawn.
    ///
    /// The pull only asks for a size (`Spatiand::request_size`). The window used to be moved by
    /// half of what was asked as if it had been given, and one that would not be that size -- a
    /// dialog of a fixed size, a browser at its narrowest -- slid sideways, its size as it was, for
    /// as long as it was pulled.
    pub fn hold_edge(&mut self, state: &mut Spatiand) {
        if let Some(Drag::Resize { window, edge, start_placement, .. }) = self.drag.as_ref() {
            let same = self.edge_held.as_ref().is_some_and(|held| held.let_go.is_none() && held.window == *window && held.edge == *edge && held.start == *start_placement);
            if !same {
                self.edge_held = state.layout.size_of(window).map(|from| EdgeHeld { window: window.clone(), edge: *edge, start: *start_placement, from, let_go: None, put: 0 });
            }
        }
        let pulled = matches!(self.drag, Some(Drag::Resize { .. }));
        let Some(held) = self.edge_held.as_mut() else { return };
        if pulled {
            held.put = state.layout.times_put();
        } else {
            // Let go of, and put somewhere since: that is where it is.
            let since = *held.let_go.get_or_insert_with(std::time::Instant::now);
            if since.elapsed() > EDGE_ANSWERED_WITHIN || held.put != state.layout.times_put() {
                self.edge_held = None;
                return;
            }
        }
        let Some(now) = state.layout.size_of(&held.window) else {
            self.edge_held = None;
            return;
        };
        let (yaw, pitch) = opposite_kept(held.edge, &held.start, now.0 - held.from.0, now.1 - held.from.1);
        state.layout.turn_to(&held.window, yaw, pitch);
    }

    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// What a controller layout did with the mouse this frame, delivered to the window in front: a
    /// game's camera by relative motion, and clicks and the wheel wherever that cursor is. Every
    /// room loop's, once a frame while no menu is open.
    ///
    /// **Or to the room**, which is in front of the buddy with nothing else focused and has no quad
    /// to be found among the windows: a layout's clicks and wheel went nowhere, so a trigger set to
    /// click did nothing in it -- on the Deck until it was put right there, and on the phone and
    /// the Mac until this was one. Delivered where the pointer already is, since the room's pointer
    /// is the buddy's own; the layout's mouse *movement* is not -- it would throw that pointer to a
    /// cursor of the layout's own.
    ///
    /// **With neither, a button that comes up still does**: the last window closed with a trigger
    /// that clicks held, and the button stayed down, the pointer kept for a window that was gone.
    pub fn layout_mouse(&mut self, state: &mut Spatiand, delivery: &crate::controls::Delivery, windows: &[WindowQuad], time_ms: u32) {
        if delivery.motion == (0, 0) && delivery.mouse_buttons.is_empty() && delivery.wheel == (0, 0) {
            return;
        }
        let to_window = if let Some(quad) = windows.iter().find(|w| w.focused) {
            let surface = quad.surface.clone();
            let size = (quad.pixels.0 as f64, quad.pixels.1 as f64);
            let origin = (quad.origin.0 as f64, quad.origin.1 as f64);
            self.nudge(state, &surface, origin, size, delivery.motion.0 as f64, delivery.motion.1 as f64, time_ms);
            true
        } else {
            room_window(state).is_some_and(|room| {
                state.layout.is_focused(&room) || !state.space.elements().any(|w| state.layout.is_focused(w))
            })
        };
        for (code, pressed) in &delivery.mouse_buttons {
            if to_window || !pressed {
                self.button(state, *code, *pressed, time_ms);
            }
        }
        if to_window {
            // Fifteen units a notch, as libinput reports a wheel.
            self.scroll(state, delivery.wheel.0 as f64 * 15.0, -(delivery.wheel.1 as f64) * 15.0, time_ms);
        }
    }

    /// Move a controller layout's mouse, inside the window in front of the buddy.
    ///
    /// Two things at once, because games read one and everything else reads the other. The
    /// movement goes out as relative motion, which is what a game turning its camera listens
    /// for. Unless the game has locked the pointer, a cursor position kept inside the window
    /// follows it too, so a menu in the same game can still be pointed at and clicked.
    ///
    /// Sent even for no movement at all: a click with nowhere to go is lost, and this is what
    /// gives the pointer a surface before a layout's first click arrives.
    pub fn nudge(
        &mut self,
        state: &mut Spatiand,
        surface: &WlSurface,
        origin: (f64, f64),
        size: (f64, f64),
        dx: f64,
        dy: f64,
        time_ms: u32,
    ) {
        if self.menu_open {
            return;
        }
        let Some(pointer) = state.seat.get_pointer() else {
            return;
        };
        let locked = with_pointer_constraint(surface, &pointer, |c| c.is_some_and(|c| c.is_active()));
        let focus = Some((surface.clone(), Point::from((0.0, 0.0))));
        // The layout's own mouse has the pointer now: a click it makes is where it put it.
        self.told_last = false;
        if dx != 0.0 || dy != 0.0 {
            state.attention.stir();
            pointer.relative_motion(
                state,
                focus.clone(),
                &RelativeMotionEvent {
                    delta: (dx, dy).into(),
                    delta_unaccel: (dx, dy).into(),
                    utime: time_ms as u64 * 1000,
                },
            );
        }
        if !locked {
            // Within the window, which starts `origin` into its surface (`WindowQuad::origin`).
            let (x, y) = self
                .mapped_cursor
                .unwrap_or((origin.0 + size.0 / 2.0, origin.1 + size.1 / 2.0));
            let next = (
                (x + dx).clamp(origin.0, origin.0 + (size.0 - 1.0).max(0.0)),
                (y + dy).clamp(origin.1, origin.1 + (size.1 - 1.0).max(0.0)),
            );
            self.mapped_cursor = Some(next);
            state.cadence.pointed();
            pointer.motion(
                state,
                focus,
                &MotionEvent {
                    location: next.into(),
                    serial: SERIAL_COUNTER.next_serial(),
                    time: time_ms,
                },
            );
            // The pointer is on the window now, if it was not: a lock asked for before this
            // first movement gave it the surface, or let go when the pointer last left, is
            // given, and the next movement goes out as the locked pointer's.
            grant_constraint(&pointer, surface, next.into());
        }
        pointer.frame(state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A layout's trigger that clicks, in an application that is the room itself and so is no
    /// window: every loop's, though only the Deck's had it.
    #[test]
    fn a_layouts_click_reaches_the_room_and_comes_up_whatever_has_gone() {
        use crate::controls::Delivery;
        use crate::state::away_tests::{room, shown_window, turn, Client};
        use spatiand_proto::client::{spatiand_xr_surface_v1::Layer, spatiand_xr_v1::SpatiandXrV1};
        let click = |down| Delivery { mouse_buttons: vec![(BTN_LEFT, down)], ..Default::default() };
        let mut room = room();
        let pressed = |room: &crate::state::away_tests::Room| room.state.seat.get_pointer().unwrap().is_grabbed();
        let mut pointers = PointerState::default();

        // Nothing there at all: nothing is pressed.
        pointers.layout_mouse(&mut room.state, &click(true), &[], 1);
        assert!(!pressed(&room));

        let mut client = Client::new(&mut room);
        let (surface, _xdg, toplevel, window) = shown_window(&mut room, &mut client, 6);
        let xr: SpatiandXrV1 = client.bind("spatiand_xr_v1", 13);
        let object = xr.get_xr_surface(&surface, &client.queue.handle(), ());
        object.set_layer(Layer::Projection);
        client.draw(&surface);
        turn(&mut room, &mut client);
        assert_eq!(room_window(&room.state).as_ref(), Some(&window), "it is the room");
        pointers.layout_mouse(&mut room.state, &click(true), &[], 2);
        assert!(pressed(&room), "the click went nowhere");
        pointers.layout_mouse(&mut room.state, &click(false), &[], 3);
        assert!(!pressed(&room));

        // Closed with the trigger held, and then let go of with nothing left to be in front.
        pointers.layout_mouse(&mut room.state, &click(true), &[], 4);
        toplevel.destroy();
        turn(&mut room, &mut client);
        assert_eq!(room_window(&room.state), None);
        assert!(pressed(&room));
        pointers.layout_mouse(&mut room.state, &click(false), &[], 5);
        assert!(!pressed(&room), "the button stayed down");
    }

    // A symmetric 40-by-25 degree eye, left half of a side-by-side surface 3840 by 1080.
    const FOV: [f32; 4] = [-0.349_066, 0.349_066, 0.218_166, -0.218_166];
    const LEFT_HALF: [f32; 4] = [0.0, 0.5, 0.0, 1.0];
    const SBS: (f64, f64) = (3840.0, 1080.0);

    #[test]
    fn a_press_on_a_menu_chooses_where_the_pointer_rested() {
        let mut pointers = PointerState::default();
        let at = |degrees: f64| Ray {
            origin: glam::DVec3::ZERO,
            direction: glam::DQuat::from_rotation_z(degrees.to_radians()) * glam::DVec3::X,
        };
        // At rest, then the press rolls the thumb half a degree over two frames.
        for i in 0..10 {
            assert_eq!(pointers.menu_ray(at(0.0), false, i * 16), at(0.0));
        }
        assert_eq!(pointers.menu_ray(at(0.25), false, 160), at(0.25), "hovering follows the thumb");
        let pressed = pointers.menu_ray(at(0.5), true, 176);
        assert!(pressed.direction.angle_between(at(0.0).direction) < 1e-9, "{pressed:?}");
        // Moved there on purpose and pressed after a rest: where it is.
        for i in 12..30 {
            pointers.menu_ray(at(5.0), false, i * 16);
        }
        assert_eq!(pointers.menu_ray(at(5.0), true, 30 * 16), at(5.0));
        // Off: where it is.
        pointers.set_steadiness(spatiand_track::Steadiness::Off);
        for i in 31..40 {
            pointers.menu_ray(at(9.0), false, i * 16);
        }
        assert_eq!(pointers.menu_ray(at(9.5), true, 40 * 16), at(9.5));
    }

    #[test]
    fn a_resize_asks_whole_pairs_of_pixels_within_the_bounds() {
        // A host answers an odd size with an even one of its own.
        let start = crate::window::Placement { width: 1.1, ..Default::default() };
        for pixels in [(1280, 800), (1281, 801), (777, 333), (160, 120), (4095, 4095)] {
            for edge in [Edge::Left, Edge::Right, Edge::Bottom, Edge::BottomLeft, Edge::BottomRight] {
                for step in 0..60 {
                    let d = step as f64 * 0.0137 - 0.4;
                    let resized = resize(edge, &start, pixels, d, d * 0.7);
                    let (w, h) = resized.pixels;
                    assert!(w % 2 == 0 && h % 2 == 0, "{pixels:?} {edge:?} {d}: {w}x{h}");
                    assert!((160..=4096).contains(&w) && (120..=4096).contains(&h), "{pixels:?} {edge:?} {d}: {w}x{h}");
                }
            }
        }
    }

    #[test]
    fn a_window_far_taller_than_wide_can_be_resized() {
        // A tool strip, 60 by 900: its least height by its shape is more than the most any
        // window may have, and the limits handed to `clamp` were the wrong way round.
        let start = crate::window::Placement { width: 60.0 * crate::window::METRES_PER_POINT, ..Default::default() };
        let limit = |degrees: f64| 2.0 * start.radius * (degrees.to_radians() / 2.0).tan();
        assert!(limit(MINIMUM_ANGLE_DEG) / (60.0 / 900.0) > limit(MAXIMUM_ANGLE_DEG), "not the case this is about");
        let limit = limit(MAXIMUM_ANGLE_DEG);
        for edge in [Edge::Left, Edge::Right, Edge::Bottom, Edge::BottomLeft, Edge::BottomRight] {
            for (dx, dy) in [(0.0, 0.0), (0.3, 0.3), (-0.3, -0.3), (5.0, 50.0)] {
                let resized = resize(edge, &start, (60, 900), dx, dy);
                assert!(resized.placement.width > 0.0 && resized.placement.width <= limit + 1e-9);
                assert!(resized.pixels.0 >= 160 && resized.pixels.1 >= 120);
            }
        }
    }

    #[test]
    fn pointing_straight_ahead_lands_in_the_middle_of_the_left_eye() {
        // Not the middle of the whole buffer: that is the seam between the eyes, and a click
        // there would land half an eye to the right of where the buddy is looking.
        let (x, y) = room_point(glam::DQuat::IDENTITY, FOV, LEFT_HALF, SBS, DVec3::X).expect("on");
        assert!((x - 960.0).abs() < 1e-6, "x = {x}");
        assert!((y - 540.0).abs() < 1e-6, "y = {y}");
    }

    #[test]
    fn pointing_right_and_up_moves_right_and_up_in_the_picture() {
        // +Y is left and +Z up in spatiand's frame; a surface's y grows downwards.
        let dir = DVec3::new(1.0, -0.2, 0.1).normalize();
        let (x, y) = room_point(glam::DQuat::IDENTITY, FOV, LEFT_HALF, SBS, dir).expect("on");
        assert!(x > 960.0, "went left: {x}");
        assert!(y < 540.0, "went down: {y}");
    }

    #[test]
    fn a_turned_head_takes_the_picture_with_it() {
        // The picture is drawn from the head, so straight ahead of a turned head is still the
        // middle of the picture -- and straight ahead of the world is now off to one side.
        let turned = glam::DQuat::from_rotation_z(0.3);
        let ahead = turned * DVec3::X;
        let (x, _) = room_point(turned, FOV, LEFT_HALF, SBS, ahead).expect("on");
        assert!((x - 960.0).abs() < 1e-6, "x = {x}");
        let (x, _) = room_point(turned, FOV, LEFT_HALF, SBS, DVec3::X).expect("still in view");
        assert!(x > 960.0, "turning left should put the world's forward to the right: {x}");
    }

    #[test]
    fn behind_and_outside_the_picture_is_nowhere() {
        assert!(room_point(glam::DQuat::IDENTITY, FOV, LEFT_HALF, SBS, -DVec3::X).is_none());
        let far_left = DVec3::new(1.0, 2.0, 0.0).normalize();
        assert!(room_point(glam::DQuat::IDENTITY, FOV, LEFT_HALF, SBS, far_left).is_none());
    }
    use crate::window::Placement;
    use glam::DVec3;
    // Only the tests cast a *bounded* ray; the module itself always wants the whole plane.
    use spatiand_render::ray::intersect_quad;

    const PIXELS: (u32, u32) = (1280, 800);

    fn placement(yaw: f64) -> Placement {
        Placement {
            yaw,
            ..Default::default()
        }
    }

    fn ray_towards(direction: DVec3) -> Ray {
        Ray {
            origin: DVec3::ZERO,
            direction: direction.normalize(),
        }
    }

    #[test]
    fn a_popup_covering_the_whole_surface_lands_exactly_on_it() {
        // The calibration check for the whole popup coordinate system. A popup the size of its
        // parent, at the origin, must come out as the parent's content quad -- same centre,
        // same size. Anything wrong with the sign of v, the aspect, or the pixel scale shows
        // up here rather than as a menu that is slightly off in a headset.
        let p = placement(0.0);
        let quad = popup_quad(PIXELS, &p, (0, 0), PIXELS);
        let aspect = PIXELS.0 as f64 / PIXELS.1 as f64;
        assert!((quad.width - p.width).abs() < 1e-9, "width {}", quad.width);
        assert!(
            (quad.height - p.width / aspect).abs() < 1e-9,
            "height {}",
            quad.height
        );
        assert!(
            quad.centre.distance(p.position()) < 1e-9,
            "centre {:?} vs {:?}",
            quad.centre,
            p.position()
        );
    }

    #[test]
    fn on_a_menu_hanging_over_another_window_the_pointer_is_on_the_menus_window() {
        // The ray through the part of window 0's menu that lies past its edge, with window 1
        // behind it there: `hit` is the window behind, and nothing of the press may go by it.
        let at = |distance: f64| Hit { distance, u: 0.5, v: 0.5, point: glam::DVec3::X * distance };
        let ray = Ray { origin: glam::DVec3::ZERO, direction: glam::DVec3::X };
        let aim = Aim { ray, hit: Some((1, at(2.4))), popup: Some((0, 2, at(2.0))), on_title: false, zone: Some(Zone::Content) };
        assert_eq!(aim.window(), Some(0));
        assert_eq!(aim.reach().map(|hit| hit.distance), Some(2.0));
        // Past every window: still its own window's, and the pointer drawn on it.
        let aim = Aim { ray, hit: None, popup: Some((0, 0, at(2.0))), on_title: false, zone: Some(Zone::Content) };
        assert_eq!(aim.window(), Some(0));
        assert_eq!(aim.reach().map(|hit| hit.distance), Some(2.0));
        // With no menu under it, the window hit; on nothing, none.
        let aim = Aim { ray, hit: Some((1, at(2.4))), popup: None, on_title: false, zone: Some(Zone::Content) };
        assert_eq!((aim.window(), aim.reach().map(|hit| hit.distance)), (Some(1), Some(2.4)));
        let aim = Aim { ray, hit: None, popup: None, on_title: false, zone: None };
        assert_eq!((aim.window(), aim.reach().map(|hit| hit.distance)), (None, None));
    }

    #[test]
    fn a_popup_in_the_top_left_of_a_window_is_up_and_to_the_left() {
        // The frame is X forward, Y left, Z up. A menu in the top-left quarter of a surface
        // must therefore sit at +Y and +Z of the window's centre. Getting v's sign backwards
        // is the easy mistake -- it puts every menu the same distance below where it belongs,
        // which reads as a placement bug rather than an inverted axis.
        let p = placement(0.0);
        let quarter = (PIXELS.0 / 2, PIXELS.1 / 2);
        let quad = popup_quad(PIXELS, &p, (0, 0), quarter);
        let offset = quad.centre - p.position();
        assert!(offset.y > 0.0, "should be to the left, got {offset:?}");
        assert!(offset.z > 0.0, "should be above, got {offset:?}");
        // A quarter-sized popup is a quarter of the surface in each axis.
        assert!((quad.width - p.width * 0.5).abs() < 1e-9);
    }

    #[test]
    fn a_menu_may_hang_off_the_edge_of_its_window() {
        // Popups routinely overhang -- a context menu near the bottom of a page, a dropdown
        // wider than the control that opened it. That is why they are hit-tested as quads of
        // their own rather than as a region of the parent: the overhanging part is outside the
        // window entirely, and testing only the window would leave it visible and dead.
        let p = placement(0.0);
        let overhanging = popup_quad(PIXELS, &p, (PIXELS.0 as i32 - 40, 0), (400, 300));
        let centre_offset = (overhanging.centre - p.position()).y;
        // Its centre is past the window's right edge, which in this frame is -Y.
        assert!(
            centre_offset < -p.width * 0.5,
            "expected the centre beyond the right edge, got {centre_offset}"
        );
    }

    #[test]
    fn the_pointer_location_is_not_also_the_surface_origin() {
        // The bug this guards is subtle and total: smithay delivers `location - origin` to the
        // client, so passing the surface-local position as both makes every delivered position
        // (0, 0). Motion appears to work -- events flow, focus changes -- and nothing is ever
        // under the cursor, so no button in any application can be clicked.
        let hit = Hit {
            distance: 2.0,
            u: 0.5,
            v: 0.5,
            point: DVec3::ZERO,
        };
        let local = surface_position(&hit, PIXELS, &placement(0.0)).expect("middle of the content");
        assert!(
            local.x > 1.0 && local.y > 1.0,
            "a centre hit must not be the origin: {local:?}"
        );
    }

    #[test]
    fn the_close_button_is_in_the_bar_at_the_right_and_the_icon_at_the_left() {
        let f = Frame::of(PIXELS, &placement(0.0));
        let (icon, close) = (f.icon(), f.close());
        assert!(icon.u < 0.5 && close.u > 0.5, "{icon:?} {close:?}");
        // Both inside the quad rather than half off its edge.
        assert!(icon.u - icon.half_u > 0.0);
        assert!(close.u + close.half_u < 1.0);
        // And both in the bar: the lowest point of each is still above the content.
        let below = |b: Box2| f.content_at(b.u, b.v + b.half_v).1;
        assert!(below(icon) < 0.0, "the icon overlaps the surface");
        assert!(below(close) < 0.0, "the close button overlaps the surface");
    }

    #[test]
    fn pressing_the_close_button_is_not_pressing_the_bar() {
        // The distinction the whole zone exists for. If this ever collapses, pressing close
        // starts dragging the window instead, which looks like the button being dead.
        let f = Frame::of(PIXELS, &placement(0.0));
        let close = f.close();
        assert_eq!(f.zone(close.u, close.v, false), Zone::Close);
        // Past the buttons, the middle of the bar is ordinary bar.
        assert_eq!(f.zone(0.5, close.v, false), Zone::Title);
    }

    #[test]
    fn the_bar_has_its_sound_one_menu_button_and_close_and_nothing_else_to_press() {
        // The owner, 2026-12-11: three controls. Every other place on the bar is the bar,
        // which moves the window -- the pin's and the hide button's old places among them.
        let f = Frame::of(PIXELS, &placement(0.0));
        let (close, more, mute) = (f.close(), f.more(), f.mute(false));
        assert!(mute.u < more.u && more.u < close.u, "{mute:?} {more:?} {close:?}");
        for sounding in [false, true] {
            assert_eq!(f.zone(more.u, more.v, sounding), Zone::More);
            assert_eq!(f.zone(close.u, close.v, sounding), Zone::Close);
        }
        assert_eq!(f.zone(mute.u, mute.v, true), Zone::Mute);
        assert_eq!(f.zone(mute.u, mute.v, false), Zone::Title, "no speaker, no button");
        // None of them touches its neighbour.
        assert!(more.u + more.half_u < close.u - close.half_u);
        assert!(mute.u + mute.half_u < more.u - more.half_u);
        // Walked along the bar's middle line, a window that makes a sound has three things to
        // press and one that does not has two; where the pin and hide were is bar.
        let v = close.v;
        for (sounding, expected) in [(true, vec![Zone::Mute, Zone::More, Zone::Close]), (false, vec![Zone::More, Zone::Close])] {
            let mut found: Vec<Zone> = Vec::new();
            for step in 0..=4000 {
                let zone = f.zone(step as f64 / 4000.0, v, sounding);
                if !matches!(zone, Zone::Title | Zone::Resize(_)) && found.last() != Some(&zone) {
                    found.push(zone);
                }
            }
            assert_eq!(found, expected, "sounding {sounding}");
        }
        for old in [f.furniture_at(true, 2), f.furniture_at(true, 3)] {
            assert_eq!(f.zone(old.u, old.v, false), Zone::Title);
        }
    }

    #[test]
    fn the_menu_hangs_under_its_button_and_stays_within_the_windows_width() {
        // Wide windows, where it fits: under the button, inside both edges.
        for pixels in [PIXELS, (1920u32, 1080u32), (2560, 720)] {
            let f = Frame::of(pixels, &placement(0.0));
            let menu = f.menu_panel(5, 7.5);
            let (more, panel) = (f.more(), menu.panel);
            assert!(panel.v - panel.half_v >= more.v + more.half_v, "{pixels:?}: over its button");
            assert!(panel.u + panel.half_u <= 1.0 && panel.u - panel.half_u >= 0.0, "{pixels:?}: {panel:?}");
            assert!((panel.u + panel.half_u - (more.u + more.half_u)).abs() < 1e-9, "{pixels:?}: not under its button");
            // Five rows, one under the other, none touching, each inside the panel.
            assert_eq!(menu.rows.len(), 5);
            for pair in menu.rows.windows(2) {
                assert!(pair[0].whole.v + pair[0].whole.half_v <= pair[1].whole.v - pair[1].whole.half_v + 1e-9);
            }
            for row in &menu.rows {
                assert!(row.whole.u - row.whole.half_u >= panel.u - panel.half_u && row.whole.u + row.whole.half_u <= panel.u + panel.half_u);
                assert!(row.whole.v + row.whole.half_v <= panel.v + panel.half_v + 1e-9);
                assert!(row.icon.u + row.icon.half_u < row.label.u - row.label.half_u, "the icon is on the words");
                // Square in the world, as the bar's buttons are.
                assert!((row.icon.half_u * f.width() - row.icon.half_v * f.height()).abs() < 1e-9);
            }
        }
        // A window narrower than the menu: from its left edge, not hung off both sides.
        let f = Frame::of((120, 1200), &placement(0.0));
        let panel = f.menu_panel(5, 7.5).panel;
        assert!(panel.half_u * 2.0 > 1.0, "this window was to be narrower than its menu");
        assert!((panel.u - panel.half_u - f.border / f.width()).abs() < 1e-9);
    }

    #[test]
    fn a_pinned_window_s_menu_is_in_view_and_in_reach_in_every_corner() {
        use spatiand_render::pip::{Corner, Size};
        let cfg = spatiand_render::StereoConfig::default();
        let reach = spatiand_render::PointerConfig::default();
        let head = glam::DQuat::from_rotation_z(-1.2) * glam::DQuat::from_rotation_y(0.4);
        let eye = crate::scene::eye_centre(head, &cfg);
        for corner in Corner::ALL {
            for size in [Size::Small, Size::Large] {
                let pose = spatiand_render::pip::pose(head, &crate::pip::view_of(&cfg), corner, size, 1.6, &[]);
                let pinned = Placement { yaw: pose.yaw, pitch: pose.pitch, radius: pose.radius, width: pose.width, facing: Some(pose.facing), pip: true };
                // Every row there is but the host's link, the words as wide as they are.
                let menu = Frame::of(PIXELS, &pinned).menu_panel(5, 8.5);
                for (n, row) in menu.rows.iter().enumerate() {
                    let point = frame_point(PIXELS, &pinned, row.whole.u, row.whole.v);
                    let (x, y) = spatiand_render::ray::pad_for_direction(point - eye, head, &reach);
                    assert!(x.abs() < 1.0 && y.abs() < 0.97, "{corner:?} {size:?}: row {n} is at {x}, {y} of the pad");
                    let ray = Ray { origin: eye, direction: (point - eye).normalize() };
                    assert_eq!(window_menu_at(&ray, PIXELS, &pinned, 5, 8.5).0, Some(n));
                }
                // And never over the button it was opened by: a second press there chooses nothing.
                assert!(!menu.panel.contains(Frame::of(PIXELS, &pinned).more().u, Frame::of(PIXELS, &pinned).more().v));
            }
        }
    }

    #[test]
    fn a_ray_on_a_row_of_the_menu_is_on_that_row_also_past_the_windows_bottom() {
        // A short window, whose menu is taller than it: the last rows hang below it.
        let pixels = (1280u32, 200u32);
        let at = placement(0.0);
        let f = Frame::of(pixels, &at);
        let menu = f.menu_panel(5, 7.5);
        assert!(menu.rows[4].whole.v > 1.0, "the last row was to be below the window");
        for (n, row) in menu.rows.iter().enumerate() {
            // A ray from the eye to the row's middle.
            let ray = Ray { origin: glam::DVec3::ZERO, direction: frame_point(pixels, &at, row.whole.u, row.whole.v).normalize() };
            assert_eq!(window_menu_at(&ray, pixels, &at, 5, 7.5).0, Some(n), "row {n}");
        }
        // Off the panel: no row, and still a place on the plane.
        let ray = Ray { origin: glam::DVec3::ZERO, direction: frame_point(pixels, &at, 0.05, 0.5).normalize() };
        let (row, hit) = window_menu_at(&ray, pixels, &at, 5, 7.5);
        assert_eq!(row, None);
        assert!(hit.is_some());
    }

    #[test]
    fn the_mark_is_a_thing_to_press_only_while_it_is_lit_and_moves_the_speaker_in() {
        let f = Frame::of(PIXELS, &placement(0.0));
        let (more, mark) = (f.more(), f.mark());
        assert!(mark.u + mark.half_u < more.u - more.half_u, "the mark touches the menu button");
        assert!(mark.half_u < more.half_u, "the mark is as big as a button");
        assert_eq!(f.zone_marked(mark.u, mark.v, false, true), Zone::Mark);
        assert_eq!(f.zone_marked(mark.u, mark.v, false, false), Zone::Title, "not lit, not there");
        // The speaker is beside the menu button with no mark, and past the mark with one.
        let (plain, moved) = (f.mute(false), f.mute(true));
        assert!(moved.u < plain.u);
        assert_eq!(f.zone_marked(moved.u, moved.v, true, true), Zone::Mute);
        assert!(moved.u + moved.half_u < mark.u - mark.half_u);
        assert_eq!(f.zone_marked(plain.u, plain.v, true, false), Zone::Mute);
    }

    fn pinned() -> crate::window::Placement {
        crate::window::Placement {
            pip: true,
            ..Default::default()
        }
    }

    #[test]
    fn a_pinned_window_has_no_bar_and_nothing_to_grab_but_its_buttons() {
        let f = Frame::of((1280, 720), &pinned());
        assert!(f.overlay);
        assert_eq!(f.bar, 0.0);
        // Everywhere that is not a button is the picture: no title to move it by, no edge to
        // resize it by. Where it sits is a setting, so nothing about it can be dragged.
        for (u, v) in [
            (0.5, 0.5),
            (0.5, 0.004),
            (0.004, 0.5),
            (0.5, 0.996),
            (0.996, 0.996),
            (0.004, 0.004),
        ] {
            assert_eq!(f.zone(u, v, true), Zone::Content, "at ({u}, {v})");
        }
    }

    #[test]
    fn a_pinned_windows_buttons_are_inside_the_picture_and_all_reachable() {
        let f = Frame::of((1280, 720), &pinned());
        // Pinned, its mark is lit: that is what lets it go.
        for (name, button, zone) in [
            ("close", f.close(), Zone::Close),
            ("more", f.more(), Zone::More),
            ("mark", f.mark(), Zone::Mark),
            ("mute", f.mute(true), Zone::Mute),
        ] {
            assert_eq!(f.zone_marked(button.u, button.v, true, true), zone, "{name}");
            // Over the picture, near its top right, and not over each other.
            let (x, y) = (button.u * f.width() - f.border, button.v * f.height() - f.border);
            assert!(x > 0.0 && x < f.content_width, "{name} is off the picture: {x}");
            assert!(y > 0.0 && y < 1.0, "{name} is off the picture: {y}");
            assert!(button.u > 0.5, "{name} is not at the right");
        }
        // No speaker unless the window makes a sound, as on the bar.
        let mute = f.mute(true);
        assert_eq!(f.zone_marked(mute.u, mute.v, false, true), Zone::Content);
    }

    #[test]
    fn a_pinned_windows_frame_is_a_hairline() {
        let pin = Frame::of((1280, 720), &pinned());
        let room = Frame::of((1280, 720), &placement(0.0));
        assert!(pin.border * 2.0 < room.border, "{} against {}", pin.border, room.border);
        assert_eq!(pin.height(), 1.0 + pin.border * 2.0);
    }

    #[test]
    fn the_icon_is_not_a_button() {
        // It is there to say which application this is, and a target that does nothing is
        // worse than no target: it gets pressed, and the window does not move.
        let f = Frame::of(PIXELS, &placement(0.0));
        let icon = f.icon();
        assert_eq!(f.zone(icon.u, icon.v, false), Zone::Title);
    }

    #[test]
    fn the_furniture_is_square_in_the_world_whatever_the_window_shape() {
        // u and v are fractions of different lengths, so equal fractions are not a square. A
        // wide window would otherwise get a close button stretched into a letterbox.
        for pixels in [(1280u32, 800u32), (800, 1280), (2560, 720)] {
            let f = Frame::of(pixels, &placement(0.0));
            let c = f.close();
            let (w, h) = (c.half_u * f.width(), c.half_v * f.height());
            assert!((w - h).abs() < 1e-9, "{pixels:?} gave {w} by {h}");
        }
    }

    #[test]
    fn aiming_at_the_close_button_does_not_offer_to_move_the_window() {
        // `on_title` is what starts a drag, so it has to be false here even though the button
        // is geometrically part of the bar.
        let f = Frame::of(PIXELS, &placement(0.0));
        let close = f.close();
        assert!(matches!(f.zone(close.u, close.v, false), Zone::Close));
        assert_ne!(f.zone(close.u, close.v, false), Zone::Title);
    }

    #[test]
    fn the_clickable_quad_is_taller_than_the_surface() {
        // The title bar is drawn above the content, so the quad the ray hits has to include
        // it -- otherwise the bar is visible and unclickable.
        let p = placement(0.0);
        let quad = quad_of(PIXELS, &p);
        let content = p.width / (PIXELS.0 as f64 / PIXELS.1 as f64);
        assert!(quad.height > content, "{} vs {content}", quad.height);
    }

    #[test]
    fn a_hit_near_the_top_is_the_title_bar_and_has_no_surface_position() {
        let hit = Hit {
            distance: 2.0,
            u: 0.5,
            v: 0.02,
            point: DVec3::ZERO,
        };
        assert!(
            surface_position(&hit, PIXELS, &placement(0.0)).is_none(),
            "the bar is not the surface"
        );
    }

    #[test]
    fn aiming_straight_ahead_hits_a_window_in_front() {
        let quad = quad_of(PIXELS, &placement(0.0));
        assert!(intersect_quad(&ray_towards(DVec3::X), &quad).is_some());
    }

    #[test]
    fn aiming_at_nothing_is_not_a_hit() {
        let quad = quad_of(PIXELS, &placement(0.0));
        assert!(intersect_quad(&ray_towards(DVec3::Z), &quad).is_none());
    }

    /// A hit at a point in the *content*, 0..1, expressed as a hit on the whole quad.
    fn at_content(pixels: (u32, u32), x: f64, y: f64) -> Hit {
        let f = Frame::of(pixels, &placement(0.0));
        Hit {
            distance: 2.0,
            u: (x * f.content_width + f.border) / f.width(),
            v: (y + f.border + f.bar) / f.height(),
            point: DVec3::ZERO,
        }
    }

    #[test]
    fn an_ordinary_window_is_not_touched_by_the_angular_floors() {
        // The floors exist for windows that have shrunk past usefulness. If they ever start
        // biting on a default window, every window in the room silently grows thicker chrome
        // -- so this is the guard that says the floors are floors and not the design.
        let p = placement(0.0);
        let f = Frame::of(PIXELS, &p);
        assert_eq!(f.bar, TITLE_BAR_FRACTION / (1.0 - TITLE_BAR_FRACTION));
        assert_eq!(f.border, BORDER_FRACTION);
    }

    #[test]
    fn a_transport_bar_keeps_a_bar_you_can_aim_at() {
        // 1280x264 is a media player's transport bar: same width as its window, a fifth of
        // the height. Proportionally its bar came out at 0.7 degrees with a close button of
        // half a degree inside it, which is not a target.
        let p = placement(0.0);
        let short = Frame::of((1280, 264), &p);
        let content_height = p.width / (1280.0 / 264.0);
        let degrees = |fraction: f64| (fraction * content_height / p.radius).to_degrees();
        assert!(
            degrees(short.bar) > 1.4,
            "bar is only {:.2} deg",
            degrees(short.bar)
        );
        assert!(
            degrees(short.border) > 1.1,
            "frame is only {:.2} deg",
            degrees(short.border)
        );
        // The close button is the smallest thing anyone is asked to hit, and it is what the
        // whole floor is for.
        let close = short.close();
        let button = degrees(close.half_v * 2.0 * short.height());
        assert!(button > 0.9, "close button is only {button:.2} deg");
    }

    #[test]
    fn flooring_the_chrome_does_not_move_the_content() {
        // The client asked for a surface of a certain size and gets exactly that. What grows
        // is the glass around it -- if this ever stops being true, a short window's video
        // would be quietly rescaled to pay for its own title bar.
        let p = placement(0.0);
        let pixels = (1280, 264);
        let quad = quad_of(pixels, &p);
        let f = Frame::of(pixels, &p);
        let content_height = p.width / (pixels.0 as f64 / pixels.1 as f64);
        assert!((quad.height - content_height * f.height()).abs() < 1e-9);
        // The content is still exactly one content-height of the quad.
        assert!((content_height / quad.height - 1.0 / f.height()).abs() < 1e-9);
    }

    #[test]
    fn the_frame_is_a_reachable_target() {
        // The frame used to be 0.012 m, about a third of a degree at 2.2 m, which is fine for
        // being seen and hopeless for being aimed at with a head-anchored ray.
        let p = placement(0.0);
        let content_height = p.width / (PIXELS.0 as f64 / PIXELS.1 as f64);
        let border = content_height * BORDER_FRACTION;
        let angular = (border / p.radius).to_degrees();
        assert!(angular > 1.5, "frame is only {angular} deg thick");
    }

    #[test]
    fn the_middle_of_a_window_is_its_content() {
        assert_eq!(Frame::of(PIXELS, &placement(0.0)).zone(0.5, 0.5, false), Zone::Content);
    }

    #[test]
    fn each_edge_of_the_frame_is_the_edge_it_looks_like() {
        // Sign errors here are invisible: every zone is a valid zone, so getting left and
        // right the wrong way round produces a cursor that resizes the opposite edge and
        // reads as the window fighting back.
        let f = Frame::of(PIXELS, &placement(0.0));
        let mid_content = f.border + f.bar + 0.5;
        let just_inside = |t: f64| t * 0.5;
        assert_eq!(
            f.zone(
                just_inside(f.border) / f.width(),
                mid_content / f.height(),
                false
            ),
            Zone::Resize(Edge::Left)
        );
        assert_eq!(
            f.zone(
                1.0 - just_inside(f.border) / f.width(),
                mid_content / f.height(),
                false
            ),
            Zone::Resize(Edge::Right)
        );
        // Middle of the bottom strip, horizontally centred so it is a side rather than a corner.
        assert_eq!(
            f.zone(0.5, 1.0 - just_inside(f.border) / f.height(), false),
            Zone::Resize(Edge::Bottom)
        );
        // Anything above the content is the bar, frame included.
        assert_eq!(f.zone(0.5, 0.0, false), Zone::Title);
        assert_eq!(
            f.zone(0.5, (f.border + f.bar * 0.5) / f.height(), false),
            Zone::Title
        );
    }

    #[test]
    fn the_bottom_corners_are_reachable_from_both_directions() {
        // An L-shaped region, as on a 2D desktop: a corner you can only hit by coming along
        // the side is a corner you find by accident.
        let f = Frame::of(PIXELS, &placement(0.0));
        let below = 1.0 - (f.border * 0.5) / f.height();
        let beside = (f.border * 0.5) / f.width();
        assert_eq!(f.zone(beside, below, false), Zone::Resize(Edge::BottomLeft));
        assert_eq!(
            f.zone(1.0 - beside, below, false),
            Zone::Resize(Edge::BottomRight)
        );
        // From along the bottom, just inside the content's own width.
        let inside_left = (f.border + f.border * 0.5) / f.width();
        assert_eq!(
            f.zone(inside_left, below, false),
            Zone::Resize(Edge::BottomLeft)
        );
        // From up the side, above the corner, is the plain side.
        let up_the_side = (f.border + f.bar + 0.5) / f.height();
        assert_eq!(f.zone(beside, up_the_side, false), Zone::Resize(Edge::Left));
    }

    #[test]
    fn a_corner_is_big_enough_to_aim_at() {
        let p = placement(0.0);
        let content_height = p.width / (PIXELS.0 as f64 / PIXELS.1 as f64);
        let corner = content_height * BORDER_FRACTION * CORNER_REACH;
        assert!((corner / p.radius).to_degrees() > 3.0);
    }

    #[test]
    fn a_corner_never_swallows_the_whole_bottom_edge() {
        // On a narrow window the two corner regions could meet in the middle, leaving no
        // bottom edge at all.
        let f = Frame::of((400, 900), &placement(0.0));
        assert_eq!(
            f.zone(0.5, 1.0 - f.border * 0.5 / f.height(), false),
            Zone::Resize(Edge::Bottom)
        );
    }

    #[test]
    fn a_press_held_past_a_window_s_edge_is_told_its_place_beyond_it() {
        // On the window the place is the one a ray on it is told; past an edge it runs on below
        // zero and beyond the surface's size, in the window's own plane -- not the corner of
        // whatever else the ray has come to (the owner, 2026-12-03, tearing a tab off).
        let p = placement(0.0);
        let quad = quad_of(PIXELS, &p);
        let towards = |turn: f64| ray_towards(glam::DQuat::from_rotation_z(turn) * quad.centre);
        let middle = towards(0.0);
        let inside = surface_position(&intersect_quad(&middle, &quad).expect("on it"), PIXELS, &p).expect("content");
        let held = surface_position_past_edges(&middle, PIXELS, &p, (0, 0)).expect("on its plane");
        assert!((held.x - inside.x).abs() < 1e-6 && (held.y - inside.y).abs() < 1e-6, "{held:?} {inside:?}");
        // Turned one way and the other until the ray has left the window altogether.
        let mut sides = Vec::new();
        for sign in [-1.0, 1.0] {
            let mut turn = 0.0;
            while intersect_quad(&towards(sign * turn), &quad).is_some() {
                turn += 0.005;
                assert!(turn < 1.2, "never left the window");
            }
            let past = surface_position_past_edges(&towards(sign * (turn + 0.05)), PIXELS, &p, (0, 0))
                .expect("its plane goes on past the edge");
            sides.push(past.x);
        }
        sides.sort_by(f64::total_cmp);
        assert!(sides[0] < 0.0 && sides[1] > PIXELS.0 as f64, "{sides:?}");
        // Counted from where the client's surface starts, as a ray on it is.
        let shifted = surface_position_past_edges(&middle, PIXELS, &p, (20, 10)).unwrap();
        assert!((shifted.x - held.x - 20.0).abs() < 1e-6 && (shifted.y - held.y - 10.0).abs() < 1e-6);
    }

    #[test]
    fn a_place_of_the_content_is_found_in_the_quad_and_back() {
        // What the assistant points out is given in the window's own surface and drawn on the
        // quad: the two must be each other's reverse, bar and frame counted, or the ring is
        // not where a press on it lands.
        for pixels in [PIXELS, (400, 900), (1920, 300)] {
            let frame = Frame::of(pixels, &placement(0.0));
            for (x, y) in [(0.0, 0.0), (0.2, 0.375), (0.5, 0.5), (1.0, 1.0)] {
                let (u, v) = frame.quad_at(x, y);
                let (bx, by) = frame.content_at(u, v);
                assert!((bx - x).abs() < 1e-9 && (by - y).abs() < 1e-9, "{pixels:?} ({x}, {y}) -> ({u}, {v}) -> ({bx}, {by})");
            }
            let (u, v) = frame.quad_at(0.5, 0.0);
            assert!(v > 0.0 && (0.0..1.0).contains(&u), "the content's top is under the bar: {v}");
        }
    }

    #[test]
    fn content_coordinates_still_span_the_whole_surface() {
        // The frame shifted where the content sits inside the quad. If `surface_position` and
        // `zone` disagree by even a little, clicks land consistently short of where they were
        // aimed -- which is what happened when the title bar was first added.
        // Both probes sit a hair inside their corner. The corners themselves are the zone
        // boundaries, and which side of one a float lands on is not a property worth asserting.
        let top_left = surface_position(&at_content(PIXELS, 0.001, 0.001), PIXELS, &placement(0.0)).expect("inside");
        assert!(top_left.x < 3.0 && top_left.y < 3.0, "{top_left:?}");
        let bottom_right =
            surface_position(&at_content(PIXELS, 0.999, 0.999), PIXELS, &placement(0.0)).expect("inside");
        assert!(
            bottom_right.x > 1277.0 && bottom_right.y > 798.0,
            "{bottom_right:?}"
        );
    }

    #[test]
    fn the_frame_is_not_forwarded_to_the_client() {
        let f = Frame::of(PIXELS, &placement(0.0));
        let on_border = Hit {
            distance: 2.0,
            u: f.border * 0.5 / f.width(),
            v: 0.5,
            point: DVec3::ZERO,
        };
        assert!(surface_position(&on_border, PIXELS, &placement(0.0)).is_none());
    }

    #[test]
    fn dragging_the_right_edge_out_widens_the_window() {
        let start = placement(0.0);
        let out = resize(Edge::Right, &start, PIXELS, 0.2, 0.0);
        assert!(out.placement.width > start.width);
        assert!(out.pixels.0 > PIXELS.0, "the client should get more buffer");
        // Constant density: this is a resize, not a zoom. Text keeps its angular size and
        // more of it fits, which is the whole distinction from the two-thumb gesture.
        let before = PIXELS.0 as f64 / start.width;
        let after = out.pixels.0 as f64 / out.placement.width;
        assert!(
            (before - after).abs() / before < 0.01,
            "{before} vs {after}"
        );
    }

    #[test]
    fn the_opposite_edge_stays_put() {
        // What separates resizing from scaling. Drag the right edge and the left one must not
        // move, or the window creeps across the sky as you size it.
        let start = placement(0.0);
        let out = resize(Edge::Right, &start, PIXELS, 0.2, 0.0);
        let left_before = start.yaw + (start.width * 0.5) / start.radius;
        let left_after = out.placement.yaw + (out.placement.width * 0.5) / out.placement.radius;
        assert!(
            (left_before - left_after).abs() < 1e-9,
            "{left_before} vs {left_after}"
        );
    }

    #[test]
    fn dragging_the_left_edge_out_also_widens_it() {
        // Leftwards is -dx, and the sign has to survive two negations: the growth, and the
        // direction the centre then moves.
        let start = placement(0.0);
        let out = resize(Edge::Left, &start, PIXELS, -0.2, 0.0);
        assert!(out.placement.width > start.width);
        let right_before = start.yaw - (start.width * 0.5) / start.radius;
        let right_after = out.placement.yaw - (out.placement.width * 0.5) / out.placement.radius;
        assert!((right_before - right_after).abs() < 1e-9);
        assert!(
            out.placement.yaw > start.yaw,
            "growing leftwards moves the centre left"
        );
    }

    #[test]
    fn dragging_the_bottom_down_keeps_the_top_where_it_is() {
        let start = placement(0.0);
        let content_height = start.width / (PIXELS.0 as f64 / PIXELS.1 as f64);
        let out = resize(Edge::Bottom, &start, PIXELS, 0.0, 0.15);
        assert!(out.pixels.1 > PIXELS.1);
        assert_eq!(
            out.placement.width, start.width,
            "the bottom edge is not a width"
        );
        let new_height = out.pixels.1 as f64 / (out.pixels.0 as f64 / out.placement.width);
        let top_before = start.pitch + (content_height * 0.5) / start.radius;
        let top_after = out.placement.pitch + (new_height * 0.5) / out.placement.radius;
        assert!(
            (top_before - top_after).abs() < 1e-3,
            "{top_before} vs {top_after}"
        );
    }

    #[test]
    fn a_corner_drag_changes_both_dimensions() {
        let start = placement(0.0);
        let out = resize(Edge::BottomRight, &start, PIXELS, 0.2, 0.15);
        assert!(out.pixels.0 > PIXELS.0 && out.pixels.1 > PIXELS.1);
    }

    #[test]
    fn a_window_cannot_be_dragged_down_to_nothing() {
        // The frame is the only thing you can grab to undo it, and it shrinks with the window.
        let start = placement(0.0);
        let out = resize(Edge::Right, &start, PIXELS, -100.0, 0.0);
        let angle = 2.0
            * (out.placement.width / 2.0 / out.placement.radius)
                .atan()
                .to_degrees();
        assert!(angle >= MINIMUM_ANGLE_DEG - 0.01, "shrank to {angle} deg");
        assert!(out.pixels.0 >= 160 && out.pixels.1 >= 120);
    }

    #[test]
    fn a_window_cannot_be_dragged_over_the_whole_sky() {
        let start = placement(0.0);
        let out = resize(Edge::Right, &start, PIXELS, 100.0, 0.0);
        let angle = 2.0
            * (out.placement.width / 2.0 / out.placement.radius)
                .atan()
                .to_degrees();
        assert!(angle <= MAXIMUM_ANGLE_DEG + 0.01, "grew to {angle} deg");
    }

    #[test]
    fn a_window_held_at_its_limit_stops_moving_too() {
        // The centre follows how much the window *actually* grew, not how far the drag went.
        // Following the drag instead leaves a window pinned at its minimum sliding sideways
        // for as long as you keep pulling.
        let start = placement(0.0);
        let far = resize(Edge::Right, &start, PIXELS, -100.0, 0.0);
        let further = resize(Edge::Right, &start, PIXELS, -200.0, 0.0);
        assert_eq!(far.placement.yaw, further.placement.yaw);
    }

    #[test]
    fn a_resize_holds_its_distance() {
        // Resizing is not the depth drag. Changing radius here would make the window appear to
        // resize while actually flying towards you.
        let start = placement(0.3);
        for edge in [
            Edge::Left,
            Edge::Right,
            Edge::Bottom,
            Edge::BottomLeft,
            Edge::BottomRight,
        ] {
            let out = resize(edge, &start, PIXELS, 0.1, 0.1);
            assert_eq!(out.placement.radius, start.radius, "{edge:?}");
        }
    }

    #[test]
    fn the_title_bar_is_a_reachable_target() {
        // One degree is roughly 2% of a window's height at this distance, and the ray is
        // head-anchored. A desktop-proportioned bar would be about one degree tall.
        let p = placement(0.0);
        let content_height = p.width / (PIXELS.0 as f64 / PIXELS.1 as f64);
        let bar_height = content_height * Frame::of(PIXELS, &placement(0.0)).bar;
        let angular = 2.0 * (bar_height / 2.0 / p.radius).atan().to_degrees();
        assert!(angular > 2.0, "title bar is only {angular} deg tall");
    }
}

/// **What a ray is on is what is drawn there**: the same windows in the same order for the drawing
/// (`Scene::draw_windows`) and for the pointer ([`aim`]).
#[cfg(test)]
pub(crate) mod drawn_and_pressed {
    use super::*;
    use crate::scene::PopupQuad;
    use crate::state::away_tests::{room, shown_window, Client, Room as TestRoom};
    use crate::window::Placement;

    /// Windows of made-up clients, as the scene collects them: each at `placement`, with nothing
    /// open. In the order the room has them, the last raised last.
    pub(crate) fn windows(room: &mut TestRoom, clients: &mut Vec<Client>, placements: &[(Placement, (u32, u32))]) -> Vec<WindowQuad> {
        use smithay::wayland::seat::WaylandFocus;
        placements
            .iter()
            .enumerate()
            .map(|(id, (placement, pixels))| {
                let mut client = Client::new(room);
                let (_, _, _, window) = shown_window(room, &mut client, 6);
                clients.push(client);
                let surface = window.wl_surface().unwrap().into_owned();
                WindowQuad {
                    window, surface, texture: 0, external: false, pixels: *pixels, origin: (0, 0), buffer: *pixels,
                    crop: [0.0, 1.0, 0.0, 1.0], placement: *placement, focused: false, title: None, icon: None,
                    close_hot: false, id: Some(id), more_hot: false, mark: None, mark_hot: false, more_open: false,
                    on_screen: false, aimed: false, sound: None, mute_hot: false, has_menu: false, menu_hot: false,
                    popups: Vec::new(), xr: Default::default(), fade: 1.0,
                }
            })
            .collect()
    }

    pub(crate) fn popup(of: &WindowQuad, offset: (i32, i32), pixels: (u32, u32)) -> PopupQuad {
        PopupQuad {
            surface: of.surface.clone(), texture: 0, external: false, offset, pixels, crop: [0.0, 1.0, 0.0, 1.0],
            opaque: true, input: None, within: (0, 0),
        }
    }

    fn eye() -> glam::DVec3 {
        crate::scene::eye_centre(glam::DQuat::IDENTITY, &spatiand_render::StereoConfig::default())
    }

    fn at(yaw_deg: f64, pitch_deg: f64) -> Ray {
        let direction = glam::DQuat::from_rotation_z(yaw_deg.to_radians()) * glam::DQuat::from_rotation_y(-pitch_deg.to_radians()) * glam::DVec3::X;
        Ray { origin: eye(), direction }
    }

    #[test]
    fn a_press_on_a_pinned_window_is_not_the_nearer_window_s_behind_it() {
        // A window in the room brought near, and one pinned to the glass over its corner: drawn on
        // top whatever its distance.
        let view = crate::pip::view_of(&spatiand_render::StereoConfig::default());
        let pose = spatiand_render::pip::pose(glam::DQuat::IDENTITY, &view, Default::default(), Default::default(), 1.6, &[]);
        let pinned = Placement { yaw: pose.yaw, pitch: pose.pitch, radius: pose.radius, width: pose.width, facing: Some(pose.facing), pip: true };
        let near = Placement { radius: 1.0, ..Placement::default() };
        let mut room = room();
        let windows = windows(&mut room, &mut Vec::new(), &[(pinned, (1280, 800)), (near, (1280, 800))]);
        let towards = pose.position() - eye();
        let aim = aim(Ray { origin: eye(), direction: towards.normalize() }, &windows);
        assert_eq!(aim.window(), Some(0), "the press went to the window behind the one drawn there");
    }

    #[test]
    fn of_two_windows_at_one_distance_the_one_raised_last_has_the_press() {
        let p = |yaw: f64, pitch: f64| Placement { yaw, pitch, ..Placement::default() };
        let mut room = room();
        let mut wrong = 0;
        for (a, b) in [(p(0.1, 0.0), p(-0.1, 0.0)), (p(-0.1, 0.0), p(0.1, 0.0)), (p(0.1, 0.05), p(-0.1, -0.05)), (p(0.1, -0.05), p(-0.1, 0.05))] {
            let windows = windows(&mut room, &mut Vec::new(), &[(a, (1280, 800)), (b, (1280, 800))]);
            for i in -40..=40 {
                let ray = at(i as f64 * 0.1, i as f64 * 0.07);
                assert!(windows.iter().all(|w| intersect_quad(&ray, w)), "on both");
                wrong += usize::from(aim(ray, &windows).window() != Some(1));
            }
        }
        assert_eq!(wrong, 0, "of 324 presses, on the window under the one drawn there");
    }

    fn intersect_quad(ray: &Ray, window: &WindowQuad) -> bool {
        spatiand_render::intersect_quad(ray, &quad_of(window.pixels, &window.placement)).is_some()
    }

    #[test]
    fn a_window_that_goes_more_than_a_quarter_turn_round_takes_a_press_all_over() {
        // 3840 pixels across, brought near: a hundred degrees and more either side of its middle.
        let pixels = (3840, 1080);
        let placement = Placement { yaw: 0.4, radius: 0.8, width: 2.9, ..Placement::default() };
        let mut room = room();
        let mut all = windows(&mut room, &mut Vec::new(), &[(placement, pixels)]);
        all[0].popups = vec![popup(&all[0], (20, 300), (200, 400))];
        for x in (8..3840).step_by(16) {
            let quad = popup_quad(pixels, &placement, (x - 1, 499), (2, 2));
            let local = quad.orientation.inverse() * (quad.centre - placement.position());
            let (at, _) = crate::window::on_cylinder(placement.radius, local.y, local.z);
            let point = placement.position() + placement.orientation() * at;
            let ray = Ray { origin: eye(), direction: (point - eye()).normalize() };
            let aim = aim(ray, &all);
            assert_eq!(aim.window(), Some(0), "{x} of 3840 across, no press");
            assert_eq!(aim.popup.is_some(), (20..220).contains(&x), "{x} across, on the menu there");
            if aim.popup.is_none() {
                let place = surface_position(&aim.hit.unwrap().1, pixels, &placement).expect("on its picture");
                assert!((place.x - x as f64).abs() < 0.01 && (place.y - 500.0).abs() < 0.01, "{x} across is told as {place:?}");
            }
        }
        // And past its edge there is nothing, all the way round behind.
        for degrees in [125.0, 150.0, 180.0, 210.0, 235.0] {
            assert_eq!(aim(at(0.4f64.to_degrees() + degrees, 0.0), &all).window(), None, "{degrees} degrees round");
        }
    }

    #[test]
    fn the_second_button_on_the_keyboard_is_not_the_window_s_behind_it() {
        let window = Placement { pitch: -0.1, ..Placement::default() };
        let mut room = room();
        let all = windows(&mut room, &mut Vec::new(), &[(window, (1280, 800))]);
        // The keyboard before the window's lower half, nearer.
        let keys = Quad { centre: glam::DVec3::new(1.2, 0.0, -0.25), orientation: glam::DQuat::IDENTITY, width: 0.6, height: 0.2, bend: None };
        let aimed = |pitch: f64| {
            let aim = aim(at(0.0, pitch), &all);
            assert_eq!(aim.window(), Some(0), "the window is there, before the eye or behind the keys");
            (spatiand_render::intersect_quad(&aim.ray, &keys), aim)
        };
        let ((on, over_keys), (off, beside)) = (aimed(-15.0), aimed(-4.0));
        assert!(on.is_some() && off.is_none());
        let goes = |right: Option<(Option<Hit>, &Aim)>, left: Option<(Option<Hit>, &Aim)>| {
            second_press(right.map(|r| r.1), left.map(|l| l.1), &[right.and_then(|r| r.0), left.and_then(|l| l.0)]).map(|a| a.ray)
        };
        // Either thumb alone, on the keyboard and off it.
        assert_eq!(goes(Some((on, &over_keys)), None), None);
        assert_eq!(goes(None, Some((on, &over_keys))), None);
        assert_eq!(goes(Some((off, &beside)), None), Some(beside.ray));
        assert_eq!(goes(None, Some((off, &beside))), Some(beside.ray));
        // Both: it is the right one's, wherever the left one rests.
        assert_eq!(goes(Some((off, &beside)), Some((on, &over_keys))), Some(beside.ray));
        assert_eq!(goes(Some((on, &over_keys)), Some((off, &beside))), None);
        assert_eq!(goes(None, None), None);
    }

    #[test]
    fn a_menu_drawn_over_a_page_inside_the_window_has_the_press() {
        // The page fills the window (`crate::embed`), a menu hangs over it, and its submenu over
        // that: all in the window's own plane, each drawn over the one before.
        let mut room = room();
        let mut wrong = 0;
        for yaw in [0.0, 0.3, 1.1, -2.0] {
            let mut all = windows(&mut room, &mut Vec::new(), &[(Placement { yaw, ..Placement::default() }, (1280, 800))]);
            all[0].popups = vec![popup(&all[0], (0, 0), (1280, 800)), popup(&all[0], (300, 200), (500, 400)), popup(&all[0], (600, 250), (400, 300))];
            for i in 0..200 {
                let (x, y) = (610.0 + (i % 20) as f64 * 9.0, 260.0 + (i / 20) as f64 * 28.0);
                let quad = popup_quad((1280, 800), &all[0].placement, (0, 0), (1280, 800));
                let point = quad.centre + quad.orientation * crate::window::on_cylinder(quad.bend.unwrap().radius, (0.5 - x / 1280.0) * quad.width, (0.5 - y / 800.0) * quad.height).0;
                let ray = Ray { origin: eye(), direction: (point - eye()).normalize() };
                wrong += usize::from(aim(ray, &all).popup.map(|(_, p, _)| p) != Some(2));
            }
        }
        assert_eq!(wrong, 0, "of 800 presses on the submenu, told to something drawn under it");
    }
}
