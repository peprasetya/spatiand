#!/bin/sh
# commit-patch.sh <patch from the Linux tree>: a commit of its own on the Mac tree's branch, under the port's uncommitted files.
set -e; cd "${SPATIMESH_MAC:-$HOME/Developer/spatimesh-mac-159}/chromium/src"; p=$1
git apply --check "$p"
export GIT_INDEX_FILE="${TMPDIR:-/tmp}/cp.index"; git read-tree HEAD; git apply --cached "$p"; t=$(git write-tree)
c=$(sed -n '/^Subject: /,/^---$/p' "$p" | sed -e '1s/^Subject: \(\[PATCH\] \)\{0,1\}//' -e '$d' | git commit-tree $t -p HEAD)
unset GIT_INDEX_FILE; rm -f "${TMPDIR:-/tmp}/cp.index"
git apply "$p"; git update-ref refs/heads/carry159-mac $c
git apply --numstat "$p" | cut -f3 | xargs git update-index --add
git log --oneline -1
