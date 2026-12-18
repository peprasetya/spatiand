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
# Spatiand's FFmpeg (third_party/ffmpeg, `build.sh mac`), staged where patch 0003 looks for it, as
# build.sh's build_mac does: the same build Spatiand.app carries in Contents/Frameworks for its own
# applications (mac/make-app.sh), so SpatiMesh and SpatiReel run the same FFmpeg. Its https is the
# BoringSSL of this tree (third_party/ffmpeg/versions.sh names the tree), so it is built again each
# month after the tree moves; staged again whenever its stamp (.version) is another.
F=${SPATIAND_FFMPEG:-$HOME/Developer/Spatiand/third_party/ffmpeg/out/mac}; S=third_party/spatiand_ffmpeg
if [ -f "$F/.version" ] && { [ ! -f "$S/.version" ] || ! cmp -s "$F/.version" "$S/.version"; }; then
    rm -rf "$S"; mkdir -p "$S/lib"
    cp -a "$F/include" "$S/"
    cp -a "$F"/lib/libav*.dylib "$F"/lib/libsw*.dylib "$S/lib/"
    cp "$F/.version" "$S/.version"
    echo "staged FFmpeg: $(cat $S/.version)"
fi
grep -q "boringssl $(git -C third_party/boringssl/src rev-parse HEAD)" "$S/.version" ||
    echo "warning: the staged FFmpeg's BoringSSL is not this tree's: $(cat $S/.version)"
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
# Spatiand's FFmpeg, in the framework's Libraries, where its rpath looks (mac/0001); its https
# is BoringSSL's, inside its own libraries (third_party/ffmpeg). The bundle step makes that folder
# again on every build.
L="out/mac-ozone/SpatiMesh.app/Contents/Frameworks/SpatiMesh Framework.framework/Versions/Current/Libraries"
if [ -d "$L" ]; then
  cp -a third_party/spatiand_ffmpeg/lib/*.dylib "$L/"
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
