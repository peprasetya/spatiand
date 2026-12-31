//! Spatiand's applications' settings, for this Mac as a host: the same logic as every other
//! end's (`spatiand-sync`), reached from the Mac app's Swift host by two calls with JSON.

use std::collections::BTreeMap;
use std::ffi::{c_char, CStr, CString};
use std::sync::{Arc, Mutex};

use spatiand_stream::{ConfigSync, Fingerprint};
use spatiand_sync::roster::Roster;
use spatiand_sync::Sync;

/// The settings, opened the first time they are wanted: one for the Mac app's two links (the calls
/// below), for the side links of the host (`spatipal_host`), and for the room's links, which are in
/// this program too ([`spatiand_sync::shared`]).
///
/// **Each of the app's links is its own**, by the number the app gives it -- this Mac's own to a host
/// ([`TO_A_HOST`], `Model.swift`) and a session's to this Mac's host ([`FROM_A_SESSION`],
/// `MacHost.swift`) -- as each side link is: told the whole manifest first, and only what changed once
/// its other end has said it reads that. (Until 2026-12-24 the calls took no link, and one account
/// served both: every change was said as the whole manifest.)
pub(crate) fn shared() -> Arc<Mutex<Sync>> {
    spatiand_sync::shared()
}

/// The app's link to a host it connects to, and a session's link to this Mac's host: the numbers the app
/// gives the calls below (`spatiand_core.h`).
pub const TO_A_HOST: u32 = 1;
pub const FROM_A_SESSION: u32 = 2;

/// The account of the app's link `link`: numbered apart from the side links', which count from 1.
fn app_link(link: u32) -> u64 {
    (1 << 63) | u64::from(link)
}

/// Whose the other end of each of the app's links is, by its number.
static OTHER_ENDS: Mutex<BTreeMap<u32, Fingerprint>> = Mutex::new(BTreeMap::new());

/// The app's link `link` is with `who` from now on: said by whoever connects it, before the app hears that it is up.
pub(crate) fn link_is_with(link: u32, who: Fingerprint) {
    OTHER_ENDS.lock().unwrap().insert(link, who);
}

/// **Nothing is said on a link to a machine that is off the owner's list, nor taken from it**: the list on the disk is
/// asked, as the side links and the room ask it. A removal is written there with its new key, and the app says what has
/// changed in that folder as soon as it has -- before this Mac has hung up on the one removed, which was told the key.
fn is_removed(link: u32, shared: &std::path::Path) -> bool {
    let other = OTHER_ENDS.lock().unwrap().get(&link).copied();
    other.is_some_and(|who| Roster::is_removed(shared, &who.to_string()))
}

/// What `of` says on the app's link `link`, or nothing to a machine that is off the list. (Asked after too: a new key is
/// written after the removal it is for.)
fn unless_removed(link: u32, sync: &mut Sync, of: impl FnOnce(&mut Sync) -> Vec<ConfigSync>) -> Vec<ConfigSync> {
    if is_removed(link, sync.folder()) {
        return Vec::new();
    }
    let said = of(sync);
    if is_removed(link, sync.folder()) { Vec::new() } else { said }
}

fn reply(messages: Vec<ConfigSync>) -> *mut c_char {
    let text = serde_json::to_string(&messages).unwrap_or_else(|_| "[]".into());
    CString::new(text).map(CString::into_raw).unwrap_or(std::ptr::null_mut())
}

/// The owner's devices, as a JSON array, to be freed with `sp_settings_free`.
#[no_mangle]
pub extern "C" fn sp_roster_json() -> *mut c_char {
    let entries = spatiand_sync::roster::Roster::open_default().all();
    let text = serde_json::to_string(&entries).unwrap_or_else(|_| "[]".into());
    CString::new(text).map(CString::into_raw).unwrap_or(std::ptr::null_mut())
}

