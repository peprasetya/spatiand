#!/bin/sh
# Build Spatiand.app: a menu-bar app with no Dock icon, ad-hoc signed so it runs on this Mac.
# The result is ./Spatiand.app. Not notarised, so it is for this Mac, not for handing out.
set -e
cd "$(dirname "$0")"
# Built once (and again for a new release, third_party/xkbcommon/source.sh): it returns at once.
xkbcommon/build.sh
# The ANGLE a room run from this checkout loads (the snapshot room); the app's comes with SpatiMesh.
./fetch-angle.sh || echo "note: no ANGLE in vendor/angle; a room run from this checkout will find none"
# The FFmpeg the app carries (third_party/ffmpeg: the same version on every platform, LGPL), and with it,
# in its folder, the one shared BoringSSL (third_party/boringssl), which every Rust program is built with,
# the room below among them, and loads.
../third_party/ffmpeg/build.sh mac
FFMPEG=$(cd ../third_party/ffmpeg/out/mac && pwd)
export SPATIAND_BORINGSSL_OUT="$FFMPEG/boringssl"
# bindgen, which makes the bindings to both, wants to be told where libclang is.
export LIBCLANG_PATH="${LIBCLANG_PATH:-/Library/Developer/CommandLineTools/usr/lib}"
(cd ../crates/spatiand-mac && MACOSX_DEPLOYMENT_TARGET=14.0 cargo build --release)
rm -f .build/release/Spatiand
SPATIAND_CORE=release swift build -c release
# Put together in a scratch folder and installed at ~/Applications afterwards. ~/Documents is
# synced by iCloud, which puts attributes on every file that a signature refuses, and an app that
# lives at a fixed place outside it is also what macOS wants for a permission it is to remember.
stage=$(mktemp -d)
app="$stage/Spatiand.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS"
cp .build/release/Spatiand "$app/Contents/MacOS/Spatiand"
# Spatiand's own applications, each a program beside the app's, which is where the launcher
# looks for them (crates/spatiand/src/own.rs). SpatiReel, SpatiLoupe and SpatiShelf (and SpatiMesh,
# below, through its framework) link **the FFmpeg the app carries**, not one the Mac happens to have:
# it is in Contents/Frameworks, found by the programs' own search path (.cargo/config.toml). Each is
# built on its own, so that one that does not build leaves the others.
mkdir -p "$app/Contents/Frameworks"
for lib in "$FFMPEG"/lib/lib*.[0-9]*.dylib; do
  case "$lib" in *.*.*.*.dylib) continue ;; esac   # libavcodec.63.dylib, not libavcodec.63.1.102.dylib
  cp "$lib" "$app/Contents/Frameworks/"
done
# The one BoringSSL, by the name it is loaded by: the room's, the applications', FFmpeg's.
cp "$FFMPEG"/boringssl/lib/libspatiand_boringssl_*.dylib "$app/Contents/Frameworks/"
# And what the licences ask to go with them.
mkdir -p "$app/Contents/Resources/licences"
cp ../third_party/NOTICES.md "$app/Contents/Resources/licences/"
. ../third_party/ffmpeg/versions.sh
cp "../third_party/ffmpeg/src/ffmpeg-$FFMPEG_VERSION/COPYING.LGPLv3" "$app/Contents/Resources/licences/"
cp "$FFMPEG/share/boringssl/LICENSE" "$app/Contents/Resources/licences/BoringSSL-LICENSE.txt"
cp "$FFMPEG/share/bzip2/LICENSE" "$app/Contents/Resources/licences/bzip2-LICENSE.txt"
cp "$FFMPEG/share/libjxl/LICENSE" "$app/Contents/Resources/licences/libjxl-LICENSE.txt"
cp "$FFMPEG/share/libjxl/PATENTS" "$app/Contents/Resources/licences/libjxl-PATENTS.txt"
cp "$FFMPEG/share/highway/LICENSE" "$app/Contents/Resources/licences/highway-LICENSE.txt"
cp "$FFMPEG/share/brotli/LICENSE" "$app/Contents/Resources/licences/brotli-LICENSE.txt"
cp "$FFMPEG/share/dav1d/LICENSE" "$app/Contents/Resources/licences/dav1d-LICENSE.txt"
cp "$FFMPEG/share/spatiand-sound/LICENSES.txt" "$app/Contents/Resources/licences/spatiand-sound-LICENSES.txt"
cp Resources/hrtf/NOTICE.txt "$app/Contents/Resources/licences/mysofa-NOTICE.txt" 2>/dev/null || true
OWN="spatireel spatiloupe spatiquill spatishelf spatipal spatikey spatiand-choose"
for own in $OWN; do
  if (cd .. && FFMPEG_PKG_CONFIG_PATH="$FFMPEG/lib/pkgconfig" \
      MACOSX_DEPLOYMENT_TARGET=14.0 cargo build --release -p "$own"); then
    cp "../target/release/$own" "$app/Contents/MacOS/$own"
  else
    # An app without one of its programs looks whole and lacks it (as one lacked the storage
    # service, 2026-11-14): stop, unless asked to go on without them.
    if [ -n "${SPATIAND_PARTIAL_APP:-}" ]; then
      echo "warning: $own did not build; the app is made without it, as asked"
    else
      echo "$own did not build; SPATIAND_PARTIAL_APP=1 makes the app without it" >&2
      exit 1
    fi
  fi
