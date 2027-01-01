# SpatiMesh, Spatiand's web browser

A full browser in the class of Safari and Chrome: the Deck's Chromium (its Linux UI, Ozone/Wayland) with
Spatiand's patches, a Wayland client of the room that speaks `spatiand_xr_v1`, the same program on the Mac, the
Deck, other Linux and the Beam Pro. Asked for on 2026-10-16.

| Platform | Engine | Where it comes from |
|---|---|---|
| Linux, the Deck | **Chromium** with Spatiand's patches, Cromite's among them (`third_party/chromium`, "The monthly update" below) | `~/spatiand-chromium`, packaged on its own; in a release (`tools/make-release.sh`), `lib/spatimesh` beside the programs' `bin`, its FFmpeg found through `lib/spatimesh/ffmpeg` |
| Android (Beam Pro) | **Chromium, the Deck's**, built for Android's libc (2026-11-08; "SpatiMesh for Android" below) | in the APK, `libspatimesh_chromium.so` and its resources |
| Mac | **Chromium, the Deck's** (Linux UI, Ozone/Wayland, carried to macOS: docs/spatimesh-mac-port.md); in the room and on the Mac's desktop as a client of Spatiand. Hardware video decoding on Chromium 157 checked 2026-11-18 | `CHROMIUM_TARGET=mac`, built on littleotter |

History: until 2026-11-10 SpatiMesh was a Rust window program (`crates/spatimesh`) over WPE WebKit and
GStreamer (before that WKWebView, Steam's CEF, WebKitGTK and Android's WebView). All of it is removed; Chromium
alone is SpatiMesh on every platform. What the Rust window alone still did, Chromium's patches do since that day,
each checked:

| The Rust window's | Chromium's | Checked |
|---|---|---|
| Profiles, locks, bookmarks, history, logins, settings, extensions on every machine | patches 0008-0016 (below) | the Deck's test room, 2026-10-30 |
| The `home` setting | patch 0022: Chrome's home page, both ways ("about:blank" is the new tab page) | headless: Settings to `home.json` and back |
| Extensions' `storage.sync` in the shared folder (`extension-sync/<ext>/<key in hex>.json`) | patch 0021, `chrome/browser/spatiand/storage_sync.cc` through StorageFrontend | headless: set, then changed and removed "elsewhere", `onChanged` heard all three. Since 2026-12-30 a removal is said by the key's file (`{"key", "removed"}`, patch 0068): one merely missing is written there again; a key over 118 bytes has a file named by its SHA-256 (0021). "The cures of 2026-12-30", below |
| Answering the room's `describe` for dictation and the assistant | patch 0020: `spatiand_xr_v1` per toplevel (Ozone) and `chrome/browser/spatiand/describe.cc`, the same script and answer | snapshot room (`describe` step): field last, no password |
| Films in its own player: every container and codec of Spatiand's FFmpeg | patch 0019: AVI, MPEG-TS/PS, FLV, ASF, AIFF, CAF, bare AC-3/E-AC-3/DTS let through; MPEG-4 Part 2, MPEG-2, VC-1, DTS, ALAC decoded; MP3 plays again (it had not since 0003). Patch 0023: H.264 and HEVC in MPEG-TS to the hardware decoders. Patch 0054 (2026-12-11): a VOB or any MPEG program stream read from the middle, MP2 in a VOB or in Matroska, MPEG-1, all MPEG audio by FFmpeg. Patch 0056 (2026-12-11): a seek in MPEG-TS, M2TS or a VOB starts at a keyframe (a film started by a page's play button, or sought, kept no picture until its next keyframe) | the test rooms on deepmagpie and littleotter and headless on the Beam Pro, 2026-12-11 (below) |
| A film's own subtitle tracks | patch 0055 (2026-12-11): SubRip, ASS/SSA, WebVTT and mov_text tracks as the video element's text tracks, for a page's player and the media controls' captions menu | the same, 2026-12-11 |
| A page dropped from SpatiShelf on its tabs | Chrome's own | `tools/spatiand-dnd-e2e.py` with `SPATIAND_CHROMIUM_BIN` |

**A page's films, 2026-12-11: what SpatiReel plays, SpatiMesh plays, on all three.** Measured with clips made by
ffmpeg (testsrc2 and sine, 6 s) in the test rooms (deepmagpie's and littleotter's) and headless on the Beam Pro, each
over `file://` and over HTTP with ranges (evidence: `spatimesh-159/test/media-gaps-1211/` and
`android/test58/media-gaps-1211/` on deepmagpie). MPEG-TS and M2TS with H.264, HEVC and MPEG-2 and AAC, AC-3 and MP2
played already (patch 0023); what did not, and the cause:

| File | Before | Cause | Now (patch) |
|---|---|---|---|
| A VOB that is not its title's first (cut from the middle), and every MPEG program stream after a seek | ended at its first sound: "Failed to send audio packet for decoding" | its first Dolby or MPEG audio packet is the end of a frame cut at a pack's edge; Chromium (with `AV_EF_EXPLODE`) ended the film at the first packet FFmpeg refused | a damaged packet (`AVERROR_INVALIDDATA`) is dropped by FFmpegAudioDecoder and FFmpegVideoDecoder as FFmpeg's players drop it, 48 in a row still fail as in spatiand-media (0054) |
| Packets of a stream before its first one with a time, in an MPEG program or transport stream | "FFmpegDemuxer: PTS is not defined" | the ends of frames begun before the cut, which `AVFMT_FLAG_GENPTS` cannot time | dropped (0054) |
| MP2 sound in a VOB or an MPEG program stream, or in Matroska | the film played silent ("skipping invalid or unsupported audio track") | FFmpeg opens the track's decoder to learn its sample format, and the whitelist named decoders FFmpeg has not got (`mp2fixed`; the fixed-point ones are `mp2`, `mp1`) | `mp1,mp1float,mp2,mp2float` (0054) |
| MP2 in mono at 384 kbit/s (ffmpeg's own encoder's default), in any container | "malformed stream: mpa: invalid Layer 2 bitrate for mono channel mode" | Symphonia, Chromium's MP3 decoder since 157, refuses a rate the standard does not list | MPEG audio by Spatiand's FFmpeg (`SymphoniaMp3Decoding` off by default); FLAC, PCM and Vorbis stay Symphonia's (0054) |
| MPEG-1 video (`.mpg`, Video CDs) | "no supported streams" | no codec for it | decoded by FFmpeg's MPEG-2 decoder, which is its MPEG-1 decoder too (0054) |
| Dolby TrueHD (2026-12-31) | the film played silent | no codec for it | decoded by Spatiand's FFmpeg (0086) |
| Dolby Atmos in Dolby Digital Plus or TrueHD, and DTS:X (2026-12-31) | only the channels under the objects, nothing overhead | FFmpeg's own decoders do not hear objects | heard in 7.1.4 by Spatiand's FFmpeg, whose decoders for them are Spatiand-sound (docs/apps.md); a streamed track is known by its `dec3` box (0086) |
| A film's own subtitles (SubRip, ASS, WebVTT, mov_text) | no text tracks at all | Chromium removed in-band text tracks long ago; FFmpegDemuxer discarded every subtitle stream | text tracks (0055, below) |

The first-play VOB failure the FFmpeg rebuild check of 12-11 saw ("PTS is not defined", then playing on later tries)
did not come back with any VOB made here; its two causes found above are both gone. Decoders: H.264, HEVC and VP9
(also in TS and M2TS) on VideoToolbox on the Mac and on MediaCodec on the Beam Pro; MPEG-1/2 by Spatiand's FFmpeg in
software everywhere (no platform decoder takes MPEG-2 in Chromium); deepmagpie's VA-API is off (Chromium's Strix Halo
entry), so there all is FFmpeg in software. On the Deck the new build played the same set headless (scratch home,
profile and shared folder), where headless runs without the GPU, so its VA-API was not exercised.

**Dolby Atmos, DTS:X and TrueHD on Linux (patch 0086; played for the first time in the Linux build on 2027-01-01).** A track with objects is given to the browser's sound as
twelve channels (7.1.4): Atmos in Dolby Digital Plus and in TrueHD, and DTS:X; Atmos streamed through MediaSource as well. The same
formats without objects play in their own 5.1. A page that passes its film through Web Audio gets the twelve channels too, and where it
mixes them into two, one or six, the centre, which carries the dialogue, is in the mix: Chromium had no such mix and kept the front pair alone.

- *Not shown:* the real output. The rig is silent, so nobody has seen twelve channels reach PipeWire or heard how they sound. Whether
  sound and picture keep in step (lip sync) was not measured; the TrueHD sample with Atmos logs once that the times of the sound do not match ("Failed to
  reconcile encoded audio times with decoded output").
- *`canPlayType` and `MediaSource.isTypeSupported` say no for DTS, DTS:X and TrueHD*, though such files play when a page simply gives them to a
  video element. A page that asks first is told no, and may offer another track or none. For Dolby Digital and Dolby Digital Plus in MP4 they say yes.
- *The rig:* `/home/paulus/data/tmp/buddy-review/jobmeshsound/rig.sh <package>` on deepmagpie, about four minutes, muted: each sample in a video element, with a seek,
  and through Web Audio. Its last line is `RESULT ALL PASS`, or what failed.

**A film's own subtitles (patch 0055).** FFmpegDemuxer keeps each text subtitle stream FFmpeg has a decoder for
(SubRip, ASS/SSA, WebVTT in Matroska and WebM, mov_text in MP4, and FFmpeg's other text formats), decodes each packet
as it reads it into an ASS event, read as `crates/spatiand-media`'s `subs::plain` reads it for SpatiReel (`\N` a new
line, drawings dropped) with italic, bold and underline kept as WebVTT's `<i>`, `<b>`, `<u>`, and hands it through
DemuxerManager and WebMediaPlayerImpl to the media element: one `TextTrack` of kind "subtitles" per stream
(`TextTrack::kInBand`, which `TextTrackList` keeps after the others again), labelled with the stream's title and
language, **off until chosen** (as SpatiReel shows none until one is chosen), and a `VTTCue` per cue as the demuxer
comes to it; cues read again after a seek are not added twice, a cue lasts what its subtitle says, else its packet,
else six seconds (SpatiReel's rule), and the tracks go with the media resource. A page's player sees them in
`video.textTracks`, and the media controls offer them in their captions menu. Not text, so still discarded: picture
subtitles (DVD, Blu-ray PGS, DVB) and teletext -- a text track cannot show a picture; SpatiReel draws those itself.
Not tried: a real broadcast's TS with subtitles, SSA styling beyond italic/bold/underline (positions, colours), the
captions menu clicked in the room. A trap of the rig: `Page.captureScreenshot` hangs in the snapshot room for a tab
whose video played or seeked with a text track showing, with Chromium's own `<track>` as with these; a paused page
with a cue showing is pictured fine (the cue drawn in italics as the file has it).

Since 2026-12-30 the words of a film's subtitles are given to a page only where the film's data is the page's to
read: of its own origin, or given with CORS (`IsMediaDataCorsSameOrigin`). Until then a page could read those of any
film it named, asked for with the wearer's cookies. What it costs: a film of another origin inside a page, not given
with CORS, has no in-band subtitles in its captions menu either; one opened by itself, or of the page's own origin,
keeps them. The owner, 2026-12-30: "let the subtitle off if host on another site".
Read, compiled and tried on Linux as far as "The cures of 2026-12-30" says; built for the Beam Pro and the Mac that
day too, and tried on neither.

**A seek in MPEG-TS, M2TS or a VOB starts at a keyframe (patch 0056, 2026-12-11).** Found by the checklist below: H.264
in MPEG-TS or M2TS lost its first group of pictures when the film was started after its metadata had loaded (a
page's play button: the pipeline is suspended once the metadata is read, and seeks to the start as it resumes) and
on a seek back to 0. Looked into, it was every seek in these containers, and more than H.264: after a seek the
picture stood on the next keyframe's first frame, or on nothing, until that keyframe's time came, while the sound
played (ten seconds with x264's default spacing; a paused seek to 5 s showed the picture of 11.5 s); HEVC ended
instead with "Failed to send video packet for decoding", as H.264 did after a seek while playing once 48 packets
in a row were refused; MPEG-2 with B-frames in TS, and VOBs, the same in small (their keyframes are half a second
apart). Chromium 157 with patch 0023 did the same (the Deck's build of 11-17, headless: H.264 stalled, HEVC ended
at its first refused packet), so it is as old as these containers playing, and nothing of 0054's. **The cause:**
they have no index. FFmpeg seeks in them by the decoding times it reads at the place asked for and lands on the
last packet of the seeking stream decoded by the time sought, knowing nothing of keyframes; FFmpegDemuxer asks for
the time a picture is shown, and a stream with B-frames decodes its first pictures before the first is shown. So
a seek to the start landed on the film's third picture -- or, the first sound being a little earlier than the
first picture, was done by the sound's stream and landed on the first sound, which lies behind the first keyframe
in the file -- and no decoder shows a picture before a keyframe. Played at once on `src` there is no seek, which
is why that worked. **Now** `FFmpegDemuxer::SeekInternal` seeks these two containers, where there is a picture,
through `SpatiandSeekMpegStream`: a seek to the start goes to the first packet of the picture or of the seeking
stream, whichever comes first in the file; any other reads on from where FFmpeg seeks to the last keyframe shown
at or before the time sought, going back by one second, two, four ... sixteen until there is one (each stretch of
the file read once), and then has FFmpeg seek to that keyframe's own decoding time, which is its place -- as a
seek in a file with an index (MP4, Matroska) begins at a keyframe. The renderers drop what lies before the time
sought, as they do there, so a paused seek shows the picture of the time sought. Where no keyframe is found
within those 31 seconds, FFmpeg's own seek as before. **Measured** in the page (`spatimesh-159/test/ts-keyframe-1211/`,
`rig/t.html`: frames decoded in the first second after the film plays, and for a paused seek the media time of the
picture shown), with H.264 and HEVC in TS and M2TS at a keyframe every 10 s and every second, a 6 s clip of one
group, a TS with no sound, MPEG-2 with B-frames in TS, a VOB, and the same stream in MP4 and MKV; each started at
once, on `loadedmetadata`, 1.5 s after it, sought to 0, 5 and 12 s while playing and to 5 and 14 s never played:

| | Before (the package of 11:24) | After |
|---|---|---|
| deepmagpie, headless, FFmpegVideoDecoder | H.264 TS on `loadedmetadata`: 5 frames in the first second, and no more for ten; sought to 0 or 5 s: 1; paused seek to 5 s shows 11.48 s; HEVC: decode error | 112 of 112: 22 to 29 frames in the first second, the picture of the time sought |
| Beam Pro, headless, MediaCodecVideoDecoder (build 13 pushed into the app's cache; locked, never woken) | the checklist's `beam-pro/phone-ts.txt`: 5 frames, then none for ten seconds | 104 of 104: 16 to 26 frames |
| littleotter's test room, drawn by the GPU, VideoToolboxVideoDecoder | not tried | 104 of 104: 20 to 28 frames |

Still as they were, on all three (the media-gaps files made again at 12 s, each at once, on `loadedmetadata`, sought
to 0 and 5 s, and paused seeks): MP4, MKV, WebM, MPEG-2 and H.264 and HEVC in TS with AAC, AC-3 and MP2, VOBs,
MPEG-1, bare MP2, the VOBs cut from the middle that 0054 mended and their seeks (`seek.py`: no error, sound and
frames after each), SubRip, ASS, WebVTT and mov_text tracks with their cues (deepmagpie: 126 of 132; the phone and
the Mac, a smaller set: 42 of 48; the six are the two cut VOBs' first second, which begin inside a group of
pictures and show one frame until its end, with no seek as well, and before). Not tried: a real broadcast's TS
(keyframes with no recovery point flagged, PCR wraps), a Blu-ray's M2TS, a film over HTTP (the search reads at
most the stretch between two keyframes more than FFmpeg's seek did), the films in a room window on the phone.

**AV1 on the Beam Pro (checked 2026-12-11):** the phone has no hardware AV1 decoder -- the media service lists for
`video/av01` only `c2.android.av1-dav1d.decoder` and `c2.android.av1.decoder` (`software-only: 1`, `hw-accelerated:
0`, owner `codec2::software`); Qualcomm's are `c2.qti.avc`, `hevc` and `vp9` (`dumpsys media.player`, evidence
`android/test58/av1-phone-2026-12-11.txt`). So AV1 stays unclaimed there, patch 0053's rule working; nothing changed.

Firefox add-ons (`.xpi`), which the Rust
window's own extension runtime took, Chrome does not (the owner: not wanted). On the Mac the Deck's Chromium runs in littleotter's snapshot room
(docs/spatimesh-mac-port.md); `tools/spatiand-dnd-e2e.py` drops onto Chromium only where one is
named. `crates/spatiand-media`'s MediaSource (`mse.rs`, `Player::open_source`) was the Rust window's alone and was
removed on 2026-11-17, with what else only its pages used there (`hardware.rs`'s list of codecs for pages, a sound group's hush and change of name).
The Beam Pro's Chromium had been built without Dolby (`enable_platform_ac3_eac3_audio`, the Deck's);
it is built with it since. 
**Chromium, from 2026-10-30:** the owner moved SpatiMesh to Chromium with Cromite's patches and ours (Cromite's
no more: the monthly update below), keeping Chrome's own browser layer (Chrome's extensions, as Chrome has them) with
SpatiMesh's look over it, as Vivaldi does. Ours to add: drawing through Spatiand's own Wayland protocol on every
platform (Chromium's Linux drawing, Ozone/Wayland, taken to the Mac and Android), media on Spatiand's FFmpeg,
SpatiKey's passwords and passkeys, profiles synced through spatiand-host. See "Chromium on Spatiand's data" below.

**SpatiMesh for Android (started 2026-11-08) is the Deck's**, not Chrome's Android application: Chromium's
Linux browser with every patch here, built for Android's libc and carried in Spatiand's APK as
`libspatimesh_chromium.so` beside the other programs, a Wayland window of the room like them (docs/spatiand-apps.md, "Android processes").
Android's Spatiand gives its programs the Deck's folders and sockets ($HOME, $XDG_CONFIG_HOME, $XDG_RUNTIME_DIR in
the APK's own storage), so Spatiand's data, the profile locks and SpatiKey work as they do on the Deck. Termux builds
Chromium the same way (`x11-packages/chromium-host-tools/cr-patches` in termux-packages: the Linux build pointed at
Android's libc, `--target=aarch64-linux-android`), which is where its changes for that libc come from. Still to write
for Android: the sound of each tab to the room's `spatiand-sound` (as the other programs send theirs there), video on
Spatiand's FFmpeg with Android's decoders in place of VA-API, the drawing through the GPU (software, through `wl_shm`,
to begin with), and the sandbox (seccomp only: Android lets no app make namespaces). The tree is on deepmagpie,
`spatiand-chromium-android`, fetched for both targets; Chrome's own Android application (`CHROMIUM_TARGET=android`)
is not built.

**It runs (2026-11-08).** The first build linked as an arm64 program of Android's (`/system/bin/linker64`), and on
the Beam Pro, headless, started from adb as Spatiand's own app user (`run-as`, from its cache), it fetched
example.com and Wikipedia and drew Wikipedia's page right, in Android's fonts through Chromium's own fontconfig.
Names went by DNS over HTTPS to OpenDNS, Cromite's default, and never to the 8.8.8.8 of Termux's change. Learnt:
its libc++ must be the one of the NDK it was built against, Chromium's, newer than the r28c one the APK carries
(`std::__hash_memory`), so it is to be linked in whole; libdbus looks for a system bus at its build folder's path.
Not yet on that day: carried in the APK, a window in the room, sound, video, the GPU. All five have
been done since (the next paragraphs and docs/beam-pro.md): SpatiMesh is in the APK, opens as a window
of the room on the Beam Pro, with sound, video decoded by MediaCodec and its frames handed to the room
as hardware buffers.

**In the APK (2026-11-08).** `third_party/chromium/build.sh package` (with `CHROMIUM_TARGET=android`) makes
`spatimesh-android.tar.gz`: the program stripped (283 MB), the NSS and NSPR it brings, Chromium's minigbm, and its
resources. `android/build.sh` takes it from `~/Developer/spatimesh-android`, `SPATIAND_CHROMIUM_ANDROID`, or on deepmagpie the 159 work folder's
`spatimesh-159/android/package/spatimesh-android`: the
program and libraries into the APK's library folder, the resources, `run-android.sh` (as `run.sh`) and the fonts'
setup into its assets, stamped with the release and the program's checksum. The app unpacks them into
`files/spatimesh-chromium` at start, again only when the stamp changes, the stamp last; once it is there the
launcher's SpatiMesh is Chromium (`crates/spatiand/src/own.rs`; the launcher re-reads its applications each time it
opens, as on the Deck), started through `/system/bin/sh run.sh`, as nothing in the app's files may be run itself.
Its libc++ is linked in whole (`android-libc/0011`) and it finds its resources by `SPATIMESH_ASSETS`
(`android-libc/0010`). Different from the Deck, each by what Android has not got, each to be closed:

* **The sandbox is Chromium's second layer alone** (`android-libc/0013`, 2026-11-08). Termux runs Chromium with
  `--no-sandbox` (its 1001; an earlier line here wrongly said the filter was on); SpatiMesh keeps the seccomp filter
  on every process, a tab reaching files only through the browser's broker, as on the Deck. The Deck's first layer
  (namespaces, or the setuid helper) Android lets no app have, so the zygote starts without it. What bionic does that
  glibc does not is allowed as for Chrome on Android (thread clone flags, prctl options, memfd seals, PI futexes,
  per-thread clocks); Chrome on Android's own baseline is not used, as it lets a tab open files and leaves them to
  SELinux, which here would be the room's own domain. bionic reads `/proc/self/stat` for the main thread's stack on
  every `pthread_getattr_np()`, which a sandboxed tab may not, and Blink stops the tab when that fails: it is asked
  once before the sandbox and answered from then on (`base/spatiand_main_thread_stack.cc`). `chrome://sandbox` on the
  Beam Pro: Seccomp-BPF yes, with TSYNC; layer 1 none. Tried sandboxed: Wikipedia, BBC, GitHub, YouTube, a WebGL
  page, and a 720p H.264 film (184 frames in 6 s, none dropped).
* **It draws with the GPU** (2026-11-08, `android-libc/0014`): ANGLE, linked into the program, on Android's own
  Vulkan loader (`angle_use_custom_libvulkan = false`; on Linux ANGLE looks only beside the program for one of
  Chromium's) and so on Adreno's driver: on the Beam Pro `chrome://gpu` says compositing, rasterization and WebGL
  hardware accelerated, `ANGLE (Qualcomm, Vulkan 1.1.128 (Adreno (TM) 710))`. Android's EGL and Vulkan make no
  Wayland surfaces, so each frame is drawn off screen.
* **Its frames reach the room without a copy** (`android-libc/0021`, `android/eglshim`): each is copied on the GPU
  into an Android hardware buffer, the buffer sent once to the room through a socket that stands as a dmabuf's
  file, under Spatiand's own modifier (`0xf500000000000001`), which no real dmabuf has. The room's dmabuf global
  offers RGBA and RGBX with that modifier, and when Smithay asks EGL for the image, the room's EGL shim reads the
  buffer from the socket and makes the image through `EGL_ANDROID_image_native_buffer`: nothing is copied in memory
  on either side. ANGLE takes such buffers as EGLImages on Android's libc (its own
  `linux/AHardwareBufferImageSiblingVkSpatiand`, as its Android build does; Vulkan's import from Android's buffers
  turned on); the buffer allocator's mapper is loaded before the GPU sandbox, which keeps the vendor's libraries
  out. Each frame's fence (a sync file) goes down the buffer's socket, which the room keeps, just before the frame is
  committed, and the room's GPU waits for every fence that has come before it draws (`android-libc/0024`,
  `crates/spatiand-android/src/android/explicit_sync.rs`): Android's buffers carry no fences of their own, and
  Chromium's Wayland host gives fences only through `wp_linux_drm_syncobj_v1`, which needs DRM. Where the room
  offers no such modifier the frames are read back into shared memory as before (`0014`), now as RGBA through a
  pixel buffer (`0020`): asked for BGRA, ANGLE had converted one pixel at a time, 190 ms a frame. Measured in the
  Beam Pro's room (`tools/beam-stand-in`, below), a full-window canvas animated every frame: 4.6 frames a second
  read back as at first, 23 read back as RGBA, 55 to 57 in hardware buffers with the room presenting 60. Scrolling
  Wikipedia by script, 32 frames a second while Chromium waited for its own fence (on its GPU process's main thread,
  behind 10 ms of tile raster), 52 with the fence handed to the room; by wheel, about 43. What is left is that
  raster: the Beam Pro's GPU paints new tiles slower than the Deck's. WebGPU is on since 159 (Cromite's
  `Disable-WebGPU` dropped), and works on the Beam Pro as on the Deck since 2026-12-11: Dawn reaches Adreno's
  Vulkan in the GPU sandbox (`android-libc/0030`, `0031`), and Chromium's Linux rule, which takes Dawn's Vulkan only
  with the Vulkan-GL interop, has it there (`0032`): entry 186 lets ANGLE on Adreno's Vulkan driver through,
  Chromium's own Vulkan starts without X11 and dmabuf, and every semaphore the interop shares is a sync file
  (Adreno has no opaque ones), waited on and made on the GL side through `EGL_ANDROID_native_fence_sync`. Seen as a
  room window: adapter `qualcomm`/`adreno-7xx`, a WebGPU triangle in a page at 58 frames a second, "WebGPU
  interop: Hardware accelerated", the GPU process sandboxed.
* **The GPU process is sandboxed too** (`android-libc/0016`): Chromium's Linux GPU sandbox gave up because Adreno's
  driver has started threads by then; here the filter goes on every thread at once (TSYNC), the broker is given
  what the driver, Android's Vulkan loader and MediaCodec open as they run, binder (which works only for the process
  that opened it) is opened before the sandbox by one decoder made and let go, and the few calls Android's libc and
  driver make that glibc does not are allowed as Chrome on Android allows them. On the Beam Pro `chrome://gpu`:
  Sandboxed true, everything still hardware accelerated, and H.264, VP9 and HEVC decoded by Qualcomm's decoders
  from inside it. Every session's GPU process ended once, two minutes after it started (exit 5, a CHECK): collecting
  Dawn's information asked for the program's path of `/proc/self/exe`, which the broker does not read; it is asked
  before the sandbox now and remembered (`android-libc/0022`). Android has no D-Bus either, and Chromium no longer
  tries one at every turn (`0023`).
