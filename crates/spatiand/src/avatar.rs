//! The assistant's figure in the room (`docs/ai-integrations.md`).
//!
//! **Where** ([`place`]): beside the assistant's own window while that is on show in the view
//! and the place beside it in sight, in the room with it -- on the side away from the middle of
//! the view and the other windows, its feet at the window's bottom edge, a share of the window's
//! height, never over it. Otherwise low in a corner of the view, on the other side from the
//! pinned windows, a metre and a third away, drawn smaller rather than further in when it does
//! not fit -- and following the head lazily rather than rigidly, so it drifts after a turn of the
//! head the way something that floats would, instead of being painted on the glass. Wherever the
//! buddy drags it, for each pal; a double press on it puts it back.
//!
//! **What**: by default a small robot drawn from a few shapes -- a head with a visor and two
//! eyes, a body, two arms, an antenna -- made here rather than loaded, so the default needs no
//! file and no licence. The buddy's own figures (VRM, glTF) come through the same path.
//!
//! **What it is doing, at a glance** (the owner asked for it, 2026-10-29): each step of an answer
//! has its own gesture, so that a slow one is seen to be working rather than stuck. Listening for
//! its name it stands easy, its antenna glowing with the room's sound; in a conversation it leans
//! in, the lights at its ears lit -- no name is needed then. Hearing the buddy it cups a hand to
//! its ear, the sound drawn in as dots; while what was said is written down, its eyes narrow to a
//! line running along it and three amber dots blink over its head; the small model thinking, a
//! hand goes to its chin and a blue spark circles its head; the larger one, arms folded, three
//! dots circle slowly; working a window, it types; talking, its mouth moves and a hand gestures.
//! It smiles when an answer is heard out, waves when called, and dozes when not listening. A
//! buddy's own figure shows the same with its expressions and a light over its head. Poses
//! ease from one to the next.
//!
//! **How**, given that the room has no depth buffer (`scene.rs`): the figure is drawn for each eye
//! into a small picture of its own, with depth, through just the part of that eye's view it
//! covers -- an off-axis crop of the eye's own projection -- and that picture is then laid into
//! the eye as one quad. True stereo, correct self-occlusion, and a few thousand pixels per eye.

use std::cell::RefCell;
use std::time::Instant;

use glam::{DQuat, DVec2, DVec3, Mat3, Mat4, Vec3, Vec4};
use smithay::backend::renderer::gles::ffi;
use spatiand_render::{Eye, EyeSide};

// Declared here rather than in each program's list of modules: this file is the Deck's, the Beam
// Pro's and the Mac's alike, and where the figure stands goes wherever it does.
#[path = "figure_place.rs"]
pub mod place;

/// The figure's picture, per eye, in pixels square, at its usual size; a figure made larger
/// (`size`) gets a larger one, up to [`PICTURE_MOST`].
const PICTURE: i32 = 512;
const PICTURE_MOST: i32 = 1024;
/// How much finer than the screen it is drawn, and the largest picture that asks for: four
/// samples a pixel at 1536 is some 56 MB, enough for the Beam Pro.
const FINER: f32 = 1.5;
const PICTURE_FINEST: i32 = 1536;
/// How long a figure's animation takes to blend into the next one, seconds.
const FADE_S: f32 = 0.3;
/// A buddy's figure's height, metres at size 1 (as tall as the robot's body and head), and
/// how far below where it floats its feet are.
const FIGURE_TALL_M: f32 = 0.155;
const FIGURE_FEET_M: f32 = 0.044;
/// How far from the eyes it floats, metres.
const DISTANCE_M: f64 = 1.35;
/// How long it takes to catch up with the head, seconds (to about two thirds of the way).
const FOLLOW_S: f32 = 0.45;
/// How big the figure is: its shapes are in metres at 1, about 22 cm tall, and that filled
/// half the view.
const SIZE: f32 = 0.58;
/// The figure's bounding sphere, from its middle, metres: what is cropped to -- the signs over
/// its head and the dots at its ear included.
const REACH_M: f32 = 0.175 * SIZE;
/// Where its middle is, above where it stands, metres.
const MIDDLE_M: f64 = 0.08 * SIZE as f64;
/// Its height, metres, for keeping all of it in view.
const TALL_M: f64 = 0.33 * SIZE as f64;
/// How far the robot's lights reach over a buddy's figure's head (`signs_over`), metres at
/// size 1: counted in its height where it is placed, so that they are not cut off by the view.
const SIGNS_M: f32 = 0.03;

const VERT: &str = r#"
layout(location = 0) in vec3 a_pos;
layout(location = 1) in vec3 a_normal;
uniform mat4 u_mvp;
uniform mat4 u_model;
uniform mat3 u_normal;
out vec3 v_normal;
out vec3 v_world;
void main() {
    v_normal = normalize(u_normal * a_normal);
    v_world = (u_model * vec4(a_pos, 1.0)).xyz;
    gl_Position = u_mvp * vec4(a_pos, 1.0);
}
"#;

const FRAG: &str = r#"
in vec3 v_normal;
in vec3 v_world;
uniform vec3 u_color;
uniform vec3 u_emissive;
uniform vec3 u_light;
uniform vec3 u_eye;
uniform float u_gloss;
out vec4 f_color;
void main() {
    vec3 n = normalize(v_normal);
    vec3 v = normalize(u_eye - v_world);
    vec3 l = normalize(u_light);
    float diffuse = max(dot(n, l), 0.0);
    vec3 h = normalize(l + v);
    float spec = pow(max(dot(n, h), 0.0), 48.0) * u_gloss;
    // A cool rim, as the room's glass has: the figure reads against a dark room or a bright one.
    float rim = pow(1.0 - max(dot(n, v), 0.0), 3.0);
    vec3 c = u_color * (0.36 + 0.64 * diffuse) + vec3(spec) + rim * 0.25 * vec3(0.55, 0.85, 1.0) + u_emissive;
    f_color = vec4(c, 1.0);
}
"#;

/// A figure from a file: its own colours and pictures, lit softly -- figures made for VRM are
/// painted to be seen nearly flat, and a strong light makes them look like plastic.
const MODEL_VERT: &str = r#"
layout(location = 0) in vec3 a_pos;
layout(location = 1) in vec3 a_normal;
layout(location = 2) in vec2 a_uv;
layout(location = 3) in vec4 a_color;
uniform mat4 u_mvp;
uniform mat4 u_model;
uniform mat3 u_normal;
out vec3 v_normal;
out vec3 v_world;
out vec2 v_uv;
out vec4 v_color;
void main() {
    v_normal = normalize(u_normal * a_normal);
    v_world = (u_model * vec4(a_pos, 1.0)).xyz;
    v_uv = a_uv;
    v_color = a_color;
    gl_Position = u_mvp * vec4(a_pos, 1.0);
}
"#;

const MODEL_FRAG: &str = r#"
in vec3 v_normal;
in vec3 v_world;
in vec2 v_uv;
in vec4 v_color;
uniform sampler2D u_tex;
uniform vec4 u_base;
uniform float u_cutoff;
uniform vec3 u_light;
uniform vec3 u_eye;
// What the part is, by its material's name: 0 cloth and the rest, 1 skin, 2 hair, 3 eyes,
// 4 brows and lashes.
uniform float u_kind;
out vec4 f_color;
void main() {
    vec4 base = texture(u_tex, v_uv) * u_base * v_color;
    // A cut-out (hair, lace) fades over a pixel at its edge rather than stopping at it: drawn
    // into a multisampled picture, that becomes how many of the pixel's samples it covers.
    float cover = 1.0;
    if (u_cutoff > 0.021) {
        cover = clamp((base.a - u_cutoff) / max(fwidth(base.a), 1e-4) + 0.5, 0.0, 1.0);
    }
    if (cover <= 0.0) {
        discard;
    }
    vec3 n = normalize(v_normal);
    vec3 v = normalize(u_eye - v_world);
    // Seen from either side: a figure's skirts and sleeves are one surface thick.
    if (dot(n, v) < 0.0) {
        n = -n;
    }
    // The key light from in front of whoever looks, a little above and to one side, as a
    // portrait is lit: the figure turns to face the buddy, so it is lit the same wherever it
    // stands (the room's light, from one side of the room, left its face in shade).
    vec3 up = vec3(0.0, 0.0, 1.0);
    vec3 side = normalize(cross(up, v) + vec3(1e-4, 0.0, 0.0));
    vec3 l = normalize(v + up * 0.55 + side * 0.35);
    float ndl = dot(n, l);
    bool skin = u_kind > 0.5 && u_kind < 1.5;
    bool hair = u_kind > 1.5 && u_kind < 2.5;
    bool eyes = u_kind > 2.5 && u_kind < 3.5;
    // Light from the sky above and, less, from the floor below, rather than one grey; and the
    // key light. Skin lets light through: its light wraps past where the surface turns from it,
    // warmer there, as light that went into the skin comes out red (2026-12-16, of a pal: "why
    // I feel the model still look ugly... Can it be more realistic?").
    vec3 ambient = mix(vec3(0.30, 0.29, 0.30), vec3(0.44, 0.45, 0.48), n.z * 0.5 + 0.5);
    vec3 key = vec3(0.62, 0.60, 0.57);
    vec3 c;
    if (skin) {
        float wrap = clamp((ndl + 0.5) / 1.5, 0.0, 1.0);
        float through = clamp(wrap - max(ndl, 0.0), 0.0, 1.0);
        c = base.rgb * (ambient + key * 0.88 * wrap + vec3(0.28, 0.09, 0.05) * through);
    } else {
        c = base.rgb * (ambient + key * max(ndl, 0.0));
    }
    // Shine from the key light: soft on skin, a bright point in the
    // eyes (what makes eyes look alive), a band across hair along its strands, faint on cloth.
    vec3 h = normalize(l + v);
    float nh = max(dot(n, h), 0.0);
    if (skin) {
        c += vec3(1.0, 0.95, 0.92) * pow(nh, 30.0) * 0.07;
    } else if (eyes) {
        c += vec3(1.0) * pow(nh, 350.0) * 1.2;
    } else if (hair) {
        vec3 along = normalize(vec3(0.0, 0.0, 1.0) - n * n.z + vec3(1e-4));
        float th = dot(along, h);
        float s = sqrt(max(1.0 - th * th, 0.0));
        c += vec3(0.85, 0.82, 0.78) * pow(s, 90.0) * 0.20 + base.rgb * pow(s, 18.0) * 0.35;
    } else if (u_kind < 0.5) {
        c += vec3(1.0) * pow(nh, 16.0) * 0.03;
    }
    float rim = pow(1.0 - max(dot(n, v), 0.0), 3.0);
    c += rim * (skin ? 0.07 : 0.12) * vec3(0.55, 0.85, 1.0);
    f_color = vec4(c, cover);
}
"#;

/// The picture laid into the eye: premultiplied, as it was cleared to nothing and drawn opaque.
const LAY_VERT: &str = r#"
layout(location = 0) in vec2 a_pos;
uniform mat4 u_mvp;
out vec2 v_uv;
void main() {
    v_uv = a_pos + 0.5;
    gl_Position = u_mvp * vec4(a_pos, 0.0, 1.0);
}
"#;

const LAY_FRAG: &str = r#"
in vec2 v_uv;
uniform sampler2D u_tex;
uniform float u_alpha;
out vec4 f_color;
void main() {
    f_color = texture(u_tex, v_uv) * u_alpha;
}
"#;

/// What the figure is doing, as the assistant says.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Mood {
    /// Not listening.
    #[default]
    Idle,
    /// Listening for its name.
    Listening,
    /// Out of a conversation, something said is being written to see if it begins with its name.
    Checking,
    /// In a conversation: what comes next needs no name.
    Attentive,
    /// The buddy is speaking to it.
    Hearing,
    /// What they said is being written down.
    Transcribing,
    /// The small model is answering.
    Thinking,
    /// The larger model is thinking.
    Pondering,
    /// Doing something in the room.
    Working,
    Talking,
    Happy,
}

impl Mood {
    fn of(name: &str) -> Mood {
        match name {
            "listening" => Mood::Listening,
            "checking" => Mood::Checking,
            "attentive" => Mood::Attentive,
            "hearing" => Mood::Hearing,
            "transcribing" => Mood::Transcribing,
            "thinking" => Mood::Thinking,
            "pondering" => Mood::Pondering,
            "working" => Mood::Working,
            "talking" => Mood::Talking,
            "happy" => Mood::Happy,
            _ => Mood::Idle,
        }
    }
}

/// How long a pose takes to become the next mood's, seconds (to about two thirds of the way).
const EASE_S: f32 = 0.16;