done
# SpatiKey's second program, built with it: the host Chrome and Firefox start for the SpatiKey
# extension (native messaging), named by the host manifests tools/spatikey-browsers.sh writes.
if [ -f "$app/Contents/MacOS/spatikey" ] && [ -f ../target/release/spatikey-host ]; then
  cp ../target/release/spatikey-host "$app/Contents/MacOS/spatikey-host"
  OWN="$OWN spatikey-host"
fi
# The storage service the applications reach remotes through: Go, with rclone linked in.
# Go where these machines keep it, for a build started from a shell that has not read a profile.
for d in "$HOME/Developer/go/bin" "$HOME/.local/go/bin" /usr/local/go/bin; do
    [ -x "$d/go" ] && PATH="$d:$PATH"
done
if command -v go >/dev/null && ../storage/build.sh mac "$app/Contents/MacOS/spatiand-storage"; then
  OWN="$OWN spatiand-storage"
elif [ -n "${SPATIAND_WITHOUT_STORAGE:-}" ]; then
  echo "warning: built without the storage service, as asked; remotes will not be reachable"
else
  # An app without it looks whole and reaches no remote (2026-11-14: one was installed so).
  echo "the storage service did not build (is Go on the PATH?); SPATIAND_WITHOUT_STORAGE=1 builds without it" >&2
  exit 1
fi
# The measured head: the library that reads SOFA files and the dataset (built once; see tools/build-hrtf.sh).
./tools/build-hrtf.sh || echo "warning: no measured head; sound will be placed by the parametric one"
if [ -f Resources/hrtf/libmysofa.1.dylib ]; then
  mkdir -p "$app/Contents/Frameworks" "$app/Contents/Resources"
  cp Resources/hrtf/libmysofa.1.dylib "$app/Contents/Frameworks/"
  cp Resources/hrtf/default.sofa Resources/hrtf/NOTICE.txt "$app/Contents/Resources/"
fi
# The buddy's microphone as a sound device of this Mac's, for a Deck or a Beam Pro using this
# Mac (microphone/SpatiandMicrophone.c): the driver, carried in the app. It does nothing there;
# it is copied to /Library/Audio/Plug-Ins/HAL only when the owner says so in the settings
# (HostMicrophone.swift), with this Mac's password.
if microphone/build.sh; then
  mkdir -p "$app/Contents/Resources"
  ditto --noextattr --norsrc microphone/out/SpatiandMicrophone.driver "$app/Contents/Resources/SpatiandMicrophone.driver"
else
  echo "warning: the microphone device did not build; applications on this Mac will hear nothing of a device's buddy"
fi
# And a sound output of this Mac's that plays nowhere, for what is to be heard on the device only
# (speakers/build.sh): a driver of its own, carried and installed the same way (HostSpeakers.swift).
if speakers/build.sh; then
  mkdir -p "$app/Contents/Resources"
  ditto --noextattr --norsrc speakers/out/SpatiandSpeakers.driver "$app/Contents/Resources/SpatiandSpeakers.driver"
else
  echo "warning: the speakers device did not build; this Mac cannot be silent while a device hears it"
