#!/usr/bin/env bash
# Put this tree's spatiand-host on this computer, the way a release is installed on anybody's:
# built by tools/make-host-release.sh -- inside the Ubuntu 22.04 root, against Spatiand's own
# FFmpeg, which the package carries in lib/ -- and installed by the package's install.sh into
# ~/.local/share/spatiand-host, with ~/.local/bin/spatiand-host a link to its launcher.
#
#   tools/install-host-here.sh [--no-restart]
#
# The owner, 2026-12-22: "spatiand host should use the same ffmpeg of spatiand". A host built by
# a bare `cargo build` on a machine that has FFmpeg's development files is linked to that
# machine's FFmpeg -- deepmagpie's host was such a build until that day, copied by hand into
# ~/.local/bin. This script is how a development machine's host is updated, every time; never a
# program copied over ~/.local/bin/spatiand-host, which is the link to the launcher now, so a
# copy would be written through it, on top of the launcher.
#
# It builds the tree it is run from, as it is: run it from a worktree of the commit to install,
# not from a checkout somebody is working in. What goes in besides the tree is what
# make-host-release.sh takes, with these in place of its own where they are not set:
#
#   SPATIAND_FFMPEG   this tree's third_party/ffmpeg/out/linux; in a worktree, which has none,
#                     the main checkout's (FFmpeg is built once a month, there)
#   SPATIAND_TARGET   this tree's own target/host-linux, as make-host-release.sh has it. Never
#                     another tree's: cargo names a crate's files by its name, version and place
#                     in the workspace, so two trees building into one folder take each other's
#                     crates for their own, and an older one goes in without a word. On
#                     deepmagpie every worktree's `target` is a link to its own folder on the
#                     share; a worktree that has none yet is told so here, before anything is
#                     built beside its source
#   SPATIAND_DIST     a scratch folder (tools/scratch_dir.py), removed when the install is done
#   SPATIAND_VERSION  today's date and the commit: this is a development install, not a release
#
# A host that is running is restarted only once it has said that no application's window is open
# in it, as restarting closes them; otherwise this says which are open, and how to restart it when
# they may close.
# With --no-restart it is never restarted, nor started.
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
restart=true
for arg in "$@"; do
    case "$arg" in
        --no-restart) restart=false ;;
        -h|--help) sed -n '2,35p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "!! unknown option: $arg (see --help)" >&2; exit 2 ;;
    esac
done
die() { echo "!! $*" >&2; exit 1; }

# The main checkout: the first worktree git lists, which is this tree where it is not a worktree.
MAIN="$(git -C "$REPO" worktree list --porcelain 2>/dev/null | sed -n '1s/^worktree //p')"
[ -n "$MAIN" ] || MAIN="$REPO"

if [ -z "${SPATIAND_FFMPEG:-}" ]; then
    for tree in "$REPO" "$MAIN"; do
        if [ -f "$tree/third_party/ffmpeg/out/linux/lib/libavutil.so" ]; then
            SPATIAND_FFMPEG="$tree/third_party/ffmpeg/out/linux"
            break
        fi
    done
    [ -n "${SPATIAND_FFMPEG:-}" ] ||
        die "no FFmpeg of Spatiand's in $REPO nor in $MAIN (third_party/ffmpeg/out/linux): build it in the 22.04 root, or set SPATIAND_FFMPEG"
fi
if [ -z "${SPATIAND_TARGET:-}" ]; then
    if [ ! -e "$REPO/target" ] && [ -L "$MAIN/target" ]; then
        elsewhere="$(readlink -f "$MAIN/target")"
        die "this tree has no target folder, and this machine keeps them away from the source (the main checkout's is $elsewhere): give it its own first, for one  ln -s $elsewhere-wt-$(basename "$REPO" | sed 's/.*-wt-//') $REPO/target"
    fi
    SPATIAND_TARGET="$(realpath -m "$REPO/target/host-linux")"
fi
commit="$(git -C "$REPO" rev-parse --short=8 HEAD)"
[ -z "$(git -C "$REPO" status --porcelain --untracked-files=no)" ] || commit="$commit-changed"
SPATIAND_VERSION="${SPATIAND_VERSION:-$(date +%Y-%m-%d)-$commit}"
scratch=
if [ -z "${SPATIAND_DIST:-}" ]; then
    scratch="$(mktemp -d "$(python3 "$REPO/tools/scratch_dir.py" install-host-here)/dist-XXXXXX")"
    SPATIAND_DIST="$scratch"
fi
export SPATIAND_FFMPEG SPATIAND_TARGET SPATIAND_DIST SPATIAND_VERSION
tidy() {
    [ -z "$scratch" ] && return
    rm -rf "$scratch"
    rmdir "$(dirname "$scratch")" 2>/dev/null || true
}
trap tidy EXIT

