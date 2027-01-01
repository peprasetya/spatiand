//! 3D objects that are only a surface: STL, 3MF and OBJ, as a printer or a modelling program
//! writes them. Read into the same [`Scene`] a glTF is, and drawn by the same renderer.
//!
//! None of them says how its surface is lit (an STL not even which corners are shared), so each is
//! drawn in a plain, slightly rough grey -- or in the colours it does name: a 3MF's base materials,
//! colour groups and pictures, an OBJ's `.mtl` (colour, see-through, a picture) and corner colours. A
//! corner's normal is the file's where it gives one, and otherwise made here: smooth over faces
//! that meet at less than [`CREASE`], sharp where they meet at more, so a cylinder is round and
//! its ends are flat.
//!
//! An STL and a 3MF stand on the printer's bed, z up; they are turned to stand so here, y up. An
//! OBJ is taken as it is, y up, as most are written.
//!
//! Sizes are bounded: a file is some stranger's, and a 3MF is a zip, which may say it holds more
//! than any machine has.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

use glam::{Mat3, Mat4, Vec3, Vec4};
use spatiand_app::glow;

use super::{Bounds, Image, Material, Piece, Scene, NODE_DEPTH, NODE_VISITS};

/// The most triangles drawn of one file: each is up to three corners of 64 bytes.
const TRIANGLES: usize = 16_000_000;
/// Faces whose normals are nearer than this (the cosine of 40 degrees) are one smooth surface.
const CREASE: f32 = 0.766_044_4;
/// A corner so many faces meet at is not looked round face by face (that is their number squared).
const MANY_FACES: usize = 256;
/// The most a 3MF's models may unpack to, all together, and the most parts read.
const UNPACKED_BYTES: u64 = 3 << 30;
const MODEL_PARTS: usize = 4096;
/// The most of a part between two of its tags, which is held as it is looked for the next: blank
/// space packs a thousand to one, and a file of two megabytes was two gigabytes of it here.
const BETWEEN_TAGS: u64 = 16 << 20;
/// The most a file an OBJ names beside itself may be, and a picture's longest side.
const BESIDE_BYTES: u64 = 512 << 20;
const PICTURE_SIDE: u32 = 8192;
/// The most an OBJ's pictures may come to, decoded, all together; the most material files it may
/// name, and materials they may make. What is past these is left out, and the object still drawn.
const PICTURE_BYTES: u64 = 1 << 30;
const MATERIAL_FILES: usize = 256;
const MATERIALS: usize = 100_000;
/// The most objects a 3MF may list, and the most corners and colours: three to a triangle is
/// every corner with a place and a colour of its own.
const OBJECTS: usize = 1_000_000;
const CORNERS: usize = TRIANGLES * 3;

fn plain(base: Vec4) -> Material {
    Material {
        base,
        base_texture: None,
        metal: 0.0,
        rough: 0.6,
        metal_rough_texture: None,
        normal_texture: None,
        normal_scale: 1.0,
        occlusion_texture: None,
        occlusion: 1.0,
        emissive: Vec3::ZERO,
        emissive_texture: None,
        alpha: if base.w < 0.999 { 2 } else { 0 },
        cutoff: 0.5,
        // A surface written inside out, as printers' files now and then are, is still seen.
        two_sided: true,
        unlit: false,
        uv: [Mat3::IDENTITY; 5],
    }
}

const GREY: Vec4 = Vec4::new(0.8, 0.8, 0.8, 1.0);