* **Sound, as on the Deck, through the room** (2026-11-08, `android-libc/0012`): there is no PulseAudio, so
  Chromium's Linux audio has a backend of Spatiand's own (`media/audio/spatiand`). Every stream goes to the room's
  `spatiand-sound` under the name of the sink its tab is in, `spatiand.window.<slot>`, which patch 0007 makes the
  tab's output device from `spatiand-sinks` as on the Deck; the room gives each SpatiMesh window a slot keyed by its
  process and surface, writes `spatiand-sinks`, and places the sound at the window through the HRTF, under the
  window's mute and volume. A tab moved to another window has its streams opened again under that window's name;
  a stream for the default device (a tab not yet routed) is heard at SpatiMesh's newest window. The microphone is
  the room's too: `spatiand-mic` (`crates/spatiand/src/own.rs`, `mic`), recording while a page listens, with
  Android's echo cancelling and noise suppression. Tried with a stand-in room on the Beam Pro: a 660 Hz tone came
  through whole under its window's sink, a 7 s tone moved to another window's sink mid-play with nothing lost, and a
  page heard a 440 Hz tone from the stand-in microphone. The room's half (each window's slot) runs only with the
  glasses on, as the room does nothing per frame without them.
* **Video on Android's hardware decoders** (2026-11-08, `android-libc/0015`): Chromium's Linux GPU process decodes
  only with VA-API and V4L2, so here its media client is Spatiand's, MediaCodec through the NDK in the GPU process,
  offering what this machine has a hardware decoder for (on the Beam Pro: H.264 Baseline to High, HEVC Main, VP9
  profile 0, up to 4096x4096; no AV1, which stays off as on the Deck without one; Android's software decoders are
  left to Chromium's own). Each picture, NV12 or I420, is copied into a frame of memory, which reaches the page as
  shared memory and the GPU as a texture: a copy or two more than the Deck's dmabufs. `chrome://gpu` says video
  decode hardware accelerated; 720p H.264, VP9 and HEVC played 146 frames in 5 s, none dropped, through
  `c2.qti.avc.decoder` and `c2.qti.hevc.decoder` (Android's log), and the pictures came out right. Ten-bit video
  (HEVC Main 10, VP9 profile 2, HDR) too (`android-libc/0017`): asked of the decoder as P010, which Chromium's frames
  take as they are, with the stream's colour space and HDR metadata; 720p clips of each played 150 frames in 5 s,
  none dropped, with the colours of the eight-bit decode. MediaCodec reaches Android's media service by binder,
  opened before the GPU process's sandbox (below). A trap for whoever measures this headless: a video alone on an
  emptied page drops about 60% of its frames whichever decoder plays it, software too; on a page with other
  content it drops none.
* **The pictures stay on the GPU** (2026-11-17, `android-libc/0028`, with the sandbox's part in `0016`): 1080p
  at 60 frames a second was too much for the copies above (HEVC played at 45 frames a second, 150 dropped). Now
  the decoder draws into an `AImageReader`'s Android hardware buffers (`AIMAGE_FORMAT_PRIVATE`, YUV in the GPU's
  own layout); each picture becomes a shared image (`SpatiandHardwareBufferImageBacking`: an external texture
  bound to an EGLImage of the buffer, the GPU waiting on the decoder's fence) that the compositor samples as it is,
  and the buffer goes back to the decoder once the page lets its frame go, as the Deck's VA-API pictures stay on its
  GPU. ANGLE takes such a buffer through a Y'CbCr conversion and the external format Vulkan knows it by, as its
  Android build does (`AHardwareBufferImageSiblingVkSpatiand`). Two things the numbers turned on: pictures are drawn
  into the reader one at a time (one drawn while the one before was still in the reader's queue replaced it, and
  60-frame H.264 reached the page at 42 frames a second), and the reader holds 24, the renderer's own cap (with ten,
  60 frames a second played at 36). Where a reader cannot be had (no GPU channel, a codec that will not draw into
  one) the pictures are copied out as before. Found the same day: in the sandbox every decoder failed to start
  (NO_MEMORY), so films were decoded in software: the codec service takes MediaCodec's input in Android's shared
  memory, which Android's libc opens as `/dev/ashmem<boot_id>` after reading the boot id, both now given to the
  broker. Measured on the Beam Pro: 1080p60 HEVC at 59 frames a second, 2 to 9 dropped. Not measured: ten-bit pictures (P010) through the reader, 4K, and anything in the glasses.
* No D-Bus: libdbus asks for a system bus at its build folder's path and finds none, as there is none to find.
* **Bluetooth** (`android-libc/0025`, `android/src/id/prasetya/spatiand/BluetoothBridge.java`): Chromium's Linux
  build reaches Bluetooth through BlueZ on D-Bus, which Android has not got. Its adapter here is Android's Bluetooth
  LE, reached through the Spatiand app: an abstract socket, `spatiand-bluetooth`, that only the app's own processes
  may use, carrying one JSON object a line each way (scanning, GATT connections, services, characteristics and
  descriptors read and written, notifications: what Web Bluetooth asks for). Web Bluetooth stays as on the Deck:
  behind "Experimental Web Platform features" (Linux has it as experimental; `--enable-blink-features=WebBluetooth`
  turns it on alone), and a site may ask only once allowed to (Cromite's site setting, blocked by default). **The
  owner's decision (2026-11-09):** Chromium's default for now; at the next monthly update (done at 157, 2026-11-14),
  Web Bluetooth on by default on all three platforms (stable in Blink on Linux, Cromite's setting asking; the Mac's when its SpatiMesh is
  Chromium). Tried on the Beam
  Pro with both on: `navigator.bluetooth.getAvailability()` is true, and the bridge asks Android for its Bluetooth
  permission (BLUETOOTH_SCAN and BLUETOOTH_CONNECT, not for location), which the buddy answers on the phone once.
  With it answered, `requestDevice()` scans through Android (its log: a scan started for `id.prasetya.spatiand`)
  and the chooser lists what is near: twelve devices in 20 s, through DevTools' `DeviceAccess`. Connecting and
  reading a device are untried: none near is ours to connect to.
* **Testing in the Beam Pro's room without the glasses**: `tools/beam-stand-in/run.sh start` makes a display from
  adb (the shell may make public ones) that the app takes as the glasses' (`MainActivity.glassesDisplay`, by its
  name): the room draws its world there with a headset that is not there and lets go of the hosts while it lasts,
  as a host shows its windows to one viewer at a time; `run.sh shot` saves what it shows. Its display group sleeps
  with the phone's screen (a locked phone dozes within the minute and the picture is black; the room goes on
  presenting, and frame counts in its log hold): wake it (`input -d <id> keyevent KEYCODE_WAKEUP`, which lights the
  phone's lock screen too) just before a picture. Asleep long enough, Android freezes the app as one in the
  background; bringing it forward (`am start`) thaws it.
* **Choosing files** (`android-libc/0019`, `crates/spatiand-choose`): there is no desktop portal on Android to ask, as
  there is on the Deck, so a page's file input, Save as, a folder to upload or an extension to load ask Spatiand's own
  chooser, a window of the room carried as `libspatiand-choose.so` and run as a program that writes what was chosen, a
  path a line (`--mode open|open-multiple|folder|save`, `--dir`, `--name`, `--accept`). It is SpatiMesh's picker
  as a program: places, the folder's lines (the cursor starts on them, and finding moves it to the first found, so
  Enter takes it), a field to find in or type a path into, several marked then chosen (Enter marks the file it is on,
  Control-Enter -- Command-Enter on the Mac -- chooses the marked, and the hint under the list says so: "[Enter] Mark",
  "Unmark", "[Ctrl+Enter] Choose 2"; until 2026-12-05 it said Enter opened), a name to save under (asked
  before writing over a file). Tried in the Mac's snapshot room by script (a file found and taken, a page saved, two
  marked and chosen) and on the Beam Pro from SpatiMesh: its window opened in the room, a choice reached the page,
  closing it was a cancel. Android's own shared storage (Download, Pictures) is offered, and downloads go to its
  Download folder (`run-android.sh`), only once Spatiand has "All files access", which the app asks for on Android's
  own page (`MainActivity.askForAccess`; android/setup.sh grants it from a computer).

  **The remotes** (2026-11-27; the owner: "do make this for 159. spatimesh is spatiand app"). The chooser is the
  same program on all three platforms, carried beside the storage service, and offers SpatiShelf's remotes (SMB,
  SFTP, cloud drives: the storage service's, `storage/`) under the places: asked for on a thread of the chooser's
  own, so that its window is there at once and the remotes come when the service has said (one quiet line where it
  cannot be reached). A remote's folder is listed the same way, "Loading..." until it comes, and found in, filtered
  by kind, marked in and gone up from as this machine's are; `remote:path` typed goes there, and `--dir remote:path`
  begins there. Chromium understands only paths of this machine, so the chooser does the transfers, with rclone,
  and writes paths of this machine as ever:
  - **Opened** from a remote, a file, the files marked (several may be here and there) or a folder with all that is
    in it are fetched into `spatiand-choose/fetched/<choice>/` in the buddy's cache folder on the disk (`~/.cache`,
    the Mac's `~/Library/Caches`, the app's runtime folder on Android, its `files/run` on the disk -- not the runtime
    folder elsewhere, in memory on the Deck),
    the window saying what, from where and how far, with a Cancel (or Escape) that stops
    rclone's job, takes away what came and goes back to choosing. A fetch is kept a day, for a page that uploads
    what it was given a while later, and taken away by the next chooser to start.
  - **Saved** to a remote (Replace asked first where the name is taken there, as here), the path written is
    `.../spatiand-choose/outbox/<choice>/<name>`, and a sender is started on its own (`spatiand-choose --send <file>
    <remote:path>`: its own process group, no standard stream, so that Chromium's reading of the chooser's output
    ends with the chooser). It waits until Chromium has written the file there -- a download or Save as as
    `<name>.crdownload`, a page's File System Access write as `<name>.crswap`, each renamed to `<name>` when whole --
    and nothing in the folder has changed for two seconds; while a temporary file is there it waits as long as that
    takes; an empty `<name>` that nothing was written through (the File System Access API makes it as it is chosen)
    is waited on half a minute; nothing at all in half an hour, the save was cancelled. Then it moves what is there
    to the remote (`operations/movefile`; a page saved complete with its `_files`, or under a name Chromium gave it,
    goes beside it), trying again four times over three minutes, and says so on the room's card ("Saved report.pdf
    in Drive:Documents"). What it could not move stays where it is for a week, and its log,
    `.../spatiand-choose/send.log`, says where.
  - **A page's folder is asked about (2026-12-28).** A web page saved with its files has them in a folder beside it,
    `<name>_files`, by which its links find them. Where one of that name was there already the files went into it,
    over those of the same names, unasked; in a folder of this machine, where Chromium writes it itself, as well. The
    owner: **"add the asking"**. The chooser looks for it before anything is given to Chromium, and says "The folder
    for this page's files is here already: press Replace to write over what is in it" (or, the page there too, one
    question for both). Replace: the files go in, and what else is in it stays. Cancel, or Escape: nothing is
    written, the page neither. There is no "keep both", as a folder by another name is not the one the page names:
    saving the page under another name keeps both. The chooser is not told that a page is saved: it knows by the kinds
    Chromium asks for (a page's three ways, html among them twice). The phone's Chromium saves no page with its files.
    Known limit: a name with a character that Chromium changes (`a:b`) is looked for as it was typed.
  - **A page's file is kept in step (2026-12-05).** A page's File System Access write keeps the file's handle and
    writes it again where it was chosen -- SpatiMesh's PDF viewer at every Save after a Save as... into a remote, a
    web editor at every save of its own -- and the API writes only a file that is there: moved away, the next Save
    failed. The sender tells a page's write from a download by what it was written through, as the folder's own
    events show it (`notify`: inotify on Linux and Android, FSEvents on the Mac; its swap file lives a moment, between
    two looks): `<name>.crswap` and no `.crdownload`. A page's file is copied (`operations/copyfile`), kept, and each
    later write, once whole and still for two seconds, copied again and said on the card, for as long as the
    program that asked runs (the chooser gives the sender its own parent's process) and at most a day after the last
    write; its last write is sent before the sender ends, and a write that could not be sent keeps the folder, as
    above. A download is moved away as before: a film saved into a remote is not kept here. With the program that
    asked known, the API's empty file is waited on as long as it runs and never sent as it is -- sent after half a
    minute, an empty file could replace the remote's that the buddy had said Replace to -- and the sender stops
    waiting as soon as that program has ended with nothing whole written, rather than half an hour later.
  - **Chromium's sensitive folders (patch 0044, 2026-12-05).** The File System Access API refuses a page anything in
    the cache folder (`~/.cache` and `$XDG_CACHE_HOME` on Linux, `~/Library` on the Mac), where the chooser's own
    folder is on those two: a page's picker given a fetched file or an outbox path asked again, and its save into a
    remote never came (found by `tools/spatiloupe-pdf-e2e.py`'s `saveas-replace`: Chromium's log, "Blocking access
    to .../spatiand-choose/outbox/... because it is inside .../.cache and it's kBlockAllChildren"). Downloads and a
    page's file input do not ask the API, so only pages' pickers were refused. Chromium's list now lets pages have the
    children of the chooser's `fetched/` and `outbox/`, the chooser's folder found as `own::base` finds it, from the
    environment the chooser inherits from the browser (`SpatiandChooserFolders()`: Android's `$XDG_RUNTIME_DIR`, the
    app's `files/run`, never refused there; the Mac's `~/Library/Caches`; else `$XDG_CACHE_HOME` or `~/.cache`); the
    two folders themselves, and the rest of the cache, stay refused.
  - Chromium asking to begin where its last choice was -- one of these folders -- begins in the remote that folder
    stands for (`.spatiand-place` in it). So does any folder another Spatiand application marks the same way
    (`spatiand_storage::mark_stands_for`): SpatiLoupe's copy of a remote's PDF, whose folder SpatiMesh's Save as...
    begins in (patch 0043), begins it in the remote's folder the PDF came from.

  **Tried** on deepmagpie: the chooser's tests with a stand-in remote (listing, finding, kinds, marks across places,
  the cursor kept where the remotes come in over it, fetches stopped and the window closed while fetching, Replace,
  the sender's waiting on `.crdownload` and `.crswap` files, an empty file, nothing written, tries again); the same
  with the real storage service on an rclone `alias` remote (`with_the_real_storage_service`: a slowed fetch told
  as it goes, a folder whole, a download written in parts and renamed, sent byte for byte); and
  `tools/spatiand-choose-e2e.py` in the snapshot room, the chooser's output read through a pipe as Chromium reads it
  (the remotes' marks, "Loading..." for a WebDAV remote that does not answer, a remote folder, the progress, a fetch
  stopped, a folder chosen, Replace and a save sent by its sender after a simulated download, no service to be had).
  **Not tried:** SpatiMesh itself asking it with remotes (its Chromium side is changed separately), a real cloud or
  SMB remote, the Mac, the Beam Pro, the glasses.
* **Crashes leave minidumps** (`android-libc/0018`): Chromium's crash handler is carried as `libspatimesh_crashpad.so`;
  a tab crashed on purpose (`chrome://crash`) left its `.dmp` in `$XDG_CONFIG_HOME/chromium/Crash Reports/pending`.

## Chromium on Spatiand's data (2026-10-30)

Chromium keeps its own menus, profile menu, bubbles and settings; what they show and change is what
every Spatiand machine shares. All of it is `chrome/browser/spatiand/` (patch 0009) with a few lines of
hooks, reading and writing the shared folder's files, so every machine and spatiand-host agree:

| What | Where it is shared | Chromium's side |
|---|---|---|
| Profiles: name, colour, order, lock | `apps/spatimesh/profiles/<id>/profile.json` | `profiles_sync`: `default` is `Default`, another is `Spatiand-<id>`; listed without being opened until they are used; added and removed both ways |
| A profile's lock | the same file (salted hash) | `profile_lock_dialog`: its own window, PIN or password, before any of that profile's windows shows; again after its last window closes |
| Bookmarks | `profiles/<id>/bookmarks/<id>.json` | `bookmark_sync`: the bookmark bar is the top level, Other bookmarks the folder `other`; fractional order keys as spatiand-host's side makes them |
| History | `profiles/<id>/history/<machine>-<YYYY-MM>.json`, `forgotten-<machine>.json` | `history_sync`: this browser's own machine id; last 90 days taken in as real visits |
| Where a profile is open | `profiles/<id>/hold/<machine>.json`, `profiles/<id>/session.json` | `profile_hold`: one machine at a time; opening it elsewhere moves it there, windows and tabs included (patch 0049, below) |
| Logins | `profiles/<id>/cookies-sealed/<site>.json` | `cookie_sync`: written by the machine that holds the profile, a site's cookies always as a whole set; taken as they are by the next (until 0049: a three-way merge, cookie by cookie). A site logged out of keeps a file that says so (the fifth batch, below). Each value sealed with SpatiKey's key (0080); nothing that is not sealed is taken, and the plain `cookies/` of before is removed (2026-12-30) |
| Search, zoom, restore, bookmark bar, developer mode | `settings/<name>.json`, `profiles/<id>/settings/` | `settings_sync`; a zoom at or under zero is not applied, one beyond Chromium's own (25 % to 500 %) is brought to it (0075, 2026-12-30) |
| Chrome extensions | `profiles/<id>/extensions/<ext>.json`, `extension-files/<ext>/` | `extension_sync`: a store extension is fetched on the next machine; one loaded from a folder comes with its files if its manifest has a `key` (which is what keeps its id the same) |

What only this browser needs is in `local/spatimesh-chromium/`, which is never synced. Passwords and
passkeys are not here at all: docs/spatikey.md, "SpatiMesh on Chromium".

**Visited links, light and dark, and the machine's extensions (patches 0013, 0014).** Cromite's "Disable visited pseudo
class" is undone: Chrome's own per-site `:visited` stands, a link followed in one tab updating others of that site
without a reload. Light or dark is `look` in Spatiand's prefs.toml, read every second as its other applications read it,
in place of the desktop portal. What the machine's packages put in `/usr/share/chromium/extensions` (KDE's Plasma
Integration, on a Deck) is not installed.

**The same look on the Beam Pro (patch 0018, 2026-11-09).** The owner found SpatiMesh light there, its
profile's colour beige, its type small, and black about its windows. Patch 0014 hands Spatiand's look to the
toolkits' settings providers, and the Beam Pro's build has no toolkit: the look was read every second and went
nowhere. Where no toolkit is loaded it is now the system's settings itself (a settings provider of its own, in
`ui/linux/dark_mode_manager_linux.cc`); with one, as on the Deck, nothing changes. The toolkit-less UI's type is 13
pixels, the size KDE's toolkit gives it on the Deck, where Chromium's own default is 12; and its fontconfig is set up
as a desktop's (`third_party/chromium/android-fonts.conf`: a pattern naming no family is sans-serif, the families
pages name are the generic ones, type hinted lightly). The black was of two kinds. The band
round every window was the room's: Chromium draws its own frame, with a shadow outside the window it declares (16
pixels each side, 10 above, 32 below), and the room drew whole surfaces opaque. It draws a window's declared geometry
alone now, its pointer and menus counted from it (`window_part` in `crates/spatiand/src/scene.rs`), on every
platform. The blocks inside pages were Chromium's own: re-rastering part of a tile into the tile's existing buffer left
the rest of that buffer as whatever the GPU had there -- black, coloured speckles, the page shifted, a dropdown's list
in the page, in the page's own picture. `run-android.sh` turns partial raster off (`--disable-partial-raster`), which
cured it in the same test: **a workaround**, whole tiles re-rastered where part would do; the fix is to find why a
tile's buffer does not keep its content on this path (ANGLE on Adreno's Vulkan, the Linux shared images built for
Android's libc).

