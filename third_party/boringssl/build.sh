#!/bin/sh
# The one BoringSSL of every program of Spatiand's: one shared file, libspatiand_boringssl_<commit>,
# which the Rust programs load (crates/spatiand-tls, by rust/bssl-sys) and FFmpeg's libavformat too, and
# SpatiMesh through that. (The owner, 2026-12-29: "one source for all, fix one for all".) What it
# replaced: aws-lc built into each Rust program, and a second BoringSSL built into libavformat.
#
#   third_party/boringssl/build.sh linux|android|mac
#
# Seldom run by hand: third_party/ffmpeg/build.sh runs it, for the file FFmpeg is linked to, and the
# Rust programs are built with that one (rust/bssl-sys/build.rs). Alone it is for a build with no FFmpeg
# (CI's). Where: on deepmagpie Linux's inside the Ubuntu 22.04 root (third_party/chromium/build.sh), as
# it asks for the glibc it is built with; on the Deck in its build container (third_party/ffmpeg/build.sh,
# under "linux)"); the Beam Pro's anywhere, by the NDK; the Mac's on a Mac. A build with the same stamp
# is not done again.
#
# Lands in out/<platform>, or in the folder SPATIAND_BORINGSSL_OUT names: lib/ the file, and a link to
# it for the linker (libspatiand_boringssl.so or .dylib); include/ the headers it was built from;
# share/boringssl/LICENSE; .version.
#
# **Every C name in it begins with spatiand_** (BORINGSSL_PREFIX: BoringSSL's own headers rename them, for
# a C compiler and for bindgen alike) **and nothing else is exported**. So it meets no other TLS library
# in a process: the system's OpenSSL under PipeWire or a file dialog, or the BoringSSL built into SpatiMesh.
#
# **The source** is the checkout in the tree SpatiMesh is built from (../ffmpeg/versions.sh:
# BORINGSSL_SRC). BoringSSL keeps no ABI and no API from one commit to the next, so three things are of
# one commit or nothing is built: this file, the headers beside it, and rust/, BoringSSL's own Rust
# crates, taken from the same source by take-rust.sh. rust/COMMIT names it, and the commit is in the name
# the file is loaded by: a program built with another does not start, rather than run on this one.
# COMMIT has the commit's tree beside it, and that is what a source is held to: CI makes the same
# source from Chromium's DEPS and SpatiMesh's patch, as a commit of another number (tools/ci-deps.sh).
set -eu
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../ffmpeg/versions.sh"
platform=${1:?linux, android or mac}
out=${SPATIAND_BORINGSSL_OUT:-$here/out/$platform}
build=$here/build/$platform
[ -z "${SPATIAND_BORINGSSL_OUT:-}" ] || build=$SPATIAND_BORINGSSL_OUT.build
read -r commit tree < "$here/rust/COMMIT"
top=$(git -C "$BORINGSSL_SRC" rev-parse --show-toplevel 2>/dev/null || true)
if [ -z "$top" ] || [ "$top" != "$(cd "$BORINGSSL_SRC" && pwd -P)" ]; then
    echo "no git checkout of BoringSSL at $BORINGSSL_SRC: SpatiMesh's Chromium tree has one, or SPATIAND_BORINGSSL names another (third_party/ffmpeg/versions.sh)" >&2
    exit 1
fi
if [ "$(git -C "$BORINGSSL_SRC" rev-parse 'HEAD^{tree}')" != "$tree" ]; then
    echo "the BoringSSL at $BORINGSSL_SRC is $(git -C "$BORINGSSL_SRC" rev-parse HEAD), and its Rust crates here are of $commit: take them again (third_party/boringssl/take-rust.sh), or name a checkout of that commit (SPATIAND_BORINGSSL)" >&2
    exit 1
fi
if [ -n "$(git -C "$BORINGSSL_SRC" status --porcelain --untracked-files=no)" ]; then
    echo "the BoringSSL at $BORINGSSL_SRC has changes that are not committed: what is built is named by its commit" >&2
    exit 1
fi
stamp="boringssl $commit prefix spatiand $platform"
if [ "$platform" = android ]; then
    . "$here/../../android/ndk.sh"
    stamp="$stamp ndk $SPATIAND_NDK_REVISION"
fi
if [ -f "$out/.version" ] && [ "$(cat "$out/.version")" = "$stamp" ]; then
    exit 0
fi
command -v cmake >/dev/null || { echo "BoringSSL is built with CMake (3.22 or later): none on the PATH" >&2; exit 1; }
jobs=$( (sysctl -n hw.ncpu || nproc) 2>/dev/null )
rm -rf "$out" "$build"
mkdir -p "$out/lib" "$out/share/boringssl" "$build"

