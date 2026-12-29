//! A vault as SpatiKey on aws-lc-rs made it, kept here file by file (tests/before-boringssl), read and
//! written to by this build, on BoringSSL: every machine of a person's shares one vault, and they are not
//! updated at the same moment. It was made on 2026-12-29 by `spatikey-ends make`
//! (examples/spatikey-ends.rs, which says what is in it) built in the tree of 16711136, the last on
//! aws-lc-rs; nothing in it is anybody's. The other way round, what this build makes read by that one, is
//! tools/old-and-new.py's, which has both.

use std::path::{Path, PathBuf};

use bssl_crypto::ec::P256;
use bssl_crypto::ecdsa::PublicKey;

#[path = "../examples/spatikey-ends.rs"]
#[allow(dead_code)]
mod ends;

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for file in std::fs::read_dir(from).unwrap().flatten() {
        let to = to.join(file.file_name());
        if file.path().is_dir() {
            copy(&file.path(), &to);
        } else {
            std::fs::write(&to, std::fs::read(file.path()).unwrap()).unwrap();
        }
    }
}

/// The vault of before in a folder of the test's own, gone with it.
struct Before(PathBuf);

impl Before {
    fn new(name: &str) -> Before {
        let to = std::env::temp_dir().join(format!("spatikey-before-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&to);
        copy(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/before-boringssl"), &to);
        Before(to)
    }

    /// The signature that `read` had the passkey make now, by the key as it was given to the site then.
    fn passkey_signed(&self) -> bool {
        let file = |name: &str| std::fs::read(self.0.join(name)).unwrap();
        let key = PublicKey::<P256>::from_der_subject_public_key_info(&file("passkey.der")).expect("a P-256 key");
        key.verify(&file("signed"), &file("signature")).is_ok()
    }
}

impl Drop for Before {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// By its recovery code, of both versions, and by both holders' keys, over a change of keys: every entry,
/// its codes and its passkey, who holds it, the code not yet shown.
#[test]
fn a_vault_of_before_is_read_whole() {
    let before = Before::new("read");
    let (_, key) = ends::read(&before.0);
    assert!(before.passkey_signed());
    assert_eq!(key.bytes().len(), 32);
}

/// Entries changed and added, the keys changed again, a new recovery code: and read as before.
#[test]
fn a_vault_of_before_is_written_to_and_read_again() {
    let before = Before::new("again");
    ends::again(&before.0);
    let (vault, key) = ends::read(&before.0);
    assert!(vault.entries(&key).unwrap().iter().any(|e| e.title == "added"));
    assert!(before.passkey_signed());
}