/// Where the robot holds itself in a mood, eased from one to the next; what moves on top of it --
/// breathing, typing, a gesture -- is added as it is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pose {
    /// The body tipped towards the buddy (+), radians.
    lean: f32,
    /// The head bowed (+) or raised, and tilted to its right (+), radians.
    nod: f32,
    tilt: f32,
    /// Where each hand is (its left, its right), from its shoulder, in the robot's metres: x
    /// towards the buddy, y to its left, z up. An arm reaches about 0.075.
    hands: [Vec3; 2],
    /// The eyes: how open (1 as usual), how far up and to its left they look.
    open: f32,
    look_up: f32,
    look_side: f32,
}

impl Pose {
    fn of(mood: Mood) -> Pose {
        let down = |out: f32| [Vec3::new(0.0, out, -0.074), Vec3::new(0.0, -out, -0.074)];
        let rest = Pose { lean: 0.0, nod: 0.03, tilt: 0.0, hands: down(0.016), open: 1.0, look_up: 0.0, look_side: 0.0 };
        match mood {
            Mood::Idle => Pose { nod: 0.07, hands: down(0.008), open: 0.42, look_up: -0.002, ..rest },
            Mood::Listening | Mood::Checking => rest,
            Mood::Attentive => Pose { lean: 0.06, nod: 0.10, tilt: 0.05, hands: [Vec3::new(0.03, 0.015, -0.068), Vec3::new(0.03, -0.015, -0.068)], open: 1.12, ..rest },
            // Leaning in, a hand cupped to the ear on its right, the head tipped to it.
            Mood::Hearing => Pose { lean: 0.10, nod: 0.12, tilt: 0.2, hands: [Vec3::new(0.03, 0.015, -0.068), Vec3::new(0.012, -0.016, 0.079)], open: 1.15, ..rest },
            // Writing it down: a hand at work over the other.
            Mood::Transcribing => Pose { lean: 0.04, nod: 0.10, hands: [Vec3::new(0.058, -0.012, -0.044), Vec3::new(0.06, 0.008, -0.04)], open: 0.36, ..rest },
            // A quick thought: a hand to its chin, looking up and aside.
            Mood::Thinking => Pose { lean: -0.02, nod: -0.13, tilt: -0.12, hands: [Vec3::new(0.052, -0.05, 0.036), Vec3::new(0.0, -0.016, -0.074)], open: 0.9, look_up: 0.006, look_side: 0.007, ..rest },
            // A long one: arms folded, head back.
            Mood::Pondering => Pose { lean: -0.04, nod: -0.19, tilt: 0.08, hands: [Vec3::new(0.05, -0.058, -0.012), Vec3::new(0.052, 0.058, -0.018)], open: 0.8, look_up: 0.008, ..rest },
            Mood::Working => Pose { lean: 0.05, nod: 0.11, hands: [Vec3::new(0.062, -0.02, -0.036), Vec3::new(0.062, 0.02, -0.036)], open: 0.75, ..rest },
            Mood::Talking => Pose { lean: 0.02, nod: 0.0, hands: [Vec3::new(0.0, 0.016, -0.074), Vec3::new(0.038, -0.02, -0.062)], ..rest },
            Mood::Happy => Pose { nod: -0.04, hands: [Vec3::new(0.01, 0.045, 0.058), Vec3::new(0.01, -0.045, 0.058)], ..rest },
        }
    }

    /// Part of the way to `to`.
    fn ease(&mut self, to: &Pose, dt: f32) {
        let k = 1.0 - (-dt / EASE_S).exp();
        let step = |a: f32, b: f32| a + (b - a) * k;
        self.lean = step(self.lean, to.lean);
        self.nod = step(self.nod, to.nod);
        self.tilt = step(self.tilt, to.tilt);
        for i in 0..2 {
            self.hands[i] += (to.hands[i] - self.hands[i]) * k;
        }
        self.open = step(self.open, to.open);
        self.look_up = step(self.look_up, to.look_up);
        self.look_side = step(self.look_side, to.look_side);
    }
}

struct Mesh {
    vao: u32,
    count: i32,
}

struct Live {
    /// Where it is, chasing where it should be.
    at: Option<DVec3>,
    last: Instant,
    /// Each eye's crop of the view, `(x0, x1, y0, y1)` in its normalised device coordinates.
    rects: [Option<[f32; 4]>; 2],
    /// How much of it there is, 0 to 1: it fades in and out rather than popping.
    shown: f32,
    mood: Mood,
    /// When the mood began, for the moods that play out (happy, a wave).
    mood_since: Instant,
    waves_seen: u64,
    wave_since: Option<Instant>,
    pose: Pose,
    /// How loud what it hears is, 0 to 1, quick to rise and slow to fall.
    level: f32,
    /// How large it is drawn, against its usual size, chasing what its place makes it: `size`,
    /// as the assistant asks (0.5 to 3), in a corner of the view, smaller where that does not
    /// fit; beside the window, the window's share.
    size: f32,
    /// Turned from facing the buddy, radians: a test's `turn` (degrees), to see a pose from the
    /// side.
    turn: f32,
    /// The box it stands in as last drawn, for a press to find it: none while it is not shown.
    stand: Option<place::Stand>,
    /// The assistant's own window on show in the view.
    on_show: bool,
    /// Standing beside that window (the place beside it in sight), and the window as seen then.
    beside: bool,
    window: Option<place::Window>,
    /// The side it took by itself, and the window as it was when it took it: chosen again only
    /// once the window has been moved or resized, and is still again.
    side: Option<(place::Window, place::Side)>,
    /// The window as last seen, and since when it has been so.
    window_since: Option<(place::Window, Instant)>,
    /// Who it is (the avatar's `character`), and where the buddy has put it, as last given.
    key: String,
    put: place::Put,
    /// The head this frame: a figure let go in the view goes to the corner nearest as it sees it.
    head: DQuat,
    /// The buddy's hand on it.
    grip: place::Grip,
}

/// What the figure is placed by, besides the head and the eyes.
pub struct Around<'a> {
    /// The windows drawn: the assistant's own among them, which it stands beside while on show.
    pub windows: &'a [crate::scene::WindowQuad],
    /// The corner pinned windows keep to: the figure keeps to the other side.
    pub pinned: spatiand_render::pip::Corner,
    /// Where the buddy put each pal's figure, by its `character` (`prefs.toml`).
    pub put: &'a std::collections::BTreeMap<String, place::Put>,
}

/// The window a figure stands beside, as `place` measures it.
fn window_of(w: &crate::scene::WindowQuad) -> place::Window {
    let aspect = w.pixels.0 as f64 / w.pixels.1.max(1) as f64;
    place::Window { quad: crate::pointer::quad_of(w.pixels, &w.placement), content_height: w.placement.width / aspect.max(0.01) }
}

/// The side of the assistant's window the figure takes by itself: the one it took, for the
/// window where it was then; for a window moved or resized, the same until the window has been
/// still a moment, then chosen again (not while it is dragged, which would have the figure jump
/// from side to side).
fn side_by_itself(live: &mut Live, w: &place::Window, (tall, wide): (f64, f64), around: &Around, now: Instant) -> place::Side {
    let still = live.window_since.is_some_and(|(_, since)| now.duration_since(since) >= place::STILL);
    match live.side {
        Some((at, side)) if at.same_as(w) => side,
        Some((_, side)) if !still => side,
        _ => {
            let others: Vec<spatiand_render::Quad> =
                around.windows.iter().filter(|q| !q.placement.pip && !crate::assist::is_own(&q.window)).map(|q| crate::pointer::quad_of(q.pixels, &q.placement)).collect();
            let side = place::side_for(w, tall, wide, live.head, &others, place::side_away_from(around.pinned));
            live.side = Some((*w, side));
            side
        }
    }
}

pub struct Avatar {
    program: u32,
    loc: [i32; 8],
    model_program: u32,
    model_loc: [i32; 9],
    white: u32,
    /// The buddy's own figure, when one is chosen: read, being read, or not readable.
    chosen: RefCell<Chosen>,
    lay_program: u32,
    lay_loc: [i32; 3],
    lay_quad: u32,
    sphere: Mesh,
    cylinder: Mesh,
    fbo: u32,
    depth: u32,
    pictures: [u32; 2],
    /// Where the figure is drawn first, several samples to a pixel (framebuffer, colour, depth),
    /// then resolved into its picture; unused (`samples` 0) where the GL offers no multisampling.
    msaa: (u32, u32, u32),
    samples: i32,
    /// The pictures' size now, pixels square.
    picture: std::cell::Cell<i32>,
    started: Instant,
    live: RefCell<Live>,
}

