//! **What draws the windows, and what becomes of it when the GPU is reset.**
//!
//! The system resets a GPU that hangs, whoever's work it hung on, and with that everything in its memory may be gone.
//! What has something there is told so when it next asks for something. Mesa ends a program that did not say that it
//! would ask: a host that drew as smithay makes a context by itself was gone with a reset of the GPU, and every
//! application it had with it, those too that draw nothing with the GPU and had a document open.
//!
//! So the context is one that outlives a reset, it is asked after each picture whether there was one, and before the
//! encoder has it, as that cannot be told of one; and then everything that is on the GPU is made anew.

use smithay::backend::allocator::gbm::GbmDevice;
use smithay::backend::egl::{get_proc_address, EGLContext, EGLDisplay};
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::utils::DeviceFd;

/// What draws, on this node; or why it cannot, in words for the person whose machine it is.
pub fn renderer(node: &str) -> Result<GlesRenderer, String> {
    let file = std::fs::OpenOptions::new().read(true).write(true).open(node).map_err(|e| match e.kind() {
        std::io::ErrorKind::PermissionDenied => format!("this account may not use its GPU ({node}: {e})"),
        _ => format!("no GPU to draw with ({node}: {e})"),
    })?;
    let not = |e: &dyn std::fmt::Display| format!("{node} could not be used to draw with ({e})");
    let gbm = GbmDevice::new(DeviceFd::from(std::os::fd::OwnedFd::from(file))).map_err(|e| not(&e))?;
    // SAFETY: the display and its context are this renderer's alone, on this thread.
    unsafe {
        let display = EGLDisplay::new(gbm).map_err(|e| not(&e))?;
        let context = EGLContext::new_that_outlives_a_reset(&display).map_err(|e| not(&e))?;
        GlesRenderer::new(context).map_err(|e| not(&e))
    }
}

/// Whether the GPU was reset under this one: nothing it draws comes of anything any more.
pub fn was_reset(renderer: &mut GlesRenderer) -> bool {
    // SAFETY: an address that the driver gives for a function of this shape, called with its context current.
    let status = renderer.with_context(|_| unsafe {
        let ask = get_proc_address("glGetGraphicsResetStatusEXT");
        if ask.is_null() {
            return 0;
        }
        std::mem::transmute::<*const std::ffi::c_void, extern "system" fn() -> u32>(ask)()
    });
    status.unwrap_or(0) != 0
}

/// What a reset has taken. It is left where it is, and what it holds in this program with it: an encoder that ends
/// says so to the GPU, and that is what a program is ended for.
pub fn let_go<T>(of: impl Iterator<Item = T>) {
    of.for_each(std::mem::forget);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encode::Encoder;
    use smithay::backend::renderer::{Bind, Color32F, Frame, Renderer};
    use smithay::utils::{Rectangle, Transform};
    use std::process::Command;

    fn node() -> String {
        std::env::var("SPATIAND_RENDER_NODE").unwrap_or_else(|_| "/dev/dri/renderD128".into())
    }

    /// **The host goes on after a reset.** This computer's GPU has none: it is another program's, this test again, to
    /// which the kernel seems to say so (`testdata/a-reset.c`).
    #[test]
    fn a_reset_of_the_gpu_is_lived_through() {
        let place = std::env::temp_dir().join(format!("host-a-reset-{}", std::process::id()));
        std::fs::create_dir_all(&place).unwrap();
        let stand_in = place.join("a-reset.so");
        let made = Command::new("cc").args(["-shared", "-fPIC", "-o"]).arg(&stand_in).arg(concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/a-reset.c")).status();
        let amd = std::fs::read_link(node().replace("/dev/dri/", "/sys/class/drm/") + "/device/driver").is_ok_and(|driver| driver.ends_with("amdgpu"));
        let ran = (amd && made.is_ok_and(|made| made.success())).then(|| {
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "--ignored", "--nocapture", "gpu::tests::with_a_reset"])
                .envs([("A_RESET_ON", "0"), ("A_RESET_AFTER", "8")])
                .env("LD_PRELOAD", &stand_in)
                .output()
        });
        let _ = std::fs::remove_dir_all(&place);
        let Some(ran) = ran else { return eprintln!("no amdgpu, or no compiler, here: not tried") };
        let ran = ran.unwrap();
        let said = String::from_utf8_lossy(&ran.stderr);
        assert!(ran.status.success() && said.contains("a reset, of"), "{}: {said}", ran.status);
    }

    #[test]
    #[ignore = "run by the one before it, with a kernel of its own"]
    fn with_a_reset() {
        let mut on = renderer(&node()).expect("a renderer");
        let open = || Encoder::new(&node(), crate::proof::CODECS[1], 640, 480, 4000, 60).expect("an encoder");
        let (mut encoder, mut resets, mut pictures) = (open(), 0, 0);
        for n in 0..24 {
            let whole = (640, 480).into();
            let drawn = (|| {
                let mut target = on.bind(encoder.canvas())?;
                let mut frame = on.render(&mut target, whole, Transform::Normal)?;
                frame.clear(Color32F::new(1.0, 0.0, 0.0, 1.0), &[Rectangle::from_size(whole)])?;
                frame.finish()
            })();
            let drawn = drawn.map(|fence| fence.wait());
            if was_reset(&mut on) {
                resets += 1;
                on = renderer(&node()).expect("another renderer");
                let_go(std::iter::once(std::mem::replace(&mut encoder, open())));
                continue;
            }
            drawn.expect("drawn").expect("done");
            pictures += encoder.encode(n * 16, false).expect("encoded").len();
        }
        assert_eq!((resets, pictures), (1, 23));
    }
}
