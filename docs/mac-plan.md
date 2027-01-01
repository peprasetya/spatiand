# Spatiand on macOS: where the idea stands

> **The room in the glasses was rebuilt on 2026-10-09 as the Deck's own compositor: see
> [mac.md](mac.md).** What this file says about the room's renderer, menus and input is how it
> was before, kept for what it records about macOS. Windows on the Mac without glasses, pairing
> and the Mac as a host are as described here.

A hand-off for a fresh session: what was decided, what was learned, and what is built.

## What the owner wants

**Spatiand on the Mac is a menu-bar app, and the glasses are optional.**

* **No separate screen.** A Mac (like the Beam Pro) already has a screen, a keyboard and a
  mouse, so no sidecar display is needed. Spatiand lives as an icon in the menu bar. Its menu
  shows what the Deck's sidecar shows -- state, computers, windows -- and the **sound output
  choice**.
* **Without glasses**, everything Spatiand shows -- applications from a remote computer, and
  later native Spatiand apps -- is an ordinary window on the Mac, beside the Mac's own windows,
  which stay exactly where they are. Sound is flat stereo. This makes the remote protocol
  useful with no glasses at all.
* **With glasses plugged in**, the same windows go into the 3D world, placed and curved like
  the Deck's, with spatial sound. Unplugged, nothing opens on the Mac by itself: a window is brought to it, and a
  computer connected to again, from the menu (the owner, 2027-01-01).
* **VR applications** (a Second Life viewer, SpatiWorld) are told to switch to a non-VR mode
  when there are no glasses, and back to VR mode when there are. That is a message in the
  protocol and a mode in the application, not something the compositor can fake. Without
  glasses the sound of such an application is flat stereo.
* **The clipboard works across machines**, both ways, as it does on the Deck
  (`crates/spatiand-stream/src/clipboard.rs`).
* **Stretch:** the Mac shows its own windows and sound per app, as Linux does. See "What was
  learned about capture" for why that is the hard way.

### Input

A Mac has no dual trackpad and no STEAM / `⋯` buttons, so they are emulated:

* the mouse and trackpad are *taken by Spatiand* while it has the pointer, and projected into the
  window, cursor included;
* two-finger scroll is scroll (the zoom of a window);
* three, four and five finger gestures act on the projected virtual screen;
* **Ctrl-Space** opens the Spatiand menu (the launcher, `⋯` on the Deck);
* **Ctrl-Tab** opens the settings (the HUD, STEAM on the Deck).

### One idea, two presentations

The same session code serves both. What differs is where a window is drawn: in the glasses'
world (when plugged in) or in an `NSWindow` (when not). A window's picture, sound, input and
clipboard travel the same way either way, so the Mac client is the remote protocol's client
with two ways of showing what arrives.

## Architecture (proposed)

