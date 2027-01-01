//! **Whatever bytes come from the other end**: every decoder of the link given valid messages with
//! bytes changed, cut off, repeated and swapped, and with lengths and counts made huge. Each is an
//! error or a value: never a panic, never memory set aside by a number the bytes only name, never a
//! long time; and a value that is said again is the same value.
//!
//! A few thousand of each here; `ANY_BYTES=200000` for as many as that, `ANY_SEED` for others.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::time::{Duration, Instant};

use spatiand_stream::audio::{self, AudioHeader, Coding, Packets};
use spatiand_stream::catalog::*;
use spatiand_stream::control::*;
use spatiand_stream::side::Side;
use spatiand_stream::video::{split, Arrival, Codec, Packet, Reassembler, FLAG_KEYFRAME, HEADER_LEN};

/// The system's memory, with what this thread has of it counted, and the most it had.
struct Counted;

thread_local! {
    static HAS: Cell<isize> = const { Cell::new(0) };
    static MOST: Cell<isize> = const { Cell::new(0) };
}

fn count(bytes: isize) {
    let _ = HAS.try_with(|has| {
        has.set(has.get() + bytes);
        let _ = MOST.try_with(|most| most.set(most.get().max(has.get())));
    });
}

// SAFETY: the system's own allocator, with numbers kept beside it.
unsafe impl GlobalAlloc for Counted {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(layout.size() as isize);
        System.alloc(layout)
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        count(-(layout.size() as isize));
        System.dealloc(at, layout)
    }
}

#[global_allocator]
static MEMORY: Counted = Counted;

/// What `f` gives, and the most memory it had at once.
fn memory<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let before = HAS.get();
    MOST.set(before);
    let out = f();
    (out, (MOST.get() - before).max(0) as usize)
}

/// SplitMix64.
struct Chance(u64);

impl Chance {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

fn number(name: &str, otherwise: u64) -> u64 {
    std::env::var(name).ok().and_then(|n| n.parse().ok()).unwrap_or(otherwise)
}

/// `bytes`, changed in one to four places.
fn changed(bytes: &[u8], chance: &mut Chance) -> Vec<u8> {
    let mut out = bytes.to_vec();
    for _ in 0..1 + chance.below(4) {
        let at = chance.below(out.len() + 1);
        match chance.below(9) {
            0 if at < out.len() => out[at] ^= 1 << chance.below(8),
            1 if at < out.len() => out[at] = [0, 1, 0x7f, 0x80, 0xc3, 0xfe, 0xff][chance.below(7)],
            2 if at < out.len() => out[at] = out[at].wrapping_add(if chance.below(2) == 0 { 1 } else { 0xff }),
            // A number as long as a number may be, and one longer: a length, a count, a tag.
            3 => {
                let huge: [&[u8]; 5] =
                    [&[0xff, 0xff, 0xff, 0xff, 0x0f], &[0x80, 0x80, 0x80, 0x10], &[0xff; 9], &[0xff, 0xff, 0x7f], &[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 1]];
                let huge = huge[chance.below(5)];
                let end = (at + chance.below(3)).min(out.len());
                out.splice(at..end, huge.iter().copied());
            }
            4 => out.truncate(at),
            5 => {
                let end = (at + 1 + chance.below(40)).min(out.len());
                let piece = out[at..end].to_vec();
                let to = chance.below(out.len() + 1);
                out.splice(to..to, piece);
            }
            6 if out.len() > 1 => {
                let other = chance.below(out.len());
                let at = at.min(out.len() - 1);
                out.swap(at, other);
            }
            7 => {
                let end = (at + chance.below(8)).min(out.len());
                out.drain(at..end);
            }
            _ => out.insert(at, chance.next() as u8),
        }
    }
    out
}

/// Every kind, changed `ANY_BYTES` times in all.
fn many(name: &str, valid: &[Vec<u8>], mut held_to: impl FnMut(&[u8]) -> bool) {
    let cases = number("ANY_BYTES", 4000);
    let seed = number("ANY_SEED", 1);
    let mut chance = Chance(seed);
    let (mut taken, mut longest, mut most) = (0, Duration::ZERO, 0);
    for bytes in valid {
        assert!(held_to(bytes), "{name}: a valid one was not taken");
    }
    for case in 0..cases {
        let bytes = changed(&valid[chance.below(valid.len())], &mut chance);
        let began = Instant::now();
        let shown = || format!("{name}, seed {seed}, case {case}: {bytes:02x?}");
        let (good, memory) = memory(|| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| held_to(&bytes))).unwrap_or_else(|_| panic!("{}", shown()))
        });
        taken += good as u64;
        longest = longest.max(began.elapsed());
        most = most.max(memory);
        assert!(memory < (4 << 20) + 200 * bytes.len(), "{memory} bytes set aside: {}", shown());
        assert!(began.elapsed() < Duration::from_secs(2), "{:?}: {}", began.elapsed(), shown());
    }
    println!("{name}: {cases} cases, {taken} taken, {longest:?} the longest, {most} bytes the most");
}

