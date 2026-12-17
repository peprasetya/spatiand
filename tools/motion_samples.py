#!/usr/bin/env python3
"""Motions of the test's own making, in the formats SpatiLoupe reads beside BVH and JSON: none of
anyone's (tools/motion-view-e2e.py plays them; `fixtures` writes the small ones the Rust tests
read, crates/spatiand-voice/src/arrays/data).

One walk, made here on SMPL's 22 joints -- legs swinging, knees bending, arms swinging against
the legs, the body bobbing and going forward -- written as:

    amass.npz        AMASS: poses (SMPL-H's 156 a frame), trans, mocap_framerate, betas, gender;
                     +Z up, as AMASS is (np.savez_compressed)
    joints.npy       joints' places, [frames, 22, 3], +Y up (HumanML3D's new_joints)
    features.npy     HumanML3D's 263 features a frame, written as its own code makes them, so
                     that its recover_from_ric brings the joints back (checked here)
    aist.pkl         AIST++'s motion pickle: smpl_poses, smpl_trans (centimetres), smpl_scaling,
                     smpl_loss; protocol 2 (protocol 4 and 5 for the fixtures)
    generic.anim     Unity's Generic clip, text: Mixamo's paths, each bone's turn and place, its
                     bones turned at rest as a model's are
    humanoid.anim    Unity's humanoid clip, text: muscles and RootT/RootQ

    tools/motion_samples.py <folder> [all|fixtures]
"""

import io
import math
import os
import pickle
import sys
import zipfile

import numpy as np

SMPL = ["Pelvis", "L_Hip", "R_Hip", "Spine1", "L_Knee", "R_Knee", "Spine2", "L_Ankle", "R_Ankle", "Spine3", "L_Foot", "R_Foot",
        "Neck", "L_Collar", "R_Collar", "Head", "L_Shoulder", "R_Shoulder", "L_Elbow", "R_Elbow", "L_Wrist", "R_Wrist"]
PARENTS = [-1, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 9, 9, 12, 13, 14, 16, 17, 18, 19]
OFFSETS = np.array([
    [-0.0018, 0.97017, 0.02822], [0.0695, -0.0914, -0.0043], [-0.0677, -0.0905, -0.0043], [-0.0025, 0.1089, -0.0267], [0.0343, -0.3755, -0.0045],
    [-0.0383, -0.3825, -0.0088], [0.0055, 0.1352, 0.0011], [-0.0136, -0.398, -0.0437], [0.0158, -0.3984, -0.0423], [0.0015, 0.0529, 0.0254],
    [0.0264, -0.0558, 0.1193], [-0.0254, -0.0482, 0.1233], [-0.0028, 0.2139, -0.0334], [0.0789, 0.1217, -0.0341], [-0.0818, 0.1188, -0.0386],
    [0.005, 0.065, 0.0513], [0.1225, 0.0452, -0.019], [-0.1137, 0.0473, -0.0085], [0.2553, -0.0156, -0.0229], [-0.2602, -0.0143, -0.0313],
    [0.2657, 0.0127, -0.0073], [-0.2691, 0.0068, -0.0063],
])


# --- Rotations as 3x3 matrices; axis-angle; quaternions (x, y, z, w).

def rot(axis, degrees):
    a = math.radians(degrees)
    x, y, z = np.array(axis, float) / np.linalg.norm(axis)
    c, s, t = math.cos(a), math.sin(a), 1 - math.cos(a)
    return np.array([[t * x * x + c, t * x * y - s * z, t * x * z + s * y], [t * x * y + s * z, t * y * y + c, t * y * z - s * x], [t * x * z - s * y, t * y * z + s * x, t * z * z + c]])


def axis_angle(m):
    angle = math.acos(max(-1.0, min(1.0, (np.trace(m) - 1) / 2)))
    if angle < 1e-8:
        return np.zeros(3)
    v = np.array([m[2, 1] - m[1, 2], m[0, 2] - m[2, 0], m[1, 0] - m[0, 1]])
    n = np.linalg.norm(v)
    if n < 1e-8:
        # A half turn: the axis from the matrix's diagonal.
        axis = np.sqrt(np.maximum((np.diag(m) + 1) / 2, 0))
        return axis * angle
    return v / n * angle


