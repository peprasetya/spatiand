//! Every device with biometrics holds the vault (docs/spatikey.md, "Every device with biometrics
//! holds the vault"): a second holder asked for and added, either one opening the vault, one
//! removed and brought back by the recovery code, a vault set up with one Mac before there were
//! several taken as it is, and a device without biometrics asking whichever holder answers.
//!
//! Each holder's key is a P-256 key in software standing in for the Secure Enclave's or the
//! Keystore's, doing the very ECDH they do: what a holder wraps for another is opened as that
//! other's sensor would open it.

use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};

use p256::elliptic_curve::sec1::ToSec1Point;
use serde::de::DeserializeOwned;
use serde_json::Value;
use spatiand_stream::Identity;
use spatikey_core::hooks::{self, Room, Step, Target};
use spatikey_core::lan::{self, Lan};
use spatikey_core::remote::{self, Asker, Network, Ports};
use spatikey_core::service::{next_conn, ConnId, Guard, Me, Mode, Service};
use spatikey_core::socket::{self, Client};
use spatikey_core::vault::{TouchDevice, TouchId, Vault, VaultKey};
use spatikey_core::wire::*;
use spatikey_core::{b64, holders, Entry, Kind};

/// The room is one for the whole process, and a device asking a holder shows its card there: the
/// tests take turns.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Argon2id at its least cost: the recovery code's derivation, quickly.
const TINY: (u32, u32, u32) = (8, 1, 1);

/// A holder's sensor in software: its key is the blob (as the Secure Enclave's blob or the
/// Keystore alias is), and every unlock does the ECDH the real one does once a finger is given.
struct SoftHolder {
    kind: &'static str,
    unlocks: AtomicUsize,
    reasons: Mutex<Vec<String>>,
    lingers: Mutex<Vec<u64>>,
    notices: Mutex<Vec<String>>,
    /// The sensor cannot be used now (a Mac's lid shut).
    no_touch: AtomicBool,
    /// The person says no.
    refuse: AtomicBool,
}

impl SoftHolder {
    fn new(kind: &'static str) -> Arc<SoftHolder> {
        Arc::new(SoftHolder {
            kind,
            unlocks: AtomicUsize::new(0),
            reasons: Mutex::default(),
            lingers: Mutex::default(),
            notices: Mutex::default(),
            no_touch: AtomicBool::new(false),
            refuse: AtomicBool::new(false),
        })
    }

    fn unlocks(&self) -> usize {
        self.unlocks.load(SeqCst)
    }

    fn last_reason(&self) -> String {
        self.reasons.lock().unwrap().last().cloned().unwrap_or_default()
    }
}

/// What a holder's sensor does with its private key: the ECDH with the wrap's ephemeral key.
fn soft_open(touch: &TouchId) -> Result<VaultKey, String> {
    let secret = p256::SecretKey::from_slice(&b64::decode(&touch.blob)?).map_err(|e| e.to_string())?;
    let wrapped = b64::decode(&touch.wrapped)?;
    let public = b64::decode(&touch.public)?;
    if wrapped.len() != holders::WRAPPED_LEN {
        return Err("not a wrap".into());
    }
    let ephemeral = p256::PublicKey::from_sec1_bytes(&wrapped[..holders::PUBLIC_LEN]).map_err(|e| e.to_string())?;
    let shared = p256::ecdh::diffie_hellman(secret.to_nonzero_scalar(), ephemeral.as_affine());
    holders::open_with_shared(shared.raw_secret_bytes(), &public, &wrapped)
}

impl Guard for SoftHolder {
    fn unlock(&self, reason: &str, touch: &TouchId, linger_secs: u64) -> Result<VaultKey, Refusal> {
        self.unlocks.fetch_add(1, SeqCst);
        self.reasons.lock().unwrap().push(reason.to_string());
        self.lingers.lock().unwrap().push(linger_secs);
        if self.no_touch.load(SeqCst) {
            return Err(Refusal::new(Code::TouchIdUnavailable, "the lid is shut"));
        }
        if self.refuse.load(SeqCst) {
            return Err(Refusal::new(Code::Denied, "the person said no"));
        }
        soft_open(touch).map_err(|e| Refusal::new(Code::FingerprintsChanged, e))
    }

    fn enroll(&self, key: &VaultKey) -> Result<TouchId, Refusal> {
        let mut made = self.make()?;
        made.wrapped = b64::encode(&holders::wrap(key, &b64::decode(&made.public).unwrap()).unwrap());
        Ok(made)
    }

    fn make(&self) -> Result<TouchId, Refusal> {
        let secret = random_key();
        let public = secret.public_key().to_sec1_point(false).as_bytes().to_vec();
        Ok(TouchId { vault: String::new(), public: b64::encode(&public), blob: b64::encode(&secret.to_bytes()), wrapped: String::new() })
    }

    fn kind(&self) -> &'static str {
        self.kind
    }

    fn can_touch(&self) -> bool {
        !self.no_touch.load(SeqCst)
    }

    fn allow_device(&self, _name: &str, _fp: &str, _code: &str) -> bool {
        true
    }

    fn notice(&self, text: &str) {
        self.notices.lock().unwrap().push(text.to_string());
    }
}

/// A folder of this test's own, gone when the test is.
struct Place {
    root: PathBuf,
}

