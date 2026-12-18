#!/bin/bash
# idle-run.sh <name> <command...>: runs a compile on littleotter only while the owner is not using it.
# The owner's rule: this Mac compiles only when he is not at it. The command runs under caffeinate
# and nice; every 20 s the HID idle time is read; used in the last 2 minutes -> the command's
# whole process group is stopped (TERM; siso and make go on from what they had when run again),
# and it is started again once the Mac has been idle for 20 minutes. Ends when the command ends
# by itself. Stage: logs/<name>.stage (history beside it); output: logs/<name>.log (appended).
# IDLE_FIRST: the idle time wanted before the first start (default: the 2 minutes).
# Memory: the first 159 build ran 161 python actions at once, filled the 32 GB and the Mac ended in
# a watchdog panic (2026-12-09 07:35). Under 25 % free the build is stopped as if the Mac were in use.
name=$1; shift
W=${SPATIMESH_MAC:-$HOME/Developer/spatimesh-mac-chromium}
stage=$W/logs/$name.stage; log=$W/logs/$name.log
idle() { ioreg -c IOHIDSystem | awk '/HIDIdleTime/ {print int($NF/1000000000); exit}'; }
memfree() { m=$(memory_pressure 2>/dev/null | awk -F': ' '/free percentage/ {print int($2)}'); echo "${m:-100}"; }
say() { echo "$(date '+%m-%d %H:%M:%S') $*" >> "$stage.history"; echo "$(date '+%m-%d %H:%M:%S') $*" > "$stage"; }
BUSY=${IDLE_BUSY:-120}; RESUME=${IDLE_RESUME:-1200}
run=0
while :; do
    need=${IDLE_FIRST:-$BUSY}; [ $run -gt 0 ] && need=$RESUME
    while [ "$(idle)" -lt "$need" ] || [ "$(memfree)" -lt 40 ]; do say "waiting: Mac in use (idle $(idle)s, need ${need}s; memory free $(memfree)%); run $run"; sleep 60; done
    run=$((run+1))
    say "running (run $run)"
    echo "==== run $run $(date) ====" >> "$log"
    # its own process group, so that all of it can be stopped
    perl -e 'setpgrp(0,0); exec @ARGV' caffeinate -i -s nice -n 10 "$@" >> "$log" 2>&1 &
    pid=$!
    stopped=0
    while kill -0 $pid 2>/dev/null; do
        sleep 20
        i=$(idle); m=$(memfree)
        if kill -0 $pid 2>/dev/null && { [ "$i" -lt "$BUSY" ] || [ "$m" -lt 25 ]; }; then
            say "stopping: Mac in use (idle ${i}s) or memory low (free ${m}%)"
            kill -TERM -$pid 2>/dev/null; sleep 15; kill -KILL -$pid 2>/dev/null
            stopped=1; break
        fi
    done
    if [ $stopped = 0 ]; then
        wait $pid; rc=$?
        say "done rc=$rc (run $run)"
        echo "==== done rc=$rc $(date) ====" >> "$log"
        exit $rc
    fi
    wait $pid 2>/dev/null
    echo "==== stopped for the owner $(date) ====" >> "$log"
done