def quat(m):
    w = math.sqrt(max(0.0, 1 + m[0, 0] + m[1, 1] + m[2, 2])) / 2
    x = math.sqrt(max(0.0, 1 + m[0, 0] - m[1, 1] - m[2, 2])) / 2
    y = math.sqrt(max(0.0, 1 - m[0, 0] + m[1, 1] - m[2, 2])) / 2
    z = math.sqrt(max(0.0, 1 - m[0, 0] - m[1, 1] + m[2, 2])) / 2
    x = math.copysign(x, m[2, 1] - m[1, 2])
    y = math.copysign(y, m[0, 2] - m[2, 0])
    z = math.copysign(z, m[1, 0] - m[0, 1])
    return np.array([x, y, z, w])


# --- The walk: each frame every joint's turn from its parent's (matrices), and where the pelvis is.

def walk(frames, fps):
    out = []
    for f in range(frames):
        t = f / fps
        ph = 2 * math.pi * t / 1.2  # a stride of 1.2 s
        s, c = math.sin(ph), math.cos(ph)
        r = [np.eye(3) for _ in range(22)]
        # The legs: about +X, negative forward (SMPL: +X its left, +Y up, +Z ahead).
        r[1] = rot((1, 0, 0), -28 * s)
        r[2] = rot((1, 0, 0), 28 * s)
        r[4] = rot((1, 0, 0), 30 + 28 * max(0, -c))
        r[5] = rot((1, 0, 0), 30 + 28 * max(0, c))
        r[7] = rot((1, 0, 0), -8 * s)
        r[8] = rot((1, 0, 0), 8 * s)
        # The arms down at the sides and swinging against the legs; elbows a little bent.
        r[16] = rot((1, 0, 0), 30 * s) @ rot((0, 0, 1), -72)
        r[17] = rot((1, 0, 0), -30 * s) @ rot((0, 0, 1), 72)
        r[18] = rot((0, 1, 0), -25)
        r[19] = rot((0, 1, 0), 25)
        # The body: a sway of the hips, the chest against them, the head looking about.
        r[0] = rot((0, 1, 0), 8 * s)
        r[9] = rot((0, 1, 0), -12 * s)
        r[15] = rot((0, 1, 0), 25 * math.sin(ph / 2))
        pelvis = np.array([0.0, 0.93 + 0.025 * abs(c), 0.7 * t])
        out.append((pelvis, r))
    return out


def fk(pose):
    """Joints' places and turns in the world, the pelvis where the pose puts it."""
    pelvis, r = pose
    world_r = [None] * 22
    world_p = [None] * 22
    for j in range(22):
        p = PARENTS[j]
        if p < 0:
            world_r[j] = r[j]
            world_p[j] = pelvis
        else:
            world_r[j] = world_r[p] @ r[j]
            world_p[j] = world_p[p] + world_r[p] @ OFFSETS[j]
    return np.array(world_p), world_r


def smpl_poses(motion, width=72):
    poses = np.zeros((len(motion), width))
    for f, (_, r) in enumerate(motion):
        for j in range(22):
            poses[f, j * 3:j * 3 + 3] = axis_angle(r[j])
    trans = np.array([p - OFFSETS[0] for p, _ in motion])
    return poses, trans


# --- Writers.

def write_amass(path, frames=72, fps=60):
    motion = walk(frames, fps)
    poses, trans = smpl_poses(motion, 156)
    # +Z up: the root turned +90 degrees about X, and its place with it.
    up = rot((1, 0, 0), 90)
    for f in range(frames):
        poses[f, :3] = axis_angle(up @ rot_of(poses[f, :3]))
    trans = trans @ up.T
    np.savez_compressed(path, poses=poses, trans=trans, mocap_framerate=np.array(float(fps)), betas=np.zeros(16), gender=np.array("neutral"), dmpls=np.zeros((frames, 8)))


def rot_of(v):
    a = np.linalg.norm(v)
    return np.eye(3) if a < 1e-12 else rot(v / a, math.degrees(a))


def joints_of(motion):
    return np.array([fk(pose)[0] for pose in motion], dtype=np.float32)


def write_joints(path, frames=60, fps=20):
    np.save(path, joints_of(walk(frames, fps)))


