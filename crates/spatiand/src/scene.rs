//! Drawing the spatial world.
//!
//! One place that knows how to render an eye: environment, windows, glass bubbles, menus and
//! the pointer, in that order. Both backends call it, so the DRM path and the nested winit
//! path cannot drift apart in what they show.
//!
//! ## Why there is no depth buffer
//!
//! Everything drawn is a flat quad at a known distance, and the sky is at infinity. Sorting
//! back to front is exact for that, costs nothing, and keeps the offscreen target to a single
//! colour attachment — which matters because that target is 3840x1080 and is reallocated on
//! every hotplug.
//!
//! ## The laser beams
//!
//! A ray cast from between the eyes is foreshortened to a dot — it starts at the viewpoint, so
//! there is nothing of it to see. That was the reason the pointer began as a bare reticle.
//!
//! The fix is not to move the *aim*, which has to stay head-relative because the pads are
//! absolute in head space, but to move where the beam is *drawn from*: an anchor roughly where
//! the Deck is being held, below and in front of the eyes and offset to the correct side. The
//! beam then runs from your hands to the cursor, which is what a laser pointer looks like and
//! what every VR headset does, while the aiming maths is untouched.

use glam::{Mat3, Mat4, Quat, Vec3, Vec4};
use spatiand_render::sky::{SkyEye, SkyProjection, SkySource, SkyStereo};
use spatiand_render::{Eye, EyeSide, Hit, Quad, Ray, TextImage, TextRenderer};
use spatiand_shell::{Mode, Shell};

use smithay::backend::renderer::gles::ffi;

use crate::gl::{
    upload_raw, upload_rgba, BubbleParams, BubblePipeline, ProjectionPipeline, QuadPipeline,
    RoundedPipeline, SkyPipeline,
};

/// Angular size of the pointer reticle, degrees. Constant in *angle*, not in metres, so it
/// stays the same size on screen wherever it lands.
const RETICLE_DEG: f32 = 1.1;
/// Diameter of a launcher bubble, metres, at the arc radius.
///
/// 0.16 m at 2 m is about 4.6°. That sounds small and is not: it is roughly a thumbnail at
/// arm's length, and at 48 px per degree it still gets ~220 px of icon.
///
/// The size is forced by the vertical field. Three rows of bubbles *plus their labels* have to
/// fit inside 23°, and at the 0.30 m this started with, the top and bottom rows were simply
/// outside the field — visible only by tilting your head.
const BUBBLE_DIAMETER_M: f32 = 0.16;
/// Where the key light sits, matching the one baked into the generated environment so the
/// specular highlights agree with the background.
const LIGHT_DIR: Vec3 = Vec3::new(0.55, 0.6, 0.58);
/// Resolution icons are rasterised at.
///
/// A bubble is ~4.6° across and the display resolves ~48 px per degree, so the icon inside it
/// occupies roughly 140 px. 256 leaves room for the focused bubble's scale-up and for a
/// headset with better optics, without being wasteful across forty apps.
const ICON_TEXTURE_PX: u32 = 256;
/// Resolution a window's title-bar icon is loaded at.
///
/// Far smaller than a launcher bubble's: the bar is about 2 degrees tall and the icon a little
/// under that, so it lands on roughly 80 display pixels. 128 leaves room for a window dragged
/// close to the face without being forty icons' worth of memory.
const WINDOW_ICON_PX: u32 = 128;
/// How far below level the keyboard hangs, radians, and how far away.
///
/// The first attempt put it where a real keyboard sits -- 30 degrees down and close -- which
/// is right for a desk and wrong here: the vertical field is 23 degrees, so at 30 degrees the
/// keyboard was entirely outside it. You could point at it, but not see what you were
/// pointing at.
///
/// The budget is unforgiving. A window is about 17 degrees tall against 23 total, so the
/// keyboard gets half the vertical field and hangs just below the eye line.
const KEYBOARD_GAP: f32 = 0.026;
const KEYBOARD_DISTANCE: f32 = 1.3;
/// Width the keyboard's face is rasterised at.
///
/// Fixed rather than derived from the buddy's pixel density, because the keyboard is
/// resizable: deriving it would rebuild sixty labels on every frame of a resize drag. At a
/// keyboard about 26 degrees across on a 48 px/degree panel this is comfortably oversampled.
const KEYBOARD_FACE_PX: u32 = 1792;
/// How far a hovered key stands off the face, metres.
///
/// Six millimetres to begin with, which was honest about the arithmetic — a quarter of a degree
/// at arm's length — and invisible to the person wearing the glasses, who reported the keyboard
/// as flat. Depth alone is a weak cue at this size; what carries it is the shadow beneath the
/// cap and the cap growing very slightly as it comes closer, so all three are turned up
/// together rather than the distance alone.
const HOVER_LIFT_M: f32 = 0.018;
/// How far a pressed key sinks *below* the face, metres.
///
/// Past where it started, not merely back to flat. A key that returns to level on being
/// pressed looks like the hover ending; one that goes under reads as having bottomed out.
const PRESS_SINK_M: f32 = 0.007;
/// How much a cap grows as it rises and shrinks as it is pressed.
///
/// Small on purpose. This is perspective, not a cartoon: the amount a cap really would gain by
/// coming 18 mm closer is under a percent, and the exaggeration here is what makes the movement
/// legible at a glance without the letters appearing to swim.
const HOVER_GROW: f32 = 1.06;
const PRESS_SHRINK: f32 = 0.93;
/// How far a popup stands off the window it belongs to, metres, per level of nesting.
///
/// There is no depth buffer — the scene is flat quads sorted back to front — so a menu drawn
/// exactly on its window's plane is two coplanar surfaces arguing over every pixel, which
/// reads as the menu flickering whenever the head moves. This is a millimetre: invisible as a
/// gap at arm's length, decisive as a separation.
const POPUP_LIFT_M: f32 = 0.001;
/// Width one raised keycap is rasterised at.
///
/// Several times the ~120 px a cell gets on the baked face. This is the one key being looked at
/// directly, it costs a texture a few hundred pixels across, and it is only built when the
/// pointer first crosses onto that key.
const KEY_CAP_PX: u32 = 384;
/// How many raised key caps are kept before those of keys no longer on the face are let go of.
/// More than a face holds at both lifts, so a face's own are never what is pruned.
const KEY_CAPS_KEPT: usize = 256;

/// Which of the raised caps `ids` are of no key on `keyboard`'s face as it is now, at either lift.
fn stale_key_caps<'a>(ids: impl Iterator<Item = &'a String>, keyboard: &spatiand_shell::keyboard::Keyboard) -> Vec<String> {
    use crate::keyboard_face::{cap_id, Lift};
    let current: std::collections::HashSet<String> =
        keyboard.layout().into_iter().flat_map(|(key, _)| [cap_id(keyboard, key, Lift::Hover), cap_id(keyboard, key, Lift::Press)]).collect();
    ids.filter(|id| !current.contains(*id)).cloned().collect()
}
/// Half the width of a full launcher row, in degrees, for placing the page dots just outside
/// it. Mirrors `spatiand_shell::launcher::COLUMN_SPACING_DEG` and is kept here so the scene
/// does not have to reach into the shell's layout arithmetic.
const COLUMN_SPACING_DEG_LOCAL: f32 = 9.0;

/// One window, ready to draw: its imported texture and where it sits.
pub struct WindowQuad {
    /// The window itself, not an index into anything.
    ///
    /// Positional indices into `Space::elements()` are **not stable**: raising a window on
    /// click reorders that iterator, so the index the pointer was holding then refers to a
    /// different window. The symptom was clicking inside an application and having focus jump
    /// to another one, which reads as the pointer being broken rather than as identity being
    /// wrong.
    pub window: smithay::desktop::Window,
    pub surface: smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
    pub texture: u32,
    /// The picture is one GL holds only as an external image (`TEXTURE_EXTERNAL_OES`): a picture
    /// the GPU samples and does not draw into, such as a hardware decoder's NV12
    /// ([`client_picture`]). Drawn by the quad pipeline's external shader
    /// (`QuadPipeline::draw_picture`) -- or, where this GL has none, smithay's texture of it as
    /// before, which is not the picture as it is (`crate::gl::draws_external`).
    pub external: bool,
    /// The surface's size, in the surface's own logical pixels -- **not** the texture's.
    ///
    /// Everything about the window's shape comes from this: its aspect, the pointer
    /// coordinates it is sent, and the size a resize asks it for. The two are usually the same
    /// and were once treated as one, which is fine until a client says its buffer is not its
    /// size. `wp_viewporter` exists to say exactly that -- a side-by-side window committing a
    /// buffer twice as wide so that each eye gets its full width -- and so does a buffer scale.
    /// Reading the texture here drew such a window twice as wide as it asked to be.
    pub pixels: (u32, u32),
    /// Where the window starts within its surface, in the surface's logical pixels: (0, 0)
    /// unless the client drew more than its window -- see [`window_part`]. `pixels` and `crop`
    /// are already the window's own; this is for anything that speaks to the client, whose
    /// coordinates are its surface's.
    pub origin: (i32, i32),
    /// The texture's own size, in its pixels: what a test reads back to see the window's own
    /// picture.
    pub buffer: (u32, u32),
    /// Which part of the texture the surface is, as `(u0, u1, v0, v1)`. The whole of it unless
    /// the client cropped with a viewport. Sampling reads this; nothing about shape does.
    pub crop: [f32; 4],
    pub placement: crate::window::Placement,
    pub focused: bool,
    /// Rasterised title, if one has been built for this window.
    pub title: Option<TitleTexture>,
    /// The application's own icon, for the left of the title bar.
    pub icon: Option<TitleTexture>,
    /// True while a pointer is over the close button, which is the only thing that colours it.
    pub close_hot: bool,
    /// The layout's id for the window: what the shell's lists and a window's own menu name it by.
    pub id: Option<usize>,
    /// True while a pointer is over the `⋯`, the window's own menu button.
    pub more_hot: bool,
    /// The mark beside `⋯`: what state of the window's it is lit for and a press on it ends
    /// (recording, on the screen, pinned), or none. Set by the room's loop once a frame
    /// (`crate::window_menu::mark_windows`); the pin is already known here.
    pub mark: Option<spatiand_shell::WindowAction>,
    /// True while a pointer is over the mark.
    pub mark_hot: bool,
    /// The window's own menu is open: its button stays lit.
    pub more_open: bool,
    /// It is shown on the device's own screen too ("Show on screen"), whole: set by the room's
    /// loop once a frame with the marks (`crate::window_menu`). What the buddy sees of it there
    /// is all of it, whatever the glasses show (`crate::assist`).
    pub on_screen: bool,
    /// True while a pointer is anywhere over this window. A pinned window has no bar to keep
    /// its buttons on, so it shows them only then: the picture is the point.
    pub aimed: bool,
    /// What this window's sound is doing, if it has any.
    ///
    /// `None` means the window has never made a sound, and it then has no speaker on its bar
    /// at all — a mute button on a window that cannot make a noise is a control that does
    /// nothing, and there would be one on every window in the room.
    pub sound: Option<WindowSound>,
    /// True while a pointer is over the mute button.
    pub mute_hot: bool,
    /// The window has a menu button on its bar: its application's menus are not in it.
    pub has_menu: bool,
    /// True while a pointer is over the menu button.
    pub menu_hot: bool,
    /// Menus and dropdowns this window has open, innermost last.
    pub popups: Vec<PopupQuad>,
    /// What the client said this surface is: mono or stereo, and how packed. Default for a
    /// client that never asked, which is a mono window. See `spatiand_xr_v1`.
    pub xr: crate::xr::XrState,
    /// How visible this window is, 0..1. Always 1 unless the client asked the compositor to
    /// fade it when the buddy is not attending to it — see [`crate::attention`].
    ///
    /// Applied to the chrome and its furniture as well as to the surface, because the point of
    /// the request is that the window gets out of the way, and a frame with a title bar around
    /// an invisible surface is a black-bordered hole in the middle of a film.
    pub fade: f32,
}

/// The radius of the cylinder a flat window is "bent" round: so large that nothing a window can
/// be wide enough to span turns by a hair, which draws as the one strip it is.
const FLAT_RADIUS_M: f64 = 1.0e6;

/// The part of a texture rectangle `(u0, u1, v0, v1)` that lies between `from` and `to` of its
/// width, which is how one strip of a bent window picks out its share of the picture.
fn cut(rect: [f32; 4], from: f32, to: f32) -> [f32; 4] {
    let width = rect[1] - rect[0];
    [rect[0] + width * from, rect[0] + width * to, rect[2], rect[3]]
}

/// One strip of a bent piece: where its edges go (`QuadPipeline::strip`), which part of the
/// piece's picture it shows, and whether its left and right edges are joins with the strips beside
/// it.
struct Cut {
    model: Mat4,
    from: f32,
    to: f32,
    seams: (bool, bool),
}

/// What a window is playing, as far as its title bar is concerned.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowSound {
    pub muted: bool,
    /// What the app is actually using, rather than how wide its connection is. `None` while
    /// it is silent, which is what makes the speaker fade out when a video ends.
    pub sounding: Option<spatiand_audio::Layout>,
    /// Loudest sample in the last block, for how brightly the speaker is lit.
    pub peak: f32,
    /// This window's own volume: 1 as it comes.
    pub gain: f32,
}

/// A popup, already imported, placed in its parent window's own pixels.
///
/// Deliberately *not* a quad in its own right. A popup is positioned by the client against the
/// surface it belongs to and has no independent existence in the room — giving it its own
/// placement would mean a menu that could drift away from its window. Keeping it in the
/// parent's pixel space means it is drawn, hit-tested and dismissed as part of that window,
/// and one ray test serves both because they are coplanar.
#[derive(Clone)]
pub struct PopupQuad {
    pub surface: smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
    pub texture: u32,
    /// An external image: see [`WindowQuad::external`].
    pub external: bool,
    /// Top-left corner in the parent surface's pixels. May be negative: a menu is allowed to
    /// hang off the edge of the window that opened it, and frequently does.
    pub offset: (i32, i32),
    /// The popup's logical size, like [`WindowQuad::pixels`] and for the same reasons.
    pub pixels: (u32, u32),
    /// Which part of its texture the popup is. See [`WindowQuad::crop`].
    pub crop: [f32; 4],
    /// True when the buffer has no alpha channel, so whatever is in those bits is meaningless
    /// and must not be blended against. See `u_opaque` in [`crate::gl`].
    pub opaque: bool,
    /// Where it takes the pointer, in its own pixels, when that is not everywhere: a subsurface
    /// that only shows something (a browser's status bubble) says nowhere, and the pointer goes
    /// through it to what is behind.
    pub input: Option<smithay::wayland::compositor::RegionAttributes>,
    /// Where this quad starts within `surface`, in the surface's pixels: nothing for a menu or a
    /// subsurface, which is all of its own surface. A part of the window's own surface shown
    /// beside the window (`spatiand_xr_surface_v1.set_beside`) starts where that part does, and
    /// the pointer on it is told the surface's coordinates, not the quad's.
    pub within: (i32, i32),
}

/// A window title, already on the GPU.
#[derive(Clone, Copy)]
pub struct TitleTexture {
    pub id: u32,
    pub aspect: f32,
}

/// A texture and the aspect ratio of the image in it.
#[derive(Clone, Copy)]
struct Texture {
    id: u32,
    aspect: f32,
}

/// Where an icon has got to. See [`crate::icon::Loader`].
#[derive(Clone, Copy)]
enum Icon {
    Loading,
    /// Looked for, and there is none: a dialog, something started from a terminal, an entry
    /// naming an icon that is not installed. Remembered, so it is looked for once rather than
    /// once a frame.
    Missing,
    Ready(Texture),
}

/// Everything a menu needs on the GPU.
///
/// All of it is rasterised **white** and coloured by the tint at draw time, so which row is
/// selected — and therefore which row is bright — is decided while drawing rather than while
/// rasterising. That is what makes moving the cursor free.
struct MenuTextures {
    /// The menu's lines of text -- its title, its rows in view, its buttons -- by em (its bits)
    /// and words: made as they come into view, and kept as the list moves under them.
    lines: std::collections::HashMap<u32, std::collections::HashMap<String, Texture>>,
    detail: Option<Texture>,
    /// What `detail` was made from.
    detail_text: String,
    /// The explanation's height in logical panel pixels, which the layout needs and only the
    /// rasteriser knows, since it depends on how many lines the text wrapped onto.
    detail_height: f32,
    /// How tall the explanation's own picture is, which is less than the room kept for it when
    /// it is one line.
    detail_drawn: f32,
    /// The footer's pieces, `(group, is a key, its words)`: the pad's buttons as keycaps, each
    /// with its verb, as the apps' foot hints are (`crate::menu::footer_parts`).
    footer: Vec<(usize, bool, Texture)>,
    /// Device pixels per logical panel pixel when this was built. A different headset, or a
    /// different eye resolution, means rasterising again rather than magnifying.
    scale: f32,
}

/// How many of a menu's lines are kept before those not in view are let go of: more than are
/// ever in view.
const MENU_LINES_KEPT: usize = 96;

impl MenuTextures {
    fn new(scale: f32) -> Self {
        Self { lines: Default::default(), detail: None, detail_text: String::new(), detail_height: 0.0, detail_drawn: 0.0, footer: Vec::new(), scale }
    }

    fn line(&self, em: f32, words: &str) -> Option<&Texture> {
        self.lines.get(&em.to_bits())?.get(words)
    }

    /// # Safety
    /// Context must be current.
    unsafe fn destroy(&self, gl: &ffi::Gles2) {
        for texture in self.lines.values().flat_map(|lines| lines.values()).chain(&self.detail) {
            gl.DeleteTextures(1, &texture.id);
        }
    }
}

/// The status bar's text as it is on the GPU (`Scene::sync_status`).
struct StatusBar {
    /// The time and the charge.
    line: Texture,
    /// The marks before it, if there are any, and how far before the line's left edge they begin,
    /// in heights of the line.
    marks: Option<(Texture, f32)>,
}

/// The volume indicator's two pieces of text and what they say (`Scene::sync_volume`).
struct VolumePill {
    percent: u8,
    muted: bool,
    /// The speaker, or the crossed one, and its size in degrees.
    symbol: Texture,
    symbol_deg: (f32, f32),
    /// "45%", and its size in degrees.
    number: Texture,
    number_deg: (f32, f32),
}

/// The em of the volume indicator's number, in degrees: the notice card's, which is read at a
/// glance as this is. The status bar's is smaller, being there all the time.
const VOLUME_EM_DEG: f32 = 0.62;
/// The indicator's bar: how wide and how tall, in degrees.
const VOLUME_BAR_DEG: (f32, f32) = (4.0, 0.24);
/// Between the speaker, the bar and the number, in degrees.
const VOLUME_GAP_DEG: f32 = 0.42;
/// The room kept for the number, in degrees: "100%" at [`VOLUME_EM_DEG`], so the indicator is
/// one width whatever it says.
const VOLUME_NUMBER_DEG: f32 = 1.75;

/// The menu card's colours.
///
/// The same language as the sidecar: a near-black ground, one accent, and text in two weights.
/// A card has to be legible against a bright panorama without becoming a solid rectangle
/// hanging in the room, which is what sets the ground's alpha.
const CARD_GROUND: [f32; 4] = [0.043, 0.05, 0.072, 0.93];
/// A hairline of accent just outside the card, so it ends somewhere definite. Without it the
/// card's edge is wherever the background happens to be dark, which reads as a smudge.
const CARD_RIM: [f32; 4] = [0.55, 0.70, 1.0, 0.16];
const ROW_SELECTED: [f32; 4] = [0.42, 0.68, 1.0, 0.20];
/// The bar at the selected row's left edge. The wash alone is not enough against a bright
/// environment; a saturated shape at full alpha is legible whatever is behind the card.
const ROW_MARK: [f32; 4] = [0.45, 0.72, 1.0, 1.0];
const INK: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
const INK_ROW: [f32; 4] = [0.78, 0.82, 0.90, 1.0];
const INK_TRAILING: [f32; 4] = [0.50, 0.70, 1.0, 1.0];
const INK_DETAIL: [f32; 4] = [0.70, 0.76, 0.87, 1.0];
const INK_HINT: [f32; 4] = [0.50, 0.55, 0.66, 1.0];
const SEPARATOR: [f32; 4] = [1.0, 1.0, 1.0, 0.10];
const SCROLL_TRACK: [f32; 4] = [1.0, 1.0, 1.0, 0.08];
const SCROLL_THUMB: [f32; 4] = [0.42, 0.68, 1.0, 0.70];
/// A keycap in a card's footer: the apps' (`look::keys` in the dark look), a lighter rim, a face
/// a little off the card's ground, and a shade along its foot.
const KEY_RIM: [f32; 4] = [1.0, 1.0, 1.0, 0.16];
const KEY_FACE: [f32; 4] = [1.0, 1.0, 1.0, 0.06];
const KEY_SHADE: [f32; 4] = [0.0, 0.0, 0.0, 0.35];
/// A footer's words, and a keycap's letters, in logical panel pixels: `look::keys`'s sizes.
const FOOT_WORDS_EM: f32 = 23.0 * 0.92;
const FOOT_KEY_EM: f32 = FOOT_WORDS_EM * 0.86;

/// Em size of a row's trailing status, in logical panel pixels. Smaller than the label it sits
/// beside: it qualifies the row rather than naming it.
const TRAILING_EM: f32 = 23.0;

/// How much of the horizontal field the card spans, and how much of the vertical it may use.
///
/// The horizontal fraction is the card's *identity* — it is the same width in every menu, so
/// moving between settings and the environment list does not resize the thing you are reading.
/// The vertical fraction is a budget, not a size: the card is as tall as its contents need up
/// to this, and rows past it scroll.
const CARD_FOV_FRACTION: f64 = 0.62;
const CARD_HEIGHT_FRACTION: f64 = 0.68;
/// How far in front of the buddy a menu hangs, metres.
const MENU_DISTANCE: f32 = 1.6;

/// Which of the three pointers this is.
///
/// Two thumbs and a mouse. They have to be told apart at a glance — a two-handed gesture is
/// impossible to aim otherwise — and colour reads more easily out of the corner of an eye than
/// shape does. Warm for the right hand, cool for the left, and a pale green for the mouse,
/// which is nobody's hand and should not look like one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pointing {
    RightThumb,
    LeftThumb,
    Mouse,
}

impl Pointing {
    fn hue(self) -> [f32; 3] {
        match self {
            Pointing::RightThumb => [1.0, 0.78, 0.42],
            Pointing::LeftThumb => [0.52, 0.82, 1.0],
            Pointing::Mouse => [0.62, 1.0, 0.72],
        }
    }
}

/// Textures and pipelines that live for the session.
pub struct Scene {
    /// The assistant's figure (`crate::avatar`), when the GL here can draw it.
    avatar: Option<crate::avatar::Avatar>,
    quads: QuadPipeline,
    rounded: RoundedPipeline,
    sky_pipeline: SkyPipeline,
    projection_pipeline: ProjectionPipeline,
    bubbles: BubblePipeline,

    sky: u32,
    sky_source: SkySource,
    /// A client's surface standing in for the environment this frame. See `set_sky_override`.
    sky_override: Option<SkyOverride>,
    /// An application's own eye views standing in for the environment this frame. Drawn in
    /// the sky's place, and wins over it. See `set_projection`.
    projection: Option<ProjectionOverride>,
    /// How the application under the pointer has it look this frame. See `set_pointer_shape`.
    pointer_shape: Option<Shape>,
    white: u32,
    reticle: u32,
    /// A double-headed arrow, turned in the plane to suit whichever edge is under the pointer.
    resize_cursor: u32,
    /// The cross on a window's close button.
    close_glyph: u32,
    /// The dash on a window's hide button.
    hide_glyph: u32,
    /// The small picture in a bigger one, on a window's pin button.
    pin_glyph: u32,
    /// A camera, a recording's dot and a screen: rows of a window's own menu, and its mark.
    camera_glyph: u32,
    record_glyph: u32,
    screen_glyph: u32,
    /// A box with an arrow leaving it: the row that opens a host's link on its computer instead.
    link_glyph: u32,
    /// The ring of what the assistant points out (`crate::assist::Mark`).
    mark_ring: u32,
    /// What it points out now, with its words as a picture: [`Self::sync_mark`], once a frame.
    mark: Option<(crate::assist::Mark, Option<TitleTexture>)>,
    /// The words of a window's own menu, made the first time one is wanted.
    window_labels: Vec<(&'static str, Texture)>,
    /// The window's own menu on show, or the one last shown while it leaves: the window, its
    /// rows and the cursor. From the shell, once a frame (`Self::sync_apps`).
    window_menu: Option<(usize, Vec<spatiand_shell::WindowRow>, usize)>,
    /// The speaker on a window's mute button, sounding and silenced.
    speaker_glyph: u32,
    speaker_off_glyph: u32,
    /// A second cursor shape for the left pad. Different in outline as well as colour, so the
    /// two are distinguishable to someone who cannot rely on hue.
    reticle_left: u32,
    /// Rounded glass, for window frames and title bars.
    glass: u32,
    /// The same with barely a corner, for the hairline round a window pinned to the glass.
    glass_pinned: u32,

    /// One per app in the launcher, in the same order.
    app_labels: Vec<Texture>,
    /// The line above the launcher's bubbles -- whose applications these are, or what has been
    /// typed to narrow them -- and the text it was made from.
    launcher_caption: Option<Texture>,
    launcher_caption_text: String,
    /// What each bubble shows inside the glass: its icon, or its initial while the icon loads
    /// or where there is none.
    app_glyphs: Vec<Texture>,
    /// The initials among `app_glyphs`, which belong to this level of the launcher and go when
    /// it is rebuilt. The icons belong to `icons` and stay.
    app_initials: Vec<u32>,
    /// Rebuilt only when the app list changes; rasterising twenty labels a frame would cost
    /// more than everything else here put together.
    labels_built_for: usize,
    /// The first bubble `app_labels` and `app_glyphs` are for: they hold the page on show and
    /// no more.
    apps_page_start: usize,
    /// When some of the launcher's bubbles were built with an initial standing in for an icon
    /// still loading, how many icons had arrived at the time. The glyphs are rebuilt once more
    /// have.
    glyphs_waiting_since: Option<u64>,

    /// Every icon asked for this session, for the launcher and the title bars both.
    ///
    /// Kept for the session rather than rebuilt with the launcher's level: there are as many as
    /// there are applications, and loading one again because a group was left and re-entered
    /// was the whole cost of entering it.
    icons: std::collections::HashMap<crate::icon::Wanted, Icon>,
    icon_loader: crate::icon::Loader,
    /// How many icons have arrived, for `glyphs_waiting_since`.
    icons_received: u64,

    /// Rasterised window titles, keyed by the text itself.
    ///
    /// Keyed on the string rather than on a window handle because titles change while a window
    /// lives (a browser tab, a file being edited) and two windows often share one. Bounded
    /// below so a client that rewrites its title every frame cannot grow this without limit.
    titles: std::collections::HashMap<String, Texture>,
    /// Textures the cache let go of at its last emptying, deleted at the next one: ones made
    /// earlier in the same frame are still to be drawn when the cache is emptied in the middle of it.
    titles_let_go: Vec<u32>,

    /// One key drawn on its own and raised, for standing it off the face under the pointer.
    ///
    /// Separate from the baked face because hover changes as fast as the pointer moves, and
    /// rebuilding a 1792-pixel face with sixty labels on it every time the ray crosses a key
    /// would be a visible hitch for something that has to feel immediate. Keyed by
    /// [`crate::keyboard_face::cap_id`], so the whole board costs at most a few dozen small
    /// textures and shift's alternates are simply more of them. The emoji's pages are not a few
    /// dozen (nearly two thousand, two lifts each), so caps of keys no longer on the face are let
    /// go of when the emoji on show change, and whenever the map passes [`KEY_CAPS_KEPT`].
    key_caps: std::collections::HashMap<String, Texture>,
    /// The keyboard's `emoji_stamp` when `key_caps` was last pruned to the keys on the face.
    key_caps_stamp: u32,
    /// The keyboard face, rebuilt when anything drawn on it changes.
    keys: Option<Texture>,
    /// What the face was drawn for, as `(shift, ctrl, alt, click)`. A modifier that is on and
    /// drawn as off types the wrong character and reads as a broken keymap; a sound toggle
    /// drawn the wrong way round reads as a control that does not work.
    keys_latches: (bool, bool, bool, bool, spatiand_shell::keyboard::Dictating, u32),
    keys_built: bool,

    /// The status bar, rebuilt when its text changes.
    status: Option<StatusBar>,
    status_text: String,
    /// Whether the bar is drawn warm: the battery is low and going down.
    status_low: bool,
    /// The volume as it was last shown, kept to be drawn while it is on show.
    volume: Option<VolumePill>,
    /// How much of the volume indicator is there this frame; 0 when it is not shown.
    volume_alpha: f32,
    /// A notification, shown under the status bar: its texture and its size in degrees.
    notice: Option<(Texture, f32, f32)>,
    notice_text: String,

    /// The open menu, rasterised a piece at a time.
    ///
    /// A piece at a time rather than as one image, because the pieces have different lives.
    /// The rows change when the *list* changes, which is rarely; the selection changes
    /// constantly and is drawn as a shape, so it costs nothing; the explanation changes with
    /// the cursor and is one small upload. Rendering the menu as a single block of text tied
    /// all three together, so moving one row down re-rasterised and re-uploaded the lot.
    menu: Option<MenuTextures>,
    /// What was last rasterised, to tell a changed list from a moved cursor.
    menu_model: crate::menu::MenuModel,
    /// Where the list is scrolled to. Carried between frames so walking the rows moves the
    /// list as little as possible — see [`spatiand_render::panel::Layout::new`].
    menu_first: usize,
    menu_layout: Option<spatiand_render::panel::Layout>,

    /// Where the open menu is pinned: yaw, and pitch above the horizon, both in radians.
    ///
    /// Menus are *body-locked*: placed in front of you when they open, then left in the world
    /// so you can look around them. Head-locking a list you are trying to read makes it
    /// impossible to look at anything else; world-locking it from a fixed origin means opening
    /// it while facing away puts it behind you.
    ///
    /// Pitch as well as yaw, and that was learned lying down. With yaw alone every menu opened
    /// on the horizon, which is in front of you sitting up and out of sight lying on your back
    /// looking at the ceiling -- press the STEAM button and nothing appears, because it is
    /// down past your feet. A menu is asked for where you are looking, so it opens there.
    ///
    /// Kept in [`MenuAnchor`], which also knows which menu it was pinned for and lets go of it
    /// when no menu is open any more ([`MenuAnchor::follow`]).
    anchor: MenuAnchor,

    /// The controller picture beside the layout editor, and the labels it was drawn with.
    diagram: Option<Texture>,
    diagram_key: String,
    diagram_shown: bool,

    /// An open radial menu: one texture per item, and which item the thumb is on.
    radial_labels: Vec<Texture>,
    radial_key: String,
    radial_selected: Option<usize>,
    radial_shown: bool,
    /// A smaller card, to leave room above it for the controller picture.
    compact_card: bool,
}

/// How long bubbles take to arrive, and to leave.
///
/// Short. This is a menu someone opens dozens of times a session, and anything that reads as
/// "an animation" rather than as "the thing appearing" becomes an obstacle by the tenth time.
const APPEAR_SECONDS: f32 = 0.28;
const DISMISS_SECONDS: f32 = 0.16;

/// Where the open menu is pinned in the room, which menu that was for, and since when.
///
/// **A menu opens where the buddy is looking, every time, and then stays there** while the
/// head looks round it (see [`Scene`]'s `anchor`). The direction is taken once, when a menu is
/// pinned that was not pinned already -- so that going from a card to its own list and back
/// leaves the card where it is -- and it is let go of when the menu closes.
///
/// "When the menu closes" used to be only when the shell said so: `ShellEvent::ModeChanged` to
/// the world. But the shell goes back to the world without that word whenever a menu closes by
/// being *used* -- an application started from the launcher, a row of the settings chosen, a
/// window picked from the list, an environment chosen -- since it hands out one event and that
/// one is what was chosen. The anchor was then kept for that menu, and the next time the same
/// menu was opened it was "pinned already": it came up where it had been the last time, however
/// far the head had turned since, and without its arrival. Opened with the head elsewhere it was
/// simply not in the glasses (the owner on the Mac, 2026-12-03: "Sometimes it's not just shown
/// in my glass. Maybe it's shown somewhere in the room"). So the anchor is also shown the
/// shell's mode once a frame ([`MenuAnchor::follow`]) and lets go by itself.
#[derive(Debug, Clone)]
pub struct MenuAnchor {
    /// Yaw, and pitch above the horizon, in radians.
    yaw: f32,
    pitch: f32,
    held_for: Option<Mode>,
    /// When the current menu opened, for the arrival animation.
    since: std::time::Instant,
    /// A menu that has just closed, still playing its exit. Kept so the launcher can be drawn
    /// for a moment after the shell has already moved on -- without it, closing is a hard cut,
    /// which in a 3D space reads as a glitch rather than as a dismissal.
    closing: Option<(Mode, std::time::Instant)>,
    /// How far the launcher's bubbles are raised above where the menu is pinned, in radians:
    /// nothing, but with the on-screen keyboard up (`MenuAnchor::keys`).
    lift: f32,
    /// How far a card is raised above where the menu is pinned, in radians: nothing, but for
    /// the launcher's "Nothing here is called that" with the on-screen keyboard up, which
    /// would lie over the keyboard's top rows -- Backspace among them, the way out of it.
    card_lift: f32,
}

/// With the on-screen keyboard up, how far above where the launcher is pinned its lowest row of
/// bubbles is, in degrees: that row and the keyboard under it are then about the middle of what
/// the buddy was looking at as the launcher opened.
const LAUNCHER_ROW_OVER_KEYS_DEG: f32 = 5.0;
/// And its card, when nothing is called what was typed: clear of the keyboard's top edge.
const LAUNCHER_CARD_OVER_KEYS_DEG: f32 = 4.5;

impl MenuAnchor {
    pub fn new() -> Self {
        Self { yaw: 0.0, pitch: 0.0, held_for: None, since: std::time::Instant::now(), closing: None, lift: 0.0, card_lift: 0.0 }
    }

    /// The launcher with the on-screen keyboard up (`keys`) has **its lowest row in one place,
    /// just over the keyboard**, and its other rows above that one -- where without the keyboard
    /// its rows are about the middle. The keyboard is put under the launcher then
    /// (`Scene::keyboard_under_launcher`) and has to stay where it is while it is typed on,
    /// though every letter typed changes how many rows there are: so it is the rows that move,
    /// and what is left of them as the list narrows comes down to the keys, where the buddy is
    /// looking. Told once a frame (`Scene::sync_apps`).
    pub fn keys(&mut self, shell: &Shell, keys: bool) {
        use spatiand_shell::launcher::{COLUMNS, ROW_SPACING_DEG};
        let launcher = shell.launcher();
        self.card_lift = if keys && shell.mode() == Mode::Launcher && launcher.is_empty() { LAUNCHER_CARD_OVER_KEYS_DEG.to_radians() } else { 0.0 };
        self.lift = if keys && shell.mode() == Mode::Launcher && !launcher.is_empty() {
            let rows = launcher.visible().len().div_ceil(COLUMNS).max(1);
            ((rows as f32 - 1.0) * 0.5 * ROW_SPACING_DEG + LAUNCHER_ROW_OVER_KEYS_DEG).to_radians()
        } else if self.held_for.is_some() {
            0.0
        } else {
            // Closing: the bubbles leave from where they were.
            self.lift
        };
    }

    /// The frame the launcher's bubbles are laid out in: the menu's, raised by [`Self::keys`].
    fn grid_quat(&self) -> Quat {
        self.pinned() * Quat::from_rotation_y(-self.lift)
    }

    /// Where the menu is pinned, as a frame: turned to its yaw, then tipped up to its pitch.
    fn pinned(&self) -> Quat {
        Quat::from_rotation_z(self.yaw) * Quat::from_rotation_y(-self.pitch)
    }

    /// Pin `mode`'s menu to where `head` is facing, unless it is pinned already.
    pub fn pin(&mut self, mode: Mode, head: glam::DQuat) {
        let (yaw, pitch) = crate::window::facing(head);
        self.pin_at(mode, yaw, pitch);
    }

    /// Pin `mode`'s menu to a direction in the room, unless it is pinned already.
    pub fn pin_at(&mut self, mode: Mode, yaw: f64, pitch: f64) {
        if self.held_for != Some(mode) {
            (self.yaw, self.pitch) = (yaw as f32, pitch as f32);
            self.held_for = Some(mode);
            self.since = std::time::Instant::now();
            self.closing = None;
        }
    }

    /// The menu has closed: nothing is pinned, and what was plays its exit.
    pub fn forget(&mut self) {
        if let Some(mode) = self.held_for.take() {
            self.closing = Some((mode, std::time::Instant::now()));
        }
    }

    /// The shell is in `mode` now. With no menu open, nothing stays pinned -- whichever way the
    /// menu closed, said or not.
    pub fn follow(&mut self, mode: Mode) {
        if mode == Mode::World && self.held_for.is_some() {
            log::debug!("the {:?} menu closed without a word: its place is let go of", self.held_for);
            self.forget();
        }
    }

    /// Which menu is pinned, if one is.
    pub fn held_for(&self) -> Option<Mode> {
        self.held_for
    }

    /// Where it is pinned: yaw, and pitch above the horizon, in radians.
    pub fn direction(&self) -> (f32, f32) {
        (self.yaw, self.pitch)
    }

    /// The menu's frame: turned to the anchor's yaw, then tipped up to its pitch. See
    /// `Scene::anchor_quat`.
    fn quat(&self) -> Quat {
        self.pinned() * Quat::from_rotation_y(-self.card_lift)
    }

    /// Where the eyes are when facing the anchor. See `Scene::menu_origin`.
    fn origin(&self) -> Vec3 {
        let cfg = spatiand_render::StereoConfig::default();
        self.pinned() * Vec3::new(cfg.neck_forward_m as f32, 0.0, cfg.neck_up_m as f32)
    }

    /// A bubble of the launcher as a ray meets it: the square its disc is drawn in, where it
    /// settles once arrived.
    fn bubble_disc(&self, placement: &spatiand_shell::launcher::BubblePlacement) -> Quad {
        let orientation = self.grid_quat() * Quat::from_rotation_z(placement.yaw) * Quat::from_rotation_y(-placement.pitch);
        let centre = self.origin() + orientation * Vec3::X * placement.radius;
        let size = (BUBBLE_DIAMETER_M * placement.scale) as f64;
        Quad { centre: centre.as_dvec3(), orientation: orientation.as_dquat(), width: size, height: size, bend: None }
    }

