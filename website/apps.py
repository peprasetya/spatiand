"""The applications: what each page says. Facts are from docs/ of the repository; where the docs say
a thing was not tried on hardware, the page says so too."""

GH = "https://github.com/peprasetya"

APPS = [
    {
        "id": "spatimesh", "head": "SpatiMesh: a Chromium browser for XREAL glasses", "name": "SpatiMesh", "what": "The browser",
        "one": "Chromium's own Linux browser as a window of the room, the same program on the Deck, the Beam Pro and the Mac.",
        "lede": "A full Chromium, with extensions, profiles and hardware video, that is a window in the room rather than an app beside it. One codebase on three systems, moved to the newest stable Chromium every month.",
        "shot": ("win/spatimesh.jpg", "The applications · Spatiand - SpatiMesh", "SpatiMesh showing this site, photographed in the headless room."),
        "numbers": [("159", "", "Chromium's version, the stable of December 2026"), ("316", "", "patches carried forward, Spatiand's own"), ("59", "fps", "1080p60 HEVC on the Beam Pro, decoded by hardware")],
        "features": [
            ("One browser, three systems", "The Deck's Linux Chromium (Ozone on Wayland), built again for Android's libc and for macOS. Not Chrome for Android, and not the Mac's Cocoa browser: the same user interface everywhere."),
            ("Each tab's sound has a place", "A tab's sound comes from its window through the room's HRTF, with its own mute and volume."),
            ("Hardware video", "VA-API on the Deck, MediaCodec on the Beam Pro, VideoToolbox on the Mac. H.264, HEVC, VP9, 10-bit and HDR on the Beam Pro."),
            ("WebGPU on all three", "Through Dawn on the Deck's AMD graphics, the Mac's Metal and, since 2026-12-11, the Beam Pro's Adreno."),
            ("The same on all three", "Since 2026-12-12 it carries its own default fonts (Noto) and hyphenation dictionaries, and its colours and overlay scrollbars are Chromium's own on the Deck, the Beam Pro and the Mac alike."),
            ("Yours without an account", "Profiles, bookmarks, history, logins, settings and extensions travel between your own paired devices directly. There is no Google sign-in; Settings says “Your profile”."),
            ("Cookies merged, not overwritten", "Cookie sync is a three-way merge for each site, so a browser that crashed is not mistaken for one that logged out."),
            ("Locked profiles", "A profile can be locked with a PIN, a password, or a fingerprint through SpatiKey. Starting the browser never opens a locked one."),
            ("Passwords are not on disk", "Logins and passkeys live in SpatiKey. Chromium's own login file stays empty, and SpatiKey is the platform authenticator for WebAuthn."),
            ("More formats than a browser plays", "AVI, MPEG-TS, M2TS and PS, DVD VOBs, FLV, ASF, AIFF, CAF; AC-3, E-AC-3, DTS and MP2 sound; MPEG-1, MPEG-2, MPEG-4 Part 2, VC-1 and ALAC. A seek in a TS or a VOB lands on the picture asked for."),
            ("A film's own subtitles", "SubRip, ASS/SSA, WebVTT and MP4 text tracks inside a film are offered in the player's captions menu, off until chosen, with italic and bold kept."),
            ("Extensions as Chrome has them", "Chrome's extensions install as usual, and follow you to the next machine."),
            ("Sandboxed on Android too", "A seccomp sandbox on every process, the GPU's included, and zero-copy video frames handed to the room as hardware buffers."),
            ("Known to dictation", "It answers the room's <code>describe</code>, so dictation and the assistant know the field you are typing in. Never a password field."),
            ("Ad blocking built in", "With DNS over HTTPS. Drag a file from SpatiShelf onto a tab to hand it to a page."),
            ("PDFs edited and saved", "The PDF viewer saves over the file it opened, or with Save as, and edits pages as Preview does: insert, turn, move, delete. A Text tool sits beside the pen and the highlighter."),
            ("A profile on one machine at a time", "Opening a profile on another of your machines moves it there, with its sign-ins and open tabs, so two copies never disagree."),
        ],
        "open": ["Picture subtitles inside a film (PGS, VobSub) and teletext are not shown yet; a real broadcast's TS and a Blu-ray's M2TS are untried.",
                 "On the Beam Pro a page's drop-down list opens at the window's corner, and one GPU raster path is switched off as a workaround.",
                 "4K and 10-bit were not measured; none of it has been judged in the glasses on the Beam Pro.",
                 "Web Bluetooth scans on Android; connecting is untried."],
        "story": ["Five engines were tried before this one: the Mac's WKWebView, Steam's CEF, WebKitGTK, Android's WebView and WPE. Each fell short of being one browser on three systems. Chromium's Linux user interface could be carried to all of them, so that is what SpatiMesh is.",
                  "Its patches began as the Cromite browser's. When that project stopped at Chromium 153, the set became Spatiand's own and was carried to 157, which closed a vulnerability that was being exploited, and then to 159. It is moved forward every month."],
    },
    {
        "id": "spatishelf", "head": "SpatiShelf: a file manager for a spatial desktop", "name": "SpatiShelf", "what": "Files",
        "one": "A file manager with tabs, where remote storage is a folder like any other.",
        "lede": "Files the way Finder and Explorer taught everybody, in the room: tiles or a list, drag and drop, a real trash. Storage elsewhere is reached through a service built on rclone, and never has to be mounted.",
        "shot": ("win/spatishelf-pictures.jpg", "Pictures — SpatiShelf", "SpatiShelf on a folder of pictures."),
        "features": [
            ("Every tab is its own process", "One tab crashing takes nothing else with it."),
            ("Remote storage as places", "rclone is linked in as a library with every one of its backends. <code>remote:path</code> is a place every Spatiand application can open and save to. An account that needs a sign-in opens the browser for it."),
            ("Nothing cached on disk", "Listings and thumbnails are held in memory only, and a file's contents are streamed."),
            ("Drag and drop, one rule", "Within a window, between windows, onto tabs, the sidebar and the path bar. It moves within a disk and copies across disks; Alt or Control copies, Shift moves."),
            ("The system's own trash", "On Linux the freedesktop trash that Dolphin shares. On the Mac, Finder's Trash, with “Put Back” working. On Android a trash of its own per volume. A delete on remote storage says where it will go."),
            ("A list that opens in place", "Folders expand inside the list to any depth, and spring open under a drag."),
            ("Open with…", "The platform's real applications with their icons: desktop entries and Flatpaks, the Mac's Launch Services, Android's packages."),
            ("Folders keep themselves fresh", "Local folders are watched; remote ones are listed again every 15 seconds."),
            ("For other programs too", "A WebDAV door on this machine only, behind a token, lets ordinary applications reach the same remotes."),
            ("Careful", "Thumbnails for pictures, film frames and HEIF. Names that are not UTF-8 are handled. Nothing is overwritten without asking, and quitting asks if a copy is running."),
        ],
        "open": ["No real cloud account has been tried, only stand-ins for one.",
                 "The trash and “Open with…” have not been run on a Mac or a Beam Pro.",
                 "Dragging to and from the Mac's own windows, or a host's, is not done."],
        "story": ["The word “rclone” appears nowhere in SpatiShelf except its About page. The person using it adds “Google Drive” or “an SFTP server”, and gets a folder."],
    },
    {
        "id": "spatiquill", "head": "SpatiQuill: a terminal for a spatial desktop", "name": "SpatiQuill", "what": "The terminal",
        "one": "A terminal drawn straight into the room, running the system's own shell.",
        "lede": "A real terminal emulator with tabs that tear off, true colour and every script, drawn as one piece of the room rather than a picture of a terminal.",
        "shot": ("win/spatiquill.jpg", "room — SpatiQuill", "SpatiQuill: true colour, and Japanese, Arabic and Greek in one line."),
        "features": [
            ("alacritty's emulator", "The terminal itself is <code>alacritty_terminal</code>, with a pseudo-terminal for each tab."),
            ("A tab is a process", "Kill one tab and the others carry on. A tab that crashed offers a new shell."),
            ("Tabs move", "Drag to reorder, tear one off into a window of its own, or drop it onto another SpatiQuill window."),
            ("All of the colours", "16, 256 and true colour; bold, italic, underline; emoji, wide Chinese, Japanese and Korean, and combining marks. The whole screen is one draw call."),
            ("The room's clipboard", "Copy and paste go through the room, so the Mac's pasteboard and a remote host's clipboard have it too."),
            ("Control-C does the right thing", "It copies when text is selected and interrupts when nothing is."),
            ("It asks before it kills", "Closing a tab with a program running says which program. tmux and shell helpers do not count."),
            ("Shortcuts by key position", "New tab, close and quit work the same on Russian, Greek and Hebrew layouts."),
            ("Dictation knows it is a terminal", "Spoken symbols become symbols, the line is shown first, and Enter is never pressed for you."),
        ],
        "open": ["Checked with zsh, vim and tmux in headless rooms; the Command key on a real Mac and the Beam Pro have not been driven by hand."],
        "story": [],
    },
    {
        "id": "spatireel", "head": "SpatiReel: a 3D and immersive film player for XREAL glasses", "name": "SpatiReel", "what": "Films",
        "one": "A player for flat, 3D and immersive films, from this machine and from your own media server.",
        "lede": "Films as wide as you like, 3D films in true stereo, and 180° and 360° films that become the room itself. Sound in 5.1 or 7.1.4 is placed round you and turns as you turn.",
        "shot": ("win/spatireel-playing.jpg", "The Quiet Reef — SpatiReel", "SpatiReel playing; its controls fade after three seconds."),
        "numbers": [("12", "%", "of one core for 1080p60 on the Deck, any of H.264, HEVC, VP9 or AV1"), ("8", "%", "of one core for 4K HEVC Main 10 on the Deck"), ("7.1.4", "", "channels placed round you through a measured HRTF")],
        "features": [
            ("Every layout of two eyes", "2D, side by side and half side by side, over-under and half over-under, VR180, VR360 and VR180 side by side."),
            ("A film can be the room", "A 180° or 360° film is drawn behind every window, round you, and turns with your head."),
            ("Hardware decoding everywhere", "FFmpeg with VA-API on the Deck, VideoToolbox on the Mac and MediaCodec on the Beam Pro. Frames stay on the GPU and are never copied."),
            ("Sound with a shape", "5.1 and 7.1.4 are placed as speakers round the window and heard through the room's HRTF, head-tracked."),
            ("HDR", "HDR10 and HLG are tone-mapped for the glasses."),
            ("Subtitles", "ASS, SRT and picture subtitles (PGS, VobSub), drawn in each eye of a 3D film and into an immersive one."),
            ("The usual, done properly", "Choice of sound track, speed without a change of pitch, lip-sync offset, resume, the next episode by itself."),
            ("Reads ahead like a browser", "About thirty seconds of a film over HTTP, in memory only. Paused, it stops downloading within a second."),
            ("Live Text on a paused frame", "Select, copy and translate the words in the picture. This needs hemera."),
            ("Controls that stay out of the way", "They hide after three seconds, paused or not, and moving your head never wakes them."),
        ],
        "open": ["<strong>Vibrefy is the server it is used with every day.</strong> Jellyfin, Emby and DLNA are built and were run against stand-ins only; no real one has been reached. Testers with those servers are very welcome.",
                 "Dolby Vision profile 5 shows the wrong colours. Raw AV1 streams cannot be seeked.",
                 "The surround placement has not been judged by ear by anyone but its author."],
        "story": ["SpatiReel began as the player of <a href=\"https://github.com/peprasetya/Vibrefy\">Vibrefy</a>, the author's own media server, and moved into Spatiand. Vibrefy is one kind of server among Jellyfin, Emby and DLNA, and it is the one that has been lived with. Vibrefy has no website yet; its source is on GitHub.",
                  "A film is drawn no larger than the glasses can show it: 1920 by 1080 for each eye. Anything more is heat."],
    },
    {
        "id": "spatiloupe", "head": "SpatiLoupe: pictures, stereo photographs, PDFs and 3D objects", "name": "SpatiLoupe", "what": "Pictures, PDFs, 3D",
        "one": "A viewer for pictures, stereo photographs, PDFs and 3D objects, with markup.",
        "lede": "What Preview is on a Mac, in the room: nearly every picture format, photographs in true depth, PDFs you can search and annotate, and 3D objects drawn once for each eye.",
        "shot": ("win/spatiloupe.jpg", "lake.jpg — SpatiLoupe", "SpatiLoupe on a photograph."),
        "numbers": [("98.5", "%", "of characters read correctly by Live Text in its test set")],
        "features": [
            ("Nearly every picture", "JPEG, PNG, WebP, BMP, TIFF, TGA, HEIF and HEIC, AVIF, JPEG 2000, JPEG XL, SVG, animated GIF, APNG and WebP, Radiance HDR and OpenEXR."),
            ("Stereo photographs", "MPO, side by side, crossed and over-under, found by name or by comparing the two halves. Swap the eyes, adjust the depth."),
            ("PDF", "Shown by SpatiMesh's own PDF viewer (Chromium's) inside SpatiLoupe's window: search, the outline, password-locked files, the pen, highlighter and a Text tool. Edits are saved over the file, or with Save as, and SpatiLoupe asks before a changed PDF is closed."),
            ("Pages, like Preview", "Insert pages from another PDF, a picture or a blank page; turn, move and delete them; undo."),
            ("3D objects in true stereo", "glTF and GLB, STL, 3MF and OBJ, with a renderer of its own: metal and roughness, normal maps, occlusion, emission, three lights, a soft shadow, and a separate view for each eye."),
            ("Markup", "Crop, text in any script, box, circle, arrow, seven colours, and 200 steps of undo."),
            ("Marks other programs can edit", "On a PDF, marks are saved as real annotations that Preview or Acrobat can change."),
            ("Saving keeps what was there", "16-bit depth, colour profiles, EXIF and HDR gain maps survive a save. It asks before replacing, and leaves no hidden copies."),
            ("Live Text", "Words in a picture can be selected across lines, right-to-left Arabic, vertical Japanese and skewed photographs included, then copied or translated. This needs hemera."),
            ("Remote files", "Opens files on remote storage and saves back to them."),
        ],
        "open": ["A glTF's animation and skinning are not played; Apple's spatial HEIC shows one eye.",
                 "Markup and Live Text were checked in headless rooms, not on a Deck, a Beam Pro, a Mac or in the glasses.",
                 "3D objects are drawn for a window assumed straight ahead, not yet for where your head really is."],
        "story": ["Live Text exists because its author could not copy one field off a photograph of an identity card."],
    },
    {
        "id": "spatipal", "head": "SpatiPal: a self-hosted AI assistant with a figure and a voice", "name": "SpatiPal", "what": "The assistant",
        "one": "An assistant with a figure in the room, a voice, and hands on your windows.",
        "lede": "Say its name. A pal answers aloud from where it stands, sees the window you are looking at, and can work any window the way a hand would: read, click, scroll, drag, type. It runs on models you host yourself.",
        "shot": ("win/spatipal-room.jpg", "Spati", "Spati, the built-in pal, waving beside its window in the headless room."),
        "frame": False,
        "numbers": [("1.6", "s", "from the end of your sentence to the first sound of the answer"), ("0.17", "s", "to the small model's first word"), ("0", "", "accounts with anybody's cloud needed")],
        "features": [
            ("Spati, and pals of your own", "Spati is the built-in pal: a small being made of cubes of light, neither he nor she, drawn by Spatiand itself. It is new, and comes with the next release: that of 2026-12-12 still has Pixel, a small robot, in its place. Any other is a folder you make: a name, a personality, a voice, a figure, its own chats, even its own models. A pal can be marked private."),
            ("Wakes on its name", "Or on a follow-up within about eight seconds. It can be spoken over, and told to stop."),
            ("Two minds", "A small, quick model answers at once and hands anything harder to a larger one by itself, while the figure shows it is thinking."),
            ("It sees what you see", "The picture of the window you are looking at first; its text only when you ask about more than is on screen."),
            ("Hands on windows", "It reads, clicks, right-clicks, scrolls, drags, types and presses keys through the room's own input, for any window. Closing a window or pressing Enter in a terminal waits for your yes."),
            ("A figure you can dress", "A VRM or GLB figure changes outfit, hair, colours, face and pose when you ask."),
            ("Moves made from words", "“Wave both arms” becomes a move, made by a motion model on hemera, and kept. Poses can be described in words too."),
            ("BVH animations", "Motion-capture files dropped in a pal's folder play as moves, poses or idling. The skeletons of CMU, Mixamo, Second Life, Unreal and Rigify are recognised by their bones' names."),
            ("It stays out of the way", "The figure stands beside its window, or in a corner where there is no room, and can be dragged elsewhere."),
            ("Kept between machines", "Chats and reminders are the same on every machine you have paired."),
        ],
        "open": ["The assistant has not been tried with a real voice in the glasses: echo cancelling and speaking over it were measured in a simulated room.",
                 "It is kept from SpatiKey's windows by their names, but can still click into a secret window; a flag in the protocol is wanted.",
                 "Generated moves let the feet slide, and fingers do not move. No real VRM file has been tried.",
                 "It needs <a href=\"/ai/\">hemera</a>. OpenAI's service cannot stand in for it today."],
        "story": ["Everything a pal hears, says and sees goes to a model router on a machine of your own. That is slower to set up than a key to somebody's cloud, and it is the point.",
                  "Latency was ten to twenty seconds at first. It is about 1.6 now, mostly by never making the model read the same instructions twice."],
    },
    {
        "id": "spatikey", "head": "SpatiKey: passwords and passkeys behind your fingerprint", "name": "SpatiKey", "what": "Passwords and passkeys",
        "one": "Passwords, passkeys and two-factor codes, in a vault that opens only to your fingerprint.",
        "lede": "An encrypted vault shared between your own devices. There is no master password to steal: it opens to a fingerprint, and a device with no sensor asks one that has.",
        "shot": ("win/spatikey.jpg", "SpatiKey", "SpatiKey, locked. One touch on a device with a sensor opens it."),
        "features": [
            ("Fingerprint only", "Touch ID through the Secure Enclave, or Android's strongest class of biometric. There is no master password and no PIN to fall back to."),
            ("Logins, passkeys, notes, codes", "Passkeys are WebAuthn's (ES256), and two-factor codes are the usual TOTP."),
            ("Each entry sealed by itself", "ChaCha20-Poly1305 under a key of its own, one padded file an entry, so two devices editing while apart lose nothing."),
            ("The key is never written down", "The vault's key is wrapped for each device with ECIES (P-256, AES-256-GCM)."),
            ("A recovery code, on paper", "Twenty-five characters, 125 bits, stretched with Argon2id."),
            ("Devices without a sensor ask one with", "A Deck or a Beam Pro asks a holder on the same network. Only the answer comes back, never the key."),
            ("Same network, proved", "Found by broadcast, spoken to over QUIC with pinned certificates, and never over a VPN."),
            ("Removing a device re-keys the vault", "And a new holder is added with six digits and a fresh touch."),
            ("In browsers", "Extensions for Chrome and Firefox. The site's address always comes from the browser, never from the page."),
            ("Typed for you", "“Type into this window” types a login into any window, and stops if focus moves."),
            ("A card in the glasses", "It says whose finger is wanted, and why."),
        ],
        "open": ["Not tried on hardware: a real touch, a Deck or Beam Pro asking a Mac over the air, any Android device with a sensor, a second Mac.",
                 "The browser extensions are installed by hand; they are not in the stores.",
                 "A device that was removed but is still linked for sync can bury entries. The risk is written down, not yet closed.",
                 "<strong>Do not put your only copy of anything in it yet.</strong>"],
        "story": ["Apple gives its own passkeys only to browsers that hold a paid entitlement it approves. A browser built at home cannot have one. So SpatiKey is a store of its own, and SpatiMesh's authenticator."],
    },
    {
        "id": "spatiworld", "head": "SpatiWorld: Second Life round you in XREAL glasses", "name": "SpatiWorld", "what": "Second Life, as the room", "repo": GH + "/SpatiWorld",
        "one": "A Second Life viewer that draws the world round you and turns it with your head.",
        "lede": "A fork of the Firestorm viewer that is not a window but the room itself: the world surrounds you in stereo, and your own windows float in front of it.",
        "features": [
            ("The world is the room", "It asks Spatiand to be the layer behind every window. Turn your head and you look round the world."),
            ("True stereo", "One picture of 3840 by 1080, an eye to each half, with its own user interface on two layers of depth and a cursor of its own."),
            ("From another computer", "It runs on a Linux machine with a proper GPU under <code>spatiand-host</code>, and is streamed to the glasses on a Deck, a Beam Pro or a Mac."),
            ("Your head is a camera", "Head yaw and pitch reach the viewer for its flycam, and your microphone feeds Second Life's voice."),
            ("Flat when there are no glasses", "Told that nobody is wearing glasses, it becomes an ordinary viewer in an ordinary window, without restarting."),
            ("Safe when the link drops", "If its host goes quiet, the world is taken away within three seconds rather than left frozen round you."),
            ("A bridge for builders", "A socket lets coding tools keep LSL scripts in step with the world and drive the viewer."),
        ],
        "numbers": [("76", "min", "one measured session: 159,349 frames, 12 lost"), ("11", "ms", "median round trip in that session"), ("0", "", "disconnections")],
        "open": ["It is built for one person's use and follows Firestorm's releases by hand. The download (7.2.5.81838, from <a href=\"https://github.com/peprasetya/SpatiWorld/releases/tag/spatiworld-7.2.5.81838\">its releases page</a>) has been started to its login screen on a computer with nothing of its author's, but not yet logged in from or worn; the author's own builds are of the same source.",
                 "It is a Second Life viewer: it needs a Second Life account of your own (or one on an OpenSim grid). It runs on 64-bit Linux (Ubuntu 22.04, Debian 12, SteamOS 3 or newer).",
                 "It does not log in by itself, by its author's wish.",
                 "Second Life is a trademark of Linden Research; SpatiWorld is a third-party viewer and is not affiliated with it."],
        "story": ["Second Life's joystick library overflows an array when a pad has more than eight axes, so the gamepad Spatiand shows a host has exactly eight, and the head shares one with a stick.",
                  "The viewer's sound library picks its own output device and ignores the system's. The host moves its streams afterwards, inside the audio graph."],
    },
    {
        "id": "spatiquake", "head": "SpatiQuake: Quake in stereo 3D through OpenXR", "name": "SpatiQuake", "what": "Quake, in stereo", "repo": GH + "/SpatiQuake",
        "one": "vkQuake with an OpenXR mode, as a game for Spatiand's own OpenXR runtime.",
        "lede": "Quake drawn once for each eye through Vulkan, with nothing in the engine that knows about Spatiand: it speaks plain OpenXR, and Spatiand's runtime answers. It is also how installing an application by dragging a file into the room came to exist.",
        "features": [
            ("Plain OpenXR", "Without a runtime it is ordinary vkQuake. With Spatiand's, it is two eyes of 1920 by 1080 and a third layer for menus."),
            ("Menus at arm's length", "Menus, the console and the status bar sit on a panel a metre and a half ahead; the crosshair is in the world."),
            ("Aim hold", "Hold the left trigger and the weapon stays on its point while your head looks elsewhere."),
            ("Turning", "Snap or smooth, and input through OpenXR actions."),
            ("Free game data", "It carries LibreQuake's data, so it plays without the original game."),
            ("One file to install", "A <code>.spatiapp</code> package, from <a href=\"https://github.com/peprasetya/SpatiQuake/releases\">its releases page</a>: drag it into the room and press the card that asks."),
            ("Ray-traced shadows", "Where the GPU can."),
        ],
        "open": ["<strong>It has not been worn.</strong> It was developed where there was no GPU: the two eyes were checked in screenshots, the runtime accepted every call, and the package installed in a headless room. Running it in a session on a Deck, or from a host to the glasses, with a pad in hand, is still to do.",
                 "Comfort and scale have not been judged by anybody wearing it. A tester with a Deck and glasses could be the first."],
        "story": ["SpatiQuake is the proof that the runtime is a runtime: an engine that was written for any OpenXR headset, running against glasses with forty degrees of view and a gamepad standing in for hands."],
    },
]


