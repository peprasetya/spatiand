#!/usr/bin/env python3
"""How often Spatiand's applications wake when nothing on their screens changes, and that what
woke them before still reaches them: the owner, 2026-12-08, "I just do not like something run in
background ... could it just check event based?"

The room's compositor (SPATIAND_BACKEND=snapshot, no display, no glasses) runs one application in a
home of the test's own, and the kernel counts how often each of its threads went to sleep and was
woken (voluntary context switches) over ten seconds of nothing happening:

    quill        SpatiQuill's window and its tab, the cursor hidden (a blinking one is drawn)
    pal          SpatiPal with no window (--background), hemera nowhere
    loupe-folder SpatiLoupe on a folder of three pictures
    loupe-picture SpatiLoupe on one of them, its controls gone by themselves
    shelf        SpatiShelf on that folder: its window and its tab
    reel-start   SpatiReel at its start, asking no network (SPATIREEL_DLNA=off)
    reel-paused  SpatiReel on a film of its own, paused, its controls gone
    reel-song    SpatiReel playing a film of sound alone, its controls (all it shows) on show:
                 woken for the times and the bar as they change, not every 8 ms

and, while the application sleeps, what used to be seen by a timer is changed and must still be
seen: the look (prefs.toml flipped from light to dark: SpatiLoupe's and SpatiShelf's windows
drawn dark, by their dumps) and the AI settings (ai.json rewritten: SpatiPal says it follows them).

    tools/idle-wakes-e2e.py [target/debug] [out-folder]

IWE_CASES=quill,pal runs only those. SpatiReel's film has sound, heard (muted) only with
PIPEWIRE_REMOTE set to a PipeWire's socket: then its writer (film-speaker) is counted too. IWE_BEFORE=<a target folder of older builds> runs each case
with those programs too, for a before and after table (the room is always the target's).

Nothing of anyone else's is touched: a home and a runtime folder of the test's own, no headset, no
input devices, the sound muted; removed after, and every process started is ended by its home.
"""

import importlib.util
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from scratch_dir import done, scratch  # noqa: E402  (a rig's files go on disk, not in /tmp's memory)

sys.dont_write_bytecode = True
here = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("e2e", os.path.join(here, "e2e_png.py"))
e2e = importlib.util.module_from_spec(spec)
spec.loader.exec_module(e2e)

COUNT_FOR = 10


def threads(pid):
    """Each thread of a process: its name and how often it has slept and been woken."""
    seen = {}
    try:
        for task in os.listdir(f"/proc/{pid}/task"):
            try:
                name = open(f"/proc/{pid}/task/{task}/comm").read().strip()
                woken = next(int(l.split()[-1]) for l in open(f"/proc/{pid}/task/{task}/status") if l.startswith("voluntary_ctxt_switches"))
                seen[task] = (name, woken)
            except (OSError, StopIteration):
                pass
    except OSError:
        return None
    return seen


def brightness(path):
    """The mean of a picture's red, green and blue, 0 to 255."""
    width, height, rows = e2e.read_png(path)
    total = count = 0
    for y in range(0, height, 8):
        row = rows[y]
        for x in range(0, width, 8):
            total += sum(row[x][:3])
            count += 3
    return total / max(count, 1)


