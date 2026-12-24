//! Spatiand's applications' settings, kept the same on every paired machine.
//!
//! The folder is `~/.config/spatiand/apps` (`spatiand_app::config`): SpatiReel's servers, the
//! storage service's remotes, where films were left. Whenever two Spatiands are linked -- a
//! session and a host, in either direction, the Mac being both -- they compare what each has
//! and each takes what is newer at the other. Every machine that is ever linked to another
//! therefore ends up with one set of settings, whichever it was changed on.
//!
//! **The newest version of a file wins**, a deletion being a version too: a deleted file is
//! remembered (`~/.config/spatiand/local/sync-state.json`) with when it went, so that the
//! machine that still has it does not hand it back. A file is compared by when it last
//! changed and, at the same moment, by what is in it, so two ends with the same file agree
//! without sending it. A file taken from the other end is written with the other end's time,
//! so that it is not then taken for a newer one here.
//!
//! What is this machine's alone -- tokens a native application is let in with, a device's name
//! to a media server -- is kept in `local/`, which is never sent.

pub mod roster;
mod watched;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use spatiand_stream::{ConfigFile, ConfigSync};

/// Larger than this is not a setting, and is not sent. A pal's figure is one of the settings
/// (`assistant/pals/<pal>/figure.glb`), and at 4 MiB a figure had to be made coarse to travel
/// (the owner, 2026-12-16: "do B, raise the sync limit", then "make the limit 64MB then").
const LARGEST: u64 = 64 << 20;

/// A file larger than this travels in pieces of this size ([`ConfigSync::Part`]), each asked for
/// by the end taking it once it has the one before ([`ConfigSync::More`]). It goes down the
/// control stream in order with everything else said there, keys and the pointer among them:
/// one piece at a time, they wait behind half a megabyte at most, not the whole file.
const PART: u64 = 512 << 10;

/// A scan that finds this share of what was here gone, of at least [`MANY_GONE`] files, is taken
/// for something wrong here (a folder not mounted, a restored backup) and not as deletions.
const MOST_GONE: f32 = 0.5;
const MANY_GONE: usize = 8;

/// What was deleted here because another machine said so is kept this long, in this much, in
/// `local/sync-bin`: nothing of it is sent anywhere. A whole folder of settings is under a megabyte.
const BIN_DAYS: u64 = 30;
const BIN_BYTES: u64 = 20 << 20;

/// The folder every machine shares, and this machine's own, as `spatiand_app::config` has them.
pub fn default_folders() -> (PathBuf, PathBuf) {
    let root = match std::env::var_os("SPATIAND_APPS_CONFIG") {
        Some(named) => PathBuf::from(named),
        None => std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into())).join(".config"))
            .join("spatiand"),
    };
    (root.join("apps"), root.join("local"))
}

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
    /// What each file was found to hold, by its size and when it last changed: a file is read
    /// and hashed again only when either differs. The folder is looked at every few seconds, and
    /// with figures in it that was tens of megabytes read and hashed each time.
    hashes: BTreeMap<String, (u64, u64, u64)>,
    /// The folder watched for this process (`watched`), and what the last look found with the
    /// count of its changes then: looked at again only once something in it has changed. A link
    /// asks every second or three what has changed, and each time the whole folder was listed.
    watch: bool,
    watched: Option<std::sync::Arc<watched::Watched>>,
    looked: Option<(u64, BTreeMap<String, (u64, u64)>, Vec<String>)>,
    /// How many times the folder was listed: for the tests.
    looks: u64,
    /// Files arriving in pieces: the version, its size, and how much of it is here.
    arriving: BTreeMap<String, Arriving>,
    /// **A hold, for a rig** (`SPATIAND_SYNC_HOLD=<file>`): while that file is there, this end says
    /// nothing and takes nothing ([`Sync::held`]). And whether it was there at the last look.
    hold: Option<PathBuf>,
    was_held: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Arriving {
    modified_ms: u64,
    hash: u64,
    total: u64,
    received: u64,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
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
    name.starts_with('.') || name.ends_with(".new") || name.ends_with(".part") || name.ends_with(".tmp") || name.ends_with('~')
}

impl Sync {
    /// The settings in `shared`, with what is remembered of them in `local`.
    pub fn open(shared: PathBuf, local: PathBuf) -> Sync {
        Sync::open_with(shared, local, true)
    }

