//! Each holder's own copy of which vault it holds. docs/spatikey.md, "2026-12-28: each holder keeps its
//! own vault".
//!
//! `vault.json` and `recovery.json` are one file each in the synced folder, the newest winning. So of
//! two vaults set up apart whose devices are then linked, the newer's took the older's place
//! everywhere, and the older's holders could open nothing any more. A holder therefore keeps, in its
//! own folder, the header of the vault it holds and the record of its recovery code (`own-vault.json`),
//! and goes by them: when the synced `vault.json` names another vault, that one has *arrived*
//! ([`Vault::other`]) and nothing else happens until the person chooses -- to put this one back
//! ([`Vault::put_back`]), or to move to the other with its recovery code (the service's `vault_move`).
//!
//! **Two vaults in one folder.** Entries say by their seal whose they are. Three things do not, and are
//! told apart here:
//!
//! * a change of keys whose `prev` is the vault's first key (`chain/`, [`Rekey::prev`] empty) reads the
//!   same for both vaults. One of this vault's is made by one of its holders, who keeps itself in it: it
//!   has a wrap for a key among those this holder knew (`Own::holders`);
//! * `recovery.json` names no vault. It is taken for this one's only when that can be told
//!   ([`Vault::recovery_vouched`]); until then the copy kept here stands;
//! * a holder's record is this vault's if it is sealed under one of its keys ([`Vault::foreign`]).

use super::*;
use crate::recovery::RecoveryRecord;

/// In the device's own folder, never the synced one.
const OWN: &str = "own-vault.json";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Own {
    v: u32,
    pub(super) header: Header,
    /// The vault's recovery record as this holder last knew it to be.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) recovery: Option<RecoveryRecord>,
    /// The public keys of the vault's holders (this one's among them) when it was last opened here.
    #[serde(default)]
    pub(super) holders: Vec<String>,
}

/// The copy kept in `local`, while this device holds the vault it is of: its half (`touch-id.json`)
/// says which. One left by a half since let go, or by a move broken off before it was written, is not
/// this device's vault.
pub(super) fn read(local: &Path) -> Option<Own> {
    let own = read_json::<Own>(&local.join(OWN)).filter(|own| own.v == 1 && own.header.v == 1 && is_hex(&own.header.id, 16))?;
    let touch = read_json::<TouchId>(&local.join("touch-id.json"))?;
    (touch.vault == own.header.id).then_some(own)
}

impl Vault {
    /// The vault the synced folder names, when it is not the one this device holds: set up apart, on a
    /// device linked since.
    pub fn other(&self) -> Option<Header> {
        read_header(&self.shared).ok().filter(|header| header.id != self.header.id)
    }

    pub(super) fn own(&self) -> Option<Own> {
        read(&self.local).filter(|own| own.header.id == self.header.id)
    }

    /// Keep this device's copy, if it holds this vault and has none: the first time a build that keeps
    /// one looks at a vault it has held, or once a holder has added it.
    pub fn keep_own(&self) -> Result<(), String> {
        if self.touch_id().is_none() || self.own().is_some() {
            return Ok(());
        }
        self.set_own(self.recovery_file())
    }

    /// Keep this device's copy, with `recovery` as the vault's recovery record. The copy of another
    /// vault it held before is set aside, not written over: it is all there is left to open that one's
    /// entries with, by its recovery code.
    pub(crate) fn set_own(&self, recovery: Option<RecoveryRecord>) -> Result<(), String> {
        let Some(touch) = self.touch_id() else { return Err("this device does not hold the vault".into()) };
        let mut holders = match self.own() {
            Some(own) => own.holders,
            None => self.touch_devices().into_iter().map(|d| d.public).collect(),
        };
        holders.push(touch.public);
        self.write_own(recovery, holders)
    }

    fn write_own(&self, recovery: Option<RecoveryRecord>, mut holders: Vec<String>) -> Result<(), String> {
        holders.sort();
        holders.dedup();
        let own = Own { v: 1, header: self.header.clone(), recovery, holders };
        let path = self.local.join(OWN);
        match read_json::<Own>(&path) {
            Some(there) if there == own => return Ok(()),
            Some(there) if there.header.id != own.header.id && is_hex(&there.header.id, 16) => {
                let aside = self.local.join(format!("left-vault-{}.json", there.header.id));
                std::fs::rename(&path, &aside).map_err(|e| format!("{}: {e}", aside.display()))?;
                log::info!("spatikey: set the copy of vault {} aside; this device holds vault {} now", there.header.id, own.header.id);
            }
            _ => {}
        }
        write_json(&path, &own)
    }

