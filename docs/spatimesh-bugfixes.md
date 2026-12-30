# SpatiMesh bug fixes from the 2026-12-17 review

The review's 26 findings, worst first, each fixed in a commit of its own on the branch
`spatimesh-bugfixes` (not merged). This file is the progress list: whoever carries on (a Claude
Code session on the owner's machine, say) pulls the branch, reads the table, and takes the next
open line.

## How the fixes are made

- **A fix to Chromium's side is a new patch**, `third_party/chromium/patches/0061-...` onward,
  applied after the others by `build.sh` as usual. The existing patches are not rewritten: they are
  made by a machine from the tree (see `patches/README.md`), and this branch had no Chromium tree.
- Each new patch was written in a **mini tree** of Spatiand's own files only (the files the
  patches create, applied in order with `git apply --include`), committed there as
  `Spatiand build <spatiand@localhost>` and written out with
  `git format-patch --zero-commit --no-signature --abbrev=10`. Every patch was checked to apply on
  top of the others in that mini tree. **None was compiled, and none was applied to a real
  Chromium checkout.** Before merging: `build.sh <work> patch` and a build on deepmagpie, then
  the checks named in each line below.
- Once a real tree has them, they can be folded into the patches they fix and written out again,
  as the README says, or kept as patches of their own (as 0054 is).
- A fix in Spatiand's own Rust is made in place, with `cargo test` where the crate's tests run
  here.

## Progress

