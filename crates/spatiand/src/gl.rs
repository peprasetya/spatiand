//! The GLES 3.2 drawing layer.
//!
//! Three pipelines, all sharing one unit-quad vertex buffer:
//!
//! * [`QuadPipeline`] — a textured quad with a transform. Window surfaces, text panels, the
//!   laser beam and its reticle are all this.
//! * [`SkyPipeline`] — the 360° environment, drawn as a full-screen pass that turns each
//!   fragment's clip position back into a viewing direction. No sphere geometry, no cubemap
//!   conversion, and it costs one texture fetch per pixel.
//! * [`BubblePipeline`] — the glass icon bubbles. The skybox doubles as the environment map,
//!   so refraction and reflection are single lookups rather than a second render pass.
//!
//! This lives in the `spatiand` crate rather than `spatiand-render` because it needs
//! Smithay's GL context. `spatiand-render` stays GPU-free and therefore testable anywhere.

use smithay::backend::renderer::gles::{ffi, GlesRenderer};

use glam::{Mat3, Mat4, Vec3};
use spatiand_render::text::TextImage;

/// Shared preamble. GLES needs an explicit precision declaration and there is no reason for
/// the three shaders to disagree about it.
#[cfg(not(target_os = "macos"))]
const PREAMBLE: &str = "#version 320 es\nprecision highp float;\n";
/// The Mac draws through ANGLE on Metal, which is GLES 3.0; nothing here needs more.
#[cfg(target_os = "macos")]
const PREAMBLE: &str = "#version 300 es\nprecision highp float;\n";

/// Vertex shader: an untransformed unit quad, positioned entirely by the MVP.
const QUAD_VERT: &str = r#"
layout(location = 0) in vec2 a_pos;
uniform mat4 u_mvp;
// 1.0 for a strip of a bent window, whose matrix is the places of its edges instead: the middle
// of its left one, the middle of its right one, and the way up (`QuadPipeline::strip`). A corner
// is then its edge and half the way up, and nothing of the other edge: the two strips that share
// an edge put it at the same place to the last bit, and the GPU gives each pixel along it to one
// of the two -- never to both, never to neither.
uniform float u_edges;
out vec2 v_uv;
void main() {
    // The quad spans -0.5..0.5 so that scaling by (width, height) gives a centred quad of
    // exactly that size — placement maths stays in metres with the origin in the middle.
    v_uv = vec2(a_pos.x + 0.5, 0.5 - a_pos.y);
    vec4 corner = vec4(a_pos, 0.0, 1.0);
    if (u_edges > 0.5) {
        corner = a_pos.x < 0.0 ? vec4(1.0, 0.0, a_pos.y, 0.0) : vec4(0.0, 1.0, a_pos.y, 0.0);
    }
    gl_Position = u_mvp * corner;
}
"#;

const QUAD_FRAG: &str = r#"
in vec2 v_uv;
uniform sampler2D u_tex;
uniform vec4 u_tint;
// Left/right halves of a side-by-side source, so one texture can feed both eyes with
// different content. (0,1) means "use the whole thing", which is the mono case.
// Which rectangle of the texture to sample: (u0, u1, v0, v1).
//
// A vec4 rather than the horizontal span it used to be, because a stereo surface can be
// packed top-and-bottom as well as side-by-side -- and over-under is the layout almost every
// stereo 360 photograph and VR180 video actually uses, because it keeps full horizontal
// resolution. See `spatiand_xr_v1`.
uniform vec4 u_uv_range;
// 1.0 to ignore whatever is in the texture's alpha channel.
//
// Needed because a buffer can carry an alpha channel that means nothing. An XRGB buffer --
// which is what XWayland hands over for an ordinary X11 window, and what a good many Wayland
// clients post too -- has eight bits where alpha would be and no obligation to put anything
// sensible in them. Blending against those bits is why a video played in VLC was audible,
// present, and completely see-through: its alpha bytes were zero.
uniform float u_opaque;
// Whether the left and right edges of this quad are seams with a neighbour rather than the
// outside of the picture. A bent window is drawn as strips side by side; each strip's edge is
// softened like any quad's, and where two meet that softening is a faint line down the window
// -- both fading out over the same pixel, the world showing through between them.
uniform vec2 u_seam;
out vec4 f_color;

// **Every screen pixel is the average of what it covers.** A window hanging in the room is
// nearly always drawn smaller than its own pixels -- a 1920-wide terminal a metre and a half
// away is a few hundred screen pixels across -- and one bilinear sample per screen pixel then
// reads only the four texels nearest its centre and skips the rest. Thin strokes of text fall
// between samples, so glyphs came out broken and shimmered as the head moved: "the text quite
// often pixelated". So a pixel whose footprint spans more than one texel takes a grid of
// samples across that footprint -- the parallelogram the screen derivatives give, so a
// window seen at an angle is averaged along its slant -- and a magnified one keeps its single
// sample. Each bilinear sample already averages four texels, so a 3x3 grid covers a
// footprint of about six texels, which is further than any readable window is shrunk.
//
// Samples stay inside `rect`, half a texel in, so one eye's half of a stereo buffer never
// bleeds into the other's at its edge.
vec4 sample_footprint(vec2 uv, vec4 rect) {
    vec2 size = vec2(textureSize(u_tex, 0));
    vec2 dx = dFdx(uv);
    vec2 dy = dFdy(uv);
    float texels = max(length(dx * size), length(dy * size));
    if (texels <= 1.0) {
        return texture(u_tex, uv);
    }
    vec2 lo = vec2(min(rect.x, rect.y), min(rect.z, rect.w)) + 0.5 / size;
    vec2 hi = vec2(max(rect.x, rect.y), max(rect.z, rect.w)) - 0.5 / size;
    int n = texels <= 2.0 ? 2 : 3;
    vec4 sum = vec4(0.0);
    for (int i = 0; i < n; i++) {
        for (int j = 0; j < n; j++) {
            vec2 o = (vec2(float(i), float(j)) + 0.5) / float(n) - 0.5;
            sum += texture(u_tex, clamp(uv + dx * o.x + dy * o.y, lo, hi));
        }
    }
    return sum / float(n * n);
}

void main() {
    vec2 uv = vec2(
        u_uv_range.x + v_uv.x * (u_uv_range.y - u_uv_range.x),
        u_uv_range.z + v_uv.y * (u_uv_range.w - u_uv_range.z)
    );
    f_color = sample_footprint(uv, u_uv_range) * u_tint;
    f_color.a = mix(f_color.a, u_tint.a, u_opaque);
    // The quad's own outline, softened across one screen pixel: how far this pixel is inside
    // each edge, in pixels. Without a multisampled target this is the whole of the edge
    // anti-aliasing, and it costs two derivatives.
    vec2 width = max(fwidth(v_uv), vec2(1e-6));
    float left = mix(v_uv.x / width.x, 1e6, u_seam.x);
    float right = mix((1.0 - v_uv.x) / width.x, 1e6, u_seam.y);
    float inside = min(min(left, right), min(v_uv.y, 1.0 - v_uv.y) / width.y);
    f_color.a *= clamp(inside + 0.5, 0.0, 1.0);
}
"#;

/// Sky vertex shader: the same quad, but pushed straight to the far plane in clip space so it
/// covers the viewport whatever the camera is doing.
const SKY_VERT: &str = r#"
layout(location = 0) in vec2 a_pos;
out vec2 v_ndc;
void main() {
    v_ndc = a_pos * 2.0;
    gl_Position = vec4(v_ndc, 1.0, 1.0);
}
"#;

