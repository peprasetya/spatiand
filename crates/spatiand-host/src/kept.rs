//! **The files of this host's own that another program changes while it runs** -- the applications it offers and its
//! settings (`spatiand-host-config`), and whom it trusts (`--trust`, `--forget`) -- and what tells when one has been:
//! the system (`folders`). They were looked at once a second.
//!
//! What another computer changes in a home that both have over the network is told to nobody here. So all of it is
//! looked at again when a session begins, which is also when a folder that could not be watched is asked for again.

use std::ffi::OsString;
use std::io;
use std::os::fd::{AsFd, BorrowedFd};
use std::path::{Path, PathBuf};

use crate::folders::Folders;

pub struct Files {
    files: Vec<PathBuf>,
    folders: Folders,
    /// The names that are each file's, with the number of the folder that it is in: its own, and where it is a link
    /// what that leads to.
    names: Vec<Vec<(i32, OsString)>>,
}

impl Files {
    /// Written and closed, put in its place, taken away; and a link made there, which is not written.
    const EVENTS: u32 = libc::IN_CLOSE_WRITE | libc::IN_MOVED_TO | libc::IN_MOVED_FROM | libc::IN_DELETE | libc::IN_CREATE;

    /// What happens to these from here on is told of.
    pub fn new(files: &[&Path]) -> io::Result<Files> {
        Ok(Files::by(Folders::new()?, files))
    }

    fn by(folders: Folders, files: &[&Path]) -> Files {
        let mut files = Files { files: files.iter().map(|file| file.to_path_buf()).collect(), folders, names: Vec::new() };
        files.look_for_them();
        files
    }

    fn look_for_them(&mut self) {
        let name = |file: &Path| {
            let number = self.folders.watch(file.parent()?, Files::EVENTS)?;
            Some((number, file.file_name()?.to_os_string()))
        };
        let names = |file: &PathBuf| {
            let leads_to = std::fs::canonicalize(file).ok().filter(|to| to != file);
            name(file).into_iter().chain(leads_to.and_then(|to| name(&to))).collect()
        };
        self.names = self.files.iter().map(names).collect();
    }

    /// Which of them may have changed, by their places in the list that this was made with.
    pub fn told(&mut self) -> Vec<bool> {
        let (mut told, mut anew) = (vec![false; self.files.len()], false);
        self.folders.each(|folder, what, name| {
            let lost = what & Folders::LOST_SIGHT != 0;
            for ((told, names), file) in told.iter_mut().zip(&self.names).zip(&self.files) {
                if lost || names.iter().any(|(its, its_name)| *its == folder && its_name == name) {
                    // One that is only just made has nothing in it yet, and is told of again when it has.
                    let whole = what & libc::IN_CREATE == 0 || file.is_symlink();
                    *told |= lost || whole;
                    anew |= lost || (whole && what & libc::IN_CLOSE_WRITE == 0);
                }
            }
        });
        if anew {
            // What a link leads to may be another now, and a folder that went may be there again.
            self.look_for_them();
        }
        told
    }
}

impl AsFd for Files {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.folders.as_fd()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsRawFd;
    use std::time::{Duration, Instant};

    #[test]
    fn a_change_of_one_of_them_is_told_however_it_is_made_and_of_nothing_else() {
        let dir = std::env::temp_dir().join(format!("spatiand-host-kept-{}", std::process::id()));
        let (own, elsewhere) = (dir.join("own"), dir.join("elsewhere"));
        for folder in [&own, &elsewhere] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let (first, second, real) = (own.join("first"), own.join("second"), elsewhere.join("real"));
        std::fs::write(&real, "1").unwrap();
        let mut files = Files::by(Folders::alone(), &[&first, &second]);
        // All that is told until nothing more comes, where something is to come.
        let mut told = |some: bool| {
            let mut all = vec![false; 2];
            let until = Instant::now() + if some { Duration::from_secs(20) } else { Duration::from_millis(100) };
            while all == [false; 2] && crate::bus::wait(&[files.as_fd().as_raw_fd()], libc::POLLIN, Some(until)) {
                for (all, now) in all.iter_mut().zip(files.told()) {
                    *all |= now;
                }
            }
            all
        };
        std::fs::write(&first, "1").unwrap();
        assert_eq!(told(true), [true, false]);
        std::fs::write(own.join("third"), "1").unwrap();
        std::fs::read(&first).unwrap();
        assert_eq!(told(false), [false, false]);
        // As a program does that writes it whole or not at all.
        std::fs::rename(own.join("third"), &second).unwrap();
        assert_eq!(told(true), [false, true]);
        std::fs::remove_file(&second).unwrap();
        assert_eq!(told(true), [false, true]);
        // A link to one that is kept somewhere else, as it is made and then as what it leads to is written.
        std::os::unix::fs::symlink(&real, &second).unwrap();
        assert_eq!(told(true), [false, true]);
        std::fs::write(&real, "2").unwrap();
        assert_eq!(told(true), [false, true]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
