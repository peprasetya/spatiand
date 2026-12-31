//! Which machines this host has met.
//!
//! ```text
//! spatiand-host --fingerprint       # what this host is
//! spatiand-host --pair              # open pairing for two minutes, and show the code to type
//! spatiand-host --trust <60 hex>    # trust one by name
//! spatiand-host --paired            # who is trusted
//! spatiand-host --forget <its name> # and undo it
//! ```
//!
//! **Pairing is a code shown here and typed on the device.** `--pair` opens a window and prints
//! a fresh six-digit code; the person types it on the device, and the two prove to each other
//! that they know it, with both certificates bound into the proof (see
//! `spatiand_stream::pairing`). Nothing asks the person here to say yes, and the code never
//! crosses the network.
//!
//! It used to be the other way round: the device showed a code worked out from both
//! certificates and the person here answered y/N. That trusted whoever connected first and
//! was answered yes -- and anybody can work that code out, so a device showing it proved
//! nothing. Being able to run `--pair` proves who you are *here*; it says nothing about which
//! device connected in the meantime, and a paired device is written into the owner's roster,
//! where the person's key and data follow it. Typing the code is what proves the device is the
//! one in your hand.
//!
//! **A window rather than a permanent invitation.** `--pair` admits one device and closes, so a
//! host is never left standing open. Two minutes is long enough to put a headset on; three
//! wrong codes close it early (`spatiand_stream::pairing::ATTEMPTS`).

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use spatiand_stream::Fingerprint;
use spatiand_sync::roster::Entry;

/// How long `--pair` waits for a session to appear.
pub const PAIRING_WINDOW: std::time::Duration = spatiand_stream::pairing::WINDOW;

/// The machines allowed to connect.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Paired {
    trusted: BTreeSet<String>,
}

impl Paired {
    pub fn path() -> PathBuf {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("spatiand-host").join("paired")
    }

    /// Read the list, or an empty one.
    ///
    /// Empty means *nobody*, and a host with an empty list serves nothing. That is the correct
    /// default: a machine that has never been paired has no way to know who ought to be
    /// allowed, and guessing from an address range is how people end up trusting a phone
    /// tether's carrier network.
    pub fn load(path: &Path) -> Paired {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let mut trusted = BTreeSet::new();
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            match line.parse::<Fingerprint>() {
                Ok(_) => {
                    trusted.insert(line.to_lowercase());
                }
                Err(e) => log::warn!("{}: ignoring {line}: {e}", path.display()),
            }
        }
        Paired { trusted }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut text = String::from("# Sessions this host will serve. One fingerprint per line.\n");
        for fingerprint in &self.trusted {
            text.push_str(fingerprint);
            text.push('\n');
        }
        std::fs::write(path, text)
    }

    pub fn fingerprints(&self) -> Vec<Fingerprint> {
        self.trusted
            .iter()
            .filter_map(|text| text.parse().ok())
            .collect()
    }

    pub fn is_empty(&self) -> bool {
        self.trusted.is_empty()
    }

    pub fn contains(&self, fingerprint: &Fingerprint) -> bool {
        self.trusted.contains(&fingerprint.to_string())
    }

    /// Add one. Says whether it was new, so pairing twice can say so rather than look like it
    /// did something.
    pub fn trust(&mut self, fingerprint: &Fingerprint) -> bool {
        self.trusted.insert(fingerprint.to_string())
    }

    /// Remove whichever entry starts with `prefix` — the short form is what gets printed, and
    /// retyping sixty-four characters to undo something is its own kind of mistake.
    ///
    /// A prefix matching more than one is refused rather than guessed at.
    pub fn forget(&mut self, prefix: &str) -> Result<String, String> {
        let prefix = prefix.trim().to_lowercase();
        if prefix.len() < 4 {
            return Err("give at least four characters, or the wrong machine goes".into());
        }
        let matches: Vec<String> = self
            .trusted
            .iter()
            .filter(|f| f.starts_with(&prefix))
            .cloned()
            .collect();
        match matches.len() {
            0 => Err(format!("nothing paired here starts with {prefix}")),
            1 => {
                self.trusted.remove(&matches[0]);
                Ok(matches[0].clone())
            }
            n => Err(format!("{n} paired machines start with {prefix}")),
        }
    }
}

/// **Who was paired here, and since when the list of the owner's devices has it**, or not yet: `disk` puts it there
/// after, and the list is read by a thread of its own. One read before that says of a device that was removed, and has
/// just been paired again, that it is removed: it was taken off again here, and hung up on.
#[derive(Default)]
pub struct JustPaired(HashMap<Fingerprint, Option<u64>>);

impl JustPaired {
    /// It is let in now, and will be on the list.
    pub fn paired(&mut self, who: Fingerprint) {
        self.0.insert(who, None);
    }

