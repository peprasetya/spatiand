use super::*;
use crate::motions::{read as read_motion, sniff, Kind, Sniffed};

const GENERIC: &[u8] = include_bytes!("../arrays/data/generic.anim");
const HUMANOID: &[u8] = include_bytes!("../arrays/data/humanoid.anim");

#[test]
fn unity_s_yaml_is_read() {
    let y = parse("AnimationClip:\n  m_Name: Walk\n  m_Curve:\n  - time: 0\n    value: {x: 1, y: -2.5, z: 0, w: 1}\n  - time: 0.5\n    value: 3\n  m_Events: []\n  path: mixamorig:Hips/mixamorig:Spine\n").unwrap();
    let c = y.get("AnimationClip").unwrap();
    assert_eq!(c.get("m_Name").and_then(Y::text), Some("Walk"));
    let keys = c.get("m_Curve").unwrap().list();
    assert_eq!(keys.len(), 2);
    assert_eq!(four(keys[0].get("value")), [1.0, -2.5, 0.0, 1.0]);
    assert_eq!(keys[1].get("value").and_then(Y::number), Some(3.0));
    assert_eq!(c.get("path").and_then(Y::text), Some("mixamorig:Hips/mixamorig:Spine"));
    assert_eq!(c.get("m_Events"), Some(&Y::List(Vec::new())));
}

#[test]
fn a_generic_clip_plays() {
    assert_eq!(sniff("walk.anim", &GENERIC[..8192], &GENERIC[GENERIC.len() - 8192..]), Sniffed::Motion(Kind::Unity));
    let (m, kind) = read_motion("walk.anim", GENERIC).unwrap();
    assert_eq!((kind, m.frames.len()), (Kind::Unity, 7));
    assert!(m.looping);
    assert!((0.8..1.1).contains(&m.skeleton.offsets[0][1]), "{:?}", m.skeleton.offsets[0]);
}

#[test]
fn a_humanoid_clip_plays_approximately() {
    assert_eq!(sniff("walk.anim", &HUMANOID[..8192], &HUMANOID[HUMANOID.len() - 8192..]), Sniffed::Motion(Kind::Unity));
    let (m, kind) = read_motion("walk.anim", HUMANOID).unwrap();
    assert_eq!((kind, m.frames.len()), (Kind::UnityHumanoid, 7));
}

