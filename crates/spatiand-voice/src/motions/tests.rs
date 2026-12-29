use super::*;
use serde_json::json;

/// Where each joint of a motion is in frame `f`, as the room turns them: R = R_parent * r.
fn places(m: &Motion, f: usize) -> Vec<Vec3> {
    let n = m.skeleton.joints.len();
    let mut world = vec![(Vec3::ZERO, Quat::IDENTITY); n];
    for j in 0..n {
        let q = Quat::from_array(m.frames[f].rotations[j]);
        world[j] = match m.skeleton.parents[j] {
            p if p >= 0 => {
                let (pp, pw) = world[p as usize];
                (pp + pw * Vec3::from(m.skeleton.offsets[j]), pw * q)
            }
            _ => (Vec3::from(m.frames[f].translation), q),
        };
    }
    world.into_iter().map(|(p, _)| p).collect()
}

/// Which way the left upper arm points in frame `f`: shoulder to elbow, one long.
fn left_arm(m: &Motion, f: usize) -> Vec3 {
    let at = places(m, f);
    (at[m.joint("L_Elbow").unwrap()] - at[m.joint("L_Shoulder").unwrap()]).normalize()
}

/// The pelvis to the head in frame `f`.
fn upright(m: &Motion, f: usize) -> Vec3 {
    let at = places(m, f);
    (at[m.joint("Head").unwrap()] - at[m.joint("Pelvis").unwrap()]).normalize()
}

/// Its left: the left hip from the right.
fn left(m: &Motion, f: usize) -> Vec3 {
    let at = places(m, f);
    (at[m.joint("L_Hip").unwrap()] - at[m.joint("R_Hip").unwrap()]).normalize()
}

// ---- Second Life's .anim, made byte by byte as the viewer writes it.

fn sl_pack(x: f32, low: f32, high: f32) -> u16 {
    (((x - low) / (high - low)) * 65535.0).round().clamp(0.0, 65535.0) as u16
}

/// An SL animation of `duration` seconds: (bone, [(time, quaternion in SL's frame)]), and the
/// pelvis's places.
pub(crate) fn sl_file(duration: f32, looping: bool, bones: &[(&str, Vec<(f32, Quat)>)], pelvis: &[(f32, Vec3)]) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend(1u16.to_le_bytes());
    b.extend(0u16.to_le_bytes());
    b.extend(3i32.to_le_bytes());
    b.extend(duration.to_le_bytes());
    b.extend(b"\0");
    b.extend(0f32.to_le_bytes());
    b.extend(duration.to_le_bytes());
    b.extend((looping as i32).to_le_bytes());
    b.extend(0.3f32.to_le_bytes());
    b.extend(0.3f32.to_le_bytes());
    b.extend(1u32.to_le_bytes());
    let n = bones.len() + usize::from(!pelvis.is_empty() && !bones.iter().any(|(b, _)| *b == "mPelvis"));
    b.extend((n as u32).to_le_bytes());
    let mut write = |name: &str, rots: &[(f32, Quat)], places: &[(f32, Vec3)]| {
        b.extend(name.as_bytes());
        b.push(0);
        b.extend(3i32.to_le_bytes());
        b.extend((rots.len() as i32).to_le_bytes());
        for (t, q) in rots {
            let q = if q.w < 0.0 { -*q } else { *q };
            for v in [sl_pack(*t, 0.0, duration), sl_pack(q.x, -1.0, 1.0), sl_pack(q.y, -1.0, 1.0), sl_pack(q.z, -1.0, 1.0)] {
                b.extend(v.to_le_bytes());
            }
        }
        b.extend((places.len() as i32).to_le_bytes());
        for (t, p) in places {
            for v in [sl_pack(*t, 0.0, duration), sl_pack(p.x, -5.0, 5.0), sl_pack(p.y, -5.0, 5.0), sl_pack(p.z, -5.0, 5.0)] {
                b.extend(v.to_le_bytes());
            }
        }
    };
    for (name, rots) in bones {
        let places: &[(f32, Vec3)] = if *name == "mPelvis" { pelvis } else { &[] };
        write(name, rots, places);
    }
    if !pelvis.is_empty() && !bones.iter().any(|(b, _)| *b == "mPelvis") {
        write("mPelvis", &[], pelvis);
    }
    b.extend(0i32.to_le_bytes());
    b
}

