#!/bin/sh
# Builds the id.prasetya.spatiand APK with the SDK's build-tools and cargo-ndk: no Gradle.
#
#   android/build.sh            build android/spatiand.apk
#   android/build.sh install    ...and install it on the device adb is talking to
#
# The Rust half is crates/spatiand-android, built with the rustup toolchain in ~/.cargo/bin
# (Homebrew's rust has no Android targets). Java libraries come from libs/fetch.sh. The NDK for
# every native piece is named once, in ndk.sh (SPATIAND_NDK to build with another). What is made --
# the APK and what it is put together from -- is written here, or in the folder SPATIAND_ANDROID_OUT
# names; Rust's in the tree's target, or in CARGO_TARGET_DIR.
set -eu
cd "$(dirname "$0")"
# The SDK where Android Studio puts it: ~/Library/Android/sdk on a Mac, ~/Android/Sdk on Linux.
SDK=${ANDROID_HOME:-$(case "$(uname -s)" in (Darwin) echo "$HOME/Library/Android/sdk" ;; (*) echo "$HOME/Android/Sdk" ;; esac)}
BT=$SDK/build-tools/37.0.0
# Compiled against the newest Android's API; the app still targets 34 (AndroidManifest.xml).
JAR=$SDK/platforms/android-37.2/android.jar
# The NDK, named once for every Android build: ndk.sh.
. ./ndk.sh
NDK=$SPATIAND_NDK
# The NDK's tools are in a folder named for the machine building: a Mac's or Linux's.
HOST_TAG=$(case "$(uname -s)" in (Darwin) echo darwin-x86_64 ;; (*) echo linux-x86_64 ;; esac)
PLACE=${SPATIAND_ANDROID_OUT:-.}
mkdir -p "$PLACE"
OUT=${SPATIAND_ANDROID_OUT:+$SPATIAND_ANDROID_OUT/}build
APK=$PLACE/spatiand.apk
TARGET=${CARGO_TARGET_DIR:-$(cd .. && pwd)/target}

# FFmpeg as Spatiand ships it on every platform (third_party/ffmpeg), built here once for Android with
# MediaCodec in it; and in its folder the one shared BoringSSL (third_party/boringssl), which every
# Rust program below is built with and loads.
../third_party/ffmpeg/build.sh android
FF=$(cd "${SPATIAND_FFMPEG_WORK:-../third_party/ffmpeg}/out/android" && pwd)
export SPATIAND_BORINGSSL_OUT=$FF/boringssl
[ "$(uname -s)" = Darwin ] && export LIBCLANG_PATH=${LIBCLANG_PATH:-/Library/Developer/CommandLineTools/usr/lib}

# --- Rust ---
# The compositor's keyboard needs libxkbcommon, which Android has not got: built here, once.
xkbcommon/build.sh
PATH=$HOME/.cargo/bin:$PATH ANDROID_NDK_HOME=$NDK \
    RUSTFLAGS="-L native=$(pwd)/xkbcommon/out" \
    cargo ndk -t arm64-v8a -P 34 -o "$PLACE/jniLibs" build --release -p spatiand-android

# Spatiand's own applications (docs/spatiand-apps.md): programs of their own, carried in the
# APK's library folder as lib<name>.so -- the only name Android extracts there -- and started
# by the compositor (crates/spatiand/src/own.rs). Four decode with FFmpeg; SpatiLoupe's PDFs are
# shown by SpatiMesh's viewer, in SpatiLoupe's window; SpatiShelf reaches remotes through the storage service, which is Go and built for Android from this Mac.
# bindgen's clang (FFmpeg's bindings) is told the API, as cargo-ndk's -P: since r30 the NDK's headers
# refuse a target without one ("Unversioned target triples are not supported"), and cargo-ndk 4.1.2
# gives bindgen only the sysroot, in BINDGEN_EXTRA_CLANG_ARGS_aarch64_linux_android. bindgen reads
# the name with the target's dashes before that one, so this is cargo-ndk's own plus the API.
SYSROOT=$NDK/toolchains/llvm/prebuilt/$HOST_TAG/sysroot
PATH=$HOME/.cargo/bin:$PATH ANDROID_NDK_HOME=$NDK \
    FFMPEG_INCLUDE_DIR=$FF/include FFMPEG_LIBS_DIR=$FF/lib FFMPEG_LINK_MODE=dynamic \
    RUSTFLAGS="-L native=$(pwd)/xkbcommon/out -L native=$FF/lib -C link-arg=-lc++abi" \
    env "BINDGEN_EXTRA_CLANG_ARGS_aarch64-linux-android=--target=aarch64-linux-android34 --sysroot=$SYSROOT -I$SYSROOT/usr/include/aarch64-linux-android" \
    cargo ndk -t arm64-v8a -P 34 build --release -p spatireel -p spatiloupe -p spatiquill -p spatishelf -p spatipal -p spatikey -p spatiand-choose
