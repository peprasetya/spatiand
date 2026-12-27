//! What SpatiReel keeps between one session and the next: the servers it has been signed in
//! to, and nothing else. Where a server's films were left is the server's to keep; where this
//! machine's were left is not kept at all (the owner's word: continue watching is a server's).
//!
//! One small file. A server is kept as a token or a session's cookies, never as a password.
//! Nothing of a server's library is kept at all -- lists and pictures are fetched when they
//! are looked at and forgotten when the application closes.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::source::{jellyfin, vibrefy};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Store {
    /// This device's name for itself to a server, made once. Kept in this machine's own folder,
    /// not with the rest, which every paired machine shares.
    #[serde(skip)]
    pub device: String,
    pub jellyfin: Vec<jellyfin::Account>,
    pub vibrefy: Vec<vibrefy::Account>,
    /// The Vibrefy server last paired with, so that pairing again is only a new code.
    pub vibrefy_last: Option<String>,
    /// Its session ran out and it was let go of, and home offers to pair with it again.
    pub vibrefy_lapsed: bool,
}

pub fn path() -> PathBuf {
    if let Some(named) = std::env::var_os("SPATIREEL_STORE") {
        return named.into();
    }
    // With every Spatiand application's, and shared with the machines this one is paired
    // with; see `spatiand_app::config`.
    spatiand_app::config::shared_file("spatireel.json", Some("spatireel.json"))
}

/// The name this device goes by to a server: this machine's own, not shared, or every
/// machine would be one device to Jellyfin.
fn device_path() -> PathBuf {
    match std::env::var_os("SPATIREEL_STORE") {
        Some(named) => PathBuf::from(format!("{}.device", PathBuf::from(named).display())),
        None => spatiand_app::config::local_file("spatireel-device", None),
    }
}

impl Store {
    pub fn load() -> Store {
        let path = path();
        let mut store = Store::read(&path).unwrap_or_else(|e| {
            log::warn!("{} cannot be read ({e}): no server is known until it can; it is put aside before another is written", path.display());
            None
        }).unwrap_or_default();
        store.device = std::fs::read_to_string(device_path()).map(|d| d.trim().to_string()).unwrap_or_default();
        if store.device.is_empty() {
            // An older build kept it in the shared file; from now on it is this machine's.
            let text = std::fs::read_to_string(&path).ok();
            let kept = text.as_deref().and_then(|t| serde_json::from_str::<serde_json::Value>(t).ok()).and_then(|v| v.get("device")?.as_str().map(str::to_string));
            store.device = kept.filter(|d| !d.is_empty()).unwrap_or_else(|| {
                // Not a secret, only a name a server can tell this device from another by.
                let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
                format!("spatireel-{:016x}", (seed as u64) ^ ((std::process::id() as u64) << 32))
            });
            let _ = std::fs::write(device_path(), &store.device);
        }
        store
    }