impl Avatar {
    /// # Safety
    /// The GL context must be current.
    pub unsafe fn new(gl: &ffi::Gles2) -> Result<Avatar, String> {
        let program = crate::gl::link(gl, VERT, FRAG)?;
        let at = |p: u32, s: &str| gl.GetUniformLocation(p, std::ffi::CString::new(s).unwrap().as_ptr());
        let loc = ["u_mvp", "u_model", "u_normal", "u_color", "u_emissive", "u_light", "u_eye", "u_gloss"].map(|n| at(program, n));
        let model_program = crate::gl::link(gl, MODEL_VERT, MODEL_FRAG)?;
        let model_loc = ["u_mvp", "u_model", "u_normal", "u_tex", "u_base", "u_cutoff", "u_light", "u_eye", "u_kind"].map(|n| at(model_program, n));
        let white = crate::gl::white_texture(gl);
        let lay_program = crate::gl::link(gl, LAY_VERT, LAY_FRAG)?;
        let lay_loc = ["u_mvp", "u_tex", "u_alpha"].map(|n| at(lay_program, n));
        let lay_quad = quad(gl);
        let sphere = upload(gl, &sphere_mesh(14, 22));
        let cylinder = upload(gl, &cylinder_mesh(16));
        let mut pictures = [0u32; 2];
        gl.GenTextures(2, pictures.as_mut_ptr());
        for t in pictures {
            gl.BindTexture(ffi::TEXTURE_2D, t);
            gl.TexImage2D(ffi::TEXTURE_2D, 0, ffi::RGBA8 as i32, PICTURE, PICTURE, 0, ffi::RGBA, ffi::UNSIGNED_BYTE, std::ptr::null());
            // Shrunk through its mipmaps where it is drawn smaller than its picture.
            gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_MIN_FILTER, ffi::LINEAR_MIPMAP_LINEAR as i32);
            gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_MAG_FILTER, ffi::LINEAR as i32);
            gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_WRAP_S, ffi::CLAMP_TO_EDGE as i32);
            gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_WRAP_T, ffi::CLAMP_TO_EDGE as i32);
        }
        let mut depth = 0;
        gl.GenRenderbuffers(1, &mut depth);
        gl.BindRenderbuffer(ffi::RENDERBUFFER, depth);
        gl.RenderbufferStorage(ffi::RENDERBUFFER, ffi::DEPTH_COMPONENT16, PICTURE, PICTURE);
        let mut fbo = 0;
        gl.GenFramebuffers(1, &mut fbo);
        // Its edges smoothed (the owner, 2026-12-16, of his pal: "too jaggy visually"): drawn with
        // up to four samples a pixel, its cut-out hair by how much of each pixel it covers.
        let mut most = 0;
        gl.GetIntegerv(ffi::MAX_SAMPLES, &mut most);
        let samples = most.min(4);
        let mut msaa = (0, 0, 0);
        if samples > 1 {
            gl.GenFramebuffers(1, &mut msaa.0);
            gl.GenRenderbuffers(1, &mut msaa.1);
            gl.GenRenderbuffers(1, &mut msaa.2);
        }
        let avatar = Avatar {
            program,
            loc,
            model_program,
            model_loc,
            white,
            chosen: RefCell::new(Chosen::None),
            lay_program,
            lay_loc,
            lay_quad,
            sphere,
            cylinder,
            fbo,
            depth,
            pictures,
            msaa,
            samples: if samples > 1 { samples } else { 0 },
            picture: std::cell::Cell::new(0),
            started: Instant::now(),
            live: RefCell::new(Live {
                at: None,
                last: Instant::now(),
                rects: [None, None],
                shown: 0.0,
                mood: Mood::Idle,
                mood_since: Instant::now(),
                waves_seen: 0,
                wave_since: None,
                pose: Pose::of(Mood::Idle),
                level: 0.0,
                size: 1.0,
                turn: 0.0,
                stand: None,
                on_show: false,
                beside: false,
                window: None,
                side: None,
                window_since: None,
                key: String::new(),
                put: place::Put::default(),
                head: DQuat::IDENTITY,
                grip: place::Grip::default(),
            }),
        };
        avatar.size_pictures(gl, PICTURE);
        Ok(avatar)
    }

    /// Move with the head, take the assistant's mood, and draw the figure for each eye into its
    /// picture. Before the eyes are drawn: the room's own target is bound again after.
    ///
    /// # Safety
    /// The GL context must be current.
    pub unsafe fn prepare(&self, gl: &ffi::Gles2, head: DQuat, eyes: &[Eye], fov_deg: (f64, f64), around: &Around) {
        let mut live = self.live.borrow_mut();
        let now = Instant::now();
        let dt = now.duration_since(live.last).as_secs_f32().min(0.1);
        live.last = now;

        // What the assistant says of itself.
        let figure = crate::assist::FIGURE.lock().unwrap().clone().unwrap_or_default();
        let wanted = crate::assist::present() && figure.get("visible").and_then(|v| v.as_bool()) != Some(false);
        // What it is doing by name, from an assistant that names it; else one of the five moods.
        let named = figure.get("state").or_else(|| figure.get("mood")).and_then(|m| m.as_str()).unwrap_or("idle");
        let mood = Mood::of(named);
        if mood != live.mood {
            live.mood = mood;
            live.mood_since = now;
        }
        let heard = crate::assist::heard_level();
        let rate = if heard > live.level { 0.04 } else { 0.25 };
        live.level += (heard - live.level) * (1.0 - (-dt / rate).exp());
        // Coming into view, it is already as its mood holds it.
        let target = Pose::of(mood);
        if live.at.is_none() {
            live.pose = target;
            live.level = heard;
        }
        live.pose.ease(&target, dt);
        let waves = figure.get("waves").and_then(|w| w.as_u64()).unwrap_or(0);
        if waves != live.waves_seen {
            live.waves_seen = waves;
            live.wave_since = Some(now);
        }
        // Faded in and out as it is shown and hidden; there at once the first time.
        live.shown = if wanted && live.at.is_none() { 1.0 } else { (live.shown + if wanted { dt * 3.0 } else { -dt * 3.0 }).clamp(0.0, 1.0) };
        if live.shown <= 0.0 {
            live.rects = [None, None];
            live.at = None;
            live.stand = None;
            live.grip.cancel();
            return;
        }

        // How large it is asked to be, and which figure: read first, so that it is placed by its
        // own height.
        let asked = figure.get("size").and_then(|s| s.as_f64()).map(|s| (s as f32).clamp(0.5, 3.0)).unwrap_or(1.0);
        live.turn = figure.get("turn").and_then(|t| t.as_f64()).map(|t| (t as f32).to_radians()).unwrap_or(0.0);
        let path = figure.get("path").and_then(|p| p.as_str()).map(str::to_string);
        self.choose(gl, path);
        // Its middle above where it floats, how far it reaches from there, and how tall and how
        // wide it is, at its usual size.
        let (middle_1, reach_1, tall_1, wide_1) = match &*self.chosen.borrow() {
            Chosen::Ready { gpu, .. } => {
                let tall = gpu.top + FIGURE_FEET_M;
                // A figure that moves -- by its animations, or posed -- may raise its arms over its head.
                let reach = if gpu.skeleton.clips.is_empty() && gpu.skeleton.bodies.is_empty() { REACH_M } else { REACH_M.max(0.75 * tall) };
                // Placed by its height with the lights over its head, where it has them.
                let signs = if figure.get("signs").and_then(|s| s.as_bool()) == Some(false) { 0.0 } else { SIGNS_M };
                (((gpu.top - FIGURE_FEET_M) * 0.5) as f64, reach, (tall + signs) as f64, (gpu.wide as f64).max(tall as f64 * place::WIDE))
            }
            _ => (MIDDLE_M, REACH_M, TALL_M, TALL_M * place::WIDE),
        };

        // Who it is, and where the buddy put it: each pal's own (`prefs.toml`).
        live.key = figure.get("character").and_then(|c| c.as_str()).unwrap_or_default().to_string();
        live.put = around.put.get(&live.key).copied().unwrap_or_default();
        live.head = head;
        let vp = eyes.first().map(|eye| eye.view_projection());
        let project = |p: DVec3| -> Option<DVec2> {
            let c = vp? * p.as_vec3().extend(1.0);
            (c.w > 0.01).then(|| DVec2::new((c.x / c.w) as f64, (c.y / c.w) as f64))
        };
        // **Beside the assistant's own window**, while it is on show in the view: the room's, not
        // the head's. A window pinned to the glass is not where the figure can stand beside it.
        let window = around.windows.iter().find(|w| !w.placement.pip && crate::assist::is_own(&w.window)).map(window_of);
        let part = window.map_or(0.0, |w| place::on_show(&w.quad, &project));
        live.on_show = window.is_some() && (part >= place::ON_SHOW || (live.on_show && part > 0.0));
        match window {
            Some(w) if live.window_since.is_some_and(|(was, _)| was.same_as(&w)) => {}
            Some(w) => live.window_since = Some((w, now)),
            None => live.window_since = None,
        }
        // Where it would stand beside the window -- and there only while that place is in sight:
        // beside a window that fills the view it would stand out of sight, and keeps to a corner.
        let on_show = live.on_show;
        let beside = window.filter(|_| on_show).map(|w| {
            let tall = place::tall_beside(&w, asked as f64);
            let wide = tall * wide_1 / tall_1;
            let beside = match live.put.beside {
                Some(beside) => beside,
                None => place::Beside::by_itself(side_by_itself(&mut live, &w, (tall, wide), around, now)),
            };
            (w, place::beside(&w, &beside, tall, wide))
        });
        let seen = beside.map_or(0.0, |(_, stand)| place::seen(&stand, &project));
        live.beside = beside.is_some() && (seen >= place::SEEN || (live.beside && seen > place::SEEN_KEEP));
        let beside = beside.filter(|_| live.beside);
        live.window = beside.map(|(w, _)| w);
        let (middle, k) = match (live.grip.holding(), beside) {
            // Held: where the hand has it, as large as it was when taken.
            (Some(stand), _) => (stand.middle, (stand.tall / tall_1) as f32),
            (None, Some((_, stand))) => (stand.middle, (stand.tall / tall_1) as f32),
            // **In a corner of the view**: smaller there rather than further in.
            (None, None) => {
                let corner = live.put.corner.unwrap_or_else(|| place::corner_away_from(around.pinned));
                let (stand, share) = place::in_corner(corner, head, tall_1 * asked as f64, wide_1 * asked as f64, DISTANCE_M, fov_deg, &project);
                (stand.middle, asked * share as f32)
            }
        };
        // Where it floats, its feet a little below and its box's middle above; going there lazily,
        // and growing or shrinking as lazily, unless the buddy's hand has it.
        let feet_up = |k: f32| tall_1 * k as f64 * 0.5 - FIGURE_FEET_M as f64 * k as f64;
        let target = middle - DVec3::Z * feet_up(k);
        let held = live.grip.holding().is_some();
        let ease = 1.0 - (-dt / FOLLOW_S).exp();
        let at = match live.at {
            Some(at) if !held => at + (target - at) * ease as f64,
            _ => target,
        };
        live.size = if live.at.is_some() && !held { live.size + (k - live.size) * ease } else { k };
        live.at = Some(at);
        let k = live.size;
        let (middle_m, reach_m) = (middle_1 * k as f64, reach_1 * k);
        // The box it stands in, as drawn: what a press on it finds.
        live.stand = Some(place::Stand { middle: at + DVec3::Z * feet_up(k), wide: wide_1 * k as f64, tall: tall_1 * k as f64 });

        let t = now.duration_since(self.started).as_secs_f32();
        // A figure of the buddy's, placed as the robot would be, with only the robot's signs of
        // what it is doing over its head -- or none, for a figure that shows it by itself.
        let top = match &*self.chosen.borrow() {
            Chosen::Ready { gpu, .. } => Some(gpu.top),
            _ => None,
        };
        let parts = match top {
            Some(_) if figure.get("signs").and_then(|s| s.as_bool()) == Some(false) => Vec::new(),
            Some(top) => self.signs_over(at, t, &live, top * k),
            None => self.figure_parts(at, t, &live),
        };
        let mut chosen = self.chosen.borrow_mut();
        let model = match &mut *chosen {
            Chosen::Ready { gpu, .. } => {
                let to_eye = (-at).as_vec3();
                let face_yaw = to_eye.y.atan2(to_eye.x) + live.turn;
                let bob = 0.006 * SIZE * k * (t * 1.6).sin();
                let place = Mat4::from_translation(at.as_vec3() + Vec3::new(0.0, 0.0, bob)) * Mat4::from_rotation_z(face_yaw) * Mat4::from_scale(Vec3::splat(k)) * gpu.fit;
                gpu.pose(gl, &live, t, &figure);
                Some((place, &*gpu))
            }
            _ => None,
        };
        // The room's target, to put back.
        let mut previous_fbo = 0;
        gl.GetIntegerv(ffi::FRAMEBUFFER_BINDING, &mut previous_fbo);
        let mut viewport = [0i32; 4];
        gl.GetIntegerv(ffi::VIEWPORT, viewport.as_mut_ptr());

        // Drawn finer than it is shown, by half again: its picture as many pixels as the screen
        // gives it was a little coarser than the screen, and blurred her face (2026-12-16, "Can
        // it be more realistic?"). By how much of the view it takes, and at the least as before
        // for how large it is: beside a window it is larger, and as much further away.
        let seen = k as f64 * DISTANCE_M / at.length().max(0.3);
        let by_size = if seen <= 1.25 {
            PICTURE
        } else if seen <= 1.75 {
            PICTURE * 3 / 2
        } else {
            PICTURE_MOST
        };
        let middle = (at + DVec3::new(0.0, 0.0, middle_m)).as_vec3();
        let shown = eyes
            .iter()
            .take(2)
            .filter_map(|eye| crop_of(&eye.view_projection(), middle, reach_m))
            .map(|r| (r[3] - r[2]) * 0.5 * viewport[3].max(1) as f32)
            .fold(0.0f32, f32::max);
        let px = by_size.max(((shown * FINER / 128.0).ceil() as i32 * 128).min(PICTURE_FINEST));
        self.size_pictures(gl, px);

        gl.BindFramebuffer(ffi::FRAMEBUFFER, self.fbo);
        gl.FramebufferRenderbuffer(ffi::FRAMEBUFFER, ffi::DEPTH_ATTACHMENT, ffi::RENDERBUFFER, self.depth);
        gl.Viewport(0, 0, px, px);
        gl.Disable(ffi::BLEND);
        gl.Disable(ffi::SCISSOR_TEST);
        gl.Enable(ffi::DEPTH_TEST);
        gl.DepthFunc(ffi::LESS);
        gl.DepthMask(ffi::TRUE);
        gl.UseProgram(self.program);
        let light = Vec3::new(0.55, 0.6, 0.58).normalize();
        gl.Uniform3f(self.loc[5], light.x, light.y, light.z);
        // One picture of it: through `rect` of `eye`'s view into picture `slot`, the figure
        // turned by `turn` (about its own upright, for a look at itself; else as it stands).
        let draw_picture = |slot: usize, eye: &Eye, rect: [f32; 4], turn: Mat4| {
            #[allow(unused_unsafe)]
            unsafe {
                let vp = eye.view_projection();
                let crop = crop_matrix(rect);
                gl.BindFramebuffer(ffi::FRAMEBUFFER, self.fbo);
                gl.FramebufferTexture2D(ffi::FRAMEBUFFER, ffi::COLOR_ATTACHMENT0, ffi::TEXTURE_2D, self.pictures[slot], 0);
                if self.samples > 1 {
                    gl.BindFramebuffer(ffi::FRAMEBUFFER, self.msaa.0);
                }
                gl.ClearColor(0.0, 0.0, 0.0, 0.0);
                gl.ClearDepthf(1.0);
                gl.Clear(ffi::COLOR_BUFFER_BIT | ffi::DEPTH_BUFFER_BIT);
                let eye_at = eye.position.as_vec3();
                if let Some((place, gpu)) = &model {
                    self.draw_model(gl, gpu, crop * vp, turn * *place, light, eye_at);
                    gl.UseProgram(self.program);
                }
                gl.Uniform3f(self.loc[6], eye_at.x, eye_at.y, eye_at.z);
                for part in &parts {
                    let mesh = if part.cylinder { &self.cylinder } else { &self.sphere };
                    let placed = turn * part.model;
                    let mvp = crop * vp * placed;
                    let normal = Mat3::from_mat4(placed).inverse().transpose();
                    gl.UniformMatrix4fv(self.loc[0], 1, ffi::FALSE, mvp.to_cols_array().as_ptr());
                    gl.UniformMatrix4fv(self.loc[1], 1, ffi::FALSE, placed.to_cols_array().as_ptr());
                    gl.UniformMatrix3fv(self.loc[2], 1, ffi::FALSE, normal.to_cols_array().as_ptr());
                    gl.Uniform3f(self.loc[3], part.color.x, part.color.y, part.color.z);
                    gl.Uniform3f(self.loc[4], part.emissive.x, part.emissive.y, part.emissive.z);
                    gl.Uniform1f(self.loc[7], part.gloss);
                    gl.BindVertexArray(mesh.vao);
                    gl.DrawElements(ffi::TRIANGLES, mesh.count, ffi::UNSIGNED_SHORT, std::ptr::null());
                }
                // The samples into the picture: each pixel as much of the figure as covers it.
                if self.samples > 1 {
                    gl.BindFramebuffer(ffi::READ_FRAMEBUFFER, self.msaa.0);
                    gl.BindFramebuffer(ffi::DRAW_FRAMEBUFFER, self.fbo);
                    gl.BlitFramebuffer(0, 0, px, px, 0, 0, px, px, ffi::COLOR_BUFFER_BIT, ffi::NEAREST);
                }
            }
        };
        // **The assistant looks at itself** (`{"do": "self"}`): its figure as it is now -- what it
        // wears, how it stands -- from the front, the side and the back, each drawn as the eye's
        // picture is and read back, before the eyes' own pictures are drawn over them. Turned
        // about its own upright, so that the light it stands in falls on each side in turn.
        if wanted && crate::assist::self_wanted() {
            let views: Vec<Vec<u8>> = match eyes.first().and_then(|eye| crop_of(&eye.view_projection(), middle, reach_m).map(|rect| (eye, rect))) {
                Some((eye, rect)) => [0.0f32, 90.0, 180.0]
                    .iter()
                    .map(|degrees| {
                        let upright = at.as_vec3();
                        let turn = Mat4::from_translation(upright) * Mat4::from_rotation_z(degrees.to_radians()) * Mat4::from_translation(-upright);
                        draw_picture(0, eye, rect, turn);
                        let mut raw = vec![0u8; (px * px * 4) as usize];
                        gl.BindFramebuffer(ffi::FRAMEBUFFER, self.fbo);
                        gl.ReadPixels(0, 0, px, px, ffi::RGBA, ffi::UNSIGNED_BYTE, raw.as_mut_ptr() as *mut _);
                        raw
                    })
                    .collect(),
                None => Vec::new(),
            };
            crate::assist::self_read(views, px as u32);
        }
        // Upright in the room, as it is drawn.
        for (index, eye) in eyes.iter().enumerate().take(2) {
            let slot = match eye.side {
                EyeSide::Left => 0,
                EyeSide::Right => 1,
            };
            let vp = eye.view_projection();
            let Some(rect) = crop_of(&vp, middle, reach_m) else {
                live.rects[slot] = None;
                continue;
            };
            live.rects[slot] = Some(rect);
            draw_picture(slot, eye, rect, Mat4::IDENTITY);
            gl.BindTexture(ffi::TEXTURE_2D, self.pictures[slot]);
            gl.GenerateMipmap(ffi::TEXTURE_2D);
            let _ = index;
        }
        gl.BindVertexArray(0);
        gl.Disable(ffi::DEPTH_TEST);
        gl.BindFramebuffer(ffi::FRAMEBUFFER, previous_fbo as u32);
        gl.Viewport(viewport[0], viewport[1], viewport[2], viewport[3]);
        gl.Enable(ffi::BLEND);
    }

    /// The pictures drawn into, at `px` pixels square: larger for a figure made larger.
    unsafe fn size_pictures(&self, gl: &ffi::Gles2, px: i32) {
        if self.picture.get() == px {
            return;
        }
        self.picture.set(px);
        for t in self.pictures {
            gl.BindTexture(ffi::TEXTURE_2D, t);
            gl.TexImage2D(ffi::TEXTURE_2D, 0, ffi::RGBA8 as i32, px, px, 0, ffi::RGBA, ffi::UNSIGNED_BYTE, std::ptr::null());
        }
        gl.BindRenderbuffer(ffi::RENDERBUFFER, self.depth);
        gl.RenderbufferStorage(ffi::RENDERBUFFER, ffi::DEPTH_COMPONENT16, px, px);
        if self.samples > 1 {
            let (fbo, color, depth) = self.msaa;
            gl.BindRenderbuffer(ffi::RENDERBUFFER, color);
            gl.RenderbufferStorageMultisample(ffi::RENDERBUFFER, self.samples, ffi::RGBA8, px, px);
            gl.BindRenderbuffer(ffi::RENDERBUFFER, depth);
            gl.RenderbufferStorageMultisample(ffi::RENDERBUFFER, self.samples, ffi::DEPTH_COMPONENT16, px, px);
            let mut was = 0;
            gl.GetIntegerv(ffi::FRAMEBUFFER_BINDING, &mut was);
            gl.BindFramebuffer(ffi::FRAMEBUFFER, fbo);
            gl.FramebufferRenderbuffer(ffi::FRAMEBUFFER, ffi::COLOR_ATTACHMENT0, ffi::RENDERBUFFER, color);
            gl.FramebufferRenderbuffer(ffi::FRAMEBUFFER, ffi::DEPTH_ATTACHMENT, ffi::RENDERBUFFER, depth);
            gl.BindFramebuffer(ffi::FRAMEBUFFER, was as u32);
        }
        gl.BindRenderbuffer(ffi::RENDERBUFFER, 0);
    }

    /// Wait, up to `timeout`, for a figure being read: for a test's single picture, which would
    /// otherwise be taken before the file is read.
    pub fn settle_figure(&self, timeout: std::time::Duration) {
        let mut chosen = self.chosen.borrow_mut();
        if let Chosen::Reading { path, rx } = &*chosen {
            if let Ok(result) = rx.recv_timeout(timeout) {
                *chosen = Chosen::Read { path: path.clone(), result: Some(result) };
            }
        }
    }

    /// Where the figure is in the room, while it is shown: where its voice comes from.
    pub fn position(&self) -> Option<DVec3> {
        let live = self.live.borrow();
        live.at.filter(|_| live.shown > 0.0)
    }

    /// Whether `ray` is on the figure, shown: a press there is the figure's, before any window's
    /// -- it is drawn in front of them.
    pub fn hit(&self, ray: &spatiand_render::Ray) -> bool {
        let live = self.live.borrow();
        live.shown > 0.5 && live.stand.is_some_and(|stand| place::hit(&stand, ray))
    }

    /// Pressed along `ray`, on it ([`Self::hit`]): taken hold of, to be put somewhere else -- or,
    /// pressed again soon after a press that went nowhere, put back where it stands by itself.
    /// Then what is to be kept of where the buddy put it: `(character, put)`.
    pub fn press(&self, ray: &spatiand_render::Ray) -> Option<(String, place::Put)> {
        let mut live = self.live.borrow_mut();
        let stand = live.stand?;
        let (beside, put) = (live.beside, live.put);
        let back = live.grip.press(ray, stand, beside, put, Instant::now())?;
        if beside {
            live.side = None;
        }
        live.put = back;
        log::info!("avatar: {} put back where it stands by itself", if live.key.is_empty() { "the figure" } else { &live.key });
        Some((live.key.clone(), back))
    }

    /// The pointer, moved along `ray` while the figure is held: it goes with it.
    pub fn drag(&self, ray: &spatiand_render::Ray) {
        self.live.borrow_mut().grip.drag(ray);
    }

    /// Let go of: where the buddy has put it now, `(character, put)`, if they moved it.
    pub fn let_go(&self) -> Option<(String, place::Put)> {
        let mut live = self.live.borrow_mut();
        let (window, head, put) = (live.window, live.head, live.put);
        let now = live.grip.let_go(window.as_ref(), head, put)?;
        live.put = now;
        log::info!("avatar: {} put {:?}", if live.key.is_empty() { "the figure" } else { &live.key }, if live.beside { now.beside.map(|b| format!("{b:?}")) } else { now.corner.map(|c| format!("{c:?}")) });
        Some((live.key.clone(), now))
    }

    /// Not held any more: the room's pointer went to something else (a menu opened).
    pub fn let_go_unplaced(&self) {
        self.live.borrow_mut().grip.cancel();
    }

    /// The box it stands in as last drawn, while it is shown: for a test to press on it.
    pub fn stand(&self) -> Option<place::Stand> {
        let live = self.live.borrow();
        live.stand.filter(|_| live.shown > 0.0)
    }

    /// At once where it is going rather than on its way there, at the next [`Self::prepare`]: for
    /// a test's single picture of where it stands.
    pub fn arrive(&self) {
        self.live.borrow_mut().at = None;
    }

    /// Lay the figure's picture into this eye, after the windows: it floats nearer than they do.
    ///
    /// # Safety
    /// The GL context must be current.
    pub unsafe fn draw(&self, gl: &ffi::Gles2, eye: &Eye) {
        let live = self.live.borrow();
        let slot = match eye.side {
            EyeSide::Left => 0,
            EyeSide::Right => 1,
        };
        let Some([x0, x1, y0, y1]) = live.rects[slot] else { return };
        let mvp = Mat4::from_translation(Vec3::new((x0 + x1) * 0.5, (y0 + y1) * 0.5, 0.0)) * Mat4::from_scale(Vec3::new(x1 - x0, y1 - y0, 1.0));
        gl.UseProgram(self.lay_program);
        gl.Enable(ffi::BLEND);
        gl.BlendFunc(ffi::ONE, ffi::ONE_MINUS_SRC_ALPHA);
        gl.ActiveTexture(ffi::TEXTURE0);
        gl.BindTexture(ffi::TEXTURE_2D, self.pictures[slot]);
        gl.Uniform1i(self.lay_loc[1], 0);
        gl.Uniform1f(self.lay_loc[2], live.shown);
        gl.UniformMatrix4fv(self.lay_loc[0], 1, ffi::FALSE, mvp.to_cols_array().as_ptr());
        gl.BindVertexArray(self.lay_quad);
        gl.DrawArrays(ffi::TRIANGLES, 0, 6);
        gl.BindVertexArray(0);
        // What every other draw expects.
        gl.BlendFunc(ffi::SRC_ALPHA, ffi::ONE_MINUS_SRC_ALPHA);
    }

    /// Read the buddy's chosen figure when it changes, and once read, put it on the GPU. `None`
    /// is the robot.
    unsafe fn choose(&self, gl: &ffi::Gles2, path: Option<String>) {
        let mut chosen = self.chosen.borrow_mut();
        let current = match &*chosen {
            Chosen::None => None,
            Chosen::Reading { path, .. } | Chosen::Read { path, .. } | Chosen::Ready { path, .. } | Chosen::Unreadable { path } => Some(path.clone()),
        };
        if current != path {
            // The figure worn until now gives back what it held: a VRM's pictures are tens of
            // megabytes.
            if let Chosen::Ready { gpu, .. } = &*chosen {
                gpu.free(gl);
            }
            *chosen = match path {
                None => Chosen::None,
                Some(path) => {
                    let (tx, rx) = std::sync::mpsc::channel();
                    let file = path.clone();
                    std::thread::Builder::new()
                        .name("figure".into())
                        .spawn(move || {
                            let _ = tx.send(crate::figure::read(std::path::Path::new(&file)));
                        })
                        .ok();
                    log::info!("avatar: reading the figure {path}");
                    Chosen::Reading { path, rx }
                }
            };
            return;
        }
        let read = match &mut *chosen {
            Chosen::Reading { rx, .. } => rx.try_recv().ok(),
            Chosen::Read { result, .. } => result.take(),
            _ => None,
        };
        if let (Some(read), Chosen::Reading { path, .. } | Chosen::Read { path, .. }) = (read, &*chosen) {
            let path = path.clone();
            *chosen = match read {
                Ok(figure) => {
                    let clips: Vec<&str> = figure.skeleton.clips.iter().map(|c| c.name.as_str()).collect();
                    log::info!(
                        "avatar: {path} read: {} parts, {} pictures, {} joints in {} skins, {} bodies to pose, expressions {:?}, animations {clips:?}, options {:?}",
                        figure.parts.len(),
                        figure.pictures.len(),
                        figure.skeleton.skins.iter().map(|s| s.joints.len()).sum::<usize>(),
                        figure.skeleton.skins.len(),
                        figure.skeleton.bodies.len(),
                        figure.expressions.keys().collect::<Vec<_>>(),
                        figure.groups
                    );
                    Chosen::Ready { path, gpu: ModelGpu::upload(gl, figure) }
                }
                Err(why) => {
                    log::warn!("avatar: the figure {path} could not be read: {why}; the robot stays");
                    Chosen::Unreadable { path }
                }
            };
        }
    }

    unsafe fn draw_model(&self, gl: &ffi::Gles2, gpu: &ModelGpu, vp: Mat4, place: Mat4, light: Vec3, eye: Vec3) {
        gl.UseProgram(self.model_program);
        // A part with no colours painted on it is white where they would be.
        gl.VertexAttrib4f(3, 1.0, 1.0, 1.0, 1.0);
        let normal = Mat3::from_mat4(place).inverse().transpose();
        let mvp = vp * place;
        gl.UniformMatrix4fv(self.model_loc[0], 1, ffi::FALSE, mvp.to_cols_array().as_ptr());
        gl.UniformMatrix4fv(self.model_loc[1], 1, ffi::FALSE, place.to_cols_array().as_ptr());
        gl.UniformMatrix3fv(self.model_loc[2], 1, ffi::FALSE, normal.to_cols_array().as_ptr());
        gl.Uniform1i(self.model_loc[3], 0);
        gl.Uniform3f(self.model_loc[6], light.x, light.y, light.z);
        gl.Uniform3f(self.model_loc[7], eye.x, eye.y, eye.z);
        gl.ActiveTexture(ffi::TEXTURE0);
        if self.samples > 1 {
            gl.Enable(ffi::SAMPLE_ALPHA_TO_COVERAGE);
        }
        for part in gpu.parts.iter().filter(|p| p.shown) {
            let material = gpu.materials.get(part.material);
            // A colour asked for the material takes the place of its own: a picture on it is
            // tinted by it, as glTF's base colour tints its texture.
            let color = gpu.tints.get(part.material).copied().flatten().or(material.map(|m| m.color)).unwrap_or([1.0; 4]);
            let texture = material.and_then(|m| m.texture).and_then(|t| gpu.textures.get(t)).copied().unwrap_or(self.white);
            gl.BindTexture(ffi::TEXTURE_2D, texture);
            gl.Uniform4f(self.model_loc[4], color[0], color[1], color[2], color[3]);
            gl.Uniform1f(self.model_loc[5], material.map_or(0.0, |m| m.cutoff).max(0.02));
            gl.Uniform1f(self.model_loc[8], material.map_or(0.0, |m| kind_of(&m.name)));
            gl.BindVertexArray(part.vao);
            gl.DrawElements(ffi::TRIANGLES, part.count, ffi::UNSIGNED_INT, std::ptr::null());
        }
        gl.Disable(ffi::SAMPLE_ALPHA_TO_COVERAGE);
        gl.BindVertexArray(0);
    }

    /// The robot, part by part, at `at`, facing the buddy, at time `t`.
    fn figure_parts(&self, at: DVec3, t: f32, live: &Live) -> Vec<Part> {
        let since = live.mood_since.elapsed().as_secs_f32();
        let mood = live.mood;
        let pose = &live.pose;
        let (base, head) = frames(at, t, live);

        let white = Vec3::new(0.90, 0.93, 0.97);
        let teal = Vec3::new(0.09, 0.90, 0.75);
        let none = Vec3::ZERO;

        // Blinking: a tenth of a second, every few, not in step with anything -- and not while
        // its eyes are a line reading what was said.
        let cycle = (t * 0.27).fract();
        let blink = if cycle < 0.035 && mood != Mood::Transcribing { 0.12 } else { 1.0 };
        let (mut open, mut up, mut side) = (pose.open, pose.look_up, pose.look_side);
        match mood {
            Mood::Happy if since < 2.0 => (open, up) = (0.32, 0.004),
            Mood::Transcribing => side += 0.009 * (t * 7.0).sin(),
            Mood::Hearing => open += 0.15 * live.level,
            _ => {}
        }
        let talking = mood == Mood::Talking;
        let mouth_open = if talking { 0.35 + 0.65 * ((t * 11.0).sin() * 0.5 + 0.5) * ((t * 3.7).sin() * 0.3 + 0.7) } else { 0.0 };
        let glow = 1.0 + 0.25 * (t * 2.2).sin();

        let mut parts = vec![
            // The body, and a light on its front.
            Part::sphere(base * scaled(Vec3::ZERO, Vec3::new(0.060, 0.066, 0.075)), white, none, 0.6),
            Part::sphere(base * scaled(Vec3::new(0.057, 0.0, -0.002), Vec3::new(0.005, 0.011, 0.007)), none, teal * 0.9 * glow, 0.0),
            // The head, its visor, eyes and mouth.
            Part::sphere(head * scaled(Vec3::ZERO, Vec3::new(0.070, 0.086, 0.064)), white, none, 0.7),
            Part::sphere(head * scaled(Vec3::new(0.030, 0.0, 0.0), Vec3::new(0.046, 0.073, 0.046)), Vec3::new(0.04, 0.05, 0.08), none, 1.0),
            Part::sphere(head * scaled(Vec3::new(0.074, 0.024 + side, 0.007 + up), Vec3::new(0.005, 0.011, 0.016 * open * blink)), none, teal * 1.1, 0.0),
            Part::sphere(head * scaled(Vec3::new(0.074, -0.024 + side, 0.007 + up), Vec3::new(0.005, 0.011, 0.016 * open * blink)), none, teal * 1.1, 0.0),
        ];
        if talking || mood == Mood::Happy {
            let width = if talking { 0.012 } else { 0.016 };
            parts.push(Part::sphere(head * scaled(Vec3::new(0.074, 0.0, -0.017), Vec3::new(0.004, width, 0.002 + 0.006 * mouth_open)), none, teal * 0.8, 0.0));
        }
        // The antenna's stalk; its tip is among the signs.
        parts.push(Part::cylinder(head * scaled(Vec3::new(0.0, 0.0, 0.075), Vec3::new(0.003, 0.003, 0.03)), white, none, 0.4));

        // Arms, each from its shoulder towards where its hand should be, and what moves on top:
        // a swing at rest, typing, a hand writing, a gesture while it talks, a wave.
        let waving = live.wave_since.map(|w| w.elapsed().as_secs_f32()).filter(|w| *w < 1.8);
        for (i, side) in [1.0f32, -1.0].into_iter().enumerate() {
            let mut hand = pose.hands[i];
            match mood {
                Mood::Idle | Mood::Listening | Mood::Checking | Mood::Attentive => hand.x += 0.008 * (t * 1.3 + side).sin(),
                Mood::Working => hand.z += 0.007 * (t * 16.0 + side * 1.6).sin(),
                Mood::Transcribing if i == 1 => hand += Vec3::new(0.004 * (t * 9.0).cos(), 0.004 * (t * 9.0).sin(), 0.0),
                Mood::Talking if i == 1 => hand += Vec3::new(0.012 * (t * 2.6).sin(), 0.0, 0.014 * (t * 2.6 + 0.7).sin()),
                _ => {}
            }
            if let (1, Some(w)) = (i, waving) {
                hand = Vec3::new(0.02, -0.05 + 0.014 * (w * 12.0).sin(), 0.058);
            }
            let shoulder = Vec3::new(0.0, 0.074 * side, 0.025);
            let reach = glam::Quat::from_rotation_arc(Vec3::NEG_Z, hand.normalize_or(Vec3::NEG_Z));
            let arm = base * Mat4::from_translation(shoulder) * Mat4::from_quat(reach);
            parts.push(Part::sphere(arm * scaled(Vec3::new(0.0, 0.0, -0.035), Vec3::new(0.017, 0.017, 0.042)), white, none, 0.5));
        }
        parts.extend(signs(head, t, live, true));
        parts
    }

    /// Over a buddy's own figure, the robot's signs of what it is doing, as if its head were
    /// just under them: what the figure's face cannot say on its own. `top` is how far above where
    /// it floats the figure's head is, metres: the antenna's light a little over it (it was drawn
    /// at the robot's chin height before 2026-11-19, which is a figure's neck).
    fn signs_over(&self, at: DVec3, t: f32, live: &Live, top: f32) -> Vec<Part> {
        let (base, _) = frames(at, t, live);
        // `base` is in the robot's measure; the tip is 0.094 of it above the head.
        let scale = SIZE * live.size;
        let head = (top + 0.012 * live.size) / scale - 0.094;
        signs(base * Mat4::from_translation(Vec3::new(0.0, 0.0, head)), t, live, false)
    }
}