    /// With the keys in hand, this device's copy brought up to what the vault is now.
    pub(super) fn renew_own(&self, ring: &Ring, me: &str) -> Result<(), String> {
        let Some(touch) = self.touch_id() else { return Ok(()) };
        let mut holders: Vec<String> = self.touch_devices().into_iter().filter(|d| !self.foreign(ring, d)).map(|d| d.public).collect();
        holders.push(touch.public);
        self.write_own(self.recovery_now(ring, me).map(|(record, _)| record), holders)
    }

    /// Whether a holder's record is another vault's: sealed, and not under a key of this one's.
    pub(crate) fn foreign(&self, ring: &Ring, device: &TouchDevice) -> bool {
        if device.seal.is_empty() {
            return false;
        }
        match ring.by(&device.key) {
            Some(keys) => !keys.signed(&rekey::holder_text(self.id(), &device.key, device), &device.seal),
            None => !self.descends(&device.key, &ring.head().id),
        }
    }

    /// [`Vault::foreign`] with the key itself. A key that is not the vault's says nothing.
    pub fn is_foreign(&self, key: &VaultKey, device: &TouchDevice) -> bool {
        self.ring(key).is_ok_and(|ring| self.foreign(&ring, device))
    }

    /// The holders as they can be told with no key in hand: while another vault's records are in the
    /// folder too, those this device knew.
    pub fn holders_known(&self) -> Vec<TouchDevice> {
        let mut devices = self.touch_devices();
        if !self.known.is_empty() && self.other().is_some() {
            devices.retain(|d| self.known.contains(&d.public));
        }
        devices
    }

    /// Whether a change of keys that follows from the vault's first key is this vault's, as far as this
    /// device can tell: it has a wrap for a holder it knew.
    pub(super) fn of_this_vault(&self, change: &Rekey) -> bool {
        self.known.is_empty() || change.holders.iter().any(|h| self.known.contains(&h.public))
    }

    /// `recovery.json`, when it is this vault's for certain, for its newest key: it names a change of
    /// keys only this vault has; or the synced folder names this vault and has no holder of another's.
    /// (The synchroniser sends a folder's files by name: another vault's `devices/` are there before its
    /// `recovery.json`, and its `vault.json` after both.)
    pub(super) fn recovery_vouched(&self, ring: &Ring, me: &str) -> Option<RecoveryRecord> {
        let head = &ring.head().id;
        let file = self.recovery_file().filter(|file| file.key == *head)?;
        let alone = || {
            self.other().is_none() && !self.touch_devices().iter().any(|d| !d.device.eq_ignore_ascii_case(me) && self.foreign(ring, d))
        };
        (!head.is_empty() || alone()).then_some(file)
    }

    /// The vault's recovery record for its newest key as far as this device can tell, and whether it is
    /// sure of it. Not sure: `recovery.json` is another than the copy kept here, and may be a code made
    /// since on another of this vault's holders, or another vault's.
    pub(super) fn recovery_now(&self, ring: &Ring, me: &str) -> Option<(RecoveryRecord, bool)> {
        if let Some(file) = self.recovery_vouched(ring, me) {
            return Some((file, true));
        }
        let head = &ring.head().id;
        let file = self.recovery_file().filter(|file| file.key == *head);
        if let Some(own) = self.own().and_then(|own| own.recovery).filter(|own| own.key == *head) {
            let sure = self.other().is_some() || file.is_none_or(|file| file == own);
            return Some((own, sure));
        }
        match head.as_str() {
            "" => file.map(|file| (file, false)),
            id => self.rekey_record(id).and_then(|change| change.recovery).map(|record| (record, true)),
        }
    }

    /// Put this vault back in the synced folder, to travel to every linked device in place of the other
    /// that arrived: its recovery record, then its header, in the order the synchroniser sends them. No
    /// entry is touched. `key` is one of its keys, so that what is put back is a vault this device opens.
    pub fn put_back(&self, key: &VaultKey, me: &str) -> Result<(), String> {
        let ring = self.ring(key)?;
        if let Some((recovery, _)) = self.recovery_now(&ring, me) {
            write_json(&self.shared.join("recovery.json"), &recovery)?;
        }
        let bytes = serde_json::to_vec(&self.header).map_err(|e| e.to_string())?;
        write_synced(&self.shared.join("vault.json"), &bytes).map_err(|e| format!("could not write vault.json: {e}"))
    }
}

#[cfg(test)]
#[path = "own_tests.rs"]
mod tests;
