# Spatiand on the Mac: the room is the Deck's compositor

On 2026-10-09 the Mac's room was rebuilt. Before, it was a second implementation: a Metal
renderer, menus, title bars, a pointer and a controller mapper written again in Swift and Rust,
which had to be made to match the Deck feature by feature and never quite did. Now it is built
the way the Beam Pro's is: **`crates/spatiand-mac` compiles `crates/spatiand`'s own modules by
path**, so the room, the launcher, the settings, the pointer and its resize cursors, the window
frames, the on-screen keyboard, the environments, the controller layouts and the status bar are
the Deck's code, not a likeness of it.

```
 Spatiand.app (Swift)                       libspatiand_mac.a (Rust)
 ┌─────────────────────────────┐            ┌───────────────────────────────────────────┐
 │ GlassesScreen  a window on  │ sp_glasses │ mac/egl.rs      ANGLE (GLES on Metal),     │
 │                the glasses  │───────────▶│                 a CALayer, a display link  │
 │ RoomTap        mouse, keys, │ sp_pointer │ mac/controller  the Deck's controller      │
 │                trackpad     │ sp_key     │                 state, from a Mac's devices│
 │ RoomWindows    capture, and │ sp_window_*│ mac/local.rs    each Mac window an ordinary │
 │                real clicks  │◀───────────│                 window, via remote::client │
 │ PadInput       controllers  │ sp_pad_*   │ mac/pads.rs     GamepadState, as on Android│
 │ Notices        banners      │ sp_notice  │ scene.rs        the card under the clock   │
 │ MacSound       app taps     │sp_app_sound│ spatiand-audio  server_fed.rs + Core Audio │
 │ RoomMenus      an app's own │ sp_menu_*  │ spatiand-shell  a list, like the settings  │
 │                menus        │            │                                            │
 │ MacScreens     displays, a  │ sp_window_*│ mac/local.rs    a screen is a window       │
 │                virtual one  │            │                                            │
 └─────────────────────────────┘            │ ── and the frame loop itself:              │
   2D mode, pairing, the Mac as a host:     │    spatiand-android/src/android/backend.rs │
   unchanged (spatiand-mac-core)            └───────────────────────────────────────────┘
```

## What is shared, and how

* **The frame loop is Android's file**, `crates/spatiand-android/src/android/backend.rs`,
  compiled into both. What differs between a Beam Pro and a Mac is behind names each platform's
  module supplies (`super::egl`, `super::controller`, `super::pads`, `super::take_glasses`,
  `super::local_apps`, `super::notice`, …): see the table at the top of
  `crates/spatiand-mac/src/mac/mod.rs`.
* **Smithay** builds for macOS with a handful of Linux-only calls patched in corners a Mac never
  runs (X11 sockets, DRM sync files, a sealed keymap file, the external-image shader):
  patch 0003 of `third_party/smithay`, the one Smithay every platform builds
  (`third_party/smithay/PATCHES.md`); until 2026-12-01 the Mac had a copy of its own.
* **ANGLE** is the GLES driver, and the app carries one: the two libraries SpatiMesh's build makes
  (`libEGL.dylib`, `libGLESv2.dylib`, of the revision its Chromium names), in `Contents/Frameworks`,
  loaded by the room, the applications and SpatiMesh (docs/spatimesh-mac-port.md, "ANGLE: one").
  `mac/make-app.sh` takes them out of the SpatiMesh it carries and refuses an app with more or
  fewer than one of each. A room run from a checkout finds ANGLE in `mac/vendor/angle` (not
  committed), where `mac/fetch-angle.sh` puts links to SpatiMesh's build; only on a Mac where
  SpatiMesh was never built does it copy an installed Electron application's.
  `mac/xkbcommon/build.sh` builds libxkbcommon for both architectures.
* **Pictures** are `IOSurface`s bound as textures with no copy (`mac/remote_video.rs`), behind
  the same placeholder-and-token handover Android uses: a host's window decoded by VideoToolbox
  (`spatiand-video/src/mac_decode.rs`), or a Mac window captured by ScreenCaptureKit.
* **The glasses** are the Deck's driver over IOKit (`spatiand-hmd/src/iohid.rs`).
* **Sound** is the Deck's engine (`spatiand-audio/src/server_fed.rs`, shared with Android) on a
  Core Audio output unit.

## Four things macOS does that cost a day each

1. **A frame with alpha 0 is invisible.** The scene leaves whatever alpha blending comes to; a
   display ignores it and the window server does not. `egl::finish_frame` sets it to one.
2. **ANGLE attaches its Metal layer from the compositor's thread, at its first present**, and
   that thread has no run loop to commit the change: every frame was drawn into a layer the
   window server had never heard of. `egl::pace` flushes after each of a new window's first
   frames.
3. **ANGLE's swap does not wait for the display.** The frame clock is a `CVDisplayLink` on the
   glasses' display (`egl::follow_display`, `egl::pace`).
4. **ANGLE carries Chromium's allocator shim**, which takes over the default malloc zone when
   libEGL is loaded. Loaded by the session's thread while the main thread made the glasses'
   window, AppKit freed a block through the shim mid-swap and the app trapped at start
   (`TryFreeDefaultFallbackToFindZoneAndFree`, 2026-11-18, intermittent). `sp_begin` now loads
   libEGL and libGLESv2 on the main thread before the session's thread starts
   (`egl::load_early`). That was a workaround; **since 2026-12-29 the app's ANGLE has no shim**:
   it came with PartitionAlloc, which only ANGLE's own checked pointers used, and SpatiMesh's
   build for the Mac now makes ANGLE without it (`build_overrides/angle.gni`, in the port), as
   ANGLE's own release builds are. Its malloc is the program's: macOS's in the room, SpatiMesh's
   in SpatiMesh. `ozbuild.sh` fails a build whose ANGLE has the shim. `load_early` stays, as a
   precaution for an ANGLE copied from another application, which may have it.

## Building and looking at it without glasses

```
mac/build.sh                 # debug: Rust, then Swift
mac/make-app.sh              # release, signed, installed at ~/Applications/Spatiand.app

# One frame of any menu or view to a PNG -- the Deck's snapshot tool, on a Mac:
cd crates/spatiand-mac && SPATIAND_VIEW=launcher SPATIAND_VIEW_APPS=60 SPATIAND_VIEW_TYPE=co \
    SPATIAND_SNAPSHOT=/tmp/l.png cargo run

# The real session with stand-in glasses, in a window on the Mac:
mac/.build/debug/Spatiand --preview 20 [/Applications/Some.app]
mac/.build/debug/Spatiand --selftest-click      # the room's pointer clicks Calculator
mac/.build/debug/Spatiand --selftest-windows    # every Mac window in the room's list, hidden
mac/.build/debug/Spatiand --selftest-notice-room
```

`--preview` and the self-tests use their own preferences (`$TMPDIR/spatiand-preview`) and do
not connect to hosts. `--selftest-click` moves the real pointer: not while the Mac is in use.

### Installing on the Mac without disturbing SpatiMesh

On littleotter over ssh (`git push littleotter master` from deepmagpie first), the app is built
into a stage and swapped in only when it is whole, carrying the installed SpatiMesh across
unchanged: make-app.sh does not build Chromium, and a SpatiMesh taken from anywhere else is a
different browser. The working pair of 2026-12-11 is `~/Developer/build-1211mg.sh` and
`~/Developer/install-1211mg.sh`, each started detached (`setsid nohup ... &`) with a `.stage`
file saying where it is, since the Mac may be shut while it runs:

```
I=~/Applications/Spatiand.app; T=~/Developer/stage-X/Spatiand.app
K=~/Developer/spatiand-signing.keychain-db; P=~/Developer/.spatiand-signing-pass
cd ~/Developer/Spatiand/mac && SPATIAND_SPATIMESH_APP=$I/Contents/Helpers/SpatiMesh.app \
    SPATIAND_APP_DEST=$T SPATIAND_SIGN_KEYCHAIN=$K SPATIAND_SIGN_KEYCHAIN_PASS=$P \
    caffeinate -i -s nice -n 10 sh ./make-app.sh
# SpatiMesh and the Frameworks dylibs byte-identical to the installed ones, then the outer bundle signed again
rm -rf "$T/Contents/Helpers/SpatiMesh.app" && ditto "$I/Contents/Helpers/SpatiMesh.app" "$T/Contents/Helpers/SpatiMesh.app"
for l in "$I"/Contents/Frameworks/*.dylib; do cp -p "$l" "$T/Contents/Frameworks/"; done
security unlock-keychain -p "$(cat $P)" $K
codesign --force --keychain $K --sign <HoloFrame Dev's SHA-1> --identifier com.peprasetya.spatiand "$T"
codesign --verify --deep --strict "$T"
diff -r "$I/Contents/Helpers/SpatiMesh.app" "$T/Contents/Helpers/SpatiMesh.app"
# The swap: the room and its SpatiMesh asked to quit (TERM, up to 60 s and 20 s), the old bundle aside, the new one opened
pkill -TERM -x Spatiand; pkill -TERM -f "Applications/Spatiand.app/Contents/Helpers/SpatiMesh.app"
mv $I ~/Developer/Spatiand.app.replaced-X && mv $T $I && open $I
```

The old bundle is deleted once the new one is seen running (no backups kept). Before building,
check that no worktree on the Mac holds uncommitted fixes the build would leave out.

## In the glasses

* Control-Option-G switches the mouse and keyboard between the room and the Mac's own screen.
  Control-Space is the launcher, Control-Tab the settings, Control-Option-R recentres, Control-Option-W closes the window that has the keyboard. With no pad, the settings' Windows list takes the keys of its buttons: X hides, Y closes, Y held for five seconds forces the application to quit. While the
  room has the mouse the Mac's own pointer is hidden.
* The launcher lists this Mac (by name) and each paired computer; a machine opens to all its
  applications by name, and typing narrows them. Opening a Mac application brings its windows in.
  An application installed, removed or updated while the room runs is in the launcher a few
  seconds later: the app watches /Applications, /System/Applications and ~/Applications
  (FSEvents) and lists them again (2026-11-17; before, only at the start).
