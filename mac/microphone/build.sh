#!/bin/sh
# Build SpatiandMicrophone.driver: the wearer's microphone as a sound input device of this Mac's
# (SpatiandMicrophone.c says what it is). The Command Line Tools are enough. The result is
# ./out/SpatiandMicrophone.driver, which mac/make-app.sh carries in the app's Resources; it
# does nothing until it is in /Library/Audio/Plug-Ins/HAL, which is the owner's to say
# (Spatiand's settings, "This Mac, used from another device").
set -e
cd "$(dirname "$0")"
out=out/SpatiandMicrophone.driver
# Not built again when nothing it is made of has changed.
if [ -f "$out/Contents/MacOS/SpatiandMicrophone" ] && [ "$out/Contents/MacOS/SpatiandMicrophone" -nt SpatiandMicrophone.c ] \
    && [ "$out/Contents/Info.plist" -nt Info.plist ] && [ "$out/Contents/MacOS/SpatiandMicrophone" -nt build.sh ]; then
  exit 0
fi
rm -rf "$out"
mkdir -p "$out/Contents/MacOS"
cp Info.plist "$out/Contents/Info.plist"
# For both kinds of Mac: coreaudiod loads it, not Spatiand.
clang -bundle -O2 -Wall -Wextra -arch arm64 -arch x86_64 -mmacosx-version-min=14.0 \
  -framework CoreAudio -framework CoreFoundation \
  -o "$out/Contents/MacOS/SpatiandMicrophone" SpatiandMicrophone.c
echo "built $(pwd)/$out"