/// A message read, said again and read again: the same bytes the second time as the first.
fn said_again<T: serde::Serialize + serde::de::DeserializeOwned>(bytes: &[u8]) -> bool {
    let Ok(said) = spatiand_stream::from_bytes::<T>(bytes) else { return false };
    let again = spatiand_stream::to_bytes(&said).expect("what was read can be said");
    let twice: T = spatiand_stream::from_bytes(&again).expect("and read again");
    assert_eq!(spatiand_stream::to_bytes(&twice).unwrap(), again);
    true
}

fn written<T: serde::Serialize>(messages: &[T]) -> Vec<Vec<u8>> {
    messages.iter().map(|m| spatiand_stream::to_bytes(m).unwrap()).collect()
}

fn file(path: &str) -> ConfigFile {
    ConfigFile { path: path.into(), modified_ms: 1_791_989_283_000, hash: 42, deleted: false }
}

fn syncs() -> Vec<ConfigSync> {
    vec![
        ConfigSync::Manifest { files: vec![file("spatireel.json"), file("assistant/chats/a.json")], reads_changes: true },
        ConfigSync::Want { paths: vec!["a".into(), "b/c".into()] },
        ConfigSync::File { path: "a".into(), modified_ms: 7, bytes: Some(b"what is in it".to_vec()) },
        ConfigSync::File { path: "a".into(), modified_ms: 7, bytes: None },
        ConfigSync::Part { path: "a".into(), modified_ms: 7, hash: 9, total: 1 << 40, offset: 1 << 30, bytes: vec![1; 60] },
        ConfigSync::More { path: "a".into(), modified_ms: 7, hash: 9, offset: 1 << 30 },
        ConfigSync::Changes { files: vec![file("ai.json")] },
    ]
}

fn boards() -> Vec<Clipboard> {
    vec![
        Clipboard::Offer { mime_types: vec!["text/plain;charset=utf-8".into(), "image/png".into()], text: Some("h\u{e9}llo".into()), bytes: 6 },
        Clipboard::Want { mime_type: "image/png".into(), pieces: None },
        Clipboard::Want { mime_type: "image/png".into(), pieces: Some(70_000) },
        Clipboard::Data { mime_type: "image/png".into(), bytes: vec![0x89; 80] },
        Clipboard::Piece { pieces: 70_000, bytes: vec![0x89; 80], more: true },
    ]
}

