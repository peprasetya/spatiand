#!/bin/sh
# Starts spatiand-host from an installed release (tools/make-host-release.sh): the program is
# bin/spatiand-host beside this, and this is what ~/.local/bin/spatiand-host is a link to.
#
# The program carries FFmpeg (lib/) and asks the system for the rest: the GPU's own libraries
# (libgbm, libva, libdrm), xkbcommon, Opus. Those belong to the system where it has them -- a GPU
# driver is loaded by the libva installed with it, not by an older one from somewhere else. But a
# machine with no GPU and no desktop has none of them, and the program would not load at all,
# where it is still worth having: it keeps the applications' settings in step between the owner's
# machines. So each of them is also here, in lib/fallback/<its name>/, and is used only when the
# system has not got it -- asked of the loader itself, which lists what it could not find.
self=$(readlink -f "$0" 2>/dev/null) || self=$0
here=$(dirname "$self")
program=$here/bin/spatiand-host
[ -x "$program" ] || { echo "spatiand-host: no program at $program: install the release again" >&2; exit 127; }

was=${LD_LIBRARY_PATH-}
own=
turn=0
while [ "$turn" -lt 8 ]; do
    turn=$((turn + 1))
    path=$own${own:+${was:+:}}$was
    missing=$(LD_LIBRARY_PATH=$path LD_TRACE_LOADED_OBJECTS=1 "$program" 2>/dev/null |
        sed -n 's/^[[:space:]]*\([^[:space:]]*\) => not found.*/\1/p' | sort -u)
    [ -n "$missing" ] || break
    added=
    for library in $missing; do
        [ -d "$here/lib/fallback/$library" ] || continue
        own=$own${own:+:}$here/lib/fallback/$library
        added=yes
    done
    if [ -z "$added" ]; then
        echo "spatiand-host cannot start: this system has not got $(echo $missing | sed 's/ /, /g')" >&2
        exit 127
    fi
done
if [ -n "$own" ]; then
    # The program takes this back out of what it hands the applications it starts.
    SPATIAND_HOST_LIBRARY_PATH_WAS=$was
    LD_LIBRARY_PATH=$own${was:+:}$was
    export SPATIAND_HOST_LIBRARY_PATH_WAS LD_LIBRARY_PATH
fi
exec "$program" "$@"
