# Third-party software in Spatiand

Spatiand's own code is MIT. It ships, as separate libraries and programs beside its own, the
software below, each under its own licence. This file goes inside every build (on the Mac,
`Spatiand.app/Contents/Resources/licences/`), with the licence texts beside it.

| What | Version | Licence | Where its source is |
|---|---|---|---|
| **FFmpeg** (libavcodec, libavformat, libavutil, libavfilter, libavdevice, libswscale, libswresample) | 9.1 | **LGPL 3.0 or later** (`COPYING.LGPLv3`) | https://ffmpeg.org/releases/ffmpeg-9.1.tar.xz, built by `third_party/ffmpeg/build.sh` (its configure line is there) with the patches in `third_party/ffmpeg/patches/ffmpeg/` (its TLS code on BoringSSL; two changes of FFmpeg's own, newer than 9.1, to its streaming playlists; its random bytes from the kernel, not from the TLS library) |
| **BoringSSL** (libssl, libcrypto), as one shared library, `libspatiand_boringssl_<commit>`: the TLS and the cryptography of every Rust program of Spatiand's, and FFmpeg's https. Its names have a prefix (`BORINGSSL_PREFIX`), its code is unchanged | the revision SpatiMesh's Chromium pins, with SpatiMesh's own patch to it; the file's name and `third_party/boringssl/rust/COMMIT` say which commit | Apache 2.0 (`BoringSSL-LICENSE.txt`) | https://boringssl.googlesource.com/boringssl at the `boringssl_revision` of that Chromium's `DEPS`, with `third_party/chromium/patches/sub/boringssl/`: the checkout in SpatiMesh's Chromium tree, built by `third_party/boringssl/build.sh` |
| BoringSSL's own Rust crates (bssl-sys, bssl-crypto, bssl-rustls-adapters), compiled into the programs | the same commit | Apache 2.0 | `third_party/boringssl/rust/` in Spatiand's repository, from that checkout's `rust/`; its README says what differs |
| **bzip2** (libbz2), inside libavformat, for Matroska tracks packed with it | 1.0.8 | bzip2's own, BSD-like (`bzip2-LICENSE.txt`) | https://sourceware.org/pub/bzip2/bzip2-1.0.8.tar.gz, built by `third_party/ffmpeg/build.sh` |
| **libjxl**, its decoder (libjxl_dec, libjxl_threads), inside libavcodec, for JPEG XL pictures | 0.13.0 | BSD 3-clause, with a patent grant (`libjxl-LICENSE.txt`, `libjxl-PATENTS.txt`) | https://github.com/libjxl/libjxl/archive/refs/tags/v0.13.0.tar.gz, built by `third_party/ffmpeg/build.sh` |
| **Highway** (libhwy), inside libavcodec, libjxl's vector code | 1.2.0, the one libjxl 0.13.0 pins | Apache 2.0 or BSD 3-clause at one's choice: taken as BSD 3-clause (`highway-LICENSE.txt`) | https://github.com/google/highway/releases/download/1.2.0/highway-1.2.0.tar.gz, built by `third_party/ffmpeg/build.sh` |
| **Brotli**, its decoder (libbrotlidec, libbrotlicommon), inside libavcodec, for libjxl's compressed metadata | 1.2.1, the one libjxl 0.13.0 pins | MIT (`brotli-LICENSE.txt`) | https://github.com/google/brotli/archive/refs/tags/v1.2.1.tar.gz, built by `third_party/ffmpeg/build.sh` |
| **dav1d** (libdav1d), inside libavcodec, for AV1 still pictures (AVIF); no film is played with it | 1.5.5 | BSD 2-clause (`dav1d-LICENSE.txt`) | https://downloads.videolan.org/pub/videolan/dav1d/1.5.5/dav1d-1.5.5.tar.xz, built by `third_party/ffmpeg/build.sh` |
| **Spatiand-sound**, inside libavcodec, for Dolby Atmos and DTS:X, with the Rust crates it is made of (`Cargo.lock` there names each) | `6149990d` | MIT; its crates MIT and Apache 2.0, and dca, for DTS:X, LGPL 2.1 or later (`spatiand-sound-LICENSES.txt`) | https://github.com/peprasetya/spatiand-sound, built by `third_party/ffmpeg/build.sh` |
| rsmpeg (Rust bindings to FFmpeg, compiled into the programs) | 0.18.0, patched | MIT | `third_party/rsmpeg/` in Spatiand's repository, with `PATCHES.md` |
| smithay (the compositor library of the room and the host, compiled into the programs) | 0.7.0, patched | MIT | `third_party/smithay/` in Spatiand's repository, with `PATCHES.md` |
| ANGLE (libEGL, libGLESv2; the Mac's room and SpatiMesh load the same two files) | the revision of the Chromium SpatiMesh is built on (`strings libGLESv2.dylib` names it after `git hash:`), with one small change, `third_party/chromium/mac/wip/angle.patch` in Spatiand's repository | BSD 3-clause | https://chromium.googlesource.com/angle/angle |
| libmysofa | 1.3.5 | BSD 3-clause (`mysofa-NOTICE.txt`) | https://github.com/hoene/libmysofa/releases/tag/v1.3.5 |
| rclone (in the storage service, linked in as a Go module, unchanged: no `replace` in `storage/go.mod`) | v1.76.0 | MIT | https://github.com/rclone/rclone/releases/tag/v1.76.0 (the module and its dependencies: `storage/go.mod`, `storage/go.sum`) |
| ufbx (the FBX reader, compiled into the programs: SpatiLoupe's motion view, the room) | 0.24.0, unchanged | MIT or public domain at one's choice: taken as MIT (its text below) | `third_party/ufbx/` in Spatiand's repository, from https://github.com/ufbx/ufbx/archive/refs/tags/v0.24.0.tar.gz (`ufbx.c`, `ufbx.h`, `LICENSE`) |
| SCOWL's American English word list, as Debian's `wamerican` packages it (`/usr/share/dict/american-english`), compiled into the programs as a Bloom filter of its words of letters only (`crates/spatiand-voice/data/ordinary-en.bloom`): dictation's glossary tells a coined name from an ordinary word by it | wamerican 2020.12.07 (SCOWL's lists of sizes 10 to 50) | SCOWL's own, permissive; the notices of its parts below | http://wordlist.sourceforge.net/ (Debian's `wamerican` package); the filter is made by `tools/gen-ordinary-words.py` |

