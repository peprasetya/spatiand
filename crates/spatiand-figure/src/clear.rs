//! A figure's arms kept out of its own head and trunk, for one whose head is much wider than its
//! shoulders: Spati, a chibi avatar. A pose told in words ("up, a little out"), a dance recorded
//! of a person, a move hemera makes from words are all of a grown person's arms and head; on such
//! a figure the same turns put its elbows in its cheeks and its hands in its chest.
//!
//! Its head and its trunk are each taken as a soft box about their own surfaces, and an elbow or
//! a hand that a pose puts inside one is turned the short way out of it: the upper arm about the
//! shoulder, then the forearm about the elbow. Out of its trunk a hand goes in front, as folded
//! arms do. A figure of a person's build is left as it is posed -- its hands touch its face and
//! its hips where they are meant to -- and so are a figure's own animations, made for it.

use glam::{Mat4, Quat, Vec3};
use spatiand_voice::figure::Body;

use crate::figure::{Figure, Moves, Skeleton, Trs};

/// Its head this much wider than its shoulders, or its arms are left alone. (A person's is about
/// two thirds as wide; a chibi's twice.)
const WIDER: f32 = 1.4;
/// How square the soft boxes are: 2 an ellipsoid, more squarer.
const SQUARE: i32 = 3;

/// A head or a trunk: a soft box in the frame of the node it goes with, which no scale is in.
#[derive(Clone, Copy, Debug)]
struct Soft {
    node: usize,
    middle: Vec3,
    half: Vec3,
    /// Which way an arm in it goes out first, in its own frame, and how much: its front, for a
    /// trunk.
    first: Vec3,
}

/// One body that has need of it.
struct One {
    body: usize,
    solid: [Soft; 2],
    /// How thick a forearm and a hand are, from their middles, and where each hand's middle is
    /// in its wrist's frame.
    fore: f32,
    hand: f32,
    palm: [Vec3; 2],
}

/// What a figure's arms are kept out of: nothing, for most.
#[derive(Default)]
pub struct Clear {
    all: Vec<One>,
}

/// A node's place and turn, with no scale.
fn frame(m: &Mat4) -> Mat4 {
    let (_, r, t) = m.to_scale_rotation_translation();
    Mat4::from_rotation_translation(r.normalize(), t)
}

fn at(world: &[Mat4], node: usize) -> Vec3 {
    world[node].w_axis.truncate()
}

/// The box points are in, as its middle and its half.
fn about(points: &[Vec3]) -> Option<(Vec3, Vec3)> {
    let (low, high) = points.iter().fold((Vec3::MAX, Vec3::MIN), |(l, h), p| (l.min(*p), h.max(*p)));
    (!points.is_empty()).then(|| ((low + high) * 0.5, (high - low) * 0.5))
}

/// What of a body a point of a figure's surface is on.
#[derive(Clone, Copy, PartialEq)]
enum On {
    Head,
    Trunk,
    Fore(usize),
    Hand(usize),
    Other,
}

fn on(body: &Body, node: usize) -> Option<On> {
    if body.neck.last() == Some(&node) {
        return Some(On::Head);
    }
    for (k, arm) in body.arms.iter().enumerate() {
        if node == arm.end {
            return Some(On::Hand(k));
        }
        if node == arm.lower {
            return Some(On::Fore(k));
        }
        if node == arm.upper || Some(node) == arm.root {
            return Some(On::Other);
        }
    }
    if body.neck.contains(&node) || body.legs.iter().any(|l| node == l.upper) {
        return Some(On::Other);
    }
    (node == body.hips || body.spine.contains(&node)).then_some(On::Trunk)
}

impl Clear {
    /// What `figure`'s arms are to be kept out of.
    pub fn of(figure: &Figure) -> Clear {
        let s = &figure.skeleton;
        let rest = s.world(&s.rest());
        let all = s.bodies.iter().enumerate().filter_map(|(k, body)| one(figure, s, &rest, k, body)).collect();
        Clear { all }
    }