def main():
    target = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else "target/debug")
    out = os.path.abspath(sys.argv[2] if len(sys.argv) > 2 else "target/idle-wakes-e2e")
    before = os.environ.get("IWE_BEFORE")
    os.makedirs(out, exist_ok=True)
    work = tempfile.mkdtemp(prefix="idle-wakes-e2e-", dir=scratch("idle-wakes-e2e"))
    only = [c for c in os.environ.get("IWE_CASES", "").split(",") if c]
    counted = {}
    seen = {}
    failures = []

    pictures = os.path.join(work, "pictures")
    os.makedirs(pictures)
    for name, colour in (("a.png", (200, 60, 60)), ("b.png", (60, 200, 60)), ("c.png", (60, 60, 200))):
        e2e_write_png(os.path.join(pictures, name), colour, 320, 240)
    film = os.path.join(work, "film.mp4")
    # With sound, so that its output's writer is counted too: it is heard only where pw-cat reaches
    # a PipeWire (PIPEWIRE_REMOTE set to one's socket, the room's sound muted all the same), and
    # where it does not the film keeps time by the wall, as before.
    subprocess.run(["ffmpeg", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc=duration=60:size=640x360:rate=30",
                    "-f", "lavfi", "-i", "sine=frequency=440:duration=60",
                    "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", film], check=True)
    # Sound alone, long enough that its bar moves a thousandth (`face`) less often than a second.
    song = os.path.join(work, "song.m4a")
    subprocess.run(["ffmpeg", "-loglevel", "error", "-f", "lavfi", "-i", "sine=frequency=440:duration=1200", "-c:a", "aac", "-b:a", "48k", song], check=True)

    def run(case, label, folder, program, args, steps, count_at, during_extra=None, environment=None):
        """One room with `program` started on `args`; ten seconds counted from `count_at` seconds
        after the room starts."""
        home = os.path.join(work, f"{case}-{label}", "home")
        config = os.path.join(home, ".config")
        shared = os.path.join(config, "spatiand", "apps")
        os.makedirs(shared, exist_ok=True)
        open(os.path.join(config, "spatiand", "prefs.toml"), "w").write('look = "light"\n')
        json.dump({"hemera": "http://127.0.0.1:9", "models": {"everyday": "nobody-1", "larger": "nobody-1"}}, open(os.path.join(shared, "ai.json"), "w"))
        json.dump({"on": False, "name": "Spati", "spoken": False, "listening": False, "shown": False}, open(os.path.join(shared, "assistant.json"), "w"))
        runtime = tempfile.mkdtemp(prefix="iwe-", dir="/tmp")
        os.chmod(runtime, 0o700)
        binary = os.path.join(folder, program)
        launcher = os.path.join(work, f"{case}-{label}.sh")
        open(launcher, "w").write("#!/bin/sh\nexec " + " ".join(f'"{a}"' for a in [binary] + args) + "\n")
        os.chmod(launcher, 0o755)
        env = dict(os.environ)
        # (Nor the session bus of whoever runs it: the room's programs are the test's alone.)
        for drop in ("DISPLAY", "WAYLAND_DISPLAY", "PROMPT_COMMAND", "ENV", "BASH_ENV", "SPATIQUILL_FOLDER", "SPATIAND_ASSIST_KEY", "SPATIAND_LOOK", "DBUS_SESSION_BUS_ADDRESS"):
            env.pop(drop, None)
        env.update({
            "XDG_RUNTIME_DIR": runtime,
            "HOME": home,
            "XDG_CONFIG_HOME": config,
            "XDG_CACHE_HOME": os.path.join(home, ".cache"),
            "XDG_DATA_HOME": os.path.join(home, ".local", "share"),
            "SHELL": "/bin/bash",
            "LANG": "C.UTF-8",
            "PS1": "$ ",
            "EGL_PLATFORM": "surfaceless",
            "SPATIAND_BACKEND": "snapshot",
            "SPATIAND_SNAPSHOT": os.path.join(out, f"{case}-{label}.png"),
            "SPATIAND_SNAPSHOT_MODE": "flat",
            "SPATIAND_CLIENT": launcher,
            "SPATIAND_CLIENT_WAIT": "30",
            "SPATIAND_HMD": "null",
            "SPATIAND_INPUT": "off",
            "SPATIAND_MEDIA_MUTE": "1",
            "SPATIREEL_DLNA": "off",
            "SPATIAND_STEPS": ";".join(steps),
            "RUST_LOG": "info",
        })
        env.update(environment or {})
        log = os.path.join(out, f"{case}-{label}-spatiand.log")
        started = time.time()
        context = {"home": home, "config": config, "shared": shared, "started": started}

        def mine():
            found = []
            for pid in filter(str.isdigit, os.listdir("/proc")):
                try:
                    if f"HOME={home}".encode() in open(f"/proc/{pid}/environ", "rb").read().split(b"\0") and os.path.realpath(f"/proc/{pid}/exe") == os.path.realpath(binary):
                        words = open(f"/proc/{pid}/cmdline", "rb").read().split(b"\0")
                        found.append((int(pid), "tab" if b"--tab" in words else "window"))
                except OSError:
                    pass
            return found

        def count():
            time.sleep(max(0.0, started + count_at - time.time()))
            procs = mine()
            first = {pid: threads(pid) for pid, _ in procs}
            time.sleep(COUNT_FOR)
            for pid, kind in procs:
                after = threads(pid)
                if after is None or first[pid] is None:
                    continue
                by = {}
                for task, (name, woken) in after.items():
                    was = first[pid].get(task, (name, 0))[1]
                    if woken - was:
                        by[name] = by.get(name, 0) + woken - was
                counted[(case, label, kind)] = (sum(by.values()), by)
            if during_extra:
                during_extra(context)

        with open(log, "w") as f:
            room = subprocess.Popen([os.path.join(target, "spatiand")], env=env, stdout=f, stderr=subprocess.STDOUT)
            threading.Thread(target=count, daemon=True).start()
            try:
                room.wait(timeout=300)
            except subprocess.TimeoutExpired:
                room.kill()
                room.wait()
        time.sleep(1.5)
        # What the room started and is still there is ended, by its home: nothing of anyone else's.
        for pid in filter(str.isdigit, os.listdir("/proc")):
            try:
                if f"HOME={home}".encode() in open(f"/proc/{pid}/environ", "rb").read().split(b"\0"):
                    os.kill(int(pid), signal.SIGKILL)
            except OSError:
                pass
        apps = os.path.join(home, ".local", "share", "spatiand-apps.log")
        seen[(case, label)] = (open(log, errors="replace").read(), open(apps, errors="replace").read() if os.path.exists(apps) else "")
        if os.path.exists(apps):
            shutil.copy(apps, os.path.join(out, f"{case}-{label}-apps.log"))
        shutil.rmtree(runtime, ignore_errors=True)

    def flip_look(context):
        """The look chosen dark in Spatiand's settings, written beside and moved over as the
        room's settings write it."""
        prefs = os.path.join(context["config"], "spatiand", "prefs.toml")
        open(prefs + ".tmp", "w").write('look = "dark"\n')
        os.rename(prefs + ".tmp", prefs)

    def change_ai(context):
        """The AI settings changed on the room's card (or synchronised from another machine)."""
        json.dump({"hemera": "http://127.0.0.1:9", "models": {"everyday": "somebody-2", "larger": "nobody-1"}}, open(os.path.join(context["shared"], "ai.json"), "w"))

    def dumps(case, label):
        return os.path.join(out, f"{case}-{label}-before.png"), os.path.join(out, f"{case}-{label}-after.png")

    def cases(label, folder):
        def case(name):
            return not only or name in only

        start = ["wait:4"]
        # SpatiQuill: its cursor hidden (a blinking cursor is drawn twice a second), then counted.
        if case("quill"):
            hide = os.path.join(work, "hide.sh")
            open(hide, "w").write("printf '\\033[?25l'\nsleep 600\n")
            run("quill", label, folder, "spatiquill", [], start + ["window:SpatiQuill", "click:0.5,0.5", "wait:1", f"type:sh {hide}", "key:28", "wait:24"], 12)
        # SpatiPal with no window; the AI settings changed once counted: it must follow.
        if case("pal"):
            run("pal", label, folder, "spatipal", ["--background"], start + ["wait:30"], 10, during_extra=change_ai)
        # SpatiLoupe on a folder: dumped, counted, the look flipped once counted, dumped again.
        if case("loupe-folder"):
            a, b = dumps("loupe-folder", label)
            run("loupe-folder", label, folder, "spatiloupe", [pictures], start + ["window:SpatiLoupe", "wait:8", f"dump:{a}", "wait:15", f"dump:{b}", "wait:1"], 13,
                during_extra=flip_look)
        # SpatiLoupe on a picture, once its controls have gone by themselves.
        if case("loupe-picture"):
            run("loupe-picture", label, folder, "spatiloupe", [os.path.join(pictures, "b.png")], start + ["window:SpatiLoupe", "wait:28"], 14)
        # SpatiShelf on the folder, its window and its tab: dumped, counted, the look flipped, dumped.
        if case("shelf"):
            a, b = dumps("shelf", label)
            run("shelf", label, folder, "spatishelf", [pictures], start + ["window:SpatiShelf", "wait:8", f"dump:{a}", "wait:15", f"dump:{b}", "wait:1"], 13,
                during_extra=flip_look)
        # SpatiReel at its start.
        if case("reel-start"):
            run("reel-start", label, folder, "spatireel", [], start + ["window:SpatiReel", "wait:20"], 8)
        # SpatiReel on a film, paused with Space, its controls gone by themselves.
        if case("reel-paused"):
            run("reel-paused", label, folder, "spatireel", [film], start + ["window:SpatiReel", "wait:3", "key:57", "wait:28"], 18)
        # SpatiReel playing a film of sound alone: its controls are all it shows, and their times
        # change each second, their bar each 1.2 s. It looked every 8 ms whether a picture had come.
        if case("reel-song"):
            run("reel-song", label, folder, "spatireel", [song], start + ["window:SpatiReel", "wait:24"], 10)

    if before:
        cases("before", os.path.abspath(before))
    cases("after", target)

    def check(what, ok):
        print(("ok    " if ok else "FAIL  ") + what)
        if not ok:
            failures.append(what)

    print()
    for (case, label, kind), (n, by) in sorted(counted.items()):
        print(f"      {case:14} {label:6} {kind:6}: woken {n:4} times in {COUNT_FOR} s  {by}")
    print()
    for (case, label), (log, apps) in sorted(seen.items()):
        if case in ("loupe-folder", "shelf"):
            a, b = dumps(case, label)
            if os.path.exists(a) and os.path.exists(b):
                light, dark = brightness(a), brightness(b)
                check(f"{case} ({label}): follows the look flipped while it slept ({light:.0f} -> {dark:.0f})", dark < light - 40)
            else:
                check(f"{case} ({label}): its window dumped before and after the look's flip", False)
        if case == "pal":
            check(f"pal ({label}): follows the AI settings changed while it slept", "the AI settings changed" in apps and "somebody-2" in apps)
    for (case, label, kind), (n, by) in sorted(counted.items()):
        if label == "after" and case not in ("reel-paused", "reel-song"):
            check(f"{case} {kind}: asleep with nothing changing ({n} wakes in {COUNT_FOR} s)", n == 0)
        # Its loop (the main thread): the times each second and the bar each 1.2 s, each picture
        # drawn some four or five wakes with the room's word for it (12-24: 86 in 10 s); not the
        # 125 a second of a look every 8 ms (1240).
        if label == "after" and case == "reel-song":
            loop = by.get("spatireel", 0)
            check(f"{case}: its loop woken as its controls change ({loop} wakes in {COUNT_FOR} s)", 0 < loop <= 12 * COUNT_FOR)
    done(work)
    print(f"\n{len(failures)} failed" if failures else "\nall passed")
    sys.exit(1 if failures else 0)


def e2e_write_png(path, colour, width, height):
    """A picture of one colour."""
    import struct
    import zlib
    raw = b"".join(b"\0" + bytes(colour) * width for _ in range(height))
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)
    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))


if __name__ == "__main__":
    main()
