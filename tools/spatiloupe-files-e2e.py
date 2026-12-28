#!/usr/bin/env python3
"""SpatiLoupe on files that are not PDFs, end to end, with no display and no glasses: a folder that
changes under the file looked at, and files that say too much of themselves.

The room's compositor (SPATIAND_BACKEND=snapshot) runs SpatiLoupe on scratch folders of the test's
own making. Each case is a run of its own, SpatiLoupe's own picture taken along the way (dump:),
and what it shows asked of it as the room's speech asks (describe):

    listing   a folder of pictures, one of them open; while it is open a picture is added just
              before it and one just after, and the one that was before it is deleted. The arrow
              keys then go to the files that are beside it now -- the new ones -- and not to the
              one that is gone
    probes    a folder of files made to end, fill up or blank a viewer: a drawing whose viewBox is
              thirty million a side, an STL with corners further apart than a float holds, a 3MF
              of four million items packed into 200 KB, an OBJ naming its .mtl forty times (a
              4096 by 4096 picture), beside an STL that is good and a 3MF of one stepped block
              twice, the second through a transform that mirrors it; a drawing of nine hundred groups
              in one another, a GLB of half a kilobyte that says it has a million million corners,
              and a GIF of no size, scrolled over. The folder shows its tiles;
              and each opened by itself: the drawing drawn, small; the STL and the 3MF of items
              refused in words, and so the GLB and the GIF; the OBJ, the good STL and the mirrored 3MF drawn -- the mirrored
              block lit on its upper faces as the one beside it is

    tools/spatiloupe-files-e2e.py [target/debug] [out-folder]

SPL_CASES=listing runs only that. The pictures are to be looked at: what a check here can count is
little (that something was drawn, how light the two blocks' upper faces are).

Nothing of anyone else's is touched: a home and a runtime folder of the test's own, removed after.
"""

import importlib.util
import json
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import threading
import time
import zipfile
import zlib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from scratch_dir import done, scratch  # noqa: E402  (a rig's files go on disk, not in /tmp's memory)

sys.dont_write_bytecode = True
here = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("e2e", os.path.join(here, "e2e_png.py"))
e2e = importlib.util.module_from_spec(spec)
spec.loader.exec_module(e2e)

# The pictures of the listing case, each one colour: the file's name is asked of SpatiLoupe, the
# colour is for the eye.
COLOURS = {
    "b blue.png": (40, 90, 220), "d green.png": (51, 178, 77), "k yellow.png": (240, 210, 40),
    "m violet.png": (143, 107, 242), "n cyan.png": (40, 200, 210), "p orange.png": (242, 140, 26),
    "t red.png": (220, 50, 50),
}


def write_png(path, rgb, w=640, h=480):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    rows = b"".join(b"\0" + bytes(rgb) * w for _ in range(h))
    open(path, "wb").write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
                           + chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b""))


def box(x0, y0, z0, x1, y1, z1):
    """A box's twelve triangles, each wound so that it faces out."""
    c = [(x0, y0, z0), (x1, y0, z0), (x1, y1, z0), (x0, y1, z0), (x0, y0, z1), (x1, y0, z1), (x1, y1, z1), (x0, y1, z1)]
    faces = [(0, 3, 2, 1), (4, 5, 6, 7), (0, 1, 5, 4), (2, 3, 7, 6), (1, 2, 6, 5), (3, 0, 4, 7)]
    out = []
    for a, b, d, e in faces:
        out += [(c[a], c[b], c[d]), (c[a], c[d], c[e])]
    return out


def steps_block():
    """A block of two steps, as it stands on a printer's bed (z up): low and wide, with a tall part
    at one end -- not the same seen from the left as from the right, so that a mirrored one tells."""
    return box(0, 0, 0, 20, 10, 5) + box(0, 0, 5, 8, 10, 12)


def write_stl(path, triangles):
    out = b"\0" * 80 + struct.pack("<I", len(triangles))
    for t in triangles:
        out += b"\0" * 12 + b"".join(struct.pack("<fff", *p) for p in t) + b"\0\0"
    open(path, "wb").write(out)


