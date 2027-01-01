# Where Spatiand is

A working record: what is finished, and what is not. Kept short on the finished side — the
commit messages carry the reasoning, and `git log` is the place to look for *why* something is
the way it is. The unfinished side is deliberately detailed, because that is where the next
session starts and the thinking behind it is otherwise lost.

Last updated 2026-12-11 (the dated sections below; the rest is as of the sidecar).

---

## 2027-01-01: the Wi-Fi does not save power while the room runs

Saving power, a Wi-Fi card sleeps between the access point's beacons, and what was sent to it waits: round trips go up, and
pictures, sound and a game's packets come late and all at once.

| where | what the room does | what stays |
|---|---|---|
| the Steam Deck, anything else with SteamOS | turns SteamOS's own switch off (Settings, Developer, "Wi-Fi power management") at its start, and again where a network joined anew finds it saving; turns it on at its end if it had been on (`crates/spatiand/src/wifi_awake.rs`) | switched on by yourself while the room runs, it stays on. A room that was killed leaves it off, which costs some battery; the next one gives back what was found |
| another Linux | nothing: NetworkManager reads the setting only as a network is joined and refuses it for a connection that is up, and the kernel takes it from root alone | set it once yourself, for a network of yours: `nmcli connection modify "<its name>" 802-11-wireless.powersave 2`, then `nmcli connection up "<its name>"` |
| the phone | holds Android's low-latency Wi-Fi lock from its start to its end (`MainActivity.keepWifiAwake`) | Android has it in force only while the phone's screen is on and Spatiand is in front on it. Spatiand keeps the screen on; with the phone locked, or another app in front there, the Wi-Fi saves power |
| the Mac | nothing: macOS has no public call with which a program could keep the Wi-Fi out of its power saving | |

## 2026-12-11: a window's bar has its sound, one menu button and close

The owner, 2026-12-11: the bar keeps the sound control and close and gets one `⋯`; pin and hide
leave it for the menu the `⋯` opens, where a picture of the window, a recording of it and the
window on the device's screen are too. "New window actions get a menu row, never a header
button."

**The bar** (`pointer.rs` `Frame`, `Zone::More`, `Zone::Mark`; drawn in `scene.rs`
`draw_windows`): from the right, close, the `⋯`, and the speaker on a window that makes a sound.
Where the pin was is bar, which moves the window. While the window is pinned, on the device's
screen or being recorded, **a small lit mark** sits between the `⋯` and the speaker with that
state's sign on it (red for a recording, blue otherwise); pressed, it ends that state. One mark:
with more than one state on it shows and ends the recording first, then the screen, then the pin
(`spatiand_shell::WindowState::mark`). A pinned window's buttons float over its picture while it
is aimed at, as before, the mark among them.