fi
# What the compositor types with: the keyboard layouts libxkbcommon reads. (What it draws with,
# ANGLE, comes with SpatiMesh, below.)
mkdir -p "$app/Contents/Frameworks" "$app/Contents/Resources"
cp -R xkbcommon/out/xkb "$app/Contents/Resources/xkb"
cp Resources/Spatiand.icns "$app/Contents/Resources/Spatiand.icns"
# What the launcher shows for this Mac and for another computer: looked up as a Linux desktop
# would look them up, in a theme of the app's own.
cp -R icons "$app/Contents/Resources/icons"
# SpatiMesh: the Deck's Chromium, its Linux UI built for this Mac (docs/spatimesh-mac-port.md,
# out/mac-ozone; FFmpeg already in its framework's Libraries, third_party/chromium/
# mac/ozbuild.sh). Carried in Contents/Helpers, where the room finds it and starts it as the
# Deck's room starts its own (crates/spatiand/src/own.rs). Taken from SPATIAND_SPATIMESH_APP, else
# the first there of: the build's output, ~/Developer/SpatiMesh.app, and the SpatiMesh of the app
# installed now (so an update of the room keeps the browser it had). None found is an error, not an
# app without a browser: twice on 2026-11-18/19 an app was built and installed without SpatiMesh
# that way and the owner lost his browser. SPATIAND_SPATIMESH_APP=none builds without it on purpose.
spatimesh=""
if [ "${SPATIAND_SPATIMESH_APP:-}" = none ]; then
  echo "SpatiMesh left out (SPATIAND_SPATIMESH_APP=none)"
elif [ -n "${SPATIAND_SPATIMESH_APP:-}" ]; then
  spatimesh="$SPATIAND_SPATIMESH_APP"
  [ -d "$spatimesh" ] || { echo "no SpatiMesh at $spatimesh" >&2; exit 1; }
else
  # First where third_party/chromium/mac/ozbuild.sh builds it (its W), so that a new SpatiMesh is the
  # one carried; until 2026-12-29 only a folder of an older name was looked in, which no longer is
  # there, and without SPATIAND_SPATIMESH_APP the installed SpatiMesh was carried on.
  for candidate in "${SPATIMESH_MAC:-$HOME/Developer/spatimesh-mac-chromium}/chromium/src/out/mac-ozone/SpatiMesh.app" \
      "$HOME/Developer/spatiand-chromium-mac/chromium/src/out/mac-ozone/SpatiMesh.app" \
      "$HOME/Developer/SpatiMesh.app" "$HOME/Applications/Spatiand.app/Contents/Helpers/SpatiMesh.app"; do
    if [ -d "$candidate" ]; then spatimesh="$candidate"; break; fi
  done
  [ -n "$spatimesh" ] || { echo "no SpatiMesh found: set SPATIAND_SPATIMESH_APP to a SpatiMesh.app, or to none to build without one" >&2; exit 1; }
