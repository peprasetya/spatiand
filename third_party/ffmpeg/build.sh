#!/bin/sh
# FFmpeg as Spatiand ships it: one version on every platform (versions.sh), built here from
# FFmpeg's own release, with each platform's hardware decoder. **No software AV1 for video;
# stills by dav1d.** A film in AV1 is played where the hardware decodes it -- FFmpeg's own AV1
# decoder ("av1") hands it to the hardware -- and not on the processor where it does not (the
# owner's choice, 2026-10-22). An AV1 still picture (AVIF) is decoded by dav1d, inside libavcodec
# (the owner, 2026-12-03). **With dav1d in it, FFmpeg's avcodec_find_decoder gives libdav1d for
# AV1 before its own decoder**: whatever plays video names "av1" (spatiand-media's
# player::film_decoder, spatiand-video's decode::decoder_of, SpatiMesh's SpatiandVideoDecoder),
# and only what makes a picture takes what avcodec_find_decoder gives.
#
#   third_party/ffmpeg/build.sh mac|android|linux      (linux: the Deck, and CI)
#
# **LGPL only** (version 3, for BoringSSL's Apache licence): no --enable-gpl, no --enable-nonfree,
# none of the libraries that would make it GPL (x264, x265). It is linked dynamically, so Spatiand's own code stays MIT; the libraries go
# beside the programs, with the notice (third_party/NOTICES.md says where the source is).
#
# **https by BoringSSL** (the owner, 2026-11-26: "what if ffmpeg use boringssl?"), from the source of
# SpatiMesh's Chromium (versions.sh): the one shared file that every Rust program of Spatiand's loads
# too (the owner, 2026-12-29: "one source for all, fix one for all"), which ../boringssl/build.sh
# makes and this has it make first. libavformat alone asks for it (patches/ffmpeg/0004), by a name with
# its commit in it, and every C name in it has a prefix: it meets no other TLS library in a process --
# the BoringSSL inside SpatiMesh, the Deck's OpenSSL. Until that day it was built into libavformat.
#
# **bzip2** (Matroska tracks packed with it) inside libavformat, and inside libavcodec **JPEG XL**
# pictures by **libjxl's decoder** (with Highway and Brotli, which it is made of) and AV1 stills
# by **dav1d**, each built here from its own release (versions.sh), static, its names hidden:
# nothing new beside FFmpeg, on every platform alike. No JPEG XL encoder: Spatiand
# writes none. The build needs CMake (BoringSSL, libjxl), ninja and python3 3.10 or later (Meson,
# fetched here, for dav1d), and on x86 nasm (FFmpeg's and dav1d's assembly).
#
# Lands in third_party/ffmpeg/out/<platform>: include/ and lib/pkgconfig/ for the bindings,
# lib/ for the app, share/<library>/LICENSE for the licences, and boringssl/, the BoringSSL it was built
# with, whole (its file is in lib/ too, by a link): what a Rust program built with this FFmpeg is built
# with (../boringssl/rust/bssl-sys/build.rs). SPATIAND_FFMPEG_WORK names a folder for src/, build/ and
# out/ in place of this one: a build beside the one in use, or a work tree's into the checkout that has
# them. FFmpeg's source is kept in src/, so a rebuild does not fetch it again; our own changes go in patches/ffmpeg as numbered files and are
# applied in order -- a new version is a changed number in versions.sh and those re-applied.
#
# **A patch added, changed or taken away is a rebuild**, on every machine, by itself, wherever this
# script is run: the stamp of what was built (out/<platform>/.version) names the patches by a
# checksum of them all, and a source here with other patches is brought to these (`brought`). Until
# 2026-12-28 it did neither: a new patch would have reached no machine that had the source. What a
# program is linked to is held to it as well: crates/spatiand-ffmpeg's build script refuses an
# FFmpeg of ours whose stamp does not name this tree's patches (`build.sh patches` tells it which).
set -eu
here=$(cd "$(dirname "$0")" && pwd)
. "$here/versions.sh"
work=${SPATIAND_FFMPEG_WORK:-$here}
src=$work/src
patches=$here/patches/ffmpeg
patched=$(cat "$patches"/*.patch | cksum | cut -d' ' -f1)
if [ "${1:-}" = patches ]; then
    echo "$patched"
    exit 0
fi
# Brings a source to the patches of today: the ones it has are kept in it, in .spatiand-patches. If
# those are today's first, the others are applied to it. If they are not, or it has no such folder
# -- unpacked before 2026-12-28, or stopped half way through this --, it cannot be, and is unpacked
# again. (Asked in an `if` or before `||`, where `set -e` does not hold: hence each `|| return 1`.)
brought() { # source folder
    had=$1/.spatiand-patches
    [ -d "$had" ] || return 1
    for p in "$had"/*.patch; do
        [ ! -f "$p" ] || cmp -s "$p" "$patches/${p##*/}" || return 1
    done
    missing=
    for p in "$patches"/*.patch; do
        if [ ! -f "$had/${p##*/}" ]; then missing=yes; elif [ -n "$missing" ]; then return 1; fi
    done
    [ -n "$missing" ] || return 0
    mv "$had" "$had.part" || return 1
    for p in "$patches"/*.patch; do
        [ ! -f "$had.part/${p##*/}" ] || continue
        (cd "$1" && patch -p1 -f < "$p") && cp "$p" "$had.part/" || return 1
    done
    mv "$had.part" "$had" || return 1
}
fetch() { # name url
    if [ -d "$src/$1" ] && brought "$src/$1"; then return; fi
    # Unpacked and patched aside, and moved into place whole: a download cut short (ffmpeg.org
    # stalls at times; a stall of a minute ends it) leaves nothing a later run takes for the source.
    part=$(mktemp -d "$src/.fetch.XXXXXX")
    curl -fsSL --speed-limit 1024 --speed-time 60 "$2" | tar -xJ -C "$part"
    mkdir "$part/$1/.spatiand-patches"
    brought "$part/$1" || { echo "$1: the patches in $patches do not apply to it" >&2; rm -rf "$part"; exit 1; }
    rm -rf "${src:?}/$1"
    mv "$part/$1" "$src/$1"
    rm -rf "$part"
}
# A release's archive, checked against versions.sh's checksum and unpacked into a folder of $part.
checked() { # name, url, checksum, folder
    curl -fsSL --speed-limit 1024 --speed-time 60 -o "$part/$1.tar" "$2"
    # sha256sum where there is one (the Deck's build container has no shasum on its path), shasum on the Mac.
    if command -v sha256sum >/dev/null 2>&1; then sum=$(sha256sum "$part/$1.tar"); else sum=$(shasum -a 256 "$part/$1.tar"); fi
    [ "${sum%% *}" = "$3" ] || { echo "$1: checksum mismatch" >&2; rm -rf "$part"; exit 1; }
    mkdir -p "$4"
    tar -xf "$part/$1.tar" -C "$4"
}
# One that unpacks into a folder of its own name: dav1d's source, and Meson.
fetch_whole() { # folder, url, checksum
    [ -d "$src/$1" ] && return
    part=$(mktemp -d "$src/.fetch.XXXXXX")
    checked "${1%%-*}" "$2" "$3" "$part"
    [ -d "$src/$1" ] || mv "$part/$1" "$src/$1"
    rm -rf "$part"
}
fetch_dav1d() {
    fetch_whole "dav1d-$DAV1D_VERSION" "$DAV1D_URL" "$DAV1D_SHA"
    [ -n "${MESON:-}" ] || fetch_whole "meson-$MESON_VERSION" "$MESON_URL" "$MESON_SHA"
}
# bzip2's source.
fetch_bzip2() {
    [ -d "$src/bzip2-$BZIP2_VERSION" ] && return
    part=$(mktemp -d "$src/.fetch.XXXXXX")
    checked bzip2 "$BZIP2_URL" "$BZIP2_SHA" "$part"
    [ -d "$src/bzip2-$BZIP2_VERSION" ] || mv "$part/bzip2-$BZIP2_VERSION" "$src/bzip2-$BZIP2_VERSION"
    rm -rf "$part"
}
# libjxl's source, with Highway's, Brotli's and skcms's where its own build looks for them
# (third_party/, as its deps.sh puts them), each from its own release; in a folder named for all
# of their versions, so that another of any is fetched again.
jxl_src=$src/libjxl-$JXL_VERSION-highway-$HIGHWAY_VERSION-brotli-$BROTLI_VERSION
fetch_jxl() {
    [ -d "$jxl_src" ] && return
    part=$(mktemp -d "$src/.fetch.XXXXXX")
    checked libjxl "$JXL_URL" "$JXL_SHA" "$part"
    third=$part/libjxl-$JXL_VERSION/third_party
    checked highway "$HIGHWAY_URL" "$HIGHWAY_SHA" "$part/highway"
    checked brotli "$BROTLI_URL" "$BROTLI_SHA" "$part/brotli"
    checked skcms "$SKCMS_URL" "$SKCMS_SHA" "$part/skcms"
    rmdir "$third/highway" "$third/brotli" "$third/skcms"
    mv "$part/highway/highway-$HIGHWAY_VERSION" "$third/highway"
    mv "$part/brotli/brotli-$BROTLI_VERSION" "$third/brotli"
    mv "$part/skcms/skcms-$SKCMS_REVISION" "$third/skcms"
    [ -d "$jxl_src" ] || mv "$part/libjxl-$JXL_VERSION" "$jxl_src"
    rm -rf "$part"
}
# Spatiand-sound's source, with that of every crate it is made of beside it (vendor/, by cargo from
# its Cargo.lock), so that it is built with no network. cargo looks for rustc on the PATH: where cargo
# is not on it (the Deck's build container), its folder is put there for it.
sound_src=$src/spatiand-sound-$SOUND_REVISION
cargo=${CARGO:-$(command -v cargo || echo "$HOME/.cargo/bin/cargo")}
cargo_path=$(dirname "$(command -v "$cargo" || echo "$cargo")"):$PATH
fetch_sound() {
    [ -d "$sound_src" ] && return
    command -v "$cargo" >/dev/null || { echo "Spatiand-sound is built with Rust's cargo: none on the PATH, nor in ~/.cargo/bin (or CARGO=<one>)" >&2; exit 1; }
    part=$(mktemp -d "$src/.fetch.XXXXXX")
    checked sound "$SOUND_URL" "$SOUND_SHA" "$part"
    (cd "$part/spatiand-sound-$SOUND_REVISION" && mkdir .cargo &&
        PATH=$cargo_path "$cargo" vendor --locked --versioned-dirs vendor > .cargo/config.toml) || { rm -rf "$part"; exit 1; }
    [ -d "$sound_src" ] || mv "$part/spatiand-sound-$SOUND_REVISION" "$sound_src"
    rm -rf "$part"
}
# `build.sh fetch`: the source alone, for a build that cannot reach the network itself --
# third_party/chromium/build.sh builds this inside a root with no name lookup, so it fetches first,
# on the machine.
if [ "${1:-}" = fetch ]; then
    mkdir -p "$src"
    fetch "ffmpeg-$FFMPEG_VERSION" "https://ffmpeg.org/releases/ffmpeg-$FFMPEG_VERSION.tar.xz"
    fetch_bzip2
    fetch_jxl
    fetch_dav1d
    fetch_sound
    exit 0