**The menu** is a mode of the shell's (`Mode::WindowMenu`, `crates/spatiand-shell/src/
window_menu.rs`), so the D-pad walks it, A chooses, B and a press anywhere else put it away, the
pointer puts the cursor on a row and the wheel turns it, on every loop through what every menu
uses. Rows, each a sign drawn in code and a word: **Pin to the glass** / Unpin, **Hide**,
**Screenshot**, **Record** / Stop recording, and **Show on screen** / Take off the screen only
where the settings offer a screen (`Shell::screen_offered`). The room draws it on the window's
own plane under the `⋯`, a millimetre in front of the window's own menus, its right edge under
the button's; a menu wider than a narrow window starts at the window's left edge and hangs past
its right; rows past the window's bottom edge are still rows (`Frame::menu_panel`, which the
drawing and the press both go by; `pointer::window_menu_at`). Opened by the `⋯`, or by **a
secondary press anywhere on the bar** -- a mouse's right button, the Deck's left pad or B while
aiming, a two-finger tap -- which the room keeps (`PointerState::bar_secondary`): no application
is sent it. No long press.

**What the rows do** (`crates/spatiand/src/window_menu.rs`, one file for the Deck's loop, the
phone's and the Mac's, and the snapshot room): pin and hide as the bar's buttons did. **A
screenshot or a recording is of that window alone, flat**: its surface with its own menus and
subsurfaces where they lie over it, at the size its application drew it, drawn by itself into a
buffer (`Scene::draw_window_alone`) -- no bar, no pointer, no room, no other window, and of a
surface with a picture for each eye the left eye's part. The picture waits for the menu to have
gone as the room's does (no timer), is saved beside the room's as `spatiand-window-<stamp>.png`,
and the shutter is heard. The recording goes through each platform's own recorder and encoder
(H.264, 36 a second, Matroska, as the room's), into `spatiand-window-<stamp>.mkv` beside the
room's, at the window's size made even, the window letterboxed in it should it change size.
**Its sound is one track, the window's own**: on Linux the monitor of the sink its application
plays into, which is its sound as the application sent it, mixed to stereo, before it is placed
in the room and before the bar's volume; on the phone and the Mac the window's slot as it is
placed and heard (`spatiand_audio::server::record_slot`), nothing else of the room in it. A
window with no sink or slot of its own (spatial sound off; a window sharing another's) has that
track silent. No microphone, no surround. **One recording at a time**: asking for the room's
while a window is being recorded, or the other way round, says to stop the other first (the
simplest; nothing in the encoders forbids two). A window that closes or is hidden ends its
recording, and the file is finished. The settings' "Take a screenshot" and "Record a video" are
the room's, both eyes, as before; the window list's pin, hide and close are as before.

Nothing was added to `spatiand_xr_v1`: all of it is the room's own.

**Tested on deepmagpie**: `spatiand-shell` 186 tests, `spatiand` 617 (the bar's three controls
found by walking along it, the mark, the menu's place and its rows by a ray, also past the
window's bottom edge). `tools/window-menu-e2e.py` in the snapshot room, new steps `roombar:<part>`,
`roomrow:<n>`, `roomrclick`, and clients of its own whose picture is known to the pixel, 39 checks:
the `⋯` pressed by the room's pointer opens the menu and so does a secondary press on the title; B
and a press elsewhere put it away; where the pin and the speaker were is bar; Screenshot chosen
with the D-pad and A gives a 640x400 picture of a 640x400 window with 0 pixels differing from what
the client drew, while the pointer was on it and another window stood beside it; Record gives an
H.264 file of that size with its frames decoded, a frame of it the window the right way up, one
sound track; the red mark stops it; Show on screen and its mark (the room has a screen in name
only, `SPATIAND_SNAPSHOT_SCREEN`); Pin and its mark; Hide, and the window list brings it back; a
window narrower than its menu; a side-by-side surface's picture is its left half, to the pixel;
a window with an `xdg_popup` open has the popup in its picture where the application put it, to
the pixel; a tone played into a null sink that the room is told is the window's
(`SPATIAND_SNAPSHOT_WINDOW_SINK`) is in the recording's sound track (mean -14 dB). `room-fix-e2e` (15), `spatiquill-e2e`, `spatiloupe-files-e2e` and `spatipal-e2e`'s
`wide` pass after it. Android compiled (`cargo ndk check`).

**Not tried**: a recording's sound from a real application's own sink in a session (the rig
names the sink itself; which sink a window's is comes from `Audio::sink_of`, as its bar's
speaker does); a window that changes size while being recorded; a
window recorded while pinned; two-finger taps and a real mouse on a bar; the menu over a window
whose own popup is open at the same place.

**The Deck**: built there from ab78ef84 (`tools/deck-sync.sh`, `~/build.sh`; the room and the
applications carry their own Wayland); in use from the session's next start. Nothing of it seen
on the Deck.

**Seen on the Beam Pro** the same evening (debug APK of ab78ef84 installed over the release's,
phone locked, stand-in display, no glasses and so no pointer: ShellProvider's `window` method
makes the calls a press makes -- `content call --uri content://id.prasetya.spatiand.shell
--method window --arg menu`, `'row 2'`, `mark`, `back`): Calculator opened in the room has a bar
of `⋯` and close; the menu under the `⋯` with Pin to the glass, Hide, Screenshot, Record and
their signs (no screen row: the phone offers none); Screenshot gave
`Pictures/Spatiand/spatiand-window-<stamp>.png`, 1280x800, the app's picture alone (its lock
cover, the phone being locked) with the shutter handed to the room's output; Record and then the
mark gave `Movies/Spatiand/spatiand-window-<stamp>.mkv`, H.264 1280x800, 305 frames in 9 s, the
right way up, one stereo track; Pin, and the mark unpinned it. Not seen there: the mark itself
and a pinned window (the stand-in's display had gone dark again by those pictures -- it sleeps
with a locked phone within seconds of being made), a press by a real pointer, the sound in the
recording (a locked phone's Calculator makes none), one of Spatiand's own applications' windows.

**The Mac** (littleotter, the same evening; docs/mac.md, the section of this date): built from
4d09ea3e with no change to the Mac's own code, which compiled as written. `cargo test` in
`crates/spatiand-mac`: `shot::` 7, `pointer::` 66, `window_menu::` 1, all passing; the whole crate
605 passed and the four known Mac failures. `tools/window-menu-e2e.py` in the Mac's snapshot room
(the rigs now run on a Mac: 4d09ea3e): 31 of 35, the four failing being the recording's, which
the snapshot room makes only on Linux; the menu, its place, Screenshot (0 pixels differ), Show on
screen, Pin, Hide, `edge`, `sbs` and `popup` pass. Installed into `~/Applications/Spatiand.app`
at 21:49 WIB, SpatiMesh carried unchanged, signed and verified. **Not tried there**: a window's
recording (`copy_from`, its sound track), anything with the app's pointer or on the glasses, and
`--selftest-menu`/`--selftest-windows` (they take the owner's own windows into a second room).

## 2026-12-11: a picture of the room is of the room, and is heard

The settings' "Take a screenshot" showed the settings card and the pointer's ray in the picture
(the owner's, from the Mac's glasses): the row closes the card as every row does, the card leaves
over a sixth of a second, and the picture was read from the frame the row was chosen on. The
mapped button's fix of 12-09 put the menu away and read the same frame.

Now (`crates/spatiand/src/shot.rs`, one file for the three room loops and the snapshot room):

- A picture asked for -- the settings' row, a layout's Screenshot action (a button, a key, a
  gesture), `kill -USR1` on the Deck and on the Mac -- is **owed**: whatever menu, list or
  launcher is up is put away, and each loop asks of every frame it is about to draw anyway
  whether nothing of the shell's is drawn any more (no menu open, none leaving:
  `Scene::is_dismissing`). The first such frame is drawn **without the pointer's ray and dot**
  and read back. No timer, nothing waited for but frames. The on-screen keyboard, the time and a
  notice card are the room's and stay in the picture; the controller's layout editor stays up, as
  it did, and does not hold the picture back.
- **The start of a recording** chosen in the settings waits the same way for the card to have
  gone (the pointer stays in a recording); stopping is at once, and a recording started by
  `kill -USR2` or a button with a menu open starts at once with the menu in it, as before.
- **A shutter is heard** as the picture is taken: 125 ms, two bursts of noise 62 ms apart over a
  low knock, made in code as the keyboard's click is (no sound file). At the listener, not
  placed. On the Beam Pro and the Mac it goes into the output the room already has open, after
  the point a recording takes "what you heard" from (`spatiand_audio::server::cue_unrecorded`),
  so a recording has none of it. On the Deck and other Linux it goes the same way into a stream
  of the room's own to the default output, as the keyboard's click does (2026-12-24; a `pw-cat`
  each before); a recording's "what you heard" there is the output device's own monitor, which the shutter cannot be kept out of, so **while
  the room is being recorded on Linux the shutter is not played** (the proper way would be the
  recorder taking its sound before the output rather than from its monitor).
- The Mac's `sp_screenshot` is what the app's test modes call (`--selftest-*`, to take pictures
  of menus, lists and the pointer): it stays a picture of the room **as it stands**, from the
  next frame drawn, with no shutter. Nothing a buddy does reaches it.

Checked: `shot::tests` (7); `tools/room-fix-e2e.py`'s `settings_shot` in the snapshot room on
deepmagpie -- the row chosen with the pad while the room's pointer is aimed, and the command
given with the settings open: both pictures equal, pixel for pixel, a view of the room taken
before anything was opened (0 of 1920x1080 differ, or the clock's 58 when the minute turned; the view with the card differs in 842 696,
the one with the pointer in 2 029), and with the wait for the card taken out of the code both
fail (838 021). The shutter, played into a null sink of the test's own, is in a recording of
that sink's monitor twice, 86 ms above the floor each. The snapshot room draws one eye; a
session's picture is both, as before. Compiled for Android (`cargo ndk check`). **Not run on a
device**: the Deck's loop, the Beam Pro's and the Mac's read the same `Shots` but draw their own
frames. The Linux recording case (no shutter) and the Beam Pro's and Mac's (shutter heard, not
in the file) are not tried.

**The Mac**, the same evening: compiled on littleotter as written; `shot::` 7 of 7 there, and
`room-fix-e2e`'s `settings_shot` in the Mac's snapshot room 7 of 7 -- both pictures 0 pixels from
the view before (the card's view 842 510, the pointer's 2 029), the shutter handed to the room's
output twice; not listened to, the snapshot room opening no sound device. Installed at 21:49 WIB
(docs/mac.md, the section of this date). Not tried on the Mac: the settings' row with the
trackpad in `--preview` or on the glasses, the shutter heard, `kill -USR1` with the settings
open, the shutter kept out of a recording.

## 2026-12-01: the release of 11-20, installed as a stranger would

The three packages were downloaded from GitHub and tried with nothing of the owner's: the Deck's
in an empty home on deepmagpie and in clean containers (Ubuntu 24.04, Debian 13, Fedora 43, Arch),
the Mac's unpacked on littleotter and read (signature, architectures, libraries, Gatekeeper's
verdict), the Beam Pro's read (manifest, signer) and its setup followed in the source. The Deck
itself was asleep, so nothing was run on SteamOS, and no real session was started anywhere.

What it found, and what became of each:

- **The site's install page** said the newest release was September's and that the Beam Pro and
  the Mac had no package. Rewritten for the three packages (`website/pages/install.html`; built,
  not deployed).
- **GitHub's checks were red on every push** since at least 11-15: a test of a monospaced face on
  a runner with none (`tools/ci-deps.sh` now installs one), the Mac crate's lock file behind
  (`libc` for spatiand-stream), and two Swift lines an older compiler reads as CGFloat
  (`RoomTap.swift`). Whether they are green now is known only after a push.
- **Mac: "right-click, Open"** in the README and the release's notes no longer opens an app that
  is not notarised (macOS 15 and later): it is System Settings, Privacy & Security, Open Anyway.
  README and docs/install.md say so; the release's notes on GitHub still say the old way.
- **Beam Pro: the package alone never gets the glasses**, which the phone hands to XREAL's Nebula
  until it is switched off, and only `android/setup.sh` from a computer did that. The app now
  offers it itself ("Give the glasses to Spatiand", docs/beam-pro.md); pressed on the owner's phone, with no glasses in it.
  The APK also had no version; it carries the day and the commit now.
- **Other Linux:** the room of 11-20 dies with `NoWaylandLib` where the system has no
  libwayland (fixed since by 4cde3db) and its FFmpeg wants the system's OpenSSL 3, which Arch has
  left (fixed since by BoringSSL, e1b0945). Still so: FFmpeg wants `libbz2.so.1.0`, which Fedora
  does not have under that name -- to be settled at the next FFmpeg build, on all three alike
  (the Beam Pro's has no bzip2 at all).
- **SpatiMesh on Ubuntu** stops as it starts, its sandbox refused by AppArmor.
  `tools/install-apparmor.sh` writes the profile and the installer offers it; it parses, and was
  not loaded (deepmagpie's own AppArmor was not to be changed from a session).
- **An application that stops as it starts showed nothing in the room.** The card now says
  "SpatiMesh stopped as it started" and where the reason is (`spatiand_platform::ended_at_once`,
  on all three); seen in the snapshot rig with the SpatiMesh that fails on deepmagpie.

Docs said `cargo build --release` for the Deck, which 4cde3db forbids; they say
`tools/deck-build.sh` now.

## 2026-11-17 and 11-18: what changed, and what was not run on hardware

Over two hundred commits in two days. **Almost all were verified by tests and by
headless snapshot rooms only.** On-device evidence exists for three things: the Mac's hardware video
decoding in SpatiMesh on Chromium 157 (measured on littleotter, docs/spatimesh-mac-port.md); what
the owner confirmed himself (the steadiness "much better", SpatiKey's entries opening, the host
list fixed). Where a commit says "not run",
the doc of its area says so, and that holds here.

| Area | What changed | Not run on real hardware |
|---|---|---|
| Steadiness (all three) | The held view, the press that goes down where the pointer rested, `steadiness` in `prefs.toml`; `SPATIAND_STEADY` now sets the press look-back and the row as well as the view; one NaN head sample no longer leaves the view NaN | Measured on a recording and in tests; the owner: "much better" |
| The pose channel in the SDK | `App::ask_poses`, `pose`, `set_frame_pose` (docs/spatiand-apps.md) | Headless room with a turning head, and the Mac's shared-memory tests; not in the glasses, not on the Beam Pro or Mac rooms (only built there) |
| Beam Pro: frames | Spatiand's own apps hand frames as hardware buffers, without a copy | Run on the Beam Pro on a stand-in display the same day, measured against the copy (docs/beam-pro.md); no resize, no glasses |
| Beam Pro: other | Waiting screen from the Deck's code; the monitors' network feed removed | The Java of the feed's removal not compiled; the screen not seen |
| Mac | A locked Mac used from nowhere; notification setting, press and reminder; recording's microphone gate; ten-bit VideoToolbox on the GPU; Bluetooth, launcher and catalogue off the main thread; menus; the room not listing itself | Built on littleotter; **not run** against a lock, a muted banner, a Bluetooth device or a re-attaching session. The Mac's last install was at 17:08 on 2026-11-18, then it was switched off: **it needs a build for the commits after it** |
| Hosts and rooms | The room never lists itself, a re-paired host replaces its entry; hosts' notifications; menu list closing; a `.spatiapp` confined to its folder | Tests and rigs, not between two real machines (the host list: the owner confirmed it fixed) |
| SpatiKey | Entries over the socket; rekey on removing a holder; the editor, the recovery code, the window keeping up; holders on Mac and Android | Soft-service rigs and tests; **no real Touch ID or BiometricPrompt, no device with a sensor but the Mac**; the owner: entries open |
| Assistant | Never sees SpatiKey's or a locked profile's windows; a terminal's dictation is told where it is | Tested in the snapshot room |
| Clipboard | A password copied in a password manager is announced to the hosts without its text (2026-12-28); one copied in the room is put on them marked secret | Tests; not seen in a password manager or Android's preview |
| Recording | Finished on leaving, on failure and when the glasses' window goes; sound placed where it began | Tests; the Beam Pro and Mac not run |
| Video (SpatiReel) | Raw streams at their own pace, deinterlacing, episodes chained, subtitles, upright and non-square films, non-UTF-8 names | Tests, snapshot room, the Deck's VA-API in test processes; MediaCodec and VideoToolbox with a raw stream not run |
| Apps (Loupe, Quill, Shelf, Pal) | The review's fixes; non-UTF-8 names; look-and-feel rules and the SDK's new widgets | Tests and snapshots; the look-and-feel rows say what was seen |
| Removed | The Rust SpatiMesh and WPE (earlier), `mse.rs` and what only its pages used, `sp_pointer_speed`, `sp_key_evdev`, press-twice-to-delete in SpatiPal and SpatiReel, SpatiKey's own Confirm | |

**Open, and not hidden:**

* Deinterlacing of MediaCodec and VideoToolbox frames is a shader blend, a workaround; the proper
  one is FFmpeg with Metal on the Mac. VA-API and software use FFmpeg's own filters.
* A protocol flag marking a window secret is wanted: today the assistant is kept from SpatiKey's
  and the profile locks' windows by their application ids and titles. It neither sees them nor
  clicks, types or presses keys in them.
* **A locked Mac still receives clipboard sync**, though it takes nothing else from a session.
* SpatiKey's holders are not signed: a removed device that is still linked for sync can bury
  entries (docs/spatikey.md).
* Raw AV1 (`.obu`) cannot be seeked.
* What waits for the next Chromium build: `third_party/chromium/patches/README.md` lists them.

---

## Working

Verified on hardware unless noted. Written on the Deck from September; the paragraphs carry their own dates where they were changed since, and the dated section above and the area docs win where they differ.

**Display.** Owns the GPU with no desktop underneath. Glasses negotiate side-by-side by
modesetting at the native mode first (the link must be up before the MCU switch means
anything), forcing mono, then stereo. The double-width mode is matched by *shape*, not against
3840x1080 — the One Pro is 1920x1200 per eye. 72 fps sustained. Unplugging holds the session
and shows a waiting screen; replugging hands back.

**Head tracking.** Ported from HoloFrame. The axis map is measured, not guessed: gravity in
three poses gives up = sensor +Z, left = +X, forward = −Y. That is `AxisMap::XREAL_AIR` and it
is the default. Calibration exists in-world (never a terminal) with B to cancel; the HUD can
cycle the four valid pitch/roll interpretations, since a wrong one is a valid rotation and
nothing in the measurement can catch it. **The room is held still while the head only sways**
(2026-11-17; the owner: "a small movement and the screen shakes with the shake of my body"), on
every platform -- the Deck, the Beam Pro and the Mac -- at the buddy's **Steadiness**: a row in
the settings that steps off, light, medium (the default), strong (`steadiness` in `prefs.toml`;
`SPATIAND_STEADY=0|light|medium|strong` overrides it, to compare). `spatiand_track::Steady`,
applied to the orientation each frame draws with, writes to clients' pose channel, places
head-locked windows by and hit-tests the notification card with:

* **a band** (0.5, 1.2 and 2.5 degrees) within which the head moves nothing at all. The view
  moves only by as much as the head has gone past it, so a sway inside it is held to the last bit
  and nothing creeps afterwards; a sway a little wider pushes it once and then sways inside it;
* **a turn closes the band** (pushing it at 15 to 40 degrees a second and faster, at medium) to a
  fifth of a degree within its first few degrees, so a turn ends where the head is, and the band
  opens again round the head as it slows -- a sway is too slow to close it;
* the view drawn **settles on the held one** in about 40 ms, and at once in a turn.

Measured (`cargo run -p spatiand-track --example steadiness [imu.bin]`, 72 frames a second): a
made-up body swaying 1 degree each way (half up and down, a third leaning) at 0.2 to 3 Hz with a
tremor and the sensors' noise moves the medium view 0.006 degrees a second at most, against 2 to
13 raw; strong holds 2 degrees. A deliberate turn of 20 to 90 degrees at 50 to 200 a second: the
view starts 54 to 100 ms after the head at medium (80 to 150 at strong, 36 to 64 at light) --
the delay XREAL's own room has -- is nine tenths of the way 4 to 16 ms after it (strong 6 to 23),
never past the end, and still once the head is. A press that nods the head 0.5 to 1.5 degrees:
medium moves nothing for a degree, 0.23 for 1.5. The Deck's recorded head (8 minutes, 2026-09-19):
in the third of its seconds when it stayed within a quarter of a degree of where it was, the
view moved 0.028 degrees a second at medium against 0.72 raw; within half a degree, 0.13 against
1.25; within a degree, 0.49 against 1.96. What the band costs: a look of less than the band moves
the room not at all, and a small one by that much less. Degrees and seconds throughout, so the
Deck's 72 frames, the others' 60 and the Deck's loop turning every few milliseconds between
frames are the same to it (its tests run at 60, 72, 90 and 260); the sensors are read at about
1000 Hz on all three (hidraw, Android's usbfs, IOKit).

**Controller.** Raw hidraw, every button confirmed by pressing it. Both pads point; right pad
click is left mouse, left pad right mouse, A/B/X duplicate them. The left pad scrolls up and down
unless it has clearly gone sideways (`spatiand-input/src/scroll.rs`, with a real thumb's swipes in
its tests). A thumb only wandering -- the pad's noise, its pulse -- moves neither the pointer nor
the page: each axis of each pad is held until the thumb has gone 0.004 of a pad from it, 0.008
once it has rested 100 ms, and then followed that far behind, so a slow scroll never shakes back
(`spatiand-input/src/steady.rs`; the room's reading only, a game's layout gets the pads as they
are; the Mac's and the Beam Pro's pads and phone pointer too). **A pointer stays where its
button went down**, whatever aims it, on every platform: every pointer is cast through the head,
so a press under a head that is never still was a few pixels of movement with the button down --
to a browser a link dragged, not clicked -- and a second click never landed on the first. The
room holds it there until the aim has turned 0.4 of a degree away (about 18 pixels of a window at
its default distance), then lets it go and makes up what was held back over the next of its
travel, so a drag or a selection begins where the button went down and nothing jumps; and for
500 ms from the press it stays for the next press, so a double and a triple click are on one
point. A mouse or a trackpad is let go after 0.1 of a degree of its own movement, the head under
it still having the 0.4. The room's pointer is drawn where it is held
(`crates/spatiand/src/press_hold.rs`, used in `PointerState::motion`, which every pointer passes;
`pointer_hold_degrees` and `pointer_hold_mouse_degrees` in `prefs.toml`, 0 for off; the figures
are chosen from the sizes around them, not yet from a recorded head). **And a press goes down
where the pointer rested just before pressing moved it** (2026-11-17, with the steadiness): a
thumb rolls as it pushes a pad's click, a tap tips the phone, the head nods with the effort, all
before the button is felt. So a press looks back (80, 120, 150 ms at light, medium, strong) for
the last frame the pointer was at rest, and if it has moved less than 0.6, 1 or 1.5 degrees
since, the application is told the pointer is back there and the button goes down there; the
hold then allows for that jolt. Not for a pointer that came to rest where it is pressed, one
moving all that while, a mouse, or a layout's own mouse. With the room's view: a press that nods
the head up to 1.5 degrees clicks within a hundredth of a degree of where the buddy pointed at
medium and strong, and the pointer does not move while the button is down (`press_hold.rs`'s
tests; off, it missed by the whole nod and dragged). Held, a slow wobbling scroll went
stop and start, so each of its steps goes out over the frames after it, 0.35 of what is owed a
frame (`ScrollSpread`, about 40 ms on average): from the owner's recorded thumbs, frames sending
nothing mid-scroll fell from 28% to 10% (`spatiand-input/examples/replay_scroll.rs`). Both pads *pressed* together
(resting both thumbs is nothing) are a gesture of the window under the pointer, which stays
put: the thumbs swept sideways are back or forward (a mouse's back and forward buttons), spread
or drawn together a pinch (the standard Wayland pinch, which Chromium zooms the page by; a
Spatiand app that zooms itself gets its own). So a pad's click waits 80 ms for the other's,
except with the on-screen keyboard up, where both thumbs type (`spatiand_input::press`).
Haptics work — `ID_TRIGGER_HAPTIC_PULSE` (0x8f), pad byte 0 is right, 1 is left.

**World.** 360 environment (generated studio, plus five NOIRLab observatory panoramas), glass
bubble launcher with real Breeze icons and freedesktop categories, STEAM HUD, status bar with
clock and battery, on-screen keyboard, screenshots to `~/Pictures/Spatiand` (the same folder name on all three since 2026-12-11; `Pictures/Screenshots` on the Deck and `~/screenshots` on the Mac before).

**Emoji on the on-screen keyboard** (2026-12-08; the owner: "virtual keyboard... I need emoji... use
the each system emoji ... also have part for frequent used emoji"). A key beside the mic key, in the
strip, turns the letters into emoji and back (`abc`): ten tabs (the ones used most, then Unicode's
nine groups), three rows of fifteen, `←` `→` through a tab's screens and on into the next tab, with
space, back and enter beneath. The list is Unicode's own (`tools/emoji-table.py` from emoji-test.txt,
18.0: 1923 without the skin-tone forms, `spatiand_shell::emoji_table`); the pictures are the
machine's own coloured emoji font, asked for by name (`TextRenderer::render_emoji`: Apple Color Emoji
on a Mac, Noto Color Emoji on Linux and the Beam Pro), and only the ones that font draws are shown,
asked once when the emoji are first opened (44 ms on deepmagpie; a quarter of a second on the Beam
Pro, which draws 1871). The ones used most are counted with older uses fading, kept in the room's
preferences (`emoji_frequent`), and do not change places while that tab is on show.

*Typing one* (`crate::typed_text`), two ways. A program that takes text as text
(`zwp_text_input_v3`, with a field of its own in use) is handed the emoji whole: the room is its own
input method (smithay's patch 0004). That is SpatiMesh, started with `--enable-wayland-ime
--wayland-text-input-version=3` on all three (run.sh, run-android.sh, own.rs) -- it has to be:
Chromium carries what a key types in sixteen bits, and typed U+1F602 on a key wrote U+F602. Any
other program is typed it on keys: the room's keymap is sent again with a spare key made to mean
each character (F13 to F24 and the keys only a Japanese or Korean keyboard has -- keys a program
knows the place of, since Chromium drops one it does not), and that key pressed; a character keeps
its key while there is one to spare. So the room's own applications and X11 programs type it with
nothing asked of them. Since 2026-12-09: a new keymap keeps Caps Lock, Num Lock and the locked layout
(smithay's patch 0005); a spare key pressed on a real keyboard (an Apple keyboard's F13 to F19, a
Japanese one's Yen) is given its own meaning back before the press (`typed_text::real_key`, every
loop's key path and the host's); a program that speaks text input with no field in use is not typed
a character above U+FFFF on a key (it is counted as not typed); and a client's text-input request
with a value the protocol does not define is let go of (patch 0004; it ended the room). A window that is not a Wayland program's is told
the character itself (`Input::Text`, by the key press's serial; the last 8192 key events are
remembered, twice the longest text the assistant can send, and a spare key standing for a character
is never passed on as a key): a Mac's own window types it as
Unicode, as SpatiKey types; a Linux host types it into its own programs the same way the room does,
a Mac host as Unicode. **Not typed into the Beam Pro's own Android apps**: Android takes injected
keys only, and the way in would be an input method of Spatiand's, which the phone would have to be
set to use. Not on the Deck's own panel keyboard, which shows the letters alone. No skin tones, no
search by name.

Seen in the snapshot room on deepmagpie (`command:keyboard`, `roomkey:<label>`, `roomclick`, which
now presses the on-screen keyboard with no menu open): the tabs, faces, flags, people, the ones used
most; SpatiQuill typed into on keys; and the 159 build's Chromium, a page's text field given faces
and flags whole, a flag taken back by one Backspace, letters before and after. Not yet run: a Mac's
window, a host of either kind, the installed (157) SpatiMesh, the glasses on any of the three.

**Windows.** Real Wayland clients as quads on a sphere, facing the viewer in yaw and pitch.
Title bar drag to move, left thumb for depth, two-thumb gesture to move and scale, D-pad to
cycle focus. Chromium-family apps get `--ozone-platform=wayland`, and Flatpak `@@u … @@` markers
are stripped. A window's subsurfaces are drawn and pointed at as its menus are (Chromium's bubbles
are subsurfaces: the profile menu, the address bar's suggestions, a login field's list), except
through another window in front of them.

**Sidecar (as of September; the Beam Pro's panel is the phone's touch area, docs/beam-pro.md).** Second `DrmCompositor` on the Deck's panel: CPU/GPU/memory graphs, clock, battery,
volume and brightness. Flip completions are tracked per-CRTC — a single flag lets one screen
consume the other's and that screen then never presents again, silently. The volume and
brightness bars are touchable (below).

**Sound devices in the glasses.** The settings' *Sound devices* row, which the Mac has had, is
the Deck's too (2026-11-17): where sound comes out and which microphone listens, from PipeWire
through the mixer's thread (`volume_keys::Mixer`, the sidecar picker's lists), chosen
with A; the tick moves at once and the list is read again when PipeWire says something changed.
Nothing is read on a clock (2026-12-09), and since 2026-12-25 no program is started for it, where a
`wpctl` answered each question and a `pw-mon` watched: the room's own connection to PipeWire is told
of the volume, the outputs and inputs and the default ones, and sets them (`spatiand_audio::devices`).
Offered where there is PipeWire's library. `SPATIAND_VIEW=audio` photographs it.

**Not measured of the sound on Linux** since each program has its own streams in PipeWire
(2026-12-24), and nothing is built for it until it is: 1. A film's clock takes 32 ms for the way
from its window's sink to the ears (`BEHIND` in `spatiand-media/src/sound.rs`). That is what is left
of the 70 reckoned with a `pw-cat`, less the 38 measured before the sink; nobody has measured it in
the room. 2. After a pause long enough for the sound card to sleep, a film steps back by the time the
card takes to wake: its clock is what PipeWire takes, and that begins again only then. 3. Where a
recording's sound begins against its picture: its streams start sooner than a `pw-record` did.

**Notifications.** The room answers `org.freedesktop.Notifications` on the session bus
(`crates/spatiand/src/notifications.rs`, D-Bus written out by hand, no stack): a desktop
application's notification is shown on the card under the status bar, as the Mac's banners and
the Beam Pro's are, and pressing it is its default action. The name is asked for with
`ALLOW_REPLACEMENT | DO_NOT_QUEUE`, so Plasma's shell, where it runs, keeps it; in the room's own
session it is free. `SPATIAND_NOTIFICATIONS=seconds` in the snapshot waits for one to arrive.

**A window on the device's own screen (2026-12-01, all three; seen only in the Deck's rig).** The
window's own menu's *Show on screen* (offered where there is such a screen; until 2026-12-17 also a
row of the room's settings, *Show this window on the screen*, taken out then -- the owner: "the menu
showing this window in screen should be not in the setting menu anymore") puts the window on the screen the buddy is not
looking through, as large as fits and in its own shape, on black, live; chosen again
(*Stop showing on the screen*), or the window closed, the screen is its own again. For a QR code
in the glasses that a phone must scan, and for somebody without the glasses. One drawing for all
three (`sidecar::Shown`, `Sidecar::draw_shown`): the Deck's panel in place of its dashboard, whose
touches do nothing meanwhile (`backend_drm`); the Beam Pro's touch area, still the pad, drawn
again when the window has a new picture -- a commit, or a decoder's picture -- not on a clock
(`sidecar::screen_due`, since 2026-12-09; it was thirty times a second) (`draw_phone`); on a Mac a monitor beside the glasses -- neither the glasses nor
the virtual screen -- in a window the app makes when asked and closes after
(`OwnScreen.swift`, `sp_screen`, `SP_SCREEN_SHOW`/`HIDE`). `SPATIAND_VIEW=sidecar
SPATIAND_ON_SCREEN=1` with `SPATIAND_CLIENT` photographs the Deck's. Not in it: a window's menus
and pop-ups (they are surfaces of their own), touches on the screen reaching the window, more
than one window. With the glasses gone the Mac and the phone stop showing it (2026-12-09: on a Mac
the monitor stayed covered until they came back).

**The volume, shown when it changes (2026-11-29, all three).** One place every platform tells
"the output's volume is now this, muted or not" (`crates/spatiand/src/volume_shown.rs`), and the
room shows a change of it for a second and a half: a speaker (crossed when muted), a bar and the
percent, head-locked at the top of the view in the middle, on the status bar's glass
(`Scene::draw_volume`). The first telling and one that says nothing new show nothing; it is drawn
over a menu, not on the waiting screen, and nothing points at it. Told by the Deck's mixer thread
after each change it makes and at each reading (so the rocker, a keyboard's keys, the sidecar's
slider, a controller layout's volume keys, and a change by anything else as PipeWire reports it: not every two
seconds since 2026-12-01, and over the room's own connection since 2026-12-25), by the Mac's CoreAudio listeners on the default output
(`crates/spatiand-mac/src/mac/volume.rs`; nothing on the Mac's desktop, where macOS shows its
own), and by the Beam Pro's app hearing the media stream change (`Volume.java`,
`Native.volume`). `SPATIAND_SNAPSHOT_VOLUME=45[,muted]` photographs it.

**A low battery, said (2026-11-29, all three).** From the battery the status line already reads
(`crates/spatiand/src/low_battery.rs`): going down, the card says "Battery 20%" / 10% / 5% as the
charge first reaches each (once; again after the charger, or after rising three points clear),
with "The glasses can lose power when low."; at 10% and under the status pill reads "6%!" on
warm glass; and glasses lost then get one sentence on the waiting screen, under its heading:
"Battery 6%. The glasses may have lost power: plug in the charger." (the Deck's panel, the Beam
Pro's phone screen, and the Mac's and the Beam Pro's glasses where their picture stays while
their USB goes). How the waiting screen is left is unchanged. `SPATIAND_SNAPSHOT_BATTERY=6`
photographs the pill and the card, with `SPATIAND_VIEW=waiting SPATIAND_VIEW_MISSING=lost` the
screen.

**The compass, as a mark before the clock (2026-12-28, all three).** While the glasses have a
magnetometer and the yaw anchor does not hold the heading (still measuring their own field, just
handled, a field that makes no sense), a crossed-out magnet stands directly before the time, after
the microphone's mark if that is there too. Once it holds there is no mark, and none with no
compass at all. The owner: "when the compass is not fit, add icon of magnet being crossed ... If
already fit, then just normal." The pill's glass, which said it in green and amber from 2026-12-26,
is plain again whatever the compass does, and warm for a low battery. The mark is the room's own
drawing, a horseshoe tilted with its poles apart (`Symbol::MagnetCrossed` in `spatiand-render`, on a
private-use character, so that a magnet somebody writes is not crossed out), put there by
`status::with_marks`. Read with the clock, once a
second (`crate::compass::shown`, `HeadTracker::anchor_shown`), by the same rule as the log's "yaw
anchor holding". `SPATIAND_SNAPSHOT_COMPASS=holding|notyet` photographs it, with
`SPATIAND_SNAPSHOT_MICROPHONE=1` beside the microphone's. Seen in the snapshot room, not yet in
glasses.

**Tooling.** `SPATIAND_BACKEND=snapshot` renders a frame to a PNG from a render node, with no
display, session or headset, and can host a real Wayland client while doing it. Almost every
layout bug in this project was found by looking at its output. `tools/probe-*.py` established
the controller map, the haptic command and the IMU axes.

The test count was 294 in September; on 2026-11-18 the workspace has about 2,170 `#[test]` functions (`grep -rn '#\[test\]' crates`). Build on the Deck in the `holo` distrobox (as of September; the build now lives on deepmagpie, docs/mac.md and docs/beam-pro.md for the others); the Mac has no Linux graphics stack of its own.

