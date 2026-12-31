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

/// What FFmpeg's patch 0005 does with a damaged track, and with what a container leaves out.
#[cfg(test)]
mod tests {
    use std::ffi::CString;
    use std::path::Path;
    use std::ptr;

    use super::*;

    /// A sound track's packets, `most` of them, and what decodes them.
    struct Read {
        format: *mut ffi::AVFormatContext,
        stream: *mut ffi::AVStream,
        packets: Vec<*mut ffi::AVPacket>,
    }

    impl Drop for Read {
        fn drop(&mut self) {
            unsafe {
                self.packets.iter_mut().for_each(|packet| ffi::av_packet_free(packet));
                ffi::avformat_close_input(&mut self.format);
            }
        }
    }

    unsafe fn read(file: &Path, from: i64, most: usize) -> Read {
        let name = CString::new(file.display().to_string()).unwrap();
        let mut format = ptr::null_mut();
        assert!(ffi::avformat_open_input(&mut format, name.as_ptr(), ptr::null(), ptr::null_mut()) >= 0, "{file:?}");
        assert!(ffi::avformat_find_stream_info(format, ptr::null_mut()) >= 0, "{file:?}");
        let index = ffi::av_find_best_stream(format, ffi::AVMEDIA_TYPE_AUDIO, -1, -1, ptr::null_mut(), 0);
        let mut read = Read { format, stream: *(*format).streams.add(index as usize), packets: Vec::new() };
        if from > 0 {
            assert!(ffi::av_seek_frame(format, -1, from * ffi::AV_TIME_BASE as i64, ffi::AVSEEK_FLAG_BACKWARD as i32) >= 0, "{file:?}");
        }
        while read.packets.len() < most {
            let mut packet = ffi::av_packet_alloc();
            if ffi::av_read_frame(format, packet) < 0 {
                ffi::av_packet_free(&mut packet);
                break;
            }
            if (*packet).stream_index == index {
                ffi::av_packet_make_writable(packet);
                read.packets.push(packet);
            } else {
                ffi::av_packet_free(&mut packet);
            }
        }
        read
    }

    /// What is heard of it: when it begins, how many samples of a channel there are, how many of them
    /// it is late by at the end if they are counted, and the loudest of the last third in the channels
    /// under the objects, and overhead.
    unsafe fn heard(read: &Read, codec: *const ffi::AVCodec) -> (f64, i64, i64, f32, f32) {
        let mut context = ffi::avcodec_alloc_context3(codec);
        ffi::avcodec_parameters_to_context(context, (*read.stream).codecpar);
        (*context).pkt_timebase = (*read.stream).time_base;
        assert!(ffi::avcodec_open2(context, codec, ptr::null_mut()) >= 0);
        let mut frame = ffi::av_frame_alloc();
        let second = (*read.stream).time_base.num as f64 / (*read.stream).time_base.den as f64;
        let (mut first, mut count, mut late, mut under, mut over) = (f64::NAN, 0, 0, 0f32, 0f32);
        for (at, packet) in read.packets.iter().map(|p| *p as *const ffi::AVPacket).chain([ptr::null()]).enumerate() {
            ffi::avcodec_send_packet(context, packet);
            while ffi::avcodec_receive_frame(context, frame) >= 0 {
                let time = (*frame).pts as f64 * second;
                if first.is_nan() {
                    first = time;
                }
                late = ((time - first) * (*frame).sample_rate as f64).round() as i64 - count;
                count += (*frame).nb_samples as i64;
                if (*frame).format == ffi::AV_SAMPLE_FMT_FLT && (*frame).ch_layout.nb_channels == 12 && at * 3 > read.packets.len() * 2 {
                    let samples = std::slice::from_raw_parts((*frame).data[0] as *const f32, (*frame).nb_samples as usize * 12);
                    for all in samples.chunks(12) {
                        under = all[..8].iter().fold(under, |most, s| most.max(s.abs()));
                        over = all[8..].iter().fold(over, |most, s| most.max(s.abs()));
                    }
                }
                ffi::av_frame_unref(frame);
            }
        }
        ffi::av_frame_free(&mut frame);
        ffi::avcodec_free_context(&mut context);
        (first, count, late, under, over)
    }

    /// The bytes of the objects in a TrueHD unit that decoding can begin at: its fourth substream.
    fn fourth(unit: &[u8]) -> Option<std::ops::Range<usize>> {
        let word = |at: usize| Some(u16::from_be_bytes([*unit.get(at)?, *unit.get(at + 1)?]) as usize);
        if unit.get(4..8)? != [0xf8, 0x72, 0x6f, 0xba] || unit.get(20)? >> 4 != 4 {
            return None;
        }
        // After its header and the major sync, whose extension says its own length: each substream's end.
        let mut at = 32 + if unit.get(29)? & 1 == 1 { 2 + (unit.get(30)? >> 4) as usize * 2 } else { 0 };
        let mut ends = [0; 4];
        for end in &mut ends {
            let said = word(at)?;
            *end = (said & 0xfff) * 2;
            at += if said & 0x8000 != 0 { 4 } else { 2 };
        }
        (at + ends[3] <= unit.len()).then_some(at + ends[2]..at + ends[3])
    }

