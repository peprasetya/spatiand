#!/bin/sh
# Builds everything the Deck runs, from the repository's root inside the build container:
#
#     sh tools/deck-build.sh        (the Deck's ~/build.sh does, through podman)
#
# In two goes, not `cargo build --release` of the whole workspace: cargo gives one set of features
# to everything built in one go, and the host's settings window (eframe) asks for the system's
# libwayland-client, which the room and the applications must not be given -- see
# tools/check-own-wayland.sh, which is run on them at the end.
#
# FFmpeg is not built here but by third_party/ffmpeg/build.sh linux, once, in the same container (the
# command is in it, under "linux)"): it needs what the Deck has only in ~/spatiand-build. Where its
# version or its patches have changed since, the build below stops and says so. With it is built the one
# shared BoringSSL (third_party/boringssl), in its folder: the programs are built with that one, and find
# it as they find FFmpeg, in third_party/ffmpeg/out/linux/lib.
set -e
cd "$(dirname "$0")/.."
# The room and the applications: the same list as the release's (tools/make-release.sh).
OWN="spatiand spatishelf spatiquill spatireel spatiloupe spatipal spatikey spatiand-choose"
own=""; rest=""
for p in $OWN; do own="$own -p $p"; rest="$rest --exclude $p"; done
cargo build --release $own
# The rest: the host and its settings window, the OpenXR runtime, SpatiKey's browser helper.
cargo build --release --workspace $rest
programs=""
for p in $OWN; do programs="$programs target/release/$p"; done
sh tools/check-own-wayland.sh $programs
sh tools/check-own-tls.sh $programs target/release/spatikey-host target/release/spatiand-host third_party/ffmpeg/out/linux/lib/libav*.so
echo "built; the room and the applications carry their own Wayland, and share one BoringSSL"
