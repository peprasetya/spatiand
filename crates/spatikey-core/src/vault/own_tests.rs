//! What a holder's own copy says while the synced folder has another vault's files among its own, with
//! holders whose sensors are software P-256 keys.

use super::*;

/// Argon2id's least: quick enough for a debug build.
const TINY: (u32, u32, u32) = (8, 1, 1);

struct Holder {
    fp: String,
    public: String,
}

impl Holder {
    fn new(n: u8) -> Holder {
        let secret = crate::recovery::random_key();
        let public = p256::elliptic_curve::sec1::ToSec1Point::to_sec1_point(&secret.public_key(), false).as_bytes().to_vec();
        Holder { fp: format!("{n:02x}").repeat(32), public: b64::encode(&public) }
    }

    /// Its record in the vault, sealed as the holder that adds it seals it.
    fn record(&self, vault: &Vault, key: &VaultKey) -> TouchDevice {
        let wrapped = b64::encode(&crate::holders::wrap(key, &b64::decode(&self.public).unwrap()).unwrap());
        let kind = crate::holders::MAC.to_string();
        let mut record = TouchDevice { device: self.fp.clone(), name: "a Mac".into(), kind, public: self.public.clone(), wrapped, added: 1, ..TouchDevice::default() };
        vault.seal_holder(key, &mut record).unwrap();
        record
    }

    /// It holds the vault, from its own folder's side as well.
    fn holds(&self, vault: &Vault, key: &VaultKey) {
        let record = self.record(vault, key);
        vault.set_touch_id(&TouchId { vault: String::new(), public: self.public.clone(), blob: "YmxvYg==".into(), wrapped: record.wrapped.clone() }).unwrap();
        vault.add_touch_device(&record).unwrap();
        vault.settle(key, &self.fp).unwrap();
    }
}

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let dir = std::env::temp_dir().join(format!("spatikey-own-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Folder(dir)
    }

    fn open(&self, device: &str) -> Vault {
        Vault::open(&self.0.join("apps"), &self.0.join(device)).unwrap()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn kept(vault: &Vault) -> RecoveryRecord {
    vault.own().unwrap().recovery.unwrap()
}

/// A code made on another holder of the vault is the vault's, and the copy here follows it; the code
/// before opens nothing, by the copy no more than by the folder.
#[test]
fn a_recovery_code_made_on_another_holder_is_followed() {
    let folder = Folder::new("follow");
    let (vault, key) = Vault::create(&folder.0.join("apps"), &folder.0.join("a"), "0a0a0a0a").unwrap();
    let (a, b) = (Holder::new(10), Holder::new(11));
    a.holds(&vault, &key);
    b.holds(&folder.open("b"), &key);
    let first = vault.set_recovery_with(&key, TINY).unwrap();
    assert_eq!(kept(&folder.open("a")), folder.open("a").recovery_file().unwrap());
    let second = folder.open("b").set_recovery_with(&key, TINY).unwrap();
    // The copy is behind, and no way round the change.
    let here = folder.open("a");
    assert_ne!(Some(kept(&here)), here.recovery_file());
    assert_eq!(here.recover(&first).unwrap_err(), crate::recovery::WRONG_CODE);
    assert_eq!(here.recover(&second).unwrap().bytes(), key.bytes());
    here.settle(&key, &a.fp).unwrap();
    assert_eq!(Some(kept(&here)), here.recovery_file());
    assert!(!here.removal_makes_new_code(&key, &a.fp));
}

/// `recovery.json` with another vault's holder in the folder, and `vault.json` naming this one: another
/// vault half arrived, or a code made since on this vault's other holder. It cannot be told, so the copy
/// stands, either code is tried, and a removal makes a new code rather than carry the wrong one over.
#[test]
fn a_recovery_record_that_cannot_be_told_is_not_taken_for_this_vaults() {
    let folder = Folder::new("unsure");
    let (vault, key) = Vault::create(&folder.0.join("apps"), &folder.0.join("a"), "0a0a0a0a").unwrap();
    let (a, b, stranger) = (Holder::new(10), Holder::new(11), Holder::new(12));
    a.holds(&vault, &key);
    b.holds(&folder.open("b"), &key);
    let first = vault.set_recovery_with(&key, TINY).unwrap();
    let elsewhere = Folder::new("elsewhere");
    let (other, others_key) = Vault::create(&elsewhere.0.join("apps"), &elsewhere.0.join("c"), "0c0c0c0c").unwrap();
    let record = stranger.record(&other, &others_key);
    vault.add_touch_device(&record).unwrap();
    let here = folder.open("a");
    assert!(here.is_foreign(&key, &record) && !here.is_foreign(&key, &here.touch_device(&b.fp).unwrap()));
    // The record that is there is the copy's: nothing to be unsure of.
    assert!(!here.removal_makes_new_code(&key, &a.fp));

    let second = folder.open("b").set_recovery_with(&key, TINY).unwrap();
    let before = kept(&here);
    here.settle(&key, &a.fp).unwrap();
    assert_eq!(kept(&here), before, "not taken");
    assert_eq!(here.recover(&first).unwrap().bytes(), key.bytes());
    assert_eq!(here.recover(&second).unwrap().bytes(), key.bytes());
    assert!(here.removal_makes_new_code(&key, &a.fp));
    // A code typed with the removal is kept, being one of the two; with none, a new one is made.
    let made = here.rekey(&key, std::slice::from_ref(&b.fp), &a.fp, "0a0a0a0a", RecoveryPlan::Keep(&second), TINY).unwrap();
    assert!(made.recovery_code.is_none());
    here.settle(&made.key, &a.fp).unwrap();
    assert_eq!(here.recover(&second).unwrap().bytes(), made.key.bytes());
    assert_eq!(here.recover(&first).unwrap_err(), crate::recovery::WRONG_CODE);
    // From a change of keys on, the record names it, and is this vault's for certain.
    assert_eq!(kept(&here).key, made.id);
    assert!(!folder.open("a").removal_makes_new_code(&made.key, &a.fp));
}

/// An entry that arrived with the largest version there is can still be changed, and deleted.
#[test]
fn an_entry_of_the_largest_version_is_still_written() {
    let folder = Folder::new("largest");
    let (vault, key) = Vault::create(&folder.0.join("apps"), &folder.0.join("a"), "0a0a0a0a").unwrap();
    let mut entry = Entry { title: "A bank of a test".into(), version: u64::MAX, ..Entry::default() };
    vault.write(&key, &mut entry, "0a0a0a0a").unwrap();
    entry.title = "Another name".into();
    vault.write(&key, &mut entry, "0a0a0a0a").unwrap();
    let read = vault.read(&key, &entry.id).unwrap();
    assert_eq!((read.version, read.title.as_str()), (u64::MAX, "Another name"));
    vault.delete(&key, &entry.id, "0a0a0a0a").unwrap();
    assert!(vault.read(&key, &entry.id).unwrap().deleted);
}
