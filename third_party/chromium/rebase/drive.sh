#!/bin/bash
# carry.sh until a conflict the rules cannot resolve.
T=$(dirname $0); S=${CARRY_STATE:?the folder that keeps the state and logs of this carry}; W=${CARRY_WORKTREE:?}; C=${CONTINUE:-0}
while true; do
    out=$(CONTINUE=$C bash $T/carry.sh $S 2>&1); echo "$out" | grep -E "CONFLICT|FAILED|PORT DONE|still unresolved" | tee -a $S/resolve.log
    echo "$out" | grep -q "PORT DONE" && exit 0
    echo "$out" | grep -q "CONFLICT" || { echo "$out" | tail -5; exit 2; }
    # A file that could not be applied at all (gone upstream, mostly) is in no list of conflicts,
    # and no rule settles it: it stops the carry for a person, as a hard conflict does.
    failed=0; echo "$out" | grep -q "^FAILED" && failed=1
    if (cd $W && python3 $T/autoresolve.py >> $S/resolve.log 2>&1) && [ $failed = 0 ]; then C=1; else (cd $W && tail -40 $S/resolve.log | grep -E "LEFT|FAILED"); exit 1; fi
done