/// Where the robot's body and head are: facing the buddy, bobbing, leaning and turning its head
/// as its pose has it.
fn frames(at: DVec3, t: f32, live: &Live) -> (Mat4, Mat4) {
    let since = live.mood_since.elapsed().as_secs_f32();
    let pose = &live.pose;
    let to_eye = (-at).as_vec3();
    let face_yaw = to_eye.y.atan2(to_eye.x) + live.turn;
    // A hop for joy, once.
    let hop = if live.mood == Mood::Happy && since < 0.5 { 0.012 * (since * std::f32::consts::TAU).sin().max(0.0) } else { 0.0 };
    let size = SIZE * live.size;
    let bob = 0.006 * size * (t * 1.6).sin() + hop * size;
    let base = Mat4::from_translation(at.as_vec3() + Vec3::new(0.0, 0.0, bob)) * Mat4::from_rotation_z(face_yaw) * Mat4::from_scale(Vec3::splat(size)) * Mat4::from_rotation_y(pose.lean);
    // A little life in the head when the pose leaves it still; more for listening.
    let (nod, tilt) = match live.mood {
        Mood::Listening | Mood::Checking => (0.0, 0.10 * (t * 0.7).sin()),
        Mood::Hearing => (0.02 * live.level * (t * 5.0).sin(), 0.03 * (t * 1.1).sin()),
        Mood::Idle | Mood::Talking | Mood::Happy => (0.03 * (t * 0.9).sin(), 0.04 * (t * 0.6).sin()),
        _ => (0.0, 0.02 * (t * 0.8).sin()),
    };
    let head = base * Mat4::from_translation(Vec3::new(0.0, 0.0, 0.115)) * Mat4::from_rotation_y(pose.nod + nod) * Mat4::from_rotation_x(pose.tilt + tilt);
    (base, head)
}