/// Equirectangular sampling, matching `spatiand_render::sky` exactly.
///
/// The conventions are duplicated here rather than shared, because one side has to run on the
/// GPU. `sky.rs` carries the tests; any change to the maths has to be made in both, and the
/// tests there are what say which one is right.
const SKY_FRAG: &str = r#"
in vec2 v_ndc;
uniform sampler2D u_sky;
// Inverse of projection * (view with translation removed): clip space back to a world ray.
uniform mat4 u_inv_vp;
// (u0, v0, u1, v1) — this eye's half of a stereo source, or the whole texture for mono.
uniform vec4 u_rect;
uniform float u_yaw;
// 0 = full 360, 1 = front hemisphere only.
uniform int u_hemisphere;
uniform float u_brightness;
out vec4 f_color;

const float PI = 3.14159265358979;

void main() {
    vec4 far = u_inv_vp * vec4(v_ndc, 1.0, 1.0);
    vec3 dir = normalize(far.xyz / far.w);

    // +Y is left, so -y is to the viewer's right; measuring azimuth towards -y makes it
    // increase rightwards, which is the direction a panorama unrolls.
    float azimuth = atan(-dir.y, dir.x) - u_yaw;
    azimuth = mod(azimuth + PI, 2.0 * PI) - PI;
    float v = 0.5 - asin(clamp(dir.z, -1.0, 1.0)) / PI;

    float u;
    if (u_hemisphere == 1) {
        // Nothing behind you. Clamping instead would smear the rim of the image all the way
        // round, which looks like a rendering fault rather than a missing half of the source.
        if (abs(azimuth) > PI * 0.5) {
            f_color = vec4(0.0, 0.0, 0.0, 1.0);
            return;
        }
        u = 0.5 + azimuth / PI;
    } else {
        u = 0.5 + azimuth / (2.0 * PI);
    }

    vec2 uv = vec2(mix(u_rect.x, u_rect.z, u), mix(u_rect.y, u_rect.w, v));
    f_color = vec4(texture(u_sky, uv).rgb * u_brightness, 1.0);
}
"#;

/// An application's own eye view, as the room.
///
/// The inverse of how the application drew it: each pixel's direction is turned into the
/// camera the picture was drawn with, divided by its depth to give tangents, and those are
/// mapped through that eye's field of view into its part of the buffer. When that camera is the
/// head right now, this is the picture filling the view. When it is the head as it was a moment
/// ago, the same arithmetic puts the picture back where it was drawn -- which is what holds the
/// world still over a network that is always a little late.
///
/// Frames are spatiand's, like the sky's: +X forward, +Y left, +Z up; and v is 0 at the top of
/// a client's buffer, as it is for the panorama.
const PROJECTION_FRAG: &str = r#"
in vec2 v_ndc;
uniform sampler2D u_tex;
// Inverse of projection * (view with translation removed): clip space back to a world ray.
uniform mat4 u_inv_vp;
// A world direction into the camera the picture was drawn with.
uniform mat3 u_to_frame;
// tan(angleLeft), tan(angleRight), tan(angleDown), tan(angleUp): signed, as XrFovf's are.
uniform vec4 u_tan;
// (u0, v0, u1, v1): this eye's part of the buffer.
uniform vec4 u_rect;
out vec4 f_color;

void main() {
    vec4 far = u_inv_vp * vec4(v_ndc, 1.0, 1.0);
    vec3 dir = u_to_frame * normalize(far.xyz / far.w);
    // Behind the camera, or so far to the side that the picture never covered it: there is
    // nothing to show, and black says so honestly where clamping would smear the edge.
    if (dir.x <= 1e-4) {
        f_color = vec4(0.0, 0.0, 0.0, 1.0);
        return;
    }
    // Right is -Y and up is +Z in this frame.
    float tx = -dir.y / dir.x;
    float ty = dir.z / dir.x;
    float u = (tx - u_tan.x) / (u_tan.y - u_tan.x);
    float v = (u_tan.w - ty) / (u_tan.w - u_tan.z);
    if (u < 0.0 || u > 1.0 || v < 0.0 || v > 1.0) {
        f_color = vec4(0.0, 0.0, 0.0, 1.0);
        return;
    }
    vec2 uv = vec2(mix(u_rect.x, u_rect.z, u), mix(u_rect.y, u_rect.w, v));
    f_color = vec4(texture(u_tex, uv).rgb, 1.0);
}
"#;

/// Glass bubbles.
///
/// The quad carries an implicit hemisphere: the fragment's distance from the centre gives a
/// surface normal without any geometry. That keeps a bubble to two triangles, which matters
/// when there are twenty of them on an 8-CU GPU.
const BUBBLE_FRAG: &str = r#"
in vec2 v_uv;
uniform sampler2D u_sky;
uniform sampler2D u_icon;
uniform vec4 u_rect;
uniform float u_yaw;
uniform int u_hemisphere;
// World-space basis of the quad: columns are right, up, and the outward normal.
uniform mat3 u_basis;
// Direction from the eye to the bubble's centre, world space, normalised.
uniform vec3 u_view_dir;
uniform vec3 u_light_dir;
// 0 for a resting bubble, 1 for the focused one.
uniform float u_focus;
uniform float u_has_icon;
uniform vec4 u_accent;
// 0 while a bubble is arriving or leaving, 1 once settled. Multiplies the whole bubble out
// rather than only its glass, so an appearing icon fades with the sphere around it.
uniform float u_appear;
out vec4 f_color;

const float PI = 3.14159265358979;

vec3 sample_sky(vec3 dir) {
    float azimuth = atan(-dir.y, dir.x) - u_yaw;
    azimuth = mod(azimuth + PI, 2.0 * PI) - PI;
    float v = 0.5 - asin(clamp(dir.z, -1.0, 1.0)) / PI;
    if (u_hemisphere == 1 && abs(azimuth) > PI * 0.5) {
        return vec3(0.0);
    }
    float u = (u_hemisphere == 1) ? 0.5 + azimuth / PI : 0.5 + azimuth / (2.0 * PI);
    return texture(u_sky, vec2(mix(u_rect.x, u_rect.z, u), mix(u_rect.y, u_rect.w, v))).rgb;
}

