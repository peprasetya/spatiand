#!/bin/bash
# run.sh <Spatiand.app> <scratch folder> <letters, or -> <mode> [seconds] [later ...]
#
# On the Mac: the made-up program with those windows, and what the app says of them; both have ended
# when this has. The modes: --selftest-list (what each window is to the room) and
# --selftest-window-mode (the room's own handling of them, with no room). With - for the letters and
# WHAT=<bundle id>, --selftest-list of that program instead, which is only looked at.
#   run.sh ~/Developer/stage-x/Spatiand.app ~/Developer/stage-x/test ABCDEFGIJKLMNH --selftest-list
#   run.sh ... z --selftest-window-mode 27 B@9+5 A@10+5 D@17+3 E@22+3 F@27+3
# The letters: A a dialog over the main window, B one beside it, C a tool panel, D E F lists at the
# menus' level (inside, past the edge, on its own), G M child windows, H a sheet, I a dialog that is
# a child, J a tooltip, K a window of one pixel, L one nobody can see, N an overlay of the screen.
# The program is seven seconds old when the app starts, and must be: until then a running room is
# passing it over (main.swift).
APP=$1 T=$2 LETTERS=$3 MODE=$4 FOR=${5:-8}; shift $(($# < 5 ? $# : 5))
HERE=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$T/MacWinTest.app/Contents/MacOS" "$T/home"
if [ "$LETTERS" != - ]; then
  if [ "$HERE/main.swift" -nt "$T/MacWinTest.app/Contents/MacOS/macwintest" ]; then
    cp "$HERE/Info.plist" "$T/MacWinTest.app/Contents/"
    nice swiftc -O "$HERE/main.swift" -o "$T/MacWinTest.app/Contents/MacOS/macwintest" 2>/dev/null || { echo "the test program did not build"; exit 1; }
  fi
  : > "$T/program.out"
  open -n -g -j --stdout "$T/program.out" "$T/MacWinTest.app" --args "$LETTERS" 60 "$@"
  sleep 6.5; cat "$T/program.out"
fi
: > "$T/app.out"
# (A home of its own: the app would otherwise put a long log of the installed one's aside.)
open -n -g -j --stdout "$T/app.out" --stderr "$T/app.err" --env HOME="$T/home" --env CFFIXED_USER_HOME="$T/home" \
  "$APP" --args "$MODE" "${WHAT:-com.example.macwintest}" --for "$FOR"
P=$APP/Contents/MacOS/Spatiand
for i in $(seq 1 $((FOR * 3 + 30))); do sleep 0.3; pgrep -f "$P $MODE" >/dev/null || break; done
pkill -f "$P $MODE" && echo "(it had not ended, and was stopped)"
grep -v "^window events" "$T/app.out"
[ "$LETTERS" = - ] || pkill -f "$T/MacWinTest.app/Contents/MacOS/macwintest"
exit 0
