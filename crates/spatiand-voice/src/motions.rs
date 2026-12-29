//! Motions from files of every kind a person's motion is kept in, made the room's [`Motion`] --
//! what the room plays on a pal's figure and SpatiLoupe's motion view on any figure (the owner,
//! 2026-12-17: "Try to adopt as wide as possible to recognize the file").
//!
//! - **BVH** (`crate::bvh`), by its ending.
//! - **Second Life's `.anim`**, the viewer's own keyframe format (LLKeyframeMotion, version 1, and
//!   the old version 0), by its ending and its first bytes -- Unity's `.anim` is told apart.
//! - **JSON**, by what is in it, never by its ending alone (JSON is anything):
//!   - hemera's motion (`"object": "motion"`), and one kept with the words it was made from;
//!   - Three.js's `AnimationClip` (`tracks` of `name`/`times`/`values`, `.quaternion` and
//!     `.position` on bones), alone, in a list, or in a Three.js scene with its skeleton;
//!   - Three.js's older model format (`bones` and an animation's `hierarchy` of keys);
//!   - SMPL's turns: AMASS's `poses`/`trans` (and `root_orient`/`pose_body`, SMPL-X's
//!     `global_orient`/`body_pose`, AIST++'s `smpl_poses`), the body's 22 joints of them;
//!   - joints' places frame by frame, HumanML3D's and MotionGPT's 22 joints (`[[[x, y, z], ...]]`).
//!
//!   Lottie (bodymovin) is recognised and is not a motion of a body: a flat drawing that moves.
//!   So are Spine's and DragonBones' skeletons, which are flat too.
//! - **Unity's `.anim`** saved as text (`crate::unity`): Generic clips by their bones' names,
//!   humanoid clips' muscles approximately, by Unity's default ranges.
//! - **NumPy's `.npy` and `.npz`, Python's pickles** (`crate::arrays`, `crate::pickle`, read as
//!   data and never run), by what is in them: SMPL's turns (AMASS, AIST++), joints' places,
//!   HumanML3D's features.
//! - **FBX** is read by `spatiand_figure::motions` (with ufbx, compiled in); told here by its
//!   start and end, so that one with no animation is opened as a model.
//! - **glTF's animations** (`.glb`, `.gltf`, `.vrma`) are read by the figure reader that reads
//!   glTF (`spatiand_figure::motions`), and brought here as a [`Rig`] ([`rig_of_nodes`]).
//!
//! Every reader is bounded -- the file's size ([`MOST_BYTES`]), its joints and frames
//! (`bvh::MOST_RIG_JOINTS`, `bvh::MOST_RIG_FRAMES`), its keys -- so that a broken or hostile
//! file costs nothing. Each makes a [`Rig`], which `bvh::motion_of` makes the motion the same way
//! for all.

use std::collections::HashMap;

use glam::{Mat3, Mat4, Quat, Vec3};
use serde_json::Value;

use crate::bvh::{self, Joint, Rig};
use crate::{arrays, pickle, unity};
use crate::motion::Motion;

/// The largest motion file read: a BVH or JSON of half an hour of capture is well under it.
pub const MOST_BYTES: u64 = 64 << 20;

/// How much of a file's start (and of its end) is looked at to tell what it is.
pub const HEAD: usize = 8 * 1024;

/// Frames a second a motion of keys (an `.anim`, a Three.js clip, glTF's) is sampled at.
pub(crate) const SAMPLED_FPS: f32 = 30.0;

/// What kind of motion a file is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Bvh,
    SecondLife,
    Hemera,
    Three,
    ThreeLegacy,
    Smpl,
    Joints,
    Gltf,
    HumanMl3d,
    Fbx,
    Unity,
    UnityHumanoid,
}

impl Kind {
    /// What it is, in words, for the viewer's title and its description.
    pub fn words(self) -> &'static str {
        match self {
            Kind::Bvh => "BVH motion",
            Kind::SecondLife => "Second Life animation",
            Kind::Hemera => "motion made from words",
            Kind::Three => "Three.js animation",
            Kind::ThreeLegacy => "Three.js animation (old format)",
            Kind::Smpl => "SMPL motion",
            Kind::Joints => "joints' motion",
            Kind::Gltf => "glTF animation",
            Kind::HumanMl3d => "HumanML3D motion",
            Kind::Fbx => "FBX animation",
            Kind::Unity => "Unity animation",
            Kind::UnityHumanoid => "Unity humanoid animation (approximate)",
        }
    }
}

/// What a file was found to be by its name and its first and last bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sniffed {
    /// A body's motion, of this kind.
    Motion(Kind),
    /// Lottie (bodymovin): a flat vector drawing that moves, not a body.
    Lottie,
    /// A flat skeleton's animation -- Spine's, DragonBones' -- named.
    Flat(&'static str),
    /// Unity's `.anim` that moves no body (a material's, a light's), or one saved in binary.
    Unity,
    /// Anything else: as it was.
    Other,
}

/// A name's ending, in small letters.
pub fn ending(name: &str) -> String {
    name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default()
}

/// Whether a file of this name is a motion by its ending alone: a BVH, a VRM animation. (An
/// `.anim` and a `.json` are told by what they hold: [`needs_a_look`].)
pub fn by_ending(name: &str) -> Option<Kind> {
    match ending(name).as_str() {
        "bvh" => Some(Kind::Bvh),
        "vrma" => Some(Kind::Gltf),
        _ => None,
    }
}

/// Whether a file of this name is told by what it holds: JSON; `.anim` (Second Life's or
/// Unity's); NumPy's `.npy` and `.npz` and Python's pickles, which hold any data; and FBX, which
/// may be a model alone.
pub fn needs_a_look(name: &str) -> bool {
    matches!(ending(name).as_str(), "json" | "anim" | "npy" | "npz" | "pkl" | "pickle" | "fbx")
}

/// What a file is, by its name and its start (`head`, at most [`HEAD`] bytes) and end (`tail`,
/// the same; empty when the head is the whole file).
pub fn sniff(name: &str, head: &[u8], tail: &[u8]) -> Sniffed {
    if let Some(kind) = by_ending(name) {
        return Sniffed::Motion(kind);
    }
    match ending(name).as_str() {
        "anim" => {
            if unity::is_yaml(head) {
                if unity::moves_a_body(head, tail) { Sniffed::Motion(Kind::Unity) } else { Sniffed::Unity }
            } else if is_sl_anim(head) {
                Sniffed::Motion(Kind::SecondLife)
            } else if unity::is_binary(head) {
                Sniffed::Unity
            } else {
                Sniffed::Other
            }
        }
        "json" => sniff_json(head, tail),
        "npy" => match arrays::npy_header(head) {
            Some(h) if arrays::number_type(&h.descr).is_some() && arrays::keys_are_motion(&[(String::new(), Some(h.shape.clone()))]) => Sniffed::Motion(Kind::Joints),
            _ => Sniffed::Other,
        },
        "npz" => if arrays::keys_are_motion(&arrays::npz_keys(head, tail)) { Sniffed::Motion(Kind::Smpl) } else { Sniffed::Other },
        "pkl" | "pickle" => if arrays::keys_are_motion(&pickle::keys(head, tail)) { Sniffed::Motion(Kind::Smpl) } else { Sniffed::Other },
        "fbx" => if fbx_moves(head, tail) { Sniffed::Motion(Kind::Fbx) } else { Sniffed::Other },
        _ => Sniffed::Other,
    }
}

/// Whether an FBX file (binary or text) has an animation, by its start -- its `Definitions`,
/// which count the animation curves it has -- and its end, where its `Takes` are listed. One whose
/// start says nothing either way (a long header) is taken to have one: reading it says.
fn fbx_moves(head: &[u8], tail: &[u8]) -> bool {
    let binary = head.starts_with(b"Kaydara FBX Binary");
    if !binary && !contains(head, "FBXHeaderExtension") && !contains(head, "; FBX") {
        return false;
    }
    let curves = contains(head, "AnimationCurve") || contains(tail, "AnimationCurve");
    let takes = if binary { contains(tail, "\x04Take") } else { contains(tail, "Take: \"") };
    curves || takes || !contains(head, "Definitions")
}

/// Second Life's `.anim` by its first bytes: version 1.0, or the old 0.1, then a priority.
fn is_sl_anim(head: &[u8]) -> bool {
    let u16_at = |at: usize| head.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    matches!((u16_at(0), u16_at(2)), (Some(1), Some(0)) | (Some(0), Some(1))) && head.len() >= 12
}

/// One key of an object, as [`scan`] finds it: how deep (1 for the outermost object's), its
/// name, and its value when that is a string.
#[derive(Debug)]
struct Key {
    depth: usize,
    name: String,
    value: Option<String>,
}