---

**Sidecar touch.** The panel's digitiser, read through evdev — `spatiand_input::touch`. Found
by capability (`INPUT_PROP_DIRECT` plus the MT slot axes) rather than by name, so it is not a
Deck quirk. Protocol B decoded into contacts, with nothing acted on before `SYN_REPORT`.
Opened through libseat, because the event node is `root:input` with no ACL and only logind can
hand it over. Volume and brightness are real sliders; the bars went from 30 px to 56 px
because a landscape pixel here is 0.118 mm and a fingertip is 8–10 mm.

**Window resize.** The frame is a grab target — left, right, bottom and both bottom corners,
each with a turned double-arrow cursor. Pixels follow the world size at constant density, so
the client gets more buffer rather than a bigger picture of the same buffer: text keeps its
angular size and more of it fits. The opposite edge stays put.

294 → 337 tests (September).

---

## Not tested by a human yet (as of September 2026)

When this was written, everything above had tests and builds and these two had never had a finger or a thumb on them. Nothing later in this file says they have since.

- **Sidecar touch.** Discovery, opening and the `EVIOCGABS` ranges are confirmed on the real
  panel (`cargo run --example touch-probe`, as root). What is not confirmed is the quarter
  turn, and the libseat open inside a live session. The sidecar draws a dot under every
  contact, which is the fastest way to tell the two apart: **no dot at all** means the device
  never opened; **a dot that mirrors the finger along one axis** means the turn in
  `Sidecar::touch_to_layout` has a sign wrong. Those are different bugs and they look
  identical from a description.
