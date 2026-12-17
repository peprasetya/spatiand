//! A motion from any file that holds one: what `spatiand_voice::motions` reads (BVH, Second
//! Life's `.anim`, JSON of every known kind), and glTF's animations -- `.glb`, `.gltf`, `.vrma` --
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
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    voice::read(&name, &bytes)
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
            let data = fetch(uri, folder)?;
            bin.extend_from_slice(&data);
        }
        if bin.len() as u64 > MOST_GLTF_BYTES {
            return Err("its data is too large to read".into());
        }
    }
    if let Some(views) = root.get_mut("bufferViews").and_then(Value::as_array_mut) {
        for view in views {
            let k = view.get("buffer").and_then(Value::as_u64).unwrap_or(0) as usize;
            let start = *starts.get(k).ok_or("a buffer view of a buffer that is not there")?;
            let offset = view.get("byteOffset").and_then(Value::as_u64).unwrap_or(0) as usize;
            view["buffer"] = json!(0);
            view["byteOffset"] = json!(start + offset);
        }
    }
    // Pictures named by files: put in as views of their own.
    let mut added: Vec<Value> = Vec::new();
    let views_before = root.get("bufferViews").and_then(Value::as_array).map_or(0, Vec::len);
    if let Some(images) = root.get_mut("images").and_then(Value::as_array_mut) {
        for image in images {
            let Some(uri) = image.get("uri").and_then(Value::as_str).map(str::to_string) else { continue };
            // A picture that cannot be fetched is a white one (the figure reader's), not no figure.
            let Ok(data) = fetch(&uri, folder) else { continue };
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

/// What a `.gltf` names: a `data:` address's bytes, or a file in its own folder.
fn fetch(uri: &str, folder: &Path) -> Result<Vec<u8>, String> {
    if let Some(rest) = uri.strip_prefix("data:") {
        let (_, data) = rest.split_once(";base64,").ok_or("a data address that is not base64")?;
        return base64(data);
    }
    let name = unescape(uri);
    let relative = Path::new(&name);
    if relative.components().any(|c| !matches!(c, Component::Normal(_) | Component::CurDir)) {
        return Err(format!("it names {name}, outside its own folder"));
    }
    let path = folder.join(relative);
    let size = std::fs::metadata(&path).map_err(|e| format!("{name}: {e}"))?.len();
    if size > MOST_GLTF_BYTES {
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
        assert!(fetch("../secret.bin", &dir).unwrap_err().contains("outside"));
        assert!(fetch("/etc/passwd", &dir).unwrap_err().contains("outside"));
    }
}