    /// The launcher's bubble a ray is on, and where, pinned here.
    fn bubble_at(&self, shell: &Shell, ray: &Ray) -> Option<(usize, Hit)> {
        shell
            .launcher()
            .placements()
            .into_iter()
            .filter_map(|(index, placement)| {
                let hit = spatiand_render::intersect_quad(ray, &self.bubble_disc(&placement))?;
                // A bubble is round; the corners of its square are sky.
                let (du, dv) = (hit.u - 0.5, hit.v - 0.5);
                (du * du + dv * dv <= 0.25).then_some((index, hit))
            })
            .min_by(|(_, a), (_, b)| a.distance.total_cmp(&b.distance))
    }
}

impl Default for MenuAnchor {
    fn default() -> Self {
        Self::new()
    }
}
/// Delay between one bubble arriving and the next, seconds.
///
/// The stagger is what makes it read as a group of objects rather than one fading rectangle.
/// Small enough that the whole grid is still settled well inside half a second.
const STAGGER_SECONDS: f32 = 0.022;

impl Scene {
    pub fn new(
        renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
        sky_image: &spatiand_render::Sky,
    ) -> Result<Self, String> {
        let quads = QuadPipeline::new(renderer)?;
        // Not drawing the assistant is no reason not to draw the room.
        let avatar = match renderer.with_context(|gl| unsafe { crate::avatar::Avatar::new(gl) }) {
            Ok(Ok(a)) => Some(a),
            Ok(Err(e)) => {
                log::warn!("avatar: the assistant's figure cannot be drawn here: {e}");
                None
            }
            Err(e) => {
                log::warn!("avatar: no GL context for the assistant's figure: {e}");
                None
            }
        };
        let sky_pipeline = SkyPipeline::new(renderer, &quads)?;
        let projection_pipeline = ProjectionPipeline::new(renderer, &quads)?;
        let bubbles = BubblePipeline::new(renderer, &quads)?;
        let rounded = RoundedPipeline::new(renderer, &quads)?;

        let mark_ring = renderer
            .with_context(|gl| unsafe {
                let r = mark_ring_image(128);
                upload_raw(gl, 128, 128, &r, false)
            })
            .map_err(|e| format!("no GL context for the mark: {e}"))?;
        let link_glyph = renderer
            .with_context(|gl| unsafe {
                let g = link_glyph_image(64);
                upload_raw(gl, 64, 64, &g, false)
            })
            .map_err(|e| format!("no GL context for the window menu's glyphs: {e}"))?;
        let (
            sky,
            white,
            reticle,
            reticle_left,
            resize_cursor,
            close_glyph,
            hide_glyph,
            pin_glyph,
            camera_glyph,
            record_glyph,
            screen_glyph,
            speaker_glyph,
            speaker_off_glyph,
            glass,
            glass_pinned,
        ) = renderer
            .with_context(|gl| unsafe {
                (
                    // Wrapping horizontally: an equirectangular image joins itself, and
                    // clamping leaves a seam straight down the world behind you.
                    upload_raw(gl, sky_image.width, sky_image.height, &sky_image.rgba, true),
                    crate::gl::white_texture(gl),
                    {
                        let r = reticle_image(64);
                        upload_raw(gl, 64, 64, &r, false)
                    },
                    {
                        let r = reticle_image_left(64);
                        upload_raw(gl, 64, 64, &r, false)
                    },
                    {
                        let r = resize_cursor_image(64);
                        upload_raw(gl, 64, 64, &r, false)
                    },
                    {
                        let c = close_glyph_image(64);
                        upload_raw(gl, 64, 64, &c, false)
                    },
                    {
                        let h = hide_glyph_image(64);
                        upload_raw(gl, 64, 64, &h, false)
                    },
                    {
                        let g = pin_glyph_image(64);
                        upload_raw(gl, 64, 64, &g, false)
                    },
                    {
                        let g = camera_glyph_image(64);
                        upload_raw(gl, 64, 64, &g, false)
                    },
                    {
                        let g = record_glyph_image(64);
                        upload_raw(gl, 64, 64, &g, false)
                    },
                    {
                        let g = screen_glyph_image(64);
                        upload_raw(gl, 64, 64, &g, false)
                    },
                    {
                        let g = speaker_glyph_image(64, false);
                        upload_raw(gl, 64, 64, &g, false)
                    },
                    {
                        let g = speaker_glyph_image(64, true);
                        upload_raw(gl, 64, 64, &g, false)
                    },
                    {
                        // Wide and short: it is stretched across frames of every proportion,
                        // and the corner radius is what has to survive that, not the pixels.
                        let g = glass_panel_image(256, 96, 14.0);
                        upload_raw(gl, 256, 96, &g, false)
                    },
                    {
                        // A pinned window's border is a hairline, and a corner rounder than the
                        // border is thick leaves the picture's square corner outside the glass.
                        let g = glass_panel_image(256, 96, 4.0);
                        upload_raw(gl, 256, 96, &g, false)
                    },
                )
            })
            .map_err(|e| format!("no GL context: {e}"))?;

        Ok(Self {
            avatar,
            quads,
            rounded,
            sky_pipeline,
            projection_pipeline,
            bubbles,
            sky,
            sky_source: sky_image.source,
            sky_override: None,
            projection: None,
            pointer_shape: None,
            white,
            reticle,
            reticle_left,
            resize_cursor,
            close_glyph,
            hide_glyph,
            pin_glyph,
            camera_glyph,
            record_glyph,
            screen_glyph,
            link_glyph,
            mark_ring,
            mark: None,
            window_labels: Vec::new(),
            window_menu: None,
            speaker_glyph,
            speaker_off_glyph,
            glass,
            glass_pinned,
            app_labels: Vec::new(),
            launcher_caption: None,
            launcher_caption_text: String::new(),
            app_glyphs: Vec::new(),
            app_initials: Vec::new(),
            labels_built_for: usize::MAX,
            apps_page_start: 0,
            glyphs_waiting_since: None,
            icons: std::collections::HashMap::new(),
            icon_loader: crate::icon::Loader::start(),
            icons_received: 0,
            titles: std::collections::HashMap::new(),
            titles_let_go: Vec::new(),
            key_caps: std::collections::HashMap::new(),
            key_caps_stamp: 0,
            keys: None,
            keys_latches: (false, false, false, false, spatiand_shell::keyboard::Dictating::Off, 0),
            keys_built: false,
            status: None,
            status_text: String::new(),
            status_low: false,
            volume: None,
            volume_alpha: 0.0,
            notice: None,
            notice_text: String::new(),
            menu: None,
            menu_model: Default::default(),
            menu_first: 0,
            menu_layout: None,
            anchor: MenuAnchor::new(),
            diagram: None,
            diagram_key: String::new(),
            diagram_shown: false,
            radial_labels: Vec::new(),
            radial_key: String::new(),
            radial_selected: None,
            radial_shown: false,
            compact_card: false,
        })
    }

    /// Draw the card smaller, because something is sharing the view with it.
    ///
    /// The layout editor is the case: its controller picture hangs above the card, and at the
    /// card's usual size the pair is taller than the glasses' field, so the picture is only
    /// visible by looking up at it.
    pub fn set_compact_card(&mut self, compact: bool) {
        self.compact_card = compact;
    }

    /// How much of the horizontal field the card spans.
    fn card_fraction(&self) -> f64 {
        if self.compact_card {
            CARD_FOV_FRACTION * 0.78
        } else {
            CARD_FOV_FRACTION
        }
    }

    /// How far down to move the card so that it and the picture above it are centred on the
    /// view together. Zero when there is no picture.
    fn card_shift(&self, card_width: f32) -> f32 {
        let (Some(picture), true) = (self.diagram.as_ref(), self.diagram_shown) else {
            return 0.0;
        };
        let height = card_width / picture.aspect.max(0.01);
        (height + card_width * 0.03) * 0.5
    }

    /// How much of the vertical field it may grow to before it scrolls.
    fn height_fraction(&self) -> f64 {
        if self.compact_card {
            CARD_HEIGHT_FRACTION * 0.75
        } else {
            CARD_HEIGHT_FRACTION
        }
    }

    pub fn quads(&self) -> &QuadPipeline {
        &self.quads
    }

    /// Rounded rectangles and circles, from a distance field rather than a texture.
    /// The one-pixel white texture, for anything that wants a flat fill.
    pub fn white(&self) -> u32 {
        self.white
    }

    pub fn rounded(&self) -> &RoundedPipeline {
        &self.rounded
    }

    /// A 1x1 white texture, for drawing solid shapes.
    pub fn white_texture(&self) -> u32 {
        self.white
    }

    /// Replace the environment.
    ///
    /// This is the seam the media player will use: playing a 360 video is exactly "swap the
    /// sky texture every frame and put the projection back afterwards".
    ///
    /// # Safety
    /// Context must be current.
    pub unsafe fn set_sky(&mut self, gl: &ffi::Gles2, image: &spatiand_render::Sky) {
        gl.DeleteTextures(1, &self.sky);
        self.sky = upload_raw(gl, image.width, image.height, &image.rgba, true);
        self.sky_source = image.source;
    }

    /// Pin an opening menu to the direction the buddy is currently facing.
    ///
    /// `head` is the orientation the view is drawn from. See [`crate::window::facing`] for how
    /// a direction is read out of it, which is not the obvious way -- and which is shared with
    /// bringing a window to you, so a menu and a window asked for together land together.
    pub fn anchor_menu(&mut self, mode: Mode, head: glam::DQuat) {
        self.anchor.pin(mode, head);
    }

    /// Pin an opening menu to a direction in the room: a window's, for a menu that is that
    /// window's own.
    pub fn anchor_menu_at(&mut self, mode: Mode, yaw: f64, pitch: f64) {
        self.anchor.pin_at(mode, yaw, pitch);
    }

    /// Treat the open menu as having finished arriving.
    ///
    /// For the snapshot backend, whose one frame should show a menu the way a buddy sees it a
    /// moment after opening. It never did. Its arrival clock ran from whenever the scene
    /// happened to be built, which lands inside the 0.28 s the menu takes to arrive, so every
    /// snapshot caught the card still growing and the bubbles still small -- by an amount that
    /// depended on how long startup took. Measured: the same binary drawn at once and drawn
    /// after five seconds differed in 198 thousand of the HUD's pixels. That made comparing two
    /// builds meaningless, because the timing difference swamped anything real; with this, an
    /// unchanged menu compares identical, pixel for pixel.
    pub fn finish_arrival(&mut self) {
        let long_ago = std::time::Duration::from_secs(60);
        if let Some(then) = std::time::Instant::now().checked_sub(long_ago) {
            self.anchor.since = then;
        }
    }

    pub fn forget_anchor(&mut self) {
        self.anchor.forget();
    }

