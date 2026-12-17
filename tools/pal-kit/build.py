"""Spatiand pal builder kit: a MakeHuman figure for a SpatiPal pal, made in Blender.

    blender -b --python build.py -- settings.json

Builds a MakeHuman body (with MPFB, MakeHuman's Blender extension) that stays, and clothes and hair over
it as layers -- each fitted to the body and rigged with its own weights, so that it moves with the skin
and hides nothing -- with face expressions as shape keys, hair that swings, and a set of animations;
and writes it as a glTF binary (figure.glb) which the room reads (docs/pal-kit.md, and docs/spatipal-pals.md
for the figure's format). Every feature is switched on by a key of the settings file; docs/pal-kit.md
lists them. Files are written relative to the folder the command is run in.
"""

import importlib
import json
import math
import os
import sys

import bpy
from mathutils import Matrix, Quaternion, Vector

SPEC = os.path.abspath(sys.argv[sys.argv.index("--") + 1])
with open(SPEC) as _f:
    cfg = json.load(_f)
ROOT = os.getcwd()
OUT = os.path.join(ROOT, cfg.get("out", "figure.glb"))
FPS = 30
scene = bpy.context.scene

DEFAULT_FACES = {
    "blink": {"eye-left-closure": 1, "eye-right-closure": 1},
    "aa": {"mouth-open": 0.5},
    "oh": {"mouth-open": 0.25, "mouth-pursing": 0.7},
    "happy": {"mouth-corner-puller": 1, "eye-left-slit": 0.25, "eye-right-slit": 0.25},
    "relaxed": {"mouth-corner-puller": 0.35},
    "surprised": {"eyebrows-left-up": 1, "eyebrows-right-up": 1, "eye-left-opened-up": 0.6, "eye-right-opened-up": 0.6, "mouth-open": 0.15},
    "smile": {"mouth-corner-puller": 0.8},
    "grin": {"mouth-corner-puller": 1, "mouth-open": 0.1, "eye-left-slit": 0.3, "eye-right-slit": 0.3},
    "wink": {"eye-left-closure": 1, "mouth-corner-puller": 0.4},
    "pout": {"mouth-protusion": 1, "mouth-depression": 0.4},
    "angry": {"eyebrows-left-down": 1, "eyebrows-right-down": 1, "mouth-compression": 0.6},
    "sad": {"eyebrows-left-inner-up": 1, "eyebrows-right-inner-up": 1, "mouth-depression": 0.8},
    "eyebrow_raise": {"eyebrows-left-up": 1, "mouth-corner-puller": 0.25},
    "kiss": {"mouth-pursing": 1, "mouth-protusion": 0.6},
}


def log(*a):
    """Print a progress line."""
    print("pal-kit:", *a, flush=True)


def need(path, key):
    """The attribute `key` of the MPFB module whose name ends with `path`; stops with a message if MPFB is not installed."""
    for m in list(sys.modules):
        if m.endswith(path):
            return getattr(importlib.import_module(m), key)
    raise SystemExit("MPFB is not installed: " + path)


HumanService = need("mpfb.services.humanservice", "HumanService")
TargetService = need("mpfb.services.targetservice", "TargetService")
AssetService = need("mpfb.services.assetservice", "AssetService")
ExportService = need("mpfb.services.exportservice", "ExportService")
LocationService = need("mpfb.services.locationservice", "LocationService")
HumanObjectProperties = need("mpfb.entities.objectproperties", "HumanObjectProperties")


def find(name, subdir):
    """The file of the MPFB asset `name` in the asset folder `subdir` (clothes, hair, skins...); stops if there is none."""
    for n in (name, name + ".mhclo", name + ".mhmat"):
        path = AssetService.find_asset_absolute_path(n, asset_subdir=subdir)
        if path:
            return path
    for base in (LocationService.get_user_data(subdir),):
        d = os.path.join(base, name)
        if os.path.isdir(d):
            for f in sorted(os.listdir(d)):
                if f.endswith(".mhclo") or f.endswith(".mhmat"):
                    return os.path.join(d, f)
    raise SystemExit(f"no {subdir} asset {name}")


def select_only(o):
    """Make `o` the only selected, active object."""
    for x in bpy.context.selected_objects:
        x.select_set(False)
    o.select_set(True)
    bpy.context.view_layer.objects.active = o


# --- the body, and the clothes over it ---


def make_body():
    """The MakeHuman body from the settings' `macros` and `targets`, with its skin and the game-engine skeleton;
    returns (body, rig).
    """
    body = HumanService.create_human()
    for key, value in cfg.get("macros", {}).items():
        HumanObjectProperties.set_value(key, value, entity_reference=body)
    TargetService.reapply_macro_details(body)
    targets = LocationService.get_mpfb_data("targets")
    for target, weight in cfg.get("targets", {}).items():
        TargetService.load_target(body, os.path.join(targets, target), weight=weight)
    HumanService.set_character_skin(find(cfg["skin"], "skins"), body, skin_type="GAMEENGINE")
    rig = HumanService.add_builtin_rig(body, "game_engine")
    return body, rig


def tint_eyes(eyes, spec):
    """Give the irises another colour (`eye_tint`: hue, saturation, value). Only the coloured part of the eye's
    picture (its saturated pixels) is changed; the whites stay.
    """
    import colorsys
    import numpy as np
    if not spec or eyes is None:
        return
    for slot in eyes.material_slots:
        m = slot.material
        for n in (m.node_tree.nodes if m and m.node_tree else []):
            if n.type != 'TEX_IMAGE' or not n.image or n.image.get("tinted"):
                continue
            img = n.image
            px = np.array(img.pixels[:], dtype=np.float32).reshape(-1, 4)
            rgb = px[:, :3]
            mx, mn = rgb.max(1), rgb.min(1)
            sat = np.where(mx > 1e-4, (mx - mn) / np.maximum(mx, 1e-4), 0)
            k = np.clip((sat - 0.15) / 0.2, 0, 1)
            hue = spec.get("hue", 0.075)
            target = np.array(colorsys.hsv_to_rgb(hue, spec.get("saturation", 0.6), 1.0), np.float32)
            lum = rgb @ np.array([0.2126, 0.7152, 0.0722], np.float32)
            new = target[None, :] * (lum * spec.get("value", 0.9))[:, None]
            rgb[:] = rgb * (1 - k[:, None]) + new * k[:, None]
            img.pixels[:] = px.ravel()
            img["tinted"] = True
            img.update()
            img.pack()
            log("eyes: %s irises tinted (%d pixels)" % (img.name, int((k > 0.5).sum())))


def wear(body, subdir, name, kind):
    """Put the MPFB asset `name` of the folder `subdir` on the body, without its subdivision modifier; returns the object."""
    o = HumanService.add_mhclo_asset(find(name, subdir), body, asset_type=kind, subdiv_levels=0, material_type="GAMEENGINE")
    for m in list(o.modifiers):
        if m.type == 'SUBSURF':
            o.modifiers.remove(m)
    return o


def skirt_weights(o, rig):
    """Weight a long skirt to hang from the hips: below them it follows the pelvis and, the lower it is, the
    thighs (by side), never the calves, which would tear it open in a stride.
    """
    hip = (rig.matrix_world @ rig.data.bones["thigh_l"].head_local).z
    knee = (rig.matrix_world @ rig.data.bones["calf_l"].head_local).z
    mid = (rig.matrix_world @ rig.data.bones["pelvis"].head_local).x
    names = ("pelvis", "thigh_l", "thigh_r")
    groups = {n: (o.vertex_groups.get(n) or o.vertex_groups.new(name=n)) for n in names}
    leg_bones = [g for g in o.vertex_groups if any(k in g.name for k in ("calf", "foot", "ball", "thigh", "pelvis"))]
    moved = 0
    for v in o.data.vertices:
        p = o.matrix_world @ v.co
        if p.z >= hip:
            continue
        t = min(1.0, (hip - p.z) / max(hip - knee, 1e-3))
        x = min(1.0, max(0.0, (p.x - mid) / 0.10 + 0.5))
        side = x * x * (3 - 2 * x)
        leg = min(1.0, 0.55 + 0.5 * t)
        for g in leg_bones:
            g.remove([v.index])
        groups["pelvis"].add([v.index], 1.0 - leg, 'REPLACE')
        groups["thigh_l"].add([v.index], leg * side, 'REPLACE')
        groups["thigh_r"].add([v.index], leg * (1.0 - side), 'REPLACE')
        moved += 1
    log("skirt: %s hangs from the hips (%d vertices)" % (o.get("asset", o.name), moved))


def crop_garment(o, rig, spec):
    """Cut a garment off below a height: faces lower than the head of the bone `bone` plus `above` metres are
    removed, after a cut along a level line so that the hem is straight (a T-shirt made a crop top).
    """
    import bmesh
    z = (rig.matrix_world @ rig.data.bones[spec.get("bone", "spine_02")].head_local).z + spec.get("above", 0.0)
    mw = o.matrix_world
    inv = mw.inverted()
    bm = bmesh.new()
    bm.from_mesh(o.data)
    geom = list(bm.verts) + list(bm.edges) + list(bm.faces)
    bmesh.ops.bisect_plane(bm, geom=geom, dist=1e-6, plane_co=inv @ Vector((0, 0, z)), plane_no=(inv.to_3x3() @ Vector((0, 0, 1))).normalized())
    gone = [f for f in bm.faces if (mw @ f.calc_center_median()).z < z]
    bmesh.ops.delete(bm, geom=gone, context='FACES')
    loose = [v for v in bm.verts if not v.link_faces]
    bmesh.ops.delete(bm, geom=loose, context='VERTS')
    bm.to_mesh(o.data)
    bm.free()
    o.data.update()
    log("crop: %s cut below %.3f (%d faces gone)" % (o.get("asset", o.name), z, len(gone)))


def stand_off(o, metres):
    """Move a garment `metres` out along its own surface normals, so that the skin does not show through where
    it was fitted close.
    """
    if metres <= 0:
        return
    normals = [Vector(v.normal) for v in o.data.vertices]
    blocks = o.data.shape_keys.key_blocks if o.data.shape_keys else None
    for i, v in enumerate(o.data.vertices):
        v.co += normals[i] * metres
        if blocks:
            for kb in blocks:
                kb.data[i].co += normals[i] * metres


def tint(o, rgb):
    """A garment's colour: its picture multiplied by `rgb` (the room does the same with glTF's base colour)."""
    for slot in o.material_slots:
        m = slot.material
        if not m or not m.node_tree:
            continue
        m = m.copy()
        slot.material = m
        bsdf = next((n for n in m.node_tree.nodes if n.type == 'BSDF_PRINCIPLED'), None)
        if bsdf is None:
            continue
        link = next((l for l in m.node_tree.links if l.to_socket == bsdf.inputs["Base Color"]), None)
        mix = m.node_tree.nodes.new("ShaderNodeMix")
        mix.data_type = 'RGBA'
        mix.blend_type = 'MULTIPLY'
        mix.inputs["Factor"].default_value = 1.0
        mix.inputs[7].default_value = (*rgb, 1.0)
        if link:
            m.node_tree.links.new(link.from_socket, mix.inputs[6])
        else:
            mix.inputs[6].default_value = bsdf.inputs["Base Color"].default_value
        m.node_tree.links.new(mix.outputs[2], bsdf.inputs["Base Color"])


def follow_skin(o, body):
    """Take a garment's weights again from the skin under it, the body as it is now (made lighter): each vertex
    from the nearest face of the skin, blended. The garment then moves with the skin in deep bends.
    """
    select_only(o)
    mod = o.modifiers.new("skin weights", 'DATA_TRANSFER')
    mod.object = body
    mod.use_vert_data = True
    mod.data_types_verts = {'VGROUP_WEIGHTS'}
    mod.vert_mapping = 'POLYINTERP_NEAREST'
    mod.layers_vgroup_select_src = 'ALL'
    mod.layers_vgroup_select_dst = 'NAME'
    bpy.ops.object.datalayout_transfer(modifier=mod.name)
    while o.modifiers.find(mod.name) > 0:
        bpy.ops.object.modifier_move_up(modifier=mod.name)
    bpy.ops.object.modifier_apply(modifier=mod.name)


def clear_of_skin(o, body, gap, reach=0.03):
    """Put each vertex of a garment at least `gap` outside the skin as it is now, moving it straight out from
    the nearest face of the skin. Only vertices within `reach` of the skin are moved; one far from it (a
    skirt's hem) is left. Returns how many moved.
    """
    from mathutils.bvhtree import BVHTree
    me = body.data
    tree = BVHTree.FromPolygons([v.co.copy() for v in me.vertices], [tuple(p.vertices) for p in me.polygons])
    to_body = body.matrix_world.inverted() @ o.matrix_world
    back = to_body.inverted()
    turn_back = back.to_3x3()
    blocks = o.data.shape_keys.key_blocks if o.data.shape_keys else []
    moved = 0
    for i, v in enumerate(o.data.vertices):
        at = to_body @ v.co
        loc, normal, _, dist = tree.find_nearest(at)
        if loc is None or dist > reach:
            continue
        side = (at - loc).dot(normal)
        if side >= gap:
            continue
        delta = (turn_back @ (normal * (gap - side)))
        v.co += delta
        for kb in blocks:
            kb.data[i].co += delta
        moved += 1
    return moved


def decimate(o, ratio, keep=None, keep_factor=1.0):
    """Make an object lighter, to `ratio` of its faces; the vertex group `keep` (the face) is kept finer by `keep_factor`."""
    if ratio >= 0.999:
        return
    select_only(o)
    mod = o.modifiers.new("lighter", 'DECIMATE')
    mod.ratio = ratio
    mod.use_collapse_triangulate = True
    if keep and o.vertex_groups.get(keep):
        mod.vertex_group = keep
        mod.invert_vertex_group = True
        mod.vertex_group_factor = keep_factor
    while o.modifiers.find(mod.name) > 0:
        bpy.ops.object.modifier_move_up(modifier=mod.name)
    bpy.ops.object.modifier_apply(modifier=mod.name)


CUT_OUT = ("hair", "eyebrow", "eyelash", "brow", "lash")


def simple_materials(objects, sizes):
    """Reduce every material to a picture of its colour, no larger than it needs to be: the room draws a
    material's colour and no more, and a figure is sent between machines whole. Only hair, brows and lashes
    keep their pictures' transparency (as PNG); the rest is opaque (written as JPEG). `sizes` limits the
    pictures: `skin`, `cut`, `other`.
    """
    seen = set()
    cut_images = set()
    for o in objects:
        cut = bool(o.get("cut")) or any(k in o.name.lower() for k in CUT_OUT) or any(k in (s.material.name.lower() if s.material else "") for s in o.material_slots for k in CUT_OUT)
        for slot in o.material_slots:
            m = slot.material
            if not m or not m.node_tree or m.name in seen:
                continue
            seen.add(m.name)
            bsdf = next((n for n in m.node_tree.nodes if n.type == 'BSDF_PRINCIPLED'), None)
            keep = ("Base Color", "Alpha") if cut else ("Base Color",)
            for link in list(m.node_tree.links):
                if bsdf and link.to_node == bsdf and link.to_socket.name not in keep:
                    m.node_tree.links.remove(link)
            if bsdf and not cut:
                bsdf.inputs["Alpha"].default_value = 1.0
                try:
                    m.surface_render_method = 'DITHERED'
                except AttributeError:
                    pass
                for n in m.node_tree.nodes:
                    if n.type == 'TEX_IMAGE' and n.image:
                        n.image["opaque"] = True
            for n in list(m.node_tree.nodes):
                if n.type in ('NORMAL_MAP', 'BUMP'):
                    m.node_tree.nodes.remove(n)
            if cut:
                cut_images.update(n.image.name for n in m.node_tree.nodes if n.type == 'TEX_IMAGE' and n.image)
            if bsdf:
                bsdf.inputs["Metallic"].default_value = 0.0
                bsdf.inputs["Roughness"].default_value = 0.7
            for n in list(m.node_tree.nodes):
                if n.type == 'TEX_IMAGE' and not any(l.from_node == n for l in m.node_tree.links):
                    m.node_tree.nodes.remove(n)
    for img in bpy.data.images:
        if img.users == 0:
            continue
        if img.size[0] == 0:
            try:
                img.reload()
                _ = img.pixels[0]
            except Exception:
                continue
        if img.size[0] == 0:
            continue
        if img.get("opaque"):
            img.alpha_mode = 'NONE'
        if img.get("skin") or "skin" in img.name.lower() or "litsphere" in img.name.lower():
            limit = sizes.get("skin", 1024)
        elif img.name in cut_images:
            limit = sizes.get("cut", 256)
        else:
            limit = sizes.get("other", 512)
        w, h = img.size
        if max(w, h) > limit:
            k = limit / max(w, h)
            img.scale(max(1, int(w * k)), max(1, int(h * k)))


# --- colours that can be changed ---