* **The settings' Bluetooth page** is the Deck's (2026-11-17): the paired devices, connected or
  not and what kind of thing each is; A connects or disconnects, Y twice forgets, the last row
  turns Bluetooth on or off -- IOBluetooth through the app (`RoomBluetooth.swift`,
  `crates/spatiand-mac/src/mac/bluetooth.rs`). *Add a device* brings System Settings' Bluetooth
  pane into the room, as the Deck's opens its desktop's wizard: it finds LE keyboards and mice,
  which IOBluetooth's own search does not, and takes a passkey. Not public macOS interface, and
  so named: forgetting is IOBluetoothDevice's `remove`, switching is
  `IOBluetoothPreferenceSetControllerPowerState` (blueutil's way). No battery levels: IOBluetooth
  has no public way to read them. macOS asks once for Bluetooth permission
  (`NSBluetoothAlwaysUsageDescription`).
* **An application dropped into the room** as a `.spatiapp` is offered on the card and installed
  by pressing it, as on the Deck (`crates/spatiand/src/install.rs`; docs/spatiand-apps.md).
* **The settings' Windows list** has every window open on the Mac, put away, under
  *Applications*; choosing one brings it out. Only windows on show are captured. A window opened
  while the room is going comes out at once. A tab is not a window: a new tab, or another tab
  chosen, is the same window in the room showing something else.
* **macOS asking something comes into the room** (2026-10-18): a privacy permission
  (UserNotificationCenter shows them all), the accessibility one, a password or Touch ID
  (SecurityAgent, LocalAuthentication), whether to open something downloaded
  (CoreServicesUIAgent). These are panels above every window (layer 8 for UserNotificationCenter),
  not windows, so the list took none of them; now each comes out at once as a window called
  *macOS asks*, whether or not it was there when the room began, and goes when it is answered.
  Up to the screen saver's level (1000) since 2026-12-29: macOS 27's sign-in question is there.
  Checked: such a panel (a plain `CFUserNotification`) is listed and captured alone. Not checked:
  a click answering it from the glasses, and typing into SecurityAgent, which keeps its keyboard
  to itself.
* **Which of the Mac's windows are windows** (2026-12-29, `MacWindowRule`): by macOS's own level of
  each, whoever's it is; no program is named. Ordinary windows as before; **a dialog** (the modal
  panel's level, 8), and a tool panel or anything else that floats (levels 1 to 19) that
  Accessibility calls a window, are windows of the room's and come out before the window they belong
  to; lists and other pop-ups at the menus' level hang by the window they lie over, or the nearest,
  and are in its picture; the Dock, the menu bar and its extras, notifications, the wallpaper,
  overlays of a whole screen and tooltips are nothing. See "2026-12-29: dialogs and drop-downs".
* **A Mac window in the room stays where the pointer can use all of it** (2026-12-08; built and installed on
  littleotter at bc4474a0, NOT YET SEEN WORKING: the virtual screen was on show in the room then, and a
  window on it is left alone): a window that is not Spatiand's own lives on a screen of the Mac's (the virtual one, on a
  Mac whose only screen is the glasses); its picture and keys come from anywhere, but a click or a scroll
  is the real pointer's, which cannot go past the screen's edge and under the Dock presses the Dock.
  `MacWindows.keepWithinReach` keeps every window on show (when it has been moved or sized and has stopped --
  said by its capture, which looks at the window twice a second anyway, so no timer of its own -- and at
  each resize from the room) wholly on its screen below the menu bar and clear of the Dock (`NSScreen.visibleFrame`), slid as
  little as will do, and no larger than that part: so a Mac window's largest size in the room is its
  screen's, and a larger virtual screen (Spatiand's settings) is how to have it larger. Not a full-screen
  window, nor one on a screen that is itself in the room. The same for a window shared from this Mac as a
  host (it replaces `bringOntoScreen`, which knew neither the Dock nor a size). **Open:** a window of
  another application that floats above all others (always on top) still takes the clicks meant for what
  lies under it; see the owner's choices.
* **The Mac's print panel comes into the room** (2026-12-07, written, NOT BUILT OR RUN YET): SpatiMesh's
  "Print using system dialog" opens macOS's own print panel -- where a printer's own options are, an
  accounting code among them -- as a panel of SpatiMesh's at layer 8. It was on the Mac's screen and in
  no list (seen there: window owner SpatiMesh, layer 8, 516x837), so in the glasses nothing happened.
  A panel between the ordinary windows and the menus (layer 1 to 19) of a program inside
  `Spatiand.app/Contents/Helpers` is now taken as a question is: out at once, gone when answered
  (`MacWindows.isOwnPanel`). This is a window of the Mac's for an application that is otherwise
  Wayland's, kept because a printer driver's panes exist only in that panel; the alternative is
  Chromium's own print preview, which prints through CUPS with none of them.
* **Screens** are in the same list, above the applications: each display the Mac has but the
  glasses, and a virtual one. A screen is a window whose picture is everything on that display
  and whose pointer is the Mac's real one. The virtual screen is a `CGVirtualDisplay`
  (`mac/Sources/CSpatiand/SPVirtualDisplay.m`, from HoloFrame): macOS takes it for a monitor, so
  windows can be put on it and it is arranged in System Settings. It is made the first time it is
  brought out, at the size chosen in Spatiand's settings (Glasses → Virtual screen), and lasts
  until Spatiand quits.
* What is done inside a Mac window is done to the real window with the real pointer, with its
  application in front -- except a press on something the application has put up itself (a
  browser's list of profiles), which bringing the window forward would close. A drag is the
  hand's own events, passed through. Scrolling and pinching over one are left to macOS itself.
* What hangs beside a window -- a menu dropped from a toolbar, a tooltip past the edge -- is in
  its picture, and the corners that are neither are seen through. Since 2026-12-15 the window
  itself keeps its size and place in the room meanwhile, and what hangs beside it is drawn past
  its edge: see "2026-12-15: a window keeps its size with something beside it" below.
* **A menu button** at the left of a Mac window's bar opens its application's own menus as one of
  the room's lists, read and pressed through Accessibility (`RoomMenus.swift`): the Mac's menu
  bar is on the Mac's screen, out of sight. The room asks through `remote::menu`, which is also
  how a Mac window streamed from a host gets the same button and list on a Deck, a Beam Pro or
  another Mac (below).
* **Sound.** An application with a window in the room is tapped (a Core Audio process tap) and
  heard from where its window is; the speaker on the bar mutes it, and scrolled or slid it is that
  window's own volume, shown as a ring. A screen on show has the sound of everything else.
  When its last window leaves the room -- closed, or put away -- an application is let go of and
  plays on the Mac's speakers again; **but one that was muted or turned down there stays so**
  (2026-12-28, the Deck's rule for a window that closes, docs/remote.md): its tap is kept, so it
  is off the speakers, and in the room as loud as its window was. That lasts for as long as Core
  Audio says it plays; when it stops or quits, or the glasses go, it is let go of, and is started
  again as any application is. (`sp_app_sound_kept`, `MacSound.reconcile`; not yet compiled or
  heard on a Mac.) With a screen on show it is left out of the screen's sound too.
  An application is every process it answers for, not only its children: Safari's pages are
  played by a WebKit service (Safari is a Mac application, not SpatiMesh). A browser is one sound for all its windows, and macOS does not
  say which is playing: it is placed at the window that says so in its title (Chrome's
  speaker mark), or else at the one in front when the sound began, and stays there until it
  has been quiet for twenty seconds. Two windows of one browser playing at once are heard
  from one place.
* Pinching on a title bar moves the window nearer or further; three fingers drag; four fingers
  swipe up for the launcher, down to back out, and tap to recentre. Two fingers, or a wheel,
  move through an open menu.
* A click and a deep (Force) click, with one to five fingers, can each be bound per application
  in the room's *Controller layout* → *Trackpad clicks* -- a keyboard shortcut, a mouse button,
  a room command; unbound they are the clicks they always were. A two-finger deep click, which
  macOS does not make, is read from the pressure with a tap of the pad, behind its own setting
  (off). `docs/input-mapper.md` section 8.
* *Sound devices* in the settings chooses the output and the microphone; *Record a video* is the
  Beam Pro's recorder (`spatiand-android/.../record.rs`, shared) with VideoToolbox's hardware
  H.264 in place of MediaCodec (`mac/record_codec.rs`, `spatiand_video::mac::Encoder`): the same
  Matroska file as the Deck's and the Beam Pro's -- both eyes side by side, "What you heard",
  "Surround 7.1.4" and "Microphone" -- as `~/Movies/Spatiand/spatiand-<time>.mkv`
  (`SPATIAND_RECORDINGS` to put it elsewhere). The frame is copied into one of the encoder's
  `IOSurface`s on the GPU and fenced; the recorder's thread waits on the fence and encodes.
* The room is held still while the head only sways, and a press goes down where the pointer
  rested before pressing moved it, at the *Steadiness* chosen in the settings, as on the Deck and
  the Beam Pro (`spatiand_track::Steady`; `docs/state.md`, *Head tracking*).
* From a Mac, Command is sent to a host as Control.

## 2D mode: Spatiand's own applications as Mac windows

Without glasses the app shows a host's windows itself (`RemoteWindow.swift`, as SpatiWorld's
are). Spatiand's own applications -- SpatiMesh, SpatiReel, SpatiLoupe, SpatiQuill, SpatiShelf --
are clients of the compositor on every platform, so in 2D the app starts the compositor anyway,
the first time one is opened from the menu bar's **Spatiand App** submenu (`Room.openOwn`),
with no glasses' screen and the glasses left alone (`sp_hold_glasses(false)`, `sp_desk(true)`).
The loop's pass with nothing to draw into calls `super::desk_tick`
(`crates/spatiand-mac/src/mac/desk.rs`; Android's is empty), which:

* tells the app each window (`SP_DESK_OPEN`, `_TITLE`, `_SIZE`, `_CLOSE`) and each new picture
  (`SP_DESK_PICTURE`: the global `IOSurface` the application already draws into, by number,
  read from the window's placeholder as `remote_video` reads it);
* asks for the next picture at about 60 Hz (frame callbacks) and says the mode is flat;
* gives each window what the app sends back (`sp_desk_motion`, `_button`, `_scroll`, `_key`,
  `_focus`, `_pinch`, `_resize`, `_close`, `_launch`) through the seat, as the snapshot's
  scripted steps do.

`DeskWindows.swift` makes an ordinary resizable Mac window per window: the `IOSurface` as the
view's layer contents (fitted to the window; held in use until the next one is on screen, which
is how the application knows not to draw into it), one point per pixel of the application's, so
its text is the size it was made to be. Keys are taken by a local event monitor while one of these
windows is key, Command's included (AppKit never sends a view the release of a Command key), so
Command-L, -T, -W are the application's; a held key repeats in the application at the Mac's own
rate. The close button asks the application, which closes. While any is open Spatiand is a
regular application (Dock icon, Command-Tab), an accessory again when none is. Each
application's window remembers its frame.

Plugged in, the glasses take the same session: `Room.start` from 2D mode turns `sp_desk` off
(the Mac windows go), holds the glasses and gives the session the glasses' screen; the
applications are not restarted and their windows are in the room. Unplugged, the session goes
on without them, as the Deck's does (`Room.leaveGlasses`): the Mac has its pointer, keyboard
and windows back, the room lets go of its hosts, and the session's windows wait,
put aside. **No host is connected to by itself then**: one of its windows may have something secret in it, which
is not to open on the desktop because the glasses came off (the owner, 2027-01-01). It is connected to again by
hand, from the menu's Computers. (Nor is one connected to as Spatiand starts: by hand then too, since 2027-01-01.) The menu lists them ("Waiting for the glasses"), the one in use first; one chosen
there is brought to the Mac as in 2D mode. An application opened from the menu meanwhile is the
Mac's at once. Plugged in again, every one of them is in the room.

**Nor does a window that one of those applications opens by itself afterwards** -- a sign-in, a pop-up, a
dialog -- come to the desktop (the owner, 2027-01-01: "Do all these three"; `mac/aside.rs` is the rule, and its
tests run on any machine): it waits with the others, in the same list, until the buddy asks for that application
here. Asked for is: one of its windows chosen in the list; the application opened from the menu, by word to the
assistant, or by an application in use on the desktop (SpatiShelf's file for SpatiQuill); a link for it. From then
on what it opens is shown, as a browser in use here has to be able to open its windows. What of it waited already
goes on waiting, each window until it is chosen; a dialog waits with its window and comes with it. What an
application put aside asks the room to start is asked for by nobody. An application started after the glasses
went is the Mac's as it opens, as ever. Known by its connection to the room, so a program of its own that one put
aside starts by itself (the file chooser) is another application, and shows.

## The Mac as a host

Switched on in Spatiand's settings (Computers), and paired from its menu: **Let a new device
pair** shows a six-digit code at the Mac, typed on the device and proved, never sent
(`spatiand_stream::pairing`; three wrong codes close it). To a Deck or a Beam
Pro it is a host like the Linux one, with these differences, which are a Mac's:

* **Its windows are already open, on a screen of its own.** So at attach each is *offered*
  (`HostMessage::Offered`) and listed put away in the device's list of windows; nothing is
  captured until one is asked for (`ClientMessage::Show`), and one that was hidden, minimised or on
  another space is on offer again when it is back. A window opened afterwards is shown at
  once. Its screens are offered the same way (`OfferedScreen`), and a screen that is closed is on
  offer again.
* **What was shown is shown again** to the next device that attaches, the same one after its link
  dropped or another that takes over, for as long as this Mac is a host and the window is there
  (`MacHost.greet`): as a Linux host hands every open window to whoever comes. Every device let in
  is one of the owner's, so none is told apart.
* **A tab is not another window** (`MacWindows.isTab`, one rule for the room and for a device):
  another tab chosen in Finder, Terminal or TextEdit is the same window on the device, with its
  number, its place and what is held down in it (`MacHost.tabs`). The Mac may show the one before or
  after it has put the other away, so a window that goes from the Mac's screen without closing
  (Command-H, minimised) stays a third of a second longer on the device, and one that opens exactly
  over another of its program's comes that much later.
* **A device is told, once as it attaches, what macOS does not allow Spatiand here**: Screen
  Recording, without which nothing is shown, and Accessibility, without which nothing can be pressed
  or typed (`MacHost.sayNotAllowed`, a `Notice`). Both are asked for in Spatiand's menu at the Mac.
* **A question of macOS's that waits is shown to the device at once**, a permission or whether to
  open a download, also when it was there before the device attached; and one that macOS gives to no
  capture (Touch ID, a password) is told of in the words the Mac's own room has for it
  (`MacHost.asked`). The device shows those for a few seconds, as any `Notice`, where the room has
  them for as long as the question waits: that would take a message of its own.
* **Spatiand's own settings are offered** (`MacHost.settingsWindow`), as a Linux host's settings
  application is: "Spatiand Settings" in this Mac's list opens them, and open, they are a window
  like any other. No other window of Spatiand's is: the pairing code is shown at the Mac only. In
  the picture of a whole screen they are not, with the rest of Spatiand's own, and so are shown
  beside it.
* **The Mac stays awake while a device is attached** -- its screens may go to sleep (the owner, 2026-12-30) -- and is
  not slowed down as a program out of sight (`MacHost.stayAwake`; `pmset -g assertions` shows it).
* **While its screens sleep, or it is locked, what the device was shown stays on the device** with the
  picture it had, and is captured anew when they are awake or it is unlocked (`MacHost.nothingIsCaptured`):
  macOS draws no window by then. A Mac that is used by a device is therefore not left asleep: **its screens
  are awake and black** (`Curtain`; "The Mac's own screens, dark while a device uses it" below).
* **Before Spatiand is ended on a Mac from outside -- an install -- `sh tools/mac-in-use.sh` is asked there**
  what that would cut off: a device that uses the Mac's windows, which the app writes down as one attaches
  and as it leaves (`MacHost.sayUse`, `~/Library/Application Support/Spatiand/host-in-use`), and each of
  Spatiand's own applications that is open. It answers as `tools/host-in-use.py` does for a Linux host: 0
  for nothing, 3 for what it has printed, 1 where it cannot tell. (Tried on Linux with made-up lists of
  processes; on the Mac since the install of 2026-12-30, where the app wrote `device none` at its start and the
  script answered 0 with nothing open. **Not seen with a device attached.** The Mac's own install script calls it
  before it stops Spatiand.)
* **What a device does in a window is done with the Mac's real pointer**, the window brought
  forward first: an event addressed to an application in the background is ignored by anything a
  browser's engine draws.
* A screen is sent at the size it looks, not at the size macOS draws it before scaling it down,
  and with the sound of everything that has no stream of its own.
* **Its video limit is its own setting**, as a Linux host's is (`host.toml`'s `max_kbit`):
  *Video limit* under "This Mac, used from another device", 25 Mbit/s unless chosen, shared
  between the windows shown, changed while a device is attached. A device that asks for less (a
  Mac's own *Video limit* for the computers it uses) is held to less. Until 2026-12-06 it was
  10 Mbit/s with nothing to set, for a Deck or a Beam Pro: only a Mac ever asked. Written
  2026-12-06, **not built or run on the Mac**.
* **The buddy's microphone reaches the Mac as a sound device of the Mac's own**, "Headset
  Microphone (Spatiand)", as a Linux host makes it a source in its sound graph (docs/remote.md,
  "The buddy's microphone") -- see "A Mac host beside a Linux host" below for how, and for the
  one step that takes this Mac's password. Built and installed 2026-12-06; the driver is carried
  and not installed, so the microphone itself has not run.
* The Mac's notifications are sent to the device and shown under its clock, on the same card as
  the device's own; pressing the card there presses the banner here, and the windows of what
  that opens are shown to the device (`ClientMessage::NoticePress`). Read for as long as this Mac
  is a host, whether or not its own room is in the glasses (`Notices.Reader`): until 2026-11-18
  the room's leaving the glasses stopped the one reader, so a Deck the glasses had been moved to
  was told of none. **macOS mutes banners while a display is "shared"** (its log: `muted by
  display state (displayShared)`), which is always, on a Mac with Spatiand's virtual screen or a
  window being captured: they go to Notification Center's list unseen, and what is read here is
  the banner (see `Notices.swift`: macOS has no way for one application to hear of another's
  notifications). The switch is the owner's: System Settings > Notifications > "Allow
  notifications when mirroring or sharing the display". Without it nothing is seen in the Mac's
  room or on a device, only heard where the application plays its own sound. (The other way --
  reading macOS's store of delivered notifications, which needs Full Disk Access and is not a
  format anyone has promised -- is a workaround and is not built.)
* **Every application this Mac can start is offered**, not only what is running (`sendCatalog`:
  the room's own launcher's list, `Room.applications`), and a Mac that is locked says so as a
  state (`HostMessage::Held`) -- see docs/remote.md, "A computer asked for, and one that is
  locked".
* **A window's application menus are offered** (`MenuSaid::Offered`, after `Opened`, for an
  application with a menu bar): its title bar on the device gets the menu button, and the
  device's room shows the menus as its own list, a level at a time (`ClientMessage::Menu` --
  open, choose a row, back; `HostMessage::Menu` -- a level, done). The host reads and presses
  them through Accessibility with a `RoomMenus` of its own, the window brought forward first so
  that what is chosen is done to it.

