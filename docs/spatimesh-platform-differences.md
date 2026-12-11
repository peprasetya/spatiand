# SpatiMesh: where the three builds of one browser differ

The owner, 2026-12-11, from a picture of his own web app on the Deck (always-shown scrollbars with
arrows, a white track in an inner scroller) that he does not see on the Mac: "Why the chromium act
differently? ... How many differences for something like this? ... I expect it should have the same
experience." This is the answer for scrollbars (changed) and the list of everything else found
(items 2, 11 and 16 changed later the same day, each marked). Chromium 159.0.8154.58 with our patches; read on 2026-12-11.

## Why one browser differs at all

SpatiMesh is Chromium's Linux UI on all three, but Chromium decides thousands of things by the
system it is compiled for, and the three are compiled as two systems:

| Build | What Chromium's code believes | Toolkit for its look |
|---|---|---|
| Deck / Linux | `IS_LINUX` | Qt 6 (KDE's), loaded through `libqt6_shim.so` |
| Beam Pro | `IS_LINUX` too. **Not `IS_ANDROID`**: `target_os = "linux"`, and `build/build_config.h:68` takes `IS_ANDROID` from the macro `ANDROID`, which only an Android GN build defines; the compiler's own `__ANDROID__` and Termux's `__TERMUX__` are what its patches use | none (`use_gtk`, `use_qt6` false) |
| Mac | `IS_MAC` and `IS_APPLE`, plus our `IS_MAC_LINUX_UI` (docs/spatimesh-mac-port.md) | none |

So the phone takes every default the Deck takes, and differs only by having no toolkit, by its
fonts and by its launcher's switches. The Mac is the one that takes other defaults: the port
widened the Linux path to the Mac in the UI's folders (`ui/`, `chrome/browser/ui`, `ui/views`) and
in a handful of files of the page engine (keys, the user agent, `<select>`), and everything else
in `third_party/blink`, `content`, `cc`, `components`, `media` still takes its `IS_MAC` branch.
Those are the differences below.

How it was read: the Linux tree, and the Mac's own tree on littleotter
(`~/Developer/spatimesh-mac-159`, the files copied and read, since `mac/wip/linux-ui.patch` is not
all of it). Every `base::Feature` in 938 feature and switch files was evaluated for each build with
its `#if` lines (a script of the session's, not kept); 120 differ, almost all of them plumbing
(CoreAnimation, VideoToolbox, the keychain, VA-API). The ones a person can see are in the list.

## Scrollbars (changed 2026-12-11)

**What each drew.**

- Deck and phone: Chromium's "Fluent" scrollbars (`ui/native_theme/native_theme.cc:90`,
  `IsFluentScrollbarEnabled()` true for `IS_LINUX`,
  `ui/native_theme/features/native_theme_features.cc:65`), in their always-shown form: 15 px taken
  from the page (a 1280 px window laid out 1265 wide), arrows at both ends, in every scroller. The
  overlay form is behind the feature `OverlayScrollbar`, which is on by default only for
  Android, ChromeOS, Fuchsia, iOS and macOS builds (the same file, lines 19-26). The white track in
  a dark page's inner scroller is Chromium's own on every system: a scroller is drawn light unless
  the page declares `color-scheme: dark`; only the page's own scrollbar follows the dark look.
- Mac: `OverlayScrollbar` is on by default there, in its mode "device", which asks macOS
  (`[NSScroller preferredScrollerStyle]`, `ui/native_theme/os_settings_provider_mac.mm:155`): overlay
  with a trackpad, always-shown while a mouse is plugged in. So with his trackpad the page keeps its
  whole width (1280 of 1280). **But the Mac draws no scrollbar thumb at all**, in either form: seen
  in littleotter's snapshot room, 50 ms and 500 ms after a wheel scroll and with the pointer on the
  bar: nothing; with the feature off, a 16 px track (white in the inner scroller) and no thumb in
  it. That is a fault of the port, not a look: the page engine there is compiled with both
  `scrollbar_theme_mac.cc` and `scrollbar_theme_aura.cc` (`third_party/blink/renderer/core/scroll/
  build.gni:45-66`: `is_mac` and `use_aura` are both true), each defining
  `ScrollbarTheme::NativeTheme()`; the Mac's was linked (its track has no arrows; and
  docs/spatimesh-mac-port.md, "A page's Mac scrollbars are painted with macOS's theme"), while the
  compositor is told the scrollbars are Fluent ones
  (`third_party/blink/renderer/platform/widget/compositing/layer_tree_settings.cc:470-492`,
  `IsFluentScrollbarEnabled()` widened to the Mac in the port). Why exactly the thumb is lost
  between the two was not established.