/// What the figure is doing, as lights about its head (`head` is where the robot's head is):
/// the antenna's tip, the lights at its ears, and what each step of an answer shows. The ears
/// are the robot's only: on a buddy's figure they would float off its face.
fn signs(head: Mat4, t: f32, live: &Live, ears: bool) -> Vec<Part> {
    let teal = Vec3::new(0.09, 0.90, 0.75);
    let blue = Vec3::new(0.22, 0.65, 0.97);
    let violet = Vec3::new(0.56, 0.42, 0.95);
    let amber = Vec3::new(1.0, 0.66, 0.16);
    let green = Vec3::new(0.35, 0.95, 0.45);
    let none = Vec3::ZERO;
    let level = live.level;
    let on_off = |hz: f32| if (t * hz).fract() < 0.5 { 1.0 } else { 0.3 };
    let mut parts = Vec::new();

    // The antenna's tip says what it is doing; listening, it glows with the room's sound.
    let tip = match live.mood {
        Mood::Idle => blue * 0.25,
        Mood::Listening => teal * (0.45 + 0.9 * level),
        Mood::Checking => amber * (0.35 + 0.6 * on_off(3.0)),
        Mood::Attentive => teal * (1.0 + 0.15 * (t * 2.0).sin()),
        Mood::Hearing => teal * (0.9 + 1.2 * level),
        Mood::Transcribing => amber * 1.2,
        Mood::Thinking => blue * (0.7 + 0.7 * on_off(5.0)),
        Mood::Pondering => violet * 1.2,
        Mood::Working => green * (0.6 + 0.6 * on_off(4.0)),
        Mood::Talking => blue * 1.1,
        Mood::Happy => teal * 1.1,
    };
    let tip_size = if live.mood == Mood::Hearing { 0.009 * (1.0 + 0.5 * level) } else { 0.009 };
    parts.push(Part::sphere(head * scaled(Vec3::new(0.0, 0.0, 0.094), Vec3::splat(tip_size)), none, tip, 0.0));

    // In a conversation, the lights at its ears are lit: it is listening for more, no name needed.
    if ears && matches!(live.mood, Mood::Attentive | Mood::Hearing) {
        let lit = if live.mood == Mood::Hearing { 0.9 + 1.0 * level } else { 1.0 };
        for side in [1.0f32, -1.0] {
            parts.push(Part::sphere(head * scaled(Vec3::new(0.004, 0.087 * side, 0.004), Vec3::new(0.006, 0.004, 0.013)), none, teal * lit, 0.0));
        }
    }
    match live.mood {
        // The buddy's voice, drawn in as dots towards the cupped ear.
        Mood::Hearing => {
            for k in 0..3 {
                let phase = (t * 1.8 - k as f32 / 3.0).rem_euclid(1.0);
                let at = Vec3::new(0.012, -0.1 - 0.045 * (1.0 - phase), 0.012);
                let brightness = (0.35 + 1.3 * level) * (phase * std::f32::consts::PI).sin();
                parts.push(Part::sphere(head * scaled(at, Vec3::splat(0.0055)), none, teal * brightness, 0.0));
            }
        }
        // Written down: three dots over its head, lit in turn.
        Mood::Transcribing => {
            let lit = (t * 4.0) as usize % 3;
            for k in 0..3 {
                let at = Vec3::new(0.0, 0.018 * (k as f32 - 1.0), 0.124);
                parts.push(Part::sphere(head * scaled(at, Vec3::splat(0.0065)), none, amber * if k == lit { 1.4 } else { 0.35 }, 0.0));
            }
        }
        // The small model: one quick spark round its head, with a short tail.
        Mood::Thinking => {
            for k in 0..3 {
                let a = t * 6.5 - k as f32 * 0.32;
                let at = Vec3::new(0.05 * a.cos(), 0.062 * a.sin(), 0.098 + 0.008 * (a * 2.0).sin());
                parts.push(Part::sphere(head * scaled(at, Vec3::splat(0.008 * (1.0 - 0.28 * k as f32))), none, blue * (1.4 - 0.4 * k as f32), 0.0));
            }
        }
        // The larger model: three dots in the mark's colours, circling slowly over its head.
        Mood::Pondering => {
            for (k, color) in [teal, blue, violet].into_iter().enumerate() {
                let a = t * 2.4 + k as f32 * std::f32::consts::TAU / 3.0;
                let at = Vec3::new(0.045 * a.cos(), 0.055 * a.sin(), 0.115 + 0.008 * (a * 2.0).sin());
                parts.push(Part::sphere(head * scaled(at, Vec3::splat(0.008)), none, color * 1.2, 0.0));
            }
        }
        _ => {}
    }
    parts
}