    /// Nothing to keep them out of: a figure of a person's build.
    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    /// `local`, each node's own place as a pose has it, with the arms out of the head and trunk.
    pub fn apply(&self, skeleton: &Skeleton, local: &mut [Trs]) {
        for one in &self.all {
            let Some(body) = skeleton.bodies.get(one.body) else { continue };
            let mut world = skeleton.world(local);
            for (k, arm) in body.arms.iter().enumerate() {
                for _ in 0..3 {
                    let (shoulder, elbow) = (at(&world, arm.upper), at(&world, arm.lower));
                    let Some(out) = one.out(&world, elbow, one.fore) else { break };
                    turn(skeleton, local, &mut world, arm.upper, elbow - shoulder, out - shoulder);
                }
                for _ in 0..3 {
                    let elbow = at(&world, arm.lower);
                    let hand = frame(&world[arm.end]).transform_point3(one.palm[k]);
                    // The hand, and the forearm half way to it: that is moved half as far.
                    let half = elbow.lerp(hand, 0.5);
                    let by_hand = one.out(&world, hand, one.hand).map_or(Vec3::ZERO, |out| out - hand);
                    let by_half = one.out(&world, half, one.fore).map_or(Vec3::ZERO, |out| (out - half) * 2.0);
                    let by = if by_hand.length() >= by_half.length() { by_hand } else { by_half };
                    if by.length() < 1e-4 {
                        break;
                    }
                    turn(skeleton, local, &mut world, arm.lower, hand - elbow, hand + by - elbow);
                }
            }
        }
    }
}

/// A body whose head is so much wider than its shoulders; `None` for any other.
fn one(figure: &Figure, s: &Skeleton, rest: &[Mat4], k: usize, body: &Body) -> Option<One> {
    let head = *body.neck.last()?;
    let trunk = body.spine.get(body.spine.len() / 2).copied().unwrap_or(body.hips);
    // The surfaces, at rest, in the file's frame: each point by what it hangs from the most.
    // (A joint a skin names may be no node of the file's.)
    let of_node = |mut node: usize| loop {
        if let Some(on) = on(body, node) {
            return on;
        }
        match s.nodes.get(node).and_then(|n| n.parent) {
            Some(p) => node = p,
            None => return On::Other,
        }
    };
    let back = s.to_room.inverse();
    let mut points: Vec<(On, Vec3)> = Vec::new();
    for part in figure.parts.iter().filter(|p| !p.loose) {
        let Some((places, _)) = s.place(&part.moves, rest, &[]) else { continue };
        let node = |v: usize| match &part.moves {
            Moves::Still => None,
            Moves::Node { node, .. } => Some(*node),
            Moves::Skin { skin, joints, weights, .. } => {
                let (j, w) = (joints.get(v)?, weights.get(v)?);
                let most = (0..4).max_by(|a, b| w[*a].total_cmp(&w[*b]))?;
                s.skins.get(*skin)?.joints.get(j[most] as usize).copied()
            }
        };
        points.extend(places.iter().enumerate().filter_map(|(v, p)| Some((of_node(node(v)?), back.transform_point3(Vec3::from(*p))))));
    }
    let of = |which: On, frame: Mat4| about(&points.iter().filter(|(on, _)| *on == which).map(|(_, p)| frame.transform_point3(*p)).collect::<Vec<_>>());
    // As wide as it is across, against how far its shoulders are from its middle.
    let (_, wide) = of(On::Head, Mat4::IDENTITY)?;
    let apart = body.arms.iter().map(|a| (at(rest, a.upper).x - at(rest, head).x).abs()).fold(0.0, f32::max);
    if wide.x < WIDER * apart {
        return None;
    }
    let soft = |which: On, node: usize, first: f32| {
        let inwards = frame(&rest[node]).inverse();
        let (middle, half) = of(which, inwards)?;
        Some(Soft { node, middle, half, first: inwards.transform_vector3(Vec3::Z * s.facing) * first })
    };
    let solid = [soft(On::Head, head, 0.0)?, soft(On::Trunk, trunk, 0.6)?];
    // An arm: how far its surface is from its middle, the least way across.
    let across = |half: Vec3| half.min_element();
    let mut palm = [Vec3::ZERO; 2];
    let (mut fore, mut hand) = (0.0f32, 0.0f32);
    for (k, arm) in body.arms.iter().enumerate() {
        let wrist = frame(&rest[arm.end]).inverse();
        if let Some((middle, half)) = of(On::Hand(k), wrist) {
            palm[k] = middle;
            hand = hand.max(across(half));
        }
        if let Some((_, half)) = of(On::Fore(k), frame(&rest[arm.lower]).inverse()) {
            fore = fore.max(across(half));
        }
    }
    Some(One { body: k, solid, fore, hand: hand.max(fore), palm })
}