#[test]
fn a_second_life_animation_raises_the_arm_it_raises() {
    // SL's frame: +X front, +Y left, +Z up. The left arm out along +Y, turned 80 degrees about
    // +X (its front) lifts it up to +Z.
    let up = Quat::from_rotation_x(80f32.to_radians());
    // The body bowed forward from the torso: about +Y (its left), towards +X (its front).
    let bow = Quat::from_rotation_y(40f32.to_radians());
    let bytes = sl_file(2.0, true, &[("mShoulderLeft", vec![(0.0, Quat::IDENTITY), (2.0, up)]), ("mTorso", vec![(0.0, Quat::IDENTITY), (2.0, bow)]), ("mFaceJaw", vec![(0.0, Quat::IDENTITY)])], &[(0.0, Vec3::ZERO), (2.0, Vec3::new(0.5, 0.0, 0.0))]);
    assert_eq!(sniff("dance.anim", &bytes, &[]), Sniffed::Motion(Kind::SecondLife));
    let (m, kind) = read("dance.anim", &bytes).unwrap();
    assert_eq!(kind, Kind::SecondLife);
    assert!(m.looping);
    assert_eq!(m.fps, 30.0);
    assert_eq!(m.frames.len(), 61);
    // At first the arm is out to its left (+X in a motion), upright, facing +Z.
    assert!(left_arm(&m, 0).dot(Vec3::X) > 0.95, "{:?}", left_arm(&m, 0));
    assert!(upright(&m, 0).y > 0.95);
    assert!(left(&m, 0).x > 0.95);
    // At the end, raised: up, and leaning forward with the body bowed.
    let end = left_arm(&m, 60);
    assert!(end.y > 0.7 && end.z > 0.5, "{end:?}");
    // Bowed towards its front, the motion's +Z.
    assert!(upright(&m, 60).z > 0.4, "{:?}", upright(&m, 60));
    // The pelvis went half a metre forward: the motion's +Z.
    let moved = Vec3::from(m.frames[60].translation) - Vec3::from(m.frames[0].translation);
    assert!((moved.z - 0.5).abs() < 0.02 && moved.x.abs() < 0.02, "{moved:?}");
}

#[test]
fn what_is_not_a_second_life_animation_says_so() {
    assert_eq!(sniff("walk.anim", b"%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n", &[]), Sniffed::Unity);
    assert!(read("walk.anim", b"%YAML 1.1\n").unwrap_err().contains("Unity"));
    assert_eq!(sniff("x.anim", b"\x07\x00\x00\x00rest of it", &[]), Sniffed::Other);
    // Cut short anywhere: an error, never a panic.
    let bytes = sl_file(1.0, false, &[("mShoulderLeft", vec![(0.0, Quat::IDENTITY), (1.0, Quat::IDENTITY)])], &[]);
    for cut in 0..bytes.len() - 4 {
        let _ = read("x.anim", &bytes[..cut]);
    }
    // Keys that claim more than the file has.
    let mut lying = bytes.clone();
    let at = lying.windows(13).position(|w| w == b"mShoulderLeft").unwrap() + 14 + 4;
    lying[at..at + 4].copy_from_slice(&i32::MAX.to_le_bytes());
    assert!(read("x.anim", &lying).unwrap_err().contains("past its end"));
    // Only Bento's bones: nothing of a body.
    let face = sl_file(1.0, false, &[("mFaceJaw", vec![(0.0, Quat::IDENTITY)])], &[]);
    assert!(read("x.anim", &face).unwrap_err().contains("none of a body"));
}

// ---- JSON

/// hemera's own: SMPL's 22 joints, two frames.
fn hemera() -> Value {
    let joints = ["Pelvis", "L_Hip", "R_Hip", "Spine1", "L_Knee", "R_Knee", "Spine2", "L_Ankle", "R_Ankle", "Spine3", "L_Foot", "R_Foot", "Neck", "L_Collar", "R_Collar", "Head", "L_Shoulder", "R_Shoulder", "L_Elbow", "R_Elbow", "L_Wrist", "R_Wrist"];
    let parents: Vec<i32> = SMPL_JOINTS.iter().map(|(_, p)| *p).collect();
    let frame = json!({"translation": [0.0, 0.97, 0.0], "rotations": vec![[0.0, 0.0, 0.0, 1.0]; 22]});
    json!({"object": "motion", "fps": 30, "loop": false, "seed": 3, "skeleton": {"joints": joints, "parents": parents, "offsets": SMPL_OFFSETS}, "frames": [frame.clone(), frame]})
}

