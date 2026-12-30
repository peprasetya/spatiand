# SpatiMesh on the Mac: the Deck's Chromium, a client of Spatiand

The owner, 2026-11-10: "spatimesh is a spatiand app. it should be run on spatiand, because the
protocol we use is wayland ... make the same as deck", and "even in desktop mac if called the
spatimesh it should be run over spatiand". So on the Mac SpatiMesh is what it is on the Deck and the
Beam Pro: Chromium's Linux browser -- Aura, Views, Ozone with its Wayland platform -- talking Wayland
to Spatiand. In the room Spatiand draws it as a window of the room; on the Mac's desktop (2D mode)
Spatiand shows it in a Mac window, as it shows SpatiQuill and the others (DeskWindows). Chromium's
own Mac browser (Cocoa windows) is never SpatiMesh.

## How

As the Beam Pro got it: the Deck's browser built for another system. The Beam Pro's build keeps
`target_os = "linux"` and swaps the libc (bionic, from Termux's patches: `android-libc/`). A Mac
cannot do that -- its binaries are Mach-O, linked by Apple's ld against the macOS SDK -- so here it is
`target_os = "mac"` with the Linux UI switched on: `use_ozone`, `ozone_platform = "wayland"`,
`use_aura`, `toolkit_views`, in `out/mac-ozone` beside the toolchain check in `out/mac`.

What that takes, in order:

1. **GN**: the Linux-only guards around Ozone/Wayland and what it needs, widened to the Mac. Done so
   far on littleotter (not yet a patch): `ui/ozone/platform/wayland`, `third_party/wayland`,
   `ui/gfx/linux`, `ui/base/ime/linux`, `build/config/linux/libdrm`, `third_party/minigbm`,
   `ui/linux`, `third_party/libdrm` (`assert(... || is_mac)`). Next: targets defined only under
   `if (is_linux ...)`, first `//ui/base/clipboard:clipboard_util_linux` (D-Bus): the Beam Pro's
   patches already make the Wayland clipboard work without D-Bus -- reuse them, as everything of the
   Beam Pro's that is not bionic's alone.
2. **Compiling**: libwayland and xkbcommon on macOS (no `SOCK_CLOEXEC`/`MSG_CMSG_CLOEXEC`, no
   epoll in the client; the Mac already builds xkbcommon for the room), `memfd` for shared memory
   (`shm_open` instead), and every `BUILDFLAG(IS_MAC)` path in `chrome/`, `content/` and `ui/` that
   assumes Cocoa windows, sent the Linux way when the UI is Ozone.
3. **Frames to the room**: as the Beam Pro hands the room Android hardware buffers through a socket
   posing as a dmabuf plane (`android-libc/0021`), the Mac hands IOSurfaces, which the Mac's room
   already takes from its own applications (`crates/spatiand-surfaces`). Shared memory first.
4. **Spatiand's data** (patches 0008-0016, 0020-0022) built on the Mac as on Linux: `mac/0002`
   left the profile menu's lock buttons out behind `IS_LINUX` -- a workaround until this.
5. **In Spatiand.app**: the program and its frameworks inside the bundle, started by the room as on
   the Deck (`crates/spatiand/src/own.rs`, `chromium_spatimesh`), FFmpeg found in the bundle
   (`mac/0001`).

## Where it stands (2026-11-10)

`out/mac` (Chromium's Cocoa browser, `mac/0001`-`0002`, patches 0001-0022) builds and loads a page:
the toolchain, Spatiand's FFmpeg and the patches compile for macOS. It is not SpatiMesh and is not
put in Spatiand.app. The stale Rust SpatiMesh was moved out of littleotter's Spatiand.app
(`~/Developer/spatimesh-rust-removed-2026-11-10`): until this port, the Mac's launcher has no
SpatiMesh.

**Later the same day (on littleotter, not yet built):** GN configures the Linux UI on macOS
(`out/mac-ozone`, 32,458 targets): the guards above widened, the Beam Pro's "Wayland's clipboard
without D-Bus" applied with its guard widened to the Mac, and AppKit's pasteboard kept for the Cocoa
UI alone (`is_mac && !use_ozone`, in `ui/base` and `ui/base/clipboard`). The Linux-only sources
Chromium's DEPS leaves out of a Mac checkout (libwayland, wayland-protocols, libdrm, minigbm, libsync,
lss, fontconfig, cros_system_api) were copied from the Deck's tree of the same version. Chromium's
own libwayland (`third_party/wayland`, compiled into the program as on the Deck and the Beam Pro, see
CLAUDE.md) made to build on macOS, each change behind `__APPLE__`: Chromium's `config.h` says what
macOS has; sockets made close-on-exec by fcntl and with `SO_NOSIGPIPE` (no `SOCK_CLOEXEC`, no
`MSG_NOSIGNAL`); `MSG_CMSG_CLOEXEC`'s own fallback; the BSD peer-credentials branch; no epoll (the
server half's alone). Its source is outside Chromium's git: kept as a diff beside the patches once
built, as the Beam Pro's ANGLE change is. The build: `~/Developer/spatiand-chromium-mac/ozbuild.sh`
(siso, `-k 0`), at night when the owner says.

## The method (2026-11-10, the owner's choice)

**One condition names the port**: `BUILDFLAG(IS_MAC_LINUX_UI)` in C++ (`build/build_config.h`:
macOS with Ozone) and `is_mac_linux_ui` in GN (`build/config/BUILDCONFIG.gn`, the arg
`spatiand_mac_linux_ui = true` in `out/mac-ozone/args.gn`). The rule: **the UI follows Linux's
path, the system below it stays macOS's** (processes, memory, files, sandbox, keychain, fonts
through CoreText).

