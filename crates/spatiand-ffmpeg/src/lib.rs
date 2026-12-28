//! FFmpeg, as every crate here that decodes or encodes reaches it: its C functions ([`ffi`]), and
//! [`usable`], which is asked before the first of them.
//!
//! A program is compiled for the FFmpeg whose headers its bindings were made from, and runs on
//! the one it was linked to and the loader found. Nothing in C says when the two are not one
//! version: structures are read by the wrong layout and codecs asked for by the wrong number. The
//! room asked for HEVC so and was given another decoder ("hnm4video ... Extradata missing"), and
//! a remote window stayed empty (2026-12-22; `build.rs` says how it came to be linked so). Now an
//! FFmpeg of another major version is not used at all, and it is said why.

use std::ffi::{c_uint, c_void, CStr};
use std::sync::OnceLock;

pub use rsmpeg::ffi;

/// Asked by `build.rs`, which has it from the same file; here for its tests.
#[cfg(test)]
mod stamp;

/// Whether the FFmpeg this was built for is Spatiand's own, and so has its patches
/// (third_party/ffmpeg/patches; `build.rs` lets no other of Spatiand's through). One that is not --
/// the system's, Homebrew's -- is FFmpeg as it was released, and what a patch puts right is gone
/// round where it can be: see who asks.
pub const PATCHED: bool = cfg!(spatiand_ffmpeg_patched);

/// Which FFmpeg this program runs, in words, when it is the one it was compiled for; else why
/// FFmpeg must not be used. Asked wherever a decoder or an encoder is made or a file is opened,
/// which then fails with that answer. Found out and logged once in a program, however often it is
/// asked.
///
/// An answer of the second kind is a build gone wrong: linked to another FFmpeg than it was
/// pointed at, or FFmpeg built again in its place at a new version and the bindings kept
/// (`cargo clean -p rusty_ffmpeg` makes them again); or, where the libraries' names carry no
/// version (Android), a program put beside another's.
pub fn usable() -> Result<&'static str, String> {
    static ANSWER: OnceLock<Result<String, String>> = OnceLock::new();
    let answer = ANSWER.get_or_init(|| {
        let compiled_for = CStr::from_bytes_until_nul(ffi::FFMPEG_VERSION).unwrap_or(c"?").to_string_lossy();
        // SAFETY: a text of FFmpeg's own, there for good.
        let loaded = unsafe { CStr::from_ptr(ffi::av_version_info()) }.to_string_lossy();
        let answer = judged(&compiled_for, &loaded, &libraries());
        match &answer {
            Ok(which) => log::info!("{which}"),
            Err(why) => log::error!("{why}"),
        }
        answer
    });
    answer.as_deref().map_err(Clone::clone)
}

/// One of FFmpeg's libraries: its version in the headers the program was compiled with and in the
/// library it loaded, each as FFmpeg writes one (major, minor and micro in 16, 8 and 8 bits), and
/// the file it was loaded from.
struct Library {
    name: &'static str,
    compiled_for: u32,
    loaded: u32,
    file: String,
}

/// The two that everything here that uses FFmpeg is linked to. The rest are linked from the same
/// folder (`build.rs`).
fn libraries() -> [Library; 2] {
    let library = |name, [major, minor, micro]: [u32; 3], version: unsafe extern "C" fn() -> c_uint| Library {
        name,
        compiled_for: major << 16 | minor << 8 | micro,
        // SAFETY: it only answers with a number, whatever version it is of.
        loaded: unsafe { version() },
        file: file_of(version as *const c_void),
    };
    [
        library(
            "libavcodec",
            [ffi::LIBAVCODEC_VERSION_MAJOR, ffi::LIBAVCODEC_VERSION_MINOR, ffi::LIBAVCODEC_VERSION_MICRO],
            ffi::avcodec_version,
        ),
        library(
            "libavutil",
            [ffi::LIBAVUTIL_VERSION_MAJOR, ffi::LIBAVUTIL_VERSION_MINOR, ffi::LIBAVUTIL_VERSION_MICRO],
            ffi::avutil_version,
        ),
    ]
}

