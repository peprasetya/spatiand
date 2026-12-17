//! Motions kept as arrays of numbers -- NumPy's `.npy` and `.npz`, and the data of a Python
//! pickle (`crate::pickle`) -- recognised as a body's motion by their keys and their shapes (the
//! owner, 2026-12-17: "Just apply them all"):
//!
//! - SMPL's turns: AMASS's `poses` (SMPL-H's 156 a frame, SMPL-X's 165), `trans` and
//!   `mocap_framerate`; SMPL-X's `root_orient`/`pose_body`; `global_orient`/`body_pose`; AIST++'s
//!   `smpl_poses`, `smpl_trans`, `smpl_scaling` (at 60 frames a second); a bare array of 72 a frame;
//! - joints' places, SMPL's 22 joints (or 24, 52) a frame, `[frames, 22, 3]`, bare or under a name
//!   (`joints`, `positions` ...), as HumanML3D's `new_joints` and MotionGPT's are;
//! - HumanML3D's feature vectors, 263 a frame (`new_joint_vecs`), brought back to joints' places as
//!   its own `recover_from_ric` does.
//!
//! An `.npy` is a header (a Python dict of its type, order and shape) and the numbers; an `.npz` a
//! zip of `.npy` files, stored or deflated. Both are read here, bounded: the numbers an array says
//! it has must be in the file, all arrays together at most [`MOST_VALUES`] numbers, an entry
//! inflated to no more than it said. Arrays of what is not a number (strings, Python objects --
//! which NumPy would unpickle) are passed over, never read.

use std::rc::Rc;

use glam::{Quat, Vec3};

use crate::bvh::Rig;
use crate::motions::{self, Kind};

/// The most numbers all the arrays of one file may have together.
pub const MOST_VALUES: usize = 16 << 20;

/// The most entries of an `.npz` looked at.
const MOST_ENTRIES: usize = 4096;

/// An array of numbers, in C order, as `f32`.
#[derive(Clone, Debug, PartialEq)]
pub struct Array {
    pub shape: Vec<usize>,
    pub values: Vec<f32>,
}

impl Array {
    /// Its frames and the numbers of each: its first axis after any leading axes of one (a batch of
    /// one), and the rest flattened. A list is one frame; a number, a frame of one.
    pub fn frames(&self) -> (usize, usize) {
        let shape: Vec<usize> = self.shape.iter().copied().skip_while(|n| *n == 1).collect();
        match shape.len() {
            0 => (1, self.values.len().min(1)),
            1 if self.shape.len() == 1 => (1, shape[0]),
            _ => (shape[0], shape[1..].iter().product()),
        }
    }

    /// Its shape with leading axes of one taken off.
    pub fn squeezed(&self) -> Vec<usize> {
        let s: Vec<usize> = self.shape.iter().copied().skip_while(|n| *n == 1).collect();
        if s.is_empty() && !self.shape.is_empty() { vec![1] } else { s }
    }

    /// Its frames, each a list of numbers.
    pub fn rows(&self) -> Vec<Vec<f32>> {
        let (n, w) = self.frames();
        if w == 0 {
            return Vec::new();
        }
        self.values.chunks_exact(w).take(n).map(<[f32]>::to_vec).collect()
    }

    /// Its one number, if it has one.
    pub fn scalar(&self) -> Option<f32> {
        self.values.first().copied().filter(|v| v.is_finite())
    }
}

/// Data as a file of arrays or a pickle holds it: only what a motion could be in.
#[derive(Clone, Debug)]
pub enum Data {
    None,
    Number(f64),
    Text(String),
    Array(Rc<Array>),
    List(Vec<Data>),
    Dict(Vec<(String, Data)>),
    /// Something else, passed over.
    Other,
}

impl Data {
    /// As an array: an array, a number, or a regular list of lists of numbers (bounded).
    pub fn array(&self) -> Option<Rc<Array>> {
        match self {
            Data::Array(a) => Some(a.clone()),
            Data::Number(n) => Some(Rc::new(Array { shape: Vec::new(), values: vec![*n as f32] })),
            Data::List(_) => {
                let mut shape = Vec::new();
                let mut values = Vec::new();
                flatten(self, 0, &mut shape, &mut values).then(|| Rc::new(Array { shape, values }))
            }
            _ => None,
        }
    }

