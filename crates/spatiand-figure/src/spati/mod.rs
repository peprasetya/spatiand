//! Spati, the assistant Spatiand comes with (the owner, 2026-12-22, of a new one, "neutral
//! gender", in place of the robot Pixel): a small being made of cubes of light, with the glasses
//! and the colours of Spatiand's own mark and the eyes and the smile of SpatiPal's icon. One
//! corner of its head is open, and the loose cubes there turn into what it is doing: an ear that
//! opens to listen, three cubes hopping as it thinks, a magnifier, notes, an umbrella.
//!
//! Made here as a glTF binary, like [`crate::neutral`]'s mannequin, and read by the same reader
//! as every figure ([`crate::figure::parse`]): nothing of it is a file on the machine, nor
//! anybody else's work, and it moves, holds a pose and makes a face as a pal's figure does -- the
//! dances and the moves made from words too, on a person's skeleton with short legs.
//!
//! - [`shape`]: the cubes, laid round soft shapes, and the smooth pieces.
//! - [`face`]: its eyes, its mouth, its glasses.
//! - [`moves`]: how it stands and moves, and what its loose cubes make.
//!
//! What it offers SpatiPal is told in `spatiand_voice::figure::spati`, which has no need of its
//! shape; a test here holds the two together.

mod face;
mod moves;
mod shape;

use glam::{Mat4, Quat, Vec3};
use serde_json::{json, Value};

use crate::figure::{self, Figure};
use shape::{across, mark, on, Cube, Dice, Hang, Mesh, Round};

/// Its bones: name, parent, where its joint is. A T-pose, arms out; the arms as long as five
/// cubes, the legs as two.
const BONES: &[(&str, Option<usize>, [f32; 3])] = &[
    ("Hips", None, [0.0, 0.215, 0.0]),
    ("Spine", Some(HIPS), [0.0, 0.280, 0.0]),
    ("Chest", Some(SPINE), [0.0, 0.345, 0.0]),
    ("Neck", Some(CHEST), [0.0, 0.425, 0.0]),
    ("Head", Some(3), [0.0, 0.455, 0.0]),
    ("LeftShoulder", Some(CHEST), [0.090, 0.385, 0.0]),
    ("LeftArm", Some(5), [0.140, 0.387, 0.0]),
    ("LeftForeArm", Some(6), [0.285, 0.387, 0.0]),
    ("LeftHand", Some(7), [0.376, 0.387, 0.0]),
    ("RightShoulder", Some(CHEST), [-0.090, 0.385, 0.0]),
    ("RightArm", Some(9), [-0.140, 0.387, 0.0]),
    ("RightForeArm", Some(10), [-0.285, 0.387, 0.0]),
    ("RightHand", Some(11), [-0.376, 0.387, 0.0]),
    ("LeftUpLeg", Some(HIPS), [0.070, 0.195, 0.0]),
    ("LeftLeg", Some(13), [0.073, 0.118, 0.004]),
    ("LeftFoot", Some(14), [0.076, 0.068, 0.0]),
    ("RightUpLeg", Some(HIPS), [-0.070, 0.195, 0.0]),
    ("RightLeg", Some(16), [-0.073, 0.118, 0.004]),
    ("RightFoot", Some(17), [-0.076, 0.068, 0.0]),
];
const HIPS: usize = 0;
const SPINE: usize = 1;
const CHEST: usize = 2;
const HEAD_BONE: usize = 4;
/// The first bone that turns each arm and each leg, its left first: the shoulder's or the hip's,
/// with the elbow's or the knee's and the hand's or the foot's after it.
const ARMS: [usize; 2] = [6, 10];
const LEGS: [usize; 2] = [13, 16];

fn at(bone: usize) -> Vec3 {
    Vec3::from(BONES[bone].2)
}

