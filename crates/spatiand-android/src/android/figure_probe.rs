//! **SpatiPal's figure on this phone's own graphics card**, with no glasses, no room and nobody's
//! settings: a picture of it for each thing it is asked to do, and what a frame of it takes. For
//! `tools/figure-on-phone.sh`, which builds the library with this (the feature `figure-probe`,
//! which no build for anyone has) and calls it from adb's shell.

use std::ffi::{c_char, c_int, CStr};
use std::time::{Duration, Instant};

use glam::{DQuat, DVec3};
use smithay::backend::egl::context::{GlAttributes, PixelFormatRequirements};
use smithay::backend::egl::EGLContext;
use smithay::backend::renderer::gles::{ffi, GlesRenderer};
use spatiand_render::{eye_for, Eye, EyeSide, StereoConfig};

use crate::avatar::{Around, Avatar};

/// Behind the figure in its pictures: no black, which its hair and its eyes have.
const BEHIND: [u8; 3] = [48, 51, 64];
/// How many frames are timed.
const FRAMES: u32 = 200;

/// Draws what the file `list` asks for, in the folder it is run in: `[{"figure": <what SpatiPal
/// tells the room of it>, "out": "name.ppm"}, ...]`. 0 when all of it was drawn.
///
/// # Safety
/// `list` is a string, and nothing else in the process draws.
#[no_mangle]
pub unsafe extern "C" fn spatiand_figure_probe(list: *const c_char) -> c_int {
    let _ = env_logger::builder().filter_level(log::LevelFilter::Info).format_timestamp(None).try_init();
    match draw_all(&CStr::from_ptr(list).to_string_lossy()) {
        Ok(()) => 0,
        Err(why) => {
            log::error!("{why}");
            1
        }
    }
}

fn draw_all(list: &str) -> Result<(), Box<dyn std::error::Error>> {
    let list: Vec<serde_json::Value> = serde_json::from_str(&std::fs::read_to_string(list)?)?;
    let display = super::egl::open_display()?;
    let attributes = GlAttributes { version: (3, 0), profile: None, debug: false, vsync: false };
    let context = EGLContext::new_with_config(&display, attributes, PixelFormatRequirements::_8_bit())?;
    let mut renderer = unsafe { GlesRenderer::new(context)? };
    renderer.with_context(|gl| unsafe { draw_list(gl, &list) })??;
    Ok(())
}

unsafe fn draw_list(gl: &ffi::Gles2, list: &[serde_json::Value]) -> Result<(), String> {
    let avatar = Avatar::new(gl)?;
    let stereo = StereoConfig::default();
    let [left, right] = EyeSide::both().map(|side| eye_for(side, DQuat::IDENTITY, DVec3::ZERO, &stereo));
    let prepare = |eyes: &[Eye]| avatar.prepare(gl, DQuat::IDENTITY, eyes, (stereo.h_fov_deg, stereo.v_fov_deg()), &Around { windows: &[], pinned: Default::default(), put: &Default::default() });
    let (w, h) = (stereo.per_eye.0 as i32, stereo.per_eye.1 as i32);
    // An eye of the glasses.
    let (mut picture, mut target) = (0, 0);
    gl.GenTextures(1, &mut picture);
    gl.BindTexture(ffi::TEXTURE_2D, picture);
    gl.TexImage2D(ffi::TEXTURE_2D, 0, ffi::RGBA8 as i32, w, h, 0, ffi::RGBA, ffi::UNSIGNED_BYTE, std::ptr::null());
    gl.GenFramebuffers(1, &mut target);
    let onto_it = || {
        gl.BindFramebuffer(ffi::FRAMEBUFFER, target);
        gl.Viewport(0, 0, w, h);
    };
    onto_it();
    gl.FramebufferTexture2D(ffi::FRAMEBUFFER, ffi::COLOR_ATTACHMENT0, ffi::TEXTURE_2D, picture, 0);

    for one in list {
        let out = one["out"].as_str().ok_or("no `out` to a picture")?;
        crate::assist::show_for_test(one["figure"].clone());
        onto_it();
        // Once to see which figure it is, then, after waiting for its file, where it stands.
        avatar.arrive();
        prepare(&[left]);
        avatar.settle_figure(Duration::from_secs(30));
        avatar.arrive();
        prepare(&[left]);
        onto_it();
        let [r, g, b] = BEHIND.map(|c| c as f32 / 255.0);
        gl.Disable(ffi::SCISSOR_TEST);
        gl.ClearColor(r, g, b, 1.0);
        gl.Clear(ffi::COLOR_BUFFER_BIT);
        avatar.draw(gl, &left);
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        gl.ReadPixels(0, 0, w, h, ffi::RGBA, ffi::UNSIGNED_BYTE, pixels.as_mut_ptr() as *mut _);
        let mut file = format!("P6\n{w} {h}\n255\n").into_bytes();
        for row in pixels.chunks_exact(w as usize * 4).rev() {
            file.extend(row.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]));
        }
        std::fs::write(out, file).map_err(|e| format!("{out}: {e}"))?;

        // As a session draws it: both eyes, moving; each frame waited for, so that what the
        // graphics card takes is counted.
        let mut figure = one["figure"].clone();
        if let Some(figure) = figure.as_object_mut() {
            figure.remove("time");
        }
        crate::assist::show_for_test(figure);
        let (mut processor, mut whole) = (Duration::ZERO, Duration::ZERO);
        for _ in 0..FRAMES {
            let from = Instant::now();
            prepare(&[left, right]);
            onto_it();
            avatar.draw(gl, &left);
            avatar.draw(gl, &right);
            processor += from.elapsed();
            gl.Finish();
            whole += from.elapsed();
        }
        let ms = |t: Duration| t.as_secs_f64() * 1e3 / FRAMES as f64;
        log::info!("{out}: a frame of both eyes takes {:.1} ms, {:.1} of it the processor's", ms(whole), ms(processor));
        match gl.GetError() {
            0 => {}
            error => return Err(format!("{out}: GL error {error:#x}")),
        }
    }
    Ok(())
}
