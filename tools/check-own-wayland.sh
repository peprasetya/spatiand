#!/bin/sh
# tools/check-own-wayland.sh <program>...
#
# Fails if any of the programs would load the system's libwayland. The room and every Spatiand
# application carry their own Wayland code (wayland-rs's, `src/rs`), the same on the Deck, the Mac
# and the Beam Pro; wayland-backend's `server_system` and `client_system` features replace it with
# the system's libraries, loaded by name when the program runs -- so `ldd` shows nothing, and the
# only sign is the library's name among the program's strings.
#
# Cargo gives one set of features to everything built in one go, so one crate that asks for them
# (smithay's `use_system_lib` or `backend_winit`, a GUI toolkit such as eframe) gives them to all:
# on 2026-11-30 a build of the whole workspace on the Deck put the room back on the system's
# libwayland-server, three days after it had been taken off it.
bad=0
for program in "$@"; do
    # The name it is loaded by (wayland-sys asks for `.so.0` first). The bare `.so` name proves
    # nothing: wayland-backend's own error text has it whichever code is built in.
    for lib in 'libwayland-server\.so\.0' 'libwayland-client\.so\.0'; do
        if grep -aq "$lib" "$program"; then
            echo "$program would load the system's libwayland ($lib): built in one go with something that asks for it" >&2
            bad=1
        fi
    done
done
exit $bad
