#!/bin/sh
# commit-patch.sh <patch from the Linux tree>: a shared fix, as a commit of its own beneath mac/0001-0002
# and the port's commits (save-wip.sh writes it to wip/shared/ until it is folded into patches/).
# The Mac tree's layout since 160: refs/mac/written-back <- shared fixes <- mac/0001, mac/0002
# (refs/mac/base) <- the port (branch carry160-mac, checked out). The commits above are replayed
# (git replay) and the fix applied to the work tree, so no other file is touched: a running or
# later build recompiles only what the fix changes. Needs the port's changes committed first.
set -e; cd "${SPATIMESH_MAC:-$HOME/Developer/spatimesh-mac-chromium}/chromium/src"; p=$1
B=${MAC_BRANCH:-carry160-mac}
[ "$(git symbolic-ref -q HEAD)" = "refs/heads/$B" ] || { echo "check out $B first"; exit 1; }
git diff --quiet --ignore-submodules=all HEAD || { echo "commit the port's changes first"; exit 1; }
n=$(git rev-list --count refs/mac/base..$B)        # the port's commits above mac/0002
old=$(git rev-parse refs/mac/base~2)
git apply --check "$p"
export GIT_INDEX_FILE="${TMPDIR:-/tmp}/cp.index"; git read-tree "$old"; git apply --cached "$p"; t=$(git write-tree)
c=$(sed -n '/^Subject: /,/^---$/p' "$p" | sed -e '1s/^Subject: \(\[PATCH\] \)\{0,1\}//' -e '$d' | git commit-tree $t -p "$old")
unset GIT_INDEX_FILE; rm -f "${TMPDIR:-/tmp}/cp.index"
git apply --index "$p"
git replay --onto "$c" "$old..$B" | git update-ref --stdin
git update-ref refs/mac/base "$B~$n"
git diff --quiet --ignore-submodules=all HEAD || echo "warning: the work tree differs from the replayed branch"
git log --oneline -1 refs/mac/base~2