#[test]
fn whatever_a_session_says() {
    let window = WindowId(3);
    let inputs = [
        Input::Motion { x: 12.5, y: -400.0 },
        Input::Leave,
        Input::Button { button: 0x110, pressed: true },
        Input::Scroll { horizontal: 1.0, vertical: -2.0 },
        Input::Key { code: 30, pressed: true },
        Input::FingerScroll { horizontal: 1.0, vertical: -2.0 },
        Input::ScrollStop,
        Input::Text { character: '\u{1f600}' },
    ];
    let mut said = vec![
        ClientMessage::Hello { version: 3, codecs: vec![Codec::H265, Codec::Av1, Codec::H264], max_size: (3840, 2160), refresh_mhz: 72_000, session: "deck".into() },
        ClientMessage::Launch { app: "firestorm".into() },
        ClientMessage::Close { window },
        ClientMessage::Configure { window, width: 1280, height: 800 },
        ClientMessage::Focus { window: Some(window) },
        ClientMessage::Visibility { windows: vec![Seen { window, angular_width_mrad: 700, in_view: true, focused: false }; 3] },
        ClientMessage::Bandwidth(Bandwidth::default()),
        ClientMessage::WantKeyframe { window },
        ClientMessage::Pad(Pad { buttons: 3, dpad: 1, left: (0.5, -0.5), right: (0.0, 1.0), triggers: (1.0, 0.0), extra: [0.25; 4] }),
        ClientMessage::Viewport(Viewport {
            seq: 9,
            time_us: 1_234_567,
            orientation: [0.0, 0.0, 0.0, 1.0],
            position: [0.0, 1.6, 0.0],
            eye_position: [[-0.032, 1.6, 0.0], [0.032, 1.6, 0.0]],
            fov: [[-1.0, 1.0, 1.0, -1.0]; 2],
            render_size: (2304, 1296),
        }),
        ClientMessage::Detach,
        ClientMessage::ForceQuit { app: "firestorm".into() },
        ClientMessage::Glasses { on: true },
        ClientMessage::Show { window },
        ClientMessage::PairStart { spake: vec![0x41; 33] },
        ClientMessage::PairConfirm { confirm: vec![7; 32] },
        ClientMessage::Menu(MenuAsk::Open { window }),
        ClientMessage::Menu(MenuAsk::Choose { row: 2, level: Some(7) }),
        ClientMessage::Menu(MenuAsk::Back),
        ClientMessage::NoticePress {},
        ClientMessage::Links { opens: true, says_had: true },
        ClientMessage::LinkHere { id: 7 },
        ClientMessage::LinkHad { id: 8 },
        ClientMessage::Away { windows: vec![window, WindowId(900)] },
    ];
    said.extend(inputs.iter().map(|input| ClientMessage::InputAt { window, input: *input, time_ms: 4_000_000_000 }));
    said.extend(inputs.iter().map(|input| ClientMessage::Input { window, input: *input }));
    said.extend(boards().into_iter().map(ClientMessage::Clipboard));
    said.extend(syncs().into_iter().map(ClientMessage::ConfigSync));
    many("a session's message", &written(&said), said_again::<ClientMessage>);
}

/// **The longest message there may be is not a gigabyte and a half in memory** (hunt 27's list): 33 MB of empty names are 33
/// million of them, at 24 bytes and more each. And what honest ends say is taken as it was: the largest paste, and a settings
/// folder of far more files than anybody has.
#[test]
fn the_longest_message_is_not_many_times_as_long_in_memory() {
    // A `Want` of as many empty paths as fit: how many (a varint of four bytes), and a nought for each.
    let most = spatiand_stream::link::MAX_CONTROL;
    let mut names = spatiand_stream::to_bytes(&Side::Sync(ConfigSync::Want { paths: Vec::new() })).unwrap();
    assert_eq!(names.pop(), Some(0));
    let count = most - names.len() - 4;
    names.extend((0..4).map(|n| (count >> (7 * n)) as u8 & 0x7f | if n < 3 { 0x80 } else { 0 }));
    names.resize(most, 0);
    let (good, had) = memory(|| spatiand_stream::from_bytes::<Side>(&names).is_ok());
    assert!(!good && had < 64 << 20, "{had} bytes");

    let files: Vec<_> = (0..100_000).map(|n| file(&format!("assistant/pals/somebody/pictures/{n}.png"))).collect();
    let paste = Clipboard::Data { mime_type: "image/png".into(), bytes: vec![7; spatiand_stream::clipboard::LARGEST] };
    for said in [ClientMessage::ConfigSync(ConfigSync::Manifest { files, reads_changes: true }), ClientMessage::Clipboard(paste)] {
        let bytes = spatiand_stream::to_bytes(&said).unwrap();
        let (read, had) = memory(|| spatiand_stream::from_bytes::<ClientMessage>(&bytes).unwrap());
        assert!(read == said && had < 64 << 20, "{had} bytes for {}", bytes.len());
    }
}

