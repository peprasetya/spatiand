//! Unity's animation clips (`.anim`), as Unity keeps them in a project saved as text: YAML of
//! curves on a scene's paths, with no skeleton of their own (the owner, 2026-12-17: "Just apply
//! them all"). Two kinds:
//!
//! - **Generic** clips turn and move bones by their paths (`m_RotationCurves`, `m_EulerCurves`,
//!   `m_PositionCurves`, or the same as `m_FloatCurves`/`m_EditorCurves` of `m_LocalRotation.x`
//!   ...). Each path's last name is taken for the bone (`mixamorig:Hips/mixamorig:Spine` is
//!   `mixamorig:Spine`), and the bones found as a person's by their names, as a Three.js clip's
//!   are. Where every bone has its place as well as its turn (a clip taken from a model's file
//!   has), the clip's skeleton is built from those places and each frame's pose in the world taken
//!   from it -- right whatever the bones' own turns at rest; else the bones are taken to stand
//!   unturned at rest, as a BVH's do.
//! - **Humanoid** clips are Unity's muscles: a number from -1 to 1 for each way a part of the body
//!   bends ("Spine Front-Back", "Left Upper Leg In-Out", "Left Forearm Stretch" ...) and where the
//!   body is and how it is turned (`RootT`, `RootQ`). What a muscle's number is in degrees is set
//!   per avatar in Unity, and its axes by Unity's humanoid rig; this reads them with **Unity's
//!   default ranges** (`HumanTrait.GetMuscleDefaultMin/Max`) about axes of the body taken as
//!   Unity documents its muscles -- from the pose all muscles at 0 make, arms forward and down,
//!   elbows and knees bent -- so a humanoid clip plays **approximately**: its moves are right, its
//!   angles as near as an avatar with the default ranges would have them. Fingers, eyes and the
//!   jaw are passed over, as for every motion here.
//!
//! A clip saved by Unity in binary (a project not set to "Force Text") is refused with a word on
//! how to save it as text. Its curves are Hermite curves, sampled at 30 frames a second; Unity's
//! frame (+X right, left-handed) is made a right-handed one.
//!
//! The YAML read is the part of YAML Unity writes: block maps and lists, flow maps and lists,
//! plain and quoted scalars; bounded in depth, and in size by the file's.

use glam::{EulerRot, Quat, Vec3};

use crate::bvh::{self, Joint, Rig};
use crate::motions::{self, Part, ThreeTrack, SAMPLED_FPS};

// ---------------------------------------------------------------------------------------------
// YAML, as Unity writes it

/// A YAML value.
#[derive(Clone, Debug, PartialEq)]
pub enum Y {
    Map(Vec<(String, Y)>),
    List(Vec<Y>),
    Text(String),
}

