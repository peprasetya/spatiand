//! Sound with objects in it (Dolby Atmos, DTS:X): which tracks have it, and the decoders of
//! Spatiand's FFmpeg that mix it to 7.1.4 (Spatiand-sound, third_party/ffmpeg's patch 0005).
//! FFmpeg's own decoders give only the channels under the objects, with nothing overhead.
//!
//! They are used only where the voice takes 7.1.4: folded down to fewer, the sound overhead would
//! be lost, and FFmpeg's own decoder makes a better 5.1 or stereo of the same track. As Spatiand's
//! FFmpeg gives a track with objects to them unasked (since 2026-12-31), its own is then named.

use std::ffi::CStr;

use spatiand_ffmpeg::ffi;

/// The channels such a track is heard with.
pub(crate) const CHANNELS: u16 = 12;

/// The decoder of a stream's objects; none where it has none, or this FFmpeg has not got it (the
/// system's, in development).
pub(crate) unsafe fn decoder(parameters: *const ffi::AVCodecParameters) -> Option<*const ffi::AVCodec> {
    let name: &CStr = match ((*parameters).codec_id, (*parameters).profile as u32) {
        (ffi::AV_CODEC_ID_EAC3, ffi::AV_PROFILE_EAC3_DDP_ATMOS) => c"spatiand_eac3",
        (ffi::AV_CODEC_ID_TRUEHD, ffi::AV_PROFILE_TRUEHD_ATMOS) => c"spatiand_truehd",
        (ffi::AV_CODEC_ID_DTS, ffi::AV_PROFILE_DTS_HD_MA_X | ffi::AV_PROFILE_DTS_HD_MA_X_IMAX) => c"spatiand_dca",
        _ => return None,
    };
    let codec = ffi::avcodec_find_decoder_by_name(name.as_ptr());
    (!codec.is_null()).then_some(codec)
}

/// FFmpeg's own decoder of a stream with objects, for a voice with no place for what is overhead;
/// none where it has no objects: the decoder FFmpeg gives for its codec is then the one.
pub(crate) unsafe fn own(parameters: *const ffi::AVCodecParameters) -> Option<*const ffi::AVCodec> {
    decoder(parameters)?;
    let name = match (*parameters).codec_id {
        ffi::AV_CODEC_ID_EAC3 => c"eac3",
        ffi::AV_CODEC_ID_TRUEHD => c"truehd",
        _ => c"dca",
    };
    let codec = ffi::avcodec_find_decoder_by_name(name.as_ptr());
    (!codec.is_null()).then_some(codec)
}

/// How many channels a stream is to be heard with.
pub(crate) unsafe fn channels(parameters: *const ffi::AVCodecParameters) -> u16 {
    match decoder(parameters) {
        Some(_) => CHANNELS,
        None => (*parameters).ch_layout.nb_channels.max(0) as u16,
    }
}
