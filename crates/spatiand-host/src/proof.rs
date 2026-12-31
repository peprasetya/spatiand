//! Which of the GPU's encoders makes pictures that decode: tried as the host starts, before a window
//! needs one.
//!
//! **An encoder that opens, and takes pictures, and gives back packets, may still give nobody a
//! picture.** The Steam Deck's HEVC by VA-API is one (measured 2026-09-27, and on 2026-12-24 by a room
//! attached to a Deck as its host: "0 shown in 2.0s"): every frame of it is refused by every decoder,
//! its own GPU's too, and the host said "HEVC encoder ready" and sent them. Which drivers are so changes
//! with every Mesa, so no list of them is kept: the first pictures of an encoder are decoded here, by
//! FFmpeg's own decoder on the processor, and where that gives no pictures the next codec is taken. **Where
//! there is no such decoder nothing has been found out**, and nothing is held against the encoder: it is taken
//! as it was before there was this proof, and the log and `--check` say that it was not proved.
//!
//! The order is [`CODECS`], what every session takes (its `Hello`), and all of them by VA-API. **There is
//! nothing after the last of them**: the FFmpeg that Spatiand ships is LGPL, and has no encoder of
//! either on the processor. Such a machine shows no applications, and says why.

use std::ptr;

use spatiand_ffmpeg::ffi;
use spatiand_stream::Codec;

/// The codecs a window's pictures are sent in, the best first.
pub const CODECS: [Codec; 2] = [Codec::H265, Codec::H264];

/// How many pictures are tried: a key frame, and some that are made of the one before.
pub const PICTURES: usize = 4;

/// **The largest picture an encoder takes**, as `(width, height)`: each side tried by itself, from the largest that a
/// window here is asked to be, on a picture as high, or as wide, as one that it has made, of the size `proved`. `opens`
/// says whether it opens at such a size.
///
/// The encoders of one GPU differ in it: H.264's stop at 4096 where HEVC's go on. A window that was larger had
/// an encoder tried for it every two seconds, and was not shown.
pub fn largest(mut opens: impl FnMut(u32, u32) -> bool, proved: (u32, u32)) -> (u32, u32) {
    let width = [LARGEST.0, 4096, 3840, 2560, 1920].into_iter().find(|w| opens(*w, proved.1));
    let height = [LARGEST.1, 4096, 2304, 2160, 1440, 1088].into_iter().find(|h| opens(proved.0, *h));
    (width.unwrap_or(proved.0), height.unwrap_or(proved.1))
}

/// The largest that a window is asked to be, whatever encodes it.
pub const LARGEST: (u32, u32) = (7680, 4320);

/// The codec that is taken, and what there is to say of it.
#[derive(Debug, PartialEq, Eq)]
pub struct Taken {
    pub codec: Codec,
    /// Those before it, with what is wrong with each.
    pub passed_over: Vec<(Codec, String)>,
    /// Why its pictures could not be tried, if they could not.
    pub not_proved: Option<String>,
}

/// The first of `codecs` whose pictures decode, or cannot be tried; or what is wrong with each. `encoded` gives the frames that the encoder for a codec makes of some pictures, and the
/// size of those.
#[allow(clippy::type_complexity)]
pub fn first_that_decodes(
    codecs: &[Codec],
    mut encoded: impl FnMut(Codec) -> Result<(Vec<Vec<u8>>, (u32, u32)), String>,
) -> Result<Taken, Vec<(Codec, String)>> {
    let mut wrong = Vec::new();
    for &codec in codecs {
        match encoded(codec).and_then(|(frames, size)| decodes(codec, &frames, size)) {
            Ok(not_proved) => return Ok(Taken { codec, passed_over: wrong, not_proved }),
            Err(why) => wrong.push((codec, why)),
        }
    }
    Err(wrong)
}

