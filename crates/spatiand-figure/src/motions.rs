//! A motion from any file that holds one: what `spatiand_voice::motions` reads (BVH, Second
//! Life's and Unity's `.anim`, JSON of every known kind, NumPy's arrays and Python's pickles),
//! FBX's animations (by ufbx, compiled in: `spatiand_fbx`), and glTF's animations -- `.glb`, `.gltf`, `.vrma` --
//! read by this crate's figure reader and brought to a rig by `spatiand_voice::motions::rig_of_nodes`.
//! The room plays what it reads on a pal's figure; SpatiLoupe's motion view on any figure.

use std::path::{Component, Path};

use serde_json::{json, Value};
use spatiand_voice::bvh::{self, Rig};
use spatiand_voice::motion::Motion;
use spatiand_voice::motions::{self as voice, Kind, Node};

use crate::figure::{self, Channel, Skeleton};

/// Whether a file of this name is glTF's.
pub fn is_gltf(name: &str) -> bool {
    matches!(voice::ending(name).as_str(), "glb" | "gltf" | "vrm" | "vrma")
}

/// A motion from a file, and what kind it was: a glTF's first animation, or what
/// `spatiand_voice::motions::read` reads.
pub fn read_file(path: &Path) -> Result<(Motion, Kind), String> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
    let size = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?.len();
    if size > voice::MOST_BYTES && !is_gltf(&name) {
        return Err(format!("it is larger than the {} MB a motion is read to", voice::MOST_BYTES >> 20));
    }
    if is_gltf(&name) {
        let bytes = glb_bytes(path)?;
        return gltf_motion(&bytes, 0).map(|(m, _)| (m, Kind::Gltf));
    }
    if is_fbx(&name) && size > MOST_GLTF_BYTES {
        return Err(format!("it is larger than the {} MB an FBX file is read to", MOST_GLTF_BYTES >> 20));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    read_bytes(&name, &bytes)
}

/// A motion from a file's bytes, by its name: a GLB's or an FBX's first animation, or what
/// `spatiand_voice::motions::read` reads. (A `.gltf` whose buffers are files beside it is read
/// with [`read_file`].)
pub fn read_bytes(name: &str, bytes: &[u8]) -> Result<(Motion, Kind), String> {
    if is_fbx(name) {
        return fbx_motion(bytes).map(|(m, _)| (m, Kind::Fbx));
    }
    if is_gltf(name) {
        if !bytes.starts_with(b"glTF") {
            return Err("a .gltf is read from its folder, with the files beside it".into());
        }
        return gltf_motion(bytes, 0).map(|(m, _)| (m, Kind::Gltf));
    }
    voice::read(name, bytes)
}

/// Nodes' places and turns in the world, from their own (each with its size), whatever their
/// order; a node in a loop is left where it is.
fn world_of(nodes: &[spatiand_fbx::Node], frame: &[(glam::Vec3, glam::Quat)], sizes: &[glam::Vec3]) -> Vec<(glam::Vec3, glam::Quat)> {
    let n = nodes.len();
    let mut m: Vec<Option<glam::Mat4>> = vec![None; n];
    for _ in 0..n {
        let mut progressed = false;
        for i in 0..n {
            if m[i].is_some() {
                continue;
            }
            let own = glam::Mat4::from_scale_rotation_translation(sizes[i], frame[i].1, frame[i].0);
            let parent = match nodes[i].parent {
                Some(p) => match m[p] {
                    Some(pm) => Some(pm),
                    None => continue,
                },
                None => None,
            };
            m[i] = Some(parent.map(|p| p * own).unwrap_or(own));
            progressed = true;
        }
        if !progressed {
            break;
        }
    }
    m.into_iter()
        .map(|m| {
            let m = m.unwrap_or(glam::Mat4::IDENTITY);
            let m3 = glam::Mat3::from_mat4(m);
            let r = glam::Quat::from_mat3(&glam::Mat3::from_cols(m3.x_axis.normalize_or_zero(), m3.y_axis.normalize_or_zero(), m3.z_axis.normalize_or_zero())).normalize();
            (m.w_axis.truncate(), if r.is_finite() { r } else { glam::Quat::IDENTITY })
        })
        .collect()
}

/// Whether a file of this name is FBX.
pub fn is_fbx(name: &str) -> bool {
    voice::ending(name) == "fbx"
}

/// The most nodes times frames an FBX's animation is sampled to (each a place and a turn).
const MOST_FBX_SAMPLES: usize = 8 << 20;

