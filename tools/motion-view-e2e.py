#!/usr/bin/env python3
"""SpatiLoupe's motion view end to end, with no display and no glasses: motions of every kind
made here (none of anyone's), opened, played, dragged along, and played on another figure.

The room's compositor (SPATIAND_BACKEND=snapshot) runs SpatiLoupe -- or SpatiShelf, which opens
SpatiLoupe as a double click would -- on a scratch folder of the test's own making:

    bvh      a CMU-style BVH (centimetres, +Y up) of a walk in place with arms swinging
    anim     a Second Life .anim (the viewer's binary keyframes) raising both arms, bending
    hemera   hemera's motion JSON (SMPL's 22 joints): a wave of the right arm
    three    a Three.js AnimationClip JSON on Mixamo's bone names, with no skeleton: a sway
    fbx      an FBX made by Blender (tools/motion_samples_fbx.py): a skinned figure on Mixamo's
             skeleton (`mixamorig:Hips` ...), walking
    fbxtext  the same FBX written as FBX's text (motion_samples.py's fbx_to_ascii)
    fbxbare  the same walk, the skeleton alone: no bind pose, the file's rest a moment of it
    npz      AMASS's archive of SMPL-H turns, +Z up        (the walk of tools/motion_samples.py)
    npy      joints' places, [frames, 22, 3]
    hml      HumanML3D's 263 features a frame, going round a circle
    pkl      AIST++'s motion pickle (read as data, never run)
    unity    Unity's Generic clip (text), Mixamo's paths, bones turned at rest
    humanoid Unity's humanoid clip: muscles, read approximately by Unity's default ranges
    shelf    SpatiShelf on a folder holding only the hemera JSON: Enter opens it, which must be
             SpatiLoupe's motion view (a JSON file is told by what it holds)
    shelfpkl SpatiShelf on a folder holding only the pickle: the same (a pickle is told by what
             it holds, not run)

Each is seen at two moments as it plays (the two pictures must differ), paused (Space) and
dragged along its bar to a quarter and three quarters (the time said moves with it, the pictures
differ), and then played on Spati, the assistant Spatiand comes with (F), and on the made-up pal's
figure (F again): a mannequin made with Blender by tools/mannequin.py, its left orange and its right
blue, put in a pal pack of the test's own.

    tools/motion-view-e2e.py [target/debug] [out-folder]

MVE_CASES=bvh,anim runs only those. The pictures are to be looked at: what a check here counts is
that something moved and that the figure named is the one playing it.

Nothing of anyone else's is touched: a home, a config folder (SPATIAND_APPS_CONFIG) and a runtime
folder of the test's own, removed after; SPATIAND_HMD=null and SPATIAND_INPUT=off.
"""

import importlib.util
import json
import math
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from scratch_dir import done, scratch  # noqa: E402

sys.dont_write_bytecode = True
here = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("e2e", os.path.join(here, "e2e_png.py"))
e2e = importlib.util.module_from_spec(spec)
spec.loader.exec_module(e2e)

BLENDER = os.environ.get("BLENDER", "/media/shared/Linux/App/Blender/current/blender")


# --- Quaternions, as (x, y, z, w).

def q_axis(axis, degrees):
    a = math.radians(degrees) / 2
    n = math.sqrt(sum(c * c for c in axis))
    return tuple(c / n * math.sin(a) for c in axis) + (math.cos(a),)


def q_mul(a, b):
    ax, ay, az, aw = a
    bx, by, bz, bw = b
    return (aw * bx + ax * bw + ay * bz - az * by, aw * by - ax * bz + ay * bw + az * bx, aw * bz + ax * by - ay * bx + az * bw, aw * bw - ax * bx - ay * by - az * bz)


# --- A BVH of CMU's layout and names.

