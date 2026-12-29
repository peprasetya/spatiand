//! What SpatiKey keeps and says, so that a build of it can be held against another: a vault made by one
//! is read by the other, a device of one asks a holder of the other. **Made-up secrets only, in a
//! folder made for it, over loopback**; never a real vault.
//!
//! ```text
//! spatikey-ends make  <folder>    a vault with everything in it that is sealed, signed or wrapped
//! spatikey-ends read  <folder>    ...every bit of it read, by the code and by both holders' keys
//! spatikey-ends again <folder>    read, then written to: an entry changed, one added, new keys, a new code
//! spatikey-ends serve <folder>    a holder on this machine's loopback, until it is ended
//! spatikey-ends ask   <folder> <its fingerprint> <its discovery port>    pairs with it, and asks
//! ```
//!
//! `read` leaves a passkey's signature beside the vault (`signature`, `signed`, `passkey.der`) for
//! another library to check. It uses only what the crate has had since 2026-12, so that the same
//! file builds in an older tree: tools/old-and-new.py does that. The fixture of tests/before_boringssl.rs
//! is what `make` made on aws-lc-rs.

use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use p256::elliptic_curve::sec1::ToSec1Point;
use spatiand_stream::Identity;
use spatikey_core::entry::Entry;
use spatikey_core::lan::{self, Lan};
use spatikey_core::recovery::{self, RecoveryRecord};
use spatikey_core::remote::{self, Answers, Asker, Network, Ports};
use spatikey_core::service::ConnId;
use spatikey_core::vault::{RecoveryPlan, TouchDevice, TouchId, Vault, VaultKey};
use spatikey_core::wire::{Device, Envelope, PasskeyCreate, Reply, Request, Who};
use spatikey_core::{b64, holders, totp, webauthn};

const FIRST_KEY: [u8; 32] = [7; 32];
const V1_CODE: &str = "0123456789ABCDEFGHJKMNPQR";
/// Argon2id's least cost: it is not Argon2 that is compared.
const COST: (u32, u32, u32) = (8, 1, 1);
/// The holders, each by its fingerprint and its key's secret: this one, one that stays, one removed.
const ME: (&str, u8) = ("a1", 5);
const STAYS: (&str, u8) = ("b2", 6);
const GOES: (&str, u8) = ("c3", 9);
/// RFC 6238, Appendix B: the shared secrets' text (20, 32 and 64 bytes of it), and a code of each at 59 s
/// and at 20000000000 s.
const DIGITS: &str = "1234567890123456789012345678901234567890123456789012345678901234";
const CODES: [(&str, usize, &str, &str); 3] =
    [("SHA1", 20, "94287082", "65353130"), ("SHA256", 32, "46119246", "77737706"), ("SHA512", 64, "90693936", "47863826")];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        ["make", folder] => make(folder.as_ref()),
        ["read", folder] => drop(read(folder.as_ref())),
        ["again", folder] => again(folder.as_ref()),
        ["serve", folder] => serve(folder.as_ref()),
        ["ask", folder, holder, port] => ask(folder.as_ref(), holder, port.parse().expect("a port")),
        _ => panic!("make, read, again, serve <folder>, or ask <folder> <fingerprint> <port>"),
    }
}

fn secret(of: u8) -> p256::SecretKey {
    p256::SecretKey::from_slice(&[of; 32]).unwrap()
}

fn public(of: u8) -> Vec<u8> {
    secret(of).public_key().to_sec1_point(false).as_bytes().to_vec()
}

/// What a holder's sensor does with its wrap of the vault key: another library's P-256 here, as a Secure
/// Enclave's is.
fn opened(of: u8, wrapped: &str) -> VaultKey {
    let wrapped = b64::decode(wrapped).unwrap();
    let theirs = p256::PublicKey::from_sec1_bytes(&wrapped[..holders::PUBLIC_LEN]).unwrap();
    let shared = p256::ecdh::diffie_hellman(secret(of).to_nonzero_scalar(), theirs.as_affine());
    holders::open_with_shared(shared.raw_secret_bytes(), &public(of), &wrapped).expect("a holder's wrap opens")
}

fn login(algorithm: &str, bytes: usize) -> Entry {
    let secret = data_encoding::BASE32_NOPAD.encode(&DIGITS.as_bytes()[..bytes]);
    let mut code = totp::from_secret(&secret).unwrap();
    code.algorithm = algorithm.into();
    code.digits = 8;
    Entry {
        title: algorithm.into(),
        sites: vec!["example.com".into()],
        username: "someone@example.com".into(),
        password: "a made-up one, é".into(),
        notes: "nobody's".into(),
        totp: Some(code),
        ..Default::default()
    }
}

