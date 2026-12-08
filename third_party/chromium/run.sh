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
# PdfInk2:text-annotations/true: the PDF viewer's "Text" tool beside its pen and highlighter --
# words typed onto a page, in a font, size and colour, which is how a form is filled in (the owner
# in SpatiLoupe, 2026-12-04: "I have tools pen and highlighter... but I do not have add text").
# Chromium has it built and off by default in 157; the same switch is in run-android.sh and, for
# the Mac, in crates/spatiand/src/own.rs. At a Chromium build the default itself is to be set in
# pdf/pdf_features.cc by a patch of ours, and these three switches dropped.
exec "$here/spatimesh" --ozone-platform=wayland --user-data-dir="$HOME/.config/spatiand-chromium" \
    --class=spatimesh-chromium \
    --password-store=basic --no-first-run --no-default-browser-check \
    --overscroll-history-navigation=0 \
    --enable-wayland-ime --wayland-text-input-version=3 \
    --enable-features=AcceleratedVideoDecodeLinuxGL,AcceleratedVideoDecodeLinuxZeroCopyGL,EnableExtensionAutoupdate,PdfInk2:text-annotations/true,ProfilesReordering,VaapiIgnoreDriverChecks,WaylandWindowDecorations \
    --disable-features=SigninPromoOnAvatarPill \
    "$@"
