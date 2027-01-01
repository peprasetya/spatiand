//! A window's own menu, on the room's side: what its rows do, and the picture of one window.
//!
//! The owner, 2026-12-11: a window's bar has its sound, one `⋯` and close. Pin and hide are
//! rows of the menu the `⋯` opens, with a picture of the window, a recording of it and -- where
//! the device has a screen of its own -- the window shown there. The shell keeps the menu
//! (`spatiand_shell::window_menu`), the scene draws it on the window's plane under its button
//! (`Scene::draw_windows`, placed by `pointer::Frame::menu_panel`), and this is what every room
//! loop -- the Deck's, the phone's and the Mac's (one file), the snapshot room's -- does with it,
//! so that none of them has its own idea of it.
//!
//! **A picture or a recording of a window is of that window alone, and flat**: its surface with
//! its menus and subsurfaces, at the size its application drew it, without the bar, the pointer,
//! the room or any other window; of a surface with a picture for each eye, the left eye's
//! (`Scene::draw_window_alone`). The settings' "Take a screenshot" and "Record" stay the room's,
//! both eyes, as the glasses show it.

use smithay::backend::renderer::gles::{ffi, GlesRenderer};
use smithay::desktop::Window;
use spatiand_shell::{Mode, Shell, ShellEvent, WindowAction, WindowState};

use crate::scene::{Scene, WindowQuad};
use crate::state::Spatiand;

/// What the loop is to do about windows' menus, between the press and the frame.
#[derive(Default)]
pub struct Tools {
    /// A picture of this window is owed: taken on the first frame with the menu gone.
    shot: Option<Window>,
    /// Asked for since the loop last looked: start recording this window, or stop if it is the
    /// one being recorded. The recorder is the platform's, so the loop does it.
    pub record: Option<Window>,
    /// Asked for likewise: show this window on the device's own screen, or take it off.
    pub screen: Option<Window>,
    /// The window being recorded, which the loop says when it has started or stopped.
    pub recording: Option<Window>,
}

impl Tools {
    /// What `window` is in, for its menu's words and its bar's mark.
    pub fn state(&self, state: &Spatiand, shell: &Shell, window: &Window, on_screen: Option<&Window>) -> WindowState {
        WindowState {
            pinned: state.layout.is_pinned(window),
            recording: self.recording.as_ref() == Some(window),
            on_screen: shell.screen_offered().then(|| on_screen == Some(window)),
            // A host's application that sent a link here lately: its windows offer to open it
            // there instead (`remote::links`).
            link_on_host: state.app_id_of(window).is_some_and(|id| crate::remote::links::row_offered(&id)),
        }
    }

    /// **Open `window`'s own menu**: its `⋯` pressed, or a secondary press on its bar. The
    /// window is the one in use from then, as with any press on it.
    pub fn open(&self, state: &mut Spatiand, shell: &mut Shell, window: &Window, on_screen: Option<&Window>) -> Option<ShellEvent> {
        let id = state.layout.id_of(window)?;
        state.focus_window(window);
        shell.open_window_menu(id, self.state(state, shell, window, on_screen))
    }

    /// **The mark on `window`'s bar pressed**: the state it is lit for ends.
    pub fn mark_pressed(&mut self, state: &mut Spatiand, quad: &WindowQuad) {
        if let (Some(id), Some(action)) = (quad.id, quad.mark) {
            self.act(state, id, action);
        }
    }