Chromium's UI code has thousands of Linux/Mac switches (`chrome/browser` alone: 4,741 `IS_MAC`,
2,612 `IS_LINUX`). **The FreeBSD port of Chromium is the map** (FreeBSD ports `www/chromium/files`,
156; fetched to `/media/shared/Linux/App/freebsd-chromium-map`, removed 2026-12-11 once the port ran): it builds the Linux UI on a BSD
kernel, macOS's family, and widens Linux checks to BSD wherever that is the right path there.

- `third_party/chromium/mac/bsd-map.py`: its C++ widenings, in the UI's directories only, made with
  `IS_MAC_LINUX_UI`, each placed by its hunk's context. First run: 425 in 242 files; 18 behind an
  earlier Mac branch are reported, not forced (fonts, accessibility, accelerator labels).
- `third_party/chromium/mac/gn-ui.py`: FreeBSD makes GN's `is_linux` true, which the Mac cannot
  (`is_mac` drives its toolchain), so the UI's build files (`ui/views`, `chrome/browser/ui`,
  `apps/ui`) say `is_linux || is_mac_linux_ui` and `is_mac && !is_mac_linux_ui`; asserts keep
  plain `is_mac`. `content/browser` is done by hand: it holds the Linux zygote and sandbox, which
  must never come to the Mac.

## Where it stopped (2026-11-10, 18:20)

Third pass (`logs/build-ozone4.log`): 144 failures, read and sorted. Fixed since, not yet built:
a fault of `gn-ui.py`'s first version (its assert fix-up spanned lines and undid one real rewrite
after each assert: `ui/views`' Cocoa block among them; rewritten again, 40 files); the Linux UI's
strings and resources (`IDS_`/`IDC_`/`IDR_` missing: GRIT's `is_linux` is now true where
`is_mac_linux_ui`, beside `is_macosx`); the map's edits to `content/browser` (process
management, system) and the certificate manager (NSS on Linux, the Keychain on the Mac) put
back. GN configures. **Next**: run `ozbuild.sh` (a long pass: only when the owner says), then
the remaining Cocoa sources outside `ui/views`/`chrome/browser/ui` (`content/app_shim_remote_cocoa`,
`components/remote_cocoa`, `chrome/browser/*_mac.mm` beside the UI, `content/browser`'s views by
hand), and `JavascriptAppModalEventBlockerAura`.

## Evening of 2026-11-10 (passes 5 and 6)

Pass 5 stopped after 17 failures: the UI's strings (GRIT) and the WebUI pages, which everything
waits on. Fixed:

- **GRIT reads a `.grd` both ways** (`tools/grit/grit/node/{base,misc}.py`, `xtb_reader.py`): what
  macOS alone takes, plus what the Linux UI adds; where both define the same resource (the same
  string worded for each system: fonts, proxy settings, the certificate store), macOS's stands. The
  C++ takes both the `IS_MAC` and the `IS_MAC_LINUX_UI` paths, so it needs both sets of strings.
- **WebUI pages keep macOS's reading** (`tools/grit/preprocess_if_expr.py`): they are web content,
  and their handlers are macOS's.
