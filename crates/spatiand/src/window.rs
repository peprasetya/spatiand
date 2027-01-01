//! Where each window lives in the 3D world.
//!
//! Smithay's `Space` handles mapping, stacking and hit-testing in 2D, and there is no reason
//! to reimplement any of that. What it cannot know is that our "screen" is a sphere around
//! the buddy's head. This module holds that extra per-window state and nothing else.
//!
//! Windows are placed on a **cylinder** rather than a true sphere: at a fixed radius, with
//! yaw spread around the viewer and a small pitch, all facing inward. A cylinder keeps
//! vertical lines vertical, which matters a great deal for reading text — on a sphere,
//! windows away from the horizon have to tilt to face you, and tilted text is tiring.

use std::collections::{HashMap, HashSet};

use glam::{DQuat, DVec3};
use smithay::desktop::Window;
use smithay::reexports::wayland_server::backend::ObjectId;
use smithay::reexports::wayland_server::Resource;

/// Where a window sits, in the viewer-centred frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    /// Angle around the viewer, radians. 0 is straight ahead, positive is to the left
    /// (matching the tracker's +Y-is-left convention).
    pub yaw: f64,
    /// Angle above the horizon, radians.
    pub pitch: f64,
    /// Distance from the viewer, metres.
    pub radius: f64,
    /// Width of the window in the world, metres. Height follows from the surface's aspect.
    pub width: f64,
    /// The way the window faces, when it is not turned to face the viewer from where it sits:
    /// `None` for every window in the room, `Some` only for one pinned to the glass, which is flat
    /// to the view and so takes the head's own orientation. See [`spatiand_render::pip`].
    pub facing: Option<DQuat>,
    /// Set for a window pinned to the glass, which is drawn and aimed at without a title bar
    /// and is never where the layout last put it: it is worked out afresh from the head every
    /// frame. See [`crate::pip`].
    pub pip: bool,
}

impl Default for Placement {
    fn default() -> Self {
        Self {
            yaw: 0.0,
            pitch: 0.0,
            // Far enough that the eyes converge comfortably. Closer than about a metre and
            // the vergence/accommodation conflict starts to be felt on a fixed-focus display
            // like this one; much further and the window subtends too little of a 40 degree
            // field to read.
            radius: 2.2,
            // 1.1 m at 2.2 m is about 28 degrees, against one eye's 40. The first attempt used
            // 1.6 m at 2 m -- 44 degrees -- on the theory that a focused window should fill the
            // view. It does: it fills it completely, edges past the field on both sides, and a
            // window whose extent you cannot see is one you cannot aim a pointer at or judge
            // the size of. It also hid the entire world behind it.
            width: 1.1,
            facing: None,
            pip: false,
        }
    }
}

impl Placement {
    /// Position of the window's centre in world space.
    pub fn position(&self) -> DVec3 {
        // +X forward, +Y left, +Z up.
        let horizontal = self.radius * self.pitch.cos();
        DVec3::new(
            horizontal * self.yaw.cos(),
            horizontal * self.yaw.sin(),
            self.radius * self.pitch.sin(),
        )
    }

    /// Orientation that makes the window face the viewer.
    ///
    /// Yaw **and** pitch: a window placed high or low tips to face you, so it is square-on
    /// wherever it sits. The first version turned only in yaw -- a cylinder rather than a
    /// sphere -- on the theory that keeping every window's vertical axis parallel to the
    /// world's keeps text upright. It does, and it also means a window above the horizon is
    /// viewed at an angle and reads as a trapezoid.
    ///
    /// A sphere is the right shape here because tracking is 3DoF: the viewer is always at the
    /// centre and never moves, so "facing the viewer" is unambiguous. That stops being true
    /// the moment a window can be pinned to something in the room, which is a different
    /// feature and a different placement rule.
    pub fn orientation(&self) -> DQuat {
        if let Some(facing) = self.facing {
            return facing;
        }
        // Yaw about up, then pitch about the rotated left axis, so the window's own up stays
        // as close to world-up as facing the viewer allows.
        DQuat::from_axis_angle(DVec3::Z, self.yaw) * DQuat::from_axis_angle(DVec3::Y, -self.pitch)
    }

    /// The radius of the cylinder the window is bent round, or `None` for a window that is flat.
    ///
    /// A window in the room is bent round the buddy, who is the cylinder's axis. One pinned to
    /// the glass is flat: it is small, and flat to the view, and the buddy is not on any axis
    /// that passes through it.
    pub fn bend_radius(&self) -> Option<f64> {
        (!self.pip).then_some(self.radius)
    }
}

/// How far round the buddy one strip of a bent window may turn, radians.
///
/// A window is bent by drawing it as flat strips, each tangent to the cylinder, and with no
/// lighting to show a crease the only thing the strip width has to answer to is the silhouette.
/// A degree and a half is far inside what the optics resolve -- the width of about seventy
/// pixels -- and keeps even a wide window to a few dozen strips.
const STRIP_STEP: f64 = 0.026;
const MAX_STRIPS: usize = 64;

/// How far each strip reaches over its neighbour, metres.
///
/// Strips that meet exactly may not *land* exactly: each has its own transform, so the shared
/// edge is computed twice from slightly different numbers. This is more than the difference and
/// a thirtieth of a pixel at two metres, so it cannot show as a doubled edge on glass. (The
/// larger fault -- both strips fading out over the same pixel -- is the shader's `u_seam`.)
const STRIP_OVERLAP_M: f64 = 0.00005;

/// A point across a window, put on the cylinder the window is bent round.
///
/// `y` is how far across, along the surface, metres and positive to the left like the world's
/// +Y; `z` is how far up, which a vertical cylinder does not change. The answer is relative to
/// the middle of the window in the window's own frame -- +X away from the buddy -- along with
/// the angle the surface has turned there, which is the rotation about the vertical that makes a
/// flat piece lie along it.
///
/// The buddy is the cylinder's axis, `radius` in front of the window's middle, so everything is
/// the same distance from the eye: `x` comes *towards* the buddy by the cylinder's sagitta.
pub fn on_cylinder(radius: f64, y: f64, z: f64) -> (DVec3, f64) {
    let angle = y / radius.max(1e-6);
    (
        DVec3::new(radius * (angle.cos() - 1.0), radius * angle.sin(), z),
        angle,
    )
}

/// One flat piece of a bent surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Strip {
    /// Where its middle is across the surface, along it, in the same terms as
    /// [`on_cylinder`]'s `y`.
    pub y: f64,
    /// How wide the flat piece is. A little more than the arc it stands for, which is what
    /// makes the next strip start exactly where this one stops.
    pub chord: f64,
    /// The part of the surface's own width this covers, `0..1` running rightwards, which is
    /// what a texture is cut by.
    pub from: f64,
    pub to: f64,
}

/// A surface `width` metres across, centred `y` across the window, as the strips it is drawn in.
///
/// Rightwards first, so the texture runs the way it does on a flat quad. Each strip's chord is
/// the full tangent length -- `2 r tan(step / 2)` -- so neighbouring strips meet on the line
/// where their tangents cross rather than leaving a wedge between them or overlapping into one
/// another, which on translucent glass shows up as a bright seam.
pub fn strips(radius: f64, y: f64, width: f64) -> Vec<Strip> {
    let radius = radius.max(1e-6);
    let span = width / radius;
    let count = ((span / STRIP_STEP).ceil() as usize).clamp(1, MAX_STRIPS);
    let step = span / count as f64;
    // Only between strips: a surface one strip wide has nothing to overlap.
    let overlap = if count > 1 { STRIP_OVERLAP_M } else { 0.0 };
    let share = overlap * 0.5 / width.max(1e-6);
    (0..count)
        .map(|i| {
            let from = i as f64 / count as f64;
            let to = (i + 1) as f64 / count as f64;
            Strip {
                y: y + width * (0.5 - (from + to) * 0.5),
                chord: 2.0 * radius * (step * 0.5).tan() + overlap,
                from: (from - share).max(0.0),
                to: (to + share).min(1.0),
            }
        })
        .collect()
}

/// How far above or below the horizon anything may be put, in radians: 89 degrees.
///
/// Pitch does not wrap the way yaw does -- a window taken past vertical ends up facing away
/// from a viewer who, being 3DoF, can only ever be at the centre of the sphere. So there has
/// to be a limit, and it has to be *short of* vertical rather than at it, where the frame a
/// window is built in has no heading left to turn by.
///
/// It was a little over sixty degrees, with a drag and the two-thumb gesture each clamping to
/// a different number of their own, and that was wrong for someone lying down. On your back
/// the ceiling is where you look, and a window asked for there -- brought to you, or dragged
/// up -- stopped a quarter turn short and hung off the bottom of the view. One number now,
/// used by everything that sets a pitch, so no two ways of placing a window can disagree about
/// where it is allowed to go.
pub const PITCH_LIMIT: f64 = 89.0 * std::f64::consts::PI / 180.0;

impl Placement {
    /// Take the window to `radius`, and answer by how much a spot of it is then further from
    /// its middle, as an angle: a window is as many metres wide at any distance, so brought to
    /// half the distance every part of it is twice as far round from its centre.
    ///
    /// For a window held by a spot (`pointer::Drag::Move`): its offsets from the ray times
    /// this, and the spot is still under the pointer. Without it the window grew about its
    /// middle and its title bar left the pointer that was holding it.
    pub fn held_at(&mut self, radius: f64) -> f64 {
        let nearer = self.radius / radius;
        self.radius = radius;
        nearer
    }

