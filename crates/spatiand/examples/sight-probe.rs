//! **A made-up window of known colours**, for the rig that checks what the room's assistant is
//! shown of a window (`tools/spatipal-e2e.py`, case `sight`): one window of one kind, drawn
//! the way that kind of window comes to the room, with a picture known to the pixel.
//!
//! ```text
//! target/debug/examples/sight-probe <kind>
//! ```
//!
//! Every window is 640 by 400 and its picture four quarters: red at the top left, green at the
//! top right, blue at the bottom left and white at the bottom right. What the kinds add to it:
//!
//! - `plain`: in shared memory.
//! - `nv12`: the same picture as an NV12 dmabuf, linear, as a hardware decoder hands one over --
//!   a format the GPU can sample and not draw into, which the room imports as an EXTERNAL
//!   texture. `nv12i` is the same said with no modifier (implicit), as some clients send it.
//! - `dmabuf`: the same picture as a linear ARGB8888 dmabuf: what the room's own client for a
//!   host's window posts on Linux (`remote/client.rs`, the decoder's picture converted).
//! - `sub`: plain, with a subsurface over its green quarter: yellow, 160 by 120 at (440, 40).
//! - `menu`: plain, with a menu open over its blue quarter: magenta, 200 by 120 at (40, 240)
//!   (an `xdg_popup`, opened again whenever the room closes it).
//! - `sbs`: side by side (`spatiand_xr_v1`): a buffer of 1280 by 400 shown at 640 by 400, the
//!   left eye's half the four quarters and the right eye's all cyan.
//! - `env`: the surroundings: an equirect 360 layer (`spatiand_xr_v1`), all orange.
//! - `secret`: plain, as SpatiKey's (its application id): a window the assistant never sees.
//! - `room`: an application that becomes the room and stops being it, as a page's WebXR session
//!   in SpatiMesh does (`tools/spatipal-e2e.py`, case `roomback`): two plain windows, `sight room
//!   a` and `sight room b`, then 25 seconds on a third, `sight room`, side by side and made the
//!   room (`projection`), which 10 seconds later is a window again (`window`, `mono`) and 5 seconds
//!   after that is closed.
//! - `second`: a plain window, `sight second a`, then 20 seconds on a second one, `sight second b`,
//!   opened over it as a page's `window.open` window is and closed 10 seconds later
//!   (`tools/spatipal-e2e.py`, case `windowback`).
//! - `away`: two windows that draw a new picture at every frame callback, as an animation does,
//!   and say each second how many callbacks came and how many pictures they drew, and what
//!   they are told. `sight away a` binds `xdg_wm_base` 6 and heeds the toplevel state
//!   `suspended`, as Chromium does: told it, it draws nothing (it still asks for frame
//!   callbacks); told it has gone, it draws at once. `sight away old`, on a second connection,
//!   binds `xdg_wm_base` 5, which may not be told it, and draws on. Once `sight away a` has been
//!   told it is away and then that it is shown again, 5 seconds later a third window, `sight away
//!   room`, is the room for 12 seconds (side by side, `projection`), then a window again for 5,
//!   then closed (`tools/spatipal-e2e.py`, case `awayback`).
//!
//! The title is `sight <kind>`. What it did is said on its standard error. A test client, not
//! one of Spatiand's applications: it speaks Wayland by hand, to hand the room exactly the
//! buffers a kind of window does.

#[cfg(target_os = "linux")]
mod probe {
    use std::os::fd::{AsFd, FromRawFd, OwnedFd};

    use smithay::reexports::gbm;
    use spatiand_proto::client::{spatiand_xr_surface_v1, spatiand_xr_v1};
    use wayland_client::globals::{registry_queue_init, GlobalListContents};
    use wayland_client::protocol::{
        wl_buffer, wl_callback, wl_compositor, wl_registry, wl_shm, wl_shm_pool, wl_subcompositor, wl_subsurface, wl_surface,
    };
    use wayland_client::{delegate_noop, Connection, Dispatch, Proxy, QueueHandle};
    use wayland_protocols::wp::linux_dmabuf::zv1::client::{zwp_linux_buffer_params_v1, zwp_linux_dmabuf_v1};
    use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
    use wayland_protocols::xdg::shell::client::{xdg_popup, xdg_positioner, xdg_surface, xdg_toplevel, xdg_wm_base};

