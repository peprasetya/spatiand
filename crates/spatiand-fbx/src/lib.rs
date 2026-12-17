//! FBX files, Autodesk's closed format, read by ufbx (`third_party/ufbx`, MIT, by Samuli Raivio),
//! compiled into the program on every platform (the owner, 2026-12-17: "Just apply them all"):
//! binary and text FBX of every version ufbx reads (from 3000 to 7700), Mixamo's, Blender's,
//! Maya's and 3ds Max's. What is taken from a file is its nodes as they stand at rest, which of
//! them its animations turn and move, and every node's own place, turn and size at any moment of
//! an animation -- the rest (meshes, pictures, files it names) is not even loaded.
//!
//! The scene is brought to metres and +Y up by ufbx, the conversion kept in its root node. ufbx is
//! written to read anyone's files: bounded, fuzzed; what reading one may take in memory is bounded
//! here too ([`MOST_MEMORY`]).

use std::ffi::{c_char, c_int, c_void};

/// The most memory ufbx may take to read one file (each of its two allocators).
pub const MOST_MEMORY: usize = 512 << 20;

#[repr(C)]
struct RawNode {
    name: *const c_char,
    name_len: usize,
    parent: i64,
    t: [f64; 3],
    r: [f64; 4],
    s: [f64; 3],
    turned: i32,
    moved: i32,
    bound: i32,
    bt: [f64; 3],
    br: [f64; 4],
    bs: [f64; 3],
}

extern "C" {
    fn spatiand_fbx_load(data: *const c_void, size: usize, memory: usize, error: *mut c_char, error_size: usize) -> *mut c_void;
    fn spatiand_fbx_free(scene: *mut c_void);
    fn spatiand_fbx_node_count(scene: *const c_void) -> usize;
    fn spatiand_fbx_stack_count(scene: *const c_void) -> usize;
    fn spatiand_fbx_stack(scene: *const c_void, k: usize, name: *mut *const c_char, name_len: *mut usize, begin: *mut f64, end: *mut f64) -> c_int;
    fn spatiand_fbx_fps(scene: *const c_void) -> f64;
    fn spatiand_fbx_node(scene: *const c_void, i: usize, stack: usize, out: *mut RawNode) -> c_int;
    fn spatiand_fbx_evaluate(scene: *const c_void, stack: usize, time: f64, out: *mut f64, count: usize) -> c_int;
}

/// A node of the scene at rest.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub name: String,
    /// Its parent, before it or after it in the list (FBX does not order them).
    pub parent: Option<usize>,
    /// Its own place, turn (x, y, z, w) and size, from its parent.
    pub t: [f64; 3],
    pub r: [f64; 4],
    pub s: [f64; 3],
    /// Whether the animation asked about turns it, and moves it.
    pub turned: bool,
    pub moved: bool,
    /// Its place, turn and size from its parent in the pose its skin was bound in (the file's
    /// bind pose), when it has one: a skeleton's true rest. A file's own rest (`t`, `r`, `s`) is
    /// often a moment of its animation instead.
    pub bound: Option<([f64; 3], [f64; 4], [f64; 3])>,
}

/// An animation (FBX's "take", its animation stack): its name, its start and end in seconds.
#[derive(Clone, Debug, PartialEq)]
pub struct Take {
    pub name: String,
    pub begin: f64,
    pub end: f64,
}

/// An FBX file read.
pub struct Scene {
    raw: *mut c_void,
}

// ufbx's scene is plain memory of its own, read-only once loaded.
unsafe impl Send for Scene {}

fn text(p: *const c_char, len: usize) -> String {
    if p.is_null() || len == 0 {
        return String::new();
    }
    // SAFETY: ufbx's strings are `len` bytes at `p`, alive as long as the scene.
    String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p as *const u8, len) }).into_owned()
}