- **Window resize.** The frame renders at the right thickness (checked with the snapshot
  renderer) and the arithmetic is tested, but no edge has been dragged.

### Games

Gamescope. The rest of what this section used to promise is built: see
`docs/input-mapper.md`. Every control is remappable per application in a Steam-style editor,
the Deck, any Bluetooth pad and the glasses' gyro and temple buttons all feed it, and the game
sees one virtual Xbox pad and nothing else. Steam runs alongside with `-nojoy`, which is what
lets a Steam game be launched at all while Spatiand owns the controller.

Games (September; a game has been run since, Stumble Guys through Steam, below and docs/input-mapper.md). Not confirmed in this file: a game played on the glasses by a person holding the Deck. Everything up to
that is checked — the layouts and the engine by 47 tests, the pad by `--ignored` against the
kernel and by asking SDL what it can see, the editor by `SPATIAND_VIEW=controller`, and the
hiding of the physical pads from Proton by rendering what Wine enumerated.

The first attempt to play one found three separate faults, none of them in the mapper: an X11
window was never given X's own input focus, so a Wine game believed it was in the background
and ignored the pad and the keyboard both; a window bigger than the X screen had a corner its
pointer could not reach; and a window's audio sink was closed by the first window of its app to
disappear, which for a game launched through Steam is the window Steam puts up while it
prepares the game. All three are fixed and measured — see [x11.md](x11.md) and the list
below — but the game itself still has to be played.