/// Its head and its trunk.
const HEAD: Round = Round { middle: Vec3::new(0.0, 0.640, 0.0), half: Vec3::new(0.268, 0.202, 0.206), square: 3.5, upright: 3.3 };
const TRUNK: Round = Round { middle: Vec3::new(0.0, 0.315, 0.0), half: Vec3::new(0.132, 0.132, 0.108), square: 2.6, upright: 2.8 };
/// The open corner of its head, and the way its loose cubes go from there.
const CORNER: Vec3 = Vec3::new(0.215, 0.810, 0.030);
const AWAY: Vec3 = Vec3::new(0.62, 1.0, 0.10);

/// How far along each arm its cubes are from the shoulder, and how large.
const ARM: [(f32, f32); 5] = [(0.026, 0.060), (0.087, 0.057), (0.145, 0.055), (0.203, 0.057), (0.279, 0.084)];

/// A cube that is not fixed to it: where it is at rest, about the open corner, and where it is
/// when the head is whole. Both in the head's own frame.
#[derive(Clone, Copy, Debug)]
struct Loose {
    open: Cube,
    home: Cube,
    /// Where between the mark's colours.
    t: f32,
}

/// Everything it is made of that stands still in itself: the cubes fixed to its bones, and the
/// loose ones.
struct Being {
    head: Vec<Cube>,
    loose: Vec<Loose>,
}

/// The loose cubes that make its shapes ([`moves::parts`]) are at rest inside the others, no
/// larger than this of their size: nothing of them is seen.
const HIDDEN: f32 = 0.001;

fn being() -> Being {
    // Those as near its corner as this are loose, and all of them small.
    const REACH: f32 = 0.150;
    let whole = shape::broken(HEAD.cubes(0.108, 0.07, 0.022, 0.007), CORNER, REACH + 0.015, 0.36, 4);
    let to = AWAY.normalize();
    let mut dice = Dice::new(8);
    let (mut head, mut open, mut home) = (Vec::new(), Vec::new(), Vec::new());
    for c in whole {
        let d = shape::from_corner(c.at, CORNER);
        if d > REACH {
            head.push(c);
            continue;
        }
        // Hardly off the head at the rim of the opening, further towards its middle.
        let t = 1.0 - d / REACH;
        let far = 0.018 + 0.23 * t.powf(1.25) * dice.between(0.75, 1.25);
        let aside = dice.point() * (0.003 + 0.060 * t);
        open.push(Cube { at: c.at + to * far + aside, size: c.size * (1.0 - 0.5 * t) * dice.between(0.85, 1.05), turn: (dice.turn(0.04 + 0.75 * t) * c.turn).normalize() });
        home.push(c);
    }
    // And a few small ones further out.
    const DUST: usize = 7;
    for i in 0..DUST {
        let t = (i as f32 + dice.roll()) / DUST as f32;
        let at = CORNER + to * (0.17 + 0.16 * t) + dice.point() * 0.050 * (0.6 + 0.6 * t);
        open.push(Cube { at, size: (0.028 * (1.0 - t) + 0.012 * t) * dice.between(0.8, 1.2), turn: dice.turn(0.8) });
        home.push(Cube::new(CORNER - to * 0.09, 0.012 * HIDDEN));
    }
    let near: Vec<Cube> = head.iter().filter(|c| c.at.distance(CORNER) < 0.30).copied().collect();
    shape::apart(&mut open, &near);
    let to_head = |c: Cube| Cube { at: c.at - at(HEAD_BONE), ..c };
    let mut loose: Vec<Loose> = open.iter().zip(&home).map(|(o, h)| Loose { t: across(o.at.x), open: to_head(*o), home: to_head(*h) }).collect();
    // The cubes of its shapes, each inside one of those: they come out of it, and go back.
    let hosts = open.len() - DUST;
    for (k, t) in moves::parts().into_iter().enumerate() {
        let host = loose[k * 7 % hosts];
        let hidden = |c: Cube| Cube { size: c.size * HIDDEN, ..c };
        loose.push(Loose { open: hidden(host.open), home: hidden(host.home), t });
    }
    Being { head, loose }
}

/// How large a cube must be for its outline to show whether its edges are round.
const LARGE: f32 = 0.070;

