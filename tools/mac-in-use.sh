#!/bin/sh
# What on this Mac an install of Spatiand would cut off: run it on the Mac just before Spatiand is
# stopped there.
#
#     sh tools/mac-in-use.sh
#
# One line for each of: a device (a Deck, a Beam Pro) that has this Mac's windows in use now, and each
# of Spatiand's own applications that is open here, in the room or on the desktop. The device is
# known from what the app writes as one attaches and leaves (`MacHost.sayUse`), the applications from
# the list of processes: names and numbers, never arguments. It changes nothing.
#
# It exits as tools/host-in-use.py does for a Linux host: with 0 if nothing is in use, with 3 if what
# was printed is, and with 1 if it cannot tell, when something may be: a Spatiand runs that has not
# said whether a device is attached, as one older than this script never does.
#
# (SpatiPal's, SpatiKey's and the storage service's programs run by themselves and hold nothing of
# anybody's: they are not counted.)
said=${SPATIAND_USE_FILE:-$HOME/Library/Application Support/Spatiand/host-in-use}

list=$(ps -Ao pid=,comm=) || { echo "the list of processes could not be read" >&2; exit 1; }
open=$(printf '%s\n' "$list" | awk '
  { pid = $1; at = index($0, "/Spatiand.app/Contents/") }
  !at { next }
  { name = substr($0, at + length("/Spatiand.app/Contents/")); sub(/[ \t]+$/, "", name) }
  name == "MacOS/Spatiand" { print "room", pid; next }
  name == "Helpers/SpatiMesh.app/Contents/MacOS/SpatiMesh" { print "open SpatiMesh (pid " pid ")"; next }
  name ~ /^MacOS\/spati/ && name !~ /^MacOS\/(spatipal|spatikey|spatikey-host|spatiand-storage)$/ {
    sub(/^MacOS\//, "", name); print "open " name " (pid " pid ")"
  }')

in_use=0
applications=$(printf '%s\n' "$open" | sed -n 's/^open //p')
if [ -n "$applications" ]; then
  printf '%s\n' "$applications"
  in_use=1
fi

# (More than one: a test's beside the one that is used, which alone writes.)
rooms=$(printf '%s\n' "$open" | sed -n 's/^room //p')
if [ -n "$rooms" ]; then
  pid=$(sed -n 's/^pid \([0-9][0-9]*\)$/\1/p' "$said" 2>/dev/null)
  device=$(sed -n 's/^device //p' "$said" 2>/dev/null)
  told=no
  for room in $rooms; do [ "$room" = "$pid" ] && told=yes; done
  case "$told $device" in
    "yes none") ;;
    "yes attached "*) echo "a device uses this Mac's windows, since $(date -r "${device#attached }" '+%H:%M' 2>/dev/null || echo "it attached")"; in_use=1 ;;
    *)
      [ "$in_use" = 1 ] && exit 3
      echo "the Spatiand that runs here has not said whether a device uses this Mac" >&2
      exit 1 ;;
  esac
fi
[ "$in_use" = 0 ] || exit 3