    pub fn get(&self, key: &str) -> Option<&Data> {
        match self {
            Data::Dict(d) => d.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
}

fn flatten(d: &Data, depth: usize, shape: &mut Vec<usize>, out: &mut Vec<f32>) -> bool {
    if depth > 8 || out.len() > MOST_VALUES {
        return false;
    }
    match d {
        Data::Number(n) => {
            if shape.len() != depth {
                return false;
            }
            out.push(if n.is_finite() { *n as f32 } else { 0.0 });
            true
        }
        Data::Array(a) => {
            if depth == 0 || a.shape.len() + depth > 8 {
                return false;
            }
            if shape.len() == depth {
                shape.extend_from_slice(&a.shape);
            } else if shape[depth..] != a.shape[..] {
                return false;
            }
            out.extend_from_slice(&a.values);
            true
        }
        Data::List(items) => {
            if shape.len() == depth {
                shape.push(items.len());
            } else if shape.get(depth) != Some(&items.len()) {
                return false;
            }
            items.iter().all(|i| flatten(i, depth + 1, shape, out))
        }
        _ => false,
    }
}

// ---------------------------------------------------------------------------------------------
// .npy

/// An `.npy`'s header: its numbers' type, whether in Fortran's order, its shape, and where its
/// numbers start.
#[derive(Clone, Debug, PartialEq)]
pub struct Header {
    pub descr: String,
    pub fortran: bool,
    pub shape: Vec<usize>,
    pub start: usize,
}

/// The header of an `.npy` from its first bytes; `None` when they are not one.
pub fn npy_header(bytes: &[u8]) -> Option<Header> {
    if !bytes.starts_with(b"\x93NUMPY") || bytes.len() < 10 {
        return None;
    }
    let (len, at) = match bytes[6] {
        1 => (u16::from_le_bytes([bytes[8], bytes[9]]) as usize, 10),
        2 | 3 => (u32::from_le_bytes(bytes.get(8..12)?.try_into().ok()?) as usize, 12),
        _ => return None,
    };
    if len > 1 << 20 {
        return None;
    }
    let text = std::str::from_utf8(bytes.get(at..at + len)?).ok()?;
    let value_of = |key: &str| -> Option<&str> {
        let k = text.find(&format!("'{key}'")).or_else(|| text.find(&format!("\"{key}\"")))?;
        let rest = &text[k + key.len() + 2..];
        Some(rest.trim_start().strip_prefix(':')?.trim_start())
    };
    let descr = value_of("descr")?;
    // A structured type (a list) is not an array of numbers.
    let quote = descr.chars().next().filter(|c| *c == '\'' || *c == '"')?;
    let descr = descr[1..].split(quote).next()?.to_string();
    let fortran = value_of("fortran_order")?.starts_with("True");
    let shape_text = value_of("shape")?.strip_prefix('(')?;
    let shape_text = &shape_text[..shape_text.find(')')?];
    let mut shape = Vec::new();
    for part in shape_text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        shape.push(part.trim_end_matches('L').parse::<usize>().ok()?);
        if shape.len() > 32 {
            return None;
        }
    }
    Some(Header { descr, fortran, shape, start: at + len })
}

/// A NumPy type of numbers, by its `descr` (`<f4`, `>i8`, `|u1`, `<f2`, `|b1` ...): its kind,
/// its size, and whether its bytes are big-endian. `None` for what is not a number.
pub fn number_type(descr: &str) -> Option<(char, usize, bool)> {
    let (order, rest) = match descr.chars().next()? {
        c @ ('<' | '>' | '|' | '=') => (c, &descr[1..]),
        _ => ('=', descr),
    };
    let kind = rest.chars().next()?;
    let size: usize = rest[1..].parse().ok()?;
    let ok = match kind {
        'f' => [2, 4, 8].contains(&size),
        'i' | 'u' => [1, 2, 4, 8].contains(&size),
        'b' => size == 1,
        _ => false,
    };
    ok.then_some((kind, size, order == '>'))
}

/// Bytes of numbers of a type made `f32`s; `None` when they are not as many as `count` says.
pub fn numbers(bytes: &[u8], kind: char, size: usize, big: bool, count: usize) -> Option<Vec<f32>> {
    let need = count.checked_mul(size)?;
    if count > MOST_VALUES || bytes.len() < need {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for chunk in bytes[..need].chunks_exact(size) {
        let mut b = [0u8; 8];
        b[..size].copy_from_slice(chunk);
        if big {
            b[..size].reverse();
        }
        let v = match (kind, size) {
            ('f', 2) => half(u16::from_le_bytes([b[0], b[1]])),
            ('f', 4) => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            ('f', 8) => f64::from_le_bytes(b) as f32,
            ('i', 1) => b[0] as i8 as f32,
            ('i', 2) => i16::from_le_bytes([b[0], b[1]]) as f32,
            ('i', 4) => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32,
            ('i', 8) => i64::from_le_bytes(b) as f32,
            ('u', 1) | ('b', 1) => b[0] as f32,
            ('u', 2) => u16::from_le_bytes([b[0], b[1]]) as f32,
            ('u', 4) => u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32,
            ('u', 8) => u64::from_le_bytes(b) as f32,
            _ => return None,
        };
        out.push(if v.is_finite() { v } else { 0.0 });
    }
    Some(out)
}

/// IEEE half precision to `f32`.
fn half(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = ((h >> 10) & 0x1f) as i32;
    let frac = (h & 0x3ff) as f32;
    sign * match exp {
        0 => frac * 2f32.powi(-24),
        31 => 0.0,
        e => (1.0 + frac / 1024.0) * 2f32.powi(e - 15),
    }
}

/// Numbers in Fortran's order (the first axis fastest) put in C's.
pub fn to_c_order(values: Vec<f32>, shape: &[usize]) -> Vec<f32> {
    if shape.len() < 2 {
        return values;
    }
    let n = values.len();
    let mut out = vec![0.0; n];
    // C strides, and the index of each element in Fortran's order.
    let mut index = vec![0usize; shape.len()];
    for v in values {
        let mut c = 0;
        for (axis, i) in index.iter().enumerate() {
            c = c * shape[axis] + i;
        }
        if c < n {
            out[c] = v;
        }
        // The next index, the first axis fastest.
        for axis in 0..shape.len() {
            index[axis] += 1;
            if index[axis] < shape[axis] {
                break;
            }
            index[axis] = 0;
        }
    }
    out
}

/// The count of a shape's elements, if it is not more than can be read.
fn count_of(shape: &[usize]) -> Option<usize> {
    shape.iter().try_fold(1usize, |a, n| a.checked_mul(*n)).filter(|n| *n <= MOST_VALUES)
}

/// An `.npy`'s bytes as data: an array of numbers, or [`Data::Other`] for one of anything else.
pub fn read_npy(bytes: &[u8], budget: &mut usize) -> Result<Data, String> {
    let h = npy_header(bytes).ok_or("it is not a NumPy array (.npy)")?;
    let Some((kind, size, big)) = number_type(&h.descr) else { return Ok(Data::Other) };
    let count = count_of(&h.shape).ok_or("an array larger than is read")?;
    if count > *budget {
        return Err("arrays larger than are read".into());
    }
    let values = numbers(&bytes[h.start.min(bytes.len())..], kind, size, big, count).ok_or("an array whose numbers are not all in the file")?;
    *budget -= count;
    let values = if h.fortran { to_c_order(values, &h.shape) } else { values };
    Ok(Data::Array(Rc::new(Array { shape: h.shape, values })))
}

// ---------------------------------------------------------------------------------------------
// .npz: a zip of .npy files

/// One entry of a zip, from its central directory.
#[derive(Clone, Debug)]
struct Entry {
    name: String,
    method: u16,
    packed: u64,
    size: u64,
    at: u64,
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// A zip's central directory, from its last bytes (`end`: all of the file, or its tail; entries
/// whose directory lies before `end` are not found), and where `end` starts in the file.
fn directory(end: &[u8]) -> Option<(Vec<Entry>, u64)> {
    // The end of the central directory: its signature, searched for from the end.
    let eocd = (0..end.len().saturating_sub(21)).rev().take(66_000).find(|i| u32_at(end, *i) == Some(0x0605_4b50))?;
    let mut count = u16_at(end, eocd + 10)? as u64;
    let mut dir_size = u32_at(end, eocd + 12)? as u64;
    let mut dir_at = u32_at(end, eocd + 16)? as u64;
    // Where the directory is in `end`: just before the end's record (or ZIP64's, before that).
    let mut dir_end = eocd;
    if eocd >= 20 && u32_at(end, eocd - 20) == Some(0x0706_4b50) {
        let rec = (eocd.saturating_sub(20 + 4096)..eocd - 20).rev().find(|i| u32_at(end, *i) == Some(0x0606_4b50))?;
        count = u64_at(end, rec + 32)?;
        dir_size = u64_at(end, rec + 40)?;
        dir_at = u64_at(end, rec + 48)?;
        dir_end = rec;
    }
    let mut at = dir_end.checked_sub(usize::try_from(dir_size).ok()?)?;
    let base = dir_at.checked_sub(at as u64)?;
    let mut out = Vec::new();
    for _ in 0..count.min(MOST_ENTRIES as u64) {
        if u32_at(end, at)? != 0x0201_4b50 {
            break;
        }
        let method = u16_at(end, at + 10)?;
        let mut packed = u32_at(end, at + 20)? as u64;
        let mut size = u32_at(end, at + 24)? as u64;
        let (name_len, extra_len, note_len) = (u16_at(end, at + 28)? as usize, u16_at(end, at + 30)? as usize, u16_at(end, at + 32)? as usize);
        let mut local = u32_at(end, at + 42)? as u64;
        let name = String::from_utf8_lossy(end.get(at + 46..at + 46 + name_len)?).into_owned();
        let extra = end.get(at + 46 + name_len..at + 46 + name_len + extra_len)?;
        zip64(extra, &mut size, &mut packed, &mut local);
        out.push(Entry { name, method, packed, size, at: local });
        at += 46 + name_len + extra_len + note_len;
    }
    Some((out, base))
}

/// ZIP64's sizes and place, in an extra field, for those that said 0xffffffff.
fn zip64(extra: &[u8], size: &mut u64, packed: &mut u64, local: &mut u64) {
    let mut k = 0;
    while k + 4 <= extra.len() {
        let (id, len) = (u16_at(extra, k).unwrap_or(0), u16_at(extra, k + 2).unwrap_or(0) as usize);
        let field = extra.get(k + 4..k + 4 + len).unwrap_or_default();
        if id == 1 {
            let mut f = 0;
            for v in [&mut *size, &mut *packed, &mut *local] {
                if *v == 0xffff_ffff {
                    if let Some(x) = u64_at(field, f) {
                        *v = x;
                    }
                    f += 8;
                }
            }
        }
        k += 4 + len;
    }
}

/// Where an entry's data starts, from its local header (which may lie past `bytes`).
fn data_start(bytes: &[u8], e: &Entry) -> Option<usize> {
    let at = usize::try_from(e.at).ok()?;
    if u32_at(bytes, at)? != 0x0403_4b50 {
        return None;
    }
    Some(at + 30 + u16_at(bytes, at + 26)? as usize + u16_at(bytes, at + 28)? as usize)
}

/// The key an `.npz` keeps an array under: its entry's name without `.npy`.
fn key_of(name: &str) -> &str {
    name.strip_suffix(".npy").unwrap_or(name)
}

/// An `.npz`'s bytes as data: a dict of its arrays by their names.
pub fn read_npz(bytes: &[u8]) -> Result<Data, String> {
    let (entries, base) = directory(bytes).ok_or("it is not a NumPy archive (.npz): no zip directory")?;
    if base != 0 {
        return Err("the archive is cut short or has something before it".into());
    }
    let mut budget = MOST_VALUES;
    let mut out = Vec::new();
    for e in entries.iter().filter(|e| e.name.ends_with(".npy")) {
        let start = data_start(bytes, e).ok_or("an entry of the archive that is not where it is said to be")?;
        let packed = bytes.get(start..start.saturating_add(usize::try_from(e.packed).unwrap_or(usize::MAX))).ok_or("an entry of the archive that runs past its end")?;
        // At most what it said it was, and no more than the arrays left to read may take.
        let most = usize::try_from(e.size).unwrap_or(usize::MAX).min(budget.saturating_mul(8).saturating_add(1 << 16));
        let raw: std::borrow::Cow<[u8]> = match e.method {
            0 => packed.into(),
            8 => miniz_oxide::inflate::decompress_to_vec_with_limit(packed, most).map_err(|_| format!("{}: its packed data is broken or larger than it said", e.name))?.into(),
            m => return Err(format!("{}: packed in a way that is not read (method {m})", e.name)),
        };
        out.push((key_of(&e.name).to_string(), read_npy(&raw, &mut budget)?));
    }
    if out.is_empty() {
        return Err("the archive holds no NumPy arrays".into());
    }
    Ok(Data::Dict(out))
}

// ---------------------------------------------------------------------------------------------
// Telling, from a file's ends

/// The keys and shapes an `.npz` shows in its first and last bytes: every name in its directory
/// (in `tail`, or `head` for a small one), and the shapes of the arrays whose start is in `head`.
pub fn npz_keys(head: &[u8], tail: &[u8]) -> Vec<(String, Option<Vec<usize>>)> {
    let end = if tail.is_empty() { head } else { tail };
    let entries = directory(end).map(|(e, _)| e).unwrap_or_default();
    let mut out: Vec<(String, Option<Vec<usize>>)> = entries.iter().filter(|e| e.name.ends_with(".npy")).map(|e| (key_of(&e.name).to_string(), shape_in_head(head, e))).collect();
    // A directory past the tail: the local headers' names in the head.
    if out.is_empty() {
        let mut at = 0;
        while let Some(k) = (at..head.len().saturating_sub(30)).find(|i| u32_at(head, *i) == Some(0x0403_4b50)) {
            let name_len = u16_at(head, k + 26).unwrap_or(0) as usize;
            let Some(name) = head.get(k + 30..k + 30 + name_len) else { break };
            let name = String::from_utf8_lossy(name).into_owned();
            let e = Entry { name: name.clone(), method: u16_at(head, k + 8).unwrap_or(0), packed: u64::MAX, size: u64::MAX, at: k as u64 };
            if name.ends_with(".npy") {
                out.push((key_of(&name).to_string(), shape_in_head(head, &e)));
            }
            at = k + 30 + name_len;
            if out.len() > 64 {
                break;
            }
        }
    }
    out
}

/// An entry's shape, when its start is in `head`: its `.npy` header, inflated as far as `head`
/// has it.
fn shape_in_head(head: &[u8], e: &Entry) -> Option<Vec<usize>> {
    let start = data_start(head, e)?;
    let data = head.get(start..)?;
    let header = match e.method {
        0 => npy_header(data),
        8 => {
            let out = match miniz_oxide::inflate::decompress_to_vec_with_limit(data, 4096) {
                Ok(v) => v,
                Err(err) => err.output,
            };
            npy_header(&out)
        }
        _ => None,
    }?;
    number_type(&header.descr).map(|_| header.shape)
}

/// Whether keys (and the shapes known of them) are a body's motion, without reading the numbers.
pub fn keys_are_motion(keys: &[(String, Option<Vec<usize>>)]) -> bool {
    let has = |k: &str| keys.iter().any(|(n, _)| n == k);
    let shape = |k: &str| keys.iter().find(|(n, _)| n == k).and_then(|(_, s)| s.clone());
    let any = |list: &[&str]| list.iter().any(|k| has(k));
    if any(&["poses", "smpl_poses"]) && (any(&["trans", "transl", "smpl_trans", "mocap_framerate", "mocap_frame_rate", "betas", "smpl_scaling"]) || ["poses", "smpl_poses"].iter().any(|k| shape(k).is_some_and(|s| turns_width(&s)))) {
        return true;
    }
    if any(&["pose_body", "body_pose"]) && any(&["root_orient", "global_orient", "trans", "transl"]) {
        return true;
    }
    if keys.iter().any(|(k, s)| motions::JOINT_KEYS.contains(&k.as_str()) && s.as_deref().is_some_and(joints_shape)) {
        return true;
    }
    // One array alone (an `.npy`, `arr_0`): by its shape.
    keys.len() == 1 && keys[0].1.as_deref().is_some_and(|s| joints_shape(s) || turns_width(s) || features_shape(s))
}

fn squeeze(s: &[usize]) -> &[usize] {
    let k = s.iter().take_while(|n| **n == 1).count().min(s.len().saturating_sub(2));
    &s[k..]
}

/// `[frames, 22|24|52, 3]`: joints' places (or SMPL's turns, the same shape).
fn joints_shape(s: &[usize]) -> bool {
    matches!(squeeze(s), [_, j, 3] if [22, 24, 52].contains(j))
}

/// `[frames, 72|156|165|66]`: SMPL's turns a frame (SMPL, SMPL-H, SMPL-X; the body's 22 alone).
fn turns_width(s: &[usize]) -> bool {
    matches!(squeeze(s), [_, w] if [66, 72, 156, 165].contains(w))
}

/// `[frames, 263]`: HumanML3D's features.
fn features_shape(s: &[usize]) -> bool {
    matches!(squeeze(s), [_, 263])
}

// ---------------------------------------------------------------------------------------------
// A body's motion in data

/// The keys a dict of a motion may be under, in a larger one.
const HOLDERS: &[&str] = &["smpl", "params", "smpl_params", "motion", "data"];

/// A body's motion in data (an `.npz`'s arrays, an `.npy`'s one, a pickle's), as a rig.
pub fn body_motion(data: &Data) -> Result<(Rig, Kind), String> {
    // A dict, or the first of a list of them, or one under a holder's key.
    let mut dict = match data {
        Data::List(items) => items.iter().find(|i| matches!(i, Data::Dict(_))).unwrap_or(data),
        _ => data,
    };
    if let Data::Dict(_) = dict {
        if let Some(inner) = HOLDERS.iter().find_map(|k| dict.get(k).filter(|d| matches!(d, Data::Dict(_)))) {
            if !has_motion_keys(dict) {
                dict = inner;
            }
        }
    }
    match dict {
        Data::Dict(_) => from_dict(dict),
        other => match other.array() {
            Some(a) => from_array(&a, None),
            None => Err("it holds no arrays of numbers".into()),
        },
    }
}

fn has_motion_keys(d: &Data) -> bool {
    ["poses", "smpl_poses", "pose_body", "body_pose"].iter().chain(motions::JOINT_KEYS).any(|k| d.get(k).is_some())
}

/// A number under one of these keys.
fn scalar(d: &Data, keys: &[&str]) -> Option<f32> {
    keys.iter().find_map(|k| d.get(k).and_then(Data::array).and_then(|a| a.scalar()))
}

fn from_dict(d: &Data) -> Result<(Rig, Kind), String> {
    let array = |keys: &[&str]| keys.iter().find_map(|k| d.get(k).and_then(Data::array));
    let aist = d.get("smpl_scaling").is_some() || d.get("smpl_loss").is_some();
    let fps = scalar(d, &["mocap_framerate", "mocap_frame_rate", "fps", "framerate", "frame_rate"]).filter(|f| *f > 0.0);
    // SMPL's turns.
    let poses = array(&["poses", "smpl_poses"]).filter(|a| a.frames().1 >= 66);
    let body = array(&["pose_body", "body_pose"]).filter(|a| a.frames().1 >= 63);
    if poses.is_some() || body.is_some() {
        let turns: Vec<Vec<f32>> = match (&poses, &body) {
            (Some(p), _) => p.rows(),
            (None, Some(b)) => {
                let orient = array(&["root_orient", "global_orient"]).map(|o| o.rows()).unwrap_or_default();
                b.rows().into_iter().enumerate().map(|(f, b)| orient.get(f).filter(|o| o.len() >= 3).map(|o| o[..3].to_vec()).unwrap_or_else(|| vec![0.0; 3]).into_iter().chain(b).collect()).collect()
            }
            _ => unreachable!(),
        };
        let trans = array(&["trans", "transl", "smpl_trans"]).map(|t| t.rows()).unwrap_or_default();
        let scaling = scalar(d, &["smpl_scaling"]).filter(|s| *s > 0.0).unwrap_or(1.0);
        let fps = fps.unwrap_or(if aist { 60.0 } else { 30.0 });
        return Ok((motions::smpl_rig(&turns, &trans, scaling, fps)?, Kind::Smpl));
    }
    // Joints' places, or features, under a name.
    for key in motions::JOINT_KEYS.iter().chain(&["new_joints", "new_joint_vecs", "features", "feats", "pred", "output"]) {
        if let Some(a) = d.get(key).and_then(Data::array) {
            if let Ok(found) = from_array(&a, fps) {
                return Ok(found);
            }
        }
    }
    // One array alone.
    if let Data::Dict(items) = d {
        let arrays: Vec<Rc<Array>> = items.iter().filter_map(|(_, v)| v.array()).filter(|a| a.values.len() > 1).collect();
        if arrays.len() == 1 {
            return from_array(&arrays[0], fps);
        }
    }
    Err("its arrays are not a body's motion that is known here (SMPL's turns, joints' places, HumanML3D's features)".into())
}

/// One array: by its shape.
fn from_array(a: &Array, fps: Option<f32>) -> Result<(Rig, Kind), String> {
    let s = a.squeezed();
    let rows = || a.rows();
    if features_shape(&s) {
        let positions = recover_from_ric(&rows());
        return Ok((motions::joints_rig(&positions, fps.unwrap_or(20.0))?, Kind::HumanMl3d));
    }
    if joints_shape(&s) || matches!(s.as_slice(), [_, 66]) {
        let rows = rows();
        if places_not_turns(&rows) {
            return Ok((motions::joints_rig(&rows, fps.unwrap_or(20.0))?, Kind::Joints));
        }
        return Ok((motions::smpl_rig(&rows, &[], 1.0, fps.unwrap_or(30.0))?, Kind::Smpl));
    }
    if turns_width(&s) {
        return Ok((motions::smpl_rig(&rows(), &[], 1.0, fps.unwrap_or(30.0))?, Kind::Smpl));
    }
    Err(format!("an array of shape {:?}, which is not a body's motion that is known here", a.shape))
}

/// Whether frames of 22 (or more) triples are joints' places rather than SMPL's turns: a place's
/// bones keep their lengths from frame to frame, and its legs hang below its hips; turns do
/// neither.
fn places_not_turns(rows: &[Vec<f32>]) -> bool {
    let at = |f: &[f32], j: usize| Vec3::new(f[j * 3], f[j * 3 + 1], f[j * 3 + 2]);
    let bones = [(1, 4), (2, 5), (4, 7), (5, 8), (0, 3), (16, 18), (17, 19)];
    let rows: Vec<&Vec<f32>> = rows.iter().filter(|r| r.len() >= 66).take(400).collect();
    if rows.is_empty() {
        return false;
    }
    if rows.len() >= 3 {
        return bones.iter().all(|(a, b)| {
            let lengths: Vec<f32> = rows.iter().map(|f| (at(f, *a) - at(f, *b)).length()).collect();
            let mean = lengths.iter().sum::<f32>() / lengths.len() as f32;
            let spread = lengths.iter().fold(0.0f32, |m, l| m.max((l - mean).abs()));
            mean > 1e-3 && spread < 0.15 * mean
        });
    }
    // One or two frames: the ankles well below the hips, along some axis, by about a leg.
    let f = rows[0];
    let (hips, ankles) = (at(f, 0), (at(f, 7) + at(f, 8)) * 0.5);
    let leg = (at(f, 1) - at(f, 4)).length() + (at(f, 4) - at(f, 7)).length();
    let d = hips - ankles;
    leg > 1e-3 && d.abs().max_element() > 0.6 * leg
}

/// HumanML3D's features (263 a frame: the root's turn about the vertical by its speed, its
/// speed along the ground, its height, then each other joint's place about it, ...) brought back
/// to SMPL's 22 joints' places, as its own `recover_from_ric` does.
pub fn recover_from_ric(rows: &[Vec<f32>]) -> Vec<Vec<f32>> {
    let n = rows.len().min(crate::bvh::MOST_RIG_FRAMES);
    let mut angle = 0.0f32;
    let mut root = Vec3::ZERO;
    let mut out = Vec::with_capacity(n);
    for f in 0..n {
        let d = &rows[f];
        if d.len() < 4 + 63 {
            break;
        }
        if f > 0 {
            angle += rows[f - 1][0];
        }
        // Its quaternion (cos a, 0, sin a, 0) -- a turn of twice the angle, as theirs is.
        let q = Quat::from_xyzw(0.0, angle.sin(), 0.0, angle.cos());
        let unturn = q.conjugate();
        if f > 0 {
            let v = Vec3::new(rows[f - 1][1], 0.0, rows[f - 1][2]);
            root += unturn * v;
        }
        let root_here = Vec3::new(root.x, d[3], root.z);
        let mut frame = Vec::with_capacity(66);
        frame.extend_from_slice(&root_here.to_array());
        for j in 0..21 {
            let v = unturn * Vec3::new(d[4 + j * 3], d[5 + j * 3], d[6 + j * 3]);
            frame.extend_from_slice(&[v.x + root.x, v.y, v.z + root.z]);
        }
        out.push(frame);
    }
    out
}

#[cfg(test)]
mod tests;
