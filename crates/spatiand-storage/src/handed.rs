//! A remote's file handed to **another program** by its address at the service.
//!
//! The address has the service's token in it ([`Storage::url`]), and a program's command line is for
//! any user of the machine to read (`ps`, `/proc/<pid>/cmdline`). So no program is given the address
//! itself: it is given the name of a small file, which only this user can read, with the address
//! written in it -- a page that leads there, for SpatiMesh; a playlist, for a player. (The owner,
//! 2027-01-01: the token is off the command line.) Spatiand's own programs need neither: they are
//! given `remote:path` and ask the service themselves.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::{runtime_file, Storage};

/// How long such a file is left. It is read as the program starts; what an earlier day left is taken
/// away as the next one is written.
const LEFT: Duration = Duration::from_secs(24 * 3600);

impl Storage {
    /// A page that leads to a remote's file, for SpatiMesh to be given by its `file:` address: kept
    /// beside where the service writes down where it is, in the user's own runtime folder.
    pub fn page_to(&self, remote: &str, path: &str) -> Result<PathBuf, String> {
        let beside = runtime_file()?;
        self.page_in(&beside.with_file_name("spatiand-storage-pages"), remote, path)
    }

    fn page_in(&self, folder: &Path, remote: &str, path: &str) -> Result<PathBuf, String> {
        // (Nothing of the address needs escaping: it is written in %XX but for plain letters.)
        let page = format!("<!doctype html><meta charset=\"utf-8\"><meta name=\"referrer\" content=\"no-referrer\"><title>\u{2026}</title><meta http-equiv=\"refresh\" content=\"0;url={}\">\n", self.url(remote, path));
        kept(folder, "html", &page)
    }

    /// A playlist of remotes' films or music (`(remote, path)`), written in `folder`, for a player to
    /// be given by its name.
    pub fn playlist_in(&self, folder: &Path, files: &[(String, String)]) -> Result<PathBuf, String> {
        let mut list = String::from("#EXTM3U\n");
        for (remote, path) in files {
            let name = path.rsplit('/').next().unwrap_or(path).replace(['\n', '\r'], " ");
            list.push_str(&format!("#EXTINF:-1,{name}\n{}\n", self.url(remote, path)));
        }
        kept(folder, "m3u8", &list)
    }
}

/// `text` in a new file in `folder`, both this user's alone. Its name says nothing of what is in it.
fn kept(folder: &Path, ending: &str, text: &str) -> Result<PathBuf, String> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
    let failed = |e: std::io::Error| format!("{}: {e}", folder.display());
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(folder).map_err(failed)?;
    std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700)).map_err(failed)?;
    for old in std::fs::read_dir(folder).map_err(failed)?.flatten() {
        let age = old.metadata().ok().and_then(|m| m.modified().ok()).and_then(|at| at.elapsed().ok());
        if age.is_some_and(|age| age > LEFT) {
            let _ = std::fs::remove_file(old.path());
        }
    }
    static MADE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let made = MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let file = folder.join(format!("{}-{at}-{made}.{ending}", std::process::id()));
    std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&file).and_then(|mut f| f.write_all(text.as_bytes())).map_err(failed)?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The name handed over has nothing of the token; the file has the address, and is this user's
    /// alone; what an earlier day left is gone.
    #[test]
    fn a_file_only_this_user_reads_has_the_address_and_its_name_has_no_token() {
        use std::os::unix::fs::PermissionsExt;
        let folder = std::env::temp_dir().join(format!("spatiand-storage-handed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
        let old = folder.join("old.html");
        std::fs::write(&old, "x").unwrap();
        std::fs::File::options().write(true).open(&old).unwrap().set_modified(std::time::SystemTime::now() - LEFT - Duration::from_secs(60)).unwrap();

        let s = Storage { port: 47731, token: "made-up-t0k".into(), found: false };
        let page = s.page_in(&folder, "My Drive", "a \"b\"/x&y.html").unwrap();
        let list = s.playlist_in(&folder, &[("NAS".into(), "Films/a b.mkv".into()), ("NAS".into(), "c.mkv".into())]).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&folder), mode(&page), mode(&list)), (0o700, 0o600, 0o600));
        assert!(!old.exists() && page != list);
        for name in [&page, &list] {
            assert!(!name.to_string_lossy().contains("made-up-t0k"), "{name:?}");
        }
        assert!(std::fs::read_to_string(&page).unwrap().contains("content=\"0;url=http://spatiand:made-up-t0k@127.0.0.1:47731/dav/My%20Drive/a%20%22b%22/x%26y.html\""));
        assert_eq!(
            std::fs::read_to_string(&list).unwrap(),
            "#EXTM3U\n#EXTINF:-1,a b.mkv\nhttp://spatiand:made-up-t0k@127.0.0.1:47731/dav/NAS/Films/a%20b.mkv\n#EXTINF:-1,c.mkv\nhttp://spatiand:made-up-t0k@127.0.0.1:47731/dav/NAS/c.mkv\n"
        );
        let _ = std::fs::remove_dir_all(&folder);
    }
}