impl Place {
    fn new(name: &str) -> Place {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!("skh-{name}-{}-{}", std::process::id(), NEXT.fetch_add(1, SeqCst)));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Place { root }
    }

    /// The synced folder, the same for every device.
    fn shared(&self) -> PathBuf {
        self.root.join("apps").join("spatikey")
    }

    /// One device's own folder.
    fn local(&self, device: &str) -> PathBuf {
        self.root.join(device).join("local").join("spatikey")
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn ask_from(service: &Service, conn: ConnId, who: Who, request: Request) -> Result<Value, Refusal> {
    let reply = service.handle(conn, Envelope { id: 5, who, request });
    assert_eq!(reply.id, 5);
    reply.into_result()
}

fn ask(service: &Service, conn: ConnId, request: Request) -> Result<Value, Refusal> {
    ask_from(service, conn, Who::default(), request)
}

fn answer<T: DeserializeOwned>(answered: Result<Value, Refusal>) -> T {
    match answered {
        Ok(value) => serde_json::from_value(value).expect("an answer of the documented shape"),
        Err(refusal) => panic!("refused: {refusal}"),
    }
}

fn code(answered: Result<Value, Refusal>) -> Code {
    match answered {
        Ok(value) => panic!("answered {value} where a refusal was expected"),
        Err(refusal) => refusal.code,
    }
}

fn status(service: &Service) -> StatusAnswer {
    answer(ask(service, next_conn(), Request::Status))
}

fn open(service: &Service, conn: ConnId) -> OpenAnswer {
    answer(ask(service, conn, Request::Open))
}

fn login(title: &str, password: &str) -> Entry {
    Entry {
        kind: Kind::Login,
        title: title.into(),
        sites: vec!["example.com".into()],
        username: "paulus".into(),
        password: password.into(),
        ..Entry::default()
    }
}

fn loopback() -> Network {
    let name = if cfg!(any(target_os = "macos", target_os = "ios")) { "lo0" } else { "lo" };
    Network::fixed(vec![Lan {
        name: name.into(),
        index: lan::index_of(name).expect("a loopback interface"),
        addr: IpAddr::V4(Ipv4Addr::LOCALHOST),
        prefix: 8,
        broadcast: Some(Ipv4Addr::LOCALHOST),
    }])
}

/// A device's asking half that is never asked to reach anybody here: no holder is paired with
/// it, and its broadcasts would go to loopback's discard port.
fn idle_asker(identity: &Identity, local: &Path, name: &str) -> Arc<Asker> {
    Arc::new(Asker::with_network(identity.clone(), local.to_path_buf(), name.into(), loopback(), 9))
}

/// One holder and the vault, as `setup` leaves them (the recovery code at the least cost), with
/// its record written as SpatiKey wrote it before there were several holders.
struct First {
    service: Arc<Service>,
    guard: Arc<SoftHolder>,
    identity: Identity,
    key: VaultKey,
    recovery: String,
}

fn first(place: &Place, name: &str) -> First {
    let identity = Identity::new().unwrap();
    let fp = identity.fingerprint().to_string();
    let guard = SoftHolder::new(holders::MAC);
    let (shared, local) = (place.shared(), place.local(name));
    let (vault, key) = Vault::create(&shared, &local, &fp[..8]).unwrap();
    let touch = guard.enroll(&key).unwrap();
    vault.set_touch_id(&touch).unwrap();
    let old_record = serde_json::json!({
        "device": fp, "name": name, "kind": "mac-touch-id", "public": touch.public, "wrapped": touch.wrapped, "added": 1_794_623_429_677u64,
    });
    std::fs::write(shared.join("devices").join(format!("{fp}.json")), serde_json::to_vec_pretty(&old_record).unwrap()).unwrap();
    let recovery = vault.set_recovery_with(&key, TINY).unwrap();
    let service = Service::new(Mode::Approver(guard.clone()), Me { fp, name: name.into() }, shared, local);
    First { service, guard, identity, key, recovery }
}

/// A device with biometrics of its own, which may hold the vault and asks a holder until it does.
struct Next {
    service: Arc<Service>,
    guard: Arc<SoftHolder>,
    identity: Identity,
}

fn next(place: &Place, name: &str, kind: &'static str) -> Next {
    let identity = Identity::new().unwrap();
    let guard = SoftHolder::new(kind);
    let local = place.local(name);
    let me = Me { fp: identity.fingerprint().to_string(), name: name.into() };
    let mode = Mode::Both(guard.clone(), idle_asker(&identity, &local, name));
    let service = Service::new(mode, me, place.shared(), local);
    Next { service, guard, identity }
}

/// `next` asks to be added, and `first` adds it, as their owner would from SpatiKey on each.
fn add(first: &First, next: &Next) {
    add_by(&first.service, next);
}

fn add_by(holder: &Service, next: &Next) {
    let code = answer::<HolderAnswer>(ask(&next.service, next_conn(), Request::HolderRequest { name: String::new() })).code;
    let conn = next_conn();
    let session = open(holder, conn).session;
    let request = Request::HolderApprove { session: session.clone(), fp: next.identity.fingerprint().to_string(), code };
    answer::<Value>(ask(holder, conn, request));
    answer::<Value>(ask(holder, conn, Request::Close { session }));
}

#[test]
fn a_device_with_biometrics_is_added_by_a_holder_and_opens_the_same_vault() {
    let _turn = one_at_a_time();
    let place = Place::new("added");
    let mac = first(&place, "darkPhoenix");
    let phone = next(&place, "Pixel", holders::ANDROID);
    let phone_fp = phone.identity.fingerprint().to_string();

    // The vault has reached the phone, which cannot open it yet.
    let before = status(&phone.service);
    assert!(before.vault && !before.opens_here && before.can_set_up);
    assert_eq!((before.kind.as_str(), before.request_code.as_str()), (holders::ANDROID, ""));
    assert_eq!(before.holders.iter().map(|h| h.name.as_str()).collect::<Vec<_>>(), ["darkPhoenix"]);
    // Until it holds the vault, the phone asks a holder, as the Beam Pro does: none is paired here.
    assert_eq!(code(ask(&phone.service, next_conn(), Request::Open)), Code::NoApprover);

    // It asks to be added: its key made, nothing asked of anybody.
    let asked = answer::<HolderAnswer>(ask(&phone.service, next_conn(), Request::HolderRequest { name: "Pixel 9".into() }));
    assert_eq!(asked.code.len(), 7);
    assert_eq!(phone.guard.unlocks(), 0);
    let again = answer::<HolderAnswer>(ask(&phone.service, next_conn(), Request::HolderRequest { name: String::new() }));
    assert_eq!(again.code, asked.code, "the same request while it waits, with the same digits");
    assert_eq!(status(&phone.service).request_code, asked.code);
    // A device that only asks has no key to make.
    let deck = Service::new(
        Mode::Forwarder(idle_asker(&Identity::new().unwrap(), &place.local("deck"), "Steam Deck")),
        Me { fp: "d0".repeat(32), name: "Steam Deck".into() },
        place.shared(),
        place.local("deck"),
    );
    assert_eq!(code(ask(&deck, next_conn(), Request::HolderRequest { name: String::new() })), Code::NotHere);

    // On the Mac, in SpatiKey: the request, with the digits the phone shows.
    let conn = next_conn();
    let session = open(&mac.service, conn).session;
    let unlocks = mac.guard.unlocks();
    let devices: DevicesAnswer = answer(ask(&mac.service, conn, Request::Devices { session: session.clone() }));
    assert_eq!(devices.requests.len(), 1);
    let request = &devices.requests[0];
    assert_eq!((request.fp.as_str(), request.name.as_str(), request.kind.as_str()), (phone_fp.as_str(), "Pixel 9", holders::ANDROID));
    assert_eq!(request.code, asked.code);
    // Other digits than the phone's: refused before any touch.
    let approve = |code: &str| Request::HolderApprove { session: session.clone(), fp: phone_fp.clone(), code: code.into() };
    let wrong = if asked.code == "000 000" { "000 001" } else { "000 000" };
    assert_eq!(code(ask(&mac.service, conn, approve(wrong))), Code::Denied);
    assert_eq!(mac.guard.unlocks(), unlocks, "no finger is asked for a request that is not the one compared");
    // The person says no on the Mac: nothing is added.
    mac.guard.refuse.store(true, SeqCst);
    assert_eq!(code(ask(&mac.service, conn, approve(&asked.code))), Code::Denied);
    mac.guard.refuse.store(false, SeqCst);
    assert!(!status(&phone.service).opens_here);
    // Yes: a new touch, whatever the session covers, and the vault key wrapped to the phone's key.
    answer::<Value>(ask(&mac.service, conn, approve(&asked.code)));
    assert_eq!(mac.guard.unlocks(), unlocks + 2);
    assert_eq!(mac.guard.last_reason(), "add Pixel 9 to the devices that open SpatiKey");
    assert_eq!(*mac.guard.lingers.lock().unwrap().last().unwrap(), 0, "a touch that covers nothing else");
    let devices: DevicesAnswer = answer(ask(&mac.service, conn, Request::Devices { session: session.clone() }));
    assert!(devices.requests.is_empty());
    assert_eq!(
        devices.holders.iter().map(|h| (h.name.as_str(), h.kind.as_str())).collect::<Vec<_>>(),
        [("darkPhoenix", holders::MAC), ("Pixel 9", holders::ANDROID)]
    );
    assert_eq!(devices.touch_ids.len(), 1, "the old answer's list has the Macs only");
    assert_eq!(code(ask(&mac.service, conn, approve(&asked.code))), Code::NoMatch, "added once");

    // The phone takes its half up from the synced folder, and opens the vault with its own finger.
    let mut entry = login("Example", "hunter2");
    let id = answer::<IdAnswer>(ask(&mac.service, conn, Request::Put { session: session.clone(), entry: entry.clone(), based_on: None })).id;
    let after = status(&phone.service);
    assert!(after.opens_here && after.request_code.is_empty(), "{after:?}");
    let vault = Vault::open(&place.shared(), &place.local("Pixel")).unwrap();
    assert!(vault.pending().is_none() && vault.touch_id().is_some() && vault.askings().is_empty());
    let phone_conn = next_conn();
    let opened = open(&phone.service, phone_conn);
    assert_eq!(phone.guard.unlocks(), 1);
    assert_eq!(opened.entries.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), ["Example"]);
    assert_eq!(*phone.guard.notices.lock().unwrap(), ["Fingerprint on this phone to open SpatiKey", ""]);
    let got: GetAnswer = answer(ask(&phone.service, phone_conn, Request::Get { session: opened.session.clone(), id: id.clone() }));
    assert_eq!(got.entry.password, "hunter2");
    // What the phone saves the Mac reads.
    entry.id = id.clone();
    entry.password = "correct horse".into();
    answer::<IdAnswer>(ask(&phone.service, phone_conn, Request::Put { session: opened.session, entry, based_on: None }));
    let got: GetAnswer = answer(ask(&mac.service, conn, Request::Get { session, id }));
    assert_eq!(got.entry.password, "correct horse");
    // Nothing of the vault key in anything synced.
    for file in walk(&place.shared()) {
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains(&b64::encode(mac.key.bytes())), "{} holds no key in the clear", file.display());
    }
}

