//! **What the room draws, read back**: windows of made-up clients, drawn by the scene's own drawing
//! into a picture the size of one eye of the glasses, and its pixels looked at. With no GPU here
//! (GitHub's runner has no render node) nothing is drawn, and each test says so.
//!
//! `SPATIAND_TEST_PICTURES=<folder>` writes each picture there as a PNG, to be looked at.

use super::*;
use crate::pointer::drawn_and_pressed::{popup, windows};
use crate::state::away_tests::{room, shown_window, turn, Client, Seen};
use crate::state::client_tests::menu;
use crate::window::Placement;
use glam::{DQuat, DVec3};
use smithay::backend::renderer::gles::GlesRenderer;
use spatiand_proto::client::spatiand_xr_surface_v1::{EyeLayout, Layer};
use spatiand_proto::client::spatiand_xr_v1;
use spatiand_render::StereoConfig;
use std::os::fd::AsFd;
use wayland_client::protocol::{wl_shm, wl_surface};
use wayland_protocols::wp::linux_dmabuf::zv1::client::{zwp_linux_buffer_params_v1, zwp_linux_dmabuf_v1};
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};

const EYE: (u32, u32) = (1920, 1080);

/// One eye's view, its top row first.
struct Picture(Vec<u8>);

impl Picture {
    fn at(&self, x: usize, y: usize) -> [i32; 3] {
        let i = (y * EYE.0 as usize + x) * 4;
        [self.0[i] as i32, self.0[i + 1] as i32, self.0[i + 2] as i32]
    }
}

/// A place to draw in: the renderer, the scene, and the picture it draws into.
struct Studio {
    renderer: GlesRenderer,
    scene: Scene,
    text: TextRenderer,
    into: (crate::gl::Framebuffer, u32),
    /// Draw the launcher over the view, settled and with a few applications in it.
    launcher: bool,
}

impl Studio {
    /// With surroundings of one colour.
    fn new(sky: [u8; 3]) -> Option<Studio> {
        let (mut renderer, mut scene, text) = super::gpu_tests::scene()?;
        let mut blank = spatiand_render::Sky::blank();
        blank.rgba.chunks_exact_mut(4).for_each(|p| p[..3].copy_from_slice(&sky));
        let into = renderer
            .with_context(|gl| unsafe {
                scene.set_sky(gl, &blank);
                let picture = upload_raw(gl, EYE.0, EYE.1, &vec![0u8; (EYE.0 * EYE.1 * 4) as usize], false);
                (crate::gl::Framebuffer::over(gl, picture).expect("a framebuffer"), picture)
            })
            .expect("the GL context");
        Some(Studio { renderer, scene, text, into, launcher: false })
    }

    /// A picture of a client's, `rgba` of each of its pixels.
    fn texture(&mut self, (w, h): (u32, u32), rgba: impl Fn(u32, u32) -> [u8; 4]) -> u32 {
        let pixels: Vec<u8> = (0..w * h).flat_map(|i| rgba(i % w, i / w)).collect();
        self.renderer.with_context(|gl| unsafe { upload_raw(gl, w, h, &pixels, false) }).expect("the GL context")
    }

