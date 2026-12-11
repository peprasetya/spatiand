#!/bin/bash
# Carries the patch commits from one tag onto another in memory (no working tree): each commit
# three-way against its own parent (git merge-tree), committed under its own message and author.
#   replay.sh <from-tag> <old-head> <onto>      -> prints the new head; state in $CARRY_STATE
# At a conflict it stops, says the commit, and leaves the conflicted tree's listing in conflict.txt;
# a resolution is given as a tree id in $CARRY_STATE/resolved/<old commit> (replay-fix.sh put).
# Used for 159's beta to stable (2026-12-09, as carry58/ beside the tree).
cd ${CARRY_WORKTREE:?the Chromium tree holding both tags and the patch commits} || exit 1
W=${CARRY_STATE:?the folder that keeps the state of this replay}; mkdir -p $W/resolved
cur=$(git rev-parse "$3^{commit}"); : > $W/map.txt
for c in $(git rev-list --reverse "$1..$2"); do
    if [ -s $W/resolved/$c ]; then tree=$(cat $W/resolved/$c)
    else
        out=$(git merge-tree --write-tree --merge-base=$c^ $cur $c 2>&1); rc=$?
        tree=$(echo "$out" | head -1)
        if [ $rc -ne 0 ]; then echo "conflict at $c $(git log -1 --format=%s $c)"; echo "onto $cur"; echo "$out" > $W/conflict.txt; echo $cur > $W/conflict.onto; echo $c > $W/conflict.commit; exit 1; fi
    fi
    cur=$(GIT_AUTHOR_NAME="$(git log -1 --format=%an $c)" GIT_AUTHOR_EMAIL="$(git log -1 --format=%ae $c)" GIT_AUTHOR_DATE="$(git log -1 --format=%aI $c)" \
          git commit-tree $tree -p $cur -F <(git log -1 --format=%B $c))
    echo "$c $cur" >> $W/map.txt
done
echo "$cur"
