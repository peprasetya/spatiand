//! A motion shown on a figure (the owner, 2026-12-17: BVH and "animation JSON" to be viewed, on
//! "the default neutral built-in figure, and any pal models. That installed in the SpatiPal"):
//! the figure read and posed by `spatiand_figure` -- the same reader and player as the room's --
//! and drawn here by this renderer, its pieces' corners moved on the CPU each frame.
//!
//! What is played is either a motion (`spatiand_figure::motions`: a BVH, Second Life's `.anim`,
//! JSON of a known kind, a glTF's animation of a body) laid on the figure chosen, or a model's own
//! animation on its own mesh (a GLB or VRM that moves). The neutral figure is the one a motion is
//! first shown on, every time; the model's own mesh is the one its own animation is first shown on.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::{Mat3, Mat4, Vec3, Vec4};
use spatiand_figure::clear::Clear;
use spatiand_figure::figure::{self as fig, Figure, Moves};
use spatiand_figure::pals::Choice;
use spatiand_voice::motion::Motion;

use super::{Bounds, Image, Material, Piece, Scene};

/// What is played: a body's motion, a model's own animation, or both (a model whose animation is
/// a body's, which another figure can then play too).
pub struct Source {
    /// The body's motion, for any figure with a body.
    pub motion: Option<Motion>,
    /// A model that moves by itself: its file, and the animation played.
    pub own: Option<(PathBuf, usize)>,
    /// What it is, in words: "BVH motion", "glTF animation" ...
    pub kind: String,
    /// The animation's own name, when it has one.
    pub name: Option<String>,
}

/// Which figure plays it.
#[derive(Clone, Debug, PartialEq)]
pub enum Wear {
    /// The model's own mesh, playing its own animation.
    Own,
    /// The built-in figure.
    Neutral,
    /// The assistant Spatiand comes with (`spatiand_figure::spati`).
    Spati,
    /// A pal's figure, as SpatiPal has it installed.
    Pal(Choice),
}

impl Wear {
    pub fn words(&self) -> String {
        match self {
            Wear::Own => "Its own".into(),
            Wear::Neutral => "Neutral".into(),
            Wear::Spati => "Spati".into(),
            Wear::Pal(c) => c.name.clone(),
        }
    }
}

/// A figure posed by an animation, frame by frame.
pub struct Moving {
    figure: Figure,
    clip: usize,
    /// What its arms are kept out of, for a motion that was not made for it.
    clear: Clear,
    /// The figure's parts drawn, in the scene's order of pieces.
    parts: Vec<usize>,
    pub duration: f32,
}

/// What is opened: the source, the figure playing it and the others it could be played on.
pub struct Loaded {
    pub source: Arc<Source>,
    pub wear: Wear,
    pub choices: Vec<Choice>,
    pub moving: Moving,
    pub scene: Scene,
}

/// Whether a file of this name is glTF's.
fn is_gltf(path: &Path) -> bool {
    spatiand_figure::motions::is_gltf(&path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_lowercase())
}

/// A model, if it moves by itself: its own animation on its own mesh. `None` for one that does
/// not (it is shown as an object, as before).
pub fn animated(path: &Path, shared: &Path) -> Option<Result<Loaded, String>> {
    if !is_gltf(path) {
        return None;
    }
    let bytes = spatiand_figure::motions::glb_bytes(path).ok()?;
    let figure = fig::parse_any(&bytes).ok()?;
    if figure.skeleton.clips.is_empty() || figure.parts.is_empty() {
        return None;
    }
    // Its animation is a body's: then any figure can play it too.
    let motion = spatiand_figure::motions::gltf_motion(&bytes, 0).ok().map(|(m, _)| m);
    let name = figure.skeleton.clips.first().map(|c| c.name.clone());
    let source = Arc::new(Source { motion, own: Some((path.to_path_buf(), 0)), kind: "glTF animation".into(), name });
    Some(wear(source, Wear::Own, spatiand_figure::pals::installed(shared)))
}

/// The figure last chosen for a motion, kept while SpatiLoupe runs (never in a file): every motion
/// opened after is played on it. The owner, 2026-12-17: "when the model selected, keep the model
/// as long as the spatiloupe open... no need to save in file for the preferences... just remember
/// while open". A model's own animation still opens on its own mesh, and the choice is the
/// buddy's to make there; choosing Neutral is remembered as well.
static CHOSEN: std::sync::Mutex<Option<Wear>> = std::sync::Mutex::new(None);

/// Remember `wear` as the figure for the motions opened next, unless it is a model's own.
pub fn remember(wear: &Wear) {
    if !matches!(wear, Wear::Own) {
        *CHOSEN.lock().unwrap_or_else(|e| e.into_inner()) = Some(wear.clone());
    }
}

