#!/bin/sh
# Saves the Linux-UI Mac port's work in progress from littleotter's Chromium tree into this
# repository, so that nothing lives only on that machine (it is shut down at night, and the
# port is done in steps across days; docs/spatimesh-mac-port.md).
#
#   third_party/chromium/mac/save-wip.sh        run on deepmagpie; commits nothing itself
#
# wip/linux-ui.patch      Chromium's own files changed and the new files of the port, as one
#                         diff against the patched tree (the shared patches, mac/0001-0002)
# wip/libwayland.patch    third_party/wayland/src, which Chromium's DEPS leaves out of a Mac
#                         checkout and was copied from the Deck's tree: its macOS changes, as a
#                         diff against the Deck's copy
# wip/angle.patch         third_party/angle, a repository of its own: the port's change to its source,
#                         uncommitted there (so ANGLE's revision stays Chromium's), as a diff against
#                         that revision; ozbuild.sh makes it again when a tree has not got it
# wip/shared/*.patch      shared fixes found on the Mac and committed in its tree beneath the port
#                         (commit-patch.sh) that patches/ does not have yet: the commits after
#                         refs/mac/written-back, the Mac tree's commit equal to patches/ as last
#                         written back. Empty once they are folded into patches/ and that ref moved.
#
# Applied again in the Mac tree after the shared patches and mac/0001-0002: `git am wip/shared/*`,
# then `git apply wip/linux-ui.patch` (and `patch -p1` in third_party/wayland/src, `git apply` in
# third_party/angle).
#
# Since the carry to 160 (2026-12-18) the port is kept as commits in the Mac tree, so that a newer
# shared stack is taken by rebasing them: refs/mac/written-back (the shared stack, patches/ as last
# written back) <- the shared fixes found on the Mac (commit-patch.sh) <- mac/0001, mac/0002
# (refs/mac/base) <- the port's commits (branch carry160-mac) <- anything uncommitted.
set -eu
cd "$(dirname "$0")"
MAC=Developer/spatimesh-mac-chromium/chromium/src
DECK=/media/shared/Linux/App/spatimesh-chromium/chromium/src
mkdir -p wip

# Everything the tree has beyond the shared patches, wip/shared and mac/0001-0002 (refs/mac/base): the
# port's commits and anything not yet committed, with its new files (in the index: applyeach.py --index). The
# dependencies that are repositories of their own are left out (their commits are the shared
# patches'), and so are the untracked FFmpeg and xkbcommon libraries, which builds stage.
ssh littleotter "cd $MAC && git diff refs/mac/base --binary --ignore-submodules=all" > wip/linux-ui.patch.new
mv wip/linux-ui.patch.new wip/linux-ui.patch

ssh littleotter "git -C $MAC/third_party/angle diff HEAD -- src" > wip/angle.patch.new
[ -s wip/angle.patch.new ] || { rm -f wip/angle.patch.new; echo "the Mac tree's ANGLE has not got the port's change: wip/angle.patch kept as it was" >&2; exit 1; }
mv wip/angle.patch.new wip/angle.patch

# The shared fixes beneath the port that patches/ has not got yet, one file each.
rm -rf wip/shared; mkdir -p wip/shared
ssh littleotter "cd $MAC && git rev-parse -q --verify refs/mac/written-back >/dev/null && git format-patch -q --stdout --zero-commit -N refs/mac/written-back..refs/mac/base~2" > wip/shared/all.mbox || true
if [ -s wip/shared/all.mbox ]; then
    (cd wip/shared && git mailsplit -o. all.mbox >/dev/null && for f in [0-9]*; do
        n=$(sed -n 's/^Subject: \(\[PATCH\] \)\{0,1\}//p' "$f" | head -1 | tr -cs 'A-Za-z0-9\n' '-' | sed 's/-$//' | cut -c1-60)
        mv "$f" "$f-$n.patch"; done)
fi
rm -f wip/shared/all.mbox

# libwayland: each file of it that differs from the Deck's copy.
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/a" "$tmp/b"
for f in src/wayland-os.c src/connection.c src/wayland-client.c; do
    mkdir -p "$tmp/a/$(dirname $f)" "$tmp/b/$(dirname $f)"
    cp "$DECK/third_party/wayland/src/$f" "$tmp/a/$f"
    scp -q "littleotter:$MAC/third_party/wayland/src/$f" "$tmp/b/$f"
done
(cd "$tmp" && diff -ru a b || true) > wip/libwayland.patch
echo "saved: $(grep -c '^diff --git' wip/linux-ui.patch) files in wip/linux-ui.patch, $(grep -c '^diff -ru' wip/libwayland.patch) in wip/libwayland.patch, $(ls wip/shared | wc -l) shared fixes in wip/shared"