def write_3mf(path, body):
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        z.writestr("[Content_Types].xml", '<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
                   '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
                   '<Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/></Types>')
        z.writestr("_rels/.rels", '<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                   '<Relationship Target="/3D/3dmodel.model" Id="rel0" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>')
        z.writestr("3D/3dmodel.model", body)


def mesh_3mf(triangles):
    corners, index, faces = [], {}, []
    for t in triangles:
        face = []
        for p in t:
            if p not in index:
                index[p] = len(corners)
                corners.append(p)
            face.append(index[p])
        faces.append(face)
    return ("<mesh><vertices>" + "".join(f'<vertex x="{x}" y="{y}" z="{z}"/>' for x, y, z in corners) + "</vertices><triangles>"
            + "".join(f'<triangle v1="{a}" v2="{b}" v3="{c}"/>' for a, b, c in faces) + "</triangles></mesh>")


def write_probes(folder):
    """The files of the probes case, into `folder`."""
    os.makedirs(folder)
    head = '<?xml version="1.0" encoding="UTF-8"?><model unit="millimeter" xml:lang="en-US" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">'
    # A drawing that asks for thirty million pixels a side.
    open(os.path.join(folder, "wide.svg"), "w").write(
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 30000000 30000000"><rect width="30000000" height="30000000" fill="#f28c1a"/>'
        '<circle cx="15000000" cy="15000000" r="9000000" fill="#33b24d"/></svg>')
    # An STL whose corners are further apart than a float holds.
    write_stl(os.path.join(folder, "huge.stl"), [[(0, 0, 0), (1, 0, 0), (0, 1, 0)], [(3e38, 0, 0), (3e38, 1, 0), (-3e38, 0, 1)]])
    # A 3MF of four million items: 80 MB of them, 200 KB packed.
    triangle = '<object id="1" type="model">' + mesh_3mf([((0, 0, 0), (1, 0, 0), (0, 1, 0))]) + "</object>"
    write_3mf(os.path.join(folder, "items.3mf"), head + "<resources>" + triangle + "</resources><build>" + '<item objectid="1"/>' * 4_000_000 + "</build></model>")
    # An OBJ naming its .mtl forty times, the .mtl a picture of 4096 by 4096.
    write_png(os.path.join(folder, "t.png"), (128, 128, 128), 4096, 4096)
    open(os.path.join(folder, "m.mtl"), "w").write("newmtl a\nmap_Kd t.png\n")
    open(os.path.join(folder, "many.obj"), "w").write("mtllib m.mtl\n" * 40 + "v 0 0 0\nv 1 0 0\nv 0 1 0\nvt 0 0\nvt 1 0\nvt 0 1\nusemtl a\nf 1/1 2/2 3/3\n")
    # A drawing whose groups are deeper than a thread's usual stack.
    open(os.path.join(folder, "deep.svg"), "w").write(
        '<svg xmlns="http://www.w3.org/2000/svg" width="900" height="600">' + "<g>" * 900 + '<rect width="900" height="600" fill="#33b24d"/>' + "</g>" * 900 + "</svg>")
    # A GLB with a count that lies.
    text = json.dumps({"asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}], "nodes": [{"mesh": 0}], "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
                       "buffers": [{"byteLength": 36}], "bufferViews": [{"buffer": 0, "byteLength": 36}],
                       "accessors": [{"bufferView": 0, "componentType": 5126, "count": 10**12, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0]}]}).encode()
    text += b" " * (-len(text) % 4)
    open(os.path.join(folder, "lies.glb"), "wb").write(
        b"glTF" + struct.pack("<II", 2, 28 + len(text) + 36) + struct.pack("<I", len(text)) + b"JSON" + text + struct.pack("<I", 36) + b"BIN\0" + struct.pack("<9f", 0, 0, 0, 1, 0, 0, 0, 1, 0))
    # A GIF of two frames on a canvas of 0 by 0.
    frame = bytes([0x21, 0xF9, 4, 0, 10, 0, 0, 0, 0x2C, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x44, 1, 0])
    open(os.path.join(folder, "none.gif"), "wb").write(b"GIF89a\0\0\0\0\x80\0\0\0\0\0\xff\xff\xff" + frame * 2 + b";")
    # A good one.
    write_stl(os.path.join(folder, "good.stl"), steps_block())
    # The block twice: as it is, to the right, and to the left through a transform that mirrors it
    # (its determinant below nothing), which turns every triangle's winding round.
    block = '<object id="1" type="model">' + mesh_3mf(steps_block()) + "</object>"
    write_3mf(os.path.join(folder, "mirror.3mf"), head + "<resources>" + block + "</resources><build>"
              '<item objectid="1" transform="1 0 0 0 1 0 0 0 1 4 0 0"/>'
              '<item objectid="1" transform="-1 0 0 0 1 0 0 0 1 -4 0 0"/></build></model>')