**FFmpeg is LGPL, and linked dynamically**: the FFmpeg libraries in the app are ordinary shared
libraries that can be replaced with a build of one's own of the same version. It is configured
without `--enable-gpl` and without `--enable-nonfree`, and with `--enable-version3` because
BoringSSL, which it does https with, is under the Apache licence, which is compatible with LGPL 3,
not 2.1. The build refuses to finish if FFmpeg ever comes out GPL or non-free.

## The English word list (SCOWL)

The filter in `crates/spatiand-voice/data/ordinary-en.bloom` is made from Debian's `wamerican`
(SCOWL, Spell Checker Oriented Word Lists, by Kevin Atkinson): its lists of sizes 10 to 50, as
`/usr/share/doc/wamerican/wamerican.scowl-word-lists-used` names them, of which only the words of
letters only are taken (so none of the accented forms SCOWL took from UKACD, whose words are in
its size 80 and up, not here). The notices below are those of
`/usr/share/doc/wamerican/copyright` for the parts in those lists, verbatim; the parts it says
are in the public domain (Moby Words II, Brian Kelk's "UK English Wordlist with Frequency
Classification", the 12Dicts package and its Supplement, the 1990 Census names, the Jargon File
word lists) need none.

```
The collective work is Copyright 2000-2011 by Kevin Atkinson as well
as any of the copyrights mentioned below:

  Copyright 2000-2011 by Kevin Atkinson

  Permission to use, copy, modify, distribute and sell these word
  lists, the associated scripts, the output created from the scripts,
  and its documentation for any purpose is hereby granted without fee,
  provided that the above copyright notice appears in all copies and
  that both that copyright notice and this permission notice appear in
  supporting documentation. Kevin Atkinson makes no representations
  about the suitability of this array for any purpose. It is provided
  "as is" without express or implied warranty.
```