echo "== spatiand-host $SPATIAND_VERSION, with FFmpeg from $SPATIAND_FFMPEG =="
"$REPO/tools/make-host-release.sh"
release="$SPATIAND_DIST/spatiand-$SPATIAND_VERSION-host-linux-$(uname -m)"
[ -x "$release/install.sh" ] || die "make-host-release.sh left no release at $release"

# The applications' windows open in the host that is running, one a line, as its control socket
# lists them. It fails if the host has not answered to the end: it may have some open.
open_windows() {
    python3 - "${XDG_RUNTIME_DIR:-/tmp}/spatiand-host/control" <<'EOT'
import socket, sys
try:
    s = socket.socket(socket.AF_UNIX)
    s.settimeout(5)
    s.connect(sys.argv[1])
    s.sendall(b"list\n")
    said = b""
    while not said.endswith(b"end\n"):
        more = s.recv(65536)
        if not more:
            break
        said += more
except OSError:
    sys.exit(1)
if not said.endswith(b"end\n"):
    sys.exit(1)
for line in said.decode(errors="replace").splitlines():
    if line.startswith("window "):
        print(line.split(" ", 2)[2])
EOT
}

running=false
if command -v systemctl >/dev/null 2>&1 && systemctl --user is-active --quiet spatiand-host 2>/dev/null; then
    running=true
fi
# The package's own installer: it leaves a running host running, and starts one that is not.
if $restart; then "$release/install.sh"; else "$release/install.sh" --no-start; fi

dest="$(realpath "${XDG_DATA_HOME:-$HOME/.local/share}/spatiand-host")"
restarted=false
if $running && $restart; then
    if ! open="$(open_windows)"; then
        echo
        echo "== not restarted: the host did not say what is open in it, and restarting it closes that =="
        echo "When it may close:  systemctl --user restart spatiand-host"
    elif [ -n "$open" ]; then
        echo
        echo "== not restarted: these are open in the host, and restarting it closes them =="
        echo "$open" | sed 's/^/    /'
        echo "When they may close:  systemctl --user restart spatiand-host"
    else
        echo
        echo "== restarting the host (nothing is open in it) =="
        systemctl --user restart spatiand-host
        restarted=true
    fi
fi

# What it would load, and -- where it runs from this install -- what it has loaded: FFmpeg from
# the package's own lib/, or this install has not done what it is for.
would="$(LD_TRACE_LOADED_OBJECTS=1 "$dest/bin/spatiand-host" 2>/dev/null | awk '$1 ~ /^libavcodec\.so/ {print $3}')"
# The loader names it by the program's folder, bin/../lib: said plainly, to compare.
[ -z "$would" ] || would="$(realpath -m "$would")"
case "$would" in
    "$dest"/lib/*) ;;
    *) die "the installed host would load FFmpeg from '${would:-nowhere}', not from $dest/lib" ;;
esac
pid=
if command -v systemctl >/dev/null 2>&1; then
    # A host just started has not loaded everything at once; one that is not there at all is
    # not waited for.
    for _ in 1 2 3 4 5 6 7 8 9 10; do
        pid="$(systemctl --user show spatiand-host -p MainPID --value 2>/dev/null || true)"
        [ -n "$pid" ] && [ "$pid" != 0 ] && grep -q 'libavcodec\.so' "/proc/$pid/maps" 2>/dev/null && break
        pid=
        $restarted || systemctl --user is-active --quiet spatiand-host 2>/dev/null || break
        sleep 1
    done
fi
echo
if [ -z "$pid" ]; then
    ! $restarted || die "the host was restarted and did not stay up: journalctl --user -u spatiand-host -n 30"
    echo "installed: spatiand-host $SPATIAND_VERSION in $dest; no host is running"
elif [ "$(readlink "/proc/$pid/exe")" = "$dest/bin/spatiand-host" ]; then
    loaded="$(awk '$6 ~ /\/libavcodec\.so/ {print $6; exit}' "/proc/$pid/maps")"
    case "$loaded" in
        "$dest"/lib/*) echo "running: spatiand-host $SPATIAND_VERSION (pid $pid), with FFmpeg from $loaded" ;;
        *) die "the running host (pid $pid) loaded FFmpeg from '$loaded', not from $dest/lib" ;;
    esac
    # Programs put beside the old host by hand, which the one running does not use any more.
    for old in spatiand-host-config spatiand-host-open; do
        if [ -f "$HOME/.local/bin/$old" ] && [ ! -L "$HOME/.local/bin/$old" ]; then
            rm -f "$HOME/.local/bin/$old"
            echo "removed the earlier hand install's $HOME/.local/bin/$old"
        fi
    done
else
    echo "installed: spatiand-host $SPATIAND_VERSION in $dest"
    echo "the host that is running (pid $pid) is still the one from before: $(readlink "/proc/$pid/exe")"
    if $restarted; then die "it was restarted and is not running from $dest"; fi
fi
