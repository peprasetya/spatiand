//! Sound with objects in it (Dolby Atmos, DTS:X), through Spatiand-sound: FFmpeg's decoders give only
//! the channels under the objects, with nothing overhead.
//!
//! It is used only where the voice takes 7.1.4: folded down to fewer, the sound overhead would be
//! lost, and FFmpeg's own decoder makes a better 5.1 or stereo of the same track.

use std::ptr;

use spatiand_ffmpeg::ffi;
use spatiand_sound::{Codec, Decoder, Error};

/// The channels such a track is heard with.
pub(crate) const CHANNELS: u16 = 12;
/// After this many packets in a row that it cannot decode, the track is FFmpeg's.
const FAILED: u32 = 4;

/// What a stream is, for Spatiand-sound; nothing for all that FFmpeg is to decode.
fn codec(id: ffi::AVCodecID, profile: i32) -> Option<Codec> {
    match (id, profile as u32) {
        (ffi::AV_CODEC_ID_EAC3, ffi::AV_PROFILE_EAC3_DDP_ATMOS) => Some(Codec::DolbyDigitalPlus),
        (ffi::AV_CODEC_ID_TRUEHD, ffi::AV_PROFILE_TRUEHD_ATMOS) => Some(Codec::DolbyTrueHd),
        (ffi::AV_CODEC_ID_DTS, ffi::AV_PROFILE_DTS_HD_MA_X | ffi::AV_PROFILE_DTS_HD_MA_X_IMAX) => Some(Codec::DtsX),
        _ => None,
    }
}

/// How many channels a stream is to be heard with.
pub(crate) unsafe fn channels(parameters: *const ffi::AVCodecParameters) -> u16 {
    match codec((*parameters).codec_id, (*parameters).profile) {
        Some(_) => CHANNELS,
        None => (*parameters).ch_layout.nb_channels.max(0) as u16,
    }
}

/// The decoder of one track's objects.
pub(crate) struct Objects {
    decoder: Decoder,
    failed: u32,
}

impl Objects {
    pub unsafe fn open(parameters: *const ffi::AVCodecParameters) -> Option<Objects> {
        let decoder = Decoder::new(codec((*parameters).codec_id, (*parameters).profile)?);
        let decoder = decoder.map_err(|e| log::warn!("the track's objects are not heard: {e}")).ok()?;
        log::info!("the track's objects are heard: 7.1.4, through Spatiand-sound");
        Some(Objects { decoder, failed: 0 })
    }

    /// A packet, or the track's end. False where the track is not for this decoder after all:
    /// FFmpeg's is to have this packet and the ones after it.
    pub unsafe fn send(&mut self, packet: *const ffi::AVPacket, time_base: f64) -> bool {
        let made = if packet.is_null() {
            self.decoder.finish()
        } else {
            let data = if (*packet).data.is_null() { &[][..] } else { std::slice::from_raw_parts((*packet).data, (*packet).size.max(0) as usize) };
            let time = ((*packet).pts != ffi::AV_NOPTS_VALUE).then(|| (*packet).pts as f64 * time_base);
            self.decoder.push(data, time)
        };
        match made {
            Ok(()) => self.failed = 0,
            // Nothing is held back at the end that a failure could cost more than its last moment.
            Err(_) if packet.is_null() => {}
            Err(e) => {
                self.failed += 1;
                if e == Error::NoObjects || self.failed >= FAILED {
                    log::warn!("the track's objects are not heard, only its channels: {e}");
                    return false;
                }
            }
        }
        true
    }

    /// The next sound, put in `frame` as FFmpeg's decoders put theirs, and its time.
    pub unsafe fn receive(&mut self, frame: *mut ffi::AVFrame) -> Option<f64> {
        let block = self.decoder.pull()?;
        (*frame).format = ffi::AV_SAMPLE_FMT_FLT;
        (*frame).sample_rate = block.rate as i32;
        (*frame).nb_samples = (block.samples.len() / block.speakers.len()) as i32;
        ffi::av_channel_layout_from_string(&mut (*frame).ch_layout, c"7.1.4".as_ptr());
        if ffi::av_frame_get_buffer(frame, 0) < 0 {
            ffi::av_frame_unref(frame);
            return None;
        }
        ptr::copy_nonoverlapping(block.samples.as_ptr(), (*frame).data[0] as *mut f32, block.samples.len());
        Some(block.time)
    }

    pub fn flush(&mut self) {
        self.decoder.flush();
        self.failed = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The order Spatiand-sound gives its channels in is the order FFmpeg has for the layout they
    /// are said to be in, which is the room's (`Layout::Surround714`).
    #[test]
    fn the_channels_are_in_the_order_they_are_said_to_be() {
        use spatiand_sound::Speaker::*;
        let names = spatiand_sound::SPEAKERS_714.map(|speaker| match speaker {
            FrontLeft => ffi::AV_CHAN_FRONT_LEFT,
            FrontRight => ffi::AV_CHAN_FRONT_RIGHT,
            FrontCentre => ffi::AV_CHAN_FRONT_CENTER,
            Bass => ffi::AV_CHAN_LOW_FREQUENCY,
            RearLeft => ffi::AV_CHAN_BACK_LEFT,
            RearRight => ffi::AV_CHAN_BACK_RIGHT,
            SideLeft => ffi::AV_CHAN_SIDE_LEFT,
            SideRight => ffi::AV_CHAN_SIDE_RIGHT,
            TopFrontLeft => ffi::AV_CHAN_TOP_FRONT_LEFT,
            TopFrontRight => ffi::AV_CHAN_TOP_FRONT_RIGHT,
            TopRearLeft => ffi::AV_CHAN_TOP_BACK_LEFT,
            TopRearRight => ffi::AV_CHAN_TOP_BACK_RIGHT,
            _ => ffi::AV_CHAN_NONE,
        });
        unsafe {
            let mut layout: ffi::AVChannelLayout = std::mem::zeroed();
            assert!(ffi::av_channel_layout_from_string(&mut layout, c"7.1.4".as_ptr()) >= 0);
            assert_eq!(layout.nb_channels, 12);
            for (index, name) in names.into_iter().enumerate() {
                assert_eq!(ffi::av_channel_layout_channel_from_index(&layout, index as u32), name, "channel {index}");
            }
        }
    }
}