#[test]
fn a_holder_removed_lets_go_and_the_recovery_code_brings_it_back() {
    let _turn = one_at_a_time();
    let place = Place::new("removed");
    let mac = first(&place, "darkPhoenix");
    let phone = next(&place, "Pixel", holders::ANDROID);
    let phone_fp = phone.identity.fingerprint().to_string();
    add(&mac, &phone);
    assert!(status(&phone.service).opens_here);

    // Removed from the Mac, with a touch there.
    let conn = next_conn();
    let session = open(&mac.service, conn).session;
    let unlocks = mac.guard.unlocks();
    let forget = |fp: &str| Request::ForgetDevice { session: session.clone(), fp: fp.into(), recovery_code: None };
    assert_eq!(code(ask(&mac.service, conn, forget(&mac.identity.fingerprint().to_string()))), Code::BadRequest);
    mac.guard.refuse.store(true, SeqCst);
    assert_eq!(code(ask(&mac.service, conn, forget(&phone_fp))), Code::Denied);
    mac.guard.refuse.store(false, SeqCst);
    assert!(status(&phone.service).opens_here, "a removal the Mac's owner said no to removes nothing");
    answer::<Value>(ask(&mac.service, conn, forget(&phone_fp)));
    assert_eq!(mac.guard.unlocks(), unlocks + 2);
    assert_eq!(mac.guard.last_reason(), "remove Pixel from the devices that open SpatiKey");

    // The phone sees it is removed and lets its half go: it opens nothing any more.
    let after = status(&phone.service);
    assert!(!after.opens_here && after.can_set_up);
    assert_eq!(after.holders.len(), 1);
    assert!(!place.local("Pixel").join("touch-id.json").exists());
    let unlocks = phone.guard.unlocks();
    assert_eq!(code(ask(&phone.service, next_conn(), Request::Open)), Code::NoApprover, "it asks a holder again, as any device without one");
    assert_eq!(phone.guard.unlocks(), unlocks);

    // The recovery code, typed on the phone, makes it a holder again.
    answer::<Value>(ask(&phone.service, next_conn(), Request::Recover { code: mac.recovery.clone() }));
    assert!(status(&phone.service).opens_here);
    let vault = Vault::open(&place.shared(), &place.local("Pixel")).unwrap();
    let record = vault.touch_device(&phone_fp).unwrap();
    assert!(!record.removed && record.kind == holders::ANDROID && record.by.is_empty());
    open(&phone.service, next_conn());
}

#[test]
fn a_vault_set_up_with_one_mac_is_taken_as_it_is_and_takes_a_second_holder() {
    let _turn = one_at_a_time();
    let place = Place::new("migrated");
    let mac = first(&place, "darkPhoenix");
    let fp = mac.identity.fingerprint().to_string();
    let record_file = place.shared().join("devices").join(format!("{fp}.json"));
    let files_before: Vec<(PathBuf, Vec<u8>)> = walk(&place.root).into_iter().map(|f| (f.clone(), std::fs::read(&f).unwrap())).collect();

    // The Mac as it was: holder #1, opening the vault with its finger, its record left alone.
    let mine = status(&mac.service);
    assert!(mine.vault && mine.opens_here && !mine.can_set_up);
    assert_eq!(
        mine.holders,
        vec![Holder { fp: fp.clone(), name: "darkPhoenix".into(), kind: holders::MAC.into(), added: 1_794_623_429_677 }]
    );
    let conn = next_conn();
    let session = open(&mac.service, conn).session;
    answer::<IdAnswer>(ask(&mac.service, conn, Request::Put { session, entry: login("Example", "hunter2"), based_on: None }));
    for (file, bytes) in &files_before {
        assert_eq!(&std::fs::read(file).unwrap(), bytes, "{} is as it was", file.display());
    }
    // The recovery code is the same code, for the same key.
    let vault = Vault::open(&place.shared(), &place.local("darkPhoenix")).unwrap();
    assert_eq!(vault.recover(&mac.recovery).unwrap().bytes(), mac.key.bytes());

    // A second holder is added to it as to any other.
    let phone = next(&place, "Pixel", holders::ANDROID);
    add(&mac, &phone);
    assert!(status(&phone.service).opens_here);
    assert_eq!(vault.recover(&mac.recovery).unwrap().bytes(), mac.key.bytes(), "the recovery code is untouched");

    // A holder whose record is not in the synced folder (lost, or from before there were
    // records) writes it again from its own half the first time it looks.
    std::fs::remove_file(&record_file).unwrap();
    assert_eq!(status(&mac.service).holders.len(), 2);
    let record: TouchDevice = serde_json::from_slice(&std::fs::read(&record_file).unwrap()).unwrap();
    assert_eq!((record.device.as_str(), record.kind.as_str(), record.removed), (fp.as_str(), holders::MAC, false));
    assert_eq!(record.public, vault.touch_id().unwrap().public);
}

/// The room on the device without biometrics: what its card says.
#[derive(Default)]
struct Glasses {
    said: Mutex<Vec<String>>,
}

impl Room for Glasses {
    fn target(&self) -> Option<Target> {
        None
    }

    fn type_into(&self, _window: u64, _steps: &[Step]) -> Result<(), String> {
        Err("no typing here".into())
    }

    fn notice(&self, text: &str) {
        self.said.lock().unwrap().push(text.to_string());
    }
}

