# Spatiand on the XREAL Beam Pro

Can spatiand take the place of Nebula ("My Glass") on the Beam Pro, the way it takes the place
of SteamOS's desktop and game modes on the Deck? The constraint is **no root, ever**: an
ordinary app, plus shell (ADB) privilege where the app alone cannot do something.

Device: Beam Pro X4000, build `X4000_X502_260518_ROW`, Android 14, Snapdragon `parrot`.
Glasses: XREAL Air `0x3318:0x0424`. Checked 2026-09-26. The spike is `tools/beam-spike/`
(`build.sh` needs only the SDK's build-tools, no Gradle).

---

## How Nebula owns the glasses

This comes from decompiling Nebula 2.2.1 and the framework's own `services.jar`. **[verified]**

- **Nebula is an app, not a platform.** `com.xreal.evapro.nebula` runs as uid 1000 (system).
  - Its renderer is an ordinary activity started on the glasses' display. That display
    appears as `HDMI Screen`, category PRESENTATION, with PnP id `MRG`.
  - It shows Android apps on virtual displays. `LaunchManager.createVirtualDisplay` uses
    flags 1485 (PUBLIC, SECURE, OWN_CONTENT_ONLY, SUPPORTS_TOUCH, ROTATES_WITH_CONTENT,
    DESTROY_CONTENT_ON_REMOVAL, TRUSTED), followed by `setLaunchDisplayId`, with input
    delivered by `injectInputEvent`.
  - Its video player is inside Nebula itself, which is why it can switch 2D/3D.
- **The framework hands it the glasses, whatever else is installed.** XREAL's `UsbHostManager`
  matches `xreal_vids` (with `persist.sys.lc_default_xreal_usbhost`, true by default) and
  starts Nebula's `SplashActivity` as a fixed handler (`deviceAttachedForFixedHandler`).
  Android never asks which app should have the glasses, so there is no "Always" to tick. With
  Nebula disabled the start fails quietly (result -92) and nobody is asked at all. The
  `USB_DEVICE_ATTACHED` *broadcast* still goes to every app, before that start.
- **The "static placeholder" in [xreal-air.md §8](xreal-air.md) is a framework window.**
  - When an `MRG` display is added, `DisplayManagerService` sets
    `Settings.System xreal_priview_show=1`. `PhoneWindowManager.showPresent()` then shows an
    `ArLauncherPresentation` (the NebulaOS jpeg) over the display.
  - `settings put system xreal_preview_update stop` dismisses it.
  - It comes back on **every** display add, including the re-add caused by a 2D/3D switch.
- `live_app_xreal` / `live_app_thridpart` (Settings.System) only feed the OomAdjuster's
  keep-alive whitelist. They do not decide what may appear on the glasses.

## What the shell user may do

`dumpsys package com.android.shell` shows these as granted: `ADD_TRUSTED_DISPLAY`,
`INJECT_EVENTS`, `CAPTURE_VIDEO_OUTPUT`, `MANAGE_USB`, `INTERNAL_SYSTEM_WINDOW`,
`WRITE_SECURE_SETTINGS`, `ADD_ALWAYS_UNLOCKED_DISPLAY`, `MANAGE_ACTIVITY_TASKS`,
`START_ACTIVITIES_FROM_BACKGROUND`. **[verified]**

**Not granted: `CAPTURE_SECURE_VIDEO_OUTPUT`.** A SECURE virtual display is refused with
`SecurityException: Requires CAPTURE_SECURE_VIDEO_OUTPUT`. So protected apps (DRM video,
`FLAG_SECURE` windows) render black inside the sphere. Only a system app can avoid that. The
way around it is to launch such an app directly on the glasses display, flat, where nothing
has to be captured.

## Phase 0 results — 2026-09-26

Nebula was disabled for these checks with `pm disable-user --user 0 com.xreal.evapro.nebula`.
`pm enable com.xreal.evapro.nebula` restores it.

| Check | Result |
|---|---|
| (a) An ordinary app's `Presentation` on the glasses | **Pass.** After the placeholder was dismissed, `screencap` of the physical display shows the spike's pattern. It renders at 60 fps, although the display advertises 90 Hz at 1920×1080. |
| (b) 2D → side-by-side 3D from an app | **Pass.** `W_DISP_MODE 0x3` on interface 4 made the display re-add as 3840×1080 @ 60, with a new display id. The placeholder returns, so it must be dismissed again and the Presentation re-shown on the new display. |
| (c) IMU through `UsbManager` | **Pass.** It needs one USB permission prompt. Interface 3 was force-claimed and gave 890–999 Hz, \|a\| = 1.008 g, \|m\| = 0.36 G, and it kept streaming through the mode switch. |
| (c′) Axes | **Confirmed**, by rate peaks per axis in a buddy's roll/nod/turn test: yaw = sensor Z, pitch = sensor X, roll = sensor Y, with peaks of 100–220 deg/s on the axis moved. That is `AxisMap::XREAL_AIR`, the same map the Deck uses. Still-head bias at the time was (+0.57, −0.84, −0.75) deg/s. Roll is never pure; it shows up partly on X as well. |
| (d) Another app on a shell-created virtual display | **Pass, without SECURE.** The shell process (`app_process`) created a TRUSTED display. `am start --display` put vibrefy on it as the top resumed activity, and `input -d` swipes made it redraw. The `ImageReader` counted 17 fps while it drew and 0 while it was idle. |
| (e) GPU cost of several windows plus a decode | Not yet measured. |

To reproduce, with the glasses plugged in:

```sh
tools/beam-spike/build.sh && adb install -r tools/beam-spike/spike.apk
adb shell pm disable-user --user 0 com.xreal.evapro.nebula
adb shell settings put system xreal_preview_update stop
adb shell am start -n id.prasetya.spatiand.spike/.Main --es cmd show
adb shell am start -n id.prasetya.spatiand.spike/.Main --es cmd imu      # tap Allow on the Beam Pro
adb shell am start -n id.prasetya.spatiand.spike/.Main --es cmd mode --ei mode 3
adb logcat -s spike
```

## Taking the glasses from Nebula, once — verified 2026-09-26

`android/setup.sh`, run from a computer with adb, with the glasses plugged in. Each of its
steps survives reboots and may be run again; steps 4 ("All files access") and 5 (Android's
limit on child processes off) came on 2026-10-14, after the owner's phone was set up, and
never reached it. Since 2026-11-09 the app asks for 2, 4 and 5 itself where they are missing,
once each, on Android's own pages (`MainActivity.askForAccess`): Android has no question an
app may ask for them.

1. **Nebula disabled** (`pm disable-user`). While it is enabled, the fixed handler gives it
   the glasses on every plug-in. `android/setup.sh nebula` gives them back.
   - Since 2026-12-01 the app does this itself for a phone set up with the package alone and
     no computer: while Nebula is enabled its screen has a button, "Give the glasses to
     Spatiand" (`AdbStarter.askToTakeGlasses`), which says what it will do and then runs the
     same `pm disable-user` through Spatiand's own pairing with Wireless debugging, and step 3
     with it where the glasses are plugged in; step 3 is also run whenever the helper starts.
     Android's Settings (Apps, Nebula, Enable) gives the glasses back. Pressed on the owner's phone on 2026-12-01, with Nebula switched on for it and no glasses
     plugged in: the button was there, its dialog said the above, and "Switch Nebula off" left
     Nebula disabled and the button gone. Not tried: with the glasses plugged in (the lasting USB
     permission by this way), and from a phone not yet paired.
2. **"Display over other apps"** for Spatiand (`appops set … SYSTEM_ALERT_WINDOW allow`).
   - Its picture is a `TYPE_APPLICATION_OVERLAY` window on the glasses' display, which sits
     above the NebulaOS placeholder, so the placeholder needs no shell to dismiss.
   - The window must not be `FLAG_NOT_TOUCHABLE`, or Android caps it at alpha 0.8 and the
     placeholder shows through.
   - The permission also lets the app start its activity from the background.
3. **A persistent USB permission.**
   - `Setup.java` runs as the shell through `app_process` and calls
     `IUsbManager.setDevicePersistentPermission` (shell holds `MANAGE_USB`).
   - `dumpsys usb` then lists `uid_permission … is_granted=true` for the glasses' serial.

After that, plugging in opens Spatiand. `Plugged.java` receives the attach broadcast, starts
the activity (`BAL_ALLOW_SAW_PERMISSION`), and the activity takes the USB with no question.
This works whether or not the app is running.

The one exception is a **force-stopped** app. Android sends no broadcasts to one until it
has been opened by hand once.

## The Deck's session on the Beam Pro — running 2026-09-27

The app runs **the Deck's compositor itself**. `crates/spatiand-android` compiles
`crates/spatiand/src`'s own modules by path, so the room is the Deck's:
- the windows have the same frames and title bars, and are moved, resized and pushed away the
  same way;
- the HUD, launcher, menus and on-screen keyboard are the same.

Only what the Deck gets from its hardware is Android's (`crates/spatiand-android/src/android/`):

| on the Deck | on the Beam Pro |
|---|---|
| DRM scanout | smithay's `GlesRenderer` drawing straight into the glasses' `ANativeWindow` (`backend.rs`, adapted from `backend_drm.rs`) |
| the Deck's controller | the phone, made into the Deck's controller state (`phone.rs`) |
| hidraw | the glasses' usbfs descriptor |
| the sidecar panel | the phone's touch area: the pad and nothing drawn on it (`panel.rs`); the monitors were under the thumb for a day and taken out at the owner's word (2026-09-27), and what fed them went with them |
| an application's dmabuf | an Android hardware buffer sent as one: the plane's file a socket the buffer went through, Spatiand's own modifier, each frame's fence down that socket (`android/eglshim`). SpatiMesh's Chromium and Spatiand's own applications (`spatiand-app`'s `gl/android.rs`) both hand their frames over so |
| VAAPI dmabufs | MediaCodec into `AHardwareBuffer`s; a placeholder shm buffer carries a token, and the compositor draws the decoder's picture in its place (`spatiand_video::android`, `remote_video.rs`) |
| PipeWire sinks | the same `Binaural` renderer and measured head, on AAudio (`spatiand_audio`'s `server_android.rs`) |

**The phone as a controller:**
- The **touch area** is the left pad: one finger scrolls, a pinch zooms the window pointed at.
- Clicks:
  - **tap:** click;
  - **tap then hold:** hold the click, to drag a title bar or select, with finger movement setting a dragged window's distance;
  - **long press:** right click.
- **Where the phone points** is the right pad. It is aimed at the world, not the head, through
  `spatiand_render::ray::pad_for_direction`. Recentring aims it where the head faces.
- Buttons:
  - the **orange key** is STEAM (the framework rebroadcasts it as `XREAL.switchMode.down/up`);
  - the on-screen **⋯** and **B** are the Deck's;
  - **⌨** brings up Android's keyboard, which types into the focused window;
  - **◎** recentres.
- At the top, the sound output picker chooses where the placed sound plays.

**What Android needed** (all built from upstream source by scripts in `android/`, pinned):
- `xkbcommon/`: libxkbcommon and the keyboard layouts, since smithay's keyboard needs them.
- `eglshim/`: a `libEGL.so.1` that is Android's `libEGL.so`, since smithay opens EGL by the
  Linux name. The display itself is opened with `eglGetDisplay` and adopted with
  `EGLDisplay::from_raw`: Android returns an unusable display from
  `eglGetPlatformDisplayEXT`.
- `mysofa/`: libmysofa and the MIT KEMAR dataset (558 taps, the head SteamOS installs).
- Fonts come from `/system/fonts`, which fontdb does not search on Android.

**Measured on the device:**
- 59–60 fps at 3840×1080 stereo, with GPU about 50%.
- Remote windows from a host arrive with their Deck title bars and pictures, and come back
  on reconnect.
- The measured head loads.

**Not yet:**
- The microphone to a host (the input picker is for show).
- The Deck's own `crates/spatiand` changes (cfg gates only) have **not been compiled on the
  Deck**.

## Android's own apps in the room — 2026-11-09

The phone's apps are in the room's launcher, with their icons, and each opens in a window of
its own, framed and moved like any other. What it takes:

- **Spatiand's shell helper** (`ShellHelper.java`, in the APK, run by `app_process` as the
  shell user) does what only the shell may:
  - a display per app: TRUSTED and OWN_FOCUS, in the phone's own power group, drawing into a
    surface the room hands it;
  - the app started there (`IActivityManager.startActivityAsUser` with a launch display);
  - the room's pointer and keys injected there, as a mouse (`SOURCE_MOUSE`) and a keyboard;
  - the app's sound taken off the speakers (an `AudioPolicy` loopback mix of its uid) and
    piped to the room, which places it at the window like a host's.
  An app's display is awake while the phone's screen is, which Spatiand keeps on while in use,
  and so is locked with the phone: a locked phone shows "Unlock your device to continue" in an
  app's window, as its lock covers the room too. A power group of its own (OWN_DISPLAY_GROUP,
  which ALWAYS_UNLOCKED needs) slept with the phone and never woke: nothing the shell may call
  -- user activity on that display, a wake key, a screen wake lock on it with
  ACQUIRE_CAUSES_WAKEUP -- woke or held it, so the app would have stayed dark.
  It hands the app its Binder through `ShellProvider` (a content provider only the shell is
  answered by) and answers no uid but the app's. Since 2026-12-09 it hands it only to the
  provider of Spatiand's package from the very APK it was started from, with the uid Android
  gives that APK (not one the reply names), and goes when that APK is gone: it outlives
  Spatiand's removal, and any app installed after could otherwise claim the authority and be
  given the shell's hands. One runs at a time.
- **The room** (`crates/spatiand-android/src/android/apps.rs`) makes each window through the
  same in-process Wayland client as a host's windows (`crate::remote::client`), the way the
  Mac shows its own apps. The display draws into an `AImageReader`; its newest buffer reaches
  the compositor through the window's placeholder token, as a decoded host picture does. A
  resize gives the display a new reader of the new size. A window put away in the room
  (told `suspended`, as every window is: `Spatiand::tell_away`) has its display draw into a
  reader of 16 by 16 pixels that nobody takes until it is back, and into its own again then
  (`apps::put_away`, 2026-12-24); the app runs on, its sound too. Until then Android composed
  every picture of a window put away at its full size, for nobody. App ids are
  `remote.android.<package>`, so title bar icons, controller layouts and sound slots key on
  them as for a host.
- **Started by Spatiand itself** (`AdbStarter.java`, `crates/spatiand-adb`), as Shizuku starts
  itself, so no other app is needed:
  - once, the buddy pairs Spatiand with Wireless debugging: Developer options → Wireless
    debugging → "Pair device with pairing code", and the six digits typed into Spatiand's
    notification (Settings closes the code the moment it is left). Spatiand appears under
    "Paired devices" as `Spatiand`;
  - then, whenever the helper is missing and Wireless debugging is on, Spatiand connects to
    the phone's own adbd with that key and starts the helper. Asked from the launcher, the app
    opens once the helper has come.
  - `crates/spatiand-adb` is adb's pairing (TLS 1.3, exported keying material, BoringSSL's
    SPAKE2, HKDF, AES-GCM, `PeerInfo`) and its TLS transport with the `exec:` service. Its
    SPAKE2 is BoringSSL's own since 2026-12-29, as adbd's is; the one written out here before it is kept
    for the tests, which hold the two against each other in both roles, and its public key against adb's own
    `adbkey.pub` (`matches_adbs_own`).