/// The figure a motion opens on: the one last chosen, if it is still installed; else Neutral.
fn chosen(choices: &[Choice]) -> Wear {
    match CHOSEN.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        Some(Wear::Pal(pal)) if choices.iter().any(|c| c.path == pal.path) => Wear::Pal(pal),
        Some(Wear::Spati) => Wear::Spati,
        _ => Wear::Neutral,
    }
}

/// A motion's file, opened on the figure last chosen (Neutral at first): any kind
/// `spatiand_figure::motions` reads, and a glTF that is an animation alone (a VRMA).
pub fn open(path: &Path, shared: &Path) -> Result<Loaded, String> {
    if let Some(loaded) = animated(path, shared) {
        return loaded;
    }
    // A remote's, as SpatiLoupe reads a remote's object: whole, through the storage service.
    let (motion, kind) = if crate::place::remote(path).is_some() {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
        spatiand_figure::motions::read_bytes(&name, &crate::place::read(path)?)?
    } else {
        spatiand_figure::motions::read_file(path)?
    };
    let source = Arc::new(Source { motion: Some(motion), own: None, kind: kind.words().into(), name: None });
    let choices = spatiand_figure::pals::installed(shared);
    match chosen(&choices) {
        Wear::Neutral => wear(source, Wear::Neutral, choices),
        // A pal that cannot play this one (its figure gone, or no body the motion moves): Neutral.
        pal => wear(source.clone(), pal, choices.clone()).or_else(|e| {
            log::warn!("the figure chosen before cannot play it ({e}); on Neutral");
            wear(source, Wear::Neutral, choices)
        }),
    }
}

/// The source played on `wear`.
pub fn wear(source: Arc<Source>, wear: Wear, choices: Vec<Choice>) -> Result<Loaded, String> {
    let (mut figure, file) = match &wear {
        Wear::Own => {
            let (path, _) = source.own.as_ref().ok_or("it has no figure of its own")?;
            (fig::parse(&spatiand_figure::motions::glb_bytes(path)?)?, Some(path.clone()))
        }
        Wear::Neutral => (spatiand_figure::neutral::figure(), None),
        Wear::Spati => (spati(), None),
        Wear::Pal(choice) => (fig::read(&choice.path).map_err(|e| format!("{}'s figure: {e}", choice.name))?, Some(choice.path.clone())),
    };
    let clip = match (&wear, &source.own, &source.motion) {
        (Wear::Own, Some((_, clip)), _) => *clip,
        (_, _, Some(motion)) => {
            let c = spatiand_figure::play::clip(&figure.skeleton, motion, "motion").ok_or_else(|| format!("{} has no body that this motion can move", wear.words()))?;
            figure.skeleton.clips.push(c);
            figure.skeleton.clips.len() - 1
        }
        _ => return Err("its animation is not a body's, to be played on another figure".into()),
    };
    let duration = figure.skeleton.clips[clip].duration.max(0.0);
    // Each group of options at its first, as the room shows a figure first -- one that is none
    // ("nude", "none") passed over for the next.
    let chosen: Vec<(String, String)> = figure
        .groups
        .iter()
        .filter_map(|(group, options)| {
            let bare = |o: &String| ["none", "nude", "naked", "bare", "off", "nothing"].contains(&o.as_str());
            options.iter().find(|o| !bare(o)).or(options.first()).map(|o| (group.clone(), o.clone()))
        })
        .collect();
    let parts: Vec<usize> = (0..figure.parts.len()).filter(|&p| figure.parts[p].option.as_ref().is_none_or(|o| chosen.contains(o))).collect();
    let clear = if wear == Wear::Own { Clear::default() } else { Clear::of(&figure) };
    let moving = Moving { figure, clip, clear, parts, duration };
    let scene = moving.scene(file.as_deref())?;
    Ok(Loaded { source, wear, choices, moving, scene })
}

/// Spati, its colours made light to draw with: they are painted as a screen shows them, which is
/// how the room takes a figure's.
fn spati() -> Figure {
    let mut figure = spatiand_figure::spati::figure();
    for color in figure.parts.iter_mut().flat_map(|p| p.colors.iter_mut()) {
        for c in &mut color[..3] {
            *c = c.powf(2.2);
        }
    }
    figure
}

/// The room's frame (+X front, +Y left, +Z up) as glTF's (+Y up, facing +Z, +X its left).
fn gltf_of(v: [f32; 3]) -> [f32; 3] {
    [v[1], v[2], v[0]]
}