    const W: u32 = 640;
    const H: u32 = 400;
    const SPATIKEY: &str = "id.prasetya.spatiand.spatikey";

    /// The four quarters, as (r, g, b).
    pub fn quarters(x: u32, y: u32) -> [u8; 3] {
        match (x < W / 2, y < H / 2) {
            (true, true) => [255, 0, 0],
            (false, true) => [0, 255, 0],
            (true, false) => [0, 0, 255],
            (false, false) => [255, 255, 255],
        }
    }

    /// BT.601, narrow range: what EGL takes a YUV dmabuf to be when nothing is said of it.
    fn yuv([r, g, b]: [u8; 3]) -> (u8, u8, u8) {
        let (r, g, b) = (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
        let y = 16.0 + 65.481 * r + 128.553 * g + 24.966 * b;
        let u = 128.0 - 37.797 * r - 74.203 * g + 112.0 * b;
        let v = 128.0 + 112.0 * r - 93.786 * g - 18.214 * b;
        (y.round() as u8, u.round() as u8, v.round() as u8)
    }

    #[derive(Default)]
    struct State {
        /// The toplevel's first configure has come and been answered.
        configured: bool,
        /// The menu's surface has been configured and is waiting for its picture.
        popup_configured: bool,
        /// The room closed the menu (`popup_done`): opened again.
        popup_gone: bool,
        closed: bool,
        /// The room window of kind `room` has been configured (its xdg surface is 2).
        room_configured: std::sync::Arc<std::sync::atomic::AtomicBool>,
        /// Kind `away`: what its window was told, and what it drew.
        away: Away,
    }

    /// One window of kind `away` (its toplevel's user data is [`Watched`]).
    #[derive(Default)]
    struct Away {
        /// The last configure said `suspended`.
        suspended: bool,
        /// What a configure said since this was last looked at: `suspended` or not.
        told: Option<bool>,
        /// A frame callback has come since the last picture or frame asked for.
        frame_done: bool,
        /// A frame callback has been asked for and has not come yet.
        asked: bool,
        /// Frame callbacks come and pictures drawn since `since`.
        callbacks: u32,
        pictures: u32,
        since: Option<std::time::Instant>,
        /// The buffer drawn last: they take turns.
        turn: usize,
    }

    /// The user data of a toplevel of kind `away`, whose states are read.
    struct Watched;

    impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
        fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
    }

    impl Dispatch<xdg_wm_base::XdgWmBase, ()> for State {
        fn event(_: &mut Self, wm: &xdg_wm_base::XdgWmBase, event: xdg_wm_base::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
            if let xdg_wm_base::Event::Ping { serial } = event {
                wm.pong(serial);
            }
        }
    }

    /// The window's own xdg surface is 0, the menu's 1, the room's or the second window's of kind
    /// `second` 2.
    impl Dispatch<xdg_surface::XdgSurface, u32> for State {
        fn event(state: &mut Self, surface: &xdg_surface::XdgSurface, event: xdg_surface::Event, which: &u32, _: &Connection, _: &QueueHandle<Self>) {
            if let xdg_surface::Event::Configure { serial } = event {
                surface.ack_configure(serial);
                match *which {
                    0 => state.configured = true,
                    2 => state.room_configured.store(true, std::sync::atomic::Ordering::Release),
                    // The second plain window of kind `room` (3) is drawn once, as it is made.
                    3 => {}
                    _ => state.popup_configured = true,
                }
            }
        }
    }

    impl Dispatch<xdg_toplevel::XdgToplevel, ()> for State {
        fn event(state: &mut Self, _: &xdg_toplevel::XdgToplevel, event: xdg_toplevel::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
            if let xdg_toplevel::Event::Close = event {
                state.closed = true;
            }
        }
    }