- **Text no key makes** -- an emoji, CJK, anything Android's virtual keyboard has no key for --
  is committed into the app's text field by **Spatiand's own input method** (`RoomInput.java`,
  since 2026-12-09); everything else is typed as keys by the helper, as before.
  - *What it is:* an `InputMethodService` in the APK with no keyboard of its own (no input view,
    no full-screen editor, never shown on any screen: the room has the on-screen keyboard), no
    settings and no subtypes, kept out of the input method picker. It only commits what the
    room typed, plainly (`commitText`, never composing); a line's end is the field's own action
    (Search, Send, Done) where it has one, else Enter. It logs how many characters, never what.
  - *When it is selected:* only when the room types such text into one of the phone's apps that
    has the room's keyboard. The app asks the helper (`IME_ON`), which, as the shell, makes that
    app's display the focused one (`IActivityTaskManager.focusTopTask`: Android gives an input
    method only the focused window of the focused display), keeps the buddy's own method, its
    subtype and whether Spatiand's was enabled in `/data/local/tmp/spatiand-ime-before`, and
    writes `enabled_input_methods` and `default_input_method` through the settings provider, as
    the Settings app selects one. No command is run for it.
  - *How text reaches it:* the room's `Input::Text` → JNI `Shell.appText` → `RoomInput`, in the
    same process. It waits there, with the keys typed after it, until Android hands the method
    the app's field (`onStartInput`) and the helper confirms that field is on the room's display
    (`IME_TARGET`: that display is the focused one and the field's package has an activity on it);
    then it is committed, keys in their places. Text never goes into a field on the phone's own
    screen. If the method cannot be selected (no helper, or one older than version 6), or nothing
    took the text within two seconds -- looked at when the next thing is typed, the keyboard moves
    or the window closes, never on a clock -- it goes to the helper's keys, which count and leave
    out what no key makes.
  - *When the buddy's own is given back:* as soon as the room's keyboard leaves that app (to
    another window or none), its window closes, the app's process ends or is new, the helper is
    told to go, or a field of another app is given to the method with nothing waiting (the buddy
    typing on the phone's own screen). A helper that died with it selected leaves the record, and
    the next helper gives the buddy's back at its start; with no helper at all, the method
    switches back by itself (`switchToPreviousInputMethod`) the first time a field is given to it
    that the room did not ask for. Spatiand's is taken off the enabled methods again unless the
    buddy had enabled it himself.
  - *What it never does:* stay selected while the room is not typing into an app, show a
    keyboard on the phone's screen or the glasses, read a field's text, or log what is typed.
  - *To try it with no glasses:* `content call --uri content://id.prasetya.spatiand.shell
    --method type --arg 'text'` types into the newest app's window as the room does (each
    character as one with no key of the room's layout, a line's end as Enter);
    `settings get secure default_input_method` shows which method is selected.
- **An app that hides its picture** (a `FLAG_SECURE` window: banking apps, Authy, incognito
  tabs) is black in the room: only a SECURE display shows it, and only system apps may make
  one. The helper reads the windows' flags whenever Android says the tasks changed (and once a
  second after the last change, when the new window has drawn) and the room puts a note in the
  window's place with one button, "Show it on the glasses, flat": the room lets go of the
  glasses, they go mono, and the app is moved onto their display, where XREAL's placeholder is
  taken down (`xreal_preview_update`). The phone's touch area is then its touchscreen, B its
  Back, and ⋯ gives the glasses back to the room. DRM video (a secure layer, not a secure
  window) is not seen by this yet.