/// The keys of JSON text, as far as it goes: what a file's start says of it without reading all
/// of it (a cut-off start is no error). At most a few thousand, each name and value cut short.
fn scan(text: &[u8]) -> Vec<Key> {
    let mut keys = Vec::new();
    let mut stack: Vec<u8> = Vec::new();
    let mut i = 0;
    // A string from `i` (at its opening quote): its first 80 characters, and where it ends.
    let string = |i: usize| -> (String, usize) {
        let mut out = Vec::new();
        let mut k = i + 1;
        while k < text.len() {
            match text[k] {
                b'\\' => {
                    if out.len() < 80 {
                        out.push(*text.get(k + 1).unwrap_or(&b'?'));
                    }
                    k += 2;
                }
                b'"' => return (String::from_utf8_lossy(&out).into_owned(), k + 1),
                c => {
                    if out.len() < 80 {
                        out.push(c);
                    }
                    k += 1;
                }
            }
        }
        (String::from_utf8_lossy(&out).into_owned(), text.len())
    };
    while i < text.len() && keys.len() < 4000 {
        match text[i] {
            b'{' | b'[' => {
                stack.push(text[i]);
                i += 1;
            }
            b'}' | b']' => {
                stack.pop();
                i += 1;
            }
            b'"' => {
                let (s, end) = string(i);
                let mut k = end;
                while k < text.len() && text[k].is_ascii_whitespace() {
                    k += 1;
                }
                if stack.last() == Some(&b'{') && text.get(k) == Some(&b':') {
                    let mut v = k + 1;
                    while v < text.len() && text[v].is_ascii_whitespace() {
                        v += 1;
                    }
                    let (value, next) = if text.get(v) == Some(&b'"') {
                        let (value, next) = string(v);
                        (Some(value), next)
                    } else {
                        (None, v)
                    };
                    keys.push(Key { depth: stack.len(), name: s, value });
                    i = next;
                } else {
                    i = end;
                }
            }
            _ => i += 1,
        }
    }
    keys
}

/// What JSON is, by its start and its end.
pub fn sniff_json(head: &[u8], tail: &[u8]) -> Sniffed {
    let keys = scan(head);
    let has = |name: &str, most_depth: usize| keys.iter().any(|k| k.depth <= most_depth && k.name == name);
    let value_of = |name: &str| keys.iter().find(|k| k.name == name).and_then(|k| k.value.as_deref());
    let top = |name: &str| keys.iter().any(|k| k.depth == 1 && k.name == name);
    let either = |needle: &str| contains(head, needle) || contains(tail, needle);

    // Lottie: its version, frame rate, in and out points; its layers.
    let lottie = ["v", "fr", "ip", "op", "w", "h"].iter().filter(|k| top(k)).count();
    if lottie >= 4 && (top("layers") || top("assets") || either("\"layers\"")) {
        return Sniffed::Lottie;
    }
    // Spine's skeleton: its own version under `skeleton`, or bones and slots.
    if keys.iter().any(|k| k.depth == 2 && k.name == "spine") || (top("bones") && top("slots")) {
        return Sniffed::Flat("Spine");
    }
    if top("armature") && top("frameRate") {
        return Sniffed::Flat("DragonBones");
    }
    // hemera's: said so, or its skeleton's lists (a motion kept with its words has it inside).
    if value_of("object") == Some("motion") || (has("skeleton", 2) && has("parents", 3) && has("offsets", 3)) {
        return Sniffed::Motion(Kind::Hemera);
    }
    // Three.js's clip: tracks named for a bone's turn or place.
    let three_track = keys.iter().any(|k| k.name == "name" && k.value.as_deref().is_some_and(|v| v.ends_with(".quaternion") || v.ends_with(".position")));
    if (has("tracks", 4) && (three_track || has("times", 5))) || (either(".quaternion\"") && either("\"times\"") && (has("tracks", 4) || either("\"tracks\""))) {
        return Sniffed::Motion(Kind::Three);
    }
    // Three.js's older format: an animation's hierarchy of keys.
    if (has("hierarchy", 3) && (has("keys", 5) || either("\"keys\""))) || (top("bones") && either("\"hierarchy\"")) {
        return Sniffed::Motion(Kind::ThreeLegacy);
    }
    // SMPL's turns.
    if ["poses", "pose_body", "body_pose", "smpl_poses"].iter().any(|k| has(k, 2)) && (has("trans", 2) || has("root_orient", 2) || has("global_orient", 2) || has("smpl_trans", 2) || has("poses", 1) || has("smpl_poses", 1)) {
        return Sniffed::Motion(Kind::Smpl);
    }
    // Joints' places: frames of 22 (or 24, 52) points, bare or under a name.
    if joints_in_head(head).is_some() {
        return Sniffed::Motion(Kind::Joints);
    }
    Sniffed::Other
}

pub(crate) fn contains(bytes: &[u8], needle: &str) -> bool {
    let n = needle.as_bytes();
    !n.is_empty() && bytes.windows(n.len()).any(|w| w == n)
}

/// The keys joints' places are found under, besides a bare list.
pub const JOINT_KEYS: &[&str] = &["joints", "positions", "joints3d", "joints_3d", "keypoints3d", "pred_joints", "motion", "data"];

/// How many points a frame of joints' places has, from a file's start: a list of frames, each a
/// list of [x, y, z], 22 or 24 or 52 of them -- bare, or under one of [`JOINT_KEYS`].
fn joints_in_head(head: &[u8]) -> Option<usize> {
    let text = std::str::from_utf8(&head[..head.len().min(HEAD)]).unwrap_or_else(|e| std::str::from_utf8(&head[..e.valid_up_to()]).unwrap_or(""));
    let trimmed = text.trim_start();
    let from = if trimmed.starts_with('[') {
        text.len() - trimmed.len()
    } else {
        let key = JOINT_KEYS.iter().filter_map(|k| text.find(&format!("\"{k}\""))).min()?;
        key + text[key..].find('[')?
    };
    let rest = &text[from..];
    let compact: String = rest.chars().filter(|c| !c.is_whitespace()).take(4096).collect();
    let frame = compact.strip_prefix("[[[")?;
    // The first frame: up to its closing "]]".
    let end = frame.find("]]")?;
    let points: Vec<&str> = frame[..end].split("],[").collect();
    let all_triples = points.iter().all(|p| {
        let n: Vec<&str> = p.split(',').collect();
        n.len() == 3 && n.iter().all(|x| x.parse::<f32>().is_ok())
    });
    (all_triples && [22, 24, 52].contains(&points.len())).then_some(points.len())
}

/// Why a file is not read, short enough to be shown: its first words and its last. What a file
/// has where a number or a name should be is said in it, and may be a megabyte long.
pub fn in_short(why: String) -> String {
    const FIRST: usize = 160;
    const LAST: usize = 60;
    let long = why.chars().count();
    if long <= FIRST + LAST {
        return why;
    }
    why.chars().take(FIRST).chain(std::iter::once('\u{2026}')).chain(why.chars().skip(long - LAST)).collect()
}

/// A motion from a file's bytes, by its name and what it holds; and what kind it was.
pub fn read(name: &str, bytes: &[u8]) -> Result<(Motion, Kind), String> {
    read_any(name, bytes).map_err(in_short)
}

fn read_any(name: &str, bytes: &[u8]) -> Result<(Motion, Kind), String> {
    if bytes.len() as u64 > MOST_BYTES {
        return Err(format!("it is larger than the {} MB a motion is read to", MOST_BYTES >> 20));
    }
    match ending(name).as_str() {
        "bvh" => return Ok((bvh::read(&String::from_utf8_lossy(bytes))?, Kind::Bvh)),
        "anim" => {
            if unity::is_yaml(bytes) || (!is_sl_anim(bytes) && unity::is_binary(bytes)) {
                let (rig, looping, humanoid) = unity::read(bytes)?;
                let mut m = bvh::motion_of(&rig)?;
                m.looping = looping;
                return Ok((m, if humanoid { Kind::UnityHumanoid } else { Kind::Unity }));
            }
            let (rig, looping) = sl_anim(bytes)?;
            let mut m = bvh::motion_of(&rig)?;
            m.looping = looping;
            return Ok((m, Kind::SecondLife));
        }
        "glb" | "gltf" | "vrma" | "vrm" => return Err("glTF's animations are read with its figure".into()),
        "fbx" => return Err("FBX's animations are read with the figure reader (spatiand_figure)".into()),
        "npy" => {
            let mut budget = arrays::MOST_VALUES;
            let (rig, kind) = arrays::body_motion(&arrays::read_npy(bytes, &mut budget)?)?;
            return Ok((bvh::motion_of(&rig)?, kind));
        }
        "npz" => {
            let (rig, kind) = arrays::body_motion(&arrays::read_npz(bytes)?)?;
            return Ok((bvh::motion_of(&rig)?, kind));
        }
        "pkl" | "pickle" => {
            let (rig, kind) = arrays::body_motion(&pickle::read(bytes)?)?;
            return Ok((bvh::motion_of(&rig)?, kind));
        }
        _ => {}
    }
    let v: Value = serde_json::from_slice(bytes).map_err(|e| format!("not JSON: {e}"))?;
    json_motion(&v)
}