**What was changed: one switch, the same in all three launchers.**
`--enable-features=...,OverlayScrollbar:mode/overlay` in `third_party/chromium/run.sh`,
`run-android.sh` and `crates/spatiand/src/own.rs` (the Mac's). The mode has to be named: the
default mode asks the toolkit, and only GTK answers (`ui/gtk/os_settings_provider_gtk.cc:63`); with
Qt or with none the answer is the always-shown bars. Named, no toolkit and no macOS setting is
asked (`ShouldUseOverlayScrollbar`, `native_theme_features.cc:76-86`).

What a page then has, on Linux: no room taken (1280 of 1280; the inner 300 px box 300 of 300), a
thin thumb at the edge while it is scrolled, light on a dark page and dark on a light one, gone
about a second after; no arrows, no track, no white strip.

**Seen** in the test room on deepmagpie with the launcher as committed (a copy with its folder
named), a dark page and a light one, each with a page scrollbar and an inner scroller, the pictures
taken while the inner box scrolls (a), while the page scrolls (b), with the pointer on the bar (c)
and at rest (d): `/media/shared/Linux/App/.scratch/sbtest/1211-overlay/`, `before-{dark,light}-*`
(9000 px of bar in every picture), `final-{dark,light}-*` (160 px of thumb in a, 340 in b and c,
none at rest), `mac-{dark,light,classic,fast}-*` (the Mac's build: none). `*-montage.png` puts the
four side by side.

**Why the first try showed nothing.** In the test rig (`spatimesh-159/test/room.sh`) the room
starts SpatiMesh through a wrapper that does not name `--ozone-platform`, so the room adds
`--ozone-platform=wayland --enable-features=UseOzonePlatform,WaylandWindowDecorations` after
everything (`crates/spatiand-platform/src/launch.rs:185-188`), and Chromium honours only the last
`--enable-features`: every feature of run.sh and of the test was dropped. Pass
`--ozone-platform=wayland` to the rig first and the features hold (as the real desktop entry does).

**What each platform still needs.**

- Deck: nothing built. `~/spatiand-chromium/run.sh` replaced on 2026-12-11; in use from SpatiMesh's
  next start. Not seen with Qt loaded (deepmagpie's Qt has no Wayland plugin, so the test room ran
  with no toolkit); by the code the named mode asks no toolkit.
- Linux release package: carries run.sh from its next build.
- Beam Pro: the APK built again (`android/build.sh` copies run-android.sh into it); no Chromium
  build. **Done 2026-12-11**: built from 1b582de1 and installed 22:40 WIB (`adb install -r`, debug
  build over debug build, phone locked and dozing). Seen on the phone: the installed SpatiMesh run
  headless with the APK's own run.sh (a scratch home and profile in the app's cache, `run-as`,
  DevTools): a 5000 px page laid out 1280 of 1280 (`clientWidth == innerWidth`), the inner 300 px
  scroller 300 of 300, and in the page's picture at rest no bar at the right edge. Page Down glided
  (seven positions over 240 ms). Not seen: the phone's room or glasses.
- Mac: Spatiand.app built again for the switch (`mac/make-app.sh`; own.rs is the room's, no Chromium
  build). **Done 2026-12-11**: built on littleotter from 1b582de1, installed 22:50 WIB (Spatiand
  restarted once), signed HoloFrame Dev and verified, SpatiMesh carried unchanged. In the Mac's
  snapshot room, SpatiMesh started by the room with own.rs's switches: 1280 of 1280, the inner box
  300 of 300. That makes the Mac lay out the same with a mouse plugged in, and no more. **For a thumb
  the Mac needs a Chromium change and a night build**: in the Mac's tree, the page engine to take
  the Linux path for scrollbars as the rest of the UI does: `ScrollbarTheme::NativeTheme()` of
  `scrollbar_theme_mac.cc:103` left out under `IS_MAC_LINUX_UI` so that `scrollbar_theme_aura.cc:109`
  gives `ScrollbarThemeFluent`, with what hangs on the Mac's theme
  (`ScrollableArea::GetMacScrollbarAnimator`, `scrollable_area.cc:156`;
  `RenderThreadImpl::UpdateScrollbarTheme`; `WebThemeEngineMac::PaintMacScrollBarParts` and
  `NativeThemeMac::GetInstanceForWebScrollbars`, which then go). Not written: it cannot be compiled
  from here, and its place is `mac/wip` from littleotter's tree.

## The list, most visible first

"Switch" is a launcher switch (no Chromium build); "patch" needs a Chromium build on the platform
named. Line numbers are the Linux tree's unless the Mac's is said. Nothing here was changed but
items 2, 11 and 16 (marked).

### 1. A page's default fonts are three different sets

- Mac: Times, Helvetica, Menlo (`chrome/app/resources/locale_settings_mac.grd:126-147`; where the
  Mac's and the Linux UI's strings both define a resource the Mac's stands, by the port's GRIT
  rule), drawn by CoreText.
- Deck: "Times New Roman", "Arial", "Monospace" (`locale_settings_linux.grd:154-170`), which
  SteamOS's fontconfig turns into what it has (Liberation or DejaVu).
- Phone: the same three names, turned into Noto Serif, Roboto and Droid Sans Mono by
  `third_party/chromium/android-fonts.conf`.

Seen as: any page that names no font, or names Arial/Helvetica/Times, has other letter shapes and
other line breaks on each device; `system-ui` is San Francisco on the Mac, Qt's font on the Deck,
Roboto on the phone. Emoji: Apple Color Emoji, Noto Color Emoji, and on the phone Android's (whose
COLRv1 faces draw blank, already recorded).
Same: one set of fonts shipped with SpatiMesh and named in the font prefs on all three (a patch
to the prefs' defaults or a fontconfig file for Deck and phone; the Mac's draws through CoreText,
so there it is a patch or the fonts installed for the app). The largest item of this list.