CMU = [
    ("Hips", None, (0, 95, 0)), ("LeftUpLeg", "Hips", (9, -6, 0)), ("LeftLeg", "LeftUpLeg", (0, -42, 0)),
    ("LeftFoot", "LeftLeg", (0, -42, 0)), ("LeftToeBase", "LeftFoot", (0, -5, 13)),
    ("RightUpLeg", "Hips", (-9, -6, 0)), ("RightLeg", "RightUpLeg", (0, -42, 0)), ("RightFoot", "RightLeg", (0, -42, 0)),
    ("RightToeBase", "RightFoot", (0, -5, 13)), ("Spine", "Hips", (0, 12, 0)), ("Spine1", "Spine", (0, 14, 0)),
    ("Neck", "Spine1", (0, 22, 0)), ("Head", "Neck", (0, 10, 0)), ("LeftShoulder", "Spine1", (3, 18, 0)),
    ("LeftArm", "LeftShoulder", (13, 0, 0)), ("LeftForeArm", "LeftArm", (27, 0, 0)), ("LeftHand", "LeftForeArm", (25, 0, 0)),
    ("RightShoulder", "Spine1", (-3, 18, 0)), ("RightArm", "RightShoulder", (-13, 0, 0)), ("RightForeArm", "RightArm", (-27, 0, 0)),
    ("RightHand", "RightForeArm", (-25, 0, 0)),
]


def write_bvh(path, frames=60):
    out = ["HIERARCHY"]

    def joint(name, depth):
        pad = "  " * depth
        parent, off = next((p, o) for n, p, o in CMU if n == name)
        out.append(f"{pad}{'ROOT' if parent is None else 'JOINT'} {name}")
        out.append(pad + "{")
        out.append(f"{pad}  OFFSET {off[0]} {off[1]} {off[2]}")
        out.append(f"{pad}  CHANNELS " + ("6 Xposition Yposition Zposition Zrotation Xrotation Yrotation" if parent is None else "3 Zrotation Xrotation Yrotation"))
        children = [n for n, p, _ in CMU if p == name]
        for c in children:
            joint(c, depth + 1)
        if not children:
            out.append(f"{pad}  End Site")
            out.append(pad + "  {")
            out.append(f"{pad}    OFFSET 0 {-3 if 'Toe' in name else 8} {3 if 'Toe' in name else 0}")
            out.append(pad + "  }")
        out.append(pad + "}")
    joint("Hips", 0)
    out += ["MOTION", f"Frames: {frames}", f"Frame Time: {1 / 30:.6f}"]
    for f in range(frames):
        s = math.sin(2 * math.pi * f / frames)
        values = []
        for name, parent, _ in CMU:
            z = x = y = 0.0
            if parent is None:
                values += [0.0, 95.0 + 2.0 * abs(s), 0.0]
            if name == "LeftUpLeg":
                x = 30 * s
            if name == "RightUpLeg":
                x = -30 * s
            if name in ("LeftLeg", "RightLeg"):
                x = 25 * (1 + (s if name == "LeftLeg" else -s)) * 0.5 + 5
            # Arms down at the sides, swinging against the legs.
            if name == "LeftArm":
                z, x = -75, -35 * s
            if name == "RightArm":
                z, x = 75, 35 * s
            if name in ("LeftForeArm", "RightForeArm"):
                y = 20 if name == "LeftForeArm" else -20
            values += [z, x, y]
        out.append(" ".join(f"{v:.4f}" for v in values))
    open(path, "w").write("\n".join(out) + "\n")


# --- Second Life's .anim, as the viewer writes version 1.

