"""An FBX of the test's own making, by Blender: a skinned figure on Mixamo's skeleton
(`mixamorig:Hips` ...), its bones laid as Blender lays them (each turned at rest along itself),
walking -- the walk of tools/motion_samples.py, keyed on every frame -- or a model alone.

    blender -b --python tools/motion_samples_fbx.py -- out.fbx [--still] [--bare] [--frames N]
"""

import math
import os
import sys

import bpy
from mathutils import Matrix, Quaternion, Vector

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import motion_samples as ms  # noqa: E402

args = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
out = next(a for a in args if not a.startswith("--"))
still = "--still" in args
# The skeleton alone, no skinned body: no bind pose, as an animation downloaded "without skin" is.
bare = "--bare" in args
frames = int(args[args.index("--frames") + 1]) if "--frames" in args else 61

bpy.ops.wm.read_factory_settings(use_empty=True)
scene = bpy.context.scene

if still:
    bpy.ops.mesh.primitive_cube_add(size=0.5, location=(0, 0, 0.25))
    bpy.ops.export_scene.fbx(filepath=out, use_selection=False, bake_anim=False, add_leaf_bones=False)
    sys.exit(0)

# SMPL's frame (+X its left, +Y up, +Z ahead) as Blender's (+X its left, +Z up, -Y ahead).
C = Matrix(((1, 0, 0), (0, 0, -1), (0, 1, 0)))


def blender(v):
    return C @ Vector(v)


rest_at = [None] * 22
for j in range(22):
    p = ms.PARENTS[j]
    rest_at[j] = (Vector((0, 0, 0)) if p < 0 else rest_at[p]) + Vector(ms.OFFSETS[j])

arm_data = bpy.data.armatures.new("Armature")
rig = bpy.data.objects.new("Armature", arm_data)
scene.collection.objects.link(rig)
bpy.context.view_layer.objects.active = rig
bpy.ops.object.mode_set(mode="EDIT")
children = {j: [k for k in range(22) if ms.PARENTS[k] == j] for j in range(22)}
bones = {}
for j in range(22):
    b = arm_data.edit_bones.new("mixamorig:" + ms.MIXAMO[j])
    head = blender(rest_at[j])
    kids = children[j]
    if j == 0:
        tail = blender(rest_at[3])
    elif j == 9:
        tail = blender(rest_at[12])
    elif kids:
        tail = blender(rest_at[kids[0]])
    else:
        # A leaf: along its own bone from its parent, a little.
        d = blender(rest_at[j]) - blender(rest_at[ms.PARENTS[j]])
        tail = head + d.normalized() * 0.08
    b.head, b.tail = head, tail
    if ms.PARENTS[j] >= 0:
        b.parent = bones[ms.PARENTS[j]]
    bones[j] = b
bpy.ops.object.mode_set(mode="OBJECT")

# A body: a box on each bone, weighted to it alone.
mesh = bpy.data.meshes.new("Body")
verts, faces, groups = [], [], []
for j in range(22):
    b = arm_data.bones["mixamorig:" + ms.MIXAMO[j]]
    h, t = b.head_local, b.tail_local
    axis = (t - h)
    length = axis.length
    if length < 1e-4:
        continue
    z = axis.normalized()
    x = z.orthogonal().normalized()
    y = z.cross(x)
    r = 0.045 if j not in (0, 3, 6, 9) else 0.09
    base = len(verts)
    for k in range(8):
        sx = r if k & 1 else -r
        sy = r if k & 2 else -r
        sz = length if k & 4 else 0.0
        verts.append(h + x * sx + y * sy + z * sz)
    faces += [(base + a, base + b_, base + c, base + d) for a, b_, c, d in ((0, 1, 3, 2), (4, 6, 7, 5), (0, 4, 5, 1), (2, 3, 7, 6), (0, 2, 6, 4), (1, 5, 7, 3))]
    groups.append(("mixamorig:" + ms.MIXAMO[j], list(range(base, base + 8))))
if not bare:
    mesh.from_pydata([tuple(v) for v in verts], [], faces)
    body = bpy.data.objects.new("Body", mesh)
    scene.collection.objects.link(body)
    for name, ids in groups:
        g = body.vertex_groups.new(name=name)
        g.add(ids, 1.0, "REPLACE")
    body.parent = rig
    mod = body.modifiers.new("Armature", "ARMATURE")
    mod.object = rig

# The walk, keyed on every frame at 30 a second.
fps = 30
scene.render.fps = fps
scene.frame_start, scene.frame_end = 1, frames
motion = ms.walk(frames, fps)
bpy.context.view_layer.objects.active = rig
bpy.ops.object.mode_set(mode="POSE")
for pb in rig.pose.bones:
    pb.rotation_mode = "QUATERNION"
for f, pose in enumerate(motion):
    scene.frame_set(f + 1)
    world_p, world_r = ms.fk(pose)
    for j in range(22):
        pb = rig.pose.bones["mixamorig:" + ms.MIXAMO[j]]
        rest = pb.bone.matrix_local
        turn = C @ Matrix(world_r[j].tolist()) @ C.transposed()
        m = turn.to_4x4() @ Matrix(rest.to_3x3()).to_4x4()
        m.translation = blender(world_p[j])
        pb.matrix = m
        bpy.context.view_layer.update()
    for j in range(22):
        pb = rig.pose.bones["mixamorig:" + ms.MIXAMO[j]]
        pb.keyframe_insert("rotation_quaternion", frame=f + 1)
        if j == 0:
            pb.keyframe_insert("location", frame=f + 1)
bpy.ops.object.mode_set(mode="OBJECT")
bpy.ops.export_scene.fbx(filepath=out, use_selection=False, add_leaf_bones=False, bake_anim=True, bake_anim_use_all_actions=False,
                         bake_anim_use_nla_strips=False, bake_anim_simplify_factor=0.0, armature_nodetype="NULL")
print("written", out)