fn make(folder: &Path) {
    let (shared, local) = (folder.join("shared"), folder.join("local"));
    std::fs::create_dir_all(&local).unwrap();
    let key = VaultKey::from_bytes(&FIRST_KEY).unwrap();
    let vault = Vault::create_with(&shared, &local, "a1a1a1a1", &key).unwrap();
    let wrap = |of: u8| b64::encode(&holders::wrap(&key, &public(of)).unwrap());
    vault.set_touch_id(&TouchId { vault: String::new(), public: b64::encode(&public(ME.1)), blob: String::new(), wrapped: wrap(ME.1) }).unwrap();
    for (fp, of) in [ME, STAYS, GOES] {
        let mut device = TouchDevice {
            device: fp.repeat(32),
            name: format!("holder {of}"),
            kind: if of == STAYS.1 { holders::ANDROID } else { holders::MAC }.into(),
            public: b64::encode(&public(of)),
            wrapped: wrap(of),
            added: 1,
            ..Default::default()
        };
        vault.seal_holder(&key, &mut device).unwrap();
        vault.add_touch_device(&device).unwrap();
    }
    let passkey = webauthn::create(&PasskeyCreate {
        origin: "https://example.com".into(),
        rp_id: "example.com".into(),
        rp_name: "Example".into(),
        user_id: b64::encode_url(b"someone"),
        user_name: "someone".into(),
        user_display: "Someone".into(),
        client_data_hash: b64::encode_url(&[7; 32]),
        exclude: vec![],
        algs: vec![-7],
    })
    .unwrap();
    std::fs::write(folder.join("passkey.der"), b64::decode_url(&passkey.answer.public_key).unwrap()).unwrap();
    for (algorithm, bytes, ..) in CODES {
        let mut entry = login(algorithm, bytes);
        entry.passkey = (algorithm == "SHA1").then(|| passkey.passkey.clone());
        vault.write(&key, &mut entry, "a1a1a1a1").unwrap();
    }
    let v1 = recovery::wrap_with(&key, V1_CODE, vault.id(), COST).unwrap();
    std::fs::write(folder.join("recovery-v1.json"), serde_json::to_vec(&v1).unwrap()).unwrap();
    let code = vault.set_recovery_with(&key, COST).unwrap();
    // A holder removed: new keys, the old one sealed under them, the code wrapped to again, the
    // others' halves made anew, every seal of a change of keys.
    change_keys(&vault, &key, &[GOES.0.repeat(32)], &code, folder);
    println!("made");
}

fn change_keys(vault: &Vault, key: &VaultKey, removed: &[String], code: &str, folder: &Path) {
    let made = vault.rekey(key, removed, &ME.0.repeat(32), "a1a1a1a1", RecoveryPlan::New, COST).expect("new keys");
    assert_eq!(made.left_out, Vec::<String>::new());
    assert!(made.recovery_code.is_none(), "the code goes on opening the vault");
    vault.settle(&made.key, &ME.0.repeat(32)).expect("settled");
    vault.keep_unseen_code(&made.key, code).unwrap();
    std::fs::write(folder.join("code"), code).unwrap();
}

pub fn read(folder: &Path) -> (Vault, VaultKey) {
    let vault = Vault::open(&folder.join("shared"), &folder.join("local")).expect("the vault opens");
    let code = std::fs::read_to_string(folder.join("code")).unwrap();
    let key = vault.recover(&code).expect("its recovery code opens it");
    assert!(vault.recover("1123456789ABCDEFGHJKMNPQR").is_err(), "another code does not");
    assert!(vault.check(&key) && !vault.check(&VaultKey::from_bytes(&[8; 32]).unwrap()));
    assert_ne!(key.bytes(), &FIRST_KEY, "its keys were changed");
    let v1: RecoveryRecord = serde_json::from_slice(&std::fs::read(folder.join("recovery-v1.json")).unwrap()).unwrap();
    assert_eq!(recovery::unwrap(&v1, V1_CODE, vault.id()).expect("a record of the first version").bytes(), &FIRST_KEY);
    assert_eq!(&*vault.unseen_code(&key).expect("the code nobody has seen yet"), &code);

    // By the holders' keys: this one's own half, the other's record; and the one removed is out.
    assert_eq!(opened(ME.1, &vault.half().expect("this holder's half").touch.wrapped).bytes(), key.bytes());
    let devices = vault.touch_devices();
    let of = |fp: &str| devices.iter().find(|d| d.device == fp.repeat(32));
    for (fp, _) in [ME, STAYS] {
        let device = of(fp).expect("a holder");
        assert!(vault.holder_sealed(&key, device), "{fp} was sealed by a holder");
        assert!(!vault.holder_sealed(&key, &TouchDevice { public: b64::encode(&public(1)), ..device.clone() }), "and as it stands");
    }
    assert_eq!(opened(STAYS.1, &of(STAYS.0).unwrap().wrapped).bytes(), key.bytes());
    assert!(of(GOES.0).is_none_or(|d| d.removed));

    let entries = vault.entries(&key).expect("its entries");
    for (algorithm, bytes, at_59, late) in CODES {
        let entry = entries.iter().find(|e| e.title == algorithm).expect("an entry");
        let as_made = login(algorithm, bytes);
        assert_eq!((&entry.sites, &entry.username, &entry.password, &entry.notes), (&as_made.sites, &as_made.username, &as_made.password, &as_made.notes));
        let code = |time| totp::code(entry.totp.as_ref().unwrap(), time).unwrap().0;
        assert_eq!((&code(59)[..], &code(20_000_000_000)[..]), (at_59, late), "RFC 6238's, {algorithm}");
        if let Some(passkey) = &entry.passkey {
            let hash = [9; 32];
            let signed = webauthn::assert(passkey, &hash).expect("the passkey signs");
            let mut text = b64::decode_url(&signed.authenticator_data).unwrap();
            text.extend_from_slice(&hash);
            std::fs::write(folder.join("signed"), text).unwrap();
            std::fs::write(folder.join("signature"), b64::decode_url(&signed.signature).unwrap()).unwrap();
        }
    }
    println!("read: {} entries, {} holders", entries.len(), devices.iter().filter(|d| !d.removed).count());
    (vault, key)
}

