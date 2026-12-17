//! The built-in figure a motion is shown on unless another is chosen (the owner, 2026-12-17:
//! "Force the default neutral built-in figure"): a mannequin of smooth pieces on a person's
//! skeleton -- no face, no clothes, one quiet grey -- with a small nose to say where it faces.
//!
//! Made here as a glTF binary, each piece hanging from one bone, and read by the same reader as
//! every figure ([`crate::figure::parse`]), so that a motion plays on it exactly as it plays on a
//! pal's figure: by `crate::play::clip`. Nothing of it is a file on the machine.

use glam::Vec3;
use serde_json::json;

use crate::figure::{self, Figure};

/// Its bones: name, parent, where its joint is (metres; +Y up, facing +Z, its left at +X). A
/// T-pose, arms out.
const BONES: &[(&str, Option<&str>, [f32; 3])] = &[
    ("Hips", None, [0.0, 0.95, 0.0]),
    ("Spine", Some("Hips"), [0.0, 1.05, -0.005]),
    ("Spine1", Some("Spine"), [0.0, 1.17, -0.01]),
    ("Spine2", Some("Spine1"), [0.0, 1.29, -0.01]),
    ("Neck", Some("Spine2"), [0.0, 1.45, -0.015]),
    ("Head", Some("Neck"), [0.0, 1.55, 0.0]),
    ("LeftShoulder", Some("Spine2"), [0.035, 1.40, -0.01]),
    ("LeftArm", Some("LeftShoulder"), [0.175, 1.41, -0.02]),
    ("LeftForeArm", Some("LeftArm"), [0.45, 1.41, -0.02]),
    ("LeftHand", Some("LeftForeArm"), [0.70, 1.41, -0.01]),
    ("LeftUpLeg", Some("Hips"), [0.09, 0.91, 0.0]),
    ("LeftLeg", Some("LeftUpLeg"), [0.095, 0.50, 0.005]),
    ("LeftFoot", Some("LeftLeg"), [0.10, 0.085, -0.02]),
    ("LeftToeBase", Some("LeftFoot"), [0.105, 0.02, 0.11]),
    ("RightShoulder", Some("Spine2"), [-0.035, 1.40, -0.01]),
    ("RightArm", Some("RightShoulder"), [-0.175, 1.41, -0.02]),
    ("RightForeArm", Some("RightArm"), [-0.45, 1.41, -0.02]),
    ("RightHand", Some("RightForeArm"), [-0.70, 1.41, -0.01]),
    ("RightUpLeg", Some("Hips"), [-0.09, 0.91, 0.0]),
    ("RightLeg", Some("RightUpLeg"), [-0.095, 0.50, 0.005]),
    ("RightFoot", Some("RightLeg"), [-0.10, 0.085, -0.02]),
    ("RightToeBase", Some("RightFoot"), [-0.105, 0.02, 0.11]),
];

fn bone(name: &str) -> usize {
    BONES.iter().position(|b| b.0 == name).expect("a bone of the figure")
}

fn at(name: &str) -> Vec3 {
    Vec3::from(BONES[bone(name)].2)
}

/// A surface being made: places, normals, the bone each corner hangs from, triangles.
#[derive(Default)]
struct Mesh {
    positions: Vec<Vec3>,
    normals: Vec<Vec3>,
    bones: Vec<u16>,
    indices: Vec<u32>,
}

