# Remote applications and games

Spatiand as the client for applications running on another machine: one window each, not a
remote desktop. The server is `spatiand-host`, an independent, portable Linux daemon that owns
the applications and outlives the connection.

The design is in the plan; this file is the record of what has been **measured**, and of the
decisions those measurements forced. Everything below marked **[verified]** was run on the real
hardware on the date given.

Code: `spatiand-stream` (the wire, no GPU, no network — tested on any machine), `spatiand-host`
(the server), `spatiand::remote` (the client, inside the compositor).

---

## The two machines

| | Deck (client) | the host machine |
|---|---|---|
| OS | SteamOS 3.8.16 | Ubuntu 26.04, kernel 7.0 |
| GPU | AMD Van Gogh, Mesa 25.3 | AMD Strix Halo (Radeon 8060S), Mesa 26.0.3 |
| VAAPI decode | H.264, **HEVC, AV1** | all of them |
| VAAPI encode | — (not needed) | **H.264, HEVC Main/Main10, AV1** |

## What the hardware can do — 2026-09-17/18

**The Deck decodes HEVC and AV1 in hardware.** **[verified]** by feeding it x265 and SVT-AV1
streams and watching libavcodec choose the hardware path (`Format vaapi chosen by
get_format()`), not a software fallback. This was the open question that decided the codec
list.

**Decode is cheap, and the limit is a total, not a per-stream one.** **[verified]** decoding a
300-frame 1080p HEVC clip *n* times at once on the Deck:

| Streams | Wall time | Frames/s in total |
|---|---|---|
| 1 | 0.91 s | 330 |
| 2 | 1.63 s | 369 |
| 4 | 3.08 s | 390 |
| 6 | 4.55 s | 396 |

So the block saturates at **about 390 fps of 1080p**, wherever those frames come from: roughly
five windows at the glasses' 72 Hz, or one much larger picture. That is the number the
head-aware bitrate rule has to live inside — a room with a dozen remote windows in it works
only because the ones nobody is looking at are not being sent.

**Encoding is not the bottleneck.** **[verified]** on the host machine, 300 frames each, no B-frames:

| Codec | 1920×1080 | 2304×1296 |
|---|---|---|
| H.264 | 1.5 ms/frame | 2.0 ms/frame |
| HEVC | 1.4 ms/frame | 2.0 ms/frame |
| AV1 | 1.4 ms/frame | 1.9 ms/frame |

Those include a CPU→GPU upload the real path will not do, so they are an upper bound. HEVC and
AV1 cost the same as H.264 here, which means the codec can be chosen for what it does to the
*bitrate* rather than for what it costs to produce.

## What that settles

- **HEVC by default, AV1 where both ends have it, H.264 as the fallback.** The Deck decodes all
  three, this host encodes all three, and none of them is slow enough to matter.
- **There is no reason to send a window nobody is looking at.** 390 fps is a budget, and a
  headset knows exactly which windows are worth spending it on.

## The library question

**The Deck can build VAAPI code with nothing installed.** **[verified]** `cros-libva` compiles
and runs inside the `holo` container, which has neither `va.h` nor `libva.so`, by pointing it
at vendored headers and at the host's own libraries through the distrobox mount:

```text
CROS_LIBVA_H_PATH=<vendored libva 2.22 headers>
RUSTFLAGS="-L <dir with libva.so -> /run/host/usr/lib/libva.so.2>"
```

The probe printed the Deck's own driver string. Headers are pinned to **libva 2.22**, which is
what SteamOS ships; Ubuntu's 2.23 headers do not compile against `cros-libva` at all (its VP9
encode struct gained two fields), so pinning is required rather than tidy.

**`cros-codecs` cannot encode HEVC.** It has stateless encoders for H.264, VP9 and AV1, and
decoders for H.264, HEVC, AV1, VP8 and VP9. So the two ends use different libraries, each where
it fits:

- **Client decode: `cros-libva` + `cros-codecs`.** Pure Rust over libva, and it needs nothing
  installed on the Deck or in its build container.
- **Host encode: libavcodec's VAAPI encoders.** HEVC included, mature rate control, and an
  ordinary package on the ordinary Linux machines the host is meant to run on.

Both are VAAPI underneath, so the pipeline is the same shape either way. Writing an HEVC
encoder against `cros-codecs`' own traits would remove the second library and is worth
reconsidering if libavcodec ever becomes awkward to ship.

## The host runs applications — 2026-09-18

`spatiand-host` is a headless Wayland compositor with no shell, no window management and no
screen. **[verified]** on the host machine: it opened a socket, built a GLES renderer on
`/dev/dri/renderD128`, offered dmabuf v4 in **312 format/modifier pairs**, launched Chrome from
its catalogue, and saw the window appear and draw — all with no display, no seat and no desktop
session involved.

```text
spatiand-host --list          # what the catalogue holds
spatiand-host --run chrome    # start it and report what its windows do
```

**The frame callback is the throttle, and forgetting it looks exactly like a frozen
application.** The first run showed Chrome drawing two frames and then nothing, on a page with
a running animation. Nothing was stuck: a client draws again only when the compositor says it
may, and this one never did. With `spatiand_host::pace` wiring that up, the same page committed
**~125 frames per two seconds** — 62 fps at the placeholder 60 Hz.

That makes the callback the single place where "how often may this draw" is decided, which is
where it belongs:

| Window | Woken |
|---|---|
| The one being used | the session's own refresh (72 Hz on the glasses) |
| In view, not in use | half of it |
| Behind the buddy | about once a second |
| Nobody attached at all | about once a second, never zero |

Never zero, because an application that is never woken never finishes starting, never notices
it was resized, and shows a stale picture the moment the buddy turns back to it.

**The rate has to be counted from when a frame was *due*, not from when the loop got to it.**
The first version allowed a wake three quarters of an interval early, so a coarse loop would
not skip frames — and produced 84 wakes a second from a 72 Hz setting. Counting from the due
time keeps both the rate and the phase. There is a test for each of those mistakes.

## Pictures leave the GPU — 2026-09-18

The whole path runs: Chrome's window, composited, converted and encoded to HEVC without a
single pixel crossing the CPU. **[verified]** on the host machine — 480 frames written, decoded
afterwards, and the picture is the window, right way round and the right colours.

```text
spatiand-host --run chrome --encode /tmp/win.hevc
```

**Cost, at 1280×800:** **1.2 ms per frame**, of which ~0.9 ms is the GL composite and the rest
is handing the frame to the encoder. Occasional spikes to 45 ms, which is the thing to fix
next (below). A still page produces nothing at all; the numbers above are an animating one.

### The buffer belongs to the encoder, not to the compositor

The obvious arrangement — allocate a buffer with GBM, composite into it, hand it to the
encoder — **does not work**, and the failure is worth writing down because it cost an hour.
libavutil will not create a pool of dmabuf-backed frames at all: `av_hwframe_ctx_init` on a DRM
device answers `ENOSYS`, because a dmabuf is something it expects to *receive* from elsewhere,
not to allocate.

Turned around, every step is supported:

