//! Decoding, on the headset's side of the link.
//!
//! One decoder per remote window, turning the packets that arrive into pictures on the GPU. The
//! pictures never touch the CPU: what comes out is a dmabuf, which is what a Wayland surface
//! takes, so a remote window is shown exactly as a local application's window is.
//!
//! ## Whose libraries
//!
//! Where the decoding is FFmpeg's -- the Deck and other Linux -- it is on the FFmpeg Spatiand
//! builds and ships (`third_party/ffmpeg`, through `spatiand-ffmpeg`). Until 2026-10-22 it was
//! SteamOS's own 7.1, built against vendored headers, as the Deck has none. libva is the
//! system's still, as it loads the GPU's driver.
//!
//! The first attempt used `cros-codecs` over libva — pure Rust, no headers needed at all — and
//! it cannot run here: it opens a decoder by creating a 16x16 probe context, and this GPU
//! refuses any video context smaller than 64x64. That was measured for HEVC and H.264 both
//! before giving up on it.
//!
//! ## What a decoder is fed
//!
//! Whole frames, reassembled by [`spatiand_stream::video`]. A frame that lost a piece is never
//! passed in: a decoder shown a frame with a hole in it does not lose one picture, it produces
//! wreckage until the next keyframe, and that wreckage is the smear people recognise as bad
//! game streaming.

#[cfg(not(any(target_os = "android", target_os = "macos")))]
pub mod convert;
#[cfg(not(any(target_os = "android", target_os = "macos")))]
pub mod decode;
#[cfg(not(any(target_os = "android", target_os = "macos")))]
pub mod export;
#[cfg(not(any(target_os = "android", target_os = "macos")))]
pub mod record;
#[cfg(not(any(target_os = "android", target_os = "macos")))]
pub mod split;
#[cfg(not(any(target_os = "android", target_os = "macos")))]
pub mod voice;

#[cfg(not(any(target_os = "android", target_os = "macos")))]
pub use convert::{Converted, Converter};
#[cfg(not(any(target_os = "android", target_os = "macos")))]
pub use decode::{Decoder, Picture, VideoError};
#[cfg(not(any(target_os = "android", target_os = "macos")))]
pub use split::Units;

/// The same interface on Android, on `MediaCodec`; see the file.
#[cfg(target_os = "android")]
pub mod android;
#[cfg(target_os = "android")]
pub use android::{voice, Converted, Converter, Decoder, Picture, VideoError};

/// The same interface on the Mac, on VideoToolbox; see the file.
#[cfg(target_os = "macos")]
pub mod mac;
#[cfg(target_os = "macos")]
pub use mac::{voice, Converted, Converter, Decoder, Picture, VideoError};

/// Where pictures stay on the GPU and reach the compositor by a placeholder's token rather than
/// as a dmabuf: Android's and the Mac's. The same names in both.
#[cfg(target_os = "android")]
pub use android as placeholder;
#[cfg(target_os = "macos")]
pub use mac as placeholder;