#[test]
fn hemeras_motion_and_one_kept_with_its_words() {
    let text = hemera().to_string();
    assert_eq!(sniff("wave.json", text.as_bytes(), &[]), Sniffed::Motion(Kind::Hemera));
    let (m, kind) = read("wave.json", text.as_bytes()).unwrap();
    assert_eq!((kind, m.frames.len(), m.seed), (Kind::Hemera, 2, 3));
    let kept = json!({"prompt": "a wave", "seed": 3, "duration": 2.0, "motion": hemera()}).to_string();
    assert_eq!(sniff("wave.json", kept.as_bytes(), &[]), Sniffed::Motion(Kind::Hemera));
    assert_eq!(read("wave.json", kept.as_bytes()).unwrap().1, Kind::Hemera);
}

/// A Three.js clip of a person's bones, prefixed `prefix`, each turning nothing but the left
/// arm, which rises over a second; `places` gives each its place from its parent (a BVH made a
/// clip), in centimetres.
pub(crate) fn three_clip(prefix: &str, places: bool) -> Value {
    let bones = ["Hips", "Spine", "Spine1", "Neck", "Head", "LeftShoulder", "LeftArm", "LeftForeArm", "LeftHand", "RightShoulder", "RightArm", "RightForeArm", "RightHand", "LeftUpLeg", "LeftLeg", "LeftFoot", "LeftToeBase", "RightUpLeg", "RightLeg", "RightFoot", "RightToeBase"];
    let offsets: [[f32; 3]; 21] = [
        [0.0, 95.0, 0.0],
        [0.0, 10.0, 0.0],
        [0.0, 15.0, 0.0],
        [0.0, 15.0, 0.0],
        [0.0, 10.0, 0.0],
        [3.0, 10.0, 0.0],
        [12.0, 0.0, 0.0],
        [27.0, 0.0, 0.0],
        [25.0, 0.0, 0.0],
        [-3.0, 10.0, 0.0],
        [-12.0, 0.0, 0.0],
        [-27.0, 0.0, 0.0],
        [-25.0, 0.0, 0.0],
        [9.0, -6.0, 0.0],
        [0.0, -42.0, 0.0],
        [0.0, -42.0, 0.0],
        [0.0, -5.0, 13.0],
        [-9.0, -6.0, 0.0],
        [0.0, -42.0, 0.0],
        [0.0, -42.0, 0.0],
        [0.0, -5.0, 13.0],
    ];
    // Out along +X, turned 80 degrees about +Z: up.
    let up = Quat::from_rotation_z(80f32.to_radians());
    let mut tracks = Vec::new();
    for (k, b) in bones.iter().enumerate() {
        let name = format!("{prefix}{b}");
        let q = if *b == "LeftArm" { [0.0, 0.0, 0.0, 1.0].into_iter().chain(up.to_array()).collect::<Vec<f32>>() } else { vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0] };
        tracks.push(json!({"name": format!("{name}.quaternion"), "times": [0.0, 1.0], "values": q, "type": "quaternion"}));
        if places || k == 0 {
            let o = offsets[k];
            tracks.push(json!({"name": format!("{name}.position"), "times": [0.0], "values": o, "type": "vector"}));
        }
    }
    json!({"name": "raise", "duration": 1.0, "tracks": tracks, "uuid": "x", "blendMode": 2500})
}

#[test]
fn a_threejs_clip_by_its_own_places_or_by_names_alone() {
    for (prefix, places) in [("", true), ("mixamorig", false), ("", false)] {
        let text = three_clip(prefix, places).to_string();
        assert_eq!(sniff("raise.json", text.as_bytes(), &[]), Sniffed::Motion(Kind::Three), "{prefix} {places}");
        let (m, kind) = read("raise.json", text.as_bytes()).unwrap();
        assert_eq!(kind, Kind::Three);
        assert_eq!(m.frames.len(), 31);
        assert!(left_arm(&m, 0).x > 0.95, "{prefix} {places}: {:?}", left_arm(&m, 0));
        assert!(left_arm(&m, 30).y > 0.9, "{prefix} {places}: {:?}", left_arm(&m, 30));
        assert!(upright(&m, 0).y > 0.95);
    }
    // A list of clips, and `.bones[name]` tracks.
    let list = json!([{"name": "empty", "tracks": []}, three_clip("", true)]).to_string().replace("\"name\":\"LeftArm.quaternion\"", "\"name\":\".bones[LeftArm].quaternion\"");
    let (m, _) = read("clips.json", list.as_bytes()).unwrap();
    assert!(left_arm(&m, 30).y > 0.9);
}

