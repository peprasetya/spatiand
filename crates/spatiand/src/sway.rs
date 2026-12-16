//! A figure's hair swung as it moves: its bones named `hair...` (and VRoid's secondary bones,
//! `J_Sec_...`) are springs, each lagging behind where its animation puts it and coming back
//! there, so that hair follows a turn of the head a moment late and settles (the owner,
//! 2026-12-16, of a new pal: "Animation for the hair").
//!
//! Each such bone's end is a point that keeps going as it was going, slowed, and is drawn
//! towards where the animation would have it; the bone is turned to point at it, no further
//! than [`MOST`] from the animation's way, and its own swinging bones after it are moved with
//! it. Everything happens in the figure's own frame, from its animation alone: the figure
//! being carried about the room does not swing it.

use glam::{Mat4, Quat, Vec3};

use crate::figure::{Skeleton, Trs};

/// How strongly an end is drawn back to where the animation puts it, per second.
const PULL: f32 = 9.0;
/// How much of an end's speed is lost each step of [`STEP`].
const DRAG: f32 = 0.12;
/// The steps the swing is worked out in, seconds: the same however often it is drawn.
const STEP: f32 = 1.0 / 120.0;
/// The furthest a bone swings from where its animation puts it, radians.
const MOST: f32 = 0.6;

/// Whether a bone of this name swings.
pub fn swings(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.starts_with("hair") || n.contains("_sec_")
}

/// The swinging bones of one figure, and where each one's end is now.
#[derive(Default)]
pub struct Sway {
    /// The bones that swing, parents before children.
    bones: Vec<usize>,
    /// Each one's end in its own frame: its first child, or for the last of a chain, as far
    /// along its length as it is from its parent.
    ends: Vec<Vec3>,
    /// Each end now and a step before, in the figure's frame.
    at: Vec<Option<(Vec3, Vec3)>>,
    /// Time not yet worked out, less than a step.
    left: f32,
}

impl Sway {
    pub fn of(skeleton: &Skeleton) -> Sway {
        let mut bones = Vec::new();
        let mut ends = Vec::new();
        // Bones only: a mesh of hair (`hair=bob`) is no bone of it.
        let joints: std::collections::HashSet<usize> = skeleton.skins.iter().flat_map(|s| s.joints.iter().copied()).collect();
        for &i in &skeleton.order {
            let node = &skeleton.nodes[i];
            if node.parent.is_none() || !joints.contains(&i) || !swings(&node.name) {
                continue;
            }
            let child = skeleton.nodes.iter().find(|n| n.parent == Some(i)).map(|n| n.rest.t);
            // A bone's own axis is along it (Blender's, kept by its exporter).
            let end = child.filter(|t| t.length() > 1e-4).unwrap_or(Vec3::Y * node.rest.t.length().max(0.02));
            bones.push(i);
            ends.push(end);
        }
        let at = vec![None; bones.len()];
        Sway { bones, ends, at, left: 0.0 }
    }

    pub fn len(&self) -> usize {
        self.bones.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bones.is_empty()
    }

    /// Forget where the ends were: the next [`Self::apply`] starts from the animation.
    pub fn reset(&mut self) {
        self.at.iter_mut().for_each(|a| *a = None);
        self.left = 0.0;
    }

    /// The pose `local` with its swinging bones turned to where their ends have swung in `dt`
    /// seconds since the last; `dt` of 0 shows the animation as it is (a picture held still).
    pub fn apply(&mut self, skeleton: &Skeleton, local: &mut [Trs], dt: f32) {
        if self.bones.is_empty() {
            return;
        }
        if dt <= 0.0 {
            self.reset();
            return;
        }
        self.left += dt.min(0.1);
        let steps = (self.left / STEP).floor();
        self.left -= steps * STEP;
        let steps = steps as u32;
        let mut world = skeleton.world(local);
        for k in 0..self.bones.len() {
            let i = self.bones[k];
            let w = world[i];
            let head = w.w_axis.truncate();
            let target = w.transform_point3(self.ends[k]);
            let length = (target - head).length();
            if length < 1e-5 {
                continue;
            }
            // Far from where it was (a jump of the whole figure, a new one): from the animation.
            let (mut now, mut was) = match self.at[k] {
                Some((now, was)) if (now - target).length() < 2.0 * length + 0.05 => (now, was),
                _ => (target, target),
            };
            for _ in 0..steps {
                let next = now + (now - was) * (1.0 - DRAG) + (target - now) * (PULL * STEP).min(1.0);
                // Kept at its length; the move that keeps it there is no speed of its own (else
                // a sudden turn of the head flings it on).
                let kept = head + (next - head).normalize_or(target - head) * length;
                was = now + (kept - next);
                now = kept;
            }
            // No further from the animation's way than it may swing.
            let want = (target - head) / length;
            let mut way = (now - head) / length;
            let angle = want.angle_between(way);
            if angle > MOST {
                way = Quat::from_rotation_arc(want, way).slerp(Quat::IDENTITY, 1.0 - MOST / angle) * want;
                now = head + way * length;
            }
            self.at[k] = Some((now, was));
            let turn = Quat::from_rotation_arc(want, way);
            if turn.angle_between(Quat::IDENTITY) < 1e-5 {
                continue;
            }
            // Turned in the figure's frame, kept as a turn from its parent.
            let parent = skeleton.nodes[i].parent.map(|p| rotation(world[p])).unwrap_or(Quat::IDENTITY);
            local[i].r = (parent.inverse() * turn * rotation(w)).normalize();
            world = skeleton.world(local);
        }
    }
}