#[test]
fn a_device_without_biometrics_asks_whichever_holder_answers() {
    let _turn = one_at_a_time();
    let place = Place::new("forwarded");
    let mac = first(&place, "darkPhoenix");
    let phone = next(&place, "Pixel", holders::ANDROID);
    add(&mac, &phone);

    // Both holders answer devices on the network (loopback standing in for it, a port each).
    let deck_identity = Identity::new().unwrap();
    let deck_fp = deck_identity.fingerprint().to_string();
    for service in [&mac.service, &phone.service] {
        service.allow(Device { fp: deck_fp.clone(), name: "Steam Deck".into(), added: 0 }).unwrap();
    }
    let any = Ports { discovery: 0, ask: 0 };
    let mac_listening = remote::serve_with(mac.service.clone(), mac.identity.clone(), loopback(), any).unwrap();
    let phone_listening = remote::serve_with(phone.service.clone(), phone.identity.clone(), loopback(), any).unwrap();
    let ports = vec![mac_listening.ports().discovery, phone_listening.ports().discovery];

    // The Deck, paired with both.
    let deck_local = place.local("deck");
    std::fs::create_dir_all(&deck_local).unwrap();
    let approvers = [
        Device { fp: mac.identity.fingerprint().to_string(), name: "darkPhoenix".into(), added: 1 },
        Device { fp: phone.identity.fingerprint().to_string(), name: "Pixel".into(), added: 2 },
    ];
    std::fs::write(deck_local.join("approvers.json"), serde_json::to_vec(&approvers).unwrap()).unwrap();
    let asker = Arc::new(Asker::with_ports(deck_identity, deck_local.clone(), "Steam Deck".into(), loopback(), ports));
    let deck = Service::new(Mode::Forwarder(asker.clone()), Me { fp: deck_fp, name: "Steam Deck".into() }, place.shared(), deck_local);
    let glasses = Arc::new(Glasses::default());
    hooks::set_room(Some(glasses.clone()));
    let said = || std::mem::take(&mut *glasses.said.lock().unwrap());
    let name_of = |fp: &str| if *fp == mac.identity.fingerprint().to_string() { "darkPhoenix" } else { "Pixel" };
    let guard_of = |fp: &str| if *fp == mac.identity.fingerprint().to_string() { mac.guard.clone() } else { phone.guard.clone() };

    // Whichever answers first is asked, and the card in the glasses names it.
    let status: StatusAnswer = answer(ask(&deck, next_conn(), Request::Status));
    assert!(status.approvers.iter().all(|a| a.near) && status.approvers.len() == 2, "{status:?}");
    assert_eq!(status.holders.len(), 2);
    let opened = open(&deck, next_conn());
    assert!(opened.entries.is_empty());
    let asked = asker.last().expect("a holder answered");
    let first_card = said();
    let named = |what: &str, fp: &str| {
        let kind = if name_of(fp) == "Pixel" { holders::ANDROID } else { holders::MAC };
        spatikey_core::service::holder_card(kind, name_of(fp), what)
    };
    assert_eq!(first_card.first().map(String::as_str), Some("Touch ID on your Mac to open SpatiKey"));
    assert!(first_card.contains(&named("open SpatiKey", &asked)), "{first_card:?}");
    assert_eq!(first_card.last().map(String::as_str), Some(""));
    assert_eq!(guard_of(&asked).last_reason(), "open SpatiKey on Steam Deck");

    // The one asked last is asked again.
    let fill = || Request::Fill { origin: "https://example.com".into() };
    assert_eq!(code(ask(&deck, next_conn(), fill())), Code::NoMatch);
    assert_eq!(asker.last().as_deref(), Some(asked.as_str()));

    // Its sensor cannot be used now (a lid shut): the other is asked in its place, and named.
    let other = [mac.identity.fingerprint().to_string(), phone.identity.fingerprint().to_string()]
        .into_iter()
        .find(|fp| *fp != asked)
        .unwrap();
    guard_of(&asked).no_touch.store(true, SeqCst);
    said();
    let before = guard_of(&other).unlocks();
    open(&deck, next_conn());
    assert_eq!(guard_of(&other).unlocks(), before + 1);
    assert_eq!(asker.last().as_deref(), Some(other.as_str()));
    let cards = said();
    assert!(cards.contains(&named("open SpatiKey", &asked)) && cards.contains(&named("open SpatiKey", &other)), "{cards:?}");
    assert_eq!(cards.last().map(String::as_str), Some(""));

    // Both cannot: the last one's reason is the answer.
    guard_of(&other).no_touch.store(true, SeqCst);
    assert_eq!(code(ask(&deck, next_conn(), Request::Open)), Code::TouchIdUnavailable);
    guard_of(&asked).no_touch.store(false, SeqCst);
    guard_of(&other).no_touch.store(false, SeqCst);

    // One gone from the network altogether: the one still there answers.
    let gone_mac = asker.last().as_deref() == Some(mac.identity.fingerprint().to_string().as_str());
    if gone_mac {
        drop(mac_listening);
        open(&deck, next_conn());
        assert_eq!(asker.last(), Some(phone.identity.fingerprint().to_string()));
        drop(phone_listening);
    } else {
        drop(phone_listening);
        open(&deck, next_conn());
        assert_eq!(asker.last(), Some(mac.identity.fingerprint().to_string()));
        drop(mac_listening);
    }
    hooks::set_room(None);
    drop(deck);
}

/// A vault of thousands of entries opens: its list, larger than any request may be, reaches a program
/// through the socket and a device through QUIC, each with the one finger.
#[test]
fn the_list_of_a_large_vault_reaches_a_program_and_a_device() {
    let _turn = one_at_a_time();
    let place = Place::new("large");
    let mac = first(&place, "darkPhoenix");
    let vault = Vault::open(&place.shared(), &place.local("darkPhoenix")).unwrap();
    const MANY: usize = 3000;
    for n in 0..MANY {
        let mut entry = login(&format!("A site called {n}"), "a password of 20 chrs");
        entry.sites = vec![format!("site{n}.example.com")];
        entry.username = format!("somebody{n}@example.com");
        vault.write(&mac.key, &mut entry, "0b8dfc23").unwrap();
    }
    let size = serde_json::to_vec(&open(&mac.service, next_conn())).unwrap().len();
    assert!(size > wire_was(), "{size} bytes: no larger than what went through before");

    // A program on the Mac itself.
    let path = place.root.join("run").join("k.sock");
    socket::serve(&path, mac.service.clone()).unwrap();
    let mut client = Client::connect_to(&path, "SpatiKey").unwrap();
    let before = mac.guard.unlocks();
    let opened: OpenAnswer = client.ask_as(Request::Open).unwrap();
    assert_eq!((opened.entries.len(), mac.guard.unlocks()), (MANY, before + 1));
    assert_eq!(client.ask_as::<ListAnswer>(Request::List { session: opened.session }).unwrap().entries.len(), MANY);

    // The Deck, over the network, through its own service.
    let deck_identity = Identity::new().unwrap();
    let deck_fp = deck_identity.fingerprint().to_string();
    mac.service.allow(Device { fp: deck_fp.clone(), name: "Steam Deck".into(), added: 0 }).unwrap();
    let listening = remote::serve_with(mac.service.clone(), mac.identity.clone(), loopback(), Ports { discovery: 0, ask: 0 }).unwrap();
    let deck_local = place.local("deck");
    std::fs::create_dir_all(&deck_local).unwrap();
    let approvers = [Device { fp: mac.identity.fingerprint().to_string(), name: "darkPhoenix".into(), added: 1 }];
    std::fs::write(deck_local.join("approvers.json"), serde_json::to_vec(&approvers).unwrap()).unwrap();
    let asker = Asker::with_network(deck_identity, deck_local.clone(), "Steam Deck".into(), loopback(), listening.ports().discovery);
    let deck = Service::new(Mode::Forwarder(Arc::new(asker)), Me { fp: deck_fp, name: "Steam Deck".into() }, place.shared(), deck_local);
    let deck_path = place.root.join("deck.sock");
    socket::serve(&deck_path, deck).unwrap();
    let mut client = Client::connect_to(&deck_path, "SpatiKey").unwrap();
    let before = mac.guard.unlocks();
    let opened: OpenAnswer = client.ask_as(Request::Open).unwrap();
    assert_eq!((opened.entries.len(), mac.guard.unlocks()), (MANY, before + 1));
    assert_eq!(client.ask_as::<ListAnswer>(Request::List { session: opened.session }).unwrap().entries.len(), MANY);
}

/// The most an answer could be until 2026-12-28, and a request still can.
fn wire_was() -> usize {
    512 * 1024
}

/// Every file under `dir`.
fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(listing) = std::fs::read_dir(dir) else { return out };
    for entry in listing.flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(walk(&path));
        } else {
            out.push(path);
        }
    }
    out.sort();
    out
}