**The helper lives as long as adbd does.** Android stops everything adbd started when adbd
stops: at a reboot, and when Wireless debugging goes off while USB debugging is off — which
Android does by itself when the phone leaves its Wi-Fi network, as it did on 2026-11-09 with
the phone locked and dozing. The shell cannot move out of adbd's cgroup (`/uid_0/pid_<adbd>`;
`/sys/fs/cgroup/cgroup.procs` is system's), so this cannot be avoided without root. Spatiand
starts the helper again whenever it is needed and Wireless debugging is on; with "Do that by
itself" (a notification after the first start) the helper grants Spatiand
`WRITE_SECURE_SETTINGS`, and Spatiand turns Wireless debugging on itself.

**Kept as Android plays them:** the sound of apps with the system's uid (Settings: taking it
would take every sound the system makes). Since 2026-12-11 everything else an app plays is taken,
whatever its usage or capture policy (below, "An Android app's sound reaches the room").

**Testing with no glasses:** `tools/beam-stand-in/run.sh start` (its display has a power group
of its own: it sleeps with the phone's screen and does not wake again, and Android then freezes
Spatiand as hidden -- keep the phone's screen on from before it starts, or make it again); the
apps themselves need the phone unlocked; `tools/beam-shell/run.sh start` starts the helper over adb;
with Spatiand open, `content call --uri content://id.prasetya.spatiand.shell --method open
--arg pkg/activity` opens an app in the room, and `--method tap --arg x,y` clicks in the newest
app's window through the room's own input path, and `--method window --arg menu` (then `'row
N'`, `mark`, `back`) does what a press on the bar's `⋯`, a row of its menu and the mark do, for
the window in use, there being no pointer without glasses (the provider answers the shell user alone;
these were extras on MainActivity's intent until 2026-11-12, which any app could send).

## The room as on the Deck and the Mac — 2026-11-17

The owner, 2026-11-17: "all features should be uniform on all platforms". What the Deck and the
Mac had and the Beam Pro lacked, now with the same core code behind it and Android only in the
platform layer:

| Feature | Core (shared, tested) | Android's layer |
|---|---|---|
| Clipboard joined to the room's | `remote/local_board.rs`: the Mac's `ClipboardSync` rules (text eager to 256 KiB, PNG fetched up to 8 MiB, no echo) | `android/clipboard.rs` as a `LocalClipboard` peer named `android`; `PhoneClipboard.java` reads Android's clipboard when told it may have changed (its description's timestamp tells whether it has): by Android's clip-changed listener while Spatiand has the focus, on gaining the focus, and by the helper's own listener otherwise (`TOLD_CLIP`, since 2026-12-09; it looked every 0.4 s before); without the focus it reads through the helper (`CLIP_STAMP`, `CLIP_TEXT`: the shell may read in the background; text only, as a picture's address is granted to whoever reads it); a clip marked sensitive is said to be there and read only when something pastes it (`CLIP_SECRET`, `CLIP_SECRET_TEXT`, helper version 9, 2026-12-28); a picture put there is a file of the app's cache handed out by `OpenFiles` |
| "Leave Spatiand" | the HUD row, as before | the glasses let go of (back to 2D), then `MainActivity.leave`: the task removed and the process ended, taking the phone's apps' displays (the helper lets go of them) and Spatiand's own apps with it; the next start is a new session |
| The phone's name | `system::machine_name`, with `DEVICE_NAME` where the host name is "localhost" | `Native.deviceName`: Settings' device name, else `Build.MODEL` |
| Notifications on the card | `notices.rs`, the one card of all three (the Deck's D-Bus server `notifications.rs` and the Mac's banners use it too): once per notification, app then title and text (markup out, lines cut), 8 s here, pressed opens it; under SpatiKey's, dictation's, the assistant's and the install card | `Notices.java`, a notification listener the buddy allows once (a button and a question on the phone's screen); not Spatiand's own, ongoing, group summaries, silent (below `IMPORTANCE_DEFAULT`) or held back by Do Not Disturb; bound only while the room runs. Pressed: the notification's own intent sent by the helper onto a display of the room's (`SEND_INTENT`), in its app's window |
| Bluetooth page | `bluetooth.rs`'s one page behind an `Adapter`: BlueZ on the Deck, IOBluetooth on the Mac (`mac/bluetooth.rs`), the phone's here; actions judged and worded alike (`worked`, `words`) | `Radios.java` lists paired devices and which are connected (BLUETOOTH_CONNECT, asked on the phone); connect, disconnect, forget and on/off by the helper (`BLUETOOTH`: `BluetoothDevice.connect/disconnect/removeBond`, `cmd bluetooth_manager`), which Android keeps for the system; "Add a device" is Android's Bluetooth page as a window in the room, as the Deck opens its desktop's wizard |
| Wi-Fi row | the HUD row, as on the Deck | Android's Wi-Fi page as a window in the room, as the Deck's is its desktop's panel |
| Sound devices in the glasses | the HUD's list, as the Mac's | the phone's pickers' list and choice, kept in step both ways (`Native.audioDevices`, `Shell.chooseAudio`), refilled when a device comes or goes |

**What Android forbids an app, and so is the helper's or Android's own page:** reading the
clipboard without the focus; connecting or disconnecting a paired device, forgetting one,
switching Bluetooth; joining a Wi-Fi network (an app may only suggest one), switching Wi-Fi;
pairing a new device without Android's own pairing dialog. With no helper, the Bluetooth page
lists but says the helper is starting; the Wi-Fi and pairing pages, as all of the phone's apps,
open once it has come.

**The owner grants once:** notification access (Settings → Notification read, reply & control →
Spatiand), and Bluetooth for Spatiand (the question on the phone's screen the first time the
Bluetooth page opens, as for Web Bluetooth).

## Consequences for the design

- **Without shell privilege**, one app gets the sphere, head tracking and remote Linux apps:
  it owns the glasses display (Presentation) and the glasses' USB.
- **Shell privilege is needed only for** hosting other Android apps (TRUSTED virtual
  displays), injecting input into them and toggling Nebula. The placeholder is drawn
  over instead (above).
  Android revokes it at every reboot. Spatiand gets it back on the device itself through
  Wireless debugging (above), which Android enables only while connected to Wi-Fi.

## 2026-11-17 and 11-18: what changed on the phone, and what was not run on it

The Beam Pro was off the network on the night of 2026-11-18 (Tailscale offline, no adb), so these
are checked by `cargo ndk check` and tests, not seen on the device:

* **Spatiand's own applications hand the room their frames without a copy** (76b3d10): the texture
  a window is drawn into is an Android hardware buffer, sent through `zwp_linux_dmabuf_v1` as
  SpatiMesh's Chromium's frames are (see the table above), with each frame's fence down the same
  socket; when the room has not offered the modifier or a buffer cannot be had, the picture is read
  back and sent as `wl_shm` as before, said once in the log, and `SPATIAND_APP_COPY=1` asks for
  that. It compiled and was not run on a phone when it was written.
  Run on the Beam Pro later the same day (2026-11-18, stand-in display, no glasses): SpatiShelf, SpatiQuill and SpatiReel each logged that their pictures go as hardware buffers and drew rightly; SpatiReel playing a 1080p60 H.264 film for 40 s, against the same build with `SPATIAND_APP_COPY=1`: the room at 60 frames a second where the copy gave about 52, SpatiReel 45 % of a core where it took 70 %, the room 65 % where it took 94 %, SpatiReel's memory 85 MB where it was 140 MB; file descriptors and memory flat over 90 s and after three open-and-close rounds. Not run: a resize, the glasses, and SpatiPal, SpatiKey and SpatiLoupe on the phone.
* **The waiting screen** says what the Deck's says, from the same code (`waiting.rs`,
  `phone_message`, with the glasses this build knows from `spatiand-hmd`'s `devices.toml`); after
  glasses have been in the session an unplug says "Glasses disconnected / Your windows are still
  open" (b5ad215).
* **The network bytes fed to nothing are gone** (1aa5516): the Deck's monitors were taken from the
  phone's touch area on 2026-09-27 at the owner's word and a feed to them had come back; `Native.traffic`
  and `ANDROID_TRAFFIC` are removed. Showing them again would undo that request.
* **Leaving Spatiand with a recording going** finishes its file first (up to 4 s before the
  process is killed); a recording that fails (storage full) is finished as far as it got and the
  room says why; a MediaCodec error is an error (40137a9, b99f984, b690169).
* **The status pill's bolt** shows whenever the battery is on power, not only while charge goes in
  (f1829d3). **A password copied** on the phone stays there; one copied in the room is put on it
  marked sensitive (d701ba7). **Steadiness** and the press that goes down where the pointer rested
  apply here as on the Deck (docs/state.md). SpatiKey holds the vault on a phone with a strong
  fingerprint or face (docs/spatikey.md); the Beam Pro has no sensor, so it stays a forwarder.

## 2026-12-09: the Android hunt's fixes — compiled, not yet tried on the phone

A read-only hunt of the Android side found these; each fix is compiled (`cargo ndk check`, javac,
and the debug APK built with `android/build.sh`) and **none has been run on the Beam Pro yet**
(no adb, by instruction). Commits 443bee0f, 04076c5f, 2f746e9b.

* **The helper hands itself only to its own Spatiand** (above, helper version 5). An update makes
  Spatiand run from another APK: the old helper finds its APK gone (since 12-11 told by a watch on the
  APK's file and when the app's processes end; before, checked at each of its rounds)
  or the provider's `sourceDir` not its own, tells the provider `replace` -- nothing of the helper
  in it -- and goes; the updated app starts a helper from its own APK (`Shell.replaceHelper`, as
  the old helper's `attach` and `go` did before). Removed and not installed again: it just goes.
* **"Do that by itself"** is kept only once `WRITE_SECURE_SETTINGS` is held: the helper is started
  first if it has gone since the notification, the grant is off the main thread, a helper started
  later grants it when it was wished and is missing, and the offer is shown while Spatiand may not
  turn Wireless debugging on (it was saved before a grant that could fail silently, and never
  offered again).
* **Typed characters reach the phone's apps**: a spare-key character (`Input::Text`) goes to the
  helper's text call, which types it with the keys of Android's virtual keyboard, or as an
  accent's dead key and its letter. Emoji, CJK and the like, which no key makes, are committed by
  Spatiand's own input method, selected only while it is needed (above, "Text no key makes";
  helper version 6). € is one of those: Android's virtual keyboard map has no key for it (seen on
  the phone, 2026-12-09), so it goes through the input method; é goes as the acute accent's dead key
  and e. The helper logs only how many characters it could not type, no longer the text.