impl Y {
    pub fn get(&self, key: &str) -> Option<&Y> {
        match self {
            Y::Map(m) => m.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn text(&self) -> Option<&str> {
        match self {
            Y::Text(t) => Some(t),
            _ => None,
        }
    }
    pub fn number(&self) -> Option<f32> {
        let t = self.text()?.trim();
        match t {
            "Infinity" | "inf" | ".inf" => Some(f32::INFINITY),
            "-Infinity" | "-inf" | "-.inf" => Some(f32::NEG_INFINITY),
            _ => t.parse::<f32>().ok().filter(|v| !v.is_nan()),
        }
    }
    pub fn list(&self) -> &[Y] {
        match self {
            Y::List(l) => l,
            _ => &[],
        }
    }
}

const MOST_DEPTH: usize = 64;

/// One line: its indent, and its text.
struct Line<'a> {
    indent: usize,
    text: &'a str,
}

/// A document of Unity's YAML: what follows its `--- !u!...` line, as one map.
pub fn parse(text: &str) -> Result<Y, String> {
    let lines: Vec<Line> = text
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#') && !l.starts_with('%') && !l.starts_with("---"))
        .map(|l| Line { indent: l.len() - l.trim_start_matches(' ').len(), text: l.trim() })
        .collect();
    let mut at = 0;
    block(&lines, &mut at, lines.first().map(|l| l.indent).unwrap_or(0), 0)
}

/// The block of lines from `at` that are indented `indent`: a map or a list.
fn block(lines: &[Line], at: &mut usize, indent: usize, depth: usize) -> Result<Y, String> {
    if depth > MOST_DEPTH {
        return Err("its YAML is nested deeper than is read".into());
    }
    let Some(first) = lines.get(*at) else { return Ok(Y::Map(Vec::new())) };
    if first.text.starts_with("- ") || first.text == "-" {
        let mut items = Vec::new();
        while let Some(line) = lines.get(*at) {
            if line.indent != indent || !(line.text.starts_with("- ") || line.text == "-") {
                break;
            }
            // An item: its first line after the dash, as if indented to it, then its own lines.
            let rest = line.text[1..].trim_start();
            let inner = indent + (line.text.len() - rest.len());
            if rest.is_empty() {
                *at += 1;
                items.push(if lines.get(*at).is_some_and(|l| l.indent > indent) { block(lines, at, lines[*at].indent, depth + 1)? } else { Y::Text(String::new()) });
            } else if key_of(rest).is_some() {
                items.push(map_from(lines, at, inner, Some(rest), depth + 1)?);
            } else {
                *at += 1;
                items.push(scalar_or_flow(rest, depth)?);
            }
        }
        return Ok(Y::List(items));
    }
    map_from(lines, at, indent, None, depth)
}

/// The key of `key: value`, and the value's text.
fn key_of(text: &str) -> Option<(&str, &str)> {
    if text.starts_with('{') || text.starts_with('[') || text.starts_with('"') || text.starts_with('\'') {
        return None;
    }
    let colon = text.find(": ").or_else(|| text.ends_with(':').then(|| text.len() - 1))?;
    Some((text[..colon].trim(), text[colon + 1..].trim()))
}

/// A map of the lines at `indent` from `at`; `first`, a first line already taken (a list item's).
fn map_from(lines: &[Line], at: &mut usize, indent: usize, first: Option<&str>, depth: usize) -> Result<Y, String> {
    let mut out = Vec::new();
    let mut pending = first;
    loop {
        let text = match pending.take() {
            Some(t) => t,
            None => match lines.get(*at) {
                Some(l) if l.indent == indent && !l.text.starts_with("- ") && l.text != "-" => l.text,
                _ => break,
            },
        };
        *at += 1;
        let Some((key, value)) = key_of(text) else {
            // A plain scalar's next line, at the map's indent: not Unity's; passed over.
            continue;
        };
        let value = if value.is_empty() {
            // Its value on the lines after: deeper, or a list at the same indent.
            match lines.get(*at) {
                Some(l) if l.indent > indent || (l.indent == indent && (l.text.starts_with("- ") || l.text == "-")) => block(lines, at, l.indent, depth + 1)?,
                _ => Y::Text(String::new()),
            }
        } else {
            // A long scalar goes on over lines indented more, with no key of their own.
            let mut joined = value.to_string();
            while let Some(l) = lines.get(*at) {
                if l.indent > indent && !value.starts_with('{') && !value.starts_with('[') && key_of(l.text).is_none() && !l.text.starts_with("- ") {
                    joined.push(' ');
                    joined.push_str(l.text);
                    *at += 1;
                } else {
                    break;
                }
            }
            if (joined.starts_with('{') && !joined.ends_with('}')) || (joined.starts_with('[') && !joined.ends_with(']')) {
                // A flow value over several lines.
                while let Some(l) = lines.get(*at) {
                    joined.push(' ');
                    joined.push_str(l.text);
                    *at += 1;
                    if joined.ends_with('}') || joined.ends_with(']') || joined.len() > 1 << 16 {
                        break;
                    }
                }
            }
            scalar_or_flow(&joined, depth)?
        };
        out.push((key.to_string(), value));
    }
    Ok(Y::Map(out))
}

fn scalar_or_flow(text: &str, depth: usize) -> Result<Y, String> {
    let text = text.trim();
    if text.starts_with('{') || text.starts_with('[') {
        let mut chars = text.char_indices().peekable();
        return flow(text, &mut chars, depth);
    }
    Ok(Y::Text(unquote(text)))
}

fn unquote(t: &str) -> String {
    let t = t.trim();
    if t.len() >= 2 && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\''))) {
        let inner = &t[1..t.len() - 1];
        return if t.starts_with('\'') { inner.replace("''", "'") } else { inner.replace("\\\"", "\"").replace("\\\\", "\\") };
    }
    t.to_string()
}

/// A flow map or list: `{x: 0, y: 1}`, `[]`, `{fileID: 0}`.
fn flow(text: &str, chars: &mut std::iter::Peekable<std::str::CharIndices>, depth: usize) -> Result<Y, String> {
    if depth > MOST_DEPTH {
        return Err("its YAML is nested deeper than is read".into());
    }
    let skip = |chars: &mut std::iter::Peekable<std::str::CharIndices>| {
        while chars.peek().is_some_and(|(_, c)| c.is_whitespace()) {
            chars.next();
        }
    };
    skip(chars);
    let Some((_, open)) = chars.next() else { return Ok(Y::Text(String::new())) };
    let close = if open == '{' { '}' } else { ']' };
    let mut map = Vec::new();
    let mut list = Vec::new();
    loop {
        skip(chars);
        match chars.peek() {
            None => break,
            Some((_, c)) if *c == close => {
                chars.next();
                break;
            }
            Some((_, ',')) => {
                chars.next();
                continue;
            }
            _ => {}
        }
        // An item: a nested flow, or text up to `,` or the close (a map's split at its `:`).
        let value = if chars.peek().is_some_and(|(_, c)| *c == '{' || *c == '[') {
            flow(text, chars, depth + 1)?
        } else {
            let start = chars.peek().map(|(i, _)| *i).unwrap_or(text.len());
            let mut end = start;
            while let Some((i, c)) = chars.peek().copied() {
                if c == ',' || c == close || (open == '{' && c == ':' && text[i + 1..].starts_with(' ')) {
                    break;
                }
                end = i + c.len_utf8();
                chars.next();
            }
            let piece = &text[start..end];
            if open == '{' && chars.peek().is_some_and(|(_, c)| *c == ':') {
                chars.next();
                skip(chars);
                let v = if chars.peek().is_some_and(|(_, c)| *c == '{' || *c == '[') {
                    flow(text, chars, depth + 1)?
                } else {
                    let s = chars.peek().map(|(i, _)| *i).unwrap_or(text.len());
                    let mut e = s;
                    while let Some((i, c)) = chars.peek().copied() {
                        if c == ',' || c == close {
                            break;
                        }
                        e = i + c.len_utf8();
                        chars.next();
                    }
                    Y::Text(unquote(&text[s..e]))
                };
                map.push((piece.trim().to_string(), v));
                continue;
            }
            Y::Text(unquote(piece))
        };
        if open == '{' {
            map.push((String::new(), value));
        } else {
            list.push(value);
        }
    }
    Ok(if open == '{' { Y::Map(map) } else { Y::List(list) })
}