/// An FBX file's first animation that turns anything (by ufbx, `spatiand_fbx`), and its name:
/// sampled at the file's own frame rate, or thirty frames a second if it is faster or says none,
/// and made a motion as a glTF's is -- its nodes at rest, the root the node that moves the body.
/// Mixamo's names (`mixamorig:Hips`), and every other rig's `bvh` knows, find the body.
pub fn fbx_motion(bytes: &[u8]) -> Result<(Motion, String), String> {
    let scene = spatiand_fbx::Scene::read(bytes)?;
    let takes = scene.takes();
    let (take, nodes) = (0..takes.len()).map(|k| (k, scene.nodes(k))).find(|(_, nodes)| nodes.iter().any(|n| n.turned)).ok_or("it has no animation that turns anything: a model alone")?;
    let n = nodes.len();
    if n == 0 || n > 4 * bvh::MOST_RIG_JOINTS {
        return Err("its skeleton is empty or larger than is read".into());
    }
    let file_fps = scene.fps();
    let fps = if file_fps.is_finite() && file_fps > 0.5 { file_fps.min(30.0) } else { 30.0 };
    let (begin, end) = (takes[take].begin, takes[take].end);
    let length = if begin.is_finite() && end.is_finite() && end > begin { (end - begin).min(3600.0) } else { 0.0 };
    let frames_n = ((length * fps).ceil() as usize + 1).min(bvh::MOST_RIG_FRAMES);
    if frames_n.saturating_mul(n) > MOST_FBX_SAMPLES {
        return Err("its animation is longer, for its skeleton, than is read".into());
    }
    let quat = |r: [f64; 4]| {
        let q = glam::Quat::from_xyzw(r[0] as f32, r[1] as f32, r[2] as f32, r[3] as f32).normalize();
        if q.is_finite() { q } else { glam::Quat::IDENTITY }
    };
    let vec = |v: [f64; 3]| {
        let v = glam::Vec3::new(v[0] as f32, v[1] as f32, v[2] as f32);
        if v.is_finite() { v } else { glam::Vec3::ZERO }
    };
    // Its skeleton at rest: as its skin was bound to it, where it says (a file's own rest is often
    // a moment of its animation, not the skeleton's rest).
    let bound = nodes.iter().filter(|x| x.turned).any(|x| x.bound.is_some());
    let rest: Vec<Node> = nodes
        .iter()
        .map(|x| {
            let (t, r, s) = match x.bound {
                Some((t, r, s)) if bound => (t, r, s),
                _ => (x.t, x.r, x.s),
            };
            Node { name: x.name.clone(), parent: x.parent, t: vec(t), r: quat(r), s: vec(s) }
        })
        .collect();
    let animated: Vec<bool> = nodes.iter().map(|x| x.turned).collect();
    let moved: Vec<bool> = nodes.iter().map(|x| x.moved).collect();
    let mut buf = Vec::new();
    let mut frames = Vec::with_capacity(frames_n);
    let mut sizes = Vec::with_capacity(frames_n);
    for f in 0..frames_n {
        if !scene.at(take, begin + f as f64 / fps, &mut buf) {
            return Err("its animation could not be read".into());
        }
        frames.push((0..n).map(|i| (vec([buf[i * 10], buf[i * 10 + 1], buf[i * 10 + 2]]), quat([buf[i * 10 + 3], buf[i * 10 + 4], buf[i * 10 + 5], buf[i * 10 + 6]]))).collect::<Vec<_>>());
        sizes.push((0..n).map(|i| vec([buf[i * 10 + 7], buf[i * 10 + 8], buf[i * 10 + 9]])).collect::<Vec<_>>());
    }
    let rig = if bound {
        voice::rig_of_nodes(&rest, &animated, &moved, fps as f32, &frames)?
    } else {
        // No rest of its own to trust: the poses in the world, laid on a person's skeleton by the
        // bones' names (`spatiand_voice::unity::rig_from_world`), else as its nodes stand.
        let names: Vec<String> = nodes.iter().map(|x| x.name.clone()).collect();
        let world: Vec<Vec<(glam::Vec3, glam::Quat)>> = frames.iter().zip(&sizes).map(|(frame, sizes)| world_of(&nodes, frame, sizes)).collect();
        match spatiand_voice::unity::rig_from_world(&names, &world, fps as f32) {
            Ok(rig) => rig,
            Err(_) => voice::rig_of_nodes(&rest, &animated, &moved, fps as f32, &frames)?,
        }
    };
    Ok((bvh::motion_of(&rig)?, takes[take].name.clone()))
}

