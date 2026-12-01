#!/bin/sh
# Download the newest release of spatiand-host from GitHub, check it, and run its installer:
#
#   curl -fsSL https://raw.githubusercontent.com/peprasetya/spatiand/master/tools/get-spatiand-host.sh | sh
#
# It is the same as downloading spatiand-<date>-host-linux-x86_64.tar.gz from
# https://github.com/peprasetya/spatiand/releases yourself, unpacking it and running ./install.sh
# (docs/install-host.md says what that does): nothing as root, everything in your home. Options
# after `sh -s --` go to the installer (--no-start).
#
# SPATIAND_HOST_RELEASES names another place to ask than GitHub's list of the latest release (a
# file or address holding the same JSON), for trying this script.
set -eu

machine=$(uname -m)
[ "$machine" = x86_64 ] || { echo "!! spatiand-host is built for x86_64 computers, and this one is $machine" >&2; exit 1; }
[ "$(id -u)" != 0 ] || { echo "!! run this as yourself, not as root: the host runs your applications, as you" >&2; exit 1; }
for tool in curl tar sha256sum; do
    command -v "$tool" >/dev/null 2>&1 || { echo "!! this needs $tool, which is not installed here" >&2; exit 1; }
done

releases=${SPATIAND_HOST_RELEASES:-https://api.github.com/repos/peprasetya/spatiand/releases/latest}
work=$(mktemp -d "${TMPDIR:-/tmp}/spatiand-host.XXXXXX")
trap 'rm -rf "$work"' EXIT

# The release's files, by their addresses in GitHub's answer: the package and its checksum.
curl -fsSL "$releases" -o "$work/release.json" || { echo "!! could not ask $releases for the latest release" >&2; exit 1; }
package=$(tr ',' '\n' < "$work/release.json" | sed -n 's/.*"browser_download_url": *"\([^"]*-host-linux-'"$machine"'\.tar\.gz\)".*/\1/p' | head -1)
[ -n "$package" ] || { echo "!! the latest release has no spatiand-host for $machine; see https://github.com/peprasetya/spatiand/releases" >&2; exit 1; }
name=${package##*/}

echo "downloading $name"
curl -fL --progress-bar "$package" -o "$work/$name"
curl -fsSL "$package.sha256" -o "$work/$name.sha256"
( cd "$work" && sha256sum -c "$name.sha256" >/dev/null ) || { echo "!! $name is not what its checksum says: not installed" >&2; exit 1; }
tar -xzf "$work/$name" -C "$work"
# The installer may ask nothing of this script's own input, which is the script itself when piped.
"$work/${name%.tar.gz}/install.sh" "$@" </dev/null
