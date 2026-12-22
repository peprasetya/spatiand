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
//! **What**: by default Spati, a small being made of cubes of light (`spatiand_figure::spati`).
//! The room makes it by itself rather than reading a file, so the default needs no file and no
//! licence; it took the place of a robot of a few round shapes on 2026-12-22. The buddy's own
//! figures (VRM, glTF) are read, posed and drawn the same way.
//!
//! **What it is doing, at a glance** (the owner asked for it, 2026-10-29): each step of an answer
//! has its own gesture, so that a slow one is seen to be working rather than stuck -- an
//! animation of the figure's, by the step's name. Spati's loose cubes show it: listening for its
//! name it stands easy, they drift over its head and shine with the room's sound; in a
//! conversation it leans in and they are an ear, half open -- no name is needed then. Hearing the
//! buddy the ear opens and shines with their voice; while what was said is written down, lines
//! of cubes fill one after another; the small model thinking, three cubes hop in turn; the
//! larger one, a ring of them goes slowly round; working a window, it types under a turning wheel.
//! For the kinds of work it has a picture for (`doing`), it looks through a magnifier, dances
//! among notes, stands under an umbrella. Talking, its mouth moves and a hand gestures; it hops
//! for joy when an answer is heard out, waves when called, and dozes when not listening. A
//! buddy's own figure shows the same with its animations, its expressions and a light over its
//! head. One gesture eases into the next.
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
/// A figure's height, metres at size 1, and how far below where it floats its feet are.
const FIGURE_TALL_M: f32 = 0.155;
const FIGURE_FEET_M: f32 = 0.044;
/// How far from the eyes it floats, metres.
const DISTANCE_M: f64 = 1.35;
/// How long it takes to catch up with the head, seconds (to about two thirds of the way).
const FOLLOW_S: f32 = 0.45;
/// The measure of the lights over a figure's head: their places are in metres at 1.
const SIZE: f32 = 0.58;
/// The sphere about a figure that is drawn, from its middle, metres at size 1, at the least --
/// the lights over its head included -- and, of its height, for one that moves: its arms may go
/// over its head. Less for one whose height already counts what flies over it.
const REACH_M: f32 = 0.175 * SIZE;
const REACH_MOVING: f32 = 0.75;
const REACH_LOOSE: f32 = 0.62;
/// How far the lights reach over a buddy's figure's head (`signs_over`), metres at size 1:
/// counted in its height where it is placed, so that they are not cut off by the view.
const SIGNS_M: f32 = 0.03;
/// How much light a figure that glows throws about it.
const HALO: f32 = 0.5;
/// How long a face takes to come and go, seconds (to about two thirds of the way).
const FACE_S: f32 = 0.035;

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

/// One of the lights over a figure's head.
const FRAG: &str = r#"
in vec3 v_normal;
in vec3 v_world;
uniform vec3 u_color;
uniform vec3 u_eye;
out vec4 f_color;
void main() {
    // A cool rim, as the room's glass has: it reads against a dark room or a bright one.
    float rim = pow(1.0 - max(dot(normalize(v_normal), normalize(u_eye - v_world)), 0.0), 3.0);
    f_color = vec4(u_color + rim * 0.25 * vec3(0.55, 0.85, 1.0), 1.0);
}
"#;