fi
platform=${1:?mac, android, linux, fetch or patches}
out=$work/out/$platform
# Which BoringSSL: the one the Rust programs' crates are of, which its own script holds the source to.
read -r boringssl _ < "$here/../boringssl/rust/COMMIT"
stamp="ffmpeg $FFMPEG_VERSION shared-boringssl $boringssl bzip2 $BZIP2_VERSION jxl $JXL_VERSION highway $HIGHWAY_VERSION brotli $BROTLI_VERSION dav1d $DAV1D_VERSION sound $SOUND_REVISION"
# For Android, also the NDK it is built with (android/ndk.sh): another one is a rebuild.
if [ "$platform" = android ]; then
    . "$here/../../android/ndk.sh"
    stamp="$stamp ndk $SPATIAND_NDK_REVISION"
fi
stamp="$stamp patches $patched"
if [ -f "$out/.version" ] && [ "$(cat "$out/.version")" = "$stamp" ]; then
    exit 0
fi
command -v cmake >/dev/null || { echo "BoringSSL and libjxl are built with CMake (3.22 or later): none on the PATH" >&2; exit 1; }
command -v ninja >/dev/null || { echo "dav1d is built with Meson, which builds with ninja: none on the PATH" >&2; exit 1; }
# Meson: the one fetched here, by the machine's python3, or the one MESON names.
if [ -n "${MESON:-}" ]; then
    meson=$MESON