    /// Take the window to `radius` with the spot of it at (`yaw`, `pitch`) staying there: what
    /// the pointer is on stays under the pointer.
    pub fn set_radius_about(&mut self, radius: f64, yaw: f64, pitch: f64) {
        let nearer = self.held_at(radius);
        // The short way round: a window either side of straight behind is a few degrees
        // from the ray, not most of a turn.
        let round = (self.yaw - yaw + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
        self.yaw = yaw + round * nearer;
        self.pitch = clamp_pitch(pitch + (self.pitch - pitch) * nearer);
    }
}

/// A pitch kept inside [`PITCH_LIMIT`].
pub fn clamp_pitch(pitch: f64) -> f64 {
    pitch.clamp(-PITCH_LIMIT, PITCH_LIMIT)
}

/// The yaw, and the pitch above the horizon, of wherever `head` is looking. Radians.
///
/// Read from the head's forward and up directions together rather than from Euler angles,
/// because Euler angles fail in exactly the position this is for. Lying on your back and
/// looking straight up, forward is vertical, so the compass heading of forward is undefined:
/// Euler yaw there is whatever the head's roll happens to make it, and anything placed by it
/// would come up spun round in the plane of the ceiling.
///
/// The top of the head does not have that problem -- lying back, it points the way you were
/// facing, reversed. For a head with no roll, forward and up both lie in the one vertical plane
/// that contains the heading, and `up.z * forward.xy - forward.z * up.xy` is exactly the
/// heading's direction at every pitch: all forward when upright, all up when vertical, and the
/// right mixture in between. With some roll it is the nearest heading. Roll itself is left out
/// on purpose: something that tilted with a tilted head would stay crooked in the room once the
/// head straightened, and the buddy confirmed that would be disorienting.
///
/// Used for menus opening and for a window being brought to you, so the two always agree.
pub fn facing(head: DQuat) -> (f64, f64) {
    let forward = head * DVec3::X;
    let up = head * DVec3::Z;
    // That mixture is exact only without roll. Lying on one side (roll near a right angle) `up`
    // is level and points sideways, so the mixture alone turned the heading up to a right angle
    // away, and to nothing at all -- world zero -- when looking level. So each of the two
    // directions is trusted by how level `forward` is: forward's own heading while it has one,
    // the top of the head's as forward nears vertical. Without roll the two are the same
    // direction, so nothing changes there.
    let level = forward.truncate();
    // Forward alone up to sixty degrees of tilt; handed over to the top of the head by 84.
    let weight = ((level.length() - 0.1) / 0.4).clamp(0.0, 1.0);
    let by_forward = level.normalize_or_zero();
    let by_up = (-forward.z * up.truncate()).normalize_or_zero();
    let mut heading = weight * by_forward + (1.0 - weight) * by_up;
    if heading.length_squared() < 1e-12 {
        heading = up.z * level - forward.z * up.truncate();
    }
    let yaw = heading.y.atan2(heading.x);
    let pitch = clamp_pitch(forward.z.clamp(-1.0, 1.0).asin());
    (yaw, pitch)
}

/// `placement`, moved to the middle of where `head` is looking.
///
/// For bringing a window to the buddy. Only the direction changes -- size and distance are the
/// buddy's choices and stay as they were. Centred vertically as well as horizontally: the
/// horizon is in front of you sitting up and out of sight lying down, and a window asked for is
/// wanted where you are looking.
pub fn brought_here(placement: Placement, head: DQuat) -> Placement {
    let (yaw, pitch) = facing(head);
    Placement {
        yaw,
        pitch,
        ..placement
    }
}

/// How big a point of a window is in the room, metres: **one size for every window**, so that a
/// window's size in the room says how big it is to its application, and only its distance makes
/// it look bigger or smaller. 1280 points are 1.1 m, `Placement::default`'s width (about 28
/// degrees at its 2.2 m).
///
/// It used to be each window's own: every window opened 1.1 m wide whatever it drew, and a pinch
/// made it wider without telling the application, so two windows of one size to their
/// applications could be any sizes in the room, and a window's size said nothing of its own.
pub const METRES_PER_POINT: f64 = 1.1 / 1280.0;

/// Whether two windows overlap as seen from the buddy, whatever their distances.
fn overlap(a: &Placement, b: &Placement) -> bool {
    let half = |p: &Placement| (p.width * 0.5 / p.radius.max(0.1)).atan();
    let dyaw = (a.yaw - b.yaw + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
    let dpitch = a.pitch - b.pitch;
    dyaw.abs() < half(a) + half(b) && dpitch.abs() < (half(a) + half(b)) * 0.8
}

/// What one placing, or one bringing to the front, moved back: each window it moved, with its
/// distance before and after, in metres.
type Moved = Vec<(usize, f64, f64)>;

/// Per-window spatial state, alongside Smithay's `Space`.
#[derive(Debug, Default)]
pub struct WindowLayout {
    /// How far above the horizon the buddy is looking, radians: where a new window opens, so
    /// that it opens in the middle of the view and not on a horizon they are looking away from.
    pub view_pitch: f64,
    placements: HashMap<usize, Placement>,
    focused: Option<usize>,
    next_id: usize,
    ids: HashMap<ObjectId, usize>,
    /// How tall each window's content was last time anyone looked, in metres.
    ///
    /// Only for [`apply_resize_anchors`], which needs to know that a shape *changed* rather
    /// than what it is now. Kept here rather than derived because the previous value is gone
    /// by the time the new buffer has been committed.
    heights: HashMap<usize, f64>,
    /// Windows put away with the title bar's hide button. They go on running -- a hidden music
    /// player goes on playing -- and are neither drawn nor pointed at until the window list
    /// brings them back.
    hidden: HashSet<usize>,
    /// Windows pinned to the glass: picture in picture. They are not in the room at all while
    /// they are -- the layout still remembers where they were, and puts them back there when
    /// they are let go, because a pin is a temporary thing.
    pinned: Vec<usize>,
    /// Windows that have already been taken for picture in picture by what they say about
    /// themselves, so that letting one go is not undone the next frame by the same title.
    /// Cleared when the window stops saying it, which is what lets a browser's next one be
    /// recognised.
    recognised: HashSet<usize>,
    /// The last window placed or brought to the front, and what that moved back: put away straight
    /// after, those go back where they were. A Mac's windows all arrive and are put away at once,
    /// only to be listed, and each moved back what was on show.
    moved_back_for: Option<(usize, Moved)>,
    /// What each window's placing moved back, given back when it goes ([`Self::leave`]). The
    /// owner, 2026-12-23: "give the distance back when the newest window closes."
    took: HashMap<usize, Moved>,
    /// Buffer pixels to a point, for windows whose surface is in pixels of a denser screen: a
    /// Mac's own windows, captured on a Retina display. Not here is one.
    pixels_per_point: HashMap<usize, f64>,
    /// Windows that are the room ([`Self::set_room`]): no place among the windows, so they move
    /// none and none moves for them.
    rooms: HashSet<usize>,
    /// How many times a window was put somewhere by [`Self::set`].
    put: u64,
}

impl WindowLayout {
    /// Give a newly mapped window a slot.
    ///
    /// **Directly in front of the buddy**, at whatever yaw they are currently facing. The
    /// first attempt fanned windows out from world-zero, alternating left and right, so that
    /// two windows never overlapped -- which meant a newly launched app could appear anywhere
    /// in a 100 degree spread, behind you if you had turned round, and had to be hunted for.
    ///
    /// Overlap is the better problem: a window you can see and have to move is much easier to
    /// deal with than one you cannot find. `view_yaw` comes from the tracker via
    /// [`crate::state::Spatiand::spawn_yaw`].
    pub fn place(&mut self, window: &Window, view_yaw: f64) -> Placement {
        let id = self.id_for(window);
        self.place_as(id, view_yaw)
    }

    fn place_as(&mut self, id: Option<usize>, view_yaw: f64) -> Placement {
        // One already the room is put where a window would open, and moves none.
        let placement = if id.is_some_and(|id| self.rooms.contains(&id)) {
            self.opening(view_yaw)
        } else {
            let before = self.radii();
            let placement = self.room_for_new(view_yaw);
            if let Some(id) = id {
                let moved = self.moved_since(&before, id);
                self.took.insert(id, moved.clone());
                self.moved_back_for = Some((id, moved));
            }
            placement
        };
        if let Some(id) = id {
            self.placements.insert(id, placement);
            if self.focused.is_none() {
                self.focused = Some(id);
            }
        }
        placement
    }

    /// Where a window opens looking along `view_yaw`: in the middle of the view, at the standard
    /// distance.
    fn opening(&self, view_yaw: f64) -> Placement {
        Placement { pitch: clamp_pitch(self.view_pitch), yaw: view_yaw, ..Placement::default() }
    }

    /// Where a new window goes, looking along `view_yaw`: in the middle of the view, **at the
    /// standard distance**, and what would be in front of it there moves back behind it.
    fn room_for_new(&mut self, view_yaw: f64) -> Placement {
        // It was fanned out -- straight ahead, then left, then right -- which looked random from
        // where the buddy sat. Then it went as near as the nearest window it covered, so with
        // every window pushed far away a new one opened far away too. Now it opens where they
        // are looking, at the distance a window opens at, and only the windows it would be
        // hidden by are moved: those overlapping it no further away than it is go a step
        // behind it; the others stay where they are.
        let placement = self.opening(view_yaw);
        // What is moved back may in turn be in front of, or level with, another window behind
        // it that it overlaps, which then goes a step behind it too -- so none lands where
        // another already was. One pass, nearest first: a window goes a step behind each
        // window that was moved (or is the new one), overlaps it, and was not behind it to
        // begin with. Windows nothing moved in front of stay where they are, side by side at
        // one distance or not.
        let mut order: Vec<(usize, f64)> = self
            .placements
            .iter()
            .filter(|(id, p)| !self.hidden.contains(id) && !self.rooms.contains(id) && !p.pip)
            .map(|(id, p)| (*id, p.radius))
            .collect();
        order.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        let mut fronts = vec![(placement, f64::NEG_INFINITY)];
        for (id, was) in order {
            let Some(mut p) = self.placements.get(&id).copied() else { continue };
            let need = fronts
                .iter()
                .filter(|(f, f_was)| *f_was <= was && overlap(f, &p))
                .map(|(f, _)| f.radius + Self::STEP_BACK)
                .fold(f64::NEG_INFINITY, f64::max);
            if need > p.radius + 1e-9 {
                p.radius = need;
                self.placements.insert(id, p);
                fronts.push((p, was));
            }
        }
        placement
    }

    /// Bring a window that is already in the room to the front where it now is (its yaw and
    /// pitch already set): called from the list, or opened again. Its distance is kept when
    /// nothing is in front of it.
    pub fn bring_to_front(&mut self, window: &Window) {
        let Some(id) = self.id_of(window) else { return };
        let Some(placement) = self.placements.get(&id).copied() else { return };
        if placement.pip || self.rooms.contains(&id) {
            return;
        }
        let before = self.radii();
        if let Some(radius) = self.make_room(&placement, Some(id)) {
            self.placements.insert(id, Placement { radius, ..placement });
        }
        self.moved_back_for = Some((id, self.moved_since(&before, id)));
    }

    fn radii(&self) -> Vec<(usize, f64)> {
        self.placements.iter().map(|(id, p)| (*id, p.radius)).collect()
    }

    /// The windows, but `id`, that are no longer at the distance `before` gives them.
    fn moved_since(&self, before: &[(usize, f64)], id: usize) -> Moved {
        before
            .iter()
            .filter(|(other, _)| *other != id)
            .filter_map(|(other, was)| {
                let now = self.placements.get(other)?.radius;
                (now != *was).then_some((*other, *was, now))
            })
            .collect()
    }

    /// The windows an action moved back come forward again by what it took, nearest first: to
    /// where they were, or by as much where something has moved them since. One that would then
    /// stand level with a window on show that it overlaps, or pass one, stays where it is.
    fn return_distance(&mut self, mut moved: Moved) {
        let radius = |layout: &Self, id: usize| layout.placements.get(&id).map_or(f64::MAX, |p| p.radius);
        moved.sort_by(|a, b| radius(self, a.0).total_cmp(&radius(self, b.0)).then(a.0.cmp(&b.0)));
        for (other, before, after) in moved {
            let Some(p) = self.placements.get(&other).copied() else { continue };
            let to = if p.radius == after { before } else { p.radius - (after - before) };
            if to >= p.radius - 1e-9 {
                continue;
            }
            let there = Placement { radius: to, ..p };
            let (near, far) = (to - Self::STEP_BACK, (to + Self::STEP_BACK).max(p.radius));
            if self.overlapping(&there, Some(other)).iter().any(|(_, r)| *r > near + 1e-9 && *r < far - 1e-9) {
                continue;
            }
            self.placements.insert(other, there);
        }
    }

    /// The distance for a window put at `placement` to be in front of every window on show
    /// that it covers, those being moved back to make room; nothing when it covers none.
    ///
    /// **As near as the nearest of them, which goes back a step** -- and not a step nearer
    /// than it, as it was: each window opened came that much closer than the last, until
    /// they were in the buddy's face.
    fn make_room(&mut self, placement: &Placement, except: Option<usize>) -> Option<f64> {
        let mut covered = self.overlapping(placement, except);
        if covered.is_empty() {
            return None;
        }
        covered.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        let radius = covered[0].1.max(Self::NEAREST);
        // Each one behind the one before it by at least a step, so two never share a place.
        let mut behind = radius;
        for (id, _) in covered {
            if let Some(p) = self.placements.get_mut(&id) {
                p.radius = p.radius.max(behind + Self::STEP_BACK);
                behind = p.radius;
            }
        }
        Some(radius)
    }

    /// The windows on show that overlap one put at `placement`, as seen from the buddy, with
    /// their distances.
    fn overlapping(&self, placement: &Placement, except: Option<usize>) -> Vec<(usize, f64)> {
        self.placements
            .iter()
            .filter(|(id, p)| Some(**id) != except && !self.hidden.contains(id) && !self.rooms.contains(id) && !p.pip)
            .filter(|(_, p)| overlap(p, placement))
            .map(|(id, p)| (*id, p.radius))
            .collect()
    }

    /// Say how many buffer pixels make a point of this window's surface (a Mac's own window
    /// captured on a Retina display: 2).
    pub fn set_pixels_per_point(&mut self, window: &Window, scale: f64) {
        if let Some(id) = self.id_of(window) {
            self.pixels_per_point.insert(id, scale.max(0.1));
        }
    }

    /// How far a window covered by one brought to the front goes back, in metres.
    const STEP_BACK: f64 = 0.3;
    /// Nearer than this a window is uncomfortable to look at (see `Placement::default`).
    const NEAREST: f64 = 1.3;

    pub fn get(&self, window: &Window) -> Option<Placement> {
        let key = Self::key(window)?;
        self.ids
            .get(&key)
            .and_then(|id| self.placements.get(id))
            .copied()
    }

    /// Put a window where the buddy moved it, or made it, by hand -- or where the room brought it
    /// at his asking. It is left there: what a window that goes had moved back is not given back
    /// to it.
    ///
    /// One that has gone is put nowhere: what still held it as it closed gave it a number anew and
    /// a place with no window in it, for good. A window gets its number from [`Self::place`] alone.
    pub fn set(&mut self, window: &Window, placement: Placement) {
        if let Some(id) = self.id_of(window) {
            self.put = self.put.wrapping_add(1);
            self.set_as(id, placement);
        }
    }

    /// Changes each time a window is put somewhere by [`Self::set`].
    pub fn times_put(&self) -> u64 {
        self.put
    }

    /// How large a window's content is in the room, metres across and up, as its application last
    /// drew it ([`apply_resize_anchors`]); none for one that has drawn nothing yet.
    pub fn size_of(&self, window: &Window) -> Option<(f64, f64)> {
        let id = self.id_of(window)?;
        Some((self.placements.get(&id)?.width, *self.heights.get(&id)?))
    }

    /// Turn a window to where its edges stay as it is pulled larger or smaller by one of them
    /// (`pointer::PointerState::hold_edge`): his own doing, and no putting elsewhere of the window.
    pub fn turn_to(&mut self, window: &Window, yaw: f64, pitch: f64) {
        let Some(id) = self.id_of(window) else { return };
        let Some(placement) = self.placements.get(&id).copied() else { return };
        if (placement.yaw, placement.pitch) != (yaw, pitch) {
            self.set_as(id, Placement { yaw, pitch, ..placement });
        }
    }

    fn set_as(&mut self, id: usize, placement: Placement) {
        self.placements.insert(id, placement);
        self.owe_nothing(id);
    }

    /// Nothing that moved `id` back is to be given back to it any more.
    fn owe_nothing(&mut self, id: usize) {
        for moved in self.took.values_mut().chain(self.moved_back_for.as_mut().map(|(_, moved)| moved)) {
            moved.retain(|(other, ..)| *other != id);
        }
    }

    /// Take a window's place in the room away and keep its number: the window inside another's
    /// place (`crate::embed`), which is drawn and heard as part of that one, while what is
    /// keyed by its number -- its sound above all -- goes on. `place` gives it one again.
    pub fn unplace(&mut self, window: &Window) {
        if let Some(id) = self.id_of(window) {
            self.leave(id);
        }
    }

    /// A window leaves the windows -- it has gone, or it is inside another's place now -- and
    /// what its placing moved back comes forward again ([`Self::return_distance`]).
    fn leave(&mut self, id: usize) {
        self.placements.remove(&id);
        self.hidden.remove(&id);
        self.pinned.retain(|p| *p != id);
        if self.focused == Some(id) {
            self.focused = self.placements.keys().copied().next();
        }
        self.moved_back_for.take_if(|(last, _)| *last == id);
        self.owe_nothing(id);
        if let Some(moved) = self.took.remove(&id) {
            self.return_distance(moved);
        }
    }

    pub fn remove(&mut self, window: &Window) {
        let Some(key) = Self::key(window) else {
            return;
        };
        if let Some(id) = self.ids.remove(&key) {
            self.forget(id);
        }
    }

    /// Everything of a window that has gone. What its placing moved back comes forward again, as
    /// a window that opens over another and closes leaves that one where it stood.
    fn forget(&mut self, id: usize) {
        self.leave(id);
        self.recognised.remove(&id);
        self.pixels_per_point.remove(&id);
        self.heights.remove(&id);
        self.rooms.remove(&id);
    }

    /// Put a window away, or bring it back. Only its visibility: it keeps its place.
    pub fn set_hidden(&mut self, window: &Window, hidden: bool) {
        if let Some(id) = self.id_of(window) {
            if hidden {
                self.hidden.insert(id);
                self.give_back(id);
            } else {
                self.hidden.remove(&id);
            }
        }
    }

    /// What placing `id`, or bringing it to the front, moved back goes back where it was, when
    /// that was the last thing done. Its placing's is not given back again when it goes.
    fn give_back(&mut self, id: usize) {
        if let Some((_, moved)) = self.moved_back_for.take_if(|(last, _)| *last == id) {
            if self.took.get(&id) == Some(&moved) {
                self.took.remove(&id);
            }
            self.return_distance(moved);
        }
    }

    /// Say whether a window is the room ([`crate::xr::XrState::is_environment`]: a page's WebXR
    /// session, a game through the OpenXR runtime, a film's sky), from the commit its layer takes
    /// effect at. The room has no place among the windows: it moves none, and none is moved for
    /// it or put behind it.
    ///
    /// **It is placed before anything says what it is**, as every new window is, and that moved
    /// back what it opened over; that comes forward again the moment it is the room, and not only
    /// when it goes. A page's WebXR session left the browser's own window 0.3 m further away every
    /// time: the session's window opened over it.
    ///
    /// One that is the room no longer stands where it was put, moving none (`settle`).
    pub fn set_room(&mut self, window: &Window, room: bool) {
        if let Some(id) = self.id_of(window) {
            self.set_room_as(id, room);
        }
    }

    fn set_room_as(&mut self, id: usize, room: bool) {
        if room {
            if self.rooms.insert(id) {
                self.moved_back_for.take_if(|(last, _)| *last == id);
                if let Some(moved) = self.took.remove(&id) {
                    self.return_distance(moved);
                }
            }
        } else if self.rooms.remove(&id) {
            self.settle(id);
        }
    }

    /// Bring a window put away while its application was the room back where it stood, moving
    /// none (`settle`): the room moved nothing meanwhile, so after a page's WebXR session
    /// every window stands where it stood before it. (A window the buddy calls back from the list
    /// comes in front of what is there instead: `bring_to_front`.)
    pub fn bring_back(&mut self, window: &Window) {
        if let Some(id) = self.id_of(window) {
            self.bring_back_as(id);
        }
    }

    fn bring_back_as(&mut self, id: usize) {
        self.hidden.remove(&id);
        self.settle(id);
    }

    /// Leave a window where it is unless a window on show stands in its place -- overlaps it,
    /// less than a step nearer or further -- as one opened meanwhile may; then it goes a step
    /// behind, as often as it takes. Nothing else moves.
    fn settle(&mut self, id: usize) {
        let Some(mut placement) = self.placements.get(&id).copied() else { return };
        if placement.pip || self.hidden.contains(&id) || self.rooms.contains(&id) {
            return;
        }
        let others = self.overlapping(&placement, Some(id));
        while let Some(there) = others
            .iter()
            .map(|(_, radius)| *radius)
            .filter(|radius| (radius - placement.radius).abs() < Self::STEP_BACK - 1e-9)
            .reduce(f64::max)
        {
            placement.radius = there + Self::STEP_BACK;
        }
        self.placements.insert(id, placement);
    }

    pub fn is_hidden(&self, window: &Window) -> bool {
        self.id_of(window).is_some_and(|id| self.hidden.contains(&id))
    }

    /// Pin a window to the glass, or let it go back to where it was in the room.
    ///
    /// A pinned window is also brought out of hiding: pinning is a way of saying "I want to see
    /// this", and a pin that stays invisible is not one.
    pub fn set_pinned(&mut self, window: &Window, pinned: bool) {
        let Some(id) = self.id_of(window) else {
            return;
        };
        self.pinned.retain(|p| *p != id);
        if pinned {
            self.pinned.push(id);
            self.hidden.remove(&id);
        }
    }

    pub fn is_pinned(&self, window: &Window) -> bool {
        self.id_of(window).is_some_and(|id| self.pinned.contains(&id))
    }

    /// Which place in the pinned order this window has, if it is pinned: the first to be
    /// pinned has zero. Windows share the corner in this order.
    pub fn pin_slot(&self, window: &Window) -> Option<usize> {
        let id = self.id_of(window)?;
        self.pinned.iter().position(|p| *p == id)
    }

    /// Note that a window does or does not currently say it is picture in picture, and report
    /// whether it has just started to.
    ///
    /// Only the *change* is news. A window that says so every frame is pinned once, so that
    /// letting it go -- which is the buddy's call -- sticks.
    pub fn note_says_pip(&mut self, window: &Window, says: bool) -> bool {
        let Some(id) = self.id_of(window) else {
            return false;
        };
        if says {
            self.recognised.insert(id)
        } else {
            self.recognised.remove(&id);
            false
        }
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        Self::key(window).and_then(|k| self.ids.get(&k).copied()) == self.focused
    }

    /// The window in use. Not one that has gone, as for [`Self::set`]: nobody had the keyboard then.
    pub fn focus(&mut self, window: &Window) {
        if let Some(id) = self.id_of(window) {
            self.focused = Some(id);
        }
    }

    /// Where the focused window sits, if there is one.
    /// Which window has the keyboard, by the number the shell knows it by.
    pub fn focused_id(&self) -> Option<usize> {
        self.focused
    }

    pub fn focused_placement(&self) -> Option<Placement> {
        self.placements.get(&self.focused?).copied()
    }

    /// Turn the whole room about the buddy, keeping every relative bearing.
    ///
    /// Used by recentring. Everything moves together, so what was to the left of what stays to
    /// the left of it; only which way the whole arrangement faces changes.
    pub fn rotate_all(&mut self, yaw: f64, pitch: f64) {
        for placement in self.placements.values_mut() {
            placement.yaw += yaw;
            // Clamped, because pitch is not an angle that wraps: a window pushed past
            // vertical would face away from a viewer who can only be at the centre.
            placement.pitch = clamp_pitch(placement.pitch + pitch);
        }
    }

    pub fn len(&self) -> usize {
        self.placements.len()
    }

    pub fn is_empty(&self) -> bool {
        self.placements.is_empty()
    }

    /// The slot for a window, creating one if it has none.
    ///
    /// `None` only for a window with no toplevel, which xdg_shell does not produce and which
    /// there is no XWayland here to produce either. Returning it rather than inventing a
    /// shared fallback slot is the point: a fallback is how every keyless window ends up in
    /// the same place, which is the bug this whole function just had.
    /// This window's stable id, if it has one. The same number the audio engine keys a
    /// window's sink on, so the two cannot drift apart.
    pub fn id_of(&self, window: &Window) -> Option<usize> {
        Self::key(window).and_then(|k| self.ids.get(&k).copied())
    }

    fn id_for(&mut self, window: &Window) -> Option<usize> {
        let key = Self::key(window)?;
        if let Some(id) = self.ids.get(&key) {
            return Some(*id);
        }
        let id = self.next_id;
        self.next_id += 1;
        self.ids.insert(key, id);
        Some(id)
    }

    /// A stable identity for a window. `Window` is not `Hash`, and its underlying surface id
    /// is what actually persists for the window's lifetime.
    /// What identifies a window, for as long as it exists.
    ///
    /// The `ObjectId` itself, never a string made from it. This was
    /// `format!("{:?}", surface.id())`, and with smithay built on libwayland -- which is what
    /// `use_system_lib` selects -- that Debug format is `ObjectId(wl_surface@12)`: interface
    /// and object id, and nothing else. Wayland object ids are numbered **per client**, so two
    /// applications each get a `wl_surface@12` and the two strings are identical.
    ///
    /// The consequence was not subtle. Two windows hashed to one slot, so the second
    /// overwrote the first's placement and both drew as a single quad in one spot, with a
    /// click cycling between them -- reported, exactly, as Wi-Fi and Bluetooth landing on the
    /// same 3D object and rotating. `ObjectId`'s own `Eq` is documented to compare equal only
    /// for the same object from the same client, which is the guarantee wanted here.
    /// What identifies a window here.
    ///
    /// Its surface, not its xdg toplevel. An X11 window has no toplevel, so asking for one
    /// gave it no key, no id and therefore no placement — and a window with no placement is
    /// dropped by the scene *after* its texture has been imported. Every X11 window ran,
    /// mapped, negotiated a surface, committed buffers we were holding, and was thrown away
    /// one step from being drawn.
    ///
    /// It cost the same mistake four times in four places to learn the lesson: anything that
    /// asks a window for its toplevel is asking "are you a Wayland window", and the answer is
    /// only ever used to exclude X11 ones by accident.
    ///
    /// `None` before XWayland has associated a surface, which is why an X11 window is placed
    /// when that happens rather than when it is mapped.
    fn key(window: &Window) -> Option<ObjectId> {
        use smithay::wayland::seat::WaylandFocus;
        window.wl_surface().map(|s| s.id())
    }
}

/// Keep a nominated edge still when a surface changes shape.
///
/// A surface has one position and its height follows from its buffer's aspect, so a client
/// that commits a shorter buffer shrinks about its middle. For a media player's window
/// becoming a transport bar -- same width, a fifth the height -- that leaves the bar floating
/// in the centre of the view with film above it and below it, where what a person expects is
/// the bar where the bottom of the window was, the way it works on a screen.
///
/// `spatiand_xr_surface_v1.set_resize_anchor` says which edge means something, and this moves
/// the placement so that edge does not move. Deliberately a change to where the window *is*,
/// like the head-locked pass: the pointer, a drag and the pixels all have to agree about it.
///
/// Run every frame from the backend, because the only way to notice a shape change is to have
/// seen the shape before. It also gives each window its width in the room from its width in
/// points, so a window the application makes wider is wider in the room.
pub fn apply_resize_anchors(state: &mut crate::state::Spatiand) {
    use smithay::backend::renderer::utils::with_renderer_surface_state;
    use smithay::wayland::seat::WaylandFocus;

    // Collected first: the loop reads `state.space` and the adjustment writes `state.layout`.
    let mut moves: Vec<(Window, Placement, f64)> = Vec::new();
    for window in state.space.elements() {
        let Some(surface) = window.wl_surface() else {
            continue;
        };
        let anchor = crate::xr::state_of(&surface).resize_anchor;
        let Some(size) = with_renderer_surface_state(&surface, |s| s.surface_size()).flatten()
        else {
            continue;
        };
        // One of the Mac's own being pulled by an edge is the shape it is pulled to until its real
        // window follows, as it is drawn (`scene::collect_windows`).
        #[cfg(target_os = "macos")]
        let size = {
            let (w, h) = crate::mac::shape_while_resizing(&surface, (size.w.max(1) as u32, size.h.max(1) as u32));
            smithay::utils::Size::<i32, smithay::utils::Logical>::from((w as i32, h as i32))
        };
        // (The window's part of it, where it says what hangs beside its window.)
        let size: smithay::utils::Size<i32, smithay::utils::Logical> = crate::scene::window_size(&surface, (size.w, size.h)).into();
        let Some(placement) = state.layout.get(window) else {
            continue;
        };
        let id = match state.layout.id_of(window) {
            Some(id) => id,
            None => continue,
        };
        let width_was = placement.width;
        let mut placement = placement;
        // **As big in the room as it is to its application**: its points at one size for every
        // window ([`METRES_PER_POINT`]). A window pinned to the glass is sized by the pin.
        if !placement.pip && !state.layout.is_pinned(window) && size.w > 16 {
            let per_point = state
                .layout
                .pixels_per_point
                .get(&id)
                .copied()
                .or_else(|| state.app_id_of(window).and_then(|app| crate::remote::pixels_per_point(&app)))
                .unwrap_or(1.0);
            let width = size.w as f64 / per_point * METRES_PER_POINT;
            placement.width = width;
        }
        let aspect = size.w as f64 / size.h.max(1) as f64;
        let now = placement.width / aspect.max(0.01);
        let was = state.layout.heights.get(&id).copied();
        // The first sighting only records. There is no previous shape to hold an edge of, and
        // guessing one would move a window the moment it appeared.
        if let Some(was) = was {
            let grew = now - was;
            if grew.abs() > 1e-6 && anchor != crate::xr::ResizeAnchor::Centre {
                // Small-angle: the quad faces the buddy at a fixed radius, so a rise of d
                // metres is d/radius radians of pitch. At the sizes involved -- a few degrees
                // -- the error against the exact answer is far below what anyone can see.
                placement.pitch =
                    clamp_pitch(placement.pitch + anchor.drift() * grew / placement.radius.max(0.01));
                log::info!(
                    "a surface changed height {was:.3} -> {now:.3} m with a {anchor:?} anchor; \
                     moved it {:.1} deg",
                    (anchor.drift() * grew / placement.radius.max(0.01)).to_degrees()
                );
                moves.push((window.clone(), placement, now));
                continue;
            }
        }
        // The width as well as the height: a window made only wider has the height it had, and
        // its new width went unstored whenever nothing else changed.
        if was != Some(now) || placement.width != width_was {
            moves.push((window.clone(), placement, now));
        }
    }
    // The window's own size followed, which is no move by hand (`WindowLayout::set`).
    for (window, placement, height) in moves {
        if let Some(id) = state.layout.id_of(&window) {
            state.layout.heights.insert(id, height);
            state.layout.placements.insert(id, placement);
        }
    }
}

// --- where a new window opens, and saying so when that is out of view ---
//
// The same on every platform: each frame loop hands the head to
// [`crate::state::Spatiand::aim_new_windows`], which does both.

/// How long after a finger was last wanted (SpatiKey's card) new windows still open where the
/// buddy was looking when it was asked for: the window the asking opens (a locked profile
/// unlocked with Touch ID on the Mac) comes a few seconds after the finger.
pub const HELD_AFTER_FINGER: std::time::Duration = std::time::Duration::from_secs(10);
/// No window is announced in the room's first seconds, while those it had come back.
const SETTLING: std::time::Duration = std::time::Duration::from_secs(20);
/// A window that has not drawn anything this long after it was made is not waited for.
const WAITED: std::time::Duration = std::time::Duration::from_secs(60);
/// How long the card saying where one opened stays.
const SAID_FOR: std::time::Duration = std::time::Duration::from_secs(5);

/// Where new windows open, and the new windows still to be looked for once they draw.
#[derive(Debug)]
pub struct NewWindows {
    /// The head's yaw and pitch held while a finger is wanted, from when it was last asked for.
    held: Option<(f64, f64)>,
    /// Whether the finger was being asked for at the last look: a new asking is its rising edge.
    asking: bool,
    /// A window has been placed where it was held, since the asking ended: that was what the
    /// touch opened, and what opens after it opens where the head is.
    spent: bool,
    /// Windows placed, by id, and when: looked for in view once they have something to show.
    waiting: Vec<(usize, std::time::Instant)>,
    began: std::time::Instant,
}

impl Default for NewWindows {
    fn default() -> Self {
        Self { held: None, asking: false, spent: false, waiting: Vec::new(), began: std::time::Instant::now() }
    }
}

impl NewWindows {
    /// Where a new window opens this frame, given the head's yaw and pitch (radians), whether a
    /// finger is wanted or was a moment ago (`hold`) and whether it is being asked for now
    /// (`asking`): the head, or while it is held, the head as it was when the finger was asked
    /// for -- he turns to the Mac's sensor, and what the touch opens is to open where he asked
    /// for it, not where the Mac is.
    ///
    /// **Each asking takes the aim afresh** (a second one, turned 90 degrees away, opened where
    /// the first was asked), and **once one window has been placed after the asking, the hold
    /// is let go**: an unrelated launch in the seconds after a touch opened at the old spot.
    pub fn aim(&mut self, hold: bool, asking: bool, yaw: f64, pitch: f64) -> (f64, f64) {
        if !hold {
            self.held = None;
            self.asking = false;
            self.spent = false;
            return (yaw, pitch);
        }
        if asking && !self.asking {
            self.held = Some((yaw, pitch));
            self.spent = false;
        }
        self.asking = asking;
        if self.spent {
            return (yaw, pitch);
        }
        *self.held.get_or_insert((yaw, pitch))
    }

    /// A window was placed: to be looked for once it draws. Not in the room's first seconds.
    /// Placed where the aim was held, after the asking, it spends the hold.
    pub fn placed(&mut self, id: usize) {
        if self.held.is_some() && !self.asking {
            self.spent = true;
        }
        if self.began.elapsed() >= SETTLING {
            self.waiting.push((id, std::time::Instant::now()));
        }
    }

    /// The windows still waited for, ids; those waited for too long are let go.
    pub fn waiting(&mut self) -> Vec<usize> {
        self.waiting.retain(|(_, at)| at.elapsed() < WAITED);
        self.waiting.iter().map(|(id, _)| *id).collect()
    }

    /// The window has been looked for (it drew, or it went).
    pub fn done(&mut self, id: usize) {
        self.waiting.retain(|(w, _)| *w != id);
    }
}

/// Where a window is, seen from the head.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seen {
    InView,
    Left,
    Right,
    Behind,
}

/// Where a window at `placement` is from a head facing `yaw`, `pitch` (radians) with a field of
/// `fov_deg` (across, up): in view when its middle, or a quarter of its width past it, is in the
/// field; else to the left, the right, or behind (more than 120 degrees round).
pub fn seen_from(yaw: f64, pitch: f64, placement: &Placement, fov_deg: (f64, f64)) -> Seen {
    let turn = std::f64::consts::TAU;
    let dyaw = (placement.yaw - yaw + std::f64::consts::PI).rem_euclid(turn) - std::f64::consts::PI;
    let dpitch = placement.pitch - pitch;
    let half_width = (placement.width * 0.5).atan2(placement.radius.max(0.1));
    let across = fov_deg.0.to_radians() * 0.5 + half_width * 0.5;
    let up = fov_deg.1.to_radians() * 0.5 + half_width * 0.25;
    if dyaw.abs() <= across && dpitch.abs() <= up {
        Seen::InView
    } else if dyaw.abs() > 120f64.to_radians() {
        Seen::Behind
    } else if dyaw > 0.0 {
        // Positive yaw is to the left.
        Seen::Left
    } else {
        Seen::Right
    }
}

/// The card's words for a window named `title` that opened where it is `seen`; None in view.
pub fn opened_words(title: &str, seen: Seen) -> Option<String> {
    let place = match seen {
        Seen::InView => return None,
        Seen::Left => "to your left",
        Seen::Right => "to your right",
        Seen::Behind => "behind you",
    };
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let title = if title.is_empty() {
        "A window".to_string()
    } else if title.chars().count() > 60 {
        format!("{}\u{2026}", title.chars().take(59).collect::<String>().trim_end())
    } else {
        title
    };
    Some(format!("{title} opened {place}"))
}

static OPENED: std::sync::Mutex<Option<(String, std::time::Instant)>> = std::sync::Mutex::new(None);

/// Put up the card saying where a window opened, in place of one before it.
pub fn say_opened(words: String) {
    log::info!("{words}");
    *OPENED.lock().unwrap() = Some((words, std::time::Instant::now()));
}

/// The card saying a window opened out of view, for a few seconds; empty otherwise. Each frame
/// loop shows it with the room's other cards, after the assistant's.
pub fn opened_notice() -> String {
    let mut said = OPENED.lock().unwrap();
    match said.as_ref() {
        Some((words, at)) if at.elapsed() < SAID_FOR => words.clone(),
        Some(_) => {
            *said = None;
            String::new()
        }
        None => String::new(),
    }
}

/// The card was pressed: it goes.
pub fn opened_pressed() -> bool {
    OPENED.lock().unwrap().take().is_some()
}

#[cfg(test)]
mod new_window_tests {
    use super::*;