#[test]
fn whatever_a_host_says() {
    let window = WindowId(3);
    let app = App {
        icon: Some("secondlife".into()),
        icon_png: Some(vec![0x89; 200]),
        kind: AppKind::Vr,
        eyes: Eyes::SideBySide,
        audio: AudioMode::Surround71,
        pad: PadProfile::Ndof8,
        detach: Detach::Throttle { fps: 5 },
        args: vec!["--login".into()],
        env: vec![("LANG".into(), "C".into())],
        workdir: Some("/opt".into()),
        ..App::new("secondlife", "Second Life", "/opt/sl/sl")
    };
    let info = WindowInfo { window, app: "firestorm".into(), title: "Firestorm".into(), width: 1920, height: 1080, parent: Some((WindowId(1), -4, 9)) };
    let mut said = vec![
        HostMessage::Welcome { version: 3, host: "workshop".into(), reattached: true, reads_away: true },
        HostMessage::Refused { version: 3, reason: "no".into() },
        HostMessage::Catalog { apps: vec![app.clone(), App::new("a", "A", "/a"), app] },
        HostMessage::Opened(info),
        HostMessage::Closed { window },
        HostMessage::Retitled { window, title: "T\u{ef}tle".into() },
        HostMessage::Stream { window, codec: Codec::H265, width: 1920, height: 1080, eyes: Eyes::TopBottom },
        HostMessage::Cursor { width: 2, height: 2, hotspot: (1, 1), pixels: vec![0xff; 16] },
        HostMessage::Microphone { wanted: true },
        HostMessage::Exited { app: "a".into(), status: Some(-1) },
        HostMessage::Rumble { strong: 9, weak: 65_535 },
        HostMessage::Layer { window, layer: Layer::Projection },
        HostMessage::CursorDrawn { window, drawn: true },
        HostMessage::Notice { text: "Messages\nLunch at one?".into() },
        HostMessage::Offered { window, title: "Mail".into() },
        HostMessage::OfferedScreen { window, title: "Its screen".into() },
        HostMessage::Density { window, pixels_per_point: 2.0 },
        HostMessage::PairReply { spake: vec![0x42; 33], confirm: vec![9; 32] },
        HostMessage::Menu(MenuSaid::Offered { window }),
        HostMessage::Menu(MenuSaid::Level { title: "Edit".into(), rows: vec![MenuRow { label: "File".into(), detail: "Opens more".into() }; 2], level: Some(3) }),
        HostMessage::Menu(MenuSaid::Done),
        HostMessage::Held(Held::Locked { unlock: "Touch ID".into() }),
        HostMessage::Held(Held::No),
        HostMessage::Part { window, from: 123_456, source: (0, 0, 1472, 1318), across: (1472, 1318), inside: (0, 0, 1472, 913), beside: vec![(900, 880, 420, 438), (-1, -2, 3, 4)] },
        HostMessage::OpenLink { id: 2, app: "claude".into(), url: "https://example.com/sign-in".into(), back: vec![8123, 53682] },
        HostMessage::Stopping,
    ];
    said.extend(boards().into_iter().map(HostMessage::Clipboard));
    said.extend(syncs().into_iter().map(HostMessage::ConfigSync));
    many("a host's message", &written(&said), said_again::<HostMessage>);
}

#[test]
fn whatever_is_said_on_a_side_link() {
    let mut said = vec![Side::Hello { name: "deck".into(), host: false }, Side::Pal("{\"Stop\":null}".into())];
    said.extend(syncs().into_iter().map(Side::Sync));
    many("a side link's message", &written(&said), said_again::<Side>);
}

/// A sound stream: its header, and packets behind it in whatever pieces they come.
#[test]
fn whatever_comes_as_sound() {
    let header = |coding| AudioHeader { app: "chrome".into(), rate: audio::RATE, channels: 2, coding }.encode();
    let sound = [header(Coding::Opus), audio::frame(&[7; 60]), audio::frame(&[]), audio::frame(&[1; 300])].concat();
    many("a sound stream", &[sound, header(Coding::Pcm)], |bytes| {
        let Some(first) = bytes.get(..8) else { return false };
        let Some(length) = AudioHeader::length(first.try_into().unwrap()) else { return false };
        assert!(length <= 4096);
        let Some(body) = bytes.get(8..8 + length) else { return false };
        let read = AudioHeader::decode(body);
        let (mut packets, mut taken) = (Packets::default(), 0);
        for piece in bytes[8 + length..].chunks(5) {
            packets.feed(piece);
            loop {
                match packets.next() {
                    Ok(Some(packet)) => taken += 2 + packet.len(),
                    Ok(None) => break,
                    Err(_) => return read.is_some(),
                }
            }
        }
        assert!(taken <= bytes.len() - 8 - length);
        read.is_some()
    });
}

