# The FFmpeg Spatiand ships on every platform, and what it is built with. The one place a
# version is changed: third_party/ffmpeg/build.sh reads it, for the Mac, the Beam Pro and the Deck.
FFMPEG_VERSION=9.1
# bzip2, for the few Matroska files whose tracks are packed with it: built here from its own
# release and put inside libavformat, on every platform alike. Until 2026-12-01 Linux's FFmpeg
# asked the system for libbz2.so.1.0 (a name Fedora has not got: the Deck's package would not
# install there), the Mac's for macOS's, and the Beam Pro's had none.
BZIP2_VERSION=1.0.8
BZIP2_SHA=ab5a03176ee106d3f0fa90e381da478ddae405918153cca248e682cd0c4a2269
BZIP2_URL=https://sourceware.org/pub/bzip2/bzip2-$BZIP2_VERSION.tar.gz
# JPEG XL pictures (SpatiLoupe; the owner, 2026-12-03): libjxl's decoder, built here from its own
# release and put inside libavcodec, on every platform alike, with the two libraries it is made of
# -- Highway (its vector code) and Brotli (compressed metadata boxes) -- at the versions that
# release of libjxl pins (its deps.sh), each from its own release. libjxl is BSD 3-clause (with a
# patent grant, PATENTS), Highway Apache 2.0 or BSD 3-clause at one's choice (taken as BSD
# 3-clause), Brotli MIT. A new libjxl: its deps.sh says which of the others.
JXL_VERSION=0.13.0
JXL_SHA=24d18c9af2d1f5a17730b3f8d3f70a5c16e5ac303f5d9d5fe9dc00cf7ca82af2
JXL_URL=https://github.com/libjxl/libjxl/archive/refs/tags/v$JXL_VERSION.tar.gz
HIGHWAY_VERSION=1.2.0
HIGHWAY_SHA=58e9d5d41d6573ad15245ad76aec53a69499ca7480c092d899c4424812ed906f
HIGHWAY_URL=https://github.com/google/highway/releases/download/$HIGHWAY_VERSION/highway-$HIGHWAY_VERSION.tar.gz
BROTLI_VERSION=1.2.1
BROTLI_SHA=98d35d11a78dc453aebb7d10c3748f3f73ff78c8267c0dc697b8631f67bf7e8f
BROTLI_URL=https://github.com/google/brotli/archive/refs/tags/v$BROTLI_VERSION.tar.gz
# skcms, the colour management of libjxl's whole library: **not built and not in FFmpeg** -- the
# decoder alone is built, which has none of it, and FFmpeg hands a picture's profile on as it is.
# Its source is fetched only because libjxl's CMake stops without it (or lcms2) before it builds
# anything; it has no releases, so the commit libjxl pins. BSD 3-clause.
SKCMS_REVISION=96d9171c94b937a1b5f0293de7309ac16311b722
SKCMS_SHA=9bb4b5bba0b7c04f6c2bce9ff713d61e23c9a20c4945161ae16290498ad74627
SKCMS_URL=https://github.com/google/skcms/archive/$SKCMS_REVISION.tar.gz
# AV1 **in still pictures** (AVIF; the owner, 2026-12-03: "Okay, then it add for still picture"):
# dav1d, VideoLAN's decoder, built here from its own release and put inside libavcodec, on every
# platform alike. BSD 2-clause. Films are not played with it (build.sh's head says how that holds).
DAV1D_VERSION=1.5.5
DAV1D_SHA=ca96b1d0ba3f01f55de7231d775892b64994ba061aaeeaaa4f662a390b3abf9e
DAV1D_URL=https://downloads.videolan.org/pub/videolan/dav1d/$DAV1D_VERSION/dav1d-$DAV1D_VERSION.tar.xz
# Meson, which dav1d is built with: a tool of the build alone, run from its own release by the
# machine's python3 (3.10 or later) so that no machine needs one installed, and nothing of it is
# in what is built. Apache 2.0. MESON=<a meson of the machine's> builds with that one instead.
MESON_VERSION=1.12.1
MESON_SHA=ab0a6ca09f8ef70c564c8241fb5a23957886a0b53fb58412b5e07eaf07dba743
MESON_URL=https://github.com/mesonbuild/meson/releases/download/$MESON_VERSION/meson-$MESON_VERSION.tar.gz
# Sound with objects in it, Dolby Atmos and DTS:X (the owner, 2026-12-31: "make sure the ffmpeg in
# spatiand use your library to decode the audio"): Spatiand-sound, the owner's own library, in Rust,
# built here and put inside libavcodec, on every platform alike; patches/ffmpeg/0005 is FFmpeg's side.
# MIT, on crates under Apache 2.0 and MIT (its Cargo.lock names each), and one, dca, for DTS:X, under
# LGPL 2.1 or later, as FFmpeg itself is. A commit of it: a new one is this and its checksum.
SOUND_REVISION=ad34c0e7125a445be6eda56793d1f796ed678ae4
SOUND_SHA=14f3ad4354669659b978294950b8f342d2ebfef42002836a01fd4ad8538a5d5c
SOUND_URL=https://github.com/peprasetya/spatiand-sound/archive/$SOUND_REVISION.tar.gz
# TLS: BoringSSL, for FFmpeg's own https (streaming playlists) and, since 2026-12-29, for every Rust
# program of Spatiand's: one shared file, which third_party/boringssl/build.sh makes. Its source is
# read from the checkout that lies in the tree SpatiMesh is built from on deepmagpie, so that there is one TLS library's
# source and not two; but FFmpeg does not follow what a Chromium pins (the owner, 2026-12-28,
# below): it is built on the newest commit at hand, the same on every platform, and the build's
# stamp names it. The checkout is deepmagpie's for Linux and the Beam Pro, a copy of it on the Mac,
# or SPATIAND_BORINGSSL, another checkout of it. The Deck has no tree: it has a copy of
# deepmagpie's checkout, ~/spatiand-build/boringssl, made again at each month's build:
#   git clone --depth 1 file://<deepmagpie's tree>/third_party/boringssl/src <copy>
#   tar -C <copy> -cf - .git | ssh deck@steamdeck 'rm -rf ~/spatiand-build/boringssl && mkdir -p ~/spatiand-build/boringssl && tar -x -C ~/spatiand-build/boringssl && git -C ~/spatiand-build/boringssl checkout -f HEAD'
# (the same commit, so the same stamp). A new commit there is taken into this tree by one command,
# third_party/boringssl/take-rust.sh: until then nothing is built from it, and it is said why. Read
# only: the tree is never written to. Apache 2.0, as OpenSSL 3 was: FFmpeg is LGPL version 3 (--enable-version3) with it.
# The owner, 2026-12-28: FFmpeg is independent of the Chromium SpatiMesh is on, and is built on
# the newest BoringSSL at hand, the same commit on every platform. The Mac's tree may hold an
# older one than deepmagpie's (it did that day: 3344f50b against a7477f17), so the Mac, like the
# Deck, takes a copy of deepmagpie's checkout when there is one, ~/Developer/spatiand-boringssl,
# made the same way; without it, its tree's. One FFmpeg is in Spatiand.app and SpatiMesh loads
# that one (mac/make-app.sh): built on another commit by a default here, it would not be the
# build SpatiMesh was compiled against (third_party/chromium/mac/ozbuild.sh stages it by stamp).
case "$(uname -s)" in
Darwin) BORINGSSL_SRC=${SPATIAND_BORINGSSL:-$HOME/Developer/spatiand-boringssl}
    [ -n "${SPATIAND_BORINGSSL:-}" ] || [ -d "$BORINGSSL_SRC" ] || BORINGSSL_SRC=$HOME/Developer/spatimesh-mac-chromium/chromium/src/third_party/boringssl/src ;;
*) BORINGSSL_SRC=${SPATIAND_BORINGSSL:-/media/shared/Linux/App/spatimesh-chromium/chromium/src/third_party/boringssl/src}
    [ -n "${SPATIAND_BORINGSSL:-}" ] || [ -d "$BORINGSSL_SRC" ] || BORINGSSL_SRC=$HOME/spatiand-build/boringssl ;;
esac