def write_anim(path, duration=2.0):
    def pack(x, lo, hi):
        return max(0, min(65535, round((x - lo) / (hi - lo) * 65535)))

    def keys(fn, n=9):
        return [(duration * i / (n - 1), fn(i / (n - 1))) for i in range(n)]

    up = lambda k: math.sin(math.pi * k)
    # SL's frame: +X front, +Y left, +Z up. Arms out along +-Y; about +X (the front) raises the
    # left and lowers the right, so the right turns the other way.
    bones = {
        "mShoulderLeft": keys(lambda k: q_axis((1, 0, 0), 70 * up(k))),
        "mShoulderRight": keys(lambda k: q_axis((1, 0, 0), -70 * up(k))),
        "mElbowLeft": keys(lambda k: q_axis((0, 0, 1), 60 * up(k))),
        "mElbowRight": keys(lambda k: q_axis((0, 0, 1), -60 * up(k))),
        # A bow from the hips, the knees bent.
        # (Over the whole of it, not back again: a quarter and three quarters differ.)
        "mTorso": keys(lambda k: q_axis((0, 1, 0), 25 * k)),
        "mHipLeft": keys(lambda k: q_axis((0, 1, 0), -40 * k)),
        "mHipRight": keys(lambda k: q_axis((0, 1, 0), -40 * k)),
        "mKneeLeft": keys(lambda k: q_axis((0, 1, 0), 70 * k)),
        "mKneeRight": keys(lambda k: q_axis((0, 1, 0), 70 * k)),
        "mFaceJaw": keys(lambda k: (0, 0, 0, 1)),
    }
    b = struct.pack("<HHif", 1, 0, 3, duration) + b"\0" + struct.pack("<ffiffII", 0.0, duration, 1, 0.3, 0.3, 1, len(bones) + 1)
    for name, ks in bones.items():
        b += name.encode() + b"\0" + struct.pack("<ii", 3, len(ks))
        for t, q in ks:
            if q[3] < 0:
                q = tuple(-c for c in q)
            b += struct.pack("<HHHH", pack(t, 0, duration), pack(q[0], -1, 1), pack(q[1], -1, 1), pack(q[2], -1, 1))
        b += struct.pack("<i", 0)
    # The pelvis sinking as the knees bend.
    pelvis = keys(lambda k: (0.0, 0.0, -0.15 * k))
    b += b"mPelvis\0" + struct.pack("<ii", 3, 0) + struct.pack("<i", len(pelvis))
    for t, p in pelvis:
        b += struct.pack("<HHHH", pack(t, 0, duration), pack(p[0], -5, 5), pack(p[1], -5, 5), pack(p[2], -5, 5))
    b += struct.pack("<i", 0)
    open(path, "wb").write(b)


# --- hemera's motion: SMPL's 22 joints.

SMPL = ["Pelvis", "L_Hip", "R_Hip", "Spine1", "L_Knee", "R_Knee", "Spine2", "L_Ankle", "R_Ankle", "Spine3", "L_Foot", "R_Foot",
        "Neck", "L_Collar", "R_Collar", "Head", "L_Shoulder", "R_Shoulder", "L_Elbow", "R_Elbow", "L_Wrist", "R_Wrist"]
SMPL_PARENTS = [-1, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 9, 9, 12, 13, 14, 16, 17, 18, 19]
SMPL_OFFSETS = [
    [-0.0018, 0.97017, 0.02822], [0.0695, -0.0914, -0.0043], [-0.0677, -0.0905, -0.0043], [-0.0025, 0.1089, -0.0267], [0.0343, -0.3755, -0.0045],
    [-0.0383, -0.3825, -0.0088], [0.0055, 0.1352, 0.0011], [-0.0136, -0.398, -0.0437], [0.0158, -0.3984, -0.0423], [0.0015, 0.0529, 0.0254],
    [0.0264, -0.0558, 0.1193], [-0.0254, -0.0482, 0.1233], [-0.0028, 0.2139, -0.0334], [0.0789, 0.1217, -0.0341], [-0.0818, 0.1188, -0.0386],
    [0.005, 0.065, 0.0513], [0.1225, 0.0452, -0.019], [-0.1137, 0.0473, -0.0085], [0.2553, -0.0156, -0.0229], [-0.2602, -0.0143, -0.0313],
    [0.2657, 0.0127, -0.0073], [-0.2691, 0.0068, -0.0063],
]


