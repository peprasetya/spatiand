#!/usr/bin/env python3
# For each patch N: the files of the old commit (stack.txt, less the dependencies that are repositories of their own)
# that the carried commit N does not touch, nor any "fixup! <subject>" commit after it. Each must be accounted for:
# a hand resolution written for N in resolve.log ("MANUAL-R N <file>: ...", or pick.py's "MANUAL <file>: ..." in N's
# section), or the rule that leaves a file no Linux-UI build compiles as upstream's; or the patch's change is in the
# tree already (it applies in reverse: PRESENT). Anything else is UNACCOUNTED.
#   CARRY_WORKTREE  the worktree the stack was carried in (HEAD: the carried stack, fixups after it or squashed)
#   CARRY_STATE     the carry's folder: stack.txt, resolve.log
#   CARRY_BASE      the new version's tag
import subprocess, sys, re, os
W = os.environ["CARRY_WORKTREE"]; S = os.environ["CARRY_STATE"]; BASE = os.environ["CARRY_BASE"]
def sh(*a, inp=None): return subprocess.run(a, capture_output=True, cwd=W, input=inp)
def out(*a): return sh(*a).stdout.decode()
SUBS = ("v8/", "third_party/skia/", "third_party/devtools-frontend/src/", "third_party/boringssl/src/", "third_party/perfetto/")
ANDROID = re.compile(r"(^|/)android/|_android\.(cc|h|mm)$|(^|/)android_[^/]*\.(cc|h)$|\.java$|/java/|^chrome/android/|^android_webview/|_win\.(cc|h)$|(^|/)win/|^ios/")
def patch_logs(path):
    """N -> the files resolve.log accounts for in patch N's part."""
    logs = {}; n = 0
    for line in open(path, encoding="utf-8", errors="replace"):
        m = re.match(r"CONFLICT at (\d+):", line)
        if m: n = int(m.group(1)); continue
        m = re.match(r"MANUAL-R (\d+) (.*?): ", line)
        if m: logs.setdefault(int(m.group(1)), set()).add(m.group(2)); continue
        m = re.match(r"MANUAL (.*?): ", line) or re.match(r"upstream's \(not built\): (.*)$", line)
        if m: logs.setdefault(n, set()).add(m.group(1).strip())
    return logs
old = [l.split(" ", 1) for l in open(S + "/stack.txt").read().strip().split("\n")]
new = []; fix = {}
for l in out("git", "log", "--reverse", "--format=%H %s", BASE + "..HEAD").strip().split("\n"):
    h, s = l.split(" ", 1)
    if s.startswith("fixup! "):
        fix.setdefault(s[7:], set()).update(x for x in out("git", "show", "--name-only", "--format=", h).split("\n") if x)
    else: new.append((h, s))
if len(old) != len(new): sys.exit(f"{len(old)} patches in stack.txt, {len(new)} carried commits")
PL = patch_logs(S + "/resolve.log")
tot = {"files": 0, "carried": 0, "logged": 0, "android_win": 0, "present": 0, "unaccounted": 0}
for i, ((oh, subj), (nh, nsubj)) in enumerate(zip(old, new), 1):
    if subj != nsubj: sys.exit(f"patch {i}: '{subj}' in stack.txt is '{nsubj}' in the worktree")
    of = [l for l in out("git", "show", "--name-only", "--format=", oh).split("\n") if l and not l.startswith(SUBS)]
    nf = set(x for x in out("git", "show", "--name-only", "--format=", nh).split("\n") if x) | fix.get(subj, set())
    for f in of:
        tot["files"] += 1
        if f in nf: tot["carried"] += 1; continue
        if f in PL.get(i, ()): tot["logged"] += 1; print(f"LOGGED {i} {f}"); continue
        if ANDROID.search(f): tot["android_win"] += 1; print(f"NOTBUILT {i} {f}"); continue
        d = sh("git", "diff", "--binary", oh + "^", oh, "--", f).stdout
        if d and sh("git", "apply", "--check", "-R", "-", inp=d).returncode == 0:
            tot["present"] += 1; print(f"PRESENT {i} {f}"); continue
        tot["unaccounted"] += 1; print(f"UNACCOUNTED {i} {subj[:50]} :: {f}")
print(tot)
