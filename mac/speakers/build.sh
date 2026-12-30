#!/bin/sh
# Build SpatiandSpeakers.driver: a sound output device of this Mac's that plays nowhere, for a Mac
# used from another device (../microphone/SpatiandMicrophone.c says what it is: the microphone's
# source, built with SPATIAND_SPEAKERS). A driver of its own, beside the microphone's and not in its
# place. The Command Line Tools are enough. The result is ./out/SpatiandSpeakers.driver, which
# mac/make-app.sh carries in the app's Resources; it does nothing until it is in
# /Library/Audio/Plug-Ins/HAL, which is the owner's to say (Spatiand's settings, Computers).
set -e
cd "$(dirname "$0")"
out=out/SpatiandSpeakers.driver
source=../microphone/SpatiandMicrophone.c
# Not built again when nothing it is made of has changed.
if [ -f "$out/Contents/MacOS/SpatiandSpeakers" ] && [ "$out/Contents/MacOS/SpatiandSpeakers" -nt "$source" ] \
    && [ "$out/Contents/Info.plist" -nt Info.plist ] && [ "$out/Contents/MacOS/SpatiandSpeakers" -nt build.sh ]; then
  exit 0
fi
rm -rf "$out"
mkdir -p "$out/Contents/MacOS"
cp Info.plist "$out/Contents/Info.plist"
# For both kinds of Mac: coreaudiod loads it, not Spatiand.
clang -bundle -O2 -Wall -Wextra -DSPATIAND_SPEAKERS -arch arm64 -arch x86_64 -mmacosx-version-min=14.0 \
  -framework CoreAudio -framework CoreFoundation \
  -o "$out/Contents/MacOS/SpatiandSpeakers" "$source"
echo "built $(pwd)/$out"