/// A colour as files write it (sRGB) to the light it stands for, which is what is drawn with.
fn linear(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Standing on a printer's bed, z up, to standing here, y up.
fn bed_up() -> Mat4 {
    Mat4::from_rotation_x(-std::f32::consts::FRAC_PI_2)
}

/// Triangles between shared positions, with what each corner has of its own, if anything.
#[derive(Default)]
struct Surface {
    triangles: Vec<[u32; 3]>,
    normals: Option<Vec<[[f32; 3]; 3]>>,
    uvs: Option<Vec<[[f32; 2]; 3]>>,
    colours: Option<Vec<[[f32; 4]; 3]>>,
}

/// A normal for each corner of each triangle: the faces round the corner that are part of the
/// same smooth surface as this one, added up.
fn creased_normals(positions: &[[f32; 3]], triangles: &[[u32; 3]]) -> Vec<[[f32; 3]; 3]> {
    let units: Vec<Vec3> = triangles
        .iter()
        .map(|t| {
            let [a, b, c] = t.map(|i| Vec3::from(positions[i as usize]));
            (b - a).cross(c - a).try_normalize().unwrap_or(Vec3::ZERO)
        })
        .collect();
    // The faces at each position, one list after another.
    let mut start = vec![0u32; positions.len() + 1];
    for t in triangles {
        for &i in t {
            start[i as usize + 1] += 1;
        }
    }
    for i in 0..positions.len() {
        start[i + 1] += start[i];
    }
    let mut next = start.clone();
    let mut around = vec![0u32; triangles.len() * 3];
    for (face, t) in triangles.iter().enumerate() {
        for &i in t {
            around[next[i as usize] as usize] = face as u32;
            next[i as usize] += 1;
        }
    }
    triangles
        .iter()
        .enumerate()
        .map(|(face, t)| {
            let own = units[face];
            let fallback = if own == Vec3::ZERO { Vec3::Y } else { own };
            t.map(|i| {
                let list = &around[start[i as usize] as usize..start[i as usize + 1] as usize];
                if list.len() > MANY_FACES {
                    return fallback.to_array();
                }
                // Each by the angle it has at this corner: so a square cut into two triangles
                // counts as the one face it is, whichever way it was cut.
                let here = Vec3::from(positions[i as usize]);
                let mut sum = Vec3::ZERO;
                for &other in list {
                    let unit = units[other as usize];
                    if unit.dot(own) > CREASE {
                        let o = triangles[other as usize];
                        let k = o.iter().position(|&v| v == i).unwrap_or(0);
                        let a = (Vec3::from(positions[o[(k + 1) % 3] as usize]) - here).normalize_or_zero();
                        let b = (Vec3::from(positions[o[(k + 2) % 3] as usize]) - here).normalize_or_zero();
                        sum += unit * a.dot(b).clamp(-1.0, 1.0).acos();
                    }
                }
                sum.try_normalize().unwrap_or(fallback).to_array()
            })
        })
        .collect()
}

/// One piece of a surface, in the GPU's order: a corner is written once for every different
/// normal, picture coordinate and colour it has.
fn piece(positions: &[[f32; 3]], surface: &Surface, material: usize, world: Mat4, bounds: &mut Bounds) -> Option<Piece> {
    if surface.triangles.is_empty() {
        return None;
    }
    let made;
    let normals = match &surface.normals {
        Some(normals) => normals,
        None => {
            made = creased_normals(positions, &surface.triangles);
            &made
        }
    };
    let mut seen: HashMap<(u32, [i16; 3], [u32; 2], [u8; 4]), u32> = HashMap::new();
    let mut vertices: Vec<f32> = Vec::new();
    let mut indices = Vec::with_capacity(surface.triangles.len() * 3);
    for (face, t) in surface.triangles.iter().enumerate() {
        for corner in 0..3 {
            let at = t[corner];
            let n = normals[face][corner];
            let uv = surface.uvs.as_ref().map_or([0.0, 0.0], |u| u[face][corner]);
            let colour = surface.colours.as_ref().map_or([1.0; 4], |c| c[face][corner]);
            let key = (at, n.map(|v| (v.clamp(-1.0, 1.0) * 32767.0) as i16), uv.map(f32::to_bits), colour.map(|v| (v.clamp(0.0, 1.0) * 255.0) as u8));
            let index = *seen.entry(key).or_insert_with(|| {
                let p = positions[at as usize];
                bounds.add(world.transform_point3(Vec3::from(p)));
                vertices.extend_from_slice(&p);
                vertices.extend_from_slice(&n);
                vertices.extend_from_slice(&uv);
                vertices.extend_from_slice(&[1.0, 0.0, 0.0, 1.0]);
                vertices.extend_from_slice(&colour);
                (vertices.len() / 16 - 1) as u32
            });
            indices.push(index);
        }
    }
    Some(Piece { vertices, indices, material, world, has_tangents: false })
}

fn scene(pieces: Vec<Piece>, materials: Vec<Material>, images: Vec<Image>, bounds: Bounds) -> Result<Scene, String> {
    if pieces.is_empty() {
        return Err("there is nothing in it to draw".into());
    }
    let triangles = pieces.iter().map(|p| p.indices.len() / 3).sum();
    let (centre, radius) = bounds.extent()?;
    Ok(Scene { pieces, materials, images, centre, radius, floor: bounds.low.y, triangles, name: None })
}

fn number(word: Option<&str>) -> Option<f32> {
    word?.parse::<f32>().ok().filter(|v| v.is_finite())
}

// MARK: STL

/// Positions that are the same place are the same corner: an STL writes each triangle's three
/// over again, and which faces meet is what makes a surface smooth.
#[derive(Default)]
struct Weld {
    positions: Vec<[f32; 3]>,
    seen: HashMap<[u32; 3], u32>,
    triangles: Vec<[u32; 3]>,
}

impl Weld {
    fn corner(&mut self, p: [f32; 3]) -> u32 {
        // (Zero written with a minus sign is the same place.)
        let key = p.map(|v| (v + 0.0).to_bits());
        *self.seen.entry(key).or_insert_with(|| {
            self.positions.push(p);
            (self.positions.len() - 1) as u32
        })
    }

    fn triangle(&mut self, corners: [[f32; 3]; 3]) -> Result<(), String> {
        if corners.iter().flatten().any(|v| !v.is_finite()) {
            return Ok(());
        }
        if self.triangles.len() >= TRIANGLES {
            return Err(format!("it has more than {} million triangles", TRIANGLES / 1_000_000));
        }
        let t = corners.map(|p| self.corner(p));
        self.triangles.push(t);
        Ok(())
    }
}

pub fn stl(bytes: &[u8]) -> Result<Scene, String> {
    let said = (bytes.len() >= 84).then(|| u32::from_le_bytes([bytes[80], bytes[81], bytes[82], bytes[83]]) as usize);
    let exactly = said.is_some_and(|count| 84 + count * 50 == bytes.len());
    // A binary STL may begin with the word a written one must ("solid"): told apart by whether
    // the file is as long as its count says, and whether it speaks of facets.
    let head = &bytes[..bytes.len().min(4096)];
    let written = !exactly && head.trim_ascii_start().starts_with(b"solid") && head.windows(5).any(|w| w.eq_ignore_ascii_case(b"facet"));
    let mut weld = Weld::default();
    if written {
        let text = String::from_utf8_lossy(bytes);
        let mut words = text.split_ascii_whitespace();
        let mut corners = [[0.0f32; 3]; 3];
        let mut have = 0;
        while let Some(word) = words.next() {
            if word.eq_ignore_ascii_case("vertex") {
                let (Some(x), Some(y), Some(z)) = (number(words.next()), number(words.next()), number(words.next())) else {
                    return Err("it is not a well-formed STL file".into());
                };
                corners[have] = [x, y, z];
                have += 1;
                if have == 3 {
                    weld.triangle(corners)?;
                    have = 0;
                }
            } else if word.eq_ignore_ascii_case("endloop") || word.eq_ignore_ascii_case("endfacet") {
                have = 0;
            }
        }
    } else {
        let count = said.filter(|&count| count > 0 && 84 + count * 50 <= bytes.len()).ok_or("it is not a well-formed STL file")?;
        for record in bytes[84..84 + count * 50].chunks_exact(50) {
            let f = |at: usize| f32::from_le_bytes([record[at], record[at + 1], record[at + 2], record[at + 3]]);
            weld.triangle([[f(12), f(16), f(20)], [f(24), f(28), f(32)], [f(36), f(40), f(44)]])?;
        }
    }
    let mut bounds = Bounds::new();
    let surface = Surface { triangles: weld.triangles, ..Default::default() };
    let pieces = piece(&weld.positions, &surface, 0, bed_up(), &mut bounds).into_iter().collect();
    scene(pieces, vec![plain(GREY)], Vec::new(), bounds)
}

// MARK: OBJ

/// A file an OBJ names beside itself -- its materials, a material's picture: one in the OBJ's own
/// folder or below it, and nothing else, whatever path is written. `None` if it is not there, is
/// elsewhere, or is too large: the object is then drawn without it.
fn beside(object: &Path, name: &str) -> Option<Vec<u8>> {
    let name = name.trim().replace('\\', "/");
    if name.is_empty() || name.starts_with('/') || name.contains(':') || name.split('/').any(|part| part == "..") {
        return None;
    }
    let folder = crate::place::parent(object)?;
    if crate::place::remote(object).is_some() {
        // No more of it fetched than may be kept, and a byte: one longer is known by that byte.
        let bytes = crate::place::read_most(&crate::place::join(&folder, &name), BESIDE_BYTES + 1).ok()?;
        return (bytes.len() as u64 <= BESIDE_BYTES).then_some(bytes);
    }
    let folder = if folder.as_os_str().is_empty() { Path::new(".").to_path_buf() } else { folder };
    let own = folder.canonicalize().ok()?;
    let at = folder.join(&name).canonicalize().ok()?;
    let meta = std::fs::metadata(&at).ok()?;
    if !at.starts_with(&own) || !meta.is_file() || meta.len() > BESIDE_BYTES {
        return None;
    }
    std::fs::read(&at).ok()
}

/// The name a line ends with: all of it, or -- after options, each with its numbers -- its last word.
fn file_named(rest: &str) -> &str {
    let rest = rest.trim();
    if rest.starts_with('-') {
        rest.rsplit(char::is_whitespace).next().unwrap_or(rest)
    } else {
        rest
    }
}

/// A picture decoded, if it is no more than `most` bytes then.
fn picture(bytes: &[u8], most: u64) -> Option<Image> {
    let mut read = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(most.min(1 << 30));
    read.limits(limits);
    let mut decoded = read.decode().ok()?;
    if decoded.width().max(decoded.height()) > PICTURE_SIDE {
        decoded = decoded.thumbnail(PICTURE_SIDE, PICTURE_SIDE);
    }
    if decoded.width() as u64 * decoded.height() as u64 * 4 > most {
        return None;
    }
    let rgba = decoded.to_rgba8();
    Some(Image { width: rgba.width(), height: rgba.height(), rgba: rgba.into_raw(), colour: true, repeat: (glow::REPEAT, glow::REPEAT) })
}

/// What an OBJ's `.mtl` files have come to so far: its materials by name, their pictures, and
/// which files and pictures were read already -- an OBJ may name its `.mtl` on every other line,
/// and a `.mtl` one picture for every material, and each is read once.
struct Look {
    materials: Vec<Material>,
    names: HashMap<String, usize>,
    images: Vec<Image>,
    files: std::collections::HashSet<String>,
    pictures: HashMap<String, Option<usize>>,
    /// How much the pictures decoded so far come to.
    picture_bytes: u64,
}

impl Look {
    fn new() -> Look {
        Look { materials: vec![plain(GREY)], names: HashMap::new(), images: Vec::new(), files: Default::default(), pictures: HashMap::new(), picture_bytes: 0 }
    }
}

/// An OBJ's materials, by name: what a `.mtl` says of colour, see-through, shine and a picture.
fn materials_of(object: &Path, file: &str, look: &mut Look) {
    if look.files.len() >= MATERIAL_FILES || !look.files.insert(file.trim().replace('\\', "/")) {
        return;
    }
    let Some(bytes) = beside(object, file) else { return };
    let text = String::from_utf8_lossy(&bytes);
    let Look { materials, names, images, pictures, picture_bytes, .. } = look;
    let mut current: Option<usize> = None;
    for line in text.lines() {
        let line = line.trim();
        let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let mut numbers = rest.split_ascii_whitespace().map(|w| number(Some(w)));
        if word == "newmtl" {
            if materials.len() >= MATERIALS {
                // No more than these: what is said next is of a material not kept.
                current = None;
                continue;
            }
            materials.push(plain(GREY));
            names.insert(rest.trim().to_string(), materials.len() - 1);
            current = Some(materials.len() - 1);
            continue;
        }
        let Some(m) = current.map(|at| &mut materials[at]) else { continue };
        match word {
            "Kd" => {
                if let (Some(Some(r)), g, b) = (numbers.next(), numbers.next().flatten(), numbers.next().flatten()) {
                    // (One number is a grey.)
                    m.base = Vec4::new(linear(r), linear(g.unwrap_or(r)), linear(b.unwrap_or(r)), m.base.w);
                }
            }
            "Ke" => {
                if let (Some(Some(r)), g, b) = (numbers.next(), numbers.next().flatten(), numbers.next().flatten()) {
                    m.emissive = Vec3::new(linear(r), linear(g.unwrap_or(r)), linear(b.unwrap_or(r)));
                }
            }
            "d" | "Tr" => {
                if let Some(Some(v)) = numbers.next() {
                    m.base.w = if word == "d" { v } else { 1.0 - v }.clamp(0.0, 1.0);
                    m.alpha = if m.base.w < 0.999 { 2 } else { 0 };
                }
            }
            // How tight the shine is, to how rough the surface: Blender's own way round.
            "Ns" => {
                if let Some(Some(v)) = numbers.next() {
                    m.rough = (1.0 - (v / 1000.0).clamp(0.0, 1.0).sqrt()).clamp(0.05, 1.0);
                }
            }
            "Pr" => {
                if let Some(Some(v)) = numbers.next() {
                    m.rough = v.clamp(0.0, 1.0);
                }
            }
            "Pm" => {
                if let Some(Some(v)) = numbers.next() {
                    m.metal = v.clamp(0.0, 1.0);
                }
            }
            "map_Kd" => {
                let name = file_named(rest).to_string();
                let at = *pictures.entry(name.clone()).or_insert_with(|| {
                    let image = beside(object, &name).and_then(|bytes| picture(&bytes, PICTURE_BYTES.saturating_sub(*picture_bytes)))?;
                    *picture_bytes += image.rgba.len() as u64;
                    images.push(image);
                    Some(images.len() - 1)
                });
                if let Some(m) = current.map(|at| &mut materials[at]) {
                    m.base_texture = at;
                }
            }
            _ => {}
        }
    }
}

/// `7`, `7/2`, `7//3` or `7/2/3`, each counted from one, or back from the end with a minus.
fn corner_of(word: &str, counts: [usize; 3]) -> Option<[Option<u32>; 3]> {
    let mut out = [None; 3];
    for (at, part) in word.split('/').take(3).enumerate() {
        if part.is_empty() {
            continue;
        }
        let n: i64 = part.parse().ok()?;
        let index = if n > 0 { n - 1 } else { counts[at] as i64 + n };
        if n == 0 || index < 0 || index >= counts[at] as i64 {
            return None;
        }
        out[at] = Some(index as u32);
    }
    out[0]?;
    Some(out)
}

#[derive(Default)]
struct Group {
    triangles: Vec<[u32; 3]>,
    normals: Vec<[[f32; 3]; 3]>,
    uvs: Vec<[[f32; 2]; 3]>,
    colours: Vec<[[f32; 4]; 3]>,
    without_normals: bool,
    with_uvs: bool,
}

pub fn obj(path: &Path, bytes: &[u8]) -> Result<Scene, String> {
    let text = String::from_utf8_lossy(bytes);
    let mut positions: Vec<[f32; 3]> = Vec::new();
    let mut colours: Vec<[f32; 4]> = Vec::new();
    let mut coloured = false;
    let mut normals: Vec<[f32; 3]> = Vec::new();
    let mut uvs: Vec<[f32; 2]> = Vec::new();
    let mut look = Look::new();
    let mut groups: Vec<Group> = vec![Group::default()];
    let mut by_material: HashMap<usize, usize> = HashMap::from([(0, 0)]);
    let mut group = 0;
    let mut total = 0usize;
    let mut face: Vec<[Option<u32>; 3]> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        match word {
            "v" => {
                let mut n = rest.split_ascii_whitespace().map(|w| number(Some(w)));
                let (Some(Some(x)), Some(Some(y)), Some(Some(z))) = (n.next(), n.next(), n.next()) else {
                    return Err("it is not a well-formed OBJ file".into());
                };
                positions.push([x, y, z]);
                // Three more numbers are the corner's colour, as scanners and sculpting programs write it.
                match (n.next().flatten(), n.next().flatten(), n.next().flatten()) {
                    (Some(r), Some(g), Some(b)) => {
                        coloured = true;
                        colours.push([linear(r), linear(g), linear(b), 1.0]);
                    }
                    _ => colours.push([1.0; 4]),
                }
            }
            "vn" => {
                let mut n = rest.split_ascii_whitespace().map(|w| number(Some(w)).unwrap_or(0.0));
                let normal = Vec3::new(n.next().unwrap_or(0.0), n.next().unwrap_or(0.0), n.next().unwrap_or(0.0));
                normals.push(normal.try_normalize().unwrap_or(Vec3::Y).to_array());
            }
            "vt" => {
                let mut n = rest.split_ascii_whitespace().map(|w| number(Some(w)).unwrap_or(0.0));
                // A picture's rows are counted from the bottom in an OBJ, from the top here.
                uvs.push([n.next().unwrap_or(0.0), 1.0 - n.next().unwrap_or(0.0)]);
            }
            "f" => {
                face.clear();
                let counts = [positions.len(), uvs.len(), normals.len()];
                for word in rest.split_ascii_whitespace() {
                    match corner_of(word, counts) {
                        Some(corner) => face.push(corner),
                        None => {
                            face.clear();
                            break;
                        }
                    }
                }
                // Any more corners than three: a fan from the first.
                let g = &mut groups[group];
                for at in 1..face.len().saturating_sub(1) {
                    total += 1;
                    if total > TRIANGLES {
                        return Err(format!("it has more than {} million triangles", TRIANGLES / 1_000_000));
                    }
                    let three = [face[0], face[at], face[at + 1]];
                    g.triangles.push(three.map(|c| c[0].unwrap_or(0)));
                    g.with_uvs |= three.iter().any(|c| c[1].is_some());
                    g.uvs.push(three.map(|c| c[1].map_or([0.0, 0.0], |i| uvs[i as usize])));
                    g.without_normals |= three.iter().any(|c| c[2].is_none());
                    g.normals.push(three.map(|c| c[2].map_or([0.0, 1.0, 0.0], |i| normals[i as usize])));
                    g.colours.push(three.map(|c| colours[c[0].unwrap_or(0) as usize]));
                }
            }
            "mtllib" => materials_of(path, file_named(rest), &mut look),
            "usemtl" => {
                let material = look.names.get(rest.trim()).copied().unwrap_or(0);
                group = *by_material.entry(material).or_insert_with(|| {
                    groups.push(Group::default());
                    groups.len() - 1
                });
            }
            _ => {}
        }
    }
    let mut bounds = Bounds::new();
    let mut pieces = Vec::new();
    let mut material_of = vec![0; groups.len()];
    for (&material, &at) in &by_material {
        material_of[at] = material;
    }
    for (at, g) in groups.into_iter().enumerate() {
        let surface = Surface {
            triangles: g.triangles,
            normals: (!g.without_normals).then_some(g.normals),
            uvs: g.with_uvs.then_some(g.uvs),
            colours: coloured.then_some(g.colours),
        };
        pieces.extend(piece(&positions, &surface, material_of[at], Mat4::IDENTITY, &mut bounds));
    }
    scene(pieces, look.materials, look.images, bounds)
}

