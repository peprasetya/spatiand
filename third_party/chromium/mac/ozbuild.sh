#!/bin/bash
# The Mac's Linux-UI SpatiMesh build, on littleotter (docs/spatimesh-mac-port.md): copied to the work
# folder there (W, ~/Developer/spatimesh-mac-chromium for Chromium 159) and run through its idle-run.sh,
# which stops it while the Mac is in use or its memory runs low:
#   cd ~/Developer/spatimesh-mac-chromium && IDLE_BUSY=0 IDLE_FIRST=0 nohup ./idle-run.sh build-ozoneN ./ozbuild.sh &
# (IDLE_BUSY=0 IDLE_FIRST=0 when the owner allows building while he uses the Mac; the memory and disk
# guards stay). It goes on from what was built before, so a pass stopped by a shutdown is simply run again.
W=${SPATIMESH_MAC:-$HOME/Developer/spatimesh-mac-chromium}
cd "$W/chromium/src" || exit 1
export PATH="$W/depot_tools:$PWD/third_party/cpython3/host/bin:$PATH" DEPOT_TOOLS_UPDATE=0 DEPOT_TOOLS_METRICS=0
echo "start $(date)"
# **ONE FFmpeg on this Mac, as on the Deck and the Beam Pro** (the owner, 2026-12-28: "I already asked
# multiple times to make one FFmpeg"): SpatiMesh links the libraries Spatiand.app carries in its
# Contents/Frameworks for its own applications (mac/make-app.sh), and carries none of its own. Three
# things make that so, and each was once missing here:
# - Chromium's own FFmpeg is exchanged for Spatiand's in the tree (below: replace_gn_files.py, as
#   build.sh does for Linux and the Beam Pro). That is a change to the tree and not a patch: moving
#   the tree to a new Chromium undoes it (third_party/ffmpeg is fetched anew). It was made by hand
#   on 2026-12-09 and lost at the move to 160 on 12-17; until 12-28 SpatiMesh here ran Chromium's
#   FFmpeg, built into its framework, with Spatiand's lying unused beside it.
# - The framework looks for the libraries in Spatiand.app's Contents/Frameworks (the port's change
#   to build/linux/unbundle/ffmpeg.gn: seven folders up from the framework's binary).
# - No copy goes into the framework's Libraries: links only, for a SpatiMesh.app run from this
#   folder on its own (the rigs), which mac/make-app.sh takes out of the one it carries.
# What is staged here is what it is compiled and linked against (third_party/ffmpeg, `build.sh mac`,
# the same build as the app's); staged again whenever its stamp (.version) is another. Its https is
# Spatiand's one shared BoringSSL (third_party/boringssl), a library beside FFmpeg's, every name in it with
# a prefix: it does not meet the BoringSSL built into SpatiMesh, and need not be this tree's.
F=${SPATIAND_FFMPEG:-$HOME/Developer/Spatiand/third_party/ffmpeg/out/mac}; S=third_party/spatiand_ffmpeg
if [ -f "$F/.version" ] && { [ ! -f "$S/.version" ] || ! cmp -s "$F/.version" "$S/.version"; }; then
    rm -rf "$S"; mkdir -p "$S/lib"
    cp -a "$F/include" "$S/"
    cp -a "$F"/lib/libav*.dylib "$F"/lib/libsw*.dylib "$S/lib/"
    cp -L "$F"/lib/libspatiand_boringssl_*.dylib "$S/lib/"   # which libavformat asks for: the file, not the link
    cp "$F/.version" "$S/.version"
    echo "staged FFmpeg: $(cat $S/.version)"
fi
[ -f "$S/.version" ] || { echo "no FFmpeg staged at $S, and none built at $F (third_party/ffmpeg/build.sh mac)"; exit 1; }
# Chromium's FFmpeg for Spatiand's. Made again when the file is Chromium's own once more, and copied
# again when the port has changed the one it is exchanged for.
if ! grep -q spatiand_ffmpeg third_party/ffmpeg/BUILD.gn; then
    python3 build/linux/unbundle/replace_gn_files.py --system-libraries ffmpeg || exit 1
    echo "Chromium's FFmpeg exchanged for Spatiand's (third_party/ffmpeg/BUILD.gn)"
