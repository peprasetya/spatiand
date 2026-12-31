#!/bin/bash
# SpatiMesh's Chromium: Chromium at the version pinned below, with Spatiand's patches (patches/,
# README.md there: base/ first, then the numbered ones, and sub/ in the dependencies that are
# repositories of their own), built for Linux (the Deck), with CHROMIUM_TARGET=android for Android
# on arm64 (the Beam Pro), or with CHROMIUM_TARGET=mac on a Mac itself, for macOS on Apple silicon
# (littleotter; the port is docs/spatimesh-mac-port.md). Every month the version moves to the newest
# stable Chromium, on all three: docs/spatimesh.md, "The monthly update".
#
#   [CHROMIUM_TARGET=android] third_party/chromium/build.sh <work folder> [fetch|patch|build|package|all]
#
# Run on a Linux machine with ~60 GB free for each tree (deepmagpie: /media/shared/Linux/App/
# spatimesh-chromium and its android/, a git worktree of the first: Android's libc changes go into the tree
# itself; the 157 trees, spatimesh-linux and spatimesh-android, were removed on 2026-12-10).
# Each step runs inside an Ubuntu 22.04 root, given as CHROMIUM_ROOT (default: SpatiWorld's), with
# the work folder at /cr; bubblewrap, no root needed.
# The result is <work>/package/spatiand-chromium.tar.gz: the browser and a launcher (run.sh)
# that opens it as a Wayland window of the room. For Android, the same browser built for Android's
# libc (android-libc/), <work>/package/spatimesh-android.tar.gz, for Spatiand's APK to carry.
#
# Never edit this file while a copy of it is running: bash reads a script as it goes.
set -e

# Every pinned version, in one place.
CHROMIUM_VERSION=160.0.8195.60   # stable on Android 2026-12-17 (Mac .45, Linux still 159 that day; the owner: "rebase it the new chromium too"); Termux's patches (android-libc/termux) made for 158 apply to 160 with 7001 moved
DEPOT_TOOLS_COMMIT=7083aadfb

work=$(cd "${1:?work folder}" && pwd); step=${2:-all}
# A build folder kept on another disk (deepmagpie's are on the RAID share, bound in place by
# /etc/fstab; the owner, 2026-12-16): with that disk away it is an empty folder here, and a build
# would start afresh into it on this one. Refused, where /etc/fstab names it and it is not mounted.
for out in "$work/chromium/src/out/deck" "$work/chromium/src/out/android"; do
    if awk -v d="$out" '$1 !~ /^#/ && $2 == d { found = 1 } END { exit !found }' /etc/fstab 2>/dev/null &&
        ! findmnt -n "$out" >/dev/null 2>&1; then
        echo "$out is kept on another disk (/etc/fstab) and is not mounted: not building" >&2
        exit 1
    fi
done
here=$(cd "$(dirname "$0")" && pwd)
root=${CHROMIUM_ROOT:-/media/shared/Linux/App/SpatiWorld/buildenv-jammy/root}
target=${CHROMIUM_TARGET:-linux}
case $target in linux|android|mac) ;; *) echo "unknown target: $target" >&2; exit 2 ;; esac

inside() { # command...: run in the 22.04 root, the work folder at /cr (CR); on a Mac, as it is
    if [ "$target" = mac ]; then
        env CR="$work" CHROMIUM_TARGET=mac CHROMIUM_VERSION="$CHROMIUM_VERSION" PATH="$work/depot_tools:$PATH" DEPOT_TOOLS_UPDATE=0 DEPOT_TOOLS_METRICS=0 \
            bash -c 'cd "$CR" && "$@"' inside "$@"
        return
    fi
    bwrap --unshare-user --uid 1000 --gid 1000 --bind "$root" / --dev /dev --tmpfs /dev/shm --proc /proc \
        --bind /tmp /tmp --bind "$work" /cr --ro-bind /etc/resolv.conf /etc/resolv.conf \
        --setenv CR /cr --setenv HOME /cr/home --setenv USER builder --setenv LOGNAME builder --setenv CHROMIUM_TARGET "$target" --setenv CHROMIUM_VERSION "$CHROMIUM_VERSION" \
        --setenv PATH /cr/depot_tools:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin \
        --setenv DEPOT_TOOLS_UPDATE 0 --setenv DEPOT_TOOLS_METRICS 0 --chdir /cr "$@"
}