/// Its cubes that are fixed to its bones, its glasses aside, as one surface.
fn body(being: &Being) -> Mesh {
    let mut m = Mesh::default();
    let mut dice = Dice::new(3);
    let put = |m: &mut Mesh, c: &Cube, hang: Hang| m.cube(c, mark(across(c.at.x)), hang, c.size > LARGE);
    for c in &being.head {
        put(&mut m, c, on(HEAD_BONE));
    }
    for c in TRUNK.cubes(0.088, 0.07, 0.022, 0.004) {
        // Its trunk bends: each row goes with the bone at its height.
        let bone = if c.at.y < 0.275 { HIPS } else if c.at.y < 0.355 { SPINE } else { CHEST };
        put(&mut m, &c, on(bone));
    }
    for (side, s) in [1.0f32, -1.0].into_iter().enumerate() {
        let arm = ARMS[side];
        for (k, (along, size)) in ARM.into_iter().enumerate() {
            let hang = match k {
                0 | 1 => on(arm),
                // The one at the elbow turns half as far as the forearm: the arm bends round.
                2 => ([arm as u16, arm as u16 + 1, 0, 0], [0.5, 0.5, 0.0, 0.0]),
                3 => on(arm + 1),
                _ => on(arm + 2),
            };
            put(&mut m, &Cube { at: at(arm) + Vec3::X * s * along, size, turn: dice.turn(0.02) }, hang);
        }
        let leg = LEGS[side];
        put(&mut m, &Cube::new(Vec3::new(0.070 * s, 0.150, 0.0), 0.072), on(leg));
        put(&mut m, &Cube { at: Vec3::new(0.076 * s, 0.058, 0.014), size: 0.106, turn: Quat::from_rotation_y(0.12 * s) }, on(leg + 2));
    }
    // The light inside, seen between the cubes.
    m.light(&HEAD, 0.059, on(HEAD_BONE));
    m.light(&TRUNK, 0.048, on(SPINE));
    m
}

/// The loose cubes as one surface: each at its own joint, as large as 1, for the joint to place,
/// turn and size.
fn loose(being: &Being) -> Mesh {
    let mut m = Mesh::default();
    for (k, l) in being.loose.iter().enumerate() {
        m.cube(&Cube::new(Vec3::ZERO, 1.0), mark(l.t), on(k), false);
    }
    m
}

/// A glTF file's data being gathered: its views and accessors as they are added.
#[derive(Default)]
struct Data {
    bin: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}

impl Data {
    fn add(&mut self, bytes: impl Iterator<Item = u8>, accessor: Value) -> usize {
        let start = self.bin.len();
        self.bin.extend(bytes);
        let end = self.bin.len();
        while self.bin.len() % 4 != 0 {
            self.bin.push(0);
        }
        let mut accessor = accessor;
        accessor["bufferView"] = json!(self.views.len());
        self.views.push(json!({"buffer": 0, "byteOffset": start, "byteLength": end - start}));
        self.accessors.push(accessor);
        self.accessors.len() - 1
    }

    /// Floats, as `kind` ("VEC3") has them.
    fn floats(&mut self, kind: &str, width: usize, values: &[f32]) -> usize {
        self.add(values.iter().flat_map(|f| f.to_le_bytes()), json!({"componentType": 5126, "count": values.len() / width, "type": kind}))
    }

    fn points(&mut self, values: &[Vec3]) -> usize {
        let all: Vec<f32> = values.iter().flat_map(|v| v.to_array()).collect();
        let accessor = self.floats("VEC3", 3, &all);
        // glTF asks for a mesh's least and greatest places.
        let (low, high) = values.iter().fold((Vec3::MAX, Vec3::MIN), |(l, h), v| (l.min(*v), h.max(*v)));
        self.accessors[accessor]["min"] = json!(low.to_array());
        self.accessors[accessor]["max"] = json!(high.to_array());
        accessor
    }