mkdir -p "$OUT-storage"
STORAGE=$(cd "$OUT-storage" && pwd)
# Go where these machines keep it, for a build started from a shell that has not read a profile.
for d in "$HOME/Developer/go/bin" "$HOME/.local/go/bin" /usr/local/go/bin; do
    [ -x "$d/go" ] && PATH="$d:$PATH"
done
if command -v go >/dev/null; then
    ../storage/build.sh android "$STORAGE/libspatiand-storage.so"
elif [ -n "${SPATIAND_WITHOUT_STORAGE:-}" ]; then
    rm -f "$STORAGE/libspatiand-storage.so"
    echo "warning: built without the storage service, as asked (no remotes)"
else
    # Without Go the APK took whatever an earlier build had left there, or nothing.
    echo "no Go on the PATH for the storage service; SPATIAND_WITHOUT_STORAGE=1 builds without it" >&2
    exit 1
fi

# The measured head for spatial sound: libmysofa and its dataset. See mysofa/build.sh.
mysofa/build.sh

# Smithay opens EGL as libEGL.so.1; this is that name for Android's: see eglshim/eglshim.c.
eglshim/build.sh

# --- Java ---
libs/fetch.sh
CLASSPATH=$(ls libs/*.jar 2>/dev/null | tr '\n' ':')
rm -rf $OUT && mkdir -p $OUT/classes $OUT/dex $OUT/apk/lib/arm64-v8a $OUT/assets
# The keyboard layouts, unpacked into the app's files on first start.
cp -R xkbcommon/out/xkb $OUT/assets/xkb
cp mysofa/out/default.sofa $OUT/assets/
# The two icons the launcher asks an icon theme for -- this machine's and another computer's --
# which Android has no theme to give: the Mac's (mac/icons), unpacked where the room looks.
cp -R ../mac/icons $OUT/assets/icons
# What the licences ask to go with the libraries (third_party/NOTICES.md).
. ../third_party/ffmpeg/versions.sh
mkdir -p $OUT/assets/licences
cp ../third_party/NOTICES.md $OUT/assets/licences/
cp "$FF/../../src/ffmpeg-$FFMPEG_VERSION/COPYING.LGPLv3" $OUT/assets/licences/
cp "$FF/share/boringssl/LICENSE" $OUT/assets/licences/BoringSSL-LICENSE.txt
cp "$FF/share/bzip2/LICENSE" $OUT/assets/licences/bzip2-LICENSE.txt
cp "$FF/share/libjxl/LICENSE" $OUT/assets/licences/libjxl-LICENSE.txt
cp "$FF/share/libjxl/PATENTS" $OUT/assets/licences/libjxl-PATENTS.txt
cp "$FF/share/highway/LICENSE" $OUT/assets/licences/highway-LICENSE.txt
cp "$FF/share/brotli/LICENSE" $OUT/assets/licences/brotli-LICENSE.txt
cp "$FF/share/dav1d/LICENSE" $OUT/assets/licences/dav1d-LICENSE.txt
cp "$FF/share/spatiand-sound/LICENSES.txt" $OUT/assets/licences/spatiand-sound-LICENSES.txt
# SpatiMesh as on the Deck: Chromium's Linux browser built for Android's libc (third_party/chromium,
# CHROMIUM_TARGET=android, its package step: spatimesh-android.tar.gz, unpacked), when it has been.
# Its resources and launcher go in the assets, for the app to unpack (MainActivity.unpackSpatiMesh);
# the program and its own libraries go in beside the others, below. Without it, the APK has no
# web browser.
CR=${SPATIAND_CHROMIUM_ANDROID:-$HOME/Developer/spatimesh-android}
# Or where deepmagpie builds it, beside this repository (third_party/chromium/build.sh, its package step;
# the work folder of the Chromium in use, 159).
[ -f "$CR/spatimesh" ] || [ -n "${SPATIAND_CHROMIUM_ANDROID:-}" ] || CR=$(cd ../.. && pwd)/spatimesh-chromium/android/package/spatimesh-android
if [ -f "$CR/spatimesh" ]; then
    mkdir -p $OUT/assets/spatimesh-chromium/locales
    cp "$CR"/*.pak "$CR/icudtl.dat" "$CR/snapshot_blob.bin" $OUT/assets/spatimesh-chromium/
    # The locales alone, not the build's notes on them (.pak.info).
    cp "$CR"/locales/*.pak $OUT/assets/spatimesh-chromium/locales/
    # Chromium's hyphenation dictionaries and a page's default faces with their licence, as the
    # Deck's package has them (third_party/chromium/build.sh, its package step).
    for d in hyphen-data fonts; do
        if [ -d "$CR/$d" ]; then mkdir -p $OUT/assets/spatimesh-chromium/$d && cp "$CR/$d"/* $OUT/assets/spatimesh-chromium/$d/; fi
    done
    cp ../third_party/chromium/run-android.sh $OUT/assets/spatimesh-chromium/run.sh
    # Its own fonts.conf, set up as a desktop's is (third_party/chromium/android-fonts.conf).
    cp ../third_party/chromium/android-fonts.conf $OUT/assets/spatimesh-chromium/fonts.conf
    # What this is, so that the app unpacks it again when it changes. Not a dotfile: aapt2 leaves
    # those out of the assets. The program, its launcher and its fonts.conf: a stamp of the program
    # alone left a change to run.sh unpacked never (2026-11-09, --disable-partial-raster).
    sum() { md5 -q "$1" 2>/dev/null || md5sum "$1" | cut -d' ' -f1; }
    echo "$(cat "$CR/RELEASE" 2>/dev/null) $(sum "$CR/spatimesh") $(sum $OUT/assets/spatimesh-chromium/run.sh) $(sum $OUT/assets/spatimesh-chromium/fonts.conf)" \
        > $OUT/assets/spatimesh-chromium/version
else
    echo "warning: no SpatiMesh Chromium for Android at $CR; the APK is made without a web browser"
fi
$BT/aapt2 compile --dir res -o $OUT/res.zip
# Which build this is, where Android's Settings shows an app's version (and a report of a fault
# can say it): the day, as a release is named, and the commit. SPATIAND_VERSION names another day
# (a release made from an earlier commit). The number only ever has to not go down.
VERSION_DAY="${SPATIAND_VERSION:-$(date +%Y-%m-%d)}"
VERSION_COMMIT="$(git -C .. rev-parse --short HEAD 2>/dev/null || true)"
# Debuggable -- run-as into the app's own files, adb backup of them, a debugger -- only as a
# development build, debug-signed. A release (SPATIAND_RELEASE_KEY, below) is not: on a phone with
# adb, anyone could otherwise copy out what the app keeps to itself (the storage service's token,
# the identity and adb keys, rclone's tokens for the remotes).
DEBUGGABLE=--debug-mode
[ -n "${SPATIAND_RELEASE_KEY:-}" ] && DEBUGGABLE=
$BT/aapt2 link -I $JAR --manifest AndroidManifest.xml -A $OUT/assets -o $OUT/base.apk $DEBUGGABLE \
    --version-code "$(echo "$VERSION_DAY" | tr -d -)" --version-name "$VERSION_DAY${VERSION_COMMIT:+ ($VERSION_COMMIT)}" $OUT/res.zip
javac --release 17 -Xlint:-options -classpath "$JAR:$CLASSPATH" -d $OUT/classes $(find src -name '*.java')
$BT/d8 --release --min-api 34 --lib $JAR --output $OUT/dex $(find $OUT/classes -name '*.class')

# --- the APK ---
cp "$PLACE/jniLibs/arm64-v8a/libspatiand.so" eglshim/out/libeglshim.so mysofa/out/libmysofa.so $OUT/apk/lib/arm64-v8a/
for own in spatireel spatiloupe spatiquill spatishelf spatipal spatikey; do
    cp "$TARGET/aarch64-linux-android/release/$own" $OUT/apk/lib/arm64-v8a/lib$own.so
done
# The file chooser SpatiMesh's Chromium asks (crates/spatiand-choose): not one of the launcher's.
cp "$TARGET/aarch64-linux-android/release/spatiand-choose" $OUT/apk/lib/arm64-v8a/libspatiand-choose.so
# Not libavdevice: nothing here loads it (rsmpeg links it, and the linker leaves it out).
for lib in avcodec avfilter avformat avutil swresample swscale; do
    cp "$FF/lib/lib$lib.so" $OUT/apk/lib/arm64-v8a/
done
# The shared BoringSSL, by the one name it is loaded by.
cp "$FF"/boringssl/lib/libspatiand_boringssl_*.so $OUT/apk/lib/arm64-v8a/
[ -f "$STORAGE/libspatiand-storage.so" ] && cp "$STORAGE/libspatiand-storage.so" $OUT/apk/lib/arm64-v8a/
if [ -f "$CR/spatimesh" ]; then
    cp "$CR/spatimesh" $OUT/apk/lib/arm64-v8a/libspatimesh_chromium.so
    # Its own libraries: NSS, NSPR, libffi and SQLite (third_party/chromium/android-libc/deps.sh),
    # xkbcommon (the compositor's, xkbcommon/build.sh, shared) and Chromium's minigbm; and its crash
    # handler, a program. FFmpeg it shares with the rest of the APK. Of NSS not libssl3 (Chromium's
    # TLS is BoringSSL) nor libfreebl3 (libsoftokn3 opens libfreeblpriv3): nothing loads those two.
    for lib in nspr4 plc4 plds4 nss3 nssutil3 smime3 softokn3 freeblpriv3 nssckbi ffi sqlite3 xkbcommon minigbm spatimesh_crashpad; do
        cp "$CR/lib$lib.so" $OUT/apk/lib/arm64-v8a/
    done
fi
# One copy of every library, SpatiMesh on Spatiand's FFmpeg, and nothing that nobody loads. The two
# named are loaded by Java (Native.java).
export READELF=$NDK/toolchains/llvm/prebuilt/$HOST_TAG/bin/llvm-readelf
sh ../tools/check-carried-libraries.sh $OUT/apk/lib/arm64-v8a libspatiand.so libeglshim.so
# And one TLS library for the Rust programs and FFmpeg: that one.
(cd $OUT/apk/lib/arm64-v8a && sh "$OLDPWD/../tools/check-own-tls.sh" libspatiand.so libspatireel.so libspatiloupe.so libspatiquill.so \
    libspatishelf.so libspatipal.so libspatikey.so libspatiand-choose.so libav*.so libsw*.so)
cp $OUT/dex/classes.dex $OUT/apk/
(cd $OUT/apk && zip -qr ../base.apk classes.dex lib)
$BT/zipalign -f -p 4 $OUT/base.apk $OUT/aligned.apk
# Signed with the debug key Android Studio makes; made here the same way where there is none
# (a machine that never had Android Studio, such as CI).
if [ ! -f "$HOME/.android/debug.keystore" ]; then
    mkdir -p "$HOME/.android"
    keytool -genkeypair -keystore "$HOME/.android/debug.keystore" -storepass android -keypass android \
        -alias androiddebugkey -dname "CN=Android Debug,O=Android,C=US" -keyalg RSA -keysize 2048 -validity 10000 >/dev/null
fi
# A release for others (`SPATIAND_RELEASE_KEY=<keystore>`, its password in the file
# `SPATIAND_RELEASE_KEY_PASS`, by default `.spatiand-release-pass` beside it) is signed with the
# project's release key instead: every later release must be signed with the same key, or a phone
# that has one installed refuses the update. Development builds keep the debug key, so a phone that
# runs them is not made to uninstall.
if [ -n "${SPATIAND_RELEASE_KEY:-}" ]; then
    pass=${SPATIAND_RELEASE_KEY_PASS:-$(dirname "$SPATIAND_RELEASE_KEY")/.spatiand-release-pass}
    [ -f "$SPATIAND_RELEASE_KEY" ] && [ -f "$pass" ] || { echo "!! no release key at $SPATIAND_RELEASE_KEY (or its password at $pass)" >&2; exit 1; }
    $BT/apksigner sign --ks "$SPATIAND_RELEASE_KEY" --ks-pass "file:$pass" \
        --out "$APK" $OUT/aligned.apk
    $BT/apksigner verify "$APK"
else
    $BT/apksigner sign --ks "$HOME/.android/debug.keystore" --ks-pass pass:android \
        --out "$APK" $OUT/aligned.apk 2>/dev/null
fi
echo "built $(cd "$PLACE" && pwd)/spatiand.apk"

if [ "${1:-}" = install ]; then
    adb ${ANDROID_SERIAL:+-s "$ANDROID_SERIAL"} install -r "$APK"
fi
