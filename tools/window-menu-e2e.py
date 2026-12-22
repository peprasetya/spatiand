#!/usr/bin/env python3
"""A window's own menu, end to end in the snapshot room: the bar's `⋯`, the menu under it, what
each row does, and the mark beside the button.

    python3 tools/window-menu-e2e.py [target/debug] [out-dir]
    WM_CASES=menu,edge python3 tools/window-menu-e2e.py      some of the cases

The clients are this file itself (`--client <title> <w> <h> <blue> [sbs|popup|key]`): Wayland
written out by hand, a window whose picture is known to the pixel -- red rising left to right,
green top to bottom, one blue -- so that a picture of the window can be compared with what it
drew.

Cases:

  menu   Two windows. The `⋯` of the first pressed by the room's pointer opens the menu, and so
         does a secondary press on its title; B puts it away, and so does a press elsewhere.
         Pin (the mark lights; pressed, it unpins), Screenshot chosen with the D-pad and A (a
         file `spatiand-window-*.png` of the window's own size whose every pixel is the
         client's, no bar, no pointer, no other window), Record and its mark to stop it (an
         H.264 file `spatiand-window-*.mkv` of the window's size that ffprobe counts frames in),
         Show on screen (this room has a screen in name, `SPATIAND_SNAPSHOT_SCREEN`), Hide (gone
         from the room; the window list brings it back). Where the pin and the speaker were on
         the bar is bar.
  edge   A window by itself, narrower than its menu: the menu starts at the window's left edge
         and hangs past its right, and a row of it out there is chosen by the pointer.
  sbs    A window that says its buffer is a picture for each eye, side by side
         (`spatiand_xr_surface_v1.set_eye_layout`): its picture is the left eye's half.
  popup  A window with a menu of its own open (an `xdg_popup`): the menu is in the window's
         picture, where the application put it.
  sound  A window recorded while a tone plays into a sink the room is told is the window's
         (`SPATIAND_SNAPSHOT_WINDOW_SINK`, a null sink of the test's own): the recording's one
         sound track has the tone.

Views of the room are left in the out-dir: menu-bar.png (the bar), menu-open.png (the menu),
menu-pinned.png, menu-recording.png, edge-open.png; the window's picture, menu-window.png, its
recording, menu-window.mkv, and a frame of that, menu-window-frame.png.

Nothing of anyone else's is touched: a home, a settings folder and a runtime folder of the test's
own, no headset, no input devices, the shutter played into a sound server that is not there;
removed after. Scratch on disk (tools/scratch_dir.py).
"""
import glob
import mmap
import os
import shutil
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from e2e_png import read_png  # noqa: E402
from scratch_dir import done, scratch  # noqa: E402


def buffer_fd(name):
    """A file to share pixels through: a memfd on Linux, an unlinked file where there is none (a Mac)."""
    if hasattr(os, "memfd_create"):
        return os.memfd_create(name)
    fd, path = tempfile.mkstemp(prefix=name)
    os.unlink(path)
    return fd


def end_by_home(home):
    """Every process still there whose HOME is `home`, killed: read from /proc, or from `ps -E`
    where there is no /proc (a Mac, where it shows the environment of one's own processes)."""
    want = f"HOME={home}"
    if os.path.isdir("/proc"):
        for pid in filter(str.isdigit, os.listdir("/proc")):
            try:
                if any(v == want.encode() for v in open(f"/proc/{pid}/environ", "rb").read().split(b"\0")):
                    os.kill(int(pid), signal.SIGKILL)
            except OSError:
                pass
        return
    listing = subprocess.run(["ps", "-Eww", "-axo", "pid=,command="], capture_output=True, text=True).stdout
    for line in listing.splitlines():
        pid, _, rest = line.strip().partition(" ")
        if pid.isdigit() and int(pid) != os.getpid() and f" {want} " in f" {rest} ":
            try:
                os.kill(int(pid), signal.SIGKILL)
            except OSError:
                pass


