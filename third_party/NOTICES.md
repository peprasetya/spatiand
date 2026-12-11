# Third-party software in Spatiand

Spatiand's own code is MIT. It ships, as separate libraries and programs beside its own, the
software below, each under its own licence. This file goes inside every build (on the Mac,
`Spatiand.app/Contents/Resources/licences/`), with the licence texts beside it.

| What | Version | Licence | Where its source is |
|---|---|---|---|
| **FFmpeg** (libavcodec, libavformat, libavutil, libavfilter, libavdevice, libswscale, libswresample) | 9.1 | **LGPL 3.0 or later** (`COPYING.LGPLv3`) | https://ffmpeg.org/releases/ffmpeg-9.1.tar.xz, built by `third_party/ffmpeg/build.sh` (its configure line is there) with the patch in `third_party/ffmpeg/patches/ffmpeg/` (its TLS code on BoringSSL) |
| **BoringSSL** (libssl, libcrypto), inside FFmpeg's libraries, for its https | the revision SpatiMesh's Chromium pins; each build names the commit it was built from (`third_party/ffmpeg/out/<platform>/.version`) | Apache 2.0 (`BoringSSL-LICENSE.txt`) | https://boringssl.googlesource.com/boringssl at the `boringssl_revision` of that Chromium's `DEPS`, with SpatiMesh's own patch to it (`third_party/chromium/patches/sub/boringssl/`): the checkout in SpatiMesh's Chromium tree, built by `third_party/ffmpeg/build.sh` |
| **bzip2** (libbz2), inside libavformat, for Matroska tracks packed with it | 1.0.8 | bzip2's own, BSD-like (`bzip2-LICENSE.txt`) | https://sourceware.org/pub/bzip2/bzip2-1.0.8.tar.gz, built by `third_party/ffmpeg/build.sh` |
| **libjxl**, its decoder (libjxl_dec, libjxl_threads), inside libavcodec, for JPEG XL pictures | 0.13.0 | BSD 3-clause, with a patent grant (`libjxl-LICENSE.txt`, `libjxl-PATENTS.txt`) | https://github.com/libjxl/libjxl/archive/refs/tags/v0.13.0.tar.gz, built by `third_party/ffmpeg/build.sh` |
| **Highway** (libhwy), inside libavcodec, libjxl's vector code | 1.2.0, the one libjxl 0.13.0 pins | Apache 2.0 or BSD 3-clause at one's choice: taken as BSD 3-clause (`highway-LICENSE.txt`) | https://github.com/google/highway/releases/download/1.2.0/highway-1.2.0.tar.gz, built by `third_party/ffmpeg/build.sh` |
| **Brotli**, its decoder (libbrotlidec, libbrotlicommon), inside libavcodec, for libjxl's compressed metadata | 1.2.1, the one libjxl 0.13.0 pins | MIT (`brotli-LICENSE.txt`) | https://github.com/google/brotli/archive/refs/tags/v1.2.1.tar.gz, built by `third_party/ffmpeg/build.sh` |
| **dav1d** (libdav1d), inside libavcodec, for AV1 still pictures (AVIF); no film is played with it | 1.5.5 | BSD 2-clause (`dav1d-LICENSE.txt`) | https://downloads.videolan.org/pub/videolan/dav1d/1.5.5/dav1d-1.5.5.tar.xz, built by `third_party/ffmpeg/build.sh` |
| rsmpeg (Rust bindings to FFmpeg, compiled into the programs) | 0.18.0, patched | MIT | `third_party/rsmpeg/` in Spatiand's repository, with `PATCHES.md` |
| smithay (the compositor library of the room and the host, compiled into the programs) | 0.7.0, patched | MIT | `third_party/smithay/` in Spatiand's repository, with `PATCHES.md` |
| ANGLE (libEGL, libGLESv2) | see `mac/fetch-angle.sh` | BSD 3-clause | https://chromium.googlesource.com/angle/angle |
| libmysofa | 1.3.5 | BSD 3-clause (`mysofa-NOTICE.txt`) | https://github.com/hoene/libmysofa/releases/tag/v1.3.5 |
| rclone (in the storage service, linked in as a Go module, unchanged: no `replace` in `storage/go.mod`) | v1.76.0 | MIT | https://github.com/rclone/rclone/releases/tag/v1.76.0 (the module and its dependencies: `storage/go.mod`, `storage/go.sum`) |

**FFmpeg is LGPL, and linked dynamically**: the FFmpeg libraries in the app are ordinary shared
libraries that can be replaced with a build of one's own of the same version. It is configured
without `--enable-gpl` and without `--enable-nonfree`, and with `--enable-version3` because
BoringSSL, built into its libraries, is under the Apache licence, which is compatible with LGPL 3,
not 2.1. The build refuses to finish if FFmpeg ever comes out GPL or non-free.

## SpatiMesh (third_party/chromium)

SpatiMesh is built from Chromium's source (fetched at build time, not kept here) with the patches
in `third_party/chromium`. Its PDF viewer, with Chromium's PDFium, is also what SpatiLoupe shows
PDFs with, inside its own window: Spatiand carries no PDFium of its own.

| What | Where | Licence | From |
|---|---|---|---|
| **Chromium** | fetched by `third_party/chromium/build.sh` at the pinned version | BSD 3-Clause and the licences of its parts (`chrome://credits` in the built browser) | https://chromium.googlesource.com/chromium/src |
| **Cromite's patches**, taken over at Chromium 153 and carried by this project since | `third_party/chromium/patches/base`, `patches/sub` | **GPL-3.0** (`patches/base/COPYING`) | https://github.com/uazo/cromite, commit 3724efc; it gathers Bromite's and ungoogled-chromium's among its own |
| **eyeo's Chromium SDK** (the ad blocker), inside those patches | same | **GPL-3.0** | https://gitlab.com/eyeo/adblockplus/chromium-sdk |
| **termux-packages' Chromium patches** | `third_party/chromium/android-libc/termux` | Chromium's licence (a package's patches carry the package's licence) | https://github.com/termux/termux-packages, commit 47d0a63 |
| **Noto Sans, Noto Serif, Noto Sans Mono** (SpatiMesh's default faces, carried in its `fonts/`) | `third_party/chromium/fonts` | SIL Open Font Licence 1.1 (`fonts/OFL.txt`) | https://github.com/notofonts/latin-greek-cyrillic, releases NotoSans-v2.015, NotoSerif-v2.015, NotoSansMono-v2.014 |
| **Spatiand's own patches** | `third_party/chromium/patches/0*.patch`, `android-libc/0*.patch`, `mac/` | MIT, as the rest of Spatiand; where one changes a GPL file of the above, that file stays GPL-3.0 | this repository |

**SpatiMesh as built is therefore under the GPL-3.0.** Its complete corresponding source is the
pinned Chromium plus these patches, applied by `third_party/chromium/build.sh`. The ad blocker's
filter lists are fetched by the running browser from their maintainers and are not part of it.