    /// Do what a row of the menu says to the window `id` (`ShellEvent::Window`). Pinning and
    /// hiding are done here; the rest is owed to the loop, which has the renderer, the
    /// platform's recorder and its screen.
    pub fn act(&mut self, state: &mut Spatiand, id: usize, action: WindowAction) {
        let Some(window) = state.space.elements().find(|w| state.layout.id_of(w) == Some(id)).cloned() else {
            return;
        };
        match action {
            WindowAction::Pin => {
                let pinned = !state.layout.is_pinned(&window);
                log::info!("{} {}", if pinned { "pinning" } else { "unpinning" }, state.display_title(&window));
                state.pin_window(&window, pinned);
            }
            WindowAction::Hide => {
                log::info!("hiding {}", state.display_title(&window));
                state.hide_window(&window);
            }
            WindowAction::Screenshot => self.shot = Some(window),
            WindowAction::Record => self.record = Some(window),
            WindowAction::OnScreen => self.screen = Some(window),
            // The link its application last sent here, opened on its computer instead: said to
            // the host, and on the card. The row goes with it.
            WindowAction::LinkOnHost => {
                let asked = state.app_id_of(&window).is_some_and(|id| crate::remote::links::row_pressed(&id));
                log::info!(
                    "{}: {}",
                    state.display_title(&window),
                    if asked { "its application's last link is opened on its computer, as asked" } else { "no link of its application's to open on its computer" }
                );
            }
        }
    }

    /// Once a frame, with the frame's windows: light each one's mark for the state it is in --
    /// the recording before the screen before the pin, as `WindowState::mark` has it -- and the
    /// `⋯` of the one whose menu is open; and say which is on the device's screen.
    pub fn mark(&self, windows: &mut [WindowQuad], shell: &Shell, on_screen: Option<&Window>) {
        let open = (shell.mode() == Mode::WindowMenu).then(|| shell.window_menu().window());
        for quad in windows {
            let state = WindowState {
                pinned: quad.placement.pip,
                recording: self.recording.as_ref() == Some(&quad.window),
                on_screen: Some(on_screen == Some(&quad.window)),
                link_on_host: false,
            };
            quad.mark = state.mark();
            quad.more_open = open.is_some() && quad.id == open;
            quad.on_screen = on_screen == Some(&quad.window);
        }
    }

    /// The window a picture is owed of, on the frame it is to be taken on: the first with no
    /// menu of the room's open or leaving (`crate::shot`, the same wait and no timer), which
    /// is when the window's own menu has gone from over it. Asked once a frame.
    pub fn shot_due(&mut self, shell: &Shell, dismissing: bool) -> Option<Window> {
        if matches!(shell.mode(), Mode::World | Mode::Controller) && !dismissing {
            self.shot.take()
        } else {
            None
        }
    }
}

/// **A window's own menu goes with its window**: closed, put away or inside another's place now,
/// it is not drawn, and its menu with it -- and that menu still had the pointer and the keys, so
/// the next press went to nothing anyone saw. Asked by every room loop once a frame, before its
/// input is read; what the shell says of it is the loop's to hear, as any event.
pub fn gone_with_its_window(state: &Spatiand, shell: &mut Shell) -> Option<ShellEvent> {
    if shell.mode() != Mode::WindowMenu {
        return None;
    }
    let id = shell.window_menu().window();
    let there = state
        .space
        .elements()
        .any(|w| state.layout.id_of(w) == Some(id) && state.layout.get(w).is_some() && !state.layout.is_hidden(w));
    if there {
        None
    } else {
        shell.put_away()
    }
}

/// Which window is on the device's screen after `asked` was chosen in its menu: that one, or
/// none if it was the one there.
pub fn screen_after(on_screen: Option<Window>, asked: Window) -> Option<Window> {
    (on_screen.as_ref() != Some(&asked)).then_some(asked)
}

/// The size a recording of a window is made at: the window's own, made even, which every
/// H.264 encoder here wants, and not smaller than the smallest they take ([`SMALLEST_FILM`]): the
/// window is drawn whole in the middle of it, as large as fits.
pub fn recording_size(window: &WindowQuad) -> (u32, u32) {
    film_size(crate::scene::window_picture_size(window))
}

/// The least an encoder here takes, each way: AMD's, which makes no H.264 film under 128 pixels.
const SMALLEST_FILM: u32 = 128;

fn film_size((w, h): (u32, u32)) -> (u32, u32) {
    ((w & !1).max(SMALLEST_FILM), (h & !1).max(SMALLEST_FILM))
}