* **An app's sound after a failed take**: the AudioPolicy is let go of on any failure after it was
  registered, and one that finishes after the app's five-second wait is let go of when it does
  (the app was mute until the helper ended).
* **A window that fails after its display was made** closes the display and the app on it.
* **Glasses plugged in with Spatiand running** are opened once: `takeGlasses` leaves glasses it
  has open under the same USB name alone (the receiver, `Plugged` and the activity's own intent
  filter each opened them anew, and the room set them up again).
* **The sound-device callback** is unregistered in `onDestroy`.
* **No timers where an event will do** (the owner's rule of 2026-12-08): the apps' windows
  thread sleeps in `poll` on its Wayland connection and a wake socket (it looked every 3 ms for
  as long as Spatiand ran); the buzzer waits without a limit (it woke every second); a game's
  rumble is waited for by a thread of its own (it was asked for every 30 ms on the UI thread);
  the phone's screen is redrawn when the status line changes or a recording is finished
  (`Shell.screenChanged`; it was every second -- the line with the frame rate still changes every
  five seconds while glasses are on); the clipboard as in the table above.
  The helper's own two loops, `keepAttached` (every 1.5 s, read `/proc`) and `watchDisplays`
  (every second while a display existed, `dumpsys window` every two), went to events on 12-11
  (below).

To try on the phone: an update over a running helper and an uninstall with one running
(`logcat -s spatiand-shell`: "going", then a new helper attached after the update); "Do that by
itself" with the helper gone; é and € typed into an Android app's text field; glasses plugged in
with Spatiand open (one "glasses on USB", one start of the glasses in the log); copying both ways,
Spatiand focused and not; a game's rumble on a pad; the status line and a recording published;
an app's sound after a failed take.

**Seen on the phone, 2026-12-09 evening** (debug build of these commits, locked phone, stand-in
rig, typed with ShellProvider's `type`): an update over a running helper -- version 4 and version
6 alike -- had the old one go and the updated app start and attach a new one without a tap (once
the app's first start of it "was started but has not answered", the 11-09 trap; the next start
worked). Spatiand's input method was selected on the first emoji, CJK character or € typed into
an app's window (the buddy's Gboard, its subtype and the enabled list kept, the record readable by
the shell alone), with nothing shown on the phone's screen (`mInputShown=false`, the method's
window invisible), and the buddy's own was back, the settings exactly as before, when the room's
keyboard moved to another app's window, when the window closed (its app stopped), when the app's
process was killed, and when the helper was killed and a new one started. No typed text in logcat
or the helper's log. **Not seen:** the text arriving in a field -- a locked phone covers every
app's display with its lock, and the phone stayed locked; with it unlocked: open Settings in the
room, click its search field (`--method tap`), `--method type --arg 'héllo € 日本語 😂👍🏽'` and
a line's end, and read the field back with `uiautomator dump --display <id>`.

