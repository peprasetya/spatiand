//! **The settings' sync as the release of 2026-12-12 has it**, for the tests that pair it with today's (`versions`): `git show
//! 2026-12-12:crates/spatiand-sync/src/lib.rs`, word for word but for its messages, which are its own here (`control.rs` at that tag); the time, which is
//! asked for as today's asks for it, so that a made-up clock is its clock too; and the owner's folders and its tests, which are left out. Nothing in it is
//! to be mended: what that release does wrong, it does on the machines that have it.
//!
//! At the next release it is made anew from that one.

#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::{changed_ms, now_ms};

/// One file of the settings, as its messages have it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigFile {
    pub path: String,
    pub modified_ms: u64,
    pub hash: u64,
    pub deleted: bool,
}

/// Its messages: there is none after `File`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConfigSync {
    Manifest { files: Vec<ConfigFile> },
    Want { paths: Vec<String> },
    File { path: String, modified_ms: u64, bytes: Option<Vec<u8>> },
}

/// Larger than this is not a setting, and is not sent.
const LARGEST: u64 = 4 << 20;

/// A scan that finds this share of what was here gone, of at least [`MANY_GONE`] files, is taken
/// for something wrong here (a folder not mounted, a restored backup) and not as deletions.
const MOST_GONE: f32 = 0.5;
const MANY_GONE: usize = 8;

/// What was deleted here because another machine said so is kept this long, in this much, in
/// `local/sync-bin`: nothing of it is sent anywhere. A whole folder of settings is under a megabyte.
const BIN_DAYS: u64 = 30;
const BIN_BYTES: u64 = 20 << 20;

/// One copy in the bin. See [`Sync::in_bin`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binned {
    pub name: String,
    pub path: String,
    pub deleted_ms: u64,
    pub bytes: u64,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct State {
    /// Files deleted here, or taken as deleted from elsewhere, and when.
    deleted: BTreeMap<String, u64>,
    /// What was here when last looked, to tell a file deleted from one never had.
    known: BTreeSet<String>,
}

pub struct Sync {
    shared: PathBuf,
    bin: PathBuf,
    state_path: PathBuf,
    state: State,
    /// The manifest last said to the other end, to say it again only when it changes.
    said: Option<Vec<ConfigFile>>,
}