void main() {
    // -1..1 across the quad, with +y up.
    vec2 p = vec2(v_uv.x, 1.0 - v_uv.y) * 2.0 - 1.0;
    float r2 = dot(p, p);
    if (r2 > 1.0) {
        discard;
    }
    float r = sqrt(r2);
    // Implicit hemisphere: z falls to zero at the rim, giving a normal that turns away from
    // the viewer exactly as a sphere's would.
    float z = sqrt(max(1.0 - r2, 0.0));
    vec3 normal = normalize(u_basis * vec3(p, z));

    // Fresnel: glass is almost a mirror at grazing angles and almost clear head-on. This is
    // the single term that makes it read as glass rather than as a tinted ball.
    float facing = clamp(dot(normal, -u_view_dir), 0.0, 1.0);
    float fresnel = 0.04 + 0.96 * pow(1.0 - facing, 5.0);

    vec3 refracted = refract(u_view_dir, normal, 1.0 / 1.45);
    // Total internal reflection leaves refract() returning zero; fall back to the view
    // direction so the centre of a steeply-viewed bubble does not go black.
    if (dot(refracted, refracted) < 1e-6) {
        refracted = u_view_dir;
    }
    vec3 body = sample_sky(refracted);
    vec3 rim = sample_sky(reflect(u_view_dir, normal));
    vec3 colour = mix(body, rim, fresnel);

    // A soft specular, and a brighter ring right at the silhouette. Together they give the
    // bubble an edge without an outline, which is what stops it looking like a flat disc.
    float specular = pow(clamp(dot(normal, u_light_dir), 0.0, 1.0), 48.0);
    float edge = smoothstep(0.72, 1.0, r);
    colour += vec3(specular) * (0.5 + 0.5 * u_focus);
    colour += u_accent.rgb * edge * (0.10 + 0.55 * u_focus);
    // Darken the very bottom inside face, the way a real bead of glass shadows itself.
    colour *= 1.0 - 0.25 * smoothstep(0.0, -1.0, p.y) * (1.0 - edge);

    if (u_has_icon > 0.5) {
        // The icon sits inside the glass, so it is drawn a little smaller than the bubble and
        // picks up the same specular highlight.
        vec2 icon_uv = (v_uv - 0.5) / 0.62 + 0.5;
        if (all(greaterThanEqual(icon_uv, vec2(0.0))) && all(lessThanEqual(icon_uv, vec2(1.0)))) {
            vec4 icon = texture(u_icon, icon_uv);
            colour = mix(colour, icon.rgb + vec3(specular * 0.6), icon.a);
        }
    }

    // Anti-alias the silhouette. Without this the bubbles crawl badly as the head moves,
    // which at 640 usable pixels across is very visible.
    float alpha = (0.55 + 0.35 * u_focus) * (1.0 - smoothstep(0.985, 1.0, r));
    f_color = vec4(colour, clamp(alpha + fresnel * 0.35, 0.0, 1.0) * u_appear);
}
"#;

/// The shared unit-quad geometry.
///
/// Owned by [`QuadPipeline`] and referenced by the others as a plain id. Nothing is ever
/// destroyed during a session — the pipelines live as long as the process — so there is no
/// lifetime to model here, and modelling one would mean threading a borrow through every draw
/// call for no benefit.
#[derive(Clone, Copy)]
struct UnitQuad {
    vao: u32,
    #[allow(dead_code)]
    vbo: u32,
}

unsafe fn make_unit_quad(gl: &ffi::Gles2) -> UnitQuad {
    // Two triangles, centred on the origin.
    let verts: [f32; 12] = [
        -0.5, -0.5, 0.5, -0.5, 0.5, 0.5, //
        -0.5, -0.5, 0.5, 0.5, -0.5, 0.5,
    ];
    let mut vbo = 0;
    gl.GenBuffers(1, &mut vbo);
    gl.BindBuffer(ffi::ARRAY_BUFFER, vbo);
    gl.BufferData(
        ffi::ARRAY_BUFFER,
        std::mem::size_of_val(&verts) as isize,
        verts.as_ptr() as *const _,
        ffi::STATIC_DRAW,
    );

    let mut vao = 0;
    gl.GenVertexArrays(1, &mut vao);
    gl.BindVertexArray(vao);
    gl.BindBuffer(ffi::ARRAY_BUFFER, vbo);
    gl.EnableVertexAttribArray(0);
    gl.VertexAttribPointer(0, 2, ffi::FLOAT, ffi::FALSE, 8, std::ptr::null());
    gl.BindVertexArray(0);
    UnitQuad { vao, vbo }
}

/// A rounded rectangle, drawn from a signed distance field rather than from a texture.
///
/// Untextured, so the shape comes out of arithmetic on the fragment's position: no atlas, no
/// nine-slice, and no distortion when a card is wide and short. Setting the radius to half the
/// shorter side gives a capsule, and to half of a square gives a circle — which is where the
/// touch dots and slider handles come from, rather than from a second asset that would have to
/// be generated, uploaded and kept in step.
///
/// The edge is antialiased across one pixel. On a panel held at arm's length that is the whole
/// difference between "drawn by a program" and "designed".
const ROUNDED_FRAG: &str = r#"
in vec2 v_uv;
uniform vec4 u_tint;
// Size of this quad in panel pixels, so the corner radius and the antialiased edge are both
// measured in the units the layout is written in.
uniform vec2 u_size;
uniform float u_radius;
out vec4 f_color;
void main() {
    vec2 half_size = u_size * 0.5;
    // Distance from the centre, in pixels, folded into one quadrant by the symmetry.
    vec2 d = abs((v_uv - 0.5) * u_size) - (half_size - vec2(u_radius));
    float dist = length(max(d, 0.0)) + min(max(d.x, d.y), 0.0) - u_radius;
    // One pixel of coverage either side of the boundary.
    float alpha = 1.0 - smoothstep(-0.7, 0.7, dist);
    f_color = vec4(u_tint.rgb, u_tint.a * alpha);
}
"#;

pub struct RoundedPipeline {
    program: u32,
    vao: u32,
    loc_mvp: i32,
    loc_tint: i32,
    loc_size: i32,
    loc_radius: i32,
}

impl RoundedPipeline {
    pub fn new(renderer: &mut GlesRenderer, quads: &QuadPipeline) -> Result<Self, String> {
        let vao = quads.quad.vao;
        renderer
            .with_context(|gl| unsafe {
                let program = link(gl, QUAD_VERT, ROUNDED_FRAG)?;
                let name = |s: &str| std::ffi::CString::new(s).unwrap();
                let at = |s: &str| gl.GetUniformLocation(program, name(s).as_ptr());
                Ok(Self {
                    program,
                    vao,
                    loc_mvp: at("u_mvp"),
                    loc_tint: at("u_tint"),
                    loc_size: at("u_size"),
                    loc_radius: at("u_radius"),
                })
            })
            .map_err(|e| format!("no GL context: {e}"))?
    }

    /// Draw one rounded rectangle. `size` is in the same pixels the radius is given in.
    ///
    /// # Safety
    /// Must be called with the GL context current.
    pub unsafe fn draw(
        &self,
        gl: &ffi::Gles2,
        mvp: &Mat4,
        tint: [f32; 4],
        size: (f32, f32),
        radius: f32,
    ) {
        gl.UseProgram(self.program);
        gl.BindVertexArray(self.vao);
        gl.Enable(ffi::BLEND);
        gl.BlendFunc(ffi::SRC_ALPHA, ffi::ONE_MINUS_SRC_ALPHA);
        gl.UniformMatrix4fv(self.loc_mvp, 1, ffi::FALSE, mvp.to_cols_array().as_ptr());
        gl.Uniform4f(self.loc_tint, tint[0], tint[1], tint[2], tint[3]);
        gl.Uniform2f(self.loc_size, size.0.abs(), size.1.abs());
        // A radius past half the shorter side would make the distance field fold back on
        // itself and pinch the shape; clamping means "very round" is expressible as a large
        // number rather than as an exact one the caller has to work out.
        gl.Uniform1f(
            self.loc_radius,
            radius.min(size.0.abs().min(size.1.abs()) * 0.5),
        );
        gl.DrawArrays(ffi::TRIANGLES, 0, 6);
        gl.BindVertexArray(0);
    }
}

pub struct QuadPipeline {
    plain: QuadProgram,
    quad: UnitQuad,
    /// Whether the next quads are strips, and which of their edges are seams
    /// ([`QuadPipeline::strip`]): kept for the external shader ([`external_shader`]), which is
    /// given it at each of its draws.
    strip: std::cell::Cell<Option<(bool, bool)>>,
}

/// One program of the quad pipeline, and where its uniforms are.
#[derive(Clone, Copy)]
struct QuadProgram {
    program: u32,
    loc_mvp: i32,
    loc_tex: i32,
    loc_tint: i32,
    loc_uv_range: i32,
    loc_opaque: i32,
    loc_seam: i32,
    loc_edges: i32,
    /// The picture's size in its texels: the external shader's, which cannot ask GL for it.
    loc_size: i32,
}

