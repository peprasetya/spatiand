//! A motion played on a figure's own body (the owner, 2026-11-19: hemera "now makes motion from
//! words ... build the Spatiand side"), in the room and in SpatiLoupe's motion view.
//!
//! The motion is SMPL's 22 body joints, turned from a T-pose. Each is laid onto the part of the
//! body found in the figure (`spatiand_voice::figure::bodies`, as hemera's
//! docs/integrate-spatiand.md section 5 maps them): the figure's bone is first brought from where
//! it stands at rest to where it points in a T-pose of its own -- the way the motion's bone points
//! at its rest -- and is then turned in the world as the motion turns that bone. A hand turns with
//! its forearm's turn, as the motion has no fingers; the figure's own fingers, hair and face stay
//! as they are. The hips go where the motion's pelvis goes, by the figure's leg over the motion's.
//!
//! What comes of it is an ordinary animation of the figure (`Clip`).

use std::collections::HashMap;

use glam::{Mat4, Quat, Vec3};
use spatiand_voice::figure::Body;
use spatiand_voice::motion::Motion;

use crate::figure::{turn_of, Channel, Clip, Interpolation, Skeleton, Track};

/// A figure's node onto one of the motion's joints: `from`/`to` say which way the motion's bone
/// points at rest (from joint to joint), `start`/`end` the figure's (from node to node). Only a
/// limb is brought to the motion's way at rest (`limb`): the body and head stand upright in both,
/// and SMPL's own head joint, ahead of its neck, would have bowed the figure's head.
struct Part {
    node: usize,
    joint: usize,
    from: usize,
    to: usize,
    start: usize,
    end: usize,
    limb: bool,
}

/// The parts of `body` the motion moves, by hemera's names for its joints.
fn parts(body: &Body, m: &Motion) -> Option<Vec<Part>> {
    let j = |name: &str| m.joint(name);
    let mut out = Vec::new();
    let spine_joints = [j("Spine1")?, j("Spine2")?, j("Spine3")?];
    let (pelvis, neck, head) = (j("Pelvis")?, j("Neck")?, j("Head")?);
    let first_above = body.spine.first().or(body.neck.first()).copied();
    if let Some(above) = first_above {
        out.push(Part { node: body.hips, joint: pelvis, from: pelvis, to: spine_joints[0], start: body.hips, end: above, limb: false });
    }
    // The spine's joints shared out along the figure's, its top the motion's top.
    let n = body.spine.len();
    for (k, node) in body.spine.iter().enumerate() {
        let s = (((k + 1) * 3 + n / 2) / n.max(1)).clamp(1, 3) - 1;
        let joint = spine_joints[s];
        let to = if s == 2 { neck } else { spine_joints[s + 1] };
        let end = body.spine.get(k + 1).or(body.neck.first()).copied().unwrap_or(*node);
        out.push(Part { node: *node, joint, from: joint, to, start: *node, end, limb: false });
    }
    // The neck's joints, then the head: both point the way the neck does.
    for (k, node) in body.neck.iter().enumerate() {
        let joint = if k + 1 == body.neck.len() { head } else { neck };
        let (start, end) = if body.neck.len() >= 2 { (body.neck[body.neck.len() - 2], body.neck[body.neck.len() - 1]) } else { (*body.spine.last().unwrap_or(&body.hips), *node) };
        let (start, end) = if k + 1 < body.neck.len() { (*node, body.neck[k + 1]) } else { (start, end) };
        out.push(Part { node: *node, joint, from: neck, to: head, start, end, limb: false });
    }
    for (k, side) in ["L", "R"].into_iter().enumerate() {
        let (collar, shoulder, elbow, wrist) = (j(&format!("{side}_Collar"))?, j(&format!("{side}_Shoulder"))?, j(&format!("{side}_Elbow"))?, j(&format!("{side}_Wrist"))?);
        let arm = &body.arms[k];
        if let Some(root) = arm.root {
            out.push(Part { node: root, joint: collar, from: collar, to: shoulder, start: root, end: arm.upper, limb: true });
        }
        out.push(Part { node: arm.upper, joint: shoulder, from: shoulder, to: elbow, start: arm.upper, end: arm.lower, limb: true });
        out.push(Part { node: arm.lower, joint: elbow, from: elbow, to: wrist, start: arm.lower, end: arm.end, limb: true });
        // A hand turns as its forearm points: the motion has no fingers to say otherwise.
        out.push(Part { node: arm.end, joint: wrist, from: elbow, to: wrist, start: arm.lower, end: arm.end, limb: true });
        let (hip, knee, ankle, foot) = (j(&format!("{side}_Hip"))?, j(&format!("{side}_Knee"))?, j(&format!("{side}_Ankle"))?, j(&format!("{side}_Foot"))?);
        let leg = &body.legs[k];
        out.push(Part { node: leg.upper, joint: hip, from: hip, to: knee, start: leg.upper, end: leg.lower, limb: true });
        out.push(Part { node: leg.lower, joint: knee, from: knee, to: ankle, start: leg.lower, end: leg.end, limb: true });
        match leg.tip {
            Some(tip) => {
                out.push(Part { node: leg.end, joint: ankle, from: ankle, to: foot, start: leg.end, end: tip, limb: true });
                out.push(Part { node: tip, joint: foot, from: ankle, to: foot, start: leg.end, end: tip, limb: true });
            }
            // No toe to say which way the foot points: it turns as its shin does.
            None => out.push(Part { node: leg.end, joint: ankle, from: knee, to: ankle, start: leg.lower, end: leg.end, limb: true }),
        }
    }
    Some(out)
}