    #[test]
    fn a_window_opens_where_he_looked_while_a_finger_is_wanted() {
        let mut n = NewWindows::default();
        assert_eq!(n.aim(false, false, 0.1, 0.0), (0.1, 0.0));
        // Asked: held at where he was then, however he turns to the Mac.
        assert_eq!(n.aim(true, true, 0.2, 0.05), (0.2, 0.05));
        assert_eq!(n.aim(true, true, -2.2, -0.3), (0.2, 0.05));
        // Touched: still held, for the window the touch opens.
        assert_eq!(n.aim(true, false, -2.3, -0.3), (0.2, 0.05));
        // Over: the head again; asked again, held from then.
        assert_eq!(n.aim(false, false, -2.3, -0.3), (-2.3, -0.3));
        assert_eq!(n.aim(true, true, 1.0, 0.0), (1.0, 0.0));
        assert_eq!(n.aim(true, true, 0.0, 0.0), (1.0, 0.0));
    }

    #[test]
    fn each_asking_takes_the_aim_afresh_and_one_window_spends_it() {
        let mut n = NewWindows::default();
        assert_eq!(n.aim(true, true, 0.2, 0.0), (0.2, 0.0));
        assert_eq!(n.aim(true, false, -1.5, 0.0), (0.2, 0.0), "touched; the seconds after it");
        // A second asking within those seconds, turned away: held where he is now.
        assert_eq!(n.aim(true, true, 1.6, 0.1), (1.6, 0.1));
        assert_eq!(n.aim(true, false, -1.5, 0.0), (1.6, 0.1));
        // What the touch opened is placed there; what opens after it opens at the head.
        n.placed(7);
        assert_eq!(n.aim(true, false, -1.4, 0.0), (-1.4, 0.0));
        assert_eq!(n.aim(true, false, -1.3, 0.0), (-1.3, 0.0));
        // A new asking holds again.
        assert_eq!(n.aim(true, true, 0.5, 0.0), (0.5, 0.0));
        // A window placed while it is still asked for does not spend it.
        n.placed(8);
        assert_eq!(n.aim(true, true, 0.0, 0.0), (0.5, 0.0));
    }