/// A device or host of the owner's, as this Mac knows it. `own`: it is this Mac, saying its name.
///
/// # Safety
/// C strings.
#[no_mangle]
pub unsafe extern "C" fn sp_roster_note(fp: *const c_char, name: *const c_char, address: *const c_char, own: i32) {
    let text = |p: *const c_char| if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() };
    spatiand_sync::roster::Roster::open_default().note(&text(fp), &text(name), &text(address), own != 0);
}

/// A host saying itself on the owner's list: its name, and where it can be reached, from its
/// machine's name and port by the rule every host uses ([`spatiand_sync::roster::host_address`]).
///
/// # Safety
/// C strings.
#[no_mangle]
pub unsafe extern "C" fn sp_roster_note_host(fp: *const c_char, name: *const c_char, machine: *const c_char, port: u16) {
    let text = |p: *const c_char| if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() };
    let address = spatiand_sync::roster::host_address(&text(machine), port);
    spatiand_sync::roster::Roster::open_default().note(&text(fp), &text(name), &address, true);
}

/// This Mac has just been paired with a host, by its owner: a member again even if it was removed, as where the room
/// pairs with one. ([`sp_roster_note`] leaves a removed one removed, and the list then took the host away again.)
///
/// # Safety
/// C strings.
#[no_mangle]
pub unsafe extern "C" fn sp_roster_pair(fp: *const c_char, name: *const c_char, address: *const c_char) {
    let text = |p: *const c_char| if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() };
    spatiand_sync::roster::Roster::open_default().pair(&text(fp), &text(name), &text(address));
}

/// Take a device off every machine's list. Whether it was on it.
///
/// # Safety
/// A C string.
#[no_mangle]
pub unsafe extern "C" fn sp_roster_remove(fp: *const c_char) -> i32 {
    if fp.is_null() {
        return 0;
    }
    let which = CStr::from_ptr(fp).to_string_lossy();
    match spatiand_sync::roster::Roster::open_default().remove(&which) {
        Ok(_) => 1,
        Err(e) => {
            log::warn!("{e}");
            0
        }
    }
}

/// `--devices` and the like, from the app's arguments as a JSON array. Whether one was asked for.
///
/// # Safety
/// A C string.
#[no_mangle]
pub unsafe extern "C" fn sp_roster_command_line(json: *const c_char) -> i32 {
    if json.is_null() {
        return 0;
    }
    let args: Vec<String> = serde_json::from_str(&CStr::from_ptr(json).to_string_lossy()).unwrap_or_default();
    i32::from(spatiand_sync::roster::command_line(&args))
}

/// A `ConfigSync` as the app passes it on: a file's bytes as base64, as the host's JSON has all
/// bytes for the app (`host.rs`, `to_app_json`), where serde wants a list of numbers.
fn said(text: &str) -> Option<ConfigSync> {
    use base64::Engine;
    let mut value: serde_json::Value = serde_json::from_str(text).ok()?;
    for at in ["/File/bytes", "/Part/bytes"] {
        if let Some(bytes) = value.pointer_mut(at) {
            if let Some(encoded) = bytes.as_str() {
                *bytes = serde_json::to_value(base64::engine::general_purpose::STANDARD.decode(encoded).ok()?).ok()?;
            }
        }
    }
    serde_json::from_value(value).ok()
}

/// What the other end of the app's link `link` said, a `ConfigSync` (its JSON, as serde writes it).
/// Returns the JSON array of `ConfigSync`s to say back, to be freed with `sp_settings_free`.
///
/// # Safety
/// `json` must be a valid C string.
#[no_mangle]
pub unsafe extern "C" fn sp_settings_said_on(link: u32, json: *const c_char) -> *mut c_char {
    if json.is_null() {
        return reply(Vec::new());
    }
    let text = CStr::from_ptr(json).to_string_lossy();
    let Some(message) = said(&text) else {
        log::warn!("settings: a message from the other end could not be read");
        return reply(Vec::new());
    };
    reply(unless_removed(link, &mut shared().lock().unwrap(), |sync| sync.handle_on(app_link(link), message)))
}