### A Mac host beside a Linux host -- 2026-12-06

The owner, 2026-12-06, having found a bandwidth setting and the buddy's microphone on
`spatiand-host` and neither on the Mac: "Do what... Spatiand-host have... and exists in the Mac.
So, the two and maybe the other." So everything a Linux host does with what a session says, and
everything its settings let one set, was gone through against `MacHost.swift`. Built and
installed on littleotter the same day; what was run, and what waits for the owner, is at the end
of this section.

What a session says (`ClientMessage`):

| Message | Linux host | Mac host before | Mac host now |
|---|---|---|---|
| `Hello` | its display's rate paces the windows; the session's limit is forgotten | passed over: sixty pictures a second whatever the device showed | the display's rate is the rate, up to the owner's limit (`MacHost.rate`) |
| `Launch`, `Close`, `Configure`, `Focus`, `WantKeyframe`, `Input`, `InputAt`, `Clipboard`, `ConfigSync`, `NoticePress`, pairing | acted on | acted on | the same |
| `Bandwidth` | `max_kbit` lowers the host's own limit; its other three numbers are not read | the same since fee93e32 | the same |
| `Pad` | written into a uinput gamepad made when the host starts | passed over | written into a HID gamepad made when the host starts, **if macOS lets one be made** (below) |
| `ForceQuit` | every process the application started is killed | passed over | the application is force-quit, as macOS's own Force Quit does |
| `Detach` | nothing by itself; the link closing lets go of every key, button and stick | the link closing forgot the keys and left a held mouse button held | what is held is let go of, at the word and at the link's closing (`releaseEverything`) |
| `Show`, `Menu` | not a Linux host's (its windows are its own; menus are in them) | acted on | the same |
| `Visibility` | nothing: no session says it and `pace::Attention`'s middle two are unwritten | nothing | nothing, for the same reason |
| `Viewport` (a datagram) | the head, for an application that draws the room (`pose`) | dropped | dropped: a Mac's windows are its desktop's, and none is a world |
| `Glasses` | whether such an application starts as the world or flat | passed over | passed over, for the same reason |
| the microphone's stream | decoded and played into the host's source | read and thrown away | handed to the app, decoded and played into the Mac's device (below) |

What a host says (`HostMessage`): `Microphone` is said by a Mac now. `Rumble` is not: the Mac's
gamepad is a plain HID one with no motors to be asked for. `Layer`, `CursorDrawn` and a `Stream`
of two eyes belong to an application that draws the room, which a Mac host has none of. `Cursor`
and `Exited` are said by no host. `Offered`, `OfferedScreen`, `Density`, `Held`, `Menu` and `Part` (which part of a
window's picture is the window, 2026-12-15) are a Mac's only; `Notice` is both's.

What a Linux host's settings let one set (`host.toml`, the settings application's *Network*):

| Setting | Linux host | Mac host now |
|---|---|---|
| `max_kbit` | the limit, shared between windows by size, the focused one three times over (`budget`) | *Video limit* (fee93e32), and **shared the same way by the same code**: `spatiand_stream::budget`, asked through `sp_host_shares`. It was the limit over the number of windows, fixed when a window's encoder was made |
| `max_fps` | the most any window is paced at | *Most pictures a second* (`hostMaxFps`, 72 unless chosen): the capture's and the encoder's rate |
| `port` | where it listens, from its next start | *Port* (`hostPort`): from the moment Return is pressed, which cuts off a device that is here |
| `idle_fps`, `idle_after_ms` | **read, printed and used by nothing** (`main.rs` logs them; no other line names them) | not offered: a setting that does nothing is not carried over. On both, a window that is not changing sends nothing, whatever these say |

And for each application (`apps.toml`): program, arguments, folder, environment and icon are what a
Linux host needs to start something; a Mac starts its applications as macOS does, and offers all
of them. *Window or VR* and *flat or 3D* are for an application that draws the room. *Sound
layout* is below. *Controller profile* and *what happens when the headset leaves* are written to
the file and **read by nothing in the Linux host** (its pad is always the eight-axis one, and a
window nobody is attached to is paced at one picture a second whatever its entry says), so there
is nothing of them to match.

**The buddy's microphone.** macOS has no way to add a sound device from inside a program, as
PipeWire has for a Linux host: the one way it gives is a driver in user space, an
AudioServerPlugIn, which coreaudiod loads from `/Library/Audio/Plug-Ins/HAL` and from nowhere a
user can write without the Mac's password. (AudioDriverKit is for hardware and needs Apple's
leave; a process tap, which `MacTap` uses, only takes sound that is played. macOS 27.2's SDK
has nothing newer: the only devices CoreAudio's headers let a program make are still the
aggregate device and the process tap.) So:

* `mac/microphone/SpatiandMicrophone.c` is that driver, written here and small: one device,
  "Headset Microphone (Spatiand)", 48 kHz, one channel, whose input gives what is played into its
  output at the same moment of its clock. Nothing else passes between the app and the driver.
  It says it cannot be the Mac's output, so macOS never plays the Mac's sound into it.
  `mac/make-app.sh` builds it (clang alone) and carries it in the app's Resources, signed.
* **Putting it on the Mac takes the Mac's password, once**: *Add the microphone device* in the
  settings copies it to `/Library/Audio/Plug-Ins/HAL` and has coreaudiod start again (every sound
  on the Mac stops for a second), through macOS's own password panel (`HostMicrophone.install`).
  This is the step that is the owner's to decide; without it everything else is as before, and the
  settings say what is missing. *Take the microphone device off this Mac* undoes it.