/// Pictures' packets, some lost, doubled, late and changed: whatever comes, a frame handed on is as
/// long as its pieces, no frame is handed on twice or goes back, and one given up on is said to be.
#[test]
fn whatever_comes_as_a_picture() {
    let cases = number("ANY_BYTES", 4000);
    let mut chance = Chance(number("ANY_SEED", 1));
    let (mut whole, mut lost) = (0u64, 0u64);
    let mut done = 0;
    while done < cases {
        let mut frames = Reassembler::new();
        let mut packets: Vec<Vec<u8>> = Vec::new();
        for frame in 1..=1 + chance.below(12) as u32 {
            let payload = vec![frame as u8; 1 + chance.below(6000)];
            for (parts, part, piece) in split(&payload, 200 + chance.below(1200)) {
                let mut packet = Vec::new();
                Packet { window: 7, flags: if frame == 1 { FLAG_KEYFRAME } else { 0 }, frame, viewport: frame, parts, part, captured_us: frame as u64, payload: piece }.write(&mut packet);
                assert_eq!(Packet::read(&packet).unwrap().payload, piece);
                match chance.below(20) {
                    0 => {}
                    1 => packets.extend([packet.clone(), packet]),
                    2 => {
                        let to = chance.below(packets.len() + 1);
                        packets.insert(to, packet)
                    }
                    3 => packets.push(changed(&packet, &mut chance)),
                    _ => packets.push(packet),
                }
            }
        }
        let mut newest = None;
        for bytes in &packets {
            done += 1;
            let ((), memory) = memory(|| {
                let Some(packet) = Packet::read(bytes) else { return };
                assert!(packet.part < packet.parts && bytes.len() == HEADER_LEN + packet.payload.len());
                match frames.accept(&packet) {
                    Arrival::Frame(frame) => {
                        assert!(newest.is_none_or(|n| frame.frame > n), "frame {} after {newest:?}", frame.frame);
                        newest = Some(frame.frame);
                        whole += 1;
                    }
                    Arrival::Lost(_) => lost += 1,
                    Arrival::Partial | Arrival::Stale => {}
                }
            });
            assert!(memory < 4 << 20, "{memory} bytes for one packet of {}", bytes.len());
        }
    }
    println!("pictures: {done} packets, {whole} whole, {lost} said lost");
}

/// What a person types or a file holds, and what a way back begins with.
#[test]
fn whatever_is_read_as_words() {
    let fingerprint = "5d8b6b82dfdeff7e0ad28e5ff9ef47110ebb6349f6b7d6b8cc40816ce4e7b71a";
    let valid: Vec<Vec<u8>> = [fingerprint, "482 913", "ctrl+shift+v", "https://example.com:80/a?b#c", "image/png", "ctrl++"].iter().map(|s| s.as_bytes().to_vec()).collect();
    many("words", &valid, |bytes| {
        let text = String::from_utf8_lossy(bytes);
        if let Ok(read) = text.parse::<spatiand_stream::Fingerprint>() {
            assert_eq!(read.to_string(), text.trim().to_lowercase());
        }
        if let Some(code) = spatiand_stream::pairing::typed(&text) {
            assert_eq!(code.len(), 6);
        }
        spatiand_stream::pairing::show(&text);
        let _ = spatiand_stream::keys::chord(&text);
        let _ = spatiand_stream::keys::typing(&text);
        spatiand_stream::keys::escape(bytes);
        link_may_cross(&text);
        assert!(!link_for_log(&text).chars().any(char::is_control));
        let forms = [text.to_string(), "text/plain".into()];
        spatiand_stream::clipboard::resolve(&text, &spatiand_stream::clipboard::with_text_aliases(&spatiand_stream::clipboard::offered(forms)));
        if let Some(head) = bytes.get(..6) {
            spatiand_stream::way_back::port_of(head.try_into().unwrap());
        }
        true
    });
}