def _next(a):
    i = APPS.index(a)
    p, n = APPS[i - 1], APPS[(i + 1) % len(APPS)]
    return f'<div class="app-next"><a class="btn" href="/apps/{p["id"]}/">← {p["name"]}</a><a class="btn" href="/apps/{n["id"]}/">{n["name"]} →</a></div>'


def app_page(a):
    shot = ""
    if a.get("shot"):
        src, title, cap = a["shot"]
        if a.get("frame", True):
            pic = f'<div class="winframe tilt"><div class="bar"><span>{title}</span><i></i><i></i><i></i></div><img src="/assets/img/{src}" alt="{cap}" loading="lazy"></div>'
        else:
            pic = f'<div class="shot tilt"><img src="/assets/img/{src}" alt="{cap}" loading="lazy"></div>'
        shot = f'<figure class="rv" style="perspective:1400px">{pic}<figcaption>{cap}</figcaption></figure>'
    nums = ""
    if a.get("numbers"):
        nums = '<section style="padding-top:0"><div class="wrap grid g3" data-stagger>' + "".join(
            f'<div class="glass card stat rv"><div class="num grad"{(' data-count="' + n + '"') if n.replace(".", "", 1).isdigit() else ""}>{n}<small>{u}</small></div><p>{t}</p></div>' for n, u, t in a["numbers"]) + "</div></section>"
    feats = "".join(f'<div class="glass card rv"><h3>{t}</h3><p>{d}</p></div>' for t, d in a["features"])
    story = ""
    if a.get("story"):
        story = '<section><div class="narrow prose"><span class="eyebrow">Why it is this way</span>' + "".join(f"<p>{p}</p>" for p in a["story"]) + "</div></section>"
    opens = "".join(f"<li>{o}</li>" for o in a["open"])
    repo = f'<a class="btn" href="{a["repo"]}">Its source on GitHub</a>' if a.get("repo") else ""
    client = "It is a Wayland client of the room, speaking <code>spatiand_xr_v1</code>, on every system." if not a.get("repo") else "It lives in a repository of its own, beside Spatiand's."
    head = f"""<section class="page-head"><div class="wrap split">
<div><div class="app-head"><img src="/assets/img/apps/{a['id']}.svg" alt="" width="112" height="112"><div><span class="eyebrow" style="margin:0">{a['what']}</span><h1 style="margin:.15em 0 0">{a['name']}</h1></div></div>
<p class="lede">{a['lede']}</p><div class="btns"><a class="btn primary" href="/install/">Install</a>{repo}<a class="btn" href="/apps/">All the applications</a></div></div>
{shot or '<div class="glass card rv"><h3>No picture yet</h3><p>This one is the room itself rather than a window in it, and there is no honest picture to show from a headless test. One will be here when it has been photographed through the glasses.</p></div>'}
</div></section>"""
    return f"""{head}{nums}
<section style="padding-top:20px"><div class="wrap"><div class="sec-head rv"><span class="eyebrow">What it does</span><h2>{a['one']}</h2><p class="muted">{client}</p></div>
<div class="grid g3" data-stagger>{feats}</div></div></section>
{story}
<section><div class="wrap"><div class="honest rv"><span class="eyebrow">Said plainly</span><h2>What is not done, or not yet tried</h2><ul class="ticks open">{opens}</ul>
<p class="small muted" style="margin:0">If you have the hardware to try one of these, <a href="/testers/">you are wanted</a>.</p></div>
<div style="margin-top:40px">{_next(a)}</div></div></section>"""