    /// Arrival progress for one bubble, 0..1, or the exit if the menu is closing.
    ///
    /// Eased with a smoothstep and overshoot-free: a bubble that springs past its size and
    /// settles back looks lively on a monitor and reads as wobbling in stereo, where the eyes
    /// are tracking its actual distance.
    fn appear_progress(&self, index: usize) -> f32 {
        let ease = |t: f32| {
            let t = t.clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        if let Some((_, since)) = self.anchor.closing {
            let t = since.elapsed().as_secs_f32() / DISMISS_SECONDS;
            // Leaving is not staggered. On the way out the buddy has already decided, and a
            // ripple just delays getting back to the world.
            return 1.0 - ease(t);
        }
        let elapsed = self.anchor.since.elapsed().as_secs_f32() - index as f32 * STAGGER_SECONDS;
        ease(elapsed / APPEAR_SECONDS)
    }

    /// True while a closing menu is still worth drawing.
    pub fn is_dismissing(&self) -> bool {
        self.anchor
            .closing
            .map(|(_, since)| since.elapsed().as_secs_f32() < DISMISS_SECONDS)
            .unwrap_or(false)
    }

    /// The menu still being drawn on the way out, if any.
    pub fn dismissing_mode(&self) -> Option<Mode> {
        self.is_dismissing().then(|| self.anchor.closing.map(|(m, _)| m))?
    }

    fn eye_rect(&self, side: EyeSide) -> (f32, f32, f32, f32) {
        // A client may say its halves are the other way round, which `SkySource` has no way
        // to express -- so the swap is applied by asking for the other eye, which is the same
        // thing and costs nothing.
        let swapped = self.sky_override.map(|o| o.swapped).unwrap_or(false);
        let asked = match (side, swapped) {
            (EyeSide::Left, false) | (EyeSide::Right, true) => SkyEye::Left,
            _ => SkyEye::Right,
        };
        let (u0, v0, u1, v1) = self.sky_now().2.eye_rect(asked);
        match self.sky_override {
            Some(SkyOverride { crop: [left, right, top, bottom], .. }) => {
                let (w, h) = (right - left, bottom - top);
                (left + w * u0, top + h * v0, left + w * u1, top + h * v1)
            }
            None => (u0, v0, u1, v1),
        }
    }

    /// The texture and description to wrap around the buddy this frame.
    ///
    /// An application that has taken the `equirect` layer replaces the environment for as
    /// long as it holds it — see `spatiand_xr_v1`. Read through one accessor rather than
    /// branched at each of the three draw sites, because a sky drawn from one source and
    /// sampled with another's projection is a picture that is subtly and inexplicably wrong.
    /// (The middle one is whether GL holds the texture only as an external image.)
    fn sky_now(&self) -> (u32, bool, SkySource) {
        match self.sky_override {
            Some(over) => (over.texture, over.external, over.source),
            None => (self.sky, false, self.sky_source),
        }
    }

    /// Hand the environment over to a client's surface for this frame, or take it back.
    ///
    /// Set every frame by the backend rather than remembered, so a client that stops posting
    /// frames, crashes, or has the layer taken away cannot leave the buddy inside a frozen
    /// image: the next frame simply does not set it.
    pub fn set_sky_override(&mut self, over: Option<SkyOverride>) {
        self.sky_override = over;
    }

    /// Hand the room to an application's own eye views for this frame, or take it back.
    ///
    /// Set every frame, for the same reason the sky override is: an application that crashes,
    /// stops drawing or gives the room up must not leave the buddy inside its last picture.
    pub fn set_projection(&mut self, projection: Option<ProjectionOverride>) {
        self.projection = projection;
    }

    /// Draw the pointer on this ray as the application it is on has it, or draw it as the room's own. Set every frame.
    pub fn set_pointer_shape(&mut self, shape: Option<Shape>) {
        self.pointer_shape = shape;
    }

    /// Draw the environment behind everything else.
    ///
    /// # Safety
    /// Context must be current, and the target framebuffer bound.
    pub unsafe fn draw_sky(&self, gl: &ffi::Gles2, eye: &Eye) {
        // Translation removed: the sky is at infinity, and letting the neck model's few
        // centimetres through makes the background slide as you turn, which reads as the whole
        // world being loose.
        let mut view = eye.view;
        view.w_axis = Vec4::new(0.0, 0.0, 0.0, 1.0);
        let inv = (eye.projection * view).inverse();
        if let Some(projection) = self.projection {
            // The camera the picture was drawn with: the head it was drawn for, when the
            // application said (`set_frame_pose`), and the head as it is now when it did not --
            // which fills the view with the picture exactly. The difference between the two is
            // the turn the head has made since, and showing the picture turned back by it is
            // what keeps the world where it is.
            let drawn_for = projection.frame.unwrap_or(eye.orientation);
            let to_frame = Mat3::from_quat(drawn_for.inverse().as_quat());
            let i = usize::from(eye.side != EyeSide::Left);
            let fov = projection.fov[i];
            self.projection_pipeline.draw(
                gl,
                projection.texture,
                projection.external,
                &inv,
                &to_frame,
                [fov[0].tan(), fov[1].tan(), fov[3].tan(), fov[2].tan()],
                projection.rects[i],
            );
            return;
        }
        let (texture, external, source) = self.sky_now();
        self.sky_pipeline.draw(
            gl,
            texture,
            external,
            &inv,
            self.eye_rect(eye.side),
            source.yaw_offset_radians(),
            source.projection == SkyProjection::Equirect180,
            1.0,
        );
    }

    /// Rebuild the per-app textures if the app list has changed, or an icon it was waiting for
    /// has arrived.
    pub fn sync_apps(
        &mut self,
        renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
        text: &mut TextRenderer,
        shell: &Shell,
        keys: bool,
        px_per_degree: f32,
    ) -> Result<(), String> {
        self.receive_icons(renderer);
        // Once a frame, in every room loop, with the shell as it now is: the one place that
        // cannot miss a menu that closed without a word (`MenuAnchor::follow`).
        self.anchor.follow(shell.mode());
        // A window's own menu: which window, its rows and the cursor, kept while it leaves; and
        // its words, made once.
        if shell.mode() == Mode::WindowMenu {
            let menu = shell.window_menu();
            self.window_menu = Some((menu.window(), menu.rows().to_vec(), menu.cursor()));
            if self.window_labels.is_empty() {
                let images: Vec<(&'static str, TextImage)> = WINDOW_MENU_WORDS
                    .iter()
                    .map(|&words| (words, text.render(words, 44.0, 4096, [255u8; 4])))
                    .collect();
                self.window_labels = renderer
                    .with_context(|gl| unsafe {
                        images
                            .iter()
                            .map(|(words, image)| (*words, Texture { id: upload_rgba(gl, image), aspect: image.width as f32 / image.height.max(1) as f32 }))
                            .collect()
                    })
                    .map_err(|e| format!("no GL context: {e}"))?;
            }
        } else if !self.is_dismissing() {
            self.window_menu = None;
        }
        // And with whether the on-screen keyboard is up (`keys`): the launcher's rows are then
        // over it (`MenuAnchor::keys`).
        self.anchor.keys(shell, keys);
        // Whatever the launcher is currently showing: groups at the top level, applications
        // inside one. Both are bubbles with a name and an icon, so the rest is identical.
        let launcher = shell.launcher();
        // The line above them: what has been typed, or else whose applications these are.
        let caption = match (launcher.query(), launcher.heading()) {
            (typed, _) if !typed.is_empty() => format!("Search: {typed}"),
            (_, Some(heading)) => heading,
            _ => String::new(),
        };
        if caption != self.launcher_caption_text {
            let image = (!caption.is_empty())
                .then(|| text.render(&caption, px_per_degree * 0.95, 1024, [232, 238, 255, 255]));
            let old = self.launcher_caption.take();
            self.launcher_caption = renderer
                .with_context(|gl| unsafe {
                    if let Some(old) = old {
                        gl.DeleteTextures(1, &old.id);
                    }
                    image.as_ref().map(|image| Texture {
                        id: upload_rgba(gl, image),
                        aspect: image.width as f32 / image.height.max(1) as f32,
                    })
                })
                .map_err(|e| format!("no GL context: {e}"))?;
            self.launcher_caption_text = caption;
        }
        // **Only the page on show.** Every bubble's label used to be made here, and made again
        // each time an icon arrived -- unnoticed with the forty applications of a Deck, and two
        // frames a second for as long as the icons of a Mac's two hundred were coming in.
        let page = launcher.visible();
        let page_start = page.start;
        let entries: Vec<(String, Option<String>)> =
            launcher.bubbles().into_iter().skip(page.start).take(page.len()).collect();
        // What is shown, not how many: a computer's tab and a group of the same size would
        // otherwise reuse each other's labels, and a computer going offline changes a label
        // without changing the count.
        let fingerprint = {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            std::mem::discriminant(launcher.level()).hash(&mut hasher);
            page_start.hash(&mut hasher);
            entries.hash(&mut hasher);
            hasher.finish() as usize
        };
        let relabel = fingerprint != self.labels_built_for;
        let icons_came = self
            .glyphs_waiting_since
            .is_some_and(|then| then != self.icons_received);
        if !relabel && !icons_came {
            return Ok(());
        }

        let labels: Vec<TextImage> = if relabel {
            entries
                .iter()
                // (As wide as goes under a bubble without lying over the next one's.)
                .map(|(name, _)| text.render_line(name, px_per_degree * 0.75, 640, [232, 238, 255, 255]))
                .collect()
        } else {
            Vec::new()
        };
        // The icon inside the glass: the system's own, so an app looks the same here as it
        // does on the desktop. Falling back to the initial rather than to a blank or a
        // question mark — plenty of entries name an icon that is not installed, and a letter
        // is at least identifiable. The initial also stands in while an icon is loading, which
        // after the first second of a session is almost never.
        let mut resolved = 0usize;
        let mut waiting = false;
        let mut glyphs: Vec<Result<Texture, TextImage>> = Vec::with_capacity(entries.len());
        for (name, icon) in &entries {
            let state = match icon {
                Some(icon) => self.icon(crate::icon::Wanted::Named(icon.clone()), ICON_TEXTURE_PX),
                None => Icon::Missing,
            };
            if let Icon::Ready(texture) = state {
                resolved += 1;
                glyphs.push(Ok(texture));
                continue;
            }
            waiting |= matches!(state, Icon::Loading);
            let initial = name
                .chars()
                .next()
                .unwrap_or('?')
                .to_uppercase()
                .to_string();
            glyphs.push(Err(text.render(&initial, px_per_degree * 4.0, 256, [255, 255, 255, 235])));
        }
        if relabel {
            // Everything else the launcher can show, queued behind what is on screen, so that
            // a group opened later finds its icons already there instead of starting on them.
            let everything = [
                spatiand_shell::launcher::LOCAL_ICON.to_string(),
                spatiand_shell::launcher::HOST_ICON.to_string(),
            ]
            .into_iter()
            .chain(launcher.own_icon().map(str::to_string))
            .chain(launcher.own().iter().filter_map(|a| a.icon.clone()))
            .chain(launcher.apps().iter().filter_map(|a| a.icon.clone()))
                .chain(launcher.hosts().iter().flat_map(|h| {
                    h.apps.iter().filter_map(|a| a.icon.clone()).collect::<Vec<_>>()
                }));
            for icon in everything {
                self.icon(crate::icon::Wanted::Named(icon), ICON_TEXTURE_PX);
            }
        }
        if !waiting {
            log::info!(
                "launcher icons: {resolved} of {} from the icon theme",
                entries.len()
            );
        }

        let old_labels: Vec<u32> = if relabel {
            self.app_labels.iter().map(|t| t.id).collect()
        } else {
            Vec::new()
        };
        let old_initials = std::mem::take(&mut self.app_initials);
        let (new_labels, new_glyphs, new_initials) = renderer
            .with_context(|gl| unsafe {
                // Only what this level owns. The icons are shared with every other level and
                // with the title bars, and deleting one here would blank it everywhere.
                for id in old_labels.iter().chain(&old_initials) {
                    gl.DeleteTextures(1, id);
                }
                let up = |image: &TextImage| Texture {
                    id: upload_rgba(gl, image),
                    aspect: image.width as f32 / image.height.max(1) as f32,
                };
                let labels: Vec<Texture> = labels.iter().map(up).collect();
                let mut initials = Vec::new();
                let glyphs: Vec<Texture> = glyphs
                    .iter()
                    .map(|glyph| match glyph {
                        Ok(icon) => *icon,
                        Err(initial) => {
                            let texture = up(initial);
                            initials.push(texture.id);
                            texture
                        }
                    })
                    .collect();
                (labels, glyphs, initials)
            })
            .map_err(|e| format!("no GL context: {e}"))?;

        if relabel {
            self.app_labels = new_labels;
        }
        self.app_glyphs = new_glyphs;
        self.app_initials = new_initials;
        self.labels_built_for = fingerprint;
        self.apps_page_start = page_start;
        self.glyphs_waiting_since = waiting.then_some(self.icons_received);
        Ok(())
    }

    /// Where an icon has got to, asking the loader for it the first time it is wanted.
    fn icon(&mut self, wanted: crate::icon::Wanted, size: u32) -> Icon {
        let loader = &mut self.icon_loader;
        *self.icons.entry(wanted).or_insert_with_key(|wanted| {
            loader.request(wanted.clone(), size);
            Icon::Loading
        })
    }

    /// Upload whatever icons the loader has finished since the last call.
    ///
    /// All of them at once. That is forty at the start of a session, which is the one time
    /// there are more than a couple, and each is a 256 KB texture.
    fn receive_icons(&mut self, renderer: &mut smithay::backend::renderer::gles::GlesRenderer) {
        let finished = self.icon_loader.finished();
        if finished.is_empty() {
            return;
        }
        let arrived = renderer.with_context(|gl| unsafe {
            finished
                .into_iter()
                .map(|(wanted, image)| {
                    let icon = match image {
                        Some(image) => Icon::Ready(Texture {
                            id: upload_rgba(gl, &image),
                            aspect: image.width as f32 / image.height.max(1) as f32,
                        }),
                        None => Icon::Missing,
                    };
                    (wanted, icon)
                })
                .collect::<Vec<_>>()
        });
        match arrived {
            Ok(arrived) => {
                self.icons_received += arrived.len() as u64;
                self.icons.extend(arrived);
            }
            Err(e) => log::warn!("could not upload icons: {e}"),
        }
    }

    /// Wait until every icon asked for so far has arrived, or `within` has passed.
    ///
    /// For something drawing a single frame that has to have them in it -- the snapshot
    /// backend. Nothing with a head to track should call this.
    pub fn wait_for_icons(
        &mut self,
        renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
        within: std::time::Duration,
    ) {
        let deadline = std::time::Instant::now() + within;
        while self.icons.values().any(|i| matches!(i, Icon::Loading)) {
            if std::time::Instant::now() >= deadline {
                log::warn!("gave up waiting for icons after {within:?}");
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
            self.receive_icons(renderer);
        }
    }

    /// A texture for a window's application icon, once it has loaded.
    ///
    /// Asked for on first sight and `None` until it arrives a frame or two later, so the title
    /// bar goes without one meanwhile. Finding it here instead stopped the frame for up to
    /// 40 ms the first time each application opened a window -- the lookup can read every
    /// desktop file on the machine, and then there is the SVG.
    ///
    /// Kept for the session and never evicted, unlike the title cache: there are as many as
    /// there are distinct applications ever opened, a number bounded by patience, where a
    /// clock in a title bar would add a title a second. Finding none is kept too, so a dialog
    /// or something started from a terminal is looked for once rather than once a frame.
    pub fn window_icon(
        &mut self,
        renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
        app_id: &str,
    ) -> Option<TitleTexture> {
        if app_id.is_empty() {
            return None;
        }
        self.receive_icons(renderer);
        match self.icon(crate::icon::Wanted::App(app_id.to_string()), WINDOW_ICON_PX) {
            Icon::Ready(t) => Some(TitleTexture {
                id: t.id,
                aspect: t.aspect,
            }),
            Icon::Loading | Icon::Missing => None,
        }
    }

    /// A texture for a window title, rasterising it on first sight.
    pub fn title_texture(
        &mut self,
        renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
        text: &mut TextRenderer,
        title: &str,
        px_per_degree: f32,
    ) -> Option<TitleTexture> {
        if title.is_empty() {
            return None;
        }
        if let Some(existing) = self.titles.get(title) {
            return Some(TitleTexture {
                id: existing.id,
                aspect: existing.aspect,
            });
        }
        // A title that rewrites itself constantly -- a clock, a progress percentage -- would
        // otherwise add a texture per frame. Dropping the cache is cheaper than tracking ages,
        // and the visible cost is one rebuild of each title still on screen.
        if self.titles.len() > 64 {
            let now: Vec<u32> = self.titles.values().map(|t| t.id).collect();
            let ids = std::mem::replace(&mut self.titles_let_go, now);
            let _ = renderer.with_context(|gl| unsafe {
                for id in ids {
                    gl.DeleteTextures(1, &id);
                }
            });
            self.titles.clear();
        }

        let image = text.render_line(title, px_per_degree * 0.8, 1024, [226, 234, 250, 255]);
        let aspect = image.width as f32 / image.height.max(1) as f32;
        let id = renderer
            .with_context(|gl| unsafe { upload_rgba(gl, &image) })
            .ok()?;
        self.titles
            .insert(title.to_string(), Texture { id, aspect });
        Some(TitleTexture { id, aspect })
    }

    /// Draw the assistant's figure for each eye into its own picture: before the eyes are drawn
    /// (see `crate::avatar`). It stands beside the assistant's own window among `windows` while
    /// that is on show, else in a corner of the view; `pinned` is the corner pinned windows keep
    /// to, and the figure keeps to the other side; `put` is where the buddy put each pal's
    /// (`Prefs::figure_places`).
    ///
    /// # Safety
    /// The GL context must be current.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn prepare_avatar(
        &self,
        gl: &ffi::Gles2,
        head: glam::DQuat,
        eyes: &[Eye],
        fov_deg: (f64, f64),
        pinned: spatiand_render::pip::Corner,
        windows: &[WindowQuad],
        put: &std::collections::BTreeMap<String, crate::avatar::place::Put>,
    ) {
        if let Some(a) = &self.avatar {
            a.prepare(gl, head, eyes, fov_deg, &crate::avatar::Around { windows, pinned, put });
        }
    }

    /// Whether a press along `ray` is on the assistant's figure: it is the figure's, before any
    /// window's, as it is drawn in front of them. The same on every platform: the backends ask
    /// this, then [`Self::avatar_press`], [`Self::avatar_drag`] and [`Self::avatar_let_go`], as
    /// for a window's title bar.
    pub fn avatar_hit(&self, ray: &spatiand_render::Ray) -> bool {
        self.avatar.as_ref().is_some_and(|a| a.hit(ray))
    }

    /// The figure pressed along `ray`: held, or (a double press) put back. What is to be kept of
    /// where the buddy put it, for `Prefs::put_figure`.
    pub fn avatar_press(&self, ray: &spatiand_render::Ray) -> Option<(String, crate::avatar::place::Put)> {
        self.avatar.as_ref().and_then(|a| a.press(ray))
    }

    /// The figure held, the pointer along `ray` now.
    pub fn avatar_drag(&self, ray: &spatiand_render::Ray) {
        if let Some(a) = &self.avatar {
            a.drag(ray);
        }
    }

    /// The figure let go of: where the buddy has put it, for `Prefs::put_figure`, if they moved it.
    pub fn avatar_let_go(&self) -> Option<(String, crate::avatar::place::Put)> {
        self.avatar.as_ref().and_then(|a| a.let_go())
    }

    /// The figure not held any more, wherever it is: the room's drag is something else's now.
    pub fn avatar_let_go_unplaced(&self) {
        if let Some(a) = &self.avatar {
            a.let_go_unplaced();
        }
    }

    /// The box the figure stands in, while it is shown: for a test to press on it.
    pub fn avatar_stand(&self) -> Option<crate::avatar::place::Stand> {
        self.avatar.as_ref().and_then(|a| a.stand())
    }

    /// The figure at once where it is going, for a test's single picture.
    pub fn avatar_arrive(&self) {
        if let Some(a) = &self.avatar {
            a.arrive();
        }
    }

    /// Wait for the assistant's figure to be read: for a test's single picture.
    pub fn settle_avatar(&self, timeout: std::time::Duration) {
        if let Some(a) = &self.avatar {
            a.settle_figure(timeout);
        }
    }

    /// Where the assistant's figure is, while it is shown.
    pub fn avatar_position(&self) -> Option<glam::DVec3> {
        self.avatar.as_ref().and_then(|a| a.position())
    }

    /// Lay the assistant's figure into this eye, after the windows.
    ///
    /// # Safety
    /// The GL context must be current.
    pub unsafe fn draw_avatar(&self, gl: &ffi::Gles2, eye: &Eye) {
        if let Some(a) = &self.avatar {
            a.draw(gl, eye);
        }
    }

    /// Rebuild the keyboard face if anything drawn on it changed.
    ///
    /// Rasterised at a fixed width rather than at the buddy's pixel density: the keyboard can
    /// be resized, and rebuilding the texture on every frame of a resize drag would rasterise
    /// sixty labels per frame for a difference nobody can see at a degree per key.
    pub fn sync_keyboard(
        &mut self,
        renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
        text: &mut TextRenderer,
        keyboard: &spatiand_shell::Keyboard,
        _px_per_degree: f32,
    ) -> Result<(), String> {
        // The sound toggle is drawn on the face too, so it belongs in what the cache is
        // keyed on. Left out, the speaker would keep the picture it had when the face was last
        // rebuilt and only change the next time a modifier happened to be pressed.
        let latches = (keyboard.shift, keyboard.ctrl, keyboard.alt, keyboard.click, keyboard.dictating, keyboard.emoji_stamp);
        if self.keys_built && self.keys_latches == latches {
            return Ok(());
        }
        self.keys_latches = latches;
        self.keys_built = true;
        if self.key_caps_stamp != keyboard.emoji_stamp {
            self.key_caps_stamp = keyboard.emoji_stamp;
            self.prune_key_caps(renderer, keyboard);
        }

        let image = crate::keyboard_face::face(text, keyboard, KEYBOARD_FACE_PX);
        let old = self.keys.take();
        self.keys = Some(
            renderer
                .with_context(|gl| unsafe {
                    if let Some(t) = old {
                        gl.DeleteTextures(1, &t.id);
                    }
                    Texture {
                        id: upload_rgba(gl, &image),
                        aspect: image.width as f32 / image.height.max(1) as f32,
                    }
                })
                .map_err(|e| format!("no GL context: {e}"))?,
        );
        Ok(())
    }

    /// Make sure a raised key's picture exists as a texture of its own.
    ///
    /// Called for whatever the pointers are over, before the frame is drawn — building a
    /// texture needs the renderer, and the draw closure holds the GL context.
    pub fn sync_key_cap(
        &mut self,
        renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
        text: &mut TextRenderer,
        keyboard: &spatiand_shell::keyboard::Keyboard,
        key: &spatiand_shell::keyboard::Key,
        lift: crate::keyboard_face::Lift,
    ) -> Result<(), String> {
        let id = crate::keyboard_face::cap_id(keyboard, key, lift);
        if self.key_caps.contains_key(&id) {
            return Ok(());
        }
        // Drawn well above the size it appears at: this is the one key being looked at
        // directly, and the face behind it only affords a hundred-odd pixels per cell.
        let image = crate::keyboard_face::cap(text, keyboard, key, KEY_CAP_PX, lift);
        if image.is_empty() {
            return Ok(());
        }
        if self.key_caps.len() >= KEY_CAPS_KEPT {
            self.prune_key_caps(renderer, keyboard);
        }
        let texture = renderer
            .with_context(|gl| unsafe {
                Texture {
                    id: upload_rgba(gl, &image),
                    aspect: image.width as f32 / image.height.max(1) as f32,
                }
            })
            .map_err(|e| format!("no GL context: {e}"))?;
        self.key_caps.insert(id, texture);
        Ok(())
    }

    /// Delete the raised caps of keys not on the keyboard's face as it is now: an emoji page
    /// turned away from, a label shift no longer shows. They are drawn again if they come back.
    fn prune_key_caps(&mut self, renderer: &mut smithay::backend::renderer::gles::GlesRenderer, keyboard: &spatiand_shell::keyboard::Keyboard) {
        let stale = stale_key_caps(self.key_caps.keys(), keyboard);
        if stale.is_empty() {
            return;
        }
        let ids: Vec<u32> = stale.iter().filter_map(|id| self.key_caps.remove(id)).map(|t| t.id).collect();
        log::debug!("let go of {} raised key caps, {} kept", ids.len(), self.key_caps.len());
        if let Err(e) = renderer.with_context(|gl| unsafe { gl.DeleteTextures(ids.len() as i32, ids.as_ptr()) }) {
            log::warn!("raised key caps could not be deleted: {e}");
        }
    }

    /// The keyboard's plate as something a ray can meet, where [`Self::keyboard_placement`] puts
    /// it under the focused one of `windows`: the same arithmetic the loops do for a press in
    /// the room, for the one place that asks before the room's pointer is aimed at all -- a
    /// pointer on an open launcher (`input_map::keyboard_takes_pointer`).
    pub fn keyboard_quad(&self, windows: &[WindowQuad], orientation: glam::DQuat, fov: (f64, f64), scale: f32) -> Quad {
        let focus = windows.iter().find(|w| w.focused);
        let (centre, facing, width, height) = self.keyboard_placement(
            focus.map(|w| &w.placement),
            focus.map(|w| w.pixels).unwrap_or((16, 9)),
            orientation,
            fov,
            scale,
        );
        Quad {
            centre: centre.as_dvec3(),
            orientation: facing.as_dquat(),
            width: width as f64,
            height: height as f64,
            bend: None,
        }
    }

    /// Where the keyboard sits in the world, as the **whole plate** — border included.
    ///
    /// Hung under whatever window has focus, at that window's own distance and facing, so it
    /// reads as belonging to the thing being typed into. Move the window and the keyboard goes
    /// with it; focus another and the keyboard is already there when you look. A keyboard fixed
    /// to the head instead stays put while the window it is feeding slides away, and you end up
    /// typing into one place while looking at another.
    ///
    /// With nothing focused there is no window to hang from, so it falls back to just under the
    /// eye line — which is also where it sits before the first application is opened.
    pub fn keyboard_placement(
        &self,
        focus: Option<&crate::window::Placement>,
        pixels: (u32, u32),
        orientation: glam::DQuat,
        fov: (f64, f64),
        scale: f32,
    ) -> (Vec3, Quat, f32, f32) {
        let outer_aspect = spatiand_shell::keyboard::outer_aspect() as f32;

        if self.anchor.held_for() == Some(Mode::Launcher) {
            return self.keyboard_under_launcher(outer_aspect, fov, scale);
        }

        // Nor under one pinned to the glass: that is in a corner of the view and moves with the
        // head, so under a bottom corner's the keyboard was out of the view wherever one looked.
        let Some(window) = focus.filter(|window| !window.pip) else {
            return self.floating_keyboard(outer_aspect, orientation, fov, scale);
        };

        // As wide as the window, within reason. A keyboard matched exactly to a narrow window
        // is unusable and one matched to a very wide one runs past the edges of the field, so
        // the window sets the intent and the field sets the limits.
        let (fit_width, _) = fit_to_fov(outer_aspect, fov.0, fov.1, window.radius as f32);
        let width = ((window.width as f32) * scale).clamp(fit_width * 0.55, fit_width);
        let height = width / outer_aspect;

        // Directly below the window's lower edge, with a gap. Both extents are angles about the
        // viewer rather than metres, because that is what "below" means on a sphere.
        let aspect = pixels.0 as f64 / pixels.1.max(1) as f64;
        let window_height = window.width / aspect.max(0.01);
        // The window's chrome hangs below its content by the frame's thickness.
        let below = window_height * (0.5 + crate::pointer::BORDER_FRACTION);
        let drop =
            (below / window.radius) + KEYBOARD_GAP as f64 + (height as f64 * 0.5 / window.radius);

        let placement = crate::window::Placement {
            yaw: window.yaw,
            // Clamped, now that a window may sit nearly overhead or underfoot: below a window
            // near the floor is past vertical, where the keyboard would face away.
            pitch: crate::window::clamp_pitch(window.pitch - drop),
            radius: window.radius,
            width: width as f64,
            ..Default::default()
        };
        let o = placement.orientation();
        let facing = Quat::from_xyzw(o.x as f32, o.y as f32, o.z as f32, o.w as f32);
        (placement.position().as_vec3(), facing, width, height)
    }

    /// The keyboard while the launcher is open: **at the bottom of the launcher**, under its
    /// bubbles, in the launcher's own frame and at its distance -- not under whichever window
    /// has focus, which may be anywhere. What is typed on it narrows the bubbles
    /// (`input_map::keyboard_takes_pointer`), and with the keyboard under a window low in the
    /// room the launcher sat above the view while its keys were pressed: the narrowing could not
    /// be seen without looking up (the owner, 2026-12-04: "when the virtual keyboard open, and
    /// the app menu called, put the keyboard at the bottom of the app menu container").
    ///
    /// In one place however many rows of bubbles there are, which changes with every letter:
    /// keys that moved as they were pressed could not be pressed. The rows are laid out up from
    /// it instead (`MenuAnchor::keys`). It goes back under its window when the launcher closes.
    fn keyboard_under_launcher(&self, aspect: f32, fov: (f64, f64), scale: f32) -> (Vec3, Quat, f32, f32) {
        let radius = spatiand_shell::launcher::ARC_RADIUS_M;
        let (fit, _) = fit_to_fov(aspect, fov.0, fov.1 * 0.5, radius);
        let width = (fit * scale).min(fit * spatiand_shell::keyboard::MAX_SCALE);
        let height = width / aspect;
        // Under the lowest row: its bubble at its largest (the one the cursor is on) and the
        // name under it, as `draw_launcher` hangs them.
        let under_bubble = (BUBBLE_DIAMETER_M * 0.5 * 1.18 + 0.022 + 0.022 * 0.75) / radius;
        let drop = under_bubble + KEYBOARD_GAP + height * 0.5 / radius - LAUNCHER_ROW_OVER_KEYS_DEG.to_radians();
        // Never past straight down, where it would face away: a launcher opened looking at the
        // floor keeps its keyboard just short of underfoot.
        let (_, pitch) = self.anchor.direction();
        let drop = drop.min((pitch + 80f32.to_radians()).max(0.0));
        // Positive about +Y pitches down in this frame (see `floating_keyboard`).
        let facing = self.anchor.pinned() * Quat::from_rotation_y(drop);
        let centre = self.menu_origin() + facing * Vec3::X * radius;
        (centre, facing, width, height)
    }

    /// The keyboard with no window to hang from: just under the eye line, body-locked.
    fn floating_keyboard(
        &self,
        aspect: f32,
        orientation: glam::DQuat,
        fov: (f64, f64),
        scale: f32,
    ) -> (Vec3, Quat, f32, f32) {
        let head = Quat::from_xyzw(
            orientation.x as f32,
            orientation.y as f32,
            orientation.z as f32,
            orientation.w as f32,
        );
        // Yaw follows the head; pitch is fixed downward so looking up does not drag it away.
        let (yaw, _, _) = head.to_euler(glam::EulerRot::ZYX);
        // Half the vertical field, so there is still room for something above it.
        let (fit, _) = fit_to_fov(aspect, fov.0, fov.1 * 0.5, KEYBOARD_DISTANCE);
        let width = (fit * scale).min(fit * spatiand_shell::keyboard::MAX_SCALE);
        let height = width / aspect;

        let half_height = (height / 2.0 / KEYBOARD_DISTANCE).atan();
        // An application that is the room fills the whole field with its own view and its own
        // menus, so just under the eye line is the middle of what it draws. Below the field
        // instead, the way a keyboard sits below a window: a glance down finds it.
        let below_room = if self.projection.is_some() {
            (fov.1.to_radians() * 0.5) as f32
        } else {
            0.0
        };
        let pitch = below_room + half_height + KEYBOARD_GAP;
        // POSITIVE rotation about +Y pitches DOWN in this frame, because +Y is left. Negating
        // it put the keyboard above the eye line, overlapping the status bar -- which looked
        // like a placement choice rather than a sign error.
        let facing = Quat::from_rotation_z(yaw) * Quat::from_rotation_y(pitch);
        let cfg = spatiand_render::StereoConfig::default();
        let centre = Quat::from_rotation_z(yaw)
            * Vec3::new(cfg.neck_forward_m as f32, 0.0, cfg.neck_up_m as f32)
            + facing * Vec3::X * KEYBOARD_DISTANCE;
        (centre, facing, width, height)
    }

    /// Draw the keyboard: a thin pane of glass with the face of keys on it.
    ///
    /// # Safety
    /// Context must be current.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn draw_keyboard(
        &self,
        gl: &ffi::Gles2,
        eye: &Eye,
        focus: Option<&crate::window::Placement>,
        pixels: (u32, u32),
        orientation: glam::DQuat,
        fov: (f64, f64),
        keyboard: &spatiand_shell::keyboard::Keyboard,
        border_hot: bool,
        hovered: &[&'static spatiand_shell::keyboard::Key],
        pressed: &[&'static spatiand_shell::keyboard::Key],
    ) {
        let Some(face) = self.keys else {
            return;
        };
        let (centre, facing, width, height) =
            self.keyboard_placement(focus, pixels, orientation, fov, keyboard.scale);

        // The plate is the border: the face sits inside it, and the margin left over is the
        // thing you grab to resize. Drawn with the same glass as a window's frame so the two
        // read as the same material, but far thinner -- see `keyboard::BORDER_FRACTION`.
        let tint = if border_hot {
            [0.72, 0.85, 1.0, 0.95]
        } else {
            [0.46, 0.56, 0.76, 0.85]
        };
        self.quads.draw(
            gl,
            self.glass,
            &(eye.view_projection() * self.panel_model(centre, facing, width, height)),
            tint,
            (0.0, 1.0),
        );

        let (fw, fh) = spatiand_shell::keyboard::face_fraction();
        let (face_w, face_h) = (width * fw as f32, height * fh as f32);
        let model = self.panel_model(centre, facing, face_w, face_h);
        self.quads.draw(
            gl,
            face.id,
            &(eye.view_projection() * model),
            [1.0, 1.0, 1.0, 1.0],
            (0.0, 1.0),
        );

        if hovered.is_empty() && pressed.is_empty() {
            return;
        }
        // The key under a pointer, lifted off the face; the key being pressed, driven into it.
        //
        // Moved *in the world*, along the face's own normal, rather than merely tinted: this is
        // a 3D keyboard, and the obvious way for a key to say "you are about to press me" is to
        // stand proud of the ones around it, and for a pressed one to go under. A flat
        // highlight has to be read; a raised cap is seen.
        //
        // One quad each, carrying a picture of that key — the same cap in the same place, not a
        // slab laid over it. The picture is exactly its own cell plus the margin its shadow
        // needs, so nothing spills across the keys beside it, and everything outside the cap's
        // rounded outline is transparent.
        let normal = facing * Vec3::X;
        let grow = 1.0 + 2.0 * crate::keyboard_face::CAP_MARGIN;
        for (key, rect) in keyboard.layout() {
            // A press beats a hover, because the finger is on the key either way and what
            // matters at that moment is that it went down.
            let lift = if pressed.iter().any(|k| k.code == key.code) {
                crate::keyboard_face::Lift::Press
            } else if hovered.iter().any(|k| k.code == key.code) {
                crate::keyboard_face::Lift::Hover
            } else {
                continue;
            };
            let Some(cap) = self
                .key_caps
                .get(&crate::keyboard_face::cap_id(keyboard, key, lift))
            else {
                continue;
            };
            let (along, scale) = match lift {
                crate::keyboard_face::Lift::Hover => (HOVER_LIFT_M, HOVER_GROW),
                crate::keyboard_face::Lift::Press => (-PRESS_SINK_M, PRESS_SHRINK),
            };
            // The cell's middle, in the face's plane. `v` runs down and the world's z runs up.
            let offset = facing
                * Vec3::new(
                    0.0,
                    -((rect.u as f32 - 0.5) * face_w),
                    (0.5 - rect.v as f32) * face_h,
                );
            let at = centre + offset + normal * along;
            let cap_w = (rect.half_u * 2.0) as f32 * face_w * grow * scale;
            let cap_h = (rect.half_v * 2.0) as f32 * face_h * grow * scale;
            self.quads.draw(
                gl,
                cap.id,
                &(eye.view_projection() * self.panel_model(at, facing, cap_w, cap_h)),
                [1.0, 1.0, 1.0, 1.0],
                (0.0, 1.0),
            );
        }
    }

    /// Rebuild the status bar if its text changed.
    ///
    /// Called every frame, but the text only changes once a minute, or as something takes the
    /// microphone or gives it back, or the compass comes to hold the room or stops
    /// (`crate::status::with_marks`), so this is a string comparison almost always.
    ///
    /// `low` is whether the battery in it is low and going down (`crate::low_battery::is_low`):
    /// the bar is then drawn warm, in the colour of what went wrong, as well as marked in its
    /// text. That is the glass's only other colour: the compass had two of its own from 2026-12-26
    /// to 12-28 and is a mark in the line now.
    pub fn sync_status(
        &mut self,
        renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
        text: &mut TextRenderer,
        wanted: &str,
        low: bool,
        px_per_degree: f32,
    ) -> Result<(), String> {
        self.status_low = low;
        if wanted == self.status_text && self.status.is_some() {
            return Ok(());
        }
        self.status_text = wanted.to_string();
        let StatusImages { line, marks } = status_images(text, wanted, px_per_degree);
        let old = self.status.take();
        self.status = Some(
            renderer
                .with_context(|gl| unsafe {
                    if let Some(old) = old {
                        gl.DeleteTextures(1, &old.line.id);
                        if let Some((marks, _)) = old.marks {
                            gl.DeleteTextures(1, &marks.id);
                        }
                    }
                    let upload = |image: &spatiand_render::TextImage| Texture {
                        id: upload_rgba(gl, image),
                        aspect: image.width as f32 / image.height.max(1) as f32,
                    };
                    StatusBar {
                        line: upload(&line),
                        marks: marks.map(|(image, before)| (upload(&image), before as f32 / image.height.max(1) as f32)),
                    }
                })
                .map_err(|e| format!("no GL context: {e}"))?,
        );
        Ok(())
    }

    /// Draw the status bar in the upper right, locked to the head.
    ///
    /// Head-locked rather than body-locked: the whole point is that it is there whenever you
    /// glance for it, without having to remember which way you were facing when it appeared.
    ///
    /// # Safety
    /// Context must be current.
    pub unsafe fn draw_status(&self, gl: &ffi::Gles2, eye: &Eye, orientation: glam::DQuat) {
        let Some(bar) = self.status.as_ref() else {
            return;
        };
        // Sized by HEIGHT now, because the line is only the time and the battery: it cannot run
        // off the side the way a long one could, and a short line should be a short bar rather
        // than the same width of bigger letters. The letters are small on purpose -- it is
        // looked at, never pointed at.
        let distance = 1.5f32;
        let height_deg = 0.55f32;
        let height = 2.0 * distance * (height_deg / 2.0).to_radians().tan();
        let width = height * bar.line.aspect.max(0.01);
        let marks_width = bar.marks.as_ref().map_or(0.0, |(_, before)| height * before);
        let head = Quat::from_xyzw(
            orientation.x as f32,
            orientation.y as f32,
            orientation.z as f32,
            orientation.w as f32,
        );
        let (centre, plate_centre) = status_place(head, distance, width, marks_width);
        // Flat to the view, not turned to face the eye: turned, a thing in the corner of the
        // view is seen at a slant, and its line of text runs uphill.
        let direction = head;

        let (plate_w, plate_h) = (width + marks_width + height * 1.6, height * 1.8);
        self.draw_capsule(gl, eye, plate_centre, direction, plate_w, plate_h, status_glass(self.status_low), 1.0);
        let model = self.panel_model(centre, direction, width, height);
        // Warm when the battery is low: `look::trouble()`'s colour, which the text's own
        // near-white takes on.
        // Only a little: at this size the letters have to stay bright to be read at all.
        let ink = if self.status_low { [1.0, 0.86, 0.80, 1.0] } else { [1.0, 1.0, 1.0, 0.95] };
        self.quads.draw(gl, bar.line.id, &(eye.view_projection() * model), ink, (0.0, 1.0));
        if let Some((marks, _)) = &bar.marks {
            // From where the bar's text begins; the spaces after them are left clear.
            let wide = height * marks.aspect;
            let at = centre + direction * Vec3::NEG_Y * ((wide - width) / 2.0 - marks_width);
            let model = self.panel_model(at, direction, wide, height);
            self.quads.draw(gl, marks.id, &(eye.view_projection() * model), ink, (0.0, 1.0));
        }
    }

    /// A capsule of glass, behind something head-locked that is only looked at: the status bar
    /// and the volume. Without it the text is unreadable over a bright environment.
    ///
    /// Built up the way a glass bead is lit: a bright rim, a dark body, light caught along the
    /// top and a little thrown back up from the bottom. `glass` is its colours; `alpha` is how much of it is there, for one that fades.
    ///
    /// # Safety
    /// Context must be current.
    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_capsule(
        &self,
        gl: &ffi::Gles2,
        eye: &Eye,
        centre: Vec3,
        direction: Quat,
        plate_w: f32,
        plate_h: f32,
        glass: Glass,
        alpha: f32,
    ) {
        let px = 64.0 / plate_h;
        let up = direction * Vec3::Z;
        let (rim, body, inner) = glass;
        // (wider by, taller by, lifted by, tint) -- all in plate heights.
        let layers: [(f32, f32, f32, [f32; 4]); 5] = [
            (0.12, 1.12, 0.0, rim),
            (0.0, 1.0, 0.0, body),
            (-0.10, 0.86, -0.03, inner),
            (-0.30, 0.30, 0.27, [1.0, 1.0, 1.0, 0.10]),
            (-0.42, 0.14, -0.37, [0.55, 0.75, 1.0, 0.09]),
        ];
        for (wider, taller, lifted, tint) in layers {
            let (w, h) = (plate_w + plate_h * wider, plate_h * taller);
            let at = centre + up * (plate_h * lifted);
            self.rounded.draw(
                gl,
                &(eye.view_projection() * self.panel_model(at, direction, w, h)),
                [tint[0], tint[1], tint[2], tint[3] * alpha],
                (w * px, h * px),
                h * px * 0.5,
            );
        }
    }

    /// Rebuild the volume indicator for what is to be shown; `None` is not shown.
    ///
    /// Called every frame. Its two pieces of text -- the speaker and the number -- are
    /// rasterised only when the number or the mute changes, which is once a step of the
    /// volume; how much of it is there (its fading) costs nothing.
    pub fn sync_volume(
        &mut self,
        renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
        text: &mut TextRenderer,
        wanted: Option<crate::volume_shown::Shown>,
        px_per_degree: f32,
    ) -> Result<(), String> {
        let Some(wanted) = wanted else {
            self.volume_alpha = 0.0;
            return Ok(());
        };
        self.volume_alpha = wanted.alpha.clamp(0.0, 1.0);
        if self.volume.as_ref().is_some_and(|v| v.percent == wanted.percent && v.muted == wanted.muted) {
            return Ok(());
        }
        // The room's own drawn symbols, which the text renderer paints for these characters on
        // every platform (`spatiand_render::symbols`).
        let symbol = if wanted.muted {
            spatiand_render::symbols::Symbol::Silenced
        } else {
            spatiand_render::symbols::Symbol::Speaker
        };
        let em = px_per_degree * VOLUME_EM_DEG;
        let widest = (px_per_degree * 6.0) as u32;
        let ink = [232, 238, 255, 255];
        let symbol = text.render(&symbol.char().to_string(), em * 1.25, widest, ink);
        let number = text.render(&format!("{}%", wanted.percent), em, widest, ink);
        let old = self.volume.take();
        self.volume = Some(
            renderer
                .with_context(|gl| unsafe {
                    if let Some(old) = old {
                        gl.DeleteTextures(1, &old.symbol.id);
                        gl.DeleteTextures(1, &old.number.id);
                    }
                    let upload = |image: &spatiand_render::TextImage| {
                        (
                            Texture {
                                id: upload_rgba(gl, image),
                                aspect: image.width as f32 / image.height.max(1) as f32,
                            },
                            (image.width as f32 / px_per_degree, image.height as f32 / px_per_degree),
                        )
                    };
                    let (symbol, symbol_deg) = upload(&symbol);
                    let (number, number_deg) = upload(&number);
                    VolumePill { percent: wanted.percent, muted: wanted.muted, symbol, symbol_deg, number, number_deg }
                })
                .map_err(|e| format!("no GL context: {e}"))?,
        );
        Ok(())
    }

    /// Draw the volume indicator at the top of the view, in the middle, locked to the head: a
    /// speaker (crossed when muted), a bar and the percent, on the status bar's glass and on
    /// its line. Drawn only while [`Self::sync_volume`] was last given something to show.
    ///
    /// In the middle and not in the status bar's corner, because it answers something the
    /// buddy has just done and should be seen without being looked for; on the status bar's
    /// line, because that strip is the one the room keeps for what is head-locked -- a centred
    /// window ends under it, and the notice card hangs from the status bar's end of it, well
    /// to the right. Nothing points at it: it is not in the scene the pointer is cast into.
    ///
    /// # Safety
    /// Context must be current.
    pub unsafe fn draw_volume(&self, gl: &ffi::Gles2, eye: &Eye, orientation: glam::DQuat) {
        let (Some(pill), alpha) = (self.volume.as_ref(), self.volume_alpha) else {
            return;
        };
        if alpha <= 0.0 {
            return;
        }
        let distance = 1.5f32;
        // A length that is this many degrees across, seen from the head.
        let m = |deg: f32| 2.0 * distance * (deg / 2.0).to_radians().tan();
        // The status bar's height in the view (see `draw_status`).
        let pitch = 10.2f32.to_radians();
        let head = Quat::from_xyzw(
            orientation.x as f32,
            orientation.y as f32,
            orientation.z as f32,
            orientation.w as f32,
        );
        let toward = head * Quat::from_rotation_y(-pitch);
        let cfg = spatiand_render::StereoConfig::default();
        let centre = head * Vec3::new(cfg.neck_forward_m as f32, 0.0, cfg.neck_up_m as f32)
            + toward * Vec3::X * distance;
        // Flat to the view, as the status bar is.
        let direction = head;
        let right = direction * Vec3::NEG_Y;

        let content_deg = pill.symbol_deg.0 + VOLUME_GAP_DEG + VOLUME_BAR_DEG.0 + VOLUME_GAP_DEG + VOLUME_NUMBER_DEG;
        let tall_deg = pill.symbol_deg.1.max(pill.number_deg.1);
        let (plate_w, plate_h) = (m(content_deg) + m(tall_deg) * 1.1, m(tall_deg) * 1.45);
        self.draw_capsule(gl, eye, centre, direction, plate_w, plate_h, GLASS, alpha);

        // Left to right from the content's left edge, each placed by its middle.
        let left = -m(content_deg) / 2.0;
        let place = |from_left_deg: f32, wide_deg: f32| centre + right * (left + m(from_left_deg) + m(wide_deg) / 2.0);
        // Muted, the picture says so twice -- the crossed speaker, and a bar with no colour in
        // it -- while the level it will come back at stays readable.
        let text_tint = [1.0, 1.0, 1.0, if pill.muted { 0.60 } else { 0.97 } * alpha];

        let at = place(0.0, pill.symbol_deg.0);
        let model = self.panel_model(at, direction, m(pill.symbol_deg.0), m(pill.symbol_deg.1));
        self.quads.draw(gl, pill.symbol.id, &(eye.view_projection() * model), text_tint, (0.0, 1.0));

        let bar_from = pill.symbol_deg.0 + VOLUME_GAP_DEG;
        let (bar_w, bar_h) = (m(VOLUME_BAR_DEG.0), m(VOLUME_BAR_DEG.1));
        let px = 64.0 / bar_h;
        let track = [SEPARATOR[0], SEPARATOR[1], SEPARATOR[2], 0.18 * alpha];
        self.rounded.draw(
            gl,
            &(eye.view_projection() * self.panel_model(place(bar_from, VOLUME_BAR_DEG.0), direction, bar_w, bar_h)),
            track,
            (bar_w * px, bar_h * px),
            bar_h * px * 0.5,
        );
        if pill.percent > 0 {
            // Never narrower than it is tall: under that a rounded end is no shape at all, and
            // 1% should still be seen to be something.
            let filled_deg = (VOLUME_BAR_DEG.0 * pill.percent as f32 / 100.0).max(VOLUME_BAR_DEG.1);
            let filled = m(filled_deg);
            let fill = if pill.muted {
                [INK_HINT[0], INK_HINT[1], INK_HINT[2], 0.85 * alpha]
            } else {
                [ROW_MARK[0], ROW_MARK[1], ROW_MARK[2], alpha]
            };
            self.rounded.draw(
                gl,
                &(eye.view_projection() * self.panel_model(place(bar_from, filled_deg), direction, filled, bar_h)),
                fill,
                (filled * px, bar_h * px),
                bar_h * px * 0.5,
            );
        }

        // The number ends where the content ends, so that its last digit and the bar do not
        // move as it goes from 9% to 10% to 100%.
        let number_from = content_deg - pill.number_deg.0;
        let at = place(number_from, pill.number_deg.0);
        let model = self.panel_model(at, direction, m(pill.number_deg.0), m(pill.number_deg.1));
        self.quads.draw(gl, pill.number.id, &(eye.view_projection() * model), text_tint, (0.0, 1.0));
    }

    /// Rebuild the notification card if what it says changed. Nothing to say takes it away.
    ///
    /// Who it is from on the first line and what it says after, as the platform hands it over.
    pub fn sync_notice(
        &mut self,
        renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
        text: &mut TextRenderer,
        wanted: &str,
        px_per_degree: f32,
    ) -> Result<(), String> {
        if wanted == self.notice_text {
            return Ok(());
        }
        self.notice_text = wanted.to_string();
        let shortened = on_the_card(wanted);
        let image = (!shortened.is_empty())
            .then(|| text.render(&shortened, px_per_degree * 0.62, (px_per_degree * 12.0) as u32, [232, 238, 255, 255]));
        let old = self.notice.take();
        self.notice = renderer
            .with_context(|gl| unsafe {
                if let Some((t, _, _)) = old {
                    gl.DeleteTextures(1, &t.id);
                }
                image.as_ref().map(|image| {
                    let texture = Texture {
                        id: upload_rgba(gl, image),
                        aspect: image.width as f32 / image.height.max(1) as f32,
                    };
                    (texture, image.width as f32 / px_per_degree, image.height as f32 / px_per_degree)
                })
            })
            .map_err(|e| format!("no GL context: {e}"))?;
        Ok(())
    }

    /// Where the notification card is, for a head facing `orientation`: its centre, the way it
    /// faces, and its size in metres. `None` with nothing to show.
    fn notice_place(&self, orientation: glam::DQuat) -> Option<(Vec3, Quat, f32, f32)> {
        let (_, width_deg, height_deg) = self.notice?;
        let distance = 1.5f32;
        let width = 2.0 * distance * (width_deg / 2.0).to_radians().tan();
        let height = 2.0 * distance * (height_deg / 2.0).to_radians().tan();
        // Under the status bar, by the same right edge: the bar is centred ten degrees up and
        // about two tall with its plate.
        // Its right edge under the status capsule's own: that is the capsule's text edge
        // (eighteen degrees), and the half degree by which each one's glass runs past its text.
        let right_edge_deg = 18.5f32;
        let top_deg = 9.1f32;
        let yaw = -(right_edge_deg - 0.5 - width_deg / 2.0).to_radians();
        let pitch = (top_deg - 0.4 - height_deg / 2.0).to_radians();
        let head = Quat::from_xyzw(
            orientation.x as f32,
            orientation.y as f32,
            orientation.z as f32,
            orientation.w as f32,
        );
        let toward = head * (Quat::from_rotation_z(yaw) * Quat::from_rotation_y(-pitch));
        let cfg = spatiand_render::StereoConfig::default();
        let centre = head * Vec3::new(cfg.neck_forward_m as f32, 0.0, cfg.neck_up_m as f32)
            + toward * Vec3::X * distance;
        // Flat to the view, not turned to face the eye: turned, a thing in the corner of the
        // view is seen at a slant, and its line of text runs uphill.
        let direction = head;
        Some((centre, direction, width, height))
    }

    /// Draw the notification card, locked to the head under the status bar.
    ///
    /// # Safety
    /// Context must be current.
    pub unsafe fn draw_notice(&self, gl: &ffi::Gles2, eye: &Eye, orientation: glam::DQuat) {
        let (Some((texture, _, _)), Some((centre, direction, width, height))) =
            (self.notice, self.notice_place(orientation))
        else {
            return;
        };
        // The status bar's glass, as a card: a lit rim round a dark body, corners rounded.
        let pad = 0.012f32;
        let px = 2000.0f32;
        for (grow, tint) in [(0.004f32, [0.75, 0.85, 1.0, 0.22]), (0.0, [0.03, 0.05, 0.09, 0.78])] {
            let (w, h) = (width + (pad + grow) * 2.0, height + (pad + grow) * 2.0);
            self.rounded.draw(
                gl,
                &(eye.view_projection() * self.panel_model(centre, direction, w, h)),
                tint,
                (w * px, h * px),
                (0.016 + grow) * px,
            );
        }
        let model = self.panel_model(centre, direction, width, height);
        self.quads.draw(gl, texture.id, &(eye.view_projection() * model), [1.0, 1.0, 1.0, 0.97], (0.0, 1.0));
    }

    /// Whether a ray lands on the notification card: pressing it there is pressing the
    /// notification.
    pub fn notice_hit(&self, ray: &Ray, orientation: glam::DQuat) -> bool {
        let Some((centre, direction, width, height)) = self.notice_place(orientation) else {
            return false;
        };
        let quad = spatiand_render::Quad {
            centre: centre.as_dvec3(),
            orientation: direction.as_dquat(),
            width: width as f64 + 0.024,
            height: height as f64 + 0.024,
            bend: None,
        };
        spatiand_render::intersect_quad(ray, &quad).is_some()
    }

    /// Rebuild the controller picture if its labels changed. No labels hides it: the editor's
    /// deeper pages are about one control and have nothing to point at.
    pub fn sync_diagram(
        &mut self,
        renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
        text: &mut TextRenderer,
        callouts: &[(spatiand_mapper::editor::Callout, String)],
    ) -> Result<(), String> {
        self.diagram_shown = !callouts.is_empty();
        if callouts.is_empty() {
            return Ok(());
        }
        let key = format!("{callouts:?}");
        if key == self.diagram_key && self.diagram.is_some() {
            return Ok(());
        }
        self.diagram_key = key;
        let image = crate::diagram::render(text, callouts, 0.75);
        let old = self.diagram.take();
        self.diagram = Some(
            renderer
                .with_context(|gl| unsafe {
                    if let Some(t) = old {
                        gl.DeleteTextures(1, &t.id);
                    }
                    Texture {
                        id: upload_rgba(gl, &image),
                        aspect: image.width as f32 / image.height.max(1) as f32,
                    }
                })
                .map_err(|e| format!("no GL context: {e}"))?,
        );
        Ok(())
    }

    /// The picture, directly above the editor's card and in the same plane.
    ///
    /// Above rather than beside, which is where Steam puts its controller: a headset's field is
    /// far wider than it is tall in degrees *of card*, and a picture set beside a card this wide
    /// is off the side of the view. Stacked, the buddy reads the list and glances up.
    ///
    /// # Safety
    /// Context must be current.
    unsafe fn draw_diagram(&self, gl: &ffi::Gles2, eye: &Eye, fov: (f64, f64)) {
        use spatiand_render::panel;

        let (Some(picture), true) = (self.diagram.as_ref(), self.diagram_shown) else {
            return;
        };
        let Some(layout) = self.menu_layout.as_ref() else {
            return;
        };
        let appear = self.appear_progress(0).clamp(0.0, 1.0);
        if appear <= 0.001 {
            return;
        }
        let card_width =
            2.0 * MENU_DISTANCE * ((fov.0 * self.card_fraction() / 2.0).to_radians().tan() as f32);
        let width = card_width;
        let height = width / picture.aspect.max(0.01);
        let quat = self.anchor_quat();
        let up = quat * Vec3::Z;
        // Off the card's own top edge, which moves with the number of rows.
        let card_half = layout.height * (card_width / panel::WIDTH) * 0.5;
        let centre = self.menu_centre(MENU_DISTANCE)
            + up * (card_half + height * 0.5 + card_width * 0.03 - self.card_shift(card_width));
        let model = self.panel_model(centre, quat, width, height);
        self.quads.draw(
            gl,
            picture.id,
            &(eye.view_projection() * model),
            [1.0, 1.0, 1.0, appear],
            (0.0, 1.0),
        );
    }

    /// Rebuild a radial menu's labels if they changed.
    pub fn sync_radial(
        &mut self,
        renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
        text: &mut TextRenderer,
        radial: Option<&spatiand_mapper::RadialView>,
        px_per_degree: f32,
    ) -> Result<(), String> {
        let Some(view) = radial else {
            self.radial_shown = false;
            self.radial_selected = None;
            return Ok(());
        };
        self.radial_shown = true;
        self.radial_selected = view.selected;
        let key = view.labels.join("\u{1f}");
        if key == self.radial_key && self.radial_labels.len() == view.labels.len() {
            return Ok(());
        }
        self.radial_key = key;
        let images: Vec<TextImage> = view
            .labels
            .iter()
            .map(|l| text.render(l, px_per_degree * 1.1, 900, [236, 242, 252, 255]))
            .collect();
        let old = std::mem::take(&mut self.radial_labels);
        self.radial_labels = renderer
            .with_context(|gl| unsafe {
                for t in old {
                    gl.DeleteTextures(1, &t.id);
                }
                images
                    .iter()
                    .map(|image| Texture {
                        id: upload_rgba(gl, image),
                        aspect: image.width as f32 / image.height.max(1) as f32,
                    })
                    .collect()
            })
            .map_err(|e| format!("no GL context: {e}"))?;
        Ok(())
    }

    /// A radial menu, locked to the head: items round a ring in the middle of the view, item 0
    /// at the top and counting clockwise, the one under the thumb lit.
    ///
    /// # Safety
    /// Context must be current.
    pub unsafe fn draw_radial(&self, gl: &ffi::Gles2, eye: &Eye, orientation: glam::DQuat) {
        if !self.radial_shown || self.radial_labels.is_empty() {
            return;
        }
        let head = Quat::from_xyzw(
            orientation.x as f32,
            orientation.y as f32,
            orientation.z as f32,
            orientation.w as f32,
        );
        let cfg = spatiand_render::StereoConfig::default();
        let origin = head * Vec3::new(cfg.neck_forward_m as f32, 0.0, cfg.neck_up_m as f32);
        let distance = 1.4f32;
        let ring_degrees = 8.5f32;
        let text_height = 2.0 * distance * 1.4f32.to_radians().tan();
        let count = self.radial_labels.len();
        for (index, label) in self.radial_labels.iter().enumerate() {
            let turn = index as f32 / count as f32 * std::f32::consts::TAU;
            // +Y is left, so a positive sine (to the right) is a negative yaw.
            let yaw = -(ring_degrees * turn.sin()).to_radians();
            let pitch = (ring_degrees * turn.cos()).to_radians();
            let direction = head * (Quat::from_rotation_z(yaw) * Quat::from_rotation_y(-pitch));
            let centre = origin + direction * Vec3::X * distance;
            let width = text_height * label.aspect.max(0.01);
            let lit = self.radial_selected == Some(index);
            let plate = self.panel_model(centre, direction, width + text_height * 0.9, text_height * 1.6);
            self.rounded.draw(
                gl,
                &(eye.view_projection() * plate),
                if lit {
                    [0.30, 0.52, 0.92, 0.92]
                } else {
                    [0.03, 0.04, 0.08, 0.72]
                },
                (width * 400.0 + text_height * 360.0, text_height * 640.0),
                text_height * 320.0,
            );
            let model = self.panel_model(centre, direction, width, text_height);
            self.quads.draw(
                gl,
                label.id,
                &(eye.view_projection() * model),
                [1.0, 1.0, 1.0, 1.0],
                (0.0, 1.0),
            );
        }
    }

    /// Rasterise the open menu, and work out where its pieces go.
    ///
    /// `model` is `None` in the world and in a launcher that has bubbles to show; the textures
    /// are kept rather than dropped, because a menu that has just been dismissed carries on
    /// being drawn for a moment after the shell has moved on.
    ///
    /// Nothing here depends on which row is selected. That is the point: the selection is a
    /// shape drawn over the rows, so walking the list uploads at most the one line of
    /// explanation that genuinely changed.
    pub fn sync_menu(
        &mut self,
        renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
        text: &mut TextRenderer,
        model: Option<&crate::menu::MenuModel>,
        px_per_degree: f32,
        fov: (f64, f64),
    ) -> Result<(), String> {
        use spatiand_render::panel;

        let Some(model) = model else {
            return Ok(());
        };

        // Device pixels per logical panel pixel. Everything is laid out in logical pixels and
        // rasterised at the resolution the buddy's eye actually gets, so the type is sharp
        // rather than a small bitmap scaled up to fill the card.
        let card_deg = (fov.0 * self.card_fraction()) as f32;
        let scale = (card_deg * px_per_degree / panel::WIDTH).max(0.05);

        if self.menu.as_ref().is_some_and(|m| (m.scale - scale).abs() > scale * 0.02) {
            let old = self.menu.take();
            renderer
                .with_context(|gl| unsafe { old.iter().for_each(|old| old.destroy(gl)) })
                .map_err(|e| format!("no GL context: {e}"))?;
        }
        let mut menu = self.menu.take().unwrap_or_else(|| MenuTextures::new(scale));
        let scale = menu.scale;
        let white = [255u8; 4];
        let device = |logical: f32| (logical * scale).max(1.0);
        let content_px = (panel::TEXT_WIDTH * scale) as u32;

        // The explanation, set left, under rows that are also set left. Centred text here reads as
        // a caption floating under the card rather than as part of it. The one thing that *should*
        // wrap, so it gets exactly the content width and keeps it: the layout places it at that
        // width, and its height is however many lines it took.
        let explained = (model.detail != menu.detail_text).then(|| {
            (!model.detail.is_empty())
                .then(|| text.render_aligned(&model.detail, device(panel::DETAIL_EM), content_px, white, spatiand_render::TextAlign::Left))
        });
        // Room for two lines whatever it says, so the card does not change size as the selection
        // moves between a short one and a long one. (The image is padded to the content width, so
        // its height in logical pixels is the one thing the layout cannot work out for itself.)
        if let Some(image) = &explained {
            let drawn = image.as_ref().map(|i| i.height as f32 / scale);
            menu.detail_height = drawn.map_or(0.0, |drawn| drawn.max(panel::DETAIL_EM * 1.4 * 2.0));
            menu.detail_drawn = drawn.unwrap_or(0.0);
        }
        let footer = crate::menu::footer_parts(&model.footer);

        // The card is as tall as its contents up to this, and scrolls beyond it.
        let budget = (fov.1 * self.height_fraction()) as f32 * (panel::WIDTH / card_deg);
        let layout = panel::Layout::new(
            &panel::Menu {
                rows: model.rows.len(),
                cursor: model.cursor,
                detail_height: menu.detail_height,
                footer: !footer.is_empty(),
                budget_height: budget,
            },
            self.menu_first,
        );

        // One line each, cropped to its ink, and given far more width than it can use. A row that
        // wrapped would be drawn as two lines squeezed into the height of one; the drawing shrinks
        // an overlong label instead, which keeps a long filename on its own line and readable.
        //
        // **Only what is in view**: every row of the list used to be made here, and made again for
        // each step of the cursor in a menu that explains its rows -- a folder of three thousand
        // pictures held the room still while it was.
        let button = |key: bool| if key { FOOT_KEY_EM } else { FOOT_WORDS_EM };
        let in_view = &model.rows[layout.first.min(model.rows.len())..(layout.first + layout.rows.len()).min(model.rows.len())];
        let wanted: Vec<(f32, &str)> = std::iter::once((panel::TITLE_EM, model.title.as_str()))
            .chain(in_view.iter().map(|row| (panel::ROW_EM, row.label.as_str())))
            .chain(in_view.iter().filter_map(|row| Some((TRAILING_EM, row.trailing.as_deref()?))))
            .chain(footer.iter().map(|(_, key, words)| (button(*key), *words)))
            .collect();
        let mut images: Vec<(f32, &str, TextImage)> = Vec::new();
        for &(em, words) in &wanted {
            if menu.line(em, words).is_none() && !images.iter().any(|(e, w, _)| (*e, *w) == (em, words)) {
                images.push((em, words, text.render_line(words, device(em), content_px * 4, white)));
            }
        }
        let mut let_go = Vec::new();
        if menu.lines.values().map(|lines| lines.len()).sum::<usize>() + images.len() > MENU_LINES_KEPT {
            for (em, lines) in &mut menu.lines {
                lines.retain(|words, texture| {
                    let keep = wanted.iter().any(|(e, w)| e.to_bits() == *em && w == words);
                    if !keep {
                        let_go.push(texture.id);
                    }
                    keep
                });
            }
        }
        if explained.is_some() {
            let_go.extend(menu.detail.take().map(|t| t.id));
        }
        if !images.is_empty() || !let_go.is_empty() || explained.is_some() {
            renderer
                .with_context(|gl| unsafe {
                    gl.DeleteTextures(let_go.len() as i32, let_go.as_ptr());
                    let upload = |image: &TextImage| Texture {
                        id: upload_rgba(gl, image),
                        aspect: image.width as f32 / image.height.max(1) as f32,
                    };
                    for (em, words, image) in &images {
                        menu.lines.entry(em.to_bits()).or_default().insert(words.to_string(), upload(image));
                    }
                    if let Some(image) = &explained {
                        menu.detail = image.as_ref().map(upload);
                    }
                })
                .map_err(|e| format!("no GL context: {e}"))?;
        }
        if explained.is_some() {
            menu.detail_text = model.detail.clone();
        }
        menu.footer = footer.iter().filter_map(|(group, key, words)| Some((*group, *key, *menu.line(button(*key), words)?))).collect();
        self.menu = Some(menu);
        self.menu_model = model.clone();
        self.menu_first = layout.first;
        self.menu_layout = Some(layout);
        Ok(())
    }

    /// Draw the application windows.
    ///
    /// Windows are quads on a cylinder around the buddy, drawn back to front so the nearest
    /// is on top. Each carries a thin frame: without one a window with a dark background has
    /// no visible edge against a dark environment, and a window you cannot see the extent of
    /// is very hard to aim a pointer at.
    ///
    /// # Safety
    /// Context must be current.
    pub unsafe fn draw_windows(&self, gl: &ffi::Gles2, eye: &Eye, windows: &[WindowQuad]) {
        // Furthest first, and the pinned last. Everything here is a flat quad at a known distance, so
        // a plain sort is exact and costs nothing -- see the note at the top about there being no
        // depth buffer. The pointer asks for the same order (`pointer::aim`).
        for window in crate::pointer::drawn_order(windows.iter().map(|w| &w.placement)).into_iter().map(|index| &windows[index]) {
            // Faded all the way out. Skipped rather than drawn at zero: a transport bar that
            // has got out of the way should cost nothing, and there is no blend of alpha zero
            // that is cheaper than not drawing. It is still hit-tested, which is what makes it
            // come back -- see `crate::attention`.
            if window.fade <= 0.004 {
                continue;
            }
            // Everything this window draws is scaled by how visible it currently is, chrome
            // and furniture included. Fading only the surface would leave a lit frame with a
            // hole in it, which is worse than not fading at all.
            let dim = |mut tint: [f32; 4]| {
                tint[3] *= window.fade;
                tint
            };
            let aspect = window.pixels.0 as f32 / window.pixels.1.max(1) as f32;
            let width = window.placement.width as f32;
            let height = width / aspect.max(0.01);
            let centre = window.placement.position().as_vec3();
            // The placement's own orientation, so the window tips to face the viewer when it
            // is above or below the horizon. Rebuilding it from yaw alone here would quietly
            // undo that for the drawing while leaving the hit-test spherical.
            let o = window.placement.orientation();
            let orientation = Quat::from_xyzw(o.x as f32, o.y as f32, o.z as f32, o.w as f32);

            // **The window is bent round the buddy**, as a piece of a vertical cylinder with the
            // buddy on its axis, so it is as curved as it is near: a window a metre away wraps
            // well round the head and one across the room is nearly flat, and every part of it
            // is the same distance from the eye.
            //
            // Drawn as flat strips laid along the cylinder, because every piece of a window is
            // an ordinary textured quad and bending each in a shader would mean giving each
            // pipeline the window's frame. `bent` is where a point of the flat window goes --
            // `y` across it, `z` up -- and the turn that lays a flat piece along the surface
            // there. The pointer is tested against the same cylinder (`Quad::bend`), so what is
            // drawn and what is aimed at cannot part company.
            // A window pinned to the glass is flat, which is a cylinder of such a radius that a
            // window's width is nothing on it: one strip, no sag.
            let radius = window.placement.bend_radius().unwrap_or(FLAT_RADIUS_M);
            let bent = |y: f32, z: f32| -> (Vec3, Quat) {
                let (local, angle) = crate::window::on_cylinder(radius, y as f64, z as f64);
                let turned = orientation * Quat::from_rotation_z(angle as f32);
                (centre + orientation * local.as_vec3(), turned)
            };
            // A flat piece that is small enough to stay flat: a button, an icon.
            let piece = |y: f32, z: f32, w: f32, h: f32| -> Mat4 {
                let (at, turned) = bent(y, z);
                self.panel_model(at, turned, w, h)
            };
            // A piece too wide to stay flat, as the strips it is drawn in: where each strip's
            // edges go, and the part of the piece's width it covers.
            //
            // **Each edge is worked out once, for the two strips it joins.** Each strip used to
            // have a matrix of its own, which put the shared edge in two places a rounding apart,
            // and reached a hair over its neighbour so that no gap could open there: a pixel in
            // that hair was drawn twice, which on glass is a faint line from the window's top to
            // its foot -- one or two in any view of it, coming and going as the head moved.
            //
            // A lifted piece -- a menu -- is on a cylinder `lift` wider than the window's, and its
            // edges with it. (With its strips as long as the window's they fell short of each
            // other, and the page behind showed through the seams as single white pixels in a dark
            // menu: the owner's report, 2026-12-25.)
            let across = |y: f32, z: f32, w: f32, h: f32, lift: f32| -> Vec<Cut> {
                let up = (orientation * (Vec3::Z * h)).extend(0.0);
                let edges: Vec<(Vec4, f32)> = crate::window::edges(radius, lift as f64, y as f64, w as f64)
                    .into_iter()
                    .map(|(x, y, part)| ((centre + orientation * Vec3::new(x as f32, y as f32, z)).extend(1.0), part as f32))
                    .collect();
                let last = edges.len() - 2;
                edges
                    .windows(2)
                    .enumerate()
                    .map(|(i, edge)| Cut {
                        model: Mat4::from_cols(edge[0].0, edge[1].0, up, Vec4::ZERO),
                        from: edge[0].1,
                        to: edge[1].1,
                        seams: (i > 0, i < last),
                    })
                    .collect()
            };

            // Frame and title bar are ONE pane of glass behind everything, not a border with
            // a bar resting on it. Two rectangles with different fills read as two objects
            // stuck together; a single rounded sheet reads as the window's chrome.
            //
            // Both thicknesses come out of `Frame`, which is also what the ray is tested
            // against. They used to be recomputed here from the same two constants, which was
            // the same answer right up until the constants stopped being the whole story:
            // `Frame` now floors them at an angular size so a short window's bar stays
            // aimable, and a drawing that had its own copy of the arithmetic would have gone
            // on shrinking while the hit test grew -- the exact drift this struct exists to
            // make impossible.
            let frame = crate::pointer::Frame::of(window.pixels, &window.placement);
            let border = height * frame.border as f32;
            let bar_height = height * frame.bar as f32;
            let chrome_height = height + bar_height + border * 2.0;
            // The sheet covers the content and the bar, so its centre sits above the content's.
            let chrome_z = bar_height * 0.5;
            let chrome_tint = if window.focused {
                [0.62, 0.76, 1.0, 0.92]
            } else {
                [0.42, 0.47, 0.60, 0.60]
            };
            for cut in across(0.0, chrome_z, width + border * 2.0, chrome_height, 0.0) {
                self.quads.strip(gl, Some(cut.seams));
                self.quads.draw(
                    gl,
                    if frame.overlay { self.glass_pinned } else { self.glass },
                    &(eye.view_projection() * cut.model),
                    dim(chrome_tint),
                    (cut.from, cut.to),
                );
            }
            self.quads.strip(gl, None);

            let bar_z = (height + bar_height) * 0.5;
            if let Some(title) = window.title.filter(|_| !frame.overlay) {
                let label_height = bar_height * 0.62;
                let label_width = label_height * title.aspect.max(0.01);
                // The title lives between the icon and the nearest button, and a long one is
                // cut off there rather than drawn over them. Cut, not shrunk: a title made to
                // fit would be unreadably small, and what identifies a window is how it starts.
                // Centred when it fits, which is what a short title always did.
                let bar_width = height * frame.width() as f32;
                let icon_box = if window.has_menu { frame.icon_beside_menu() } else { frame.icon() };
                let left_edge = (icon_box.u + icon_box.half_u) as f32;
                let outer = if window.sound.is_some() {
                    frame.mute(window.mark.is_some())
                } else if window.mark.is_some() {
                    frame.mark()
                } else {
                    frame.more()
                };
                let right_edge = (outer.u - outer.half_u) as f32;
                // A little air either side, so the text does not touch the furniture.
                let gap = (icon_box.half_u as f32) * 0.8;
                let room = ((right_edge - left_edge - gap * 2.0) * bar_width).max(0.0);
                // A title a little too long is made a little smaller, down to three quarters:
                // still easily read, and whole. Longer than that it is cut, at that size.
                let fit = if label_width > room && room > 0.0 { (room / label_width).max(0.75) } else { 1.0 };
                let (label_width, label_height) = (label_width * fit, label_height * fit);
                // Centred on the bar when that keeps it clear of the furniture at both ends,
                // and otherwise in the middle of the space there is.
                let space_centre = -((left_edge + right_edge) * 0.5 - 0.5) * bar_width;
                let (shown_width, shift, uv_end) = if label_width <= room {
                    let clear = label_width * 0.5 <= (0.5 - left_edge - gap).min(right_edge - gap - 0.5) * bar_width;
                    (label_width, if clear { 0.0 } else { space_centre }, 1.0)
                } else {
                    // Left-aligned in the space there is. `y` runs the way the furniture's does:
                    // positive towards the left of the bar.
                    let centre_u = left_edge + gap + room / bar_width * 0.5;
                    (room, -(centre_u - 0.5) * bar_width, room / label_width)
                };
                if shown_width > 0.0 {
                    for cut in across(shift, bar_z, shown_width, label_height, 0.0) {
                        self.quads.strip(gl, Some(cut.seams));
                        self.quads.draw(
                            gl,
                            title.id,
                            &(eye.view_projection() * cut.model),
                            dim([1.0, 1.0, 1.0, if window.focused { 1.0 } else { 0.7 }]),
                            (cut.from * uv_end, cut.to * uv_end),
                        );
                    }
                    self.quads.strip(gl, None);
                }
            }

            // The bar's furniture: the application's icon at one end, the close button at the
            // other. Both are placed from `Frame`, in the quad's own coordinates, which is the
            // same arithmetic the ray is tested against — so what is drawn and what can be
            // pressed cannot drift apart.
            let content_height = height;
            let quad = (
                content_height * frame.width() as f32,
                content_height * frame.height() as f32,
            );
            // A box on the chrome, as a model matrix. `v` runs down from the top, the world's
            // z runs up, hence the sign.
            let furniture = |b: crate::pointer::Box2| {
                piece(
                    -((b.u as f32 - 0.5) * quad.0),
                    chrome_z + (0.5 - b.v as f32) * quad.1,
                    b.half_u as f32 * 2.0 * quad.0,
                    b.half_v as f32 * 2.0 * quad.1,
                )
            };

            // The menu button, on a window whose application's menus are somewhere else: three
            // bars on a disc, at the top left where a menu bar begins.
            if window.has_menu && !frame.overlay {
                let menu = frame.menu();
                let hot = window.menu_hot;
                let disc = if hot {
                    [0.86, 0.94, 1.0, 0.60]
                } else if window.focused {
                    [0.86, 0.92, 1.0, 0.28]
                } else {
                    [0.80, 0.86, 1.0, 0.15]
                };
                self.rounded.draw(gl, &(eye.view_projection() * furniture(menu)), dim(disc), (64.0, 64.0), 32.0);
                for row in [-1.0f64, 0.0, 1.0] {
                    let mut bar = menu;
                    bar.half_u = menu.half_u * 0.42;
                    bar.half_v = menu.half_v * 0.055;
                    bar.v = menu.v + menu.half_v * 0.30 * row;
                    self.rounded.draw(
                        gl,
                        &(eye.view_projection() * furniture(bar)),
                        dim(if hot { [1.0, 1.0, 1.0, 1.0] } else { [0.92, 0.95, 1.0, if window.focused { 0.90 } else { 0.55 }] }),
                        (27.0, 3.5),
                        1.75,
                    );
                }
            }

            if let Some(icon) = window.icon.filter(|_| !frame.overlay) {
                // Inset a little inside its box: an icon drawn to the full square touches the
                // glass around it, and the whole point of the furniture being smaller than the
                // bar is that it reads as sitting *in* the bar.
                let mut box2 = if window.has_menu { frame.icon_beside_menu() } else { frame.icon() };
                box2.half_u *= 0.82;
                box2.half_v *= 0.82;
                self.quads.draw(
                    gl,
                    icon.id,
                    &(eye.view_projection() * furniture(box2)),
                    dim([1.0, 1.0, 1.0, if window.focused { 1.0 } else { 0.72 }]),
                    (0.0, 1.0),
                );
            }

            // A window pinned to the glass has no bar, so its buttons float over the picture and
            // are there only while it is aimed at -- which makes them the one thing on a window
            // that must be drawn *after* its surface rather than before, or the picture covers
            // them. An ordinary window's sit on its glass, outside the surface, and go first.
            let draw_buttons = || {
            if !frame.overlay || window.aimed {
            // The close button. A disc of brighter glass with a cross on it, rather than a
            // bare glyph: a cross alone on a transparent bar is hard to find and impossible to
            // judge the extent of, and the extent is what has to be aimed at.
            //
            // Drawn from the distance field rather than from the glass texture, which is a
            // wide rounded panel and comes out as a squashed rectangle when asked to be a
            // circle. A radius of half the side is a circle by construction, at any size.
            let close = frame.close();
            let hot = window.close_hot;
            let disc = if hot {
                // Red only under the pointer. A window permanently wearing a red button reads
                // as an error, and there are several of them in the room at once.
                [0.98, 0.42, 0.40, 0.92]
            } else if window.focused {
                [0.86, 0.92, 1.0, 0.28]
            } else {
                [0.80, 0.86, 1.0, 0.15]
            };
            let disc = if frame.overlay && !hot {
                // Over a picture there is no glass to light a disc, so it is dark instead.
                [0.04, 0.06, 0.09, 0.62]
            } else {
                disc
            };
            let disc_px = 64.0f32;
            self.rounded.draw(
                gl,
                &(eye.view_projection() * furniture(close)),
                dim(disc),
                (disc_px, disc_px),
                disc_px * 0.5,
            );
            let mut cross = close;
            cross.half_u *= 0.46;
            cross.half_v *= 0.46;
            self.quads.draw(
                gl,
                self.close_glyph,
                &(eye.view_projection() * furniture(cross)),
                dim(if hot {
                    [1.0, 1.0, 1.0, 1.0]
                } else {
                    [0.92, 0.95, 1.0, if window.focused { 0.90 } else { 0.55 }]
                }),
                (0.0, 1.0),
            );

            // The `⋯`, beside close: the window's own menu, where pin and hide went and a
            // picture, a recording and the device's screen are. Three dots on a disc; lit under
            // the pointer and for as long as its menu is open. Not red: the one colour on the
            // bar that means "this destroys something" is close's.
            {
                let more = frame.more();
                let hot = window.more_hot || window.more_open;
                let disc = if hot {
                    [0.86, 0.94, 1.0, 0.60]
                } else if frame.overlay {
                    [0.04, 0.06, 0.09, 0.62]
                } else if window.focused {
                    [0.86, 0.92, 1.0, 0.28]
                } else {
                    [0.80, 0.86, 1.0, 0.15]
                };
                self.rounded.draw(
                    gl,
                    &(eye.view_projection() * furniture(more)),
                    dim(disc),
                    (disc_px, disc_px),
                    disc_px * 0.5,
                );
                for along in [-1.0f64, 0.0, 1.0] {
                    let mut dot = more;
                    dot.half_u = more.half_u * 0.13;
                    dot.half_v = more.half_v * 0.13;
                    dot.u = more.u + more.half_u * 0.40 * along;
                    let px = disc_px * 0.13;
                    self.rounded.draw(
                        gl,
                        &(eye.view_projection() * furniture(dot)),
                        dim(if hot {
                            [1.0, 1.0, 1.0, 1.0]
                        } else {
                            [0.92, 0.95, 1.0, if window.focused { 0.90 } else { 0.55 }]
                        }),
                        (px, px),
                        px * 0.5,
                    );
                }
            }

            // The mark, beside `⋯`: there only while the window is in a state its menu put it
            // in, lit in that state's colour with its sign, and pressed, it ends it. Smaller
            // than a button, so the bar still reads as sound, menu, close.
            if let Some(state) = window.mark {
                let mark = frame.mark();
                let recording = state == spatiand_shell::WindowAction::Record;
                let lit = if recording { [0.98, 0.36, 0.33] } else { [0.45, 0.68, 1.0] };
                let px = disc_px * 0.62;
                self.rounded.draw(
                    gl,
                    &(eye.view_projection() * furniture(mark)),
                    dim([lit[0], lit[1], lit[2], if window.mark_hot { 1.0 } else { 0.86 }]),
                    (px, px),
                    px * 0.5,
                );
                let mut sign = mark;
                sign.half_u *= 0.62;
                sign.half_v *= 0.62;
                self.quads.draw(
                    gl,
                    self.window_glyph(state),
                    &(eye.view_projection() * furniture(sign)),
                    dim([1.0, 1.0, 1.0, 1.0]),
                    (0.0, 1.0),
                );
            }

            // The speaker, and only on windows that make a sound. A mute button on a text
            // editor is a control that does nothing, and there would be one on every window
            // in the room -- so the bar stays as bare as the window's behaviour allows.
            if let Some(sound) = window.sound {
                let mute = frame.mute(window.mark.is_some());
                let hot = window.mute_hot;
                // Lit by how loud it currently is, so a glance across the room says which
                // window the sound is coming from without reading anything.
                let live = sound.peak.clamp(0.0, 1.0).sqrt();
                let disc = if sound.muted {
                    // Plainly off rather than merely dim: a muted window is a state someone
                    // has chosen and has to be able to see they chose.
                    [1.0, 0.55, 0.45, if hot { 0.85 } else { 0.55 }]
                } else if hot {
                    [0.86, 0.94, 1.0, 0.60]
                } else {
                    [0.80, 0.90, 1.0, 0.16 + 0.34 * live]
                };
                let disc = if frame.overlay && !hot && !sound.muted {
                    [0.04, 0.06, 0.09, 0.62]
                } else {
                    disc
                };
                self.rounded.draw(
                    gl,
                    &(eye.view_projection() * furniture(mute)),
                    dim(disc),
                    (disc_px, disc_px),
                    disc_px * 0.5,
                );
                let mut glyph = mute;
                glyph.half_u *= 0.46;
                glyph.half_v *= 0.46;
                self.quads.draw(
                    gl,
                    if sound.muted {
                        self.speaker_off_glyph
                    } else {
                        self.speaker_glyph
                    },
                    &(eye.view_projection() * furniture(glyph)),
                    dim(if hot || sound.muted {
                        [1.0, 1.0, 1.0, 1.0]
                    } else {
                        [0.92, 0.95, 1.0, if window.focused { 0.90 } else { 0.55 }]
                    }),
                    (0.0, 1.0),
                );
                // Its own volume, as a knob's: a ring of marks inside the button's rim, shown
                // while it is pointed at and whenever the volume is not as the application
                // made it. As the application made it is twelve o'clock; softer is lit round
                // to the left, to silence at half past seven, and louder round to the right,
                // to three times over at half past four.
                if (hot || (sound.gain - 1.0).abs() > 0.01) && !sound.muted {
                    const SWEEP: f32 = 135.0;
                    const STEP: f32 = 9.0;
                    let turned = if sound.gain <= 1.0 { -(1.0 - sound.gain) * SWEEP } else { (sound.gain - 1.0) / 2.0 * SWEEP };
                    let steps = (SWEEP / STEP) as i32;
                    for i in -steps..=steps {
                        let at = i as f32 * STEP;
                        let lit = i != 0 && ((turned < 0.0 && at < 0.0 && at >= turned - STEP * 0.5) || (turned > 0.0 && at > 0.0 && at <= turned + STEP * 0.5));
                        let (sin, cos) = at.to_radians().sin_cos();
                        let mut dot = mute;
                        let size: f64 = if i == 0 { 0.10 } else if lit { 0.085 } else { 0.05 };
                        dot.half_u = mute.half_u * size;
                        dot.half_v = mute.half_v * size;
                        dot.u = mute.u + mute.half_u * 0.80 * sin as f64;
                        dot.v = mute.v - mute.half_v * 0.80 * cos as f64;
                        let colour = if i == 0 {
                            [1.0, 1.0, 1.0, 0.95]
                        } else if lit && turned > 0.0 {
                            [1.0, 0.78, 0.35, 1.0]
                        } else if lit {
                            [0.62, 0.84, 1.0, 1.0]
                        } else {
                            [0.03, 0.05, 0.09, 0.55]
                        };
                        let px = disc_px * size as f32;
                        self.rounded.draw(gl, &(eye.view_projection() * furniture(dot)), dim(colour), (px, px), px * 0.5);
                    }
                }
            }

            }
            };
            if !frame.overlay {
                draw_buttons();
            }

            // Client textures arrive with GL's *default* sampler state, which samples as black
            // without mipmaps: set as the pipeline does for every client's picture.
            self.quads.sampling(gl, window.texture, window.external);

            // The surface itself. Fully opaque: a client's own transparency would otherwise
            // let the environment through, and a half-transparent terminal floating in a room
            // is unreadable.
            //
            // Said in the draw call rather than only in the tint, which is what it used to be.
            // A tint of 1.0 scales the texture's alpha; it does not replace it, so a buffer
            // whose alpha bytes were zero -- an XRGB buffer, which is what XWayland posts --
            // came out invisible however opaque the tint was. That is the whole of the "VLC
            // plays the sound and you can see the room through the video" bug.
            //
            // And each eye samples its own part of the buffer. For a mono surface -- which is
            // every surface that has not said otherwise -- that is the whole of it, and this
            // is the same draw it always was.
            // The tint's alpha *replaces* the texture's here rather than scaling it -- see
            // `u_opaque` -- so a fade of 1.0 is the opaque draw this has always been, and
            // anything less is a straight crossfade to whatever is behind the window.
            let rect = window
                .xr
                .eye_rect_within(window.crop, matches!(eye.side, EyeSide::Left));
            // But one of the Mac's windows with a menu hung beside it is a picture of both, and
            // the corners that are neither are nothing: seen through, not painted black.
            // (Where it is not known which part of that picture is the window: where it is,
            // the window is drawn as it is by itself and what hangs beside it apart --
            // `beside_parts` -- with nothing in between to see through.)
            // And a window that asked for its own alpha (`set_see_through`): a picture shown
            // whole on nothing.
            // And a window that is a part of its picture, with what hangs beside it apart, is
            // sampled from the middle of its outermost pixels: stretched, its edge took on
            // some of the picture's corner beyond it -- which is nothing -- as a hairline.
            let rect = if crate::xr::says_beside(&window.surface) { inset(rect, window.buffer) } else { rect };
            #[cfg(target_os = "macos")]
            let seen_through = window.xr.see_through
                || (crate::mac::remote_video::clear_of(&window.surface) && !window.popups.iter().any(|p| p.surface == window.surface));
            #[cfg(not(target_os = "macos"))]
            let seen_through = window.xr.see_through;
            for strip in across(0.0, 0.0, width, height, 0.0) {
                self.quads.strip(gl, Some(strip.seams));
                self.quads.draw_picture(
                    gl,
                    window.texture,
                    window.external,
                    &(eye.view_projection() * strip.model),
                    [1.0, 1.0, 1.0, window.fade],
                    cut(rect, strip.from, strip.to),
                    seen_through,
                );
            }
            self.quads.strip(gl, None);

            if frame.overlay {
                draw_buttons();
            }

            // Menus and dropdowns, on the window's own plane and a hair in front of it.
            //
            // There is no depth buffer here -- everything is a flat quad sorted by distance --
            // so "in front" has to be a real displacement along the normal rather than a
            // depth test. A millimetre is far too little to see as a gap at arm's length and
            // far more than enough to stop the two coplanar quads fighting over which pixel
            // belongs to whom, which shows up as the menu flickering as the head moves.
            let per_pixel = (
                width / window.pixels.0.max(1) as f32,
                height / window.pixels.1.max(1) as f32,
            );
            for (depth, popup) in window.popups.iter().enumerate() {
                let popup_w = popup.pixels.0 as f32 * per_pixel.0;
                let popup_h = popup.pixels.1 as f32 * per_pixel.1;
                // Centre of the popup in the parent's pixels, as a fraction across it. `v`
                // runs down from the top and the world's z runs up, hence the sign -- the same
                // arithmetic as the title bar's furniture, and for the same reason: what is
                // drawn and what can be pressed must not be able to drift apart.
                let u = (popup.offset.0 as f32 + popup.pixels.0 as f32 * 0.5)
                    / window.pixels.0.max(1) as f32;
                let v = (popup.offset.1 as f32 + popup.pixels.1 as f32 * 0.5)
                    / window.pixels.1.max(1) as f32;
                // Submenus stack, so each one steps a little further forward than the last.
                let lift = POPUP_LIFT_M * (depth as f32 + 1.0);
                let strips = across(
                    -(u - 0.5) * width,
                    (0.5 - v) * height,
                    popup_w,
                    popup_h,
                    lift,
                );
                self.quads.sampling(gl, popup.texture, popup.external);
                // Unlike the window behind it, a menu keeps its alpha when it has any: a
                // rounded corner or a drop shadow is drawn in it, and squaring those off looks
                // worse than the transparency costs. Only a buffer with no alpha channel at
                // all is forced.
                for strip in strips {
                    self.quads.strip(gl, Some(strip.seams));
                    self.quads.draw_picture(
                        gl,
                        popup.texture,
                        popup.external,
                        &(eye.view_projection() * strip.model),
                        [1.0, 1.0, 1.0, window.fade],
                        cut(popup.crop, strip.from, strip.to),
                        !popup.opaque,
                    );
                }
                self.quads.strip(gl, None);
            }
        }
        self.draw_window_menu(gl, eye, windows);
        self.draw_mark(gl, eye, windows);
    }

    /// The window's own menu, on the window's plane under its `⋯`: dark glass, a row for each thing,
    /// the row under the cursor lit. Placed by `Frame::menu_panel`, which is what a press is tested
    /// against (`Self::window_menu_target`).
    ///
    /// **Over every window, and not only its own**: while it is open it has the pointer, wherever it
    /// is. Drawn with its window, it opened behind whatever window stands nearer -- and a press on
    /// that one, over a row nobody could see, chose the row.
    ///
    /// # Safety
    /// Context must be current.
    unsafe fn draw_window_menu(&self, gl: &ffi::Gles2, eye: &Eye, windows: &[WindowQuad]) {
        let Some((id, rows, cursor)) = self.window_menu.as_ref() else { return };
        let Some(window) = windows.iter().find(|w| w.id == Some(*id) && w.fade > 0.004) else { return };
        let frame = crate::pointer::Frame::of(window.pixels, &window.placement);
        let whole = crate::pointer::quad_of(window.pixels, &window.placement);
        let quad = (whole.width as f32, whole.height as f32);
        let shown = self.appear_progress(0).clamp(0.0, 1.0);
        let menu = frame.menu_panel(rows.len(), self.window_menu_widest() as f64);
        let lift = POPUP_LIFT_M * (window.popups.len() as f32 + 2.0);
        // A box of the quad's, as a flat piece on the cylinder the window is bent round, `lift`
        // off it, as its menus are.
        let raised = |b: crate::pointer::Box2, lift: f32| {
            let radius = window.placement.bend_radius().unwrap_or(FLAT_RADIUS_M);
            let (_, angle) = crate::window::on_cylinder(radius, -(b.u - 0.5) * whole.width, 0.0);
            let turned = whole.orientation.as_quat() * Quat::from_rotation_z(angle as f32);
            let at = crate::pointer::frame_point(window.pixels, &window.placement, b.u, b.v).as_vec3() + turned * Vec3::X * lift;
            self.panel_model(at, turned, b.half_u as f32 * 2.0 * quad.0, b.half_v as f32 * 2.0 * quad.1)
        };
        let faded = |mut tint: [f32; 4]| {
            tint[3] *= shown;
            tint
        };
        // In the rounded pipeline's own pixels: a row's height is 64 of them.
        let px = |b: crate::pointer::Box2| {
            let per = 64.0 / (menu.rows[0].whole.half_v as f32 * 2.0 * quad.1).max(1e-6);
            (b.half_u as f32 * 2.0 * quad.0 * per, b.half_v as f32 * 2.0 * quad.1 * per)
        };
        if !menu.rows.is_empty() {
            self.rounded.draw(gl, &(eye.view_projection() * raised(menu.panel, lift)), faded([0.05, 0.07, 0.11, 0.94]), px(menu.panel), 16.0);
            for (n, (row, at)) in rows.iter().zip(&menu.rows).enumerate() {
                let chosen = n == *cursor;
                if chosen {
                    self.rounded.draw(gl, &(eye.view_projection() * raised(at.whole, lift * 1.2)), faded([0.45, 0.68, 1.0, 0.42]), px(at.whole), 12.0);
                }
                let ink = if chosen { [1.0, 1.0, 1.0, 1.0] } else { [0.90, 0.93, 1.0, 0.92] };
                // A state that is on is said by its icon too: lit as the mark is.
                let sign = if row.on && row.action == spatiand_shell::WindowAction::Record {
                    [1.0, 0.45, 0.42, 1.0]
                } else if row.on {
                    [0.62, 0.80, 1.0, 1.0]
                } else {
                    ink
                };
                self.quads.draw(gl, self.window_glyph(row.action), &(eye.view_projection() * raised(at.icon, lift * 1.4)), faded(sign), (0.0, 1.0));
                if let Some((_, label)) = self.window_labels.iter().find(|(words, _)| *words == row.label) {
                    // Its own width, from the left of the place the words have.
                    let mut words = at.label;
                    let width = at.label.half_v * 2.0 * frame.height() * label.aspect as f64 / frame.width();
                    words.u = at.label.u - at.label.half_u + width * 0.5;
                    words.half_u = width * 0.5;
                    self.quads.draw(gl, label.id, &(eye.view_projection() * raised(words, lift * 1.4)), faded(ink), (0.0, 1.0));
                }
            }
        }
    }

    /// What the assistant points out, for this frame: its words made a picture when they
    /// change. Once a frame, where the windows' titles are made.
    pub fn sync_mark(&mut self, renderer: &mut smithay::backend::renderer::gles::GlesRenderer, text: &mut TextRenderer, px_per_degree: f32) {
        self.show_mark(renderer, text, crate::assist::mark(), px_per_degree);
    }

    /// The words asked of the titles' cache every frame, not kept from the last: it lets go of what
    /// it holds as titles come and go, and beside a title that changed every frame the ring's words
    /// were, two seconds on, another text's picture -- or none.
    fn show_mark(&mut self, renderer: &mut smithay::backend::renderer::gles::GlesRenderer, text: &mut TextRenderer, mark: Option<crate::assist::Mark>, px_per_degree: f32) {
        self.mark = mark.map(|mark| {
            let words = self.title_texture(renderer, text, &mark.label, px_per_degree);
            (mark, words)
        });
    }

    /// The ring round what the assistant points out and its words beneath (above, low in the
    /// window), over the windows: facing the buddy, the same size in the view however far the
    /// window is, the ring breathing so that it is found.
    ///
    /// # Safety
    /// Context must be current.
    unsafe fn draw_mark(&self, gl: &ffi::Gles2, eye: &Eye, windows: &[WindowQuad]) {
        let Some((mark, words)) = &self.mark else { return };
        let Some(window) = windows.iter().find(|w| w.id == Some(mark.window) && w.fade > 0.004) else { return };
        let frame = crate::pointer::Frame::of(window.pixels, &window.placement);
        let (u, v) = frame.quad_at(mark.at.0, mark.at.1);
        let point = crate::pointer::frame_point(window.pixels, &window.placement, u, v).as_vec3();
        let distance = point.length().max(0.05);
        // Towards the buddy by a little: over the window, its menus and its bar.
        let forward = point / distance;
        let point = point - forward * 0.012;
        let left = Vec3::Z.cross(forward).normalize_or(Vec3::Y);
        let up = forward.cross(left);
        let facing = Quat::from_mat3(&Mat3::from_cols(forward, left, up));
        let degree = 2.0 * distance * 0.5f32.to_radians().tan();
        let beat = (mark.since.elapsed().as_secs_f32() * 3.2).sin() * 0.5 + 0.5;
        let ring = degree * MARK_RING_DEG * (1.0 + 0.16 * beat);
        let tint = [0.30, 1.0, 0.80, (0.85 + 0.15 * beat) * window.fade];
        // A dark ring under the bright one, a little wider: on a white page the bright one
        // alone is hardly there.
        self.quads.draw(gl, self.mark_ring, &(eye.view_projection() * self.panel_model(point, facing, ring * 1.07, ring * 1.07)), [0.02, 0.10, 0.16, 0.85 * window.fade], (0.0, 1.0));
        self.quads.draw(gl, self.mark_ring, &(eye.view_projection() * self.panel_model(point, facing, ring * 0.94, ring * 0.94)), [0.02, 0.10, 0.16, 0.85 * window.fade], (0.0, 1.0));
        self.quads.draw(gl, self.mark_ring, &(eye.view_projection() * self.panel_model(point, facing, ring, ring)), tint, (0.0, 1.0));
        let Some(words) = words else { return };
        let height = degree * 0.95;
        let width = height * words.aspect.max(0.01);
        let (plate_w, plate_h) = (width + height * 1.4, height * 1.7);
        // Beneath the ring; above it where that would be off the window's foot.
        let side = if mark.at.1 > 0.82 { 1.0 } else { -1.0 };
        let centre = point + up * side * (degree * MARK_RING_DEG * 0.62 + plate_h * 0.5);
        self.draw_capsule(gl, eye, centre, facing, plate_w, plate_h, GLASS, window.fade);
        self.quads.draw(gl, words.id, &(eye.view_projection() * self.panel_model(centre - forward * 0.002, facing, width, height)), [1.0, 1.0, 1.0, window.fade], (0.0, 1.0));
    }

    /// **One window, and nothing else, flat**: its surface with its menus and subsurfaces over
    /// it, as large as fits a `size` picture in the window's own shape and in the middle of it,
    /// black beside. No bar, no frame, no pointer, no room; a surface with a picture for each
    /// eye as its left eye's. What a window's own picture and a recording of it are made of
    /// (`crate::window_menu`). `top_first` lays the picture's top row in the framebuffer's
    /// first row, as the room's own frame is held on Linux, and not as GL has it.
    ///
    /// # Safety
    /// Context current, and the framebuffer to draw into bound; the viewport is set to `size`.
    pub unsafe fn draw_window_alone(&self, gl: &ffi::Gles2, window: &WindowQuad, size: (u32, u32), top_first: bool) {
        self.draw_window_part(gl, window, size, [0.0, 1.0, 0.0, 1.0], top_first);
    }

    /// [`draw_window_alone`](Self::draw_window_alone), of the part `part` of the window
    /// (`[u0, u1, v0, v1]`, fractions of it from its top left) alone: that part as large as fits
    /// `size`, drawn from the window's whole picture as the room draws it -- the part of a window
    /// the buddy has in view, which is what the assistant is shown of it (`crate::assist`).
    ///
    /// # Safety
    /// As [`draw_window_alone`](Self::draw_window_alone).
    pub unsafe fn draw_window_part(&self, gl: &ffi::Gles2, window: &WindowQuad, size: (u32, u32), part: [f32; 4], top_first: bool) {
        let (tw, th) = (size.0.max(1) as f32, size.1.max(1) as f32);
        gl.Viewport(0, 0, size.0 as i32, size.1 as i32);
        gl.Disable(ffi::SCISSOR_TEST);
        gl.ClearColor(0.0, 0.0, 0.0, 1.0);
        gl.Clear(ffi::COLOR_BUFFER_BIT);
        let own = window_picture_size(window);
        let [u0, u1, v0, v1] = part;
        let (across, down) = ((u1 - u0).max(1e-4), (v1 - v0).max(1e-4));
        let aspect = own.0 as f32 * across / (own.1.max(1) as f32 * down);
        // The part, as large as fits, in the middle...
        let (w, h) = if tw / th > aspect { (th * aspect, th) } else { (tw, tw / aspect) };
        let (x, y) = ((tw - w) * 0.5, (th - h) * 0.5);
        // ...and the whole window, of which that is the part.
        let (ww, wh) = (w / across, h / down);
        let (wx, wy) = (x - u0 * ww, y - v0 * wh);
        // A rectangle of the picture, in its pixels from its top left, as a model for the unit
        // quad: whose top edge is the texture's first row.
        let place = |rx: f32, ry: f32, rw: f32, rh: f32| {
            let (cx, cy) = ((rx + rw * 0.5) / tw * 2.0 - 1.0, (ry + rh * 0.5) / th * 2.0 - 1.0);
            let (cy, sy) = if top_first { (cy, -2.0 * rh / th) } else { (-cy, 2.0 * rh / th) };
            Mat4::from_translation(Vec3::new(cx, cy, 0.0)) * Mat4::from_scale(Vec3::new(2.0 * rw / tw, sy, 1.0))
        };
        // Only the part, and of what is over the window only what is over it: what hangs past
        // the window's edge is not the window's picture. The scissor's rows count from the
        // framebuffer's first. (The whole window is drawn before it is set, as it always was: a
        // Screenshot or a recording -- at an even size, its edge half a pixel off -- as before.)
        let whole = part == [0.0, 1.0, 0.0, 1.0];
        let drawn = || {
            self.quads.strip(gl, None);
            self.quads.sampling(gl, window.texture, window.external);
            self.quads.draw_picture(gl, window.texture, window.external, &place(wx, wy, ww, wh), [1.0, 1.0, 1.0, 1.0], window.xr.eye_rect_within(window.crop, true), false);
        };
        if whole {
            drawn();
        }
        gl.Enable(ffi::SCISSOR_TEST);
        let rows_from = if top_first { y } else { th - y - h };
        gl.Scissor(x.round() as i32, rows_from.round() as i32, w.round() as i32, h.round() as i32);
        if !whole {
            drawn();
        }
        // Its menus and subsurfaces where they are over it.
        let per = (ww / window.pixels.0.max(1) as f32, wh / window.pixels.1.max(1) as f32);
        for popup in &window.popups {
            self.quads.sampling(gl, popup.texture, popup.external);
            self.quads.draw_picture(
                gl,
                popup.texture,
                popup.external,
                &place(wx + popup.offset.0 as f32 * per.0, wy + popup.offset.1 as f32 * per.1, popup.pixels.0 as f32 * per.0, popup.pixels.1 as f32 * per.1),
                [1.0, 1.0, 1.0, 1.0],
                popup.crop,
                !popup.opaque,
            );
        }
        gl.Disable(ffi::SCISSOR_TEST);
    }

    /// The sign for a thing a window's own menu does: on its row, and on the bar's mark.
    fn window_glyph(&self, action: spatiand_shell::WindowAction) -> u32 {
        use spatiand_shell::WindowAction;
        match action {
            WindowAction::Pin => self.pin_glyph,
            WindowAction::Hide => self.hide_glyph,
            WindowAction::Screenshot => self.camera_glyph,
            WindowAction::Record => self.record_glyph,
            WindowAction::OnScreen => self.screen_glyph,
            WindowAction::LinkOnHost => self.link_glyph,
        }
    }

    /// The widest of the menu's words, as its width over its height: what the panel is as wide
    /// as, whichever rows it has now, so it does not change width as a row changes its word.
    pub fn window_menu_widest(&self) -> f32 {
        self.window_labels.iter().map(|(_, label)| label.aspect).fold(0.0, f32::max).max(1.0)
    }

    /// What a ray is on while a window's own menu is open: a row of it, or -- anywhere else --
    /// the way out, as a press elsewhere puts the menu away. With where the pointer is drawn:
    /// on the menu's window's plane over the menu, else on whatever window the ray is on.
    fn window_menu_target(&self, shell: &Shell, windows: &[WindowQuad], ray: &Ray) -> (MenuTarget, Option<Hit>) {
        let menu = shell.window_menu();
        let elsewhere = || (MenuTarget::Back, crate::pointer::aim(*ray, windows).reach());
        let Some(window) = windows.iter().find(|w| w.id == Some(menu.window())) else {
            return elsewhere();
        };
        let frame = crate::pointer::Frame::of(window.pixels, &window.placement);
        let panel = frame.menu_panel(menu.rows().len(), self.window_menu_widest() as f64);
        match crate::pointer::window_menu_at(ray, window.pixels, &window.placement, menu.rows().len(), self.window_menu_widest() as f64) {
            (Some(row), hit) => (MenuTarget::Row(row), hit),
            // On the panel between two rows: nothing to choose, and not a press elsewhere.
            (None, Some(hit)) if panel.panel.contains(hit.u, hit.v) => (MenuTarget::Row(menu.cursor()), Some(hit)),
            _ => elsewhere(),
        }
    }

    /// Draw whichever menu is open.
    ///
    /// # Safety
    /// Context must be current.
    pub unsafe fn draw_menu(&self, gl: &ffi::Gles2, eye: &Eye, shell: &Shell, fov: (f64, f64)) {
        // While a menu is leaving, the shell has already returned to the world -- so the mode
        // to draw comes from the dismissal, not from the shell.
        let mode = match shell.mode() {
            Mode::World => match self.dismissing_mode() {
                Some(mode) => mode,
                None => return,
            },
            other => other,
        };
        match mode {
            Mode::World => {}
            // All of these are the same thing to draw: a card of rows with one selected. The
            // launcher is the odd one out because it is bubbles in space, not a list.
            Mode::Hud
            | Mode::Environment
            | Mode::Files
            | Mode::Switcher
            | Mode::Hosts
            | Mode::Bluetooth
            | Mode::Audio
            | Mode::AppMenu
            | Mode::Pinned
            | Mode::LookAndFeel
            | Mode::Ai => {
                self.draw_card(gl, eye, fov)
            }
            // On its window's plane, drawn with the window: `Self::draw_windows`.
            Mode::WindowMenu => {}
            Mode::Controller => {
                self.draw_card(gl, eye, fov);
                self.draw_diagram(gl, eye, fov);
            }
            Mode::Launcher => self.draw_launcher(gl, eye, shell, fov),
        }
    }

    /// What a ray is on in the open menu, and where it meets it: what [`Shell::point`] wants,
    /// and where to draw the pointer.
    ///
    /// The same arithmetic as [`Self::draw_card`] and [`Self::draw_launcher`], at the size a
    /// menu settles at rather than the size it passes through while arriving -- a row is chosen
    /// where it is drawn, or the highlight lands one row off from the thumb.
    pub fn menu_target(&self, shell: &Shell, ray: &Ray, fov: (f64, f64)) -> Option<(MenuTarget, Option<Hit>)> {
        match shell.mode() {
            // Bubbles float in the sky with nothing between them to be a title, so the sky
            // itself is the way back: a click on no bubble climbs out, as B does.
            Mode::Launcher if !shell.launcher().is_empty() => Some(
                self.bubble_target(shell, ray)
                    .map(|(i, hit)| (MenuTarget::Row(i), Some(hit)))
                    .unwrap_or((MenuTarget::Back, None)),
            ),
            // The layout editor keeps its own cursor, which the shell does not point at yet.
            Mode::World | Mode::Controller => None,
            // On its window, which this is not given: `Self::menu_pointed` answers for it.
            Mode::WindowMenu => None,
            _ => self.card_target(ray, fov).map(|(t, hit)| (t, Some(hit))),
        }
    }

    fn card_target(&self, ray: &Ray, fov: (f64, f64)) -> Option<(MenuTarget, Hit)> {
        use spatiand_render::panel;

        let layout = self.menu_layout.as_ref()?;
        let card_width =
            2.0 * MENU_DISTANCE * ((fov.0 * self.card_fraction() / 2.0).to_radians().tan() as f32);
        let metres = card_width / panel::WIDTH;
        let quat = self.anchor_quat();
        let up = quat * Vec3::Z;
        let centre = self.menu_centre(MENU_DISTANCE) - up * self.card_shift(card_width);
        let card = Quad {
            centre: centre.as_dvec3(),
            orientation: quat.as_dquat(),
            width: card_width as f64,
            height: (layout.height * metres) as f64,
            bend: None,
        };
        let hit = spatiand_render::intersect_quad(ray, &card)?;
        let (x, y) = (hit.u as f32 * panel::WIDTH, hit.v as f32 * layout.height);
        let inside = |r: &panel::Rect| y >= r.y && y <= r.y + r.h && x >= r.x && x <= r.x + r.w;
        // The whole width of the title's line, not just its ink: the arrow is small, and the
        // line is what a thumb can find.
        let title_line = panel::Rect {
            x: 0.0,
            w: panel::WIDTH,
            ..layout.title
        };
        if inside(&title_line) {
            return Some((MenuTarget::Back, hit));
        }
        let offset = layout.rows.iter().position(inside)?;
        Some((MenuTarget::Row(layout.first + offset), hit))
    }

    /// A bubble of the launcher as a ray meets it: the square its disc is drawn in, where it
    /// settles once arrived.
    fn bubble_disc(&self, placement: &spatiand_shell::launcher::BubblePlacement) -> Quad {
        self.anchor.bubble_disc(placement)
    }

    /// The middle of the launcher's bubble `index`, if it is on the page on show: where a pointer
    /// is aimed to be on it (the snapshot room's `roombubble` step).
    pub fn bubble_centre(&self, shell: &Shell, index: usize) -> Option<glam::DVec3> {
        let (_, placement) = shell.launcher().placements().into_iter().find(|(i, _)| *i == index)?;
        Some(self.bubble_disc(&placement).centre)
    }

    /// Where the open menu is pinned in the room; see [`MenuAnchor`].
    pub fn menu_anchor(&self) -> &MenuAnchor {
        &self.anchor
    }

    /// The middle of a menu where it is pinned, in the room: the card's middle before anything
    /// hangs above it, and the middle of the launcher's block of bubbles.
    pub fn menu_middle(&self) -> glam::DVec3 {
        self.menu_centre(MENU_DISTANCE).as_dvec3()
    }

    fn bubble_target(&self, shell: &Shell, ray: &Ray) -> Option<(usize, Hit)> {
        self.anchor.bubble_at(shell, ray)
    }

    /// What the room's pointer is on while a menu of the room's own has it, as every room loop
    /// asks: a row or a bubble of the menu, or a key of the on-screen keyboard while the launcher
    /// is open ([`crate::input_map::keyboard_takes_pointer`]) -- see [`pointed`] for which wins
    /// where they overlap.
    pub fn menu_pointed(
        &self,
        shell: &Shell,
        keyboard: &spatiand_shell::Keyboard,
        windows: &[WindowQuad],
        orientation: glam::DQuat,
        fov: (f64, f64),
        ray: &Ray,
    ) -> MenuPointed {
        if shell.mode() == Mode::WindowMenu {
            return MenuPointed { on_keys: None, target: Some(self.window_menu_target(shell, windows, ray)) };
        }
        let keys = crate::input_map::keyboard_takes_pointer(shell, keyboard).then(|| self.keyboard_quad(windows, orientation, fov, keyboard.scale));
        pointed(self.menu_target(shell, ray, fov), keys.as_ref(), ray)
    }

    /// Draw a menu as a card: ground, selection, rows, explanation, hints.
    ///
    /// Every rectangle comes from the layout, in logical panel pixels, and is placed on the
    /// card's plane by `place` below. Nothing here decides where anything goes — that is
    /// deliberate, because layout arithmetic is testable and drawing is not.
    unsafe fn draw_card(&self, gl: &ffi::Gles2, eye: &Eye, fov: (f64, f64)) {
        use spatiand_render::panel;

        let (Some(menu), Some(layout)) = (self.menu.as_ref(), self.menu_layout.as_ref()) else {
            return;
        };
        let appear = self.appear_progress(0).clamp(0.0, 1.0);
        if appear <= 0.001 {
            return;
        }

        // Metres per logical pixel. The card grows the last three percent as it arrives, which
        // reads as it coming towards you rather than fading up out of nothing — small enough
        // that nobody watching it a hundredth time has to wait for it.
        let card_width =
            2.0 * MENU_DISTANCE * ((fov.0 * self.card_fraction() / 2.0).to_radians().tan() as f32);
        let metres = (card_width / panel::WIDTH) * (0.97 + 0.03 * appear);

        let quat = self.anchor_quat();
        let right = quat * -Vec3::Y;
        let up = quat * Vec3::Z;
        // Down by half of whatever hangs above it, so the pair reads as one panel in the middle
        // of the view rather than as a card with something disappearing off the top.
        let centre = self.menu_centre(MENU_DISTANCE) - up * self.card_shift(card_width);
        let vp = eye.view_projection();

        // A logical rectangle, as a model matrix on the card's plane.
        let place = |r: panel::Rect| {
            let dx = (r.x + r.w * 0.5 - panel::WIDTH * 0.5) * metres;
            let dy = (layout.height * 0.5 - (r.y + r.h * 0.5)) * metres;
            self.panel_model(
                centre + right * dx + up * dy,
                quat,
                r.w * metres,
                r.h * metres,
            )
        };
        let fade = |c: [f32; 4]| [c[0], c[1], c[2], c[3] * appear];
        // Sizes go to the shader in logical pixels, so the corner radius and the one pixel of
        // antialiasing along the edge are both in the units the layout is written in.
        let panel_rect = |r: panel::Rect, tint: [f32; 4], radius: f32| {
            self.rounded
                .draw(gl, &(vp * place(r)), fade(tint), (r.w, r.h), radius);
        };
        let card = panel::Rect {
            x: 0.0,
            y: 0.0,
            w: panel::WIDTH,
            h: layout.height,
        };

        panel_rect(
            panel::Rect {
                x: -panel::RIM,
                y: -panel::RIM,
                w: card.w + panel::RIM * 2.0,
                h: card.h + panel::RIM * 2.0,
            },
            CARD_RIM,
            panel::CARD_RADIUS + panel::RIM,
        );
        panel_rect(card, CARD_GROUND, panel::CARD_RADIUS);

        // One piece of text inside a band, at its left or right edge, vertically centred.
        //
        // A label wider than its band is scaled down rather than clipped or ellipsised. A long
        // filename is the case: shrinking one row is ugly, and cutting a name off in the middle
        // is worse, because the end of a filename is the part that says what it is.
        let text_in =
            |band: panel::Rect, tex: &Texture, em: f32, tint: [f32; 4], right_edge: bool| {
                let mut h = em * 1.4;
                let mut w = h * tex.aspect.max(0.01);
                if w > band.w {
                    h *= band.w / w;
                    w = band.w;
                }
                let r = panel::Rect {
                    x: if right_edge {
                        band.x + band.w - w
                    } else {
                        band.x
                    },
                    y: band.y + (band.h - h) * 0.5,
                    w,
                    h,
                };
                self.quads
                    .draw(gl, tex.id, &(vp * place(r)), fade(tint), (0.0, 1.0));
            };

        if let Some(title) = menu.line(panel::TITLE_EM, &self.menu_model.title) {
            text_in(layout.title, title, panel::TITLE_EM, INK, false);
        }
        if let Some(band) = layout.footer.filter(|_| !menu.footer.is_empty()) {
            // Keycaps and their verbs, set right, as `look::keys` sets an app's foot hint: a
            // key's cap as wide as its letters and 16 more, never narrower than it is tall; 5
            // between keys, 9 before a verb, 30 between groups. Narrowed as a whole to fit.
            let cap_h = FOOT_WORDS_EM * 1.55;
            let width = |key: bool, tex: &Texture| {
                let em = if key { FOOT_KEY_EM } else { FOOT_WORDS_EM };
                let w = em * 1.4 * tex.aspect.max(0.01);
                if key { (w + 16.0).max(cap_h) } else { w }
            };
            let gap = |i: usize| -> f32 {
                match (i, menu.footer.get(i.wrapping_sub(1)), menu.footer.get(i)) {
                    (0, ..) => 0.0,
                    (_, Some((a, _, _)), Some((b, _, _))) if a != b => 30.0,
                    (_, _, Some((_, true, _))) => 5.0,
                    _ => 9.0,
                }
            };
            let total: f32 = menu.footer.iter().enumerate().map(|(i, (_, key, tex))| gap(i) + width(*key, tex)).sum();
            let k = (band.w / total.max(1.0)).min(1.0);
            let middle = band.y + band.h * 0.5;
            let mut x = band.x + band.w - total * k;
            for (i, (_, key, tex)) in menu.footer.iter().enumerate() {
                x += gap(i) * k;
                let w = width(*key, tex) * k;
                let em = if *key { FOOT_KEY_EM } else { FOOT_WORDS_EM };
                let th = em * 1.4 * k;
                let tw = th * tex.aspect.max(0.01);
                if *key {
                    let cap = panel::Rect { x, y: middle - cap_h * k * 0.5, w, h: cap_h * k };
                    panel_rect(cap, KEY_RIM, 7.0 * k);
                    let face = panel::Rect { x: cap.x + k, y: cap.y + k, w: cap.w - 2.0 * k, h: cap.h - 2.0 * k };
                    panel_rect(face, CARD_GROUND, 6.0 * k);
                    panel_rect(face, KEY_FACE, 6.0 * k);
                    panel_rect(panel::Rect { x: cap.x + 3.0 * k, y: cap.y + cap.h - 3.0 * k, w: cap.w - 6.0 * k, h: 2.0 * k }, KEY_SHADE, k);
                    let r = panel::Rect { x: cap.x + (cap.w - tw) * 0.5, y: middle - th * 0.5 - k, w: tw, h: th };
                    self.quads.draw(gl, tex.id, &(vp * place(r)), fade(INK_DETAIL), (0.0, 1.0));
                } else {
                    let r = panel::Rect { x, y: middle - th * 0.5, w: tw, h: th };
                    self.quads.draw(gl, tex.id, &(vp * place(r)), fade(INK_HINT), (0.0, 1.0));
                }
                x += w;
            }
        }

        for (offset, rect) in layout.rows.iter().enumerate() {
            let index = layout.first + offset;
            let Some(row) = self.menu_model.rows.get(index) else {
                continue;
            };
            let Some(label) = menu.line(panel::ROW_EM, &row.label) else {
                continue;
            };
            // A heading is the name of what is under it: small, dim, and never the one chosen.
            if row.heading {
                text_in(
                    panel::Rect { x: rect.x + panel::ROW_INSET, w: rect.w - panel::ROW_INSET * 2.0, y: rect.y + rect.h * 0.18, h: rect.h * 0.82 },
                    label,
                    TRAILING_EM,
                    INK_TRAILING,
                    false,
                );
                continue;
            }
            let selected = index == self.menu_model.cursor;
            if selected {
                panel_rect(*rect, ROW_SELECTED, panel::ROW_RADIUS);
                panel_rect(
                    panel::Rect {
                        x: rect.x + 9.0,
                        y: rect.y + rect.h * 0.26,
                        w: 5.0,
                        h: rect.h * 0.48,
                    },
                    ROW_MARK,
                    2.5,
                );
            }

            // The trailing status is placed first, because how much room it takes is what the
            // label has left.
            let mut label_width = rect.w - panel::ROW_INSET * 2.0;
            if let Some(tex) = row.trailing.as_deref().and_then(|words| menu.line(TRAILING_EM, words)) {
                let band = panel::Rect {
                    x: rect.x + panel::ROW_INSET,
                    w: rect.w - panel::ROW_INSET * 2.0,
                    ..*rect
                };
                text_in(band, tex, TRAILING_EM, INK_TRAILING, true);
                let taken = TRAILING_EM * 1.4 * tex.aspect.max(0.01);
                label_width = (label_width - taken - panel::ROW_INSET).max(panel::ROW_INSET);
            }
            text_in(
                panel::Rect {
                    x: rect.x + panel::ROW_INSET,
                    w: label_width,
                    ..*rect
                },
                label,
                panel::ROW_EM,
                if selected { INK } else { INK_ROW },
                false,
            );
        }

        if let Some(track) = layout.scroll_track {
            panel_rect(track, SCROLL_TRACK, track.w * 0.5);
        }
        if let Some(thumb) = layout.scroll_thumb {
            panel_rect(thumb, SCROLL_THUMB, thumb.w * 0.5);
        }

        if let Some(sep) = layout.separator {
            panel_rect(sep, SEPARATOR, sep.h * 0.5);
        }
        if let (Some(mut rect), Some(tex)) = (layout.detail, menu.detail.as_ref()) {
            // Already padded to the content width, so it goes exactly where the layout says --
            // at its own height, from the top of the room kept for it.
            rect.h = menu.detail_drawn.min(rect.h);
            self.quads.draw(
                gl,
                tex.id,
                &(vp * place(rect)),
                fade(INK_DETAIL),
                (0.0, 1.0),
            );
        }
    }

    unsafe fn draw_launcher(&self, gl: &ffi::Gles2, eye: &Eye, shell: &Shell, fov: (f64, f64)) {
        let launcher = shell.launcher();
        if launcher.is_empty() {
            // Say so, rather than showing an empty sky that looks like a failure to open.
            self.draw_card(gl, eye, fov);
            return;
        }

        let (sky, external, source) = self.sky_now();
        self.bubbles.begin(
            gl,
            sky,
            external,
            self.eye_rect(eye.side),
            source.yaw_offset_radians(),
            source.projection == SkyProjection::Equirect180,
        );

        for (index, placement) in launcher.placements() {
            // The grid's own yaw and pitch are offsets from the anchor, laid out in the anchor's
            // frame -- so a launcher opened looking up is the same grid, tipped, rather than
            // one pinched together as its columns converge towards the zenith.
            let orientation = self.anchor.grid_quat()
                * Quat::from_rotation_z(placement.yaw)
                * Quat::from_rotation_y(-placement.pitch);
            let centre = self.menu_origin() + orientation * Vec3::X * placement.radius;
            let appear = self.appear_progress(index);
            if appear <= 0.001 {
                continue;
            }
            // Arriving bubbles are smaller and closer to their final place rather than flying
            // in from somewhere: a bubble that travels has to be tracked by the eye, and there
            // are twelve of them.
            let size = BUBBLE_DIAMETER_M * placement.scale * (0.72 + 0.28 * appear);
            let focus = if placement.scale > 1.0 { 1.0 } else { 0.0 };

            let model = self.panel_model(centre, orientation, size, size);
            let basis = Mat3::from_quat(orientation) * Mat3::from_cols(-Vec3::Y, Vec3::Z, Vec3::X);
            let eye_pos = eye.position.as_vec3();
            self.bubbles.draw(
                gl,
                &BubbleParams {
                    mvp: &(eye.view_projection() * model),
                    basis,
                    view_dir: (centre - eye_pos).normalize_or_zero(),
                    light_dir: LIGHT_DIR.normalize(),
                    focus,
                    icon: index
                        .checked_sub(self.apps_page_start)
                        .and_then(|i| self.app_glyphs.get(i))
                        .map(|t| t.id),
                    accent: [0.62, 0.78, 1.0, 1.0],
                    appear,
                },
            );
        }

        // Page dots down the right-hand side, so it is obvious there is more above or below.
        // Without them a paged grid is indistinguishable from a short one, and nobody presses
        // down past the last visible row to find out.
        let pages = launcher.pages();
        if pages > 1 {
            let current = launcher.page();
            let spacing = 3.2f32.to_radians();
            let side = (COLUMN_SPACING_DEG_LOCAL * 2.2).to_radians();
            for page in 0..pages {
                let offset = page as f32 - (pages as f32 - 1.0) * 0.5;
                let orientation = self.anchor.grid_quat()
                    * Quat::from_rotation_z(-side)
                    * Quat::from_rotation_y(offset * spacing);
                let centre = self.menu_origin()
                    + orientation * Vec3::X * spatiand_shell::launcher::ARC_RADIUS_M;
                let size = if page == current { 0.020f32 } else { 0.012 };
                let alpha = if page == current { 0.95f32 } else { 0.40 };
                let model = self.panel_model(centre, orientation, size, size);
                self.quads.draw(
                    gl,
                    self.reticle,
                    &(eye.view_projection() * model),
                    [0.78, 0.86, 1.0, alpha],
                    (0.0, 1.0),
                );
            }
        }

        // Labels last, so they are never occluded by a neighbouring bubble's glass.
        for (index, placement) in launcher.placements() {
            let Some(label) = index.checked_sub(self.apps_page_start).and_then(|i| self.app_labels.get(i)) else {
                continue;
            };
            let orientation = self.anchor.grid_quat()
                * Quat::from_rotation_z(placement.yaw)
                * Quat::from_rotation_y(-placement.pitch);
            // Clear of the glass even when the bubble is the focused one and 18% larger --
            // measured against that, not against the resting size, or the label rides up onto
            // the icon of whichever bubble you are actually looking at.
            let drop = BUBBLE_DIAMETER_M * 0.5 * placement.scale + 0.022;
            // Down the bubble's own face, not the world's: with the launcher tipped up towards
            // the ceiling, world-down would push the label through the glass towards the eye.
            let centre = self.menu_origin() + orientation * Vec3::X * placement.radius
                - orientation * Vec3::Z * drop;
            let height = 0.022f32;
            let width = height * label.aspect.max(0.01);
            let model = self.panel_model(centre, orientation, width, height);
            let alpha =
                if placement.scale > 1.0 { 1.0 } else { 0.55 } * self.appear_progress(index);
            // A capsule of dark glass behind the name: white letters alone vanish against a
            // bright window or a bright sky, which is where the launcher is opened.
            let (plate_w, plate_h) = (width + height * 1.2, height * 1.5);
            let px = 48.0 / plate_h;
            self.rounded.draw(
                gl,
                &(eye.view_projection() * self.panel_model(centre, orientation, plate_w, plate_h)),
                [0.03, 0.05, 0.09, 0.62 * self.appear_progress(index)],
                (plate_w * px, plate_h * px),
                plate_h * px * 0.5,
            );
            self.quads.draw(
                gl,
                label.id,
                &(eye.view_projection() * model),
                [1.0, 1.0, 1.0, alpha.max(0.8 * self.appear_progress(index))],
                (0.0, 1.0),
            );
        }

        // The line above the bubbles, clear of the top row however many rows there are.
        if let Some(caption) = self.launcher_caption {
            let rows = launcher.visible().len().div_ceil(spatiand_shell::launcher::COLUMNS).max(1);
            let top = (rows as f32 - 1.0) * 0.5 * spatiand_shell::launcher::ROW_SPACING_DEG;
            let orientation = self.anchor.grid_quat() * Quat::from_rotation_y(-(top + 3.9).to_radians());
            let centre = self.menu_origin() + orientation * Vec3::X * spatiand_shell::launcher::ARC_RADIUS_M;
            let height = 0.030f32;
            let width = height * caption.aspect.max(0.01);
            let model = self.panel_model(centre, orientation, width, height);
            let (plate_w, plate_h) = (width + height * 1.2, height * 1.5);
            let px = 48.0 / plate_h;
            self.rounded.draw(
                gl,
                &(eye.view_projection() * self.panel_model(centre, orientation, plate_w, plate_h)),
                [0.03, 0.05, 0.09, 0.62 * self.appear_progress(0)],
                (plate_w * px, plate_h * px),
                plate_h * px * 0.5,
            );
            self.quads.draw(
                gl,
                caption.id,
                &(eye.view_projection() * model),
                [1.0, 1.0, 1.0, 0.9 * self.appear_progress(0)],
                (0.0, 1.0),
            );
        }
    }

    /// Draw the pointer where its ray lands.
    ///
    /// # Safety
    /// Context must be current.
    pub unsafe fn draw_pointer(
        &self,
        gl: &ffi::Gles2,
        eye: &Eye,
        ray: &Ray,
        hit: Option<Hit>,
        aimed_by: Pointing,
        cursor: Cursor,
        fade: f32,
    ) {
        // With nothing under the pointer, park the reticle at a fixed distance so it is still
        // visible. A cursor that vanishes whenever it leaves a window is impossible to aim.
        let distance = hit.map(|h| h.distance as f32).unwrap_or(2.5);
        let point = (ray.origin + ray.direction * distance as f64).as_vec3();
        // Constant angular size: scale with distance so it neither shrinks into nothing far
        // away nor swallows the view up close.
        let size = 2.0 * distance * (RETICLE_DEG * 0.5).to_radians().tan();

        let eye_pos = eye.position.as_vec3();
        let to_eye = (eye_pos - point).normalize_or_zero();
        // Face the eye. Build the quad's own basis directly rather than solving for a
        // quaternion: the reticle has no meaningful roll, so any up vector not parallel to
        // the view will do, and world up is the one that keeps it steady.
        let right = Vec3::Z.cross(to_eye).normalize_or(Vec3::Y);
        let up = to_eye.cross(right).normalize_or(Vec3::Z);
        // An application's own, as large as in its window (48 pixels a degree, as `draw_dragged`) and half as much again,
        // to be found as easily as the reticle; what is dragged, which is in it too, no larger than that shows it.
        if let Some(shape) = self.pointer_shape.filter(|shape| cursor == Cursor::Point && shape.ray == *ray) {
            let (w, h) = (shape.size.0 as f32, shape.size.1 as f32);
            let degrees = (1.5 / 48.0f32).min(6.0 / w.max(h));
            let px = 2.0 * distance * (degrees * 0.5).to_radians().tan();
            let centre = point + right * ((w * 0.5 - shape.hotspot.0 as f32) * px) - up * ((h * 0.5 - shape.hotspot.1 as f32) * px);
            let model = Mat4::from_cols((right * w * px).extend(0.0), (up * h * px).extend(0.0), to_eye.extend(0.0), centre.extend(1.0));
            self.quads.draw_rect(gl, shape.texture, &(eye.view_projection() * model), [1.0, 1.0, 1.0, fade], [0.0, 1.0, 0.0, 1.0]);
            return;
        }
        // A resize arrow is turned within that basis to lie along the edge it will drag, and
        // is drawn a little larger -- it has to say which way as well as where, and a shape
        // the size of the aiming reticle cannot show an angle.
        let (angle, scale) = match cursor {
            Cursor::Point => (0.0f32, 1.0f32),
            Cursor::Resize { angle_deg } => (angle_deg.to_radians(), 1.5),
        };
        let (sin, cos) = angle.sin_cos();
        // Both axes from the *original* basis. Rotating one and then using it to rotate the
        // other is not a rotation at all -- it skews the quad and the arrow stops being
        // straight.
        let (turned_right, turned_up) = (right * cos + up * sin, up * cos - right * sin);
        let (right, up) = (turned_right, turned_up);
        let size = size * scale;
        let model = Mat4::from_cols(
            (right * size).extend(0.0),
            (up * size).extend(0.0),
            to_eye.extend(0.0),
            point.extend(1.0),
        );

        let hue = aimed_by.hue();
        let alpha = if hit.is_some() { 0.95 } else { 0.5 } * fade;
        let tint = [hue[0], hue[1], hue[2], alpha];
        self.quads.draw(
            gl,
            match cursor {
                Cursor::Resize { .. } => self.resize_cursor,
                Cursor::Point if aimed_by == Pointing::LeftThumb => self.reticle_left,
                Cursor::Point => self.reticle,
            },
            &(eye.view_projection() * model),
            tint,
            (0.0, 1.0),
        );
    }

    /// Draw what an application is dragging, hanging from the pointer where its ray lands: the
    /// picture the application gave with it, on a card, or the card alone. A little nearer than
    /// what it is over, so that it is never behind the window it is going into; the size its
    /// picture would be in a window (48 pixels a degree), within reason.
    ///
    /// # Safety
    /// Context must be current.
    pub unsafe fn draw_dragged(&self, gl: &ffi::Gles2, eye: &Eye, ray: &Ray, distance: Option<f64>, picture: Option<(u32, (u32, u32))>) {
        let distance = (distance.unwrap_or(2.5) as f32 - 0.04).max(0.3);
        let point = (ray.origin + ray.direction * distance as f64).as_vec3();
        let to_eye = (eye.position.as_vec3() - point).normalize_or_zero();
        let right = Vec3::Z.cross(to_eye).normalize_or(Vec3::Y);
        let up = to_eye.cross(right).normalize_or(Vec3::Z);
        let (w_px, h_px) = picture.map(|(_, size)| size).unwrap_or((96, 96));
        let across = |degrees: f32| 2.0 * distance * (degrees * 0.5).to_radians().tan();
        let w = across((w_px.max(1) as f32 / 48.0).clamp(1.2, 6.0));
        let h = w * h_px.max(1) as f32 / w_px.max(1) as f32;
        // Below and to the right of the reticle, as a dragged thing hangs from a desktop's
        // pointer, so that what it is over can still be seen.
        let gap = across(RETICLE_DEG);
        let centre = point + right * (w * 0.5 + gap) - up * (h * 0.5 + gap);
        let model = |grow: f32| {
            Mat4::from_cols(
                (right * (w + grow)).extend(0.0),
                (up * (h + grow)).extend(0.0),
                to_eye.extend(0.0),
                centre.extend(1.0),
            )
        };
        let px = w / w_px.max(1) as f32;
        // The card: glass under a picture, or the placeholder itself.
        let card = 14.0 * px;
        let (tint, size) = match picture {
            Some(_) => ([0.06, 0.08, 0.12, 0.82], (w_px as f32 + 28.0, h_px as f32 + 28.0)),
            None => ([0.30, 0.62, 1.0, 0.55], (w_px as f32 + 28.0, h_px as f32 + 28.0)),
        };
        self.rounded.draw(gl, &(eye.view_projection() * model(card * 2.0)), tint, size, 22.0);
        match picture {
            Some((texture, _)) => self.quads.draw_rect(gl, texture, &(eye.view_projection() * model(0.0)), [1.0, 1.0, 1.0, 0.96], [0.0, 1.0, 0.0, 1.0]),
            None => self.rounded.draw(gl, &(eye.view_projection() * model(-card * 2.0)), [1.0, 1.0, 1.0, 0.85], (w_px as f32 - 28.0, h_px as f32 - 28.0), 14.0),
        }
    }

    /// Draw a pointer complete with its beam.
    ///
    /// # Safety
    /// Context must be current.
    pub unsafe fn draw_pointer_ray(
        &self,
        gl: &ffi::Gles2,
        eye: &Eye,
        orientation: glam::DQuat,
        ray: &Ray,
        hit: Option<Hit>,
        aimed_by: Pointing,
        cursor: Cursor,
        fade: f32,
    ) {
        // A beam comes from a hand. A mouse is on a table and has none, and drawing one from
        // the middle of the buddy's chest to their cursor looks like a fault rather than a
        // pointer -- so the mouse gets the reticle and nothing else.
        if let Some(anchor) = Self::pointer_anchor(orientation, aimed_by) {
            let distance = hit.map(|h| h.distance as f32).unwrap_or(2.5);
            let point = (ray.origin + ray.direction * distance as f64).as_vec3();
            let hue = aimed_by.hue();
            let alpha = if hit.is_some() { 0.55 } else { 0.28 } * fade;
            self.draw_beam(gl, eye, anchor, point, [hue[0], hue[1], hue[2], alpha]);
        }
        self.draw_pointer(gl, eye, ray, hit, aimed_by, cursor, fade);
    }

    /// Where a pointer's beam starts, or `None` for one that has no hand behind it.
    fn pointer_anchor(orientation: glam::DQuat, aimed_by: Pointing) -> Option<Vec3> {
        match aimed_by {
            Pointing::RightThumb => Some(Self::hand_anchor(orientation, true)),
            Pointing::LeftThumb => Some(Self::hand_anchor(orientation, false)),
            Pointing::Mouse => None,
        }
    }

    /// Draw a beam between two points, turned to face the eye.
    ///
    /// # Safety
    /// Context must be current.
    pub unsafe fn draw_beam(
        &self,
        gl: &ffi::Gles2,
        eye: &Eye,
        from: Vec3,
        to: Vec3,
        colour: [f32; 4],
    ) {
        let along = to - from;
        let length = along.length();
        if length < 1e-4 {
            return;
        }
        let direction = along / length;
        let middle = (from + to) * 0.5;
        let to_eye = (eye.position.as_vec3() - middle).normalize_or(Vec3::X);
        // Billboard: the quad's width runs perpendicular to both the beam and the view, so it
        // stays visible however the beam is angled. A beam viewed exactly end-on collapses,
        // which is correct -- it is pointing at your eye.
        let side = direction.cross(to_eye).normalize_or_zero();
        if side.length_squared() < 1e-6 {
            return;
        }
        // Thin, and slightly thicker further away so it does not vanish at distance.
        let width = 0.004 + length * 0.0016;
        let model = Mat4::from_cols(
            (side * width).extend(0.0),
            (direction * length).extend(0.0),
            to_eye.extend(0.0),
            middle.extend(1.0),
        );
        self.quads.draw(
            gl,
            self.white,
            &(eye.view_projection() * model),
            colour,
            (0.0, 1.0),
        );
    }

    /// Where a beam should appear to come from, for one hand.
    ///
    /// Roughly where the Deck is held: below the eyes, a little forward, offset to the correct
    /// side. Not a tracked position -- there is nothing tracking the hands -- but a plausible
    /// one, and plausible is all a beam's origin has to be for the gesture to read correctly.
    pub fn hand_anchor(orientation: glam::DQuat, right_hand: bool) -> Vec3 {
        let head = Quat::from_xyzw(
            orientation.x as f32,
            orientation.y as f32,
            orientation.z as f32,
            orientation.w as f32,
        );
        let lateral = if right_hand { -0.13 } else { 0.13 };
        head * Vec3::new(0.16, lateral, -0.30)
    }

    /// Model matrix for a quad of `width` x `height` metres centred at `centre`.
    ///
    /// The quad's local axes follow the world's: its +x runs along −Y (rightwards, since +Y is
    /// left), its +y along +Z, and its normal along +X.
    fn panel_model(&self, centre: Vec3, orientation: Quat, width: f32, height: f32) -> Mat4 {
        let basis = Mat4::from_cols(
            (-Vec3::Y * width).extend(0.0),
            (Vec3::Z * height).extend(0.0),
            Vec3::X.extend(0.0),
            Vec4::W,
        );
        Mat4::from_translation(centre) * Mat4::from_quat(orientation) * basis
    }

    /// The menu's frame: turned to the anchor's yaw, then tipped up to its pitch.
    ///
    /// The same yaw-then-pitch order a window's placement uses, so a menu tipped up faces the
    /// eye exactly as a window placed up there would. No roll: the buddy said the sideways
    /// part was right, and a card that tilted with a tilted head would stay crooked in the
    /// world once the head straightened.
    fn anchor_quat(&self) -> Quat {
        self.anchor.quat()
    }

    /// Centre of a body-locked menu, in world space.
    ///
    /// Measured from the eye rather than the pivot: the neck model lifts the eyes about 7.5 cm,
    /// and a menu centred on the origin therefore hangs a few degrees low - which costs it its
    /// bottom row off the edge of the field.
    fn menu_centre(&self, distance: f32) -> Vec3 {
        self.menu_origin() + self.anchor_quat() * Vec3::X * distance
    }

    /// Where the eyes are when facing the menu's anchor.
    ///
    /// Everything body-locked hangs off this rather than off the world origin. The neck model
    /// puts the eyes ~7.5 cm above the pivot, which at a 2 m radius is 2.15° - small enough to
    /// sound ignorable and large enough to push the bottom row of a three-row grid off the
    /// edge of a 23° field, which is exactly what it did.
    fn menu_origin(&self) -> Vec3 {
        self.anchor.origin()
    }
}

/// What the room's pointer is on over an open menu: a key of the keyboard under the launcher, or
/// the menu's own target (a row or bubble, or its way back). See [`Scene::menu_pointed`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MenuPointed {
    pub on_keys: Option<Hit>,
    pub target: Option<(MenuTarget, Option<Hit>)>,
}

/// Which of an open menu's `target` and the on-screen keyboard's plate `keys` has a ray: **what
/// is drawn on top**. A bubble or a row the ray is on wins; else the keyboard, if the ray is on
/// it; else the menu's own way back (the launcher's sky).
///
/// The menu is drawn over the keyboard, whichever is nearer (`draw_menu` comes after
/// `draw_keyboard` in every loop, so that a menu opened over it reads as in front). The keyboard
/// used to be asked first wherever it was (888962ca), so with the launcher opened while the
/// buddy looked down at the keyboard -- or over one floating under the eye line, with no
/// window to hang from -- a bubble drawn over the keys could not be chosen: a press on it typed
/// the key behind it. Seen in the snapshot room, 2026-12-04: the launcher opened looking 20
/// degrees down at the keyboard under SpatiQuill, the pointer on the "deepMagpie" bubble typed
/// "l", and on "Mail" a comma.
pub fn pointed(target: Option<(MenuTarget, Option<Hit>)>, keys: Option<&Quad>, ray: &Ray) -> MenuPointed {
    if let Some((MenuTarget::Row(_), _)) = target {
        return MenuPointed { on_keys: None, target };
    }
    match keys.and_then(|q| spatiand_render::intersect_quad(ray, q)) {
        Some(hit) => MenuPointed { on_keys: Some(hit), target: None },
        None => MenuPointed { on_keys: None, target },
    }
}

/// What the pointer is on in an open menu. See [`Scene::menu_target`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuTarget {
    /// A row of the card, or a bubble of the launcher, by the index the shell uses.
    Row(usize),
    /// The card's title line, or the launcher's empty sky: B.
    Back,
}

/// Largest quad of a given aspect ratio that fits inside a field of view at `distance`.
///
/// Shared by everything that has to sit in front of the buddy. The margin is not politeness:
/// the glasses' usable area is meaningfully smaller than their nominal field, and content that
/// reaches the nominal edge is already unreadable.
fn fit_to_fov(aspect: f32, h_fov_deg: f64, v_fov_deg: f64, distance: f32) -> (f32, f32) {
    let usable = 0.68;
    let extent = |fov: f64| 2.0 * distance * ((fov * usable / 2.0).to_radians().tan() as f32);
    let aspect = aspect.max(0.01);
    let width = extent(h_fov_deg).min(extent(v_fov_deg) * aspect);
    (width, width / aspect)
}

/// A pane of glass: rounded, with a lit top edge and a soft rim.
///
/// Used for the window frame and title bar, drawn as one piece so they read as a single object
/// rather than a bar sitting on a border. A flat quad cannot do that -- it has hard corners
/// and a uniform fill, and next to the refracting bubbles it looks like a different program.
///
/// Generated rather than shipped, like everything else here: it is a gradient and a rounded
/// rectangle, and an asset would be one more thing to install and license.
fn glass_panel_image(width: u32, height: u32, corner: f32) -> Vec<u8> {
    let mut out = vec![0u8; (width * height * 4) as usize];
    let (w, h) = (width as f32, height as f32);
    for y in 0..height {
        for x in 0..width {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            // Distance outside a rounded rectangle, in pixels. Negative inside.
            let dx = (corner - fx).max(fx - (w - corner)).max(0.0);
            let dy = (corner - fy).max(fy - (h - corner)).max(0.0);
            let outside = (dx * dx + dy * dy).sqrt() - corner;
            // One pixel of feathering: enough to kill the jaggies, little enough that the edge
            // still reads as an edge at this angular size.
            let coverage = (1.0 - (outside + corner.min(1.5))).clamp(0.0, 1.0);
            if coverage <= 0.0 {
                continue;
            }

            // Vertical gradient, lighter at the top, the way a sheet of glass catches a room.
            let t = fy / h;
            let body = 0.24 - 0.14 * t;
            // A bright line just inside the top edge, and a dimmer one at the bottom.
            let from_top = fy / h.max(1.0);
            let lip = (1.0 - (from_top * 26.0).min(1.0)).powf(1.6) * 0.55;
            let base = (1.0 - ((1.0 - from_top) * 34.0).min(1.0)).powf(2.0) * 0.16;
            // Rim: brighter within a couple of pixels of the outline, all the way round.
            let rim = (1.0 - ((-outside) / 2.5).clamp(0.0, 1.0)).powf(1.5) * 0.45;

            let light = (body + lip + base + rim).clamp(0.0, 1.0);
            let i = ((y * width + x) * 4) as usize;
            out[i] = (light * 255.0) as u8;
            out[i + 1] = (light * 255.0) as u8;
            out[i + 2] = (light * 255.0) as u8;
            out[i + 3] = ((0.30 + light * 0.72).min(1.0) * coverage * 255.0) as u8;
        }
    }
    out
}

/// Which cursor to draw, and which way round.
///
/// Deliberately not `pointer::Zone`: the scene draws things and should not have to know what a
/// window frame is. The mapping between the two lives at the one call site that knows both.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Cursor {
    /// The ordinary aiming reticle.
    Point,
    /// A double arrow, lying at this angle in the plane facing the eye. 0° is horizontal and
    /// positive turns anticlockwise, so a bottom-left corner is +45°.
    Resize { angle_deg: f32 },
}

impl Cursor {
    /// The angle an edge's arrow lies at.
    pub fn for_edge(edge: crate::pointer::Edge) -> Self {
        use crate::pointer::Edge;
        Cursor::Resize {
            angle_deg: match edge {
                Edge::Left | Edge::Right => 0.0,
                Edge::Bottom => 90.0,
                // Along the diagonal the corner sits on: a bottom-left corner is dragged
                // down-and-left, so its arrow runs from lower-left to upper-right.
                Edge::BottomLeft => 45.0,
                Edge::BottomRight => -45.0,
            },
        }
    }
}

/// The resize cursor: a double-headed arrow, drawn along the texture's horizontal.
///
/// One texture for all five edges, turned in the plane of the quad when it is drawn. Four
/// separate images would be four chances for one of them to be a degree off the axis it
/// claims — and this way the arrow is guaranteed to line up with the edge it belongs to,
/// because the same angle places both.
fn resize_cursor_image(size: u32) -> Vec<u8> {
    let mut out = vec![0u8; (size * size * 4) as usize];
    let centre = (size as f32 - 1.0) * 0.5;
    let radius = centre;
    for y in 0..size {
        for x in 0..size {
            let dx = (x as f32 - centre) / radius;
            let dy = (y as f32 - centre) / radius;
            // The shaft: a thin horizontal bar stopping short of the ends.
            let shaft = if dx.abs() < 0.62 && dy.abs() < 0.07 {
                1.0 - (dy.abs() / 0.07)
            } else {
                0.0
            };
            // A head at each end. Written as a triangle that narrows towards the tip, so the
            // two arrows read as pointing outwards rather than as a barbell.
            let head = |tip: f32| {
                let along = (dx - tip).abs();
                let depth = 0.30;
                if along > depth {
                    return 0.0;
                }
                let half = 0.26 * (1.0 - along / depth);
                if dy.abs() > half {
                    0.0
                } else {
                    1.0
                }
            };
            let a = shaft.max(head(-0.70)).max(head(0.70)).clamp(0.0, 1.0);
            if a <= 0.0 {
                continue;
            }
            let i = ((y * size + x) * 4) as usize;
            out[i] = 255;
            out[i + 1] = 255;
            out[i + 2] = 255;
            out[i + 3] = (a * 255.0) as u8;
        }
    }
    out
}

/// The cross on a window's close button.
///
/// Generated like every other glyph here rather than shipped or shaped from a font: it is two
/// lines, and a font would make the one mark on a window that everybody recognises depend on
/// which fonts happen to be installed.
///
/// The strokes are drawn as a distance to the diagonal rather than by walking pixels, so the
/// edges are antialiased. A hard-edged cross a degree across, seen through optics, reads as a
/// smudge — the softness is what makes it look like a drawn mark at this size.
/// A speaker, with or without a line through it.
///
/// Drawn rather than shaped from a font, for the same reason the close cross is: the one
/// character that means this is an emoji, whose colour and metrics vary by whichever font
/// happens to be installed, and a control has to look the same on every machine.
///
/// Supersampled rather than distance-fielded. The shape is a handful of half-plane and
/// circle tests, and counting how many of a grid of samples land inside is both shorter than
/// the equivalent distance field and exactly as smooth at this size.
fn speaker_glyph_image(size: u32, muted: bool) -> Vec<u8> {
    /// How far out the cone flares, and where the body ends.
    const BODY: (f32, f32) = (-0.62, -0.28);
    const CONE_END: f32 = 0.10;
    const BODY_HALF: f32 = 0.26;
    const CONE_HALF: f32 = 0.62;

    let inside = |x: f32, y: f32| -> bool {
        // The box the diaphragm sits in.
        if x >= BODY.0 && x <= BODY.1 && y.abs() <= BODY_HALF {
            return true;
        }
        // The cone, widening linearly to its mouth.
        if x > BODY.1 && x <= CONE_END {
            let t = (x - BODY.1) / (CONE_END - BODY.1);
            if y.abs() <= BODY_HALF + t * (CONE_HALF - BODY_HALF) {
                return true;
            }
        }
        let (dx, dy) = (x - CONE_END, y);
        if muted {
            // A cross where the waves would be. A single slash was tried first and read as
            // one more wave at the size this is actually drawn -- the two strokes are what
            // make it unmistakably "not sounding" rather than "sounding a bit".
            let (ax, ay) = (x - 0.52, y);
            let arm = |across: f32, along: f32| {
                across.abs() * std::f32::consts::FRAC_1_SQRT_2 <= 0.075
                    && along.abs() * std::f32::consts::FRAC_1_SQRT_2 <= 0.30
            };
            return arm(ax - ay, ax + ay) || arm(ax + ay, ax - ay);
        }
        // Two arcs in front of it. Bounded by angle as well as radius, so they are arcs
        // rather than rings drawn round the back of the speaker.
        if dx <= 0.0 {
            return false;
        }
        let r = (dx * dx + dy * dy).sqrt();
        if dy.abs() > dx * 1.30 {
            return false;
        }
        [0.36f32, 0.60].iter().any(|ring| (r - ring).abs() <= 0.065)
    };

    let mut out = vec![0u8; (size * size * 4) as usize];
    let centre = (size as f32 - 1.0) * 0.5;
    let radius = centre;
    // A three-by-three grid inside each pixel, which is enough at this size and costs nothing
    // for a texture built once per session.
    const GRID: i32 = 3;
    for y in 0..size {
        for x in 0..size {
            let mut hits = 0;
            for sy in 0..GRID {
                for sx in 0..GRID {
                    let ox = (sx as f32 + 0.5) / GRID as f32 - 0.5;
                    let oy = (sy as f32 + 0.5) / GRID as f32 - 0.5;
                    let px = (x as f32 + ox - centre) / radius;
                    let py = (y as f32 + oy - centre) / radius;
                    if inside(px, py) {
                        hits += 1;
                    }
                }
            }
            if hits == 0 {
                continue;
            }
            let a = (hits as f32 / (GRID * GRID) as f32 * 255.0) as u8;
            let i = ((y * size + x) * 4) as usize;
            // White, with the coverage in alpha: the drawing tints it.
            out[i] = 255;
            out[i + 1] = 255;
            out[i + 2] = 255;
            out[i + 3] = a;
        }
    }
    out
}

#[cfg(test)]
mod glyph_tests {
    use super::*;