    /// What is kept in `path`: none where there is no such file.
    fn read(path: &Path) -> Result<Option<Store>, String> {
        match std::fs::read(path) {
            Ok(text) => serde_json::from_slice(&text).map(Some).map_err(|e| e.to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    /// **Change what is kept**: `by` is done to the file as it is now, and this is what comes of
    /// it. Another SpatiReel may have signed in to a server since this one read it, and a paired
    /// machine's changes are put here by the synchroniser: written as this one had it, their
    /// servers were gone, on every machine. A file that cannot be read is put aside, not written
    /// over: what is in it may still be had by hand.
    pub fn change(&mut self, by: impl FnOnce(&mut Store)) {
        self.change_at(&path(), by);
    }

    fn change_at(&mut self, path: &Path, by: impl FnOnce(&mut Store)) {
        match Store::read(path) {
            Ok(Some(kept)) => *self = Store { device: std::mem::take(&mut self.device), ..kept },
            // Taken away meanwhile, or never there: what is known here.
            Ok(None) => {}
            Err(e) => {
                let aside = aside(path);
                log::warn!("{} cannot be read ({e}): it is put aside as {}", path.display(), aside.display());
                if let Err(e) = std::fs::rename(path, &aside) {
                    log::warn!("{} could not be put aside: {e}", path.display());
                }
            }
        }
        by(self);
        self.save_to(path);
    }

    fn save_to(&self, path: &Path) {
        let written = path.parent().map(std::fs::create_dir_all).transpose().and_then(|_| {
            let text = serde_json::to_string_pretty(self).unwrap_or_default();
            // Whole or not at all: a file half written is a list of servers lost.
            let scratch = path.with_extension("json.new");
            std::fs::write(&scratch, text)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&scratch, std::fs::Permissions::from_mode(0o600));
            }
            std::fs::rename(&scratch, path)
        });
        if let Err(e) = written {
            log::warn!("could not keep {}: {e}", path.display());
        }
    }
}

/// Where a file that cannot be read is put: beside it, by a name the synchroniser passes over.
fn aside(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}~", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signed_in(address: &str, token: &str) -> jellyfin::Account {
        jellyfin::Account { flavour: jellyfin::Flavour::Jellyfin, address: address.into(), user: "ann".into(), user_id: "u1".into(), token: token.into(), device: "d".into() }
    }

    /// A file of a test's own, in a folder of its own.
    fn kept(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("spatireel-store-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("spatireel.json")
    }

    fn servers(path: &Path) -> Vec<String> {
        Store::read(path).unwrap().unwrap_or_default().jellyfin.into_iter().map(|account| account.address).collect()
    }

    /// Two SpatiReels -- or this machine's and a paired one's, whose file the synchroniser puts
    /// here -- each with its own list from when it started: what one changes is changed in the
    /// file as it is then, and the server signed in to in the other is still there.
    #[test]
    fn a_change_is_made_to_what_is_kept_now_and_not_to_what_was_when_it_started() {
        let path = kept("two");
        let (mut one, mut other) = (Store::default(), Store::default());
        one.change_at(&path, |store| store.jellyfin.push(signed_in("http://a", "1")));
        other.change_at(&path, |store| store.jellyfin.push(signed_in("http://b", "2")));
        assert_eq!(servers(&path), ["http://a", "http://b"]);
        assert_eq!(other.jellyfin.len(), 2, "what the other keeps is not known here from then on");
        // One started when there were none forgets nothing but what it is asked to.
        one.change_at(&path, |store| store.vibrefy_lapsed = false);
        assert_eq!(servers(&path), ["http://a", "http://b"]);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// A file that cannot be read -- cut short, or a later version's -- is put aside before
    /// another is written in its place: what was in it is not lost.
    #[test]
    fn a_file_that_cannot_be_read_is_put_aside_and_not_written_over() {
        let path = kept("damaged");
        let damaged = "{ \"jellyfin\": [ { \"address\": \"http://a\", \"token\": \"T0K\"";
        std::fs::write(&path, damaged).unwrap();
        assert!(Store::read(&path).is_err());
        let mut store = Store::default();
        store.change_at(&path, |store| store.jellyfin.push(signed_in("http://b", "2")));
        assert_eq!(servers(&path), ["http://b"]);
        assert_eq!(std::fs::read_to_string(aside(&path)).unwrap(), damaged);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn what_is_kept_comes_back_and_holds_no_password() {
        let mut store = Store { device: "d".into(), ..Store::default() };
        store.jellyfin.push(jellyfin::Account {
            flavour: jellyfin::Flavour::Emby,
            address: "http://h:8096".into(),
            user: "ann".into(),
            user_id: "u1".into(),
            token: "t0k".into(),
            device: "d".into(),
        });
        let text = serde_json::to_string(&store).unwrap();
        assert!(!text.to_lowercase().contains("password") && !text.contains("\"Pw\""));
        // The device's own name is this machine's, kept apart from what is shared.
        assert!(!text.contains("\"device\":\"d\",\"jellyfin\""));
        assert_eq!(serde_json::from_str::<Store>(&text).unwrap(), Store { device: String::new(), ..store });
    }
}