    /// What the left eye of a head turned to `head` sees, as the room draws it on Linux. Kept as
    /// `name`.png where pictures are asked for.
    fn view(&mut self, name: &str, head: DQuat, windows: &[WindowQuad]) -> Picture {
        let fov = (StereoConfig::default().h_fov_deg, StereoConfig::default().v_fov_deg());
        let shell = self.launcher.then(|| {
            let app = |name: &str| spatiand_shell::AppEntry { name: name.into(), exec: name.into(), icon: None, categories: vec![], working_dir: None };
            let mut shell = Shell::new(["Files", "Notes", "Films"].map(app).into(), spatiand_shell::DesktopPanels::ALL, true);
            shell.handle(spatiand_shell::Intent::ToggleLauncher);
            self.scene.anchor_menu(Mode::Launcher, head);
            self.scene.sync_apps(&mut self.renderer, &mut self.text, &shell, false, 48.0).expect("its labels");
            self.scene.finish_arrival();
            shell
        });
        let (scene, into) = (&self.scene, &self.into);
        let (pixels, error) = self
            .renderer
            .with_context(|gl| unsafe {
                gl.BindFramebuffer(ffi::FRAMEBUFFER, into.0.id());
                gl.Viewport(0, 0, EYE.0 as i32, EYE.1 as i32);
                let mut eye = spatiand_render::eye_for(EyeSide::Left, head, DVec3::ZERO, &StereoConfig::default());
                eye.projection = Mat4::from_scale(Vec3::new(1.0, -1.0, 1.0)) * eye.projection;
                scene.draw_sky(gl, &eye);
                scene.draw_windows(gl, &eye, windows);
                if let Some(shell) = &shell {
                    scene.draw_menu(gl, &eye, shell, fov);
                }
                let mut pixels = vec![0u8; (EYE.0 * EYE.1 * 4) as usize];
                gl.ReadPixels(0, 0, EYE.0 as i32, EYE.1 as i32, ffi::RGBA, ffi::UNSIGNED_BYTE, pixels.as_mut_ptr() as *mut _);
                gl.BindFramebuffer(ffi::FRAMEBUFFER, 0);
                (pixels, gl.GetError())
            })
            .expect("the GL context");
        if let Some(folder) = std::env::var_os("SPATIAND_TEST_PICTURES") {
            let opaque: Vec<u8> = pixels.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2], 255]).collect();
            image::save_buffer(std::path::Path::new(&folder).join(format!("{name}.png")), &opaque, EYE.0, EYE.1, image::ColorType::Rgba8).expect("the picture is kept");
        }
        assert_eq!(error, 0, "GL refused something of {name}");
        Picture(pixels)
    }
}

/// Where the left eye of a head turned to `head` sees a point of the room, in pixels.
fn seen(head: DQuat, point: DVec3) -> (f64, f64) {
    let eye = spatiand_render::eye_for(EyeSide::Left, head, DVec3::ZERO, &StereoConfig::default());
    let clip = eye.view_projection() * point.as_vec3().extend(1.0);
    assert!(clip.w > 0.0, "behind the eye");
    ((clip.x / clip.w * 0.5 + 0.5) as f64 * EYE.0 as f64, (0.5 - clip.y / clip.w * 0.5) as f64 * EYE.1 as f64)
}

#[test]
fn a_see_through_part_of_a_window_has_no_line_where_its_strips_meet() {
    let Some(mut studio) = Studio::new([210, 210, 210]) else { return };
    let (mut room, mut clients) = (room(), Vec::new());
    // (Looking a little down, as the eyes are above the room's middle: the whole window is in view.)
    let head = DQuat::from_rotation_y(0.06);
    let size = (1600, 900);
    let white = studio.texture((4, 4), |_, _| [40, 90, 160, 255]);
    let shade = studio.texture((4, 4), |_, _| [0, 0, 0, 128]);
    let mut lines = Vec::new();
    for step in 0..12 {
        // The same window a little further round each time: the seams fall elsewhere among the
        // pixels, as they do all the time under a moving head.
        let placement = Placement { yaw: 0.0007 * step as f64, radius: 1.3, width: 0.62, ..Placement::default() };
        let mut all = windows(&mut room, &mut clients, &[(placement, size)]);
        (all[0].texture, all[0].focused, all[0].fade) = (white, true, 0.6);
        let mut menu = popup(&all[0], (100, 500), (1400, 200));
        (menu.texture, menu.opaque) = (shade, false);
        all[0].popups.push(menu);
        let picture = studio.view(&format!("seams-{step}"), head, &all);
        let frame = crate::pointer::Frame::of(size, &placement);
        let content = |y: f64| (frame.bar + frame.border + y) / frame.height();
        for (what, v) in [("the glass under the picture", 1.0 - frame.border * 0.5 / frame.height()), ("the picture, fading", content(0.3)), ("the menu's shade", content(0.66))] {
            let place = |u: f64| seen(head, crate::pointer::frame_point(size, &placement, u, v));
            let (from, to) = (place(0.15), place(0.85));
            for x in from.0 as usize..to.0 as usize {
                let u = 0.15 + 0.7 * (x as f64 + 0.5 - from.0) / (to.0 - from.0);
                let y = place(u).1 as usize;
                let (left, here, right) = (picture.at(x - 1, y), picture.at(x, y), picture.at(x + 1, y));
                if (0..3).any(|c| (here[c] - left[c]).abs() > 1 && (here[c] - right[c]).abs() > 1) {
                    lines.push((what, step, x, here, left));
                }
            }
        }
    }
    assert!(lines.is_empty(), "{} pixels stand out along a row that is of one colour, as {:?}", lines.len(), &lines[..lines.len().min(6)]);
}