    #[test]
    fn the_side_a_window_is_on_is_seen_from_the_head() {
        let fov = (46.0, 26.0);
        let at = |deg: f64| Placement { yaw: deg.to_radians(), ..Placement::default() };
        assert_eq!(seen_from(0.0, 0.0, &at(0.0), fov), Seen::InView);
        assert_eq!(seen_from(0.0, 0.0, &at(25.0), fov), Seen::InView, "partly in view");
        assert_eq!(seen_from(0.0, 0.0, &at(-25.0), fov), Seen::InView);
        assert_eq!(seen_from(0.0, 0.0, &at(50.0), fov), Seen::Left);
        assert_eq!(seen_from(0.0, 0.0, &at(-50.0), fov), Seen::Right);
        assert_eq!(seen_from(0.0, 0.0, &at(170.0), fov), Seen::Behind);
        assert_eq!(seen_from(0.0, 0.0, &at(-127.0), fov), Seen::Behind);
        // Across the seam: facing 170, a window at -170 is 20 degrees to the left.
        assert_eq!(seen_from(170f64.to_radians(), 0.0, &at(-170.0), fov), Seen::InView);
        assert_eq!(seen_from(150f64.to_radians(), 0.0, &at(-160.0), fov), Seen::Left);
        // The owner's case: turned to the Mac at -127, a window placed at 0 is to his left.
        assert_eq!(seen_from(-127f64.to_radians(), 0.0, &at(0.0), fov), Seen::Behind);
        assert_eq!(seen_from(-90f64.to_radians(), 0.0, &at(0.0), fov), Seen::Left);
        // Above or below the field.
        let high = Placement { pitch: 40f64.to_radians(), ..Placement::default() };
        assert_ne!(seen_from(0.0, 0.0, &high, fov), Seen::InView);
        assert_eq!(seen_from(0.0, 35f64.to_radians(), &high, fov), Seen::InView);
    }