/// The largest glTF file read for its animations or its figure.
pub const MOST_GLTF_BYTES: u64 = 512 << 20;

/// A glTF file's bytes as a GLB: a `.glb`, `.vrm`, `.vrma` as it is; a `.gltf` with its buffers
/// and pictures put inside it -- files beside it in its own folder (never one outside it), or
/// `data:` addresses.
pub fn glb_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let size = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?.len();
    if size > MOST_GLTF_BYTES {
        return Err(format!("it is larger than the {} MB a glTF file is read to", MOST_GLTF_BYTES >> 20));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.starts_with(b"glTF") {
        return Ok(bytes);
    }
    let folder = path.parent().unwrap_or(Path::new("."));
    pack(&bytes, folder)
}

/// A `.gltf`'s description and the files it names made one GLB.
fn pack(json: &[u8], folder: &Path) -> Result<Vec<u8>, String> {
    let mut root: Value = serde_json::from_slice(json).map_err(|e| format!("its description is not JSON: {e}"))?;
    if !root.is_object() {
        return Err("it is JSON, but not a glTF's description".into());
    }
    let mut bin: Vec<u8> = Vec::new();
    let mut starts = Vec::new();
    let pad = |bin: &mut Vec<u8>| {
        while bin.len() % 4 != 0 {
            bin.push(0);
        }
    };
    for buffer in root.get("buffers").and_then(Value::as_array).cloned().unwrap_or_default() {
        pad(&mut bin);
        starts.push(bin.len());
        if let Some(uri) = buffer.get("uri").and_then(Value::as_str) {
            let data = fetch(uri, folder, MOST_GLTF_BYTES.saturating_sub(bin.len() as u64))?;
            bin.extend_from_slice(&data);
        }
        if bin.len() as u64 > MOST_GLTF_BYTES {
            return Err("its data is too large to read".into());
        }
    }
    if let Some(views) = root.get_mut("bufferViews").and_then(Value::as_array_mut) {
        // (A view that is no view is left as it is: what needs it says so.)
        for view in views.iter_mut().filter(|v| v.is_object()) {
            let k = view.get("buffer").and_then(Value::as_u64).unwrap_or(0) as usize;
            let start = *starts.get(k).ok_or("a buffer view of a buffer that is not there")?;
            let offset = view.get("byteOffset").and_then(Value::as_u64).unwrap_or(0) as usize;
            view["buffer"] = json!(0);
            view["byteOffset"] = json!(start.saturating_add(offset));
        }
    }
    // Pictures named by files: put in as views of their own.
    let mut added: Vec<Value> = Vec::new();
    let views_before = root.get("bufferViews").and_then(Value::as_array).map_or(0, Vec::len);
    if let Some(images) = root.get_mut("images").and_then(Value::as_array_mut) {
        for image in images {
            let Some(uri) = image.get("uri").and_then(Value::as_str).map(str::to_string) else { continue };
            // A picture that cannot be fetched is a white one (the figure reader's), not no figure.
            // (Nor are they more, all together, than one file may be: one too many is not read.)
            let Ok(data) = fetch(&uri, folder, MOST_GLTF_BYTES.saturating_sub(bin.len() as u64)) else { continue };
            if (bin.len() + data.len()) as u64 > MOST_GLTF_BYTES {
                continue;
            }
            pad(&mut bin);
            added.push(json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": data.len()}));
            bin.extend_from_slice(&data);
            let object = image.as_object_mut().unwrap();
            object.remove("uri");
            object.insert("bufferView".into(), json!(views_before + added.len() - 1));
        }
    }
    if !added.is_empty() {
        match root.get_mut("bufferViews").and_then(Value::as_array_mut) {
            Some(views) => views.extend(added),
            None => root["bufferViews"] = Value::Array(added),
        }
    }
    pad(&mut bin);
    root["buffers"] = json!([{"byteLength": bin.len()}]);
    Ok(glb(&serde_json::to_vec(&root).map_err(|e| e.to_string())?, &bin))
}

/// A GLB of a description and its data.
pub fn glb(json: &[u8], bin: &[u8]) -> Vec<u8> {
    let mut json = json.to_vec();
    while json.len() % 4 != 0 {
        json.push(b' ');
    }
    let mut bin = bin.to_vec();
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
    let mut out = Vec::with_capacity(28 + json.len() + bin.len());
    out.extend(b"glTF");
    out.extend(2u32.to_le_bytes());
    out.extend(((12 + 8 + json.len() + 8 + bin.len()) as u32).to_le_bytes());
    out.extend((json.len() as u32).to_le_bytes());
    out.extend(0x4E4F_534Au32.to_le_bytes());
    out.extend(&json);
    out.extend((bin.len() as u32).to_le_bytes());
    out.extend(0x004E_4942u32.to_le_bytes());
    out.extend(&bin);
    out
}

/// What a `.gltf` names: a `data:` address's bytes, or a file in its own folder, of no more than
/// `most` bytes.
fn fetch(uri: &str, folder: &Path, most: u64) -> Result<Vec<u8>, String> {
    if let Some(rest) = uri.strip_prefix("data:") {
        let (_, data) = rest.split_once(";base64,").ok_or("a data address that is not base64")?;
        return base64(data);
    }
    let name = unescape(uri);
    let relative = Path::new(&name);
    if relative.components().any(|c| !matches!(c, Component::Normal(_) | Component::CurDir)) {
        return Err(format!("it names {name}, outside its own folder"));
    }
    // Where it is in truth: a link beside the file may lead to a key in the home folder, and what
    // is no file (a pipe, a device) is waited for without end.
    let folder = if folder.as_os_str().is_empty() { Path::new(".") } else { folder };
    let own = folder.canonicalize().map_err(|e| format!("{}: {e}", folder.display()))?;
    let path = folder.join(relative).canonicalize().map_err(|e| format!("{name}: {e}"))?;
    if !path.starts_with(&own) {
        return Err(format!("it names {name}, outside its own folder"));
    }
    let meta = std::fs::metadata(&path).map_err(|e| format!("{name}: {e}"))?;
    if !meta.is_file() {
        return Err(format!("it names {name}, which is not a file"));
    }
    if meta.len() > most {
        return Err(format!("{name} is too large"));
    }
    std::fs::read(&path).map_err(|e| format!("{name}: {e}"))
}

/// `%20` and the like, as an address writes them.
fn unescape(uri: &str) -> String {
    let b = uri.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = uri.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn base64(text: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\n' | b'\r' | b' ' => continue,
            _ => return Err("a data address that is not base64".into()),
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Ok(out)
}

/// A glTF's animation `clip` made a motion, and the animation's name.
pub fn gltf_motion(bytes: &[u8], clip: usize) -> Result<(Motion, String), String> {
    let f = figure::parse_any(bytes)?;
    let (json, _) = figure::chunks(bytes)?;
    let root: Value = serde_json::from_slice(json).map_err(|e| format!("its description is not JSON: {e}"))?;
    let c = f.skeleton.clips.get(clip).ok_or("it has no animation")?;
    let names = humanoid_names(&root, &f.skeleton);
    let rig = rig_of_clip(&f.skeleton, clip, &names)?;
    Ok((bvh::motion_of(&rig)?, c.name.clone()))
}

/// The nodes' names, those a VRM or a VRM animation (VRMA) says are a humanoid's bones named as it
/// names them (`hips`, `leftUpperArm`): a body found by them whatever its nodes are called.
pub fn humanoid_names(root: &Value, skeleton: &Skeleton) -> Vec<String> {
    let mut names: Vec<String> = skeleton.nodes.iter().map(|n| n.name.clone()).collect();
    let by_name = root.pointer("/extensions/VRMC_vrm_animation/humanoid/humanBones").or_else(|| root.pointer("/extensions/VRMC_vrm/humanoid/humanBones")).and_then(Value::as_object);
    if let Some(bones) = by_name {
        for (bone, v) in bones {
            if let Some(node) = v.get("node").and_then(Value::as_u64).map(|n| n as usize).filter(|n| *n < names.len()) {
                names[node] = bone.clone();
            }
        }
    } else if let Some(list) = root.pointer("/extensions/VRM/humanoid/humanBones").and_then(Value::as_array) {
        for b in list {
            if let (Some(bone), Some(node)) = (b.get("bone").and_then(Value::as_str), b.get("node").and_then(Value::as_u64).map(|n| n as usize).filter(|n| *n < names.len())) {
                names[node] = bone.to_string();
            }
        }
    }
    names
}

/// A figure's animation `clip` made a rig: its nodes at rest, by `names`, and the animation
/// sampled at thirty frames a second.
pub fn rig_of_clip(skeleton: &Skeleton, clip: usize, names: &[String]) -> Result<Rig, String> {
    let c = skeleton.clips.get(clip).ok_or("no such animation")?;
    let n = skeleton.nodes.len();
    let nodes: Vec<Node> = skeleton
        .nodes
        .iter()
        .enumerate()
        .map(|(i, node)| Node { name: names.get(i).cloned().unwrap_or_else(|| node.name.clone()), parent: node.parent, t: node.rest.t, r: node.rest.r, s: node.rest.s })
        .collect();
    let mut animated = vec![false; n];
    let mut moved = vec![false; n];
    for track in &c.tracks {
        match track.channel {
            Channel::Rotation => animated[track.node] = true,
            Channel::Translation => moved[track.node] = true,
            Channel::Scale => {}
        }
    }
    const FPS: f32 = 30.0;
    let frames_n = ((c.duration.clamp(0.0, 3600.0) * FPS).ceil() as usize + 1).min(bvh::MOST_RIG_FRAMES);
    let frames: Vec<Vec<(glam::Vec3, glam::Quat)>> = (0..frames_n)
        .map(|f| {
            let mut local = skeleton.rest();
            skeleton.sample(clip, f as f32 / FPS, &mut local);
            local.iter().map(|l| (l.t, l.r)).collect()
        })
        .collect();
    voice::rig_of_nodes(&nodes, &animated, &moved, FPS, &frames)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_and_data_are_read_as_written() {
        assert_eq!(base64("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(unescape("my%20figure.bin"), "my figure.bin");
        let dir = std::env::temp_dir();
        assert!(fetch("../secret.bin", &dir, 9).unwrap_err().contains("outside"));
        assert!(fetch("/etc/passwd", &dir, 9).unwrap_err().contains("outside"));
    }

    /// A description that is no object, a view that is a number, an offset past every number: each
    /// ended the thread that read it. (A buffer named and not there is said.)
    #[test]
    fn a_gltf_that_is_no_gltf_says_so() {
        let dir = std::env::temp_dir();
        for text in ["[]", "7", "\"x\"", "null", r#"[{"buffers": []}]"#] {
            assert_eq!(pack(text.as_bytes(), &dir), Err("it is JSON, but not a glTF's description".into()), "{text}");
        }
        for views in ["[1]", r#"["x", [], null, true]"#, r#"[{"buffer": 1, "byteOffset": 18446744073709551615}]"#, "3"] {
            let text = format!(r#"{{"bufferViews": {views}, "buffers": [{{"uri": "data:;base64,AAAA"}}, {{"uri": "data:;base64,AAAA"}}], "nodes": [{{"mesh": 0}}],
                "meshes": [{{"primitives": [{{"attributes": {{"POSITION": 0}}}}]}}], "accessors": [{{"bufferView": 0, "componentType": 5126, "count": 1, "type": "VEC3"}}]}}"#);
            let packed = pack(text.as_bytes(), &dir).unwrap();
            assert!(figure::parse(&packed).is_err(), "{views}");
        }
    }

    /// What a `.gltf` names is a file, in its own folder: not one a link beside it leads to, nor a
    /// pipe, which has no end.
    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_folder_and_a_pipe_are_not_opened() {
        let dir = std::env::temp_dir().join(format!("spatiand-figure-beside-{}", std::process::id()));
        let own = dir.join("own");
        std::fs::create_dir_all(own.join("parts")).unwrap();
        std::fs::write(dir.join("secret.bin"), b"secret").unwrap();
        std::fs::write(own.join("parts/a.bin"), b"mine").unwrap();
        std::os::unix::fs::symlink(dir.join("secret.bin"), own.join("out.bin")).unwrap();
        std::os::unix::fs::symlink("parts/a.bin", own.join("in.bin")).unwrap();
        let pipe = std::process::Command::new("mkfifo").arg(own.join("pipe.bin")).status().is_ok_and(|s| s.success());
        assert!(fetch("out.bin", &own, 99).unwrap_err().contains("outside"));
        assert_eq!(fetch("in.bin", &own, 99).unwrap(), b"mine");
        assert_eq!(fetch("parts/a.bin", &own, 4).unwrap(), b"mine");
        assert!(fetch("parts/a.bin", &own, 3).unwrap_err().contains("too large"));
        assert!(fetch("parts", &own, 99).unwrap_err().contains("not a file"));
        if pipe {
            assert!(fetch("pipe.bin", &own, 99).unwrap_err().contains("not a file"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    // FBX made by Blender (tools/motion_samples_fbx.py): Mixamo's skeleton, its bones turned at
    // rest as Blender lays them, walking; the same written as FBX's text (motion_samples.py's
    // fbx_to_ascii); and a model alone.
    const WALK: &[u8] = include_bytes!("data/walk.fbx");
    const WALK_TEXT: &[u8] = include_bytes!("data/walk-ascii.fbx");
    const BOX: &[u8] = include_bytes!("data/box.fbx");
    // The skeleton alone: no bind pose, its file's own rest the walk's last moment.
    const BARE: &[u8] = include_bytes!("data/walk-bare.fbx");
    // The same walk as AIST++'s pickle, on SMPL's own skeleton: 12 frames at 60 a second.
    const AIST: &[u8] = include_bytes!("../../spatiand-voice/src/arrays/data/aist-p4.pkl");

    /// Where each joint of a motion is in frame `f`.
    fn places(m: &Motion, f: usize) -> Vec<glam::Vec3> {
        let n = m.skeleton.joints.len();
        let mut world = vec![(glam::Vec3::ZERO, glam::Quat::IDENTITY); n];
        for j in 0..n {
            let q = glam::Quat::from_array(m.frames[f].rotations[j]);
            world[j] = match m.skeleton.parents[j] {
                p if p >= 0 => (world[p as usize].0 + world[p as usize].1 * glam::Vec3::from(m.skeleton.offsets[j]), world[p as usize].1 * q),
                _ => (glam::Vec3::from(m.frames[f].translation), q),
            };
        }
        world.into_iter().map(|(p, _)| p).collect()
    }

    /// Which way a bone points in frame `f`, from joint to joint.
    fn bone(m: &Motion, f: usize, from: &str, to: &str) -> glam::Vec3 {
        let at = places(m, f);
        (at[m.joint(to).unwrap()] - at[m.joint(from).unwrap()]).normalize()
    }

    #[test]
    fn an_fbx_walk_plays_as_the_same_walk_does_on_smpl() {
        let (smpl, _) = voice::read("aist.pkl", AIST).unwrap();
        for (what, bytes) in [("binary", WALK), ("text", WALK_TEXT), ("no bind pose", BARE)] {
            let (m, kind) = read_bytes("walk.fbx", bytes).unwrap_or_else(|e| panic!("{what}: {e}"));
            assert_eq!((kind, m.frames.len(), m.fps.round()), (Kind::Fbx, 7, 30.0), "{what}");
            for f in 0..6 {
                for (a, b) in [("L_Hip", "L_Knee"), ("R_Knee", "R_Ankle"), ("L_Shoulder", "L_Elbow"), ("R_Elbow", "R_Wrist"), ("Pelvis", "Spine1")] {
                    let (x, y) = (bone(&m, f, a, b), bone(&smpl, f, a, b));
                    assert!(x.angle_between(y).to_degrees() < 6.0, "{what}, frame {f}, {a}-{b}: {x} against {y}");
                }
            }
        }
        // Cut short anywhere, or changed: refused or read, never a crash.
        for k in (0..WALK.len()).step_by(WALK.len() / 200) {
            let _ = read_bytes("walk.fbx", &WALK[..k]);
            let _ = read_bytes("walk.fbx", &WALK_TEXT[..k.min(WALK_TEXT.len())]);
        }
        let mut x = 3u64;
        for _ in 0..200 {
            let mut c = WALK.to_vec();
            for _ in 0..6 {
                x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let at = (x >> 33) as usize % c.len();
                c[at] = (x >> 17) as u8;
            }
            let _ = read_bytes("walk.fbx", &c);
        }
    }

    #[test]
    fn an_fbx_with_no_animation_is_a_model() {
        use voice::{sniff, Sniffed};
        let ends = |b: &'static [u8]| if b.len() <= voice::HEAD { (b, &b[..0]) } else { (&b[..voice::HEAD], &b[b.len() - voice::HEAD..]) };
        let (h, t) = ends(BOX);
        assert_eq!(sniff("box.fbx", h, t), Sniffed::Other);
        assert!(read_bytes("box.fbx", BOX).unwrap_err().contains("no animation"));
        let (h, t) = ends(WALK);
        assert_eq!(sniff("walk.fbx", h, t), Sniffed::Motion(Kind::Fbx));
        let (h, t) = ends(WALK_TEXT);
        assert_eq!(sniff("walk.fbx", h, t), Sniffed::Motion(Kind::Fbx));
    }
}
