//! Drawing a window — all of it — into one buffer of our own choosing.
//!
//! A window is a surface with subsurfaces under it: a player's video with its controls, a
//! browser's own compositing, a menu drawn beside its parent. Encoding the top-level surface's
//! buffer alone would send the buddy a window with pieces missing. So the host does what a
//! compositor does, once per frame, into a buffer it allocated itself.
//!
//! Allocating it ourselves is the other half of the point. A client hands over whatever its
//! driver felt like — a tiled modifier, a swizzled format, ten different things across ten
//! applications — and the encoder wants one specific thing on one specific device. A buffer we
//! made is a buffer we can describe.
//!
//! The result never touches the CPU: it is a dmabuf, handed straight to VA-API in
//! [`crate::encode`].

use smithay::backend::allocator::dmabuf::Dmabuf;
use smithay::backend::allocator::Buffer as _;
use smithay::backend::renderer::element::surface::{
    render_elements_from_surface_tree, WaylandSurfaceRenderElement,
};
use smithay::backend::renderer::element::{Element, Kind, RenderElement};
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::backend::renderer::utils::import_surface_tree;
use smithay::backend::renderer::{Bind, Color32F, Frame, Renderer};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Logical, Physical, Rectangle, Size, Transform};

/// Draws a window's surface tree into a buffer somebody else owns.
///
/// The buffer comes from the encoder (see [`crate::encode`]), which is the only way libavutil
/// will take part: it allocates the VA-API surface and lends it out as a dmabuf, and this draws
/// into that. Nothing here allocates, and nothing is copied.
#[derive(Default)]
pub struct Composer {
    /// How many menus were drawn last time, so a change is said once.
    menus: usize,
}

impl Composer {
    pub fn new() -> Composer {
        Composer::default()
    }