Still open there: a page believes it sits at the screen's corner (`event.screenX - clientX` is 0, its screen
1291x685, its window barely taller than its viewport; a `<select>`'s list, which opened at the window's top left
rather than under the element, has its right place since patch 0024); and YouTube opens, besides its video's
routed stream, a short mono one under SpatiMesh's default name that the router does not reach -- the room now hears
it as the newest window's (`own.rs` `sound::route`), which is right when YouTube is in the newest window. The fix for
that one is to route a stream when it is made, for every frame of the tab, rather than the main frame's every half second.

**Bounce tracking no longer deletes all history (patch 0016).** Cromite's `DATA_TYPE_SKIP_SSL_HOST_STATE` was `1 << 28`, the
same bit as Chrome's `DATA_TYPE_HISTORY`, and bounce tracking adds it to every clearing of a tracker's state: at most
hourly, as soon as a site was due, usually just after a start. History has no per-site filter, so each one emptied the
profile's history and wrote an all-time entry to `forgotten-<machine>.json`. Such entries are from `-9.2e18` to `9.2e18`;
a person clearing all history writes `from` 0. To reproduce, age `timer_last_fired` and the `bounces` times in a copy
of the profile's `DIPS` database and start it: the cleanup runs within seconds. Since Chromium 159 (2026-12-09)
the patch that brought the bit, Cromite's base/0152, is dropped altogether, and the mend with it.