def features(positions):
    """HumanML3D's features of joints' places (+Y up) as its code lays them out: the root's turn
    about the vertical by its speed (its quaternion (cos a, 0, sin a, 0)), its speed along the
    ground in its own frame, its height, each other joint's place about it in its own frame, then
    what recover_from_ric does not use (turns, speeds, feet on the ground), zeros here."""
    n = len(positions)
    # Its heading: from the hips, as HumanML3D's is; a, half the angle, as its quaternion has it.
    across = positions[:, 1] - positions[:, 2]
    heading = np.arctan2(-across[:, 2], across[:, 0])  # the turn about +Y that takes +X to `across`
    a = heading / 2.0

    def qrot(a_, v):
        # The quaternion (cos a, 0, sin a, 0): a turn of 2a about +Y.
        th = 2 * a_
        c, s = math.cos(th), math.sin(th)
        return np.array([c * v[0] + s * v[2], v[1], -s * v[0] + c * v[2]])

    out = np.zeros((n, 263), dtype=np.float32)
    for f in range(n):
        if f + 1 < n:
            out[f, 0] = a[f + 1] - a[f]
            v = positions[f + 1, 0] - positions[f, 0]
            # recover_from_ric turns it back with frame f+1's inverse.
            w = qrot(a[f + 1], np.array([v[0], 0.0, v[2]]))
            out[f, 1], out[f, 2] = w[0], w[2]
        out[f, 3] = positions[f, 0, 1]
        for j in range(1, 22):
            rel = positions[f, j] - np.array([positions[f, 0, 0], 0.0, positions[f, 0, 2]])
            out[f, 4 + (j - 1) * 3:7 + (j - 1) * 3] = qrot(a[f], rel)
    return out


def recover_from_ric(data):
    """HumanML3D's own (its paramUtil-free numpy form), to check features() against."""
    n = len(data)
    rot_vel = data[:, 0]
    ang = np.zeros(n)
    ang[1:] = rot_vel[:-1]
    ang = np.cumsum(ang)

    def qinv_rot(a_, v):
        th = -2 * a_
        c, s = math.cos(th), math.sin(th)
        return np.array([c * v[0] + s * v[2], v[1], -s * v[0] + c * v[2]])

    r_pos = np.zeros((n, 3))
    for f in range(1, n):
        r_pos[f] = qinv_rot(ang[f], np.array([data[f - 1, 1], 0.0, data[f - 1, 2]]))
    r_pos = np.cumsum(r_pos, axis=0)
    r_pos[:, 1] = data[:, 3]
    out = np.zeros((n, 22, 3))
    for f in range(n):
        out[f, 0] = r_pos[f]
        for j in range(1, 22):
            v = qinv_rot(ang[f], data[f, 4 + (j - 1) * 3:7 + (j - 1) * 3])
            out[f, j] = v + np.array([r_pos[f, 0], 0, r_pos[f, 2]])
    return out


def turning_walk(frames, fps):
    """The walk, going round a wide circle: so that HumanML3D's turn of the root is tried too."""
    motion = walk(frames, fps)
    out = []
    for f, (pelvis, r) in enumerate(motion):
        t = f / fps
        yaw = 40 * t  # degrees
        turn = rot((0, 1, 0), yaw)
        r = list(r)
        r[0] = turn @ r[0]
        out.append((turn @ (pelvis - np.array([0, 0, 0.7 * t])) + np.array([1.5 * (1 - math.cos(math.radians(yaw))), 0, 1.5 * math.sin(math.radians(yaw))]), r))
    return out


def write_features(path, frames=60, fps=20):
    positions = joints_of(turning_walk(frames, fps))
    data = features(positions)
    back = recover_from_ric(data)
    err = np.abs(back - positions).max()
    assert err < 1e-3, f"HumanML3D's features do not come back: {err}"
    np.save(path, data)


def write_aist(path, frames=72, fps=60, protocol=2):
    motion = walk(frames, fps)
    poses, trans = smpl_poses(motion, 72)
    scaling = 95.0
    # AIST++'s places are in its own units: the world's times its scaling.
    data = {"smpl_loss": 1.25, "smpl_poses": poses, "smpl_scaling": np.array([scaling]), "smpl_trans": (trans + OFFSETS[0]) * scaling - OFFSETS[0] * scaling}
    with open(path, "wb") as f:
        pickle.dump(data, f, protocol=protocol)