// MARK: 3MF

/// A zip, as much of one as a 3MF is: its list of files, each stored or deflated.
struct Zip<'a> {
    bytes: &'a [u8],
    /// Name (lower case, no leading slash), method, packed size, where its header is.
    files: Vec<(String, u16, usize, usize)>,
}

fn u16_at(bytes: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?) as usize)
}

fn u32_at(bytes: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?) as usize)
}

fn part_name(name: &str) -> String {
    name.trim().trim_start_matches('/').replace('\\', "/").to_ascii_lowercase()
}

impl<'a> Zip<'a> {
    fn open(bytes: &'a [u8]) -> Option<Zip<'a>> {
        // Its end: the last "PK\5\6", which a comment of up to 64 KB may follow.
        let from = bytes.len().saturating_sub(22 + 65_535);
        let end = (from..=bytes.len().checked_sub(22)?).rev().find(|&at| bytes[at..at + 4] == [0x50, 0x4B, 0x05, 0x06])?;
        let count = u16_at(bytes, end + 10)?;
        let mut at = u32_at(bytes, end + 16)?;
        // (0xFFFF and 0xFFFFFFFF say "see the 64-bit list": files over 4 GB, which are not read.)
        if count == 0xFFFF || at == 0xFFFF_FFFF {
            return None;
        }
        let mut files = Vec::with_capacity(count);
        for _ in 0..count {
            if bytes.get(at..at + 4)? != [0x50, 0x4B, 0x01, 0x02] {
                return None;
            }
            let method = u16_at(bytes, at + 10)? as u16;
            let packed = u32_at(bytes, at + 20)?;
            let (name, extra, comment) = (u16_at(bytes, at + 28)?, u16_at(bytes, at + 30)?, u16_at(bytes, at + 32)?);
            let header = u32_at(bytes, at + 42)?;
            let text = String::from_utf8_lossy(bytes.get(at + 46..at + 46 + name)?);
            files.push((part_name(&text), method, packed, header));
            at += 46 + name + extra + comment;
        }
        Some(Zip { bytes, files })
    }

    /// One of its files, unpacked as it is read and never more than `most` bytes of it.
    fn read(&self, name: &str, most: u64) -> Option<Box<dyn BufRead + 'a>> {
        let name = part_name(name);
        let &(_, method, packed, header) = self.files.iter().find(|f| f.0 == name)?;
        if self.bytes.get(header..header + 4)? != [0x50, 0x4B, 0x03, 0x04] {
            return None;
        }
        let data = header + 30 + u16_at(self.bytes, header + 26)? + u16_at(self.bytes, header + 28)?;
        let packed = self.bytes.get(data..data.checked_add(packed)?)?;
        match method {
            0 => Some(Box::new(packed.take(most))),
            8 => Some(Box::new(BufReader::with_capacity(1 << 16, flate2::read::DeflateDecoder::new(packed).take(most)))),
            _ => None,
        }
    }
}