    /// Kind `away`: whether a configure says `suspended` (9 in xdg-shell's `state`).
    impl Dispatch<xdg_toplevel::XdgToplevel, Watched> for State {
        fn event(state: &mut Self, _: &xdg_toplevel::XdgToplevel, event: xdg_toplevel::Event, _: &Watched, _: &Connection, _: &QueueHandle<Self>) {
            match event {
                xdg_toplevel::Event::Configure { states, .. } => {
                    let suspended = states.chunks_exact(4).any(|s| u32::from_ne_bytes([s[0], s[1], s[2], s[3]]) == u32::from(xdg_toplevel::State::Suspended));
                    state.away.told = Some(suspended);
                }
                xdg_toplevel::Event::Close => state.closed = true,
                _ => {}
            }
        }
    }

    impl Dispatch<wl_callback::WlCallback, ()> for State {
        fn event(state: &mut Self, _: &wl_callback::WlCallback, event: wl_callback::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
            if let wl_callback::Event::Done { .. } = event {
                state.away.frame_done = true;
                state.away.asked = false;
            }
        }
    }

    impl Dispatch<xdg_popup::XdgPopup, ()> for State {
        fn event(state: &mut Self, _: &xdg_popup::XdgPopup, event: xdg_popup::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
            if let xdg_popup::Event::PopupDone = event {
                state.popup_gone = true;
            }
        }
    }

    delegate_noop!(State: ignore wl_compositor::WlCompositor);
    delegate_noop!(State: ignore wl_subcompositor::WlSubcompositor);
    delegate_noop!(State: ignore wl_subsurface::WlSubsurface);
    delegate_noop!(State: ignore wl_surface::WlSurface);
    delegate_noop!(State: ignore wl_shm::WlShm);
    delegate_noop!(State: ignore wl_shm_pool::WlShmPool);
    delegate_noop!(State: ignore wl_buffer::WlBuffer);
    delegate_noop!(State: ignore xdg_positioner::XdgPositioner);
    delegate_noop!(State: ignore zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1);
    delegate_noop!(State: ignore zwp_linux_buffer_params_v1::ZwpLinuxBufferParamsV1);
    delegate_noop!(State: ignore wp_viewporter::WpViewporter);
    delegate_noop!(State: ignore wp_viewport::WpViewport);
    delegate_noop!(State: ignore spatiand_xr_v1::SpatiandXrV1);
    delegate_noop!(State: ignore spatiand_xr_surface_v1::SpatiandXrSurfaceV1);

    fn say(kind: &str, what: impl std::fmt::Display) {
        eprintln!("sight-probe {kind}: {what}");
    }

    /// A buffer in shared memory, XRGB, whose pixel at (x, y) is `colour(x, y)`.
    fn shm_buffer(shm: &wl_shm::WlShm, qh: &QueueHandle<State>, (w, h): (u32, u32), colour: impl Fn(u32, u32) -> [u8; 3]) -> wl_buffer::WlBuffer {
        let size = (w * h * 4) as usize;
        let mut pixels = vec![0u8; size];
        for y in 0..h {
            for x in 0..w {
                let [r, g, b] = colour(x, y);
                let i = ((y * w + x) * 4) as usize;
                pixels[i..i + 4].copy_from_slice(&[b, g, r, 255]);
            }
        }
        // SAFETY: a new descriptor, owned from here.
        let fd = unsafe { OwnedFd::from_raw_fd(libc::memfd_create(c"sight-probe".as_ptr(), libc::MFD_CLOEXEC)) };
        let mut file = std::fs::File::from(fd);
        std::io::Write::write_all(&mut file, &pixels).expect("the picture written to shared memory");
        let pool = shm.create_pool(file.as_fd(), size as i32, qh, ());
        let buffer = pool.create_buffer(0, w as i32, h as i32, (w * 4) as i32, wl_shm::Format::Xrgb8888, qh, ());
        pool.destroy();
        buffer
    }

