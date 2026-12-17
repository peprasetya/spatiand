use super::*;
use crate::motions::{read, sniff, Sniffed};
use glam::Quat;

const AMASS: &[u8] = include_bytes!("data/amass.npz");
const JOINTS: &[u8] = include_bytes!("data/joints.npy");
const FEATURES: &[u8] = include_bytes!("data/features.npy");

/// A file's first and last bytes as SpatiShelf reads them to tell it.
fn ends(b: &[u8]) -> (&[u8], &[u8]) {
    let most = motions::HEAD;
    if b.len() <= most { (b, &[]) } else { (&b[..most], &b[(b.len() - most).max(most)..]) }
}

/// Every cut of a file, and a thousand of its bytes changed, read without a crash.
fn survives(name: &str, b: &[u8]) {
    for k in (0..b.len()).step_by((b.len() / 400).max(1)) {
        let _ = read(name, &b[..k]);
        let (h, t) = ends(&b[..k]);
        let _ = sniff(name, h, t);
    }
    let mut x = 12345u64;
    for _ in 0..300 {
        let mut c = b.to_vec();
        for _ in 0..4 {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let at = (x >> 33) as usize % c.len();
            c[at] = (x >> 17) as u8;
        }
        let _ = read(name, &c);
    }
}

#[test]
fn an_npy_header_is_read() {
    let h = npy_header(JOINTS).unwrap();
    assert_eq!((h.descr.as_str(), h.fortran, h.shape.as_slice()), ("<f4", false, &[10usize, 22, 3][..]));
    assert_eq!(number_type("<f8"), Some(('f', 8, false)));
    assert_eq!(number_type(">i2"), Some(('i', 2, true)));
    assert_eq!(number_type("<U6"), None);
    assert_eq!(number_type("|O"), None);
}

#[test]
fn joints_places_in_an_npy_play() {
    let (h, t) = ends(JOINTS);
    assert_eq!(sniff("walk.npy", h, t), Sniffed::Motion(Kind::Joints));
    let (m, kind) = read("walk.npy", JOINTS).unwrap();
    assert_eq!((kind, m.frames.len()), (Kind::Joints, 10));
    // Standing: its pelvis a leg's length over its ground.
    assert!((0.8..1.1).contains(&m.skeleton.offsets[0][1]), "{:?}", m.skeleton.offsets[0]);
}

#[test]
fn humanml3d_features_are_brought_back_to_joints() {
    let (h, t) = ends(FEATURES);
    assert!(matches!(sniff("000021.npy", h, t), Sniffed::Motion(_)));
    let (m, kind) = read("000021.npy", FEATURES).unwrap();
    assert_eq!((kind, m.frames.len()), (Kind::HumanMl3d, 10));
    // The same walk as the joints' file: as tall, its hips as wide.
    let (j, _) = read("walk.npy", JOINTS).unwrap();
    assert!((m.skeleton.offsets[0][1] - j.skeleton.offsets[0][1]).abs() < 0.05);
}

#[test]
fn amass_npz_plays_stood_up() {
    let (h, t) = ends(AMASS);
    assert_eq!(sniff("walk_poses.npz", h, t), Sniffed::Motion(Kind::Smpl));
    let keys = npz_keys(h, t);
    assert!(keys.iter().any(|(k, _)| k == "poses") && keys.iter().any(|(k, _)| k == "mocap_framerate"), "{keys:?}");
    let (m, kind) = read("walk_poses.npz", AMASS).unwrap();
    // 12 frames at 60 a second, thinned to 30.
    assert_eq!((kind, m.frames.len(), m.fps.round()), (Kind::Smpl, 6, 30.0));
    assert!((0.8..1.1).contains(&m.skeleton.offsets[0][1]), "stood up: {:?}", m.skeleton.offsets[0]);
}

#[test]
fn an_npz_of_other_arrays_is_not_a_motion() {
    // A zip of one array that is no body's: (5, 4).
    let mut npy = b"\x93NUMPY\x01\x00".to_vec();
    let header = "{'descr': '<f4', 'fortran_order': False, 'shape': (5, 4), }";
    let header = format!("{header:<117}\n");
    npy.extend((header.len() as u16).to_le_bytes());
    npy.extend(header.as_bytes());
    npy.extend([0u8; 80]);
    let zip = stored_zip(&[("weights.npy", &npy)]);
    let (h, t) = ends(&zip);
    assert_eq!(sniff("model.npz", h, t), Sniffed::Other);
    assert!(read("model.npz", &zip).is_err());
    assert!(read_npz(&zip).is_ok());
}