fn rotation(m: Mat4) -> Quat {
    m.to_scale_rotation_translation().1.normalize()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::figure::{Node, Skeleton};

    /// A head and a lock of hair of two bones hanging from it.
    fn figure() -> Skeleton {
        let node = |name: &str, parent: Option<usize>, t: Vec3| Node { name: name.into(), parent, rest: Trs { t, ..Trs::default() } };
        Skeleton {
            nodes: vec![node("head", None, Vec3::ZERO), node("hair_b_1", Some(0), Vec3::new(0.1, 0.0, 0.0)), node("hair_b_2", Some(1), Vec3::new(0.0, -0.05, 0.0)), node("hair_tip", Some(2), Vec3::new(0.0, -0.05, 0.0))],
            order: vec![0, 1, 2, 3],
            skins: vec![crate::figure::Skin { joints: vec![0, 1, 2, 3], inverse_bind: vec![Mat4::IDENTITY; 4] }],
            clips: Vec::new(),
            to_room: Mat4::IDENTITY,
            bodies: Vec::new(),
            facing: 1.0,
        }
    }

    fn tip(skeleton: &Skeleton, local: &[Trs]) -> Vec3 {
        skeleton.world(local)[3].w_axis.truncate()
    }

    #[test]
    fn hair_lags_a_turn_of_the_head_and_settles_where_it_hangs() {
        let skeleton = figure();
        let mut sway = Sway::of(&skeleton);
        assert_eq!(sway.bones, vec![1, 2, 3], "every hair bone swings, the head does not");
        assert!(!swings("head") && swings("Hair_L_1") && swings("J_Sec_Hair1_01"));
        // Still: the hair is where the animation puts it.
        let mut local = skeleton.rest();
        for _ in 0..30 {
            local = skeleton.rest();
            sway.apply(&skeleton, &mut local, 1.0 / 60.0);
        }
        assert!((tip(&skeleton, &local) - tip(&skeleton, &skeleton.rest())).length() < 1e-4);
        // The head turns 40 degrees at once: a frame after, the hair is still mostly where it was.
        let turned = |local: &mut Vec<Trs>| local[0].r = Quat::from_rotation_z(40f32.to_radians());
        let mut animated = skeleton.rest();
        turned(&mut animated);
        let wanted = tip(&skeleton, &animated);
        let before = tip(&skeleton, &skeleton.rest());
        let mut local = animated.clone();
        sway.apply(&skeleton, &mut local, 1.0 / 60.0);
        let now = tip(&skeleton, &local);
        // Its root goes with the head; its tip is still well short of where the animation has it.
        assert!((now - wanted).length() > (wanted - before).length() * 0.3, "it followed at once: {now} of {wanted}");
        // Bones keep their length.
        let w = skeleton.world(&local);
        assert!(((w[2].w_axis - w[1].w_axis).length() - 0.05).abs() < 1e-4);
        // A second later it hangs where the animation puts it again.
        for _ in 0..60 {
            let mut local = animated.clone();
            sway.apply(&skeleton, &mut local, 1.0 / 60.0);
            if (tip(&skeleton, &local) - wanted).length() < 2e-3 {
                return;
            }
        }
        panic!("the hair never settled");
    }

    #[test]
    fn a_picture_held_still_shows_the_animation_and_a_far_jump_is_not_swung() {
        let skeleton = figure();
        let mut sway = Sway::of(&skeleton);
        let mut local = skeleton.rest();
        sway.apply(&skeleton, &mut local, 1.0 / 60.0);
        let mut moved = skeleton.rest();
        moved[0].r = Quat::from_rotation_x(1.2);
        let mut held = moved.clone();
        sway.apply(&skeleton, &mut held, 0.0);
        assert_eq!(tip(&skeleton, &held), tip(&skeleton, &moved));
        // Never swung past its most, however hard it is flung.
        sway.apply(&skeleton, &mut skeleton.rest(), 1.0 / 60.0);
        let mut local = moved.clone();
        sway.apply(&skeleton, &mut local, 1.0 / 60.0);
        let w = skeleton.world(&local);
        let a = skeleton.world(&moved);
        let way = |w: &[Mat4]| (w[2].w_axis - w[1].w_axis).truncate().normalize();
        assert!(way(&w).angle_between(way(&a)) <= MOST + 1e-3);
    }
}
