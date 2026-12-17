use super::*;
use crate::arrays::keys_are_motion;
use crate::motions::{self, sniff, Kind, Sniffed};

const P2: &[u8] = include_bytes!("../arrays/data/aist-p2.pkl");
const P4: &[u8] = include_bytes!("../arrays/data/aist-p4.pkl");
const P5: &[u8] = include_bytes!("../arrays/data/aist-p5.pkl");
const P0: &[u8] = include_bytes!("../arrays/data/lists-p0.pkl");
const EVIL: &[u8] = include_bytes!("../arrays/data/evil.pkl");
const EVIL4: &[u8] = include_bytes!("../arrays/data/evil-p4.pkl");

fn ends(b: &[u8]) -> (&[u8], &[u8]) {
    let most = motions::HEAD;
    if b.len() <= most { (b, &[]) } else { (&b[..most], &b[(b.len() - most).max(most)..]) }
}

#[test]
fn aist_pickles_of_every_protocol_play() {
    for (p, bytes) in [(2, P2), (4, P4), (5, P5)] {
        let (h, t) = ends(bytes);
        assert_eq!(sniff("gBR_sBM_cAll_d04_mBR0_ch01.pkl", h, t), Sniffed::Motion(Kind::Smpl), "protocol {p}");
        let (m, kind) = motions::read("gBR_sBM_cAll_d04_mBR0_ch01.pkl", bytes).unwrap_or_else(|e| panic!("protocol {p}: {e}"));
        // 12 frames at AIST++'s 60 a second, thinned to 30.
        assert_eq!((kind, m.frames.len(), m.fps.round()), (Kind::Smpl, 6, 30.0), "protocol {p}");
        assert!((0.8..1.1).contains(&m.skeleton.offsets[0][1]), "protocol {p}: {:?}", m.skeleton.offsets[0]);
    }
}

#[test]
fn a_text_pickle_of_lists_plays() {
    let (m, kind) = motions::read("walk.pkl", P0).unwrap();
    assert_eq!((kind, m.frames.len()), (Kind::Smpl, 6));
}

/// What a pickle that would run a command asks for is refused, and nothing is run.
#[test]
fn a_pickle_that_would_run_code_is_refused() {
    let ran = std::path::Path::new("/tmp/spatiand-pickle-ran");
    let _ = std::fs::remove_file(ran);
    for bytes in [EVIL, EVIL4] {
        let e = read(bytes).unwrap_err();
        assert!(e.contains("never done here") && (e.contains("posix.system") || e.contains("os.system")), "{e}");
        assert!(motions::read("x.pkl", bytes).is_err());
        let (h, t) = ends(bytes);
        assert_eq!(sniff("x.pkl", h, t), Sniffed::Other);
    }
    // Made by hand: every way a pickle reaches code.
    let cases: &[(&str, &[u8])] = &[
        ("GLOBAL builtins.eval", b"cbuiltins\neval\n(S'1'\ntR."),
        ("STACK_GLOBAL subprocess.Popen", b"\x80\x04\x8c\nsubprocess\x8c\x05Popen\x93)R."),
        ("INST", b"(ios\nsystem\nS'id'\no."),
        ("OBJ", b"(cos\nsystem\nS'id'\no."),
        ("NEWOBJ of a known class", b"\x80\x02cnumpy\nndarray\n)\x81."),
        ("PERSID", b"Pobject-1\n."),
        ("BINPERSID", b"\x80\x02U\x01x\x51."),
        ("EXT1", b"\x80\x02\x82\x01)R."),
        ("NEXT_BUFFER", b"\x80\x05\x97."),
        ("REDUCE of a dict", b"\x80\x02})R."),
        ("BUILD of a dict", b"\x80\x02}}b."),
        ("numpy's _reconstruct of another class", b"\x80\x02cnumpy.core.multiarray\n_reconstruct\ncnumpy\ndtype\nK\x00\x85U\x01b\x87R."),
    ];
    for (what, bytes) in cases {
        assert!(read(bytes).is_err(), "{what} was not refused");
    }
    assert!(!ran.exists(), "something ran");
}

#[test]
fn plain_data_is_read() {
    // {'a': [1, 2.5, 'x'], 'b': (True, None)} at protocol 2, and a list that holds itself.
    let d = read(b"\x80\x02}q\x00(X\x01\x00\x00\x00aq\x01]q\x02(K\x01G@\x04\x00\x00\x00\x00\x00\x00X\x01\x00\x00\x00xq\x03eX\x01\x00\x00\x00bq\x04\x88N\x86q\x05u.").unwrap();
    let Data::Dict(items) = &d else { panic!("{d:?}") };
    assert_eq!(items.len(), 2);
    assert!(matches!(&items[0].1, Data::List(l) if l.len() == 3));
    assert!(read(b"\x80\x02]q\x00h\x00a.").is_ok());
    // A thousand gets of one large list cost nothing.
    let mut b = b"\x80\x02]q\x00(".to_vec();
    b.extend(std::iter::repeat_n(b'K', 1).chain([7]).cycle().take(2000));
    b.extend(b"e(");
    for _ in 0..1000 {
        b.extend(b"h\x00");
    }
    b.extend(b"l.");
    assert!(read(&b).is_ok());
}

#[test]
fn a_pickle_s_start_tells_its_keys() {
    let (h, _) = ends(P2);
    let keys = keys(h, &[]);
    assert!(keys_are_motion(&keys), "{keys:?}");
    assert!(keys.iter().any(|(k, s)| k == "smpl_poses" && s.as_deref() == Some(&[12, 72][..])), "{keys:?}");
    // Longer (72 frames, 50 KB), protocol 2: its first array's numbers run past the start, given
    // as text; its other keys are in its end, each after a four-byte length.
    let long: &[u8] = include_bytes!("../arrays/data/aist-long-p2.pkl");
    for p in [long, P4, P5] {
        let (h, t) = ends(p);
        assert_eq!(sniff("dance.pkl", h, t), Sniffed::Motion(Kind::Smpl));
    }
    let (h, t) = ends(long);
    let keys = super::keys(h, t);
    assert!(keys.iter().any(|(k, s)| k == "smpl_poses" && s.as_deref() == Some(&[72, 72][..])) && keys.iter().any(|(k, _)| k == "smpl_trans"), "{keys:?}");
}

#[test]
fn broken_and_cut_pickles_are_refused_never_a_crash() {
    for (name, b) in [("a.pkl", P2), ("b.pkl", P4), ("c.pkl", P5), ("d.pkl", P0), ("e.pkl", EVIL)] {
        for k in 0..b.len() {
            let _ = motions::read(name, &b[..k]);
            let _ = keys(&b[..k], &[]);
        }
        let mut x = 99u64;
        for _ in 0..1000 {
            let mut c = b.to_vec();
            for _ in 0..3 {
                x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let at = (x >> 33) as usize % c.len();
                c[at] = (x >> 17) as u8;
            }
            let _ = motions::read(name, &c);
        }
    }
    // Lengths far past the end, of every sized instruction.
    for op in [b'T', b'X', b'B', 0x8d, 0x8e, 0x96, 0x8b] {
        let mut b = vec![0x80, 5, op];
        b.extend([0xff; 8]);
        assert!(read(&b).is_err());
    }
}