# --- Unity

MIXAMO = {0: "Hips", 1: "LeftUpLeg", 2: "RightUpLeg", 3: "Spine", 4: "LeftLeg", 5: "RightLeg", 6: "Spine1", 7: "LeftFoot", 8: "RightFoot", 9: "Spine2",
          10: "LeftToeBase", 11: "RightToeBase", 12: "Neck", 13: "LeftShoulder", 14: "RightShoulder", 15: "Head", 16: "LeftArm", 17: "RightArm",
          18: "LeftForeArm", 19: "RightForeArm", 20: "LeftHand", 21: "RightHand"}


def path_of(j):
    names = []
    while j >= 0:
        names.append("mixamorig:" + MIXAMO[j])
        j = PARENTS[j]
    return "/".join(reversed(names))


def to_unity_v(v):
    return (-v[0], v[1], v[2])


def to_unity_q(q):
    return (q[0], -q[1], -q[2], q[3])


def yaml_key(time, value, zero):
    v = ", ".join(f"{k}: {x:.6g}" for k, x in zip("xyzw", value))
    z = ", ".join(f"{k}: 0" for k in "xyzw"[:len(value)])
    return (f"      - serializedVersion: 3\n        time: {time:.6g}\n        value: {{{v}}}\n        inSlope: {{{z}}}\n        outSlope: {{{z}}}\n"
            f"        tangentMode: 0\n        weightedMode: 0\n        inWeight: {{{', '.join(f'{k}: 0.33333334' for k in 'xyzw'[:len(value)])}}}\n"
            f"        outWeight: {{{', '.join(f'{k}: 0.33333334' for k in 'xyzw'[:len(value)])}}}\n")


def curve(keys, path, extra=""):
    body = "".join(yaml_key(t, v, 0) for t, v in keys)
    return f"  - curve:\n      serializedVersion: 2\n      m_Curve:\n{body}      m_PreInfinity: 2\n      m_PostInfinity: 2\n      m_RotationOrder: 4\n{extra}    path: {path}\n"


def float_curve(keys, attribute, path="", class_id=95):
    body = "".join(
        f"      - serializedVersion: 3\n        time: {t:.6g}\n        value: {v:.6g}\n        inSlope: 0\n        outSlope: 0\n        tangentMode: 136\n        weightedMode: 0\n        inWeight: 0.33333334\n        outWeight: 0.33333334\n"
        for t, v in keys)
    return (f"  - curve:\n      serializedVersion: 2\n      m_Curve:\n{body}      m_PreInfinity: 2\n      m_PostInfinity: 2\n      m_RotationOrder: 4\n"
            f"    attribute: {attribute}\n    path: {path}\n    classID: {class_id}\n    script: {{fileID: 0}}\n    flags: 0\n")


def clip(name, rotation="  m_RotationCurves: []\n", position="  m_PositionCurves: []\n", floats="  m_FloatCurves: []\n", length=2.0):
    return ("%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!74 &7400000\nAnimationClip:\n  m_ObjectHideFlags: 0\n  m_CorrespondingSourceObject: {fileID: 0}\n"
            f"  m_PrefabInstance: {{fileID: 0}}\n  m_PrefabAsset: {{fileID: 0}}\n  m_Name: {name}\n  serializedVersion: 7\n  m_Legacy: 0\n  m_Compressed: 0\n  m_UseHighQualityCurve: 1\n"
            + rotation + "  m_CompressedRotationCurves: []\n  m_EulerCurves: []\n" + position + "  m_ScaleCurves: []\n" + floats
            + "  m_PPtrCurves: []\n  m_SampleRate: 30\n  m_WrapMode: 0\n  m_Bounds:\n    m_Center: {x: 0, y: 0, z: 0}\n    m_Extent: {x: 0, y: 0, z: 0}\n"
            f"  m_AnimationClipSettings:\n    serializedVersion: 2\n    m_StartTime: 0\n    m_StopTime: {length:.6g}\n    m_LoopTime: 1\n    m_LoopBlend: 0\n"
            "  m_EditorCurves: []\n  m_EulerEditorCurves: []\n  m_HasGenericRootTransform: 0\n  m_HasMotionFloatCurves: 0\n  m_Events: []\n")


