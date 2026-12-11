#!/bin/bash
# replay.sh again and again, with replay-auto.py in between, until a conflict needs a person.
#   replay-drive.sh <from-tag> <old-head> <onto>      (e.g. 159.0.8154.33 refs/carry159/pdf 159.0.8154.58)
# After resolving by hand (replay-fix.sh get, edit, replay-fix.sh put) run it again; touch
# $CARRY_STATE/work.keep to keep the edited work/ for one more round.
T=$(dirname $0); W=${CARRY_STATE:?}; : ${CARRY_WORKTREE:?}
while :; do
    out=$($T/replay.sh "$1" "$2" "$3"); rc=$?
    if [ $rc -eq 0 ]; then echo "carried: $(echo "$out" | tail -1)"; echo "$out" | tail -1 > $W/head; exit 0; fi
    echo "$out" | head -1
    [ -e $W/work.keep ] && rm $W/work.keep || $T/replay-fix.sh get | grep -v ': [0-9]* conflicts' ; python3 $T/replay-auto.py || { echo "needs a person"; exit 1; }
    $T/replay-fix.sh put >/dev/null || exit 1
done