## 2026-12-11: the helper is told, not looking; its own start no longer lost

**What the shell may register** (tried on the Beam Pro, Android 14, through the helper's hidden-API
reflection, as `app_process` runs it): `IActivityManager.registerProcessObserver`,
`registerUidObserver` and `registerUidObserverForUids` (one uid alone), and
`IActivityTaskManager.registerTaskStackListener` -- all accepted, and their calls arrive. Android 14
has no `onProcessStarted` in IProcessObserver (only foreground activities, foreground services and
death), so a process started for a service is not seen there; a uid observer's
`onUidStateChanged` is. The callback interfaces are hidden, so the helper answers them with a plain
Binder that names itself as one (`ShellHelper.Listener`), the calls' numbers read from the
interface's own Stub. `IPackageManager.getPackageUid` gives the app's uid without starting it.

**What replaced the two loops** (helper version 7):

- *Attaching* (`keepAttached`, every 1.5 s every process's `/proc/*/cmdline`): a uid observer for
  Spatiand's uid alone, told of each change of its process state and of its going; on any state
  but NONEXISTENT the helper attaches unless the app it has is alive (a failed attach -- a frozen
  app -- is tried again at its next change, as when it thaws). Its death is the `linkToDeath` as
  before. The APK check (the hunt's finding 1) runs when the uid's processes end and when the APK's
  file is unlinked (a `FileObserver` on it: ATTRIB, as the helper keeps the file open). One thread
  (`events`, a Looper) does what the events ask, in turn.
- *Displays* (`watchDisplays`, every second while a display existed, `dumpsys window windows` every
  two): a task stack listener, registered with the first display and taken away with the last.
  Task made, removed, moved (front, back, another display), focused, its activities or
  description changed: the displays are looked at at once (task counts, and the dumpsys for
  FLAG_SECURE), and once more a second after the last change of a burst, since a task's change
  comes before its new window has drawn and nothing says when it has. An app lent to the glasses
  and brought back is looked at when it comes back. **Accepted:** a window that turns FLAG_SECURE
  inside one activity with no task change is not noticed until the next change; Android draws it
  black on our display meanwhile, so nothing is shown that should not be -- only the note and its
  "Show it on the glasses, flat" come late.

**"Started but has not answered" -- the cause.** The app starts the helper over adb's `exec:`
service with `setsid app_process ... &`. sh starts that in the background and ends at once; the
command's process group is then sent SIGHUP, and the background child, not yet past its
redirections or `setsid`, died with it -- no process, the log not even emptied, nothing in any
log. Shown on the phone, idle: 15 background starts of a test command over `exec:` from the
computer, 12 died; the same with `trap '' HUP;` first, 15 of 15 lived. A busy phone (just after an
install) only widens the window; on 11-09 and 12-11 it was the same empty log. The by-hand
`tools/beam-stand-in` start never had it: it uses `nohup`. **Fix:** `trap '' HUP;` before the
command (AdbStarter, and `tools/beam-shell/run.sh`); the app waits for the attach itself
(`Shell.awaitReady`, woken by `Shell.attached`, up to 15 s) instead of looking every 150 ms for 7.5 s.

Two more found while installing over a running helper:

- The old helper's own attach during an install (its APK unlinked) starts the updated app's
  process before the install has finished; its provider times out (10 s, "timeout publishing
  content providers"), and the helper took that for a removal and went -- with nothing left to start
  the updated app's helper (seen with an incremental install: no helper for minutes). Now an APK
  gone with the package still installed is an update: the helper waits, and Android's
  `MY_PACKAGE_REPLACED` (`AdbStarter.Updated`, a receiver Android alone sends it to) starts the
  updated app, which starts a helper from its own APK; the old one, told of that start by its uid
  observer, says `replace` and goes, or is told to go through the lock.
- A start just after an update had adbd fail the TLS handshake once ("Handshake failed ... invalid
  library"), the key still paired (the next start a minute later worked), and the app took it as
  the pairing forgotten and cleared it: the buddy would have had to pair again. A refused key is
  now tried once more a second later before the pairing is called forgotten (it failed once
  again at the next update's start, and the second try went through).
- The app's first call after an attach (its clipboard's stamp) was refused ("refused a call from
  uid 10382"): the uid answered was set only after the provider's reply. Set before it now.

**Seen on the phone** (debug build of these commits, locked and dozing, installed from deepmagpie
with `adb install -r --no-incremental` over a running, attached helper): three installs in a row
(08:42, 08:45, 08:49), each time the old helper said "being updated", then "runs from ... now",
and went; Android started the updated app for `MY_PACKAGE_REPLACED`, which started a helper that
attached 1 to 3 s after the install ended, with no tap. The app's own start after a
force-stop and `am start` attached at once (08:21, 08:37). An app on a display in the room (the
stand-in rig, Calculator): Android removed its task 5.5 s after a force-stop
(`wm_task_removed`), and the helper said "no app left" 84 ms after that.

The helper's CPU time and context switches (all its threads, `/proc/<pid>/stat` and each thread's
`status`) over 60 s:

| | before (version 6) | after (version 7) |
|---|---|---|
| nothing shown | 2.86 s CPU, 222 + 190 switches | 0.05 s CPU, 3 involuntary switches |
| Calculator shown in the room | 2.42 s CPU + 0.92 s of dumpsys children, 868 + 678 switches | 0 s CPU, 0 switches |

With nothing shown and the phone dozing, version 7 still counted about 11 voluntary switches a
second, in its threads blocked in a plain read (the lock's accept, the APK watch's inotify, ART's
perfetto pipe) and none in its own Looper and Binder threads: a `cat` blocked on a pipe, started
the same way, woke as often. That is the dozing phone's own doing (each try to suspend thaws such
sleepers), not the helper's; with the phone awake they were 0.

**Not seen:** a FLAG_SECURE window (no such stock app without an account; the look is the same
dumpsys as before, now run on task changes); Spatiand removed with a helper running (the APK
watch and the uid's going ask the provider, which then has no Spatiand: "has been removed");
an app lent to the glasses and brought back. **Found:** an app's sound was never taken for the
room on this phone -- `allowPrivilegedPlaybackCapture` refuses 48 kHz ("Privileged audio capture
sample rate 48000 can not be over 16000"), seen now that the helper logs what failed inside a call.
Fixed the same day (next section).

## 2026-12-11: an Android app's sound reaches the room

**What Android refused.** Since 11-09 the helper's mix rule asked for
`allowPrivilegedPlaybackCapture(true)`, meant to take also the sound an app lets only the system
capture. That flag is the assistants' capture of everything, and `AudioMix.Builder.build()` holds
any mix with it to 16 kHz, mono, 16-bit; the room's mix is 48 kHz stereo, so every take threw
(helper log, Calculator on displays 28 and 30: `call 14 failed: ... IllegalArgumentException:
Privileged audio capture sample rate 48000 can not be over 16000kHz`), the app's window said "its
sound stays where Android plays it", and no app's sound ever reached the room.

**What the shell may do.** The shell holds MODIFY_AUDIO_ROUTING, CAPTURE_AUDIO_OUTPUT,
CAPTURE_MEDIA_OUTPUT and CAPTURE_VOICE_COMMUNICATION_OUTPUT, all granted (`dumpsys package
com.android.shell`). The mix is `RULE_MATCH_UID` with `ROUTE_FLAG_LOOP_BACK` alone: routing, which
MODIFY_AUDIO_ROUTING allows. Android's audio policy restricts by usage (media, game, unknown,
voice communication) and by an app's capture policy (`ALLOW_CAPTURE_BY_*`) only a mix that loops
back *and* renders, the public playback capture; a loop-back-only mix takes every player of the
uid. So the privileged flag bought nothing here and is gone; the mix is otherwise as it was, 48
kHz stereo 16-bit, and nothing of the release paths changed (`stopSound` on the window's close,
the app's going, the helper's death, and on a take that fails part-way). Helper version 8.

**Seen on the phone** (locked, dozing between tests, stand-in rig, VLC with a 440 Hz tone at
-51 dBFS peak, -54.1 dBFS RMS, played on the app's display; volume untouched, music on the speaker
at 1): the take succeeded (`display 34: the sound of uid 10201 goes to the room`, the room's
`window 0 (remote.android.org.videolan.vlc) sounds through slot 1`); VLC's AudioTrack, 48 kHz
stereo, was on the Remote Submix output (`deviceId:379`, not the speaker's 3), whose mixer ran at
0 dB stream volume and logged a signal power of -54.1 dB; the room read it from the pipe and said
`its sound has reached the room (slot Some(1), peak 92 in its first second)` -- 92 is -51.0 dBFS,
the file's own peak, so the sound arrives at full level, untouched. VLC's task removed from its
display (`cmd activity stack remove`): `display 34 has no app left on it`, `released`, the room's
`its sound has ended`, no audio policy left registered (`dumpsys audio`, "Audio policies"), and
VLC, still playing from its service, went on on `deviceId:3`, the speaker. Force-stopping VLC
while shown released the same way. The room logs the peak of each app's first second of sound
(`apps.rs` `hear`) for this kind of check.

**Not seen:** the room's own close button on an Android app's window (the same `release` as an
app leaving its display, which was seen); the sound heard in the glasses; an app that forbids
capture (`ALLOW_CAPTURE_BY_NONE`) or a call in a room app, which by Android's source now go to the
room too.
