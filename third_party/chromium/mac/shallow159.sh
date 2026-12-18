#!/bin/bash
# Each git dependency brought to the revision 159's DEPS names, shallow: gclient's own sync fetched the whole
# history of every dependency into the shallow clones (26 GB in ten minutes), which this disk has not got.
W=${SPATIMESH_MAC:-$HOME/Developer/spatimesh-mac-chromium}; cd $W/chromium || exit 1
marker=$W/sync159.sh
grep -E '^src/[^:]+: https://.*@[0-9a-f]{40}$' $W/logs/revinfo159.txt | while IFS= read -r line; do
    path=${line%%: *}; rev=${line##*@}; url=${line#*: }; url=${url%@*}
    [ "$path" = src ] && continue
    [ -d "$path/.git" ] || [ -f "$path/.git" ] || { echo "ABSENT $path"; continue; }
    cd "$path" || continue
    gd=$(git rev-parse --git-dir)
    if ! git cat-file -e "$rev^{commit}" 2>/dev/null; then
        ok=0
        for try in 1 2 3 4; do git fetch -q --depth 1 "$url" "$rev" 2>/dev/null && { ok=1; break; }; sleep 20; done
        [ $ok = 1 ] || { echo "FETCHFAIL $path $rev"; cd $W/chromium; continue; }
    fi
    if [ "$(git rev-parse HEAD)" != "$rev" ]; then
        git checkout -q -f "$rev" 2>/dev/null || { echo "CHECKOUTFAIL $path"; cd $W/chromium; continue; }
        git clean -q -fd 2>/dev/null
        echo "MOVED $path $rev"
    else
        git checkout -q -f "$rev" 2>/dev/null
    fi
    if [ -n "$(find "$gd/objects/pack" -name '*.pack' -newer "$marker" -size +5M 2>/dev/null | head -1)" ] || [ -n "$(find "$gd/objects/pack" -name 'tmp_pack_*' 2>/dev/null | head -1)" ]; then
        find "$gd/objects/pack" -name 'tmp_pack_*' -delete
        echo "$rev" > "$gd/shallow"
        git for-each-ref --format='%(refname)' | while read r; do git update-ref -d "$r"; done
        rm -f "$gd/FETCH_HEAD"
        git reflog expire --expire=now --all 2>/dev/null
        git gc -q --prune=now 2>/dev/null
        echo "SHRUNK $path -> $(du -sh "$gd" | cut -f1)"
    fi
    cd $W/chromium
done
echo "end $(date)"; df -g ~ | tail -1
touch $W/logs/shallow159.done