struct Part {
    model: Mat4,
    color: Vec3,
    emissive: Vec3,
    gloss: f32,
    cylinder: bool,
}

impl Part {
    fn sphere(model: Mat4, color: Vec3, emissive: Vec3, gloss: f32) -> Part {
        Part { model, color, emissive, gloss, cylinder: false }
    }

    fn cylinder(model: Mat4, color: Vec3, emissive: Vec3, gloss: f32) -> Part {
        Part { model, color, emissive, gloss, cylinder: true }
    }
}

fn scaled(at: Vec3, size: Vec3) -> Mat4 {
    Mat4::from_translation(at) * Mat4::from_scale(size)
}

/// The part of an eye's view a sphere at `middle` of `reach` covers, in its normalised device
/// coordinates, a little more for safety; `None` when it is behind the eye.
fn crop_of(vp: &Mat4, middle: Vec3, reach: f32) -> Option<[f32; 4]> {
    let [x0, x1, y0, y1] = extent_of(vp, middle, reach)?;
    // Square, so the picture's pixels are square on the glass.
    let (cx, cy) = ((x0 + x1) * 0.5, (y0 + y1) * 0.5);
    let half = (x1 - x0).max(y1 - y0) * 0.5;
    let (hx, hy) = (half, half);
    if cx + hx < -1.2 || cx - hx > 1.2 || cy + hy < -1.2 || cy - hy > 1.2 {
        return None;
    }
    Some([cx - hx, cx + hx, cy - hy, cy + hy])
}

/// How far across and up an eye's view a sphere at `middle` of `reach` really goes, in its
/// normalised device coordinates; `None` when it is behind the eye.
fn extent_of(vp: &Mat4, middle: Vec3, reach: f32) -> Option<[f32; 4]> {
    let mut x0 = f32::MAX;
    let mut x1 = f32::MIN;
    let mut y0 = f32::MAX;
    let mut y1 = f32::MIN;
    for corner in 0..8 {
        let offset = Vec3::new(
            if corner & 1 == 0 { -reach } else { reach },
            if corner & 2 == 0 { -reach } else { reach },
            if corner & 4 == 0 { -reach } else { reach },
        );
        let clip = *vp * (middle + offset).extend(1.0);
        if clip.w <= 0.01 {
            return None;
        }
        let ndc = clip.truncate() / clip.w;
        x0 = x0.min(ndc.x);
        x1 = x1.max(ndc.x);
        y0 = y0.min(ndc.y);
        y1 = y1.max(ndc.y);
    }
    Some([x0, x1, y0, y1])
}

/// The clip-space transform that makes the crop `rect` the whole of what is drawn.
fn crop_matrix([x0, x1, y0, y1]: [f32; 4]) -> Mat4 {
    let sx = 2.0 / (x1 - x0);
    let sy = 2.0 / (y1 - y0);
    let (cx, cy) = ((x0 + x1) * 0.5, (y0 + y1) * 0.5);
    Mat4::from_cols(Vec4::new(sx, 0.0, 0.0, 0.0), Vec4::new(0.0, sy, 0.0, 0.0), Vec4::new(0.0, 0.0, 1.0, 0.0), Vec4::new(-sx * cx, -sy * cy, 0.0, 1.0))
}

/// Positions and normals, and triangles over them.
struct Shape {
    vertices: Vec<f32>,
    indices: Vec<u16>,
}

fn sphere_mesh(stacks: u16, slices: u16) -> Shape {
    let mut vertices = Vec::new();
    for i in 0..=stacks {
        let phi = std::f32::consts::PI * i as f32 / stacks as f32;
        for j in 0..=slices {
            let theta = std::f32::consts::TAU * j as f32 / slices as f32;
            let n = Vec3::new(phi.sin() * theta.cos(), phi.sin() * theta.sin(), phi.cos());
            vertices.extend_from_slice(&[n.x, n.y, n.z, n.x, n.y, n.z]);
        }
    }
    let mut indices = Vec::new();
    let row = slices + 1;
    for i in 0..stacks {
        for j in 0..slices {
            let a = i * row + j;
            let b = a + row;
            indices.extend_from_slice(&[a, b, a + 1, a + 1, b, b + 1]);
        }
    }
    Shape { vertices, indices }
}

fn cylinder_mesh(slices: u16) -> Shape {
    let mut vertices = Vec::new();
    for j in 0..=slices {
        let theta = std::f32::consts::TAU * j as f32 / slices as f32;
        let (x, y) = (theta.cos(), theta.sin());
        vertices.extend_from_slice(&[x, y, -0.5, x, y, 0.0]);
        vertices.extend_from_slice(&[x, y, 0.5, x, y, 0.0]);
    }
    let mut indices = Vec::new();
    for j in 0..slices {
        let a = j * 2;
        indices.extend_from_slice(&[a, a + 2, a + 1, a + 1, a + 2, a + 3]);
    }
    Shape { vertices, indices }
}

unsafe fn upload(gl: &ffi::Gles2, shape: &Shape) -> Mesh {
    let mut vao = 0;
    gl.GenVertexArrays(1, &mut vao);
    gl.BindVertexArray(vao);
    let mut buffers = [0u32; 2];
    gl.GenBuffers(2, buffers.as_mut_ptr());
    gl.BindBuffer(ffi::ARRAY_BUFFER, buffers[0]);
    gl.BufferData(ffi::ARRAY_BUFFER, (shape.vertices.len() * 4) as isize, shape.vertices.as_ptr() as *const _, ffi::STATIC_DRAW);
    gl.BindBuffer(ffi::ELEMENT_ARRAY_BUFFER, buffers[1]);
    gl.BufferData(ffi::ELEMENT_ARRAY_BUFFER, (shape.indices.len() * 2) as isize, shape.indices.as_ptr() as *const _, ffi::STATIC_DRAW);
    gl.EnableVertexAttribArray(0);
    gl.VertexAttribPointer(0, 3, ffi::FLOAT, ffi::FALSE, 24, std::ptr::null());
    gl.EnableVertexAttribArray(1);
    gl.VertexAttribPointer(1, 3, ffi::FLOAT, ffi::FALSE, 24, 12 as *const _);
    gl.BindVertexArray(0);
    Mesh { vao, count: shape.indices.len() as i32 }
}

unsafe fn quad(gl: &ffi::Gles2) -> u32 {
    let verts: [f32; 12] = [-0.5, -0.5, 0.5, -0.5, 0.5, 0.5, -0.5, -0.5, 0.5, 0.5, -0.5, 0.5];
    let mut vbo = 0;
    gl.GenBuffers(1, &mut vbo);
    gl.BindBuffer(ffi::ARRAY_BUFFER, vbo);
    gl.BufferData(ffi::ARRAY_BUFFER, std::mem::size_of_val(&verts) as isize, verts.as_ptr() as *const _, ffi::STATIC_DRAW);
    let mut vao = 0;
    gl.GenVertexArrays(1, &mut vao);
    gl.BindVertexArray(vao);
    gl.BindBuffer(ffi::ARRAY_BUFFER, vbo);
    gl.EnableVertexAttribArray(0);
    gl.VertexAttribPointer(0, 2, ffi::FLOAT, ffi::FALSE, 8, std::ptr::null());
    gl.BindVertexArray(0);
    vao
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_body_with_no_animations_stands_at_ease() {
        // Its four arm parts read, each aimed down: none of the words is lost to a misreading.
        assert_eq!(super::AT_EASE.len(), 4);
        assert!(super::AT_EASE.iter().all(|(part, _)| part.ends_with("_upper_arm") || part.ends_with("_forearm")));
    }

    #[test]
    fn parts_are_lit_by_what_they_are() {
        // MakeHuman's names and VRoid's alike.
        assert_eq!(kind_of("skin"), 1.0);
        assert_eq!(kind_of("N00_000_00_Body_00_SKIN"), 1.0);
        assert_eq!(kind_of("hair.001"), 2.0);
        assert_eq!(kind_of("eyes"), 3.0);
        assert_eq!(kind_of("N00_000_00_EyeIris_00_EYE"), 3.0);
        assert_eq!(kind_of("lashes"), 4.0);
        assert_eq!(kind_of("brows"), 4.0);
        assert_eq!(kind_of("N00_000_00_FaceEyelash_00_FACE"), 4.0);
        assert_eq!(kind_of("tshirt"), 0.0);
    }

    #[test]
    fn the_crop_fills_the_picture() {
        let m = crop_matrix([0.2, 0.6, -0.4, 0.0]);
        // A point at the crop's lower left corner lands on the picture's.
        let p = m * Vec4::new(0.2, -0.4, 0.5, 1.0);
        assert!((p.x + 1.0).abs() < 1e-5 && (p.y + 1.0).abs() < 1e-5);
        let q = m * Vec4::new(0.6 * 2.0, 0.0, 0.5, 2.0);
        assert!((q.x / q.w - 1.0).abs() < 1e-5 && (q.y / q.w - 1.0).abs() < 1e-5);
    }

    #[test]
    fn a_figure_in_front_is_cropped_square_and_one_behind_is_not() {
        let vp = glam::camera::rh::proj::opengl::perspective(0.7, 16.0 / 9.0, 0.05, 100.0);
        let rect = crop_of(&vp, Vec3::new(0.0, 0.0, -1.3), 0.17).unwrap();
        assert!(rect[0] < 0.0 && rect[1] > 0.0);
        assert!(crop_of(&vp, Vec3::new(0.0, 0.0, 1.3), 0.17).is_none());
    }
}

/// The buddy's own figure, as far as it has got.
enum Chosen {
    None,
    Reading { path: String, rx: std::sync::mpsc::Receiver<Result<crate::figure::Figure, String>> },
    /// Read, waiting to be put on the GPU (see [`Avatar::settle_figure`]).
    Read { path: String, result: Option<Result<crate::figure::Figure, String>> },
    Ready { path: String, gpu: ModelGpu },
    Unreadable { path: String },
}

struct GpuPart {
    vao: u32,
    /// Positions, normals, uvs, indices, colours.
    buffers: [u32; 5],
    count: i32,
    material: usize,
    mesh: usize,
    /// For its face: where it stands, and how each target moves it.
    rest: Vec<[f32; 3]>,
    targets: Vec<Vec<[f32; 3]>>,
    /// How a pose moves it, and which group's option it is.
    moves: crate::figure::Moves,
    option: Option<(String, String)>,
    /// Shown with the options chosen now.
    shown: bool,
}