pub fn again(folder: &Path) {
    let (vault, key) = read(folder);
    let mut entry = vault.entries(&key).unwrap().into_iter().find(|e| e.title == "SHA256").unwrap();
    let was = entry.password.clone();
    for password in ["another", &was] {
        entry.password = password.into();
        vault.write(&key, &mut entry, "b2b2b2b2").unwrap();
    }
    vault.write(&key, &mut Entry { title: "added".into(), ..Default::default() }, "b2b2b2b2").unwrap();
    let code = vault.set_recovery_with(&key, COST).unwrap();
    change_keys(&vault, &key, &[], &code, folder);
    println!("written to");
}

/// A holder that says yes to everybody, and to every request which one it was.
struct Yes(Mutex<Vec<Device>>);

impl Answers for Yes {
    fn name(&self) -> String {
        "a made-up Mac".into()
    }
    fn allowed(&self) -> Vec<Device> {
        self.0.lock().unwrap().clone()
    }
    fn allow(&self, device: Device) -> Result<(), String> {
        println!("paired with {}", device.name);
        self.0.lock().unwrap().push(device);
        Ok(())
    }
    fn allow_device(&self, name: &str, _fp: &str, code: &str) -> bool {
        println!("{name} shows {code}");
        true
    }
    fn handle(&self, _conn: ConnId, env: Envelope) -> Reply {
        println!("asked by {}", env.who.app);
        Reply::ok(env.id, serde_json::json!({ "to": env.who.app }))
    }
    fn closed(&self, _conn: ConnId) {}
}

/// Loopback as if it were a LAN: nothing goes out.
fn loopback() -> Network {
    let name = if cfg!(target_os = "macos") { "lo0" } else { "lo" };
    let index = lan::index_of(name).expect("a loopback interface");
    Network::fixed(vec![Lan { name: name.into(), index, addr: IpAddr::V4(Ipv4Addr::LOCALHOST), prefix: 8, broadcast: Some(Ipv4Addr::LOCALHOST) }])
}

fn serve(folder: &Path) {
    let identity = Identity::load_or_create(&folder.join("holder")).unwrap();
    let fingerprint = identity.fingerprint();
    let listening = remote::serve_with(Arc::new(Yes(Mutex::new(Vec::new()))), identity, loopback(), Ports { discovery: 0, ask: 0 }).expect("listens");
    println!("serving {fingerprint} {}", listening.ports().discovery);
    loop {
        std::thread::park();
    }
}

fn ask(folder: &Path, holder: &str, port: u16) {
    let identity = Identity::load_or_create(&folder.join("device")).unwrap();
    let local = folder.join("asks");
    std::fs::create_dir_all(&local).unwrap();
    let asker = Asker::with_network(identity, local, "a made-up Deck".into(), loopback(), port);
    let found = asker.find(Duration::from_millis(1500));
    assert!(found.iter().any(|f| f.fp == holder), "the holder answers a broadcast: {found:?}");
    let shown = asker.pair(holder).unwrap_or_else(|r| panic!("the digits: {r:?}"));
    asker.confirm(holder, true).unwrap_or_else(|r| panic!("paired: {r:?}"));
    for n in 0..3 {
        let app = format!("app {n}");
        let reply = asker.call(Envelope { id: n, who: Who { app: app.clone(), device: String::new() }, request: Request::Status });
        assert_eq!(reply.ok, Some(serde_json::json!({ "to": app })), "{:?}", reply.err);
    }
    println!("paired by {} and answered", shown.code);
}