else
    python3 -c 'import sys; sys.exit(sys.version_info < (3, 10))' 2>/dev/null ||
        { echo "Meson $MESON_VERSION (for dav1d) needs python3 3.10 or later: none on the PATH (or MESON=<a meson of the machine's>)" >&2; exit 1; }
    meson="python3 $src/meson-$MESON_VERSION/meson.py"
fi
mkdir -p "$src"
jobs=$( (sysctl -n hw.ncpu || nproc) 2>/dev/null )

fetch "ffmpeg-$FFMPEG_VERSION" "https://ffmpeg.org/releases/ffmpeg-$FFMPEG_VERSION.tar.xz"
fetch_bzip2
fetch_jxl
fetch_dav1d
fetch_sound

# The one shared BoringSSL first, before anything that is there is taken away: its script refuses a
# source of another commit than the Rust programs' crates are of.
SPATIAND_BORINGSSL_OUT=$work/build/boringssl-$platform sh "$here/../boringssl/build.sh" "$platform"
rm -rf "$out"
mkdir -p "$out"
mv "$work/build/boringssl-$platform" "$out/boringssl"
build=$work/build/$platform
rm -rf "$build"
mkdir -p "$build"

# What every platform's FFmpeg has: decoding and demuxing for the apps, https by
# BoringSSL (FFmpeg's OpenSSL code: BoringSSL keeps OpenSSL's API, and patches/ffmpeg/0001 the
# rest), shared. **Nothing found by chance**: a library that happened to be installed where it
# was built (Homebrew's liblzma, X11) was linked, and would be missing on any other machine. So
# nothing is autodetected, and each platform names what it uses.
common="--prefix=$out --enable-shared --disable-static --disable-programs --disable-doc
    --disable-debug --disable-indevs --disable-outdevs --enable-pic --disable-autodetect
    --enable-version3 --enable-openssl --enable-zlib"