#[test]
fn windows_pinned_to_the_glass_are_each_seen_whole() {
    let Some(mut studio) = Studio::new([0, 0, 0]) else { return };
    let (mut room, mut clients) = (room(), Vec::new());
    let head = DQuat::from_rotation_z(0.4) * DQuat::from_rotation_y(-0.1);
    let colours: [[u8; 3]; 4] = [[220, 30, 30], [30, 200, 30], [40, 60, 230], [210, 200, 40]];
    let plain = colours.map(|[r, g, b]| studio.texture((4, 4), move |_, _| [r, g, b, 255]));
    let view = crate::pip::view_of(&StereoConfig::default());
    for (size, shapes) in [
        (spatiand_render::pip::Size::Small, vec![(1280, 720); 4]),
        (spatiand_render::pip::Size::Large, vec![(1280, 720); 3]),
        (spatiand_render::pip::Size::Small, vec![(720, 1280), (1280, 720), (1280, 720), (1024, 768)]),
    ] {
        let places: Vec<_> = shapes.iter().map(|shape| (Placement::default(), *shape)).collect();
        let mut all = windows(&mut room, &mut clients, &places);
        for (quad, plain) in all.iter_mut().zip(plain) {
            quad.texture = plain;
            room.state.layout.set_pinned(&quad.window, true);
        }
        crate::pip::lock(&mut all, crate::pip::Settings { size, ..Default::default() }, &room.state.layout, head, &view);
        let picture = studio.view(&format!("pinned-{size:?}-{}x{}", shapes[0].0, shapes[0].1), head, &all);
        for (n, shape) in shapes.iter().enumerate() {
            let pixels = (0..EYE.1 as usize).flat_map(|y| (0..EYE.0 as usize).map(move |x| (x, y))).filter(|(x, y)| (0..3).all(|c| (picture.at(*x, *y)[c] - colours[n][c] as i32).abs() <= 1)).count();
            let wide = 2.0 * (size.width_deg().to_radians() * 0.5).tan() / (2.0 * (StereoConfig::default().h_fov_deg.to_radians() * 0.5).tan()) * EYE.0 as f64;
            let whole = wide * wide * shape.1 as f64 / shape.0 as f64;
            assert!(pixels as f64 > whole * 0.97, "{size:?}, the one pinned as number {n} of {}: {pixels} of its {whole:.0} pixels are seen", shapes.len());
        }
        for quad in &all {
            room.state.layout.set_pinned(&quad.window, false);
        }
    }
}

/// A pixel of a window's own picture, where it is in the room.
fn on_window(window: &WindowQuad, x: f64, y: f64) -> DVec3 {
    let (w, h) = (window.pixels.0 as f64, window.pixels.1 as f64);
    let width = window.placement.width;
    let (at, _) = crate::window::on_cylinder(window.placement.bend_radius().unwrap_or(1e6), (0.5 - x / w) * width, (0.5 - y / h) * width * h / w);
    window.placement.position() + window.placement.orientation() * at
}