impl QuadProgram {
    unsafe fn of(gl: &ffi::Gles2, program: u32) -> QuadProgram {
        let name = |s: &str| std::ffi::CString::new(s).unwrap();
        QuadProgram {
            program,
            loc_mvp: gl.GetUniformLocation(program, name("u_mvp").as_ptr()),
            loc_tex: gl.GetUniformLocation(program, name("u_tex").as_ptr()),
            loc_tint: gl.GetUniformLocation(program, name("u_tint").as_ptr()),
            loc_uv_range: gl.GetUniformLocation(program, name("u_uv_range").as_ptr()),
            loc_opaque: gl.GetUniformLocation(program, name("u_opaque").as_ptr()),
            loc_seam: gl.GetUniformLocation(program, name("u_seam").as_ptr()),
            loc_edges: gl.GetUniformLocation(program, name("u_edges").as_ptr()),
            loc_size: gl.GetUniformLocation(program, name("u_size").as_ptr()),
        }
    }

    /// Say whether what this program draws next is a strip ([`QuadPipeline::strip`]).
    unsafe fn strip(&self, gl: &ffi::Gles2, strip: Option<(bool, bool)>) {
        let (left, right) = strip.unwrap_or_default();
        gl.Uniform2f(self.loc_seam, left as u32 as f32, right as u32 as f32);
        gl.Uniform1f(self.loc_edges, strip.is_some() as u32 as f32);
    }
}

/// The GL extension an external image is sampled with in GLSL ES 3.
const EXTERNAL_EXTENSION: &str = "GL_OES_EGL_image_external_essl3";

thread_local! {
    /// The quad shader for **external images** (`samplerExternalOES`): a client's picture the GPU
    /// can sample and not draw into -- a hardware decoder's NV12, any YUV dmabuf -- which GL holds
    /// only as `TEXTURE_EXTERNAL_OES`, and which the plain shader cannot sample at all (bound as a
    /// 2D texture it is refused, and whatever was bound before is drawn in its place: the close
    /// button's cross, over a whole window). `None` until the first such picture asks for it
    /// ([`external_shader`]); `Some(None)` where this GL would not build it. The room's thread's,
    /// as its GL context is.
    static EXTERNAL: std::cell::Cell<Option<Option<QuadProgram>>> = const { std::cell::Cell::new(None) };
}

/// **Whether this GL draws external images**, the shader for them built the first time this is
/// asked -- by the first picture that is one (`scene::client_picture`), not as the room starts:
/// most rooms never show one (the Mac's never: no picture there is a dmabuf), and a driver whose
/// compiler cannot build it -- or fails on it, as radeonsi's did on `textureSize()` -- does so
/// then, not at every start. Where it is not built, that is said once, and such a picture is drawn
/// as it was before there was one.
///
/// # Safety
/// Must be called with the GL context current.
pub unsafe fn external_shader(gl: &ffi::Gles2) -> bool {
    if let Some(built) = EXTERNAL.with(|e| e.get()) {
        return built.is_some();
    }
    let built = build_external(gl);
    EXTERNAL.with(|e| e.set(Some(built)));
    built.is_some()
}

/// Whether the external shader is built ([`external_shader`]), which this never does: only then
/// is a picture GL holds as an external image drawn as it is.
pub fn draws_external() -> bool {
    EXTERNAL.with(|e| e.get()).flatten().is_some()
}

/// Whether the external shader has been asked for yet ([`external_shader`]), built or not.
pub fn external_tried() -> bool {
    EXTERNAL.with(|e| e.get()).is_some()
}

/// The plain quad shader with the sampler an external image's, and the picture's size a uniform:
/// `textureSize()` asked of an external image crashed radeonsi's shader compiler (Mesa 26.0.8,
/// 2026-12-22) and the room with it. Otherwise the two are the same source, and draw alike.
fn external_frag() -> String {
    QUAD_FRAG
        .replace("uniform sampler2D u_tex;", "uniform samplerExternalOES u_tex;\nuniform vec2 u_size;")
        .replace("vec2 size = vec2(textureSize(u_tex, 0));", "vec2 size = max(u_size, vec2(1.0));")
}

/// The program of one of the pipelines that show a picture all around the buddy -- the sky, an
/// application's eye views, the bubbles' glass that the sky is seen in -- with the sampler `name`
/// an external image's: the same source otherwise. Built the first time such a picture is the room,
/// which is only where the quads' own is ([`external_shader`]); said once where this GL does not
/// build it, and the picture is then drawn as before there was one.
unsafe fn surrounding_external(gl: &ffi::Gles2, vert: &str, frag: &str, name: &str) -> Option<u32> {
    let frag = frag.replace(&format!("uniform sampler2D {name};"), &format!("uniform samplerExternalOES {name};"));
    match link_with(gl, vert, &frag, Some(EXTERNAL_EXTENSION)) {
        Ok(program) => {
            log::info!("the shader for surroundings that are an external image is built ({name})");
            Some(program)
        }
        Err(why) => {
            log::warn!("the shader for surroundings that are an external image is not built ({name}: {why}): such a picture is drawn wrongly");
            None
        }
    }
}

/// A pipeline's program, and the one for a picture that is an external image, once one has come.
struct Surrounding<P> {
    plain: P,
    external: std::cell::OnceCell<Option<P>>,
}

impl<P> Surrounding<P> {
    fn new(plain: P) -> Self {
        Surrounding { plain, external: std::cell::OnceCell::new() }
    }

    /// Which of the two draws a picture, and the target it is bound by, as
    /// [`QuadPipeline::program_for`] has it for a window's.
    fn program_for(&self, external: bool, build: impl FnOnce() -> Option<P>) -> (&P, u32) {
        if external && draws_external() {
            if let Some(program) = self.external.get_or_init(build) {
                return (program, ffi::TEXTURE_EXTERNAL_OES);
            }
        }
        (&self.plain, ffi::TEXTURE_2D)
    }
}

unsafe fn build_external(gl: &ffi::Gles2) -> Option<QuadProgram> {
    let raw = gl.GetString(ffi::EXTENSIONS);
    let offered = !raw.is_null() && std::ffi::CStr::from_ptr(raw as *const _).to_string_lossy().split(' ').any(|e| e == EXTERNAL_EXTENSION);
    let why = if offered {
        match link_with(gl, QUAD_VERT, &external_frag(), Some(EXTERNAL_EXTENSION)) {
            Ok(program) => {
                log::info!("the window shader for external images is built: a decoder's picture is drawn as it is");
                return Some(QuadProgram::of(gl, program));
            }
            Err(why) => why,
        }
    } else {
        format!("this GL has no {EXTERNAL_EXTENSION}")
    };
    log::warn!("the window shader for external images is not built ({why}): a picture GL holds only as one is drawn as it was, wrongly, and not shown to the assistant");
    None
}

/// A horizontal span over the whole height, which is what every non-stereo caller means.
fn whole_height(range: (f32, f32)) -> [f32; 4] {
    [range.0, range.1, 0.0, 1.0]
}

impl QuadPipeline {
    pub fn new(renderer: &mut GlesRenderer) -> Result<Self, String> {
        renderer
            .with_context(|gl| unsafe { Self::build(gl) })
            .map_err(|e| format!("no GL context: {e}"))?
    }

    unsafe fn build(gl: &ffi::Gles2) -> Result<Self, String> {
        let plain = QuadProgram::of(gl, link(gl, QUAD_VERT, QUAD_FRAG)?);
        let quad = make_unit_quad(gl);
        Ok(Self { plain, quad, strip: std::cell::Cell::new(None) })
    }

