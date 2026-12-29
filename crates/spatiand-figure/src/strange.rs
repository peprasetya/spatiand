//! Files from anyone: small ones that claim much, stand on their heads or are not what they say.
//! Each is refused in words, or read; none ends the program, keeps it for minutes or takes the
//! machine's memory. (Tests alone.)

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::clear::Clear;
use crate::figure::{parse, parse_any, Figure, Moves};
use crate::motions::glb;

/// The neutral figure's file, its description changed.
fn neutral(change: impl FnOnce(&mut Value)) -> Vec<u8> {
    let whole = crate::neutral::glb();
    let (json, bin) = crate::figure::chunks(&whole).unwrap();
    let mut root: Value = serde_json::from_slice(json).unwrap();
    change(&mut root);
    glb(&serde_json::to_vec(&root).unwrap(), bin)
}

fn file(root: Value, bin: &[u8]) -> Vec<u8> {
    glb(&serde_json::to_vec(&root).unwrap(), bin)
}

/// What `f` gives, if it is done within `most`: else the test fails rather than waits.
fn within<T: Send + 'static>(most: Duration, what: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    let since = Instant::now();
    std::thread::spawn(move || tx.send(f()));
    rx.recv_timeout(most).unwrap_or_else(|e| panic!("{what}: {e} after {:.1} s", since.elapsed().as_secs_f32()))
}

/// The bones of a figure that hold its surface, all its corners hung from the one `joint`.
fn hung_from(figure: &mut Vec<u8>, joint: u16) {
    let (json, _) = crate::figure::chunks(figure).unwrap();
    let from = 28 + json.len();
    let root: Value = serde_json::from_slice(json).unwrap();
    let view = &root["bufferViews"][2];
    let (at, long) = (from + view["byteOffset"].as_u64().unwrap() as usize, view["byteLength"].as_u64().unwrap() as usize);
    for four in figure[at..at + long].chunks_exact_mut(8) {
        four[..2].copy_from_slice(&joint.to_le_bytes());
    }
}

/// A joint that is its own parent, and three in a ring: which part of the body it is on was asked
/// of it for ever, and the room had no assistant, nor SpatiLoupe its picture.
#[test]
fn a_joint_above_itself_does_not_keep_a_figure_waiting() {
    let bones = 22;
    for ring in [vec![0], vec![1, 2, 0]] {
        let mut bytes = neutral(|root| {
            let first = root["nodes"].as_array().unwrap().len();
            for next in &ring {
                root["nodes"].as_array_mut().unwrap().push(json!({"children": [first + next]}));
                let joints = root["skins"][0]["joints"].as_array_mut().unwrap();
                joints.push(json!(first + joints.len() - bones));
            }
        });
        hung_from(&mut bytes, bones as u16);
        let empty = within(Duration::from_secs(20), "a ring", move || Clear::of(&parse(&bytes).unwrap()).is_empty());
        assert!(empty, "nothing of its head is known, to be kept out of");
    }
}

/// A skeleton of four thousand bones in a row, and a hundred thousand groups of options.
#[test]
fn a_long_skeleton_and_many_options_are_read_at_once() {
    let mut nodes: Vec<Value> = vec![json!({"translation": [0, 1, 0], "children": [1]})];
    let long = 4000;
    for k in 1..=long {
        nodes.push(json!({"translation": [0, 0.0002, 0], "children": [k + 1]}));
    }
    nodes.push(json!({"translation": [0, 0.1, 0]}));
    for side in [1.0, -1.0] {
        for (top, at, on) in [(0, [0.1, -0.1, 0.0], [0.0, -0.45, 0.0]), (long, [0.2, 0.0, 0.0], [0.4, 0.0, 0.0])] {
            let first = nodes.len();
            nodes[top]["children"].as_array_mut().unwrap().push(json!(first));
            nodes.push(json!({"translation": [at[0] * side, at[1], 0], "children": [first + 1]}));
            nodes.push(json!({"translation": [on[0] * side, on[1], 0], "children": [first + 2]}));
            nodes.push(json!({"translation": [on[0] * side, on[1], 0]}));
        }
    }
    let joints: Vec<usize> = (0..nodes.len()).collect();
    let root = json!({"nodes": nodes, "skins": [{"joints": joints}]});
    let read = |bytes: Vec<u8>| within(Duration::from_secs(60), "a long skeleton", move || parse_any(&bytes).unwrap());
    let f: Figure = read(file(root, &[]));
    assert_eq!((f.skeleton.bodies.len(), f.skeleton.bodies[0].spine.len()), (1, long));
    let nodes: Vec<Value> = (0..100_000).map(|k| json!({"name": format!("g{k}=o")})).collect();
    assert_eq!(read(file(json!({"nodes": nodes}), &[])).groups.len(), 100_000);
}

