#!/usr/bin/env bash
# Let SpatiMesh make its sandbox on Ubuntu (23.10 and later), and on any system that keeps user
# namespaces from programs AppArmor has no profile for.
#
# SpatiMesh is Chromium, and Chromium's sandbox is made of user namespaces. Such a system
# (kernel.apparmor_restrict_unprivileged_userns = 1) refuses them to a program without a profile
# that allows them, and Chromium then stops as it starts -- "No usable sandbox!" in
# ~/.local/share/spatiand-apps.log, and in the room no browser window ever comes. Ubuntu ships
# such a profile for Chrome and for its own Chromium, by their paths; this is the same profile for
# SpatiMesh's path, and it confines nothing. SteamOS has no AppArmor and needs none of it.
#
#   sudo tools/install-apparmor.sh [the spatimesh program]
#
# With no program named, every user's installed release: ~/.local/share/spatiand/release.
# DESTDIR writes the profile under that folder instead, with no root and nothing loaded.
# `--remove` takes it away again.
set -euo pipefail

ROOT="${DESTDIR:-}"
PROFILE=/etc/apparmor.d/spatiand-spatimesh
if [[ $EUID -ne 0 && -z "$ROOT" ]]; then
    echo "!! Run this with sudo:  sudo $0" >&2
    exit 1
fi
if [ "${1:-}" = --remove ]; then
    [ -f "$ROOT$PROFILE" ] || exit 0
    [ -n "$ROOT" ] || apparmor_parser -R "$PROFILE" 2>/dev/null || true
    rm -f "$ROOT$PROFILE"
    echo "removed $ROOT$PROFILE"
    exit 0
fi

# @{HOME} is AppArmor's own name for any user's home folder.
PROGRAM="${1:-@{HOME\}/.local/share/spatiand/release/lib/spatimesh/spatimesh}"
# The newest policy version this system's AppArmor has: a profile may not name a later one.
ABI=$(ls /etc/apparmor.d/abi 2>/dev/null | grep -E '^[0-9]+\.[0-9]+$' | sort -V | tail -1)
ABI="${ABI:-4.0}"

install -d "$ROOT/etc/apparmor.d"
cat > "$ROOT$PROFILE" <<EOF
# Spatiand: SpatiMesh (Chromium) may make the user namespaces its sandbox is built of, as Ubuntu's
# own profiles let Chrome and Chromium. It confines nothing. tools/install-apparmor.sh wrote it.

abi <abi/$ABI>,
include <tunables/global>

profile spatiand-spatimesh "$PROGRAM" flags=(unconfined) {
  userns,
  @{exec_path} mr,

  include if exists <local/spatiand-spatimesh>
}
EOF
echo "wrote $ROOT$PROFILE"
if [ -z "$ROOT" ]; then
    apparmor_parser -r "$PROFILE"
    echo "loaded: SpatiMesh may make its sandbox"
fi