/// Twelve numbers, a row at a time, for points written as rows: the last three are where it goes.
fn transform_of(text: &str) -> Mat4 {
    let n: Vec<f32> = text.split_ascii_whitespace().filter_map(|w| number(Some(w))).collect();
    if n.len() != 12 {
        return Mat4::IDENTITY;
    }
    Mat4::from_cols_array(&[n[0], n[1], n[2], 0.0, n[3], n[4], n[5], 0.0, n[6], n[7], n[8], 0.0, n[9], n[10], n[11], 1.0])
}

/// `#RRGGBB` or `#RRGGBBAA`. Drawn solid: a printer's material is not glass for being listed so.
fn colour_of(text: &str) -> [f32; 4] {
    let hex = text.trim().trim_start_matches('#');
    let part = |at: usize| hex.get(at..at + 2).and_then(|h| u8::from_str_radix(h, 16).ok()).map(|v| linear(v as f32 / 255.0));
    match (part(0), part(2), part(4)) {
        (Some(r), Some(g), Some(b)) => [r, g, b, 1.0],
        _ => [1.0; 4],
    }
}

const NONE: u32 = u32::MAX;

#[derive(Default)]
struct Object {
    positions: Vec<[f32; 3]>,
    triangles: Vec<[u32; 3]>,
    /// Each triangle's colour group and its three corners' places in it; `NONE` for the object's own.
    properties: Vec<(u32, [u32; 3])>,
    any_property: bool,
    group: u32,
    index: u32,
    /// Other objects it is made of: the part they are in, their number, where they go.
    components: Vec<(String, u32, Mat4)>,
    drawn: bool,
}

#[derive(Default)]
struct Parts {
    objects: HashMap<(String, u32), Object>,
    colours: HashMap<(String, u32), Vec<[f32; 4]>>,
    /// Pictures by their number: the file, and how each goes on past its sides.
    textures: HashMap<(String, u32), (String, (u32, u32))>,
    /// Places in a picture by their group's number: which picture, and where in it.
    coordinates: HashMap<(String, u32), (u32, Vec<[f32; 2]>)>,
    items: Vec<(String, u32, Mat4)>,
    /// Parts named and not yet read, and every part named so far: each is wanted once.
    wanted: Vec<String>,
    named: std::collections::HashSet<String>,
    triangles: usize,
    /// How many corners, colours (places in pictures too) and components have been read, in all the parts.
    corners: usize,
    colours_read: usize,
    components: usize,
}

/// What is said of a 3MF whose objects are more than can be gone through.
fn never_ends() -> String {
    "its objects never end: one is inside itself, or they are shared over and over".into()
}

impl Parts {
    /// One model part, read as it comes: a plate of objects is a hundred megabytes of text often
    /// enough, and none of it is kept but the numbers.
    fn read(&mut self, part: &str, from: impl BufRead) -> Result<(), String> {
        use quick_xml::events::Event;
        let malformed = || "it is not a well-formed 3MF file".to_string();
        let mut reader = quick_xml::Reader::from_reader(from.take(BETWEEN_TAGS));
        let mut buffer = Vec::new();
        let mut object: Option<(u32, Object)> = None;
        let mut group: Option<(u32, Vec<[f32; 4]>)> = None;
        let mut places: Option<(u32, (u32, Vec<[f32; 2]>))> = None;
        loop {
            // As much again for each: one that runs out is one that ends in the middle.
            reader.get_mut().set_limit(BETWEEN_TAGS);
            let event = reader.read_event_into(&mut buffer).map_err(|_| malformed())?;
            let (start, empty) = match &event {
                Event::Start(e) => (e, false),
                Event::Empty(e) => (e, true),
                Event::End(e) => {
                    match e.local_name().as_ref() {
                        b"object" => {
                            if let Some((id, o)) = object.take() {
                                self.objects.insert((part.to_string(), id), o);
                            }
                        }
                        b"basematerials" | b"colorgroup" => {
                            if let Some((id, g)) = group.take() {
                                self.colours.insert((part.to_string(), id), g);
                            }
                        }
                        b"texture2dgroup" => {
                            if let Some((id, g)) = places.take() {
                                self.coordinates.insert((part.to_string(), id), g);
                            }
                        }
                        _ => {}
                    }
                    buffer.clear();
                    continue;
                }
                // Out of what one may be, not at the part's end.
                Event::Eof if reader.get_ref().limit() == 0 => return Err(malformed()),
                Event::Eof => break,
                Event::Text(_) if reader.get_ref().limit() == 0 => return Err(malformed()),
                _ => {
                    buffer.clear();
                    continue;
                }
            };
            let name = start.local_name();
            let mut attributes = start.attributes();
            attributes.with_checks(false);
            let mut said = |mut each: &mut dyn FnMut(&[u8], &str)| {
                for a in attributes.by_ref().flatten() {
                    each(a.key.local_name().as_ref(), std::str::from_utf8(&a.value).unwrap_or(""));
                }
                let _ = &mut each;
            };
            match name.as_ref() {
                b"vertex" => {
                    let mut p = [f32::NAN; 3];
                    said(&mut |key, value| match key {
                        b"x" => p[0] = number(Some(value)).unwrap_or(f32::NAN),
                        b"y" => p[1] = number(Some(value)).unwrap_or(f32::NAN),
                        b"z" => p[2] = number(Some(value)).unwrap_or(f32::NAN),
                        _ => {}
                    });
                    if p.iter().any(|v| v.is_nan()) {
                        return Err(malformed());
                    }
                    if let Some((_, o)) = &mut object {
                        self.corners += 1;
                        if self.corners > CORNERS {
                            return Err(format!("it has more than {} million corners", CORNERS / 1_000_000));
                        }
                        o.positions.push(p);
                    }
                }
                b"triangle" => {
                    let mut v = [NONE; 3];
                    let mut pid = NONE;
                    let mut p = [NONE; 3];
                    said(&mut |key, value| {
                        let n = value.trim().parse().unwrap_or(NONE);
                        match key {
                            b"v1" => v[0] = n,
                            b"v2" => v[1] = n,
                            b"v3" => v[2] = n,
                            b"pid" => pid = n,
                            b"p1" => p[0] = n,
                            b"p2" => p[1] = n,
                            b"p3" => p[2] = n,
                            _ => {}
                        }
                    });
                    if let Some((_, o)) = &mut object {
                        self.triangles += 1;
                        if self.triangles > TRIANGLES {
                            return Err(format!("it has more than {} million triangles", TRIANGLES / 1_000_000));
                        }
                        // (Its corners are checked against the vertices when it is drawn: a
                        // file may list its triangles first.)
                        o.any_property |= p[0] != NONE;
                        // One colour for all three corners unless each is given its own.
                        o.properties.push((pid, [p[0], if p[1] == NONE { p[0] } else { p[1] }, if p[2] == NONE { p[0] } else { p[2] }]));
                        o.triangles.push(v);
                    }
                }
                b"object" => {
                    let mut id = NONE;
                    let mut o = Object { group: NONE, index: NONE, drawn: true, ..Default::default() };
                    said(&mut |key, value| match key {
                        b"id" => id = value.trim().parse().unwrap_or(NONE),
                        b"pid" => o.group = value.trim().parse().unwrap_or(NONE),
                        b"pindex" => o.index = value.trim().parse().unwrap_or(NONE),
                        // What holds the print up, and what is there for the slicer alone, is not the object.
                        b"type" => o.drawn = !matches!(value.trim(), "support" | "other"),
                        _ => {}
                    });
                    // (An object with nothing in it is a few bytes of the file and a few
                    // hundred here: a file of nothing but those is not kept.)
                    if self.objects.len() >= OBJECTS {
                        return Err(format!("it has more than {} million objects", OBJECTS / 1_000_000));
                    }
                    if empty {
                        self.objects.insert((part.to_string(), id), o);
                    } else {
                        object = Some((id, o));
                    }
                }
                b"component" | b"item" => {
                    let mut id = NONE;
                    let mut to = Mat4::IDENTITY;
                    let mut other = part.to_string();
                    said(&mut |key, value| match key {
                        b"objectid" => id = value.trim().parse().unwrap_or(NONE),
                        b"transform" => to = transform_of(value),
                        b"path" => other = part_name(value),
                        _ => {}
                    });
                    if other != part && self.named.insert(other.clone()) {
                        self.wanted.push(other.clone());
                    }
                    // No more of either than are gone through when it is built: more is a file
                    // that would be refused then, after every one of them had been kept.
                    if name.as_ref() == b"item" {
                        if self.items.len() >= NODE_VISITS {
                            return Err(never_ends());
                        }
                        self.items.push((other, id, to));
                    } else if let Some((_, o)) = &mut object {
                        self.components += 1;
                        if self.components > NODE_VISITS {
                            return Err(never_ends());
                        }
                        o.components.push((other, id, to));
                    }
                }
                b"basematerials" | b"colorgroup" => {
                    let mut id = NONE;
                    said(&mut |key, value| {
                        if key == b"id" {
                            id = value.trim().parse().unwrap_or(NONE);
                        }
                    });
                    if !empty {
                        group = Some((id, Vec::new()));
                    }
                }
                b"base" | b"color" => {
                    let mut colour = [1.0; 4];
                    said(&mut |key, value| {
                        if key == b"displaycolor" || key == b"color" {
                            colour = colour_of(value);
                        }
                    });
                    if let Some((_, g)) = &mut group {
                        self.colours_read += 1;
                        if self.colours_read > CORNERS {
                            return Err(format!("it has more than {} million colours", CORNERS / 1_000_000));
                        }
                        g.push(colour);
                    }
                }
                b"texture2d" => {
                    let mut id = NONE;
                    let mut file = String::new();
                    let mut past = (glow::REPEAT, glow::REPEAT);
                    // (What is past a picture that does not go on is not said how to be drawn by
                    // a renderer with one material a corner: as its side is.)
                    let style = |value: &str| match value.trim() {
                        "mirror" => glow::MIRRORED_REPEAT,
                        "clamp" | "none" => glow::CLAMP_TO_EDGE,
                        _ => glow::REPEAT,
                    };
                    said(&mut |key, value| match key {
                        b"id" => id = value.trim().parse().unwrap_or(NONE),
                        b"path" => file = part_name(value),
                        b"tilestyleu" => past.0 = style(value),
                        b"tilestylev" => past.1 = style(value),
                        _ => {}
                    });
                    if self.textures.len() < MATERIALS {
                        self.textures.insert((part.to_string(), id), (file, past));
                    }
                }
                b"texture2dgroup" => {
                    let (mut id, mut texture) = (NONE, NONE);
                    said(&mut |key, value| match key {
                        b"id" => id = value.trim().parse().unwrap_or(NONE),
                        b"texid" => texture = value.trim().parse().unwrap_or(NONE),
                        _ => {}
                    });
                    if !empty {
                        places = Some((id, (texture, Vec::new())));
                    }
                }
                b"tex2coord" => {
                    let mut at = [0.0; 2];
                    said(&mut |key, value| match key {
                        b"u" => at[0] = number(Some(value)).unwrap_or(0.0),
                        // (Counted from the picture's foot, and drawn from its head.)
                        b"v" => at[1] = 1.0 - number(Some(value)).unwrap_or(0.0),
                        _ => {}
                    });
                    if let Some((_, (_, g))) = &mut places {
                        self.colours_read += 1;
                        if self.colours_read > CORNERS {
                            return Err(format!("it has more than {} million colours", CORNERS / 1_000_000));
                        }
                        g.push(at);
                    }
                }
                _ => {}
            }
            buffer.clear();
        }
        Ok(())
    }
}

