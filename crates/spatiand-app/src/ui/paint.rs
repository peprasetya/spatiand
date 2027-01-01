//! Drawing: rounded rectangles, pictures, and text.
//!
//! Three things, which is all the room's own cards are made of. One shader does all of them --
//! a rectangle with rounded corners, filled with a colour or with a texture -- and text is set
//! on the CPU by `spatiand-render`, at the picture's real resolution, and kept as textures for
//! as long as it goes on being drawn.

use std::collections::HashMap;

use glow::HasContext;
use spatiand_render::{TextFace, TextImage, TextRenderer};

use super::{Color, Rect};
use crate::Gl;

const VERTEX: &str = r#"#version 300 es
precision highp float;
layout(location = 0) in vec2 a_corner;
// In logical pixels; `u_scale` is how many of the picture's pixels each is, each way, and
// `u_origin` where logical (0, 0) is in the picture.
uniform vec4 u_rect;
uniform vec2 u_scale;
uniform vec2 u_origin;
uniform vec2 u_view;
uniform vec4 u_uv;
// 1: the four corners of a quadrilateral instead of the rectangle's (a line of text in a picture
// taken askew), from its top left clockwise; `u_rect.zw` is then how long its top and left sides
// are, for its edge and corners to be drawn in its own frame.
uniform int u_shape;
uniform vec2 u_quad[4];
out vec2 v_at;
out vec2 v_uv;
void main() {
    v_at = a_corner * u_rect.zw;
    v_uv = mix(u_uv.xy, u_uv.zw, a_corner);
    vec2 at = u_rect.xy + v_at;
    if (u_shape == 1) {
        at = mix(mix(u_quad[0], u_quad[1], a_corner.x), mix(u_quad[3], u_quad[2], a_corner.x), a_corner.y);
    }
    vec2 pixel = u_origin + at * u_scale;
    // Not flipped: row 0 of the picture is its top, and GL's y = -1 is row 0.
    gl_Position = vec4(pixel / u_view * 2.0 - 1.0, 0.0, 1.0);
}
"#;

const FRAGMENT: &str = r#"#version 300 es
precision highp float;
in vec2 v_at;
in vec2 v_uv;
uniform vec4 u_rect;
uniform vec2 u_scale;
uniform vec4 u_color;
// What the colour becomes by the foot of the rectangle; the same, for one colour throughout.
uniform vec4 u_color2;
// How far the edge fades over, in logical pixels: 0 is a clean edge, more is a glow.
uniform float u_soft;
uniform float u_radius;
// 0: the colour. 1: a texture with its own alpha, tinted. 2: a texture with none.
uniform int u_kind;
uniform sampler2D u_texture;
out vec4 f_color;
void main() {
    vec2 half_size = u_rect.zw * 0.5;
    // Distance to the rounded edge: the room's own corner (crates/spatiand/src/gl.rs). In
    // logical pixels, so a corner is round when the picture is shown and not merely in the
    // picture -- one eye of a film squeezed to half its width is drawn squeezed too.
    vec2 d = abs(v_at - half_size) - (half_size - vec2(u_radius));
    float dist = length(max(d, 0.0)) + min(max(d.x, d.y), 0.0) - u_radius;
    // One of the picture's pixels of softness either side of the edge.
    float soft = 0.7 / min(u_scale.x, u_scale.y);
    float cover = u_soft > 0.0 ? 1.0 - smoothstep(-u_soft, 0.0, dist) : 1.0 - smoothstep(-soft, soft, dist);
    cover *= cover * (u_soft > 0.0 ? 1.0 : 1.0 / max(cover, 0.0001));
    vec4 c = mix(u_color, u_color2, clamp(v_at.y / max(u_rect.w, 0.0001), 0.0, 1.0));
    if (u_kind == 1) {
        c *= texture(u_texture, v_uv);
    } else if (u_kind == 2) {
        c *= vec4(texture(u_texture, v_uv).rgb, 1.0);
    }
    float a = c.a * cover;
    // Colour multiplied by alpha, which is what a window's picture is on the wire.
    f_color = vec4(c.rgb * a, a);
}
"#;

/// A picture on the GPU, to be drawn any number of times.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Texture {
    pub(crate) raw: glow::Texture,
    pub width: u32,
    pub height: u32,
}

impl Texture {
    /// Wrap a texture made elsewhere -- a decoder's picture, say.
    pub fn from_raw(raw: glow::Texture, width: u32, height: u32) -> Texture {
        Texture { raw, width, height }
    }

    pub fn raw(&self) -> glow::Texture {
        self.raw
    }
}

#[derive(Hash, PartialEq, Eq, Clone)]
struct TextKey {
    text: String,
    /// Em size and wrapping width in device pixels.
    size: u32,
    width: u32,
    /// Each line from the left, rather than centred under the longest.
    left: bool,
    face: TextFace,
}

struct Set {
    text: SetText,
    /// The frame it was last drawn in: text nobody draws any more is let go of.
    used: u64,
}