    /// A surface as a primitive of a mesh, hung from its joints when `hung`.
    fn surface(&mut self, m: &Mesh, material: usize, hung: bool) -> Value {
        let normals: Vec<f32> = m.normals.iter().flat_map(|v| v.to_array()).collect();
        let colors: Vec<f32> = m.colors.iter().flatten().copied().collect();
        let mut attributes = json!({"POSITION": self.points(&m.positions), "NORMAL": self.floats("VEC3", 3, &normals), "COLOR_0": self.floats("VEC4", 4, &colors)});
        if hung {
            attributes["JOINTS_0"] = json!(self.add(m.hangs.iter().flat_map(|h| h.0).flat_map(|j| j.to_le_bytes()), json!({"componentType": 5123, "count": m.hangs.len(), "type": "VEC4"})));
            let weights: Vec<f32> = m.hangs.iter().flat_map(|h| h.1).collect();
            attributes["WEIGHTS_0"] = json!(self.floats("VEC4", 4, &weights));
        }
        let indices = self.add(m.indices.iter().flat_map(|i| i.to_le_bytes()), json!({"componentType": 5125, "count": m.indices.len(), "type": "SCALAR"}));
        json!({"attributes": attributes, "indices": indices, "material": material})
    }
}

/// Its materials: of its cubes, its glasses, its eyes and mouth, and the light in its eyes. `glow`
/// and `gloss` are the room's (`figure::Material`): how much of its own colour it shows with no
/// light on it, and how brightly the light is seen in it. The colours are painted on the
/// surfaces, as the screen takes them, for the room shows a figure's so. Its cubes and its glasses
/// are closed surfaces, whose insides the room need not draw (`closed`); its eyes and mouth are
/// sheets, which two faces at once -- half shut at rest, and a blink -- turn over. Only the first
/// two have a name: those are what it can be asked to have in another colour.
fn materials() -> Value {
    let material = |name: Option<&str>, glow: f32, gloss: f32, roughness: f32| {
        let mut m = json!({
            "pbrMetallicRoughness": {"baseColorFactor": [1.0, 1.0, 1.0, 1.0], "metallicFactor": 0.0, "roughnessFactor": roughness},
            "extras": {"glow": glow, "gloss": gloss}
        });
        if let Some(name) = name {
            m["name"] = json!(name);
            m["extras"]["closed"] = json!(true);
        }
        m
    };
    json!([material(Some("cubes"), 0.55, 0.30, 0.22), material(Some("glasses"), 0.30, 0.45, 0.22), material(None, 0.0, 0.90, 0.10), material(None, 0.80, 0.0, 0.2)])
}