**WebGL is allowed by default (patch 0032; 2026-11-20).** Cromite's "Add webGL site setting" (in
`patches/base`) blocks WebGL for every site unless allowed one by one, so a page asking for a context
got none and said the browser had no WebGL (spatiand.com's room), while chrome://gpu showed WebGL
hardware accelerated. Upstream Chromium allows it; so does SpatiMesh now. The per-site setting stays,
to block WebGL where wanted, as patch 0001 does for the JavaScript JIT.

**Files are chosen in the room's own chooser, on every system (patch 0034; 2026-11-27).** The owner:
"do make this for 159. spatimesh is spatiand app". A page's file input, Save as, a download's place and a
folder to upload ask `crates/spatiand-choose` (a window of the room, run as a program that writes what was
chosen) wherever the room says its programs are (`SPATIAND_APPS_DIR`, which it gives every program it
starts, on every system since `own::apps_dir`): `spatiand-choose`, or `libspatiand-choose.so` in an APK's
library folder. Outside the room, the desktop's own dialog, as before; where there is none either (Android's
libc, the Mac), the room's chooser all the same, which cancels when it is not found -- no dialog at all would
be called on. It replaced android-libc/0019 (the Beam Pro's) and the Mac port's own copy (mac/wip/linux-ui.patch
keeps only its BUILD.gn conditions); until then the Deck's SpatiMesh asked the desktop portal. Tried in
the Deck build's test room: the file input opened the chooser and the page got the file typed into it.
Two fixes found on the Mac (2026-12-09) and folded into 0034 the same day: with no D-Bus the room's chooser
is asked even where a LinuxUi exists, as that is the fallback one whose dialog is nullptr (Save as ended the
Mac's browser when the chooser was not in `SPATIAND_APPS_DIR`); and a choice is answered with the file type
the caller offered first (1-based), not 0, which a page's Save as (Ctrl+S) reads as no kind of page
(`SAVE_PAGE_TYPE_UNKNOWN`, a CHECK in `GetMimeTypeForSaveType`) -- that one ended the browser on every
system, the Deck in the room too. Tried with the Deck build of 159 in deepmagpie's test room: Save as
through the chooser wrote the page, and a file input got the file typed (`spatimesh-159/test/stable58/final.txt`).

**A page inside another application's window (patch 0035; 2026-11-27).** The owner: "the build true webview,
spatiloupe use webview for chromium best for. this can be useful in future". The room keeps places in its
applications' windows for other applications' windows (`spatiand_xr_v1` 13, `spatiand_xr_embed_v1`, the
room's `crate::embed`); a viewer asks it for a page of SpatiMesh's in one (`ask_system` `open_embedded`,
`App::show_page` in the SDK), and the room starts SpatiMesh as an application's window -- no tabs, no address
bar -- with `--spatiand-embed=<the place's token> --app=<address>` (a `file:` address for a PDF, shown by
Chromium's own viewer). The token goes from that start's command line (the one forwarded to a running
SpatiMesh) with the window's creation (`BrowserWindowCreateParams`) to its Wayland toplevel
(`PlatformWindowInitProperties`), which says it before its first commit (`set_embedded`): never a window of
the room's own, and offered the place's size from the start. The protocol is bound at the newest both sides
know (13), every event of it listened for; patch 0020's copy of the protocol is the room's version 13.
Tried in the Deck build's test room: the SDK's `examples/embed --page file:///...pdf` showed the PDF in its
place, no tabs, no bar. SpatiLoupe shows its PDFs this way (docs/spatiand-apps.md, "SpatiLoupe's PDFs, shown
by SpatiMesh's viewer"; `tools/spatiloupe-pdf-e2e.py`); a SpatiMesh without this patch -- the installed
ones until the 159 build -- takes no notice of `--spatiand-embed` and opens the PDF in a window of its own,
which SpatiLoupe, its place still empty after 10 s, leaves be and says so. **Put away with its holder**
(2026-12-23): the window in a place is told xdg-shell's `suspended` with the window it is in, and that it is
shown again with it (`Spatiand::tell_away`), and draws again some 40 ms after; and while its place has no size
(SpatiLoupe's while its carousel slides) or no rectangle yet, as nothing of it is drawn then either (2026-12-24). Chromium takes the state there --
`WaylandToplevelWindow::MaybeUpdateOcclusionState` -- but the page in a place's window stays visible
(`document.visibilityState`, read over DevTools before, during and after): a page that moves drew on at a third
of its pace while its holder was away, 97 pictures in 9.6 s (`tools/spatiloupe-pdf-e2e.py`, `awaypage`); a PDF,
which does not move, drew none. The occlusion of a place's toplevel does not reach its page: to be seen to in
the next build.

**The PDF viewer in the room's own look, and no Google Drive button (patch 0036; 2026-11-27).** The owner,
of SpatiLoupe's PDFs shown through SpatiMesh with Chromium's own tools: "yes restyle", one design language
with the room's applications. The viewer's toolbar, side panels (the pen, highlighter and eraser, their sizes
and colours), menus and fields take the room's colours (`ui::theme` of `crates/spatiand-app`: ground, panel,
ink, hint, mark, selection, separator) and Roboto, defined once in `elements/shared_vars.css` and followed by
the viewer's own variables; dark as the room is by default, light as its look says (patch 0014), where the
viewer was dark only. The ground around the pages is the room's (`pdf_viewer.ts`, and `pdf_util.cc` for the
first frame). Save to Google Drive is off by default (`kPdfSaveToDrive`). Seen in the Deck build's test room,
dark and light, with the drawing tools open.

**A scanned PDF's words, read by the room's own reader (patch 0037; 2026-11-27).** With SpatiLoupe's PDFs shown
by SpatiMesh's viewer, SpatiLoupe's Live Text on PDF pages (the owner, 2026-11-19: "I want it can select text from
images (also on image of pdf)") is the viewer's: Chromium gives a page that is only a picture the words read in it,
to be chosen, copied and found as a page's own (searchify), through its OCR service -- Google's Screen AI library,
which the room has not got. That service is answered by hemera (`chrome/browser/spatiand/ocr.cc`, bound in
`BindScreenAIAnnotator`): the page's picture to `POST /v1/ocr` with the room's AI settings (`apps/ai.json`: hemera's
address, the reading model, the first and second languages then `auto`; nothing is sent while "read text in pictures
by itself" is off), its lines and words back in Chromium's form; a reader still starting (503) is asked again after
the wait it says. The firewall lets it out under its own annotation (`spatiand_ocr`, in `rules.xml` and
`annotations.xml` -- without the latter it is aborted as a request of no name). Only how many lines were read is
logged. Tried in the Deck build's test room with a page that is a photograph of text: hemera read its five lines,
and select-all and copy in the viewer gave them, line for line. Live Text's translation, and reading only when
asked, are patch 0038's.

**Live Text in the page's menu: the text chosen translated, a scan read when asked, a PDF's page told to the room
(patch 0038; 2026-11-27).** The owner: "build live text into spatimesh pdf viewer". On any page and in the PDF viewer
alike:

- **Translate**, in the menu of text chosen (`chrome/browser/spatiand/translate.cc`): translated by hemera's everyday
  model (the AI settings' `models.everyday`) between the buddy's two languages (`text_in_pictures.first_language`,
  `second_language`) as SpatiLoupe's Live Text did -- the same two questions as
  `crates/spatiand-voice/src/hemera/translate.rs`: which language the text is in, then the text, its lines numbered,
  into the one the rule gives (the first into the second, anything else into the first), each line put back where it
  was, digits kept -- in a window of its own in SpatiMesh's look: "Translating…", then "In <language>", the
  translation (to be chosen from), **Copy** ("Copied.") and **Done**; what went wrong, in words. The text is kept as
  the page gave it: Chromium's search item rewrites the menu's text (line breaks to spaces) before any command runs,
  and the 4B model then took five lines for one sentence. Only lengths, the language and the time are logged. The
  firewall lets it out under `spatiand_translate` (`rules.xml` and `annotations.xml`, hash 45551160).
- **Read the text**, with "read text in pictures by itself" off: nothing is sent, as before, but a page whose
  pictures of text were left unread has the item in its menu; chosen, that page (by its address, in that tab) is read
  from then on and loaded again, its pictures being asked about once, as it loads. The annotator is now bound by frame
  (`BindOcrAnnotator(frame, ...)`), its tab keeping what was left unread (`TabReading`).
- **A full-page PDF's description** for the room's assistant and dictation (`describe.cc`): its page most on show,
  by the PDF's own text through `pdf::PDFDocumentHelper` (`GetMostVisiblePageIndex`, `GetPageText`; a scan's words
  too, once read), "Page N" first, where a web page's is its body's text; the page's script reaches none of a PDF's.
  The room asks the window inside a place as well as its host (`embed::ask_description`), so SpatiLoupe's PDF is
  described with its page's words again.

Tried in the Deck build's test room (build 74) with the photographed page of patch 0037, hosted by the SDK's embed
example and by SpatiLoupe: chosen, Translate gave its five lines in Indonesian, line for line (hemera's 4B model in
1.1 to 7.8 s), Copy put them on the room's clipboard; with reading by itself off nothing was sent, Read the text was in
the menu, and chosen, hemera read the five lines and select-all and copy gave them; SpatiLoupe's description was its
own sentence and then "Page 1" and the five lines. Not done: a word hemera was unsure of is not marked in the viewer
(SpatiLoupe dotted it), and Live Text on pictures in web pages; the Mac's build needs the wip's `IS_MAC_LINUX_UI`
for these (and 0037's) `IS_LINUX` conditions at the 159 port.

**A download saved into a remote says where it is (patch 0039; 2026-11-27).** The owner: "How can it land in
deleted? New download just say ad where it's downloaded." A download saved through the room's chooser (patch 0034)
into a remote is written by the browser into the chooser's outbox (`.../spatiand-choose/outbox/<folder>/<name>`),
and the chooser's sender moves it from there to the remote once it is whole; the browser, finding the file gone from
where it put it the next time the downloads page looked, said "Deleted". The sender now leaves a record of where it
went (`.../spatiand-choose/sent/<folder>.json`: `in`, the remote's folder, `to`, the file there; kept 90 days,
`crates/spatiand-choose`'s `remember_sent`), and `chrome/browser/spatiand/saved_in.cc` reads it off the UI thread
once the download is finished -- again every 5 s while it is still being sent, for half an hour -- and keeps it on
the download: the downloads page says "Saved in Drive:Documents" where it said "Deleted", the item stays active and
has no Show in folder (the file is not on this machine), and the downloads bubble's status says the same. The bubble's
update service, which hears of every download, and the page both ask for it. Tried in the Deck build's test room
(build 75, `tools/spatimesh-saved-in-e2e.py`): a page's download link, the chooser asked where (prompt for each
download on), `scratch:Docs` typed and the file saved there; the remote had it byte for byte, the record was left, and
the downloads page said "fresh.bin  Saved in scratch:Docs". Not seen: the bubble -- the toolbar's downloads button
pressed in the test room showed no bubble, with or without this patch's text (not looked into); the Mac and the Beam
Pro (the Mac's wip needs `IS_MAC_LINUX_UI` for these `IS_LINUX` conditions too, at the 159 port).

**The PDF viewer's own Save, and its pages edited as in macOS Preview (patches 0040 and 0041; 2026-12-04).** The
owner, editing a PDF in SpatiLoupe on the Mac: "can it add page from other image or pdf. Apple preview can... add
pages, delete pages"; and of saving through the download button, its "with or without your changes" menu and a second
dialog to replace the file: "just ugly and not ready for common people". 0040: the download button and its menu give
way to Save (a disk, greyed until something changed) and "Save as...". Save and Ctrl+S write the document with every
change straight over the `file://` it was opened from -- no chooser, no question:
`chrome.pdfViewerPrivate.saveToSource`
(`chrome/browser/extensions/api/pdf_viewer_private/spatiand_save_to_source.cc`) writes only the calling viewer's own
stream's original file, never a path from the page; refuses an embedded PDF, anything not a PDF and anything over 512
MB; and, on the thread pool, follows a link to its target, writes beside it, flushes, gives it the file's owner and
group, mode, extended attributes and ACLs, renames over it and syncs the folder -- or, for a file with more than one
name (a hard link), another owner's, or one in a folder that cannot be written in, writes into the file itself
(0043). A file that cannot be written (read-only, gone, no space) is said in the viewer's note, which offers Save
as.... Save as... uses the room's chooser -- begun in the PDF's own folder under its own name, titled as a save is
(0043) -- and keeps what was chosen: later Saves write there without asking; a PDF from the web has no file of its
own, so its first Save is a Save as..., begun in the downloads folder. What is saved is always the document with its
changes, and the leave-page warning counts page edits too. 0041: a page bar over the thumbnails -- Insert (Pages from
a file... / A blank page), rotate left and right (the page's own /Rotate, saved), delete, undo and redo -- with pages
selected by click, Ctrl- and Shift-click, moved by dragging, deleted with the Delete key, and PDFs or pictures
dropped onto the list put in where they fall. A picture becomes a page the size of the one it follows, turned to
landscape if it is wider, fitted and centred, at most 300 dpi (a JPEG that needs no turning or scaling goes in byte
for byte). Every edit is made on a copy of the document as it now is, checked by loading it again, and only then
shown (`pdf/pdfium/spatiand_page_editor.cc`, `pdf/spatiand_page_editing.cc`): a failed edit changes nothing. Undo and
redo (50 steps or 512 MB) undo each edit by its inverse, so what was drawn since stays. XFA forms and documents still
loading are not edited. Tried in the snapshot room with the 159 build (`spatimesh-159/test/pdf-edit`, 20
pictures): Save over a local file, a link, a read-only one; Save as on a web PDF and the next Save without the
chooser; 26 page-edit steps, each undone and redone, and the saved file checked; a password-locked PDF edited and
saved, still locked; one edit on 200 pages in 56-71 ms (text) and 197-457 ms (73 MB of scans). Inside SpatiLoupe
(`tools/spatiloupe-pdf-e2e.py`'s `viewersave`): a remote's PDF turned and saved, no chooser, the copy sent back to
the remote. Through the room's own input (2026-12-05): "Pages from a file..." through the room's chooser
(`t15_run.sh`, 10 of 10) -- the room's steps type the folder, Enter, find `form`, Enter marks form.pdf, Control-Enter
chooses it, its pages in -- and the same from a remote, `scratch:Shared/far away.pdf`, fetched by the chooser, the
browser given its copy; and page 4 dragged above page 1 by the room's own pointer, a ray aimed into the window's
plane (`t16_run.sh`: `raydown`, `raymove` in ten steps, `rayup`, aimed where a marker the viewer showed was
photographed by a first run of the room): the order changed, the page selected where it went, the room's pictures
before and after. Not tried: the Mac and the Beam Pro, a real XFA form. The workarounds these two patches were built
with, and their gaps of a save that kept only permission bits and a Save as... begun in the chooser's own folder, are
done properly by patch 0043 (below); their other two -- inserted pages' form fields and bookmarks, and a locked PDF
inserted -- by patches 0045 and 0046 (below).

**The PDF viewer and the application around it speak of changes not saved (patch 0042; 2026-12-05).** A page
turned in the viewer inside SpatiLoupe's place and not saved, then SpatiLoupe's arrow key: the room closed
SpatiMesh's window with its place, the viewer's leave-page question held it open where no one could see it, and the
window stayed, drawn nowhere. Now the viewer and its host speak through the room (`spatiand_xr_v1` 13's
`post_to_host` and `host_message`; `ui/platform_window/spatiand_place.h`, `chrome/browser/spatiand/place.cc`,
`pdfViewerPrivate.spatiandTellHost` and `onSpatiandHostMessage`), only for a window started with
`--spatiand-embed`: the viewer says `{"pdf":"unsaved"|"clean","name":N}` as its changes come and go, and answers
`{"do":"save"}` (its Save button's save, never the chooser) with `{"pdf":"saved"}` or
`{"pdf":"not-saved","why":W}`, and `{"do":"discard"}` with `{"pdf":"discarded"}`, its leave-page guard down
(`spatiand_place.ts`). SpatiLoupe asks Save, Don't save or Cancel from those, and its Control-S is the viewer's
Save (docs/spatiand-apps.md). Any close of a window inside a place whose viewer has changes no host decided on is
held while the browser asks the viewer `{"do":"save"}` as a host would, at most 20 s, and then goes on: the room's
close (an older SpatiLoupe, a host that died, one that never asks), the window closed from within (Control-Shift-W),
and SpatiMesh quitting as a whole -- `UnloadController::HandleBeforeClose` and `RunBeforeUnloadForShutdown` ask
`spatiand::HoldClose` first (`PlaceWork`); never within the leave-page question, which stops the viewer's renderer.
Changes the viewer could not save are then the leave-page question's, as in any window: Chromium's own, seen in the
place (SpatiMesh's quitting waits on it; Escape stays) -- but at the room's close, its place gone where no one would
see it, the question is answered at once (`PlaceDialogManager`, from `BrowserWebContentsDelegate`;
`BrowserDesktopWindowTreeHostLinux::OnCloseRequest` notes that the room closes it), and what was lost is an error in
SpatiMesh's log. The event's histogram value reuses a deleted one (`SPATIAND_EVENT`, as eyeo's `EYEO_EVENT`), and
since 0043 the function's another (`PDFVIEWERPRIVATE_SPATIANDTELLHOST`); `place.{h,cc}` are a part of the browser of
their own since 0043 (`//chrome/browser/spatiand:place` and `:place_impl`), which the three closes depend on as on any
other, no `nogncheck` left. Tried
in the snapshot room with `tools/spatiloupe-pdf-e2e.py`'s `pdfask` cases (`pdfask-closewin`, `-quitmesh`,
`-quitmesh-readonly` and `-stay` for SpatiMesh's own closes; since 2026-12-05 `pdfask-pointer-save`, `-discard` and
`-cancel`, the question answered by the room's own pointer -- a ray aimed at SpatiLoupe's Save, Don't save or Cancel,
pressed and let go, no key after the question -- with the same outcomes as its keys'). Gap: SpatiMesh quitting does
not bring SpatiLoupe's window forward for the question, as Chromium does not for any window's; it waits where the
question is. The Mac's wip needs `IS_MAC_LINUX_UI` for this patch's `IS_LINUX` conditions, and its `is_linux`
sources, at the next Mac build.

**Save does not write over what something else wrote (patch 0043; 2026-12-30).** Save looked at nothing but whether the file
could be written: another program's newer version was gone with no word. Now `saveToSource` compares the file's time
and size with what they were when the viewer last had it -- as its loader said them when the PDF was opened
(`Last-Modified`, whole seconds), or as the last Save left them -- and answers `changed`; for a file it was saved as, the
viewer looks itself (`File.lastModified` and size). The note says it, with one button, "Save over it"; Save as... keeps
both; the changes stay unsaved until one of them. SpatiLoupe's Save is told the same as why it was not saved.
Read, compiled and tried on Linux as far as "The second batch of 2026-12-30" says; built for the Beam Pro and the Mac
the same day, and installed on the Mac and the Deck that night.
A Save that fails while it is written in place (a file of two names, on a full disk) moves the file's time all the same;
since the third batch that is noted as this viewer's own doing, and the next Save is not refused for it.

**The PDF viewer's Save and page editing, done properly (patch 0043; 2026-12-05).** What 0040-0042 were built
with as workarounds, and two of their gaps, done the proper way:
- **Words.** The viewer's own -- Save and Save as..., its notes, the page bar, the reasons a save failed (which it
  also gives its host) -- are grd strings in a file of SpatiMesh's own, `chrome/browser/spatiand/resources/
  spatiand_strings.grd` (in every locale pak through `chrome/chrome_repack_locales.gni`, as Chromium's
  `indigo_strings.grd` is), given to the viewer by `pdf_extension_util.cc` as its other strings are (`$i18n{...}` in
  its templates, `loadTimeData` in its code). It is last in `tools/gritsettings/resource_ids.spec`, so that no other
  file's ids move: a change to the words rebuilds `pdf_extension_util.cc` and the paks, not the browser. The English
  is as it was (SpatiLoupe matches the not-saved reason word for word); a document of one page says "1 page".
- **Histogram values.** `saveToSource`, `spatiandTellHost` and `spatiandPrepareSaveAs` take entries Chromium deleted,
  as the event does: 1760, 1761 (once `DELETED_PDFVIEWERPRIVATE_ISPDFOCRALWAYSACTIVE` and `_SETPDFOCRPREF`) and 1766
  (once `DELETED_PASSWORDSPRIVATE_SHOWEXPORTEDFILEINSHELL`), `enums.xml` to match -- no entry at the enum's end.
- **Save as....** The viewer asks `pdfViewerPrivate.spatiandPrepareSaveAs()` for a File System Access id of one use
  (`chrome/browser/file_system_access/spatiand_pdf_save_as.h`) and gives it `showSaveFilePicker()`: Chrome's own
  `ChromeFileSystemAccessPermissionContext` begins the chooser of that id in the folder of the PDF's own file, under
  its own name, titles it as the platform titles a save (the room's chooser's "Save as"), and keeps nothing of it
  among the origin's last folders. No content/ change: the hack that named the PDF extension's origin is gone. A
  document saved as a file begins its next Save as... there (`startIn` its handle); a web PDF in the downloads folder.
  A site's own save picker keeps "Warning: this site can see edits you make".
- **The old download controls** are out of the build (`BUILD.gn`, the toolbar's import, `pdf_viewer_wrapper.ts`);
  their files stay as upstream has them, so that the monthly rebase carries no deletion.
- **What a save keeps.** A file with more than one name (a hard link), another owner's, or one in a folder that cannot
  be written in is written in place: room for all of it taken first, written, cut to its length, flushed. Any other
  is written beside it and given its owner and group (where the process may set them), mode, extended attributes and
  ACLs -- Linux's `listxattr`/`fsetxattr` (`system.posix_acl_access` included; the Beam Pro's libc alike), the Mac's
  `copyfile(COPYFILE_XATTR | COPYFILE_ACL)` -- then renamed over it.
- **A crash found while testing.** After a page edit in draw mode the first stroke could lose its pointer release
  (DevTools' input in the test room), and a text box committed then took the PDF plugin down (`CHECK` in
  `PdfInkModule::HandleFinishTextAnnotationMessage`: the stroke's undo step never finished). The ink module now
  finishes a stroke, an erasing or a highlight left open when the tool changes, and before a page edit takes the
  document (`PdfInkModule::SpatiandFinishPendingInput`), as its own next press would.

Tried in the snapshot room (`spatimesh-159/test/pdf-edit`): `t10_keep.py` (a hard link, attributes and an
ACL, another group and mode 0640, a writable file in a folder of mode 0555: 15 of 15) and `t10b_owner.py` (another
owner's file: written in place, its owner kept); `t11_saveas_start.py` (the chooser asked in the PDF's folder under
its name with no title, photographed; a web PDF in the downloads folder, then where it was saved; a site's picker
still warned, its look-alike id beginning nothing of the viewer's; nothing kept in the profile: 14 of 14); t1-t4 and
t6-t9 as before, t6's pictures in both looks reading the grd's words; SpatiLoupe's rig (`pdfask`, `viewersave`,
`sendback`): 77 of 77. Since (2026-12-05): a disk filling during a write in place (`t17_run.sh`: SpatiMesh in
bubblewrap with a file system of 1 MB and no room, the PDF under two names -- which found the reason said wrong,
patch 0047, below) and the room's own pointer (`t16_run.sh`, and SpatiLoupe's question, above). Not tried: the Mac
and the Beam Pro (not built). A remote's PDF that SpatiLoupe shows is its copy in SpatiLoupe's cache, so its Save as...
would begin in that copy's folder: SpatiLoupe marks the folder with the remote's folder it came from
(`.spatiand-place`, as the chooser marks its own fetches), and the chooser begins where a folder so marked says --
tried in `tools/spatiloupe-pdf-e2e.py`'s `saveas` cases, which also save as over the remote's file through the
room's own chooser and then Save again, kept in step by the chooser's sender (above).

**Pages from another PDF keep their form fields and bookmarks (patch 0045, with PDFium's `sub/pdfium/0001`;
2026-12-05).** Found first, in the snapshot room with the 159 build (`spatimesh-159/test/pdf-edit`,
`t13_probe.py`): a PDF whose form has a field with widgets below it -- every group of radio buttons -- or a note with
a pop-up, put in with "Pages from a file...", took the PDF plugin down: the page bar said "Changing the pages…" for
ever, a sad face where the page was (`out/t13-before-crashed.png`). PDFium's page export (`FPDF_ImportPagesByIndex`)
leaves an annotation's /Parent naming an object of the source document, and the copy's save followed it into that
document after it was closed (gdb: `CPDF_Reference::GetDirectInternal` under `GetObjectsWithReferences`,
`out/t13-gdb-insert-form-before.txt`). A field that is its own widget came over as a widget no field of the form
reaches -- not a field to other readers -- and the inserted file's bookmarks were dropped. PDFium's public API has no
way to add a form field or an outline item, so PDFium itself is patched (`third_party/chromium/patches/sub/pdfium/`,
applied in `third_party/pdfium` as the other `sub/` patches are; `public/fpdf_spatiand.h`,
`fpdfsdk/fpdf_spatiand.cpp`). `FPDF_SpatiandImportPages` imports the pages as the export does and then takes out every
/Parent, /Prev and /First the export left naming the source; sets each annotation's /Parent again (a pop-up's to its
note among those imported); puts the fields the widgets belong to into the document's form, their kids in their order
(a radio group's /Opt kept to them), a top-level field whose name the document already has renamed "Name_2" (the first
number free) so that it stays a field of its own, with the source form's default resources (a font under a name the
document has for another font comes in under one of its own, the default appearances that name it written to match),
default appearance and alignment where the document's differ, calculation order, need for appearances and signature
flags; and puts the source's outline under one new closed item named after the file (without ".pdf"), going to the
first page put in and placed among the top-level items in page order, each destination -- explicit, named or a GoTo
action's -- made the page it went to. `FPDF_SpatiandDeletePages` deletes pages with the fields whose widgets were all
on them (a widget of a field with others elsewhere taken out of its /Kids and /Opt) and the outline items that went to
them, with all below them unless something below one goes to a page kept (then it stays, going nowhere). The editor
uses both (`pdf/pdfium/spatiand_page_editor.cc`): an insertion's Undo, deleting its pages, takes out what it brought,
and an insertion now keeps the document before it, as a deletion does, for an Undo that gives it back whole when
nothing changed since; a deletion undone after a change puts the pages back with their widgets joining their fields
where they were, top-level fields back in their places and the outline the one before, by page index. As every edit,
on a copy checked by loading it again: a merge that fails changes nothing. 200 pages put in the middle of a document:
17 ms in the plugin (text), 129 ms (73 MB of scans). Tried (`t13_fields.py`, 56 of 56, every step read by `pdfobj.py`,
a reader that is not PDFium -- every field, widget, outline item and page-tree link -- and by poppler): form.pdf
(`make_forms.py`: Name, Agree, Choice across its two pages, Address.Street and .City, a note and its pop-up; an
outline with a named destination, a GoTo action and a link) put into formdest.pdf (a Name of its own, an outline):
every field there, form.pdf's Name as Name_2, every widget reached and every /Parent right; the outline Intro, form
[Part A [Section A.1], Part B [Web]], End, the same in poppler and in the viewer's own bookmarks
(`out/t13-02-outline.png`); typing into Name_2 leaves Name alone, a radio button on an inserted page pressed
(`out/t13-03-typed.png`); Undo after a change (the pages, fields and bookmarks gone, the change kept), Redo, Undo with
nothing changed; page 3 deleted (Choice keeps its other button, Address and Part B with its link go) and that undone
after a change: all back in place and order; saved, read by pdfobj, poppler and pdfinfo, opened again; into five.pdf,
which has neither: both made, both gone at Undo; and form-times.pdf, whose /Helv is Times-Roman: in as /Helv_2, its
default appearances naming it, its calculation order and need for appearances along; and a deletion in
inline-outline.pdf, whose outline root is written inline in the catalog (made an object of its own, which its items
name); and loops.pdf, whose outline loops -- below each of its two items the first of them again -- put in in a
second, each item once, where it is first met, as poppler and the viewer read it too. Every walk of an outline (copied,
counted, taken out of) meets each item once, all of one level before any below it: read as written, such an outline is
a tree of every depth, which the first build walked down to its depth limit (64) at every item -- 2^64 times, copying
as often (found by reading, 2026-12-05; not run, as it would have taken the machine's memory). The reader's page-tree
check found a fault of the first build, fixed before the commit: pages put in at the end lost their page tree's /Parent
(the sweep for the export's stale links reached them through their annotations' /P).
Not tried: the Mac and the Beam Pro (not built); a source with an XFA form, signed signatures, or scripts that name a
renamed field (they still name it as it was); a field with a /DR of its own; named destinations and links of other
pages going to deleted pages (left as PDFium leaves them); a real form of the owner's.

**A locked PDF put in asks for its password (patch 0046; 2026-12-05).** It was refused with a note to save it without
its password first (`t13_probe.py`). Now, put in through Insert or dropped on the thumbnails, its password is asked as
the viewer asks for its own document's: `elements/spatiand_password_dialog.ts` is the viewer's password dialog -- its
look and its words ("Password required", "Incorrect password", "Submit") -- naming the file ("“contract.pdf” is locked
with a password. Enter it to put its pages in.") and with Cancel. The plugin is asked whether the file opens before
anything is changed (`spatiandCheckSource`), and with each password given: a wrong one is said and asked again; Cancel
or Escape puts nothing of that file in (files given with it go in, as one step). Its pages go in readable, the
document keeping its own lock or none. While it is asked the page bar says what it said before ("Page 2 of 5"); it
said "Changing the pages…", though nothing had changed yet (patch 0048, 2026-12-05). Tried (`t14_password.py`, 14 of
14): the dialog and the page bar under it (`out/t14-01-asked.png`), a
wrong password (`out/t14-02-wrong.png`), the right one: its three pages in, one Undo; Cancel and Escape: nothing in,
no note; dropped with another PDF and Cancel: the other's pages in; dropped alone with its password: in. Not tried:
the Mac and the Beam Pro; the room's own keyboard typing into the dialog (DevTools typed).

**A save written in place says when the disk is full (patch 0047; 2026-12-05).** Found by the first test of a disk
filling during a save written in place (`t17_run.sh`: SpatiMesh in bubblewrap, five.pdf under two names on a file
system of 1 MB with no room, made larger by two pages and saved): refused rightly, the file as it was, but said as
"“five.pdf” could not be saved." The file was opened only to write; where `fallocate()` is refused (no room, or a file
system without it) or not asked (`base::AllocateFileRegion` asks it on Linux and ChromeOS only), that function reads
each block it adds before writing it, which fails on a file open only to write -- so every save that made a
hard-linked or another owner's file larger failed outright wherever `fallocate()` is not had, and a full disk was
never said as one. Opened to read and write now (only to write where reading is not allowed). Tried (`t17_run.sh`, 7
of 7): "There is no room left to save “five.pdf”. Choose where to save it instead." (`out/t17-1-no-room.png`), both
names as they were, Save as... asked at once (Escape there changing nothing), then room made and Save: written in
place, both names the edited document; `t10_keep.py` and `t10b_owner.py` as before. Not tried: a file system without
`fallocate()`, the Mac, the Beam Pro.

**A right thumb resting no longer throws the page (patch 0011).** Chromium timed each scroll frame
from the last pointer frame of any kind, so the pointer moving under a resting right thumb made a
scroll's frames look a moment apart, and its end, a quarter of a second after the last of them, look
recent: a fling at a speed worked out from those. It is now timed from the last frame with a scroll
in it. In the test room (`thumbs:600,1,1` in `SPATIAND_STEPS`, on a long page keeping `scrollY` per
frame) the same swipe went 7321 px in 3081 ms before, and 5681 px in 988 ms after, as it does with no
right thumb.

**Cromite's "Partitioning all cookies" patch is undone (patch 0008).** It deleted every unpartitioned
cookie each time the browser started, so logins taken from the shared folder lasted until the next
start, and the merge then took their absence for a logout on every machine. It also stopped an extension's
requests carrying a site's cookies. Cookies now behave as in Chrome, and third-party ones can be blocked in
Settings.

**Nothing lost here is lost everywhere.** A store that comes up without most of what was agreed (the browser
killed before it wrote them, a key it cannot read them with) is told apart from a buddy logging out: that
happens during a session, one site at a time, or by clearing browsing data, which is recorded. The cookies
come back from the folder instead of being removed from it. A profile with no folder at all changes nothing.
Fewer than 20 cookies are not enough to go by: a small profile's store that is empty at a start is a logout of everything,
on every machine. The fourth batch took all of them gone at a start for a loss however few they were, and that was taken out
again before it was installed anywhere: it is as often the wearer's own doing. Browsing data cleared, or every login ended,
and the browser closed within two seconds, or the setting that deletes what sites saved as the browser closes: all of it
came back at the next start. (From 20 up it still does: "Left as they are" below.) The loss it was for, logins let go of
here and the browser closed before others were taken, is told by `let-go.json` (below).
**What the first merge of a run takes for changed elsewhere (0080, the fourth batch).** A file is seen to change by its
time, and at a start this browser has seen none of them: every one was taken as it had been when this browser last ran.
What another machine had left there, come before that machine's word of its use, was written over with the old logins here,
and a site new to this machine was removed as logged out of. It goes by what is in the file now, against what was last
agreed on; a cookie that lasts a session and is gone with it is no change made here.

**A profile is open on one machine at a time (patch 0049; the owner, 2026-12-05).** "If one open a profile, and
other device have opened profile, it should be closed first. And open the profile in the new device. With same
tabs. So I can change devices but keep the session." Found that day: the Mac's profile was signed in to several
Google accounts, the Deck's same profile to one. Google's sign-in is a set of cookies that belong together (SID,
HSID, SSID, APISID, SAPISID, the `__Secure-` ones), some of which Google renews every few minutes on each machine
it is open on, and the merge cookie by cookie mixed the two machines' sets; Google refused the mix and each
machine fell back to a sign-in of its own.

* **The machine whose windows show a profile holds it**, and says so in `hold/<machine>.json` (a file each
  machine writes only its own of: state, since, a heartbeat every 5 s). Only it writes the profile's logins, and
  a site's cookies only as a whole set: changed here since the last agreement, the whole set is written; its file
  changed since and nothing here, the whole file is taken; both, here wins. Cookies that last only a session go
  with them (only where the profile's start continues where it was left, as was found on 2026-12-31: Chromium deletes
  the others as the last window closes, before they are written), and each is set again as it was set: from https or http,
  its port, its priority (before, every one came back as from `http:80`, priority medium). The old safeguards
  stay: a store found mostly empty is no logout, and a site logged out of, or browsing data cleared, is written.
  Since 2026-12-30 (patch 0080) a site's file that is gone from the folder, cut off, or with no cookie in it is no
  logout either: only the holder writes them, so the folder was reset, emptied or not brought whole, and what is
  here is written there again. Until then every such site was logged out of on the machine in use.
  **A logout is said in the folder (0080 and 0081; the fifth batch, 2026-12-31 and 2027-01-01; the owner: "I prefer a proper one rather
  work around", "Okay, fix it properly").** A file merely gone does not tell a logout from a loss. The holder writes a note in
  the file's place: one cookie, `spatimesh-logged-out`, that was over in 1970, its sealed value saying the number of the hold
  it was made in, the machine and the time. It is sealed and bound to the site as any cookie, so that nobody without the key can
  log the owner out by one; it tells no more than the file's name did while there were logins in it, and no more than
  `spatiand-sync`, which remembers what was deleted by its path for good. It takes the file's place because the synchroniser
  takes a deletion at once and asks for a file first: beside a deletion, a note still on its way would be a loss for that long.
  And an older build reads it for what it is, a file with no login left in it.
  - *What is a logout:* the last cookie of a site gone from the holder's store that was there when last agreed on with the
    folder: taken back by the server (Chromium's change cause `EXPIRED_OVERWRITE`), deleted by a script, by `Clear-Site-Data` or
    by the wearer (`EXPLICIT`), deleted as the browser closed (seen at the next start), or a login that lasted a session, that
    being over. Locking a profile deletes nothing. *What is not:* a cookie that ran out by its own date (over in the file as well), one that Chromium threw
    out for room (`EVICTED`: 180 cookies a domain, 3300 in all), one that it would not take from the file, a store found mostly
    empty, the files set aside by the first machine ever to hold a profile, and the store emptied as a profile is let go of, which
    is not merged any more by then. For the first three the file is now left as it is; it was deleted, a logout on every machine (a cookie that
    ran out: only where the store's own date was some hours before the file's).
  - *Who obeys it:* by the numbers of the holds, no clock asked. A site's file says the hold its logins were last changed in
    (`hold`), and this browser keeps that of what it agreed on (`cookies-holds.json`, its own). A login of an earlier hold than the
    note's, or of the same number, goes, though a page has changed it meanwhile; one of a later hold is written in the note's
    place, and so is one changed or made here in a hold after the note's. A note is never of an earlier hold than the login it
    ends, as the record of the hold that login was written in may still be on its way here; a login changed in the folder
    since, made later on another machine, is not the one it ends. A note that cannot be written (a full disk) deletes the file instead,
    if that was not changed there.
  - *A browser killed while it holds the profile:* what was done reaches the folder within two seconds, but Chromium writes its own
    store up to **half a minute** after a change. Killed in between, the next start found the login it had ended, took it for one made
    here and wrote it over the note; or it missed the one just made, and said a logout nobody had made. So the store is now written at
    once at each change that is agreed on with the folder, a changed visitor's cookie too: at most once in two seconds. What that
    costs on a page that changes its cookies all the time **is not measured**. Left are the two seconds before the folder has it.
  - *A file gone with no note* is a loss, and is written there again at once -- by a machine that can vouch for what was
    done to the folder: it holds the profile with the logins it took from there, awake since; or it heard of another machine again half a
    minute ago or more. Just opened with the logins it had, or just awake, it waits as below: a machine on an older build that it never heard
    of may have had the profile, and what that one deleted is there before its word. The file is dated two minutes into 1970: the synchroniser
    makes that a moment after the deletion, so that a note, or a newer login, made elsewhere since stands over it.
  - *How long:* until the site is logged in to again, else 90 days, as long as history; then the holder deletes it. Only a machine
    that slept, or was shut, with its logins of the profile for longer than that could still need it, and one that comes back goes by
    the time rule below.
  - *Beside a machine on an older build* a logout still deletes the file, and a file that is gone is written again only once it has
    been gone for 15 s with the profile still held here, or as the profile is given to a machine that asks for it. **That is a
    rule by time, the fallback it now is**: a machine that slept while another took the profile sees a logout made there (a
    deletion, which the synchroniser brings at once) before it is told of the take (a file, which it asks for first), and in the
    first two batches wrote the login back on the machine in use. Every machine says in its own file, `machines/<machine>.json`,
    that it says its logouts (`says_logouts`). One that was heard from in the last 90 days and does not say so, or one that has a
    record of the profile and no such file: the old way. All say it: notes, and no wait. (Notes beside older builds were played
    through in the model as well: a fifth to a half fewer logouts undone there too, but where machines are cut off from each other up to a sixth
    more logins lost.)
  - *So update all machines together*, and leave them on and linked for some minutes. While they do not all know of each
    other's builds, one may still delete a file where another already takes a deletion for a loss and writes the login back:
    a logout can be undone then. No code cures that yet.
  - *A machine without the key* writes no note. It sees that a file is one by the cookie's name, which is not sealed, and keeps a
    login of its own to that site; `SitesWithLogins` leaves such files out where the keyless rules below count the folder's sites.
  And "browsing data cleared", for which an emptied store is believed for ten minutes, is only a clearing of every
  site's cookies (0009, 2026-12-30): any site's own `Clear-Site-Data`, and bounce tracking's clearings, counted too.
* **Opening a profile another live machine holds** -- from the profile menu, or a link sent to it -- writes a
  question into this machine's record and shows "Moving <profile> from <machine>…" (Cancel). The holder notes
  its windows and tabs (each tab's back and forward, at most 20 back and 25 in all, the tab in front, pinned
  tabs, tab groups with their names and colours), closes those windows (beforeunload not asked), waits 1.5 s so
  that a renewal already on its way lands, and only then writes the profile's cookies -- the last renewed set --
  and `session.json`, then its record as released to the asker with the SHA-256 of every file it wrote, and keeps
  none of the cookies. The browser and the profile are kept meanwhile by keep-alives of session restore's own
  origins (**a workaround**: the proper way is origins of their own, new values in `KeepAliveOrigin` and
  `ProfileKeepAliveOrigin` and their histograms' enums). The asker waits until those files have arrived exactly as written (at
  most 30 s; then as found), takes the cookies in place of its own -- every site as its file has it, none that
  has no file -- and opens those windows and tabs in place of the one that waited. A holder alive but silent for
  45 s: the wait offers "Open it here anyway", from what it saved last.
  A profile handed over to a machine that went before it took it opens here again as it was handed over, with its windows
  and tabs (0081, the fourth batch); it opened as one that had been closed.
* **A holder no longer heard from** (heartbeat older than 40 s: the Mac shut with the profile open, a crash)
  is taken over from what it saved last: its cookies within 2 s of each change, its windows and tabs every
  30 s. When it comes back it finds the profile taken after it, lets go -- its windows close, its cookies go
  unwritten -- and its own record says released, with the turn its own hold had (2026-12-30, patch 0064). It wrote
  the newest turn before, which the machine that had taken the profile read as a take after its own: that one let
  go too, every window of the machine in use closed and its logins cleared there. A holder now takes no release
  made out to itself for a take, as a machine not updated yet still writes the old one.
  And since the third batch every release has the turn of the hold it ends, also when its last window is closed and when
  it is handed over (0064): a machine that woke and was closed before the folder had told it of the take gave its release
  the next turn it knew of -- the taker's own number, at a later time --, and the machine in use let go. Of two with one
  number, which have not seen each other, the one that holds the profile comes after the one that let go of it, and a
  hold is numbered after a release it passes over so.
  **A use this machine never knew of (0081; the fourth batch, 2026-12-31).** Passing over every release of its own number
  was wrong for a machine that opens a profile before its folder has caught up with another's use of it (just switched
  on, its network just up): its hold gets that very number, and told of the other's release a few seconds later it went
  on with its old logins, and a login ended or renewed there was undone. A release now says which hold it ends (`hold`
  in its record), and its `turn` is that and a half: every older build, which does not know `hold`, reads it as after a
  hold of that number and before the next. A holder told of a release of its own number **takes the logins that one
  left**: its windows, tabs and what is typed in them stay, nothing is loaded again, a window opened meanwhile shows at
  once, and the machine says all the while that it holds the profile. They are taken at once: the other machine's windows
  and tabs, which are not taken, are not waited for (the file of them is this machine's own by then, and the wait ran its
  ten seconds, in which nothing logged in to or out of here was kept). That rests on the synchroniser's order: what was
  logged out of there is gone from this folder before that machine's record is in it (seen with two and three real ends of
  `spatiand-sync`, whoever speaks first). A note that comes after the record is obeyed all the same, unless the login was changed here
  meanwhile (the fifth batch); beside an older build a deletion that came later would be undone after 15 s. A site logged in to here so lately that it has no
  file in the folder yet keeps its login (0080). Each take has a number, known to this browser alone: closed and opened again
  within two seconds, the profile was held by what was left of the first take, and the window of the second never shown. Only a release that does not say which hold it ended
  (an older build's), by a machine this hold was taken over from, is passed over as before. No clock is asked. So
  is a hold left behind by a browser that was killed: it does not stand before a release of its number.
* **A record that cannot be read is no word that nobody holds the profile** (2026-12-30, patch 0081). One cut off or
  empty was as good as not there: a machine opening the profile took itself for the last to have held it, opened it on
  its own logins of before, wrote those over the newer ones in the folder, and beside a holder that was alive there
  were two. A record that could be read before now says what it said then, until its machine has been silent for
  40 s as any other. One never read here, written after the last hold or release that is known, is waited for, the
  windows with it (the "Moving <profile> from another machine..." window, "Open it here anyway" after 45 s): a holder
  writes its record again within seconds, and the profile then opens as that says. Its machine silent, the profile
  is taken from the folder, windows and logins, as from one that went, and the wearer is told. A take beside such a
  record counts a thousand turns on, as the record's own turn is not known.
  Since the third batch the profile that waits so keeps none of its logins of before, as one held elsewhere: the page
  behind the waiting window sent them, and what the site gave in turn made the holder's old. A profile whose logins were
  let go of here -- for that, or as it was handed over -- is never claimed as it is afterwards, also when nobody has it
  after all: they come from the folder first. (Handed to a machine that went before it took it, and opened again here,
  a profile of few logins was logged out of everywhere.) Since the fourth batch that is kept in a file of this machine's own
  (`let-go.json` in the profile's local folder), written before the logins are deleted and removed once others have been
  taken: known to the running browser alone, it was forgotten by one closed while it waited, and the next start claimed the
  emptied store. Nor does a machine claim the profile as it is when it is **its own record** that cannot be read: that one
  may have said that the profile was handed over, or only asked for, here. It is taken from the folder. (What is here is not
  deleted before that: the likely cause is power lost while the profile was held here, and where a site's file in the
  folder was cut off with it, the login here is the one there is.) And a take beside a record that cannot be read is dated no
  earlier than its file, which a clock far ahead had made later than every take to come: each start waited for it.
* **A window opened while its profile is being handed over** closes with the others (2026-12-30, patch 0049). It was
  never shown and stayed for as long as the browser ran.
* **What `session.json` says is checked before it is used** (2026-12-30, patch 0049): a tab group's colour is one
  there is (an unknown one ended the browser), and a page's state that names files, which the browser would let the
  page read once restored, is left out: that page is loaded from its address.
* **A start** that finds the profile held by a live machine asks first ("<profile> is open on <machine>: Move it
  here / Not now"); one held by a machine that is gone, or released, opens at once from the folder. A profile
  whose last window was closed elsewhere opens with those windows only if its start continues where it was left.
  Whenever another machine held the profile after this one, this browser deletes its own copy of the profile's
  cookies as the profile is made, before any page of it loads, so nothing old is sent or written back.
  On a machine with no key for the logins only those of the sites the folder has sealed go, and a take removes none that
  has no file there (0080, the third batch): they were never in the folder and are nowhere else, and a profile opened on
  a second machine and closed again cost the first one all of them. Nor does the take for which SpatiKey was asked, and
  gave the key (0080, the fourth batch), remove one that has no file and was never agreed on: it is written there, sealed,
  as the profile is held. (Not so another profile, first opened after the key had come: see "Left as they are" below.)
* **A locked profile asks its PIN here first** (patch 0012); nothing is asked of the holder before. Each
  profile moves on its own; the others stay where they are open.
* **The first machine to hold a profile** (no record yet, the first start of this build) writes its cookies as
  they are, the folder's set aside: open the profile first on the machine whose sign-in is to be kept (the Mac's,
  2026-12-05), and the others take that one.

How fast: `spatiand-sync` says what changed every 3 s from a session, every second from a Linux host and every
3 s from the Mac's host, and a changed file reaches the other end a round trip later; this browser looks at the
records every 2 s. A move is therefore one way there and one back, about 5 to 15 s between linked machines,
from the code (not yet measured between two real machines). Two machines not linked at that moment never hear
each other: the second takes the profile over once the first's heartbeat is 40 s old, and the first lets go when
they are linked again; what it changed meanwhile stays on it.

Tested on deepmagpie (2026-12-05; `test/hold/run.sh` in the 159 build's folder): two headless browsers with
their own config, home and user-data-dir, their shared folders kept in step every 3 s by a stand-in for
spatiand-sync, and a sign-in server like Google's (four cookies of one family and a PSIDTS renewed on every
page; each request judged as one family with the newest PSIDTS, an older one, or a mix). Personal with two
tabs moved from A to B, A's windows closed and its cookies gone, B with both tabs and their back history (3 and
2 entries) and the same five cookies as a whole set; renewed on B, moved back to A, A sending B's newest
PSIDTS; A killed, B took it over after 38 s with A's last tabs; A started again on Personal while B held it:
the question, its five old cookies deleted, not one request sent from it; started on Third and Personal opened
from there, it moved back; Second, held by B, given a PIN: opened on A, nothing asked of B; Personal and Third on
A with Second on B, each held where it was. Every request of the run carried one family and the newest PSIDTS:
no mix and no old chain. Not tried: answering the start's question or the PIN (no input reaches a headless
window), Cancel and "Open it here anyway", pinned tabs and tab groups, two real machines over spatiand-sync, a
real Google account.

**Device Bound Session Credentials are off on all three**, in 157 and 159, so a Google session carried to another
machine needs no key from the first: Chrome's own bound session credentials for Google are compiled out
(`enable_bound_session_credentials = false` in `args.gn`, and the feature is Windows-only by default anyway),
and standard DBSC, which 159 turns on by default on Windows and the Mac, is compiled out and turned off by
Cromite's "Disable device bound session" (`patches/base/0257`: `enable_device_bound_sessions = false`); field
trials are never fetched (`base/0047`) and the testing config is off. Nothing to carry, and no patch of ours.

**In the room**, Chromium draws every bubble -- the profile menu, the address bar's suggestions, a login
field's list, the save question, permission questions -- as a Wayland subsurface. The room now draws those
and points at them as it does a window's menus (`push_subsurfaces` in `scene.rs`); before, they opened unseen.

Checked in the Deck's test room against a copy of the shared folder (2026-10-30): the four profiles with their
names, colours and order; Cec's lock; a bookmark, a visit and a cookie each way, while open and while closed; 79 cookies through two restarts with the folder unchanged; a profile
removed elsewhere; a folder extension and a store extension arriving on a browser that had neither.

**Locks from the profile menu (patch 0012).** "Set a PIN or password" (or "Change its PIN or password") opens a window
of its own: nothing, a PIN or a password, typed twice, changed or removed only after the present one, written to the
shared `profile.json` so every machine agrees. "Lock profiles now", there once any profile has a lock, puts every
locked profile's windows out of sight and hushes their tabs until it is given; "Close its windows" is the way out, so
no profile is left hidden with nothing asking for it. The lock window also offers "Open with a fingerprint" where
SpatiKey is usable: `profile_unlock`, always a new touch, even with a touch set to last.
While a profile's PIN is asked its tabs are kept muted (2027-01-02): also in a window first opened while it is locked,
and a page that goes elsewhere behind the lock. Given the PIN, each is heard again as its site's setting says. *Not
covered:* an extension in the locked profile can unmute a tab (`chrome.tabs.update`), and sound that is not a tab's own
is not muted. Built and tried on Linux alone so far.

**A lock outlives its record, and hidden windows stay hidden (2026-12-30).** A profile whose `profile.json` could not
be read, or was missing as SpatiMesh started, opened with no PIN. Its `lock.json` is read all the same now, each
profile's lock as last read is kept on the machine too (`profile-locks.json`, beside `profile-dirs.json`) and holds
where the folder has none to give, and a record missing at a start is written there again with its lock (patch 0074). A
lock taken off on another machine says so in the folder (`{}`), and is off here. An extension's
`chrome.windows.update(id, {state: "normal"})` showed a locked profile's hidden window without its PIN
(`BrowserView::Restore()` shows the widget itself): restoring a hidden window goes the way showing one does (0009).
And "Lock profiles now" closes a picture-in-picture video of a locked profile too (0012).
Read, compiled and tried on Linux as far as "The cures of 2026-12-30" says; built for the Beam Pro and the Mac that
day too, and tried on neither. On the Mac the place in `BrowserView::Restore()` is under the port's own flag, a commit of the port
(`mac/wip/linux-ui.patch`): under `IS_LINUX` alone, as the shared cure has it, the Mac's build left it out.

**And the lock and the record are written where either is wanting (patch 0074; 2026-12-30, the second batch).** A lock set,
changed or taken off while `profile.json` cannot be read is written to `lock.json`, which wins; it was not saved at all.
A `profile.json` that is gone while its folder stays is written there again: as it was, if it was read in this run; missing
since the start, with the name and the lock this browser knows, dated 1970 so that any other machine's wins.
Read, compiled and tried on Linux as far as "The second batch of 2026-12-30" says; built for the Beam Pro and the Mac
the same day, and installed on the Mac and the Deck that night.
Since the third batch a profile whose whole folder is missing as SpatiMesh starts is written there the same way, name and
lock dated 1970, with a lock or without: dated now, it was put over the PIN, name, colour and place that another machine
had given it since this one last saw them. And a record of a profile whose colour is not known has none, where a rename
wrote black for every machine. A profile made here is noted as known at once, not when the next one comes (the fourth
batch).

**History is one source of truth (patch 0030; the owner, 2026-11-17).** Each machine's history converges to the shared folder: every visit file, its own included, is read when its size, time and SHA-256 say it changed (`local/.../history-seen.json`; the first start of this build reads them all), and what history lacks is added, matched by address and millisecond, doubles of imported visits taken out. A clearing no person made (bounce tracking's, from the start of time) writes no forget-record and history is refilled from the folder; a person's "All time" is written as from 0 and clears every machine; removing single visits from the history page is written per address. A visit dated more than a day ahead is not taken from the folder (2026-12-30): it would stand above everything and never be old enough to go; one taken in before stays until it is removed by hand. Restored visits come back as plain link visits.

**A start never opens a locked profile (patch 0012; the owner, 2026-11-14).** A profile with a lock is not recorded
as last used or as open at exit, also when it was unlocked in that run (`profile_manager.cc`), and what was recorded
before, or locked since on another machine, is forgotten at the start (`ProfilesSync::ForgetLockedAsLastUsed`): a
plain start opens the unlocked profile used last. A start that names a locked profile (`--profile-directory`) opens
that one too, not the named one's PIN window; a locked profile is reached only from the profile menu. With every
profile locked the start makes a new, unlocked profile, as a first start does, and it is shared like any other. Not
changed: a command line handed to a browser that is already running and names a locked profile shows its PIN
window (nothing of the room's does that); and a lock set on the profile in use keeps it the one links open in for
the rest of that run.
Settings' "You and Google" is now "Your profile": no sign-in, sync or Google rows, only Customize profile and Import,
which have no other home. A page of a locked profile may run hidden behind the lock
until the PIN is given, as the window is what waits.

Settings has no Default browser page: the room decides what opens links. Adblock sits under Privacy and
security, where it shows without scrolling the menu. Cromite's firewall (`services/firewall/tools/rules.xml`)
lets only listed downloads out; the spell-check dictionary is listed now, so it fetches from Google's
`redirector.gvt1.com` once per language (patch 0015).

**The plain `cookies/` folder is dropped (patch 0080; the owner, 2026-12-30: "yes drop it").** It was still read where it
was newer than the sealed one ("it read both plain and encrypted, if plain, convert to encrypted", 2026-12-18), so that
whatever writes the shared folder could put logins in, or empty them, without SpatiKey's key. Every machine seals them
since 2026-12-19. It is not read any more, and the machine that holds a profile and has the key removes that profile's
plain folder once its merge has written the sealed files (one line in the log, with the number of files). In
`cookies-sealed/` a file with a value that is not sealed is one this machine cannot read: nothing is taken from it, and
the holder writes the site again from what it has, sealed. Without the key nothing is read from the folder and nothing
written to it (what is logged in to on such a machine stays there, and alone there). What this does not see: a sealed
cookie taken out of a file, or an older sealed file put back. A
SpatiMesh from before 0080 finds no logins in the shared folder.

**What the room's assistant may attach to, and what it is never told (patches 0082 and 0071; 2026-12-30).** Wide, the
DevTools protocol lets a client attach to any target the browser has, and SpatiMesh asked only where a page was sent: no
session begins now on a page or worker of the browser's own or of an extension, nor on a tab of a profile whose lock
is still to be opened, and one ends as its page becomes such; `Target.sendMessageToTarget` and
`Target.exposeDevToolsProtocol`, whose messages were not looked at, are not answered (the pal uses neither). Narrow, a
page's secrets are asked of every frame in its renderer, one of another origin on the same site included, and taken out
of an answer as HTML writes them too. In an address -- a request's, or one in a line of the console -- they are looked for
with its percent-encoding undone (a plus as a space too, up to three times over), and the address is cut from there; a
card's code of three characters and up where it is the whole of a part of it (the third batch: the two spellings looked
for until then missed a password with `! ' ( ) ~` beside a space or `&`, of which a page, its URL and a form each encode
others). Since the fourth batch the texts are gone through once each time they are undone, and all that is found is cut
together: each cut had begun the text again, on the browser's own thread, so that a page with a password in a field and
20 MB written to its console held the browser up for 13 s and more. A single text over 1 MB is not passed on to a narrow
assistant while a field holds a secret, nor is a text with addresses once an answer has taken 64 million characters of
looking. A code is found in an address inside another address too, and a password whose spaces such a one writes
as pluses, encoded again. A frame kept from running scripts (`sandbox` without
`allow-scripts`) is not asked, as it could not say; one of the page's own origin is read from the page. And in both the
page's account to the room and the narrow access, a password or one-time code shown as text is known by what its field
is called on the page -- label, `aria-label`, placeholder, `formcontrolname` -- where its name and id say nothing (a
framework's `mat-input-0`).
Read, compiled and tried on Linux as far as "The cures of 2026-12-30" says; built for the Beam Pro and the Mac that
day too, and tried on neither.

**A failure in the middle of a film no longer ends the GPU process (patch 0006; 2026-12-30).** On VA-API a picture that
could not be given out ended the task the decoder was still working on, and the packet's data with it, both used
again after; and a film that changes its size had the surfaces taken from under pictures FFmpeg still held. Both are
looked after now. Tried on the Deck on 2026-12-30, with the installed SpatiMesh in a scratch room: a film, and a clip that changes
its size twice (1280x720, 640x360, 1920x1080; H.264 with B-frames) as MKV and as MPEG-TS, played through on this decoder
(DevTools names it `VaapiVideoDecoder`, the name it gives itself) with no line of its own in the log and the GPU process
the same one all through. Whether the build before the cure ended the GPU process there was not seen: it had been
replaced.
**A film that goes back to a size it had (patch 0006; 2026-12-30, the second batch).** On the Deck the same clip as an MPEG-TS
whose timestamps start again at each cut had `a pool buffer that is not a surface of ours` logged 429 to 590 times in
20 s. The cause, by reading: the pictures of its second and third part are dated before what was shown last, so the
renderer drops them as fast as they are decoded, the film ends, loops and is back at its first size within a moment,
while the screen still holds a picture of that size from the first round. The decoder had forgotten the surfaces of
the old size at the first change; the pool takes a buffer back whenever it is of the size it now has, and hands out
first what came back last: that one buffer, refused, for every picture of the part (three rounds of 150 pictures are
the 450 lines seen). A decoder initialized again for a stream of the same size refused the pool's buffers in
the same way. A surface is kept now for as long as the buffer it is, whichever stream asks for it. **Read and compiled
only:** Chromium itself takes no VA-API on deepmagpie's GPU (its driver list, entry 475: AMD Strix Halo,
"to prevent kernel hanging"), which was left so; the Deck is where it is to be tried. What that clip will still do there: six
pictures in ten dropped. The software decoder (`FFmpegVideoDecoder`), on deepmagpie, dropped 1208 of 1931 (8 of 756 of
the clip with running timestamps): they are dated before the last one shown.

**The cures of 2026-12-30: what was tried, on Linux.** Found by reading our own patches (hunt 28); the tenth is the
owner's word on `cookies/`. Chromium 160.0.8195.60, deepmagpie, made-up profiles, folders and SpatiKey only, SpatiMesh
as built before the cures beside the one with them. **Built for the Beam Pro and for the Mac on 2026-12-30 (0006 is in
neither build: they have no VA-API), and none of these cures tried on either: the phone's build was not run, and on the
Mac the installed SpatiMesh was only started in the rig's snapshot room, where it held its test profile and played
H.264, HEVC, VP9 and AV1 clips.** Two headless machines (`test/hold/hold.sh`,
their folders kept in step by its stand-in for spatiand-sync), and the snapshot room (`tools/spatipal-e2e.py` and
copies of its cases):

| | Before | With the cures |
|---|---|---|
| A holds a profile and is stopped (SIGSTOP); B takes it; A goes on and lets go | B's two windows closed, its three logins gone | B keeps both; also with A or B on the build of before |
| One site's file, then every file, taken out of `cookies-sealed/` of the machine in use | the logins gone | they stay, the files are there again; a logout made here still takes its file away |
| Plain files newer than the sealed ones, at a start and while it runs | their logins taken, a site emptied by one | nothing taken, the plain folder gone, the sealed files as they were |
| In `cookies-sealed/`: an unsealed value beside a sealed one, a file of unsealed ones, one cut off, one empty | not tried | nothing taken, no logout, the holder's sites written again, sealed |
| A machine with no SpatiKey to ask | not tried | nothing read, nothing written, the plain folder left |
| `storage.sync`: a key's file removed, or cut off; a key of 200 bytes | all three gone from the extension | all stay and are written again; the long one reaches the second machine; one removed on one machine goes on the other |
| A locked profile's `profile.json` cut off while it runs, or as it starts; `lock.json` with parts missing; its folder gone at a start | its window shown with no PIN | its PIN asked, the window not there until it is given; the folder's record back with its lock |
| An extension's `chrome.windows.update(id, {state: "normal"})` on a locked profile's window | shown | not there still |
| The wide assistant attaching to settings, an extension's page and worker, a locked profile's tab | attached | refused; the web's tabs, one it opened, and one that was the new-tab page are attached to as before, and one that goes to a page of the browser's own is let go of |
| Narrow: a password in a page's HTML and in a request's address, one shown as text and known by its label | given to the model | none given; a page with a frame that runs no scripts is read |
| A film with SubRip inside | its words given to a page of another origin | not without CORS; opened by itself, on a page of its own origin, and with CORS as before |
| `session.json` with an unknown group colour, and a page's state that names a file | the browser ended; the page had the file of the other machine's path | both tabs open; that page loaded from its address, with no file |

`tools/spatipal-e2e.py`'s cases of a page (mesh, meshaway, meshtab, meshclick, meshtutor, meshbar, meshprivate,
meshnarrow) all pass, and a profile's windows and tabs come back after a restart. Not tried: 0006 (VA-API is the
Deck's), the picture-in-picture video of a locked profile, a shown password known by its label in the page's account to
the room (0071; the same test in the narrow access was), the secrets of a frame of another origin (the pal's tools
showed none of it before either), a real SpatiKey, two real machines, a real Google account.

**The second batch of 2026-12-30: what was tried, on Linux.** What the same reading had only described, and the decoder's
fault seen on the Deck. The same machine, rigs and made-up profiles; SpatiMesh with the first batch beside the one with
both. Built for the Beam Pro and the Mac the same day (the Mac: the 11 commits by `git am`, two minutes), installed on
the Mac and the Deck that night; the phone's package is made and not yet installed. On the Deck, in a scratch room
with the installed SpatiMesh, the MPEG-TS that had `a pool buffer that is not a surface of ours` logged 429 to 590
times has it logged not once, decoded by the hardware as before, and so the three other clips; on the Mac four clips
(H.264, HEVC, VP9, AV1) played with no picture dropped. None of it adds a condition for one system.

| | Before | With the cures |
|---|---|---|
| B held a profile, then A, which went while it held it, its record cut off; B opens it (0081) | opened at once on B's own old logins, those written over A's in the folder, none of A's windows | opened after 41 s with A's logins and its two windows, the folder's files as they were |
| A holds it, its record cut off in B's folder as B opens it: read by B before, or B just started | B holds it too | A is asked, and hands it over with its windows and logins; just started, B waits, then asks whether to move it; A keeps it |
| A window of a profile opened on A while A hands it to B (0049) | there, never shown | closed; A's other profile's window stays |
| The PDF viewer's Save over a file written by something else since it was opened, or since the last Save here; the same for a file it was saved as (0043) | written over, "Saved" | not written; a note says so, its button writes over it; a Save with nothing else having written it is as before |
| `zoom.json` 0, -2; 1.5, 90, 1 (0075) | every page at 25 %, at 500 %; 150 %, 500 %, 100 % | not applied; 150 %, 500 %, 100 % |
| A visit three hours ahead, and one in the year 3000 (0030) | both in history | the first |
| A site's `Clear-Site-Data: "cookies"` (0009) | counted as the wearer clearing browsing data | not |
| A profile's `profile.json` gone while its folder stays: while it runs, unlocked and locked; at a start (0074) | not written again | written as it was, with its lock; at a start written with name and lock, dated 1970, and another machine's stands over it |

Not tried: the decoder (above); a lock changed while its record cannot be read (its window is not one the rigs drive);
a WebXR session the room refuses, which now lets go of the GPU context it listened to (0084). Looked at and left: a
`--profile-directory` such as `Spatiand-x/.` does not pass a lock, as Chromium refuses such a name itself; a password in a
closed shadow root is still not among the secrets the narrow assistant is kept from (a page's script cannot look into
one, and neither can ours).

**The third batch, 2026-12-31: what was tried, on Linux.** What a second reading of the first two batches found, with rigs
of its own (hunt 30). The same machine and kind of rig; SpatiMesh with both batches beside the one with all three. Built for the Beam Pro
and the Mac the same night (the Mac: the 12 commits by `git am`, a build of 20 s) and installed on the Mac and the Deck;
there SpatiMesh started and played (the Mac: four clips; the Deck: two, by the hardware decoder), and the cures themselves,
which need two machines and a shared folder, were tried on neither. The phone's package is made and not yet installed. Two headless machines, their folders kept in step
by the rig's stand-in for spatiand-sync, and the snapshot room. None of it adds a condition for one system.

| | Before | With the cures |
|---|---|---|
| A holds a profile and sleeps, B takes it and opens more tabs; A wakes and is closed before the folder has told it (0064) | B's five tabs closed and its three logins let go of, the browser ended | B keeps them; also with A or B on the build of before |
| The same, B having logged out of one site, the deletion reaching A before B's record does (0080) | the login back on B, the first time | gone for good in four rounds of four; also with B on the build of before, but not with A on it |
| No SpatiKey to ask: A logs in to three sites, B opens the profile and closes it, A opens it again (0080) | none of A's logins left | all three; with a key as before. B with no key and A with one: B's login of a site the folder has not stays, of one it has goes |
| B opens a profile A holds, A's record cut off (0081) | the page behind the waiting window sent B's login of before, and A's next page load was with an old one | it sent none, A's stayed the newest |
| That record whole again, and no newer than this machine's own hold (0081) | opened with its logins | the same, the logins from the folder |
| B asks for a profile and goes before it takes it; A opens it again, in the same run or a new one (0081) | A's three logins gone, from the folder too | there, in both |
| An unreadable record dated two days ahead (0081) | 40 s of waiting at every start | at the first; one second at the next two |
| Narrow: a password with `! &` and a space in it in requests' addresses and a line of the console, encoded once and twice, and a copy of it in base64 behind it; a card's three digits as a part of an address (0082) | all but the form's own spelling given to the model | none given; what is no secret in the addresses is |
| Two profiles' folders gone from A as it starts, one with a PIN, their PIN, names and colours changed on B since (0074) | A's old PIN, names and made-up colours on both | B's on both, and A asks the new PIN |
| A profile whose record was gone at the start renamed (0074) | black on every machine | no colour written |
| A `storage.sync` key removed on A, taken over by B (0068) | B says it again, dated later | A's word stands as it was |
| Save into a file of two names on a full disk, then with room again (0043) | the second refused as over another program's file | saved |

The order of holds was also played out at random by three made-up machines of any mix of builds (6000 runs of 40
steps a mix: sleeping, cut off, woken, closed): all three on the new rules, a machine let go wrongly a ninth to a
quarter as often as on the old, and in no mix more often; what is left are machines that took the profile while they could not hear of each other, where the
one that has taken it more often stays. **Left as they are, known:** a woken machine whose page renews a cookie before it
is told of the take still writes that site's logins (as before all batches); a key of `storage.sync` removed on a machine
with an older build and changed on a new one can come back; "Lock profiles now" does not end an assistant's wide session
already on a tab of that profile until its page goes elsewhere.

**The fourth batch, 2026-12-31: what was tried, on Linux.** A second reading of the third batch (hunt 31) found three
faults it had brought in, which the Deck and the Mac ran from the same night, and some left from before. So the rule for
the order of holds was first played out in a model, against every pairing of builds, and each cure tried with SpatiMesh
as it was before all batches, with the second, with the third and with the fourth. A third reading (hunt 32, the same
morning, before it was installed anywhere) found three faults that the fourth itself had brought in and that have small
cures; they are cured in it (the last three rows of the table), the rest is under "Left as they are". A fourth reading
(hunt 33, of those three cures) found the one case named under "Left as they are" and nothing else. Built for the Beam Pro
and the Mac the same afternoon (the Mac: the 13 commits by `git am`, a build of half a minute) and installed on all
three: the Beam Pro first, being the one on the build from before all batches (no profile's record in the shared folder
was in the state hunt 33 names), then the Deck and the Mac. The cures themselves -- two machines and a shared folder --
are tried on Linux alone, by rigs; on the devices each build was started and plays. **A machine on the build from before all batches is to be updated first, or all at once**: beside the
fourth, such a one that opens a profile of few logins before its folder has caught up loses every one of them, on both
machines and in the folder; beside the third it happened not to. The same kind of rig as above: headless machines with the rig's stand-in for spatiand-sync, and the snapshot room.
None of it adds a condition for one system.

| | Before | With the cures |
|---|---|---|
| A opens a profile before its folder has heard that B had it, logged out of one site there, renewed another, logged in to a third and closed it (0081; **brought in by the third**) | A goes on with its old logins; the login ended on B back on both | A's windows stay, its logins become B's. B on any older build: the same end, A letting go of it as it always did of such a release. A on the third batch lets go and has B's logins when it is opened again; on the second and on the one before all it does what it does beside another of its own (the logout undone; of few logins none left) |
| The same, B's logins in A's folder before its word of the use (0080) | the renewed login written over with the old one, in every build | B's stays, on both |
| The same, A's browser killed before it was told, and started again (0081; brought in by the third) | the old logins | B's |
| While they are taken: a window opened, text typed in a page, then B asks for it; and A's last window closed | - | the window shows at once, the text stays, the profile moves with A's tabs; opened again it has B's logins, the folder loses none |
| A closed while it waits for a record it cannot read, which is whole at the next start; three logins (0081; brought in by the third) | none left, in the folder neither | all three. Not for a machine closed so on the third batch and updated before its next start: that one had not written down that it had let them go |
| A machine's own record cut off, after it had handed the profile over or only asked for it (0081) | every login gone from the folder | all there |
| Its own record and one site's file cut off, as power is lost while it holds the profile | all there | the same |
| A machine with no key gets it as it opens a profile another one had meanwhile (0080) | its three logins gone, which were nowhere else | there, and in the folder |
| A profile handed over to a machine that went before it took it, opened again (0081) | the page asked for alone; on the build before all batches its logins gone as well | its three tabs, in place of the page asked for, as when a profile moves |
| Narrow: a page with a password in a field writes 20 MB with 51 copies of it to its console every 3 s (0082; brought in by the third) | the browser did not answer for 13.6 s, then no more | it answers all the while, once after 1.4 s (nothing over 0.25 s with 5 MB); the texts are not passed on |
| Three logins; browsing data cleared, or logged out of all, and the browser closed within two seconds; or cookies set to be deleted as it closes (0080; brought in by the fourth as it was first) | all three back at the next start, on both machines; with that setting at every start | gone, on both, as on the third |
| A opens a profile before its folder has heard of B's use of it and logs in to a new site as the folder catches up; or logs out of one and in to another three seconds after it was told (0080, 0081; the same) | the new login gone, the old one back | as the wearer left them, and in the folder |
| A's window closed while B's logins are being taken, and opened again within two seconds, another profile being open (0081; the same) | the window never shown | shown |

The model: two and three machines at random, 20,000 runs of 40 steps a mix; asleep, or cut off; clocks agreeing, or five
minutes apart. Counted: letting go for a use that did not come after its own, and going on though told of a use before its
own that it had not known of. Two machines, asleep, clocks agreeing:

| | lets go | goes on |
|---|---|---|
| both on the second batch | 981 | 199 |
| both on the third | 94 | 925 |
| both on the fourth | 113 | 185 |
| the fourth with the second / the third / the one before all | 1077 / 636 / 1028 | 192 / 184 / 173 |

Of the ways tried, one that asks the two machines' clocks and one that only adds a word to the release both leave a machine on an older
build going on more than twice as often as beside another of its own (474); the half turn, which older builds read
rightly, does not. In the pair with the second batch the first count is some 8 % above that of two of the second in this world, 4 %
with the clocks apart, and below it where machines are cut off: they are uses the machine had not heard of, and more of
those are left to be told of as fewer holds end wrongly for one it knew of (776 of 8784, now 50 of 9463).

**Left as they are, known:** a login that lasts only a session does not go with a profile that moves, in any build, unless its start
continues where it was left: Chromium deletes them as the last window closes, before the logins are written
(`SessionDataDeleter`; seen in the rig, the exception by reading). A second profile of a machine that had no key, first opened after the key had come and after
another machine had it, loses the logins it had here alone. A page opened from outside in a profile that moves here gives
way to the tabs that come with it. Logged out of here in the moment in which the logins another machine left are taken, or in the two seconds before, a site is
logged in again as that machine left it, and one renewed or logged in to again here then, which has a file there, is as it was
there. (Where that machine had handed the profile over to a third, which never took it, the list of its logins is waited
for, up to ten seconds, and so long that holds.) From 20 cookies up a store emptied by the wearer -- browsing data cleared
more than ten minutes before the next start, everything logged out of, or deleted as the browser closes -- and not merged
before it closed is still taken for a loss, and comes back, in every build; to tell them apart the time of the last merge would
have to be kept and compared with that of the clearing. A machine that wakes with its network not up yet and is
turned away by a site with its old login writes the cookie the site gives it instead, and that one is newer than the login
made elsewhere meanwhile (hunt 32; since the fourth batch, and before it beside a machine on the build from before them all). A machine on the build from before all batches that
slept with a profile of few logins open while another used and closed it loses them all, everywhere, as it opens the profile
again: its own update cures that only when it comes before the machine has woken and been told (hunt 33: one that woke,
let its logins go and is updated before the profile is opened again claims its empty store, in this build as in its own;
told from outside by its own record `hold/<machine>.json` -- released, `to` empty, no `saved`, its `turn` the highest --
and avoided by opening and closing that profile once on another machine first; cured in the fifth batch). A page with some 2000 password fields that writes texts of 1 MB holds the browser up for
half a minute and more while a narrow assistant is attached, in every build. A text of one letter
a megabyte long beside a field with 100,000 of it takes a narrow assistant 0.8 s of the browser's thread. A profile with a guessed record and no place in the list stands first in it. And what the third batch left.

**The fifth batch, 2026-12-31 and 2027-01-01: what was tried, on Linux.** One thing, a logout said in the folder (above), and one line
beside it. **Built and tried on Linux alone as this is written, and installed nowhere.** Read by a second pair of eyes twice (hunts 34 and
34b, 2027-01-01), which found what the cures below the tables are for. The rule was
first played out in a model of its own (one site's login on two and three machines of any mix of builds, second by second: logged in to, out
of, renewed by a page, its file lost; asleep, cut off, killed, closed), then with SpatiMesh as it was before all batches and with
the second, third and fourth, and the fourth with its three cures ("today's" below, which every device runs). None of it adds a condition for one system.

| | Today's | With the notes, on both |
|---|---|---|
| A holds a profile and sleeps; B takes it and logs out of one site; A wakes and has B's files at once, B's word that it has the profile 30 s later | the login back on B | logged out of on both |
| One site's file lost from the folder of the machine in use, another machine being on | there again after 18 s | within 3 s; in the first minute or so after the profile was opened, 15 to 20 s |
| The same, the profile closed 5 s later and opened on B | the login gone | there |
| Logged out of a site, and in again 12 s later; then opened on B, and on A | the login on both | the same, no note left |
| Handed over; a machine asleep, taken from, awake and letting go; closed; opened | all logins there | the same, no note ever written |
| A cookie run out by its own date | its file left | the same, no note |
| 200 cookies of one host, for which Chromium throws out those of two others | those two logged out of on every machine | their files stay; B has both logins, and A at its next start |
| A site's login that lasts the session, the profile closed and opened | its file gone | a note |
| A note of an earlier hold than a login's; of a later one, the login just changed by its page; of the same | - | the login stays; goes; goes |
| A machine with no key, with a login of its own to a site logged out of elsewhere | keeps it | keeps it, writes nothing; given a key, it writes that login |
| Beside a machine on an older build | - | a logout deletes the file, a lost one is back after 15 s; the other updated, a note, and at once |
| The machine that slept with a profile of three logins open on the build before all batches, woke, let them go, and is updated before it opens the profile (0081; "Left as they are" above) | all three gone everywhere | there |

The model, as it was before those cures: 32,000 runs a pair; undone, a login there that was ended; lost, the login made last not there; older, there with an
older cookie than the site gave last. Two machines:

| | today's, both | the fifth, both |
|---|---|---|
| asleep | 124 / 1059 / 117 | 63 / 980 / 115 |
| the same, clocks 5 min apart | 117 / 1199 / 116 | 56 / 1105 / 118 |
| the same, records 30 s late | 742 / 1316 / 258 | 117 / 1234 / 228 |
| cut off from each other too | 692 / 1503 / 230 | 355 / 1459 / 237 |
| cut off, clocks apart, records late | 1319 / 1687 / 297 | 547 / **1981** / 285 |

With an older build on one of two machines or on any of three, the counts are today's within chance, as the old way is kept there. The one that is
worse, by a sixth, is a login made on a machine cut off, which another, in a later hold or in one of the same number, logged out
of: the older of the two by the order of holds, which today's build brings back by the same fault that undoes logouts. What is left of undone and lost with two new ones is mostly the two
seconds before a change is written: logged in or out and closed in them, another machine opening the profile next. (The model let a
killed browser keep all it had; a real one lost up to half a minute of it, in every build before the cure below.)

**Cured before it ships (0081; 2027-01-01), each with a case that failed before and passes now:** logins the wearer cleared came back after
Chromium had thrown some out for room in the same run; a logout on a full disk was undone; a browser killed within half a minute of a
login or a logout (above), also on a site that keeps another cookie beside its login's; a note numbered lower than the login it ended. The
first form of that last cure ended a login made later on another machine, and was put right the same day. These cases, and the
batch's own that decide, passed on the build that had the other patches of that day in it as well.

With real ends of `spatiand-sync` (700 random histories of three, links cut and opened): a note was in a machine's folder before the
record of the hold it was made in, every time; and a file written again after it was lost gives way to a note made elsewhere
in between, which one dated as new does not.

**Left as they are, known, after the fifth batch:** a logout undone while the machines do not all know each other's builds (above: update
them together). One profile used on two machines that cannot reach each other, logged in to a site anew on one and out of the older login
on the other: the new login may go, and the site asks once more. A note that says which login it ended would mend that; it is not built. The login that a woken machine's page renews, or a guest's cookie it is given, before
the machine has heard of anything, is still written, and is the newer for the folder: three ways to order logins' files by their holds as notes
are were tried in the model, and each lost more logins than it saved. Cleared or logged out of, and closed within two seconds, a
store of 20 cookies or more is still taken for a loss: no note is written of what was not merged. What is said in clear in a site's file, its hold
among it, can be changed by whoever writes the folder; a note cannot be made without the key, but an older file can be put back, as before. An older build's
logout, that machine updated since, is a deletion whose maker now says that it writes notes: a machine in use, half a
minute after that word, writes the login back if the record of that hold is later still; so does one in use that was only cut
off while a machine on an older build, which it never heard of before, had the profile. A machine put away less than 90 days ago on an older build keeps the others on the old way for that long.

**A page's WebXR session in the room (patch 0084; 2026-12-23).** The owner, 2026-12-22: "enable webxr and test
with available sites". Chromium has no WebXR device for Linux but OpenXR's (a Vulkan binding run in a sandboxed
utility process, for an OpenXR runtime that Spatiand has on Linux only) and none at all for the Mac, so SpatiMesh has a
runtime of its own, the same on every system: `chrome/browser/spatiand/webxr.cc`, a `device::VRDeviceBase` that
`ChromeXrIntegrationClient` adds (device id `SPATIAND_DEVICE_ID`, chosen first for immersive-vr). It exists while the room
hands out head poses (`spatiand_xr_v1.get_pose_channel`, asked when a page first uses WebXR); with none (no glasses, a
flat room) pages are told immersive-vr is not supported. A page learns no more before the permission is answered than
that: `isSessionSupported('immersive-vr')` is true while glasses are on (as Chrome says it while a headset is plugged
in). A session: a frameless window of SpatiMesh's own, sized to the picture -- two eyes side by side at the size the
room says an eye is shown at (the pose channel's `render_size`, which a room driving glasses sends with the channel
since this change; 1920x1080 from a room too old to say) -- made the room through `set_eye_layout(side_by_side)` +
`set_layer(projection)` + `set_cursor_drawn` (a `layer_refused` before the sync that follows refuses the session); the
page draws both eyes into shared images the runtime hands it (DRAW_INTO_TEXTURE_MAILBOX), never larger than that size,
shown by the window's compositor (`ui::LayerWithExternalTexture`), so each system's own way of putting Chromium's
pictures on a Wayland surface carries them. Each picture's head is said with the commit that carries that very picture
(`set_frame_pose`, so the room turns a late picture back into place): the window's compositor is given a new surface
id with each picture, and viz hands that id's sequence to the platform with the frame it draws (`gfx::FrameData::seq`),
where `WaylandFrameManager` says it before the root commit; on the Mac, whose frames are committed by the IOSurface
hand-over (mac/wip), the newest told is said with each commit, a picture late at most (the exact tie there needs
`gfx::CALayerParams` to carry the swap's sequence). Frames are paced by the window's compositor taking the last one, a
frame the page did not draw as well. Views and the viewer come from the pose channel's slot (OpenXR's frame is
WebXR's), the page's `local` space levelled at the head of the session's first frame as the OpenXR runtime makes
LOCAL; `local-floor` is Blink's emulated height. Input: the room's pointer on the window (its left eye's half, as the
room sends it to a projection) is one tracked-pointer source (profiles `generic-trigger-squeeze`, `generic-trigger`),
its ray from between the eyes through that pixel, as the room casts it; the left button selects, the right squeezes.
Leaving: the page's `end()`, Escape on the window, closing it from the room's window list (it is named "SpatiMesh: a
page in the room (WebXR)"; on the Deck the Steam button's Windows row, Y closes, X puts it away), the room taking the
layer back, the GPU process going, the page or the browser dying. Blink no longer crashes a page's renderer whose WebGL
context is lost in a session (its own `WEBGL_lose_context`, the GPU process restarted): `XRWebGLDrawingBuffer` called
its gone client. The hook between the browser and the platform is `ui/platform_window/spatiand_immersive.h`, on Wayland
`ui/ozone/platform/wayland/host/spatiand_xr.cc`. Needs `enable_vr=true` (`args.gn`, and the Mac's
`mac/args-mac-ozone.gn`); without OpenXR the isolated XR service is no longer started for nothing. The room puts a room
application's other windows away while it is the room and brings them back after (`hide_vr_companions`, in every room
loop; an application is its process where the system says it, else its Wayland connection: the Mac), and tells them so:
xdg-shell's toplevel state `suspended` (`Spatiand::tell_away`), with which Chromium takes a window for hidden and its pages
stop drawing -- all but the page whose session it is, which Chromium keeps visible (`CalculatePageVisibilityState`) -- and
told the state has gone the moment they are back, they draw at once (the room's log: "drew again N ms after"). Tested
2026-12-23 in deepmagpie's snapshot room (`SPATIAND_SNAPSHOT_POSES=1`; the night's notes, two passes): both eyes, head
turns, each picture's own head with its commit, the room's eye size, the permission asked and answered with the room's
pointer, the pointer's select, every way out, a reload, a GPU process crash and a lost context in a session; the WebXR
samples, three.js, A-Frame and Babylon.js examples; in the Deck's and the Mac's snapshot rooms with each one's own GPU.
Not yet on glasses or on the Beam Pro. Not offered: the pads' buttons and sticks (an `xr-standard` gamepad), hands,
layers, immersive-ar, DOM overlay, bounded-floor.

**Secure DNS and private names (patch 0060, as built on 2027-01-01).** Every name is asked of Secure DNS. Where that answers that a name
does not exist, and the name looks private (a single word such as `nas`, one under a search domain of the system's DNS, or under `.local`, `.lan`,
`.internal` or `.home.arpa`), the system's own resolver may be asked, which knows a router's, a VPN's and a tailnet's names. At first it was asked for
any such name, so that a page could have the local network asked, in the clear, for names of the page's choosing. Now it is asked only when
both are so:

- *The name is the user's own choice:* typed in the address bar (a suggestion picked there too), or opened from a bookmark, the home page or a
  start page, or handed in from outside the browser, such as a link from one of Spatiand's apps; or a restored tab that was reached in
  one of these ways (the owner, 2027-01-01). What Chromium opens as a bookmark counts with them: the reading list, the history's
  groups, the most visited tiles and an installed app's start.
- *The page at the top is of that name's own site.* So the pictures and links within `http://nas/` work, and another site's page cannot ask for `nas`
  though it was typed.

Never for a page's picture, link or redirect to a private name, nor for an extension's call. The choices are kept in memory, for each profile,
until the browser ends; a tab keeps its own with the session. `.local` names go to the system's resolver in any case, by Chromium's own
rule.

What is noticed of it: a tab reached by a *link* on a typed name is not found after a restart until the name is typed or chosen
again; tabs that were open at the update need that once more. Left out, so to be typed or chosen as well: tabs that were pinned at the last exit,
addresses a custom scheme's launch opens, and tab groups that come by sync. A single word typed goes to the search engine, as
before, with no offer of `http://nas/`.

The rig: `/home/paulus/data/tmp/buddy-review/jobdns2/dns.sh <package>` on deepmagpie, half a minute, a headless browser with a scratch profile
and made-up names, which reads in Chromium's network log who was asked: 39 checks, none wrong on the Linux build. Not seen: a real
tailnet's name typed in a window.

## The monthly update (from 2026-11-14)

**SpatiMesh's patches are for Chromium 160.0.8195.60 (`CHROMIUM_VERSION`, written back 2026-12-18; before that 159.0.8154.58, written back 2026-12-09; built that day on all three; installed that night on the Mac and the Beam Pro, and in the public release of 2026-12-09 for the Mac and the Beam Pro; the Deck still ran 157.0.8103.78 then; all three run 160 now), and they are Spatiand's own**
(the owner, 2026-11-13: Cromite had stopped at 153 on 2026-09-15, and he would not wait for it;
meanwhile 157 mended a hole in use against people, CVE-2026-125350). What was taken over from
Cromite, what was left, and how the patches are kept: `third_party/chromium/patches/README.md`.
Every month the version moves to the newest stable Chromium, the same one on the Deck, the Beam Pro
and the Mac.

**Which version:** Linux's stable, on the day (chromiumdash.appspot.com, channel Stable). Termux's
changes for Android's libc (`android-libc/termux`) must be for the same major version: if Termux is
a version behind, the update waits for it or carries those 70 itself.

**The steps**, each on all three before the next is called done:

1. *The tree.* `gclient` syncs the trees that are there to the new tag (the patches are commits in
   the tree and in four of its dependencies; set those aside, sync, put them back). A fresh fetch
   is `build.sh <work> fetch`: about an hour and 30 GB a tree. The Mac's checkout leaves out the
   Linux-only sources (libwayland, wayland-protocols, libdrm, minigbm, libsync, lss, fontconfig,
   cros_system_api): copied from the Linux tree of the same version.
2. *The patches carried*, in a worktree (`third_party/chromium/rebase/`): `drive.sh`, then the
   conflicts by hand, every one written down; then **`audit.py`**: no patch may have lost a file
   without a line that says why. The Mac's port (`mac/wip`) the same way with `applyeach.py`, and
   `mac/gn-ui.py` run again over the new build files. Android's (`android-libc`) with `patch`, in
   order.
3. *Built* on Linux first, past every error (`-k 0`), each fix to the patch's intent and written
   down; then Android and the Mac with Linux's fixes already in. A fix in shared code goes to all
   three trees.
4. *Compared with the version in use*, in each system's test room, never on the owner's data: the
   Deck's (`tools/chromium-test`), the Mac's (`tools/spatimesh-mac-test`), the Beam Pro's without
   an install (its notes in `android-libc/README.md`). At least: starting with a clean log, pages,
   every codec, the privacy values, ad blocking, every Settings page (they are where carried hunks
   go quietly wrong), the shared folder's profiles and bookmarks, passwords against the stand-in
   service. A failed check does not stop an official build: read the log for `Check failed`.
5. *Written back:* each fix given to the patch that owns its file (`attribute.py`, autosquash),
   the patch files made again from the tree, and **applied to a clean checkout to see that they
   give the same tree**. `CHROMIUM_VERSION` in `build.sh`; this page.
6. *Installed* on the three, the version before kept beside it until the owner has used the new
   one.

**The first carry, 153 to 157 (2026-11-13/14):** 310 patches carried, 305 files written (five had
only been changes in dependencies or were mended upstream). Found on the way and mended: the
settings sync set the default search engine from inside the search service's own notification,
which 157 checks at every start; **every Settings page on the Mac ended its tab**, on 153 as well,
for two strings Cromite's "clear data on exit" defines for Windows and Linux only and its page
names everywhere (very likely the owner's Settings fault, which the Deck never showed, since there
they exist); the build's generated flag lists, stale after a patch added to them. In the test rooms
157 gave what 153 gives on the Deck, the Mac and (headless) the Beam Pro. Not seen by anyone in the
glasses yet. Left as they are, for the owner: the ad blocker's lists still come from Cromite's
pages; Chromium 157 reads a kind of HDR metadata track (ITU-T T.35) through an FFmpeg newer than
Spatiand's 9.0.2, so that track is skipped; 157's on-device model switch is one with its
server-side one, so Cromite's line that turned the first off is gone with the feature it named;
HEVC goes to VA-API on the Deck on both versions, which is as the owner wants it (video decoded by the hardware, whichever way; `run.sh` said otherwise and was corrected).

**The second carry, 157 to 159.0.8154.58 (2026-12-01 to 12-09):** carried first onto 159's beta, then onto
stable in memory (`git merge-tree`, no working tree), Termux's 158 set for Android's libc. Dropped on the
owner's word: base/0152 (clear data on exit, the history wipe), his picks of 2026-11-23 (0150, 0083, 0169,
0156, 0247, 0230: back/forward cache, text fragments, WebGPU, keyboard and timer protection, sessions across
an IP change as in Chromium; WebRTC and sensors allowed by default), canvas and font fingerprinting (0037 with
its Skia half, 0155, 0240: they broke sites) and Cromite's extensions for Chrome's Android app (0279). New:
0050 to 0053 (a build fix for 159, WebGPU on AMD with Mesa, no Google Search side panel, AV1 claimed only
with a hardware decoder), and for the Beam Pro android-libc 0029 to 0031. After it (2026-12-11): 0054 and 0055, the
media gaps (above), 0056 (a seek in MPEG-TS or a VOB starts at a keyframe, above), and android-libc 0032 (WebGPU on Adreno). The night of
12-11/12: 0057 (a page's colours, accent and caret Chromium's own, not Qt's or macOS's), 0058 (`hyphens: auto` with
Chromium's own hyphenation and dictionaries carried, nothing downloaded), 0059 (Noto Sans, Noto Serif and Noto Sans
Mono as the default faces, carried in each package from `third_party/chromium/fonts`), with the Mac port's Linux
scrollbars, page theme, menu, page step and web features (docs/spatimesh-platform-differences.md, "Made the same"). 2026-12-17, for the 160 rebase and not yet built into a browser or tested in one (the owner: "just make
for 160"; unit tests passed on 159, the patch's header says what was and was not done): 0060 (Secure DNS stays on, and a name that looks private -- single-label, under a search
domain of the system's DNS config, under .local, .lan, .internal or .home.arpa -- is asked of the system's own resolver
once DoH answers that it does not exist, so a tailnet's, a VPN's or a router's names are found; a public name or a
typo of one never leaves DoH; the owner: "I want to keep the secure dns... but it also check if third party local
dns solve or not too... like tailscale"; narrowed on 2027-01-01 to names of the user's own choice: "Secure DNS and private names", above). The PDF viewer's Text tool is
Chromium's default in 159, so its switch left the launch lines. Written back by folding every fixup into its
patch with plumbing alone (`git merge-tree --write-tree`, `git commit-tree`), three mends a carried revert had
held given to the patches they mend; the files applied to the clean tag (`git apply --cached` on a scratch
index) give the built tree exactly, as do the dependencies' and, through `patch -F 3` as `build.sh` does it,
the Beam Pro's.

**The third carry, 159 to 160.0.8195.60 (2026-12-17/18):** Linux stable was still 159 that day; 160 was Android's and,
as .45, the Mac's stable (the owner: "rebase it the new chromium too"). One tree per machine from now on, updated in
place (the owner, 2026-12-18): deepmagpie `/media/shared/Linux/App/spatimesh-chromium` (and `android/`, its worktree;
build folders and HOME's caches on the RAID share), littleotter `~/Developer/spatimesh-mac-chromium`. The 373 commits
carried in memory (`rebase/replay-drive.sh`, about 45 conflicts by hand, each in
`/home/paulus/data/spatimesh-chromium/carry160/resolve.log`), 0061-0081 and `sub/` applied clean, then fixed past every
build error on the three; written back by folding each fix into its patch in memory (`writeback160/fold.py` on the
share) and checked: the files applied to the clean tag give the built tree. Where 160 moved code a patch changed:
Cromite's two search engines now in `TemplateURLPrepopulateData::Resolver`, the proxy page's reverse bypass in
`proxy_prefs_utils.cc`, crash reporting off in `crash_report_utils.cc`, the disabled-policies switch in
`CreateLocalState`, SpatiKey as platform authenticator in `is_uvpaa.cc`, MP3 kept on our FFmpeg through
`SymphoniaAudioDecoder::IsCodecSupported`, `chrome/browser/ai`'s features built without model execution. Android's
libc: Clang's Android runtimes are fetched apart since 160 (build.sh), Crubit's C++ standard library bindings made
from the NDK's libc++ (android-libc 0033), 0027 and 0032 moved to 160's code. New: 0082 (the room's assistant speaks
with a page) and 0083 (SpatiMesh's mark in place of Chromium's logo, no update check on the About page; the
credit line names the Chromium project, 0005). Left for a later build: the Mac's `app.icns`/`Assets.car` (the helper's
icon), `product_logo_22_mono.png`, `product_logo_name_22*.png`, the Linux `.xpm`, Chrome Web Store icons, the
favicons WebUI pages draw from Chromium's own vector sets. Tested 2026-12-18: docs/spatimesh-bugfixes.md (0060, 0080's
transitions, 0061, 0075, 0078, 0081), page, H.264/HEVC/VP9/MP3, PDF viewer, the GitHub two-finger scroll on Linux and
the Mac.

**Checked 2026-12-11 on the rigs** (a test job, no product code changed; evidence in
`spatimesh-159/test/checklist-1211/` on deepmagpie: `deepmagpie/`, `mac/`, `beam-pro/`, one folder per rig run).
Every run had a scratch home, settings folder (`SPATIAND_APPS_CONFIG`), profile and runtime folder,
`SPATIAND_HMD=null SPATIAND_INPUT=off`; the room was `target/debug/spatiand` of 5514b265 (built `-p spatiand` alone),
SpatiMesh the 159 package of 11:24 (0054 and 0055 in it), on the Mac `out/mac-ozone` of 11:43.

* **The captions menu, by the room's pointer** (`raydown`/`rayup` steps, no DevTools input): an MKV with two SRT
  tracks in a `<video controls>`: the controls' ⋮, Captions, English: "ENGLISH first cue" drawn in the window's
  picture; Deutsch: "DEUTSCH erste Zeile", and after play and pause "DEUTSCH zweite Zeile äöü"; Off: no cue. On
  deepmagpie and in littleotter's test room alike (`mkv-*.png`). An MP4's mov_text track offered as "eng" (it has no
  title) and its second cue drawn in italics as the file has it. A VOB with MPEG-2 and MP2 played with its sound
  decoded (124,416 bytes of audio by 5.4 s, `webkitAudioDecodedByteCount`), also every MKV and MP4 above.
* **Failed then, mended the same day (patch 0056, "A seek in MPEG-TS, M2TS or a VOB starts at a keyframe" above):
  H.264 in MPEG-TS and M2TS lost its first group of pictures when the film was started after its metadata had
  loaded** -- which is what a page's own play button does. The sound played from the start; the picture stood on
  one frame of the next keyframe (or nothing) until the second keyframe came: a 20 s clip with ffmpeg's default
  keyframe every 10 s decoded 5 frames until 11.5 s, a 6 s clip of one group none at all, a clip with a keyframe
  every second played from 1 s. Played at once on `src` the same files played from their first frame; seeking
  back to 0 while playing lost the picture the same way. Seen on deepmagpie (FFmpegVideoDecoder) and on the Beam
  Pro (MediaCodecVideoDecoder); evidence `deepmagpie/ts-media.txt` (the variants, `var.html`),
  `beam-pro/phone-ts.txt`. The cause was FFmpeg's seek in a container with no index, which knows no keyframes,
  not 0054: Chromium 157 did the same, and it was every seek, HEVC ending with a decode error. With 0056 the same
  clips decode 16 to 29 of their 25 frames a second in the first second however they are started or sought, on
  deepmagpie, on the Beam Pro and in the Mac's test room (`spatimesh-159/test/ts-keyframe-1211/`).
* **Menus in the window:** SpatiMesh's ⋮ menu and a submenu from it near the window's right edge, by the room's
  pointer: the submenu opened to the left, inside the window, and a press on its item acted (deepmagpie: Bookmarks
  and lists, Open bookmarks manager, chrome://bookmarks opened; the Mac's test room: Extensions, Manage extensions,
  the window titled Extensions). The main menu, taller than the 800-pixel window (849), hangs past its foot as
  meant. `tools/room-fix-e2e.py` all passed (bad_text_input, caps, f13, caps_freed); it has no popup cases.
* **Typed text in the room** (deepmagpie): `type:` steps (the room's own `typed_text`) into a SpatiMesh page field:
  "Café crème, naïve résumé, Ünïcödé ß€ 日本語" arrived code point for code point, and 😂 and 😍 from the on-screen
  keyboard's emoji page as U+1F602 and U+1F60D (`field2-value.txt`). `spatiquill-e2e.py` all passed,
  `spatipal-e2e.py` all 66 checks passed (typing, accents, wide among them), `spatiloupe-pdf-e2e.py` 32 passed and
  its PDF-asking cases with `SPL_PDFEDIT` 36 passed, `spatiloupe-files-e2e.py` 21 passed. Not run: the PDF cases
  that need a storage service (remote, sendback, unsent, conflict, viewersave): deepmagpie has no Go to build one.
* **Beam Pro** (locked and dozing, no glasses; stand-in display; the installed APK aaccb1ea): SpatiMesh as a room
  window from the app's own run.sh with a scratch home and profile: the MKV's English cue in the stand-in's
  picture (`phone-mkv-standin2.png`), an H.264 TS playing on MediaCodec (the failure above included), the WebGPU
  triangle on qualcomm/adreno-7xx at 57 frames a second in the room (`phone-webgpu-standin.png`). The stand-in's
  first picture was black: its display group had dozed; stopping and starting the stand-in gave pictures again.
* **The Mac's test room drew a GPU-drawn SpatiMesh window black** (`mac/gpu-room-black.png`): chrome://gpu all
  hardware, no GPU crash, title and steps working; with `--disable-gpu` the window was drawn. **The rig's doing,
  not the room's or the scratch home's** (looked into the same evening): the room takes a client's IOSurfaces only
  from processes it started itself (`crates/spatiand-surfaces`, `is_child`: a picture on the GPU is handed over in
  private), and in that run the script the room started had ended at once with SpatiMesh left behind it (the
  room's log: "client.sh (pid 3225) exited" a second after its start), so SpatiMesh was no child of the room and
  its pictures were refused; what is drawn then is black, and software frames (`wl_shm`) need no such hand-over.
  Shown both ways with the same build, scratch home and switches: started by `exec` as the room's own child, a
  page and a playing film are drawn by the GPU (`ts-keyframe-1211/mac-gpu-video-child.png`); started in the
  background by a script that ends, the window is black (`mac-black-detached.png`, the same "exited" line). The
  installed app starts SpatiMesh itself (`own.rs`), so its room has no such path. A rig's client script must
  `exec` SpatiMesh. The captions and menus above were seen with `--disable-gpu`.
* **Not run:** `cargo test --lib` of `crates/spatiand-mac` on littleotter. Its test build is of 01:06 and the shared
  compositor changed since (c4358d43), so it needed a rebuild, and the owner was at the Mac for the whole 40
  minutes waited (input idle never past ten minutes, 16:27 to 17:07): no build while he uses it.