### 2. Wheel scrolling glides on the Deck and the phone, and jumps on the Mac

`content/browser/web_contents/web_contents_impl.cc:4088`: the scroll animator is on when
`gfx::Animation::ScrollAnimationsEnabledBySystem()` says so. Linux: true. Mac
(`ui/gfx/animation/animation_mac.mm:20-31`): only when the macOS default `NSScrollAnimationEnabled`
is set, and on littleotter it is not set. Seen as: a wheel notch or Page Down moves the page at
once on the Mac and in a short glide on the others. Same: `--enable-smooth-scrolling` in own.rs
(switch).

**Done 2026-12-11, 1b582de1** (own.rs), installed on the Mac 22:50 WIB. **But the Mac already
glided**: in littleotter's snapshot room, SpatiMesh started by the room, a scratch profile, one
wheel step from the room (`scroll:0,15`, a wheel-source axis) and one Page Down, a page's scroll
events recorded with their times: without the switch the wheel step went 3, 12, 28 ... 180 in
eleven positions over 166 ms and Page Down 196 ... 819 in nine over 135 ms; with it the same
(ten and nine positions); with `--disable-smooth-scrolling` one jump each (180, then 819). So the
reading above was wrong for this Mac: `NSScrollAnimationEnabled` is absent from every domain
`defaults` lists, yet NSUserDefaults answers yes (AppKit's own registered default, which `defaults`
does not show; inferred from the result, not read). The switch stays: it makes the glide the Mac's
whatever a wearer sets in macOS, as it is on the Deck and the phone. Not tried: the glasses' room
with his trackpad or a mouse.

### 3. Text chosen has another colour on each

- Mac: macOS's selection colours (`third_party/blink/renderer/core/layout/layout_theme_mac.mm:67-82`):
  the accent's pale blue with black text, grey when the window is not in use.
- Deck: Qt's highlight and its text colour, when the profile's theme is the system's (the default
  in a KDE session; `chrome/browser/renderer_preferences_util.cc:132-146`, `ui/qt/qt_ui.cc:453`).
- Phone: Chromium's own, `#1967D2` with white text
  (`third_party/blink/public/common/renderer_preferences/renderer_preferences.h:26-29`).

Same: a patch setting the four colours from one place (the block in renderer_preferences_util.cc is
`IS_LINUX` only and is not widened in the Mac's tree; the Mac's page theme would have to stop
asking macOS). Deck's not seen, read from the code.

### 4. The focus ring

Mac: translucent blue (`layout_theme_mac.mm:128-156`). Deck and phone: Chromium's dark `#101010`
ring with a white inner one on dark pages (`renderer_preferences_util.cc:121`,
`third_party/blink/renderer/core/paint/outline_painter.cc:868`); on the Deck Qt's highlight colour
when the system theme is used. Same: patch, with item 3.