    #[test]
    fn the_card_names_the_window_and_the_side() {
        assert_eq!(opened_words("Work \u{2014} SpatiMesh", Seen::Left).unwrap(), "Work \u{2014} SpatiMesh opened to your left");
        assert_eq!(opened_words("Files", Seen::Right).unwrap(), "Files opened to your right");
        assert_eq!(opened_words("  ", Seen::Behind).unwrap(), "A window opened behind you");
        assert_eq!(opened_words("Files", Seen::InView), None);
        let long = opened_words(&"x".repeat(100), Seen::Left).unwrap();
        assert!(long.starts_with(&format!("{}\u{2026} opened", "x".repeat(59))));
    }

    #[test]
    fn windows_are_looked_for_after_the_room_has_settled() {
        let mut n = NewWindows::default();
        n.placed(1);
        assert!(n.waiting().is_empty(), "the room's own coming back is not announced");
        n.began -= SETTLING;
        n.placed(2);
        n.placed(3);
        assert_eq!(n.waiting(), vec![2, 3]);
        n.done(2);
        assert_eq!(n.waiting(), vec![3]);
        n.waiting[0].1 -= WAITED;
        assert!(n.waiting().is_empty());
    }
}

#[cfg(test)]
mod tests {

    use super::{on_cylinder, strips};