def colourable(o, name):
    """Make a layer's colour changeable: its material is named `name` (Blender adds ".001" to a second one of
    the same name, which the room reads as the same), its picture made grey -- only its light and shade --
    and its colour moved to the material's own base colour, which a colour asked for takes the place of.
    A garment of several colours is kept as it is.
    """
    import numpy as np
    for slot in o.material_slots:
        m = slot.material
        if not m or not m.node_tree:
            continue
        m.name = name
        bsdf = next((n for n in m.node_tree.nodes if n.type == 'BSDF_PRINCIPLED'), None)
        if bsdf is None:
            continue
        mix = next((n for n in m.node_tree.nodes if n.type == 'MIX' and n.blend_type == 'MULTIPLY'), None)
        tex = next((n for n in m.node_tree.nodes if n.type == 'TEX_IMAGE' and n.image), None)
        tinted = np.array(mix.inputs[7].default_value[:3]) if mix else np.ones(3)
        if tex is None:
            continue
        img = tex.image
        if not img.get("grey") and not img.get("kept"):
            w0, h0 = img.size
            px0 = np.array(img.pixels[:], dtype=np.float32).reshape(-1, 4)
            seen0 = px0[:, 3] > 0.5
            q = np.round(px0[:, :3] * 15).astype(int)
            keys = q[:, 0] * 256 + q[:, 1] * 16 + q[:, 2]
            vals, counts = np.unique(keys, return_counts=True)
            seen0 &= keys != vals[counts.argmax()]
            rgb = px0[seen0, :3]
            if len(rgb):
                c = rgb / np.maximum(rgb.sum(axis=1, keepdims=True), 1e-3)
                spread = float(np.sqrt(((c - c.mean(axis=0)) ** 2).sum(axis=1)).mean())
                if spread > 0.1 and mix is None and o.name.startswith("outfit="):
                    img["kept"] = True
                    log("colour: %s %s keeps its own colours (spread %.3f)" % (o.name, img.name, spread))
        if img.get("kept"):
            m.name = "fixed_" + name
            continue
        if not img.get("grey"):
            w, h = img.size
            px = np.array(img.pixels[:], dtype=np.float32).reshape(-1, 4)
            seen = px[:, 3] > 0.5
            if not seen.any():
                seen = np.ones(len(px), bool)
            lum = px[:, :3] @ np.array([0.2126, 0.7152, 0.0722], dtype=np.float32)
            top = float(np.percentile(lum[seen], 95)) or 1.0
            grey = np.clip(lum / top, 0.0, 1.0)
            mean = px[seen, :3].mean(axis=0)
            img["colour"] = [float(x) for x in mean / max(float(grey[seen].mean()), 1e-3)]
            px[:, 0] = px[:, 1] = px[:, 2] = grey
            img.pixels[:] = px.ravel()
            img["grey"] = True
            img.update()
        colour = np.array(img["colour"]) * tinted
        if colour.max() > 1.0:
            colour = colour / colour.max()
        if mix is None:
            mix = m.node_tree.nodes.new("ShaderNodeMix")
            mix.data_type = 'RGBA'
            mix.blend_type = 'MULTIPLY'
            mix.inputs["Factor"].default_value = 1.0
            link = next((l for l in m.node_tree.links if l.to_socket == bsdf.inputs["Base Color"]), None)
            if link:
                m.node_tree.links.new(link.from_socket, mix.inputs[6])
            m.node_tree.links.new(mix.outputs[2], bsdf.inputs["Base Color"])
        mix.inputs[7].default_value = (*[float(x) for x in colour], 1.0)
        log("colour: %s %s as %s" % (o.name, img.name, [round(float(x), 3) for x in colour]))


# --- clothes made on another body ---
#
# Garments made for another body (a reference body and its skeleton in a .blend file, such as an open
# avatar with a Second Life style skeleton) are brought onto this body in two steps. First they are
# carried from the reference body's proportions to this one's -- band by band up the body, by the height
# of the hips, waist, chest, shoulders and neck and the width and depth at each -- so that a garment keeps
# its own shape. Then, where they are close-fitting, the body is shaped to sit just inside them. Their own
# weights are kept; the reference skeleton's bones and collision volumes are named as this skeleton's.
# Group names of the reference skeleton are mapped here:


SL_TO_MH = {
    "mPelvis": {"pelvis": 1.0}, "PELVIS": {"pelvis": 1.0}, "BUTT": {"pelvis": 1.0},
    "LOWER_BACK": {"spine_01": 0.5, "spine_02": 0.5}, "BELLY": {"spine_01": 0.5, "spine_02": 0.5},
    "LEFT_HANDLE": {"spine_01": 0.5, "spine_02": 0.5}, "RIGHT_HANDLE": {"spine_01": 0.5, "spine_02": 0.5},
    "mTorso": {"spine_02": 1.0}, "mSpine1": {"spine_01": 1.0}, "mSpine2": {"spine_02": 1.0},
    "CHEST": {"spine_03": 1.0}, "LEFT_PEC": {"spine_03": 1.0}, "RIGHT_PEC": {"spine_03": 1.0}, "UPPER_BACK": {"spine_03": 1.0},
    "mChest": {"spine_03": 1.0}, "mSpine3": {"spine_03": 1.0}, "mSpine4": {"spine_03": 1.0},
    "NECK": {"neck_01": 1.0}, "mNeck": {"neck_01": 1.0},
    "L_CLAVICLE": {"clavicle_l": 1.0}, "R_CLAVICLE": {"clavicle_r": 1.0}, "mCollarLeft": {"clavicle_l": 1.0}, "mCollarRight": {"clavicle_r": 1.0},
    "mShoulderLeft": {"upperarm_l": 1.0}, "mShoulderRight": {"upperarm_r": 1.0}, "L_UPPER_ARM": {"upperarm_l": 1.0}, "R_UPPER_ARM": {"upperarm_r": 1.0},
    "L_UPPER_LEG": {"thigh_l": 1.0}, "R_UPPER_LEG": {"thigh_r": 1.0}, "mHipLeft": {"thigh_l": 1.0}, "mHipRight": {"thigh_r": 1.0},
    "L_LOWER_LEG": {"calf_l": 1.0}, "R_LOWER_LEG": {"calf_r": 1.0}, "mKneeLeft": {"calf_l": 1.0}, "mKneeRight": {"calf_r": 1.0},
}
SL_ARM = ("mShoulder", "mElbow", "mWrist", "mHand", "L_UPPER_ARM", "R_UPPER_ARM", "L_LOWER_ARM", "R_LOWER_ARM", "L_HAND", "R_HAND")
SL_HEAD = ("mHead", "mSkull", "mFace", "mEye", "HEAD")
SL_LEG = ("mHip", "mKnee", "mAnkle", "mFoot", "mToe", "L_UPPER_LEG", "R_UPPER_LEG", "L_LOWER_LEG", "R_LOWER_LEG", "L_FOOT", "R_FOOT")
MH_ARM = ("upperarm", "lowerarm", "hand", "index", "middle", "ring", "pinky", "thumb")
MH_HEAD = ("head",)
MH_LEG = ("thigh", "calf", "foot", "ball")


def torso_points(o, arm, head, leg):
    """The vertices of a body's trunk and neck, in the world: those weighted to no arm, head or leg by the name prefixes given."""
    import numpy as np
    w = o.matrix_world
    out = []
    for v in o.data.vertices:
        tot = sum(g.weight for g in v.groups) or 1.0
        a = h = l = 0.0
        for g in v.groups:
            n = o.vertex_groups[g.group].name
            if n.startswith(arm):
                a += g.weight
            elif n.startswith(head):
                h += g.weight
            elif n.startswith(leg):
                l += g.weight
        if a / tot < 0.25 and h / tot < 0.5 and l / tot < 0.5:
            out.append(tuple(w @ v.co))
    return np.array(out)


def sections(pts, z0, z1, step=0.01, band=0.012):
    """Half width, front and back of a trunk (an array of points) at each height from z0 to z1."""
    import numpy as np
    zs = np.arange(z0, z1 + 1e-9, step)
    rows = []
    for z in zs:
        sel = pts[np.abs(pts[:, 2] - z) < band]
        if len(sel) < 8:
            rows.append((np.nan, np.nan, np.nan))
            continue
        rows.append((np.percentile(np.abs(sel[:, 0]), 98), np.percentile(sel[:, 1], 2), np.percentile(sel[:, 1], 98)))
    rows = np.array(rows)
    for c in range(3):
        col = rows[:, c]
        good = ~np.isnan(col)
        rows[:, c] = np.interp(zs, zs[good], col[good])
    return zs, rows


def landmarks(pts, zs, rows, hip, shoulder, neck):
    """Heights of the crotch, waist, underbust, bust, shoulder and neck of a trunk, from its sections and its hip, shoulder and neck joints."""
    import numpy as np
    mid = pts[(np.abs(pts[:, 0]) < 0.012) & (pts[:, 2] > hip - 0.15)]
    crotch = float(mid[mid[:, 2] < hip + 0.05][:, 2].min()) if len(mid) else hip - 0.08
    between = (zs > hip + 0.04) & (zs < shoulder - 0.12)
    waist = float(zs[between][np.argmin(rows[between, 0])])
    side = pts[(np.abs(pts[:, 0]) > 0.03) & (np.abs(pts[:, 0]) < 0.14) & (pts[:, 2] > waist + 0.05) & (pts[:, 2] < shoulder)]
    tip = side[np.argmin(side[:, 1])]
    bust = float(tip[2])
    band = pts[np.abs(np.abs(pts[:, 0]) - abs(float(tip[0]))) < 0.02]
    def front(z):
        r = band[np.abs(band[:, 2] - z) < 0.004]
        return float(r[:, 1].min()) if len(r) else np.nan
    fw, fb = front(waist), float(tip[1])
    best, under = -1.0, (waist + bust) / 2
    for z in np.arange(waist + 0.01, bust - 0.005, 0.002):
        f = front(z)
        if np.isnan(f):
            continue
        line = fw + (fb - fw) * (z - waist) / max(bust - waist, 1e-3)
        if f - line > best:
            best, under = f - line, float(z)
    return {"crotch": crotch, "hip": hip, "waist": waist, "underbust": under, "bust": bust, "shoulder": shoulder, "neck": neck}


def smooth(a, n=4):
    """A moving average of `a` over 2n+1 values."""
    import numpy as np
    k = np.ones(2 * n + 1) / (2 * n + 1)
    pad = np.pad(a, n, mode="edge")
    return np.convolve(pad, k, mode="valid")


def warp_for(ref, ref_rig, body, rig):
    """A function carrying points from a reference body (`ref`, on the skeleton `ref_rig`) to this body. A
    height is carried through marks (`warp.marks`: crotch, hip, waist, underbust, bust, shoulder, neck) by a
    smooth monotone curve; then width, front and back are scaled by the ratio of the two bodies' sections at
    that height. From the bust up the width goes to the ratio of the shoulder joints, which is the same
    however the arms are held.
    """
    import numpy as np
    bone = lambda r, n: r.matrix_world @ r.data.bones[n].head_local
    src = torso_points(ref, SL_ARM, SL_HEAD, SL_LEG)
    dst = torso_points(body, MH_ARM, MH_HEAD, MH_LEG)
    s_marks = (bone(ref_rig, "mHipLeft").z, bone(ref_rig, "mShoulderLeft").z, bone(ref_rig, "mNeck").z)
    d_marks = (bone(rig, "thigh_l").z, bone(rig, "upperarm_l").z, bone(rig, "neck_01").z)
    zs_s, rows_s = sections(src, s_marks[0] - 0.2, s_marks[2] + 0.06)
    zs_d, rows_d = sections(dst, d_marks[0] - 0.2, d_marks[2] + 0.06)
    ls = landmarks(src, zs_s, rows_s, *s_marks)
    ld = landmarks(dst, zs_d, rows_d, *d_marks)
    knee_s, knee_d = bone(ref_rig, "mKneeLeft").z, bone(rig, "calf_l").z
    order = cfg.get("warp", {}).get("marks", ["crotch", "hip", "waist", "shoulder", "neck"])
    zk_s = [knee_s] + [ls[k] for k in order]
    zk_d = [knee_d] + [ld[k] for k in order]
    zk_s.append(ls["neck"] + 0.2)
    zk_d.append(ld["neck"] + 0.2 * (ld["neck"] - ld["shoulder"]) / max(ls["neck"] - ls["shoulder"], 1e-3))
    log("garments: marks on the reference", {k: round(v, 3) for k, v in ls.items()}, "on the body", {k: round(v, 3) for k, v in ld.items()})
    below = (zk_d[1] - zk_d[0]) / (zk_s[1] - zk_s[0])
    if cfg.get("warp", {}).get("smooth_heights", True):
        fz = smooth_map(zk_s, zk_d)
    else:
        fz = lambda z: np.where(z < zk_s[0], zk_d[0] + (z - zk_s[0]) * below, np.interp(z, zk_s, zk_d))
    mapped = fz(zs_s)
    def at_d(c):
        return np.interp(mapped, zs_d, rows_d[:, c])
    def spine(r, names):
        pts = [r.matrix_world @ r.data.bones[n].head_local for n in names]
        return lambda z: np.interp(z, [p.z for p in pts], [p.y for p in pts])
    mid_s = spine(ref_rig, ["mPelvis", "mTorso", "mChest", "mNeck", "mHead"])(zs_s)
    mid_d = spine(rig, ["pelvis", "spine_01", "spine_02", "spine_03", "neck_01", "head"])(mapped)
    lo = int(np.searchsorted(zs_s, ls["hip"]))
    hi = int(np.searchsorted(zs_s, ls[cfg.get("warp", {}).get("hold_above", "neck")]))
    def lim(a):
        a = np.clip(a, 0.55, 1.4)
        a[:lo] = a[lo]
        a[hi:] = a[hi]
        return a
    n_s = cfg.get("warp", {}).get("smooth", 4)
    sx = lim(at_d(0) / rows_s[:, 0])
    r_sh = abs(bone(rig, "upperarm_l").x) / max(abs(bone(ref_rig, "mShoulderLeft").x), 1e-3)
    b_i = int(np.searchsorted(zs_s, ls["bust"]))
    if 0 < b_i < len(zs_s):
        t = np.clip((zs_s - ls["bust"]) / max(ls["shoulder"] - ls["bust"], 1e-3), 0, 1)
        sx = np.where(zs_s > ls["bust"], sx[b_i] + (r_sh - sx[b_i]) * t, sx)
    log("garments: shoulder joints %.3f out on the reference skeleton, %.3f on the body: width x%.2f at the shoulder" % (abs(bone(ref_rig, "mShoulderLeft").x), abs(bone(rig, "upperarm_l").x), r_sh))
    sx = smooth(sx, n_s)
    sf = smooth(lim((mid_d - at_d(1)) / np.maximum(mid_s - rows_s[:, 1], 1e-3)), n_s)
    sb = smooth(lim((at_d(2) - mid_d) / np.maximum(rows_s[:, 2] - mid_s, 1e-3)), n_s)
    for z, a, b, c, w in zip(zs_s[::4], sx[::4], sf[::4], sb[::4], rows_s[::4, 0]):
        log("garments: at %.2f (half width %.3f): width x%.2f front x%.2f back x%.2f" % (z, w, a, b, c))
    mid_s, mid_d = smooth(mid_s), smooth(mid_d)
    log("garments: width ratio %.2f-%.2f, front %.2f-%.2f, back %.2f-%.2f" % (sx.min(), sx.max(), sf.min(), sf.max(), sb.min(), sb.max()))

    def warp(p):
        z = p[:, 2]
        c = lambda a: np.interp(z, zs_s, a)
        x = p[:, 0] * c(sx)
        ms, md = c(mid_s), c(mid_d)
        dy = p[:, 1] - ms
        y = md + dy * np.where(dy < 0, c(sf), c(sb))
        return np.stack([x, y, fz(z)], axis=1)
    return warp


def soften_mouth(body, spec):
    """Make some face shapes gentler at the mouth only: in the shapes named by `keys`, the movement round the
    lips is cut to `factor`, fading out by `radius` from the middle of the lips; eyes and cheeks move as before.
    Used where a smile held while the mouth is open would bring the inside of the mouth out through the lip corners.
    """
    import numpy as np
    g = body.vertex_groups.get("lips")
    if not g or not body.data.shape_keys:
        return
    keys = body.data.shape_keys.key_blocks
    def co_of(kb):
        c = np.empty(len(kb.data) * 3)
        kb.data.foreach_get("co", c)
        return c.reshape(-1, 3)
    basis = co_of(keys[0])
    lips = np.array([basis[v.index] for v in body.data.vertices if any(e.group == g.index and e.weight > 0.5 for e in v.groups)])
    mid = lips.mean(axis=0)
    r, f = spec.get("radius", 0.04), spec.get("factor", 0.5)
    d = np.linalg.norm((basis - mid) * [1.0, 0.6, 1.0], axis=1)
    k = 1 - (1 - f) * np.clip(1 - (d - 0.6 * r) / (0.4 * r), 0, 1)
    for kb in keys:
        if kb.name in spec.get("keys", []):
            new = basis + (co_of(kb) - basis) * k[:, None]
            kb.data.foreach_set("co", new.ravel())
            log("mouth: %s gentler round the mouth (x%.2f)" % (kb.name, f))


def mouth_material(body, spec):
    """Give the inside of the mouth a dark material of its own (and darken it in the skin picture). Without teeth or
    tongue an open mouth otherwise shows the skin picture's flat red. Faces behind the front of the lips by more than
    `behind`, within the mouth's width and height, and the lips' inner faces where they meet, take it.
    """
    import numpy as np
    g = body.vertex_groups.get("lips")
    if not g:
        return
    mw = body.matrix_world
    me = body.data
    L = np.array([tuple(mw @ v.co) for v in me.vertices if any(e.group == g.index and e.weight > 0.5 for e in v.groups)])
    lx, lfront, lz0, lz1 = L[:, 0].mean(), L[:, 1].min(), L[:, 2].min(), L[:, 2].max()
    wx = (L[:, 0].max() - L[:, 0].min()) / 2
    mat = bpy.data.materials.new("mouth")
    mat.use_nodes = True
    bsdf = mat.node_tree.nodes.get("Principled BSDF")
    bsdf.inputs["Base Color"].default_value = list(spec.get("colour", [0.10, 0.03, 0.03])) + [1.0]
    bsdf.inputs["Roughness"].default_value = 0.6
    mat.diffuse_color = list(spec.get("colour", [0.10, 0.03, 0.03])) + [1.0]
    me.materials.append(mat)
    slot = len(me.materials) - 1
    n = 0
    for p in me.polygons:
        c = mw @ p.center
        nz = (mw.to_3x3() @ p.normal).normalized()
        behind = c.y - lfront
        if abs(c.x - lx) > wx * 0.95 or not (lz0 - 0.012 < c.z < lz1 + 0.012) or behind > 0.10:
            continue
        if behind > 0.025 or (behind > spec.get("behind", 0.004) and nz.y > -0.2) or (behind > 0.0015 and abs(nz.z) > 0.6 and nz.y > -0.5 and abs(c.z - (lz0 + lz1) / 2) < (lz1 - lz0) * 0.25):
            p.material_index = slot
            n += 1
    log("mouth: %d faces inside the mouth made dark" % n)
    dark = {p.index for p in me.polygons if p.material_index == slot}
    me.calc_loop_triangles()
    img, mask = skin_mask(body, (Vector(), Vector()), lambda c, nrm, C, t: 1.0 if t.polygon_index in dark else 0.0, spec.get("bleed", 0.004))
    if img is not None:
        W, H = img.size
        px = np.array(img.pixels[:], dtype=np.float32).reshape(H, W, 4)
        rgb = px[:, :, :3]
        rgb += (np.array(spec.get("colour", [0.10, 0.03, 0.03]), np.float32)[None, None, :] - rgb) * mask[:, :, None]
        img.pixels[:] = px.ravel()
        img.update()
        log("mouth: %d pixels of the skin picture under it made dark" % int((mask > 0.1).sum()))