/// A zip of these files, stored.
fn stored_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut dir = Vec::new();
    for (name, data) in files {
        let at = out.len() as u32;
        out.extend(0x0403_4b50u32.to_le_bytes());
        out.extend([20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        out.extend((data.len() as u32).to_le_bytes());
        out.extend((data.len() as u32).to_le_bytes());
        out.extend((name.len() as u16).to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out.extend(name.as_bytes());
        out.extend(*data);
        dir.extend(0x0201_4b50u32.to_le_bytes());
        dir.extend([20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        dir.extend((data.len() as u32).to_le_bytes());
        dir.extend((data.len() as u32).to_le_bytes());
        dir.extend((name.len() as u16).to_le_bytes());
        dir.extend([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        dir.extend(at.to_le_bytes());
        dir.extend(name.as_bytes());
    }
    let dir_at = out.len() as u32;
    out.extend(&dir);
    out.extend(0x0605_4b50u32.to_le_bytes());
    out.extend([0, 0, 0, 0]);
    out.extend((files.len() as u16).to_le_bytes());
    out.extend((files.len() as u16).to_le_bytes());
    out.extend((dir.len() as u32).to_le_bytes());
    out.extend(dir_at.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out
}

#[test]
fn an_array_larger_than_its_file_or_than_is_read_is_refused() {
    for shape in ["(1099511627776, 3)", "(100, 22, 3)", "(18446744073709551615, 2)"] {
        let header = format!("{{'descr': '<f4', 'fortran_order': False, 'shape': {shape}, }}");
        let mut npy = b"\x93NUMPY\x01\x00".to_vec();
        npy.extend((header.len() as u16).to_le_bytes());
        npy.extend(header.as_bytes());
        npy.extend([0u8; 64]);
        let mut budget = MOST_VALUES;
        assert!(read_npy(&npy, &mut budget).is_err(), "{shape}");
    }
}

#[test]
fn an_entry_that_inflates_past_what_it_said_is_refused() {
    let zeros = vec![0u8; 4 << 20];
    let packed = miniz_oxide::deflate::compress_to_vec(&zeros, 6);
    let mut zip = stored_zip(&[("poses.npy", &packed)]);
    // Say it is deflated, and 100 bytes when inflated.
    let local_method = 8;
    zip[8] = local_method;
    let dir = zip.windows(4).position(|w| w == 0x0201_4b50u32.to_le_bytes()).unwrap();
    zip[dir + 10] = 8;
    zip[dir + 24..dir + 28].copy_from_slice(&100u32.to_le_bytes());
    let e = read_npz(&zip).unwrap_err();
    assert!(e.contains("larger than it said") || e.contains("broken"), "{e}");
}

#[test]
fn fortran_order_and_half_floats_are_read() {
    // [[1, 2, 3], [4, 5, 6]] kept column by column.
    assert_eq!(to_c_order(vec![1.0, 4.0, 2.0, 5.0, 3.0, 6.0], &[2, 3]), vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
    assert_eq!(half(0x3c00), 1.0);
    assert_eq!(half(0xc000), -2.0);
}

#[test]
fn broken_and_cut_files_are_refused_never_a_crash() {
    survives("walk.npy", JOINTS);
    survives("walk.npz", AMASS);
    survives("x.npy", FEATURES);
}

/// Which way a bone points in frame `f` of a motion, joint to joint.
fn bone(m: &crate::motion::Motion, f: usize, from: &str, to: &str) -> Vec3 {
    let n = m.skeleton.joints.len();
    let mut world = vec![(Vec3::ZERO, Quat::IDENTITY); n];
    for j in 0..n {
        let q = Quat::from_array(m.frames[f].rotations[j]);
        world[j] = match m.skeleton.parents[j] {
            p if p >= 0 => (world[p as usize].0 + world[p as usize].1 * Vec3::from(m.skeleton.offsets[j]), world[p as usize].1 * q),
            _ => (Vec3::from(m.frames[f].translation), q),
        };
    }
    (world[m.joint(to).unwrap()].0 - world[m.joint(from).unwrap()].0).normalize()
}

/// The same walk (tools/motion_samples.py) in AMASS's archive, a Unity Generic clip with its
/// bones turned at rest, and AIST++'s pickle moves the same; a Unity humanoid clip of it, made
/// by this reader's own reading of the muscles, near it.
#[test]
fn the_same_walk_in_every_format_moves_the_same() {
    let (truth, _) = read("aist.pkl", include_bytes!("data/aist-p2.pkl")).unwrap();
    let (amass, _) = read("walk.npz", AMASS).unwrap();
    let (generic, _) = read("walk.anim", include_bytes!("data/generic.anim")).unwrap();
    let (humanoid, _) = read("walk.anim", include_bytes!("data/humanoid.anim")).unwrap();
    let bones = [("L_Hip", "L_Knee"), ("R_Hip", "R_Knee"), ("L_Knee", "L_Ankle"), ("R_Knee", "R_Ankle"), ("L_Shoulder", "L_Elbow"), ("R_Shoulder", "R_Elbow"), ("L_Elbow", "L_Wrist"), ("Pelvis", "Spine1")];
    for (what, m, most) in [("AMASS", &amass, 3.0), ("Unity Generic", &generic, 6.0), ("Unity humanoid", &humanoid, 12.0)] {
        for f in 0..6 {
            for (a, b) in bones {
                let (x, y) = (bone(m, f, a, b), bone(&truth, f, a, b));
                let off = x.angle_between(y).to_degrees();
                assert!(off < most, "{what}, frame {f}, {a}-{b}: {off:.1} degrees off ({x} against {y})");
            }
        }
    }
}