fi
if [ -n "$spatimesh" ]; then
  mkdir -p "$app/Contents/Helpers"
  ditto --noextattr --norsrc "$spatimesh" "$app/Contents/Helpers/SpatiMesh.app"
  echo "SpatiMesh carried from $spatimesh"
  # **One FFmpeg in the app** (the owner, 2026-12-28: "I already asked multiple times to make one
  # FFmpeg"): SpatiMesh links the libraries in Contents/Frameworks above, as SpatiReel does, and
  # carries none of its own. Until that day it carried a second copy in its framework's Libraries,
  # and since its move to Chromium 160 did not even use it: Chromium's own FFmpeg was built into it
  # (third_party/chromium/mac/ozbuild.sh says how). So: what its build left in Libraries for a
  # SpatiMesh run on its own is taken out, and a SpatiMesh that would not load the app's is refused.
  mesh="$app/Contents/Helpers/SpatiMesh.app/Contents/Frameworks/SpatiMesh Framework.framework/Versions/Current"
  rm -f "$mesh"/Libraries/libav*.dylib "$mesh"/Libraries/libsw*.dylib "$mesh"/Libraries/libspatiand_boringssl_*.dylib
  otool -L "$mesh/SpatiMesh Framework" | grep -q '@rpath/libavcodec\.' || {
    echo "the SpatiMesh at $spatimesh has an FFmpeg of its own built in, not Spatiand's: build it with third_party/chromium/mac/ozbuild.sh" >&2
    exit 1
  }
  # And one that allows the decoders of Spatiand-sound this FFmpeg gives for Dolby Digital Plus,
  # TrueHD and DTS (its patch 0086): without, a page's film with one of the three is silent.
  if grep -aq spatiand_eac3 "$app"/Contents/Frameworks/libavcodec.*.dylib && ! grep -aq spatiand_eac3 "$mesh/SpatiMesh Framework"; then
    echo "the SpatiMesh at $spatimesh is from before patch 0086: it would play Dolby Digital Plus, TrueHD and DTS silent with this FFmpeg" >&2
    exit 1
  fi
  otool -l "$mesh/SpatiMesh Framework" | grep -q 'path @loader_path/../../../../../../../Frameworks ' || {
    echo "the SpatiMesh at $spatimesh does not look for FFmpeg in Spatiand.app's Contents/Frameworks: build it with third_party/chromium/mac/ozbuild.sh" >&2
    exit 1
  }
  # **One ANGLE in the app** (the owner, 2026-12-29: "one source for all, fix one for all"): OpenGL ES
  # on Metal, which the room, the applications' own drawing and SpatiMesh all draw with. SpatiMesh's
  # build makes it, as two libraries in its framework's Libraries; they are moved beside FFmpeg in
  # Contents/Frameworks, the one place every one of them looks in (crates/spatiand-mac/src/mac/egl.rs,
  # crates/spatiand-app/src/gl, and SpatiMesh's ui/gl/init/gl_initializer_mac.cc). Until that day the
  # room had a copy made once from Chromium 157 and SpatiMesh its own of 160, built into it.
  if strings -a "$mesh/SpatiMesh Framework" | grep -q 'ANGLE .*git hash'; then
    echo "the SpatiMesh at $spatimesh has an ANGLE of its own built in: build it with third_party/chromium/mac/ozbuild.sh" >&2
    exit 1
  fi
  # Its drawing in software, when the GPU's fails, is SwiftShader and the Vulkan loader, which stay in
  # its framework's Libraries: it tells ANGLE where (ANGLE_VULKAN_DIR: the port's change to
  # gl_initializer_mac.cc and to ANGLE, wip/angle.patch). One built before that would find neither.
  strings -a "$mesh/SpatiMesh Framework" | grep -q ANGLE_VULKAN_DIR || {
    echo "the SpatiMesh at $spatimesh does not tell ANGLE where SwiftShader is: build it with third_party/chromium/mac/ozbuild.sh" >&2
    exit 1
  }
  if [ -f "$mesh/Libraries/libEGL.dylib" ] && [ -f "$mesh/Libraries/libGLESv2.dylib" ]; then
    mv "$mesh/Libraries/libEGL.dylib" "$mesh/Libraries/libGLESv2.dylib" "$app/Contents/Frameworks/"
  else
    # A SpatiMesh taken out of a Spatiand.app (the installed one, carried on): its ANGLE is in that app.
    angle="$spatimesh/../../Frameworks"
    [ -f "$angle/libEGL.dylib" ] && [ -f "$angle/libGLESv2.dylib" ] || {
      echo "the SpatiMesh at $spatimesh has no ANGLE with it (libEGL.dylib, libGLESv2.dylib)" >&2
      exit 1
    }
    cp "$angle/libEGL.dylib" "$angle/libGLESv2.dylib" "$app/Contents/Frameworks/"
  fi
  strings -a "$app/Contents/Frameworks/libGLESv2.dylib" | grep -q ANGLE_VULKAN_DIR || {
    echo "the ANGLE of the SpatiMesh at $spatimesh has not the port's change (third_party/chromium/mac/wip/angle.patch)" >&2
    exit 1
  }
else
  # An app without SpatiMesh, asked for: its room still needs ANGLE (fetch-angle.sh says whose).
  ./fetch-angle.sh
  cp -L vendor/angle/libEGL.dylib vendor/angle/libGLESv2.dylib "$app/Contents/Frameworks/"
fi
for lib in libEGL libGLESv2; do
  copies=$(find "$app" -type f -name "$lib.dylib" | wc -l | tr -d ' ')
  [ "$copies" = 1 ] && [ -f "$app/Contents/Frameworks/$lib.dylib" ] ||
    { echo "the app would carry $copies copies of ANGLE's $lib: one, in Contents/Frameworks, is the rule" >&2; exit 1; }