/// A skeleton's own poses give the same motion whatever its bones' turns at rest.
#[test]
fn a_clip_s_bones_turned_at_rest_change_nothing() {
    let names: Vec<String> = ["Hips", "LeftUpLeg", "LeftLeg", "LeftFoot", "RightUpLeg", "RightLeg", "RightFoot", "Spine", "Spine1", "Neck", "Head", "LeftShoulder", "LeftArm", "LeftForeArm", "LeftHand", "RightShoulder", "RightArm", "RightForeArm", "RightHand"].iter().map(|s| s.to_string()).collect();
    let parents = [None, Some(0), Some(1), Some(2), Some(0), Some(4), Some(5), Some(0), Some(7), Some(8), Some(9), Some(8), Some(11), Some(12), Some(13), Some(8), Some(15), Some(16), Some(17)];
    let offsets = [[0.0, 0.95, 0.0], [0.09, -0.06, 0.0], [0.0, -0.42, 0.0], [0.0, -0.42, 0.0], [-0.09, -0.06, 0.0], [0.0, -0.42, 0.0], [0.0, -0.42, 0.0], [0.0, 0.12, 0.0], [0.0, 0.14, 0.0], [0.0, 0.2, 0.0], [0.0, 0.1, 0.0], [0.03, 0.1, 0.0], [0.12, 0.0, 0.0], [0.27, 0.0, 0.0], [0.25, 0.0, 0.0], [-0.03, 0.1, 0.0], [-0.12, 0.0, 0.0], [-0.27, 0.0, 0.0], [-0.25, 0.0, 0.0]];
    // A pose for each of 5 frames: every bone a little turned.
    let pose = |f: usize, j: usize| Quat::from_euler(EulerRot::XYZ, 0.1 * (f as f32 + 1.0) * ((j % 3) as f32 - 1.0), 0.07 * j as f32 * (f as f32).sin(), 0.05 * (f + j) as f32 % 0.3);
    let clip = |rest: &dyn Fn(usize) -> Quat| -> Vec<Vec<(Vec3, Quat)>> {
        (0..5)
            .map(|f| {
                // The world, then each bone's frame turned by its own rest turn, and as its parent's.
                let mut world: Vec<(Vec3, Quat)> = Vec::new();
                for j in 0..names.len() {
                    let w = match parents[j] {
                        Some(p) => (world[p].0 + world[p].1 * Vec3::from(offsets[j]), world[p].1 * pose(f, j)),
                        None => (Vec3::from(offsets[j]), pose(f, j)),
                    };
                    world.push(w);
                }
                (0..names.len())
                    .map(|j| {
                        let frame = world[j].1 * rest(j);
                        match parents[j] {
                            Some(p) => {
                                let pf = world[p].1 * rest(p);
                                (pf.inverse() * (world[j].0 - world[p].0), (pf.inverse() * frame).normalize())
                            }
                            None => (world[j].0, frame),
                        }
                    })
                    .collect()
            })
            .collect()
    };
    let a = rig_from_poses(&names, &parents, &clip(&|_| Quat::IDENTITY), 30.0).unwrap();
    let b = rig_from_poses(&names, &parents, &clip(&|j| Quat::from_euler(EulerRot::ZXY, 0.3 * j as f32, 1.1 - 0.2 * j as f32, 0.7)), 30.0).unwrap();
    for (fa, fb) in a.frames.iter().zip(&b.frames) {
        assert!((fa.0 - fb.0).length() < 1e-3);
        for (qa, qb) in fa.1.iter().zip(&fb.1) {
            assert!(qa.angle_between(*qb) < 1e-2, "{qa} {qb}");
        }
    }
}

#[test]
fn a_clip_of_no_body_and_a_binary_one_are_told() {
    let material = b"%YAML 1.1\n--- !u!74 &7400000\nAnimationClip:\n  m_RotationCurves: []\n  m_EulerCurves: []\n  m_FloatCurves:\n  - curve:\n      m_Curve: []\n    attribute: material._Color.r\n    path: Lamp\n";
    assert_eq!(sniff("glow.anim", material, &[]), Sniffed::Unity);
    assert!(read_motion("glow.anim", material).is_err());
    // A serialized file's header: sizes big-endian, format 22, Unity's version.
    let mut binary = vec![0u8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 22, 0, 0, 0, 0];
    binary.extend(b"\0\0\0\0\0\0\0\0\0\0\0\x80\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\02022.3.5f1\0");
    binary.extend([0u8; 200]);
    assert_eq!(sniff("walk.anim", &binary, &[]), Sniffed::Unity);
    assert!(read_motion("walk.anim", &binary).unwrap_err().contains("Force Text"));
}

#[test]
fn broken_and_cut_clips_are_refused_never_a_crash() {
    for b in [GENERIC, HUMANOID] {
        for k in (0..b.len()).step_by(b.len() / 300) {
            let _ = read_motion("x.anim", &b[..k]);
        }
        let mut x = 5u64;
        for _ in 0..60 {
            let mut c = b.to_vec();
            for _ in 0..8 {
                x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let at = (x >> 33) as usize % c.len();
                c[at] = b"{}[]:- \n,x0"[(x >> 20) as usize % 11];
            }
            let _ = read_motion("x.anim", &c);
        }
    }
    // Nesting deeper than is read.
    let deep = format!("AnimationClip:\n  a: {}{}\n", "[".repeat(10_000), "]".repeat(10_000));
    let _ = parse(&deep);
}
