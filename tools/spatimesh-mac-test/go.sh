#!/bin/sh
# go.sh <png> [wait seconds] [extra SpatiMesh flags and URLs...]: SpatiMesh in the snapshot room,
# started with the switches the room itself gives it (crates/spatiand/src/own.rs), drawn by the
# GPU as the installed one is. SOFT=1: software drawing. SOUND=1: the room's sound.
# SPATIAND_STEPS="click:u,v;wait:2;..." drives it (crates/spatiand/src/backend_snapshot.rs).
OUT=$1; WAIT=${2:-30}; shift 2
SRC=$HOME/Developer/spatimesh-mac-chromium/chromium/src
L="$SRC/out/mac-ozone/SpatiMesh.app/Contents/Frameworks/SpatiMesh Framework.framework/Versions/Current/Libraries"
# FFmpeg: the build leaves LINKS there to the one staged build (third_party/chromium/mac/ozbuild.sh).
# A tree built before that gets the same links here, never a copy: Spatiand carries one FFmpeg.
ls "$L"/libavcodec.*.dylib >/dev/null 2>&1 || for lib in "$SRC"/third_party/spatiand_ffmpeg/lib/lib*.[0-9]*.dylib; do
  case $lib in *.*.*.*.dylib) continue ;; esac
  ln -sfn "$lib" "$L/$(basename "$lib")"
done
mkdir -p /tmp/smtest/rt /tmp/smtest/apps /tmp/smtest/config; chmod 700 /tmp/smtest/rt
echo "${SOFT:+--disable-gpu} $@" > /tmp/smtest/flags
pkill -f "user-data-dir=/tmp/smtest/profile" 2>/dev/null
cd /tmp/smtest; rm -f "$OUT"
export XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR:-/tmp/smtest/rt} XDG_CONFIG_HOME=/tmp/smtest/config SPATIAND_SNAPSHOT_SOUND=${SOUND:-0} RUST_LOG=info SPATIAND_BACKEND=snapshot SPATIAND_HMD=null SPATIAND_INPUT=off SPATIAND_XWAYLAND=off SPATIAND_SNAPSHOT="$OUT" SPATIAND_SNAPSHOT_MODE=flat SPATIAND_CLIENT_WAIT=$WAIT SPATIAND_CLIENT=/tmp/smtest/run.sh
# The room: a copy in the rig if there is one (another session may be rebuilding the checkout's).
ROOM=/tmp/smtest/spatiand-mac; [ -x "$ROOM" ] || ROOM=$HOME/Developer/Spatiand/crates/spatiand-mac/target/release/spatiand-mac
timeout $((WAIT + 60)) "$ROOM" > /tmp/smtest/room.log 2>&1
pkill -f "user-data-dir=/tmp/smtest/profile" 2>/dev/null
grep -v "smithay\|tracing" /tmp/smtest/room.log | grep -i "exited\|drew\|wrote\|may need" | cut -c1-200
