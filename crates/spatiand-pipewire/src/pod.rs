//! The little that is said in SPA's own binary form ("pods"): which sound a stream has, and what a stream's
//! properties say.
//!
//! A pod is its size, its type and that many bytes, filled up to a multiple of eight. An object is a type and an
//! id, and then its properties, each a key, flags and a pod.

use crate::abi::spa_pod;

const BOOL: u32 = 2;
const ID: u32 = 3;
const INT: u32 = 4;
const FLOAT: u32 = 6;
const ARRAY: u32 = 13;
const OBJECT: u32 = 15;
const CHOICE: u32 = 19;

const OBJECT_PROPS: u32 = 0x4_0002;
const OBJECT_FORMAT: u32 = 0x4_0003;
const OBJECT_ROUTE: u32 = 0x4_0009;
/// Which parameters there are: a node's properties, the formats it can have, the one it has, and a sound card's ways out
/// and in.
pub const PROPS: u32 = 2;
pub const ENUM_FORMAT: u32 = 3;
pub const FORMAT: u32 = 4;
pub const ROUTE: u32 = 13;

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
const VOLUMES: u32 = 0x1_0008;
const ROUTE_INDEX: u32 = 1;
const ROUTE_DEVICE: u32 = 3;
const ROUTE_PROPS: u32 = 10;
const ROUTE_SAVE: u32 = 13;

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
    in_eights(pod(OBJECT, &body))
}

fn in_eights(words: Vec<u32>) -> Vec<u64> {
    words.chunks(2).map(|two| u64::from_ne_bytes([two[0].to_ne_bytes(), two[1].to_ne_bytes()].concat().try_into().unwrap())).collect()
}

/// How loud a node or a way of a sound card's is, as far as it says.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Level {
    pub muted: Option<bool>,
    /// By how much each channel is multiplied: the cube of what a mixer shows.
    pub volumes: Vec<f32>,
}

impl Level {
    /// With what is new in another.
    pub fn and(&self, other: Level) -> Level {
        Level { muted: other.muted.or(self.muted), volumes: if other.volumes.is_empty() { self.volumes.clone() } else { other.volumes } }
    }

    /// As properties under this parameter.
    fn said(&self, id: u32) -> Vec<u32> {
        let mut body = vec![OBJECT_PROPS, id];
        if let Some(muted) = self.muted {
            body.extend([MUTE, 0]);
            body.extend(pod(BOOL, &[muted.into()]));
        }
        if !self.volumes.is_empty() {
            let volumes = self.volumes.iter().map(|volume| volume.to_bits());
            body.extend([VOLUMES, 0]);
            body.extend(pod(ARRAY, &[4, FLOAT].into_iter().chain(volumes).collect::<Vec<_>>()));
        }
        pod(OBJECT, &body)
    }

    /// For a node to have.
    pub fn for_a_node(&self) -> Vec<u64> {
        in_eights(self.said(PROPS))
    }

    /// For this way of a sound card's to have, and to keep.
    pub fn for_a_way(&self, index: u32, device: u32) -> Vec<u64> {
        let mut body = vec![OBJECT_ROUTE, ROUTE, ROUTE_INDEX, 0];
        body.extend(pod(INT, &[index]));
        body.extend([ROUTE_DEVICE, 0]);
        body.extend(pod(INT, &[device]));
        body.extend([ROUTE_PROPS, 0]);
        body.extend(self.said(ROUTE));
        body.extend([ROUTE_SAVE, 0]);
        body.extend(pod(BOOL, &[1]));
        in_eights(pod(OBJECT, &body))
    }

    fn of(body: &[u32]) -> Level {
        let volumes = property(body, VOLUMES).filter(|(kind, value)| *kind == ARRAY && value.get(..2) == Some(&[4, FLOAT]));
        Level { muted: of(&single(body), MUTE).map(|muted| muted != 0), volumes: volumes.map_or(vec![], |(_, value)| value[2..].iter().map(|bits| f32::from_bits(*bits)).collect()) }
    }
}

/// How loud a node says that it is.
///
/// SAFETY: a pod as the library hands it out, or null.
pub unsafe fn level(pod: *const spa_pod) -> Level {
    Level::of(body(pod))
}

/// The way that is in use to or from one of a sound card's devices: its number, whose it is, and how loud.
///
/// SAFETY: as for [`level`].
pub unsafe fn way(pod: *const spa_pod) -> Option<(u32, u32, Level)> {
    let body = body(pod);
    let numbers = single(body);
    let level = property(body, ROUTE_PROPS).filter(|(kind, _)| *kind == OBJECT).map_or(Level::default(), |(_, value)| Level::of(value));
    Some((of(&numbers, ROUTE_INDEX)?, of(&numbers, ROUTE_DEVICE)?, level))
}

/// What an object is made of, in words; nothing of anything else.
unsafe fn body<'a>(pod: *const spa_pod) -> &'a [u32] {
    let Some(&[size, OBJECT]) = (pod as *const [u32; 2]).as_ref() else { return &[] };
    std::slice::from_raw_parts((pod as *const u32).add(2), size as usize / 4)
}

/// The type and the words of one of its properties.
fn property(words: &[u32], wanted: u32) -> Option<(u32, &[u32])> {
    let mut at = 2;
    while let Some(&[key, _, size, kind]) = words.get(at..at + 4) {
        if key == wanted {
            return Some((kind, words.get(at + 4..at + 4 + size as usize / 4)?));
        }
        at += 4 + (size as usize).next_multiple_of(8) / 4;
    }
    None
}

/// The properties of an object that are one number each: a yes or no, an id or a number.
///
/// SAFETY: as for [`level`].
unsafe fn numbers(pod: *const spa_pod) -> Vec<(u32, u32)> {
    single(body(pod))
}

fn single(words: &[u32]) -> Vec<(u32, u32)> {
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
    fn a_way_is_said_as_the_headers_have_it_and_read() {
        // What `spa_pod_builder` writes for the third way, to the first device, left and right at half, not muted.
        let built: [u32; 42] = [
            160, 15, 0x4_0009, 13, 1, 0, 4, 4, 3, 0, 3, 0, 4, 4, 1, 0, 10, 0, 64, 15, 0x4_0002, 13, 0x1_0004, 0, 4, 2, 0, 0, 0x1_0008, 0, 16, 13, 4, 6,
            1_040_187_392, 1_040_187_392, 13, 0, 4, 2, 1, 0,
        ];
        let half = Level { muted: Some(false), volumes: vec![0.125; 2] };
        let said = half.for_a_way(3, 1);
        let words: Vec<u32> = said.iter().flat_map(|two| [*two as u32, (*two >> 32) as u32]).collect();
        assert_eq!(words, built);
        let node = Level { muted: None, volumes: vec![1.0, 0.0, 0.5] }.for_a_node();
        // SAFETY: they have just been built.
        unsafe {
            assert_eq!(way(said.as_ptr().cast()), Some((3, 1, half.clone())));
            assert_eq!(half.and(level(node.as_ptr().cast())), Level { muted: Some(false), volumes: vec![1.0, 0.0, 0.5] });
        }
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