/// A text set: its picture, in strips one under another where it is taller than [`STRIP`].
#[derive(Clone)]
struct SetText {
    strips: std::rc::Rc<[Texture]>,
    /// Its size, in device pixels.
    size: (f32, f32),
    /// How far after the line's start its left edge is, in device pixels: see [`Painter::ink`].
    ink: f32,
    /// Which of its columns have ink: see [`Painter::gap`].
    columns: std::rc::Rc<[bool]>,
}

/// The tallest one texture of a text is, in pixels. A GPU has a most (16384 on the Deck and the
/// Beam Pro), past which a texture holds nothing and is drawn black: a chat's message of four
/// hundred lines was.
const STRIP: u32 = 4096;

pub struct Painter {
    program: glow::Program,
    vao: glow::VertexArray,
    _corners: glow::Buffer,
    at: [Option<glow::UniformLocation>; 13],
    text: TextRenderer,
    set: HashMap<TextKey, Set>,
    /// How far runs of text go ([`Painter::run`]), in device pixels, and the frame each was last
    /// asked for in.
    runs: HashMap<TextKey, (f32, u64)>,
    /// Where the characters of lines begin ([`Painter::edges`]), kept as `runs` are.
    edges: HashMap<TextKey, (Option<std::rc::Rc<[f32]>>, u64)>,
    frame: u64,
    view: (f32, f32),
    /// The picture's pixels to a logical one, across and down. The same, except where what
    /// is drawn will be stretched afterwards: one eye of a side-by-side pair.
    scale: (f32, f32),
    /// Where logical (0, 0) is in the picture, and the logical size being drawn into.
    origin: (f32, f32),
    logical: (f32, f32),
    clip: Vec<Rect>,
    /// What text is set in: the room's own sans serif unless told otherwise ([`Painter::set_face`]).
    face: TextFace,
}

unsafe fn compile(g: &glow::Context, kind: u32, source: &str) -> Result<glow::Shader, String> {
    let shader = g.create_shader(kind)?;
    g.shader_source(shader, source);
    g.compile_shader(shader);
    if !g.get_shader_compile_status(shader) {
        return Err(format!("a shader would not compile: {}", g.get_shader_info_log(shader)));
    }
    Ok(shader)
}