    /// Whether external images are drawn as they are: see [`draws_external`].
    pub fn draws_external(&self) -> bool {
        draws_external()
    }

    /// Say whether the next quads are strips of a bent surface, each given by its edges
    /// (`scene::Cut`), and whether its left and right ones join a neighbour, so that they are not
    /// softened. **Sticky**: it holds until it is set again, so whoever sets it must put it back to
    /// `None` afterwards, which is what every other draw assumes.
    ///
    /// # Safety
    /// Must be called with the GL context current.
    pub unsafe fn strip(&self, gl: &ffi::Gles2, strip: Option<(bool, bool)>) {
        // The plain shader's, set now and kept by GL until it is set again, as it always was;
        // the external shader is given it at each of its own draws.
        gl.UseProgram(self.plain.program);
        self.plain.strip(gl, strip);
        self.strip.set(strip);
    }

    /// Which program draws a picture, and the target it is bound by: one GL holds as an external
    /// image by the external shader, where that is built; anything else -- and such a picture
    /// where it is not -- by the plain one as a 2D texture, as before there was one.
    fn program_for(&self, external: bool) -> (QuadProgram, u32) {
        match external.then(|| EXTERNAL.with(|e| e.get()).flatten()).flatten() {
            Some(p) => (p, ffi::TEXTURE_EXTERNAL_OES),
            None => (self.plain, ffi::TEXTURE_2D),
        }
    }

    /// **Make a client's picture ready to be sampled**: filtered linearly and clamped at its
    /// edges, bound to texture unit 0 -- by the target it is drawn by ([`Self::program_for`]).
    ///
    /// Client textures arrive with GL's *default* sampler state, which is NEAREST_MIPMAP_LINEAR.
    /// A texture with no mipmaps and a mipmap filter is incomplete, and an incomplete texture
    /// samples as opaque black -- so the window draws as a perfect black rectangle while the
    /// import is entirely correct. Nothing errors, and reading the texture back shows full
    /// content.
    ///
    /// # Safety
    /// Must be called with the GL context current.
    pub unsafe fn sampling(&self, gl: &ffi::Gles2, texture: u32, external: bool) {
        let (_, target) = self.program_for(external);
        gl.ActiveTexture(ffi::TEXTURE0);
        gl.BindTexture(target, texture);
        gl.TexParameteri(target, ffi::TEXTURE_MIN_FILTER, ffi::LINEAR as i32);
        gl.TexParameteri(target, ffi::TEXTURE_MAG_FILTER, ffi::LINEAR as i32);
        gl.TexParameteri(target, ffi::TEXTURE_WRAP_S, ffi::CLAMP_TO_EDGE as i32);
        gl.TexParameteri(target, ffi::TEXTURE_WRAP_T, ffi::CLAMP_TO_EDGE as i32);
    }

    /// **Draw a client's picture**: opaque, whatever its alpha holds, or with `see_through` as
    /// [`draw_rect`](Self::draw_rect) keeping it; sampling it as GL holds it -- an external image
    /// through the external shader. Every window, menu and subsurface is drawn by this.
    ///
    /// `rect` is `(u0, u1, v0, v1)`, the part of the texture to draw, and for one eye of a
    /// stereoscopic surface comes from [`crate::xr::XrState::eye_rect`]. The quad and its
    /// transform are identical for both eyes; only this differs. That is the entire rendering
    /// consequence of the stereo protocol.
    ///
    /// # Safety
    /// Must be called with the GL context current.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn draw_picture(
        &self,
        gl: &ffi::Gles2,
        texture: u32,
        external: bool,
        mvp: &Mat4,
        tint: [f32; 4],
        rect: [f32; 4],
        see_through: bool,
    ) {
        self.draw_with(gl, texture, external, mvp, tint, rect, if see_through { 0.0 } else { 1.0 });
    }

    /// Draw one textured quad. `mvp` already contains the eye's view-projection.
    ///
    /// # Safety
    /// Must be called with the GL context current, i.e. inside `with_context`.
    pub unsafe fn draw(
        &self,
        gl: &ffi::Gles2,
        texture: u32,
        mvp: &Mat4,
        tint: [f32; 4],
        uv_range: (f32, f32),
    ) {
        self.draw_inner(gl, texture, mvp, tint, whole_height(uv_range), 0.0);
    }

    /// Draw part of a texture, keeping its alpha.
    ///
    /// The rectangle form of [`draw`](Self::draw), for a surface that respects its own
    /// transparency -- a menu with rounded corners -- and has also been cropped by
    /// `wp_viewporter`, so it samples less than the whole buffer.
    ///
    /// # Safety
    /// Must be called with the GL context current.
    pub unsafe fn draw_rect(
        &self,
        gl: &ffi::Gles2,
        texture: u32,
        mvp: &Mat4,
        tint: [f32; 4],
        rect: [f32; 4],
    ) {
        self.draw_inner(gl, texture, mvp, tint, rect, 0.0);
    }

    unsafe fn draw_inner(
        &self,
        gl: &ffi::Gles2,
        texture: u32,
        mvp: &Mat4,
        tint: [f32; 4],
        uv_range: [f32; 4],
        opaque: f32,
    ) {
        self.draw_with(gl, texture, false, mvp, tint, uv_range, opaque);
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_with(
        &self,
        gl: &ffi::Gles2,
        texture: u32,
        external: bool,
        mvp: &Mat4,
        tint: [f32; 4],
        uv_range: [f32; 4],
        opaque: f32,
    ) {
        let (p, target) = self.program_for(external);
        gl.UseProgram(p.program);
        gl.BindVertexArray(self.quad.vao);

        gl.Enable(ffi::BLEND);
        // Straight (non-premultiplied) alpha, matching what the text rasteriser produces.
        gl.BlendFunc(ffi::SRC_ALPHA, ffi::ONE_MINUS_SRC_ALPHA);

        gl.ActiveTexture(ffi::TEXTURE0);
        gl.BindTexture(target, texture);
        gl.Uniform1i(p.loc_tex, 0);
        gl.UniformMatrix4fv(p.loc_mvp, 1, ffi::FALSE, mvp.to_cols_array().as_ptr());
        gl.Uniform4f(p.loc_tint, tint[0], tint[1], tint[2], tint[3]);
        gl.Uniform4f(
            p.loc_uv_range,
            uv_range[0],
            uv_range[1],
            uv_range[2],
            uv_range[3],
        );
        gl.Uniform1f(p.loc_opaque, opaque);
        // (The plain shader has its strip from `strip`, as it always had its seams.)
        if target != ffi::TEXTURE_2D {
            p.strip(gl, self.strip.get());
            let (w, h) = crate::scene::external_size(texture).unwrap_or((1, 1));
            gl.Uniform2f(p.loc_size, w as f32, h as f32);
        }

        gl.DrawArrays(ffi::TRIANGLES, 0, 6);
        gl.BindVertexArray(0);
        if target != ffi::TEXTURE_2D {
            gl.BindTexture(target, 0);
        }
    }

    /// # Safety
    /// Context must be current.
    #[allow(dead_code)]
    pub unsafe fn destroy(&self, gl: &ffi::Gles2) {
        gl.DeleteProgram(self.plain.program);
        if let Some(p) = EXTERNAL.with(|e| e.replace(None)).flatten() {
            gl.DeleteProgram(p.program);
        }
        gl.DeleteBuffers(1, &self.quad.vbo);
        gl.DeleteVertexArrays(1, &self.quad.vao);
    }
}

