#!/usr/bin/env python3
"""Spati as the page draws it: the room's own figure, made small enough for a page.

    cargo run -p spatiand-figure --example spati -- /tmp/spati.glb
    python3 website/tools/figure.py /tmp/spati.glb website/src/img/spati.json

The room makes the figure itself (crates/spatiand-figure/src/spati) and draws all of its moves; the
page needs three. What is kept: the shape in whole numbers, the faces for a blink, a smile and an
open mouth, and MOVES, twelve pictures a second.
"""
import json
import struct
import sys

MOVES = ("idle", "wave", "spin")
FACES = ("blink", "happy", "aa")
RATE = 12
UNIT = 8192  # a length of 1 in the file's whole numbers


def read(path):
    data = open(path, "rb").read()
    size = struct.unpack("<I", data[12:16])[0]
    doc, body = json.loads(data[20:20 + size]), data[28 + size:]

    def values(index):
        a = doc["accessors"][index]
        view = doc["bufferViews"][a["bufferView"]]
        at = view.get("byteOffset", 0) + a.get("byteOffset", 0)
        kind = {5121: "B", 5123: "H", 5125: "I", 5126: "f"}[a["componentType"]]
        wide = {"SCALAR": 1, "VEC2": 2, "VEC3": 3, "VEC4": 4, "MAT4": 16}[a["type"]]
        flat = struct.unpack_from(f"<{a['count'] * wide}{kind}", body, at)
        return [flat[i:i + wide] for i in range(0, len(flat), wide)]

    return doc, values


def between(times, keys, t, turn):
    """A track at `t`: between its two keys, a turn the short way."""
    if t <= times[0]:
        return keys[0]
    for i in range(1, len(times)):
        if t <= times[i]:
            f = (t - times[i - 1]) / max(times[i] - times[i - 1], 1e-9)
            a, b = keys[i - 1], keys[i]
            if turn and sum(x * y for x, y in zip(a, b)) < 0:
                b = [-x for x in b]
            v = [x + (y - x) * f for x, y in zip(a, b)]
            if turn:
                n = sum(x * x for x in v) ** 0.5
                v = [x / n for x in v]
            return v
    return keys[-1]


def placed(m, v, moved):
    """`v` through the matrix `m` (its columns one after another): a place, or a way."""
    return [m[r] * v[0] + m[4 + r] * v[1] + m[8 + r] * v[2] + m[12 + r] * moved for r in range(3)]


def steps(rows):
    """Each number as how far it is from the one before it in its own column: small ones, which
    pack well on their way to the page."""
    out, last = [], [0] * len(rows[0])
    for row in rows:
        out.extend(v - w for v, w in zip(row, last))
        last = row
    return out


def main():
    source, target = sys.argv[1:3]
    doc, values = read(source)
    nodes = doc["nodes"]
    parent = {c: i for i, n in enumerate(nodes) for c in n.get("children", [])}
    whole = lambda v, k: [round(x * k) for x in v]

    parts = []
    for at, node in enumerate(nodes):
        if "mesh" not in node:
            continue
        mesh = doc["meshes"][node["mesh"]]
        names = (mesh.get("extras") or {}).get("targetNames", [])
        joints = doc["skins"][node["skin"]]["joints"] if "skin" in node else None
        for p in mesh["primitives"]:
            has = p["attributes"]
            light = (doc["materials"][p["material"]].get("extras") or {})
            points, normals = values(has["POSITION"]), values(has["NORMAL"])
            part = {"node": at, "glow": round(light.get("glow", 0), 3), "gloss": round(light.get("gloss", 0), 3)}
            if joints:
                # Each corner on its nearest joint alone, and in that joint's own frame: nothing
                # more for the page to undo. (Only two cubes of the body hang between two.)
                on = [j[max(range(4), key=lambda k: w[k])] for j, w in zip(values(has["JOINTS_0"]), values(has["WEIGHTS_0"]))]
                skin = doc["skins"][node["skin"]]
                if "inverseBindMatrices" in skin:
                    undo = values(skin["inverseBindMatrices"])
                    points = [placed(undo[j], v, 1) for j, v in zip(on, points)]
                    normals = [placed(undo[j], v, 0) for j, v in zip(on, normals)]
                part["joints"] = steps([[joints[j]] for j in on])
            part |= {"points": steps([whole(v, UNIT) for v in points]), "normals": steps([whole(v, 127) for v in normals]),
                     "colors": steps([whole(v[:3], 255) for v in values(has["COLOR_0"])]),
                     "faces": steps([[i[0]] for i in values(p["indices"])])}
            if names:
                part["looks"] = {n: steps([whole(v, UNIT) for v in values(p["targets"][names.index(n)]["POSITION"])]) for n in FACES}
            parts.append(part)

    moves = {}
    for a in doc["animations"]:
        if a["name"] not in MOVES:
            continue
        tracks, length = [], 0.0
        for c in a["channels"]:
            s = a["samplers"][c["sampler"]]
            times, keys = [t[0] for t in values(s["input"])], values(s["output"])
            length = max(length, times[-1])
            tracks.append((c["target"]["node"], c["target"]["path"], times, keys))
        frames = round(length * RATE) + 1
        kept = []
        for node, path, times, keys in tracks:
            turn, k = path == "rotation", 16383 if path == "rotation" else UNIT
            rows = [whole(between(times, keys, i * length / (frames - 1), turn), k) for i in range(frames)]
            if all(max(r[i] for r in rows) - min(r[i] for r in rows) < 3 for i in range(len(rows[0]))):
                rows = rows[:1]
            kept.append([node, path[0], steps(rows)])
        moves[a["name"]] = {"length": round(length, 3), "frames": frames, "tracks": kept}

    rest = lambda n: [round(x, 5) for x in (*n.get("translation", (0, 0, 0)), *n.get("rotation", (0, 0, 0, 1)), *n.get("scale", (1, 1, 1)))]
    made = {"about": "Spati, made by website/tools/figure.py from the room's own figure", "unit": UNIT,
            "nodes": [[parent.get(i, -1), *rest(n)] for i, n in enumerate(nodes)],
            "head": next(i for i, n in enumerate(nodes) if n.get("name") == "Head"), "parts": parts, "moves": moves}
    text = json.dumps(made, separators=(",", ":"))
    open(target, "w").write(text)
    import gzip
    print(f"{target}: {len(text) >> 10} KB, {len(gzip.compress(text.encode(), 9)) >> 10} KB on its way to the page")


if __name__ == "__main__":
    main()