fetch() {
    mkdir -p "$work/home" "$work/logs"
    [ -d "$work/depot_tools" ] || git clone -q https://chromium.googlesource.com/chromium/tools/depot_tools.git "$work/depot_tools"
    git -C "$work/depot_tools" checkout -q "$DEPOT_TOOLS_COMMIT"
    inside bash -s <<'EOF'
set -e
(cd $CR/depot_tools && ./ensure_bootstrap >/dev/null)   # gn and siso want it; DEPOT_TOOLS_UPDATE=0 skips it
VERSION=$CHROMIUM_VERSION
URL=https://chromium.googlesource.com/chromium/src.git
mkdir -p $CR/chromium/src && cd $CR/chromium/src
[ -d .git ] || git init -q
git remote get-url origin >/dev/null 2>&1 || git remote add origin $URL
git fetch --depth 2 origin "+refs/tags/$VERSION:refs/tags/$VERSION"
git checkout -q "tags/$VERSION"
# Android's SDK, NDK and the rest of its toolchain come with the target; a Linux build needs none.
ANDROID_VARS=; TARGET_OS=
if [ "$CHROMIUM_TARGET" = android ]; then
    ANDROID_VARS='"checkout_android_prebuilts_build_tools": True, '
    TARGET_OS='target_os = ["android"]'
fi
# A Mac's tree: synced on the Mac itself, for its own clang and tools (none of Linux's).
if [ "$CHROMIUM_TARGET" = mac ]; then TARGET_OS='target_os = ["mac"]'; fi
cat > ../.gclient <<G
solutions = [
  { "name": "src", "url": "$URL@$(git rev-parse HEAD)", "deps_file": "DEPS", "managed": False,
    "custom_deps": {
      "src/third_party/gperf": None, "src/third_party/lighttpd": None, "src/third_party/perl": None,
      "src/testing/libfuzzer/fuzzers/wasm_corpus": None,
      "src/third_party/cronet_android_mainline_clang/linux-amd64": None,
    },
    "custom_hooks": [
      { "name": "ciopfs_linux", "pattern": ".", "action": ["echo", "skipped"] },
      { "name": "win_toolchain", "pattern": ".", "action": ["echo", "skipped"] },
      { "name": "rc_win", "pattern": ".", "action": ["echo", "skipped"] },
      { "name": "rc_linux", "pattern": ".", "action": ["echo", "skipped"] },
    ],
    "custom_vars": { ${ANDROID_VARS}"checkout_telemetry_dependencies": False, "checkout_pgo_profiles": True },
  },
]
$TARGET_OS
G
git config user.email "spatiand@localhost"; git config user.name "Spatiand build"
# Three at a time: googlesource answers HTTP 429 to eight; tried again while it refuses.
for attempt in 1 2 3 4 5 6 7 8; do
    gclient sync -D --no-history --nohooks -j 3 && gclient runhooks && break
    [ $attempt = 8 ] && exit 1
    sleep 120
done
rm -rf third_party/angle/third_party/VK-GL-CTS/
EOF
}