#[test]
fn a_threejs_scene_plays_on_its_own_skeleton_turned_at_rest() {
    // The left arm's bone turned a quarter about Z at rest, its children's places given in its
    // own turned frame: the same T-pose in the world. The clip's turns are whole turns: the
    // left arm's at rest is `q`, raised `up * q`.
    let q = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
    let up = Quat::from_rotation_z(80f32.to_radians());
    let m = |t: Vec3, r: Quat| Mat4::from_rotation_translation(r, t).to_cols_array().to_vec();
    let mut clip = three_clip("", false);
    for t in clip["tracks"].as_array_mut().unwrap() {
        if t["name"] == "LeftArm.quaternion" {
            t["values"] = json!(q.to_array().into_iter().chain((up * q).to_array()).collect::<Vec<f32>>());
        }
    }
    let bone = |name: &str, t: Vec3, r: Quat, children: Vec<Value>| json!({"type": "Bone", "name": name, "matrix": m(t, r), "children": children});
    let arm = |s: f32, side: &str| {
        let r = if side == "Left" { q } else { Quat::IDENTITY };
        let along = |v: Vec3| r.inverse() * v;
        bone(&format!("{side}Shoulder"), Vec3::new(3.0 * s, 10.0, 0.0), Quat::IDENTITY, vec![bone(&format!("{side}Arm"), Vec3::new(12.0 * s, 0.0, 0.0), r, vec![bone(&format!("{side}ForeArm"), along(Vec3::new(27.0 * s, 0.0, 0.0)), Quat::IDENTITY, vec![bone(&format!("{side}Hand"), along(Vec3::new(25.0 * s, 0.0, 0.0)), Quat::IDENTITY, vec![])])])])
    };
    let leg = |s: f32, side: &str| bone(&format!("{side}UpLeg"), Vec3::new(9.0 * s, -6.0, 0.0), Quat::IDENTITY, vec![bone(&format!("{side}Leg"), Vec3::new(0.0, -42.0, 0.0), Quat::IDENTITY, vec![bone(&format!("{side}Foot"), Vec3::new(0.0, -42.0, 0.0), Quat::IDENTITY, vec![bone(&format!("{side}ToeBase"), Vec3::new(0.0, -5.0, 13.0), Quat::IDENTITY, vec![])])])]);
    let spine = bone("Spine1", Vec3::new(0.0, 15.0, 0.0), Quat::IDENTITY, vec![bone("Neck", Vec3::new(0.0, 15.0, 0.0), Quat::IDENTITY, vec![bone("Head", Vec3::new(0.0, 10.0, 0.0), Quat::IDENTITY, vec![])]), arm(1.0, "Left"), arm(-1.0, "Right")]);
    let hips = bone("Hips", Vec3::new(0.0, 95.0, 0.0), Quat::IDENTITY, vec![bone("Spine", Vec3::new(0.0, 10.0, 0.0), Quat::IDENTITY, vec![spine]), leg(1.0, "Left"), leg(-1.0, "Right")]);
    let scene = json!({"metadata": {"version": 4.6, "type": "Object", "generator": "Object3D.toJSON"}, "geometries": [], "animations": [clip], "object": {"type": "Scene", "name": "", "matrix": m(Vec3::ZERO, Quat::IDENTITY), "children": [{"type": "Object3D", "name": "Armature", "matrix": m(Vec3::ZERO, Quat::IDENTITY), "children": [hips]}]}});
    let text = scene.to_string();
    let head = &text.as_bytes()[..text.len().min(HEAD)];
    assert_eq!(sniff("scene.json", head, &[]), Sniffed::Motion(Kind::Three));
    let (m, _) = read("scene.json", text.as_bytes()).unwrap();
    assert!(left_arm(&m, 0).x > 0.95, "{:?}", left_arm(&m, 0));
    assert!(left_arm(&m, 30).y > 0.9, "{:?}", left_arm(&m, 30));
}