    /// `watch`: the folder watched, and listed only once something in it has changed; or
    /// listed at each look, as where it cannot be watched (the tests that write into the folder
    /// and look at once, as no other program does).
    fn open_with(shared: PathBuf, local: PathBuf, watch: bool) -> Sync {
        let _ = std::fs::create_dir_all(&shared);
        let _ = std::fs::create_dir_all(&local);
        let state_path = local.join("sync-state.json");
        let state = std::fs::read_to_string(&state_path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let bin = local.join("sync-bin");
        let watched = if watch { watched::shared(&shared) } else { None };
        let hold = std::env::var_os("SPATIAND_SYNC_HOLD").filter(|h| !h.is_empty()).map(PathBuf::from);
        Sync { shared, bin, state_path, state, said: None, hashes: BTreeMap::new(), arriving: BTreeMap::new(), watch, watched, looked: None, looks: 0, hold, was_held: false }
    }

    /// **Whether this end's sync is held** (`SPATIAND_SYNC_HOLD=<file>`, for a rig: while that file
    /// is there). Held, it says nothing and takes nothing: its first word to a link asks for
    /// nothing, what the other end says is let go, no manifest is said and no file sent ahead --
    /// so that a case can have a file differ on two machines for as long as it needs; the rig's
    /// cases that wrote one on both sides raced the sync, and one kept a chat on a host only by a
    /// name the sync passes over. Once the file has gone, the manifest is said anew at the next look
    /// ([`Sync::changed`]), and the exchange that follows brings both ends to the same files. (Put
    /// it in the shared folder under a name that begins with a dot, which is never carried: its
    /// going is then a change of the folder, which wakes a sync that waits for one.)
    pub fn held(&mut self) -> bool {
        let held = self.hold.as_ref().is_some_and(|hold| hold.exists());
        if held != self.was_held {
            self.was_held = held;
            log::info!("settings: {}", if held { "held: nothing is said or taken until the hold has gone" } else { "the hold has gone: what is here is said anew" });
            if !held {
                self.said = None;
            }
        }
        held
    }

    /// The usual folders.
    pub fn open_default() -> Sync {
        let (shared, local) = default_folders();
        Sync::open(shared, local)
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
    /// What the last look found, if nothing in the folder has changed since (`watched`); where it
    /// cannot be watched, looked at each time, as before.
    fn scan(&mut self) -> (BTreeMap<String, (u64, u64)>, Vec<String>) {
        if self.watch && self.watched.as_ref().is_none_or(|w| w.lost()) {
            // Not watched yet, or the watch lost track (events lost, the folder removed): watched
            // anew if it can be, and looked at.
            self.watched = watched::shared(&self.shared);
            self.looked = None;
        }
        // Counted before the look: a change while it looks is looked at the next time.
        let at = self.watched.as_ref().map(|w| w.changes());
        if let (Some(at), Some((then, found, unsure))) = (at, self.looked.as_ref()) {
            if at == *then {
                return (found.clone(), unsure.clone());
            }
        }
        let (found, unsure) = self.look();
        if let Some(at) = at {
            self.looked = Some((at, found.clone(), unsure.clone()));
        }
        (found, unsure)
    }

    fn look(&mut self) -> (BTreeMap<String, (u64, u64)>, Vec<String>) {
        self.looks += 1;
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
                    let modified = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0);
                    let key = text(&rel_path);
                    if let Some(&(len, at, h)) = self.hashes.get(&key) {
                        if len == meta.len() && at == modified {
                            found.insert(key, (modified, h));
                            continue;
                        }
                    }
                    match std::fs::read(self.shared.join(&rel_path)) {
                        Ok(bytes) => {
                            let h = hash(&bytes);
                            self.hashes.insert(key.clone(), (bytes.len() as u64, modified, h));
                            found.insert(key, (modified, h));
                        }
                        Err(_) => unsure.push(text(&rel_path)),
                    }
                } else if meta.is_file() {
                    unsure.push(text(&rel_path));
                }
            }
        }
        self.hashes.retain(|path, _| found.contains_key(path));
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

    /// The manifest, if it has changed since last said: what a link says every few seconds. With
    /// nothing changed in the folder since the last look, nothing is read or listed (`scan`).
    pub fn changed(&mut self) -> Option<ConfigSync> {
        if self.held() {
            return None;
        }
        let files = self.manifest();
        if self.said.as_ref() == Some(&files) {
            return None;
        }
        self.said = Some(files.clone());
        Some(ConfigSync::Manifest { files })
    }

    /// The manifest, said now whatever was said before: what a link opens with.
    pub fn hello(&mut self) -> ConfigSync {
        // Held: a word that asks for nothing ([`Sync::held`]); the manifest comes once it is not.
        if self.held() {
            return ConfigSync::Want { paths: Vec::new() };
        }
        let files = self.manifest();
        self.said = Some(files.clone());
        ConfigSync::Manifest { files }
    }

    /// The files under the folder `under` ("assistant") changed at or after `since_ms`, each by
    /// its path, its time and as it is sent: to send **ahead of** the next manifest, when the
    /// other end is about to be asked for something that needs them -- a move SpatiPal's mind
    /// made on a host a moment ago, which the device is next asked to show. The other end takes
    /// each as it takes any file, if it is newer than its own.
    pub fn files_since(&mut self, since_ms: u64, under: &str) -> Vec<(String, u64, ConfigSync)> {
        let Some(top) = safe(under).filter(|_| !self.held()) else { return Vec::new() };
        let mut found = Vec::new();
        let mut stack = vec![top];
        while let Some(rel) = stack.pop() {
            let Ok(read) = std::fs::read_dir(self.shared.join(&rel)) else { continue };
            for entry in read.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let Ok(meta) = entry.metadata() else { continue };
                if ignored(&name) {
                    continue;
                }
                let rel_path = rel.join(&name);
                if meta.is_dir() {
                    stack.push(rel_path);
                    continue;
                }
                let modified = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0);
                if !meta.is_file() || meta.len() > LARGEST || modified < since_ms {
                    continue;
                }
                let path = rel_path.to_string_lossy().replace('\\', "/");
                if let Some(message) = self.file_message(&path) {
                    found.push((path, modified, message));
                }
            }
        }
        found.sort_by(|a, b| a.0.cmp(&b.0));
        found
    }

    fn file_message(&mut self, path: &str) -> Option<ConfigSync> {
        let rel = safe(path)?;
        if let Some(at) = self.state.deleted.get(path) {
            return Some(ConfigSync::File { path: path.to_string(), modified_ms: *at, bytes: None });
        }
        let full = self.shared.join(&rel);
        let meta = std::fs::metadata(&full).ok()?;
        let modified_ms = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0);
        if meta.len() > PART {
            // Too large for one message: its first piece, the rest asked for one by one.
            let hash = self.hash_of(path, &full, meta.len(), modified_ms)?;
            return self.part_message(path, &full, modified_ms, hash, meta.len(), 0);
        }
        let bytes = std::fs::read(&full).ok()?;
        Some(ConfigSync::File { path: path.to_string(), modified_ms, bytes: Some(bytes) })
    }

    /// What a file holds, from what was found when it last looked as it does now.
    fn hash_of(&mut self, path: &str, full: &Path, len: u64, modified_ms: u64) -> Option<u64> {
        if let Some(&(l, at, h)) = self.hashes.get(path) {
            if l == len && at == modified_ms {
                return Some(h);
            }
        }
        let bytes = std::fs::read(full).ok()?;
        let h = hash(&bytes);
        self.hashes.insert(path.to_string(), (bytes.len() as u64, modified_ms, h));
        Some(h)
    }

    /// One piece of a file, from `offset`.
    fn part_message(&self, path: &str, full: &Path, modified_ms: u64, hash: u64, total: u64, offset: u64) -> Option<ConfigSync> {
        use std::io::{Read, Seek, SeekFrom};
        let mut file = std::fs::File::open(full).ok()?;
        file.seek(SeekFrom::Start(offset)).ok()?;
        let mut bytes = Vec::with_capacity(PART.min(total.saturating_sub(offset)) as usize);
        file.take(PART).read_to_end(&mut bytes).ok()?;
        Some(ConfigSync::Part { path: path.to_string(), modified_ms, hash, total, offset, bytes })
    }

    /// A piece of a file arriving: kept beside it until it is whole, then put in its place.
    /// Returns what to ask for next.
    fn take_part(&mut self, path: String, modified_ms: u64, hash: u64, total: u64, offset: u64, bytes: Vec<u8>) -> Vec<ConfigSync> {
        use std::io::Write;
        let Some(rel) = safe(&path) else { return Vec::new() };
        if total > LARGEST {
            return Vec::new();
        }
        let full = self.shared.join(&rel);
        let scratch = full.with_extension("sync.part");
        let same = |c: &Arriving| (c.modified_ms, c.hash, c.total) == (modified_ms, hash, total);
        // A piece of this version already here (sent twice: asked for, and offered as well).
        if self.arriving.get(&path).is_some_and(|c| same(c) && offset < c.received) {
            return Vec::new();
        }
        if offset == 0 && !self.arriving.get(&path).is_some_and(|c| same(c)) {
            // Taken only if newer than what is here, as a whole file would be.
            let mine = self.manifest().into_iter().find(|f| f.path == path);
            let incoming = ConfigFile { path: path.clone(), modified_ms, hash, deleted: false };
            if mine.as_ref().is_some_and(|m| !newer(&incoming, m)) {
                return Vec::new();
            }
            if let Some(parent) = full.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if std::fs::write(&scratch, b"").is_err() {
                return Vec::new();
            }
            self.arriving.insert(path.clone(), Arriving { modified_ms, hash, total, received: 0 });
        }
        let Some(coming) = self.arriving.get(&path).copied() else { return Vec::new() };
        if !same(&coming) || coming.received != offset || bytes.is_empty() {
            // A piece missed, or of another version: what there is of it is let go.
            self.arriving.remove(&path);
            let _ = std::fs::remove_file(&scratch);
            return Vec::new();
        }
        let wrote = std::fs::OpenOptions::new().append(true).open(&scratch).and_then(|mut f| f.write_all(&bytes));
        if let Err(e) = wrote {
            log::warn!("settings: could not keep a piece of {path}: {e}");
            self.arriving.remove(&path);
            let _ = std::fs::remove_file(&scratch);
            return Vec::new();
        }
        let received = offset + bytes.len() as u64;
        if received < total {
            self.arriving.insert(path.clone(), Arriving { received, ..coming });
            return vec![ConfigSync::More { path, modified_ms, hash, offset: received }];
        }
        self.arriving.remove(&path);
        let whole = std::fs::read(&scratch).ok().filter(|b| b.len() as u64 == total && hash_matches(b, hash));
        if whole.is_none() {
            log::warn!("settings: {path} did not arrive as it was sent; let go");
            let _ = std::fs::remove_file(&scratch);
            return Vec::new();
        }
        let placed = (|| {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&scratch, std::fs::Permissions::from_mode(0o600));
            }
            let file = std::fs::OpenOptions::new().write(true).open(&scratch)?;
            file.set_modified(UNIX_EPOCH + std::time::Duration::from_millis(modified_ms))?;
            drop(file);
            std::fs::rename(&scratch, &full)
        })();
        match placed {
            Ok(()) => {
                log::info!("settings: took {path} from the other end ({total} bytes, in pieces)");
                self.hashes.insert(path.clone(), (total, modified_ms, hash));
                self.state.deleted.remove(&path);
                self.state.known.insert(path);
                self.save_state();
            }
            Err(e) => log::warn!("settings: could not write {path}: {e}"),
        }
        Vec::new()
    }

    /// What the other end said, and what to say back. Decided on the folder as it is now, not on
    /// the last look ([`Sync::scan`]), and none is kept after: a file another program wrote a
    /// moment ago, whose change the watch has yet to tell, is not overwritten with an older one,
    /// and what this takes or deletes is not then missed -- a file taken, missing from a look made
    /// before, would be taken for one deleted here.
    pub fn handle(&mut self, message: ConfigSync) -> Vec<ConfigSync> {
        // Held: let go; it comes again after the manifest said once the hold has gone.
        if self.held() {
            return Vec::new();
        }
        self.looked = None;
        let replies = self.take(message);
        self.looked = None;
        replies
    }

    fn take(&mut self, message: ConfigSync) -> Vec<ConfigSync> {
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
            ConfigSync::Part { path, modified_ms, hash, total, offset, bytes } => self.take_part(path, modified_ms, hash, total, offset, bytes),
            ConfigSync::More { path, modified_ms, hash, offset } => {
                // The next piece, of the version asked for, if it is still the one here.
                let Some(rel) = safe(&path) else { return Vec::new() };
                let full = self.shared.join(&rel);
                let Ok(meta) = std::fs::metadata(&full) else { return Vec::new() };
                let at = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0);
                if at != modified_ms || offset >= meta.len() || self.hash_of(&path, &full, meta.len(), at) != Some(hash) {
                    return Vec::new();
                }
                self.part_message(&path, &full, modified_ms, hash, meta.len(), offset).into_iter().collect()
            }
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
                                // Known by what it holds already: not read again to be hashed.
                                self.hashes.insert(path.clone(), (bytes.len() as u64, modified_ms, hash(&bytes)));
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
        // Looked at anew: what came back is here now, whatever the watch has told yet.
        self.looked = None;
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
fn hash_matches(bytes: &[u8], h: u64) -> bool {
    hash(bytes) == h
}