SL_SHIN = {"l": ("L_LOWER_LEG", "mKneeLeft", "mAnkleLeft", "L_FOOT", "mFootLeft", "mToeLeft"),
           "r": ("R_LOWER_LEG", "mKneeRight", "mAnkleRight", "R_FOOT", "mFootRight", "mToeRight")}


def shin_map(ref, ref_rig, body, rig):
    """A function for each side carrying a point from the reference body's lower leg to this body's: its place along the
    shin (knee to ankle) and round it, the length of the shin and the girth of the calf taken as this body's.
    The trunk's height and width do not carry what hangs on the lower legs.
    """
    import numpy as np
    from mathutils import Vector
    bone = lambda r, n: np.array((r.matrix_world @ r.data.bones[n].head_local)[:])
    maps = {}
    for side, (sk, sa, dk, da, dg) in {"l": ("mKneeLeft", "mAnkleLeft", "calf_l", "foot_l", "calf_l"),
                                        "r": ("mKneeRight", "mAnkleRight", "calf_r", "foot_r", "calf_r")}.items():
        ks, as_, kd, ad = bone(ref_rig, sk), bone(ref_rig, sa), bone(rig, dk), bone(rig, da)
        ls, ld = np.linalg.norm(as_ - ks), np.linalg.norm(ad - kd)
        us, ud = (as_ - ks) / ls, (ad - kd) / ld
        def girth(o, groups, k, u, l):
            idx = {o.vertex_groups[gname].index for gname in groups if o.vertex_groups.get(gname)}
            P = np.array([tuple(o.matrix_world @ v.co) for v in o.data.vertices if any(e.group in idx and e.weight > 0.5 for e in v.groups)])
            if not len(P):
                return None
            t = (P - k) @ u
            P = P[(t > 0.25 * l) & (t < 0.75 * l)]
            r = P - k - ((P - k) @ u)[:, None] * u
            return float(np.median(np.linalg.norm(r, axis=1)))
        gs = girth(ref, ("L_LOWER_LEG",) if side == "l" else ("R_LOWER_LEG",), ks, us, ls)
        gd = girth(body, (dg,), kd, ud, ld)
        g = gd / gs if gs and gd else ld / ls
        R = np.array(Vector(tuple(us)).rotation_difference(Vector(tuple(ud))).to_matrix())
        log("garments: %s shin %.3f long on the reference, %.3f on the body; calf %.3f round, %.3f on the body (x%.2f)" % (side, ls, ld, gs or 0, gd or 0, g))
        def m(P, ks=ks, us=us, ls=ls, kd=kd, ud=ud, ld=ld, g=g, R=R):
            t = (P - ks) @ us
            r = P - ks - t[:, None] * us
            return kd + (t * ld / ls)[:, None] * ud + (r @ R.T) * g
        maps[side] = m
    return maps


def tighten(objs, body, rig, spec):
    """Draw garments in towards the skin: each point's distance out from the skin past `gap` is cut to `k` above the hips,
    easing to `k_low` at the knees (`k` may be given by garment); the moves are smoothed over the cloth.
    """
    import numpy as np
    from mathutils import Vector
    from mathutils.bvhtree import BVHTree
    w = body.matrix_world
    tree = BVHTree.FromPolygons([w @ v.co for v in body.data.vertices], [tuple(p.vertices) for p in body.data.polygons])
    hip = (rig.matrix_world @ rig.data.bones["thigh_l"].head_local).z
    knee = (rig.matrix_world @ rig.data.bones["calf_l"].head_local).z
    gap, reach = spec.get("gap", 0.006), spec.get("reach", 0.2)
    for o in objs:
        kk = spec.get("k", 0.5)
        k_hi = kk.get(o["asset"][3:], 0.5) if isinstance(kk, dict) else kk
        k_lo = spec.get("k_low", 1.0)
        C = np.array([v.co[:] for v in o.data.vertices])
        move = np.zeros_like(C)
        for i, c in enumerate(C):
            loc, nrm, _, d = tree.find_nearest(Vector(c))
            if loc is None or d > reach:
                continue
            out = Vector(c) - loc
            if out.dot(nrm) <= 0 or d <= gap:
                continue
            t = min(1.0, max(0.0, (hip - c[2]) / max(hip - knee, 1e-3)))
            move[i] = -np.array(out.normalized()[:]) * (d - gap) * (1 - (k_hi + (k_lo - k_hi) * t))
        nb = [[] for _ in range(len(C))]
        for e in o.data.edges:
            a, b2 = e.vertices
            nb[a].append(b2)
            nb[b2].append(a)
        for _ in range(spec.get("smooth", 6)):
            move = 0.5 * move + 0.5 * np.array([move[n].mean(axis=0) if n else move[i] for i, n in enumerate(nb)])
        C += move
        o.data.vertices.foreach_set("co", C.ravel())
        o.data.update()


def smooth_map(xs, ys):
    """A smooth rising curve through the points (xs, ys): Fritsch-Carlson's monotone cubic, with no corner at any of them
    and as straight as the points let it be between.
    """
    import numpy as np
    xs, ys = np.asarray(xs, float), np.asarray(ys, float)
    h = np.diff(xs)
    d = np.diff(ys) / h
    m = np.empty(len(xs))
    m[0], m[-1] = d[0], d[-1]
    for i in range(1, len(xs) - 1):
        m[i] = 0.0 if d[i - 1] * d[i] <= 0 else (w1 := 2 * h[i] + h[i - 1], w2 := h[i] + 2 * h[i - 1]) and (w1 + w2) / (w1 / d[i - 1] + w2 / d[i])
    def f(x):
        x = np.asarray(x, float)
        i = np.clip(np.searchsorted(xs, x) - 1, 0, len(xs) - 2)
        t = (x - xs[i]) / h[i]
        h00, h10, h01, h11 = 2 * t**3 - 3 * t**2 + 1, t**3 - 2 * t**2 + t, -2 * t**3 + 3 * t**2, t**3 - t**2
        inside = h00 * ys[i] + h10 * h[i] * m[i] + h01 * ys[i + 1] + h11 * h[i] * m[i + 1]
        lo = ys[0] + (x - xs[0]) * m[0]
        hi = ys[-1] + (x - xs[-1]) * m[-1]
        return np.where(x < xs[0], lo, np.where(x > xs[-1], hi, inside))
    return f


def sl_garments(outfit, spec, body, rig):
    """Bring the garments of one outfit from a .blend made on another body onto this one, and return them.
    `spec`: `blend` (the file), `objects` (the garments' names in it), `body` (the reference body's name in
    it; its armature is found from its Armature modifier), `pictures`, `drop_materials`, `textures`, `ratio(s)`,
    `tighten`. They are carried from the reference body's proportions to this one's (warp_for, shin_map)
    and keep their own weights, the reference skeleton's bones and collision volumes renamed as this skeleton's.
    """
    import numpy as np
    path = os.path.expanduser(spec["blend"])
    names = list(spec["objects"])
    ref_name = spec.get("body", "Reference")
    before = set(bpy.data.objects)
    with bpy.data.libraries.load(path, link=False) as (src, dst):
        dst.objects = [n for n in src.objects if n in names + [ref_name]]
    got = {o.name: o for o in dst.objects if o}
    for o in got.values():
        scene.collection.objects.link(o)
    look_in = [os.path.abspath(os.path.expanduser(d)) for d in spec.get("textures", [])] + [os.path.dirname(path)]
    for name in names:
        for slot in got[name].material_slots:
            m = slot.material
            for node in (m.node_tree.nodes if m and m.node_tree else []):
                img = getattr(node, "image", None)
                if img is None or img.packed_file or img.size[0]:
                    continue
                file = os.path.basename(img.filepath)
                for d in look_in:
                    if os.path.isfile(os.path.join(d, file)):
                        img.filepath = os.path.abspath(os.path.join(d, file))
                        img.reload()
                        log("garments: picture %s found in %s" % (file, os.path.abspath(d)))
                        break
    by_file = {}
    for name in names:
        for slot in got[name].material_slots:
            m = slot.material
            for node in (m.node_tree.nodes if m and m.node_tree else []):
                img = getattr(node, "image", None)
                if img is None or img.packed_file:
                    continue
                key = os.path.abspath(bpy.path.abspath(img.filepath))
                node.image = by_file.setdefault(key, img)
    for img in list(bpy.data.images):
        if img.users == 0:
            bpy.data.images.remove(img)
    for name in names:
        for slot in got[name].material_slots:
            m = slot.material
            want = m and spec.get("pictures", {}).get(m.name.split(".")[0])
            if not want:
                continue
            here = os.path.dirname(path)
            m.use_nodes = True
            nt = m.node_tree
            nt.nodes.clear()
            out = nt.nodes.new("ShaderNodeOutputMaterial")
            bsdf = nt.nodes.new("ShaderNodeBsdfPrincipled")
            nt.links.new(bsdf.outputs["BSDF"], out.inputs["Surface"])
            img = nt.nodes.new("ShaderNodeTexImage")
            img.image = bpy.data.images.load(os.path.normpath(os.path.join(here, want["colour"])), check_existing=True)
            nt.links.new(img.outputs["Color"], bsdf.inputs["Base Color"])
            if want.get("normal"):
                nimg = nt.nodes.new("ShaderNodeTexImage")
                nimg.image = bpy.data.images.load(os.path.normpath(os.path.join(here, want["normal"])), check_existing=True)
                nimg.image.colorspace_settings.name = "Non-Color"
                nmap = nt.nodes.new("ShaderNodeNormalMap")
                nt.links.new(nimg.outputs["Color"], nmap.inputs["Color"])
                nt.links.new(nmap.outputs["Normal"], bsdf.inputs["Normal"])
            bsdf.inputs["Metallic"].default_value = want.get("metal", 0.0)
            bsdf.inputs["Roughness"].default_value = want.get("rough", 0.7)
            log("garments: %s %s dressed in %s" % (name, m.name, want["colour"]))
    drop = set(spec.get("drop_materials", []))
    for name in names:
        me = got[name].data
        gone = {i for i, m in enumerate(me.materials) if m and m.name.split(".")[0] in drop}
        if gone:
            import bmesh
            bm = bmesh.new()
            bm.from_mesh(me)
            bmesh.ops.delete(bm, geom=[f for f in bm.faces if f.material_index in gone], context='FACES')
            loose = [v for v in bm.verts if not v.link_faces]
            bmesh.ops.delete(bm, geom=loose, context='VERTS')
            bm.to_mesh(me)
            bm.free()
            log("garments: %s: faces in %s left out, %d vertices kept" % (name, sorted(drop), len(me.vertices)))
    ref_rig = next((m.object for m in got[ref_name].modifiers if m.type == 'ARMATURE' and m.object), None)
    if ref_rig and ref_rig.name not in scene.objects:
        scene.collection.objects.link(ref_rig)
    bpy.context.view_layer.update()
    warp = warp_for(got[ref_name], ref_rig, body, rig)
    out = []
    shins = None
    for name in names:
        o = got[name]
        mw = o.matrix_world.copy()
        o.parent = None
        for m in list(o.modifiers):
            o.modifiers.remove(m)
        o.data.transform(mw)
        o.matrix_world = Matrix.Identity(4)
        n = len(o.data.vertices)
        co = np.empty(n * 3)
        o.data.vertices.foreach_get("co", co)
        new = warp(co.reshape(-1, 3))
        for side, groups in SL_SHIN.items():
            idx = {o.vertex_groups[gname].index for gname in groups if o.vertex_groups.get(gname)}
            if not idx:
                continue
            w = np.array([sum(e.weight for e in v.groups if e.group in idx) for v in o.data.vertices])
            w = np.clip(w / np.maximum(np.array([sum(e.weight for e in v.groups) for v in o.data.vertices]), 1e-6), 0, 1)
            if w.max() > 0:
                if shins is None:
                    shins = shin_map(got[ref_name], ref_rig, body, rig)
                new = new * (1 - w[:, None]) + shins[side](co.reshape(-1, 3)) * w[:, None]
        o.data.vertices.foreach_set("co", new.ravel())
        o.data.update()
        weights = np.zeros((n, 0))
        mh = {}
        for vg in list(o.vertex_groups):
            share = SL_TO_MH.get(vg.name)
            if share is None:
                continue
            col = np.zeros(n)
            for v in o.data.vertices:
                for g in v.groups:
                    if g.group == vg.index:
                        col[v.index] = g.weight
            for b, k in share.items():
                mh[b] = mh.get(b, 0) + col * k
        for vg in list(o.vertex_groups):
            o.vertex_groups.remove(vg)
        total = sum(mh.values()) if mh else np.zeros(n)
        loose = np.where(total < 1e-4)[0]
        for b, col in mh.items():
            g = o.vertex_groups.new(name=b)
            col = np.divide(col, total, out=np.zeros(n), where=total > 1e-4)
            for i in np.where(col > 1e-4)[0]:
                g.add([int(i)], float(col[i]), 'REPLACE')
        if len(loose):
            g = o.vertex_groups.get("pelvis") or o.vertex_groups.new(name="pelvis")
            g.add([int(i) for i in loose], 1.0, 'REPLACE')
        mod = o.modifiers.new("Armature", 'ARMATURE')
        mod.object = rig
        o.parent = rig
        o.matrix_parent_inverse = rig.matrix_world.inverted()
        o.name = "outfit=" + outfit
        o["asset"] = "sl:" + name
        o["sl"] = True
        out.append(o)
        log("garments: %s %s, %d vertices, weights on %s%s" % (outfit, name, n, sorted(mh), " (%d on the pelvis, none given)" % len(loose) if len(loose) else ""))
    tight = spec.get("tighten")
    if tight:
        tighten([o for o in out if o["asset"][3:] in tight["objects"]], body, rig, tight)
    for o in list(set(bpy.data.objects) - before):
        if o not in out:
            bpy.data.objects.remove(o, do_unlink=True)
    bpy.data.orphans_purge(do_local_ids=True, do_linked_ids=True, do_recursive=True)
    return out


def ray_gap(tree, p, n, reach):
    """How far out along `n` from `p` a garment is (negative: in, through the skin), or None."""
    out = tree.ray_cast(p, n, reach)
    inn = tree.ray_cast(p, -n, reach)
    if inn[0] is not None and (out[0] is None or inn[3] < out[3]):
        return -inn[3]
    if out[0] is not None:
        return out[3]
    return None


def fit_body(body, garments, gap, reach, most_out, most_in):
    """Shape the body to sit just inside close-fitting garments: each vertex with a garment within `reach` along its normal
    (out or in) is moved along it until the nearest is `gap` outside -- no further out than `most_out`, nor in than
    `most_in` -- the movement smoothed over the skin.
    """
    import numpy as np
    from mathutils.bvhtree import BVHTree
    trees = []
    for o in garments:
        dg = bpy.context.evaluated_depsgraph_get()
        trees.append(BVHTree.FromObject(o, dg))
    me = body.data
    w = body.matrix_world
    turn = w.to_3x3()
    n = len(me.vertices)
    move = np.zeros(n)
    covered = np.zeros(n, bool)
    for v in me.vertices:
        p = w @ v.co
        nn = (turn @ v.normal).normalized()
        gaps = [g for g in (ray_gap(t, p, nn, reach) for t in trees) if g is not None]
        if not gaps:
            continue
        covered[v.index] = True
        move[v.index] = min(max(min(gaps) - gap, -most_in), most_out)
    nb = [[] for _ in range(n)]
    for e in me.edges:
        a, b = e.vertices
        nb[a].append(b)
        nb[b].append(a)
    limit = np.where(covered, move, 0.0)
    m = limit.copy()
    for _ in range(12):
        avg = np.array([m[nb[i]].mean() if nb[i] else m[i] for i in range(n)])
        m = 0.5 * m + 0.5 * avg
        m = np.minimum(m, np.where(covered, limit, np.inf))
    normals = [(v.normal.copy()) for v in me.vertices]
    for i, v in enumerate(me.vertices):
        if abs(m[i]) > 1e-5:
            v.co += normals[i] * float(m[i])
    log("garments: the body under them: %d covered, moved in up to %.1f mm, out up to %.1f mm" % (covered.sum(), -m.min() * 1000, m.max() * 1000))


# --- hair ---