struct ModelGpu {
    parts: Vec<GpuPart>,
    materials: Vec<crate::figure::Material>,
    textures: Vec<u32>,
    expressions: std::collections::HashMap<String, Vec<(usize, usize, f32)>>,
    /// From the figure's own size and place to the robot's.
    fit: Mat4,
    /// How far above where it floats its head is once fitted, metres at size 1.
    top: f32,
    /// How wide it is once fitted, its widest way round with its arms as they are at rest,
    /// metres at size 1: what a window it stands beside is kept clear of.
    wide: f32,
    /// The weights its targets were last moved to, by (part, target).
    weights: std::collections::HashMap<(usize, usize), f32>,
    skeleton: crate::figure::Skeleton,
    groups: Vec<(String, Vec<String>)>,
    motion: Motion,
    /// The colour asked for each material, if one was.
    tints: Vec<Option<[f32; 4]>>,
    /// The motions the assistant made from words, played as its animations (`crate::motion`).
    motions: crate::motion::Motions,
    /// Its hair swung as it moves (`crate::sway`), and when it last was.
    sway: crate::sway::Sway,
    swayed: Option<Instant>,
}

/// What the figure's body is doing: the animation playing, and the one it is leaving.
struct Motion {
    /// What is playing -- the animation, and why: 0 the assistant's state, 1 a pose held, 2 a
    /// move, with the move's count, so that the same move asked for again starts again; and the
    /// pose of its own making held over it, by its words' hash.
    key: Option<(Option<usize>, u8, u64, u64)>,
    since: Instant,
    /// The moves asked for so far (`moves`), and the one playing, from when.
    moves_seen: u64,
    moving: Option<(usize, Instant)>,
    /// What a change blends from: the pose last drawn, from when, over how long.
    from: Option<(Vec<crate::figure::Trs>, Instant, f32)>,
    last: Vec<crate::figure::Trs>,
    /// A pose of its own making, as last asked: its words' hash, and the parts it turns where.
    made: (u64, Vec<(String, spatiand_voice::figure::Aim)>),
    /// Drawn since its pose last changed: a figure with no animations is posed again only when
    /// it changes.
    drawn: bool,
    /// How many times the animation playing has started over (`since`), when it loops.
    lap: u64,
}

/// How long the start of an animation looped again takes over from its end, where the two are
/// not one pose: a dance cut from a longer recording ends elsewhere than it began, and jumped back.
const LAP_FADE_S: f32 = 0.5;

/// An animation's end and start one pose, near enough that it loops of itself: each joint turned
/// within this of it (radians), and the body moved within `LAP_STEP` (metres).
const LAP_TURN: f32 = 0.05;
const LAP_STEP: f32 = 0.01;

/// Whether an animation looped jumps where it starts over (`crate::figure::Skeleton::sample`).
fn jumps_at_lap(skeleton: &crate::figure::Skeleton, clip: usize) -> bool {
    let (mut end, mut start) = (skeleton.rest(), skeleton.rest());
    skeleton.sample(clip, skeleton.clips[clip].duration, &mut end);
    skeleton.sample(clip, 0.0, &mut start);
    end.iter().zip(&start).any(|(a, b)| a.r.angle_between(b.r) > LAP_TURN || a.t.distance(b.t) > LAP_STEP)
}

/// How a body with no animations stands: arms down by its sides, a little forward, as words the
/// room's posing reads (`crate::posing`).
static AT_EASE: std::sync::LazyLock<Vec<(String, spatiand_voice::figure::Aim)>> = std::sync::LazyLock::new(|| {
    crate::posing::read(&serde_json::json!({
        "left_upper_arm": "down, a little front", "right_upper_arm": "down, a little front",
        "left_forearm": "down, a little front", "right_forearm": "down, a little front"
    }))
});

/// How long a change into a pose of its own making takes: a person shifting how they stand.
const MADE_FADE_S: f32 = 0.6;

/// The animation for what the assistant is doing: the state's own, or one standing in for it,
/// and `idle` for any the figure has none for.
fn state_clip(skeleton: &crate::figure::Skeleton, mood: Mood) -> Option<usize> {
    let names: &[&str] = match mood {
        Mood::Idle => &["idle"],
        Mood::Listening => &["listening", "idle"],
        Mood::Checking => &["checking", "listening", "idle"],
        Mood::Attentive => &["attentive", "listening", "idle"],
        Mood::Hearing => &["hearing", "attentive", "listening", "idle"],
        Mood::Transcribing => &["transcribing", "thinking", "idle"],
        Mood::Thinking => &["thinking", "idle"],
        Mood::Pondering => &["pondering", "thinking", "idle"],
        Mood::Working => &["working", "thinking", "idle"],
        Mood::Talking => &["talking", "idle"],
        Mood::Happy => &["happy", "idle"],
    };
    names.iter().find_map(|n| skeleton.clip(n))
}

/// Which option of each group is chosen: as the assistant asked (`options`, by group), else each
/// group's first.
fn chosen_options(groups: &[(String, Vec<String>)], said: &serde_json::Value) -> std::collections::HashMap<String, String> {
    let asked = said.get("options").and_then(|o| o.as_object());
    groups
        .iter()
        .map(|(group, options)| {
            let wanted = asked.and_then(|a| a.iter().find(|(g, _)| g.eq_ignore_ascii_case(group))).and_then(|(_, o)| o.as_str()).map(|o| o.trim().to_lowercase());
            (group.clone(), wanted.unwrap_or_else(|| options.first().cloned().unwrap_or_default()))
        })
        .collect()
}

/// A colour as the assistant gives it: `[r, g, b]` or `[r, g, b, a]`, 0 to 1, or `"#rrggbb"`.
fn colour_of(value: &serde_json::Value) -> Option<[f32; 4]> {
    if let Some(hex) = value.as_str().map(|h| h.trim().trim_start_matches('#')).filter(|h| h.len() == 6) {
        let n = u32::from_str_radix(hex, 16).ok()?;
        return Some([((n >> 16) & 255) as f32 / 255.0, ((n >> 8) & 255) as f32 / 255.0, (n & 255) as f32 / 255.0, 1.0]);
    }
    let c: Vec<f32> = value.as_array()?.iter().filter_map(|x| x.as_f64()).map(|x| (x as f32).clamp(0.0, 1.0)).collect();
    match c.len() {
        3 => Some([c[0], c[1], c[2], 1.0]),
        4 => Some([c[0], c[1], c[2], c[3]]),
        _ => None,
    }
}