#[test]
fn removing_a_holder_gives_the_vault_new_keys_that_the_others_follow() {
    let _turn = one_at_a_time();
    let place = Place::new("rekeyed");
    let mac = first(&place, "darkPhoenix");
    let phone = next(&place, "Pixel", holders::ANDROID);
    let tablet = next(&place, "Tablet", holders::ANDROID);
    let (phone_fp, tablet_fp) = (phone.identity.fingerprint().to_string(), tablet.identity.fingerprint().to_string());
    add(&mac, &phone);
    add(&mac, &tablet);
    let vault = Vault::open(&place.shared(), &place.local("darkPhoenix")).unwrap();

    // SpatiKey open on all three, with something in it.
    let (mac_conn, phone_conn, tablet_conn) = (next_conn(), next_conn(), next_conn());
    let session = open(&mac.service, mac_conn).session;
    let put = |service: &Service, conn, session: &str, title: &str| {
        answer::<IdAnswer>(ask(service, conn, Request::Put { session: session.into(), entry: login(title, &format!("{title}-secret")), based_on: None })).id
    };
    put(&mac.service, mac_conn, &session, "GitHub");
    let phone_session = open(&phone.service, phone_conn).session;
    put(&phone.service, phone_conn, &phone_session, "Bank");
    let tablet_session = open(&tablet.service, tablet_conn).session;
    // What the tablet could keep for later: its half, and through it the vault key.
    let kept: TouchId = serde_json::from_slice(&std::fs::read(place.local("Tablet").join("touch-id.json")).unwrap()).unwrap();
    let old = soft_open(&kept).unwrap();
    assert_eq!(old.bytes(), mac.key.bytes());

    // The Mac removes the tablet, with a touch.
    let forget = |fp: &str, recovery_code: Option<String>| Request::ForgetDevice { session: session.clone(), fp: fp.into(), recovery_code };
    let done: ForgetAnswer = answer(ask(&mac.service, mac_conn, forget(&tablet_fp, None)));
    assert!(done.rekeyed && done.recovery_code.is_empty() && done.left_out.is_empty(), "{done:?}");
    // The Mac's open SpatiKey goes on, with the new key; and writes with it.
    assert_eq!(answer::<ListAnswer>(ask(&mac.service, mac_conn, Request::List { session: session.clone() })).entries.len(), 2);
    put(&mac.service, mac_conn, &session, "Steam");
    // The key the tablet had opens nothing of the vault as it now is.
    assert_eq!(vault.entries(&old).unwrap_err(), spatikey_core::vault::REKEYED);
    let new = vault.recover(&mac.recovery).expect("the same recovery code");
    assert_ne!(new.bytes(), old.bytes());
    assert_eq!(vault.entries(&new).unwrap().len(), 3);
    // The tablet: its open SpatiKey is shut, it lets its half go, and what it kept gives the
    // old key and no more.
    assert_eq!(code(ask(&tablet.service, tablet_conn, Request::List { session: tablet_session })), Code::BadSession);
    assert!(!status(&tablet.service).opens_here);
    assert!(!place.local("Tablet").join("touch-id.json").exists() && !place.local("Tablet").join("follow.json").exists());
    assert_eq!(soft_open(&kept).unwrap().bytes(), old.bytes());
    for file in walk(&place.shared()) {
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains(&kept.public) && !text.contains(&kept.wrapped), "{} still has something of the tablet's", file.display());
    }

    // The phone's open SpatiKey is told to open again; opened again, with one touch, it has
    // everything, and what it writes the Mac reads.
    assert_eq!(code(ask(&phone.service, phone_conn, Request::List { session: phone_session })), Code::BadSession);
    let unlocks = phone.guard.unlocks();
    let opened = open(&phone.service, phone_conn);
    assert_eq!(phone.guard.unlocks(), unlocks + 1, "following the new keys is the one touch it always was");
    assert_eq!(opened.entries.len(), 3);
    put(&phone.service, phone_conn, &opened.session, "Forum");
    assert_eq!(answer::<ListAnswer>(ask(&mac.service, mac_conn, Request::List { session: session.clone() })).entries.len(), 4);
    let unlocks = phone.guard.unlocks();
    assert_eq!(open(&phone.service, next_conn()).entries.len(), 4);
    assert_eq!(phone.guard.unlocks(), unlocks + 1);

    // The recovery code, typed on the tablet, makes it a holder again, and it stays one when
    // the others next open the vault.
    answer::<Value>(ask(&tablet.service, next_conn(), Request::Recover { code: mac.recovery.clone() }));
    assert_eq!(open(&tablet.service, next_conn()).entries.len(), 4);
    open(&mac.service, next_conn());
    open(&phone.service, next_conn());
    assert!(status(&tablet.service).opens_here);
    assert_eq!(vault.touch_devices().len(), 3);

    // A recovery code typed with a removal is to be the vault's: a wrong one removes nobody.
    let now = vault.recover(&mac.recovery).unwrap();
    assert_eq!(code(ask(&mac.service, mac_conn, forget(&tablet_fp, Some("not a code".into())))), Code::BadRequest);
    assert_eq!(code(ask(&mac.service, mac_conn, forget(&tablet_fp, Some(spatikey_core::recovery::new_code())))), Code::NoMatch);
    assert_eq!(vault.touch_devices().len(), 3, "a wrong code removes nobody");
    let done: ForgetAnswer = answer(ask(&mac.service, mac_conn, forget(&tablet_fp, Some(mac.recovery.to_lowercase()))));
    assert!(done.rekeyed && done.recovery_code.is_empty());
    let third = vault.recover(&mac.recovery).unwrap();
    assert_ne!(third.bytes(), now.bytes());
    assert_eq!(vault.entries(&third).unwrap().len(), 4);
    let _ = phone_fp;
}

#[test]
fn a_vault_from_before_keeps_its_recovery_code_if_typed_and_is_given_a_new_one_if_not() {
    let _turn = one_at_a_time();
    for typed in [true, false] {
        let place = Place::new(if typed { "code-typed" } else { "code-new" });
        let mac = first(&place, "darkPhoenix");
        let phone = next(&place, "Pixel", holders::ANDROID);
        add(&mac, &phone);
        let vault = Vault::open(&place.shared(), &place.local("darkPhoenix")).unwrap();
        // The record of the code as SpatiKey wrote it before 2026-11-18: only the code itself
        // can wrap another vault key to it.
        let before = spatikey_core::recovery::wrap_with(&mac.key, &mac.recovery, vault.id(), TINY).unwrap();
        std::fs::write(place.shared().join("recovery.json"), serde_json::to_vec(&before).unwrap()).unwrap();
        let conn = next_conn();
        let session = open(&mac.service, conn).session;
        answer::<IdAnswer>(ask(&mac.service, conn, Request::Put { session: session.clone(), entry: login("GitHub", "hunter2"), based_on: None }));
        // Said before removing: it would make a new code.
        let devices: DevicesAnswer = answer(ask(&mac.service, conn, Request::Devices { session: session.clone() }));
        assert!(devices.removal_new_code, "a record of the code from before is not wrapped to again");
        let recovery_code = typed.then(|| mac.recovery.clone());
        let forget = Request::ForgetDevice { session: session.clone(), fp: phone.identity.fingerprint().to_string(), recovery_code };
        let done: ForgetAnswer = answer(ask(&mac.service, conn, forget));
        assert!(done.rekeyed);
        let code_now = if typed {
            assert!(done.recovery_code.is_empty(), "the code typed is the code kept");
            mac.recovery.clone()
        } else {
            assert!(!done.recovery_code.is_empty(), "a new code, to be shown once");
            assert!(vault.recover(&mac.recovery).is_err(), "the code before opens the vault no more");
            done.recovery_code.clone()
        };
        let key = vault.recover(&code_now).unwrap();
        assert_ne!(key.bytes(), mac.key.bytes());
        assert_eq!(vault.entries(&key).unwrap().len(), 1);
        assert_eq!(vault.touch_devices().len(), 1);
        assert!(!status(&phone.service).opens_here);
        let opened = open(&mac.service, next_conn());
        assert_eq!(opened.entries.len(), 1);
        if typed {
            assert!(opened.recovery_code.is_empty());
            continue;
        }
        // The new code is kept until said to be saved, should the window have gone before it
        // was shown: shown at the next opening here, sealed in this device's own folder.
        assert_eq!(opened.recovery_code, done.recovery_code);
        let kept = place.local("darkPhoenix").join("unseen-code.json");
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&kept).unwrap().permissions()) & 0o777, 0o600);
        assert!(!std::fs::read_to_string(&kept).unwrap().contains(&done.recovery_code[..5]));
        assert!(!walk(&place.shared()).iter().any(|f| f.ends_with("unseen-code.json")));
        // Only the code itself lets it go.
        assert_eq!(code(ask(&mac.service, next_conn(), Request::RecoverySaved { code: mac.recovery.clone() })), Code::NoMatch);
        answer::<Value>(ask(&mac.service, next_conn(), Request::RecoverySaved { code: done.recovery_code.to_lowercase() }));
        assert!(!kept.exists());
        assert!(open(&mac.service, next_conn()).recovery_code.is_empty());
    }
}

// ---- two vaults set up apart, on devices linked afterwards (2026-12-28) ----

/// A Mac with a copy of the synced folder of its own (`place` is this device's alone), set up as its
/// owner sets it up: the service's own `setup`.
struct Apart {
    service: Arc<Service>,
    guard: Arc<SoftHolder>,
    me: Me,
    recovery: String,
}