/// The figure as a glTF binary.
pub fn glb() -> Vec<u8> {
    let being = being();
    let mut data = Data::default();
    let cubes = data.surface(&body(&being), 0, true);
    let spare = data.surface(&loose(&being), 0, true);
    let glasses = data.surface(&face::glasses(&HEAD), 1, false);
    let mut faces = Vec::new();
    for (piece, material) in face::face(&HEAD).iter().zip([2, 3]) {
        let mut p = data.surface(&piece.mesh, material, false);
        p["targets"] = piece.moves.iter().map(|m| json!({"POSITION": data.points(m)})).collect();
        faces.push(p);
    }

    // The nodes: its bones, the pieces of its face under its head, the loose cubes' joints there
    // too, and the two surfaces that hang from joints.
    let from = |bone: usize| BONES[bone].1.map(at).unwrap_or(Vec3::ZERO);
    let mut nodes: Vec<Value> = (0..BONES.len())
        .map(|k| {
            let children: Vec<usize> = (0..BONES.len()).filter(|c| BONES[*c].1 == Some(k)).collect();
            let mut node = json!({"name": BONES[k].0, "translation": (at(k) - from(k)).to_array()});
            if !children.is_empty() {
                node["children"] = json!(children);
            }
            node
        })
        .collect();
    let back = (-at(HEAD_BONE)).to_array();
    let worn = nodes.len();
    nodes.push(json!({"name": "Glasses", "mesh": 2, "translation": back}));
    nodes.push(json!({"name": "Face", "mesh": 3, "translation": back}));
    let first_loose = nodes.len();
    for (k, l) in being.loose.iter().enumerate() {
        nodes.push(json!({"name": format!("Cube{k}"), "translation": l.open.at.to_array(), "rotation": l.open.turn.to_array(), "scale": Vec3::splat(l.open.size).to_array()}));
    }
    let end = nodes.len();
    nodes[HEAD_BONE]["children"] = json!((worn..end).collect::<Vec<_>>());
    nodes.push(json!({"name": "Body", "mesh": 0, "skin": 0}));
    nodes.push(json!({"name": "Loose", "mesh": 1, "skin": 1}));

    let binds: Vec<f32> = (0..BONES.len()).flat_map(|k| Mat4::from_translation(-at(k)).to_cols_array()).collect();
    let binds = data.floats("MAT4", 16, &binds);
    let animations = moves::animations(&being, &mut data, first_loose);
    let description = json!({
        "asset": {"version": "2.0", "generator": "Spatiand's Spati"},
        "scene": 0,
        "scenes": [{"nodes": [HIPS, end, end + 1]}],
        "nodes": nodes,
        "skins": [
            {"joints": (0..BONES.len()).collect::<Vec<_>>(), "inverseBindMatrices": binds, "skeleton": HIPS},
            // Each loose cube is made about its own joint: nothing to bring it there from.
            {"joints": (first_loose..end).collect::<Vec<_>>(), "skeleton": HEAD_BONE},
        ],
        "meshes": [
            {"name": "Body", "primitives": [cubes]},
            // Not counted in how tall it is (`figure::parse`): they fly over its head.
            {"name": "Loose", "primitives": [spare], "extras": {"loose": true}},
            {"name": "Glasses", "primitives": [glasses]},
            {"name": "Face", "primitives": faces, "extras": {"targetNames": face::names(), "overrideBlink": face::SHUT}},
        ],
        "materials": materials(),
        "animations": animations,
        "buffers": [{"byteLength": data.bin.len()}],
        "bufferViews": data.views,
        "accessors": data.accessors,
    });
    crate::motions::glb(&serde_json::to_vec(&description).expect("JSON"), &data.bin)
}