### Smaller, and genuinely optional (September; the first two since built)

- **Stereo per window**: done, as eye layouts in `spatiand_xr_v1` (`crates/spatiand-proto/protocol/spatiand-xr-v1.xml`).
- **360 video**: `spatiand-media` is on FFmpeg and each platform's decoder now (not libmpv); `Scene::set_sky` is the seam — playing a 360
  video is "swap the sky texture each frame and put the projection back afterwards".
- **`EvdevGeneric` / `NullHmd`**: the plan wanted a second backend early to prove the traits are
  not Deck-shaped. `NullHmd` exists; the generic input backend does not.
- **Curved window panels**, window persistence across sessions, per-game input profiles.

---

## Things that were true and cost time

Worth keeping, because each was invisible from the outside and none would be guessed twice.

- Smithay delivers `event.location - loc` to a client. Passing the surface-local position as
  both makes every delivered position (0, 0): motion appears to work and nothing is ever under
  the cursor.
- `Space::elements()` reorders when a window is raised, so an index into it is not an identity.
- A client texture arrives with GL's default `NEAREST_MIPMAP_LINEAR` filter. With no mipmaps
  that texture is *incomplete*, and an incomplete texture samples as opaque black — with no
  error anywhere.
- `XrealGlasses::drop` stops the IMU stream, and `hmd = open_any()` evaluates the new handle
  before dropping the old. Opening twice leaves a device that looks healthy and never sends.
