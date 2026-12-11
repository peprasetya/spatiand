# SpatiMesh: where the three builds of one browser differ

The owner, 2026-12-11, from a picture of his own web app on the Deck (always-shown scrollbars with
arrows, a white track in an inner scroller) that he does not see on the Mac: "Why the chromium act
differently? ... How many differences for something like this? ... I expect it should have the same
experience." This is the answer for scrollbars (changed) and the list of everything else found
(items 2, 11 and 16 changed later the same day, each marked; the rest that could be, the night after: "Made
the same" below). Chromium 159.0.8154.58 with our patches; read on 2026-12-11.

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
  `NativeThemeMac::GetInstanceForWebScrollbars`, which then go). **Done 2026-12-12** in `mac/wip` and
  built that night: a thumb while scrolling, none at rest, full width ("Made the same" above). What hangs
  on it: the Mac's scrollbar animator, scroll corner and macOS scrollbar defaults are not taken;
  `NativeThemeMac::GetInstanceForWebScrollbars` and `WebThemeEngineMac`'s change stay in the wip, unused.

## Made the same, night of 2026-12-11/12

The owner, 2026-12-11 night: "Fix all", "built now" (the Mac may compile tonight), fonts "Okay, use Noto".
Three Chromium patches shared by the three trees, and the Mac port's own changes (`mac/wip`, under
`IS_MAC_LINUX_UI`: the Linux path where the Mac's build still took macOS's):

