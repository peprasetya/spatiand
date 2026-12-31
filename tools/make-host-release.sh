#!/usr/bin/env bash
# Build the release of spatiand-host: a folder somebody downloads, unpacks and installs on a Linux
# computer of theirs -- any with glibc 2.35 or later on an x86-64 processor -- to have its
# applications in the glasses and its settings in step with their other machines.
#
# Run it on deepmagpie, from a clean copy of the commit being released (not a checkout somebody
# is working in), after the month's FFmpeg is built (third_party/ffmpeg/build.sh linux, inside the
# same root: third_party/chromium/build.sh does it):
#
#   w=$(python3 tools/scratch_dir.py)/spatiand-host-release    (on disk: /tmp is memory there)
#   git worktree add $w <commit> && cd $w
#   SPATIAND_FFMPEG=<the checkout's>/third_party/ffmpeg/out/linux tools/make-host-release.sh
#
# **Built inside the Ubuntu 22.04 root** SpatiMesh is built in (bubblewrap, no password), with
# this machine's own Rust: a program built on deepmagpie itself asks for its glibc, 2.43, and
# starts on nothing older. Built there it asks for 2.35.
#
# **What it carries, and what it asks the system for.** FFmpeg is Spatiand's own, the one every
# platform has (lib/), and so is BoringSSL, one file that the host and FFmpeg both load. The GPU's libraries -- libgbm, libva, libdrm -- with xkbcommon and Opus
# are the system's wherever it has them: a GPU's driver is loaded by the libva that came with
# it. A machine with no GPU has none of them, and is still worth being a host (it keeps settings
# in step), so the root's copies of each go in lib/fallback, one folder a library, and the
# launcher (crates/spatiand-host/dist/spatiand-host.sh) uses one only where the system has none.
#
# It writes (in dist, or SPATIAND_DIST) spatiand-<version>-host-linux-x86_64.tar.gz and its .sha256. What goes in
# besides this tree:
#
#   SPATIAND_VERSION        the version: today's date
#   SPATIAND_COMMIT         the commit this is (git's, where this is a checkout)
#   SPATIAND_FFMPEG         Spatiand's FFmpeg, built in the root: this tree's
#                           third_party/ffmpeg/out/linux
#   SPATIAND_FFMPEG_SOURCE  that FFmpeg's source, for its licence text (beside it: ../../src/ffmpeg-<version>)
#   SPATIAND_TARGET         where it builds (target/host-linux). From a worktree on deepmagpie, name
#                           a folder on the share: /home/paulus/data/spatiand/target/host-linux
#   SPATIAND_DIST           where the package is written (dist)
#   SPATIAND_ROOT           the Ubuntu 22.04 root (SpatiWorld's)
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
cd "$REPO"
VERSION="${SPATIAND_VERSION:-$(date +%Y-%m-%d)}"
MACHINE=x86_64
NAME="spatiand-$VERSION-host-linux-$MACHINE"
# Both by their real paths: on deepmagpie `target` is a link to the owner's share (2026-12-16),
# and the root sees only the folders it is given, below.
DIST="$(realpath -m "${SPATIAND_DIST:-$REPO/dist}")"
OUT="$DIST/$NAME"
P="$OUT/spatiand-host"
TARGET="$(realpath -m "${SPATIAND_TARGET:-$REPO/target/host-linux}")"
mkdir -p "$DIST" "$TARGET"
ROOT="${SPATIAND_ROOT:-/media/shared/Linux/App/SpatiWorld/buildenv-jammy/root}"

die() { echo "!! $*" >&2; exit 1; }

COMMIT="${SPATIAND_COMMIT:-$(git -C "$REPO" rev-parse HEAD 2>/dev/null || true)}"
[ -n "$COMMIT" ] || die "which commit is this? Set SPATIAND_COMMIT"
. third_party/ffmpeg/versions.sh
FFMPEG="$(cd "${SPATIAND_FFMPEG:-$REPO/third_party/ffmpeg/out/linux}" 2>/dev/null && pwd)" ||
    die "no FFmpeg at ${SPATIAND_FFMPEG:-$REPO/third_party/ffmpeg/out/linux}: third_party/ffmpeg/build.sh linux in the root, or set SPATIAND_FFMPEG"
FFMPEG_SOURCE="${SPATIAND_FFMPEG_SOURCE:-$FFMPEG/../../src/ffmpeg-$FFMPEG_VERSION}"
CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"