#[test]
fn threejs_old_format_with_its_bones() {
    let up = Quat::from_rotation_z(80f32.to_radians());
    let bones = json!([
        {"parent": -1, "name": "Hips", "pos": [0, 0.95, 0], "rotq": [0, 0, 0, 1]},
        {"parent": 0, "name": "Spine", "pos": [0, 0.3, 0], "rotq": [0, 0, 0, 1]},
        {"parent": 1, "name": "Neck", "pos": [0, 0.2, 0], "rotq": [0, 0, 0, 1]},
        {"parent": 2, "name": "Head", "pos": [0, 0.1, 0], "rotq": [0, 0, 0, 1]},
        {"parent": 1, "name": "LeftArm", "pos": [0.15, 0.15, 0], "rotq": [0, 0, 0, 1]},
        {"parent": 4, "name": "LeftForeArm", "pos": [0.27, 0, 0], "rotq": [0, 0, 0, 1]},
        {"parent": 5, "name": "LeftHand", "pos": [0.25, 0, 0], "rotq": [0, 0, 0, 1]},
        {"parent": 1, "name": "RightArm", "pos": [-0.15, 0.15, 0], "rotq": [0, 0, 0, 1]},
        {"parent": 7, "name": "RightForeArm", "pos": [-0.27, 0, 0], "rotq": [0, 0, 0, 1]},
        {"parent": 8, "name": "RightHand", "pos": [-0.25, 0, 0], "rotq": [0, 0, 0, 1]},
        {"parent": 0, "name": "LeftUpLeg", "pos": [0.09, -0.06, 0], "rotq": [0, 0, 0, 1]},
        {"parent": 10, "name": "LeftLeg", "pos": [0, -0.42, 0], "rotq": [0, 0, 0, 1]},
        {"parent": 11, "name": "LeftFoot", "pos": [0, -0.42, 0], "rotq": [0, 0, 0, 1]},
        {"parent": 0, "name": "RightUpLeg", "pos": [-0.09, -0.06, 0], "rotq": [0, 0, 0, 1]},
        {"parent": 13, "name": "RightLeg", "pos": [0, -0.42, 0], "rotq": [0, 0, 0, 1]},
        {"parent": 14, "name": "RightFoot", "pos": [0, -0.42, 0], "rotq": [0, 0, 0, 1]}
    ]);
    let hierarchy: Vec<Value> = bones
        .as_array()
        .unwrap()
        .iter()
        .map(|b| {
            let raised = b["name"] == "LeftArm";
            let end = if raised { up.to_array().to_vec() } else { vec![0.0, 0.0, 0.0, 1.0] };
            json!({"parent": b["parent"], "keys": [{"time": 0, "pos": b["pos"], "rot": [0, 0, 0, 1]}, {"time": 1, "pos": b["pos"], "rot": end}]})
        })
        .collect();
    let model = json!({"metadata": {"formatVersion": 3.1}, "vertices": [], "bones": bones, "animation": {"name": "raise", "fps": 30, "length": 1.0, "hierarchy": hierarchy}});
    let text = model.to_string();
    assert_eq!(sniff("model.json", text.as_bytes(), &[]), Sniffed::Motion(Kind::ThreeLegacy));
    let (m, kind) = read("model.json", text.as_bytes()).unwrap();
    assert_eq!(kind, Kind::ThreeLegacy);
    assert!(left_arm(&m, 0).x > 0.95);
    assert!(left_arm(&m, 30).y > 0.9, "{:?}", left_arm(&m, 30));
}

/// SMPL's turns of `frames` frames, the left shoulder (16) raised over them; Z up as AMASS's.
pub(crate) fn amass(frames: usize, z_up: bool) -> Value {
    let poses: Vec<Vec<f32>> = (0..frames)
        .map(|f| {
            let mut p = vec![0.0f32; 156];
            if z_up {
                // The root turned so that the body's +Y is the world's +Z.
                p[0] = std::f32::consts::FRAC_PI_2;
            }
            // About the body's +Z (its front): its left arm up.
            p[16 * 3 + 2] = 80f32.to_radians() * f as f32 / (frames - 1) as f32;
            p
        })
        .collect();
    let trans: Vec<[f32; 3]> = (0..frames).map(|f| if z_up { [0.0, f as f32 * 0.01, 0.9] } else { [0.0, 0.9, f as f32 * 0.01] }).collect();
    json!({"poses": poses, "trans": trans, "betas": vec![0.0; 16], "gender": "neutral", "mocap_framerate": 60})
}