### 5. Spelling

- Mac: macOS's own spell checker (`components/spellcheck/spellcheck_build_features.gni:13`,
  `use_browser_spellchecker = is_android || is_mac || is_win`), marks as a row of dots
  (`third_party/blink/renderer/core/paint/text_decoration_info.cc:476`,
  `styleable_marker_painter.cc:67`), red `rgb(255,59,48)`; the text field's menu offers "Language
  settings" (`chrome/browser/renderer_context_menu/render_view_context_menu.cc:3358`).
- Deck and phone: Hunspell with Chromium's downloaded dictionaries, a wavy line, and the menu's
  spell-check submenu with its languages.

Same: Hunspell on the Mac too (`use_browser_spellchecker` false for `is_mac_linux_ui`, and the
markers' `IS_APPLE` branches): patch, Mac build. Whether the dictionaries download with our patches
was not tried.

### 6. A text field's menu

Mac: "Undo" and "Redo" always at the top (`render_view_context_menu.cc:3266`, `IS_MAC`), and no
"Input methods". Deck and phone: neither unless there is something to undo. Same: patch (two
`IS_MAC` conditions to `IS_MAC && !IS_MAC_LINUX_UI`), Mac build.

### 7. Hyphenation

`hyphens: auto` breaks words on the Mac (Apple's hyphenation,
`third_party/blink/renderer/platform/BUILD.gn:2035`) and does nothing on the Deck and the phone:
Cromite's patch `base/0260-Disable-minikin-hyphenation` sets `use_minikin_hyphenation = false`, which
before it was `!is_apple`. Seen as: justified or narrow columns break differently. Same: drop 0260
(the owner's call, it is one of the privacy patches) for Deck and phone, or the null hyphenator on
the Mac: patch, a build either way.

### 8. Back and forward by a sideways swipe

On, on the Mac (own.rs names `TouchpadOverscrollHistoryNavigation`); off on the Deck and the phone
(`--overscroll-history-navigation=0`). **Decided** (own.rs's comment: a Mac has a trackpad; on the
Deck's pads the swipe is a thumb's drift). Listed because it is a difference a person meets.

### 9. Page Down, Space and a click in the scrollbar's track

`cc/input/scroll_utils.h:23`: a page step keeps at most 40 px of the old page in view on the Mac,
an eighth of the view elsewhere. Jumping to the place clicked in a scrollbar's track is Option+click
on the Mac and Shift+click elsewhere
(`third_party/blink/renderer/platform/widget/input/input_handler_proxy.cc:863`). Same: patch (two
`IS_MAC` lines), Mac build.

### 10. Middle click

Linux builds can scroll by a middle click held (the feature `MiddleClickAutoscroll`,
`third_party/blink/renderer/core/exported/web_view_impl.cc:1998`, `IS_LINUX` only) and paste the
chosen text with it when the toolkit says so (`renderer_preferences_util.cc:149-152`: Qt on the
Deck; no toolkit on the phone, so Chromium's default). The Mac build has neither branch. The
feature's default and what the Mac's Wayland clipboard does with a primary selection: not confirmed.

### 11. Tab hover cards

`chrome/browser/ui/ui_features.cc:355`: the picture of the page in a tab's hover card is on by
default except `IS_MAC`. Same: `TabHoverCardImages` in own.rs's `--enable-features` (switch).

**Done 2026-12-11, 1b582de1** (own.rs; the Mac's tree has the same `IS_MAC` default), installed on
the Mac 22:50 WIB. Seen: the switch in the running SpatiMesh's command line, as the room starts it.
Not seen: a hover card with its picture (no pointer over a tab was tried).

### 12. Type rendering

Deck and phone hand the system's hinting and smoothing to the page engine
(`renderer_preferences_util.cc:117-120`, `web_view_impl.cc:3751`: `!IS_MAC`), the phone's set in
android-fonts.conf to the Deck's (light hinting, no colour fringes). The Mac draws through CoreText
with macOS's smoothing and no hinting, and its GPU raster and Skia Graphite are on by default
(`gpu/config/gpu_finch_features.cc:212`, `IS_APPLE`) where Linux's default is off. Seen as: type a
little heavier and softer on the Mac. Follows from item 1; not something a switch makes equal.

### 13. Web features a page can ask for

`third_party/blink/renderer/platform/runtime_enabled_features.json5`, by platform: `BarcodeDetector`
and `CapturedSurfaceResolution` are there on the Mac and not on the others; `Notification`'s `image`
is not on the Mac. Secure Payment Confirmation is on by default on the Mac only
(`content/public/common/content_features.cc`, `kSecurePaymentConfirmation`). Few pages use them.

### 14. Media keys

`media/base/media_switches.cc:666`: hardware media keys on the Mac (macOS's Now Playing) and on
Linux where MPRIS is built (`use_mpris = is_linux && use_dbus`): the Deck, and the phone only if its
D-Bus has anyone listening (android-libc/0023, "no D-Bus"). Not tried on any.

### 15. Printing

Deck: CUPS and the portal (`kLinuxXdgPrintPortal`). Phone: no CUPS (`use_cups = false`), so Save as
PDF only. Mac: macOS's printing. Not tried.

### 16. The PDF viewer's "make SpatiMesh the default" bar

`chrome/browser/ui/ui_features.cc:236-239`: `kPdfInfoBar` exists and is on for `IS_WIN || IS_MAC`.
Whether the bar shows in the Mac's Linux UI was not looked at (unconfirmed). Same: the feature off
in own.rs (switch).

**Done 2026-12-11, 1b582de1**: `PdfInfoBar` (the name `BASE_FEATURE(kPdfInfoBar, ...)` gives) in
own.rs's `--disable-features`, installed on the Mac 22:50 WIB. Seen: in the running SpatiMesh's
command line. Not seen: a PDF opened, so whether the bar ever showed is still unconfirmed.

### 17. Light, dark, accent, caret

Light or dark is Spatiand's own on all three (patches 0014, 0018). The accent colour and the
caret's blink are the toolkit's on the Deck (Qt), Chromium's defaults on the phone, macOS's on the
Mac (`ui/native_theme/os_settings_provider_mac.mm`; `layout_theme_mac.mm:96-111` for a form
control's accent when macOS's is not blue). With macOS's defaults the three are the same blue; they
part when KDE's or macOS's accent is changed.

### 18. Launchers

Beside the above: the Deck alone has VA-API's features and `--qt-version=6`; the phone alone
`--use-angle=vulkan --disable-setuid-sandbox --disable-partial-raster` (its named workaround);
`--password-store=basic` is on the Deck and the phone and not the Mac, which has the same store
built in. None of these is a look.

Looked at on 2026-12-11 for switches to add (items 2, 11, 16 were): none here. `--password-store=basic`
is not wanted on the Mac (its store is the same one built in), and the rest are each platform's
own (VA-API, Qt, the phone's GPU workaround).

## Looked at and the same

Keys and editing commands (the Mac's tree takes Linux's: `editing_behavior.cc`,
`keyboard_event_manager.cc`, `select_type.cc`, with the room sending Command as Control), what
pages are told (`navigator.userAgent` and `platform` say "X11; Linux x86_64" on all three, seen on
the Mac), `<select>` menus, date and colour pickers (the page's own popups; the Mac's has a
transparent border flag), elastic overscroll (Linux's on the Mac, by the port), the UI's own style
constants (`ui/views/style/platform_style.h`, all widened), views' scrollbars, autoplay (the
desktop's rule on all three, the phone not being an Android build), the PDF viewer's code,
downloads and permission prompts (views, the same files). Codecs, WebGL and WebGPU are in
docs/spatimesh.md and docs/spatimesh-mac-port.md.

## Not confirmed

- The Deck with Qt loaded: the overlay scrollbars and items 3 and 4 are read from code, not seen.
- The phone: only the scrollbars were run on it (headless, 2026-12-11).
- Why the Mac's scrollbar thumb is not drawn (two themes linked is established; the path from
  there is not), and whether the installed app on the glasses behaves as the snapshot room did.
- Items 10 (defaults), 14, 15, 16 as said in each.
- **The window's own buttons.** The Mac's test window had minimise, maximise and close in its tab
  strip; deepmagpie's test windows had close alone, with no GTK or Qt loaded (checked in the
  process's maps). Chromium's default is all three (`ui/views/window/
  window_button_order_provider.cc`) and only GTK changes it (`ui/gtk/gtk_ui.cc:545`), so what takes
  two away on Linux was not found, and what the Deck shows was not looked at. Would rank beside
  item 6 once the cause is known.
- Notifications (D-Bus on Linux, the Mac's own centre or Chromium's) were not read.