    #[test]
    fn a_window_brought_nearer_keeps_the_spot_under_the_pointer() {
        // Held by its title bar, 0.2 rad above its middle and a little to one side.
        let mut p = Placement { yaw: 0.3, pitch: 0.1, radius: 2.0, ..Placement::default() };
        let (ray_yaw, ray_pitch) = (0.35, 0.3);
        // In metres from the middle, the spot is where it was: twice the angle at half the distance.
        let metres = ((p.yaw - ray_yaw) * p.radius, (p.pitch - ray_pitch) * p.radius);
        p.set_radius_about(1.0, ray_yaw, ray_pitch);
        assert_eq!(p.radius, 1.0);
        assert!(((p.yaw - ray_yaw) * p.radius - metres.0).abs() < 1e-9);
        assert!(((p.pitch - ray_pitch) * p.radius - metres.1).abs() < 1e-9);
        // And across straight behind it goes the short way.
        let mut q = Placement { yaw: 3.1, pitch: 0.0, radius: 2.0, ..Placement::default() };
        q.set_radius_about(1.0, -3.1, 0.0);
        assert!((q.yaw - (-3.1 - 2.0 * (std::f64::consts::TAU - 6.2))).abs() < 1e-9, "{}", q.yaw);
    }

    #[test]
    fn a_bent_window_is_the_same_distance_from_the_buddy_all_the_way_across() {
        // The buddy is on the cylinder's axis, `radius` in front of the window's middle.
        for y in [-1.2, -0.4, 0.0, 0.7, 1.2] {
            let (at, _) = on_cylinder(2.0, y, 0.3);
            let from_buddy = (at + glam::DVec3::new(2.0, 0.0, 0.0)).truncate().length();
            assert!((from_buddy - 2.0).abs() < 1e-12, "y = {y}: {from_buddy}");
            assert_eq!(at.z, 0.3, "bending is sideways only");
        }
    }

    #[test]
    fn the_nearer_a_window_the_more_it_curves() {
        // The same metre across, the edge standing off the middle by its sagitta.
        let sag = |radius: f64| -on_cylinder(radius, 0.5, 0.0).0.x;
        assert!(sag(1.0) > sag(2.2) && sag(2.2) > sag(5.0));
        // And the middle of it stays where it is.
        assert_eq!(on_cylinder(1.0, 0.0, 0.0).0, glam::DVec3::ZERO);
    }

    #[test]
    fn strips_cover_the_whole_width_without_gaps_or_overlaps() {
        let all = strips(2.2, 0.0, 1.1);
        assert!(all.len() > 4, "{} strips is a polygon, not a curve", all.len());
        assert_eq!(all.first().unwrap().from, 0.0);
        assert_eq!(all.last().unwrap().to, 1.0);
        // Each reaches a hair over the next, never short of it: a gap is a line of the world
        // showing through the window.
        for pair in all.windows(2) {
            assert!(pair[0].to >= pair[1].from, "{pair:?}");
            assert!(pair[0].to - pair[1].from < 0.01, "{pair:?}");
        }
    }

    #[test]
    fn strips_run_rightwards_so_a_texture_is_not_mirrored() {
        // The first strip is the leftmost, which is the *largest* y: +Y is left.
        let all = strips(2.0, 0.0, 1.0);
        assert!(all.first().unwrap().y > 0.0 && all.last().unwrap().y < 0.0);
    }

    #[test]
    fn neighbouring_strips_meet_on_the_line_where_their_tangents_cross() {
        // The chord of each is the full tangent, so one strip ends exactly where the next
        // begins: here, by walking out to each strip's near end along its own tangent.
        let radius = 2.0;
        let all = strips(radius, 0.0, 1.6);
        let end = |strip: &super::Strip, sign: f64| {
            let (at, angle) = on_cylinder(radius, strip.y, 0.0);
            // The tangent runs along local +Y turned by the angle.
            let tangent = glam::DVec3::new(-angle.sin(), angle.cos(), 0.0);
            at + tangent * (sign * strip.chord * 0.5)
        };
        for pair in all.windows(2) {
            // Leftmost first, so this strip's right (-Y) end meets the next one's left (+Y).
            // Each reaches the overlap past the meeting point, so they pass over one another by
            // that and no more.
            let here = end(&pair[0], -1.0);
            let there = end(&pair[1], 1.0);
            let gap = (here - there).length();
            assert!(
                (gap - super::STRIP_OVERLAP_M).abs() < 1e-6,
                "{here:?} vs {there:?}: {gap}"
            );
        }
    }

    #[test]
    fn a_wide_window_is_still_a_bounded_number_of_strips() {
        assert!(strips(0.3, 0.0, 3.0).len() <= 64);
        assert_eq!(strips(5.0, 0.0, 0.01).len(), 1, "a button stays one piece");
    }

    /// Recentring, as the backend performs it: whatever should end up in front is chosen, the
    /// tracker is re-pegged so the buddy's gaze reads zero, and the room turns by the same
    /// amount the other way.
    fn recentre(layout: &mut WindowLayout, anchor: (f64, f64)) {
        layout.rotate_all(-anchor.0, -anchor.1);
    }

    fn window_at(layout: &mut WindowLayout, id: usize, yaw: f64) {
        layout.placements.insert(
            id,
            Placement {
                yaw,
                ..Default::default()
            },
        );
    }

    #[test]
    fn a_new_window_opens_where_you_are_looking() {
        let mut layout = WindowLayout::default();
        let p = layout.room_for_new(0.7);
        assert_eq!(p.yaw, 0.7);
        assert_eq!(p.radius, Placement::default().radius);
    }

    #[test]
    fn a_new_window_comes_in_front_of_the_one_it_covers() {
        // What made a new window look lost: it was put beside, or behind, what was there.
        let mut layout = WindowLayout::default();
        window_at(&mut layout, 0, 0.1);
        let p = layout.room_for_new(0.0);
        assert_eq!(p.yaw, 0.0);
        assert!(p.radius < layout.placements[&0].radius, "{} is not in front of {}", p.radius, layout.placements[&0].radius);
        // Where the old one was, and the old one a step back.
        assert_eq!(p.radius, Placement::default().radius);
    }

    #[test]
    fn new_windows_do_not_creep_nearer() {
        // Each a step nearer than the last, five windows were at arm's length.
        let mut layout = WindowLayout::default();
        for id in 0..6 {
            let p = layout.room_for_new(0.0);
            assert_eq!(p.radius, Placement::default().radius, "window {id}");
            layout.placements.insert(id, p);
        }
        let mut radii: Vec<f64> = layout.placements.values().map(|p| p.radius).collect();
        radii.sort_by(f64::total_cmp);
        assert!(radii.windows(2).all(|w| w[1] - w[0] >= WindowLayout::STEP_BACK - 1e-9), "{radii:?} share a place");
    }

    #[test]
    fn a_window_too_near_is_not_followed_nearer() {
        let mut layout = WindowLayout::default();
        layout.placements.insert(0, Placement { yaw: 0.0, radius: 1.0, ..Default::default() });
        let p = layout.room_for_new(0.0);
        assert!(p.radius >= WindowLayout::NEAREST);
        assert!(layout.placements[&0].radius > p.radius, "the old window {} is not behind the new {}", layout.placements[&0].radius, p.radius);
    }

    #[test]
    fn a_new_window_opens_at_the_standard_distance_and_far_windows_stay() {
        // With every window pushed far away, a new one went as far as the nearest of them.
        let mut layout = WindowLayout::default();
        for (id, yaw) in [(0, 0.0), (1, 0.3), (2, -0.3)] {
            layout.placements.insert(id, Placement { yaw, radius: 4.0, ..Default::default() });
        }
        let p = layout.room_for_new(0.0);
        assert_eq!(p.radius, Placement::default().radius);
        assert!(layout.placements.values().all(|w| w.radius == 4.0), "a window behind it was moved");
    }

    #[test]
    fn only_a_window_in_front_of_the_new_one_moves() {
        let mut layout = WindowLayout::default();
        layout.placements.insert(0, Placement { yaw: 0.0, radius: 1.5, ..Default::default() });
        layout.placements.insert(1, Placement { yaw: 1.5, radius: 1.5, ..Default::default() });
        let p = layout.room_for_new(0.0);
        assert!(layout.placements[&0].radius >= p.radius + WindowLayout::STEP_BACK - 1e-9);
        assert_eq!(layout.placements[&1].radius, 1.5, "a window off to the side was moved");
    }

    #[test]
    fn a_window_called_comes_in_front_of_the_one_there() {
        let mut layout = WindowLayout::default();
        window_at(&mut layout, 0, 0.0);
        layout.placements.insert(1, Placement { yaw: 0.0, radius: 3.0, ..Default::default() });
        let near = layout.placements[&0].radius;
        let id = 1;
        let placement = layout.placements[&id];
        let r = layout.make_room(&placement, Some(id)).unwrap();
        assert_eq!(r, near);
        assert!(layout.placements[&0].radius > r);
    }