    /// Coverage of the glyph inside a box, as a fraction, for asking where the ink is.
    fn ink(image: &[u8], size: u32, x0: f32, x1: f32, y0: f32, y1: f32) -> f32 {
        let mut sum = 0.0;
        let mut count = 0.0;
        for y in 0..size {
            for x in 0..size {
                let px = x as f32 / size as f32;
                let py = y as f32 / size as f32;
                if px >= x0 && px < x1 && py >= y0 && py < y1 {
                    sum += image[((y * size + x) * 4 + 3) as usize] as f32 / 255.0;
                    count += 1.0;
                }
            }
        }
        if count > 0.0 {
            sum / count
        } else {
            0.0
        }
    }

    #[test]
    fn the_speaker_has_a_body_on_the_left_and_waves_on_the_right() {
        // Not a picture test -- it asserts the thing is the shape of a speaker rather than a
        // blob, which is what would be left if the arithmetic were wrong in a way that still
        // produced ink.
        let g = speaker_glyph_image(64, false);
        let body = ink(&g, 64, 0.20, 0.36, 0.42, 0.58);
        let cone = ink(&g, 64, 0.40, 0.52, 0.30, 0.70);
        let waves = ink(&g, 64, 0.62, 0.90, 0.35, 0.65);
        let above = ink(&g, 64, 0.20, 0.36, 0.02, 0.18);
        assert!(body > 0.9, "the body is not solid: {body}");
        assert!(cone > 0.5, "the cone is missing: {cone}");
        assert!(waves > 0.05, "there are no waves: {waves}");
        assert!(above < 0.02, "there is ink above the body: {above}");
    }

