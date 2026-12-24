#!/usr/bin/env python3
"""SpatiLoupe's PDFs shown by SpatiMesh's viewer inside its window, end to end, with no GPU, no display
and no glasses.

The room's compositor (SPATIAND_BACKEND=snapshot) runs SpatiLoupe on a scratch folder holding two
PDFs and a picture. For a PDF SpatiLoupe keeps a place in its window and asks the room to start
SpatiMesh into it (spatiand_xr_embed_v1, ask_system open_embedded): the Chromium program
SPATIAND_CHROMIUM_BIN names, started by a run.sh of the test's own with a profile of its own. Each
case is a run of its own, the room photographed at its end (SPATIAND_SNAPSHOT), SpatiLoupe's own
picture along the way (dump:):

    shown     the PDF in SpatiMesh's viewer, in SpatiLoupe's window under SpatiLoupe's bar; the room's
              speech told it is a PDF shown by SpatiMesh, by name
    away      SpatiLoupe put away from its menu and shown again from the window list: SpatiMesh's
              window in its place told it is away with it and back with it (its page hidden and
              visible again, over DevTools with SPL_MESH_ARGS="--remote-debugging-port=<port>"),
              drawing again at once
    awaypage  the same with the SDK's embed example as the holder and a made-up page that moves
              in its place: SpatiMesh's pictures while away
    picture   the arrow key to the next file, a picture: the place let go of, SpatiMesh's window
              closed, the picture shown
    back      on to the picture and back: the PDF again, in a new place
    next      past the picture to the other PDF: that one shown, the first one's SpatiMesh closed
    resized   the window made smaller: the place follows it
    info      the info pane open: the viewer leaves its column
    early     back to the folder before SpatiMesh's window has come (SpatiMesh slowed): the place
              let go of at once, and SpatiMesh's window, when it comes naming that place, asked
              by the room to close -- no window of its own
    apart     a SpatiMesh too old for places (patch 0035 not in it: the SDK's example standing in,
              bound to spatiand_xr_v1 12 under SpatiMesh's application id): its window of its own
              left be, the room telling the place at once (refused), SpatiLoupe back at its folder
              saying so; and a SpatiMesh that opens nothing: after 60 s the view says so, with
              Open again
    keys      a press in the viewer gives SpatiMesh the keyboard (the arrow key there is not
              SpatiLoupe's: the PDF stays); a press on SpatiLoupe's bar gives it back (the arrow
              key goes to the picture)
    tools     a press on the viewer's annotate button: its tools' side panel, Chromium's own
    pinch     two fingers spreading over the viewer's page: the pinch is the page's, SpatiMesh's to
              zoom (the standard pinch), not SpatiLoupe's, which takes the room's pinch for a
              picture and has nothing to zoom in a PDF; and over a picture it is SpatiLoupe's
    pinchheld the fingers kept on the page while it zooms, in and then out: the page drawn at its
              new size while they are on, not only once they lift (the owner on the Mac,
              2026-12-24: zooming in, the page stayed at a size until the fingers lifted)
    scroll    a wheel turned over the viewer's page: the page drawn moved up (the PDF's band
              higher in the room's picture)
    closed    SpatiMesh ended under it: SpatiLoupe says so with Open again, and Open again shows it
              again
    remote    with a storage service (argument 3): a remote's PDF copied into SpatiLoupe's cache
              folder and shown from there
    sendback  with a storage service: the copy written over as SpatiMesh's viewer saves it (a new
              file renamed over it), sent back to the remote and said; and a copy saved again and
              again up to the moment SpatiLoupe is quit (Ctrl+Q): sent before it goes
    unsent    with a storage service: the copy saved while its remote cannot be written (its folder
              made read-only): said; gone on from and come back to, shown as it was saved and
              said to be; and SpatiLoupe quit: kept in the cache marked `.unsent`, the remote as it
              was. unsent-again: the PDF opened again by a new SpatiLoupe, the remote still not to
              be written: tried, said, and shown with the changes, not fetched over. unsent-sent: the remote
              to be written again and SpatiLoupe started on a folder of this machine: the copy
              sent as it starts, said at the folder's foot, the mark gone
    conflict  with a storage service: the remote's file changed behind SpatiLoupe after it was
              fetched, then the copy saved: the remote's file left as it is, the copy written
              beside it as "far away (edited).pdf", and said; a second save goes to that file
    viewersave  with a storage service and a SpatiMesh with the viewer's own Save (patches
              0040/0041, Chromium 159) driven over DevTools: page 1 of the remote's PDF turned with
              the viewer's page bar, its Save pressed -- the copy written, sent to the remote, said.
              Needs SPL_PDFEDIT (the folder of the 159 tests' pdfedit.py) and
              SPL_MESH_ARGS="--remote-debugging-port=<port>"
    saveas    the same, the viewer's Save as... (patch 0043) through the room's own chooser, beside
              the room: SpatiLoupe's copy's folder marked with the remote's folder it came from, so
              the chooser begins in scratch:Shared under the file's name (the room's describe, its
              picture). saveas-remote: Escape, nothing saved. saveas-replace: page 1 turned, Return,
              Replace -- sent over the remote's file by the chooser's sender; then page 2 turned and
              Save, which reaches the remote too. Needs SPL_PDFEDIT and SPL_MESH_ARGS
    pdfask    a SpatiMesh with patch 0042 (the viewer and its host say things to each other), page 1
              turned in the viewer over DevTools and not saved, as viewersave needs. With a storage
              service, on the remote's PDF: SpatiLoupe's arrow key to the next file asks "Save the
              changes to far away.pdf?" (the viewer hidden for it; its picture) and
              pdfask-save   Save: "Saving far away.pdf…" while the viewer saves (slowed to 6 s over
                            DevTools, for its picture), then the next file; the change on the
                            remote, SpatiMesh's window closed and its process gone
              pdfask-discard  Don't save: the next file, the remote as it was, the window gone
              pdfask-cancel   Cancel: still the PDF, still unsaved in the viewer
              pdfask-quit     Control-Q asks too; Save: SpatiLoupe quits once the viewer has
                            saved, the change sent to the remote before it goes, nothing left
              pdfask-pointer-save, -discard, -cancel  the same question answered by the room's
                            own pointer -- a ray aimed at SpatiLoupe's Save, Don't save or Cancel,
                            pressed and let go -- rather than its keys, and the same outcomes
              Without one: pdfask-readonly, a read-only PDF of this machine: Save is answered not
              saved, SpatiLoupe says why (its picture), Done, and the PDF stays, unsaved, the file
              untouched; pdfask-fallback, a host that never asks -- the SDK's example -- quitting
              with the PDF changed: the viewer saves over its file before its window closes, and
              SpatiMesh is gone; pdfask-lost, the same with the file read-only, and pdfask-hung,
              with the viewer's Save slowed past the browser's 20 s: closed all the same, the file
              as it was, and what was lost in SpatiMesh's log. SpatiMesh closing the window itself:
              pdfask-closewin, Control-Shift-W in it, and pdfask-quitmesh, SpatiMesh quitting as a
              whole (chrome://quit, as its menu's Exit): the viewer saves first, and SpatiMesh
              goes; pdfask-quitmesh-readonly, a read-only file: Chromium's own leave-page question
              asks in the place (the room's picture) and SpatiMesh waits on it; pdfask-quitmesh-stay,
              the same answered with Escape: SpatiMesh stays, the changes kept. Needs SPL_PDFEDIT
              and SPL_MESH_ARGS as viewersave does

    tools/spatiloupe-pdf-e2e.py [target/debug] [out-folder] [spatiand-storage]

SPL_CASES=shown,keys runs only those; SPL_ANNOTATE=u,v is where the viewer's annotate button is.

Nothing of anyone else's is touched: a home, a runtime folder and SpatiMesh profiles of the test's
own, removed after; the SpatiMesh processes it started are ended by their profile's path, and
looked for after.
"""

import base64
import importlib.util
import json
import os
import pathlib
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import threading
import time
import zlib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from scratch_dir import done, scratch  # noqa: E402  (a rig's files go on disk, not in /tmp's memory)

sys.dont_write_bytecode = True
here = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("e2e", os.path.join(here, "e2e_png.py"))
e2e = importlib.util.module_from_spec(spec)
spec.loader.exec_module(e2e)

CHROMIUM = os.environ.get("SPATIAND_CHROMIUM_BIN", "/media/shared/Linux/App/spatimesh-chromium/chromium/src/out/deck/chrome")
# More for SpatiMesh's command line: a DevTools port, for the viewersave case.
MESH_ARGS = os.environ.get("SPL_MESH_ARGS", "")

# The colours each file is made of, as the room draws them (red, green, blue).
ORANGE = (242, 140, 26)   # the first PDF's band
GREEN = (51, 178, 77)     # the second PDF's
VIOLET = (143, 107, 242)  # the picture


def write_pdf(path, rgb, words, pages=3):
    """A PDF of `pages` A4 pages, each a band of `rgb` and a line of `words` in Helvetica."""
    bodies = {1: b"<< /Type /Catalog /Pages 2 0 R >>", 3: b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"}
    kids, number = [], 4
    r, g, b = (c / 255 for c in rgb)
    for page in range(pages):
        content = (f"{r:.3f} {g:.3f} {b:.3f} rg 60 300 475 420 re f 0 0 0 rg BT /F1 40 Tf 60 760 Td ({words}, page {page + 1}) Tj ET").encode()
        bodies[number + 1] = b"<< /Length %d >>\nstream\n" % len(content) + content + b"\nendstream"
        bodies[number] = f"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 3 0 R >> >> /Contents {number + 1} 0 R >>".encode()
        kids.append(number)
        number += 2
    bodies[2] = f"<< /Type /Pages /Kids [{' '.join(f'{k} 0 R' for k in kids)}] /Count {pages} >>".encode()
    out, offsets = bytearray(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n"), {}
    for k in sorted(bodies):
        offsets[k] = len(out)
        out += f"{k} 0 obj\n".encode() + bodies[k] + b"\nendobj\n"
    xref, count = len(out), max(bodies) + 1
    out += f"xref\n0 {count}\n0000000000 65535 f \n".encode()
    for k in range(1, count):
        out += f"{offsets[k]:010d} 00000 n \n".encode()
    out += f"trailer\n<< /Size {count} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode()
    open(path, "wb").write(out)


def rotation(path, page=1):
    """How far page `page` of the PDF at `path` is turned, as pdfinfo says it ("90"); "?" if it
    cannot say."""
    info = subprocess.run(["pdfinfo", "-f", str(page), "-l", str(page), path], capture_output=True, text=True).stdout
    return next((line.split()[-1] for line in info.splitlines() if line.startswith(f"Page {page:>4} rot:")), "?")


def write_png(path, rgb, w=640, h=480):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    rows = b"".join(b"\0" + bytes(rgb) * w for _ in range(h))
    open(path, "wb").write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
                           + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))