- The glasses swap EDID when entering side-by-side. Nothing re-probes the connector unless
  something asks, and with no desktop running there is nobody to ask.
- MCU length fields count themselves. The controller's do not.
- One degree is about 2% of a window's height at 2.2 m. Anything sized as a fraction of
  something else needs checking in degrees before it is called a target.
- An X11 window's focus is two things: the Wayland surface XWayland draws it into, and X's own
  input focus. Giving the seat the surface does the first and silently skips the second, and
  the symptom is not "no keyboard" but "this game ignores its gamepad" — Wine decides it is in
  the background. `xdpyinfo | grep focus` is the whole diagnosis: `PointerRoot` means nobody
  set it.
- A sink belongs to a process, not to a window, and the two do not end together. Closing it
  when the first window goes takes the sound away from an app that opens a splash and then a
  window — which is every game launched through Steam.
- One sink, several windows, and the aim has to pick one of them. Size alone picked Steam's
  window over the game's, because they are the same size and the tie went to the older — so a
  game straight ahead sounded from wherever Steam was standing. Between windows that look
  alike it is now the focused one; size still wins when one window is much bigger, which is
  the case that rule was written for.
- A game mixes for the device it is shown. Offered a 7.1.4 sink, Stumble Guys mixed for twelve
  speakers and what arrived had its front-right channel silent and its music somewhere between
  the centre and the LFE — recorded off the sink's own monitor, so that was the game's own mix
  before anything here touched it. A window's sink is now as wide as the application can use
  well: two channels for a game, the full layout for something playing a mix it did not make.