def write_hemera(path, frames=60):
    out = []
    for f in range(frames):
        k = f / (frames - 1)
        r = [(0.0, 0.0, 0.0, 1.0)] * 22
        # The right arm up (about +Z, its right pointing -X) and the forearm waving.
        r[17] = q_axis((0, 0, 1), -min(1.0, k * 3) * 75)
        r[19] = q_axis((0, 0, 1), -40 - 35 * math.sin(2 * math.pi * 2 * k))
        # The left arm down at its side.
        r[16] = q_axis((0, 0, 1), -70)
        r[15] = q_axis((0, 1, 0), 15 * math.sin(2 * math.pi * k))
        out.append({"translation": [0.0, 0.97, 0.0], "rotations": [list(q) for q in r]})
    json.dump({"object": "motion", "fps": 30, "loop": True, "seed": 11, "skeleton": {"joints": SMPL, "parents": SMPL_PARENTS, "offsets": SMPL_OFFSETS}, "frames": out}, open(path, "w"))


# --- A Three.js AnimationClip on Mixamo's names, no skeleton.

def write_three(path):
    bones = ["Hips", "Spine", "Spine1", "Spine2", "Neck", "Head", "LeftShoulder", "LeftArm", "LeftForeArm", "LeftHand", "RightShoulder",
             "RightArm", "RightForeArm", "RightHand", "LeftUpLeg", "LeftLeg", "LeftFoot", "LeftToeBase", "RightUpLeg", "RightLeg", "RightFoot", "RightToeBase"]
    times = [i / 10 for i in range(31)]
    tracks = []
    for b in bones:
        values = []
        for t in times:
            s = math.sin(2 * math.pi * t / 3)
            q = (0, 0, 0, 1)
            if b == "Hips":
                q = q_axis((0, 1, 0), 30 * s)
            if b == "Spine1":
                q = q_axis((0, 0, 1), 12 * s)
            if b == "LeftArm":
                q = q_axis((0, 0, 1), -60 + 50 * s)
            if b == "RightArm":
                q = q_axis((0, 0, 1), 60 + 50 * s)
            if b == "LeftForeArm":
                q = q_axis((0, 1, 0), 40)
            if b == "RightForeArm":
                q = q_axis((0, 1, 0), -40)
            values += list(q)
        tracks.append({"name": f"mixamorig{b}.quaternion", "times": times, "values": values, "type": "quaternion"})
    hips = []
    for t in times:
        hips += [0.0, 1.0 + 0.03 * math.sin(2 * math.pi * t / 1.5), 0.0]
    tracks.append({"name": "mixamorigHips.position", "times": times, "values": hips, "type": "vector"})
    json.dump({"name": "sway", "duration": 3.0, "tracks": tracks, "uuid": "made-up", "blendMode": 2500}, open(path, "w"))