// ---------------------------------------------------------------------------------------------
// Curves

/// One key of a curve: when, its value (up to four numbers), and its slopes in and out.
#[derive(Clone, Debug)]
struct Key {
    time: f32,
    value: [f32; 4],
    slope_in: [f32; 4],
    slope_out: [f32; 4],
}

/// A curve of up to four numbers: Hermite between its keys, held past its ends; an infinite
/// slope is a step.
#[derive(Clone, Debug, Default)]
struct Curve {
    keys: Vec<Key>,
}

impl Curve {
    fn at(&self, t: f32, width: usize) -> [f32; 4] {
        let keys = &self.keys;
        match keys.len() {
            0 => [0.0, 0.0, 0.0, 1.0],
            1 => keys[0].value,
            _ => {
                let k = keys.partition_point(|key| key.time <= t);
                if k == 0 {
                    return keys[0].value;
                }
                if k >= keys.len() {
                    return keys[keys.len() - 1].value;
                }
                let (a, b) = (&keys[k - 1], &keys[k]);
                let dt = b.time - a.time;
                if dt <= 0.0 {
                    return b.value;
                }
                let u = ((t - a.time) / dt).clamp(0.0, 1.0);
                let (u2, u3) = (u * u, u * u * u);
                let (h00, h10, h01, h11) = (2.0 * u3 - 3.0 * u2 + 1.0, u3 - 2.0 * u2 + u, -2.0 * u3 + 3.0 * u2, u3 - u2);
                let mut out = [0.0, 0.0, 0.0, 1.0];
                for i in 0..width {
                    let (m0, m1) = (a.slope_out[i], b.slope_in[i]);
                    out[i] = if !m0.is_finite() || !m1.is_finite() { a.value[i] } else { h00 * a.value[i] + h10 * dt * m0 + h01 * b.value[i] + h11 * dt * m1 };
                }
                out
            }
        }
    }

    fn end(&self) -> f32 {
        self.keys.last().map(|k| k.time).unwrap_or(0.0)
    }
}

/// Up to four numbers of a key's value or slope: `{x: .., y: .., z: .., w: ..}` or one number.
fn four(y: Option<&Y>) -> [f32; 4] {
    let mut out = [0.0, 0.0, 0.0, 0.0];
    match y {
        Some(Y::Map(m)) => {
            for (k, v) in m {
                let i = match k.as_str() {
                    "x" => 0,
                    "y" => 1,
                    "z" => 2,
                    "w" => 3,
                    _ => continue,
                };
                out[i] = v.number().unwrap_or(0.0);
            }
        }
        Some(y) => out[0] = y.number().unwrap_or(0.0),
        None => {}
    }
    out
}

/// The most keys read, all curves together.
const MOST_KEYS: usize = 4 << 20;

/// A curve as Unity writes it (`curve: {m_Curve: [...]}`); `count` keeps the keys read so far.
fn curve_of(entry: &Y, count: &mut usize) -> Result<Curve, String> {
    let keys = entry.get("curve").and_then(|c| c.get("m_Curve")).map(Y::list).unwrap_or_default();
    *count += keys.len();
    if *count > MOST_KEYS {
        return Err("a clip of more keys than are read".into());
    }
    let mut out: Vec<Key> = keys
        .iter()
        .filter_map(|k| {
            let time = k.get("time")?.number().filter(|t| t.is_finite())?;
            Some(Key { time, value: four(k.get("value")), slope_in: four(k.get("inSlope")), slope_out: four(k.get("outSlope")) })
        })
        .collect();
    out.sort_by(|a, b| a.time.total_cmp(&b.time));
    Ok(Curve { keys: out })
}

/// Unity's frame (+X right, +Y up, +Z ahead; left-handed) as the rig's (right-handed, its left
/// at +X): X turned the other way.
fn from_unity(v: Vec3) -> Vec3 {
    Vec3::new(-v.x, v.y, v.z)
}

fn quat_from_unity(q: Quat) -> Quat {
    Quat::from_xyzw(q.x, -q.y, -q.z, q.w)
}

/// A turn given as Euler angles (degrees) in Unity's order (`m_RotationOrder`: 0 XYZ ... 4 ZXY,
/// the default, 5 ZYX -- the order they are applied in).
fn euler(v: [f32; 4], order: i32) -> Quat {
    let (x, y, z) = (v[0].to_radians(), v[1].to_radians(), v[2].to_radians());
    let (qx, qy, qz) = (Quat::from_rotation_x(x), Quat::from_rotation_y(y), Quat::from_rotation_z(z));
    match order {
        0 => qz * qy * qx,
        1 => qy * qz * qx,
        2 => qx * qz * qy,
        3 => qz * qx * qy,
        5 => qx * qy * qz,
        _ => qy * qx * qz,
    }
}

// ---------------------------------------------------------------------------------------------
// The clip

/// What a `.anim` of Unity's is, by its first bytes: YAML (text), binary, or neither.
pub fn is_yaml(head: &[u8]) -> bool {
    head.iter().skip_while(|b| b.is_ascii_whitespace() || **b == 0xef || **b == 0xbb || **b == 0xbf).take(5).eq(b"%YAML".iter())
}