impl ModelGpu {
    unsafe fn upload(gl: &ffi::Gles2, figure: crate::figure::Figure) -> ModelGpu {
        let textures = figure
            .pictures
            .iter()
            .map(|p| {
                let t = crate::gl::upload_raw(gl, p.width, p.height, &p.rgba, false);
                gl.BindTexture(ffi::TEXTURE_2D, t);
                gl.GenerateMipmap(ffi::TEXTURE_2D);
                gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_MIN_FILTER, ffi::LINEAR_MIPMAP_LINEAR as i32);
                t
            })
            .collect();
        let mut parts = Vec::new();
        for part in figure.parts {
            let mut vao = 0;
            gl.GenVertexArrays(1, &mut vao);
            gl.BindVertexArray(vao);
            let mut buffers = [0u32; 5];
            gl.GenBuffers(5, buffers.as_mut_ptr());
            let floats = |gl: &ffi::Gles2, buffer: u32, data: &[f32], usage: u32| {
                gl.BindBuffer(ffi::ARRAY_BUFFER, buffer);
                gl.BufferData(ffi::ARRAY_BUFFER, (data.len() * 4) as isize, data.as_ptr() as *const _, usage);
            };
            let flat = |v: &[[f32; 3]]| v.iter().flatten().copied().collect::<Vec<f32>>();
            let moving = !matches!(part.moves, crate::figure::Moves::Still);
            let usage = if part.targets.is_empty() && !moving { ffi::STATIC_DRAW } else { ffi::DYNAMIC_DRAW };
            floats(gl, buffers[0], &flat(&part.positions), usage);
            gl.EnableVertexAttribArray(0);
            gl.VertexAttribPointer(0, 3, ffi::FLOAT, ffi::FALSE, 12, std::ptr::null());
            floats(gl, buffers[1], &flat(&part.normals), if moving { ffi::DYNAMIC_DRAW } else { ffi::STATIC_DRAW });
            gl.EnableVertexAttribArray(1);
            gl.VertexAttribPointer(1, 3, ffi::FLOAT, ffi::FALSE, 12, std::ptr::null());
            floats(gl, buffers[2], &part.uvs.iter().flatten().copied().collect::<Vec<f32>>(), ffi::STATIC_DRAW);
            gl.EnableVertexAttribArray(2);
            gl.VertexAttribPointer(2, 2, ffi::FLOAT, ffi::FALSE, 8, std::ptr::null());
            if !part.colors.is_empty() {
                floats(gl, buffers[4], &part.colors.iter().flatten().copied().collect::<Vec<f32>>(), ffi::STATIC_DRAW);
                gl.EnableVertexAttribArray(3);
                gl.VertexAttribPointer(3, 4, ffi::FLOAT, ffi::FALSE, 16, std::ptr::null());
            }
            gl.BindBuffer(ffi::ELEMENT_ARRAY_BUFFER, buffers[3]);
            gl.BufferData(ffi::ELEMENT_ARRAY_BUFFER, (part.indices.len() * 4) as isize, part.indices.as_ptr() as *const _, ffi::STATIC_DRAW);
            gl.BindVertexArray(0);
            parts.push(GpuPart {
                vao,
                buffers,
                count: part.indices.len() as i32,
                material: part.material,
                mesh: part.mesh,
                rest: if part.targets.is_empty() { Vec::new() } else { part.positions },
                targets: part.targets,
                moves: part.moves,
                option: part.option,
                shown: true,
            });
        }
        // As tall as the robot, standing where it stands.
        let size = figure.high - figure.low;
        let scale = (FIGURE_TALL_M / size.z.max(0.01)).min(FIGURE_TALL_M / size.x.max(size.y).max(0.01) * 2.0);
        let middle = (figure.low + figure.high) * 0.5;
        let fit = Mat4::from_translation(Vec3::new(0.0, 0.0, -FIGURE_FEET_M)) * Mat4::from_scale(Vec3::splat(scale)) * Mat4::from_translation(Vec3::new(-middle.x, -middle.y, -figure.low.z));
        let top = fit.transform_point3(figure.high).z;
        let wide = size.x.max(size.y) * scale;
        let rest = figure.skeleton.rest();
        let figure_skeleton_for_sway = &figure.skeleton;
        let sway = crate::sway::Sway::of(figure_skeleton_for_sway);
        if !sway.is_empty() {
            log::info!("avatar: its hair swings ({} bones)", sway.len());
        }
        let tints = vec![None; figure.materials.len()];
        ModelGpu {
            parts,
            materials: figure.materials,
            textures,
            expressions: figure.expressions,
            fit,
            top,
            wide,
            weights: Default::default(),
            skeleton: figure.skeleton,
            groups: figure.groups,
            motion: Motion { key: None, since: Instant::now(), moves_seen: 0, moving: None, from: None, last: rest, made: (0, Vec::new()), drawn: false, lap: 0 },
            sway,
            swayed: None,
            tints,
            motions: Default::default(),
        }
    }

    /// Give back its buffers and pictures.
    unsafe fn free(&self, gl: &ffi::Gles2) {
        for part in &self.parts {
            gl.DeleteBuffers(part.buffers.len() as i32, part.buffers.as_ptr());
            gl.DeleteVertexArrays(1, &part.vao);
        }
        gl.DeleteTextures(self.textures.len() as i32, self.textures.as_ptr());
    }

    /// Where every node is for the moment, when the figure has animations or a body to pose: the
    /// animation the assistant's state or its asking calls for, a pose of its own making held over
    /// it, blended from the last for a moment after a change. `said` is what the assistant said
    /// of its figure; its `time` (a test's) holds every animation at that many seconds. `None`
    /// when nothing moves it, or -- a figure with no animations -- nothing changed since it was
    /// last posed.
    fn body(&mut self, mood: Mood, said: &serde_json::Value) -> Option<Vec<Mat4>> {
        // The motions the assistant made from words (`motions`), as clips after the figure's own:
        // a move playing among them is let go when they change.
        if crate::motion::take(&mut self.skeleton, said, &mut self.motions) {
            self.motion.moving = None;
            self.motion.drawn = false;
        }
        let skeleton = &self.skeleton;
        let animated = !skeleton.clips.is_empty();
        if !animated && skeleton.bodies.is_empty() {
            return None;
        }
        let now = Instant::now();
        let held_at = said.get("time").and_then(|t| t.as_f64()).map(|t| t as f32);
        // A move is played once, each time the count of them goes up -- but not one asked for
        // before this figure came (another pal's).
        let moves = said.get("moves").and_then(|m| m.as_u64()).unwrap_or(0);
        if self.motion.key.is_none() {
            self.motion.moves_seen = moves;
        }
        if moves != self.motion.moves_seen {
            self.motion.moves_seen = moves;
            self.motion.moving = said.get("move").and_then(|m| m.as_str()).and_then(|m| skeleton.clip(m)).map(|c| (c, now));
        }
        if let Some((clip, from)) = self.motion.moving {
            if held_at.is_none() && from.elapsed().as_secs_f32() >= skeleton.clips[clip].duration {
                self.motion.moving = None;
            }
        }
        // A pose by name is one of its animations; one of its own making is its parts' words,
        // read again only when they change.
        let made = said.get("pose").filter(|p| p.is_object() && !skeleton.bodies.is_empty());
        let hash = made
            .map(|p| {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                p.to_string().hash(&mut h);
                h.finish()
            })
            .unwrap_or(0);
        if hash != self.motion.made.0 {
            self.motion.made = (hash, made.map(crate::posing::read).unwrap_or_default());
        }
        let pose = said.get("pose").and_then(|p| p.as_str()).and_then(|p| skeleton.clip(p));
        let (clip, why, looping) = match (self.motion.moving, pose) {
            (Some((clip, _)), _) => (Some(clip), 2u8, false),
            (None, Some(clip)) => (Some(clip), 1, true),
            (None, None) => (state_clip(skeleton, mood), 0, true),
        };
        // A move is played whole; the pose of its own is taken up again after it.
        let made_now = if why == 2 { 0 } else { hash };
        let key = (clip, why, if why == 2 { moves } else { 0 }, made_now);
        let changed = self.motion.key != Some(key);
        if changed {
            if let Some(was) = self.motion.key.filter(|_| held_at.is_none()) {
                let fade = if was.3 != made_now { MADE_FADE_S } else { FADE_S };
                self.motion.from = Some((self.motion.last.clone(), now, fade));
            }
            // The animation under a pose goes on as it was when only the pose changes.
            if self.motion.key.is_none_or(|k| (k.0, k.1, k.2) != (key.0, key.1, key.2)) {
                self.motion.since = now;
                self.motion.lap = 0;
            }
            self.motion.key = Some(key);
            self.motion.drawn = false;
        }
        if !animated && self.motion.drawn && self.motion.from.is_none() {
            return None;
        }
        let mut local = skeleton.rest();
        if let Some(clip) = clip {
            let duration = skeleton.clips[clip].duration.max(1e-3);
            let elapsed = held_at.unwrap_or_else(|| self.motion.since.elapsed().as_secs_f32());
            let time = if looping { elapsed % duration } else { elapsed.min(duration) };
            // Started over: from where it ended, if that is not where it starts -- a move kept
            // up, a dance done again and again (the owner, 2026-12-17: "cannot play looped").
            let lap = if looping { (elapsed / duration) as u64 } else { 0 };
            if lap != self.motion.lap {
                if held_at.is_none() && lap > self.motion.lap && self.motion.from.is_none() && jumps_at_lap(skeleton, clip) {
                    self.motion.from = Some((self.motion.last.clone(), now, LAP_FADE_S));
                }
                self.motion.lap = lap;
            }
            skeleton.sample(clip, time, &mut local);
        }
        if made_now != 0 {
            crate::posing::apply(skeleton, &self.motion.made.1, &mut local);
        } else if clip.is_none() && !skeleton.bodies.is_empty() {
            // A body with no animation of its own for what it is doing -- someone's own avatar,
            // as made -- stands at ease, its arms down by its sides, rather than in the pose it
            // was bound in, arms held out (2026-12-17, the owner: "When people put the human
            // avatar, it should just work").
            crate::posing::apply(skeleton, &AT_EASE, &mut local);
        }
        if let Some((from, at, fade)) = &self.motion.from {
            let k = at.elapsed().as_secs_f32() / fade;
            if k >= 1.0 {
                self.motion.from = None;
            } else {
                let k = k * k * (3.0 - 2.0 * k);
                for (to, from) in local.iter_mut().zip(from) {
                    *to = from.towards(to, k);
                }
            }
        }
        // Its hair after the body: swung from where the body is now. A picture held at one moment
        // (`time`) shows the animation as it is.
        self.motion.last = local.clone();
        let dt = match (held_at, self.swayed) {
            (None, Some(at)) => now.duration_since(at).as_secs_f32(),
            _ => 0.0,
        };
        self.swayed = Some(now);
        self.sway.apply(skeleton, &mut local, dt);
        let world = skeleton.world(&local);
        self.motion.drawn = true;
        Some(world)
    }

    /// Its face and body for the moment: blinking, smiling, the mouth moving while it talks, an
    /// expression held as asked; the options chosen shown and the rest not; its animation. Of a
    /// figure that does not move, only what changed is moved, and only the parts it moves are
    /// sent again.
    unsafe fn pose(&mut self, gl: &ffi::Gles2, live: &Live, t: f32, said: &serde_json::Value) {
        let since = live.mood_since.elapsed().as_secs_f32();
        let cycle = (t * 0.27).fract();
        let mut want: Vec<(&str, f32)> = vec![("blink", if cycle < 0.035 { 1.0 } else { 0.0 })];
        // VRM 1.0 names its looks `lookUp`, 0.x `lookup`: both are asked for, and a figure has one.
        let look = |want: &mut Vec<(&str, f32)>, new: &'static str, old: &'static str, amount: f32| {
            want.push((new, amount));
            want.push((old, amount));
        };
        match live.mood {
            Mood::Happy if since < 2.0 => want.push(("happy", 1.0)),
            Mood::Talking => {
                let open = 0.35 + 0.55 * ((t * 11.0).sin() * 0.5 + 0.5);
                want.push(("aa", open * ((t * 3.7).sin() * 0.5 + 0.5)));
                want.push(("oh", open * ((t * 3.7).cos() * 0.5 + 0.5) * 0.7));
            }
            Mood::Idle => {
                want.push(("relaxed", 0.5));
                want[0].1 = want[0].1.max(0.35);
            }
            Mood::Attentive => want.push(("surprised", 0.12)),
            Mood::Hearing => want.push(("surprised", 0.2 + 0.3 * live.level)),
            Mood::Transcribing | Mood::Working => look(&mut want, "lookDown", "lookdown", 0.45),
            Mood::Thinking => {
                want.push(("relaxed", 0.3));
                look(&mut want, "lookUp", "lookup", 0.5);
            }
            Mood::Pondering => {
                want.push(("relaxed", 0.4));
                look(&mut want, "lookUp", "lookup", 0.35);
            }
            _ => {}
        }
        // A face held as the assistant asked (a pout, a smirk), under the blinking and the mouth.
        if let Some(face) = said.get("expression").and_then(|e| e.as_str()).map(str::trim).filter(|e| !e.is_empty()) {
            want.push((face, 1.0));
        }
        let mut weights: std::collections::HashMap<(usize, usize), f32> = std::collections::HashMap::new();
        for (name, amount) in want {
            for (mesh, target, weight) in self.expressions.get(name).into_iter().flatten() {
                for (p, _) in self.parts.iter().enumerate().filter(|(_, p)| p.mesh == *mesh && *target < p.targets.len()) {
                    *weights.entry((p, *target)).or_insert(0.0) += amount * weight;
                }
            }
        }

        // Which parts are shown, and the colours asked for.
        let chosen = chosen_options(&self.groups, said);
        for part in &mut self.parts {
            part.shown = part.option.as_ref().is_none_or(|(group, option)| chosen.get(group) == Some(option));
        }
        let colours = said.get("colors").and_then(|c| c.as_object());
        // By the name its maker gave it: "hair.001", Blender's name for a second "hair", is hair.
        self.tints = self
            .materials
            .iter()
            .map(|m| spatiand_voice::figure::material_name(&m.name))
            .map(|m| colours.and_then(|c| c.iter().find(|(name, _)| !m.is_empty() && name.trim().eq_ignore_ascii_case(m))).and_then(|(_, c)| colour_of(c)))
            .collect();

        // The body: every part an animation moves, posed, with its face's targets moved first.
        if let Some(world) = self.body(live.mood, said) {
            for (p, part) in self.parts.iter().enumerate().filter(|(_, part)| part.shown) {
                let morph: Vec<(usize, f32)> = weights.iter().filter(|((q, _), w)| *q == p && **w > 0.0).map(|((_, target), w)| (*target, *w)).collect();
                let Some((positions, normals)) = self.skeleton.place(&part.moves, &world, &morph) else { continue };
                let flat = |v: &[[f32; 3]]| v.iter().flatten().copied().collect::<Vec<f32>>();
                let (positions, normals) = (flat(&positions), flat(&normals));
                gl.BindBuffer(ffi::ARRAY_BUFFER, part.buffers[0]);
                gl.BufferSubData(ffi::ARRAY_BUFFER, 0, (positions.len() * 4) as isize, positions.as_ptr() as *const _);
                gl.BindBuffer(ffi::ARRAY_BUFFER, part.buffers[1]);
                gl.BufferSubData(ffi::ARRAY_BUFFER, 0, (normals.len() * 4) as isize, normals.as_ptr() as *const _);
            }
        }

        // What does not move: its face's targets, when they changed.
        let still = |part: &GpuPart| matches!(part.moves, crate::figure::Moves::Still);
        let mut changed: std::collections::HashSet<usize> = std::collections::HashSet::new();
        for (key, w) in &weights {
            if (self.weights.get(key).copied().unwrap_or(0.0) - w).abs() > 0.01 {
                changed.insert(key.0);
            }
        }
        for (key, w) in &self.weights {
            if *w > 0.0 && !weights.contains_key(key) {
                changed.insert(key.0);
            }
        }
        for p in changed.into_iter().filter(|p| still(&self.parts[*p])) {
            let part = &self.parts[p];
            let mut positions = part.rest.clone();
            for ((q, target), w) in &weights {
                if *q != p || *w <= 0.0 {
                    continue;
                }
                for (v, d) in positions.iter_mut().zip(&part.targets[*target]) {
                    v[0] += d[0] * w;
                    v[1] += d[1] * w;
                    v[2] += d[2] * w;
                }
            }
            let flat: Vec<f32> = positions.iter().flatten().copied().collect();
            gl.BindBuffer(ffi::ARRAY_BUFFER, part.buffers[0]);
            gl.BufferSubData(ffi::ARRAY_BUFFER, 0, (flat.len() * 4) as isize, flat.as_ptr() as *const _);
        }
        self.weights = weights;
    }
}

#[cfg(test)]
mod model_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_group_shows_its_first_option_until_another_is_asked_for() {
        let groups = vec![("outfit".to_string(), vec!["casual".to_string(), "dress".to_string()]), ("hair".to_string(), vec!["long".to_string()])];
        let chosen = chosen_options(&groups, &json!({}));
        assert_eq!(chosen.get("outfit").map(String::as_str), Some("casual"));
        let chosen = chosen_options(&groups, &json!({"options": {"Outfit": "Dress"}}));
        assert_eq!(chosen.get("outfit").map(String::as_str), Some("dress"));
        assert_eq!(chosen.get("hair").map(String::as_str), Some("long"));
    }

    #[test]
    fn colours_are_read_as_numbers_or_as_hex() {
        assert_eq!(colour_of(&json!([1.0, 0.5, 0.0])), Some([1.0, 0.5, 0.0, 1.0]));
        assert_eq!(colour_of(&json!("#ff0000")), Some([1.0, 0.0, 0.0, 1.0]));
        assert_eq!(colour_of(&json!("red")), None);
        assert_eq!(colour_of(&json!([2.0, -1.0, 0.0, 0.5])), Some([1.0, 0.0, 0.0, 0.5]));
    }
}


/// What a part is, by its material's name, for how it is lit: 1 skin, 2 hair, 3 eyes, 4 brows and
/// lashes, 0 anything else. MakeHuman's (skin, hair, eyes, brows, lashes) and VRoid's (..._SKIN,
/// ..._HAIR, ...EyeIris..., ...FaceEyelash...) names alike.
fn kind_of(name: &str) -> f32 {
    let n = name.to_lowercase();
    if n.contains("lash") || n.contains("brow") || n.contains("eyeline") {
        4.0
    } else if n.contains("eye") || n.contains("iris") || n.contains("cornea") {
        3.0
    } else if n.contains("hair") {
        2.0
    } else if n.contains("skin") || n.contains("body") || n.contains("face") {
        1.0
    } else {
        0.0
    }
}