    #[test]
    fn the_muted_speaker_keeps_its_body_and_loses_its_waves() {
        // The two have to read as the same object in two states, or the button appears to
        // change into something else when pressed.
        let on = speaker_glyph_image(64, false);
        let off = speaker_glyph_image(64, true);
        let body = |g: &[u8]| ink(g, 64, 0.20, 0.36, 0.42, 0.58);
        assert!((body(&on) - body(&off)).abs() < 0.02, "the body moved");
        // The cross sits where the near wave was, so compare the far one, which only the
        // sounding glyph reaches.
        let far = |g: &[u8]| ink(g, 64, 0.80, 0.95, 0.36, 0.64);
        assert!(
            far(&on) > far(&off) + 0.03,
            "muting did not remove the waves"
        );
    }

    #[test]
    fn the_glyph_stays_inside_its_own_square() {
        // It is drawn into a round disc, so anything reaching the corners is clipped by the
        // glass rather than by the design.
        for muted in [false, true] {
            let g = speaker_glyph_image(64, muted);
            for edge in [
                ink(&g, 64, 0.0, 0.04, 0.0, 1.0),
                ink(&g, 64, 0.96, 1.0, 0.0, 1.0),
                ink(&g, 64, 0.0, 1.0, 0.0, 0.04),
                ink(&g, 64, 0.0, 1.0, 0.96, 1.0),
            ] {
                assert!(edge < 0.01, "muted={muted}: ink at the very edge: {edge}");
            }
        }
    }