def write_unity_generic(path, frames=61, fps=30):
    motion = walk(frames, fps)
    # Each bone's own frame at rest, as a model's bones have them: turned, not as the world's.
    rng = np.random.default_rng(7)
    rest = [rot(rng.normal(size=3), rng.uniform(20, 150)) for _ in range(22)]
    rots, poss = {j: [] for j in range(22)}, {j: [] for j in range(22)}
    for f, pose in enumerate(motion):
        world_p, world_r = fk(pose)
        frame_r = [world_r[j] @ rest[j] for j in range(22)]
        for j in range(22):
            p = PARENTS[j]
            if p < 0:
                local_r, local_p = frame_r[j], world_p[j]
            else:
                local_r = frame_r[p].T @ frame_r[j]
                local_p = frame_r[p].T @ (world_p[j] - world_p[p])
            rots[j].append((f / fps, to_unity_q(quat(local_r))))
            poss[j].append((f / fps, to_unity_v(local_p)))
    rotation = "  m_RotationCurves:\n" + "".join(curve(rots[j], path_of(j)) for j in range(22))
    position = "  m_PositionCurves:\n" + "".join(curve(poss[j], path_of(j)) for j in range(22))
    open(path, "w").write(clip("walk", rotation, position, length=(frames - 1) / fps))


def muscle(angle, lo, hi):
    """A muscle's number for an angle (degrees from its pose at 0), by its range."""
    return angle / hi if angle >= 0 else -angle / lo


# Unity's muscles as SpatiLoupe reads them (crates/spatiand-voice/src/unity.rs, MUSCLES): the
# joint, the axis (0 X, 1 Y, 2 Z), the sign, Unity's default range, the angle at 0.
MUSCLES = [
    ("Spine Front-Back", 3, 0, -1, -40, 40, 0), ("Spine Left-Right", 3, 2, 1, -40, 40, 0), ("Spine Twist Left-Right", 3, 1, -1, -40, 40, 0),
    ("Chest Front-Back", 6, 0, -1, -40, 40, 0), ("Chest Left-Right", 6, 2, 1, -40, 40, 0), ("Chest Twist Left-Right", 6, 1, -1, -40, 40, 0),
    ("UpperChest Front-Back", 9, 0, -1, -20, 20, 0), ("UpperChest Left-Right", 9, 2, 1, -20, 20, 0), ("UpperChest Twist Left-Right", 9, 1, -1, -20, 20, 0),
    ("Neck Nod Down-Up", 12, 0, -1, -40, 40, 0), ("Neck Tilt Left-Right", 12, 2, 1, -40, 40, 0), ("Neck Turn Left-Right", 12, 1, -1, -40, 40, 0),
    ("Head Nod Down-Up", 15, 0, -1, -40, 40, 0), ("Head Tilt Left-Right", 15, 2, 1, -40, 40, 0), ("Head Turn Left-Right", 15, 1, -1, -40, 40, 0),
]
for side, k in (("Left", 0), ("Right", 1)):
    MUSCLES += [
        (f"{side} Upper Leg Front-Back", 1 + k, 0, 1, -90, 50, -30), (f"{side} Upper Leg In-Out", 1 + k, 2, 1, -60, 60, 0), (f"{side} Upper Leg Twist In-Out", 1 + k, 1, 1, -60, 60, 0),
        (f"{side} Lower Leg Stretch", 4 + k, 0, -1, -80, 80, 80), (f"{side} Lower Leg Twist In-Out", 4 + k, 1, 1, -90, 90, 0),
        (f"{side} Foot Up-Down", 7 + k, 0, 1, -50, 50, 0), (f"{side} Foot Twist In-Out", 7 + k, 1, 1, -30, 30, 0), (f"{side} Toes Up-Down", 10 + k, 0, 1, -50, 50, 0),
        (f"{side} Shoulder Down-Up", 13 + k, 2, 1, -15, 30, 0), (f"{side} Shoulder Front-Back", 13 + k, 1, 1, -15, 15, 0),
        (f"{side} Arm Down-Up", 16 + k, 2, 1, -60, 100, -40), (f"{side} Arm Front-Back", 16 + k, 1, 1, -100, 100, -30), (f"{side} Arm Twist In-Out", 16 + k, 0, -1, -90, 90, 0),
        (f"{side} Forearm Stretch", 18 + k, 1, 1, -80, 80, -80), (f"{side} Forearm Twist In-Out", 18 + k, 0, -1, -90, 90, 0),
        (f"{side} Hand Down-Up", 20 + k, 2, 1, -80, 80, 0), (f"{side} Hand In-Out", 20 + k, 1, 1, -40, 40, 0),
    ]