def apps_index():
    tiles = "".join(f"""<a class="app-tile glass card rv" href="/apps/{a['id']}/"><img src="/assets/img/apps/{a['id']}.svg" alt="" width="72" height="72"><div><span class="what">{a['what']}</span><h3>{a['name']}</h3><p>{a['one']}</p></div></a>""" for a in APPS)
    return f"""<section class="page-head"><div class="wrap"><span class="eyebrow">The applications</span><h1>Made for a room, <span class="grad">not ported to one.</span></h1>
<p class="lede">Seven applications come with Spatiand, and two worlds to stand in live beside it. Every one is an ordinary Wayland client of the room that also speaks the room's own protocol, <code>spatiand_xr_v1</code>, the same on the Steam Deck, the Beam Pro and the Mac.</p></div></section>
<section style="padding-top:0"><div class="wrap"><div class="grid g2" data-stagger>{tiles}</div></div></section>
<section><div class="wrap split">
<div class="rv"><span class="eyebrow">One SDK, one protocol</span><h2>What an application can ask of a room</h2>
<p class="lede">An application that asks for nothing is an ordinary window and stays one. One that speaks <code>spatiand_xr_v1</code> can do what no desktop offers.</p>
<ul class="ticks">
<li><b>Two eyes from one buffer.</b> Side by side or top and bottom, at full resolution for each eye.</li>
<li><b>Be the room.</b> A 180° or 360° picture, or its own two eye views, drawn behind every window.</li>
<li><b>Know where the head is.</b> Head and eye poses in shared memory, read at the last moment before drawing, with no round trip.</li>
<li><b>Fade when nobody is looking.</b> The room hides an application's controls and brings them back on a glance. Moving your head is not attention.</li>
<li><b>Sound with a shape.</b> A sink of twelve channels for each window: mono to 7.1.4, placed as speakers round it.</li>
<li><b>Pictures without copying.</b> dmabuf on Linux, IOSurface on the Mac, hardware buffers on Android.</li>
<li><b>Be described.</b> <code>describe</code> tells dictation and the assistant what the focused field is.</li>
</ul>
<div class="btns"><a class="btn" href="https://github.com/peprasetya/spatiand/blob/master/docs/apps.md">Writing an application</a><a class="btn" href="https://github.com/peprasetya/spatiand/blob/master/crates/spatiand-proto/protocol/spatiand-xr-v1.xml">The protocol</a></div></div>
<div class="glass card rv"><h3>Other people's applications run too</h3><p>Anything that speaks Wayland is a window you can point at, move, resize, pin and close. X11 programs run through XWayland — VLC, Kodi, Firefox — and say on their title bars that they are not supported, because X11's idea of menus and screen positions does not survive being put in a room.</p>
<p>Games launched through Steam see one gamepad, whichever way you have laid out the controls. OpenXR games and viewers run on <a href="/remote/#openxr">Spatiand's own runtime</a>. On the Beam Pro, the phone's Android apps open as windows; on the Mac, the Mac's.</p>
<p>A third-party application can be installed by dragging a <code>.spatiapp</code> file into the room.</p></div>
</div></section>"""