    #[test]
    #[ignore = "writes a picture to look at rather than asserting anything"]
    fn draw_the_window_menu_glyphs() {
        // Side by side, as large as on a row and larger, on the menu's own dark glass.
        let glyphs = [screen_glyph_image(256), link_glyph_image(256), record_glyph_image(256)];
        let (w, h) = (256 * glyphs.len() as u32, 256u32);
        let mut flat = vec![0u8; (w * h * 3) as usize];
        for (n, g) in glyphs.iter().enumerate() {
            for y in 0..256u32 {
                for x in 0..256u32 {
                    let a = g[((y * 256 + x) * 4 + 3) as usize] as f32 / 255.0;
                    let at = ((y * w + n as u32 * 256 + x) * 3) as usize;
                    for (c, base) in [13.0f32, 18.0, 28.0].into_iter().enumerate() {
                        flat[at + c] = (base + a * (235.0 - base)) as u8;
                    }
                }
            }
        }
        let path = std::env::temp_dir().join("window-menu-glyphs.png");
        image::save_buffer(&path, &flat, w, h, image::ColorType::Rgb8).unwrap();
        println!("wrote {}", path.display());
    }

    #[test]
    #[ignore = "writes a picture to look at rather than asserting anything"]
    fn draw_the_speaker_glyphs() {
        for (name, muted) in [("speaker-on", false), ("speaker-off", true)] {
            let g = speaker_glyph_image(256, muted);
            // On a mid grey, because the glyph is white and its alpha is the whole shape.
            let mut flat = vec![0u8; 256 * 256 * 3];
            for i in 0..256 * 256 {
                let a = g[i * 4 + 3] as f32 / 255.0;
                for c in 0..3 {
                    flat[i * 3 + c] = (60.0 + a * 195.0) as u8;
                }
            }
            let path = format!("/tmp/{name}.png");
            image::save_buffer(&path, &flat, 256, 256, image::ColorType::Rgb8).unwrap();
            println!("wrote {path}");
        }
    }
}

/// A short horizontal bar, a little below the middle: the hide button's "put it away".
fn hide_glyph_image(size: u32) -> Vec<u8> {
    let mut out = vec![0u8; (size * size * 4) as usize];
    let centre = (size as f32 - 1.0) * 0.5;
    let radius = centre;
    let (half_stroke, reach, drop) = (0.10f32, 0.80f32, 0.28f32);
    let feather = 1.5 / radius;
    for y in 0..size {
        for x in 0..size {
            let dx = (x as f32 - centre) / radius;
            let dy = (y as f32 - centre) / radius - drop;
            // Distance to a segment with round ends.
            let beyond = (dx.abs() - reach).max(0.0);
            let d = (beyond * beyond + dy * dy).sqrt();
            let a = (1.0 - (d - half_stroke) / feather).clamp(0.0, 1.0);
            if a <= 0.0 {
                continue;
            }
            let i = ((y * size + x) * 4) as usize;
            out[i] = 255;
            out[i + 1] = 255;
            out[i + 2] = 255;
            out[i + 3] = (a * 255.0) as u8;
        }
    }
    out
}

/// A small picture sitting in the corner of a larger one: the pin button's "keep this on the
/// glass".
fn pin_glyph_image(size: u32) -> Vec<u8> {
    let mut out = vec![0u8; (size * size * 4) as usize];
    let centre = (size as f32 - 1.0) * 0.5;
    let radius = centre;
    let feather = 1.5 / radius;
    // Distance to a rectangle's outline, and to its inside, both from the signed distance of a
    // box: `half` is the half extent, `at` its centre.
    let sd_box = |x: f32, y: f32, at: (f32, f32), half: (f32, f32)| {
        let (dx, dy) = ((x - at.0).abs() - half.0, (y - at.1).abs() - half.1);
        (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() + dx.max(dy).min(0.0)
    };
    for y in 0..size {
        for x in 0..size {
            let fx = (x as f32 - centre) / radius;
            let fy = (y as f32 - centre) / radius;
            // The outer picture: an outline. The inner: a filled block in its lower right.
            let outer = sd_box(fx, fy, (0.0, 0.0), (0.86, 0.62)).abs() - 0.075;
            let inner = sd_box(fx, fy, (0.30, 0.20), (0.36, 0.26));
            let a = [outer, inner]
                .into_iter()
                .map(|d| (1.0 - d / feather).clamp(0.0, 1.0))
                .fold(0.0f32, f32::max);
            if a <= 0.0 {
                continue;
            }
            let i = ((y * size + x) * 4) as usize;
            out[i] = 255;
            out[i + 1] = 255;
            out[i + 2] = 255;
            out[i + 3] = (a * 255.0) as u8;
        }
    }
    out
}

/// **A window's own size in the pixels its application drew**: the part of its buffer that is
/// the window, and of a surface with a picture for each eye, the left eye's part. What a picture
/// of the window alone is as large as.
pub fn window_picture_size(window: &WindowQuad) -> (u32, u32) {
    let rect = window.xr.eye_rect_within(window.crop, true);
    let across = ((rect[1] - rect[0]).abs() * window.buffer.0 as f32).round() as u32;
    let down = ((rect[3] - rect[2]).abs() * window.buffer.1 as f32).round() as u32;
    (across.max(1), down.max(1))
}

/// Every word a window's own menu can say (`spatiand_shell::window_menu::rows`).
const WINDOW_MENU_WORDS: [&str; 9] = [
    "Pin to the glass",
    "Unpin",
    "Hide",
    "Screenshot",
    "Record",
    "Stop recording",
    "Show on screen",
    "Take off the screen",
    spatiand_shell::LINK_ON_HOST,
];

/// A white sign from a signed distance: `d(x, y)` in units of the picture's half side, negative
/// inside, `x` rightwards and `y` downwards from its middle.
fn glyph_from(size: u32, d: impl Fn(f32, f32) -> f32) -> Vec<u8> {
    let mut out = vec![0u8; (size * size * 4) as usize];
    let centre = (size as f32 - 1.0) * 0.5;
    let feather = 1.5 / centre;
    for y in 0..size {
        for x in 0..size {
            let a = (1.0 - d((x as f32 - centre) / centre, (y as f32 - centre) / centre) / feather).clamp(0.0, 1.0);
            if a > 0.0 {
                let i = ((y * size + x) * 4) as usize;
                out[i..i + 3].fill(255);
                out[i + 3] = (a * 255.0) as u8;
            }
        }
    }
    out
}

/// The signed distance to a box of half extent `half` about `at`, its corners rounded by `r`.
fn sd_box(x: f32, y: f32, at: (f32, f32), half: (f32, f32), r: f32) -> f32 {
    let (dx, dy) = ((x - at.0).abs() - (half.0 - r), (y - at.1).abs() - (half.1 - r));
    (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() + dx.max(dy).min(0.0) - r
}

/// A camera: a body with a bump on its top and a lens that is a ring. "A picture of this."
fn camera_glyph_image(size: u32) -> Vec<u8> {
    glyph_from(size, |x, y| {
        let body = sd_box(x, y, (0.0, 0.12), (0.88, 0.58), 0.16).min(sd_box(x, y, (0.0, -0.52), (0.34, 0.20), 0.08));
        // The lens is cut out of the body, and a dot left in its middle.
        let lens = (x * x + (y - 0.12) * (y - 0.12)).sqrt();
        body.max(0.36 - lens).min(lens - 0.17)
    })
}

/// A recording: a dot in a ring.
fn record_glyph_image(size: u32) -> Vec<u8> {
    glyph_from(size, |x, y| {
        let r = (x * x + y * y).sqrt();
        (r - 0.42).min((r - 0.80).abs() - 0.085)
    })
}

/// A screen on its foot: the device's own, which a window can be shown on.
fn screen_glyph_image(size: u32) -> Vec<u8> {
    glyph_from(size, |x, y| {
        let panel = sd_box(x, y, (0.0, -0.16), (0.88, 0.56), 0.10).abs() - 0.075;
        panel.min(sd_box(x, y, (0.0, 0.56), (0.09, 0.16), 0.0)).min(sd_box(x, y, (0.0, 0.76), (0.42, 0.075), 0.07))
    })
}

/// A box with an arrow leaving it by its open corner: "open this elsewhere" -- a host's link, on
/// its computer instead.
fn link_glyph_image(size: u32) -> Vec<u8> {
    // The distance to a segment from `a` to `b`.
    let segment = |x: f32, y: f32, a: (f32, f32), b: (f32, f32)| {
        let (px, py, bx, by) = (x - a.0, y - a.1, b.0 - a.0, b.1 - a.1);
        let h = ((px * bx + py * by) / (bx * bx + by * by)).clamp(0.0, 1.0);
        ((px - bx * h).powi(2) + (py - by * h).powi(2)).sqrt()
    };
    glyph_from(size, |x, y| {
        let stroke = 0.075;
        // The box, its top right corner left open for the arrow to leave by.
        let outline = sd_box(x, y, (-0.14, 0.14), (0.70, 0.70), 0.16).abs() - stroke;
        let corner = (0.02 - x).max(y + 0.02);
        let box_ = outline.max(-corner);
        // The arrow, from the box's middle out past its corner, and its head.
        let tip = (0.80, -0.80);
        let shaft = segment(x, y, (-0.12, 0.12), tip) - stroke;
        let head = segment(x, y, tip, (0.26, -0.80)).min(segment(x, y, tip, (0.80, -0.26))) - stroke;
        box_.min(shaft).min(head)
    })
}

fn close_glyph_image(size: u32) -> Vec<u8> {
    let mut out = vec![0u8; (size * size * 4) as usize];
    let centre = (size as f32 - 1.0) * 0.5;
    let radius = centre;
    // Half the stroke width, and how far each arm reaches, both as a fraction of the radius.
    let half_stroke = 0.085f32;
    let reach = 0.90f32;
    let feather = 1.5 / radius;
    for y in 0..size {
        for x in 0..size {
            let dx = (x as f32 - centre) / radius;
            let dy = (y as f32 - centre) / radius;
            // Distance to each of the two diagonals, and how far along it the point lies.
            let arm = |across: f32, along: f32| {
                if along.abs() > reach {
                    return 0.0;
                }
                let d = across.abs() * std::f32::consts::FRAC_1_SQRT_2;
                (1.0 - (d - half_stroke) / feather).clamp(0.0, 1.0)
            };
            let a = arm(dx - dy, dx + dy).max(arm(dx + dy, dx - dy));
            if a <= 0.0 {
                continue;
            }
            let i = ((y * size + x) * 4) as usize;
            out[i] = 255;
            out[i + 1] = 255;
            out[i + 2] = 255;
            out[i + 3] = (a * 255.0) as u8;
        }
    }
    out
}

/// The left pad's cursor: a ring with a cross rather than a dot.
///
/// Deliberately a different *shape* as well as a different colour. Two cursors that differ
/// only in hue are hard to tell apart at the edge of vision, which is exactly where the
/// non-dominant one usually is.
fn reticle_image_left(size: u32) -> Vec<u8> {
    let mut out = vec![0u8; (size * size * 4) as usize];
    let centre = (size as f32 - 1.0) * 0.5;
    let radius = centre;
    for y in 0..size {
        for x in 0..size {
            let dx = (x as f32 - centre) / radius;
            let dy = (y as f32 - centre) / radius;
            let r = (dx * dx + dy * dy).sqrt();
            let ring = 1.0 - ((r - 0.78).abs() / 0.12).min(1.0);
            // A cross through the middle, stopping short of the ring so the centre stays open.
            let arm = |along: f32, across: f32| {
                if along.abs() > 0.52 || across.abs() > 0.06 {
                    0.0
                } else {
                    1.0 - (across.abs() / 0.06)
                }
            };
            let cross = arm(dx, dy).max(arm(dy, dx));
            let a = ring.max(cross).clamp(0.0, 1.0).powf(0.8);
            let i = ((y * size + x) * 4) as usize;
            out[i] = 255;
            out[i + 1] = 255;
            out[i + 2] = 255;
            out[i + 3] = (a * 255.0) as u8;
        }
    }
    out
}

/// Build the pointer reticle: a bright dot inside a thin ring.
///
/// A ring rather than a filled disc, so that a small target underneath stays visible through
/// the middle of the cursor. Generated rather than shipped as an asset for the same reason the
/// environment is — nothing to install, nothing to license.
/// The ring of what the assistant points out: a thin bright ring with a soft glow inside and
/// out, and nothing in its middle -- what it is round is to be seen.
fn mark_ring_image(size: u32) -> Vec<u8> {
    let mut out = vec![0u8; (size * size * 4) as usize];
    let centre = (size as f32 - 1.0) * 0.5;
    for y in 0..size {
        for x in 0..size {
            let (dx, dy) = ((x as f32 - centre) / centre, (y as f32 - centre) / centre);
            let r = (dx * dx + dy * dy).sqrt();
            let ring = (1.6 - ((r - 0.80).abs() / 0.06)).clamp(0.0, 1.0);
            let glow = (1.0 - ((r - 0.80).abs() / 0.20).min(1.0)) * 0.35;
            let a = ring.max(glow).clamp(0.0, 1.0);
            let i = ((y * size + x) * 4) as usize;
            out[i..i + 3].copy_from_slice(&[255, 255, 255]);
            out[i + 3] = (a * 255.0) as u8;
        }
    }
    out
}

fn reticle_image(size: u32) -> Vec<u8> {
    let mut out = vec![0u8; (size * size * 4) as usize];
    let centre = (size as f32 - 1.0) * 0.5;
    let radius = centre;
    for y in 0..size {
        for x in 0..size {
            let dx = (x as f32 - centre) / radius;
            let dy = (y as f32 - centre) / radius;
            let r = (dx * dx + dy * dy).sqrt();
            // Ring at ~0.8 of the radius, dot inside 0.22. Both edges are feathered, because
            // a hard edge on something this small crawls badly as the head moves.
            let ring = 1.0 - ((r - 0.78).abs() / 0.12).min(1.0);
            let dot = 1.0 - ((r - 0.0) / 0.24).min(1.0);
            let a = (ring.max(dot)).clamp(0.0, 1.0).powf(0.8);
            let i = ((y * size + x) * 4) as usize;
            out[i] = 255;
            out[i + 1] = 255;
            out[i + 2] = 255;
            out[i + 3] = (a * 255.0) as u8;
        }
    }
    out
}

/// How wide the ring of a mark is in the view, in degrees.
const MARK_RING_DEG: f32 = 3.4;

/// Where the eyes sit for a given head pose.
///
/// The neck model puts them ~10 cm forward and ~7.5 cm above the pivot. Anything cast *from*
/// the head -- the pointer ray above all -- has to start here, or its whole reachable area is
/// offset a couple of degrees and the top of the view becomes unreachable.
pub fn eye_centre(orientation: glam::DQuat, cfg: &spatiand_render::StereoConfig) -> glam::DVec3 {
    orientation * glam::DVec3::new(cfg.neck_forward_m, 0.0, cfg.neck_up_m)
}

/// Import every mapped window's buffer and collect what is needed to draw it.
///
/// Import has to happen outside the draw closure: it needs `&mut renderer`, while drawing
/// holds the GL context. Splitting it this way also means a client that has not committed a
/// buffer yet is simply absent from the list rather than drawn as a black rectangle.
pub fn collect_windows(
    renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
    state: &crate::state::Spatiand,
) -> Vec<WindowQuad> {
    use smithay::backend::renderer::utils::{import_surface_tree, with_renderer_surface_state};
    use smithay::backend::renderer::{Renderer, Texture};

    let mut out = Vec::new();
    let_go_of_pictures(renderer);
    let windows: Vec<smithay::desktop::Window> = state.space.elements().cloned().collect();
    // Which window X11 menus belong to. Worked out once: it is a property of the session, not
    // of the window being drawn.
    let menu_host = state.x11_menu_host();
    for window in windows {
        // Whichever protocol the window speaks. An X11 window has no xdg toplevel, and asking
        // only for one silently skipped every X11 window: they launched, appeared in the
        // window count, took a place in the room, and were never drawn. `WaylandFocus` is the
        // accessor that does not care -- XWayland gives each of its windows a wl_surface like
        // anything else, which is the whole reason the rest of the compositor can ignore the
        // difference.
        use smithay::wayland::seat::WaylandFocus;
        let Some(surface) = window.wl_surface().map(|s| s.into_owned()) else {
            // An X11 window whose surface has not been associated yet. It arrives a moment
            // later, and the next frame will draw it.
            continue;
        };
        // The inside of another window's place is drawn as part of that window, below.
        if crate::embed::is_guest(state, &surface) {
            continue;
        }
        if let Err(e) = import_surface_tree(renderer, &surface) {
            // Reported once per window rather than once per frame. A window that never draws
            // is one of the hardest things to diagnose from the outside -- it runs, it counts,
            // it takes a place in the room, and nothing says why it is not there -- so the
            // reason is worth saying out loud the first time.
            if note_once(0, &surface) {
                log::warn!(
                    "a window has a surface but nothing to draw from it: {e} ({})",
                    state.title_of(&window).unwrap_or_else(|| "untitled".into())
                );
            }
            continue;
        }
        let context = renderer.context_id();
        let imported = with_renderer_surface_state(&surface, |st| {
            let texture = st.texture::<smithay::backend::renderer::gles::GlesTexture>(context)?;
            let (size, crop) = shape_of(st)?;
            Some((texture.tex_id(), size, crop, (texture.width(), texture.height())))
        })
        .flatten();
        let Some((texture, (width, height), crop, buffer)) = imported else {
            // Mapped but nothing committed yet. Normal for the first frames after a launch --
            // and not normal at all if it never stops, which is why it is said once.
            if note_once(1, &surface) {
                log::info!(
                    "a window has a surface but has committed nothing to draw yet ({})",
                    state.title_of(&window).unwrap_or_else(|| "untitled".into())
                );
            }
            continue;
        };
        // On Android a remote window's buffer is a placeholder, and its picture is the one its
        // decoder has; see `spatiand_video::android`.
        #[cfg(target_os = "android")]
        let texture = crate::android::remote_video::substitute(renderer, &surface, texture);
        #[cfg(target_os = "macos")]
        let texture = crate::mac::remote_video::substitute(renderer, &surface, texture);
        // A picture the GPU only samples (a hardware decoder's), as the room's own external image.
        let (texture, external) = client_picture(renderer, &surface, texture);
        // And the part of that picture which is the window: a capture hands over a picture
        // bigger than a window that has shrunk, with the window in its corner.
        #[cfg(target_os = "macos")]
        let crop = crate::mac::remote_video::crop_of(&surface).unwrap_or(crop);
        // And while one is being resized, the shape it is being dragged to: the real window
        // follows when the drag stops, and its picture is stretched until then.
        #[cfg(target_os = "macos")]
        let (width, height) = crate::mac::shape_while_resizing(&surface, (width, height));
        // A surface that has become the environment is not also a panel in it. Asked through
        // `is_environment` rather than by listing layers: the list here once said "the two
        // panoramas", and the day a third kind of room arrived it would have been drawn twice.
        if crate::xr::state_of(&surface).is_environment() {
            continue;
        }
        // Put away with the hide button. Left out here rather than faded, so there is nothing
        // to draw and nothing to point at -- the same list feeds both -- while the application
        // itself carries on, sound and all.
        if state.layout.is_hidden(&window) {
            continue;
        }
        // The window, where its surface is more than its window: see `window_part`.
        let whole = ((width, height), crop);
        let (origin, (width, height), crop) = window_part(&surface, (width, height), crop);
        let Some(placement) = state.layout.get(&window) else {
            // In the space but with nowhere to be. An X11 window adopted before its placement
            // existed would sit here silently for the rest of the session.
            if note_once(2, &surface) {
                log::warn!(
                    "a window has no place in the room, so it is not drawn ({})",
                    state.title_of(&window).unwrap_or_else(|| "untitled".into())
                );
            }
            continue;
        };

        // Its subsurfaces, under its menus. Importing the toplevel's tree gives them textures, but
        // only the toplevel's own was drawn, and nothing pointed at them: every bubble Chromium
        // shows is one -- the profile menu, the address bar's suggestions, a login field's list,
        // a permission's question -- and all of them opened unseen.
        let mut popups = Vec::new();
        // What of its own surface hangs beside the window (`set_beside`): under everything
        // else of its, as the same picture. A menu of the Mac's own keeps what alpha it has --
        // its round corners -- where the picture has any; a host's picture has none.
        #[cfg(target_os = "macos")]
        let beside_opaque = !crate::mac::remote_video::clear_of(&surface);
        #[cfg(not(target_os = "macos"))]
        let beside_opaque = true;
        for (offset, pixels, crop, within) in beside_parts(&crate::xr::beside_of(&surface), whole.0, whole.1, (origin, (width, height))) {
            let crop = inset(crop, (buffer.0 as u32, buffer.1 as u32));
            popups.push(PopupQuad { surface: surface.clone(), texture, external, offset, pixels, crop, opaque: beside_opaque, input: None, within });
        }
        push_subsurfaces(renderer, &surface, (-origin.0, -origin.1), &mut popups);

        // The windows inside its places (`crate::embed`), over its own picture and under its
        // menus: drawn and pointed at in its pixels, as a menu is.
        push_guests(renderer, state, &surface, origin, &mut popups);

        // Menus, dropdowns and submenus, in the order the client stacked them.
        push_popups(renderer, &surface, (0, 0), &mut popups);

        // The same treatment for an X11 application's menus, which are not popups as far as
        // the protocol is concerned -- they are separate top-level windows that X has asked
        // nobody to manage. Placing them on the parent's surface at the coordinates X gave
        // them is what makes a menu look like a menu instead of a second window.
        if menu_host.as_ref() == Some(&window) {
            let origin = window
                .x11_surface()
                .map(|x| x.geometry().loc)
                .unwrap_or_default();
            for x11 in &state.x11_popups {
                let Some(popup_surface) = x11.wl_surface() else {
                    continue;
                };
                if let Err(e) = import_surface_tree(renderer, &popup_surface) {
                    if note_once(3, &popup_surface) {
                        log::warn!("an X11 menu has a surface but nothing to draw from it: {e}");
                    }
                    continue;
                }
                let imported = with_renderer_surface_state(&popup_surface, |st| {
                    let t = st.texture::<smithay::backend::renderer::gles::GlesTexture>(
                        renderer.context_id(),
                    )?;
                    let ((pw, ph), crop) = shape_of(st)?;
                    Some((t.tex_id(), pw, ph, crop, has_no_alpha(t)))
                })
                .flatten();
                let Some((texture, pw, ph, crop, opaque)) = imported else {
                    if note_once(4, &popup_surface) {
                        log::info!("an X11 menu is open but has committed nothing to draw yet");
                    }
                    continue;
                };
                let (texture, external) = client_picture(renderer, &popup_surface, texture);
                let loc = x11.geometry().loc;
                if note_once(5, &popup_surface) {
                    log::info!(
                        "X11 menu {pw}x{ph} at ({}, {}), host origin ({}, {})",
                        loc.x,
                        loc.y,
                        origin.x,
                        origin.y
                    );
                }
                // One the size of the window it is on is not a menu but the window's own
                // picture -- Wine draws a game into one -- and belongs exactly over it,
                // wherever on its imagined screen the application thinks its window is. Drawn
                // where X said, a game sat a title bar's height low with a black band above.
                let covers = (pw as i32 - width as i32).abs() <= 2 && (ph as i32 - height as i32).abs() <= 2;
                let offset = if covers { (0, 0) } else { (loc.x - origin.x, loc.y - origin.y) };
                popups.push(PopupQuad {
                    surface: popup_surface,
                    texture,
                    external,
                    offset,
                    pixels: (pw, ph),
                    crop,
                    opaque,
                    input: None,
                    within: (0, 0),
                });
            }
        }

        // What the client actually committed, which need not be what it was offered: a
        // fullscreen-shaped application sizes itself from the output it can see, and the
        // difference between the two is exactly the kind of thing that shows up as a window
        // whose contents do not fit it.
        //
        // Both sizes when they differ, because that is the viewport (or a buffer scale) doing
        // its job -- and "the window is the wrong shape" is otherwise a guess about which of
        // the two numbers was used.
        if note_surface_size(&surface, (width, height)) {
            let title = state.title_of(&window).unwrap_or_else(|| "untitled".into());
            if buffer == (width, height) {
                log::info!("window surface is {width}x{height} ({title})");
            } else {
                log::info!(
                    "window surface is {width}x{height}, from a {}x{} buffer ({title})",
                    buffer.0,
                    buffer.1
                );
            }
        }
        let xr = crate::xr::state_of(&surface);
        out.push(WindowQuad {
            window: window.clone(),
            surface: surface.clone(),
            texture,
            external,
            pixels: (width, height),
            origin,
            buffer: (buffer.0 as u32, buffer.1 as u32),
            crop,
            placement,
            focused: state.layout.is_focused(&window),
            // Both are filled in by the backend once it has a renderer to build textures with
            // and a pointer to test against.
            title: None,
            icon: None,
            close_hot: false,
            more_hot: false,
            // The pin is known here; a recording and the screen are the loop's to add.
            mark: placement.pip.then_some(spatiand_shell::WindowAction::Pin),
            mark_hot: false,
            more_open: false,
            on_screen: false,
            id: state.layout.id_of(&window),
            aimed: false,
            // Both filled in by the backend, which is where the audio engine lives.
            sound: None,
            mute_hot: false,
            // A Mac application's, on every platform: see `remote::menu`.
            has_menu: !placement.pip && crate::remote::menu::window_has_menu(state, &window),
            menu_hot: false,
            popups,
            xr,
            fade: crate::xr::fade_of(&surface, &state.attention),
        });
    }
    // Windows pinned to the glass are put where the head says, now, from the pose the eyes are
    // about to be built from. See `crate::pip`.
    if let Some((head, view)) = &state.pip_head {
        crate::pip::lock(&mut out, state.pip, &state.layout, *head, view);
    }
    out
}

/// The part of a toplevel's surface that is its window: where it starts in the surface, its
/// size, and which part of the texture it is (as `crop` is the surface's). From the client's
/// xdg window geometry, which says exactly this.
///
/// A client that draws its own frame draws its shadow outside its window, in pixels it leaves
/// clear, and says where its window is so that nothing takes the shadow for part of it. Windows
/// here are drawn opaque, so taken whole, Chromium's shadow -- 16 pixels each side, 10 above and
/// 32 below a 1280x800 window -- was a black border round every SpatiMesh window on the Beam Pro
/// (owner's screenshot, 2026-11-09). Its shape, the pointer's coordinates in it, the size a
/// resize asks for (which the protocol measures in this, not in the surface) and where its menus
/// sit all come from this part alone now.
///
/// The whole surface where no geometry is set, as for every X11 window, or where it is not
/// inside the surface: the protocol allows a window bigger than its picture, and there is nothing
/// to draw there.
fn window_part(
    surface: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
    size: (u32, u32),
    crop: [f32; 4],
) -> ((i32, i32), (u32, u32), [f32; 4]) {
    use smithay::wayland::compositor::with_states;
    use smithay::wayland::shell::xdg::SurfaceCachedState;
    let geometry = with_states(surface, |states| states.cached_state.get::<SurfaceCachedState>().current().geometry);
    window_part_of(geometry.map(|g| (g.loc.x, g.loc.y, g.size.w, g.size.h)), size, crop)
}

/// A part of a texture, `crop`, drawn from the middle of its outermost pixels: half a pixel of
/// the `buffer` in from each edge, whichever way it runs. What lies just outside a part of a
/// picture is not the part's, and a stretched edge would take some of it on.
fn inset(crop: [f32; 4], buffer: (u32, u32)) -> [f32; 4] {
    let [u0, u1, v0, v1] = crop;
    let du = (0.5 / buffer.0.max(1) as f32).min((u1 - u0).abs() * 0.25) * (u1 - u0).signum();
    let dv = (0.5 / buffer.1.max(1) as f32).min((v1 - v0).abs() * 0.25) * (v1 - v0).signum();
    [u0 + du, u1 - du, v0 + dv, v1 - dv]
}

/// The size of a surface's window, for how big it is in the room: the surface's own, `size`,
/// but for a surface that says what hangs beside its window (`set_beside`), whose window is the
/// part its geometry says -- or the window grew in the room by all that hung beside it.
///
/// Only those: an application that says a geometry for its shadow (Chromium) has been sized by
/// its whole surface since it was first shown, a few pixels in a thousand, and stays so.
pub fn window_size(surface: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface, size: (i32, i32)) -> (i32, i32) {
    if !crate::xr::says_beside(surface) || size.0 <= 0 || size.1 <= 0 {
        return size;
    }
    let (_, (w, h), _) = window_part(surface, (size.0 as u32, size.1 as u32), [0.0, 1.0, 0.0, 1.0]);
    (w as i32, h as i32)
}

/// [`window_part`]'s arithmetic, on its own: `geometry` as `(x, y, w, h)`.
fn window_part_of(geometry: Option<(i32, i32, i32, i32)>, size: (u32, u32), crop: [f32; 4]) -> ((i32, i32), (u32, u32), [f32; 4]) {
    let whole = ((0, 0), size, crop);
    let Some((x, y, w, h)) = geometry else {
        return whole;
    };
    let (sw, sh) = (size.0 as i32, size.1 as i32);
    if w <= 0 || h <= 0 || x < 0 || y < 0 || x + w > sw || y + h > sh || (x, y, w, h) == (0, 0, sw, sh) {
        return whole;
    }
    let [u0, u1, v0, v1] = crop;
    let u = |at: i32| u0 + (u1 - u0) * at as f32 / sw as f32;
    let v = |at: i32| v0 + (v1 - v0) * at as f32 / sh as f32;
    ((x, y), (w as u32, h as u32), [u(x), u(x + w), v(y), v(y + h)])
}

/// What of a window's surface hangs beside the window (`spatiand_xr_surface_v1.set_beside`), as
/// what a quad for each needs: where it starts in the window's pixels (below nought to the left
/// of the window and above it), its size, which part of the texture it is, and where it starts
/// in the surface -- which is what the pointer on it is told from.
///
/// `rects` are the surface's own; `size` and `crop` are the whole surface's, and `window` the
/// window's part of it (where it starts, and its size). Each is cut to the surface, and one
/// that is wholly inside the window is left out: it is the window's picture already.
fn beside_parts(
    rects: &[(i32, i32, i32, i32)],
    size: (u32, u32),
    crop: [f32; 4],
    window: ((i32, i32), (u32, u32)),
) -> Vec<((i32, i32), (u32, u32), [f32; 4], (i32, i32))> {
    let (sw, sh) = (size.0 as i32, size.1 as i32);
    let ((ox, oy), (ww, wh)) = (window.0, (window.1 .0 as i32, window.1 .1 as i32));
    let [u0, u1, v0, v1] = crop;
    let u = |at: i32| u0 + (u1 - u0) * at as f32 / sw.max(1) as f32;
    let v = |at: i32| v0 + (v1 - v0) * at as f32 / sh.max(1) as f32;
    rects
        .iter()
        .filter_map(|&(x, y, w, h)| {
            let (left, top) = (x.max(0), y.max(0));
            let (right, bottom) = (x.saturating_add(w).min(sw), y.saturating_add(h).min(sh));
            if right <= left || bottom <= top {
                return None;
            }
            if left >= ox && top >= oy && right <= ox + ww && bottom <= oy + wh {
                return None;
            }
            Some((
                (left - ox, top - oy),
                ((right - left) as u32, (bottom - top) as u32),
                [u(left), u(right), v(top), v(bottom)],
                (left, top),
            ))
        })
        .collect()
}

/// `parent`'s subsurfaces and theirs, at `origin` in the window's pixels, as quads like its menus':
/// the same drawing, and the same pointing, as each gets the pointer in its own coordinates. A
/// subsurface with nothing committed is left out until it has something to show.
/// A surface's menus, dropdowns and submenus, placed from `base`: where the surface's window starts
/// in the pixels of the window being drawn -- nothing for the window's own, the place's corner for
/// the window inside a place.
fn push_popups(
    renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
    surface: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
    base: (i32, i32),
    popups: &mut Vec<PopupQuad>,
) {
    use smithay::backend::renderer::utils::{import_surface_tree, with_renderer_surface_state};
    use smithay::backend::renderer::Renderer;
    // Menus, dropdowns and submenus, in the order the client stacked them. Each is its own
    // surface with its own buffer -- importing the toplevel's tree does not reach them,
    // which is why a window whose menu was open still drew as if it were not.
    let listed: Vec<_> = smithay::desktop::PopupManager::popups_for_surface(surface).collect();
    for (popup, offset) in nearest_last(listed, |(popup, _)| popup.wl_surface().clone(), |(popup, _)| match popup {
        smithay::desktop::PopupKind::Xdg(menu) => menu.get_parent_surface(),
        smithay::desktop::PopupKind::InputMethod(menu) => menu.get_parent().map(|parent| parent.surface.clone()),
    }) {
        let popup_surface = popup.wl_surface().clone();
        // Said out loud, once per menu, for the same reason the window's three failures
        // are: a menu that does not appear is indistinguishable from a menu the
        // application never opened, and the difference is the whole diagnosis.
        if let Err(e) = import_surface_tree(renderer, &popup_surface) {
            if note_once(3, &popup_surface) {
                log::warn!("a menu has a surface but nothing to draw from it: {e}");
            }
            continue;
        }
        let imported = with_renderer_surface_state(&popup_surface, |st| {
            let t = st.texture::<smithay::backend::renderer::gles::GlesTexture>(
                renderer.context_id(),
            )?;
            let ((pw, ph), crop) = shape_of(st)?;
            Some((t.tex_id(), pw, ph, crop, has_no_alpha(t)))
        })
        .flatten();
        let Some((texture, pw, ph, crop, opaque)) = imported else {
            if note_once(4, &popup_surface) {
                // Whether there is a buffer at all separates the two very different
                // reasons this happens: a client that has not painted yet, and a buffer
                // we failed to make a texture from.
                let buffered = with_renderer_surface_state(&popup_surface, |st| {
                    st.buffer_size().is_some()
                })
                .unwrap_or(false);
                log::info!(
                    "a menu is open but has nothing to draw yet (buffer: {})",
                    if buffered { "yes" } else { "none" }
                );
            }
            continue;
        };
        // `offset` is where the menu's window is from this window's, as the protocol has it;
        // its surface starts that much less where its own window starts in it, as smithay's
        // `Window` places it. Taken as the surface's, a menu of a client drawing its own
        // shadow was off by the shadow (Chromium's: 16 across, 10 down).
        let mine = popup.geometry().loc;
        let offset = (base.0 + offset.x - mine.x, base.1 + offset.y - mine.y);
        if note_once(5, &popup_surface) {
            log::info!("menu {pw}x{ph} at ({}, {})", offset.0, offset.1);
        }
        // A menu drawn by an application's GPU is a placeholder too, as its window is.
        #[cfg(target_os = "macos")]
        let texture = crate::mac::remote_video::substitute(renderer, &popup_surface, texture);
        let (texture, external) = client_picture(renderer, &popup_surface, texture);
        popups.push(PopupQuad {
            surface: popup_surface.clone(),
            texture,
            external,
            offset,
            pixels: (pw, ph),
            crop,
            opaque,
            input: None,
            within: (0, 0),
        });
        push_subsurfaces(renderer, &popup_surface, offset, popups);
    }
}

/// Menus as smithay lists them, in the order they are drawn: each over the one it hangs from, and
/// of two hanging from the same one the one opened later over the one before it -- the last is drawn
/// nearest and pressed first.
///
/// Smithay lists the earlier of two first, and each after all that hangs from it. (The list used to
/// be turned round, which puts a submenu over its menu and the older of two over the newer: a menu
/// opened beside one still there was under it, drawn and pressed.)
fn nearest_last<T, S: PartialEq>(listed: Vec<T>, surface: impl Fn(&T) -> S, parent: impl Fn(&T) -> Option<S>) -> Vec<T> {
    // Each menu with what hangs from it behind it, and what it hangs from: until that one comes.
    let mut stacks: Vec<(Option<S>, Vec<T>)> = Vec::new();
    for menu in listed {
        let (own, from) = (surface(&menu), parent(&menu));
        let mut stack = vec![menu];
        for (of, over) in std::mem::take(&mut stacks) {
            if of.as_ref() == Some(&own) {
                stack.extend(over);
            } else {
                stacks.push((of, over));
            }
        }
        stacks.push((from, stack));
    }
    stacks.into_iter().flat_map(|(_, stack)| stack).collect()
}

/// The windows inside a window's places (`crate::embed`), each at its place's rectangle -- given
/// in the host surface's coordinates, so from `origin`, where the window starts in its surface --
/// with their subsurfaces and their own menus, which may hang out of the place as any menu may.
fn push_guests(
    renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
    state: &crate::state::Spatiand,
    host: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
    origin: (i32, i32),
    popups: &mut Vec<PopupQuad>,
) {
    use smithay::backend::renderer::utils::{import_surface_tree, with_renderer_surface_state};
    use smithay::backend::renderer::Renderer;
    use smithay::wayland::seat::WaylandFocus;
    for (rect, guest) in crate::embed::guests_of(state, host) {
        if import_surface_tree(renderer, &guest).is_err() {
            continue;
        }
        let imported = with_renderer_surface_state(&guest, |st| {
            let t = st.texture::<smithay::backend::renderer::gles::GlesTexture>(renderer.context_id())?;
            let ((pw, ph), crop) = shape_of(st)?;
            Some((t.tex_id(), pw, ph, crop, has_no_alpha(t)))
        })
        .flatten();
        // Nothing drawn yet: the place shows the host's own picture until it is.
        let Some((texture, pw, ph, crop, opaque)) = imported else {
            continue;
        };
        // Where its window starts in its surface, which a client drawing a shadow moves, as a
        // menu's does.
        let geometry = state
            .space
            .elements()
            .find(|w| w.wl_surface().is_some_and(|s| *s == guest))
            .map(|w| w.geometry().loc)
            .unwrap_or_default();
        let corner = (rect.x - origin.0, rect.y - origin.1);
        let offset = (corner.0 - geometry.x, corner.1 - geometry.y);
        #[cfg(target_os = "macos")]
        let texture = crate::mac::remote_video::substitute(renderer, &guest, texture);
        let (texture, external) = client_picture(renderer, &guest, texture);
        popups.push(PopupQuad { surface: guest.clone(), texture, external, offset, pixels: (pw, ph), crop, opaque, input: None, within: (0, 0) });
        push_subsurfaces(renderer, &guest, offset, popups);
        push_popups(renderer, &guest, corner, popups);
    }
}

fn push_subsurfaces(
    renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
    parent: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
    origin: (i32, i32),
    out: &mut Vec<PopupQuad>,
) {
    use smithay::backend::renderer::utils::with_renderer_surface_state;
    use smithay::backend::renderer::Renderer;
    use smithay::wayland::compositor::{get_children, with_states, SubsurfaceCachedState, SurfaceAttributes};
    let context = renderer.context_id();
    for child in get_children(parent) {
        let (location, input) = with_states(&child, |states| {
            let location = states.cached_state.get::<SubsurfaceCachedState>().current().location;
            let input = states.cached_state.get::<SurfaceAttributes>().current().input_region.clone();
            (location, input)
        });
        let at = (origin.0 + location.x, origin.1 + location.y);
        let imported = with_renderer_surface_state(&child, |st| {
            let t = st.texture::<smithay::backend::renderer::gles::GlesTexture>(context.clone())?;
            let ((pw, ph), crop) = shape_of(st)?;
            Some((t.tex_id(), pw, ph, crop, has_no_alpha(t)))
        })
        .flatten();
        if let Some((texture, pw, ph, crop, opaque)) = imported {
            // On the Mac what an application's GPU drew is not in its buffer: the buffer is a
            // placeholder naming the picture, as its window's is (`collect_windows`), and every
            // surface of the application has its own. Swapped in only for the window, every
            // bubble and menu of SpatiMesh's was a clear rectangle: there, and unseen.
            #[cfg(target_os = "macos")]
            let texture = crate::mac::remote_video::substitute(renderer, &child, texture);
            let (texture, external) = client_picture(renderer, &child, texture);
            out.push(PopupQuad { surface: child.clone(), texture, external, offset: at, pixels: (pw, ph), crop, opaque, input, within: (0, 0) });
        }
        push_subsurfaces(renderer, &child, at, out);
    }
}

/// A surface's logical size, and which part of its buffer it shows.
///
/// `None` until the surface has a buffer. The size is Smithay's `surface_size`, which is the
/// viewport's destination when there is one and otherwise the buffer's size divided by its
/// scale; the crop is the viewport's source rectangle, or the whole buffer.
fn shape_of(
    st: &smithay::backend::renderer::utils::RendererSurfaceState,
) -> Option<((u32, u32), [f32; 4])> {
    let size = st.surface_size()?;
    let buffer = st.buffer_size()?;
    let crop = st
        .view()
        .map(|v| {
            crate::xr::crop_rect(
                (v.src.loc.x, v.src.loc.y, v.src.size.w, v.src.size.h),
                (buffer.w as f64, buffer.h as f64),
            )
        })
        .unwrap_or([0.0, 1.0, 0.0, 1.0]);
    Some(((size.w.max(1) as u32, size.h.max(1) as u32), crop))
}

/// Whether a texture's alpha channel means anything.
///
/// `GlesTexture::format` reports the *opaque* variant of the format -- `Xrgb8888` rather than
/// `Argb8888` -- when the buffer it came from has no alpha channel, which is Smithay's way of
/// saying "those eight bits are padding". Blending against padding is how a video ends up
/// see-through.
fn has_no_alpha(texture: &smithay::backend::renderer::gles::GlesTexture) -> bool {
    use smithay::backend::allocator::Fourcc;
    use smithay::backend::renderer::Texture;
    matches!(
        texture.format(),
        Some(
            Fourcc::Xrgb8888
                | Fourcc::Xbgr8888
                | Fourcc::Rgbx8888
                | Fourcc::Bgrx8888
                | Fourcc::Xrgb2101010
                | Fourcc::Xbgr2101010
                | Fourcc::Rgbx1010102
                | Fourcc::Bgrx1010102
                | Fourcc::Rgb888
                | Fourcc::Bgr888
                | Fourcc::Rgb565
        )
    )
}

thread_local! {
    /// The room's own imports of clients' pictures it samples as external images
    /// ([`client_picture`]), by the dmabuf each is of -- `None` for one that could not be made one,
    /// so that it is not tried again each frame. The room's loop's own, as the GL context is; let
    /// go of once the dmabuf has gone ([`let_go_of_pictures`]).
    static EXTERNAL: std::cell::RefCell<std::collections::HashMap<smithay::backend::allocator::dmabuf::WeakDmabuf, Option<ExternalPicture>>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

/// One of [`EXTERNAL`]: a texture, the EGL image it is of, the picture's size, and the surface's
/// commit it was last bound at.
#[derive(Clone, Copy)]
struct ExternalPicture {
    texture: u32,
    image: smithay::backend::egl::ffi::egl::types::EGLImage,
    size: (u32, u32),
    bound: smithay::backend::renderer::utils::CommitCounter,
}

/// The size of a picture the room samples as an external image, by its texture: what the quad
/// pipeline's external shader samples by (`crate::gl`). None for any other texture.
pub fn external_size(texture: u32) -> Option<(u32, u32)> {
    EXTERNAL.with(|cache| cache.borrow().values().flatten().find(|own| own.texture == texture).map(|own| own.size))
}

/// Whether a picture in this format is in YUV: what EGL defines only as an external image.
fn is_yuv(code: smithay::backend::allocator::Fourcc) -> bool {
    use smithay::backend::allocator::Fourcc as F;
    matches!(
        code,
        F::Nv12 | F::Nv21 | F::Nv16 | F::Nv61 | F::Nv24 | F::Nv42 | F::P010 | F::P012 | F::P016 | F::P210 | F::Yuv410 | F::Yvu410 | F::Yuv411 | F::Yvu411
            | F::Yuv420 | F::Yvu420 | F::Yuv422 | F::Yvu422 | F::Yuv444 | F::Yvu444 | F::Yuyv | F::Yvyu | F::Uyvy | F::Vyuy | F::Ayuv | F::Xyuv8888
            | F::Y210 | F::Y212 | F::Y216 | F::Y410 | F::Y412 | F::Y416 | F::Vuy888 | F::Vuy101010
    )
}

/// **A surface's picture as the room's drawing samples it**: the texture smithay made of its
/// buffer -- or, for a dmabuf in YUV (a hardware decoder's NV12) or in a format the GPU cannot draw
/// into, the room's own import of it as an external image, and `true`, so that it is drawn by
/// the quad pipeline's external shader.
///
/// smithay imports a dmabuf as an external image only when the GPU cannot draw into its format
/// *with the modifier given*: one given with no modifier (implicit) it makes a 2D texture of
/// whatever its format, and a YUV picture sampled so is its first plane alone -- an NV12 window
/// drawn in shades of red (radeonsi, 2026-12-22). EGL defines a YUV image only as an external
/// one, so every YUV picture is imported here that way. (The proper place for that rule is
/// smithay's own import, with the texture saying what it is -- 0.7's `is_external` is private:
/// upstream, or a patch of ours, would make this import unneeded.)
///
/// **Every other picture is as it was**, by two looks a frame -- whether its buffer is a dmabuf,
/// and in which format -- and so is such a picture where this GL draws no external images
/// (`crate::gl::external_shader`): smithay's texture, said to be external, which the pipeline then
/// draws as it always did, and the assistant is told it cannot be seen as it is. An import is
/// made once for each dmabuf, bound again only when the surface has committed a buffer since (as
/// smithay binds its own again when it imports a buffer that comes back), and let go of with the
/// dmabuf.
pub fn client_picture(
    renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
    surface: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
    texture: u32,
) -> (u32, bool) {
    use smithay::backend::allocator::Buffer;
    use smithay::backend::renderer::utils::with_renderer_surface_state;
    let found = with_renderer_surface_state(surface, |st| {
        let dmabuf = st.buffer().and_then(|b| smithay::wayland::dmabuf::get_dmabuf(b).ok().cloned())?;
        Some((dmabuf, st.current_commit()))
    })
    .flatten();
    let Some((dmabuf, commit)) = found else { return (texture, false) };
    let format = dmabuf.format();
    if !is_yuv(format.code) && renderer.egl_context().dmabuf_render_formats().contains(&format) {
        return (texture, false);
    }
    // No shader to draw it by: smithay's own texture, drawn as it always was. (Built the first
    // time such a picture comes; asked of GL only then.)
    let drawn = if crate::gl::external_tried() {
        crate::gl::draws_external()
    } else {
        renderer.with_context(|gl| unsafe { crate::gl::external_shader(gl) }).unwrap_or(false)
    };
    if !drawn {
        return (texture, true);
    }
    let weak = dmabuf.weak();
    match EXTERNAL.with(|cache| cache.borrow().get(&weak).copied()) {
        // Tried, and not made one: as smithay imported it, said once when it was tried.
        Some(None) => return (texture, false),
        Some(Some(own)) => {
            if own.bound != commit {
                // Bound again, as smithay binds a dmabuf's image again each time the buffer comes
                // back: a driver that copies the picture when it is bound shows the new one.
                let _ = renderer.with_context(|gl| unsafe {
                    gl.BindTexture(ffi::TEXTURE_EXTERNAL_OES, own.texture);
                    gl.EGLImageTargetTexture2DOES(ffi::TEXTURE_EXTERNAL_OES, own.image);
                    gl.BindTexture(ffi::TEXTURE_EXTERNAL_OES, 0);
                });
                EXTERNAL.with(|cache| cache.borrow_mut().insert(weak, Some(ExternalPicture { bound: commit, ..own })));
            }
            return (own.texture, true);
        }
        None => {}
    }
    let image = match renderer.egl_context().display().create_image_from_dmabuf(&dmabuf) {
        Ok(image) => image,
        Err(e) => {
            if note_once(6, surface) {
                log::warn!("a window's picture ({:?}) could not be made an external image ({e}): it is drawn as smithay imported it", format.code);
            }
            EXTERNAL.with(|cache| cache.borrow_mut().insert(weak, None));
            return (texture, false);
        }
    };
    let own = renderer.with_context(|gl| unsafe {
        let mut own = 0;
        gl.GenTextures(1, &mut own);
        gl.BindTexture(ffi::TEXTURE_EXTERNAL_OES, own);
        gl.EGLImageTargetTexture2DOES(ffi::TEXTURE_EXTERNAL_OES, image);
        gl.TexParameteri(ffi::TEXTURE_EXTERNAL_OES, ffi::TEXTURE_MIN_FILTER, ffi::LINEAR as i32);
        gl.TexParameteri(ffi::TEXTURE_EXTERNAL_OES, ffi::TEXTURE_MAG_FILTER, ffi::LINEAR as i32);
        gl.BindTexture(ffi::TEXTURE_EXTERNAL_OES, 0);
        own
    });
    match own {
        Ok(own) => {
            if note_once(7, surface) {
                log::info!("a window's picture is {:?} modifier {:#x}: drawn as an external image", format.code, u64::from(format.modifier));
            }
            let size = dmabuf.size();
            let picture = ExternalPicture { texture: own, image, size: (size.w.max(1) as u32, size.h.max(1) as u32), bound: commit };
            EXTERNAL.with(|cache| cache.borrow_mut().insert(weak, Some(picture)));
            (own, true)
        }
        Err(_) => {
            destroy_image(renderer, image);
            (texture, false)
        }
    }
}

fn destroy_image(renderer: &smithay::backend::renderer::gles::GlesRenderer, image: smithay::backend::egl::ffi::egl::types::EGLImage) {
    // SAFETY: an image this display made, and used by nothing now.
    unsafe {
        smithay::backend::egl::ffi::egl::DestroyImageKHR(**renderer.egl_context().display().get_display_handle(), image);
    }
}

/// The external images of pictures whose dmabufs have gone, let go of: once a frame, with the
/// windows collected -- a look at each import kept, of which there are none but a decoder's.
fn let_go_of_pictures(renderer: &mut smithay::backend::renderer::gles::GlesRenderer) {
    let gone: Vec<ExternalPicture> = EXTERNAL.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.is_empty() {
            return Vec::new();
        }
        let dead: Vec<_> = cache.keys().filter(|weak| weak.is_gone()).cloned().collect();
        dead.iter().filter_map(|weak| cache.remove(weak)).flatten().collect()
    });
    if gone.is_empty() {
        return;
    }
    let _ = renderer.with_context(|gl| unsafe {
        for own in &gone {
            gl.DeleteTextures(1, &own.texture);
        }
    });
    for own in gone {
        destroy_image(renderer, own.image);
    }
}

/// An application's own eye views standing in for the environment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProjectionOverride {
    pub texture: u32,
    /// As a window's ([`WindowQuad::external`]).
    pub external: bool,
    /// Each eye's part of the buffer as `(u0, v0, u1, v1)`, left first.
    pub rects: [(f32, f32, f32, f32); 2],
    /// Each eye's field of view as `XrFovf`: angleLeft, angleRight, angleUp, angleDown.
    pub fov: [[f32; 4]; 2],
    /// The head the picture was drawn for, when the application said (`set_frame_pose`). Without
    /// it the picture is taken to be drawn for the head as it is now.
    pub frame: Option<glam::DQuat>,
}

/// The surface that has become the room by drawing its own eye views, if one has and has drawn.
///
/// Looked for every frame, like [`sky_surface`], and for the same reason: an application that
/// crashes, stops drawing or gives the room up simply stops being found.
///
/// `fov` is the field of view each eye's picture was drawn with. It is the session's own, the
/// numbers every pose it hands out carries, because that is what an application drawing from
/// those poses is told to draw with -- see `crate::pose::eye_fov`.
pub fn projection_surface(
    renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
    state: &crate::state::Spatiand,
    fov: [[f32; 4]; 2],
) -> Option<ProjectionOverride> {
    use smithay::backend::renderer::utils::{import_surface_tree, with_renderer_surface_state};
    use smithay::backend::renderer::Renderer;
    use smithay::wayland::seat::WaylandFocus;
    for window in state.space.elements() {
        let Some(surface) = window.wl_surface().map(|s| s.into_owned()) else {
            continue;
        };
        if !state.is_room(window, &surface) {
            continue;
        }
        let xr = crate::xr::state_of(&surface);
        if import_surface_tree(renderer, &surface).is_err() {
            continue;
        }
        let context = renderer.context_id();
        // Nothing drawn yet is not a reason to give up the room: the buddy's own environment
        // stays until the application actually has a picture.
        let Some((texture, crop)) = with_renderer_surface_state(&surface, |st| {
            let texture = st
                .texture::<smithay::backend::renderer::gles::GlesTexture>(context)?
                .tex_id();
            let (_, crop) = shape_of(st)?;
            Some((texture, crop))
        })
        .flatten() else {
            continue;
        };
        #[cfg(target_os = "android")]
        let texture = crate::android::remote_video::substitute(renderer, &surface, texture);
        #[cfg(target_os = "macos")]
        let texture = crate::mac::remote_video::substitute(renderer, &surface, texture);
        // A picture the GPU only samples, as the room's own external image: as a window's is.
        let (texture, external) = client_picture(renderer, &surface, texture);
        // Client textures arrive with GL's default sampler, which is incomplete without
        // mipmaps and samples as black; see `sky_surface`. Clamped rather than wrapped: an eye
        // view has edges, and wrapping would bleed one eye's picture into the other's. (An
        // external image has its sampler from `client_picture`, and is clamped always.)
        if !(external && crate::gl::draws_external()) {
            let _ = renderer.with_context(|gl| unsafe {
                gl.BindTexture(ffi::TEXTURE_2D, texture);
                gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_MIN_FILTER, ffi::LINEAR as i32);
                gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_MAG_FILTER, ffi::LINEAR as i32);
                gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_WRAP_S, ffi::CLAMP_TO_EDGE as i32);
                gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_WRAP_T, ffi::CLAMP_TO_EDGE as i32);
                gl.BindTexture(ffi::TEXTURE_2D, 0);
            });
        }
        // `eye_rect_within` speaks (u0, u1, v0, v1); the pipeline speaks (u0, v0, u1, v1).
        let rect = |left: bool| {
            let r = xr.eye_rect_within(crop, left);
            (r[0], r[2], r[1], r[3])
        };
        return Some(ProjectionOverride {
            texture,
            external,
            rects: [rect(true), rect(false)],
            fov,
            frame: xr.frame_orientation.map(spatiand_render::openxr::from_openxr),
        });
    }
    None
}

