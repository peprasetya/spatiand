//! ufbx (`third_party/ufbx`, MIT) compiled into the program with the platform's own C compiler --
//! the system's on Linux and the Mac, the NDK's for Android (cargo-ndk names it) -- with the small
//! face this crate reaches it by. No library of the system is used.

fn main() {
    let ufbx = "../../third_party/ufbx";
    println!("cargo:rerun-if-changed={ufbx}/ufbx.c");
    println!("cargo:rerun-if-changed={ufbx}/ufbx.h");
    println!("cargo:rerun-if-changed=native/shim.c");
    cc::Build::new()
        .file(format!("{ufbx}/ufbx.c"))
        .file("native/shim.c")
        .include(ufbx)
        // What a motion's reading has no use for.
        .define("UFBX_NO_SUBDIVISION", None)
        .define("UFBX_NO_TESSELLATION", None)
        .define("UFBX_NO_GEOMETRY_CACHE", None)
        .define("UFBX_NO_SKINNING_EVALUATION", None)
        .define("UFBX_NO_FORMAT_OBJ", None)
        // Read files are anyone's: optimised in every build, as its fuzzing tested it.
        .opt_level(2)
        .warnings(false)
        .compile("spatiand_ufbx");
}
