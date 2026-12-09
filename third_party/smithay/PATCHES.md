# smithay, as Spatiand builds it

The compositor library of the room on every platform (`crates/spatiand`, `crates/spatiand-mac`, `crates/spatiand-android`) and of the host (`crates/spatiand-host`).
This is smithay **0.7.0** from crates.io, unchanged except for the patches below, used in place of
the crates.io release by `[patch.crates-io]` in the workspace's Cargo.toml and in `crates/spatiand-mac/Cargo.toml` (a workspace of its own).

**Why:** in 0.7.0 an X11 application can paste what a Wayland client (or the session, through the
host) holds only once. A finished transfer was kept in the selection's list, and at the same
window's next request it was taken for a stale one and refused -- a `SelectionNotify` with no
property, which the application read as the answer to the request it had just made. The owner,
2026-11-30: text from SpatiMesh "can't be pasted at all in spatiworld", and a Java application
"need second ctrl-v". smithay's master has the fix (a finished transfer is removed, and only one
still being read is refused); no release has it: 0.7.0 is the newest.

| Patch | What |
|---|---|
| `patches/0001-x11-paste.patch` | `src/xwayland/xwm/mod.rs`, two things. A transfer that is done or has failed is removed from `outgoing`, and a stale transfer is refused only while it is still being read (upstream's master does both). And `new_selection` flushes the connection: the claim on the X11 selection was left in the buffer until this window manager next handled an X11 event, and an application pasting before that was refused by the X server, which knew no owner (found with `tools/xpaste-probe.c`; not looked for upstream). |
| `patches/0002-x11-copy-of-a-picture.patch` | `src/xwayland/xwm/mod.rs`, `send_selection` (reading what an X11 application copied). For any form but text the atom is now the one of the form's own name (`intern_atom`), as upstream's master does (`atom_from_mime`); 0.7.0 looked for it in a `TARGETS` property on the selection's window that nothing writes, so a picture copied by an X11 application could be pasted by nothing but another X11 application ("Unable to determine ATOM matching mime-type"). And the request is flushed at once, as upstream's does. Found with `tools/host-clipboard-matrix.py`. |
| `patches/0003-builds-for-macos.patch` | Seven files, each change for `target_vendor = "apple"` only, so that the Mac's room (`crates/spatiand-mac`, the same compositor) builds: EGL loaded from ANGLE's library named in `SPATIAND_EGL`; no external-image shader (ANGLE on Metal has none); a sealed file as an unlinked ordinary file; no eventfd for DRM sync points; pipes made non-blocking without `pipe2` (`xwayland::pipe_nonblocking`, which Linux uses too, as `pipe_with` as before); no `SOCK_CLOEXEC`. This was a second copy of smithay in `mac/vendor/smithay` until 2026-12-01; there is now one. |
| `patches/0004-the-compositor-as-its-own-input-method.patch` | `src/wayland/text_input/`, `src/wayland/seat/keyboard.rs`. `TextInputHandle::set_own_method(true)`: text inputs (`zwp_text_input_v3`) are told `enter` and `leave` and their requests kept though no `zwp_input_method_v2` client runs -- 0.7.0 does all of that only while one does. The room and the host commit text themselves (`crates/spatiand/src/typed_text.rs`): an emoji from the on-screen keyboard, which Chromium cannot be typed on a key (it carries what a key types in sixteen bits). Nothing changes where the method is not called. And (2026-12-09) a `set_text_change_cause` or `set_content_type` with a value the protocol does not define is let go of (logged at debug) instead of unwrapped: 0.7.0 panics on it, which with no input method running was out of reach, but with the compositor as its own method any client with the keyboard could end the room or the host with one request (`tools/room-fix-e2e.py`, case `bad_text_input`). |
| `patches/0005-locks-kept-across-a-keymap-change.patch` | `src/input/keyboard/mod.rs`, `update_xkb_state`. A new keymap keeps the locked modifiers (Caps Lock, Num Lock) and the locked layout of the state it replaces: 0.7.0 starts a fresh state with only the held keys pressed again, so every emoji the room gave a spare key (`crates/spatiand/src/typed_text.rs`, the keymap sent again) switched Caps Lock off, and clients were sent `modifiers` with nothing locked. The locks are set before the held keys are replayed. Not looked for upstream. |

**To move to a new smithay:** if its `src/xwayland/xwm` removes a finished outgoing transfer
(`selection.outgoing.remove` where `OutgoingAction::Done` is handled), patch 0001 is not needed; the folder and the `[patch.crates-io]` entries go only when 0002 to 0005 are not needed either. Otherwise replace everything here but `PATCHES.md` and `patches/` with
the release's (`~/.cargo/registry/src/*/smithay-<version>/`, without `.github`, `Cargo.lock` and
`Cargo.toml.orig`) and apply the patches in order with `patch -p1 < patches/000N-*.patch` from this folder. Of 0001 the second part (the flush in `new_selection`) is kept unless the release flushes there; 0002 is dropped when `send_selection` finds the atom by `intern_atom`; 0005 when `update_xkb_state` carries the locked modifiers over.