# What FFmpeg's configure asks pkg-config for as openssl: the one shared BoringSSL. BORINGSSL_PREFIX is what has its headers call every function by the name it
# has there. Its version is that of the OpenSSL whose API BoringSSL keeps (its OPENSSL_VERSION_NUMBER).
mkdir -p "$build/pkgconfig"
cat > "$build/pkgconfig/openssl.pc" <<EOF
Name: openssl
Description: BoringSSL $boringssl, Spatiand's
Version: 1.1.1
Cflags: -I$out/boringssl/include -DBORINGSSL_PREFIX=spatiand
Libs: -L$out/boringssl/lib -lspatiand_boringssl
EOF

# bzip2's library alone, static and position-independent, its names hidden, to go inside
# libavformat: its seven files, by the platform's own compiler. Where a system
# has a libbz2 of its own, FFmpeg's configure finds this one first by its folder.
build_bzip2() { # compiler, archiver, [flags]
    cc=$1; ar=$2; shift 2
    mkdir -p "$build/bzip2"
    for f in blocksort huffman crctable randtable compress decompress bzlib; do
        $cc -O2 -fPIC -fvisibility=hidden -D_FILE_OFFSET_BITS=64 "$@" -c "$src/bzip2-$BZIP2_VERSION/$f.c" -o "$build/bzip2/$f.o"
    done
    rm -f "$build/bzip2/libbz2.a"
    $ar rcs "$build/bzip2/libbz2.a" "$build/bzip2"/*.o
    cp "$src/bzip2-$BZIP2_VERSION/bzlib.h" "$build/bzip2/"
}
bzip2="--enable-bzlib --extra-cflags=-I$build/bzip2 --extra-ldflags=-L$build/bzip2"

# libjxl's decoder (its jxl_dec: no encoder, and no colour management, which FFmpeg does not ask
# of it) and its thread pool, with Highway and Brotli's decoder from the folders beside it, by
# libjxl's own CMake: static, position-independent, every name hidden, to go inside libavcodec.
# Nothing of it is installed: FFmpeg's configure asks
# pkg-config for libjxl and libjxl_threads, and is told of the archives where they were built,
# then the C++ runtime (libjxl is C++ without exceptions or RTTI, of its own choice).
build_jxl() { # C++ runtime, [CMake arguments for the platform]
    cxx=$1; shift
    cmake -S "$jxl_src" -B "$build/jxl" \
        $(command -v ninja >/dev/null && echo -GNinja) -DCMAKE_BUILD_TYPE=Release -DBUILD_TESTING=OFF \
        -DBUILD_SHARED_LIBS=OFF -DCMAKE_POSITION_INDEPENDENT_CODE=ON -DCMAKE_C_VISIBILITY_PRESET=hidden \
        -DCMAKE_CXX_VISIBILITY_PRESET=hidden -DCMAKE_VISIBILITY_INLINES_HIDDEN=ON \
        -DJPEGXL_ENABLE_TOOLS=OFF -DJPEGXL_ENABLE_DOXYGEN=OFF -DJPEGXL_ENABLE_MANPAGES=OFF \
        -DJPEGXL_ENABLE_BENCHMARK=OFF -DJPEGXL_ENABLE_EXAMPLES=OFF -DJPEGXL_ENABLE_JNI=OFF \
        -DJPEGXL_ENABLE_SJPEG=OFF -DJPEGXL_ENABLE_OPENEXR=OFF -DJPEGXL_BUNDLE_LIBPNG=OFF \
        -DJPEGXL_ENABLE_SKCMS=ON -DJPEGXL_FORCE_SYSTEM_HWY=OFF -DJPEGXL_FORCE_SYSTEM_BROTLI=OFF "$@"
    cmake --build "$build/jxl" --target jxl_dec jxl_threads -j "$jobs"
    mkdir -p "$build/pkgconfig"
    cat > "$build/pkgconfig/libjxl.pc" <<EOF
Name: libjxl
Description: libjxl's decoder, with Highway $HIGHWAY_VERSION and Brotli $BROTLI_VERSION
Version: $JXL_VERSION
Cflags: -I$jxl_src/lib/include -I$build/jxl/lib/include -DJXL_STATIC_DEFINE
Libs: -L$build/jxl/lib -L$build/jxl/third_party/brotli -L$build/jxl/third_party/highway -ljxl_dec -lbrotlidec -lbrotlicommon -lhwy $cxx -lm
EOF
    cat > "$build/pkgconfig/libjxl_threads.pc" <<EOF
Name: libjxl_threads
Description: libjxl's thread pool
Version: $JXL_VERSION
Cflags: -I$jxl_src/lib/include -I$build/jxl/lib/include -DJXL_THREADS_STATIC_DEFINE
Libs: -L$build/jxl/lib -ljxl_threads $cxx
EOF
}
jxl="--enable-libjxl --disable-encoder=libjxl,libjxl_anim"

# dav1d's library alone, by its own Meson build: static, position-independent, its names hidden
# (its own build hides all but its API, and DAV1D_API= hides that too: on the Mac nothing else
# would), to go inside libavcodec. With its assembly: nasm on x86, the compiler's own on ARM.
# Nothing of it is installed: FFmpeg's configure asks pkg-config for dav1d and is told of the
# archive where it was built.
build_dav1d() { # the platform's C flags, [Meson arguments for the platform]
    flags=$1; shift
    $meson setup "$build/dav1d" "$src/dav1d-$DAV1D_VERSION" --buildtype=release --default-library=static \
        -Db_staticpic=true -Denable_tools=false -Denable_tests=false -Denable_examples=false \
        -Denable_docs=false -Dc_args="-DDAV1D_API= $flags" "$@"
    ninja -C "$build/dav1d" -j "$jobs"
    mkdir -p "$build/pkgconfig"
    cat > "$build/pkgconfig/dav1d.pc" <<EOF
Name: dav1d
Description: dav1d, for AV1 still pictures
Version: $DAV1D_VERSION
Cflags: -I$src/dav1d-$DAV1D_VERSION/include -I$build/dav1d/include/dav1d -I$build/dav1d/include -DDAV1D_API=
Libs: -L$build/dav1d/src -ldav1d -lm
EOF
}
dav1d="--enable-libdav1d"

# Spatiand-sound's library for C, by cargo from the source fetched, with no network: static, to go
# inside libavcodec as dav1d does. Rust code is position-independent as it is, and its C names are
# hidden as the others' are (--exclude-libs; on the Mac FFmpeg exports only its own).
build_sound() { # what it links, [cargo's arguments for the platform]
    libs=$1; shift
    (cd "$sound_src" && CARGO_HOME="$build/cargo" CARGO_TARGET_DIR="$build/sound" PATH=$cargo_path \
        "$cargo" build --release --frozen -p spatiand-sound-c "$@")
    mkdir -p "$build/sound/lib" "$build/pkgconfig"
    cp "$(find "$build/sound" -path '*release/libspatiand_sound_c.a' | head -1)" "$build/sound/lib/"
    cat > "$build/pkgconfig/spatiand-sound.pc" <<EOF
Name: spatiand-sound
Description: Spatiand-sound, for Dolby Atmos and DTS:X
Version: 0.1.0
Cflags: -I$sound_src/capi/include
Libs: -L$build/sound/lib -lspatiand_sound_c $libs
EOF
}
sound="--enable-libspatiandsound"

case $platform in
# (-dead_strip_dylibs, below: macOS's linker writes every library named on the command line into
# what it links, used or not, where Linux's is told --as-needed by FFmpeg's configure. Without it
# libavdevice and the others asked for the shared BoringSSL that only libavformat uses, and the
# check at the end refused the build -- the first one on a Mac, 2026-12-29.)
mac)
    min=14.0
    flags="-mmacosx-version-min=$min"
    build_bzip2 cc ar $flags
    build_jxl -lc++ -DCMAKE_OSX_DEPLOYMENT_TARGET=$min -DCMAKE_OSX_ARCHITECTURES="$(uname -m)"
    build_dav1d "$flags" -Dc_link_args="$flags"
    MACOSX_DEPLOYMENT_TARGET=$min build_sound "-lm"
    (cd "$src/ffmpeg-$FFMPEG_VERSION" && make distclean >/dev/null 2>&1 || true)
    (cd "$build" && PKG_CONFIG_PATH="$build/pkgconfig" "$src/ffmpeg-$FFMPEG_VERSION/configure" $common \
        --enable-videotoolbox --enable-audiotoolbox $bzip2 $jxl $dav1d $sound --enable-iconv \
        --install-name-dir=@rpath \
        --extra-cflags="$flags" --extra-ldflags="$flags -Wl,-rpath,@loader_path -Wl,-dead_strip_dylibs" --extra-libs=-liconv)
    ;;
android)
    NDK=$SPATIAND_NDK
    HOST_TAG=$(case "$(uname -s)" in (Darwin) echo darwin-x86_64 ;; (*) echo linux-x86_64 ;; esac)
    TOOLS=$NDK/toolchains/llvm/prebuilt/$HOST_TAG/bin
    API=34
    # For libjxl's C++, the NDK's static libc++, inside FFmpeg's own libraries and hidden: Android has
    # no libc++ for an app to share.
    build_bzip2 "$TOOLS/aarch64-linux-android$API-clang" "$TOOLS/llvm-ar"
    build_jxl "-lc++_static -lc++abi" -DCMAKE_TOOLCHAIN_FILE="$NDK/build/cmake/android.toolchain.cmake" \
        -DANDROID_ABI=arm64-v8a -DANDROID_PLATFORM=android-$API
    # Meson is told of another system's compiler in a file.
    cat > "$build/android.meson" <<EOF
[binaries]
c = '$TOOLS/aarch64-linux-android$API-clang'
ar = '$TOOLS/llvm-ar'
strip = '$TOOLS/llvm-strip'
[host_machine]
system = 'android'
cpu_family = 'aarch64'
cpu = 'aarch64'
endian = 'little'
EOF
    build_dav1d "" --cross-file "$build/android.meson"
    build_sound "-ldl -lm" --target aarch64-linux-android
    (cd "$build" && PKG_CONFIG_PATH="$build/pkgconfig" PKG_CONFIG_LIBDIR="$build/pkgconfig" "$src/ffmpeg-$FFMPEG_VERSION/configure" $common \
        --target-os=android --arch=aarch64 --cpu=armv8-a --enable-cross-compile \
        --cc="$TOOLS/aarch64-linux-android$API-clang" --cxx="$TOOLS/aarch64-linux-android$API-clang++" \
        --ar="$TOOLS/llvm-ar" --nm="$TOOLS/llvm-nm" --ranlib="$TOOLS/llvm-ranlib" --strip="$TOOLS/llvm-strip" \
        --sysroot="$NDK/toolchains/llvm/prebuilt/$HOST_TAG/sysroot" --pkg-config=pkg-config \
        --enable-jni --enable-mediacodec $bzip2 $jxl $dav1d $sound \
        --extra-ldflags="-Wl,-z,max-page-size=16384 -Wl,--exclude-libs,ALL")
    ;;
linux)
    # The system's libva and Opus (the voice sent to a host is Opus, and FFmpeg's own encoder is
    # experimental), and its C++ runtime (libstdc++, libgcc_s) for libjxl's: each a library
    # every Linux the Deck or CI is has already. On deepmagpie, for SpatiMesh, built inside the
    # Ubuntu 22.04 root its Chromium is built in (third_party/chromium/build.sh), whose programs
    # load it while they build: one built on deepmagpie itself asks for its glibc, 2.43. On the
    # Deck, inside its build container, which has no libva or Opus headers and no nasm: SteamOS's
    # headers and nasm are in ~/spatiand-build, so
    #   podman exec -w /home/deck/spatiand holo bash -lc 'env GIT_CONFIG_COUNT=1 \
    #       GIT_CONFIG_KEY_0=safe.directory GIT_CONFIG_VALUE_0=$HOME/spatiand-build/boringssl \
    #       PKG_CONFIG_PATH=$HOME/spatiand-build/pkgconfig PATH=$HOME/spatiand-build/nasm/bin:/usr/bin:/bin \
    #       nice -n 19 sh third_party/ffmpeg/build.sh linux'
    # (BoringSSL: its copy there, versions.sh). podman exec, as ~/build.sh does, since distrobox
    # enter hangs over ssh; it runs as the container's root, which owns out/linux from the Deck's
    # earlier builds (and a build as deck could not remove it), and to whose git the copy, made by
    # deck, is someone else's: hence safe.directory, or git refuses it and nothing is built
    # (found 2026-12-11).
    build_bzip2 "${CC:-cc}" ar
    build_jxl -lstdc++
    build_dav1d ""
    build_sound "-lpthread -ldl -lm"
    (cd "$build" && PKG_CONFIG_PATH="$build/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}" "$src/ffmpeg-$FFMPEG_VERSION/configure" $common \
        --enable-vaapi --enable-libdrm $bzip2 $jxl $dav1d $sound --enable-libopus \
        --extra-ldflags=-Wl,--exclude-libs,ALL)
    # No search path in the libraries themselves ($ORIGIN does not survive configure and make
    # alike on every shell): a program finds them by its own, set as DT_RPATH, which -- unlike
    # RUNPATH -- also serves the libraries it loads (the Deck: its .cargo/config.toml; CI:
    # LD_LIBRARY_PATH).
    ;;
*) echo "no such platform: $platform" >&2; exit 1 ;;
esac
# Said loudly if it ever comes out otherwise: Spatiand does not ship a GPL FFmpeg; and its https
# is the BoringSSL of Spatiand's, where configure would take an OpenSSL of the system's, unasked,
# if it did not find that one (it did so on deepmagpie, 2026-11-27, and said nothing).
grep -q '^#define CONFIG_GPL 0' "$build/config.h" && grep -q '^#define CONFIG_NONFREE 0' "$build/config.h" \
    || { echo "FFmpeg was configured GPL or nonfree; refusing" >&2; exit 1; }
grep -qF -- "-lspatiand_boringssl" "$build/ffbuild/config.mak" \
    || { echo "FFmpeg was configured with an OpenSSL of the system's, not the BoringSSL built here; refusing" >&2; exit 1; }
grep -qF -- "-L$build/bzip2" "$build/ffbuild/config.mak" && grep -q '^#define CONFIG_BZLIB 1' "$build/config.h" \
    || { echo "FFmpeg was configured without the bzip2 built here; refusing" >&2; exit 1; }
# libjxl likewise: the decoder built here, where configure would take a libjxl of the system's
# (Homebrew's, a distribution's) if it found that one first; and no encoder.
grep -qF -- "-L$build/jxl/lib " "$build/ffbuild/config.mak" && grep -q '^#define CONFIG_LIBJXL_DECODER 1' "$build/config_components.h" \
    && grep -q '^#define CONFIG_LIBJXL_ANIM_DECODER 1' "$build/config_components.h" \
    && grep -q '^#define CONFIG_LIBJXL_ENCODER 0' "$build/config_components.h" \
    && grep -q '^#define CONFIG_LIBJXL_ANIM_ENCODER 0' "$build/config_components.h" \
    || { echo "FFmpeg was configured without the libjxl decoder built here, or with its encoder; refusing" >&2; exit 1; }
# And dav1d: the one built here.
grep -qF -- "-L$build/dav1d/src " "$build/ffbuild/config.mak" && grep -q '^#define CONFIG_LIBDAV1D_DECODER 1' "$build/config_components.h" \
    || { echo "FFmpeg was configured without the dav1d built here; refusing" >&2; exit 1; }
# And Spatiand-sound, for all three of its codecs.
for decoder in EAC3 TRUEHD DCA; do
    grep -q "^#define CONFIG_LIBSPATIANDSOUND_${decoder}_DECODER 1" "$build/config_components.h" \
        || { echo "FFmpeg was configured without Spatiand-sound; refusing" >&2; exit 1; }
done
make -C "$build" -j"$jobs"
make -C "$build" install
# And if it ever comes out with a BoringSSL of its own, or on another's: libavformat, and no other of
# the seven, asks for the one shared file, and none asks for an OpenSSL or holds BoringSSL's own code
# (its source files' names stay in it, stripped or not) or exports its names.
case $platform in
mac) exported() { nm -gU "$out"/lib/libav*.dylib "$out"/lib/libsw*.dylib; }; needed() { otool -L "$1"; } ;;
android) exported() { "$TOOLS/llvm-nm" -D --defined-only "$out"/lib/libav*.so "$out"/lib/libsw*.so; }
    needed() { "$TOOLS/llvm-readelf" -d "$1" | grep NEEDED; } ;;
*) exported() { nm -D --defined-only "$out"/lib/libav*.so "$out"/lib/libsw*.so; }; needed() { readelf -d "$1" | grep NEEDED; } ;;
esac
for lib in "$out"/lib/libav* "$out"/lib/libsw*; do
    [ -f "$lib" ] || continue
    asks=no; ! needed "$lib" | grep -q libspatiand_boringssl_ || asks=yes
    case ${lib##*/} in (libavformat.*) should=yes ;; (*) should=no ;; esac
    if [ $asks != $should ] || needed "$lib" | grep -E 'lib(ssl|crypto)\.' >&2 || grep -aq 'crypto/fipsmodule' "$lib"; then
        echo "$lib is not on the one shared BoringSSL (asks for it: $asks), or holds one of its own; refusing" >&2
        exit 1
    fi
