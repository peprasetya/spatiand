# smithay, as Spatiand builds it

The compositor library of the room (`crates/spatiand`) and of the host (`crates/spatiand-host`).
This is smithay **0.7.0** from crates.io, unchanged except for the patch below, used in place of
the crates.io release by `[patch.crates-io]` in the workspace's Cargo.toml.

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

**To move to a new smithay:** if its `src/xwayland/xwm` removes a finished outgoing transfer
(`selection.outgoing.remove` where `OutgoingAction::Done` is handled), delete this folder and the
`[patch.crates-io]` entry. Otherwise replace everything here but `PATCHES.md` and `patches/` with
the release's (`~/.cargo/registry/src/*/smithay-<version>/`, without `.github`, `Cargo.lock` and
`Cargo.toml.orig`) and apply the patch with `patch -p1 < patches/0001-*.patch` from this folder; its second part (the flush in `new_selection`) is kept unless the release flushes there.
