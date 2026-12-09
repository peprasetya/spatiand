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
/// the app's own fetching left to FFmpeg). The BoringSSL inside Spatiand's FFmpeg looks only in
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