/// Where in a stereo source one eye's image lives, as `(u0, v0, u1, v1)`.
pub type UvRect = (f32, f32, f32, f32);

pub struct SkyPipeline {
    programs: Surrounding<SkyProgram>,
    vao: u32,
}

struct SkyProgram {
    program: u32,
    loc_sky: i32,
    loc_inv_vp: i32,
    loc_rect: i32,
    loc_yaw: i32,
    loc_hemisphere: i32,
    loc_brightness: i32,
}

impl SkyProgram {
    unsafe fn of(gl: &ffi::Gles2, program: u32) -> SkyProgram {
        let name = |s: &str| std::ffi::CString::new(s).unwrap();
        SkyProgram {
            program,
            loc_sky: gl.GetUniformLocation(program, name("u_sky").as_ptr()),
            loc_inv_vp: gl.GetUniformLocation(program, name("u_inv_vp").as_ptr()),
            loc_rect: gl.GetUniformLocation(program, name("u_rect").as_ptr()),
            loc_yaw: gl.GetUniformLocation(program, name("u_yaw").as_ptr()),
            loc_hemisphere: gl.GetUniformLocation(program, name("u_hemisphere").as_ptr()),
            loc_brightness: gl.GetUniformLocation(program, name("u_brightness").as_ptr()),
        }
    }
}

impl SkyPipeline {
    pub fn new(renderer: &mut GlesRenderer, quads: &QuadPipeline) -> Result<Self, String> {
        let vao = quads.quad.vao;
        renderer
            .with_context(|gl| unsafe {
                let plain = SkyProgram::of(gl, link(gl, SKY_VERT, SKY_FRAG)?);
                Ok(Self { programs: Surrounding::new(plain), vao })
            })
            .map_err(|e| format!("no GL context: {e}"))?
    }

    /// Fill the viewport with the environment.
    ///
    /// `inv_view_projection` must be built from a view matrix with **translation removed** —
    /// the sky is at infinity, and letting the eye offset through makes the background shift
    /// with the neck model, which reads as the world sliding around you.
    ///
    /// `external`: the picture is one GL holds only as an external image
    /// ([`crate::scene::client_picture`]).
    ///
    /// # Safety
    /// Context must be current.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn draw(
        &self,
        gl: &ffi::Gles2,
        texture: u32,
        external: bool,
        inv_view_projection: &Mat4,
        rect: UvRect,
        yaw_offset: f32,
        hemisphere: bool,
        brightness: f32,
    ) {
        let (p, target) = self.programs.program_for(external, || {
            surrounding_external(gl, SKY_VERT, SKY_FRAG, "u_sky").map(|program| SkyProgram::of(gl, program))
        });
        gl.UseProgram(p.program);
        gl.BindVertexArray(self.vao);
        // Opaque and behind everything: no blending, and nothing has been drawn yet, so there
        // is nothing to blend against anyway.
        gl.Disable(ffi::BLEND);

        gl.ActiveTexture(ffi::TEXTURE0);
        gl.BindTexture(target, texture);
        gl.Uniform1i(p.loc_sky, 0);
        gl.UniformMatrix4fv(
            p.loc_inv_vp,
            1,
            ffi::FALSE,
            inv_view_projection.to_cols_array().as_ptr(),
        );
        gl.Uniform4f(p.loc_rect, rect.0, rect.1, rect.2, rect.3);
        gl.Uniform1f(p.loc_yaw, yaw_offset);
        gl.Uniform1i(p.loc_hemisphere, i32::from(hemisphere));
        gl.Uniform1f(p.loc_brightness, brightness);

        gl.DrawArrays(ffi::TRIANGLES, 0, 6);
        gl.BindVertexArray(0);
    }
}

/// An application's eye views, filling the view. See [`PROJECTION_FRAG`].
pub struct ProjectionPipeline {
    programs: Surrounding<ProjectionProgram>,
    vao: u32,
}

struct ProjectionProgram {
    program: u32,
    loc_tex: i32,
    loc_inv_vp: i32,
    loc_to_frame: i32,
    loc_tan: i32,
    loc_rect: i32,
}

impl ProjectionProgram {
    unsafe fn of(gl: &ffi::Gles2, program: u32) -> ProjectionProgram {
        let name = |s: &str| std::ffi::CString::new(s).unwrap();
        ProjectionProgram {
            program,
            loc_tex: gl.GetUniformLocation(program, name("u_tex").as_ptr()),
            loc_inv_vp: gl.GetUniformLocation(program, name("u_inv_vp").as_ptr()),
            loc_to_frame: gl.GetUniformLocation(program, name("u_to_frame").as_ptr()),
            loc_tan: gl.GetUniformLocation(program, name("u_tan").as_ptr()),
            loc_rect: gl.GetUniformLocation(program, name("u_rect").as_ptr()),
        }
    }
}

impl ProjectionPipeline {
    pub fn new(renderer: &mut GlesRenderer, quads: &QuadPipeline) -> Result<Self, String> {
        let vao = quads.quad.vao;
        renderer
            .with_context(|gl| unsafe {
                let plain = ProjectionProgram::of(gl, link(gl, SKY_VERT, PROJECTION_FRAG)?);
                Ok(Self { programs: Surrounding::new(plain), vao })
            })
            .map_err(|e| format!("no GL context: {e}"))?
    }

    /// Fill the viewport with one eye's part of an application's picture.
    ///
    /// `inv_view_projection` is built as the sky's is, translation removed: the eye views are
    /// already drawn from the eye, and letting the neck model through again would count it
    /// twice. `to_frame` turns a world direction into the camera the picture was drawn with;
    /// `tangents` are that eye's field of view as `(left, right, down, up)`; `rect` is
    /// `(u0, v0, u1, v1)`. `external`: as the sky's ([`SkyPipeline::draw`]).
    ///
    /// # Safety
    /// Context must be current.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn draw(
        &self,
        gl: &ffi::Gles2,
        texture: u32,
        external: bool,
        inv_view_projection: &Mat4,
        to_frame: &Mat3,
        tangents: [f32; 4],
        rect: UvRect,
    ) {
        let (p, target) = self.programs.program_for(external, || {
            surrounding_external(gl, SKY_VERT, PROJECTION_FRAG, "u_tex").map(|program| ProjectionProgram::of(gl, program))
        });
        gl.UseProgram(p.program);
        gl.BindVertexArray(self.vao);
        // Opaque and behind everything, as the sky is.
        gl.Disable(ffi::BLEND);
        gl.ActiveTexture(ffi::TEXTURE0);
        gl.BindTexture(target, texture);
        gl.Uniform1i(p.loc_tex, 0);
        gl.UniformMatrix4fv(
            p.loc_inv_vp,
            1,
            ffi::FALSE,
            inv_view_projection.to_cols_array().as_ptr(),
        );
        gl.UniformMatrix3fv(p.loc_to_frame, 1, ffi::FALSE, to_frame.to_cols_array().as_ptr());
        gl.Uniform4f(p.loc_tan, tangents[0], tangents[1], tangents[2], tangents[3]);
        gl.Uniform4f(p.loc_rect, rect.0, rect.1, rect.2, rect.3);
        gl.DrawArrays(ffi::TRIANGLES, 0, 6);
        gl.BindVertexArray(0);
    }
}

/// Everything a bubble needs that varies per bubble.
pub struct BubbleParams<'a> {
    pub mvp: &'a Mat4,
    /// Columns are the quad's world-space right, up and outward normal.
    pub basis: Mat3,
    /// Eye to bubble centre, normalised.
    pub view_dir: Vec3,
    pub light_dir: Vec3,
    /// 0 for resting, 1 for focused.
    pub focus: f32,
    pub icon: Option<u32>,
    pub accent: [f32; 4],
    /// 0..1 arrival progress.
    pub appear: f32,
}

