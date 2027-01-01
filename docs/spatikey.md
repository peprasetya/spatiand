# SpatiKey, Spatiand's passwords and passkeys

Asked for on 2026-10-29: a password and passkey manager of Spatiand's own. The vault is
encrypted and kept the same on every machine, as the applications' settings are, and is opened
only by a fingerprint. **Every device with biometrics can hold it** (the owner, 2026-11-17: "the
password needs a device with biometrics, so ALL devices with biometrics can have the
passwords"): each Mac with Touch ID, and an Android device with a strong fingerprint or face, once
a device that holds it has added it (or the recovery code has). A device without biometrics -- the
Deck, and the Beam Pro, which has no sensor -- has every use approved by a touch on whichever
holder answers on the same network: never over Tailscale. Today the one holder is the owner's
Mac. An iPhone companion comes later, once there is an Apple developer account.

This is the design every part is built to. What was built, and what was checked, is at the end.

## Why not Apple Passwords

Passkeys in iCloud Keychain are given only to browsers holding Apple's managed
`com.apple.developer.web-browser.public-key-credential` entitlement (a paid developer team and
Apple's approval). A macOS AutoFill credential provider, which could take passwords and passkeys
over from Apple Passwords by Credential Exchange, needs paid signing as well, as does saving
anything into iCloud Keychain from a program: synchronizable keychain items need an
application-identifier that only a provisioning profile gives. Spatiand.app is signed with the
self-signed "HoloFrame Dev" certificate. So SpatiKey is its own store, and a site's passkey made
in SpatiKey is a second passkey for that site, beside the one in Apple Passwords. With a
developer account later: the recovery code saved into iCloud Keychain by SpatiKey itself, the
credential provider, and the iPhone companion.

## Decided (2026-10-29)

| | |
|---|---|
| Name | **SpatiKey** |
| Opening the vault | **A finger only** -- Touch ID on a Mac, a strong (class 3) biometric on Android. No password or PIN standing in: with the lid shut nothing opens. |
| Where it is kept | Encrypted, in the applications' synced folder, so it reaches every Spatiand machine and host. Reading it needs the vault key, which only a holder's finger (or the recovery code) gives. |
| Who holds it (2026-11-17) | **Every device with biometrics**, each with the vault key wrapped to a key of its own behind its sensor. Added by a holder, with a touch there, or by the recovery code. |
| Deck, Beam Pro | Ask a holder: any that answers on the same network. The holder does the work and sends back only the answer. Same network only, proved per request. |
| Recovery | A recovery code shown once at setup. SpatiKey cannot save it into iCloud Keychain without a paid account, so the owner pastes it into Apple Passwords himself, which puts it in iCloud Keychain behind Face ID or Touch ID. |
| First build | The manager; SpatiMesh sign-in (passkeys, filling and saving passwords); typing an entry into any window; 2FA codes (TOTP); Chrome and Firefox extensions, installed the developer way and not published. |
| Not now | Importing from Apple Passwords' CSV (not asked for yet). |

## The pieces

```text
crates/spatikey-core   the library: vault, crypto, entries, TOTP, WebAuthn, the public suffix
                       list, the network rules, the request protocol, the service
crates/spatikey        SpatiKey, the application (an SDK window), and spatikey-host, the
                       browsers' native-messaging host
mac/Sources/Spatiand/SpatiKeyGuard.swift
                       the Secure Enclave key and Touch ID, in Spatiand.app itself
crates/spatiand-mac-core/src/key.rs
                       the service on the Mac, started with the app, behind sp_key_*
android/src/id/prasetya/spatiand/KeyGuard.java, KeyWrap.java
                       the Keystore key and BiometricPrompt, in the APK (a phone with a sensor)
crates/spatiand-android/src/android/key.rs
                       KeyGuard asked over JNI
crates/spatiand/src/spatikey.rs
                       the service on the Deck and on Android (it forwards, or holds the vault
                       where there is a sensor), and the room's half on every platform: typing,
                       the window to type into, the card
third_party/chromium   SpatiMesh's half: patch 0010 (Chromium's password store and WebAuthn on the service);
                       the Rust window program's (crates/spatimesh) was removed on 2026-11-10, and
extensions/spatikey    the Chrome and Firefox extension, built into dist/ by its build script
```

**The service** is the only thing that reads the vault. Every caller -- SpatiKey, SpatiMesh,
the browser extensions, the room -- talks to it over one local socket. On the Mac it runs inside
Spatiand.app from launch, whether or not the room is up, because the Touch ID prompt must come
from the app itself (it names Spatiand), and because SDK apps end with the compositor. On the
Deck and the Beam Pro it runs inside the compositor and forwards every request to a Mac.

## The vault

Kept in the shared folder, `~/.config/spatiand/apps/spatikey/` (`spatiand_app::config::shared()`),
which `spatiand-sync` copies between every two linked Spatiands, newest file winning.

```text
apps/spatikey/vault.json               who the vault is: {"v":1,"id":<16 hex>,"created":ms,"by":<fp8>}
apps/spatikey/entries/<32 hex>.json    one entry each: {"v":1,"id":..,"n":<b64 nonce>,"c":<b64>}
apps/spatikey/devices/<fp64>.json      each holder, a device that opens it with its own biometrics:
                                       name, kind (mac-touch-id, android-biometric), its key's
                                       public half, the vault key wrapped to it, when added, by
                                       which holder; a removed one is a tombstone ("removed": true)
apps/spatikey/requests/<fp64>.json     a device with biometrics asking to be added: name, kind, its
                                       new key's public half; buried ("closed") once answered
apps/spatikey/recovery.json            the vault key wrapped to the recovery code's own key
apps/spatikey/chain/<16 hex>.json      one change of keys each (a holder removed): the new vault key
                                       wrapped to every holder that stays and to the recovery code,
                                       the key before it sealed under the new one, who was removed
local/spatikey/touch-id.json           this holder's key (a blob only its own Secure Enclave, or
                                       the Keystore alias only this app, can use) and its wrap of
                                       the vault key
local/spatikey/follow.json             which of the vault's keys this holder is at: the change's
                                       name, its wrap of that key, and a proof only that key makes
local/spatikey/own-vault.json          (a holder) its own copy of vault.json and recovery.json, and the
                                       public keys of the vault's holders: which vault it holds,
                                       whatever the synced folder names ("2026-12-28", at the end)
local/spatikey/left-vault-<id>.json    the same of a vault this device held and moved from
local/spatikey/asking.json             while this device waits to be added: its key's blob
local/spatikey/settings.json           how long a touch lasts; how long an open SpatiKey stays open
local/spatikey/allowed.json            (a holder) devices allowed to ask it, by fingerprint and name
local/spatikey/approvers.json          (Deck, Beam Pro) the holders this device asks, likewise
```

**One file per entry**, because the synchroniser keeps the newest *file*: two entries saved on
two machines while apart must both survive, and a whole-vault file would lose one. Files are
small (an entry is padded to a multiple of 256 bytes and kept under 64 KiB) because sync drops
files over 4 MiB and a host closes a session whose message passes 1 MiB. A deleted entry is
rewritten as a tombstone (`deleted: true`, everything else emptied), not removed, so the
deletion travels as the newest version rather than depending on the synchroniser noticing.
Writes go through a hidden `.<name>.<pid>.new` file, `fsync`, then rename, and the file's time
only moves forward (the previous time plus a millisecond if the clock says otherwise).

**Keys.**

* The *vault key* (VK) is 32 random bytes and is never written anywhere in the clear.
* The *entry key* is HKDF-SHA256(VK, salt = the vault id, info = `spatikey entries v1`).
  Each entry is ChaCha20-Poly1305 under it, with a random 12-byte nonce and the associated data
  `spatikey/1/<vault id>/<entry id>`. A file moved to another name or vault does not open.
  Authenticated encryption is also what stops a host holding the synced files from forging or
  altering an entry: everything in `apps/` lands on deepmagpie too.
* **Touch ID** wraps VK to a P-256 key made inside this Mac's Secure Enclave, with access control
  `.privateKeyUsage` + `.biometryCurrentSet` (Touch ID only; adding or removing a finger retires
  the key, and the recovery code sets Touch ID up again). The key is not kept in the keychain --
  that would need entitlements a self-signed app cannot have -- but as CryptoKit's
  `dataRepresentation`, a blob only this Secure Enclave can use, in `local/`. The wrap is ECIES,
  all in Swift (`SpatiKeyGuard.swift`): an ephemeral P-256 key, ECDH with the Secure Enclave key,
  HKDF-SHA256 (salt `spatikey`, info = ephemeral public ‖ Secure Enclave public, both X9.63),
  AES-256-GCM with the associated data `spatikey touch-id v1`; stored as ephemeral public (65) ‖
  nonce (12) ‖ ciphertext (32) ‖ tag (16), base64. Unwrapping is an ECDH inside the Secure
  Enclave, which asks for the finger.
* **Every holder's wrap is that one**, whatever its kind: an Android holder's key is a Keystore
  P-256 key for key agreement, and the same ECIES is written three times -- `SpatiKeyWrap` in
  Swift, `KeyWrap.java`, and `crates/spatikey-core/src/holders.rs` (wrapping only, which needs only
  the public half: what a holder does when it adds another). `tests/known_answers.rs` opens a wrap
  CryptoKit made; a wrap Rust made was opened by CryptoKit and by `KeyWrap` (2026-11-17).
* **The recovery code** is 25 Crockford base32 characters (125 bits), shown as five groups of
  five. Argon2id (64 MiB, 3 passes, 1 lane, a random 16-byte salt) of the code, without dashes and
  in capitals, gives 32 bytes. Since 2026-11-18 (**version 2**) those make a P-256 key of the
  code's own (SHA-256 of `spatikey recovery key v2`, a count and the 32 bytes; the first count
  that gives a valid key), and VK is wrapped *to its public half* with the holders' ECIES
  (associated data `spatikey recovery v2/<vault id>`): `recovery.json` holds the salt, the
  public key and the wrap, so a holder that has a new VK wraps it to the same code without
  knowing the code. Before (**version 1**, still read, never written) the 32 bytes were a
  ChaCha20-Poly1305 key wrapping VK itself (associated data `spatikey recovery v1/<vault id>`),
  which only the code can do again for another VK. Reading a code accepts small letters, spaces,
  and O/I/L for 0/1/1, as Crockford's alphabet intends. All the cryptography but Argon2 is the one
  BoringSSL that every program shares (since 2026-12-29; aws-lc before, and `p256` for the code's
  ECDH). Nothing kept has another form for it: a vault of before is in the tests
  (`tests/before_boringssl.rs`), and `tools/old-and-new.py` has each read and write the other's.

**An entry**, once decrypted (the padding is a `pad` field beside it):

```json
{"kind": "login", "title": "GitHub", "sites": ["github.com"], "apps": [],
 "username": "paulus", "password": "...", "notes": "",
 "totp": {"secret": "JBSWY3DPEHPK3PXP", "digits": 6, "period": 30, "algorithm": "SHA1",
          "issuer": "GitHub", "label": "paulus"},
 "passkey": null,
 "created": 1793241047000, "changed": 1793241047000, "changed_by": "0b8dfc23",
 "version": 1, "deleted": false}
```

`kind` is `login`, `passkey` or `note`. A passkey is its own entry:
`{"rp_id", "rp_name", "credential_id" (base64url), "user_handle" (base64url), "user_name",
"user_display", "key" (PKCS#8, base64), "alg": -7, "sign_count": 0}`. `sites` are what a page
must belong to (domains, each covering itself and the names under it, or full origins for a site that
needs an exact match; what a page's login is kept for is its host: "2026-12-28", at the end);
`apps` are window application ids (Steam's is `steam`), for typing into windows.

## Asking for something

The protocol is the same on the local socket and between devices: each message is a 4-byte
big-endian length and then JSON, a request of at most 512 KiB, an answer of at most 16 MiB. A request is `{"id": n, "op": ..., ...}` and its answer
`{"id": n, "ok": {...}}` or `{"id": n, "err": {"code": ..., "message": ...}}`. The local socket
is `$SPATIKEY_SOCKET`, else `$XDG_RUNTIME_DIR/spatikey.sock`, else on the Mac
`~/Library/Application Support/Spatiand/spatikey.sock`, else `/tmp/spatikey-<uid>/spatikey.sock`
(a folder made 0700 and listened in only while it is this user's alone). It accepts this user only
(the peer's uid is checked) and names the asking program in the prompt; a client likewise asks
only a socket that is this user's alone, served by this user's process.

| op | what | asks for a touch |
|---|---|---|
| `status` | is there a vault; can this machine open it; which Macs could approve, and are they on this network | no |
| `setup` | make the vault on this Mac, set up Touch ID, give the recovery code | yes (to enrol) |
| `open` | open SpatiKey: a session, and every entry's summary | yes |
| `close`, `list`, `get`, `put`, `delete` | in an open session | no |
| `totp` | a 2FA code, in a session or alone | alone: yes |
| `fill` | the logins for a page's origin | yes |
| `save` | save a login a page has just used | yes |
| `passkey_create`, `passkey_get` | WebAuthn, given the origin and the hash of clientDataJSON | yes |
| `profile_unlock` | a finger's yes to opening a browser profile's locked windows; nothing of the vault leaves | yes, always a new one |
| `type` | type an entry's fields into a window | alone: yes |
| `target` | the window that had the focus before SpatiKey's own | no |
| `recovery_new`, `recover` | a new recovery code; set Touch ID up again from the code | session / the code |
| `devices`, `forget_device` | devices that may ask this Mac, the holders and the requests; removing one (a holder removed: new keys for the vault, answered `{rekeyed, recovery_code?, left_out?}`) | session (removing a holder: a new touch) |
| `find`, `pair_with`, `pair_confirm` | (a device that asks a holder) the holders answering on this network; pairing with one, answered with the six digits; the buddy's word on them, answered once the holder has let it in | no: the holder's owner says yes there |
| `pair_commit`, `pair_reveal`, `pair_agree` | (between devices) a pairing's three steps, "Pairing" below; `pair`, the way before 2026-12-04, is refused | the owner's Allow, and the device's yes |
| `holder_request` | (a device with biometrics that does not hold the vault) make its key, ask to be added; the six digits | no |
| `holder_approve`, `holder_refuse` | (a holder) add a device that asked, if it shows the digits given; or turn it down | session and a new touch / session |
| `vault_keep`, `vault_move` | (a holder, when another vault has arrived from a linked device) keep this one: put it back in the synced folder; or move to the other, with its recovery code | a new touch / the code |
| `settings` | how long a touch lasts (0, 60 or 300 s); how long SpatiKey stays open (default 300 s) | session |

From another device, `recovery_new`, `forget_device`, `holder_approve`, `holder_refuse`, `vault_keep`,
`vault_move` and a change of `settings` are refused: they are done on the holder itself ("What a paired device may do", below).

**A touch, and how long it lasts.** By default every use asks. The setting lets one touch cover
what follows within 60 or 300 seconds, by keeping the evaluated `LAContext` alive that long. An
open SpatiKey window is a *session*: one touch, and the vault stays open for that window only
until it closes or has sat unused for the idle time, which the computer's sleep counts toward
(`spatikey_core::clock`); the Mac keeps the entry key in memory for
it, and nothing else. A fill, a passkey, a save, a type from outside a session asks each time.

**What the prompt says.** macOS writes "Spatiand is trying to ..." and SpatiKey finishes the
sentence from the request: "sign in to github.com with a passkey", "fill in your password for
github.com on Steam Deck", "type your Steam password into Steam". The origin shown is the one the
page's engine reported (SpatiMesh) or the browser reported (the extensions), never the page's own
claim.

## Every device with biometrics holds the vault

Built 2026-11-17, before a second such device exists ("You can build now, although I have nothing
to test"): the Beam Pro has no fingerprint or face sensor and the Deck none, so the owner's Mac is
the one holder there is.

**One vault, the key wrapped once per holder.** The vault, its entries and its recovery code are
as they were. What makes a device a holder is its record in `devices/<fp>.json`: the vault key
wrapped (the ECIES of "Keys") to a key of that device's own that only its sensor lets be used --

| kind | key | used after |
|---|---|---|
| `mac-touch-id` | a Secure Enclave P-256 key, `.privateKeyUsage` + `.biometryCurrentSet` | Touch ID, per use (or the touch-lasts setting) |
| `android-biometric` | an Android Keystore P-256 key for key agreement (StrongBox where it agrees keys, else the TEE), `setInvalidatedByBiometricEnrollment` | a class-3 biometric: per use on Android 15+ (the ECDH is BiometricPrompt's CryptoObject); before Android 15, for 5 s after it (see the workarounds) |

-- and its own half in `local/spatikey/touch-id.json` (the key's blob, which nothing but that
device can use). No device credential (password, PIN) stands in for the finger on either.
Other platforms hold nothing.

**Adding a holder** needs a touch on one that holds it already, or the recovery code:

1. On the new device (a Mac with Touch ID, or an Android device with a strong biometric) SpatiKey
   says the vault has reached it and offers *Ask to be added*: its key is made, asking nobody
   (`holder_request`), its blob kept in `local/spatikey/asking.json`, and `requests/<fp>.json`
   written to the synced folder with its name, kind and public key. It shows six digits.
2. On a holder, in SpatiKey's settings, the request is listed with the same six digits. *Add it*
   asks for a new touch there -- whatever an open SpatiKey or a lingering touch would cover --
   and wraps the vault key to the request's public key (`holder_approve`), writing the new
   record; the request is buried.
3. The new device finds its record (its public key in it) when it next looks, and keeps its half:
   it opens SpatiKey with its own finger from then on. SpatiKey's window there moves on by itself.

The six digits are SHA-256 of the vault id, the device's fingerprint and its new public key: they
are what keeps a request honest, since anyone who can write the synced folder (a host holds a copy)
could leave one there with a key of their own. A holder refuses `holder_approve` before any touch
when the digits it is given are not the request's now. Or, on the new device, the recovery code
(`recover`) makes it a holder directly, as it always set a Mac up again.

**Removing a holder** is done from any other holder, with a touch there (`forget_device`): the
vault is given new keys that the removed device never has (the next section), and its record
becomes a tombstone (not a deleted file, so that the removal travels as the newest version
through the synchroniser). The removed device sees the tombstone and lets its half go; it can be
added again, or given the recovery code. A device cannot remove itself.

**A device without biometrics asks any holder that answers.** It pairs with each holder it may
ask, as it paired with the Mac (a holder pairs devices the same way, whatever its kind). For each
request: the holder it asked last, if it answers the broadcast within 0.3 s of the first that
does; else the first to answer. A holder that cannot ask anybody -- one that does not hold this
vault, or whose sensor cannot be used now (a Mac with its lid shut) -- answers `not_here` or
`touch_id_unavailable`, and the next is asked in its place: nobody was asked anything there. The
card in the glasses names the holder being asked: "Touch ID on darkPhoenix to save a password for
github.com", "Fingerprint on Pixel to ...".

**A phone with biometrics that does not hold the vault yet** asks a holder meanwhile, as the Beam
Pro does (`Mode::Both`): what it holds it answers itself, and until then it is a forwarder. A
request that came from another device is answered there or refused, never passed on.

**Nothing changed for the owner's setup.** The existing Mac is holder #1: its record has been in
`devices/` since setup, the vault and the recovery code are untouched, and it opens as before. The
one change in place: a holder whose record is missing from the synced folder (lost, or a vault from
before records) writes it again from its own half the first time it looks
(`a_vault_set_up_with_one_mac_is_taken_as_it_is_and_takes_a_second_holder`).

**Security, unchanged:** every unlock still needs a fresh finger on a holder (or the touch-lasts
window the owner chose); the vault key leaves a holder only wrapped to another holder's key, which
needs that holder's finger to open; on Android it is never put in a Java string (Java makes the
key, Rust wraps to it; an unlock hands the key back as a byte array that is then overwritten);
devices without biometrics never see it.

## Removing a holder makes new keys

Built 2026-11-18 (`crates/spatikey-core/src/vault/rekey.rs`). Until then removing a holder took its
wrap away and left the vault key as it was: a removed device that had kept the key, or its own
half and its old wrap (it lets them go, but a stolen one would not), still opened any copy of the
vault it could get.

**What the removing holder does**, after its touch (which gives it VK):

1. Makes a new vault key, and one file, `chain/<id>.json`: the new key wrapped to every holder
   that stays (to their public keys: none of them is asked for anything) and to the recovery
   code's public key; the old key sealed under the new one; who was removed; and an HMAC over all
   of it under a key derived from the new one (HKDF info `spatikey seals v1`). **That one file,
   written whole (hidden file, fsync, rename), is the change**: before it there is the old vault,
   after it the new one.
2. Then, each a step that doing twice changes nothing, and each done again by whichever holder
   next opens the vault if it was not finished (`Vault::settle`, run after every unlock): its own
   place (`follow.json`), the removed device's tombstone, the remaining holders' records (their
   new wraps, sealed under the new key), `recovery.json`, and every entry sealed again under the
   new key. An entry sealed again is the entry it was (its version, when it changed, by whom) and
   its file's time moves by one millisecond, not to now.

**A holder that was away** finds, at its next unlock, a change that follows from the key it is
at, with a wrap for its own key. It takes *that* wrap to its sensor -- one touch, as ever -- and
believes the key that comes out only if the sealed keys lead from it back to the key it had,
checked against a proof it kept in `local/` where nothing synced can touch it. An open SpatiKey
whose key has been overtaken is told `bad_session` ("the vault's keys were changed on another
device: open SpatiKey again"). Sessions on the removing holder itself go on, with the new key.

**Why nothing is lost, and nothing is unreadable.** The synchroniser keeps the newest file and
sends a folder's files by name. `chain/` comes before `devices/` and `entries/`, so a device has
the change of keys before any entry sealed under them. An entry changed on a device that had not
heard of the new key arrives sealed under the old one and newer than the copy sealed again here
(which is why sealing again does not move a file's time to now): the new key carries the old one,
so every holder reads it at once, and the next to open the vault seals it again. Going the other
way is what must not be possible and is not: nothing sealed under an old key gives a newer one.
An entry file names the key it is sealed under (`"k"`, left out for the vault's first key), as a
hint only; the seal itself is what says.

**The recovery code keeps working, without being typed**, because since 2026-11-18 the vault key
is wrapped to a public key the code makes (see "Keys"). **A vault from before -- the owner's --
has a version 1 record, which only the code itself can carry over.** So the first removal on such
a vault either is given the code (`forget_device`'s `recovery_code`: the code stays, and a wrong
one removes nobody), or makes a **new recovery code**, answered once and shown as at setting up
(SpatiKey's window does this: "The recovery code before opens it no more: save this new one").
Either way the record is version 2 from then on, and later removals need neither. A new code
from SpatiKey's settings (`recovery_new`) also writes version 2, on any vault, at any time: doing
that once, before ever removing a device, is all an existing vault needs.

**Who the new key is wrapped to** is not read off the synced folder on trust: anything that can
write it (a host holds a copy; so does a removed device still linked) could leave a record with a
key of its own. A holder's record is now sealed (`seal`, an HMAC under the vault key it wraps) by
the device that had that key -- the holder that added it, or itself after the recovery code --
and a change of keys wraps the new key only to records sealed under the key being left (or named
by the change that made that key), and to the removing holder itself from its own half. Records
from before 2026-11-18 have no seal: such a holder (none exists but in test rigs; the owner's one
Mac is the remover and needs none) is left out and named in the answer (`left_out`), to be added
again. A holder left out, like a removed one, lets its half go when it sees entries sealed under
keys it was not given.

**Security.** After the change: the removed device's wrap is in no synced file; its key opens no
wrap in the folder; the old vault key opens no entry as the vault now is, and gives no newer key;
the recovery record gives it nothing (a salt and a public key). What it still has is what it had:
whatever it already copied, sealed under the old key. Three things it could try, and what stands
against each:

* *Leave a record for a key of its own before it is removed.* It was a holder then, and a holder
  can add holders: the seal does not stop it. The list of devices that open SpatiKey, in the
  settings where the removing is done, is what the owner checks.
* *Pass off a change of keys of its own.* To a holder already at the new key it is nothing: it
  does not lead back to that key, which the removed device never had. To a holder still at the
  old key (away since before the removal) it leads back as well as the real one does, since the
  removed device had that key. Such a holder, seeing two changes that both check out, **follows
  neither**, lets its half go and says so (`rival`: "add it again from the one you trust"), and is
  added again with the six digits. One that is shown only the false one -- the real one kept from
  it -- would follow it. **Unlink a lost device from Spatiand (the roster) as well as removing
  it**: unlinked, it cannot write the synced folder at all.
* *Write entries under the old key.* Holders read old-key entries (that is what keeps a real
  change made elsewhere), so a removed device that can still write the folder can replace or
  bury entries it already knew. It learns nothing by it, and before this change it could do the
  same and read everything besides.

The proper alternative for the last two, not built: every holder with a signing key of its own
that needs no touch, its public half in its sealed record, and entries and changes of keys signed
by it -- an old-key entry taken only from a holder that stays, a change of keys only from one the
follower already knew. Two holders each removing somebody while out of touch with each other also
show as rivals to a third: the same answer, add again from the one that is to be believed.

**Every holder must run a SpatiKey that knows this**: an older one keeps sealing under the
vault's first key (its entries are read and sealed again, so nothing is lost) and reads nothing
sealed under a newer one.

## The Deck and the Beam Pro ask a holder

The rule the owner gave: the holder's sensor must be within reach, so a request is answered only
from the same network, and Tailscale is not that. Below, "the Mac" is any holder: what is said of
it is done by an Android holder the same way.

**An address is not proof.** Tailscale's subnet routes carry ordinary private ranges here: this
Mac reaches 192.168.10.0/24 and 192.168.11.0/24 through `utun7`, and the home 192.168.1.0/24 is
advertised into the tailnet as well. deepmagpie once saw the Beam Pro arrive as 192.168.10.28 --
almaserver, the subnet router -- an on-link neighbour by every address test. So:

* **Finding the Mac is a broadcast.** The device sends `SPATIKEY1 ASK <nonce> <fp> <name>` to
  UDP 47611 at 255.255.255.255 and at each network's own broadcast address. A broadcast does not
  cross a router or a tunnel. The Mac answers `SPATIKEY1 HERE <nonce> <fp> <port> <name>` from the
  network it arrived on, and writes down the sender, its network and the time -- but only if the
  packet was sent *to a broadcast address* (read with `IP_RECVDSTADDR`/`IP_PKTINFO`), arrived on
  an interface that can broadcast and is not point-to-point, loopback or a tunnel address
  (100.64.0.0/10, fd7a:115c:a1e0::/48), and came from inside that interface's own subnet.
  Interfaces are judged by their flags and addresses, never their names (utun numbers change).
* **Asking is QUIC** on UDP 47612, with the same pinned certificates as the rest of Spatiand
  (`spatiand_stream::transport`), the ALPN `spatikey/1`, connection migration off, one stream per
  request. For every request the Mac checks again that the peer's address is on one of its LAN
  interfaces and was heard broadcasting within the last two minutes; the device broadcasts again
  before each connection and every minute while connected. A request that fails is refused with
  `not_same_lan`.
* **A device paired with this Mac as a host may ask too**, with no second pairing (the owner, 2026-10-31): the same
  certificate, and each use still wants a finger on the Mac and the device on its network. Forgetting such a device is
  the host's to do, for now. Devices that are not hosts' pair as follows.
* **Who else may ask** is SpatiKey's own list: pairing the Beam Pro with the Mac *as a
  host* would make it take the Mac's windows over from the Deck. A device pairs with SpatiKey on a
  Mac once, on the same network, both showing the same six digits and both people saying yes
  ("Pairing", below). Only then is each written down: `allowed.json` on the Mac, `approvers.json`
  on the device.
* **The Mac decides, not the device.** The Mac never trusts what a device says about being near;
  the device's own checks only save a wasted prompt.

**What a paired device may do** (2026-12-04). A security review found that a paired device could
do from afar what changes who opens the vault: ask for a new recovery code (`recovery_new`, which
handed the new code back to the device and quietly voided the one the owner had saved), change
the settings (SpatiKey kept open unused up to a day), and remove devices (`forget_device`). The
owner chose: **"Limit them: Devices fill and save passwords; recovery code, settings and removing
devices only on the Mac. Touch ID each time a device opens the vault."** So a request from another
device for `recovery_new`, a change of `settings` or `forget_device` is refused `not_here`, before
anybody is asked anything: "a new recovery code is made in SpatiKey on darkPhoenix itself",
"SpatiKey's settings are changed on darkPhoenix itself", "devices are removed in SpatiKey on
darkPhoenix itself". So are `holder_approve` and `holder_refuse` ("devices are added or turned
down ..."): adding a device that opens every password is the same kind of thing as removing one,
and its touch is on the Mac anyway -- a step past the three the owner named, which this session took
for his "only on the Mac". What filling and saving need is as it was: opening SpatiKey, listing,
reading, adding, changing, deleting and typing entries, filling a page, saving a login, passkeys,
one-time codes, a profile's unlock, and reading the settings and the devices (SpatiKey's window
keeps itself open by asking the settings). **Every opening from a device is a finger of its
own**, whatever touch lasts on the Mac for its own asking: so it already was (a device's request
lingers 0 since 9f782e1, the Mac's Touch ID asks anew at 0, and Android asks every time), and the
Mac's network side now never hands a device's request on with no device named -- one its list
named by nothing was taken for the Mac's own, which a lasting touch covers and which may change all
of the above. SpatiKey's settings page on a device shows the holder's settings and devices, to
look at, and offers none of their changes: "These are changed in SpatiKey on darkPhoenix, as is the
recovery code." Checked on deepmagpie: `tests/service.rs` (each power refused from a device, with
nothing changed and no finger asked; the same done on the Mac itself; a device's every opening a
finger of its own while a touch lasts for the Mac's), `tests/remote.rs` (a device the list names by
nothing still named as one), the window's settings page (`open.rs`), each failing with its part
taken out; and SpatiKey's real window on a stand-in Deck asking a stand-in Mac over QUIC on
loopback, in the snapshot room: opened with a fresh touch on the Mac, the list, an entry typed into
the window the buddy was in, and the settings page as above.

The Beam Pro's Tailscale accepts subnet routes by default, so at home its packets to the Mac may
go into the tunnel and arrive from the router's address, and be refused. Its socket is bound to the
Wi-Fi network when Android allows it (`android_setsocknetwork`); otherwise SpatiKey says so and
names the two cures: exclude Spatiand from Tailscale, or turn off its subnet routes.

## Pairing

Since 2026-12-04. The six digits used to be SHA-256 of the two certificates' fingerprints alone,
and both fingerprints are public on the network: every `ASK` and `PAIR` broadcast carries the
device's, and the Mac answers any broadcast with its own. A certificate could be ground to make
any six digits wanted (about a million tries, under a second), and the Mac let a device in on its
owner's Allow alone -- the device's own comparison never reached it. So something on the network
could (a) race the Deck's `PAIR` with a ground certificate called "Steam Deck", the Mac's alert
showing the very digits the Deck was showing; or (b) sit in the middle, answering the Deck's
broadcast as the Mac with one ground certificate and pairing with the Mac as a second, both
screens agreeing. Neither was tried; both follow from the code. The owner chose (2026-12-04):
**"Keep comparing digits"** -- the same look, digits that cannot be worked out beforehand, and
the Mac waiting for the device's yes too.

**How a device pairs now** (`remote.rs`), on the pinned connection the `PAIR` broadcast lets
through, after its handshake -- when each end has both fingerprints, as that connection has them:

1. `pair_commit {name, commit}`: the device makes 32 random bytes, *nD*, and sends only
   `commit = SHA-256("spatikey pairing v2 commit" ‖ nD ‖ fpDevice ‖ fpMac)`. The Mac takes the
   `PAIR` window and its one pairing at a time, and answers 32 random bytes of its own, *nM*.
2. `pair_reveal {nD}`, sent only once nM has come: the Mac checks it against the commitment, with
   the two certificates of this connection; any other number, or a commitment made over another
   certificate, is refused before anybody is asked. The digits are six from
   `SHA-256("spatikey pairing v2 digits" ‖ fpDevice ‖ fpMac ‖ nD ‖ nM)` (its first eight bytes, as
   a number, modulo a million: "123 456"). The Mac asks its owner with them -- the same alert as
   before: "“Steam Deck” wants to use SpatiKey on this Mac. Make sure it shows 123 456. Each use
   still needs your finger here." -- and gives them to the device, which works them out itself and
   shows them. Nothing is written down yet.
3. `pair_agree {ok}`: the buddy's word on the digits, from the device's "Are they these?". The
   Mac writes the device down only when its owner's Allow and the device's yes have both come,
   over that connection, while it is still open. A No on either side, the connection closing, or
   three minutes (the owner's alert is up three) lets nothing in. The device keeps the Mac in
   `approvers.json` only when the Mac answers that it is let in.

**Why grinding is no use now.** The device's number is fixed by its commitment before the Mac
picks its own, and the Mac's is new each time and comes after. Something in between has to show
each end a certificate of its own, and gets each end's digits only by chance: towards the device
it gives its number before it sees the device's, towards the Mac it commits before it sees the
Mac's. One chance in a million, as six digits are meant to be.

**What the owner sees.** The device shows its digits a moment after the Mac is chosen, while the
Mac's alert is up with the same digits, and asks at once whether the Mac shows these (it used to
ask only after the Mac's Allow). After its yes it waits for the Mac's Allow, and is paired when
both have said yes, in either order. The Mac's alert is as it was. A No on the device leaves the
Mac's alert up until it is answered -- its Allow then lets nothing in -- because nothing in
SpatiKey's Rust can take an alert down: that would be a change to `SpatiKeyGuard.swift`.

**Older and newer.** Devices paired before stay as they are: `allowed.json` and `approvers.json`
are untouched, and a paired device asks as it did. A device from before asking a Mac with this
asks `pair`, the older way, and is refused before the owner is asked, in words its window shows:
"SpatiKey could not do what was asked (darkPhoenix pairs only with a newer Spatiand: update
Spatiand on this device, then pair again)". A device with this pairing with a Mac from before:
that Mac does not know `pair_commit` ("not a request"), and the device says "Update Spatiand on
darkPhoenix to pair this device: it pairs the older way, which is no longer safe". It never falls
back to the older way.

**Checked** (2026-12-04, on deepmagpie): `tests/remote.rs` over QUIC on loopback -- the owner's
Allow alone letting nothing in until the device's yes, and the device's yes waiting for the
owner's; a No on either side, the device gone before its yes, and the device gone after its yes
before the owner's, each letting nothing in; a number other than the one committed to, a
commitment made over another certificate, a number with nothing committed to, each refused with
the owner never asked; an older device told to update, its owner not asked; a stand-in for an
older Mac answering as every Mac since 2026-10-29 does, the device saying to update it and never
asking `pair`. Known answers for the commitment and the digits, worked out apart (Python). The
code before this change (aafec733) built beside this one in a rig of its own, in one process on
loopback: an older Mac with a newer device and a newer Mac with an older device each refused in the
words above, neither owner asked, nothing written down; devices paired before asking across the two
as they always did. SpatiKey's window (`--demo=deck`) in the snapshot room: no digits until both
numbers are known, then the digits and the question, then the wait for the Mac's Allow. **Not
checked:** two real devices on a LAN, and the Mac's alert, which is unchanged Swift.

## SpatiMesh

Until 2026-11-10 SpatiMesh was a Rust window over WPE, which had no WebAuthn, and SpatiKey's page half (an
isolated-world script stamping the origin, a key button in the window) was written for it; it is removed with it.
SpatiMesh is Chromium now: next section.

## SpatiMesh on Chromium

Chromium has its own password manager and its own WebAuthn, so here SpatiKey is what they keep things in
(patch 0010); nothing is injected into pages, and the origin is always the browser's own.

**Nothing of the vault is kept on this disk**, not even which sites it has a login for, because the vault
cannot say so without a touch. `SpatikeyPasswordStoreBackend` wraps Chromium's password store:

* A login form is told there may be one: a credential with the name `SpatiKey` and a placeholder for a
  password, shown in the field as "Fill from the vault, with a touch". Chromium's fill-on-account-select is on,
  so opening a page asks for nothing.
* Choosing it asks `fill` for the frame's origin. One login is filled; several are offered in the same popup
  with no second touch, and let go of when it closes. Refused or no match says why, in an infobar on the tab.
* Submitting what was just filled saves nothing: the site and a salted hash of the password are remembered in
  memory for half an hour, so there is no false "Update password?".
* A typed login gets Chromium's own "Save password?"; Save calls `save`. `Login Data` stays empty of passwords.
  "Never for this site" and HTTP authentication stay in Chromium's own store: its dialog cannot ask for a touch.
* A page never receives the placeholder through the Credential Management API.
* "Manage passwords" and `chrome://password-manager` open SpatiKey's own window.

**Passkeys** are `device/fido/spatikey/`, the platform authenticator on Linux, as Touch ID is on a Mac.
`isUserVerifyingPlatformAuthenticatorAvailable` says yes when there is a vault this machine opens or a Mac to
ask. No dialog comes first: the service's own touch names the site, and several accounts go to Chromium's
account sheet. A request with no list of its own is told of one passkey standing for all of them, which is also
the line offered in a login field for `mediation: "conditional"`. Security keys are reached by Chromium's dialog
when the site asks for cross-platform or after a failure.

The program runs as `spatimesh`, not `chrome`, because the service names who is asking from what is running.

Checked in the Deck's test room against `examples/soft-service` (2026-10-30): a passkey made, signed in with and
without the site's list, refused when excluded; a login filled, chosen from two, submitted with no save question;
a typed login saved through the bubble with `Login Data` at 0 rows; Manage passwords opening SpatiKey. Not checked:
a real touch, and the Deck asking the Mac over the air.

## The extensions

`extensions/spatikey` builds `dist/spatikey-chrome` (Manifest V3) and `dist/spatikey-firefox`
(Manifest V3 with Firefox's background scripts, id `spatikey@prasetya.id`). The same two scripts
run in them: `webauthn.js` as a `world: "MAIN"` content script, wrapping the browser's own, and
the forms half as an ordinary content script. The background script asks `spatikey-host` (native
messaging), which relays to the service's socket. **The origin comes from the browser**
(`sender.origin`), never from the page. Installed the developer way: Chrome's "Load unpacked"
(the manifest carries a fixed key, so the extension's id, and the host manifest naming it, stay
the same), and Firefox Developer Edition with signatures off, or a temporary add-on in Firefox.
`tools/spatikey-browsers.sh` writes the native-messaging host manifests for Chrome, Chromium,
Brave, Edge and Firefox on the Mac and on Linux.

## Typing into a window

SpatiKey's entry page has "Type into <window>": the window that had the focus before SpatiKey's
own. The room types it with the seat keyboard, as dictation does, but strictly: a character the
room's keyboard cannot type stops the whole thing before a key is sent (dictation would quietly
drop it), and nothing is typed unless the focus is still on that window. Mac windows are typed as
Unicode key events by the Swift half, so any character and any keyboard layout work; there the
room names the window itself (not only its application), the Swift half brings it forward and
asks Accessibility whether the frontmost application's focused window is that one, before the
first piece and before each one after, and types nothing more when it is not.

## The holder's half

`SpatiKeyGuard.swift` holds the Secure Enclave key and asks for Touch ID; the service in
`spatiand-mac-core` calls it through one callback and takes the answer back (`sp_key_start`,
`sp_key_answer`), the pattern of `SP_DESCRIBE`. On Android `KeyGuard.java` is asked the same
questions in the same JSON (`android/key.rs`, over JNI). Both go through spatikey-core's
`platform` (`AppGuard`): unlock, enroll (the Mac's), can-touch, allow a device, and make a key
with nothing wrapped to it (to ask to be added). When the glasses are on the Mac, macOS's own
Touch ID panel is meant to be brought into the room as a "macOS asks" window; the owner found it
staying on the Mac's virtual screen, out of sight (2026-11-16), which is why the card below is
there whoever asks.

## The card while a finger is wanted

Asked for on 2026-11-16: "I do not see the dialog that needs the Touch ID. It shows in the virtual
screen, out of my awareness... such a dialog should be shown in the glasses... even if I use
Deck/Beam Pro... But I do not want it to conflict with other features."

**Whenever SpatiKey waits for a finger on the Mac, the room the buddy is in shows a card saying
so**: "SpatiKey / Touch ID on your Mac to save a password for github.com". The same on every
platform, from one piece of code:

* **What it says, and when** is spatikey-core's (`Service::with_card`): the Mac's service puts it
  up through its guard around every Touch ID prompt -- unlocking and enrolling, for this Mac's own
  programs and for other devices' ("... to open SpatiKey in Chrome on Steam Deck") -- and the Deck's
  and the Beam Pro's forwarding service around every request to the Mac that may want a finger
  (`finger_wanted`). It goes when the answer comes. If the finger did not come -- cancelled, not in
  time, Touch ID not there, the fingers changed -- the card's last word says so for four seconds
  ("Did not save a password for github.com: Touch ID was cancelled"); any other refusal is the
  asking program's to say. Two requests waiting at once on a device: the newer's card, then the
  older's again when the newer is answered.
* **How it is shown** is the room's (`crates/spatiand/src/spatikey.rs`, compiled into the Deck's,
  the Beam Pro's and the Mac's room alike): it shows once the asking has gone on 0.3 s (a touch
  still covered by the one before is answered at once, and a card for a frame says nothing), for
  two minutes at most. **It goes over every other card** -- dictation's, the assistant's, the
  Mac's or the phone's notifications, a host's -- and, since each frame asks SpatiKey first and
  the others only when it is empty, the card it covered is back as it was once it goes. A press on
  it does nothing and reaches nothing under it (`owns_notice`): dictation's text is not typed into
  a terminal, a notification is not opened. It takes no focus and no input.
* **The Mac's desktop (2D) shows no card**: the room draws it only in the glasses, and on the
  desktop macOS's own panel is in view. The Mac's room has the card once the glasses have been on
  in that run of the app (the room sets the hook on its first frame). On the Deck's desktop session
  (`desktop_service`) the card and its last word are the desktop's notifications.

**Why the Mac's room showed nothing before**: the Mac's service put a card up only for a request
*from another device* (`unlock_lingering`'s `elsewhere`). A request from the Mac itself -- SpatiMesh
saving a password, SpatiKey's window opening -- was taken to be seen in macOS's panel on the Mac's
screen, which in the glasses is not seen.

Looked at in the snapshot room with `SPATIAND_SNAPSHOT_TOUCH=<seconds>[,no]`: SpatiKey's service in
the room's process as the Mac runs it, at `SPATIKEY_SOCKET`, with a new vault and Touch ID stood in
for by a wait that then says yes (or no); a program on the socket asks, and the frame is taken while
it waits or after.

Checked on 2026-11-16, in deepmagpie's (the Deck's) and littleotter's (the Mac's) snapshot rooms with
SpatiQuill and dictation into it: the card over dictation's waiting text, a press on it typing
nothing; dictation's card back once the touch was answered, and a press then typing its text; the
last word after a "no". Unit tests for what the card says and when, two cards at once, the Mac's
own asking through the app's callback, and the room's timing. Not checked: a real Touch ID panel,
the glasses themselves, the Deck and the Beam Pro asking a real Mac (the Beam Pro's room is the same
code, type-checked).

## What was built, and what was checked (2026-10-29)

Built: everything above. `crates/spatikey-core` (vault, recovery code, service, socket, WebAuthn,
TOTP, the public suffix list, the network rules and the Deck's and Beam Pro's asking);
`crates/spatikey` (the window and `spatikey-host`); `SpatiKeyGuard.swift` and
`spatiand-mac-core/src/key.rs` (the service in Spatiand.app from launch); the room's half
(`crates/spatiand/src/spatikey.rs`, with Mac windows typed as Unicode by `SpatiKeyTyping.swift`);
SpatiMesh's half (`browser/keys.rs`, `credentials/cred-world.js`, the engine's message handler);
the Chrome and Firefox extensions (`extensions/spatikey`, `tools/spatikey-browsers.sh`).

| Checked | How |
|---|---|
| The library | 91 tests, the cross-module ones included (`cargo test -p spatikey-core -- --include-ignored --skip a_real_broadcast --skip a_kept_connection`) |
| WebAuthn's output | signatures verified with BoringSSL and OpenSSL; the attestation object read back |
| Same network only | a real broadcast on this Mac's Wi-Fi (en0) answered and paired in one process; utun7 never counted as a LAN |
| The Mac's Secure Enclave key | made with `.biometryCurrentSet` and restored, with no prompt; the wrap format against a software key |
| The service in Spatiand.app | starts at launch, its socket answers `status` (no vault yet, Touch ID can set one up) |
| SpatiMesh on WPE (until 2026-11-10; historical), passkeys | in the test room against `examples/soft-service` (Touch ID stood in for): a page made a passkey and signed in with it, clientDataJSON's origin the isolated world's |
| SpatiMesh on WPE (until 2026-11-10; historical), passwords | the key button lit on a focused login field; pressed, the right login filled |
| The extensions | 50 tests, in headless Chrome and Firefox (`node --test extensions/spatikey/test/*.test.js`) |
| The window | every screen in the test room with `--demo` |

Not yet checked: a real touch (setting the vault up is the owner's, in SpatiKey's window, as it
shows the recovery code); the Deck and the Beam Pro asking the Mac over the air; typing into
windows in the live room; the extensions against the real `spatikey-host`; the save question
after a real login.

**Every device with biometrics (2026-11-17): what was checked.** `tests/holders.rs`, with holders
whose keys are software P-256 keys doing the very ECDH a Secure Enclave or a Keystore does: a phone
asking, added by the Mac with a touch (refused before the touch for other digits, nothing added
on a "no"), then opening the same vault with its own finger and what each saves the other reads; a
holder removed with a touch, letting its half go, and made one again by the recovery code; a vault
laid out as the single-Mac SpatiKey left it, taken as it is (no file rewritten, the same recovery
code) and given a second holder; a Deck paired with both asking over QUIC on loopback, the card
naming whichever answered, the one asked last asked again, the other asked when the first's sensor
cannot be used, and the one left when the other leaves the network. The wrap format three ways
(CryptoKit on littleotter, Android's `KeyWrap` on a JVM, Rust). The soft-service rig with two
holders over one folder (`soft-service <folder> <socket> <name> android`), driven over their
sockets: asked, added, both opening, removed. `cargo ndk check` of the Beam Pro's room, and the
APK's Java compiled. **Not checked:** a real Touch ID or BiometricPrompt, any Android device with a
sensor (none here), a second Mac, the window's new screens in the room.

**Removing a holder makes new keys (2026-11-18): what was checked.** On deepmagpie: seven unit
tests (`vault/rekey_tests.rs`) with three software holders, each with its own copy of the synced
folder, met as the synchroniser meets them (newest file wins): a holder removed -- the old key
and the removed one's kept wrap open nothing of the vault as it is, no synced file names its key,
every entry what it was a millisecond later, the holder that was away following with its own
sensor, the same recovery code giving the new key; the change broken off right after its one file,
finished by the remover or by another holder; an entry changed and one added elsewhere under the
old key meanwhile, both kept, both ends byte for byte the same after; a change forged by something
with no key not followed, and a rival one made by the removed device followed by nobody still at
the old key and ignored by the holder at the new; planted and copied holder records left out, and
one sealed under an old key left out of the next change; a version 1 recovery record kept by the
code typed (a wrong code changing nothing) or replaced; keys changed twice followed in one step.
Two more recovery tests (a new key wrapped to the same code without it; version 1 as it was). Two
tests through the service (`tests/holders.rs`): three holders, one removed with a touch, the
remover's open SpatiKey going on, the others' told to open again, the removed one's shut and its
half let go, the phone following with exactly one touch, the removed one made a holder again by
the recovery code and staying one; and a vault with a version 1 record, with and without the code.
The existing tests, with the service tests' guard now a real software key: 134 in all. The
soft-service rig as three and then five processes over one folder, driven over their sockets
(`tools/spatikey-rekey-rig.py`, 25 checks): removal, the removed holder started again from what it
had kept and opening nothing, a file sealed under the old key arriving late and kept, the recovery
code, and a holder killed right after writing the change (`SOFT_BREAK_REKEY`) with another
finishing it. `cargo check` of SpatiKey and the Deck's room, `cargo ndk check` of the Beam Pro's
room and SpatiKey. **Not checked:** a real Touch ID or BiometricPrompt (the guards are unchanged:
they are handed a wrap and their own key, as before); anything on a Mac -- **not built there when this was written**
(the Mac's guard was built on littleotter afterwards, 2026-11-17: "Every device with biometrics holds
the vault"; spatikey-core gained `p256` as a dependency of the service; SpatiKeyGuard.swift, KeyGuard.java
and the Rust around them are untouched); two real devices and the real synchroniser between them
(its order of sending, by name, is relied on and was read, not driven); SpatiKey's window showing
the new code after a removal (type-checked; the screen is the one a new code already uses).

**Seen on the way, fixed on 2026-11-18 (f170e03):** over the socket, a request with an `id` of its
own (`get`, `delete`, `totp`, `reveal`, `type`) arrived with the envelope's `id` and its own as one
JSON key; the service read the message into a JSON value, where the later of two same-named keys
wins ("expected u64"), and the devices' channel refused it ("duplicate field `id`"). So opening,
deleting or typing an entry from SpatiKey's window, or a one-time code, never worked through the
socket or across devices; only the in-process tests, which skip the JSON, passed. The entry's id is
written as `entry` now and the envelope is read by hand, so the older two-`id` form is read too.
This build asking an older service: those five are still refused there, as they always were.

**Workarounds, with the proper alternative.** A removed device still linked to Spatiand can write
old-key entries and offer a rival change of keys to holders that were away (see "Security" above;
proper: per-holder signing keys). Before Android 15 a Keystore key agreement cannot be
BiometricPrompt's CryptoObject, so a key made there is usable for 5 s after the finger rather than
for that one use (the proper one, per-use, is what Android 15+ gets, and it is chosen when the key
is made). Android's prompt has no "touch lasts" of its own: each unlock asks. A Touch ID
panel that got no answer is taken down by Swift at 110 s, before Rust gives up at 120 s (a cancel
over the C interface); changed fingers are told from a finger that did not match by how long the
attempt took when the Secure Enclave's error says nothing more (keep the biometry state hash in
`touch-id.json` and compare it); the Beam Pro's socket is bound to its Wi-Fi address only
(`android_setsocknetwork` with the Wi-Fi network from Java).

## 2026-11-18: the window's own work, the words, and who is let in

What the window did wrong over the days after the holders were built, found by reading it and by
driving it over a real socket; each is a test or a rig run, **none was seen in a room with a
finger on a sensor**.

* **Entries through the socket** work (f170e03, above); the socket test puts, reads, reveals, asks
  the code of and deletes an entry by its id through a real socket as the window does, and reads
  the form a window before this date wrote (59b29ee).
* **The editor loses no changes and overwrites none** (959e498): Cancel or Escape with changes asks
  ("Leave without saving?"); Edit asks the service for the entry again; Save carries what the
  change was begun from (`Put`'s `based_on`) and a save over another device's change is refused
  (`stale`) and offers that version, the fields left alone taking its values; an entry changed when
  its session ends is kept aside and brought back at the next opening; one deleted elsewhere is
  kept as a new entry by Save. A password on an entry's page is lent to the painter, not cloned
  each frame, and not left shown when the window loses the keys. The service refuses a stale save
  too (de15784).
* **A new recovery code is not lost** (4076e91, de15784): the service keeps a code made on this
  device (setting up, a new code, a removal) until the buddy says it is saved (`RecoverySaved`;
  `unseen-code.json` in the device's own folder, 0600, never the synced one), handed back only to
  this device's own programs; the window's screen over it is not taken down by the session ending,
  the service going or the window closing; quitting with it up asks; a removal that replaces the
  code says so before (`removal_new_code`) and on the screen that shows the new one. A code that is
  not the vault's is said so (`no_match`, "That is not this vault's recovery code"), no longer as
  a cancelled touch (778a0dc).
* **The window keeps up** (210dbd9): a device asking to be added appears in a settings page already
  open (asked every 3 s), a turned-down request says so, a holder removed elsewhere moves the
  locked screen on, and a phone that holds the vault is not called a Mac with Touch ID. Words name
  Apple Passwords only on the Mac; elsewhere the recovery code is kept in "your password manager"
  (fcbc119).
* **The words and buttons follow docs/look-and-feel.md** (35e48a7, f44555c): every question's no is
  Cancel, one that destroys nothing has the yes lit again, the button that types both is "Type
  username and password". The SDK's `Confirm` is the one used; SpatiKey has no copy of its own.
* **A touch that lasts** (the 60 or 300 s setting) never answers another device's request, and on
  the Mac it is let go when the Mac is locked, sleeps, its screens sleep or its session goes to
  another user (9f782e1; Android does not linger). Tested in `tests/service.rs`; the Mac side was
  built on littleotter, not run with a lock.
* **A window asked for while a finger is wanted** opens where the buddy looked when it was asked
  for, and for 10 s after; a window that opens out of view is said on a card (8630bac; the Deck,
  the Beam Pro and the Mac alike; tested headless, not worn).
* **The assistant never sees SpatiKey's windows**, nor SpatiMesh's window asking for a profile's
  PIN or password (b7df024): no picture, title or own description of them goes to the model
  server, and no picture of the whole view while one is in view or the Touch ID card or the hosts'
  page is up (docs/ai-integrations.md). Nor does it type, press keys or click in one, since
  2026-12-04 (06a953f): it could, until a security review that day. The proper alternative, not
  built, is still a protocol flag marking a window secret, which the room would honour for the
  assistant, dictation and a host alike.
* **A password copied** in another password manager, in the room or on the phone or the Mac, is
  announced to the room and its hosts without its text, which goes only to what pastes it (since
  2026-12-28, docs/remote.md; one copied on the phone or the Mac stayed there before). One copied
  in the room is put on them marked secret (`IS_SENSITIVE`, the pasteboard's concealed type; d701ba7). SpatiKey itself
  puts nothing on the clipboard, it types. A locked Mac still receives the clipboard sync: the
  lock stops what a session may do to the Mac, not what is put on its pasteboard.

## 2026-12-28: hosts of one domain are different sites

A login saved from a page was kept for the page's registrable domain. With one user name on
`nas.example.com` and on `router.example.com`, saving the second wrote its password over the first's.
The owner: **"this should be treated as different domain"**.

* **A login first saved from a page is kept for that page's host** (`site::site_for`):
  `nas.example.com`, not `example.com`. `www.` before a host is the same site by its other name where
  what is left is a site, so `www.example.com` is kept as `example.com` (and `www.gov.uk` as itself).
  An IP address, localhost, a single-label host and a port of its own are the whole origin, as before.
  An entry with no name given it is called by its host.
* **It is offered on that host, its `www.` twin and the names under it** -- a domain covers what is
  under it, as it always did -- and never on a sibling. So what is saved on `example.com` itself (or
  on `www.example.com`, which is kept as it) is still offered on `nas.example.com`; what is saved on
  `nas.example.com` is offered on neither `router.example.com` nor `example.com`.
* **The host's own logins come first**, then the wider ones that cover the page, the longest domain
  before the shorter; of one site's, the newest first (it was the newest first of all).
* **A save changes only the entry kept for that very host or origin** (`site::is_own`) with that user
  name. Where only wider entries cover the page: the same password is kept already, and nothing is
  written; another is a new entry for the host, the wide one left as it is.
* **Entries there already are not rewritten**: one kept for a whole domain covers the domain as it did,
  and is changed from the domain's own page. A site typed by hand is what was typed: `example.com`
  covers the domain, `nas.example.com` (or an address on it) that host. Passkeys go by WebAuthn's rp
  id, as before.

**An older build beside a newer one.** Saving and offering are done by the holder that answers, so it
is the holder's build that decides, whichever asks. An older holder offers an entry kept for a host
where a newer one does (the files and what they cover are the same), the newest first; it still keeps
a new login for the whole domain, so on it the second host of a domain can still write over the first's
until it is updated.

## 2026-12-28: a large vault's list

A message between a caller and the service, and between two devices, was at most 512 KiB either way.
The list SpatiKey opens with is some 263 bytes an entry, so a vault of about 2,000 (528 KB) could not
be opened. The owner: **"raise the limit"**.

* **An answer may be up to 16 MiB** (`wire::MAX_ANSWER`, some sixty thousand entries); what a caller
  sends stays at 512 KiB (`wire::MAX_REQUEST`). One rule in the three places a message is read: the
  local socket, the QUIC streams between devices, and the client every program uses. An answer larger
  even than that is still refused in words, on a connection that goes on.
* **What it holds in memory**: an answer is written whole before it is sent and read whole before it is
  used, so the most is 16 MiB (and its copies while it is made) for each one under way, and a list comes
  only after a finger. A length that is claimed and never sent takes no memory.
* **The browsers' own limit is smaller**: they take 1 MB in one message from their host, so
  `spatikey-host` passes on up to 1 MiB and answers for anything larger that it is too large. The
  extension asks for a page's logins, passkeys and saves, never the list.
* **SpatiMesh still reads at most 512 KiB** (`kLongestFrame`, patch 0010), left as it is: it asks for
  one page's logins, a passkey, a profile's unlock and its own key, each a few KiB.

**An older build beside a newer one.** An older device asking a newer holder refuses an answer over
512 KiB ("the Mac's answer did not arrive") after the finger was given, and a newer device asking an
older holder is sent none: a vault that large opens on a device only when both ends have this, as it
opened on neither before. Smaller answers are as they were. On one machine the window and the service
are of one build.

## 2026-12-28: each holder keeps its own vault

Two Macs each set SpatiKey up, and were linked afterwards. `vault.json` is one file, the newest
winning, so the newer vault's took the older's place on both: the first Mac said it was not set up,
refused its own recovery code, and its entries no longer opened. The fix proposed was that each holder
keep its own copy of the vault's header and recovery record and refuse to change vault without asking;
the owner: **"yes, i follow your fix"**.

**A holder goes by its own copy** (`local/spatikey/own-vault.json`, `crates/spatikey-core/src/vault/own.rs`):
the header, the recovery record, and the public keys of the vault's holders as it last knew them. It is
written when the vault is set up here, when this device joins one (added by a holder, or by the
recovery code), when the recovery code changes -- here, or on another holder, which is noticed at the
next unlock -- and the first time a build with this starts over a vault it holds, asking nobody. It
counts while this device's half (`touch-id.json`) is of the same vault.

**When the synced `vault.json` names another vault, nothing changes.** The holder goes on opening its
own: its entries, its recovery code, what is open, what is saved, for its own programs and for the
devices that ask it. The other vault's entries are left alone, unreadable here, and never deleted; and
neither `vault.json` nor `recovery.json`, the other's now, is written. It says so: `status` answers
`other_vault` -- the code `another_vault`, words, the vault's id, the device it was set up on and when --
and SpatiKey's window says it on the locked screen ("Choose a vault") and first in its settings. Two
things can be done, both only on that holder itself, and nothing is done until one is chosen:

* **Keep this vault** (`vault_keep`, with a new touch): this holder's recovery record and header are put
  back in the synced folder, newer than what is there, and so travel to every linked device. The other
  vault's holder is then asked the same in its turn.
* **Move to the other** (`vault_move`, with *that* vault's recovery code): this device joins it as any
  device joins a vault with a code, and opens its own no more. What was open is closed.

Neither deletes an entry, and neither carries one over. What is only in the vault that is left stays in
the folder, sealed; the header and recovery record that open it with its own code are set aside in this
device's folder (`left-vault-<id>.json`). There is no button that opens such a vault again: putting the
two parts back by hand as `vault.json` and `recovery.json` does. Broken off in the middle, a keep is
asked again and a move is finished at the next start.

**Two vaults' files in one folder.** The files' format is unchanged, and two of them do not say whose
they are; both could have undone the above, and are told apart by what the holder knows:

* A change of keys (`chain/`) that follows from the vault's *first* key reads the same for both vaults:
  a holder took the other's for one it had been left out of, and let its own half go. One of this
  vault's has a wrap for a holder this device knew, since whoever makes one keeps itself in it.
* `recovery.json` names no vault. It is taken over into the holder's copy only when it is this vault's
  for certain: it names a change of keys only this vault has, or the folder names this vault and holds
  no record of another's holder (`devices/` is sent before it). Where that cannot be told -- a new code
  was made on this vault's *other* holder while another vault's holder has its record in the folder --
  this device's copy stands, either code opens the vault here, and removing a holder makes a new
  recovery code, said beforehand, rather than carry the wrong one over.

The devices that open SpatiKey are listed, and can be removed, only as this vault's: a record sealed
under none of its keys is the other vault's.

**Devices that hold nothing** (the Deck, the Beam Pro) are as they were: they ask a holder, and are
answered from the vault that holder holds. They show nothing of the other vault. Paired with holders of
both, they are answered by whichever answers, from its own.

**An older build beside a newer one.** An older holder follows the newer `vault.json`, as before: one
that held the vault now replaced says it is not set up and asks for the recovery code of the vault that
is there. So keeping a vault here makes an older build that held the other ask for this one's code, and
until both are updated the choice is best made on the one that is. What a holder lost *before* it had
this build does not come back with it: the folder names the other vault already, and there is no copy.
If "Move to the other" refuses a code that is right, `recovery.json` in the folder is not that vault's
(this one's code was changed after the other was set up): a new recovery code made on that vault's own
device puts its record there.

Checked on deepmagpie, with software holders: `tests/holders.rs` (two vaults set up through the service,
each with its own copy of the folder, met as the synchroniser meets them; both choices; stopped in the
middle of each; the first start over a vault from before, with the link going after each file in turn;
the other vault's keys changed, and this one's while the question stands), `vault/own_tests.rs`, and the
window in the snapshot room, on made-up vaults (`--demo=two-vaults`) and over two set up by
`examples/soft-service`. **Not checked:** a real Touch ID, two real devices with the real synchroniser.
