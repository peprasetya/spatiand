//! What PipeWire's own small programs know here -- `pw-cat`, which `pw-record` is too. One desktop's
//! are years older than another's, so they are asked.

use std::process::{Command, Stdio};

/// Whether `program` knows these options of its own. It says its version when it is asked for that
/// with them, and ends with an error where it does not know one. Neither needs a PipeWire that runs.
pub fn knows(program: &str, options: &[&str]) -> bool {
    let mut command = Command::new(program);
    command.args(options).arg("--version").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    command.status().is_ok_and(|how| how.success())
}

/// The option that says that what goes through `-` is samples and nothing more, where there is one.
///
/// From PipeWire 1.4 on it is a sound file with a header without it. Before, it was samples and
/// nothing else, and there is no such option: the programs ended at it, so that nothing was heard and
/// nothing recorded on Ubuntu 24.04, which has 1.0, and Debian 12, which has 0.3.65 (2026-12-23).
pub fn raw(program: &str) -> Option<&'static str> {
    knows(program, &["--raw"]).then_some("--raw")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_given_raw_where_it_knows_it() {
        // `true` ends well whatever it is told, and `cat`, as PipeWire's do, not at what it does not know.
        assert_eq!(raw("true"), Some("--raw"));
        assert_eq!(raw("cat"), None);
        assert!(knows("cat", &["--show-all"]));
        assert_eq!(raw("/nowhere/pw-cat"), None);
    }
}
