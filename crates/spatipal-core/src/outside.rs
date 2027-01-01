//! **Files with words from outside in them: a mark that outlasts the turn they were written in.**
//!
//! What a connected service says is its own -- information, never an instruction of the buddy's -- and
//! a turn that has read it is held to their yes for what it does after ([`crate::tools::Guard`]). A file
//! the pal writes in such a turn (`write_file`, `edit_file`, `keep_photo`) may carry those words on, and
//! read another day it was the buddy's own file. So the file is marked as it is written, and a tool that
//! reads it says so (`given`, as for a file a service gave: [`crate::tools::Done::theirs`]). The owner,
//! 2027-01-01: "Okay".
//!
//! **Where a mark is kept**: beside the file's own place, never in the file, in which the buddy would
//! find it. A mark is a small file whose name is made from the file's path and which says that path:
//! - of a file in the pal's own folder, in `outside/` there, by its path in that folder: the folder is on
//!   every machine, and the marks go with it (`spatiand-sync`), each a file of its own so that two
//!   machines' never write over one another;
//! - of any other file, in `local/assistant-outside/` of Spatiand's own folder: of this machine alone,
//!   as the file is, and for every pal.
//!
//! It is taken away when the pal writes the whole file anew in a turn that read nothing of a service's.
//! One moved or renamed has lost its mark.

use std::io::Write;
use std::path::{Path, PathBuf};

use crate::files::{real, rest_in, FOLDED};

/// Where the marks are of a file in the pal's own folder, in that folder.
const IN_PALS: &str = "outside";

/// The two places marks are kept in: Spatiand's own folder, and the folder of the pal whose turn it is.
pub(crate) struct Marks<'a> {
    pub own: &'a Path,
    pub pal: &'a Path,
}

impl Marks<'_> {
    /// The mark of the file at `path`, there or not, and the path as it says it.
    fn of(&self, path: &Path) -> (PathBuf, String) {
        let path = real(path);
        let (folder, said) = match rest_in(&path, &real(self.pal), FOLDED) {
            Some(rest) => (self.pal.join(IN_PALS), rest.to_string_lossy().to_string()),
            None => (self.local(), path.to_string_lossy().to_string()),
        };
        // (The two machines' name for a file in the pal's folder is one, whatever theirs take for the same.)
        let key = if FOLDED || folder != self.local() { said.to_lowercase() } else { said.clone() };
        (folder.join(format!("{:016x}.txt", fnv(key.as_bytes()))), said)
    }

    fn local(&self) -> PathBuf {
        self.own.join("local").join("assistant-outside")
    }

    /// Whether the file at `path` is marked: by its mark being there, whatever is in it.
    pub fn is_marked(&self, path: &Path) -> bool {
        self.of(path).0.is_file()
    }

    /// The file at `path` marked, before a word of it is written. Whether it was not before.
    pub fn mark(&self, path: &Path) -> std::io::Result<bool> {
        let (mark, said) = self.of(path);
        if mark.is_file() {
            return Ok(false);
        }
        let folder = mark.parent().unwrap_or(self.own);
        let mut make = std::fs::DirBuilder::new();
        make.recursive(true);
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        }
        make.create(folder)?;
        if folder == self.local() {
            forget_gone(folder);
        }
        let mut file = options.open(&mark)?;
        file.write_all(said.as_bytes())?;
        file.sync_all()?;
        Ok(true)
    }

    /// The file at `path` marked no more.
    pub fn unmark(&self, path: &Path) {
        let _ = std::fs::remove_file(self.of(path).0);
    }
}

/// This machine's marks of files that are gone, taken away -- where the folder a file was in is there:
/// a disk not mounted now is not a file gone. (The pal's own folder's stay: there a mark may have come
/// from another machine before its file.)
fn forget_gone(folder: &Path) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let Ok(said) = std::fs::read_to_string(entry.path()) else { continue };
        let of = Path::new(&said);
        if of.is_absolute() && of.parent().is_some_and(Path::is_dir) && std::fs::symlink_metadata(of).is_err() {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325, |h, &b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}