#[test]
fn smpl_turns_stand_up_and_raise_the_arm() {
    for z_up in [true, false] {
        let text = amass(31, z_up).to_string();
        assert_eq!(sniff("walk_poses.json", &text.as_bytes()[..text.len().min(HEAD)], &[]), Sniffed::Motion(Kind::Smpl));
        let (m, kind) = read("walk_poses.json", text.as_bytes()).unwrap();
        assert_eq!(kind, Kind::Smpl);
        assert_eq!(m.fps, 30.0, "thinned from 60");
        assert!(upright(&m, 0).y > 0.95, "z_up {z_up}: {:?}", upright(&m, 0));
        assert!(left_arm(&m, 0).x > 0.9, "{:?}", left_arm(&m, 0));
        assert!(left_arm(&m, m.frames.len() - 1).y > 0.85, "{:?}", left_arm(&m, m.frames.len() - 1));
    }
    // SMPL-X's names.
    let body: Vec<Vec<f32>> = vec![vec![0.0; 63]; 3];
    let zero = vec![[0.0f32; 3]; 3];
    let text = json!({"global_orient": zero, "body_pose": body, "transl": zero}).to_string();
    assert_eq!(sniff("x.json", text.as_bytes(), &[]), Sniffed::Motion(Kind::Smpl));
    assert_eq!(read("x.json", text.as_bytes()).unwrap().0.frames.len(), 3);
}

/// Joints' places of SMPL's 22, `frames` frames: the left arm raised over them, walking forward.
pub(crate) fn joint_frames(frames: usize) -> Vec<Vec<[f32; 3]>> {
    let mut rest = [Vec3::ZERO; 22];
    for j in 0..22 {
        let p = SMPL_JOINTS[j].1;
        rest[j] = if p >= 0 { rest[p as usize] } else { Vec3::ZERO } + Vec3::from(SMPL_OFFSETS[j]);
    }
    (0..frames)
        .map(|f| {
            let k = f as f32 / (frames - 1) as f32;
            let turn = Quat::from_rotation_z(80f32.to_radians() * k);
            (0..22)
                .map(|j| {
                    let p = if [18, 20].contains(&j) { rest[16] + turn * (rest[j] - rest[16]) } else { rest[j] };
                    (p + Vec3::new(0.0, 0.0, k * 0.3)).to_array()
                })
                .collect()
        })
        .collect()
}

#[test]
fn joints_places_are_turned_into_a_motion() {
    let frames = joint_frames(21);
    for text in [json!(frames).to_string(), json!({"joints": frames, "fps": 20}).to_string()] {
        assert_eq!(sniff("gen.json", text.as_bytes(), &[]), Sniffed::Motion(Kind::Joints), "{}", &text[..40]);
        let (m, kind) = read("gen.json", text.as_bytes()).unwrap();
        assert_eq!(kind, Kind::Joints);
        assert_eq!(m.fps, 20.0);
        assert!(left_arm(&m, 0).x > 0.95, "{:?}", left_arm(&m, 0));
        assert!(left_arm(&m, 20).y > 0.9, "{:?}", left_arm(&m, 20));
        assert!(left(&m, 0).x > 0.95 && upright(&m, 20).y > 0.95);
    }
}

