//! One person's devices, on every machine of theirs: the signed list.
//!
//! Pairing joins a *user* across machines. Paired with any host, a device is paired with all of
//! them; removed on any, it is removed on all. The list is a file per device in the folder that
//! is already shared, `apps/roster/<fingerprint>.json`, carried by the same sync, newest wins, and
//! each machine turns it into what it already had: a host's paired list, a device's hosts.
//!
//! Every entry is signed with the user's key, `apps/roster/user.key`, which travels with the list
//! to whoever is paired, over the pinned links and to nobody else. Removing a device makes a new
//! key, so what it signs afterwards is not believed. It is not proof against a thief who gets
//! there first: whoever has a member's disk can do what a member can, and the owner's shell wins
//! that race (`docs/remove-a-device.md`). Two machines that made keys before they met take the
//! newer, and sign again what they had signed with the old.
//!
//! **A removal is a file of its own**, `<fingerprint>.removed`, because sync keeps whichever copy of
//! a file is newest: a machine that had not heard yet, writing the device's entry again as it
//! signed or filled it in, would otherwise have overwritten the removal with "still a member". Only
//! pairing again, later than the removal, outranks it.

use std::path::{Path, PathBuf};
use std::time::Duration;

use bssl_crypto::ed25519::PrivateKey;
use serde::{Deserialize, Serialize};

const KEY_FILE: &str = "user.key";
const SEEN_FILE: &str = "roster-seen-key";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Its certificate's fingerprint, whole, in lowercase hex.
    pub fp: String,
    /// What it calls itself. Empty until it has said.
    #[serde(default)]
    pub name: String,
    /// Where it can be reached if it is a host, as the device that paired with it dialled it.
    #[serde(default)]
    pub address: String,
    pub added_ms: u64,
    /// When it was removed; 0 while it is a member.
    #[serde(default)]
    pub removed_ms: u64,
    #[serde(default)]
    pub sig: String,
}

/// That a device was removed, and when.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Removal {
    fp: String,
    removed_ms: u64,
    #[serde(default)]
    sig: String,
}

impl Removal {
    fn signed_text(&self) -> String {
        format!("spatiand roster removal 1\n{}\n{}", self.fp, self.removed_ms)
    }
}

impl Entry {
    fn signed_text(&self) -> String {
        format!("spatiand roster 1\n{}\n{}\n{}\n{}\n{}", self.fp, self.name, self.address, self.added_ms, self.removed_ms)
    }

    pub fn removed(&self) -> bool {
        self.removed_ms != 0
    }

    /// What to call it: its name, or the start of its fingerprint.
    pub fn label(&self) -> String {
        if self.name.is_empty() { format!("unnamed {}", &self.fp[..self.fp.len().min(8)]) } else { self.name.clone() }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    let text = text.trim();
    if text.len() % 2 != 0 {
        return None;
    }
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok()).collect()
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn pair_of(seed: &[u8]) -> Option<PrivateKey> {
    Some(PrivateKey::from_seed(seed.try_into().ok()?))
}

fn signed_by(pair: &PrivateKey, text: &str, sig: &[u8]) -> bool {
    sig.try_into().is_ok_and(|sig| pair.to_public().verify(text.as_bytes(), sig).is_ok())
}

fn sign(seed: &[u8], entry: &mut Entry) {
    if let Some(pair) = pair_of(seed) {
        entry.sig = hex(pair.sign(entry.signed_text().as_bytes()).as_ref());
    }
}

fn verifies(seed: &[u8], entry: &Entry) -> bool {
    let (Some(pair), Some(sig)) = (pair_of(seed), unhex(&entry.sig)) else { return false };
    signed_by(&pair, &entry.signed_text(), &sig)
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    crate::write_whole(path, bytes, None)
}

/// What this file of the list's says, or `None` where there is none, or it is no such thing. An error is a disk that fails in this moment, and
/// nothing is to be made of it: a key made anew then was one that nothing had been signed with, and who had just been removed was a member again.
fn read<T>(path: &Path, said: impl Fn(&[u8]) -> Option<T>) -> std::io::Result<Option<T>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(said(&bytes)),
        Err(e) if crate::is_none(&e) => Ok(None),
        Err(e) => Err(e),
    }
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> std::io::Result<Option<T>> {
    read(path, |bytes| serde_json::from_slice(bytes).ok())
}

/// The list as this machine has it.
pub struct Roster {
    dir: PathBuf,
    seen: PathBuf,
}

impl Roster {
    pub fn open(shared: &Path, local: &Path) -> Roster {
        Roster { dir: shared.join("roster"), seen: local.join(SEEN_FILE) }
    }

    pub fn open_default() -> Roster {
        let (shared, local) = crate::default_folders();
        Roster::open(&shared, &local)
    }

    fn entry_path(&self, fp: &str) -> PathBuf {
        self.dir.join(format!("{fp}.json"))
    }

    fn read_seed(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
        read(path, |bytes| unhex(std::str::from_utf8(bytes).ok()?).filter(|s| s.len() == 32))
    }