The inflections added at its size 35 were made with WordNet:

```
  This software and database is being provided to you, the LICENSEE,
  by Princeton University under the following license.  By obtaining,
  using and/or copying this software and database, you agree that you
  have read, understood, and will comply with these terms and
  conditions.:

  Permission to use, copy, modify and distribute this software and
  database and its documentation for any purpose and without fee or
  royalty is hereby granted, provided that you agree to comply with
  the following copyright notice and statements, including the
  disclaimer, and that the same appear on ALL copies of the software,
  database and documentation, including modifications that you make
  for internal use or for distribution.

  WordNet 1.6 Copyright 1997 by Princeton University.  All rights
  reserved.

  THIS SOFTWARE AND DATABASE IS PROVIDED "AS IS" AND PRINCETON
  UNIVERSITY MAKES NO REPRESENTATIONS OR WARRANTIES, EXPRESS OR
  IMPLIED.  BY WAY OF EXAMPLE, BUT NOT LIMITATION, PRINCETON
  UNIVERSITY MAKES NO REPRESENTATIONS OR WARRANTIES OF MERCHANT-
  ABILITY OR FITNESS FOR ANY PARTICULAR PURPOSE OR THAT THE USE OF THE
  LICENSED SOFTWARE, DATABASE OR DOCUMENTATION WILL NOT INFRINGE ANY
  THIRD PARTY PATENTS, COPYRIGHTS, TRADEMARKS OR OTHER RIGHTS.

  The name of Princeton University or Princeton may not be used in
  advertising or publicity pertaining to distribution of the software
  and/or database.  Title to copyright in this software, database and
  any associated documentation shall at all times remain with
  Princeton University and LICENSEE agrees to preserve same.
```

The American list is made with SCOWL's VARCON, from word lists of the Ispell distribution:

```
  Copyright 1993, Geoff Kuenning, Granada Hills, CA
  All rights reserved.

  Redistribution and use in source and binary forms, with or without
  modification, are permitted provided that the following conditions
  are met:

  1. Redistributions of source code must retain the above copyright
     notice, this list of conditions and the following disclaimer.
  2. Redistributions in binary form must reproduce the above copyright
     notice, this list of conditions and the following disclaimer in the
     documentation and/or other materials provided with the distribution.
  3. All modifications to the source code must be clearly marked as
     such.  Binary redistributions based on modified source code
     must be clearly marked as modified versions in the documentation
     and/or other materials provided with the distribution.
  (clause 4 removed with permission from Geoff Kuenning)
  5. The name of Geoff Kuenning may not be used to endorse or promote
     products derived from this software without specific prior
     written permission.

  THIS SOFTWARE IS PROVIDED BY GEOFF KUENNING AND CONTRIBUTORS ``AS
  IS'' AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
  LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS
  FOR A PARTICULAR PURPOSE ARE DISCLAIMED.  IN NO EVENT SHALL GEOFF
  KUENNING OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT,
  INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING,
  BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES;
  LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
  CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT
  LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN
  ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE
  POSSIBILITY OF SUCH DAMAGE.
```

The filter is a modified form of the list (its words lower-cased, hashed into bits): so marked
here, as clause 3 asks.

## ufbx

ufbx is compiled into the programs that read FBX files. Its author offers it under the MIT licence
or as public domain; it is taken here under the MIT licence:

```
Copyright (c) 2020 Samuli Raivio
Permission is hereby granted, free of charge, to any person obtaining a copy of
this software and associated documentation files (the "Software"), to deal in
the Software without restriction, including without limitation the rights to
use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies
of the Software, and to permit persons to whom the Software is furnished to do
so, subject to the following conditions:
The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.
THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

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
