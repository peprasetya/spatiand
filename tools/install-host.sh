#!/bin/sh
# Install spatiand-host from an unpacked release folder (tools/make-host-release.sh makes it), or
# update the one installed: run it again from a newer release.
#
#   ./install.sh [--no-start]
#
#   --no-start   install it, and leave starting it to you
#
# spatiand-host makes a Linux computer one of your Spatiand machines: its applications open as
# windows in the glasses, and the settings of Spatiand's applications are kept the same on it as
# on your other machines. It runs as you, not as root, and everything lands in your home:
#
#   ~/.local/share/spatiand-host                     the programs and the libraries they carry
#   ~/.local/bin/spatiand-host                       how it is started
#   ~/.config/systemd/user/spatiand-host.service     started at login, where there is systemd
#
# A host that is running is not restarted: the applications it holds open would close. The new
# one starts the next time it is; the installer says how.
set -u

here=$(cd "$(dirname "$0")" && pwd)
from=$here/spatiand-host
dest=${XDG_DATA_HOME:-$HOME/.local/share}/spatiand-host
bin=$HOME/.local/bin
units=${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user

start=true
for arg in "$@"; do
    case "$arg" in
        --no-start) start=false ;;
        -h|--help) sed -n '2,17p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "!! unknown option: $arg (see --help)" >&2; exit 2 ;;
    esac
done

say() { printf '\n== %s ==\n' "$1"; }
die() { printf '\n!! %s\n' "$1" >&2; exit 1; }
# What make-host-release.sh wrote of the release: version, commit, glibc, machine.
built() { sed -n "s/^$1=//p" "$2/VERSION" 2>/dev/null; }
# Whether version $1 is at least $2, both "major.minor".
at_least() {
    [ "${1%%.*}" -gt "${2%%.*}" ] 2>/dev/null && return 0
    [ "${1%%.*}" -eq "${2%%.*}" ] 2>/dev/null && [ "${1#*.}" -ge "${2#*.}" ] 2>/dev/null
}

[ -x "$from/bin/spatiand-host" ] || die "no spatiand-host folder beside this script: unpack the whole release, then run its install.sh"
[ "$(id -u)" != 0 ] || die "run this as yourself, not as root: the host runs your applications, as you, from your home"

say "spatiand-host $(built version "$from")"
machine=$(uname -m)
[ "$machine" = "$(built machine "$from")" ] ||
    die "this release is for $(built machine "$from") computers, and this one is $machine"
needs=$(built glibc "$from")
has=$(getconf GNU_LIBC_VERSION 2>/dev/null | sed 's/^glibc //')
[ -n "$has" ] || die "this system's C library is not glibc (Alpine's is musl): this release cannot run here"
at_least "$has" "$needs" ||
    die "this system's glibc is $has and this release needs $needs or newer (Ubuntu 22.04, Debian 12, Fedora 36 and later have it)"

was_running=false
if command -v systemctl >/dev/null 2>&1 && systemctl --user is-active --quiet spatiand-host 2>/dev/null; then
    was_running=true
fi
# One that somebody started in a terminal, which systemd knows nothing of: it listens at the host's socket. A second
# beside it ends at once, five times, and then is not started again.
socket=${XDG_RUNTIME_DIR:-${TMPDIR:-/tmp}}/spatiand-host/control
by_hand=false
if ! $was_running && grep -qF " $socket" /proc/net/unix 2>/dev/null; then
    by_hand=true
fi

say "the programs, to $dest"
# Made whole beside the old one and swapped in: a host that is running keeps the files it has
# open, and one started half way through a copy would find half a release.
mkdir -p "$(dirname "$dest")" "$bin" || die "could not make $dest"
rm -rf "$dest.new" "$dest.old"
cp -R "$from" "$dest.new" || die "could not copy the release to $dest.new"
[ ! -e "$dest" ] || mv "$dest" "$dest.old" || die "could not move the old $dest aside"
mv "$dest.new" "$dest" || die "could not put the release at $dest"
rm -rf "$dest.old"