* The session's stream is read by the transport (`crates/spatiand-mac-core/src/host.rs`,
  `voice`) as the Linux host reads it, and handed up a packet at a time (`sp_host_on_voice`).
  `HostMicrophone` decodes Opus with the Mac's own decoder (AudioToolbox), as the Linux host does
  with its FFmpeg, and plays it into the device. At most a tenth of a second waits; more is
  dropped, not delayed.
* **The session is asked for the microphone only while an application here records from the
  device** (`HostMessage::Microphone`): Core Audio says which processes are recording from which
  devices (macOS 14.2), looked at once a second; never while the Mac is locked.
* **While a device is using this Mac, the device is the Mac's default input**, and the Mac has its
  own back when the device leaves (and at Spatiand's next start, had it ended badly). This stands
  where a Linux host points the applications it starts at its source and moves the ones that
  choose their own: a Mac's applications are whatever is running, and what most of them follow is
  the default. One set to a microphone of its own choosing has to be pointed at this one.

**The buddy's controller.** `SPVirtualPad` makes a HID gamepad with IOHIDUserDevice, in the Linux
pad's shape and under its name ("Spatiand Gamepad": eight axes, the D-pad as four buttons), made
when the Mac begins to be a host; `HostPad` writes the session's reports into it, and the room's
own reading of controllers passes it over. **macOS refuses to make it** (littleotter, macOS
27.2, 2026-12-06: `IOHIDUserDeviceCreateWithProperties` gives nothing): a program
that is not root needs the entitlement `com.apple.developer.hid.virtual.device`, which Apple
grants to a developer account and which the certificate this Mac's Spatiand is signed with cannot
carry (claiming it without Apple's profile stops the app from starting, so it is not claimed).
Then the settings say so and the session's reports are dropped, as on a Linux host without
`/dev/uinput`. The two ways it could work are the owner's to choose: an Apple Developer account
and that entitlement, or a small helper run as root that makes the device for Spatiand. A game
that knows only Apple's GameController framework may also want the device to be one Apple knows
(a DualShock 4's reports) and not a plain gamepad; programs that read joysticks themselves (SDL,
the viewers) take a plain one.

**Sound layouts.** A Linux host gives each application a sink as wide as its entry says (stereo,
5.1, 7.1, 7.1.4), and an application that mixes for the speakers it is told of fills it. A Mac
application mixes for the Mac's own output device, and what is captured of it is its stereo mix
(ScreenCaptureKit gives two channels). So a Mac host sends stereo only. The proper way is the
Linux one: a sound *output* device of Spatiand's own, as wide as wanted, that an application
plays into. The output there is since 2026-12-30 (below) is stereo and drops what it is given: it
ends the Mac playing what the device hears, and is no wider layout.

**Run on littleotter, 2026-12-06** (macOS 27.2; the app built by `make-app.sh` and its program
and the driver put into the installed app). With a test host beside the real one
(`--serve-host`, port 47650, an identity of its own, started with `open` so that it may capture)
and `probe-session` from deepmagpie, which has `--refresh`, `--pad`, `--force-quit` and
`--hold-key` for this:

* Everything compiled as written but one include (`IOKit/hidsystem/IOHIDUserDevice.h`). The
  driver builds with clang alone for both kinds of Mac, is signed with the Mac's own certificate
  and the app verifies with it in its Resources.
* **The rate**: a session whose `Hello` says 72 Hz is sent "up to 72 pictures a second", one
  that says 30 Hz up to 30 (the host's log); the owner's Deck, attached to the installed app,
  logged 72.
* **Shares**: a Finder window (920x436) and a Notes window (1000x660) together, the first
  went from the whole 25000 kbit/s to 9450, its part by pixels; the second, within a quarter of
  its part, was left. A window alone again gets the whole limit.
* **`Pad`** arrives ("the session is playing here -- buttons 1, sticks (1.0, 0.0)"), and there
  is no controller to give it to: macOS refused, as above (`--selftest-host-pad` says the same).
* **`ForceQuit`** ended a Calculator started hidden for the purpose.
* **A key held when the session left** was let go of ("the session left with 1 key(s) down").
* `--selftest-host-mic` says the device is not on this Mac, as it is not: the driver is carried
  and **not installed**, which is the owner's step.

**Not run, and whose it is:**

1. **The owner's: *Add the microphone device*** in the settings (Computers), with this Mac's
   password. Until then nothing of the microphone has run on a Mac: not coreaudiod loading a
   driver signed with this Mac's own certificate, not the device's own sound path
   (`--selftest-host-mic` checks both once it is there), not Opus through the Mac's decoder (the
   part most likely to need work: the packets are the encoder's, twenty milliseconds each, with
   no container), not the asking and letting go as an application starts and stops recording.
2. **The owner's to say yes or no to: the Mac's default input is changed** to the device while a
   Deck or a Beam Pro is attached, and put back after. Chosen here without asking, as the nearest
   thing to what a Linux host does; nothing of it happens before the device is installed.
3. **The owner's to choose: the controller.** An Apple Developer account with the entitlement, a
   helper run as root, or no controller on a Mac host.
4. The mouse button held when a session leaves (it would have pressed on the Mac's screen while
   it was in use), a new *Port*, and *Most pictures a second* changed in the settings while a
   device is attached: written, not exercised.

### What a device holds down, points at and closes -- 2026-12-30

Found by reading the Mac's host beside a Linux one. Written without a Mac: **nothing of it has been
seen on one**, but for the click's count and the shape of the messages, which are tested in
`spatiand-mac-core`, and `SessionHands`, whose cases are in `--selftest-local`.

* What is let go of is let go of though its window has closed, and what is down in a window that goes,
  or as the Mac is locked, is let go of with it (`SessionHands`, `MacHost.letGo`). Nor is a key down any
  more once the device moves its keyboard, but those it says again (2027-01-01).
* **Every event made up for a device says which modifiers are held**, also that none is (2027-01-01). A
  click with nothing held said nothing, and macOS put in what it counts as held for Spatiand's own source
  of events. The owner's clicks from a Deck were Shift-clicks in a Mac's window for a quarter of an hour,
  with no break in the link, whatever he pressed on the Mac's keyboard and though he started the program
  again; then it was over by itself. That a capital or a "?" typed on the device begins it, and the next
  plain key ends it, fits all of that and what the room's keys met on 2026-12-05. It was **not seen
  happening on the Mac**: `--selftest-local --with-a-capital`, by hand, types a capital to itself alone and
  says what macOS counts as held after it. (An install's `--selftest-local` types nothing.)
* A listing of windows that fails is not a listing of nothing, and one that comes back short is held
  against the window server's own (`MacWindows.listing`).
* A capture macOS ends is begun anew while its window is open; one stopped at the Mac, or that ends
  again within ten seconds, puts the window back into the device's list (`MacHost.captureEnded`).
* No program is waited for on the main thread: what its windows are, its close button and a window
  kept within reach are asked on other threads (`MacHost.ask`, `close`).
* A held key repeats (`MacHost.repeating`). Caps Lock is the session's keyboard's own: this Mac's light
  does not change. A pointer that leaves a window is said to its program as a movement to just outside
  it. A double click is counted by the device's clock (`sp_host_clicks`).
* **Not there**: relative movement for a program that holds the pointer still (a game's mouse-look).
  What macOS fills in of it for a movement that is posted is not known.

### Spatiand as the Mac's browser, and a link an application here asks for -- 2026-12-30

Compiled on the Mac and installed there on 2026-12-30; its cases in `--selftest-local` pass there. **A link
pressed on a Mac has not been watched going through it.**
The owner, 2026-12-30: "This can be rather tricky, but I like the idea. ... If it can work seamlessly in
desktop mode too. Then do the default browser."

Spatiand.app says of itself that it opens http and https (`make-app.sh`), and is this Mac's browser only
once the owner makes it so: by a button in Settings, Computers, "Links pressed on this Mac", which macOS
asks him to confirm, or in macOS's own settings. Nothing else in Spatiand asks for it. The button keeps
the browser there was (`browserBefore`, by its bundle's identifier), and another gives links back to it.
macOS then hands every link to Spatiand, starting it for one; `MacLinks.swift` takes them (`handed`; one
that comes before the host and the room are up waits), finds who asked (the event's sender and its parents:
a Terminal's `open` is the Terminal's), and has one function for where each goes (`places`, with cases in
`--selftest-local`):

| asked by | opened |
|---|---|
| Spatiand, its room or a program of its, SpatiMesh too | in SpatiMesh on this Mac |
| an application in use on the device, and it goes (`sp_host_open_link`) | on the device |
| an application in use on the device, and it stays | with this Mac's own browser, whose windows the device is shown |
| any other, or with no device | in SpatiMesh on this Mac |
| the device, which had it ("Open link on computer") | with this Mac's own browser, whose windows the device is shown |
| a session that ended and never said it had it | in SpatiMesh on this Mac |

* In use on the device is: a window of its shown there, by itself or on a screen that is shown, or started
  from there.
* The Mac's own browser is the one kept, else Safari; **always by name**, never "the default", which would
  hand the link to Spatiand again. Where the first place does not take a link the other does; where neither
  does, that is said, without the link: at the device, on the room's card or in an alert.
* SpatiMesh is given a link by `sp_open_link` (`own::open_link`), with the glasses or in 2D mode, for which
  the session is started. It takes no address longer than 2048 bytes, nor one with a quotation mark, an
  apostrophe or a backslash in it: those open with the Mac's own browser.
* **SpatiMesh's window last used is brought forward for it** (`desk.rs`, `link`): on the desktop, or before
  the buddy in the room. **While any window of SpatiMesh's is put aside, the link opens in a new one**
  (`own::open_link_in_new_window`, Chromium's `--new-window`), and none that waits comes out for it, with all
  its tabs (the owner, 2027-01-01). Brought forward by which was used last, because the Mac's SpatiMesh does not
  read the token it is started with (`Spatiand::launch_token`); the proper way is that patch in its next build.
* A link that comes as Spatiand ends, or to a second Spatiand that finds the first still running, opens with
  the Mac's own browser. A locked Mac changes nothing, as on a Linux host.
* **Another Spatiand.app on the Mac (a stage, one kept aside) can be what macOS starts for a link** when none
  runs: they have one identifier. None is to be left lying about.

The host's half, by the code every host shares: what a Linux host does with a link is in `docs/remote.md`
("A link opened on a host"), whether it goes is `spatiand_stream::links`, and the Mac's own part is
`crates/spatiand-mac-core/src/links.rs`:

* The app asks for each link (`sp_host_open_link`) and says what it knows of who asked: whether a window
  of that application is shown on the device, whether the device started it, whether it is Spatiand's own.
  Only one in use on the device has its links sent, as a Linux host sends those of the applications it
  started; never one that Spatiand on this Mac asked for, which would come back to it.
* `{"link": ...}` is one that went and is to be opened on the Mac after all: "Open link on computer", one
  the device could not open, or one that a session which has ended never said it had.
* A sign-in's way back is carried to this Mac's loopback, for the connection it was offered to alone: each
  that is let in as the session has a number of its own.
* The log has a link's scheme and host, and nothing of one that had nothing to do with a device: the app
  hears of every link pressed at the Mac. The app itself writes one's scheme and host only where it opened
  nowhere.
* `probe-session --opens-links had|here|nothing` is a device for it, from another machine.

### A Mac that is silent while a device hears it -- 2026-12-30

Compiled on the Mac and installed there, in the app, since 2026-12-31; its cases in `--selftest-local` pass
there. **The output itself has not been tried on a Mac** (the driver's C was compiled by gcc against stand-in
headers, and its properties asked for one by one). The owner, 2026-12-30: "let's just play on the mac, but
have virtual device for sound, like the mic, so user still can change manually".

A Mac goes on playing what a device hears of it. "Headset Speakers (Spatiand)" is a sound output that
plays nowhere, for one that is not to:

* **The driver** is the microphone's source built with `SPATIAND_SPEAKERS` (`mac/speakers/build.sh`): 48 kHz,
  two channels, no input, and it can be the Mac's default output. What is played into it is dropped. It has
  a bundle, identifiers (`com.peprasetya.spatiand.speakers`) and an install of its own, so the microphone's
  driver is not touched by it, but for coreaudiod starting again as either is put on or taken off.
* **It is put on the Mac by its owner alone**, with the Mac's password: Settings, Computers, "This Mac's
  sound, while a device uses it", *Add the silent output*. From then it can be chosen in macOS's Sound
  settings as any output can.
* **The choice there is kept** (`hostSoundOnDeviceOnly`): *On this Mac too*, as it is unless chosen, or *On
  the device only*. Then `HostSpeakers` makes it the Mac's default output as a device begins using the Mac,
  and puts the one before it back as the device leaves, the Mac is locked, the host stops or the choice is
  changed; one that has gone meanwhile is replaced by the Mac's own speakers. It is set once each time the
  device comes: an output chosen by hand meanwhile stays, then and after (`next`, with cases in
  `--selftest-local`). What there was is kept on disk (`outputBefore`): a Spatiand that died puts it back
  as it next starts, whether or not the Mac is a host then. A test host never changes the output.
* **What is lost with *On the device only***: an application with no window on the device, with no screen
  shown there, is heard nowhere, nor are the Mac's own alerts, nor what Spatiand itself plays on this Mac
  (its room in the glasses, a computer used from here) unless an output is chosen for it in Settings, Sound.
  A link that drops without a word leaves the Mac silent until it is given up, some fifteen seconds. An
  application set to an output of its own is heard there still. The Mac's volume keys turn nothing.
* **That the device still hears it is by reading only.** `MacAudio` is ScreenCaptureKit's capture of an
  application (`capturesAudio`), which names no output; nothing of Apple's was found that says what a silent one does to it. Since
  macOS 14.2 developers report its level to depend on the output's number of channels (half of it at
  four), which is one reason for this one to have two.

### The Mac's own screens, dark while a device uses it -- 2026-12-31

Compiled, installed and run on the owner's Mac (2026-12-31 and 2027-01-01: what was run is at this section's
end). The owner: "If the Mac only as a host, if a device connect
to the Mac and wake it up, the display should not be wake up. Set the display in sleep."

**A display that sleeps and a device that sees the Mac's windows exclude each other.** Measured that morning
on littleotter with `--selftest-host com.apple.calculator`, pictures of one window arriving in 8 s: 399 with
the display awake; 106 with the display put to sleep 6 s in (`pmset displaysleepnow`), all of them from
before that. macOS draws no window while the display sleeps. So what is built is what Apple's own remote
desktop does, a curtain:

* **When**: a device comes while the screens are asleep, or they go to sleep while one is here, and the Mac is
  not locked. Then every screen of the Mac's own is covered in black, the display is woken and kept from
  sleeping by itself, and what the device is shown is captured anew. With the screens awake as a device comes
  nothing changes: nobody's screen goes black in front of them. (`CurtainRule.next`, asked by
  `MacHost.followCurtain`; its cases are in `--selftest-local`.)
* **It ends** when the device leaves, the host stops, the Mac is locked or the setting is turned off, and the
  display is put to sleep again (`/usr/bin/pmset displaysleepnow`, run as a program: macOS has no public call
  for it); not where the Mac's own room is in the glasses then, which would go dark too.
* **And when a hand is at the Mac**: a press, a key, a scroll or a movement of its own mouse or keyboard. The
  screens are then as for anybody who sits down at a Mac, and the curtain does not come back before they have
  slept again. A hand is any event that Spatiand did not send, by the mark it puts on its own and by the
  process macOS writes into each (`CurtainRule.isHand`); what another program sends, Screen Sharing's among
  them, counts as one. It is heard by a tap that is there while the curtain is up and at no other time, by
  the Accessibility permission that is in hand. **Without that permission there is no curtain**; a Spatiand
  that ends takes its windows with it; and one that has not answered ten seconds after a hand ends itself.
* **What is covered**: a screen that is built in, or whose maker and product one of the Mac's framebuffers has
  read from a monitor plugged in (`CurtainRule.isOwn`). Not Spatiand's virtual screen, not glasses, not the
  stand-in macOS has with no monitor ("unkn", "virt"), and nothing that is only not known: another
  program's virtual screen, one over the network (AirPlay, Sidecar), a monitor behind a USB adapter that
  draws by itself, any external monitor of an Intel Mac. The display is woken and kept awake on a Mac with
  nothing to cover too, a Mac mini without a monitor: its device sees nothing otherwise.
* **The device does not see it**: a window is captured by itself; a whole screen is captured without
  Spatiand's own windows, as before, and begun again once the curtain is there; no list of windows has it.
* **The setting**: Settings, Computers, "Keep this Mac's screen dark while a device uses it"
  (`hostDarkScreens`), on unless turned off. Off, the screens stay asleep until the device presses, types or
  scrolls, or asks for a window, and are then woken as they are, uncovered (as from 2026-12-30).
* **What it cannot do**: the light of the monitor is on behind the black, for as long as the device is here;
  the Mac's pointer shows on it; a press by hand goes to what is under the black, the first one too; and
  while something asks for a password with secure input a key is not heard, though the mouse is. Between
  the waking and the first cover, where macOS places the screens anew, the desktop might be seen for a moment.

**Nobody has seen it on a monitor**: the owner's Mac has none. What there is to run, in order:

1. `Spatiand --selftest-local`, the rule's cases; then `--selftest-curtain`, which lists the screens and says
   which are the Mac's own, covers those for two seconds and finds the covers in the window server's list
   (level, place, process) and then finds none. It wakes nothing. On a Mac with no screen of its own it has
   nothing to cover: `--selftest-curtain --every` covers all but the glasses, and, with Screen Recording
   allowed, takes a picture of a covered screen, which is not to be black.
2. `--selftest-host` with the display put to sleep on the way, against the 106 pictures above; and with
   `SPATIAND_TEST_TYPE`, whose presses are not to be taken for a hand.
3. With a device: attached while the display sleeps; the display put to sleep while it is attached; the
   device leaving, after which `pmset -g log` is to say that the display is off.
4. By whoever has a monitor on a Mac: the black on it, the mouse moved, a key alone, a full-screen
   application, a second Space, and the monitor plugged in and out meanwhile.

**Run on the owner's Mac, 2026-12-31** (no monitor; the glasses plugged in, nobody at it), with the app installed that
day:

* 1: `--selftest-local` passes with the rule's cases. `--selftest-curtain` lists Spatiand's own screen and the
  glasses and covers neither. `--selftest-curtain --every` covers Spatiand's own screen and not the glasses; the
  cover is in the window server's list at the shield's level, over all of the screen, in nothing the host reads,
  and gone after. The picture of a covered screen was not taken (run over ssh the test is not allowed to record
  the screen). **It is to be run with the screens settled**: started a second after the room had been stopped it
  found macOS's stand-in screen, which gave way to the glasses while the cover was up; the cover was laid anew,
  off the glasses, as it is meant to, and the test's two counts of covers failed for it.
* 2: `--selftest-host` with the display put to sleep six seconds in: **348 pictures** in the eight seconds
  (106 before the curtain, 399 with the display awake throughout); the host said that the screens were asleep
  and woken under the curtain, and took the window anew; `pmset -g log` has the display off and on in the same
  second. With `SPATIAND_TEST_TYPE`: **run on 2027-01-01**, on the owner's word for that day, once
  (it sends a press and two keys through macOS, which is not done on that Mac without his word), into a
  Calculator that the test started, the display put to sleep a second and a half in: the host said that the
  screens were asleep and woken under the curtain, the press arrived (the key under it showed in the picture of
  the window) and **no hand was said**; the two keys were sent the same way and no hand was said of them either,
  though their arrival is not seen, as Calculator shows nothing for letters. **It is to be started as the app is
  started**, with the room stopped: `open -n -W Spatiand.app --env SPATIAND_TEST_TYPE=Calculator --stdout <file>
  --stderr <file> --args --selftest-host com.apple.calculator`. Started straight from a shell over ssh, as the
  first try that day was, it can see a hand (Accessibility) but may not record the screen ("the session is told
  what is not allowed here: Screen Recording"): no window comes to it and nothing is pressed. And what it starts
  brings the owner's last state back -- TextEdit his unsaved documents, Calculator its last number -- so it is
  looked at first which of them may be started at all.
* 3 and 4: not run.

## 2026-11-18: what the Mac does now, and what has not run

Written in `crates/spatiand-mac` and `mac/Sources`, built on littleotter (its last install was at
17:08 on 2026-11-18; the Mac was then switched off, so **the commits after it are not in the
installed app**). None was run against the thing it concerns (a locked screen, a muted banner, a
Bluetooth device, a re-attaching session); each is as far as a build and, where there is one, a
test.

* **A locked Mac is used from nowhere** (25e2e6b). As a host it takes no key, pointer, menu,
  launch, close, resize, bringing forward or notification press from a session, answering
  `Held(Locked)`; locking pauses every shared window, so no picture and no sound of its windows is
  sent, and unlocking asks each for a key picture. Before, only new windows were held back.
  **Still open:** the clipboard sync goes on while it is locked.
* **Notifications.** "Show this Mac's notifications" off means no banner is read, none is shown
  under the clock and none is said to a session this Mac hosts, and takes effect at once
  (6f44f67). A press on a card whose banner has gone brings nothing in: it acts only if the banner's
  press succeeded and another application is in front 0.8 s later (8bb4a23). The one-time
  reminder about macOS's "Allow notifications when mirroring or sharing the display" switch
  (06618f1, 6d2d34d: reads only the log since its last look, backs off, Return is Not Now) is a
  card in the room while the glasses are in use and an alert on the Mac's screen otherwise, never
  once declined (c2b7e49; the Settings window has "Remind me about this"). **Not seen:** no banner
  was muted in a test room, so neither the card nor its press has run.
* **Recording** does not open the microphone before it is allowed in Spatiand's menu: its
  Microphone track is silence until then (9f87afe; not built on the Mac when written).
* **Ten-bit films stay on the GPU**: a P010 picture from VideoToolbox is `Pixels::VideoToolbox10`,
  its planes taken from the IOSurface as sixteen-bit textures (707b952); `SPATIAND_MEDIA_COPY`
  brings them down to compare. Hardware decoding in SpatiMesh on Chromium 157 was checked
  (docs/spatimesh-mac-port.md).
* **Off the main thread.** The Bluetooth page's disconnect no longer holds the room's pointer and
  keys, a connect given up on after 15 s is called off and each action is numbered, so a late
  answer is not taken for the next one's (87dbdd6; **unverified:** that `closeConnection` calls
  off a page still under way, which IOBluetooth does not say). The launcher is listed again on a
  queue of its own, an icon is made again when its application is newer, `~/Applications` made
  after the start is watched (efe20dc). A session that attaches while the catalogue is being listed
  is sent it when the listing ends (4d98dbb).
* **A host's menu list** closes when the window it was opened from closes, and a second press
  before the next level has come is passed over (2c61215, 85c844f; levels are numbered, an older
  peer still works).
* **The room never lists its own machine** among the computers (1793c8d): on the Mac the room and
  the host are one identity, and the paired list had come to name the Mac itself, dialled it every
  second and been refused. A host paired again under another name or address replaces its entry.
* **SpatiKey's lasting touch** is let go when the Mac locks, sleeps or changes user (9f782e1).
* The start-up race with ANGLE's allocator shim was worked round by loading it early; cured on
  2026-12-29 by an ANGLE built without the shim (point 4 above). `sp_pointer_speed` and `sp_key_evdev`,
  which the app no longer called, are gone from the library (9bca750).

## 2026-12-09: the Mac hunt's fixes -- compiled on littleotter, NOT YET TRIED on the machine

Found by a read-only hunt of the Mac side, fixed on deepmagpie and compiled on littleotter
with the Mac crate, the Swift app and every own application; nothing was installed and nothing was
run with glasses. Each is to be tried by hand.

* **Text typed as Unicode reaches a Mac window** (cc553a20): an emoji from the room's keyboard, the
  assistant's or dictation's text, SpatiKey's typing and a host's `Text` are posted with Spatiand's
  mark. Unmarked, the room's own tap took each as the A key it is posted on, and the window got an "a".
* **The room's buttons are let go of with the hold** (cc553a20): giving the mouse back or taking it
  ends a three-finger drag, macOS's own drag press, a two-finger scroll and its glide, on the
  pointer's thread; when macOS turns the tap back on, a button the hardware has up is let go in the
  room as keys already were. Before, after a three-finger drag cut by Control-Option-G every
  movement could be a drag until the next full click.
* **The stuck-key look has no timer** (cc553a20): the keys the room has down and the keyboard has
  not are let go when the room takes the keys, when the tap is back, and on any event the tap hears
  while a key is down (at most once a second). Missed: a release under secure input followed by
  dictation alone, with no pointer movement or key.
* **A trackpad that connects after the room took the mouse** gives its own frames from its first
  one (cc553a20); before, its fingers came through macOS's gestures for the whole hold.
* **A replug leaves no dead event tap** (cc553a20).
* **A capture put away while still starting is stopped** (4974b8a8): a window shown and put away at
  once, tabs changed quickly, a session leaving just after a window was shared left a capture and a
  look twice a second running for good.
* **A button down in a window whose picture goes is let go of** where the real cursor is
  (f962301c), and keeping a window within reach while a button is down waits for its release (it
  was a retry every second, one more each time the window settled).
* **Pads and the 2D viewer** (f8a979c7): pads are read at 120 Hz only while one is connected
  (GameController's connect and disconnect start and stop it); a window from a host is asked for a
  picture every second only until every window has one, and the settings changed here are told on
  the link's own messages and pictures (at most every 3 s) -- one changed while the host sends
  nothing is told with the next thing it sends.

Found while compiling and testing on littleotter the same day, and fixed:

* **An application's socket to the room never waits** (76b3e34e): wayland-rs sends with
  `MSG_DONTWAIT`, which macOS does not honour on a Unix socket, so an application whose room fell
  behind reading it stood still in `send` (the SDK's test of it hung); the SDK now makes the socket
  non-blocking itself, as it in effect is on Linux and Android.
* **SpatiQuill names a tab `~` in a home reached through a link** (c4372cc8; a home under `/var`,
  which the kernel names `/private/var`). Its pasted-Control-C test uses zsh on the Mac: the Mac's
  `/bin/bash` 3.2 brackets no paste, so a Control-C pasted into it interrupts and the next line is
  typed, as in Terminal.
* **SpatiQuill's Command-Backspace in zsh** sends Control-U, which zsh's line editor takes as the
  whole line (`kill-whole-line`), not the part before the cursor as bash does; zsh binds nothing to
  only that part by default (probe with `zsh -f` on littleotter). Left so; the owner's choice.
* **A SpatiQuill tab on a Mac cannot say its shell's exit status**: the shell is under `login`, as
  Terminal's is, and `login` ends with 0 whatever the shell's status was.
* Tests only: the typed-text tests name the app's keyboard layouts on a Mac (7f6cb950), tests that
  link FFmpeg find it at this Cargo's test depth, SpatiPal's watch test lets FSEvents' replay of
  what was made just before the watch pass (bb559851), and spatiand-app's, SpatiQuill's and
  SpatiLoupe's tests no longer ask of a Mac what it has not got: a 103-byte socket path, a
  non-UTF-8 name on APFS, `/var` named as the kernel names it (772cf0f6).
  `crates/spatiand-mac`'s `cargo test --lib` fails four tests there by nature, not three: the
  /proc walk `audio::tests::a_real_process_twelve_levels_down_finds_the_launch_and_its_environment`
  (2026-11-17) joins the three already known (the click-timing one passes now and then). Once in six
  runs that day the test program ended on SIGTRAP mid-run, with no crash report; four runs after
  it did not repeat it.

The other periodic work the hunt listed (window rescans, the captures' look, the glasses' checks,
the host's tick, sound, notices, clipboard, dictation) was made event-driven on 12-11 (next section).

## 2026-12-11: told, not looked at -- the Mac's timers made events

The owner, 12-11: "Please make the timers to do more efficient ... Can they be streamed to be less
timer?" (and 12-08: "could it just check event based?"). macOS is listened to in one place,
`mac/Sources/Spatiand/MacEvents.swift`, and each part that cared subscribes:

* `WindowEvents`: an AXObserver for every running application that can put up a window (plus the
  system's askers and Notification Center), on a thread of its own, made and dropped as
  applications start and quit; window created, destroyed, moved, resized, retitled, focused,
  minimised and restored, menu opened and closed; the workspace's activate, hide, unhide, launch,
  quit and space change. Bursts are told once: "these applications' windows changed" at most every
  0.15 s, "these windows moved" at most every 0.1 s.
* `DisplayEvents`: the one `CGDisplayRegisterReconfigurationCallback` (MacScreens' is folded in)
  and AppKit's screen-parameters notification.
* `AudioEvents`: CoreAudio listeners on the process list, each process's running output and input
  and devices, the device list and each device's running-somewhere.
* `FolderWatch` (FSEvents) and `PasteboardEvents` (a "may have copied" poke).

| What | Was | Now driven by |
|---|---|---|
| RoomWindows `rescan` | every 2 s | WindowEvents, DisplayEvents; clicks, Command keys, menu choices (`rescanSoon`) |
| MacCapture, a window | 0.5 s per window shown | its window's moved/resized, its application's window and menu events |
| MacCapture, a screen | 0.5 s per screen shown | DisplayEvents |
| GlassesScreen `check` | 0.2 s for the window's life | DisplayEvents |
| GlassesScreen `keepInStep` | 0.25 s for the window's life | `GlassesLayer`: ANGLE adding its Metal layer, KVO on `displaySyncEnabled` |
| GlassesScreen `wait` | 0.5 s, then 2 s, with no display | DisplayEvents, WindowEvents (macOS's question is a window), screens waking |
| MacHost `tick` | 1 s while hosting | roster and settings: FolderWatch on the apps folder, join, pair, attach, `Hosts` changing; catalogue: launch/quit and FolderWatch on the application folders; windows: WindowEvents, DisplayEvents; microphone: AudioEvents, attach, lock; budget: whenever the windows shared change |
| Room sound (`MacSound.reconcile`) | 1 s | AudioEvents, `RoomWindows.onShowChanged` |
| Notices | 0.5 s | Notification Center's window, created, layout, value and destroyed events; the setting |
| Clipboard (three of them) | 0.4 s each | an application brought forward, Spatiand made active, `PasteboardEvents.poke`, `flush` |
| MacDictation | 0.1 s from launch | `sp_dictation_on_said` (Rust wakes the app), the switch, the room's glasses mode, activation |

**What is still by the clock, and why** (each runs only while the thing it waits for is so):

* A capture of a window whose application does not say when its windows move: the old half-second
  look, said once in the log ("does not say when its windows move"). None seen on littleotter on
  12-11; WindowManager, Dock and Universal Control refuse to be listened to at all (they have no
  ordinary windows).
* While something hangs beside a captured window (a menu, a tooltip -- a tooltip says nothing when
  it goes): one half-second look at a time until it has gone. Half a second after the last move,
  the settle (`onSettled`).
* RoomWindows: a window missing from one listing, or one whose kind is not yet known, is looked at
  again 2 s later, until that is settled.
* The glasses: the two-eye mode asked for is asked again 1.1 s later while not taken; parting a
  mirror at most every 2 s; with no display, one deadline at a time for the next step due
  (`ReplugRule`, 2027-01-01, below), the last of them the "no display" warning, once, 30 s on.
* Sound: ten seconds into an application playing with nothing heard through its tap (then while
  it plays, every ten seconds or so), and the minute a tap rests. (Not for one that is muted or
  turned down in the room: a quiet moment is no reason to give it the speakers.) A tap that could not be
  made again, as the output changed: tried after 1 s, then after twice as long each time, a minute at most,
  until it is made or its application has no sound open.
* Notices: a banner's glance, once, 8 s after it, and then that of the next of two or three that came together.
* Dictation: what is in front is told again half a second after each phrase is typed.
* (A run of Spatiand with an option, every `--selftest-...` among them, has a pasteboard of its own and never
  the Mac's: `ClipboardSync.usual`, 2027-01-01.)
* A copy made while nothing else happens is offered at the next activation, click, Command key or
  focus change, not at once: macOS has no notification for the pasteboard.
* Genuinely time-based, as before: the scroll glide (60 Hz while gliding), pad momentum (16 ms
  while moving), `catchUp` (0.1 s while the hand moves), a key held on a device that uses this
  Mac (`MacHost.repeating`, at the Mac's own key repeat, while it is held), `SettledResize`, the remote window's
  resize debounce, pairing's 120 s, the notification reminder, `yieldToGlasses` (at most 40 tries),
  the 2D viewer's reconnect, and the waits for an application to become active.

Measured on littleotter, the room in the glasses in two eyes and the owner using it both times,
60 s with `top -stats idlew`: 329,459 idle wakeups and 11.6 % CPU before, 57,830 and 12.1 % after
(the CPU is the room drawing at 60 fps either way). Seen working: Calculator and TextEdit opened
over ssh came into the room within a second and left it within a second of quitting, their
captures following their size; the room's windows after the restart were those before (Claude,
the virtual screen); glasses, two eyes, 60 fps, "the mouse and keyboard are the room's".
**Not seen**: a banner arriving by its event (no banner showed at 1 AM; one going was heard, as
`AXUIElementDestroyed` from Notification Center), a display plugged or unplugged, a mode change
other than the start's, the host side with a session, dictation, the clipboard's pick-up (the room
does not log it). At the restart the two-eye window was asked for twice in a row and the second
refused itself ("told to stop while their display was waited for"): harmless, as that guard is
for.

## Tests that need no glasses

All are modes of the app itself; what they print is in `~/Library/Logs/Spatiand/spatiand.log`
when run from the bundle. **The ones marked ✋ move the Mac's real pointer.**

| | |
|---|---|
| `--selftest-pointer` ✋ | points at and clicks a window of its own, sweeps, drags, resizes it; `--popup` clicks in a bubble hung beside it; `--menu` presses the middle item of a real menu hung past its edge |
| `--selftest-beside [--host] [--quiet] [--hold s]` | a window of its own that hangs bubbles past each edge, a card as a tooltip is and (not with `--quiet`, a menu takes the keys) a real menu beside itself, a picture of the room at each (`SPATIAND_SCREENSHOTS`, or the test's folder in `$TMPDIR/spatiand-beside`); `--host` the long way, through this Mac's host on a port and an identity of the test's own |
| `--selftest-list <bundle id or pid>` | what each window of one program is to the room -- a window, a part of which, or not shown and why -- by number, level and size; never a title or a picture, and nothing is done to the program. Started by `open`, as `tools/mac-window-test/run.sh` does: a program started from ssh is not let see the screen |
| `--selftest-window-mode com.example.… [--for s]` | the room's own handling of a made-up program's windows with no room: what comes out and before what, what is in each picture, what goes. `tools/mac-window-test/run.sh` has the program |
| `--selftest-window-rule` | the rule's cases (`MacWindowRule.cases`): nothing is looked at |
| `--selftest-child [--goes] [--tab]` | a window with something beside it, which then goes; or with a second tab chosen |
| `--selftest-terminal-tabs <title>` | switches the tabs of a real Terminal window |
| `--selftest-menu <App>` | opens an application's menus as a list, and one level of them |
| `--selftest-record` | the room in a window, recorded for five seconds by the room's recorder (`sp_record`, as the settings' Record row); `SPATIAND_RECORDINGS=<dir>` to keep it out of `~/Movies` |
| `--selftest-desk <App> [folder]` | 2D mode: one of Spatiand's own applications as a Mac window (SpatiQuill unless named; the Mac has no SpatiMesh until its Chromium port), in a process of its own (the running Spatiand is not touched). SpatiMesh (the Rust window, removed 2026-11-10): an address typed (Command-L), resized, scrolled, then a click and a search typed as AppKit events; the others: opened, resized; then each closed by its close button. The window as the window server shows it is saved after each step |
| `--selftest-app-sound <App>` | takes a playing application's sound for the room; with `SPATIAND_TEST_TURN=1` turns the head it is placed for and says how loud each ear is |
| `--selftest-screen [--virtual]` | brings a screen into the room |
| `--selftest-windows [--and-choose]` | the list of windows |
| `--selftest-hover <App> <title>` | moves over a window as the room does |
| `--picture-settings <file>` | the settings window, to a PNG (`SPATIAND_SETTINGS_PAGE=0…4`) |
| `--serve-host <s>` | this Mac as a host only, pairing open (it prints `pairing code ......` for `probe-pair`); `crates/spatiand-stream/examples/probe-session` connects to it (`--show-screens`) |

## Checked on real glasses, and not

On an Intel MacBook Pro with XREAL Air glasses, in use: the room at 60 Hz in two eyes, the
pointer, clicks, drags and resizes in Mac windows, tabs, the menu button, a browser's pop-ups,
sound from an application's window, and a host's windows.

Only with stand-in glasses in a window, or only against a test client: a screen in the room and
its pointer; a device using this Mac's screens; the virtual screen at sizes other than
1920 × 1080; a HiDPI screen sent at the size it looks. That was the Intel MacBook Pro this was first built on. Since 2026-11-09 the room also runs on an
Apple Silicon Mac mini (M-series, macOS 27), which has been the owner's daily machine in the glasses
since; what was measured there is in the dated sections below and in docs/state.md.

**The glasses run at 60 Hz on a Mac**, not the Deck's 72: macOS does not offer the two-eye
mode at 72.

## Not done

* Game controllers in windows on this Mac without glasses (they went through the removed
  `pads.rs`); in the room they work through the Deck's mapper.
* Five-finger gestures; four-finger sideways.
* The microphone to a host goes uncompressed from the Mac and the Beam Pro (`spatiand-video`'s `voice`, its
  Opus encoder, is a stub on both, and `remote/microphone.rs` then sends the samples as they are).
* The settings' *Sound devices* page is the Mac's only.

## 2026-12-11: the window menu and the room's picture, built and installed on littleotter

Built on littleotter the same evening (21:40-21:49 WIB) from master at 4d09ea3e, which is the Deck's
ab78ef84 (the window menu) and 517aa14b (the room's picture without its menu or pointer, and the
shutter) plus the two rigs made to run on a Mac. **The Mac's own part compiled as written**: no
change was needed to `mac/record_codec.rs`'s `copy_from`, `mac/mod.rs`'s `picture_requested`,
`mac/ffi.rs`'s `sp_screenshot`, or `window_menu.rs`'s `crate::mac::record::publish`.

**Tests on littleotter** (`crates/spatiand-mac`, nice 10): `shot::` 7 of 7, `pointer::` 66 of 66,
`window_menu::` 1 of 1; the whole of `cargo test` 605 passed and the four known to fail on a Mac
by nature (the three /proc walks and the click's timing; "Tests only" above).

**The snapshot room** (`target/debug/spatiand-mac`, a scratch HOME, its own runtime folder,
`SPATIAND_HMD=null SPATIAND_INPUT=off`). The two rigs needed what macOS's Python lacks: a client's
pixels now go through an unlinked temporary file where there is no `os.memfd_create`, and what
the room left behind is found by its HOME in `ps -E` where there is no /proc (4d09ea3e).

- `RFX_CASES=settings_shot RFX_ROOM=target/debug/spatiand-mac python3 tools/room-fix-e2e.py`:
  7 of 7. The row chosen with the pad while the pointer was aimed, and the layout's command with
  the settings open, each gave a 1920x1080 picture with 0 pixels differing from the view taken
  before anything was opened (the card's view differs in 842 510, the pointer's in 2 029, as on
  Linux); the shutter was handed to the room's output twice (6000 samples each). The snapshot
  room opens no sound device (`SPATIAND_SNAPSHOT_SOUND` unset), so it was not listened to.
- `WM_ROOM=target/debug/spatiand-mac python3 tools/window-menu-e2e.py`: 31 of 35. Passed: the
  `⋯` and a secondary press on the title open the menu, B and a press elsewhere put it away, the
  pin's and the speaker's places are bar; Screenshot by D-pad and A gives a 640x400 picture with 0
  pixels differing from what the client drew; Show on screen and its mark; Pin and its mark; Hide
  and the window list; `edge` (a menu wider than its window), `sbs` (the left half, 0 differ),
  `popup` (the window's own popup in its picture, 0 differ). Failed, as expected: the four
  recording checks (Record starts, Stop recording on the row and the mark, the mark stops it, a
  `.mkv` saved), the snapshot room making recordings only on Linux.

**Installed** (`~/Developer/build-1211wm.sh` and `install-1211wm.sh`, detached with stage files):
the bundle built from 4d09ea3e, the installed SpatiMesh (159 with 0056) and the Frameworks dylibs
carried byte-identical (`diff -r`, `cmp`), the outer bundle signed again with HoloFrame Dev;
`codesign --verify --deep --strict` passes. **Swapped at 21:49:21 WIB**, the new room running
three seconds later; the old bundle deleted. The glasses were not plugged in at the swap (they had
been at 21:42 and were gone by the build's end).

**Not tried on the Mac**:

- `--selftest-menu <App>` and `--selftest-windows`: they start a second room beside the installed
  one, bring the owner's own Mac windows into it and save their pictures in `~/screenshots`; not
  run while the room is in use.
- A recording of a window (the snapshot room makes none on a Mac): `copy_from` reading a window
  drawn alone, its flip, and its one sound track from `record_slot`.
- Everything in the app and in the glasses, which stays to be done:
  - `--preview 20`, the settings' "Take a screenshot" chosen with the trackpad: the picture in
    `~/Pictures/Spatiand` has no card and no ray, the shutter is heard; with "Record a video" running,
    the shutter is heard and is not in the file's sound; a recording started from the settings
    has no card in its first frames.
  - `kill -USR1 $(pgrep -x Spatiand)` with the settings open: the settings close and the picture
    is of the room.
  - On the glasses: a window's bar shows its sound, `⋯` and close; the `⋯` pressed with the
    trackpad opens the menu under it; a two-finger tap on the title opens it too, and no
    application gets a right click from it; Pin, and the blue mark unpins; Hide, and the window
    list brings it back; Screenshot: `~/Pictures/Spatiand/spatiand-window-*.png` is the window at its
    own size without the bar (a Retina client's at its buffer's size), the shutter heard; Record
    on a window playing a film in SpatiMesh, the red mark, the mark pressed:
    `~/Movies/Spatiand/spatiand-window-*.mkv` plays the right way up in QuickTime or `ffplay`,
    with the film's sound and nothing else of the room's in its one track; "Record a video" in
    the settings while a window is being recorded says to stop that first, and the other way
    round; Show on screen where the Mac has a screen that is not the glasses': that window on it,
    the mark takes it off, and the settings' row says the same.

## 2026-12-29: dialogs and drop-downs

The owner: "some windows from the Mac maybe like because the function press certain times show the
dictation window in Mac, and that window is not appear in the room. Another case, Bamboo Studio have
some windows, child windows, that not appear ... leading me every time I use the Bamboo Studio, I
have to open in virtual screen mode."

Only level 0 was listed. Bambu Studio's dialogs are at level 8 -- AppKit puts every modal dialog
there, so it was every program's -- and its drop-downs are windows of their own at level 101, as
wxWidgets makes them.

**What a capture holds**, measured with `tools/mac-window-test` on macOS 27.2.1: ScreenCaptureKit's
picture of a window is of the window and its *children* on the Mac, and of nothing else. A pop-up
that is no child was in no picture, even wholly over the window; and a dialog that *is* a child, when
captured, came with its parent, both made small enough for the dialog's size.

| | |
|---|---|
| The rule | `MacWindowRule.place` (level, size, opacity, whose), a pure function with its cases beside it; `MacWindows.list`, `ordinary` and `hung` ask it |
| A dialog or panel | out at once, before its window (`RoomWindows.comeOut`, `sp_window_show_before`): its parent on the Mac, else of its program's windows in the room the one it lies over or is nearest to, else the window with the keys. Gone when it is put away on the Mac, though its program keeps it. One open before the room began comes with its window |
| A pop-up | part of its window's picture, not a window: the room gives a new window the keys, and a list goes away when its window loses them. While one hangs there, `MacCapture.gather` captures the display with only those windows in it, each where it is; the picture, the part of it that is the window and where a press goes are then as for a window with its children |
| The system's text input | an input method's candidates, dictation's bubble, a held key's accents: hang by the window that has the keys. Known by where the program is (an "Input Methods" folder, the system's TextInput programs) |
| "Do you want to enable Dictation?" | a panel of `DictationIM` at level 8 (its own code sets that): a dialog like any other. **Not seen in the room**: nothing starts dictation in a test |
| A child that is a window of its own | left out of its parent's picture, and captured without it |
| This Mac as a host | the same list and capture; a window whose kind is not known at its first look is asked again (`MacHost.told`), where it was passed over for good |

**Workarounds.** Which windows are children is the window server's word through a call in no header
(`SLSWindowIteratorGetParentID`); without it what hangs is captured by the display as well, and a
child dialog is in its parent's picture again. No public call says it. macOS does not change a
capture of a window into one of a display, so a second is started and takes over (about 0.3 s from a
list's opening to its picture).

**Not cured.** The Mac's screen has the panel over its window where the room has them apart: a press on
the part of the window it covers *there* presses the panel (for a modal dialog the window takes none
anyway). A window on two displays, or partly off one, is captured without the pop-ups that are not
its children.

## 2026-12-15: a window keeps its size with something beside it

The owner: "Projecting the Mac application sometimes make [weird] resizing of the window. For
example, the new Claude Code. On some cases, it's give a pop-up view on mouse hovering on some
topic, and the windows become [weird]." And of the way it was: "The resize window, actually it is
by design, as in first of spatiand, have menu that come outside the window, so make sure they are
no conflict each other. I do not want a fix, break previous fix."

It was by design: a window is captured together with what its application hangs past its edge
(a menu, a list under a field, a card for what the pointer is over), so that those are seen and
can be pressed, and the room took that whole picture for the window -- which then grew, shrank
and moved each time something came and went.

**The capture is as it was.** Nothing of `MacCapture`'s taking of pictures, of `frame()`,
`screenPoint`, `followResize`, the looks or the events is changed. What is new is said beside
each picture: which part of it is the window, and which parts hang beside the window.

| | |
|---|---|
| The Mac says | `MacCapture.CapturePart`: `source` (the part of the picture that is picture, in its pixels), `across` (the size that part stands for: a picture not yet made to fit is squeezed, or sits in the corner of the last size), `inside` (the window in that), `beside` (what hangs beside it). Worked out from the picture's own content rect and the frames the capture already had (`beside(_:)`, the list `together(with:)` was made from), and **said only where they agree to two points**; otherwise the whole picture is the window, as before |
| To a session | `HostMessage::Part { window, from, source, across, inside, beside }`, a new last message: `from` is the capture time of the first picture it is for, and it is said before the `Stream` of a new size. An older session passes over a message it does not know (`link.rs`); a host that says none -- the Linux one -- leaves every window as it was |
| To the Mac's own room | `sp_window_picture_part`, with the picture |
| The room's client (`remote/client.rs`, the same for both) | `Part::fitted`: the window is the surface's xdg window geometry, a picture not yet made to fit is shown by a `wp_viewport`, what hangs beside is `spatiand_xr_surface_v1.set_beside` (version 14, a `wl_region`), all in the commit of the picture they are for. What does not fit the picture that came is not half said: the whole picture is the window |
| The room | draws the window as its geometry says (`window_part`, as for an application's shadow) and each part beside it past its edge as it draws a menu (`beside_parts`, a `PopupQuad` of the window's own texture, with where it starts in the surface, `within`, so that the pointer goes on being told in the surface's coordinates). A window that says `set_beside` has its size in the room from its geometry (`scene::window_size`); every other window is sized as before |
| The pointer | what the room tells the window is in the surface; the client turns it back into the picture's pixels (`Fitted::in_picture`), which is what the Mac counts in, before it goes to the host (`InputAt`) or to this Mac (`RoomWindows`) |

On the Beam Pro and in the Mac's room a window's picture is put in place of a placeholder
buffer when the room draws; a part told for a picture of the same size as the one before can be
a frame early or late there (the Mac's own room makes a new placeholder for each part, so there
it is not). The corners between a host's window and what hangs beside it are not drawn at all
now; in the Mac's own room they were seen through and still are.

**Chromium's copy of the protocol** (`third_party/wayland-protocols/spatiand`, patch 0020) is at
version 13: SpatiMesh has no use for `set_beside` and binds what it knows. It is brought up to
date at the next monthly build, as the copy was before.

### What was there before, and how each was looked at again

| Earlier | Looked at again by |
|---|---|
| A window shown with what hangs beside it, at full size; lists and tooltips not taken for windows (0b638266) | `--selftest-beside`, both ways: each bubble is in the room's picture past the edge it hangs from, at the window's own scale; the capture's lines are the same as the installed build's beside it in the same log |
| A press on what hangs beside does not close it; the corners seen through (bef5d0f5) | `--selftest-pointer --popup` ✋ (below); the corners: `sp_window_clear` is told as before, and the parts beside keep their alpha in the Mac's own room |
| The capture refitted whether or not a picture comes: a still page, a tooltip that came and went (521397a0) | the click target is a still page: "is by itself again" after every bubble in `--selftest-beside`, and the room's window whole again in the next picture |
| Told, not looked at (552df9b7, 12-11) | no timer added: the part is worked out where a picture arrives, and in the look that was already there while something hangs beside (`besideStill`, which looks and does not schedule) |
| A menu flipped and slid into its window, a press on it past the edge (c4358d43) | `tools/window-menu-e2e.py` (menu, edge, popup, sbs): all pass; `place_popup` is not touched |
| A press held on a window keeps its plane past its edges (57780dc6, 0733c79f) | `tools/beside-e2e.py`: a press held in the window and carried out over what hangs beside it and beyond is told on, in the surface's coordinates |
| An application's shadow is not its window (`window_part`) | its unit tests; a window that never says `set_beside` is sized and drawn as before (the menu rig's pictures) |
| `keepWithinReach`, the bar's buttons, the window menu, resizing, `Density`, the Mac menu button, what a Mac window shows for dictation and the assistant | the bar's `⋯` opens the window's menu with a part hung over the bar beside it (`beside-e2e`); `Configure` and `Density` count in the window as before (the window is the picture's window part, the size the Mac's window is); the room's client now binds `spatiand_xr_v1` at 14 and would be asked what its windows show: it answers nothing at once and the Mac's own description is taken first (`dictate.rs`, `assist.rs`) -- **not run with a voice** |

### What was run on 2026-12-15, and what was not

- Unit tests: the stream's message, the client's fitting (`Part::fitted`, `in_picture`), the
  room's placing (`beside_parts`): pass with the room's 622 and the stream's 93.
- `tools/beside-e2e.py` on deepmagpie (snapshot room, a made-up client): 51 checks pass. The
  window is the box (653, 407)-(1346, 862) of the view alone, with three things beside it, with a
  squeezed picture, in a picture's corner and alone again; about 125 000 pixels of what hangs
  beside are seen outside that box; a press past the edge at the surface's (850, 550) is heard
  there. `tools/window-menu-e2e.py` (menu, edge, popup, sbs) passes.
- `--selftest-beside --quiet` on littleotter, the Mac's own room, and `--selftest-beside --host
  --quiet`, through a host of the test's own on port 47655 (HEVC over the loopback): the target
  is 640x448 and the capture says 640x448 at 0,0 of 840x608 (a bubble right and below), at 200,0
  of 840x448 (left), at 0,62 of 640x510 (above), and 640x448 of 640x448 between each; the room's
  pictures show the window the same size in the same place throughout and each bubble past the
  edge it hangs from. The installed build, which had the same windows in the owner's room at the
  time, logged the old way beside it: the window 618x447, 840x608, 640x341, 840x448, 562x448,
  640x510.
- A card at a tooltip's level that is not a child window was not noticed by the capture with no
  pointer moved, by this build or the installed one: nothing changed there.

**Not run**, because the owner was at work in the room on this Mac all afternoon and these take
the real pointer or the keys: `--selftest-pointer` ✋, `--selftest-pointer --popup` ✋,
`--selftest-pointer --menu` ✋ (new: a press on a real menu's item past the edge), the real menu
of `--selftest-beside` without `--quiet`, `--selftest-child --tab`. **So this build is not
installed on the Mac**: run those first. Also not run: a Linux or Android room showing a Mac
host's pictures with a part (deepmagpie must not decode a Mac's HEVC by VAAPI beside the owner's
host; the Beam Pro was not reachable), the glasses, and the Mac crate's own tests.

A test room on the Mac still looks for the computers the app is paired with, under an identity of
its own that none of them trusts, and the owner's running room shows a test's windows as it
shows any new window: both were so before, and both happened here.

## 2027-01-01: Glasses plugged in while Spatiand runs

**NOT TRIED ON GLASSES.** Written without the Mac; compiled there and installed since 2027-01-01. It is
tried by the owner plugging the glasses in with Spatiand running.

### What was found (littleotter, macOS 27.2.1)

Spatiand was running, its virtual screen the Mac's main display, the glasses unplugged for two hours.
Plugged in, five times, they stayed dark: their USB was there and the port had their picture's cable up, but
macOS kept the display *offline*, as a "TV" (Control Center: `tvConnected: 1, needsAlert: false`,
`.noChoiceMade`). It asked nothing, so `DisplayPrompt.swift` had nothing to answer, and no program was told of
a display. The room said to unplug them and plug them in again, which did the same again. What macOS brought on
and what it did not, that night:

| The glasses' display comes | Spatiand's virtual screen | |
|---|---|---|
| in one eye, plugged in by hand: after two hours away, then again and again | there | **kept offline**, each time |
| the same display, already plugged in | goes (Spatiand stopped) | stays offline; also after the displays slept and woke |
| in one eye, plugged in by hand | not there | on at once |
| in two eyes, by the glasses' own change of mode, seconds after they were on in one | there | on, at every start |

Why macOS decides so is not known. Its stored arrangement had the glasses as "inactive". **What the last row
shows is less than it seems**: those glasses had been on a moment before, which macOS may go by, and not by
their being in two eyes. (To macOS they are one display in both: `findDisplay` knows the product 0x3132 alone,
and finds them in two eyes at every start. The 0x3231 noted for two eyes is the same number with its bytes the
other way round.) So the first step below may come to nothing; the second makes what was seen to work.

### What is done

`GlassesScreen.missing` does it, as `ReplugRule` says (its cases are in `--selftest-local`). A change of mode
is an unplugging and a plugging in to macOS, and the glasses do that when asked over their USB
(`sp_glasses_replug`, `spatiand_hmd::replug`). With the glasses open, no display of theirs, the Mac's screens
awake and no question of macOS's up:

1. **After 5 s** (12 s where their display had been there and went) they are asked to come back in two eyes.
2. **12 s later, still no display**: the virtual screen is let go of, whichever way it was asked for, and once
   macOS no longer lists it the glasses are asked to come back in the mode they are not in: one eye, after
   which the room asks for two as at every start. The virtual screen is made again once they show two eyes,
   or after 12 s without a display, or in one eye. macOS's stand-in for a Mac with no screen ("unkn", "virt") is not taken for
   the glasses meanwhile (`findDisplay(named:)`).
3. **Both come to nothing**: the room says that the Mac keeps the display back, and what brought them on that
   night: unplugged, Spatiand quit and opened again, then plugged in. Said 30 s after the plugging in at the
   earliest, once. Glasses that could not be asked anything are still said to want plugging in again, and
   macOS's question is still said as that.

Each step once for a plugging in (an unlock counts as one: the glasses are the room's anew; and so does their
display going after a minute and more of the room on it in two eyes). No step is taken,
and nothing said, while the Mac's screens sleep; nor a step for glasses left plugged in since before the screens
last slept while a device uses this Mac, which stay as dark as they were. **Of those the room says, after the same
30 s and once, "This Mac's windows are being used on another device"**, and not to plug them in again: nothing is
wrong with them (the owner, 2027-01-01). Once that device has gone, the steps and the words above are for them too. The second step is not taken while a
device is shown the virtual screen.

**The price of the second step**, in the failing case only: macOS moves the windows on the virtual screen
elsewhere, and whether it puts them back is macOS's (the log counts them before and after); a window of the room
that shows that screen closes; and the Mac's desktop is on the glasses, under the room, until they show two eyes.

### What macOS was told to remember

Every change of the displays that the app's Swift makes is for this login (`.forSession`), but for one in
`--selftest-screen-windows --sizes`. **`SPVirtualDisplay.m` made two for good**: the virtual screen's size
(`selectWidth`, each time the screen is made and each time it is asked back to its size as the displays
change) and the parting of mirrors as it is made. What is kept for good may be how all the displays stand at
that moment, the glasses among them. All three are for this login now. That one of them wrote the "inactive"
arrangement is likely and not shown; what macOS has stored already is not undone by this.

### What to read in the logs

The room's (`~/Library/Logs/Spatiand/spatiand.log`), in this order as far as it goes:

- `glasses: plugged in, their display kept back by macOS; they are asked to plug themselves in again (two eyes)`,
  with whether a framebuffer has their EDID: not, and the cable is down, which is another fault.
- `the glasses were asked to plug themselves in again (TwoEyes): display mode -> Stereo`, or that they did not
  take it. Before it, `the glasses say they are in mode ..`.
- `glasses: their display N, 3840 wide, came .. s after the last thing done for them (twoEyes)`: **the first
  step works.** Then the window of 3840x1080, two eyes.
- Else `glasses: no display 12 s after that; the virtual screen is let go of`, `screens: the virtual screen,
  display N, is let go of ..; M window(s) were on it`, `glasses: the virtual screen is gone; they are asked ..
  (the other mode)`, `.. (Other): display mode -> Mono`, `their display N, 1920 wide, came ..` (**the
  second step works**), one eye, two eyes, `screens: the virtual screen is there again ..; M window(s) were on
  it before, K now`.
- Else `glasses: no display without the virtual screen either` and the words said.

macOS's own side of it, where a display that is kept back is a line and one that comes on is none:

    log show --last 10m --predicate 'process == "ControlCenter" AND category == "offlineDisplays"'
