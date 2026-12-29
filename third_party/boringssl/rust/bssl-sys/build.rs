//! Spatiand's: BoringSSL's own build script links its two archives into each program, this one links
//! the one shared file every program and FFmpeg carry, `libspatiand_boringssl` (third_party/boringssl),
//! and makes the bindings from the headers beside it. Every C name in that file has the prefix
//! `spatiand_`, which BoringSSL's own headers give it (BORINGSSL_PREFIX), so that it meets no OpenSSL
//! and no other BoringSSL in a process; bindgen reads the prefix from the same headers.
//!
//! Which one: the folder `SPATIAND_BORINGSSL_OUT` names; else the one FFmpeg was built with, where
//! the build is pointed at an FFmpeg of Spatiand's (`FFMPEG_PKG_CONFIG_PATH`, `FFMPEG_LIBS_DIR`), so
//! that a program has one and not two; else this tree's own, FFmpeg's (third_party/ffmpeg/out/<platform>)
//! before one built alone (third_party/boringssl/out/<platform>).

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::{env, fs};

const PREFIX: &str = "spatiand";

/// What `third_party/boringssl/build.sh` calls the system that is built for.
fn platform() -> &'static str {
    match env::var("CARGO_CFG_TARGET_OS").unwrap().as_str() {
        "macos" => "mac",
        "android" => "android",
        _ => "linux",
    }
}

/// What that script made: include/, lib/ and .version.
fn ours() -> PathBuf {
    for name in ["SPATIAND_BORINGSSL_OUT", "FFMPEG_PKG_CONFIG_PATH", "FFMPEG_LIBS_DIR"] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    if let Some(named) = env::var_os("SPATIAND_BORINGSSL_OUT") {
        return named.into();
    }
    // <FFmpeg>/lib/pkgconfig, and <FFmpeg>/lib.
    let described = env::var_os("FFMPEG_PKG_CONFIG_PATH").unwrap_or_default();
    let described = env::split_paths(&described).map(|folder| folder.join("../../boringssl"));
    let beside = env::var_os("FFMPEG_LIBS_DIR").map(|folder| Path::new(&folder).join("../boringssl"));
    let here = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let ffmpeg = here.join("../../../ffmpeg/out").join(platform()).join("boringssl");
    let alone = here.join("../../out").join(platform());
    described.chain(beside).chain([ffmpeg]).find(|folder| folder.join(".version").is_file()).unwrap_or(alone)
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=wrapper.h");
    println!("cargo:rerun-if-changed=../COMMIT");
    let ours = ours();
    let headers = ours.join("include");
    let stamp = ours.join(".version");
    println!("cargo:rerun-if-changed={}", stamp.display());
    let said = fs::read_to_string(&stamp).unwrap_or_default();
    // These crates are of one commit with the library, whose C changes under them without a word.
    let commit = fs::read_to_string("../COMMIT").expect("which BoringSSL these crates are of");
    let commit = commit.split_whitespace().next().expect("a commit in COMMIT");
    let platform = platform();
    let wanted = format!("boringssl {commit} prefix {PREFIX} {platform}");
    assert!(
        said.trim() == wanted || said.starts_with(&format!("{wanted} ")),
        "the BoringSSL in {} is {:?}, and this tree's Rust crates of it want {wanted:?}: build it, with FFmpeg \
         (third_party/ffmpeg/build.sh {platform}) or alone (third_party/boringssl/build.sh {platform})",
        ours.display(),
        said.trim()
    );
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());

    // clang is told the target by bindgen itself, but not which Android: its headers want to be told.
    let target = env::var("TARGET").unwrap();
    let android = target.ends_with("-android").then(|| format!("--target={target}{}", env::var("CARGO_NDK_PLATFORM").unwrap_or("34".into())));

    // As BoringSSL's rust/bssl-sys/CMakeLists.txt asks for them.
    bindgen::Builder::default()
        .header("wrapper.h")
        .clang_args(["-I".to_string() + headers.to_str().unwrap(), format!("-DBORINGSSL_PREFIX={PREFIX}")])
        .clang_args(android)
        .derive_default(false)
        .enable_function_attribute_detection()
        .use_core()
        .default_macro_constant_type(bindgen::MacroTypeVariation::Signed)
        .rustified_enum("point_conversion_form_t")
        .allowlist_file(r".*[[:punct:]]include[[:punct:]]openssl[[:punct:]].*\.h")
        // A va_list in a binding is not the same thing on every platform (Chromium leaves them out too).
        .blocklist_function("BIO_vsnprintf")
        .blocklist_function("OPENSSL_vasprintf")
        .wrap_static_fns(true)
        .wrap_static_fns_path(out.join("inline.c"))
        .generate()
        .expect("BoringSSL's headers")
        .write_to_file(out.join("bindgen.rs"))
        .unwrap();
    cc::Build::new()
        .file(out.join("inline.c"))
        .include(&headers)
        .include(env::var_os("CARGO_MANIFEST_DIR").unwrap())
        .define("BORINGSSL_PREFIX", PREFIX)
        .warnings(false)
        .compile("spatiand_boringssl_inline");

    // Linked from a folder of this crate's own, with links to the file: such a folder cargo puts on the
    // loader's path for what `cargo test` and `cargo run` start (crates/spatiand-ffmpeg does the same).
    // A program started any other way finds it as it finds FFmpeg.
    let folder = out.join("lib");
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    for file in fs::read_dir(ours.join("lib")).expect("its lib folder").flatten() {
        symlink(fs::canonicalize(file.path()).unwrap(), folder.join(file.file_name())).unwrap();
    }
    println!("cargo:rustc-link-search=native={}", folder.display());
    println!("cargo:rustc-link-lib=dylib=spatiand_boringssl");
}