/// A figure: its own colours and pictures, lit softly -- figures made for VRM are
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
uniform vec3 u_eye;
// What the part is, by its material's name: 0 cloth and the rest, 1 skin, 2 hair, 3 eyes,
// 4 brows and lashes.
uniform float u_kind;
// How much of its own colour it shows with no light on it, and how brightly the light is seen
// in it (`figure::Material`): Spati's cubes, its glasses, its eyes.
uniform float u_glow;
uniform float u_gloss;
// Asked another colour, what glows shows that in place of the paint on it.
uniform float u_tinted;
// How much paler and brighter it is for the moment, with the sound it hears.
uniform float u_pulse;
out vec4 f_color;
void main() {
    vec4 base = texture(u_tex, v_uv) * u_base;
    // The paint's alpha is how much of it is colour rather than the pale of its edges.
    base = u_tinted > 0.5 ? vec4(mix(vec3(0.91, 0.98, 1.0), base.rgb, v_color.a), base.a) : base * v_color;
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
        // What glows is less in shade, and no brighter than its own colour for it.
        c = base.rgb * mix(ambient + key * max(ndl, 0.0), vec3(1.0), u_glow);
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
    c = mix(c, vec3(0.91, 0.98, 1.0), u_pulse) + vec3(1.0) * pow(nh, 48.0) * u_gloss;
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
// The light that a figure which glows throws about it (0 for one that does not): its own picture
// made small and smaller, laid under it. `u_level` is the smaller picture 64 pixels across.
uniform float u_halo;
uniform float u_level;
out vec4 f_color;
void main() {
    vec4 c = texture(u_tex, v_uv);
    if (u_halo > 0.0) {
        vec3 light = textureLod(u_tex, v_uv, u_level).rgb * 0.45 + textureLod(u_tex, v_uv, u_level + 1.0).rgb * 0.30 + textureLod(u_tex, v_uv, u_level + 2.0).rgb * 0.25;
        // None at the picture's edge, which would show as one.
        vec2 in_it = smoothstep(vec2(0.0), vec2(0.15), v_uv) * smoothstep(vec2(0.0), vec2(0.15), 1.0 - v_uv);
        c.rgb += light * u_halo * (1.0 - c.a) * in_it.x * in_it.y;
    }
    f_color = c * u_alpha;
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
    /// When the mood began, for the one that plays out (happy).
    mood_since: Instant,
    /// How loud what it hears is, 0 to 1, quick to rise and slow to fall.
    level: f32,
    /// How much light it throws about it.
    halo: f32,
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
    loc: [i32; 5],
    model_program: u32,
    model_loc: [i32; 12],
    white: u32,
    /// The figure it is.
    chosen: RefCell<Chosen>,
    lay_program: u32,
    lay_loc: [i32; 5],
    lay_quad: u32,
    sphere: Mesh,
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
        let loc = ["u_mvp", "u_model", "u_normal", "u_color", "u_eye"].map(|n| at(program, n));
        let model_program = crate::gl::link(gl, MODEL_VERT, MODEL_FRAG)?;
        let model_loc = ["u_mvp", "u_model", "u_normal", "u_tex", "u_base", "u_cutoff", "u_eye", "u_kind", "u_glow", "u_gloss", "u_tinted", "u_pulse"].map(|n| at(model_program, n));
        let white = crate::gl::white_texture(gl);
        let lay_program = crate::gl::link(gl, LAY_VERT, LAY_FRAG)?;
        let lay_loc = ["u_mvp", "u_tex", "u_alpha", "u_halo", "u_level"].map(|n| at(lay_program, n));
        let lay_quad = quad(gl);
        let sphere = upload(gl, &sphere_mesh(14, 22));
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
                level: 0.0,
                halo: 0.0,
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
        // What it is doing by name, from an assistant that names it; else one of the few moods.
        let named = figure.get("state").or_else(|| figure.get("mood")).and_then(|m| m.as_str()).unwrap_or("idle");
        let mood = Mood::of(named);
        if mood != live.mood {
            live.mood = mood;
            live.mood_since = now;
        }
        let heard = crate::assist::heard_level();
        let rate = if heard > live.level { 0.04 } else { 0.25 };
        live.level += (heard - live.level) * (1.0 - (-dt / rate).exp());
        if live.at.is_none() {
            live.level = heard;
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
        let measures = match &*self.chosen.borrow() {
            Chosen::Ready { gpu, .. } => {
                let tall = gpu.top + gpu.over + FIGURE_FEET_M;
                let (reach, middle) = match gpu.over > 0.0 {
                    // What flies about it goes up and aside, never under its feet: its picture is
                    // from just under them.
                    true => (REACH_LOOSE * tall, (REACH_LOOSE - 0.05) * tall),
                    false if gpu.skeleton.clips.is_empty() && gpu.skeleton.bodies.is_empty() => (REACH_M, 0.5 * tall),
                    false => (REACH_M.max(REACH_MOVING * tall), 0.5 * tall),
                };
                // Placed by its height with the lights over its head, where it has them.
                let signs = if gpu.lights(&figure) { SIGNS_M } else { 0.0 };
                Some(((middle - FIGURE_FEET_M) as f64, reach, (tall + signs) as f64, (gpu.wide as f64).max((tall - gpu.over) as f64 * place::WIDE)))
            }
            _ => None,
        };
        // Still being read: nothing yet, and there at once when it is.
        let Some((middle_1, reach_1, tall_1, wide_1)) = measures else {
            live.rects = [None, None];
            live.at = None;
            live.stand = None;
            live.grip.cancel();
            return;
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
        let mut chosen = self.chosen.borrow_mut();
        let Chosen::Ready { gpu, .. } = &mut *chosen else { return };
        let lights = if gpu.lights(&figure) { signs_over(at, t, &live, gpu.top * k) } else { Vec::new() };
        let to_eye = (-at).as_vec3();
        let face_yaw = to_eye.y.atan2(to_eye.x) + live.turn;
        let bob = 0.006 * SIZE * k * (t * 1.6).sin();
        let stood = Mat4::from_translation(at.as_vec3() + Vec3::new(0.0, 0.0, bob)) * Mat4::from_rotation_z(face_yaw) * Mat4::from_scale(Vec3::splat(k)) * gpu.fit;
        gpu.pose(gl, &live, t, &figure);
        live.halo = if gpu.materials.iter().any(|m| m.glow > 0.0) { HALO } else { 0.0 };
        let gpu = &*gpu;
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
                self.draw_model(gl, gpu, crop * vp, turn * stood, eye_at);
                gl.UseProgram(self.program);
                gl.Uniform3f(self.loc[4], eye_at.x, eye_at.y, eye_at.z);
                gl.BindVertexArray(self.sphere.vao);
                for light in &lights {
                    let placed = turn * light.model;
                    let mvp = crop * vp * placed;
                    let normal = Mat3::from_mat4(placed).inverse().transpose();
                    gl.UniformMatrix4fv(self.loc[0], 1, ffi::FALSE, mvp.to_cols_array().as_ptr());
                    gl.UniformMatrix4fv(self.loc[1], 1, ffi::FALSE, placed.to_cols_array().as_ptr());
                    gl.UniformMatrix3fv(self.loc[2], 1, ffi::FALSE, normal.to_cols_array().as_ptr());
                    gl.Uniform3f(self.loc[3], light.color.x, light.color.y, light.color.z);
                    gl.DrawElements(ffi::TRIANGLES, self.sphere.count, ffi::UNSIGNED_SHORT, std::ptr::null());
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
        if let Chosen::Reading { path, own, rx } = &*chosen {
            if let Ok(result) = rx.recv_timeout(timeout) {
                *chosen = Chosen::Read { path: path.clone(), own: *own, result: Some(result) };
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
        gl.Uniform1f(self.lay_loc[3], live.halo);
        gl.Uniform1f(self.lay_loc[4], (self.picture.get().max(64) as f32 / 64.0).log2());
        gl.UniformMatrix4fv(self.lay_loc[0], 1, ffi::FALSE, mvp.to_cols_array().as_ptr());
        gl.BindVertexArray(self.lay_quad);
        gl.DrawArrays(ffi::TRIANGLES, 0, 6);
        gl.BindVertexArray(0);
        // What every other draw expects.
        gl.BlendFunc(ffi::SRC_ALPHA, ffi::ONE_MINUS_SRC_ALPHA);
    }

    /// Read the figure asked for when it changes, and once read, put it on the GPU: the file at
    /// `path`, or with none, the room's own.
    unsafe fn choose(&self, gl: &ffi::Gles2, path: Option<String>) {
        let mut chosen = self.chosen.borrow_mut();
        let current = match &*chosen {
            Chosen::None => None,
            Chosen::Reading { path, .. } | Chosen::Read { path, .. } | Chosen::Ready { path, .. } => Some(path),
        };
        if current != Some(&path) {
            // The figure worn until now gives back what it held: a VRM's pictures are tens of
            // megabytes.
            if let Chosen::Ready { gpu, .. } = &*chosen {
                gpu.free(gl);
            }
            log::info!("avatar: reading the figure {}", path.as_deref().unwrap_or(OWN));
            let own = path.is_none();
            *chosen = Chosen::reading(path, own);
            return;
        }
        let (own, read) = match &mut *chosen {
            Chosen::Reading { own, rx, .. } => (*own, rx.try_recv().ok()),
            Chosen::Read { own, result, .. } => (*own, result.take()),
            _ => return,
        };
        let Some(read) = read else { return };
        let name = if own { OWN } else { path.as_deref().unwrap_or(OWN) };
        *chosen = match read {
            Ok((figure, clear)) => {
                let clips: Vec<&str> = figure.skeleton.clips.iter().map(|c| c.name.as_str()).collect();
                log::info!(
                    "avatar: {name} read: {} parts, {} pictures, {} joints in {} skins, {} bodies to pose, expressions {:?}, animations {clips:?}, options {:?}",
                    figure.parts.len(),
                    figure.pictures.len(),
                    figure.skeleton.skins.iter().map(|s| s.joints.len()).sum::<usize>(),
                    figure.skeleton.skins.len(),
                    figure.skeleton.bodies.len(),
                    figure.expressions.keys().collect::<Vec<_>>(),
                    figure.groups
                );
                Chosen::Ready { path, gpu: ModelGpu::upload(gl, figure, clear, own) }
            }
            Err(why) if !own => {
                log::warn!("avatar: the figure {name} could not be read: {why}; {OWN} stands in");
                Chosen::reading(path, true)
            }
            Err(why) => {
                log::error!("avatar: {OWN} could not be made: {why}");
                Chosen::Read { path, own, result: None }
            }
        };
    }

    unsafe fn draw_model(&self, gl: &ffi::Gles2, gpu: &ModelGpu, vp: Mat4, place: Mat4, eye: Vec3) {
        gl.UseProgram(self.model_program);
        // A part with no colours painted on it is white where they would be.
        gl.VertexAttrib4f(3, 1.0, 1.0, 1.0, 1.0);
        let normal = Mat3::from_mat4(place).inverse().transpose();
        let mvp = vp * place;
        gl.UniformMatrix4fv(self.model_loc[0], 1, ffi::FALSE, mvp.to_cols_array().as_ptr());
        gl.UniformMatrix4fv(self.model_loc[1], 1, ffi::FALSE, place.to_cols_array().as_ptr());
        gl.UniformMatrix3fv(self.model_loc[2], 1, ffi::FALSE, normal.to_cols_array().as_ptr());
        gl.Uniform1i(self.model_loc[3], 0);
        gl.Uniform3f(self.model_loc[6], eye.x, eye.y, eye.z);
        gl.ActiveTexture(ffi::TEXTURE0);
        if self.samples > 1 {
            gl.Enable(ffi::SAMPLE_ALPHA_TO_COVERAGE);
        }
        for part in gpu.parts.iter().filter(|p| p.shown) {
            let material = gpu.materials.get(part.material);
            // A colour asked for the material takes the place of its own: a picture on it is
            // tinted by it, as glTF's base colour tints its texture.
            let tint = gpu.tints.get(part.material).copied().flatten();
            let color = tint.or(material.map(|m| m.color)).unwrap_or([1.0; 4]);
            let glow = material.map_or(0.0, |m| m.glow);
            let texture = material.and_then(|m| m.texture).and_then(|t| gpu.textures.get(t)).copied().unwrap_or(self.white);
            gl.BindTexture(ffi::TEXTURE_2D, texture);
            gl.Uniform4f(self.model_loc[4], color[0], color[1], color[2], color[3]);
            gl.Uniform1f(self.model_loc[5], material.map_or(0.0, |m| m.cutoff).max(0.02));
            gl.Uniform1f(self.model_loc[7], material.map_or(0.0, |m| kind_of(&m.name)));
            gl.Uniform1f(self.model_loc[8], glow);
            gl.Uniform1f(self.model_loc[9], material.map_or(0.0, |m| m.gloss));
            gl.Uniform1f(self.model_loc[10], if glow > 0.0 && tint.is_some() { 1.0 } else { 0.0 });
            gl.Uniform1f(self.model_loc[11], if part.loose { gpu.pulse } else { 0.0 });
            gl.BindVertexArray(part.vao);
            gl.DrawElements(ffi::TRIANGLES, part.count, ffi::UNSIGNED_INT, std::ptr::null());
        }
        gl.Disable(ffi::SAMPLE_ALPHA_TO_COVERAGE);
        gl.BindVertexArray(0);
    }

}

/// Over a buddy's own figure, what it is doing, as lights: what the figure's face and its
/// animations cannot say on their own. `top` is how far above where it floats the figure's head
/// is, metres: the first light a little over it.
fn signs_over(at: DVec3, t: f32, live: &Live, top: f32) -> Vec<Light> {
    let to_eye = (-at).as_vec3();
    let face_yaw = to_eye.y.atan2(to_eye.x) + live.turn;
    let size = SIZE * live.size;
    let bob = 0.006 * size * (t * 1.6).sin();
    // The lights' places are about a head whose first light is 0.094 over its middle.
    let head = (top + 0.012 * live.size) / size - 0.094;
    let place = Mat4::from_translation(at.as_vec3() + Vec3::new(0.0, 0.0, bob)) * Mat4::from_rotation_z(face_yaw) * Mat4::from_scale(Vec3::splat(size)) * Mat4::from_translation(Vec3::new(0.0, 0.0, head));

    let teal = Vec3::new(0.09, 0.90, 0.75);
    let blue = Vec3::new(0.22, 0.65, 0.97);
    let violet = Vec3::new(0.56, 0.42, 0.95);
    let amber = Vec3::new(1.0, 0.66, 0.16);
    let green = Vec3::new(0.35, 0.95, 0.45);
    let level = live.level;
    let on_off = |hz: f32| if (t * hz).fract() < 0.5 { 1.0 } else { 0.3 };
    let light = |at: Vec3, size: f32, color: Vec3| Light { model: place * Mat4::from_translation(at) * Mat4::from_scale(Vec3::splat(size)), color };

    // The first says what it is doing; listening, it glows with the room's sound.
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
    let mut lights = vec![light(Vec3::new(0.0, 0.0, 0.094), tip_size, tip)];
    match live.mood {
        // The buddy's voice, drawn in as dots towards its ear.
        Mood::Hearing => lights.extend((0..3).map(|k| {
            let phase = (t * 1.8 - k as f32 / 3.0).rem_euclid(1.0);
            let brightness = (0.35 + 1.3 * level) * (phase * std::f32::consts::PI).sin();
            light(Vec3::new(0.012, -0.1 - 0.045 * (1.0 - phase), 0.012), 0.0055, teal * brightness)
        })),
        // Written down: three dots over its head, lit in turn.
        Mood::Transcribing => {
            let lit = (t * 4.0) as usize % 3;
            lights.extend((0..3).map(|k| light(Vec3::new(0.0, 0.018 * (k as f32 - 1.0), 0.124), 0.0065, amber * if k == lit { 1.4 } else { 0.35 })));
        }
        // The small model: one quick spark round its head, with a short tail.
        Mood::Thinking => lights.extend((0..3).map(|k| {
            let a = t * 6.5 - k as f32 * 0.32;
            light(Vec3::new(0.05 * a.cos(), 0.062 * a.sin(), 0.098 + 0.008 * (a * 2.0).sin()), 0.008 * (1.0 - 0.28 * k as f32), blue * (1.4 - 0.4 * k as f32))
        })),
        // The larger model: three dots in the mark's colours, circling slowly over its head.
        Mood::Pondering => lights.extend([teal, blue, violet].into_iter().enumerate().map(|(k, color)| {
            let a = t * 2.4 + k as f32 * std::f32::consts::TAU / 3.0;
            light(Vec3::new(0.045 * a.cos(), 0.055 * a.sin(), 0.115 + 0.008 * (a * 2.0).sin()), 0.008, color * 1.2)
        })),
        _ => {}
    }
    lights
}

/// One of those lights: a ball, placed and as large as its matrix makes it.
struct Light {
    model: Mat4,
    color: Vec3,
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

/// The figure the assistant is, as far as it has got: the buddy's own, from its file, or the
/// room's -- when no file is asked for, and in place of one that cannot be read.
enum Chosen {
    /// None asked for yet.
    None,
    Reading { path: Option<String>, own: bool, rx: std::sync::mpsc::Receiver<Read> },
    /// Read, waiting to be put on the GPU (see [`Avatar::settle_figure`]).
    Read { path: Option<String>, own: bool, result: Option<Read> },
    Ready { path: Option<String>, gpu: ModelGpu },
}

/// A figure, and what its arms are to be kept out of.
type Read = Result<(crate::figure::Figure, spatiand_figure::clear::Clear), String>;

/// The room's own figure, in its log.
const OWN: &str = "Spati";

impl Chosen {
    /// Read, or the room's own made, on a thread of its own: either takes longer than a frame.
    /// `path` is what was asked for, whichever it is.
    fn reading(path: Option<String>, own: bool) -> Chosen {
        let (tx, rx) = std::sync::mpsc::channel();
        let file = path.clone().filter(|_| !own);
        std::thread::Builder::new()
            .name("figure".into())
            .spawn(move || {
                let read = match file {
                    Some(file) => crate::figure::read(std::path::Path::new(&file)),
                    None => crate::figure::parse(&spatiand_figure::spati::glb()),
                };
                let _ = tx.send(read.map(|figure| {
                    let clear = spatiand_figure::clear::Clear::of(&figure);
                    (figure, clear)
                }));
            })
            .ok();
        Chosen::Reading { path, own, rx }
    }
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
    /// It flies about the figure (`figure::Part::loose`).
    loose: bool,
}

struct ModelGpu {
    parts: Vec<GpuPart>,
    materials: Vec<crate::figure::Material>,
    textures: Vec<u32>,
    expressions: std::collections::HashMap<String, Vec<(usize, usize, f32)>>,
    /// The face an animation of it is done with, and the faces that shut its eyes (`Figure`'s).
    faces: std::collections::HashMap<String, String>,
    shut: Vec<String>,
    /// The animation one of it is with no voice heard (`Figure::quiet`).
    quiet: std::collections::HashMap<String, String>,
    /// The room's own figure: it shows what it is doing by itself, with no lights over its head.
    own: bool,
    /// From the figure's own size and place to where it stands.
    fit: Mat4,
    /// How far above where it floats its head is once fitted, metres at size 1, and how far over
    /// that what flies about it goes.
    top: f32,
    over: f32,
    /// How wide it is once fitted, its widest way round with its arms as they are at rest,
    /// metres at size 1: what a window it stands beside is kept clear of.
    wide: f32,
    /// How far each target is moved now, by (part, target), easing to where it is to be; since
    /// when; and how far as last sent, for the parts that are sent only when they change.
    weights: std::collections::HashMap<(usize, usize), f32>,
    faced: Option<Instant>,
    sent: std::collections::HashMap<(usize, usize), f32>,
    /// How much brighter what flies about it is for the moment, with the sound it hears.
    pulse: f32,
    skeleton: crate::figure::Skeleton,
    groups: Vec<(String, Vec<String>)>,
    motion: Motion,
    /// The colour asked for each material, if one was.
    tints: Vec<Option<[f32; 4]>>,
    /// The motions the assistant made from words, played as its animations (`crate::motion`).
    motions: crate::motion::Motions,
    /// Its arms kept out of its own head, if that is a large one, in what was not made for it.
    clear: spatiand_figure::clear::Clear,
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
    /// The moves and the waves asked for so far (`moves`, `waves`), and the one playing, from when.
    moves_seen: (u64, u64),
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

/// How far a figure's ear is open to a voice as soft as can be heard.
const HEARS: f32 = 0.35;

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
/// and `idle` for any the figure has none for. While it works, thinks or talks, what the work is
/// (`doing`) comes first, for a figure that has a picture of it.
fn state_clip(skeleton: &crate::figure::Skeleton, mood: Mood, doing: Option<&str>) -> Option<usize> {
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
    let busy = matches!(mood, Mood::Thinking | Mood::Pondering | Mood::Working | Mood::Talking);
    doing.filter(|_| busy).and_then(|d| skeleton.clip(d)).or_else(|| names.iter().find_map(|n| skeleton.clip(n)))
}

/// The face for the moment: its expressions, each with how far. What its mood puts on it -- the
/// mouth moving while it talks -- and `held`, the one it keeps; and it blinks, but for a face
/// that shuts its eyes (`shut`). VRM 1.0 names its looks `lookUp`, 0.x `lookup`: both are asked
/// for, and a figure has one.
fn face_of<'a>(mood: Mood, since: f32, t: f32, level: f32, held: Option<&'a str>, shut: &[String]) -> Vec<(&'a str, f32)> {
    let mut want: Vec<(&'a str, f32)> = match mood {
        Mood::Happy if since < 2.0 => vec![("happy", 1.0)],
        Mood::Talking => {
            let open = 0.35 + 0.55 * ((t * 11.0).sin() * 0.5 + 0.5);
            vec![("aa", open * ((t * 3.7).sin() * 0.5 + 0.5)), ("oh", open * ((t * 3.7).cos() * 0.5 + 0.5) * 0.7)]
        }
        Mood::Idle => vec![("relaxed", 0.5), ("blink", 0.35)],
        Mood::Attentive => vec![("surprised", 0.12)],
        Mood::Hearing => vec![("surprised", 0.2 + 0.3 * level)],
        Mood::Transcribing | Mood::Working => vec![("lookDown", 0.45), ("lookdown", 0.45)],
        Mood::Thinking => vec![("relaxed", 0.3), ("lookUp", 0.5), ("lookup", 0.5)],
        Mood::Pondering => vec![("relaxed", 0.4), ("lookUp", 0.35), ("lookup", 0.35)],
        _ => Vec::new(),
    };
    // As far as the one that asks the most of it, when two ask for the same.
    let mut also = |name: &'a str, amount: f32| match want.iter_mut().find(|(n, _)| *n == name) {
        Some((_, was)) => *was = was.max(amount),
        None => want.push((name, amount)),
    };
    if let Some(face) = held {
        also(face, 1.0);
    }
    // Every few seconds, for a tenth of one: not in step with anything.
    if (t * 0.27).fract() < 0.035 {
        also("blink", 1.0);
    }
    if held != Some("blink") {
        let closed = want.iter().filter(|(n, _)| *n != "blink" && shut.iter().any(|s| s == n)).map(|(_, a)| *a).fold(0.0, f32::max);
        for (_, a) in want.iter_mut().filter(|(n, _)| *n == "blink") {
            *a *= 1.0 - closed.min(1.0);
        }
    }
    want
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
    /// Whether what it is doing is shown by lights over its head: a buddy's figure, unless it is
    /// said that it shows it by itself.
    fn lights(&self, said: &serde_json::Value) -> bool {
        !self.own && said.get("signs").and_then(|s| s.as_bool()) != Some(false)
    }

    unsafe fn upload(gl: &ffi::Gles2, figure: crate::figure::Figure, clear: spatiand_figure::clear::Clear, own: bool) -> ModelGpu {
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
                loose: part.loose,
            });
        }
        // As tall as every figure, its feet where theirs are.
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
            faces: figure.faces,
            shut: figure.shut,
            quiet: figure.quiet,
            own,
            fit,
            top,
            over: figure.over * scale,
            wide,
            weights: Default::default(),
            faced: None,
            sent: Default::default(),
            pulse: 0.0,
            skeleton: figure.skeleton,
            groups: figure.groups,
            motion: Motion { key: None, since: Instant::now(), moves_seen: (0, 0), moving: None, from: None, last: rest, made: (0, Vec::new()), drawn: false, lap: 0 },
            sway,
            swayed: None,
            tints,
            motions: Default::default(),
            clear,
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
    fn body(&mut self, mood: Mood, level: f32, said: &serde_json::Value) -> Option<Vec<Mat4>> {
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
        // A move is played once, each time the count of them goes up, and so is a wave -- but not
        // one asked for before this figure came (another pal's).
        let count = |key: &str| said.get(key).and_then(|m| m.as_u64()).unwrap_or(0);
        let (moves, waves) = (count("moves"), count("waves"));
        if self.motion.key.is_none() {
            self.motion.moves_seen = (moves, waves);
        }
        if moves != self.motion.moves_seen.0 {
            self.motion.moving = said.get("move").and_then(|m| m.as_str()).and_then(|m| skeleton.clip(m)).map(|c| (c, now));
        } else if waves != self.motion.moves_seen.1 {
            self.motion.moving = skeleton.clip("wave").map(|c| (c, now)).or(self.motion.moving);
        }
        self.motion.moves_seen = (moves, waves);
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
            (None, None) => (state_clip(skeleton, mood, said.get("doing").and_then(|d| d.as_str())), 0, true),
        };
        // A move is played whole; the pose of its own is taken up again after it.
        let made_now = if why == 2 { 0 } else { hash };
        let key = (clip, why, if why == 2 { moves + waves } else { 0 }, made_now);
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
            // An ear that opens to the voice it hears: the quieter, the nearer to the animation
            // it is with none.
            if let Some(quiet) = self.quiet.get(&skeleton.clips[clip].name).and_then(|q| skeleton.clip(q)) {
                let mut still = skeleton.rest();
                skeleton.sample(quiet, elapsed % skeleton.clips[quiet].duration.max(1e-3), &mut still);
                for (to, from) in local.iter_mut().zip(&still) {
                    *to = from.towards(to, HEARS + (1.0 - HEARS) * level.clamp(0.0, 1.0));
                }
            }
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
        // A pose told in words and a motion are of a person's arms and a person's head.
        if made_now != 0 || clip.is_none_or(|c| self.motions.is_one(c)) {
            self.clear.apply(skeleton, &mut local);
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
        // What it does now first: its face goes with it.
        let world = self.body(live.mood, live.level, said);
        // A face held as the assistant asked (a pout, a smirk), else the one that the animation
        // playing is done with (a dance, smiling).
        let asked = said.get("expression").and_then(|e| e.as_str()).map(str::trim).filter(|e| !e.is_empty());
        let playing = self.motion.key.and_then(|k| k.0).and_then(|c| self.skeleton.clips.get(c));
        let held = asked.or_else(|| playing.and_then(|c| self.faces.get(&c.name)).map(String::as_str));
        let mut weights: std::collections::HashMap<(usize, usize), f32> = std::collections::HashMap::new();
        for (name, amount) in face_of(live.mood, live.mood_since.elapsed().as_secs_f32(), t, live.level, held, &self.shut) {
            for (mesh, target, weight) in self.expressions.get(name).into_iter().flatten() {
                for (p, _) in self.parts.iter().enumerate().filter(|(_, p)| p.mesh == *mesh && *target < p.targets.len()) {
                    *weights.entry((p, *target)).or_insert(0.0) += amount * weight;
                }
            }
        }
        // One face into the next, rather than from one frame to the next -- but for a picture
        // held at one moment (a test's), and the first.
        let now = Instant::now();
        let ease = match (said.get("time"), self.faced.replace(now)) {
            (None, Some(at)) => 1.0 - (-now.duration_since(at).as_secs_f32() / FACE_S).exp(),
            _ => 1.0,
        };
        for key in self.weights.keys() {
            weights.entry(*key).or_insert(0.0);
        }
        for (key, w) in weights.iter_mut() {
            let was = self.weights.get(key).copied().unwrap_or(0.0);
            *w = was + (*w - was) * ease;
        }
        weights.retain(|_, w| w.abs() > 1e-3);
        // Listening for its name, what flies about it shines with the room's sound.
        self.pulse = if matches!(live.mood, Mood::Listening | Mood::Checking) { 0.5 * live.level } else { 0.0 };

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
        if let Some(world) = world {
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
        let changed: std::collections::HashSet<usize> = weights
            .keys()
            .chain(self.sent.keys())
            .filter(|key| {
                let (now, sent) = (weights.get(key).copied().unwrap_or(0.0), self.sent.get(key).copied().unwrap_or(0.0));
                (now - sent).abs() > 0.01 || (now == 0.0) != (sent == 0.0)
            })
            .map(|key| key.0)
            .collect();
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
            self.sent.retain(|key, _| key.0 != p);
            self.sent.extend(weights.iter().filter(|(key, _)| key.0 == p).map(|(key, w)| (*key, *w)));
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

    #[test]
    fn what_the_work_is_has_its_own_animation_while_it_works() {
        let mut spati = spatiand_figure::spati::figure().skeleton;
        let playing = |s: &crate::figure::Skeleton, mood: &str, doing: Option<&str>| state_clip(s, Mood::of(mood), doing).map(|c| s.clips[c].name.clone()).unwrap_or_default();
        for mood in ["idle", "listening", "attentive", "hearing", "transcribing", "thinking", "pondering", "working", "talking", "happy"] {
            assert_eq!(playing(&spati, mood, None), mood, "its own for each");
        }
        for doing in ["search", "music", "weather"] {
            assert_eq!(playing(&spati, "working", Some(doing)), doing);
            assert_eq!(playing(&spati, "talking", Some(doing)), doing);
            assert_eq!(playing(&spati, "hearing", Some(doing)), "hearing", "it listens to the buddy whatever it was at");
        }
        assert_eq!(playing(&spati, "working", Some("knitting")), "working");
        // A figure without a picture of it shows that it works.
        spati.clips.retain(|c| ["idle", "thinking"].contains(&c.name.as_str()));
        assert_eq!(playing(&spati, "working", Some("search")), "thinking");
        assert_eq!(playing(&spati, "talking", Some("music")), "idle");
        spati.clips.clear();
        assert_eq!(state_clip(&spati, Mood::Working, Some("search")), None);
    }

    #[test]
    fn a_face_that_shuts_its_eyes_does_not_blink_as_well() {
        let shut = vec!["happy".to_string()];
        let amount = |face: &[(&str, f32)], name: &str| face.iter().find(|(n, _)| *n == name).map_or(0.0, |(_, a)| *a);
        // A moment it blinks in, and one it does not.
        let (blinks, open) = (0.01, 1.0);
        assert_eq!(amount(&face_of(Mood::Listening, 0.0, blinks, 0.0, None, &shut), "blink"), 1.0);
        assert_eq!(amount(&face_of(Mood::Listening, 0.0, open, 0.0, None, &shut), "blink"), 0.0);
        let glad = face_of(Mood::Happy, 0.5, blinks, 0.0, None, &shut);
        assert_eq!((amount(&glad, "happy"), amount(&glad, "blink")), (1.0, 0.0));
        assert_eq!(amount(&face_of(Mood::Happy, 0.5, blinks, 0.0, None, &[]), "blink"), 1.0, "a face that leaves them open does");
        // Held as asked, over what its mood puts on it.
        let held = face_of(Mood::Idle, 0.0, open, 0.0, Some("happy"), &shut);
        assert_eq!((amount(&held, "happy"), amount(&held, "blink")), (1.0, 0.0));
        assert_eq!(amount(&face_of(Mood::Idle, 0.0, open, 0.0, Some("blink"), &shut), "blink"), 1.0);
        // Asked for by two, once: as far as the one that asks the most.
        let twice = face_of(Mood::Attentive, 0.0, open, 0.0, Some("surprised"), &shut);
        assert_eq!(twice.iter().filter(|(n, _)| *n == "surprised").count(), 1);
        assert_eq!(amount(&twice, "surprised"), 1.0);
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