    fn films() -> Vec<std::path::PathBuf> {
        if !spatiand_ffmpeg::PATCHED {
            eprintln!("not run: this FFmpeg is not Spatiand's");
            return Vec::new();
        }
        let Some(films) = std::env::var_os("SPATIAND_SOUND_FILM") else {
            eprintln!("not run: SPATIAND_SOUND_FILM names no film");
            return Vec::new();
        };
        std::env::split_paths(&films).collect()
    }

    /// A TrueHD track whose objects cannot be decoded, and whose channels can, is heard in its channels
    /// after half a second. A packet between two that can be begun at is taken and not looked at, and was
    /// counted as one that had been decoded: the track was never given up, and all of the film was silent.
    #[test]
    fn a_track_whose_objects_cannot_be_decoded_is_heard_in_its_channels() {
        for film in films() {
            unsafe {
                let read = read(&film, 20, 4000);
                if (*(*read.stream).codecpar).codec_id != ffi::AV_CODEC_ID_TRUEHD {
                    continue;
                }
                let codec = decoder((*read.stream).codecpar).expect("a film with objects");
                let mut damaged = 0;
                for packet in &read.packets {
                    let unit = std::slice::from_raw_parts_mut((**packet).data, (**packet).size as usize);
                    if let Some(objects) = fourth(unit) {
                        unit[objects.start + objects.len() / 2] ^= 0x10;
                        damaged += 1;
                    }
                }
                assert!(damaged > 8, "{film:?}: only {damaged} units decoding can begin at");
                let (_, _, late, under, over) = heard(&read, codec);
                assert!(under > 0.001 && over == 0.0, "{film:?}: {under} in the channels, {over} overhead");
                assert!(late.abs() < 200, "{film:?}: {late} samples late by the count of them, as SpatiMesh counts them");
            }
        }
    }

    /// One damaged packet at the start does not take the objects from the rest of the film: one of DTS
    /// whose extension cannot be read looked as one of a track without any.
    #[test]
    fn a_first_packet_that_is_damaged_does_not_end_the_objects() {
        for film in films() {
            unsafe {
                let read = read(&film, 20, 4000);
                let codec = decoder((*read.stream).codecpar).expect("a film with objects");
                let (whole, all, ..) = heard(&read, codec);
                let first = *read.packets[0];
                let first = std::slice::from_raw_parts_mut(first.data, first.size as usize);
                // Of DTS, all of the extension and not the channels before it.
                let from = first.windows(4).position(|bytes| bytes == [0x64, 0x58, 0x20, 0x25]).unwrap_or(first.len() / 2);
                first[from..].fill(0);
                let (begins, count, late, _, over) = heard(&read, codec);
                assert!(over > 0.0001, "{film:?}: nothing overhead");
                assert!((begins - whole).abs() < 0.002 && late.abs() < 200 && (count - all).abs() < 200, "{film:?}: from {begins} ({whole}), {count} samples ({all}), {late} late");
            }
        }
    }

    /// What a container leaves out at a track's start is left out by the default decoder as it is by
    /// FFmpeg's own, with objects and without: a film cut between two of its key frames kept more than
    /// thirty milliseconds from before the cut.
    #[test]
    fn what_a_container_leaves_out_is_left_out() {
        if !spatiand_ffmpeg::PATCHED || !Path::new("/usr/bin/ffmpeg").exists() {
            eprintln!("not run: this FFmpeg is not Spatiand's, or there is no ffmpeg program");
            return;
        }
        let dir = std::env::temp_dir().join(format!("spatiand-objects-cut-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ffmpeg = |args: &[&std::ffi::OsStr]| {
            let out = std::process::Command::new("/usr/bin/ffmpeg").args(["-nostdin", "-y", "-loglevel", "error"]).args(args).current_dir(&dir).output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        };
        ffmpeg(
            &[
                "-f", "lavfi", "-i", "testsrc2=s=160x90:r=25:d=8", "-f", "lavfi", "-i", "sine=frequency=500:duration=8,aformat=channel_layouts=5.1",
                "-c:v", "mpeg4", "-g", "250", "-c:a", "eac3", "whole.mp4",
            ]
            .map(std::ffi::OsStr::new),
        );
        let mut cuts = vec![(dir.join("whole.mp4"), "3.3")];
        cuts.extend(films().into_iter().filter(|film| film.extension().is_some_and(|e| e == "mp4")).map(|film| (film, "20")));
        for (film, from) in cuts {
            ffmpeg(&["-ss".as_ref(), from.as_ref(), "-i".as_ref(), film.as_ref(), "-t".as_ref(), "2".as_ref(), "-map".as_ref(), "0:a".as_ref(), "-c".as_ref(), "copy".as_ref(), "cut.mp4".as_ref()]);
            unsafe {
                let read = read(&dir.join("cut.mp4"), 0, usize::MAX);
                let (from, count, ..) = heard(&read, ffi::avcodec_find_decoder((*(*read.stream).codecpar).codec_id));
                let (wanted, all, ..) = heard(&read, ffi::avcodec_find_decoder_by_name(c"eac3".as_ptr()));
                // The mix of objects is 32 samples later than FFmpeg's channels.
                assert!((from - wanted).abs() < 0.001 && (count - all).abs() <= 32, "{film:?}: {count} samples from {from}, and FFmpeg's own {all} from {wanted}");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