    /// The four quarters as a dmabuf of the GPU's, linear: NV12 (Y, then U and V together at
    /// half the size, in one buffer object) or ARGB8888.
    fn dmabuf(kind: &str, dmabuf: &zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1, qh: &QueueHandle<State>, nv12: bool) -> Result<wl_buffer::WlBuffer, String> {
        let node = std::fs::OpenOptions::new().read(true).write(true).open("/dev/dri/renderD128").map_err(|e| format!("no render node: {e}"))?;
        let device = gbm::Device::new(node).map_err(|e| format!("no GBM device: {e}"))?;
        let (format, rows) = if nv12 { (gbm::Format::R8, H * 3 / 2) } else { (gbm::Format::Argb8888, H) };
        let mut bo = device
            .create_buffer_object::<()>(W, rows, format, gbm::BufferObjectFlags::LINEAR)
            .map_err(|e| format!("no buffer object of {W}x{rows} {format:?}: {e}"))?;
        let stride = bo.stride();
        bo.map_mut(0, 0, W, rows, |map| {
            let at = map.stride() as usize;
            let bytes = map.buffer_mut();
            for y in 0..H {
                for x in 0..W {
                    let colour = quarters(x, y);
                    if nv12 {
                        bytes[y as usize * at + x as usize] = yuv(colour).0;
                    } else {
                        let [r, g, b] = colour;
                        let i = y as usize * at + x as usize * 4;
                        bytes[i..i + 4].copy_from_slice(&[b, g, r, 255]);
                    }
                }
            }
            if nv12 {
                // The chroma, a pair for each two by two of the picture, from the second half of
                // the rows on.
                for y in 0..H / 2 {
                    for x in 0..W / 2 {
                        let (_, u, v) = yuv(quarters(x * 2, y * 2));
                        let i = (H + y) as usize * at + x as usize * 2;
                        bytes[i] = u;
                        bytes[i + 1] = v;
                    }
                }
            }
        })
        .map_err(|e| format!("the buffer object could not be written: {e}"))?;
        let fd = bo.fd().map_err(|e| format!("no descriptor for the buffer object: {e}"))?;
        // Linear, as asked for, and said so -- or, for `nv12i`, not said (an implicit modifier).
        let modifier: u64 = if kind.ends_with('i') { bo.modifier().into() } else { 0 };
        let params = dmabuf.create_params(qh, ());
        params.add(fd.as_fd(), 0, 0, stride, (modifier >> 32) as u32, (modifier & 0xffff_ffff) as u32);
        let fourcc = if nv12 {
            params.add(fd.as_fd(), 1, stride * H, stride, (modifier >> 32) as u32, (modifier & 0xffff_ffff) as u32);
            gbm::Format::Nv12 as u32
        } else {
            gbm::Format::Argb8888 as u32
        };
        let buffer = params.create_immed(W as i32, H as i32, fourcc, zwp_linux_buffer_params_v1::Flags::empty(), qh, ());
        params.destroy();
        say(kind, format!("a {} dmabuf of {W}x{H}, stride {stride}, modifier {modifier:#x}", if nv12 { "NV12" } else { "ARGB8888" }));
        // The buffer object may go: the room holds the memory through the descriptor.
        drop(bo);
        Ok(buffer)
    }