* **Swift for the Mac front end:** the menu-bar icon, windows, settings, audio-device choice and
  glasses detection. Decoded video goes to an `AVSampleBufferDisplayLayer` (hardware decode and
  display from the stream's access units with no copying), sound to `AVAudioEngine` on the chosen
  device.
* **Rust for the link:** `spatiand-stream` (QUIC, pairing, framing, clipboard, catalogue)
  already builds and tests on the Mac and is shared with the Deck and the host. The Swift app
  would call it through a thin C interface rather than re-implement the protocol.
* Not decided: whether the 3D world on the Mac reuses the Rust renderer or HoloFrame's Metal
  one.

## Status

`mac/` is a Swift package; `crates/spatiand-mac-core` is the Rust link it calls. `mac/build.sh`
builds both. This Mac is paired with the owner's host and everything below was run against it.

**Works (each checked end to end with a headless self-test, `Spatiand --selftest-*`):**

* Pairing from the menu (the host shows a code, it is typed on this Mac, and the host is
  written down only once both have proved it; since 2026-11-10, see `spatiand_stream::pairing`).
* A host's applications as ordinary Mac windows: HEVC/H.264 decoded by VideoToolbox and shown by
  an `AVSampleBufferDisplayLayer`; the mouse, wheel and keyboard go back (Command stands in for
  Control, switchable); resizing asks the host's window to resize; closing asks the application
  to close.
* A window that was already running when the session arrived is shown (its first keyframe is
  kept if it beats the window, and a window with no picture asks again each second).
* The clipboard both ways: text (small travels with the offer) and PNG images (fetched when
  announced, up to 8 MB). Mac to host was seen arriving in the host's log.
* Sound from a host, folded to flat stereo and played into the chosen output device.
* The host's cursor shape; the menu-bar menu; a settings window; Ctrl-Space (the menu) and
  Ctrl-Tab (the settings) as global hot keys. Both chords were granted on the owner's Mac;
  Ctrl-Space is the system's input-source switch if that is turned on, and Ctrl-Tab is taken
  from every other application while Spatiand runs, so both can be switched off.

* **The glasses message.** The Mac tells the host whether the buddy has glasses on
  (`ClientMessage::Glasses { on }`, last in the enum), when it connects and whenever they are
  plugged or unplugged, or the "Show windows" choice changes. A host assumes `on` until told, so
  the Deck and the Beam Pro are unaffected. When it is `off` the host tells each virtual-reality
  application on its control socket, in the same words it uses for the render size:
  `set_glasses 0`, and `set_glasses 1` when they come back (see `appcontrol.rs`). Seen: the
  host told Firestorm `set_glasses 0` as it launched. **No application acts on it yet**:
  honouring it -- drawing an ordinary flat view -- is up to the viewer (SpatiWorld first).

* The keyboard, seen: Down three times and Return, sent as evdev codes the way a key press is,
  moved the host's settings app to another page.

**Written but not seen working:** the cursor shape; the sound itself (the fold is tested, nothing
was played); the pointer capture. **Menus:** the host composites a window's menus into that
window's own picture and never announces them as windows (`parent` is always `None`), so they
appear with the window and the Mac's popup panels (`RemotePopup`) are unused until a host
announces one. A Qt menu did not open from a synthetic click in the harness, and the terminal
(an X11 Qt program) did not take synthetic keys -- both look like that application's behaviour on
the host, and the Deck would see the same.

**The glasses path (built 2026-10-05, tried on the real glasses).** With glasses plugged in and
"Show windows" on its default, the windows leave the desktop and go into the room:

* The glasses are put into their side-by-side mode (3840x1080) -- they re-enumerate, offer the
  mode, and macOS has to be asked for it for the session -- and their display is taken over with a
  Metal window, a frame every refresh. If no 3D mode turns up it falls back to one eye.
* The head comes from the glasses' own IMU over USB HID (`XRealDevice.swift`, from HoloFrame) into
  the **same tracker the Deck uses** (`spatiand-track`, via `crates/spatiand-mac-core/src/room.rs`).
  The temple button recentres.
* Where windows are, what the pointer is over, what to draw, and the pinned-to-the-glass window
  are Rust (`room.rs`, reusing `spatiand-render`'s ray, bend and picture-in-picture maths) and are
  unit-tested. Each window is decoded with VideoToolbox, textured onto strips bent round the
  buddy (the Deck's own geometry), and drawn once per eye.
* The Mac's mouse, trackpad and keyboard are taken (a transparent window; no Accessibility
  permission) to steer a cursor in the room: clicks, the wheel and keys go to the window pointed at.
  Option-drag moves a window, Option-wheel or a pinch resizes it. Ctrl-Option-G gives the Mac its
  input back, and so does switching to another app. Other chords: R recentre, P pin to the glass,
  B bring here, C and S the pinned corner and size, W close the window.
* Ctrl-Space (Ctrl-Tab too) opens a menu *in the glasses*: what the host can open, which windows to
  bring here, recentre, pin, close, the pinned corner and size, the video limit.
* Sound is placed where its window is, by the Deck's own binaural renderer (`spatiand-audio`:
  stage directions, the head-related filters or the parametric panner, the plain blend), following
  the head; 5.1, 7.1 and 7.1.4 from the host are placed channel by channel.
* Windows of this Mac can be brought into the room too (the menu: "Windows of this Mac"): captured with
  ScreenCaptureKit and drawn like any other, with no encode or network. Clicks, the wheel and keys are posted at the
  window's application with `CGEvent.postToPid` and the window named in the event, so the window need not be in
  front. **Needs Screen Recording to show and Accessibility to click; the click path is untested** (the tool that
  built it is not trusted to post events).
* Unplugging, quitting, and `kill` all give the glasses their ordinary mode back and the Mac its
  pointer. Unplugging no longer restarts the app (2026-11-08): the session goes on, its windows
  put aside (docs/mac.md). HoloFrame's lesson, that a vanished display leaves a ghost window in
  the window server for the life of the process, is paid as one such window per unplug.

`Spatiand --selftest-room <address> <fingerprint> <app>` draws the room offscreen with no glasses
(`/tmp/spatiand-room*.png`); `SPATIAND_DEBUG_SNAPSHOT=/tmp/g.png` on the app writes what the glasses
are showing every few seconds.

**The Mac as a host (built 2026-10-05, tried over loopback only).** The menu's "Let other devices use this
Mac's windows" makes this Mac listen on port 47600, speaking the Linux host's protocol, so a Deck or a Beam Pro can
pair with it (the menu opens pairing for two minutes and this Mac shows a code to type on the device) and open its running
applications: the transport is Rust (`host.rs`: QUIC, a gate for paired devices, the control stream, packetised
pictures), the rest is Swift (`MacHost.swift`: ScreenCaptureKit capture, `HostEncoder.swift` hardware HEVC, input posted
back at the application, close and resize through Accessibility, the clipboard). `Spatiand --selftest-host
[bundle id]` has the client half of the same app connect to the host half over 127.0.0.1 and photograph what comes
back: three Terminal windows arrived with real pictures. **Not tried:** a real Deck or Beam Pro, and clicking or typing
(they need Accessibility, which the tool that built it does not have). A session's Control key is made Command
(not in terminals), so copy and paste feel native; sound from the Mac's applications is not sent.

**Added afterwards the same week:**

* **Title bars.** Every window in the room has a bar above it (`RoomTitles.swift`; the room's maths gives it a hit
  zone of its own): the window's name, a button to pin it to the glass and one to close it. Taking the bar carries
  the window round the room. A window pinned to the glass has none.
* **Trackpad gestures** (`GestureRecognizer.swift`, tested in `LocalTests`; the raw touches come from the key window,
  no private interface). Three fingers: swipe sideways brings the next window here, up opens the menu, down puts it
  away, a tap recentres. Four: swipe moves the window pointed at, pinch resizes it. Five: pinch gathers every window
  in front of you, spread gives them room. macOS keeps its own meanings for these (and has three-finger drag on here),
  so while three fingers are down the pointer and its button presses are the gesture's, and the settings list which
  system gestures are on, for the owner to turn off.
* **A measured head.** The app carries libmysofa and the KEMAR dataset it ships (`tools/build-hrtf.sh`, built once
  and put in the bundle by `make-app.sh`; licences in `Resources/hrtf/NOTICE.txt`), so a sound can be put behind you.
  Without them, or when run from the build folder, it falls back to the parametric head.

**Added after that:** resizing a host's window from the room (drag its bottom right corner, press the fit button on its
title bar or in the menu, or make it bigger with the four-finger pinch: the host is asked for that many pixels at the
density windows start with, and the window grows with the answer rather than stretching; a Mac window is resized through
Accessibility), and sound from the Mac's own applications when the Mac is the host (ScreenCaptureKit captures one
application's sound, sent as the same raw stereo stream the Linux host sends; tested over loopback). The Mac still
plays that sound itself too: there is no way to take it from the speakers and leave it in the capture.