done
if exported | grep -E ' _?(SSL|BIO|EVP|X509|PEM|ASN1|RAND|ERR|BN|EC|RSA|CRYPTO|OPENSSL|CBS|CBB)_|bssl|spatiand_|rust_'; then
    echo "BoringSSL's names are exported from FFmpeg's libraries; refusing" >&2
    exit 1
fi
# Nor a name of libjxl's, Highway's, Brotli's or dav1d's, which another copy of them in a process (a
# desktop's own libjxl, loaded by its picture plugins) would meet; nor a library of theirs
# asked for beside FFmpeg.
if exported | grep -E ' _?(Jxl|Brotli|dav1d_|_Z[A-Za-z0-9_]*(3hwy|3jxl|5jpegxl))'; then
    echo "libjxl's, Highway's, Brotli's or dav1d's names are exported from FFmpeg's libraries; refusing" >&2
    exit 1
fi
for lib in "$out"/lib/libav* "$out"/lib/libsw*; do
    if [ -f "$lib" ] && needed "$lib" | grep -iE 'jxl|brotli|hwy|highway|dav1d'; then
        echo "$lib asks for a libjxl, Brotli, Highway or dav1d beside it; refusing" >&2
        exit 1
    fi
done
# BoringSSL's file beside them, by the name it is loaded by: whatever finds FFmpeg's libraries finds it.
for file in "$out"/boringssl/lib/libspatiand_boringssl_*; do ln -s "../boringssl/lib/${file##*/}" "$out/lib/"; done
mkdir -p "$out/share/boringssl"
cp "$out/boringssl/share/boringssl/LICENSE" "$out/share/boringssl/LICENSE"
mkdir -p "$out/share/bzip2"
cp "$src/bzip2-$BZIP2_VERSION/LICENSE" "$out/share/bzip2/LICENSE"
mkdir -p "$out/share/libjxl" "$out/share/highway" "$out/share/brotli"
cp "$jxl_src/LICENSE" "$jxl_src/PATENTS" "$out/share/libjxl/"
cp "$jxl_src/third_party/highway/LICENSE-BSD3" "$out/share/highway/LICENSE"
cp "$jxl_src/third_party/brotli/LICENSE" "$out/share/brotli/LICENSE"
mkdir -p "$out/share/dav1d"
cp "$src/dav1d-$DAV1D_VERSION/COPYING" "$out/share/dav1d/LICENSE"
mkdir -p "$out/share/spatiand-sound"
# Its licence, and that of every crate it is made of, in one file.
(cd "$sound_src" && for crate in vendor/*/Cargo.toml; do
    echo "$(basename "$(dirname "$crate")"): $(sed -n 's/^license = //p' "$crate" | head -1)"
done && for text in LICENSE vendor/*/LICEN[CS]E* vendor/*/COPYING* vendor/*/NOTICE*; do
    [ ! -f "$text" ] || { printf '\n==== %s ====\n\n' "$text"; cat "$text"; }
done) > "$out/share/spatiand-sound/LICENSES.txt"
echo "$stamp" > "$out/.version"
echo "$stamp for $platform in $out"