# As SpatiMesh's Chromium builds it: without C++ exceptions or RTTI. BORINGSSL_SHARED_LIBRARY marks its
# API for export (all else is hidden, BoringSSL's own default); the linker is told the rest below.
objects() { # [CMake arguments for the platform]
    cmake -S "$BORINGSSL_SRC" -B "$build" $(command -v ninja >/dev/null && echo -GNinja) -DCMAKE_BUILD_TYPE=Release \
        -DBUILD_TESTING=OFF -DCMAKE_POSITION_INDEPENDENT_CODE=ON -DBORINGSSL_PREFIX=spatiand \
        -DCMAKE_C_FLAGS=-DBORINGSSL_SHARED_LIBRARY \
        -DCMAKE_CXX_FLAGS="-DBORINGSSL_SHARED_LIBRARY -fno-exceptions -fno-rtti" "$@"
    cmake --build "$build" --target ssl crypto -j "$jobs"
}
name=libspatiand_boringssl_$(echo "$commit" | cut -c1-8)
shared() { # C++ compiler, [flags]: an ELF file
    printf '{ global: spatiand_*; local: *; };\n' > "$build/names.map"
    file=$name.so; link=libspatiand_boringssl.so
    "$@" -shared -o "$out/lib/$file" -Wl,-soname,"$file" -Wl,--version-script="$build/names.map" \
        -Wl,-z,defs -Wl,-z,relro -Wl,-z,now -Wl,--build-id -Wl,-s \
        -Wl,--whole-archive "$build/libssl.a" "$build/libcrypto.a" -Wl,--no-whole-archive
}
case $platform in
linux)
    objects
    shared "${CXX:-c++}"
    exported() { nm -D --defined-only "$out/lib/$file" | awk '{print $3}'; }
    ;;
android)
    # The NDK's C++ library inside it, hidden as all else is: Android has none for an app to share.
    objects -DCMAKE_TOOLCHAIN_FILE="$SPATIAND_NDK/build/cmake/android.toolchain.cmake" \
        -DANDROID_ABI=arm64-v8a -DANDROID_PLATFORM=android-34
    tools=$SPATIAND_NDK/toolchains/llvm/prebuilt/$(case "$(uname -s)" in (Darwin) echo darwin-x86_64 ;; (*) echo linux-x86_64 ;; esac)/bin
    shared "$tools/aarch64-linux-android34-clang++" -static-libstdc++ -Wl,-z,max-page-size=16384
    exported() { "$tools/llvm-nm" -D --defined-only "$out/lib/$file" | awk '{print $3}'; }
    ;;
mac)
    # **Not run yet** (written on Linux, 2026-12-29): the first run on a Mac is its test. Found by
    # @rpath, as FFmpeg's libraries are (Contents/Frameworks); macOS puts a _ before every C name.
    min=14.0
    objects -DCMAKE_OSX_DEPLOYMENT_TARGET=$min -DCMAKE_OSX_ARCHITECTURES="$(uname -m)"
    echo '_spatiand_*' > "$build/names.txt"
    file=$name.dylib; link=libspatiand_boringssl.dylib
    "${CXX:-c++}" -dynamiclib -o "$out/lib/$file" -mmacosx-version-min=$min -install_name "@rpath/$file" \
        -Wl,-exported_symbols_list,"$build/names.txt" \
        -Wl,-force_load,"$build/libssl.a" -Wl,-force_load,"$build/libcrypto.a"
    strip -x "$out/lib/$file"
    exported() { nm -gU "$out/lib/$file" | awk '{print $3}' | sed 's/^_//'; }
    ;;
*) echo "no such platform: $platform" >&2; exit 1 ;;
esac
# Said loudly if it ever comes out otherwise: a name without the prefix would meet another library's.
exported > "$build/exported"
grep -q '^spatiand_SSL_new$' "$build/exported" && grep -q '^spatiand_EVP_AEAD_CTX_seal' "$build/exported" ||
    { echo "$file does not export BoringSSL's API under spatiand_; refusing" >&2; exit 1; }
if grep -v '^spatiand_' "$build/exported" >&2; then
    echo "$file exports these names without the prefix; refusing" >&2
    exit 1
fi
ln -s "$file" "$out/lib/$link"
cp -R "$BORINGSSL_SRC/include" "$out/include"
cp "$BORINGSSL_SRC/LICENSE" "$out/share/boringssl/LICENSE"
rm -rf "$build"
echo "$stamp" > "$out/.version"
echo "$stamp in $out"
