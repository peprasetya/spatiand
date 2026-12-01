#!/bin/sh
# Remove what a spatiand-host release's install.sh installed (tools/install-host.sh): the service,
# the programs at ~/.local/share/spatiand-host, and ~/.local/bin/spatiand-host.
#
#   ./uninstall.sh
#
# The host is stopped first, which closes the applications it holds open. What it knows stays, as
# it does when any program is removed -- which devices are paired, its list of applications, the
# settings it shares with your other machines; where they are is said at the end.
set -u

dest=${XDG_DATA_HOME:-$HOME/.local/share}/spatiand-host
bin=$HOME/.local/bin
config=${XDG_CONFIG_HOME:-$HOME/.config}
unit=$config/systemd/user/spatiand-host.service

case "${1:-}" in
    "") ;;
    -h|--help) sed -n '2,9p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "!! unknown option: $1 (see --help)" >&2; exit 2 ;;
esac

if command -v systemctl >/dev/null 2>&1 && systemctl --user show-environment >/dev/null 2>&1; then
    systemctl --user disable --now spatiand-host >/dev/null 2>&1 && echo "stopped the host, and it no longer starts at login"
    rm -f "$unit"
    systemctl --user daemon-reload
else
    rm -f "$unit"
    echo "if a host is running here, stop it yourself: nothing here could be asked to"
fi
# Only the link this install made: a program somebody put there themselves is theirs.
if [ -L "$bin/spatiand-host" ] && [ "$(readlink "$bin/spatiand-host")" = "$dest/spatiand-host.sh" ]; then
    rm -f "$bin/spatiand-host"
fi
# This script is inside what it removes; a shell has read all of it by now.
rm -rf "$dest"
echo "removed $dest"
echo
echo "Kept, yours to delete: $config/spatiand-host (paired devices, the list of applications)"
echo "and $config/spatiand (the settings shared with your other machines)."
