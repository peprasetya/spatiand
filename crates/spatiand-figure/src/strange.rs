//! Files from anyone: small ones that claim much, stand on their heads or are not what they say.
//! Each is refused in words, or read; none ends the program, keeps it for minutes or takes the
//! machine's memory. (Tests alone.)

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::clear::Clear;
use crate::figure::{parse, parse_any, Figure};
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
