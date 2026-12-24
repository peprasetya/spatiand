#!/usr/bin/env python3
"""What a host (spatiand-host) costs while nothing happens, and how soon it is at what does.

    tools/host-delays-e2e.py [target/debug] [--host <another build's spatiand-host>] [--seconds 40]

The host's main loop sleeps until something happens (crates/spatiand-host/src/wake.rs). Until 2026-12-25 it looked
at everything every 4 ms: 250 wakes a second with nobody attached, and up to 4 ms late at everything. Measured here,
each by the clock all the programs share:

    picture   from an application's commit to its picture having come at the session, whole
    turn      from that commit to the host's turn that takes it (the picture's own time, as the host stamps it),
              so without the encoding, which is most of the former
    input     from the session saying that the pointer moved to the application being told

"at rest" with a window that shows another picture at no regular time, 0.2 to 0.7 s after the last, and "film"
with one that draws whenever it is told to. And at rest, by the kernel's count: how often each of the host's threads
was woken, and its time on a processor, with nobody attached and no window, with nobody attached and a still window,
and with somebody attached and a still window.

The session is `probe-session` (cargo build -p spatiand-stream --example probe-session). All of it runs in a sandbox
of its own (bubblewrap): no network, no sound, no session bus, a home and a runtime folder in memory; under a memory
limit where systemd-run is there. `--host` measures another build of the host with the same probe.
"""
import argparse
import array
import bisect
import glob
import json
import mmap
import os
import random
import shutil
import socket
import struct
import subprocess
import sys
import time

sys.dont_write_bytecode = True
ME = os.path.realpath(__file__)
PORT = 47000
LIBRARIES = os.environ.get("LD_LIBRARY_PATH", "")


# --- the application: a Wayland client by hand, inside ---