| Patch | What |
|---|---|
| 0057 | A page's colours are Chromium's own: `renderer_preferences_util.cc` takes no toolkit colours (Qt's highlight on the Deck) and no Mac focus blue; `native_theme.cc` takes no system accent and the default caret blink (500 ms) from no system (Qt's, macOS's) |
| 0058 | `hyphens: auto` works: Chromium's own hyphenation (minikin) on again after Cromite's base/0260 (which stays, the switch set after it), dictionaries of `//third_party/hyphenation-patterns` (52 languages, 1.8 MB) carried as `hyphen-data` (`base::DIR_ASSETS`), the component that fetched them from Google not registered |
| 0059 | A page's default faces: standard and sans-serif Noto Sans, serif Noto Serif, fixed Noto Sans Mono, in Linux's and the Mac's defaults (`locale_settings_*.grd`) |

The faces are carried, never installed: `third_party/chromium/fonts` (Noto Sans and Noto Serif regular, bold,
italic, bold italic; Noto Sans Mono regular and bold, it has no italic and is slanted by the browser;
unhinted, notofonts' NotoSans-v2.015, NotoSerif-v2.015, NotoSansMono-v2.014; OFL.txt beside them), **4.4 MB**
in each package, plus 1.8 MB of hyphenation dictionaries. Linux: `fonts/fonts.conf` (that folder first, then
the system's), named by run.sh as `FONTCONFIG_FILE`. Beam Pro: the APK's assets, `android-fonts.conf` names
the folder first. Mac: the framework's `Resources/fonts`, registered by each renderer for itself
(`CTFontManagerRegisterFontsForURL`, process scope, `renderer_main_platform_delegate_mac.mm`;
`mac/ozbuild.sh` puts the files there after each build pass, with `Resources/hyphen-data`).

**Seen**, headless with a scratch home and profile, one test page (evidence, the page and the probe:
`spatimesh-159/test/parity-1212/` on deepmagpie, `out-linux/`, `out-phone/`, `out-mac/`): the faces the page engine used (DevTools `CSS.getPlatformFontsForNode`), a 90 px column of
long words with `hyphens: auto` against `hyphens: manual`, pixels sampled from the page's picture.

| | deepmagpie (Linux build, the package) | Beam Pro (its build, pushed into the app's cache, locked) | Mac (test room) |
|---|---|---|---|
| no face named / serif / sans-serif / monospace | Noto Sans / Noto Serif / Noto Sans / Noto Sans Mono, the files from the package's `fonts/` (the process's maps) | the same, from the app's `fonts/` (maps), not `/system/fonts` | Noto Sans / Noto Serif / Noto Sans / Noto Sans Mono (registered from the framework's `Resources/fonts`) |
| hyphens: auto, 90 px column | 178 px high, "extraordi- / narily in- / compre- / hensibili- / ties ..." (manual: 90 px, words overflow) | 178 px against 90 | 178 against 90, the same breaks word for word (minikin, not Apple's) |
| text chosen | `#3367d1` (Chromium's `#1967D2` as it is drawn) under white | `#3367d1` | `#3367d1` (was macOS's pale accent blue) |
| focus ring of a text field | `#101010` | `#101010` | `#101010` (was translucent blue) |
| checked checkbox (accent) | `#0075ff` | `#0075ff` | `#0075ff` |
| layout width, inner 300 px scroller | 1280 of 1280, 300 of 300 | 1280 of 1280, 300 of 300 | 1280 of 1280, 300 of 300 |

The Deck itself was not run (its owner's machine; SpatiMesh is never started there by a session): its fonts
were checked with its own fontconfig through the package's file (`fc-match "Noto Sans"` gives
`~/spatiand-chromium/fonts/NotoSans-Regular.ttf`, without the file SteamOS's `/usr/share/fonts/noto`), and
Qt is what 0057 stops asking, read from the code.

Pictures of the three side by side (`parity-1212/`): the same letters, line breaks and hyphens; the Mac's
type is still a little heavier (CoreText's smoothing, item 12). A page named "DejaVu Sans Mono" or "Courier
New" got DejaVu on deepmagpie, Droid Sans Mono on the phone, Courier New on the Mac: a named face is each
system's, as meant.

**Mac only** (the port, `mac/wip/linux-ui.patch`, built 2026-12-12 00:01-00:43 on littleotter, ten jobs, ~35
minutes with two short passes after; tested in its snapshot room, SpatiMesh exec'd by the room with own.rs's
switches, scratch HOME, XDG_CONFIG_HOME, `SPATIAND_APPS_CONFIG`, `SPATIAND_HMD=null SPATIAND_INPUT=off`):

- *Scrollbars (A).* The page engine takes Linux's scrollbars: `scrollbar_theme_mac.cc`,
  `mac_scrollbar_animator_impl.mm`, `web_scrollbar_theme.mm` and `web_theme_engine_mac.cc` left out under
  `is_mac_linux_ui` (`core/scroll/build.gni`, `platform/BUILD.gn`), so `ScrollbarTheme::NativeTheme()` is
  `scrollbar_theme_aura.cc`'s (Fluent) and the theme engine `WebThemeEngineDefault`;
  `ScrollableArea::GetMacScrollbarAnimator`, the white scroll corner and
  `RenderThreadImpl::UpdateScrollbarTheme`'s call to macOS's scrollbar defaults are not taken there. Seen
  (room dumps, `out-mac/sb/`): 0.15 s after a wheel step a thin grey thumb at the right edge (382 dark pixels
  in the edge strip), none 0.65 s after the next step and none at rest (0 and 0); the page 1280 of 1280, the
  inner box 300 of 300. Before: no thumb at all.
- *Selection, focus ring, accent (B, C).* Linux's page theme (`layout_theme_linux.cc` instead of
  `layout_theme_mac.mm`, and `LayoutTheme::ActiveSelectionBackgroundColor`'s Mac alpha not taken), with 0057:
  the numbers above. Caret: 500 ms everywhere, read from the code (0057), not measured.
- *Spelling (D), done in part.* The marks are Linux's (a wavy line, `text_decoration_info.cc`,
  `styleable_marker_painter.cc`); **the checker is still macOS's** and the text field's menu still says
  "Language Settings" where Linux has the "Spell check" submenu. Hunspell on the Mac is more than a
  condition: `use_browser_spellchecker` and the spelling service in five build files, some twenty `IS_MAC`
  branches in `spellcheck_service.cc/.h` and two policy handlers, the menu, and the Settings page, which the
  port keeps as the Mac's WebUI (`is_macosx`), so it has no dictionary list to choose Hunspell's languages
  from. Left for the owner. Hunspell's dictionaries do download with our patches (patch 0015 lets that one
  request through; on deepmagpie `en-US-10-2.bdic` arrived in a fresh profile within seconds). No spelling
  mark was seen on any of the three in the headless runs (not looked into; the probe types nothing).
- *A text field's menu (E).* Undo and Redo as Linux has them (`render_view_context_menu.cc`), "Input methods"
  allowed as on Linux, Lens/QR/send-tab icons as on Linux, and no "Emoji & Symbols" (macOS's character
  palette, `ui/base/emoji`: the room's keyboard has the emoji). Seen (`out-mac/menu-room.png`,
  `out-linux/menu-room.png`, an empty field): Undo, Redo / Cut, Copy, Paste, Paste ..., Select all, Open in
  reading mode / spelling / Writing Direction / Inspect on both. Still different: the Mac's labels are in
  Title Case ("Paste and Match Style", "Select All") and the spelling entry (D): the Mac's strings stand by
  the port's GRIT rule, a choice of the port's.
- *Hyphenation (F).* `use_minikin_hyphenation = !is_apple || is_mac_linux_ui`, the dictionaries in the
  framework's Resources: the same breaks as above.
- *Page Down, track click, middle click (G).* `kMaxOverlapBetweenPages` and Shift+click in the track as on
  Linux (`cc/input/scroll_utils.h`, `input_handler_proxy.cc`). Seen: Page Down in a 679 px view moved
  594 px (Linux's 7/8; the Mac's before: 639). Middle-click autoscroll follows the same feature as on Linux
  (`web_view_impl.cc`), which is off by default on all three (`MiddleClickAutoscroll`, status "test").
  **Middle-click paste: not done.** Its preference reaches the page engine only on Linux
  (`RendererPreferences::middle_click_paste_allowed` is Linux-only in the mojom and the struct), and it would
  do nothing anyway: **the room offers no primary selection** (no `zwp_primary_selection` or
  `gtk_primary_selection` in `crates/`), so on the Deck and the phone too a middle click pastes nothing in
  the room. What is missing is that protocol in the room, for all three.
- *Web features (H).* On the Mac now as on Linux: no `BarcodeDetector` (it needs macOS's Vision), no
  `CapturedSurfaceResolution` (it needs macOS's capture), `Notification`'s `image`, and Secure Payment
  Confirmation off by default (it needs macOS's platform authenticator). Seen in a page:
  `{"barcode":false,"notifImage":true,"spcAvail":false}` on the Mac and on deepmagpie.
- *Fonts (J).* Each renderer registers the faces from the framework (above).

**Built and installed.** Linux tree `refs/carry159/parity` (9dfa88e99e), Beam Pro tree
`refs/carry159/android-parity` (88bc098fd8), Mac `carry159-mac` 6195a35b7d (`refs/mac/written-back` moved
there) plus the wip; the three patch files applied to the tree before them give the Linux tree's tree
exactly. deepmagpie: out/deck 23:01-23:26 (12,574 steps), out/android 23:37-23:58; littleotter: out/mac-ozone
00:01-00:43 (one failure fixed in the wip, two short passes). Installed: the Deck's `~/spatiand-chromium`
00:05 WIB 12-12 (the package over the folder, its `extensions/` kept; SpatiMesh was not running; not
started), the Beam Pro 00:48 (`adb install -r`, APK of 37e4ef92, locked, no glasses; its new files are
unpacked at the app's next start, not seen), the Mac 00:49 (Spatiand.app of 37e4ef92 with this SpatiMesh,
signed HoloFrame Dev and verified, Spatiand restarted once, the old bundle deleted).

**The window's own buttons (the loose end below): not a difference of the builds.** deepmagpie's test room
had GTK loaded after all (`libgtk-3` in the browser's maps, 2026-12-11 23:3x: no `XDG_CURRENT_DESKTOP` in the
rig, so Chromium takes GTK), and GTK hands Chromium GNOME's `button-layout`, which on deepmagpie is
`appmenu:close` (gsettings): close alone. The Deck's session names `Spatiand:KDE` (Qt, which sets no order),
the Beam Pro and the Mac load no toolkit: Chromium's own order, minimise, maximise, close, as the Deck's window
showed. On another Linux desktop whose session is GNOME's, SpatiMesh would follow GNOME's layout; in a
Spatiand session it does not (the session names KDE). Nothing changed.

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

**Done 2026-12-12** ("Made the same" above): patch 0059 and the faces carried in each package (Linux `fonts/` + `fonts.conf`, the APK's assets, the Mac's framework `Resources/fonts`); 4.4 MB each. Seen: Noto Sans/Serif/Sans Mono drawn from SpatiMesh's own files on deepmagpie, the phone and the Mac; on the Deck its fontconfig picks the package's files. `system-ui`, the per-language faces and emoji are as they were.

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

**Done 2026-12-12** ("Made the same" above): patch 0057 (no Qt colours) and, on the Mac, Linux's page theme (`mac/wip`). Seen `#3367d1` under white on deepmagpie, the phone and the Mac.

### 4. The focus ring

Mac: translucent blue (`layout_theme_mac.mm:128-156`). Deck and phone: Chromium's dark `#101010`
ring with a white inner one on dark pages (`renderer_preferences_util.cc:121`,
`third_party/blink/renderer/core/paint/outline_painter.cc:868`); on the Deck Qt's highlight colour
when the system theme is used. Same: patch, with item 3.

**Done 2026-12-12** ("Made the same" above): with item 3: `#101010` on all three (seen).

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

**Done 2026-12-12** ("Made the same" above): in part: the marks are Linux's on the Mac; the checker and the menu entry are still macOS's (larger than a condition; see above). Hunspell's dictionaries download (patch 0015).

**Decided 2026-12-12, the owner: "leave it then, spell is just like now".** The Mac keeps macOS's checker, as Chrome does (Chrome uses the system's checker on macOS, Android and Windows, Hunspell only on Linux and ChromeOS). Seen that morning in each test room with a scratch profile, real windows: "Thiss sentense has mispeled wordz and good words" gets the same four wavy marks from the Deck's build (Hunspell, `en-US-10-2.bdic`, 452 KB, downloaded by itself) and the Mac's. The night's headless runs showed no marks because they had no real window. Not compared: the menu's suggestions, other languages.

### 6. A text field's menu

Mac: "Undo" and "Redo" always at the top (`render_view_context_menu.cc:3266`, `IS_MAC`), and no
"Input methods". Deck and phone: neither unless there is something to undo. Same: patch (two
`IS_MAC` conditions to `IS_MAC && !IS_MAC_LINUX_UI`), Mac build.

**Done 2026-12-12** ("Made the same" above): the Mac's menu has Linux's items (no Emoji & Symbols, Undo/Redo as Linux); its labels' Title Case and the spelling entry remain.

### 7. Hyphenation

`hyphens: auto` breaks words on the Mac (Apple's hyphenation,
`third_party/blink/renderer/platform/BUILD.gn:2035`) and does nothing on the Deck and the phone:
Cromite's patch `base/0260-Disable-minikin-hyphenation` sets `use_minikin_hyphenation = false`, which
before it was `!is_apple`. Seen as: justified or narrow columns break differently. Same: drop 0260
(the owner's call, it is one of the privacy patches) for Deck and phone, or the null hyphenator on
the Mac: patch, a build either way.

**Done 2026-12-12** ("Made the same" above): patch 0058 (minikin on again, dictionaries carried, nothing downloaded) and minikin on the Mac too: the same breaks on all three (seen).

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

**Done 2026-12-12** ("Made the same" above): Linux's values on the Mac (`mac/wip`); Page Down seen moving 594 of 679 px there.

### 10. Middle click

Linux builds can scroll by a middle click held (the feature `MiddleClickAutoscroll`,
`third_party/blink/renderer/core/exported/web_view_impl.cc:1998`, `IS_LINUX` only) and paste the
chosen text with it when the toolkit says so (`renderer_preferences_util.cc:149-152`: Qt on the
Deck; no toolkit on the phone, so Chromium's default). The Mac build has neither branch. The
feature's default and what the Mac's Wayland clipboard does with a primary selection: not confirmed.

**Done 2026-12-12** ("Made the same" above): autoscroll takes Linux's path on the Mac (off by default everywhere). Paste: the room has no primary selection, so it pastes nothing on any of the three; the Mac's preference is not plumbed (Linux-only mojom). Not faked.

**Decided 2026-12-12, the owner: no primary selection in the room** ("it is the one i disable in spatiquill"). Middle-click paste stays off on all three.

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

**After 2026-12-12:** the same faces, sizes, line breaks and hyphens on all three (seen); what still differs is the drawing: CoreText's smoothing and no hinting on the Mac against FreeType with light hinting on the Deck and the phone, and the Mac's GPU raster/Graphite default. The Mac's letters are a little heavier.

### 13. Web features a page can ask for

`third_party/blink/renderer/platform/runtime_enabled_features.json5`, by platform: `BarcodeDetector`
and `CapturedSurfaceResolution` are there on the Mac and not on the others; `Notification`'s `image`
is not on the Mac. Secure Payment Confirmation is on by default on the Mac only
(`content/public/common/content_features.cc`, `kSecurePaymentConfirmation`). Few pages use them.

**Done 2026-12-12** ("Made the same" above): the Mac's set is Linux's (`mac/wip`): BarcodeDetector, CapturedSurfaceResolution and Secure Payment Confirmation off there (each needs a macOS service), Notification's `image` on.

### 14. Media keys

`media/base/media_switches.cc:666`: hardware media keys on the Mac (macOS's Now Playing) and on
Linux where MPRIS is built (`use_mpris = is_linux && use_dbus`): the Deck, and the phone only if its
D-Bus has anyone listening (android-libc/0023, "no D-Bus"). Not tried on any.

**Each platform's own** (2026-12-12): the system's media service (MPRIS, macOS's Now Playing). Left.

### 15. Printing

Deck: CUPS and the portal (`kLinuxXdgPrintPortal`). Phone: no CUPS (`use_cups = false`), so Save as
PDF only. Mac: macOS's printing. Not tried.

**Each platform's own** (2026-12-12): the system's printing. Left.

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

**Done 2026-12-12** ("Made the same" above): patch 0057: the accent and the caret blink are Chromium's on all three; light or dark still Spatiand's (0014, 0018 untouched). Checkbox accent seen `#0075ff` on all three.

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
- (Resolved 2026-12-12, "Made the same" above: deepmagpie's rig had GTK and GNOME's layout.) **The window's own buttons.** The Mac's test window had minimise, maximise and close in its tab
  strip; deepmagpie's test windows had close alone, with no GTK or Qt loaded (checked in the
  process's maps). Chromium's default is all three (`ui/views/window/
  window_button_order_provider.cc`) and only GTK changes it (`ui/gtk/gtk_ui.cc:545`), so what takes
  two away on Linux was not found, and what the Deck shows was not looked at. Would rank beside
  item 6 once the cause is known.
- Notifications (D-Bus on Linux, the Mac's own centre or Chromium's) were not read.