    fn new_seed() -> Vec<u8> {
        bssl_crypto::rand_array::<32>().to_vec()
    }

    fn keep_key(&self, seed: &[u8]) -> std::io::Result<()> {
        write_private(&self.dir.join(KEY_FILE), hex(seed).as_bytes())
    }

    /// **Whether this device is off the list**, by what is in the shared folder now: for whoever is about to say
    /// something to it. (What [`Roster::watch`] tells comes a moment after.)
    pub fn is_removed(shared: &Path, fp: &str) -> bool {
        let roster = Roster { dir: shared.join("roster"), seen: PathBuf::new() };
        let fp = fp.trim().to_lowercase();
        if !roster.dir.join(format!("{fp}.removed")).is_file() {
            return false;
        }
        let Ok(Some(seed)) = Self::read_seed(&roster.dir.join(KEY_FILE)) else { return false };
        let entry = read_json::<Entry>(&roster.entry_path(&fp)).ok().flatten().filter(|e| verifies(&seed, e));
        roster.removed_at(&seed, &fp, entry.map_or(0, |e| e.added_ms)).is_ok_and(|at| at.is_some())
    }

    /// All the files of this kind.
    fn on_disk<T: serde::de::DeserializeOwned>(&self, kind: &str, fp: impl Fn(&T) -> &str) -> std::io::Result<Vec<T>> {
        let files = match std::fs::read_dir(&self.dir) {
            Err(e) if crate::is_none(&e) => return Ok(Vec::new()),
            files => files?,
        };
        let mut all = Vec::new();
        for file in files {
            let path = file?.path();
            if path.extension().is_some_and(|e| e == kind) {
                all.extend(read_json::<T>(&path)?.filter(|its| !fp(its).is_empty() && fp(its).bytes().all(|b| b.is_ascii_hexdigit())));
            }
        }
        Ok(all)
    }

    fn entries_on_disk(&self) -> std::io::Result<Vec<Entry>> {
        self.on_disk("json", |e: &Entry| &e.fp)
    }

    fn removals_on_disk(&self) -> std::io::Result<Vec<Removal>> {
        self.on_disk("removed", |r: &Removal| &r.fp)
    }

    fn write_removal(&self, seed: &[u8], mut removal: Removal) -> std::io::Result<()> {
        let pair = pair_of(seed).ok_or(std::io::ErrorKind::InvalidInput)?;
        removal.sig = hex(pair.sign(removal.signed_text().as_bytes()).as_ref());
        write_private(&self.dir.join(format!("{}.removed", removal.fp)), &serde_json::to_vec_pretty(&removal)?)
    }

    /// Whether this removal was signed with this key.
    fn removal_verifies(seed: &[u8], removal: &Removal) -> bool {
        let (Some(pair), Some(sig)) = (pair_of(seed), unhex(&removal.sig)) else { return false };
        signed_by(&pair, &removal.signed_text(), &sig)
    }

    /// When this device was removed, if it was and has not been paired since.
    fn removed_at(&self, seed: &[u8], fp: &str, added_ms: u64) -> std::io::Result<Option<u64>> {
        let removal = read_json::<Removal>(&self.dir.join(format!("{fp}.removed")))?;
        Ok(removal.filter(|removal| Self::removal_verifies(seed, removal) && removal.removed_ms >= added_ms).map(|removal| removal.removed_ms))
    }

    fn write(&self, seed: &[u8], mut entry: Entry) -> std::io::Result<()> {
        sign(seed, &mut entry);
        let path = self.entry_path(&entry.fp);
        if read_json::<Entry>(&path)?.is_some_and(|old| old == entry) {
            return Ok(());
        }
        write_private(&path, &serde_json::to_vec_pretty(&entry)?).inspect_err(|e| log::warn!("roster: could not write {}: {e}", path.display()))
    }

    /// The key, made if there is none; and what was signed with the key before, signed again.
    fn settle(&self) -> std::io::Result<Vec<u8>> {
        let seed = match Self::read_seed(&self.dir.join(KEY_FILE))? {
            Some(seed) => seed,
            None => {
                let seed = Self::new_seed();
                self.keep_key(&seed)?;
                seed
            }
        };
        let seen = Self::read_seed(&self.seen)?;
        if let Some(old) = seen.as_ref().filter(|old| **old != seed) {
            // (The key before is forgotten only once nothing is signed with it alone: that would be on no list any more.)
            for entry in self.entries_on_disk()? {
                if !verifies(&seed, &entry) && verifies(old, &entry) {
                    self.write(&seed, entry)?;
                }
            }
            for removal in self.removals_on_disk()? {
                if !Self::removal_verifies(&seed, &removal) && Self::removal_verifies(old, &removal) {
                    self.write_removal(&seed, removal)?;
                }
            }
        }
        if seen.as_ref() != Some(&seed) {
            let _ = write_private(&self.seen, hex(&seed).as_bytes());
        }
        Ok(seed)
    }