/// By the major versions alone: within one, FFmpeg keeps its structures and its numbers as they
/// were. `compiled_for` and `loaded` are the names of the two as a whole ("9.1", "8.0.1").
fn judged(compiled_for: &str, loaded: &str, libraries: &[Library]) -> Result<String, String> {
    let dotted = |v: u32| format!("{}.{}.{}", v >> 16, v >> 8 & 0xff, v & 0xff);
    let others: Vec<String> = libraries
        .iter()
        .filter(|l| l.loaded >> 16 != l.compiled_for >> 16)
        .map(|l| format!("{} {}, not {}, from {}", l.name, dotted(l.loaded), dotted(l.compiled_for), l.file))
        .collect();
    if others.is_empty() {
        let first = &libraries[0];
        return Ok(format!("FFmpeg {loaded} ({} {}), from {}", first.name, dotted(first.loaded), first.file));
    }
    Err(format!(
        "FFmpeg is not used: this program was compiled for FFmpeg {compiled_for} and has loaded {loaded} ({})",
        others.join("; ")
    ))
}

/// The file that the library with `function` in it was loaded from, as near as the loader says.
fn file_of(function: *const c_void) -> String {
    // SAFETY: `dladdr` writes into `found`, all pointers, and names the file by a text of the
    // loader's that is there as long as the library is.
    let name = unsafe {
        let mut found: libc::Dl_info = std::mem::zeroed();
        if libc::dladdr(function, &mut found) == 0 || found.dli_fname.is_null() {
            return "a file the loader does not name".into();
        }
        CStr::from_ptr(found.dli_fname).to_string_lossy().into_owned()
    };
    // Past the links it was loaded by, to the file itself, where the name is a path at all.
    std::fs::canonicalize(&name).map_or(name, |file| file.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library(name: &'static str, compiled_for: [u32; 3], loaded: [u32; 3]) -> Library {
        let version = |[major, minor, micro]: [u32; 3]| major << 16 | minor << 8 | micro;
        Library { name, compiled_for: version(compiled_for), loaded: version(loaded), file: format!("/lib/{name}.so") }
    }

    #[test]
    fn the_same_major_version_is_used_whatever_the_minor() {
        let same = [library("libavcodec", [63, 24, 100], [63, 24, 100]), library("libavutil", [61, 19, 100], [61, 19, 100])];
        assert_eq!(judged("9.1", "9.1", &same), Ok("FFmpeg 9.1 (libavcodec 63.24.100), from /lib/libavcodec.so".into()));
        let newer = [library("libavcodec", [63, 1, 102], [63, 24, 100]), library("libavutil", [61, 1, 102], [61, 19, 100])];
        assert!(judged("9.0.2", "9.1", &newer).is_ok());
        let older = [library("libavcodec", [63, 24, 100], [63, 1, 102]), library("libavutil", [61, 19, 100], [61, 1, 102])];
        assert!(judged("9.1", "9.0.2", &older).is_ok());
    }

    /// The room on deepmagpie, 2026-12-22.
    #[test]
    fn another_major_version_is_not_used_and_both_are_named_with_the_files() {
        let mixed = [library("libavcodec", [63, 24, 100], [62, 11, 100]), library("libavutil", [61, 19, 100], [60, 8, 100])];
        let said = "FFmpeg is not used: this program was compiled for FFmpeg 9.1 and has loaded 8.0.1-3ubuntu2 \
                    (libavcodec 62.11.100, not 63.24.100, from /lib/libavcodec.so; \
                    libavutil 60.8.100, not 61.19.100, from /lib/libavutil.so)";
        assert_eq!(judged("9.1", "8.0.1-3ubuntu2", &mixed), Err(said.into()));
    }

    #[test]
    fn one_library_of_another_major_version_is_enough_and_is_the_one_named() {
        let one = [library("libavcodec", [63, 24, 100], [63, 24, 100]), library("libavutil", [61, 19, 100], [62, 0, 100])];
        let why = judged("9.1", "10.0", &one).unwrap_err();
        assert!(why.contains("libavutil 62.0.100, not 61.19.100, from /lib/libavutil.so"), "{why}");
        assert!(!why.contains("libavcodec"), "{why}");
    }

    /// This very build is of one FFmpeg, headers and libraries, and the loader names its files.
    #[test]
    fn the_ffmpeg_loaded_is_the_one_compiled_for() {
        let which = usable().unwrap();
        assert!(which.contains(&format!("(libavcodec {}.", ffi::LIBAVCODEC_VERSION_MAJOR)), "{which}");
        for library in libraries() {
            let file = std::path::Path::new(&library.file);
            assert!(file.is_file() && library.file.contains(library.name), "{}: {}", library.name, library.file);
        }
    }
}
