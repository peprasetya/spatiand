#!/bin/bash
# replay-fix.sh get : the conflicted files of the stopped commit into $CARRY_STATE/work/ (with diff3 markers)
# replay-fix.sh put : the edited files back as a resolved tree for that commit (refuses while markers remain)
cd ${CARRY_WORKTREE:?} || exit 1
W=${CARRY_STATE:?}; c=$(cat $W/conflict.commit); tree=$(head -1 $W/conflict.txt)
files=$(sed -n '2,/^$/p' $W/conflict.txt | awk 'NF{print $4}' | sort -u)
case $1 in
get) rm -rf $W/work; for f in $files; do mkdir -p $W/work/$(dirname $f); git cat-file -p $tree:$f > $W/work/$f 2>/dev/null || echo "(not in tree: deleted on one side) $f"; echo "$f: $(grep -c '^<<<<<<<' $W/work/$f) conflicts"; done;;
put) export GIT_INDEX_FILE=$W/index.tmp; rm -f $GIT_INDEX_FILE; git read-tree $tree
     for f in $files; do
        if [ -f $W/work/$f ]; then grep -n '^<<<<<<<\|^>>>>>>>\|^=======$' $W/work/$f && { echo "markers left in $f"; exit 1; }
            mode=$(git ls-tree $tree $f | awk '{print $1}'); git update-index --add --cacheinfo ${mode:-100644},$(git hash-object -w $W/work/$f),$f
        else git update-index --force-remove $f; fi
     done
     git write-tree > $W/resolved/$c; echo "resolved $c -> $(cat $W/resolved/$c)"; mkdir -p $W/done; cp -r $W/work $W/done/$c;;
esac