#[test]
fn a_menu_opened_beside_another_is_over_it_and_has_the_press_there() {
    let Some(mut studio) = Studio::new([0, 0, 0]) else { return };
    let mut room = room();
    let mut client = Client::new(&mut room);
    let (surface, xdg, _toplevel, _) = shown_window(&mut room, &mut client, 6);
    let paint = |client: &Client, surface: &_, size: (i32, i32), [r, g, b]: [u8; 3]| {
        client.draw_these(surface, size, &[b, g, r, 255].repeat((size.0 * size.1) as usize), wl_shm::Format::Xrgb8888);
    };
    paint(&client, &surface, (800, 500), [90, 90, 90]);
    let (red, green, blue) = ([220, 30, 30], [30, 200, 30], [40, 60, 230]);
    // A menu, a submenu of it, and another menu of the window opened after both, over a part of
    // each.
    let size = (300, 200);
    let mut menus = Vec::new();
    for (of, at, colour) in [(None, (100, 100), red), (Some(0), (150, 50), green), (None, (300, 200), blue)] {
        let menu = menu(&client, of.map_or(&xdg, |n: usize| &menus[n]), at, size);
        menu.0.commit();
        turn(&mut room, &mut client);
        paint(&client, &menu.0, size, colour);
        turn(&mut room, &mut client);
        menus.push(menu.1);
    }
    let all = collect_windows(&mut studio.renderer, &room.state);
    assert_eq!((all.len(), all[0].popups.len()), (1, 3));
    let head = DQuat::from_rotation_z(all[0].placement.yaw);
    let picture = studio.view("menus", head, &all);
    let eye = crate::scene::eye_centre(head, &StereoConfig::default());
    for (what, x, y, colour) in [("the first menu alone", 150.0, 150.0, red), ("its submenu over it", 300.0, 180.0, green), ("the newer menu over the submenu", 480.0, 300.0, blue), ("the newer menu over both", 380.0, 280.0, blue)] {
        let point = on_window(&all[0], x, y);
        let at = seen(head, point);
        assert_eq!(picture.at(at.0 as usize, at.1 as usize), colour.map(i32::from), "{what}, as drawn");
        let aim = crate::pointer::aim(Ray { origin: eye, direction: (point - eye).normalize() }, &all);
        let pressed = &all[0].popups[aim.popup.expect("a menu is there").1];
        let drawn_there = all[0].popups.iter().rfind(|p| (p.offset.0 as f64..(p.offset.0 + 300) as f64).contains(&x) && (p.offset.1 as f64..(p.offset.1 + 200) as f64).contains(&y)).unwrap();
        assert!(pressed.surface == drawn_there.surface, "{what}, as pressed");
    }
}

wayland_client::delegate_noop!(Seen: ignore zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1);
wayland_client::delegate_noop!(Seen: ignore zwp_linux_buffer_params_v1::ZwpLinuxBufferParamsV1);
wayland_client::delegate_noop!(Seen: wp_viewporter::WpViewporter);
wayland_client::delegate_noop!(Seen: wp_viewport::WpViewport);

/// A client whose one surface is all that is around the buddy, in the layer and with the eyes it
/// says; its picture is given by each test.
struct Surroundings {
    room: crate::state::away_tests::Room,
    client: Client,
    surface: wl_surface::WlSurface,
    _kept: Box<dyn std::any::Any>,
}

impl Surroundings {
    fn new(studio: &Studio, layer: Layer, eyes: EyeLayout) -> Surroundings {
        let mut room = room();
        crate::dmabuf::advertise(&mut room.state, &studio.renderer);
        let mut client = Client::new(&mut room);
        let (surface, xdg, toplevel, _) = shown_window(&mut room, &mut client, 6);
        let xr: spatiand_xr_v1::SpatiandXrV1 = client.bind("spatiand_xr_v1", 13);
        let own = xr.get_xr_surface(&surface, &client.queue.handle(), ());
        own.set_eye_layout(eyes);
        own.set_layer(layer);
        Surroundings { room, client, surface, _kept: Box::new((xdg, toplevel, xr, own)) }
    }

    /// `picture`, `size` large, in shared memory: what the room has always shown as it is.
    fn in_memory(&mut self, size: (u32, u32), picture: impl Fn(u32, u32) -> [u8; 3]) {
        let pixels: Vec<u8> = (0..size.0 * size.1).flat_map(|i| { let [r, g, b] = picture(i % size.0, i / size.0); [b, g, r, 255] }).collect();
        self.client.draw_these(&self.surface, (size.0 as i32, size.1 as i32), &pixels, wl_shm::Format::Xrgb8888);
        turn(&mut self.room, &mut self.client);
    }

