#!/bin/sh
# SpatiPal's figure drawn by the Beam Pro's own graphics card, with no glasses on it, no room and
# nobody's settings: a picture for each thing it is asked to do, and what a frame of it takes. The
# code is the room's own (crates/spatiand/src/avatar.rs), called from adb's shell by
# crates/spatiand-android/src/android/figure_probe.rs. Nothing is installed; the phone may be asleep.
#
#   tools/figure-on-phone.sh OUT [LIST.json [FIGURE.glb...]]
#
# OUT      a folder for the pictures (PPM) and what was said (log.txt)
# LIST     [{"figure": {...}, "out": "name.ppm"}, ...]: what SpatiPal tells the room of its figure
#          (`avatar` in the protocol's notes), a `path` in it being the name of a FIGURE given, and
#          `time` holding it at that many seconds. Without one, Spati in a few of its states.
#
# The times are for telling one build from another, taken one after the other: asleep, the phone's
# clocks are low. ANDROID_SERIAL as for adb.
set -eu
[ $# -ge 1 ] || { sed -n '2,17s/^# \{0,1\}//p' "$0"; exit 2; }
mkdir -p "$1"
out=$(cd "$1" && pwd)
list=${2:+$(realpath "$2")}
shift; [ $# -eq 0 ] || shift
n=$#
while [ "$n" -gt 0 ]; do f=$(realpath "$1"); shift; set -- "$@" "$f"; n=$((n - 1)); done
cd "$(dirname "$0")/.."
. android/ndk.sh
android/xkbcommon/build.sh
android/eglshim/build.sh
work=$(mktemp -d "$(python3 tools/scratch_dir.py figure-on-phone)/run-XXXXXX")
there=/data/local/tmp/figure-on-phone
ADB="adb ${ANDROID_SERIAL:+-s $ANDROID_SERIAL}"
trap 'rm -rf "$work"; $ADB shell rm -rf "$there" || true' EXIT

if [ -z "$list" ]; then
    list=$work/list.json
    for s in idle listening hearing thinking working talking happy; do
        printf ',{"figure":{"state":"%s","time":0.9},"out":"%s.ppm"}\n' "$s" "$s"
    done | sed '1s/^,/[/; $s/$/]/' > "$list"
fi
ANDROID_NDK_HOME=$SPATIAND_NDK RUSTFLAGS="-L native=$(pwd)/android/xkbcommon/out" \
    cargo ndk -t arm64-v8a -P 34 -o "$work/lib" build --release -p spatiand-android --features figure-probe
cat > "$work/run.c" <<'C'
#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>
int main(int count, char **said) {
  void *room = dlopen("./libspatiand.so", RTLD_NOW);
  int (*draw)(const char *) = room ? (int (*)(const char *))dlsym(room, "spatiand_figure_probe") : 0;
  if (!draw || count < 2) { fprintf(stderr, "%s\n", dlerror()); return 2; }
  int drawn = draw(said[1]);
  fflush(stderr);
  _Exit(drawn);
}
C
"$SPATIAND_NDK"/toolchains/llvm/prebuilt/*/bin/clang --target=aarch64-linux-android34 -o "$work/run" "$work/run.c" -ldl
cp "$list" "$work/list.json" 2>/dev/null || true
# EGL by the name smithay opens it by, as in the app (android/build.sh).
cp android/eglshim/out/libeglshim.so "$work/libEGL.so.1"
$ADB shell "rm -rf $there && mkdir -p $there"
$ADB push "$work/run" "$work/list.json" "$work/libEGL.so.1" "$work/lib/arm64-v8a/libspatiand.so" android/xkbcommon/out/libxkbcommon.so "$@" "$there/" >/dev/null 2>&1
# Packed before it is fetched: a phone asleep sends 2 MB a minute.
$ADB shell "cd $there && LD_LIBRARY_PATH=. ./run list.json 2>&1 | tee log.txt; tar czf out.tgz log.txt *.ppm"
$ADB pull "$there/out.tgz" "$work/out.tgz" >/dev/null
tar xzf "$work/out.tgz" -C "$out"
! grep "ERROR\|panicked" "$out/log.txt"
