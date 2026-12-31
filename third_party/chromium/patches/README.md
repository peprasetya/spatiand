# SpatiMesh's patches on Chromium

All of them are Spatiand's own to keep and to carry from one Chromium to the next (the owner,
2026-11-13: "we are on our own patch now"). There is no Cromite checkout any more, and nothing
waits for one. Applied by `../build.sh <work> patch`, in this order:

| | |
|---|---|
| `base/` | The privacy and ad-blocking changes **taken over from Cromite** (its commit 3724efc, Chromium 153.0.8010.37, 2026-09-19; Cromite is GPL-3.0, and so are these). 276 of its 327: left out are the 44 that touch nothing a Linux-UI build compiles (its Android app's Java and resources, Windows), "Viewport Protection flag" (the owner, 2026-11-13: of no use in the room, and it drew black bars), and "Android Pixel Perfect Mode" and "Protect keyboard geometry on Android", which rest on it and do nothing off Android. From the ones kept, the files no Linux-UI build compiles are left out too (`*.java`, `chrome/android/`, `*_win.cc` ...), so that they need no carrying. Their names and numbers are Cromite's order. **Dropped at Chromium 159 (2026-12-09), on the owner's word**, so 265 are left: "Add setting to clear data on exit" (0152; the owner, 2026-11-17: its own flag became the history bit in 157, and every bounce-tracking clearing wiped all history), "Disable BackForwardCache" (0150), "Disable text fragments by default" (0083), "Disable WebGPU" (0169), "Keyboard protection flag" (0156), "High Resolution Timing Mitigation" (0247) and "Close sessions on ip change" (0230) -- his picks of 2026-11-23, Chromium's own behaviour wanted back; "Multiple fingerprinting mitigations" (0037, with its Skia half), "Fonts fingerprinting mitigation" (0155) and "Android fonts fingerprinting mitigation" (0240) -- the owner, 2026-12-02: "the patch breaks sites. I prefer things are work"; and "Experimental support for extensions on Android" (0279), for Chrome's Android app, which no SpatiMesh is (all three are the desktop build, whose extensions work as on the desktop), and which renamed build flags across the tree. In the same carry WebRTC (0180) and sensors (0019) became allowed by default, and "Add browser policy" (0147) lost its text-fragment line. |
| `0001` ... | **Spatiand's own**, each described in docs/spatimesh.md. The numbers are kept for good: 0016 (bounce tracking and history) is gone since Chromium 157 removed what it mended, and 0029 (the switch against Viewport Protection) with that patch. New at Chromium 159: 0050 (the declarative performance observer built without the Reporting API), 0051 (WebGPU on AMD with Mesa on Linux: an exception in Chromium's software rendering list, entry 186), 0052 (no Google Search side panel), 0053 (AV1 claimed only where the hardware decodes it). After it, 2026-12-11, the media gaps (docs/spatimesh.md, "A page's films"): 0054 (a VOB or any MPEG program stream read from the middle, MP2 in a VOB or in Matroska, MPEG-1, all MPEG audio by Spatiand's FFmpeg; a fix of 0019's and 0023's handling, kept as a patch of its own) and 0055 (a film's own text subtitles as its text tracks); and 0056 (a seek in an MPEG transport or program stream starts at a keyframe: H.264 and HEVC in TS and M2TS lost their first group of pictures when started after their metadata had loaded and after every seek, which FFmpeg does in these containers by decoding times alone; found by the checklist of 12-11, in 157 already). From 0061 on (2026-12-17, branch `spatimesh-bugfixes`): the fixes from the review of that day, one patch each, listed with what was checked in docs/spatimesh-bugfixes.md. Carried to Chromium 160.0.8195.60 on 2026-12-18 and built on all three, with 0082 (the room's assistant speaks with a page) and 0083 (SpatiMesh's mark in place of Chromium's logo, no update check on the About page). And 0086 (2026-12-31: Dolby Atmos and DTS:X heard with their objects, by the decoders of Spatiand-sound in Spatiand's FFmpeg, and Dolby TrueHD; written against 160.0.8195.60 and compiled there file by file). |
| `sub/<name>/` | Those of `base/` that reach into a dependency which is a repository of its own (V8, DevTools' frontend, BoringSSL; Skia's two went with the fingerprinting patches at 159), applied and committed in the folder the `PATH` file names. Cromite folded those repositories into Chromium's own, after which `gclient` could never sync the tree again; kept apart, the same tree is synced to the next version. Spatiand's own in such a dependency go there too: `sub/pdfium/0001` (2026-12-05), PDFium's half of patch 0045 -- pages imported and deleted with their form fields and outline items (`public/fpdf_spatiand.h`), which PDFium's public API cannot do. Carried at the monthly update as the others in `sub/` are. |

After them, for its target only: `../android-libc/` (Termux's changes and ours for Android's libc)
and `../mac/` (the Mac's two patches and its port, `mac/wip/`). `mac/wip/shared/` holds shared fixes
found on the Mac and not yet folded in here, when there are any: none since 2026-12-09, when 159's
two (fixups of 0034: the room's chooser with no D-Bus, and a page's Save as through it, which ended
the browser on every system) were folded into 0034 and the Mac tree's `refs/mac/written-back` moved
over them.

`../args.gn` is Cromite's GN arguments, likewise taken over.

**The files are made by a machine** (`git format-patch --zero-commit --no-signature` from the
tree, `../rebase/`), and applied to a clean Chromium of the pinned version they give the tree the
build was made from, exactly: checked at every update. Change a patch in the tree and write it out
again, not by hand here.

**Nothing is fetched from Cromite's pages any more (2026-11-14):** the ad blocker's lists come
from their maintainers' own addresses (eyeo's `easylist-downloads.adblockplus.org` for the EasyList
family and the anti-circumvention list, each other list from the address its maintainers register),
every one free-licensed; a profile that had the mirror's addresses is moved to them at its next
start, its own subscriptions and switches untouched. No longer offered at first run, a profile that
had them keeps them: the Bulgarian list (no licence stated) and Dandelion Sprout's Nordic (its own
licence, not a free one). The component updater asks nobody (its one source was Cromite's, and
served only a fonts pack no build of ours installed). In the same change: Google's model execution
is off by default, on the device and on its servers, with its pages' APIs and the Settings page gone
(SpatiPal is the assistant here), and Web Bluetooth is there on Linux and asks, as in Chrome.