impl Mesh {
    /// A rounded piece from `a` to `b`, `ra` thick at `a` and `rb` at `b` (a capsule that tapers),
    /// flattened across by `flat` (1 round; less, flatter from front to back), on bone `on`.
    fn capsule(&mut self, a: Vec3, b: Vec3, ra: f32, rb: f32, flat: f32, on: &str) {
        let axis = (b - a).normalize_or(Vec3::Y);
        // Across: as near the world's front as the axis allows, so that `flat` is front to back.
        let front = (Vec3::Z - axis * axis.dot(Vec3::Z)).normalize_or((Vec3::X - axis * axis.dot(Vec3::X)).normalize());
        let side = axis.cross(front);
        let (half, around) = (9usize, 24usize);
        let first = self.positions.len() as u32;
        // Rows from a's tip round to its middle, then from b's middle round to b's tip.
        let rows: Vec<(f32, Vec3, f32)> = (0..=half)
            .map(|i| (std::f32::consts::FRAC_PI_2 * i as f32 / half as f32, a, ra))
            .chain((0..=half).map(|i| (std::f32::consts::FRAC_PI_2 * (1.0 + i as f32 / half as f32), b, rb)))
            .collect();
        for (theta, centre, r) in &rows {
            let (s, c) = theta.sin_cos();
            // -1 at a's tip, 1 at b's.
            let along = -c;
            for j in 0..=around {
                let phi = std::f32::consts::TAU * j as f32 / around as f32;
                let (sp, cp) = phi.sin_cos();
                let dir = side * cp * s + front * sp * s * flat + axis * along;
                let normal = (side * cp * s + front * sp * s / flat.max(0.2) + axis * along).normalize();
                self.positions.push(*centre + dir * *r);
                self.normals.push(normal);
                self.bones.push(bone(on) as u16);
            }
        }
        for i in 0..rows.len() - 1 {
            for j in 0..around {
                let k = first + (i * (around + 1) + j) as u32;
                let next = k + around as u32 + 1;
                self.indices.extend_from_slice(&[k, next, k + 1, k + 1, next, next + 1]);
            }
        }
    }

    /// A rounded lump at `c`, `r` across each way, on bone `on`.
    fn lump(&mut self, c: Vec3, r: Vec3, on: &str) {
        let (rings, around) = (16usize, 24usize);
        let first = self.positions.len() as u32;
        for i in 0..=rings {
            let theta = std::f32::consts::PI * i as f32 / rings as f32;
            let (s, cy) = theta.sin_cos();
            for j in 0..=around {
                let phi = std::f32::consts::TAU * j as f32 / around as f32;
                let (sp, cp) = phi.sin_cos();
                let unit = Vec3::new(cp * s, cy, sp * s);
                self.positions.push(c + unit * r);
                self.normals.push((unit / r).normalize());
                self.bones.push(bone(on) as u16);
            }
        }
        for i in 0..rings {
            for j in 0..around {
                let k = first + (i * (around + 1) + j) as u32;
                let next = k + around as u32 + 1;
                self.indices.extend_from_slice(&[k, k + 1, next, k + 1, next + 1, next]);
            }
        }
    }
}