#[test]
fn json_that_is_not_a_body_moving_stays_what_it_is() {
    let package = br#"{"name": "spatiand-site", "version": "1.0.0", "dependencies": {"three": "^0.170.0"}, "scripts": {"build": "vite build"}}"#;
    assert_eq!(sniff("package.json", package, &[]), Sniffed::Other);
    let lottie = br#"{"v":"5.7.4","fr":30,"ip":0,"op":90,"w":512,"h":512,"nm":"Loader","ddd":0,"assets":[],"layers":[{"ddd":0,"ind":1,"ty":4,"nm":"Shape","ks":{"o":{"a":0,"k":100}}}]}"#;
    assert_eq!(sniff("loader.json", lottie, &[]), Sniffed::Lottie);
    assert!(read("loader.json", lottie).is_err());
    let geo = br#"{"type": "FeatureCollection", "features": [{"type": "Feature", "geometry": {"type": "Point", "coordinates": [102.0, 0.5]}, "properties": {"name": "Dinagat"}}]}"#;
    assert_eq!(sniff("map.geojson.json", geo, &[]), Sniffed::Other);
    let spine = br#"{"skeleton": {"hash": "x", "spine": "4.1.17", "width": 400}, "bones": [{"name": "root"}], "slots": [], "animations": {"walk": {}}}"#;
    assert_eq!(sniff("hero.json", spine, &[]), Sniffed::Flat("Spine"));
    let dragon = br#"{"frameRate": 24, "name": "Dragon", "version": "5.5", "armature": [{"type": "Armature"}]}"#;
    assert_eq!(sniff("dragon.json", dragon, &[]), Sniffed::Flat("DragonBones"));
    // A list of numbers that is not of joints; a table.
    assert_eq!(sniff("n.json", b"[[1, 2, 3], [4, 5, 6]]", &[]), Sniffed::Other);
    assert_eq!(sniff("t.json", br#"[{"id": 1, "tracks": "none"}]"#, &[]), Sniffed::Other);
    // A huge JSON: only its start and end are looked at, and they are a list of records.
    let mut huge = String::from("[");
    for i in 0..200_000 {
        huge.push_str(&format!("{{\"id\": {i}, \"name\": \"row {i}\"}},"));
    }
    huge.push_str("{}]");
    let head = &huge.as_bytes()[..HEAD];
    let tail = &huge.as_bytes()[huge.len() - HEAD..];
    assert_eq!(sniff("big.json", head, tail), Sniffed::Other);
    // Broken JSON read whole: an error, never a panic.
    assert!(read("b.json", br#"{"tracks": [{"name": "Hips.quaternion", "times": [0, "#).is_err());
    assert!(read("b.json", br#"{"tracks": [{"name": "Hips.quaternion", "times": [1, 0], "values": [0,0,0,1,0,0,0,1]}]}"#).is_err());
}

#[test]
fn by_ending_and_by_look() {
    assert_eq!(by_ending("Walk.BVH"), Some(Kind::Bvh));
    assert_eq!(by_ending("idle.vrma"), Some(Kind::Gltf));
    assert_eq!(by_ending("x.json"), None);
    assert!(needs_a_look("x.JSON") && needs_a_look("dance.anim") && !needs_a_look("x.bvh"));
}

/// A few kilobytes that say they last an hour: refused before any frame of it is made (they asked
/// for gigabytes, or were read for minutes), and what a person's motion comes to is read.
#[test]
fn an_hour_of_a_thousand_bones_is_refused_at_once() {
    let since = std::time::Instant::now();
    let long = |e: String| assert!(e.contains("longer, for its skeleton, than is read") || e.contains("too many joints") || e.contains("too large"), "{e}");
    let turned = |name: &str| json!({"name": format!("{name}.quaternion"), "times": [0], "values": [0, 0, 0, 1]});
    // Three.js: a scene of many nodes; many bones of a spine by their names; the old format.
    let scene = json!({"animations": [{"duration": 3600, "tracks": [turned("a")]}], "object": {"name": "a", "children": vec![json!({"name": "a"}); 4000]}});
    long(json_motion(&scene).unwrap_err());
    let mut tracks: Vec<Value> = ["Hips", "Head"].map(turned).to_vec();
    tracks.extend((0..30_000).map(|k| turned(&format!("Spine{k}"))));
    long(json_motion(&json!({"duration": 3600, "tracks": tracks})).unwrap_err());
    let hierarchy: Vec<Value> = (0..1000).map(|k| json!({"parent": k - 1, "keys": []})).collect();
    long(json_motion(&json!({"animation": {"length": 3600, "hierarchy": hierarchy}})).unwrap_err());
    // The same bone turned by five thousand tracks: the last of them, as it was.
    let many = json!({"animations": [{"duration": 600, "tracks": vec![turned("a"); 5000]}], "object": {"name": "a", "children": vec![json!({"name": "a"}); 100]}});
    assert!(json_motion(&many).is_err_and(|e| e.contains("no person's body")));
    // BVH: a thousand joints and one channel, two million frames of it.
    let bvh = format!("HIERARCHY\nROOT Hips\n{{\nOFFSET 0 0 0\nCHANNELS 1 Xrotation\n{}{}}}\nMOTION\nFrames: 50000\nFrame Time: 0.03\n{}", "JOINT j\n{\nOFFSET 0 1 0\n".repeat(1000), "}\n".repeat(1000), "0 ".repeat(50_000));
    long(read("x.bvh", bvh.as_bytes()).unwrap_err());
    let bvh = bvh.replace("Frames: 50000", "Frames: 2000000").replace(&"0 ".repeat(50_000), &"0 ".repeat(2_000_000));
    long(read("x.bvh", bvh.as_bytes()).unwrap_err());
    // Unity's, each bone by its path.
    let curve = |path: &str| format!("  - curve:\n      serializedVersion: 2\n      m_Curve:\n      - serializedVersion: 3\n        time: 0\n        value: {{x: 0, y: 0, z: 0, w: 1}}\n      - serializedVersion: 3\n        time: 3600\n        value: {{x: 0, y: 0, z: 0, w: 1}}\n    path: {path}\n");
    let unity = format!("%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!74 &7400000\nAnimationClip:\n  m_Name: x\n  m_RotationCurves:\n{}", (0..500).map(|k| curve(&format!("Hips/b{k}"))).collect::<String>());
    long(read("x.anim", unity.as_bytes()).unwrap_err());
    assert!(since.elapsed().as_secs() < 60, "{:?}", since.elapsed());
    // Half an hour of a person of a hundred and fifty joints is read.
    assert!(bvh::fits(150, bvh::MOST_RIG_FRAMES).is_ok());
}

/// The body's mover, and the lowest node above all that turn, in a skeleton of thousands in a row.
#[test]
fn a_long_row_of_nodes_is_a_rig_at_once() {
    let n = 4 * bvh::MOST_RIG_JOINTS;
    let node = |parent: Option<usize>| Node { name: String::new(), parent, t: Vec3::Y, r: Quat::IDENTITY, s: Vec3::ONE };
    let row: Vec<Node> = (0..n).map(|k| node(k.checked_sub(1))).collect();
    let frame = vec![(Vec3::Y, Quat::IDENTITY); n];
    let since = std::time::Instant::now();
    assert!(rig_of_nodes(&row, &vec![true; n], &vec![true; n], 30.0, &[frame.clone()]).unwrap_err().contains("too many joints"));
    assert!(since.elapsed().as_secs() < 20, "{:?}", since.elapsed());
    // What turns is at 4000, and under it on two sides: the root is there, though what moves is not
    // above most of it.
    let mut turns = vec![false; n];
    let mut fork = row.clone();
    fork[4050].parent = Some(4020);
    for k in [4030, 4040, 4060] {
        turns[k] = true;
    }
    let mut moves = vec![false; n];
    moves[4055] = true;
    let rig = rig_of_nodes(&fork, &turns, &moves, 30.0, &[frame]).unwrap();
    assert_eq!((rig.joints.len(), rig.joints[0].offset.y), (n - 4020, 4021.0));
}

/// What is no number in a motion's file: a turn of no length is no turn, and a motion that is
/// nowhere is refused in words, rather than a figure played nowhere to be seen.
#[test]
fn a_motion_of_what_are_no_numbers_says_so() {
    let nowhere = |v: &Value| assert!(read("x.json", v.to_string().as_bytes()).unwrap_err().contains("no numbers"));
    for (at, v) in [("/frames/1/translation/0", 1e39), ("/frames/1/rotations/3/2", -1e300), ("/skeleton/offsets/2/1", 1e30)] {
        let mut m = hemera();
        *m.pointer_mut(at).unwrap() = json!(v);
        nowhere(&m);
    }
    let mut m = amass(3, false);
    m["trans"][2][0] = json!(1e35);
    nowhere(&m);
    // Three.js: the left arm's last key 0 0 0 0; an SMPL motion of it is read.
    let mut clip = three_clip("", true);
    for t in clip["tracks"].as_array_mut().unwrap() {
        if t["name"] == "LeftArm.quaternion" {
            t["values"] = json!([0, 0, 0, 0, 0, 0, 0, 0]);
        }
    }
    let (m, _) = read("x.json", clip.to_string().as_bytes()).unwrap();
    assert!(m.frames.iter().all(|f| f.rotations.iter().flatten().all(|v| v.is_finite())));
    assert!(left_arm(&m, 30).x > 0.95);
}

/// What a refused file says is not the file: a megabyte where a number, a name or a list was
/// expected was shown whole.
#[test]
fn a_refusal_is_short_whatever_the_file_holds() {
    let long = "\u{e9}".repeat(500_000);
    let mut m = hemera();
    m["fps"] = json!(long);
    let texts = [("x.json", m.to_string()), ("x.bvh", format!("HIERARCHY\n{long}")), ("x.bvh", format!("HIERARCHY\nROOT a\n{{\nOFFSET 0 0 0\nCHANNELS 1 Xrotation\n}}\nMOTION\nFrames: 1\n{long}"))];
    for (name, text) in texts {
        let why = read(name, text.as_bytes()).unwrap_err();
        assert!(why.chars().count() <= 221 && why.contains("\u{e9}\u{2026}\u{e9}"), "{} of {name}", why.len());
    }
    assert_eq!(in_short("not a motion".into()), "not a motion");
}