/// The figure, read as every figure is.
pub fn figure() -> Figure {
    figure::parse(&glb()).expect("Spati reads")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_it_offers_is_what_spatipal_is_told() {
        let told = spatiand_voice::figure::offers_of(&spatiand_voice::figure::description(&glb()).unwrap());
        assert_eq!(told, spatiand_voice::figure::spati());
    }

    #[test]
    fn it_is_the_same_every_time_and_light_enough_for_a_phone() {
        assert_eq!(glb(), glb());
        let f = figure();
        let points: usize = f.parts.iter().map(|p| p.positions.len()).sum();
        let triangles: usize = f.parts.iter().map(|p| p.indices.len() / 3).sum();
        assert!(points < 16_000 && triangles < 30_000, "{points} points, {triangles} triangles");
        // Nothing painted on it to be drawn finer for, nothing cut out, and no inside to draw but
        // its face's: its eyes were gone at every blink at rest, and in every dance (2026-12-22).
        assert!(f.pictures.is_empty() && f.materials.iter().all(|m| m.cutoff == 0.0));
        assert_eq!(f.materials.iter().map(|m| (m.name.as_str(), m.closed)).collect::<Vec<_>>(), [("cubes", true), ("glasses", true), ("", false), ("", false)]);
    }

    #[test]
    fn it_has_a_gesture_and_a_face_for_each_thing_it_does() {
        let f = figure();
        let s = &f.skeleton;
        assert_eq!(s.bodies.len(), 1, "a person's body, for its poses");
        for state in ["idle", "listening", "attentive", "hearing", "transcribing", "thinking", "pondering", "working", "talking", "happy", "search", "music", "weather", "wave"] {
            assert!(s.clip(state).is_some(), "no {state}");
        }
        for (clip, face) in &f.faces {
            assert!(s.clip(clip).is_some() && f.expressions.contains_key(face), "{clip} with {face}");
        }
        for (clip, quiet) in &f.quiet {
            assert!(s.clip(clip).is_some() && s.clip(quiet).is_some(), "{clip} quiet as {quiet}");
        }
        assert_eq!(f.quiet.get("hearing").map(String::as_str), Some("attentive"), "its ear opens with the voice");
        // One glad face shuts its eyes: it does not blink over it.
        assert_eq!(f.shut, ["happy"]);
    }

    /// Through every one of its animations: it stands on the floor or over it, and what flies
    /// about it stays as near as the room's picture of it reaches.
    #[test]
    fn it_never_sinks_into_the_floor_nor_flies_out_of_its_picture() {
        let f = figure();
        let s = &f.skeleton;
        let tall = f.high.z - f.low.z;
        for (k, clip) in s.clips.iter().enumerate() {
            for step in 0..12 {
                let mut local = s.rest();
                s.sample(k, clip.duration * step as f32 / 12.0, &mut local);
                let world = s.world(&local);
                for part in &f.parts {
                    let Some((at, _)) = s.place(&part.moves, &world, &[]) else { continue };
                    let (mut low, mut high) = (f32::MAX, f32::MIN);
                    for p in &at {
                        low = low.min(p[2]);
                        high = high.max(p[2]);
                    }
                    assert!(low > f.low.z - 0.03 * tall, "{} at {step}/12 is {:.3} of its height under the floor", clip.name, (f.low.z - low) / tall);
                    let room = f.over + 0.24 * tall;
                    assert!(high < f.high.z + room, "{} at {step}/12 is {:.3} of its height over its head", clip.name, (high - f.high.z) / tall);
                }
            }
        }
    }

    /// Asked to spin, or to dance, at any moment of the same: no joint is turned from one picture
    /// to the next by more than it can be seen to go.
    #[test]
    fn asked_again_in_the_middle_of_a_spin_it_does_not_snap_round() {
        let s = figure().skeleton;
        let (frame, fade_s) = (1.0 / 90.0, 0.3);
        for name in ["spin", "dance"] {
            let k = s.clip(name).unwrap();
            let at = |t: f32| {
                let mut local = s.rest();
                s.sample(k, t.min(s.clips[k].duration), &mut local);
                local
            };
            for step in 0..60 {
                let left = at(s.clips[k].duration * step as f32 / 60.0);
                let mut fade = crate::figure::Fade::new(left.clone());
                let mut last = left;
                for n in 0..=(fade_s / frame) as usize {
                    let t = n as f32 * frame;
                    let u = t / fade_s;
                    let mut now = at(t);
                    fade.over(&mut now, u * u * (3.0 - 2.0 * u));
                    for (i, (a, b)) in last.iter().zip(&now).enumerate() {
                        let turned = a.r.angle_between(b.r).to_degrees();
                        assert!(turned < 25.0, "{name} asked at {step}/60: {} turns {turned:.0} degrees in the picture at {t:.2} s", s.nodes[i].name);
                    }
                    last = now;
                }
            }
        }
    }

    /// What starts over does it unseen: a raindrop at the floor and one at the top are two keys
    /// of one cube, which goes up from the one to the other in between.
    #[test]
    fn nothing_about_it_streaks_from_where_it_ends_to_where_it_starts_over() {
        let s = figure().skeleton;
        let k = s.clip("weather").unwrap();
        let sampled = |t: f32| {
            let mut local = s.rest();
            s.sample(k, t, &mut local);
            local
        };
        let (mut last, frame) = (sampled(0.0), 1.0 / 90.0);
        for n in 1..=(s.clips[k].duration / frame) as usize {
            let now = sampled(n as f32 * frame);
            for (a, b) in last.iter().zip(&now) {
                // As large as a raindrop a tenth grown, at least, and not the body's.
                let seen = a.s.x.min(b.s.x);
                assert!(!(seen > 0.0005 && seen < 0.5 && a.t.distance(b.t) > 0.03), "{:.1} mm of it goes {:.3} at {:.2} s", seen * 1000.0, a.t.distance(b.t), n as f32 * frame);
            }
            last = now;
        }
    }
}