impl Painter {
    pub fn new(gl: &Gl) -> Result<Painter, String> {
        let g = gl.api();
        unsafe {
            let program = g.create_program()?;
            let vertex = compile(g, glow::VERTEX_SHADER, VERTEX)?;
            let fragment = compile(g, glow::FRAGMENT_SHADER, FRAGMENT)?;
            g.attach_shader(program, vertex);
            g.attach_shader(program, fragment);
            g.link_program(program);
            if !g.get_program_link_status(program) {
                return Err(format!("the painter's shader would not link: {}", g.get_program_info_log(program)));
            }
            g.delete_shader(vertex);
            g.delete_shader(fragment);
            let vao = g.create_vertex_array()?;
            let corners = g.create_buffer()?;
            g.bind_vertex_array(Some(vao));
            g.bind_buffer(glow::ARRAY_BUFFER, Some(corners));
            let unit: [f32; 8] = [0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0];
            let bytes = std::slice::from_raw_parts(unit.as_ptr() as *const u8, std::mem::size_of_val(&unit));
            g.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STATIC_DRAW);
            g.enable_vertex_attrib_array(0);
            g.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 0, 0);
            g.bind_vertex_array(None);
            let at = ["u_rect", "u_view", "u_uv", "u_color", "u_radius", "u_kind", "u_texture", "u_scale", "u_origin", "u_color2", "u_soft", "u_shape", "u_quad"]
                .map(|name| g.get_uniform_location(program, name));
            Ok(Painter {
                program,
                vao,
                _corners: corners,
                at,
                text: TextRenderer::new(),
                set: HashMap::new(),
                runs: HashMap::new(),
                edges: HashMap::new(),
                frame: 0,
                view: (1.0, 1.0),
                scale: (1.0, 1.0),
                origin: (0.0, 0.0),
                logical: (1.0, 1.0),
                clip: Vec::new(),
                face: TextFace::default(),
            })
        }
    }

    /// Set the text that follows in `face`, until it is set again -- the room's own sans serif
    /// is `TextFace::default()`: words typed in the face they will have. Returns the face before,
    /// to be set back.
    pub fn set_face(&mut self, face: TextFace) -> TextFace {
        self.text.set_face(face);
        std::mem::replace(&mut self.face, face)
    }

    /// Start a picture of `size` device pixels, laid out at `scale` device pixels to a logical
    /// one, and clear it to `ground`.
    pub fn begin(&mut self, gl: &Gl, size: (u32, u32), scale: f32, ground: Color) {
        let g = gl.api();
        unsafe {
            g.disable(glow::SCISSOR_TEST);
            g.clear_color(ground[0] * ground[3], ground[1] * ground[3], ground[2] * ground[3], ground[3]);
            g.clear(glow::COLOR_BUFFER_BIT);
        }
        let logical = (size.0 as f32 / scale, size.1 as f32 / scale);
        self.begin_over(gl, size, Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32), logical);
    }

    /// Start drawing over part of a picture that already has something in it: `part` of a
    /// picture `size` pixels in all, both in the picture's own pixels, laid out as `logical`
    /// pixels across and down. Nothing is cleared.
    ///
    /// The two scales need not agree. Controls over a film whose eyes are side by side are
    /// drawn once into each half, each as though it were the whole window -- and so squeezed
    /// by two, like the film under them, to come out right when each half is stretched over
    /// the window for its eye.
    pub fn begin_over(&mut self, gl: &Gl, size: (u32, u32), part: Rect, logical: (f32, f32)) {
        let g = gl.api();
        self.view = (size.0 as f32, size.1 as f32);
        self.origin = (part.x, part.y);
        self.logical = logical;
        self.scale = (part.w / logical.0.max(1.0), part.h / logical.1.max(1.0));
        self.frame += 1;
        self.clip.clear();
        // Every picture begins in the room's own face, whatever the last left set.
        self.set_face(TextFace::default());
        unsafe {
            g.disable(glow::SCISSOR_TEST);
            g.disable(glow::DEPTH_TEST);
            g.disable(glow::CULL_FACE);
            g.enable(glow::BLEND);
            g.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            g.use_program(Some(self.program));
            g.bind_vertex_array(Some(self.vao));
            g.uniform_2_f32(self.at[1].as_ref(), self.view.0, self.view.1);
            g.uniform_1_i32(self.at[6].as_ref(), 0);
            g.uniform_2_f32(self.at[7].as_ref(), self.scale.0, self.scale.1);
            g.uniform_2_f32(self.at[8].as_ref(), self.origin.0, self.origin.1);
            g.uniform_1_i32(self.at[11].as_ref(), 0);
            g.active_texture(glow::TEXTURE0);
        }
        // Text not drawn for a while is let go of, so a long list scrolled through does not
        // leave every label it ever showed on the GPU.
        let frame = self.frame;
        let stale: Vec<TextKey> = self.set.iter().filter(|(_, s)| s.used + 600 < frame).map(|(k, _)| k.clone()).collect();
        for key in stale {
            if let Some(set) = self.set.remove(&key) {
                for strip in set.text.strips.iter() {
                    unsafe { g.delete_texture(strip.raw) };
                }
            }
        }
        self.runs.retain(|_, (_, used)| *used + 600 >= frame);
        self.edges.retain(|_, (_, used)| *used + 600 >= frame);
    }

    /// Take GL back after something else drew with it mid-frame (a film, with a program of its
    /// own): this painter's program, shapes and blending, as `begin` left them.
    pub fn rebind(&self, gl: &Gl) {
        let g = gl.api();
        unsafe {
            g.enable(glow::BLEND);
            g.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            g.use_program(Some(self.program));
            g.bind_vertex_array(Some(self.vao));
            g.uniform_2_f32(self.at[1].as_ref(), self.view.0, self.view.1);
            g.uniform_1_i32(self.at[6].as_ref(), 0);
            g.uniform_2_f32(self.at[7].as_ref(), self.scale.0, self.scale.1);
            g.uniform_2_f32(self.at[8].as_ref(), self.origin.0, self.origin.1);
            g.active_texture(glow::TEXTURE0);
        }
    }

    /// The picture's size in pixels, and where its logical pixels start in it.
    pub fn view(&self) -> ((f32, f32), (f32, f32), (f32, f32)) {
        (self.view, self.origin, self.scale)
    }

    /// The picture's size in logical pixels.
    pub fn bounds(&self) -> Rect {
        Rect::new(0.0, 0.0, self.logical.0, self.logical.1)
    }

    /// The picture's pixels to a logical one, down the picture: what text is set at.
    pub fn scale(&self) -> f32 {
        self.scale.1
    }

    fn quad(&self, gl: &Gl, rect: Rect, radius: f32, color: Color, kind: i32, uv: [f32; 4]) {
        self.shaded(gl, rect, radius, color, color, 0.0, kind, uv);
    }

    #[allow(clippy::too_many_arguments)]
    fn shaded(&self, gl: &Gl, rect: Rect, radius: f32, color: Color, foot: Color, soft: f32, kind: i32, uv: [f32; 4]) {
        if rect.w <= 0.0 || rect.h <= 0.0 || (color[3] <= 0.0 && foot[3] <= 0.0) {
            return;
        }
        unsafe {
            gl.api().uniform_4_f32(self.at[9].as_ref(), foot[0], foot[1], foot[2], foot[3]);
            gl.api().uniform_1_f32(self.at[10].as_ref(), soft);
        }
        let g = gl.api();
        unsafe {
            g.uniform_4_f32(self.at[0].as_ref(), rect.x, rect.y, rect.w, rect.h);
            g.uniform_4_f32(self.at[2].as_ref(), uv[0], uv[1], uv[2], uv[3]);
            g.uniform_4_f32(self.at[3].as_ref(), color[0], color[1], color[2], color[3]);
            // Past half the shorter side the corner would fold back on itself.
            g.uniform_1_f32(self.at[4].as_ref(), radius.min(rect.w.min(rect.h) * 0.5));
            g.uniform_1_i32(self.at[5].as_ref(), kind);
            g.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
        }
    }

    /// A rectangle with rounded corners.
    pub fn fill(&mut self, gl: &Gl, rect: Rect, radius: f32, color: Color) {
        self.quad(gl, rect, radius, color, 0, [0.0, 0.0, 1.0, 1.0]);
    }

    /// A quadrilateral with rounded corners: `corners` in logical pixels, from its own top left
    /// clockwise (top left, top right, bottom right, bottom left) -- a line of text in a picture
    /// that is turned, or taken askew. Convex, as any such line is.
    pub fn fill_quad(&mut self, gl: &Gl, corners: [(f32, f32); 4], radius: f32, color: Color) {
        let side = |a: (f32, f32), b: (f32, f32)| (b.0 - a.0).hypot(b.1 - a.1);
        let (top, left) = (side(corners[0], corners[1]).max(side(corners[3], corners[2])), side(corners[0], corners[3]).max(side(corners[1], corners[2])));
        if top <= 0.0 || left <= 0.0 || color[3] <= 0.0 {
            return;
        }
        let g = gl.api();
        let flat: [f32; 8] = [corners[0].0, corners[0].1, corners[1].0, corners[1].1, corners[2].0, corners[2].1, corners[3].0, corners[3].1];
        unsafe {
            g.uniform_1_i32(self.at[11].as_ref(), 1);
            g.uniform_2_f32_slice(self.at[12].as_ref(), &flat);
        }
        self.quad(gl, Rect::new(0.0, 0.0, top, left), radius, color, 0, [0.0, 0.0, 1.0, 1.0]);
        unsafe { g.uniform_1_i32(self.at[11].as_ref(), 0) };
    }

    /// A rectangle whose colour runs from `top` at its head to `foot` at its foot.
    pub fn gradient(&mut self, gl: &Gl, rect: Rect, radius: f32, top: Color, foot: Color) {
        self.shaded(gl, rect, radius, top, foot, 0.0, 0, [0.0, 0.0, 1.0, 1.0]);
    }

    /// Light spilling from a rounded rectangle: `color` at `rect`'s edge, gone `spread`
    /// logical pixels out. Drawn before the thing that glows.
    pub fn glow(&mut self, gl: &Gl, rect: Rect, radius: f32, color: Color, spread: f32) {
        self.shaded(gl, rect.inset(-spread), radius + spread, color, color, spread, 0, [0.0, 0.0, 1.0, 1.0]);
    }

    /// A picture, stretched over `rect`. `uv` is the part of it to show: (left, top, right,
    /// bottom), each 0 to 1. `opaque` ignores the picture's own alpha, for one that has none
    /// worth the name -- a decoder's.
    #[allow(clippy::too_many_arguments)]
    pub fn image(&mut self, gl: &Gl, texture: Texture, rect: Rect, uv: [f32; 4], radius: f32, tint: Color, opaque: bool) {
        unsafe { gl.api().bind_texture(glow::TEXTURE_2D, Some(texture.raw)) };
        self.quad(gl, rect, radius, tint, if opaque { 2 } else { 1 }, uv);
    }

    /// A picture whose colours multiply what is drawn under it, as a highlighter's ink does the
    /// paper it is on: white leaves what is under it as it is, and its own alpha is how much it
    /// acts. `uv` as for [`Painter::image`].
    pub fn image_multiplied(&mut self, gl: &Gl, texture: Texture, rect: Rect, uv: [f32; 4]) {
        let g = gl.api();
        // What is drawn comes out with its colour multiplied by its alpha: times what is there,
        // and what is there kept where it does not act.
        unsafe { g.blend_func(glow::DST_COLOR, glow::ONE_MINUS_SRC_ALPHA) };
        self.image(gl, texture, rect, uv, 0.0, [1.0, 1.0, 1.0, 1.0], false);
        unsafe { g.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA) };
    }

    /// A picture filling `rect` without being stretched: scaled until it covers, the overflow
    /// cut off equally on both sides.
    pub fn cover(&mut self, gl: &Gl, texture: Texture, rect: Rect, radius: f32, tint: Color) {
        let picture = texture.width as f32 / texture.height.max(1) as f32;
        let frame = rect.w / rect.h.max(1e-3);
        let uv = if picture > frame {
            let keep = frame / picture;
            [(1.0 - keep) * 0.5, 0.0, (1.0 + keep) * 0.5, 1.0]
        } else {
            let keep = picture / frame;
            [0.0, (1.0 - keep) * 0.5, 1.0, (1.0 + keep) * 0.5]
        };
        self.image(gl, texture, rect, uv, radius, tint, true);
    }

    /// Put a picture on the GPU: `rgba` is four bytes a pixel, alpha not multiplied in, top
    /// row first.
    pub fn texture(&mut self, gl: &Gl, rgba: &[u8], width: u32, height: u32) -> Result<Texture, String> {
        let g = gl.api();
        unsafe {
            let raw = g.create_texture()?;
            g.bind_texture(glow::TEXTURE_2D, Some(raw));
            for (name, value) in [
                (glow::TEXTURE_MIN_FILTER, glow::LINEAR),
                (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
                (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
            ] {
                g.tex_parameter_i32(glow::TEXTURE_2D, name, value as i32);
            }
            g.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            g.tex_image_2d(
                glow::TEXTURE_2D, 0, glow::RGBA8 as i32, width as i32, height as i32, 0, glow::RGBA, glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(rgba)),
            );
            Ok(Texture { raw, width, height })
        }
    }

    pub fn forget(&mut self, gl: &Gl, texture: Texture) {
        unsafe { gl.api().delete_texture(texture.raw) };
    }

    fn set(&mut self, gl: &Gl, text: &str, em: f32, width: f32) -> Option<SetText> {
        self.set_aligned(gl, text, em, width, false)
    }

    fn set_aligned(&mut self, gl: &Gl, text: &str, em: f32, width: f32, left: bool) -> Option<SetText> {
        let key = TextKey {
            text: text.to_string(),
            size: (em * self.scale.1 * 16.0).round() as u32,
            width: (width * self.scale.1).round().max(1.0) as u32,
            left,
            face: self.face,
        };
        if let Some(set) = self.set.get_mut(&key) {
            set.used = self.frame;
            return Some(set.text.clone());
        }
        // White, and tinted when drawn: one texture serves a label in every state it has.
        let (image, ink): (TextImage, f32) = if left {
            (self.text.render_aligned(text, em * self.scale.1, key.width, [255, 255, 255, 255], spatiand_render::TextAlign::Left), 0.0)
        } else {
            self.text.render_and_ink(text, em * self.scale.1, key.width, [255, 255, 255, 255])
        };
        let mut strips = Vec::new();
        for rows in image.rgba.chunks((image.width * STRIP * 4).max(4) as usize) {
            strips.push(self.texture(gl, rows, image.width, rows.len() as u32 / (image.width * 4).max(1)).ok()?);
        }
        // (Not the faintest edge of a letter, which is not seen as one.)
        let mut columns = vec![false; image.width as usize];
        for row in image.rgba.chunks_exact((image.width as usize * 4).max(4)) {
            for (column, pixel) in columns.iter_mut().zip(row.chunks_exact(4)) {
                *column |= pixel[3] > 40;
            }
        }
        let text = SetText { strips: strips.into(), size: (image.width as f32, image.height as f32), ink, columns: columns.into() };
        self.set.insert(key, Set { text: text.clone(), used: self.frame });
        Some(text)
    }

    /// A text set drawn with its top left at (`x`, `y`): the room it took. On whole device pixels,
    /// or the glyphs are resampled and go soft.
    fn draw_set(&mut self, gl: &Gl, set: &SetText, x: f32, y: f32, color: Color) -> (f32, f32) {
        let (sx, sy) = self.scale;
        let (x, mut y) = ((x * sx).round() / sx, (y * sy).round() / sy);
        for &strip in set.strips.iter() {
            let (w, h) = (strip.width as f32 / sy, strip.height as f32 / sy);
            self.image(gl, strip, Rect::new(x, y, w, h), [0.0, 0.0, 1.0, 1.0], 0.0, color, false);
            y += h;
        }
        (set.size.0 / sy, set.size.1 / sy)
    }

    /// Where each glyph of `text` falls when it is drawn as one line at `em` (as [`Painter::label`]
    /// draws it): its bytes in `text`, and its left and right in logical pixels from where the
    /// line's first glyph begins, in the order drawn. For choosing words drawn as a label.
    pub fn places(&mut self, text: &str, em: f32) -> Vec<(std::ops::Range<usize>, f32, f32)> {
        let scale = self.scale.1.max(1e-3);
        let placed = self.text.places(text, em * scale);
        let first = placed.iter().map(|g| g.1).fold(f32::MAX, f32::min);
        placed.into_iter().map(|(bytes, a, b)| (bytes, (a - first) / scale, (b - first) / scale)).collect()
    }

    /// How far a run of `text` goes along a line at `em`, in logical pixels, the spaces at its ends
    /// counted. Nothing is made a picture of, as [`Painter::measure`] does of all it measures: a
    /// text cut into lines, and a caret put in one, ask for many runs that are never drawn.
    pub fn run(&mut self, text: &str, em: f32) -> f32 {
        let key = TextKey { text: text.to_string(), size: (em * self.scale.1 * 16.0).round() as u32, width: 0, left: false, face: self.face };
        let frame = self.frame;
        if let Some((wide, used)) = self.runs.get_mut(&key) {
            *used = frame;
            return *wide / self.scale.1;
        }
        let wide = self.text.advance(text, em * self.scale.1);
        self.runs.insert(key, (wide, frame));
        wide / self.scale.1
    }

    /// Where each character of `text`, one line, begins as it is drawn at `em`, and last where the
    /// line ends: in logical pixels from its start, each letter as near the next as the font sets
    /// the two. None for what does not simply go from left to right a letter at a time (Arabic, the
    /// room's own symbols): [`Painter::run`] of what is before a character is the next best.
    pub fn edges(&mut self, text: &str, em: f32) -> Option<std::rc::Rc<[f32]>> {
        let key = TextKey { text: text.to_string(), size: (em * self.scale.1 * 16.0).round() as u32, width: 0, left: false, face: self.face };
        let frame = self.frame;
        if let Some((edges, used)) = self.edges.get_mut(&key) {
            *used = frame;
            return edges.clone();
        }
        let plain = spatiand_render::symbols::stand_ins(text).is_none();
        let edges = plain.then(|| self.places(text, em)).and_then(|placed| edges_of(text, &placed)).map(Into::into);
        self.edges.insert(key, (edges.clone(), frame));
        edges
    }

    /// How far after the start of `text` its picture's left edge is, in logical pixels: a picture
    /// of text begins at its ink, and most letters have a little room before theirs. What
    /// [`Painter::text`] is to draw at a line's start goes this much after it.
    pub fn ink(&mut self, gl: &Gl, text: &str, em: f32, width: f32) -> f32 {
        self.set(gl, text, em, width).map_or(0.0, |set| set.ink / self.scale.1)
    }

    /// The room between the letters of `text`, one line, about `at`: how far from its picture's left
    /// edge the ink before it ends and the ink after it starts, in logical pixels, either endless
    /// where there is none. None where the letters leave no room there.
    pub fn gap(&mut self, gl: &Gl, text: &str, em: f32, width: f32, at: f32) -> Option<(f32, f32)> {
        let scale = self.scale.1;
        let set = self.set(gl, text, em, width)?;
        gap_in(&set.columns, at * scale, 2.0 * scale).map(|(a, b)| (a / scale, b / scale))
    }

    /// How much room `text` takes at `em`, wrapped to `width`: (width, height) in logical pixels.
    pub fn measure(&mut self, gl: &Gl, text: &str, em: f32, width: f32) -> (f32, f32) {
        match self.set(gl, text, em, width) {
            Some(set) => (set.size.0 / self.scale.1, set.size.1 / self.scale.1),
            None => (0.0, 0.0),
        }
    }

    /// Set `text` with its top left at (`x`, `y`), wrapped to `width`. Returns the room it took.
    pub fn text(&mut self, gl: &Gl, text: &str, x: f32, y: f32, em: f32, width: f32, color: Color) -> (f32, f32) {
        if text.is_empty() {
            return (0.0, em * 1.4);
        }
        let Some(set) = self.set(gl, text, em, width) else { return (0.0, 0.0) };
        self.draw_set(gl, &set, x, y, color)
    }

    /// As [`Painter::text`], with each line starting at `x` rather than centred under the
    /// longest: for prose, a chat's messages. Returns the room it took, as [`Painter::measure_left`].
    pub fn text_left(&mut self, gl: &Gl, text: &str, x: f32, y: f32, em: f32, width: f32, color: Color) -> (f32, f32) {
        if text.is_empty() {
            return (0.0, em * 1.4);
        }
        let room = self.measure_left(gl, text, em, width);
        let Some(set) = self.set_aligned(gl, text, em, width, true) else { return (0.0, 0.0) };
        self.draw_set(gl, &set, x, y, color);
        room
    }

    /// How much room `text` set from the left takes, wrapped to `width`: its longest line's
    /// width, and its height -- both from the one layout [`Painter::text_left`] draws, so a
    /// bubble measured with this is the size of what is drawn in it.
    pub fn measure_left(&mut self, gl: &Gl, text: &str, em: f32, width: f32) -> (f32, f32) {
        if text.is_empty() {
            return (0.0, em * 1.4);
        }
        let h = self.set_aligned(gl, text, em, width, true).map_or(0.0, |t| t.size.1 / self.scale.1);
        // The longest line: what the centred setting crops to, no wider than the wrapping.
        let w = self.measure(gl, text, em, width).0.min(width);
        (w, h)
    }

    /// One line of text in `rect`, middle to middle vertically, at its left edge, its right
    /// edge or centred, and cut short with an ellipsis if it does not fit.
    pub fn label(&mut self, gl: &Gl, text: &str, rect: Rect, em: f32, color: Color, align: f32) -> f32 {
        if text.is_empty() || rect.w <= 0.0 {
            return 0.0;
        }
        let fitted = self.fit(gl, text, em, rect.w);
        // Wide enough that it never wraps: this is a line.
        let wide = 8192.0 / self.scale.1;
        let (w, h) = self.measure(gl, &fitted, em, wide);
        let x = rect.x + (rect.w - w) * align;
        self.text(gl, &fitted, x, rect.y + (rect.h - h) * 0.5, em, wide, color);
        w
    }

    /// `text`, or as much of it as fits in `width` with an ellipsis after.
    fn fit(&mut self, gl: &Gl, text: &str, em: f32, width: f32) -> String {
        if self.fits(gl, text, em, width) {
            return text.to_string();
        }
        // The widths are near enough proportional to guess from, and a guess that is checked.
        let chars: Vec<char> = text.chars().collect();
        let mut keep = chars.len();
        while keep > 1 {
            keep = (keep * 9 / 10).min(keep - 1);
            let cut: String = chars[..keep].iter().collect::<String>().trim_end().to_string() + "\u{2026}";
            if self.fits(gl, &cut, em, width) {
                return cut;
            }
        }
        "\u{2026}".to_string()
    }

    /// Whether `text` is no wider than `width`. Measured as it is drawn only where it is near it:
    /// each length tried of a long name was a picture kept, a gigabyte of them for a list of three
    /// hundred scrolled through.
    fn fits(&mut self, gl: &Gl, text: &str, em: f32, width: f32) -> bool {
        // (A run is a little wider than its ink. Of several lines, there is only the drawing.)
        if !text.contains(['\n', '\r']) && self.run(text, em) > width + em * 0.5 {
            return false;
        }
        self.measure(gl, text, em, 8192.0 / self.scale.1).0 <= width
    }

    /// Draw only inside `rect` until [`Painter::unclip`]: a list's rows scrolled under its edge.
    pub fn clip(&mut self, gl: &Gl, rect: Rect) {
        self.clip.push(rect);
        self.apply_clip(gl);
    }

    pub fn unclip(&mut self, gl: &Gl) {
        self.clip.pop();
        self.apply_clip(gl);
    }

    fn apply_clip(&self, gl: &Gl) {
        let g = gl.api();
        unsafe {
            match self.clip.last() {
                Some(rect) => {
                    let (sx, sy) = self.scale;
                    g.enable(glow::SCISSOR_TEST);
                    // Row 0 is the top here and the bottom to GL, which comes to the same thing.
                    g.scissor(
                        (self.origin.0 + rect.x * sx).floor() as i32,
                        (self.origin.1 + rect.y * sy).floor() as i32,
                        (rect.w * sx).ceil().max(0.0) as i32,
                        (rect.h * sy).ceil().max(0.0) as i32,
                    );
                }
                None => g.disable(glow::SCISSOR_TEST),
            }
        }
    }

    /// How many pictures of text are kept.
    #[cfg(test)]
    pub(crate) fn pictures(&self) -> usize {
        self.set.len()
    }

    /// Finish the picture: leave GL as a caller that draws its own things would expect it.
    pub fn end(&mut self, gl: &Gl) {
        let g = gl.api();
        unsafe {
            g.disable(glow::SCISSOR_TEST);
            g.bind_vertex_array(None);
            g.use_program(None);
        }
    }
}