    /// A window of the application's own that becomes the room for `room_for` seconds, side by
    /// side and `projection`, then is a window again for `window_for` seconds, then is closed, as
    /// a page's WebXR session's window is (kinds `room` and `away`). Its xdg surface is 2.
    #[allow(clippy::too_many_arguments)]
    fn be_the_room(
        kind: &str,
        title: &str,
        (compositor, wm, shm, xr): (&wl_compositor::WlCompositor, &xdg_wm_base::XdgWmBase, &wl_shm::WlShm, Option<spatiand_xr_v1::SpatiandXrV1>),
        qh: &QueueHandle<State>,
        connection: &Connection,
        configured: &std::sync::atomic::AtomicBool,
        room_for: u64,
        window_for: u64,
    ) {
        use std::sync::atomic::Ordering;
        let Some(xr) = xr else {
            say(kind, "no spatiand_xr_v1: nothing becomes the room");
            return;
        };
        let room = compositor.create_surface(qh, ());
        let room_xdg = wm.get_xdg_surface(&room, qh, 2);
        let room_toplevel = room_xdg.get_toplevel(qh, ());
        room_toplevel.set_title(title.to_string());
        room_toplevel.set_app_id(format!("sight.{kind}"));
        let room_xr = xr.get_xr_surface(&room, qh, ());
        room.commit();
        let _ = connection.flush();
        while !configured.load(Ordering::Acquire) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        room_xr.set_eye_layout(spatiand_xr_surface_v1::EyeLayout::SideBySide);
        room_xr.set_layer(spatiand_xr_surface_v1::Layer::Projection);
        let eyes = shm_buffer(shm, qh, (W * 2, H), |x, y| if x < W { quarters(x, y) } else { [0, 255, 255] });
        room.attach(Some(&eyes), 0, 0);
        room.damage_buffer(0, 0, i32::MAX, i32::MAX);
        room.commit();
        let _ = connection.flush();
        say(kind, format!("{title} is the room"));
        std::thread::sleep(std::time::Duration::from_secs(room_for));
        room_xr.set_layer(spatiand_xr_surface_v1::Layer::Window);
        room_xr.set_eye_layout(spatiand_xr_surface_v1::EyeLayout::Mono);
        room.commit();
        let _ = connection.flush();
        say(kind, format!("{title} is a window again"));
        // Then closed, as a session's window is when its page's session has ended.
        std::thread::sleep(std::time::Duration::from_secs(window_for));
        room_xr.destroy();
        room_toplevel.destroy();
        room_xdg.destroy();
        room.destroy();
        let _ = connection.flush();
        say(kind, format!("{title} is closed"));
        std::thread::sleep(std::time::Duration::from_secs(3600));
        drop(eyes);
    }

    /// Kind `away`'s two pictures, which its windows draw in turn: the four quarters, and the
    /// same at half their brightness.
    fn away_pictures(shm: &wl_shm::WlShm, qh: &QueueHandle<State>) -> [wl_buffer::WlBuffer; 2] {
        [shm_buffer(shm, qh, (W, H), quarters), shm_buffer(shm, qh, (W, H), |x, y| quarters(x, y).map(|c| c / 2))]
    }

    /// Kind `away`: a window's turn after a dispatch. What it was told is said, and heeded where
    /// it `heeds` (told `suspended` it draws nothing until told the state has gone, and then
    /// draws at once); at each frame callback it draws its next picture -- away, it only asks for
    /// the next callback -- and each second it says how many callbacks came and how many pictures
    /// it drew. Whether it has just been told it is shown again after being away.
    fn away_turn(name: &str, state: &mut State, surface: &wl_surface::WlSurface, pictures: &[wl_buffer::WlBuffer; 2], qh: &QueueHandle<State>, heeds: bool) -> bool {
        let mut back = false;
        let mut draw = false;
        if let Some(suspended) = state.away.told.take() {
            if suspended != state.away.suspended {
                say(name, if suspended { "told it is suspended" } else { "told it is no longer suspended" });
                back = state.away.suspended && !suspended;
                state.away.suspended = suspended;
                draw = back && heeds;
            }
        }
        if std::mem::take(&mut state.away.frame_done) {
            state.away.callbacks += 1;
            draw = true;
        }
        if draw {
            if !(heeds && state.away.suspended) {
                state.away.turn ^= 1;
                surface.attach(Some(&pictures[state.away.turn]), 0, 0);
                surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
                state.away.pictures += 1;
            }
            if !state.away.asked {
                surface.frame(qh, ());
                state.away.asked = true;
            }
            surface.commit();
        }
        let since = *state.away.since.get_or_insert_with(std::time::Instant::now);
        if since.elapsed() >= std::time::Duration::from_secs(1) {
            say(
                name,
                format!(
                    "{} frame callbacks, {} pictures in {:.1} s{}",
                    state.away.callbacks,
                    state.away.pictures,
                    since.elapsed().as_secs_f64(),
                    if state.away.suspended { ", suspended" } else { "" }
                ),
            );
            state.away.callbacks = 0;
            state.away.pictures = 0;
            state.away.since = Some(std::time::Instant::now());
        }
        back
    }