ARM_JOINTS = {13, 14, 16, 17, 18, 19, 20, 21}


def euler_angles(m, joint):
    """A turn as the reader composes a joint's three angles (degrees about X, Y, Z): an arm's
    Ry Rz Rx, the rest's Rx Rz Ry."""
    if joint in ARM_JOINTS:
        b = math.asin(max(-1, min(1, m[1, 0])))
        a = math.atan2(-m[2, 0], m[0, 0])
        c = math.atan2(-m[1, 2], m[1, 1])
        return [math.degrees(c), math.degrees(a), math.degrees(b)]
    b = math.asin(max(-1, min(1, -m[0, 1])))
    a = math.atan2(m[2, 1], m[1, 1])
    c = math.atan2(m[0, 2], m[0, 0])
    return [math.degrees(a), math.degrees(c), math.degrees(b)]


def write_unity_humanoid(path, frames=61, fps=30):
    """The walk as a humanoid clip's muscles, by the reader's own reading of them -- so that what
    it plays can be held against the walk (Unity's own reading of muscles is per avatar)."""
    keys = {}
    for f, (pelvis, r) in enumerate(walk(frames, fps)):
        t = f / fps
        for name, joint, axis, sign, lo, hi, zero in MUSCLES:
            theta = euler_angles(r[joint], joint)[axis]
            if name.startswith("Right") and axis != 0:
                theta = -theta
            keys.setdefault(name, []).append((t, muscle((theta - zero) / sign, lo, hi)))
        root = to_unity_v(pelvis / 0.97017)
        for k, v in zip("xyz", root):
            keys.setdefault(f"RootT.{k}", []).append((t, v))
        for k, v in zip("xyzw", to_unity_q(quat(r[0]))):
            keys.setdefault(f"RootQ.{k}", []).append((t, v))
    floats = "  m_FloatCurves:\n" + "".join(float_curve(v, k) for k, v in keys.items())
    open(path, "w").write(clip("walk", floats=floats, length=(frames - 1) / fps))


def write_all(folder):
    os.makedirs(folder, exist_ok=True)
    write_amass(os.path.join(folder, "amass.npz"))
    write_joints(os.path.join(folder, "joints.npy"))
    write_features(os.path.join(folder, "features.npy"))
    write_aist(os.path.join(folder, "aist.pkl"))
    write_unity_generic(os.path.join(folder, "generic.anim"))
    write_unity_humanoid(os.path.join(folder, "humanoid.anim"))


class _Evil:
    """A pickle that would run a command: what the reader must refuse."""

    def __reduce__(self):
        return (os.system, ("echo pickled-code-ran > /tmp/spatiand-pickle-ran",))


def write_fixtures(folder):
    """Small files for crates/spatiand-voice's own tests."""
    os.makedirs(folder, exist_ok=True)
    write_amass(os.path.join(folder, "amass.npz"), frames=12)
    write_joints(os.path.join(folder, "joints.npy"), frames=10)
    write_features(os.path.join(folder, "features.npy"), frames=10)
    # AIST++'s own length, protocol 2: its first array runs past the 8 KB a file is told by.
    write_aist(os.path.join(folder, "aist-long-p2.pkl"), frames=72, protocol=2)
    for protocol in (2, 4, 5):
        write_aist(os.path.join(folder, f"aist-p{protocol}.pkl"), frames=12, protocol=protocol)
    # A pickle of the same with numpy's arrays as lists, protocol 0 (text).
    motion = walk(6, 30)
    poses, trans = smpl_poses(motion, 72)
    with open(os.path.join(folder, "lists-p0.pkl"), "wb") as f:
        pickle.dump({"poses": poses.tolist(), "trans": trans.tolist(), "mocap_framerate": 30.0}, f, protocol=0)
    with open(os.path.join(folder, "evil.pkl"), "wb") as f:
        pickle.dump({"smpl_poses": _Evil(), "smpl_trans": [0, 0, 0]}, f, protocol=2)
    with open(os.path.join(folder, "evil-p4.pkl"), "wb") as f:
        pickle.dump([_Evil()], f, protocol=4)
    # The Unity clips, short.
    write_unity_generic(os.path.join(folder, "generic.anim"), frames=7)
    write_unity_humanoid(os.path.join(folder, "humanoid.anim"), frames=7)