/// The columns without ink about `at`, from and to, looked for no further than `near` away.
fn gap_in(columns: &[bool], at: f32, near: f32) -> Option<(f32, f32)> {
    let inked = |x: i32| x >= 0 && columns.get(x as usize).is_some_and(|&c| c);
    let clear = (0..=near.ceil() as i32)
        .flat_map(|by| [by, -by])
        .map(|by| (at + by as f32).floor() as i32)
        .find(|&x| !inked(x))?;
    // (Past either end of the picture there is nothing to look at.)
    let wide = columns.len() as i32;
    let from = (0..clear.min(wide)).rev().find(|&x| inked(x)).map_or(f32::NEG_INFINITY, |x| (x + 1) as f32);
    let to = (clear.max(0)..wide).find(|&x| inked(x)).map_or(f32::INFINITY, |x| x as f32);
    Some((from, to))
}

/// Where each character of `text` begins, and last where it ends, from where its glyphs are
/// (`placed`: each one's bytes, left and right, as [`Painter::places`] says). A glyph of several
/// letters (an fi) is shared out evenly among them, and what is one to a reader of several
/// characters (a letter and its accent) has its end for all but the first. None where the glyphs
/// are not in the text's own order, or some of the text has none.
fn edges_of(text: &str, placed: &[(std::ops::Range<usize>, f32, f32)]) -> Option<Vec<f32>> {
    use unicode_segmentation::UnicodeSegmentation;
    // The glyphs of the same characters are one.
    let mut groups: Vec<(std::ops::Range<usize>, f32, f32)> = Vec::new();
    for (bytes, left, right) in placed {
        match groups.last_mut() {
            Some(last) if last.0 == *bytes => last.2 = last.2.max(*right),
            last if last.as_ref().map_or(0, |l| l.0.end) == bytes.start => groups.push((bytes.clone(), *left, *right)),
            _ => return None,
        }
    }
    if groups.last().map_or(0, |g| g.0.end) != text.len() {
        return None;
    }
    let letters: Vec<usize> = text.grapheme_indices(true).map(|(at, _)| at).chain([text.len()]).collect();
    let mut edges = Vec::with_capacity(text.len() + 1);
    let mut group = groups.iter().peekable();
    for (at, _) in text.char_indices() {
        while group.next_if(|g| g.0.end <= at).is_some() {}
        let (bytes, left, right) = group.peek()?;
        // The letters that end in this glyph, and how many of them are before `at`.
        let ends = letters.iter().filter(|&&l| l > bytes.start && l <= bytes.end).count().max(1);
        let before = letters.iter().filter(|&&l| l > bytes.start && l <= at).count();
        let before = before + usize::from(letters.binary_search(&at).is_err());
        edges.push(left + (right - left) * before.min(ends) as f32 / ends as f32);
    }
    edges.push(groups.last().map_or(0.0, |g| g.2));
    Some(edges)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_s_edges_are_where_its_letters_begin() {
        // T and o set nearer than each is wide alone; then a space.
        let to = [(0..1, 0.0, 18.0), (1..2, 18.0, 38.0), (2..3, 38.0, 48.0)];
        assert_eq!(edges_of("To ", &to), Some(vec![0.0, 18.0, 38.0, 48.0]));
        assert_eq!(edges_of("", &[]), Some(vec![0.0]));
        // One glyph of two letters is shared between them.
        assert_eq!(edges_of("fix", &[(0..2, 0.0, 20.0), (2..3, 20.0, 36.0)]), Some(vec![0.0, 10.0, 20.0, 36.0]));
        // A letter and its accent end together, set as one glyph or as two.
        assert_eq!(edges_of("e\u{301}x", &[(0..3, 0.0, 20.0), (3..4, 20.0, 36.0)]), Some(vec![0.0, 20.0, 20.0, 36.0]));
        assert_eq!(edges_of("e\u{301}", &[(0..1, 0.0, 20.0), (1..3, 20.0, 20.0)]), Some(vec![0.0, 20.0, 20.0]));
        // Right to left, or a character with no glyph: not said.
        assert_eq!(edges_of("ab", &[(1..2, 0.0, 9.0), (0..1, 9.0, 18.0)]), None);
        assert_eq!(edges_of("ab", &[(0..1, 0.0, 9.0)]), None);
    }

    #[test]
    fn the_room_between_two_letters_is_found_from_near_it() {
        let ink: Vec<bool> = "##...##.####".chars().map(|c| c == '#').collect();
        assert_eq!(gap_in(&ink, 3.0, 2.0), Some((2.0, 5.0)));
        assert_eq!(gap_in(&ink, 5.4, 2.0), Some((2.0, 5.0)), "on the next letter's edge: the room beside it");
        assert_eq!(gap_in(&ink, 7.9, 2.0), Some((7.0, 8.0)));
        assert_eq!(gap_in(&ink, -3.0, 2.0), Some((f32::NEG_INFINITY, 0.0)), "before the first");
        assert_eq!(gap_in(&ink, 14.0, 2.0), Some((12.0, f32::INFINITY)), "after the last");
        assert_eq!(gap_in(&[true; 20], 10.0, 2.0), None, "letters joined");
    }

    /// Names cut to fit: the pictures kept are of what is drawn, not of each length tried.
    #[test]
    fn a_long_name_cut_to_fit_is_one_picture() {
        let Some((gl, mut p)) = Gl::new().ok().and_then(|gl| Painter::new(&gl).ok().map(|p| (gl, p))) else {
            eprintln!("no GL on this machine: not tried");
            return;
        };
        p.begin(&gl, (900, 760), 1.0, [0.0; 4]);
        for n in 0..20 {
            let name = format!("{n} {}", "holiday photographs of the family ".repeat(6));
            let taken = p.label(&gl, &name, Rect::new(0.0, 0.0, 600.0, 60.0), 36.0, [1.0; 4], 0.0);
            assert!(taken > 480.0 && taken <= 600.0, "{taken}");
        }
        assert!(p.pictures() <= 30, "{} pictures of 20 names", p.pictures());
        // What is just as wide as its room is not cut.
        let wide = p.measure(&gl, "Choose this folder", 36.0, 8192.0).0;
        assert_eq!(p.fit(&gl, "Choose this folder", 36.0, wide), "Choose this folder");
    }

    /// A text taller than a texture may be is drawn all the way down.
    #[test]
    fn a_text_taller_than_a_texture_is_drawn_to_its_end() {
        let Some((gl, mut p)) = Gl::new().ok().and_then(|gl| Painter::new(&gl).ok().map(|p| (gl, p))) else {
            eprintln!("no GL on this machine: not tried");
            return;
        };
        let g = gl.api();
        let (w, h) = (300usize, 200usize);
        unsafe {
            let picture = g.create_texture().unwrap();
            g.bind_texture(glow::TEXTURE_2D, Some(picture));
            g.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, w as i32, h as i32, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
            let framebuffer = g.create_framebuffer().unwrap();
            g.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
            g.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(picture), 0);
            g.viewport(0, 0, w as i32, h as i32);
        }
        // What is seen of `lines` lines, turned `down`: the ink's pixels, the ground's, and the rest.
        let mut seen = |lines: usize, down: f32| {
            let text = vec!["line"; lines].join("\n");
            p.begin(&gl, (w as u32, h as u32), 1.0, [0.0, 0.0, 1.0, 1.0]);
            let tall = p.text_left(&gl, &text, 10.0, -down, 28.0, 280.0, [1.0, 1.0, 1.0, 1.0]).1;
            let mut pixels = vec![0u8; w * h * 4];
            unsafe { g.read_pixels(0, 0, w as i32, h as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut pixels))) };
            let count = |of: &dyn Fn(&[u8]) -> bool| pixels.chunks_exact(4).filter(|c| of(c)).count();
            (tall, count(&|c| c[0] > 200), count(&|c| c[2] < 200))
        };
        let (short, ink, black) = seen(100, 0.0);
        assert!(ink > 100 && black == 0, "{ink} of ink, {black} black");
        let line = short / 100.0;
        // At its top, over the end of a strip, and at its last lines, past the most a texture is.
        for from in [0, 100, 598] {
            let (tall, there, black) = seen(600, line * from as f32);
            assert!((tall - line * 600.0).abs() < 2.0, "{tall}");
            let expected = if from == 598 { ink * 2 / 5 } else { ink };
            assert!(black == 0 && there >= expected * 9 / 10, "line {from}: {there} of ink (of {expected}), {black} black");
        }
    }
}
