#!/usr/bin/env python3
"""What hangs beside a window, end to end in the snapshot room: `xdg_surface.set_window_geometry`
with `spatiand_xr_surface_v1.set_beside`, as the room's own client says them for a Mac's window
that is captured together with the menu, list or card its application hangs past its edge.

    python3 tools/beside-e2e.py [target/debug] [out-dir]

The client is this file itself (`--client`): Wayland written out by hand. It stands in for the
room's client for a host's window (`crates/spatiand/src/remote/client.rs`, `Part`), with pictures
known to the pixel. Its window is 640 by 420 -- red rising left to right, green top to bottom,
blue 40 -- and each key it is typed (the room's `key:` step) takes it to the next of:

  alone     the window, its whole picture.
  beside    a picture of 1000 by 700 with the window at (200, 100) in it and three things beside
            it (blue 255, red rising across each and green down it from 140): one hung past its right and bottom
            edges, one past its left edge and reaching into it, one past its top edge, over the
            title bar. Everything else in the picture is magenta, which is nothing: the corners
            between the window and what hangs beside it, which must never be seen.
  squeezed  the same 1000 by 700 squeezed into a picture of the window's size, 600 by 420 of it,
            said to be shown at 1000 by 700 (`wp_viewport`): what a capture hands over until it
            has been made to fit.
  corner    the window by itself in the corner of a picture still 1000 by 700 (the rest magenta),
            shown as 640 by 420: what a capture hands over when what hung beside it has gone.
  alone     again.

What is checked, in each: the picture the room has of the surface (`dump:`) is the one the
client handed over; the window is the same box of the room's view, to two pixels, throughout; no
magenta anywhere; what hangs beside it is seen past the edge where it is; the room's pointer aimed past the edge at one of them is told to
the client in the surface's own coordinates, and a press there is heard; aimed at the corner
between, it is on nothing of the window's; and the title bar's `⋯` still opens the window's menu
with something hung over the bar beside it.

Views are left in the out-dir (`*-view.png`), with the window's own picture (`*-window.png`).
Nothing of anyone else's is touched: a home, a settings folder and a runtime folder of the test's
own, no headset, no input devices; removed after. Scratch on disk (tools/scratch_dir.py).
"""
import mmap
import os
import select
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
from scratch_dir import scratch  # noqa: E402

W, H = 640, 420
# The picture with things beside the window, the window in it, and the things.
AW, AH = 1000, 700
WX, WY = 200, 100
BESIDE = [(700, 400, 300, 300), (0, 250, 260, 120), (410, 0, 180, 160)]
PHASES = ["alone", "beside", "squeezed", "corner", "alone"]
NOTHING = (255, 0, 255)


def buffer_fd(name):
    if hasattr(os, "memfd_create"):
        return os.memfd_create(name)
    fd, path = tempfile.mkstemp(prefix=name)
    os.unlink(path)
    return fd


def end_by_home(home):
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