fn at(m: Mat4) -> Vec3 {
    m.w_axis.truncate()
}

fn quat(v: [f32; 4]) -> Quat {
    let q = Quat::from_xyzw(v[0], v[1], v[2], v[3]);
    if q.length_squared() > 1e-8 {
        q.normalize()
    } else {
        Quat::IDENTITY
    }
}

/// The motion as an animation of the figure, named `name`; `None` when the figure has no body
/// for it, or the motion lacks a joint the mapping needs.
pub fn clip(skeleton: &Skeleton, m: &Motion, name: &str) -> Option<Clip> {
    if skeleton.bodies.is_empty() {
        return None;
    }
    // The motion's frame (glTF's) in the figure's file's: a VRM 0.x faces -Z.
    let turned = skeleton.facing < 0.0;
    let flip = Quat::from_rotation_y(std::f32::consts::PI);
    let vec = |v: Vec3| if turned { Vec3::new(-v.x, v.y, -v.z) } else { v };
    let rot = |q: Quat| if turned { flip * q * flip.inverse() } else { q };

    // The motion's skeleton at rest: each joint's place in the world.
    let n = m.skeleton.joints.len();
    let mut rest_at = vec![Vec3::ZERO; n];
    for i in 0..n {
        let off = Vec3::from(m.skeleton.offsets[i]);
        rest_at[i] = match m.skeleton.parents[i] {
            p if p >= 0 => rest_at[p as usize] + off,
            _ => off,
        };
    }
    let smpl_dir = |from: usize, to: usize| vec(rest_at[to] - rest_at[from]).normalize_or_zero();

    let rest_local = skeleton.rest();
    let rest = skeleton.world(&rest_local);
    let fig_dir = |a: usize, b: usize| (at(rest[b]) - at(rest[a])).normalize_or_zero();

    // Each mapped node, with where it stands in its T-pose (a world turn).
    let mut mapped: HashMap<usize, (usize, Quat)> = HashMap::new();
    let mut hips = Vec::new();
    for body in &skeleton.bodies {
        let parts = parts(body, m)?;
        for p in parts {
            let (fd, sd) = (fig_dir(p.start, p.end), smpl_dir(p.from, p.to));
            let to_t = if !p.limb || fd == Vec3::ZERO || sd == Vec3::ZERO { Quat::IDENTITY } else { Quat::from_rotation_arc(fd, sd) };
            mapped.insert(p.node, (p.joint, (to_t * turn_of(&rest[p.node])).normalize()));
        }
        // The legs' length, the figure's over the motion's: how far the hips go for the motion's.
        let leg = |a: Vec3, b: Vec3, c: Vec3| (b - a).length() + (c - b).length();
        let l = &body.legs[0];
        let fig_leg = leg(at(rest[l.upper]), at(rest[l.lower]), at(rest[l.end]));
        let (hip, knee, ankle) = (m.joint("L_Hip")?, m.joint("L_Knee")?, m.joint("L_Ankle")?);
        let smpl_leg = leg(rest_at[hip], rest_at[knee], rest_at[ankle]);
        let k = if smpl_leg > 1e-4 { fig_leg / smpl_leg } else { 1.0 };
        hips.push((body.hips, k, fig_leg));
    }
    let root_rest_y = m.skeleton.offsets.first().map(|o| o[1]).unwrap_or(0.97);

    let frames = m.frames.len();
    let times: Vec<f32> = (0..frames).map(|f| f as f32 / m.fps.max(1.0)).collect();
    let mut rotations: HashMap<usize, Vec<f32>> = mapped.keys().map(|node| (*node, Vec::with_capacity(frames * 4))).collect();
    let mut places: HashMap<usize, Vec<f32>> = hips.iter().map(|(h, _, _)| (*h, Vec::with_capacity(frames * 3))).collect();
    let mut world_turn = vec![Quat::IDENTITY; n];
    let mut fig_turn = vec![Quat::IDENTITY; skeleton.nodes.len()];
    for frame in &m.frames {
        // The motion's joints turned in the world: R = R_parent * r.
        for i in 0..n {
            let r = quat(frame.rotations[i]);
            world_turn[i] = match m.skeleton.parents[i] {
                p if p >= 0 => (world_turn[p as usize] * r).normalize(),
                _ => r,
            };
        }
        // The figure's nodes, parents first: a mapped one turned as its joint is, any other as it is
        // at rest under its parent; each mapped one's own turn from its parent's kept.
        for &node in &skeleton.order {
            let parent = skeleton.nodes[node].parent.map(|p| fig_turn[p]).unwrap_or(Quat::IDENTITY);
            fig_turn[node] = match mapped.get(&node) {
                Some((joint, t_pose)) => (rot(world_turn[*joint]) * *t_pose).normalize(),
                None => (parent * rest_local[node].r).normalize(),
            };
            if mapped.contains_key(&node) {
                let local = (parent.inverse() * fig_turn[node]).normalize();
                rotations.get_mut(&node).unwrap().extend_from_slice(&local.to_array());
            }
        }
        // The hips where the motion's pelvis goes, from where they stand at rest; not wandering
        // off further than half a leg from there, the figure having its own place in the room.
        let t = vec(Vec3::from(frame.translation) - Vec3::new(0.0, root_rest_y, 0.0));
        for (node, k, fig_leg) in &hips {
            let mut moved = t * *k;
            let flat = Vec3::new(moved.x, 0.0, moved.z);
            let most = 0.5 * fig_leg;
            if flat.length() > most {
                let kept = flat.normalize() * most;
                moved = Vec3::new(kept.x, moved.y, kept.z);
            }
            let parent = skeleton.nodes[*node].parent.map(|p| rest[p]).unwrap_or(Mat4::IDENTITY);
            // (Under a node of no size there is no way back to its own frame: it stays.)
            let place = Some(parent.inverse().transform_point3(at(rest[*node]) + moved)).filter(|p| p.is_finite()).unwrap_or(rest_local[*node].t);
            places.get_mut(node).unwrap().extend_from_slice(&place.to_array());
        }
    }
    let mut tracks: Vec<Track> = rotations
        .into_iter()
        .map(|(node, values)| Track { node, channel: Channel::Rotation, interpolation: Interpolation::Linear, times: times.clone(), values })
        .collect();
    tracks.extend(places.into_iter().map(|(node, values)| Track { node, channel: Channel::Translation, interpolation: Interpolation::Linear, times: times.clone(), values }));
    tracks.sort_by_key(|t| (t.node, t.channel == Channel::Translation));
    Some(Clip { name: name.to_string(), duration: m.duration(), tracks })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small BVH of CMU's names in centimetres: the left arm, out at rest, raised over a second.
    fn raise() -> String {
        let bones: &[(&str, Option<usize>, [f32; 3])] = &[
            ("Hips", None, [0.0, 95.0, 0.0]),
            ("LeftUpLeg", Some(0), [9.0, -6.0, 0.0]),
            ("LeftLeg", Some(1), [0.0, -42.0, 0.0]),
            ("LeftFoot", Some(2), [0.0, -42.0, 0.0]),
            ("RightUpLeg", Some(0), [-9.0, -6.0, 0.0]),
            ("RightLeg", Some(4), [0.0, -42.0, 0.0]),
            ("RightFoot", Some(5), [0.0, -42.0, 0.0]),
            ("Spine", Some(0), [0.0, 12.0, 0.0]),
            ("Neck", Some(7), [0.0, 36.0, 0.0]),
            ("Head", Some(8), [0.0, 10.0, 0.0]),
            ("LeftShoulder", Some(7), [3.0, 30.0, 0.0]),
            ("LeftArm", Some(10), [13.0, 0.0, 0.0]),
            ("LeftForeArm", Some(11), [27.0, 0.0, 0.0]),
            ("LeftHand", Some(12), [25.0, 0.0, 0.0]),
            ("RightShoulder", Some(7), [-3.0, 30.0, 0.0]),
            ("RightArm", Some(14), [-13.0, 0.0, 0.0]),
            ("RightForeArm", Some(15), [-27.0, 0.0, 0.0]),
            ("RightHand", Some(16), [-25.0, 0.0, 0.0]),
        ];
        fn write(bones: &[(&str, Option<usize>, [f32; 3])], j: usize, out: &mut String) {
            let (name, parent, o) = bones[j];
            out.push_str(&format!("{} {name}\n{{\nOFFSET {} {} {}\n", if parent.is_none() { "ROOT" } else { "JOINT" }, o[0], o[1], o[2]));
            out.push_str(if parent.is_none() { "CHANNELS 6 Xposition Yposition Zposition Zrotation Xrotation Yrotation\n" } else { "CHANNELS 3 Zrotation Xrotation Yrotation\n" });
            let children: Vec<usize> = (0..bones.len()).filter(|k| bones[*k].1 == Some(j)).collect();
            for c in &children {
                write(bones, *c, out);
            }
            if children.is_empty() {
                out.push_str("End Site\n{\nOFFSET 0 5 0\n}\n");
            }
            out.push_str("}\n");
        }
        let mut s = String::from("HIERARCHY\n");
        write(bones, 0, &mut s);
        s.push_str("MOTION\nFrames: 31\nFrame Time: 0.0333333\n");
        for f in 0..31 {
            let mut v = vec![0.0f32; 6 + 3 * (bones.len() - 1)];
            v[1] = 95.0;
            // Order of the file: depth first, as written.
            let order = ["Hips", "LeftUpLeg", "LeftLeg", "LeftFoot", "RightUpLeg", "RightLeg", "RightFoot", "Spine", "Neck", "Head", "LeftShoulder", "LeftArm"];
            let at = 6 + 3 * (order.len() - 2);
            v[at] = 80.0 * f as f32 / 30.0;
            s.push_str(&v.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(" "));
            s.push('\n');
        }
        s
    }

    #[test]
    fn the_neutral_figure_raises_the_arm_a_bvh_raises() {
        let mut f = crate::neutral::figure();
        let m = spatiand_voice::bvh::read(&raise()).unwrap();
        let c = clip(&f.skeleton, &m, "raise").expect("played on the neutral figure");
        f.skeleton.clips.push(c);
        let k = f.skeleton.clips.len() - 1;
        let s = &f.skeleton;
        let at = |t: f32, name: &str| {
            let mut local = s.rest();
            s.sample(k, t, &mut local);
            let world = s.world(&local);
            let i = s.nodes.iter().position(|n| n.name == name).unwrap();
            world[i].w_axis.truncate()
        };
        // At first out to its left (+X); at the end up (+Y), as the file has it.
        let first = (at(0.0, "LeftForeArm") - at(0.0, "LeftArm")).normalize();
        let last = (at(m.duration(), "LeftForeArm") - at(m.duration(), "LeftArm")).normalize();
        assert!(first.x > 0.9, "{first}");
        assert!(last.y > 0.9, "{last}");
        // The right arm stays out.
        assert!((at(m.duration(), "RightForeArm") - at(m.duration(), "RightArm")).normalize().x < -0.9);
    }
}