**Dropped at Chromium 159 (the owner, 2026-11-17):** base/0152 "Add setting to clear data on exit": its own flag, numbered by hand, became the history bit in Chromium 157 and every bounce-tracking clearing wiped all history (moved to bit 62 until then).

**To add at the next update (2026-11-19): PDFium as a library of our own, for SpatiLoupe.** SpatiMesh has
PDFium compiled into it (`enable_pdf = true`, `pdf_is_complete_lib = true` in `../args.gn`) for its PDF viewer,
where no other program can call it; SpatiLoupe loads PDFium as a library beside the programs, today the
prebuilt `bblanchon/pdfium-binaries` (chromium/8152) that `tools/fetch-pdfium.sh` fetches, older than the
Chromium SpatiMesh is built from. Build `libpdfium` (a `shared_library` over `//third_party/pdfium` exporting
the `FPDF_*` API) from the same tree, for each target the tree is built for (Linux x64, Android arm64, the Mac),
and ship it beside SpatiLoupe in place of the prebuilt one: one PDFium, at Chromium's version, updated with its
security fixes every month, and ours to patch -- first, creating `Line` annotations
(`FPDFPage_CreateAnnot(FPDF_ANNOT_LINE)` is refused today, so SpatiLoupe's arrows are made as `Ink` and
rewritten as `Line` by a second update of its own). Then `tools/fetch-pdfium.sh` goes.

**And the rule for the rest (the owner, 2026-11-19: "the chromium may already have more media handling...
reuse what is there, except ours is wider like the ffmpeg, then direct spatimesh to use ours"):** where
Chromium's tree builds a library Spatiand's own programs also use, build it once from that tree and use it
for both (PDFium, above, is the one today; check the others SpatiLoupe, SpatiReel and the room load beside the
programs). Where Spatiand's own is the wider one, the other way round: **SpatiMesh uses Spatiand's FFmpeg**
(`third_party/ffmpeg`: every demuxer and decoder, each platform's hardware decoders) in place of Chromium's
cut-down copy, so the browser plays what SpatiReel plays (patch 0023's TS, VOB and MP2 fixes were to Chromium's
copy). Check before: the FFmpeg API version Chromium's `media/ffmpeg` glue expects against ours (Chromium
follows FFmpeg's main line), the security patches Chromium carries on its copy, and the licence of our FFmpeg's
configuration (GPL parts are fine beside the GPL-3.0 patches; nothing `--enable-nonfree`).

**Looked into, and nothing to change (2026-11-18):**

- *The log line `Message 1 rejected by interface blink.mojom.WidgetHost`* (`mojo/public/cpp/bindings/lib/interface_endpoint_client.cc:652`). Message 1 of `WidgetHost` (`third_party/blink/public/mojom/widget/platform_widget.mojom`) is `UpdateTooltipUnderCursor`. It is logged when a page that has a tooltip showing is replaced by one in another process (a link or an address to another site while the pointer rests on something with a `title`): the old page's widget sends its last tooltip update as it is torn down, and the browser's end of that widget's pipe has by then seen the other end close (`HandleValidatedMessage`'s `encountered_error_`, "a message is received for an interface after it has been disconnected"), so the message is dropped and the line written. Not a validation failure (no "bad Mojo message", no renderer killed), not the Mac's (the Deck's log has it 36 times, and messages 0 `SetCursor` and 5 `SelectionBoundsChanged` a few times, taken to be the same race) and not ours: no patch of ours touches it. Reproduced in the Mac's snapshot room, 157.0.8103.78: the pointer on a `title`d element, the tooltip up, then a navigation from `127.0.0.1` to `localhost` over DevTools -- the line once, the tooltip gone, the new page whole. Tooltips themselves are shown and placed rightly (an `xdg_popup` at the pointer). Nothing visible breaks; a patch to quiet it would be a patch to carry for a log line.
- *Video decoding on the Mac in 157* is the hardware's for H.264, HEVC, VP9 and AV1 (`VideoToolboxVideoDecoder`, which asks VideoToolbox to *require* its hardware decoder: `media/gpu/mac/video_toolbox_decompression_session_manager.mm`), with the switches the room starts it with and no more: docs/spatimesh-mac-port.md, *Chromium 157's decoders*. No switch and no patch is needed.

**Candidates to drop when they next cost work**, since they do nothing in a Linux-UI build:
the "WIN ..." ones, "Bromite auto updater". Dropped only with the owner's word, one at a time, the
build compared before and after. Gone from this list at Chromium 159 (2026-12-09):
"Experimental support for extensions on Android" (the owner, 2026-12-02: extensions are to work as on
the desktop, which all three builds are; the patch was nearly all compiled out, and renamed build flags
across the tree) and "Android fonts fingerprinting mitigation" (with the canvas and font ones: they broke
sites).