impl One {
    /// Where `p`, the middle of something `thick` from its middle, is to go to be out of the head
    /// and the trunk; `None` when it is.
    fn out(&self, world: &[Mat4], p: Vec3, thick: f32) -> Option<Vec3> {
        let mut now = p;
        // Out of the one it may be in the other: twice round is enough for both.
        for _ in 0..2 {
            for soft in &self.solid {
                let there = frame(&world[soft.node]);
                let half = soft.half + Vec3::splat(thick);
                let q = there.inverse().transform_point3(now) - soft.middle;
                let far = |q: Vec3| (q / half).abs().to_array().iter().map(|v| v.powi(SQUARE)).sum::<f32>().powf(1.0 / SQUARE as f32);
                let inside = 1.0 - far(q);
                if inside <= 1e-3 {
                    continue;
                }
                // The further in, the more by the way it goes out first.
                let q = q + soft.first * half * (inside * 2.0).min(1.0);
                now = there.transform_point3(soft.middle + q / far(q).max(0.05));
            }
        }
        (now.distance(p) > 1e-4).then_some(now)
    }
}

/// Turn `node`, and what is under it, as `from` is turned to go the way of `to`.
fn turn(skeleton: &Skeleton, local: &mut [Trs], world: &mut Vec<Mat4>, node: usize, from: Vec3, to: Vec3) {
    let (from, to) = (from.normalize_or_zero(), to.normalize_or_zero());
    if from == Vec3::ZERO || to == Vec3::ZERO {
        return;
    }
    let rotation = |m: &Mat4| m.to_scale_rotation_translation().1.normalize();
    let parent = skeleton.nodes[node].parent.map_or(Quat::IDENTITY, |p| rotation(&world[p]));
    local[node].r = (parent.inverse() * Quat::from_rotation_arc(from, to) * rotation(&world[node])).normalize();
    *world = skeleton.world(local);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether anything of an arm is in Spati's head or trunk, as `local` has it.
    fn in_it(f: &Figure, clear: &Clear, local: &[Trs]) -> bool {
        let one = &clear.all[0];
        let world = f.skeleton.world(local);
        f.skeleton.bodies[0].arms.iter().enumerate().any(|(k, arm)| {
            let elbow = at(&world, arm.lower);
            let hand = frame(&world[arm.end]).transform_point3(one.palm[k]);
            // A hair in is out: the turns come close, not to the last of it.
            [(elbow, one.fore), (hand, one.hand)].into_iter().any(|(p, thick)| one.out(&world, p, thick * 0.6).is_some())
        })
    }

    /// An arm of Spati's turned at its shoulder and its elbow.
    fn posed(f: &Figure, shoulder: Quat, elbow: Quat) -> Vec<Trs> {
        let mut local = f.skeleton.rest();
        let arm = f.skeleton.bodies[0].arms[0];
        local[arm.upper].r = shoulder * local[arm.upper].r;
        local[arm.lower].r = elbow * local[arm.lower].r;
        local
    }

    #[test]
    fn spatis_arms_stay_out_of_its_head_and_its_trunk() {
        let f = crate::spati::figure();
        let clear = Clear::of(&f);
        assert_eq!(clear.all.len(), 1);
        let turn = |z: f32, y: f32| Quat::from_rotation_y(y.to_radians()) * Quat::from_rotation_z(z.to_radians());
        // Up beside its ear; up and folded back behind its head; down and folded across its chest.
        for (shoulder, elbow) in [(turn(80.0, 0.0), Quat::IDENTITY), (turn(50.0, 0.0), turn(110.0, 20.0)), (turn(-80.0, 0.0), turn(0.0, 0.0) * Quat::from_rotation_z(-95f32.to_radians()))] {
            let mut local = posed(&f, shoulder, elbow);
            assert!(in_it(&f, &clear, &local), "to be tried, it is in it first");
            let before = local.clone();
            clear.apply(&f.skeleton, &mut local);
            assert!(!in_it(&f, &clear, &local));
            // Only that arm is turned.
            let arm = f.skeleton.bodies[0].arms[0];
            for (n, (a, b)) in before.iter().zip(&local).enumerate() {
                assert!(n == arm.upper || n == arm.lower || a == b, "{}", f.skeleton.nodes[n].name);
            }
        }
        // Held out to its side it is as it was.
        let mut local = f.skeleton.rest();
        clear.apply(&f.skeleton, &mut local);
        assert_eq!(local, f.skeleton.rest());
    }

    #[test]
    fn a_person_s_arms_are_left_as_posed() {
        assert!(Clear::of(&crate::neutral::figure()).all.is_empty());
    }
}