/// Whether the first bytes are a Unity asset saved in binary: its serialized file's header (sizes
/// big-endian, a format version Unity uses) and the version of Unity that wrote it.
pub fn is_binary(head: &[u8]) -> bool {
    let be = |at: usize| head.get(at..at + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
    let format = be(8).unwrap_or(0);
    let version_text = head.windows(5).take(256).any(|w| w[0].is_ascii_digit() && w[1].is_ascii_digit() && w[2].is_ascii_digit() && w[3].is_ascii_digit() && w[4] == b'.');
    (5..=40).contains(&format) && version_text
}

/// Whether a Unity clip's text (its start, and its end) moves a body: rotation curves of its
/// own, or a humanoid's muscles.
pub fn moves_a_body(head: &[u8], tail: &[u8]) -> bool {
    let has = |needle: &str| motions::contains(head, needle) || motions::contains(tail, needle);
    let rotations = |key: &str| {
        let text = String::from_utf8_lossy(head);
        text.find(&format!("{key}:")).is_some_and(|k| !text[k + key.len() + 1..].trim_start_matches([' ', '\r']).starts_with("[]"))
    };
    rotations("m_RotationCurves") || rotations("m_EulerCurves") || has("attribute: RootQ") || has("Front-Back") || has("In-Out") || has("Stretch") || has("m_LocalRotation")
}

/// A Unity clip's text made a rig, and whether it is a humanoid's (played approximately).
pub fn read(bytes: &[u8]) -> Result<(Rig, bool, bool), String> {
    if !is_yaml(bytes) {
        return Err(if is_binary(bytes) {
            "it is Unity's animation saved in binary, which is not read: in Unity, set Project Settings, Editor, Asset Serialization to Force Text and open it again".into()
        } else {
            "it is not an animation that is known here".into()
        });
    }
    let text = String::from_utf8_lossy(bytes);
    // The clip's own document, of those the file has.
    let docs: Vec<&str> = text.split("\n--- ").collect();
    let doc = docs.iter().find(|d| d.lines().any(|l| l.trim_end() == "AnimationClip:")).ok_or("it is Unity's, but no animation clip")?;
    let y = parse(doc)?;
    let clip = y.get("AnimationClip").ok_or("it is Unity's, but no animation clip")?;
    if clip.get("m_Compressed").and_then(Y::number) == Some(1.0) {
        return Err("it is Unity's clip packed (compressed), which is not read".into());
    }
    let looping = clip.get("m_AnimationClipSettings").and_then(|s| s.get("m_LoopTime")).and_then(Y::number) == Some(1.0);
    let mut count = 0;
    // Float curves: Unity's own (`m_FloatCurves`) and the editor's copy (`m_EditorCurves`).
    let mut floats: Vec<(String, String, Curve)> = Vec::new();
    for list in ["m_FloatCurves", "m_EditorCurves"] {
        for c in clip.get(list).map(Y::list).unwrap_or_default() {
            let attribute = c.get("attribute").and_then(Y::text).unwrap_or_default().to_string();
            let path = c.get("path").and_then(Y::text).unwrap_or_default().to_string();
            if floats.iter().any(|(a, p, _)| *a == attribute && *p == path) {
                continue;
            }
            floats.push((attribute, path, curve_of(c, &mut count)?));
        }
    }
    let humanoid = floats.iter().any(|(a, _, _)| MUSCLES.iter().any(|m| m.0 == a) || a.starts_with("RootQ."));
    if humanoid {
        return Ok((humanoid_rig(&floats)?, looping, true));
    }
    Ok((generic_rig(clip, &floats, &mut count)?, looping, false))
}

/// A clip's length: its last key's time.
fn length_of(curves: &[&Curve]) -> f32 {
    curves.iter().map(|c| c.end()).fold(0.0, f32::max).clamp(0.0, 3600.0)
}

fn frames_for(length: f32) -> usize {
    ((length * SAMPLED_FPS).ceil() as usize + 1).min(bvh::MOST_RIG_FRAMES)
}

/// A path's bone: its last name.
fn bone_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// A Generic clip: its bones' turns and places, by their paths.
fn generic_rig(clip: &Y, floats: &[(String, String, Curve)], count: &mut usize) -> Result<Rig, String> {
    // Each path's turn and place: as quaternions, as Euler angles, or as float curves of each.
    #[derive(Default)]
    struct Bone {
        path: String,
        turn: Option<Curve>,
        euler: Option<(Curve, i32)>,
        place: Option<Curve>,
        parts: [Option<Curve>; 4],
        place_parts: [Option<Curve>; 3],
        euler_parts: [Option<Curve>; 3],
    }
    let mut bones: Vec<Bone> = Vec::new();
    let bone = |bones: &mut Vec<Bone>, path: &str| -> usize {
        if let Some(i) = bones.iter().position(|b| b.path == path) {
            return i;
        }
        bones.push(Bone { path: path.to_string(), ..Default::default() });
        bones.len() - 1
    };
    for (list, what) in [("m_RotationCurves", 0), ("m_EulerCurves", 1), ("m_PositionCurves", 2)] {
        for c in clip.get(list).map(Y::list).unwrap_or_default() {
            let path = c.get("path").and_then(Y::text).unwrap_or_default();
            let curve = curve_of(c, count)?;
            let i = bone(&mut bones, path);
            match what {
                0 => bones[i].turn = Some(curve),
                1 => bones[i].euler = Some((curve, c.get("curve").and_then(|c| c.get("m_RotationOrder")).and_then(Y::number).unwrap_or(4.0) as i32)),
                _ => bones[i].place = Some(curve),
            }
        }
    }
    for (attribute, path, curve) in floats {
        let (what, axis) = match attribute.rsplit_once('.') {
            Some((w, a)) => (w, a),
            None => continue,
        };
        let k = match axis {
            "x" => 0,
            "y" => 1,
            "z" => 2,
            "w" => 3,
            _ => continue,
        };
        let i = bone(&mut bones, path);
        match what {
            "m_LocalRotation" => bones[i].parts[k] = Some(curve.clone()),
            "m_LocalPosition" if k < 3 => bones[i].place_parts[k] = Some(curve.clone()),
            "localEulerAnglesRaw" | "localEulerAngles" | "localEulerAnglesBaked" if k < 3 => bones[i].euler_parts[k] = Some(curve.clone()),
            _ => {}
        }
    }
    let all: Vec<&Curve> = bones.iter().flat_map(|b| b.turn.iter().chain(b.euler.as_ref().map(|e| &e.0)).chain(b.place.iter()).chain(b.parts.iter().flatten()).chain(b.place_parts.iter().flatten()).chain(b.euler_parts.iter().flatten())).collect();
    let frames_n = frames_for(length_of(&all));
    bvh::fits(bones.len(), frames_n)?;
    let times: Vec<f32> = (0..frames_n).map(|f| f as f32 / SAMPLED_FPS).collect();
    // Each bone sampled: its turn and its place at every frame, in the rig's frame.
    let turn_at = |b: &Bone, t: f32| -> Option<Quat> {
        let q = if let Some(c) = &b.turn {
            let v = c.at(t, 4);
            Quat::from_array(v)
        } else if let Some((c, order)) = &b.euler {
            euler(c.at(t, 3), *order)
        } else if b.parts.iter().all(Option::is_some) {
            Quat::from_array(std::array::from_fn(|i| b.parts[i].as_ref().unwrap().at(t, 1)[0]))
        } else if b.euler_parts.iter().all(Option::is_some) {
            euler(std::array::from_fn(|i| if i < 3 { b.euler_parts[i].as_ref().unwrap().at(t, 1)[0] } else { 0.0 }), 4)
        } else {
            return None;
        };
        let q = q.normalize();
        q.is_finite().then(|| quat_from_unity(q))
    };
    let place_at = |b: &Bone, t: f32| -> Option<Vec3> {
        let v = if let Some(c) = &b.place {
            let v = c.at(t, 3);
            Vec3::new(v[0], v[1], v[2])
        } else if b.place_parts.iter().all(Option::is_some) {
            Vec3::from_array(std::array::from_fn(|i| b.place_parts[i].as_ref().unwrap().at(t, 1)[0]))
        } else {
            return None;
        };
        v.is_finite().then(|| from_unity(v))
    };
    let turned: Vec<&Bone> = bones.iter().filter(|b| turn_at(b, 0.0).is_some()).collect();
    if turned.is_empty() {
        return Err("the clip turns no bones: it does not move a body".into());
    }
    // Every bone with a place too: the skeleton from the clip's own places.
    let mut paths: Vec<&str> = turned.iter().map(|b| b.path.as_str()).collect();
    paths.sort_by_key(|p| p.matches('/').count());
    let parent_of = |path: &str| -> Option<usize> {
        let mut p = path;
        while let Some((up, _)) = p.rsplit_once('/') {
            if let Some(i) = paths.iter().position(|q| *q == up) {
                return Some(i);
            }
            p = up;
        }
        // Under the clip's own root (the path ""), when it moves that too.
        paths.iter().position(|q| q.is_empty()).filter(|_| !path.is_empty())
    };
    let placed = turned.iter().all(|b| place_at(b, 0.0).is_some());
    let one_root = paths.iter().skip(1).all(|p| parent_of(p).is_some());
    if placed && one_root {
        let by_path = |p: &str| turned.iter().find(|b| b.path == p).copied().unwrap();
        let names: Vec<String> = paths.iter().map(|p| bone_of(p).to_string()).collect();
        let parents: Vec<Option<usize>> = paths.iter().map(|p| parent_of(p)).collect();
        let in_order: Vec<&Bone> = paths.iter().map(|p| by_path(p)).collect();
        let frames: Vec<Vec<(Vec3, Quat)>> = times.iter().map(|t| in_order.iter().map(|b| (place_at(b, *t).unwrap_or(Vec3::ZERO), turn_at(b, *t).unwrap_or(Quat::IDENTITY))).collect()).collect();
        return rig_from_poses(&names, &parents, &frames, SAMPLED_FPS);
    }
    // Else as a Three.js clip on names alone: the bones taken to stand unturned at rest.
    let mut tracks = Vec::new();
    for b in &bones {
        let name = bone_of(&b.path).to_string();
        if turn_at(b, 0.0).is_some() {
            let values = times.iter().flat_map(|t| turn_at(b, *t).unwrap_or(Quat::IDENTITY).to_array()).collect();
            tracks.push(ThreeTrack { bone: name.clone(), turn: true, step: false, times: times.clone(), values });
        }
        if place_at(b, 0.0).is_some() {
            let values = times.iter().flat_map(|t| place_at(b, *t).unwrap_or(Vec3::ZERO).to_array()).collect();
            tracks.push(ThreeTrack { bone: name, turn: false, step: false, times: times.clone(), values });
        }
    }
    motions::three_by_names(&tracks, frames_n)
}

/// A skeleton's own poses -- each frame every bone's place and turn from its parent's, as a
/// clip has them, the bones turned at rest however its model had them -- laid on SMPL's 22 joints
/// by the bones' names. The first frame's pose is found from where the joints are (as joints'
/// places are, `motions::smpl_world`); every later frame turns each joint from there as the clip
/// turns its bone from its first frame, in the world: right whatever the bones' turns at rest,
/// and each bone's own twist kept.
pub fn rig_from_poses(names: &[String], parents: &[Option<usize>], frames: &[Vec<(Vec3, Quat)>], fps: f32) -> Result<Rig, String> {
    let n = names.len();
    if n == 0 || n > bvh::MOST_RIG_JOINTS || frames.is_empty() || parents.len() != n || parents.iter().enumerate().any(|(i, p)| p.is_some_and(|p| p >= i)) {
        return Err("the clip's skeleton does not add up".into());
    }
    let world: Vec<Vec<(Vec3, Quat)>> = frames
        .iter()
        .take(bvh::MOST_RIG_FRAMES)
        .map(|frame| {
            let mut w = vec![(Vec3::ZERO, Quat::IDENTITY); n];
            for i in 0..n {
                let (t, r) = frame.get(i).copied().unwrap_or((Vec3::ZERO, Quat::IDENTITY));
                w[i] = match parents[i] {
                    Some(p) => (w[p].0 + w[p].1 * t, (w[p].1 * r).normalize()),
                    None => (t, r),
                };
            }
            w
        })
        .collect();
    rig_from_world(names, &world, fps)
}

/// Bones' places and turns in the world, frame by frame, laid on SMPL's 22 joints by their names
/// (as [`rig_from_poses`] says).
pub fn rig_from_world(names: &[String], frames: &[Vec<(Vec3, Quat)>], fps: f32) -> Result<Rig, String> {
    let n = names.len();
    if n == 0 || frames.is_empty() || frames.iter().any(|f| f.len() != n) {
        return Err("the clip's skeleton does not add up".into());
    }
    // Which of the clip's bones is which of SMPL's joints.
    let mut found: [Option<usize>; 22] = [None; 22];
    let mut spine: Vec<(u32, usize)> = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let Some((side, part, k)) = motions::part_of(name) else { continue };
        let lr = |left: usize, right: usize| if side > 0 { left } else { right };
        let j = match part {
            Part::Hips => 0,
            Part::Spine => {
                spine.push((k, i));
                continue;
            }
            Part::Neck => 12,
            Part::Head => 15,
            Part::Collar => lr(13, 14),
            Part::UpperArm => lr(16, 17),
            Part::Forearm => lr(18, 19),
            Part::Hand => lr(20, 21),
            Part::Thigh => lr(1, 2),
            Part::Shin => lr(4, 5),
            Part::Foot => lr(7, 8),
            Part::Toe => lr(10, 11),
        };
        if found[j].is_none() {
            found[j] = Some(i);
        }
    }
    spine.sort();
    match spine.len() {
        0 => {}
        1 => found[3] = Some(spine[0].1),
        2 => (found[3], found[9]) = (Some(spine[0].1), Some(spine[1].1)),
        k => (found[3], found[6], found[9]) = (Some(spine[0].1), Some(spine[k / 2].1), Some(spine[k - 1].1)),
    }
    for need in [0, 1, 2, 4, 5, 7, 8, 16, 17, 18, 19] {
        if found[need].is_none() {
            return Err("the clip's bones are not all of a person's limbs (by their names)".into());
        }
    }
    // Each frame's bones in the world, stood up (a clip of a model whose root lies it along +Z).
    let raw_world = |frame: &[(Vec3, Quat)]| frame.to_vec();
    let up_fix = {
        let w = raw_world(&frames[0]);
        let (hips, neck) = (found[0].map(|i| w[i].0), found[12].or(found[15]).map(|i| w[i].0));
        match (hips, neck) {
            (Some(h), Some(n)) => {
                let up = n - h;
                let axis = if up.x.abs() >= up.y.abs() && up.x.abs() >= up.z.abs() { Vec3::X * up.x.signum() } else if up.y.abs() >= up.z.abs() { Vec3::Y * up.y.signum() } else { Vec3::Z * up.z.signum() };
                Quat::from_rotation_arc(axis, Vec3::Y)
            }
            _ => Quat::IDENTITY,
        }
    };
    let world = |frame: &[(Vec3, Quat)]| raw_world(frame).into_iter().map(|(p, r)| (up_fix * p, (up_fix * r).normalize())).collect::<Vec<_>>();
    // A joint the clip has not: where its parent's is (or between its neighbours, for the spine).
    let place = |w: &[(Vec3, Quat)], j: usize| -> (Vec3, Quat) {
        let mut k = j;
        loop {
            if let Some(i) = found[k] {
                return w[i];
            }
            let p = motions::smpl_parent(k);
            if p < 0 {
                return (Vec3::ZERO, Quat::IDENTITY);
            }
            k = p as usize;
        }
    };
    let first = world(&frames[0]);
    let mut p0: Vec<Vec3> = (0..22).map(|j| place(&first, j).0).collect();
    // The spine's middle and the collars where the clip has none: between, as SMPL has them.
    let lerp = |a: Vec3, b: Vec3, k: f32| a + (b - a) * k;
    if found[3].is_none() {
        p0[3] = lerp(p0[0], p0[12], 0.25);
    }
    if found[6].is_none() {
        p0[6] = lerp(p0[3], p0[12], 0.45);
    }
    if found[9].is_none() {
        p0[9] = lerp(p0[6], p0[12], 0.5);
    }
    for (c, a) in [(13, 16), (14, 17)] {
        if found[c].is_none() {
            p0[c] = lerp(p0[9], p0[a], 0.5);
        }
    }
    if found[12].is_none() || found[15].is_none() {
        return Err("the clip's bones have no neck or head (by their names)".into());
    }
    let template0 = motions::smpl_world(&p0);
    // The clip's size against SMPL's: its legs.
    let leg = (p0[1] - p0[4]).length() + (p0[4] - p0[7]).length();
    let scale = if leg > 1e-4 { 0.78 / leg } else { 1.0 };
    let w0: Vec<Quat> = (0..22).map(|j| place(&first, j).1).collect();
    let mut out = Vec::with_capacity(frames.len().min(bvh::MOST_RIG_FRAMES));
    for frame in frames.iter().take(bvh::MOST_RIG_FRAMES) {
        let w = world(frame);
        let wt: Vec<Quat> = (0..22).map(|j| ((place(&w, j).1 * w0[j].inverse()) * template0[j]).normalize()).collect();
        out.push((place(&w, 0).0 * scale, motions::smpl_local(&wt)));
    }
    let mut joints: Vec<Joint> = motions::smpl_joints();
    joints[0].offset = out[0].0;
    Ok(Rig { joints, fps, frames: out, z_up: Some(false), reference_first: false })
}