fn apart(place: &Place, name: &str) -> Apart {
    let guard = SoftHolder::new(holders::MAC);
    let me = Me { fp: Identity::new().unwrap().fingerprint().to_string(), name: name.into() };
    let service = Service::new(Mode::Approver(guard.clone()), me.clone(), place.shared(), place.local(name));
    let recovery = answer::<SetupAnswer>(ask(&service, next_conn(), Request::Setup { name: name.into() })).recovery_code;
    // The next vault set up is the newer by its files' times.
    std::thread::sleep(std::time::Duration::from_millis(5));
    Apart { service, guard, me, recovery }
}

impl Apart {
    /// The same device, Spatiand started again on it.
    fn restarted(&self, place: &Place) -> Arc<Service> {
        Service::new(Mode::Approver(self.guard.clone()), self.me.clone(), place.shared(), place.local(&self.me.name))
    }
}

/// What the synchroniser does between two linked devices: of each file of the synced folder the newer
/// goes to the other with its time, a folder's files by name -- the first `most` of them, for a link that
/// goes in the middle. How many went.
fn meet_until(a: &Place, b: &Place, most: usize) -> usize {
    let (a, b) = (a.shared(), b.shared());
    let mut names: Vec<PathBuf> = [&a, &b].iter().flat_map(|root| walk(root).into_iter().map(move |f| f.strip_prefix(root).unwrap().to_path_buf())).collect();
    names.sort();
    names.dedup();
    let time = |file: PathBuf| std::fs::metadata(file).and_then(|m| m.modified()).ok();
    let mut went = 0;
    for name in names {
        let (x, y) = (time(a.join(&name)), time(b.join(&name)));
        if x == y || went == most {
            continue;
        }
        let (from, to) = if x > y { (a.join(&name), b.join(&name)) } else { (b.join(&name), a.join(&name)) };
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::copy(&from, &to).unwrap();
        std::fs::File::options().write(true).open(&to).unwrap().set_modified(x.max(y).unwrap()).unwrap();
        went += 1;
    }
    went
}

fn meet(a: &Place, b: &Place) {
    meet_until(a, b, usize::MAX);
}

fn save(service: &Service, host: &str, password: &str) {
    let request = Request::Save { origin: format!("https://{host}"), title: String::new(), username: "paulus".into(), password: password.into() };
    answer::<IdAnswer>(ask(service, next_conn(), request));
}

fn titles(entries: &[spatikey_core::Summary]) -> Vec<&str> {
    entries.iter().map(|e| e.title.as_str()).collect()
}

/// Two vaults set up apart, then linked: the newer `vault.json` is in both folders, and the holder of
/// the older one goes on opening its own -- its entries, a window open meanwhile, its recovery code.
#[test]
fn a_vault_from_a_linked_device_does_not_take_this_ones_place() {
    let _turn = one_at_a_time();
    let (here, there) = (Place::new("one"), Place::new("two"));
    let one = apart(&here, "darkPhoenix");
    for n in 0..3 {
        save(&one.service, &format!("site{n}.com"), "pw");
    }
    let conn = next_conn();
    let session = open(&one.service, conn).session;
    let two = apart(&there, "studioMac");
    save(&two.service, "two.org", "pw");
    meet(&here, &there);

    assert!(status(&one.service).opens_here);
    assert_eq!(titles(&open(&one.service, next_conn()).entries), ["site0.com", "site1.com", "site2.com"]);
    assert_eq!(answer::<ListAnswer>(ask(&one.service, conn, Request::List { session: session.clone() })).entries.len(), 3, "what was open stays open");
    assert_eq!(answer::<FillAnswer>(ask(&one.service, next_conn(), Request::Fill { origin: "https://site1.com".into() })).logins[0].password, "pw");
    assert_eq!(titles(&open(&two.service, next_conn()).entries), ["two.org"]);
    // The fingers changed: the code of its own vault sets it up again, and what is saved goes on.
    answer::<Value>(ask(&one.service, next_conn(), Request::Recover { code: one.recovery.clone() }));
    save(&one.service, "site3.com", "pw");
    let again = one.restarted(&here);
    assert_eq!(open(&again, next_conn()).entries.len(), 4);
    meet(&here, &there);
    assert_eq!((open(&again, next_conn()).entries.len(), open(&two.service, next_conn()).entries.len()), (4, 1));
}

fn header(place: &Place) -> spatikey_core::vault::Header {
    serde_json::from_slice(&std::fs::read(place.shared().join("vault.json")).unwrap()).unwrap()
}

fn entry_files(place: &Place) -> Vec<(PathBuf, Vec<u8>)> {
    walk(&place.shared().join("entries")).into_iter().map(|f| (f.clone(), std::fs::read(&f).unwrap())).collect()
}

/// Two devices with a vault each, set up apart and linked: `one`'s the older, both folders naming
/// `two`'s.
fn linked() -> (Place, Place, Apart, Apart) {
    let (here, there) = (Place::new("one"), Place::new("two"));
    let one = apart(&here, "darkPhoenix");
    save(&one.service, "one.com", "one-pw");
    let two = apart(&there, "studioMac");
    save(&two.service, "two.org", "two-pw");
    meet(&here, &there);
    (here, there, one, two)
}

/// What the holder is told of the other vault, and that nothing is asked, written or sent before the
/// person chooses.
#[test]
fn another_vault_that_arrived_is_said_with_whose_it_is() {
    let _turn = one_at_a_time();
    let (here, _there, one, two) = linked();
    let (theirs, before) = (header(&here), walk(&here.shared()));
    let other = status(&one.service).other_vault.expect("said");
    assert_eq!((other.code, other.id.as_str(), other.by.as_str(), other.created), (Code::AnotherVault, theirs.id.as_str(), "studioMac", theirs.created));
    assert!(other.message.contains("studioMac") && other.message.contains("keep this one") && other.message.contains("move to the other"), "{}", other.message);
    assert!(status(&two.service).other_vault.is_none(), "the folder names its own");
    // The one's own holders alone, in the status and in settings; the other's cannot be removed here.
    assert_eq!(status(&one.service).holders.iter().map(|h| h.name.as_str()).collect::<Vec<_>>(), ["darkPhoenix"]);
    let conn = next_conn();
    let session = open(&one.service, conn).session;
    let devices: DevicesAnswer = answer(ask(&one.service, conn, Request::Devices { session: session.clone() }));
    assert_eq!(devices.holders.iter().map(|h| h.name.as_str()).collect::<Vec<_>>(), ["darkPhoenix"]);
    assert_eq!(devices.touch_ids.len(), 1);
    let forget = Request::ForgetDevice { session: session.clone(), fp: two.me.fp.clone(), recovery_code: None };
    assert_eq!(code(ask(&one.service, conn, forget)), Code::NoMatch);
    // A new recovery code meanwhile is the one's own, and the folder's stays the other's.
    let files = |place: &Place| ["vault.json", "recovery.json"].map(|name| std::fs::read(place.shared().join(name)).unwrap());
    let was = files(&here);
    let new = answer::<SetupAnswer>(ask(&one.service, conn, Request::RecoveryNew { session })).recovery_code;
    assert_eq!((files(&here), walk(&here.shared())), (was, before), "nothing of the other vault's is written over, and nothing put beside it");
    assert_eq!(code(ask(&one.service, next_conn(), Request::Recover { code: one.recovery.clone() })), Code::NoMatch, "the code before");
    answer::<Value>(ask(&one.service, next_conn(), Request::Recover { code: new }));
    // The other's code typed where the one's own is asked for is said as what it is, and does nothing.
    assert_eq!(code(ask(&one.service, next_conn(), Request::Recover { code: two.recovery.clone() })), Code::AnotherVault);
    assert_eq!(titles(&open(&one.service, next_conn()).entries), ["one.com"]);

    // What a device without biometrics is shown is the folder's, as before; what it asks is answered
    // from the vault its holder holds. The choice is made on the holder itself.
    let deck = Service::new(
        Mode::Forwarder(idle_asker(&Identity::new().unwrap(), &here.local("deck"), "Steam Deck")),
        Me { fp: "d0".repeat(32), name: "Steam Deck".into() },
        here.shared(),
        here.local("deck"),
    );
    assert!(status(&deck).vault && status(&deck).other_vault.is_none());
    let who = Who { app: String::new(), device: "Steam Deck".into() };
    let asked: OpenAnswer = answer(ask_from(&one.service, next_conn(), who.clone(), Request::Open));
    assert_eq!(titles(&asked.entries), ["one.com"]);
    let unlocks = one.guard.unlocks();
    for request in [Request::VaultKeep { other: other.id.clone() }, Request::VaultMove { other: other.id.clone(), code: two.recovery.clone() }] {
        assert_eq!(code(ask_from(&one.service, next_conn(), who.clone(), request.clone())), Code::NotHere);
        assert_eq!(code(ask(&deck, next_conn(), request)), Code::NotHere);
    }
    assert_eq!(one.guard.unlocks(), unlocks, "nobody asked for a finger");
}