impl Moving {
    /// Every drawn part's corners at `time`: place, normal, texture place, tangent, colour.
    pub fn vertices(&self, time: f32) -> Vec<Vec<f32>> {
        let s = &self.figure.skeleton;
        let mut local = s.rest();
        s.sample(self.clip, time, &mut local);
        self.clear.apply(s, &mut local);
        let world = s.world(&local);
        self.parts
            .iter()
            .map(|&p| {
                let part = &self.figure.parts[p];
                let placed = match part.moves {
                    Moves::Still => None,
                    _ => s.place(&part.moves, &world, &[]),
                };
                let (positions, normals) = match &placed {
                    Some((p, n)) => (p.as_slice(), n.as_slice()),
                    None => (part.positions.as_slice(), part.normals.as_slice()),
                };
                let mut out = Vec::with_capacity(positions.len() * 16);
                for (i, v) in positions.iter().enumerate() {
                    out.extend_from_slice(&gltf_of(*v));
                    out.extend_from_slice(&gltf_of(normals.get(i).copied().unwrap_or([0.0, 0.0, 1.0])));
                    out.extend_from_slice(part.uvs.get(i).unwrap_or(&[0.0, 0.0]));
                    out.extend_from_slice(&[1.0, 0.0, 0.0, 1.0]);
                    out.extend_from_slice(part.colors.get(i).unwrap_or(&[1.0; 4]));
                }
                out
            })
            .collect()
    }

    /// The figure as a scene to draw: its pieces as at the start, its materials -- those this
    /// viewer reads of its file, with their maps, where it is a file it can read; else the
    /// figure reader's colours and pictures -- and its room: the box it moves in, all through.
    fn scene(&self, file: Option<&Path>) -> Result<Scene, String> {
        let own = file.and_then(|f| Scene::read(f).ok()).filter(|s| s.materials.len() > self.figure.materials.len());
        let (materials, images) = match own {
            Some(read) => (read.materials, read.images),
            None => self.materials(),
        };
        let plain = materials.len() - 1;
        let first = self.vertices(0.0);
        let mut pieces = Vec::new();
        for (k, &p) in self.parts.iter().enumerate() {
            let part = &self.figure.parts[p];
            let n = part.positions.len() as u32;
            let indices: Vec<u32> = part.indices.chunks_exact(3).filter(|t| t.iter().all(|i| *i < n)).flatten().copied().collect();
            if indices.is_empty() {
                continue;
            }
            pieces.push((k, Piece { vertices: first[k].clone(), indices, material: part.material.min(plain), world: Mat4::IDENTITY, has_tangents: false }));
        }
        if pieces.is_empty() {
            return Err("the figure has nothing to draw".into());
        }
        // Where it goes over the whole of the animation: a few moments of it.
        let mut bounds = Bounds::new();
        let steps = 24;
        for i in 0..=steps {
            let t = self.duration * i as f32 / steps as f32;
            for v in self.vertices(t) {
                for c in v.chunks_exact(16) {
                    bounds.add(Vec3::new(c[0], c[1], c[2]));
                }
            }
        }
        let (centre, radius) = bounds.extent()?;
        let triangles = pieces.iter().map(|(_, p)| p.indices.len() / 3).sum();
        Ok(Scene { pieces: pieces.into_iter().map(|(_, p)| p).collect(), materials, images, centre, radius, floor: bounds.low.y, triangles, name: None })
    }

    /// The figure reader's materials made this renderer's: a colour, a picture, cut out where its
    /// file says so; and the plain one last.
    fn materials(&self) -> (Vec<Material>, Vec<Image>) {
        let images: Vec<Image> = self.figure.pictures.iter().map(|p| Image { width: p.width, height: p.height, rgba: p.rgba.clone(), colour: true, repeat: (spatiand_app::glow::REPEAT, spatiand_app::glow::REPEAT) }).collect();
        let mut materials: Vec<Material> = self
            .figure
            .materials
            .iter()
            .map(|m| Material {
                base: Vec4::from(m.color),
                base_texture: m.texture.filter(|t| *t < images.len()),
                metal: 0.0,
                rough: 0.62,
                metal_rough_texture: None,
                normal_texture: None,
                normal_scale: 1.0,
                occlusion_texture: None,
                occlusion: 1.0,
                emissive: Vec3::ZERO,
                emissive_texture: None,
                alpha: if m.cutoff > 0.0 { 1 } else { 0 },
                cutoff: m.cutoff,
                two_sided: true,
                unlit: false,
                uv: [Mat3::IDENTITY; 5],
            })
            .collect();
        materials.push(Material {
            base: Vec4::new(0.8, 0.8, 0.8, 1.0),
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
            alpha: 0,
            cutoff: 0.5,
            two_sided: true,
            unlit: false,
            uv: [Mat3::IDENTITY; 5],
        });
        (materials, images)
    }

    /// The pieces' corners at `time`, in the scene's order (parts with nothing to draw left out
    /// as the scene left them out).
    pub fn pieces_at(&self, time: f32) -> Vec<Vec<f32>> {
        let all = self.vertices(time);
        self.parts
            .iter()
            .zip(all)
            .filter(|(&p, _)| {
                let part = &self.figure.parts[p];
                let n = part.positions.len() as u32;
                part.indices.chunks_exact(3).any(|t| t.iter().all(|i| *i < n))
            })
            .map(|(_, v)| v)
            .collect()
    }
}
