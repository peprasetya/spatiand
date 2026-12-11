#!/usr/bin/env python3
"""Dragging between windows in the room, end to end, with no GPU, no display and no glasses.

The room's compositor (SPATIAND_BACKEND=snapshot) runs two SpatiShelf windows and SpatiMesh (the
Deck's Chromium, third_party/chromium), and SPATIAND_STEPS drags between them, the button held from
one window to the next as a wearer's would be:

    shelf-to-shelf   a file from one SpatiShelf onto a folder in another: moved there (the same
                     disk), the folder under the drop lit while it is over it
    shelf-to-mesh    a page from SpatiShelf onto SpatiMesh's tabs: opened in a new tab
    mesh-to-shelf    a picture out of a page in SpatiMesh onto a folder in SpatiShelf: saved there
                     by its name, byte for byte
    held             a drag still held when the room is photographed: its card in the room

    tools/spatiand-dnd-e2e.py [target/debug] [out-folder]

SpatiMesh is the Chromium program SPATIAND_CHROMIUM_BIN names (its FFmpeg found as its build finds
it, or by LD_LIBRARY_PATH); without one, shelf-to-mesh is left out and says so.
"""

import importlib.util
import os
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from scratch_dir import done, scratch  # noqa: E402  (a rig's files go on disk, not in /tmp's memory)

sys.dont_write_bytecode = True
here = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("e2e", os.path.join(here, "e2e_png.py"))
e2e = importlib.util.module_from_spec(spec)
spec.loader.exec_module(e2e)

SHELF = (1440, 900)
PAGE = '<!doctype html><title>Dropped page</title><body style="margin:0;background:#8f6bf2">dropped</body>'


# The dropped page's own colour, which Chromium draws it in.
VIOLET = (0x8F, 0x6B, 0xF2)


def shelf_at(x, y):
    return f"{x / SHELF[0]:.4f},{y / SHELF[1]:.4f}"