// ---------------------------------------------------------------------------------------------
// Humanoid clips: Unity's muscles

/// Unity's humanoid muscles read here: each by its name, the SMPL joint it turns, the axis it
/// turns about in a T-pose (the rig's frame: +X the body's left, +Y up, +Z ahead; for a part on
/// the right, its mirror), the sign that makes the muscle's positive way, Unity's default range
/// (degrees, at -1 and at 1), and the angle of the pose all muscles at 0 make, from the T-pose.
/// The axes and signs follow Unity's names: a muscle's first word is its -1 way ("Down-Up": down
/// at -1).
const MUSCLES: &[(&str, usize, u8, f32, f32, f32, f32)] = &[
    // (name, joint, axis 0=X 1=Y 2=Z, sign, min, max, at zero)
    ("Spine Front-Back", 3, 0, -1.0, -40.0, 40.0, 0.0),
    ("Spine Left-Right", 3, 2, 1.0, -40.0, 40.0, 0.0),
    ("Spine Twist Left-Right", 3, 1, -1.0, -40.0, 40.0, 0.0),
    ("Chest Front-Back", 6, 0, -1.0, -40.0, 40.0, 0.0),
    ("Chest Left-Right", 6, 2, 1.0, -40.0, 40.0, 0.0),
    ("Chest Twist Left-Right", 6, 1, -1.0, -40.0, 40.0, 0.0),
    ("UpperChest Front-Back", 9, 0, -1.0, -20.0, 20.0, 0.0),
    ("UpperChest Left-Right", 9, 2, 1.0, -20.0, 20.0, 0.0),
    ("UpperChest Twist Left-Right", 9, 1, -1.0, -20.0, 20.0, 0.0),
    ("Neck Nod Down-Up", 12, 0, -1.0, -40.0, 40.0, 0.0),
    ("Neck Tilt Left-Right", 12, 2, 1.0, -40.0, 40.0, 0.0),
    ("Neck Turn Left-Right", 12, 1, -1.0, -40.0, 40.0, 0.0),
    ("Head Nod Down-Up", 15, 0, -1.0, -40.0, 40.0, 0.0),
    ("Head Tilt Left-Right", 15, 2, 1.0, -40.0, 40.0, 0.0),
    ("Head Turn Left-Right", 15, 1, -1.0, -40.0, 40.0, 0.0),
    ("Left Upper Leg Front-Back", 1, 0, 1.0, -90.0, 50.0, -30.0),
    ("Left Upper Leg In-Out", 1, 2, 1.0, -60.0, 60.0, 0.0),
    ("Left Upper Leg Twist In-Out", 1, 1, 1.0, -60.0, 60.0, 0.0),
    ("Left Lower Leg Stretch", 4, 0, -1.0, -80.0, 80.0, 80.0),
    ("Left Lower Leg Twist In-Out", 4, 1, 1.0, -90.0, 90.0, 0.0),
    ("Left Foot Up-Down", 7, 0, 1.0, -50.0, 50.0, 0.0),
    ("Left Foot Twist In-Out", 7, 1, 1.0, -30.0, 30.0, 0.0),
    ("Left Toes Up-Down", 10, 0, 1.0, -50.0, 50.0, 0.0),
    ("Right Upper Leg Front-Back", 2, 0, 1.0, -90.0, 50.0, -30.0),
    ("Right Upper Leg In-Out", 2, 2, 1.0, -60.0, 60.0, 0.0),
    ("Right Upper Leg Twist In-Out", 2, 1, 1.0, -60.0, 60.0, 0.0),
    ("Right Lower Leg Stretch", 5, 0, -1.0, -80.0, 80.0, 80.0),
    ("Right Lower Leg Twist In-Out", 5, 1, 1.0, -90.0, 90.0, 0.0),
    ("Right Foot Up-Down", 8, 0, 1.0, -50.0, 50.0, 0.0),
    ("Right Foot Twist In-Out", 8, 1, 1.0, -30.0, 30.0, 0.0),
    ("Right Toes Up-Down", 11, 0, 1.0, -50.0, 50.0, 0.0),
    ("Left Shoulder Down-Up", 13, 2, 1.0, -15.0, 30.0, 0.0),
    ("Left Shoulder Front-Back", 13, 1, 1.0, -15.0, 15.0, 0.0),
    ("Left Arm Down-Up", 16, 2, 1.0, -60.0, 100.0, -40.0),
    ("Left Arm Front-Back", 16, 1, 1.0, -100.0, 100.0, -30.0),
    ("Left Arm Twist In-Out", 16, 0, -1.0, -90.0, 90.0, 0.0),
    ("Left Forearm Stretch", 18, 1, 1.0, -80.0, 80.0, -80.0),
    ("Left Forearm Twist In-Out", 18, 0, -1.0, -90.0, 90.0, 0.0),
    ("Left Hand Down-Up", 20, 2, 1.0, -80.0, 80.0, 0.0),
    ("Left Hand In-Out", 20, 1, 1.0, -40.0, 40.0, 0.0),
    ("Right Shoulder Down-Up", 14, 2, 1.0, -15.0, 30.0, 0.0),
    ("Right Shoulder Front-Back", 14, 1, 1.0, -15.0, 15.0, 0.0),
    ("Right Arm Down-Up", 17, 2, 1.0, -60.0, 100.0, -40.0),
    ("Right Arm Front-Back", 17, 1, 1.0, -100.0, 100.0, -30.0),
    ("Right Arm Twist In-Out", 17, 0, -1.0, -90.0, 90.0, 0.0),
    ("Right Forearm Stretch", 19, 1, 1.0, -80.0, 80.0, -80.0),
    ("Right Forearm Twist In-Out", 19, 0, -1.0, -90.0, 90.0, 0.0),
    ("Right Hand Down-Up", 21, 2, 1.0, -80.0, 80.0, 0.0),
    ("Right Hand In-Out", 21, 1, 1.0, -40.0, 40.0, 0.0),
];