    #[test]
    fn windows_off_to_the_side_are_left_alone() {
        let mut layout = WindowLayout::default();
        window_at(&mut layout, 0, 1.5);
        let p = layout.room_for_new(0.0);
        assert_eq!(p.radius, Placement::default().radius);
        assert_eq!(layout.placements[&0].radius, Placement::default().radius);
    }

    #[test]
    fn hidden_windows_do_not_count() {
        let mut layout = WindowLayout::default();
        window_at(&mut layout, 0, 0.0);
        layout.hidden.insert(0);
        assert_eq!(layout.room_for_new(0.0).radius, Placement::default().radius);
    }

    #[test]
    fn after_a_page_s_session_every_window_stands_where_it_stood() {
        // The browser's window, then the assistant's, a little aside and in front of it.
        let mut layout = WindowLayout::default();
        layout.place_as(Some(0), 0.0);
        layout.place_as(Some(1), 0.05);
        let before = [layout.placements[&0], layout.placements[&1]];
        // The session's window opens over both, as every new window does, before it says it is
        // the room: what that moved back goes back then, not when the session ends.
        layout.place_as(Some(2), 0.0);
        assert!(layout.placements[&1].radius > before[1].radius, "it moved nothing back");
        layout.set_room_as(2, true);
        assert_eq!([layout.placements[&0], layout.placements[&1]], before);
        // The browser's window put away while its page is the room; the session ends, its window
        // closes, and the browser's comes back -- behind the assistant's, as it stood.
        layout.hidden.insert(0);
        layout.forget(2);
        layout.bring_back_as(0);
        assert_eq!([layout.placements[&0], layout.placements[&1]], before);
    }

    #[test]
    fn windows_that_open_over_others_and_close_leave_them_where_they_stood() {
        // A page's window.open window closed by its page; and three deep, closed newest first.
        let mut layout = WindowLayout::default();
        layout.place_as(Some(0), 0.0);
        let one = layout.placements.clone();
        layout.place_as(Some(1), 0.0);
        let two = layout.placements.clone();
        layout.place_as(Some(2), 0.0);
        assert!(layout.placements[&0].radius > two[&0].radius && layout.placements[&1].radius > two[&1].radius);
        layout.forget(2);
        assert_eq!(layout.placements, two);
        layout.forget(1);
        assert_eq!(layout.placements, one);
        // Put away straight after it opened (as a Mac's windows are, only to be listed), then
        // closed: what it took is given back once.
        layout.place_as(Some(3), 0.0);
        layout.hidden.insert(3);
        layout.give_back(3);
        assert_eq!(layout.placements[&0], one[&0]);
        layout.forget(3);
        assert_eq!(layout.placements[&0], one[&0]);
    }

    #[test]
    fn windows_that_close_out_of_order_each_give_back_what_they_took() {
        let mut layout = WindowLayout::default();
        layout.place_as(Some(0), 0.0);
        let first = layout.placements[&0];
        layout.place_as(Some(1), 0.0);
        layout.place_as(Some(2), 0.0);
        // The middle one first: the first comes a step nearer, still a step behind the newest,
        // which stays where it is.
        let newest = layout.placements[&2];
        layout.forget(1);
        assert_eq!(layout.placements[&2], newest);
        assert!((layout.placements[&0].radius - newest.radius - WindowLayout::STEP_BACK).abs() < 1e-9);
        layout.forget(2);
        assert!((layout.placements[&0].radius - first.radius).abs() < 1e-9);
        assert_eq!(Placement { radius: first.radius, ..layout.placements[&0] }, first);
    }

    #[test]
    fn a_window_moved_by_hand_or_in_the_way_is_given_nothing_back() {
        // Moved by hand since it was pushed back: where it was put.
        let mut layout = WindowLayout::default();
        layout.place_as(Some(0), 0.0);
        layout.place_as(Some(1), 0.0);
        let put = Placement { yaw: 0.4, radius: 3.0, ..layout.placements[&0] };
        layout.set_as(0, put);
        layout.forget(1);
        assert_eq!(layout.placements[&0], put);
        // Another window moved by hand to where it stood: it would stand level with that one, so
        // it stays a step behind.
        let mut layout = WindowLayout::default();
        layout.place_as(Some(0), 0.0);
        let first = layout.placements[&0];
        layout.place_as(Some(1), 0.0);
        let pushed = layout.placements[&0];
        layout.place_as(Some(2), 1.5);
        layout.set_as(2, first);
        layout.forget(1);
        assert_eq!(layout.placements[&0], pushed);
        assert_eq!(layout.placements[&2], first);
    }

    #[test]
    fn the_room_moves_none_and_a_window_back_from_it_takes_no_window_s_place() {
        let mut layout = WindowLayout::default();
        layout.place_as(Some(0), 0.0);
        // Already the room when placed: where a window would open, and nothing moved for it.
        layout.rooms.insert(1);
        layout.place_as(Some(1), 0.0);
        assert_eq!(layout.placements[&0].radius, Placement::default().radius);
        // A window opened while it is: not put behind the room, nor the room behind it.
        let room = layout.placements[&1];
        layout.place_as(Some(2), 0.0);
        assert_eq!(layout.placements[&1], room);
        assert_eq!(layout.placements[&2].radius, Placement::default().radius);
        let windows = [layout.placements[&0], layout.placements[&2]];
        // A game that leaves the room and goes on in its window: where it was put, which the
        // window opened meanwhile has, so a step behind those it stands level with.
        layout.set_room_as(1, false);
        assert_eq!([layout.placements[&0], layout.placements[&2]], windows);
        let radii = [windows[0].radius, windows[1].radius];
        assert!(radii.iter().all(|r| (layout.placements[&1].radius - r).abs() >= WindowLayout::STEP_BACK - 1e-9), "{radii:?}");
        // A window put away while its application was the room, and one opened where it stood
        // meanwhile: it comes back a step behind that one, which stays.
        let mut layout = WindowLayout::default();
        layout.place_as(Some(0), 0.0);
        layout.hidden.insert(0);
        let opened = layout.place_as(Some(1), 0.0);
        layout.bring_back_as(0);
        assert_eq!(layout.placements[&1], opened);
        assert!((layout.placements[&0].radius - opened.radius - WindowLayout::STEP_BACK).abs() < 1e-9);
    }

    #[test]
    fn recentring_brings_the_anchor_to_dead_ahead() {
        // The whole bug: the buddy had turned round, their window was in front of them, and
        // recentring put it behind them because the window kept an absolute yaw while their
        // forward was reset to zero.
        let mut layout = WindowLayout::default();
        window_at(&mut layout, 0, 3.0);
        layout.focused = Some(0);
        let anchor = layout.focused_placement().expect("focused").yaw;
        recentre(&mut layout, (anchor, 0.0));
        assert!(
            layout.placements[&0].yaw.abs() < 1e-9,
            "the focused window ended up at {} rad, not in front",
            layout.placements[&0].yaw
        );
    }

    #[test]
    fn recentring_keeps_every_relative_bearing() {
        // Turning the room must not rearrange it. What was to the left of what stays there,
        // or recentring becomes a shuffle rather than a rotation.
        let mut layout = WindowLayout::default();
        window_at(&mut layout, 0, 3.0);
        window_at(&mut layout, 1, 3.4);
        window_at(&mut layout, 2, 2.5);
        layout.focused = Some(0);
        let before: Vec<f64> = (0..3).map(|i| layout.placements[&i].yaw - 3.0).collect();
        recentre(&mut layout, (3.0, 0.0));
        let after: Vec<f64> = (0..3).map(|i| layout.placements[&i].yaw).collect();
        for (was, now) in before.iter().zip(after.iter()) {
            assert!((was - now).abs() < 1e-9, "bearing moved: {was} -> {now}");
        }
    }

    #[test]
    fn recentring_on_nothing_moves_nothing() {
        // With an empty room the backend anchors on the current gaze, which makes the whole
        // operation cost nothing visible. A recentre that swings an environment away from
        // someone who has no windows open would be the same bug in a smaller room.
        let mut layout = WindowLayout::default();
        window_at(&mut layout, 0, 1.0);
        let gaze = 1.0;
        recentre(&mut layout, (gaze, 0.0));
        assert!(layout.placements[&0].yaw.abs() < 1e-9);
    }

    #[test]
    fn recentring_cannot_push_a_window_past_vertical() {
        // Pitch does not wrap. A window taken beyond vertical faces away from a viewer who can
        // only ever be at the centre of the sphere, and recentring is the one operation that
        // can move every window at once.
        let mut layout = WindowLayout::default();
        layout.placements.insert(
            0,
            Placement {
                pitch: 1.0,
                ..Default::default()
            },
        );
        recentre(&mut layout, (0.0, -3.0));
        let pitch = layout.placements[&0].pitch;
        assert!(pitch <= PITCH_LIMIT, "pitch reached {pitch}");
        assert!(pitch >= -PITCH_LIMIT);
    }

    use super::*;