/// Whether `frames`, a stream from its beginning, decode to a picture each, of `size` or that and the
/// codec's padding; or what is wrong. Or, of what cannot be tried here, why not.
fn decodes(codec: Codec, frames: &[Vec<u8>], size: (u32, u32)) -> Result<Option<String>, String> {
    if frames.is_empty() {
        return Err("its encoder gives back nothing".into());
    }
    judged(decoded(codec, frames), frames.len(), size)
}

/// The same of what they decode to, of as many as the encoder `made`.
fn judged(tried: Result<Vec<Decoded>, String>, made: usize, size: (u32, u32)) -> Result<Option<String>, String> {
    let pictures = match tried {
        Ok(pictures) => pictures,
        Err(why) => return Ok(Some(why)),
    };
    let sound = pictures.iter().filter(|p| p.whole).count();
    if sound < made {
        return Err(format!("of {made} pictures its encoder made, {sound} decode"));
    }
    let fits = |said: u32, is: u32| is >= said && is - said < 64;
    match pictures.iter().find(|p| !fits(size.0, p.width) || !fits(size.1, p.height)) {
        Some(p) => Err(format!("a picture of {}x{} decodes as one of {}x{}", size.0, size.1, p.width, p.height)),
        None => Ok(None),
    }
}

/// A picture that came out of the decoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Decoded {
    width: u32,
    height: u32,
    /// Nothing of it was missing or made up.
    whole: bool,
    /// How many frames had been given when it came: with the frame it was made of, or later.
    after: usize,
}