impl Scene {
    /// An FBX file's bytes read, or why not.
    pub fn read(bytes: &[u8]) -> Result<Scene, String> {
        let mut error = vec![0u8; 512];
        // SAFETY: the bytes are read during the call only; the error is written into its room.
        let raw = unsafe { spatiand_fbx_load(bytes.as_ptr() as *const c_void, bytes.len(), MOST_MEMORY, error.as_mut_ptr() as *mut c_char, error.len()) };
        if raw.is_null() {
            let end = error.iter().position(|b| *b == 0).unwrap_or(error.len());
            let why = String::from_utf8_lossy(&error[..end]).lines().next().unwrap_or_default().to_string();
            return Err(format!("it is not an FBX file that can be read ({})", if why.is_empty() { "no reason given" } else { &why }));
        }
        Ok(Scene { raw })
    }

    /// Its animations.
    pub fn takes(&self) -> Vec<Take> {
        // SAFETY: `raw` is a loaded scene; each index is below its count.
        let n = unsafe { spatiand_fbx_stack_count(self.raw) };
        (0..n)
            .filter_map(|k| {
                let (mut name, mut len, mut begin, mut end) = (std::ptr::null(), 0usize, 0.0f64, 0.0f64);
                let ok = unsafe { spatiand_fbx_stack(self.raw, k, &mut name, &mut len, &mut begin, &mut end) };
                (ok != 0).then(|| Take { name: text(name, len), begin, end })
            })
            .collect()
    }

    /// The frames a second its file says it is at (0 when it does not say).
    pub fn fps(&self) -> f64 {
        // SAFETY: `raw` is a loaded scene.
        unsafe { spatiand_fbx_fps(self.raw) }
    }

    /// Its nodes at rest, and what animation `take` does to each.
    pub fn nodes(&self, take: usize) -> Vec<Node> {
        // SAFETY: `raw` is a loaded scene; each index is below its count.
        let n = unsafe { spatiand_fbx_node_count(self.raw) };
        (0..n)
            .filter_map(|i| {
                let mut raw = RawNode { name: std::ptr::null(), name_len: 0, parent: -1, t: [0.0; 3], r: [0.0, 0.0, 0.0, 1.0], s: [1.0; 3], turned: 0, moved: 0, bound: 0, bt: [0.0; 3], br: [0.0, 0.0, 0.0, 1.0], bs: [1.0; 3] };
                let ok = unsafe { spatiand_fbx_node(self.raw, i, take, &mut raw) };
                (ok != 0).then(|| Node {
                    name: text(raw.name, raw.name_len),
                    parent: usize::try_from(raw.parent).ok().filter(|p| *p < n),
                    t: raw.t,
                    r: raw.r,
                    s: raw.s,
                    turned: raw.turned != 0,
                    moved: raw.moved != 0,
                    bound: (raw.bound != 0).then_some((raw.bt, raw.br, raw.bs)),
                })
            })
            .collect()
    }

    /// Every node's own place, turn and size at `time` seconds of animation `take`: ten numbers a
    /// node (place x y z, turn x y z w, size x y z), in the order of [`Scene::nodes`].
    pub fn at(&self, take: usize, time: f64, out: &mut Vec<f64>) -> bool {
        // SAFETY: `raw` is a loaded scene; `out` has room for ten numbers a node.
        let n = unsafe { spatiand_fbx_node_count(self.raw) };
        out.clear();
        out.resize(n * 10, 0.0);
        unsafe { spatiand_fbx_evaluate(self.raw, take, time, out.as_mut_ptr(), n) != 0 }
    }
}

impl Drop for Scene {
    fn drop(&mut self) {
        // SAFETY: `raw` was loaded by ufbx and is freed once.
        unsafe { spatiand_fbx_free(self.raw) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Anyone's bytes, whole or cut short anywhere, are refused or read; never a crash.
    #[test]
    fn broken_files_are_refused() {
        for bytes in [&b""[..], b"Kaydara FBX Binary  \0", b"; FBX 7.4.0 project file\nFBXHeaderExtension: {", &[0xffu8; 300][..]] {
            let _ = Scene::read(bytes);
        }
        let mut b = b"Kaydara FBX Binary  \0\x1a\0".to_vec();
        b.extend(7400u32.to_le_bytes());
        b.extend([0xffu8; 64]);
        assert!(Scene::read(&b).is_err());
    }
}