    /// Everyone, the removed too; only what is signed with the key this machine holds. Sorted by name.
    pub fn all(&self) -> Vec<Entry> {
        self.list().unwrap_or_else(|e| {
            log::warn!("roster: {}: {e}", self.dir.display());
            Vec::new()
        })
    }

    /// The same, or why it cannot be said now.
    fn list(&self) -> std::io::Result<Vec<Entry>> {
        let seed = self.settle()?;
        let mut entries: Vec<Entry> = self
            .entries_on_disk()?
            .into_iter()
            .filter(|e| {
                let good = verifies(&seed, e);
                if !good {
                    log::debug!("roster: {} is not signed with this key yet", &e.fp[..e.fp.len().min(8)]);
                }
                good
            })
            .collect();
        for e in &mut entries {
            if let Some(at) = self.removed_at(&seed, &e.fp, e.added_ms)? {
                e.removed_ms = at;
            }
        }
        // Removed, with its entry out of date or never seen here: still removed.
        for r in self.removals_on_disk()? {
            if Self::removal_verifies(&seed, &r) && !entries.iter().any(|e| e.fp == r.fp) {
                entries.push(Entry { fp: r.fp, removed_ms: r.removed_ms, ..Entry::default() });
            }
        }
        entries.sort_by_key(|e| (e.removed(), e.label().to_lowercase()));
        Ok(entries)
    }

    /// A member this machine knows of. A removed one stays removed; what is already known of one
    /// stays as it is, except what it says of itself (`own`).
    pub fn note(&self, fp: &str, name: &str, address: &str, own: bool) {
        let fp = fp.trim().to_lowercase();
        if fp.is_empty() || !fp.bytes().all(|b| b.is_ascii_hexdigit()) {
            return;
        }
        if let Err(e) = self.noted(&fp, name, address, own) {
            log::warn!("roster: {} could not be noted: {e}", &fp[..fp.len().min(8)]);
        }
    }

    fn noted(&self, fp: &str, name: &str, address: &str, own: bool) -> std::io::Result<()> {
        let seed = self.settle()?;
        let on_disk = read_json::<Entry>(&self.entry_path(fp))?;
        // Signed with a key not here yet: not this machine's to write over.
        if on_disk.as_ref().is_some_and(|e| !verifies(&seed, e)) {
            return Ok(());
        }
        let old_added = on_disk.as_ref().map_or(0, |e| e.added_ms);
        if self.removed_at(&seed, fp, old_added)?.is_some() {
            return Ok(());
        }
        let mut entry = match on_disk {
            Some(old) if old.removed() => return Ok(()),
            Some(old) => old,
            None => Entry { fp: fp.to_string(), added_ms: now_ms(), ..Entry::default() },
        };
        if !name.is_empty() && (own || entry.name.is_empty()) {
            entry.name = name.to_string();
        }
        if !address.is_empty() && entry.address.is_empty() {
            entry.address = address.to_string();
        }
        self.write(&seed, entry)
    }

    /// Paired, by the owner, now: a member again even if it was removed. When that was, as the list has it (`added_ms`),
    /// or `None` where it could not be put there.
    pub fn pair(&self, fp: &str, name: &str, address: &str) -> Option<u64> {
        self.paired(&fp.trim().to_lowercase(), name, address).inspect_err(|e| log::warn!("roster: a pairing could not be noted: {e}")).ok()
    }

    fn paired(&self, fp: &str, name: &str, address: &str) -> std::io::Result<u64> {
        let seed = self.settle()?;
        let mut entry = read_json::<Entry>(&self.entry_path(fp))?.filter(|e| verifies(&seed, e)).unwrap_or_else(|| Entry { fp: fp.to_string(), ..Entry::default() });
        entry.removed_ms = 0;
        // After its removal, even one of this same millisecond: a removal counts against a pairing
        // that is not later than it.
        entry.added_ms = now_ms().max(self.removed_at(&seed, fp, 0)?.map_or(0, |at| at + 1));
        if !name.is_empty() {
            entry.name = name.to_string();
        }
        if !address.is_empty() {
            entry.address = address.to_string();
        }
        let added_ms = entry.added_ms;
        self.write(&seed, entry)?;
        Ok(added_ms)
    }

    /// The one member that `which` means. People know their devices by name: its whole name, then
    /// part of one; and for a device that has none, the start of its fingerprint.
    fn find(&self, which: &str) -> Result<Entry, String> {
        let which = which.trim().to_lowercase();
        if which.is_empty() {
            return Err("say which device: --devices lists them".into());
        }
        let members: Vec<Entry> = self.all().into_iter().filter(|e| !e.removed()).collect();
        let tries: [&dyn Fn(&Entry) -> bool; 3] = [
            &|e| e.name.to_lowercase() == which,
            &|e| e.name.to_lowercase().contains(&which),
            &|e| which.len() >= 4 && e.fp.starts_with(&which),
        ];
        for matches in tries {
            let found: Vec<&Entry> = members.iter().filter(|e| matches(e)).collect();
            match found[..] {
                [] => continue,
                [one] => return Ok(one.clone()),
                _ => {
                    let names: Vec<String> = found.iter().map(|e| format!("{} ({})", e.label(), &e.fp[..e.fp.len().min(8)])).collect();
                    return Err(format!("{which} could be any of: {}. Say which by the part in brackets", names.join(", ")));
                }
            }
        }
        let names: Vec<String> = members.iter().map(Entry::label).collect();
        Err(format!("no device on the list is called {which}. There are: {}", names.join(", ")))
    }