/// A motion from JSON, of whichever kind it is.
pub fn json_motion(v: &Value) -> Result<(Motion, Kind), String> {
    // hemera's own, or kept with the words it was made from.
    let hemera = v.get("motion").filter(|m| m.get("skeleton").is_some()).unwrap_or(v);
    if hemera.get("skeleton").and_then(|s| s.get("parents")).is_some() && hemera.get("frames").is_some() {
        let m: Motion = serde_json::from_value(hemera.clone()).map_err(|e| format!("not a motion: {e}"))?;
        m.check()?;
        if m.frames.len() > bvh::MOST_RIG_FRAMES || m.skeleton.joints.len() > bvh::MOST_RIG_JOINTS {
            return Err("the motion is too large to play".into());
        }
        return Ok((m, Kind::Hemera));
    }
    if let Some(rig) = three(v)? {
        return Ok((bvh::motion_of(&rig)?, Kind::Three));
    }
    if let Some(rig) = three_legacy(v)? {
        return Ok((bvh::motion_of(&rig)?, Kind::ThreeLegacy));
    }
    if let Some(rig) = smpl(v)? {
        return Ok((bvh::motion_of(&rig)?, Kind::Smpl));
    }
    if let Some(rig) = joints_places(v)? {
        return Ok((bvh::motion_of(&rig)?, Kind::Joints));
    }
    Err("it is JSON, but not a motion of a body that is known here".into())
}

// ---------------------------------------------------------------------------------------------
// Second Life's .anim

/// Second Life's skeleton (avatar_skeleton.xml's bones that animations turn): each bone, its
/// parent, where it is from its parent at rest, in metres, in SL's frame (+X its front, +Y its
/// left, +Z up). Bento's added bones (fingers, face, wings, tail, the extra spine joints) are
/// left out: a body's motion is in these.
const SL_BONES: &[(&str, Option<&str>, [f32; 3])] = &[
    ("mPelvis", None, [0.0, 0.0, 1.067]),
    ("mTorso", Some("mPelvis"), [0.0, 0.0, 0.084]),
    ("mChest", Some("mTorso"), [-0.015, 0.0, 0.205]),
    ("mNeck", Some("mChest"), [-0.010, 0.0, 0.251]),
    ("mHead", Some("mNeck"), [0.0, 0.0, 0.076]),
    ("mSkull", Some("mHead"), [0.0, 0.0, 0.079]),
    ("mCollarLeft", Some("mChest"), [-0.021, 0.085, 0.165]),
    ("mShoulderLeft", Some("mCollarLeft"), [0.0, 0.079, 0.0]),
    ("mElbowLeft", Some("mShoulderLeft"), [0.0, 0.248, 0.0]),
    ("mWristLeft", Some("mElbowLeft"), [0.0, 0.205, 0.0]),
    ("mCollarRight", Some("mChest"), [-0.021, -0.085, 0.165]),
    ("mShoulderRight", Some("mCollarRight"), [0.0, -0.079, 0.0]),
    ("mElbowRight", Some("mShoulderRight"), [0.0, -0.248, 0.0]),
    ("mWristRight", Some("mElbowRight"), [0.0, -0.205, 0.0]),
    ("mHipLeft", Some("mPelvis"), [0.034, 0.127, -0.041]),
    ("mKneeLeft", Some("mHipLeft"), [-0.001, -0.046, -0.491]),
    ("mAnkleLeft", Some("mKneeLeft"), [-0.029, 0.001, -0.468]),
    ("mFootLeft", Some("mAnkleLeft"), [0.112, 0.0, -0.061]),
    ("mToeLeft", Some("mFootLeft"), [0.109, 0.0, 0.0]),
    ("mHipRight", Some("mPelvis"), [0.034, -0.129, -0.041]),
    ("mKneeRight", Some("mHipRight"), [-0.001, 0.049, -0.491]),
    ("mAnkleRight", Some("mKneeRight"), [-0.029, 0.0, -0.468]),
    ("mFootRight", Some("mAnkleRight"), [0.112, 0.0, -0.061]),
    ("mToeRight", Some("mFootRight"), [0.109, 0.0, 0.0]),
];

/// The most an SL pelvis moves from where it stands, as the viewer packs its places (metres).
const SL_MOST_OFFSET: f32 = 5.0;

/// SL's frame (+X front, +Y left, +Z up) as a rig's (+X left, +Y up, +Z front): a turn of the
/// axes, the same for places and for turns' axes.
fn from_sl(v: Vec3) -> Vec3 {
    Vec3::new(v.y, v.z, v.x)
}

fn quat_from_sl(q: Quat) -> Quat {
    Quat::from_xyzw(q.y, q.z, q.x, q.w)
}

/// Bytes read in order, each read saying when it runs past the end.
struct Bytes<'a> {
    b: &'a [u8],
    at: usize,
}

impl Bytes<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], String> {
        let out = self.b.get(self.at..self.at + n).ok_or("the animation ends before it should")?;
        self.at += n;
        Ok(out)
    }
    fn u16(&mut self) -> Result<u16, String> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }
    fn i32(&mut self) -> Result<i32, String> {
        let b = self.take(4)?;
        Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn f32(&mut self) -> Result<f32, String> {
        let b = self.take(4)?;
        let v = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        Ok(if v.is_finite() { v } else { 0.0 })
    }
    /// A string ended by a zero, at most 255 bytes, as the viewer writes names.
    fn string(&mut self) -> Result<String, String> {
        let rest = self.b.get(self.at..).unwrap_or_default();
        let end = rest.iter().take(256).position(|b| *b == 0).ok_or("a name in the animation that does not end")?;
        let s = String::from_utf8_lossy(&rest[..end]).into_owned();
        self.at += end + 1;
        Ok(s)
    }
    fn left(&self) -> usize {
        self.b.len().saturating_sub(self.at)
    }
}

/// The viewer's U16 to a number between `low` and `high`, a value close to zero made zero.
fn sl_unpack(v: u16, low: f32, high: f32) -> f32 {
    let x = v as f32 * (high - low) / 65535.0 + low;
    if x.abs() < (high - low) / 65535.0 { 0.0 } else { x }
}

/// Second Life's `.anim` made a rig, and whether it loops.
pub fn sl_anim(bytes: &[u8]) -> Result<(Rig, bool), String> {
    let mut r = Bytes { b: bytes, at: 0 };
    let (version, sub) = (r.u16()?, r.u16()?);
    let old = match (version, sub) {
        (1, 0) => false,
        (0, 1) => true,
        _ => return Err(format!("not a Second Life animation (version {version}.{sub})")),
    };
    let _priority = r.i32()?;
    let duration = r.f32()?.clamp(0.0, 60.0 * 30.0);
    let _emote = r.string()?;
    let (_loop_in, _loop_out) = (r.f32()?, r.f32()?);
    let looping = r.i32()? != 0;
    let (_ease_in, _ease_out) = (r.f32()?, r.f32()?);
    let _hand = r.i32()?;
    let joints = r.i32()?;
    if !(0..=1024).contains(&joints) {
        return Err("an animation of more joints than a skeleton has".into());
    }
    // Each bone the animation turns: its keys of turns, and the pelvis's of places.
    let mut rot_keys: Vec<Vec<(f32, Quat)>> = vec![Vec::new(); SL_BONES.len()];
    let mut pos_keys: Vec<(f32, Vec3)> = Vec::new();
    let mut known = 0;
    for _ in 0..joints {
        let name = r.string()?;
        let _joint_priority = r.i32()?;
        let n = r.i32()?;
        let size = if old { 16 } else { 8 };
        if n < 0 || n as usize * size > r.left() {
            return Err("an animation whose keys run past its end".into());
        }
        let bone = SL_BONES.iter().position(|(b, _, _)| b.eq_ignore_ascii_case(&name));
        let mut keys = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let (time, q) = if old {
                let t = r.f32()?;
                let (x, y, z) = (r.f32()?, r.f32()?, r.f32()?);
                // Degrees about X, then Y, then Z (the viewer's "ZYX" order: Rz * Ry * Rx).
                (t, Quat::from_rotation_z(z.to_radians()) * Quat::from_rotation_y(y.to_radians()) * Quat::from_rotation_x(x.to_radians()))
            } else {
                let t = sl_unpack(r.u16()?, 0.0, duration);
                let (x, y, z) = (sl_unpack(r.u16()?, -1.0, 1.0), sl_unpack(r.u16()?, -1.0, 1.0), sl_unpack(r.u16()?, -1.0, 1.0));
                let w = (1.0 - (x * x + y * y + z * z)).max(0.0).sqrt();
                (t, Quat::from_xyzw(x, y, z, w).normalize())
            };
            keys.push((time, quat_from_sl(q)));
        }
        let n = r.i32()?;
        let size = if old { 16 } else { 8 };
        if n < 0 || n as usize * size > r.left() {
            return Err("an animation whose keys run past its end".into());
        }
        let mut places = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let (time, p) = if old {
                (r.f32()?, Vec3::new(r.f32()?, r.f32()?, r.f32()?))
            } else {
                let t = sl_unpack(r.u16()?, 0.0, duration);
                (t, Vec3::new(sl_unpack(r.u16()?, -SL_MOST_OFFSET, SL_MOST_OFFSET), sl_unpack(r.u16()?, -SL_MOST_OFFSET, SL_MOST_OFFSET), sl_unpack(r.u16()?, -SL_MOST_OFFSET, SL_MOST_OFFSET)))
            };
            places.push((time, from_sl(p)));
        }
        if let Some(b) = bone {
            known += 1;
            keys.sort_by(|a, b| a.0.total_cmp(&b.0));
            rot_keys[b] = keys;
            if b == 0 {
                places.sort_by(|a, b| a.0.total_cmp(&b.0));
                pos_keys = places;
            }
        }
    }
    if known == 0 {
        return Err("the animation moves none of a body's bones (only Bento's own, or none)".into());
    }
    let joints: Vec<Joint> = SL_BONES
        .iter()
        .map(|(name, parent, at)| Joint { name: name.to_string(), parent: parent.and_then(|p| SL_BONES.iter().position(|(b, _, _)| *b == p)), offset: from_sl(Vec3::from(*at)), end: false })
        .collect();
    let rest_root = joints[0].offset;
    let frames_n = ((duration * SAMPLED_FPS).ceil() as usize + 1).min(bvh::MOST_RIG_FRAMES);
    let mut frames = Vec::with_capacity(frames_n);
    for f in 0..frames_n {
        let t = f as f32 / SAMPLED_FPS;
        let turns: Vec<Quat> = rot_keys.iter().map(|keys| sample_quat(keys, t)).collect();
        let root = rest_root + sample_vec(&pos_keys, t);
        frames.push((root, turns));
    }
    Ok((Rig { joints, fps: SAMPLED_FPS, frames, z_up: Some(false), reference_first: false }, looping))
}