# The host, the settings window it offers first, and what the applications it starts open links
# with (spatiand-host-open: the standard library only, beside the host in bin/, where the host
# looks for it). A go each: cargo gives one set of features to everything built in one go, and the
# window's toolkit asks for the system's libwayland, which the host does not use
# (tools/check-own-wayland.sh).
PACKAGES="spatiand-host spatiand-host-config spatiand-host-open"

echo "== checking what goes in =="
command -v bwrap >/dev/null || die "no bwrap (bubblewrap) to enter the root with"
[ -x "$ROOT/usr/bin/cc" ] || die "no Ubuntu 22.04 root at $ROOT: set SPATIAND_ROOT"
[ -x "$CARGO_HOME/bin/cargo" ] || die "no cargo at $CARGO_HOME/bin"
[ -f "$FFMPEG/lib/libavutil.so" ] && [ -d "$FFMPEG/include" ] || die "no FFmpeg at $FFMPEG"
grep -q "^ffmpeg $FFMPEG_VERSION " "$FFMPEG/.version" 2>/dev/null ||
    die "FFmpeg at $FFMPEG is '$(cat "$FFMPEG/.version" 2>/dev/null)', not $FFMPEG_VERSION, this tree's (third_party/ffmpeg/versions.sh)"
FFMPEG_CONFIGURATION=$(strings "$FFMPEG/lib/libavutil.so" | grep -m1 -- '^--prefix=' || true)
FFMPEG_LICENCE=$(strings "$FFMPEG/lib/libavutil.so" | sed -n 's/^libavutil license: //p' | head -1 || true)
case "$FFMPEG_LICENCE" in
    "LGPL version 3 or later") ;;
    *) die "FFmpeg at $FFMPEG says its licence is '$FFMPEG_LICENCE', not LGPL version 3 or later" ;;
esac
for encoder in hevc_vaapi scale_vaapi; do
    # Counted, not -q: grep leaving at the first would end `strings` by a signal, a failure here.
    [ "$(strings "$FFMPEG/lib/libavcodec.so" "$FFMPEG/lib/libavfilter.so" | grep -cx "$encoder")" -gt 0 ] ||
        die "FFmpeg at $FFMPEG has no $encoder: the host could send no pictures"
done
[ -f "$FFMPEG_SOURCE/COPYING.LGPLv3" ] || die "no FFmpeg source at $FFMPEG_SOURCE for its licence text: set SPATIAND_FFMPEG_SOURCE"
# The shared BoringSSL it was built with, which the host is built with too (rust/bssl-sys/build.rs).
[ -d "$FFMPEG/boringssl" ] || die "no shared BoringSSL in $FFMPEG/boringssl: an FFmpeg built before it was shared? third_party/ffmpeg/build.sh linux in the root"
BORINGSSL_REVISION=$(sed -n 's/.* shared-boringssl \([^ ]*\).*/\1/p' "$FFMPEG/.version")

# A command inside the root: this tree and FFmpeg where they are here, this machine's Rust, and
# nothing else of this machine's. Its home is a scratch folder on this machine's disk
# (tools/scratch_dir.py), bound in past the root's empty /media.
inside() {
    local home; home=$(mktemp -d "$(python3 "$REPO/tools/scratch_dir.py" spatiand-host-release-home)/home-XXXXXX")
    bwrap --unshare-user --uid 1000 --gid 1000 --bind "$ROOT" / --dev /dev --tmpfs /dev/shm --proc /proc \
        --bind /tmp /tmp --tmpfs /media --tmpfs /home --bind "$home" "$home" \
        --bind "$REPO" "$REPO" --bind "$DIST" "$DIST" --bind "$TARGET" "$TARGET" \
        --ro-bind "$FFMPEG" "$FFMPEG" \
        --bind "$CARGO_HOME" "$CARGO_HOME" --ro-bind "$RUSTUP_HOME" "$RUSTUP_HOME" \
        --ro-bind /etc/resolv.conf /etc/resolv.conf \
        --setenv HOME "$home" --setenv USER builder --setenv LOGNAME builder \
        --setenv CARGO_HOME "$CARGO_HOME" --setenv RUSTUP_HOME "$RUSTUP_HOME" \
        --setenv PATH "$CARGO_HOME/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin" \
        --chdir "$REPO" "$@"
    local status=$?
    rm -rf "$home"; rmdir "$(dirname "$home")" 2>/dev/null || true
    return $status
}