    /// Take a device off every machine's list, by its name.
    pub fn remove(&self, which: &str) -> Result<Entry, String> {
        let mut entry = self.find(which)?;
        // A new key, and everything signed with it, so what the removed one signs is not. The removal is there before the
        // key is: whoever says the key to other machines finds then who is not to be told it ([`Roster::is_removed`]).
        let seed = Self::new_seed();
        // (After it was paired, whose time may be from a clock ahead of this one: an older removal does not count.)
        entry.removed_ms = now_ms().max(entry.added_ms);
        let removal = Removal { fp: entry.fp.clone(), removed_ms: entry.removed_ms, sig: String::new() };
        self.write_removal(&seed, removal).map_err(|e| format!("could not write that {} is removed: {e}", entry.label()))?;
        if let Err(e) = self.keep_key(&seed) {
            let _ = std::fs::remove_file(self.dir.join(format!("{}.removed", entry.fp)));
            return Err(format!("could not make a new key: {e}"));
        }
        // (What is not signed again now is at the next look.)
        let _ = self.settle().inspect_err(|e| log::warn!("roster: {}: {e}", self.dir.display()));
        crate::names_are_kept(&self.dir);
        Ok(entry)
    }

    /// Keeps the list up on a thread of its own and says when it has changed: read at the start
    /// and again whenever something in its folder changes -- an entry brought by another machine's
    /// sync, a pairing or a removal here -- as the system tells it (`crate::watched`: inotify on
    /// Linux and Android, FSEvents on the Mac), not on a timer. `known` is what this machine already
    /// trusts, which goes on the list: (fingerprint, address), asked for then too. (It was read
    /// every two seconds by each program that keeps it, whatever happened: some ten wakes a second
    /// of the room's and the host's threads, and their reads woke other programs' watchers.)
    ///
    /// What `known` reads is not watched here: every list of trusted machines Spatiand writes
    /// (a pairing, `--trust`) is written with the roster, which wakes this; one changed by hand is
    /// on the list at the next change of it or the next start.
    pub fn watch(known: impl FnMut() -> Vec<(String, String)> + Send + 'static) -> std::sync::mpsc::Receiver<Vec<Entry>> {
        let (shared, local) = crate::default_folders();
        Roster::watch_in(shared, local, known)
    }

    /// [`Roster::watch`], for whoever sleeps: `say` is called on the list's own thread with each list there is, until
    /// it says that nobody is there to hear any more.
    pub fn watch_and_say(known: impl FnMut() -> Vec<(String, String)> + Send + 'static, say: impl FnMut(Vec<Entry>) -> bool + Send + 'static) {
        let (shared, local) = crate::default_folders();
        Roster::watch_and_say_in(shared, local, known, say);
    }

    /// [`Roster::watch`], of the roster in these folders.
    fn watch_in(shared: PathBuf, local: PathBuf, known: impl FnMut() -> Vec<(String, String)> + Send + 'static) -> std::sync::mpsc::Receiver<Vec<Entry>> {
        let (tx, rx) = std::sync::mpsc::channel();
        Roster::watch_and_say_in(shared, local, known, move |entries| tx.send(entries).is_ok());
        rx
    }

    fn watch_and_say_in(
        shared: PathBuf,
        local: PathBuf,
        mut known: impl FnMut() -> Vec<(String, String)> + Send + 'static,
        mut say: impl FnMut(Vec<Entry>) -> bool + Send + 'static,
    ) {
        let run = move || {
            let roster = Roster::open(&shared, &local);
            // Watched before it is read: what changes while it is read is read again. (Made first,
            // as the sync makes it: a machine that has never had a setting has no folder yet.)
            let _ = std::fs::create_dir_all(&shared);
            let mut watched = crate::watched::shared(&shared);
            let mut said: Option<Vec<Entry>> = None;
            loop {
                let at = watched.as_ref().map_or(0, |w| w.roster_changes());
                for (fp, address) in known() {
                    roster.note(&fp, "", &address, false);
                }
                let entries = roster.list();
                let read = entries.is_ok();
                match entries {
                    Ok(entries) if said.as_ref() != Some(&entries) => {
                        if !say(entries.clone()) {
                            return;
                        }
                        said = Some(entries);
                    }
                    Ok(_) => {}
                    Err(e) => log::warn!("roster: {}: {e}", shared.display()),
                }
                match &watched {
                    Some(w) if read => {
                        w.wait_for_roster(at);
                        if w.lost() {
                            watched = crate::watched::shared(&shared);
                        }
                    }
                    // The workaround where the folder cannot be watched (not there yet, or the
                    // system's watches all taken): read every two seconds, as before, and watched
                    // as soon as it can be. Said in the log, by `shared`. And so for as long as it
                    // cannot be read: an empty list told then had everybody hung up on.
                    _ => {
                        std::thread::sleep(Duration::from_secs(2));
                        watched = crate::watched::shared(&shared);
                    }
                }
            }
        };
        if let Err(e) = std::thread::Builder::new().name("roster".into()).spawn(run) {
            log::error!("roster: no thread: {e}");
        }
    }
}