1. VA-API allocates a BGRA surface (libavutil's own pool).
2. `av_hwframe_map` lends it out as a dmabuf.
3. The dmabuf becomes a smithay `Dmabuf`, which the GLES renderer binds as a render target.
4. The window's whole surface tree is drawn into it.
5. `scale_vaapi` converts BGRA → NV12 on the GPU's postprocessor.
6. The VA-API encoder produces HEVC.

One allocation for the life of a window, no import per frame, and nothing copied in either
direction.

### Two other things that had to be right

- **A hardware filter graph cannot be configured from text.** `avfilter_graph_create_filter`
  with `pix_fmt=vaapi` returns `EINVAL`, because what a VA-API frame *is* lives in a frames
  context, not in an argument string. The source has to be allocated, given
  `av_buffersrc_parameters` carrying the frames context, and only then initialised.
- **The composite waits for the GPU before the encoder reads.** That wait is a real cost and
  the reason for the spikes: the thread does nothing while the GPU finishes. The fix is to hand
  the fence to VA-API instead, and it needs a second buffer to be worth anything, so it waits
  until there is a network to keep busy.

## Frames cross the network — 2026-09-18

**[verified]** host and probe on one machine: paired, connected, launched
Chrome by name, and received **773 frames with none lost**, reassembled from datagrams and
written to a file that decodes to the window.

```text
spatiand-host --fingerprint          # what this host is
spatiand-host --pair                 # open pairing for two minutes; shows the code to type on the device
spatiand-host --paired / --trust / --forget
cargo run --release -p spatiand-host --example probe-session -- <host:port> <fingerprint> \
    --launch chrome --out /tmp/seen.hevc
```

`probe-session` is a session with no headset: it does what Spatiand will do, and is the way to
check the link without a compositor, a GPU or anybody wearing anything.

### Pairing is a code shown at the host and typed on the device

*Rewritten 2026-11-10; until then `--pair` trusted the next session to connect, the device showed
a code worked out from both certificates and the host asked y/N.* That was wrong: ssh proves who
is at the **host**, and nothing about which device connected in the meantime. Anyone who reached
the host in those two minutes and was answered "yes" -- by a person who saw the code already on
their own screen and pressed y -- was paired, and a paired device is put on the owner's roster,
where the person's key and data follow it. The code proved nothing, because anyone can work it out.

Now (`spatiand_stream::pairing`, the same code on the Linux and the Mac host):

1. `spatiand-host --pair` (or the Mac's **Let a new device pair**, or the settings app's **Pair a
   headset**) opens the window and **shows a fresh random six-digit code at the host only**. It is
   never sent, and nobody at the host is asked to say yes. `--pair` asks the host that is running;
   where none is, it says so and ends (until 2026-12-24 it became a host itself, and had the port when
   the service came to listen).
2. On the device: Remote computers → Add a computer, the host's address, then **the code, typed**.
   The device never shows a code of its own.
3. The two run SPAKE2 with the code as the password and both TLS certificate fingerprints as the
   identities (device A, host B), then confirm the key both ways (HMAC-SHA256): the host sends
   its confirmation with its reply, the device checks it -- a wrong code ends there with nothing
   written down -- and sends its own, which the host checks before it writes the device down
   and lets it in.
4. A wrong code costs an attempt; three close the window. A man in the middle has a different
   certificate on each leg, so it cannot relay one leg into the other and is left with one guess.

A device not paired is told nothing but the pairing replies, and nothing it says but its pairing
messages is listened to -- not even its microphone. A device from before this change that tries to
pair is refused with "update Spatiand on this device"; a new device that meets an old host is let
in without proof, notices, and writes nothing down ("update it, then pair again").

**Trust is a list of certificate fingerprints, and an empty list means nobody.** Not an address
range: `100.64.0.0/10` is shared carrier space, which a phone tether hands out, so "it is on
that network" says nothing about who it is.

### TLS is not optional and costs nothing

QUIC has TLS 1.3 in the protocol; there is no unencrypted mode and quinn will not start without
one. That is convenient rather than a burden — the certificate *is* the identity pairing pins,
so there is no separate authentication scheme to invent.

What computes it is the one BoringSSL every program shares (`crates/spatiand-tls`; aws-lc until
2026-12-29). An end of before and one of after reach each other both ways (`tools/old-and-new.py`), so
a host and a device need not be updated together. QUIC's packet and header keys are ours there, as
BoringSSL's provider for rustls has none: held to RFC 9001's own packets, byte for byte.

### Two things that cost time

- **A QUIC endpoint must be created inside its runtime.** Building one before entering the
  tokio runtime fails with "no async runtime found", from a line that does not look
  asynchronous at all.
- **A TLS 1.3 client finishes its handshake before the server has checked its certificate.** So
  an unpaired machine's `connect` *succeeds*, and the refusal arrives a moment later as the
  connection closing. Nothing may treat a connected socket as an authorised one; the first
  exchange is the proof. There is a test for exactly this.

## Over a real network, to the Deck — 2026-09-18

**[verified]** host on the other machine, `probe-session` on the Deck, over Tailscale on wireless:

| | Quiet page | Busy page (400 moving rectangles) |
|---|---|---|
| Frames | 1712 in 30 s (~57 fps) | ~40 fps |
| Bitrate | 1.5 Mbit/s | **24 Mbit/s**, at a 25 Mbit ceiling |
| Lost | **0** | **0** |
| Round trip | 15.7 ms idle | 30.5 ms under load |

Both decoded on the Deck afterwards and are the window, sharp, with the browser's own text
legible.

**The round trip doubles when the link is busy** — 15.7 ms to 30.5 ms — which is queueing on
the wireless path, not the host. It is the argument for the bitrate ceiling being a real
setting rather than decoration: the difference between those two numbers is felt by a head.

### The frame rate is the rate controller's divisor, and leaving it out quietly ruins the picture

The first run over the network sat at **1.5 Mbit/s against a 25 Mbit ceiling** and looked like
a bad video call: smeared blocks, unreadable text. Nothing reported an error.

`AVCodecContext.framerate` was left at zero, so libavcodec fell back to the time base — a
thousand frames a second — and gave every frame a thousandth of the ceiling. Setting it to the
session's display rate produced 24 Mbit/s and a sharp picture from the same code.

Worth knowing what that field *means* here: it is the number the ceiling is divided by, not a
promise about how often a window draws. Windows draw when they have something to show, which is
usually less often.

## The Deck decodes what the host encoded — 2026-09-18

**[verified]** end to end: the host composited Chrome, encoded it, sent it over Tailscale;
the Deck received 818 frames and decoded every one on its own GPU, and the picture is the
window.

**3.73 ms per frame** at 1280×800 (median 3.19, worst 11.18), decoded one frame at a time, the
way the link delivers them.

```text
probe-decode /tmp/deck-heavy2.hevc --out /tmp/frame.nv12 --frame 200
```

### The decoder is libavcodec too, after a false start

The first attempt used `cros-codecs` over libva: pure Rust, and it needs no ffmpeg at all,
which is exactly what a machine with no headers wants. It cannot run on this GPU.

`VaapiBackend::new` opens its decoder by creating a **16×16** probe context, and radeonsi
refuses any video context smaller than **64×64**. Measured directly, both codecs:

| Context | HEVC | H.264 |
|---|---|---|
| 16×16 | refused | refused |
| 64×64 and up | fine | fine |

Working around it means forking a 5 MB dependency over one constant. Using libavcodec at both
ends instead costs nothing extra, because the same trick that gave the Deck libva gives it
ffmpeg: **the libraries are there and only the headers are missing**. SteamOS ships the whole
of ffmpeg 7.1.1 with its `.so` symlinks, so the headers are vendored at that exact version and
the system's own libraries are linked:

```text
FFMPEG_INCLUDE_DIR=<vendored ffmpeg 7.1.1 headers>
FFMPEG_LIBS_DIR=<dir of symlinks into /run/host/usr/lib>
FFMPEG_LINK_MODE=dynamic          # without this it looks for static libraries and fails
```

The host built against ffmpeg 8 then, the Deck against 7.1, and neither had to agree with the
other: the two ends agree on a *codec*, which is the only agreement a video format needs. (Both
are on the FFmpeg Spatiand builds now, `third_party/ffmpeg`: the Deck since 2026-10-22, the host
as the package below.)

### A decoder must be told to stay on the GPU

`AVCodecContext.get_format` has to pick `AV_PIX_FMT_VAAPI`. Left alone, libavcodec chooses a
software format whenever one is offered and everything still works — the picture is correct and
every frame is being copied out of the GPU and back again.

### A file is not a stream of frames

Handing the whole file to the decoder produced **one** picture and "two slices reporting being
the first in the same frame". Nothing was wrong with it: a file has no frame boundaries, and
the decoder wants one access unit per call. `spatiand_video::split` finds them with
libavcodec's own parser. The link never needs this — a frame arrives as a frame — but a capture
written for inspection does.

## A remote window in the room — 2026-09-19

**[verified]** a Chrome window running on the host machine, drawn as an ordinary Spatiand window:
the observatory environment behind it, the status bar reading "1 window", a title bar saying
*chrome on <the host>:47600*, a close button, and the page animating inside the frame.

The client lives **inside the compositor** as an in-process Wayland client over a socket pair
(`crates/spatiand/src/remote/`), so a remote window is a real `wl_surface` and gets the title
bar, moving, resizing, focus and per-application layouts for nothing.

### What the buddy found that the logs did not

The first session in the glasses reported: the window appears, it can be moved, the picture is
frozen, and both CPU and GPU are pegged. The log said frames were arriving. Both were true,
and the cause was one bug:

**Buffers were only reclaimed on the path that shows a frame** — and that path is skipped while
the compositor is holding two of them. So it wedged at two after the first second, dropped
every frame after that (1759 in two seconds), and spun. Reclaiming on every pass of the loop
fixed it. Three related faults came out of the same session:

- **A frame dropped for being late was thrown away.** Safe only if another follows; for a window
  that has just gone still, none does, and the buddy keeps whatever was on screen for ever.
- **A session attaching to a still window was sent nothing at all,** because nothing had
  changed. Attaching now forces one fresh frame of every window.
- **A reattaching session was never told what its windows were streaming,** so it showed a
  window that could never paint.

### The unfinished part: handing a decoded picture to the compositor

This is not finished and the write-up is the honest state of it.

The pictures are right. Read back from the decoder, and again after the colour conversion, they
are pixel-perfect — there is a `SPATIAND_REMOTE_DUMP` that writes out the exact picture being
handed over, and it is the window. What the compositor samples from the same surface is often
**flat grey, or a smeared diagonal band of colour**. Its import succeeds, the format (`AR24`)
and modifier are ones it advertises, the stride matches, and the surface is synchronised with
`vaSyncSurface` before it is handed over.

Four arrangements were tried:

| | Result |
|---|---|
| Map the surface to a dmabuf every frame | wrong |
| Map once per surface and keep the mapping | **right — but leaks** |
| Keep a bounded cache and evict the oldest | wrong |
| Map, copy the descriptors, free the mapping at once | wrong |

The second works and cannot be kept: a mapping pins its surface, so the filter never reuses one
and allocates a fresh four-megabyte surface for every frame — 589 in one short run. And it is
not reliably reproducible, which points at synchronisation rather than lifetime.

**The way out is to stop exporting VA-API surfaces per frame at all**: hand the compositor the
*decoder's* NV12 buffers, which come from a fixed pool that is reused, and let the scene sample
them with an external YUV sampler. That deletes the colour conversion entirely — a whole GPU
pass per frame — and bounds the buffers by the decoder's own pool. It needs a second shader in
`spatiand::gl` (`samplerExternalOES`) and a flag on `WindowQuad`, and it is the next thing to
do.

### Input

Pointer, buttons, scroll and keys are carried and delivered to the window they were aimed at
(`spatiand_host::input`) — the host is a compositor, so there is no injection and no guessing
which window a click belongs to. Written and building; not yet confirmed by a click landing in
an application, because the picture had to be right first.

## Still to measure

- The zero-copy path at both ends: a client's dmabuf imported straight into the encoder, and a
  decoded frame handed to a `wl_surface` without a copy.
- Glass-to-glass latency, against Sunshine and Moonlight on the same machine and network.
- Whether a still window really does cost nothing.

## What the grey window actually was — 2026-09-19

**Not the buffer handover.** A day went into that theory, and it was wrong.

The picture on the glasses was flat mid-grey with faint square blocks in it. That is exactly
what an HEVC decoder draws when it decodes a run of frames *without the one they refer to*:
YUV 128/128/128 is what a missing reference comes out as, and the blocks are the changes each
later frame adds on top. The session loop had a rule — "if several frames arrive while one is
being decoded, the last one wins and the rest are dropped" — and it was applied to frames that
had **not been decoded yet**. A compressed frame is a difference from the one before it, so
dropping any of them corrupts every frame after it until the next keyframe. The log said so the
whole time: "142 dropped", "235 dropped".

It hid for so long because every check read back the **first** picture, which is a keyframe
and therefore perfect. Reading back the fortieth, and looking at what the compositor's texture
actually held, showed it. Now:

* every frame is decoded, in order; only *showing* a picture a newer one has overtaken is
  skipped;
* after a loss or a decode error nothing is decoded until a keyframe arrives, and the window
  keeps its last good picture meanwhile;
* a backlog past half a second is thrown away in favour of a fresh keyframe.

**And a host bug made it worse.** `refresh_all`, meant to send one frame of every window when a
session attaches, was never reset — so from then on every window was encoded on every turn of
the host's loop, changed or not: ~220 pictures a second at ~90 Mbit/s against a 25 Mbit
ceiling. On Tailscale that is loss, and every loss was a wait for a keyframe. It is reset after
one pass now, and the encode rate is also capped at the display rate per window, because
Chrome commits more often than it is asked to draw.

Measured afterwards, Chrome on a busy test page:

| | before | after |
|---|---|---|
| host frames per second | ~220 | ~58 |
| bitrate | ~90 Mbit/s | ~24 Mbit/s (25 ceiling) |
| shown on the Deck | ~6–30 fps, grey | ~57 fps, correct |
| skipped waiting for keyframes | ~70/s | none after the first |
| decode | 3–5 ms | 3.5 ms |

### What else changed on the way, and stays

* **The colour conversion writes into surfaces the session owns**: a fixed pool of five,
  linear, exported once, each lent to the compositor and returned on `wl_buffer.release`. The
  old `scale_vaapi` path leaked a four-megabyte surface a frame, and exported DCC-compressed
  surfaces (`DCC` + `DCC_RETILE`) as a single plane where the layout needs three. Whether that
  alone would have drawn wrongly was never settled, because the real fault was found first; the
  pool removes the question. See `spatiand-video/src/convert.rs`.
* **Exports go through `vaExportSurfaceHandle` directly**, with separate layers, the way mpv
  does, instead of libavutil's mapping.
* **`dmabuf::settle` warns when a client's buffer would import as an external texture**, which
  the scene cannot sample. It has never fired; it is one comparison and it would otherwise be
  invisible.

## Configuring a host from the headset — 2026-09-19

Every host offers **Host settings** first, before anything is configured. It is
`spatiand-host-config` (egui), installed beside `spatiand-host`, and it runs inside the host like
any other application, so it arrives in the headset as an ordinary window:

* **Applications** — the catalogue, each entry with its icon, and Open / Edit / Remove. Open asks
  the running host to start it (`launch <id>` on the control socket), so it is attributed and
  streamed exactly as if the headset had asked.
* **Add installed** — the machine's desktop entries, searchable, one press to add.
* **Edit** — name, program, arguments, working folder, environment, icon, window or VR, flat or
  3D, sound layout, controller profile, what happens when the headset leaves. Files and folders
  are chosen with a built-in browser, because a host has no file-chooser service and its screen
  is not where the person choosing is looking.
* **Network** — the bitrate ceiling (shared between open windows), frame-rate cap, idle rate,
  port. (Found 2026-12-06, going through these for the Mac: **the idle rate and its delay are
  written to `host.toml`, printed when it is read, and used by nothing** -- a window that is not
  changing sends nothing whatever they say. The same is true of an application's *controller
  profile* and *what happens when the headset leaves* in `apps.toml`: the pad is always the
  eight-axis one, and a window nobody is attached to is paced at one picture a second. They are
  either to be made to do what they say or taken out of the settings; neither is done. The share
  of the ceiling each window gets is `spatiand_stream::budget` since that day, where the Mac as a
  host uses it too.)
* **Pair a headset** — the same as `spatiand-host --pair`, without a terminal: it shows the code
  to type on the headset (see *Pairing is a code shown at the host* above).

It writes `apps.toml` and `host.toml` atomically; the host is told by the system when either has
changed (`kept.rs`; it looked once a second until 2026-12-25), re-serves the catalogue to a
connected headset, and restarts streams when the bandwidth changes. Each change is made to the list
as the file has it at that moment, so it may be edited by hand while the window is open; and a file
that does not parse is kept beside the new one, as `apps.toml.unread` (both since 2026-12-31).

**Icons** are found by `spatiand-host-catalog::icons`, in order: the one chosen in the settings
app (a path or a theme name — this is what makes them replaceable), the application's desktop
entry matched by the program *after following links* (Chrome's two names are two links to one
file), and otherwise an image beside the program or one folder down (Firestorm's
`res-sdl/firestorm_icon128.png`). They cross the wire as 128-pixel PNGs; the headset keeps them
in `~/.cache/spatiand/remote-icons/` and uses them for the launcher bubble and the title bar.
The settings app carries its own icon, since no two icon themes agree on one.

**Titles** are the window's own, followed by the host's name: "heavy.html - Google Chrome —
workshop". They follow the application as it renames the window.

Protocol version is now **2**: catalogue entries carry the chosen icon beside the rendered one.

## First buddy test of the settings app — 2026-09-19

What was found wearing it, and what each turned out to be:

| Seen | Cause | Fix |
|---|---|---|
| Chrome grey, only animated parts drawn | On reattach the host sends one keyframe of a still window; it can overtake the message announcing the stream and be dropped. The session never asked again. | A stream with no keyframe asks every half second until it has one. |
| Black bar top and left, cut off right and bottom | The host drew each surface at its origin, ignoring the window geometry inside Chrome's shadow; and passed canvas-relative damage where element-relative is expected, which clipped the edges. | Drawn from the geometry; damage is each element's own. The host now also offers `xdg-decoration` and answers server-side, so Chrome and winit stop drawing shadows and frames at all. |
| Right-click and menus did nothing | Popups were never configured, so never shown, never drawn, and not clickable; a press on a menu's subsurface counted as outside it. | Configured on first commit, kept inside the window, drawn with the window, hit-tested before it, and dismissed by a press elsewhere. |
| L2 mapped as right-click missed | A layout's mouse button lands at the layout's own cursor, which started mid-window and never followed the laser. | The laser moves that cursor too. |
| Chrome stuck on an invisible dialog | Its update bubble is a popup (see above); GTK file dialogs could also go to the desktop's portal on the host's own screen. | Popups are shown; apps get `GTK_USE_PORTAL=0` and `GDK_DEBUG=no-portals`. |
| Host settings: black bars right and bottom | The damage clip above. | Same fix. |

Also found on the way: **holding Y to force-quit a remote window would have killed the session
itself**, because the remote client's credentials are the session's own. `pid_of` never answers
with the session's own pid now, and a remote window is force-quit on its host
(`ClientMessage::ForceQuit`), which kills the application's process group — apps are started
in their own group for this. And the host never reaped its children: every app that quit left
a zombie and a stale pid a later force-quit could have signalled.

The settings app gained **Running** (each window, with Close and Force quit) and **Restart the
host**; the control socket gained `list`, `close <window>`, `kill <app>` and `restart`.

Checked from the headset side with scripted clicks: a right-click opens Chrome's menu in the
picture, choosing Inspect opens DevTools; a second Chrome window arrives as its own window; Host
settings' Running and Applications pages fit their window with every button visible.

## Keys arrived two rows off — 2026-09-19

P typed 8. The wire carries evdev codes (what `wl_keyboard.key` already is), and smithay's
`KeyboardHandle::input` takes XKB codes, eight higher — its own libinput backend adds the 8.
The host subtracted 8 instead, so every key landed sixteen codes low: evdev 25 (P) became XKB
17, which is evdev 9, the 8 key. It adds 8 now.

## Sound — 2026-09-19

Each application the host launches gets a sink of its own, `spatiand-host.<app>`, and is told to
play into it through `PULSE_SINK` and `PIPEWIRE_PROPS` — inherited by children, so a browser's
audio process follows. The sink is a stream of the host's own connection to PipeWire (`crates/spatiand-pipewire`)
that records and declares itself `media.class = Audio/Sink`: applications can pick it, and what they play is
handed to the host. Nothing to install where PipeWire runs.

It is there again whenever PipeWire is, by itself, so an application that goes on running while that is started
again is heard in the headset again, and one that was started before there was any is as soon as there is.

**It was a `pw-record` for each application until 2026-12-24**, whose standard output the host read. That had to be
started again with every PipeWire, was handed over 21 ms at a time, through C's own buffer, and could not be on
Ubuntu 22.04: PipeWire 0.3.48's `pw-record` takes no properties, so every application there played on the computer
itself. (The host's tests of it pass with the library, daemon and tools of 0.3.48.) An application's sound, by
`tools/remote-sound-e2e.py`, a run each:

| | later than the application plays it, before | since |
|---|---|---|
| cable | 73 ms, none missing | 68 ms, none missing |
| wireless | 87 or 88 ms, one gap of 4 ms | 68 to 79 ms, one gap of 5 ms |

Silence that lasts longer than a second is dropped on the host; the pauses within a sound go with it (since
2026-12-31: every ten milliseconds of silence was left out, and the pause with it). Everything else goes as raw s16 48 kHz stereo (1.5 Mbit/s) on one
QUIC stream per application, opened when it first makes a sound (`spatiand_stream::audio`). On the
Deck each stream is played into that application's window sink — the same kind
of sink a local window gets — so it is placed at the window. (By a `pw-cat` until 2026-12-24; what that
came to is told below, and what plays it since under "The Deck plays it itself".)

Checked with `probe-session`: three seconds played into `spatiand-host.chrome` arrived as three
seconds of sound. Chrome clears its own `/proc/<pid>/environ`; its children show the variables.

## The grey came back: whole frames lost — 2026-09-19

The reassembler notices a frame with pieces missing, but not one that never arrived at all. Over
Tailscale on WiFi that happens, and the next frame went to the decoder with its reference gone:
`Could not find ref with POC …`, and the grey picture made of nothing but changes. Frames are
numbered per window, one after another, so any gap in the numbering now stops decoding until a
keyframe, exactly as a partial frame does. The log line says `N lost whole`. The QUIC datagram
buffers are larger too (4 MB out, 8 MB in); quinn drops datagrams silently when they fill.

## Sound on the speakers, stale pictures, a test page — 2026-09-19

- **Sound went to the Deck's speakers, not the window.** A toplevel is announced before its app
  id is set, so a remote window always arrived with none and never got its keyed sink. Windows
  that arrive without one are now looked at again each frame until they have one.
- **Flicker.** Sound over WiFi arrives in bursts, and was played the moment it came; every gap
  was a dropout. The player now gathers 60 ms before playing and again after running dry, and
  drops back to 60 ms in one step past 250 ms.
- **A picture that stayed broken.** The host skipped any window that had not changed, even when
  the session asked for a keyframe, so a broken stream on a still page waited until the page
  moved. A keyframe request is now always answered.
- **Chrome opened a test page.** The catalogue entry was still the one used for testing (a
  profile in `/tmp`, `file:///tmp/heavy.html`). It is plain `google-chrome --ozone-platform=wayland`
  now, on the user's own profile.

## Typing one keystroke late — 2026-09-19

In a terminal, "l" appeared when "s" was typed. Keys were delivered on time; the picture was
not. FFmpeg's VA-API encoders default to `async_depth=2` and hand a frame's packet out only when
the next frame is submitted — invisible on anything moving, one keystroke late on a still
terminal, because only the next keystroke made a next frame. The host sets `async_depth=1`
(ignored by FFmpeg before 5.0). Smithay's `send_keymap` log line on every key is its tracing
span, not a keymap being resent.

## X11 applications on the host — 2026-09-19

Firestorm's Linux build draws through GLX. Told `SDL_VIDEODRIVER=wayland` with no X server, SDL
made it a Wayland window and it crashed in `initGL` ("We're not running under X11? Wild."). The
host now runs its own XWayland and window manager (`crates/spatiand-host/src/xwayland.rs`, cut
down from Spatiand's), gives launched applications `DISPLAY` with Wayland still preferred by Qt
and GTK, and leaves SDL to choose. An X11 window is tracked, encoded, titled, closed and focused
like any other — focus as the X11 window itself, per `docs/x11.md`. Override-redirect windows
(X11 menus, dropdowns, tooltips) are drawn into the picture of the window they belong to, and
pressed there (`menus.rs`, since 2026-11-30; before that they were not drawn, so a
JavaFX dropdown opened and nothing was seen; one larger than its window goes past its edge
since 2027-01-01, below). X11 often does not say whose a menu is: it goes
to the window of the same application under the pointer, else the one with the keyboard. Checked: Firestorm reaches its login screen and streams
at ~50 fps.

The first deploy crash-looped: XWayland is a client smithay inserts with its own client data,
and `client_compositor_state` unwrapped the host's, panicking inside a Wayland callback that
cannot unwind. systemd restarted it into the same panic every three seconds for about a minute.

Sound: the Deck's player keeps its output for a minute of silence instead of three seconds —
the host sends nothing during silence, so every pause used to restart `pw-cat`, which glitches —
and logs `ran dry N time(s)` when it underruns, so a flicker leaves evidence.

## A green bar, unreachable buttons, and sound that stuttered worse — 2026-09-20

**The green bar down Firestorm's right edge.** A decoder's surface is padded to the codec's
alignment: 1421x954 lives in 1424x960. The Deck's colour conversion set no regions on its VA-API
pipeline, and no region means "the whole surface" — so the padding, uninitialised NV12 and
therefore green, was scaled into the picture. It now passes the picture's own rectangle as both
the source and the output region (offsets 8 and 24 of `VAProcPipelineParameterBuffer`, measured
from the libva 2.22 headers).

**Firestorm's Log In button could not be clicked.** X11's pointer lives on a screen and cannot
leave it, and XWayland took its screen from the host's output: 1280x800, while Firestorm's window
is 1421x954. Everything below 800 was unreachable, which is exactly where the login fields and
button are — and a double-click higher up landed fine, which is why it looked like selection was
working. The host now grows that screen in steps to hold the largest X11 window, as Spatiand does.

**Sound stuttering.** The jitter buffer added the previous round was the cause: it gathered 60 ms
before playing and did it again every time its queue emptied — but the queue empties constantly,
because everything in it goes straight into the pipe to `pw-cat`. The log said "ran dry 99 times
in 10 s". The pipe is the buffer (32 KB, ~170 ms) with `pw-cat` holding 40 ms; the queue only
bounds the delay. What remains is a counter for gaps over 250 ms, which are gaps that were heard.

**It crackled after a pause** (2026-12-23). What lay in the pipe was what had gathered there while
`pw-cat` started. The host sends nothing during silence, so after any pause there was nothing left, and
a `pw-cat` that is given its sound as it arrives never comes to be ahead of it: the rest of a video, and
whatever an application played within a minute of its last sound, had gaps for as long as it went on: 85
in twenty seconds on a cable, 402 ms of them. So a sound that finds nothing before it begins with 60 ms
in hand now, silence as far as it has not come yet; what a stall of the link held back counts for that,
and is not put off any further. The first sound of a `pw-cat` begins with 40, since the rest gathers while
it starts, as before: by how long that took, a first sound was 44 to 121 ms late, until its first pause.
On a cable 40 ms do; over the wireless link they left 9 gaps and 50 left 7.

**And a stall of the link put it off for good** (2026-12-23). What had been held back came after all and
was played as it was, so all that followed was late by as much as had been missed, until the next pause.
A film's sound has none, and its picture is on time again within two tenths of a second. Now there is
never more than 150 ms in hand, in the pipe and before it: where there would be, the oldest is left out,
in whole frames and in one piece, until 60 are left. It never catches up by being played faster. So after
any stall the sound is at most 90 ms later than it was.

That is what it takes, and no more. What is in hand swings by itself, with how late the link brings each
piece and with how much is handed over at a time at either end: by up to 60 ms over the wireless link
(reckoned: 200 sounds with each of 15 such ends), and with less room a sound would be cut without any
stall. Another 21 ms are a page of stereo that `pw-cat` may have read and not played yet, which cannot be
seen from here. And the sound falls behind the picture by what it is later than that: ITU-R BT.1359 has
this noticed from 125 ms on. The picture is late as well, by the link, by its coding and by a frame or two
of the display, some 40 ms, which is reckoned and not measured on a device. So the sound is behind it by
25 to 45 ms as a rule, and by some 110 after a stall at the worst.

Measured with `tools/remote-sound-e2e.py`, a room and a host with a PipeWire each: a tone of five seconds,
three of nothing and twenty more, over the links described under the buddy's microphone; and over one that
lets nothing pass for 100 ms every three seconds, as where a radio looks for other networks. By itself, and
beside a window that changes with every frame, some 20 Mbit/s. How late it is, is told once each stall is
over:

| | gaps in the 20 s, before | missing | later than the application plays it | gaps since | missing | later |
|---|---|---|---|---|---|---|
| cable | none | none | 68 ms | none | none | 65 ms |
| beside the window | none | none | 63 ms | none | none | 67 ms |
| wireless | none | none | 80 ms | none | none | 85 ms |
| beside the window | none | none | 74 ms | none | none | 72 ms |
| 250 ms stalls | 1 | 249 ms | 313 ms | 7 | 1452 ms | 70 to 139 ms |
| beside the window | 3 | 216 ms | 301 to 307 ms | 8 | 1526 ms | 95 to 149 ms |
| 100 ms stalls | 2 | 71 ms | 123, then 148 ms | 6 | 357 ms | 69 to 129 ms |

**So a stall that comes again is heard again**, each of the seven for some 200 ms. Before, the sound was
late enough after the first to ride out the others.

It neither drifts nor goes on leaving something out: over ten minutes of the wireless link it stood at 76
to 77 ms, with one gap of 5 ms; and over ten minutes with 200 stalls there were 200 gaps, one for each and
202 ms long on average, and it was 95 to 104 ms late by the minute, in the last as in the first. The copy
that a recording's surround track gets of a sound without a window was 0 ms apart from it, on the cable and
through seven stalls.

**The Deck plays it itself** (2026-12-24). The room is a client of PipeWire's (`crates/spatiand-pipewire`),
and a host's sound is a stream of its own, `spatiand-audio`'s `player.rs`: PipeWire asks for the next of it with
every cycle, and what is in hand waits in the room, where all of it can still be left out. There is no program
to start, no pipe, no page that may have been read, and no thread that looks every two milliseconds whether
something has come: it was woken 484 times a second for as long as an application on the host had its sound open,
and is 50 times now while that plays, and not while it is silent. The rule is the same, 60 ms and 150 at the most, of which
20 are what PipeWire asks for at a time (130 beside that, as `pw-cat`'s page of 21 ms was within the 150: with 150
beside it, as on the first day, a sound was up to 171 ms late), and now it is the one piece of code that the phone
and the Mac have; and so is the way a sound waits for its window (`heard.rs`). A sound begins in the
middle of a cycle if that is where its 60 ms are: an output may ask for 21 ms at a time, and a sound that
began with the next would be late by some of that for good.

| | before, by `pw-cat` | | | since | | |
|---|---|---|---|---|---|---|
| | gaps in the first 5 s | in 20 s after a pause | later | in the first 5 s | in the 20 s | later |
| cable | none | none | 59 to 83, then 64 to 71 ms | none | none | 73 to 79, then 73 or 74 ms |
| wireless | 1 of 5 ms | none | 71 to 85 ms | 1 of 4 or 5 ms | none, once 1 of 16 ms | 75 to 93 ms |
| 250 ms stalls | 2, 212 to 236 ms | 7, 1435 to 1442 ms | 70 to 138 ms | 2, 210 to 228 ms | 7, 1277 to 1434 ms | 73 to 145 ms |

So nothing is gained in what is heard: it is some 5 ms later on the cable and as much over the wireless link, as the
60 ms are all there now when PipeWire asks, where `pw-cat` counted some that it was about to play. With 45 it was 59 to 80
ms on the cable and 71 to 73 on the wireless link, with no more gaps in these few runs; the 60 are left as the
measurements above found them.

A first sound is as late as what has come until it is known whether it has a window and its stream is made: 44 to
121 ms, and 130 in one of twelve runs on a cable with other work on the machine. All of it is heard, as it may be a
click. After a second it is brought back to its 60 ms, once and in one piece, where it is later than that by more
than 20: until then it stayed as late until its first pause. With a PipeWire that stands still for 100 ms as the
sound begins (`--late 100`) it was 143 ms late for all of its first five seconds; now it is 139 for one, and 72 from
then on.

**The same on the phone and the Mac**, by the same rule (`spatiand_audio::cushion`). There an output asks
for the sound, and what is in hand waits in the engine: 150 ms before a sound begins, since 80 were not
enough on the Beam Pro's Wi-Fi by ear, and 210 at the most. For the Mac's and the phone's own applications,
whose sound is never late, it is 30, and 120 at the most: a player that was held up itself hands over at
once all that it missed, and nothing is left out of what is not too late to be with its picture. (Otherwise
Spatiand's come 10 at a time, the phone's own 20, and the Mac's by the block of its device, 11 as a rule.)
Their engine's file runs in the tests on Linux too, with nothing at its end, and there it showed before and
since:

| | late before | after a stall, before | since |
|---|---|---|---|
| from a host, the link still for 200 ms | 150 ms | 200 ms, for good | 200 ms |
| for 250 ms | 150 ms | 250 ms, for good | 150 ms |
| for 340 ms and more | 150 ms | 331 ms, for good | 150 ms |
| an own application's, the output still for a second, as another device is opened | 30 ms | 331 ms, for good | 30 ms |

A sound shorter than 150 ms, a click, was not heard at all until the next came; it is heard after 150 ms
now. And a recording's surround track stays with the sound: 14 ms lay between them after two stalls of
700 ms. **Nobody has listened to it on a phone or on a Mac yet**, and how late their picture is was not
measured; at 150 ms and more the sound is behind it by some 110, and by 170 after a stall at the worst.

**Two players in one window there** (2026-12-24): a film, and the blips of the page around it. What came
under one name was added together before the engine had it, and for that each waited for the other: up to
60 ms for one that had stopped and was still connected, while 30 are in hand. So there was a hole in the
one as the other stopped, and all that followed was as much later until its next pause. It had been so since
2026-10-25, when the wait came in so that two that both sound are each heard whole. Now each is a player of
its own to the engine, with a cushion of its own, and they are added together as the output asks for them:
each is heard whole, and nobody waits. Reckoned over ten seconds, a hundred times each, for outputs that ask
for 96, 256, 512 and 960 frames at a time:

| beside a film | holes in the film, before | later after it, before | since |
|---|---|---|---|
| a player stops once | one of 30 ms, every time | 30 ms | none, and no later |
| stops nine times, its pieces up to 3 ms late | 2 to 3, 36 to 38 ms together | 36 to 39 ms | none, and no later |
| is there and has said nothing yet | one of 40 ms, every time | 40 ms | none, and no later |
| goes on, and the film pauses four times | one or more after each, 122 to 128 ms together | 30 ms each time | none, and no later |

A shorter wait was no cure. That one has stopped is known 10 ms after its last at the soonest, and an output
that asks for 512 frames at a time leaves 9 in hand: with 12 ms a quarter to a third of the films had a hole
still, and with 15 two players whose pieces came 9 ms late were each heard in pieces, 7 holes and a tenth of
a second lost in ten. Now a player that is late has a hole of its own, and the film has none: from 20 ms on
where the output asks for 96 frames at a time, and from 10 at the worst where it asks for 512 or 960, since
of its 30 no more is in hand just before its next piece. At 96, one that was held up for 50 ms is 50 to 52 ms
late afterwards instead of 20 to 22, and for 100 ms 100 to 102, with nothing left out; held up for 200 it is
no later than before, and the 180 that were too late are not heard.

**A blip is louder beside a film for it, which is the owner's to decide.** Sound of two channels is turned
to two ears at the volume it has; of a wider one every channel is turned down, so that all of them together
are no louder than two: 5.1 to 0.63 of it, 7.1 to 0.58, 5.1.4 to 0.53, 7.1.4 to 0.5. A blip that was put into
a film's own channels was turned down with them. As a player of its own it is as loud as it is with no film
beside it, and so 4.0, 4.8, 5.4 or 6.0 dB louder against that film than before; beside a film in stereo
nothing has changed. The Deck is as it was: a window there has one sink, and in one of twelve channels, as a
window of SpatiMesh's has, all that plays is turned down to 0.5, a film or a blip, beside each other or alone.
To have the old balance on the phone and the Mac, a player would be turned down as the widest one that sounds
in its window is.

Found with it, on both: the output looked its windows up in a list that every piece of every sound, and the
room with every picture, held for a moment as well, and where it found it held it played nothing. With two
sounds and five windows it did so 13 times in two minutes here, 2 ms of every window's sound each time. Now
it always has a list to play, whatever the others are about: one is never changed, another is put in its
place. A window's first sound began 230 to 270 ms late and without its first 200 ms, since the
measured head was opened anew for each window as its first piece came; it is opened once, as the engine
starts, and the sound is heard whole and after 20 ms. (On the Deck too since later that day: there it was opened by
the thread that hears PipeWire, so a second window waited for the first one's as well. A window's first sound came
224 ms after it was asked for, without its first 220; now it is whole and comes after 10. A thread of its own opens
the head, and what plays within a quarter of a second of the room's start is heard as soon as that is done.) A mono sound was heard from its window's left
edge, where the middle is its place. Two sounds that have no window were written into one queue by two
threads, and could garble each other; each has its own. And the room's pictures waited while a sound's
direction was looked up, up to 1.3 ms with four films of 7.1.4 and a head that turns, all on one core; they
wait for nothing of it now.

**Nothing is heard past its window** (2026-12-24), where a sound was heard as loud as it came, in both ears,
or as its window had been before:

- *Before its window is known*: 10 to 20 ms whenever a tab of SpatiMesh's that has no window named yet
  played as another of its windows opened, and whenever a blip came right after the last sound of its name
  had ended, muted window or not. A sound waits for its window now, 120 ms of it at the most, the newest,
  until the room has been round all its windows since its name came. What has none by then -- the
  assistant's voice with no figure, a VR application's own mix, an application that sounds before it opens a
  window -- is heard as it comes, from its beginning. That is two pictures of the room's later at the most,
  and no time is guessed. (What is left: a window that has not said whose it is, which may take it up to ten
  seconds, is not found for a sound until it has.)
  - A round counts once the room has looked at its windows, or where there is none to look at, as with no
    glasses; one that is broken off does not. What that costs: a sound of a new name that begins while the room is
    built anew, for glasses that have come or gone, is silent until the room is back, and is then at its window.
    It was in both ears meanwhile. On the Deck that is some four seconds when glasses come, and over ten where they
    do not offer their wide picture; on the phone and the Mac a moment, and seconds where they do not answer. (By
    the code, not timed: the four are what the same stages take as the Deck's room starts,
    `crates/spatiand/src/startup.rs`, and the ten how long it waits for that picture.)
  - What was kept is handed on in one go. So a sound that the phone or the Mac makes itself, and that had to
    wait, is later from then on by as much as it waited, 120 ms at the most, until its next pause; it would be
    30 ms late. Cut shorter, it would lose its own beginning.
- *After a pause*: 30 to 40 ms as loud as before the pause, where its window had been muted or turned down
  meanwhile, and so for a sound that went on to another window. It is as its window is from the first sample.
- *After its window has closed*: what still came of it. Half a second of that is not heard now; an application
  that plays on without a window is heard as it comes after it -- as loud as its window was, since 2026-12-28:
  one that was muted as it closed stays muted, and one turned down stays so, until that sound ends or gets a
  window again. (The owner's answer; it came back in both ears at its full volume.) **An application of the
  Mac's own follows the same rule** (the owner, 2026-12-28: "Mac own app stay mute after last window leave room"):
  see docs/mac.md, "Sound", for how it is kept off the Mac's speakers and when that ends.
- *In a session begun again in the same process*, as the phone's can be: its windows have the numbers of the
  last one's, which were muted still as those had been, or took a sound of this device's for a host's, 150 ms
  late. Nothing of a session is left to the next.

Where the sound of each window goes is said in one place for that, `crates/spatiand/src/heard.rs`, on all
three. On the Deck, whose sinks run on through a pause and settle in it, it is the players of a host's sound
that ask there, with every piece instead of twice a second, and one whose window has closed ends instead of
being moved to the default output. **Nobody has listened to any of this yet**: the phone and the Mac have not
had it.

## Resizing a window resizes the application — 2026-09-20

Dragging a remote window's frame only stretched the picture: the session sent
`ClientMessage::Configure`, which the host did not act on. It does now — an xdg toplevel is
configured, an X11 window gets a configure — so the application lays itself out for its new
shape, exactly as a local one does.

Two things had to follow it. The host already builds a new encoder when a window's size changes,
but only told the session about the new picture size when the window was *new*, so a session
would have kept a decoder and a quad sized to a stream that no longer existed; the size is now
announced whenever the encoder is rebuilt. And the session holds resizes back to one every
150 ms, always sending the last: a drag configures the window on every frame, and each size
would otherwise cost the host a new encoder and a keyframe.

Checked against a second host in a sandbox (its own `XDG_RUNTIME_DIR`, config and port, so the
running one was undisturbed): asking for 900x620 mid-session resized the terminal and the host
announced `Stream … 900x620`.

## The sound of an application that picks its own device — 2026-09-20

Firestorm had no sound at all, and the reason was in its own log:

```text
LLAudioEngine_FMODSTUDIO::init(): r_name="Ryzen HD Audio Controller Line Output"
```

FMOD enumerates the sound devices itself and opens one by name. `PULSE_SINK` — which is how
every application here is told where to play — only reaches a program that asks for "the
default output" and lets the system decide; it is invisible to one that has already chosen.
Both its own sink and Chrome's were in the list FMOD printed, and it took neither.

Nothing in an environment can reach that. The graph can: PipeWire will move a stream that is
already playing, which is what a volume-control panel does, and the session manager honours
it. So the host now watches the graph, finds the streams belonging
to processes it started, and moves any that ended up somewhere else. Only
its own applications' streams, so nothing the person at that machine is listening to is
touched, and three attempts per stream, so a disagreement with the session manager is one
warning rather than a fight.

**The value must be the sink's `object.serial`.** A node *name* is accepted by `pw-metadata`,
printed back as though it had been set, and quietly ignored by WirePlumber 0.5 — the stream
stays exactly where it was.

The same graph answers "is anything here recording?", which is what asks for the microphone.

**It is told of the graph, and does not go and look** (2026-12-24). It read all of it once a second at
first, by starting `pw-dump`, and moved a stream by starting `pw-metadata`. Now the host is a client of
PipeWire's itself, `crates/spatiand-pipewire`, the same as the room's sound engine is: a stream is seen as
it is made, and whatever changes is told then. Measured with `tools/remote-sound-e2e.py <programs> graph`,
a host alone with a PipeWire and a WirePlumber of its own (1.6.2 and 0.5.13):

| | before | since |
|---|---|---|
| an application begins to record: the session is asked after (of twenty) | 27, 505 and 1006 ms: the least, the middle and the most | 10, 14 and 16 ms |
| programs and threads started in 30 s while nothing changes | 30 | none |
| the same with no PipeWire there | 29 | none |
| PipeWire started again: the microphone and an application's sink are back after | 330 ms | 22 and 36 ms |
| and a recording that begins then is asked for after | 1001 ms | 13 ms |

(From when the recording program was started, whose own start is most of those ten milliseconds.)

Two things follow from hearing of a stream so early. It is there before it is joined to anything, and most
ask for the right device themselves, so one that is joined to nothing is given a second to come there; one
that is joined to another device is moved at once. And one that has been moved is given a second before it
is asked for again: that is the only clock here, and it runs only while a stream is not where it belongs.

While there is no PipeWire the folder its socket is made in is watched. Its library is loaded by name when
the host starts, so a host starts where there is none, and `spatiand-host --check` says that it is missing.

## The buddy's microphone — 2026-09-20

A viewer with voice in it needs a microphone, and the only useful one is on the headset. It
goes up on a stream of its own with the same header sound coming down carries, mono at 48 kHz,
and becomes a **source in the host's graph**: a stream of the host's own that declares itself
`Audio/Source`, the mirror of an application's sink. (Until 2026-12-24 it was a `pw-cat --playback`, of
which much of what follows tells: see "The host is the source itself".) Applications find it as
`PULSE_SOURCE`, and one that picks its own input device is moved to it the same way its sound
is.

**The device exists from the moment the host starts, and is quiet until the buddy speaks.**
It did not at first, and that was the whole bug: the source was built when the session began
sending, and nothing sends until something records, and nothing records from a device it
cannot see. Firestorm's own log has the miss in it, a second wide:

```text
15:48:28  LLWebRTCVoiceClient::addCaptureDevice : 'Ryzen HD Audio Controller Stereo Microphone'
15:48:28  LLWebRTCVoiceClient::addCaptureDevice : 'Ryzen HD Audio Controller Digital Microphone'
15:48:29  microphone: an application here is listening; asking the session for the buddy's
15:48:29  microphone: microphone at 48000 Hz x 1
```

Chrome showed the same thing from the other side: every *output* was in its list, including
all four of the host's own window sinks, and there was no extra input at all — because sinks
are made when an application starts and lasted, and the source was made on demand and did not.
So the source is opened at startup and fed silence when there is nothing else to feed it. This
is the rule the virtual gamepad already follows, for the same reason: **a program reads the
list of devices once.**

**It is there whenever PipeWire is** (2026-12-24): it is a stream of the host's own connection, and that is made as soon
as there is a PipeWire, whether that is started after the host or started again, with its socket held by systemd
or not (42 and 44 ms after it, measured). Until then it was a `pw-cat` that had to be started for each of
these, and tried once more for each reason there was to think that it might work now. Whoever takes one of these
streams out of the graph, as with `pw-cli destroy`, sees it back a millisecond later, or with the next that happens
there where that is done again within a second. And what is only said of a stream does not end it: a sound that
begins while there is no output at all, of which the session manager says "no target node available", is heard 28 ms
after there is one. (On the day this came in it was not heard until PipeWire was started again.)

**A device in the graph is not an open microphone in somebody's room.** The two questions stay
separate. The source here is always present; the headset is only asked to *capture* while an
application is actually recording, which is still what the graph watcher decides, and
`remote_microphone = false` in the preferences means it never is at all. While none does it is asked
for nothing, and nothing goes over the link.

Nothing is left behind in the desktop's sound menu, neither this nor an application's sink: the
microphone goes with the host's connection, and the kernel ends the sinks' programs when the host goes,
however it goes (2026-12-23, `goes_with_the_host`). That the pipe between them closes was taken to do it
and does not, since nothing is written while nothing plays: a host that was killed left its sinks. (Under
systemd the service's stop ends whatever the host leaves.)

**An application still has to choose it.** Firestorm reads its capture list at startup and
when its voice preferences open, so it wants a fresh launch and then *Preferences → Sound &
Media → Voice → Input device*. Left on the default it is caught anyway: a capture stream
belonging to an application the host started is moved to this source within a second by the
same watcher that moves sound.

**And the headset has to be recording something.** The device appearing on the host was only
half of it: the Deck was sending a perfectly good stream of digital silence. Every microphone
on this machine is listed twice — once as the ALSA device and once as a loopback copy of it
under `Filters:` — and **only the copy delivers frames**. Recording from the ALSA node gives a
header and not one sample, from either microphone, every time. The sound server's own default
pointed at a copy until Spatiand's picker overwrote it, because the picker lists the ALSA
nodes: they are the ones with a readable name. So choosing "Glasses Microphone" silently
turned off every microphone on the Deck, for anything, not just for this. `system::recordable`
is the fix and carries the measurement; the picker still shows the readable name and now sets
the default to the node behind it.

The lesson is the one worth keeping: **a device that a sound server lists is not necessarily a
device that yields sound.** Nothing in the graph said so — neither node was muted, both sat in
the same state, the stream opened, the header arrived and the host built its source. The only
symptom was silence. So `remote::microphone` now says in the log when what it is capturing is
all zeroes, rather than leaving that to be found by measuring the graph from another machine.

**Late sound is worse than missing sound.** The first working version arrived about half a
second behind the speaker — far enough that the gauge in Firestorm moved visibly after the
word. It was tempting to look for it in the audio graph, and it was not there: measured on
both machines with `pw-top`, every node in the path runs at a quantum of 512 samples or less,
about ten milliseconds. The delay was in the queues in front of the graph.

A pipe feeding a reader that consumes in real time **never catches up**. One burst — the link
delivering a lump it was holding, a scheduling hiccup, a retransmission — and every word after
it is late by that much for the rest of the session, because the far end takes one second of
sound per second and not a byte more. Nothing drains it. The old arrangement made this as easy
as possible: a queue thirty-two deep on the host, sixteen on the Deck, and a `blocking_send`
that would rather wait than lose anything.

So both ends now throw sound away instead of falling behind. The host looks at how much of what
it has written the source has not taken yet and stops writing past sixty milliseconds of it; the
Deck keeps four chunks, forty milliseconds, and drops the overflow rather than waiting on it. A
gap in a sentence is easy to talk over. A voice half a second behind a face is not.

**The host looks into the pipe, and does not reckon by the clock** (2026-12-23), as it did at
first: a source that nobody records from takes nothing at all, and by the clock it was playing.
The pipe filled with silence, 64 kB of it in seven seconds, or with the last half second of what
was said as a recording ended; whoever recorded next heard that first, and the buddy behind it.
Measured with a PipeWire of its own, spoken 0.2 and 0.4 s after the recording began: 490 and
340 ms late, and 20 to 35 ms since. The silence goes only into a pipe that is empty.

**And the voice is kept a little ahead of the source** (2026-12-23), because a source that runs dry
does not only pause. `pw-cat` takes a quantum with every cycle of the graph, about ten milliseconds,
and where the pipe has less it waits for the rest in the middle of the cycle. The cycle is missed, and
what it had waited for is lost and not only late, so a voice written as it arrives never came to be
ahead of the source, however long it went on. Now ten milliseconds of silence go in front of a piece
that finds nothing left there. Each time the source has run dry the voice is that much further ahead,
and no more lies before it than this device and this link need.

Measured in the whole path, as `tools/remote-sound-e2e.py` does it since: a room and a host with a
PipeWire each, a tone in the device's microphone, three applications of the host's that record it in
turn (two take it as it comes, one 10 ms at a time), thirteen seconds each, without the first. The
wireless link delays every datagram by 4.5 ms on average, exponentially: what the round trips over Wi-Fi
above differ by, p50 to p90, all put on the way up. The third also holds everything for 250 ms every
three seconds. Before and since, with the Deck's own loss below cured as well:

| | gaps before | missing | later than on the device | gaps since | missing | later |
|---|---|---|---|---|---|---|
| cable | 302 to 310 | 17 to 30 % | 56 ms | none | none | 77 ms |
| wireless | 201 to 217 | 14 to 23 % | 61 ms | 1 or 2 | 9 to 20 ms | 95 ms |
| and stalls | 120 to 126 | 17 to 20 % | 72 ms | 6 | the stalls | 102 ms |

So it costs 21 ms of delay on a cable and 34 on the wireless one. It does not grow: over 75 seconds it
stood at 80 ms on the cable, at 109 on the wireless one from the tenth second on, and between 79 and 114
with the stalls, since what a stall leaves before the source is within the sixty milliseconds, as it
was.

**It begins that far ahead** (2026-12-23). To get there by itself took the voice up to four gaps of ten
milliseconds on a cable and six on the wireless link, all in the first second of a recording, into which
the first word of a dictation falls. Now there are forty milliseconds of silence before it as the session
starts to send, which is about where it came to be on a cable. Eighteen recordings for each link, six in
each of three applications (one asks for nothing, one for 10 ms at a time, one for 1024 samples), on
average:

| | missing of the first second, before | later than on the device | missing since | later |
|---|---|---|---|---|
| cable | 32 ms | 78 ms | 7 ms, up to two gaps | 77 ms |
| wireless | 41 ms | 92 ms | 16 ms, up to three | 92 ms |

With fifty the cable's last gap goes as well, but the voice comes 5 ms later on either link, and 14 for
the application that takes ten milliseconds at a time.

What is still missing of a first word is the time until the voice is there at all, 0.1 to 1.1 s after the
application began to record: the host read the graph once a second to see whether anybody records, and
asked for the microphone only then. (Since 2026-12-24 it is asked for after some 15 ms: see "The sound of an
application that picks its own device".)

**And not with the end of the last recording** (2026-12-23). As one was over, 70 to 80 ms of the voice were
left in the pipe, which nobody took until the next application recorded: 61 to 87 ms of what had been said
into the last one were the first thing it heard. They are taken back now, once nothing has come for 200 ms
and nobody has taken them. 2 to 10 ms are left, which `pw-cat` has read by then; a PipeWire client of the
host's own could drop those too.

`pw-cat` reads through C's own buffer, which took up to 43 ms of a voice out of the pipe, so that it
looked dry when it was not and was given more silence than it needs. So the pipe keeps each write
apart (`O_DIRECT`), ten milliseconds, and a read gets one of them. **That is a way round `pw-cat`**; a
PipeWire client of the host's own would need no pipe. It holds as long as nobody reads less than that at
once, since the rest of it would be gone, and C's buffer never does, however short the graph's cycle is.
With cycles of 64 and 128 samples, on a cable, between nothing and five gaps were left in fourteen
seconds, 30 ms at most, with PipeWire 0.3.52, 1.0.5 and 1.6.2, at 58 to 76 ms. And it takes sixteen
places in the pipe, of which somebody with a thousand pipes open is given two. The voice was then 210 ms
late for good after one stall; with so few the pipe is left as it was, and the voice is whole at 91 to
98 ms on a cable, and at 96 to 110 with the stalls.

**The host is the source itself** (2026-12-24), a stream of its own connection to PipeWire, so there is neither
a pipe nor a program that reads ahead. What is before the source is all in the host and is counted exactly; it
is left out by the rule that every sound over the link has (`spatiand_audio::cushion`), 40 ms ahead and 100 at
the most, and what is left of a recording goes with it. Three applications for each link, in one run before and six
since:

| | there after, before | missing of the first second | after that, in 20 s | later than on the device | there after, since | first second | after that | later |
|---|---|---|---|---|---|---|---|---|
| cable | 1.0 to 1.1 s | 0, 0 and 10 ms | 0, 10 and 10 ms | 75 to 89 ms | 0.1 to 0.2 s | none, but twice, 16 and 22 ms | none, but once 16 ms | 59 to 88 ms |
| wireless | 0.2 to 1.1 s | 18, 0 and 20 ms | 9, 9 and 20 ms | 92 to 107 ms | 0.1 s | 0 to 21 ms | 1 to 35 ms | 67 to 108 ms |
| and stalls | 0.2 to 1.0 s | 18, 225 and 18 ms | 1.2 to 1.4 s | 91 to 121 ms | 0.1 to 0.3 s | 0 to 28 ms, or a stall | 1.2 to 1.5 s | 65 to 135 ms |

Of the recording before, 1 to 10 ms used to be heard first, and now nothing. The voice is there after 0.1 s because
the host hears at once that somebody records.

The 40 ms were for the device: what a `pw-record` gave it 21 ms at a time went out in pieces of 20, so what lay before
the source swung by 41 ms, and by a cycle of the graph. Begun at the wrong moment it ran dry once in the first
second, which was so in one of nine recordings on a cable; with 30 it was so in two of three.

**The Deck's is recorded by the room itself** (2026-12-24), over its one connection to PipeWire: the same
`spatiand_audio::server::Capture` as on the phone and the Mac, handed over ten milliseconds at a time as it is
recorded, for a host as for the room's own listening. A `pw-record` wrote through C's own buffer, 4096 bytes at a
time whatever latency it was asked for: 43 ms of a voice in 16 bits, of which six per cent was dropped, and 21 in
the 32 bits it was asked for from the 23rd on. By `tools/remote-sound-e2e.py`, a run each, one recording for each
latency that an application asks for (its own, 10 ms, 1024 frames):

| | later than on the device, before | since | of the first second is missing, before | since |
|---|---|---|---|---|
| cable | 73, 65 and 68 ms | 61, 52 and 54 ms | 0, 2 and 0 ms | nothing |
| wireless | 102, 89 and 80 to 92 ms | 60 to 75, 54 to 62 and 71 to 84 ms | 27, 25 and 10 ms | 0, 7 and 0 ms |

The 40 ms are as they were, since a host does not know how old the device's program is.

**It is Opus now, not samples.** Mono at 48 kHz raw is 768 kbit/s spent on one person talking,
on the uplink, which is the direction with the least to spare; the same voice in Opus is about
24. Nothing was installed for it: the ffmpeg both ends already link carries Opus through
`libopus` — the Deck's `libavcodec` links `libopus.so.0` and so does this machine's — and the
two ends never had to agree on a library, only on a codec, which is the arrangement HEVC
already uses. The Deck built against ffmpeg 7.1 then and the host against 8, and neither cared.

Twenty milliseconds a frame, `application=voip`, and `packet_loss=5` so the encoder protects
itself rather than relying on a retransmission that would arrive after the moment for it had
passed. The delay a codec adds is one frame; that is nothing beside what a queue adds when a
link cannot keep up with raw. A machine whose ffmpeg cannot encode Opus says so in its log and
sends samples, and the header carries which it is, so neither end has to assume.

An application's sound going the other way stays raw. That is the downlink, which has room,
and a codec on it would cost delay on every window that makes a noise.

One thing this does not do yet: there is no indicator in the view saying the microphone is
live — the log says so at both ends, and nothing else does.

**A Mac as the host (2026-12-06, built; its driver not yet installed, so not yet heard).** The same stream, the same
`HostMessage::Microphone` asked only while an application there records, the same refusal to
let sound wait and become delay. What differs is the device: macOS lets no program be one, so the
source is a sound input device made by a driver the Mac app carries, which has to be put in
`/Library/Audio/Plug-Ins/HAL` with the Mac's password once, and Opus is decoded by the Mac's own
decoder. And where this host moves an application's capture stream to its source, the Mac makes
the device its default input for as long as a session is attached. See docs/mac.md, "A Mac host
beside a Linux host".

**Meanwhile the room's assistant has none of it (2026-12-23).** From the moment the host asks
until it withdraws or the link goes, the room's assistant is given none of the microphone and is
told the host is using it, by the host's name, as when an application on the device records: what
is said to Claude on the Mac, or in a viewer's voice chat, is not heard by SpatiPal, nor its name
said there taken for it. The owner: "So they are not conflicting". See docs/ai-integrations.md,
"Not listening while somebody else uses the microphone".

## One sink per application, not per window

Two YouTube videos in two Chrome windows are one sink and so one place in the room: Chrome
mixes them itself and the host sees a single stream. Which window that sink is aimed from is
decided by `audio::Source::rank`, and since 2026-09-20 by the window's **own pixels** rather
than by how big it looks — pulling a window smaller or pushing it away is something the buddy
does to see it better, and it must not hand the sound to a caption bubble standing next to it.
The log says which window each sink is aimed from whenever the answer changes.

## A controller for an application on another machine — 2026-09-20

Firestorm saw no joystick, because there was none: the buddy's controller is on the Deck and
nothing on the host could see it. The host now creates a gamepad of its own — a uinput device
wearing Steam's virtual gamepad identity, the same device `spatiand-pad` makes for local games
— and the session sends it the very report its local pad is given. So a remote application is
played exactly as a local one is: its own controller layout, the thumbsticks, and the head on
the four spare axes.

`virtual_pad` moved out of `spatiand-input` into a crate of its own for this. Both ends need
it and they have nothing else in common; the host is not going to depend on a crate full of
hidraw helpers for headsets.

**Eight axes, and the D-pad as buttons.** Second Life's joystick library, `libndofdev`, copies
SDL's axes into a fixed `axes[8]` and does not check the bound. A full pad has ten axes and a
hat — twelve values — so four of them are written past the end of that array, over the buttons
that follow it; the button loop then overwrites them, which is why nothing looked wrong and the
D-pad was simply invisible. The host's pad publishes exactly eight, which is also exactly the
order such a viewer expects to bind:

| axis | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 |
|---|---|---|---|---|---|---|---|---|
| | left X | left Y | left trigger | right X | right Y | right trigger | rudder | wheel |

Rudder and wheel are `Report::extra[0]` and `[1]`, which is where an absolute head yaw and
pitch go — the two axes Firestorm's flycam layout wants. The other two spares have nowhere to
be on this shape and are not sent. The D-pad becomes four ordinary buttons after the eleven a
gamepad has, which makes it usable in a viewer for the first time.

**It is called "Spatiand Gamepad."** The name is what an application shows in its joystick
list, so it should say what the thing is. It keeps Steam's virtual-gamepad *identity* — the
vendor and product numbers, not the name — because those are what decide whether a runtime
hands the device to the application or keeps it for itself.

Three more things that had to be right:

- **The pad is created when the host starts**, not when the first report arrives. A program
  reads the list of joysticks once — Firestorm's `libndofdev` among them — and a device that
  appears afterwards is invisible to it.
- **The report goes only to the host whose window is in front**, and a host that loses focus is
  told the pad is at rest. A stick left pushed over walks an avatar into a wall.
- **Rumble is collected every turn of the loop**, which the pad's own descriptor wakes, whether or
  not a session is attached: the kernel blocks a game's force-feedback upload until it is answered, so a host that ignored
  them would hang the first game that rumbled. What comes back goes to the session, which owns
  the only motors here.

Launched applications get `SDL_GAMECONTROLLER_ALLOW_STEAM_VIRTUAL_GAMEPAD=1` — without it SDL
skips that identity — and `..._IGNORE_DEVICES_EXCEPT`, so an application here can never find a
controller plugged into the host and play with the wrong one.

**A Mac as the host (2026-12-06)** makes the same pad as a HID device
(IOHIDUserDevice): the same name, eight axes in the same order, the D-pad as four buttons, made
when the Mac begins to be a host. macOS lets a program make one only as root or with an
entitlement Apple grants, so on the owner's Mac it is refused (seen on littleotter) until he
chooses one of those; and it has no motors, so a Mac never says `Rumble`. See docs/mac.md, "A Mac host
beside a Linux host".

**[verified]** the device appears on the host as `Spatiand Gamepad`, `/dev/input/js1`, and
`/proc/bus/input/devices` says it publishes X, Y, Z, RX, RY, RZ, RUDDER, WHEEL and no hat —
eight axes, in that order. What Firestorm then does with it is Firestorm's: it wants its
joystick switched on in its own preferences, and `Pads::apply` logs the first report that is
not at rest, which is the line that tells the two cases apart.

## A key that would not come up — 2026-09-20

A single click in Firestorm became a drag that never ended, and a single keystroke repeated
without stopping. Both were the same bug, and it was in the protocol rather than in either
end's input handling.

Everything the session said went out on **a stream of its own**: `connection.open_uni()`, one
message, finish. QUIC delivers each of those reliably — and, between streams, in whatever
order it likes. A key's press and its release are two messages. Under load, with video
datagrams filling the link, the release could arrive first; the host then applied the press
last and the key stayed down for ever. XWayland repeats a key it has not been told about, so
"down for ever" reads as "typing for ever". A mouse button that never came up is a drag.

The module's own comment said "reliable and ordered, because a key that arrives twice or out
of turn is worse than one that is late". It was reliable. It was never ordered.

Now there is **one stream, and everything the session says goes down it in order**, marked by
`CONTROL_MAGIC` and length-prefixed, written by one task from one queue — the mirror of the
control stream the host has always had coming the other way. `say` no longer waits for the
network, which also takes the write off the frame loop.

Since 2027-01-01 that task is one for every device, `spatiand_stream::link::talk`: a Mac that shows a
host's windows on its desktop still had a stream for each message, and a paste of more than 64 KiB from
it was never read. **And what is pasted has a stream beside it**, which goes only as the other leaves room.
On the one stream a picture went before the release of the V that had pasted it, seconds of it on a slow
link: an X11 program repeated the V meanwhile and asked for the picture again each time. A piece says which
question it answers (`Clipboard::Piece`), so it needs no place among the keys; a whole answer
(`Clipboard::Data`, to a host from before the pieces) does not, and keeps it. Hosts read every stream they
are sent, so one from before this is helped as well. A Mac asks for what it pastes in pieces now too.

Two belts to go with the braces, because an input path that can leave something held down
should not depend on a single mechanism:

- The session lets go of every key and button it is holding when focus leaves the window.
  Wayland says no further key events arrive after a leave, so the release would never come.
- The host lets go of everything when a session disconnects, rather than leaving an
  application holding a button because someone walked out of range mid-click.
- Since 2027-01-01 no key is down on a host once the session has moved its keyboard, but those that it
  says again with that (a Shift held still), and a mouse button goes with the window it went down in. A
  Mac used as the device lost the release of Command at every Command-Tab out of a host's window, which
  left Control down on the host (it lets go of it itself as well now); and a button down in a window that closed kept the pointer there, so that
  the next window heard neither of it nor of the first click. The Mac's host does the same (docs/mac.md).

**[verified]** against a sandboxed host with `probe-session`: hello, catalogue, launch and a
mid-session resize all arrive over the one stream, and the host logs
`window 1 resized: 1280x800 -> 900x620`.

## Reading the link: what the cadence line says — 2026-09-21

Every two seconds the session writes one line per host to
`~/.local/share/spatiand-session.log`. It used to describe only the pictures. It now describes
the link as well, because a window that stops updating looks identical whether the network gave
up or the far end simply had nothing to send, and telling those two apart by hand cost an
evening:

```text
remote <host>: 100 shown in 2.0s, 2.3 ms decoding, 1 overtaken, 0 lost whole,
  10 skipped for a keyframe, rtt 11.1 ms, 12.4 Mbit/s down 0.03 up,
  0/9021 packets lost, 0 congestion, buffers held [3:1 2:2], 0 waiting to decode
```

`rtt`, throughput, packets lost and congestion events come from QUIC itself and are per
interval, not since the session began. **A stall with the round trip and loss unchanged is not
a network fault** — it is the host, or the application, having nothing to send.

### What seventy-six minutes of Firestorm actually measured

The first long session read with this in mind, and it is worth writing down because almost
none of it was where it was expected to be.

- **No disconnects at all.** Not one in seventy-six minutes, where the day before there had
  been eighteen. Fifteen seconds of tolerance was the whole of that fix.
- **The link is very good.** 159,349 frames shown, **12 lost whole**. Round trip `p50` 11.2 ms,
  `p90` 18.5 ms.
- **But it is not always good.** `p99` was 671 ms and the worst 2204 ms — 2.1% of samples over
  100 ms. Twelve of the thirty stalls line up with exactly those spikes. That is real, it is
  ours, and it is the thing still to fix: at a ceiling of 25 Mbit/s the link is being driven
  into a queue somewhere and the round trip goes with it.
- **The other eighteen stalls were not the link at all, and not this program either.** Every
  one sampled lines up with Firestorm's own trouble reaching Second Life — `Timeout was
  reached` from its HTTP layer, region crossings, teleports. Sixteen such timeouts during one
  cluster of them. Its own statistics for the session: 238 ms ping to the simulator and 5,262
  dropped packets. The viewer stops drawing, so there is nothing to encode, so the window
  freezes and the sound stops with it, and every number on our side stays perfect.

The lesson worth keeping is the third one. **A remote window freezing is not evidence about
the remote link.** Three separate networks are in play — the headset to the host, the host to
the internet, and the application to whatever it talks to — and only the first is ours.

## The clipboard, across every machine — 2026-09-23

Copy in Firestorm on a host, paste into Chrome on the headset. Copy on the headset, paste into
a terminal on the host. With two hosts attached, copy on one and paste on the other. **The
session holds the clipboard for everything it can see**, which is what makes two or three
machines feel like one.

The messages have been in `spatiand_stream::control::Clipboard` since the protocol was written
and nothing sent or answered them, which is why copying did nothing at all. Both ends now do:
`spatiand-host`'s `clipboard` module and the session's `crate::clipboard`.

### What travels, and when

A copy announces **what forms the selection could be turned into**, not the data:

```text
host -> session   Offer { mime_types: ["text/plain;charset=utf-8", "image/png"],
                          text: Some("…"), bytes: 42 }
session -> host   Want { mime_type: "image/png" }      (somebody pasted)
host -> session   Data { mime_type, bytes }
```

Text at or under `CLIPBOARD_EAGER_BYTES` (256 KB) is carried with the announcement, so the
common paste is instant. Everything else waits to be asked for, because a copied screenshot
would otherwise cost as much as a second of video on every copy, for a paste that usually never
comes. Nothing over `clipboard::LARGEST` (32 MB) is transferred at all.

What was asked for comes **in pieces of 64 KiB** since 2027-01-01, and is handed on as it comes, to whoever
says in the `Want` that it reads them (`pieces`; then `Piece` is the answer). A picture of 15 MB takes a good
link a second or two, and Qt gives a paste up by Wayland that says nothing for one second: nothing was pasted.
An end from before asks, and is answered, with one `Data`.

**A password is announced without its text** -- 2026-12-28. A password manager marks what it copies
(`x-kde-passwordManagerHint` here, `org.nspasteboard.ConcealedType` on the Mac, `EXTRA_IS_SENSITIVE`
on the phone), and until then such a copy went with its text to every linked host at the moment of
the copy. The owner, asked whether not to announce it or to announce it without its text: **"announce
such copy"**. So:

- its forms are announced, the hint among them (a host's own clipboard history leaves it out by
  that), with no text and a size of 0. The room does not read it for that;
- something that pastes it on a host asks for it then, as for a picture, and is given it if the
  application that copied it still has it;
- one a host sends with its text is pasted here at once and announced to the other hosts without it;
- a copy so marked on the phone or the Mac is offered in the same way, unread until something pastes
  it. It was kept from the room before (d701ba7);
- the clipboard of the room's own phone asks for a password copied elsewhere as soon as it is
  announced, and has it marked secret: Android's cannot wait for a paste. A Mac, the room's own as well
  as one that is the *host*, has it as a promise, which asks when something there pastes and gives
  nothing after 5 s; a newer copy, there or elsewhere, takes the promise's place. (The room's own Mac
  asked at once too, until the owner was asked the same day: "I follow your suggestion".) macOS keeps
  what a paste was given on the pasteboard until the next copy, so it is asked for once.

Tests: `clipboard.rs` in the room and in `spatiand-stream`, `local_board.rs`, and `state.rs` with an
application that copies. The Mac's Swift and the phone's Java were not run on a device. The host's half
-- not to send the text of one copied there -- is `spatiand-host`'s own, not done with this.

### The three things that shaped the code

**A clipboard is a promise.** Copying puts nothing anywhere; the application hands over bytes
only when somebody pastes. So both ends keep *who owns it* and go back to that owner on a
paste.

**Reading one blocks.** The data comes down a pipe from an application that may be slow or
wedged, and a pipe holds 64 KB, so writing a picture into one waits for the reader. Every read
and every write is on its own thread. A compositor that waited on either would stop drawing.

**Xwayland bridges nothing by itself.** `XwmHandler::allow_selection_access` defaults to
`false`, which is exactly why pasting into an X11 window did nothing before. Both compositors
now implement it, along with `new_selection` and `send_selection`, so Firestorm and anything
under Proton take part.

### Details that are not obvious

- **The handler runs before the selection is stored.** `new_selection` is called and *then*
  the compositor records the new source, so reading the seat on the spot hands back the
  previous clipboard. Announcing waits one turn of the event loop.
- **An announcement must not circulate.** The session tells every host, including the one it
  heard from, and a host applying its own announcement back would replace the owning
  application's selection with a copy of itself that cannot serve anything large. Both ends
  remember what they last announced and recognise it coming back -- but only until the
  clipboard moves on. Remembered for longer, it dropped a real second copy of the same thing
  (an address copied twice with something else between) and every image after the first.
- **Chrome's bookkeeping stays home.** Every Chrome copy carries a frame token and the page's
  address. Carried across, the other machine's Chrome asked for both on every paste and waited
  a round trip for each. `is_private` leaves them out; text, HTML and Chrome's custom data go.
- **A paste that is never answered ends empty after five seconds.** A pipe left open is a
  window that has hung, which is worse than a paste that produced nothing.
- **The primary selection — middle-click paste — is deliberately not carried.** It changes with
  every drag over text, and would be a stream of announcements nobody asked for.

### Known limits

- **Files are paths, not contents.** Copying a file in a file manager offers `text/uri-list`,
  and the path it names does not exist on the other machine. Dragging files between machines
  is a separate job.
- **A copy is only announced while the application still owns it.** Quitting the application
  that copied leaves the announcement without a source, so a later paste of a large form
  arrives empty.
- **Copying requires keyboard focus**, which is a Wayland rule rather than a choice here.

### Tested end to end — 2026-09-24

`tools/clipboard-matrix.py` copies in every application and pastes in every other, through
both real compositors, and reads each paste back without touching the clipboard (a saved file,
a terminal that writes what it is given, a page title). Seven applications: KWrite, Konsole
and Chrome on the Deck; Chrome and qterminal on the host; and Chrome under X11 on each machine,
standing in for SpatiWorld/Firestorm's path through the X11 bridge. 42 pastes, three runs in
a row, none lost.

It needs a session with its control socket, and a headset is not one of the requirements:

```
SPATIAND_BACKEND=headless ./target/release/spatiand     # on the Deck, in desktop mode
python3 tools/clipboard-matrix.py --deck USER@DECK --host USER@HOST [--only a,b] [--keep] [--trace]
```

What it found, apart from the clipboard itself:

- **No Wayland window was ever told it was the active one**, on either compositor — only X11
  windows were. Qt waits for that before it honours a window's shortcuts, so a terminal took
  typing and ignored Ctrl+Shift+C and Ctrl+Shift+V. `sync_activation` in the session, the same
  in the host's `focus_changed`.
- **The host moved its keyboard focus on the first key**, so that key was the moment of the
  switch and a first Ctrl+Shift+V after turning to a host terminal did nothing. The session
  now says `ClientMessage::Focus` as its keyboard moves, in the same ordered queue as the keys.
- **The host stamped input with its arrival time**, writing the link's jitter into every
  interval: two clicks made 80 ms apart could arrive 500 ms apart and stop being a double
  click. Input now travels as `InputAt` with the session's own time, and `EventClock` keeps
  the intervals. Protocol version 3.
- **A closed remote window's buffers were never destroyed**, and each held its picture's
  dmabufs for the life of the connection: a long session would run out of descriptors and
  lose the link to the host ("Too many open files").

## An OpenXR game on a host — 2026-10-04

A VR game on the host no longer needs a viewer written for Spatiand. The OpenXR runtime
(`crates/spatiand-openxr`, see [openxr.md](openxr.md)) runs beside the game and is a client of the host's
compositor, which now serves `spatiand_xr_v1` itself (`crates/spatiand-host/src/xr.rs`): the game's window
is declared a side-by-side `projection` layer, the pose channel it reads is the ring the headset's
viewports are already written into, and the stream carries the window like any other. The headset
shows a `projection` window as the room. (Since 2026-12-31 what is said there is the surface's alone, and ends
with it. It was said of every window of the application's, the flat one beside the game's picture included.)

`render_size` is a new event on the pose channel (interface version 2): the host says what size one
eye should be drawn at, from the viewport the headset last sent, because a game that picks its own
size is resampled twice for nothing. (Since 2026-12-23 a room that drives the glasses says its own
eye's size with the channel too.)

**[verified]** against a second host in a sandbox (own `XDG_RUNTIME_DIR`, config and port, so the
service was undisturbed), with the Deck as the headset: a Vulkan test client, then an OpenGL one, each
launched from the host's control socket, mapped a real pose channel, drew a different colour in each
eye, and the Deck showed them as the room — left eye one colour, right the other. The Mac client
(`mac/`) was checked the same way with `--selftest-room`, and now sends its head and eyes as
viewports and draws a `projection` window as the room. The Beam Pro shares the Deck's remote code
and was built, not worn.

**The picture is turned by how far the head has moved.** The pose slot the game reads carries which
viewport the headset sent (`Slot.reserved`, plus one); the runtime hands it back with
`set_frame_pose`; the host stamps it into the picture's `viewport` field, which the wire format always
had and nothing filled; and the session looks up the head it sent under that number and passes it to
its compositor, which shows the picture turned by the difference. **[verified]** on the Deck: every
picture shown from the test host was matched to a head (`104 shown ... (104 for a head it knew)`).
Rotation only. Whether it *feels* right at network latency has not been judged by a buddy.

**A second device takes the windows.** Connecting the Mac's self-test to the sandbox host while the
Deck was attached took the windows from the Deck ("another device took the windows; starting one of
its applications here takes them back"), and the Deck showed nothing until its session reconnected. That
is the existing rule, but it is easy to forget with two machines on one host.

## A computer asked for, and one that is locked -- 2026-11-18

The owner, 2026-11-17, from the Deck against the Mac mini: "currently, only active app shown on
deck. the more problem, first its locked and need touch id. when touch id validate, no
konfirmation, app list not expanded, have to recall the app menu"; and "i can hear there is
notification sound from mac but no visual in deck". What each was, from that night's logs on both
machines, and what changed:

| Met | Cause | Now |
|---|---|---|
| Two applications in the Mac's tab (Claude, Finder) | A Mac host's catalogue was `NSWorkspace.runningApplications` | Everything installed, the list the Mac's own launcher has (79 on littleotter), by bundle identifier; what runs from elsewhere after it |
| The launcher had to be opened again | "Use this computer" is a bubble like an application's, and the launcher closed on it as it does on a launch; the catalogue arrived two seconds later with nobody looking | A computer asked for keeps its tab open: "connecting..." above a bubble that says the same, then its applications in the bubble's place. One that does not answer says so there, and its bubble asks again at once |
| No word that a locked Mac was waited for, or had been unlocked | The host said "is locked" as a notification: nine seconds in the corner, then nothing, and nothing at all when it was unlocked; a window asked for meanwhile was dropped | `HostMessage::Held(Locked { unlock })` / `Held(No)`: the tab says "locked: unlock it with Touch ID or its password" for as long as it is; the card says so while the buddy waits for something asked of it (two minutes, then once "still locked"); "is unlocked" when it is, and what was asked for opens by itself |
| A notification heard, not seen | Two things. The Mac's room stopped the one banner reader when the glasses left it (for the Deck). And macOS mutes banners while a display is shared -- see docs/mac.md | The host reads for itself. The macOS switch is the owner's to turn on |

**The lock that night was not the Mac's.** littleotter's screen lock is off (`sysadminctl
-screenLock status`), its log has no lock between its start and the session, and the only Touch ID
it asked for that evening was SpatiKey's, at 21:38, for SpatiMesh's locked profile opened on the
Deck -- an hour before the Mac was used from the Deck (22:37), with no finger asked for then. So
the Touch ID in the report is SpatiKey's gate on the profile, not a gate on the remote; what is
built here is the flow round the one lock the remote path has (macOS's own, which shows nothing
of a locked Mac to anything). One thing seen in the Deck's log of that unlock is left for whoever
has SpatiMesh: the profile's window opened 127 degrees to the buddy's right, where the head
was turned to reach the Mac's sensor, so nothing appeared in front when the finger was taken.

**Notifications cross from every kind of host.** `HostMessage::Notice` was said only by a Mac.
The Linux host now runs the room's own notification server (the same file, by path): it answers
`org.freedesktop.Notifications` where no desktop is open and nobody else does (until 2026-12-24 it kept
the name from a desktop that came later: "The notifications' name goes with it", below), and else it is a
monitor of the bus (`BecomeMonitor`, matching `Notify` calls only) and hears what the desktop's
server is told without taking anything from it. A press on the card in the room goes back
(`ClientMessage::NoticePress`): the notification's default action where the host is the server,
the banner pressed on a Mac; one only overheard cannot be answered, which only its server can.

**The list of windows follows what hosts offer** (`remote::offered_changed`): it was made again
only when one of the room's own windows came or went, so a host that went away while it was open
stayed on it, and one just unlocked or connected to was missing from it.

**[verified]** on deepmagpie (snapshot room) against a sandboxed Linux host and against a test
copy of the Mac app on littleotter (`--serve-host`, port 47650, an identity and settings of its
own): the tab before asking, 7 and 79 applications arriving in it, the Linux host's notification
on the card both as the server and as a monitor beside a stand-in desktop server, the Mac's tab
and card while locked (`SPATIAND_HOST_TEST_LOCKED`), "is unlocked" after, and a Mac notice on the
card (`SPATIAND_HOST_TEST_NOTICE`, since macOS showed no banner to read). Not verified: a real
lock and a real finger; a real banner read with the macOS switch on; the press on a host's card;
any of it in the glasses.

**A test host must not share real settings.** A session and a host exchange Spatiand's
applications' settings, the list of the owner's devices among them, and the newest file wins. A
test room on a scratch folder connected to a test Mac host that used the Mac's real one, and its
scratch list -- newer -- went into the owner's: two made-up devices, removed again with
`spatiand-host --forget-device`. `--serve-host` with `SPATIAND_HOST_DIR` now keeps its settings
beside that identity. Give every test end `SPATIAND_APPS_CONFIG`.

## Later on 2026-11-18: what a session may do to a locked Mac, and the rest of the list

Found by reading the host and the room against what the section above promised; each is a test or
a build on littleotter, **none was run between two real machines**.

* **A locked Mac takes nothing from a session** (25e2e6b): no key, pointer, menu, launch, close,
  resize, bringing forward or notification press, and no picture or sound of its windows, until
  unlocked; each is answered `Held(Locked)` (once for a run of pointer and key messages). Before,
  only new windows were held back, and windows already shown kept being captured and sent, and a
  launch opened the application on the locked Mac. **Still open:** the clipboard sync goes on.
* **A room never lists its own machine among the computers** (1793c8d): on the Mac the room and
  the host are one identity, and the paired list had come to name the Mac, which the room dialled
  every second to be refused ("not a machine"). A host paired again at another address or under
  another name replaces its old entry (every entry with the same fingerprint).
* **Menus.** A session's menu list closes when the window it was opened from closes, a host's or
  one of the Mac's own (2c61215); a press before the next level has come is passed over for up to
  2 s, and a host passes over a choice made in a level it has since left; levels are numbered in an
  appended optional field, and an older peer still works (85c844f).
* **The catalogue** of a Mac host is sent to a session that attaches while it is being listed
  (4d98dbb). With "Show this Mac's notifications" off, no banner is read and none is said to a
  session (6f44f67); a press on a card whose banner has gone brings nothing in (8bb4a23).
* **A password copied** on the phone or the Mac was not offered to the room or its hosts (since
  2026-12-28 it is, without its text: "What travels, and when" above), and a copy the session marks with `x-kde-passwordManagerHint` is put on them marked secret (d701ba7);
  such copies are offered to hosts and the phone, as the clipboard is meant to be shared.
* **Notifications on the Deck**: one sent again with the same `replaces_id` and words after its
  card expired, was pressed or was pushed off is shown again (a91a12d); a notification of many `<`
  no longer costs the room time squared, each part being cut to its first 8 KB (0adadce).
* **The room's own answer to a client's `ask_system`** (Deck and Mac, no system asker installed)
  is written without waiting, so a client that hands over a full pipe nobody reads no longer
  freezes every window (aa1b361).
* **A `.spatiapp`** cannot reach outside its own folder, nor fill the disk before anyone has said
  yes to it: the program and icon must be plain files inside the application's folder, unpacking
  is entry by entry and stops past 100 000 entries or 8 GB (c4eda3b).

## A package anybody can install, and a host with no GPU -- 2026-12-01

The owner, 2026-12-01: "make it portable, and part of redistributable in github. and let it install
on any machine, at least without hardware encoder, it still can be synch point for config and data".
Until now the host existed only as a build on the machine it ran on, against that machine's FFmpeg.

**The package** is `spatiand-<date>-host-linux-x86_64.tar.gz`, made by `tools/make-host-release.sh`
on deepmagpie: the host and its settings window built inside the Ubuntu 22.04 root (so they ask for
glibc 2.35, where a build on deepmagpie itself asks for 2.43), against Spatiand's own FFmpeg, which
goes in `lib/`. `install.sh` (`tools/install-host.sh`) copies it to `~/.local/share/spatiand-host`,
links `~/.local/bin/spatiand-host`, and enables the user service; it asks for no password, and it
never restarts a host that is running. `tools/get-spatiand-host.sh` is the one line that fetches
the newest from GitHub, checks it against its checksum and runs that installer.
[install-host.md](install-host.md) is what the person installing reads.

**A development machine's host is that package too** (2026-12-22; the owner: "spatiand host should
use the same ffmpeg of spatiand"). Until then deepmagpie's own host was a bare `cargo build`, linked
to Ubuntu's FFmpeg 8 and copied into `~/.local/bin` by hand. `tools/install-host-here.sh` builds the
package from the tree it is run in (FFmpeg from that tree or, in a worktree, from the main checkout),
runs its `install.sh`, restarts the host only while nothing it started is running, with a window or
without (`tools/host-in-use.py` asks it, `list` and `running` on its control socket), and stops with an
error unless the host then running has loaded FFmpeg from the package's own `lib/`. Nothing is copied
over `~/.local/bin/spatiand-host` any more: it is the link to the launcher.

**A program runs the FFmpeg it was compiled for, or none** (2026-12-22). A build is pointed at
Spatiand's FFmpeg by `FFMPEG_PKG_CONFIG_PATH` (`tools/ci-deps.sh`), and on a machine with an FFmpeg
of its own for development that was not enough: other crates of the room's name the system's
library folder to the linker before it. deepmagpie's room was compiled for 9.1 and linked to
Ubuntu's 8, asked for HEVC, was given another decoder, and showed a host's windows empty.
Everything here reaches FFmpeg through `crates/spatiand-ffmpeg` now. Its build script puts the
libraries of the FFmpeg that was named where cargo has the linker look first, so nothing more is to
be set. And its `usable` is asked before a decoder or an encoder is made or a film opened: an
FFmpeg of another major version than the program was compiled for is not used, and the log says
once which two they are and which files were loaded; else it says once which FFmpeg the program
runs, as `spatiand-host --check` does. Since 2026-12-28 its build script also refuses an FFmpeg of
Spatiand's that was built with other patches than the tree's (`third_party/ffmpeg/patches`; the
build stops and says what to run): `tools/install-host-here.sh` and `tools/make-host-release.sh`
stop there until `third_party/ffmpeg/build.sh linux` has been run in the 22.04 root. The system's
own FFmpeg is asked nothing. A program started by hand still has to be told where that
FFmpeg is (`LD_LIBRARY_PATH`, its `lib/`); one that `cargo run` or `cargo test` starts is told by
cargo.

**The system's libraries stay the system's, where it has them.** libva loads the GPU's driver, and
a driver is loaded only by a libva at least as new as the one it was built for, so the package
must not bring its own in front of the system's. But a server has none of libgbm, libva, libdrm,
xkbcommon or Opus, and the loader would refuse the program outright. So the root's copies of each
are in `lib/fallback/<name>/`, and the launcher (`dist/spatiand-host.sh`) asks the loader what is
missing and adds only those folders to the search path; the host takes them out again for the
applications it starts. The same answered Fedora, which has no file named `libbz2.so.1.0`.

**A machine that cannot send pictures is still a host.** `open_renderer` wants a render node, GLES
on it, and an HEVC encoder by VA-API that really opens; without them (no GPU; an NVIDIA card on its
own driver; Fedora's Mesa, which leaves the encoder out) the host says why, starts no X server, pad
or microphone, offers an empty catalogue, and does everything else: pairing, the list of devices,
and the applications' settings kept in step (`spatiand_sync`). `spatiand-host --check` says which
kind a machine is before anything is started. Two things a bare machine lacked took the host down
before it got that far and no longer do: no keyboard layouts (xkbcommon then crashes when asked for
a keyboard: none is made) and no `XDG_RUNTIME_DIR` (the host makes `/tmp/spatiand-host-<uid>`,
this account's alone, and `--pair` finds the running host there).

**A reset of the GPU is lived through** (since 2026-12-31, `gpu.rs`): the system resets a GPU that
hangs, whoever's work it hung on, and Mesa ends a program that draws after one unless its context asked
to be told. The host's asks, and after each picture the host does; then it has another renderer and
other encoders, and the windows' pictures begin anew. An application that draws with the GPU and asks no
such thing is ended by the same reset. A reset in the millisecond or two between a picture's drawing and
its encoding still ends the host: an encoder cannot ask, and would have to be in a process of its own.

**[verified]** on deepmagpie, with the package built from this tree against FFmpeg 9.1:

- In bare containers of Ubuntu 22.04 and 24.04, Debian 13, Fedora 43 and Arch, as a made-up user:
  installed, `--check` said settings only, the host ran until stopped, the uninstaller left
  nothing but the settings.
- The same with an ordinary desktop's GPU libraries and deepmagpie's GPU handed in: Ubuntu 24.04,
  Debian 13 and Arch opened the encoder through their own libva and took nothing from
  `lib/fallback`; Fedora 43 had no encoder and ran as a settings-only host.
- A host with no GPU, sealed off, paired by `--pair` and a typed code with a made-up device, sent
  it an empty catalogue, and the two folders of settings ended the same, a file having gone each way.
- With the GPU, sealed off, the settings window was started by `--run`, encoded and looked at.
- The installer against a user systemd of its own (in a sandbox): started and enabled it; run
  again over the running host, left the same process running and said how to restart; uninstalled.
- `get-spatiand-host.sh` against a stand-in for GitHub's answer: installed; with a wrong checksum,
  refused.

Not tried: from a headset; a real NVIDIA machine; ARM (there is no package for it); the service on
a system without systemd beyond being told how to start it. Not in it: a software encoder (Spatiand's
FFmpeg is LGPL and has none for H.264 or HEVC), and NVIDIA's own encoder.

**A GPU that is lent after the host has started** -- 2026-12-25. Where the GPU's node is a group's and lent to whoever
logs in at the computer's screen, a host that the login itself started was often the sooner of the two: its applications
were there after none of 4 logins on GNOME's Wayland and 1 of 4 on its Xorg, for as long as it ran, while `--check`,
asked later in a terminal, said "yes". A host without its GPU now hears of what happens on the way to the node
(`nodes::Awaited`; whom it is lent to is written on the node itself, which the system tells as a change of it), and begins
anew when it may open it: the same process, started again as it was, 0.2 s later in the rig. `--check` asks the host that is
running (`pictures`, on its socket) and says when that one shows none. Tried in `tools/remote-sound-e2e.py ... lent`, with a
file that may not be opened in the node's place, and with an access list written on a file; not at a real login.

## The side link — 2026-12-19

A session is one device at one host, and the newest takes the windows. What is between every
device and every host at all times goes on a connection of its own, `spatiand_stream::side`: the
port after the session's (47601 for 47600), the same certificates and trust, a protocol name of its
own (`spatiand-side/1`), one stream both ways opened by whoever dialled. It carries the shared
settings (`Side::Sync`, the session's `ConfigSync` messages) and SpatiPal's (`Side::Pal`). A host
listens for it and dials the other hosts on the owner's list; a room dials every host on its list,
those it has no session with as well. So two hosts keep their settings in step with no device linked
to both. A host built before this listens on no such port, and nothing is taken from the device it
serves. See `docs/ai-integrations.md`, "The mind on a host".

A program has one list of the settings for all its links, and a file that arrives in pieces is **one
link's** (2026-12-25): the same on two links is written to two places until it is whole, the newer of
two versions stays, and what was arriving goes with its link and begins again on the next. Before, a
figure cut off by a dropped link never arrived for as long as that program ran, and two versions on two
links let go of each other.

In the room what is said of the settings is answered on a thread of each link's own, the session's too
(`crates/spatiand/src/remote/settings.rs`), and an assistant's question to a host goes by the same one, after
the files it is about. The thread that draws the room tends the side links once a frame, and with one list for
all links it waited for the session's work at it: with a 64 MiB file arriving there, 187 to 227 ms at the
longest in three tries on deepmagpie, and 0.15 ms since (a debug build, its files in memory).

What of the folder is not sent (2027-01-01): a link and what it leads to, left alone both ways; a name with a
backslash; a file over 64 MiB; half-written files. Of two names that a Mac's disk takes for one ("Spati" and "spati",
or the same letters composed otherwise) a Mac has the one that came first, and the other machines keep both. The
crate's own tests hold what a disk, a name, a clock and another version can do to it: `world.rs` has a disk that
fills, is read-only, fails once or ends the program at each step (`testdata/a-disk.c`, which wants a C compiler),
`versions.rs` and 200 of the made-up histories pair it with the release before, whose sync `release.rs` is word for
word: at the next release that file is made anew from its tag.

`spatiand-host` now ends its loop on SIGTERM and SIGINT rather than being killed by them, so that
its side links are ended and the other hosts know at once.

## A link opened on a host -- 2026-12-22

The owner, 2026-12-22: "spatiand-host.... when an app offer to open a link, instead using default
browser on the host, send the link to the running spatiand and open in spatimesh on device". Until
now an application the host started opened a link in that computer's own browser: one more window
streamed from there, or one on a screen nobody was looking at. Since 2026-12-23 that holds for an
application in a sandbox too, which asks the desktop portal ("The desktop portal", below).

**What happens to a link.** Every application the host starts is handed `spatiand-host-open`, a
program beside the host's own (`crates/spatiand-host-open`, the standard library only, so it starts
on any machine), three ways, by `links::Links::environment` after the catalogue entry's own:

- as `xdg-open`, by a folder of the host's first on `PATH` (`$XDG_RUNTIME_DIR/spatiand-host/links/bin`)
  holding a link of that name to it: how Electron (Claude), Chromium, Qt outside KDE, Wine and most
  scripts open a link;
- as `$BROWSER`, which Python's `webbrowser` and many scripts read first; what it was is kept. Python
  waits for what `$BROWSER` names, so an address that is opened here (a link that stays, a `file://`
  page) is not waited for: `xdg-open` may be the browser until that is closed;
- as the `Exec` of an entry that stands in for the machine's default browser by its desktop file id,
  in a folder of the host's first in `XDG_DATA_DIRS` (`.../links/share/applications`): GIO -- GTK,
  GNOME's applications, Firefox, Java's `Desktop.browse` -- starts the default browser's entry
  itself and never asks `xdg-open`. The default is found as the MIME applications specification
  says (the `mimeapps.list` files, the desktop's own first, and a data folder's `defaults.list`,
  which GLib still reads, then the associations and each data folder's `mimeinfo.cache`), again at
  every launch, so a default changed since is followed. An entry whose program is not there, or that
  is no application's, is passed over for the next one, or for one of its id in a later folder, as
  GIO does (`links::taken`; `Hidden=true` is nothing to it there): a browser that had gone but for
  its entry was brought back by its stand-in, and the pages of the computer's own that GIO opened
  with it opened nowhere. An entry with folders of its own in its
  environment (`XDG_CONFIG_HOME`, `XDG_DATA_DIRS`) may have another default: applications that look
  for it in the same places share a stand-in's folder, and any others have one of their own
  (`.../links/share-2`), so that none loses what stands in for its browser when another is started.
  The stand-in's folder has a
  `mimeinfo.cache` of its own, from the lines of the other folders' that name it: where no list
  names a default, GIO goes by those files alone, and passes over what a folder's says of an id
  that a folder before it has. With no browser for a scheme at all, an entry of the host's own
  stands in. The entry is also what starts that browser, and what opens a file with it ("Open
  with"): it gives the opener the browser's own command too (`--else`), run for anything but a link.
  It starts in the browser's own folder (`Path`), and a program found only from there is given whole:
  GIO looks there before `PATH`, the opener in `PATH` alone. A folder that is not there is left out, as
  GIO would start nothing of the entry then, and no link would cross either. A browser that needs a
  terminal (`Terminal=true`) is not started this way, as the opener has none to give it: what is not a
  link goes to this computer's own opener.

The opener asks the running host over its control socket, `link <app> <url>`, and the host answers
`sent` or `here <why>` (`links::decide`, in `spatiand_stream::links`, which every host shares). Which application asks the host sees for itself, by the
process at the other end ("Whose a program is", below); the name in the question is for the log.
Sent, the session gets `HostMessage::OpenLink` and the
room opens it in SpatiMesh as it opens a link any client asks for (`own::open_link`: a running
SpatiMesh takes it as a new tab), and says on the corner card that the host opened a link and on
which site -- its tab may be in a window out of view. The same shared code on the Deck, the Beam Pro
and the Mac (`remote::open_links`, one line in each backend's loop). Anything else -- the host keeps
it, no host answers in a second and a half, what was asked is not one address of the web (a file,
`mailto:`) -- the opener hands to the machine's own opener exactly as it was asked: the next
`xdg-open` on `PATH` that is not itself (where there is none and the stand-in's entry asked, the
browser's own command, as GIO never needed an `xdg-open`), with `PATH`, `BROWSER` and
`XDG_DATA_DIRS` put back as they were and `SPATIAND_LINKS_TURN` set. That putting back is what keeps it from going round: a real
`xdg-open` reads `$BROWSER`, and in a GNOME session asks GIO, which would find the stand-in again;
reached once more with the turn set the opener does not ask the host, runs the browser's own command
where the stand-in's entry is what brought it back (a program that passed on `PATH` and
`XDG_DATA_DIRS` but not the host's variables), and after three turns gives up with an error. A host that took longer than the opener's patience to answer does not send
the link afterwards: the opener has already opened it here.

**Which links stay on the host, and why.** A link goes to the device only if all of these hold:

- a session is attached and said it opens links: `ClientMessage::Links { opens }`, said once after
  its `Hello`, true where SpatiMesh is installed on the device. A session built before it never
  says it and is never sent a link (an older host passes `Links` over as unknown; an older session
  is never sent `OpenLink`);
- it may cross: http or https with something after it, at most 2048 bytes, nothing a command line
  would split -- `spatiand_stream::control::link_may_cross`, the one rule both ends hold it to. The
  device asks it again before it opens one, so a host can never have a file of the device's opened,
  nor a program's scheme; a test in `own.rs` keeps it what SpatiMesh is given of the web from anybody;
- its own host is not this computer's: `localhost`, `*.localhost`, 127.0.0.0/8, `::1`, 0.0.0.0, in
  any form a browser reads (`127.1`, `0x7f000001`, percent-encoded, full-width);
- none of its parameters (in the query or the fragment, percent-decoded once and again while that
  changes it, three times at most) is a way back to this computer that the device cannot stand in
  for: an address of any other scheme -- `redirect_uri=claude://...`, `com.example.app:/callback` --
  or a loopback address of the web without a port of its own of 1024 or more, or on loopback but not
  at `localhost`, 127.0.0.1 or `::1`. That is how a desktop application's sign-in comes back to it,
  and the sign-in has to end on the computer that asked. A way back to `http://localhost:PORT`
  crosses with the link instead (below), two ports at most;
- no more than five went in the last ten seconds: an application gone wild keeps its links here
  instead of filling the device with tabs.

**A sign-in's way back** -- the owner, 2026-12-22, of the options for the sign-ins the first of
this kept on the host: "okay opt 2 and 4". A desktop application's sign-in usually ends by loading
`http://localhost:PORT/...`, where the application is listening, on the host. Such a link now
crosses with those ports (`HostMessage::OpenLink`'s `back`, beside the link's number and the
application's id), and for ten minutes the device listens on its own loopback at each -- 127.0.0.1,
and `::1` where it has one -- and carries every connection made there to the same port on the
host's loopback, each over a two-way stream of the session's own connection that begins with a
magic of its own and the port (`spatiand_stream::way_back`). The sign-in runs in SpatiMesh on the
device, with its profile and SpatiKey, and the application on the host still gets its answer. The
host takes such a stream only from the session it has let in, never from a connection waiting to
pair, and only for a port it offered that session, until it is opened there instead or its ten
minutes are up (`links::WaysBack`); thirty-two at once. The device keeps four links' ways back open
at once, sixteen connections each (a sign-in begun again to the same port takes the port over from
the one before); they close after ten minutes, when the session ends, or when the link is opened on
the host instead. **Its limits**: the port must be free on the device -- one in
use there, and the link is opened on the host at once, the card saying why; and the session must
stay attached until the sign-in is done. In use is also what answers at `localhost` there: a Mac,
unlike Linux, lets the room listen at 127.0.0.1 beside a program that listens on all addresses, and
that program's visitors would go to the host for ten minutes, so the room, on every system, tries a
connection to a port it could have before it takes it. A port that says nothing to that is somebody's too,
after two seconds: a refusal takes some 25 microseconds as a rule, but it had a tenth of a second at first,
and at background priority the tests of it failed on a Mac as though it came later than that (2026-12-24;
not measured there). Only the links wait for it, one for the other. The session goes on with its pictures
and its keys, and it hears a host that is being stopped, whose link is then this device's to open; that
gives a session one second to hear it. And it holds a host to the rule above: asked
for a port below 1024, or for more than two, it leaves that link to the host too.

**What is left on a Mac**: now and then a free port is found in use there, and the link is opened on
the host. To try a port the room has to let go of its own listener at it, and a program that it
starts just then has a copy of every socket of the room's until it runs. On Linux and Android the room
ends the listener for all of them (`shutdown`); a Mac refuses that for a listener. It takes a start
within the few microseconds for which the room listens there to try: the same code on Linux without
its `shutdown` kept one link in 4,000 on the host with a program started every 20 ms, which makes one
in 200,000 for a link that comes in the same second as another program's start (not measured on a
Mac). The Mac's room starts a program, with `posix_spawn`, for each application that is opened and for
each link, and now and then one of macOS's own; a link's only once its ports are had. A sign-in begun
again is not touched by it: it takes the listeners themselves over, and nothing is let go of or tried.
The proper alternative is to ask by a `bind` at all addresses with no `SO_REUSEADDR`, in place of
listening and connecting: by Apple's published source (xnu's `in_pcbbind`) a Mac refuses that where
anybody has the port at any address, and a copy of that socket is not in the way of the listener that
follows. It would also refuse a port where a connection has only just ended. Nobody has tried it on a
Mac.

**The row: "Open link on computer"**. For fifteen minutes after an application of a host's last
sent a link, and until it is used, the `⋯` menu of that application's windows has a row more (the
owner's rule: "New window actions get a menu row, never a header button"): pressed, the device says
`ClientMessage::LinkHere { id }` and the host opens that link as it would have before all this, by
its own opener (the opener's pass-through) in the environment the application was started with --
remembered since then, as its process may no longer have it: a launcher's has ended once the
application runs, and a Flatpak's has become `bwrap`, whose own is empty -- and belonging to that
application, as a browser it started itself would: its windows come to the room as that
application's. The card says so. (What the opener prints goes nowhere: the system's `xdg-open` names
the whole address where it finds nothing to open it with, and the host's log would have it.) It is the
way out of a sign-in that cannot end on the device: one whose page goes on to an address of the
application's own (`claude://...`). The device says `LinkHere` itself for a link it cannot open (no
SpatiMesh, not an address of the web, eight already waiting) or whose way back it cannot have. A link
the host no longer keeps (twenty-four, for this session) is not opened, and the card says that instead. If
what it was opened with fails, the host's log says how that ended and for which application, and no
more.

**A link that never arrived** (2026-12-23) opens on the host. A device that goes to sleep or out of
reach says nothing: the host only knows when its connection has been silent for fifteen seconds
(`transport::IDLE_TIMEOUT_MS`), and until then a link was sent into it, the application told that it
was open, and it opened nowhere. So the device answers each link, with `ClientMessage::LinkHad` when
SpatiMesh has been handed it or with `LinkHere`; that it does so it says once, in `Links`
(`says_had`). When the session ends, or another device takes it over, the host opens every link it
had sent it and heard neither of, once, by the same pass-through as the row's. Nothing is timed for
it and nothing asked: there is only the device's word and the session's end. A device built before
this says nothing of the links it has, and nothing is opened for it when it goes; a host built
before it passes the word over. **The case that stays**: the device had the link and its word was
lost with the connection -- the link is then open in both places.

**A link that waits at the device** (2026-12-23) is the host's until it is opened. A room with no
display to show itself on -- a phone whose glasses are unplugged, a Deck that is making its displays
ready -- goes on with its sessions, and a link sent to it waits until it has one: eight of a host's
at most, and the next is opened on the host at once. The device does not say that it has such a link,
however long that lasts, which is nothing to the host: it has no clock for it, and keeps the last
twenty-four it sent, which are those eight and what can still go into a dead connection after them.
When the session ends the device lets go of what waits, and the host opens it. So **what waited at a
device that went to sleep, was stopped, or lost its session to another is not opened there when it
has its display again: it is open on the computer**, as it would be with no device there. A device
that wakes may have its display before it finds that its session is long over, so it hands a link to
SpatiMesh only while the host is heard from, by the clock that goes on while it sleeps.

**A host that is stopped** (2026-12-23; by systemd, for an update, by a restart) can open nothing: what
it starts is ended along with it. So it says that it is being stopped, the last of all it sends
(`HostMessage::Stopping`), and waits for the session to hang up, by which it knows that it was heard;
for a second at most, as a device built before the word passes it over. The links of it that still wait
at the device are the device's from then on, and so is one whose ports it is still trying, if there is
room among the eight: opened in SpatiMesh once it has a display, each once, whether or not the host is
back by then. (A sign-in among them leads nowhere: the application that asked for it has gone with the
host.) One that there is no room for is opened by nobody, and the device says so in its log and on the
card. It is also why the windows of a host that is stopped go at once, and do not stand still for
fifteen seconds first. **Where once cannot be had it is nowhere, rather than twice**: a host that is
killed, or loses its power, says nothing, and to the device that is a connection that was lost -- behind
which the host may well live on, and open what waited itself. So after its fifteen seconds of silence
the device lets go of it. The same holds for a device that is out of reach just as the host is stopped,
for either end built before this, and for a device whose room is itself stopped before it has a display.

`tools/host-links-e2e.py` photographs the row in the snapshot room, as a window's menu is
photographed by `tools/window-menu-e2e.py`.

**An application whose links should stay on the host**: `SPATIAND_LINKS=here` in its environment
(Host settings, the application's "Environment"; in `apps.toml`, `env = [["SPATIAND_LINKS", "here"]]`).
It is given none of the above. The catalogue entry gains no field for it, as the entry is what is
sent to the session.

**Whose a program is** (2026-12-23, `crates/spatiand-host/src/whose.rs`). One rule says which
application of the host's a program is: for a window -- which application the device is told it is of, and
so in whose `⋯` menu the row is -- for what the opener asks, for what is asked of the desktop portal, and
for what the host says is running (`tools/host-in-use.py`). What a program says of itself is no proof:
anybody can put anything in an environment. Two things are:

- *what it descends from*, which the kernel says: a process the host started, or one below it;
- *the key of its launch*: sixteen random bytes that the host puts in an application's environment as it
  starts it (`SPATIAND_REMOTE_KEY`), new each time, and remembers. What has left its parents still has
  it, and that is no rare case: VS Code's launcher ends once the editor runs, and a Flatpak's own calls
  come from its bus proxy.

What can show neither is nobody's: its links stay on the computer and its windows have no row. That is
so of an application that an earlier run of the host started and that still runs, until it is started
again; and of a program that the bus or the user's systemd starts for an application, which has neither
its parents nor its environment. A process is known by its number and by when it began, what the host
started as well as whoever is asked about, since its number is another's some time after it has ended; and
what the host started is forgotten when it has ended. An X11 window's process is the one the X server says has
connected; the window's own word for it (`_NET_WM_PID`) is taken only where the server cannot say. (Of
whoever connected, a window's program or the opener, the kernel's word here is the number alone, so it
is another's where that process has ended and its number has gone round. The portal, which decides more
by it, asks for the process itself: below.) The key is in no log. A program of this account's that is in
no sandbox can read it in `/proc`, and could do all else in the application's name too.

**The desktop portal** -- 2026-12-23. The owner: "I think the Spatiand host acts as desktop portal on
the remote computer. So it just needs to answer over d-bus. Am I right?" An application in a sandbox
can run none of the three. It asks `org.freedesktop.portal.OpenURI` of `org.freedesktop.portal.Desktop`
on the session bus: every Flatpak does (the `xdg-open` inside one is a script that asks), and a Snap's
GLib where its "desktop" plug is connected. On a computer with no desktop logged in nobody answered:
the bus started xdg-desktop-portal, which waited for a display and was stopped after 90 seconds. There
the host has that name now and answers that one call (`crates/spatiand-host/src/portal.rs` and `bus.rs`,
on a thread of its own, with the D-Bus of `crates/spatiand/src/notifications.rs`): version 1 of the
interface, with its request's `Response` and `Close`. It passes one other thing on, a thread for sound
(below). Every other call gets an error at once, never silence.

- *Whose link it is.* The bus says which process asks: by its number, and, from dbus 1.16 on a kernel from
  6.5 on, by a descriptor of the process itself, so that no other is taken for it that has the number
  since. (An older bus gives the number alone. It is gone by there, as xdg-desktop-portal does.) Whose
  that process is, the rule above says. From there it is that application's link as if it had run
  `xdg-open`, by the same code: what crosses, the way back, the row, five in ten seconds,
  `SPATIAND_LINKS=here`. Sent, or handed to this computer's own opener: `Response` 0. Nothing here to open
  it with, or a file's address, which the portal has another call for: 2. (It does not wait for the
  device to say that it has the link. One that never arrived is opened here later, as above.) Here it is
  opened in the environment that the host started the application in, never in that of the process that
  asks: the opener is in no sandbox, and would run the first `xdg-open` on that process's `PATH`.
- *A program that is no application of the host's* is never sent to the device. What it asks for is opened
  here, by this computer's own opener in the host's own environment, if it is `http`, `https`, `ftp`,
  `mailto`, `webcal` or `calendar`: the schemes that xdg-desktop-portal opens without asking anybody
  (`should_use_default_app` in its `open-uri.c`, 1.21.1). For any other -- `steam://`, `vscode://`,
  `ssh://`, `tel:` -- it has the person choose the program, or say no, as that program does what the
  address says. Here there is nobody to ask, so it is not opened: `Response` 2. (It asks nobody either
  where one program alone takes the scheme, or where the person has chosen the same one several times;
  neither is a yes to whoever asks here.) And no more than five in ten seconds are opened for all such
  programs together, as each starts a program. The log says which was opened and which not. This is our
  choice, for the owner to change, in one place: `links::Links::for_a_stranger`, asked by `portal_link` in
  `main.rs` where there is no `app`.
- *What this computer's own opener started* asks with a turn, which the opener counts in the environment
  of all it starts. Its links are never sent to the device. They are handed to that opener again with the
  turn counted on, and after three turns not opened (2), by the opener's own rule. So a browser that was
  opened here can hand a `mailto:` on, and an opener that asks the portal in its turn does not go round
  for ever.

**A desktop's own portal is never kept from the name** (`portal::decide`). It has the file choosers, the
screen sharing and the settings of every application there, asks for the name without taking it from
anybody, and gives up if somebody has it. So the host lets it be taken, and has it only while this user has
no desktop open. It looks for a sign of one, for each by itself and in this order, and at the first there is
it lets go of the name, before it asks anything more:

1. a display server that listens, that this user started, and whose applications ask on this session bus
   (`crates/spatiand-host/src/displays.rs`): the sockets `X<n>` in `/tmp/.X11-unix` and `wayland-*` in the
   runtime folder. Every desktop has one, also one that logind goes on calling a text login: `startx` on a
   terminal, or a compositor that has its seat from `seatd`. None are a Spatiand host's own displays and
   those that its applications make; another user's, and the system's, as the login screen's is; a server
   started for another session bus or with another runtime folder (`dbus-run-session`, a test that is sealed
   off); and a socket that nobody listens on any more. What cannot be told counts as a desktop's, but for the
   system's X servers. **None of them is connected to**: that is read, as below;
2. a session of theirs that logind calls x11, wayland or mir, and not closing;
3. the user manager's `graphical-session.target`, running or being started;
4. a display that `DISPLAY` or `WAYLAND_DISPLAY` names in the user manager's environment, wherever that is,
   and where somebody listens. The variable stays there after a logout, and alone it is no sign.

*Who is at a display* the host finds out without a word to it. An X server that has no client yet, and that is
not given `-noreset`, begins anew when somebody connects and hangs up, and ends every connection it has by
then; one started with `-terminate` ends itself. (LightDM gives its own neither. It connects to that as the
server says that it is ready, and once: beside a host that connected to each new socket it had, now and then,
no login screen.) So: whether anybody listens is in `/proc/net/unix`; who, in the server's own lock, for an X
server the number in `/tmp/.X<n>-lock`, for a compositor whoever `/proc/locks` says holds
`wayland-<n>.lock`. Both make the lock before the socket. But an X server that is to find a number by itself
(`-displayfd`, as SDDM and GDM start theirs) leaves none: it is looked for among the processes that are called
as one is (`X...`), have the rights of whom the socket is, were given no other number, and have that socket
open, as far as that may be read, which it may not of root's. *Where none is found that this user started, it
goes by whose the socket is.* This user's counts as a desktop's: to keep a desktop's portal from its name costs
that one its file choosers, and to be out of the way for nothing costs a link. The system's does not: that is a
login screen's, or came by a login of which logind says that it is x11, which is the second sign. Taken for a
desktop's, a login screen has the host without its names whenever nobody is logged in, and its links open
nowhere. An X server whose socket's file is gone listens at the abstract one of the same
name, which that table has with an `@` before it. The table is one network's, and a server and this host may
be in two, as with a container: a socket that it has nothing of is asked itself whether it is somebody's
("The host's X server beside others"), and counts as a desktop's then. And
whether `ssh -X` listens at a port of this computer's is in `/proc/net/tcp` and `tcp6`: whoever connects there
connects to an X server at the other end. A Wayland compositor bears a connection that is hung up (a KWin 6
went on after two hundred); it is read all the same, for one rule.

None is left: the name is taken again. Somebody else has it: it is theirs, and asked for when they let go --
but for one, the *portal that a desktop has left behind*. Only a desktop that stops
`graphical-session.target` has its portal stopped too. LXQt's, XFCE's, and that of a desktop started by
`startx` or as Debian starts sway goes on for as long as the user manager does, with the name and with nobody
to see what it asks. The host takes the name from it, which it lets be done, and ends then. The host does so
only if nothing above says that there is a desktop, logind itself having answered; if the program is
xdg-desktop-portal, and lets what it was started with be read; if no display that this names answers, whoever
it is of, but for one whose server began after that portal did (the login screen's, on the number that the
desktop had); and if it has not itself taken the name from the host, which knew of no desktop then either.

With neither logind nor a user manager to ask, or one of them silent, or gone where it was before -- as each
is for the moment that its package is upgraded, whoever is logged in -- the name is taken, or kept, only
where no portal is installed that the bus could start.

*What has the host look*, by no clock: a login that logind tells of, begun, changed or ended; the target,
loaded or changed; the name changing hands, or that of logind or of the user manager; a socket of a display
that is new in either folder, or a desktop's that is gone from it; the end of the process that what it found
last stands and falls with -- the display's server, or the one that logind's session began with (a session
may be closing for as long as anything of it runs, which logind tells nobody); a connection to either bus,
made anew; a device that connects; and **every call that reaches the host's portal, before it is answered**.
So a desktop that nothing tells of is found by the first program of its that asks for anything. That one is
told that nobody is here (`ServiceUnknown`), and nothing that it asked for is opened; asked again, the
desktop's own portal has it.

The host's log says whether it answers the portal, and if not why, and again when that changes;
`spatiand-host --check` has a row for it. `SPATIAND_PORTAL=off` in the host's own environment, or
`SPATIAND_LINKS=here` there, and it never asks for the name; nor does a host that shows no applications,
as it has no links to send.

**The notifications' name goes with it** (`portal::a_desktops`, `notifications::left_to_a_desktop`).
`org.freedesktop.Notifications`, by which what applications here say reaches the device, is the host's under
the same rule: at the first sign of a desktop it is let go of too, and with the last one gone it is asked for
again, also where `SPATIAND_PORTAL=off` or where no links are answered. Meanwhile the host is a monitor of the
bus and hears what the desktop's own server is told. For it lets anybody take the name, and most ask for it
without taking it. Until 2026-12-24 the host kept it from those: LXQt's daemon was refused five times at a
login, which LXQt says in a box ("crashed too many times"), and in MATE, and in sway with mako, no
notification was seen on that computer while the host ran. GNOME, Plasma, Cinnamon and XFCE have theirs all
the same. What differs with a desktop that has no such server at all (a bare sway): an application that asks
whether there is one hears that there is none, as it does there without a host, and may say nothing then.
The room is not told of desktops, being one: on the Deck, and wherever a room runs, it asks for the name as it
starts and has it if nobody else does, as before.

**Whoever asks may mean harm.** The session bus is open to all that this account runs, and to much of it
that is in a sandbox. So:

- *an answer counts only from whom it was asked*: from the bus itself, or from the connection that the bus
  says has the name of logind, of the user manager or of RTKit. dbus-daemon passes on what calls itself an
  answer from anybody, and which number it must have can be guessed. (The room's notifications hold the
  bus's own answers to the same);
- *everything has a bound*. A name or a token of more than 255 bytes, a link of more than 131071 (one
  argument of a command holds no more), a message of more than 256 KiB: an error at once, with no more than
  80 letters of it said back. A caller has at most sixteen links waiting and all callers together
  sixty-four; one more is refused at once, and never reaches the main loop, which serves the pictures and
  the input and takes one link in fifty milliseconds. RTKit is asked at most eight questions of one
  caller's at a time, and sixty-four in all;
- *nobody who asks keeps the host waiting*. What a process was started with is in its own memory, and a
  process can have that locked for as long as it likes (it maps a file of a file system of its own, which
  does not answer): whoever reads it waits too, as `ps` does. What comes of a process that the host started
  is known without that, by the kernel's word. For the rest another thread reads it, and after half a second
  goes by the kernel's word alone. **Whoever it is waits for that, and nobody else**: the portal answers
  their call then, and what they ask of the host's Wayland socket, or an X11 window of theirs, is seen to
  then, while the main loop and the portal's thread go on with everybody else. At most sixty-four are left
  waiting to be read. While there are that many, **what is known by its key alone is nobody's**: a window
  that an application then opens which has left its parents (VS Code, a Flatpak) is in no application's
  bubble, and its links are opened on that computer. So that costs such an application something, and gives
  nobody anything. They are not counted for each who causes them, since whose such a process is, is what
  cannot be read;
- *nor whoever asks at the host's own socket*, which is where `xdg-open` in an application asks
  (`crates/spatiand-host/src/control.rs`). A question waits with a thread of its asker's own until the main
  loop takes it, which takes sixteen in a turn, and of those that are more work one; what the loop says is
  written by another thread, and the next question is read when that has been read. Sixty-four are served at
  once, sixteen of them of one process; a line is 257 KB long at most, and no more than that is kept for one
  that does not read. **Whoever goes over that is hung up on**, and an application's link then opens on that
  computer, as where no host answers. With twenty who ask all the time and read nothing, somebody else is
  answered within a few hundredths of a second, the loop's longest turn is two milliseconds (six or seven
  where an application is started and ended), where it is a third of one with nobody asking, and the host is
  less than twenty megabytes larger. That is on a machine with little else to do: beside others' builds, at a
  load of fifteen to twenty, two of sixteen such floods had one turn of 34 and of 38 milliseconds in them;
- *nor does anybody by what they hand over*. A message can bring descriptors, and whoever closes the last of
  one ends what it stands for, which takes as long as its sender likes: a socket made to linger, a file of a
  file system of theirs. So another thread closes them, and has a socket not linger first
  (`crates/spatiand-host/src/closing.rs`). Sixty-four may wait for that. Are there more, the host gives up its
  connection to the bus and has another at once, which takes none: the bus refuses a call that brings any then,
  and says who a process is by its number alone, until that connection has ended too. That the bus should
  refuse them always is no better way: dbus-daemon closes what it refuses itself, and serves nobody meanwhile;
- *nobody fills the log*, on the bus or at the host's own socket. A line that whoever asks can cause as often
  as they like is written twenty times at once and then once a second, and says with the next how many were
  left out; each kind of line for itself, so that a flood of one hides none of another. Whoever is hung up
  on at the host's own socket is in the log with the reason;
- *the log names no address whole*, whichever way it came: the host of one of the web, and of any other the
  scheme alone, since what follows `myapp://` is that program's own and may be the code its sign-in waits
  for.

**When something goes wrong** the host goes on, and nothing ends this for as long as it runs. Where the
bus closes the host's connection, the host connects again at once and has the name again. A link whose
caller already had its request is still opened, and its `Response` sent, on the new connection where it
could not be on the old; whoever had no answer yet hears from the bus that their call has failed, and
nothing is opened for them. A session bus that goes away and comes back is ordinary: GNOME has it started
again at every logout. Where systemd keeps its socket the host connects and is answered when the new one
is there; where the socket goes too, or there was none as the host started, the system tells when one is
made (inotify), and no clock runs. A bus that hangs up on the host over and over, each time within five
seconds, has it connect eight times, one after the other. Then it waits for a reason to try: something
happens to the bus's socket or on the system bus, or a device connects. Each is good for eight more. A
failure in the host's own code for this costs the one message that it came of. The log says each of these.

A bus that gives the host no answer for five seconds, or takes nothing more from it for as long, is come to
anew. What a program has sent and nobody has read yet counts against it with the bus, and from a gigabyte
on dbus-daemon hears nothing more of its connection; and anybody can ask the host over and over and leave
the answers unread.

As the host stops, whoever waits for a link is told that it was not opened, before the name is let go of,
and the host waits up to five seconds for that to have gone out, the second for the device to hang up being
one of them. Whoever asks at the host's own socket is hung up on at once then, so an application's
`xdg-open` opens its link itself.

**A thread for sound** (`org.freedesktop.portal.Realtime`). Each of PipeWire's programs asks, as it
starts, whether somebody has the portal's name. If nobody has, it asks RTKit for a real-time thread; if
somebody has, it asks the portal, and never RTKit. An error there would take its priority from the sound
of every program started while the host has the name. So the host passes that question on to RTKit, on
the system bus, and passes back what RTKit says: its limits, its yes, or its refusal as it is. That is
what xdg-desktop-portal does, and the outcome is the one the program would have had by itself, since
RTKit judges the process whose thread it is and not who asks. The host asks only for a thread of the
process that the bus says is asking. Its own thread does not wait for the answer; whoever asked is told
after two seconds that there is none, and at once where there is no RTKit or no system bus. The host is
such a program itself, by its own connection to PipeWire ("The sound of an application that picks its own
device", above): that asks once, as it is made, first whether somebody has the name and then what it wants
of them. So where the host has the name it asks itself, and passes its own question on to RTKit. It cannot leave
that out: `rtportal.enabled` is a setting of PipeWire's module, which reads it from PipeWire's configuration files
and not from what a client says of itself (`module-rt.c` of 1.0.5 and 1.6.2; 0.3.48 has no such setting).

Its limits:

- where a desktop is logged in its own portal answers, and such links stay on that computer;
- files are not answered (`OpenFile`, `OpenDirectory`), nor any other interface of the portal's;
- a program in a sandbox gets no real-time thread by way of the host. It knows its processes by other
  numbers than this computer does. xdg-desktop-portal looks up which is meant and asks RTKit for that one;
  the host answers with an error, as it could mean another process here. Nothing is lost by it: with
  nobody there to ask, such a program does not reach RTKit either;
- whatever asks something of the portal at the very moment in which a desktop logs in has the bus start that
  desktop's portal, as on a computer with no host: one of an application's own programs for sound too, if
  it starts just then and had been told a moment before that somebody has the name;
- a display that nobody looks at counts as a desktop's: Xvfb, a VNC server's, `waypipe`'s, a room of
  Spatiand's on the same computer. The host is out of the way until its server ends. So does one of another
  computer (`ssh -X`), for as long as the user manager has it in its environment;
- a display server that the system started for this user is known by logind's session alone, and one with
  another runtime folder or session bus by the user manager's environment alone. A desktop that shows none
  of the four signs is not seen, and its portal would find the name taken: `SPATIAND_PORTAL=off` there;
- an X server with the system's rights that this user started, that has no lock, and whose process is hidden from
  this user (`/proc` mounted with `hidepid`) is not seen for a desktop's: that would be `startx` with
  `-displayfd`, on a computer where X needs those rights. The user manager's target is a sign of it still;
- in a desktop with no notification server that works, as a window manager by itself under `startx`, an
  application's notification is seen nowhere: the host leaves the name to that desktop, and hears only what
  somebody answers. (Until 2026-12-24 it had the name there, and showed them on the device, and other desktops'
  own servers found it taken.) What could be done, and is not: the host hears the bus there already; once the
  desktop's session is up and still nobody has the name it would take it, and leave it when somebody asks;
- under a login screen whose X server outlives the logout (xdm; most start another) a portal that the desktop
  left behind still has a display that answers, and is not known for one: it keeps the name, the host stays
  out, and what the host's sandboxed applications open stays on that computer (seen with Debian 13's xdm,
  2026-12-23). `systemctl --user stop xdg-desktop-portal` clears it, and the host has the name again;
- the end of a process is told from Linux 5.3 on. Before that, a display server that is killed, and a login
  whose session goes on closing, are noticed at the next event;
- a session bus that goes and whose address is no file's (`unix:abstract=`): nothing tells of the next, so
  the host goes to it when a device connects, or when something happens on the system bus;
- where this user's programs have all the inotify instances that Linux gives one user (128, unless it is set
  higher), a session bus that goes is not told of when it is back, nor a display that is new: the host says so
  in its log, and looks again when a device connects, or when something else tells it (met on 2026-12-24, with
  other tests running beside the rig);
- while logind or the user manager is away for a moment, on a computer that has a portal of its own, the
  name is let go of, and a link still waiting then is not opened;
- a program of this account's that means to can keep the sixty-four places full, so that others' links are
  refused while it does; or have the name taken from the host, which lets it be taken. Links are not
  opened then, and nothing else of the host's suffers by it;
- and it can have dbus-daemon itself stand still, host or no host: by a call to anybody who takes no
  descriptors, with one that takes long to close. Nobody on that bus is answered then.

**The stand-in entry is a workaround**, named as one: GIO has no way to be told "open links with
this" for one process but the order of `XDG_DATA_DIRS`, so the host shadows the default browser's
desktop file id for its applications alone. It cannot shadow an entry in `XDG_DATA_HOME`
(`~/.local/share/applications`), which GIO reads first: the host says so once in its log, and those
applications' links stay. The proper alternative is for GIO to ask the portal, which the host answers
where no desktop is logged in. Outside a sandbox it does so only with `GIO_USE_PORTALS=1`, which GLib
keeps for testing and which sends it there for the proxy, the network's state and the memory's too: so
the entry stays.

**Not covered**: an application in a sandbox where a desktop is logged in (above); a Snap whose
`xdg-open` asks snapd's own launcher (`io.snapcraft.Launcher`); KDE's own applications in a KDE
session (KIO opens the browser itself); the Mac as a host (its own code, by the same rules since 2026-12-30: `docs/mac.md`, "Spatiand as the Mac's
browser");
**the Mac's session without glasses** (2D mode: its hosts are the app's own link,
`spatiand-mac-core` and Swift, which says no `Links`, so their links stay on the host, as before --
and that is left so); a sign-in that returns by a scheme the link itself does not show (the page
opens `claude://...` later, on the device, where nothing answers it: the row opens the link on the
host instead); a program with a browser inside it (Chrome, Firestorm's web panels) opens its own
links itself.

**Limits that stay** (2026-12-23). An application the host started cannot make itself the default
browser with `xdg-settings set default-web-browser`: that refuses while `$BROWSER` is set. `localhost`
in letters that only the table of international names reads as it (circled ones, or with a soft
hyphen inside), and a return address written with a tab, with backslashes or with no slashes, which a
browser takes all the same, are not known here for what they are: the link goes to the device and
leads nowhere there, and the row opens it on the host. No sign-in is known to write one. And a browser
that the opener started as `$BROWSER` is in a process group of its own, out of reach of a Ctrl+C meant
for the program that asked, so it stays open when the application is force-quit.

**[verified]** on deepmagpie, 2026-12-22, by `tools/host-links-e2e.py` -- two sealed sides, each with
a loopback of its own (a veth pair could not be made: Ubuntu keeps unprivileged user namespaces from
having capabilities, so the session's UDP is relayed between the two over a Unix socket): a host on
a port of its own with a made-up catalogue, default browser and recording `xdg-open`; the headless
room and the snapshot room as the session, its SpatiMesh a stand-in that writes down what it was
started with. A sign-in returning to `localhost:PORT` crossed, the device listened at that port,
and a request made there reached the made-up application on the host and brought its answer back;
the port closed when the session ended; a port in use on the device had the host's own opener open
the link in the application's environment and SpatiMesh not asked; the row was on the windows of
the application that sent a link and on no other, and pressed, the host's own opener opened the
link in that application's environment, and the row was gone. And as before: `xdg-open`,
Python's `webbrowser` with only `BROWSER` leading to the opener, and `gio open` with only the stand-in
entry leading to it reached the device, and the made-up browser did not run; a loopback link (by
`xdg-open` and by `gio`), a `redirect_uri` back to `localhost` or to `someapp://`, a link over 2048
bytes, `mailto:` and a file (as it was asked), an entry with `SPATIAND_LINKS=here`, no session, a
session that never says it opens links (`probe-session`) and one with no SpatiMesh stayed on the host,
in its own opener, once; twenty links at once sent five and kept fifteen, each once; the opener
asked of a host held still answered on the host within its patience and was not sent later; asked
with the host stopped, at once; no log carried a link whole. Not tried: from a headset, with the
real SpatiMesh; the Beam Pro and the Mac (the Android library is compiled, the Mac's not built).
Added 2026-12-23: the room killed, so that it went without a word, and two links sent to it after
that were opened on the host when it knew, once each, one of them of an application that had ended;
the link that room had was left alone; another device taking the session over had the link opened
at once; and nothing was opened for a device that says no more than that it opens links. The same
with programs built before this on either side: an older host opened such a link nowhere, as it
had, and so did a newer one for an older room; nothing else changed.

**The system's watches** -- 2026-12-25. An account has 128 inotify instances for all its programs, and one that is
free again is told to nobody. A host had six: the shared settings watched three times over (the sync's, SpatiPal's
links', its reminders'), the displays, and one for each bus while that was away, made just then; when there was none
to be had the bus was not heard to come back until something else had the host look. It has three now, made at its
start and kept: the settings' (`spatiand_sync::on_change`), the portal's (`crates/spatiand-host/src/folders.rs`) and
PipeWire's (`spatiand-pipewire`). A room has one, the settings', and PipeWire's. A host that starts when there are
none says so and asks again at whatever wakes the portal's thread, and as the settings get theirs, for which the
roster asks every two seconds while it is without. (Measured in the links rig, with the limit played by a
library in the host's way: the bus restarted twice with none left was not heard of before, and is at once now.)

## A window put away in the room costs its host nothing -- 2026-12-24

A host's window that the buddy has put away -- hidden from the window list, behind a page's WebXR
session, inside a place whose holder is away -- was drawn, composed, encoded, sent and decoded for
nobody: the room told the windows of its own connection (a host's, the phone's own apps', the Mac's)
nothing of being away (`away_to_tell`, crates/spatiand/src/state.rs). Now it tells them as every
window, in xdg-shell's `suspended`, and the room's client keeps which are away
(`remote::client::Client::away`).

- **The word**: `ClientMessage::Away { windows }`, the last variant: the whole set of this host's
  windows that are away now, said whenever it differs from what was last said on the connection,
  which begins with none away -- a set that is not empty is said as the session attaches -- and
  only to a host that says it reads it: `HostMessage::Welcome`'s `reads_away`, at its end, absent
  from an older host's. A host built before it is told nothing and is as it was; a room built before
  it says nothing, and its windows are sent as before. `Visibility` stays as it was, unused.
- **The Linux host** (crates/spatiand-host/src/away.rs): a window in the set is left out where
  pictures are made, its stream stays open, its application is told `suspended` (an X11 window,
  which has no such word, nothing: its pictures are only not made); frame callbacks go on as for
  every window, as in the room -- so an application that pays no heed to `suspended` goes on
  drawing with the host's GPU, and only the encoding and the sending are saved for it; its sound
  goes on. Leaving the set, `suspended` is taken back and a
  key frame of it is sent at once, without waiting for its next slot. A session that leaves, or
  another that takes over, takes its set with it.
- **The sizes** (crates/spatiand-host/src/sizing.rs), by the room's rule, one type for both ends
  (`spatiand_stream::sizes::Asked`): what is proposed to a window follows the size it draws at, at
  each commit with its configures acked, unless a size the room asked is in flight -- so the host's
  own configures (its focus, its decoration, `suspended`) carry the size the window is, not the
  host's first offer of 1280x800; a size from the room is asked by the rule, and one that is the
  window's own asks nothing, compared before it is made even and kept within 160x120 and 7680x4320.
- **The Mac as a host** (mac/Sources/Spatiand/MacHost.swift, `away`): a window in the set has its
  capture stopped and nothing of it encoded or sent; back, it is captured anew and its last picture
  sent at once as a key frame until the new capture's first comes. Says `reads_away` in its welcome.
  Type-checked here; the Swift is built only on a Mac, and not yet.

**Measured** on deepmagpie (`tools/remote-sound-e2e.py <programs> away --links cable,wireless --old
<a build before it>`, four minutes a link; a film of 24 changing pictures at 60 a second with its
own sound, in sealed sessions): on show 25 Mbit/s towards the device, the host 12% of a core and the
room 11%; put away, before (a host built before it) 24.9 Mbit/s, the host 13% and the room 13%, and now
1.6 Mbit/s (its sound), the host 5% and the room 6%, the host's reports while away "nothing to send",
the film told `suspended`, its sound without a gap; back, the room had its next picture 28-29 ms after
it was shown again on the cable, 42-57 ms on the wireless link; the session that had it away gone, it
was told it is not, and the next session and another device taking over each began with none away.
An application of its own size (1280x720) was asked for no other as its keys came and went and it was
put away and back; resized by the handles to 1024x576, and to 1152x640 put away and back at once before
its pictures came, it ended at the size asked.

**A window is as large in the room as on its host** (2026-12-25). A codec pads a picture to whole blocks.
What of it is picture an HEVC stream can say, in pairs of pixels, and the host's did not say it right: a
Radeon codes in steps of 64 by 16, and FFmpeg asks a driver for its steps only when built against libva
2.21 or later, which Spatiand's is not. So 1000x600 was shown as 1024x608 and 1366x768 as 1406x768, and
the next time the room said the window's size it asked the application for that. The host has always said
the true size (`HostMessage::Stream`); the room now shows that much of the picture, and no more
(`remote/client.rs`, `unpadded`), on all three devices and with a host of any age. Shown by
`tools/remote-sound-e2e.py <programs> sizes`: 1001x601, 1000x600, 1200x700 and 1366x768, before 1018x602,
1024x608, 1216x700 and 1406x768.
**The encoder is tried before it is trusted** (2026-12-25). The Steam Deck's HEVC by VA-API opens, takes
pictures and gives back packets that no decoder takes, so a Deck as a host showed windows with nothing in
them. As it starts, a host now encodes four pictures and decodes them with FFmpeg's own decoder on the
processor (`crates/spatiand-host/src/proof.rs`); where one does not come out whole, at its size or padded,
the next codec is taken: HEVC, then H.264, both by VA-API, which every session takes. The log says which is
passed over and why, and so does `--check`: of the host that is running, if one is, which found it out as it
started, and beside it what a new one would take, where that is another. It adds under a tenth of a second to a
start here. Where FFmpeg has no decoder to try it by (another's build of it; Spatiand's has both), the encoder is
taken without that, and the log and `--check` say that it was not proved. With neither
the host shows no applications: Spatiand's FFmpeg is LGPL and has no encoder of either on the processor.

**No window is larger than the encoder takes** (2026-12-25). The encoders of one GPU differ in it (H.264's by VA-API
mostly end at 4096 where HEVC's go on), and one that would not open at a window's size was tried again every two
seconds, the window without a picture. A host finds the largest width and height out as it starts, each by
opening the encoder at it (`proof::largest`), keeps what the room asks for within that
(`sizing.rs`), and asks a window that is larger by itself to be as large as that, once for each size it takes. An
application that stays larger all the same is not shown, and the log says why.

**The host's X server beside others** (2026-12-25). Its lock and its socket (`/tmp/.X<n>-lock`,
`/tmp/.X11-unix/X<n>`) go as the host ends, also when it is told to in its first moments; one that is killed
leaves them, and the next X server to want that number takes it. A lock left behind made the portal think of
no desktop: a display counts only where somebody listens on it. And a number that somebody has and that has
no lock, as SDDM's and GDM's X servers leave none, is left alone (our Smithay, patch 0007, so the room's
too); before, the host removed that server's socket file and went on to the next number. Whether somebody has it
is asked of the socket, by one of datagrams: the kernel refuses that with `EPROTOTYPE` where it is somebody's and
`ECONNREFUSED` where it is dead, no server hears of it, and it is so also of a server in a container with a network
of its own and the same `/tmp`, of which `/proc/net/unix` has nothing. The portal's look at displays
(`displays.rs`) asks the same. Shown by
`tools/remote-sound-e2e.py <programs> display`.

In the headless room a focus change from its control socket does reach a host's window (activated, and
not), with SPATIAND_INPUT=off: a rig that saw none had no keyboard to move.

**[verified]** of the portal, on deepmagpie, 2026-12-23, by the same rig (`--only portal`), whose host
side has a session bus and a system bus of its own, with a logind, a user manager, an RTKit and a desktop's
portal made up in the real ones' shapes. To the device: `gdbus call`, `GIO_USE_PORTALS=1 gio open` (which waits
for the `Response`), the system's own `xdg-open` by its portal branch (it takes it where
`$XDG_RUNTIME_DIR/flatpak-info` is), a sign-in with its way back, a child with none of the host's
variables, one that had left its parents, and one of a Flatpak's shape, whose row then opened its link on
the host. Kept there: no session, `SPATIAND_LINKS=here`, a program of nobody's, a link over 2048 bytes,
fifteen of twenty at once, `mailto:`, and what a browser opened there asked for in its turn. `Response` 2:
`file:`, nothing to open with, and an `xdg-open` that asked the portal again each time, after three turns.
The name was let go of for each sign of a desktop and taken again when it went, left to somebody who had
it first, and taken when they went; with nothing asked of it the thread did not wake once in six seconds.
Not tried here: a real desktop's login and logout, a real Flatpak or Snap. Those were in virtual machines
(below).

Added the same day, after somebody else had read it to break it. None of these was taken for an
application of the host's, and what they asked for was opened here, by the host's own opener: a program
that says it is one, with a made-up key, an `xdg-open` and an `LD_PRELOAD` of its own; one that sends
the host the bus's answer about itself before the bus does; what was asked on a connection whose own
process had ended; an application of the host's last run; and the opener run without the key. `steam://`
asked for by such a program ran nothing, and of twelve links at once five were opened. Of two thousand
asked for at once the host opened those there was room for, once each, refused the rest, and answered
its control socket at once all the while. Names, addresses and options of up to 28 MiB had an error at
once, and the next link was opened as ever. Thrown off the bus the host had the name again at once, seven
times one after the other; the eighth time it waited, and had it when somebody logged in. A session bus
that was started after the host had it within a second, and so did each of four that were started in its
place. Calls as long as the bus takes any, which it hands on longer than that, had an error, and the
connection stayed the same. With a desktop logged in, and logind or the user manager
gone for a moment, the name was free and was not taken. Stopped with sixteen links waiting, the host
gave each its `Response` first. A program that had its memory locked had its link opened within a
second, as one of its application's, and the next link was opened as ever; a window of such a program
was its application's, and the host went on answering. With the host from before that was mended the
first stopped the portal for everybody and the second the whole host, as did a client of the control
socket that read none of its answers. What the opener was given and failed at was in the host's log with
how it ended, for an application and for a program of nobody's. The twenty cases written for that
reading were tried with the host from before it as well: sixteen failed. Three of the others say only
that what was right has stayed so. The last, a connection whose own process had ended, would have failed
only where that process's number had come round to another's, which was not made to happen here: what
tells the two apart has its unit test.

Tried beside real desktops the same day, as it was then, by another session's rig of virtual machines: 122
logins by way of a login screen -- GNOME and Plasma on Wayland, LXQt and XFCE on X11 -- had the name let go
of in time, each with the desktop's own portal at the first try; real Flatpaks and Snaps were known for whose
they are; and a file dialog of a Chromium with no desktop there opened in under a second, where it had taken
21 with nobody to answer. What was not right there was put right after that: desktops started from a text
login, which logind goes on calling one, were noticed only after 13 and 15 seconds; after a logout the host
stayed out for as long as a variable or the desktop's own portal was left behind; two logouts of GNOME's
within a minute ended this until the host was started again. **Those have been tried since with made-up
desktops only.** In this rig the name was free within 5 to 7 ms of each sign (it is asked for every 5), also
where the user manager took a second and a half to answer, and within 21 where that is a Wayland compositor
alone (the kernel takes 10 over its table of locks); a portal that was left behind lost the name to the
host at once, and ended; and somebody else with that name kept it.

LightDM without a login screen was seen beside a real one (Debian 13), a host there connecting to each new
socket as it did then: of twenty of its starts four to six X servers began anew as they became ready, and at one
or two nobody could log in; of twenty without the host none. In this rig an Xwayland that nobody uses yet was
ready twice at each start or, with `-terminate`, ended. Beside the host that reads who is there it is ready
once, and runs on.

That reading took SDDM's X11 login screen for a desktop at first, seen beside a real one (LXQt on Ubuntu 26.04,
2026-12-24): its X server has no lock, and the host had neither name whenever nobody was logged in. In this rig
(`--only "login screens"`) an Xwayland with `-displayfd`, which the host is told is root's, had the same come
of it, after each of two logouts too. Now the host has both names beside it, a link asked of it opens, and no
desktop's portal is started for that; it lets go at each login; and one more of these, that this user started,
is a desktop's.

And read a second time to break it. One message as long as the bus takes any, twice, had ended the portal
for good; another held it for as long as its sender liked, by a socket that lingers as it is closed; and
twenty programs that asked at the host's own socket and read nothing had its main loop stand still for up to
41 seconds, and its memory grow by gigabytes a second. Now (`--only portal`, `--only flooded`): calls and
buses as above; with five callers whose sockets linger for an hour the next link is opened as ever, and the
host ends in time while those still wait; and twenty who ask in any of sixteen ways, for five seconds each,
leave the numbers above, a log of less than a hundred lines, and a host that answers the next. (Each program that the
rig starts has a bound to its memory since.) Two who call again and again at about the same moment are each
answered at once: what comes while the host asks the bus about somebody else had lain there till the next
call. At the host's end a device that does not hang up and a bus that stands still are waited for at once, not
one after the other. And where a second host of the same user's runs beside the first, with an application by
the name of one of the first's (`--only "another host"`), each says of its own alone that it runs: that one's
windows are nobody's at the first host, and so are its links. Once it has the name and has opened a link,
none of the threads for the portal, the notifications and the links wakes in 30 seconds in which nothing
happens (2026-12-24).

**[verified]** of the thread for sound, by the same cases: a real PipeWire 1.6.2, with the settings it
is installed with, had RTKit hear of the same two threads, with the same priorities and time limit,
where the host had the name and where nobody had it. (Its `pw-cat` asked for the limits alone: its own
thread starts when a session manager links it, and none was run, as it would open this computer's sound
cards.) RTKit's refusal came back as it was. A thread of another process's was refused, and one asked
for from a sandbox with process numbers of its own, without RTKit being asked. With RTKit silent,
whoever asked was told so after two seconds, and links and other calls were answered meanwhile. (While
the host still started `pw-dump` once a second, one of those asked at the moment in which a made-up desktop
logged in, and had the bus start that desktop's portal. It starts none any more.) Not tried: the real
RTKit, which gives a user logged in over ssh alone no such thread anyway.

## A host that does nothing sleeps -- 2026-12-25

The host's main loop looked at everything every 4 ms, for as long as the host ran: 250 wakes a second with nobody
attached and no window open, and up to 4 ms late at whatever did happen. It sleeps now until something does
(`crates/spatiand-host/src/wake.rs`): the applications' connections, the X server and the gamepad are sources of the
loop's own; whatever another thread has for it is put where the loop looks and then one bell is rung (a word of the
session, a question at the control socket, a link asked of the portal, the graph of the sound, a changed file, the end
of a program); and what is due at a known time -- a window's next picture, a retry, the end of a pairing -- is the time
until which it sleeps. What it says in its log every two seconds it says for as long as it does something, and once
after.

**A picture has a slot of its own, and the slots are those the window is woken by.** There was at most one picture in
each time of the display's, counted from the last picture: so one that came late once made each after it wait for as
long, for good. With a film that was 7 ms of the 12 that a picture took to be on the wire, and about ten of its 72 pictures
a second were not sent.

Measured with `tools/host-delays-e2e.py`, on deepmagpie, both builds by turns, twice 30 s each:

| | before | now |
|---|---|---|
| nobody attached: wakes of the main loop in 30 s | 7388, 7412 | 0, 0 |
| its time on a processor in 30 s, no window | 344, 273 ms | 0, 0 |
| the same with a still window | 1272, 1503 ms | 0, 0 |
| somebody attached, a still window | 394, 2172 ms | 47, 48 ms |
| a window's commit to its picture at the session, at rest: median (worst) | 9.8, 10.6 (18.4, 15.5) ms | 7.9, 8.0 (18.0, 14.8) ms |
| of that until the host's turn: median (worst) | 2.4, 2.4 (4.9, 5.2) ms | 0.4, 0.4 (1.1, 1.4) ms |
| the same with a film | 12.1, 12.7 (27.2, 19.9) ms | 4.9, 5.1 (42.2, 9.9) ms |
| until the host's turn | 7.7, 7.9 (13.1, 13.4) ms | 0.0, 0.0 (0.7, 0.6) ms |
| the session's input to the application, at rest | 3.1, 3.6 (31.5, 11.6) ms | 1.8, 1.6 (5.5, 8.4) ms |
| with a film | 4.2, 4.8 (12.7, 9.4) ms | 0.7, 0.8 (4.9, 6.1) ms |
| a film's pictures a second, of 72 | 63.6, 61.5 | 72.0, 72.0 |

(The one of 42 ms, of 8598, was taken by the host 0.7 ms after it was drawn at the most: what kept it came after that.)

What still wakes a host with somebody attached and nothing to show is the connection itself, once a second from either
end (`KEEPALIVE_MS`): nine or ten wakes of the network's threads a second, and
1.6 ms of a processor in each second. With nobody attached there is none.


## A session that does not take what it is sent -- 2027-01-01

What a host says to its session waits for the connection to have room, and nothing limited how much did: a device that
answered the link's keep-alives but read nothing had every picture, every sound and every message of its host's kept for
it, for as long as it stayed. (One that answers nothing is let go after 15 s.) Now each has a bound, in
`crates/spatiand-stream/src/unsent.rs`, which the side link, the Linux host and the Mac's host share:

- **what is told whole or not at all** -- windows, the clipboard, links, everything that is a `HostMessage` -- is never
  left out. Past 64 MiB with nothing taken for 15 s, or past 1 GiB, the session is let go (close code 3), as a side link
  is; its room comes back by itself and is told everything from the start;
- **pictures and sound** wait up to 4 MiB together, which is what the link itself keeps of them. Past that they are left
  out. A window that lost a picture so is sent no more until a whole one, and that is asked for as there is room again:
  one that stands still would otherwise have stayed as it was.

A long message (a pasted picture) and the pictures of the windows are written by the same task, so these wait while it is
written, as before; now those that do not fit are left out and a whole one follows, where all came at once afterwards.

## The computer stays awake while a device uses it -- 2027-01-01

Nobody touches a host's own keyboard while its windows are used from the glasses, so its desktop put it to sleep under
them. From the moment a session is let in until it has gone, whoever looks after an idle computer there is asked not to
(`crates/spatiand-host/src/awake.rs`), as the Mac's host asks its own system (`MacHost.stayAwake`):

| asked | for | what stays as it was |
|---|---|---|
| GNOME's session manager | "suspend"; "idle" where it is older than 50 and systemd is 257 or newer | the screen goes dark and locks ("idle": it stays lit); one's own Suspend, the lid, the button |
| `org.freedesktop.PowerManagement` (KDE, XFCE) | its `Inhibit` | the same, all of it |
| logind, where KDE is not | a lock for "idle", which its `IdleAction` waits for | the same |

Never a lock for "sleep": that is somebody's own Suspend refused. Each forgets what was asked as the connection ends that
asked it, so nothing is left behind by a host that ends in any way. What GNOME's login screen does by itself no program of
yours is asked about: [install-host.md](install-host.md), "Sleep".

## What real programs missed on a host -- 2027-01-01

Programs of GTK 3, Qt 6, Tk and SDL 2, by Wayland and by X11, and a page in Chrome, were used on a host as from the room,
each telling what it was told: `tools/host-programs-e2e.py`, which keeps a picture of every step and passes over a toolkit
that is not installed. What they missed, and have:

- **A menu that is larger than its window goes past its edge** (`beside.rs`), as the room's own applications' do and a Mac
  host's: it is placed by the room's rule (`crates/spatiand/src/popup_place.rs`, the file of both), the window's picture is
  as large as the two together, and `HostMessage::Part` says which part of it is the window. It was kept inside the window
  and cut off there. The picture still begins at the window's corner, so a place in it means the same with a menu and
  without, and it grows by 256 pixels at a time, for each size is an encoder of its own: the menu is at the session after
  20 to 45 ms, where one that fits is after 10.
- **The pointer looks as the application under it has it**: an I-beam over text, a hand over a link, the arrows of an edge
  that can be pulled (`pointer.rs`, `HostMessage::Cursor`), whether it is set by Wayland or by X11. What is dragged hangs
  from it, in the same picture. Where an application shows a plain arrow, or hides it, the room's own mark stays. None says
  that it does, so an arrow is known by being the arrow of a cursor theme that is installed
  (`crates/spatiand/src/pointer_picture.rs`, the room's file too: its own applications' pointers are drawn since then as
  well). `wp_cursor_shape` is not offered: it would name the shape, and the room would need pictures of its own for thirty
  of them.
- **A press in one X11 window is no longer one in the menu of another**: each has a place and a screen of its own on X's
  ([x11.md](x11.md)).
- **Every notch of a wheel counts in an X11 program**, the first after the pointer has come to it too ([x11.md](x11.md)).
- **A large picture copied in an X11 program can be pasted** outside of X11: it came with the four bytes before it by which
  X says how large it is (`third_party/smithay`, patch 0014; the room's as well). And it comes whole: what is handed over in
  parts ended after 65,536 bytes where a part was there before the last had been passed on (patch 0016, 2027-01-01).
- **An X server that ends** takes the clipboard of its programs with it, the next is told what is on it, and one is started
  again for an application that needs it, as in the room ([x11.md](x11.md)).

An old room is sent none of this but the pointer, which it passes over: what else it does not know it has not said that it
reads (`ClientMessage::Reads`, and `Want`'s `pieces`). An old host passes both over. The Mac's flat windows of a computer
could show a host's pointer since 2026-10-04, and no host had ever said one: they are sent the arrow as a picture too
(not tried on a Mac).

**Not built**: something dragged from a Wayland program into an X11 one or the other way round (the X server is told of no
drag but its own), or from one of a host's windows to another (the room keeps a held button in the window it went down in);
the title bar that GTK 3 draws by Wayland in a window that has one from the room (`org_kde_kwin_server_decoration` would
have it leave that out); an activation token for a window that another program opens; fractional scale; a program's wish
that the screen stays lit; pen and touchpad gestures. Middle-click paste was decided against on 2026-12-12.