elif ! cmp -s build/linux/unbundle/ffmpeg.gn third_party/ffmpeg/BUILD.gn; then
    cp build/linux/unbundle/ffmpeg.gn third_party/ffmpeg/BUILD.gn
    echo "third_party/ffmpeg/BUILD.gn brought to build/linux/unbundle/ffmpeg.gn"
fi
# **ONE ANGLE as well** (the owner, 2026-12-29: "one source for all, fix one for all"): the room draws
# with OpenGL ES through ANGLE, and so does SpatiMesh. use_static_angle = false makes it two libraries,
# which the bundle step puts in the framework's Libraries: mac/make-app.sh moves them from there into
# Spatiand.app's Contents/Frameworks, where the room and SpatiMesh both load them (the port's change to
# ui/gl/init/gl_initializer_mac.cc). Asked before the build, not after it: an hour is lost otherwise.
grep -q '^use_static_angle = false' out/mac-ozone/args.gn 2>/dev/null ||
    { echo "out/mac-ozone/args.gn does not say use_static_angle = false: bring it to third_party/chromium/mac/args-mac-ozone.gn"; exit 1; }
# The port's change to ANGLE's source (wip/angle.patch: where it finds SwiftShader, which stays in
# SpatiMesh's framework). third_party/angle is a repository of its own, which the port's commits do not
# reach, so the change lies uncommitted in it and is undone when the tree moves to a newer Chromium, as
# the exchange of FFmpeg is: made here whenever it is not there. A patch that no longer applies stops
# the build: make the change by hand, then save-wip.sh.
if ! grep -q ANGLE_VULKAN_DIR third_party/angle/src/common/vulkan/vulkan_icd.cpp; then
    A=${SPATIAND_ANGLE_PATCH:-$HOME/Developer/Spatiand/third_party/chromium/mac/wip/angle.patch}
    git -C third_party/angle apply "$A" || { echo "the port's change to ANGLE is not in the tree and could not be made from $A"; exit 1; }
    echo "the port's change made to ANGLE ($A)"