/// **Take the picture of one window**: drawn alone into a buffer of its own size, read back and
/// saved beside the room's pictures as `spatiand-window-<stamp>.png`, by a thread. The shutter
/// is the caller's to play, once this says the picture was taken.
pub fn take_picture(renderer: &mut GlesRenderer, scene: &Scene, window: &WindowQuad) -> Result<(), String> {
    let size = crate::scene::window_picture_size(window);
    let pixels = drawn_alone(renderer, scene, window, size, [0.0, 1.0, 0.0, 1.0])?;
    // Stamped now, so that two pictures taken one after the other are named in that order.
    let stamp = crate::shot::stamp();
    std::thread::Builder::new()
        .name("screenshot".into())
        .spawn(move || {
            match crate::shot::save(&crate::shot::folder(), &format!("spatiand-window-{stamp}"), &pixels, size) {
                Ok(path) => {
                    log::info!("window screenshot saved to {} ({}x{})", path.display(), size.0, size.1);
                    saved(&path);
                }
                Err(e) => log::warn!("could not save a window's screenshot: {e}"),
            }
        })
        .map_err(|e| format!("could not start saving: {e}"))?;
    Ok(())
}

/// **A window drawn alone and read back**: the part `part` of it (`[u0, u1, v0, v1]`, fractions
/// of it from its top left) as large as fits `size` (`Scene::draw_window_part`), RGBA, top row
/// first. What every picture of one window is made of -- the buddy's own ([`take_picture`]) and
/// what the assistant is shown of it (`crate::assist`) -- by the room's own drawing, so whatever
/// the room can draw is in it: a picture the GPU only samples, one swapped in at the draw (a
/// host's, the phone's apps', the Mac's), one eye of a stereo window, its subsurfaces and menus.
pub fn drawn_alone(renderer: &mut GlesRenderer, scene: &Scene, window: &WindowQuad, size: (u32, u32), part: [f32; 4]) -> Result<Vec<u8>, String> {
    renderer
        .with_context(|gl| unsafe {
            let canvas = Canvas::new(gl, size)?;
            gl.BindFramebuffer(ffi::FRAMEBUFFER, canvas.fbo);
            // Top row first: read back from the first row, it is the file's own order.
            scene.draw_window_part(gl, window, size, part, true);
            let mut pixels = vec![0u8; (size.0 * size.1 * 4) as usize];
            gl.PixelStorei(ffi::PACK_ALIGNMENT, 1);
            gl.ReadPixels(0, 0, size.0 as i32, size.1 as i32, ffi::RGBA, ffi::UNSIGNED_BYTE, pixels.as_mut_ptr() as *mut _);
            gl.BindFramebuffer(ffi::FRAMEBUFFER, 0);
            canvas.destroy(gl);
            Ok::<_, String>(pixels)
        })
        .map_err(|e| format!("no GL context: {e}"))?
}

/// A picture written: on the phone it is shown to the system's gallery, as the room's are.
#[allow(unused_variables)]
fn saved(path: &std::path::Path) {
    #[cfg(target_os = "android")]
    crate::android::record::publish(path.to_string_lossy().into_owned());
    #[cfg(target_os = "macos")]
    crate::mac::record::publish(path.to_string_lossy().into_owned());
}

/// A buffer one window is drawn into by itself: for a picture, once; for a recording, each
/// frame the recorder takes.
pub struct Canvas {
    pub fbo: u32,
    texture: u32,
    pub size: (u32, u32),
}