/// Few letters that make many parts: a mesh's pieces times the places it stands in, none of them
/// with a corner; a skin of many joints under many parts; and a count with no data at all. (With a
/// corner each: `figure::tests::every_list_read_counts_for_what_keeping_it_takes`.)
#[test]
fn what_few_letters_multiply_into_is_not_made() {
    let many = 5000;
    let bin = [0u8; 36];
    let figure = |count: usize, pieces: usize, piece: Value| {
        let view = json!({"buffer": 0, "byteLength": 36});
        let four = json!({"bufferView": 0, "componentType": 5121, "count": count, "type": "VEC4"});
        file(
            json!({
                "nodes": vec![json!({"mesh": 0, "skin": 0}); many], "skins": [{"joints": vec![0; 100_000]}],
                "meshes": [{"primitives": vec![piece; pieces]}], "bufferViews": [view],
                "accessors": [{"bufferView": 0, "componentType": 5126, "count": count, "type": "VEC3"}, four]
            }),
            &bin,
        )
    };
    let read = |what: &str, bytes: Vec<u8>| within(Duration::from_secs(60), what, move || parse(&bytes).map(|f| f.parts.len()));
    let plain = json!({"attributes": {"POSITION": 0}});
    assert_eq!(read("no corners", figure(0, 100, plain.clone())), Err("the figure has nothing to draw".into()));
    assert!(read("no corners, many times", figure(0, many, plain)).unwrap_err().contains("more than a figure is read to"));
    let hung = json!({"attributes": {"POSITION": 0, "JOINTS_0": 1, "WEIGHTS_0": 1}});
    assert_eq!(read("joints", figure(3, 1, hung)), Ok(many));
    // Twenty million corners in 268 bytes: said, and not there.
    let said = json!({"nodes": [{"mesh": 0}], "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}], "accessors": [{"componentType": 5126, "count": 20_000_000, "type": "VEC3"}]});
    assert_eq!(read("no data", file(said, &[])), Err("the figure has nothing to draw".into()));
}

/// Numbers of a kind glTF does not have, and a skin whose joints are not the file's nodes: both
/// ended the thread that read the figure.
#[test]
fn a_kind_of_number_or_a_joint_that_is_not_there_is_no_end() {
    for kind in [0, 5124, 5127, 1u64 << 40] {
        let bytes = neutral(|root| root["accessors"][0]["componentType"] = json!(kind));
        assert!(parse(&bytes).is_err_and(|e| e.contains("a kind that is not glTF's")), "{kind}");
    }
    for joint in [23u64, 1000, u64::MAX] {
        let mut bytes = neutral(|root| root["skins"][0]["joints"].as_array_mut().unwrap().push(json!(joint)));
        hung_from(&mut bytes, 22);
        let f = parse(&bytes).unwrap();
        assert!(Clear::of(&f).is_empty());
        let world = f.skeleton.world(&f.skeleton.rest());
        assert_eq!(f.skeleton.joint_matrices(0, &world).len(), 23);
    }
}

/// An hour's animation, said by its two keys, of a hundred thousand nodes, or of three hundred
/// thousand tracks on twenty of them.
#[test]
fn an_hour_of_many_nodes_or_tracks_is_refused_at_once() {
    let mut bin = Vec::new();
    for v in [0.0f32, 3600.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.6, 0.8] {
        bin.extend(v.to_le_bytes());
    }
    let moving = |nodes: usize, tracks: usize, end: f32| {
        let mut bin = bin.clone();
        bin[4..8].copy_from_slice(&end.to_le_bytes());
        let channels: Vec<Value> = (0..tracks).map(|k| json!({"sampler": 0, "target": {"node": k % 20, "path": "rotation"}})).collect();
        file(
            json!({
                "nodes": vec![json!({}); nodes], "animations": [{"channels": channels, "samplers": [{"input": 0, "output": 1}]}],
                "bufferViews": [{"buffer": 0, "byteLength": 8}, {"buffer": 0, "byteOffset": 8, "byteLength": 32}],
                "accessors": [{"bufferView": 0, "componentType": 5126, "count": 2, "type": "SCALAR"}, {"bufferView": 1, "componentType": 5126, "count": 2, "type": "VEC4"}]
            }),
            &bin,
        )
    };
    for (nodes, tracks) in [(100_000, 1), (20, 300_000)] {
        let bytes = moving(nodes, tracks, 3600.0);
        let why = within(Duration::from_secs(60), "an hour", move || crate::motions::gltf_motion(&bytes, 0).map(|_| ()).unwrap_err());
        assert!(why.contains("longer, for its skeleton, than is read"), "{why}");
    }
    // Two seconds of twenty nodes are sampled (and are no person's).
    assert!(crate::motions::gltf_motion(&moving(20, 20, 2.0), 0).is_err_and(|e| !e.contains("longer")));
}

/// The numbers of a view of the neutral figure's, changed.
fn numbers(figure: &mut [u8], accessor: usize, change: impl Fn(usize, &mut f32)) {
    let (json, _) = crate::figure::chunks(figure).unwrap();
    let from = 28 + json.len();
    let root: Value = serde_json::from_slice(json).unwrap();
    let view = &root["bufferViews"][accessor];
    let (at, long) = (from + view["byteOffset"].as_u64().unwrap() as usize, view["byteLength"].as_u64().unwrap() as usize);
    for (k, four) in figure[at..at + long].chunks_exact_mut(4).enumerate() {
        let mut v = f32::from_le_bytes(four.try_into().unwrap());
        change(k, &mut v);
        four.copy_from_slice(&v.to_le_bytes());
    }
}

/// Everything a figure is drawn by, at rest and with its arm's pose changed, is a number.
fn all_numbers(f: &Figure) {
    assert!(f.low.is_finite() && f.high.is_finite());
    let s = &f.skeleton;
    let mut local = s.rest();
    for place in &mut local {
        place.r = glam::Quat::from_rotation_z(0.3) * place.r;
    }
    Clear::of(f).apply(s, &mut local);
    let world = s.world(&local);
    assert!(world.iter().all(|m| m.is_finite()) && s.joint_matrices(0, &world).iter().all(|m| m.is_finite()));
    for p in &f.parts {
        let there = |v: &[[f32; 3]]| v.len() == p.positions.len() && v.iter().flatten().all(|v| v.is_finite());
        assert!(there(&p.positions) && there(&p.normals) && p.targets.iter().all(|t| there(t)) && p.uvs.len() == p.positions.len());
        assert!(p.indices.iter().all(|i| (*i as usize) < p.positions.len()));
        if let Some((a, b)) = s.place(&p.moves, &world, &[(0, 1.0)]) {
            assert!(there(&a) && there(&b));
        }
        if let Moves::Skin { local, .. } = &p.moves {
            assert!(there(&local.positions) && there(&local.normals));
        }
    }
}

/// What is no number in a figure's file: the rest of it is drawn, none of it nowhere, and a
/// triangle to a corner that is nowhere, or that the part has not, is left out.
#[test]
fn what_is_no_number_in_a_figure_is_left_out_of_it() {
    let whole = crate::neutral::figure();
    let read = |bytes: Vec<u8>| {
        let f = parse(&bytes).unwrap();
        all_numbers(&f);
        f
    };
    // A turn of no length (some exporters write it) is no turn; all under the node was nowhere.
    for (key, value) in [("rotation", json!([0, 0, 0, 0])), ("translation", json!([1e39, 0, 0])), ("scale", json!([1, 1e300, 1])), ("matrix", json!([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0.95, 0, 1]))] {
        let f = read(neutral(|root| root["nodes"][0][key] = value.clone()));
        assert!(f.skeleton.nodes[0].rest.r == glam::Quat::IDENTITY, "{key}");
        if key == "rotation" {
            assert_eq!((f.low, f.high, f.parts[0].indices.len()), (whole.low, whole.high, whole.parts[0].indices.len()));
        }
    }
    // Corners that are nowhere, normals, weights and the binding of a joint.
    for bad in [f32::NAN, f32::INFINITY, -1e38] {
        let mut bytes = crate::neutral::glb();
        numbers(&mut bytes, 0, |k, v| if k % 3000 == 7 { *v = bad });
        let f = read(bytes);
        assert!(f.parts[0].indices.len() < whole.parts[0].indices.len() && f.parts[0].indices.len() > whole.parts[0].indices.len() * 9 / 10);
        assert!((f.high - whole.high).length() < 1e-3, "its size is its own: {}", f.high);
        for list in [1, 3, 5] {
            let mut bytes = crate::neutral::glb();
            numbers(&mut bytes, list, |k, v| if k % 170 == 0 { *v = bad });
            read(bytes);
        }
        let mut bytes = crate::neutral::glb();
        numbers(&mut bytes, 0, |_, v| *v = bad);
        assert_eq!(parse(&bytes).map(|_| ()), Err("the figure has nothing to draw".into()));
    }
    // A triangle to a corner past the last.
    let mut bytes = crate::neutral::glb();
    numbers(&mut bytes, 4, |k, v| if k < 2 { *v = f32::from_bits(4_000_000_000) });
    assert_eq!(read(bytes).parts[0].indices.len(), whole.parts[0].indices.len() - 3);
    // One size upon another, until they are none.
    let huge = neutral(|root| root["nodes"].as_array_mut().unwrap().iter_mut().for_each(|n| n["scale"] = json!([1e9, 1e9, 1e9])));
    assert!(parse(&huge).is_err_and(|e| e.contains("no numbers")));
}