/// How an application has the pointer look over it, on the GPU: [`Scene::set_pointer_shape`].
#[derive(Debug, Clone, Copy)]
pub struct Shape {
    texture: u32,
    size: (u32, u32),
    /// The point of it that points, in its pixels.
    hotspot: (i32, i32),
    /// The ray that moved the pointer there: of two that are aimed, only that one's looks so.
    ray: Ray,
}

/// The shape that the application under the pointer has set for it (`Spatiand::pointer_shape`).
pub fn pointer_shape(
    renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
    state: &crate::state::Spatiand,
    pointers: &crate::pointer::PointerState,
) -> Option<Shape> {
    let (surface, hotspot) = state.pointer_shape.as_ref()?;
    let (ray, _) = pointers.last_aim?;
    let (texture, size) = small_picture(renderer, surface)?;
    Some(Shape { texture, size, hotspot: *hotspot, ray })
}

/// The picture an application gave with what it is dragging ([`Scene::draw_dragged`]), on the
/// GPU, and its size in pixels. Imported each frame, as a window's is.
pub fn dragged_picture(
    renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
    state: &crate::state::Spatiand,
) -> Option<(u32, (u32, u32))> {
    small_picture(renderer, state.drag_icon.as_ref()?)
}

/// What is on a surface that is no window's.
fn small_picture(
    renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
    surface: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
) -> Option<(u32, (u32, u32))> {
    use smithay::backend::renderer::utils::{import_surface_tree, with_renderer_surface_state};
    use smithay::backend::renderer::{Renderer, Texture};
    use smithay::reexports::wayland_server::Resource;
    let surface = Some(surface).filter(|s| s.is_alive())?.clone();
    import_surface_tree(renderer, &surface).ok()?;
    let context = renderer.context_id();
    let (texture, size) = with_renderer_surface_state(&surface, |st| {
        let texture = st.texture::<smithay::backend::renderer::gles::GlesTexture>(context)?;
        let size = texture.size();
        Some((texture.tex_id(), (size.w.max(1) as u32, size.h.max(1) as u32)))
    })
    .flatten()?;
    // A client's texture comes with GL's default sampler, which samples as black without
    // mipmaps; see `sky_surface`.
    let _ = renderer.with_context(|gl| unsafe {
        gl.BindTexture(ffi::TEXTURE_2D, texture);
        gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_MIN_FILTER, ffi::LINEAR as i32);
        gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_MAG_FILTER, ffi::LINEAR as i32);
        gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_WRAP_S, ffi::CLAMP_TO_EDGE as i32);
        gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_WRAP_T, ffi::CLAMP_TO_EDGE as i32);
        gl.BindTexture(ffi::TEXTURE_2D, 0);
    });
    Some((texture, size))
}

/// A client's surface standing in for the environment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkyOverride {
    pub texture: u32,
    /// As a window's ([`WindowQuad::external`]).
    pub external: bool,
    /// Which part of the texture the panorama is, as a window's ([`WindowQuad::crop`]).
    pub crop: [f32; 4],
    pub source: SkySource,
    /// The client's halves are the other way round.
    pub swapped: bool,
}

/// The surface that has taken the environment, if one has and has drawn something.
///
/// Looked for every frame rather than remembered. A client that crashes, stops posting, or
/// has the layer taken away simply stops being found here, and the buddy's own environment
/// comes back on the next frame — which is the difference between handing the room over and
/// losing it.
pub fn sky_surface(
    renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
    state: &crate::state::Spatiand,
) -> Option<SkyOverride> {
    use smithay::backend::renderer::utils::{import_surface_tree, with_renderer_surface_state};
    use smithay::backend::renderer::{Renderer, Texture};
    use smithay::wayland::seat::WaylandFocus;
    for window in state.space.elements() {
        let Some(surface) = window.wl_surface().map(|s| s.into_owned()) else {
            continue;
        };
        let xr = crate::xr::state_of(&surface);
        let projection = match xr.layer {
            crate::xr::Layer::Equirect180 => SkyProjection::Equirect180,
            crate::xr::Layer::Equirect360 => SkyProjection::Equirect360,
            _ => continue,
        };
        // Put away with the hide button: the buddy's own environment is back.
        if state.layout.is_hidden(window) {
            continue;
        }
        if import_surface_tree(renderer, &surface).is_err() {
            continue;
        }
        let context = renderer.context_id();
        // Nothing committed yet is not a reason to abandon the environment: the buddy's own
        // one stays until the client actually draws.
        let Some((texture, crop)) = with_renderer_surface_state(&surface, |st| {
            let texture = st.texture::<smithay::backend::renderer::gles::GlesTexture>(context)?;
            let (_, crop) = shape_of(st)?;
            // A part of its picture: a film's without the rows a decoder fills it up with. From
            // the middle of its outermost pixels, so that nothing beyond shows at its edge.
            let part = crop != [0.0, 1.0, 0.0, 1.0];
            Some((texture.tex_id(), if part { inset(crop, (texture.width(), texture.height())) } else { crop }))
        })
        .flatten() else {
            continue;
        };
        // A Spatiand application's film is a picture in a decoder's memory or its own, named
        // by a placeholder like any other window's there.
        #[cfg(target_os = "android")]
        let texture = crate::android::remote_video::substitute(renderer, &surface, texture);
        #[cfg(target_os = "macos")]
        let texture = crate::mac::remote_video::substitute(renderer, &surface, texture);
        // A picture the GPU only samples -- a film straight from a hardware decoder -- as the
        // room's own external image: as a window's is.
        let (texture, external) = client_picture(renderer, &surface, texture);
        // Client textures arrive with GL's *default* sampler state, which is
        // NEAREST_MIPMAP_LINEAR. A texture with no mipmaps and a mipmap filter is incomplete,
        // and an incomplete texture samples as opaque black -- so the room goes black while
        // the import is entirely correct. The window path has set this for a long time and
        // says so; the sky path never had to, because its own texture is uploaded with its
        // filters already on it.
        //
        // Wrapping horizontally rather than clamping, because a 360 panorama's left edge is
        // its right edge, and clamping there smears the last column across the seam. (GL clamps an
        // external image always, which has its sampler from `client_picture`: half a pixel of the
        // panorama either side of the line straight behind, and no more.)
        if !(external && crate::gl::draws_external()) {
            let _ = renderer.with_context(|gl| unsafe {
                gl.BindTexture(ffi::TEXTURE_2D, texture);
                gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_MIN_FILTER, ffi::LINEAR as i32);
                gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_MAG_FILTER, ffi::LINEAR as i32);
                gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_WRAP_S, ffi::REPEAT as i32);
                gl.TexParameteri(
                    ffi::TEXTURE_2D,
                    ffi::TEXTURE_WRAP_T,
                    ffi::CLAMP_TO_EDGE as i32,
                );
                gl.BindTexture(ffi::TEXTURE_2D, 0);
            });
        }

        return Some(SkyOverride {
            texture,
            external,
            crop,
            source: SkySource {
                projection,
                stereo: match xr.layout {
                    crate::xr::EyeLayout::Mono => SkyStereo::Mono,
                    crate::xr::EyeLayout::SideBySide => SkyStereo::SideBySide,
                    crate::xr::EyeLayout::TopBottom => SkyStereo::OverUnder,
                },
                // Microradians on the wire, millidegrees in the renderer. Converted here so
                // neither side has to know about the other's unit.
                //
                // The anchor is in this number as well as the client's own offset -- see
                // `XrState::sky_yaw`. Negated because the two turn opposite ways: a window at
                // yaw t sits in direction (cos t, sin t), which the sky shader reads as
                // azimuth -t.
                yaw_offset_millideg: -((xr.sky_yaw_urad() as f64 * 1e-6).to_degrees()
                    * 1000.0) as i32,
            },
            swapped: xr.swapped,
        });
    }
    None
}

/// The reasons told of a surface ([`note_once`]), a bit for each.
struct Told(std::cell::Cell<u32>);

/// A surface's size as last told ([`note_surface_size`]).
struct SizeSeen(std::cell::Cell<Option<(u32, u32)>>);

/// Say whether this surface's failure to draw is worth mentioning yet.
///
/// Once per surface *per reason*, and the "per reason" is not decoration. Sharing one memo
/// across the three ways a window can fail to draw meant only the first of them could ever be
/// reported — so a window that got past the texture and then fell at the placement said
/// nothing at all, and the search went looking in the wrong half of the function.
///
/// Kept with the surface, and gone with it: kept apart by the surface's name, each menu and
/// window there ever was stayed on the list for as long as the room ran.
fn note_once(
    reason: u8,
    surface: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
) -> bool {
    smithay::wayland::compositor::with_states(surface, |states| {
        let told = &states.data_map.get_or_insert(|| Told(std::cell::Cell::new(0))).0;
        let before = told.replace(told.get() | 1 << reason);
        before & 1 << reason == 0
    })
}

/// Remember a window's surface size, and say whether it has just changed.
///
/// A memo for the log and nothing else, which is why it lives here rather than in
/// `WindowLayout`: nothing reads it, and putting it in the layout would suggest something does.
/// Without it this logs seventy-two times a second. Kept with the surface, as [`note_once`]'s is.
fn note_surface_size(
    surface: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
    pixels: (u32, u32),
) -> bool {
    smithay::wayland::compositor::with_states(surface, |states| {
        states.data_map.get_or_insert(|| SizeSeen(std::cell::Cell::new(None))).0.replace(Some(pixels)) != Some(pixels)
    })
}

/// A window's quad in the world, for ray-casting against.
///
/// **The quad a window's surface is in the room**: its picture alone, without the bar and frame
/// (`pointer::quad_of` is the whole window), curved round the buddy by its distance as it is
/// drawn -- flat when pinned to the glass. What the assistant finds the part of a window in view
/// by (`crate::assist::on_show`): with the window taken as flat, a near one -- which wraps well
/// round the head -- was said to be in view by parts it is not drawn in.
pub fn window_quad(placement: &crate::window::Placement, aspect: f64) -> Quad {
    Quad {
        centre: placement.position(),
        orientation: placement.orientation(),
        width: placement.width,
        height: placement.width / aspect.max(0.01),
        bend: placement.bend_radius().map(|radius| spatiand_render::Bend { radius, offset: 0.0 }),
    }
}

