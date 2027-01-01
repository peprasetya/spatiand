//! A motion made from words, by hemera (`spatiand_voice::motion`), played on the figure's own body
//! (the owner, 2026-11-19: hemera "now makes motion from words ... build the Spatiand side").
//!
//! The motion is SMPL's 22 body joints, turned from a T-pose. Each is laid onto the part of the
//! body the room finds in the figure (`spatiand_voice::figure::bodies`, as hemera's
//! docs/integrate-spatiand.md section 5 maps them): the figure's bone is first brought from where
//! it stands at rest to where it points in a T-pose of its own -- the way the motion's bone points
//! at its rest -- and is then turned in the world as the motion turns that bone. A hand turns with
//! its forearm's turn, as the motion has no fingers; the figure's own fingers, hair and face stay
//! as they are. The hips go where the motion's pelvis goes, by the figure's leg over the motion's.
//!
//! What comes of it is an ordinary animation of the figure (`Clip`), named as the assistant named
//! the motion: played once as a `move`, held or looped as a `pose`, faded in and out as the
//! figure's own are, and a pose of the assistant's own making laid over it.

use std::sync::mpsc;
use std::time::SystemTime;

use serde_json::Value;
use spatiand_voice::motion::Motion;

pub use spatiand_figure::play::clip;

use crate::figure::{Clip, Skeleton};

/// The motions the assistant named (`motions` in what it says of its figure: a name to a file),
/// as clips of the figure, after its own.
#[derive(Default)]
pub struct Motions {
    /// The figure's own clips, before any motion's.
    own: Option<usize>,
    /// What was named last, with when each file was written: read again only when that changes.
    named: Vec<Named>,
    /// Those, being read on a thread of their own.
    coming: Option<mpsc::Receiver<Vec<Result<Clip, String>>>>,
}

/// A motion's name, its file, and when that was written.
type Named = (String, String, Option<SystemTime>);

impl Motions {
    /// Whether the figure's clip `clip` is one of these, not one of its own.
    pub fn is_one(&self, clip: usize) -> bool {
        self.own.is_some_and(|own| clip >= own)
    }

    /// Whether what was named last is still being read.
    pub fn coming(&self) -> bool {
        self.coming.is_some()
    }
}

/// The figure's clips brought up to what the assistant named: `true` when they changed. The files
/// are read, and laid on the figure, on a thread of their own -- one of 2 MB took two of the
/// glasses' pictures -- and the clips change in the first picture after that, those named before
/// staying until then; or in this one, where `at_once` asks.
pub fn take(skeleton: &mut Skeleton, said: &Value, motions: &mut Motions, at_once: bool) -> bool {
    motions.own.get_or_insert(skeleton.clips.len());
    let mut named: Vec<Named> = said
        .get("motions")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(name, path)| {
            let path = path.as_str()?.trim();
            (!name.trim().is_empty() && !path.is_empty()).then(|| (name.trim().to_string(), path.to_string(), std::fs::metadata(path).and_then(|m| m.modified()).ok()))
        })
        .collect();
    named.sort();
    if named != motions.named {
        motions.named = named;
        let (read_all, coming) = mpsc::channel();
        // (Nothing named is nothing to wait for.)
        let started = !at_once
            && !motions.named.is_empty()
            && std::thread::Builder::new()
                .name("motions".into())
                .spawn({
                    let (figure, named) = (skeleton.bare(), motions.named.clone());
                    move || {
                        let _ = read_all.send(made(&figure, &named));
                    }
                })
                .is_ok();
        if !started {
            motions.coming = None;
            let clips = made(skeleton, &motions.named);
            put(skeleton, motions, clips);
            return true;
        }
        motions.coming = Some(coming);
    }
    let clips = match &motions.coming {
        None => return false,
        Some(coming) if at_once => coming.recv().ok(),
        Some(coming) => match coming.try_recv() {
            Ok(clips) => Some(clips),
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => None,
        },
    };
    motions.coming = None;
    // (None: reading them ended in a panic, which the log has.)
    let clips = clips.unwrap_or_else(|| motions.named.iter().map(|_| Err("it could not be read".into())).collect());
    put(skeleton, motions, clips);
    true
}

/// Each motion named, as a clip of the figure.
fn made(skeleton: &Skeleton, named: &[Named]) -> Vec<Result<Clip, String>> {
    let one = |(name, path, _): &Named| clip(skeleton, &read(path)?, name).ok_or_else(|| "the figure has no body to move".to_string());
    named.iter().map(one).collect()
}