/// What `frames` decode to, or why that cannot be found out. A frame the decoder refuses gives no picture, and is no error: a stream's
/// fault is judged by what comes out.
fn decoded(codec: Codec, frames: &[Vec<u8>]) -> Result<Vec<Decoded>, String> {
    spatiand_ffmpeg::usable()?;
    let id = match codec {
        Codec::H264 => ffi::AV_CODEC_ID_H264,
        Codec::H265 => ffi::AV_CODEC_ID_HEVC,
        Codec::Av1 => ffi::AV_CODEC_ID_AV1,
    };
    // SAFETY: all that is made here is freed at the end of it, each is looked at before it is used, and
    // every one of libav's frees takes a null for nothing.
    unsafe {
        let decoder = ffi::avcodec_find_decoder(id);
        let mut ctx = if decoder.is_null() { ptr::null_mut() } else { ffi::avcodec_alloc_context3(decoder) };
        let mut packet = ffi::av_packet_alloc();
        let mut picture = ffi::av_frame_alloc();
        let mut out = Vec::new();
        let ready = !ctx.is_null() && !packet.is_null() && !picture.is_null() && {
            // On this thread alone, which gives a picture with its frame where the stream lets it.
            (*ctx).thread_count = 1;
            ffi::avcodec_open2(ctx, decoder, ptr::null_mut()) >= 0
        };
        if ready {
            // Each frame, and then none: whatever is still in the decoder comes out.
            for (n, frame) in frames.iter().map(Some).chain([None]).enumerate() {
                match frame {
                    Some(bytes) if ffi::av_new_packet(packet, bytes.len() as i32) >= 0 => {
                        ptr::copy_nonoverlapping(bytes.as_ptr(), (*packet).data, bytes.len());
                        ffi::avcodec_send_packet(ctx, packet);
                        ffi::av_packet_unref(packet);
                    }
                    Some(_) => {}
                    None => {
                        ffi::avcodec_send_packet(ctx, ptr::null());
                    }
                }
                while ffi::avcodec_receive_frame(ctx, picture) >= 0 {
                    out.push(Decoded {
                        width: (*picture).width as u32,
                        height: (*picture).height as u32,
                        whole: (*picture).flags & ffi::AV_FRAME_FLAG_CORRUPT as i32 == 0 && (*picture).decode_error_flags == 0,
                        after: (n + 1).min(frames.len()),
                    });
                    ffi::av_frame_unref(picture);
                }
            }
        }
        ffi::av_frame_free(&mut picture);
        ffi::av_packet_free(&mut packet);
        ffi::avcodec_free_context(&mut ctx);
        if ready { Ok(out) } else { Err(format!("this FFmpeg has no decoder for {} to try it with", codec.label())) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encode::Encoder;

    #[test]
    fn the_largest_picture_is_found_side_by_side() {
        let up_to = |most: (u32, u32)| largest(|w, h| w <= most.0 && h <= most.1, (1280, 720));
        assert_eq!(up_to((8192, 4352)), LARGEST);
        assert_eq!(up_to((4096, 4096)), (4096, 4096));
        assert_eq!(up_to((4096, 2304)), (4096, 2304));
        // One that takes nothing of that kind, and has made pictures all the same.
        assert_eq!(largest(|_, _| false, (1280, 720)), (1280, 720));
    }

    /// Three pictures of 128x96, a key frame and two made of the one before: x265's and x264's.
    const HEVC: &[u8] = include_bytes!("../testdata/three-pictures.hevc");
    const H264: &[u8] = include_bytes!("../testdata/three-pictures.h264");

    /// The frames of a stream whose every picture is one slice: each ends with that.
    fn frames(codec: Codec, stream: &[u8]) -> Vec<Vec<u8>> {
        let starts: Vec<usize> = (0..stream.len() - 3).filter(|&i| stream[i..i + 3] == [0, 0, 1]).collect();
        let (mut out, mut frame) = (Vec::new(), Vec::new());
        for (n, &at) in starts.iter().enumerate() {
            let first = stream[at + 3];
            let slice = match codec {
                Codec::H265 => first >> 1 & 0x3f < 32,
                _ => (1..=5).contains(&(first & 0x1f)),
            };
            frame.extend_from_slice(&stream[at..starts.get(n + 1).copied().unwrap_or(stream.len())]);
            if slice {
                out.push(std::mem::take(&mut frame));
            }
        }
        out
    }

    /// The same with the header of each slice from `from` on overwritten, as an encoder has it that
    /// writes one wrong: what the Deck's does to HEVC.
    fn broken(codec: Codec, stream: &[u8], from: usize) -> Vec<Vec<u8>> {
        let mut frames = frames(codec, stream);
        for frame in &mut frames[from..] {
            let slice = (0..frame.len() - 3).rfind(|&i| frame[i..i + 3] == [0, 0, 1]).expect("a slice");
            for byte in &mut frame[slice + 5..slice + 9] {
                *byte = !*byte;
            }
        }
        frames
    }

    const SIZE: (u32, u32) = (128, 96);

    #[test]
    fn a_sound_stream_decodes_to_its_pictures_each_with_its_frame() {
        for (codec, stream) in [(Codec::H265, HEVC), (Codec::H264, H264)] {
            let frames = frames(codec, stream);
            let pictures = decoded(codec, &frames).unwrap();
            let one = |after| Decoded { width: 128, height: 96, whole: true, after };
            assert_eq!(pictures, [one(1), one(2), one(3)], "{}", codec.label());
            assert_eq!(decodes(codec, &frames, SIZE), Ok(None));
            // Padded is as it should be; another size is not.
            assert_eq!(decodes(codec, &frames, (126, 90)), Ok(None));
            assert!(decodes(codec, &frames, (64, 32)).is_err_and(|e| e == "a picture of 64x32 decodes as one of 128x96"));
        }
    }

    #[test]
    fn an_encoder_whose_pictures_do_not_decode_is_passed_over() {
        // The stand-in for a GPU's encoders: HEVC opens and gives back what no decoder takes.
        let mut asked = Vec::new();
        let taken = first_that_decodes(&CODECS, |codec| {
            asked.push(codec);
            Ok(match codec {
                Codec::H265 => (broken(codec, HEVC, 0), SIZE),
                _ => (frames(codec, H264), SIZE),
            })
        });
        let passed_over = vec![(Codec::H265, "of 3 pictures its encoder made, 0 decode".to_string())];
        assert_eq!(taken, Ok(Taken { codec: Codec::H264, passed_over, not_proved: None }));
        assert_eq!(asked, [Codec::H265, Codec::H264]);
        // Sound: taken, and the next is not even opened.
        let taken = first_that_decodes(&CODECS, |codec| match codec {
            Codec::H265 => Ok((frames(codec, HEVC), SIZE)),
            _ => panic!("asked for though the first is sound"),
        });
        assert_eq!(taken, Ok(Taken { codec: Codec::H265, passed_over: vec![], not_proved: None }));
        // A key frame that decodes and nothing after it is no stream either; nor is one that will not
        // open, nor one that gives back nothing.
        let taken = first_that_decodes(&[Codec::H265, Codec::Av1, Codec::H264], |codec| match codec {
            Codec::H265 => Ok((broken(codec, HEVC, 1), SIZE)),
            Codec::Av1 => Err("it will not open".into()),
            Codec::H264 => Ok((vec![], SIZE)),
        });
        let wrong = taken.expect_err("none of them is sound");
        assert_eq!(wrong.iter().map(|(codec, _)| *codec).collect::<Vec<_>>(), [Codec::H265, Codec::Av1, Codec::H264]);
        assert!(wrong[0].1.starts_with("of 3 pictures its encoder made, ") && !wrong[0].1.contains(", 3 decode"), "{wrong:?}");
        assert_eq!((&wrong[1].1[..], &wrong[2].1[..]), ("it will not open", "its encoder gives back nothing"));
    }

    /// **"Could not be tried" is not "does not work"**: an FFmpeg with an encoder and no decoder for it, as one may be
    /// built, says nothing against the encoder.
    #[test]
    fn an_encoder_that_cannot_be_tried_is_taken_and_that_is_said() {
        let why = "this FFmpeg has no decoder for HEVC to try it with";
        assert_eq!(judged(Err(why.into()), PICTURES, SIZE), Ok(Some(why.into())));
        assert!(judged(Ok(vec![]), PICTURES, SIZE).is_err_and(|e| e == "of 4 pictures its encoder made, 0 decode"));
    }

    /// Each encoder of this computer's GPU, where it has any: what comes out decodes, at that size or
    /// padded, and each picture comes with its own frame -- a decoder that waits for the next would show a
    /// still window one picture late.
    #[test]
    fn this_gpus_encoders_give_a_picture_for_each() {
        let node = std::env::var("SPATIAND_RENDER_NODE").unwrap_or_else(|_| "/dev/dri/renderD128".into());
        for codec in CODECS {
            for (width, height) in [(1280, 720), (1000, 600), (1366, 768), (1001, 601), (400, 120), (97, 73)] {
                let mut encoder = match Encoder::new(&node, codec, width, height, 4000, 60) {
                    Ok(encoder) => encoder,
                    Err(why) => {
                        assert_eq!((width, height), (1280, 720), "a window of this size has no {}: {why}", codec.label());
                        eprintln!("no {} by VA-API here: not tried", codec.label());
                        break;
                    }
                };
                if (width, height) == (1280, 720) {
                    // And at the widest that it is said to take.
                    let most = largest(|w, h| Encoder::new(&node, codec, w, h, 4000, 60).is_ok(), (width, height));
                    eprintln!("{} by VA-API here: {}x{} at the most", codec.label(), most.0, most.1);
                    let mut widest = Encoder::new(&node, codec, most.0, height, 4000, 60).expect("an encoder as wide");
                    assert_eq!(widest.some(PICTURES).expect("pictures").len(), PICTURES);
                }
                let frames = encoder.some(PICTURES).expect("pictures");
                assert_eq!(frames.len(), PICTURES, "{}", codec.label());
                match decodes(codec, &frames, (width, height)) {
                    Ok(_) => {
                        let after: Vec<usize> = decoded(codec, &frames).unwrap().iter().map(|p| p.after).collect();
                        assert_eq!(after, (1..=PICTURES).collect::<Vec<_>>(), "{} at {width}x{height}", codec.label());
                    }
                    // The host passes it over, which is what this module is for.
                    Err(why) => eprintln!("{} at {width}x{height}: {why}", codec.label()),
                }
            }
        }
    }
}