/// `--devices`, `--forget-device <which>`, `--settings-bin` and `--restore-settings [hours] [path]`,
/// the same on every platform. Whether one of them was asked for, having done it.
/// Where a host can be reached, as it says of itself on the owner's list: its machine's name, the
/// first label lowercased (`littleOtter.local` is `littleotter`, which a tailnet's names and a
/// LAN's mDNS both answer to), with the port only when it is not the usual one.
///
/// Without this a host's address was only ever what a device that paired with it had dialled, so
/// a host nobody had dialled -- a Mac turned into a host after its owner's devices were paired
/// elsewhere -- was on every device's list with nowhere to reach it, and no device offered it.
/// [`Roster::note`] keeps an address already known: one a device dialled stands.
pub fn host_address(machine_name: &str, port: u16) -> String {
    let name = machine_name.trim().split('.').next().unwrap_or("").to_lowercase();
    if name.is_empty() || name == "localhost" {
        return String::new();
    }
    if port == spatiand_stream::link::DEFAULT_PORT {
        name
    } else {
        format!("{name}:{port}")
    }
}

pub fn command_line(args: &[String]) -> bool {
    let after = |flag: &str| args.iter().position(|a| a == flag).map(|i| args[i + 1..].to_vec());
    if args.iter().any(|a| a == "--devices") {
        let entries = Roster::open_default().all();
        if entries.is_empty() {
            println!("no devices on the list yet");
        }
        for e in entries {
            let state = if e.removed() { "removed" } else { "member" };
            println!("{:<24} {state:8} {}{}", e.label(), &e.fp[..e.fp.len().min(8)], if e.address.is_empty() { String::new() } else { format!("  {}", e.address) });
        }
        return true;
    }
    if let Some(rest) = after("--forget-device") {
        let Some(which) = rest.first() else {
            eprintln!("--forget-device <its name>; --devices lists them");
            std::process::exit(2);
        };
        match Roster::open_default().remove(which) {
            Ok(e) => println!("removed {} ({}) from this machine's list; it leaves every other machine as they sync", e.label(), e.fp),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        return true;
    }
    if args.iter().any(|a| a == "--settings-bin") {
        let kept = crate::Sync::open_default().in_bin();
        if kept.is_empty() {
            println!("nothing has been deleted here by another machine");
        }
        let now = now_ms();
        for k in kept {
            println!("{:>6.1} h ago  {:>8} bytes  {}", now.saturating_sub(k.deleted_ms) as f64 / 3_600_000.0, k.bytes, k.path);
        }
        return true;
    }
    if let Some(rest) = after("--restore-settings") {
        let hours: u64 = rest.first().and_then(|h| h.parse().ok()).unwrap_or(24 * 30);
        let prefix = rest.get(1).map(String::as_str).unwrap_or("");
        let since = now_ms().saturating_sub(hours * 3_600_000);
        let back = crate::Sync::open_default().restore(since, prefix);
        println!("{back} file(s) put back; they reach the other machines as they sync");
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "aa00000000000000000000000000000000000000000000000000000000000000";
    const B: &str = "bb00000000000000000000000000000000000000000000000000000000000000";

    #[test]
    fn a_host_says_where_it_is_by_its_machine_name() {
        assert_eq!(host_address("littleOtter.local", 47600), "littleotter");
        assert_eq!(host_address("deepmagpie\n", 47600), "deepmagpie");
        assert_eq!(host_address("darkphoenix.tail26824f.ts.net", 47601), "darkphoenix:47601");
        assert_eq!(host_address("", 47600), "", "no name, no address: one a device dials stands");
        assert_eq!(host_address("localhost", 47600), "");
    }

    /// (Taken away when the test ends, passed or failed: `crate::tests::Dir`.)
    fn roster(name: &str) -> (Roster, crate::tests::Dir) {
        let dir = crate::tests::Dir::fresh("spatiand-roster", name);
        (Roster::open(&dir.join("apps"), &dir.join("local")), dir)
    }

    /// What sync does: the newer machine's roster files over the older's.
    fn copy(from: &Path, to: &Path) {
        let (from, to) = (from.join("apps/roster"), to.join("apps/roster"));
        std::fs::create_dir_all(&to).unwrap();
        for file in std::fs::read_dir(from).unwrap().flatten() {
            if file.path().extension().is_some_and(|e| e == "new") {
                continue;
            }
            std::fs::copy(file.path(), to.join(file.file_name())).unwrap();
        }
    }

    /// A made-up roster as this crate wrote it on aws-lc-rs (2026-12-29, at 16711136): its signatures
    /// are taken, and the ones made now are the same to the byte -- so a machine of before takes ours.
    #[test]
    fn a_roster_signed_by_the_library_before_is_known() {
        let seed = unhex("9219605668bd9d932e116853534484927724f51d8af84ad97f662c90615bc3d5").unwrap();
        let mut entry: Entry = serde_json::from_str(&format!(
            r#"{{"fp": "{}", "name": "Steam Deck é", "address": "", "added_ms": 1798517217614, "removed_ms": 0,
                "sig": "b00cddeb3c3596298d12260e568c47bd98c99bc0fa4b76a44da1711b196a3c2a351c28128ca9e6ddc762ac5cd99e1be09ffd344655659285d74b66a7d16f9e0c"}}"#,
            "b2".repeat(32)
        ))
        .unwrap();
        let was = entry.sig.clone();
        assert!(verifies(&seed, &entry));
        sign(&seed, &mut entry);
        assert_eq!(entry.sig, was);
        let removal: Removal = serde_json::from_str(&format!(
            r#"{{"fp": "{}", "removed_ms": 1798517217657,
                "sig": "39c4c85ad4a503987c073734decf1cfa5f5b2ab4ae58001610c913ec482214892c255e64b17d403bbee7c429e6f6a971454a38001bd0eec7c2e08a67bd18cb0f"}}"#,
            "c3".repeat(32)
        ))
        .unwrap();
        assert!(Roster::removal_verifies(&seed, &removal));
        // Not for another device, nor for another time, nor by another key; nor what is no signature.
        assert!(!Roster::removal_verifies(&seed, &Removal { removed_ms: 1, ..removal.clone() }));
        assert!(!verifies(&seed, &Entry { name: "Steam Deck".into(), ..entry.clone() }));
        assert!(!verifies(&[1; 32], &entry) && !verifies(&seed[..31], &entry));
        for sig in ["", "00", &was[2..], &format!("{was}00")] {
            assert!(!verifies(&seed, &Entry { sig: sig.to_string(), ..entry.clone() }));
        }
    }

    #[test]
    fn what_a_device_says_of_itself_fills_in_what_a_host_knew() {
        let (r, _dir) = roster("fill");
        r.note(A, "", "", false);
        assert_eq!(r.all()[0].label(), "unnamed aa000000");
        r.note(A, "Steam Deck", "", true);
        r.note(A, "someone else's word", "deepmagpie:47600", false);
        let e = &r.all()[0];
        assert_eq!((e.name.as_str(), e.address.as_str()), ("Steam Deck", "deepmagpie:47600"));
    }

    #[test]
    fn an_entry_not_signed_with_the_key_is_not_believed() {
        let (r, dir) = roster("forged");
        r.note(A, "ok", "", true);
        let forged = Entry { fp: B.into(), name: "planted".into(), added_ms: 1, sig: "00".repeat(64), ..Entry::default() };
        std::fs::write(dir.join(format!("apps/roster/{B}.json")), serde_json::to_vec(&forged).unwrap()).unwrap();
        let path = dir.join(format!("apps/roster/{A}.json"));
        let mut edited: Entry = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(r.all().len(), 1, "the planted one");
        edited.name = "changed on the way".into();
        std::fs::write(&path, serde_json::to_vec(&edited).unwrap()).unwrap();
        assert!(r.all().is_empty(), "the edited one");
    }

    #[test]
    fn a_removal_reaches_the_other_machine_and_stays() {
        let (a, dir_a) = roster("rm-a");
        let (b, dir_b) = roster("rm-b");
        a.note(A, "deck", "", true);
        a.note(B, "beam", "", true);
        copy(&dir_a, &dir_b);
        assert_eq!(b.all().iter().filter(|e| !e.removed()).count(), 2);
        let gone = b.remove("beam").unwrap();
        assert_eq!(gone.fp, B);
        copy(&dir_b, &dir_a);
        let on_a = a.all();
        assert_eq!(on_a.iter().filter(|e| !e.removed()).count(), 1, "the other member, signed again");
        assert!(on_a.iter().any(|e| e.fp == B && e.removed()));
        // Noticed again by a machine that has not caught up: it stays removed.
        a.note(B, "", "", false);
        assert!(a.all().iter().any(|e| e.fp == B && e.removed()));
        // The owner pairing it again brings it back.
        a.pair(B, "beam", "");
        assert!(a.all().iter().any(|e| e.fp == B && !e.removed()));
    }

    /// The list kept up by its folder's events: read once while nothing changes, however long; an
    /// entry another machine's sync brings, and a removal made there, said at once.
    #[test]
    fn the_list_is_read_when_its_folder_changes_and_not_otherwise() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;
        let (here, dir) = roster("watch-here");
        let (there, dir_there) = roster("watch-there");
        here.note(A, "deck", "", true);
        copy(&dir, &dir_there);
        let asked = std::sync::Arc::new(AtomicUsize::new(0));
        let counted = asked.clone();
        let lists = Roster::watch_in(dir.join("apps"), dir.join("local"), move || {
            counted.fetch_add(1, Ordering::SeqCst);
            Vec::new()
        });
        let first = lists.recv_timeout(Duration::from_secs(5)).expect("the list at the start");
        assert_eq!(first.iter().map(|e| e.fp.as_str()).collect::<Vec<_>>(), [A]);
        // (A Mac tells for a while of what was done to the folder just before it was watched: that is over once three seconds
        // bring nothing, which one that looks every two seconds never has.)
        let mut read = asked.load(Ordering::SeqCst);
        if cfg!(target_vendor = "apple") {
            let quiet = (0..10).any(|_| {
                std::thread::sleep(Duration::from_secs(3));
                std::mem::replace(&mut read, asked.load(Ordering::SeqCst)) == read
            });
            assert!(quiet, "read on and on with nothing changed: {read} times");
        } else {
            assert_eq!(read, 1);
        }
        // Nothing changes: nothing is read again (it was, every two seconds).
        std::thread::sleep(Duration::from_millis(4500));
        assert_eq!(asked.load(Ordering::SeqCst), read, "read again with nothing changed");
        assert!(lists.try_recv().is_err());
        // Another machine pairs a device, and its sync brings the entry here. (How soon it is said is the disk's and this
        // computer's too; that nothing but the change has it read is what was seen above.)
        there.note(B, "beam", "", true);
        copy(&dir_there, &dir);
        let now = lists.recv_timeout(Duration::from_secs(20)).expect("the new entry said");
        assert!(now.iter().any(|e| e.fp == B && !e.removed()));
        // Removed there, which signs everything again with a new key: said here at once too.
        std::thread::sleep(Duration::from_millis(400));
        there.remove("beam").unwrap();
        copy(&dir_there, &dir);
        let mut last = None;
        while let Ok(list) = lists.recv_timeout(Duration::from_secs(20)) {
            let removed = list.iter().any(|e| e.fp == B && e.removed());
            last = Some(list);
            if removed {
                break;
            }
        }
        assert!(last.is_some_and(|l| l.iter().any(|e| e.fp == B && e.removed())), "the removal said");
        drop(lists);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&dir_there);
    }

    /// **A list that cannot be read now is not told as one with nobody on it**, but once it can be: a host hangs up on who is not on it any more.
    #[test]
    fn a_list_that_cannot_be_read_now_is_not_told_as_an_empty_one() {
        use std::time::Duration;
        let (r, dir) = roster("not-now");
        r.note(A, "deck", "", true);
        let (at, away, other) = (dir.join("apps/roster"), dir.join("away"), dir.join("other"));
        std::fs::rename(&at, &away).unwrap();
        // (A link that leads to itself: like a disk that fails, it does not say that there is nothing.)
        std::os::unix::fs::symlink("roster", &at).unwrap();
        let lists = Roster::watch_in(dir.join("apps"), dir.join("local"), Vec::new);
        assert_eq!(lists.recv_timeout(Duration::from_millis(500)).ok(), None, "told while it could not be read");
        std::os::unix::fs::symlink(&away, &other).unwrap();
        std::fs::rename(&other, &at).unwrap();
        let first = lists.recv_timeout(Duration::from_secs(20)).expect("the list, once it can be read");
        assert_eq!(first.iter().map(|e| (e.fp.as_str(), e.removed())).collect::<Vec<_>>(), [(A, false)]);
    }

    /// One that only this machine has ever trusted, in its own list of paired devices, is on the owner's list, and so
    /// can be removed there -- the Mac has no other way to forget one -- and stays removed though that list still has it.
    #[test]
    fn a_device_that_only_this_machine_trusts_is_on_the_list_and_can_be_removed_from_it() {
        let (r, dir) = roster("only-here");
        let lists = Roster::watch_in(dir.join("apps"), dir.join("local"), || vec![(B.into(), String::new())]);
        let wait = || lists.recv_timeout(std::time::Duration::from_secs(5)).expect("the list");
        assert!(wait().iter().any(|e| e.fp == B && !e.removed()));
        assert!(r.all().iter().any(|e| e.fp == B && !e.removed()), "as the Mac's menu reads it");
        r.remove(B).expect("by its fingerprint, as that menu does");
        while !wait().iter().any(|e| e.fp == B && e.removed()) {}
        r.note(B, "", "", false);
        assert!(r.all().iter().any(|e| e.fp == B && e.removed()));
    }

    /// A device paired by a machine whose clock is ahead of this one's can be removed here all the same.
    #[test]
    fn a_device_paired_by_a_clock_ahead_is_removed() {
        let (r, dir) = roster("ahead");
        r.note(A, "deck", "", true);
        let seed = Roster::read_seed(&dir.join("apps/roster/user.key")).unwrap().unwrap();
        r.write(&seed, Entry { fp: B.into(), name: "lost phone".into(), added_ms: now_ms() + 3_600_000, ..Entry::default() }).unwrap();
        r.remove("lost phone").unwrap();
        assert!(r.all().iter().any(|e| e.fp == B && e.removed()), "still a member: {:?}", r.all());
        assert!(Roster::is_removed(&dir.join("apps"), B));
        r.pair(B, "lost phone", "");
        assert!(r.all().iter().any(|e| e.fp == B && !e.removed()), "and paired again it is one");
    }

    #[test]
    fn a_machine_that_has_not_heard_cannot_overwrite_a_removal() {
        let (a, dir_a) = roster("late-a");
        let (b, dir_b) = roster("late-b");
        a.note(A, "deck", "", true);
        a.note(B, "fake", "", true);
        copy(&dir_a, &dir_b);
        b.all();
        // A removes it. Everything of A's reaches B in the worst order: the removal, before the key
        // that signs it. Meanwhile B goes on noting what it trusts, and signing.
        a.remove("fake").unwrap();
        let (from, to) = (dir_a.join("apps/roster"), dir_b.join("apps/roster"));
        std::fs::copy(from.join(format!("{B}.removed")), to.join(format!("{B}.removed"))).unwrap();
        b.note(B, "", "", false);
        assert!(b.all().iter().any(|e| e.fp == B && !e.removed()), "not believed yet: the key has not come");
        std::fs::copy(from.join("user.key"), to.join("user.key")).unwrap();
        b.note(B, "", "", false);
        assert!(b.all().iter().any(|e| e.fp == B && e.removed()), "got {:?}", b.all());
        // And B's copy of the entry, newer than A's, going back to A changes nothing.
        copy(&dir_b, &dir_a);
        assert!(a.all().iter().any(|e| e.fp == B && e.removed()));
    }

    #[test]
    fn what_a_removed_device_signs_afterwards_is_not_believed() {
        let (home, dir_home) = roster("thief-home");
        let (stolen, dir_stolen) = roster("thief-stolen");
        home.note(A, "deck", "", true);
        home.note(B, "stolen", "", true);
        copy(&dir_home, &dir_stolen);
        stolen.all();
        home.remove("stolen").unwrap();
        // It still has the old key, and tries: undoing its removal, adding a friend.
        let mut undo = stolen.all().into_iter().find(|e| e.fp == B).unwrap();
        undo.added_ms = u64::MAX / 2;
        sign(&Roster::read_seed(&dir_stolen.join("apps/roster/user.key")).unwrap().unwrap(), &mut undo);
        std::fs::write(dir_home.join(format!("apps/roster/{B}.json")), serde_json::to_vec(&undo).unwrap()).unwrap();
        let seen = home.all();
        assert!(!seen.iter().any(|e| e.fp == B && !e.removed()), "got {seen:?}");
    }

    #[test]
    fn two_machines_that_made_keys_before_they_met_agree() {
        let (a, dir_a) = roster("keys-a");
        let (b, dir_b) = roster("keys-b");
        a.note(A, "a", "", true);
        b.note(B, "b", "", true);
        // B's key is the newer, and comes to A with everything of B's.
        copy(&dir_b, &dir_a);
        assert_eq!(a.all().len(), 2, "A signed its own again with B's key");
        copy(&dir_a, &dir_b);
        assert_eq!(b.all().len(), 2);
    }

    #[test]
    fn a_device_is_removed_by_what_people_call_it() {
        let (r, _dir) = roster("name");
        r.note(A, "Steam Deck", "", true);
        r.note(B, "Beam Pro", "", true);
        assert_eq!(r.remove("steam deck").unwrap().fp, A, "its name, in any case");
        assert_eq!(r.remove("beam").unwrap().fp, B, "part of it");
    }

    #[test]
    fn a_name_that_could_be_two_devices_removes_neither() {
        let (r, _dir) = roster("two");
        r.note(A, "Paulus's Deck", "", true);
        r.note(B, "Office Deck", "", true);
        let why = r.remove("deck").unwrap_err();
        assert!(why.contains("Paulus's Deck") && why.contains("Office Deck"), "got {why}");
        assert_eq!(r.all().iter().filter(|e| !e.removed()).count(), 2);
        // The whole name is not ambiguous, though a shorter name is inside a longer.
        r.note(A, "Deck", "", true);
        assert_eq!(r.remove("deck").unwrap().fp, A);
    }

    #[test]
    fn one_with_no_name_goes_by_its_fingerprint_and_what_is_not_there_says_what_is() {
        let (r, _dir) = roster("unnamed");
        r.note(A, "", "", false);
        r.note(B, "Beam Pro", "", true);
        assert!(r.remove("aa").is_err(), "too little of a fingerprint");
        let why = r.remove("toaster").unwrap_err();
        assert!(why.contains("Beam Pro") && why.contains("unnamed aa000000"), "got {why}");
        assert_eq!(r.remove("aa00").unwrap().fp, A);
    }
}