def window(how, log):
    """A window of 1280 by 720. `rest`: another picture at no regular time. `film`: one whenever it is told to draw.
    `still`: one, and no more. Writes when each commit was made, and when the pointer moved and to where."""
    said = open(log, "a", buffering=1)
    s = socket.socket(socket.AF_UNIX)
    s.connect(os.path.join(os.environ["XDG_RUNTIME_DIR"], os.environ["WAYLAND_DISPLAY"]))
    width, height, count = 1280, 720, 12
    size = width * height * 4
    words = lambda *values: b"".join(struct.pack("<I", v & 0xffffffff) for v in values)
    text = lambda t: words(len(t) + 1) + t.encode() + b"\0" * (4 - len(t) % 4)
    held = bytearray()

    def send(to, request, body=b"", fds=()):
        message = words(to, (8 + len(body)) << 16 | request) + body
        s.sendmsg([message], [(socket.SOL_SOCKET, socket.SCM_RIGHTS, array.array("i", fds))] if fds else [])

    def events(until=None):
        """Each event as it comes, or None once it is `until` with nothing more."""
        while True:
            while len(held) >= 8 and len(held) >= struct.unpack_from("<I", held, 4)[0] >> 16:
                of, what = struct.unpack_from("<II", held)
                body = bytes(held[8:what >> 16])
                del held[:what >> 16]
                yield of, what & 0xffff, body
            at = until and until()
            s.settimeout(None if at is None else max(0.0005, at - time.monotonic()))
            try:
                data = s.recv(65536)
            except (socket.timeout, BlockingIOError):
                yield None
                continue
            if not data:
                return
            held.extend(data)

    send(1, 1, words(2))
    send(1, 0, words(3))
    offered = {}
    for of, event, body in events():
        if of == 3:
            break
        if of == 2 and event == 0:
            offered[body[8:8 + struct.unpack_from("<I", body, 4)[0] - 1].decode()] = struct.unpack_from("<I", body)[0]
    for i, (name, version) in enumerate((("wl_compositor", 4), ("wl_shm", 1), ("xdg_wm_base", 1), ("wl_seat", 5))):
        send(2, 0, words(offered[name]) + text(name) + words(version, 4 + i))
    surface, xdg, toplevel, pointer, pool, first, frame = 8, 9, 10, 11, 12, 13, 13 + count
    send(4, 0, words(surface))
    send(6, 2, words(xdg, surface))
    send(xdg, 1, words(toplevel))
    send(toplevel, 2, text(how))
    send(7, 0, words(pointer))
    send(surface, 6)
    fd = os.memfd_create("pictures")
    os.ftruncate(fd, size * count)
    draw = random.Random(3)
    noise = bytes(draw.getrandbits(8) if i % 4 != 3 else 255 for i in range(width * 8))
    with mmap.mmap(fd, size * count) as pixels:
        for n in range(count):
            row = bytes(v for x in range(width) for v in ((x + n * 13) * 255 // (width + 400), (x * 3 + n * 40) & 255, 90, 255))
            for y in range(height):
                at = (n * 32 + y // 4 * 64) % (width * 4)
                pixels.write(row if y > 60 else noise[at:at + width * 4])
    send(5, 0, words(pool, size * count), [fd])
    for n in range(count):
        send(pool, 0, words(first + n, n * size, width, height, width * 4, 1))
    shown = 0

    def show():
        nonlocal shown
        if how == "film":
            send(surface, 3, words(frame))
        send(surface, 1, words(first + shown % count, 0, 0))
        send(surface, 2, words(0, 0, width, height))
        said.write("commit %d\n" % time.time_ns())
        send(surface, 6)
        shown += 1

    at = [None]
    pause = random.Random(5)
    for one in events(lambda: at[0]):
        if at[0] and time.monotonic() >= at[0]:
            show()
            at[0] = time.monotonic() + pause.uniform(0.2, 0.7)
        if one is None:
            continue
        of, event, body = one
        if of == 6 and event == 0:
            send(6, 3, body)
        elif of == xdg and event == 0:
            send(xdg, 4, body)
            if not shown:
                show()
                if how == "rest":
                    at[0] = time.monotonic() + 1
        elif of == frame:
            show()
        elif of == pointer and event in (0, 2):
            # Of an enter: serial, surface, x, y; of a motion: time, x, y.
            x = struct.unpack_from("<i", body, 8 if event == 0 else 4)[0] / 256
            said.write("moved %d %d\n" % (time.time_ns(), round(x)))


# --- inside ---

def threads(pid):
    seen = {}
    for task in os.listdir("/proc/%d/task" % pid):
        try:
            name = open("/proc/%d/task/%s/comm" % (pid, task)).read().strip()
            woken = next(int(l.split()[-1]) for l in open("/proc/%d/task/%s/status" % (pid, task)) if l.startswith("voluntary_ctxt"))
            seen[task] = (name, woken)
        except (OSError, StopIteration):
            pass
    return seen


def cpu(pid):
    """Its time on a processor in ms, by the scheduler's own count: finer than the clock's ticks."""
    total = 0
    for task in os.listdir("/proc/%d/task" % pid):
        try:
            total += int(open("/proc/%d/task/%s/schedstat" % (pid, task)).read().split()[0])
        except OSError:
            pass
    return total / 1e6


def at_rest(pid, seconds):
    before, spent = threads(pid), cpu(pid)
    time.sleep(seconds)
    after, spent = threads(pid), cpu(pid) - spent
    names = {}
    for task, (name, woken) in after.items():
        more = woken - before.get(task, (name, 0))[1]
        if more:
            names[name] = names.get(name, 0) + more
    main = after[str(pid)][1] - before[str(pid)][1]
    return {"main loop": main, "all": sum(names.values()), "ms of processor": round(spent, 1), "seconds": seconds, "threads": names}


def spread(all_):
    all_ = sorted(all_)
    if not all_:
        return "nothing"
    of = lambda part: all_[min(len(all_) - 1, int(part * len(all_)))]
    return {"n": len(all_), "median": round(of(0.5), 2), "p95": round(of(0.95), 2), "p99": round(of(0.99), 2), "worst": round(all_[-1], 2)}


def inside(a):
    home, run = "/tmp/home", "/run/user/%d" % os.getuid()
    for folder in (home + "/.config/spatiand-host", run):
        os.makedirs(folder, mode=0o700, exist_ok=True)
    env = dict(os.environ, HOME=home, XDG_RUNTIME_DIR=run, RUST_LOG="info,spatiand_host=debug")
    app = lambda how: '[[app]]\nid = "%s"\nname = "%s"\nexec = "%s"\nargs = %s\n' % (how, how, sys.executable, json.dumps(["-I", ME, "--window", how, "/tmp/%s.log" % how]))
    open(home + "/.config/spatiand-host/apps.toml", "w").write("".join(map(app, ("rest", "film", "still"))))
    tell = lambda *argv: subprocess.run(argv, env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True).stdout
    probe = os.path.join(a["programs"], "examples/probe-session")
    host_is = tell(a["host"], "--fingerprint").split()[-1]
    # Its own fingerprint is the first that it says, before it finds that nobody is there.
    probe_is = next(l for l in tell(probe, "127.0.0.1:9", host_is).splitlines() if l.startswith("this probe is")).split()[-1]
    tell(a["host"], "--trust", probe_is)
    log = open("/tmp/host.log", "w")
    host = subprocess.Popen([a["host"], "--port", str(PORT)], env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=log)

    def ask(line):
        with socket.socket(socket.AF_UNIX) as s:
            s.connect(run + "/spatiand-host/control")
            s.settimeout(10)
            s.sendall(line.encode() + b"\n")
            return s.recv(4096).decode().strip()

    until = time.time() + 60
    while "listening for a session" not in open("/tmp/host.log").read():
        if time.time() > until or host.poll() is not None:
            sys.exit("the host is not there:\n" + open("/tmp/host.log").read()[-3000:])
        time.sleep(0.1)
    time.sleep(5)
    done = {}

    def say(what, value):
        done[what] = value
        print("%-46s %s" % (what, json.dumps(value)), flush=True)

    say("nobody attached, no window", at_rest(host.pid, a["seconds"]))
    print("      launch still:", ask("launch still"), flush=True)
    time.sleep(5)
    say("nobody attached, a still window", at_rest(host.pid, a["seconds"]))
    ask("kill still")

    def session(how, seconds, *more):
        out = open("/tmp/probe-%s.log" % how, "w")
        return subprocess.Popen([probe, "127.0.0.1:%d" % PORT, host_is, "--launch", how, "--seconds", str(seconds), "--stamps", "/tmp/%s.stamps" % how, *more],
                                env=dict(env, RUST_LOG="warn"), stdin=subprocess.DEVNULL, stdout=out, stderr=out)

    one = session("still", a["seconds"] + 10)
    time.sleep(6)
    say("somebody attached, a still window", at_rest(host.pid, a["seconds"]))
    one.wait()
    ask("kill still")
    offset = None
    for how in ("rest", "film"):
        session(how, a["seconds"] * 2, "--moves", "/tmp/%s.moves" % how).wait()
        ask("kill " + how)
        lines = [l.split() for l in open("/tmp/%s.log" % how)]
        commits = [int(l[1]) for l in lines if l[0] == "commit"][2:]
        moved = [(int(l[1]), int(l[2])) for l in lines if l[0] == "moved"]
        stamps = [(int(at), int(us) * 1000) for at, _, us in (l.split() for l in open("/tmp/%s.stamps" % how))]
        # The host's clock against everybody's: its turn begins right after some commit, at the soonest.
        came, turns = [], []
        ats = [at for at, _ in stamps]
        if how == "rest":
            for c in commits:
                i = bisect.bisect(ats, c)
                if i < len(ats) and ats[i] - c < 150e6:
                    came.append((ats[i] - c) / 1e6)
                    turns.append((stamps[i][1], c))
            offset = min(us - c for us, c in turns)
            turns = [(us - c - offset) / 1e6 for us, c in turns]
        else:
            # Which commit a turn took is told by its time: the last before it. (Or up to a millisecond after it, as the
            # two clocks are only known to be that close: the soonest there was at rest is not the soonest there is.)
            for at, us in stamps:
                i = bisect.bisect(commits, us - offset + 1000000) - 1
                if i >= 0 and us - offset - commits[i] < 150e6:
                    came.append((at - commits[i]) / 1e6)
                    turns.append(max(0.0, (us - offset - commits[i]) / 1e6))
        say(how + ": picture, ms", spread(came))
        say(how + ": turn, ms (over the soonest there was)", spread(turns))
        waits, i = [], 0
        for at, _, x in (l.split() for l in open("/tmp/%s.moves" % how)):
            while i < len(moved) and moved[i][0] < int(at):
                i += 1
            if i < len(moved) and moved[i][1] == round(float(x)):
                waits.append((moved[i][0] - int(at)) / 1e6)
        say(how + ": input, ms", spread(waits))
        if how == "film":
            gaps = [(b - a_) / 1e6 for a_, b in zip(ats, ats[1:])]
            say("film: from a picture to the next, ms", spread(gaps))
            say("film: pictures a second", round(len(ats) / ((ats[-1] - ats[0]) / 1e9), 1))
            say("film: commits a second", round(len(commits) / ((commits[-1] - commits[0]) / 1e9), 1))
    host.terminate()
    say("the host ended with", host.wait(20))
    json.dump(done, open(os.path.join(a["work"], a["name"] + ".json"), "w"), indent=1)


def main():
    if sys.argv[1:2] == ["--window"]:
        return window(sys.argv[2], sys.argv[3])
    if sys.argv[1:2] == ["--inside"]:
        a = json.loads(sys.argv[2])
        try:
            return inside(a)
        finally:
            for file in glob.glob("/tmp/*.log") + glob.glob("/tmp/*.stamps") + glob.glob("/tmp/*.moves"):
                shutil.copy(file, os.path.join(a["work"], a["name"] + "-" + os.path.basename(file)))
    p = argparse.ArgumentParser()
    p.add_argument("programs", nargs="?", default="target/debug")
    p.add_argument("--host")
    p.add_argument("--name", default="host-delays")
    p.add_argument("--seconds", type=int, default=30)
    a = p.parse_args()
    sys.path.insert(0, os.path.dirname(ME))
    from scratch_dir import scratch
    work = scratch("host-delays-e2e")
    programs = os.path.realpath(a.programs)
    host = os.path.realpath(a.host or os.path.join(programs, "spatiand-host"))
    os.environ.setdefault("XDG_RUNTIME_DIR", "/run/user/%d" % os.getuid())
    limit = ["systemd-run", "--user", "--scope", "-q", "-p", "MemoryMax=4G", "-p", "MemorySwapMax=0", "--"]
    box = ["bwrap", "--unshare-all", "--die-with-parent", "--clearenv", "--ro-bind", "/", "/", "--dev", "/dev", "--dev-bind", "/dev/dri", "/dev/dri",
           "--proc", "/proc", "--tmpfs", "/run", "--tmpfs", "/tmp", "--tmpfs", os.path.realpath(os.path.expanduser("~"))]
    for folder in {programs, os.path.dirname(host), os.path.dirname(ME), *filter(None, map(os.path.realpath, filter(None, LIBRARIES.split(":"))))}:
        box += ["--ro-bind", folder, folder]
    box += ["--bind", work, work, "--setenv", "PATH", "/usr/bin:/bin", "--setenv", "LANG", "C.UTF-8", "--setenv", "LD_LIBRARY_PATH", LIBRARIES]
    inner = json.dumps({"programs": programs, "host": host, "seconds": a.seconds, "work": work, "name": a.name})
    code = subprocess.run(limit + box + [sys.executable, "-I", ME, "--inside", inner]).returncode
    print("kept in", work)
    return code


if __name__ == "__main__":
    sys.exit(main())