/// The figure as a glTF binary.
pub fn glb() -> Vec<u8> {
    let mut m = Mesh::default();
    // The body.
    m.lump(Vec3::new(0.0, 0.96, -0.005), Vec3::new(0.155, 0.125, 0.105), "Hips");
    m.lump(Vec3::new(0.0, 1.09, -0.006), Vec3::new(0.138, 0.135, 0.094), "Spine");
    m.lump(Vec3::new(0.0, 1.20, -0.01), Vec3::new(0.152, 0.135, 0.10), "Spine1");
    m.lump(Vec3::new(0.0, 1.32, -0.012), Vec3::new(0.175, 0.145, 0.105), "Spine2");
    m.capsule(at("Neck") + Vec3::new(0.0, -0.02, 0.0), at("Head") + Vec3::new(0.0, 0.02, 0.005), 0.05, 0.047, 1.0, "Neck");
    m.lump(Vec3::new(0.0, 1.645, 0.012), Vec3::new(0.085, 0.112, 0.102), "Head");
    // A small nose: where it faces.
    m.lump(Vec3::new(0.0, 1.635, 0.112), Vec3::new(0.014, 0.022, 0.02), "Head");
    for (side, s) in [("Left", 1.0f32), ("Right", -1.0)] {
        let b = |name: &str| format!("{side}{name}");
        // The shoulder's round, the arm, the forearm, the hand.
        m.lump(at(&b("Arm")) + Vec3::new(-0.01 * s, 0.0, 0.0), Vec3::new(0.06, 0.055, 0.055), &b("Shoulder"));
        m.capsule(at(&b("Arm")), at(&b("ForeArm")), 0.05, 0.04, 0.92, &b("Arm"));
        m.capsule(at(&b("ForeArm")), at(&b("Hand")), 0.038, 0.03, 0.88, &b("ForeArm"));
        m.lump(at(&b("Hand")) + Vec3::new(0.075 * s, 0.0, 0.0), Vec3::new(0.08, 0.022, 0.045), &b("Hand"));
        m.lump(at(&b("Hand")) + Vec3::new(0.035 * s, -0.005, 0.045), Vec3::new(0.035, 0.018, 0.018), &b("Hand"));
        // The thigh, the shin, the foot.
        m.capsule(at(&b("UpLeg")), at(&b("Leg")), 0.075, 0.05, 0.95, &b("UpLeg"));
        m.capsule(at(&b("Leg")), at(&b("Foot")), 0.05, 0.035, 0.95, &b("Leg"));
        m.capsule(at(&b("Foot")) + Vec3::new(0.0, -0.035, -0.04), at(&b("ToeBase")) + Vec3::new(0.0, -0.005, 0.02), 0.04, 0.035, 0.75, &b("Foot"));
    }

    // Its data: places, normals, joints, weights, triangles.
    let mut bin: Vec<u8> = Vec::new();
    let count = m.positions.len();
    let views_at = |bin: &Vec<u8>| bin.len();
    let p0 = views_at(&bin);
    let (mut low, mut high) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    for p in &m.positions {
        low = low.min(*p);
        high = high.max(*p);
        bin.extend(p.to_array().iter().flat_map(|f| f.to_le_bytes()));
    }
    let n0 = views_at(&bin);
    for n in &m.normals {
        bin.extend(n.to_array().iter().flat_map(|f| f.to_le_bytes()));
    }
    let j0 = views_at(&bin);
    for b in &m.bones {
        for v in [*b, 0, 0, 0] {
            bin.extend(v.to_le_bytes());
        }
    }
    let w0 = views_at(&bin);
    for _ in 0..count {
        for v in [1.0f32, 0.0, 0.0, 0.0] {
            bin.extend(v.to_le_bytes());
        }
    }
    let i0 = views_at(&bin);
    for i in &m.indices {
        bin.extend(i.to_le_bytes());
    }
    let b0 = views_at(&bin);
    for (_, _, p) in BONES {
        // The inverse of each joint's place at rest: a move back to where the mesh is made.
        let inverse = glam::Mat4::from_translation(-Vec3::from(*p));
        bin.extend(inverse.to_cols_array().iter().flat_map(|f| f.to_le_bytes()));
    }
    let end = views_at(&bin);

    let nodes: Vec<serde_json::Value> = BONES
        .iter()
        .enumerate()
        .map(|(i, (name, parent, p))| {
            let from = parent.map(|q| Vec3::from(BONES[bone(q)].2)).unwrap_or(Vec3::ZERO);
            let children: Vec<usize> = BONES.iter().enumerate().filter(|(_, b)| b.1 == Some(*name)).map(|(k, _)| k).collect();
            let _ = i;
            let t = Vec3::from(*p) - from;
            let mut node = json!({"name": name, "translation": [t.x, t.y, t.z]});
            if !children.is_empty() {
                node["children"] = json!(children);
            }
            node
        })
        .chain(std::iter::once(json!({"name": "Mannequin", "mesh": 0, "skin": 0})))
        .collect();
    let mesh_node = BONES.len();
    let description = json!({
        "asset": {"version": "2.0", "generator": "Spatiand's neutral figure"},
        "scene": 0,
        "scenes": [{"nodes": [0, mesh_node]}],
        "nodes": nodes,
        "skins": [{"joints": (0..BONES.len()).collect::<Vec<_>>(), "inverseBindMatrices": 5, "skeleton": 0}],
        "meshes": [{"name": "Mannequin", "primitives": [{"attributes": {"POSITION": 0, "NORMAL": 1, "JOINTS_0": 2, "WEIGHTS_0": 3}, "indices": 4, "material": 0}]}],
        "materials": [{"name": "body", "pbrMetallicRoughness": {"baseColorFactor": [0.70, 0.71, 0.74, 1.0], "metallicFactor": 0.0, "roughnessFactor": 0.55}}],
        "buffers": [{"byteLength": end}],
        "bufferViews": [
            {"buffer": 0, "byteOffset": p0, "byteLength": n0 - p0},
            {"buffer": 0, "byteOffset": n0, "byteLength": j0 - n0},
            {"buffer": 0, "byteOffset": j0, "byteLength": w0 - j0},
            {"buffer": 0, "byteOffset": w0, "byteLength": i0 - w0},
            {"buffer": 0, "byteOffset": i0, "byteLength": b0 - i0},
            {"buffer": 0, "byteOffset": b0, "byteLength": end - b0},
        ],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": count, "type": "VEC3", "min": low.to_array(), "max": high.to_array()},
            {"bufferView": 1, "componentType": 5126, "count": count, "type": "VEC3"},
            {"bufferView": 2, "componentType": 5123, "count": count, "type": "VEC4"},
            {"bufferView": 3, "componentType": 5126, "count": count, "type": "VEC4"},
            {"bufferView": 4, "componentType": 5125, "count": m.indices.len(), "type": "SCALAR"},
            {"bufferView": 5, "componentType": 5126, "count": BONES.len(), "type": "MAT4"},
        ],
    });
    crate::motions::glb(&serde_json::to_vec(&description).expect("JSON"), &bin)
}