def main():
    root = os.path.dirname(here)
    target = os.path.abspath(sys.argv[1]) if len(sys.argv) > 1 else os.path.join(root, "target", "debug")
    work = scratch("motion-view-e2e")
    out = os.path.abspath(sys.argv[2]) if len(sys.argv) > 2 else os.path.join(work, "out")
    os.makedirs(out, exist_ok=True)
    home = os.path.join(work, "home")
    config = os.path.join(work, "config")
    files = os.path.join(home, "Motions")
    os.makedirs(files, exist_ok=True)
    only = [c for c in os.environ.get("MVE_CASES", "").split(",") if c]

    # The made-up pal: a pack of the test's own, its figure a mannequin (no one's).
    pal = os.path.join(config, "apps", "assistant", "pals", "testpal")
    os.makedirs(pal, exist_ok=True)
    figure = os.path.join(pal, "figure.glb")
    made = subprocess.run([BLENDER, "-b", "--python", os.path.join(here, "mannequin.py"), "--", figure], capture_output=True, text=True, timeout=300)
    if not os.path.exists(figure):
        print("FAIL  the made-up pal's figure was not made:", made.stderr[-400:])
        sys.exit(1)
    json.dump({"name": "Testpal", "figure": "figure.glb"}, open(os.path.join(pal, "pal.json"), "w"))

    import motion_samples as ms

    def write_fbx(path, *extra):
        r = subprocess.run([BLENDER, "-b", "--python", os.path.join(here, "motion_samples_fbx.py"), "--", path, *extra], capture_output=True, text=True, timeout=300)
        if not os.path.exists(path):
            print("FAIL  the FBX was not made:", r.stderr[-400:])

    def write_fbx_text(path):
        binary = path + ".binary.fbx"
        write_fbx(binary)
        ms.fbx_to_ascii(binary, path)
        os.remove(binary)

    cases = {
        "bvh": ("walk.bvh", write_bvh),
        "anim": ("bow.anim", write_anim),
        "hemera": ("wave.json", write_hemera),
        "three": ("sway.json", write_three),
        "fbx": ("walk.fbx", write_fbx),
        "fbxtext": ("walk.fbx", write_fbx_text),
        "fbxbare": ("walk.fbx", lambda p: write_fbx(p, "--bare")),
        "npz": ("walk_poses.npz", ms.write_amass),
        "npy": ("walk_joints.npy", ms.write_joints),
        "hml": ("000021.npy", ms.write_features),
        "pkl": ("gWA_sFM_cAll_d25_mWA0_ch01.pkl", ms.write_aist),
        "unity": ("walk.anim", ms.write_unity_generic),
        "humanoid": ("walk.anim", ms.write_unity_humanoid),
    }
    # Each in a folder of its own: the bar along the foot is then where the rig clicks it, with
    # no strip of the folder's files under it.
    for name, (file, write) in cases.items():
        if only and name not in only:
            continue
        os.makedirs(os.path.join(files, name), exist_ok=True)
        write(os.path.join(files, name, file))
    shelf_dir = os.path.join(home, "ShelfOnly")
    os.makedirs(shelf_dir, exist_ok=True)
    write_hemera(os.path.join(shelf_dir, "wave.json"))
    shelf_pkl = os.path.join(home, "ShelfPickle")
    os.makedirs(shelf_pkl, exist_ok=True)
    # 2.5 s: two pictures 0.7 s apart never land on the same moment of a short loop.
    ms.write_aist(os.path.join(shelf_pkl, "dance.pkl"), frames=150, protocol=4)

    logs = {}

    def run(name, program, opened, steps):
        runtime = tempfile.mkdtemp(prefix="mve-", dir="/tmp")
        launcher = os.path.join(work, f"{name}.sh")
        open(launcher, "w").write(f'#!/bin/sh\nexec "{os.path.join(target, program)}" "{opened}"\n')
        os.chmod(launcher, 0o755)
        env = dict(os.environ)
        for drop in ("DISPLAY", "WAYLAND_DISPLAY"):
            env.pop(drop, None)
        env.update({
            "XDG_RUNTIME_DIR": runtime, "HOME": home, "XDG_CONFIG_HOME": os.path.join(home, ".config"),
            "XDG_CACHE_HOME": os.path.join(home, ".cache"), "XDG_DATA_HOME": os.path.join(home, ".local", "share"),
            "SPATIAND_APPS_CONFIG": config, "SPATIAND_APPS_DIR": target,
            "EGL_PLATFORM": "surfaceless", "SPATIAND_BACKEND": "snapshot", "SPATIAND_SNAPSHOT": os.path.join(out, f"{name}.png"),
            "SPATIAND_SNAPSHOT_MODE": "flat", "SPATIAND_CLIENT": launcher, "SPATIAND_HMD": "null", "SPATIAND_INPUT": "off",
            "SPATIAND_STEPS": ";".join(steps), "RUST_LOG": "info",
        })
        log = os.path.join(out, f"{name}-spatiand.log")
        with open(log, "w") as f:
            room = subprocess.Popen([os.path.join(target, "spatiand")], env=env, stdout=f, stderr=subprocess.STDOUT)
            try:
                room.wait(timeout=300)
            except subprocess.TimeoutExpired:
                room.kill()
                room.wait()
        apps = os.path.join(home, ".local", "share", "spatiand-apps.log")
        said = open(apps, errors="replace").read() if os.path.exists(apps) else ""
        if os.path.exists(apps):
            shutil.move(apps, os.path.join(out, f"{name}-apps.log"))
        logs[name] = (open(log, errors="replace").read(), said)
        shutil.rmtree(runtime, ignore_errors=True)

    def described(name):
        said = []
        for line in logs.get(name, ("", ""))[0].splitlines():
            if "describe: said " in line:
                try:
                    said.append(json.loads(line.split("describe: said ", 1)[1]).get("text", ""))
                except ValueError:
                    said.append(line)
        return said

    def row(text, what):
        return next((l[len(what) + 2:] for l in text.splitlines() if l.startswith(what + ": ")), None)

    def at(text):
        r = row(text, "At")
        try:
            return float(r.split(" s", 1)[0]) if r else None
        except ValueError:
            return None

    space, f_key = "key:57", "key:33"
    # The bar's track, along the window's foot: a quarter and three quarters along it.
    track_y = 834 / 900
    quarter, three_quarters = (128 + 0.25 * 682) / 1440, (128 + 0.75 * 682) / 1440

    def play_steps(name, opening_wait=8):
        shot = lambda tag: f"dump:{os.path.join(out, f'{name}-{tag}.png')}"
        return [f"wait:{opening_wait}", "window:SpatiLoupe", "describe", shot("a"), "wait:0.7", shot("b"), "describe",
                space, "wait:0.5", f"move:0.5,{track_y - 0.1}", "wait:0.3", f"click:{quarter},{track_y}", "wait:0.6", "describe", shot("quarter"),
                f"click:{three_quarters},{track_y}", "wait:0.6", "describe", shot("three-quarters"),
                f_key, "wait:6", "describe", shot("spati"), space, "wait:0.8", shot("spati-b"), space,
                f_key, "wait:6", "describe", shot("pal"), space, "wait:0.8", shot("pal-b"), "describe"]

    for name, (file, _) in cases.items():
        if not only or name in only:
            run(name, "spatiloupe", os.path.join(files, name, file), play_steps(name))
    if not only or "shelf" in only:
        # SpatiShelf on a folder of one: Enter opens what the cursor is on, as a double click.
        run("shelf", "spatishelf", shelf_dir, ["wait:8", "window:ShelfOnly", "key:28", "wait:10", "window:SpatiLoupe", "describe",
                                               f"dump:{os.path.join(out, 'shelf-a.png')}", "wait:0.7", f"dump:{os.path.join(out, 'shelf-b.png')}", "describe"])
    if not only or "keep" in only:
        # The figure chosen stays for the next motion opened while SpatiLoupe runs (the owner,
        # 2026-12-17): a folder of a BVH and a motion made from words; F on the first, then the next.
        keep_dir = os.path.join(files, "keep")
        os.makedirs(keep_dir, exist_ok=True)
        write_bvh(os.path.join(keep_dir, "a-walk.bvh"))
        write_hemera(os.path.join(keep_dir, "b-wave.json"))
        run("keep", "spatiloupe", os.path.join(keep_dir, "a-walk.bvh"),
            ["wait:8", "window:SpatiLoupe", "describe", f_key, "wait:6", f_key, "wait:6", "describe", "key:106", "wait:8", "describe",
             f"dump:{os.path.join(out, 'keep-next.png')}", "key:105", "wait:8", "describe"])
    if not only or "shelfpkl" in only:
        run("shelfpkl", "spatishelf", shelf_pkl, ["wait:8", "window:ShelfPickle", "key:28", "wait:10", "window:SpatiLoupe", "describe",
                                                   f"dump:{os.path.join(out, 'shelfpkl-a.png')}", "wait:0.7", f"dump:{os.path.join(out, 'shelfpkl-b.png')}", "describe"])

    failures = []

    def check(what, ok):
        print(("ok    " if ok else "FAIL  ") + what)
        if not ok:
            failures.append(what)

    def differ(a, b):
        """How many pixels of two pictures are not alike."""
        if not (os.path.exists(a) and os.path.exists(b)):
            return -1
        wa, ha, ra = e2e.read_png(a)
        wb, hb, rb = e2e.read_png(b)
        if (wa, ha) != (wb, hb):
            return -1
        return sum(1 for y in range(0, ha, 2) for x in range(0, wa, 2) if sum(abs(int(p) - int(q)) for p, q in zip(ra[y][x][:3], rb[y][x][:3])) > 40)

    for name in [n for n in list(cases) if n in logs]:
        d = described(name)
        d += [""] * (8 - len(d))
        check(f"{name}: opened as a motion ({row(d[0], 'Motion')}), played on the neutral figure ({row(d[0], 'Played on')})", row(d[0], "Played on") == "Neutral" and row(d[0], "Motion") is not None)
        moved = differ(os.path.join(out, f"{name}-a.png"), os.path.join(out, f"{name}-b.png"))
        check(f"{name}: it plays: two moments 0.7 s apart differ ({moved} pixels; said at {at(d[0])} and {at(d[1])} s)", moved > 300 and at(d[1]) != at(d[0]))
        a, b = at(d[2]), at(d[3])
        length = row(d[0], "Length")
        check(f"{name}: dragged along its bar, paused: a quarter is {a} s, three quarters {b} s, of {length}", a is not None and b is not None and b > a + 0.3 and "paused" in (row(d[3], "At") or ""))
        scrubbed = differ(os.path.join(out, f"{name}-quarter.png"), os.path.join(out, f"{name}-three-quarters.png"))
        check(f"{name}: and the figure moved with it ({scrubbed} pixels)", scrubbed > 300)
        check(f"{name}: F plays it on Spati ({row(d[4], 'Played on')}; {row(d[4], 'Not played')})", row(d[4], "Played on") == "Spati")
        on_spati = differ(os.path.join(out, f"{name}-spati.png"), os.path.join(out, f"{name}-spati-b.png"))
        check(f"{name}: which plays it ({on_spati} pixels between two moments)", on_spati > 300)
        check(f"{name}: F plays it on the made-up pal's figure ({row(d[5], 'Played on')}; {row(d[5], 'Not played')})", row(d[5], "Played on") == "Testpal")
        on_pal = differ(os.path.join(out, f"{name}-pal.png"), os.path.join(out, f"{name}-pal-b.png"))
        check(f"{name}: which plays it ({on_pal} pixels between two moments)", on_pal > 300)
        check(f"{name}: SpatiLoupe did not end", "panicked" not in logs[name][1])
    for shelf, file, kind in (("shelf", "wave.json", "motion made from words"), ("shelfpkl", "dance.pkl", "SMPL motion")):
        if shelf not in logs:
            continue
        d = described(shelf)
        first = d[0] if d else ""
        check(f"{shelf}: Enter on {file} in SpatiShelf opened SpatiLoupe's motion view ({row(first, 'Name')}, {row(first, 'Motion')})", row(first, "Motion") == kind and row(first, "Name") == file)
        moved = differ(os.path.join(out, f"{shelf}-a.png"), os.path.join(out, f"{shelf}-b.png"))
        check(f"{shelf}: and it plays ({moved} pixels)", moved > 300)

    if "keep" in logs:
        d = described("keep")
        said = [(row(t, "Name"), row(t, "Played on")) for t in d]
        check(f"keep: the first opens on Neutral ({said[:1]})", len(said) > 0 and said[0][1] == "Neutral")
        check(f"keep: F, and F again, puts it on the pal ({said[1:2]})", len(said) > 1 and said[1][1] == "Testpal")
        check(f"keep: the next file opens on the pal too ({said[2:3]})", len(said) > 2 and said[2] == ("b-wave.json", "Testpal"))
        check(f"keep: and back to the first, still on the pal ({said[3:4]})", len(said) > 3 and said[3] == ("a-walk.bvh", "Testpal"))

    time.sleep(1)
    left_over = subprocess.run(["pgrep", "-f", work], capture_output=True, text=True).stdout.split()
    check(f"nothing of the test is left running ({left_over})", not left_over)
    if os.environ.get("MVE_KEEP"):
        print(f"kept: {work}")
    else:
        keep = os.path.join(os.path.dirname(work), "motion-view-pictures")
        shutil.rmtree(keep, ignore_errors=True)
        shutil.copytree(out, keep)
        done(work)
        out = keep
    print(f"pictures and logs in {out}")
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