if __name__ == "__main__":
    folder = sys.argv[1]
    what = sys.argv[2] if len(sys.argv) > 2 else "all"
    (write_fixtures if what == "fixtures" else write_all)(folder)
    print("written:", sorted(os.listdir(folder)))


# --- FBX in text: a binary FBX (Blender writes only binary) written again as FBX's text form.

def fbx_to_ascii(src, dst):
    """FBX's binary node records as its text: `Name: prop, prop {` ... `}`; arrays as `*N { a: ... }`."""
    import struct
    import zlib
    b = open(src, "rb").read()
    assert b.startswith(b"Kaydara FBX Binary  \x00")
    version = struct.unpack_from("<I", b, 23)[0]
    wide = version >= 7500
    out = [f"; FBX {version // 1000}.{version % 1000 // 100}.0 project file", "; made from a binary FBX by tools/motion_samples.py", ""]

    def prop(at):
        t = chr(b[at])
        at += 1
        if t in "YCIFDL":
            fmt = {"Y": "<h", "C": "<?", "I": "<i", "F": "<f", "D": "<d", "L": "<q"}[t]
            v = struct.unpack_from(fmt, b, at)[0]
            n = struct.calcsize(fmt)
            text = ("T" if v else "F") if t == "C" else (repr(float(v)) if t in "FD" else str(v))
            return text, at + n, None
        if t in "fdlib":
            count, enc, size = struct.unpack_from("<III", b, at)
            at += 12
            raw = b[at:at + size]
            if enc == 1:
                raw = zlib.decompress(raw)
            fmt = {"f": "f", "d": "d", "l": "q", "i": "i", "b": "?"}[t]
            vals = struct.unpack(f"<{count}{fmt}", raw[:count * struct.calcsize(fmt)])
            vals = [("1" if v else "0") if t == "b" else (repr(float(v)) if t in "fd" else str(v)) for v in vals]
            return None, at + size, vals
        if t in "SR":
            n = struct.unpack_from("<I", b, at)[0]
            raw = b[at + 4:at + 4 + n]
            if t == "S":
                if b"\x00\x01" in raw:
                    name, cls = raw.split(b"\x00\x01", 1)
                    raw = cls + b"::" + name
                return '"' + raw.decode("utf-8", "replace").replace('"', "&quot;") + '"', at + 4 + n, None
            return '"' + raw.hex() + '"', at + 4 + n, None
        raise ValueError(f"property {t!r} at {at}")

    def node(at, depth):
        if wide:
            end, nprops, plen = struct.unpack_from("<QQQ", b, at)
            at += 24
        else:
            end, nprops, plen = struct.unpack_from("<III", b, at)
            at += 12
        if end == 0:
            return None, at
        nlen = b[at]
        name = b[at + 1:at + 1 + nlen].decode()
        at += 1 + nlen
        props, array = [], None
        for _ in range(nprops):
            text, at, vals = prop(at)
            if vals is not None:
                array = vals
            else:
                props.append(text)
        pad = "\t" * depth
        head = f"{pad}{name}: " + ", ".join(props)
        kids = at < end
        if array is not None:
            out.append(f"{pad}{name}: *{len(array)} {{")
            out.append(f"{pad}\ta: " + ",".join(array))
            out.append(f"{pad}}}")
        elif kids:
            out.append(head + " {")
        else:
            out.append(head)
        while at < end:
            child, at = node(at, depth + 1)
            if child is None:
                break
        if kids and array is None:
            out.append(f"{pad}}}")
        return name, end

    at = 27
    while at < len(b):
        name, at = node(at, 0)
        if name is None:
            break
    open(dst, "w").write("\n".join(out) + "\n")