echo "== building $PACKAGES in the 22.04 root =="
# FFmpeg found by its pkg-config files; libclang for the bindings; $ORIGIN/../lib as an RPATH and
# not a RUNPATH, as FFmpeg's libraries load each other and only an RPATH reaches them.
libclang=$(cd "$ROOT" && ls -d usr/lib/llvm-*/lib 2>/dev/null | sort -V | tail -1)
[ -n "$libclang" ] || die "no libclang in the root (the bindings to FFmpeg are made with it)"
for p in $PACKAGES; do
    inside env CARGO_TARGET_DIR="$TARGET" FFMPEG_PKG_CONFIG_PATH="$FFMPEG/lib/pkgconfig" LIBCLANG_PATH="/$libclang" \
        RUSTFLAGS='-C link-arg=-Wl,--disable-new-dtags,-rpath,$ORIGIN/../lib' \
        cargo build --release --locked -p "$p"
done
RUST_VERSION=$(inside cargo --version | awk '{print $2}')
GLIBC=$(inside ldd --version | head -1 | grep -oE '[0-9]+\.[0-9]+$')
ROOT_NAME=$(. "$ROOT/etc/os-release" && echo "$PRETTY_NAME")

echo "== packaging $NAME =="
rm -rf "$OUT"
install -d "$P/bin" "$P/lib/fallback" "$P/licences/fallback"
for p in $PACKAGES; do
    install -m 755 "$TARGET/release/$p" "$P/bin/$p"
    rpath=$(readelf -d "$P/bin/$p" | sed -n 's/.*(RPATH).*\[\(.*\)\]/\1/p')
    [ "$rpath" = '$ORIGIN/../lib' ] || die "$p looks for its libraries in '$rpath', not \$ORIGIN/../lib"