/// FNV-1a: what is in a file, for telling two copies apart.
fn hash(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// A path the other end names, as one under the folder: nothing absolute, nothing that climbs.
fn safe(path: &str) -> Option<PathBuf> {
    let p = Path::new(path);
    if path.is_empty() || p.is_absolute() {
        return None;
    }
    p.components().all(|c| matches!(c, Component::Normal(_))).then(|| p.to_path_buf())
}

/// Half-written files and the like, which are nobody's settings.
fn ignored(name: &str) -> bool {
    name.starts_with('.') || name.ends_with(".new") || name.ends_with(".tmp") || name.ends_with('~')
}

impl Sync {
    /// The settings in `shared`, with what is remembered of them in `local`.
    pub fn open(shared: PathBuf, local: PathBuf) -> Sync {
        let _ = std::fs::create_dir_all(&shared);
        let _ = std::fs::create_dir_all(&local);
        let state_path = local.join("sync-state.json");
        let state = std::fs::read_to_string(&state_path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let bin = local.join("sync-bin");
        Sync { shared, bin, state_path, state, said: None }
    }

    fn save_state(&self) {
        if let Ok(text) = serde_json::to_string(&self.state) {
            let scratch = self.state_path.with_extension("json.new");
            if std::fs::write(&scratch, text).is_ok() {
                let _ = std::fs::rename(&scratch, &self.state_path);
            }
        }
    }

    /// Every file here now, with its time and hash; and what could not be looked at, or is too
    /// large to send, which is not the same as gone. A folder that could not be read is all of it.
    fn scan(&self) -> (BTreeMap<String, (u64, u64)>, Vec<String>) {
        let mut found = BTreeMap::new();
        let mut unsure = Vec::new();
        let mut stack = vec![PathBuf::new()];
        let text = |path: &Path| path.to_string_lossy().replace('\\', "/");
        while let Some(rel) = stack.pop() {
            let read = match std::fs::read_dir(self.shared.join(&rel)) {
                Ok(read) => read,
                Err(e) => {
                    log::warn!("settings: could not read {}: {e}", rel.display());
                    unsure.push(text(&rel));
                    continue;
                }
            };
            for entry in read.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if ignored(&name) {
                    continue;
                }
                let rel_path = rel.join(&name);
                let Ok(meta) = entry.metadata() else {
                    unsure.push(text(&rel_path));
                    continue;
                };
                if meta.is_dir() {
                    stack.push(rel_path);
                } else if meta.is_file() && meta.len() <= LARGEST {
                    let modified = changed_ms(&meta);
                    match std::fs::read(self.shared.join(&rel_path)) {
                        Ok(bytes) => {
                            found.insert(text(&rel_path), (modified, hash(&bytes)));
                        }
                        Err(_) => unsure.push(text(&rel_path)),
                    }
                } else if meta.is_file() {
                    unsure.push(text(&rel_path));
                }
            }
        }
        (found, unsure)
    }

    /// What is here, deletions included: noticing, first, what has gone since last looked.
    pub fn manifest(&mut self) -> Vec<ConfigFile> {
        let (found, unsure) = self.scan();
        let mut changed = false;
        // Only what is certainly gone is a deletion: a deletion is passed to every machine.
        let is_unsure = |path: &str| {
            unsure.iter().any(|u| u.is_empty() || path == u || path.strip_prefix(u.as_str()).is_some_and(|rest| rest.starts_with('/')))
        };
        let gone: Vec<String> = self.state.known.iter().filter(|k| !found.contains_key(*k) && !is_unsure(k)).cloned().collect();
        let most = gone.len() >= MANY_GONE && gone.len() as f32 >= self.state.known.len() as f32 * MOST_GONE;
        if most {
            log::warn!(
                "settings: {} of {} files are gone from {} at once: not taken as deletions, and the other machines' copies come back",
                gone.len(),
                self.state.known.len(),
                self.shared.display()
            );
        } else {
            for gone in gone {
                self.state.deleted.insert(gone, now_ms());
                changed = true;
            }
        }
        for back in found.keys() {
            if self.state.deleted.remove(back).is_some() {
                changed = true;
            }
        }
        let mut known: BTreeSet<String> = found.keys().cloned().collect();
        // Still known: not seen, but not deleted either.
        known.extend(self.state.known.iter().filter(|k| !self.state.deleted.contains_key(*k) && !found.contains_key(*k)).cloned());
        if known != self.state.known {
            self.state.known = known;
            changed = true;
        }
        if changed {
            self.save_state();
        }
        let mut files: Vec<ConfigFile> = found.into_iter().map(|(path, (modified_ms, hash))| ConfigFile { path, modified_ms, hash, deleted: false }).collect();
        files.extend(self.state.deleted.iter().map(|(path, at)| ConfigFile { path: path.clone(), modified_ms: *at, hash: 0, deleted: true }));
        files
    }

    /// The manifest, if it has changed since last said: what a link says every few seconds.
    pub fn changed(&mut self) -> Option<ConfigSync> {
        let files = self.manifest();
        if self.said.as_ref() == Some(&files) {
            return None;
        }
        self.said = Some(files.clone());
        Some(ConfigSync::Manifest { files })
    }

    /// The manifest, said now whatever was said before: what a link opens with.
    pub fn hello(&mut self) -> ConfigSync {
        let files = self.manifest();
        self.said = Some(files.clone());
        ConfigSync::Manifest { files }
    }

    fn file_message(&self, path: &str) -> Option<ConfigSync> {
        let rel = safe(path)?;
        if let Some(at) = self.state.deleted.get(path) {
            return Some(ConfigSync::File { path: path.to_string(), modified_ms: *at, bytes: None });
        }
        let full = self.shared.join(&rel);
        let meta = std::fs::metadata(&full).ok()?;
        let modified_ms = changed_ms(&meta);
        let bytes = std::fs::read(&full).ok()?;
        Some(ConfigSync::File { path: path.to_string(), modified_ms, bytes: Some(bytes) })
    }

    /// What the other end said, and what to say back.
    pub fn handle(&mut self, message: ConfigSync) -> Vec<ConfigSync> {
        match message {
            ConfigSync::Manifest { files } => {
                let mine: BTreeMap<String, ConfigFile> = self.manifest().into_iter().map(|f| (f.path.clone(), f)).collect();
                let theirs: BTreeMap<&str, &ConfigFile> = files.iter().map(|f| (f.path.as_str(), f)).collect();
                let mut want = Vec::new();
                let mut replies = Vec::new();
                for f in &files {
                    if safe(&f.path).is_none() {
                        continue;
                    }
                    match mine.get(&f.path) {
                        // The same: nothing to do.
                        Some(m) if m.deleted == f.deleted && (f.deleted || m.hash == f.hash) => {}
                        // Newer there: a deletion is taken at once, a file asked for.
                        Some(m) if newer(f, m) => {
                            if f.deleted {
                                self.delete(&f.path, f.modified_ms);
                            } else {
                                want.push(f.path.clone());
                            }
                        }
                        // Newer here: sent.
                        Some(_) => replies.extend(self.file_message(&f.path)),
                        None if f.deleted => {
                            // Never had it: the deletion is remembered, so that it is passed on.
                            self.state.deleted.insert(f.path.clone(), f.modified_ms);
                            self.save_state();
                        }
                        None => want.push(f.path.clone()),
                    }
                }
                // What is here and not there at all.
                for (path, m) in &mine {
                    if !theirs.contains_key(path.as_str()) {
                        replies.extend(if m.deleted { Some(ConfigSync::File { path: path.clone(), modified_ms: m.modified_ms, bytes: None }) } else { self.file_message(path) });
                    }
                }
                if !want.is_empty() {
                    replies.insert(0, ConfigSync::Want { paths: want });
                }
                replies
            }
            ConfigSync::Want { paths } => paths.iter().filter_map(|p| self.file_message(p)).collect(),
            ConfigSync::File { path, modified_ms, bytes } => {
                let Some(rel) = safe(&path) else { return Vec::new() };
                let mine = self.manifest().into_iter().find(|f| f.path == path);
                let incoming = ConfigFile { path: path.clone(), modified_ms, hash: bytes.as_deref().map(hash).unwrap_or(0), deleted: bytes.is_none() };
                if mine.as_ref().is_some_and(|m| !newer(&incoming, m)) {
                    return Vec::new();
                }
                match bytes {
                    None => self.delete(&path, modified_ms),
                    Some(bytes) => {
                        if bytes.len() as u64 > LARGEST {
                            return Vec::new();
                        }
                        let full = self.shared.join(&rel);
                        if let Some(parent) = full.parent() {
                            let _ = std::fs::create_dir_all(parent);
                        }
                        let scratch = full.with_extension("sync.new");
                        let written = std::fs::write(&scratch, &bytes).and_then(|_| {
                            #[cfg(unix)]
                            {
                                use std::os::unix::fs::PermissionsExt;
                                let _ = std::fs::set_permissions(&scratch, std::fs::Permissions::from_mode(0o600));
                            }
                            // The other end's time, so that it is the same version here.
                            let file = std::fs::OpenOptions::new().write(true).open(&scratch)?;
                            file.set_modified(UNIX_EPOCH + std::time::Duration::from_millis(modified_ms))?;
                            drop(file);
                            std::fs::rename(&scratch, &full)
                        });
                        match written {
                            Ok(()) => {
                                log::info!("settings: took {path} from the other end");
                                self.state.deleted.remove(&path);
                                self.state.known.insert(path);
                                self.save_state();
                            }
                            Err(e) => log::warn!("settings: could not write {path}: {e}"),
                        }
                    }
                }
                Vec::new()
            }
        }
    }

    /// Into the bin, and out of the oldest of it what no longer fits.
    fn to_bin(&self, path: &str, file: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.bin)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.bin, std::fs::Permissions::from_mode(0o700));
        }
        let kept = self.bin.join(format!("{}~{}", now_ms(), path.replace('%', "%25").replace('/', "%2F")));
        std::fs::rename(file, &kept)?;
        self.trim_bin();
        Ok(())
    }

    fn trim_bin(&self) {
        let oldest = now_ms().saturating_sub(BIN_DAYS * 24 * 60 * 60 * 1000);
        let mut kept = self.in_bin();
        let mut total: u64 = kept.iter().map(|k| k.bytes).sum();
        kept.sort_by_key(|k| k.deleted_ms);
        for k in kept {
            if k.deleted_ms < oldest || total > BIN_BYTES {
                total = total.saturating_sub(k.bytes);
                let _ = std::fs::remove_file(self.bin.join(&k.name));
            }
        }
    }

    /// What is in the bin, newest first.
    pub fn in_bin(&self) -> Vec<Binned> {
        let mut kept: Vec<Binned> = std::fs::read_dir(&self.bin)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                let (ms, path) = name.split_once('~')?;
                Some(Binned {
                    deleted_ms: ms.parse().ok()?,
                    path: path.replace("%2F", "/").replace("%25", "%"),
                    bytes: entry.metadata().ok()?.len(),
                    name,
                })
            })
            .collect();
        kept.sort_by_key(|k| std::cmp::Reverse(k.deleted_ms));
        kept
    }

    /// Put the newest copies of every file deleted at or after `since_ms` back, or only those whose
    /// path starts with `prefix`, and give them the time now: so they are the newest version on
    /// every machine, and the deletion is undone there too. Says how many came back.
    pub fn restore(&mut self, since_ms: u64, prefix: &str) -> usize {
        let mut seen = BTreeSet::new();
        let mut back = 0;
        for k in self.in_bin() {
            if k.deleted_ms < since_ms || !k.path.starts_with(prefix) || !seen.insert(k.path.clone()) {
                continue;
            }
            let Some(rel) = safe(&k.path) else { continue };
            let full = self.shared.join(rel);
            if full.exists() {
                continue;
            }
            if let Some(parent) = full.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if std::fs::copy(self.bin.join(&k.name), &full).is_ok() {
                // A copy may keep the old time, which the deletion would beat.
                if let Ok(file) = std::fs::OpenOptions::new().write(true).open(&full) {
                    let _ = file.set_modified(SystemTime::now());
                }
                self.state.deleted.remove(&k.path);
                self.state.known.insert(k.path.clone());
                back += 1;
            }
        }
        self.save_state();
        back
    }

    fn delete(&mut self, path: &str, at: u64) {
        if let Some(rel) = safe(path) {
            let file = self.shared.join(rel);
            if file.is_file() {
                match self.to_bin(path, &file) {
                    Ok(()) => log::info!("settings: {path} was deleted at the other end; a copy is in the bin"),
                    Err(e) => {
                        log::warn!("settings: {path} was deleted at the other end, and could not be kept: {e}");
                        let _ = std::fs::remove_file(&file);
                    }
                }
            }
            self.state.known.remove(path);
            self.state.deleted.insert(path.to_string(), at);
            self.save_state();
        }
    }
}

/// Whether `a` is a newer version than `b`: later, or at the same moment the larger hash, so
/// that both ends make the same choice.
fn newer(a: &ConfigFile, b: &ConfigFile) -> bool {
    (a.modified_ms, a.hash) > (b.modified_ms, b.hash)
}