    /// Draw a window — its surface tree and any menus open on it — into `target`, at `size`: the window's,
    /// or as much more as the menus hang past its edge (`beside`).
    /// `x11_menus` are X11's menus on it, oldest first, each at its place in the picture.
    ///
    /// **Drawn from the window's geometry, not its surface.** A client that draws its own
    /// shadow (Chrome does) has a surface larger than the window, and says where the window
    /// is inside it. Drawing the surface at the origin put that shadow margin on the top and
    /// left of the picture and cut the same amount off the right and bottom.
    pub fn compose_into(
        &mut self,
        renderer: &mut GlesRenderer,
        window: &smithay::desktop::Window,
        x11_menus: &[(WlSurface, Rectangle<i32, Logical>)],
        target: &mut Dmabuf,
        size: (u32, u32),
    ) -> Result<(), String> {
        use smithay::backend::renderer::element::AsRenderElements;
        let Some(surface) = crate::state::surface_of(window) else {
            return Err("a window with no surface has nothing to encode".into());
        };
        if size.0 == 0 || size.1 == 0 {
            return Err("a window with no size has nothing to encode".into());
        }
        // Everything the client committed becomes a texture on this renderer. A surface that
        // has not been imported draws as nothing at all, silently, which is worth failing on
        // rather than sending a black rectangle.
        import_surface_tree(renderer, &surface).map_err(|e| format!("could not import the window's buffers: {e}"))?;
        let mut menus = x11_menus.len();
        for (menu, _) in x11_menus {
            import_surface_tree(renderer, menu)
                .map_err(|e| format!("could not import a menu's buffers: {e}"))?;
        }
        for (popup, _) in smithay::desktop::PopupManager::popups_for_surface(&surface) {
            menus += 1;
            import_surface_tree(renderer, popup.wl_surface())
                .map_err(|e| format!("could not import a menu's buffers: {e}"))?;
        }
        if menus != self.menus {
            log::debug!("drawing {menus} menu(s) on a window");
            self.menus = menus;
        }

        let origin = window.geometry().loc;
        // Front first, as `render_elements` gives them: the newest menu, the older ones, then
        // the window.
        let mut elements: Vec<WaylandSurfaceRenderElement<GlesRenderer>> = Vec::new();
        for (menu, at) in x11_menus.iter().rev() {
            elements.extend(render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<GlesRenderer>>(
                renderer,
                menu,
                (at.loc.x, at.loc.y),
                1.0,
                1.0,
                Kind::Unspecified,
            ));
        }
        elements.extend(window.render_elements::<WaylandSurfaceRenderElement<GlesRenderer>>(
            renderer,
            (-origin.x, -origin.y).into(),
            1.0.into(),
            1.0,
        ));

        // The whole of the buffer, which is larger than a window that is smaller than any picture.
        let physical: Size<i32, Physical> = (target.width() as i32, target.height() as i32).into();
        let whole = Rectangle::from_size(physical);

        let mut framebuffer = renderer
            .bind(target)
            .map_err(|e| format!("could not draw into the encoder's buffer: {e}"))?;
        {
            let mut frame = renderer
                .render(&mut framebuffer, physical, Transform::Normal)
                .map_err(|e| format!("could not start a frame: {e}"))?;
            // Black, not transparent: what the encoder takes has no alpha, and a window
            // smaller than its buffer should be surrounded by something deliberate.
            frame
                .clear(Color32F::BLACK, &[whole])
                .map_err(|e| format!("could not clear: {e}"))?;
            // Back to front. `render_elements_from_surface_tree` gives them front first,
            // which is the order a damage tracker wants and the reverse of the order a plain
            // painter's algorithm does.
            for element in elements.iter().rev() {
                let src = element.src();
                let dst = element.geometry(1.0.into());
                // The damage is the element's own, relative to where it is drawn — not the
                // canvas's. Passing `dst` itself worked while every window was drawn at the
                // origin; once a window drawn from its geometry moved its surface to a negative
                // offset, it clipped the right and bottom edges to black, and a menu, drawn
                // well inside the canvas, was clipped away entirely.
                let own = Rectangle::from_size(dst.size);
                RenderElement::draw(element, &mut frame, src, dst, &[own], &[])
                    .map_err(|e| format!("could not draw part of the window: {e}"))?;
            }
            // Wait for the GPU here, because the encoder reads this buffer the moment this
            // returns and a half-drawn picture would encode as a torn one. It is a real cost —
            // this thread does nothing while the GPU finishes — and the proper fix is to hand
            // the fence to VA-API so the two queue up behind each other instead. That needs a
            // second buffer to be worth anything, so it waits until there is a network to keep
            // busy.
            frame
                .finish()
                .map_err(|e| format!("could not finish the frame: {e}"))?
                .wait()
                .map_err(|e| format!("the GPU did not finish drawing: {e}"))?;
        }
        drop(framebuffer);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    //! What the host draws of a window, read back: on a computer without a GPU nothing is, and each test says so.
    use super::*;
    use crate::input::played;
    use smithay::backend::allocator::dmabuf::AsDmabuf;
    use smithay::backend::allocator::gbm::{GbmAllocator, GbmBufferFlags, GbmDevice};
    use smithay::backend::allocator::{Allocator, Fourcc, Modifier};
    use smithay::backend::renderer::ExportMem;

    const RED: u32 = 0xdc1e1e;
    const GREEN: u32 = 0x1ec81e;
    const BLUE: u32 = 0x283ce6;
    const GREY: u32 = 0x5a5a5a;

    /// What draws, and the picture it draws into.
    struct Studio {
        renderer: GlesRenderer,
        picture: Dmabuf,
        size: (u32, u32),
    }

    impl Studio {
        fn new(size: (u32, u32)) -> Option<Studio> {
            let node = std::env::var("SPATIAND_RENDER_NODE").unwrap_or_else(|_| "/dev/dri/renderD128".into());
            let renderer = match crate::gpu::renderer(&node) {
                Ok(renderer) => renderer,
                Err(e) => {
                    eprintln!("{e}: nothing is drawn here, and nothing looked at");
                    return None;
                }
            };
            let file = std::fs::OpenOptions::new().read(true).write(true).open(&node).expect("the GPU again");
            let mut memory = GbmAllocator::new(GbmDevice::new(file).expect("its memory"), GbmBufferFlags::RENDERING);
            let picture = memory.create_buffer(size.0, size.1, Fourcc::Xrgb8888, &[Modifier::Linear]).expect("a picture");
            Some(Studio { renderer, picture: picture.export().expect("its dmabuf"), size })
        }

        /// The first of the host's windows as it goes to the encoder: `0xRRGGBB` of each pixel.
        fn drawn(&mut self, host: &crate::state::Host) -> impl Fn(i32, i32) -> u32 {
            Composer::new().compose_into(&mut self.renderer, &host.windows[0].window, &[], &mut self.picture, self.size).expect("drawn");
            let (across, whole) = (self.size.0 as i32, Rectangle::from_size((self.size.0 as i32, self.size.1 as i32).into()));
            let picture = self.renderer.bind(&mut self.picture).expect("the picture again");
            let read = self.renderer.copy_framebuffer(&picture, whole, Fourcc::Xbgr8888).expect("read back");
            let pixels = self.renderer.map_texture(&read).expect("its pixels").to_vec();
            move |x, y| {
                let at = ((y * across + x) * 4) as usize;
                u32::from_be_bytes([0, pixels[at], pixels[at + 1], pixels[at + 2]])
            }
        }
    }

    /// **Of two menus that hang from the same window the one opened later is over the other**, with all that hangs from it, and
    /// has the press there; and a menu of a menu is over that.
    #[test]
    fn a_menu_opened_beside_another_is_over_it_and_has_the_press_there() {
        let Some(mut studio) = Studio::new((400, 320)) else { return };
        let mut played = played::a_host();
        let mut client = played.client();
        let (id, shown) = played.window(&mut client);
        played.painted(&mut client, &shown.surface, (400, 320), None, |_, _| GREY);
        let (_, first) = played.menu_of(&mut client, &shown.xdg, (40, 40), (160, 120), RED);
        let (_, _under_it) = played.menu_of(&mut client, &first.xdg, (80, 30), (160, 120), GREEN);
        let (_, _later) = played.menu_of(&mut client, &shown.xdg, (150, 120), (160, 120), BLUE);
        let pixel = studio.drawn(&played.host);
        let window = played.host.windows[0].window.clone();
        // (Each menu's place in the window; a menu is given the press where it is the one seen.)
        let places = [(RED, (40, 40)), (GREEN, (120, 70)), (BLUE, (150, 120))];
        for (what, x, y, colour) in [
            ("the window alone", 10, 10, GREY),
            ("the first menu alone", 60, 60, RED),
            ("its own menu over it", 140, 90, GREEN),
            ("the later one over the first's own", 220, 150, BLUE),
            ("the later one over both", 170, 140, BLUE),
        ] {
            assert_eq!(pixel(x, y), colour, "{what}, as drawn");
            let (_, at) = crate::input::under(&played.host, id, &window, (x as f64, y as f64).into()).expect("the window is there");
            let of = places.iter().find(|(of, _)| *of == colour).map_or((0, 0), |(_, at)| *at);
            assert_eq!((at.x as i32, at.y as i32), of, "{what}, as pressed");
        }
    }

    /// **A window that was larger for a moment, and never drawn so, is drawn as it is.** What changed in it while it was larger
    /// goes past its picture's edge, which the GPU refuses: it was left as it had been before.
    #[test]
    fn a_window_that_was_larger_while_nobody_looked_is_drawn_as_it_is() {
        let Some(mut studio) = Studio::new((200, 200)) else { return };
        let mut played = played::a_host();
        let mut client = played.client();
        let (_, shown) = played.window(&mut client);
        played.painted(&mut client, &shown.surface, (200, 200), Some([0, 0, 200, 200]), |_, _| RED);
        assert_eq!(studio.drawn(&played.host)(100, 100), RED);
        played.painted(&mut client, &shown.surface, (300, 300), Some([0, 0, 300, 300]), |_, _| GREEN);
        played.painted(&mut client, &shown.surface, (200, 200), Some([0, 0, 20, 20]), |x, y| if x < 20 && y < 20 { BLUE } else { GREEN });
        let pixel = studio.drawn(&played.host);
        assert_eq!([pixel(10, 10), pixel(100, 100), pixel(199, 199)], [BLUE, GREEN, GREEN]);
    }
}