- Steam tells every game it launches which controllers Steam Input handles — several hundred
  ids, every real pad among them — and Proton believes it. A virtual pad wearing a real
  controller's identity is therefore invisible to the game; wearing Steam's own virtual gamepad
  identity, `winedevice.exe` opens it within seconds. Same device, same buttons, different name.
- A PipeWire buffer is as big as the largest quantum it was negotiated against, not as big as
  the quantum in force. `Buffer::requested()` is how many frames the graph actually wants this
  cycle, and filling the buffer instead drains the queue faster than the app fills it.
- `/proc/<pid>/environ` is *empty*, not missing, for a process that has been started and has
  not finished starting. Anything that identifies a process by its environment has to be able
  to wait.
- Steam's container shares this machine's process numbering (one `NSpid`, the initial
  namespace) and passes `PULSE_SINK` and `PIPEWIRE_PROPS` through untouched. Both were worth
  measuring before believing: they are what ties a game's window and its sound back to us.
- **Build in the `holo` distrobox, not `spatiand`.** Both were made from `archlinux:latest`,
  but at different times, and that tag moves: `holo` has glibc 2.41, `spatiand` has 2.44, and
  SteamOS has 2.41. A binary from the newer box builds and links perfectly and then dies at
  the first instruction with `GLIBC_2.43 not found`. Because spatial mode replaces the
  session, "dies before printing anything" looks like a black screen that never comes back —
  not like a build error. `tools/setup-buildbox.sh` now checks the two glibcs instead of
  printing them, and `go-to-spatiand.sh` runs `ldd` before switching sessions, so the failure
  arrives as a dialog rather than as a dark room.
- **The glibc floor is set by the build container, not by anything in this repo.** The only
  symbols above 2.35 are `pidfd_spawnp` and `pidfd_getpid` at 2.39, which Rust's `std` uses
  when the glibc it was *built against* offers them and silently does without when it does
  not. So building in an older box lowers the floor with no code change.
- **`podman unshare` is needed to clean `target/`.** The other box ran with a different user
  namespace, so some of `target/` ended up owned by uid 100000 and `deck` could not write to
  it — cargo reports that as a bare `Permission denied` on a fingerprint file. `rm -rf` will
  not shift it either; `podman unshare rm -rf target` will.
- Rotating a basis by reusing the axis you just rotated is not a rotation, it is a skew. Both
  new axes have to come from the old pair.
