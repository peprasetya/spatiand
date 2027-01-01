//! Where the runtime says what it is doing.
//!
//! A runtime is loaded into somebody else's process, often one whose standard error goes nowhere
//! anyone will read (a game under Proton, for one). So it writes a file: `SPATIAND_OPENXR_LOG`
//! names it, and otherwise it is `~/.local/share/spatiand-openxr.log`: the home directory is the one
//! place a container around a game (Steam's, for one) shares with the rest of the system, where
//! `/tmp` and `XDG_RUNTIME_DIR` are private to it and a log written there is never found. Setting
//! `SPATIAND_OPENXR_STDERR` mirrors the lines to standard error as well. The file is kept to
//! [`MOST`]: one grown past it becomes `<name>.old`, in place of the one before, and a new one is
//! begun.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, Once};

/// How long the file grows: some hours of a game's lines. With the one before it, twice this is the
/// most the log takes.
const MOST: u64 = 8 << 20;

/// The file, and how long it is as far as this process knows: other games may write in it too.
struct Kept {
    path: PathBuf,
    file: std::fs::File,
    length: u64,
    most: u64,
}

impl Kept {
    fn open(path: PathBuf, most: u64) -> std::io::Result<Kept> {
        let file = Kept::appended(&path)?;
        let length = file.metadata()?.len();
        let mut kept = Kept { path, file, length, most };
        kept.turned();
        Ok(kept)
    }

    fn appended(path: &Path) -> std::io::Result<std::fs::File> {
        std::fs::OpenOptions::new().create(true).append(true).open(path)
    }

    fn write(&mut self, line: &str) {
        let _ = self.file.write_all(line.as_bytes());
        self.length += line.len() as u64;
        self.turned();
    }

    /// Where the file has grown past the most, it is the old one, and a new one is begun. Another
    /// process may have done so already: then what it began is gone on with.
    fn turned(&mut self) {
        if self.length < self.most {
            return;
        }
        // Counted from here again, whatever comes of it: one that cannot be renamed is not tried
        // again at every line.
        self.length = 0;
        match std::fs::symlink_metadata(&self.path) {
            // A terminal, a pipe, a link: whoever named it keeps it.
            Ok(at) if !at.is_file() => return,
            Ok(at) if at.len() >= self.most => {
                let mut old = self.path.clone().into_os_string();
                old.push(".old");
                if std::fs::rename(&self.path, old).is_err() {
                    return;
                }
            }
            _ => {}
        }
        if let Ok(file) = Kept::appended(&self.path) {
            self.length = file.metadata().map_or(0, |at| at.len());
            self.file = file;
        }
    }
}

struct Logger {
    file: Mutex<Option<Kept>>,
    stderr: bool,
}

impl log::Log for Logger {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }

    fn log(&self, record: &log::Record) {
        let line = format!("[{:>5}] {}\n", record.level(), record.args());
        if let Some(file) = self.file.lock().unwrap().as_mut() {
            file.write(&line);
        }
        if self.stderr {
            eprint!("spatiand-openxr {line}");
        }
    }

    fn flush(&self) {}
}

static START: Once = Once::new();

pub fn init() {
    START.call_once(|| {
        let path = std::env::var("SPATIAND_OPENXR_LOG").unwrap_or_else(|_| {
            match std::env::var("HOME") {
                Ok(home) => format!("{home}/.local/share/spatiand-openxr.log"),
                Err(_) => "/tmp/spatiand-openxr.log".into(),
            }
        });
        let file = Kept::open(path.into(), MOST).ok();
        let logger = Box::leak(Box::new(Logger {
            file: Mutex::new(file),
            stderr: std::env::var_os("SPATIAND_OPENXR_STDERR").is_some(),
        }));
        let _ = log::set_logger(logger);
        log::set_max_level(log::LevelFilter::Debug);
        log::info!("spatiand-openxr {} loaded in pid {}", env!("CARGO_PKG_VERSION"), std::process::id());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A log grown past its most is the old one and a new one is begun, with no line lost at the
    /// turn; one that two games write in, too; and one found too long when a game starts.
    #[test]
    fn a_log_is_kept_to_its_most() {
        let dir = std::env::temp_dir().join(format!("spatiand-openxr-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (path, old) = (dir.join("a.log"), dir.join("a.log.old"));
        let lines = |of: &Path| std::fs::read_to_string(of).unwrap_or_default().lines().map(str::to_string).collect::<Vec<_>>();

        let mut one = Kept::open(path.clone(), 100).unwrap();
        for n in 0..10 {
            one.write(&format!("line {n:04}\n"));
        }
        assert_eq!(lines(&old).len(), 10);
        assert!(lines(&path).is_empty());

        // A second game: whichever turns it, the other goes on in the new file.
        let mut two = Kept::open(path.clone(), 100).unwrap();
        for n in 10..16 {
            one.write(&format!("line {n:04}\n"));
            two.write(&format!("line {n:04}\n"));
        }
        for _ in 0..200 {
            one.write("line more\n");
            two.write("line more\n");
            let most = |of: &Path| std::fs::metadata(of).map_or(0, |at| at.len());
            assert!(most(&path) <= 220 && most(&old) <= 220, "{} and {}", most(&path), most(&old));
        }

        // Grown before there was a most.
        std::fs::write(&path, "x".repeat(5000)).unwrap();
        let mut three = Kept::open(path.clone(), 100).unwrap();
        three.write("first\n");
        assert_eq!(lines(&path), ["first"]);
        assert_eq!(std::fs::metadata(&old).unwrap().len(), 5000);

        // What is no file of its own is left as it is.
        let link = dir.join("b.log");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        let mut four = Kept::open(link.clone(), 10).unwrap();
        four.write("a line longer than ten\n");
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(lines(&path), ["first", "a line longer than ten"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