    /// Kind `away`'s `sight away old`: a client that binds `xdg_wm_base` 5, on a connection of
    /// its own, drawing at every frame callback for as long as the room is there.
    fn away_old() {
        let name = "sight away old";
        let Ok(connection) = Connection::connect_to_env() else {
            say("away", "no second connection: there is no sight away old");
            return;
        };
        let Ok((globals, mut queue)) = registry_queue_init::<State>(&connection) else { return };
        let qh = queue.handle();
        let compositor: wl_compositor::WlCompositor = globals.bind(&qh, 4..=6, ()).expect("wl_compositor");
        let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ()).expect("wl_shm");
        let wm: xdg_wm_base::XdgWmBase = globals.bind(&qh, 1..=5, ()).expect("xdg_wm_base");
        let surface = compositor.create_surface(&qh, ());
        let xdg = wm.get_xdg_surface(&surface, &qh, 0);
        let toplevel = xdg.get_toplevel(&qh, Watched);
        toplevel.set_title(name.to_string());
        toplevel.set_app_id("sight.away".to_string());
        surface.commit();
        let mut state = State::default();
        while !state.configured {
            if queue.blocking_dispatch(&mut state).is_err() {
                return;
            }
        }
        say("away", format!("{name} is shown, xdg_wm_base {}", wm.version()));
        let pictures = away_pictures(&shm, &qh);
        state.away.frame_done = true;
        loop {
            away_turn(name, &mut state, &surface, &pictures, &qh, false);
            if queue.blocking_dispatch(&mut state).is_err() || state.closed {
                break;
            }
        }
    }

    pub fn main() {
        let kind = std::env::args().nth(1).unwrap_or_else(|| "plain".into());
        let connection = Connection::connect_to_env().expect("a Wayland display to speak to");
        let (globals, mut queue) = registry_queue_init::<State>(&connection).expect("the room's globals");
        let qh = queue.handle();
        let compositor: wl_compositor::WlCompositor = globals.bind(&qh, 4..=6, ()).expect("wl_compositor");
        let subcompositor: wl_subcompositor::WlSubcompositor = globals.bind(&qh, 1..=1, ()).expect("wl_subcompositor");
        let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ()).expect("wl_shm");
        // Kind `away` is told `suspended`, which only a client of version 6 may be.
        let wm: xdg_wm_base::XdgWmBase = globals.bind(&qh, 1..=if kind == "away" { 6 } else { 5 }, ()).expect("xdg_wm_base");
        let linux_dmabuf: Option<zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1> = globals.bind(&qh, 3..=3, ()).ok();
        // Only the side-by-side window and the surroundings need these: a host's compositor, where
        // a window is started for a room to see it as a host's (case `sightremote`), has neither.
        let viewporter: Option<wp_viewporter::WpViewporter> = globals.bind(&qh, 1..=1, ()).ok();
        let xr: Option<spatiand_xr_v1::SpatiandXrV1> = globals.bind(&qh, 1..=14, ()).ok();

        let surface = compositor.create_surface(&qh, ());
        let xdg = wm.get_xdg_surface(&surface, &qh, 0);
        let toplevel = if kind == "away" { xdg.get_toplevel(&qh, Watched) } else { xdg.get_toplevel(&qh, ()) };
        toplevel.set_title(match kind.as_str() {
            "room" => "sight room a".to_string(),
            "second" => "sight second a".to_string(),
            "away" => "sight away a".to_string(),
            _ => format!("sight {kind}"),
        });
        toplevel.set_app_id(if kind == "secret" { SPATIKEY.to_string() } else { format!("sight.{kind}") });
        let xr_surface = matches!(kind.as_str(), "sbs" | "env").then(|| xr.as_ref().expect("spatiand_xr_v1").get_xr_surface(&surface, &qh, ()));
        let _viewport = match (kind.as_str(), xr_surface.as_ref()) {
            ("sbs", Some(xr_surface)) => {
                xr_surface.set_eye_layout(spatiand_xr_surface_v1::EyeLayout::SideBySide);
                let viewport = viewporter.as_ref().expect("wp_viewporter").get_viewport(&surface, &qh, ());
                viewport.set_destination(W as i32, H as i32);
                Some(viewport)
            }
            ("env", Some(xr_surface)) => {
                xr_surface.set_layer(spatiand_xr_surface_v1::Layer::Equirect360);
                None
            }
            _ => None,
        };
        surface.commit();

        let mut state = State {
            configured: false,
            popup_configured: false,
            popup_gone: false,
            closed: false,
            room_configured: Default::default(),
            away: Default::default(),
        };
        while !state.configured {
            if queue.blocking_dispatch(&mut state).is_err() {
                return;
            }
        }
        let buffer = match kind.as_str() {
            "nv12" | "nv12i" | "dmabuf" => {
                let made = linux_dmabuf.as_ref().ok_or("the room offers no linux-dmabuf".to_string()).and_then(|d| dmabuf(&kind, d, &qh, kind.starts_with("nv12")));
                match made {
                    Ok(buffer) => buffer,
                    Err(why) => {
                        say(&kind, format!("no dmabuf could be made ({why}): nothing is shown"));
                        std::process::exit(2);
                    }
                }
            }
            "sbs" => shm_buffer(&shm, &qh, (W * 2, H), |x, y| if x < W { quarters(x, y) } else { [0, 255, 255] }),
            "env" => shm_buffer(&shm, &qh, (1024, 512), |_, _| [255, 128, 0]),
            _ => shm_buffer(&shm, &qh, (W, H), quarters),
        };
        surface.attach(Some(&buffer), 0, 0);
        surface.damage_buffer(0, 0, i32::MAX, i32::MAX);

        // What hangs over it: a subsurface, committed with the window.
        let _child = (kind == "sub").then(|| {
            let child = compositor.create_surface(&qh, ());
            let sub = subcompositor.get_subsurface(&child, &surface, &qh, ());
            sub.set_position(440, 40);
            sub.set_desync();
            let yellow = shm_buffer(&shm, &qh, (160, 120), |_, _| [255, 255, 0]);
            child.attach(Some(&yellow), 0, 0);
            child.damage_buffer(0, 0, i32::MAX, i32::MAX);
            child.commit();
            (child, sub, yellow)
        });
        surface.commit();
        say(&kind, format!("the window is shown: {}", if kind == "env" { "the surroundings" } else { "640x400" }));

        // Kind `room`: a second window of the same application, then one that becomes the room for
        // a while and is a window again after.
        let _second = (kind == "room").then(|| {
            let second = compositor.create_surface(&qh, ());
            let second_xdg = wm.get_xdg_surface(&second, &qh, 3);
            let second_toplevel = second_xdg.get_toplevel(&qh, ());
            second_toplevel.set_title("sight room b".to_string());
            second_toplevel.set_app_id("sight.room".to_string());
            second.commit();
            // Drawn at once: a configure is waited for only by the first window.
            let _ = queue.roundtrip(&mut state);
            let green = shm_buffer(&shm, &qh, (W, H), |_, _| [0, 255, 0]);
            second.attach(Some(&green), 0, 0);
            second.damage_buffer(0, 0, i32::MAX, i32::MAX);
            second.commit();
            say(&kind, "the second window is shown: sight room b");
            (second, second_xdg, second_toplevel, green)
        });
        if kind == "second" {
            let configured = state.room_configured.clone();
            let (compositor, wm, shm, qh, kind) = (compositor.clone(), wm.clone(), shm.clone(), qh.clone(), kind.clone());
            let connection = connection.clone();
            std::thread::spawn(move || {
                use std::sync::atomic::Ordering;
                std::thread::sleep(std::time::Duration::from_secs(20));
                let second = compositor.create_surface(&qh, ());
                let second_xdg = wm.get_xdg_surface(&second, &qh, 2);
                let second_toplevel = second_xdg.get_toplevel(&qh, ());
                second_toplevel.set_title("sight second b".to_string());
                second_toplevel.set_app_id("sight.second".to_string());
                second.commit();
                let _ = connection.flush();
                while !configured.load(Ordering::Acquire) {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                let green = shm_buffer(&shm, &qh, (W, H), |_, _| [0, 255, 0]);
                second.attach(Some(&green), 0, 0);
                second.damage_buffer(0, 0, i32::MAX, i32::MAX);
                second.commit();
                let _ = connection.flush();
                say(&kind, "sight second b is shown");
                std::thread::sleep(std::time::Duration::from_secs(10));
                second_toplevel.destroy();
                second_xdg.destroy();
                second.destroy();
                let _ = connection.flush();
                say(&kind, "sight second b is closed");
                std::thread::sleep(std::time::Duration::from_secs(3600));
                drop(green);
            });
        }
        if kind == "room" {
            let configured = state.room_configured.clone();
            let (compositor, wm, shm, xr, qh, kind) = (compositor.clone(), wm.clone(), shm.clone(), xr.clone(), qh.clone(), kind.clone());
            let connection = connection.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(25));
                be_the_room(&kind, "sight room", (&compositor, &wm, &shm, xr), &qh, &connection, &configured, 10, 5);
            });
        }
        // Kind `away`: its second window, a client of version 5; and its room, claimed once the
        // first has been told it is away and then that it is shown again.
        let mut away = (kind == "away").then(|| {
            std::thread::spawn(away_old);
            say(&kind, format!("sight away a is shown, xdg_wm_base {}", wm.version()));
            state.away.frame_done = true;
            (away_pictures(&shm, &qh), false)
        });
        if let Some((pictures, _)) = away.as_ref() {
            away_turn("sight away a", &mut state, &surface, pictures, &qh, true);
        }

        // And a menu, once the window is: opened again whenever it is closed.
        let mut menu: Option<(wl_surface::WlSurface, xdg_surface::XdgSurface, xdg_popup::XdgPopup)> = None;
        let mut opened = 0;
        loop {
            if kind == "menu" && (menu.is_none() || state.popup_gone) && opened < 20 {
                if let Some((s, x, p)) = menu.take() {
                    p.destroy();
                    x.destroy();
                    s.destroy();
                }
                state.popup_gone = false;
                state.popup_configured = false;
                let positioner = wm.create_positioner(&qh, ());
                positioner.set_size(200, 120);
                positioner.set_anchor_rect(40, 240, 1, 1);
                positioner.set_anchor(xdg_positioner::Anchor::TopLeft);
                positioner.set_gravity(xdg_positioner::Gravity::BottomRight);
                let popup_surface = compositor.create_surface(&qh, ());
                let popup_xdg = wm.get_xdg_surface(&popup_surface, &qh, 1);
                let popup = popup_xdg.get_popup(Some(&xdg), &positioner, &qh, ());
                positioner.destroy();
                popup_surface.commit();
                menu = Some((popup_surface, popup_xdg, popup));
                opened += 1;
            }
            // The room gone (the rig's run over): so is this.
            if queue.blocking_dispatch(&mut state).is_err() {
                break;
            }
            if let Some((pictures, claimed)) = away.as_mut() {
                if away_turn("sight away a", &mut state, &surface, pictures, &qh, true) && !*claimed {
                    *claimed = true;
                    let configured = state.room_configured.clone();
                    let (compositor, wm, shm, xr, qh) = (compositor.clone(), wm.clone(), shm.clone(), xr.clone(), qh.clone());
                    let connection = connection.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_secs(5));
                        be_the_room("away", "sight away room", (&compositor, &wm, &shm, xr), &qh, &connection, &configured, 12, 5);
                    });
                }
            }
            if state.popup_configured {
                state.popup_configured = false;
                if let Some((popup_surface, _, _)) = menu.as_ref() {
                    let magenta = shm_buffer(&shm, &qh, (200, 120), |_, _| [255, 0, 255]);
                    popup_surface.attach(Some(&magenta), 0, 0);
                    popup_surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
                    popup_surface.commit();
                    say(&kind, "the menu is open: 200x120 at (40, 240)");
                }
            }
            if state.closed {
                say(&kind, "asked to close");
                break;
            }
        }
    }
}

fn main() {
    #[cfg(target_os = "linux")]
    probe::main();
}