done
# The newest glibc any of it asks for is the oldest system it starts on.
ASKS=$(objdump -T "$P"/bin/* | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -1 | sed 's/GLIBC_//')
( cd "$P/bin" && sh "$REPO/tools/check-own-wayland.sh" spatiand-host ) || die "the host would load the system's libwayland"
install -m 755 crates/spatiand-host/dist/spatiand-host.sh "$P/spatiand-host.sh"
install -m 644 crates/spatiand-host/dist/spatiand-host.service "$P/spatiand-host.service"
install -m 755 tools/uninstall-host.sh "$P/uninstall.sh"

# FFmpeg's libraries that the host loads, with the one BoringSSL that it and they load, and the ones
# those load in turn, under the names they are loaded by.
needed() { readelf -d "$@" 2>/dev/null | sed -n 's/.*(NEEDED).*\[\(lib\(av\|sw\|spatiand_boringssl_\)[^]]*\)\]/\1/p' | sort -u; }
want=$(needed "$P"/bin/*)
while :; do
    for soname in $want; do
        [ -f "$P/lib/$soname" ] || cp -L "$FFMPEG/lib/$soname" "$P/lib/$soname" || die "no $soname in $FFMPEG/lib"
    done
    more=$(needed "$P"/lib/lib*.so*)
    [ -z "$(comm -13 <(echo "$want") <(echo "$more"))" ] && break
    want=$(sort -u <(echo "$want") <(echo "$more"))
done
chmod 755 "$P"/lib/lib*.so*
( cd "$P/bin" && sh "$REPO/tools/check-own-tls.sh" $PACKAGES ../lib/lib*.so* ) || die "a program is not on the one shared BoringSSL, above"
ASKS=$( (echo "$ASKS"; objdump -T "$P"/lib/lib*.so* | grep -o 'GLIBC_[0-9.]*' | sed 's/GLIBC_//') | sort -uV | tail -1)

# Everything else the host loads, as the root's loader finds it, less glibc's own -- which is the
# system's or nothing runs at all -- into lib/fallback/<name>/<name>, with the notice of the
# Ubuntu package each came from.
: > "$TARGET/fallback.list"
inside env LD_LIBRARY_PATH="$P/lib" ldd "$P/bin/spatiand-host" | awk '$2 == "=>" && $3 ~ /^\// {print $1, $3}' |
while read -r soname path; do
    case "$path" in "$P"/*) continue ;; esac
    case "$soname" in libc.so.*|libm.so.*|libdl.so.*|libpthread.so.*|librt.so.*|libresolv.so.*|ld-linux*) continue ;; esac
    real=$(inside readlink -f "$path")
    install -d "$P/lib/fallback/$soname"
    install -m 755 "$ROOT$real" "$P/lib/fallback/$soname/$soname"
    package=$(inside dpkg -S "$real" 2>/dev/null | head -1 | cut -d: -f1) || true
    [ -n "$package" ] || package=$(inside dpkg -S "${real#/usr}" | head -1 | cut -d: -f1)
    version=$(inside dpkg-query -W -f '${Version}' "$package")
    cp "$ROOT/usr/share/doc/$package/copyright" "$P/licences/fallback/$package.txt"
    printf '%-26s %-22s %s\n' "$soname" "$package" "$version" >> "$TARGET/fallback.list"
done
[ -s "$TARGET/fallback.list" ] || die "found none of the system's libraries the host loads: ldd in the root said nothing"
sh tools/check-carried-libraries.sh "$P" || die "the package breaks the rule of one copy of every library, above"

cat > "$P/VERSION" <<EOT
version=$VERSION
commit=$COMMIT
glibc=$ASKS
machine=$MACHINE
EOT

echo "== licences =="
cp LICENSE "$P/licences/LICENSE"
cp third_party/NOTICES.md "$P/licences/NOTICES.md"
cp "$FFMPEG_SOURCE/COPYING.LGPLv3" "$P/licences/FFmpeg-COPYING.LGPLv3"
cp "$FFMPEG/share/boringssl/LICENSE" "$P/licences/BoringSSL-LICENSE.txt"
[ ! -f "$FFMPEG/share/bzip2/LICENSE" ] || cp "$FFMPEG/share/bzip2/LICENSE" "$P/licences/bzip2-LICENSE.txt"
if [ -f "$FFMPEG/share/libjxl/LICENSE" ]; then
    cp "$FFMPEG/share/libjxl/LICENSE" "$P/licences/libjxl-LICENSE.txt"
    cp "$FFMPEG/share/libjxl/PATENTS" "$P/licences/libjxl-PATENTS.txt"
    cp "$FFMPEG/share/highway/LICENSE" "$P/licences/highway-LICENSE.txt"
    cp "$FFMPEG/share/brotli/LICENSE" "$P/licences/brotli-LICENSE.txt"
fi
[ ! -f "$FFMPEG/share/dav1d/LICENSE" ] || cp "$FFMPEG/share/dav1d/LICENSE" "$P/licences/dav1d-LICENSE.txt"
[ ! -f "$FFMPEG/share/spatiand-sound/LICENSES.txt" ] || cp "$FFMPEG/share/spatiand-sound/LICENSES.txt" "$P/licences/spatiand-sound-LICENSES.txt"
"$CARGO_HOME/bin/cargo" metadata --format-version 1 --locked --filter-platform x86_64-unknown-linux-gnu >"$TARGET/metadata.json"
python3 -I tools/release-licences.py rust "$TARGET/metadata.json" $PACKAGES \
    --list "$TARGET/rust-crates.list" --texts "$P/licences/rust-crates.txt"

cat > "$OUT/THIRD-PARTY.txt" <<EOT
spatiand-host $VERSION for Linux: what is inside, and under which licence
===============================================================================

Spatiand's own code is MIT (LICENSE). It carries, as separate libraries beside its own programs,
the software below, each under its own licence. The licence texts are in spatiand-host/licences/
(installed, ~/.local/share/spatiand-host/licences/), with the project's own notice for every
platform, NOTICES.md.

FFmpeg $FFMPEG_VERSION -- spatiand-host/lib/libav*.so.*, libsw*.so.*
    LGPL version 3 or later (licences/FFmpeg-COPYING.LGPLv3). Built without --enable-gpl and
    without --enable-nonfree; linked dynamically, so you may replace these files with your own
    build of FFmpeg. Inside them, where licences/bzip2-LICENSE.txt is present, bzip2; where licences/libjxl-LICENSE.txt
    is, libjxl's decoder (BSD 3-clause, with libjxl-PATENTS.txt) with Highway (BSD 3-clause:
    highway-LICENSE.txt) and Brotli's decoder (MIT: brotli-LICENSE.txt); where
    licences/dav1d-LICENSE.txt is, dav1d (BSD 2-clause); where licences/spatiand-sound-LICENSES.txt
    is, Spatiand-sound (MIT), with the crates it is made of (MIT, Apache 2.0, and dca, LGPL 2.1 or later).

BoringSSL -- spatiand-host/lib/libspatiand_boringssl_*.so, one file: the TLS and the cryptography of the
host's programs, and FFmpeg's https
    Apache 2.0 (licences/BoringSSL-LICENSE.txt).

Libraries of $ROOT_NAME -- spatiand-host/lib/fallback/
    Used only on a computer that has not got its own (spatiand-host.sh says how). Unchanged, as
    Ubuntu ships them; each under the licence in licences/fallback/<package>.txt. Their source is
    Ubuntu's, by package and version, from https://packages.ubuntu.com:

$(sed 's/^/    /' "$TARGET/fallback.list")

Rust crates in the programs: crate, version, licence
    Each under the licence it declares (where it offers a choice, "OR", under any one of them),
    from crates.io as Cargo.lock pins them, with rsmpeg patched (third_party/rsmpeg, MIT), and
    BoringSSL's own three, bssl-*, from its tree (third_party/boringssl/rust). Their licence texts: licences/rust-crates.txt.

$(cat "$TARGET/rust-crates.list")
EOT
cp "$OUT/THIRD-PARTY.txt" "$P/licences/THIRD-PARTY.txt"

cat > "$OUT/SOURCE.txt" <<EOT
spatiand-host $VERSION for Linux: where every part's source is, and how it was built
===============================================================================

Spatiand: https://github.com/peprasetya/spatiand, commit $COMMIT
    https://github.com/peprasetya/spatiand/tree/$COMMIT
Every path below is in that tree.

The programs (spatiand-host/bin: spatiand-host, spatiand-host-config, spatiand-host-open)
    Rust $RUST_VERSION (rust-toolchain.toml), with the crates Cargo.lock pins, built by
    tools/make-host-release.sh inside $ROOT_NAME (glibc $GLIBC):
    cargo build --release --locked -p <each of $PACKAGES>, against the FFmpeg below, with
    \$ORIGIN/../lib as where they find it. They ask for glibc $ASKS or later.

FFmpeg $FFMPEG_VERSION (spatiand-host/lib/libav*, libsw*)
    https://ffmpeg.org/releases/ffmpeg-$FFMPEG_VERSION.tar.xz with third_party/ffmpeg/patches,
    built by third_party/ffmpeg/build.sh linux (versions in third_party/ffmpeg/versions.sh), configured as:
        $FFMPEG_CONFIGURATION

BoringSSL (spatiand-host/lib/libspatiand_boringssl_*)
    https://boringssl.googlesource.com/boringssl with SpatiMesh's patch to it
    (third_party/chromium/patches/sub/boringssl), commit $BORINGSSL_REVISION,
    built by third_party/boringssl/build.sh linux.

The system's libraries carried for a computer without them (spatiand-host/lib/fallback)
    $ROOT_NAME's own files, unchanged: THIRD-PARTY.txt lists each with its package and version.

The launcher, the service and the installer (spatiand-host.sh, spatiand-host.service,
install.sh, uninstall.sh)
    crates/spatiand-host/dist/, tools/install-host.sh, tools/uninstall-host.sh.
EOT
cp "$OUT/SOURCE.txt" "$P/SOURCE.txt"

echo "== the installer =="
install -m 755 tools/install-host.sh "$OUT/install.sh"
install -m 755 tools/uninstall-host.sh "$OUT/uninstall.sh"
cp LICENSE "$OUT/LICENSE"
cp docs/install-host.md "$OUT/README.txt"

echo "== tarball =="
cd "$DIST"
rm -f "$NAME.tar.gz" "$NAME.tar.gz.sha256"
compress=$(command -v pigz || command -v gzip)
tar --owner=0 --group=0 --numeric-owner --sort=name -cf - "$NAME" | "$compress" -9 > "$NAME.tar.gz"
sha256sum "$NAME.tar.gz" > "$NAME.tar.gz.sha256"
echo
echo "wrote $DIST/$NAME.tar.gz ($(du -h "$NAME.tar.gz" | cut -f1), unpacked $(du -sh "$NAME" | cut -f1)); asks for glibc $ASKS"
cat "$NAME.tar.gz.sha256"
