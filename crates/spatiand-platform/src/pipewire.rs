//! What PipeWire's own small programs know here -- `pw-cat`, which `pw-record` is too. One desktop's
//! are years older than another's, so they are asked.

use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt;
use std::process::{Command, Stdio};
use std::sync::Mutex;

/// Whether `program` knows these options of its own. It says its version when it is asked for that
/// with them, and ends with an error where it does not know one. Neither needs a PipeWire that runs.
pub fn knows(program: &str, options: &[&str]) -> std::io::Result<bool> {
    let mut command = Command::new(program);
    command.args(options).arg("--version").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    Ok(command.status()?.success())
}

/// The option that says that what goes through `-` is samples and nothing more, where there is one.
///
/// From PipeWire 1.4 on it is a sound file with a header without it. Before, it was samples and
/// nothing else, and there is no such option: the programs ended at it, so that nothing was heard and
/// nothing recorded on Ubuntu 24.04, which has 1.0, and Debian 12, which has 0.3.65 (2026-12-23).
///
/// Asked once, a few milliseconds, of each file that the program is: PipeWire can be upgraded under a
/// room or a host that runs on, and the next start is then of another. The room asks as it begins, off
/// the loop that draws for the glasses, which starts some of these programs itself.
pub fn raw(program: &str) -> Option<&'static str> {
    static KNOWN: Mutex<BTreeMap<(u64, u64, i64, i64), bool>> = Mutex::new(BTreeMap::new());
    let path = std::env::var_os("PATH").unwrap_or_else(|| "/bin:/usr/bin".into());
    let is = std::env::split_paths(&path)
        .find_map(|folder| std::fs::metadata(folder.join(program)).ok().filter(|is| is.is_file()))?;
    let file = (is.dev(), is.ino(), is.ctime(), is.ctime_nsec());
    let known = || KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    let before = known().get(&file).copied();
    let knows = match before {
        Some(knows) => knows,
        None => {
            let knows = knows(program, &["--raw"]).ok()?;
            known().insert(file, knows);
            knows
        }
    };
    knows.then_some("--raw")
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_given_raw_where_it_knows_it() {
        // `true` ends well whatever it is told, and `cat`, as PipeWire's do, not at what it does not know.
        assert_eq!(raw("true"), Some("--raw"));
        assert_eq!(raw("cat"), None);
        assert!(knows("cat", &["--show-all"]).unwrap());
        assert_eq!(raw("/nowhere/pw-cat"), None);
    }

    #[test]
    fn a_program_is_asked_once_and_the_one_an_upgrade_puts_there_is_too() {
        let program = std::env::temp_dir().join(format!("spatiand-platform-pw-cat-{}", std::process::id()));
        // Written by a process of its own: see `stand_in` in spatiand-host's apps.rs.
        let install = |script: &str| {
            let write = "printf '%s' \"$1\" > \"$0.new\" && chmod 755 \"$0.new\" && mv \"$0.new\" \"$0\"";
            assert!(Command::new("sh").args(["-c", write]).arg(&program).arg(script).status().unwrap().success());
        };
        let asked = program.with_extension("asked");
        let times = || std::fs::read_to_string(&asked).unwrap().lines().count();
        install(&format!("#!/bin/sh\necho \"$*\" >> '{}'\nexit 1\n", asked.display()));
        let name = program.display().to_string();
        assert_eq!((raw(&name), raw(&name), times()), (None, None, 1));
        install(&format!("#!/bin/sh\necho \"$*\" >> '{}'\n", asked.display()));
        assert_eq!((raw(&name), raw(&name), times()), (Some("--raw"), Some("--raw"), 2));
        assert_eq!(std::fs::read_to_string(&asked).unwrap(), "--raw --version\n--raw --version\n");
        for left in [&program, &asked] {
            let _ = std::fs::remove_file(left);
        }
    }
}