patch_tree() {
    inside bash -s <<'EOF'
set -e
# Spatiand's patches, all of them its own to keep (patches/README.md): base/ first -- the privacy
# and ad-blocking changes taken over from Cromite at Chromium 153, with the files no Linux-UI build
# compiles left out -- then the numbered ones. Those of base/ that reach into a dependency which is
# a repository of its own (V8, Skia, DevTools, BoringSSL, Perfetto) are in sub/<name>/, applied and
# committed in the folder its PATH file names, so that gclient can still sync the tree for the
# next version.
cd $CR/chromium/src
for p in $CR/spatiand-patches/base/*.patch $CR/spatiand-patches/*.patch; do git am -q "$p"; done
for d in $CR/spatiand-patches/sub/*/; do
    [ -d "$d" ] || continue
    ( cd "$CR/chromium/src/$(cat "$d/PATH")"
      git config user.email "spatiand@localhost"; git config user.name "Spatiand build"
      for p in "$d"/*.patch; do git am -q "$p"; done )
done
# For Android's libc, what Termux changes and then ours (android-libc/README.md). With patch(1),
# fuzz and all, as Termux applies them: some reach into dependencies that are repositories of
# their own, where git am cannot follow.
if [ "$CHROMIUM_TARGET" = android ]; then
    for p in $CR/android-libc/termux/*.patch $CR/android-libc/0*.patch; do
        patch -p1 -F 3 --no-backup-if-mismatch -s < "$p"
    done
fi
# For a Mac, the port's own (mac/, docs/spatimesh-mac-port.md).
if [ "$CHROMIUM_TARGET" = mac ]; then
    for p in $CR/mac-patches/0*.patch; do git am -q "$p"; done
fi
EOF
}

build_android() {
    # Spatiand's FFmpeg for Android (third_party/ffmpeg, `build.sh android`: with MediaCodec in
    # it), where patch 0003 looks for it, as for Linux; the APK carries the same libraries.
    ffmpeg=${SPATIAND_FFMPEG:-$here/../ffmpeg/out/android}
    staged=$work/chromium/src/third_party/spatiand_ffmpeg
    rm -rf "$staged"; mkdir -p "$staged/lib"
    cp -a "$ffmpeg/include" "$staged/"
    cp -a "$ffmpeg"/lib/libav*.so* "$ffmpeg"/lib/libsw*.so* "$staged/lib/"
    # The one shared BoringSSL that libavformat asks for, itself and not the link to it.
    cp -L "$ffmpeg"/lib/libspatiand_boringssl_*.so "$staged/lib/"
    # Android's libc at API 24, which Termux's changes are written for, and what Chromium takes from
    # a Linux system that Android has not got: xkbcommon, the compositor's own (android/xkbcommon,
    # whose shared library the APK carries), and the rest from android-libc/deps.sh, below.
    # Everything else it builds itself (fontconfig, libwayland, libdrm).
    xkb=$here/../../android/xkbcommon
    "$xkb/build.sh"
    xkb=$xkb/out
    ndk=$work/chromium/src/third_party/android_toolchain/ndk/toolchains/llvm/prebuilt/linux-x86_64/sysroot
    sysroot=$work/sysroot-android
    rm -rf "$sysroot"; mkdir -p "$sysroot/usr/include" "$sysroot/usr/lib/pkgconfig"
    cp -a "$ndk/usr/include/." "$sysroot/usr/include/"
    cp -a "$ndk/usr/include/aarch64-linux-android/." "$sysroot/usr/include/"
    cp -a "$ndk/usr/lib/aarch64-linux-android/24/." "$sysroot/usr/lib/"
    for f in libc++_shared.so libc++_static.a libc++abi.a; do cp -a "$ndk/usr/lib/aarch64-linux-android/$f" "$sysroot/usr/lib/"; done
    cp -a "$xkb/include/xkbcommon" "$sysroot/usr/include/"
    cp -a "$xkb/libxkbcommon.so" "$sysroot/usr/lib/"
    printf 'prefix=/usr\nincludedir=${prefix}/include\nlibdir=${prefix}/lib\nName: xkbcommon\nDescription: XKB API common to servers and clients\nVersion: %s\nCflags: -I${includedir}\nLibs: -L${libdir} -lxkbcommon\n' "$(cat "$xkb/VERSION")" \
        > "$sysroot/usr/lib/pkgconfig/xkbcommon.pc"
    # The unwinder and atomics Android's compiler brings with it, which Chromium's clang does not: the
    # NDK's, the one Spatiand's Android builds use (android/ndk.sh).
    . "$here/../../android/ndk.sh"
    ndk_full=$SPATIAND_NDK
    cp -a "$ndk_full"/toolchains/llvm/prebuilt/linux-x86_64/lib/clang/*/lib/linux/aarch64/libunwind.a \
          "$ndk_full"/toolchains/llvm/prebuilt/linux-x86_64/lib/clang/*/lib/linux/aarch64/libatomic.a "$sysroot/usr/lib/"
    # NSS, NSPR, libdbus, libffi and SQLite, made for Android here (android-libc/deps.sh): certificates
    # and D-Bus as on the Deck, rather than Chromium without them, which upstream never builds for
    # Linux. libffi is Wayland's: a Linux build links the system's as ffi_pic, here libffi.so (which
    # the APK carries) under that name.
    "$here/android-libc/deps.sh" "$work/android-deps"
    adeps=$work/android-deps
    cp -a "$adeps/include/." "$sysroot/usr/include/"
    cp -a "$adeps"/lib/*.so "$adeps/lib/libdbus-1.a" "$adeps/lib/dbus-1.0" "$sysroot/usr/lib/"
    ln -sf libffi.so "$sysroot/usr/lib/libffi_pic.so"
    for pc in nss nspr dbus-1; do
        sed 's|^prefix=.*|prefix=/usr|' "$adeps/lib/pkgconfig/$pc.pc" > "$sysroot/usr/lib/pkgconfig/$pc.pc"
    done
    # Mesa's description, which the GPU process reads for where to preload its drivers from: Android
    # has no Mesa, and its own drivers are loaded by its own libEGL.
    printf 'dridriverdir=/vendor/lib64/egl\nName: dri\nDescription: none here\nVersion: 0\n' > "$sysroot/usr/lib/pkgconfig/dri.pc"
    # What a Linux program links that Android's libc already is (Termux's way).
    echo "INPUT(-llog)" > "$sysroot/usr/lib/librt.so"
    printf '!<arch>\n' > "$sysroot/usr/lib/libpthread.a"
    printf '!<arch>\n' > "$sysroot/usr/lib/libresolv.a"
    # The programs built and run here during the build, and V8's snapshot maker: this machine's,
    # by Chromium's clang against Chromium's Debian sysroot (Termux's host toolchain).
    mkdir -p "$work/custom-toolchain"
    cat > "$work/custom-toolchain/BUILD.gn" <<'GN'
import("//build/config/sysroot.gni")
import("//build/toolchain/gcc_toolchain.gni")

gcc_toolchain("host") {
  cc = "/cr/chromium/src/third_party/llvm-build/Release+Asserts/bin/clang"
  cxx = "/cr/chromium/src/third_party/llvm-build/Release+Asserts/bin/clang++"
  ld = cxx
  ar = "/cr/chromium/src/third_party/llvm-build/Release+Asserts/bin/llvm-ar"
  nm = "/cr/chromium/src/third_party/llvm-build/Release+Asserts/bin/llvm-nm"
  toolchain_args = {
    current_os = "linux"
    current_cpu = "x64"
    v8_current_cpu = "arm64"
    is_clang = true
    sysroot = "/cr/chromium/src/build/linux/debian_bullseye_amd64-sysroot"
  }
}
GN
    inside bash -s <<'EOF'
set -e
cd /cr/chromium/src
# Chromium's FFmpeg for the system's, as for Linux: Spatiand's.
grep -q spatiand_ffmpeg third_party/ffmpeg/BUILD.gn || python3 build/linux/unbundle/replace_gn_files.py --system-libraries ffmpeg
# The arguments of args.gn, its Linux ones changed in place for arm64 on Android's libc (GN refuses a
# value set twice): no sysroot of Debian's, no PGO (there is no profile for this), and no software
# AV1, as on the Deck -- nor any AV1 until Android's decoder is wired in.
ARGS=$(sed -e 's/^  target_cpu = "x64"/  target_cpu = "arm64"/' \
           -e 's/^  use_sysroot = true/  use_sysroot = false/' \
           -e 's/^  chrome_pgo_phase = 2 # enable pgo/  chrome_pgo_phase = 0/' \
           -e 's/^enable_dav1d_decoder=true/enable_dav1d_decoder=false/' \
           -e 's/^enable_av1_decoder=true/enable_av1_decoder=false/' \
           /cr/args.gn)
CLANG=/cr/chromium/src/third_party/llvm-build/Release+Asserts
# The Clang runtimes for Android ship apart since 160, fetched only for a target_os android checkout.
ls $CLANG/lib/clang/*/lib/linux/libclang_rt.builtins-aarch64-android.a >/dev/null 2>&1 ||
    python3 -c 'import sys; sys.path.insert(0, "tools/clang/scripts"); import update; update.DownloadAndUnpackClangAndroidRuntime(update.LLVM_BUILD_DIR)'
mkdir -p out/android
cat > out/android/args.gn <<GN
target_os = "linux"
$ARGS
# Android's libc (android-libc/), as Termux builds it.
spatiand_android_libc = true
target_sysroot = "/cr/sysroot-android"
host_toolchain = "/cr/custom-toolchain:host"
v8_snapshot_toolchain = "/cr/custom-toolchain:host"
custom_toolchain_clang_base_path = "$CLANG"
custom_toolchain_clang_version = "$(ls $CLANG/lib/clang | head -1)"
custom_target_rust_abi_target = "aarch64-linux-android"
clang_use_chrome_plugins = false
treat_warnings_as_errors = false
use_custom_libcxx = false
use_custom_libcxx_for_host = true
use_clang_modules = false
use_allocator_shim = false
use_partition_alloc_as_malloc = false
enable_backup_ref_ptr_support = false
enable_backup_ref_ptr_slow_checks = false
enable_dangling_raw_ptr_checks = false
enable_dangling_raw_ptr_feature_flag = false
backup_ref_ptr_extra_oob_checks = false
enable_pointer_compression_support = false
is_cfi = false
use_cfi_icall = false
use_thin_lto = false
exclude_unwind_tables = false
clang_warning_suppression_file = ""
# A Wayland window of the room and nothing else of a Linux desktop: no X11, GTK, Pango, GLib, CUPS,
# Kerberos, PulseAudio or udev here (as Chromium's own headless build leaves them out). D-Bus and NSS
# as on the Deck (deps.sh), and with D-Bus BlueZ's client, which Linux's startup calls (Android has no
# BlueZ for it to find). Fonts by Chromium's own fontconfig.
use_ozone = true
ozone_auto_platforms = false
ozone_platform = "wayland"
ozone_platform_wayland = true
ozone_platform_x11 = false
ozone_platform_headless = true
# Chromium's own minigbm: Ozone's Wayland is built with it, though nothing here may open a GPU
# device for it, and pictures go as shared memory.
use_system_minigbm = false
use_gtk = false
use_pangocairo = false
use_glib = false
use_gio = false
use_cups = false
use_kerberos = false
use_pulseaudio = false
use_alsa = false
rtc_use_pipewire = false
use_udev = false
use_vaapi = false
use_qt5 = false
use_qt6 = false
use_libpci = false
use_bundled_fontconfig = true
use_system_freetype = false
# Crash reports sent as on Android, by crashpad's own socket and BoringSSL: no libcurl here.
crashpad_http_transport_impl = "socket"
angle_enable_vulkan = true
angle_enable_swiftshader = true
angle_enable_vulkan_validation_layers = false
dawn_enable_vulkan_validation_layers = false
# ANGLE's Vulkan through Android's own loader, which reaches the GPU's driver (Adreno's on the Beam
# Pro), not a loader of Chromium's beside the program as on Linux (android-libc/0014).
angle_use_custom_libvulkan = false
# Dolby Digital and Dolby Digital Plus, decoded by Spatiand's FFmpeg, as on the Deck (which sets it
# below): left out here until 2026-11-10, so an AC-3 film played silent on the Beam Pro.
enable_platform_ac3_eac3_audio = true
GN
gn gen out/android
# The machine also serves spatiand-host: the lowest priority. Everything that fails, not only the first.
nice -n 19 ionice -c 3 python3 /cr/depot_tools/siso.py ninja -C out/android chrome --offline -k 0
echo "$CHROMIUM_VERSION" > out/android/RELEASE
EOF
}

build_mac() {
    # Spatiand's own FFmpeg for the Mac (third_party/ffmpeg, `build.sh mac`, as make-app.sh makes
    # it): the same as the Deck's and the Beam Pro's, staged where patch 0003 looks for it.
    ffmpeg=${SPATIAND_FFMPEG:-$here/../ffmpeg/out/mac}
    staged=$work/chromium/src/third_party/spatiand_ffmpeg
    rm -rf "$staged"; mkdir -p "$staged/lib"
    cp -a "$ffmpeg/include" "$staged/"
    cp -a "$ffmpeg"/lib/libav*.dylib "$ffmpeg"/lib/libsw*.dylib "$staged/lib/"
    cp -L "$ffmpeg"/lib/libspatiand_boringssl_*.dylib "$staged/lib/"
    inside bash -s <<'EOF'
set -e
cd $CR/chromium/src
# Programs built here and run during the build find Spatiand's FFmpeg in ffmpeg/ beside them
# (mac/0001), as on Linux.
mkdir -p out/mac
ln -sfn ../../third_party/spatiand_ffmpeg/lib out/mac/ffmpeg
grep -q spatiand_ffmpeg third_party/ffmpeg/BUILD.gn || python3 build/linux/unbundle/replace_gn_files.py --system-libraries ffmpeg
# The arguments of args.gn as the Linux build has them, for Apple silicon, changed in place (GN refuses a
# value set twice): Chromium's Mac profile for PGO, no symbols, the PDF viewer; no software AV1 (the
# owner's choice, as on the Deck: the M6 decodes AV1 itself); Dolby by Spatiand's FFmpeg. Warnings
# are not errors: Xcode's SDK is newer than this Chromium's. Linked by Apple's ld, not Chromium's
# lld: the macOS 27 SDK's library stubs list arm64e.x1, which this Chromium's lld cannot read --
# and without lld no ThinLTO, as on the Beam Pro.
ARGS=$(sed -e 's/^chrome_pgo_phase=0/chrome_pgo_phase=2/' \
           -e 's/^symbol_level=1/symbol_level=0/' \
           -e 's/^treat_warnings_as_errors=true/treat_warnings_as_errors=false/' \
           -e 's/^enable_dav1d_decoder=true/enable_dav1d_decoder=false/' \
           $CR/args.gn)
gn gen --args="target_os = \"mac\" $ARGS target_cpu = \"arm64\" enable_pdf = true enable_plugins = true enable_platform_ac3_eac3_audio = true use_lld = false use_thin_lto = false" out/mac
# A real python3 first: the tools the build runs by "env python3" (the linker's driver) otherwise
# get macOS's stub, which looks for one in Xcode, and Xcode has none.
export PATH="$CR/chromium/src/third_party/cpython3/host/bin:$PATH"
# -k 0: on with everything else past a failure, so that a port sees all of what fails at once.
# Ten jobs at most, of every kind (mac/ozbuild.sh says why: unlimited, siso's would-be remote steps
# filled the Mac's memory and macOS panicked, 2026-12-09).
SISO_LIMITS=local=10,remote=10,step=20 nice -n 10 python3 $CR/depot_tools/siso.py ninja -C out/mac -k 0 -local_jobs 10 chrome --offline
echo "$CHROMIUM_VERSION" > out/mac/RELEASE
EOF
}

build() {
    [ "$target" = android ] && { build_android; return; }
    [ "$target" = mac ] && { build_mac; return; }
    # Spatiand's own FFmpeg (third_party/ffmpeg, `build.sh linux`, one copy for every program of
    # Spatiand's): its headers and libraries where build/linux/unbundle/ffmpeg.gn (patch 0003) looks
    # for them. libsw* too: libavcodec needs libswresample to load.
    #
    # **Built here, in this same 22.04 root, on this tree's own BoringSSL** -- unless one is named
    # (SPATIAND_FFMPEG). Built on the host it needs the host's glibc (2.43 since 2026-11-13: acosf,
    # atan2f, log10f), and code_cache_generator, a program of Chromium's built and run inside the
    # root during the build, loads it and would not start. Its TLS is BoringSSL from this tree
    # (third_party/boringssl), read only; a build with the same stamp is not done again.
    if [ -z "${SPATIAND_FFMPEG:-}" ]; then
        repo=$(cd "$here/../.." && pwd)
        boringssl=$work/chromium/src/third_party/boringssl/src
        # Its source fetched here first: the root has no name lookup, and a build inside it
        # cannot reach ffmpeg.org (found 2026-11-27, the first time this ran without the source).
        "$repo/third_party/ffmpeg/build.sh" fetch
        # Nothing made in the root's own folders: /media is an empty tmpfs with the two put on it,
        # and the home is in /tmp, which is this machine's.
        # This machine's Rust, for Spatiand-sound inside FFmpeg: the root has none.
        rust=$(cd "$repo" && PATH="$PATH:$HOME/.cargo/bin" rustc --print sysroot)
        home=$(mktemp -d /tmp/spatiand-ffmpeg-XXXXXX)
        bwrap --unshare-user --uid 1000 --gid 1000 --bind "$root" / --dev /dev --tmpfs /dev/shm --proc /proc \
            --bind /tmp /tmp --tmpfs /media --bind "$repo" "$repo" --ro-bind "$boringssl" "$boringssl" \
            --ro-bind "$rust" /media/rust --setenv HOME "$home" --setenv USER builder --setenv LOGNAME builder \
            --setenv PATH /media/rust/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin \
            --setenv SPATIAND_BORINGSSL "$boringssl" \
            --chdir "$repo" third_party/ffmpeg/build.sh linux
        rm -rf "$home"
    fi
    ffmpeg=${SPATIAND_FFMPEG:-$here/../ffmpeg/out/linux}
    staged=$work/chromium/src/third_party/spatiand_ffmpeg
    rm -rf "$staged"; mkdir -p "$staged/lib"
    cp -a "$ffmpeg/include" "$staged/"
    cp -a "$ffmpeg"/lib/libav*.so* "$ffmpeg"/lib/libsw*.so* "$staged/lib/"
    # The one shared BoringSSL that libavformat asks for, itself and not the link to it.
    cp -L "$ffmpeg"/lib/libspatiand_boringssl_*.so "$staged/lib/"
    inside bash -s <<'EOF'
set -e
cd /cr/chromium/src
# Programs built here and run during the build (code_cache_generator) find Spatiand's FFmpeg in
# $ORIGIN/ffmpeg, one of the places patch 0003 has every program look.
mkdir -p out/deck
ln -sfn ../../third_party/spatiand_ffmpeg/lib out/deck/ffmpeg
# Chromium's own way to build on an FFmpeg of the system's: //third_party/ffmpeg becomes the shim.
grep -q spatiand_ffmpeg third_party/ffmpeg/BUILD.gn || python3 build/linux/unbundle/replace_gn_files.py --system-libraries ffmpeg
# args.gn's Linux arguments; this target's changes made in place (GN refuses a value set twice):
# no software AV1 (the owner's choice) -- AV1 is read and offered, and decoded only on the GPU by
# Spatiand's FFmpeg (patch 0006; the Deck's GPU decodes AV1).
ARGS=$(sed -e "s/^enable_dav1d_decoder=true/enable_dav1d_decoder=false/" /cr/args.gn)
# Dolby Digital and Dolby Digital Plus, decoded by Spatiand's FFmpeg.
ARGS="$ARGS
enable_platform_ac3_eac3_audio = true"
gn gen --args="target_os = \"linux\" $ARGS target_cpu = \"x64\" " out/deck
# The machine also serves spatiand-host: the lowest priority.
nice -n 19 ionice -c 3 python3 /cr/depot_tools/siso.py ninja -C out/deck chrome chrome_sandbox --offline
echo "$CHROMIUM_VERSION" > out/deck/RELEASE
EOF
}

package() {
    [ "$target" = android ] && { package_android; return; }
    O=$work/chromium/src/out/deck; P=$work/package/spatiand-chromium
    rm -rf "$P"; mkdir -p "$P"
    # What chrome/installer/linux/BUILD.gn packages, with every locale.
    # The program is named as what it is: SpatiKey names who is asking from what is running.
    cp -a "$O/chrome" "$P/spatimesh"
    for f in chrome_crashpad_handler libEGL.so libGLESv2.so libvulkan.so.1 libvk_swiftshader.so \
        vk_swiftshader_icd.json libqt5_shim.so libqt6_shim.so icudtl.dat snapshot_blob.bin v8_context_snapshot.bin \
        RELEASE xdg-mime xdg-settings; do
        [ -e "$O/$f" ] && cp -a "$O/$f" "$P/"
    done
    cp -a "$O"/*.pak "$P/"
    # hyphen-data: Chromium's hyphenation dictionaries, which the browser hands the page engine
    # from beside the program (patch 0058).
    for d in locales MEIPreload PrivacySandboxAttestationsPreloaded hyphen-data; do [ -d "$O/$d" ] && cp -a "$O/$d" "$P/"; done
    # A page's default faces (patch 0059), found through fonts/fonts.conf, which run.sh names.
    mkdir -p "$P/fonts" && cp -a "$here"/fonts/*.ttf "$here/fonts/OFL.txt" "$here/fonts/fonts.conf" "$P/fonts/"
    cp "$work/chromium/src/chrome/app/theme/chromium/product_logo_256.png" "$P/icon.png"
    cp "$here/run.sh" "$P/run.sh"
    tar -C "$work/package" -czf "$P.tar.gz" "$(basename "$P")"
    echo "packaged $(du -sh "$P" | cut -f1) in $P.tar.gz"
}

# SpatiMesh for Android: what android/build.sh puts in the APK. The program, stripped; the libraries
# it brings that the APK has not got (NSS and NSPR, android-libc/deps.sh, which load one another by
# name from the folder they are in; Chromium's minigbm); its resources. Not yet the GPU's libraries:
# Chromium's libEGL.so and libGLESv2.so would stand in for Android's own in the app's library
# folder, which every program Spatiand starts there searches first; it draws without the GPU.
package_android() {
    O=$work/chromium/src/out/android; P=$work/package/spatimesh-android
    rm -rf "$P"; mkdir -p "$P"
    . "$here/../../android/ndk.sh"
    "$SPATIAND_NDK"/toolchains/llvm/prebuilt/linux-x86_64/bin/llvm-strip \
        --strip-unneeded -o "$P/spatimesh" "$O/chrome"
    cp -a "$O/libminigbm.so" "$P/"
    # Its crash handler, under a name the APK's library folder takes (android-libc/0018).
    "$SPATIAND_NDK"/toolchains/llvm/prebuilt/linux-x86_64/bin/llvm-strip \
        --strip-unneeded -o "$P/libspatimesh_crashpad.so" "$O/chrome_crashpad_handler"
    # Neither libssl3 nor libfreebl3: nothing loads them (android/build.sh).
    for lib in nspr4 plc4 plds4 nss3 nssutil3 smime3 softokn3 freeblpriv3 nssckbi ffi sqlite3; do
        cp -a "$work/android-deps/lib/lib$lib.so" "$P/"
    done
    cp -a "$here/../../android/xkbcommon/out/libxkbcommon.so" "$P/"
    cp -a "$O"/*.pak "$O/icudtl.dat" "$O/snapshot_blob.bin" "$O/RELEASE" "$P/"
    mkdir -p "$P/locales" && cp -a "$O"/locales/*.pak "$P/locales/"
    # Chromium's hyphenation dictionaries (patch 0058), found in SPATIMESH_ASSETS as on Linux beside
    # the program; and a page's default faces (patch 0059), which android-fonts.conf names first.
    mkdir -p "$P/hyphen-data" && cp -a "$O"/hyphen-data/*.hyb "$P/hyphen-data/"
    mkdir -p "$P/fonts" && cp -a "$here"/fonts/*.ttf "$here/fonts/OFL.txt" "$P/fonts/"
    tar -C "$work/package" -czf "$P.tar.gz" "$(basename "$P")"
    echo "packaged $(du -sh "$P" | cut -f1) in $P.tar.gz"
}

rm -rf "$work/spatiand-patches"; mkdir -p "$work/spatiand-patches"
cp -a "$here"/patches/. "$work/spatiand-patches/"
[ -f "$here/args.gn" ] && cp "$here/args.gn" "$work/args.gn"
rm -rf "$work/android-libc"; cp -a "$here/android-libc" "$work/android-libc"
cp "$here/mac/first-dashes.pl" "$work/first-dashes.pl"
rm -rf "$work/mac-patches"; mkdir -p "$work/mac-patches"; cp "$here"/mac/0*.patch "$work/mac-patches/"
case $step in
    fetch) fetch ;;
    patch) patch_tree ;;
    build) build ;;
    package) package ;;
    all) fetch; patch_tree; build; package ;;
    *) echo "unknown step: $step" >&2; exit 2 ;;
esac