# How it is started. A program put here by hand, as the service file's notes once taught, is
# replaced by the link. Its settings window beside it is left: a host still running from that
# install offers it from there until it is restarted.
rm -f "$bin/spatiand-host"
ln -s "$dest/spatiand-host.sh" "$bin/spatiand-host" || die "could not link $bin/spatiand-host"
if [ -f "$bin/spatiand-host-config" ] && [ ! -L "$bin/spatiand-host-config" ]; then
    echo "$bin/spatiand-host-config is an earlier install's settings window: once the host has been"
    echo "restarted it is not used any more (the one in $dest/bin is), and can be deleted"
fi

say "what this computer can do"
"$bin/spatiand-host" --check || die "spatiand-host does not start here; what it said is above"

say "starting it"
if ! command -v systemctl >/dev/null 2>&1 || ! systemctl --user show-environment >/dev/null 2>&1; then
    if $by_hand; then
        echo "A host is running, and is left running: ending it closes the applications it holds open."
        echo "The new one is what you start next."
        echo
    fi
    cat <<EOT
There is no systemd for your account here (or none reachable from this terminal), so nothing
starts it by itself. Start it with

    $bin/spatiand-host

and have it started when you log in by whatever this system offers for that.
EOT
else
    mkdir -p "$units"
    cp "$dest/spatiand-host.service" "$units/spatiand-host.service" || die "could not write $units/spatiand-host.service"
    systemctl --user daemon-reload
    # One that ended five times within two minutes is not started again before it is told that this is over.
    systemctl --user reset-failed spatiand-host >/dev/null 2>&1 || true
    if ! $start; then
        echo "installed, not started. To start it now and at every login:"
        echo "    systemctl --user enable --now spatiand-host"
    elif $was_running; then
        systemctl --user enable spatiand-host >/dev/null 2>&1
        cat <<EOT
A host is running, and is left running: restarting it closes the applications it holds open.
The new one starts when you say so:

    systemctl --user restart spatiand-host
EOT
    elif $by_hand; then
        systemctl --user enable spatiand-host >/dev/null 2>&1
        cat <<EOT
A host that was started by hand is running, and is left running: ending it closes the applications
it holds open. The new one is started at your next login, or when you have ended that one and say so:

    systemctl --user start spatiand-host
EOT
    elif systemctl --user enable --now spatiand-host >/dev/null 2>&1; then
        sleep 1
        if systemctl --user is-active --quiet spatiand-host; then
            echo "running, and started at every login (systemctl --user status spatiand-host)"
        else
            echo "!! it did not stay up. What it said:"
            journalctl --user -u spatiand-host -n 20 --no-pager 2>/dev/null
        fi
    else
        echo "!! systemctl --user enable --now spatiand-host failed; try it yourself to see why"
    fi
    # Without this the host stops when you log out, and starts only when you log in.
    if command -v loginctl >/dev/null 2>&1 &&
        [ "$(loginctl show-user "$(id -un)" -p Linger --value 2>/dev/null)" != yes ]; then
        cat <<EOT

To keep it running when nobody is logged in to this computer (a server, a machine in another
room), once, with your password:

    sudo loginctl enable-linger $(id -un)
EOT
    fi
fi

port=$(sed -n 's/^port *= *\([0-9]*\).*/\1/p' "${XDG_CONFIG_HOME:-$HOME/.config}/spatiand-host/host.toml" 2>/dev/null)
say "next"
cat <<EOT
Pair the device your glasses are on with this computer, once. Here:

    spatiand-host --pair

It shows a code. In the glasses, open the room's settings, "Remote computers", "Add a computer",
give this computer's name or address, and type the code. If a firewall is on here, let UDP port ${port:-47600} in.

On a computer that shows applications, "Host settings" is the first of them in the glasses:
add the programs installed here to its list there.

To remove it: $dest/uninstall.sh
EOT
case ":$PATH:" in *":$bin:"*) ;; *) echo; echo "($bin is not on your PATH: give the whole path, $bin/spatiand-host)" ;; esac