def main():
    target = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else "target/debug")
    out = os.path.abspath(sys.argv[2] if len(sys.argv) > 2 else "target/spatiloupe-pdf-e2e")
    storage = os.path.abspath(sys.argv[3]) if len(sys.argv) > 3 else None
    os.makedirs(out, exist_ok=True)
    if not os.access(CHROMIUM, os.X_OK):
        print(f"no SpatiMesh Chromium at {CHROMIUM} (SPATIAND_CHROMIUM_BIN)")
        sys.exit(2)
    work = tempfile.mkdtemp(prefix="spatiloupe-pdf-e2e-", dir=scratch("spatiloupe-pdf-e2e"))
    home = os.path.join(work, "home")
    docs = os.path.join(home, "Docs")
    os.makedirs(docs)
    first, picture, second = os.path.join(docs, "1 report #1.pdf"), os.path.join(docs, "2 harbour.png"), os.path.join(docs, "3 letter.pdf")
    write_pdf(first, ORANGE, "A report")
    write_png(picture, VIOLET)
    write_pdf(second, GREEN, "A letter")
    remote_root = os.path.join(work, "remote")
    os.makedirs(os.path.join(remote_root, "Shared"))
    write_pdf(os.path.join(remote_root, "Shared", "far away.pdf"), GREEN, "From afar")
    remote_original = open(os.path.join(remote_root, "Shared", "far away.pdf"), "rb").read()
    write_png(os.path.join(remote_root, "Shared", "near.png"), VIOLET)
    loupe = os.path.join(target, "spatiloupe")
    logs = {}

    def run(name, opened, steps, during=None, environment=None, runtime=None, slow=0, mesh_is="patched", client=None):
        """One run of the room with SpatiLoupe on `opened`; `during(env, profile)` runs beside it.
        `runtime`, the runtime folder to run in, is the caller's to remove; else one of its own.
        `slow`: seconds SpatiMesh waits before it starts, as a slow machine's would. `mesh_is`:
        "patched", SpatiMesh as it is; "unpatched", one too old for places (before patch 0035) --
        the SDK's example as one (`--old-spatimesh`, bound to spatiand_xr_v1 12), which opens a
        window of its own; "nothing", a SpatiMesh that opens nothing at all. `client`: the room's
        client in SpatiLoupe's stead, a command line as the shell reads it."""
        # Short: the room's sockets go in it, and a socket's path has to fit.
        own_runtime = runtime is None
        runtime = runtime or tempfile.mkdtemp(prefix="spl2-", dir="/tmp")
        mesh = os.path.join(work, f"mesh-{name}")
        chromium = os.path.join(work, f"chromium-{name}")
        os.makedirs(chromium)
        runner = os.path.join(chromium, "run.sh")
        # Its log on stderr, warnings too (its own way is errors only), into <case>-chromium.log.
        start = (f'exec "{CHROMIUM}" --no-sandbox --no-first-run --no-default-browser-check '
                 f'--password-store=basic --enable-logging=stderr --user-data-dir="{mesh}" {MESH_ARGS} "$@" '
                 f'2>>"{os.path.join(out, name + "-chromium.log")}"\n')
        if mesh_is == "unpatched":
            # What a SpatiMesh too old for places is to the room: a window of SpatiMesh's
            # application id, naming no place, from a client bound to spatiand_xr_v1 before 13.
            start = (f'SPATIAND_XR_MOST=12 exec "{os.path.join(target, "examples", "embed")}" --old-spatimesh '
                     f'2>>"{os.path.join(out, name + "-chromium.log")}"\n')
        open(runner, "w").write("#!/bin/sh\n" + (f"sleep {slow}\n" + start if mesh_is != "nothing" else "exit 0\n"))
        os.chmod(runner, 0o755)
        launcher = os.path.join(work, f"{name}.sh")
        open(launcher, "w").write(f'#!/bin/sh\nexec {client}\n' if client else f'#!/bin/sh\nexec "{loupe}" "{opened}"\n')
        os.chmod(launcher, 0o755)
        env = dict(os.environ)
        for drop in ("DISPLAY", "WAYLAND_DISPLAY", "HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "http_proxy", "https_proxy", "all_proxy"):
            env.pop(drop, None)
        env.update({
            "XDG_RUNTIME_DIR": runtime,
            "HOME": home,
            "XDG_CONFIG_HOME": os.path.join(home, ".config"),
            "XDG_CACHE_HOME": os.path.join(home, ".cache"),
            "XDG_DATA_HOME": os.path.join(home, ".local", "share"),
            "EGL_PLATFORM": "surfaceless",
            "SPATIAND_BACKEND": "snapshot",
            "SPATIAND_SNAPSHOT": os.path.join(out, f"{name}.png"),
            "SPATIAND_CLIENT": launcher,
            "SPATIAND_CHROMIUM": chromium,
            "SPATIAND_HMD": "null",
            "SPATIAND_INPUT": "off",
            "SPATIAND_STEPS": ";".join(steps),
            "RUST_LOG": "info",
        })
        env.update(environment or {})
        apps = os.path.join(home, ".local", "share", "spatiand-apps.log")
        if os.path.exists(apps):
            os.remove(apps)
        log = os.path.join(out, f"{name}-spatiand.log")
        with open(log, "w") as f:
            room = subprocess.Popen([os.path.join(target, "spatiand")], env=env, stdout=f, stderr=subprocess.STDOUT)
            if during:
                threading.Thread(target=during, args=(env, mesh), daemon=True).start()
            try:
                room.wait(timeout=300)
            except subprocess.TimeoutExpired:
                room.kill()
                room.wait()
        # SpatiMesh, if anything of it is left: this run's only, by its profile -- and gone before the
        # next run begins (its many processes take a while to end, more under load).
        subprocess.run(["pkill", "-f", f"[u]ser-data-dir={mesh}"])
        if not mesh_gone(mesh, 30):
            print(f"note  {name}: SpatiMesh's processes still there 30 s after they were told to end", flush=True)
        said = open(apps, errors="replace").read() if os.path.exists(apps) else ""
        if os.path.exists(apps):
            shutil.copy(apps, os.path.join(out, f"{name}-apps.log"))
        logs[name] = (open(log, errors="replace").read(), said)
        if own_runtime:
            shutil.rmtree(runtime, ignore_errors=True)
        return logs[name]

    # Only some of the cases, by name (SPL_CASES=shown,keys): all, unless said. A group's name
    # (pdfask) wants each of its cases; one case's (pdfask-save), that one and its group.
    only = [c for c in os.environ.get("SPL_CASES", "").split(",") if c]

    def want(name):
        return not only or any(o in (name, name.split("-")[0]) or o.split("-")[0] == name for o in only)

    # The window is SpatiLoupe's, 1440 by 900: SpatiMesh's viewer under the bar, from 120 down.
    right, left, wait_mesh = "key:106", "key:105", "wait:14"
    if want("shown"):
        run("shown", first, [wait_mesh, "window:SpatiLoupe", "describe", "wait:1", f"dump:{os.path.join(out, 'shown-loupe.png')}"])
    # Put away from its menu and shown again from the window list: SpatiMesh's window inside the
    # place goes with SpatiLoupe's -- told xdg_toplevel `suspended` and back (the room's log, its
    # `drawn`), its page hidden meanwhile and visible after (document.visibilityState over DevTools,
    # when SPL_MESH_ARGS gives SpatiMesh a --remote-debugging-port), and drawn again at once.
    # (`away`, `awaypage`: the room's log and each run's page visibility, read over DevTools.)
    away_port = re.search(r"--remote-debugging-port=(\d+)", MESH_ARGS)
    away_seen = {}

    def away_case(name, opened, tab, client=None):
        """Put away from its menu and shown again from the window list, once SpatiMesh's window has
        come into the place (it may take half a minute): the page's visibility read as it came,
        away and back."""
        crq = os.environ.get("SPL_CRQ", "/media/shared/Linux/App/spatimesh-chromium/test/crq.py")
        came = os.path.join(work, f"{name}-came")
        away_seen[name] = []

        def visibility(env, profile):
            log = os.path.join(out, f"{name}-spatiand.log")
            until = time.time() + 150
            for wanted in ("a window is inside another's place now", " is told it is away", " is told it is shown again"):
                while time.time() < until and wanted not in open(log, errors="replace").read():
                    time.sleep(0.2)
                time.sleep(4 if wanted.startswith("a window") else 2.5)
                if away_port:
                    asked = subprocess.run([sys.executable, crq, away_port.group(1), f"tab:{tab}", "document.visibilityState"], capture_output=True, text=True, timeout=40)
                    away_seen[name].append((wanted.strip(), asked.stdout.strip()[-60:] or asked.stderr.strip()[-120:]))
                if wanted.startswith("a window"):
                    open(came, "w").close()

        holder = "Embed host" if client else "SpatiLoupe"
        steps = [f"waitfor:{came}", f"window:{holder}", "drawn", "wait:3", "drawn", "roombar:more", "roomclick", "wait:1", "roomrow:1", "roomclick", "wait:6", "drawn",
                 "command:switcher", "wait:1", "control:x", "wait:1", "command:switcher", "wait:5", "drawn", "places"]
        run(name, opened, steps, during=visibility, client=client)

    if want("away"):
        away_case("away", first, ".pdf")
    # The same with a page that moves -- a made-up animation, its pictures 60 a second -- inside the
    # SDK's embed example's place, as a web view inside another application's window.
    if want("awaypage"):
        moving = os.path.join(work, "moving.html")
        open(moving, "w").write("<!doctype html><title>Moving</title><canvas id=c width=400 height=300></canvas><script>"
                                "let n=0;const g=document.getElementById('c').getContext('2d');"
                                "(function f(){n++;g.fillStyle=`hsl(${n%360},70%,50%)`;g.fillRect(0,0,400,300);requestAnimationFrame(f)})();</script>")
        away_case("awaypage", first, "moving", client=f'"{os.path.join(target, "examples", "embed")}" --page "file://{moving}"')
    if want("picture"):
        run("picture", first, [wait_mesh, "window:SpatiLoupe", right, "wait:6"])
    if want("back"):
        run("back", first, [wait_mesh, "window:SpatiLoupe", right, "wait:4", left, wait_mesh])
    if want("next"):
        run("next", first, [wait_mesh, "window:SpatiLoupe", right, "wait:3", right, wait_mesh])
    if want("resized"):
        run("resized", first, [wait_mesh, "window:SpatiLoupe", "size:1000,700", "wait:5"])
    # The info pane open beside the viewer, which leaves its column.
    if want("info"):
        run("info", first, [wait_mesh, "window:SpatiLoupe", "key:23", "wait:4"])
    # Back to the folder a moment after SpatiMesh was asked, before its window has come (SpatiMesh
    # slowed by 8 seconds: the steps begin once SpatiLoupe has drawn, which may be 3 seconds after
    # it asked): the place let go of at once, and SpatiMesh's window, naming it when it comes, asked
    # by the room to close -- no window of its own in the room.
    if want("early"):
        run("early", first, ["wait:1.5", "window:SpatiLoupe", "key:1", "wait:18"], slow=8)
    # A SpatiMesh too old for places (the installed ones until the 159 build): it opens the PDF in a
    # window of its own and never comes into the place; the room tells the place so as that window
    # arrives, and SpatiLoupe lets the place go, leaves that window be and goes back to the folder,
    # which says so. And one that opens nothing at all: after 60 s the view says so, Open again.
    if want("apart"):
        run("apart", first, ["wait:8", "window:SpatiLoupe", "describe", "wait:1", f"dump:{os.path.join(out, 'apart-loupe.png')}"], mesh_is="unpatched")
        run("apart-nothing", first, ["wait:64", "window:SpatiLoupe", "describe", "wait:1", f"dump:{os.path.join(out, 'apart-nothing-loupe.png')}"], mesh_is="nothing")
    # A press in the viewer's page, then the arrow key: SpatiMesh's. A press on the bar, then the
    # arrow key: SpatiLoupe's, to the picture.
    if want("keys"):
        run("keys-mesh", first, [wait_mesh, "window:SpatiLoupe", "click:0.5,0.6", "wait:2", right, "wait:4"])
        run("keys-back", first, [wait_mesh, "window:SpatiLoupe", "click:0.5,0.6", "wait:2", "click:0.5,0.06", "wait:1", right, "wait:6"])
    if want("tools"):
        # Where the viewer's annotate button is, as fractions of SpatiLoupe's window: in the
        # viewer's bar, under the infobar Chromium shows for --no-sandbox (Chromium 157's layout).
        run("tools", first, [wait_mesh, "window:SpatiLoupe", f"click:{os.environ.get('SPL_ANNOTATE', '0.573,0.232')}", "wait:4"])
    # Two fingers spreading over the viewer's page: the pinch is the page's -- SpatiMesh's to zoom,
    # by the standard pinch -- not SpatiLoupe's, which takes the room's pinch for a picture and has
    # nothing to zoom in a PDF (asked first, it took the pinch and the page stayed as it was: the
    # owner on the Mac, 2026-12-23). The room photographed before the pinch (view:) and at the end.
    # And over a picture the pinch is SpatiLoupe's own, as it was.
    if want("pinch"):
        run("pinch", first, [wait_mesh, "window:SpatiLoupe", "move:0.5,0.6", "wait:1", f"view:{os.path.join(out, 'pinch-before.png')}",
                             "pinch:1.8", "wait:4"])
        run("pinch-picture", picture, ["wait:5", "window:SpatiLoupe", "move:0.5,0.6", "wait:1",
                                       f"view:{os.path.join(out, 'pinch-picture-before.png')}", "pinch:1.8", "wait:3"])
    # The fingers kept on while the page zooms in, then while it zooms out: the room photographed
    # before, while they are on and after they lift, each way.
    if want("pinchheld"):
        def view(what):
            return f"view:{os.path.join(out, f'pinchheld-{what}.png')}"
        run("pinchheld", first, [wait_mesh, "window:SpatiLoupe", "move:0.5,0.6", "wait:1", view("before"),
                                 "pinch:1.5,0", "wait:3", view("in-held"), "pinchend", "wait:3", view("in-lifted"),
                                 "pinch:0.7,0", "wait:3", view("out-held"), "pinchend", "wait:3", view("out-lifted")])
    # A wheel turned over the viewer's page: the page is drawn scrolled.
    if want("scroll"):
        run("scroll", first, [wait_mesh, "window:SpatiLoupe", "move:0.5,0.6", "wait:1", f"view:{os.path.join(out, 'scroll-before.png')}",
                              "scroll:0,150", "wait:3"])

    # SpatiMesh ended under it, 18 seconds in (killed): said, with Open again; pressed, shown again.
    def end_mesh(env, mesh):
        time.sleep(18)
        subprocess.run(["pkill", "-f", f"[u]ser-data-dir={mesh}"])
    if want("closed"):
        closed_steps = [wait_mesh, "window:SpatiLoupe", "wait:8", f"dump:{os.path.join(out, 'closed-loupe.png')}",
                        "click:0.5,0.585", wait_mesh]
        run("closed", first, closed_steps, during=end_mesh)

    if storage and (want("remote") or want("sendback") or want("unsent") or want("conflict") or want("viewersave") or want("saveas") or want("pdfask")):
        remote_case(run, storage, work, home, remote_root, out, want)
    if want("pdfask"):
        local_ask_cases(run, work, home, target, out, want)
        mesh_close_cases(run, work, home, out, want)

    failures = []

    def check(what, ok):
        print(("ok    " if ok else "FAIL  ") + what)
        if not ok:
            failures.append(what)

    def counted(name, colour, by=34):
        path = os.path.join(out, f"{name}.png")
        if not os.path.exists(path):
            return -1
        w, h, rows = e2e.read_png(path)
        return e2e.count(rows, 0, 0, w, h, lambda p: e2e.near(p, colour, by))

    def said(name):
        return logs.get(name, ("", ""))[1]

    def room_said(name):
        return logs.get(name, ("", ""))[0]

    asked = "SpatiMesh asked to show a PDF in a place in the window"
    if "shown" in logs:
        orange, violet = counted("shown", ORANGE), counted("shown", VIOLET)
        check("shown: SpatiMesh asked for the PDF in a place in SpatiLoupe's window", asked in said("shown"))
        check("shown: a window went inside the place", "a window is inside another's place now" in room_said("shown"))
        check(f"shown: the room's picture has the PDF's page ({orange} orange pixels), not the picture ({violet})", orange > 20000 and violet < 2000)
        check("shown: the room's speech is told a PDF shown by SpatiMesh, by name",
              "The PDF 1 report #1.pdf, shown by SpatiMesh's PDF viewer inside SpatiLoupe's window." in room_said("shown"))
        check("shown: no window of SpatiMesh's own in the room", "it stays a window of its own" not in room_said("shown"))

    for name in ("away", "awaypage"):
        if name not in logs:
            continue
        lines = [l.split("] ", 1)[-1] for l in room_said(name).splitlines()]
        told = [l for l in lines if " is told it is " in l or " drew again " in l]
        drawn = [json.loads(l.split("drawn: ", 1)[1]) for l in lines if l.startswith("drawn: ")]
        holder = "Embed host" if name == "awaypage" else "SpatiLoupe"
        print(f"      ({name}: the room said: {told}; drawn: {[{w['title'][:30]: (w['pictures'], w['hidden'], w['away']) for w in d} for d in drawn]}; the page: {away_seen.get(name)})")
        guest_away = [l for l in told if " is told it is away" in l and holder not in l]
        guest_back = [l for l in told if " is told it is shown again" in l and holder not in l]
        check(f"{name}: {holder} put away, SpatiMesh's window in its place is told it is away with it ({guest_away})", any(holder in l and "away" in l for l in told) and len(guest_away) == 1)
        # Both told; the holder draws nothing. What SpatiMesh draws in a place told it is away is
        # Chromium's: on 2026-12-23 a page that moves drew on at a third of its pace, its page left
        # visible (`the page` above) -- the toplevel's occlusion does not reach a place's page.
        away_drawn = drawn[2] if len(drawn) > 2 else []
        check(f"{name}: while it is, both are told they are away and the holder draws nothing ({away_drawn})",
              len(away_drawn) >= 2 and all(w["away"] for w in away_drawn) and all(w["pictures"] == 0 for w in away_drawn if w["hidden"]))
        print(f"      ({name}: SpatiMesh's window in the place drew {[w['pictures'] for w in away_drawn if not w['hidden']]} pictures in {[round(w['seconds'] or 0, 1) for w in away_drawn][:1]} s away, "
              f"{[w['pictures'] for w in (drawn[1] if len(drawn) > 1 else []) if w['title'] in [a['title'] for a in away_drawn if not a['hidden']]]} in the 3 s before)")
        check(f"{name}: shown again from the list, it is told it is back with it and draws at once ({guest_back}; {[l for l in told if 'drew again' in l]})",
              len(guest_back) == 1 and any("drew again" in l and holder not in l and int(l.split("drew again ")[1].split(" ms")[0]) < 1000 for l in told))
        after = drawn[3] if len(drawn) > 3 else []
        check(f"{name}: and both are on show after ({after})", len(after) >= 2 and not any(w["away"] or w["hidden"] for w in after))

    if "picture" in logs:
        orange, violet = counted("picture", ORANGE), counted("picture", VIOLET)
        check(f"picture: the picture shown ({violet} violet pixels), the PDF gone ({orange} orange)", violet > 20000 and orange < 2000)
        check("picture: SpatiMesh's window asked to close with its place, not gone on its own", "SpatiMesh's window has gone" not in said("picture"))
        check("picture: no window of SpatiMesh's own left in the room", "it stays a window of its own" not in room_said("picture"))

    if "back" in logs:
        orange, violet = counted("back", ORANGE), counted("back", VIOLET)
        check(f"back: the PDF shown again ({orange} orange pixels; {violet} violet)", orange > 20000 and violet < 2000)
        check("back: in a new place", said("back").count(asked) == 2)

    if "next" in logs:
        green, orange = counted("next", GREEN), counted("next", ORANGE)
        check(f"next: the other PDF shown ({green} green pixels), the first gone ({orange} orange)", green > 20000 and orange < 2000)
        check("next: no window of SpatiMesh's own left in the room", "it stays a window of its own" not in room_said("next"))

    if "resized" in logs and "shown" in logs:
        orange_small, orange_big = counted("resized", ORANGE), counted("shown", ORANGE)
        check(f"resized: the PDF still shown, smaller ({orange_small} orange pixels, {orange_big} before)", 5000 < orange_small < orange_big)

    def share(name, colour, by=34):
        """How much of the room's picture `name` is of `colour`: 0 to 1, or -1 with no picture."""
        path = os.path.join(out, f"{name}.png")
        if not os.path.exists(path):
            return -1
        w, h, rows = e2e.read_png(path)
        return e2e.count(rows, 0, 0, w, h, lambda p: e2e.near(p, colour, by)) / (w * h)

    if "pinch" in logs:
        before, after = share("pinch-before", ORANGE), share("pinch", ORANGE)
        check("pinch: over the viewer's page the pinch went to the page, as the standard pinch, not to SpatiLoupe",
              "sent as the standard pinch to the page in the window's place" in room_said("pinch"))
        check(f"pinch: SpatiMesh's viewer zoomed the PDF (its band {before:.3f} of the room's picture before, {after:.3f} after)",
              before > 0.01 and after > before * 1.3)
    if "pinch-picture" in logs:
        before, after = share("pinch-picture-before", VIOLET), share("pinch-picture", VIOLET)
        check("pinch: over a picture the pinch is SpatiLoupe's own", "the window zooms its content" in room_said("pinch-picture"))
        check(f"pinch: the picture zoomed ({before:.3f} of the room's picture before, {after:.3f} after)",
              before > 0.01 and after > before * 1.2)

    if "pinchheld" in logs:
        seen = {what: share(f"pinchheld-{what}", ORANGE) for what in ("before", "in-held", "in-lifted", "out-held", "out-lifted")}
        print("pinchheld: the PDF's band, of the room's picture: " + ", ".join(f"{k} {v:.4f}" for k, v in seen.items()))
        # Held, the fingers still move a little (a twentieth a second): the page drawn at the size
        # the viewer gives it then is near the one drawn once they lift. Stale, it is the size
        # the viewer last painted at, well short of it (the owner's "stuck on certain zoom").
        check(f"pinchheld: zooming in, the page drawn at its new size while the fingers are on ({seen['before']:.4f} before, "
              f"{seen['in-held']:.4f} held, {seen['in-lifted']:.4f} lifted)",
              seen["before"] > 0.01 and seen["in-lifted"] > seen["before"] * 1.3 and seen["in-held"] > seen["in-lifted"] * 0.9)
        check(f"pinchheld: zooming out, the page drawn at its new size while the fingers are on ({seen['out-held']:.4f} held, "
              f"{seen['out-lifted']:.4f} lifted)",
              0.01 < seen["out-lifted"] < seen["in-lifted"] / 1.3 and seen["out-held"] < seen["out-lifted"] * 1.1)

    def band_top(name, colour, x=0.6):
        """The first row from the top of the room's picture `name` where column `x` (a fraction of
        its width) is `colour`, or -1."""
        path = os.path.join(out, f"{name}.png")
        if not os.path.exists(path):
            return -1
        w, h, rows = e2e.read_png(path)
        return next((y for y in range(h) if e2e.near(rows[y][int(w * x)], colour, 34)), -1)

    if "scroll" in logs:
        before, after = band_top("scroll-before", ORANGE), band_top("scroll", ORANGE)
        check(f"scroll: the page drawn scrolled up by the wheel (the PDF's band from row {before} to {after})",
              before > 0 and 0 <= after < before - 20)

    if "info" in logs:
        orange, info = counted("info", ORANGE), os.path.join(out, "info.png")
        check(f"info: the PDF still shown beside the info pane ({orange} orange pixels)", orange > 15000)
        if os.path.exists(info) and "shown" in logs:
            # The viewer's right edge: the band's rightmost orange pixel, in from where it was.
            def rightmost(name):
                w, h, rows = e2e.read_png(os.path.join(out, f"{name}.png"))
                xs = [x for y in range(0, h, 6) for x in range(0, w, 3) if e2e.near(rows[y][x], ORANGE, 34)]
                return max(xs) if xs else 0
            narrow, wide = rightmost("info"), rightmost("shown")
            check(f"info: the viewer leaves the pane's column (the page's right edge at {narrow}, was {wide})", narrow < wide - 150)

    if "early" in logs:
        check("early: SpatiMesh asked, then the folder gone back to before its window came", asked in said("early"))
        check("early: its window, naming the place let go of, asked by the room to close as it came",
              "a window came for a place taken away before it did; it is asked to close" in room_said("early"))
        check("early: no window of SpatiMesh's own in the room", "it stays a window of its own" not in room_said("early"))
        orange = counted("early", ORANGE)
        check(f"early: the room shows the folder, no PDF ({orange} orange pixels)", orange < 2000)

    if "apart" in logs:
        check("apart: the room told the place a SpatiMesh too old for places opened it in a window of its own",
              "too old for places" in room_said("apart") and "SpatiMesh will not come into its place" in said("apart"))
        check("apart: no window went into the place", "a window is inside another's place now" not in room_said("apart"))
        check("apart: the old SpatiMesh's window of its own left be (not asked to close)", "asked to close" not in room_said("apart"))
        green = counted("apart", GREEN)
        check(f"apart: its window of its own in the room ({green} of its pixels)", green > 20000)
        check("apart: SpatiLoupe is back at the folder, saying SpatiMesh opened it in a window of its own",
              "describe: said" in room_said("apart") and "SpatiMesh opened 1 report #1.pdf in a window of its own" in room_said("apart"))
        check("apart: a SpatiMesh that opens nothing: after 60 s the place let go of, and said, with Open again",
              "did not come into its place in 60 s" in said("apart-nothing") and "SpatiMesh has not shown 1 report #1.pdf here." in room_said("apart-nothing"))
        check(f"apart: and nothing of the PDF in the room ({counted('apart-nothing', ORANGE)} orange pixels)", counted("apart-nothing", ORANGE) < 2000)

    if "keys-mesh" in logs:
        orange, violet = counted("keys-mesh", ORANGE), counted("keys-mesh", VIOLET)
        check(f"keys: after a press in the viewer the arrow key is SpatiMesh's: the PDF stays ({orange} orange, {violet} violet)", orange > 20000 and violet < 2000)
        orange, violet = counted("keys-back", ORANGE), counted("keys-back", VIOLET)
        check(f"keys: after a press on the bar the arrow key is SpatiLoupe's: the picture ({violet} violet, {orange} orange)", violet > 20000 and orange < 2000)

    if "tools" in logs:
        # The pen's swatches, Chromium's own Blue 2, Red 2, Green 2 and Yellow 2, in its side panel.
        swatches = [counted("tools", c, 24) for c in [(66, 133, 244), (234, 67, 53), (52, 168, 83), (251, 188, 4)]]
        check(f"tools: a press on the viewer's annotate button opened its tools, Chromium's pen colours there ({swatches} pixels)", all(n > 150 for n in swatches))

    if "closed" in logs:
        orange = counted("closed", ORANGE)
        check("closed: SpatiLoupe heard SpatiMesh's window go", "SpatiMesh's window has gone from its place" in said("closed"))
        check(f"closed: Open again showed it again ({orange} orange pixels)", orange > 20000 and said("closed").count(asked) == 2)

    if "sendback" in logs:
        saved = open(os.path.join(work, "saved-by-viewer.pdf"), "rb").read()
        check("sendback: the copy SpatiMesh's viewer saved is on the remote", open(os.path.join(work, "remote-after-sendback.pdf"), "rb").read() == saved)
        check("sendback: SpatiLoupe sent it", "sent to scratch:Shared/far away.pdf" in said("sendback"))
        check("sendback: and said so in its window", "Saved far away.pdf to scratch:Shared." in room_said("sendback"))
    if "sendback-quit" in logs:
        remote_file = os.path.join(work, "remote-after-sendback-quit.pdf")
        versions = sorted(f for f in os.listdir(work) if f.startswith("version-"))
        on_remote = open(remote_file, "rb").read()
        which = [v for v in versions if open(os.path.join(work, v), "rb").read() == on_remote]
        check(f"sendback-quit: saved again and again until the end ({len(versions)} saves), not sent while it kept changing",
              len(versions) > 5 and "saved by SpatiMesh's viewer; sending it" not in said("sendback-quit"))
        check(f"sendback-quit: sent as SpatiLoupe went ({which})", "before SpatiLoupe goes" in said("sendback-quit") and which)
        check("sendback-quit: nothing left unsent", "was not saved to its remote before SpatiLoupe went" not in said("sendback-quit"))

    def read(name):
        path = os.path.join(work, name)
        return open(path, "rb").read() if os.path.exists(path) else None

    if "unsent" in logs:
        saved, original = read("unsent-saved.pdf"), read("far away.original.pdf")
        marks = json.loads(read("unsent-marks.json") or b"{}")
        check("unsent: the save could not be sent, and SpatiLoupe said so in its window",
              "not sent to scratch:Shared/far away.pdf" in said("unsent") and "far away.pdf could not be saved to scratch:Shared" in room_said("unsent"))
        check("unsent: tried again as SpatiLoupe went, and what is left said in its log",
              "before SpatiLoupe goes" in said("unsent") and "scratch:Shared/far away.pdf was not saved to its remote before SpatiLoupe went" in said("unsent"))
        check("unsent: gone on from and come back to, it is shown as it was saved, and said to be",
              "far away.pdf is shown with changes of yours that were not saved to its remote before." in room_said("unsent"))
        check(f"unsent: the copy kept with the save in it, its folder marked .unsent ({marks.get('unsent')})",
              marks.get("unsent", {}).get("marked") is True and read("unsent-copy.pdf") == saved and saved is not None)
        check("unsent: the remote's file as it was", read("remote-after-unsent.pdf") == original)
    if "unsent-again" in logs:
        marks = json.loads(read("unsent-marks.json") or b"{}")
        orange, green = counted("unsent-again", ORANGE), counted("unsent-again", GREEN)
        check(f"unsent-again: opened again, shown with the changes ({orange} orange pixels), not the remote's ({green} green)", orange > 20000 and green < 2000)
        check("unsent-again: tried as SpatiLoupe started, and said that it could not be saved",
              "left unsent by an earlier SpatiLoupe; sending it to scratch:Shared/far away.pdf" in said("unsent-again")
              and "far away.pdf could not be saved to scratch:Shared" in room_said("unsent-again"))
        check(f"unsent-again: still marked, the copy as it was saved, the remote as it was ({marks.get('unsent-again')})",
              marks.get("unsent-again", {}).get("marked") is True and read("unsent-again-copy.pdf") == read("unsent-saved.pdf")
              and read("remote-after-unsent-again.pdf") == read("far away.original.pdf"))
    if "unsent-sent" in logs:
        marks = json.loads(read("unsent-marks.json") or b"{}")
        check("unsent-sent: the next SpatiLoupe to start, on a folder of this machine, sends what was left",
              "left unsent by an earlier SpatiLoupe; sending it to scratch:Shared/far away.pdf" in said("unsent-sent") and "sent to scratch:Shared/far away.pdf" in said("unsent-sent"))
        check("unsent-sent: and says so at the folder's foot", "Saved far away.pdf to scratch:Shared." in room_said("unsent-sent"))
        check("unsent-sent: the remote has the change", read("remote-after-unsent-sent.pdf") == read("unsent-saved.pdf") and read("unsent-saved.pdf") is not None)
        check(f"unsent-sent: the mark gone ({marks.get('unsent-sent')})", marks.get("unsent-sent", {}).get("marked") is False)

    if "conflict" in logs:
        d = json.loads(read("conflict-said.json") or b"{}")
        check(f"conflict: the remote's file, changed elsewhere after it was fetched, is left as it is ({d.get('beside')})", read("conflict-remote.pdf") == read("conflict-elsewhere.pdf") and read("conflict-elsewhere.pdf") is not None)
        check("conflict: the copy saved beside it as far away (edited).pdf",
              d.get("beside") == ["far away (edited).pdf", "far away.pdf", "near.png"] and "changed since it was opened; sent beside it as scratch:Shared/far away (edited).pdf" in said("conflict"))
        check("conflict: and said so in the window",
              "far away.pdf was changed in scratch:Shared since it was opened here. Your changes are saved beside it, as far away (edited).pdf." in room_said("conflict"))
        check("conflict: a second save goes to that file, and is said",
              read("conflict-edited.pdf") == read("conflict-saved-2.pdf") and read("conflict-saved-2.pdf") is not None
              and "sent to scratch:Shared/far away (edited).pdf" in said("conflict") and "Saved far away (edited).pdf to scratch:Shared." in room_said("conflict"))
        check(f"conflict: nothing left marked unsent ({d.get('marked')})", d.get("marked") is False)

    if "viewersave" in logs:
        drove = json.loads(open(os.path.join(work, "viewersave-said.json")).read())
        check(f"viewersave: the viewer was driven inside SpatiLoupe's place ({drove.get('error') or 'turned and saved'})", "saved" in drove)
        turned = rotation(os.path.join(work, "remote-after-viewersave.pdf"))
        check(f"viewersave: the remote's file has page 1 turned (rot {turned}), saved by the viewer's Save", turned == "90")
        check("viewersave: SpatiLoupe sent it", "sent to scratch:Shared/far away.pdf" in said("viewersave"))
        check("viewersave: and said so in its window", "Saved far away.pdf to scratch:Shared." in room_said("viewersave"))

    # The chooser's own words, as the room's describe step heard them: its folder on show.
    def chooser_described(name):
        return [l for l in room_said(name).splitlines() if "describe: said" in l and "Save as" in l]

    original_bytes = open(os.path.join(work, "far away.original.pdf"), "rb").read() if os.path.exists(os.path.join(work, "far away.original.pdf")) else None
    if "saveas-remote" in logs:
        d = json.loads(open(os.path.join(work, "saveas-remote-said.json")).read())
        check(f"saveas-remote: Save as... pressed in the viewer inside SpatiLoupe ({d.get('error') or 'asked'})", "asked" in d and "error" not in d)
        check(f"saveas-remote: SpatiLoupe's copy's folder stands for the remote's folder it came from ({d.get('marked')})", d.get("marked") == ["scratch:Shared"])
        described = chooser_described("saveas-remote")
        check(f"saveas-remote: the room's chooser began in scratch:Shared, under the file's name ({described[-1:]})",
              any("scratch:Shared" in l and "far away.pdf" in l for l in described))
        after = d.get("after") or {}
        check(f"saveas-remote: Escape there saved nothing (dirty {after.get('dirty')}, note {after.get('toast')!r}), the remote as it was",
              after.get("dirty") is False and not after.get("toast") and open(os.path.join(work, "remote-after-saveas-remote.pdf"), "rb").read() == original_bytes)
    if "saveas-replace" in logs:
        d = json.loads(open(os.path.join(work, "saveas-replace-said.json")).read())
        check(f"saveas-replace: page 1 turned and Save as... pressed ({d.get('error') or 'asked'})", "asked" in d)
        check("saveas-replace: the chooser began in scratch:Shared", any("scratch:Shared" in l for l in chooser_described("saveas-replace")))
        check(f"saveas-replace: Return, Replace: saved as (the viewer's note {((d.get('saved-as') or {}).get('toast'))!r})", "saved-as" in d)
        check(f"saveas-replace: sent over the remote's file by the chooser's sender (page 1 rot {d.get('remote-after-save-as')})",
              d.get("remote-after-save-as") == "90")
        again = d.get("saved-again") or {}
        check(f"saveas-replace: a later Save reaches the remote too (pages 1 and 2 rot {d.get('remote-after-save')}; the viewer: dirty {again.get('dirty')}, note {again.get('toast')!r})",
              d.get("remote-after-save") == ["90", "90"] and again.get("dirty") is False)

    def drove(name):
        path = os.path.join(work, f"{name}-said.json")
        return json.loads(open(path).read()) if os.path.exists(path) else {"error": "the viewer was never driven"}

    question = "Save the changes to far away.pdf? If you don't save them, they are lost."
    unplaced = "a window has no place in the room, so it is not drawn"
    for name in ("pdfask-save", "pdfask-discard", "pdfask-cancel", "pdfask-quit",
                 "pdfask-pointer-save", "pdfask-pointer-discard", "pdfask-pointer-cancel"):
        if name not in logs:
            continue
        d = drove(name)
        check(f"{name}: page 1 turned in SpatiMesh's viewer, not saved ({d.get('error') or 'turned'})", "turned" in d)
        check(f"{name}: the viewer told SpatiLoupe it has changes not saved", 'SpatiMesh\'s viewer says {"pdf":"unsaved","name":"far away.pdf"}' in said(name))
        check(f"{name}: SpatiLoupe asked: {question}", question in room_said(name))
        check(f"{name}: no window of SpatiMesh's left without a place", unplaced not in room_said(name))
    for name in ("pdfask-save", "pdfask-pointer-save"):
        if name not in logs:
            continue
        d, turned = drove(name), rotation(os.path.join(work, f"remote-after-{name}.pdf"))
        violet, green = counted(name, VIOLET), counted(name, GREEN)
        check(f"{name}: Save told the viewer to save, and SpatiLoupe said it was saving", 'SpatiMesh\'s viewer told {"do":"save"}' in said(name) and "Saving far away.pdf\u2026" in room_said(name))
        check(f"{name}: the viewer answered saved", 'SpatiMesh\'s viewer says {"pdf":"saved","name":"far away.pdf"}' in said(name) and "far away.pdf: saved by SpatiMesh's viewer" in said(name))
        check(f"{name}: the remote's file has page 1 turned (rot {turned}), sent by SpatiLoupe", turned == "90" and "sent to scratch:Shared/far away.pdf" in said(name))
        check(f"{name}: then the next file ({violet} violet pixels, {green} of the PDF)", violet > 20000 and green < 2000)
        check(f"{name}: SpatiMesh's window closed with its place, its process gone ({d.get('gone')})", d.get("gone") is True)
    for name in ("pdfask-discard", "pdfask-pointer-discard"):
        if name not in logs:
            continue
        d = drove(name)
        violet, green = counted(name, VIOLET), counted(name, GREEN)
        same = open(os.path.join(work, f"remote-after-{name}.pdf"), "rb").read() == open(os.path.join(work, "far away.original.pdf"), "rb").read()
        check(f"{name}: Don't save told the viewer to let its changes go, and it did", 'SpatiMesh\'s viewer told {"do":"discard"}' in said(name) and '"pdf":"discarded"' in said(name))
        check(f"{name}: the remote's file as it was ({same}), nothing sent", same and "sent to" not in said(name))
        check(f"{name}: then the next file ({violet} violet pixels, {green} of the PDF)", violet > 20000 and green < 2000)
        check(f"{name}: SpatiMesh's window closed with its place, its process gone ({d.get('gone')})", d.get("gone") is True)
    for name in ("pdfask-cancel", "pdfask-pointer-cancel"):
        if name not in logs:
            continue
        d = drove(name)
        violet, green = counted(name, VIOLET), counted(name, GREEN)
        check(f"{name}: Cancel told the viewer nothing", "SpatiMesh's viewer told" not in said(name))
        check(f"{name}: still the PDF, the viewer shown again ({green} of its pixels, {violet} violet)", green > 20000 and violet < 2000)
        check(f"{name}: still unsaved in the viewer ({d.get('dirty_after')})", d.get("dirty_after") is True)
    # Pressed by the room's pointer, not its keys: a ray down and up on SpatiLoupe's window, at the
    # button, after the question and with no key pressed after it.
    for name, button in (("pdfask-pointer-save", "Save"), ("pdfask-pointer-discard", "Don't save"),
                         ("pdfask-pointer-cancel", "Cancel")):
        if name not in logs:
            continue
        lines = room_said(name).splitlines()
        asked_at = next((i for i, l in enumerate(lines) if question in l), None)
        after = lines[asked_at:] if asked_at is not None else []
        rays = [l for l in after if "ray down:" in l or "ray up:" in l]
        on_loupe = len(rays) == 2 and all('the ray is on "' in l and "SpatiLoupe" in l.split("the ray is on", 1)[1] for l in rays)
        keys = [l for l in after if "step: Key(" in l]
        check(f"{name}: {button} pressed by the room's pointer, a ray aimed at it ({len(rays)} of down and up on SpatiLoupe), no key after the question ({len(keys)})",
              on_loupe and not keys)
    if "pdfask-quit" in logs:
        d, turned = drove("pdfask-quit"), rotation(os.path.join(work, "remote-after-pdfask-quit.pdf"))
        check("pdfask-quit: Save, then SpatiLoupe quit once the viewer had saved", 'SpatiMesh\'s viewer says {"pdf":"saved","name":"far away.pdf"}' in said("pdfask-quit"))
        check(f"pdfask-quit: the change sent to the remote before SpatiLoupe went (rot {turned})", turned == "90" and "before SpatiLoupe goes" in said("pdfask-quit"))
        check(f"pdfask-quit: nothing of SpatiMesh's left ({d.get('gone')})", d.get("gone") is True)
    if "pdfask-readonly" in logs:
        d = drove("pdfask-readonly")
        locked = os.path.join(home, "Locked", "locked.pdf")
        same = open(locked, "rb").read() == open(os.path.join(work, "locked.before.pdf"), "rb").read()
        orange, violet = counted("pdfask-readonly", ORANGE), counted("pdfask-readonly", VIOLET)
        why = "SpatiMesh's viewer could not save locked.pdf. \u201clocked.pdf\u201d is read-only, so it was left as it was. To keep the changes, save them somewhere else with Save as\u2026 in the viewer."
        check(f"pdfask-readonly: page 1 turned ({d.get('error') or 'turned'})", "turned" in d)
        check("pdfask-readonly: asked, and Save answered not saved", "Save the changes to locked.pdf?" in room_said("pdfask-readonly") and '"pdf":"not-saved"' in said("pdfask-readonly"))
        check("pdfask-readonly: SpatiLoupe said why", why in room_said("pdfask-readonly"))
        check(f"pdfask-readonly: the file untouched ({same}), still unsaved in the viewer ({d.get('dirty_after')})", same and d.get("dirty_after") is True)
        check(f"pdfask-readonly: still the PDF after Done ({orange} of its pixels, {violet} violet)", orange > 20000 and violet < 2000)
    asked_out = "without its leave-page question, which no one would have seen"
    for name, kept_as, logged in (("pdfask-fallback", "saved", "as its window inside a place closed, its changes were saved over its own file"),
                                  ("pdfask-lost", "as it was", "as its window inside a place closed, its changes could not be saved ("),
                                  ("pdfask-hung", "as it was", "as its window inside a place closed, the viewer did not save them in 20 s, and they are lost")):
        if name not in logs:
            continue
        d = drove(name)
        kept = os.path.join(home, name, "kept.pdf")
        turned, same = rotation(kept), open(kept, "rb").read() == open(os.path.join(work, f"{name}.before.pdf"), "rb").read()
        mesh_said = open(os.path.join(out, f"{name}-chromium.log"), errors="replace").read()
        check(f"{name}: page 1 turned in the SDK example's place ({d.get('error') or 'turned'})", "turned" in d)
        check(f"{name}: the viewer told its host, which never asks", 'host: the window inside says "{\\"pdf\\":\\"unsaved\\"' in said(name))
        if kept_as == "saved":
            check(f"{name}: the host quit, and the viewer saved over its file first (rot {turned}), said in SpatiMesh's log", turned == "90" and logged in mesh_said)
        else:
            check(f"{name}: the host quit; the file as it was (rot {turned}), and SpatiMesh's log says what was lost",
                  same and logged in mesh_said and "they are lost" in mesh_said and asked_out in mesh_said)
        # While the viewer saves, its window is there without a place: not for longer than that.
        within = 25 if name == "pdfask-hung" else 6
        check(f"{name}: SpatiMesh gone {d.get('gone_after')} s after its host (within {within} s)", d.get("gone") is True and d.get("gone_after", 99) <= within)
    # SpatiMesh closing the window inside the place itself, or quitting as a whole.
    for name in ("pdfask-closewin", "pdfask-quitmesh"):
        if name not in logs:
            continue
        d = drove(name)
        kept = os.path.join(home, name, "kept.pdf")
        mesh_said = open(os.path.join(out, f"{name}-chromium.log"), errors="replace").read()
        check(f"{name}: page 1 turned in SpatiMesh's viewer inside SpatiLoupe, not saved ({d.get('error') or 'turned'})", "turned" in d)
        check(f"{name}: {d.get('how')}", d.get("closing") is True)
        check(f"{name}: the viewer saved over its file before its window went (rot {rotation(kept)}), said in SpatiMesh's log",
              rotation(kept) == "90" and "as its window inside a place closed, its changes were saved over its own file" in mesh_said)
        check(f"{name}: SpatiMesh gone ({d.get('gone')}), its window gone from SpatiLoupe's place",
              d.get("gone") is True and "SpatiMesh's window has gone from its place" in said(name))
        check(f"{name}: no question asked, none answered unseen", "leave-page question" not in mesh_said)
    for name in ("pdfask-quitmesh-readonly", "pdfask-quitmesh-stay"):
        if name not in logs:
            continue
        d = drove(name)
        kept = os.path.join(home, name, "kept.pdf")
        same = open(kept, "rb").read() == open(os.path.join(work, f"{name}.before.pdf"), "rb").read()
        mesh_said = open(os.path.join(out, f"{name}-chromium.log"), errors="replace").read()
        check(f"{name}: page 1 turned ({d.get('error') or 'turned'}); SpatiMesh asked to quit ({d.get('closing')})", "turned" in d and d.get("closing") is True)
        check(f"{name}: the viewer could not save, and SpatiMesh's log says the leave-page question asks",
              "its changes could not be saved (" in mesh_said and "the page's leave-page question asks what becomes of them" in mesh_said)
        check(f"{name}: Chromium's own leave-page question asked ({d.get('question')}), not answered unseen",
              d.get("question") == "beforeunload" and asked_out not in mesh_said)
        if name.endswith("readonly"):
            check(f"{name}: SpatiMesh waits on it ({d.get('still_there')}), the file as it was ({same})", d.get("still_there") is True and same)
        else:
            check(f"{name}: Escape stayed -- SpatiMesh still there ({d.get('still_there')}), the changes still in the viewer ({d.get('dirty_after')}), the file as it was ({same})",
                  d.get("still_there") is True and d.get("dirty_after") is True and same)

    if "remote" in logs:
        green = counted("remote", GREEN)
        copies = os.path.join(work, "copies-after-remote")
        copied = [os.path.join(d, f) for d, _, fs in os.walk(copies) for f in fs if f == "far away.pdf"]
        check(f"remote: copied into SpatiLoupe's cache ({copied})", len(copied) == 1 and open(copied[0], "rb").read() == remote_original)
        check(f"remote: shown from its copy ({green} green pixels)", green > 20000)

    # **Nothing of the test is left running** -- once what it ended has had its time to go (2026-12-24:
    # looked at a second after the last run, it found SpatiMesh's processes still on their way out,
    # under load, and called them left behind). Waited for, 30 s at most; what is still there then
    # is named.
    gone_by = time.time() + 30
    left_over = subprocess.run(["pgrep", "-f", work], capture_output=True, text=True).stdout.split()
    while left_over and time.time() < gone_by:
        time.sleep(0.5)
        left_over = subprocess.run(["pgrep", "-f", work], capture_output=True, text=True).stdout.split()
    named = subprocess.run(["ps", "-o", "pid=,comm=", "-p", ",".join(left_over)], capture_output=True, text=True).stdout.split("\n") if left_over else []
    check(f"nothing of the test is left running ({[n.strip() for n in named if n.strip()]})", not left_over)
    done(work)
    print(f"pictures and logs in {out}")
    sys.exit(1 if failures else 0)


def remote_case(run, storage, work, home, remote_root, out, want):
    """A remote's PDF: a storage service of the test's own -- its own runtime folder, remotes file
    and token, nobody else's service or remotes -- with an rclone alias remote over a scratch
    folder; SpatiLoupe opened on scratch:Shared/far away.pdf, in the same runtime folder, where it
    finds that service."""
    bindir = os.path.join(work, "bin")
    os.makedirs(bindir)
    shutil.copy(storage, os.path.join(bindir, "spatiand-storage"))
    conf = os.path.join(work, "remotes.conf")
    open(conf, "w").write(f"[scratch]\ntype = alias\nremote = {remote_root}\n")
    runtime = tempfile.mkdtemp(prefix="spl2-", dir="/tmp")
    env = dict(os.environ)
    for drop in ("DISPLAY", "HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "http_proxy", "https_proxy", "all_proxy"):
        env.pop(drop, None)
    env.update({"XDG_RUNTIME_DIR": runtime, "HOME": home, "SPATIAND_STORAGE_CONFIG": conf})
    service = subprocess.Popen([os.path.join(bindir, "spatiand-storage")], env=env, stdin=subprocess.DEVNULL,
                               stdout=open(os.path.join(out, "storage.log"), "w"), stderr=subprocess.STDOUT, start_new_session=True)
    try:
        for _ in range(100):
            if os.path.exists(os.path.join(runtime, "spatiand-storage.json")):
                break
            time.sleep(0.1)
        if want("remote"):
            run("remote", "scratch:Shared/far away.pdf", ["wait:18", "window:SpatiLoupe", "describe", "wait:1"],
                environment={"SPATIAND_STORAGE_CONFIG": conf}, runtime=runtime)
            # The cache as this run left it, for its checks: the runs after it change it.
            copies = os.path.join(home, ".cache", "spatiloupe", "remote")
            if os.path.isdir(copies):
                shutil.copytree(copies, os.path.join(work, "copies-after-remote"))
        if want("sendback"):
            sendback_case(run, work, home, conf, runtime)
        if want("unsent"):
            unsent_case(run, work, home, conf, runtime)
        if want("conflict"):
            conflict_case(run, work, home, conf, runtime)
        if want("viewersave"):
            viewer_save_case(run, work, home, conf, runtime)
        if want("saveas"):
            save_as_cases(run, work, home, conf, runtime, out, want)
        if want("pdfask"):
            viewer_ask_case(run, work, home, conf, runtime, out, want)
    finally:
        service.terminate()
        try:
            service.wait(timeout=10)
        except subprocess.TimeoutExpired:
            service.kill()
        shutil.rmtree(runtime, ignore_errors=True)


def sendback_case(run, work, home, conf, runtime):
    """What SpatiMesh's viewer saves into a remote's copy goes back to the remote. The viewer's
    Save (patch 0040) writes a new file beside the copy and renames it over it; this stands in for
    it, so that SpatiLoupe's side is tested with any SpatiMesh."""
    copies = os.path.join(home, ".cache", "spatiloupe", "remote")

    def the_copy(within=40):
        """The copy once it is made: in its key's folder, not the hidden one it is made in."""
        for _ in range(within * 10):
            keys = [k for k in (os.listdir(copies) if os.path.isdir(copies) else []) if not k.startswith(".")]
            found = [os.path.join(copies, k, "far away.pdf") for k in keys if os.path.isfile(os.path.join(copies, k, "far away.pdf"))]
            if found:
                return found[0]
            time.sleep(0.1)
        return None

    def save_over(copy, source):
        part = os.path.join(os.path.dirname(copy), ".far away.pdf.part")
        shutil.copy(source, part)
        os.replace(part, copy)

    def save_once(env, mesh):
        copy = the_copy()
        if copy:
            time.sleep(4)
            saved = os.path.join(work, "saved-by-viewer.pdf")
            write_pdf(saved, ORANGE, "Saved by the viewer")
            save_over(copy, saved)

    # The steps begin once SpatiLoupe has drawn; a copy found changed is looked at again a second
    # later and sent if it is the same then: written every 0.4 s it never is, until SpatiLoupe is
    # quit with Ctrl+Q.
    def save_again_and_again(env, mesh):
        copy = the_copy()
        if not copy:
            return
        apps = os.path.join(home, ".local", "share", "spatiand-apps.log")
        for i in range(120):
            said = open(apps, errors="replace").read() if os.path.exists(apps) else ""
            if "before SpatiLoupe goes" in said:
                break
            version = os.path.join(work, f"version-{i:03d}.pdf")
            write_pdf(version, ORANGE, f"Version {i:03d}")
            save_over(copy, version)
            time.sleep(0.4)

    # The remote's file as it was before each run.
    original = os.path.join(work, "remote", "Shared", "far away.pdf")
    kept = os.path.join(work, "far away.original.pdf")
    shutil.copy(original, kept)
    # Asked what the window says a few times over: it is said for five seconds, from a moment that
    # depends on how fast the copy came.
    run("sendback", "scratch:Shared/far away.pdf", ["wait:3", "window:SpatiLoupe"] + ["describe", "wait:1.5"] * 10 + ["wait:4"],
        during=save_once, environment={"SPATIAND_STORAGE_CONFIG": conf}, runtime=runtime)
    shutil.copy(original, os.path.join(work, "remote-after-sendback.pdf"))
    shutil.rmtree(copies, ignore_errors=True)
    shutil.copy(kept, original)
    run("sendback-quit", "scratch:Shared/far away.pdf", ["wait:18", "window:SpatiLoupe", "keydown:29", "key:16", "keyup:29", "wait:6"],
        during=save_again_and_again, environment={"SPATIAND_STORAGE_CONFIG": conf}, runtime=runtime)
    # The remote's file as this run left it, for its checks: the runs after it put it back.
    shutil.copy(original, os.path.join(work, "remote-after-sendback-quit.pdf"))


def copy_of(home, within=40):
    """A remote's far away.pdf as SpatiLoupe has copied it into its cache, once it is there."""
    copies = os.path.join(home, ".cache", "spatiloupe", "remote")
    for _ in range(within * 10):
        keys = [k for k in (os.listdir(copies) if os.path.isdir(copies) else []) if not k.startswith(".")]
        found = [os.path.join(copies, k, "far away.pdf") for k in keys if os.path.isfile(os.path.join(copies, k, "far away.pdf"))]
        if found:
            return found[0]
        time.sleep(0.1)
    return None


def save_over(copy, source):
    """As SpatiMesh's viewer saves: a new file beside the copy, renamed over it."""
    part = os.path.join(os.path.dirname(copy), ".far away.pdf.part")
    shutil.copy(source, part)
    os.replace(part, copy)


def unsent_case(run, work, home, conf, runtime):
    """A save that cannot reach its remote is kept, and sent by the next SpatiLoupe to start. The
    remote is an alias over a folder of the test's: made read-only, nothing can be written into
    it, while what is there can still be asked about and read."""
    copies = os.path.join(home, ".cache", "spatiloupe", "remote")
    shared = os.path.join(work, "remote", "Shared")
    original = os.path.join(shared, "far away.pdf")
    kept = os.path.join(work, "far away.original.pdf")
    if not os.path.exists(kept):
        shutil.copy(original, kept)
    shutil.rmtree(copies, ignore_errors=True)
    shutil.copy(kept, original)
    saved = os.path.join(work, "unsent-saved.pdf")
    write_pdf(saved, ORANGE, "Saved while the remote was away")
    marks = {}
    environment = {"SPATIAND_STORAGE_CONFIG": conf}
    quit_keys = ["keydown:29", "key:16", "keyup:29", "wait:6"]

    def after(name):
        """How the cache and the remote were left by the run `name`."""
        copy = copy_of(home, within=1)
        marks[name] = {"marked": bool(copy) and os.path.exists(os.path.join(os.path.dirname(copy), ".unsent")),
                       "folder": sorted(os.listdir(os.path.dirname(copy))) if copy else None}
        if copy:
            shutil.copy(copy, os.path.join(work, f"{name}-copy.pdf"))
        shutil.copy(original, os.path.join(work, f"remote-after-{name}.pdf"))
        open(os.path.join(work, "unsent-marks.json"), "w").write(json.dumps(marks))

    def save_unreachable(env, mesh):
        copy = copy_of(home)
        if copy:
            time.sleep(4)
            os.chmod(shared, 0o555)
            save_over(copy, saved)

    try:
        # Saved 4 s after the copy came; found, a second later tried and refused; said for five
        # seconds. Then on to the next file and back, within the minute before the next try: the
        # copy is shown as it was saved, and said to be. Then Control-Q, which tries once more
        # before it goes.
        run("unsent", "scratch:Shared/far away.pdf", ["wait:3", "window:SpatiLoupe"] + ["describe", "wait:1.5"] * 10
            + ["key:106", "wait:3", "key:105", "wait:1"] + ["describe", "wait:1"] * 3 + ["wait:8"] + quit_keys,
            during=save_unreachable, environment=environment, runtime=runtime)
        os.chmod(shared, 0o555)
        after("unsent")
        # Opened again by a new SpatiLoupe, its remote still not to be written: tried as it
        # starts, which is said (for five seconds from then: asked at once), and shown with the
        # changes.
        run("unsent-again", "scratch:Shared/far away.pdf", ["window:SpatiLoupe"] + ["describe", "wait:1"] * 4 + ["wait:16"],
            environment=environment, runtime=runtime)
        after("unsent-again")
        # The remote can be written again: the next SpatiLoupe to start sends it, whatever it
        # was started on.
        os.chmod(shared, 0o755)
        run("unsent-sent", os.path.join(home, "Docs"), ["window:SpatiLoupe"] + ["describe", "wait:1"] * 6,
            environment=environment, runtime=runtime)
        after("unsent-sent")
    finally:
        os.chmod(shared, 0o755)
        shutil.rmtree(copies, ignore_errors=True)
        shutil.copy(kept, original)


def conflict_case(run, work, home, conf, runtime):
    """The remote's file changed by someone else between SpatiLoupe's fetching it and the viewer's
    saving the copy: theirs is not written over."""
    copies = os.path.join(home, ".cache", "spatiloupe", "remote")
    shared = os.path.join(work, "remote", "Shared")
    original, edited = os.path.join(shared, "far away.pdf"), os.path.join(shared, "far away (edited).pdf")
    kept = os.path.join(work, "far away.original.pdf")
    if not os.path.exists(kept):
        shutil.copy(original, kept)
    shutil.rmtree(copies, ignore_errors=True)
    shutil.copy(kept, original)
    elsewhere, first, second = (os.path.join(work, f"conflict-{n}.pdf") for n in ("elsewhere", "saved-1", "saved-2"))
    write_pdf(elsewhere, VIOLET, "Changed on another machine meanwhile", pages=4)
    write_pdf(first, ORANGE, "Saved here")
    write_pdf(second, ORANGE, "Saved here a second time")
    said = {}

    def change_then_save(env, mesh):
        copy = copy_of(home)
        if not copy:
            return
        time.sleep(4)
        shutil.copy(elsewhere, original)
        time.sleep(1)
        save_over(copy, first)
        for _ in range(200):
            if os.path.exists(edited):
                break
            time.sleep(0.1)
        said["first"] = os.path.exists(edited) and open(edited, "rb").read() == open(first, "rb").read()
        time.sleep(3)
        save_over(copy, second)

    try:
        run("conflict", "scratch:Shared/far away.pdf", ["wait:3", "window:SpatiLoupe"] + ["describe", "wait:1.5"] * 14 + ["wait:3"],
            during=change_then_save, environment={"SPATIAND_STORAGE_CONFIG": conf}, runtime=runtime)
        said["beside"] = sorted(os.listdir(shared))
        copy = copy_of(home, within=1)
        said["marked"] = os.path.exists(os.path.join(os.path.dirname(copy), ".unsent")) if copy else None
        shutil.copy(original, os.path.join(work, "conflict-remote.pdf"))
        if os.path.exists(edited):
            shutil.copy(edited, os.path.join(work, "conflict-edited.pdf"))
        open(os.path.join(work, "conflict-said.json"), "w").write(json.dumps(said))
    finally:
        for name in os.listdir(shared):
            if name.startswith("far away ("):
                os.remove(os.path.join(shared, name))
        shutil.rmtree(copies, ignore_errors=True)
        shutil.copy(kept, original)


def viewer_save_case(run, work, home, conf, runtime):
    """The viewer's own Save, inside SpatiLoupe's window, on a remote's PDF: driven over DevTools
    with the 159 tests' helpers (SPL_PDFEDIT), the input the page's own."""
    tools = devtools("viewersave")
    if not tools:
        return
    pdfedit, port = tools
    original = os.path.join(work, "remote", "Shared", "far away.pdf")
    kept = os.path.join(work, "far away.original.pdf")
    if not os.path.exists(kept):
        shutil.copy(original, kept)
    said = {}

    def drive(env, mesh):
        v = turn_page_one(pdfedit, port, said)
        try:
            if v:
                v.click("S(saveCtl, '#save')")
                v.wait("!saveState.dirty", 30, "saved")
                said["saved"] = v.state()
                said["done"] = time.time()
        except Exception as e:
            said["error"] = repr(e)

    shutil.rmtree(os.path.join(home, ".cache", "spatiloupe", "remote"), ignore_errors=True)
    shutil.copy(kept, original)
    # SpatiMesh comes into its place some 20 s in; the viewer is driven as soon as it is there.
    run("viewersave", "scratch:Shared/far away.pdf", ["wait:3", "window:SpatiLoupe"] + ["describe", "wait:2"] * 20,
        during=drive, environment={"SPATIAND_STORAGE_CONFIG": conf}, runtime=runtime)
    shutil.copy(original, os.path.join(work, "remote-after-viewersave.pdf"))
    open(os.path.join(work, "viewersave-said.json"), "w").write(json.dumps(said, default=str))
    # A page turned and not saved, then the next file: the pdfask cases.


def save_as_cases(run, work, home, conf, runtime, out, want):
    """The viewer's Save as... on a remote's PDF inside SpatiLoupe, through the room's own chooser
    (spatiand-choose, beside the room). Chromium asks the chooser to begin in the folder of the
    viewer's own file (patch 0043) -- SpatiLoupe's copy, in its cache -- and SpatiLoupe marks that
    folder with the remote's folder it came from, so the chooser begins in scratch:Shared, under the
    file's name. saveas-remote: Escape there -- nothing saved, the remote as it was. saveas-replace:
    page 1 turned, Save as..., Return, Return again for Replace: written into the chooser's outbox
    and sent over the remote's file by its sender; then page 2 turned and Save pressed, which writes
    where Save as... saved, as a later Save does."""
    tools = devtools("saveas")
    if not tools:
        return
    pdfedit, port = tools
    original = os.path.join(work, "remote", "Shared", "far away.pdf")
    kept = os.path.join(work, "far away.original.pdf")
    if not os.path.exists(kept):
        shutil.copy(original, kept)
    copies = os.path.join(home, ".cache", "spatiloupe", "remote")

    def drive(said, name):
        def during(env, mesh):
            try:
                if name == "saveas-replace":
                    v = turn_page_one(pdfedit, port, said)
                else:
                    v = pdfedit.Viewer(port)
                    v.loaded(timeout=60)
                if not v:
                    return
                marked = [os.path.join(copies, k, ".spatiand-place") for k in os.listdir(copies) if not k.startswith(".")]
                said["marked"] = [open(m).read() for m in marked if os.path.exists(m)]
                v.click("S(saveCtl, '#save-as')")
                said["asked"] = time.time()
                if name == "saveas-remote":
                    time.sleep(30)
                    said["after"] = v.state()
                    return
                v.wait("!saveState.dirty && toastEl.text.includes('Saved')", 90, "saved as")
                said["saved-as"] = v.state()
                # The sender moves it to the remote once nothing has changed for two seconds.
                for _ in range(60):
                    if rotation(original) == "90":
                        break
                    time.sleep(0.5)
                said["remote-after-save-as"] = rotation(original)
                # A later Save: where Save as... saved.
                v.js("thumbs()[1].scrollIntoView({block: 'center'});")
                time.sleep(0.5)
                v.click("S(thumbs()[1], '#thumbnail')")
                time.sleep(1.0)
                v.click("S(pagebar, '#rotate-right')")
                v.wait("!editor.busy && saveState.dirty", 30, "turned again")
                v.click("S(saveCtl, '#save')")
                try:
                    v.wait("!saveState.saving && (toastEl.text.length > 0 || !saveState.dirty)", 30, "saved again")
                except Exception as e:
                    said["save-again-wait"] = repr(e)
                said["saved-again"] = v.state()
                for _ in range(60):
                    if rotation(original, page=2) == "90":
                        break
                    time.sleep(0.5)
                said["remote-after-save"] = (rotation(original), rotation(original, page=2))
            except Exception as e:
                said["error"] = repr(e)
        return during

    for name in ("saveas-remote", "saveas-replace"):
        if not want(name):
            continue
        shutil.rmtree(copies, ignore_errors=True)
        shutil.copy(kept, original)
        said = {}
        steps = ["wait:3", "window:SpatiLoupe", "wait:45", "window:save as", "describe", "wait:2",
                 f"dump:{os.path.join(out, name + '-chooser.png')}"]
        if name == "saveas-remote":
            steps += ["key:1", "wait:2", "window:SpatiLoupe", "wait:6"]
        else:
            steps += ["key:28", "wait:4", f"dump:{os.path.join(out, name + '-replace.png')}", "key:28", "wait:2",
                      "window:SpatiLoupe", "wait:70"]
        run(name, "scratch:Shared/far away.pdf", steps, during=drive(said, name),
            environment={"SPATIAND_STORAGE_CONFIG": conf}, runtime=runtime)
        shutil.copy(original, os.path.join(work, f"remote-after-{name}.pdf"))
        open(os.path.join(work, f"{name}-said.json"), "w").write(json.dumps(said, default=str))
    shutil.copy(kept, original)


def devtools(name):
    """The 159 tests' DevTools helpers (pdfedit, from SPL_PDFEDIT) and SpatiMesh's DevTools port
    (SPL_MESH_ARGS), or None, said."""
    helpers, port = os.environ.get("SPL_PDFEDIT"), None
    for arg in MESH_ARGS.split():
        if arg.startswith("--remote-debugging-port="):
            port = int(arg.split("=", 1)[1])
    if not helpers or not port:
        print(f"{name}: needs SPL_PDFEDIT and SPL_MESH_ARGS=--remote-debugging-port=<port>; not run")
        return None
    sys.path.insert(0, helpers)
    import pdfedit
    return pdfedit, port


def turn_page_one(pdfedit, port, said, slow_save=0):
    """The viewer in its place, driven over DevTools as soon as it is there: page 1 turned with the
    page bar, and waited for unsaved. Its Save slowed by `slow_save` seconds, when asked, for a
    picture of what SpatiLoupe says meanwhile (the document's bytes are got later). The viewer, or
    None, with what came of it in `said`."""
    try:
        v = pdfedit.Viewer(port)
        v.loaded(timeout=60)
        v.js("thumbs()[0].scrollIntoView({block: 'center'});")
        time.sleep(0.5)
        v.click("S(thumbs()[0], '#thumbnail')")
        time.sleep(1.0)
        v.click("S(pagebar, '#rotate-right')")
        v.wait("!editor.busy && saveState.dirty", 30, "turned")
        if slow_save:
            v.js("const get = V.spatiandGetBytes_.bind(V);"
                 f"V.spatiandGetBytes_ = () => new Promise(r => setTimeout(() => r(get()), {slow_save * 1000})); return true;")
        said["turned"] = v.state()
        return v
    except Exception as e:
        said["error"] = repr(e)
        return None


def wait_for(path, text, within, count=1):
    """Whether `text` is in the file at `path` `count` times, waited for `within` seconds."""
    end = time.time() + within
    while time.time() < end:
        if os.path.exists(path) and open(path, errors="replace").read().count(text) >= count:
            return True
        time.sleep(0.3)
    return False


def wait_for_line(path, pattern, within):
    """Whether a line of the file at `path` matches `pattern` (a regular expression), waited for
    `within` seconds."""
    import re
    end = time.time() + within
    while time.time() < end:
        if os.path.exists(path) and any(re.search(pattern, l) for l in open(path, errors="replace")):
            return True
        time.sleep(0.3)
    return False


def mesh_gone(mesh, within):
    """Whether no process of the SpatiMesh with the profile `mesh` is left, waited for `within`
    seconds."""
    end = time.time() + within
    while time.time() < end:
        if not subprocess.run(["pgrep", "-f", f"[u]ser-data-dir={mesh}"], capture_output=True, text=True).stdout.split():
            return True
        time.sleep(0.5)
    return False


def viewer_ask_case(run, work, home, conf, runtime, out, want):
    """SpatiLoupe asks before it lets go of a remote's PDF whose changes SpatiMesh's viewer has not
    saved (patch 0042): turned over DevTools, then SpatiLoupe's bar pressed, so that the arrow key
    (or Control-Q) is SpatiLoupe's, and the question answered by its keys -- Save lit, Return; Left
    twice to Don't save; Escape is Cancel."""
    tools = devtools("pdfask")
    if not tools:
        return
    pdfedit, port = tools
    original = os.path.join(work, "remote", "Shared", "far away.pdf")
    kept = os.path.join(work, "far away.original.pdf")
    if not os.path.exists(kept):
        shutil.copy(original, kept)
    apps = os.path.join(home, ".local", "share", "spatiand-apps.log")

    def drive(name, slow_save=0, then=None):
        said = {}
        record = os.path.join(work, f"{name}-said.json")

        def go(env, mesh):
            v = turn_page_one(pdfedit, port, said, slow_save)
            open(record, "w").write(json.dumps(said, default=str))
            try:
                if v and then:
                    then(v, mesh, said)
            except Exception as e:
                said["then-error"] = repr(e)
            open(record, "w").write(json.dumps(said, default=str))
        return go

    def gone_once(marker):
        """Once SpatiLoupe has said `marker`: whether SpatiMesh's process went with its window."""
        def then(v, mesh, said):
            said["answered"] = wait_for(apps, marker, 60)
            said["gone"] = mesh_gone(mesh, 25)
        return then

    def still_unsaved_in(name):
        def then(v, mesh, said):
            # The question, then Cancel: two descriptions said by then.
            said["cancelled"] = wait_for(os.path.join(out, f"{name}-spatiand.log"), "describe: said", 90, count=2)
            time.sleep(1)
            said["dirty_after"] = v.js("return saveState.dirty;")
        return then

    # The question answered by the room's own pointer: a ray aimed at one of SpatiLoupe's buttons,
    # pressed and let go, as a buddy's hand does. Where they are in SpatiLoupe's window (1440 by
    # 900), as the question's picture (pdfask-save-question.png) has them: Save at (1010, 378),
    # Cancel at (820, 378), Don't save at (436, 378).
    def press(u, v):
        return [f"raydown:{u},{v}", "wait:0.3", f"rayup:{u},{v}"]
    save_at, cancel_at, discard_at = (0.7014, 0.42), (0.5694, 0.42), (0.3028, 0.42)

    base = ["wait:40", "window:SpatiLoupe", "click:0.5,0.06", "wait:1"]
    cases = {
        "pdfask-save": (base + ["key:106", "wait:2", "describe", f"dump:{os.path.join(out, 'pdfask-save-question.png')}",
                                "key:28", "wait:2", "describe", f"dump:{os.path.join(out, 'pdfask-save-saving.png')}",
                                "wait:14", "describe", "wait:1"],
                        drive("pdfask-save", slow_save=6, then=gone_once("saved by SpatiMesh's viewer"))),
        "pdfask-discard": (base + ["key:106", "wait:2", "describe", "key:105", "key:105", "key:28", "wait:8", "describe", "wait:1"],
                           drive("pdfask-discard", then=gone_once("its changes let go of"))),
        "pdfask-cancel": (base + ["key:106", "wait:2", "describe", "key:1", "wait:3", "describe", "wait:4"],
                          drive("pdfask-cancel", then=still_unsaved_in("pdfask-cancel"))),
        "pdfask-quit": (base + ["key:ctrl+16", "wait:2", "describe", f"dump:{os.path.join(out, 'pdfask-quit-question.png')}", "key:28", "wait:15"],
                        drive("pdfask-quit", then=gone_once("before SpatiLoupe goes"))),
        "pdfask-pointer-save": (base + ["key:106", "wait:2", "describe", f"dump:{os.path.join(out, 'pdfask-pointer-save-question.png')}"]
                                + press(*save_at) + ["wait:2", "describe", f"dump:{os.path.join(out, 'pdfask-pointer-save-saving.png')}",
                                                     "wait:14", "describe", "wait:1"],
                                drive("pdfask-pointer-save", slow_save=6, then=gone_once("saved by SpatiMesh's viewer"))),
        "pdfask-pointer-discard": (base + ["key:106", "wait:2", "describe"] + press(*discard_at) + ["wait:8", "describe", "wait:1"],
                                   drive("pdfask-pointer-discard", then=gone_once("its changes let go of"))),
        "pdfask-pointer-cancel": (base + ["key:106", "wait:2", "describe"] + press(*cancel_at) + ["wait:3", "describe", "wait:4"],
                                  drive("pdfask-pointer-cancel", then=still_unsaved_in("pdfask-pointer-cancel"))),
    }
    for name, (steps, during) in cases.items():
        if not want(name):
            continue
        shutil.rmtree(os.path.join(home, ".cache", "spatiloupe", "remote"), ignore_errors=True)
        shutil.copy(kept, original)
        run(name, "scratch:Shared/far away.pdf", steps, during=during, environment={"SPATIAND_STORAGE_CONFIG": conf}, runtime=runtime)
        shutil.copy(original, os.path.join(work, f"remote-after-{name}.pdf"))
    shutil.copy(kept, original)


def local_ask_cases(run, work, home, target, out, want):
    """Patch 0042 with PDFs of this machine: a read-only one SpatiLoupe asks to save, and one in a
    host that never asks -- the SDK's example -- quitting with it changed."""
    tools = devtools("pdfask-readonly") if want("pdfask-readonly") or want("pdfask-fallback") else None
    if not tools:
        return
    pdfedit, port = tools
    apps = os.path.join(home, ".local", "share", "spatiand-apps.log")

    if want("pdfask-readonly"):
        readonly_case(run, work, home, out, pdfedit, port)
    if want("pdfask-fallback"):
        fallback_case(run, "pdfask-fallback", work, home, target, out, pdfedit, port, apps)
    # The same, the viewer unable to save -- its file read-only -- or saving for longer than the
    # browser waits: closed all the same, and what was lost said in SpatiMesh's log.
    if want("pdfask-lost"):
        fallback_case(run, "pdfask-lost", work, home, target, out, pdfedit, port, apps, read_only=True)
    if want("pdfask-hung"):
        fallback_case(run, "pdfask-hung", work, home, target, out, pdfedit, port, apps, stall=60)


def readonly_case(run, work, home, out, pdfedit, port):
    """A read-only PDF of this machine, changed in the viewer and then left: Save is not saved.
    A picture after it in its folder, to go on to."""
    folder = os.path.join(home, "Locked")
    os.makedirs(folder, exist_ok=True)
    locked = os.path.join(folder, "locked.pdf")
    write_pdf(locked, ORANGE, "Locked")
    write_png(os.path.join(folder, "zz.png"), VIOLET)
    open(os.path.join(work, "locked.before.pdf"), "wb").write(open(locked, "rb").read())
    os.chmod(locked, 0o444)
    said = {}

    def readonly(env, mesh):
        v = turn_page_one(pdfedit, port, said)
        if v:
            try:
                # The question, the notice of why, and the PDF again: three descriptions.
                said["done"] = wait_for(os.path.join(out, "pdfask-readonly-spatiand.log"), "describe: said", 120, count=3)
                time.sleep(1)
                said["dirty_after"] = v.js("return saveState.dirty;")
                said["toast"] = v.js("return toastEl ? toastEl.text : '';")
            except Exception as e:
                said["then-error"] = repr(e)
        open(os.path.join(work, "pdfask-readonly-said.json"), "w").write(json.dumps(said, default=str))

    run("pdfask-readonly", locked, ["wait:40", "window:SpatiLoupe", "click:0.5,0.06", "wait:1", "key:106", "wait:2", "describe",
                                    "key:28", "wait:3", "describe", f"dump:{os.path.join(out, 'pdfask-readonly-notice.png')}",
                                    "key:28", "wait:3", "describe", "wait:4"], during=readonly)
    os.chmod(locked, 0o644)


def fallback_case(run, name, work, home, target, out, pdfedit, port, apps, read_only=False, stall=0):
    """The SDK's example as the host of SpatiMesh's viewer of a PDF of this machine: it never asks,
    and quits (Control-Q) with the PDF changed. `read_only`: the file cannot be written; `stall`:
    the viewer's Save takes so many seconds (slowed over DevTools)."""
    folder = os.path.join(home, name)
    os.makedirs(folder, exist_ok=True)
    kept = os.path.join(folder, "kept.pdf")
    write_pdf(kept, ORANGE, "Kept")
    open(os.path.join(work, f"{name}.before.pdf"), "wb").write(open(kept, "rb").read())
    if read_only:
        os.chmod(kept, 0o444)
    said = {}

    def quits(env, mesh):
        v = turn_page_one(pdfedit, port, said, slow_save=stall)
        if v:
            said["told_host"] = wait_for(apps, "host: the window inside says", 10, count=2)
            # From the host's going (the room says its program exited) to SpatiMesh's.
            if wait_for_line(os.path.join(out, f"{name}-spatiand.log"), rf"{name}\.sh \(pid \d+\) exited", 90):
                went = time.time()
                said["gone"] = mesh_gone(mesh, 40)
                said["gone_after"] = round(time.time() - went, 1)
        open(os.path.join(work, f"{name}-said.json"), "w").write(json.dumps(said, default=str))

    embed = os.path.join(target, "examples", "embed")
    run(name, kept, ["wait:40", "window:Embed host", "key:ctrl+16", "wait:30" if stall else "wait:15"], during=quits,
        client=f'"{embed}" --page "{pathlib.Path(kept).as_uri()}"')
    os.chmod(kept, 0o644)


def quit_mesh(port, waits=False):
    """SpatiMesh quitting as a whole, as its menu's Exit has it: chrome://quit (chrome::AttemptExit,
    the leave-page questions of every window and all) opened over DevTools' browser target. In the
    window it opens for that, before SpatiLoupe's; `waits`, when SpatiMesh will wait on a question:
    that window closed again once the quit is under way, for the room's picture of SpatiLoupe."""
    import urllib.request
    import cdp  # beside pdfedit, in SPL_PDFEDIT
    info = json.load(urllib.request.urlopen(f"http://127.0.0.1:{port}/json/version"))
    browser = cdp.Target(port, info)
    if not waits:
        browser.post("Target.createTarget", {"url": "chrome://quit"})
        return True
    opened = browser.call("Target.createTarget", {"url": "chrome://quit"}, timeout=20)
    time.sleep(3)
    browser.call("Target.closeTarget", {"targetId": opened["targetId"]}, timeout=20)
    return True


def mesh_close_cases(run, work, home, out, want):
    """Patch 0042 when SpatiMesh itself closes the window inside SpatiLoupe's place, the PDF of this
    machine changed and not saved: closed from within (Control-Shift-W, SpatiMesh given the keyboard
    by a press in the viewer) -- pdfask-closewin -- or SpatiMesh quitting as a whole (chrome://quit,
    as its menu's Exit) -- pdfask-quitmesh: the viewer saves over its file first, and the window
    goes, and SpatiMesh with it. pdfask-quitmesh-readonly: the file read-only, it cannot -- Chromium's
    own leave-page question asks, in the place where it is seen (the room's picture at the end), and
    SpatiMesh waits on it, the changes still in the viewer; pdfask-quitmesh-stay, the same answered
    with Escape: SpatiMesh stays, the question gone, the changes still in the viewer, the file as it
    was."""
    names = ("pdfask-closewin", "pdfask-quitmesh", "pdfask-quitmesh-readonly", "pdfask-quitmesh-stay")
    tools = devtools("pdfask-closewin") if any(want(n) for n in names) else None
    if not tools:
        return
    pdfedit, port = tools
    apps = os.path.join(home, ".local", "share", "spatiand-apps.log")
    for name in names:
        if not want(name):
            continue
        folder = os.path.join(home, name)
        os.makedirs(folder, exist_ok=True)
        kept = os.path.join(folder, "kept.pdf")
        write_pdf(kept, ORANGE, "Kept")
        write_png(os.path.join(folder, "zz.png"), VIOLET)
        open(os.path.join(work, f"{name}.before.pdf"), "wb").write(open(kept, "rb").read())
        read_only = name.endswith(("readonly", "stay"))
        if read_only:
            os.chmod(kept, 0o444)
        said = {}

        def closes(env, mesh, name=name, said=said, read_only=read_only):
            v = turn_page_one(pdfedit, port, said)
            try:
                if v and name == "pdfask-closewin":
                    # Closed by the room's steps: a press in the viewer, Control-Shift-W.
                    said["how"] = "SpatiMesh's window closed from within (Control-Shift-W)"
                    said["closing"] = wait_for(apps, "SpatiMesh's window has gone from its place", 90)
                    said["gone"] = mesh_gone(mesh, 25)
                elif v and not read_only:
                    time.sleep(2)
                    said["how"] = "SpatiMesh asked to quit as a whole (chrome://quit)"
                    said["closing"] = quit_mesh(port)
                    said["went"] = wait_for(apps, "SpatiMesh's window has gone from its place", 60)
                    said["gone"] = mesh_gone(mesh, 25)
                elif v:
                    time.sleep(2)
                    said["closing"] = quit_mesh(port, waits=True)
                    # Chromium's own question, as DevTools hears of it.
                    asked = v.page.wait_event("Page.javascriptDialogOpening", 40)["params"]
                    said["question"] = asked.get("type")
                    # Left up, or answered with Escape by the steps, by the time the room is asked to
                    # describe. (While it is up, the page's script waits on it.)
                    said["described"] = wait_for(os.path.join(out, f"{name}-spatiand.log"), "describe: said", 120)
                    said["still_there"] = not mesh_gone(mesh, 2)
                    if name.endswith("stay"):
                        said["dirty_after"] = v.js("return saveState.dirty;")
            except Exception as e:
                said["then-error"] = repr(e)
            open(os.path.join(work, f"{name}-said.json"), "w").write(json.dumps(said, default=str))

        steps = ["wait:40", "window:SpatiLoupe"]
        if name == "pdfask-closewin":
            steps += ["click:0.75,0.6", "wait:1", "key:ctrl+shift+17", "wait:12", "describe", "wait:1"]
        elif not read_only:
            steps += ["wait:15", "describe", "wait:1"]
        elif name == "pdfask-quitmesh-readonly":
            # The room's picture, at the end, has the question in the place: SpatiLoupe brought
            # before the window chrome://quit opened.
            steps += ["wait:10", "window:SpatiLoupe", "describe", "wait:4"]
        else:
            # Escape, SpatiMesh given the keyboard by a press in its window.
            steps += ["wait:10", "window:SpatiLoupe", "click:0.75,0.75", "wait:1", "key:1", "wait:3", "describe", "wait:4"]
        run(name, kept, steps, during=closes)
        os.chmod(kept, 0o644)


if __name__ == "__main__":
    main()