- **libwayland**: `ppoll()` by `poll()` on macOS. **libffi** is macOS's own (in the SDK, as the
  Deck's is SteamOS's). **libdrm** builds (no `sysmacros.h`). **GBM off** (`use_wayland_gbm =
  false`), **no libsync** in the Wayland platform and no dma-buf fences on Apple (as FreeBSD's port).
- **Fonts stay CoreText**: the map's fontconfig widenings in `ui/gfx` were put back, and
  `bsd-map.py` now leaves `ui/gfx/font*` out.
- **The GPU's images stay macOS's** (`gpu-mac.py`): Chromium's shared-image code takes
  `#elif IS_OZONE` before `#elif IS_APPLE`; on macOS the IOSurface backings win, and the Ozone
  (dma-buf/Vulkan/Dawn) backings are not built. What the window shows still goes through Ozone.
- The UI's theme is Aura's (`ui/native_theme`); the Cocoa menus, the Mac's snapshot and the
  bookmark pasteboard go Aura's way (`gn-ui.py ui/menus ui/snapshot components/bookmarks/browser`).
- **Workaround, named**: the Aura property holding a view's accessible parent is left out on Apple
  (macOS's `NativeViewAccessible` is an owning NSAccessibility wrapper a window property cannot
  hold). So SpatiMesh on the Mac has no accessibility linkage to macOS; the proper alternative is
  the room's own channel (`describe` in `spatiand_xr_v1`), as on the Deck, where there is no AT-SPI
  bus in the room either.

**Passes 7 and 8 (the same night)**, the Cocoa UI taken out, the system kept:

- `content/browser`: the Mac web-contents and render-widget views, drag, Cocoa input and key
  equivalents, the CoreAnimation compositor view, `app_shim_remote_cocoa` out (a block of their
  own under `!is_mac_linux_ui`); sandbox, process launching, speech, screen lock, theme helper,
  file watching kept. macOS's Now Playing kept with no app shim (`ApplicationHost::GetForNativeView`
  answers none). The text-input host (Cocoa's input method) is not bound: **gap**, a page asking
  for it would lose its renderer.
- `chrome/browser`: the app controller and menu bar, Cocoa key equivalents, the Cocoa views'
  delegates, `chrome/browser/ui/cocoa` out. `ChromeBrowserMainPartsMac` stays for the system
  (keychain, relaunch, disk-image install, app shims, trust store) without its Cocoa pieces, with
  Ozone's extra parts, the Deck's views parts (`ViewsLinux`) and Spatiand's own parts.
- `remote_cocoa/app_shim` builds only `CrApplication`, the process's NSApplication.
- WebUI pages (`chrome/browser/ui/webui`) keep the Mac's: 40 files of the map's widenings put back;
  both scripts leave the folder alone.
- GRIT: in the Linux UI's reading `is_macosx` is false, as on Linux, and the Mac-first rule looks
  through nested `<if>`s.
- viz: no overlays on the Linux UI on macOS (the window goes through Wayland).
- Aura's views answer Cocoa's own window ideas (activation independence, fullscreen Spaces,
  event-tracking loops) with nothing.

**To come over from the Beam Pro** (its patches that are not bionic's alone): Spatiand's own file
chooser (`android-libc/0019`; the Linux path has no portal on the Mac). Each window's sound handed
to the room (`android-libc/0012`) came over on 2026-11-11, below.

## It runs (2026-11-11, night)

Pass 13 links; from there each fault was found by running it (`tools/spatimesh-mac-test`, the
snapshot room on littleotter: no glasses, no screen, no unlocked Mac needed):

- FFmpeg and the OpenSSL it links are put in the framework's `Libraries` after every build
  (`third_party/chromium/mac/ozbuild.sh`). (Since 2026-12-28 as links, for a run from the build
  folder only: the app carries one FFmpeg, see **FFmpeg** below.)
- The global-shortcut listener answers none on the Mac (the Ozone one fell off its end and trapped).
- `fullscreen.allowed` is registered on the Linux UI (BrowserCommandController reads it).
- The renderer's request for Cocoa's text-input host is taken and let go (it ended the renderer).
- viz draws through Ozone's canvas (wl_shm), not a CALayer: `output_surface_provider_impl.cc`.
- A page's Mac scrollbars are painted with macOS's theme (`NativeThemeMac::GetInstanceForWebScrollbars`):
  the UI's theme is Aura's, which has no Mac scrollbar parts, and a page that grew a scrollbar
  ended its renderer (SIGABRT, "Aw, Snap! 6").

**Sound**: the Beam Pro's sound manager (`media/audio/spatiand`) in place of CoreAudio; the audio
service's seatbelt may connect to the room's two sockets (`spatiand-(sound|mic)`) and nothing
else; patch 0007's routing on events; each window says its sound key (patch 0020), which the room
uses where it cannot read the client's process. Checked in the snapshot room with its sound on
(`SPATIAND_SNAPSHOT_SOUND=1`): each window's sound through its own slot; a tab moved into another
window (the oldest, so not the default) heard there; three media tabs in two windows, each at its
window.

**Codecs** (`media/matrix.html`, each file 3 s): H.264, HEVC, VP9, MPEG-2 video; AAC, AC-3, MP3,
Vorbis, FLAC; MP4, WebM, MKV (with SRT), MPEG-2 TS (H.264, HEVC, MPEG-2), AVI (DivX/MP3) all play.
**Not**: AV1 (no decoder: `enable_dav1d_decoder = false` in the shared args), VOB (no MPEG-PS
demuxer, as on the Deck), MP2 sound (Chromium has no MP2, as on the Deck: the picture plays
silent), Opus in a plain file (`<video src>`: FFmpeg's demuxer path rejects the track; Opus through
MSE, which is YouTube's path, plays and is heard). Probably the same on the Deck; not checked there.

**Not yet**: drawing with the GPU (all of the above is software, `--disable-gpu`); SpatiMesh
started by Spatiand.app (own.rs) from its bundle; Spatiand's own hooks that are `IS_LINUX`-only
(profile lock, ProfileServiceFactory, SpatiKey's entry points, the profile menu); the file chooser.

## Resuming (littleotter is shut down at night)

Everything changed in its tree is kept here: `third_party/chromium/mac/save-wip.sh` (run on
deepmagpie after each step) writes `mac/wip/linux-ui.patch` and `mac/wip/libwayland.patch`. After a
shutdown nothing needs restoring: run `ozbuild.sh` again (under `caffeinate -i -s`), and the build
goes on from what it had. Only if the tree were lost: a fresh Mac checkout, `git apply
mac/wip/linux-ui.patch`, and `patch -p1` the libwayland one in `third_party/wayland/src`.

## Morning of 2026-11-11: the GPU, the keyboard, the media

- **Keyboard**: keys arrived (keydown with the right key and modifiers) but no text was typed.
  Two causes: `use_xkbcommon` is Linux-only in GN (now on, linking the room's own
  `mac/xkbcommon`, as the Beam Pro links the compositor's; headers kept in
  `third_party/spatiand_xkbcommon/include`, the library copied in by `ozbuild.sh`), and
  `ui/base/ime/init/input_method_factory.cc` took `IS_APPLE` before `IS_OZONE`, giving the Cocoa
  `InputMethodMac`, which never inserts text. Typing into pages, the address bar and the profile
  lock's PIN tested. Shortcuts are the Mac's (Cmd+L etc.).
- **GPU**: Chromium's own Mac presenter draws each frame into an IOSurface (Graphite on Dawn/Metal).
  With remote CoreAnimation off (`ui/base/cocoa/remote_layer_api.mm`: no CALayer host in the Linux
  UI) and macOS's overlay processor (the primary plane, one layer), `CALayerParams` carries the
  frame's IOSurface; `viz::HostDisplayClient` hands it to `OzonePlatform::ShowIOSurfaceFrame`,
  and `ui/ozone/platform/wayland/host/spatiand_iosurface_handover.cc` gives it to the room as
  every Spatiand application on the Mac does (`spatiand-surfaces` + the `SPSF` placeholder of
  `spatiand_proto::handover`), attached once per size through Ozone's frames, the name rewritten
  each frame. Nothing copied. `--disable-gpu` is gone from `own.rs`. The room now reads a client
  IOSurface in its own pixel format (Chromium's are RGBA). Software mode keeps the stub overlay
  processor and the Ozone canvas.
- **SpatiKey** on the Mac listens in `~/Library/Application Support/Spatiand/spatikey.sock`
  (spatikey-core); `components/spatikey/client.cc` looked in the runtime folder, so the locked
  profile had no fingerprint button and logins none of SpatiKey's. Fixed and tested.
- **Media** (patch 0023, all platforms): H.264/HEVC in MPEG-TS gave VideoToolbox nothing but
  end-of-stream (the Annex-B converter dropped every packet of a stream already in Annex B);
  Opus in a file was dropped (Chromium's list names `libopus`, Spatiand's FFmpeg has `opus`);
  MP2 is let in and read as MPEG audio; VOB gets FFmpeg's generated PTS. With the GPU, on the
  M6: AV1 (VideoToolbox; still no software AV1, the owner's choice), H.264, HEVC, VP9, MPEG-2,
  TS, VOB, AVI, MKV+SRT, Opus, Vorbis, FLAC, AAC, AC-3, MP3, MP2 all play. The earlier MP2 test
  file was mono at 384 kbit/s, which Layer II does not allow; Symphonia refuses it, rightly.
- Sound per window and the tab move re-tested with the GPU: as before.
- Rig: `go-gpu.sh` (run.sh without `--disable-gpu`), `cdpmedia.py PORT URL` (a page's media log
  over DevTools), `keys.html`, `matrix.html?f=a,b`.
- **Trap**: rebuilding and re-signing Spatiand.app made macOS ask for Screen Recording again
  (`universalAccessAuthWarn`), although the certificate and designated requirement are the same.

## Night of 2026-11-11: an agent to macOS, the tab drag, SpatiKey, the chooser

- **No Dock icon.** The browser's bundle is `chrome/app/app-linux-ui-Info.plist` (`LSUIElement`; no
  document types, URL schemes, AppleScript or Handoff, so macOS does not offer it as a browser), and
  `RegisterBrowserCrApp` sets the accessory policy. Chromium told its helpers from the browser by
  `LSUIElement`: the browser's plist now says `SpatiandBrowserProcess`
  (`base::apple::IsBackgroundOnlyProcess`). `lsappinfo` gives `type="UIElement"`.
- **A tab dragged off its strip** started Chromium's window drag (a `wl_data_device` drag of
  `chromium/x-window-drag`, in a nested loop), and `wayland_event_watcher_mac.cc` enabled its
  one-shot read callback again only after dispatching, so inside that loop nothing was read: the tab
  was gone, no window came, the browser could not end. Enabled before dispatching now. The Deck's
  watcher is persistent and never had this.
- **Quitting as on Linux**: `SetTryingToQuit` and the downloads-in-progress question
  (`application_lifetime.cc`, `browser_close_manager.cc`) were left to Cocoa's AppController.
- **SpatiKey** as on the Deck: `device/fido/spatikey` built and the platform authenticator (before
  macOS's Touch ID keys and iCloud Keychain, which are not offered), the passkey dialog's Linux
  branches, `SpatikeyPasswordStoreBackend`; Password Manager opens `Spatiand.app/Contents/MacOS/spatikey`.
- **Files** are chosen in Spatiand's chooser (`android-libc/0019` brought over):
  `Spatiand.app/Contents/MacOS/spatiand-choose`, which `mac/make-app.sh` carries. Since 2026-11-27 it is
  the shared patch 0034, the same on every system; the wip's own copy was folded into it (the wip keeps
  only `ui/shell_dialogs/BUILD.gn`'s Mac conditions), so the wip applies after 0034 from the 159 build on.
- Rig: `sk.sh` (the stand-in SpatiKey service), `menus.html`, `ext-parts`, `SM_APP`; the rig runs
  with `--use-mock-keychain` (over ssh the login keychain is locked). A copy of the bundle runs only
  from a folder named `SpatiMesh.app`.
- **The encryption key is the Deck's** (the owner, 11-11: "make it same as deck and Android"):
  this Chromium has only `os_crypt_async`, and the Mac registered the Keychain's provider
  ("Chromium Safe Storage", PBKDF2 of 1003 rounds). The Linux UI on macOS registers the POSIX
  provider alone (`chrome/browser/browser_process_impl.cc`; its target built for
  `is_mac_linux_ui`): `v10`, PBKDF2 of "peanuts"/"saltysalt", one round, AES-128-CBC, which is what
  `--password-store=basic` gives the Deck and the Beam Pro. A cookie the Mac wrote decrypted by
  that rule on deepmagpie, and one encrypted there by that rule was read by the Mac. Nothing asks
  the Keychain; the rig runs without `--use-mock-keychain`. **What the Mac had encrypted under the
  Keychain's key (its cookies) no longer decrypts**: signed out on the Mac once, until the shared
  cookies come back or he signs in again. The old Keychain item is left where it is.
- **A page's `<select>` list, date and colour pickers** opened at the element's place in the page
  taken as its place in the window: blink reverses the screen emulation (Cromite's viewport
  protection: always on) for the popup's own rectangle but not for its anchor
  (`WebPagePopupImpl::GetAnchorRectInScreen`), and Wayland places a popup by its anchor. Reversed
  there too. Shared code: the Deck and the Beam Pro have the same fault by the same path and get the
  fix when it is folded into a shared patch (a new one after 0023, or beside 0020).
- **Exit** is in the menu and the browser is not kept alive with no window
  (`chrome/browser/defaults.cc`), as on Linux.
- **Open**: shortcuts are Command's and their labels mixed (`EF_PLATFORM_ACCELERATOR` is Command on
  Apple, in `ui/events/event_constants.h`: changing it rebuilds nearly everything and changes every
  shortcut, a decision and a long build); every exit ends in a trap (three dangling pointers at
  teardown, which Cromite's build checks; Crashpad keeps its folder under its own limit).

## 2026-11-12: the page that went dead after a link's drag, visited links from other machines

- **A link pressed with a moving pointer and let go at once** left the page deaf to the pointer
  until it was loaded again (shared patch 0026, `WebContentsViewAura`): what a drag entered over
  is found asynchronously when another site's frame is under it, and the answer, coming after the
  drag had left, marked a drag as in progress for good; the next drag that got no enter of its own
  then never told the page it had ended. Rig: `links.html?frame` through `sk.sh` (two aborted
  drags, the second let go over nothing with `roomup`), then a click and a right click.
  Why a press becomes a drag here: Chromium starts a drag after a few pixels of movement with the
  button down, and in the glasses the head moves the pointer during the press; the Deck's pad
  pointer stands still under a pressing thumb. The place to steady it is the room, for every
  platform and application: hold the pointer where the button went down until it has moved past a
  small angle (as `spatiand-input/steady.rs` does for the pads), not a threshold in each client.
  Done in the room on 2026-11-12 (`crates/spatiand/src/press_hold.rs`, docs/state.md
  "Controller"); the Mac needs a build of it.
- **Visited links** from other machines (shared patch 0025): see docs/spatimesh.md. Rig:
  `visited.py seed`, `visited.html` at localhost and at 127.0.0.1, `visited.py read` on a
  DevTools picture.
- **The wip holds 0024, 0025 and 0026 too**: `mac/wip/linux-ui.patch` is the Mac tree against
  patches 0001-0023, so it carries the hunks of the three shared patches made since (blink's
  `web_page_popup_impl.cc`; `history_sync.*`, `history_service.*`; the drag-enter hunks of
  `web_contents_view_aura.*`, which also has the port's own). A Mac tree made anew applies the wip
  alone, or 0024-0026 first and the wip with `git apply --3way`; they are committed into the Mac
  tree at the next rebase, when LASTCHANGE moves anyway.

## 2026-11-13: the dead page's real cause, keys, what pages are told, the accessibility trap

- **The page that took no clicks** (shared patch 0027): `WebContentsViewAura::StartDragging` gave
  a drag up when the button was already up but left it noted as begun, and every later drag of the
  tab was dropped without a word to the renderer. Rig: `links.html` with `drag:` (a press, movement
  and release in one burst), then a slower press-move-release, then a click.
- **Ctrl+A/C/V/X/Z and the Ctrl moves in a page's fields**: Blink's key table left them out under
  `IS_MAC`, where Cocoa sends them as commands; let in for the Linux UI
  (`editing_behavior.cc`). Up and Down go to a field's ends already (Blink's Mac editing behaviour,
  kept). Rig: `edit.html`.
- **Pages are told what the Deck's tells them**: `X11; Linux x86_64` in the user agent, `Linux` in
  the client hints, `Linux x86_64` for `navigator.platform` (`user_agent_utils.cc`,
  `navigator_id.cc`, `navigator_base.cc`), since the room sends the Deck's keys (Command as Ctrl).
- **The browser died when a blocked pop-up's picture came into the address bar**: the Cocoa
  accessibility node was notified and asked for an NSWindow, which the Linux UI has not
  (`ax_virtual_view.cc`). Not notified now. Rig: `popup.html`.
- The browser's own shortcuts and the address bar's Cut/Copy/Paste were Command's until the
  rebase to 157: "The Mac's shortcuts as the Deck's", below.
- **Shared history** (shared patches 0030, 0031; in the Mac tree too): a clearing of "the last
  hour" no longer clears every later visit on every machine; rig `visited.py forget`.

## The Mac's shortcuts as the Deck's (done at the rebase to Chromium 157, 2026-11-14)

**Done, with the tree rebuilt for 157** (30 files, each change behind `IS_MAC && !IS_MAC_LINUX_UI`,
in `mac/wip`): the platform accelerator is Control, the system-key modifier Alt; the browser's
shortcuts and their labels in every menu are Ctrl's; Ctrl+click opens a new tab in the browser's
own links and in pages and is no longer a context click; the address bar and page fields cut, copy,
paste, select and undo by Ctrl, and move by words with it; tabs are chosen and moved with Ctrl;
Ctrl+wheel zooms; access keys are Alt's; DevTools is told it is on Linux. In the test room, with
Control held as the room sends Command: new tab, close, reopen, tab by number and next, the address
bar and its editing, a page field's, find, reload, Ctrl+click, a plain right click, a list's
Ctrl+click, and every menu's labels, all as on Linux; a raw Command does nothing. Kept as they were:
Blink's editing behaviour (the Mac's, so Up and Down go to a field's ends), and with it Home, End,
Up and Down in the browser's own fields; so Ctrl+Up and Ctrl+Down no longer go to a field's ends
there. Option is Alt as on Linux: Alt+letter types nothing in a page, Option+Left is Back. Not
tried: Ctrl+wheel, a shortcut pressed while a bubble is open, DevTools' look. What follows is the
plan it was made from.

### The plan (the owner, 11-13: not before the rebase)

The Mac room sends Command to its clients as Ctrl, and pages already get the Deck's keys and are
told they are on Linux. What is left follows `EF_PLATFORM_ACCELERATOR`, which is Command on Apple;
changing it rebuilds nearly everything, so it is done when the tree is rebuilt anyway:

1. `ui/events/event_constants.h:53`: `EF_PLATFORM_ACCELERATOR = EF_CONTROL_DOWN` for
   `IS_MAC_LINUX_UI`. The browser's shortcuts (new tab, close, find, reload), their labels in every
   menu (now ⌘ in the app menu and ^ in the page's), and the address bar's cut, copy, paste, select
   all and undo (`ui/views/controls/textfield/textfield.cc:1658-1674` and its `IS_MAC` blocks at
   98, 209, 254, 1212, 1252, 2111 on: the Mac's text bindings, to become the Linux UI's) follow.
2. A click with Ctrl held: every place that reads Ctrl+click as a context click or Command+click
   as "new tab" under `IS_MAC`/`IS_APPLE` (`ui/base/window_open_disposition_utils.cc`,
   `ui/events/event.cc` and `event_utils`, `content/browser/renderer_host/input`, Blink's
   `third_party/blink/renderer/core/input` and `events/navigation_policy.cc`) takes the Linux
   reading: Ctrl+click opens a new tab.
3. The accelerator table itself (`chrome/browser/ui/accelerator_table.cc`, `IS_MAC` entries) and
   `ui/base/accelerators/accelerator.cc`'s Mac labels (lines 24-465) to the Linux ones.
4. Then test with `edit.html`, the address bar, Ctrl+T/W/L/R/F, Ctrl+click on a link, and a page
   that takes Ctrl+F for itself.

## Chromium 157's decoders (checked 2026-11-18)

The owner's rule is that video is decoded by the hardware on every platform; on the Mac that had
been seen on 153 and not since. Checked on littleotter (M6, macOS 27.2.1) with the installed
SpatiMesh 157.0.8103.78 as a client of the snapshot room, started with the switches the room
gives it (`crates/spatiand/src/own.rs`) and nothing else, on a test profile:
`tools/spatimesh-mac-test/decoders.sh`. Each clip 3840x2160 at 60 a second, 20 s, played for 15 s.

| Codec (clip) | Decoder the pipeline chose | Platform decoder | SpatiMesh's CPU: GPU process / page | Frames, dropped | The same in software (`--disable-accelerated-video-decode`) |
|---|---|---|---|---|---|
| H.264 High (`h264.mp4`) | `VideoToolboxVideoDecoder` | yes | 14 % / 4 % | 917, 0 | `FFmpegVideoDecoder`, 6 % / 41 % |
| HEVC Main (`hevc.mp4`, `hvc1`) | `VideoToolboxVideoDecoder` | yes | 14 % / 4 % | 922, 0 | `FFmpegVideoDecoder`, 5 % / 40 % |
| VP9 profile 0 (`vp9.webm`) | `VideoToolboxVideoDecoder` | yes | 13 % / 4 % | 920, 0 | `VpxVideoDecoder`, 17 % / 130 % |
| AV1 Main (`av1.mp4`) | `VideoToolboxVideoDecoder` | yes | 14 % / 4 % | 921, 0 | none: it does not play (no software AV1, the owner's choice) |

(% of one core, from `ps`; `powermetrics` wants root.) chrome://gpu: *Video Decode: Hardware
accelerated*, and its table lists H.264 baseline to high, VP9 profiles 0 and 2, AV1 main, HEVC
main, main 10 and range extensions. `VideoToolboxVideoDecoder` asks VideoToolbox to require its
hardware decoder (`media/gpu/mac/video_toolbox_decompression_session_manager.mm`), so the name is
the hardware. Nothing falls to software, and nothing was changed.

## Chromium 159 (2026-12-09)

The port was carried from the 157 tree (`~/Developer/spatimesh-mac`, removed on 2026-12-10) to Chromium
159.0.8154.58 in an APFS clone, **`~/Developer/spatimesh-mac-159`** on littleotter: the shared stack
of the Linux tree (patches/ as written back for 159: Cromite's 265, ours to 0053, `sub/`), `mac/0001`
and `mac/0002`, then `mac/wip/linux-ui.patch` file by file with a three-way merge
(`mac/applyeach.py`; 44 files in conflict, each resolved and kept in the work folder's
`logs/autores159.log`), and `mac/wip/libwayland.patch` on the Deck tree's 159 libwayland. The work
folder's `logs/carry159.log` (copied to deepmagpie's `spatimesh-159/logs/mac-carry.log`) says every
file. Built with `mac/ozbuild.sh` (a full pass: 1 h 24 min at ten jobs), run and tested in the
snapshot room twice (the second round: `spatimesh-159/logs/mac-test2.txt`), and carried in
Spatiand.app.

**The tree's shared stack** is `refs/mac/written-back` in the Mac tree (the commit equal to
patches/ as last written back); what the Mac's tests found in shared code is committed above it,
beneath the port, with `mac/commit-patch.sh <patch>`, and `save-wip.sh` writes those commits to
`mac/wip/shared/` until they are folded into patches/ (then move the ref). At 159 two (folded into
0034 on 2026-12-09, the ref moved to 57ba41558e, `mac/wip/shared/` empty again), both
fixups of 0034, found by a page's Save as (Ctrl+S): without D-Bus (the Mac, Android's libc) 0034
handed the request to LinuxUi, which there is `FallbackLinuxUi` and gives no dialog (nullptr), and
the browser ended when the room's chooser was not in `SPATIAND_APPS_DIR`; and the chooser answered
every choice with the file type index 0, which a page's Save as reads as "no kind"
(`SAVE_PAGE_TYPE_UNKNOWN`, a CHECK in `GetMimeTypeForSaveType`) -- **every system's**: the Deck in
the room too.

**Taking the shared cures of 2026-12-30** (fifteen `fixup!` commits of the Linux tree, already folded into
`patches/`): `git format-patch` there, `git am` here on top of the port, built, and then put beneath `mac/0001-0002`
with three `git replay --onto` on side branches (the fixes onto `refs/mac/written-back`, then the two Mac patches and
the port onto them), the branch and `refs/mac/base` moved to the result and `refs/mac/written-back` to the fixes:
the same tree to the last byte, so no file is touched and nothing is compiled again. `commit-patch.sh` does the same
for one patch at a time. One cure needed the port: its `#if BUILDFLAG(IS_LINUX)` in `BrowserView::Restore()` is
`|| BUILDFLAG(IS_MAC_LINUX_UI)` here, a commit of the port. **Look for a bare `IS_LINUX` in every shared cure taken
here** (`grep '^+.*BUILDFLAG(' <the patches>`): the Mac's build passes without it and leaves the cure out. And the
work folder's `ozbuild.sh` is a copy: it was a day behind the repository's (the shared BoringSSL's lines) and is
copied anew before a build.

**Traps of the 159 carry:**

- **gclient's full history.** `gclient sync --no-history` in a cloned tree whose dependencies are
  shallow clones fetched each dependency's whole history: 26 GB in ten minutes, the disk down to
  14 GB. Stopped; `mac/shallow159.sh` instead brings each git dependency to the revision of
  `gclient revinfo` (`logs/revinfo159.txt`) with `git fetch --depth 1`, checks it out, makes it
  shallow there and gc-s it (59 shrunk; 28 GB free again); then `gclient sync` has nothing to fetch
  and `gclient runhooks` runs. Next month: the same, with that month's revinfo.
- **siso's job limit.** The first build pass, `siso ninja ... --offline` with no limit, ended in a
  **kernel panic** of littleotter (07:35, "watchdog timeout: no checkins from watchdogd in 93
  seconds"; the report counted 161 python3 processes, 15 MB free of 32 GB, 16 GB compressed).
  With `--offline` siso runs its would-be remote steps on the machine under its remote limit, which
  is in the hundreds. `mac/ozbuild.sh` (and build.sh's `build_mac`) now give it ten jobs of every
  kind (`SISO_LIMITS=local=10,remote=10,step=20`, `-local_jobs 10`; `-remote_jobs` is refused
  without a remote service). **Never run siso unlimited on the Mac.** `mac/idle-run.sh` runs a pass:
  it stops the build under 25 % free memory (`memory_pressure`) and, unless `IDLE_BUSY=0
  IDLE_FIRST=0` (the owner allowed building while he uses the Mac on 2026-12-09), while the Mac is
  in use; `mac/diskguard.sh` stops it under 5 GB of disk.
- **New Linux-UI branches upstream.** The wip knows only the switches of the Chromium it was made
  on. `mac/bsdnew.py` lists the widenings to BSD that the newer FreeBSD port (www/chromium 158 at
  this carry) has and the older one (156) had not, placed as `bsd-map.py` places them, only on a
  line that is still exactly Linux's; and `mac/gated.py <tag>` lists each C++ line added since a
  tag (here Spatiand's patches newer than the wip: 0035-0049) under an `IS_LINUX` condition without
  `IS_MAC_LINUX_UI`. Eleven upstream lines were widened (enterprise release notes in the app menu,
  the omnibox-everywhere drag, document PiP, a detached tab's size cap, the native theme before
  Init, accessibility announcements) and Spatiand's place, Live Text, Translate, Saved in and the
  close asking; left Linux's on purpose: per-profile .desktop files, fontconfig, VA-API flags.
- **The Wayland clock check.** 159 made `WaylandConnection::OnClockId`'s check that TimeTicks is
  Linux's `CLOCK_MONOTONIC` a CHECK (reported now, fatal from M163): every start logged "Check
  failed ... LINUX_CLOCK_MONOTONIC (3 vs. 1)". Not for Apple: TimeTicks is mach time there and
  `ConvertPresentationTime()` converts from the server's clock (in the wip, `#if
  !BUILDFLAG(IS_APPLE)`).
- Link-time leftovers of 159 (all Mac-only, in the wip): a second
  `ResetKeepAliveWhileHidden` call in the app shim manager, the omnibox-everywhere Cocoa helpers,
  `shell_integration_linux`'s per-profile desktop entry (answered "none" on the Mac, as Linux with
  the feature off), the unexportable keys page and the web app notification recovery controller
  built for the Linux UI too.

**FFmpeg: one, and SpatiMesh loads it.** Spatiand.app carries one FFmpeg, in its
`Contents/Frameworks` (`mac/make-app.sh`, from `third_party/ffmpeg/out/mac` of the Spatiand
checkout), and SpatiReel, SpatiLoupe, SpatiShelf **and SpatiMesh** load that file: the owner's rule
of 2026-11-26, one copy of every library the apps can share. For SpatiMesh that takes three things,
each of which `third_party/chromium/mac/ozbuild.sh` does or checks:

1. **The exchange.** `python3 build/linux/unbundle/replace_gn_files.py --system-libraries ffmpeg`
   puts the port's `build/linux/unbundle/ffmpeg.gn` in the place of `third_party/ffmpeg/BUILD.gn`,
   so that Chromium compiles against Spatiand's FFmpeg (`third_party/spatiand_ffmpeg`, staged by
   its stamp) and links its libraries by name. It is a state of the tree, not a commit: **a tree
   that is moved or made again has Chromium's own FFmpeg back.** `ozbuild.sh` makes the exchange
   whenever it is not there. Linux and Android have had this in `third_party/chromium/build.sh`.
2. **Where it looks.** The framework's search paths (`ffmpeg.gn`): first
   `@loader_path/../../../../../../../Frameworks`, which from
   `Spatiand.app/Contents/Helpers/SpatiMesh.app/Contents/Frameworks/SpatiMesh
   Framework.framework/Versions/<version>/` is `Spatiand.app/Contents/Frameworks`; then
   `@loader_path/Libraries` and `@loader_path/ffmpeg`, for a SpatiMesh.app run from the build
   folder, where `ozbuild.sh` leaves **links** to the staged build, never copies.
3. **The checks.** A build whose framework does not name `@rpath/libavcodec` or lacks that first
   search path fails, however well it compiled; `mac/make-app.sh` takes the links out of the
   SpatiMesh it carries, refuses one that would not load the app's FFmpeg, and refuses an app
   with more or fewer than one `libavcodec` in it.

What went wrong before (found 2026-12-28, by the owner's question): the exchange was made by hand
on the 159 tree (12-09) and was undone when the tree moved to 160 (12-17). From then SpatiMesh on
the Mac ran **Chromium's own FFmpeg, built into its framework**, while a copy of Spatiand's sat
unused in the framework's `Libraries` and another in the app: two copies of the files and a third
FFmpeg in use. `ldd`-like checks did not show it, because the copies were there; what shows it is
what the program names (`otool -L`) and imports (`nm -u`). After any move of the tree, look at
both.

FFmpeg itself is independent of the Chromium SpatiMesh is on: built on the newest BoringSSL at
hand, the same commit on the Deck, the phone and the Mac (`third_party/ffmpeg/versions.sh`; on the
Mac a copy of deepmagpie's checkout in `~/Developer/spatiand-boringssl`). Since 2026-12-29 that is one
shared library, `libspatiand_boringssl_<commit>.dylib` beside FFmpeg's in `Contents/Frameworks`, which
the room and the applications load too; SpatiMesh loads it through libavformat, and does not meet
it: its names have a prefix (`third_party/boringssl/build.sh`).

**ANGLE: one, and SpatiMesh loads it.** The room, the applications and SpatiMesh draw with OpenGL ES
through ANGLE on Metal, and since 2026-12-29 through the same two files, `libEGL.dylib` and
`libGLESv2.dylib` in Spatiand.app's `Contents/Frameworks` (the owner: "one source for all, fix one
for all"). Until then the app held ANGLE twice, of two versions: a copy made once from Chromium
157's build, for the room, and 160's built into SpatiMesh's framework. What makes it one:

1. **The argument.** `use_static_angle = false` (`third_party/chromium/mac/args-mac-ozone.gn`;
   Chromium's default is true): ANGLE is two libraries, of the tree's own revision, which the bundle
   step puts in the framework's `Libraries`. The argument is in `out/mac-ozone/args.gn`, which no
   patch carries: **a tree made again needs it again**, and `ozbuild.sh` starts no build without it.
   Upstream means to remove it (`ui/gl/BUILD.gn`, crbug.com/514229803): look at each move to a newer
   Chromium whether it is still there.
2. **Where it looks.** `ui/gl/init/gl_initializer_mac.cc`, which starts GL on the Mac, also for
   the Linux UI (`ui/ozone/common/egl_util.cc`, with its Linux names, is not called on the Mac):
   Spatiand.app's `Contents/Frameworks` first, seven folders up from the framework as for FFmpeg;
   then, as Chromium does, the framework's `Libraries`, for a SpatiMesh.app run from the build
   folder.
3. **The GPU process's sandbox.** FFmpeg is loaded with the framework, before the sandbox is
   entered; ANGLE is opened later, inside it, and Spatiand.app's `Contents/Frameworks` is outside the
   bundle the sandbox lets it read. `sandbox/policy/mac/gpu.sb` allows those two files and nothing
   else there, by a parameter the browser sets where they are (`SetupGpuSandboxParameters`).
4. **No allocator shim** (`build_overrides/angle.gni`): docs/mac.md, "Four things", 4. What that
   gives up: ANGLE's pointers checked by PartitionAlloc (MiraclePtr) in the GPU process, which a
   library with a PartitionAlloc of its own would hardly have had either.
5. **SwiftShader**, the drawing in software when the GPU's fails: ANGLE looks for it and for the
   Vulkan loader beside itself, and they stay in SpatiMesh's framework. So the port gives ANGLE a
   search path: an environment variable, `ANGLE_VULKAN_DIR`, as ANGLE takes its other settings, which
   `gl_initializer_mac.cc` sets in SpatiMesh's own process before it loads ANGLE from
   `Contents/Frameworks`. The room does not set it: it asks ANGLE for Metal by name, and an ANGLE
   asked for Vulkan there finds no loader and says so (`eglInitialize` fails), as before. (For an
   hour on 2026-12-29 a link in `Contents/Frameworks` stood in for this.)
   The change to ANGLE is `third_party/chromium/mac/wip/angle.patch`, two files of
   `src/common/vulkan`. `third_party/angle` is a repository of its own that the port's commits do not
   reach: the change lies **uncommitted** in it, so that its revision, which the libraries name, stays
   Chromium's. **A move to a newer Chromium undoes it**, as it undoes FFmpeg's exchange; `ozbuild.sh`
   makes it again from the patch, and stops before building if the patch no longer applies: then
   change the two files by hand and run `save-wip.sh`, which writes the patch.
6. **The checks.** `ozbuild.sh` fails a build with ANGLE in the framework, without one of the two
   files, with the shim, of another revision than `third_party/angle`, or without the search path;
   `mac/make-app.sh` moves the two files into `Contents/Frameworks`, refuses a SpatiMesh with ANGLE
   built in or without the search path, and an app with more or fewer than one of each.

The framework still holds ANGLE's shader translator and its reading of the GPU's data, which
Chromium always links; "ANGLE ... git hash" in the framework's strings is the mark of the whole.

**Tested on 159** (snapshot room; `spatimesh-159/logs/mac-test2.txt` and the first round in
`mac-carry.log`): start, pages, 21 Settings pages, H.264/HEVC/VP9/AV1 on VideoToolbox (AV1 claimed:
the hardware decodes it), keys, Ctrl+L and typing, Ctrl+click, the page and text menus, the app
and profile menus (SpatiMesh, Ctrl shortcuts, Exit), an emoji from the room's keyboard
(text-input-v3), a page's sound placed at its window, the room's chooser from a file input and
Save as (after the two fixes), a download, Translate (says no translator is set where none is),
the PDF viewer's page bar and Save, the profile lock with the fingerprint through a stand-in
SpatiKey, SpatiKey's bar, the profile hold between two rooms (two "machines"), an unpacked
extension, chrome://gpu (all hardware, no GPU process crash). chrome://settings/syncSetup logs a
console "Assertion failed" and lands on "Your profile" -- the same on Linux 159: shared, not the
Mac's. Not tried: Live Text's reading, "Saved in" a remote, the place's asks with SpatiLoupe,
Translate with a translator.
