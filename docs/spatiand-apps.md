# Spatiand's own applications

The plan for Spatiand's first-party applications, as agreed on 2026-10-13, and at its end what
has been built of it. It is written so that a session which was not part of the discussion can build from
it (the look and words they share are in [look-and-feel.md](look-and-feel.md)): what was decided, what each application must do, what already exists to build on, what is
still open, and the order to build in.

## Context

On the Deck, Spatiand is the compositor and any Linux app is a window. On the Mac and the
Beam Pro it is a guest: Mac windows are captured and clicked by proxy, Android's are not
windows at all. So the everyday things done in the glasses — files, video, pictures, a
terminal — need applications that are Spatiand's own: drawn straight into the room, the same on
all three platforms, and aware of 2D versus two eyes. One day this set may be the seed of a
SpatiandOS; that is far off and not a goal here.

## Decided

| | |
|---|---|
| The apps | **SpatiShelf** (files), **SpatiReel** (video), **SpatiLoupe** (viewer), **SpatiQuill** (terminal). Each has its own icon from the start. |
| Where apps run | **Always local**, where the glasses are. Data is local too, or reached by the app's own means: Jellyfin/Emby/Vibrefy servers, rclone remotes, ssh typed in a terminal. A paired spatiand-host plays no part in the apps. |
| Launcher | A **"Spatiand" entry, always first** (not in alphabetical order), which opens to the list of Spatiand apps. The machines after it — this one by its name (darkphoenix, steamdeck) and each host (deepmagpie) — behave exactly as now. |
| Wire | The **cut-down Wayland subset** the compositor already implements on all three platforms (core, xdg-toplevel, one buffer extension per platform, `spatiand_xr_v1`), hidden behind one SDK crate. Apps never see Wayland. |
| UI | **The room's own look, grown into a toolkit**: the renderer that draws Settings, the launcher and cards becomes a small widget set, stereo-aware, text tuned for the glasses. |
| 2D ⇄ stereo | The SDK reports the mode as it changes (the Mac goes 2D when the glasses are unplugged). Flat UI is unaffected; content with depth switches between one eye and two, live. |
| Crash isolation | Each app is its own process. **Tabs are processes too**: every SpatiQuill tab and every SpatiShelf tab runs in its own process, so one crashing does not take the others. |
| Media engine | **FFmpeg + each platform's hardware decoder** (VAAPI, VideoToolbox, MediaCodec). Spatiand's own build of it (`third_party/ffmpeg/build.sh`, one version on all three), its https by the one BoringSSL that every program shares (the next row), with inside its libraries bzip2, and -- since 2026-12-03 -- **libjxl's decoder for JPEG XL pictures** (with Highway and Brotli; no encoder) and **dav1d for AV1 still pictures** (AVIF): until then a release opened no JPEG XL and no AVIF (its still path asks no hardware, and FFmpeg's own AV1 decoder decodes on nothing else), though a developer's machine with the system's FFmpeg did. **Films are not decoded by dav1d**: AV1 video is played where the hardware decodes it and nowhere else (the owner, 2026-10-22). FFmpeg names libdav1d first for AV1, so what plays video asks for FFmpeg's own decoder by its name, "av1" (`player::film_decoder`, spatiand-video's `decode::decoder_of`, SpatiMesh's `SpatiandVideoDecoder`); what makes one picture -- SpatiLoupe, a tile in SpatiShelf or SpatiReel (an AV1 film's too, which had none where the hardware did not decode it), a song's cover -- takes dav1d. An AVIF that is a sequence shows its first picture in SpatiLoupe, as before. **What is changed in FFmpeg itself is in `third_party/ffmpeg/patches/ffmpeg`**, a file for each change with its reason at its head: https on BoringSSL, and -- since 2026-12-28 -- two later changes of FFmpeg's own to its streaming playlists, without which 9.1 ends the whole program at a playlist whose last part cannot be had (`player.rs` asked for a connection for each part, `http_persistent=0`, until then), and -- since 2026-12-29 -- libavutil's random bytes from the kernel: on Linux it had a second copy of BoringSSL inside it for that one call, beside the one libavformat then had in it. A new patch reaches every platform by itself: `build.sh` names the patches in what it builds and builds again where they are others, and `crates/spatiand-ffmpeg` refuses to link one of Spatiand's without this tree's. |
| TLS and cryptography | **One BoringSSL, one file, for every Rust program and FFmpeg**: `libspatiand_boringssl_<commit>` (the owner, 2026-12-29: "My point using one library is not about size. But manageability, one source for all, fix one for all"). Until then each Rust program had aws-lc built into it and FFmpeg's libavformat a BoringSSL of its own. `third_party/boringssl/build.sh` makes it on every platform from the source of SpatiMesh's Chromium, so that a fix comes to all with a Chromium move and one command (`take-rust.sh`); every C name in it has a prefix, so that it meets neither the system's OpenSSL nor the BoringSSL that is built into SpatiMesh, which cannot be built on one outside it. rustls keeps the protocol, on BoringSSL's own provider for it; what that has not -- QUIC's packet keys -- is in `crates/spatiand-tls`, with the certificates' signatures it leaves out. A process ends if the system has no random numbers to give (BoringSSL's way; aws-lc's too). `tools/check-own-tls.sh` fails a package with a second one in it, `tools/old-and-new.py` holds a build against the last one on aws-lc: the link, adb's pairing, SpatiKey's vault and its network, both ways round. |
| Remote storage | **A storage service inside Spatiand** holds an rclone **fork, kept easy to rebase and linked in** (not a separate rclone driven from outside) and the list of remotes. Every app asks it for files; it also serves the WebDAV proxy for native apps. |
| No cache | **Nothing on disk.** Folder listings and thumbnails already fetched are held in memory while the app is open, with a refresh, and gone when it closes. File contents are always streamed from the remote. |
| SpatiReel's code | **The Vibrefy Rust port moves into the Spatiand repository** and becomes SpatiReel; Vibrefy is one server type among Jellyfin, Emby, DLNA and local. vibrefyApp keeps its Android app. |
| Viewer engine | **SpatiMesh's own PDF viewer** -- Chromium's, with its tools -- for PDF, inside SpatiLoupe's window (the room's web view; PDFium of SpatiLoupe's own until 2026-11-27); **our own small glTF PBR renderer** for 3D objects. |
| Beam Pro storage | All shared storage, through the "all files access" permission granted once. No root. |
| First app | **SpatiReel.** |
| Packaging | All apps ship inside Spatiand on each platform. SpatiWorld stays separate. |
| Android processes | **Bundled native executables**, shipped in the APK's library directory (as `lib<name>.so`) and started by the compositor, as on the Deck and the Mac: one way of starting an app everywhere, and a tab that crashes takes nothing with it. Android counts them as "phantom" child processes, so its monitor of those is to be switched off once over adb (no root). |

## Requirements per app

### SpatiReel — video
- Layouts: 2D, SBS and half-SBS, over-under and half-OU, VR180, VR360, VR180 SBS, and VR360
  stereo if a file ever turns up.
- Sources: **Vibrefy** (kept in step with the server; fix what the current app misses — random
  suggestions and the bugs around them), **Jellyfin** and **Emby** (both report play progress
  back), **local files**, **DLNA** browse and play (no progress saving).
- Servers are independent of any spatiand-host; several of any kind can be added.
- UI need not follow vibrefyApp: common and modern. Poster shape is **chosen from what the
  library or folder mostly has** (tall posters or 16:9 covers), not from the server type.
- Subtitles, text and image (PGS, VobSub), at a comfortable depth in 3D films.
- Surround beds placed in the room through Spatiand's HRTF, head-tracked.
- HDR10 and Dolby Vision's compatible layer tone-mapped for the glasses.
- Audio-track choice, playback speed, sync offsets for sound and subtitles.

### SpatiLoupe — media viewer
- Like Preview on a Mac: PDF, JPEG, PNG, HEIF, JPEG 2000, GLB, STL, 3MF, OBJ — any still media that is not
  video or audio.
- Markup, as Preview's: crop, words, a box, a circle, an arrow, on pictures, saved over the file
  (asked first) or as a copy beside it (2026-11-19; see below), with Chromium's pen, highlighter
  and eraser besides (2026-11-27). A PDF is shown, marked up and saved by SpatiMesh's viewer
  inside SpatiLoupe's window (2026-11-27).