    /// The same as a hardware decoder hands over a film: NV12, in the GPU's memory.
    fn decoded(&mut self, studio: &mut Studio, size: (u32, u32), picture: impl Fn(u32, u32) -> [u8; 3]) {
        use smithay::reexports::gbm;
        let (w, h) = size;
        // BT.601, narrow range: what EGL takes it to be when nothing is said.
        let yuv = |[r, g, b]: [u8; 3]| {
            let (r, g, b) = (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
            [16.0 + 65.481 * r + 128.553 * g + 24.966 * b, 128.0 - 37.797 * r - 74.203 * g + 112.0 * b, 128.0 + 112.0 * r - 93.786 * g - 18.214 * b].map(|v| v.round() as u8)
        };
        let node = std::fs::OpenOptions::new().read(true).write(true).open("/dev/dri/renderD128").expect("the GPU");
        let device = gbm::Device::new(node).expect("its memory");
        let mut bo = device.create_buffer_object::<()>(w, h * 3 / 2, gbm::Format::R8, gbm::BufferObjectFlags::LINEAR).expect("a buffer");
        let stride = bo.stride();
        bo.map_mut(0, 0, w, h * 3 / 2, |map| {
            let at = map.stride() as usize;
            let bytes = map.buffer_mut();
            for (x, y) in (0..h).flat_map(|y| (0..w).map(move |x| (x, y))) {
                let [luma, u, v] = yuv(picture(x, y));
                bytes[y as usize * at + x as usize] = luma;
                if x % 2 == 0 && y % 2 == 0 {
                    let i = (h + y / 2) as usize * at + x as usize;
                    (bytes[i], bytes[i + 1]) = (u, v);
                }
            }
        })
        .expect("the buffer is written");
        let fd = bo.fd().expect("its descriptor");
        let qh = self.client.queue.handle();
        let dmabuf: zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1 = self.client.bind("zwp_linux_dmabuf_v1", 3);
        let params = dmabuf.create_params(&qh, ());
        params.add(fd.as_fd(), 0, 0, stride, 0, 0);
        params.add(fd.as_fd(), 1, stride * h, stride, 0, 0);
        let buffer = params.create_immed(w as i32, h as i32, gbm::Format::Nv12 as u32, zwp_linux_buffer_params_v1::Flags::empty(), &qh, ());
        turn(&mut self.room, &mut self.client);
        crate::dmabuf::settle(&mut self.room.state, &mut studio.renderer);
        self.surface.attach(Some(&buffer), 0, 0);
        self.surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
        self.surface.commit();
        turn(&mut self.room, &mut self.client);
    }

    /// The left eye's view of it, as a room loop hands it to the scene; with the launcher open
    /// over it where `bubbles`, whose glass it is seen in.
    fn view(&self, studio: &mut Studio, name: &str, bubbles: bool) -> Picture {
        let head = DQuat::from_rotation_z(0.2);
        let over = sky_surface(&mut studio.renderer, &self.room.state);
        studio.scene.set_sky_override(over);
        let projection = projection_surface(&mut studio.renderer, &self.room.state, crate::pose::eye_fovs(&StereoConfig::default()));
        studio.scene.set_projection(projection);
        assert!(over.is_some() || projection.is_some(), "{name}: the application is not the room");
        studio.launcher = bubbles;
        let picture = studio.view(name, head, &[]);
        studio.launcher = false;
        picture
    }
}

/// Of two views of one picture, how many pixels are not alike. (A picture of half the colour's
/// resolution differs by a little everywhere, and along an edge between two colours by more.)
fn unlike(a: &Picture, b: &Picture) -> usize {
    a.0.chunks_exact(4).zip(b.0.chunks_exact(4)).filter(|(a, b)| (0..3).any(|c| a[c].abs_diff(b[c]) > 12)).count()
}

/// A panorama, or two eyes' views: no two parts of it alike, so that any other place, size or
/// colour of it shows.
fn patches(x: u32, y: u32) -> [u8; 3] {
    let n = (x / 128 + 16 * (y / 128)) * 77;
    [40 + (n % 7 * 30) as u8, 40 + (n / 7 % 7 * 30) as u8, 40 + (n / 49 % 7 * 30) as u8]
}

#[test]
fn a_film_or_an_application_all_around_that_only_the_gpu_may_read_is_shown_as_it_is() {
    let Some(mut studio) = Studio::new([0, 0, 0]) else { return };
    let size = (2048, 1024);
    for (name, layer, eyes, bubbles) in [
        ("film-360", Layer::Equirect360, EyeLayout::Mono, false),
        ("film-180-two-eyes", Layer::Equirect180, EyeLayout::SideBySide, false),
        ("film-360-in-the-bubbles", Layer::Equirect360, EyeLayout::Mono, true),
        ("eye-views", Layer::Projection, EyeLayout::SideBySide, false),
    ] {
        let mut around = Surroundings::new(&studio, layer, eyes);
        around.in_memory(size, patches);
        let plain = around.view(&mut studio, &format!("{name}-in-memory"), bubbles);
        around.decoded(&mut studio, size, patches);
        let decoded = around.view(&mut studio, &format!("{name}-decoded"), bubbles);
        let wrong = unlike(&plain, &decoded);
        assert!(wrong < 2_000_000 / 20, "{name}: {wrong} of {} pixels are not the picture's", EYE.0 * EYE.1);
    }
}

#[test]
fn a_film_all_around_is_the_part_of_its_picture_the_application_says() {
    let Some(mut studio) = Studio::new([0, 0, 0]) else { return };
    let (size, filled) = ((2048, 1024), (2048, 1152));
    // As a decoder hands over a film whose height is none of its own: rows after the last that are
    // not the film's, which the application leaves out by a viewport.
    let with_rows = |x: u32, y: u32| if y < size.1 { patches(x, y) } else { [255, 0, 255] };
    for (name, layer, eyes) in [("part-360", Layer::Equirect360, EyeLayout::Mono), ("part-180-over-under", Layer::Equirect180, EyeLayout::TopBottom)] {
        let mut around = Surroundings::new(&studio, layer, eyes);
        around.in_memory(size, patches);
        let film = around.view(&mut studio, &format!("{name}-alone"), false);
        let viewporter: wp_viewporter::WpViewporter = around.client.bind("wp_viewporter", 1);
        let viewport = viewporter.get_viewport(&around.surface, &around.client.queue.handle(), ());
        viewport.set_source(0.0, 0.0, size.0 as f64, size.1 as f64);
        around.in_memory(filled, with_rows);
        let in_memory = unlike(&film, &around.view(&mut studio, &format!("{name}-in-memory"), false));
        around.decoded(&mut studio, filled, with_rows);
        let decoded = unlike(&film, &around.view(&mut studio, &format!("{name}-decoded"), false));
        // (Some are, at the edges between two colours: a part is sampled from the middle of its
        // outermost pixels, so a place in it is up to half a pixel of the film's off.)
        assert!(in_memory < 2_000_000 / 20 && decoded < 2_000_000 / 20, "{name}: {in_memory} pixels from memory and {decoded} decoded are not the film's");
    }
}

#[test]
fn what_is_told_once_of_a_window_is_kept_with_it_alone() {
    let mut room = room();
    let mut client = Client::new(&mut room);
    let surfaces = [0, 1].map(|_| {
        let (_, _, _, window) = shown_window(&mut room, &mut client, 6);
        window.toplevel().expect("its toplevel").wl_surface().clone()
    });
    for surface in &surfaces {
        assert_eq!([0, 0, 5, 0, 5, 7].map(|reason| note_once(reason, surface)), [true, false, true, false, false, true]);
        assert_eq!([(4, 4), (4, 4), (8, 4), (4, 4)].map(|size| note_surface_size(surface, size)), [true, false, true, true]);
        // In the surface's own memory, which goes when it does: nothing of it is anywhere else.
        smithay::wayland::compositor::with_states(surface, |states| {
            assert!(states.data_map.get::<Told>().is_some() && states.data_map.get::<SizeSeen>().is_some());
        });
    }
}
