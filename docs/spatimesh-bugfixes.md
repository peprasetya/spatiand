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
| 6 | Logins written in plain text to the shared folder | partly fixed: patch 0063 (files 0600) | cc3ff13 | applies in the mini tree | build; `ls -l apps/spatimesh/profiles/*/cookies` shows `-rw-------`. **Open, the owner's call:** encrypting the values needs a key the machines share outside the folder (SpatiKey's vault is one way); not done here |
| 14 | A page could use a passkey with no prompt while the touch setting is on | fixed in SpatiKey (`spatikey-core` service: passkeys always ask a new touch) | 4ebd226 | `cargo test` in spatikey-core passes, the passkey test too (`--include-ignored`) | on the Mac with "one touch covers 60 s" on: a passkey sign-in right after a password fill still asks for Touch ID |
| 2 | A machine taken over while asleep kept the profile when the taker had closed it since | fixed: patch 0064 | c22fd3c | applies in the mini tree | build; hold on machine A, sleep it, open and close the profile on B, wake A: A closes its windows and B's tabs stay as B left them |
| 7 | A profile made during a read of the list was removed at once | fixed: patch 0065 (and 0061, which removes nothing for being missing) | 57c6e35 | applies in the mini tree | build; make several profiles quickly in a row: all stay, on every machine |
| 8 | Extensions installed and granted from the shared files silently | partly fixed: patch 0066 (Web Store addresses only) | 229107c | applies in the mini tree | build; an extension from the Web Store still arrives on the next machine. **Open, the owner's call:** unpacked extensions still arrive with their files and load, and a store one is still turned on with the permissions agreed elsewhere, as the feature intends; asking first would change that |
| 9 | storage.sync deletions came back after a restart | fixed: patch 0067 | 944fb8e | applies in the mini tree | build; with the browser shut on machine A, remove a key of an extension's storage.sync on B; start A: the key stays removed |
| 10 | storage.sync lost quick successive writes | fixed: patch 0068 | 21a92dc | applies in the mini tree | build; an extension that writes one key several times a second keeps the last value |
| 15 | The browser did not check whose program listened at SpatiKey's socket; no /tmp fallback | fixed: patch 0069 | af9b3a0 | applies in the mini tree; the Mac's `mac/wip/linux-ui.patch` still applies to `client.cc` (`patch -F 3 --dry-run`, one hunk now with fuzz 1) | build on Linux and the Mac; a fill still works; with `XDG_RUNTIME_DIR` unset, the browser finds the service in `/tmp/spatikey-<uid>` |
| 21 | A chosen file whose name held a new line came back to the browser as two paths | fixed: patch 0070 and `spatiand-choose` | a0e42f1 | applies in the mini tree; `cargo test` for the new `--null` flag passes; without `--null` the chooser now leaves such a path out | build; choose a file named with a new line in SpatiMesh and see it uploaded whole. The browser now needs a chooser from this branch or later (an older one refuses `--null` and the choice comes back empty) |
| 22 | The page description sent to the room's assistant could hold card numbers, card codes, passwords shown as text, and Incognito pages | fixed: patch 0071 | b3fe566 | applies in the mini tree; the page script passes `node --check`, and its new secret test was run in node against ten made-up fields (password, card number, `user_password`, dots by CSS, `pin`, `card-pin` kept out; `search`, `email`, `spinner`, a text area kept in) | build; ask the assistant about a page while a card form or a shown password has focus, and from an Incognito window |
| 23 | In Secure DNS mode a page can make the browser ask the system's resolver, unencrypted, for single-label and `.local`/`.lan`/`.internal` names | **left as it is, the owner's call** | 61bef68 | nothing changed. 0060 was written today on the owner's word ("check if third party local dns solve or not too... like tailscale"), is not built yet, and changes only Chromium files this branch cannot see | when 0060 is built at 160, decide whether to narrow it: only for names typed in the address bar, or single-label names only when the system has a search domain (Tailscale sets one). Either needs the Chromium tree to write |
| 3 | The holder could close every window for an asking machine that had crashed or gone to sleep | fixed: patch 0072 | 83b7222 | applies in the mini tree. An asker that cancelled already writes "idle", which is never answered; a Cancel not yet synced cannot be told apart from a live ask | build; ask for a profile from machine B, then kill B's browser before A answers: after about 100 s A no longer offers to hand it over and keeps its windows |
| 11 | Closing the profile lock dialog gave five new tries at the PIN | fixed: patch 0073 | 1d14658 | applies in the mini tree | build; five wrong PINs, close the dialog, open it again: still asked to wait; the next five wrong ones wait a minute. A browser restart still starts the count again (it is kept in memory, not on disk) |
| 12 | A rename on one machine could take away a profile lock just set on another | fixed: patch 0074, and the Spatiand app reads the lock the same way | 44c642c | applies in the mini tree; `spatiand-app` test `profiles_are_read_as_spatimesh_reads_them` passes with two new cases (lock taken off in `lock.json`, lock set only there) | build; set a lock on A while B renames the same profile: the lock stays on both. Older builds still read the copy in `profile.json` |
| 16 | A login saved on one host is filled on its sibling hosts (same registrable domain) | **left as it is, the owner's call** | 15f7b43 | nothing changed. On a closer look this is SpatiKey's own rule for a site (`site_for`, `site_matches` in `spatikey-core/src/site.rs`, as most password managers do), it already stops at public suffixes such as `github.io`, and a fill only happens after a choice in the popup and a touch whose prompt names the page's host. A login does not record the host it was saved on, so "exact" cannot be told apart without changing what an entry keeps | if wanted: keep the host a login was first used on, and for any other host show the login as a choice labelled with that host rather than filling it at once |
| 24 | A home page from the shared folder was applied unchecked (`javascript:`, `file:`) | fixed: patch 0075, the custom search address too | 7242e74 | applies in the mini tree | build; write `"home": "javascript:alert(1)"` into the shared settings: the home page here does not change; an https home page still arrives |
| 13 | An extension whose record arrived before its files (or whose fetch failed) was never installed | fixed: patch 0076 | ba50683 | applies in the mini tree | build; on machine A load an unpacked extension; on B, hold back its files a minute after the record arrives: it loads once they are there, with no other change to the list |
| 17 | A SpatiKey problem message showed on whatever tab was active, perhaps an Incognito one | partly fixed: patch 0077 (never in Incognito) | 4fea7b7 | applies in the mini tree | build; with an Incognito window in front, make a fill fail: the message shows in the last ordinary window. **Open:** showing it on the very tab that asked needs the tab passed through `spatikey::ReportProblem` from the password manager and the passkey code (Chromium files in 0010), not done here |
| 18 | Some real "Save password?" prompts were skipped (the check is by site and password, not user name) | **not changed** | 6939ae4 | nothing changed. The skip happens in Chromium files that 0010 changes (`password_manager.cc`, `password_autofill_manager.cc`, `spatikey_password_store_backend.cc` callers), and passing the user name means changing those calls, which this branch cannot check against the real files. It only bites when the same password goes with another user name on the same site within 30 minutes of a fill | add the user name to `spatikey::RememberFilled`/`WasFilled` and its three callers when the 0010 files are open in a Chromium tree |
| 19 | Matching a page's logins could wait up to 150 s for a SpatiKey that took the question and never answered | fixed: patch 0078 | 8080431 | applies in the mini tree; both Mac patches that touch `client.cc` (`mac/0002`, `mac/wip/linux-ui.patch`) still apply to it (`patch -F 3 --dry-run`) | build; stop SpatiKey with `kill -STOP`: a login page loads its form within about 15 s; a fill that waits for a touch still waits up to 150 s |
| 20 | Passkey requests with a site's own allow list may be sent to SpatiKey when it has none (unverified) | **not changed: check first** | (this commit) | nothing changed. With an allow list, `GetPlatformCredentialInfoForRequest` answers `kHasRecognizedCredential` with an empty list; answering `kUnknown` instead may let Chromium offer a security key or phone, but how Chromium 159/160 routes each answer cannot be checked here, and a wrong change would stop SpatiKey passkeys on such sites | in a build: a site that lists a security key's credential (e.g. webauthn.io with one registered) - does the request go to SpatiKey only? If so, try `kUnknown` for the allow-list case in `spatikey_authenticator.cc` |

## Notes for whoever carries on

- Finding numbers are those of the review's list (`findings.md`, attached to the review).
- Order of work, worst first: 5, 1, 6, 14, 2, 7, 8, 9, 10, 15, 21, 22, 23, 3, 11, 12, 16, 24,
  13, 17, 18, 19, 20, 25, 26, 4.
- 0061 changes what a removal leaves in the shared folder: a record that says `"removed"` (with
  the time) in place of the file. A build without 0061 reads such a profile record as a profile with
  no name, so every machine should get the new build together. A removal made by a build without
  0061 deletes the files, and a build with 0061 writes them back.