/// A 3MF's pictures as its triangles ask for them, each read once, and a material for each.
struct Pictures {
    materials: Vec<Material>,
    images: Vec<Image>,
    /// The material of each picture, by its file and how it goes on past its sides; none for one
    /// that is not there, is no picture, or is past what is kept of them.
    read: HashMap<(String, (u32, u32)), Option<usize>>,
    bytes: u64,
}

impl Pictures {
    fn material(&mut self, zip: &Zip, texture: &(String, (u32, u32))) -> Option<usize> {
        if let Some(read) = self.read.get(texture) {
            return *read;
        }
        let read = || {
            let mut packed = Vec::new();
            zip.read(&texture.0, BESIDE_BYTES)?.read_to_end(&mut packed).ok()?;
            picture(&packed, PICTURE_BYTES.saturating_sub(self.bytes))
        };
        let material = read().map(|image| {
            self.bytes += image.rgba.len() as u64;
            self.images.push(Image { repeat: texture.1, ..image });
            self.materials.push(Material { base_texture: Some(self.images.len() - 1), ..plain(Vec4::ONE) });
            self.materials.len() - 1
        });
        self.read.insert(texture.clone(), material);
        material
    }
}

pub fn threemf(bytes: &[u8]) -> Result<Scene, String> {
    let malformed = || "it is not a well-formed 3MF file".to_string();
    let zip = Zip::open(bytes).ok_or_else(malformed)?;
    // Which part is the model is said in the package's relationships; "3D/3dmodel.model" by custom.
    let mut root = None;
    if let Some(mut rels) = zip.read("_rels/.rels", 1 << 20) {
        let mut text = String::new();
        let _ = rels.read_to_string(&mut text);
        for tag in text.split('<').filter(|t| t.starts_with("Relationship") && t.contains("3dmodel")) {
            let target = tag.split("Target=").nth(1).and_then(|t| t.get(1..)).and_then(|t| t.split(['"', '\'']).next());
            root = target.map(part_name).filter(|t| zip.files.iter().any(|f| &f.0 == t));
        }
    }
    let root = root
        .or_else(|| zip.files.iter().map(|f| f.0.clone()).find(|n| n == "3d/3dmodel.model"))
        .or_else(|| zip.files.iter().map(|f| f.0.clone()).find(|n| n.ends_with(".model")))
        .ok_or_else(malformed)?;
    let mut parts = Parts::default();
    let mut read: Vec<String> = Vec::new();
    let mut left = UNPACKED_BYTES;
    parts.named.insert(root.clone());
    parts.wanted.push(root.clone());
    while let Some(part) = parts.wanted.pop() {
        if read.len() >= MODEL_PARTS {
            return Err("it is in too many parts".into());
        }
        read.push(part.clone());
        // (A part that is named and not there is objects that are not drawn, not a file refused.)
        let Some(from) = zip.read(&part, left) else { continue };
        let mut counted = Counted { from, read: 0 };
        parts.read(&part, &mut counted)?;
        left = left.saturating_sub(counted.read);
        if left == 0 {
            return Err("it unpacks to more than SpatiLoupe reads".into());
        }
    }
    // Everything the build lists, each object where its item and the objects it is part of put it.
    let mut bounds = Bounds::new();
    let mut pieces = Vec::new();
    let mut stack: Vec<(String, u32, Mat4, usize)> = parts.items.iter().map(|(part, id, to)| (part.clone(), *id, *to, 0)).collect();
    // (A file with nothing built is every object that no other is made of, as it lies.)
    if stack.is_empty() {
        let inside: std::collections::HashSet<(&str, u32)> = parts.objects.values().flat_map(|o| o.components.iter().map(|c| (c.0.as_str(), c.1))).collect();
        stack = parts.objects.keys().filter(|key| !inside.contains(&(key.0.as_str(), key.1))).map(|(part, id)| (part.clone(), *id, Mat4::IDENTITY, 0)).collect();
    }
    let mut visits = 0;
    let mut drawn = 0usize;
    let mut pictures = Pictures { materials: vec![plain(GREY), plain(Vec4::ONE)], images: Vec::new(), read: HashMap::new(), bytes: 0 };
    while let Some((part, id, to, depth)) = stack.pop() {
        visits += 1;
        if depth > NODE_DEPTH || visits > NODE_VISITS {
            return Err(never_ends());
        }
        let Some(object) = parts.objects.get(&(part.clone(), id)) else { continue };
        for (other, id, inner) in &object.components {
            // (Every one put by is to be visited: more than are, and it never ends.)
            if visits + stack.len() > NODE_VISITS {
                return Err(never_ends());
            }
            // Points are rows in a 3MF: the component's own placing first, then its holder's.
            stack.push((other.clone(), *id, to * *inner, depth + 1));
        }
        if !object.drawn || object.triangles.is_empty() {
            continue;
        }
        drawn += object.triangles.len();
        if drawn > TRIANGLES {
            return Err(format!("it has more than {} million triangles", TRIANGLES / 1_000_000));
        }
        let count = object.positions.len() as u32;
        let kept: Vec<usize> = (0..object.triangles.len()).filter(|&at| object.triangles[at].iter().all(|&v| v < count)).collect();
        let colour = |group: u32, index: u32| -> Option<[f32; 4]> { parts.colours.get(&(part.clone(), group))?.get(index as usize).copied() };
        let own = colour(object.group, object.index);
        // The triangles with a picture on them, by its material, each with its corners' places in it.
        let mut pictured: std::collections::BTreeMap<usize, Vec<(usize, [[f32; 2]; 3])>> = Default::default();
        let mut rest: Vec<usize> = Vec::new();
        for (nth, &at) in kept.iter().enumerate() {
            let (group, places) = object.properties[at];
            // (One with no places of its own has the object's.)
            let (group, places) = if places[0] == NONE { (object.group, [object.index; 3]) } else { (if group == NONE { object.group } else { group }, places) };
            let on = parts.coordinates.get(&(part.clone(), group)).and_then(|(texture, all)| {
                let [a, b, c] = places.map(|place| all.get(place as usize).copied());
                let uvs = [a?, b?, c?];
                Some((pictures.material(&zip, parts.textures.get(&(part.clone(), *texture))?)?, uvs))
            });
            match on {
                Some((material, uvs)) => pictured.entry(material).or_default().push((nth, uvs)),
                None => rest.push(nth),
            }
        }
        let triangles: Vec<[u32; 3]> = kept.iter().map(|&at| object.triangles[at]).collect();
        // Smooth over where one picture ends and another begins: the surface goes on.
        let normals = (pictured.len() + usize::from(!rest.is_empty()) > 1).then(|| creased_normals(&object.positions, &triangles));
        let normals_of = |some: &mut dyn Iterator<Item = usize>| normals.as_ref().map(|all| some.map(|nth| all[nth]).collect());
        for (material, on) in pictured {
            let surface = Surface {
                triangles: on.iter().map(|&(nth, _)| triangles[nth]).collect(),
                normals: normals_of(&mut on.iter().map(|&(nth, _)| nth)),
                uvs: Some(on.iter().map(|&(_, uvs)| uvs).collect()),
                colours: None,
            };
            pieces.extend(piece(&object.positions, &surface, material, bed_up() * to, &mut bounds));
        }
        let colours = (own.is_some() || object.any_property).then(|| {
            rest.iter()
                .map(|&nth| kept[nth])
                .map(|at| {
                    let (group, places) = object.properties[at];
                    let group = if group == NONE { object.group } else { group };
                    places.map(|place| (if place == NONE { None } else { colour(group, place) }).or(own).unwrap_or(GREY.to_array()))
                })
                .collect()
        });
        let surface = Surface { triangles: rest.iter().map(|&nth| triangles[nth]).collect(), normals: normals_of(&mut rest.iter().copied()), uvs: None, colours };
        // A colour is given by the corners; where there is none the material's grey shows.
        let material = if surface.colours.is_some() { 1 } else { 0 };
        pieces.extend(piece(&object.positions, &surface, material, bed_up() * to, &mut bounds));
    }
    scene(pieces, pictures.materials, pictures.images, bounds)
}