**Not built:**

1. Notarisation: `mac/make-app.sh` installs `~/Applications/Spatiand.app`, signed with HoloFrame's self-signed
   "HoloFrame Dev" certificate when it is in the keychain (so the Screen Recording and Accessibility grants survive
   rebuilds), ad hoc otherwise. Not notarised, so for this Mac only.

## The Mac as a host (later)

The same protocol the other way round, for sending a Mac's windows to a Deck or a Beam Pro. It
would be a *capture* host rather than a compositor: choose a window or an app from the menu,
capture it with ScreenCaptureKit (zero-copy `IOSurface`), encode with VideoToolbox's hardware
encoder, and serve it through `spatiand-stream`'s transport, pairing and catalogue exactly as
`spatiand-host` does. Input comes back as `CGEvent`s (needs Accessibility permission), sound is
the app's own, captured by ScreenCaptureKit as stereo, and the clipboard is the same pasteboard
code this client already has. None of `spatiand-host`'s code applies (it is a Wayland
compositor); the protocol, the pairing and the clipboard rules do.

## Where the code to start from is

* HoloFrame (a separate Swift project of the owner's): the macOS XREAL head tracker the Rust
  tracker came from, and the virtual display work. Its `HeadTracker.swift` is the origin of
  `crates/spatiand-track/src/tracker.rs`; check its history before touching drift.
* `spatiand-render` and `spatiand-shell` already build and test on the Mac. The compositor
  crate (`spatiand`) needs smithay and does not; the Beam Pro port (`crates/spatiand-android`)
  shows how the session sources are shared by `#[path]` for a platform with no compositor.
* `spatiand-host` and `spatiand-stream` are the remote-app protocol. A Mac could be a host
  (pictures out) or a client (pictures in); see `docs/remote.md`.

## What was learned about capture on macOS

* ScreenCaptureKit hands over GPU buffers (`IOSurface`) with no CPU copy, so capturing a window
  or display *on the same machine* costs little: no encode, no decode. Cost grows with how many
  windows are changing and how large they are. Encode/decode only appears across a network.
* It captures windows that are covered, but not minimised or hidden ones.
* It can capture the audio of chosen apps, before the system mix, as stereo only. Whether the
  Mac can be silenced meanwhile (output to a null device) is **untested**.
* **Untested:** the probe at `mac/tools/sckaudio.swift` (build with `swiftc -O sckaudio.swift
  -o sckaudio`; it has a `list` and a `capture <bundle id> <seconds> <channels>` command). It needs Screen Recording permission for whatever
  launches it, and the assistant's own shell was refused with error -3801 and no prompt. Run it
  from Terminal.
* Virtual displays on macOS rest on an interface Apple has not formally documented (what
  DeskPad and BetterDisplay use). HoloFrame already creates one.

## Cautions for the input design

* **Ctrl-Space** is macOS's default shortcut for switching input source, and **Ctrl-Tab** is
  next-tab in browsers and many apps. Taking either globally means an event tap, and an event
  tap needs the Accessibility / Input Monitoring permission. Decide whether to capture them only
  while the glasses are active, and what the escape is when something goes wrong.
* Taking the pointer from macOS likewise needs an event tap (or a transparent full-screen
  capture window). Keep an unmistakable way back to the real cursor.
* Three-to-five finger gestures are already macOS's own (Mission Control, Spaces, Launchpad);
  they will need to be suppressed or remapped while Spatiand has the pointer.

## Open questions

1. Does the Mac also act as a *host* (its own windows out to a Deck or Beam Pro), or only as a
   client of other computers' applications? The menu-bar design above is the client.
2. The 3D world on the Mac: the Rust renderer, or HoloFrame's Metal one?
3. How the VR/non-VR switch is carried: a new message in `spatiand-stream`, and what an
   application has to do to honour it (SpatiWorld is the first).

## A Deck's scroll into a Mac window, and the stream (measured 2026-10-30)

On the owner's real stream, from the session's own count of frames (`remote <host>: N shown in 2.0s`;
`the window in front drew N` is that window alone).

- **The host puts the real pointer in place once per gesture.** `CGWarpMouseCursorPosition` waits on
  the window server, up to 65 ms. Once per scroll event it took the stream from 55-61 frames per 2 s to
  37, 17, 7, 4, 3, 0, 16, 22, 8, and held the host to 45 events a second against the Deck's 72, so
  scrolls were still being replayed ten seconds after the thumb had gone. Once per gesture: 56-65, no
  dip. Each event posted takes in all that has arrived, so a host held up catches up at once.
- **Through the real host from a Deck test room** (`SPATIAND_REMOTE=1 SPATIAND_THUMBS=...`, with
  `scrollwatch`-style listening on the Mac): a 2 s swipe is over on the Mac in about 2 s, the pointer
  stays, and the conversation moves. Frames stayed at 40-54 per 2 s throughout, for one window. The
  capture alone, with nothing else running, does 80-96: where the rest goes is not found.
- **The pointer does not queue either.** Movements over a Mac screen warped the real pointer too, sent every frame moved
  or not: the Mac's own cursor dragged and lagging, every press and scroll behind them, until the session closed. A
  position said again is now dropped, only the newest is kept, and only a press warps.
- **A pad's swipe is accelerated by the host** (`PadScroll.gain`), as a trackpad's is by the system
  and a posted event is not: 1 + points a second / 250, at most 4.
- **`minimumFrameInterval` is not the limit.** 1/60 and zero both give 48 fps with the Mac's screen
  alone (47.95 Hz) and the Mac cool. An earlier comparison showing 16 against 55 was made while the
  glasses were being plugged in and the Mac was hot.
- **The Mac's Wi-Fi hop is the jittery one.** Deck to router 0.8/3.0/6.7 ms; Mac to router 1.3/14/89 ms,
  with a spike of 20-30 ms every half second exactly and one 3 s stretch of 100-350 ms. Suspected
  AWDL and scanning, not proven; `awdl0` is active. Turning it off is the owner's to do.
- **Heat and WindowServer.** `pmset -g therm` CPU_Speed_Limit fell to 47-60 while builds ran on the Mac
  and stayed there a while; 100 once cool. WindowServer takes 50-65% of a core with nothing captured.
  `loginwindow` holds 80 full-screen windows, two more after a cycle of the glasses, and
  `com.apple.spaces` remembers stale virtual displays: suspected, not proven; a reboot would test it.

## A Mac with no screen but the glasses, built over ssh (littleotter, 2026-11-09)

littleotter is an M6 Mac mini with nothing plugged in but the glasses, built and run from deepmagpie
over ssh (`git push littleotter master`, then `make-app.sh` in `~/Developer/Spatiand` there).

- **The virtual screen becomes the main screen** when the glasses are the only display
  (`MacScreens.leadIfAlone`): the menu bar, the Dock and every window go to it, and the room shows it
  under Screens; the glasses show the room alone. Only once the glasses show two eyes -- rearranged
  while they were changing to it, their display never came back until Spatiand quit -- and arranged
  twice, since a new virtual screen has no size until the displays are arranged and macOS put the
  glasses back as the main screen when it got one. For the login only. `Spatiand --virtual-screen-only
  [seconds]` makes it alone, for macOS's mirror-or-extend question the first time (choose Extended).
- **The trackpad is macOS's, even a Bluetooth Magic Trackpad.** Opened "seized" through IOHID, with
  Input Monitoring allowed, the open succeeds and nothing changes: no reports reach the program and the
  cursor goes on moving. What can be had is the fingers, frame by frame (about 67 a second from a Magic
  Trackpad), through MultitouchSupport (`SPMultitouch.c`): handed to the pointer's thread, which is
  real-time (`sp_thread_realtime`), and made into the room's pointer, scrolls and gestures there
  (`RoomTap.heard`), never on the main thread. macOS's own gestures are only dropped then. Where the
  framework is missing, the touches of macOS's gesture events, read on the main thread, as before.
- **Signing over ssh.** The login keychain is locked to an ssh session, so the "HoloFrame Dev"
  certificate there lives in a keychain of its own, `~/Developer/spatiand-signing.keychain-db`, its
  password in `~/Developer/.spatiand-signing-pass`: `SPATIAND_SIGN_KEYCHAIN` and
  `SPATIAND_SIGN_KEYCHAIN_PASS` give them to `make-app.sh`. With it, permissions given to Spatiand
  survive rebuilds; signed ad hoc, each rebuild lost Accessibility, and the room covered the screen
  with nothing able to reach it.
- **Locked, the glasses are macOS's.** Its lock screen is drawn on the main screen, which was the
  virtual one: the glasses woke from a long sleep to the wallpaper, with nothing to answer
  (macOS locks 5 minutes after the last input there). On `com.apple.screenIsLocked` the room leaves
  the glasses (they go back to one eye) and they are made the main screen again
  (`MacScreens.yieldToGlasses`, retried whenever the screens wake while locked, and on a start
  while locked); `com.apple.screenIsUnlocked` brings the room back as a plug-in does. A short
  sleep with no lock the room comes back from by itself (tried: 20 s asleep, back at 60 fps).

## A screen in the room is the Mac's own (2026-11-11)

The owner: "when screen is pulled to the room, make it as native mac, don't override mac behaviour.
if the screen hidden, then spatiand override the mac behaviour." What that is in the code
(`RoomWindows`), each decision said in the log (`windows: ...`):

- **Nothing on a screen that is on show is in the room twice.** Windows on show there are put away
  when the screen comes out and come back when it goes (`screenOut`, `screenIn`); a window that
  opens there, one the Mac brings to the front there, a question macOS asks there, and the windows
  of an application asked for from the launcher or a notice (`follow`) all stay in the screen
  ("left to the screen"). One chosen from the list of windows by hand still comes out. Which screens
  are on show is kept by what was asked for, not the display's number, which changes each time the
  virtual screen is made anew (a lock).
- **Nothing on it is brought forward or made active by the room alone.** The room gives a window the
  keys for many reasons that are not the buddy using it (its bar taken hold of, its edge pulled, it
  came out, the window that had the keys was put away); each used to raise it on the Mac and make its
  application the active one, over whatever was being used in the screen. While its screen is on
  show a window pulled out beside it is brought forward only by a press in its own picture, the
  first key typed into it, a scroll or pinch begun over it while it is covered, or its menu button.
  With no screen on show everything is as it was.
- **A press in a screen is a press**, not a press and a drag: no drag is posted until the pointer
  has left the place by four points. macOS leaves a window behind while something is dragged out of
  it, so the few points a head or a pressing finger moves kept a pressed window from coming forward.
- **The glasses going forgets all of it** (`clear`): the screens on show, what was put away for
  them, where the pointer was, what was pressed and held.
- The same for a session this Mac is a host to (`MacHost.onSharedScreen`): a window on a screen the
  session is shown is not sent beside it unless asked for, nor made active for being given the keys.

`Spatiand --selftest-screen-windows [--sizes]` (with `SPATIAND_TEST_ONLY_BUNDLE=com.apple.TextEdit`)
walks through it with TextEdit's windows and says PASSED or FAILED for each step; it opens windows
and changes the front application, so not while the Mac is being used.

## The virtual screen's sizes (2026-11-11)

The virtual screen offers fourteen sizes at once, 1280x720 to 7680x2160 (`MacScreens.sizes`), of any
shape -- macOS takes a list of unlike modes (`SPVirtualDisplay initWithModeWidths:`), it need not be
the one-aspect ladder HoloFrame's was. System Settings -> Displays chooses among them while the screen
is in use, and so does Spatiand's own settings window (which now changes the size in place and no
longer makes the screen anew). A size chosen in macOS's settings is kept for next time
(`MacScreens.noteMode`, the `virtualScreen` default) -- unless it came within seconds of a display
coming or going, when it is macOS laying the displays out again (it put the screen at 1280x720 when
the glasses' question was answered) and the screen is asked back to the size chosen. The picture in
the room follows a change of size (`MacCapture.followResize`), and the pointer with it. 1920x1080
is the default. One display to macOS whatever its size (serial 0x53500001; it was a serial per size).

Two pixels a point: `defaults write com.peprasetya.spatiand virtualScreenHiDPI -bool true` and a
restart. macOS then offers each size sharp as well; tried only as far as the modes being offered
and taken (a 1920x1080 desktop in 3840x2160 pixels), not in the room. The largest size is then
offered sharp only (15360x4320 pixels, more than the 7680x2160 the plain one has).
