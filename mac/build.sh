#!/bin/sh
# Build the Rust half, then the app. Run from anywhere. The first time, this also fetches what the
# compositor needs that macOS has not got: libxkbcommon (built here) and ANGLE (SpatiMesh's build's,
# or an installed Electron application's; see fetch-angle.sh).
set -e
cd "$(dirname "$0")"
# Built once (and again for a new release, third_party/xkbcommon/source.sh): it returns at once.
xkbcommon/build.sh
./fetch-angle.sh
(cd ../crates/spatiand-mac && MACOSX_DEPLOYMENT_TARGET=14.0 cargo build)
# The library is a file SwiftPM does not watch: without this it links the old one.
rm -f .build/debug/Spatiand
swift build