/// The app's link `link` has opened and this end speaks first -- this Mac connected to a host: the
/// manifest, whatever was said before. An array of one `ConfigSync`, to be freed with `sp_settings_free`.
#[no_mangle]
pub extern "C" fn sp_settings_hello_on(link: u32) -> *mut c_char {
    reply(unless_removed(link, &mut shared().lock().unwrap(), |sync| vec![sync.hello_on(app_link(link))]))
}

/// The app's link `link` has opened and the other end speaks first -- a session that keeps the
/// settings, attached to this Mac's host ([`Sync::linked`]).
#[no_mangle]
pub extern "C" fn sp_settings_linked(link: u32) {
    shared().lock().unwrap().linked(app_link(link));
}

/// The app's link `link` has ended: what it was told is let go.
#[no_mangle]
pub extern "C" fn sp_settings_unlinked(link: u32) {
    shared().lock().unwrap().unlinked(app_link(link));
}

/// What changed here since last said on the app's link `link`, if it is open: an array of none or one
/// `ConfigSync` -- the whole manifest the first time, then only what changed to an end that reads
/// that -- to be freed with `sp_settings_free`.
#[no_mangle]
pub extern "C" fn sp_settings_changed_on(link: u32) -> *mut c_char {
    reply(unless_removed(link, &mut shared().lock().unwrap(), |sync| sync.changed_on(app_link(link)).into_iter().collect()))
}

/// # Safety
/// `text` must be what one of the calls above returned, freed once.
#[no_mangle]
pub unsafe extern "C" fn sp_settings_free(text: *mut c_char) {
    if !text.is_null() {
        drop(CString::from_raw(text));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_said_by_a_session_arrives_with_its_bytes() {
        // What the app passes on: bytes as base64. Dropped whole, once, while deletions passed.
        let text = r#"{"File":{"path":"a/b.json","modified_ms":5,"bytes":"aGVsbG8="}}"#;
        match said(text) {
            Some(ConfigSync::File { path, modified_ms, bytes }) => {
                assert_eq!((path.as_str(), modified_ms), ("a/b.json", 5));
                assert_eq!(bytes.as_deref(), Some(&b"hello"[..]));
            }
            other => panic!("read as {other:?}"),
        }
        let deleted = r#"{"File":{"path":"a/b.json","modified_ms":5,"bytes":null}}"#;
        assert!(matches!(said(deleted), Some(ConfigSync::File { bytes: None, .. })));
        assert!(matches!(said(r#"{"Want":{"paths":["x"]}}"#), Some(ConfigSync::Want { .. })));
    }

    /// **A machine that was just removed is told nothing more on the app's links**, the list's new key least of all, and
    /// what it says is not taken; the other link goes on.
    #[test]
    fn a_machine_that_is_removed_is_told_nothing_more() {
        let root = std::env::temp_dir().join(format!("spatiand-mac-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (apps, local) = (root.join("apps"), root.join("local"));
        let new = || spatiand_stream::Identity::new().unwrap().fingerprint();
        let (phone, host) = (new(), new());
        let roster = Roster::open(&apps, &local);
        roster.note(&phone.to_string(), "lost phone", "", true);
        roster.note(&host.to_string(), "host", "somewhere", true);
        // (Of no other test, some of which have sessions of their own meanwhile.)
        let (its, another) = (71, 72);
        link_is_with(its, phone);
        link_is_with(another, host);
        let mut sync = Sync::open(apps.clone(), local);
        let mut hello = |link| unless_removed(link, &mut sync, |sync| vec![sync.hello_on(app_link(link))]).len();
        assert_eq!((hello(its), hello(another)), (1, 1));
        roster.remove("lost phone").unwrap();
        assert_eq!((hello(its), hello(another)), (0, 1), "it was told what is here");
        let from_it = ConfigSync::File { path: "from-it.json".into(), modified_ms: 5, bytes: Some(b"{}".to_vec()) };
        unless_removed(its, &mut sync, |sync| sync.handle_on(app_link(its), from_it));
        assert!(!apps.join("from-it.json").exists(), "what it says was taken");
        let _ = std::fs::remove_dir_all(&root);
    }
}