fn newer(a: &ConfigFile, b: &ConfigFile) -> bool {
    (a.modified_ms, a.hash) > (b.modified_ms, b.hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn end(name: &str) -> (Sync, PathBuf) {
        let dir = std::env::temp_dir().join(format!("spatiand-sync-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        (Sync::open_with(dir.join("apps"), dir.join("local"), false), dir)
    }

    #[test]
    fn a_figure_travels_and_a_changed_file_is_seen() {
        // A pal's figure of several megabytes is a setting like any other.
        let (mut a, dir_a) = end("figure-a");
        let (mut b, dir_b) = end("figure-b");
        let figure: Vec<u8> = (0..10u32 << 20).map(|i| (i % 251) as u8).collect();
        std::fs::create_dir_all(dir_a.join("apps/assistant/pals/her")).unwrap();
        std::fs::write(dir_a.join("apps/assistant/pals/her/figure.glb"), &figure).unwrap();
        converse(&mut a, &mut b);
        assert_eq!(std::fs::read(dir_b.join("apps/assistant/pals/her/figure.glb")).unwrap(), figure);
        // Looked at again with nothing changed, it is the same; changed, it is seen as changed --
        // its hash remembered by its size and time, not taken for the old one.
        let before = a.manifest();
        assert_eq!(a.manifest(), before);
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(dir_a.join("apps/assistant/pals/her/figure.glb"), b"smaller now").unwrap();
        let after = a.manifest();
        let was = before.iter().find(|f| f.path.ends_with("figure.glb")).unwrap();
        let now = after.iter().find(|f| f.path.ends_with("figure.glb")).unwrap();
        assert_ne!(was.hash, now.hash);
        converse(&mut a, &mut b);
        assert_eq!(std::fs::read(dir_b.join("apps/assistant/pals/her/figure.glb")).unwrap(), b"smaller now");
    }

    #[test]
    fn a_large_file_travels_in_pieces_one_asked_at_a_time() {
        let (mut a, dir_a) = end("pieces-a");
        let (mut b, dir_b) = end("pieces-b");
        let big: Vec<u8> = (0..(3 * PART + 1234) as u32).map(|i| (i % 253) as u8).collect();
        std::fs::write(dir_a.join("apps/big.bin"), &big).unwrap();
        // The first piece is what is sent when it is asked for; each after it only when asked.
        let mut to_b = a.handle(ConfigSync::Want { paths: vec!["big.bin".into()] });
        assert!(matches!(to_b.as_slice(), [ConfigSync::Part { offset: 0, .. }]));
        let mut pieces = 0;
        while let Some(m) = to_b.pop() {
            pieces += 1;
            let asked = b.handle(m);
            assert!(asked.len() <= 1, "one piece asked for at a time");
            for q in asked {
                assert!(matches!(q, ConfigSync::More { .. }));
                to_b.extend(a.handle(q));
            }
        }
        assert_eq!(pieces, 4);
        assert_eq!(std::fs::read(dir_b.join("apps/big.bin")).unwrap(), big);
        assert!(!dir_b.join("apps/big.sync.part").exists(), "nothing left beside it");
        assert_eq!(b.manifest().iter().find(|f| f.path == "big.bin").map(|f| f.hash), Some(hash(&big)));
    }

    #[test]
    fn a_file_changed_while_it_travels_is_not_taken_half() {
        let (mut a, dir_a) = end("changed-a");
        let (mut b, dir_b) = end("changed-b");
        let first: Vec<u8> = vec![1u8; (2 * PART + 10) as usize];
        std::fs::write(dir_a.join("apps/big.bin"), &first).unwrap();
        let part = a.handle(ConfigSync::Want { paths: vec!["big.bin".into()] }).pop().unwrap();
        let more = b.handle(part).pop().unwrap();
        // Changed at the sending end before the next piece is asked for.
        std::thread::sleep(std::time::Duration::from_millis(20));
        let second: Vec<u8> = vec![2u8; (2 * PART + 99) as usize];
        std::fs::write(dir_a.join("apps/big.bin"), &second).unwrap();
        assert!(a.handle(more).is_empty(), "no piece of another version");
        assert!(!dir_b.join("apps/big.bin").exists());
        // The next look brings the new one, whole.
        converse(&mut a, &mut b);
        assert_eq!(std::fs::read(dir_b.join("apps/big.bin")).unwrap(), second);
    }

    #[test]
    fn a_file_too_large_to_send_is_not_a_deletion() {
        let (mut a, dir) = end("large");
        let file = dir.join("apps/grown.json");
        std::fs::write(&file, b"small").unwrap();
        a.manifest();
        std::fs::write(&file, vec![0u8; (LARGEST + 1) as usize]).unwrap();
        let files = a.manifest();
        assert!(files.iter().all(|f| !f.deleted), "it would have been deleted on every machine");
    }

    #[test]
    fn most_of_the_folder_gone_at_once_is_no_deletion() {
        let (mut a, dir) = end("most");
        for i in 0..10 {
            std::fs::write(dir.join(format!("apps/{i}.json")), b"x").unwrap();
        }
        a.manifest();
        for i in 0..9 {
            std::fs::remove_file(dir.join(format!("apps/{i}.json"))).unwrap();
        }
        assert!(a.manifest().iter().all(|f| !f.deleted), "a folder not mounted would delete everywhere");
        // One gone, on purpose, still is.
        let (mut b, dir) = end("one");
        for i in 0..10 {
            std::fs::write(dir.join(format!("apps/{i}.json")), b"x").unwrap();
        }
        b.manifest();
        std::fs::remove_file(dir.join("apps/3.json")).unwrap();
        assert_eq!(b.manifest().iter().filter(|f| f.deleted).count(), 1);
    }

    #[test]
    fn a_deletion_from_elsewhere_can_be_undone_everywhere() {
        let (mut a, dir_a) = end("bin-a");
        let (mut b, dir_b) = end("bin-b");
        std::fs::create_dir_all(dir_a.join("apps/some")).unwrap();
        std::fs::write(dir_a.join("apps/some/thing.json"), b"precious").unwrap();
        converse(&mut a, &mut b);
        assert!(dir_b.join("apps/some/thing.json").exists());
        // A deletion is timed to the millisecond it is noticed in, and at the very millisecond
        // the file was written the file is the newer of the two: as fast as this test runs
        // on a warm machine, which failed it about every other run.
        std::thread::sleep(std::time::Duration::from_millis(3));
        std::fs::remove_file(dir_a.join("apps/some/thing.json")).unwrap();
        converse(&mut a, &mut b);
        assert!(!dir_b.join("apps/some/thing.json").exists());
        let kept = b.in_bin();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].path, "some/thing.json");
        assert_eq!(b.restore(0, ""), 1);
        std::thread::sleep(std::time::Duration::from_millis(5));
        converse(&mut a, &mut b);
        assert_eq!(std::fs::read(dir_a.join("apps/some/thing.json")).unwrap(), b"precious");
    }

    #[test]
    fn the_bin_keeps_to_its_size() {
        let (a, dir) = end("trim");
        std::fs::create_dir_all(&a.bin).unwrap();
        let old = now_ms() - (BIN_DAYS + 1) * 24 * 60 * 60 * 1000;
        std::fs::write(a.bin.join(format!("{old}~old.json")), b"x").unwrap();
        std::fs::write(a.bin.join(format!("{}~big.json", now_ms() - 5)), vec![0u8; (BIN_BYTES + 1) as usize]).unwrap();
        std::fs::write(dir.join("apps/new.json"), b"y").unwrap();
        a.to_bin("new.json", &dir.join("apps/new.json")).unwrap();
        let names: Vec<String> = a.in_bin().into_iter().map(|k| k.path).collect();
        assert_eq!(names, vec!["new.json"], "too old and too much go; the newest stays");
    }

    /// Let two ends talk until neither has anything to say.
    /// **A held end says nothing and takes nothing, and says everything once it is not**
    /// (`SPATIAND_SYNC_HOLD`, for a rig): a host keeps a chat the device has not got, the device a
    /// setting the host has not, for as long as the hold is there -- nothing of either goes, not
    /// even ahead of a manifest, and what the other end says is let go. The hold gone, the next
    /// look says the manifest anew, nothing having changed, and both ends come to the same files.
    #[test]
    fn a_held_end_says_and_takes_nothing_and_says_everything_once_it_is_not() {
        let (mut host, dir_host) = end("held-host");
        let (mut device, dir_device) = end("held-device");
        let hold = dir_host.join("apps/.sync-hold");
        host.hold = Some(hold.clone());
        write_at(&dir_host, "assistant/chats/trip.json", "{\"id\":\"trip\"}", now_ms() - 5_000);
        write_at(&dir_device, "ai.json", "{\"hemera\":\"here\"}", now_ms() - 5_000);
        std::fs::write(&hold, b"").unwrap();
        // Held: its first word asks for nothing, it says nothing and sends nothing ahead...
        assert_eq!(host.hello(), ConfigSync::Want { paths: Vec::new() });
        assert_eq!(host.changed(), None);
        assert!(host.files_since(0, "assistant").is_empty());
        // ...and what the other end says, whole files among it, is let go.
        let said = device.hello();
        assert!(host.handle(said).is_empty());
        assert!(host.handle(ConfigSync::File { path: "ai.json".into(), modified_ms: now_ms(), bytes: Some(b"{}".to_vec()) }).is_empty());
        converse(&mut host, &mut device);
        assert!(!dir_device.join("apps/assistant/chats/trip.json").exists(), "the chat went while held");
        assert!(!dir_host.join("apps/ai.json").exists(), "a file was taken while held");
        // The hold gone: the manifest said anew, nothing having changed, and the two the same.
        std::fs::remove_file(&hold).unwrap();
        let mut to_device: Vec<ConfigSync> = host.changed().into_iter().collect();
        assert!(matches!(to_device.as_slice(), [ConfigSync::Manifest { .. }]), "{to_device:?}");
        for _ in 0..10 {
            let back: Vec<ConfigSync> = to_device.drain(..).flat_map(|m| device.handle(m)).collect();
            to_device = back.into_iter().flat_map(|m| host.handle(m)).collect();
        }
        assert_eq!(std::fs::read_to_string(dir_device.join("apps/assistant/chats/trip.json")).unwrap(), "{\"id\":\"trip\"}");
        assert_eq!(std::fs::read_to_string(dir_host.join("apps/ai.json")).unwrap(), "{\"hemera\":\"here\"}");
        // (The hold itself, a name with a dot, is never carried.)
        assert!(!dir_device.join("apps/.sync-hold").exists());
    }

    fn converse(a: &mut Sync, b: &mut Sync) {
        let mut to_b = vec![a.hello()];
        let mut to_a = vec![b.hello()];
        // A large file is a piece a round.
        for _ in 0..400 {
            let mut next_a = Vec::new();
            for m in to_b.drain(..) {
                next_a.extend(b.handle(m));
            }
            let mut next_b = Vec::new();
            for m in to_a.drain(..) {
                next_b.extend(a.handle(m));
            }
            to_a = next_a;
            to_b = next_b;
            if to_a.is_empty() && to_b.is_empty() {
                break;
            }
        }
    }

    fn write_at(dir: &Path, path: &str, text: &str, ms: u64) {
        let full = dir.join("apps").join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(&full, text).unwrap();
        let f = std::fs::OpenOptions::new().write(true).open(&full).unwrap();
        f.set_modified(UNIX_EPOCH + std::time::Duration::from_millis(ms)).unwrap();
    }

    /// The next manifest that says something changed, as a link asks for one: within `within`.
    fn change_said(sync: &mut Sync, within: std::time::Duration) -> Option<Vec<ConfigFile>> {
        let until = std::time::Instant::now() + within;
        while std::time::Instant::now() < until {
            if let Some(ConfigSync::Manifest { files }) = sync.changed() {
                return Some(files);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        None
    }

    /// The folder watched, as every link's sync has it: listed once while nothing in it changes,
    /// however often a link asks; a file another program writes there -- the room's card keeping
    /// the AI settings, written beside and renamed over -- said once its change is told, at once;
    /// what this end takes from the other in its next manifest at once and not taken for deleted;
    /// and the folder removed and made again, watched anew.
    #[test]
    fn the_folder_is_listed_only_after_something_in_it_changed() {
        use std::time::{Duration, Instant};
        let dir = std::env::temp_dir().join(format!("spatiand-sync-{}-watched", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("apps/assistant")).unwrap();
        std::fs::write(dir.join("apps/ai.json"), b"{}").unwrap();
        let mut a = Sync::open(dir.join("apps"), dir.join("local"));
        assert!(a.watched.is_some(), "the folder is watched");
        assert!(a.changed().is_some(), "the first manifest");
        let listed = a.looks;
        for _ in 0..20 {
            assert!(a.changed().is_none());
            std::thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(a.looks, listed, "listed again with nothing changed");
        std::fs::write(dir.join("apps/ai.json.new"), b"{\"hemera\":\"elsewhere\"}").unwrap();
        let written = Instant::now();
        std::fs::rename(dir.join("apps/ai.json.new"), dir.join("apps/ai.json")).unwrap();
        let files = change_said(&mut a, Duration::from_secs(3)).expect("the change said");
        assert!(written.elapsed() < Duration::from_secs(1), "said {:?} after", written.elapsed());
        let ai = files.iter().find(|f| f.path == "ai.json").expect("ai.json");
        assert_eq!(ai.hash, hash(b"{\"hemera\":\"elsewhere\"}"));
        // A pal's file taken from another machine: in the next manifest at once, with that
        // machine's time, and still there -- not taken for a file deleted here.
        let (mut b, dir_b) = end("watched-b");
        write_at(&dir_b, "assistant/pals/p/pal.json", "{\"name\":\"P\"}", 1_700_000_000_000);
        converse(&mut a, &mut b);
        let now = a.manifest();
        let pal = now.iter().find(|f| f.path == "assistant/pals/p/pal.json").expect("taken");
        assert!(!pal.deleted && pal.modified_ms == 1_700_000_000_000, "{pal:?}");
        assert!(!a.state.deleted.contains_key("assistant/pals/p/pal.json"));
        std::thread::sleep(Duration::from_millis(300));
        assert!(!a.manifest().iter().any(|f| f.deleted), "nothing taken for deleted");
        // The whole folder removed and made again (a backup put back): watched anew, and what is
        // in it said.
        let _ = change_said(&mut a, Duration::from_millis(300));
        std::fs::remove_dir_all(dir.join("apps")).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        std::fs::create_dir_all(dir.join("apps")).unwrap();
        std::fs::write(dir.join("apps/remotes.json"), b"[]").unwrap();
        let mut seen = false;
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until && !seen {
            seen = a.manifest().iter().any(|f| f.path == "remotes.json" && !f.deleted);
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(seen, "the folder made again is looked at");
        std::fs::write(dir.join("apps/later.json"), b"{}").unwrap();
        // (Said in a manifest of its own if the folder made again was not said yet: what is asked
        // at once after the write can be listed before the system has told of it.)
        let until = Instant::now() + Duration::from_secs(3);
        let mut said = false;
        while Instant::now() < until && !said {
            said = change_said(&mut a, Duration::from_millis(200)).is_some_and(|files| files.iter().any(|f| f.path == "later.json"));
        }
        assert!(said, "and watched anew");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&dir_b);
    }

    #[test]
    fn two_machines_end_with_the_newest_of_everything() {
        let (mut mac, mac_dir) = end("mac");
        let (mut deck, deck_dir) = end("deck");
        write_at(&mac_dir, "spatireel.json", "mac's servers", 2_000_000);
        write_at(&deck_dir, "spatireel.json", "deck's older servers", 1_000_000);
        write_at(&deck_dir, "storage/remotes.conf", "[drive]", 1_500_000);
        converse(&mut mac, &mut deck);
        for dir in [&mac_dir, &deck_dir] {
            assert_eq!(std::fs::read_to_string(dir.join("apps/spatireel.json")).unwrap(), "mac's servers");
            assert_eq!(std::fs::read_to_string(dir.join("apps/storage/remotes.conf")).unwrap(), "[drive]");
        }
        // And nothing more to say after.
        assert!(mac.handle(deck.hello()).is_empty());
        let _ = std::fs::remove_dir_all(mac_dir);
        let _ = std::fs::remove_dir_all(deck_dir);
    }

    #[test]
    fn a_deletion_travels_and_is_not_handed_back() {
        let (mut mac, mac_dir) = end("mac-del");
        let (mut deck, deck_dir) = end("deck-del");
        write_at(&mac_dir, "old.json", "x", 1_000_000);
        converse(&mut mac, &mut deck);
        assert!(deck_dir.join("apps/old.json").exists());
        std::fs::remove_file(mac_dir.join("apps/old.json")).unwrap();
        converse(&mut mac, &mut deck);
        assert!(!deck_dir.join("apps/old.json").exists());
        assert!(!mac_dir.join("apps/old.json").exists());
        let _ = std::fs::remove_dir_all(mac_dir);
        let _ = std::fs::remove_dir_all(deck_dir);
    }

    #[test]
    fn nothing_outside_the_folder_is_touched() {
        let (mut mac, mac_dir) = end("mac-safe");
        for path in ["../escape", "/etc/passwd", "a/../../b", ""] {
            mac.handle(ConfigSync::File { path: path.into(), modified_ms: u64::MAX / 2, bytes: Some(b"no".to_vec()) });
        }
        assert!(!mac_dir.join("escape").exists());
        assert_eq!(mac.manifest().len(), 0);
        let _ = std::fs::remove_dir_all(mac_dir);
    }
}