impl Canvas {
    /// # Safety
    /// Context must be current. Leaves the new framebuffer bound.
    pub unsafe fn new(gl: &ffi::Gles2, size: (u32, u32)) -> Result<Canvas, String> {
        let (mut texture, mut fbo) = (0, 0);
        gl.GenTextures(1, &mut texture);
        gl.BindTexture(ffi::TEXTURE_2D, texture);
        gl.TexImage2D(ffi::TEXTURE_2D, 0, ffi::RGBA as i32, size.0 as i32, size.1 as i32, 0, ffi::RGBA, ffi::UNSIGNED_BYTE, std::ptr::null());
        gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_MIN_FILTER, ffi::LINEAR as i32);
        gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_MAG_FILTER, ffi::LINEAR as i32);
        gl.GenFramebuffers(1, &mut fbo);
        gl.BindFramebuffer(ffi::FRAMEBUFFER, fbo);
        gl.FramebufferTexture2D(ffi::FRAMEBUFFER, ffi::COLOR_ATTACHMENT0, ffi::TEXTURE_2D, texture, 0);
        let canvas = Canvas { fbo, texture, size };
        if gl.CheckFramebufferStatus(ffi::FRAMEBUFFER) != ffi::FRAMEBUFFER_COMPLETE {
            gl.BindFramebuffer(ffi::FRAMEBUFFER, 0);
            canvas.destroy(gl);
            return Err(format!("no buffer of {}x{} to draw the window into", size.0, size.1));
        }
        Ok(canvas)
    }

    /// Draw `window` alone into it, for a recording: as large as fits, in its own shape, should
    /// it have changed size since the recording began. Leaves no framebuffer bound.
    ///
    /// # Safety
    /// Context must be current.
    pub unsafe fn draw(&self, gl: &ffi::Gles2, scene: &Scene, window: &WindowQuad, top_first: bool) {
        gl.BindFramebuffer(ffi::FRAMEBUFFER, self.fbo);
        scene.draw_window_alone(gl, window, self.size, top_first);
        gl.BindFramebuffer(ffi::FRAMEBUFFER, 0);
    }

    /// # Safety
    /// Context must be current.
    pub unsafe fn destroy(self, gl: &ffi::Gles2) {
        gl.DeleteFramebuffers(1, &self.fbo);
        gl.DeleteTextures(1, &self.texture);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_windows_picture_waits_for_its_menu_to_have_gone() {
        // Nothing owed, nothing due.
        let mut tools = Tools::default();
        let shell = Shell::new(Vec::new(), spatiand_shell::DesktopPanels::default(), true);
        assert!(tools.shot_due(&shell, false).is_none());
    }

    /// AMD's encoder refuses a film of less than 128 either way, and the recording with it.
    #[test]
    fn a_narrow_window_is_recorded_at_a_size_every_encoder_takes() {
        assert_eq!(film_size((90, 640)), (128, 640));
        assert_eq!(film_size((1281, 31)), (1280, 128));
        assert_eq!(film_size((129, 801)), (128, 800));
    }

    #[test]
    fn a_windows_menu_goes_with_its_window_and_with_one_put_away() {
        use crate::state::away_tests::{room, shown_window, turn, Client};
        let mut room = room();
        let mut client = Client::new(&mut room);
        let (surface, xdg, toplevel, window) = shown_window(&mut room, &mut client, 6);
        let (_s, _x, _t, other) = shown_window(&mut room, &mut client, 6);
        let mut shell = Shell::new(Vec::new(), spatiand_shell::DesktopPanels::default(), true);
        let tools = Tools::default();
        // Open over a window that is there: it stays, frame after frame.
        tools.open(&mut room.state, &mut shell, &window, None);
        assert_eq!(gone_with_its_window(&room.state, &mut shell), None);
        assert_eq!(shell.mode(), Mode::WindowMenu);
        // Another window put away is nothing to it; its own is (the assistant puts windows away).
        room.state.hide_window(&other);
        assert_eq!(gone_with_its_window(&room.state, &mut shell), None);
        room.state.hide_window(&window);
        assert_eq!(gone_with_its_window(&room.state, &mut shell), Some(ShellEvent::ModeChanged(Mode::World)));
        room.state.show_window(&window);
        // Its application closes the window under the open menu.
        tools.open(&mut room.state, &mut shell, &window, None);
        toplevel.destroy();
        xdg.destroy();
        surface.destroy();
        turn(&mut room, &mut client);
        assert_eq!(gone_with_its_window(&room.state, &mut shell), Some(ShellEvent::ModeChanged(Mode::World)));
        assert!(!shell.menu_is_open(), "the next press is not a menu's nobody sees");
        assert_eq!(gone_with_its_window(&room.state, &mut shell), None, "said once");
        // Any other menu is left as it is.
        shell.handle(spatiand_shell::Intent::ToggleHud);
        assert_eq!(gone_with_its_window(&room.state, &mut shell), None);
        assert_eq!(shell.mode(), Mode::Hud);
    }
}
