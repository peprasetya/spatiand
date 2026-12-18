#!/bin/bash
# Stops this tree build (only it) when the disk has under 5 GB left.
W=${SPATIMESH_MAC:-$HOME/Developer/spatimesh-mac-chromium}
while sleep 60; do
    f=$(df -g ~ | tail -1 | awk "{print \$4}")
    if [ "$f" -lt 5 ]; then
        echo "$(date) DISK LOW ($f GB): build stopped" >> $W/logs/diskguard.log
        pkill -f "idle-run.sh build-ozone"; pkill -f "$W/chromium/src/third_party/siso/cipd/siso"
        touch $W/logs/DISKLOW; exit
    fi
done