pub struct BubblePipeline {
    programs: Surrounding<BubbleProgram>,
    /// Whether the environment bound for this pass is an external image ([`Self::begin`]).
    external: std::cell::Cell<bool>,
    vao: u32,
}

struct BubbleProgram {
    program: u32,
    loc_mvp: i32,
    loc_sky: i32,
    loc_icon: i32,
    loc_rect: i32,
    loc_yaw: i32,
    loc_hemisphere: i32,
    loc_basis: i32,
    loc_view_dir: i32,
    loc_light_dir: i32,
    loc_focus: i32,
    loc_has_icon: i32,
    loc_accent: i32,
    loc_appear: i32,
}

impl BubbleProgram {
    unsafe fn of(gl: &ffi::Gles2, program: u32) -> BubbleProgram {
        let name = |s: &str| std::ffi::CString::new(s).unwrap();
        let at = |s: &str| gl.GetUniformLocation(program, name(s).as_ptr());
        BubbleProgram {
            program,
            loc_mvp: at("u_mvp"),
            loc_sky: at("u_sky"),
            loc_icon: at("u_icon"),
            loc_rect: at("u_rect"),
            loc_yaw: at("u_yaw"),
            loc_hemisphere: at("u_hemisphere"),
            loc_basis: at("u_basis"),
            loc_view_dir: at("u_view_dir"),
            loc_light_dir: at("u_light_dir"),
            loc_focus: at("u_focus"),
            loc_has_icon: at("u_has_icon"),
            loc_accent: at("u_accent"),
            loc_appear: at("u_appear"),
        }
    }
}

impl BubblePipeline {
    pub fn new(renderer: &mut GlesRenderer, quads: &QuadPipeline) -> Result<Self, String> {
        let vao = quads.quad.vao;
        renderer
            .with_context(|gl| unsafe {
                let plain = BubbleProgram::of(gl, link(gl, QUAD_VERT, BUBBLE_FRAG)?);
                Ok(Self { programs: Surrounding::new(plain), external: std::cell::Cell::new(false), vao })
            })
            .map_err(|e| format!("no GL context: {e}"))?
    }

    /// The program of this pass, and the target its environment is bound by.
    unsafe fn program(&self, gl: &ffi::Gles2) -> (&BubbleProgram, u32) {
        self.programs.program_for(self.external.get(), || {
            surrounding_external(gl, QUAD_VERT, BUBBLE_FRAG, "u_sky").map(|program| BubbleProgram::of(gl, program))
        })
    }

    /// Bind the environment. Called once per eye; the per-bubble state is in [`Self::draw`].
    /// `external`: as the sky's ([`SkyPipeline::draw`]).
    ///
    /// # Safety
    /// Context must be current.
    pub unsafe fn begin(
        &self,
        gl: &ffi::Gles2,
        sky: u32,
        external: bool,
        rect: UvRect,
        yaw_offset: f32,
        hemisphere: bool,
    ) {
        self.external.set(external);
        let (p, target) = self.program(gl);
        gl.UseProgram(p.program);
        gl.Enable(ffi::BLEND);
        gl.BlendFunc(ffi::SRC_ALPHA, ffi::ONE_MINUS_SRC_ALPHA);
        gl.ActiveTexture(ffi::TEXTURE0);
        gl.BindTexture(target, sky);
        gl.Uniform1i(p.loc_sky, 0);
        gl.Uniform4f(p.loc_rect, rect.0, rect.1, rect.2, rect.3);
        gl.Uniform1f(p.loc_yaw, yaw_offset);
        gl.Uniform1i(p.loc_hemisphere, i32::from(hemisphere));
    }

    /// # Safety
    /// Context must be current, and [`Self::begin`] must have run for this eye.
    pub unsafe fn draw(&self, gl: &ffi::Gles2, params: &BubbleParams) {
        let (p, _) = self.program(gl);
        gl.UseProgram(p.program);
        gl.BindVertexArray(self.vao);

        gl.UniformMatrix4fv(
            p.loc_mvp,
            1,
            ffi::FALSE,
            params.mvp.to_cols_array().as_ptr(),
        );
        gl.UniformMatrix3fv(
            p.loc_basis,
            1,
            ffi::FALSE,
            params.basis.to_cols_array().as_ptr(),
        );
        gl.Uniform3f(
            p.loc_view_dir,
            params.view_dir.x,
            params.view_dir.y,
            params.view_dir.z,
        );
        gl.Uniform3f(
            p.loc_light_dir,
            params.light_dir.x,
            params.light_dir.y,
            params.light_dir.z,
        );
        gl.Uniform1f(p.loc_focus, params.focus);
        gl.Uniform1f(p.loc_appear, params.appear);
        gl.Uniform4f(
            p.loc_accent,
            params.accent[0],
            params.accent[1],
            params.accent[2],
            params.accent[3],
        );

        // Texture unit 1 for the icon, so binding it never disturbs the environment map on
        // unit 0 — which is shared by every bubble in the pass.
        gl.ActiveTexture(ffi::TEXTURE1);
        gl.BindTexture(ffi::TEXTURE_2D, params.icon.unwrap_or(0));
        gl.Uniform1i(p.loc_icon, 1);
        gl.Uniform1f(
            p.loc_has_icon,
            if params.icon.is_some() { 1.0 } else { 0.0 },
        );
        gl.ActiveTexture(ffi::TEXTURE0);

        gl.DrawArrays(ffi::TRIANGLES, 0, 6);
        gl.BindVertexArray(0);
    }
}

/// Upload an RGBA image as a texture.
///
/// # Safety
/// Context must be current.
pub unsafe fn upload_rgba(gl: &ffi::Gles2, image: &TextImage) -> u32 {
    upload_raw(gl, image.width, image.height, &image.rgba, false)
}

/// Upload raw RGBA bytes.
///
/// `wrap_horizontally` matters only for the environment map: an equirectangular image joins
/// itself at the seam, and clamping there leaves a visible vertical line down the world.
///
/// # Safety
/// Context must be current. `rgba` must be `width * height * 4` bytes.
pub unsafe fn upload_raw(
    gl: &ffi::Gles2,
    width: u32,
    height: u32,
    rgba: &[u8],
    wrap_horizontally: bool,
) -> u32 {
    let mut tex = 0;
    gl.GenTextures(1, &mut tex);
    gl.BindTexture(ffi::TEXTURE_2D, tex);
    // Text bitmaps are tightly packed and rarely a multiple of four bytes wide; the default
    // 4-byte unpack alignment shears them diagonally, which looks like a transform bug.
    gl.PixelStorei(ffi::UNPACK_ALIGNMENT, 1);
    gl.TexImage2D(
        ffi::TEXTURE_2D,
        0,
        ffi::RGBA as i32,
        width as i32,
        height as i32,
        0,
        ffi::RGBA,
        ffi::UNSIGNED_BYTE,
        rgba.as_ptr() as *const _,
    );
    gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_MIN_FILTER, ffi::LINEAR as i32);
    gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_MAG_FILTER, ffi::LINEAR as i32);
    let wrap_s = if wrap_horizontally {
        ffi::REPEAT
    } else {
        ffi::CLAMP_TO_EDGE
    };
    gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_WRAP_S, wrap_s as i32);
    gl.TexParameteri(
        ffi::TEXTURE_2D,
        ffi::TEXTURE_WRAP_T,
        ffi::CLAMP_TO_EDGE as i32,
    );
    tex
}