/// How much has been read through it.
struct Counted<R> {
    from: R,
    read: u64,
}

impl<R: Read> Read for Counted<R> {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        let n = self.from.read(into)?;
        self.read += n as u64;
        Ok(n)
    }
}

impl<R: BufRead> BufRead for Counted<R> {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        self.from.fill_buf()
    }

    fn consume(&mut self, amount: usize) {
        self.read += amount as u64;
        self.from.consume(amount);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cube from 0 to `side`, two triangles a face, wound to face out.
    fn cube(side: f32) -> Vec<[[f32; 3]; 3]> {
        let s = side;
        let corners = [[0.0, 0.0, 0.0], [s, 0.0, 0.0], [s, s, 0.0], [0.0, s, 0.0], [0.0, 0.0, s], [s, 0.0, s], [s, s, s], [0.0, s, s]];
        let faces = [[0, 3, 2, 1], [4, 5, 6, 7], [0, 1, 5, 4], [2, 3, 7, 6], [1, 2, 6, 5], [3, 0, 4, 7]];
        faces.iter().flat_map(|f| [[corners[f[0]], corners[f[1]], corners[f[2]]], [corners[f[0]], corners[f[2]], corners[f[3]]]]).collect()
    }

    fn binary_stl(triangles: &[[[f32; 3]; 3]]) -> Vec<u8> {
        // (Named as a written one begins, which a binary one may be.)
        let mut out = b"solid cube".to_vec();
        out.resize(80, b' ');
        out.extend((triangles.len() as u32).to_le_bytes());
        for t in triangles {
            out.extend([0u8; 12]);
            out.extend(t.iter().flatten().flat_map(|v| v.to_le_bytes()));
            out.extend([0u8; 2]);
        }
        out
    }

    fn written_stl(triangles: &[[[f32; 3]; 3]]) -> String {
        let mut out = String::from("solid cube\n");
        for t in triangles {
            out += " facet normal 0 0 0\n  outer loop\n";
            for p in t {
                out += &format!("   vertex {} {:e} {}\n", p[0], p[1], p[2]);
            }
            out += "  endloop\n endfacet\n";
        }
        out + "endsolid cube\n"
    }

    /// Every corner's normal, in the order drawn.
    fn normals(scene: &Scene) -> Vec<Vec3> {
        scene.pieces.iter().flat_map(|p| p.vertices.chunks_exact(16).map(|v| p.world.transform_vector3(Vec3::new(v[3], v[4], v[5])))).collect()
    }

    #[test]
    fn an_stl_is_read_binary_or_written_and_stands_on_its_bed() {
        for bytes in [binary_stl(&cube(2.0)), written_stl(&cube(2.0)).into_bytes()] {
            let scene = stl(&bytes).unwrap();
            assert_eq!(scene.triangles, 12);
            // Eight places, each with three faces meeting square: three normals each.
            assert_eq!(scene.pieces[0].vertices.len() / 16, 24);
            // z up in the file is y up here: the cube is from the floor to 2 above it.
            assert!((scene.floor - 0.0).abs() < 1e-5 && (scene.centre - Vec3::new(1.0, 1.0, -1.0)).length() < 1e-5, "{:?}", scene.centre);
            // A cube's faces are flat: every normal along one axis, and facing out of it.
            for (n, v) in normals(&scene).iter().zip(scene.pieces[0].vertices.chunks_exact(16)) {
                assert!((n.abs().max_element() - 1.0).abs() < 1e-3, "{n:?}");
                let at = scene.pieces[0].world.transform_point3(Vec3::new(v[0], v[1], v[2]));
                assert!(n.dot(at - scene.centre) > 0.0);
            }
        }
        assert!(stl(b"solid nothing\nendsolid nothing\n").is_err());
        assert!(stl(&binary_stl(&cube(1.0))[..200]).is_err());
        assert!(stl(b"").is_err());
    }

    #[test]
    fn an_stl_with_corners_too_far_apart_to_measure_is_refused_in_words() {
        // Numbers a float holds, further apart than one holds: once a radius that was not a
        // number, and an empty window.
        let far = [[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]], [[3e38, 0.0, 0.0], [3e38, 1.0, 0.0], [-3e38, 0.0, 1.0]]];
        assert_eq!(stl(&binary_stl(&far)).map(|s| s.triangles), Err("it is too large to show".to_string()));
    }

    #[test]
    fn a_round_surface_is_smooth_and_its_ends_are_flat() {
        // A cylinder of 32 sides round z, with a lid.
        let mut triangles = Vec::new();
        let at = |i: usize, z: f32| {
            let a = (i % 32) as f32 / 32.0 * std::f32::consts::TAU;
            [a.cos(), a.sin(), z]
        };
        for i in 0..32 {
            triangles.push([at(i, 0.0), at(i + 1, 0.0), at(i + 1, 1.0)]);
            triangles.push([at(i, 0.0), at(i + 1, 1.0), at(i, 1.0)]);
            triangles.push([[0.0, 0.0, 1.0], at(i, 1.0), at(i + 1, 1.0)]);
        }
        let scene = stl(&binary_stl(&triangles)).unwrap();
        for v in scene.pieces[0].vertices.chunks_exact(16) {
            let (p, n) = (Vec3::new(v[0], v[1], v[2]), Vec3::new(v[3], v[4], v[5]));
            // Up, on the lid; straight out from the middle, on the side: not something between.
            let out = Vec3::new(p.x, p.y, 0.0).normalize_or_zero();
            assert!((n - Vec3::Z).length() < 1e-3 || (n - out).length() < 1e-2, "{p:?} {n:?}");
        }
        // The rim's places have two normals each, the rest one.
        assert_eq!(scene.pieces[0].vertices.len() / 16, 32 + 32 * 2 + 1);
    }

    fn folder(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("spatiloupe-mesh-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn an_obj_is_read_with_its_materials_and_nothing_from_elsewhere() {
        let dir = folder("obj");
        std::fs::create_dir_all(dir.join("object/look")).unwrap();
        let object = dir.join("object");
        std::fs::write(dir.join("outside.mtl"), "newmtl red\nKd 0 0 1\n").unwrap();
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255])).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        std::fs::write(object.join("look/red.png"), &png).unwrap();
        std::fs::write(object.join("look.mtl"), "newmtl red\nKd 1 0 0\nd 0.5\nnewmtl pictured\nmap_Kd -s 1 1 1 look\\red.png\n").unwrap();
        // A square of four corners (a fan of two), then a triangle counted back from the end.
        let text = "mtllib look.mtl\nv 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nvt 0 0\nvt 1 0\nvt 1 1\nvn 0 0 1\n\
                    usemtl red\nf 1/1/1 2/2/1 3/3/1 4/1/1\nusemtl pictured\nf -4/1 -3/2 -2/3\nusemtl nobody\nf 1 2 3\nf 1 2 99\n";
        std::fs::write(object.join("square.obj"), text).unwrap();
        let scene = obj(&object.join("square.obj"), text.as_bytes()).unwrap();
        assert_eq!(scene.triangles, 4);
        assert_eq!(scene.pieces.len(), 3);
        let red = &scene.materials[scene.pieces.iter().find(|p| p.indices.len() == 6).unwrap().material];
        assert_eq!((red.base.to_array(), red.alpha), ([1.0, 0.0, 0.0, 0.5], 2));
        assert!(scene.materials.iter().any(|m| m.base_texture == Some(0)));
        assert_eq!((scene.images.len(), scene.images[0].width, &scene.images[0].rgba[..4]), (1, 2, &[255, 0, 0, 255][..]));
        // Materials named outside its folder are not read: grey, and still drawn.
        for elsewhere in ["../outside.mtl", &dir.join("outside.mtl").to_string_lossy(), "/dev/zero"] {
            let text = format!("mtllib {elsewhere}\nv 0 0 0\nv 1 0 0\nv 1 1 0\nusemtl red\nf 1 2 3\n");
            let scene = obj(&object.join("square.obj"), text.as_bytes()).unwrap();
            assert_eq!((scene.triangles, scene.materials.len()), (1, 1), "{elsewhere}");
        }
        assert!(obj(&object.join("square.obj"), b"v 0 0 0\n").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A zip of these files, deflated or stored.
    fn zipped(files: &[(&str, &str)], deflate: bool) -> Vec<u8> {
        zipped_bytes(&files.iter().map(|(name, text)| (*name, text.as_bytes())).collect::<Vec<_>>(), deflate)
    }

    fn zipped_bytes(files: &[(&str, &[u8])], deflate: bool) -> Vec<u8> {
        use std::io::Write;
        let mut out = Vec::new();
        let mut list = Vec::new();
        for (name, text) in files {
            let packed = if deflate {
                let mut e = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
                e.write_all(text).unwrap();
                e.finish().unwrap()
            } else {
                text.to_vec()
            };
            let at = out.len() as u32;
            let method: u16 = if deflate { 8 } else { 0 };
            out.extend([0x50, 0x4B, 0x03, 0x04, 20, 0, 0, 0]);
            out.extend(method.to_le_bytes());
            out.extend([0u8; 8]);
            out.extend((packed.len() as u32).to_le_bytes());
            out.extend((text.len() as u32).to_le_bytes());
            out.extend((name.len() as u16).to_le_bytes());
            out.extend([0u8; 2]);
            out.extend(name.as_bytes());
            out.extend(&packed);
            list.extend([0x50, 0x4B, 0x01, 0x02, 20, 0, 20, 0, 0, 0]);
            list.extend(method.to_le_bytes());
            list.extend([0u8; 8]);
            list.extend((packed.len() as u32).to_le_bytes());
            list.extend((text.len() as u32).to_le_bytes());
            list.extend((name.len() as u16).to_le_bytes());
            list.extend([0u8; 12]);
            list.extend(at.to_le_bytes());
            list.extend(name.as_bytes());
        }
        let at = out.len() as u32;
        out.extend(&list);
        out.extend([0x50, 0x4B, 0x05, 0x06, 0, 0, 0, 0]);
        out.extend((files.len() as u16).to_le_bytes());
        out.extend((files.len() as u16).to_le_bytes());
        out.extend((list.len() as u32).to_le_bytes());
        out.extend(at.to_le_bytes());
        out.extend([0u8; 2]);
        out
    }

    const RELS: &str = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Target="/3D/3dmodel.model" Id="rel0" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>"#;

    fn tetrahedron(extra: &str) -> String {
        format!(
            r#"<mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="10" y="0" z="0"/><vertex x="0" y="10" z="0"/><vertex x="0" y="0" z="10"/></vertices>
            <triangles><triangle v1="0" v2="2" v3="1"{extra}/><triangle v1="0" v2="1" v3="3"/><triangle v1="1" v2="2" v3="3"/><triangle v1="0" v2="3" v3="2"/></triangles></mesh>"#
        )
    }

    #[test]
    fn a_3mf_is_built_as_it_says_with_its_colours() {
        // One object, used twice by another, which the build places 100 along x; a slicer's
        // support beside it, which is not the object.
        let model = format!(
            r##"<?xml version="1.0" encoding="UTF-8"?>
            <model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02" xmlns:m="http://schemas.microsoft.com/3dmanufacturing/material/2015/02">
            <resources>
              <basematerials id="5"><base name="red" displaycolor="#FF0000"/><base name="blue" displaycolor="#0000FF80"/></basematerials>
              <m:colorgroup id="6"><m:color color="#00FF00"/></m:colorgroup>
              <object id="1" type="model" pid="5" pindex="1">{}</object>
              <object id="2" type="support">{}</object>
              <object id="3"><components><component objectid="1"/><component objectid="1" transform="1 0 0 0 1 0 0 0 1 0 0 50"/><component objectid="2"/></components></object>
            </resources>
            <build><item objectid="3" transform="1 0 0 0 1 0 0 0 1 100 0 0"/></build></model>"##,
            tetrahedron(r#" pid="6" p1="0""#),
            tetrahedron("")
        );
        for deflate in [false, true] {
            let scene = threemf(&zipped(&[("[Content_Types].xml", "<Types/>"), ("_rels/.rels", RELS), ("3D/3dmodel.model", &model)], deflate)).unwrap();
            assert_eq!((scene.pieces.len(), scene.triangles), (2, 8));
            // From x 100 to 110; up (z in the file, y here) from 0 to 60, the second one 50 above the first.
            assert!((scene.floor - 0.0).abs() < 1e-4, "{}", scene.floor);
            assert!((scene.centre - Vec3::new(105.0, 30.0, -5.0)).length() < 1e-3, "{:?}", scene.centre);
            // The first triangle is the colour group's green, the others the object's blue.
            let colours: Vec<[f32; 4]> = scene.pieces[0].vertices.chunks_exact(16).map(|v| [v[12], v[13], v[14], v[15]]).collect();
            assert!(colours.contains(&[0.0, 1.0, 0.0, 1.0]) && colours.contains(&[0.0, 0.0, 1.0, 1.0]) && !colours.contains(&[1.0, 0.0, 0.0, 1.0]), "{colours:?}");
        }
    }

    #[test]
    fn a_3mf_s_pictures_are_on_it_where_it_says() {
        // Red at its head and blue at its foot.
        let mut png = Vec::new();
        image::RgbaImage::from_fn(2, 2, |_, y| image::Rgba(if y == 0 { [255, 0, 0, 255] } else { [0, 0, 255, 255] })).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let model = |triangles: &str, object: &str| {
            format!(
                r##"<model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02" xmlns:m="http://schemas.microsoft.com/3dmanufacturing/material/2015/02"><resources>
                <m:texture2d id="4" path="/3D/Textures/Skin.png" contenttype="image/png" tilestyleu="clamp"/>
                <m:texture2d id="5" path="/3D/Textures/gone.png" contenttype="image/png"/>
                <m:texture2dgroup id="7" texid="4"><m:tex2coord u="0" v="0"/><m:tex2coord u="1" v="0"/><m:tex2coord u="0.5" v="1"/></m:texture2dgroup>
                <m:texture2dgroup id="8" texid="5"><m:tex2coord u="0" v="0"/></m:texture2dgroup>
                <m:colorgroup id="6"><m:color color="#00FF00"/></m:colorgroup>
                <object id="1" type="model"{object}><mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="10" y="0" z="0"/><vertex x="0" y="10" z="0"/><vertex x="0" y="0" z="10"/></vertices><triangles>{triangles}</triangles></mesh></object>
                </resources><build><item objectid="1"/></build></model>"##
            )
        };
        let read = |model: &str| threemf(&zipped_bytes(&[("_rels/.rels", RELS.as_bytes()), ("3D/3dmodel.model", model.as_bytes()), ("3D/Textures/Skin.png", &png)], true)).unwrap();
        // Two with the picture on them, one of a colour, and one whose picture is not in the file.
        let scene = read(&model(
            r#"<triangle v1="0" v2="2" v3="1" pid="7" p1="0" p2="1" p3="2"/><triangle v1="0" v2="1" v3="3" pid="7" p1="2" p2="1" p3="0"/><triangle v1="1" v2="2" v3="3" pid="6" p1="0"/><triangle v1="0" v2="3" v3="2" pid="8" p1="0"/>"#,
            "",
        ));
        assert_eq!((scene.triangles, scene.pieces.len(), scene.images.len()), (4, 2, 1));
        assert_eq!((scene.images[0].width, scene.images[0].height, scene.images[0].repeat), (2, 2, (glow::CLAMP_TO_EDGE, glow::REPEAT)));
        let on = &scene.pieces[0];
        assert_eq!((on.indices.len(), scene.materials[on.material].base_texture), (6, Some(0)));
        // The first triangle's corners: the picture's foot, left and right, and the middle of its head.
        let corner = |nth: usize| &on.vertices[on.indices[nth] as usize * 16..][..16];
        assert_eq!([0, 1, 2].map(|nth| [corner(nth)[6], corner(nth)[7]]), [[0.0, 1.0], [1.0, 1.0], [0.5, 0.0]]);
        let other = &scene.pieces[1];
        let colours: Vec<[f32; 4]> = other.vertices.chunks_exact(16).map(|v| [v[12], v[13], v[14], v[15]]).collect();
        assert!(scene.materials[other.material].base_texture.is_none() && colours.contains(&[0.0, 1.0, 0.0, 1.0]) && colours.contains(&GREY.to_array()), "{colours:?}");
        // A picture the whole object has, and one no triangle does.
        let bare = r#"<triangle v1="0" v2="2" v3="1"/><triangle v1="0" v2="1" v3="3"/>"#;
        let scene = read(&model(bare, r#" pid="7" pindex="2""#));
        assert_eq!((scene.pieces.len(), scene.materials[scene.pieces[0].material].base_texture), (1, Some(0)));
        let scene = read(&model(bare, ""));
        assert_eq!((scene.pieces.len(), scene.images.len(), scene.materials[scene.pieces[0].material].base), (1, 0, GREY));
    }

    #[test]
    fn a_3mf_in_parts_is_read_from_all_of_them_and_one_inside_itself_ends() {
        // As Bambu Studio and Orca write it: the build's object is made of one in another part.
        let root = r#"<model xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02" xmlns:p="http://schemas.microsoft.com/3dmanufacturing/production/2015/06">
            <resources><object id="2" type="model"><components><component p:path="/3D/Objects/object_1.model" objectid="1"/></components></object></resources>
            <build><item objectid="2"/></build></model>"#;
        let part = format!(r#"<model xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><resources><object id="1" type="model">{}</object></resources><build/></model>"#, tetrahedron(""));
        let scene = threemf(&zipped(&[("_rels/.rels", RELS), ("3D/3dmodel.model", root), ("3D/Objects/object_1.model", &part)], true)).unwrap();
        assert_eq!(scene.triangles, 4);
        // No colour named anywhere: the plain grey.
        assert_eq!(scene.materials[scene.pieces[0].material].base, GREY);

        let inside_itself = format!(
            r#"<model><resources><object id="1">{}</object><object id="2"><components><component objectid="1"/><component objectid="2"/></components></object></resources><build><item objectid="2"/></build></model>"#,
            tetrahedron("")
        );
        let read = threemf(&zipped(&[("3D/3dmodel.model", &inside_itself)], false)).map(|s| s.triangles);
        assert!(read.as_ref().is_err_and(|e| e.contains("never end")), "{read:?}");
        // Not a zip; a zip with no model; a model that is not XML to its end; a corner that is not there.
        assert!(threemf(b"not a zip at all, nor anything like one").is_err());
        assert!(threemf(&zipped(&[("readme.txt", "hello")], false)).is_err());
        assert!(threemf(&zipped(&[("3D/3dmodel.model", "<model><resources><object id=\"1\"><mesh><vertices><vertex x=\"0\" y=\"0\"/>")], false)).is_err());
        let astray = r#"<model><resources><object id="1"><mesh><vertices><vertex x="0" y="0" z="0"/></vertices><triangles><triangle v1="0" v2="1" v3="2"/></triangles></mesh></object></resources><build><item objectid="1"/></build></model>"#;
        assert!(threemf(&zipped(&[("3D/3dmodel.model", astray)], false)).is_err());
    }

    #[test]
    fn a_3mf_of_endless_items_objects_or_parts_is_refused_before_they_are_kept() {
        let object = format!(r#"<object id="1">{}</object>"#, tetrahedron(""));
        // More items than are ever gone through.
        let items = format!(r#"<model><resources>{object}</resources><build>{}</build></model>"#, r#"<item objectid="1"/>"#.repeat(NODE_VISITS + 1));
        let read = threemf(&zipped(&[("3D/3dmodel.model", &items)], true)).map(|s| s.triangles);
        assert!(read.as_ref().is_err_and(|e| e.contains("never end")), "{read:?}");
        // And components, in one object or over many.
        let components = format!(r#"<model><resources>{object}<object id="2"><components>{}</components></object></resources><build><item objectid="2"/></build></model>"#, r#"<component objectid="1"/>"#.repeat(NODE_VISITS + 1));
        let read = threemf(&zipped(&[("3D/3dmodel.model", &components)], true)).map(|s| s.triangles);
        assert!(read.as_ref().is_err_and(|e| e.contains("never end")), "{read:?}");
        // Objects with nothing in them, a million and one.
        let objects: String = (0..=OBJECTS).map(|id| format!(r#"<object id="{id}"/>"#)).collect();
        let empty = format!(r#"<model><resources>{objects}</resources><build/></model>"#);
        let read = threemf(&zipped(&[("3D/3dmodel.model", &empty)], true)).map(|s| s.triangles);
        assert!(read.as_ref().is_err_and(|e| e.contains("million objects")), "{read:?}");
        // Many components of itself: no more of them put by than are ever gone through.
        let itself = format!(r#"<model><resources><object id="1"><components>{}</components></object></resources><build><item objectid="1"/></build></model>"#, r#"<component objectid="1"/>"#.repeat(NODE_VISITS - 1));
        let read = threemf(&zipped(&[("3D/3dmodel.model", &itself)], true)).map(|s| s.triangles);
        assert!(read.as_ref().is_err_and(|e| e.contains("never end")), "{read:?}");
        // Blank space between two tags, more than is held: refused, and what is within it read.
        let blank = |n: usize| format!(r#"<model><resources>{}<object id="1">{}</object></resources><build><item objectid="1"/></build></model>"#, " ".repeat(n), tetrahedron(""));
        assert_eq!(threemf(&zipped(&[("3D/3dmodel.model", &blank(1 << 20))], true)).map(|s| s.triangles), Ok(4));
        assert!(threemf(&zipped(&[("3D/3dmodel.model", &blank(BETWEEN_TAGS as usize + 1))], true)).is_err());
        // A part named by many is wanted once.
        let mut parts = Parts::default();
        let many = format!(r#"<model><resources><object id="2"><components>{}</components></object></resources></model>"#, r#"<component path="/3D/other.model" objectid="1"/>"#.repeat(50));
        parts.read("3d/3dmodel.model", many.as_bytes()).unwrap();
        assert_eq!(parts.wanted, ["3d/other.model"]);
    }

    #[test]
    fn an_obj_s_materials_and_pictures_are_each_read_once_and_only_so_many() {
        let dir = folder("mtl");
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(4, 4, image::Rgba([0, 255, 0, 255])).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        std::fs::write(dir.join("t.png"), &png).unwrap();
        std::fs::write(dir.join("m.mtl"), "newmtl a\nmap_Kd t.png\n").unwrap();
        std::fs::write(dir.join("n.mtl"), "newmtl b\nmap_Kd t.png\n").unwrap();
        // The .mtl named forty times, and another naming the same picture.
        let text = "mtllib m.mtl\n".repeat(40) + "mtllib n.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\nusemtl a\nf 1 2 3\n";
        let scene = obj(&dir.join("many.obj"), text.as_bytes()).unwrap();
        assert_eq!((scene.materials.len(), scene.images.len()), (3, 1));
        assert!(scene.materials[1].base_texture == Some(0) && scene.materials[2].base_texture == Some(0));
        // A picture past what is left for pictures is left out; one within it is read.
        assert!(picture(&png, 63).is_none());
        assert!(picture(&png, 64).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every object in the folder `SPATILOUPE_MODELS` names, read: for files from elsewhere.
    #[test]
    fn the_files_in_a_folder_named_are_read() {
        let Some(dir) = std::env::var_os("SPATILOUPE_MODELS") else { return };
        let mut read = 0;
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if !matches!(path.extension().and_then(|e| e.to_str()), Some("stl" | "3mf" | "obj")) {
                continue;
            }
            let began = std::time::Instant::now();
            let scene = Scene::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let corners: usize = scene.pieces.iter().map(|p| p.vertices.len() / 16).sum();
            println!("{}: {} triangles, {corners} corners, {} pieces, {} materials, {} pictures, radius {:.1}, {:?}", path.display(), scene.triangles, scene.pieces.len(), scene.materials.len(), scene.images.len(), scene.radius, began.elapsed());
            read += 1;
        }
        assert!(read > 0);
    }

    #[test]
    fn a_zip_that_says_it_holds_more_than_it_may_is_read_no_further() {
        // A megabyte of nothing, deflated to a kilobyte, read with room for a thousand bytes.
        let zip = zipped(&[("big", &" ".repeat(1 << 20))], true);
        let zip = Zip::open(&zip).unwrap();
        let mut out = Vec::new();
        zip.read("BIG", 1000).unwrap().read_to_end(&mut out).unwrap();
        assert_eq!(out.len(), 1000);
    }
}