def main():
    target = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else "target/debug")
    out = os.path.abspath(sys.argv[2] if len(sys.argv) > 2 else "target/spatiand-dnd-e2e")
    os.makedirs(out, exist_ok=True)
    work = tempfile.mkdtemp(prefix="spatiand-dnd-e2e-", dir=scratch("spatiand-dnd-e2e"))
    home = os.path.join(work, "home")
    a, b = os.path.join(home, "A"), os.path.join(home, "B")
    os.makedirs(a)
    os.makedirs(os.path.join(b, "Inbox"))
    open(os.path.join(a, "letter.txt"), "w").write("hello")
    open(os.path.join(a, "page.html"), "w").write(PAGE)
    runtime = tempfile.mkdtemp(prefix="sde-", dir="/tmp")  # its sockets: short, and in memory
    # The first tile of each folder, at the top left of the pane; the files sort by name.
    first, second = shelf_at(450, 250), shelf_at(648, 250)

    def run(name, script, steps, snapshot):
        launcher = os.path.join(work, f"{name}.sh")
        open(launcher, "w").write("#!/bin/sh\n" + script + "wait\n")
        os.chmod(launcher, 0o755)
        env = dict(os.environ)
        env.update({
            "XDG_RUNTIME_DIR": runtime,
            "HOME": home,
            "EGL_PLATFORM": "surfaceless",
            "SPATIAND_BACKEND": "snapshot",
            "SPATIAND_SNAPSHOT": snapshot,
            "SPATIAND_CLIENT": launcher,
            "SPATIAND_STEPS": ";".join(steps),
            "RUST_LOG": "info",
        })
        env.pop("DISPLAY", None)
        log = os.path.join(out, f"spatiand-{name}.log")
        with open(log, "w") as f:
            subprocess.run([os.path.join(target, "spatiand")], env=env, stdout=f, stderr=subprocess.STDOUT, timeout=300)
        return open(log).read()

    shelf = os.path.join(target, "spatishelf")
    # The second program has its own connection to the room: the descriptor handed down is
    # the first's.
    two_shelves = f"{shelf} {a} &\nsleep 2\nenv -u SPATIAND_APP_FD {shelf} {b} &\n"
    lit = os.path.join(out, "shelf-over.png")
    log1 = run("shelf-to-shelf", two_shelves, [
        "wait:6", "window:A",
        f"down:{first}", f"move:{shelf_at(470, 260)}", f"move:{shelf_at(520, 280)}", "wait:1",
        "window:B", f"move:{shelf_at(900, 600)}", f"move:{shelf_at(455, 255)}", "wait:1", f"dump:{lit}",
        f"up:{shelf_at(455, 255)}", "wait:3",
    ], os.path.join(out, "room-shelf-to-shelf.png"))

    chromium = os.environ.get("SPATIAND_CHROMIUM_BIN", "")
    after = os.path.join(out, "mesh-after.png")
    log2 = None
    if chromium and os.path.exists(chromium):
        # Its own profile; no sandbox, which a test machine's AppArmor may not allow it to make.
        blank = os.path.join(work, "blank.html")
        open(blank, "w").write("<!doctype html><title>Drop here</title><body style='margin:0;background:#fff'>")
        mesh = (f"env -u SPATIAND_APP_FD {chromium} --ozone-platform=wayland --no-sandbox --no-first-run "
                f"--no-default-browser-check --password-store=basic --user-data-dir={os.path.join(work, 'mesh')} "
                f"file://{blank} 2>{os.path.join(out, 'chromium.log')} &\n")
        log2 = run("shelf-to-mesh", f"{shelf} {a} &\nsleep 2\n{mesh}", [
            "wait:12", "window:SpatiShelf",
            # page.html is first now that letter.txt has gone.
            f"down:{first}", f"move:{shelf_at(470, 260)}", f"move:{shelf_at(520, 280)}", "wait:1",
            # Chromium takes a drag only after it has asked the renderer about it, a moment and some
            # motion after it came in.
            "window:SpatiMesh", "move:0.5,0.5", "wait:1", "move:0.4,0.04", "wait:1", "move:0.35,0.035", "wait:1",
            "move:0.3,0.035", "wait:1", "up:0.3,0.035", "wait:6", f"dump:{after}",
        ], os.path.join(out, "room-shelf-to-mesh.png"))
        subprocess.run(["pkill", "-f", f"[u]ser-data-dir={os.path.join(work, 'mesh')}"])

    log4 = None
    picture = os.path.join(work, "site", "harbour.png")
    if chromium and os.path.exists(chromium):
        # A picture filling the page, so that wherever the press lands is on it.
        os.makedirs(os.path.dirname(picture))
        import struct, zlib

        def chunk(kind, data):
            return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

        rows = b"".join(b"\0" + bytes((0x2B, 0x9C, 0x6E)) * 64 for _ in range(64))
        open(picture, "wb").write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 64, 64, 8, 2, 0, 0, 0))
                                  + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))
        page = os.path.join(work, "site", "index.html")
        open(page, "w").write("<!doctype html><title>Pictures</title><body style='margin:0'>"
                              "<img src='harbour.png' style='width:100vw;height:100vh;display:block'>")
        mesh = (f"env -u SPATIAND_APP_FD {chromium} --ozone-platform=wayland --no-sandbox --no-first-run "
                f"--no-default-browser-check --password-store=basic --user-data-dir={os.path.join(work, 'mesh2')} "
                f"file://{page} 2>{os.path.join(out, 'chromium-out.log')} &\n")
        log4 = run("mesh-to-shelf", f"{shelf} {b} &\nsleep 2\n{mesh}", [
            "wait:12", "window:SpatiMesh",
            "move:0.5,0.6", "down:0.5,0.6", "move:0.51,0.61", "wait:1", "move:0.53,0.63", "wait:1", "move:0.56,0.66", "wait:1",
            "window:SpatiShelf", f"move:{shelf_at(900, 600)}", "wait:1", f"move:{shelf_at(455, 255)}", "wait:1",
            f"dump:{os.path.join(out, 'shelf-picture-over.png')}",
            f"up:{shelf_at(455, 255)}", "wait:4",
        ], os.path.join(out, "room-mesh-to-shelf.png"))
        subprocess.run(["pkill", "-f", f"[u]ser-data-dir={os.path.join(work, 'mesh2')}"])

    held = os.path.join(out, "room-held.png")
    log3 = run("held", two_shelves, [
        "wait:6", "window:A",
        f"down:{first}", f"move:{shelf_at(470, 260)}", f"move:{shelf_at(520, 280)}", "wait:1",
        "window:B", f"move:{shelf_at(900, 600)}", "wait:1",
    ], held)

    failures = []

    def check(what, ok):
        print(("ok    " if ok else "FAIL  ") + what)
        if not ok:
            failures.append(what)

    check("shelf-to-shelf: the room had a drag", "a drag began, with a picture" in log1)
    check("shelf-to-shelf: it was taken", "a drag ended: taken" in log1)
    check("shelf-to-shelf: the file is in the folder it was let go of over", os.path.exists(os.path.join(b, "Inbox", "letter.txt")))
    check("shelf-to-shelf: and not where it was (moved, on one disk)", not os.path.exists(os.path.join(a, "letter.txt")))
    if os.path.exists(lit):
        _, _, rows = e2e.read_png(lit)
        # The folder under the pointer, lit blue over its own green.
        blue = e2e.count(rows, 365, 170, 535, 335, lambda p: p[2] > p[1] + 25 and p[2] > 140)
        check(f"shelf-to-shelf: the folder under it lit ({blue} blue pixels)", blue > 4000)
    else:
        check("shelf-to-shelf: photographed while over the folder", False)
    if log2 is None:
        print("skip  shelf-to-mesh: no SpatiMesh Chromium (SPATIAND_CHROMIUM_BIN)")
    else:
        check("shelf-to-mesh: it was taken", "a drag ended: taken" in log2)
        if os.path.exists(after):
            w, h, rows = e2e.read_png(after)
            shown = e2e.count(rows, 0, 0, w, h, lambda p: e2e.near(p, VIOLET, 20))
            check(f"shelf-to-mesh: the page dropped on the tabs is open ({shown} of {w * h} pixels of it)", shown > w * h // 3)
        else:
            check("shelf-to-mesh: photographed after", False)
    if log4 is None:
        print("skip  mesh-to-shelf: no SpatiMesh Chromium (SPATIAND_CHROMIUM_BIN)")
    else:
        saved = os.path.join(b, "Inbox", "harbour.png")
        check("mesh-to-shelf: the room had a drag", "a drag began" in log4)
        check("mesh-to-shelf: it was taken", "a drag ended: taken" in log4)
        check("mesh-to-shelf: the picture is in the folder it was let go of over", os.path.exists(saved))
        check("mesh-to-shelf: byte for byte", os.path.exists(saved) and open(saved, "rb").read() == open(picture, "rb").read())
    if os.path.exists(held):
        w, h, rows = e2e.read_png(held)
        # The card hangs below and right of straight ahead, the middle of the picture: what is
        # dragged is page.html (letter.txt went into the Inbox), a page of code, whose colour
        # is a green nothing else there is.
        card = e2e.count(rows, w // 2 - 40, h // 2 - 40, w // 2 + 220, h // 2 + 220, lambda p: p[1] > p[0] + 30 and p[1] > p[2] + 10)
        check(f"held: the card in the room ({card} pixels of it)", card > 1500)
    else:
        check("held: the room photographed", False)

    done(work)
    shutil.rmtree(runtime, ignore_errors=True)
    print(f"pictures in {out}")
    if failures:
        print(f"{len(failures)} check(s) failed")
        sys.exit(1)


if __name__ == "__main__":
    main()