def client(title, w, h, blue, kind=""):
    """A window titled `title`, `w` by `h`, drawn once: at (x, y) red is x*255//(w-1), green
    y*255//(h-1), blue `blue`. A `key` one closes at the first key it hears."""
    path = os.path.join(os.environ["XDG_RUNTIME_DIR"], os.environ.get("WAYLAND_DISPLAY", "wayland-0"))
    if os.environ.get("WAYLAND_SOCKET"):  # a connection somebody made for it, as libwayland takes one
        sock = socket.socket(fileno=int(os.environ["WAYLAND_SOCKET"]))
    else:
        sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        sock.connect(path)
    say = lambda *a: print(f"client {title}:", *a, file=sys.stderr, flush=True)

    def send(obj, opcode, body=b"", fds=()):
        msg = struct.pack("<II", obj, ((8 + len(body)) << 16) | opcode) + body
        if fds:
            sock.sendmsg([msg], [(socket.SOL_SOCKET, socket.SCM_RIGHTS, struct.pack(f"{len(fds)}i", *fds))])
        else:
            sock.sendall(msg)

    def u(*values):
        return b"".join(struct.pack("<I", v & 0xFFFFFFFF) for v in values)

    def string(text):
        data = text.encode() + b"\0"
        return u(len(data)) + data + b"\0" * (-len(data) % 4)

    buffer = b""

    def events():
        nonlocal buffer
        while True:
            while len(buffer) >= 8:
                obj, word = struct.unpack("<II", buffer[:8])
                size, opcode = word >> 16, word & 0xFFFF
                if len(buffer) < size:
                    break
                body, buffer = buffer[8:size], buffer[size:]
                yield obj, opcode, body
            data = sock.recv(65536)
            if not data:
                say("the room closed the connection")
                return
            buffer += data

    send(1, 1, u(2))  # wl_display.get_registry -> 2
    send(1, 0, u(3))  # wl_display.sync -> 3
    globals_ = {}
    stream = events()
    for obj, opcode, body in stream:
        if obj == 2 and opcode == 0:
            name, length = struct.unpack("<II", body[:8])
            globals_[body[8:8 + length - 1].decode()] = name
        elif obj == 3:
            break
    ids = iter(range(4, 100))
    bound = {}
    wanted = [("wl_compositor", 4), ("wl_shm", 1), ("xdg_wm_base", 1)] + {"sbs": [("spatiand_xr_v1", 1)], "key": [("wl_seat", 1)]}.get(kind, [])
    for interface, version in wanted:
        bound[interface] = next(ids)
        send(2, 0, u(globals_[interface]) + string(interface) + u(version, bound[interface]))  # wl_registry.bind
    compositor, shm, wm = bound["wl_compositor"], bound["wl_shm"], bound["xdg_wm_base"]
    surface, xdg_surface, toplevel = next(ids), next(ids), next(ids)
    send(compositor, 0, u(surface))  # wl_compositor.create_surface
    send(wm, 2, u(xdg_surface, surface))  # xdg_wm_base.get_xdg_surface
    send(xdg_surface, 1, u(toplevel))  # xdg_surface.get_toplevel
    send(toplevel, 2, string(title))  # xdg_toplevel.set_title
    if kind == "sbs":
        # A picture for each eye, the left eye's in the left half.
        xr_surface = next(ids)
        send(bound["spatiand_xr_v1"], 1, u(xr_surface, surface))  # spatiand_xr_v1.get_xr_surface
        send(xr_surface, 1, u(1))  # spatiand_xr_surface_v1.set_eye_layout(side_by_side)
    keyboard = None
    if kind == "key":
        keyboard = next(ids)
        send(bound["wl_seat"], 1, u(keyboard))  # wl_seat.get_keyboard
    send(surface, 6)  # wl_surface.commit

    def picture(name, pw, ph, rows):
        """A buffer of `pw` by `ph` whose rows of XRGB bytes `rows(y)` gives."""
        fd = buffer_fd(name)
        os.ftruncate(fd, pw * ph * 4)
        with mmap.mmap(fd, pw * ph * 4) as pixels:
            for y in range(ph):
                pixels.write(rows(y))
        pool, made = next(ids), next(ids)
        send(shm, 0, u(pool) + u(pw * ph * 4), fds=[fd])  # wl_shm.create_pool
        os.close(fd)
        send(pool, 0, u(made, 0, pw, ph, pw * 4, 1))  # wl_shm_pool.create_buffer (xrgb8888)
        return made

    def gradient(y):
        row = bytearray(w * 4)
        row[0::4] = bytes([blue]) * w
        row[1::4] = bytes([y * 255 // (h - 1)]) * w
        row[2::4] = bytes(x * 255 // (w - 1) for x in range(w))
        row[3::4] = b"\xff" * w
        return row

    attached = False
    popup_surface = popup_xdg = None
    popup_attached = False
    for obj, opcode, body in stream:
        if obj == 1 and opcode == 0:
            say("protocol error from the room:", body[:64])
        elif obj == wm and opcode == 0:
            send(wm, 3, body[:4])  # xdg_wm_base.pong
        elif obj == xdg_surface and opcode == 0:
            send(xdg_surface, 4, body[:4])  # xdg_surface.ack_configure
            if not attached:
                made = picture(title, w, h, gradient)
                send(surface, 1, u(made, 0, 0))  # wl_surface.attach
                send(surface, 2, u(0, 0, w, h))  # wl_surface.damage
                attached = True
                send(surface, 6)
                say("window committed")
                if kind == "popup":
                    # A menu of the window's, 100 by 60 of one colour, its top left at (50, 40).
                    positioner, popup_surface, popup_xdg, popup = next(ids), next(ids), next(ids), next(ids)
                    send(wm, 1, u(positioner))  # xdg_wm_base.create_positioner
                    send(positioner, 1, u(100, 60))  # set_size
                    send(positioner, 2, u(50, 40, 1, 1))  # set_anchor_rect
                    send(positioner, 3, u(5))  # set_anchor(top_left)
                    send(positioner, 4, u(8))  # set_gravity(bottom_right)
                    send(compositor, 0, u(popup_surface))
                    send(wm, 2, u(popup_xdg, popup_surface))
                    send(popup_xdg, 2, u(popup, xdg_surface, positioner))  # xdg_surface.get_popup
                    send(popup_surface, 6)
            else:
                send(surface, 6)
        elif popup_xdg is not None and obj == popup_xdg and opcode == 0:
            send(popup_xdg, 4, body[:4])
            if not popup_attached:
                made = picture(title + "-menu", 100, 60, lambda y: bytes([90, 200, 10, 255]) * 100)
                send(popup_surface, 1, u(made, 0, 0))
                send(popup_surface, 2, u(0, 0, 100, 60))
                popup_attached = True
                say("menu committed")
            send(popup_surface, 6)
        elif obj == toplevel and opcode == 1:
            say("asked to close")
            return
        elif keyboard is not None and obj == keyboard and opcode == 3:
            say("a key")
            return


def main():
    target = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else "target/debug")
    out = os.path.abspath(sys.argv[2] if len(sys.argv) > 2 else "target/window-menu-e2e")
    os.makedirs(out, exist_ok=True)
    room_bin = os.path.abspath(os.environ.get("WM_ROOM") or os.path.join(target, "spatiand"))
    work = tempfile.mkdtemp(prefix="window-menu-e2e-", dir=scratch("window-menu-e2e"))
    only = [c for c in os.environ.get("WM_CASES", "").split(",") if c]
    failures = []
    me = f'"{sys.executable}" "{os.path.abspath(__file__)}" --client'

    def check(what, ok):
        print(("ok    " if ok else "FAIL  ") + what, flush=True)
        if not ok:
            failures.append(what)

    def run(name, steps, clients, more_env=None):
        home = os.path.join(work, name, "home")
        os.makedirs(home)
        runtime = tempfile.mkdtemp(prefix="wme-", dir="/tmp")
        os.chmod(runtime, 0o700)
        launcher = os.path.join(work, name, "client.sh")
        client_log = os.path.join(out, f"{name}-client.log")
        # One after the other, so that the first named is the first opened.
        lines = "".join(f'{me} {c} 2>>"{client_log}" &\nsleep 1\n' for c in clients)
        open(launcher, "w").write(f"#!/bin/sh\n{lines}wait\n")
        os.chmod(launcher, 0o755)
        open(client_log, "w").close()
        env = dict(os.environ)
        for drop in ("DISPLAY", "WAYLAND_DISPLAY", "PROMPT_COMMAND", "ENV", "BASH_ENV", "SPATIAND_ASSIST_KEY"):
            env.pop(drop, None)
        env.update({
            "XDG_RUNTIME_DIR": runtime,
            "HOME": home,
            "XDG_CONFIG_HOME": os.path.join(home, ".config"),
            "XDG_CACHE_HOME": os.path.join(home, ".cache"),
            "XDG_DATA_HOME": os.path.join(home, ".local", "share"),
            "SPATIAND_APPS_CONFIG": os.path.join(home, "cfg"),
            "SPATIAND_SCREENSHOTS": os.path.join(work, name, "pictures"),
            "SPATIAND_RECORDINGS": os.path.join(work, name, "videos"),
            "LANG": "C.UTF-8",
            "EGL_PLATFORM": "surfaceless",
            "SPATIAND_BACKEND": "snapshot",
            "SPATIAND_SNAPSHOT": os.path.join(out, f"{name}.png"),
            "SPATIAND_SNAPSHOT_MODE": "flat",
            "SPATIAND_CLIENT": launcher,
            "SPATIAND_CLIENT_WAIT": "30",
            "SPATIAND_HMD": "null",
            "SPATIAND_INPUT": "off",
            "SPATIAND_MEDIA_MUTE": "1",
            # The shutter of a window's picture goes nowhere the owner would hear it.
            "PIPEWIRE_RUNTIME_DIR": os.path.join(runtime, "no-sound"),
            "SPATIAND_STEPS": ";".join(steps),
            "RUST_LOG": "info",
        })
        env.update(more_env or {})
        log = os.path.join(out, f"{name}-spatiand.log")
        with open(log, "w") as f:
            room = subprocess.Popen([room_bin], env=env, stdout=f, stderr=subprocess.STDOUT)
            try:
                status = room.wait(timeout=300)
            except subprocess.TimeoutExpired:
                room.kill()
                status = room.wait()
        time.sleep(1.5)
        end_by_home(home)
        shutil.rmtree(runtime, ignore_errors=True)
        return open(log, errors="replace").read().splitlines(), status

    def view(name):
        return os.path.join(out, name)

    def after(lines, marker):
        """The log from the step `marker` on."""
        at = next((n for n, l in enumerate(lines) if f"step: {marker}" in l), None)
        return [] if at is None else lines[at:]

    def between(lines, start, end):
        """The log from the n-th step whose text has `start` up to the next step that has `end`."""
        rest = after(lines, start)
        stop = next((n for n, l in enumerate(rest[1:], 1) if "step: " in l and end in l), len(rest))
        return rest[:stop]

    def has(lines, text):
        return any(text in l for l in lines)

    if not only or "menu" in only:
        w, h = 640, 400
        mark = lambda n: f"wait:0.{n}"  # a step that names a place in the log
        tag = lambda n: f"Wait(0.{n})"
        steps = [
            "wait:5", "window:wmtwo", "place:17", "window:wmone", "place:-6", "head:0,0", "wait:1", f"view:{view('menu-bar.png')}",
            # 1: the button, by the pointer.
            mark(11), "roombar:more", f"view:{view('menu-hover.png')}", "roomclick", "wait:1", "roomrow:2", f"view:{view('menu-open.png')}",
            # 2: B puts it away.
            mark(12), "control:b", "wait:1", f"view:{view('menu-closed.png')}",
            # 3: a secondary press on the title opens it; a press elsewhere puts it away.
            mark(13), "roombar:title", "roomrclick", "wait:1", "roomaim:0.5,0.97", "roomclick", "wait:1",
            # 4: where the pin and the speaker were is bar: a press there pins nothing.
            mark(14), "roombar:oldpin", "roomclick", "roombar:oldmute", "roomclick", "wait:1",
            # 5: Screenshot, by the D-pad and A, with the pointer left on the window.
            mark(15), "roombar:more", "roomclick", "wait:1", "control:down", "control:down", "control:a", "wait:2",
            # 6: Record; its mark; the mark pressed stops it.
            mark(16), "roombar:more", "roomclick", "wait:1", "roomrow:3", "roomclick", "wait:4", f"view:{view('menu-recording.png')}",
            "roombar:more", "roomclick", "wait:1", f"view:{view('menu-open-recording.png')}", "control:b", "wait:1",
            "roombar:mark", "roomclick", "wait:2",
            # 7: Show on screen; the mark takes it off.
            mark(17), "roombar:more", "roomclick", "wait:1", "roomrow:4", "roomclick", "wait:1", "roombar:mark", "roomclick", "wait:1",
            # 8: Pin; the mark unpins.
            mark(18), "roombar:more", "roomclick", "wait:1", "roomrow:0", "roomclick", "wait:1", "window:wmone", f"view:{view('menu-pinned.png')}",
            "roombar:mark", f"view:{view('menu-pinned-aimed.png')}", "roomclick", "wait:1", f"view:{view('menu-unpinned.png')}",
            # 9: Hide; the window list brings it back.
            mark(19), "window:wmone", "roombar:more", "roomclick", "wait:1", "roomrow:1", "roomclick", "wait:1", f"view:{view('menu-hidden.png')}",
            "command:switcher", "wait:1", "control:down", "control:up", f"view:{view('menu-switcher.png')}",
        ]
        # The list's rows are the windows, the one in use first: walk to the hidden one by name.
        steps += ["wait:0.21", "control:a", "wait:1", f"view:{view('menu-back.png')}", "wait:1"]
        lines, status = run("menu", steps, [f"wmone {w} {h} 40", "wmtwo 400 300 200"], more_env={"SPATIAND_SNAPSHOT_SCREEN": "1"})
        check(f"menu: the room ran its steps to the end (exit {status})", status == 0)
        check("menu: nothing panicked", not has(lines, "panicked"))

        part = between(lines, tag(11), tag(12))
        check("menu: the pointer on the bar's ⋯ is on the menu button", has(part, "its Some(More)"))
        check("menu: pressed, the window's own menu opens", has(part, "the shell is in WindowMenu"))
        check("menu: the pointer on its third row is on row 2", has(part, "the menu's row or bubble 2"))
        part = between(lines, tag(12), tag(13))
        check("menu: B puts it away", has(part, "the shell is in World"))
        part = between(lines, tag(13), tag(14))
        check("menu: a secondary press on the title opens the same menu", has(part, "a secondary press on a window's bar") and has(part, "the shell is in WindowMenu"))
        check("menu: a press elsewhere puts it away", has(part, "the menu's way back") and has(part, "the shell is in World"))
        part = between(lines, tag(14), tag(15))
        check("menu: where the pin and the speaker were is the bar (no button there)", sum("its Some(Title)" in l for l in part) >= 4 and not has(part, "pinning") and not has(part, "WindowMenu"))

        part = between(lines, tag(15), tag(16))
        check("menu: Screenshot chosen with the D-pad and A", has(part, "Screenshot is asked of window"))
        pictures = sorted(glob.glob(os.path.join(work, "menu", "pictures", "spatiand-window-*.png")))
        check(f"menu: one picture of the window saved beside the room's ({[os.path.basename(p) for p in pictures]})", len(pictures) == 1)
        if pictures:
            shutil.copy(pictures[0], view("menu-window.png"))
            pw, ph, px = read_png(pictures[0])
            check(f"menu: it has the window's own size, {w}x{h}, no bar ({pw}x{ph})", (pw, ph) == (w, h))
            wrong = 0
            if (pw, ph) == (w, h):
                for y in range(h):
                    for x in range(w):
                        r, g, b = px[y][x][:3]
                        if abs(r - x * 255 // (w - 1)) > 1 or abs(g - y * 255 // (h - 1)) > 1 or abs(b - 40) > 1:
                            wrong += 1
            check(f"menu: every pixel of it is what the client drew: no menu, pointer or other window ({wrong} differ)", (pw, ph) == (w, h) and wrong == 0)

        part = between(lines, tag(16), tag(17))
        check("menu: Record starts a recording of the window alone, at its size", has(part, f"recording Some(\"wmone\") alone, {w}x{h}"))
        check("menu: with it open again the row says Stop recording, and the mark is lit for it", has(part, "lit for Some(Record)"))
        check("menu: the mark pressed stops it", has(part, "the recording of a window stopped"))
        films = sorted(glob.glob(os.path.join(work, "menu", "videos", "spatiand-window-*.mkv")))
        check(f"menu: one recording of the window saved beside the room's ({[os.path.basename(p) for p in films]})", len(films) == 1)
        if films:
            shutil.copy(films[0], view("menu-window.mkv"))
            probe = subprocess.run(["ffprobe", "-v", "error", "-count_frames", "-select_streams", "v:0", "-show_entries",
                                    "stream=codec_name,width,height,nb_read_frames", "-of", "csv=p=0", films[0]], capture_output=True, text=True)
            got = [v for v in probe.stdout.strip().split(",") if v]
            check(f"menu: it is H.264 of the window's size with its frames decoded (codec,width,height,frames: {got})",
                  len(got) == 4 and got[0] == "h264" and (int(got[1]), int(got[2])) == (w, h) and 30 <= int(got[3]) <= 400)
            sound = subprocess.run(["ffprobe", "-v", "error", "-select_streams", "a", "-show_entries", "stream=codec_name,channels:stream_tags=title",
                                    "-of", "csv=p=0", films[0]], capture_output=True, text=True).stdout.strip().splitlines()
            check(f"menu: with one sound track, the window's ({sound})", len(sound) == 1 and "window" in sound[0])
            # A frame of it is the window: its middle pixel is the client's.
            frame = os.path.join(work, "menu", "frame.png")
            subprocess.run(["ffmpeg", "-v", "error", "-y", "-ss", "1", "-i", films[0], "-frames:v", "1", frame], capture_output=True)
            if os.path.exists(frame):
                shutil.copy(frame, view("menu-window-frame.png"))
                fw, fh, fpx = read_png(frame)
                corners = {(x, y): tuple(fpx[y][x][:3]) for x, y in [(8, 8), (w - 9, 8), (8, h - 9), (w - 9, h - 9), (w // 2, h // 2)]}
                # Loosely: the encoder's colours are a little off the screen's, as in the room's own recordings.
                off = [(k, v) for k, v in corners.items() if abs(v[0] - k[0] * 255 // (w - 1)) > 30 or abs(v[1] - k[1] * 255 // (h - 1)) > 30 or abs(v[2] - 40) > 30]
                check(f"menu: a frame of it is the window as the client drew it, the right way up ({corners})", (fw, fh) == (w, h) and not off)
            else:
                check("menu: a frame of it could be read", False)

        part = between(lines, tag(17), tag(18))
        check("menu: Show on screen puts this window on the device's screen", has(part, "on the device's screen is Some(\"wmone\")"))
        check("menu: its mark takes it off", has(part, "lit for Some(OnScreen)") and has(part, "on the device's screen is None"))
        part = between(lines, tag(18), tag(19))
        check("menu: Pin to the glass pins the window", has(part, "pinning wmone"))
        check("menu: its mark, pressed, unpins it", has(part, "lit for Some(Pin)") and has(part, "unpinning wmone"))
        part = after(lines, tag(19))
        check("menu: Hide puts the window away", has(part, "hiding wmone"))
        check("menu: the window list brings it back", has(part, "\"wmone\" is brought back") or has(part, "Some(\"wmone\") is brought back"))
        for name in ("menu-bar.png", "menu-open.png", "menu-pinned.png", "menu-recording.png"):
            check(f"menu: the view {name} was drawn", os.path.exists(view(name)))

    if not only or "edge" in only:
        steps = ["wait:5", "window:wmthin", "head:0,0", "wait:1", "roombar:more", "roomclick", "wait:1", "roomrow:0", f"view:{view('edge-open.png')}",
                 "roomrow:3", "roomclick", "wait:1"]
        lines, status = run("edge", steps, ["wmthin 180 520 90"])
        check(f"edge: the room ran its steps to the end (exit {status})", status == 0)
        spans = [l.split("spans ", 1)[1] for l in lines if "roomrow: the menu spans " in l]
        ok = False
        if spans:
            left, right = (float(v) for v in spans[0].split(" of ")[0].split(" to "))
            ok = left >= 0.0 and right > 1.0
        check(f"edge: a menu wider than its window starts inside the window's left edge and hangs past its right ({spans[:1]})", ok)
        check("edge: a row of it past the window's edge is still chosen by the pointer", has(lines, "Record is asked of window"))

    def window_picture(name, w, h, blue, expected, kind):
        """A window of `kind`, a picture of it taken from its menu: its size, and how many of its
        pixels are not what `expected(x, y)` says."""
        steps = ["wait:5", f"window:{name}", "head:0,0", "wait:1", f"view:{view(name + '-room.png')}",
                 "roombar:more", "roomclick", "wait:1", "roomrow:2", "roomclick", "wait:2"]
        lines, status = run(name, steps, [f"{name} {w} {h} {blue} {kind}"])
        pictures = sorted(glob.glob(os.path.join(work, name, "pictures", "spatiand-window-*.png")))
        if status != 0 or len(pictures) != 1:
            return None, None
        shutil.copy(pictures[0], view(f"{name}-window.png"))
        pw, ph, px = read_png(pictures[0])
        return (pw, ph), sum(1 for y in range(ph) for x in range(pw) if any(abs(a - b) > 1 for a, b in zip(px[y][x][:3], expected(x, y))))

    if not only or "sbs" in only:
        # A surface with a picture for each eye, side by side: the window's picture is the left
        # eye's, the left half of what the client drew.
        w, h = 640, 400
        size, wrong = window_picture("wmsbs", w, h, 70, lambda x, y: (x * 255 // (w - 1), y * 255 // (h - 1), 70), "sbs")
        check(f"sbs: a side-by-side window's picture is its left eye's half, {w // 2}x{h} ({size})", size == (w // 2, h))
        check(f"sbs: and every pixel of it is the left half of what the client drew ({wrong} differ)", wrong == 0)

    if not only or "popup" in only:
        # A window with a menu of its own open: the menu is in the window's picture, where it is.
        w, h = 640, 400
        def expected(x, y):
            return (10, 200, 90) if 50 <= x < 150 and 40 <= y < 100 else (x * 255 // (w - 1), y * 255 // (h - 1), 120)
        size, wrong = window_picture("wmpop", w, h, 120, expected, "popup")
        check(f"popup: the picture of a window with its own menu open has the window's size ({size})", size == (w, h))
        check(f"popup: with the menu in it where the application put it, and the window around it ({wrong} differ)", wrong == 0)

    if not only or "sound" in only:
        # A window's recording has the window's sound: the monitor of the sink its application
        # plays into, by the sink's name. Here a null sink of the test's own on the sound server
        # this user has, a tone played into it, and the room told to take it for the window's.
        if shutil.which("pw-cli") and subprocess.run(["pw-cli", "info", "0"], capture_output=True, timeout=10).returncode == 0:
            import math
            server = os.environ.get("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}")
            sink = f"spatiand-test-window-{os.getpid()}"
            node = "{ factory.name=support.null-audio-sink node.name=%s media.class=Audio/Sink object.linger=false audio.position=[FL FR] }" % sink
            tone = os.path.join(work, "tone.raw")
            with open(tone, "wb") as f:
                f.write(b"".join(struct.pack("<h", int(9000 * math.sin(2 * math.pi * 440 * n / 48000))) for n in range(48000 * 20)))
            sound = [subprocess.Popen(["pw-cli", "-m", "create-node", "adapter", node], stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)]
            time.sleep(1)
            # `state.restore-props`: the session manager would otherwise give the stream the
            # volume it remembers for pw-cat on this machine (deepmagpie: muted).
            sound.append(subprocess.Popen(["pw-cat", "--playback", "--raw", "--format", "s16", "--rate", "48000", "--channels", "1", "--target", sink,
                                           "-P", "{ state.restore-props=false }", tone], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
            time.sleep(1)
            try:
                steps = ["wait:5", "window:wmsound", "head:0,0", "wait:1", "roombar:more", "roomclick", "wait:1", "roomrow:3", "roomclick", "wait:5",
                         "roombar:mark", "roomclick", "wait:2"]
                lines, status = run("sound", steps, ["wmsound 640 400 150"], more_env={"PIPEWIRE_RUNTIME_DIR": server, "SPATIAND_SNAPSHOT_WINDOW_SINK": sink})
            finally:
                for p in reversed(sound):
                    p.send_signal(signal.SIGINT)
                    try:
                        p.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        p.kill()
            films = sorted(glob.glob(os.path.join(work, "sound", "videos", "spatiand-window-*.mkv")))
            check(f"sound: the room ran its steps and saved one recording (exit {status}, {[os.path.basename(p) for p in films]})", status == 0 and len(films) == 1)
            if films:
                shutil.copy(films[0], view("sound-window.mkv"))
                said = subprocess.run(["ffmpeg", "-v", "info", "-i", films[0], "-map", "0:a:0", "-af", "volumedetect", "-f", "null", "-"], capture_output=True, text=True).stderr
                mean = [l.split("mean_volume:", 1)[1].strip() for l in said.splitlines() if "mean_volume:" in l]
                check(f"sound: its one sound track has the tone played into the window's sink (mean volume {mean})", bool(mean) and float(mean[0].split()[0]) > -45.0)
        else:
            print("      sound: no PipeWire server answers here; a window's recording was not listened to", flush=True)

    done(work)
    print(f"\n{len(failures)} failed" if failures else "\nall passed")
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    if sys.argv[1:2] == ["--client"]:
        client(sys.argv[2], int(sys.argv[3]), int(sys.argv[4]), int(sys.argv[5]), *sys.argv[6:7])
    else:
        main()