    /// It is on the list, from then on; or it could not be put there, and what the list says of it holds.
    pub fn listed(&mut self, who: Fingerprint, at: Option<u64>) {
        match at {
            Some(_) => self.0.insert(who, at),
            None => self.0.remove(&who),
        };
    }

    /// The list, as it is with those on it: a removal does not count against a later pairing, as in the list itself.
    pub fn on(&self, mut list: Vec<Entry>) -> Vec<Entry> {
        for entry in list.iter_mut().filter(|entry| entry.removed()) {
            let paired = entry.fp.parse().ok().and_then(|who: Fingerprint| self.0.get(&who));
            if paired.is_some_and(|at| at.is_none_or(|at| at > entry.removed_ms)) {
                entry.removed_ms = 0;
            }
        }
        list
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_read_before_a_pairing_does_not_take_it_back() {
        let dir = std::env::temp_dir().join(format!("spatiand-just-paired-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let roster = spatiand_sync::roster::Roster::open(&dir.join("apps"), &dir.join("local"));
        let (who, other) = (fingerprint(0xab), fingerprint(0x01));
        let off = |list: Vec<Entry>, who: Fingerprint| list.iter().any(|e| e.fp == who.to_string() && e.removed());
        for (who, name) in [(who, "phone"), (other, "deck")] {
            roster.note(&who.to_string(), name, "", true);
            roster.remove(name).unwrap();
        }
        let before = roster.all();
        let mut just = JustPaired::default();
        assert!(off(just.on(before.clone()), who));
        // Paired again: the disk has not got to it yet; and it has, and the older list comes only then.
        just.paired(who);
        assert!(!off(just.on(before.clone()), who), "taken off again by the list from before");
        just.listed(who, roster.pair(&who.to_string(), "", ""));
        assert!(!off(just.on(before.clone()), who), "taken off again by the list from before");
        assert!(!off(roster.all(), who));
        assert!(off(just.on(before.clone()), other), "of another that list still holds");
        // Removed again after that it is, by the list as it is then.
        roster.remove("phone").unwrap();
        assert!(off(just.on(roster.all()), who));
        // One that could not be put on the list is what the list says.
        just.paired(other);
        just.listed(other, None);
        assert!(off(just.on(before), other));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn fingerprint(byte: u8) -> Fingerprint {
        Fingerprint([byte; 32])
    }

    #[test]
    fn a_host_that_has_never_been_paired_trusts_nobody() {
        let paired = Paired::load(Path::new("/nonexistent/spatiand/paired"));
        assert!(paired.is_empty());
        assert!(paired.fingerprints().is_empty());
    }

    #[test]
    fn what_is_trusted_survives_a_trip_through_the_file() {
        let path = std::env::temp_dir().join(format!("spatiand-paired-{}", std::process::id()));
        let mut paired = Paired::default();
        assert!(paired.trust(&fingerprint(0xab)));
        assert!(!paired.trust(&fingerprint(0xab)), "the second time adds nothing");
        paired.trust(&fingerprint(0x01));
        paired.save(&path).unwrap();

        let back = Paired::load(&path);
        assert!(back.contains(&fingerprint(0xab)));
        assert!(back.contains(&fingerprint(0x01)));
        assert!(!back.contains(&fingerprint(0x02)));
        assert_eq!(back.fingerprints().len(), 2);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_line_that_is_not_a_fingerprint_is_skipped_not_fatal() {
        let path = std::env::temp_dir().join(format!("spatiand-paired-bad-{}", std::process::id()));
        std::fs::write(
            &path,
            format!("# a comment\n\nnot-a-fingerprint\n{}\n", fingerprint(0x7f)),
        )
        .unwrap();
        let paired = Paired::load(&path);
        assert_eq!(paired.fingerprints().len(), 1);
        assert!(paired.contains(&fingerprint(0x7f)));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn forgetting_takes_the_short_form_but_not_an_ambiguous_one() {
        let mut paired = Paired::default();
        paired.trust(&fingerprint(0xab));
        paired.trust(&fingerprint(0x01));
        assert!(paired.forget("ab").is_err(), "too short to be sure");
        assert!(paired.forget("abababab").is_ok());
        assert!(!paired.contains(&fingerprint(0xab)));
        assert!(paired.forget("abababab").is_err(), "and it is gone");
    }

    #[test]
    fn an_ambiguous_prefix_removes_nothing() {
        let mut paired = Paired::default();
        let mut one = [0u8; 32];
        one[0] = 0xaa;
        one[1] = 0xbb;
        let mut two = [0u8; 32];
        two[0] = 0xaa;
        two[1] = 0xbb;
        two[2] = 0x01;
        paired.trust(&Fingerprint(one));
        paired.trust(&Fingerprint(two));
        assert!(paired.forget("aabb").is_err());
        assert_eq!(paired.fingerprints().len(), 2);
    }
}
