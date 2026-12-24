//! The little that is said in SPA's own binary form ("pods"): which sound a stream has, and what a stream's
//! properties say.
//!
//! A pod is its size, its type and that many bytes, filled up to a multiple of eight. An object is a type and an
//! id, and then its properties, each a key, flags and a pod.

use crate::abi::spa_pod;

const BOOL: u32 = 2;
const ID: u32 = 3;
const INT: u32 = 4;
const ARRAY: u32 = 13;
const OBJECT: u32 = 15;
const CHOICE: u32 = 19;

const OBJECT_FORMAT: u32 = 0x4_0003;
/// Which parameters there are: a stream's properties, the formats it can have, and the one it has.
pub const PROPS: u32 = 2;
pub const ENUM_FORMAT: u32 = 3;
pub const FORMAT: u32 = 4;

const MEDIA_TYPE: u32 = 1;
const MEDIA_SUBTYPE: u32 = 2;
const AUDIO_FORMAT: u32 = 0x1_0001;
const AUDIO_RATE: u32 = 0x1_0003;
const AUDIO_CHANNELS: u32 = 0x1_0004;
const AUDIO_POSITION: u32 = 0x1_0005;
/// Sound, and as samples.
const AUDIO: u32 = 1;
const RAW: u32 = 1;
const MUTE: u32 = 0x1_0004;

fn pod(kind: u32, body: &[u32]) -> Vec<u32> {
    let mut out = vec![body.len() as u32 * 4, kind];
    out.extend(body);
    out.resize(out.len().next_multiple_of(2), 0);
    out
}

/// The format a stream has: samples of this kind, interleaved, so many a second, and where each channel is. In
/// words of four bytes, which the library reads in place, aligned to eight by the allocator that has them.
pub fn format(samples: u32, rate: u32, positions: &[u32]) -> Vec<u64> {
    let mut body = vec![OBJECT_FORMAT, ENUM_FORMAT];
    let mut says = |key: u32, value: Vec<u32>| {
        body.extend([key, 0]);
        body.extend(value);
    };
    says(MEDIA_TYPE, pod(ID, &[AUDIO]));
    says(MEDIA_SUBTYPE, pod(ID, &[RAW]));
    says(AUDIO_FORMAT, pod(ID, &[samples]));
    says(AUDIO_RATE, pod(INT, &[rate]));
    says(AUDIO_CHANNELS, pod(INT, &[positions.len() as u32]));
    // An array says the size and the type of each of its members once.
    says(AUDIO_POSITION, pod(ARRAY, &[&[4, ID], positions].concat()));
    let words = pod(OBJECT, &body);
    words.chunks(2).map(|two| u64::from_ne_bytes([two[0].to_ne_bytes(), two[1].to_ne_bytes()].concat().try_into().unwrap())).collect()
}

/// The properties of an object that are one number each: a yes or no, an id or a number.
///
/// SAFETY: a pod as the library hands it out, or null.
unsafe fn numbers(pod: *const spa_pod) -> Vec<(u32, u32)> {
    let Some(&[size, OBJECT]) = (pod as *const [u32; 2]).as_ref() else { return Vec::new() };
    let words = std::slice::from_raw_parts((pod as *const u32).add(2), size as usize / 4);
    let mut out = Vec::new();
    let mut at = 2;
    while let Some(&[key, _, size, kind]) = words.get(at..at + 4) {
        let value = &words[at + 4..];
        match kind {
            BOOL | ID | INT => out.extend(value.first().map(|value| (key, *value))),
            // One of several, of which the first is the one there is.
            CHOICE if value.get(3).is_some_and(|kind| [BOOL, ID, INT].contains(kind)) => out.extend(value.get(4).map(|value| (key, *value))),
            _ => {}
        }
        at += 4 + (size as usize).next_multiple_of(8) / 4;
    }
    out
}

fn of(all: &[(u32, u32)], key: u32) -> Option<u32> {
    all.iter().find(|(is, _)| *is == key).map(|(_, value)| *value)
}

/// How many channels a stream's sound has, by the format it has come to.
///
/// SAFETY: as for [`numbers`].
pub unsafe fn channels(pod: *const spa_pod) -> Option<u32> {
    of(&numbers(pod), AUDIO_CHANNELS)
}

/// Whether a stream is muted, if this says.
///
/// SAFETY: as for [`numbers`].
pub unsafe fn muted(pod: *const spa_pod) -> Option<bool> {
    of(&numbers(pod), MUTE).map(|muted| muted != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_format_is_said_as_the_headers_have_it() {
        // What `spa_format_audio_raw_build` writes for 48 kHz of 32-bit floats, left and right.
        let built: [u32; 38] = [
            160, 15, 0x4_0003, 3, 1, 0, 4, 3, 1, 0, 2, 0, 4, 3, 1, 0, 0x1_0001, 0, 4, 3, 283, 0, 0x1_0003, 0, 4, 4, 48_000, 0, 0x1_0004, 0, 4, 4, 2,
            0, 0x1_0005, 0, 16, 13,
        ];
        let words: Vec<u32> = format(283, 48_000, &[3, 4]).iter().flat_map(|two| [*two as u32, (*two >> 32) as u32]).collect();
        assert_eq!(words[..38], built);
        assert_eq!(words[38..], [4, 3, 3, 4]);
    }

    #[test]
    fn what_a_format_says_is_read() {
        let format = format(259, 44_100, &[2]);
        let pod = format.as_ptr().cast();
        // SAFETY: it has just been built.
        unsafe {
            assert_eq!(channels(pod), Some(1));
            assert_eq!(of(&numbers(pod), AUDIO_RATE), Some(44_100));
            assert_eq!(channels(std::ptr::null()), None);
        }
    }
}