fi
# Programs built here and run during the build find it beside them (mac/0001).
mkdir -p out/mac-ozone
ln -sfn ../../third_party/spatiand_ffmpeg/lib out/mac-ozone/ffmpeg
# The keyboard's xkbcommon: the room's own (mac/xkbcommon/build.sh), linked into SpatiMesh as the
# Beam Pro links the compositor's (its headers are kept in the tree: mac/wip).
X=third_party/spatiand_xkbcommon/lib
mkdir -p "$X"
# Copied again when the room's is newer (a new release: third_party/xkbcommon/source.sh), which
# relinks SpatiMesh with it, and with it the release's headers (save-wip.sh then carries them
# into mac/wip), which recompiles what includes them.
xkb_built=$HOME/Developer/Spatiand/mac/xkbcommon/out
if [ ! "$X/libxkbcommon.a" -nt "$xkb_built/libxkbcommon.a" ]; then
    lipo -thin arm64 "$xkb_built/libxkbcommon.a" -output "$X/libxkbcommon.a"
    cp "$xkb_built"/include/xkbcommon/*.h third_party/spatiand_xkbcommon/include/xkbcommon/
fi
# Ten jobs at most (JOBS), of every kind: with --offline siso runs its would-be remote steps on the
# machine under its remote limit, which is in the hundreds. Without a limit the first 159 build ran
# 161 python actions at once, filled the 32 GB, and macOS ended in a watchdog panic (2026-12-09).
# -remote_jobs is refused without a remote service ("no reapi address"): SISO_LIMITS sets it.
SISO_LIMITS=local=${JOBS:-10},remote=${JOBS:-10},step=$((${JOBS:-10}*2)) nice -n 10 python3 ../../depot_tools/siso.py ninja -C out/mac-ozone -k 0 -local_jobs ${JOBS:-10} chrome --offline
rc=$?
# For a SpatiMesh.app run from this folder on its own: links to the staged FFmpeg in the framework's
# Libraries, the second place it looks. Links, never copies: the app carries one FFmpeg, and
# mac/make-app.sh takes these out of the SpatiMesh it carries. The bundle step makes that folder
# again on every build.
V="out/mac-ozone/SpatiMesh.app/Contents/Frameworks/SpatiMesh Framework.framework/Versions/Current"
L="$V/Libraries"
if [ -d "$L" ]; then
  rm -f "$L"/libav*.dylib "$L"/libsw*.dylib "$L"/libspatiand_boringssl_*.dylib
  for lib in third_party/spatiand_ffmpeg/lib/lib*.[0-9]*.dylib third_party/spatiand_ffmpeg/lib/libspatiand_boringssl_*.dylib; do
    case "$lib" in *.*.*.*.dylib) continue ;; esac   # libavcodec.63.dylib, the name that is asked for
    ln -sfn "$PWD/$lib" "$L/$(basename "$lib")"
  done
fi
# A SpatiMesh with an FFmpeg of its own built in is a failed build, however well it compiled.
if [ $rc = 0 ] && [ -f "$V/SpatiMesh Framework" ]; then
  otool -L "$V/SpatiMesh Framework" | grep -q '@rpath/libavcodec\.' ||
    { echo "FAILED: SpatiMesh's framework does not load FFmpeg from a library: Chromium's own is built into it"; rc=1; }
  otool -l "$V/SpatiMesh Framework" | grep -q 'path @loader_path/../../../../../../../Frameworks ' ||
    { echo "FAILED: SpatiMesh's framework does not look for FFmpeg in Spatiand.app's Contents/Frameworks"; rc=1; }
fi
# And of ANGLE: two libraries beside the framework, of this tree's revision, none built into it, and
# without Chromium's allocator shim (build_overrides/angle.gni, the port's), which would take over the
# malloc of the room that loads them (docs/mac.md).
if [ $rc = 0 ] && [ -f "$V/SpatiMesh Framework" ]; then
  want=$(git -C third_party/angle rev-parse HEAD | cut -c1-12)
  strings -a "$V/SpatiMesh Framework" | grep -q 'ANGLE .*git hash' &&
    { echo "FAILED: SpatiMesh's framework has ANGLE built into it"; rc=1; }
  for lib in libEGL libGLESv2; do
    [ -f "$L/$lib.dylib" ] || { echo "FAILED: no $lib.dylib in SpatiMesh's Libraries"; rc=1; continue; }
    nm -u "$L/$lib.dylib" | grep -q _malloc_zone_register &&
      { echo "FAILED: $lib.dylib carries Chromium's allocator shim"; rc=1; }
  done
  strings -a "$L/libGLESv2.dylib" | grep -q "git hash: $want" ||
    { echo "FAILED: libGLESv2.dylib is not of this tree's ANGLE, $want"; rc=1; }
  for f in "$L/libGLESv2.dylib" "$V/SpatiMesh Framework"; do
    strings -a "$f" | grep -q ANGLE_VULKAN_DIR ||
      { echo "FAILED: $(basename "$f") has not the way to SwiftShader that the port gives ANGLE (ANGLE_VULKAN_DIR)"; rc=1; }
  done
  [ $rc = 0 ] && echo "ANGLE $want: two libraries, loaded by SpatiMesh and by the room"
fi
# Chromium's hyphenation dictionaries (patch 0058) and a page's default faces with their licence
# (patch 0059), in the framework's Resources, where the browser (base::DIR_ASSETS) and each renderer
# (renderer_main_platform_delegate_mac.mm, the port's) find them: the same files as the Deck's
# package and the Beam Pro's APK carry. Put there again after every bundle step, as the FFmpeg is.
R="out/mac-ozone/SpatiMesh.app/Contents/Frameworks/SpatiMesh Framework.framework/Versions/Current/Resources"
if [ -d "$R" ]; then
  mkdir -p "$R/hyphen-data" "$R/fonts"
  cp third_party/hyphenation-patterns/hyb/*.hyb "$R/hyphen-data/"
  cp "$HOME"/Developer/Spatiand/third_party/chromium/fonts/*.ttf "$HOME"/Developer/Spatiand/third_party/chromium/fonts/OFL.txt "$R/fonts/"
fi
echo "end rc=$rc $(date)"
exit $rc
