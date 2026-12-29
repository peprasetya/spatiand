//! A build that is pointed at an FFmpeg links that one, whatever else the machine has.
//!
//! `rusty_ffmpeg` makes the bindings from the headers of the FFmpeg that `FFMPEG_PKG_CONFIG_PATH`
//! (or `FFMPEG_LIBS_DIR`) names, and gives the linker its folder. But the linker takes the first
//! `libavcodec` in all the folders it is given, and another crate's build script may have given it
//! the system's before: the room built on deepmagpie, which has Ubuntu's FFmpeg 8 for development,
//! had 9.1's bindings and ran on 8, as libseat-sys, libudev-sys and smithay had named
//! /usr/lib/x86_64-linux-gnu first (2026-12-22).
//!
//! Cargo gives the linker the folders inside a build script's own `OUT_DIR` before every other one
//! (since 1.88, rust-lang/cargo#15221; this workspace asks for 1.89). So the libraries of the
//! FFmpeg named are linked into one here: FFmpeg's seven and no other file beside them, so nothing
//! else a program links is found anywhere but where it was.
//!
//! It says where FFmpeg is to the linker, not to the program: that still needs `LD_LIBRARY_PATH`
//! or an rpath to start. Only what `cargo run` and `cargo test` start is told by cargo itself,
//! which puts such a folder on the loader's path.
//!
//! And one that Spatiand built (third_party/ffmpeg) is linked only if it has this tree's patches
//! (`src/stamp.rs`): each of them puts right something that ends a program or keeps it from
//! working, and what is built here counts on them. And only if it loads the BoringSSL this tree's
//! programs load.
//!
//! With neither variable set there is nothing to do: the system's FFmpeg, headers and libraries.

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

#[path = "src/stamp.rs"]
mod stamp;

/// What `rusty_ffmpeg` has the linker look for.
const LIBRARIES: [&str; 7] = ["avcodec", "avdevice", "avfilter", "avformat", "avutil", "swresample", "swscale"];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/stamp.rs");
    // Set where what is linked is Spatiand's own, with its patches: `PATCHED` in src/lib.rs.
    println!("cargo:rustc-check-cfg=cfg(spatiand_ffmpeg_patched)");
    let Some(named) = named() else { return };
    has_the_patches(&named);
    let ours = PathBuf::from(env::var_os("OUT_DIR").expect("cargo gives one")).join("ffmpeg");
    let _ = fs::remove_dir_all(&ours);
    fs::create_dir_all(&ours).expect("a folder of our own");
    let there = fs::read_dir(&named).unwrap_or_else(|e| panic!("the FFmpeg this build is pointed at, {}: {e}", named.display()));
    let there: Vec<PathBuf> = there.flatten().map(|file| file.path()).collect();
    for library in LIBRARIES {
        // libavcodec.so and the names it is loaded by (.so.63, .so.63.24.100), .63.dylib, .a.
        let start = format!("lib{library}.");
        let mut files = there.iter().filter(|f| f.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&start))).peekable();
        // Else the linker would go on to the system's.
        assert!(files.peek().is_some(), "no lib{library} in {}, the FFmpeg this build is pointed at", named.display());
        for file in files {
            symlink(file, ours.join(file.file_name().expect("it was read from its folder"))).expect("a link to it");
            // Built again in its place, it may go by another name.
            println!("cargo:rerun-if-changed={}", file.display());
        }
    }
    println!("cargo:rustc-link-search=native={}", ours.display());
}

/// Stops the build at an FFmpeg of Spatiand's in `folder` that has other patches than this tree's, or
/// another BoringSSL.
fn has_the_patches(folder: &Path) {
    let beside = folder.join("../.version");
    // Only where there is one: cargo runs this again at every build for a file that is not there.
    if beside.exists() {
        println!("cargo:rerun-if-changed={}", beside.display());
    }
    let ffmpeg = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../third_party/ffmpeg");
    println!("cargo:rerun-if-changed={}", ffmpeg.join("build.sh").display());
    println!("cargo:rerun-if-changed={}", ffmpeg.join("patches/ffmpeg").display());
    // The script that puts them in the stamp says what they are.
    let said = Command::new("sh").arg(ffmpeg.join("build.sh")).arg("patches").output().expect("sh, for third_party/ffmpeg/build.sh patches");
    let patches = String::from_utf8_lossy(&said.stdout).trim().to_string();
    assert!(said.status.success() && !patches.is_empty(), "third_party/ffmpeg/build.sh patches: {}", String::from_utf8_lossy(&said.stderr));
    let boringssl = ffmpeg.join("../boringssl/rust/COMMIT");
    println!("cargo:rerun-if-changed={}", boringssl.display());
    let boringssl = fs::read_to_string(&boringssl).expect("which BoringSSL this tree is on");
    let stamp = fs::read_to_string(&beside).ok();
    if let Err(why) = stamp::fits(folder, stamp.as_deref(), &patches, boringssl.split_whitespace().next().unwrap_or("?")) {
        panic!("{why}");
    }
    // One of Spatiand's that came through that has them; one that is not Spatiand's has no stamp, and none.
    if stamp.is_some_and(|stamp| stamp.trim().starts_with("ffmpeg ")) {
        println!("cargo:rustc-cfg=spatiand_ffmpeg_patched");
    }
}

/// The folder of the libraries of the FFmpeg this build is pointed at, found as `rusty_ffmpeg`
/// finds it.
fn named() -> Option<PathBuf> {
    println!("cargo:rerun-if-env-changed=FFMPEG_PKG_CONFIG_PATH");
    println!("cargo:rerun-if-env-changed=FFMPEG_LIBS_DIR");
    if let Some(described) = env::var_os("FFMPEG_PKG_CONFIG_PATH") {
        env::set_var("PKG_CONFIG_PATH", &described);
        let folder = pkg_config::get_variable("libavcodec", "libdir");
        return Some(folder.unwrap_or_else(|e| panic!("FFMPEG_PKG_CONFIG_PATH is {described:?}: {e}")).into());
    }
    env::var_os("FFMPEG_LIBS_DIR").map(PathBuf::from)
}