def trim_hair(o, head, spec):
    """Cut hair shorter and bring its ends in: what hangs below `keep` (metres above the head bone's root) is squeezed to
    end at `end`, and pulled in towards the head by up to `tuck`. Hair in front (within `front` degrees) is left.
    """
    if "end" not in spec and not spec.get("tuck"):
        return
    keep = head.z + spec.get("keep", 0.07)
    end = head.z + spec.get("end", 0.0)
    zs = [(o.matrix_world @ v.co).z for v in o.data.vertices]
    low = sorted(zs)[max(0, len(zs) // 50)]
    if "end" not in spec or low >= end:
        end = low
    tuck = spec.get("tuck", 0.0)
    inv = o.matrix_world.inverted()
    blocks = o.data.shape_keys.key_blocks if o.data.shape_keys else []
    def moved(p):
        a = math.degrees(math.atan2(p.x - head.x, -(p.y - head.y)))
        if p.z >= keep or abs(a) < spec.get("front", 0):
            return p
        s = min(1.0, (keep - p.z) / max(keep - low, 1e-3))
        z = keep - (keep - p.z) * (keep - end) / max(keep - low, 1e-3)
        k = 1.0 - tuck * s
        return Vector((head.x + (p.x - head.x) * k, head.y + (p.y - head.y) * k, z))
    for v in o.data.vertices:
        v.co = inv @ moved(o.matrix_world @ v.co)
    for kb in blocks:
        for d in kb.data:
            d.co = inv @ moved(o.matrix_world @ d.co)


def keep_fringe(o, centre, spec):
    """Keep only the fringe of a hair: its faces in front (within `fringe` degrees of the front, round the middle of the
    head between the ears), for a fringe worn with another hair.
    """
    if "fringe" not in spec:
        return
    import bmesh
    lim = spec["fringe"]
    bm = bmesh.new()
    bm.from_mesh(o.data)
    gone = []
    for f in bm.faces:
        c = o.matrix_world @ f.calc_center_median()
        a = math.degrees(math.atan2(c.x - centre.x, -(c.y - centre.y)))
        if abs(a) > lim or c.z < centre.z + spec.get("fringe_low", -0.02) or c.z > centre.z + spec.get("fringe_high", 1.0):
            gone.append(f)
    bmesh.ops.delete(bm, geom=gone, context='FACES')
    bm.to_mesh(o.data)
    bm.free()


def _islands(bm):
    """The connected groups of faces of a bmesh."""
    seen, out = set(), []
    for f0 in bm.faces:
        if f0.index in seen:
            continue
        stack, comp = [f0], []
        seen.add(f0.index)
        while stack:
            f1 = stack.pop()
            comp.append(f1)
            for e in f1.edges:
                for f2 in e.link_faces:
                    if f2.index not in seen:
                        seen.add(f2.index)
                        stack.append(f2)
        out.append(comp)
    return out


def style_hair(o, ears, spec, skin=None):
    """Style a hair of separate locks: `curtain` parts the fringe (the lock lying wholly in front, above the ears) in the
    middle and sweeps it to either side, shorter in the middle; `tuck_ears` slips the hair at the sides behind the ears;
    `fringe_cut` takes the hair's own fringe away below a hairline in front. `ears` is (left, right).
    """
    import bmesh
    curtain, tuck, cutf = spec.get("curtain"), spec.get("tuck_ears"), spec.get("fringe_cut")
    if not curtain and not tuck and not cutf:
        return
    centre = (ears[0] + ears[1]) / 2
    mw = o.matrix_world
    inv = mw.inverted()
    az = lambda p: math.degrees(math.atan2(p.x - centre.x, -(p.y - centre.y)))
    bm = bmesh.new()
    bm.from_mesh(o.data)
    bm.faces.ensure_lookup_table()

    def fringes():
        out = []
        for comp in _islands(bm):
            P = [mw @ v.co for f in comp for v in f.verts]
            if len(comp) > 40 and all(abs(az(p)) < 62 for p in P) and min(p.z for p in P) > centre.z - 0.02:
                out.append(comp)
        return out
    if cutf:
        zc, fy, fx = centre.z + cutf.get("z", 0.06), centre.y - cutf.get("front", 0.055), cutf.get("x", 0.065)
        def in_front(c):
            return c.y < fy and abs(c.x - centre.x) < fx
        region = [f for f in bm.faces if in_front(mw @ f.calc_center_median())]
        geom = list({x for f in region for x in (f, *f.edges, *f.verts)})
        no = (inv.to_3x3() @ Vector((0, 0, 1))).normalized()
        bmesh.ops.bisect_plane(bm, geom=geom, dist=1e-6, plane_co=inv @ Vector((centre.x, centre.y, zc)), plane_no=no)
        bm.faces.ensure_lookup_table()
        gone = [f for f in bm.faces if (mw @ f.calc_center_median()).z < zc and in_front(mw @ f.calc_center_median())]
        bmesh.ops.delete(bm, geom=gone, context='FACES')
        bm.faces.ensure_lookup_table()
    fr = fringes() if curtain else []
    if curtain and fr:
        geom = list({x for comp in fr for f in comp for x in (f, *f.edges, *f.verts)})
        no = (inv.to_3x3() @ Vector((1, 0, 0))).normalized()
        res = bmesh.ops.bisect_plane(bm, geom=geom, dist=1e-6, plane_co=inv @ centre, plane_no=no)
        cut = [e for e in res["geom_cut"] if isinstance(e, bmesh.types.BMEdge)]
        bmesh.ops.split_edges(bm, edges=cut)
        bm.faces.ensure_lookup_table()
        fr = fringes()
    in_fringe = {v for comp in fr for f in comp for v in f.verts}
    if curtain and fr:
        P = [mw @ v.co for v in in_fringe]
        zt, zb = max(p.z for p in P), min(p.z for p in P)
        A, cutk, sweep, extend, lift = curtain.get("width", 45), curtain.get("cut", 0.35), curtain.get("sweep", 28), curtain.get("extend", 0.02), curtain.get("out", 0.05)
        for comp in fr:
            side = 1.0 if sum((mw @ v.co).x for f in comp for v in f.verts) / max(1, sum(len(f.verts) for f in comp)) > centre.x else -1.0
            for v in {v for f in comp for v in f.verts}:
                p = mw @ v.co
                a = az(p)
                s = min(max((zt - p.z) / max(zt - zb, 1e-3), 0.0), 1.0)
                w = max(0.0, 1 - abs(a) / A)
                z = zt - (zt - p.z) * (1 - cutk * w)
                z -= extend * (1 - w) * s
                a2 = math.radians(a + side * sweep * (s ** 1.5) * (0.45 + 0.55 * w))
                r = math.hypot(p.x - centre.x, p.y - centre.y) * (1 + lift * s * w)
                v.co = inv @ Vector((centre.x + math.sin(a2) * r, centre.y - math.cos(a2) * r, z))
    def flat(a2, z, r, k):
        lie = tuck.get("lie") if tuck else None
        if skin is None or lie is None or k <= 0:
            return r
        o_ = Vector((centre.x, centre.y, z))
        d_ = Vector((math.sin(a2), -math.cos(a2), 0))
        hit = skin.ray_cast(o_, d_, 0.25)
        if hit[0] is None:
            return r
        want = (hit[0] - o_).length + lie
        return r + (min(r, want) - r) * k if r > want else max(r, (hit[0] - o_).length + 0.003)

    if tuck:
        F, B, W2 = tuck.get("front", 75), tuck.get("behind", 18), tuck.get("reach", 40)
        above, rise, pull = tuck.get("above", 0.035), tuck.get("rise", 0.06), tuck.get("in", 0.06)
        sides = [(math.degrees(math.atan2(e.x - centre.x, -(e.y - centre.y))), e) for e in ears]
        if tuck.get("sides"):
            sides = [(a_, e) for a_, e in sides if ("left" if a_ > 0 else "right") in tuck["sides"]]
        if tuck.get("subdivide"):
            def near_ear(p):
                a = az(p)
                for ae, e in sides:
                    rel = (a - ae) * (1 if ae > 0 else -1)
                    if -F - 10 <= rel <= B + W2 + 10 and e.z + above - tuck.get("sub_below", 0.03) <= p.z <= e.z + above + rise + tuck.get("sub_above", 0.03):
                        return True
                return False
            for _ in range(tuck["subdivide"]):
                edges = [e for e in bm.edges if all(near_ear(mw @ v.co) for v in e.verts)]
                bmesh.ops.subdivide_edges(bm, edges=edges, cuts=1, use_grid_fill=True)
            bm.verts.ensure_lookup_table()
        for v in bm.verts:
            if v in in_fringe:
                continue
            p = mw @ v.co
            a = az(p)
            for ae, e in sides:
                sg = 1 if ae > 0 else -1
                rel = (a - ae) * sg
                if not (-F <= rel <= B + W2):
                    continue
                top = e.z + above
                x = 1.0 if p.z <= top else max(0.0, 1 - (p.z - top) / rise)
                h = x * x * (3 - 2 * x)
                if h <= 0:
                    hb = tuck.get("hug_band", 0.04)
                    if p.z < top + rise + hb and -F <= rel <= B + W2:
                        k = 1 - (p.z - top - rise) / hb
                        r = math.hypot(p.x - centre.x, p.y - centre.y) * (1 - tuck.get("hug", 0.05) * k)
                        a2 = math.radians(a)
                        r = flat(a2, p.z, r, k)
                        v.co = inv @ Vector((centre.x + math.sin(a2) * r, centre.y - math.cos(a2) * r, p.z))
                    break
                target = B + (rel + F) / (F + B + W2) * W2
                a2 = math.radians(ae + sg * (rel + h * (target - rel)))
                near_head = max(0.0, min(1.0, 1 - (top - p.z - tuck.get("held", 0.05)) / 0.04))
                r = math.hypot(p.x - centre.x, p.y - centre.y) * (1 - pull * h * near_head)
                r = flat(a2, p.z, r, near_head)
                v.co = inv @ Vector((centre.x + math.sin(a2) * r, centre.y - math.cos(a2) * r, p.z))
                break
    bm.to_mesh(o.data)
    bm.free()
    o.data.update()


def shape_bob(o, ears, spec):
    """Shape a short hair by `spec`: `fringe_line` lifts the fringe clear of the eyes along a line (points (x, height)
    from the middle between the ears), `fringe_squash` draws it up towards the hairline, `curl` curls the ends under,
    `volume` adds volume at the crown, `length` (from, to, flare, front) stretches the hair down so that its ends come to
    `to` and spreads them a little as layered hair falls.
    """
    fl, curl, vol, sq = spec.get("fringe_line"), spec.get("curl"), spec.get("volume", 0.0), spec.get("fringe_squash")
    ln = spec.get("length")
    if not (fl or curl or vol or sq or ln):
        return
    import numpy as np
    centre = (ears[0] + ears[1]) / 2
    mw = o.matrix_world
    inv = mw.inverted()
    P = [mw @ v.co for v in o.data.vertices]
    zs = sorted(p.z for p in P)
    tip, top = zs[len(zs) // 50], zs[-1]
    blocks = o.data.shape_keys.key_blocks if o.data.shape_keys else []
    stretch = None
    if ln:
        z_from, z_to = centre.z + ln.get("from", -0.02), centre.z + ln.get("to", -0.22)
        if tip < z_from:
            stretch = (z_from, (z_from - z_to) / (z_from - tip))
            tip = z_to

    def line(x):
        pts = sorted(fl["points"])
        xs = [p[0] for p in pts]
        ys = [p[1] for p in pts]
        return centre.z + float(np.interp(x - centre.x, xs, ys))

    def moved(p):
        q = p.copy()
        if stretch and q.z < stretch[0] and not (q.y < centre.y - ln.get("front", 0.07)):
            q.z = stretch[0] - (stretch[0] - q.z) * stretch[1]
            t = (stretch[0] - q.z) / max(stretch[0] - (centre.z + ln.get("to", -0.22)), 1e-3)
            d = Vector((q.x - centre.x, q.y - centre.y, 0))
            q = Vector((centre.x, centre.y, q.z)) + d * (1 + ln.get("flare", 0.0) * min(t, 1.0) ** 1.5)
        if sq and q.y < centre.y - sq.get("front", 0.05):
            hz = centre.z + sq.get("h", 0.07)
            if q.z < hz:
                u = min(1.0, abs(q.x - centre.x) / sq.get("x_full", 0.08))
                u = u * u * (3 - 2 * u)
                k = sq.get("keep", 0.25) + (1 - sq.get("keep", 0.25)) * u
                q.z = hz - (hz - q.z) * k
        if fl and q.y < centre.y - fl.get("front", 0.06):
            lz = line(q.x)
            if q.z < lz:
                q.z = lz - (lz - q.z) * fl.get("keep", 0.12)
                d = Vector((q.x - centre.x, q.y - centre.y, 0))
                q = Vector((centre.x, centre.y, q.z)) + d * fl.get("out", 1.03)
        if curl:
            start = tip + curl.get("start", 0.035)
            if q.z < start:
                t = min(1.0, (start - q.z) / max(start - tip, 1e-3)) ** 2
                d = Vector((q.x - centre.x, q.y - centre.y, 0))
                q = Vector((centre.x, centre.y, q.z + curl.get("up", 0.01) * t)) + d * (1 - curl.get("in", 0.12) * t)
        if vol:
            s = max(0.0, (q.z - (centre.z + 0.02)) / max(top - centre.z - 0.02, 1e-3))
            k = 1 + vol * math.sin(math.pi * min(s, 1.0))
            d = Vector((q.x - centre.x, q.y - centre.y, 0))
            q = Vector((centre.x, centre.y, q.z)) + d * k
        return q
    for v in o.data.vertices:
        v.co = inv @ moved(mw @ v.co)
    for kb in blocks:
        for d in kb.data:
            d.co = inv @ moved(mw @ d.co)


def drape_hair(o, skin, ears, spec):
    """Lay long hair over the body: pushed out of the neck, shoulders and back, `gap` off the skin, below `below` (from the
    middle between the ears); then evened so that it falls in one sheet. Needs `length`.
    """
    ln = spec.get("length")
    if not ln:
        return
    import numpy as np
    from mathutils import Vector
    centre = (ears[0] + ears[1]) / 2
    mw = o.matrix_world
    inv = mw.inverted()
    gap, z0 = ln.get("gap", 0.012), centre.z + ln.get("below", -0.04)
    P = np.array([tuple(mw @ v.co) for v in o.data.vertices])
    move = np.zeros_like(P)
    for _ in range(3):
        for i, p in enumerate(P + move):
            if p[2] > z0:
                continue
            loc, nrm, _, d = skin.find_nearest(Vector(tuple(p)))
            if loc is None:
                continue
            side = (Vector(tuple(p)) - loc).dot(nrm)
            if side < gap:
                move[i] += np.array(nrm[:]) * (gap - side)
        nb = [[] for _ in range(len(P))]
        for e in o.data.edges:
            a, b2 = e.vertices
            nb[a].append(b2)
            nb[b2].append(a)
        for _ in range(4):
            move = 0.5 * move + 0.5 * np.array([np.maximum.reduce([move[i]] + [move[j] for j in n]) * 0 + (move[n].mean(axis=0) if n else move[i]) for i, n in enumerate(nb)])
    for v, m in zip(o.data.vertices, move):
        v.co = inv @ (mw @ v.co + Vector(tuple(m)))
    if o.data.shape_keys:
        for kb in o.data.shape_keys.key_blocks:
            for d, m in zip(kb.data, move):
                d.co = inv @ (mw @ d.co + Vector(tuple(m)))
    log("hair: %s laid over the body, moved out up to %.1f cm" % (o.name, 100 * np.linalg.norm(move, axis=1).max()))


def airy_fringe(hair, ears, spec, skin, colour=(0.05, 0.037, 0.032)):
    """A see-through fringe: thin strands of varied width from over the front of the hair down to the brows, gathered in twos
    and threes at their tips with a gap between them so that the forehead shows, shorter in the middle and longer at the
    sides, each tapering to its tip, lying over the hair where it is and a few millimetres off the forehead below it.
    Returns the strands as an object of their own named as the hair is, or None.
    """
    import random
    import bmesh
    from mathutils.bvhtree import BVHTree
    a = spec.get("airy")
    if not a or skin is None:
        return None
    rnd = random.Random(a.get("seed", 7))
    centre = (ears[0] + ears[1]) / 2
    dg = bpy.context.evaluated_depsgraph_get()
    hm = hair.evaluated_get(dg).to_mesh()
    shell = BVHTree.FromPolygons([hair.matrix_world @ v.co for v in hm.vertices], [tuple(p.vertices) for p in hm.polygons])
    hair.evaluated_get(dg).to_mesh_clear()
    bm = bmesh.new()
    uvl = bm.loops.layers.uv.new("UVMap")
    locks = a.get("locks")
    made = 0
    seg = a.get("segments", 8)
    for layer in a.get("layers", [{}]):
        n, span = layer.get("count", 18), layer.get("span", 42)
        root, tip, tip_side = layer.get("root", 0.095), layer.get("tip", 0.025), layer.get("tip_side", 0.01)
        wmin, wmax, jit = layer.get("width", [0.004, 0.009])[0], layer.get("width", [0.004, 0.009])[1], layer.get("jitter", 0.005)
        off, over, fan, clump = layer.get("off", 0.004), layer.get("over", 0.0025), layer.get("fan", 3), layer.get("clump", 0.5)
        azs = sorted(-span + 2 * span * (i + 0.5) / n + rnd.uniform(-0.35, 0.35) * 2 * span / n for i in range(n))
        groups, i = [], 0
        while i < n:
            k = rnd.choice((2, 2, 3))
            groups.append(azs[i:i + k])
            i += k
        for g in groups:
            mid = sum(g) / len(g)
            for az0 in g:
                az1 = az0 + (mid - az0) * clump + fan * (az0 / span)
                u = min(1.0, abs(az0) / span)
                z_tip = centre.z + tip + (tip_side - tip) * u * u + rnd.uniform(-jit, jit)
                z_root = centre.z + root + rnd.uniform(-0.004, 0.004)
                w0 = rnd.uniform(wmin, wmax)
                lock = rnd.choice(locks) if locks else None
                if lock:
                    w0 = (z_root - z_tip) * (lock[1] - lock[0]) / (lock[3] - lock[2]) * layer.get("lock_scale", 1.6)
                pts, dists = [], []
                for k in range(seg + 1):
                    t = k / seg
                    z = z_root - (z_root - z_tip) * t
                    az = math.radians(az0 + (az1 - az0) * t * t)
                    o_ = Vector((centre.x, centre.y, z))
                    d_ = Vector((math.sin(az), -math.cos(az), 0))
                    hit, nrm, _, ds = skin.ray_cast(o_, d_, 0.3)
                    if hit is None:
                        break
                    want, at = ds + off, ds + 0.001
                    for _ in range(8):
                        sh = shell.ray_cast(o_ + d_ * at, d_, 0.05)
                        if sh[0] is None:
                            break
                        at += sh[3] + 0.0005
                        want = max(want, at + over)
                    pts.append((o_, d_, nrm.normalized(), ds))
                    dists.append(want)
                    if a.get("debug") and abs(az0) < 8:
                        print("AIRY z %.3f skin %.4f want %.4f" % (z, ds, want))
                if len(pts) < 3:
                    continue
                for _ in range(4):
                    dists = [dists[0]] + [0.25 * dists[j - 1] + 0.5 * dists[j] + 0.25 * dists[j + 1] for j in range(1, len(dists) - 1)] + [dists[-1]]
                rows = []
                for j, ((o_, d_, nrm, ds), dist) in enumerate(zip(pts, dists)):
                    t = j / (len(pts) - 1)
                    p = o_ + d_ * max(dist, ds + 0.003)
                    side = nrm.cross(Vector((0, 0, 1)))
                    if side.length < 1e-6:
                        side = Vector((1, 0, 0))
                    side.normalize()
                    hw = w0 / 2 * ((1 - 0.25 * t) if lock else (1 - 0.9 * t ** 1.6))
                    rows.append((bm.verts.new(p - side * hw), bm.verts.new(p + side * hw), t))
                for (a0, b0, t0), (a1, b1, t1) in zip(rows, rows[1:]):
                    f = bm.faces.new((a0, b0, b1, a1))
                    if lock:
                        u0, u1, v0, v1 = lock
                        v1 = v1 - (v1 - v0) * layer.get("lock_from", 0.22)
                        va, vb = v1 - (v1 - v0) * t0, v1 - (v1 - v0) * t1
                        for loop, uv in zip(f.loops, ((u0, va), (u1, va), (u1, vb), (u0, vb))):
                            loop[uvl].uv = uv
                made += 1
    if not made:
        bm.free()
        return None
    me = bpy.data.meshes.new("fringe")
    bm.to_mesh(me)
    bm.free()
    for p in me.polygons:
        p.use_smooth = True
    o = bpy.data.objects.new(hair.name, me)
    hair.users_collection[0].objects.link(o)
    if locks and hair.material_slots and hair.material_slots[0].material:
        me.materials.append(hair.material_slots[0].material)
        return o
    mat = bpy.data.materials.new("hair")
    mat.use_nodes = True
    mat.use_backface_culling = False
    bsdf = next(nd for nd in mat.node_tree.nodes if nd.type == 'BSDF_PRINCIPLED')
    bsdf.inputs["Base Color"].default_value = (*colour, 1.0)
    bsdf.inputs["Roughness"].default_value = 0.7
    mat.diffuse_color = (*a.get("probe_colour", colour), 1.0)
    me.materials.append(mat)
    return o


# --- the skin picture ---
#
# Changes painted on the body's skin picture, before the body is made lighter.


def lighten_scalp(body, ears, spec, out_dir=None):
    """Lighten the skin picture's dark scalp shading at the temples (`sides`, between the azimuths `az`, heights `z`): where
    hair is tucked back, MakeHuman's dark scalp shows as if shaven. Darker pixels there are drawn towards the skin's
    own colour, the more the darker, softly at the edges.
    """
    import numpy as np
    if not spec:
        return
    img = None
    for slot in body.material_slots:
        m = slot.material
        for n in (m.node_tree.nodes if m and m.node_tree else []):
            if n.type == 'TEX_IMAGE' and n.image:
                img = n.image
    if img is None or not img.size[0]:
        log("scalp: no skin picture")
        return
    W, H = img.size
    centre = (ears[0] + ears[1]) / 2
    mw = body.matrix_world
    me = body.data
    uv = me.uv_layers.active.data
    me.calc_loop_triangles()
    lo, hi = spec.get("az", [20, 110])
    z0, z1 = centre.z + spec.get("z", [-0.04, 0.075])[0], centre.z + spec.get("z", [-0.04, 0.075])[1]
    sides = [s for s in spec.get("sides", ["left"])]
    mask = np.zeros((H, W), np.float32)
    tris = 0
    for t in me.loop_triangles:
        c = mw @ sum((me.vertices[i].co for i in t.vertices), Vector()) / 3
        a = math.degrees(math.atan2(c.x - centre.x, -(c.y - centre.y)))
        side = "left" if a > 0 else "right"
        if side not in sides or not (lo <= abs(a) <= hi) or not (z0 <= c.z <= z1):
            continue
        radial = Vector((c.x - centre.x, c.y - centre.y, 0))
        nrm = (mw.to_3x3() @ t.normal).normalized()
        if radial.length < spec.get("min_radius", 0.06) or nrm.dot(radial.normalized()) < 0.2:
            continue
        P = np.array([tuple(uv[l].uv) for l in t.loops]) * [W, H]
        x0, y0 = np.floor(P.min(0)).astype(int)
        x1, y1 = np.ceil(P.max(0)).astype(int)
        x0, y0, x1, y1 = max(x0, 0), max(y0, 0), min(x1, W - 1), min(y1, H - 1)
        if x1 < x0 or y1 < y0:
            continue
        xs, ys = np.meshgrid(np.arange(x0, x1 + 1) + 0.5, np.arange(y0, y1 + 1) + 0.5)
        (ax, ay), (bx, by), (cx, cy) = P
        den = (by - cy) * (ax - cx) + (cx - bx) * (ay - cy)
        if abs(den) < 1e-9:
            continue
        l1 = ((by - cy) * (xs - cx) + (cx - bx) * (ys - cy)) / den
        l2 = ((cy - ay) * (xs - cx) + (ax - cx) * (ys - cy)) / den
        inside = (l1 >= -0.02) & (l2 >= -0.02) & (1 - l1 - l2 >= -0.02)
        mask[y0:y1 + 1, x0:x1 + 1][inside] = 1.0
        tris += 1
    r = max(2, int(spec.get("feather", 0.012) * W))
    for axis in (0, 1):
        c = np.cumsum(np.pad(mask, [(r + 1, r) if k == axis else (0, 0) for k in (0, 1)]), axis=axis)
        mask = (np.take(c, range(2 * r + 1, c.shape[axis]), axis=axis) - np.take(c, range(0, c.shape[axis] - 2 * r - 1), axis=axis)) / (2 * r + 1)
    px = np.array(img.pixels[:], dtype=np.float32).reshape(H, W, 4)
    rgb = px[:, :, :3]
    lum = rgb @ np.array([0.2126, 0.7152, 0.0722], dtype=np.float32)
    sel = mask > 0.5
    if not sel.any():
        log("scalp: nothing found")
        return
    ring = (mask > 0.05) & (mask < 0.6)
    pool = lum[ring | sel]
    cut = np.percentile(pool, spec.get("skin_percentile", 75))
    skin = np.median(rgb[(ring | sel) & (lum >= cut)], axis=0)
    ls = float(skin @ np.array([0.2126, 0.7152, 0.0722]))
    w = mask * np.clip((ls - lum) / (spec.get("range", 0.35) * ls), 0, 1) * spec.get("strength", 0.85)
    before = rgb.copy()
    rgb += (skin[None, None, :] - rgb) * w[:, :, None]
    px[:, :, :3] = rgb
    img.pixels[:] = px.ravel()
    img.update()
    log("scalp: %d skin triangles, %d pixels lightened, skin colour %s" % (tris, int((w > 0.02).sum()), [round(float(x), 3) for x in skin]))
    if out_dir:
        ys, xs = np.nonzero(mask > 0.05)
        y0, y1, x0, x1 = max(ys.min() - 20, 0), min(ys.max() + 20, H), max(xs.min() - 20, 0), min(xs.max() + 20, W)
        both = np.concatenate([before[y0:y1, x0:x1], rgb[y0:y1, x0:x1], np.repeat(mask[y0:y1, x0:x1, None], 3, 2)], axis=1)
        tmp = bpy.data.images.new("scalp_check", both.shape[1], both.shape[0])
        tmp.pixels[:] = np.concatenate([both, np.ones(both.shape[:2] + (1,), np.float32)], 2).ravel()
        tmp.filepath_raw = os.path.join(out_dir, "scalp-check.png")
        tmp.file_format = 'PNG'
        tmp.save()
        bpy.data.images.remove(tmp)


def skin_mask(body, ears, pick, feather=0.006):
    """A soft mask on the skin picture of the triangles that `pick(centre_of_triangle, normal, centre, triangle)` weights;
    returns (image, mask) or (None, None).
    """
    import numpy as np
    img = None
    for slot in body.material_slots:
        m = slot.material
        for n in (m.node_tree.nodes if m and m.node_tree else []):
            if n.type == 'TEX_IMAGE' and n.image:
                img = n.image
    if img is None or not img.size[0]:
        return None, None
    W, H = img.size
    centre = (ears[0] + ears[1]) / 2
    mw = body.matrix_world
    me = body.data
    uv = me.uv_layers.active.data
    me.calc_loop_triangles()
    mask = np.zeros((H, W), np.float32)
    for t in me.loop_triangles:
        c = mw @ sum((me.vertices[i].co for i in t.vertices), Vector()) / 3
        nrm = (mw.to_3x3() @ t.normal).normalized()
        w = pick(c, nrm, centre, t)
        if not w:
            continue
        P = np.array([tuple(uv[l].uv) for l in t.loops]) * [W, H]
        x0, y0 = np.floor(P.min(0)).astype(int)
        x1, y1 = np.ceil(P.max(0)).astype(int)
        x0, y0, x1, y1 = max(x0, 0), max(y0, 0), min(x1, W - 1), min(y1, H - 1)
        if x1 < x0 or y1 < y0:
            continue
        xs, ys = np.meshgrid(np.arange(x0, x1 + 1) + 0.5, np.arange(y0, y1 + 1) + 0.5)
        (ax, ay), (bx, by), (cx, cy) = P
        den = (by - cy) * (ax - cx) + (cx - bx) * (ay - cy)
        if abs(den) < 1e-9:
            continue
        l1 = ((by - cy) * (xs - cx) + (cx - bx) * (ys - cy)) / den
        l2 = ((cy - ay) * (xs - cx) + (ax - cx) * (ys - cy)) / den
        inside = (l1 >= -0.02) & (l2 >= -0.02) & (1 - l1 - l2 >= -0.02)
        sub = mask[y0:y1 + 1, x0:x1 + 1]
        sub[inside] = np.maximum(sub[inside], float(w))
    r = max(1, int(feather * W))
    for axis in (0, 1):
        c = np.cumsum(np.pad(mask, [(r + 1, r) if k == axis else (0, 0) for k in (0, 1)]), axis=axis)
        mask = (np.take(c, range(2 * r + 1, c.shape[axis]), axis=axis) - np.take(c, range(0, c.shape[axis] - 2 * r - 1), axis=axis)) / (2 * r + 1)
    return img, mask


def makeup(body, ears, spec, eyes=None):
    """Light makeup painted on the skin picture, regions taken on the body by where its triangles lie: `lips` (colour,
    strength), `mouth_inside` (the inside of the mouth in shadow), `concealer` (under the eyes brightened to the skin
    there) and `blush` (on the cheeks).
    """
    import numpy as np
    if not spec:
        return
    lum_w = np.array([0.2126, 0.7152, 0.0722], np.float32)
    lips = spec.get("lips")
    if lips:
        z0, z1 = lips.get("z", [-0.078, -0.045])
        g = body.vertex_groups.get("lips")
        gi = g.index if g else -1
        def weight(i):
            return next((e.weight for e in body.data.vertices[i].groups if e.group == gi), 0.0)
        def pick(c, n, C, t):
            if gi >= 0:
                if n.y > -lips.get("facing", 0.35):
                    return 0.0
                return 1.0 if sum(weight(i) for i in t.vertices) / 3 > lips.get("core", 0.5) else 0.0
            return 1.0 if (c.y < C.y - 0.07 and abs(c.x - C.x) < lips.get("x", 0.03) and C.z + z0 < c.z < C.z + z1) else 0.0
        img, mask = skin_mask(body, ears, pick, 0.002)
        if img is not None:
            W, H = img.size
            px = np.array(img.pixels[:], dtype=np.float32).reshape(H, W, 4)
            rgb = px[:, :, :3]
            k = mask * lips.get("strength", 0.6)
            target = np.array(lips.get("colour", [0.86, 0.42, 0.47]), np.float32)
            lum = rgb @ lum_w
            tl = float(target @ lum_w)
            new = target[None, None, :] * (lum / tl)[:, :, None] * lips.get("bright", 1.0)
            rgb += (np.clip(new, 0, 1) - rgb) * k[:, :, None]
            img.pixels[:] = px.ravel()
            img.update()
            log("makeup: lips on %d pixels" % int((k > 0.1).sum()))
    inside = spec.get("mouth_inside")
    g = body.vertex_groups.get("lips")
    if inside and g:
        mw = body.matrix_world
        L = np.array([tuple(mw @ v.co) for v in body.data.vertices if any(e.group == g.index and e.weight > 0.5 for e in v.groups)])
        lx, lfront, lz0, lz1 = L[:, 0].mean(), L[:, 1].min(), L[:, 2].min(), L[:, 2].max()
        wx = (L[:, 0].max() - L[:, 0].min()) / 2
        def pick(c, n, C, t):
            behind = c.y - lfront
            if abs(c.x - lx) > wx or not (lz0 - 0.01 < c.z < lz1 + 0.01):
                return 0.0
            if behind < inside.get("behind", 0.006) and abs(n.z) < 0.55:
                return 0.0
            if n.y < -0.6:
                return 0.0
            return min(1.0, (behind - inside.get("behind", 0.006)) / 0.004)
        img, mask = skin_mask(body, ears, pick, 0.002)
        if img is not None:
            W, H = img.size
            px = np.array(img.pixels[:], dtype=np.float32).reshape(H, W, 4)
            rgb = px[:, :, :3]
            k = mask * inside.get("strength", 0.85)
            rgb += (np.array(inside.get("colour", [0.16, 0.05, 0.05]), np.float32)[None, None, :] - rgb) * k[:, :, None]
            img.pixels[:] = px.ravel()
            img.update()
            log("makeup: inside of the mouth darkened on %d pixels" % int((k > 0.1).sum()))
    conceal = spec.get("concealer")
    if conceal and eyes is not None:
        pts = np.array([tuple(eyes.matrix_world @ v.co) for v in eyes.data.vertices])
        centres = [Vector(pts[pts[:, 0] > ears[0].x * 0 + (ears[0].x + ears[1].x) / 2].mean(0)),
                   Vector(pts[pts[:, 0] <= (ears[0].x + ears[1].x) / 2].mean(0))]
        lo, hi, wx = conceal.get("below", [0.027, 0.009]) + [conceal.get("x", 0.022)]
        def pick(c, n, C, t):
            if n.y > -0.2:
                return 0.0
            for E in centres:
                if abs(c.x - E.x) < wx and E.z - lo < c.z < E.z - hi and c.y < E.y + 0.01:
                    return 1.0
            return 0.0
        img, mask = skin_mask(body, ears, pick, 0.006)
        if img is not None:
            W, H = img.size
            px = np.array(img.pixels[:], dtype=np.float32).reshape(H, W, 4)
            rgb = px[:, :, :3]
            lum = rgb @ lum_w
            ring = (mask > 0.05) & (mask < 0.7)
            pool = rgb[ring] if ring.any() else rgb[mask > 0.5]
            pl = pool @ lum_w
            skin = np.median(pool[pl >= np.percentile(pl, 70)], axis=0)
            red = rgb[:, :, 0] - rgb[:, :, 2]
            sred = float(skin[0] - skin[2])
            off = np.clip((float(skin @ lum_w) - lum) / 0.15, 0, 1) + np.clip((red - sred) / 0.12, 0, 1)
            k = mask * np.clip(off, 0, 1) * conceal.get("strength", 0.7)
            rgb += (skin[None, None, :] - rgb) * k[:, :, None]
            img.pixels[:] = px.ravel()
            img.update()
            log("makeup: under the eyes on %d pixels" % int((k > 0.05).sum()))
    blush = spec.get("blush")
    if blush:
        cz, cx_, rad = blush.get("z", -0.028), blush.get("x", 0.042), blush.get("radius", 0.022)
        def pick(c, n, C, t):
            if c.y > C.y - 0.04 or n.y > 0:
                return 0.0
            d = math.hypot(abs(c.x - C.x) - cx_, c.z - (C.z + cz))
            return max(0.0, 1 - d / rad) ** 1.5
        img, mask = skin_mask(body, ears, pick, 0.008)
        if img is not None:
            W, H = img.size
            px = np.array(img.pixels[:], dtype=np.float32).reshape(H, W, 4)
            rgb = px[:, :, :3]
            target = np.array(blush.get("colour", [0.95, 0.6, 0.62]), np.float32)
            lum = rgb @ lum_w
            new = target[None, None, :] * (lum / float(target @ lum_w))[:, :, None]
            k = mask * blush.get("strength", 0.25)
            rgb += (np.clip(new, 0, 1) - rgb) * k[:, :, None]
            img.pixels[:] = px.ravel()
            img.update()
            log("makeup: blush on %d pixels" % int((k > 0.02).sum()))


# --- hair that swings ---
#
# Chains of bones from the head down through the hair -- at the left, back-left, back, back-right and
# right -- named hair_*, which the room swings as springs as the head moves.


CHAINS = (("l", 90), ("bl", 135), ("b", 180), ("br", -135), ("r", -90))


def azimuth(p, centre):
    """Degrees round from the front (-y) towards the left (+x)."""
    return math.degrees(math.atan2(p.x - centre.x, -(p.y - centre.y)))


def hair_bones(rig, hairs, primary, only=None):
    """Add chains of two bones from the head down through the hair, at its left, back-left, back, back-right and right, named
    hair_*, which the room swings as springs as the head moves. The hair is weighted to them by how far down it is and which
    way round; a fringe in front stays with the head. `only` limits the chains by name. Returns the chains.
    """
    import numpy as np
    head = rig.data.bones["head"]
    centre = rig.matrix_world @ head.head_local
    top_of = rig.matrix_world @ head.tail_local
    pts = np.array([tuple(primary.matrix_world @ v.co) for v in primary.data.vertices])
    az = np.degrees(np.arctan2(pts[:, 0] - centre.x, -(pts[:, 1] - centre.y)))
    chains = {}
    for name, deg in CHAINS:
        if only and name not in only:
            continue
        d = (az - deg + 180) % 360 - 180
        sel = pts[np.abs(d) < 25]
        if len(sel) < 10:
            continue
        tip_z = float(np.percentile(sel[:, 2], 2))
        top_z = float(sel[:, 2].max())
        root_z = tip_z + 0.62 * (top_z - tip_z)
        def at(z):
            band = sel[np.abs(sel[:, 2] - z) < 0.015]
            band = band if len(band) else sel
            r = float(np.median(np.hypot(band[:, 0] - centre.x, band[:, 1] - centre.y)))
            a = math.radians(deg)
            return Vector((centre.x + math.sin(a) * r, centre.y - math.cos(a) * r, z))
        root, tip = at(root_z) * 1.0, at(tip_z + 0.01)
        root.x, root.y = centre.x + (root.x - centre.x) * 0.85, centre.y + (root.y - centre.y) * 0.85
        chains[name] = (deg, root, root.lerp(tip, 0.5), tip)
    select_only(rig)
    bpy.ops.object.mode_set(mode='EDIT')
    inv = rig.matrix_world.inverted()
    eb = rig.data.edit_bones
    for name, (deg, a, b, c) in chains.items():
        one = eb.new("hair_%s_1" % name)
        one.head, one.tail = inv @ a, inv @ b
        one.parent = eb["head"]
        two = eb.new("hair_%s_2" % name)
        two.head, two.tail = inv @ b, inv @ c
        two.parent = one
        one.use_connect = False
        two.use_connect = True
        one.use_deform = two.use_deform = True
    bpy.ops.object.mode_set(mode='OBJECT')
    log("hair: chains", {n: (round(v[1].z, 3), round(v[3].z, 3)) for n, v in chains.items()})
    order = sorted((deg, name) for name, (deg, *_r) in chains.items())
    for o in hairs:
        for vg in list(o.vertex_groups):
            o.vertex_groups.remove(vg)
        groups = {n: o.vertex_groups.new(name=n) for n in ["head"] + ["hair_%s_%d" % (c, k) for c in chains for k in (1, 2)]}
        for v in o.data.vertices:
            p = o.matrix_world @ v.co
            a = azimuth(p, centre)
            share = {}
            near = (sorted(order, key=lambda dn: abs((a - dn[0] + 180) % 360 - 180)) * 2)[:2]
            (d1, n1), (d2, n2) = near
            g1, g2 = abs((a - d1 + 180) % 360 - 180), abs((a - d2 + 180) % 360 - 180)
            k1 = g2 / (g1 + g2) if g1 + g2 > 1e-6 else 1.0
            front = abs(a) < 60
            for name, k in ((n1, k1), (n2, 1 - k1)):
                _, root, mid, tip = chains[name]
                s = (root.z - p.z) / max(root.z - tip.z, 1e-3)
                s = min(max(s, 0.0), 1.0)
                if front:
                    s *= max(0.0, (abs(a) - 40) / 20)
                if len(order) == 1:
                    s *= max(0.0, 1 - g1 / 45)
                if s < 0.5:
                    share["head"] = share.get("head", 0) + k * (1 - 2 * s)
                    share["hair_%s_1" % name] = share.get("hair_%s_1" % name, 0) + k * 2 * s
                else:
                    share["hair_%s_1" % name] = share.get("hair_%s_1" % name, 0) + k * (2 - 2 * s)
                    share["hair_%s_2" % name] = share.get("hair_%s_2" % name, 0) + k * (2 * s - 1)
            for n, w in share.items():
                if w > 1e-3:
                    groups[n].add([v.index], w, 'REPLACE')
    return chains


# --- the face ---
#
# MakeHuman's own expression units (MPFB ships them as targets: an eye closed, the mouth open, its corners
# pulled, the brows up...) are read on the whole body before it is made lighter; each face is a mix of
# them, carried to the lighter body -- and to the lashes and brows, which lie on it -- vertex by vertex from
# the nearest of the whole body's.


def expression_units(body, names):
    """How far each vertex of the whole body moves for each MakeHuman expression unit named, blended by the body's ethnic mix
    as MakeHuman blends them; with where the vertices are.
    """
    import numpy as np
    units = os.path.join(LocationService.get_mpfb_data("targets"), "expression", "units")
    mix = {k: float(cfg.get("macros", {}).get(k, 0.0)) for k in ("african", "asian", "caucasian")}
    total = sum(mix.values()) or 1.0
    n = len(body.data.vertices)
    rest = np.empty(n * 3)
    body.data.vertices.foreach_get("co", rest)
    out = {}
    for unit in names:
        acc = np.zeros(n * 3)
        for eth, w in mix.items():
            if w <= 0:
                continue
            key = TargetService.load_target(body, os.path.join(units, eth, unit + ".target.gz"), weight=0.0, name="unit")
            moved = np.empty(n * 3)
            key.data.foreach_get("co", moved)
            acc += (moved - rest) * (w / total)
            body.shape_key_remove(key)
        out[unit] = acc.reshape(n, 3)
        log("face: unit %s moves %d vertices, at most %.4f" % (unit, int((np.abs(out[unit]).max(axis=1) > 1e-6).sum()), float(np.abs(out[unit]).max())))
    if body.data.shape_keys:
        body.shape_key_clear()
    helper = {vg.index for vg in body.vertex_groups if vg.name.startswith(("helper-", "joint-"))}
    skin = [v.index for v in body.data.vertices if not any(g.group in helper and g.weight > 0.5 for g in v.groups)]
    world = body.matrix_world
    turn = world.to_3x3()
    return {
        "units": out,
        "rest": [world @ Vector(rest[3 * i: 3 * i + 3]) for i in range(n)],
        "normals": [(turn @ v.normal).normalized() for v in body.data.vertices],
        "skin": skin,
        "to_world": turn,
    }


def faces(body, extras, field, spec):
    """Make each face of `spec` ({name: {unit: amount}}) a shape key of the (lighter) body, and of the lashes and brows, which lie
    on it. Each vertex takes its movement from the nearest vertices of the whole body that face the same way, by nearness.
    """
    import numpy as np
    from mathutils import kdtree
    rest, skin, units = field["rest"], field["skin"], field["units"]
    tree = kdtree.KDTree(len(skin))
    for i in skin:
        tree.insert(rest[i], i)
    tree.balance()
    for obj in [body] + [e for e in extras if e is not None]:
        world = obj.matrix_world
        back = world.to_3x3().inverted() @ field["to_world"]
        turn = world.to_3x3()
        near = np.zeros((len(obj.data.vertices), 4), dtype=np.int64)
        weight = np.zeros((len(obj.data.vertices), 4))
        for v in obj.data.vertices:
            at = world @ v.co
            found = tree.find_n(at, 32)
            dist = found[0][2]
            if obj is body:
                facing = (turn @ v.normal).normalized()
                same = [(j, d) for c, j, d in found if d < dist + 0.008 and field["normals"][j].dot(facing) > 0.3]
                same = (same or [(j, d) for c, j, d in found if field["normals"][j].dot(facing) > 0.0] or [(found[0][1], dist)])[:4]
            else:
                same = [(found[0][1], dist)] if dist < 0.02 else []
            for k, (j, d) in enumerate(same):
                near[v.index, k] = j
                weight[v.index, k] = 1.0 / (d + 1e-4)
        total = weight.sum(axis=1, keepdims=True)
        weight = np.divide(weight, total, out=np.zeros_like(weight), where=total > 0)
        if not obj.data.shape_keys:
            obj.shape_key_add(name="Basis")
        made = []
        for name, mix in spec.items():
            d = np.zeros((len(near), 3))
            for unit, amount in mix.items():
                d += (units[unit][near] * weight[:, :, None]).sum(axis=1) * amount
            if np.abs(d).max() < 1e-5:
                continue
            m = np.array(back)
            d = d @ m.T
            key = obj.shape_key_add(name=name, from_mix=False)
            co = np.empty(len(near) * 3)
            key.data.foreach_get("co", co)
            key.data.foreach_set("co", (co.reshape(-1, 3) + d).ravel())
            made.append(name)
        log("face: %s has %s" % (obj.name, made))


# --- animations ---
#
# A pose says, bone by bone, which way each bone turns from where it stands at rest: ("fwd", 30) turns it so
# that its end goes 30 degrees towards the front; "back", "up", "down", "left", "right" (the figure's own),
# "out" and "in" (away from and towards the middle, by side), "twist" (about itself) and "turn" (about the
# vertical). A name ending ".LR" is both sides, mirrored. The hips also take ("lift", metres), ("shift",
# metres to the left) and ("ahead", metres). A "reach.L" / "reach.R" entry puts a hand at a point on the
# body instead (solve_reach). The names are those of a person's skeleton; MakeHuman's game-engine skeleton
# has them as BONE_OF says, a turn of the spine shared by its two lower joints.


BONE_OF = {"hips": ["pelvis"], "spine": ["spine_01", "spine_02"], "chest": ["spine_03"], "neck": ["neck_01"], "head": ["head"]}
for _s, _t in (("L", "l"), ("R", "r")):
    BONE_OF.update({f"shoulder.{_s}": [f"clavicle_{_t}"], f"upper_arm.{_s}": [f"upperarm_{_t}"], f"forearm.{_s}": [f"lowerarm_{_t}"], f"hand.{_s}": [f"hand_{_t}"],
                    f"thigh.{_s}": [f"thigh_{_t}"], f"shin.{_s}": [f"calf_{_t}"], f"foot.{_s}": [f"foot_{_t}"]})

DIRS = {"fwd": Vector((0, -1, 0)), "back": Vector((0, 1, 0)), "up": Vector((0, 0, 1)), "down": Vector((0, 0, -1)), "left": Vector((1, 0, 0)), "right": Vector((-1, 0, 0))}


def turn_of(pb, control, deg, s):
    """The turn of a posed bone for a control word and an angle; `s` is +1 on the left, -1 on the right."""
    d = (pb.bone.tail_local - pb.bone.head_local).normalized()
    if control == "twist":
        axis = d * s
    elif control == "turn":
        axis = Vector((0, 0, 1))
    else:
        target = DIRS.get(control)
        if control == "out":
            target = Vector((s, 0, 0))
        elif control == "in":
            target = Vector((-s, 0, 0))
        axis = d.cross(target)
        if axis.length < 1e-5:
            return Quaternion()
        axis.normalize()
    return Quaternion(axis, math.radians(deg))


def expand(pose):
    """A pose with its ".LR" names made one for each side."""
    out = {}
    for name, turns in pose.items():
        if name.endswith(".LR"):
            base = name[:-3]
            out.setdefault(base + ".L", []).extend(turns)
            out.setdefault(base + ".R", []).extend(turns)
        else:
            out.setdefault(name, []).extend(turns)
    return out


def solve_reach(rig, side, spec):
    """Put an arm so that its wrist is at a point on the body: `to` (a point at rest, in the world) carried with `on` (the bone
    it belongs to, as posed), the elbow bent towards `pole` (likewise). Two bones, the law of cosines; each set by its
    armature-space matrix, so that the turn is the world's and not its parent's.
    """
    t = "l" if side == "L" else "r"
    up, lo = rig.pose.bones["upperarm_" + t], rig.pose.bones["lowerarm_" + t]
    mw, inv = rig.matrix_world, rig.matrix_world.inverted()
    def carried(point, bone):
        pb = rig.pose.bones[bone]
        return inv @ ((mw @ pb.matrix) @ (mw @ pb.bone.matrix_local).inverted() @ Vector(point))
    to = carried(spec["to"], spec.get("on", "pelvis"))
    pole = carried(spec["pole"], spec.get("on", "pelvis"))
    S = up.head.copy()
    L1, L2 = up.bone.length, lo.bone.length
    d_vec = to - S
    d = min(max(d_vec.length, abs(L1 - L2) + 1e-3), L1 + L2 - 1e-3)
    u = d_vec.normalized()
    v = (pole - S) - u * (pole - S).dot(u)
    v = v.normalized() if v.length > 1e-6 else Vector((0, 0, -1))
    a = (L1 * L1 - L2 * L2 + d * d) / (2 * d)
    h = math.sqrt(max(L1 * L1 - a * a, 0.0))
    E = S + u * a + v * h
    W = S + u * d
    for pb, head, tip in ((up, S, E), (lo, E, W)):
        rest = pb.bone.matrix_local
        rd = (rest.to_3x3() @ Vector((0, 1, 0))).normalized()
        R = rd.rotation_difference((tip - head).normalized())
        m = (R.to_matrix() @ rest.to_3x3()).to_4x4()
        m.translation = head
        pb.matrix = m
        bpy.context.view_layer.update()


def put(rig, pose):
    """Set the rig to a pose (see the notes above), then solve its `reach.L` / `reach.R` arms."""
    for pb in rig.pose.bones:
        pb.rotation_mode = 'QUATERNION'
        pb.rotation_quaternion = Quaternion()
        pb.location = Vector()
    pose = expand(pose)
    reach = {n[-1]: dict(v) for n, v in pose.items() if n.startswith("reach.")}
    for name, turns in pose.items():
        if name.startswith("reach.") or (name[-1] in reach and (name.startswith("upper_arm.") or name.startswith("forearm."))):
            continue
        bones = [rig.pose.bones.get(b) for b in BONE_OF.get(name, [name])]
        bones = [b for b in bones if b is not None]
        s = -1 if name.endswith(".R") else 1
        for pb in bones:
            q = Quaternion()
            shift = Vector()
            for control, amount in turns:
                if control == "lift":
                    shift.z += amount
                elif control == "shift":
                    shift.x += amount
                elif control == "ahead":
                    shift.y -= amount
                else:
                    q = turn_of(pb, control, amount / len(bones), s) @ q
            rest = pb.bone.matrix_local.to_quaternion()
            pb.rotation_quaternion = rest.inverted() @ q @ rest
            if shift.length and pb == bones[0]:
                pb.location = rest.inverted() @ shift
    if reach:
        bpy.context.view_layer.update()
        for side, spec in sorted(reach.items()):
            solve_reach(rig, side, spec)


def mix(*poses):
    """Several poses made one: the turns of each bone are added in order."""
    out = {}
    for p in poses:
        for k, v in p.items():
            out.setdefault(k, []).extend(v)
    return out


def clip(rig, name, keys, loop):
    """Key a list of (time, pose) as the action `name`; with `loop` the first pose is repeated at the end."""
    if loop and keys[-1][1] is not keys[0][1]:
        keys = keys + [(keys[-1][0] + (keys[1][0] - keys[0][0] if len(keys) > 1 else 1.0), keys[0][1])]
    action = bpy.data.actions.get(name) or bpy.data.actions.new(name)
    action.use_fake_user = True
    rig.animation_data_create()
    rig.animation_data.action = action
    last = {}
    moving = {b for n in BONE_OF.values() for b in n}
    for t, pose in keys:
        frame = 1 + round(t * FPS)
        put(rig, pose)
        for pb in rig.pose.bones:
            if pb.name not in moving:
                continue
            q = pb.rotation_quaternion.copy()
            if pb.name in last and last[pb.name].dot(q) < 0:
                q.negate()
                pb.rotation_quaternion = q
            last[pb.name] = q
            pb.keyframe_insert("rotation_quaternion", frame=frame)
            if pb.name == "pelvis":
                pb.keyframe_insert("location", frame=frame)
    return action


def clips(rig):
    """Make every animation of the figure and return their names. Hands are put where they go on the body, measured on the body at
    rest (waist, chest, hips, chin, ear), by solve_reach, since arms given as turns crossed or stopped short of the
    body. Each is (loops, [(time, pose)]).
    """
    up_arm = rig.data.bones["upperarm_l"]
    a = (up_arm.tail_local - up_arm.head_local).normalized()
    A = math.degrees(math.acos(max(-1.0, min(1.0, -a.z))))
    log("arms at rest %.0f degrees out from straight down" % A)
    down = A - 9
    STAND = {"upper_arm.LR": [("down", down), ("fwd", 4)], "forearm.LR": [("fwd", 14)], "hand.LR": [("in", 6)]}
    breathe_in = {"chest": [("back", 1.5)], "shoulder.LR": [("up", 1.5)]}
    sway_l = {"hips": [("shift", 0.012)], "spine": [("right", 2.0)], "chest": [("right", 1.0)], "head": [("left", 2.5)], "thigh.L": [("out", 1.5)], "thigh.R": [("in", 1.5)]}
    sway_r = {"hips": [("shift", -0.012)], "spine": [("left", 2.0)], "chest": [("left", 1.0)], "head": [("right", 2.5)], "thigh.L": [("in", 1.5)], "thigh.R": [("out", 1.5)]}
    look_l = {"head": [("turn", 6), ("left", 2)], "neck": [("turn", 3)]}
    look_r = {"head": [("turn", -6), ("right", 2)], "neck": [("turn", -3)]}
    import numpy as np
    body = bpy.data.objects.get("Human")
    T = torso_points(body, MH_ARM, MH_HEAD, MH_LEG)
    Hd = np.array([tuple(body.matrix_world @ v.co) for v in body.data.vertices])
    bz = lambda n: (rig.matrix_world @ rig.data.bones[n].head_local).z
    def section(z):
        r = T[np.abs(T[:, 2] - z) < 0.008]
        return float(np.abs(r[:, 0]).max()), float(r[:, 1].min()), float(r[:, 1].max()), float(np.median(r[:, 1]))
    hip_z, sh_z = bz("thigh_l"), bz("upperarm_l")
    zs = np.arange(hip_z + 0.05, sh_z - 0.12, 0.005)
    waist_z = float(zs[np.argmin([section(z)[0] for z in zs])])
    ub_z = waist_z + 0.45 * (sh_z - waist_z)
    xw, fw, bw, cw = section(waist_z)
    xu, fu, bu, cu = section(ub_z)
    # A broad chest measured with part of the arms in it: no wider than the shoulder joints allow,
    # or hands meant to cross the chest reach out past the other arm.
    xu = min(xu, 0.85 * abs((rig.matrix_world @ rig.data.bones["upperarm_l"].head_local).x))
    xh, fh, bh, ch = section(hip_z - 0.02)
    head_z = bz("head")
    face = Hd[(Hd[:, 2] > head_z - 0.03) & (Hd[:, 2] < head_z + 0.12) & (np.abs(Hd[:, 0]) < 0.03)]
    chin = face[face[:, 2] < head_z + 0.02][np.argmin(face[face[:, 2] < head_z + 0.02][:, 1])]
    # Better, where the body marks its lips: the most forward point of the face just below them,
    # which is the chin on any face (a band at the neck's height found lips or a nose on a tall one).
    lg = body.vertex_groups.get("lips")
    if lg:
        L = np.array([tuple(body.matrix_world @ v.co) for v in body.data.vertices if any(e.group == lg.index and e.weight > 0.5 for e in v.groups)])
        if len(L):
            below = Hd[(np.abs(Hd[:, 0]) < 0.02) & (Hd[:, 2] < L[:, 2].min() - 0.012) & (Hd[:, 2] > L[:, 2].min() - 0.06)]
            if len(below):
                chin = below[np.argmin(below[:, 1])]
    band = Hd[(Hd[:, 2] > head_z) & (Hd[:, 2] < head_z + 0.1)]
    ear_r = band[np.argmin(band[:, 0])]
    log("hands: waist %.3f (half %.3f), under the chest %.3f, hips %.3f; chin %s, right ear %s" % (waist_z, xw, ub_z, hip_z, np.round(chin, 3), np.round(ear_r, 3)))
    def reach(side, to, pole, on="pelvis"):
        return {"reach." + side: [("to", tuple(to)), ("pole", tuple(pole)), ("on", on)]}
    sg = lambda side: 1.0 if side == "L" else -1.0
    hip_hand = lambda side: mix(reach(side, (sg(side) * (xw + 0.04), cw + 0.01, waist_z - 0.01), (sg(side) * (xw + 0.4), cw + 0.15, waist_z + 0.12)),
                                {f"hand.{side}": [("in", 20), ("fwd", 10)]})
    both_hips = mix(hip_hand("L"), hip_hand("R"))
    crossed = mix(reach("L", (-(xu - 0.02), fu - 0.06, ub_z + 0.0), (0.3, fu - 0.1, ub_z - 0.3), "spine_03"),
                  reach("R", (xu - 0.03, fu - 0.10, ub_z + 0.04), (-0.3, fu - 0.12, ub_z - 0.28), "spine_03"))
    chin_hand = reach("R", (chin[0] - 0.01, chin[1] - 0.025, chin[2] - 0.13), (-0.2, chin[1] - 0.05, chin[2] - 0.5), "head")
    waist_hand = reach("L", (-0.07, fw - 0.07, waist_z + 0.12), (0.35, fw - 0.05, waist_z - 0.15), "spine_02")
    ear_hand = reach("R", (ear_r[0] - 0.045, ear_r[1] + 0.01, ear_r[2] - 0.04), (-0.45, ear_r[1] + 0.1, ear_r[2] - 0.25), "head")
    clasped = mix(reach("L", (0.02, fh - 0.07, hip_z - 0.06), (0.35, ch + 0.1, hip_z + 0.05)), reach("R", (-0.02, fh - 0.075, hip_z - 0.05), (-0.35, ch + 0.1, hip_z + 0.05)))
    behind = mix(reach("L", (0.03, bw + 0.07, waist_z - 0.07), (0.4, bw + 0.15, waist_z + 0.05)), reach("R", (-0.03, bw + 0.075, waist_z - 0.06), (-0.4, bw + 0.15, waist_z + 0.05)))
    lean = {"spine": [("fwd", 7)], "chest": [("fwd", 5)], "head": [("back", 6)]}
    weight_l = {"hips": [("shift", 0.02)], "spine": [("right", 4)], "chest": [("right", 2)], "thigh.L": [("out", 2)], "thigh.R": [("in", 3), ("fwd", 4)], "shin.R": [("back", 10)]}

    S = lambda *p: mix(STAND, *p)
    k = {}
    k["idle"] = (True, [(0.0, S()), (1.0, S(breathe_in, sway_l)), (2.0, S(look_l)), (3.0, S(breathe_in, sway_r)), (4.0, S(look_r))])
    k["listening"] = (True, [(0.0, S(hip_hand("L"), {"head": [("left", 8)]}, weight_l)), (1.5, S(hip_hand("L"), {"head": [("left", 10), ("turn", 4)]}, weight_l, breathe_in)), (3.0, S(hip_hand("L"), {"head": [("left", 6)]}, weight_l))])
    k["attentive"] = (True, [(0.0, S(clasped, lean, {"head": [("left", 4)]})), (1.5, S(clasped, lean, breathe_in, {"head": [("right", 3)]}))])
    k["hearing"] = (True, [(0.0, S(ear_hand, lean, {"head": [("right", 12)]})), (1.0, S(ear_hand, lean, {"head": [("right", 14)], "spine": [("fwd", 3)]}))])
    k["thinking"] = (True, [(0.0, S(chin_hand, waist_hand, {"head": [("back", 8), ("turn", 8)]})), (1.5, S(chin_hand, waist_hand, {"head": [("back", 10), ("turn", 12)]}, breathe_in))])
    k["pondering"] = (True, [(0.0, S(crossed, {"head": [("back", 9), ("left", 5)]}, weight_l)), (2.0, S(crossed, {"head": [("back", 11), ("right", 4)]}, weight_l, breathe_in))])
    typing = lambda up: mix(reach("L", (0.11, fw - 0.24, waist_z + 0.08 + up * 0.002), (0.4, cw, waist_z - 0.2)), reach("R", (-0.11, fw - 0.24, waist_z + 0.08 - up * 0.002), (-0.4, cw, waist_z - 0.2)),
                             {"hand.L": [("down", 10 + up)], "hand.R": [("down", 10 - up)]})
    k["working"] = (True, [(0.0, S(typing(0), {"head": [("fwd", 10)]})), (0.25, S(typing(6), {"head": [("fwd", 10)]})), (0.5, S(typing(-4), {"head": [("fwd", 11)]})), (0.75, S(typing(5), {"head": [("fwd", 10)]}))])
    talk = lambda a, b, n: S(reach("R", (-(xu + 0.02) - 0.002 * b, fu - 0.20 - 0.002 * a, ub_z - 0.05 + 0.002 * a), (-0.4, cu + 0.05, ub_z - 0.3), "spine_03"),
                             {"hand.R": [("up", 15)], "head": [("fwd", n)]}, {"upper_arm.L": [("fwd", 6)]})
    k["talking"] = (True, [(0.0, talk(0, 0, 3)), (0.7, mix(talk(10, 15, -2), sway_l)), (1.4, talk(4, -10, 4)), (2.1, mix(talk(14, 8, -1), sway_r))])
    k["happy"] = (False, [(0.0, S()), (0.25, S({"hips": [("lift", 0.03)], "upper_arm.LR": [("down", down - 25)], "forearm.LR": [("fwd", 40)], "head": [("left", 6)]})), (0.6, S({"head": [("left", 4)]})), (1.2, S())])
    wave = lambda w: S({"upper_arm.R": [("twist", -75 + w), ("up", 92 - A), ("fwd", 10)], "forearm.R": [("fwd", 95)], "hand.R": [("up", 10)], "head": [("right", 5)]}, weight_l)
    k["wave"] = (False, [(0.0, S()), (0.35, wave(0)), (0.6, wave(22)), (0.85, wave(-12)), (1.1, wave(22)), (1.35, wave(-12)), (1.7, wave(5)), (2.1, S())])
    k["blow_kiss"] = (False, [(0.0, S()), (0.5, S({"upper_arm.R": [("down", A - 10), ("fwd", 62), ("in", 18)], "forearm.R": [("fwd", 140)], "head": [("fwd", 6)]})),
                              (0.9, S({"upper_arm.R": [("down", A - 10), ("fwd", 62), ("in", 18)], "forearm.R": [("fwd", 140)], "head": [("fwd", 8), ("left", 6)]})),
                              (1.3, S({"upper_arm.R": [("down", A - 30), ("fwd", 80)], "forearm.R": [("fwd", 15)], "hand.R": [("up", 20)], "head": [("left", 8)], "spine": [("fwd", 4)]})), (2.2, S())])
    shrugged = S({"shoulder.LR": [("up", 14)], "upper_arm.LR": [("down", down - 18), ("fwd", 10)], "forearm.LR": [("fwd", 70), ("out", 25)], "hand.LR": [("twist", 40)], "head": [("left", 10)]})
    k["shrug"] = (False, [(0.0, S()), (0.45, shrugged), (0.9, shrugged), (1.4, S())])
    spin = lambda deg: S({"hips": [("turn", deg), ("lift", 0.01)], "upper_arm.LR": [("down", down - 30)], "forearm.LR": [("fwd", 30)]})
    k["spin"] = (False, [(0.0, S()), (0.3, spin(0)), (0.75, spin(90)), (1.2, spin(180)), (1.65, spin(270)), (2.1, spin(360)), (2.5, S())])
    laughing = lambda b: S({"chest": [("back", 6 + b)], "head": [("back", 12 + b)], "shoulder.LR": [("up", 4 + b)]},
                           reach("L", (0.03, fw - 0.06, waist_z + 0.05), (0.4, cw, waist_z - 0.15), "spine_02"))
    k["laugh"] = (False, [(0.0, S()), (0.3, laughing(0)), (0.5, laughing(4)), (0.7, laughing(0)), (0.9, laughing(4)), (1.1, laughing(0)), (1.7, S())])
    k["eye_roll"] = (False, [(0.0, S()), (0.3, S({"head": [("back", 10), ("left", 8)]})), (0.6, S({"head": [("back", 12), ("right", 8)]})), (0.9, S({"head": [("fwd", 4)], "shoulder.LR": [("down", 6)], "chest": [("fwd", 4)]})), (1.5, S())])
    k["hair_flip"] = (False, [(0.0, S()), (0.3, S({"head": [("fwd", 12), ("right", 18)], "upper_arm.R": [("twist", -70), ("up", 125 - A), ("fwd", 20)], "forearm.R": [("fwd", 100)]})),
                              (0.6, S({"head": [("back", 14), ("left", 14), ("turn", 10)], "upper_arm.R": [("twist", -70), ("up", 145 - A), ("back", 10)], "forearm.R": [("fwd", 80)]})), (1.3, S({"head": [("left", 4)]}))])
    stomped = lambda lift: S({"thigh.R": [("fwd", 30 * lift)], "shin.R": [("back", 55 * lift)], "upper_arm.LR": [("down", down + 3), ("back", 6)], "forearm.LR": [("fwd", 5)], "head": [("fwd", 6)]})
    k["stomp"] = (False, [(0.0, S()), (0.3, stomped(1)), (0.45, stomped(0)), (0.75, stomped(0.6)), (0.9, stomped(0)), (1.4, S())])
    k["stretch"] = (False, [(0.0, S()), (0.6, S({"upper_arm.LR": [("up", 165 - A)], "forearm.LR": [("fwd", 10)], "chest": [("back", 8)], "head": [("back", 10)], "hips": [("lift", 0.025)], "foot.LR": [("down", 25)]})),
                            (1.6, S({"upper_arm.LR": [("up", 170 - A)], "chest": [("back", 10), ("left", 4)], "head": [("back", 12)], "hips": [("lift", 0.03)], "foot.LR": [("down", 28)]})), (2.5, S())])
    clapping = lambda apart: S(reach("L", (0.012 + apart * 0.003, fu - 0.26, ub_z - 0.02), (0.4, cu, ub_z - 0.3), "spine_03"),
                               reach("R", (-0.012 - apart * 0.003, fu - 0.26, ub_z - 0.02), (-0.4, cu, ub_z - 0.3), "spine_03"), {"head": [("left", 4)]})
    k["clap"] = (False, [(0.0, S()), (0.3, clapping(20)), (0.45, clapping(0)), (0.6, clapping(20)), (0.75, clapping(0)), (0.9, clapping(20)), (1.05, clapping(0)), (1.6, S())])
    k["facepalm"] = (False, [(0.0, S()), (0.4, S({"upper_arm.R": [("down", A - 10), ("fwd", 58), ("in", 14)], "forearm.R": [("fwd", 135), ("in", 10)], "head": [("fwd", 18)]})),
                             (1.2, S({"upper_arm.R": [("down", A - 12), ("fwd", 60), ("in", 14)], "forearm.R": [("fwd", 138), ("in", 10)], "head": [("fwd", 20), ("left", 6)], "chest": [("fwd", 5)]})), (1.8, S())])
    k["point"] = (False, [(0.0, S()), (0.4, S({"upper_arm.R": [("down", A - 18), ("fwd", 82)], "forearm.R": [("fwd", 5)], "head": [("fwd", 3)], "spine": [("fwd", 3)]})), (1.2, S({"upper_arm.R": [("down", A - 18), ("fwd", 84)], "forearm.R": [("fwd", 6)]})), (1.6, S())])
    beckon = lambda c: S({"upper_arm.R": [("down", A - 25), ("fwd", 55)], "forearm.R": [("fwd", 40 + c)], "hand.R": [("up", 10 + c)], "head": [("left", 8), ("fwd", 4)]}, weight_l)
    k["beckon"] = (False, [(0.0, S()), (0.4, beckon(0)), (0.65, beckon(35)), (0.9, beckon(0)), (1.15, beckon(35)), (1.4, beckon(0)), (2.0, S())])
    crouch = S({"hips": [("lift", -0.08)], "thigh.LR": [("fwd", 35)], "shin.LR": [("back", 60)], "foot.LR": [("up", 20)], "spine": [("fwd", 10)], "upper_arm.LR": [("back", 20)]})
    k["jump"] = (False, [(0.0, S()), (0.25, crouch), (0.45, S({"hips": [("lift", 0.12)], "upper_arm.LR": [("up", 140 - A)], "foot.LR": [("down", 30)]})), (0.65, S({"hips": [("lift", 0.06)], "upper_arm.LR": [("up", 120 - A)]})), (0.85, crouch), (1.2, S())])
    k["curtsy"] = (False, [(0.0, S()), (0.5, S({"hips": [("lift", -0.06)], "thigh.R": [("back", 12), ("in", 8)], "shin.R": [("back", 50)], "thigh.L": [("fwd", 18)], "shin.L": [("back", 30)],
                                                "upper_arm.LR": [("down", A - 30)], "forearm.LR": [("fwd", 10)], "head": [("fwd", 14)], "spine": [("fwd", 6)]})), (1.2, S({"hips": [("lift", -0.06)], "thigh.R": [("back", 12), ("in", 8)], "shin.R": [("back", 50)], "thigh.L": [("fwd", 18)], "shin.L": [("back", 30)], "upper_arm.LR": [("down", A - 30)], "head": [("fwd", 16)]})), (2.0, S())])
    k["hand_on_hip"] = (True, [(0.0, S(hip_hand("L"), weight_l, {"head": [("left", 7)]})), (2.0, S(hip_hand("L"), weight_l, breathe_in, {"head": [("left", 9)]}))])
    k["hands_on_hips"] = (True, [(0.0, S(both_hips, {"head": [("back", 4)], "chest": [("back", 2)]})), (2.0, S(both_hips, breathe_in, {"head": [("back", 5), ("left", 3)]}))])
    sulk = {"head": [("turn", -24), ("back", 6)], "neck": [("turn", -6)], "hips": [("turn", 6)]}
    k["arms_crossed"] = (True, [(0.0, S(crossed, sulk, weight_l)), (2.5, S(crossed, sulk, weight_l, breathe_in))])
    pouting = {"head": [("fwd", 16), ("turn", -20)], "shoulder.LR": [("fwd", 8), ("down", 4)], "chest": [("fwd", 6)]}
    k["pout"] = (True, [(0.0, S(behind, pouting)), (2.0, S(behind, pouting, {"head": [("fwd", 18)]}))])
    k["shy"] = (True, [(0.0, S(clasped, {"head": [("fwd", 16), ("left", 8)], "thigh.R": [("in", 6), ("fwd", 4)], "shin.R": [("back", 14)]})), (2.0, S(clasped, breathe_in, {"head": [("fwd", 14), ("left", 10)], "thigh.R": [("in", 6), ("fwd", 4)], "shin.R": [("back", 14)]}))])
    k["lean_in"] = (True, [(0.0, S(behind, {"spine": [("fwd", 12)], "chest": [("fwd", 8)], "head": [("back", 12), ("left", 9)]})), (2.0, S(behind, {"spine": [("fwd", 13)], "chest": [("fwd", 9)], "head": [("back", 12), ("right", 6)]}))])
    glam = mix({"upper_arm.R": [("twist", -70), ("up", 140 - A), ("back", 14)], "forearm.R": [("fwd", 120), ("in", 30)], "head": [("left", 12), ("back", 4)]}, hip_hand("L"))
    k["glamour"] = (True, [(0.0, S(glam, weight_l)), (2.0, S(glam, weight_l, breathe_in))])
    dance = lambda t: S({"hips": [("shift", 0.03 * t), ("turn", 10 * t), ("lift", -0.015 * abs(t))], "spine": [("left", -6 * t)], "chest": [("left", 4 * t)],
                         "upper_arm.LR": [("twist", -70), ("up", 95 - A)], "upper_arm.L": [("fwd", 20 * t)], "upper_arm.R": [("fwd", -20 * t)], "forearm.LR": [("fwd", 80)], "head": [("left", 8 * t)],
                         "thigh.L": [("fwd", 8 * max(t, 0))], "thigh.R": [("fwd", 8 * max(-t, 0))], "shin.L": [("back", 16 * max(t, 0))], "shin.R": [("back", 16 * max(-t, 0))]})
    k["dance"] = (True, [(0.0, dance(1)), (0.45, dance(0)), (0.9, dance(-1)), (1.35, dance(0))])
    for name, (loop, keys) in k.items():
        clip(rig, name, keys, loop)
    rig.animation_data.action = bpy.data.actions["idle"]
    return list(k)


# --- pictures to look at ---


def use_action(rig, name):
    """Play the action `name` on the rig (Blender 5 also needs the action's slot)."""
    action = bpy.data.actions[name]
    rig.animation_data.action = action
    if hasattr(rig.animation_data, "action_slot") and len(action.slots):
        rig.animation_data.action_slot = action.slots[0]


def preview(rig, folder, shots):
    """Small pictures for looking at the work: each look standing, from the front and the side, and some moments of its animations."""
    os.makedirs(folder, exist_ok=True)
    scene.render.engine = 'BLENDER_WORKBENCH'
    scene.display.shading.light = 'STUDIO'
    scene.display.shading.color_type = 'TEXTURE'
    scene.render.resolution_x, scene.render.resolution_y = 360, 480
    world = bpy.data.worlds.new("grey")
    world.color = (0.35, 0.35, 0.37)
    scene.world = world
    cam = bpy.data.objects.new("camera", bpy.data.cameras.new("camera"))
    scene.collection.objects.link(cam)
    cam.data.type = 'ORTHO'
    cam.data.ortho_scale = 2.1
    scene.camera = cam
    options = [o for o in scene.objects if "=" in o.name]

    def show(outfit, hair):
        for o in options:
            group, option = o.name.split("=", 1)
            option = option.rsplit(".", 1)[0] if option.rsplit(".", 1)[-1].isdigit() else option
            want = outfit if group == "outfit" else hair if group == "hair" else None
            o.hide_render = option != want

    for name, outfit, hair, action, t, side in shots:
        show(outfit, hair)
        use_action(rig, action)
        scene.frame_set(1 + round(t * FPS))
        if side:
            cam.location, cam.rotation_euler = Vector((6, 0, 0.92)), (math.radians(90), 0, math.radians(90))
        else:
            cam.location, cam.rotation_euler = Vector((0, -6, 0.92)), (math.radians(90), 0, 0)
        scene.render.filepath = os.path.join(folder, name + ".png")
        bpy.ops.render.render(write_still=True)
    use_action(rig, "idle")
    scene.frame_set(1)


def face_preview(rig, folder):
    """The face close, dressed: as it is, blinking, in each of its faces, and blinking from the side."""
    cam = scene.camera
    head = rig.matrix_world @ rig.data.bones["head"].head_local
    cam.data.ortho_scale = 0.34
    cam.location, cam.rotation_euler = Vector((0, -3, head.z + 0.09)), (math.radians(90), 0, 0)
    for o in scene.objects:
        if "=" in o.name:
            group, option = o.name.split("=", 1)
            option = option.rsplit(".", 1)[0] if option.rsplit(".", 1)[-1].isdigit() else option
            o.hide_render = option != {"outfit": cfg.get("face_outfit") or next(iter(cfg.get("outfits", {})), None), "hair": cfg.get("face_hair") or next(iter(cfg.get("hair", {})), None)}.get(group)
    keyed = [o for o in scene.objects if o.type == 'MESH' and o.data.shape_keys]
    shots = [("face", None, 0.34), ("eyes", None, 0.12), ("eyes-blink", "blink", 0.12)] + [("face-" + f, f, 0.34) for f in cfg.get("faces", DEFAULT_FACES)]
    for name, shape, scale in shots:
        cam.data.ortho_scale = scale
        cam.location.z = head.z + (0.09 if scale > 0.2 else 0.031)
        shape, amount = (shape.split(":")[0], float(shape.split(":")[1])) if shape and ":" in shape else (shape, 1.0)
        for o in keyed:
            for kb in o.data.shape_keys.key_blocks[1:]:
                kb.value = amount if kb.name == shape else 0.0
        scene.render.filepath = os.path.join(folder, name + ".png")
        bpy.ops.render.render(write_still=True)
    for o in keyed:
        for kb in o.data.shape_keys.key_blocks[1:]:
            kb.value = 0.0
    cam.data.ortho_scale = 0.12
    cam.location, cam.rotation_euler = Vector((3, head.y - 0.06, head.z + 0.031)), (math.radians(90), 0, math.radians(90))
    for o in keyed:
        if "blink" in o.data.shape_keys.key_blocks:
            o.data.shape_keys.key_blocks["blink"].value = 1.0
    scene.render.filepath = os.path.join(folder, "face-blink-side.png")
    bpy.ops.render.render(write_still=True)
    for o in keyed:
        for kb in o.data.shape_keys.key_blocks[1:]:
            kb.value = 0.0


def main():
    """Build the figure from the settings and write it."""
    for o in list(scene.objects):
        bpy.data.objects.remove(o, do_unlink=True)
    body, rig = make_body()
    log("body", len(body.data.vertices), "vertices; skeleton", len(rig.data.bones), "bones")
    face = {}
    for subdir, name, kind in (("eyes", cfg.get("eyes", "low-poly"), "Eyes"), ("eyebrows", cfg.get("eyebrows", "eyebrow001"), "Eyebrows"), ("eyelashes", cfg.get("eyelashes", "eyelashes01"), "Eyelashes")):
        face[kind] = wear(body, subdir, name, kind)
        if kind == "Eyes":
            tint_eyes(face[kind], cfg.get("eye_tint"))
        if kind == "Eyebrows" and cfg.get("brow_tint"):
            tint(face[kind], cfg["brow_tint"])
    if cfg.get("teeth"):
        wear(body, "teeth", cfg["teeth"], "Teeth")
    layers = []
    colours = {}
    face_hair = cfg.get("face_hair") or next(iter(cfg.get("hair", {})), None)
    import numpy as np
    head_root = rig.matrix_world @ rig.data.bones["head"].head_local
    dg = bpy.context.evaluated_depsgraph_get()
    skin = np.array([tuple(body.matrix_world @ v.co) for v in body.evaluated_get(dg).to_mesh().vertices])
    band = skin[(skin[:, 2] > head_root.z) & (skin[:, 2] < head_root.z + 0.1)]
    ears = (Vector(band[np.argmax(band[:, 0])]), Vector(band[np.argmin(band[:, 0])]))
    from mathutils.bvhtree import BVHTree
    skin_me = body.evaluated_get(dg).to_mesh()
    skin_tree = BVHTree.FromPolygons([body.matrix_world @ v.co for v in skin_me.vertices], [tuple(p.vertices) for p in skin_me.polygons])
    primary = None
    for look, asset in cfg.get("hair", {}).items():
        for k, spec in enumerate(asset if isinstance(asset, list) else [asset]):
            spec = spec if isinstance(spec, dict) else {"asset": spec}
            o = wear(body, "hair", spec["asset"], "Hair")
            trim_hair(o, head_root, spec)
            shape_bob(o, ears, spec)
            style_hair(o, ears, spec, skin_tree)
            drape_hair(o, skin_tree, ears, spec)
            keep_fringe(o, (ears[0] + ears[1]) / 2, spec)
            o.name = "hair=" + look
            layers.append(o)
            colours[o] = "hair"
            strands = airy_fringe(o, ears, spec, skin_tree)
            if strands is not None:
                strands.name = "hair=" + look
                strands.parent = rig
                strands.matrix_parent_inverse = rig.matrix_world.inverted()
                strands.modifiers.new("Armature", 'ARMATURE').object = rig
                layers.append(strands)
                log("hair: %s see-through fringe, %d strands" % (look, len(strands.data.polygons) // max(1, spec["airy"].get("segments", 8))))
            if k == 0 and look == face_hair:
                primary = o
    for outfit, garments in cfg.get("outfits", {}).items():
        if not garments:
            empty = bpy.data.objects.new("outfit=" + outfit, None)
            scene.collection.objects.link(empty)
            empty.parent = rig
            continue
        for g in garments:
            asset, colour = (g, None) if isinstance(g, str) else (g["asset"], g.get("tint"))
            o = wear(body, "clothes", asset, "Clothes")
            o.name = "outfit=" + outfit
            o["asset"] = asset
            if isinstance(g, dict):
                if g.get("cut"):
                    o["cut"] = True
                if g.get("ratio"):
                    o["ratio"] = g["ratio"]
                if g.get("skirt"):
                    o["skirt"] = True
                if g.get("crop"):
                    crop_garment(o, rig, g["crop"])
            stand_off(o, cfg.get("stand_off", 0.004))
            if colour:
                tint(o, colour)
            layers.append(o)
            if cfg.get("colour_names", {}).get(asset):
                colours[o] = cfg["colour_names"][asset]
    for m in list(body.modifiers):
        if m.type == 'MASK' and m.name != "Hide helpers":
            body.modifiers.remove(m)
    TargetService.bake_targets(body)
    spec = cfg.get("faces", DEFAULT_FACES)
    field = expression_units(body, sorted({u for mix in spec.values() for u in mix}))
    ExportService.bake_modifiers_remove_helpers(body, bake_masks=False, bake_subdiv=False, remove_helpers=True, also_proxy=True)
    for m in list(body.modifiers):
        if m.type == 'MASK':
            body.modifiers.remove(m)
    lighten_scalp(body, ears, cfg.get("lighten_scalp"), os.path.join(ROOT, cfg["preview"]) if cfg.get("preview") else None)
    makeup(body, ears, cfg.get("makeup"), face.get("Eyes"))
    keep = None
    if cfg.get("keep_face"):
        head_z = (rig.matrix_world @ rig.data.bones["head"].head_local).z
        g = body.vertex_groups.new(name="keep_face")
        for v in body.data.vertices:
            p = body.matrix_world @ v.co
            if p.z > head_z - cfg["keep_face"].get("below", 0.03):
                g.add([v.index], 1.0, 'REPLACE')
        keep = g.name
    decimate(body, cfg.get("body_ratio", 0.5), keep, cfg.get("keep_face", {}).get("factor", 1.0))
    if keep:
        body.vertex_groups.remove(body.vertex_groups[keep])
    for o in layers:
        decimate(o, o.get("ratio") or cfg.get("layer_ratio", {}).get(o.name.split(".")[0], cfg.get("layer_ratio_all", 1.0)))
    log("body now", len(body.data.vertices), "vertices; layers", {o.name: len(o.data.vertices) for o in layers})
    sl = []
    for outfit, made in cfg.get("sl_outfits", {}).items():
        got = sl_garments(outfit, made, body, rig)
        for o in got:
            decimate(o, made.get("ratios", {}).get(o["asset"][3:], made.get("ratio", 1.0)))
        sl += got
    if sl:
        f = cfg.get("fit", {})
        shaping = [o for o in sl if cfg["sl_outfits"].get(o.name.split("=")[1].split(".")[0], {}).get("shapes_body", True)]
        fit_body(body, shaping, f.get("gap", 0.004), f.get("reach", 0.03), f.get("most_out", 0.015), f.get("most_in", 0.04))
        layers += sl
    for o in layers:
        if o.name.startswith("outfit=") and o.get("sl"):
            n = clear_of_skin(o, body, cfg.get("fit", {}).get("garment_gap", 0.003), cfg.get("fit", {}).get("garment_reach", 0.08))
            log("clear of the skin: %s %s, %d vertices moved out" % (o.name, o["asset"], n))
            continue
        if o.name.startswith("outfit="):
            follow_skin(o, body)
            if o.get("skirt"):
                skirt_weights(o, rig)
            gap = cfg.get("stand_off_by", {}).get(o.get("asset", ""), cfg.get("stand_off", 0.004))
            n = clear_of_skin(o, body, gap)
            log("clear of the skin: %s, %d vertices moved out" % (o.name, n))
    log("garments weighted from the skin under them:", sum(1 for o in layers if o.name.startswith("outfit=")))
    faces(body, [face.get("Eyelashes"), face.get("Eyebrows")], field, spec)
    if cfg.get("soften_mouth"):
        soften_mouth(body, cfg["soften_mouth"])
    if cfg.get("mouth_material"):
        mouth_material(body, cfg["mouth_material"])
    meshes = [o for o in scene.objects if o.type == 'MESH']
    for slot in body.material_slots:
        for n in (slot.material.node_tree.nodes if slot.material and slot.material.node_tree else []):
            if n.type == 'TEX_IMAGE' and n.image:
                n.image["skin"] = True
    simple_materials(meshes, cfg.get("texture", {}))
    for slot in body.material_slots:
        for n in (slot.material.node_tree.nodes if slot.material and slot.material.node_tree else []):
            if n.type == 'TEX_IMAGE' and n.image and n.image.is_dirty:
                n.image.pack()
    for o, name in colours.items():
        colourable(o, name)
    ha = cfg.get("hair_alpha")
    if ha and ha.get("solid"):
        for o in layers:
            if o.name.startswith("hair=") and o.data.name.startswith("fringe"):
                for slot in o.material_slots:
                    m = slot.material
                    if not m or m.get("own"):
                        continue
                    m2 = m.copy()
                    m2["own"] = True
                    for n in m2.node_tree.nodes:
                        if n.type == 'TEX_IMAGE' and n.image:
                            size = tuple(n.image.size)
                            n.image = n.image.copy()
                            if tuple(n.image.size) != size:
                                n.image.scale(*size)
                            n.image["fringe"] = True
                            n.image.pack()
                    slot.material = m2
    if ha:
        import numpy as np
        done = set()
        for o in colours:
            for slot in o.material_slots:
                m = slot.material
                for n in (m.node_tree.nodes if m and m.node_tree else []):
                    if n.type == 'TEX_IMAGE' and n.image and n.image.name not in done:
                        img = n.image
                        px = np.array(img.pixels[:], dtype=np.float32).reshape(-1, 4)
                        t = np.clip((px[:, 3] - ha.get("lo", 0.2)) / (ha.get("hi", 0.5) - ha.get("lo", 0.2)), 0, 1)
                        px[:, 3] = 1.0 if ha.get("solid") else t * t * (3 - 2 * t)
                        c = ha.get("flat", 0.55)
                        W_, H_ = img.size
                        g = px[:, 0].reshape(H_, W_)
                        r = ha.get("blur", 1)
                        for axis in (0, 1):
                            cs = np.cumsum(np.pad(g, [(r + 1, r) if k == axis else (0, 0) for k in (0, 1)], mode='edge'), axis=axis)
                            g = (np.take(cs, range(2 * r + 1, cs.shape[axis]), axis=axis) - np.take(cs, range(0, cs.shape[axis] - 2 * r - 1), axis=axis)) / (2 * r + 1)
                        g = c + (1 - c) * g.ravel()
                        px[:, 0] = px[:, 1] = px[:, 2] = g
                        img.pixels[:] = px.ravel()
                        img.update()
                        img.pack()
                        done.add(img.name)
                        log("hair: %s made solid inside" % img.name)
    if cfg.get("hair_colour"):
        for o in list(colours) + [h for h in layers if h.name.startswith("hair=") and h.data.name.startswith("fringe")]:
            for slot in o.material_slots:
                m = slot.material
                mix = m and m.node_tree and next((n for n in m.node_tree.nodes if n.type == 'MIX' and n.blend_type == 'MULTIPLY'), None)
                if mix and m.name.startswith("hair"):
                    mix.inputs[7].default_value = (*cfg["hair_colour"], 1.0)
    for kind, name in (("Eyebrows", "brows"), ("Eyelashes", "lashes"), ("Eyes", "eyes")):
        for slot in face[kind].material_slots:
            if slot.material:
                slot.material.name = name
    for slot in body.material_slots:
        if slot.material and slot.material.name.split(".")[0] != "mouth":
            slot.material.name = "skin"
    hairs = [o for o in layers if o.name.startswith("hair=")]
    if hairs and cfg.get("hair_swing", True):
        hair_bones(rig, hairs, primary or hairs[0], cfg.get("hair_chains"))
    names = clips(rig)
    log("animations:", names)
    # New shape keys start at 1; the figure is exported with every face off.
    for o in scene.objects:
        if o.type == 'MESH' and o.data.shape_keys:
            for kb in o.data.shape_keys.key_blocks[1:]:
                kb.value = 0.0
    if cfg.get("preview"):
        preview(rig, os.path.join(ROOT, cfg["preview"]), cfg.get("preview_shots", []))
        face_preview(rig, os.path.join(ROOT, cfg["preview"]))
    rig.animation_data.action = None
    for action in bpy.data.actions:
        track = rig.animation_data.nla_tracks.new()
        track.name = action.name
        track.strips.new(action.name, 1, action)
    scene.frame_set(1)
    for o in scene.objects:
        o.hide_render = False
    os.makedirs(os.path.dirname(OUT), exist_ok=True)
    if cfg.get("save_blend"):
        bpy.ops.wm.save_as_mainfile(filepath=os.path.join(os.path.dirname(OUT), cfg["save_blend"]))
    bpy.ops.export_scene.gltf(
        filepath=OUT,
        export_format='GLB',
        export_image_format='JPEG',
        export_jpeg_quality=cfg.get("jpeg_quality", 82),
        export_animations=True,
        export_animation_mode='NLA_TRACKS',
        export_force_sampling=True,
        export_frame_step=cfg.get("frame_step", 3),
        export_optimize_animation_size=True,
        export_skins=True,
        export_def_bones=True,
        export_morph=True,
        export_morph_normal=False,
        export_vertex_color='NONE',
        export_yup=True,
        export_apply=False,
    )
    log("written", OUT, os.path.getsize(OUT), "bytes")
    log("images:", {i.name: tuple(i.size) for i in bpy.data.images if i.users})


main()