    fn approx(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn a_default_window_fits_inside_one_eye() {
        // The constraint that was missed: a window wider than the field has no visible edges.
        let p = Placement::default();
        let angular = 2.0 * (p.width / 2.0 / p.radius).atan().to_degrees();
        assert!(
            angular < 34.0,
            "a default window subtends {angular} deg of a 40 deg field"
        );
        assert!(
            angular > 20.0,
            "and should still be big enough to work in: {angular} deg"
        );
    }

    #[test]
    fn two_windows_never_land_in_exactly_the_same_place() {
        // Coincident windows read as one window that keeps changing what it contains, which
        // is what happened when every new window took the view direction unmodified.
        let mut layout = WindowLayout::default();
        let mut seen: Vec<(f64, f64)> = Vec::new();
        for i in 0..6 {
            // A distinct key per window, which is what `place` uses for identity.
            layout.placements.insert(i, Placement::default());
            let n = layout.placements.len() - 1;
            let side = if n % 2 == 0 { 1.0 } else { -1.0 };
            let rank = ((n + 1) / 2) as f64;
            let p = (
                side * rank * 7.0f64.to_radians(),
                Placement::default().radius + rank * 0.06,
            );
            assert!(
                !seen
                    .iter()
                    .any(|s| (s.0 - p.0).abs() < 1e-9 && (s.1 - p.1).abs() < 1e-9),
                "window {i} landed on top of an earlier one"
            );
            seen.push(p);
        }
    }

    #[test]
    fn a_new_window_lands_where_the_buddy_is_looking() {
        // Not at world zero: an app launched after turning round would otherwise open behind
        // you, which reads as the launcher having done nothing.
        let mut layout = WindowLayout::default();
        let mut placements = Vec::new();
        for yaw in [0.0, 1.2, -2.5] {
            // A fresh layout each time, since `place` is keyed on the window.
            let mut l = WindowLayout::default();
            let p = Placement {
                yaw,
                ..Default::default()
            };
            placements.push((yaw, p.yaw));
            let _ = (&mut l, &mut layout);
        }
        for (view, placed) in placements {
            assert!(
                (view - placed).abs() < 1e-9,
                "looking at {view} placed at {placed}"
            );
        }
    }

    #[test]
    fn straight_ahead_is_along_positive_x() {
        let p = Placement::default();
        let pos = p.position();
        assert!(approx(pos.x, p.radius), "expected +X forward, got {pos:?}");
        assert!(approx(pos.y, 0.0) && approx(pos.z, 0.0));
    }

    #[test]
    fn positive_yaw_puts_a_window_to_the_left() {
        // +Y is left in the canonical frame; a sign slip here mirrors the whole layout, and
        // the symptom — reaching right for a window that is on your left — is disorienting
        // rather than obviously a bug.
        let p = Placement {
            yaw: 45f64.to_radians(),
            ..Default::default()
        };
        assert!(p.position().y > 0.0, "got {:?}", p.position());
    }

    #[test]
    fn positive_pitch_puts_a_window_above() {
        let p = Placement {
            pitch: 30f64.to_radians(),
            ..Default::default()
        };
        assert!(p.position().z > 0.0);
    }

    #[test]
    fn placement_keeps_its_radius_whatever_the_angles() {
        for (yaw, pitch) in [(0.0, 0.0), (1.2, 0.4), (-2.5, -0.8), (3.0, 1.0)] {
            let p = Placement {
                yaw,
                pitch,
                ..Default::default()
            };
            assert!(
                approx(p.position().length(), p.radius),
                "yaw {yaw} pitch {pitch} gave radius {}",
                p.position().length()
            );
        }
    }

    #[test]
    fn a_window_above_the_horizon_tips_to_face_you() {
        // The sphere property. A window placed high must present its face, not its edge --
        // otherwise it reads as a trapezoid and text along its top runs away from you.
        let p = Placement {
            pitch: 0.5,
            ..Default::default()
        };
        let normal = p.orientation() * DVec3::X;
        let towards = p.position().normalize();
        assert!(
            normal.dot(towards) > 0.999,
            "normal {normal:?} should point along {towards:?}"
        );
    }

    #[test]
    fn a_window_on_the_horizon_keeps_its_up_vector_vertical() {
        // Tipping is only for windows off the horizon; one straight ahead must not roll.
        let p = Placement {
            yaw: 1.0,
            ..Default::default()
        };
        let up = p.orientation() * DVec3::Z;
        assert!((up - DVec3::Z).length() < 1e-9, "got {up:?}");
    }

    #[test]
    fn a_window_turned_to_face_you_points_back_at_the_origin() {
        let p = Placement {
            yaw: 40f64.to_radians(),
            ..Default::default()
        };
        // The window's local +X (its facing) rotated by its orientation should point away
        // from the viewer, i.e. along its own position.
        let facing = p.orientation() * DVec3::X;
        let to_window = p.position().normalize();
        assert!(
            facing.dot(to_window) > 0.99,
            "facing {facing:?} vs direction {to_window:?}"
        );
    }

    #[test]
    fn nothing_here_asks_a_window_whether_it_is_a_wayland_one() {
        // A guard against the mistake that cost four rounds. `toplevel()` answers "are you an
        // xdg window", and every use of it as an identity check silently excluded X11 windows
        // -- from the scene, from commits, from placement, and from everything keyed on
        // placement: focus, audio, removal.
        //
        // The window's surface is the thing every window has, whatever protocol it speaks.
        let source = include_str!("window.rs");
        // Only the module itself: the tests below are allowed to name the thing they forbid.
        let body = source
            .split("#[cfg(test)]")
            .next()
            .unwrap_or("")
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !body.contains("toplevel()"),
            "identity in this module must not depend on a window being an xdg one"
        );
    }
}

#[cfg(test)]
mod facing_tests {
    use super::*;

    /// A head turned to `yaw` and then tipped up by `up`, both in degrees, with no roll --
    /// built the way the snapshot backend and a window's placement build one.
    fn head(yaw: f64, up: f64) -> DQuat {
        DQuat::from_axis_angle(DVec3::Z, yaw.to_radians())
            * DQuat::from_axis_angle(DVec3::Y, -up.to_radians())
    }

    fn degrees((yaw, pitch): (f64, f64)) -> (f64, f64) {
        (yaw.to_degrees(), pitch.to_degrees())
    }

    fn close(a: f64, b: f64) -> bool {
        // Headings wrap, so compare them round the circle.
        let d = (a - b).rem_euclid(360.0);
        d.min(360.0 - d) < 0.01
    }

    #[test]
    fn sitting_up_it_is_the_same_yaw_as_before_and_no_pitch() {
        // The part the buddy said was already right must not move.
        for yaw in [0.0, 37.0, -120.0, 179.0] {
            let (y, p) = degrees(facing(head(yaw, 0.0)));
            assert!(close(y, yaw), "yaw {yaw} came back as {y}");
            assert!(p.abs() < 0.01, "an upright head should give no pitch, got {p}");
        }
    }

    #[test]
    fn looking_up_or_down_is_where_it_goes() {
        for up in [-60.0, -20.0, 30.0, 75.0] {
            let (y, p) = degrees(facing(head(40.0, up)));
            assert!(close(y, 40.0), "tipping {up} changed the heading to {y}");
            assert!((p - up).abs() < 0.01, "tipping {up} gave pitch {p}");
        }
    }

    /// The reported case, and the one Euler angles cannot do.
    ///
    /// Lying flat looking at the ceiling, forward is vertical and has no compass heading at
    /// all -- yet what is placed there still has to come up the right way round, with its top
    /// towards the top of the buddy's head.
    #[test]
    fn lying_flat_on_your_back_keeps_the_heading() {
        for yaw in [0.0, 90.0, -135.0] {
            let (y, p) = degrees(facing(head(yaw, 90.0)));
            assert!(close(y, yaw), "flat on the back at heading {yaw}, got {y}");
            assert!(p > 88.0, "should be all but vertical, got {p}");
        }
        // And the same face down.
        let (y, p) = degrees(facing(head(-30.0, -90.0)));
        assert!(close(y, -30.0), "face down at heading -30, got {y}");
        assert!(p < -88.0);
    }

    #[test]
    fn a_little_roll_does_not_spin_it_round() {
        let rolled = head(60.0, 20.0) * DQuat::from_axis_angle(DVec3::X, 10f64.to_radians());
        let (y, p) = degrees(facing(rolled));
        assert!((y - 60.0).abs() < 4.0, "ten degrees of roll moved the heading to {y}");
        assert!((p - 20.0).abs() < 0.5, "roll changed the pitch to {p}");
    }

    #[test]
    fn lying_on_one_side_still_faces_where_the_eyes_do() {
        for (yaw, up) in [(60.0, 0.0), (-100.0, 30.0), (10.0, -45.0)] {
            for roll in [90.0f64, -90.0, 70.0] {
                let rolled = head(yaw, up) * DQuat::from_axis_angle(DVec3::X, roll.to_radians());
                let (y, p) = degrees(facing(rolled));
                assert!(close(y, yaw),
                    "heading {yaw}, tipped {up}, rolled {roll}: came back as {y}");
                assert!((p - up).abs() < 0.5, "roll {roll} changed the pitch to {p}");
            }
        }
    }

    #[test]
    fn nothing_is_ever_put_at_or_past_vertical() {
        let (_, p) = facing(head(0.0, 90.0));
        assert!(p <= PITCH_LIMIT + 1e-12);
        assert!(clamp_pitch(10.0) <= PITCH_LIMIT);
        assert!(clamp_pitch(-10.0) >= -PITCH_LIMIT);
    }

    /// "Bring window here", lying down: the window lands in the middle of the view.
    #[test]
    fn a_pinned_window_faces_as_told_and_is_flat_and_a_room_window_is_neither() {
        let p = Placement {
            yaw: 0.7,
            pitch: 0.2,
            ..Default::default()
        };
        // An ordinary window faces the viewer from where it is, and is bent round them.
        assert_eq!(Placement::default().facing, None);
        assert!(!Placement::default().pip);
        assert_eq!(p.bend_radius(), Some(p.radius));
        // A pinned one takes the orientation it is given, whatever its place, and is flat.
        let head = DQuat::from_axis_angle(DVec3::Z, -1.0) * DQuat::from_axis_angle(DVec3::X, 0.4);
        let pinned = Placement { facing: Some(head), pip: true, ..p };
        assert!((pinned.orientation().dot(head) - 1.0).abs() < 1e-12);
        assert_eq!(pinned.bend_radius(), None);
        // The position is still the place's.
        assert_eq!(pinned.position(), p.position());
    }

    #[test]
    fn a_window_brought_here_is_centred_where_you_look() {
        let before = Placement {
            yaw: 2.0,
            pitch: 0.0,
            radius: 1.7,
            width: 0.9,
            ..Default::default()
        };
        for (yaw, up) in [(0.0, 0.0), (-50.0, 35.0), (120.0, 80.0), (10.0, -45.0)] {
            let h = head(yaw, up);
            let after = brought_here(before, h);
            let gaze = h * DVec3::X;
            let centre = after.position().normalize();
            assert!(
                centre.dot(gaze) > 0.9999,
                "looking {yaw} round and {up} up, the window's centre was off the gaze"
            );
            assert_eq!((after.radius, after.width), (before.radius, before.width));
        }
    }

    /// Straight up is as close as it is allowed to get, and still in the middle of the view.
    #[test]
    fn a_window_brought_to_the_ceiling_stops_just_short_of_vertical() {
        let h = head(30.0, 90.0);
        let after = brought_here(Placement::default(), h);
        assert!((after.pitch - PITCH_LIMIT).abs() < 1e-9);
        // One degree off dead centre, which is well inside any field of view.
        assert!(after.position().normalize().dot(h * DVec3::X) > 89f64.to_radians().sin());
    }
}