def main():
    target = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else "target/debug")
    out = os.path.abspath(sys.argv[2] if len(sys.argv) > 2 else "target/spatiloupe-files-e2e")
    os.makedirs(out, exist_ok=True)
    work = tempfile.mkdtemp(prefix="spatiloupe-files-e2e-", dir=scratch("spatiloupe-files-e2e"))
    home = os.path.join(work, "home")
    os.makedirs(home)
    loupe = os.path.join(target, "spatiloupe")
    logs = {}
    only = [c for c in os.environ.get("SPL_CASES", "").split(",") if c]

    def want(name):
        return not only or name in only

    def run(name, opened, steps, during=None, environment=None):
        """One run of the room with SpatiLoupe on `opened`; `during(log)` runs beside it, given
        the room's log's path."""
        runtime = tempfile.mkdtemp(prefix="splf-", dir="/tmp")
        launcher = os.path.join(work, f"{name}.sh")
        open(launcher, "w").write(f'#!/bin/sh\nexec "{loupe}" "{opened}"\n')
        os.chmod(launcher, 0o755)
        env = dict(os.environ)
        for drop in ("DISPLAY", "WAYLAND_DISPLAY"):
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
                threading.Thread(target=during, args=(log,), daemon=True).start()
            try:
                room.wait(timeout=240)
            except subprocess.TimeoutExpired:
                room.kill()
                room.wait()
        said = open(apps, errors="replace").read() if os.path.exists(apps) else ""
        if os.path.exists(apps):
            shutil.copy(apps, os.path.join(out, f"{name}-apps.log"))
        logs[name] = (open(log, errors="replace").read(), said)
        shutil.rmtree(runtime, ignore_errors=True)

    def described(name):
        """What SpatiLoupe answered to each describe step of the run, in order: its words."""
        said = []
        for line in logs.get(name, ("", ""))[0].splitlines():
            if "describe: said " in line:
                try:
                    said.append(json.loads(line.split("describe: said ", 1)[1]).get("text", ""))
                except ValueError:
                    said.append(line)
        return said

    def shown(name):
        """The file each describe step found on show: the "Name:" row of a picture or an object."""
        names = []
        for d in described(name):
            row = next((l for l in d.splitlines() if l.startswith("Name: ")), None)
            names.append(row[len("Name: "):] if row else None)
        return names

    def wait_described(log, count, within=60):
        end = time.time() + within
        while time.time() < end:
            if os.path.exists(log) and open(log, errors="replace").read().count("describe: said") >= count:
                return True
            time.sleep(0.1)
        return False

    right, left = "key:106", "key:105"

    # --- A folder that changes under the file looked at.
    pics = os.path.join(home, "Pics")
    if want("listing"):
        os.makedirs(pics)
        for name in ("b blue.png", "d green.png", "m violet.png", "p orange.png", "t red.png"):
            write_png(os.path.join(pics, name), COLOURS[name])

        def change(log):
            # Once the open picture has been described: one new just before it, one just after,
            # and the one that was before it gone.
            if wait_described(log, 1):
                write_png(os.path.join(pics, "k yellow.png"), COLOURS["k yellow.png"])
                write_png(os.path.join(pics, "n cyan.png"), COLOURS["n cyan.png"])
                os.remove(os.path.join(pics, "d green.png"))
        run("listing", os.path.join(pics, "m violet.png"),
            ["wait:3", "window:SpatiLoupe", "describe", "wait:5",
             left, "wait:3", "describe", "wait:1", f"dump:{os.path.join(out, 'listing-before.png')}",
             right, "wait:3", "describe", "wait:1",
             right, "wait:3", "describe", "wait:1", f"dump:{os.path.join(out, 'listing-after.png')}",
             right, "wait:3", "describe", "wait:1",
             left, "wait:2", left, "wait:2", left, "wait:2", left, "wait:3", "describe", "wait:1"],
            during=change, environment={"SPATIAND_SNAPSHOT_MODE": "flat"})

    # --- Files that say too much of themselves.
    probes = os.path.join(home, "Probes")
    singles = ("wide.svg", "huge.stl", "items.3mf", "many.obj", "deep.svg", "lies.glb", "none.gif", "good.stl", "mirror.3mf")
    if want("probes"):
        write_probes(probes)
        flat = {"SPATIAND_SNAPSHOT_MODE": "flat"}
        run("probes-folder", probes, ["wait:14", "window:Probes", "describe", "wait:1", f"dump:{os.path.join(out, 'probes-folder-loupe.png')}"], environment=flat)
        for name in singles:
            stem = name.replace(".", "-")
            steps = ["wait:10", "window:SpatiLoupe", "describe", "wait:1", f"dump:{os.path.join(out, f'probes-{stem}-loupe.png')}"]
            if name == "none.gif":
                steps = ["wait:6", "window:SpatiLoupe", "scroll:0,-60", "wait:1", "scroll:0,-60", "wait:1", "describe", "wait:1"]
            if name in ("good.stl", "mirror.3mf"):
                # An object turns by itself: stopped (Space) and seen again a few turns of the
                # hand on -- from the front, from the right, from behind, from above.
                steps = ["wait:6", "window:SpatiLoupe", "describe", "key:57", "wait:1", "key:11", "key:57", "wait:1"]
                for i, (dx, dy) in enumerate([(0.0, 0.0), (0.15, 0.0), (0.15, 0.0), (0.15, 0.0), (0.0, 0.25)]):
                    if dx or dy:
                        steps += [f"drag:0.3,0.5,{0.3 + dx},{0.5 + dy}", "wait:1"]
                    steps += [f"dump:{os.path.join(out, f'probes-{stem}-loupe-{i}.png')}", "wait:0.5"]
            run(f"probes-{stem}", os.path.join(probes, name), steps, environment=flat)

    failures = []

    def check(what, ok):
        print(("ok    " if ok else "FAIL  ") + what)
        if not ok:
            failures.append(what)

    def said(name):
        return logs.get(name, ("", ""))[1]

    if "listing" in logs:
        names = shown("listing")
        names += [None] * (6 - len(names))
        check(f"listing: the picture opened is shown ({names[0]})", names[0] == "m violet.png")
        check(f"listing: Left goes to the picture added just before it ({names[1]}), not the one deleted (d green.png)", names[1] == "k yellow.png")
        check(f"listing: Right comes back to it ({names[2]})", names[2] == "m violet.png")
        check(f"listing: Right again goes to the picture added just after it ({names[3]})", names[3] == "n cyan.png")
        check(f"listing: and on to the one that was after it before ({names[4]})", names[4] == "p orange.png")
        check(f"listing: four to the left of that is the first of the folder now ({names[5]})", names[5] == "b blue.png")
        check("listing: nothing would not open", "would not open" not in logs["listing"][0] and "No such file" not in said("listing"))

    def lit(path, colour=None):
        """How many of the picture's pixels are not SpatiLoupe's dark ground -- lighter than it
        by far, or of `colour`."""
        if not os.path.exists(path):
            return -1
        w, h, rows = e2e.read_png(path)
        if colour:
            return e2e.count(rows, 0, 0, w, h, lambda p: e2e.near(p, colour, 40))
        return e2e.count(rows, 0, int(h * 0.15), w, int(h * 0.9), lambda p: sum(p[:3]) > 330)

    if "probes-folder" in logs:
        names = described("probes-folder")
        listed = [n for n in singles if names and n in names[0]]
        check(f"probes: the folder lists its files ({len(listed)} of {len(singles)}), SpatiLoupe still there", len(listed) == len(singles))
        check("probes: the folder's picture taken (its tiles are to be looked at)", os.path.exists(os.path.join(out, "probes-folder-loupe.png")))
        check("probes: SpatiLoupe did not end over the folder", "panicked" not in said("probes-folder") and "the client has gone" not in logs["probes-folder"][0])
    if "probes-wide-svg" in logs:
        orange, green = lit(os.path.join(out, "probes-wide-svg-loupe.png"), (242, 140, 26)), lit(os.path.join(out, "probes-wide-svg-loupe.png"), (51, 178, 77))
        check(f"probes: the drawing with a viewBox of thirty million a side is drawn ({orange} orange pixels, {green} green)", orange > 20000 and green > 20000)
        check("probes: and SpatiLoupe did not end over it", shown("probes-wide-svg")[:1] == ["wide.svg"] and "panicked" not in said("probes-wide-svg"))
    if "probes-deep-svg" in logs:
        green = lit(os.path.join(out, "probes-deep-svg-loupe.png"), (51, 178, 77))
        check(f"probes: the drawing of nine hundred groups in one another is drawn ({green} green pixels)", green > 20000 and shown("probes-deep-svg")[:1] == ["deep.svg"])
    for stem, words in (("huge-stl", "This object would not open: it is too large to show"), ("items-3mf", "This object would not open: its objects never end"),
                        ("lies-glb", "This object would not open: it has more than 16 million corners"), ("none-gif", "This picture would not open: it is 0 \u00d7 0 pixels")):
        if f"probes-{stem}" not in logs:
            continue
        told = [d for d in described(f"probes-{stem}") if words in d]
        check(f"probes: {stem.replace('-', '.')} is refused in words ({(told[0].strip().splitlines() or ['?'])[0] if told else 'nothing said'})", bool(told))
        check(f"probes: {stem.replace('-', '.')}: SpatiLoupe did not end", "panicked" not in said(f"probes-{stem}"))
    if "probes-many-obj" in logs:
        check(f"probes: the OBJ naming its .mtl forty times is shown ({shown('probes-many-obj')[:1]}), SpatiLoupe not ended",
              shown("probes-many-obj")[:1] == ["many.obj"] and "panicked" not in said("probes-many-obj"))
    for stem in ("good-stl", "mirror-3mf"):
        if f"probes-{stem}" not in logs:
            continue
        drawn = [lit(os.path.join(out, f"probes-{stem}-loupe-{i}.png")) for i in range(5)]
        check(f"probes: {stem.replace('-', '.')} is drawn, from five sides ({drawn} light pixels)", all(n > 3000 for n in drawn))
    if "probes-mirror-3mf" in logs:
        # As first shown (the first picture) one block is in the left half of the window and the
        # other in the right, each with its two upper faces and two of its sides in sight: as
        # light, and as much of each at its lightest -- the upper faces, which a block taken to
        # face the other way would have dark, lit as its underside.
        path = os.path.join(out, "probes-mirror-3mf-loupe-0.png")
        halves = []
        if os.path.exists(path):
            w, h, rows = e2e.read_png(path)
            for x0, x1 in ((0, w // 2), (w // 2, w)):
                light = [sum(rows[y][x][:3]) / 3 for y in range(int(h * 0.15), int(h * 0.72), 2) for x in range(x0, x1, 2) if sum(rows[y][x][:3]) > 330]
                halves.append((len(light), round(sum(light) / max(1, len(light))), sum(1 for v in light if v > 225)))
        check(f"probes: the mirrored block is lit as the one beside it is (light pixels, their mean, and the lightest of them, each half: {halves})",
              len(halves) == 2 and all(n > 500 and top > 100 for n, _, top in halves) and abs(halves[0][1] - halves[1][1]) <= 12
              and 0.5 < halves[0][2] / max(1, halves[1][2]) < 2.0)

    time.sleep(1)
    left_over = subprocess.run(["pgrep", "-f", work], capture_output=True, text=True).stdout.split()
    check(f"nothing of the test is left running ({left_over})", not left_over)
    done(work)
    print(f"pictures and logs in {out}")
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
