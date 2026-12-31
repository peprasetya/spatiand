//! What a film is, and how it is played.
//!
//! The Vibrefy Rust port's `vibrefy-media`, moved into Spatiand to be SpatiReel's engine
//! (docs/spatiand-apps.md). The parts that need neither a GPU nor a decoder are on their own
//! so they can be tested without either: [`layout`] describes a frame's geometry, [`hints`]
//! works out which description applies, and [`audio`] says what a track's channels are.
//!
//! The engine ([`player`]) is FFmpeg with each platform's own decoder under it, where the port
//! had libmpv; [`screen`] draws what it decodes.

mod address;
pub mod audio;
#[cfg(feature = "sound")]
mod bell;
pub mod hints;
pub mod layout;
pub mod mediacodec;
pub mod mesh;
pub mod stretch;
pub mod subs;
pub mod timing;

#[cfg(feature = "engine")]
pub mod cover;
#[cfg(feature = "engine")]
mod deinterlace;
#[cfg(feature = "engine")]
pub mod fetch;
#[cfg(feature = "engine")]
mod objects;
#[cfg(feature = "engine")]
pub mod player;
#[cfg(feature = "engine")]
pub mod screen;
#[cfg(feature = "sound")]
// A film's clock is the engine's; the assistant, playing sound alone, leaves it unread.
#[cfg_attr(not(feature = "engine"), allow(dead_code))]
mod sound;
#[cfg(feature = "sound")]
pub use sound::{SoundGroup, Stream};
#[cfg(feature = "engine")]
pub mod still;

/// **Where the trusted certificates are, for FFmpeg's own https** (a streaming playlist, a film
/// the app's own fetching left to FFmpeg). The BoringSSL that Spatiand's FFmpeg is on looks only in
/// /etc/ssl, which Android has not got (and the OpenSSL before it looked in its own build folder,
/// and so trusted nobody: Apple's own test stream was refused, "certificate verify failed"). The
/// system's list is named instead, unless one is set already; BoringSSL reads SSL_CERT_FILE too.
#[cfg(feature = "engine")]
pub(crate) fn trusted_certificates() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if std::env::var_os("SSL_CERT_FILE").is_some() || std::env::var_os("SSL_CERT_DIR").is_some() {
            return;
        }
        // macOS keeps its roots for OpenSSL-style readers here; Linux distributions in one of these.
        let files = ["/etc/ssl/cert.pem", "/etc/ssl/certs/ca-certificates.crt", "/etc/pki/tls/certs/ca-bundle.crt"];
        let found = files.iter().map(std::path::PathBuf::from).find(|f| f.exists()).or_else(android_roots);
        if let Some(file) = found {
            // Before any thread of the media's reads it: the first film opened is the first use.
            unsafe { std::env::set_var("SSL_CERT_FILE", file) };
        }
    });
}

/// **What FFmpeg writes of itself, its addresses without what lets in** ([`address::shown`]): it
/// names each part of a streaming playlist it opens, key and all, on the program's stderr, which is
/// the apps' log. Written there as FFmpeg's own callback writes it, but for that. Set once, before
/// the first file is opened.
#[cfg(feature = "engine")]
pub(crate) fn ffmpeg_says() {
    use spatiand_ffmpeg::ffi;
    use std::ffi::{c_char, c_int, c_void, CStr};

    // The arguments' type is each platform's own `va_list`, which is only handed on.
    type Format<A> = unsafe extern "C" fn(*mut c_void, c_int, *const c_char, A, *mut c_char, c_int, *mut c_int) -> c_int;
    unsafe extern "C" fn says<A>(of: *mut c_void, level: c_int, format: *const c_char, args: A) {
        static PREFIX: std::sync::Mutex<c_int> = std::sync::Mutex::new(1);
        if level >= 0 && level & 0xff > ffi::av_log_get_level() {
            return;
        }
        // SAFETY: this very function, `A` being what its declaration has there (the callback's
        // own type, which says so too, is what `A` is found from).
        let formats: Format<A> = std::mem::transmute(ffi::av_log_format_line2 as *const ());
        let mut line = [0 as c_char; 2048];
        let mut prefix = PREFIX.lock().unwrap_or_else(|e| e.into_inner());
        formats(of, level, format, args, line.as_mut_ptr(), line.len() as c_int, &mut *prefix);
        let line = address::line_shown(&CStr::from_ptr(line.as_ptr()).to_string_lossy());
        let _ = std::io::Write::write_all(&mut std::io::stderr().lock(), line.as_bytes());
    }
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| unsafe { ffi::av_log_set_callback(Some(says)) });
}

/// Android's roots are a folder of one certificate a file, named by a hash OpenSSL no longer
/// uses: put together into one file in the app's own temporary folder, made again each start.
#[cfg(feature = "engine")]
fn android_roots() -> Option<std::path::PathBuf> {
    let dir = ["/apex/com.android.conscrypt/cacerts", "/system/etc/security/cacerts"]
        .into_iter()
        .map(std::path::Path::new)
        .find(|d| d.is_dir())?;
    let mut all = String::new();
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        if let Ok(text) = std::fs::read_to_string(entry.path()) {
            // Each file is the certificate in PEM, then its details in words: only the PEM is wanted.
            if let (Some(a), Some(b)) = (text.find("-----BEGIN CERTIFICATE-----"), text.find("-----END CERTIFICATE-----")) {
                all.push_str(&text[a..b + "-----END CERTIFICATE-----".len()]);
                all.push('\n');
            }
        }
    }
    let file = std::env::temp_dir().join("trusted-certificates.pem");
    std::fs::write(&file, all).ok()?;
    Some(file)
}

pub use address::{named, shown};
pub use audio::{AudioSummary, SPATIAND_LAYOUTS};
pub use hints::{ContainerHints, ContainerStereo};
pub use layout::{Eye, Packing, Projection, StereoLayout, StereoOutput, VideoLayout};
pub use mesh::{DrawMode, Mesh};