done
copies=$(find "$app" -name 'libavcodec*.dylib' | wc -l | tr -d ' ')
[ "$copies" = 1 ] || { echo "the app would carry $copies copies of FFmpeg's libavcodec: one, in Contents/Frameworks, is the rule" >&2; exit 1; }
# The same of every other library, by its name: one file in the app, wherever it is in it.
twice=$(find "$app" -type f -name '*.dylib' | sed 's|.*/||' | sort | uniq -d)
[ -z "$twice" ] || { echo "the app would carry these more than once: $twice" >&2; exit 1; }
# One TLS library for the room, the applications and FFmpeg: that one. (**Not run yet** on a Mac,
# 2026-12-29: written on Linux with what else is here about it.)
(cd "$app/Contents/MacOS" && sh "$OLDPWD/../tools/check-own-tls.sh" Spatiand $(for own in $OWN; do
    [ "$own" = spatiand-storage ] || [ ! -f "$own" ] || echo "$own"; done) ../Frameworks/libav*.dylib ../Frameworks/libsw*.dylib) ||
  { echo "a program is not on the one shared BoringSSL, above" >&2; exit 1; }
cat > "$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Spatiand</string>
    <key>CFBundleIconFile</key><string>Spatiand</string>
    <key>CFBundleDisplayName</key><string>Spatiand</string>
    <key>CFBundleIdentifier</key><string>com.peprasetya.spatiand</string>
    <key>CFBundleExecutable</key><string>Spatiand</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>0.1</string>
    <key>CFBundleVersion</key><string>1</string>
    <key>LSMinimumSystemVersion</key><string>14.0</string>
    <!-- A menu-bar app: no Dock icon, no main window. -->
    <key>LSUIElement</key><true/>
    <key>NSHighResolutionCapable</key><true/>
    <!-- It can be chosen as this Mac's browser (MacLinks.swift), in its own settings and in macOS's: no
         link comes to it until it is. -->
    <key>CFBundleURLTypes</key>
    <array>
        <dict>
            <key>CFBundleURLName</key><string>Address of the web</string>
            <key>CFBundleTypeRole</key><string>Viewer</string>
            <key>CFBundleURLSchemes</key><array><string>http</string><string>https</string></array>
        </dict>
    </array>
    <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
    <key>NSAudioCaptureUsageDescription</key><string>Spatiand places a Mac application's sound where its window is in the glasses, which needs to take that sound from the speakers.</string>
    <key>NSBluetoothAlwaysUsageDescription</key><string>The room's Bluetooth page lists the devices this Mac has paired with, and connects and disconnects them while you wear the glasses.</string>
    <key>NSLocalNetworkUsageDescription</key><string>Spatiand's applications reach your own servers on this network, such as the film library SpatiReel plays from.</string>
    <key>NSMicrophoneUsageDescription</key><string>Spatiand listens when you dictate with the keyboard's mic key, and sends your voice to an application on another computer when that application asks for the microphone.</string>
</dict>
</plist>
PLIST

# Signing identity. Ad-hoc signing gives the bundle a new code hash on every build, and macOS binds
# Screen Recording and Accessibility to that hash, so each rebuild would silently take both away.
# HoloFrame's self-signed "HoloFrame Dev" certificate is used when it is in the keychain: the
# permission is then bound to the bundle's name and that certificate, which do not change. See
# HoloFrame's Tools/make-app.sh for how such a certificate is made, and why it is searched for
# without `-v` (a self-signed root is never "valid" to the trust policy, and signs fine).
# Another checkout building its own app sets this, so as not to replace this one.
dest="${SPATIAND_APP_DEST:-$HOME/Applications/Spatiand.app}"
mkdir -p "$(dirname "$dest")"
rm -rf "$dest"
ditto --noextattr --norsrc "$app" "$dest"
rm -rf "$stage"
# Signed where it is installed: a signed bundle copied elsewhere lost its signature (2026-10-25).
app="$dest"
# A signature refuses a bundle with extended attributes on it (a copied binary carries some).
xattr -cr "$app" 2>/dev/null || true
IDENTITY_NAME="${SPATIAND_SIGN_NAME:-HoloFrame Dev}"
# Or from a keychain of its own (SPATIAND_SIGN_KEYCHAIN, its password in the file
# SPATIAND_SIGN_KEYCHAIN_PASS): a Mac built on over ssh, where the login keychain is locked to
# that session (littleotter, docs/mac-plan.md).
KEYCHAIN="${SPATIAND_SIGN_KEYCHAIN:-}"
if [ -n "$KEYCHAIN" ]; then
  security unlock-keychain -p "$(cat "$SPATIAND_SIGN_KEYCHAIN_PASS")" "$KEYCHAIN"
  codesign() { command codesign --keychain "$KEYCHAIN" "$@"; }