/// A muscle's number (-1 to 1) in degrees, by its range.
fn degrees(m: f32, min: f32, max: f32) -> f32 {
    let m = m.clamp(-1.5, 1.5);
    if m >= 0.0 { m * max } else { -m * min }
}

/// A humanoid clip: its muscles on SMPL's 22 joints, its body's place and turn on the pelvis.
fn humanoid_rig(floats: &[(String, String, Curve)]) -> Result<Rig, String> {
    let find = |name: &str| floats.iter().find(|(a, p, _)| a == name && p.is_empty()).or_else(|| floats.iter().find(|(a, _, _)| a == name)).map(|(_, _, c)| c);
    let muscles: Vec<(usize, Option<&Curve>)> = MUSCLES.iter().enumerate().map(|(i, m)| (i, find(m.0))).collect();
    let root_t: [Option<&Curve>; 3] = std::array::from_fn(|i| find(&format!("RootT.{}", ["x", "y", "z"][i])));
    let root_q: [Option<&Curve>; 4] = std::array::from_fn(|i| find(&format!("RootQ.{}", ["x", "y", "z", "w"][i])));
    let all: Vec<&Curve> = muscles.iter().filter_map(|(_, c)| *c).chain(root_t.iter().flatten().copied()).chain(root_q.iter().flatten().copied()).collect();
    if muscles.iter().all(|(_, c)| c.is_none()) {
        return Err("the humanoid clip moves none of a body's muscles".into());
    }
    let frames_n = frames_for(length_of(&all));
    let joints = motions::smpl_joints();
    let hips_height = joints[0].offset.y;
    let mut frames = Vec::with_capacity(frames_n);
    for f in 0..frames_n {
        let t = f as f32 / SAMPLED_FPS;
        // Each joint's three angles (about X, Y, Z), from the pose all muscles at 0 make.
        let mut angles = [[0.0f32; 3]; 22];
        for (i, (name, joint, axis, sign, min, max, zero)) in MUSCLES.iter().enumerate() {
            let m = muscles[i].1.map(|c| c.at(t, 1)[0]).unwrap_or(match *name {
                // A muscle the clip has not is as it is in a T-pose.
                n if n.ends_with("Stretch") => 1.0,
                n if n.ends_with("Arm Down-Up") => 0.4,
                n if n.ends_with("Arm Front-Back") => 0.3,
                n if n.ends_with("Upper Leg Front-Back") => 0.6,
                _ => 0.0,
            });
            let mut a = sign * degrees(m, *min, *max) + zero;
            // A part on the right: its mirror, about Y and Z.
            if name.starts_with("Right") && *axis != 0 {
                a = -a;
            }
            angles[*joint][*axis as usize] += a;
        }
        let mut turns: Vec<Quat> = (0..22)
            .map(|j| {
                let [x, y, z] = angles[j].map(f32::to_radians);
                match j {
                    // An arm's: its twist about itself, then up and down, then forward and back.
                    13 | 14 | 16 | 17 | 18 | 19 | 20 | 21 => Quat::from_euler(EulerRot::YZX, y, z, x),
                    // A leg's and the spine's: forward and back last.
                    _ => Quat::from_euler(EulerRot::XZY, x, z, y),
                }
            })
            .collect();
        // The body: where it is and how it is turned.
        let q = if root_q.iter().all(Option::is_some) { Quat::from_array(std::array::from_fn(|i| root_q[i].unwrap().at(t, 1)[0])).normalize() } else { Quat::IDENTITY };
        let q = if q.is_finite() { quat_from_unity(q) } else { Quat::IDENTITY };
        turns[0] = q * turns[0];
        let p = if root_t.iter().all(Option::is_some) { from_unity(Vec3::from_array(std::array::from_fn(|i| root_t[i].unwrap().at(t, 1)[0]))) * hips_height } else { joints[0].offset };
        frames.push((if p.is_finite() { p } else { joints[0].offset }, turns));
    }
    let mut joints = joints;
    joints[0].offset = frames[0].0;
    Ok(Rig { joints, fps: SAMPLED_FPS, frames, z_up: Some(false), reference_first: false })
}

#[cfg(test)]
mod tests;