- Stereo photographs (samples to come from the Beam Pro's album).
- 3D objects with textures and PBR, in true stereo in the 3D room and flat in 2D.

### SpatiQuill — terminal
- A full terminal emulator, drawn directly in Spatiand, running the platform's standard shell.
- Tabs, each its own process.
- A tab can be dragged out into a new window, into another SpatiQuill window, or along the bar
  to reorder.
- A program writes the clipboard only from the tab in use, and never reads it; a paste that a shell
  would run as it arrives is asked about first ("2026-12-29" below).

### SpatiShelf — file manager
- Works like Finder/Explorer, **with tabs, each its own process**.
- Opens a file with a Spatiand app or with a native app of the platform.
- rclone built in: a UI for configuring remotes, and remotes that feel local with no mounting
  step. Mounts are **virtual** — understood by Spatiand apps, not OS mounts.
- For native apps, a remote is reached through the **local WebDAV proxy**.

### Later / optional
- Browser: discussed after the others exist.
- Music player. A common Wi-Fi and Bluetooth manager.

## What already exists and should be reused

- **The in-process client path**: `crates/spatiand/src/remote/client.rs` (xdg toplevel +
  `spatiand_xr_v1`, zero-copy pictures), already run inside the compositor on the Mac and
  Android (`crates/spatiand-mac/src/mac/local.rs`). The SDK starts from this.
- **`spatiand_xr_v1`** (`crates/spatiand-proto/protocol/spatiand-xr-v1.xml`): eye layouts,
  equirect and projection layers, pose channel, idle fade.
- **The Vibrefy Rust port**, `/Users/paulus/Android/vibrefyApp/linux/crates/`: `vibrefy-media`
  (engine, mesh, layout, render, audio), `vibrefy-wl` (with `spatiand.rs`), `vibrefy-api`
  (client, progress, episodes, pairing), `vibrefy` (screens, tiles, nav).
- **The room's card and list renderer**: `spatiand-render::panel`, `crates/spatiand/src/scene.rs`,
  `crates/spatiand/src/menu.rs`, `spatiand-shell`.
- **The launcher's machine-first list** (`spatiand-shell` launcher; `local_apps()` per platform).
- **Per-window sound placement** (`spatiand-audio`), for SpatiReel's surround.

## Still open

1. The browser, the music player, the Wi-Fi/Bluetooth manager.
2. The icons: `assets/apps/*.svg` are stand-ins in the Spatiand icon's colours.

## Build order (for the session that builds)

1. `spatiand-app` SDK (window, input, GL, the 2D/stereo event, eye layouts) and the toolkit's
   first widgets (list, poster grid, tabs, text field, buttons).
2. The launcher's fixed "Spatiand" first entry and its list of apps.
3. SpatiReel on local files with every layout, from the Vibrefy port moved in.
4. Servers: Vibrefy, then Jellyfin and Emby with progress, then DLNA.
5. The storage service and SpatiShelf; then SpatiLoupe; then SpatiQuill.

## Verification

Each app runs unchanged on the Deck, the Mac (2D and glasses, switching live when the glasses
are unplugged) and the Beam Pro; snapshot pictures per screen; SpatiReel against real Vibrefy,
Jellyfin and Emby servers, a local file and a DLNA server, with progress checked on the server
afterwards.

The snapshot-room rigs (`tools/*-e2e.py`, `tools/host-clipboard-matrix.py`) keep their homes, profiles, films and
logs on disk through `tools/scratch_dir.py` (on deepmagpie `/media/shared/Linux/App/.scratch/<rig>`; `/tmp` there is
memory, kept for the model server since 2026-12-11); only their runtime folders and sockets stay in `/tmp`.

## Built so far (2026-10-13/14, branch `spatiand-apps`)

All five steps of the build order (step 5 is in its own section below). Steps 1 to 4: the SDK and toolkit, the launcher's entry, and SpatiReel with
local files and all four kinds of server. What each claim rests on is said, because most of it
has not been in front of anybody's eyes.

| | |
|---|---|
| `crates/spatiand-app` | The SDK: windows, input (keys through the compositor's keymap, with repeat), GL, eye layouts, layers, a window's shape apart from its picture's size (`wp_viewporter`), and `Mode` -- one picture or two -- as an event. `ui` is the room's look as widgets: list, poster grid, shelf (a row of tiles), tabs, text field (plain or secret), button; gradients and glows. `examples/gallery.rs` shows them. |
| `spatiand_xr_v1` version 6 | `display_mode` (flat / stereo), sent at bind and on change. |
| A picture without a copy | Mac: drawn into a *global* `IOSurface`, named by number in the window's placeholder (`spatiand_proto::handover`, `mac/remote_video.rs`). Deck: a texture exported as a dmabuf (`gl/linux.rs`). Beam Pro: the texture is an Android hardware buffer, sent through `zwp_linux_dmabuf_v1` as the Deck's dmabuf is and as SpatiMesh's Chromium sends its frames there -- the plane's file a socket the buffer went through, Spatiand's own modifier, each frame's fence down the same socket (`gl/android.rs`, `android/eglshim`); chosen when the room offers that modifier. Anywhere it fails the picture is read back and sent as `wl_shm`, said once in the application's log; `SPATIAND_APP_COPY=1` asks for that. *The Android handover compiles (`cargo ndk check`) and has not run on a phone: the Beam Pro was off the network the night it was written (2026-11-18).* |
| Launcher | `Level::Own`, the "Spatiand" bubble always first; `crates/spatiand/src/own.rs` lists the programs found beside the compositor (or in `SPATIAND_APPS_DIR`) and starts them. `mac/make-app.sh` puts SpatiReel in the bundle. On a Mac, Control-Option-W closes the window that has the keyboard. |
| `crates/spatiand-media` | `vibrefy-media` moved in (`layout`, `hints`, `audio`, `mesh`), and an engine on FFmpeg in place of libmpv: `player` (reader, picture, sound and subtitle threads; the sound's clock; seeking; track choice; speed; a lip-sync offset), `sound` (cpal on a Mac; a `pw-cat` of its own on Linux, its channels named so the room's sink places a 5.1 or 7.1.4 film's channels), `screen` (planes to colour in a shader, HDR10/HLG brought down to SDR, a view from inside a sphere), `subs` (ASS text, picture subtitles, `.srt`), `stretch` (speed without a change of pitch), `still` (one frame, for a tile). Pictures stay on the GPU with VideoToolbox, and with VAAPI for H.264. |
| `crates/vibrefy-api` | Moved in unchanged, from vibrefyApp's working tree at `254e043` plus its uncommitted changes. `vibrefy-wl` and the egui screens were not moved: the SDK and the toolkit replace them. |
| `crates/spatireel` | **Home**: what is part watched, from every source at once, each with its picture and whose it is; then the sources. **Sources** (`source/`): this machine's folders (up to the root; `.strm` pointers played; where each film was left is kept), Jellyfin and Emby (sign in by name and password; a token is kept, never the password; posters; `static` streams so nothing is transcoded; the server's own word for a 3D film's packing; play, progress and stop reported), Vibrefy (paired by code; browse; streams; progress), DLNA (found by SSDP; browsed; played; no place kept). **A film**: every layout; a menu for layout, sound track, subtitles, speed and sync; resumed where it was left. Tiles are posters or frames by what the folder's pictures mostly are. Lists and pictures are fetched on threads and held in memory only. What is kept is `~/.config/spatiand/spatireel.json`. |
| `tools/fake-jellyfin.py`, `fake-vibrefy.py`, `fake-dlna.py` | Stand-ins for the servers, to look at SpatiReel without one. |

**Signing in to Vibrefy through SpatiMesh (2026-11-23).** The pairing screen still shows the eight-digit code, for
a device that is signed in elsewhere; under it, where the server also gives a sign-in link for the same pairing
(`vibrefy_api::Client::request_pairing_link`, polled by its own key beside the code), it asks "Or sign in here, in
SpatiMesh. Whose profile?" with a drop-down of SpatiMesh's profiles, by name, and a "Sign in with SpatiMesh" button
beside it (2026-11-24; buttons, one a profile, before). **The profile is asked every time and never remembered** (the
owner: "keep offer profile selection. I can have more than 2 user with different content"): the drop-down starts on
"Choose a profile" at every pairing, and the button opens it until one is chosen. With one profile there is only the
button. The profiles are read from the shared data (`spatiand_app::browser::profiles`: name, colour and whether there
is a lock, nothing a profile holds), and the link is opened by the room (`spatiand_xr_v1.ask_system`,
`{"do": "open_link", "url", "profile"}` -- an address of the web, or since 2026-12-03 `file:` for a page kept as a
file, which is how SpatiShelf opens an HTML or MHTML file in SpatiMesh on every platform (`opening.rs`, `is_page`)
and not in the system's browser --, `crate::own::open_link`: SpatiMesh's own start with `--profile-directory`,
`--ask-profile-lock` and the address, on every platform; on the Deck through the launcher's own way of starting it,
so its sound has its place). **A locked profile is listed like any other, and nothing in SpatiReel says it is locked**
(the owner, 2026-11-24): SpatiMesh asks for its PIN or password itself, as for a new window of that profile from the
profile menu, and opens nothing if that is refused. That is patch 0033: a start that names a locked profile *and*
says it was chosen (`--ask-profile-lock`) is that profile's, behind its lock window; a start that only names one
still opens the unlocked profile used last (patch 0012), so nothing opens a locked profile by itself. A SpatiMesh
without patch 0033 opens the link in that other profile, so SpatiReel's drop-down and patch 0033 go to a machine
together. Chromium's copy of the protocol (`third_party/wayland-protocols/spatiand`) takes the new description of
`ask_system` at the 158 build: the request's shape did not change.

**Checked**, on an Intel Mac with the snapshot backend (`SPATIAND_CLIENT=... spatiand-mac`),
which runs the real compositor and the real application as two processes and draws one eye to
a PNG, driven by scripted clicks and keys:
the widgets; the launcher's levels; every layout, left eye and right; one-picture mode; the sky
at several headings; menus, seeking, pausing; the owner's own folders from `~/Movies` up to `/`
and a real twenty-minute film with far seeks; signing in to the stand-in Jellyfin by typing
into the form, and to the stand-in Emby; pairing with the stand-in Vibrefy; discovering,
browsing and playing from the stand-in DLNA server; each server being told where a film was
left, and the home screen then offering it; subtitles from an `.srt` in each eye of a 3D film
and from a film's own track; the place a film at 2x and 0.75x has got to. An HDR10 file made
from an ordinary picture comes out within a little of that picture. On deepmagpie (Linux,
Radeon): SpatiReel builds; one frame of an H.264 film decoded by VAAPI and drawn from its
dmabufs matches the same frame decoded in software. On the Deck, in a tree that is not the
session's: the compositor with the SDK's changes builds and the gallery draws through its
snapshot backend, pictures going over as dmabufs.

**Not checked**
* Anything on real glasses. The owner opened SpatiReel in the Mac room once, on the first
  build, and browsed (finding two crashes, since fixed); no film has been watched in glasses.
* **Any real server.** There is no Jellyfin, Emby, Vibrefy or DLNA server this session could
  reach; the stand-ins answer what the documentation says the real ones answer. Expect
  differences.
* Sound, by ear: lip-sync, the stretcher's quality, surround on the Deck (six named
  channels have been into a made-up PipeWire's sink, never into a Spatiand session's).
* SpatiReel on the Deck at all: built only on deepmagpie. Nothing is deployed to the Deck.
* Picture subtitles (PGS, VobSub) on a real disc's track: the code path has not had one.
* HEVC through VAAPI: ~~it is switched off on Linux~~, because one HEVC file (encoded by a
  Mac) hung deepmagpie's GPU decoder when given to VAAPI from the test tool, and the kernel
  reset the GPU. **On again since 2026-11-17**, with VP9 and AV1: see "2026-11-17: video
  decoded by the hardware" at the end.

**Not done yet**
* ~~The Mac without glasses~~: done 2026-10-17. In 2D mode the app starts the compositor for
  them and shows each window as a Mac window (docs/mac.md, "2D mode"); the mode is flat there.
  Unplugging the glasses still restarts the app, which ends the applications.
* ~~The Beam Pro~~: done. The programs and FFmpeg are in the APK (`android/build.sh`), MediaCodec
  decodes, windows go to the room as `AHardwareBuffer`s over a socket, the programs are found in the
  native library directory (`own.rs`, `native_library_dir`), and `android/setup.sh` switches the
  phantom-process monitor off.
* (Lifted 2026-11-18: subtitles are drawn into a film in the sky's own surface, see below.)
* Dolby Vision that has no HDR10-compatible layer (profile 5) is shown with the wrong colours.
* ~~Signing in to Vibrefy by any way but a code~~: done 2026-11-23, through SpatiMesh (above).
* ~~On a Mac the room does not yet place an application's sound at its window~~: it does (docs/mac.md,
  "Sound").
* The pose channel is in the SDK since 2026-11-17 ("the head, for an application that draws its own
  eyes" below); SpatiLoupe does not use it yet: its objects are drawn in stereo for an assumed window (1.3 m wide, 1.6 m away), not from the head's real place.

## Step 5, built 2026-10-14: the storage service, SpatiShelf, SpatiLoupe, SpatiQuill

| | |
|---|---|
| `storage/` (`spatiand-storage`) | Go (the toolchain pinned by the `toolchain` line in `storage/go.mod`, which `go` fetches on any machine), with **rclone v1.76 linked in as a library** (every backend). Remotes in Spatiand's own `~/.config/spatiand/rclone.conf`; the user's own rclone remotes are copied in only when asked ("From rclone"). Answers on 127.0.0.1 behind a token kept in `storage.token` beside the remotes: `/rc/<method>` is rclone's remote control (lists, copies, moves, deletes, `config/create` and its questions); `/dav/<remote>/...` is each remote as WebDAV, for streaming and for native applications. rclone's file cache is **off**: nothing is kept on disk. Where it is: `$XDG_RUNTIME_DIR/spatiand-storage.json` (with none: on the Mac in `$TMPDIR`, elsewhere in `/tmp/spatiand-storage-<uid>/`, made 0700 and used only while it is this user's alone; a file of anyone else's is never read for it). Started by the first application that wants it, detached; a second start finds the first. `storage/build.sh mac|linux|android` builds it from the Mac for all three (no cgo). *Upstream v1.76 as a Go module, not a fork: no patch has been needed; a `replace` line in `go.mod` makes it a fork the day one is.* |
| `crates/spatiand-storage` | Its Rust client. `remote:path` is a **virtual place** to every application; files stream by URL (FFmpeg) or are read into memory. |
| `crates/spatishelf` | **Every tab a process** (`spatishelf --tab`): it lists, makes pictures (images, film frames, HEIF; remote pictures read into memory) and copies. Sidebar of places (per platform; `/sdcard` places on Android) and remotes; tiles or a list; several chosen (click with Control/Shift, Space, Control-A); path bar; back, forward, up; type to jump, Control-F to filter; copy, cut, paste (local by itself, anything with a remote through rclone, as a job with a progress bar); rename, new folder, the trash (see "2026-11-15" below: each system's own, a Trash place, put back, empty; remotes delete after asking); a menu on the right button; open with SpatiLoupe, SpatiReel, SpatiQuill (folders) or any of the platform's applications ("Open with", 2026-11-15). **Add remote**: every kind rclone has, searchable, its main options as a form, then rclone's own questions one at a time (OAuth kinds open the browser and wait). "Other apps": the WebDAV address, name and password, and a button that mounts it in Finder (Mac) or opens it in the file manager (Linux). Since 2026-12-03 one process holds every window, a second start opens a window in it, and tabs are dragged along the bar, **off the window into a window of their own, or onto another SpatiShelf window**, as SpatiQuill's (see that day's section below). |
| `crates/spatiloupe` | Pictures by the `image` crate, and HEIF (a phone's tile grid put together), AVIF, JPEG 2000 and JPEG XL (libjxl's decoder inside Spatiand's FFmpeg, 2026-12-03) by FFmpeg; SVG by resvg; moving GIF, APNG, WebP; EXIF shown; zoom about the pointer, pan, rotate, a strip of the folder's other files, an info pane; controls on glass that fade. **Stereo photographs**: MPO pairs, side by side, crossed, over and under, told by name (`_sbs`, `.jps`...) or by the picture itself (the two halves' detail compared), squeezed pairs recognised by a film's shape; in the room each eye is given its view, flat the left one; the packing can be changed, eyes swapped, depth moved (`,` `.`). **PDF** by PDFium (`tools/fetch-pdfium.sh`, shipped beside the programs): pages down a column drawn at the size shown, search with the results marked, the outline *(so until 2026-11-27; since then SpatiMesh's viewer shows them inside SpatiLoupe's window, and PDFium is gone: "2026-11-27: SpatiLoupe's PDFs, shown by SpatiMesh's viewer" below)*. **glTF/GLB** by its own renderer: metallic-roughness PBR (base colour, metal-rough, normal, occlusion, emission, cut-out and see-through), lit by three lights and a studio sky, a soft shadow, 4x MSAA; in the room drawn for each eye with off-axis frusta; drag to turn, scroll to near. Remote files (`remote:path`) and folders open as local ones do. |
| `crates/spatiquill` | **Every tab a process** (`spatiquill --tab`) holding a pseudo-terminal and alacritty's emulator (`alacritty_terminal` 0.26), sending its screen to the window; one process holds every window, and a second start opens a window in it. Glyphs from the platform's monospaced face through cosmic-text into one atlas, the whole screen one draw: colour (16, 256, true), bold, italic, underline, emoji, wide CJK. Tabs named by the running program or the folder (looked at when the terminal's output stops, not on a timer: "2026-12-09: SpatiQuill after a hunt" below); dragged along the bar to reorder, **off the window into a window of its own, or onto another SpatiQuill window**. Copy and paste by keys, through the room's clipboard (see "SpatiQuill's copy and paste" below); scrollback with a marker; mouse to programs that ask for it; a crashed tab offers a new shell and the others go on. |
| SDK | `App::watch(fd)`: an application woken for its own files. `ui::look` (backdrop, rule, glass, chip) shared by all four. |
| Snapshot backend | `SPATIAND_STEPS`: clicks, drags (past the window's edge too), clicks through the room's own pointer under a trembling aim (`shaky:u,v,degrees,clicks`), scrolls, keys with modifiers (`rctrl` the right Control, which is how a Mac's Command reaches the clients), typed text, waits, `window:<title>`, `dump:<png>` of the window's own picture at any point, and `clipboard`, which logs what is on the room's clipboard -- how all of the above was driven. |
| Packaging | **Mac**: `mac/make-app.sh` puts all four, the storage service and PDFium in the bundle. **Deck**: all four build in the `holo` container; PDFium and the storage service are copied beside them. **Beam Pro**: `android/build.sh` builds FFmpeg 7.1 for Android (`android/ffmpeg/`, MediaCodec), the four as `lib<name>.so`, PDFium and the storage service into the APK; the compositor finds them in the APK's library folder and gives them `LD_LIBRARY_PATH`; `android/setup.sh` grants all-files access and switches the phantom-process monitor off. *(PDFium is in no package since 2026-11-27.)* |

**Checked** (Mac, snapshot backend with `SPATIAND_STEPS`, the real compositor and the
applications as their own processes): SpatiLoupe's folder grid, JPEG, HEIC, JPEG 2000, SVG,
GIF, a stereo pair to each eye and flat, zoom and pan, rotation, the info pane, a 36-megapixel
HEIC, PDF pages, search and its marks, three Khronos sample GLBs in both eyes, dragged and
zoomed, a remote's PDF and folder. SpatiQuill: zsh with colour, emoji and CJK, two and three
tabs, vim on the other screen, `kill -9` of one tab's process (the others went on), reorder,
tear-off into a window, a tab dropped onto another window, selection, scrollback.
SpatiShelf: home, tiles, list, menu, a remote (alias and WebDAV stand-ins) with pictures,
**a WebDAV remote added through the form** and browsed, the "other apps" pane, a file copied
from this machine to the remote by copy and paste in a second tab (it arrived); SpatiReel
playing a film from that remote by the WebDAV address SpatiShelf hands it. The storage
service by hand: remotes made, listed, range reads and PROPFIND over WebDAV, refused without
the token. The launcher's Spatiand bubble lists all four from the installed app.
**On the Deck** (snapshot backend, headless, outside the session): SpatiQuill with bash,
SpatiLoupe with a GLB in both eyes, HEIC and a PDF, SpatiShelf with pictures.

**Not checked**
* Anything in glasses, on any platform; sound by ear.
* **The Beam Pro at all**: it did not answer adb, so the APK is built and nothing in it has
  run. Unknowns there: the programs starting from the library folder, FFmpeg's MediaCodec,
  sound through cpal/oboe from a program with no Java, a pseudo-terminal under the app's uid,
  `/sdcard` with all-files access, HOME for the programs (the app's files folder).
* Stereo photographs from a real stereo camera or the Beam Pro's album: the pairs checked were
  made from an ordinary picture. The detection rule may need tuning on real ones.
* Any real cloud remote (Google Drive and the like, and their browser sign-in): only stand-ins.
  Native applications through the WebDAV folder (Finder's mount) were not tried.

**Not done yet**
* SpatiShelf: opening in Android's own applications.
* SpatiLoupe: Apple's spatial HEIC (two images in one file) shows its first eye only. (A
  glTF's own animation, its skinning with it, is played since 2026-12-17: see that day's section below.)
* SpatiLoupe opens **STL, 3MF and OBJ** (2026-12-08, `crates/spatiloupe/src/model/mesh.rs`), in the
  renderer its glTF is drawn by, both eyes in the room. STL binary or written; 3MF's objects,
  components and build with their placings, base materials and colour groups by triangle and corner,
  and models in several parts (the production extension, as Bambu Studio and Orca write); OBJ with
  polygons, its `.mtl` (colour, see-through, shine, a picture) and corner colours, files beside it
  only. Where a file gives no normals they are made: smooth below 40 degrees, sharp above. STL and
  3MF are turned from the bed's z-up to stand upright. Not read: a 3MF's textures, beam lattices,
  slices and booleans (drawn plain or left out); zips past 4 GB; more than 16 million triangles.
  Checked on deepmagpie in the snapshot room with Blender's STL and OBJ, seven of the 3MF
  consortium's samples and sixteen printer STLs of the owner's; not yet opened on a device.
* SpatiReel's own browsing of remotes (it opens what SpatiShelf hands it).

## 2026-10-27: SpatiShelf as a file manager; dragging between windows

**SpatiShelf.** Things are dragged onto a folder, a place along the side, a tab (which comes
forward when held over) or a step of the path: moved within a disk, copied to another disk or a
remote, Alt copying and Shift moving whatever. A band drawn from an empty part chooses what it
touches. A name is renamed where it is, as in Finder: a click on the name of the one thing
chosen, F2, or the menu; the name but its ending is chosen to be typed over. The right button's
menu is for what it is on (open in a new tab, paste into this folder, move to..., copy to...,
duplicate, rename, the trash, the path) or for the folder itself (new folder, paste, list or
tiles, sort, hidden files, SpatiQuill here), with icons and each one's keys; Control-click on a
Mac, the menu key, Shift-F10 and a press held still open it too. Sorting by name (numbers by
their value), kind, size or date, folders first; the list's heads sort.

**Dragging between windows, anywhere in the room.** An application starts a drag with what it
carries in as many forms as it likes and a picture (`App::start_drag`); the room draws the
picture on a card hanging from the pointer, a little in front of whatever window it is over, and
the window the ray is on hears it come, move and be let go of at the very point of it the ray
meets (`Event::DragEntered`, `DragMoved`, `Dropped`), says what it would do there
(`App::accept_drag`) and reads it (`App::drop_data`). SpatiShelf offers places (to another
SpatiShelf), `file:` addresses (to anything; a remote's by its WebDAV address) and text, and takes
them onto the folder under the point they are let go of; SpatiMesh takes files and links, opening
them in a new tab when let go of over its tabs and in the page when over the page. Checked in the
snapshot compositor: a file dragged from one SpatiShelf's window onto a folder in another's, and
from SpatiShelf onto SpatiMesh's tabs (Chromium's since 2026-11-10: the Rust window was removed;
`tools/spatiand-dnd-e2e.py` with `SPATIAND_CHROMIUM_BIN`). **A picture dragged out of a page**
(2026-11-24; the owner: "I drag an image from spatimesh... to the a folder in spatishelf the image
is not saved in the folder") comes as the file's own bytes with its name
(`application/octet-stream;name="..."`, Chromium's on Wayland) and its address on the web, not as a
file anywhere: SpatiShelf takes that form when nothing dragged is a file on this machine, reads it
when it is let go of and puts it in the folder under it by its name (numbered beside one of that
name; only the name's last part, never hidden), on a disk or a remote -- written to a folder of
its own in the temporary directory and moved from there as anything else is. Checked in the
snapshot compositor with the Deck's Chromium (`mesh-to-shelf` of the same script): saved byte for
byte. A link or text dragged out of a page is still not taken.

**Onto a Mac's own windows** (2026-11-24; the owner: "I drag files from spatishelf to any mac app in
the room, seem not function.... drag file from finder in the room to mac app also not work"). A Mac
application takes a drop only from the Mac's own drag, which goes where the Mac's own cursor is on
the Mac's own screen -- where its windows lie as they happen to, one over another, nothing like
where they hang in the room. The room now says which of the Mac's windows the pointer is over while
something is dragged (`crate::mac::dragged_over`, from `Pointer::motion`; `drag_let_go`):

- *One Mac window to another* (Finder to an application): the window pointed at is brought to the
  top on the Mac's screen and the Mac's cursor taken to the point of it pointed at, dragging
  (`RoomWindows.dragOver`). Over none of the Mac's windows the Mac's drag waits where it was and the
  room's pointer goes on by itself -- before, the cursor was sent to no place in the window pressed.
- *An application of the room's to a Mac window* (SpatiShelf to an application): the `file:`
  addresses of the room's drag are dragged there as the Mac's own (`MacDragOut`), copied or opened
  as the application takes files, never moved; the room's application hears that nothing took its
  drag. **A workaround, which the owner said yes to**: macOS lets a drag be begun only by a press
  in a window of the application's own, so a small unseen window is put under the cursor and a
  press posted into it. There is no proper way: macOS has no drag without a press. A remote's
  files (WebDAV addresses) are not dragged.

- *A Mac window to an application of the room's* (Finder to SpatiShelf; the owner, the same evening:
  "why not build? make it"): once a drag has left the window it began in, the app's side reads what
  macOS has on its drag pasteboard and tells the room the files (`sp_mac_drag`). Over a surface that
  is not the Mac's the room then offers them itself, as a drag of the room's own
  (smithay's `start_dnd`, `ServerDndGrabHandler` -- on the Mac only), `text/uri-list`, to be copied
  or moved as the application does with files of this machine's; the Mac's own drag waits. Let go of
  there, the Mac's own is called off (let go of over the unseen window, which takes nothing), so no
  Mac application is given the files too; back over a Mac window the room's drag ends and the Mac's
  goes on as above.

`Spatiand --selftest-drag` (it moves the Mac's real pointer) does all of it with two windows of its
own, a source and a target lying one over the other on the Mac's screen, and SpatiShelf in a folder
made for it; passed on littleotter: files of the room's let go of over the target arrive, taken away
again nothing arrives; a file dragged out of the source across the room onto the target arrives,
with the pointer moved as fingers move it and as a mouse does; a file dragged out of the source onto
SpatiShelf is in its folder, and the target given nothing. Not seen with Finder itself or on the
glasses; the room's part for SpatiShelf's own drag onto a Mac window (`state.dragging`, the files
read at the drag's start) is run only by the real thing. Not yet: a host's windows; anything but
files (text, a picture out of a Mac application).

## 2026-11-14: SpatiShelf's list opens folders where they are (Finder's list)

The owner: "in list view, folder/sub-folder can be expanded like Apple Finder, so manage file/move
file can be drag and drop in one window."

**Opening.** Each folder's line has a triangle at its left (drawn: `Icon::Disclose` and
`Icon::Disclosed` of the SDK, not a font's). A click on it opens the folder where it is: what it holds
comes under it, one step in (30 px), to any depth; the other columns stay where they are. Right opens
the folder at the cursor, Left closes it (or, from inside an opened folder, goes to that folder); a
double click or Enter still goes into a folder. Closing a folder with the cursor inside it brings the
cursor to the folder. What is open is kept per tab by each folder's whole place: a folder opened
inside one that is closed is open again when that one is; gone into a folder and back, what was open
there is open again (for this run of the window, not after a restart). The tiles open nothing.

**Listing** (`crates/spatishelf/src/tree.rs`, plain logic with its tests). A folder is listed only
when it is opened and on show (`ToTab::List`, answered by `FromTab::Contents`, on a thread of the
tab's so it does not hold up the rest): never ahead and never all the way down, which matters on a
remote. Until it comes a "Loading..." line stands under the folder; one that cannot be listed says
why in red ("Could not be listed: This folder may not be opened."); an empty one says "Empty".
Closing a folder forgets what was in it and stops waiting for a listing on its way (it is dropped when
it comes). When the folder on show is listed again (Control-R, or after anything is done to files)
every open folder on show is listed again too, the old lines staying until the new come, and the
cursor, the chosen things and the scroll stay where they were. Sorting (the heads, the menu) orders
each folder's things under it, folders first. The filter typed (Control-F) is for the folder's own
things; hidden files are hidden all the way down. "N items" counts the folder's own. Several can be
chosen across folders, as before (Control or Shift click, Space, Control-A, a band). Duplicate puts
each copy beside its own original. Pictures of pictures and films are made for the folder's own
things only; things in opened folders show their kind's mark.

**Dragging within the window** (a press on a line and a move of 7 px, as before: the room's pointer
on every platform, the Beam Pro's screen included). Onto a folder's line: into it, the line lit. Onto
a file (or a note) in an opened folder: into that folder, its line and everything under it lit. Onto
a file at the top, the space below the last line or the heads: into the folder on show, the pane lit
-- how something is brought up out of an opened folder. A closed folder held over for a second opens
(Finder's spring-loading). Near the top or foot of the pane it scrolls. Onto itself, into the folder
it is already in, or into a folder inside itself is not taken and says so at the pointer ("Not onto
itself", "Not into itself", "Already in Alpha"); of several from different folders, those already
where they are let go of stay. Moved within a disk; **copied** to another disk or remote, or with
**Alt or Control** held (Control as the file managers of Linux have it, Alt as Finder's Option); Shift
(Command on a Mac) moves whatever -- one rule on every platform, and the same rule as dragging onto
the side, a tab or the path. A move between two places of one remote is rclone's move; between
storages, as the menu's Move to and Copy to do. Escape or the right button calls a drag off. Dragging
out to other windows and applications is as it was (`App::start_drag`).

**Checked** in the snapshot room on Linux (deepmagpie, scratch HOME/XDG_*/`SPATIAND_APPS_CONFIG`, a
scratch tree): a folder and a folder in it opened, an empty one, one that may not be opened (the
pictures showed the triangles, the steps in and the columns in line); a file dragged from an opened
folder onto a closed folder's line (it sprang open; moved on disk, both folders' lines updated, all
else still open); onto its own folder and a folder into a folder in itself (not taken, said so,
nothing changed on disk); two chosen in different folders dragged onto a third (both moved); a file
copied into an opened folder with Control held during the drag (both copies on disk); a file dragged
out of an opened folder onto the empty space (moved up); Left and Right closing and opening again with
what had changed. With the storage service on an alias remote of a scratch folder: two folders opened
and a file dragged from one onto the other (moved there on disk). **Not checked**: in glasses, the
Beam Pro, the Mac, a real cloud remote (slow listings), a folder of thousands opened.

## 2026-11-15: SpatiShelf's trash, folders that keep themselves up to date, renaming with the pointer, Open with

The owner: "add trash in places, and allow to clear the trash. Trash mechanism is follow the operating
system. On deck/linux, If there is no trash mechanism then make it"; "Operating between windows. May
not update the other window ... something mechanism to auto refresh the folder. That being opened";
"Renaming file. The pointer is useless. Cannot select, cannot unselect ... I want the pointer still
useful"; "Open with Mac app, Or Android app or Deck app ... I wish I can select the application that
will be used to open."

**The trash** (`crates/spatishelf/src/trash.rs`, plain file work with its tests; `trash_mac.rs`).
"Trash" is the last of the places along the side, on every platform. It lists what is in the trash,
each by its own name, **from** where (its folder, `~` for home) and when it was **deleted**, as a
list or tiles, and its pictures; a folder in it opens where it is and is counted whole. Its menu: Put
back (to where it was; a folder it was in that has gone is made again; something there by its name
already, it comes back beside it numbered "a 2.txt"), Open, Open with, Copy, Move to / Copy to (moved
out, what the trash knew of it goes too), Delete for good. "Empty" in the head (and "Empty the
Trash..." in the menus of the pane and of its place) asks first: "Empty the Trash? All 5 items in it
(26 bytes) will be deleted for good. This cannot be undone." Delete and the menu's "Move to the
Trash" put things in it (a drop onto Trash too); **Shift-Delete** (Shift- or Option-Command-Backspace
on a Mac) and the menu's "Delete for good..." delete after asking, "This cannot be undone."; in the
trash, Delete is for good, after asking. Nothing is pasted into it and nothing in it is renamed.
- **Linux, the Deck**: the freedesktop.org Trash specification, which Dolphin and every Linux file
  manager follow, so that it is one trash both ways: `$XDG_DATA_HOME/Trash` (`~/.local/share/Trash`)
  with `files/` and `info/<name>.trashinfo` (Path URL-escaped, DeletionDate in local time); the name
  claimed by making its info file first (`O_EXCL`), numbered on a clash. Another disk's things go into
  that disk's own `$topdir/.Trash/$uid` (an administrator's, sticky, not a link) or `$topdir/.Trash-$uid`,
  made when first wanted -- the spec's own rule for a machine with no trash yet; a disk where neither
  can be made has its things copied into the home trash and taken off it. Every disk's trash is
  listed (from `/proc/self/mounts`; network disks left alone, a look at one gone away can hang).
  `directorysizes` is not written (a cache; readers check its dates).
- **Android, the Beam Pro**: Android has no trash for files (MediaStore's is for its own media), so
  SpatiShelf keeps one in the same format at the top of each storage volume,
  **`/storage/emulated/0/.Trash-spatiand`** (what `/sdcard` is) and `/storage/XXXX-XXXX/.Trash-spatiand`
  on a card: on the volume, so that putting something in it is a rename and not a copy; in shared
  storage, so that it outlives the app being installed again (the app's own folders do not); named
  for Spatiand rather than for the uid, which Android changes on a new install; hidden, with a
  `.nomedia`, so that the gallery does not show what is in it. Paths in its info files are from the
  volume's top, as the spec has a disk's.
- **The Mac**: Finder's Trash. Put there by `NSFileManager trashItemAtURL` (what Finder does, so
  Finder's Put Back works for it: the system writes Finder's record for it too), listed from
  `~/.Trash` and each `/Volumes/*/.Trashes/<uid>`, emptied by deleting what is in them. **Where each
  thing came from is read from the Trash's `.DS_Store`**, as Finder wrote it: `ptbL`, the folder from
  the top of the disk (`private/tmp/sstest/files/`; `/` for the home Trash, `/Volumes/<disk>` for a
  disk's), and `ptbN`, the thing's own name when the Trash renamed it ("a.txt 17-56-07-829.txt" is
  shown and put back as "a.txt"). The reader (`ds_store.rs`) is SpatiShelf's own, read-only, from the
  format's notes (the `Bud1` buddy allocator, its `DSDB` B-tree of records keyed by file name, a
  four-letter code and a typed value), defensive -- every length checked, no node twice, no deeper
  than the tree says -- and tested on every system (Finder's own file rebuilt byte for byte, a tree
  with inner nodes and every kind of value, every byte of a file damaged in turn). SpatiShelf's own
  memory (`~/.config/spatiand/local/spatishelf-trash.json`) is kept too and comes first: it is known
  before Finder's record is written, and has when the thing was put there; each memory now holds the
  thing's inode, so that something else later in the Trash by the name is not taken for it (older
  memories without one are still read). **After SpatiShelf puts back something Finder put there,
  Finder's record of it stays in the `.DS_Store`** (SpatiShelf never writes the file): Finder tolerates
  that -- a record of nothing is ignored, and the next thing by the name gets a new one -- and so does
  this reader, which only looks up what is in the Trash. macOS keeps `~/.Trash` from programs without
  Full Disk Access: then the Trash says so ("Allow Spatiand in System Settings, Privacy & Security,
  Full Disk Access") rather than looking empty. Checked in the snapshot room (littleotter): a scratch
  file trashed by the system's trash call from outside SpatiShelf (so only Finder's record knew it)
  shown "from /private/tmp/sstest/files" and put back; a second by the same name (renamed in the
  Trash) shown by its own name and put back as "zz-finder-test 2.txt" beside the first; one trashed
  by SpatiShelf put back from its memory. Not checked: a disk's `.Trashes` (no other disk on that Mac).
- **Remotes** have no trash here: Delete asks first, and says where it goes -- "It goes to Google
  Drive's own trash, not to this machine's Trash." for the kinds rclone deletes into their own trash
  by default (Drive, OneDrive, Box, pCloud, MEGA, Dropbox), "for good? This cannot be undone." for the
  others. A remote's things dropped onto Trash are not deleted (said so): only from their menu.

**Folders that keep themselves up to date** (`watch.rs`). The folder on show and every folder
opened in place in the list are watched, by the tab's process, through one mechanism on every
system, the `notify` crate (inotify on Linux and Android, FSEvents on the Mac), each folder by
itself; a change from anywhere -- another SpatiShelf window, another program, the trash -- lists it
again a quarter of a second after the last change of a burst, at most once a second while one goes
on, keeping the cursor, what is chosen, the scroll and what is open, as any listing again does;
pictures of what did not change stay (no flicker). Watches go when a folder is closed, goes off show
or the tab goes elsewhere. The Trash place watches every trash's `files` and `info`. A remote cannot
be watched: the remote folder on show is listed again **every 15 seconds** (not under a drag, a band
or a name being typed), and at once after SpatiShelf itself did anything to it, as before.

**Renaming with the pointer** -- in the SDK, so every application's text field has it
(`spatiand_app::ui::Field`): a click puts the caret there and lets go of what was chosen, a drag
chooses (either way), two clicks choose a word, three everything, Shift-click chooses from what was
chosen (or the caret) to there. The click is put at its character when the field is next drawn
(only the painter can measure text; the nearest boundary is found by halving, a few measurements
for any length). `Input::Press` and `Event::Button` carry the keys held as the button went
(`modifiers`), for Shift-click; every application's patterns were given `..`. In SpatiShelf a click
outside the field ends the rename and keeps the name typed, as Finder does, and the click does what
it does; Escape puts the name back. The fields of SpatiShelf's remote form, SpatiReel's sign-in,
SpatiKey, SpatiPal and SpatiLoupe's find have it too, since they hand the field all their input;
SpatiChoose's field is given keys only.

**Open with** (`openwith.rs`, the menu `opening.rs`). "Open with..." in a thing's menu lists the
applications of this machine that open its kind, with their icons and names: the one a double click
uses first, marked "default" -- what was chosen to always open the kind, else Spatiand's own
(SpatiLoupe, SpatiReel, SpatiQuill for folders), else the system's own choice -- then Spatiand's
own, then the system's (its default first); "Other..." (every application); "Always open .jpg files
with the one chosen" (on, the next one chosen is remembered for the kind, **on this machine only**:
`~/.config/spatiand/local/spatishelf-open-with.json`; a double click and Enter then use it); and,
when one is remembered, "Forget X for .jpg files". Several chosen are all opened with the one chosen.
- **Linux, the Deck**: the freedesktop way (`openwith_linux.rs`): the MIME type from shared-mime-info's
  `globs2` (heaviest, longest glob; a file it does not know is `text/plain` if it reads as text) and
  its parents (`subclasses`, `aliases`, `text/*` is `text/plain`); the desktop entries under
  `$XDG_DATA_HOME` and `$XDG_DATA_DIRS` **and Flatpak's exports** (`~/.local/share/flatpak/exports/share`,
  `/var/lib/flatpak/exports/share`, where the Deck's apps are) listing it, minus Terminal ones and our
  own (`X-Spatiand`), localised names; `mimeapps.list` in the spec's order for the default and the
  added and removed. Started by the entry's `Exec` line **as written**, its field codes given the files
  (`%f`/`%u` once a file, `%F`/`%U` all, `%i %c %k`; Flatpak's `@@u %U @@` kept, so the Flatpak gets the
  file through its portal), Chromium and Electron programs given Wayland as the room gives them.
  Icons from the icon theme the room reads (`spatiand_platform::icons`), then Flatpak's exported icons;
  SVG by resvg.
- **The Mac** (`openwith_mac.rs`): Launch Services through `NSWorkspace` --
  `URLsForApplicationsToOpenURL`, `URLForApplicationToOpenURL` for the default, `iconForFile` for the
  icon -- started with `open -a <app> <files>`; "Other..." is what is in /Applications,
  /Applications/Utilities, ~/Applications, /System/Applications(/Utilities). Remembered by the ending.
  The icon is **drawn at the size shown** (64 px): into an `NSBitmapImageRep` of that size (8 bits,
  RGBA, device RGB) through `NSGraphicsContext graphicsContextWithBitmapImageRep`, AppKit choosing
  the icon's own picture for it, on SpatiShelf's worker thread (none of these classes is main-thread-only;
  the context is that thread's own, pushed and popped on its per-thread stack; the `NSImage` is only
  read; an autorelease pool per icon). Not by its `TIFFRepresentation`, as first: that renders every
  size, the first 1024x1024 in 16-bit floats (Preview's: 74 MB, 32 pictures), which the `image` crate
  cannot read ("Unhandled TIFF sample format 3"), so no icon showed, at ~130 ms and tens of MB each.
  Kept per application in memory for the run and as PNGs in `~/.cache/spatishelf/app-icons`, named by
  the bundle's path and its `Info.plist`'s time (an update draws it again). Checked in the snapshot
  room (littleotter): the menu's nine with their icons; "Other..." with an empty cache, its 72 others
  drawn and kept in 0.31 s (about 4 ms an icon), the first screenful there 0.3 s after the click, and
  the last of the list (scrolled to with End) with theirs.
- **Android, the Beam Pro** (`openwith_android.rs`): only the APK's Java may ask the PackageManager,
  so the room is asked, over its protocol: **`spatiand_xr_v1.ask_system`** (version 11), JSON in, JSON
  written into a descriptor -- `openers`, `all_openers`, `open_with` (the protocol's description says
  what each answers). Elsewhere the room answers that the application asks the system itself. On the
  Beam Pro `Shell.askSystem` queries `ACTION_VIEW` for the type (`queryIntentActivities`, the default by
  `resolveActivity` unless that is the chooser), draws the icons into the cache, and for `open_with`
  grants the app the file's `content://id.prasetya.spatiand.files/<path>` address to read
  (`OpenFiles.java`, a read-only provider of shared storage and Spatiand's own folders, not exported);
  the room then opens the app **in the room as from the launcher**, its display started with
  `ACTION_VIEW` of that address (`ShellHelper.launch`, helper version 2), or, already open, hands it
  the file where it is. Added to Chromium's copy of the protocol too (patch 0020).
- **A remote's film or music**: to a player (Linux: an application whose entry lists a playlist's
  MIME type) in a playlist with its WebDAV address, written for it alone in
  `~/.cache/spatishelf/playlists` (0600), and so played as it is read. **The address itself is never
  given to a program** (the owner, 2027-01-01): it has the storage service's token in it, and a
  command line is for any user of the machine to read (`ps`); until then an application with `%u`/`%U`
  was started with it. SpatiMesh is given a page that leads there, the same way, from the runtime
  folder (`crates/spatiand-storage/src/handed.rs`); Finder is told the network folder's password on
  `osascript`'s standard input; a Linux file manager is given that folder's address without it, and
  asks for it -- it is on show in the window then.
- **Any other file of a remote's**, and always on the Mac and Android, is fetched first into
  `~/.cache/spatishelf/opened/<remote>/...` (a job of the tab's, with its progress) and that file is
  opened. For reading only (0400, since 2026-12-28): changed there it went nowhere, and was fetched
  over at the next opening.

**Also fixed on the way**: dates were written in Greenwich's hours ("Today 09:52" for a file made at
16:52 in Jakarta) -- now this machine's; a remote's dates written with their zone (a local disk's,
`+07:00`) were read as Greenwich's -- now with it. A thing's picture arriving after its folder was
listed again is put on the thing it is of (by its place, not its number).

**Checked** on deepmagpie in the snapshot room (`SPATIAND_BACKEND=snapshot`, scratch HOME, XDG_* and
`SPATIAND_APPS_CONFIG`, `SPATIAND_HMD=null SPATIAND_INPUT=off`), looking at each picture: Delete puts
a file in the home trash (`.trashinfo` as the spec has it); Shift-Delete asks and deletes; the Trash
place lists them with FROM and DELETED; Put back of a folder (back with what was in it) and of a file
whose folder had been deleted meanwhile (made again); two of one name (`notes 2.txt` in the trash,
both shown as `notes.txt`); Empty asks with the count and size and empties `files/` and `info/`. GLib
agrees: `gio trash` from a shell put a file where SpatiShelf listed it, and `gio trash --list` (gvfs, in
a private session bus) listed SpatiShelf's with their places. A file `gio trash`-ed from a shell
appeared in the Trash on show by itself. Two SpatiShelf windows (two processes) on Work and on
Work/Photos: a file dragged in the first into Photos showed in the second 1.5 s later; a file made by
a shell command showed in both, in the first inside Photos opened in place. With the storage service
on an alias remote: a file made in its folder showed by itself within the 15 s. Renaming: F2, a click
in the field (caret there, the choice let go of), a drag (chose "liday.jp"), a double click (chose
"jpeg"; `shaky:u,v,0,2`, as single steps are too slow apart to be a double click), Shift-click (from
the choice's far end), typing over it, a click outside (renamed on disk), Escape (not renamed). Open
with on Linux with made-up desktop entries (`%F`, `%u`, and a Flatpak-shaped `@@u %U @@` one in a
scratch `flatpak/exports`) and a scratch `mimeapps.list`: the menu with the default marked and an
entry's PNG icon, each started with the right arguments (`file://` addresses for `%U`, inside
`@@u ... @@`), "always" remembered and then used by Enter, "Other..." listing the machine's applications
with their theme icons; a remote's file given to a `%u` application as its WebDAV address (until 2027-01-01) and to a
`%F` one fetched first. Unit tests: the trash (escaping, info files, local times, clashes, restore to
a folder gone, purge, empty, sizes with links, a disk's trash and its copy, the shared `.Trash`'s
sticky rule, mounts, Android volumes), watching (bursts, which folder a change is news for, a real
inotify run: made, moved both ends, unwatched), the field (boundaries by halving, words, click,
drag, double and triple, Shift, a click and a drag that come whole before a draw), Open with (globs,
lineage, text sniffing, desktop entries, Exec field codes, a made-up machine's apps and defaults,
the menu's order, what is remembered). Built: `cargo build --release -p spatishelf`; the room and
every application that uses the SDK (`cargo check`); for Android with cargo-ndk (`spatiand-android`
and the apps; the Java with `javac` against android.jar, the manifest with aapt2); the Mac pieces
(`trash.rs`, `trash_mac.rs`, `openwith.rs`, `openwith_mac.rs`) type-checked for
`aarch64-apple-darwin` in a scratch crate with a stand-in for the SDK.

**Not checked**: anything in glasses; **the Mac at all** (Finder's trash and its Full Disk Access
question, Launch Services, `open -a`, the icons' TIFF; the rest of SpatiShelf and the room were not
compiled for macOS); **the Beam Pro at all** (the `.Trash-spatiand` trash, `ask_system` and
`Shell.askSystem`, the content provider, the helper's `ACTION_VIEW`, an app opening in the room
with a file, the room's apps window brought forward with a new file); Dolphin itself (GLib's
reading was checked, KDE's not); a disk's own `.Trash-$uid` on a real second disk (unit-tested on
scratch folders only); a real cloud remote's own trash; FSEvents (the Mac's watching); a folder
changing thousands of times a second.

## 2026-10-15: from the owner's first look

| | |
|---|---|
| Spatiand would not start again after the glasses were unplugged | Its single-instance lock was inherited by every program it started, and the storage service -- which outlives everything by design -- kept it. The lock is close-on-exec now, and the storage service is started holding nothing inherited. |
| Every Mac window came into the room at once | A hidden Mac window missing from one two-second scan was dropped, and found again as "new" (new windows come out at once). Now two scans running are needed, only a window number above any seen is new, and no more than two come out of their own accord a scan. *The input that stopped reaching Mac windows afterwards was not reproduced.* |
| SpatiReel's controls came back when the head moved | The pointer is cast from the head, so it crosses a window whenever the buddy looks about, and the application cannot tell. `spatiand_xr_v1` v7 adds `hands`: the room tells applications when a hand stirred (pad, mouse, button, key -- never the head). SpatiReel and SpatiLoupe wake their controls on that and on presses. |
| SpatiReel's sound bypassed the room | On the Mac and the Beam Pro an application of Spatiand's own now hands its sound to the session (`$XDG_RUNTIME_DIR/spatiand-sound`, `crates/spatiand/src/own.rs`), which places it at the window through the HRTF -- every channel of a 5.1 or 7.1 film -- with the window's own mute and volume. On the Deck it already went to the window's PipeWire sink. |
| Buttons were words | The room's icons (`spatiand_app::ui::Icon`), drawn for Spatiand, on every application's buttons, sidebars, tab bars and tiles. |
| SpatiShelf's Shift- and Control-click | Read from the keyboard's state at the click (`App::modifiers`), not from the last key event. |
| No rclone in SpatiShelf's words | Only in its About, with the licences. Its remotes were already its own list; "Import remotes" brings in the user's. |
| One folder for every application's settings | `~/.config/spatiand/apps` (shared) and `~/.config/spatiand/local` (this machine's alone: tokens, a device's name to a media server), files moved there from where they were. |
| Settings the same on every paired machine | `crates/spatiand-sync`: whenever a Spatiand is linked to a host (the Mac is both), they exchange what changed in `apps/`, newest version of each file winning, deletions remembered; so every machine ever linked to another ends with one set of settings. Spoken by the session (Deck, Mac, Beam Pro), the Linux `spatiand-host` and the Mac's own host. **Not run over a real link yet**: checked by tests (two machines converging, a deletion travelling, nothing outside the folder touched, the messages on the wire and as the Mac host's JSON) and built on the Mac and on deepmagpie; deepmagpie's running host is the old one until it is rebuilt and restarted. |

## 2026-10-16: from the owner's second look

| | |
|---|---|
| A new window came up anywhere | It was fanned out by how many were open. Now it opens in the middle of the view, nearer (by 0.3 m) than any window it would cover; with no room in front (1.3 m is the nearest), those windows are moved back instead (`WindowLayout::room_for_new`). This is also what made a tab torn out of SpatiQuill look as if its old window had gone. Since 2026-12-23 a window that closes gives back what its opening took (the owner: "give the distance back when the newest window closes"): the windows it moved back come forward by as much, whatever order windows close in, unless one has been moved or resized by hand since, or would then stand level with or pass another. A window that is the room -- a page's WebXR session, a game through the OpenXR runtime -- takes no place among the windows and moves none. |
| SpatiQuill: tmux's Ctrl-b did nothing; keys came twice | With Control held the SDK says no text, and the chord was sent as nothing; it is sent as its letter now, which the terminal turns into the control byte. The room's key repeat started after 200 ms, shorter than a Mac's; it is the Mac's own now (`SPATIAND_KEY_REPEAT`, set by the app from the system's). |
| SpatiReel: ten seconds back and on | Buttons either side of play/pause, with icons of their own. |
| SpatiReel used the whole line while paused | The player read 512 packets or 24 MB ahead; from a server that was seconds of the line flat out after every pause and seek, and for every film open. Now 4 s of film ahead, nothing more while paused, and a network connection holds 1 MB (`recv_buffer_size`). Measured against a server that counts what it sends: paused, it stops within a second. Nothing is kept on disk. |
| Two accounts on one Vibrefy server | Kept by address *and* account now, each a source of its own, named by whose it is. *The account in the owner's settings had been signed out by the server* (it says NotAuthenticated), so it has to be paired again. |
| No way to remove a server | Remove on the server's own page, pressed twice; Delete on its tile asks the same way. (Since 2026-11-18 the word is Forget and it asks a question: "Forget {name}? Its films are not touched".) |
| Two SpatiReels: heavy, stuttering, and the second lost from the HRTF | On the Mac and the Beam Pro an application's sound was paired with its windows by its id, so two SpatiReels wrote into one slot (the stutter) and the slot was aimed from one of the two windows. Each instance now gives its window id as `<id>@<process>`, which only the sound pairing sees (`State::instance_of`; everything else gets the plain id). And a film's picture is drawn no larger than the glasses show it (each eye at most 1920×1080): a 4K film was copied to the room at its own size every frame, per SpatiReel. |
| Sound drifting right after some films | The same shared slot: after a second film, both played from wherever the room aimed the slot, one of the two windows. |
| 5.1/7.1: back-left heard in the middle, sides and backs the same | The HRTF dataset and the whole chain were measured channel by channel (a click on each of FL…SR through placement, HRTF and mixer): exactly symmetric, right and left mirror images in level and timing, the channel order FFmpeg's. What made sides and backs alike was the plain stereo mixed in (35%), which puts a side and a back in the same ear: it is kept for the front channels only now, the room's channels heard through the head alone. Back-left in the middle was the shared slot above. **Needs the owner's ears.** |
| Local films kept as "continue watching" | Not any more: that is a server's. The old places are dropped from the settings file when it is next written. |
| SpatiLoupe: a PDF kept its shape when resized | It drew at a fixed size, which the room scaled. It draws at the size it is given now. A picture keeps its own shape inside the window, and around it the window is clear: `spatiand_xr_surface_v1.set_see_through` (v6) lets a window keep its alpha, which windows otherwise do not. |
| Pinching resized the window | `set_pinch_taken` (v6): a window that zooms its own content is sent `pinch` instead, and stays the size it is. SpatiLoupe zooms its picture, page or object. A `pinch:` step in the snapshot backend. **Over a page shown in a place of the window the pinch is that page's** (2026-12-23): a PDF in SpatiLoupe is in SpatiMesh's viewer, which zooms it by Wayland's own pinch; the Mac's and the phone's room asked the window around it first, SpatiLoupe took the pinch and had nothing to zoom ("can't zoom with pinch to zoom in my mac"). `xr::tell_window_pinch`; the PDF rig's `pinch` case. Not in the Mac's desktop mode, where a pinch reaches only a window that takes the room's own, so no page zooms by it there. **Pinched in, the PDF stays at a size until the fingers lift** (the owner on the Mac, 2026-12-24); zooming out is drawn as it goes. Chromium's: the viewer scales its last picture while a pinch zooms in and asks for no paint of it (`PdfViewWebPlugin::UpdateLayerTransform`); patch 0085 (2026-12-24) repaints it; built for Linux and the phone, not installed. The PDF rig's `pinchheld` case (`pinch:scale,0` keeps the fingers on and moving, `pinchend` lifts them) failed before it and passes with it; `scroll` shows a plain scroll still drawn. |
| SpatiLoupe: swiping sideways was hard, not smooth (2026-11-09) | Two causes. SpatiLoupe threw sideways movement away in the fitted view and switched pictures at once: now the picture follows the hand 1:1 with its neighbour coming in as its folder tile, and settles on it past a quarter of the way or thrown, back if not (`spatiloupe/src/swipe.rs`; keys, Home/End and the strip slide the same way). And the room's pad leans every gesture towards up and down, as a page wants: a sideways swipe waited 0.12 of the pad and, a little off level, went up and down, which SpatiLoupe reads as zoom. `set_scroll_free` (v10): over a window that moves both ways under the hand the pad sends both axes from the thumb's first movement, and the window chooses (`PadScroll::set_free`). Not yet felt on the Beam Pro or the Deck. |
| Escape on the contents closed the document | A held Escape repeated; repeats of Escape are no longer input to any Spatiand application's controls (SpatiQuill's terminal, which reads keys itself, still gets them). |
| Hot keys: o, p, PgUp, PgDn; hints | `o` or `O` for the contents, `p` to go to a page, PageUp and PageDown turn pages. Hints are keycaps now (`look::keys`, written `"[O] Contents  [P] Page"`), in SpatiLoupe and SpatiReel. |

Also: SpatiLoupe asked for a file that is not in its folder's list panicked; it says the file would not open now.

Checked on the Mac in the snapshot backend (window placement, tear-off, bandwidth, accounts and Remove against `tools/fake-vibrefy.py` -- which takes `FAKE_VIBREFY_ACCOUNT` now -- the skip buttons, a 4K film's size, a portrait picture seen through, a PDF's contents, page field and held Escape, a pinch). **Not checked**: two SpatiReels' sound on the live Mac backend (the snapshot backend has no own-sound slots), the Deck (asleep), the Beam Pro.

## 2026-10-19: a Vibrefy pairing runs out

A Vibrefy session lasts about four hours (the owner's estimate). When the server answers the JSON
face with its 401 -- the one answer that cannot be a network failure; a picture's or a stream's
"signed out" can be, and is not acted on -- SpatiReel lets that server go without asking: it is
taken out of `spatireel.json`, and home says it was signed out. Its address is kept
(`vibrefy_last`, with `vibrefy_lapsed`), so home shows a **Vibrefy · host / Signed out ·
reconnect** tile: Enter on it asks that server for a code at once, and approving the code on a
signed-in device is all that is left. Delete on the tile puts it away. "Add a server → Vibrefy"
also starts with the last address filled in. Removing a server on purpose keeps the address for
the form but offers no reconnect tile.

`tools/fake-vibrefy.py` with `FAKE_VIBREFY_SESSIONS=1` gives each client its own session, signs
in only by pairing, and loses every session when it is restarted -- which is how this was
checked in the snapshot backend: paired, server restarted, home showed the tile and the store
had dropped the account; Reconnect paired and opened the server; the prefill; Delete on the
tile; and the session ending while inside a server's folder (back home, with the message).

## 2026-10-20: films from a server fetched as a browser fetches them

The owner: SpatiReel (and the old Vibrefy app) stutter playing normally from Vibrefy over the
internet, where Chrome is smooth; pfSense shows Vibrefy pulling from Google Drive but its
upload to the player flat. Vibrefy's `/stream` (its source is in the owner's
`~/eclipse/Projects/Vibrefy`: `StreamBean`, `content/stream.jsp`, `HttpTool.pipeRange`) costs two
Drive API calls per request, then relays Drive to the player through an 8 KB buffer in 8 MB
Drive range requests one after another -- nothing reaches the player while each next Drive
request starts. FFmpeg's `http:` reads at the film's pace with only the reader's 4 s of packets
(and, since 2026-10-16, a 1 MB socket buffer) in hand, so the whole chain runs at the film's
bitrate and any Drive pause longer than that is a stall; a stalled connection is also what
Jetty's idle timeout eventually cuts. Chrome reads ahead much further, as fast as the line
goes.

`spatiand-media::fetch` now does what a browser does, for every `http(s)` film with a known
length that a server sends in parts: each place the demuxer reads from is fetched about 30 s
of the film ahead (8-64 MB) by one exact `Range: bytes=a-b` at a time, read at full speed to
its end, asked again when half has been read; held in memory only, 16 MB kept behind; a seek
cuts the request it leaves behind. The player hands FFmpeg a custom `AVIOContext` over it.
Playlists, servers that do not answer ranges, and options other than user agent, referer,
cookies and headers still go to FFmpeg's own protocols; `SPATIAND_MEDIA_FETCH=ffmpeg` puts
everything back on them.

Checked on the Mac with `examples/stream.rs` (plays a URL with nobody watching and counts
stalls) against a stand-in server with a shared line, a delay before each first byte and
outages: open, seek and steady play no worse than FFmpeg's own, few large requests, none
left stalled; and SpatiReel playing from `tools/fake-vibrefy.py`. **Not checked**: the real
Vibrefy over the internet -- the owner's ears and pfSense. A server-side improvement worth
having regardless: `pipeRange` could ask Drive for the next 8 MB while relaying this one.

## 2026-10-27: applications installed into Spatiand, by dropping them into the room

Asked for by the owner for SpatiQuake (Quake in the room, peprasetya/SpatiQuake): an application
that is not one Spatiand carries is listed with Spatiand's own, behind the Spatiand bubble, and is
installed by dragging its package into the room -- not by an AppImage or a terminal.

* **An installed application** is a folder `~/.local/share/spatiand/apps/<id>/` with
  `spatiand-app.toml` at its top: `id`, `name`, `exec` (the program, inside the folder), `args`,
  `icon` (PNG or SVG, inside the folder), `categories`, `kind` (`window` or `vr`), `version`.
  `spatiand-platform::installed` reads, lists, installs and removes them; a folder whose manifest
  does not read, whose program is missing, or whose name is not its id is left out (and logged).
* **A package** is that folder as a gzipped tar, `.spatiapp`, the manifest at the top or inside one
  top folder. Installing unpacks it beside the others, checks the manifest and the program, makes
  the program executable, and puts it in place with one rename -- an earlier version of the same id
  is moved aside first and removed after, so the launcher never sees half of one. The unpacking is
  the `tar` crate's (`..` and absolute paths refused).
* **The launcher** (`own.rs`): Spatiand's own, then the installed ones by name. Read again each time
  the launcher opens and after an install, so one installed or removed meanwhile is there. An
  installed one is started as any program is (the X server named, the virtual pad the only
  controller); a `vr` one is told where Spatiand's OpenXR runtime is if the session has not said.
* **Dropping into the room** (`install.rs`, `ClientDndGrabHandler` in `state.rs`): when a window
  starts a drag that offers `text/uri-list`, Spatiand asks the source for it at once -- a drop on
  nothing cancels the source before the compositor hears of the drop, and a cancelled source
  answers nothing. A drag let go of over the room (no window under the pointer) with a
  `.spatiapp` in it: the package is read on a thread, and the notice card under the status bar
  asks "Install SpatiQuake 1.2? Press here to install it." Pressing the card (the right trigger's
  ray, as any press) installs it on a thread, and the card says it is installed and where to find
  it. An offer not taken goes after half a minute.
* **From a terminal**: `spatiand --install FILE` (a package or a folder), `--uninstall ID`,
  `--list-apps`.
* **The snapshot harness** draws the notice card, and has two more steps: `roomup` (the pointer
  off every window and the left button let go there: a drop onto the room) and `notice` (press
  the card).

**Checked**, in a container with no GPU (the snapshot backend in software): a GTK window as the
drag source (`gtk_drag_source_add_uri_targets`, one `file://` address), dragged out past its edge
and let go on the room -- GTK began the drag, was asked for the data, and Spatiand offered
"Install SpatiQuake test?" on the card; with `notice` after it, SpatiQuake was installed and the
card said so; `SPATIAND_VIEW=launcher SPATIAND_VIEW_PAGE=own` then showed it behind the Spatiand
bubble with its icon. Unit tests for the package rules (good package, one top folder, a second
install replacing the first, seven kinds of wrong package refused leaving nothing behind) and the
`text/uri-list` reading.

**On every platform** (2026-11-17): the card and its press were the Deck's frame loop's alone; the
Mac's and the Beam Pro's (`crates/spatiand-android/src/android/backend.rs`) show and take them the
same way now. On the Mac a package is installed as on the Deck (its program must be a Mac
program). On the Beam Pro it is read and named, and the card says it cannot be installed: an app's
own files may not be run on Android 10 and later, and the programs Spatiand runs there are the
ones inside its APK. What would make it possible is the shell helper running such a program
(its uid may run files under /data/local/tmp) with a way into the room's socket, and packages
built for Android's libc -- not done.

**Not done**: SpatiShelf drags files as `text/uri-list` (since the drag and drop between windows
landed on master), so a `.spatiapp` dragged out of it onto the room should be offered the same way;
that was merged, not tried. A drag from an X11 application (Xwayland) is not bridged. There is no way to remove an installed application in the room yet
(`spatiand --uninstall`). Not tried on the Deck.

## On the Deck's desktop, without the room

`tools/install-desktop-apps.sh [folder with the programs]` lists SpatiShelf, SpatiReel, SpatiLoupe,
SpatiQuill, SpatiPal, SpatiKey and SpatiMesh under a **Spatiand** category of Plasma's menu. They are
the same programs, ordinary Wayland windows of KWin: with no `spatiand_xr_v1` the SDK is in
`Mode::Flat`, asks the desktop for a title bar (`zxdg_decoration_manager_v1`) and its pointer
(`wp_cursor_shape_v1`). The room's launcher skips the entries' `X-Spatiand` category, as it has these
behind its own bubble.

`spatiand --spatikey-service` holds SpatiKey's socket on the desktop, started at login by an autostart
entry, and ends when the desktop's compositor does, leaving the socket to the room. Asking for a
finger on the Mac shows as a desktop notification, which stays its few seconds after the finger.

`spatiand --dictation-service` is dictation on the desktop, switched by the menu's Dictation entry
(`crates/spatiand/src/desktop_dictation.rs`, `docs/ai-integrations.md`); what it hears reaches a
text field as said through `spatiand --input-method`, Plasma's input method, which KWin runs when
its settings name it (`input_method.rs`; set by the script only where no other is chosen).

What needs the room and is not there: stereo and the room's sound placement, typing into another
window from SpatiKey, SpatiPal's microphone and reading of windows, and the
settings and device-list sync the room runs (a program reads what was last synced). Only the Deck's
tree is covered: a release folder does not carry these programs yet.

## 2026-11-14: SpatiQuill's copy and paste

The owner: "use the cmd/ctrl c / v for copy paste, instead of select for auto copy or right click
for paste." Selecting no longer copies, and the right button no longer pastes. Copies go onto the
**room's clipboard** through the SDK (`App::copy_text`, `wl_data_device`), as every other Spatiand
application's do, so a Mac's pasteboard and a host's clipboard have them too; SpatiQuill no longer
runs `pbcopy`/`wl-copy`/`wl-paste`, and `SPATIQUILL_CLIPBOARD` is gone.

| Keys | Something selected | Nothing selected |
|---|---|---|
| Control-C (left Control) | copies, and the selection goes | the interrupt, as ever |
| Control-V (left Control) | pastes; to a full-screen program (the other screen: vim, nano, less) it is the program's Control-V | the same |
| Control-Shift-C | copies, the selection stays | nothing |
| Control-Shift-V | pastes | pastes |
| Right Control-C (Command-C on a Mac) | copies, the selection stays | nothing: never an interrupt |
| Right Control-V (Command-V on a Mac) | pastes, even into a full-screen program | pastes |

* **The two Controls**: the Mac's room hands either Command key to its clients as the right Control
  (evdev 97, `crates/spatiand-mac/src/mac/ffi.rs`), so SpatiQuill tells them apart by that key's
  press and release (`keys::RIGHT_CONTROL`, `keys::clip`), with nothing of the platform in it. On a
  Deck's or phone's keyboard the right Control is a Control whose C and V are copy and paste only:
  its C copies a selection as the left one does, and with nothing selected does nothing -- the
  left Control-C interrupts. Its other chords (Control-D, -R, tmux's -B) are the program's still.
  Its other Command-like shortcuts (T, W, N) were not changed: Control-Shift or a logo key still.
* **A literal Control-V** on the main screen (readline's quoted-insert) is not sent: Control-V
  pastes there. Readline has quoted-insert on Control-Q too, which reaches it once the terminal's
  flow control is off (`stty -ixon`); on the other screen Control-V is the program's. A literal
  Control-C with something selected is a second Control-C (the first copied and cleared it).
* Pastes are bracketed when the program asked for it (`keys::paste_bytes`; Escapes taken out), and
  bring the view down to the prompt. (Where it did not, a paste with a line end is asked about
  since 2026-12-29: below.) Whether something is selected is the tab's to say: Control-C
  goes to the tab as a key marked `copy_first`, and the tab copies or sends the key. Control, Shift
  or Command pressed on their own send nothing and no longer clear the selection (pressing Control
  for Control-C cleared what it was to copy).
* **The right button** opens a menu over a program that has not asked for the mouse: Copy (when
  something is selected), Paste, Select all (the history and the screen, to its last written line).
  A program that asked for the mouse gets the right button, as before. A double click selects a
  word and copies nothing.

**Checked** on deepmagpie in the snapshot room (`SPATIAND_BACKEND=snapshot`, a scratch home, bash),
with a raw-mode reader logging every byte the terminal sent and the new `clipboard` step: a drag
selected and copied nothing; Control-C copied it, sent nothing and cleared it; a second Control-C
sent 0x03; `sleep 100` was interrupted; Control-V pasted at bash's prompt (bracketed) and into `cat`;
bracketed paste around the text for a program that asked; on the other screen Control-V sent 0x16
and right Control-V and Control-Shift-V pasted; right Control-C copied with a selection (kept) and
sent nothing without one; Control-Shift-C/V; the right button opened the menu and pasted nothing,
its Copy, Paste and Select all did theirs; a program asking for the mouse got the right button as
SGR reports. **Not checked**: Command on a real Mac (the room's mapping is unit-tested there, not
driven here), the Beam Pro.

## 2026-11-16: new tab, close tab and quit, in every Spatiand app

The owner: "SpatiQuill... add cmd/ctrl T and W for new tab and close tab. and cmd/ctrl-Q to quit for
all spatiand-app". The same code on the Deck, other Linux, the Beam Pro and the Mac; Command is the
right Control there (evdev 97, as the Mac's room hands it to its clients), and on a Deck's or phone's
keyboard the right Control is that Command.

**In the SDK, once** (`crates/spatiand-app`): `Modifiers::command` -- Control held by the right
Control key -- is tracked by the SDK's keyboard (its press and release, `wl_keyboard.enter`'s keys,
cleared on leave), so an application no longer follows key 97 itself. **Quitting is the SDK's**:
`keys::quits` turns the chord into `Event::Quit { window }`, which comes instead of the key and is
not repeated when held:

| Keys | Quits |
|---|---|
| Command-Q (right Control-Q), logo-Q | always |
| Control-Q (left Control) | yes, unless the application keeps it (`App::keep_control_q`) |
| Control-Shift-Q | always |
| anything with Alt | never |

Each application says what quitting is for it (all its windows and tabs go; it asks first where
something would be lost). The question is the SDK's `ui::Confirm`: a pane over the dimmed window,
Return answers the lit button (the yes, to begin with), Escape is no, the arrows and Tab go between
them, the pointer presses either; Space does nothing (a space typed on into a terminal as the
question appeared was a yes). Another Quit or close while it is up is ignored.

| Application | Quit (and the window's close, the same) |
|---|---|
| SpatiQuill | Command-Q and Control-Shift-Q (its left Control-Q is the program's: XON, readline's quoted-insert). All windows and tabs; asks when a program runs in any tab |
| SpatiShelf | all its tabs (each a process) go; asks when a copy, move, deletion, trash or download is not done ("A copy is still going, and quitting stops it part way") |
| SpatiKey | locked and closed (the session ended with the service, as the window's close did); asks when the editor holds changes not saved |
| SpatiPal | its window closes; switched on as the room's assistant, the process stays, listening, as when its window is closed -- quitting the assistant is switching it off in its settings. Off, it ends |
| SpatiReel | ends; a film playing keeps its place first, as on closing |
| SpatiLoupe | ends |
| the chooser (`spatiand-choose`) | Quit is Cancel |

**New tab and close tab** (`crates/spatiquill/src/keys.rs`, `keys::tab_chord`):

| Keys | SpatiQuill |
|---|---|
| Command-T (right Control-T), Control-Shift-T, logo-T | a new tab, always |
| Control-T (left Control) | a new tab at a shell's prompt and whatever runs on the main screen; a full-screen program (the other screen: nano's ^T, vim's tag stack) gets its Control-T, as it gets Control-V |
| Command-W, Control-Shift-W, logo-W | closes the tab, always |
| Control-W (left Control) | **the program's**: the shell's word rubout (0x17), used all the time; never closes a tab |
| anything with Alt | the program's |

The left Control-T was taken for a new tab, as asked, and costs readline's transpose-chars and fzf's
Control-T file finder at a prompt; inside full-screen programs it stays theirs. Closing a tab -- by
key or by its close mark -- with a program running in it beyond the idle shell asks first, as
Terminal on a Mac does ("Close this tab? sleep is still running in it, and closing the tab ends
it."); so does closing a window (the room's close) whose tabs run programs, and quitting. What counts
is found from the processes under the tab's shell (`proc::running`: `/proc` on Linux and Android,
`proc_listchildpids` on the Mac, where `login` stands between the tab and the shell): any child of
the shell, or the shell replaced by a program (`exec`); a tmux or screen client and powerlevel10k's
`gitstatusd` do not count (the session goes on without them). A question about a tab whose shell
then exits goes with it. The last tab closed closes the window, and the last window SpatiQuill.

SpatiShelf had Control-T and Control-W already (either Control, so Command too; its keys are no
program's). Now Control-W asks when a job is still going in that tab, and on the last tab closes the
window -- SpatiShelf -- with the quit's question, as Finder's Command-W does. Its questions (delete,
empty the trash, forget a remote, and these) are the SDK's `Confirm` now: one look in every app.
SpatiShelf counts an operation as unfinished from when it is asked, before its first word of how far
it is, until the tab says it is done.

**Checked** on deepmagpie in the snapshot room (scratch HOME, XDG_* and `SPATIAND_APPS_CONFIG`,
`SPATIAND_HMD=null SPATIAND_INPUT=off`; every picture looked at): SpatiQuill -- Control-T,
Command-T, Control-Shift-T made four tabs, Control-W did not close one, Command-W and
Control-Shift-W closed two; `echo hello world` and Control-W at bash's prompt ran `echo hello`; a
raw-mode reader on the main screen got 0x17 for Control-W and 0x11 for Control-Q, and on the other
screen 0x14 for Control-T as well; Command-T opened a tab over it; an idle tab closed without asking;
with `sleep 100` running Command-W asked, Escape kept it, the close mark asked, Control-Shift-W and
Return closed it and, the last tab, the window and SpatiQuill, with no `sleep` left; Command-Q and
Control-Shift-Q asked with `sleep` running in another tab, Return quit; idle, Command-Q and
Control-Shift-Q quit at once and the left Control-Q did nothing. SpatiShelf -- Control-T, Command-T,
Control-W, Command-W; Control-Q and Command-Q quit; a copy held open (from a FIFO) made Control-Q ask
"A copy is still going", Control-W on its tab ask "Close this tab?" (an idle tab beside it closed
without asking), and Command-W on it as the last tab ask the quit's question; Return quit.
SpatiLoupe, SpatiReel, SpatiPal (assistant off) -- Control-Q and Command-Q each quit; SpatiPal
switched on -- Command-Q closed the window and the process stayed until the room went. SpatiKey
(`--demo`) -- in a new login with a title typed, Control-Q asked, Escape went back to the editor as
it was, Command-Q and Return quit; with nothing typed Command-Q quit at once. The chooser --
Control-Q and Command-Q each cancelled (exit status 1). **Not checked**: Command on a real Mac and
the Beam Pro (the same code; the apps type-checked for Android, SpatiQuill -- whose `proc_listchildpids`
is the Mac's own -- for aarch64-apple-darwin), a real copy of a large file (the FIFO stands in for one), SpatiKey
against the real service (the demo stand-in answers `close`).

## 2026-12-09: SpatiQuill after a hunt -- nothing a program writes ends it, a paste runs nothing, and an idle terminal sleeps

A hunt through SpatiQuill (read only, each finding with a probe) and what was done about each.

**A string too long for the room.** A Wayland message is 4096 bytes at most: the room's server
(smithay's, wayland-backend's own) reads into a buffer of that size and drops a client that sends
more. A program's window title is as long as it likes (`printf '\033]0;%s\007'` with 5000 bytes), it
went whole into `xdg_toplevel.set_title`, and SpatiQuill was dropped: every tab closed. Now:

- the SDK (`crates/spatiand-app/src/wire.rs`) cuts a title and an application's name at 1024 bytes,
  between two characters, and tells the room a title only when it is another;
- what means nothing cut short is not sent when it is over 4000 bytes, and said in the log:
  `App::embed_send`, `App::post_to_host`, a sound key, a dragged form's name (offered, accepted or
  asked for). `App::ask_system` (and so `open_link`, `show_page`, `notify`, `open_own`) and
  `App::room_ask` answer with an error instead ("That is too long to ask the room.") -- a link of
  four thousand bytes is not opened, where it ended the application. *The proper way for those is the
  one `describe` already has -- the text written to a pipe, not put in the request -- which is a
  change to `spatiand_xr_v1` and to every client's copy of it; not made here.*
- a tab passes on 256 characters of a program's title at most (`tab.rs`, `title_kept`).

**A paste.** A program that asked for bracketed paste gets the text between the brackets with every
Escape taken out, as before, and now every Control-C: the terminal's driver made an interrupt of one,
bash's line editor dropped the paste, and the lines after it in the paste were run as typed. Also
left out are the other bytes the driver itself acts on **as it is set at that moment**
(`proc::acted_on`, read off the terminal with `tcgetattr` for each paste): quit and suspend while it
makes signals, stop and start while it does flow control, a Mac's second suspend -- or whatever
`stty` has made them. Left in: every other control character (a form feed in a source file is
pasted), and everything in a paste that is not bracketed, which is typing and always was. A dropped
file's path goes the same way. (Since 2026-12-29 a paste that is typing is asked about first where a
line of it would run, and a control character in a dropped file's name is written out: below.)

**Nothing in the background** (the owner, 2026-12-08: "I just do not like something run in
background").

| | Before | Now |
|---|---|---|
| A tab's loop | waited on the terminal with a 50 ms timeout and looked at the window's side in between: a key waited up to 50 ms, an idle tab woke 20 times a second | one channel for the window's asking and the terminal's saying (`tab.rs`, `Heard`); waits with no timeout unless a screen is owed (8 ms) or a look is due |
| What runs in a tab, and where (the tab's name, dictation's folder) | read from `/proc` (libproc on a Mac) every second | one look 200 ms after the terminal's output stops -- a prompt follows every `cd` and every program's end -- one 250 ms after Return is sent (a program that never stops writing), and one when the window is asked what it shows (`ToTab::Look`) |
| The window's loop | woke every 265 ms with a window focused, every second without -- with the cursor hidden, scrolled away or the tab stopped too | waits until something is due (`Quill::next_due`): the next turn of a blink, only for a focused window whose tab shows a cursor; a press held for the menu; a bell's mark (3 s) or a "would not start" note (8 s) going out; a tab let go of. Otherwise with no timeout of its own |
| A pointer moving over the window | drew the window again for every motion (in the room the pointer is the head's, and moves all the while) | draws again when what it is over changes, while a tab or a selection is dragged, or under a menu or a question |

The SDK's own `App::wait` woke every application once a second (it read the look and the AI
settings then); since the same day it does not, and SpatiQuill's window sleeps as its tabs do: see
"every application sleeps" below.

**The names in the folder, for dictation,** are read by the tab's process at each of its looks, on a
thread of their own (150 at most, none hidden, of the folder's first 4096 entries), and sent with the
folder (`FromTab::Folder`); the window answers `describe` from what it was last told. It read the
folder itself at each `describe`, on the thread that draws every window: a shell in a mount that had
stopped answering froze all of SpatiQuill. The home folder is said as `~` by whole names
(`/home/deck2/x` was said as `~2/x`).

**Glyphs.** The atlas (2048 by 2048) filling in the middle of a screen was started again there, and
the glyphs already laid for that screen drew as blanks or as other characters until the next output.
The screen is now laid again from the start, once. How much it holds, measured: at the size text
starts at (24 px) some 10,000 CJK characters (16 by 22 each) or 4,800 emoji in colour (the font's
bitmap comes from swash already at the text's size, 29 by 28 -- not at its own 136); at the largest
(64 px) some 1,200 CJK characters or 650 emoji. A screen holds far fewer at either size, so one more
laying always has room; the bitmaps are not stored smaller.

**Shells.** A tab whose shell is not one of the known names (xonsh, elvish, pwsh) is a shell all the
same: `$SHELL`'s name, or the account's (`proc::own_shell`). Every close asked "xonsh is still
running", and the tab was named after the shell. `csh` and `ash` are known by name.

**A panic in the emulator's thread** (alacritty's, which reads the terminal) ended that thread alone:
the tab stayed on show as if it ran, and heard no key. The thread is now waited for, and its end --
by a panic, or because the terminal could no longer be read -- ends the tab's process, which the
window shows as a tab that stopped, with Enter for a new shell.

**Tried on deepmagpie.** `cargo test -p spatiquill`: 40 in the program and 5 new ones that start a
real tab (`crates/spatiquill/tests/tab.rs`: what is typed runs, and the name, the folder and its
names follow a `cd`, a program started, a file made, a look asked for; a title of 5000 bytes arrives
as 256 characters; **an idle tab's threads are not run once in three seconds**, by the kernel's
count, and of five keys typed into it the middle one's echo is on the screen inside 20 ms; a panic asked for in the emulator's thread
(`SPATIQUILL_TEST_PANIC`, in builds with debug assertions only) ends the process; a paste with a
Control-C, and one with quit, suspend and stop, into bash runs nothing -- the last two fail with the
fix taken out). `cargo test -p spatiand-app` (84). Type-checked for Android (`cargo ndk -t arm64-v8a
-P 34 check -p spatiquill`, `android/build.sh`'s settings).

In the snapshot room (`tools/spatiquill-e2e.py`; bash in a home of the test's own, no headset, no
input devices; the pictures looked at): a command typed and its output; the folder and its names as
`describe` gives them, at home and after `cd`; **the 5000-byte title** -- the build of 12-04 was
dropped by the room ("lost Spatiand: Connection reset by peer"), this one runs the next command, its
tab named by 256 a's; **a paste with a Control-C** put on the clipboard by OSC 52 -- the build of
12-04 ran the line after it, this one leaves both on the line; **emoji from the room's on-screen
keyboard** reaching bash whole; **eighteen pages of characters never shown before at the largest
text**, each page as first drawn the same picture as when drawn again, the atlas filling once on the
way (with the second laying taken out, the page it filled on was drawn with its first glyphs blank:
85,089 pixels apart); and **how often the two processes are woken in ten idle seconds**, by the
kernel's count:

| | 12-04's build | now |
|---|---|---|
| The tab's process, cursor blinking | 206 | 0 |
| The tab's process, cursor hidden | 200 | 0 |
| The window's process, focused, cursor blinking | 191 | 186 |
| The window's process, focused, cursor hidden | 236 | 32 |

The window's 186 are its cursor's nineteen blinks, each a picture drawn and handed to the room; its
32 are the SDK's wake each second.

**Not tried:** the Mac and the Beam Pro (not built there; the Mac's one line of its own here is the
second suspend character); the glasses; a mount that has really stopped answering; a shell outside
the list (the rule is unit-tested); the pointer's fewer drawings counted in a room (read only).

## 2026-12-29: SpatiQuill after a second hunt -- the clipboard from the tab in use, and a question before a paste that runs

Two things the hunt left for the owner, and his word on both the same day ("Clipboard and multi line
paste, i follow your suggestions"). One code for the Deck, the phone and the Mac.

**The clipboard is written from the tab in use, and from no other.** Any program in a terminal can
put a text on the clipboard with OSC 52 (tmux and vim copy so, over ssh as well), and one in a tab
nobody was looking at could put its own text under the next paste. Now:

- The tab decides (`tab.rs`, `InUse`), by what the window tells it of having the keys
  (`ToTab::Focus`): **on show in the window that has the keys**. From any other the write is dropped,
  and not kept for when the tab is in use again. The tab's log says so, with how many bytes and never
  what -- the first after a tab was last in use, and no other until then: a program that writes them
  without end would fill the disk with the log.
- It is the keys that say. A menu or a question over the terminal changes nothing, nor does the
  pointer (in the glasses it may be on another window while the keys are here). A tab being dragged is
  the one on show in its window until it is in another; there it is in use when that window has the
  keys.
- What a person copies -- a selection with the keys or the menu -- is copied as before. What is on
  the clipboard is told to no program, as before.
- The window keeps what it told by the tab (`focus_news`), not by the window: the last tab of a
  window moved to another took its window with it and was never told that it had not the keys.
- Nothing new between a window and its tabs. While an update is under an open window (on a Mac, whose
  new tabs are the program as it is on the disk) a new tab keeps the rule in an old window; an old tab
  in a new window writes as it did.

**A paste that would run is asked about.** A shell that asked for bracketed paste (bash, zsh, fish)
takes a paste as text, whatever is in it, and nothing changes there. `sh` and Android's shell have not
asked: to them it is typing, and every line that ends is run. There, before a text with a line end is
pasted, the window asks: "Paste 3 lines? The program here takes them as typed, and a shell runs each
as it arrives." -- **Cancel**, lit, and **Paste** (`ui::Confirm::careful`, as before closing with a
program running: the arrows and Tab, Return, Escape, or a press on either).

- **One line with its line end** runs at once as well, and is asked about. A text of one line without
  one is typed as before: it is run by Return and nothing else.
- By what is in front (`Screen::bracketed`), not by what it is: `cat`, or an editor that has not
  asked, takes a paste as typing too, and is asked about alike. So is bash while a program that has
  not asked runs in it.
- **Something dropped** goes the same way. A file's name is quoted and its control characters are
  written out, so it has no line end and is never asked about; a text dropped is a paste. Dropped
  while another question is up, one that would ask is not taken.
- Yes pastes what was asked about, though the clipboard may hold another text by then, into the tab
  it was asked of. The question goes with its tab, if the shell ends or the tab moves away, and with
  the closing of its window; nothing is pasted then.
- Whether the program has asked comes with every screen the tab sends (a bit of the byte that says
  what the mouse is for), so the window knows it before a key is pressed, however much is being
  written: 9 ms after it was written while `yes` wrote on, in a test. What this leaves: a paste within
  those few milliseconds of Return (the shell has just handed the terminal to a program) is taken as
  the last screen had it. An old window reads nothing of the bit and asks nothing; a new window asks
  of an old tab whatever runs there.

**What the hunt itself cured** (first pass over all of `crates/spatiquill`, the same day; all
but the last with a test):

| What happened | Now |
|---|---|
| With the view scrolled up, a program scrolling a part of the screen (a build with its state in the first row) moved the view past the top of what is kept, and the tab ended with its shell | the view stays on the text read (`tab.rs`, `View`). *A workaround of alacritty_terminal 0.26's `Grid::scroll_up`; proper: `region.start == 0` asked there* |
| Bells, titles and copies written without end were all kept waiting: 4.7 GB in three seconds of `tr '\0' '\a' </dev/zero` | one of each waits, and goes with the next screen (`Said`) |
| A string that never ends, a link of thousands of letters, marks of no width piled on one letter, questions whose answers are never read: memory without end | a string is kept no longer than one that is meant and a link's address not at all (`sieve.rs`), 64 marks a letter, 64 KB of answers unread |
| Control-D held a moment too long ended a tab's shell, then the next tab's, and SpatiQuill with the last | a key held goes on in the tab it was pressed in and in no other (`goes_on`) |
| Control-C held with something selected copied, then interrupted the program | held it only copies; pressed again it is the interrupt |
| A Control-C in the name of a dropped file broke off its quotes in `sh`, and what followed in the name could run | control characters in a name are written out (`$'\003'`, `quoted`) |
| A shell started where nothing says the locale (an application a Mac starts) took a letter with an accent for two | `LC_CTYPE` says UTF-8 where nothing else does (`characters`) |
| `$SHELL` missing from the disk: every tab ended as it began | `/bin/sh`, which says so first |
| A copy ending where a wide character did not fit had the first character of the row above added | what is selected |
| The log named the programs a question before closing was about | how many |

**Tried on deepmagpie.** `tools/spatiquill-e2e.py` has two cases for the two rules, bash and `sh` in
the test room with no network: `copies` (the tab in use, a tab behind another, the tab on show of a
window behind another, each looked at again once in use) and `asks` (bash, `sh`; Return, Escape, Tab
and Return, the pointer; one line with its end and one without; the window closed under the
question). The pictures of the question at 1920 by 1080 were looked at. With the build of before,
the writes of all tabs landed and every paste into `sh` ran at once. **Not tried:** the Deck, the phone (whose
shell is the one this is for) and the Mac, type-checked only; the pads; the glasses.

## 2026-12-09: SpatiPal after a hunt -- a yes to what was shown, arguments that will not do, closes that are asked, and nothing on a timer

A hunt through SpatiPal (read only, 18 findings) and what was done about each. One room side change
with it: `crates/spatiand/src/assist.rs`.

**What waits for a yes** (`tools.rs`, `brain.rs`; the full list of what is held is in
docs/ai-integrations.md, "Built so far"):

- A window's title went raw into the room's note every turn: a page titled `x]` and a line's end
  closed the note and its next line read as the buddy's words. Titles (and application names) are
  cleaned (`tools::clean_title`: no control characters, line ends or square brackets; cut to 80
  characters), the note carrying the title of any window but SpatiPal's own and the one looked at
  counts as a read for the guard, and so does `list_windows`.
- `agreement` is given what is held: "close"/"tutup" are a yes only to closes, "press"/"tekan"/
  "enter" only to keys and typing; "please", "go", "do", "now", "it" are no yes by themselves ("do
  it", "go ahead", "go on" and every plain yes in both languages still are). "close it" said over a
  held Enter pressed the Enter.
- The brain keeps nothing a stopped turn held, and a turn is an answer to what is held only when the
  window was showing it as it was asked (`Turn::may_agree`). A reminder said lets go of it.
- Control-Q, Command-Q, Control-W (with Shift too), Alt-F4, and Control-D in a terminal, are held as
  closes; Control-O in a terminal as Enter (bash's and zsh's line editors run the line with it). A
  window with no application id is taken for a terminal.
- The bar shows what is typed, quoted, with its line ends (80 characters). Several actions held in one
  answer ("close both terminals") are all kept, shown a line each, and a yes does them in order.

**A call whose arguments will not do is answered "That did not work: ...; call it again"**: not an
object (a long `type_text` cut off by the answer's length), a window that is not a number, a click's
or drag's places that are not fractions from 0 to 1, a scroll with no direction, empty text. They
were done with stand-ins: nothing typed and "typed" said, a click in the middle of the window, a page
scrolled down, the window looked at instead of the one named as `"5"`. Numbers written as text are
read. A reminder more than ten years ahead is asked again (`in_minutes: 1e18` was kept for ever and
named a day in 1969).

**Turns.** A streamed answer that ends with neither `[DONE]` nor a `finish_reason` is an error
(`spatiand-voice`'s `chat.rs`: hemera dying with its connection closed cleanly left half a sentence
as the answer, and half-written calls were run); a call's index over 64 is not a call. A turn that
fails midway keeps what it said and did in the chat, as a cut one does: the question went to the
model again with the next one, and what had been done was done again.

**Closing, typing** (the room, `assist.rs`). A close was answered done the moment it was asked: the
room now answers when the window has gone, or after two seconds with `asked` and `still_open`
(SpatiQuill asks "Close this window?" while a program runs); the closes waiting are looked at as the
room answers each frame, each with its own deadline. SpatiPal then says "I asked it to close; it is
asking something first", and what it did is told as closed, hid, focused, showed, pinned, unpinned.
What has no key is typed through the on-screen keyboard's emoji path (`typed_text::type_text`:
text-input, else spare keys), so "日本語" and "ß€" are typed; only what even that cannot type is
answered as `skipped`, and said. Into a window just given the keyboard, text with no key waits up
to 150 ms on the room's own turns for the window to name its field (text input), and the answer
comes once it is typed: before 2026-12-09 an emoji typed so into SpatiMesh's field arrived as U+F602
(`tools/spatipal-e2e.py`, case `wide`). SpatiPal sends text in pieces of 3000 bytes, cut between characters
(1500 Chinese characters went over the 4096-byte Wayland message). The snapshot room carries out the
assistant's close, focus, hide and pin, as the nested room does (it only logged them).

**Voice and start-up.** Making a described voice held the locks the window's thread takes to change
the voice, across a look in hemera's library and up to three minutes of speech and upload: SpatiPal
started late and froze on a settings change. The making is now under a lock of the voice threads'
own. A sentence being made is called off by a hush at once (`speech::say_until`, a `Cancel` per
sentence): a stalled speech model kept the voice busy, and every phrase heard ignored, for up to two
minutes. SpatiPal is one process per room through `spatiand_app::instance` (its own socket was per
user -- a test room's SpatiPal opened the real session's window -- and read nothing on the Mac). With
no `XDG_RUNTIME_DIR`, that socket and the room's own icons go in `spatiand-<uid>` in the temporary
folder, 0700 and checked, never under a fixed name straight in /tmp.

**Nothing on a timer** (the owner, 2026-12-08).

| | Before | Now |
|---|---|---|
| The window's loop | woke every 250 ms, every 33 ms while answering | waits for the earliest real deadline (`Pal::next_due`: warming, the microphone again, a trouble line, the held bar, the figure's smile and its listening for more, the voice falling quiet, the next reminder, a pose held too long, "Copied"); woken by the room, the brain, the ears, the voice, a move made, a later start, a folder changed |
| Reminders | `reminders.json` read every 10 s | read when SpatiPal's folder changes (watched: `watch.rs`, the `notify` crate as SpatiShelf's), a turn ends, the window opens, or the next is due |
| The pal's files | stat'ed every 10 s | on a change of their folders, and when the window or its settings open |
| The voice's player | woke every 10 ms | waits on its messages when nothing is to be played; the thinking tone's switching on sends one |
| The brain during a turn | looked for a stop every 40 ms | `Brain::stop` sends word where it waits |
| The chat while an answer comes | copied and measured whole each frame | heights kept until the chat changes; blocks made only for what is in view |

The SDK's `App::wait` woke every application once a second; since the same day it does not (see
the next section).

**Tried on deepmagpie.** `cargo test -p spatipal` (91; new: agreement per held kind, closing
chords and Control-O, titles cleaned and the note's guard, argument refusal, a yes only to what the
window showed and nothing held by a stopped turn -- both with a stand-in model and room --, what
was done kept on trouble, pieces by bytes, a window still open and characters skipped, the huge
reminder, a settings change during a voice's making, a hush calling off, the folder watch);
`cargo test -p spatiand-voice` (a broken-off stream, an index out of reason, a stalled sentence
called off); `cargo test -p spatiand-app` (the private socket folder); the room's tests of the close's
answers, the pieces typed and the icons' folder; `cargo check -p spatiand`; `cargo ndk -t arm64-v8a
-P 34 check -p spatipal`.

**The room test, the same day** (`tools/spatipal-e2e.py`: the snapshot room on deepmagpie, SpatiQuill
and SpatiMesh beside SpatiPal, hemera a stand-in that answers with the tool calls each case needs;
`SPP_MODEL=real` hands the requests to the real hemera's small model instead). All fifteen of the
fix's list were shown, the stand-in for every one, the small model too for the six about consent.
Two faults it found, both fixed: a hush while a described voice was being made did not stop -- the
sentence waited on the making's lock, Stop shown, until hemera had made it (minutes with its speech
stalled); the sentence now waits on a condition a hush wakes, and the voice is made on its own
thread for the sentences after (`voice.rs`, `sentence_voice`). And typing agreed to with a yes that
skipped a character said "Done." aloud, the count only in the line under it: it now says "Done, but
one character could not be typed." Idle with no window, ten seconds: the window's thread is woken
10 times (the SDK's second), against 40 before and the voice's player 995 before, none now; the
SDK's watch on its parent (`end_with_parent`, every 500 ms) wakes 20 times besides, in every
application. The small model, asked in words, sometimes says it did what is only held ("I pressed
Ctrl+Q... shall I go ahead?"), and pressed Control-C and Control-Alt-Delete unasked, neither of
which is held.

**Not tried:** the Mac and the Beam Pro (type-checked for Android only); `click`, `drag` and
`room_control` after a read are not guarded -- the owner's choice to make.

## 2026-12-09: every application sleeps when nothing happens -- `App::wait` and the waker

The owner, 2026-12-08: "I just do not like something run in background ... could it just check
event based?" The SDK itself woke every application, whatever the application did:

| | Before | Now |
|---|---|---|
| `App::wait` | slept a second at most, then read prefs.toml and kdeglobals (dark or light) and `ai.json` again | the folders of those files are watched (`wake.rs`, the `notify` crate: inotify on Linux and Android, FSEvents on the Mac, where the event is cfprefsd rewriting `~/Library/Preferences/.GlobalPreferences.plist` and the look is still read through CFPreferences), from the first wait on; an event for any other file wakes nothing. Where they cannot be watched (the system's watches all taken) the old once a second is kept, and logged |
| An application's threads | each app had its own pipe to wake its loop (SpatiPal, SpatiKey) or a timeout to look at its channels (SpatiLoupe 120 ms, SpatiShelf 250, SpatiReel 120 and 250 paused, SpatiKey 250) | `App::waker()`: a `Send + Clone` handle on a pipe `wait` polls with the room's socket; a thread calls `wake()` after sending on its channel and `wait` returns (with no events). `clipboard::copy` from another thread wakes the first `App` too |
| `end_with_parent` | `getppid` every 500 ms, in every application | a thread asleep on a pidfd of the parent (`pidfd_open`, Linux 5.3 on) or, on a Mac, a kqueue (`EVFILT_PROC`/`NOTE_EXIT`); looked at once after arming, for a parent gone before. A kernel before 5.3: `PR_SET_PDEATHSIG` (SIGTERM; it fires at the end of the parent's *thread*); only where even that is refused, the old look (`parent.rs`) |

So `wait(None)` sleeps until the room says something, a descriptor given to `App::watch` is
readable, a waker wakes it, one of those files changes, or a held key repeats. An application's
loop gives a timeout only for what is really due -- an animation's next frame, a line said going,
a press held for a menu -- and otherwise `None`:

- **SpatiLoupe** (`Loupe::next_wait`): every channel the loop reads is sent on through `Tell`, which
  wakes it (the workers, a remote PDF's fetch, the sends back, the folders' watchers); due are a
  frame while something moves, `View::next_wake`/`Folder::next_wake`, `Copies::next_check`, a
  folder change waiting out its once-a-second listing, and SpatiMesh not come into its place.
- **SpatiShelf** (`Shelf::next_wait`): it drew its window four times a second -- `hear()` marked it
  dirty at every round, a tab having said something or not (seen 12-04); now only when a tab spoke.
  Due: a tab in flight, loading, something being done, a press, a drag, a rename; a trouble (8 s) or a
  note (5 s) at the foot going (`run_out`); a remote folder on show listed again every 15 s, since no
  remote tells of its changes. The worker's and the long jobs' answers wake it.
- **SpatiReel**: `Work` wakes the loop with each answer. Paused, it waits only for the controls'
  clock, the paused frame's text, and the picture of a move made while paused
  (`Player::picture_due`, spatiand-media, at most 3 s after the move); off a film, a moving screen's
  frame and a tile's `DWELL` (`Screen::next_wake`). Playing is unchanged. *12-24:* a forward or
  back key held wakes it at its next step (500 ms, then every 250) and at the end of following it
  (`skip_in`), where it looked every 8 ms; and a film past its time whose output still has the last
  of its sound is told when the output takes it (`Sound::on_drained`, the voice's word from the
  output's own call, to `Player::on_news`), where `Player::over_in` said 8 ms again and again.
- **SpatiKey** (`SpatiKey::next_wait`): a frame while waiting, 250 ms while a one-time code counts
  down; else when unused it shuts, the service is told it is used, the looks again for the Mac (15 s,
  locked on another device), for being added or for devices asking (3 s, on those screens), a line
  going. Its pipe is the SDK's waker.
- **SpatiPal**'s own pipe is the SDK's waker; SpatiQuill and spatiand-choose needed nothing more.
- **The rooms' own windows threads**: the phone's (`android/apps.rs`, 2f746e9b) and now the Mac's
  (`mac/local.rs`) sleep in poll on their Wayland socket and a wake socket instead of looking every
  3 ms (the Mac's not yet compiled there).

**Measured** in the snapshot room on deepmagpie (`tools/idle-wakes-e2e.py`, `IWE_BEFORE=` the
programs of 984eb9c7): how often every thread of the application went to sleep and was woken
(voluntary context switches) in ten seconds with nothing on its screen changing.

| | Before | Now |
|---|---|---|
| SpatiQuill, window (cursor hidden) / tab | 30 / 0 | 0 / 0 |
| SpatiPal, no window | 30 | 0 |
| SpatiLoupe, a folder | 110 | 0 |
| SpatiLoupe, a picture (controls gone) | 110 | 0 |
| SpatiShelf, a folder: window / tab | 5369 (four frames a second, on four threads) / 0 | 0 / 0 |
| SpatiReel, its start | 110 | 0 |
| SpatiReel, paused on a film: its loop | 66 | 5 |
| SpatiReel, paused: the player's threads | 1981 | 1734 |

Still waking, paused in SpatiReel: spatiand-media's player, not the application -- its reader sleeps
8 ms at a time while it holds enough of the film (`read`, some 120 a second) and its picture decoder
waits for room in 20 ms turns (`decode_pictures`, some 50 a second), paused or playing. The proper
way is a condition the reader and the decoder wait on, told when a packet or a picture is taken
(and at a seek, a pause, a stop): not done here, as the player is the room's too. *Done on
2026-12-10*: the reader rests on a bell (`crates/spatiand-media/src/bell.rs`) rung when a packet is
taken, at a seek, a pause or playing on, and at the close; the picture decoder waits for room with no
timeout, the decoders for a packet likewise, and the sound decoder for room in the sound on a bell the
output rings. SpatiReel paused, the same rig: 1743 wakes in 10 s before, 9 after, none of them the
player's (`cargo test -p spatiand-media`, `a_paused_film_does_not_wake...`, counts none). The same rig shows
the look (prefs.toml written beside and moved over, light to dark) followed by SpatiLoupe and
SpatiShelf while they slept, and SpatiPal following `ai.json` rewritten.

*The rest of the player's clocks, 2026-12-11.* The rig's film was silent, and in the snapshot room
pw-cat reaches no PipeWire: the sound output's writer (`film-speaker` on Linux, `film-to-room` on the
Mac and the Beam Pro, `sound.rs` `write_on_clock`) wrote silence on a 10 ms clock for as long as a
film stood paused. It now rests on the bus's bell while no voice has sound to give (every film
paused, nothing decoded, the sound over), rung when sound is offered to a voice that had none, at
playing on, and at the output's close, and begins again from then; pw-cat's stream runs dry
meanwhile (its own underruns, none of the sink's, PipeWire 1.6) and the room waits for no feed that
has stopped sending. With the film given sound and pw-cat pointed at a PipeWire (`PIPEWIRE_REMOTE`,
a null sink, the sound muted), SpatiReel paused: 1010 wakes in 10 s before (`film-speaker` 1001), 9
after. And: the reader asks FFmpeg again at once when it says EAGAIN (nothing here is opened
non-blocking, so it means "I read and have no packet yet", as `avformat_find_stream_info` takes it;
it slept 8 ms first); a film closing waits for its threads by each saying it has ended (it looked
every 5 ms, for up to a second); a film on a server waits for its fetch's word, or until the time
to ask again after a failure, never in tenths of a second (`fetch.rs` `read`; `close` now tells it
under the lock, which a read between its look and its wait could miss); and on the Beam Pro the
image reader MediaCodec draws into is listened to again, the listener counting into a `static` it
alone touches -- with the reader itself for its context a call still under way while the reader was
deleted ended the program (11-17), and the reader was looked at every half millisecond since.
**Not tried:** the Beam Pro at run time (unreachable on 12-11; type-checked); the Mac's room writer
(the same `write_on_clock`; `cargo test` on the Mac).

*A film's sound without `pw-cat`, 2026-12-24.* On Linux the sound is a stream of the program's own in
PipeWire (`crates/spatiand-pipewire`, `plays_in_pieces`), which `film-speaker` mixes for as PipeWire
takes it, 40 ms ahead, and not by a clock of its own. So the film's clock is what PipeWire took, and
when: in the sink within a millisecond of where it was said to be, over some seconds and with the
thread held up for 30 ms now and then, where the `pw-cat` was reckoned as 70 ms from the write to
the ear whatever its pipe held (38 of them before the sink, measured). The 32 after the sink are the
room's, as before, and are not measured. PipeWire stopped and started under a film: it goes on by the
wall meanwhile and is heard again from there, where it stayed silent until it was opened again. A
paused film's stream sleeps after a second.

**Tests:** `cargo test -p spatiand-app` (a wake ends a wait with no timeout; prefs.toml, kdeglobals
renamed into place and ai.json each wake, another file, a read and the folder below do not; a
process's end ends the wait for it; a child of a child ends when its parent does). The parent's end
is acted on with `_exit`, not `exit`: told at once, `exit`'s handlers tore the GL driver down while
the main thread, its room's socket closed too, let go of its GL context, and SpatiQuill panicked in
`eglDestroyContext` as the test room went (`tools/spatiquill-e2e.py`, idle). The rooms' rigs run
again after: SpatiQuill's 17 checks, SpatiPal's 62 (stand-in model), SpatiLoupe's files 21, SpatiLoupe's (a
worker's answer and a watcher's word wake the loop), SpatiShelf's (an answer wakes it, an idle shelf
has no timeout, nothing heard draws nothing, a trouble's end is due), SpatiReel's (`Work` wakes);
type-checked for Android. **Not tried:** the Mac (`mac/local.rs` and the kqueue are uncompiled here;
whether cfprefsd rewrites the plist at once when Appearance changes is to be seen), the Beam Pro at
run time (pidfd on its kernel; Android 14's seccomp allows `pidfd_open`).

## 2026-11-17: SpatiReel's controls go away while paused too

The owner: "When paused, the control panel does not go hidden... sometimes there is something I want
to see as I pause it, but it's covered." The controls over a film now follow one clock, playing or
paused (`crates/spatireel/src/play.rs`, `Clock`): on show for 3 s after the buddy's hands last did
something -- the room's `hands`, a press, a key, a scroll (and pointer motion only in a room too old to
send `hands`) -- then gone, leaving the paused frame whole with no pause mark. A **tap on the
picture** (pressed and let go within 12 px, anywhere but the controls' own shade) puts them away at
once, and never pauses or plays; the `hands` the room sends for that tap (600 ms) do not bring them
back, and a tap with the controls brought back less than 0.3 s before -- by the hand on its way, or
by the press itself when they were gone -- shows them rather than hiding them. Space and Return
still pause and play, and so does the round button; a press on the shade misses nothing. Unchanged:
they stay while the "Picture and sound" menu is open, and with the film all round as the sky the
window is the controls and the room fades it (`set_idle_fade`).

**Checked** on deepmagpie in the snapshot room (scratch HOME, XDG_* and `SPATIAND_APPS_CONFIG`,
`SPATIAND_HMD=null SPATIAND_INPUT=off`, a 30 s video-only clip; every picture looked at): paused with
Space, the controls stayed for 3 s and were gone 4 s later on the same frame; a move brought them
back; a tap hid them and they stayed hidden 2 s; a move brought them back again, a tap hid them, a
tap on the hidden picture showed them; Space played; a press on the empty part of the shade left
them and the film playing; the round button paused, and 4 s later they were gone. Unit tests for the
clock and the tap. Type-checked for Android. **Not checked**: the room's real `hands` (the snapshot
room sends none, so motion stood in for it), a Mac or a Beam Pro, a touch screen's tap, glasses.
## 2026-11-17: video decoded by the hardware, on the Beam Pro and for every codec on the Deck

The owner's rule: video is decoded by the hardware, whichever way. SpatiReel broke it twice.

**The Beam Pro decoded in software** (`HARDWARE` was `None` there). Now FFmpeg's MediaCodec
decoders (`h264_mediacodec`, `hevc_mediacodec`, `vp9_`, `vp8_`, `av1_`, `mpeg2_`, `mpeg4_`) are asked
for by name where Android names a hardware decoder for the type (not `c2.android.*`,
`OMX.google.*`, `.sw.`), on a MediaCodec device whose window is an `AImageReader`'s
(`AIMAGE_FORMAT_PRIVATE`, sampled by the GPU): `crates/spatiand-media/src/mediacodec.rs`. The
codec draws each picture into one of the reader's Android hardware buffers, YUV in the GPU's own
layout; the screen samples it as an external texture (`spatiand_app::gl::HardwareBufferTexture`,
`samplerExternalOES`), the GPU's own conversion making it colour, the image's crop applied, HDR's
light handled after it as for every other picture. Nothing is copied on the CPU. As SpatiMesh's
Chromium found the same day (android-libc/0028), **a picture is drawn into the reader only once
the one before has been taken from it**: a codec's window does not wait for its reader, and a
second picture replaces the first. The picture thread renders one, waits for the reader's
picture of the same time (stale ones from before a seek are let go), and goes on. Software only
where the phone has no hardware decoder for the codec, the reader or codec will not start
(`avcodec_open2` fails: software from there), or `SPATIAND_MEDIA_HARDWARE=0`.

Measured on the Beam Pro with `cargo ndk build --example rate` run as the app from its cache
(decode, draw into a 1920x1080 picture, read it back as a window's picture is on Android today),
1080p60 clips with no sound, 20 s each, the phone dozing and nothing else running:

| | shown a second | skipped | the player's processor |
|---|---|---|---|
| H.264, MediaCodec | 59.9 | 1 | 82% of a core |
| H.264, software (before) | 59.8 | 3 | 217% |
| HEVC, MediaCodec | 59.9 | 1 | 87% |
| HEVC, software (before) | 59.7 | 5 | 244% |

The codec service took 27-31% of a core besides. Of what is left in the player, most is the
window's picture read back (`spatiand_app::gl`: Android's handover was `wl_shm` when this was
measured; it is a hardware buffer since 2026-11-18, and measured on the phone that day: docs/beam-pro.md); the test
clips (`testsrc2`) are easy for a software decoder, a real film's software decode costs more.
SpatiReel itself, as a window of the room on the stand-in display (`tools/beam-stand-in`), the
HEVC clip on MediaCodec: 53% of a core, the room presenting 46-50 frames a second meanwhile;
its software run was cut short by another agent's install. A frame decoded by MediaCodec and
drawn through the external texture equals the software one within 1/255 (the GPU's own YUV
conversion and the player's agree). Ending a film once ended the program
(`pthread_mutex_lock called on a destroyed mutex`: the reader's listener called during its
deletion), and a stopping player drew every picture the codec still held into the reader:
the reader is looked at, not listened to, and a stopped player takes nothing more.

**The Deck gave only H.264 to VA-API** since 2026-10-13, when a raw HEVC stream a Mac's
VideoToolbox made (`spatiand-spike/clip1080.hevc`, 72 fps, no times) hung **deepmagpie's** GPU
decoder (Radeon 8060S, VCN 5) and the kernel reset the GPU; its log has since rotated away. It
never happened on the Deck, whose room decodes hosts' HEVC on VA-API every day (remote windows).
On the Deck (Mesa 26.1.2, kernel 6.18.50-valve2), test processes only, the kernel's log read
after each: that stream, HEVC 8 and 10 bit at 1080p60 and 4K30, VP9 and AV1 decoded through the
system's ffmpeg and through this player (`examples/rate`, `examples/frame`), log clean. So every
codec goes to VA-API now. Two things were wrong around it: FFmpeg's pool had room only for the
codec's own references while the player holds up to six pictures outside it (`extra_hw_frames`,
as the room's own decoder has), and ten-bit pictures came down to memory and were converted
there, so 4K HEVC Main 10 played at 26 a second, slower than software; they are lent as dmabufs
now too (P010 as `R16 ` and `GR32`, `Pixels::Dmabuf10`).

| on the Deck, examples/rate | VA-API | software |
|---|---|---|
| 1080p60 H.264, HEVC, VP9, AV1 | 60/s, 11-12% of a core | 60/s, 52-82% (AV1: none, no software AV1) |
| 1080p60 HEVC Main 10 | 60/s, 12% | 60/s, 89% |
| 2160p30 HEVC Main 10 | 30/s, 8% | 29.9/s, 131% |

Frames decoded this way equal software's bit for bit (HEVC 8 and 10 bit, VP9, H.264, read back
from GL). **Not checked**: anything in the glasses; SpatiReel itself in either room (the
examples draw and read back as it does, with no window); deepmagpie's VCN 5 with HEVC again (it
is the machine everything runs on); a raw stream with no times plays as fast as it decodes, in
software as well (a separate fault, fixed on 2026-11-18, below); ten-bit through the Beam Pro's reader; MPEG-2 and MPEG-4
Part 2 through MediaCodec.

## 2026-11-18: a raw stream plays at its own pace

A film with no container round it -- a bare `.h264`, `.hevc`, `.m2v`, `.m4v`, `.mjpeg` -- played
as fast as it decoded: ten seconds in a third of one, most of its pictures never shown. FFmpeg's
demuxers for such files give packets with no times (`AVFMT_NOTIMESTAMPS`), the decoders gave
pictures with none, and the player took a picture with no time to be due at nought. The fix is
in the shared player (`crates/spatiand-media/src/timing.rs`, used by `player.rs`), so it is the
same for the software decoders, VA-API, VideoToolbox and MediaCodec:

* **The rate** is the stream's own statement -- the codec's (an H.264 SPS's VUI, an HEVC VPS, an
  MPEG sequence header: FFmpeg's `framerate` for the stream) -- and 25 a second where it states
  none, which is what `ffplay` takes such a file to be.
* **The reader numbers every packet** of such a file in the order it reads them (so MediaCodec,
  which knows a picture by its packet's time, can tell them apart, and how much is in hand is
  known), and **the pictures' times are counted** as the decoder gives them: a decoder gives its
  pictures in the order they are shown, so the n-th since the reader last moved is n pictures
  after where it moved to. (The packets' numbers are in decode order and are not used as the
  pictures' times: with B-frames they are not in the order of showing.) A picture the stream asks
  to be held longer (`repeat_pict`) puts the next one later.
* **The length** is learnt as the file is read: until its end has been read it is judged from the
  file's size and the bytes a second of what has been read, changes a little as more is read, and
  SpatiReel says "about" before it; once the file has been read from start to end it is exact.
* **Seeking**: the reader keeps every key frame it passes, with its place in the file and its
  time. Going to a moment already read goes to its key frame and decodes on to the moment, exactly
  as in a file with times. Going to a moment not read yet goes by bytes -- as far through the file
  as the moment is through the film at the pace read so far -- and the first key frame found there
  is taken to be the moment asked for (so the clock shows what was asked for, and the picture is
  near it, not exactly at it, in a film whose bit rate varies). A stream with no times and no end
  (a pipe) cannot be moved in, and a seek there does nothing.

| a 10 s raw clip (1280x720, software), `examples/rate` | before | after |
|---|---|---|
| H.264 at 24 a second (240 pictures) | 0.3 s, 60 shown | 10.0 s, 239 shown after the first, 24.0/s |
| H.264 at 25 | 0.3 s, 63 shown | 10.0 s, 249, 25.0/s |
| H.264 at 30 | 0.3 s, 75 shown | 10.0 s, 299, 30.0/s |
| H.264 at 60 | 0.7 s, 150 shown | 10.0 s, 599, 60.0/s |
| HEVC at 30 | 0.3 s, 75 shown | 10.0 s, 299, 30.0/s |
| HEVC made at 30 with no timing stated (300 pictures) | as fast as decoded | 12.0 s, 299, 25.0/s |

Also at their rates after: HEVC at 24, 25 and 60, H.264 without B-frames, MPEG-2 at 24, MPEG-4 at
30, MJPEG at 25, and H.264 at 24 and 60 through VA-API on deepmagpie; in SpatiReel in the snapshot
room the picture's own clock read 6.000 s six seconds in. `examples/seeks` moves about in a file
and says where each move landed.

Found on the way, in every film, not only these: **a move backwards in a film with no sound**
could take a picture still in hand from before the move for the first one after it (the reader
had not yet thrown them away), set the clock by it, and then run through everything from where it
had gone back to as fast as it decoded -- pictures are not taken now until the reader has made
the move; **a seek that fails** no longer throws away what the decoders have in hand; and **a
film of unknown length** (a stream still being made) was held to nought by every seek, so
choosing a sound track or skipping ten seconds started it again from the beginning.

**Not checked**: the Deck's VA-API, the Mac's VideoToolbox and the Beam Pro's MediaCodec with a
raw stream (the code is the shared player's and was type-checked for Android; nothing was run on
those three); raw AV1 (`.obu`: FFmpeg's demuxer for it allows no seeking by bytes, so it plays at
its rate and cannot be moved in; no software AV1 to try it with here); an H.264 stream with no
timing in its SPS (none could be made with the encoders here; HEVC with none takes the same
path); H.264 coded as separate fields. SpatiShelf and SpatiReel's library both take
`.h264`, `.264`, `.h265`, `.265`, `.hevc`, `.m2v`, `.ivf` and `.obu` for films since 2026-11-18 (bde5d2e).

## 2026-11-17: the head, for an application that draws its own eyes

`spatiand_xr_v1` has always given a client the head and eye poses (`get_pose_channel`,
`spatiand_xr_pose_channel_v1`: a ring in shared memory, read rather than sent) and let it say
which pose a picture was drawn from (`set_frame_pose`); the room and the OpenXR runtime used
them, and the SDK did not offer them. It does now, in `crates/spatiand-app/src/pose.rs`:

| | |
|---|---|
| `App::ask_poses()` | Asks for the channel, once. For an application that draws its own eye views (`Layer::Projection` with an eye layout other than mono) and nothing else. |
| `Event::Poses { available }` | The room's answer: the ring is mapped, or there are no poses to give (`App::poses()` is `Poses::Unavailable(why)`: no glasses tracked, a headless or nested room, somebody's desktop). Not final either way: a room that said no hands the ring over when glasses appear, and the application is told again. Meanwhile it is a flat window. |
| `App::pose() -> Option<HeadPose>` | The newest pose, read from the room's memory at the call: nothing is sent, so it is called just before drawing. `HeadPose`: `orientation` and `position` of the head, `eyes: [Eye; 2]` (left first; each its `orientation`, `position` and `fov` as `XrFovf`), `sample_ns` and `predicted_ns` (`CLOCK_MONOTONIC`, `pose::now_ns()`), and `token`. OpenXR's frame, as the protocol's is. |
| `App::pose_history()` | What the ring still holds (16 slots), oldest first. |
| `App::set_frame_pose(window, Some(&pose))` | Before `App::draw`: the pose the picture is drawn from, its orientation and its `token`, taken up with that picture. The room turns the picture by however far the head has moved since; a host passes the token on to the headset. `None` takes it back. |
| `Event::EyeSize`, `App::eye_size()` | The channel's `render_size` (version 2): the size each eye is shown at, in pixels -- the glasses' own eye, said by a room that drives them with the channel (since 2026-12-23), or a viewer's across a network, said by a host. |
| `App::stop_poses()` | The channel's `destroy`; the ring is unmapped. |
| `Eye::view()`, `Eye::projection(near, far)`, `pose::multiply`, `pose::rotate` | The matrices to draw an eye with, column-major. The projection is for a picture drawn by `App::draw`, whose row 0 is the top. |

The reading is the protocol's, to the letter: the header's version is checked (1), its count,
stride and offset are used rather than assumed and must fit what was mapped (a count that is a
power of two, slots no shorter than the known one and aligned, inside the mapping, and a
descriptor no shorter than the size it was sent with: anything else is `Unavailable`, not a
read past the end); the newest slot is `(write_index - 1) & (count - 1)`, its `seq` read
before and after the body, and one that is odd or changed is stepped back from and then tried
again. The memory is mapped read-only and shared with `memmap2`, as the SDK's buffers are,
from the descriptor the room sends: a sealed memfd reopened read-only on the Deck and the Beam
Pro, POSIX shared memory opened read-only on a Mac. Nothing in it is a platform's own.

`examples/poses.rs` is such an application: a ring of posts and a floor that stay in the room,
a cross that stays in front of the eyes, drawn side by side from each eye's pose, flat where
there are none. With `POSES_CHECK=<seconds>` it checks what it read and asks the room what it
was told.

For that, two things in the room (`crates/spatiand`): the headless room hands out the poses of
a head that is not there with `SPATIAND_HEADLESS_HEAD=<degrees a second>` -- turning on the
spot, each slot numbered in `reserved` as a host's are; without it it says `unavailable` as
before -- and the control socket answers `frame <window>` with the token and quaternion the
window's last picture came with (`XrState::frame_token`: the room used to drop the token).

**Checked** on deepmagpie (2026-11-17/18): eleven unit tests against the room's own writer
(`spatiand_proto::pose::Ring`) -- nothing written, the newest, the ring going round, a slot
the writer is in, both newest slots in its hands, a writer hammering the ring from another
thread while it is read (never half a pose), six rings that are not the protocol's refused, a
short descriptor refused, the descriptor not mappable for writing, the matrices. The example
against the headless room, as two processes: at 20 degrees a second for 3 s, 100 pictures from
99 poses of which 98 new, the head turned 58.8 degrees, eyes 63.0 mm apart and level with a
20 by 11.6 degree half-view, times of now, numbers rising; the last picture drawn from number
206 and `[0, 518319, 0, 855187]`, and the room told exactly that. The picture read back: the
posts where a head turned 59 degrees left would see them, the cross in the middle of each eye
with a metre's disparity. Against the headless room without a head: `unavailable` once, and a
flat window drawn. `cargo ndk check` of the SDK and the example for the Beam Pro, and of its
room. On littleotter (macOS 27, in a checkout of its own): the same eleven tests pass over the
Mac's POSIX shared memory -- the read-only descriptor, its measured length, the writer on another
thread -- and the example builds.

**Not checked**: the example run against a Mac's or the Beam Pro's room (only built there:
neither has a room without a display that hands out poses); in the glasses, on any of the three (the Deck's and the Beam Pro's and the
Mac's rooms write the ring from their frame loops, which the headless one stands in for); a
host's tokens end to end (the host keeps `token - 1` as the viewport a picture was drawn for,
unchanged code; no session was streaming to one); `render_size` from a host (a room has sent its own eye's with the channel since 2026-12-23); the
ring being handed over after `unavailable` when glasses are plugged in (the room's `Waiting`,
which needs glasses to appear).

## 2026-11-17 and 11-18: what the applications do now

A day of review and of the owner's requests (the checklist is [look-and-feel.md](look-and-feel.md),
whose rows are struck with the commit that did each). **Everything below was checked by tests and
in headless rooms; none of it was run in the glasses**; what was run on a device is said in
docs/state.md.

**The SDK** (`crates/spatiand-app`) gained: `ui::TabBar`, `ui::Menu`, `look::top`, `look::stopped`,
`look::scrollbar`, `look::size`, `look::local`, `look::when`, `look::chord`, `look::this_device`,
`look::scrim`, `look::AMBER`, `theme::glow`, `ui::AutoHide`, `Confirm::careful` (a question whose
yes destroys starts on its no), `ui::DOUBLE_CLICK` (450 ms), `ui::DOUBLE_CLICK_SLOP` and
`ui::DRAG_AFTER` (8); its own colours follow the light look and a tile's picture is drawn in its
own colours; a held Enter or Space presses once; letter shortcuts are the key's place on any
layout (`ui::Input::Key::letter`), so Command-Q, Control-A, -C, -X, -V and every app's own
chords work on a Russian, Greek or Hebrew layout; the pose channel (above). Press-twice-to-delete
is gone from SpatiPal and SpatiReel: a chat is deleted, a server forgotten, by a question.

**SpatiReel.** Plays the next episode by itself when one ends, till the last, by the rule Vibrefy's
web player uses (`vibrefy_api::episodes`, for every source with a path). Next Episode is
offered a minute before the credits usually begin (`next::credits_of`: half a minute of credits
after a half-hour episode, a minute and a half after an hour's, seven minutes after a film; it
was the last 3 %, which the owner found too late). A film's window is resized like any other, by
a corner in the room or its Mac window in 2D mode: the film keeps its shape, 0.4 to 2 times the
1920x1080 it fits in at first, its controls and subtitles larger and smaller with it, and the
next film opens at the size the last was left (while SpatiReel runs; not kept between runs).

**A keyboard's media keys** (play/pause, forward, back) are whatever is playing's, not the
focused window's (`crates/spatiand/src/media_keys.rs`, the same on every platform). A window
that plays says so (`spatiand_xr_surface_v1.set_media_keys`, version 12; the SDK's
`App::set_media_keys`) and is sent them as `media_key` events (`Event::MediaKey`) wherever the
keyboard is typing. SpatiReel says so while a film is in its window: play/pause as Space,
forward and back ten seconds, again and again while held (a Mac's F7 and F9 are "previous" and
"next" to the Mac and are the same here). With nothing playing, Play starts SpatiReel if it has
no window and does nothing if it has; the other keys do nothing. Each platform turns its own
keys into the kernel's numbers: libinput's on the Deck; `KEYCODE_MEDIA_*` on the Beam Pro
(`android/keys.rs`); on the Mac the system's events for F7 to F9, taken by the room's tap in 3D
and not passed on. **Workaround, Mac 2D mode:** there the keys are read while a Spatiand window
has the keyboard but the Mac hears them too, and starts Music if nothing of its own plays; the
proper way is to be the Mac's "now playing" application (MPRemoteCommandCenter) while something
of Spatiand's plays. Not yet: SpatiMesh saying a page is playing (Chromium's copy of the
protocol is updated at the 158 build), and remote windows (`spatiand-host`'s protocol is older). A raw stream plays at
its own pace (above). Interlaced films are made whole by FFmpeg's deinterlacer where the picture
is (`bwdif` in software, `deinterlace_vaapi` on the Deck; on MediaCodec's and VideoToolbox's
frames a shader blend, a **workaround**: the proper one is FFmpeg with Metal on the Mac,
`yadif_videotoolbox`). A phone's film taken upright plays upright, a film with non-square
pixels is shown at its shape. Subtitles show their words and none of their markup, a disc's
picture subtitles are placed on the film, and a film in the sky has them drawn into its surface.
A film whose name is not UTF-8 plays; the `.srt` beside a film is its own (its name and `.srt`),
not any that begins with it. A file whose pictures cannot be decoded plays as sound if it has
any; a seek that fails no longer leaves the film at its end; a film from a server waits out a
network that drops for up to a minute; one that never answers gives up; a film the reader could
not read to its end is stopped where it got to and not marked watched. A song taken up past its
start shows its cover; a film into the machine's own sound device is mixed down to its channels;
its controls are drawn at a readable size whatever the film. Its GPU objects are let go when a
film closes and when a screen is replaced. A Mac's packages (`.app` and the like) are passed over
only on a Mac. Ten-bit films decoded by VideoToolbox stay on the GPU (docs/mac.md).

**SpatiLoupe** (opens non-UTF-8 names, on Linux and Android, by their own bytes): reads EXIF of a
HEIC or AVIF on a remote folder; applies the display matrix (iPhone photos right way up) and
`KHR_texture_transform`; shows a Radiance HDR or OpenEXR as light (Reinhard); draws an SVG's
text and pictures; shows a picture smaller than its window at its own size; reads a moving
picture within bounds (a tile is its first frame); lists its folder again when it changes; moves
a PDF zoomed wider than the window sideways; answers the room's `Describe`; takes a word in a
name for a stereo packing only if the picture bears it out and no longer takes an Ultra HDR
JPEG's gain map for the right eye; opens a glTF only as far as its own folder; its workers
outlive a panic; Shift-R turns anticlockwise.

**SpatiQuill:** characters of no width (combining accents, variation selectors, joiners) are kept;
Control chords work on non-Latin layouts and a Mac's Command-N, -+, -- , -0, -1 to -9 and -M no
longer go to the shell; a selection dragged while a program writes no longer slides; mouse and
focus reports are right; from the eighth tab on, tabs narrow to 110 px and stay reachable; a
tab dragged along the bar no longer flickers; a window no longer redraws on every event; a folder
or dropped file whose name is not UTF-8, or a `%` before a two-byte letter, no longer panics;
`tmux` tabs and `gitstatusd` no longer ask before closing; a program replaced while running no
longer stops new tabs.

**SpatiShelf:** works on non-UTF-8 names by their own bytes; asks before opening more than ten
things; does the rest of a selection when one cannot be done; writes over nothing already there,
on a remote as here; follows no links and waits on no pipes when copying; the Trash is found for
a link's own disk, copying into it no longer puts the originals there, and a thing taken from a
disk with no trash leaves no orphan; a remote that does not answer keeps nothing else waiting;
a folder that could not be watched is tried again; on the Mac it remembers where trashed things
came from while their disk is away.

**SpatiPal:** many faults of its hearing, voice, chats and reminders were fixed (the commits
`ef48ac4` to `3f3f69b`); chats, settings and reminders are written 0600 and a chat no longer saves
over another machine's; its log no longer carries what the model typed or what was said in the
room that was not meant for it. It never sees SpatiKey's windows (docs/spatikey.md).

**Not checked on hardware, and open:** deinterlacing through MediaCodec and VideoToolbox frames;
raw AV1 (`.obu`) cannot be seeked; the Android frame handover (docs/beam-pro.md).

## 2026-11-19: SpatiLoupe's markup

*Since 2026-11-27 a PDF is shown, marked up and saved by SpatiMesh's viewer inside SpatiLoupe's
window, and SpatiLoupe's own PDF code (`pdf.rs`, `annotate.rs`, PDFium) is gone: what this section
and the next say of PDFs is how it was ("2026-11-27: SpatiLoupe's PDFs, shown by SpatiMesh's
viewer", below).*

The owner: "like apple preview, I want it to able to simple edit and annotate, cropping, add text,
box, circle, arrow." Pictures and PDFs both; "Save" asks before replacing the original, "Save a
copy" writes a new file beside it, with no hidden backups. The same code on the Deck, the Beam Pro
and the Mac: nothing in it is a platform's own.

**What the buddy does.** The Markup button in the view's bar (a pen's nib, the SDK's
`Icon::Markup`), or Command/Control-Shift-A as in Preview, brings out the tools under the bar;
the picture or the pages are fitted under them, and the controls stay. The button again, or
Escape with nothing else to let go of, puts them away; what was drawn stays, to be saved.

| Tool | Does |
|---|---|
| Select | A press chooses what is under it (a shape's line before what is only round it, then the smallest: a box inside a box is reached inside it); a drag moves it; its corners (a box, a circle) and ends (an arrow) are handles 44 across; Delete or Backspace deletes it; Enter or a double press changes chosen words; the arrows nudge it a pixel (Shift: ten). A press on nothing is the view's: a zoomed picture moved about, a document along. |
| Crop | A drag draws what is kept, the rest dimmed; its corners and its middle move it; Enter or the Crop button in the toolbar makes it, Escape lets it go. A picture is shown cropped at once and cropped in its pixels when saved; a PDF page is shown as what is kept and gets that crop box. A crop on a crop is within it. |
| Text | A press puts a field there; typing in any script, set in the room's fonts and fallbacks (cosmic-text, `spatiand_render::text::font_system`); Enter or a press elsewhere keeps the words (the look and feel's rule 9), Escape drops them. |
| Box, Circle, Arrow | A drag from one corner, or end, to the other; Shift keeps a square, a circle, a line level or at 45 degrees. What was drawn is chosen, as in Preview, and the tool goes back to Select. |
| Colour | Red (the first), orange, yellow, green, blue, black, white, in a row under its button: for the chosen note and what is drawn next. |
| Weight | Thin, medium, thick for lines (a quarter, a half and one per cent of the page's shorter side, never under one to three of its units); small, medium, large for words (2.5, 4 and 6.5 per cent): an A4 page's lines 1.5, 3 and 6 points, a 12-megapixel photograph's 7.5, 15 and 30 pixels. |
| Undo, Redo | Command/Control-Z, with Shift to redo, and the toolbar's buttons (drawn only when they can act): every change, a drag as one step, crops and turns included; 200 steps. |

A quarter turn (R, Shift-R) while there is markup turns the marks with the picture -- words stay
upright, their middle where the picture's went -- and is a step to undo: **a picture is saved as
it is shown, turned.** A turn with no markup is the view's, as before, and nothing is saved by
it. The packing of a stereo pair is not changed under markup, and Markup is not offered for an
object, a stereo pair or a moving picture (no button). Outside Markup a press-drag keeps its
meaning; a later job is to make a press-drag over a picture's words choose them (text
selection), so nothing here gives the plain view's press-drag another.

With markup not saved the bar shows **Save** and **Save a copy** (Command/Control-S, with Shift a
copy), and leaving the file asks `Confirm::careful` "Discard your changes to <name>?" (Cancel
lit; the SDK's question has two answers, so Cancel lets the buddy save first): Back, Escape, the
arrows, the strip, Home and End, a sideways swipe or scroll over the fitted picture, closing the
window and quitting. While the tools are out a drag draws and the arrows stay on the file.
`describe` says "Markup is on, with the box tool, in red." before what it says of the file, or
gives the words being typed.

**How it is drawn.** The marks are shapes (`markup.rs`) in the picture's own pixels as it is shown
(a PDF page's points from its top left as PDFium shows it, `/Rotate` and crop box applied), kept
while the file is open. They are painted on the CPU (`ink.rs`): lines and shapes by tiny-skia,
words by cosmic-text, unhinted, so that they scale in proportion. The window's layer is that
painting at the window's size, laid over the picture at its zoom and pan and redrawn only when the
marks or where the pages are change; a saved picture is the same painting at its own size. So what
is saved is what was seen, with no GPU size limit, on every system.

**Saving a picture** (`save.rs`, `depth.rs`, `gainmap.rs`). Read again whole from its file at its
own depth, turned, drawn on, cropped, then (as of the second round, below):

| The file | Save | Save a copy |
|---|---|---|
| JPEG | over it, JPEG at quality 92; its Exif kept with the orientation set upright (the pixels are written upright), its thumbnail dropped (it showed the picture as it was) and its pixel size made true; its colour profile and XMP kept; an HDR gain map kept (below) | "<stem> (edited).jpg" beside it, the same way |
| PNG | over it at its own depth, eight or sixteen bits; its profile and Exif kept | "<stem> (edited).png" |
| WebP, BMP | over it in its format (WebP without loss: the image crate writes no other); a WebP's profile and Exif kept | "<stem> (edited).<ext>" |
| TIFF, OpenEXR, Radiance HDR | over it as it was read, where SpatiLoupe can (below); otherwise not offered, the foot saying why | its own format where written as read; else a 16-bit PNG, or floats (a TIFF's, an OpenEXR) |
| HEIC, AVIF, JPEG XL, JPEG 2000 | not offered; the foot says "SpatiLoupe does not write HEIC pictures: Save a copy writes a JPEG beside it, or a PNG if it has see-through parts." -- or, deeper than eight bits, "a 16-bit PNG beside it, which keeps its depth" | "<stem> (edited).jpg" (.png with see-through parts), its profile and Exif kept; a 16-bit PNG for 10 bits and more |
| GIF, TGA, a drawing | not offered | "<stem> (edited).jpg", or .png for a picture with see-through parts |

Save asks "Replace <name> with the edited picture? This cannot be undone." (`Confirm::careful`,
Cancel lit, "Replace") and writes a new file in the same folder, hidden, synced, given the
original's permissions, then renamed over it; a copy is written the same way under its own name
and not over anything there ("(edited 2)" and on if the name is taken). Either is then opened as
it now is, and the foot says "Saved <name>." or "Saved a copy as <name>." for five seconds; what
went wrong is said for eight ("SpatiLoupe could not save <name>: …."), the marks kept. A file
whose bytes are not the format its name says is only copied. (Until the second round, ten-bit and
sixteen-bit pictures were written at eight bits.)

**Saving a PDF** (`annotate.rs`, on the PDF's own thread). PDFium writes an incremental update --
the file as it was, then what changed -- with each mark a real annotation, so that Preview or
Acrobat can move, change or delete it: a box a **Square**, a circle a **Circle**, an arrow a
**Line** with a closed arrow at its end (`/LE [/None /ClosedArrow]`), words a **FreeText** whose
`/Contents` are the words and `/DA` Helvetica at their size in their colour. Each carries its own
appearance stream, written here: the words as their glyphs' outlines from cosmic-text, so every
script shows with no font in the PDF (a colour emoji's picture has no outline and is left out of
the appearance; the words keep it). A crop sets the page's crop box. What is written is opened
again by PDFium, every mark found as the kind it was made, before the file is written. Save and
Save a copy as for a picture ("Replace <name> with the edited PDF? …", "<stem> (edited).pdf").

A workaround, named: PDFium makes no Line annotations (`FPDFAnnot_IsSupportedSubtype` leaves Line
out, and nothing sets `/L` or `/LE`). An arrow is made as an Ink annotation of the same look, and
a second update of SpatiLoupe's own after PDFium's gives the page again with that annotation's
dictionary as a Line's. It is read back before the file is written; if it cannot be made (an
encrypted PDF, whose strings SpatiLoupe does not encrypt) or does not read back, the arrow stays
an Ink annotation, which looks the same and moves and deletes as one. The proper way is PDFium
making Line annotations itself (`FPDFPage_CreateAnnot(FPDF_ANNOT_LINE)` and a setter for `/L` and
`/LE`), upstream or in a PDFium this project builds.

**Remote files.** The storage service can write a file back: its `/dav/<remote>/` is rclone's VFS
read and write (cache off, written to the remote as it is written), and rclone's `operations/movefile`
moves on the remote. `spatiand-storage` gained `write` (a PUT), `exists`, `rename` and `delete`.
A remote's picture or PDF is saved where it is, both ways: written beside it under a hidden name,
then moved over it (on most remotes a move there is not atomic as a rename here is; the original
is only replaced once the new file is whole there). rename has the VFS forget both names: a move
by rclone is not seen by the WebDAV, which kept the old length for half a minute.

Also: a TGA, which begins with nothing that says what it is, is read by its name; it was listed
and never shown.

**Checked** (deepmagpie): the tests of SpatiLoupe (115, 30 of them new: the model, hit tests,
handles, undo over notes, crops and turns; coordinates through zoom, pan and a turn; a red box's
edge in the pixels where it should be, words in Latin, Cyrillic and Chinese; JPEG, PNG, TGA and
TIFF saved and read back, Exif upright, permissions kept, copies named; a PDF of a plain and a
`/Rotate 90` page marked up, saved and opened again with PDFium: Square, Circle, Line (its ends
read back), FreeText, the crop box, the pages drawn with the marks where they were put; the
questions starting on Cancel), of the SDK and of `spatiand-storage`; `cargo check --workspace`;
`cargo ndk -t arm64-v8a -P 34 check` of SpatiLoupe, the SDK and the storage client. Poppler reads
and draws the PDFs written, the Line with its arrow. The headless room, dark and light: the
toolbar, the colours and the weights, a box, a circle, an arrow and words on a picture, a crop
drawn and made, the questions, Save and Save a copy (the copy opened, the file written over), a
TIFF that is only copied, a PDF marked up and saved, a PDF page cropped; and with the real storage
service and a scratch alias remote, a picture and a PDF saved over themselves and as copies and
read back whole. **Not done or not seen:** the Mac -- its build and tests are prepared in
`~/Developer/Spatiand-markup` on littleotter (`markup-test.sh`) and were not run, the owner being
at that Mac in the day (CLAUDE.md: it compiles at night or when he says so); the Deck and the Beam
Pro themselves, and the glasses; a HEIC or AVIF copied (the code path is FFmpeg's, as their
viewing is); an encrypted PDF (its arrows stay Ink by design, not tried). Both were taken up in the
second round, below.

## 2026-11-19: SpatiLoupe's markup, second round

The owner, of encrypted PDFs and a HEIC copy: "test it"; of pictures deeper than eight bits: "can
it be preserve?"; of a JPEG's HDR gain map: "can it preserve too?". The same code everywhere.

**Encrypted PDFs** (`pdf.rs`, `view.rs`, `annotate.rs`). A PDF that needs a password to open asks,
in the middle of the window: "<name> is locked", "Enter its password to open it.", a field of dots
(the SDK's `Field`, secret); Enter opens, Escape gives up ("<name> is locked with a password."), a
wrong one says "That password does not open it. Try again." and empties the field. A PDF locked
by a certificate says SpatiLoupe cannot open it. The password goes to the PDF's own thread
(`Ask::Unlock`), which alone keeps it while the document is open -- to open the file again when
markup is written -- in a `Secret` wiped from memory (zeroize) when let go of; it is wiped from the
field at Enter, never logged, and `describe` says only "This PDF is locked with a password, which
it asks for." A document saved, or its copy, is opened again with it, handed on once. Its
permissions are kept to as Preview keeps them, read from PDFium itself (`FPDF_GetDocPermissions`,
the security handler's revision; pdfium-render gives neither for AES-256): notes not allowed (bit
6) -- the Markup button and Command-Shift-A say "The owner of <name> does not allow marking it up:
its permissions keep notes out." and the tools do not come out; notes allowed and the pages not to
be changed (bit 4) -- markup without Crop. Opened with the owner's password, all is allowed. Info
shows the security. Saved, it stays encrypted the same way, with the same password and
permissions: PDFium's incremental update writes what it adds through the document's own crypto
handler (RC4, AES-128, AES-256) and keeps its /Encrypt and both halves of its /ID (read in its
source, `core/fpdfapi/edit/cpdf_creator.cpp`); an arrow stays Ink there, as before. Test PDFs:
`crates/spatiloupe/testdata/encrypted` (qpdf; `make.sh`): RC4-128, AES-128, AES-256, owner's
password only -- one with notes not allowed, one with the pages not to be changed -- and with a
password to open, one not ASCII.

**HEIC, AVIF, JPEG XL and JPEG 2000 copies.** Tried with pictures made on deepmagpie
(`crates/spatiloupe/testdata/pictures`, `make.py`): it has no HEIF encoder (libheif has only its AV1
plugins, ffmpeg writes no HEIF), so the HEIC's container is written by hand around x265's HEVC
(`heif.py`, to ISO/IEC 23008-12) -- including an iPhone-like one: a grid of four tiles, stored on its
side and turned by `irot`, Display P3 as an ICC profile and as nclx (BT.601, full range), Apple's
Exif with orientation 6. What failed, and was put right: the colours -- the scaler took every YUV
picture for BT.601 at studio range, so a BT.709 HEIC's and a full-range AVIF's colours were off in
the window, its tile and its copy (spatiand-media's stills now give it the frame's matrix and
range, and make sixteen-bit RGB themselves by H.273's matrices, the scaler's own being wrong at
sixteen bits); the iPhone's Display P3 profile, which FFmpeg does not keep (read now from the
HEIF's own `colr` box); and its Exif, dropped from a copy in another format (kept now, upright).
Not tried: a HEIC from a real iPhone or a Samsung phone (none here).

**Depth** (`depth.rs`). The marks are painted at eight bits (tiny-skia's) into a layer of their own
at the picture's size and laid over the picture at its depth: where the layer is clear, the
picture's samples are kept to the last bit; where it is not, the mark's colour is first put on the
picture's curve -- as it is for sRGB, as light for floats, as PQ or HLG at paper white (203 nits,
HLG's 75 per cent) for HDR -- so a red box is the same red in each. A grey picture marked becomes a
coloured one of its depth. Written: PNG at eight or sixteen bits; TIFF over itself as it was read,
by the tiff crate (the image crate's own TIFF library; the image crate's encoder writes only
uncompressed TIFF and none of its tags): its compression (none, LZW, Deflate, PackBits) and
predictor, resolution, ICC profile, XMP and descriptive words. A TIFF holding more (pages, Exif or
GPS, IPTC, Photoshop's layers, CMYK, planes apart, JPEG compression) is only copied: a 16-bit PNG,
or a TIFF of its floats. OpenEXR over itself as it was read, by the exr crate: every channel of its
layer (Z and the rest) turned and cropped alike, their types (half, float, uint), compression,
blocks and attributes kept; one of several layers, deep, mip-mapped, sub-sampled or with a display
window not its data's is copied as the image crate writes one (a layer of floats). Radiance HDR
over itself with its own header's lines (exposure, primaries, software); one in XYZ only copied. A
copy of a 10-, 12- or 16-bit HEIC, AVIF, JPEG XL or JPEG 2000 is a 16-bit PNG without loss, its ICC
profile kept -- or, where it names its colours instead (nclx), their code points in a cICP chunk,
which keeps an HDR10 picture HDR. Profiles are kept wherever the format carries one. The marks are
put in the picture's own primaries, as the window shows them (a red box on a Display P3 or BT.2020
picture is that space's red); converting them by the profile is a later job.

**HDR gain maps** (`gainmap.rs`, written by hand to the specs: no maintained Rust crate for it is
in the tree, and none was added). An Ultra HDR JPEG (Android's) or an ISO 21496-1 one carries after
the picture a smaller JPEG -- how much brighter each part is on an HDR screen -- named in the MPF
index, its meaning in its own XMP (`hdrgm`) and/or ISO 21496-1 block. Saved, it goes through the
same turn and crop at its own scale, after the camera's orientation; where marks are drawn it is
set to no boost (log2 gain 0, from its least and most gain and gamma, per channel) and a pixel
further, which a reader's smoothing reaches, so the marks look as drawn rather than blown out; the
JPEG is written as libultrahdr lays one out -- the picture with its Exif, profile and XMP (the gain
map's new length in its container, the orientation upright), its ISO version block, a new MPF
index, then the gain map with its own XMP and ISO block. A gain map of another kind (Apple's own
before ISO 21496-1, its meaning in the maker notes), one whose description or picture does not
read, or a JPEG that says HDR with no index, is not carried: the picture is saved SDR and the
question says so -- "Replace <name> with the edited picture? Its HDR layer will be lost:
SpatiLoupe cannot carry it over. This cannot be undone." -- and Save a copy, otherwise never asked,
asks "Save a copy of <name> without its HDR layer? SpatiLoupe cannot carry it over." (Cancel lit).
A HEIC or AVIF with a gain map (Apple's auxiliary picture, ISO 21496-1's `tmap`), whose copy is a
JPEG or PNG, asks the same. An ordinary JPEG saved now keeps its XMP (rating, keywords), upright.

**Checked** (deepmagpie): SpatiLoupe's tests, 135 (the first round's 115 and 20 new); spatiand-media's
74; `cargo check --workspace`; `cargo ndk -t arm64-v8a -P 34 check` of SpatiLoupe. The locked PDF's
question and permissions in the view's tests (its thread played); the six encrypted PDFs checked
with qpdf (`--show-encryption`, `--check`) and poppler. Five copies (the iPhone-like HEIC, a BT.709
HEIC, an AVIF, a JPEG XL, a JPEG 2000) opened as shown, colours within 12 at a hundred points, the
iPhone's profile and Exif carried. A 16-bit PNG's low bits, a 16-bit grey PNG, an OpenEXR's light
above 1 and its Z, a Radiance HDR's header, a 16-bit LZW TIFF as read and one of two pages copied,
10-bit HEIC and AVIF, 16-bit JPEG XL and HDR10 AVIF copies to 16-bit PNG (cICP for HDR10). An Ultra
HDR JPEG made in the test (libultrahdr's layout), turned, marked and cropped: the gain map turned
and cropped with it, 0 under the marks, the index and metadata reading again; read independently by
Pillow's MPF reader. The headless room, dark and light: the two HDR questions, a 10-bit HEIC's
foot and its 16-bit PNG copy opened, an Ultra HDR JPEG saved over itself (two images still).
**Not done or not seen:** the tests that need PDFium (each encrypted PDF opened with and without
its password, marked up, written, opened again: the same /Encrypt and permissions, no note's
string in the clear, the notes read back; the thread asked, told wrong, opened, saving, the copy
opened with the password handed back) were written and not run, and the locked PDF's question not
pictured in the room -- fetching PDFium (`tools/fetch-pdfium.sh`) was refused on deepmagpie that
day; they pass over without it, and are to be run where it is. A real phone's Ultra HDR or iPhone
HEIC, and an Android phone, Chrome or macOS showing a saved one as HDR (none here); the Mac, the
Deck, the Beam Pro and the glasses.

## 2026-11-27: SpatiLoupe's picture tools are Chromium's

The owner: "webview, chromium tools. spatiloupe tools match chromium, if not exists box circle
arrow crop, add for pictures. but uniform design language" -- and then of PDFs, which SpatiMesh is
to show with Chromium's own panel restyled: "yes restyle". So a **picture** is marked up with the
tools of Chromium 157's PDF viewer, in its colours and sizes, with SpatiLoupe's own besides, all in
the SDK's look; a **PDF keeps the tools it had** (below) until it moves to SpatiMesh -- which it did
the same day: a PDF's tools are now Chromium's own, in SpatiMesh's viewer inside SpatiLoupe's window,
and what this section says of PDFs is how it was ("2026-11-27: SpatiLoupe's PDFs, shown by
SpatiMesh's viewer", below).

| Tool (bar order) | On a picture |
|---|---|
| Select | as before; a line drawn by hand is chosen by a press on it, moved, recoloured, resized, deleted |
| Pen | a line by hand, round at its ends and turns (Chromium's pen tip), smoothed a little through the middles between the pointer's points; a press is a dot. Stays in hand |
| Highlighter | an upright square tip (Chromium's corner rounding 0), laid on see-through (below) |
| Eraser | takes away whole pen and highlighter lines, boxes, ovals and arrows it touches -- never words (Chromium's `EraseHelper`) -- a drag one step to undo; it reaches Chromium's 3 either way, never less than 8 of the window's pixels, to be aimed by a ray |
| Text | Chromium's text colours and 16 sizes; the face button ("Aa") opens Font (Sans Serif, Serif, Monospace), Styles (bold, italic: the two Chromium 157 offers; underline and strikethrough are behind a flag it leaves off) and Text alignment (left, center, right). One line held by its alignment: from the place pressed, about it, or up to it; a size or face changed keeps that edge or middle, an alignment changed moves the words about it |
| Box, Circle, Arrow | as before, in the pen's colours and sizes |
| Crop | as before |

**Chromium's values, kept as its own** (`markup.rs`, from `chrome/browser/resources/pdf` and
`pdf/`): the pen's 20 colours, the highlighter's 10 and words' 20 by their hex
(`PEN_COLORS`, `HIGHLIGHTER_COLORS`, `TEXT_COLORS`), the pen's sizes 1, 2, 3, 6, 8, the
highlighter's 4, 6, 8, 12, 16 and words' 6 to 100 as numbers, typeface and alignment by Chromium's
names; its first choices (pen black 3, highlighter `#f28b82` 8, words black 12 sans serif from the
left). Chromium's sizes are CSS pixels of a page at 100 per cent (`pdf_ink_transform.h`), three
quarters of a point; on a picture they are scaled by its shorter side against an A4 page's 595
points, so a size looks on a photograph as on a page (the pen's 3 is 11.4 pixels of a 3024-short
photograph). The colour, size and face buttons follow what is in hand: the pen's (which a box, an
oval and an arrow share), the highlighter's, the words'; with a note chosen, its own.

**The highlighter multiplies** what is under it by its colour as Chromium shows it on white (its
`blendHighlighterColorValue`: 40 per cent over white): on white paper it is Chromium's highlighter
to the pixel, on a photograph what is under it shows through as through a highlighter's ink. The
marks are painted as two layers when they are laid over a picture later -- the marks, and what the
highlighters multiply the picture by (`ink::Layers`), what was under a highlighter in the first
multiplied too, so the order of drawing holds -- the window laying the second with a multiplying
blend (`Painter::image_multiplied`, new in the SDK) and a save on the picture's own curve
(`Curve::multiply`: sRGB as the window does it, light itself for floats, PQ and HLG). An HDR gain
map is not cleared under a highlighter, which tints the HDR picture as it does the SDR one.

**The bar** (the SDK's look): the nine tools, then the colour (a grid of the palette in hand, five
across, a highlighter's shown on white as Chromium shows them), the size (a brush's five as lines
of their thickness, square-ended for the highlighter, as Chromium's size icons; words' sixteen
numbers four across) and the face; undo, redo. Nothing moves as tools change: each button keeps
its place, drawn only where it can act, and the glass ends after the last one drawn. In a popup the
arrows move a glow (the room's sign of where the keys are), Enter or Space chooses, Escape closes;
the face panel stays open as its choices are made. Under the pointer on the picture: the pen's
dot, the highlighter's square, the eraser's square, at their sizes. Words being typed are on a
pane of glass, readable over a white page (they were not), in the face they will have, set about
the place pressed as their alignment says. New in the SDK: the icons Pen, Highlighter, Eraser,
Typeface, Bold, Italic, AlignLeft/Center/Right; `Button::draw_bare` (a round button for a colour, a
weight, a number); `Field::align` and `Field::face`; `Painter::set_face` and spatiand-render's
`TextFace` (the machine's serif or monospace, bold, italic: the room's own sans serif unless set,
and again at every picture's start).

**A PDF** keeps Select, Crop, Text, Box, Circle, Arrow, Preview's seven colours in a row and the
three weights, as before (the colour popup has the new glow and ring). A mark with a line by hand,
which a PDF is not given for now, is still written properly: an Ink annotation, a highlighter's at
Chromium's 40 per cent (`/CA`); words' typeface, bold, italic and alignment go into their FreeText.

**Checked** (deepmagpie): SpatiLoupe's tests, 163 (20 new: the palettes hex for hex against
Chromium's source, the sizes on a picture, the eraser against lines, shapes, a dot and words,
an erase one step to undo and redo, a line moved, turned four times round and chosen by a press on
it, the smoothing, a highlighter's square tip; a pen's round ends and dots painted, the
highlighter on white equal to Chromium's, black staying black, the two layers laid on a picture
equal to painting on it in order; typefaces, bold, italic and centred lines; the bar's tools, the
pen and the eraser driven by the pointer, words' face and alignment kept through size changes,
the popups by keys; a picture saved with a pen's line and a highlighter, a 16-bit PNG highlighted
at 16 bits; a PDF given lines by hand and set words: Ink annotations, drawn by PDFium with the
highlighter at 40 per cent over the page equal to a picture's), the SDK's 65 and spatiand-render's
88 (one new: a face set and set back). The headless room, dark and light: the bar with each tool,
every popup, a pen line, a highlighter over the paper's lines and on into a photograph, dots, a
box, a circle, an arrow, and words typed and kept in Serif bold centred; the brush tips; one
eraser sweep across lines and words (the words stayed), undone and done again; a quarter turn; a
copy saved and opened; the window's highlighter (the GPU's multiply) against the saved copy's (the
CPU's) at six places: within one level. A PDF marked up and saved as a copy as before. **Not
done:** the Mac, the Deck, the Beam Pro and the glasses.

## 2026-11-19: Live Text -- the text in pictures, PDF pages and paused films

*Since 2026-11-27 a PDF's text is SpatiMesh's viewer's, which shows it inside SpatiLoupe's window: a
page's own text, and a scanned page's words read by hemera with the room's AI settings (SpatiMesh's
patch 0037, docs/spatimesh.md), chosen, copied and found there, and translated between the two
languages, or read when asked, from the viewer's menu (patch 0038). What this section says of PDF
pages in SpatiLoupe is how it was.*

The owner: "I want it can select text from images (also on image of pdf)... even non latin, unicode
character. Like apple preview."; "spatireel also can be treated same too... so when play video, any
text, when paused, can be selected"; "read automatic"; and of translating, "2 language... primary and
secondary... the selection in primary, translate to secondary. other, translate to primary". He had
found SpatiPal could not give him one field of an ID card to copy. One piece in the SDK, used by both
applications, the same on the Deck, the Beam Pro and the Mac; hemera reads (`POST /v1/ocr`, its
`docs/ocr-api.md`), the room's AI settings say how (`spatiand_app::ai`: hemera's address, the reading
and everyday models, the first and second language, "read text in pictures by itself").

**What the buddy does, in either application.** The text in a picture is chosen as text: a press
and drag on it chooses from grapheme to grapheme in reading order, across lines and blocks -- left to
right, right to left for Arabic, down a column for vertical Japanese, along a line photographed
askew; two presses choose a word, three a line, Shift runs on. A drag that starts off the text is the
window's as it always was (a pan, a swipe, a film's view turned); a press there lets go of what was
chosen. Command/Control-C copies it to the room's clipboard (lines one under another, blocks an empty
line apart, as hemera writes all of it), Command/Control-A chooses all, Escape lets go (before it
leaves). The right button, or a press held 800 ms (a pad's or a hand's), opens the text's menu at the
pointer: Copy, Select all, Translate -- the word there chosen first -- or Read the text, where the
pictures are read only when asked (the AI card's switch off). Translate puts what is chosen, or all,
into the other language by the rule (docs/ai-integrations.md) in a pane beside it: "In English", the
translation, Copy and Done; Escape, Enter or a press beside it close it. "Copied." for five seconds.
The line under the pointer is lit faintly -- the hint that there is text there, the room's pointer
being cast from the head -- and a word hemera was less than 0.9 sure of has a row of dots under it in
`look::unsure` (the room's amber, deepened in the light look), on a halo, seen on a dark picture and
on white paper: an ID number copied wrong is worse than none.

**The SDK's piece** (`crates/spatiand-app/src/live_text`). `ReadText` is one picture's text in
reading order, each `Line` with the side it is read along and the side opposite, from where reading
begins to where it ends (hemera's corners 0 to 1, or 0 to 3 for right to left), and each extended
grapheme cluster's place as a fraction of the way along both -- so a stretch of a line is the
quadrilateral between those fractions of its two sides, true for a photo taken askew; a press is
found on its line by the quadrilateral's own coordinates (inverse bilinear), never inside a grapheme;
`Line::across` makes one from glyph places (a PDF's characters, a subtitle as drawn); `mapped` moves
a reading of a copy onto the picture itself. `Mapping` is where the picture's pixels are on the
window -- its EXIF orientation (hemera reads stored pixels), quarter turns, a crop, zoom and pan --
one affine map, undone exactly. `LiveText` is the buddy's part above: `input` (saying `Pass`,
`Taken`, `Tapped` -- a press let go of where it went down, the application's own tap -- `Copied`,
`Read`), `context` (the right button), `tick` and `next_wake` (the press held, the translation
coming), `draw` over the picture and `draw_over` over the controls (the menu, the pane, the pill for
"Reading the text…", what was done or went wrong), `described` for the room's speech (`HEADING`, then
the text with each unsure word `[?like this?]`). `Reading` reads a picture on a thread of its own --
the picture made on that thread, a 4K frame's PNG being no job for the one that draws -- with the AI
settings as they are, and calls hemera off when dropped; `Picture::file` sends a file as it is (a
photo, never remade from its pixels), `Picture::png` pixels as a quickly made PNG; `within_limit`
keeps a picture under hemera's 50 million pixels, the only shrinking. `Translating` likewise. The
Painter gained `fill_quad` (the one shader, a convex quadrilateral with rounded corners in its own
frame) and `places` (each glyph of a line, from spatiand-render's `TextRenderer::places`, shaped and
not painted); the icons Translate and Select all. Beside dictation's client, spatiand-voice's
`hemera::ocr` is the call itself -- the picture whole in a part `image`, the options as JSON (the
buddy's two languages then `auto`, characters, orientation 0 where it is known, the reading model or
hemera's choice), refusals in hemera's words with their status, a 503 waited out once for its
Retry-After, each reading on a connection of its own, shut to call it off (hemera stops when its
connection closes) -- and `hemera::translate` the translation. Nothing of a picture or its text is
logged, here or by hemera: sizes, times and counts; what is read is kept in memory only.

**SpatiLoupe** (`view/lens.rs`). A picture is read by itself once it has stayed on the window a third
of a second -- not while it slides through the strip; slid away from or left, its reading is called
off. Sent: the file itself where hemera reads its kind (JPEG, PNG, WebP, TIFF), stood upright here by
its EXIF orientation; over 50 million pixels, made smaller as a JPEG; HEIC, AVIF, JPEG XL, JPEG 2000,
a drawing or a still GIF as its pixels, a JPEG of a photograph's (quality 92) and a PNG of the rest,
the buddy's turns made on them undone; a stereo pair in one frame, its left eye; a moving picture and
an object, not at all. Kept for the session by the file's path, size and time, in memory only: coming
back to a picture shows its text at once, and the same name written again since is read again. The
text follows the picture through quarter turns, markup's crop, zoom and pan; a pair's, read in one
eye, is let go of when it is turned. A PDF page with text of its own is its own characters and boxes,
PDFium's (`Ask::Letters`, run by run; nothing read); one with next to none (a scan), or turned by its
/Rotate, is drawn at 300 dots to the inch within hemera's limit (`Ask::Scan`) and read -- the page on
show only, one scrolled past let go of. While markup's tools are out the text is not chosen. "Reading
the text…" at the foot while it is read, over the strip; what went wrong once, in words, and not again
for every picture after until a reading comes. The controls stay while the text's menu or
translation is open. Its description has the text read.

**SpatiReel** (`play/lens.rs`). A flat film paused on one frame for half a second has that frame
read: taken at its own height and as wide as it is seen (1080p to 4K; a DVD's frame unsqueezed; one
eye of a film with two, at its true shape), upright, by drawing it once with the film's own screen
into a picture of that size and reading that back off the GPU -- one way for a hardware frame on
every platform (VAAPI, VideoToolbox, MediaCodec) and for one in memory -- then sent as a PNG,
orientation 0. Playing on, or moving to another frame while paused, calls it off and lets go of its
text; a film in the sky (VR180, 360), or looked about in, is not read. A subtitle on show in words is
chosen from its own words where they are drawn; nothing is read for it (a picture subtitle is not
chosen). The controls' rules, and the subtitles under the pointer: a tap on the text does what a tap
on the picture does -- puts the controls away, or brings them up -- once it is known not to be the
first of two; a press, a drag or a double press on the text does not bring them up, nor a key the
text acts on, nor the room's word that the hands stirred for those (it comes a frame or a few after
each press and key, and for a press before the press itself: the pointer resting on the text is taken
as the text's), as the controls coming up would lift the subtitles from under the pointer; the
subtitles are held where they were while a press on them goes on or a second may come; the text's
menu and translation leave the controls as they are. "Reading the text…" and what went wrong are said
in the piece's pill, over the controls when they are up. Its description says it is paused and has
the frame's text.

**SpatiPal** answers from that text: when the window looked at is SpatiLoupe's or SpatiReel's, its
description is asked for with every request, and the text read in its picture goes with the buddy's
words, marked as on screen now and exact (docs/ai-integrations.md). Its answers have a Copy button
beside them under the pointer.

**Times, against deepmagpie's hemera** (warm; the whole request as SpatiLoupe makes it, nearly all of
it hemera's own): a phone screenshot 1170x2532, 1.0 s; 1080p frames 0.7-1.0 s; 1440p 1.1 s; 4K frames
2.8 s; a 12-megapixel photo (the ID card, askew) 4.0 s; an A4 page at 300 dpi 4.5 s; a two-column
article 3.7 s; short scripts 0.4-1.2 s. A paused 1080p frame taken off the GPU in 28-34 ms, its PNG
1.6 MB, read in 0.85 s. A translation 0.4-0.7 s (two requests).

**Accuracy, against the test set's truth.json** (`live_text::truth`, every test picture as the
applications send it, each true line's text against the read lines inside it, chosen whole and copied
through the piece): 376 of 432 lines exactly as their truth, 1.47% of characters wrong, 1.06% leaving
spaces aside. Exact: both screenshots, the A4 page, the article, small print, the slanted photo, all
three turned pictures, low contrast, both receipts (a row read as its item and its price). What
differs is hemera's known gaps: spaces dropped (after a form's colons, ": 3171..." read ":3171...";
between Arabic words), a vertical Japanese line's 、, full-width brackets read half-width, a Devanagari
anusvara, a Cyrillic word read as Latin ("рейс" as "pec"), and signs in video frames missed or cut
("PHARMACY" and "OPEN 24 HOURS" in the low-light frame, "편의점" in the 4K Korean one); the street sign
photographs are the worst, at 15-20%.

**Checked** (deepmagpie): the client's tests (options, hemera's own example answer, every refusal,
Retry-After, the form, and against a stand-in hemera: a 503 waited for and asked again, a reading
called off hanging up at once, hemera not there); the piece's tests (graphemes with combining marks,
flags, skin tones, Thai and a ZWJ family; choosing across lines and blocks; unsure words; hits and the
nearest place; glyph places, Arabic from the right; quarter turns, the eight EXIF orientations, zoom
and pan there and back, a crop; a drag, two and three presses, Select all, Escape, a tap, a press held
and its release, the menus; a turned picture); against truth.json every line of ar, ja_vertical,
rotated_90/180/270, ktp_photo, slanted, screenshot_light and mixed_scripts -- all of a line is its own
corners, its graphemes run the way it is read, each grapheme's middle is found to be it, an askew
line's stretch is the same fraction of its top and its bottom; SpatiLoupe's (the mapping through turns
and a crop, the description, markup taking the presses, a pair's text let go of, a file read this
session, a page's own characters, a scan asked to be drawn once, a photo stored on its side stood
upright), SpatiReel's (which films are read and at what size), SpatiPal's; `cargo check --workspace`;
`cargo ndk -t arm64-v8a -P 34 check` of the SDK, spatiand-voice, SpatiLoupe, SpatiReel and SpatiPal.
In the headless room (scratch folders, deepmagpie's hemera), dark and light: SpatiLoupe on the light
screenshot -- read by itself and described, a drag across two lines copied, a word by two presses,
the menu, a three-line message translated "In English" with its code kept, all chosen and copied; the
ID card photographed askew, the NIK chosen on its slant and copied; Arabic chosen from the right;
vertical Japanese down one column into the next; SpatiReel on a 30-second clip made with ffmpeg from
video_1080_h264_id.png -- paused, read, a sign chosen and copied, the menu, the description with
"Jl." marked unsure -- and the same with a subtitle beside it, light: a drag along the subtitle
copied, a word of it by two presses, the menu, its translation; SpatiPal beside SpatiLoupe on the ID
card, asked by a voice "Pixel, what is the NIK on this card?" (made by hemera's voxcpm2): given the
card's text, it answered "The NIK on this card is 4188889534495509." -- truth.json's number -- in
1.3 s; a chat's answer copied by its button.

**Not done or not seen.** The PDF parts with PDFium: a page's own characters, a scan drawn at 300 dpi
and read, and their pictures in the room -- PDFium for Linux is not on deepmagpie (third_party/pdfium
has android-arm64 and mac-x64) and was not to be fetched; the test that needs it is written and passes
over without it, and a scanned page made from page_a4.png (with Pillow) waits to be opened where
PDFium is. The Mac, the Deck, the Beam Pro and the glasses: the same code, not run there (the Mac not
built); a hardware frame's read-back (VAAPI, VideoToolbox, MediaCodec) -- the frames here were
FFmpeg's in memory, drawn the same way. A stereo pair's text drawn in the right eye at the left eye's
places (no disparity), not looked at. A picture subtitle (DVD, PGS) is not chosen. Workarounds,
named: the translation is two requests (the language, then the translation into the one the rule
gives) because the everyday 4B model did not keep to the rule in one -- the proper way is a model that
does, or hemera translating into a language it is given; pictures in kinds hemera does not read go as
a JPEG or a PNG made here -- properly hemera would read HEIC, AVIF and JPEG XL itself; SpatiReel takes
the room's `hands` while the pointer rests on the text for the text's -- properly the room would say
which press a `hands` is for; a subtitle's glyphs are placed from where its first glyph's ink is
taken to begin (side bearings not known), a pixel or two off.

## 2026-11-27: a window inside another's -- the room's web view

The owner: "the build true webview, spatiloupe use webview for chromium best for. this can be useful in
future". Wayland has no way to show one application's window inside another's, so the room does it, for
any of its applications: a host keeps a **place** in its window, and another application's window is the
place's inside -- drawn there, pointed at and typed into there, hidden, moved, pinned, faded and closed with
the host, its sound heard from the host's place. First use: SpatiLoupe showing a PDF with SpatiMesh's own
viewer (the owner chose Chromium's tools for PDFs, and SpatiLoupe's picture tools matching them).

**The protocol** (`spatiand_xr_v1` 13; its notes are the XML's): `spatiand_xr_surface_v1.get_embed` makes a
`spatiand_xr_embed_v1` on the host's window, which is told an unguessable `token` at once and sets its
`rect` (in the host surface's coordinates, double-buffered with the host's commits); the window to go inside
says `set_embedded(token)` before its first commit and is offered the place's size; the two talk with
`send`/`host_message` and `post_to_host`/`message`; `attached` and `detached` say when a window comes and
goes. `ask_system`'s `open_embedded` starts SpatiMesh into a place of the asker's own (patch 0035:
`--spatiand-embed=<token> --app=<address>`, an application's window with no tabs or address bar). A
window that comes naming a place taken away before it came is asked to close as it arrives, never shown;
a SpatiMesh too old for places (bound to `spatiand_xr_v1` before 13), whose window of its own comes
instead, is told to the waiting place with `refused` and its reason, as that window arrives
(`embed::came_without_place`, 2026-11-27).

**In the SDK:** `App::embed(window)` (the token is waited for, so it can be used at once),
`set_embed_rect`, `show_page(embed, address, profile)` for a page of SpatiMesh's (a `file:` address shows a
PDF in Chromium's viewer), `embed_send`, `embed_focus`, `close_embed`, `embed_token` -- a program the host
starts itself with that in `SPATIAND_EMBED_TOKEN` opens its first window as the place's inside by itself --
and on the inside's side `post_to_host`; the events `EmbedAttached`, `EmbedDetached`, `EmbedMessage`,
`HostMessage`. One page per place: to show another, close the place and keep a new one.

**In the room** (`crates/spatiand/src/embed.rs`): the inside keeps its number in the layout -- what is keyed
by it, its sound above all, goes on -- and loses its place, so it is in no list, switcher or account the
assistant is given; `scene::collect_windows` draws it with its subsurfaces and its own menus in the host's
pixels at the rectangle, over the host's own picture and under the host's menus, as a menu is drawn
(`push_guests`, `push_popups`); a press in it gives it the keyboard and a press elsewhere in the host gives
it back (`embed::pressed`, from `PointerState::button`, which every room's backend presses through). On the
Mac's desktop (2D mode) the inside is a view in its host's Mac window (`SP_DESK_EMBED`).

**Tried** in deepmagpie's snapshot room: `tools/spatiand-embed-e2e.py` (the SDK's `examples/embed.rs` as
host and inside) passes its thirteen checks -- the place, the size offered first, the keyboard in and back,
messages both ways, the room's picture with the inside at the place; `examples/embed --page file:///…pdf`
shows SpatiMesh's PDF viewer in the place on the Deck build of Chromium 157; on littleotter, `Spatiand
--selftest-desk <examples/embed>` showed the inside in its host's Mac window in 2D mode, following a resize.
SpatiLoupe shows its PDFs this way (the next section but one). **Not yet:** the Beam Pro's and the Mac's
builds of SpatiMesh with patch 0035, the glasses.

## 2026-11-27: a notice from an application

An application with no window to say it in -- the chooser's sender, saving a file to a remote after
its window has gone -- puts a notice on the room's card: `App::notify(app, summary, body)`, which is
`spatiand_xr_v1.ask_system`'s `{"do": "notify", ...}` (version 13; Chromium's copy has the note too,
patch 0020). The room shows it as the system's own notifications are shown, for the same glance (8 s),
on the card each platform has (`notices::post_own`): the Deck's notification server's
(`notifications::post_own`, which tells a D-Bus notification it pushed off the card that it is over),
the Beam Pro's listener's, the Mac's banners'. Each application has one notice at a time (its key is
`own:<app>`); pressed, it only goes -- on the Mac it is not taken for a banner to press. The sender
(`spatiand-choose --send`) says "Saved <name>" "in <remote>", or that it could not, and where the file is
kept.

**Tried** in deepmagpie's snapshot room: `examples/embed --notify "Saved report.pdf"` put "Embed test /
Saved report.pdf -- from the SDK's example" on the card; `tools/spatiand-choose-e2e.py` saw the sender's
own notice reach the card once it had sent a browser's saved file to a remote. Type-checked for the Beam
Pro and on littleotter for the Mac. **Not yet:** the Mac and the Beam Pro run, the glasses.

## 2026-11-27: SpatiLoupe's PDFs, shown by SpatiMesh's viewer

The owner: "the build true webview, spatiloupe use webview for chromium best for", and of the tools:
"webview, chromium tools. spatiloupe tools match chromium, if not exists box circle arrow crop, add for
pictures. but uniform design language". A PDF in SpatiLoupe is shown by SpatiMesh's own PDF viewer --
Chromium's, in the room's look (patch 0036), with its tools -- inside SpatiLoupe's window, in a place of
the room's web view ("a window inside another's", above). SpatiLoupe's own PDF code and PDFium are gone:
the only PDFium in the project is the one inside SpatiMesh's Chromium.

**What the buddy sees.** SpatiLoupe's bar stays along the top: Folder, the name, "PDF" and its size, its
place among the folder's files ("1 / 3") and the info button -- no Markup button and no Save, the viewer
having its own. Under the bar, from 12 below its foot to the window's edges, SpatiMesh's viewer: its
toolbar (pages, zoom, fit, a quarter turn, annotate -- pen, highlighter, eraser, words -- undo, redo,
download, print), the pages' thumbnails, the pages. While SpatiMesh starts, "Opening in SpatiMesh…",
quiet, with the dots, where its window will be. If SpatiMesh's window goes while the PDF is still the one
looked at (closed, ended, crashed): "SpatiMesh has closed <name>." and **Open again**, which asks
SpatiMesh again, in a new place. The info pane, opened, takes its column at the right and the viewer
leaves it (Name, Folder, Size, "Shown by: SpatiMesh's PDF viewer", and a remote's copy). The window
resized, the place follows it in the same frame. Another file (the arrows, Home, End), the folder, or
SpatiLoupe closed: the place is let go of, and SpatiMesh's window with it. In the folder a PDF's tile is a
document.

**The keyboard.** SpatiLoupe's keys -- Escape to the folder, the arrows, Home, End, I -- act while
SpatiLoupe has the keyboard, as it has when a PDF is opened. A press in SpatiMesh's viewer gives the keys
to SpatiMesh (the room's doing, `embed::pressed`): its arrows turn its pages, its Control-F finds. A press
on SpatiLoupe's bar gives them back.

**How** (`view.rs` `Paper`, `main.rs` `Loupe::keep_place`). The view says the place it wants
(`View::place_wanted`): the PDF's `file:` address -- `place::file_url`, the whole path with every byte but
letters, digits, `-._~` and `/` written `%XX`, so that a space, a quote, `#` or `?` in a name stays the
name's and the room takes the address -- and the rectangle, in the window's own coordinates. The program
keeps it: `App::embed`, `set_embed_rect`, `App::commit`, then `App::show_page(place, address, None)`
(SpatiMesh in the profile it would open itself), and `close_embed` when another file is looked at, the
folder is gone back to, or SpatiMesh is asked again: one page to a place. SpatiMesh is asked only once the
PDF has stayed the one looked at for 0.3 s, at rest: one slid past on the way to another starts nothing.
While the carousel takes the PDF away or brings it, the place is hidden (a rectangle of no size keeps its
window, which the room tells it is away meanwhile, as a window put away: `embed::committed`) and the PDF's
tile slides as any file's does. A place let go of before SpatiMesh's window came
into it is closed at once: the room asks a window that comes later naming a place taken away to close as
it arrives, never shown (`spatiand_xr_embed_v1`, 2026-11-27 -- until then SpatiLoupe kept such a place
hidden for up to two minutes to close the window with it, a workaround now gone). `EmbedAttached`,
`EmbedDetached` and `EmbedRefused` say what the view shows.

**A SpatiMesh without the web view.** Until the 159 build, the installed SpatiMesh on the Deck, the Mac
and the Beam Pro has no patch 0035: given `--spatiand-embed` it takes no notice and opens the PDF as an
application window of its own. The room knows it as that window arrives -- a window of SpatiMesh's
application id naming no place, from a client bound to `spatiand_xr_v1` before 13, while a place waits for
SpatiMesh -- and tells the place (`spatiand_xr_embed_v1.refused`, the SDK's `Event::EmbedRefused`):
SpatiLoupe lets the place go, leaves that window be, goes back to the folder, the PDF's tile chosen, and
says at its foot for 15 s: "SpatiMesh opened <name> in a window of its own: this SpatiMesh cannot show it
inside SpatiLoupe yet." (`describe` says it too). A SpatiMesh that never comes at all (one that did not
start) is waited for 60 s (`NOT_COME`), and then the view says "SpatiMesh has not shown <name> here." with
Open again. (Until 2026-11-27 SpatiLoupe judged an old SpatiMesh by the time, 10 s, a workaround now gone.)
`tools/spatiloupe-pdf-e2e.py` has the SDK's example stand in for an old SpatiMesh (`embed --old-spatimesh`,
bound at 12 by the SDK's test-only `SPATIAND_XR_MOST`).

**A remote's PDF** (`place::fetched`). SpatiMesh is given files of this machine only, so a remote's PDF is
copied here first by the storage service's rclone (`operations/copyfile`, as the room's chooser fetches),
into the buddy's cache folder on the disk -- `~/.cache/spatiloupe/remote/<key>/<name>`, the Mac's
`~/Library/Caches/...`, Android's runtime folder, which is the app's `files/run` on the disk there (the
chooser's own rule, `spatiand-choose`'s `own::base`) -- "Copying it here from <remote>… 40%" said
meanwhile, and stopped if the buddy moves on. It is made in a folder of its own and moved into place
whole; keyed by the remote's path and its size and time, so that the same file opened again is
not fetched again -- since 2026-12-09 its size and time as the remote says them when it is opened
(`place::stamp_of`, rclone's `operations/stat`), not as the folder's listing said them a while before;
kept a day from its last opening, swept at the next copy -- never one that holds changes not sent, nor
one open now. The info pane says where the copy is. Its folder is marked with the remote's folder it came from (`.spatiand-place`, as the room's
chooser marks what it fetches; `spatiand_storage::mark_stands_for`, a copy kept from before marked as it is
opened again): SpatiMesh's Save as... begins in the folder of the file it was given (patch 0043), and the
room's chooser, asked to begin in the copy's folder, begins in that remote's folder instead (2026-12-05).
*Named:* this is the one thing SpatiLoupe keeps on disk, against the "No cache" decision at the
top; the alternative is SpatiMesh reading the file at the storage service's own address
(`Storage::url`), as its viewer reads a PDF on the web.

**Saving** is SpatiMesh's: its viewer's Save (the PDF with its annotations, or as it was) asks the room's
chooser (patch 0034), which reaches the storage service's remotes -- so a remote's PDF is saved back to
its remote by choosing that remote's folder there; the copy in the cache is not written back by itself.
Saved over on the remote, the PDF is another size or time, and SpatiLoupe fetches it anew next time.
*(So until 2026-12-04: since then the viewer's Save writes over the file it was given, patch 0040, and
SpatiLoupe sends a remote's copy back to its remote, `sendback.rs`.)*

**A remote's copy sent back** (`sendback.rs`; so since 2026-12-09, after a hunt through SpatiLoupe found
a save lost three ways).
* *Looked at when something happens.* The copies' folders are watched (`notify`, as the folder on show
  is), and the viewer's own `{"pdf":"saved"}` and `{"pdf":"clean"}` are heard: a copy is looked at then,
  once more a second later to see that it has stopped changing (`sendback::SETTLE`, one moment asked for
  each time, which the loop wakes for), and then sent. Until then every copy was looked at once a second
  for as long as SpatiLoupe ran. A send that failed is tried again a minute later, each failure asking
  for the one next try.
* *A change not sent is kept.* A copy found changed is marked in its folder (`.unsent`: the process that
  is to send it, and the remote's file) until it is on its remote. So marked it is never swept from the
  cache, and is shown again with its changes rather than fetched over ("<name> is shown with changes of
  yours that were not saved to its remote before. SpatiLoupe saves them there now."). What cannot be
  sent before SpatiLoupe goes -- the remote away -- stays in the cache, said in the log with where it is,
  and **the next SpatiLoupe to start sends it** (`place::unsent_left`; one marked by a SpatiLoupe still
  running is that one's), saying "Saved <name> to <folder>." at the folder's foot. Before, the edited
  copy was shown at the next start as if it were saved, never sent, and swept after a day.
* *Nothing on the remote is written over unseen.* What the remote's file was when the copy was fetched,
  or last sent, is kept (and written beside the copy, `.fetched`). A send asks the remote what its file
  is now and writes over it only if it is still that; one **changed elsewhere meanwhile is left as it
  is, and the copy is saved beside it as "<stem> (edited).pdf"** ("(edited 2)" and on), said in the bar:
  "<name> was changed in <folder> since it was opened here. Your changes are saved beside it, as <name>
  (edited).pdf." Later saves of that copy go to the "(edited)" file. A remote's file that is gone is
  written where it was.
* SpatiLoupe going takes its window away first, then sends what is unsent (a minute at most).

*Checked* by SpatiLoupe's tests, and through a storage service of the test's own over an alias remote
(`SPATILOUPE_REMOTE_PDF=remote:folder/file.pdf cargo test -p spatiloupe there_and_back -- --ignored`:
fetched, saved and sent, shown again unsent, changed there and saved beside). And in deepmagpie's
snapshot room, with the 159 build's SpatiMesh and a storage service of the test's own over an alias
remote (`tools/spatiloupe-pdf-e2e.py`, 2026-12-09: its 146 checks of before pass as they were, the
sendback cases with no wait changed -- a save is sent within the second after it settles -- and 28
more): `unsent` -- the remote's folder made read-only, the copy saved: "could not be saved to
scratch:Shared", the copy marked `.unsent`, the remote as it was; gone on from and come back to, "shown
with changes of yours"; quit, tried once more and left; opened again by a new SpatiLoupe, tried and said
again and shown with the changes, not fetched over; the folder writable again and SpatiLoupe started on
a folder of this machine: sent as it starts, "Saved far away.pdf to scratch:Shared." at the folder's
foot, the mark gone -- and `conflict`: the remote's file changed behind SpatiLoupe after the fetch, then
the copy saved: theirs untouched, "far away (edited).pdf" beside it, said, and the next save going to
that file. *Not tried:* a real cloud remote -- whether every kind says the same time for a file at two
asks (one that does not would have each save written beside as "(edited)", never lost). *Seen there and
left:* what a remote that refuses the write says is the service's number ("the storage service answered
405"), not a reason; and a new SpatiLoupe that tries a left copy as it starts says what came of that
over "shown with changes of yours", which is then never read.

**A folder that changes under the file looked at** (2026-12-09). The folder on show is listed again
when its watcher says it changed while a file is looked at too, not only on coming back: the view is
told its new place and neighbours (`Loupe::relisted_under_view`, `View::relisted`). Left for coming
back, as it was, the arrow keys went by the listing of when the file was opened: onto a file deleted
meanwhile ("This picture would not open: No such file or directory") and past files that had come --
found by `tools/spatiloupe-files-e2e.py`'s `listing`, which adds a picture just before and just after
the open one and deletes the one before it, then walks Left and Right. A file that would not open is
now also *described* by why (`View::describe`): the room's speech was told its name and size only.
The same rig's `probes` is the hunt's files in the room: the folder of them shows its tiles (an object's
tile is its cube, the huge drawing's is drawn), a drawing with a viewBox of thirty million a side is
drawn, an STL with corners 6e38 apart and a 3MF of four million items are refused in words, an OBJ
naming its `.mtl` forty times is drawn, and a 3MF's block beside its mirrored self is lit alike (with
`front_of` made to answer one way the mirrored block's upper faces go dark, and the check fails).

**Leaving a PDF with changes not saved (2026-12-05, patch 0042).** The viewer tells SpatiLoupe when it
has changes not saved, and when it has none, through the room (`post_to_host`, `Event::EmbedMessage`;
the words are in `view::View::viewer_said` and the 159 tree's `spatiand_place.ts`). The next file, the
folder, closing the window or Control-Q then ask "Save the changes to <name>? If you don't save them,
they are lost." -- Save (lit), Cancel, Don't save apart at the left (`ui::Confirm::three`), the viewer
hidden while it is asked. Save tells the viewer `{"do":"save"}`, exactly its Save button, and shows
"Saving <name>…" until it answers: saved, SpatiLoupe goes on (a remote's copy is then sent as any save
is); not saved, why is said (`Confirm::notice`, Done) and the PDF stays; no answer in 20 s, said too.
Don't save tells it `{"do":"discard"}` and goes on at its answer, or after 2 s. Control-S, the keyboard
SpatiLoupe's (its bar pressed last), is the viewer's Save where it is: `{"do":"save"}`, the viewer staying in
sight -- its own note says it saved -- and a reason it could not said as above. A window inside a place
closed with changes no host decided on -- an older SpatiLoupe, a host that died, or SpatiMesh closing the
window itself or quitting -- saves them first; what it cannot save is asked about by Chromium's own
question in the place, or at the room's close, where no one would see that, said in SpatiMesh's log as
lost; it is never held open behind a question no one can see (docs/spatimesh.md, patch 0042).

**What SpatiLoupe says over a PDF** (since 2026-12-05). The foot of the window is under SpatiMesh's
viewer while a PDF is shown, so what SpatiLoupe says there -- "Saved far away.pdf to scratch:Shared." as
a remote's copy is sent back, or what went wrong -- is said in its bar instead, after the file's name in
the kind and size's stead (`View::bar_detail`), for as long as it would have stayed at the foot.

**The room's speech** (`describe`): "The PDF <name>, shown by SpatiMesh's PDF viewer inside SpatiLoupe's
window." -- or being copied, being opened, closed, not shown and why -- followed by SpatiMesh's own account of
the page most on show, "Page N" and its words (a scan's too, once read): the room asks the window inside a
place as well as its host (`embed::ask_description`, 2026-11-27), and SpatiMesh describes a full-page PDF by
its own text (patch 0038).

**What went with SpatiLoupe's own PDF code** (`pdf.rs`, `annotate.rs`, `pdfium-render`, and the PDF half of
`view.rs`, `view/lens.rs`, `markup.rs`, `tools.rs` and `ink.rs`):

- SpatiLoupe's Box, Circle, Arrow and Crop, its seven inks and three weights, on a PDF: a PDF is marked
  up with Chromium's pen, highlighter, eraser and words, which Chromium writes into the PDF itself; shapes
  and a crop are pictures' only now. Annotations SpatiLoupe wrote before (Square, Circle, Line, FreeText)
  are shown by Chromium as the PDF has them.
- The PDF thumbnails in the folder grid and the strip: a PDF's tile is a document.
- SpatiLoupe's own password prompt for a locked PDF, and its keeping to a PDF's permissions: Chromium's
  viewer asks for the password, and keeps to them, itself.
- SpatiLoupe's find, contents, page field and zoom keys on a PDF: the viewer's own.
- Live Text on PDF pages: a page's text -- its own, and a scanned page's, read by hemera -- is chosen,
  copied and found in SpatiMesh's viewer (patch 0037), and translated between the buddy's two
  languages, or read when asked, from its menu (patch 0038). Not there: SpatiLoupe's dots under a
  word hemera was unsure of.
- On a desktop without the room (KWin on the Deck), or a room before `spatiand_xr_v1` 13, a PDF is not
  shown: SpatiLoupe says "SpatiLoupe shows a PDF with SpatiMesh's viewer inside its own window, which
  only Spatiand's room can do -- in the room, or on a Mac's desktop. Open it there." Opening it in a
  SpatiMesh window of its own there would be the way, which SpatiLoupe would have to start itself, there
  being no room to ask; not done.

**Packaging.** PDFium is in no package: `tools/fetch-pdfium.sh` removed; `mac/make-app.sh` no longer puts
`libpdfium.dylib` in the bundle's Frameworks, `android/build.sh` no `libpdfium.so` in the APK,
`tools/make-release.sh` no `lib/libpdfium.so`, licence or source note (SpatiMesh's entry names its PDF
viewer's PDFium among Chromium's parts), and `third_party/NOTICES.md` no row of it. A `third_party/pdfium/`
left in a checkout (deepmagpie's main one has android-arm64 and mac-x64) is no longer used and may be
deleted; `.gitignore` keeps it out of the history meanwhile.

**Checked** (deepmagpie): SpatiLoupe's tests, 148 (the PDFium ones and the PDF view's and Live Text's PDF
tests gone; new: the place's address and rectangle following the window and the info pane, hidden while
the carousel slides and not asked while it moves; no markup on a PDF; what is described; closed, and Open
again in a new place; a remote's PDF copied, failed and copied again; a PDF's tile a document; what the
folder says at its foot, and for how long; a file's address percent-encoded; a remote's copy made whole,
stopped, failed, kept, found again and swept); the workspace's apps built and `cargo check --workspace
--tests`; the Android type-check of SpatiLoupe. `tools/spatiloupe-pdf-e2e.py`, in the snapshot room with
the Deck build of Chromium 157 (`/media/shared/Linux/App/spatimesh-linux`, removed 2026-12-10; patches 0035 and 0036) as
SpatiMesh and a storage service of its own over an rclone alias remote: its 33 checks pass, and the
pictures were looked at -- the PDF in SpatiMesh's viewer under SpatiLoupe's bar; Right to a picture (the
place gone, the picture shown) and back (a new place); past the picture to the next PDF; the window made
1000 by 700 (the place followed); the info pane beside the viewer; a press in the viewer and the arrow key
turning its page, a press on the bar and the arrow key going on to the picture; the annotate button
opening Chromium's tools; SpatiMesh killed under it ("SpatiMesh has closed", then Open again, which showed
it again); back to the folder before SpatiMesh's window had come (SpatiMesh slowed by 8 s): it came into
the place kept for it and was closed with it, no window of its own; a SpatiMesh started without the place's switch, as one
without patch 0035: the PDF in its own window, left be, and SpatiLoupe back at the folder saying so; one
that opens nothing: the same; a remote's PDF copied into the cache and shown from its copy. **Not done:**
the Mac and the Beam Pro (their SpatiMesh with patch 0035 comes with the 159 build), the Deck itself, the
glasses; the light look; a real cloud or SMB remote, and a large PDF's copy; SpatiMesh's Save into a
remote; a locked PDF in SpatiMesh's viewer.

## 2026-11-27: films and songs shown by their covers

The owner: "bring mkvtoolnix and mp4box/atomicparsley/cover reading in subler to show media with cover,
including for spatishelf". None of those tools is shipped or called: what they write into a file is read by
Spatiand's own FFmpeg, through one function every app uses, `spatiand_media::cover::tile` (and `tile_file`
for this machine's files by their own names) -- the same code on the Deck, Linux, the Beam Pro and the Mac.

**Where it shows, and in what order.**

- **SpatiShelf**, every tile and every row of its list, this machine's folders and the storage service's
  remotes alike: a film's or a song's picture is the cover it carries; a film without one, a frame of it a
  little way in, as before; a song without one, its kind's mark, as before. Songs had no pictures at all
  until now (`Kind::pictured`). This machine's films are now opened by their own names (`proto::path_of`):
  one whose name is not UTF-8 was opened by its name made text, the name of nothing, and had no picture
  (now seen: a Latin-1 `Dun\xe9.mp4` and `Chanson \xe9t\xe9.mp3` show their covers).
- **SpatiReel**, this machine's folders: the same -- its cover, else a frame (`source::local`). No picture
  beside the film (a `poster.jpg`, `folder.jpg`) is looked for, as none ever was; were one ever honoured, it
  would come before the cover the file carries, as Jellyfin and Kodi put the buddy's own art first. A
  folder's shape follows what comes (`Browse::pictured`): this machine cannot say before a picture comes
  whether it is a poster or a frame, so a folder starts as wide as films are and takes the shape most of its
  pictures have once they come -- posters where its films carry covers. A picture of another shape is cut to
  the grid's, as a server's always were. A **server's** films (Jellyfin, Emby, Vibrefy, DLNA) keep the
  server's own pictures and their files are not read for one: the server has its own (Jellyfin takes the
  cover out of the file itself).
- **SpatiReel playing a song** shows the same cover: of several -- a front and a back, Matroska's four --
  the one the tile shows (`cover::chosen`), where FFmpeg's own choice was the first of two alike, the back
  cover in the test file. And it is decoded in software, as the tile is: the player gave a song's cover to
  the GPU's decoder like a film, and the Radeon's VCN refused a 4:4:4 JPEG ("Unsupported sampling factor"),
  so the song showed no picture at all while it played (seen with `examples/frame`: "no picture came";
  after, the front cover).

**How FFmpeg 9.1 gives each kind** -- its demuxers' sources read, and each kind made with deepmagpie's
`/usr/bin/ffmpeg` and opened by Spatiand's FFmpeg in `cover.rs`'s tests. Every one is an *attached picture*,
a video stream marked `AV_DISPOSITION_ATTACHED_PIC` whose picture is its `attached_pic` packet, there as
soon as the file is opened, before any packet is read -- except one Matroska case:

| Kind, as written by | What FFmpeg makes of it |
|---|---|
| Matroska attachment (mkvtoolnix, `ffmpeg -attach`) of type `image/jpeg`, `image/png`, `image/gif`, `image/tiff` | an attached picture, its `filename` and `mimetype` as tags |
| Matroska attachment of any other type: `image/webp`, the wrong `image/jpg`, `application/octet-stream` | **an attachment stream** (`AVMEDIA_TYPE_ATTACHMENT`, codec none), the bytes in its extradata, the same tags. Read too: a picture where its type or name says so and its bytes begin as a JPEG, PNG, WebP, GIF, TIFF or BMP's do; a font is not |
| MP4, M4V, M4A, MOV `covr` (AtomicParsley, MP4Box, Subler; QuickTime's `com.apple.quicktime.artwork`) | an attached picture for each picture in it; one marked neither JPEG, PNG nor BMP (type 0) FFmpeg passes over |
| MP3 ID3v2 `APIC` (also AIFF and WAV with an ID3 chunk) | an attached picture for each, its kind as `comment` ("Cover (front)", "Cover (back)", "Other"...) |
| FLAC `PICTURE` | the same |
| Ogg Vorbis, Opus (Speex, FLAC, Theora) `METADATA_BLOCK_PICTURE` | the same |
| WMA `WM/Picture`, APE tags' `Cover Art (Front)` | the same (not tried) |

**Which is the cover**, where a file carries several (`cover::rank`): Matroska's `cover`, a picture said to
be the front cover, or MP4's covr (which says nothing of itself, and is the cover); then `cover_land`,
`small_cover`, `small_cover_land` -- the portrait cover first, the owner's word for a tile, then the large
before the small, as 120 pixels made three times as large is a blur; then one named like a poster or of
ID3's kind "Other"; then any other picture -- a back cover, an artist, a logo -- before none; of two alike,
the first in the file. One that will not decode is passed for the next. A JPEG's EXIF orientation, which
FFmpeg's decoder gives as a display matrix, is obeyed.

**What is read.** Only what opening the file reads: the header, where covers are -- or an MP4's index at its
end, which FFmpeg seeks to. A remote's file, through the storage service's address, is read by FFmpeg's
`http:` asking a megabyte at a time while the header is read (`initial_request_size`), never "all the
rest", and giving up after 20 s of silence. A server of the test's own counting what it sent: the cover of
a 46 MB Matroska film cost 131 KB in one request; of a 69 MB MP4 with its index at the end, about 200 KB in
two; a frame of a 46 MB film without a cover about half a megabyte in four. Through the real storage service
(an rclone alias remote), the cover of a 46 MB film: rclone counted 885 KB. A song without a cover is known
for one by its header alone: no frame is looked for in a file with no pictures of its own.

**The storage service reads ahead.** rclone's VFS, which serves the storage service's `/dav/` (cache mode
off), puts a read-ahead of `--buffer-size` (16 MiB by default) on every file it opens to read
(`ReadFileHandle` ... `WithBuffer`), whatever part was asked for. A file smaller than that is read whole by
it, a larger one as far as the read-ahead gets before the request ends: the ten files of the test folder
(34.6 MB) had the service read 47.8 MB from the disk for their tiles, most of it for the two films without
covers, whose frames take four requests each. That is the storage service's way with every remote read, as
it was for the frames before; nothing of it is changed here. **The proper way** is the storage service not
reading ahead for a request with a bounded range -- a VFS without the buffer for those, or the buffer
turned down -- which is a decision about its reads for playing films too.

**Also:** the scaler is told a JPEG's full-range format by its studio name and the range apart (`still.rs`,
`studio`), as the sixteen-bit path already did: told it as it was, FFmpeg wrote "deprecated pixel format
used" for every cover and every photograph.

**Tried** on deepmagpie, with FFmpeg 9.1 (this branch's `third_party/ffmpeg/out`, copied from the 9.1 build
of e1b0945): `cover.rs`'s eleven tests, which make their media with `/usr/bin/ffmpeg` in a folder of their
own (`SPATIAND_TEST_FFMPEG` names another; with none they say so and try nothing) -- mkvtoolnix's four
covers, the portrait one attached last and chosen; the landscape one before the small; a WebP and an
octet-stream JPEG as attachment streams; a font alone, a frame; an MP4's and an M4A's covr; an MP3's front
cover chosen over its back (and FFmpeg alone taking the back); FLAC, Opus and Vorbis pictures; a JPEG turned
by its EXIF; a film without a cover, a frame, and a song without one, nothing; and the server counting bytes
-- with all of spatiand-media's tests (85 passing, one slow one ignored as always), SpatiShelf's (60) and
SpatiReel's (47, one new: a folder of this machine's films taking the shape of what comes). In the snapshot room, a folder of ten made with
`/usr/bin/ffmpeg` -- Arrival.mkv with mkvtoolnix's four, Dune.mp4 with covr, Sintel.mkv with a WebP cover,
Concert.mkv with only a font and Home Video.mp4 with nothing; an MP3 with a back and a front cover, a FLAC, an
Opus and an M4A with theirs, and a plain MP3 -- looked at: SpatiShelf's tiles and list here and through a
storage service of the test's own over an rclone alias remote, each the cover chosen (Arrival's portrait
`cover.jpg`, the MP3's front), frames for the two without, the music mark for the plain song; SpatiReel's
folder as posters, the two frames cut to the posters' shape. A song playing in SpatiReel could not be shown
in that room -- without PipeWire, SpatiReel ends every song at once, a cover or none -- so its picture was
taken by `examples/frame`, which decodes and draws as SpatiReel does. The Android type-check of
spatiand-media, SpatiShelf and SpatiReel with their tests, against FFmpeg 9.1 for Android; and a type-check
of the three for the Mac from deepmagpie (stand-in headers, nothing linked).

**Not done:** the Deck, the Mac, the Beam Pro and the glasses; the owner's own films and songs, and a cloud
or SMB remote; a Matroska file whose attachments mkvpropedit put at its end (FFmpeg reaches them through the
SeekHead, as it does tags there: not tried, as no tool here writes one); WMA and APE pictures; an MP4 covr of
type 0, which shows no cover, and a JPEG XL cover (not tried since this FFmpeg got libjxl's decoder, 2026-12-03); a song whose only cover
is an attachment stream (a WebP in an MKA) has it on its tile but not while it plays, as the player plays
streams and an attachment is none.

## 2026-12-03: a remote added by its address

The owner: "how can I add smb with share hidden.. usually I just say smb://ip/myshare". "Add remote" asked
an SMB server's name, user and password and then listed the shares the server announces; a share it does not
announce (`browseable = no`, or a name ending `$`) was nowhere, and there was nowhere to type one.

**The screen.** Where the kinds are searched ("Find a kind, or type an address: smb://192.168.1.10/share"),
anything with `://` in it, or beginning `\\`, is an address and not a search: the list becomes one row,
"Connect to smb://192.168.1.10/share" with "SMB" at its right, or -- while the shape is wrong -- a sentence
saying what is expected ("Which share? Write its name after the server, as in smb://192.168.1.10/share").
Enter or a press on the row gives the form every kind has, titled "Add smb://192.168.1.10/share", asking
only what the address did not say: **Name** ("What it is called in the side list": the share's or the last
folder's name, or the server's, made one no remote has yet -- `secret$` is "secret", a second "secret 2"),
**User** ("Left empty for a guest. With a domain: DOMAIN\user") and **Password** (dots as it is typed; "Left
empty if there is none"). The button is "Connect". An address that says everything asks for the name alone.

| Address | Is |
|---|---|
| `smb://[user[:password]@]host[:port]/share[/folder...]`, `cifs://`, `\\host\share\folder` | SMB. A share is needed. A domain is written with the user: `smb://OFFICE;me@host/share`, or `OFFICE\me` in the form. No user: `guest`. |
| `sftp://user@host[:port][/folder]`, `ssh://` | SFTP. The folder is from the server's top; `/~/folder` and no folder at all are the user's own. A user is needed; no password where a key lets one in. |
| `ftp://`, `ftps://`, `ftpes://` | FTP; `ftps` asks for TLS after connecting (what a server on 21 offers) and from the first byte on port 990. No user: anonymous. |
| `dav://`, `davs://`, `webdav://`, `webdavs://` | WebDAV over http and https. |

`http://` and `https://` are **not** taken: an http address is as often a page as a WebDAV server, and the
list has a kind for a web server's files; the screen says "For a WebDAV server, write davs:// in place of
https://". Anything in a user, a password or a folder's name may be written as it is or as `%XX`; the last
`@` ends the password, so one with an `@` in it needs no escaping. An IPv6 number goes in square brackets.

**Tried before it is kept.** "Connect" lists the share's (or folder's) top through the storage service
with ten seconds to connect and one try (`_config` on the one call: rclone's own patience is a minute and
ten tries). Only when that worked is the entry made, so a wrong address leaves no dead entry and there is no
"add it anyway". What went wrong is said in the form's foot, over two lines if it needs them, in plain
words (`Address::trouble`): "Cannot reach the server at 192.168.1.10. Is the address right, and the server
on and on this network?", "No server called nas was found. ...", "The server did not take that user name
and password.", "The server wants a user name and a password.", "There is no share called films on
192.168.1.10.", "The server does not let me into films.", "There is no folder 2024 there.", "There is a
remote called films already: give this one another name." Anything not recognised is passed on with the
connection cut out of it.

**What is kept: one entry.** rclone's `alias` kind with the whole connection as its target
(`crates/spatiand-storage/src/address.rs`, `Address::target`, `Storage::add_address`):

```
[myshare]
type = alias
remote = :smb,host=192.168.1.10,user=me,pass=<obscured>:myshare/folder
```

An alias pointed at a second, helper remote would be two entries in the side list, and forgetting one would
leave the other; a plain `smb` remote cannot say which share it opens in. This is one section of the
remotes' file, every call to the service and its WebDAV go through it unchanged (rclone resolves the alias
to the server's own file system, so nothing behaves as a wrapper), nothing in the Go service changed, and
**Forget** (`config/delete`) removes all there is. Values that a `,` or `:` would end are in double quotes
with their own doubled (rclone's `fs/fspath`); WebDAV's path is in its `url`, the others' after the last
`:`. The **password** is kept as every remote's is: obscured by rclone (`core/obscure`, asked of the service
over the loopback as `config/create` is given the others') in `~/.config/spatiand/apps/storage/remotes.conf`
(0600, in a 0700 folder; shared with paired machines as the other remotes are). Obscured is not encrypted:
it keeps a password from being read over a shoulder, no more -- the same as for a server set up kind by
kind. It is in no log line, title or error: the address is shown without it (`Address::shown`, which is
also its `Debug`), and the service's own words are cut (`scrub`).

**What it says it is.** `Storage::remotes` gives such an entry the kind of its server (`address::kind_of`:
an alias whose target begins `:smb,` is "smb"), so the side list draws the server icon and the foot says
"SMB", as for a server set up kind by kind. An alias of a folder elsewhere is still "Folder".

**Tried on deepmagpie.** `cargo test -p spatiand-storage -p spatishelf` (13 tests of the address: user,
password as typed and escaped, port, IPv6, shares with spaces and `$`, folders, bad shapes, what is written
for each kind, names, troubles; 3 of the screen). No SMB server could be run here without installing one
(no Samba, no impacket), so **SMB was tried only as far as a server that is not there**: "Cannot reach the
server at 127.0.0.1:4455", which shows the written connection is one rclone's SMB reads. The rest was tried
against rclone's own SFTP, FTP and WebDAV servers on the loopback, with a password of `p@ss:w,rd "1"`,
through `crates/spatiand-storage/examples/address.rs` (the calls SpatiShelf makes): added by address into a
folder, listed, a file read, a file written, the entry there after the service restarted, forgotten; wrong
password, no user, wrong folder and a taken name each said so and left no entry. In the snapshot room with
a scratch home: the screen typed into, the refusal in its foot, an entry added by `sftp://` and opened in
its folder with "SFTP" in the foot, its thumbnails (a PNG, a film's frame), the PNG opened in SpatiLoupe and
the film played in SpatiReel from it, a file copied in and one out (`operations/copyfile`, `sync/copy`).

**Not tried:** a real SMB server -- a hidden share actually opened, a wrong password and a wrong share as
Samba or Windows answer them (the words for those are from go-smb2's own texts, read not seen), a guest, a
domain; the Mac and the Beam Pro (SpatiShelf type-checks for Android; nothing here is one platform's); a
real NAS.

## 2026-12-03: SpatiShelf's windows, and its tabs dragged between them

The owner: "I can't drag the tab to make new window (and move to another window)", expecting it to work
as in SpatiQuill and in a browser. SpatiShelf had one window per process: no new window, a later start a
second process with a window of its own that no tab could reach, and tabs that could only be chosen and
closed.

**One process, every window** (`spatiand_app::instance`, SpatiQuill's, moved to the SDK): a later start of
`spatishelf` -- from the launcher, or with a place -- opens its window in the one running, at its place.
**Command-N** opens a window at the folder in front (Command-Shift-N is still a new folder). **The room's
close** closes that window alone, asking first when a copy, a move, a deletion or a download is going in
one of its tabs ("Close this window? A copy is still going in it, and closing the window stops it part
way."); **Command-W** on a window's last tab closes that window the same way. The last window is
SpatiShelf: closing it quits, asking as before, and Command-Q asks about what is going in every window.
Command-T, -W, -M and -N act once for each press, not for each repeat of a held key.

**Tabs dragged as SpatiQuill's** -- the same code, now the SDK's (`ui::TabBar::hold`, `drag`, `let_go`,
`draw_torn`, `ui::TabFlight`; look-and-feel SDK consolidations 15 and 16): along the bar to put them in
another order; off it (90 below the bar, or 40 above it or past its ends) and let go of, into a window
of its own -- or onto another SpatiShelf window that the pointer comes into within 900 ms, at the place
on its bar where it came in; a window's only tab can only go onto another window, and the window a tab
leaves empty closes. **Command-M** takes the tab in front to the next window, in the order they were
opened, or with no other into a window of its own. A tab is a process and keeps its number (`ShelfTab::id`):
moved, its process, listing, pictures, what is chosen, cursor, scroll, filter, history and a copy going
on go with it untouched.

**What is a window's and what is the application's.** Each window (`Win`) has its tabs and the one in
front, its side list as far as it is turned, its buttons, a menu, a question, a pane or the add-remote
screen over it, the pointer's press, band or drag of files, a name being typed over, and "Open with"'s
menu (the kind it is for, its "always" switch). The application (`Shelf`) holds once: the storage
service, the remotes and the side list's rows, what was cut or copied (cut in one window, pasted in
another), what "Open with" knows and remembers and the fetches waiting to be opened, the view, hidden
files and the order (for every tab of every window, as before for every tab), and one painter -- one GL
context for every window, so a tab's pictures go with it. The code of a window reads as it did:
`Shelf` acts on the window in hand, and the window an event is for, a tab is heard in, an answer is for
or a picture is drawn of is brought in hand first (`Shelf::bring`).

**What is going on stays right.** A tab does not go into or out of a window with a question, a name
being asked for, a pane or the add-remote screen open over it, nor out of one dragging files (`Win::busy`):
it stays where it was, and the window it was dropped on says why ("The tab stays in its window until what
is open here is closed."). A menu open over the window it comes into is closed, as a click elsewhere
closes it. The question to close a tab names it by its number; the add-remote screen's answers, an
import's and the Trash counted for "Empty the Trash?" come back to the window that asked (one closed
meanwhile hears nothing); a fetch for "Open with" is found by its number, whichever window its tab is in
by then. A drag of a tab is the bar's and never a drag of files: files dragged from one window to another
-- now of one process -- reach the other as the room's drag over it, which takes them as it took another
SpatiShelf's, and the drag's end goes to the window it began in.

**Where a new window opens** is the room's to say: `spatiand_xr_v1` has no request for a client to place a
window, so a tab torn off opens where the room opens a new window, as SpatiQuill's do.

**The glasses' pointer** (read, not tried): while a button is held, the room gives the window pressed in
the coordinates of the window the pointer is over, on that window's plane (`crates/spatiand/src/pointer.rs`
with smithay's click grab; the note of 2026-11-26 on the room's pointer). So in the room a tab let go of
over another window's *bar* reads, in its own window, as dragged along its own bar and stays; let go of
over the other window's body, it lands. SpatiQuill has the same. The proper fix is the room's: the pressed
window's plane carried past its edges while a button is held.

**Tried on deepmagpie.** `cargo test -p spatiand-app -p spatiquill -p spatishelf` (73, 33, 75: in
SpatiShelf 11 new, of a tab moved with its process and all it holds, the window its last tab leaves, no tab
twice in a window, the tab in front, what keeps a tab out, a rename, Command-M, a tab torn off landing, a
closed window, an answer for one window, a place handed to the running one); `cargo ndk check -p
spatishelf -p spatiquill` with `android/build.sh`'s settings. In the snapshot room, sealed off (its own
home, XDG folders, apps' settings and runtime folder; no headset, no input devices, muted), each picture
looked at: two tabs with a file chosen in each; one torn off into a window of its own; that window's only
tab dropped on the other's bar, one window again with both, each in its folder with its file chosen; a tab
dragged along the bar; Control-M and Control-N; a later start giving its window to the first; a tab dropped
on a window asking a folder's name staying, said so there, and coming once the question was gone;
Control-W on a window's last tab closing it alone; a copy of 150000 files going on in a tab while it was
dragged into a window of its own, its bar going on in the new window and every file arriving; and
`tools/spatiand-dnd-e2e.py`'s two SpatiShelf windows, now of one process -- a file dragged from one onto a
folder in the other, moved there. SpatiQuill's tab dragging through the SDK, the same way. A tab let go of
off its window followed at once by the pointer coming into another could not be scripted in time; the
snapshot room's `pace:` step was added for it (and since a held button gives the pressed window the other
window's coordinates there too, the script lets go off the window and then moves onto the other's bar).

**Not tried:** the Mac and the Beam Pro (no line only the Mac's compiler sees was touched); the glasses'
pointer; a remote's tab or a fetch for "Open with" moved (no storage service in the sealed room).

## 2026-12-17: SpatiLoupe plays motions -- BVH, Second Life's .anim, motion JSON -- on a figure

The owner, 2026-12-17: BVH and "animation JSON" to be viewed; "Try to adopt as wide as possible to
recognize the file"; "Make the figure as options. Force the default neutral built-in figure, and any
pal models. That installed in the SpatiPal."

- **What is read** (`crates/spatiand-voice/src/motions.rs`, beside `bvh.rs`; every reader made a
  `bvh::Rig` and brought to the room's `Motion` by `bvh::motion_of`, as a BVH always was): BVH;
  Second Life's binary `.anim` (version 1 and the old 0; Bento's own bones passed over, Unity's
  YAML `.anim` told apart and refused); JSON by what it holds, never by its ending -- hemera's
  motion (and one kept with its words), Three.js's `AnimationClip` (alone, a list, or a Three.js
  scene with its skeleton; a clip without one laid on a person's skeleton by its bones' names),
  Three.js's old `bones` + `hierarchy`, SMPL's turns (AMASS `poses`/`trans`, stood up when +Z up;
  `root_orient`/`pose_body`; SMPL-X `global_orient`/`body_pose`; AIST++ `smpl_poses`), and joints'
  places of SMPL's 22 (HumanML3D/MotionGPT, bare `[[[x,y,z]...]]` or under `joints`/`positions`...);
  glTF's animations (`.glb`, `.gltf` with its files beside it, `.vrma` by its humanoid's names) by
  the figure reader (`crates/spatiand-figure/src/motions.rs`). Bounded: 64 MB a motion file, 512 MB
  a glTF, 1024 joints, 30 minutes of frames at 30 a second, keys checked against what the file has.
  Lottie, Spine and DragonBones JSON are recognised as flat drawings that move and left as JSON.
- **One reader, one player** (`crates/spatiand-figure`): the room's figure reader and its playing of
  a motion on a figure's body moved out of `crates/spatiand` so that SpatiLoupe uses the very same;
  the room re-exports them. The room's pals now also play `.anim`s put in their `moves/`.
- **SpatiLoupe's motion view** (`model/moving.rs`, `view/playing.rs`): the figure posed on the CPU
  each frame and drawn by its own renderer, turned and neared as any object; play and pause (Space),
  a bar to drag along, speed (0.25x to 2x; `[` `]`), over and over or once (L), a frame back and on
  (`,` `.`), and which figure plays it (F, or the figure button's menu): **Neutral** -- built in,
  a mannequin made in code (`spatiand_figure::neutral`), the figure every motion opens on --
  **Spati**, the assistant's own (since 2026-12-22), and every pal's figure SpatiPal has installed
  (`spatiand_figure::pals`: a pal's `pal.json` read for its name and figure's file only, the
  built-in one's `characters/` by file name), each with its first option
  of each group shown (one named none/nude passed over). A GLB or VRM that moves by itself opens
  playing its own animation on its own mesh, and, when its animation is a body's, can be played on
  the others too. A figure with a head much wider than its shoulders keeps its arms out of it, as in
  the room (`spatiand_figure::clear`).
- **SpatiShelf** (`opening.rs` `kind_to_open`): `.bvh`, `.anim`, `.vrma` are motions by name, with
  their own mark; a `.json` (and an `.anim`, for Unity's) is told at its opening by its first and
  last 8 KB, on every platform the same: a motion goes to SpatiLoupe, anything else as before.
- **Rig**: `tools/motion-view-e2e.py` (made-up BVH, `.anim`, hemera JSON, Three.js clip, and a pal
  pack of its own with a Blender-made mannequin; SpatiShelf's Enter on a JSON).

## 2026-12-17: FBX, Unity's .anim, NumPy's arrays and Python's pickles played too

The owner, 2026-12-17, told which formats were left out and why: "Just apply them all".

- **FBX** (`crates/spatiand-fbx`): ufbx 0.24.0 (`third_party/ufbx`, MIT, in `third_party/NOTICES.md`)
  compiled into the program by the `cc` crate with the platform's own compiler (the NDK's on the
  Beam Pro); no system library. Binary and text FBX; geometry and pictures not even loaded; brought
  to metres, +Y up by ufbx. The first take that turns anything, sampled at the file's rate (at
  most 30 a second). Its skeleton at rest is its skin's bind pose where it has one (exact, by
  `motions::rig_of_nodes`); a skeleton alone ("without skin") has no rest to trust -- its file's
  own is a moment of its animation -- and is laid on SMPL's skeleton by its bones' names from its
  poses in the world (`unity::rig_from_world`). Mixamo's `mixamorig:` names are known. An FBX with
  no animation stays a 3D object in SpatiShelf (SpatiLoupe does not show FBX models: as before).
- **Unity's `.anim`** saved as text (`crates/spatiand-voice/src/unity.rs`, its own small YAML reader):
  Generic clips by their paths' last names (with every bone's place: rest-independent, from the
  poses in the world; without: bones taken unturned at rest, as a Three.js clip's); **humanoid
  clips approximately** -- muscles read with Unity's default ranges about axes taken from Unity's
  muscle names and its pose of all muscles at 0 (arms 40 down and 30 forward, elbows and knees bent
  80, legs 30 forward); Unity reads them per avatar, so angles are near, not exact. Binary-saved
  clips are refused with how to save as text ("Force Text"); a clip that moves no body stays as before.
- **NumPy `.npy`/`.npz`, Python pickles** (`arrays.rs`, `pickle.rs`): recognised by keys and shapes
  as JSON is: AMASS (`poses`/`trans`/`mocap_framerate`, SMPL-H/X), SMPL 72 a frame, `root_orient`
  `pose_body`, AIST++ (`smpl_poses`/`smpl_trans`/`smpl_scaling`, 60 fps), joints `[frames,22,3]`
  (a place's bones keep their lengths; otherwise SMPL turns), HumanML3D's 263 features (its own
  `recover_from_ric`). The pickle reader is not Python and runs nothing: data opcodes of protocols
  0 to 5, and only NumPy's array/dtype/scalar/_frombuffer, `OrderedDict`, `_codecs.encode` and
  `set` named; any other global, INST/OBJ/NEWOBJ, persistent ids (PyTorch), EXT, out-of-band
  buffers refuse the file. Bounded: 16 M numbers in all, every length against the bytes there,
  zip entries no larger inflated than they said.
- **Tests**: `cargo test -p spatiand-voice` (fixtures `src/arrays/data`, made by
  `tools/motion_samples.py <dir> fixtures`: the same walk in every format moves within a few degrees
  of AIST++'s; malicious pickles refused; every cut and random bytes, no crash), `-p spatiand-figure`
  (Blender-made FBX binary, text, skeleton alone, and a model alone, `src/data`), `-p spatishelf`.
- **Rig**: `tools/motion-view-e2e.py` cases `fbx fbxtext fbxbare npz npy hml pkl unity humanoid
  shelfpkl`, the files made by `tools/motion_samples.py` and `tools/motion_samples_fbx.py` (Blender).

## 2026-12-23: a window put away draws for nobody -- `Event::Away`

The room tells a window it puts away -- hidden from its menu or the window list, or the other window
of an application that is the room -- xdg-shell's toplevel state `suspended`, and that it has gone
the moment it is back (`Spatiand::tell_away`, docs/apps.md section 7). Chromium heeded it; the SDK
read nothing of it, and every application drew on: SpatiReel's film 30 pictures a second, a moving
picture in SpatiLoupe, SpatiPal while it answered, the poses example at the room's rate. Now:

| | |
|---|---|
| `Event::Away { window, away }` | Put away (`true`) or back (`false`), after the size the window is to be drawn at; a window put away before its first configure is `Ready` and then `Away`. |
| `App::away(window)` | The same, asked at any time. |
| `App::draw`, `App::show_pixels` | While the window is away: no `paint`, no `fill`, no picture sent -- `draw` says `false` -- but a commit, so that what was said of the window takes effect and a frame callback asked with `ask_frame` comes (one comes only after a commit: a loop that turns on `Event::Frame` turns on). |
| `Event::Resized` | Never the size the window already is -- its shape where it has one (`set_shape`) -- since the room says a window's size with everything else it says. |

What each application does on a turn besides painting, and so what goes on while it is away:

- **SpatiReel** takes the film's next picture off the decoder at its time -- the reader stops when
  the pictures' queue is full, and the sound with it -- keeps the film's place, goes on to the next
  episode at the end. Painting is the SDK's to leave out; its sky is drawn again when it comes back
  (otherwise only for a new picture), and a list loading is not woken for. It logs where the film
  is as its window goes and comes. While away a film costs 1.4% of a core where it took 2.3-2.5 on
  show (master's: 2.4 either way); the GPU's decoding goes on. The player has no way to want no
  pictures with the sound going on: that would be the player rebuilt -- picture packets kept from
  the last key frame and not decoded while away, then decoded at once, unseen, up to the sound's
  time on return, without a seek (a seek clears the sound).
- **SpatiLoupe** moves only what is to be seen -- a moving picture's frames, an object turning or
  playing a motion, a fade, the carousel: none is woken for while away, each goes on from where it
  stood (`next_wait`, `View::next_wake(away)`).
- **SpatiShelf** draws a folder loading and a copy's progress; the work is the tabs' and the long
  jobs': not woken for at 33 ms while away. **SpatiKey**: the dots of what it waits for and a
  one-time code's count, likewise; what `tick` does with time is still woken for.
- **SpatiPal**, **SpatiQuill** (which reads its tabs' output on) and **spatiand-choose** draw only
  for what happened, and any event of a window, `Away` too, draws it: unchanged. SpatiPal hears,
  answers, speaks and tells its reminders whether its window is on show or not.
- The examples: the notepad, the page and the embed example draw on `Away { away: false }`; poses
  draws at once then, and logs its frames and pictures every five seconds.

**Measured** in deepmagpie's test room (`tools/spatipal-e2e.py`, case `appsaway`: nine windows put
away by the assistant and brought back, SpatiPal asked by voice while away through
`SPATIPAL_TEST_HEARD`, each window's pictures from the room's `drawn`): in 14.5 s away every window
drew 0 pictures (master's applications: the film 435, the moving picture 374, poses 430, SpatiPal 24
while it answered); each drew again 16-26 ms after it was back (SpatiPal 50); the film went on 16.0 s
in 16 s; "Four." was answered while SpatiPal was put away; the poses example's frames came on at
151-153 in 5 s with nothing drawn. Not heard: the test room's runtime folder has no PipeWire, so the
film's place is kept by the wall's clock and its sound goes nowhere. Not run on the Deck, the phone
or the Mac: the phone's applications build, and the Mac type-checks the SDK and the applications
that bind no FFmpeg (its stub SDK has no C headers for the bindings).

A window inside another's place (`App::embed`, a page of SpatiMesh's in SpatiLoupe) is away with the
window it is in, and back with it (`tools/spatiloupe-pdf-e2e.py`, cases `away` and `awaypage`; what
SpatiMesh does with it there: docs/spatimesh.md, patch 0035). Every configure of the room's says the
size the window is (`Spatiand::keep_size_in_step`): an SDK window of a size of its own was asked for
the room's first offer, 1280x800, as its focus came and went, and full screen.

**Windows whose pictures come from elsewhere** (2026-12-24) -- a host's, the phone's own apps', the
Mac's -- are windows of the room's own connection (`remote::client`), which was told nothing; it is
told now as every client is, and keeps which are away (`Client::away_changed`, `Client::away`). The
phone's apps' displays then draw into a reader nobody takes (docs/beam-pro.md). The Mac's own windows
were captured only while on show already (`mac::local::on_show`, each frame with the glasses on). A
window inside a place of no size, or of none yet, is away as one inside a holder put away is.