fi
IDENTITY=$(security find-identity -p codesigning $KEYCHAIN 2>/dev/null | grep -F "\"$IDENTITY_NAME" \
  | sed -E 's/^[[:space:]]*[0-9]+\)[[:space:]]*([0-9A-F]+)[[:space:]]+.*$/\1/' | head -1)
if [ -n "$IDENTITY" ]; then
  # What is inside is signed first, with the same certificate.
  for lib in "$app"/Contents/Frameworks/*.dylib; do [ -f "$lib" ] && codesign --force --sign "$IDENTITY" "$lib" >/dev/null 2>&1; done
  for own in $OWN; do [ -f "$app/Contents/MacOS/$own" ] && codesign --force --sign "$IDENTITY" "$app/Contents/MacOS/$own" >/dev/null 2>&1; done
  # The microphone device: coreaudiod loads no driver that is not signed.
  if [ -d "$app/Contents/Resources/SpatiandMicrophone.driver" ]; then
    codesign --force --sign "$IDENTITY" "$app/Contents/Resources/SpatiandMicrophone.driver" >/dev/null 2>&1 \
      || echo "warning: the microphone device could not be signed"
  fi
  if [ -d "$app/Contents/Resources/SpatiandSpeakers.driver" ]; then
    codesign --force --sign "$IDENTITY" "$app/Contents/Resources/SpatiandSpeakers.driver" >/dev/null 2>&1 \
      || echo "warning: the speakers device could not be signed"
  fi
  # SpatiMesh from the inside out: its loose libraries, then the app with everything in it.
  if [ -d "$app/Contents/Helpers/SpatiMesh.app" ]; then
    find "$app/Contents/Helpers/SpatiMesh.app" -name "*.dylib" -type f -exec codesign --force --sign "$IDENTITY" {} \; >/dev/null 2>&1
    codesign --force --deep --sign "$IDENTITY" "$app/Contents/Helpers/SpatiMesh.app" >/dev/null 2>&1 \
      || echo "warning: SpatiMesh could not be signed"
  fi
  codesign --force --sign "$IDENTITY" --identifier com.peprasetya.spatiand "$app" >/dev/null 2>&1 \
    && echo "signed with \"$IDENTITY_NAME\" ($IDENTITY): permissions survive rebuilds" \
    || { echo "warning: could not sign with \"$IDENTITY_NAME\"; signing ad hoc"; codesign --force --sign - "$app" >/dev/null 2>&1 || true; }
else
  for lib in "$app"/Contents/Frameworks/*.dylib; do [ -f "$lib" ] && codesign --force --sign - "$lib" >/dev/null 2>&1; done
  for own in $OWN; do [ -f "$app/Contents/MacOS/$own" ] && codesign --force --sign - "$app/Contents/MacOS/$own" >/dev/null 2>&1; done
  if [ -d "$app/Contents/Resources/SpatiandMicrophone.driver" ]; then
    codesign --force --sign - "$app/Contents/Resources/SpatiandMicrophone.driver" >/dev/null 2>&1 || true
  fi
  if [ -d "$app/Contents/Resources/SpatiandSpeakers.driver" ]; then
    codesign --force --sign - "$app/Contents/Resources/SpatiandSpeakers.driver" >/dev/null 2>&1 || true
  fi
  if [ -d "$app/Contents/Helpers/SpatiMesh.app" ]; then
    find "$app/Contents/Helpers/SpatiMesh.app" -name "*.dylib" -type f -exec codesign --force --sign - {} \; >/dev/null 2>&1
    codesign --force --deep --sign - "$app/Contents/Helpers/SpatiMesh.app" >/dev/null 2>&1
  fi
  codesign --force --sign - "$app" >/dev/null 2>&1 || echo "warning: could not sign"
  echo "note: signed ad hoc, so each rebuild asks for Screen Recording and Accessibility again;"
  echo "      create the \"$IDENTITY_NAME\" certificate (see HoloFrame) to stop that"
fi
codesign --verify --deep --strict "$dest" 2>/dev/null && echo "signature verified" || echo "warning: the installed app's signature does not verify"
echo "built $dest"
echo "run:  open -a $dest"