/// The figure, read as every figure is.
pub fn figure() -> Figure {
    figure::parse(&glb()).expect("the neutral figure reads")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_neutral_figure_is_a_body_that_moves() {
        let f = figure();
        assert_eq!(f.skeleton.bodies.len(), 1, "a person's body is found in it");
        let body = &f.skeleton.bodies[0];
        assert_eq!(f.skeleton.nodes[body.hips].name, "Hips");
        assert_eq!(f.skeleton.nodes[body.arms[0].upper].name, "LeftArm");
        assert_eq!(f.skeleton.nodes[body.legs[1].end].name, "RightFoot");
        assert!(matches!(f.parts[0].moves, figure::Moves::Skin { .. }));
        // About as tall as a person, standing on the floor (the room's frame: z up).
        assert!((f.high.z - 1.76).abs() < 0.03 && f.low.z.abs() < 0.02, "{:?} {:?}", f.low, f.high);
    }

    #[test]
    fn its_surfaces_face_outwards() {
        let mut m = Mesh::default();
        m.lump(Vec3::ZERO, Vec3::new(0.1, 0.2, 0.1), "Hips");
        m.capsule(Vec3::ZERO, Vec3::new(0.3, 0.1, 0.0), 0.05, 0.03, 0.9, "LeftArm");
        let mut wrong = 0;
        for t in m.indices.chunks_exact(3) {
            let (a, b, c) = (m.positions[t[0] as usize], m.positions[t[1] as usize], m.positions[t[2] as usize]);
            let n = (b - a).cross(c - a);
            if n.length() > 1e-9 && n.dot(m.normals[t[0] as usize] + m.normals[t[1] as usize] + m.normals[t[2] as usize]) < 0.0 {
                wrong += 1;
            }
        }
        assert_eq!(wrong, 0, "triangles wound inwards");
    }
}