| # | Finding | State | Commit | Checked here | Still to check |
|---|---|---|---|---|---|
| 5 | Missing from the shared folder taken as deleted (profiles, bookmarks, extensions) | fixed: patch 0061 | f7020ab | applies in the mini tree; `spatiand-app` test for the Rust reader passes | build; remove a profile, a bookmark and an extension on one machine and see them go on another; empty `apps/spatimesh/profiles` and see nothing removed and the records written back |
| 1 | Who holds a profile decided by two machines' clocks | fixed: patch 0062 | 1f529df | applies in the mini tree | build; two machines with clocks a minute or more apart: a live holder is asked, not taken over; the one that took it last keeps it |
| 6 | Logins written in plain text to the shared folder | **fixed** (owner's choice b): patch 0063 (files 0600), then patch 0080 and SpatiKey's new `logins_key` (each cookie's value sealed with AES-256-GCM under a key kept in the vault, the same on every machine) | cc3ff13, 4090b43 | applies in the mini tree; `cargo test -p spatikey-core` passes, with a new test of the key | **Checked in a 160 build (2026-12-18), scratch machines A-D over one scratch shared folder and a scratch SpatiKey (soft-service): passed.** Changed for the owner's "it read both plain and encrypted, if plain, convert to encrypted": sealed sites are written to `cookies-sealed/`, `cookies/` is only read (an older SpatiMesh, e.g. the Deck's, reads and writes it in plain text and never sees a sealed file); a plain file newer than the sealed one is taken and sealed. (1) A 159 build's plain files read by a new machine, written sealed, no `value` left in `cookies-sealed/`; (2) a file with one plain and one sealed cookie taken whole and written all sealed; (3) a new machine with no SpatiKey answering: no logout, a newer plain file taken one way, nothing written; (4) the old 159 build after a new one: no logout, its change (a new value) reaches the next new machine; (5) a login made on one new machine works on another with the same vault. Left: `cookies/` keeps what an older SpatiMesh last wrote, in plain text, until every machine runs 160 (the owner decides then). Not run: competing keys (two vaults), an old SpatiKey's refusal. Evidence: deepmagpie `/home/paulus/data/spatimesh-chromium/logs/tests160/0080-result.txt` |
| 14 | A page could use a passkey with no prompt while the touch setting is on | fixed in SpatiKey (`spatikey-core` service: passkeys always ask a new touch) | 4ebd226 | `cargo test` in spatikey-core passes, the passkey test too (`--include-ignored`) | on the Mac with "one touch covers 60 s" on: a passkey sign-in right after a password fill still asks for Touch ID |
| 2 | A machine taken over while asleep kept the profile when the taker had closed it since | fixed: patch 0064 | c22fd3c | applies in the mini tree | build; hold on machine A, sleep it, open and close the profile on B, wake A: A closes its windows and B's tabs stay as B left them |
| 7 | A profile made during a read of the list was removed at once | fixed: patch 0065 (and 0061, which removes nothing for being missing) | 57c6e35 | applies in the mini tree | build; make several profiles quickly in a row: all stay, on every machine |
| 8 | Extensions installed and granted from the shared files silently | **closed by design** (patch 0066 kept: Web Store addresses only) | 229107c | applies in the mini tree | build; an extension from the Web Store still arrives on the next machine. **Owner's decision (2026-12-17):** left as it is. SpatiMesh is one browser across one person's devices, so an extension installed on one machine follows to the others with the permissions already granted, without asking again; asking on each machine would make them separate browsers |
| 9 | storage.sync deletions came back after a restart | fixed: patch 0067 | 944fb8e | applies in the mini tree | build; with the browser shut on machine A, remove a key of an extension's storage.sync on B; start A: the key stays removed |
| 10 | storage.sync lost quick successive writes | fixed: patch 0068 | 21a92dc | applies in the mini tree | build; an extension that writes one key several times a second keeps the last value |
| 15 | The browser did not check whose program listened at SpatiKey's socket; no /tmp fallback | fixed: patch 0069 | af9b3a0 | applies in the mini tree; the Mac's `mac/wip/linux-ui.patch` still applies to `client.cc` (`patch -F 3 --dry-run`, one hunk now with fuzz 1) | build on Linux and the Mac; a fill still works; with `XDG_RUNTIME_DIR` unset, the browser finds the service in `/tmp/spatikey-<uid>` |
| 21 | A chosen file whose name held a new line came back to the browser as two paths | fixed: patch 0070 and `spatiand-choose` | a0e42f1 | applies in the mini tree; `cargo test` for the new `--null` flag passes; without `--null` the chooser now leaves such a path out | build; choose a file named with a new line in SpatiMesh and see it uploaded whole. The browser now needs a chooser from this branch or later (an older one refuses `--null` and the choice comes back empty) |
| 22 | The page description sent to the room's assistant could hold card numbers, card codes, passwords shown as text, and Incognito pages | fixed: patch 0071 | b3fe566 | applies in the mini tree; the page script passes `node --check`, and its new secret test was run in node against ten made-up fields (password, card number, `user_password`, dots by CSS, `pin`, `card-pin` kept out; `search`, `email`, `spinner`, a text area kept in) | build; ask the assistant about a page while a card form or a shown password has focus, and from an Incognito window |
| 23 | (for the Chromium 160 build) In Secure DNS mode a page can make the browser ask the system's resolver, unencrypted, for single-label and `.local`/`.lan`/`.internal` names | **left as it is, the owner's call** | 61bef68 | nothing changed. 0060 was written today on the owner's word ("check if third party local dns solve or not too... like tailscale"), is not built yet, and changes only Chromium files this branch cannot see | when 0060 is built at 160, decide whether to narrow it: only for names typed in the address bar, or single-label names only when the system has a search domain (Tailscale sets one). Either needs the Chromium tree to write |
| 3 | The holder could close every window for an asking machine that had crashed or gone to sleep | fixed: patch 0072 | 83b7222 | applies in the mini tree. An asker that cancelled already writes "idle", which is never answered; a Cancel not yet synced cannot be told apart from a live ask | build; ask for a profile from machine B, then kill B's browser before A answers: after about 100 s A no longer offers to hand it over and keeps its windows |
| 11 | Closing the profile lock dialog gave five new tries at the PIN | fixed: patch 0073 | 1d14658 | applies in the mini tree | build; five wrong PINs, close the dialog, open it again: still asked to wait; the next five wrong ones wait a minute. A browser restart still starts the count again (it is kept in memory, not on disk) |
| 12 | A rename on one machine could take away a profile lock just set on another | fixed: patch 0074, and the Spatiand app reads the lock the same way | 44c642c | applies in the mini tree; `spatiand-app` test `profiles_are_read_as_spatimesh_reads_them` passes with two new cases (lock taken off in `lock.json`, lock set only there) | build; set a lock on A while B renames the same profile: the lock stays on both. Older builds still read the copy in `profile.json` |
| 16 | A login saved on one host is filled on its sibling hosts (same registrable domain) | **left as it was, the owner's call; decided 2026-12-28: kept for its host, docs/spatikey.md** | 15f7b43 | nothing changed. On a closer look this is SpatiKey's own rule for a site (`site_for`, `site_matches` in `spatikey-core/src/site.rs`, as most password managers do), it already stops at public suffixes such as `github.io`, and a fill only happens after a choice in the popup and a touch whose prompt names the page's host. A login does not record the host it was saved on, so "exact" cannot be told apart without changing what an entry keeps | if wanted: keep the host a login was first used on, and for any other host show the login as a choice labelled with that host rather than filling it at once |
| 24 | A home page from the shared folder was applied unchecked (`javascript:`, `file:`) | fixed: patch 0075, the custom search address too | 7242e74 | applies in the mini tree | build; write `"home": "javascript:alert(1)"` into the shared settings: the home page here does not change; an https home page still arrives |
| 13 | An extension whose record arrived before its files (or whose fetch failed) was never installed | fixed: patch 0076 | ba50683 | applies in the mini tree | build; on machine A load an unpacked extension; on B, hold back its files a minute after the record arrives: it loads once they are there, with no other change to the list |
| 17 | A SpatiKey problem message showed on whatever tab was active, perhaps an Incognito one | partly fixed: patch 0077 (never in Incognito) | 4fea7b7 | applies in the mini tree | build; with an Incognito window in front, make a fill fail: the message shows in the last ordinary window. **Open:** showing it on the very tab that asked needs the tab passed through `spatikey::ReportProblem` from the password manager and the passkey code (Chromium files in 0010), not done here |
| 18 | Some real "Save password?" prompts were skipped (the check is by site and password, not user name) | **not changed** | 6939ae4 | nothing changed. The skip happens in Chromium files that 0010 changes (`password_manager.cc`, `password_autofill_manager.cc`, `spatikey_password_store_backend.cc` callers), and passing the user name means changing those calls, which this branch cannot check against the real files. It only bites when the same password goes with another user name on the same site within 30 minutes of a fill | add the user name to `spatikey::RememberFilled`/`WasFilled` and its three callers when the 0010 files are open in a Chromium tree |
| 19 | Matching a page's logins could wait up to 150 s for a SpatiKey that took the question and never answered | fixed: patch 0078 | 8080431 | applies in the mini tree; both Mac patches that touch `client.cc` (`mac/0002`, `mac/wip/linux-ui.patch`) still apply to it (`patch -F 3 --dry-run`) | build; stop SpatiKey with `kill -STOP`: a login page loads its form within about 15 s; a fill that waits for a touch still waits up to 150 s |
| 20 | Passkey requests with a site's own allow list may be sent to SpatiKey when it has none (unverified) | **not changed: check first** | 81c4959 | nothing changed. With an allow list, `GetPlatformCredentialInfoForRequest` answers `kHasRecognizedCredential` with an empty list; answering `kUnknown` instead may let Chromium offer a security key or phone, but how Chromium 159/160 routes each answer cannot be checked here, and a wrong change would stop SpatiKey passkeys on such sites | in a build: a site that lists a security key's credential (e.g. webauthn.io with one registered) - does the request go to SpatiKey only? If so, try `kUnknown` for the allow-list case in `spatikey_authenticator.cc` |
| 25 | An emoji at the cut-off made the whole page description unreadable; headings had no length limit | fixed: patch 0079 | c69ce73 | applies in the mini tree; the page script passes `node --check`; node shows that a cut through an emoji is written as a lone `\ud83d`, which `JSON_REPLACE_INVALID_CHARACTERS` turns into a replacement character | build; ask the assistant about a page whose text has an emoji right at the 8000th character |
| 26 | The embed token is on the command line, where other local programs can read it | **not changed** | f82f9ab | nothing changed. Reading it needs the Wayland socket of the same user to be of any use (other users cannot reach the room), and moving it off the command line means changing Chromium files of 0035 (`application_launch.cc` and the forwarding to a SpatiMesh already running) together with `crates/spatiand/src/own.rs`; none of that can be checked here | if wanted: pass the token in an environment variable, and have the starting process put it into the command line it forwards over the process singleton |
| 4 | With the folder sync down, two machines can both open the same profile, and nothing says so | **fixed** (owner's choice c): patch 0081, and `mac/0002` moved to fit it | 9f7cee7, f3b7d65 | applies in the mini tree; the `profile_menu_view.cc` hunk checked against that file as 0010 and 0012 leave it, and `mac/0002` and `wip/linux-ui.patch` still apply over it | build; with machine A shut while it has a profile open, open it on B: B opens it and shows "<profile> was opened here without asking <A>" saying the folder sync may be down (not after "Open it here anyway"). With every other machine's `machines/<machine>.json` unchanged for 15 minutes (one of them on in the last day), the profile menu shows "No other machine heard from in 15 minutes: sync may be down". Every machine now writes its own `machines/<machine>.json` once a minute |

## Notes for whoever carries on

- **State on 2026-12-17:** all 26 findings gone through. Fixed: 5, 1, 14, 2, 7, 9, 10, 15, 21, 22,
  3, 11, 12, 24, 13, 19, 25, 6, 4 (19). Partly fixed: 17 (1). Closed by design: 8. Not changed,
  with the reason in the table: 23, 16, 18, 20, 26 (5). Patches 0061 to 0081.
- **The owner's choices (2026-12-17):** #6 encrypt the logins with a key kept in SpatiKey (every
  Spatiand device has SpatiKey); #8 left as it is, by design (one browser across one person's
  devices); #4 warn after a takeover and say in the profile menu when no other machine is heard from.
- **0080 and 0081 want every machine on the new build together.** A build without 0080 reads a
  sealed cookie file as a site with no logins. SpatiKey needs its new `logins_key` too (build the
  Rust side with the browser). 0081 adds one small file per machine, `machines/<machine>.json`,
  rewritten once a minute. `mac/0002` was moved by hand to fit 0081's lines in
  `profile_menu_view.cc` (its `#endif` now after them).
- **Need the Chromium tree (the owner, 2026-12-17: "put noted for 4 need chromium tree"):** #16,
  #18, #20 and #26, and the open part of #17. Each changes or must be checked in Chromium files that
  this branch cannot see (no Chromium tree here), so they wait for the 160 rebase with the tree open.
  What to change is in each row.
- **#23 is meant for Chromium 160** (the owner, 2026-12-17: "the secure dns is mean to be build in
  chromium 160"). 0060 is carried for the 160 rebase as its own message says. The finding stands for
  that build: once 0060 is in, a page can make the browser ask the system's resolver for a
  private-looking name. Whether to narrow it is decided when it is built and tried at 160.
- **Nothing here has been compiled into a browser.** Each patch was made in, and applies to, a tree
  of Spatiand's own files only. Next: `build.sh` on deepmagpie (all patches with `git am`), then the
  "Still to check" column, worst first. A patch that fails to apply or compile there is fixed in
  place (`git am --show-current-patch`), not worked around.

- Finding numbers are those of the review's list (`findings.md`, attached to the review).
- Order of work, worst first: 5, 1, 6, 14, 2, 7, 8, 9, 10, 15, 21, 22, 23, 3, 11, 12, 16, 24,
  13, 17, 18, 19, 20, 25, 26, 4.
- 0061 changes what a removal leaves in the shared folder: a record that says `"removed"` (with
  the time) in place of the file. A build without 0061 reads such a profile record as a profile with
  no name, so every machine should get the new build together. A removal made by a build without
  0061 deletes the files, and a build with 0061 writes them back.


## Checked in the Chromium 160 build (2026-12-18)

Scratch machines over one scratch shared folder on deepmagpie (evidence `/home/paulus/data/spatimesh-chromium/logs/tests160/`):
- 0075: `"javascript:alert(1)"` as the shared home page left the home page alone; `"https://example.org/"` arrived.
- 0061: the shared `profiles/` emptied while every machine was off: the next start kept its logins and wrote `profile.json`, `hold/`, `session.json` and its sealed logins back.
- 0081: every new machine writes `machines/<machine id>.json`. The takeover warning and the "no other machine heard from" line were not looked at (they need the profile menu).
- 0078: with SpatiKey stopped (`kill -STOP`), a page with a login form loaded in 1.1 s.
- 0070: a chooser older than `--null` (exit code 2) is asked again without it (found by review, fixed in the 160 carry); not run.
- Not run (need two live machines, a clock change, sleep, the room assistant or the profile menu): 0062, 0064, 0065, 0067, 0068, 0069 (the room needs XDG_RUNTIME_DIR), 0071, 0072, 0073, 0074, 0076, 0077, 0079.

## 2026-12-18/19: sealed logins and a machine with no key (patch 0080, fixed)

The Deck's first start of a SpatiMesh with sealed logins, SpatiKey still shut: the profile opened at
once without the folder's logins, Google gave the browser cookies of its own, and once the key came
those were written over the folder's Google logins as the Deck's news (23:38). Three faults, all in
0080's `cookie_sync.cc`, all fixed and built on all three (2026-12-19):

- A profile whose logins in the folder are sealed is not opened on a machine with no key until
  SpatiKey has been asked; its windows wait. The buddy's no leaves it unopened. With no SpatiKey to
  ask at all it opens, and every site it could not read is remembered (`cookies-awaited.json`, the
  machine's own): at the first merge with a key the folder's logins are taken for those, whatever
  is here.
- A take was "done" when the cookies of before had been deleted, not when the folder's had been
  given: the profile was held and merged on an emptied store. With fewer than the many cookies the
  "lost store" guard wants, the logins were removed from the folder.
- The machine that held a profile last, at its next start, writes what it has over a file changed
  in the folder meanwhile (nothing "changed" on either side, so its own wins). Left as it is, since
  only the holder writes; a file put back by hand needs the site named in that machine's
  `cookies-awaited.json` (done for the Deck's two Google sites).

Test: `tools/spatimesh-logins-e2e.py`, cases wait, no, away, marked (two made-up machines, a made-up
vault): all pass on the Linux build. Not run on the Mac's or the Beam Pro's build, and not with the
real SpatiKey's unlock window.

## 2026-12-30: hunt 28's cures

A second reading of all our patches found nine faults, among them two that these fixes left: a machine that let go
after being taken over (#2, patch 0064) made the taker let go too, and `storage.sync` (#9, patch 0067) and a site's
sealed logins (patch 0080) still took what is missing from the shared folder for a removal, which #5 had cured for
profiles, bookmarks and extensions. What each cure changes, and what was tried: docs/spatimesh.md, "The cures of
2026-12-30". With them the plain `cookies/` folder is dropped, on the owner's word. A SpatiMesh from before these
and one with them may run side by side, but the older one still has the faults on its own machine.

A second batch the same evening: what that reading had only described (an unreadable hold record, the PDF viewer's Save over
a file changed underneath, and smaller ones) and a fault of the VA-API decoder seen on the Deck. What each changes and
what was tried: docs/spatimesh.md, "The second batch of 2026-12-30".
