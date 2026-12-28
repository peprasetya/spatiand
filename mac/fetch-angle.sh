#!/bin/sh
# ANGLE -- OpenGL ES on Metal -- for a room run from this checkout, and for an app made without
# SpatiMesh. macOS has no OpenGL ES of its own; ANGLE is Google's (BSD licence).
#
# **The app does not take its ANGLE from here.** It carries one, SpatiMesh's: the two libraries
# SpatiMesh's build makes, which the room loads too (mac/make-app.sh, third_party/chromium/mac/
# ozbuild.sh). What is made here is `vendor/angle` (not in the repository), where the snapshot room,
# the debug app and the tests find it (crates/spatiand-mac/src/mac/egl.rs, crates/spatiand-app):
#
# - SpatiMesh built on this Mac: LINKS to its build's two files, so that they are never another
#   version than the app's. Until 2026-12-29 they were copied once and never again: the app's room
#   drew on Chromium 157's ANGLE while SpatiMesh moved to 159 and 160.
# - SpatiMesh never built here: **the fallback**, copied from an installed Electron application
#   (each carries a build of ANGLE as two libraries), a universal one if there is one. Nobody chose
#   its version, and it may bring Chromium's allocator shim (docs/mac.md).
#
# Run by build.sh and make-app.sh each time; it returns at once when there is nothing to do.
set -e
out="$(cd "$(dirname "$0")" && pwd)/vendor/angle"
tree="${SPATIMESH_MAC:-$HOME/Developer/spatimesh-mac-chromium}/chromium/src/out/mac-ozone"
mesh="$tree/SpatiMesh.app/Contents/Frameworks/SpatiMesh Framework.framework/Versions/Current/Libraries"
if [ -f "$mesh/libEGL.dylib" ] && [ -f "$mesh/libGLESv2.dylib" ]; then
    mkdir -p "$out"
    for lib in libEGL libGLESv2; do ln -sfn "$mesh/$lib.dylib" "$out/$lib.dylib"; done
    echo "ANGLE: vendor/angle is SpatiMesh's build's"
    exit 0
fi
if [ -f "$out/libEGL.dylib" ] && [ -f "$out/libGLESv2.dylib" ]; then exit 0; fi
best=""
for app in "/Applications/Visual Studio Code.app" /Applications/*.app "$HOME"/Applications/*.app; do
    lib="$app/Contents/Frameworks/Electron Framework.framework/Versions/A/Libraries"
    [ -f "$lib/libEGL.dylib" ] && [ -f "$lib/libGLESv2.dylib" ] || continue
    archs="$(lipo -archs "$lib/libGLESv2.dylib")"
    case "$archs" in
        *x86_64*arm64*|*arm64*x86_64*) best="$lib"; break ;;
        *"$(uname -m)"*) [ -n "$best" ] || best="$lib" ;;
    esac
done
[ -n "$best" ] || { echo "no ANGLE: SpatiMesh is not built on this Mac (third_party/chromium/mac/ozbuild.sh) and there is no Electron application to copy it from" >&2; exit 1; }
mkdir -p "$out"
rm -f "$out/libEGL.dylib" "$out/libGLESv2.dylib"
cp "$best/libEGL.dylib" "$best/libGLESv2.dylib" "$out/"
# Found beside each other wherever the app puts them.
install_name_tool -id @rpath/libEGL.dylib "$out/libEGL.dylib" 2>/dev/null || true
install_name_tool -id @rpath/libGLESv2.dylib "$out/libGLESv2.dylib" 2>/dev/null || true
codesign --force -s - "$out/libEGL.dylib" "$out/libGLESv2.dylib" 2>/dev/null || true
echo "ANGLE ($(lipo -archs "$out/libGLESv2.dylib")) copied from $best: SpatiMesh is not built on this Mac"