/// The motions named, as they came, in the place of those before.
fn put(skeleton: &mut Skeleton, motions: &Motions, clips: Vec<Result<Clip, String>>) {
    let own = motions.own.unwrap_or(skeleton.clips.len());
    skeleton.clips.truncate(own);
    for ((name, path, _), motion) in motions.named.iter().zip(clips) {
        match motion {
            Ok(c) => skeleton.clips.push(c),
            Err(why) => log::warn!("avatar: the motion {name} ({path}) is not played: {why}"),
        }
    }
    log::info!("avatar: motions {:?}", skeleton.clips[own..].iter().map(|c| c.name.as_str()).collect::<Vec<_>>());
}

/// A motion from its file: hemera's own, or one kept with what it was made from (`motion` in it),
/// a BVH (`spatiand_voice::bvh`: an animation from outside Second Life whose licence allows it),
/// a Second Life `.anim`, and the other kinds `spatiand_figure::motions` reads.
fn read(path: &str) -> Result<Motion, String> {
    spatiand_figure::motions::read_file(std::path::Path::new(path)).map(|(m, _)| m)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::figure::{Node, Skin, Track, Trs};
    use glam::{Mat4, Quat, Vec3};
    use serde_json::json;

    fn at(m: Mat4) -> Vec3 {
        m.w_axis.truncate()
    }

    /// SMPL's 22 joints as hemera has them at rest (a T-pose), from a motion it made.
    fn smpl(frames: Vec<(Vec3, Vec<(usize, Quat)>)>, fps: f32) -> Motion {
        let joints = ["Pelvis", "L_Hip", "R_Hip", "Spine1", "L_Knee", "R_Knee", "Spine2", "L_Ankle", "R_Ankle", "Spine3", "L_Foot", "R_Foot", "Neck", "L_Collar", "R_Collar", "Head", "L_Shoulder", "R_Shoulder", "L_Elbow", "R_Elbow", "L_Wrist", "R_Wrist"];
        let parents = [-1, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 9, 9, 12, 13, 14, 16, 17, 18, 19];
        let offsets: Vec<[f32; 3]> = vec![
            [-0.0018, 0.97017, 0.02822], [0.0695, -0.0914, -0.0043], [-0.0677, -0.0905, -0.0043], [-0.0025, 0.1089, -0.0267], [0.0343, -0.3755, -0.0045], [-0.0383, -0.3825, -0.0088],
            [0.0055, 0.1352, 0.0011], [-0.0136, -0.398, -0.0437], [0.0158, -0.3984, -0.0423], [0.0015, 0.0529, 0.0254], [0.0264, -0.0558, 0.1193], [-0.0254, -0.0482, 0.1233],
            [-0.0028, 0.2139, -0.0334], [0.0789, 0.1217, -0.0341], [-0.0818, 0.1188, -0.0386], [0.005, 0.065, 0.0513], [0.1225, 0.0452, -0.019], [-0.1137, 0.0473, -0.0085],
            [0.2553, -0.0156, -0.0229], [-0.2602, -0.0143, -0.0313], [0.2657, 0.0127, -0.0073], [-0.2691, 0.0068, -0.0063],
        ];
        let frames: Vec<Value> = frames
            .into_iter()
            .map(|(t, turns)| {
                let mut r = vec![[0.0f32, 0.0, 0.0, 1.0]; 22];
                for (j, q) in turns {
                    r[j] = q.to_array();
                }
                json!({"translation": [t.x, t.y, t.z], "rotations": r})
            })
            .collect();
        serde_json::from_value(json!({"fps": fps, "loop": false, "seed": 1, "skeleton": {"joints": joints, "parents": parents, "offsets": offsets}, "frames": frames})).unwrap()
    }

    /// A made-up person in an A-pose, as posing.rs's tests have one, facing +Z (-Z for -1).
    fn person(facing: f32) -> (Skeleton, Vec<&'static str>) {
        let mut all: Vec<(&'static str, Option<usize>, [f32; 3])> =
            vec![("hips", None, [0.0, 0.95, 0.0]), ("spine", Some(0), [0.0, 1.05, 0.0]), ("chest", Some(1), [0.0, 1.25, 0.0]), ("neck", Some(2), [0.0, 1.45, 0.0]), ("head", Some(3), [0.0, 1.55, 0.0])];
        for (side, names) in [(1.0, ["clavicle.L", "upper_arm.L", "forearm.L", "hand.L", "finger.L"]), (-1.0, ["clavicle.R", "upper_arm.R", "forearm.R", "hand.R", "finger.R"])] {
            let at = [[0.03, 1.40, 0.02], [0.17, 1.42, 0.0], [0.37, 1.22, -0.01], [0.55, 1.04, 0.0], [0.62, 0.97, 0.0]];
            let first = all.len();
            for (k, name) in names.iter().enumerate() {
                all.push((name, Some(if k == 0 { 2 } else { first + k - 1 }), [at[k][0] * side, at[k][1], at[k][2]]));
            }
        }
        for (side, names) in [(1.0, ["thigh.L", "shin.L", "foot.L", "toe.L"]), (-1.0, ["thigh.R", "shin.R", "foot.R", "toe.R"])] {
            let at = [[0.09, 0.90, 0.0], [0.10, 0.50, 0.01], [0.10, 0.08, -0.02], [0.10, 0.02, 0.12]];
            let first = all.len();
            for (k, name) in names.iter().enumerate() {
                all.push((name, Some(if k == 0 { 0 } else { first + k - 1 }), [at[k][0] * side, at[k][1], at[k][2]]));
            }
        }
        let file = |p: [f32; 3]| [p[0] * facing, p[1], p[2] * facing];
        let nodes: Vec<Value> = all
            .iter()
            .enumerate()
            .map(|(i, (name, parent, at))| {
                let (at, from) = (file(*at), parent.map(|p| file(all[p].2)).unwrap_or([0.0; 3]));
                let children: Vec<usize> = all.iter().enumerate().filter(|(_, j)| j.1 == Some(i)).map(|(k, _)| k).collect();
                json!({"name": name, "translation": [at[0] - from[0], at[1] - from[1], at[2] - from[2]], "children": children})
            })
            .collect();
        let extensions = if facing < 0.0 { json!({"VRM": {}}) } else { json!({}) };
        let root = json!({"scene": 0, "scenes": [{"nodes": [0]}], "nodes": nodes, "skins": [{"joints": (0..all.len()).collect::<Vec<_>>()}], "extensions": extensions});
        let n = all.len();
        let skeleton = Skeleton {
            nodes: all
                .iter()
                .map(|(name, parent, at)| {
                    let (at, from) = (file(*at), parent.map(|p| file(all[p].2)).unwrap_or([0.0; 3]));
                    Node { name: name.to_string(), parent: *parent, rest: Trs { t: Vec3::new(at[0] - from[0], at[1] - from[1], at[2] - from[2]), ..Default::default() } }
                })
                .collect(),
            order: spatiand_voice::figure::scene_order(&root),
            skins: vec![Skin { joints: (0..n).collect(), inverse_bind: vec![Mat4::IDENTITY; n] }],
            clips: Vec::new(),
            to_room: Mat4::IDENTITY,
            bodies: spatiand_voice::figure::bodies(&root),
            facing: spatiand_voice::figure::facing(&root),
        };
        (skeleton, all.iter().map(|a| a.0).collect())
    }

    /// Where each of the figure's joints is with the clip at `time`.
    fn played(s: &Skeleton, c: &Clip, time: f32, names: &[&str]) -> impl Fn(&str) -> Vec3 {
        let mut s2 = Skeleton { nodes: Vec::new(), order: s.order.clone(), skins: Vec::new(), clips: Vec::new(), to_room: s.to_room, bodies: Vec::new(), facing: s.facing };
        s2.nodes = s.nodes.iter().map(|n| Node { name: n.name.clone(), parent: n.parent, rest: n.rest }).collect();
        s2.clips = vec![Clip { name: c.name.clone(), duration: c.duration, tracks: c.tracks.iter().map(|t| Track { node: t.node, channel: t.channel, interpolation: t.interpolation, times: t.times.clone(), values: t.values.clone() }).collect() }];
        let mut local = s2.rest();
        s2.sample(0, time, &mut local);
        let world = s2.world(&local);
        let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
        move |name: &str| at(world[names.iter().position(|n| n == name).unwrap()])
    }

    #[test]
    fn the_motions_t_pose_is_the_figures_t_pose() {
        let (s, names) = person(1.0);
        let still = smpl(vec![(Vec3::new(0.0, 0.97, 0.0), vec![]); 2], 30.0);
        let c = clip(&s, &still, "still").unwrap();
        let at = played(&s, &c, 0.0, &names);
        // The arms out level, as the motion's are at its rest; the legs down, the head up.
        for (sh, el, side) in [("upper_arm.L", "forearm.L", 1.0), ("upper_arm.R", "forearm.R", -1.0)] {
            let d = (at(el) - at(sh)).normalize();
            assert!(d.x * side > 0.98, "{sh} {d}");
        }
        assert!((at("shin.L") - at("thigh.L")).normalize().y < -0.98);
        assert!((at("head") - at("neck")).normalize().y > 0.95);
        // Standing where it stood.
        assert!((at("hips") - Vec3::new(0.0, 0.95, 0.0)).length() < 0.01, "{}", at("hips"));
    }

    #[test]
    fn a_raised_arm_is_raised_on_the_figure() {
        let (s, names) = person(1.0);
        // The left shoulder turned about +Z by a quarter: the arm from out (+X) to up (+Y).
        let up = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let m = smpl(vec![(Vec3::new(0.0, 0.97, 0.0), vec![]), (Vec3::new(0.0, 0.97, 0.0), vec![(16, up)])], 30.0);
        let c = clip(&s, &m, "raise").unwrap();
        assert!((c.duration - 1.0 / 30.0).abs() < 1e-5);
        let at = played(&s, &c, c.duration, &names);
        let d = (at("forearm.L") - at("upper_arm.L")).normalize();
        assert!(d.y > 0.98, "{d}");
        // The hand stays in line with its forearm, and the right arm is level still.
        assert!((at("hand.L") - at("forearm.L")).normalize().y > 0.98);
        assert!((at("forearm.R") - at("upper_arm.R")).normalize().x < -0.98);
    }

    #[test]
    fn the_hips_go_by_the_figures_legs() {
        let (s, names) = person(1.0);
        // The pelvis down 10 cm (a crouch), and 2 m forwards -- which is held to half a leg.
        let m = smpl(vec![(Vec3::new(0.0, 0.97, 0.0), vec![]), (Vec3::new(0.0, 0.87, 2.0), vec![])], 30.0);
        let c = clip(&s, &m, "go").unwrap();
        let at = played(&s, &c, c.duration, &names);
        let leg_ratio = 0.82 / 0.78; // the made-up figure's leg over SMPL's, roughly
        assert!((at("hips").y - (0.95 - 0.10 * leg_ratio)).abs() < 0.02, "{}", at("hips"));
        assert!(at("hips").z > 0.3 && at("hips").z < 0.5, "{}", at("hips"));
    }

    #[test]
    fn a_vrm_0_figure_moves_its_own_left() {
        let (s, names) = person(-1.0);
        let up = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let m = smpl(vec![(Vec3::new(0.0, 0.97, 0.0), vec![(16, up)]); 2], 30.0);
        let c = clip(&s, &m, "raise").unwrap();
        let at = played(&s, &c, 0.0, &names);
        // Its left arm up; its right out level, at -X... of a figure facing -Z, its right is +X.
        assert!((at("forearm.L") - at("upper_arm.L")).normalize().y > 0.98);
        assert!((at("forearm.R") - at("upper_arm.R")).normalize().x > 0.98);
    }

    #[test]
    fn a_bvh_named_is_played_as_hemeras_are() {
        let (mut s, names) = person(1.0);
        // CMU's names, in centimetres-ish units of its own, its left arm raised about Z.
        let joint = |name: &str, offset: &str, inner: &str| format!("JOINT {name}\n{{\nOFFSET {offset}\nCHANNELS 3 Zrotation Xrotation Yrotation\n{inner}}}\n");
        let end = |offset: &str| format!("End Site\n{{\nOFFSET {offset}\n}}\n");
        let leg = |side: &str, x: f32| joint(&format!("{side}UpLeg"), &format!("{} -1 0", x), &joint(&format!("{side}Leg"), "0 -40 0", &joint(&format!("{side}Foot"), "0 -40 0", &end("0 -5 10"))));
        let arm = |side: &str, x: f32| joint(&format!("{side}Shoulder"), &format!("{} 5 0", 3.0 * x), &joint(&format!("{side}Arm"), &format!("{} 0 0", 12.0 * x), &joint(&format!("{side}ForeArm"), &format!("{} 0 0", 25.0 * x), &joint(&format!("{side}Hand"), &format!("{} 0 0", 20.0 * x), &end(&format!("{} 0 0", 8.0 * x))))));
        let body = format!("{}{}{}", leg("Left", 9.0), leg("Right", -9.0), joint("Spine", "0 20 0", &format!("{}{}{}", joint("Neck", "0 30 0", &joint("Head", "0 10 0", &end("0 15 0"))), arm("Left", 1.0), arm("Right", -1.0))));
        let mut frame = vec!["0".to_string(); 6 + 17 * 3];
        frame[1] = "86".into();
        let rest = frame.join(" ");
        frame[6 + 10 * 3] = "90".into();
        let raised = frame.join(" ");
        let text = format!("HIERARCHY\nROOT Hips\n{{\nOFFSET 0 0 0\nCHANNELS 6 Xposition Yposition Zposition Zrotation Xrotation Yrotation\n{body}}}\nMOTION\nFrames: 3\nFrame Time: 0.0333333\n{raised}\n{raised}\n{rest}\n");
        let dir = std::env::temp_dir().join(format!("spatiand-bvh-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Wave.BVH");
        std::fs::write(&path, text).unwrap();
        let mut motions = Motions::default();
        assert!(take(&mut s, &json!({"motions": {"wave": path.to_str().unwrap()}}), &mut motions, true));
        let c = s.clips.iter().find(|c| c.name == "wave").expect("the BVH played as a clip");
        let at = played(&s, c, 0.0, &names);
        // Its left arm up, as the file's; its right out level; standing where it stood.
        assert!((at("forearm.L") - at("upper_arm.L")).normalize().y > 0.98, "{}", (at("forearm.L") - at("upper_arm.L")).normalize());
        assert!((at("forearm.R") - at("upper_arm.R")).normalize().x < -0.98);
        assert!((at("hips") - Vec3::new(0.0, 0.95, 0.0)).length() < 0.02, "{}", at("hips"));
        // And down again at its end.
        let at = played(&s, c, c.duration, &names);
        assert!((at("forearm.L") - at("upper_arm.L")).normalize().x > 0.98);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_is_named_is_played_and_what_is_not_is_let_go() {
        let (mut s, _) = person(1.0);
        let dir = std::env::temp_dir().join(format!("spatiand-motion-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let m = smpl(vec![(Vec3::new(0.0, 0.97, 0.0), vec![]); 3], 30.0);
        // Kept as SpatiPal keeps one: with the words it was made from.
        let path = dir.join("twirl.json");
        std::fs::write(&path, json!({"prompt": "a person spins around", "seed": 5, "motion": m}).to_string()).unwrap();
        let mut motions = Motions::default();
        let said = json!({"motions": {"twirl": path.to_str().unwrap(), "gone": "/nonexistent.json"}});
        assert!(take(&mut s, &said, &mut motions, true));
        assert_eq!(s.clips.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["twirl"]);
        assert!(s.clip("twirl").is_some());
        // One of the figure's own of that name: the motion is the one played.
        s.clips.insert(0, Clip { name: "twirl".into(), duration: 1.0, tracks: Vec::new() });
        motions.own = Some(1);
        assert_eq!(s.clip("Twirl"), Some(1));
        assert!(!take(&mut s, &said, &mut motions, true));
        assert!(take(&mut s, &json!({}), &mut motions, true));
        // The figure's own stays.
        assert_eq!(s.clips.len(), 1);
        assert!(s.clips[0].tracks.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The picture a motion is named in does not wait for its file: it is a clip in a later one,
    /// and what was named before is played until then.
    #[test]
    fn a_motion_is_read_beside_the_picture_it_is_named_in() {
        let (mut s, _) = person(1.0);
        let dir = std::env::temp_dir().join(format!("spatiand-motion-beside-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("long.json");
        std::fs::write(&path, json!({"motion": smpl(vec![(Vec3::new(0.0, 0.97, 0.0), vec![]); 1200], 30.0)}).to_string()).unwrap();
        let mut motions = Motions::default();
        let named = |names: &[&str]| json!({"motions": names.iter().map(|n| (n.to_string(), json!(path.to_str().unwrap()))).collect::<serde_json::Map<_, _>>()});
        let clips = |s: &Skeleton| s.clips.iter().map(|c| c.name.clone()).collect::<Vec<_>>();
        let come = |s: &mut Skeleton, said: &Value, motions: &mut Motions| {
            let began = std::time::Instant::now();
            while !take(s, said, motions, false) {
                assert!(began.elapsed().as_secs() < 60, "never read");
                std::thread::yield_now();
            }
        };
        assert!(!take(&mut s, &named(&["first"]), &mut motions, false), "read in the picture it was named in");
        assert!(motions.coming() && clips(&s).is_empty());
        come(&mut s, &named(&["first"]), &mut motions);
        assert!(!motions.coming());
        assert_eq!(clips(&s), ["first"]);
        assert!(!take(&mut s, &named(&["first"]), &mut motions, false));
        // Another beside it: the first is there until both are.
        assert!(!take(&mut s, &named(&["first", "second"]), &mut motions, false));
        assert_eq!(clips(&s), ["first"]);
        come(&mut s, &named(&["first", "second"]), &mut motions);
        assert_eq!(clips(&s), ["first", "second"]);
        // Let go again while another is read: nothing of it comes after.
        assert!(!take(&mut s, &named(&["third"]), &mut motions, false));
        assert!(take(&mut s, &json!({}), &mut motions, false));
        assert!(!motions.coming() && clips(&s).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