/// Keys of turns at `t`: between the two around it, held at the ends; none, no turn.
fn sample_quat(keys: &[(f32, Quat)], t: f32) -> Quat {
    match keys {
        [] => Quat::IDENTITY,
        [only] => only.1,
        _ => {
            let k = keys.partition_point(|(time, _)| *time <= t);
            if k == 0 {
                return keys[0].1;
            }
            if k >= keys.len() {
                return keys[keys.len() - 1].1;
            }
            let ((t0, a), (t1, b)) = (keys[k - 1], keys[k]);
            let u = if t1 > t0 { ((t - t0) / (t1 - t0)).clamp(0.0, 1.0) } else { 0.0 };
            let b = if a.dot(b) < 0.0 { -b } else { b };
            a.slerp(b, u).normalize()
        }
    }
}

fn sample_vec(keys: &[(f32, Vec3)], t: f32) -> Vec3 {
    match keys {
        [] => Vec3::ZERO,
        [only] => only.1,
        _ => {
            let k = keys.partition_point(|(time, _)| *time <= t);
            if k == 0 {
                return keys[0].1;
            }
            if k >= keys.len() {
                return keys[keys.len() - 1].1;
            }
            let ((t0, a), (t1, b)) = (keys[k - 1], keys[k]);
            let u = if t1 > t0 { ((t - t0) / (t1 - t0)).clamp(0.0, 1.0) } else { 0.0 };
            a.lerp(b, u)
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Skeletons of nodes: glTF's, a Three.js scene's

/// A node of a scene at rest: its name, its parent, and its own place, turn and size.
#[derive(Clone, Debug)]
pub struct Node {
    pub name: String,
    pub parent: Option<usize>,
    pub t: Vec3,
    pub r: Quat,
    pub s: Vec3,
}

/// A scene's nodes, animated, made a rig: `frames` is each frame's own place and turn of every
/// node (the rest where nothing animates it); `animated` the nodes the animation turns, and
/// `moved` those it moves. The rig's root is the node that moves the body (a figure's hips, whose
/// place the animation walks), or else the lowest node above all that turn; the rig is what is
/// under it, laid out as the scene stands at rest, scaled as the scene scales it.
pub fn rig_of_nodes(nodes: &[Node], animated: &[bool], moved: &[bool], fps: f32, frames: &[Vec<(Vec3, Quat)>]) -> Result<Rig, String> {
    let n = nodes.len();
    if n == 0 || n > 4 * bvh::MOST_RIG_JOINTS || frames.is_empty() || frames.len() > bvh::MOST_RIG_FRAMES {
        return Err("the animation has no skeleton or no frames, or is too large".into());
    }
    let parent_ok = nodes.iter().enumerate().all(|(i, node)| node.parent.is_none_or(|p| p < n && p != i));
    if !parent_ok {
        return Err("the animation's skeleton does not add up".into());
    }
    // Parents before children; a loop is no skeleton.
    let mut order = Vec::with_capacity(n);
    let mut placed = vec![false; n];
    for _ in 0..n {
        let before = order.len();
        for i in 0..n {
            if !placed[i] && nodes[i].parent.is_none_or(|p| placed[p]) {
                placed[i] = true;
                order.push(i);
            }
        }
        if order.len() == n {
            break;
        }
        if order.len() == before {
            return Err("the animation's skeleton loops".into());
        }
    }
    let above = |mut i: usize, of: usize| loop {
        if i == of {
            return true;
        }
        match nodes[i].parent {
            Some(p) => i = p,
            None => return false,
        }
    };
    // How deep each node is, and its top; how many that turn are at it or under it. (Each found
    // once, from its parent's: asked node by node of a long chain it took minutes.)
    let turns = |i: usize| animated.get(i).copied().unwrap_or(false);
    let (mut deep, mut top, mut under) = (vec![0usize; n], (0..n).collect::<Vec<_>>(), (0..n).map(|i| usize::from(turns(i))).collect::<Vec<_>>());
    for &i in &order {
        if let Some(p) = nodes[i].parent {
            (deep[i], top[i]) = (deep[p] + 1, top[p]);
        }
    }
    for &i in order.iter().rev() {
        if let Some(p) = nodes[i].parent {
            under[p] += under[i];
        }
    }
    let turned: Vec<usize> = (0..n).filter(|i| turns(*i)).collect();
    if turned.is_empty() {
        return Err("the animation turns nothing".into());
    }
    // The node that moves the body: of those whose place is animated, the one above most of what
    // turns, if that is most of it.
    let mover = (0..n).filter(|i| moved.get(*i).copied().unwrap_or(false)).max_by_key(|i| (under[*i], std::cmp::Reverse(deep[*i]))).filter(|m| under[*m] * 5 >= turned.len() * 4 && under[*m] >= 3);
    // Else the lowest node above all that turn, in the tree that has most of them.
    let root = mover.or_else(|| {
        let first = turned.iter().copied().max_by_key(|t| under[top[*t]])?;
        let mut r = first;
        while under[r] < under[top[first]] {
            r = nodes[r].parent?;
        }
        Some(r)
    });
    let root = root.ok_or("the animation's skeleton has no root")?;
    // The rig: the root and everything under it, parents first.
    let kept: Vec<usize> = order.iter().copied().filter(|i| above(*i, root)).collect();
    if kept.len() > bvh::MOST_RIG_JOINTS {
        return Err("the animation's skeleton has too many joints".into());
    }
    let index_of = |i: usize| kept.iter().position(|k| *k == i);
    // Each node's place in the world at rest, and in each frame.
    let world = |local: &dyn Fn(usize) -> (Vec3, Quat)| {
        let mut m = vec![Mat4::IDENTITY; n];
        for &i in &order {
            let (t, r) = local(i);
            let own = Mat4::from_scale_rotation_translation(nodes[i].s, r, t);
            m[i] = nodes[i].parent.map(|p| m[p] * own).unwrap_or(own);
        }
        m
    };
    let rest_world = world(&|i| (nodes[i].t, nodes[i].r));
    let scale_of = |m: &Mat4| {
        let m3 = Mat3::from_mat4(*m);
        (m3.x_axis.length() + m3.y_axis.length() + m3.z_axis.length()) / 3.0
    };
    let turn_of = |m: &Mat4| {
        let m3 = Mat3::from_mat4(*m);
        let (x, y, z) = (m3.x_axis.normalize_or_zero(), m3.y_axis.normalize_or_zero(), m3.z_axis.normalize_or_zero());
        Quat::from_mat3(&Mat3::from_cols(x, y, z)).normalize()
    };
    let joints: Vec<Joint> = kept
        .iter()
        .map(|&i| {
            let offset = if i == root { rest_world[i].w_axis.truncate() } else { nodes[i].t * nodes[i].parent.map(|p| scale_of(&rest_world[p])).unwrap_or(1.0) };
            Joint { name: nodes[i].name.clone(), parent: if i == root { None } else { nodes[i].parent.and_then(index_of) }, offset, end: false }
        })
        .collect();
    let rest: Vec<Quat> = kept.iter().map(|&i| if i == root { turn_of(&rest_world[i]) } else { nodes[i].r }).collect();
    let mut rig_frames = Vec::with_capacity(frames.len());
    for frame in frames {
        if frame.len() != n {
            return Err("an animation's frame does not fit its skeleton".into());
        }
        // Only the root's place in the world is needed: the nodes above it and itself.
        let mut m = Mat4::IDENTITY;
        let mut chain = vec![root];
        while let Some(p) = nodes[*chain.last().unwrap()].parent {
            chain.push(p);
        }
        for &i in chain.iter().rev() {
            let (t, r) = frame[i];
            m *= Mat4::from_scale_rotation_translation(nodes[i].s, r, t);
        }
        let turns: Vec<Quat> = kept.iter().map(|&i| if i == root { turn_of(&m) } else { frame[i].1 }).collect();
        rig_frames.push((m.w_axis.truncate(), turns));
    }
    let _ = world;
    Ok(Rig::rested(joints, &rest, fps, rig_frames, Some(false)))
}

// ---------------------------------------------------------------------------------------------
// Three.js

/// Numbers from a JSON list, at most `most` of them; anything not a number is none.
fn numbers(v: Option<&Value>, most: usize) -> Result<Vec<f32>, String> {
    let Some(list) = v.and_then(Value::as_array) else { return Ok(Vec::new()) };
    if list.len() > most {
        return Err("an animation of more keys than are read".into());
    }
    Ok(list.iter().map(|x| x.as_f64().map(|f| f as f32).filter(|f| f.is_finite()).unwrap_or(0.0)).collect())
}

/// The most numbers a JSON motion's keys may have, all told.
const MOST_NUMBERS: usize = 32 << 20;

/// A Three.js track's bone and what it moves: `Hips.quaternion`, `.bones[Hips].quaternion`,
/// `Armature/Hips.position`.
fn track_target(name: &str) -> Option<(String, String)> {
    if let Some(start) = name.find("bones[") {
        let rest = &name[start + 6..];
        let end = rest.find(']')?;
        let property = rest[end + 1..].trim_start_matches('.').to_string();
        return Some((rest[..end].to_string(), property));
    }
    let (node, property) = name.rsplit_once('.')?;
    let node = node.rsplit('/').next().unwrap_or(node);
    Some((node.to_string(), property.to_string()))
}

/// A file's turn one long; none at all (0 0 0 0) is no turn.
fn unit(q: Quat) -> Quat {
    let q = q.normalize();
    if q.is_finite() { q } else { Quat::IDENTITY }
}

/// One track of a Three.js clip, sampled.
pub(crate) struct ThreeTrack {
    pub(crate) bone: String,
    pub(crate) turn: bool,
    pub(crate) step: bool,
    pub(crate) times: Vec<f32>,
    pub(crate) values: Vec<f32>,
}

impl ThreeTrack {
    fn at(&self, t: f32) -> [f32; 4] {
        let w = if self.turn { 4 } else { 3 };
        let n = self.times.len().min(self.values.len() / w);
        let get = |k: usize| -> [f32; 4] {
            let mut v = [0.0, 0.0, 0.0, 1.0];
            v[..w].copy_from_slice(&self.values[k * w..k * w + w]);
            v
        };
        if n == 0 {
            return [0.0, 0.0, 0.0, 1.0];
        }
        let k = self.times[..n].partition_point(|x| *x <= t);
        if k == 0 {
            return get(0);
        }
        if k >= n || self.step {
            return get(k.min(n) - 1);
        }
        let (t0, t1) = (self.times[k - 1], self.times[k]);
        let u = if t1 > t0 { ((t - t0) / (t1 - t0)).clamp(0.0, 1.0) } else { 0.0 };
        let (a, b) = (get(k - 1), get(k));
        if self.turn {
            let (a, b) = (unit(Quat::from_array(a)), unit(Quat::from_array(b)));
            let b = if a.dot(b) < 0.0 { -b } else { b };
            a.slerp(b, u).normalize().to_array()
        } else {
            std::array::from_fn(|i| a[i] + (b[i] - a[i]) * u)
        }
    }
}

/// The first clip of a Three.js file that turns bones -- a clip, a list of them, a scene's
/// `animations` -- made a rig; `None` when it has none.
fn three(v: &Value) -> Result<Option<Rig>, String> {
    let candidates: Vec<&Value> = if v.get("tracks").is_some() {
        vec![v]
    } else if let Some(list) = v.as_array() {
        list.iter().collect()
    } else if let Some(list) = v.get("animations").and_then(Value::as_array) {
        list.iter().collect()
    } else {
        Vec::new()
    };
    let Some(clip) = candidates.into_iter().find(|c| c.get("tracks").and_then(Value::as_array).is_some_and(|t| t.iter().any(|t| t.get("name").and_then(Value::as_str).is_some_and(|n| n.ends_with(".quaternion"))))) else {
        return Ok(None);
    };
    let mut tracks = Vec::new();
    let mut total = 0;
    for t in clip.get("tracks").and_then(Value::as_array).into_iter().flatten() {
        let Some((bone, property)) = t.get("name").and_then(Value::as_str).and_then(track_target) else { continue };
        let turn = match property.as_str() {
            "quaternion" => true,
            "position" => false,
            _ => continue,
        };
        let times = numbers(t.get("times"), MOST_NUMBERS)?;
        let values = numbers(t.get("values"), MOST_NUMBERS)?;
        total += times.len() + values.len();
        if total > MOST_NUMBERS {
            return Err("an animation of more keys than are read".into());
        }
        if times.is_empty() || times.windows(2).any(|w| w[1] < w[0]) {
            continue;
        }
        let step = t.get("interpolation").and_then(Value::as_u64) == Some(2300);
        tracks.push(ThreeTrack { bone, turn, step, times, values });
    }
    if tracks.is_empty() {
        return Ok(None);
    }
    let duration = clip.get("duration").and_then(Value::as_f64).map(|d| d as f32).filter(|d| d.is_finite() && *d > 0.0).unwrap_or_else(|| tracks.iter().filter_map(|t| t.times.last().copied()).fold(0.0, f32::max));
    let frames_n = ((duration.clamp(0.0, 3600.0) * SAMPLED_FPS).ceil() as usize + 1).min(bvh::MOST_RIG_FRAMES);
    // Each bone's turns and places, by its name: the last said of either, which is what it does.
    let mut last: HashMap<&str, [Option<&ThreeTrack>; 2]> = HashMap::new();
    for t in &tracks {
        last.entry(&t.bone).or_default()[usize::from(t.turn)] = Some(t);
    }
    // A scene's own skeleton, where the file has one: its bones, as its nodes stand at rest.
    if let Some(tree) = v.get("object") {
        let mut nodes = Vec::new();
        three_nodes(tree, None, &mut nodes, 0);
        let of_node: Vec<[Option<&ThreeTrack>; 2]> = nodes.iter().map(|n| last.get(n.name.as_str()).copied().unwrap_or_default()).collect();
        if of_node.iter().flatten().any(Option::is_some) {
            bvh::fits(nodes.len(), frames_n)?;
            let animated: Vec<bool> = of_node.iter().map(|t| t[1].is_some()).collect();
            let moved: Vec<bool> = of_node.iter().map(|t| t[0].is_some()).collect();
            let frames: Vec<Vec<(Vec3, Quat)>> = (0..frames_n)
                .map(|f| {
                    let time = f as f32 / SAMPLED_FPS;
                    nodes
                        .iter()
                        .zip(&of_node)
                        .map(|(n, tracks)| {
                            let mut t = n.t;
                            let mut r = n.r;
                            for track in tracks.iter().flatten() {
                                let v = track.at(time);
                                if track.turn {
                                    r = unit(Quat::from_array(v));
                                } else {
                                    t = Vec3::new(v[0], v[1], v[2]);
                                }
                            }
                            (t, r)
                        })
                        .collect()
                })
                .collect();
            return rig_of_nodes(&nodes, &animated, &moved, SAMPLED_FPS, &frames).map(Some);
        }
    }
    three_by_names(&tracks, frames_n).map(Some)
}

/// A Three.js scene's nodes (`object`, its `children`), each with its matrix at rest.
fn three_nodes(node: &Value, parent: Option<usize>, out: &mut Vec<Node>, depth: usize) {
    if out.len() >= 4 * bvh::MOST_RIG_JOINTS || depth > 256 {
        return;
    }
    let m: Vec<f32> = node.get("matrix").and_then(Value::as_array).map(|a| a.iter().map(|x| x.as_f64().unwrap_or(0.0) as f32).collect()).unwrap_or_default();
    let (s, r, t) = if m.len() == 16 { Mat4::from_cols_slice(&m).to_scale_rotation_translation() } else { (Vec3::ONE, Quat::IDENTITY, Vec3::ZERO) };
    let (r, s) = (unit(r), if s.is_finite() { s } else { Vec3::ONE });
    out.push(Node { name: node.get("name").and_then(Value::as_str).unwrap_or_default().to_string(), parent, t, r, s });
    let me = out.len() - 1;
    for child in node.get("children").and_then(Value::as_array).into_iter().flatten() {
        three_nodes(child, Some(me), out, depth + 1);
    }
}

/// A part of a person's body, as a bone's name says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Part {
    Hips,
    Spine,
    Neck,
    Head,
    Collar,
    UpperArm,
    Forearm,
    Hand,
    Thigh,
    Shin,
    Foot,
    Toe,
}

/// A bone's side and part by its name, and for a spine its place in it (`Spine2` after `Spine1`,
/// `Chest` after both).
pub(crate) fn part_of(name: &str) -> Option<(i32, Part, u32)> {
    let (side, base) = bvh::side_and_base(name);
    let number: u32 = name.chars().rev().take_while(char::is_ascii_digit).collect::<String>().chars().rev().collect::<String>().parse().unwrap_or(0);
    let is = |list: &[&str]| list.contains(&base.as_str());
    let part = if side == 0 {
        if is(bvh::PELVIS) {
            Part::Hips
        } else if base == "spine" || base == "abdomen" || base == "torso" || base == "mtorso" {
            return Some((0, Part::Spine, number));
        } else if base == "chest" || base == "mchest" {
            return Some((0, Part::Spine, 100 + number));
        } else if base == "upperchest" {
            return Some((0, Part::Spine, 200 + number));
        } else if is(bvh::NECK) {
            Part::Neck
        } else if is(bvh::HEAD) {
            Part::Head
        } else {
            return None;
        }
    } else if is(bvh::COLLAR) {
        Part::Collar
    } else if is(bvh::UPPER_ARM) {
        Part::UpperArm
    } else if is(bvh::FOREARM) {
        Part::Forearm
    } else if is(bvh::HAND) {
        Part::Hand
    } else if is(bvh::THIGH) {
        Part::Thigh
    } else if is(bvh::SHIN) {
        Part::Shin
    } else if is(bvh::ANKLE) {
        Part::Foot
    } else if is(bvh::TOE) {
        Part::Toe
    } else {
        return None;
    };
    Some((side, part, 0))
}

/// Where a part is from the one before it in a person standing in a T-pose, in metres, +Y up, its
/// left at +X (for its left; mirrored for its right), facing +Z.
pub(crate) fn template(part: Part) -> Vec3 {
    match part {
        Part::Hips => Vec3::new(0.0, 0.95, 0.0),
        Part::Spine => Vec3::new(0.0, 0.12, 0.0),
        Part::Neck => Vec3::new(0.0, 0.14, 0.0),
        Part::Head => Vec3::new(0.0, 0.10, 0.0),
        Part::Collar => Vec3::new(0.03, 0.10, 0.0),
        Part::UpperArm => Vec3::new(0.12, 0.0, 0.0),
        Part::Forearm => Vec3::new(0.27, 0.0, 0.0),
        Part::Hand => Vec3::new(0.25, 0.0, 0.0),
        Part::Thigh => Vec3::new(0.09, -0.06, 0.0),
        Part::Shin => Vec3::new(0.0, -0.42, 0.0),
        Part::Foot => Vec3::new(0.0, -0.42, 0.0),
        Part::Toe => Vec3::new(0.0, -0.05, 0.13),
    }
}

/// A clip with no skeleton of its own, laid on a person's by its bones' names: each part's bone
/// from the one before it as the clip's own places say, where it has them for every bone, else
/// as a person stands in a T-pose. Right for a skeleton whose bones are not turned at rest (a
/// BVH's, made a clip); one turned at rest has no such clip without its scene (`object`).
pub(crate) fn three_by_names(tracks: &[ThreeTrack], frames_n: usize) -> Result<Rig, String> {
    // Each bone's first turns and places, by its name.
    let mut first: HashMap<&str, [Option<&ThreeTrack>; 2]> = HashMap::new();
    let mut bones: Vec<(String, i32, Part, u32)> = Vec::new();
    for t in tracks {
        let new = !first.contains_key(t.bone.as_str());
        first.entry(&t.bone).or_default()[usize::from(t.turn)].get_or_insert(t);
        if !new {
            continue;
        }
        if bones.len() > bvh::MOST_RIG_JOINTS {
            return Err("the animation's skeleton has too many joints".into());
        }
        if let Some((side, part, k)) = part_of(&t.bone) {
            if !bones.iter().any(|b| b.1 == side && b.2 == part && (part != Part::Spine || b.3 == k)) {
                bones.push((t.bone.clone(), side, part, k));
            }
        }
    }
    bvh::fits(bones.len(), frames_n)?;
    let track_of = |name: &str, turn: bool| first.get(name).and_then(|t| t[usize::from(turn)]);
    bones.sort_by_key(|b| (b.2, b.3, -b.1));
    let hips = bones.iter().position(|b| b.2 == Part::Hips).ok_or("the animation names no hips: its bones are not a person's")?;
    let hips_bone = bones.remove(hips);
    bones.insert(0, hips_bone);
    let find = |bones: &[(String, i32, Part, u32)], side: i32, part: Part| bones.iter().position(|b| b.1 == side && b.2 == part);
    let spine_last = |bones: &[(String, i32, Part, u32)]| bones.iter().rposition(|b| b.2 == Part::Spine);
    let mut parents: Vec<Option<usize>> = Vec::new();
    for (k, (_, side, part, _)) in bones.iter().enumerate() {
        let before = &bones[..k];
        let p = match part {
            Part::Hips => None,
            Part::Spine => spine_last(before).or(Some(0)),
            Part::Neck => spine_last(before).or(Some(0)),
            Part::Head => find(before, 0, Part::Neck).or(spine_last(before)).or(Some(0)),
            Part::Collar => spine_last(before).or(Some(0)),
            Part::UpperArm => find(before, *side, Part::Collar).or(spine_last(before)).or(Some(0)),
            Part::Forearm => find(before, *side, Part::UpperArm),
            Part::Hand => find(before, *side, Part::Forearm),
            Part::Thigh => Some(0),
            Part::Shin => find(before, *side, Part::Thigh),
            Part::Foot => find(before, *side, Part::Shin),
            Part::Toe => find(before, *side, Part::Foot),
        };
        if p.is_none() && *part != Part::Hips {
            return Err("the animation's bones are not all of a person's limbs".into());
        }
        parents.push(p);
    }
    let first_place = |name: &str| track_of(name, false).map(|t| {
        let v = t.at(0.0);
        Vec3::new(v[0], v[1], v[2])
    });
    let all_placed = bones.iter().skip(1).all(|b| first_place(&b.0).is_some());
    let mirror = |v: Vec3, side: i32| if side < 0 { Vec3::new(-v.x, v.y, v.z) } else { v };
    let offsets: Vec<Vec3> = bones
        .iter()
        .map(|(name, side, part, _)| if all_placed && *part != Part::Hips { first_place(name).unwrap_or(Vec3::ZERO) } else { mirror(template(*part), *side) })
        .collect();
    let joints: Vec<Joint> = bones.iter().zip(&parents).zip(&offsets).map(|(((name, ..), parent), offset)| Joint { name: name.clone(), parent: *parent, offset: *offset, end: false }).collect();
    // The hips' place: the clip's, as it is (its own units with its own places), or brought to
    // the T-pose's height from where it starts.
    let hips_name = bones[0].0.clone();
    let hips_track = track_of(&hips_name, false);
    let start = hips_track.map(|t| {
        let v = t.at(0.0);
        Vec3::new(v[0], v[1], v[2])
    });
    let k = match start {
        Some(s) if !all_placed && s.y.abs() > 0.05 => template(Part::Hips).y / s.y.abs(),
        _ => 1.0,
    };
    let turning: Vec<Option<&ThreeTrack>> = bones.iter().map(|(name, ..)| track_of(name, true)).collect();
    let frames: Vec<(Vec3, Vec<Quat>)> = (0..frames_n)
        .map(|f| {
            let time = f as f32 / SAMPLED_FPS;
            let root = match (hips_track, start) {
                (Some(t), Some(s)) => {
                    let v = t.at(time);
                    let v = Vec3::new(v[0], v[1], v[2]);
                    if all_placed { v } else { template(Part::Hips) + (v - s) * k }
                }
                _ => joints[0].offset,
            };
            let turns = turning.iter().map(|t| t.map(|t| unit(Quat::from_array(t.at(time)))).unwrap_or(Quat::IDENTITY)).collect();
            (root, turns)
        })
        .collect();
    let mut joints = joints;
    joints[0].offset = frames.first().map(|f| f.0).unwrap_or(joints[0].offset);
    Ok(Rig { joints, fps: SAMPLED_FPS, frames, z_up: Some(false), reference_first: false })
}

/// Three.js's older format: `bones` (each its parent, place and turn at rest) and an animation's
/// `hierarchy`, a list of keys for each bone (`time`, `pos`, `rot`).
fn three_legacy(v: &Value) -> Result<Option<Rig>, String> {
    let animation = [v.get("animation"), v.get("animations").and_then(|a| a.get(0)), Some(v)].into_iter().flatten().find(|a| a.get("hierarchy").and_then(Value::as_array).is_some());
    let Some(animation) = animation else { return Ok(None) };
    let hierarchy = animation.get("hierarchy").and_then(Value::as_array).unwrap();
    let n = hierarchy.len();
    if n == 0 || n > bvh::MOST_RIG_JOINTS {
        return Err("the animation's skeleton is empty or too large".into());
    }
    let bones = v.get("bones").and_then(Value::as_array).filter(|b| b.len() == n);
    let triple = |x: Option<&Value>| -> Option<Vec3> {
        let a = numbers(x, 4).ok()?;
        (a.len() == 3).then(|| Vec3::new(a[0], a[1], a[2]))
    };
    let quad = |x: Option<&Value>| -> Option<Quat> {
        let a = numbers(x, 4).ok()?;
        (a.len() == 4).then(|| Quat::from_xyzw(a[0], a[1], a[2], a[3]).normalize()).filter(|q| q.is_finite())
    };
    let mut joints = Vec::with_capacity(n);
    let mut rest = Vec::with_capacity(n);
    let mut keys: Vec<(Vec<(f32, Vec3)>, Vec<(f32, Quat)>)> = Vec::with_capacity(n);
    let mut total = 0;
    for (i, h) in hierarchy.iter().enumerate() {
        let bone = bones.map(|b| &b[i]);
        let parent = bone.and_then(|b| b.get("parent")).or(h.get("parent")).and_then(Value::as_i64).unwrap_or(-1);
        let parent = (parent >= 0).then_some(parent as usize);
        if parent.is_some_and(|p| p >= i) || (i > 0 && parent.is_none()) {
            return Err("the animation's bones are not parents before children, with one root".into());
        }
        let list = h.get("keys").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        total += list.len();
        if total > MOST_NUMBERS / 8 {
            return Err("an animation of more keys than are read".into());
        }
        let mut places = Vec::new();
        let mut turns = Vec::new();
        for key in list {
            let time = key.get("time").and_then(Value::as_f64).unwrap_or(0.0) as f32;
            if let Some(p) = triple(key.get("pos")) {
                places.push((time, p));
            }
            if let Some(q) = quad(key.get("rot")) {
                turns.push((time, q));
            }
        }
        places.sort_by(|a, b| a.0.total_cmp(&b.0));
        turns.sort_by(|a, b| a.0.total_cmp(&b.0));
        let name = bone.and_then(|b| b.get("name")).and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| format!("bone{i}"));
        let offset = bone.and_then(|b| triple(b.get("pos"))).or(places.first().map(|p| p.1)).unwrap_or(Vec3::ZERO);
        let at_rest = bone.and_then(|b| quad(b.get("rotq"))).or(turns.first().map(|t| t.1)).unwrap_or(Quat::IDENTITY);
        joints.push(Joint { name, parent, offset, end: false });
        rest.push(at_rest);
        keys.push((places, turns));
    }
    let length = animation.get("length").and_then(Value::as_f64).map(|l| l as f32).filter(|l| l.is_finite() && *l > 0.0).unwrap_or_else(|| keys.iter().flat_map(|(p, t)| p.iter().map(|k| k.0).chain(t.iter().map(|k| k.0))).fold(0.0, f32::max));
    let frames_n = ((length.clamp(0.0, 3600.0) * SAMPLED_FPS).ceil() as usize + 1).min(bvh::MOST_RIG_FRAMES);
    bvh::fits(n, frames_n)?;
    let frames = (0..frames_n)
        .map(|f| {
            let t = f as f32 / SAMPLED_FPS;
            let root = if keys[0].0.is_empty() { joints[0].offset } else { sample_vec(&keys[0].0, t) };
            let turns = keys.iter().zip(&rest).map(|((_, turns), r)| if turns.is_empty() { *r } else { sample_quat(turns, t) }).collect();
            (root, turns)
        })
        .collect();
    Ok(Some(Rig::rested(joints, &rest, SAMPLED_FPS, frames, None)))
}

// ---------------------------------------------------------------------------------------------
// SMPL

/// SMPL's 22 body joints, by CMU's names (which `bvh` finds a body by), each with its parent.
const SMPL_JOINTS: [(&str, i32); 22] = [
    ("Hips", -1),
    ("LeftUpLeg", 0),
    ("RightUpLeg", 0),
    ("Spine", 0),
    ("LeftLeg", 1),
    ("RightLeg", 2),
    ("Spine1", 3),
    ("LeftFoot", 4),
    ("RightFoot", 5),
    ("Spine2", 6),
    ("LeftToeBase", 7),
    ("RightToeBase", 8),
    ("Neck", 9),
    ("LeftShoulder", 9),
    ("RightShoulder", 9),
    ("Head", 12),
    ("LeftArm", 13),
    ("RightArm", 14),
    ("LeftForeArm", 16),
    ("RightForeArm", 17),
    ("LeftHand", 18),
    ("RightHand", 19),
];

/// Where each SMPL joint is from its parent in SMPL's own T-pose (its neutral body, as hemera's
/// motions have it), +Y up, facing +Z, its left at +X: the root at its height.
const SMPL_OFFSETS: [[f32; 3]; 22] = [
    [-0.0018, 0.97017, 0.02822],
    [0.0695, -0.0914, -0.0043],
    [-0.0677, -0.0905, -0.0043],
    [-0.0025, 0.1089, -0.0267],
    [0.0343, -0.3755, -0.0045],
    [-0.0383, -0.3825, -0.0088],
    [0.0055, 0.1352, 0.0011],
    [-0.0136, -0.398, -0.0437],
    [0.0158, -0.3984, -0.0423],
    [0.0015, 0.0529, 0.0254],
    [0.0264, -0.0558, 0.1193],
    [-0.0254, -0.0482, 0.1233],
    [-0.0028, 0.2139, -0.0334],
    [0.0789, 0.1217, -0.0341],
    [-0.0818, 0.1188, -0.0386],
    [0.005, 0.065, 0.0513],
    [0.1225, 0.0452, -0.019],
    [-0.1137, 0.0473, -0.0085],
    [0.2553, -0.0156, -0.0229],
    [-0.2602, -0.0143, -0.0313],
    [0.2657, 0.0127, -0.0073],
    [-0.2691, 0.0068, -0.0063],
];

/// An SMPL joint's parent, -1 for the root.
pub(crate) fn smpl_parent(j: usize) -> i32 {
    SMPL_JOINTS.get(j).map(|(_, p)| *p).unwrap_or(-1)
}

pub(crate) fn smpl_joints() -> Vec<Joint> {
    SMPL_JOINTS.iter().zip(SMPL_OFFSETS).map(|((name, parent), o)| Joint { name: name.to_string(), parent: (*parent >= 0).then_some(*parent as usize), offset: Vec3::from(o), end: false }).collect()
}

/// A list of frames, each a list of numbers (or one flat list of `width` to a frame).
fn rows(v: Option<&Value>, width_hint: usize) -> Result<Vec<Vec<f32>>, String> {
    let Some(list) = v.and_then(Value::as_array) else { return Ok(Vec::new()) };
    if list.len() > bvh::MOST_RIG_FRAMES * 4 {
        return Err("a motion of more frames than are read".into());
    }
    if list.first().is_some_and(Value::is_array) {
        let mut out = Vec::with_capacity(list.len());
        for row in list {
            // A frame of rows (a frame's joints each a list of three): flattened.
            let flat: Vec<f32> = match row.as_array() {
                Some(r) if r.first().is_some_and(Value::is_array) => r.iter().flat_map(|x| x.as_array().into_iter().flatten()).map(|x| x.as_f64().unwrap_or(0.0) as f32).take(1024).collect(),
                Some(r) => r.iter().take(1024).map(|x| x.as_f64().unwrap_or(0.0) as f32).collect(),
                None => Vec::new(),
            };
            out.push(flat.into_iter().map(|x| if x.is_finite() { x } else { 0.0 }).collect());
        }
        Ok(out)
    } else if width_hint > 0 {
        let flat = numbers(v, MOST_NUMBERS)?;
        Ok(flat.chunks_exact(width_hint).map(<[f32]>::to_vec).collect())
    } else {
        Ok(Vec::new())
    }
}

/// An axis times an angle (radians) as a turn.
pub(crate) fn axis_angle(v: Vec3) -> Quat {
    let angle = v.length();
    if angle < 1e-8 || !angle.is_finite() { Quat::IDENTITY } else { Quat::from_axis_angle(v / angle, angle) }
}

/// SMPL's turns: the body's joints each as an axis times an angle from its T-pose, and where its
/// root is. Z-up captures (AMASS's) are stood up.
fn smpl(v: &Value) -> Result<Option<Rig>, String> {
    let holder = ["smpl", "params", "smpl_params"].iter().find_map(|k| v.get(*k).filter(|x| x.is_object())).unwrap_or(v);
    let get = |keys: &[&str]| keys.iter().find_map(|k| holder.get(*k));
    let poses = get(&["poses", "smpl_poses"]);
    let body = get(&["pose_body", "body_pose"]);
    let orient = get(&["root_orient", "global_orient"]);
    if poses.is_none() && body.is_none() {
        return Ok(None);
    }
    // Each frame's 22 turns: the root's, then the body's 21.
    let frames_turns: Vec<Vec<f32>> = match poses {
        Some(p) => rows(Some(p), 72)?,
        None => {
            let body = rows(body, 63)?;
            let orient = rows(orient, 3)?;
            body.iter().enumerate().map(|(f, b)| orient.get(f).cloned().unwrap_or_else(|| vec![0.0; 3]).into_iter().chain(b.iter().copied()).collect()).collect()
        }
    };
    let trans = rows(get(&["trans", "transl", "smpl_trans"]), 3)?;
    let scaling = holder.get("smpl_scaling").and_then(|s| s.as_array().and_then(|a| a.first()).or(Some(s))).and_then(Value::as_f64).filter(|s| *s > 0.0).unwrap_or(1.0) as f32;
    // AIST++'s (its scaling said) are at 60 frames a second, and do not say so.
    let aist = holder.get("smpl_scaling").is_some();
    let fps = ["mocap_framerate", "mocap_frame_rate", "fps", "framerate", "frame_rate"].iter().find_map(|k| holder.get(*k).or(v.get(*k)).and_then(Value::as_f64)).map(|f| f as f32).filter(|f| *f > 0.0 && f.is_finite()).unwrap_or(if aist { 60.0 } else { 30.0 });
    smpl_rig(&frames_turns, &trans, scaling, fps).map(Some)
}

/// SMPL's turns made a rig: each frame the root's and the body's 21 joints' turns (an axis times
/// an angle, three numbers each; more -- SMPL's hands, SMPL-H's and SMPL-X's fingers -- passed
/// over), where the root is (`trans`, divided by `scaling`), at `fps`. Z-up captures (AMASS's)
/// are stood up.
pub fn smpl_rig(frames_turns: &[Vec<f32>], trans: &[Vec<f32>], scaling: f32, fps: f32) -> Result<Rig, String> {
    if frames_turns.is_empty() || frames_turns.iter().any(|f| f.len() < 66) {
        return Err("SMPL's turns of fewer than the body's 22 joints".into());
    }
    let scaling = if scaling.is_finite() && scaling > 0.0 { scaling } else { 1.0 };
    let fps = if fps.is_finite() && fps > 0.0 { fps.min(1000.0) } else { 30.0 };
    let joints = smpl_joints();
    let mut frames: Vec<(Vec3, Vec<Quat>)> = frames_turns
        .iter()
        .take(bvh::MOST_RIG_FRAMES)
        .enumerate()
        .map(|(f, p)| {
            let turns: Vec<Quat> = (0..22).map(|j| axis_angle(Vec3::new(p[j * 3], p[j * 3 + 1], p[j * 3 + 2]))).collect();
            let t = trans.get(f).filter(|t| t.len() >= 3).map(|t| Vec3::new(t[0], t[1], t[2]) / scaling).unwrap_or(Vec3::ZERO);
            (joints[0].offset + t, turns)
        })
        .collect();
    stand_up(&joints, &mut frames);
    Ok(Rig { joints, fps, frames, z_up: Some(false), reference_first: false })
}

/// A motion captured +Z up (AMASS's), whose root turns the body from a +Y-up T-pose to lie along
/// +Z: stood up, its root's turns and places turned with it. Told by its first frame.
fn stand_up(joints: &[Joint], frames: &mut [(Vec3, Vec<Quat>)]) {
    let Some((_, turns)) = frames.first() else { return };
    // The pelvis to the neck in the first frame.
    let mut world = vec![(Vec3::ZERO, Quat::IDENTITY); joints.len()];
    for (j, joint) in joints.iter().enumerate() {
        world[j] = match joint.parent {
            Some(p) => (world[p].0 + world[p].1 * joint.offset, world[p].1 * turns[j]),
            None => (Vec3::ZERO, turns[j]),
        };
    }
    let Some(neck) = joints.iter().position(|j| j.name == "Neck") else { return };
    let up = world[neck].0 - world[0].0;
    if up.z.abs() > up.y.abs() {
        let fix = if up.z > 0.0 { Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2) } else { Quat::from_rotation_x(std::f32::consts::FRAC_PI_2) };
        for (root, turns) in frames.iter_mut() {
            *root = fix * *root;
            turns[0] = (fix * turns[0]).normalize();
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Joints' places

/// Frames of joints' places in SMPL's order (HumanML3D's, MotionGPT's: 22 of them; 24 and 52 have
/// those first): the turns that bring the T-pose's bones to them.
fn joints_places(v: &Value) -> Result<Option<Rig>, String> {
    let list = if v.is_array() { Some(v) } else { JOINT_KEYS.iter().find_map(|k| v.get(*k).filter(|x| x.is_array())) };
    let Some(list) = list else { return Ok(None) };
    let frames = rows(Some(list), 0)?;
    if frames.is_empty() || !frames.iter().all(|f| [66, 72, 156].contains(&f.len())) {
        return Ok(None);
    }
    let fps = ["fps", "framerate", "frame_rate"].iter().find_map(|k| v.get(*k).and_then(Value::as_f64)).map(|f| f as f32).filter(|f| *f > 0.0 && f.is_finite()).unwrap_or(20.0);
    joints_rig(&frames, fps).map(Some)
}

/// Frames of joints' places in SMPL's order (22 of them, or 24 or 52 with those first; three
/// numbers each, +Y up) made a rig: the turns that bring SMPL's T-pose's bones to them.
pub fn joints_rig(frames: &[Vec<f32>], fps: f32) -> Result<Rig, String> {
    if frames.is_empty() || frames.iter().any(|f| f.len() < 66) {
        return Err("joints' places of fewer than the body's 22 joints".into());
    }
    let fps = if fps.is_finite() && fps > 0.0 { fps.min(1000.0) } else { 20.0 };
    let joints = smpl_joints();
    let mut out = Vec::with_capacity(frames.len().min(bvh::MOST_RIG_FRAMES));
    for f in frames.iter().take(bvh::MOST_RIG_FRAMES) {
        let p: Vec<Vec3> = (0..22).map(|j| Vec3::new(f[j * 3], f[j * 3 + 1], f[j * 3 + 2])).collect();
        let world = smpl_world(&p);
        out.push((p[0], smpl_local(&world)));
    }
    let mut joints = joints;
    joints[0].offset = out[0].0;
    Ok(Rig { joints, fps, frames: out, z_up: Some(false), reference_first: false })
}

/// SMPL's 22 joints' turns in the world from their turns from their parents.
pub(crate) fn smpl_local(world: &[Quat]) -> Vec<Quat> {
    (0..22).map(|j| SMPL_JOINTS[j].1).enumerate().map(|(j, p)| if p >= 0 { (world[p as usize].inverse() * world[j]).normalize() } else { world[j] }).collect()
}

/// The turns in the world of SMPL's 22 joints that bring its T-pose's bones to these places (+Y
/// up): the pelvis by its hips and its spine, the chest by its collars and its neck, every other
/// joint with a child the least turn from its parent's that points its bone at its child; a joint
/// with none (the head, a hand, a toe) turned as its parent.
pub(crate) fn smpl_world(p: &[Vec3]) -> Vec<Quat> {
    let n = 22;
    let mut rest = [Vec3::ZERO; 22];
    for j in 0..n {
        let parent = SMPL_JOINTS[j].1;
        rest[j] = if parent >= 0 { rest[parent as usize] } else { Vec3::ZERO } + Vec3::from(SMPL_OFFSETS[j]);
    }
    // A frame of two directions: the first along `a`, the second towards `b`.
    let frame_of = |a: Vec3, b: Vec3| {
        let e1 = a.normalize_or_zero();
        let e3 = e1.cross(b).normalize_or_zero();
        let e2 = e3.cross(e1);
        Mat3::from_cols(e1, e2, e3)
    };
    let mut world = vec![Quat::IDENTITY; n];
    for j in 0..n {
        let parent = if SMPL_JOINTS[j].1 >= 0 { world[SMPL_JOINTS[j].1 as usize] } else { Quat::IDENTITY };
        world[j] = match j {
            0 => Quat::from_mat3(&(frame_of(p[1] - p[2], p[3] - p[0]) * frame_of(rest[1] - rest[2], rest[3] - rest[0]).transpose())).normalize(),
            9 => Quat::from_mat3(&(frame_of(p[13] - p[14], p[12] - p[9]) * frame_of(rest[13] - rest[14], rest[12] - rest[9]).transpose())).normalize(),
            _ => match SMPL_CHILD[j] {
                Some(c) => {
                    // The parent's turn, then the least turn more that points the bone where it goes.
                    let had = parent * (rest[c] - rest[j]);
                    let goes = p[c] - p[j];
                    if had.length() < 1e-6 || goes.length() < 1e-6 { parent } else { (Quat::from_rotation_arc(had.normalize(), goes.normalize()) * parent).normalize() }
                }
                None => parent,
            },
        };
        if !world[j].is_finite() {
            world[j] = parent;
        }
    }
    world
}

/// The joint each SMPL joint's bone points at, where it has one.
const SMPL_CHILD: [Option<usize>; 22] = [None, Some(4), Some(5), Some(6), Some(7), Some(8), Some(9), Some(10), Some(11), None, None, None, Some(15), Some(16), Some(17), None, Some(18), Some(19), Some(20), Some(21), None, None];

#[cfg(test)]
mod tests;