/// Keep this one: its header and its recovery record go back into the folder and travel, no entry of
/// either is touched, and the other device is asked the same in its turn. Broken off in the middle, it
/// is asked again.
#[test]
fn keeping_this_vault_puts_it_back_on_every_linked_device() {
    let _turn = one_at_a_time();
    let (here, there, one, two) = linked();
    let other = status(&one.service).other_vault.unwrap().id;
    let mine: Value = serde_json::from_slice(&std::fs::read(here.local("darkPhoenix").join("own-vault.json")).unwrap()).unwrap();
    let entries = entry_files(&here);
    assert_eq!(entries.len(), 2);
    let keep = |other: &str| Request::VaultKeep { other: other.into() };

    // About a vault that is not the one there: refused, nobody asked. A finger that says no: nothing.
    let unlocks = one.guard.unlocks();
    assert_eq!(code(ask(&one.service, next_conn(), keep("0123456789abcdef"))), Code::Stale);
    assert_eq!(code(ask(&two.service, next_conn(), keep(&other))), Code::Stale);
    assert_eq!(one.guard.unlocks(), unlocks);
    one.guard.refuse.store(true, SeqCst);
    assert_eq!(code(ask(&one.service, next_conn(), keep(&other))), Code::Denied);
    one.guard.refuse.store(false, SeqCst);
    assert_eq!(header(&here).id, other);

    // Spatiand stopped between the two files: the recovery record is back and the header is not yet. The
    // question stands when it starts again, and each vault still opens where it did.
    std::fs::write(here.shared().join("recovery.json"), serde_json::to_vec(&mine["recovery"]).unwrap()).unwrap();
    let one_again = one.restarted(&here);
    assert_eq!(status(&one_again).other_vault.map(|o| o.id), Some(other.clone()));
    assert_eq!(titles(&open(&one_again, next_conn()).entries), ["one.com"]);

    answer::<Value>(ask(&one_again, next_conn(), keep(&other)));
    assert_eq!(one.guard.last_reason(), "keep this vault on your linked devices");
    assert_eq!(*one.guard.lingers.lock().unwrap().last().unwrap(), 0);
    assert_eq!(serde_json::to_value(header(&here)).unwrap(), mine["header"]);
    assert!(status(&one_again).other_vault.is_none());
    assert_eq!(entry_files(&here), entries, "no entry of either is touched");
    // As a build from before reads the folder: its files are what they always were.
    let vault = Vault::open_shared(&here.shared(), &here.local("a new device")).unwrap();
    assert!(vault.recover(&one.recovery).is_ok() && vault.recover(&two.recovery).is_err());

    // It travels: the other device has the question now, and its own vault still.
    meet(&here, &there);
    assert_eq!(header(&there).id, header(&here).id);
    let two_again = two.restarted(&there);
    let arrived = status(&two_again).other_vault.expect("the kept one");
    assert_eq!((arrived.id.as_str(), arrived.by.as_str()), (header(&here).id.as_str(), "darkPhoenix"));
    assert_eq!(titles(&open(&two_again, next_conn()).entries), ["two.org"]);
    // Moved there with the one's code: both open one vault, and what each saves the other reads.
    answer::<Value>(ask(&two_again, next_conn(), Request::VaultMove { other: arrived.id, code: one.recovery.clone() }));
    save(&two_again, "both.com", "pw");
    meet(&here, &there);
    assert_eq!(titles(&open(&one_again, next_conn()).entries), ["both.com", "one.com"]);
    assert_eq!(titles(&open(&two_again, next_conn()).entries), ["both.com", "one.com"]);
    assert!(status(&one_again).other_vault.is_none() && status(&two_again).other_vault.is_none());
    let conn = next_conn();
    let session = open(&one_again, conn).session;
    assert_eq!(answer::<DevicesAnswer>(ask(&one_again, conn, Request::Devices { session })).holders.len(), 2);
    assert_eq!(entry_files(&here).len(), 3, "the other vault's entry is there still");
}

/// Move to the other: joined with its recovery code as any device joins, the old vault's entries left
/// where they are, and what opens them with the old code kept in the device's own folder.
#[test]
fn moving_to_the_other_vault_joins_it_with_its_code() {
    let _turn = one_at_a_time();
    let (here, there, one, two) = linked();
    let other = status(&one.service).other_vault.unwrap().id;
    let (mine, entries) = (std::fs::read(here.local("darkPhoenix").join("own-vault.json")).unwrap(), entry_files(&here));
    let conn = next_conn();
    let session = open(&one.service, conn).session;
    let into = |code: &str| Request::VaultMove { other: other.clone(), code: code.into() };

    // Its own code, no code, a no at the sensor, another vault than was shown: nothing has moved.
    assert_eq!(code(ask(&one.service, conn, into(&one.recovery))), Code::NoMatch);
    assert_eq!(code(ask(&one.service, conn, into("no code"))), Code::BadRequest);
    one.guard.no_touch.store(true, SeqCst);
    assert_eq!(code(ask(&one.service, conn, into(&two.recovery))), Code::TouchIdUnavailable);
    one.guard.no_touch.store(false, SeqCst);
    assert_eq!(code(ask(&one.service, conn, Request::VaultMove { other: "0123456789abcdef".into(), code: two.recovery.clone() })), Code::Stale);
    assert_eq!(std::fs::read(here.local("darkPhoenix").join("own-vault.json")).unwrap(), mine);
    assert_eq!(answer::<ListAnswer>(ask(&one.service, conn, Request::List { session: session.clone() })).entries.len(), 1);

    answer::<Value>(ask(&one.service, conn, into(&two.recovery.to_lowercase())));
    assert_eq!(code(ask(&one.service, conn, Request::List { session })), Code::BadSession, "what was open was the vault before");
    assert!(status(&one.service).other_vault.is_none());
    assert_eq!(titles(&open(&one.service, next_conn()).entries), ["two.org"]);
    assert_eq!(entry_files(&here), entries, "no entry of either is touched");
    save(&one.service, "both.com", "pw");
    meet(&here, &there);
    assert_eq!(titles(&open(&two.service, next_conn()).entries), ["both.com", "two.org"]);
    // Set aside, private, and what it needs to open the entries left behind with its own code.
    let old: Value = serde_json::from_slice(&mine).unwrap();
    let aside = here.local("darkPhoenix").join(format!("left-vault-{}.json", old["header"]["id"].as_str().unwrap()));
    assert_eq!(std::fs::read(&aside).unwrap(), mine);
    assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&aside).unwrap().permissions()) & 0o777, 0o600);
    let back = Place::new("back");
    std::fs::create_dir_all(back.shared()).unwrap();
    for (name, part) in [("vault.json", "header"), ("recovery.json", "recovery")] {
        std::fs::write(back.shared().join(name), serde_json::to_vec(&old[part]).unwrap()).unwrap();
    }
    for (file, bytes) in entry_files(&here) {
        std::fs::create_dir_all(back.shared().join("entries")).unwrap();
        std::fs::write(back.shared().join("entries").join(file.file_name().unwrap()), bytes).unwrap();
    }
    let vault = Vault::open(&back.shared(), &back.local("x")).unwrap();
    let key = vault.recover(&one.recovery).unwrap();
    assert_eq!(vault.entries(&key).unwrap().iter().map(|e| e.password.as_str()).collect::<Vec<_>>(), ["one-pw"]);
}

