#!/bin/sh
# SpatiMesh's Chromium, opened as a Wayland window of the room, with a profile of its own.
#
# Every feature switch is here: Chromium honours only the last --enable-features it is given,
# so the desktop entry names --ozone-platform itself, which keeps the room from adding switches
# of its own after these (spatiand-platform's wayland_arguments).
here=$(dirname "$(readlink -f "$0")")
export CHROME_DESKTOP=spatiand-chromium.desktop
# glibc 2.35+ sorts libraries by a newer method that sometimes trips its own assertion
# (dl-sort-maps.c, _dl_sort_maps_dfs) as Chromium loads its toolkit; the older method does not.
export GLIBC_TUNABLES=glibc.rtld.dynamic_sort=1
# A page's default faces, Noto Sans, Noto Serif and Noto Sans Mono, are the ones SpatiMesh carries
# in fonts/ (Chromium patch 0059; the same files on the Beam Pro and the Mac): the system's
# fontconfig with that folder first, nothing installed (fonts/fonts.conf).
[ -f "$here/fonts/fonts.conf" ] && export FONTCONFIG_FILE="$here/fonts/fonts.conf"
# Video decoded by the GPU (VA-API) -- H.264, HEVC, VP9, AV1 -- as software cannot keep up with
# what YouTube sends a large window; VaapiIgnoreDriverChecks lets VA-API run on AMD's Mesa driver.
# (This said until 2026-11-14 that HEVC never goes to VA-API; it does, on 153 and 157 alike, and
# the owner's rule is that video is decoded by the hardware, whichever way.)
# No back and forward by a sideways swipe: on the Deck's pads that is a thumb's drift, and a
# swipe taken for it scrolls nothing.
# ProfilesReordering: the profiles' order is the one every machine shares.
# EnableExtensionAutoupdate: extensions stay up to date, as in Chrome, and one installed on another
# machine can be fetched here (off by default in Cromite's patches).
# The program is named spatimesh, not chrome: SpatiKey names who is asking from what is running.
# --class is each window's Wayland app id, by which the room gives every SpatiMesh window a sink of
# its own for its tabs' sound (crates/spatiand/src/audio.rs, CHROMIUM_APP_ID).
# SigninPromoOnAvatarPill off: there is no signing in to the browser here.
# --enable-wayland-ime --wayland-text-input-version=3: text handed over as text
# (zwp_text_input_v3), which is how an emoji from the room's on-screen keyboard arrives: Chromium
# carries what a key types in sixteen bits, and an emoji is more (crates/spatiand/src/typed_text.rs).
# The same two switches are in run-android.sh and, for the Mac, in crates/spatiand/src/own.rs.
# The PDF viewer's "Text" tool (words typed onto a page, which is how a form is filled in) is on
# by default since Chromium 159 (kPdfInk2TextAnnotations, pdf/pdf_features.cc); the 157 build
# needed PdfInk2:text-annotations/true here, in run-android.sh and in crates/spatiand/src/own.rs.
# --qt-version=6: in a KDE session Chromium takes its look from Qt, and which Qt by
# KDE_SESSION_VERSION; a Spatiand session that SDDM starts by itself has no such variable, so it
# took Qt 5, which on SteamOS has no Wayland plugin, and Qt ended the program before any window
# (the Deck, 2026-12-11). Qt 6 is asked for first; where it is missing Chromium still tries Qt 5.
# OverlayScrollbar:mode/overlay: a page's scrollbars take no room in the page and show only while
# it is scrolled or the pointer is on them (the owner, 2026-12-11, of the bars with arrows that
# stood in every scroller on the Deck and not on the Mac). Chromium has the feature on by default
# only where it is built as macOS, ChromeOS or Android (ui/native_theme/features/
# native_theme_features.cc), and its own mode, "device", asks the toolkit, of which only GTK
# answers: with Qt, or with none, that is the always-shown bars. So the mode is named; the same
# in run-android.sh and, for the Mac, in crates/spatiand/src/own.rs
# (docs/spatimesh-platform-differences.md).
exec "$here/spatimesh" --ozone-platform=wayland --user-data-dir="$HOME/.config/spatiand-chromium" \
    --class=spatimesh-chromium \
    --password-store=basic --no-first-run --no-default-browser-check \
    --overscroll-history-navigation=0 \
    --enable-wayland-ime --wayland-text-input-version=3 \
    --qt-version=6 \
    --enable-features=AcceleratedVideoDecodeLinuxGL,AcceleratedVideoDecodeLinuxZeroCopyGL,EnableExtensionAutoupdate,OverlayScrollbar:mode/overlay,ProfilesReordering,VaapiIgnoreDriverChecks,WaylandWindowDecorations \
    --disable-features=SigninPromoOnAvatarPill \
    "$@"
