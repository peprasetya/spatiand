//! Whether an FFmpeg of Spatiand's carries this tree's patches, and is on this tree's BoringSSL: `build.rs` asks before anything is
//! linked to it. A file of its own so that its tests run with the crate's.

use std::path::Path;

/// `folder` is the one of an FFmpeg's libraries, `stamp` what stands beside it in `.version`, if
/// anything does, and `patches` this tree's, as `third_party/ffmpeg/build.sh patches` names them:
/// a checksum, which that script puts last in the stamp of what it builds. `boringssl` is the commit
/// of the one shared BoringSSL (third_party/boringssl/rust/COMMIT), which this program's Rust loads and
/// the FFmpeg must load as well: of two commits there would be two files in one process, and in a
/// package. An error in words where it is Spatiand's and has other patches, or another BoringSSL.
///
/// An FFmpeg that is not Spatiand's -- the system's, Homebrew's -- has no such stamp and nothing is
/// asked of it: it is built with none of the patches, and whoever builds with it has FFmpeg as it is.
pub fn fits(folder: &Path, stamp: Option<&str>, patches: &str, boringssl: &str) -> Result<(), String> {
    let built = folder.parent().unwrap_or(folder);
    let of_a_tree = built.parent().is_some_and(|out| out.ends_with("third_party/ffmpeg/out"));
    let is = match stamp.map(str::trim).filter(|s| s.starts_with("ffmpeg ")) {
        Some(stamp) => {
            let after = |name: &str| stamp.split(' ').skip_while(|word| *word != name).nth(1);
            match (after("patches") == Some(patches), after("shared-boringssl") == Some(boringssl)) {
                (true, true) => return Ok(()),
                (false, _) => format!("was built with other patches than this tree's (it is \"{stamp}\")"),
                (_, false) => format!("does not load this tree's shared BoringSSL (it is \"{stamp}\")"),
            }
        }
        // The stamp is written last: a build that stopped, or that build.sh refused.
        None if of_a_tree => "was not built to its end (it has no .version)".into(),
        None => return Ok(()),
    };
    let platform = built.file_name().map_or("<platform>".into(), |name| name.to_string_lossy());
    let platform = if of_a_tree { platform } else { "<platform>".into() };
    Err(format!(
        "Spatiand's FFmpeg in {} {is}, and this tree's are \"patches {patches}\" (third_party/ffmpeg/patches) \
         and \"shared-boringssl {boringssl}\" (third_party/boringssl/rust/COMMIT). \
         Build it again: this tree's third_party/ffmpeg/build.sh {platform}, whose own notes say where \
         (Linux's in the Ubuntu 22.04 root on deepmagpie, in the build container on the Deck)",
        built.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIB: &str = "/src/Spatiand/third_party/ffmpeg/out/linux/lib";
    const STAMP: &str = "ffmpeg 9.1 shared-boringssl 87074187 bzip2 1.0.8 dav1d 1.5.5";

    #[test]
    fn spatiand_s_own_is_taken_with_this_tree_s_patches_alone() {
        let judged = |stamp: &str| fits(Path::new(LIB), Some(stamp), "1210177488", "87074187");
        assert_eq!(judged(&format!("{STAMP} patches 1210177488\n")), Ok(()));
        assert_eq!(judged(&format!("{STAMP} ndk 30.0.16248370 patches 1210177488")), Ok(()));
        // Of before the stamp named them, and of another tree's.
        for other in [format!("{STAMP}\n"), format!("{STAMP} patches 121017748\n"), format!("{STAMP} patches")] {
            let why = judged(&other).unwrap_err();
            assert!(why.starts_with("Spatiand's FFmpeg in /src/Spatiand/third_party/ffmpeg/out/linux was built with other patches"), "{why}");
            assert!(why.contains("\"patches 1210177488\"") && why.contains("third_party/ffmpeg/build.sh linux"), "{why}");
        }
    }

    /// Of another commit, and of before it was a file of its own (until 2026-12-29 libavformat had one
    /// built in, and the stamp said "boringssl" of it).
    #[test]
    fn one_with_another_boringssl_is_refused() {
        for other in ["shared-boringssl 0a0a0a0a", "boringssl 87074187"] {
            let stamp = format!("ffmpeg 9.1 {other} bzip2 1.0.8 patches 1210177488");
            let why = fits(Path::new(LIB), Some(&stamp), "1210177488", "87074187").unwrap_err();
            assert!(why.contains("out/linux does not load this tree's shared BoringSSL"), "{why}");
            assert!(why.contains("\"shared-boringssl 87074187\"") && why.contains("third_party/ffmpeg/build.sh linux"), "{why}");
        }
    }

    #[test]
    fn one_that_was_not_built_to_its_end_is_refused() {
        let why = fits(Path::new(LIB), None, "1", "2").unwrap_err();
        assert!(why.contains("out/linux was not built to its end") && why.contains("build.sh linux"), "{why}");
    }

    /// Carried elsewhere with its stamp it is still Spatiand's; without one it is anybody's.
    #[test]
    fn a_system_s_ffmpeg_is_asked_nothing() {
        assert_eq!(fits(Path::new("/usr/lib/x86_64-linux-gnu"), None, "1", "2"), Ok(()));
        assert_eq!(fits(Path::new("/opt/homebrew/lib"), Some("something of another's\n"), "1", "2"), Ok(()));
        let why = fits(Path::new("/home/deck/carried/lib"), Some(STAMP), "1", "2").unwrap_err();
        assert!(why.contains("build.sh <platform>"), "{why}");
    }
}