thread_local! {
    /// Framebuffers, and textures, whose owners have gone, to be deleted where there is a GL
    /// context: as an output's framebuffer is next made ([`Framebuffer::over`]).
    static GONE: std::cell::RefCell<(Vec<u32>, Vec<u32>)> = const { std::cell::RefCell::new((Vec::new(), Vec::new())) };
}

/// Textures of something being dropped, which has no GL context to delete them in.
pub fn let_go_of_textures(ids: impl IntoIterator<Item = u32>) {
    GONE.with(|gone| gone.borrow_mut().1.extend(ids));
}

/// **A framebuffer that draws into a picture**, let go of with it: dropped, it is deleted as the
/// next one is made.
///
/// Not only its own few bytes: a picture deleted while a framebuffer still has it is kept by GL for
/// as long as the framebuffer is there. Each time an output was built again -- the glasses pulled
/// out, and put back -- the room's whole picture before it stayed on the card, 16 MB of it, and the
/// panel's.
pub struct Framebuffer(u32);

impl Framebuffer {
    /// One that draws into `texture`, a whole picture GL can draw into.
    ///
    /// # Safety
    /// Context must be current. Leaves no framebuffer bound.
    pub unsafe fn over(gl: &ffi::Gles2, texture: u32) -> Result<Framebuffer, String> {
        let (framebuffers, textures) = GONE.with(|gone| std::mem::take(&mut *gone.borrow_mut()));
        gl.DeleteFramebuffers(framebuffers.len() as i32, framebuffers.as_ptr());
        gl.DeleteTextures(textures.len() as i32, textures.as_ptr());
        let mut fbo = 0;
        gl.GenFramebuffers(1, &mut fbo);
        let made = Framebuffer(fbo);
        gl.BindFramebuffer(ffi::FRAMEBUFFER, fbo);
        gl.FramebufferTexture2D(ffi::FRAMEBUFFER, ffi::COLOR_ATTACHMENT0, ffi::TEXTURE_2D, texture, 0);
        let status = gl.CheckFramebufferStatus(ffi::FRAMEBUFFER);
        gl.BindFramebuffer(ffi::FRAMEBUFFER, 0);
        if status == ffi::FRAMEBUFFER_COMPLETE {
            Ok(made)
        } else {
            Err(format!("framebuffer incomplete: {status:#x}"))
        }
    }

    /// GL's number for it.
    pub fn id(&self) -> u32 {
        self.0
    }
}

impl Drop for Framebuffer {
    fn drop(&mut self) {
        GONE.with(|gone| gone.borrow_mut().0.push(self.0));
    }
}

/// A 1x1 white texture, so the plain quad pipeline can draw untextured shapes — the laser
/// beam and its reticle — without a second shader.
///
/// # Safety
/// Context must be current.
pub unsafe fn white_texture(gl: &ffi::Gles2) -> u32 {
    upload_raw(gl, 1, 1, &[255, 255, 255, 255], false)
}

pub unsafe fn link(gl: &ffi::Gles2, vert: &str, frag: &str) -> Result<u32, String> {
    link_with(gl, vert, frag, None)
}

/// [`link`], the fragment shader asking for a GL extension: named after the version, before
/// anything else, as GLSL wants it.
unsafe fn link_with(gl: &ffi::Gles2, vert: &str, frag: &str, extension: Option<&str>) -> Result<u32, String> {
    let vs = compile(gl, ffi::VERTEX_SHADER, &format!("{PREAMBLE}{vert}"))?;
    let frag = match extension {
        Some(name) => {
            let (version, rest) = PREAMBLE.split_once('\n').unwrap_or((PREAMBLE, ""));
            format!("{version}\n#extension {name} : require\n{rest}{frag}")
        }
        None => format!("{PREAMBLE}{frag}"),
    };
    // (A failure is no longer the room's end -- the external shader's is said and gone on from --
    // so nothing of one is left behind.)
    let fs = match compile(gl, ffi::FRAGMENT_SHADER, &frag) {
        Ok(fs) => fs,
        Err(why) => {
            gl.DeleteShader(vs);
            return Err(why);
        }
    };
    let program = gl.CreateProgram();
    gl.AttachShader(program, vs);
    gl.AttachShader(program, fs);
    gl.LinkProgram(program);

    let mut ok = 0;
    gl.GetProgramiv(program, ffi::LINK_STATUS, &mut ok);
    if ok == 0 {
        let mut len = 0;
        gl.GetProgramiv(program, ffi::INFO_LOG_LENGTH, &mut len);
        let mut buf = vec![0u8; len.max(1) as usize];
        gl.GetProgramInfoLog(
            program,
            len,
            std::ptr::null_mut(),
            buf.as_mut_ptr() as *mut _,
        );
        gl.DeleteProgram(program);
        gl.DeleteShader(vs);
        gl.DeleteShader(fs);
        return Err(format!("link failed: {}", String::from_utf8_lossy(&buf)));
    }
    gl.DeleteShader(vs);
    gl.DeleteShader(fs);
    Ok(program)
}

unsafe fn compile(gl: &ffi::Gles2, kind: u32, source: &str) -> Result<u32, String> {
    let shader = gl.CreateShader(kind);
    let ptr = source.as_ptr() as *const _;
    let len = source.len() as i32;
    gl.ShaderSource(shader, 1, &ptr, &len);
    gl.CompileShader(shader);

    let mut ok = 0;
    gl.GetShaderiv(shader, ffi::COMPILE_STATUS, &mut ok);
    if ok == 0 {
        let mut len = 0;
        gl.GetShaderiv(shader, ffi::INFO_LOG_LENGTH, &mut len);
        let mut buf = vec![0u8; len.max(1) as usize];
        gl.GetShaderInfoLog(
            shader,
            len,
            std::ptr::null_mut(),
            buf.as_mut_ptr() as *mut _,
        );
        gl.DeleteShader(shader);
        return Err(format!("compile failed: {}", String::from_utf8_lossy(&buf)));
    }
    Ok(shader)
}

#[cfg(test)]
mod tests {
    /// The external shader is the plain one with only its sampler and the picture's size changed:
    /// a change to the plain one that the two replacements no longer find would build an
    /// "external" shader that samples a 2D texture -- or asks `textureSize()` of an external
    /// image again, which took radeonsi's compiler and the room down with it.
    #[test]
    fn the_external_shader_is_the_plain_one_sampling_an_external_image_by_a_given_size() {
        let external = super::external_frag();
        assert!(super::QUAD_FRAG.contains("uniform sampler2D u_tex;") && super::QUAD_FRAG.contains("textureSize(u_tex, 0)"));
        assert!(external.contains("uniform samplerExternalOES u_tex;") && external.contains("uniform vec2 u_size;"));
        assert!(!external.contains("sampler2D") && !external.contains("textureSize"), "{external}");
        assert_eq!(external.matches("u_size").count(), 2, "{external}");
    }

    /// Likewise those that show a picture all around ([`super::surrounding_external`]), which
    /// change nothing but the sampler.
    #[test]
    fn what_shows_surroundings_has_the_sampler_its_external_shader_changes() {
        for (frag, name) in [(super::SKY_FRAG, "u_sky"), (super::PROJECTION_FRAG, "u_tex"), (super::BUBBLE_FRAG, "u_sky")] {
            assert_eq!(frag.matches(&format!("uniform sampler2D {name};")).count(), 1);
            assert!(!frag.contains(&format!("textureSize({name}")), "asked of an external image, it took radeonsi's compiler down");
        }
    }
}