/// A move broken off after the sensor's new key was kept and before this device's copy said so: started
/// again, the device opens the vault it moved to, and the old copy is set aside, not lost.
#[test]
fn a_move_broken_off_in_the_middle_is_a_move() {
    let _turn = one_at_a_time();
    let (here, _there, one, two) = linked();
    let other = status(&one.service).other_vault.unwrap().id;
    let own = here.local("darkPhoenix").join("own-vault.json");
    let before = std::fs::read(&own).unwrap();
    answer::<Value>(ask(&one.service, next_conn(), Request::VaultMove { other: other.clone(), code: two.recovery.clone() }));
    let aside = walk(&here.local("darkPhoenix")).into_iter().find(|f| f.file_name().unwrap().to_string_lossy().starts_with("left-vault-")).unwrap();
    std::fs::remove_file(&aside).unwrap();
    std::fs::write(&own, &before).unwrap();
    let again = one.restarted(&here);
    let now = status(&again);
    assert!(now.opens_here && now.other_vault.is_none());
    assert_eq!(titles(&open(&again, next_conn()).entries), ["two.org"]);
    assert_eq!(std::fs::read(&aside).unwrap(), before);
    assert_eq!(serde_json::from_slice::<Value>(&std::fs::read(&own).unwrap()).unwrap()["header"]["id"], other.as_str());
}

/// The first start of a build that keeps an own copy, over a vault a build before set up: the copy is
/// made then, asking nobody, and nothing of the vault is written. Whatever of another vault has come by
/// then -- the link may go after any file -- this one opens.
#[test]
fn the_first_start_over_a_vault_from_before_keeps_a_copy_of_it() {
    let _turn = one_at_a_time();
    let there = Place::new("two");
    for most in 0.. {
        let here = Place::new("old");
        let mac = first(&here, "darkPhoenix");
        let own = here.local("darkPhoenix").join("own-vault.json");
        assert!(own.is_file(), "made as the service starts");
        // As it was left by a build that kept none.
        std::fs::remove_file(&own).unwrap();
        let files = walk(&here.shared()).into_iter().map(|f| (f.clone(), std::fs::read(&f).unwrap())).collect::<Vec<_>>();
        let me = Me { fp: mac.identity.fingerprint().to_string(), name: "darkPhoenix".into() };
        let service = Service::new(Mode::Approver(mac.guard.clone()), me, here.shared(), here.local("darkPhoenix"));
        assert_eq!(mac.guard.unlocks(), 0);
        let kept: Value = serde_json::from_slice(&std::fs::read(&own).unwrap()).unwrap();
        for (name, part) in [("vault.json", "header"), ("recovery.json", "recovery")] {
            assert_eq!(serde_json::from_slice::<Value>(&std::fs::read(here.shared().join(name)).unwrap()).unwrap(), kept[part], "{name}");
        }
        assert_eq!(walk(&here.shared()).into_iter().map(|f| (f.clone(), std::fs::read(&f).unwrap())).collect::<Vec<_>>(), files);

        std::thread::sleep(std::time::Duration::from_millis(5));
        if !there.shared().join("vault.json").exists() {
            save(&apart(&there, "studioMac").service, "two.org", "two-pw");
        }
        // The newer files, whatever this round's own are by now.
        let ahead = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        for file in walk(&there.shared()) {
            std::fs::File::options().write(true).open(&file).unwrap().set_modified(ahead).unwrap();
        }
        let copy = Place::new("copy");
        meet(&there, &copy);
        let whole = meet_until(&here, &copy, most) < most;
        // Opened twice, with the finger: what was brought up to date at the first is right at the second.
        for _ in 0..2 {
            assert!(open(&service, next_conn()).entries.is_empty(), "{most} files in");
            assert_eq!(status(&service).other_vault.is_some(), header(&here).id != kept["header"]["id"].as_str().unwrap());
            let vault = Vault::open(&here.shared(), &here.local("darkPhoenix")).unwrap();
            assert_eq!(vault.recover(&mac.recovery).unwrap().bytes(), mac.key.bytes(), "{most} files in");
        }
        if whole {
            assert!(most > 3, "each file in its turn");
            break;
        }
    }
}

/// Another vault whose keys were changed says of its first change of keys what this one's would say. It
/// is not taken for this vault's -- nobody lets go of anything -- and both go on changing keys, here
/// while the question stands.
#[test]
fn another_vaults_change_of_keys_is_not_this_ones() {
    let _turn = one_at_a_time();
    let (here, there) = (Place::new("one"), Place::new("two"));
    let one = apart(&here, "darkPhoenix");
    let phone = next(&here, "Pixel", holders::ANDROID);
    add_by(&one.service, &phone);
    save(&one.service, "one.com", "one-pw");
    open(&phone.service, next_conn());
    let two = apart(&there, "studioMac");
    let tablet = next(&there, "Tablet", holders::ANDROID);
    add_by(&two.service, &tablet);
    save(&two.service, "two.org", "two-pw");
    let removed = |service: &Service, fp: String| {
        let conn = next_conn();
        let session = open(service, conn).session;
        answer::<ForgetAnswer>(ask(service, conn, Request::ForgetDevice { session, fp, recovery_code: None }))
    };
    let done = removed(&two.service, tablet.identity.fingerprint().to_string());
    assert!(done.rekeyed && done.recovery_code.is_empty());
    meet(&here, &there);

    // The holders of the one, both, whether or not they had opened it since the start.
    for holder in [&one.service, &phone.service] {
        assert!(status(holder).opens_here && status(holder).other_vault.is_some());
        assert_eq!(titles(&open(holder, next_conn()).entries), ["one.com"]);
    }
    assert_eq!(titles(&open(&two.service, next_conn()).entries), ["two.org"]);
    // Its keys changed as well, in the same folder, while the question stands.
    let done = removed(&one.service, phone.identity.fingerprint().to_string());
    assert!(done.rekeyed && done.recovery_code.is_empty(), "{done:?}");
    assert!(!status(&phone.service).opens_here, "removed from the one, and it holds no other");
    assert_eq!(titles(&open(&one.service, next_conn()).entries), ["one.com"]);
    answer::<Value>(ask(&one.service, next_conn(), Request::Recover { code: one.recovery.clone() }));
    assert_eq!(header(&here).id, header(&there).id, "the folder names the other still");
    meet(&here, &there);
    assert_eq!(titles(&open(&two.service, next_conn()).entries), ["two.org"]);
    answer::<Value>(ask(&two.service, next_conn(), Request::Recover { code: two.recovery.clone() }));

    // Kept, with the newer keys: a new device joins it with the same code.
    let other = status(&one.service).other_vault.unwrap().id;
    answer::<Value>(ask(&one.service, next_conn(), Request::VaultKeep { other }));
    let new = next(&here, "Air", holders::MAC);
    answer::<Value>(ask(&new.service, next_conn(), Request::Recover { code: one.recovery.clone() }));
    assert_eq!(titles(&open(&new.service, next_conn()).entries), ["one.com"]);
    // And the other's holder moves to it, past its own vault's change of keys.
    meet(&here, &there);
    let other = status(&two.service).other_vault.unwrap().id;
    answer::<Value>(ask(&two.service, next_conn(), Request::VaultMove { other, code: one.recovery.clone() }));
    assert_eq!(titles(&open(&two.service, next_conn()).entries), ["one.com"]);
}

/// A P-256 key from random bytes (all but a few in 2^32 are one).
fn random_key() -> p256::SecretKey {
    loop {
        let mut bytes = [0u8; 32];
        aws_lc_rs::rand::SecureRandom::fill(&aws_lc_rs::rand::SystemRandom::new(), &mut bytes).expect("random bytes");
        if let Ok(secret) = p256::SecretKey::from_slice(&bytes) {
            return secret;
        }
    }
}