def scene(x, y):
    """The colour at (x, y) of the picture with things beside the window."""
    for bx, by, bw, bh in BESIDE:
        if bx <= x < bx + bw and by <= y < by + bh:
            return ((x - bx) * 255 // (bw - 1), 140 + (y - by) * 115 // (bh - 1), 255)
    if WX <= x < WX + W and WY <= y < WY + H:
        return ((x - WX) * 255 // (W - 1), (y - WY) * 255 // (H - 1), 40)
    return NOTHING


def alone(x, y):
    return (x * 255 // (W - 1), y * 255 // (H - 1), 40)


def squeezed(x, y):
    """1000x700 squeezed to fit 640x420 keeping its shape: 600x420 of it, nearest pixels."""
    return scene(min(AW - 1, x * AW // 600), min(AH - 1, y * AH // 420)) if x < 600 else NOTHING


def corner(x, y):
    return alone(x, y) if x < W and y < H else NOTHING


def client(title):
    path = os.path.join(os.environ["XDG_RUNTIME_DIR"], os.environ.get("WAYLAND_DISPLAY", "wayland-0"))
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

    def fixed(*values):
        return u(*(int(round(v * 256)) for v in values))

    def string(text):
        data = text.encode() + b"\0"
        return u(len(data)) + data + b"\0" * (-len(data) % 4)

    buffer = b""

    def events(wait=None):
        """Events as they come; with `wait`, None when that many seconds pass with none."""
        nonlocal buffer
        while True:
            while len(buffer) >= 8:
                obj, word = struct.unpack("<II", buffer[:8])
                size, opcode = word >> 16, word & 0xFFFF
                if len(buffer) < size:
                    break
                body, buffer = buffer[8:size], buffer[size:]
                yield obj, opcode, body
            if wait is not None and not select.select([sock], [], [], wait)[0]:
                yield None
                continue
            # (A keymap comes with a descriptor; it is taken and closed.)
            data, ancillary, _, _ = sock.recvmsg(65536, socket.CMSG_SPACE(4 * 8))
            for level, kind, raw in ancillary:
                if level == socket.SOL_SOCKET and kind == socket.SCM_RIGHTS:
                    for n in range(len(raw) // 4):
                        os.close(struct.unpack_from("i", raw, n * 4)[0])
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
            globals_[body[8:8 + length - 1].decode()] = (name, struct.unpack("<I", body[-4:])[0])
        elif obj == 3:
            break
    say("the room's spatiand_xr_v1 is version", globals_.get("spatiand_xr_v1", (0, 0))[1])
    ids = iter(range(4, 1000))
    bound = {}
    for interface, version in [("wl_compositor", 4), ("wl_shm", 1), ("xdg_wm_base", 1), ("wl_seat", 5), ("wp_viewporter", 1), ("spatiand_xr_v1", 14)]:
        bound[interface] = next(ids)
        send(2, 0, u(globals_[interface][0]) + string(interface) + u(version, bound[interface]))  # wl_registry.bind
    compositor, shm, wm, seat = bound["wl_compositor"], bound["wl_shm"], bound["xdg_wm_base"], bound["wl_seat"]
    pointer, keyboard = next(ids), next(ids)
    send(seat, 0, u(pointer))  # wl_seat.get_pointer
    send(seat, 1, u(keyboard))  # wl_seat.get_keyboard
    surface, xdg_surface, toplevel, viewport, xr_surface = next(ids), next(ids), next(ids), next(ids), next(ids)
    send(compositor, 0, u(surface))  # wl_compositor.create_surface
    send(wm, 2, u(xdg_surface, surface))  # xdg_wm_base.get_xdg_surface
    send(xdg_surface, 1, u(toplevel))  # xdg_surface.get_toplevel
    send(toplevel, 2, string(title))  # xdg_toplevel.set_title
    send(bound["wp_viewporter"], 1, u(viewport, surface))  # wp_viewporter.get_viewport
    send(bound["spatiand_xr_v1"], 1, u(xr_surface, surface))  # spatiand_xr_v1.get_xr_surface
    send(surface, 6)  # wl_surface.commit

    def picture(name, pw, ph, colour):
        """A buffer of `pw` by `ph`, XRGB, whose pixel at (x, y) is `colour(x, y)` as (r, g, b)."""
        fd = buffer_fd(name)
        os.ftruncate(fd, pw * ph * 4)
        with mmap.mmap(fd, pw * ph * 4) as pixels:
            for y in range(ph):
                row = bytearray(pw * 4)
                for x in range(pw):
                    r, g, b = colour(x, y)
                    row[x * 4:x * 4 + 4] = bytes((b, g, r, 255))
                pixels.write(row)
        pool, made = next(ids), next(ids)
        send(shm, 0, u(pool) + u(pw * ph * 4), fds=[fd])  # wl_shm.create_pool
        os.close(fd)
        send(pool, 0, u(made, 0, pw, ph, pw * 4, 1))  # wl_shm_pool.create_buffer (xrgb8888)
        return made, pw, ph


    def region(rects):
        made = next(ids)
        send(compositor, 1, u(made))  # wl_compositor.create_region
        for x, y, w, h in rects:
            send(made, 1, u(x, y, w, h))  # wl_region.add
        return made

    def show(phase):
        """One commit: the picture, which part of it is shown at what size, the window in that,
        and what hangs beside the window."""
        if phase == "alone":
            made, pw, ph = picture(phase, W, H, alone)
            source, across, inside, beside = None, None, (0, 0, W, H), []
        elif phase == "beside":
            made, pw, ph = picture(phase, AW, AH, scene)
            source, across, inside, beside = None, None, (WX, WY, W, H), BESIDE
        elif phase == "squeezed":
            made, pw, ph = picture(phase, W, H, squeezed)
            source, across, inside, beside = (0, 0, 600, 420), (AW, AH), (WX, WY, W, H), BESIDE
        else:
            made, pw, ph = picture(phase, AW, AH, corner)
            source, across, inside, beside = (0, 0, W, H), (W, H), (0, 0, W, H), []
        if source:
            send(viewport, 1, fixed(*source))  # wp_viewport.set_source
            send(viewport, 2, u(*across))  # wp_viewport.set_destination
        else:
            send(viewport, 1, fixed(-1, -1, -1, -1))
            send(viewport, 2, u(-1, -1))
        send(xdg_surface, 3, u(*inside))  # xdg_surface.set_window_geometry
        if beside:
            made_region = region(beside)
            send(xr_surface, 18, u(made_region))  # spatiand_xr_surface_v1.set_beside
            send(made_region, 0)  # wl_region.destroy
        else:
            send(xr_surface, 18, u(0))
        send(surface, 1, u(made, 0, 0))  # wl_surface.attach
        send(surface, 9, u(0, 0, pw, ph))  # wl_surface.damage_buffer
        send(surface, 6)
        say(f"phase {phase}: a picture of {pw}x{ph} committed")

    at = -1
    for event in stream:
        obj, opcode, body = event
        if obj == 1 and opcode == 0:
            say("protocol error from the room:", body[:96])
        elif obj == wm and opcode == 0:
            send(wm, 3, body[:4])  # xdg_wm_base.pong
        elif obj == xdg_surface and opcode == 0:
            send(xdg_surface, 4, body[:4])  # xdg_surface.ack_configure
            if at < 0:
                at = 0
                show(PHASES[at])
            else:
                send(surface, 6)
        elif obj == toplevel and opcode == 1:
            say("asked to close")
            return
        elif obj == keyboard and opcode == 3:
            _, _, _, state = struct.unpack("<IIII", body[:16])
            if state == 1 and at + 1 < len(PHASES):
                at += 1
                show(PHASES[at])
        elif obj == pointer and opcode == 0:
            _, on, x, y = struct.unpack("<IIii", body[:16])
            say(f"pointer enter {x / 256:.1f} {y / 256:.1f} on {'the window' if on == surface else on}")
        elif obj == pointer and opcode == 1:
            say("pointer leave")
        elif obj == pointer and opcode == 2:
            _, x, y = struct.unpack("<Iii", body[:12])
            say(f"pointer motion {x / 256:.1f} {y / 256:.1f}")
        elif obj == pointer and opcode == 3:
            _, _, button, state = struct.unpack("<IIII", body[:16])
            say(f"pointer button {button:#x} {'down' if state else 'up'}")


def main():
    target = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else "target/debug")
    out = os.path.abspath(sys.argv[2] if len(sys.argv) > 2 else "target/beside-e2e")
    os.makedirs(out, exist_ok=True)
    room_bin = os.path.abspath(os.environ.get("BESIDE_ROOM") or os.path.join(target, "spatiand"))
    work = tempfile.mkdtemp(prefix="beside-e2e-", dir=scratch("beside-e2e"))
    failures = []
    me = f'"{sys.executable}" "{os.path.abspath(__file__)}" --client'

    def check(what, ok):
        print(("ok    " if ok else "FAIL  ") + what, flush=True)
        if not ok:
            failures.append(what)

    home = os.path.join(work, "home")
    os.makedirs(home)
    runtime = tempfile.mkdtemp(prefix="bse-", dir="/tmp")
    os.chmod(runtime, 0o700)
    launcher = os.path.join(work, "client.sh")
    client_log = os.path.join(out, "client.log")
    open(launcher, "w").write(f'#!/bin/sh\n{me} besidetest 2>>"{client_log}" &\nwait\n')
    os.chmod(launcher, 0o755)
    open(client_log, "w").close()
    view = lambda name: os.path.join(out, name)

    # A place in the window's own plane, as fractions of the window, for a place in the surface
    # of the picture with things beside it.
    def uv(x, y):
        return f"{(x - WX) / W:.4f},{(y - WY) / H:.4f}"

    mark = lambda n: f"wait:0.{n}"
    tag = lambda n: f"Wait(0.{n})"
    in_first = (850, 550)   # in what hangs past the right and bottom edges
    in_left = (60, 300)     # in what hangs past the left edge
    in_top = (500, 40)      # in what hangs past the top edge, over the title bar
    in_corner = (900, 200)  # right of the window, above the first: nothing
    in_window = (500, 300)
    steps = ["wait:4", "window:besidetest", "head:0,0", "wait:1"]
    for n, phase in enumerate(PHASES):
        name = f"{n}-{phase}"
        if n:
            steps += ["key:57", "wait:1.5"]
        steps += [mark(10 + n), f"view:{view(name + '-view.png')}", f"dump:{view(name + '-window.png')}"]
        # The pointer, by a ray: in the window, past its edge on each thing beside it, on nothing.
        steps += [f"raymove:{uv(*in_window)}", mark(20 + n), f"raymove:{uv(*in_first)}", mark(30 + n), f"raydown:{uv(*in_first)}", f"rayup:{uv(*in_first)}",
                  mark(40 + n), f"raymove:{uv(*in_left)}", mark(50 + n), f"raymove:{uv(*in_top)}", mark(60 + n), f"raymove:{uv(*in_corner)}", mark(70 + n)]
        if phase == "beside":
            # A press held in the window and carried out over what hangs beside it and beyond.
            steps += [f"raydown:{uv(*in_window)}", f"raymove:{uv(*in_first)}", f"raymove:{uv(1100, 800)}", f"rayup:{uv(1100, 800)}", mark(80 + n),
                      # The bar's own button, with something hung over the bar beside it.
                      "roombar:more", "roomclick", "wait:1", f"view:{view(name + '-menu.png')}", mark(90 + n), "control:b", "wait:1"]
    steps += ["wait:0.5"]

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
        "SPATIAND_SCREENSHOTS": os.path.join(work, "pictures"),
        "SPATIAND_RECORDINGS": os.path.join(work, "videos"),
        "LANG": "C.UTF-8",
        "EGL_PLATFORM": "surfaceless",
        "SPATIAND_BACKEND": "snapshot",
        "SPATIAND_SNAPSHOT": view("last.png"),
        "SPATIAND_SNAPSHOT_MODE": "flat",
        "SPATIAND_CLIENT": launcher,
        "SPATIAND_CLIENT_WAIT": "30",
        "SPATIAND_HMD": "null",
        "SPATIAND_INPUT": "off",
        "SPATIAND_MEDIA_MUTE": "1",
        "PIPEWIRE_RUNTIME_DIR": os.path.join(runtime, "no-sound"),
        "SPATIAND_STEPS": ";".join(steps),
        "RUST_LOG": "info",
    })
    log = os.path.join(out, "spatiand.log")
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
    lines = open(log, errors="replace").read().splitlines()
    heard = open(client_log, errors="replace").read().splitlines()

    check(f"the room ran its steps to the end (exit {status})", status == 0)
    check("nothing panicked", not any("panicked" in l for l in lines))
    check("no protocol error", not any("protocol error" in l for l in heard))
    check("the client went through every phase", [l.split("phase ")[1].split(":")[0] for l in heard if "phase " in l] == PHASES)

    def window_box(px, pw, ph):
        """The box of the window's own pixels in a view: blue about 40 with red and green its own."""
        xs, ys = [], []
        for y in range(0, ph):
            row = px[y]
            for x in range(0, pw):
                r, g, b = row[x][:3]
                if 30 <= b <= 50 and (r > 60 or g > 60) and abs(r - g) > 3:
                    xs.append(x)
                    ys.append(y)
        return (min(xs), min(ys), max(xs), max(ys)) if xs else None

    def beside_pixels(px, pw, ph, box):
        """How many pixels of blue 255 (what hangs beside) lie outside the window's box."""
        count = 0
        for y in range(ph):
            row = px[y]
            for x in range(pw):
                r, g, b = row[x][:3]
                if b >= 253 and g >= 138 and (r < 200 or g < 200) and not (box[0] <= x <= box[2] and box[1] <= y <= box[3]):
                    count += 1
        return count

    boxes = {}
    for n, phase in enumerate(PHASES):
        name = f"{n}-{phase}"
        # The window's own picture: the same size and the same pixels, whatever hangs beside it.
        try:
            pw, ph, px = read_png(view(name + "-window.png"))
        except (OSError, AssertionError) as e:
            check(f"{name}: the window's picture was written ({e})", False)
            continue
        # (`dump:` writes the surface's buffer: the picture as the client handed it over.)
        want, colour = {"alone": ((W, H), alone), "beside": ((AW, AH), scene), "squeezed": ((W, H), squeezed), "corner": ((AW, AH), corner)}[phase]
        wrong = 0
        if (pw, ph) == want:
            for y in range(0, ph, 3):
                for x in range(0, pw, 3):
                    if any(abs(a - b) > 1 for a, b in zip(px[y][x][:3], colour(x, y))):
                        wrong += 1
        check(f"{name}: the picture handed over is {want[0]}x{want[1]} ({pw}x{ph}) and what the client drew ({wrong} of every ninth pixel differ)",
              (pw, ph) == want and wrong == 0)
        vw, vh, vx = read_png(view(name + "-view.png"))
        box = window_box(vx, vw, vh)
        boxes[name] = box
        magenta = sum(1 for y in range(vh) for x in range(vw) if vx[y][x][0] > 100 and vx[y][x][2] > 100 and vx[y][x][1] * 2 < min(vx[y][x][0], vx[y][x][2]))
        check(f"{name}: nothing of the picture's corners is seen ({magenta} magenta pixels)", magenta == 0)
        hung = beside_pixels(vx, vw, vh, box) if box else 0
        if phase in ("beside", "squeezed"):
            check(f"{name}: what hangs beside the window is seen past its edge ({hung} pixels of it outside the window's box {box})", hung > 5000)
        else:
            check(f"{name}: nothing is seen beside the window ({hung} pixels)", hung == 0)

    # The client's pointer lines, by phase.
    by_phase, now = {}, None
    count = -1
    for l in heard:
        if "phase " in l:
            count += 1
            now = f"{count}-{l.split('phase ')[1].split(':')[0]}"
            by_phase[now] = []
        elif now and "pointer " in l:
            by_phase[now].append(l.split("pointer ", 1)[1])
    for n, phase in enumerate(PHASES):
        name = f"{n}-{phase}"
        got = by_phase.get(name, [])
        places = [tuple(float(v) for v in l.split()[1:3]) for l in got if l.startswith(("motion", "enter"))]
        near = lambda want, origin: any(abs(x - (want[0] - origin[0])) <= 1.5 and abs(y - (want[1] - origin[1])) <= 1.5 for x, y in places)
        # In the surface's own coordinates: from the picture's corner with things beside the
        # window, from the window's own corner without.
        origin = (0, 0) if phase in ("beside", "squeezed") else (WX, WY)
        check(f"{name}: the pointer in the window is told where it is in the surface ({in_window[0] - origin[0]}, {in_window[1] - origin[1]})", near(in_window, origin))
        if phase in ("beside", "squeezed"):
            for what, place in (("past the right and bottom edges", in_first), ("past the left edge", in_left), ("past the top edge, over the bar", in_top)):
                check(f"{name}: the pointer on what hangs {what} is told the surface's own {place}", near(place, origin))
            downs = [i for i, l in enumerate(got) if l.startswith("button 0x110 down")]
            pressed_at = None
            for i in downs:
                before = [l for l in got[:i] if l.startswith(("motion", "enter"))]
                if before:
                    x, y = (float(v) for v in before[-1].split()[1:3])
                    if abs(x - in_first[0]) <= 1.5 and abs(y - in_first[1]) <= 1.5:
                        pressed_at = (x, y)
            check(f"{name}: a press on it past the edge is heard there ({pressed_at})", pressed_at is not None and any(l.startswith("button 0x110 up") for l in got))
            check(f"{name}: the pointer on the corner between is not told to the window ({in_corner})", not near(in_corner, origin))
        else:
            for what, place in (("right and below", in_first), ("left", in_left), ("above", in_top)):
                check(f"{name}: with nothing beside the window the pointer past its edge ({what}) is not told to it", not near(place, origin))
        if phase == "beside":
            # Held in the window and carried out: told on, past everything, in the surface's own.
            check("1-beside: a press held in the window is told on past what hangs beside it (1100, 800)", near((1100, 800), origin))

    names = [f"{n}-{p}" for n, p in enumerate(PHASES)]
    first = boxes.get(names[0])
    for name in names[1:]:
        box = boxes.get(name)
        same = first and box and all(abs(a - b) <= 2 for a, b in zip(first, box))
        check(f"{name}: the window is where it was in the room's view, the same size ({box} against {first})", bool(same))
    part = [l for l in lines]
    at_menu = next((i for i, l in enumerate(part) if f"step: {tag(81)}" in l), None)
    after = part[at_menu:] if at_menu is not None else []
    check("1-beside: the bar's ⋯ is still the bar's with something hung over the bar beside it", any("its Some(More)" in l for l in after))
    check("1-beside: pressed, the window's own menu opens", any("the shell is in WindowMenu" in l for l in after))
    sizes = [l.split("window surface is ")[1] for l in lines if "window surface is " in l and "besidetest" in l]
    check(f"the room saw the window at one size throughout ({sizes})", len(sizes) == 1 and sizes[0].startswith(f"{W}x{H}"))

    shutil.rmtree(work, ignore_errors=True)
    print(f"views and logs in {out}")
    if failures:
        print(f"{len(failures)} FAILED")
        sys.exit(1)
    print("all passed")


if __name__ == "__main__":
    if len(sys.argv) > 2 and sys.argv[1] == "--client":
        client(sys.argv[2])
    else:
        main()