/// The colours of a capsule's glass (`Scene::draw_capsule`): its rim, its body, and the lighter
/// inside of it.
type Glass = ([f32; 4], [f32; 4], [f32; 4]);

/// The glass as it is when it has nothing to say.
const GLASS: Glass = ([0.80, 0.90, 1.0, 0.30], [0.03, 0.05, 0.10, 0.62], [0.10, 0.16, 0.28, 0.35]);
/// The colour of what went wrong: the battery is low.
const GLASS_LOW: Glass = ([1.0, 0.55, 0.48, 0.85], [0.16, 0.04, 0.04, 0.70], [0.34, 0.10, 0.09, 0.40]);

/// The status bar's glass: warm while the battery is low, which its text says as well.
fn status_glass(low: bool) -> Glass {
    if low {
        GLASS_LOW
    } else {
        GLASS
    }
}

/// The status bar's text as it is drawn: its line, and the marks before it.
struct StatusImages {
    line: spatiand_render::TextImage,
    /// The marks, and how many pixels of the line's before its left edge they begin.
    marks: Option<(spatiand_render::TextImage, u32)>,
}

/// Rasterise the status bar's text. The line is a picture of its own, the same one whatever marks
/// stand before it: set in one with them, its glyphs land on other fractions of a pixel, and its
/// digits come out drawn otherwise as a mark comes and goes. Set from its right end, by which it is
/// placed, for the same reason: its charge is drawn alike at every width of the line.
fn status_images(text: &mut TextRenderer, wanted: &str, px_per_degree: f32) -> StatusImages {
    let mut render = |words: &str| text.render_from_right(words, px_per_degree * 0.8, 1400, [226, 234, 250, 255]);
    let (marks, line) = crate::status::apart(wanted);
    let line = render(line);
    let marks = (!marks.is_empty()).then(|| {
        // As far before the line as they stand in one text with it.
        let before = render(wanted).width.saturating_sub(line.width);
        (render(marks), before)
    });
    StatusImages { line, marks }
}

/// Where the status bar is for a head turned to `head`: the middle of its line, and the middle of
/// its glass, which goes on to the left by `marks_width` for the marks before the line.
///
/// Placed by its right end: the line's right edge is one point of the view, whatever the line says
/// and whatever stands before it, and the bar grows to the left alone. The bar is flat to the view,
/// so what is placed by an angle to its middle is also further off or nearer by it: the time and the
/// charge moved by a pixel or so, sideways and up or down, as a mark came or went (2026-12-28), and,
/// while the line's own width was still in that angle, by a third of one at 100% and with the bolt.
fn status_place(head: Quat, distance: f32, line_width: f32, marks_width: f32) -> (Vec3, Vec3) {
    // The point is where the right edge of a time and a charge of two digits, the line there is
    // nearly always, came to be with its middle at `distance`: 18 degrees to the right, and near the
    // top of the field (the half-field is 11.57 degrees), clear of a centred window.
    let half_width_deg = 0.96f32;
    let right_edge_deg = 18.0f32;
    let yaw = -(right_edge_deg - half_width_deg).to_radians();
    let pitch = 10.2f32.to_radians();
    let toward = head * (Quat::from_rotation_z(yaw) * Quat::from_rotation_y(-pitch));
    let cfg = spatiand_render::StereoConfig::default();
    let left = head * Vec3::Y;
    let right_edge = head * Vec3::new(cfg.neck_forward_m as f32, 0.0, cfg.neck_up_m as f32)
        + toward * Vec3::X * distance
        - left * (distance * half_width_deg.to_radians().tan());
    (right_edge + left * (line_width / 2.0), right_edge + left * ((line_width + marks_width) / 2.0))
}

/// A notice as it is shown: a card about a third of the view wide at most; what does not fit
/// wraps, and what would wrap for ever is cut, since it is a glance and not a page. But words that
/// are typed when it is pressed are shown whole (the longest phrase dictation cuts is some 450
/// letters): the end of a command was typed into the terminal unseen, and it waits on the card to
/// be seen first.
fn on_the_card(wanted: &str) -> String {
    let most = if crate::dictate::to_be_typed(wanted) { 900 } else { 160 };
    if wanted.chars().count() > most {
        wanted.chars().take(most - 3).chain("...".chars()).collect()
    } else {
        wanted.to_string()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn words_that_a_press_of_the_card_types_are_shown_to_their_end() {
        let words = format!("cd /srv/{} and then rm -r it", "folder/".repeat(40));
        let card = format!("Dictation \u{2014} type into the terminal?\n{words}");
        assert_eq!(super::on_the_card(&card), card);
        assert_eq!(super::on_the_card(&words).chars().count(), 160, "a glance");
    }


    #[test]
    fn raised_caps_of_an_emoji_page_turned_away_from_are_let_go_of() {
        use crate::keyboard_face::{cap_id, Lift};
        use spatiand_shell::keyboard::{EmojiPage, Keyboard};
        let mut keyboard = Keyboard::default();
        keyboard.emoji = Some(EmojiPage { group: 1, page: 0 });
        let first: Vec<String> = keyboard.layout().into_iter().flat_map(|(k, _)| [cap_id(&keyboard, k, Lift::Hover), cap_id(&keyboard, k, Lift::Press)]).collect();
        // Every cap of the page on show is kept.
        assert!(stale_key_caps(first.iter(), &keyboard).is_empty());
        assert!(first.len() < KEY_CAPS_KEPT, "a face's own caps ({}) fit under the cap", first.len());
        // The next page: its emoji's caps go, the letters' and the tabs' that stay on show do not.
        keyboard.emoji = Some(EmojiPage { group: 1, page: 1 });
        let stale = stale_key_caps(first.iter(), &keyboard);
        let emoji_on_first: Vec<&String> = first.iter().filter(|id| !keyboard.layout().into_iter().any(|(k, _)| [cap_id(&keyboard, k, Lift::Hover), cap_id(&keyboard, k, Lift::Press)].contains(id))).collect();
        assert!(!stale.is_empty(), "the first page's emoji are stale");
        assert_eq!(stale.len(), emoji_on_first.len());
        for (key, _) in keyboard.layout() {
            assert!(!stale.contains(&cap_id(&keyboard, key, Lift::Hover)), "{} is on the face", key.label);
        }
    }

    use super::*;

    #[test]
    fn the_clock_s_glass_is_plain_and_warm_only_for_a_low_battery() {
        // Pixel for pixel what it was before the compass had a colour there.
        assert_eq!(status_glass(false), ([0.80, 0.90, 1.0, 0.30], [0.03, 0.05, 0.10, 0.62], [0.10, 0.16, 0.28, 0.35]));
        assert_eq!(status_glass(true), ([1.0, 0.55, 0.48, 0.85], [0.16, 0.04, 0.04, 0.70], [0.34, 0.10, 0.09, 0.40]));
    }

    #[test]
    fn the_clock_and_the_bar_s_right_edge_stay_where_they_are_as_marks_come_and_go() {
        use spatiand_track::AnchorShown::{Holding, NotYet};
        let mut text = TextRenderer::new();
        // The widths the glasses give an eye (and the tests' pictures).
        for eye_width in [1920, 1828, 1670] {
            let ppd = TextRenderer::px_per_degree(eye_width, spatiand_render::StereoConfig::default().h_fov_deg);
            let plain = status_images(&mut text, "14:05  82%", ppd);
            assert!(plain.marks.is_none());
            for (microphone, compass) in [(true, Holding), (false, NotYet), (true, NotYet)] {
                let shown = crate::status::with_marks("14:05  82%", microphone, compass);
                let marked = status_images(&mut text, &shown, ppd);
                assert!(marked.line == plain.line, "{shown:?}: the same pixels");
                let (marks, before) = marked.marks.expect("marks");
                // Clear of the time by about the two spaces that stand between them.
                let gap = before as f32 - marks.width as f32;
                assert!(gap > ppd * 0.8 * 0.3 && gap < ppd * 0.8, "{shown:?}: {gap}");
                assert_eq!(marks.height, plain.line.height, "one scale for both");

                // Metres, as `draw_status` has them.
                let tall = 0.0144f32;
                let m = |px: u32| px as f32 * tall / plain.line.height as f32;
                let (width, more) = (m(plain.line.width), m(before));
                let head = Quat::from_rotation_z(0.7) * Quat::from_rotation_y(-0.3);
                let (line, glass) = status_place(head, 1.5, width, 0.0);
                assert_eq!(line, glass, "nothing before it");
                let (line_marked, glass_marked) = status_place(head, 1.5, width, more);
                assert_eq!(line_marked, line, "{shown:?}: the line has not moved");
                let right = |middle: Vec3, wide: f32| middle - head * Vec3::Y * (wide / 2.0);
                let moved = right(glass_marked, width + more).distance(right(line, width));
                // A pixel is about 0.6 mm there.
                assert!(moved < 1e-6, "{shown:?}: the right edge moved by {moved} m");
            }
        }
    }

    #[test]
    fn the_bar_s_right_end_stays_where_it_is_as_its_own_line_widens() {
        // Every width the line has: no battery, one digit, two, low, three, on the charger.
        let lines = ["09:41  82%", "09:41", "09:41  8%", "11:11  11%", "09:41  99%", "09:41  10%!", "09:41  100%", "09:41  99%\u{26a1}", "09:41  100%\u{26a1}"];
        let mut text = TextRenderer::new();
        for eye_width in [1920, 1828, 1670] {
            let ppd = TextRenderer::px_per_degree(eye_width, spatiand_render::StereoConfig::default().h_fov_deg);
            let head = Quat::from_rotation_z(0.7) * Quat::from_rotation_y(-0.3);
            // Metres: the line's height as `draw_status` has it.
            let tall = 0.0144f32;
            let right_end = |line: &spatiand_render::TextImage| {
                let width = tall * line.width as f32 / line.height as f32;
                let (middle, _) = status_place(head, 1.5, width, 0.0);
                (middle - head * Vec3::Y * (width / 2.0), width)
            };
            // The last columns of a picture: the "%" of a line that ends in one.
            let end = |line: &spatiand_render::TextImage| -> Vec<u8> {
                let row = line.width as usize * 4;
                line.rgba.chunks_exact(row).flat_map(|r| r[row - (ppd * 0.3) as usize * 4..].to_vec()).collect()
            };
            let usual = status_images(&mut text, lines[0], ppd).line;
            let (at, width) = right_end(&usual);
            // And it is the corner the bar has always stood in: 18 degrees to the right, for this line.
            let seen = head.inverse() * at;
            let cfg = spatiand_render::StereoConfig::default();
            let half = (width / 2.0 / 1.5).atan().to_degrees();
            let toward = Quat::from_rotation_z(-(18.0 - half).to_radians()) * Quat::from_rotation_y(-10.2f32.to_radians());
            let before = Vec3::new(cfg.neck_forward_m as f32, 0.0, cfg.neck_up_m as f32) + toward * Vec3::X * 1.5 - Vec3::Y * (width / 2.0);
            // A pixel is about 0.6 mm there. Only in the face the point was measured in: `before`
            // has this line's own width in its angle (0.96 to 0.98 degrees to its middle in that
            // face, by the eye's width), and in another face the line is wider or narrower and its
            // old place another by as much, while the point stays: on GitHub's machines by 1 mm,
            // their line being 0.14 degrees another. What holds in every face is below: one right
            // end for every line.
            if (half - 0.96).abs() < 0.02 {
                assert!(seen.distance(before) < 0.0003, "{seen} is not {before}");
            } else {
                eprintln!("at {eye_width} the usual line is {half} degrees to its middle, not 0.96: its old corner is not compared");
            }
            for line in lines {
                let shown = status_images(&mut text, line, ppd).line;
                assert_eq!(shown.height, usual.height, "{line:?}: one height for all");
                let moved = right_end(&shown).0.distance(at);
                assert!(moved < 1e-6, "{line:?} at {eye_width}: its right end moved by {moved} m");
                if line.ends_with('%') {
                    assert!(end(&shown) == end(&usual), "{line:?} at {eye_width}: its last sign is drawn otherwise");
                }
            }
        }
    }

    fn facing(yaw_deg: f64) -> glam::DQuat {
        glam::DQuat::from_axis_angle(glam::DVec3::Z, yaw_deg.to_radians())
    }

    /// The launcher with one application in it, and the anchor a room keeps for its menus, used
    /// as every room loop uses them: the shell's events pin and let go, and once a frame the
    /// anchor is shown the shell's mode (`Scene::sync_apps`).
    fn frame(shell: &mut Shell, anchor: &mut MenuAnchor, intent: spatiand_shell::Intent, head: glam::DQuat) {
        if let Some(spatiand_shell::ShellEvent::ModeChanged(mode)) = shell.handle(intent) {
            if mode == Mode::World {
                anchor.forget();
            } else {
                anchor.pin(mode, head);
            }
        }
        anchor.follow(shell.mode());
    }

    #[test]
    fn the_launcher_opens_where_the_buddy_looks_after_an_application_was_started_from_it() {
        use spatiand_shell::Intent;
        let app = spatiand_shell::AppEntry {
            name: "Files".into(),
            exec: "files".into(),
            icon: None,
            categories: vec![],
            working_dir: None,
        };
        let mut shell = Shell::new(vec![app], spatiand_shell::DesktopPanels::ALL, true);
        let mut anchor = MenuAnchor::new();
        // Opened looking straight ahead, and an application started from it: the shell is back
        // in the world, and says only what was started.
        frame(&mut shell, &mut anchor, Intent::ToggleLauncher, facing(0.0));
        assert_eq!(anchor.held_for(), Some(Mode::Launcher));
        frame(&mut shell, &mut anchor, Intent::Accept, facing(0.0));
        assert_eq!(shell.mode(), Mode::World);
        assert_eq!(anchor.held_for(), None, "a menu that closed by being used is not pinned any more");
        // The head turns a right angle, and the launcher is asked for again: it is there.
        frame(&mut shell, &mut anchor, Intent::ToggleLauncher, facing(90.0));
        let (yaw, pitch) = anchor.direction();
        assert!((yaw.to_degrees() - 90.0).abs() < 0.01, "opened at {} deg, the head at 90", yaw.to_degrees());
        assert!(pitch.abs() < 1e-4);
    }

    #[test]
    fn the_settings_open_where_the_buddy_looks_after_a_row_of_them_was_chosen() {
        use spatiand_shell::Intent;
        let mut shell = Shell::new(vec![], spatiand_shell::DesktopPanels::ALL, true);
        let mut anchor = MenuAnchor::new();
        frame(&mut shell, &mut anchor, Intent::ToggleHud, facing(0.0));
        // Recentre: a row that goes back to the world when chosen, and says only "recentre".
        while shell.hud().focused().action != spatiand_shell::HudAction::Recentre {
            let before = shell.hud().cursor();
            shell.handle(Intent::Navigate(spatiand_shell::NavDirection::Down));
            assert_ne!(shell.hud().cursor(), before, "the settings have no Recentre");
        }
        frame(&mut shell, &mut anchor, Intent::Accept, facing(0.0));
        assert_eq!(shell.mode(), Mode::World);
        frame(&mut shell, &mut anchor, Intent::ToggleHud, facing(-120.0));
        assert!((anchor.direction().0.to_degrees() + 120.0).abs() < 0.01);
    }

    #[test]
    fn a_menu_stays_where_it_opened_while_it_is_open_and_the_head_turns() {
        use spatiand_shell::Intent;
        let mut shell = Shell::new(vec![], spatiand_shell::DesktopPanels::ALL, true);
        let mut anchor = MenuAnchor::new();
        frame(&mut shell, &mut anchor, Intent::ToggleHud, facing(30.0));
        // Frames go by with the head elsewhere, and the menu is pinned again for the same mode
        // (a card come back to from its own list): it has not moved.
        for yaw in [40.0, 80.0, 170.0] {
            anchor.follow(shell.mode());
            anchor.pin(Mode::Hud, facing(yaw));
        }
        assert!((anchor.direction().0.to_degrees() - 30.0).abs() < 0.01);
        // Closed by its own button, it plays its exit and is not pinned.
        frame(&mut shell, &mut anchor, Intent::ToggleHud, facing(170.0));
        assert_eq!(anchor.held_for(), None);
        assert!(anchor.closing.is_some());
    }

    #[test]
    fn with_the_keyboard_up_the_launchers_lowest_row_stays_over_it_however_many_rows_there_are() {
        use spatiand_shell::Intent;
        let app = |i: usize| spatiand_shell::AppEntry { name: format!("App{i:02}"), exec: String::new(), icon: None, categories: vec![], working_dir: None };
        let lowest = |apps: usize, keys: bool| {
            let mut shell = Shell::new((0..apps).map(app).collect(), spatiand_shell::DesktopPanels::ALL, true);
            shell.handle(Intent::ToggleLauncher);
            // Into this machine's applications, if the launcher opened on the machines.
            if shell.launcher().len() != apps {
                shell.handle(Intent::Navigate(spatiand_shell::NavDirection::Right));
                shell.handle(Intent::Accept);
            }
            assert_eq!(shell.launcher().len(), apps);
            let mut anchor = MenuAnchor::new();
            anchor.pin(Mode::Launcher, glam::DQuat::IDENTITY);
            anchor.keys(&shell, keys);
            let origin = anchor.origin().as_dvec3();
            shell.launcher().placements().into_iter().map(|(_, p)| (anchor.bubble_disc(&p).centre - origin).normalize().z).fold(f64::MAX, f64::min)
        };
        // One row, two and three: the lowest is where it was, 5 degrees above where it is pinned.
        let (one, two, three) = (lowest(3, true), lowest(7, true), lowest(11, true));
        // (To a tenth of a degree: a bubble off to the side of a raised row is a hair lower.)
        assert!((one - two).abs() < 2e-3 && (one - three).abs() < 2e-3, "{one} {two} {three}");
        assert!((one.asin().to_degrees() - 5.0).abs() < 0.2, "{}", one.asin().to_degrees());
        // Without the keyboard the rows are about the middle, as before.
        assert!(lowest(3, false).abs() < 1e-4);
        assert!((lowest(11, false).asin().to_degrees() + 7.0).abs() < 0.2);
    }

    #[test]
    fn a_bubble_drawn_over_the_keyboard_takes_the_pointer_and_the_keys_beside_it_do_not() {
        use spatiand_shell::Intent;
        let app = |i: usize| spatiand_shell::AppEntry { name: format!("App{i:02}"), exec: String::new(), icon: None, categories: vec![], working_dir: None };
        let mut shell = Shell::new((0..10).map(app).collect(), spatiand_shell::DesktopPanels::ALL, true);
        shell.handle(Intent::ToggleLauncher);
        // The launcher opened looking 20 degrees down, where the keyboard is: a plate 1.3 m away
        // across the middle of the view, nearer than the bubbles and drawn under them.
        let mut anchor = MenuAnchor::new();
        let head = glam::DQuat::from_axis_angle(glam::DVec3::Y, 20f64.to_radians());
        anchor.pin(Mode::Launcher, head);
        let keys = Quad { centre: head * glam::DVec3::X * 1.3, orientation: head, width: 1.2, height: 0.6, bend: None };
        let target = |ray: &Ray| match anchor.bubble_at(&shell, ray) {
            Some((i, hit)) => Some((MenuTarget::Row(i), Some(hit))),
            None => Some((MenuTarget::Back, None)),
        };
        let origin = anchor.origin().as_dvec3();
        let towards = |point: glam::DVec3| Ray { origin, direction: (point - origin).normalize() };
        let centre = |i: usize| anchor.bubble_disc(&shell.launcher().placement(i)).centre;
        for index in 0..shell.launcher().len() {
            let ray = towards(centre(index));
            assert!(spatiand_render::intersect_quad(&ray, &keys).is_some(), "bubble {index} is drawn over the keys");
            let on = pointed(target(&ray), Some(&keys), &ray);
            assert_eq!(on.target.map(|(t, _)| t), Some(MenuTarget::Row(index)), "a press on bubble {index} chooses it");
            assert!(on.on_keys.is_none(), "and presses no key under it");
        }
        // Between two bubbles of the middle row, on the plate: the key there.
        let between = towards((centre(4) + centre(5)) * 0.5);
        let on = pointed(target(&between), Some(&keys), &between);
        assert!(on.on_keys.is_some() && on.target.is_none(), "the keyboard between the bubbles: {on:?}");
        // Off both: the launcher's sky, which is B.
        let sky = towards(head * glam::DQuat::from_axis_angle(glam::DVec3::Y, -0.5) * glam::DVec3::X * 3.0);
        assert!(spatiand_render::intersect_quad(&sky, &keys).is_none());
        assert_eq!(pointed(target(&sky), Some(&keys), &sky).target.map(|(t, _)| t), Some(MenuTarget::Back));
    }

    #[test]
    fn what_hangs_beside_a_window_is_placed_from_the_window_and_told_from_the_surface() {
        let whole = [0.0, 1.0, 0.0, 1.0];
        // A Mac's window of 1472x913 with a card hung below it: one picture of 1472x1318.
        let surface = (1472, 1318);
        let (origin, window, crop) = window_part_of(Some((0, 0, 1472, 913)), surface, whole);
        assert_eq!((origin, window), ((0, 0), (1472, 913)));
        assert!((crop[3] - 913.0 / 1318.0).abs() < 1e-6);
        let parts = beside_parts(&[(900, 880, 420, 438)], surface, whole, (origin, window));
        assert_eq!(parts.len(), 1);
        let (offset, pixels, crop, within) = parts[0];
        // Where it is in the window's pixels, its size, and the surface's coordinates it starts at.
        assert_eq!((offset, pixels, within), ((900, 880), (420, 438), (900, 880)));
        assert!((crop[0] - 900.0 / 1472.0).abs() < 1e-6 && (crop[1] - 1320.0 / 1472.0).abs() < 1e-6);
        assert!((crop[2] - 880.0 / 1318.0).abs() < 1e-6 && (crop[3] - 1.0).abs() < 1e-6);

        // A menu hung to the left of it and above: the window starts inside the picture, and the
        // menu starts before the window's own first pixel.
        let surface = (1700, 1000);
        let (origin, window, _) = window_part_of(Some((228, 87, 1472, 913)), surface, whole);
        let parts = beside_parts(&[(0, 0, 300, 400)], surface, whole, (origin, window));
        assert_eq!(parts, vec![((-228, -87), (300, 400), [0.0, 300.0 / 1700.0, 0.0, 0.4], (0, 0))]);

        // Cut to the surface; one inside the window, or with nothing of it in the surface, is
        // no part to draw; and nothing said is nothing.
        let parts = beside_parts(&[(-50, 900, 450, 400), (300, 100, 50, 50), (5000, 0, 10, 10), (0, 0, 0, 5)], surface, whole, (origin, window));
        assert_eq!(parts.len(), 1);
        assert_eq!((parts[0].0, parts[0].1, parts[0].3), ((-228, 813), (400, 100), (0, 900)));
        assert!(beside_parts(&[], surface, whole, (origin, window)).is_empty());

        // The texture's part follows a surface that is itself a part of its buffer (a viewport).
        let parts = beside_parts(&[(0, 0, 850, 1000)], surface, [0.0, 0.5, 0.0, 1.0], (origin, window));
        assert_eq!(parts[0].2, [0.0, 0.25, 0.0, 1.0]);
    }

    #[test]
    fn a_window_is_its_geometry_and_not_its_shadow() {
        // Chromium's own frame on the Beam Pro, from its protocol log: a 1280x800 window in a
        // 1312x842 surface, its shadow 16 each side, 10 above and 32 below.
        let whole = [0.0, 1.0, 0.0, 1.0];
        let (origin, size, crop) = window_part_of(Some((16, 10, 1280, 800)), (1312, 842), whole);
        assert_eq!((origin, size), ((16, 10), (1280, 800)));
        let near = |a: f32, b: f32| (a - b).abs() < 1e-6;
        assert!(near(crop[0], 16.0 / 1312.0) && near(crop[1], 1296.0 / 1312.0), "{crop:?}");
        assert!(near(crop[2], 10.0 / 842.0) && near(crop[3], 810.0 / 842.0), "{crop:?}");
        // Within a viewport's crop, the part of that part.
        let (_, _, half) = window_part_of(Some((16, 10, 1280, 800)), (1312, 842), [0.5, 1.0, 0.0, 1.0]);
        assert!(near(half[0], 0.5 + 0.5 * 16.0 / 1312.0) && near(half[1], 0.5 + 0.5 * 1296.0 / 1312.0), "{half:?}");
    }

    #[test]
    fn a_window_without_a_geometry_or_outside_its_surface_is_its_whole_surface() {
        let whole = [0.0, 1.0, 0.0, 1.0];
        for geometry in [None, Some((0, 0, 800, 600)), Some((-5, 0, 800, 600)), Some((10, 10, 800, 600)), Some((0, 0, 0, 600))] {
            assert_eq!(window_part_of(geometry, (800, 600), whole), ((0, 0), (800, 600), whole), "{geometry:?}");
        }
    }

    #[test]
    fn a_fitted_panel_stays_inside_both_axes_of_the_field() {
        // The bug this guards: a panel correctly sized for its width but taller than the
        // vertical field, which loses its first and last lines with no other symptom.
        for aspect in [0.4f32, 1.0, 1.73, 4.0] {
            let (w, h) = fit_to_fov(aspect, 40.0, 23.14, 1.6);
            let angular = |extent: f32| 2.0 * (extent / 2.0 / 1.6).atan().to_degrees();
            assert!(
                angular(w) <= 40.0,
                "aspect {aspect}: {} deg wide",
                angular(w)
            );
            assert!(
                angular(h) <= 23.14,
                "aspect {aspect}: {} deg tall",
                angular(h)
            );
            assert!((w / h - aspect).abs() < 1e-4, "aspect not preserved");
        }
    }

    #[test]
    fn a_fitted_panel_leaves_a_margin() {
        // Filling the nominal field exactly is already too much: the optics are worst there.
        let (_, h) = fit_to_fov(1.0, 40.0, 23.14, 1.6);
        let angular = 2.0 * (h / 2.0 / 1.6).atan().to_degrees();
        assert!(
            angular < 23.14 * 0.8,
            "no margin left: {angular} deg of 23.14"
        );
    }

    #[test]
    fn the_reticle_is_transparent_at_its_corners_and_solid_at_its_centre() {
        // A reticle that is opaque everywhere is a white square, which is exactly what a
        // botched alpha ramp produces and exactly what it looks like in the headset.
        let size = 64;
        let img = reticle_image(size);
        let alpha_at = |x: u32, y: u32| img[((y * size + x) * 4 + 3) as usize];
        assert_eq!(alpha_at(0, 0), 0, "corners must be clear");
        assert!(
            alpha_at(size / 2, size / 2) > 200,
            "centre dot must be solid"
        );
    }

    #[test]
    fn the_reticle_has_a_gap_between_its_dot_and_its_ring() {
        // The gap is the point: it lets a small target stay visible through the cursor.
        let size = 64;
        let img = reticle_image(size);
        let centre = size / 2;
        let alpha_at = |x: u32| img[((centre * size + x) * 4 + 3) as usize] as u32;
        let gap = alpha_at(centre + size / 6);
        assert!(gap < 60, "expected a gap, got alpha {gap}");
        assert!(alpha_at(centre) > 200);
    }

    #[test]
    fn a_window_quad_keeps_the_surfaces_aspect_ratio() {
        let placement = crate::window::Placement {
            width: 1.6,
            ..Default::default()
        };
        let quad = window_quad(&placement, 16.0 / 9.0);
        assert!((quad.width / quad.height - 16.0 / 9.0).abs() < 1e-9);
    }

    #[test]
    fn a_degenerate_aspect_does_not_produce_an_infinite_quad() {
        // A surface that has committed no buffer yet reports zero size, and dividing by it
        // yields a quad with infinite height that swallows every ray cast at it.
        let placement = crate::window::Placement::default();
        let quad = window_quad(&placement, 0.0);
        assert!(quad.height.is_finite() && quad.height > 0.0);
    }
}

/// What the scene draws, read back from the GPU pixel by pixel.
#[cfg(all(test, target_os = "linux"))]
#[path = "scene_drawn_tests.rs"]
mod drawn_tests;

/// What the scene keeps on the GPU, asked of a GPU: with none here (GitHub's runner has no render
/// node), nothing is asked and each test says so.
#[cfg(all(test, target_os = "linux"))]
mod gpu_tests {
    use super::*;
    use smithay::backend::renderer::gles::GlesRenderer;

    const PPD: f32 = 48.0;
    const FOV: (f64, f64) = (40.0, 23.14);

    /// The renderer the snapshot room draws with, and a scene of its own.
    pub(super) fn scene() -> Option<(GlesRenderer, Scene, TextRenderer)> {
        use smithay::backend::egl::{EGLContext, EGLDisplay};
        let made = || -> Option<GlesRenderer> {
            let file = std::fs::OpenOptions::new().read(true).write(true).open("/dev/dri/renderD128").ok()?;
            let gbm = smithay::backend::allocator::gbm::GbmDevice::new(smithay::utils::DeviceFd::from(std::os::fd::OwnedFd::from(file))).ok()?;
            let display = unsafe { EGLDisplay::new(gbm) }.ok()?;
            unsafe { GlesRenderer::new(EGLContext::new(&display).ok()?) }.ok()
        };
        let Some(mut renderer) = made() else {
            eprintln!("no GPU here: not tried");
            return None;
        };
        let scene = Scene::new(&mut renderer, &spatiand_render::Sky::blank()).expect("a scene");
        Some((renderer, scene, TextRenderer::new()))
    }

    /// How many textures there are. (GL numbers them from 1; the numbers of those gone are given
    /// out again.)
    fn textures(renderer: &mut GlesRenderer) -> usize {
        renderer.with_context(|gl| unsafe { (1..20_000).filter(|id| gl.IsTexture(*id) != 0).count() }).unwrap()
    }

    /// A texture's picture, as it is on the GPU.
    fn read(renderer: &mut GlesRenderer, id: u32, (w, h): (i32, i32)) -> Vec<u8> {
        renderer
            .with_context(|gl| unsafe {
                let mut fbo = 0;
                gl.GenFramebuffers(1, &mut fbo);
                gl.BindFramebuffer(ffi::FRAMEBUFFER, fbo);
                gl.FramebufferTexture2D(ffi::FRAMEBUFFER, ffi::COLOR_ATTACHMENT0, ffi::TEXTURE_2D, id, 0);
                let mut out = vec![0u8; (w * h * 4) as usize];
                gl.ReadPixels(0, 0, w, h, ffi::RGBA, ffi::UNSIGNED_BYTE, out.as_mut_ptr() as *mut _);
                gl.BindFramebuffer(ffi::FRAMEBUFFER, 0);
                gl.DeleteFramebuffers(1, &fbo);
                out
            })
            .unwrap()
    }

    #[test]
    fn what_the_assistant_points_out_keeps_its_words_beside_a_title_that_changes_every_frame() {
        let Some((mut renderer, mut scene, mut text)) = scene() else { return };
        let mark = crate::assist::Mark { window: 3, at: (0.5, 0.5), label: "Press here".into(), since: std::time::Instant::now() };
        let words = text.render("Press here", PPD * 0.8, 1024, [226, 234, 250, 255]);
        let size = (words.width as i32, words.height as i32);
        for frame in 0..300 {
            scene.title_texture(&mut renderer, &mut text, &format!("Copying: {frame} of 9000"), PPD);
            scene.show_mark(&mut renderer, &mut text, Some(mark.clone()), PPD);
            let shown = scene.mark.as_ref().and_then(|(_, words)| *words).expect("its words").id;
            assert!(read(&mut renderer, shown, size) == words.rgba, "at frame {frame} the ring says something else");
        }
    }

    #[test]
    fn the_keyboard_is_in_view_with_a_window_pinned_to_the_glass_in_front() {
        let Some((_, scene, _)) = scene() else { return };
        use spatiand_render::pip::{Corner, Size};
        let cfg = spatiand_render::StereoConfig::default();
        // (Level: as with no window, it is under the eye line of the room, and does not follow a head
        // that looks up.)
        let head = glam::DQuat::from_rotation_z(0.8);
        let eye = spatiand_render::eye_for(EyeSide::Left, head, glam::DVec3::ZERO, &cfg);
        for corner in Corner::ALL {
            for size in [Size::Small, Size::Large] {
                let pose = spatiand_render::pip::pose(head, &crate::pip::view_of(&cfg), corner, size, 1.6, &[]);
                let pinned = crate::window::Placement { yaw: pose.yaw, pitch: pose.pitch, radius: pose.radius, width: pose.width, facing: Some(pose.facing), pip: true };
                let (centre, ..) = scene.keyboard_placement(Some(&pinned), (1280, 800), head, FOV, 1.0);
                let clip = eye.view_projection() * centre.extend(1.0);
                assert!(clip.w > 0.0 && (clip.x / clip.w).abs() < 1.0 && (clip.y / clip.w).abs() < 1.0, "{corner:?} {size:?}: its middle is out of view, at {:?}", clip / clip.w);
            }
        }
    }

    #[test]
    fn an_output_built_again_leaves_nothing_of_the_one_before_on_the_card() {
        let Some((mut renderer, ..)) = scene() else { return };
        // What the graphics card's driver says this process has on it, in KiB (radeonsi, i915; a
        // driver that says nothing says 0, and then only the framebuffers are counted).
        let on_the_card = || -> u64 {
            let said = std::fs::read_dir("/proc/self/fdinfo").unwrap().flatten().filter_map(|f| std::fs::read_to_string(f.path()).ok());
            let kib = |text: String| text.lines().filter(|l| l.starts_with("drm-total-")).filter_map(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok()).sum::<u64>();
            said.map(kib).max().unwrap_or(0)
        };
        let mut output = |renderer: &mut GlesRenderer| {
            renderer
                .with_context(|gl| unsafe {
                    // The glasses' whole picture, drawn into through a framebuffer of its own, and
                    // the picture let go of as smithay lets go of one.
                    let picture = upload_raw(gl, 3840, 1080, &vec![9u8; 3840 * 1080 * 4], false);
                    let framebuffer = crate::gl::Framebuffer::over(gl, picture).unwrap();
                    gl.DeleteTextures(1, &picture);
                    drop(framebuffer);
                    gl.Finish();
                })
                .unwrap();
        };
        (0..4).for_each(|_| output(&mut renderer));
        let before = on_the_card();
        (0..40).for_each(|_| output(&mut renderer));
        let after = on_the_card();
        eprintln!("{before} KiB on the card, {after} KiB after forty more outputs");
        let framebuffers = renderer.with_context(|gl| unsafe { (1..200).filter(|id| gl.IsFramebuffer(*id) != 0).count() }).unwrap();
        assert!(framebuffers < 8, "{framebuffers} framebuffers");
        assert!(after < before + 100_000, "{before} KiB on the card grew to {after}");
    }

    #[test]
    fn an_hour_of_changes_leaves_no_texture_behind() {
        let Some((mut renderer, mut scene, mut text)) = scene() else { return };
        let mut counts = Vec::new();
        for minute in 0..60 {
            for second in 0..6 {
                let clock = format!("{:02}:{minute:02}  {}%", minute % 24, 100 - minute);
                scene.sync_status(&mut renderer, &mut text, &clock, minute % 7 == 0, PPD).unwrap();
                scene.sync_notice(&mut renderer, &mut text, if second % 2 == 0 { &clock } else { "" }, PPD).unwrap();
                let volume = crate::volume_shown::Shown { percent: (minute + second) as u8, muted: second == 3, alpha: 1.0 };
                scene.sync_volume(&mut renderer, &mut text, Some(volume), PPD).unwrap();
                scene.title_texture(&mut renderer, &mut text, &format!("{minute}:{second} -- a film"), PPD);
                let model = crate::menu::MenuModel {
                    title: format!("Menu {second}"),
                    rows: (0..1 + second).map(|n| crate::menu::MenuRow { label: format!("Row {n} at {minute}"), trailing: Some("On".into()), heading: false }).collect(),
                    cursor: 0,
                    detail: format!("What it does {second}"),
                    footer: "[A] Choose  [B] Back".into(),
                };
                scene.sync_menu(&mut renderer, &mut text, Some(&model), PPD, FOV).unwrap();
            }
            counts.push(textures(&mut renderer));
        }
        // The titles are kept, up to a hundred and thirty of them, and a menu's lines, up to
        // [`MENU_LINES_KEPT`]; nothing else is more than once.
        assert!(counts[30..].iter().all(|n| *n < counts[0] + 135 + MENU_LINES_KEPT), "{counts:?}");
    }

    #[test]
    fn a_long_list_makes_the_rows_in_view_and_a_step_of_its_cursor_makes_no_row_again() {
        let Some((mut renderer, mut scene, mut text)) = scene() else { return };
        let before = textures(&mut renderer);
        let mut model = crate::menu::MenuModel {
            title: "Add an image".into(),
            rows: (0..3000).map(|n| crate::menu::MenuRow { label: format!("IMG_{n:04}.jpg"), trailing: (n % 5 == 0).then(|| "Folder".into()), heading: false }).collect(),
            cursor: 0,
            detail: "/home/buddy/Pictures".into(),
            footer: "[A] Open  [B] Back".into(),
        };
        let shown = |scene: &Scene| -> Vec<(String, u32)> {
            let (menu, layout) = (scene.menu.as_ref().unwrap(), scene.menu_layout.as_ref().unwrap());
            let rows = &scene.menu_model.rows[layout.first..layout.first + layout.rows.len()];
            rows.iter().map(|row| (row.label.clone(), menu.line(spatiand_render::panel::ROW_EM, &row.label).expect("a row in view is there to draw").id)).collect()
        };
        scene.sync_menu(&mut renderer, &mut text, Some(&model), PPD, FOV).unwrap();
        assert!(textures(&mut renderer) < before + 24, "of 3000 rows, those in view");
        let first = shown(&scene);
        // A step within the card, with an explanation of its own: every row is the one it was.
        (model.cursor, model.detail) = (1, "What the second row does.".into());
        scene.sync_menu(&mut renderer, &mut text, Some(&model), PPD, FOV).unwrap();
        assert_eq!(shown(&scene), first);
        // Down the whole list, each row in view is there, and what is kept stays few.
        for cursor in (0..3000).step_by(7).chain((0..3000).rev().step_by(11)) {
            model.cursor = cursor;
            scene.sync_menu(&mut renderer, &mut text, Some(&model), PPD, FOV).unwrap();
            assert!(shown(&scene).iter().any(|(label, _)| *label == model.rows[cursor].label));
        }
        assert!(textures(&mut renderer) < before + MENU_LINES_KEPT + 24);
    }
}
